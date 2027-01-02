//! 下行播放节拍与停止播报。

use super::*;

impl<'a> Session<'a> {
    /// 播放节奏的一拍：开头连发预缓冲帧，之后每拍一帧；按绝对时钟推进，不受发送耗时影响。
    pub(super) async fn tick(&mut self, socket: &mut crate::link::Link) -> Result<(), String> {
        let was_music = self.music.as_ref().is_some_and(|music| music.active());
        if was_music && let Some(music) = self.music.as_mut() {
            match music.refill(&mut self.pump) {
                MusicProgress::Failed(reason) => {
                    self.music_failed = true;
                    self.event(
                        EventRecord::error(DiagCategory::Audio, "音乐解码或缓冲失败，已终止播放")
                            .hint("这首歌的文件可能损坏或格式不支持：换一首试试")
                            .detail(format!("{reason:?}")),
                    );
                }
                MusicProgress::Cancelled => self.event(EventRecord::warn(
                    DiagCategory::Device,
                    "设备权限撤销，音乐已停止",
                )),
                _ => {}
            }
        }
        let step = Duration::from_millis(FRAME_MS);
        if let Phase::Speaking {
            next, not_before, ..
        } = &mut self.phase
            && Instant::now() < *not_before
        {
            // 设备还没切到说话状态：此刻发出的帧会被固件丢弃
            *next = *not_before;
            return Ok(());
        }
        loop {
            let now = Instant::now();
            if let Phase::Speaking { anchor, sent, .. } = &mut self.phase {
                let played_until = *anchor + step * *sent;
                if played_until <= now {
                    // 设备端已播空（刚起播，或上游中断久于余量）：时间轴从此刻重新对齐
                    *anchor = now;
                    *sent = 0;
                } else if played_until - now > step * (LEAD_FRAMES - 1) {
                    break;
                }
            }
            match self.pump.next_frame()? {
                PumpTick::Frame { data, marks } => {
                    // Check permission immediately before every outgoing frame,
                    // including any catch-up burst.
                    if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                        self.last_verified_person = None;
                        self.listen.last_silenced_utterance = None;
                        if let Some(music) = self.music.as_mut() {
                            music.cancel(&mut self.pump);
                        }
                        self.music_failed = false;
                        return Err("设备权限已撤销".into());
                    }
                    for mark in marks {
                        let text = mark.text;
                        let is_wait_cue = mark.display.is_none()
                            && crate::conversation::is_thinking_wait_cue(&text);
                        let subtitle = match mark.display {
                            Some(display) => display.take_for_playback(),
                            None => Some(text.clone()),
                        };
                        let index = self.turn.as_ref().map_or(0, |turn| turn.spoken.len()) + 1;
                        self.trace_record(
                            "sentence_play",
                            serde_json::json!({
                                "index": index,
                                "text": text,
                                "subtitle": subtitle,
                            }),
                        );
                        if let Some(screen_text) = subtitle {
                            self.tts(socket, TtsState::SentenceStart, Some(screen_text))
                                .await?;
                        }
                        self.shared.state.inc_spoken_sentences(self.session_id);
                        if let Some(turn) = self.turn.as_mut()
                            && !is_wait_cue
                        {
                            turn.playing_wait_cue = false;
                            turn.spoken.push(text);
                            turn.spoken_at.push(turn.frames_sent);
                        }
                    }
                    if let Some(turn) = self.turn.as_mut()
                        && let Some(since) = turn.underrun_started_at.take()
                    {
                        turn.playback_stall_ms = turn
                            .playback_stall_ms
                            .saturating_add(since.elapsed().as_millis() as u64);
                    }
                    self.send_frame(socket, &data).await?;
                    if let Some(turn) = self.turn.as_mut() {
                        turn.frames_sent += 1;
                    }
                    self.set_level(self.pump.last_level());
                    if self.listen.playback_started.is_none() {
                        self.listen.playback_started = Some(Instant::now());
                        self.listen.barge.reset();
                        if let Some(turn_no) = self.turn.as_ref().map(|t| t.turn_number) {
                            self.confirm_timer_spoken(turn_no);
                        }
                    }
                    if let Some(turn) = self.turn.as_mut()
                        && !turn.device_silent
                        && !turn.playing_wait_cue
                        && !was_music
                    {
                        turn.first_audio_frame_at_ms
                            .get_or_insert_with(crate::unix_now_ms);
                        if let Some(timing) = turn.timing.as_mut() {
                            timing.stages.entry("first_audio_frame".into()).or_insert(
                                turn.recording_offset
                                    .saturating_add(turn.started.elapsed().as_millis() as u64),
                            );
                        }
                    }
                    if let Phase::Speaking { sent, .. } = &mut self.phase {
                        *sent += 1;
                    }
                }
                PumpTick::Waiting => {
                    // 还在攒启动缓冲或上游暂时供不上：不发帧，稍后重检（SpeechMore/Done 也会唤醒）
                    if self.pump.is_started()
                        && !self.pump.is_waiting_after_cue()
                        && let Some(turn) = self.turn.as_mut()
                        && turn.underrun_started_at.is_none()
                    {
                        turn.underrun_started_at = Some(Instant::now());
                    }
                    if let Phase::Speaking { next, .. } = &mut self.phase {
                        *next = Instant::now() + STARVED_POLL;
                    }
                    return Ok(());
                }
                PumpTick::Done => {
                    if let Some(turn) = self.turn.as_mut()
                        && let Some(since) = turn.underrun_started_at.take()
                    {
                        turn.playback_stall_ms = turn
                            .playback_stall_ms
                            .saturating_add(since.elapsed().as_millis() as u64);
                    }
                    // 等设备把已发出的帧播完再发 tts stop，避免尾字被吞
                    if let Phase::Speaking {
                        next,
                        anchor,
                        sent,
                        stop_at,
                        ..
                    } = &mut self.phase
                        && self.listen.playback_started.is_some()
                    {
                        let at = *stop_at.get_or_insert(*anchor + step * *sent + DRAIN_MARGIN);
                        if Instant::now() < at {
                            *next = at;
                            return Ok(());
                        }
                    }
                    let music_failed = was_music && std::mem::take(&mut self.music_failed);
                    if was_music {
                        self.screen.music_hud = None;
                        if let Some(music) = self.music.as_mut() {
                            music.finish_after_pump_done();
                        }
                    }
                    self.stop_speaking(socket, None, false).await?;
                    return if was_music {
                        if music_failed
                            && self.permission.load(std::sync::atomic::Ordering::Acquire)
                            && self.conversation.is_some()
                        {
                            self.start_turn(
                                TurnInput::Say {
                                    text: "这首歌播放出错，换一首试试".into(),
                                    close: false,
                                },
                                TurnKind::Notice,
                            );
                        } else if self.listen.listen_realtime {
                            self.start_listening(false);
                        }
                        Ok(())
                    } else {
                        self.end_turn(socket, true).await
                    };
                }
            }
        }
        if let Phase::Speaking {
            next, anchor, sent, ..
        } = &mut self.phase
        {
            // 余量降到目标以下的时刻再发下一帧：稳态即绝对时间轴上每 60 ms 一帧，不随每拍调度误差漂移
            *next = *anchor + step * sent.saturating_sub(LEAD_FRAMES - 1);
        }
        Ok(())
    }

    /// 结束播放。`interrupted` 为打断原因时立即丢弃未播内容；`skip_device_tts` 用于打断前已取出 `device_silent` 轮次的场景。
    pub(super) async fn stop_speaking(
        &mut self,
        socket: &mut crate::link::Link,
        interrupted: Option<&str>,
        skip_device_tts: bool,
    ) -> Result<(), String> {
        let stats = self.pump.stats();
        let skip_tts = skip_device_tts || self.current_turn_silent();
        if let Some(turn) = self.turn.as_mut() {
            if let Some(since) = turn.underrun_started_at.take() {
                turn.playback_stall_ms = turn
                    .playback_stall_ms
                    .saturating_add(since.elapsed().as_millis() as u64);
            }
            turn.playback_frames = stats.frames;
            turn.playback_underruns = stats.underruns;
        }
        if let Some(reason) = interrupted {
            self.screen.pending_oled_preview = None;
            self.screen.set_preview_hold(None);
            self.pump.clear();
            self.event(format!("播放被打断（{reason}）：已播 {} 帧", stats.frames));
        } else {
            self.event(format!(
                "播放完成：{} 帧，供流中断 {} 次",
                stats.frames, stats.underruns
            ));
        }
        self.listen.playback_started = None;
        self.phase = Phase::Idle;
        self.set_state("idle");
        self.last_activity = Instant::now();
        if !skip_tts {
            self.tts(socket, TtsState::Stop, None).await?;
        }
        if interrupted.is_none() {
            if let Some(hold_url) = self.screen.preview_hold.as_mut().map(|hold| {
                let now = Instant::now();
                hold.until = now + self.shared.config.preview_hold_duration;
                hold.next_refresh = now + self.shared.config.preview_hold_interval;
                hold.url.clone()
            }) {
                self.send_quiet_device_call(
                    socket,
                    "self.screen.preview_image",
                    json!({ "url": hold_url }),
                )
                .await?;
            }
            self.flush_pending_oled_preview(socket).await?;
        }
        Ok(())
    }
}

impl ActiveTurn {
    pub(super) fn unused_laser_question(
        &self,
        require_explicit: bool,
    ) -> Option<crate::conversation::laser_consent::Question> {
        let latch = self.tool_latch.as_ref()?;
        if latch.tools_started() {
            return None;
        }
        latch.consent.lock().ok()?.take_question(require_explicit)
    }

    pub(super) fn played_laser_question(
        &self,
    ) -> Option<crate::conversation::laser_consent::Question> {
        if !self.done
            || self.close
            || self.simulated
            || self.last_error.is_some()
            || !self.reply_audio_started
            || self.frames_sent == 0
        {
            return None;
        }
        let mut consent = self.tool_latch.as_ref()?.consent.lock().ok()?;
        let spoken = self.spoken.concat();
        if self.route == Some("fast_repeat") {
            consent.repeat(&spoken)
        } else {
            consent.played(&spoken)
        }
    }
}

pub(super) fn tool_screen_progress_subtitle(name: &str) -> Option<&'static str> {
    match name.trim() {
        "laser_workflow_tool" => Some("[执行中] 正在处理雕刻任务…"),
        "regenerate_text_laser_task_tool" => Some("[执行中] 正在生成雕刻预览…"),
        "material_params_tool" | "refine_laser_params_from_feedback_tool" => {
            Some("[执行中] 正在计算雕刻参数…")
        }
        "check_laser_connection_tool" => Some("[执行中] 正在检查雕刻机连接…"),
        "run_calibration_grid_tool" | "select_calibration_cell_tool" => {
            Some("[执行中] 正在处理测试矩阵…")
        }
        crate::host_camera::CAMERA_LOOK_TOOL_NAME | "device__self_camera_take_photo" => {
            Some("[执行中] 正在拍照看图…")
        }
        // 快路径急停与瞬时本地计时器不额外刷中间字幕
        "" | "laser_safe_action_tool" | "voice_timer_tool" => None,
        _ => Some("[执行中] 正在调用工具…"),
    }
}

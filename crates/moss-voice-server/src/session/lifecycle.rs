//! 会话构造、状态上报、合成与对话收尾，以及会话主循环。

use super::*;

impl<'a> Session<'a> {
    pub(super) fn finish_timing(&mut self, outcome: &str) {
        self.trace_turn_end(outcome);
        if outcome == "done"
            && let Some(peak) = self
                .turn
                .as_mut()
                .filter(|turn| turn.kind == TurnKind::Answer)
                .and_then(|turn| turn.utterance_peak.take())
        {
            self.listen.remember_addressed_peak(peak);
        }
        if let Some(turn) = self.turn.as_mut()
            && let Some(mut timing) = turn.timing.take()
        {
            timing.stages.insert(
                "turn_end".into(),
                turn.recording_offset
                    .saturating_add(turn.started.elapsed().as_millis() as u64),
            );
            let at_ms = crate::unix_now_ms();
            timing.outcome = outcome.into();
            timing.at_ms = at_ms;
            let voice_to_voice_ms = if turn.kind == TurnKind::Answer && !turn.report {
                crate::compute_voice_to_voice_ms(
                    outcome,
                    turn.device_silent,
                    &timing.stages,
                    turn.speech_end_at_ms,
                    turn.first_audio_frame_at_ms,
                )
            } else {
                None
            };
            timing.voice_to_voice_ms = voice_to_voice_ms;
            timing.prompt_tokens = turn.prompt_tokens;
            timing.cached_prompt_tokens = turn.cached_prompt_tokens;
            if turn.tts_fallback_before_first_audio {
                for label in &mut timing.models {
                    if label.starts_with("TTS:") {
                        *label = "TTS:fallback".into();
                    }
                }
            }
            if turn.llm_fallback_before_first_audio {
                for label in &mut timing.models {
                    if label.starts_with("LLM:") {
                        *label = "LLM:fallback".into();
                    }
                }
            }
            timing.simulated |= turn.simulated
                || turn.digital_audio
                || turn.bench_window
                || self
                    .shared
                    .is_bench_window_active_for_session(self.device_id, self.session_id);
            let turn_no = timing.turn;
            let stages_snapshot = timing.stages.clone();
            self.shared
                .state
                .finish_timing_with_trace(timing, turn.trace.as_ref());

            if turn.kind == TurnKind::Answer {
                let raw_text = turn
                    .debug_raw_asr
                    .clone()
                    .or_else(|| turn.injected_text.clone())
                    .unwrap_or_default();
                let corrected_text = turn
                    .debug_corrected_asr
                    .clone()
                    .unwrap_or_else(|| raw_text.clone());
                let spoken = turn.spoken.join("");
                let full_reply = turn
                    .pending_messages
                    .iter()
                    .rev()
                    .find(|m| m.role == moss_voice_providers::Role::Assistant)
                    .and_then(|m| m.content.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let reply = if let Some(full) = full_reply {
                    full
                } else if !spoken.is_empty() {
                    spoken.clone()
                } else {
                    turn.debug_text_reply.join("")
                };
                let stats = self.pump.stats();
                let frames = turn.playback_frames.max(stats.frames);
                let underruns = turn.playback_underruns.max(stats.underruns);
                let stall_ms = turn.playback_stall_ms.saturating_add(
                    turn.underrun_started_at
                        .take()
                        .map_or(0, |since| since.elapsed().as_millis() as u64),
                );
                let route = turn.route.unwrap_or(match outcome {
                    "ignored" => "ignored",
                    "not_for_me" => "not_for_me",
                    _ => "unknown",
                });

                // 先落入 debug_traces，再把 turn_detail 置为终态，避免轮询方看到 turn_detail.status == "done" 时读到尚未写入的对话记录。
                if self.shared.state.debug_enabled()
                    && let Some(captured_epoch) = turn.debug_capture_epoch
                    && let Some(raw_asr) = turn
                        .debug_raw_asr
                        .take()
                        .or_else(|| turn.injected_text.clone())
                {
                    let corrected_asr = turn
                        .debug_corrected_asr
                        .take()
                        .unwrap_or_else(|| raw_asr.clone());
                    let audio_expected =
                        Some(!turn.device_silent && turn.input_source != "text_inject");
                    if let Some((scrubbed, epoch)) =
                        self.shared.state.finish_debug_trace_with_epoch(
                            crate::TurnDebugTrace {
                                id: 0,
                                at_ms,
                                device_id: self.device_id.into(),
                                session_id: self.session_id.into(),
                                turn: turn_no,
                                at: at_ms / 1000,
                                raw_asr,
                                corrected_asr,
                                tools: std::mem::take(&mut turn.debug_tools),
                                reply: reply.clone(),
                                spoken: spoken.clone(),
                                outcome: outcome.into(),
                                truncated: false,
                                tools_dropped: 0,
                                simulated: turn.simulated,
                                bench_window: turn.bench_window,
                                input_source: turn.input_source.into(),
                                trace_audio_file: turn.trace_audio_file.clone(),
                                voice_to_voice_ms,
                                audio_expected,
                                prompt_tokens: turn.prompt_tokens,
                                cached_prompt_tokens: turn.cached_prompt_tokens,
                            },
                            captured_epoch,
                        )
                    {
                        let registry = self.shared.registry.clone();
                        if let Ok(handle) = tokio::runtime::Handle::try_current() {
                            handle.spawn_blocking(move || {
                                registry.record_chat_turn_at(&scrubbed, epoch)
                            });
                        } else {
                            registry.record_chat_turn_at(&scrubbed, epoch);
                        }
                    }
                }

                let simulated_label = if turn.bench_window {
                    Some("模拟（整体测试）".to_owned())
                } else if turn.simulated {
                    Some("模拟".to_owned())
                } else {
                    None
                };
                self.shared.state.upsert_turn_detail(crate::TurnDetail {
                    turn_id: format!("{}:{turn_no}", self.session_id),
                    device_id: self.device_id.into(),
                    session_id: self.session_id.into(),
                    turn: turn_no,
                    simulated: turn.simulated,
                    audio_channel_open: !turn.device_silent,
                    bench_window: turn.bench_window,
                    simulated_label,
                    digital_audio: turn.digital_audio,
                    input_source: turn.input_source.into(),
                    input_source_label: turn.input_source_label.into(),
                    trace_audio_file: turn.trace_audio_file.clone(),
                    status: outcome.into(),
                    outcome: outcome.into(),
                    route: route.into(),
                    injected_text: raw_text,
                    corrected_text,
                    stages_ms: stages_snapshot,
                    tools: std::mem::take(&mut turn.detail_tools),
                    reply,
                    spoken,
                    playback: crate::PlaybackDetail {
                        frames,
                        underruns,
                        stall_ms,
                    },
                    stop_skipped_reason: turn.stop_skipped_reason.clone(),
                    error: turn.last_error.clone(),
                    started_at_ms: turn.started_at_ms,
                    finished_at_ms: Some(at_ms),
                    speech_began_at_ms: turn.speech_began_at_ms,
                    speech_end_at_ms: turn.speech_end_at_ms,
                    first_audio_frame_at_ms: turn.first_audio_frame_at_ms,
                    voice_to_voice_ms,
                    peak_uplink_level: turn.peak_uplink_level,
                    tts_fallback_sentences: turn.tts_fallback_sentences,
                    tts_fallback_model: turn.tts_fallback_model.clone(),
                    tts_fallback_reasons: turn.tts_fallback_reasons.clone(),
                    prompt_tokens: turn.prompt_tokens,
                    cached_prompt_tokens: turn.cached_prompt_tokens,
                });
            }
        }
    }

    pub(super) fn new(
        shared: &'a Shared,
        session_id: &'a str,
        device_id: &'a str,
        client_id: &'a str,
        version: u32,
        uplink_rate: u32,
        permission: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Self, String> {
        let downlink = shared.config.downlink_sample_rate;
        let vad_engine = match shared.config.vad_factory.as_ref() {
            Some(factory) => factory.label(),
            None => crate::audio::ENERGY_VAD_LABEL.to_owned(),
        };
        Ok(Self {
            recording_started: Instant::now(),
            permission: permission.clone(),
            recording_marks: BTreeMap::new(),
            turn_number: 0,
            shared,
            session_id,
            device_id,
            client_id,
            version,
            timestamp: 0,
            uplink_rate,
            decoder: OpusDecoder::new(uplink_rate)?,
            vad: Box::new(EnergyVad::new(uplink_rate, shared.config.vad.clone())),
            vad_worker: shared
                .config
                .vad_factory
                .as_ref()
                .map(|factory| {
                    crate::audio::worker::VadWorker::spawn(
                        factory.clone(),
                        uplink_rate,
                        shared.config.vad.clone(),
                    )
                })
                .transpose()?,
            vad_engine,
            vad_fallback_reason: None,
            vad_worker_reported: false,
            vad_engine_traced: false,
            synced_turn: 0,
            synced_simulated_turn: false,
            pending_listen_stop: false,
            music: shared
                .config
                .music
                .as_ref()
                .map(|_| MusicController::new(permission.clone())),
            music_failed: false,
            pump: PlaybackPump::new(
                OpusEncoder::new(downlink, FRAME_MS as u32)?,
                downlink,
                shared.config.playback_start_ms,
            ),
            decode_errors: 0,
            phase: Phase::Idle,
            last_activity: Instant::now(),
            listen: ListenAndBargeState {
                hold_check: None,
                stop_check: None,
                utterance_keyword: None,
                kws_tail_until: None,
                listen_manual: false,
                listen_realtime: false,
                barge: crate::barge::BargeIn::new(
                    uplink_rate,
                    shared.config.barge_in_ms,
                    &shared.config.vad,
                ),
                playback_started: None,
                barge_resumed: false,
                follow: crate::barge::BargeIn::follow_up(uplink_rate, &shared.config.vad),
                follow_probe: None,
                stop_watch: None,
                gate_next_turn: false,
                paused: None,
                paused_waits_for_model: false,
                last_loud: None,
                last_utterance: None,
                last_utterance_bench_window: false,
                last_utterance_began: None,
                follow_up_merges: 0,
                follow_up_cap_logged: false,
                last_silenced_utterance: None,
                addressed_peaks: std::collections::VecDeque::new(),
            },
            bg: BackgroundQueryState::default(),
            screen: SessionScreenState::default(),
            notices: JobNoticeState {
                jobs: crate::jobs::JobWatcher::new(),
                next_job_poll: Instant::now() + shared.config.job_poll_interval,
                pending_finished: std::collections::VecDeque::new(),
                pending_agent_notices: std::collections::VecDeque::new(),
            },
            phrase_picker: match shared.config.mode {
                ServerMode::Echo => Arc::new(crate::conversation::PhrasePicker::new()),
                ServerMode::Chat => shared.config.conversation.as_ref().map_or_else(
                    || Arc::new(crate::conversation::PhrasePicker::new()),
                    |c| c.new_session_phrase_picker(),
                ),
            },
            camera_sticky: Arc::new(crate::conversation::SessionCameraSticky::new()),
            conversation: match shared.config.mode {
                ServerMode::Echo => None,
                ServerMode::Chat => shared.config.conversation.clone(),
            },
            history: Vec::new(),
            memory_history: Vec::new(),
            last_repeatable_reply: None,
            turn: None,
            carried_photo: None,
            seen_strip_images_epoch: shared
                .strip_images_epoch
                .load(std::sync::atomic::Ordering::Acquire),
            last_verified_person: None,
            vision_host: None,
            vision_token: None,
            device_mcp: None,
            mqtt: false,
            pending_goodbye: None,
            tts_failure_alert: None,
            pending_fast_stop_pcm: None,
            recent_uplink_levels: VecDeque::new(),
            pending_speech_began_at_ms: None,
            pending_requested_at: None,
            pending_speech_end_at_ms: None,
            pending_peak_uplink_level: None,
            digital_feed: None,
            pending_digital_ack: None,
            next_turn_is_digital: false,
            next_turn_debug_auth: None,
            pending_bench_window: false,
            pending_timers: VecDeque::new(),
            speaking_timer_turn: None,
            tts_prefetch_disabled: Arc::new(crate::conversation::TtsPrefetchGate::default()),
            llm_request_dedup: crate::conversation::LlmRequestDedupCache::default(),
            last_inbound: Instant::now(),
            probe_sent_at: None,
            probe_deadline: None,
            ws_ping_seq: 0,
            pending_ws_ack: Vec::new(),
            pending_mqtt_flush: Vec::new(),
            pending_close_acks: Vec::new(),
        })
    }

    pub(super) fn note_inbound(&mut self) {
        self.last_inbound = Instant::now();
        self.probe_sent_at = None;
        self.probe_deadline = None;
    }

    pub(super) async fn on_ws_pong(
        &mut self,
        socket: &mut crate::link::Link,
        payload: &[u8],
    ) -> Result<(), String> {
        let Ok(bytes) = <[u8; 8]>::try_from(payload) else {
            return Ok(());
        };
        let got = u64::from_be_bytes(bytes);
        let mut matched = Vec::new();
        let mut rest = Vec::with_capacity(self.pending_ws_ack.len());
        for item in self.pending_ws_ack.drain(..) {
            if item.ack.is_closed() {
                continue;
            }
            if item.nonce == got {
                matched.push(item);
            } else {
                rest.push(item);
            }
        }
        self.pending_ws_ack = rest;
        if matched.is_empty() {
            return Ok(());
        }
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            for item in matched {
                let sent = item.content_sent && item.guard.was_dispatched();
                self.pending_close_acks.push((sent, item.ack));
            }
            return Err("设备授权已撤销".into());
        }
        let mut iter = matched.into_iter();
        while let Some(item) = iter.next() {
            if let Err(err) = self
                .complete_deferred_oled_or_ack(
                    socket,
                    item.deferred_oled_card,
                    item.delivery,
                    &item.guard,
                    item.ack,
                )
                .await
            {
                for remaining in iter {
                    let sent = remaining.content_sent && remaining.guard.was_dispatched();
                    self.pending_close_acks.push((sent, remaining.ack));
                }
                return Err(err);
            }
        }
        Ok(())
    }

    fn sync_link_inbound(&mut self, socket: &crate::link::Link) {
        if let Some(link_at) = socket.last_link_inbound()
            && link_at > self.last_inbound
        {
            self.last_inbound = link_at;
        }
        if self
            .probe_sent_at
            .is_some_and(|sent| self.last_inbound >= sent)
        {
            self.probe_sent_at = None;
            self.probe_deadline = None;
        }
    }

    fn can_probe_liveness(&self) -> bool {
        if self.shared.config.liveness_probe_interval >= Duration::from_secs(86_400) {
            return false;
        }
        if !self.mqtt {
            return true;
        }
        self.device_mcp.as_ref().is_some_and(|d| d.initialized)
    }

    /// VC2/VC3 记录上行音频帧音量（0..=100）：同时维护最近 3 秒滑动峰值与本轮拾音峰值。
    pub(super) fn record_uplink_level(&mut self, raw_level: u8) {
        let level = raw_level.min(100);
        let now = Instant::now();
        self.recent_uplink_levels.push_back((now, level));
        while self
            .recent_uplink_levels
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) > Duration::from_secs(3))
        {
            self.recent_uplink_levels.pop_front();
        }
        let peak = self
            .recent_uplink_levels
            .iter()
            .map(|(_, v)| *v)
            .max()
            .unwrap_or(level);
        if let Phase::Listening(listening) = &mut self.phase
            && (listening.manual || listening.speaking)
        {
            listening.peak_uplink_level = listening.peak_uplink_level.max(level);
        }
        self.shared
            .state
            .set_recent_peak_level(self.session_id, peak);
        self.set_level(level);
    }

    pub(super) fn inject_error_from_gate(
        (status, body): (axum::http::StatusCode, serde_json::Value),
    ) -> crate::InjectTurnError {
        crate::InjectTurnError {
            code: body["error"].as_str().unwrap_or("unauthorized").to_owned(),
            http_status: status.as_u16(),
            message: body["message"]
                .as_str()
                .unwrap_or("调试令牌已失效")
                .to_owned(),
        }
    }

    pub(super) fn cancel_digital_feed(&mut self, reason: &str) {
        self.cancel_digital_feed_with_error(crate::InjectTurnError::conflict(
            "inject_audio_cancelled",
            reason,
        ));
    }

    /// 无论成功交接还是取消，都同时取走注入标记与代次，不能留给下一句真实语音。
    pub(super) fn take_turn_injection(
        &mut self,
    ) -> (bool, Option<crate::debug_api::DebugAuthGrant>) {
        (
            std::mem::take(&mut self.next_turn_is_digital),
            self.next_turn_debug_auth.take(),
        )
    }

    pub(super) fn cancel_digital_feed_with_error(&mut self, err: crate::InjectTurnError) {
        let had_digital = self.digital_feed.is_some()
            || self.next_turn_is_digital
            || self.pending_digital_ack.is_some();
        self.digital_feed = None;
        self.take_turn_injection();
        if let Some(tx) = self.pending_digital_ack.take() {
            let _ = tx.send(Err(err));
        }
        if had_digital {
            // 完整拆除数字注入留下的聆听缓冲、流式 ASR 与 VAD 队列，防止残余数字音频在关窗后降级成无门禁真实轮次
            self.pending_listen_stop = false;
            self.listen.hold_check = None;
            self.pending_fast_stop_pcm = None;
            self.pending_speech_began_at_ms = None;
            self.pending_requested_at = None;
            self.pending_speech_end_at_ms = None;
            self.pending_peak_uplink_level = None;
            self.pending_bench_window = false;
            self.vad.reset();
            if let Some(worker) = self.vad_worker.as_mut() {
                worker.reset();
            }
            if matches!(self.phase, Phase::Listening(_)) {
                self.phase = Phase::Idle;
                self.set_state("idle");
            }
        }
    }

    /// 调试开关关闭、令牌到期或重开换代时：立即作废旧代数字音频喂帧，并中止仍在执行的旧代模拟轮次，
    /// 绝不影响真实用户对话轮次。
    pub(super) async fn on_debug_generation_changed(
        &mut self,
        socket: &mut crate::link::Link,
        current_gen: u64,
    ) -> Result<(), String> {
        self.shared.sync_bench_windows();
        let feed_auth = self
            .digital_feed
            .as_ref()
            .and_then(|f| f.auth)
            .or(self.next_turn_debug_auth);
        if let Some(grant) = feed_auth
            && grant.generation != current_gen
        {
            let err = match self.shared.debug_gate.verify_grant(grant) {
                Err(gate_err) => Self::inject_error_from_gate(gate_err),
                Ok(()) => crate::InjectTurnError::conflict(
                    "inject_audio_cancelled",
                    "调试令牌已更换，数字音频注入中止",
                ),
            };
            self.cancel_digital_feed_with_error(err);
        } else if (self.digital_feed.is_some()
            || self.next_turn_is_digital
            || self.pending_digital_ack.is_some())
            && !self
                .shared
                .is_bench_window_active_for_session(self.device_id, self.session_id)
        {
            self.cancel_digital_feed("测试时间窗已关闭，数字音频注入中止");
        }
        if self
            .listen
            .paused
            .as_ref()
            .is_some_and(|t| t.debug_auth_generation.is_some_and(|g| g != current_gen))
        {
            self.abandon_paused(socket, "调试开关已关闭或令牌已更换")
                .await?;
        }
        if self
            .turn
            .as_ref()
            .is_some_and(|t| t.debug_auth_generation.is_some_and(|g| g != current_gen))
        {
            self.interrupt_current(socket, "调试开关已关闭或令牌已更换")
                .await?;
            self.sync_trace_turn();
        }
        Ok(())
    }

    fn sync_pulse(&self) {
        let (phase, level) = self.shared.active_aggregate_pulse();
        self.shared.registry.pulse_changed(phase.as_deref(), level);
    }

    pub(super) fn set_state(&self, state: &str) {
        self.shared.state.set_state(self.session_id, state);
        self.sync_pulse();
    }

    pub(super) fn set_level(&self, level: u8) {
        self.shared.state.set_level(self.session_id, level);
        self.sync_pulse();
    }

    pub(super) fn event(&self, record: impl Into<EventRecord>) {
        self.shared.state.event_in_flow(record, self.trace_flow());
    }

    pub(super) fn stash_uncommitted_photo(&mut self, turn: &mut ActiveTurn) {
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            self.carried_photo = None;
            return;
        }
        if let Some(photo) = turn.pending_photo.take() {
            self.carried_photo.get_or_insert(photo);
        }
    }

    /// 暂停中的回答确定被打断并作废后，把更新后的历史（或尚未提交给任何说话人的视觉照片）交给等放行的插话轮。
    pub(super) fn sync_fresh_history_after_abandon_paused(&mut self) {
        self.sync_strip_images_epoch();
        if let Some(turn) = self.turn.as_ref()
            && let Ok(mut slot) = turn.repeatable_reply.lock()
        {
            *slot = self.last_repeatable_reply.clone();
        }
        let Some(conversation) = &self.conversation else {
            return;
        };
        if conversation.personal_context.is_none() {
            if let Some(turn) = self.turn.as_ref()
                && let Ok(mut slot) = turn.fresh_history.lock()
            {
                *slot = Some(self.history.clone());
            }
            return;
        }
        if let Some(turn) = self.turn.as_mut()
            && turn.kind == TurnKind::Answer
        {
            if turn.pending_photo.is_some() {
                self.carried_photo = None;
            } else if !turn.fast_stop
                && let Some(photo) = self.carried_photo.take()
            {
                if let Ok(mut slot) = turn.fresh_history.lock() {
                    *slot = Some(vec![photo.clone()]);
                }
                turn.pending_photo = Some(photo);
            }
        }
    }

    /// 字幕里有设备显示不出、MOSS 也补不上的字时记一条诊断（只记字数，不把原话/回复字符写入公共诊断事件，防泄露用户文本）。
    fn emit_glyph_gap_event(&mut self, undisplayable: Vec<char>, full_pack_ready: bool) {
        let fresh: Vec<char> = undisplayable
            .into_iter()
            .filter(|ch| self.screen.glyph_gaps_reported.insert(*ch))
            .collect();
        if fresh.is_empty() {
            return;
        }
        let count = fresh.len();
        let record = if full_pack_ready {
            EventRecord::warn(
                DiagCategory::Device,
                format!("小智屏幕字幕缺字：有 {count} 个生僻字符不在设备字库与全量补字库里，这些字不会显示"),
            )
            .hint("可能是表情符号或超大字符集罕见字，小智屏幕字库暂未收录")
        } else {
            EventRecord::warn(
                DiagCategory::Device,
                format!("小智屏幕字幕缺字：有 {count} 个生僻字不在设备字库里，全量补字库也没就位，这些字不会显示"),
            )
            .hint("在语音中心下载全量补字库后，生僻字会随字幕自动补给设备")
        };
        self.event(record);
    }

    /// 在阻塞线程池准备字幕缺字诊断与动态字模（纯基础字走内存快路径，不占 2-worker Tokio 音频线程）。
    async fn prepare_glyphs_async(
        &mut self,
        text: &str,
    ) -> Option<moss_xiaozhi_proto::GlyphPushPayload> {
        if !crate::glyph_font::GlyphFontService::needs_lookup(
            self.screen.text_font_cap.as_ref(),
            text,
        ) {
            return None;
        }
        let glyph_fonts = self.shared.glyph_fonts.clone();
        let cap = self.screen.text_font_cap.clone();
        let text_owned = text.to_owned();
        let (undisplayable, full_ready, glyph_push) = tokio::task::spawn_blocking(move || {
            glyph_fonts.prepare_text_glyphs(cap.as_ref(), &text_owned)
        })
        .await
        .unwrap_or_default();
        self.emit_glyph_gap_event(undisplayable, full_ready);
        glyph_push
    }

    pub(super) fn current_turn_silent(&self) -> bool {
        self.turn.as_ref().is_some_and(|turn| turn.device_silent)
    }

    pub(super) async fn send_stt(&mut self, socket: &mut crate::link::Link, text: String) -> bool {
        if self.current_turn_silent() {
            return true;
        }
        let glyph_push = self.prepare_glyphs_async(&text).await;
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        let sent = send_json(
            socket,
            &ServerMessage::Stt {
                session_id: self.session_id.into(),
                text: text.clone(),
                glyph_push,
            },
        )
        .await;
        if sent {
            self.screen.last_screen_stt = Some(text);
        }
        sent
    }

    pub(super) async fn send_stt_guarded(
        &mut self,
        socket: &mut crate::link::Link,
        text: String,
        guard: &crate::ConfirmedWriteGuard,
        marks_dispatched: bool,
    ) -> Result<bool, String> {
        if self.current_turn_silent() {
            return Ok(true);
        }
        let glyph_push = self.prepare_glyphs_async(&text).await;
        if !guard.can_write_now() {
            guard.mark_skipped_unsent();
            return Ok(false);
        }
        let sent = send_json_guarded(
            socket,
            &ServerMessage::Stt {
                session_id: self.session_id.into(),
                text: text.clone(),
                glyph_push,
            },
            Some((guard.clone(), marks_dispatched)),
        )
        .await?;
        if sent {
            self.screen.last_screen_stt = Some(text);
        }
        Ok(sent)
    }

    pub(super) async fn flush_pending_oled_preview(
        &mut self,
        socket: &mut crate::link::Link,
    ) -> Result<(), String> {
        let Some(card) = self.screen.pending_oled_preview.take() else {
            return Ok(());
        };
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(());
        }
        let guard = crate::ConfirmedWriteGuard {
            deadline: Instant::now() + self.shared.config.device_control_timeout,
            state: crate::ConfirmedWriteState::new(),
            permission: self.permission.clone(),
            skipped_unsent: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        if self.mqtt && !socket.audio_open() {
            let alert = ServerMessage::Alert {
                status: "雕刻预览".into(),
                message: card,
                emotion: "cool".into(),
            };
            let _ = send_json_guarded(socket, &alert, Some((guard, true))).await?;
            return Ok(());
        }
        let _ = self
            .send_stt_guarded(socket, format!("[预览] {card}"), &guard, true)
            .await?;
        Ok(())
    }

    pub(super) async fn tts(
        &mut self,
        socket: &mut crate::link::Link,
        state: TtsState,
        text: Option<String>,
    ) -> Result<(), String> {
        if self.current_turn_silent() {
            return Ok(());
        }
        let starting = matches!(state, TtsState::Start);
        let stopping = matches!(state, TtsState::Stop);
        let glyph_push = match (&state, text.as_deref()) {
            (TtsState::SentenceStart, Some(s)) => {
                self.screen.last_screen_stt = None;
                self.prepare_glyphs_async(s).await
            }
            _ => None,
        };
        let message = ServerMessage::Tts {
            session_id: self.session_id.into(),
            state,
            text,
            glyph_push,
        };
        if !send_json(socket, &message).await {
            return Err("发送失败".into());
        }
        if stopping {
            // 固件收到 tts stop 会把屏幕表情重置回 neutral，清空去重缓存确保后续场景切换必定下发
            self.screen.last_screen_emotion = None;
        }
        if starting {
            // n70 开口说话：全屏画风切到“说话”（听歌、完工、急停画面说话时保持）
            let scene = self
                .sticky_while_talking()
                .or(self.screen.turn_scene)
                .unwrap_or(crate::BotPose::Talking);
            self.show_screen(socket, scene, true).await?;
        }
        Ok(())
    }

    /// 一轮对话（WebSocket 一次连接 / 常连模式一次唤醒）结束：按设置排队记忆摘要与结构化提取。
    pub(super) fn conversation_closed(&self) {
        let Some(conversation) = &self.conversation else {
            return;
        };
        let end_ctx = ToolContext {
            device_id: self.device_id.to_owned(),
            session_id: self.session_id.to_owned(),
            requested_at: std::time::Instant::now(),
        };
        if let Some(personal) = &conversation.personal_context {
            let person_histories = personal.session_closed(
                &end_ctx,
                trace::background_llm(conversation, self.device_id, "按人记忆整理"),
            );
            if let Some(extraction) = &conversation.context_extraction {
                for (scope, person_history) in &person_histories {
                    extraction.session_closed_for_person(
                        &end_ctx,
                        Some(scope),
                        person_history,
                        trace::background_llm(conversation, self.device_id, "长期记忆提取"),
                    );
                }
            }
        } else {
            // n57 / n203: structured NV19 retrieval or extraction replaces the NV10 whole-summary
            // rewrite; never run background summary LLM calls into `voice_memory` when NV19
            // retrieval already suppresses reading it.
            let nv19_active = conversation
                .context_extraction
                .as_ref()
                .is_some_and(|e| e.extractor.enabled())
                || conversation
                    .context_retrieval
                    .as_ref()
                    .is_some_and(|r| r.retriever.enabled());
            if let Some(memory) = conversation.memory.as_ref().filter(|_| !nv19_active)
                && !self.memory_history.is_empty()
            {
                memory.queue_summary(
                    self.device_id,
                    &self.memory_history,
                    trace::background_llm(conversation, self.device_id, "对话记忆摘要"),
                );
            }
            // NV19-03: independent of the NV10 summary; off unless the user enabled it.
            if let Some(extraction) = &conversation.context_extraction
                && !self.memory_history.is_empty()
            {
                extraction.session_closed(
                    &end_ctx,
                    &self.memory_history,
                    trace::background_llm(conversation, self.device_id, "长期记忆提取"),
                );
            }
        }
    }

    /// n71 常连模式结束这一轮对话：停下正在说的话与拾音，关语音通道（`notify` 时让设备也关），
    /// 做与 WebSocket 断开相同的记忆收尾，控制通道与设备在线状态保持不变。
    pub(super) async fn end_conversation(
        &mut self,
        socket: &mut crate::link::Link,
        reason: &str,
        notify: bool,
    ) -> Result<(), String> {
        self.cancel_digital_feed("会话结束，数字音频注入中止");
        if let Some(music) = self.music.as_mut() {
            music.cancel(&mut self.pump);
        }
        self.music_failed = false;
        // 先收尾在途轮次的完整过程记录与耗时，再清空 self.turn，避免常连结束时漏记 turn_end 与合成语音
        self.finish_timing("disconnected");
        if self.speaking_timer_turn.take().is_some()
            && let Some(front) = self.pending_timers.front_mut()
        {
            front.retry_after = None;
        }
        self.turn = None;
        self.listen.paused = None;
        self.listen.paused_waits_for_model = false;
        if let Some(task) = self.listen.stop_check.take() {
            task.abort();
        }
        // 后台查询属于这一场对话：中止（丢弃即中止）并清掉待播结果，不带进下一场
        self.bg.background.clear();
        self.bg.background_ready.clear();
        self.bg.reporting = None;
        self.carried_photo = None;
        self.pump.clear();
        self.listen.hold_check = None;
        self.pending_listen_stop = false;
        if let Some(worker) = self.vad_worker.as_mut() {
            worker.reset();
        }
        self.listen.playback_started = None;
        self.phase = Phase::Idle;
        self.set_state("idle");
        socket.end_audio(self.session_id, notify);
        self.shared
            .state
            .set_audio_channel_open(self.session_id, socket.audio_open());
        if self.permission.load(std::sync::atomic::Ordering::Acquire) {
            self.conversation_closed();
        }
        self.history.clear();
        self.memory_history.clear();
        self.last_repeatable_reply = None;
        self.last_verified_person = None;
        self.listen.last_silenced_utterance = None;
        self.camera_sticky.clear();
        self.tts_prefetch_disabled.reset();
        self.event(format!("这一轮对话结束（{reason}），设备保持常连在线"));
        Ok(())
    }

    /// n150 计时提醒首帧音频实际发往设备后正式出队并记“正在播报”事件。
    pub(super) fn confirm_timer_spoken(&mut self, turn_number: u64) {
        if self.speaking_timer_turn == Some(turn_number) {
            self.speaking_timer_turn = None;
            if let Some(timer) = self.pending_timers.pop_front() {
                self.shared.state.event_in_flow(
                    EventRecord::info(
                        DiagCategory::Device,
                        format!("计时提醒已到期，正在播报：{}", timer.speech),
                    )
                    .app_log_text("计时提醒已到期，正在播报")
                    .source(crate::DiagSource::Xiaozhi),
                    device_flow(self.device_id),
                );
            }
        }
    }

    /// n150 计时提醒轮在真正开口发首帧前被打断或合成失败：保留在队首等待重播，超过次数上限则出队并记警告。
    pub(super) fn requeue_unspoken_timer(&mut self, turn_number: u64) {
        if self.speaking_timer_turn != Some(turn_number) {
            return;
        }
        self.speaking_timer_turn = None;
        let Some(front) = self.pending_timers.front_mut() else {
            return;
        };
        front.attempts = front.attempts.saturating_add(1);
        if front.attempts >= MAX_TIMER_ATTEMPTS {
            if let Some(dropped) = self.pending_timers.pop_front() {
                self.shared.state.event_in_flow(
                    EventRecord::warn(
                        DiagCategory::Device,
                        format!(
                            "计时提醒已到期（连续 {} 次被打断或合成失败，未播报）：{}",
                            dropped.attempts, dropped.speech
                        ),
                    )
                    .app_log_text(format!(
                        "计时提醒已到期（连续 {} 次被打断或合成失败，未播报）",
                        dropped.attempts
                    ))
                    .source(crate::DiagSource::Xiaozhi),
                    device_flow(self.device_id),
                );
            }
        } else {
            front.retry_after = Some(Instant::now() + TIMER_RETRY_BACKOFF);
        }
    }

    /// n150 待重试计时提醒的下一次唤醒时刻（没有退避中的提醒时为 `None`）。
    fn timer_retry_deadline(&self, socket: &crate::link::Link) -> Option<Instant> {
        if self.busy() || (self.mqtt && !socket.audio_open()) || self.conversation.is_none() {
            return None;
        }
        self.pending_timers
            .front()
            .and_then(|timer| timer.retry_after)
    }

    /// r77 / n144 / n150 到点计时提醒播报：
    /// 空闲或自动聆听下用户未在说话/识别时可播，绝不打断正在进行的对话；真正开口发首帧前不出队。
    pub(super) async fn deliver_due_timers(
        &mut self,
        socket: &mut crate::link::Link,
    ) -> Result<(), String> {
        if self.pending_timers.is_empty() {
            return Ok(());
        }
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            self.flush_unplayed_timers_log_only("设备授权已撤销");
            return Ok(());
        }
        if self.busy()
            || self.timer_listening_occupied()
            || self.music.as_ref().is_some_and(|m| m.active())
        {
            return Ok(());
        }
        if (self.mqtt && !socket.audio_open()) || self.conversation.is_none() {
            let Some(speech) = self.pending_timers.front().map(|t| t.speech.clone()) else {
                return Ok(());
            };
            let alert = ServerMessage::Alert {
                status: "计时提醒".into(),
                message: speech.clone(),
                emotion: "happy".into(),
            };
            // n163 常连待机：固件支持就让设备直接说出提醒，后台合成，用不了时自动改发这条屏幕提示
            if self.spawn_standby_notify(socket, &speech, &alert) {
                let _ = self.pending_timers.pop_front();
                self.shared.state.event_in_flow(
                    EventRecord::info(
                        DiagCategory::Device,
                        format!("计时提醒已到期（常连待机：先试让设备直接说出来，用不了改发屏幕提示）：{speech}"),
                    )
                    .app_log_text("计时提醒已到期（常连待机待播报）")
                    .source(crate::DiagSource::Xiaozhi),
                    device_flow(self.device_id),
                );
                return Ok(());
            }
            if !send_json(socket, &alert).await {
                let _ = self.pending_timers.pop_front();
                self.shared.state.event_in_flow(
                    EventRecord::warn(
                        DiagCategory::Device,
                        format!(
                            "计时提醒已到期（设备 {} 发送失败，未播报）：{speech}",
                            self.device_id
                        ),
                    )
                    .app_log_text(format!(
                        "计时提醒已到期（设备 {} 发送失败，未播报）",
                        self.device_id
                    ))
                    .source(crate::DiagSource::Xiaozhi),
                    device_flow(self.device_id),
                );
                return Err("发送失败".into());
            }
            let _ = self.pending_timers.pop_front();
            self.shared.state.event_in_flow(
                EventRecord::info(
                    DiagCategory::Device,
                    format!("计时提醒已到期（已在屏幕提示）：{speech}"),
                )
                .app_log_text("计时提醒已到期（已在屏幕提示）")
                .source(crate::DiagSource::Xiaozhi),
                device_flow(self.device_id),
            );
            return Ok(());
        }
        let Some(front) = self.pending_timers.front() else {
            return Ok(());
        };
        if front.retry_after.is_some_and(|at| Instant::now() < at) {
            return Ok(());
        }
        let speech = front.speech.clone();
        self.start_turn(
            TurnInput::Say {
                text: speech,
                close: false,
            },
            TurnKind::Notice,
        );
        if let Some(turn) = self.turn.as_mut() {
            turn.is_timer_reminder = true;
            self.speaking_timer_turn = Some(turn.turn_number);
        }
        Ok(())
    }

    fn flush_unplayed_timers_log_only(&mut self, reason: &str) {
        self.speaking_timer_turn = None;
        while let Some(timer) = self.pending_timers.pop_front() {
            self.shared.state.event_in_flow(
                EventRecord::warn(
                    DiagCategory::Device,
                    format!(
                        "计时提醒已到期（设备 {} {reason}，未播报）：{}",
                        self.device_id, timer.speech
                    ),
                )
                .app_log_text(format!(
                    "计时提醒已到期（设备 {} {reason}，未播报）",
                    self.device_id
                ))
                .source(crate::DiagSource::Xiaozhi),
                device_flow(self.device_id),
            );
        }
    }

    /// n150 会话即将关闭或授权撤销时处理排队未播的到点提醒：
    /// WebSocket 正常关闭前先发屏幕 `Alert` 再断开并记事件；连接已断或授权撤销则记警告事件，不静默丢失。
    pub(super) async fn flush_unplayed_timers_on_close(
        &mut self,
        socket: &mut crate::link::Link,
        reason: &str,
    ) {
        self.speaking_timer_turn = None;
        let mut can_alert = !self.mqtt
            && self.permission.load(std::sync::atomic::Ordering::Acquire)
            && !matches!(
                reason,
                "设备关闭了连接"
                    | "连接出错"
                    | "发送失败"
                    | "设备授权已撤销"
                    | "心跳超时，设备无响应"
                    | "设备无响应（可能已断电或断开 Wi-Fi）"
            );
        while let Some(timer) = self.pending_timers.pop_front() {
            if can_alert {
                let alert = ServerMessage::Alert {
                    status: "计时提醒".into(),
                    message: timer.speech.clone(),
                    emotion: "happy".into(),
                };
                if send_json(socket, &alert).await {
                    self.shared.state.event_in_flow(
                        EventRecord::info(
                            DiagCategory::Device,
                            format!(
                                "计时提醒已到期（连接即将关闭，已在屏幕提示）：{}",
                                timer.speech
                            ),
                        )
                        .app_log_text("计时提醒已到期（连接即将关闭，已在屏幕提示）")
                        .source(crate::DiagSource::Xiaozhi),
                        device_flow(self.device_id),
                    );
                    continue;
                }
                can_alert = false;
            }
            self.shared.state.event_in_flow(
                EventRecord::warn(
                    DiagCategory::Device,
                    format!(
                        "计时提醒已到期（设备 {} {reason}，未播报）：{}",
                        self.device_id, timer.speech
                    ),
                )
                .app_log_text(format!(
                    "计时提醒已到期（设备 {} {reason}，未播报）",
                    self.device_id
                ))
                .source(crate::DiagSource::Xiaozhi),
                device_flow(self.device_id),
            );
        }
    }

    /// 会话循环；返回断开原因。
    pub(super) async fn run(
        &mut self,
        socket: &mut crate::link::Link,
        requests: &mut tokio::sync::mpsc::UnboundedReceiver<crate::DeviceRequest>,
    ) -> String {
        let mut shutdown = self.shared.shutdown.clone();
        let mut debug_gen_rx = self.shared.debug_gate.subscribe_generation();
        let idle_timeout = self.shared.config.idle_timeout;
        let mut requests_closed = false;
        if let Err(reason) = self.start_device_mcp(socket).await {
            return reason;
        }
        loop {
            if *shutdown.borrow() {
                return "内置语音服务已停止".into();
            }
            self.sync_link_inbound(socket);
            if self.drain_skipped_unsent_confirmed() {
                return "设备授权已撤销".into();
            }
            let now = Instant::now();
            if let Err(reason) = self
                .flush_non_mcp_deferred_previews_if_due(socket, now)
                .await
            {
                return reason;
            }
            if self
                .device_mcp
                .as_ref()
                .is_some_and(|d| d.has_expired_control(now))
                || self.pending_ws_ack.iter().any(|item| now >= item.deadline)
                || self
                    .pending_mqtt_flush
                    .iter()
                    .any(|item| now >= item.deadline)
            {
                return "设备无响应（可能已断电或断开 Wi-Fi）".into();
            }
            if self.probe_deadline.is_some_and(|deadline| now >= deadline) {
                return "心跳超时，设备无响应".into();
            }
            if self.prune_stalled_device_mcp() {
                return "设备无响应（可能已断电或断开 Wi-Fi）".into();
            }
            let non_mcp_preview_wake = self.next_non_mcp_preview_fallback_wake();
            let mcp_pending_deadline = [
                self.device_mcp.as_ref().and_then(DeviceMcp::next_expiry),
                self.pending_ws_ack.iter().map(|item| item.deadline).min(),
                self.pending_mqtt_flush
                    .iter()
                    .map(|item| item.deadline)
                    .min(),
                non_mcp_preview_wake,
            ]
            .into_iter()
            .flatten()
            .min();
            let probe_wake = if let Some(deadline) = self.probe_deadline {
                Some(deadline)
            } else if self.can_probe_liveness() {
                Some(self.last_inbound + self.shared.config.liveness_probe_interval)
            } else {
                None
            };
            let deadline = match &self.phase {
                Phase::Speaking { next, .. } => *next,
                // 对话任务有自己的超时（识别 / 合成 30 秒，大模型 120 秒），等待期间不算空闲
                Phase::Thinking => self
                    .turn
                    .as_ref()
                    .and_then(|turn| turn.hold)
                    .map_or_else(|| Instant::now() + Duration::from_secs(3600), |(at, _)| at),
                // n71 常连模式没在对话（语音通道关着）时不算空闲，设备一直在线
                _ if !socket.audio_open()
                    && self.turn.is_none()
                    && self.listen.paused.is_none() =>
                {
                    Instant::now() + Duration::from_secs(3600)
                }
                _ => self.last_activity + idle_timeout,
            };
            let hold_deadline = match &self.phase {
                Phase::Listening(listening) => listening.hold_deadline,
                _ => None,
            };
            let preview_hold_deadline = self.screen.preview_hold.as_ref().map(|h| h.next_refresh);
            let music_hud_deadline = self.screen.music_hud.as_ref().map(|m| m.next_refresh);
            // 加工结束播报与副屏 HUD 用固定节拍（不随消息重置），否则 realtime 一直上传音频时永远轮不到
            let job_deadline = self.notices.next_job_poll;
            let report_deadline = self.background_report_deadline(socket);
            let timer_retry_deadline = self.timer_retry_deadline(socket);
            let bench_window_deadline = self
                .shared
                .bench_window_deadline_for_session(self.device_id, self.session_id);
            let digital_feed_deadline = self.digital_feed.as_ref().map(|f| f.next_at);
            // 按顺序检查（biased）：对话任务的事件先于它发出的设备工具调用处理，设备看到的顺序与任务一致
            // （先 stt 再 tools/call）；设备消息先于播放定时器，打断不被积压的播放拍延迟。
            let result = tokio::select! {
                biased;
                _ = shutdown.changed() => return "内置语音服务已停止".into(),
                Ok(()) = debug_gen_rx.changed() => {
                    let current_gen = *debug_gen_rx.borrow_and_update();
                    self.on_debug_generation_changed(socket, current_gen).await
                },
                _ = self.shared.bench_window_changed.notified() => {
                    self.shared.sync_bench_windows();
                    if (self.digital_feed.is_some()
                        || self.next_turn_is_digital
                        || self.pending_digital_ack.is_some())
                        && !self
                            .shared
                            .is_bench_window_active_for_session(self.device_id, self.session_id)
                    {
                        self.cancel_digital_feed("测试时间窗已关闭，数字音频注入中止");
                    }
                    Ok(())
                },
                _ = async {
                    match bench_window_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.shared.sync_bench_windows();
                    if (self.digital_feed.is_some()
                        || self.next_turn_is_digital
                        || self.pending_digital_ack.is_some())
                        && !self
                            .shared
                            .is_bench_window_active_for_session(self.device_id, self.session_id)
                    {
                        self.cancel_digital_feed("测试时间窗已到期关闭，数字音频注入中止");
                    }
                    Ok(())
                },
                frame = async {
                    match self.vad_worker.as_mut() {
                        Some(worker) => worker.next().await,
                        None => std::future::pending().await,
                    }
                } => self.on_vad_result(socket, frame).await,
                _ = async {
                    match digital_feed_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => self.tick_digital_feed(socket).await,
                event = next_turn_event(&mut self.turn) => self.on_turn_event(socket, event).await,
                interim = next_listening_interim(&mut self.phase) => self.on_interim(socket, interim).await,
                incoming = socket.recv() => match incoming {
                    Some(Ok(Message::Binary(data))) => {
                        self.note_inbound();
                        self.on_binary(socket, &data).await
                    }
                    Some(Ok(Message::Text(text))) => {
                        self.note_inbound();
                        self.on_text(socket, text.as_str()).await
                    }
                    Some(Ok(Message::Pong(data))) => {
                        self.note_inbound();
                        self.on_ws_pong(socket, &data).await
                    }
                    Some(Ok(Message::Close(_))) => return "设备关闭了连接".into(),
                    None => return socket.close_reason().into(),
                    Some(Ok(_)) => {
                        self.note_inbound();
                        Ok(())
                    }
                    Some(Err(_)) => return "连接出错".into(),
                },
                (paused_at, outcome) = next_listening_hold_check(&mut self.listen.hold_check) => self.on_hold_check_done(socket, paused_at, outcome).await,
                (stop, stop_bench) = next_stop_check(&mut self.listen.stop_check) => {
                    let (stop_text, stop_pcm) = match stop {
                        Some((text, pcm)) => (Some(text), Some(pcm)),
                        None => (None, None),
                    };
                    self.on_stop_check_done(socket, stop_text, stop_pcm, crate::conversation::FastStopSource::Recheck, stop_bench).await
                },
                call = next_device_call(&mut self.device_mcp) => self.forward_device_call(socket, call).await,
                request = async {
                    if requests_closed {
                        std::future::pending().await
                    } else {
                        requests.recv().await
                    }
                } => match request {
                    Some(request) => self.on_device_request(socket, request).await,
                    None => {
                        requests_closed = true;
                        Ok(())
                    }
                },
                _ = async {
                    match hold_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => self.on_hold_expired(socket).await,
                _ = async {
                    match preview_hold_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => self.on_preview_hold_tick(socket).await,
                _ = async {
                    match music_hud_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => self.on_music_hud_tick(socket).await,
                _ = tokio::time::sleep_until(deadline) => {
                    match self.phase {
                        Phase::Speaking { .. } => self.tick(socket).await,
                        Phase::Thinking => {
                            self.check_release();
                            Ok(())
                        }
                        _ => self.on_idle(socket).await,
                    }
                }
                _ = tokio::time::sleep_until(job_deadline) => self.poll_jobs(socket).await,
                (flush_res, item) = next_mqtt_flush(&mut self.pending_mqtt_flush) => {
                    match flush_res {
                        Ok(()) => {
                            if !item.ack.is_closed() {
                                if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
                                    let sent = item.content_sent && item.guard.was_dispatched();
                                    self.pending_close_acks.push((sent, item.ack));
                                    return "设备授权已撤销".into();
                                }
                                if !item.guard.was_dispatched()
                                    && item.guard.skipped_unsent.load(std::sync::atomic::Ordering::Acquire)
                                {
                                    let _ = item.ack.send(Err(format!(
                                        "设备 {} 控制等待超时，请求未下发（当前会话尚未断开）",
                                        self.device_id
                                    )));
                                    Ok(())
                                } else {
                                    self.complete_deferred_oled_or_ack(
                                        socket,
                                        item.deferred_oled_card,
                                        item.delivery,
                                        &item.guard,
                                        item.ack,
                                    )
                                    .await
                                }
                            } else {
                                Ok(())
                            }
                        }
                        Err(_) => {
                            if !item.ack.is_closed() {
                                let sent = item.content_sent && item.guard.was_dispatched();
                                self.pending_close_acks.push((sent, item.ack));
                            }
                            Err("发送失败".into())
                        }
                    }
                },
                _ = async {
                    match mcp_pending_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    let now = Instant::now();
                    if self.drain_skipped_unsent_confirmed() {
                        return "设备授权已撤销".into();
                    }
                    if let Err(reason) = self
                        .flush_non_mcp_deferred_previews_if_due(socket, now)
                        .await
                    {
                        return reason;
                    }
                    if self
                        .device_mcp
                        .as_ref()
                        .is_some_and(|d| d.has_expired_control(now))
                        || self
                            .pending_ws_ack
                            .iter()
                            .any(|item| now >= item.deadline)
                        || self
                            .pending_mqtt_flush
                            .iter()
                            .any(|item| now >= item.deadline)
                        || self.prune_stalled_device_mcp()
                    {
                        return "设备无响应（可能已断电或断开 Wi-Fi）".into();
                    }
                    Ok(())
                },
                _ = async {
                    match probe_wake {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.sync_link_inbound(socket);
                    let now = Instant::now();
                    if self.probe_deadline.is_some_and(|deadline| now >= deadline) {
                        return "心跳超时，设备无响应".into();
                    }
                    if self.probe_deadline.is_none()
                        && self.can_probe_liveness()
                        && now >= self.last_inbound + self.shared.config.liveness_probe_interval
                    {
                        self.send_liveness_probe(socket).await
                    } else {
                        Ok(())
                    }
                },
                _ = async {
                    match report_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => Ok(()),
                _ = async {
                    match timer_retry_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => Ok(()),
                (question, outcomes) = next_background_done(&mut self.bg.background) => {
                    self.background_done(question, &outcomes);
                    Ok(())
                }
            };
            if let Err(reason) = result {
                return reason;
            }
            self.sync_trace_turn();
            // n71 / n146 常连模式：先处理退出收尾（发 goodbye、关语音通道），绝不让后台播报或计时提醒
            // 抢在 goodbye 前开启新语音轮次或把到点提醒吞掉；通道关闭后再让计时提醒按待机屏幕 Alert 投递。
            if let Some(reason) = self.pending_goodbye.take()
                && let Err(reason) = self.end_conversation(socket, &reason, true).await
            {
                return reason;
            }
            self.deliver_background(socket);
            if let Err(reason) = self.deliver_due_timers(socket).await {
                return reason;
            }
        }
    }
}

async fn next_mqtt_flush(
    flushes: &mut Vec<PendingMqttFlush>,
) -> (Result<(), oneshot::error::RecvError>, PendingMqttFlush) {
    if flushes.is_empty() {
        return std::future::pending().await;
    }
    std::future::poll_fn(|cx| {
        for idx in 0..flushes.len() {
            if let std::task::Poll::Ready(res) = std::pin::Pin::new(&mut flushes[idx].rx).poll(cx) {
                let item = flushes.swap_remove(idx);
                return std::task::Poll::Ready((res, item));
            }
        }
        std::task::Poll::Pending
    })
    .await
}

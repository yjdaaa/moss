use super::*;

impl Turn {
    pub(super) fn timing(&self, stage: &'static str) {
        if !self
            .measured
            .lock()
            .map(|mut stages| stages.insert(stage))
            .unwrap_or(false)
        {
            return;
        }
        self.send(TurnEvent::Timing {
            stage,
            ms: self.started.elapsed().as_millis() as u64,
        });
    }
    pub(super) fn timing_overwrite(&self, stage: &'static str) {
        self.send(TurnEvent::TimingOverwrite {
            stage,
            ms: self.started.elapsed().as_millis() as u64,
        });
    }
    pub(super) fn mark_reply_text_started(&self) {
        let mut guard = self.speech_gate.lock().unwrap_or_else(|p| p.into_inner());
        guard.reply_text_started = true;
    }

    pub(super) fn mark_reply_or_filler_started(&self) {
        let mut guard = self.speech_gate.lock().unwrap_or_else(|p| p.into_inner());
        guard.reply_or_filler_started = true;
    }

    /// 在同一把锁里判断并占位：等待提示还没发时记下“垫话已开始”并返回 `true`，
    /// 否则返回 `false`。避免先查后设之间计时器把等待提示插进来，两者叠播（n211）
    pub(super) fn claim_filler_unless_wait_cue(&self) -> bool {
        let mut guard = self.speech_gate.lock().unwrap_or_else(|p| p.into_inner());
        if guard.wait_cue_sent {
            return false;
        }
        guard.reply_or_filler_started = true;
        true
    }

    pub(super) fn wait_cue_sent(&self) -> bool {
        self.speech_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .wait_cue_sent
    }

    pub(super) fn pick_phrase(&self, group: PhraseGroup) -> &'static str {
        self.phrase_picker.pick(group)
    }

    pub(super) fn spawn_wait_cue_timer(&self) -> Option<AbortOnDrop<()>> {
        if self.device_silent || self.conversation.wait_cue_style() == WaitCueStyle::Off {
            return None;
        }
        let delay = self.conversation.settings.wait_cue_delay;
        let grace = self.conversation.settings.wait_cue_grace;
        let conversation = self.conversation.clone();
        let tts_generation = self.tts.generation;
        let gate = self.gate.clone();
        let speech_gate = self.speech_gate.clone();
        let phrase_picker = self.phrase_picker.clone();
        let events = self.events.clone();
        let turn_trace = self.turn_trace.clone();
        let context = self.context.clone();
        let trace_on = self.trace_on();
        let handle = tokio::spawn(async move {
            if let Some(mut release) = gate.as_ref().map(|g| g.release.clone())
                && release.wait_for(|released| *released).await.is_err()
            {
                return;
            }
            tokio::time::sleep(delay).await;
            let active_style = || {
                if gate
                    .as_ref()
                    .is_some_and(|g| !*g.release.borrow() || g.tool_latch.is_abandoned())
                {
                    WaitCueStyle::Off
                } else {
                    conversation.wait_cue_style()
                }
            };
            if active_style() == WaitCueStyle::Off {
                return;
            }
            let wait_grace = {
                let state = speech_gate.lock().unwrap_or_else(|p| p.into_inner());
                if state.reply_or_filler_started || state.wait_cue_sent {
                    return;
                }
                state.reply_text_started && !grace.is_zero()
            };
            let waited = if wait_grace {
                tokio::time::sleep(grace).await;
                delay.saturating_add(grace)
            } else {
                delay
            };
            {
                let state = speech_gate.lock().unwrap_or_else(|p| p.into_inner());
                if state.reply_or_filler_started || state.wait_cue_sent {
                    return;
                }
            }
            let final_style = active_style();
            let (cue_text, pcm, trace_label) = match final_style {
                WaitCueStyle::Tone => (
                    None,
                    generate_thinking_tone_pcm(conversation.downlink_sample_rate()),
                    THINKING_WAIT_CUE_TONE_LABEL,
                ),
                WaitCueStyle::Voice => {
                    let Some((picked, pcm)) =
                        phrase_picker.pick_ready(PhraseGroup::ThinkingWaitCue, |text| {
                            conversation.cached_speech_if_ready_for_generation(text, tts_generation)
                        })
                    else {
                        return;
                    };
                    (Some(picked.to_owned()), pcm, picked)
                }
                WaitCueStyle::Off => return,
            };
            let should_send = {
                let mut state = speech_gate.lock().unwrap_or_else(|p| p.into_inner());
                if state.reply_or_filler_started || state.wait_cue_sent {
                    false
                } else {
                    state.wait_cue_sent = true;
                    let _ = events.send(TurnEvent::WaitCue {
                        style: final_style,
                        text: cue_text,
                        pcm,
                    });
                    true
                }
            };
            if should_send && trace_on {
                let data = serde_json::json!({
                    "style": final_style.as_str(),
                    "text": trace_label,
                    "delay_ms": waited.as_millis() as u64,
                    "grace_extended": wait_grace,
                    "cached": final_style == WaitCueStyle::Voice,
                });
                if let Some(ref tt) = turn_trace {
                    let _ = tt.emit(&context, "wait_cue", data);
                } else {
                    let _ = events.send(TurnEvent::Trace {
                        kind: "wait_cue",
                        data,
                    });
                }
            }
        });
        Some(AbortOnDrop::new(handle))
    }

    pub(super) fn send(&self, event: TurnEvent) {
        if matches!(
            event,
            TurnEvent::Speech { .. }
                | TurnEvent::TextReply(_)
                | TurnEvent::PlayMusic { .. }
                | TurnEvent::Closing
                | TurnEvent::NotForMe
                | TurnEvent::Ignored
                | TurnEvent::Done { .. }
        ) {
            let mut guard = self.speech_gate.lock().unwrap_or_else(|p| p.into_inner());
            guard.reply_or_filler_started = true;
            let _ = self.events.send(event);
            return;
        }
        let _ = self.events.send(event);
    }

    pub(super) fn fallback_model_name(&self) -> Option<String> {
        self.tts
            .fallback_tts
            .as_ref()
            .and_then(|fb| fb.model_name())
    }

    pub(super) fn note_rate_limit_disable_prefetch(&self, category: TtsFailureCategory) {
        if category == TtsFailureCategory::RateLimit
            && self.tts_prefetch_disabled.disable_for_cooldown()
        {
            self.send(TurnEvent::Warning(ProviderError::with_category(
                moss_voice_providers::DiagCategory::Quota,
                "主语音合成触发并发或限流，本会话已停用下一句提前合成（改为逐句合成，本轮对话结束或冷却后自动恢复）",
            )));
        }
    }

    pub(super) fn emit_fallback_warning(
        &self,
        error: &ProviderError,
        category: TtsFailureCategory,
        sentence: &str,
        fallback_model: Option<&str>,
    ) {
        let model_note = fallback_model
            .map(|m| format!("（{m}）"))
            .unwrap_or_default();
        let summary = clip_tts_summary(sentence, 40);
        let prefix = format!(
            "主语音合成失败（类别：{}），本句及本轮剩余句子已自动降级为本地语音合成{model_note}；原因：",
            category.label()
        );
        let mut warned = error.clone().prefixed(&prefix);
        // 原文摘要放入 detail（前端事件面板可见，但不镜像到运行日志 moss.log）
        let summary_detail = format!("原文摘要：「{summary}」");
        let combined = match warned.detail.take() {
            Some(existing) if !existing.trim().is_empty() => {
                format!("{summary_detail}；{existing}")
            }
            _ => summary_detail,
        };
        warned.detail = Some(moss_voice_providers::scrub_diagnostic_text(&combined));
        self.send(TurnEvent::Warning(warned));
    }

    pub(super) async fn speak_fixed(&self, text: &str) -> bool {
        self.timing("first_synthesis_start");
        let use_pinned_fallback = self
            .tts_fallen_back
            .load(std::sync::atomic::Ordering::Acquire)
            && self.tts.fallback_tts.is_some();
        let index = self.next_sentence(text, true, use_pinned_fallback);
        let began = Instant::now();
        if use_pinned_fallback && let Some(fallback) = self.tts.fallback_tts.clone() {
            match Conversation::synthesize_fixed_fallback(&fallback, text).await {
                Ok(pcm) => {
                    self.timing("first_synthesis_ready");
                    self.trace_tts_ready(index, began);
                    self.send(TurnEvent::RuntimeModelFallback("tts"));
                    self.send(TurnEvent::TtsFallback {
                        model: self.fallback_model_name(),
                        failure_category: None,
                    });
                    self.send(TurnEvent::Speech {
                        text: text.to_owned(),
                        pcm,
                        display_subtitle: None,
                    });
                    self.send(TurnEvent::SentenceEnd);
                    return true;
                }
                Err(error) => {
                    self.trace_tts_failed(index, text, began, &error, false, None);
                    self.send(TurnEvent::Failed(error));
                    self.send(TurnEvent::TextReply(text.to_owned()));
                    return false;
                }
            }
        }
        match self
            .conversation
            .cached_speech_detailed_with(text, &self.tts)
            .await
        {
            Ok((pcm, primary_err)) => {
                if let Some(primary_err) = primary_err {
                    self.tts_fallen_back
                        .store(true, std::sync::atomic::Ordering::Release);
                    self.send(TurnEvent::RuntimeModelFallback("tts"));
                    let category = classify_tts_failure(&primary_err);
                    let model = self.fallback_model_name();
                    self.trace_tts_failed(index, text, began, &primary_err, true, Some(category));
                    self.emit_fallback_warning(&primary_err, category, text, model.as_deref());
                    self.note_rate_limit_disable_prefetch(category);
                    self.send(TurnEvent::TtsFallback {
                        model,
                        failure_category: Some(category),
                    });
                }
                self.timing("first_synthesis_ready");
                self.trace_tts_ready(index, began);
                self.send(TurnEvent::Speech {
                    text: text.to_owned(),
                    pcm,
                    display_subtitle: None,
                });
                self.send(TurnEvent::SentenceEnd);
                true
            }
            Err(error) => {
                let category = classify_tts_failure(&error);
                self.trace_tts_failed(index, text, began, &error, false, Some(category));
                self.note_rate_limit_disable_prefetch(category);
                self.send(TurnEvent::Failed(error));
                self.send(TurnEvent::TextReply(text.to_owned()));
                false
            }
        }
    }

    /// 新开始合成一句（`fixed` 为固定话术）：返回它在本轮是第几句；记录打开时写“开始合成第 N 句”。
    pub(super) fn next_sentence(&self, text: &str, fixed: bool, fallback: bool) -> u32 {
        let index = self
            .tts_sentences
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        self.trace_tts_start(index, text, fixed, fallback);
        index
    }

    pub(super) fn trace_tts_start(&self, index: u32, text: &str, fixed: bool, fallback: bool) {
        let fallback_model = fallback.then(|| self.fallback_model_name()).flatten();
        self.emit_trace(
            "tts_start",
            serde_json::json!({
                "index": index,
                "text": text,
                "fixed": fixed,
                "fallback": fallback,
                "fallback_model": fallback_model,
            }),
        );
    }

    pub(super) fn trace_tts_ready(&self, index: u32, began: Instant) {
        self.emit_trace(
            "tts_ready",
            serde_json::json!({
                "index": index,
                "elapsed_ms": began.elapsed().as_millis() as u64,
            }),
        );
    }

    pub(super) fn trace_tts_failed(
        &self,
        index: u32,
        text: &str,
        began: Instant,
        error: &ProviderError,
        fallback: bool,
        failure_category: Option<TtsFailureCategory>,
    ) {
        let category = failure_category.unwrap_or_else(|| classify_tts_failure(error));
        let fallback_model = fallback.then(|| self.fallback_model_name()).flatten();
        self.emit_trace(
            "tts_failed",
            serde_json::json!({
                "index": index,
                "text": text,
                "error": error.to_string(),
                "failure_category": category.as_str(),
                "failure_category_label": category.label(),
                "elapsed_ms": began.elapsed().as_millis() as u64,
                "fallback": fallback,
                "fallback_model": fallback_model,
            }),
        );
    }
}

use super::*;

impl Turn {
    /// 识别用户的话：有流式识别时取它的结果，失败则用整段音频再识别一次。
    pub(super) async fn transcribe(
        &self,
        pcm: &[i16],
        sample_rate: u32,
        stream: Option<AsrStream>,
    ) -> Result<String, ProviderError> {
        if let Some(stream) = stream {
            match stream.finish().await {
                Ok(text) => return Ok(text),
                Err(error) => self.send(TurnEvent::Warning(
                    error.prefixed("流式识别失败，改用整段识别："),
                )),
            }
        }
        self.pipeline.asr.transcribe(pcm, sample_rate).await
    }

    /// 让模型生成一轮回复，边生成边切句合成，等句子都合成完才返回。返回（回复或错误，是否已朗读过内容，
    /// 送去朗读的正文）。正文已去掉 `<think>` 思考内容（n114）；大模型中途出错时，调用方用它把已经说出去的半句记进历史。
    pub(super) async fn generate(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        emotion_sent: &mut bool,
    ) -> (
        Result<moss_voice_providers::LlmReply, ProviderError>,
        bool,
        String,
    ) {
        let (reply, speaking) = self.generate_split(messages, tools, emotion_sent).await;
        let (streamed, spoke) = speaking.await;
        (reply, spoke, streamed)
    }

    /// 同 [`Self::generate`]，但大模型一回完就返回（n115）：还没合成完的句子作为 [`PendingSpeech`] 交给调用方，
    /// 回复带工具调用时可以先开跑工具、再一起等它，不用等开场白合成完。调用方必须在这一轮发出下一件事
    /// （下一次请求大模型、固定话术、结束）之前等完它。
    pub(super) async fn generate_split<'s>(
        &'s self,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        emotion_sent: &'s mut bool,
    ) -> (
        Result<moss_voice_providers::LlmReply, ProviderError>,
        PendingSpeech<'s>,
    ) {
        let (delta_tx, mut delta_rx) = unbounded_channel::<String>();
        let primary_llm = self.pipeline.llm.clone();
        let fallback_llm = self.pipeline.fallback_llm.clone();
        let has_images = messages.iter().any(|m| !m.images.is_empty());
        if has_images {
            self.failover_ledger.mark_had_images();
        }
        if self
            .gate
            .as_ref()
            .is_some_and(|g| g.tool_latch.is_abandoned())
        {
            self.failover_ledger.mark_cancelled();
        }
        let already_fallen_back = self
            .llm_fallen_back
            .load(std::sync::atomic::Ordering::Acquire)
            && fallback_llm.is_some();
        let use_fallback = already_fallen_back && !self.failover_ledger.had_images();
        let gate_already_released = self
            .gate
            .as_ref()
            .is_none_or(|g| *g.release.borrow() && !g.tool_latch.is_abandoned());
        let allow_search = !self.confirming_laser();
        let initial_wants_web_search = allow_search
            && if use_fallback {
                fallback_llm
                    .as_ref()
                    .is_some_and(|fb| fb.uses_native_web_search())
            } else {
                primary_llm.uses_native_web_search()
            };
        if has_images || initial_wants_web_search {
            self.laser_consent(|c| c.external());
        }
        if initial_wants_web_search && !gate_already_released {
            // 原生联网搜索会在服务端发起外网检索并计费，属外部副作用：抢跑轮次必须等 TurnGate 放行再请求大模型
            self.wait_release_for_web_search().await;
        }
        // 只允许已按外部内容处理的请求携带原生联网参数，避免开关热换漏标。
        let first_timeout = self
            .pipeline
            .llm_first_token_timeout
            .unwrap_or(self.conversation.settings.llm_first_token_timeout);
        let round = self
            .llm_rounds
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let trace_on = self.trace_on();
        if trace_on {
            // 请求发出时就记：同会话同日未变的系统提示词与工具定义仅写哈希，变化或首次写全量
            let payload =
                self.build_llm_request_trace_payload(round, use_fallback, messages, tools);
            self.emit_trace("llm_request", payload);
        }
        let trace_began = Instant::now();
        // 这一轮大模型吐出第一个字的时刻（毫秒，从请求发出算起）；没吐字为 u64::MAX
        let first_delta_ms = Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX));
        let first_delta = &*first_delta_ms;
        let speaking_first_delta = first_delta_ms.clone();
        let generation = async move {
            if use_fallback && let Some(fb) = fallback_llm {
                let reply = fb
                    .chat_dialog_gated(
                        messages,
                        tools,
                        delta_tx,
                        first_timeout,
                        initial_wants_web_search,
                    )
                    .await;
                self.timing_overwrite("llm_done");
                if let Ok(ref r) = reply
                    && let Some(usage) = r.usage
                {
                    self.send(TurnEvent::LlmUsage(usage));
                }
                if trace_on {
                    let first = first_delta.load(std::sync::atomic::Ordering::SeqCst);
                    self.emit_trace(
                        "llm_round",
                        serde_json::json!({
                            "round": round,
                            "fallback": true,
                            "first_token_ms": (first != u64::MAX).then_some(first),
                            "elapsed_ms": trace_began.elapsed().as_millis() as u64,
                            "message_count": messages.len(),
                            "prompt_tokens": reply.as_ref().ok().and_then(|r| r.usage.map(|u| u.prompt_tokens)),
                            "cached_tokens": reply.as_ref().ok().and_then(|r| r.usage.and_then(|u| u.cached_prompt_tokens)),
                            "reply_text": reply.as_ref().ok().map(|r| r.text.clone()),
                            "reply_tool_calls": reply.as_ref().ok().map(|r| r.tool_calls.clone()),
                            "error": reply.as_ref().err().map(ToString::to_string),
                        }),
                    );
                }
                return reply;
            }

            let mut fallback_tx = fallback_llm.as_ref().map(|_| delta_tx.clone());
            let reply = primary_llm
                .chat_dialog_gated(
                    messages,
                    tools,
                    delta_tx,
                    first_timeout,
                    initial_wants_web_search,
                )
                .await;
            if first_delta.load(std::sync::atomic::Ordering::SeqCst) != u64::MAX {
                self.failover_ledger.mark_emitted_delta();
            }
            if let Ok(ref ok_reply) = reply
                && (!ok_reply.text.is_empty() || !ok_reply.tool_calls.is_empty())
            {
                self.failover_ledger.mark_emitted_delta();
            }
            if initial_wants_web_search && !matches!(&reply, Err(err) if err.is_connect_failed()) {
                // 已发出可能计费的原生联网搜索请求，记入不可逆台账禁止后续切备重复计费
                self.failover_ledger.mark_web_search_billed();
            }
            if self
                .gate
                .as_ref()
                .is_some_and(|g| g.tool_latch.is_abandoned())
            {
                self.failover_ledger.mark_cancelled();
            }
            let can_retry_fallback = match &reply {
                Err(err) => {
                    err.allows_stateless_failover()
                        && first_delta.load(std::sync::atomic::Ordering::SeqCst) == u64::MAX
                        && self.failover_ledger.can_failover()
                        && fallback_llm.is_some()
                }
                Ok(_) => false,
            };
            if !can_retry_fallback {
                if self.failover_ledger.had_images()
                    && fallback_llm.is_some()
                    && matches!(&reply, Err(err) if err.allows_stateless_failover())
                {
                    self.send(TurnEvent::Warning(
                        moss_voice_providers::ProviderError::new(
                            "主大模型失败或超时；本轮含照片附件，按隐私门禁不向备用模型重发",
                        ),
                    ));
                }
                drop(fallback_tx.take());
                self.timing_overwrite("llm_done");
                if let Ok(ref r) = reply
                    && let Some(usage) = r.usage
                {
                    self.send(TurnEvent::LlmUsage(usage));
                }
                if trace_on {
                    // 回复一完整就记（不等合成播完），耗时只含大模型本身
                    let first = first_delta.load(std::sync::atomic::Ordering::SeqCst);
                    self.emit_trace(
                        "llm_round",
                        serde_json::json!({
                            "round": round,
                            "first_token_ms": (first != u64::MAX).then_some(first),
                            "elapsed_ms": trace_began.elapsed().as_millis() as u64,
                            "message_count": messages.len(),
                            "prompt_tokens": reply.as_ref().ok().and_then(|r| r.usage.map(|u| u.prompt_tokens)),
                            "cached_tokens": reply.as_ref().ok().and_then(|r| r.usage.and_then(|u| u.cached_prompt_tokens)),
                            "reply_text": reply.as_ref().ok().map(|r| r.text.clone()),
                            "reply_tool_calls": reply.as_ref().ok().map(|r| r.tool_calls.clone()),
                            "error": reply.as_ref().err().map(ToString::to_string),
                        }),
                    );
                }
                return reply;
            }

            let primary_err = reply.unwrap_err();
            if trace_on {
                self.emit_trace(
                    "llm_round",
                    serde_json::json!({
                        "round": round,
                        "first_token_ms": Value::Null,
                        "elapsed_ms": trace_began.elapsed().as_millis() as u64,
                        "message_count": messages.len(),
                        "reply_text": Value::Null,
                        "reply_tool_calls": Value::Null,
                        "error": primary_err.to_string(),
                        "will_fallback": true,
                    }),
                );
            }
            let fb = fallback_llm.expect("checked Some above");
            let fb_tx = fallback_tx.take().expect("cloned for fallback above");
            self.failover_ledger.mark_fallback_used();
            self.llm_fallen_back
                .store(true, std::sync::atomic::Ordering::Release);
            self.send(TurnEvent::RuntimeModelFallback("llm"));
            let fb_note = fb
                .model_name()
                .filter(|m| !m.trim().is_empty())
                .map(|m| format!("（{m}）"))
                .unwrap_or_default();
            let reason_prefix = if primary_err.first_token_timeout {
                format!("主大模型首字超时，已切到备用大模型{fb_note}重试一次：")
            } else {
                format!("主大模型暂时不可用，已切到备用大模型{fb_note}重试一次：")
            };
            self.send(TurnEvent::Warning(primary_err.prefixed(&reason_prefix)));
            let fb_round = self
                .llm_rounds
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            let fb_gate_released = self
                .gate
                .as_ref()
                .is_none_or(|g| *g.release.borrow() && !g.tool_latch.is_abandoned());
            let fb_wants_search = allow_search && fb.uses_native_web_search();
            if fb_wants_search && !fb_gate_released {
                self.wait_release_for_web_search().await;
            }
            if fb_wants_search {
                self.laser_consent(|c| c.external());
            }
            if trace_on {
                let payload = self.build_llm_request_trace_payload(fb_round, true, messages, tools);
                self.emit_trace("llm_request", payload);
            }
            let fb_began = Instant::now();
            let fb_reply = fb
                .chat_dialog_gated(messages, tools, fb_tx, first_timeout, fb_wants_search)
                .await;
            self.timing_overwrite("llm_done");
            if let Ok(ref r) = fb_reply
                && let Some(usage) = r.usage
            {
                self.send(TurnEvent::LlmUsage(usage));
            }
            if trace_on {
                let first = first_delta.load(std::sync::atomic::Ordering::SeqCst);
                self.emit_trace(
                    "llm_round",
                    serde_json::json!({
                        "round": fb_round,
                        "fallback": true,
                        "first_token_ms": (first != u64::MAX).then_some(first.saturating_sub(fb_began.saturating_duration_since(trace_began).as_millis() as u64)),
                        "elapsed_ms": fb_began.elapsed().as_millis() as u64,
                        "message_count": messages.len(),
                        "prompt_tokens": fb_reply.as_ref().ok().and_then(|r| r.usage.map(|u| u.prompt_tokens)),
                        "cached_tokens": fb_reply.as_ref().ok().and_then(|r| r.usage.and_then(|u| u.cached_prompt_tokens)),
                        "reply_text": fb_reply.as_ref().ok().map(|r| r.text.clone()),
                        "reply_tool_calls": fb_reply.as_ref().ok().map(|r| r.tool_calls.clone()),
                        "error": fb_reply.as_ref().err().map(ToString::to_string),
                    }),
                );
            }
            fb_reply
        };
        let speaking = async move {
            let first_delta = &*speaking_first_delta;
            let (sentence_tx, sentence_rx) =
                tokio::sync::mpsc::channel::<(String, Option<crate::audio::DisplaySubtitle>)>(4);
            let feeder = async {
                let sentence_tx = sentence_tx;
                let mut segmenter = self.new_segmenter();
                let display_tracker = Arc::new(std::sync::Mutex::new(
                    moss_voice_providers::text::DisplaySentenceTracker::new(),
                ));
                let mut think = ThinkFilter::default();
                let mut streamed = String::new();
                let mut announced = false;
                while let Some(raw) = delta_rx.recv().await {
                    self.timing("first_llm_delta");
                    self.failover_ledger.mark_emitted_delta();
                    let _ = first_delta.compare_exchange(
                        u64::MAX,
                        trace_began.elapsed().as_millis() as u64,
                        std::sync::atomic::Ordering::SeqCst,
                        std::sync::atomic::Ordering::SeqCst,
                    );
                    let delta = think.push(&raw);
                    if delta.is_empty() {
                        continue;
                    }
                    streamed.push_str(&delta);
                    if moss_voice_providers::text::speakable(&delta) {
                        self.mark_reply_text_started();
                    }
                    if let Ok(mut tracker) = display_tracker.lock() {
                        tracker.push(&delta);
                    }
                    if !*emotion_sent && let Some(emotion) = emotion_of(&delta) {
                        *emotion_sent = true;
                        self.send(TurnEvent::Emotion(emotion));
                    }
                    for clause in segmenter.push_clauses(&delta, Instant::now().into_std()) {
                        self.timing("first_sentence");
                        if !std::mem::replace(&mut announced, true) {
                            self.send(TurnEvent::SpeechSoon);
                        }
                        let subtitle = crate::audio::DisplaySubtitle::new(
                            display_tracker.clone(),
                            clause.end_byte,
                        );
                        if sentence_tx
                            .send((clause.text, Some(subtitle)))
                            .await
                            .is_err()
                        {
                            return streamed;
                        }
                    }
                }
                let tail = think.finish();
                if !tail.is_empty() {
                    streamed.push_str(&tail);
                    if moss_voice_providers::text::speakable(&tail) {
                        self.mark_reply_text_started();
                    }
                    if let Ok(mut tracker) = display_tracker.lock() {
                        tracker.push(&tail);
                    }
                    for clause in segmenter.push_clauses(&tail, Instant::now().into_std()) {
                        let subtitle = crate::audio::DisplaySubtitle::new(
                            display_tracker.clone(),
                            clause.end_byte,
                        );
                        if sentence_tx
                            .send((clause.text, Some(subtitle)))
                            .await
                            .is_err()
                        {
                            return streamed;
                        }
                    }
                }
                if let Ok(mut tracker) = display_tracker.lock() {
                    tracker.finish();
                }
                if let Some(rest) = segmenter.finish_clause() {
                    self.timing("first_sentence");
                    if !announced {
                        self.send(TurnEvent::SpeechSoon);
                    }
                    let subtitle =
                        crate::audio::DisplaySubtitle::new(display_tracker.clone(), rest.end_byte);
                    let _ = sentence_tx.send((rest.text, Some(subtitle))).await;
                }
                streamed
            };
            let tts_consumer = self.consume_sentence_stream(sentence_rx);
            tokio::join!(feeder, tts_consumer)
        };
        let mut speaking: PendingSpeech<'s> = Box::pin(speaking);
        tokio::pin!(generation);
        let mut finished = None;
        let reply = loop {
            tokio::select! {
                reply = &mut generation => break reply,
                out = &mut speaking, if finished.is_none() => finished = Some(out),
            }
        };
        let reply = reply.map(|mut reply| {
            reply.text = strip_think(&reply.text);
            reply
        });
        let rest = match finished {
            Some(out) => Box::pin(std::future::ready(out)),
            None => speaking,
        };
        (reply, rest)
    }
}

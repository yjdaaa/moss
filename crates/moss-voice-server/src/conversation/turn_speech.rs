use super::*;

/// 一句已启动后台 TTS 合成的待播句子（用于二级流水线预取，消除句间 TTS 启动间隙）。
struct PreparedSentence {
    text: String,
    display_subtitle: Option<crate::audio::DisplaySubtitle>,
    chunks_rx: tokio::sync::mpsc::UnboundedReceiver<Pcm>,
    handle: AbortOnDrop<Result<(), moss_voice_providers::ProviderError>>,
    /// 本轮第几句（完整过程记录里“第 N 句开始合成 / 合成出音频 / 合成失败”，n110）
    index: u32,
    began: Instant,
    /// 本句是否正在使用本地兜底合成（n147）
    using_fallback: bool,
    /// 若本句是由主合成报错当场降级触发，携带主合成失败类别
    fallback_trigger_category: Option<TtsFailureCategory>,
}

/// 下一句预取槽：正常情况下已预启主合成任务；若当前句降级到本地兜底，立即中止已预取的主合成任务并退回 `Deferred` 改用兜底逐句合成（n147）。
enum LookaheadSentence {
    Prepared(PreparedSentence),
    Deferred {
        text: String,
        display_subtitle: Option<crate::audio::DisplaySubtitle>,
    },
}

impl Turn {
    /// 合成并送出一句话：第一段音频带文字（会话据此发 `sentence_start`），之后的分段直接追加。
    /// 返回是否送出过音频（中途失败时已送出的部分照常播放）。
    /// `fallback_of` 为主合成失败后用本地合成重来的那一句的编号（不重计首句耗时，沿用原编号）。
    fn start_sentence_tts_with(
        &self,
        tts: Arc<dyn Tts>,
        text: String,
        display_subtitle: Option<crate::audio::DisplaySubtitle>,
        fallback_of: Option<u32>,
        using_fallback: bool,
        fallback_trigger_category: Option<TtsFailureCategory>,
    ) -> PreparedSentence {
        let index = match fallback_of {
            Some(index) => {
                self.trace_tts_start(index, &text, false, true);
                index
            }
            None => {
                self.timing("first_synthesis_start");
                self.next_sentence(&text, false, using_fallback)
            }
        };
        let (chunks_tx, chunks_rx) = unbounded_channel::<Pcm>();
        // n164 只改念法：`text` 原样留给字幕（sentence_start）与记录
        let input = apply_tts_readings(&text, &self.conversation.settings.tts_readings);
        let handle = tokio::spawn(async move { tts.synthesize_stream(&input, chunks_tx).await });
        PreparedSentence {
            text,
            display_subtitle,
            chunks_rx,
            handle: AbortOnDrop::new(handle),
            index,
            began: Instant::now(),
            using_fallback,
            fallback_trigger_category,
        }
    }

    fn start_sentence_tts(
        &self,
        text: String,
        display_subtitle: Option<crate::audio::DisplaySubtitle>,
    ) -> PreparedSentence {
        if self
            .tts_fallen_back
            .load(std::sync::atomic::Ordering::Acquire)
            && let Some(fallback) = self.tts.fallback_tts.clone()
        {
            return self.start_sentence_tts_with(
                fallback,
                text,
                display_subtitle,
                None,
                true,
                None,
            );
        }
        self.start_sentence_tts_with(
            self.tts.tts.clone(),
            text,
            display_subtitle,
            None,
            false,
            None,
        )
    }

    /// 消费一句已启动的 TTS 音频流（首尾 12ms 线性淡入淡出 + 句尾冗余静音裁剪）；
    /// 若传入 `sentence_rx` 与 `lookahead`，则在等待当前句音频块的同时后台并发启动下一句 TTS 预取。
    async fn drain_prepared_sentence(
        &self,
        mut current: PreparedSentence,
        mut sentence_rx: Option<
            &mut tokio::sync::mpsc::Receiver<(String, Option<crate::audio::DisplaySubtitle>)>,
        >,
        mut lookahead: Option<&mut Option<LookaheadSentence>>,
        sentence_rx_closed: &mut bool,
        allow_fallback: bool,
    ) -> bool {
        let (index, began) = (current.index, current.began);
        let using_fallback = current.using_fallback;
        let fallback_trigger_category = current.fallback_trigger_category;
        let display_subtitle = current.display_subtitle.take();
        let sentence = current.text.clone();
        let (clause_keep_ms, clause_trigger_ms) = crate::audio::clause_silence_bounds_ms(&sentence);
        let mut pending_text = Some(current.text);
        let mut held_tail: Vec<i16> = Vec::new();
        let mut sample_rate: u32 = 0;
        let mut head_faded = false;
        let mut saw_active = false;
        let mut emitted_trailing_silent: usize = 0;

        loop {
            let can_prefetch = lookahead.as_ref().is_some_and(|slot| slot.is_none())
                && !*sentence_rx_closed
                && !self
                    .tts_fallen_back
                    .load(std::sync::atomic::Ordering::Acquire)
                && !self.tts_prefetch_disabled.is_disabled();
            let maybe_pcm = if can_prefetch && let Some(rx) = sentence_rx.as_deref_mut() {
                tokio::select! {
                    biased;
                    pcm = current.chunks_rx.recv() => pcm,
                    next = rx.recv() => {
                        match next {
                            Some((next_sentence, next_subtitle)) => {
                                if let Some(slot) = lookahead.as_deref_mut() {
                                    *slot = Some(LookaheadSentence::Prepared(
                                        self.start_sentence_tts(next_sentence, next_subtitle),
                                    ));
                                }
                            }
                            None => {
                                *sentence_rx_closed = true;
                            }
                        }
                        continue;
                    }
                }
            } else {
                current.chunks_rx.recv().await
            };

            let Some(pcm) = maybe_pcm else {
                break;
            };
            if pcm.samples.is_empty() || pcm.sample_rate == 0 {
                continue;
            };
            // 若同一流式合成中途采样率变化，先把旧采样率暂存尾窗按原采样率送出，避免不同采样率混拼在同一缓冲中
            if sample_rate != 0 && pcm.sample_rate != sample_rate && !held_tail.is_empty() {
                let mut prev_tail = std::mem::take(&mut held_tail);
                if !head_faded {
                    crate::audio::fade_head_i16(
                        &mut prev_tail,
                        sample_rate,
                        crate::audio::BOUNDARY_FADE_MS,
                    );
                    head_faded = true;
                }
                let prev_pcm = Pcm {
                    samples: prev_tail,
                    sample_rate,
                };
                match pending_text.take() {
                    Some(text) => {
                        self.timing("first_synthesis_ready");
                        self.trace_tts_ready(index, began);
                        self.send(TurnEvent::Speech {
                            text,
                            pcm: prev_pcm,
                            display_subtitle: display_subtitle.clone(),
                        });
                    }
                    None => self.send(TurnEvent::SpeechMore(prev_pcm)),
                }
            }
            sample_rate = pcm.sample_rate;
            let fade_samples = ((u64::from(sample_rate)
                * u64::from(crate::audio::BOUNDARY_FADE_MS))
                / 1000) as usize;
            let keep_samples =
                ((u64::from(sample_rate) * u64::from(clause_keep_ms)) / 1000) as usize;
            let max_silence_hold = ((u64::from(sample_rate)
                * u64::from(crate::audio::MAX_STREAM_SILENCE_HOLD_MS))
                / 1000) as usize;
            let mut combined = if held_tail.is_empty() {
                pcm.samples
            } else {
                let mut buf = std::mem::take(&mut held_tail);
                buf.extend_from_slice(&pcm.samples);
                buf
            };
            let trailing_silent = crate::audio::trailing_silence_samples(&combined);
            // 全部有声采样及累计至多 128ms（CLAUSE_SILENCE_KEEP_MS - 12ms）自然气口立即放行，不卡住有声字尾；
            // 仅暂存 12ms 淡出尾窗与超出 keep_samples 的多余静音（已收口整句流不限长度，实时流式上限 1000ms），
            // 在整句真正结束时一次性裁掉句尾超长死寂。
            let total_trailing_silent = if trailing_silent < combined.len() {
                trailing_silent
            } else if saw_active {
                emitted_trailing_silent.saturating_add(combined.len())
            } else {
                0
            };
            let excess_silent = total_trailing_silent.saturating_sub(keep_samples);
            let capped_excess = if current.chunks_rx.is_closed() && current.chunks_rx.is_empty() {
                excess_silent
            } else {
                excess_silent.min(max_silence_hold)
            };
            let hold_samples = fade_samples.saturating_add(capped_excess);
            if hold_samples > 0 {
                if combined.len() <= hold_samples {
                    held_tail = combined;
                    continue;
                }
                if !head_faded {
                    crate::audio::fade_head_i16(
                        &mut combined,
                        sample_rate,
                        crate::audio::BOUNDARY_FADE_MS,
                    );
                    head_faded = true;
                }
                let split_at = combined.len() - hold_samples;
                held_tail = combined.split_off(split_at);
                let emitted_tail_silent = crate::audio::trailing_silence_samples(&combined);
                if emitted_tail_silent < combined.len() {
                    saw_active = true;
                    emitted_trailing_silent = emitted_tail_silent;
                } else if saw_active {
                    emitted_trailing_silent =
                        emitted_trailing_silent.saturating_add(combined.len());
                }
                let emit_pcm = Pcm {
                    samples: combined,
                    sample_rate,
                };
                match pending_text.take() {
                    Some(text) => {
                        self.timing("first_synthesis_ready");
                        self.trace_tts_ready(index, began);
                        self.send(TurnEvent::Speech {
                            text,
                            pcm: emit_pcm,
                            display_subtitle: display_subtitle.clone(),
                        });
                    }
                    None => self.send(TurnEvent::SpeechMore(emit_pcm)),
                }
            } else {
                if !head_faded {
                    crate::audio::fade_head_i16(
                        &mut combined,
                        sample_rate,
                        crate::audio::BOUNDARY_FADE_MS,
                    );
                    head_faded = true;
                }
                let emitted_tail_silent = crate::audio::trailing_silence_samples(&combined);
                if emitted_tail_silent < combined.len() {
                    saw_active = true;
                    emitted_trailing_silent = emitted_tail_silent;
                } else if saw_active {
                    emitted_trailing_silent =
                        emitted_trailing_silent.saturating_add(combined.len());
                }
                let emit_pcm = Pcm {
                    samples: combined,
                    sample_rate,
                };
                match pending_text.take() {
                    Some(text) => {
                        self.timing("first_synthesis_ready");
                        self.trace_tts_ready(index, began);
                        self.send(TurnEvent::Speech {
                            text,
                            pcm: emit_pcm,
                            display_subtitle: display_subtitle.clone(),
                        });
                    }
                    None => self.send(TurnEvent::SpeechMore(emit_pcm)),
                }
            }
        }

        if !held_tail.is_empty() && sample_rate > 0 {
            let tail_silent = crate::audio::trailing_silence_samples(&held_tail);
            if tail_silent < held_tail.len() {
                crate::audio::trim_trailing_silence_i16(
                    &mut held_tail,
                    sample_rate,
                    clause_keep_ms,
                    clause_trigger_ms,
                );
            } else if saw_active {
                let trigger_samples =
                    ((u64::from(sample_rate) * u64::from(clause_trigger_ms)) / 1000) as usize;
                let keep_samples =
                    ((u64::from(sample_rate) * u64::from(clause_keep_ms)) / 1000) as usize;
                let fade_samples = ((u64::from(sample_rate)
                    * u64::from(crate::audio::BOUNDARY_FADE_MS))
                    / 1000) as usize;
                if emitted_trailing_silent.saturating_add(held_tail.len()) > trigger_samples {
                    let remain_keep = keep_samples.saturating_sub(emitted_trailing_silent);
                    let target_len = remain_keep.max(fade_samples).min(held_tail.len());
                    held_tail.truncate(target_len);
                }
            }
            if !held_tail.is_empty() {
                if !head_faded {
                    crate::audio::fade_head_i16(
                        &mut held_tail,
                        sample_rate,
                        crate::audio::BOUNDARY_FADE_MS,
                    );
                }
                crate::audio::fade_tail_i16(
                    &mut held_tail,
                    sample_rate,
                    crate::audio::BOUNDARY_FADE_MS,
                );
                let tail_pcm = Pcm {
                    samples: held_tail,
                    sample_rate,
                };
                match pending_text.take() {
                    Some(text) => {
                        self.timing("first_synthesis_ready");
                        self.trace_tts_ready(index, began);
                        self.send(TurnEvent::Speech {
                            text,
                            pcm: tail_pcm,
                            display_subtitle: display_subtitle.clone(),
                        });
                    }
                    None => self.send(TurnEvent::SpeechMore(tail_pcm)),
                }
            }
        }

        if let Some(Ok(Err(error))) = current.handle.join().await {
            let category = classify_tts_failure(&error);
            let will_fallback = allow_fallback
                && !using_fallback
                && self.tts.fallback_tts.is_some()
                && pending_text.is_some();
            self.trace_tts_failed(
                index,
                &sentence,
                began,
                &error,
                will_fallback,
                Some(category),
            );
            if !using_fallback {
                self.note_rate_limit_disable_prefetch(category);
            }
            if allow_fallback
                && !using_fallback
                && let Some(fallback) = self.tts.fallback_tts.clone()
                && let Some(retry_text) = pending_text.take()
            {
                // n147：本轮一旦降级，立即锁定剩余句子使用同一兜底，并中止已预取的主合成任务改由兜底接手
                self.tts_fallen_back
                    .store(true, std::sync::atomic::Ordering::Release);
                self.send(TurnEvent::RuntimeModelFallback("tts"));
                if let Some(slot) = lookahead
                    && matches!(slot, Some(LookaheadSentence::Prepared(p)) if !p.using_fallback)
                    && let Some(LookaheadSentence::Prepared(mut prefetched)) = slot.take()
                {
                    let deferred_text = prefetched.text.clone();
                    let deferred_subtitle = prefetched.display_subtitle.take();
                    drop(prefetched);
                    *slot = Some(LookaheadSentence::Deferred {
                        text: deferred_text,
                        display_subtitle: deferred_subtitle,
                    });
                }
                let fb_model = self.fallback_model_name();
                self.emit_fallback_warning(&error, category, &sentence, fb_model.as_deref());
                let fb_prepared = self.start_sentence_tts_with(
                    fallback,
                    retry_text,
                    display_subtitle,
                    Some(index),
                    true,
                    Some(category),
                );
                let mut fb_closed = true;
                return Box::pin(self.drain_prepared_sentence(
                    fb_prepared,
                    None,
                    None,
                    &mut fb_closed,
                    false,
                ))
                .await;
            }
            self.send(TurnEvent::Failed(error));
            if let Some(text) = pending_text.take() {
                // 这句一点声音都没合成出来、也没有备用合成：至少把文字给设备（与 speak_fixed / fast_answer 一致，n114），
                // 不让用户什么都收不到，历史里却记着说过
                self.send(TurnEvent::TextReply(text));
                return false;
            }
        }
        let emitted = pending_text.is_none();
        if emitted {
            if using_fallback {
                self.send(TurnEvent::TtsFallback {
                    model: self.fallback_model_name(),
                    failure_category: fallback_trigger_category,
                });
            }
            self.send(TurnEvent::SentenceEnd);
        }
        emitted
    }

    pub(super) async fn speak(&self, text: String) -> bool {
        let prepared = self.start_sentence_tts(text, None);
        let allow_fb = !prepared.using_fallback;
        let mut closed = true;
        self.drain_prepared_sentence(prepared, None, None, &mut closed, allow_fb)
            .await
    }

    pub(super) async fn consume_sentence_stream(
        &self,
        mut sentence_rx: tokio::sync::mpsc::Receiver<(
            String,
            Option<crate::audio::DisplaySubtitle>,
        )>,
    ) -> bool {
        let mut spoke = false;
        let mut lookahead: Option<LookaheadSentence> = None;
        let mut rx_closed = false;
        loop {
            let next_prepared = if let Some(slot) = lookahead.take() {
                match slot {
                    LookaheadSentence::Prepared(mut prefetched) => {
                        if self
                            .tts_fallen_back
                            .load(std::sync::atomic::Ordering::Acquire)
                            && !prefetched.using_fallback
                        {
                            let text = prefetched.text.clone();
                            let subtitle = prefetched.display_subtitle.take();
                            drop(prefetched);
                            Some(self.start_sentence_tts(text, subtitle))
                        } else {
                            Some(prefetched)
                        }
                    }
                    LookaheadSentence::Deferred {
                        text,
                        display_subtitle,
                    } => Some(self.start_sentence_tts(text, display_subtitle)),
                }
            } else if rx_closed {
                None
            } else {
                match sentence_rx.recv().await {
                    Some((sentence, subtitle)) => Some(self.start_sentence_tts(sentence, subtitle)),
                    None => {
                        rx_closed = true;
                        None
                    }
                }
            };
            let Some(current) = next_prepared else {
                break;
            };
            let allow_fb = !current.using_fallback;
            spoke |= self
                .drain_prepared_sentence(
                    current,
                    Some(&mut sentence_rx),
                    Some(&mut lookahead),
                    &mut rx_closed,
                    allow_fb,
                )
                .await;
        }
        spoke
    }

    pub(super) fn new_segmenter(&self) -> Segmenter {
        let first_min = if self
            .tts_fallen_back
            .load(std::sync::atomic::Ordering::Acquire)
            && let Some(fb) = &self.tts.fallback_tts
        {
            fb.first_pause_min_chars()
        } else {
            self.tts.tts.first_pause_min_chars()
        };
        Segmenter::new().with_min_chars(
            first_min,
            moss_voice_providers::text::DEFAULT_NEXT_END_MIN_CHARS,
        )
    }

    /// 按 `Segmenter` 分句合成并按 n170“显示句”合并下发屏幕字幕（供 n172 快速重说复用）。
    pub(super) async fn speak_segmented(&self, text: &str) -> bool {
        let mut tracker = moss_voice_providers::text::DisplaySentenceTracker::new();
        tracker.push(text);
        tracker.finish();
        let display_tracker = Arc::new(std::sync::Mutex::new(tracker));
        let mut segmenter = self.new_segmenter();
        let mut clauses = segmenter.push_clauses(text, Instant::now().into_std());
        clauses.extend(segmenter.finish_clause());
        if clauses.is_empty() {
            return false;
        }
        self.timing("first_sentence");
        self.send(TurnEvent::SpeechSoon);
        let (sentence_tx, sentence_rx) = tokio::sync::mpsc::channel(clauses.len().max(1));
        for clause in clauses {
            let subtitle =
                crate::audio::DisplaySubtitle::new(display_tracker.clone(), clause.end_byte);
            let _ = sentence_tx.try_send((clause.text, Some(subtitle)));
        }
        drop(sentence_tx);
        self.consume_sentence_stream(sentence_rx).await
    }
}

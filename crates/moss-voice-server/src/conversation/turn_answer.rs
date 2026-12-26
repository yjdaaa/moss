use super::*;

/// 正式记忆访问统一门禁：仅真实对话轮次可获取实例；模拟轮次与测试时间窗在 [`Turn::formal_memory_gate`]
/// 单一入口返回 `None`，彻底阻断设备摘要、按人记忆与 NV19 检索（覆盖 Jev 与大模型直通两条路径）。
struct FormalMemoryGate<'a>(&'a Turn);

impl<'a> FormalMemoryGate<'a> {
    async fn summary_prompt(
        &self,
        scope: Option<&crate::person_context::PersonScope>,
        nv10_summary: bool,
    ) -> Option<String> {
        if let Some(personal) = &self.0.conversation.personal_context {
            personal.prompt_for(&self.0.context, scope).await
        } else if let Some(memory) = self.0.conversation.memory.as_ref().filter(|_| nv10_summary) {
            memory.prompt_for(&self.0.context.device_id).await
        } else {
            None
        }
    }

    async fn retrieve_candidates(
        &self,
        scope: Option<&crate::person_context::PersonScope>,
        text: &str,
    ) -> Option<crate::context::retrieve::RetrievedCandidates> {
        let retrieval = self.0.conversation.context_retrieval.as_ref()?;
        let (access, device) = retrieval.access.access(&self.0.context, scope)?;
        retrieval
            .retriever
            .retrieve_candidates(access, text, device)
            .await
    }

    async fn retrieve_prompt(
        &self,
        scope: Option<&crate::person_context::PersonScope>,
        text: &str,
    ) -> Option<String> {
        let retrieval = self.0.conversation.context_retrieval.as_ref()?;
        let (access, device) = retrieval.access.access(&self.0.context, scope)?;
        retrieval.retriever.prompt_for(access, text, device).await
    }
}

impl Turn {
    /// 统一判断本轮是否处于模拟轮次或实时测试时间窗内：
    /// 所有隐私与正式记忆隔离（身份、个人历史、设备摘要、NV19 检索、历史照片复用）均由此单一入口收口。
    pub(super) fn is_effectively_simulated(&self) -> bool {
        self.simulated || self.live_bench_window.as_ref().is_some_and(|check| check())
    }

    fn formal_memory_gate(&self) -> Option<FormalMemoryGate<'_>> {
        (!self.is_effectively_simulated()).then_some(FormalMemoryGate(self))
    }
    /// 命令词模型听到了停止 / 退出命令、通用识别却没认出来（噪声里常把“退下”听成“问一下”、“停”听成别的单字）：
    /// 识别结果很短（不超过 4 个字，含没识别出字）时按命令词纠正；长句一律以识别为准，不让命令词模型盖过整句话。
    /// 返回（最终文字，命令词模型改判时听到的命令类别）。
    pub(super) async fn fuse_command_hint(
        &self,
        text: String,
    ) -> (String, Option<moss_voice_providers::local::CommandKeyword>) {
        use moss_voice_providers::local::CommandKeyword;
        let Some(gate) = self.gate.as_ref() else {
            return (text, None);
        };
        if crate::fast::is_stop(&text) || self.conversation.is_exit(&text) {
            return (text, None);
        }
        let normalized = crate::fast::normalized(&text);
        let read = || gate.command_hint.lock().ok().and_then(|slot| *slot);
        let mut hint = read();
        // 命令词模型要在词说完后再听一小段才出结果，常比识别晚到：识别结果像被听错的命令或末分句是退出短语时最多等一会儿
        // （“好的”这类不像命令的不等，不拖慢正常对话）
        if hint.is_none()
            && self.conversation.settings.command_keywords
            && (command_hint_fits(CommandKeyword::Stop, &normalized)
                || (!is_multi_clause_question_or_negated_prefix(text.trim())
                    && (command_hint_fits(CommandKeyword::Exit, &normalized)
                        || trailing_exit_clause_matches(
                            &text,
                            &self.conversation.settings.exit_words,
                        ))))
        {
            let mut deadline = std::time::Instant::now() + COMMAND_HINT_WAIT;
            if let Some(tail_end) = gate.command_hint_until {
                deadline = deadline.min(tail_end + COMMAND_HINT_IPC_MARGIN);
            }
            while hint.is_none() && std::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
                hint = read();
            }
        }
        let Some(kind) = hint else {
            return (text, None);
        };
        let Some(fused) =
            fuse_command_keyword_hint_with(kind, &text, &self.conversation.settings.exit_words)
        else {
            return (text, None);
        };
        (fused.into(), Some(kind))
    }

    /// 仅当消息携带历史/待注入图片时，在后台阻塞池复核 `VisionFactory::keep_in_history()` 与每张图的单调 `vision_auth_generation`（检查点 3：发网前复核）；
    /// 一旦关闭视觉、关闭留图、模型为 `TextOnly` 或照片代次已过期（含 A → B → A），就地剥离全部过期 `images`（含声纹个人历史）并通知会话清理本地缓存，
    /// 绝不阻塞 Tokio 音频主循环或 `FastStop` 急停快路径（断言 A11）。
    async fn enforce_history_photo_gate(
        &self,
        primary: &mut [ChatMessage],
        extra: &mut [ChatMessage],
    ) {
        let has_images = primary.iter().any(|m| !m.images.is_empty())
            || extra.iter().any(|m| !m.images.is_empty());
        if !has_images {
            return;
        }
        // M5：模拟轮次与测试时间窗绝不复用真实对话遗留的历史照片；
        // 仅在本次请求消息上原地剥离，不发 `StripHistoryImages` 也不清空个人库，保留真实用户历史不受破坏。
        if self.is_effectively_simulated() {
            for msg in primary.iter_mut().chain(extra.iter_mut()) {
                if !msg.images.is_empty() {
                    msg.images.clear();
                    msg.vision_auth_generation = None;
                }
            }
            return;
        }
        // Phase 4 / A11 反向泄漏阻断：若本轮持有的管线快照已被新大模型热换或吊销接管，
        // 即使照片本身是切换窗口内采集的新代次，也绝不能发给即将淘汰的旧模型。
        if self.pipeline.is_llm_superseded() {
            for msg in primary.iter_mut().chain(extra.iter_mut()) {
                if !msg.images.is_empty() {
                    msg.images.clear();
                    msg.vision_auth_generation = None;
                }
            }
            if let Some(personal) = &self.conversation.personal_context {
                personal.strip_all_images();
            }
            self.send(TurnEvent::StripHistoryImages);
            return;
        }
        let Some(factory) = self.vision.clone() else {
            return;
        };
        let min_pipe_gen = self.pipeline.min_vision_generation;
        let gens: Vec<u64> = primary
            .iter()
            .chain(extra.iter())
            .filter(|m| !m.images.is_empty())
            .filter_map(|m| m.vision_auth_generation)
            .collect();
        let (allow, stale_gens) = tokio::task::spawn_blocking(move || {
            let keep = factory.keep_in_history();
            if !keep {
                return (false, Vec::new());
            }
            let stale: Vec<u64> = gens
                .into_iter()
                .filter(|g| *g < min_pipe_gen || !factory.still_current(*g))
                .collect();
            (true, stale)
        })
        .await
        .unwrap_or((false, Vec::new()));
        let mut stripped_any = false;
        if !allow {
            for msg in primary.iter_mut().chain(extra.iter_mut()) {
                if !msg.images.is_empty() {
                    msg.images.clear();
                    msg.vision_auth_generation = None;
                    stripped_any = true;
                }
            }
        } else if !stale_gens.is_empty() || min_pipe_gen > 0 {
            for msg in primary.iter_mut().chain(extra.iter_mut()) {
                let is_stale = match msg.vision_auth_generation {
                    Some(g) => stale_gens.contains(&g),
                    None => min_pipe_gen > 0,
                };
                if !msg.images.is_empty() && is_stale {
                    msg.images.clear();
                    msg.vision_auth_generation = None;
                    stripped_any = true;
                }
            }
        }
        if stripped_any {
            if let Some(personal) = &self.conversation.personal_context {
                personal.strip_all_images();
            }
            self.send(TurnEvent::StripHistoryImages);
        }
    }

    /// 后台查询结果出来后的主动播报：不给工具，只让大模型把结果说成一两句话。
    pub(super) async fn report(
        &self,
        question: String,
        results: String,
        mut history: Vec<ChatMessage>,
    ) {
        self.enforce_history_photo_gate(&mut history, &mut []).await;
        let settings = &self.conversation.settings;
        let system = build_session_system_prompt(&self.conversation.system_prompt(), false, false);
        let mut messages = vec![ChatMessage::system(system)];
        messages.extend(compact_stale_history(&history, 2));
        let mut tail_blocks = Vec::with_capacity(3);
        if settings.include_local_clock {
            tail_blocks.push(self.conversation.clock_line());
        }
        tail_blocks.push(BACKGROUND_REPORT_GUIDE.to_owned());
        tail_blocks.push(format!(
            "后台查询完成。用户之前问：{question}\n查询结果：\n{results}"
        ));
        messages.push(ChatMessage::system(tail_blocks.join("\n\n")));
        let mut emotion_sent = false;
        let (reply, spoke, streamed) = self.generate(&messages, &[], &mut emotion_sent).await;
        let messages = match reply {
            Ok(reply) if !reply.text.trim().is_empty() => vec![ChatMessage::assistant(reply.text)],
            Ok(_) => Vec::new(),
            Err(error) => {
                let reply_text = spoken_error_reply_with_picker(
                    &settings.error_reply,
                    ErrorStage::Llm,
                    &error,
                    Some(&self.phrase_picker),
                );
                self.send(TurnEvent::Failed(error));
                self.speak_fixed(reply_text).await;
                if spoke && !streamed.trim().is_empty() {
                    vec![ChatMessage::assistant(streamed)]
                } else {
                    Vec::new()
                }
            }
        };
        self.send(TurnEvent::Done {
            messages,
            close: false,
        });
    }

    pub(super) async fn answer(
        &self,
        pcm: Vec<i16>,
        sample_rate: u32,
        stream: Option<AsrStream>,
        history: Vec<ChatMessage>,
        manual_jev: Option<crate::jev::ManualJev>,
    ) {
        let settings = &self.conversation.settings;
        let identity = if self.is_effectively_simulated() {
            None
        } else {
            self.conversation
                .personal_context
                .as_ref()
                .map(|context| context.start(&self.context, &pcm, sample_rate))
        };
        let loudness = crate::audio::utterance_loudness(&pcm, sample_rate);
        let text = match self.transcribe(&pcm, sample_rate, stream).await {
            Ok(text) => text,
            Err(error) => {
                let reply_text = spoken_error_reply_with_picker(
                    &settings.error_reply,
                    ErrorStage::Asr,
                    &error,
                    Some(&self.phrase_picker),
                );
                self.send(TurnEvent::MarkTurnFailed);
                self.send(TurnEvent::Failed(error));
                self.speak_fixed(reply_text).await;
                self.send(TurnEvent::Done {
                    messages: Vec::new(),
                    close: false,
                });
                return;
            }
        };
        self.timing("final_asr");
        self.answer_from_text(text, history, identity, loudness, manual_jev)
            .await;
    }

    /// 识别出最终文字（或 VA1 文字直通注入）之后的统一对话链路：
    /// 模板标签清洗 → 同音纠偏 → 命令词融合 → 噪声/幻觉过滤 → 远场极低音量过滤（急停/退出/显式指令豁免）→ 下发 `stt` → 快路径（停止 / 只读 / 退出）→ Jev 筛选 → 大模型与工具 → TTS。
    pub(super) async fn answer_from_text(
        &self,
        raw_text: String,
        mut history: Vec<ChatMessage>,
        mut identity: Option<crate::person_context::IdentityTask>,
        loudness: Option<crate::audio::UtteranceLoudness>,
        manual_jev: Option<crate::jev::ManualJev>,
    ) {
        let settings = &self.conversation.settings;
        let cleaned_raw = crate::fast::strip_asr_control_tags(&raw_text);
        let raw_template_artifact = crate::fast::is_asr_template_artifact(&raw_text);
        let homophone = apply_asr_corrections(&cleaned_raw, &settings.asr_corrections);
        // 若原文是纯模板幻觉（如 `<|endoftext|>` 或孤立 `system`），向命令词融合传空串，
        // 让 KWS 听到的“停 / 退下”仍能无障碍救回急停与退出。
        let fusion_input = if raw_template_artifact {
            String::new()
        } else {
            homophone.clone()
        };
        let (text, keyword) = self.fuse_command_hint(fusion_input).await;
        let template_artifact = keyword.is_none()
            && (raw_template_artifact || crate::fast::is_asr_template_artifact(&text));
        if !moss_voice_providers::text::speakable(&text)
            || crate::fast::is_noise_filler(&text)
            || template_artifact
        {
            if self.trace_on() {
                // 被丢掉的识别结果也如实记下原文和原因（不进识别结果那一步，不交给大模型）
                let reason = if template_artifact {
                    "是识别模型的模板幻觉词"
                } else if moss_voice_providers::text::speakable(&text) {
                    "只是语气词或噪声词"
                } else {
                    "没有可读的文字"
                };
                self.emit_trace(
                    "asr_ignored",
                    serde_json::json!({
                        "raw": raw_text,
                        "homophone": homophone,
                        "corrected": text,
                        "reason": reason,
                    }),
                );
            }
            self.send(TurnEvent::Route("ignored"));
            self.send(TurnEvent::Ignored);
            return;
        }
        let allow_silent = self.gate.as_ref().is_some_and(|gate| gate.allow_silent);
        let is_stop_or_exit = crate::fast::is_stop(&text) || self.conversation.is_exit(&text);
        let is_read_shortcut =
            settings.read_only_shortcuts && crate::fast::read_intent(&text).is_some();
        if allow_silent
            && !is_stop_or_exit
            && !is_read_shortcut
            && keyword.is_none()
            && !crate::fast::is_explicitly_addressed_or_command(&text)
            && let Some(level) = loudness.filter(|l| {
                l.is_ultra_faint_far_field_for(
                    self.gate
                        .as_ref()
                        .and_then(|gate| gate.far_field_reference_peak),
                )
            })
        {
            let _ = identity.take();
            if self.trace_on() {
                self.emit_trace(
                    "asr_ignored",
                    serde_json::json!({
                        "raw": &raw_text,
                        "homophone": &homophone,
                        "corrected": &text,
                        "reason": "拾音音量极低，疑似远处旁人背景声",
                        "peak": (level.peak * 1000.0).round() / 1000.0,
                        "max_frame_rms": (level.max_frame_rms * 1000.0).round() / 1000.0,
                    }),
                );
            }
            // 极低电平（<-50 dBFS）多为停顿期环境底噪触发的离线识别幻觉：完整过程记录已留档，
            // 不再发 RawHeard 写入桌面聊天记录，避免界面冒出用户根本没说过的幽灵句子。
            self.send(TurnEvent::Route("not_for_me"));
            self.send(TurnEvent::QuietDropped);
            self.send(TurnEvent::NotForMe);
            return;
        }
        if self.trace_on() {
            // 识别原文 → 同音纠正 → 命令词改判，在发生当刻先于后续 Jev / 大模型请求写入（n110）
            self.emit_trace(
                "asr",
                serde_json::json!({
                    "raw": &raw_text,
                    "homophone": &homophone,
                    "corrected": &text,
                    "kws_fused": keyword.is_some(),
                    "kws_keyword": keyword.map(keyword_label),
                }),
            );
        }
        self.send(TurnEvent::RawHeard {
            raw: raw_text,
            homophone,
            corrected: text.clone(),
            keyword,
        });
        self.send(TurnEvent::Heard(text.clone()));
        if self.fast_answer(&text, &mut identity, &mut history).await {
            return;
        }
        if self.conversation.is_exit(&text) {
            self.wait_release().await;
            if let Some(gate) = &self.gate
                && !gate.tool_latch.enter_tools()
            {
                std::future::pending::<()>().await;
            }
            self.send(TurnEvent::Route("fast_exit"));
            self.send(TurnEvent::Closing);
            self.speak_fixed(&settings.goodbye).await;
            self.send(TurnEvent::Done {
                messages: Vec::new(),
                close: true,
            });
            return;
        }
        let mut pre_resolved_scope: Option<Option<crate::person_context::PersonScope>> = None;
        if crate::fast::is_repeat(&text) && !self.device_silent {
            // n172：必须排在 TurnGate 放行（`Turn::wait_release`）之后，被作废的轮次绝不合成或播报
            self.wait_release().await;
            if let Some(gate) = self.gate.as_ref().filter(|gate| gate.hold_llm)
                && let Some(fresh) = gate
                    .fresh_history
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take())
            {
                history = fresh;
            }
            let candidate = match &self.repeatable_reply {
                Some(slot) => slot.lock().ok().and_then(|mut guard| guard.take()),
                None => history
                    .last()
                    .filter(|m| m.role == moss_voice_providers::Role::Assistant)
                    .and_then(|m| m.content.as_deref())
                    .and_then(crate::session::heard::repeat_text_from_history_entry)
                    .map(|speech| (None, speech)),
            };
            if let Some((prev_scope, repeat_speech)) =
                candidate.filter(|(_, s)| moss_voice_providers::text::speakable(s))
            {
                let scope_ok = if !self.simulated && self.conversation.personal_context.is_some() {
                    let Ok((cur_scope, too_short)) =
                        self.resolve_person_noting_short(identity.take()).await
                    else {
                        return;
                    };
                    // “再说一遍”常短到做不了声纹比对：会话 30 秒内刚核实过、且正是上一句回答的对象时照常重说；
                    // 这只重播刚播过的那句，不进大模型、不授权任何动作，后续轮次的身份仍按本轮实际结果（n211）
                    let ok = cur_scope == prev_scope
                        || (too_short
                            && cur_scope.is_none()
                            && prev_scope.is_some()
                            && self.session_person_hint == prev_scope);
                    pre_resolved_scope = Some(cur_scope);
                    ok
                } else {
                    true
                };
                if scope_ok {
                    if !self.simulated {
                        let _ = identity.take();
                    }
                    self.timing("fast_route");
                    self.send(TurnEvent::Route("fast_repeat"));
                    self.emit_trace("fast_repeat", serde_json::json!({ "text": &repeat_speech }));
                    self.speak_segmented(&repeat_speech).await;
                    let mut done_msgs =
                        if !self.simulated && self.conversation.personal_context.is_some() {
                            std::mem::take(&mut history)
                        } else {
                            Vec::new()
                        };
                    self.enforce_history_photo_gate(&mut done_msgs, &mut [])
                        .await;
                    done_msgs.push(ChatMessage::user(text));
                    done_msgs.push(ChatMessage::assistant(repeat_speech));
                    self.send(TurnEvent::Done {
                        messages: done_msgs,
                        close: false,
                    });
                    return;
                }
            }
        }
        let _wait_cue_guard = self.spawn_wait_cue_timer();
        if let Some(gate) = self.gate.as_ref().filter(|gate| gate.hold_llm) {
            // 这一轮是对正在播的回答的插话：会话确认它不是附和之前不请求大模型；
            // 确认后被打断的回答才进历史，用会话给的最新历史
            self.wait_release().await;
            if let Some(fresh) = gate
                .fresh_history
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
            {
                history = fresh;
            }
        }
        // Stop and exit shortcuts above never wait for speaker work. Unknown
        // identity has no personal history or fallback device summary.
        // 模拟轮次与测试时间窗没有真人授权，绝不关联声纹身份或读取/污染正式与按人记忆，仅沿用当前会话内存历史支持多轮追问。
        let effective_simulated = self.is_effectively_simulated();
        let scope = if effective_simulated {
            let _ = identity.take();
            None
        } else if let Some(resolved) = pre_resolved_scope {
            resolved
        } else {
            let Ok(scope) = self.resolve_person(identity).await else {
                return;
            };
            scope
        };
        let (mut history, mut personal_turn_prefix) = if effective_simulated {
            (history, Vec::new())
        } else if let Some(personal) = &self.conversation.personal_context {
            (personal.history(&self.context, scope.as_ref()), history)
        } else {
            (history, Vec::new())
        };
        self.enforce_history_photo_gate(&mut history, &mut personal_turn_prefix)
            .await;
        let tool_executor = self.conversation.tools.clone();
        let host_look_check = self.host_look.clone();
        let (mut tools, look_disabled) = tokio::task::spawn_blocking(move || {
            let tools = tool_executor.tools();
            let disabled = host_look_check.map(|hl| hl.policy().tool_disabled);
            (tools, disabled)
        })
        .await
        .unwrap_or_default();
        if let Some(device) = &self.device {
            // Reserved play_music is always owned by the trusted desktop index,
            // never by an untrusted device MCP advertisement.
            tools.extend(
                device
                    .specs()
                    .iter()
                    .filter(|spec| spec.name != "play_music")
                    .cloned(),
            );
        }
        // 看图统一用 camera_look_tool（n252）：不管现在能不能看都交给大模型，由它按意思决定调不调用，
        // 没有摄像头或看图模型时由工具说明原因。设备自己的拍照工具不再单独列出；用户关掉工具则两个都不给。
        if let Some(disabled) = look_disabled {
            tools.retain(|tool| {
                tool.name != DEVICE_CAMERA_TOOL
                    && tool.name != crate::host_camera::CAMERA_LOOK_TOOL_NAME
            });
            if !disabled {
                tools.push(crate::host_camera::camera_look_tool_spec());
            }
        }
        let has_tool = |name: &str| tools.iter().any(|tool| tool.name == name);
        let has_laser_workflow_tool = has_tool("laser_workflow_tool");
        let camera_guide_mode = if has_tool(crate::host_camera::CAMERA_LOOK_TOOL_NAME) {
            CameraGuideMode::Unified
        } else if has_tool(DEVICE_CAMERA_TOOL) {
            CameraGuideMode::LegacyDevice
        } else {
            CameraGuideMode::None
        };
        let mut messages = Vec::with_capacity(history.len() + 4);
        messages.push(ChatMessage::system(
            build_session_system_prompt_with_camera(
                &self.conversation.system_prompt(),
                has_laser_workflow_tool,
                camera_guide_mode,
            ),
        ));

        let hold_llm = self.gate.as_ref().is_some_and(|g| g.hold_llm);
        let urging_followup = !hold_llm && crate::fast::is_urging_or_meta_followup(&text);
        let allow_silent_this_turn = allow_silent && !urging_followup;
        let mut dynamic_blocks = Vec::with_capacity(6);
        if settings.include_local_clock {
            dynamic_blocks.push(self.conversation.clock_line());
        }
        if allow_silent_this_turn {
            dynamic_blocks.push(STAY_SILENT_GUIDE.to_owned());
            if loudness.is_some_and(crate::audio::UtteranceLoudness::is_weak_far_field) {
                dynamic_blocks.push(WEAK_FAR_FIELD_GUIDE.to_owned());
            }
        }
        if urging_followup
            && !self.is_effectively_simulated()
            && self.conversation.personal_context.is_none()
            && let Some(prev) = &self.recent_silenced
        {
            dynamic_blocks.push(format!(
                "补充上下文：用户上一句可能说过「{prev}」，当时按旁人说话没有回应。用户现在像是在追问为何不回答：若这句与当前这句话相关，请针对它简短自然回应；若无关（可能确是旁人所说），忽略它，只回应当前这句话。"
            ));
        }

        // n57: once structured memory retrieval is on, the old NV10 per-device summary (imported
        // as candidates when the switch was turned on) is no longer injected next to it.
        let nv10_summary = !self
            .conversation
            .context_retrieval
            .as_ref()
            .is_some_and(|retrieval| retrieval.retriever.enabled());
        let active_jev = self
            .pipeline
            .jev_filter
            .as_ref()
            .filter(|f| f.options().active());

        if let Some(jev) = active_jev {
            // 先取本地 SQLite 粗召回候选（~2ms，受 FAST_TIMEOUT 约束），使同一次 Jev 扇出顺手完成记忆撞词过滤；
            // 同时与个人/设备摘要读取并发执行，不产生额外串行等待。模拟轮次与测试时间窗经 `formal_memory_gate()` 统一返回空。
            let retrieved = match self.formal_memory_gate() {
                Some(gate) => gate.retrieve_candidates(scope.as_ref(), &text).await,
                None => None,
            };
            let mem_texts = retrieved
                .as_ref()
                .map(|r| r.candidate_texts())
                .unwrap_or_default();
            let summary_fut = async {
                match self.formal_memory_gate() {
                    Some(gate) => gate.summary_prompt(scope.as_ref(), nv10_summary).await,
                    None => None,
                }
            };
            let jev_fut =
                jev.evaluate_after_release(&text, &history, &tools, &mem_texts, manual_jev);
            let (summary_block, decision) = tokio::join!(summary_fut, jev_fut);
            if decision.applied {
                self.timing("jev_filter");
            }
            if self.trace_on() {
                let kept = decision.filter_tools(&tools, &text, &history);
                let mut trace = serde_json::json!({
                    "applied": decision.applied,
                    "cached": decision.cached,
                    "unfinished": decision.unfinished,
                    "fast_read": decision.fast_read.as_ref().map(|intent| format!("{intent:?}")),
                    "allowed_groups": decision.allowed_groups.as_ref().map(|groups| {
                        groups.iter().map(|g| format!("{g:?}")).collect::<Vec<_>>()
                    }),
                    "keep_memories": decision.keep_memories,
                    "tools_before": tools.len(),
                    "tools_after": kept.len(),
                });
                if let (Some(obj), Some(raw)) = (trace.as_object_mut(), decision.raw_trace.as_ref())
                {
                    raw.write_trace_fields(obj);
                }
                self.emit_trace("jev", trace);
            }
            if settings.read_only_shortcuts
                && let Some(intent) = decision.fast_read
            {
                // Jev 大模型快答同样会触发硬件状态探测与播报，须排在 TurnGate 放行与 ToolLatch 之后
                self.wait_release().await;
                if let Some(gate) = &self.gate
                    && !gate.tool_latch.enter_tools()
                {
                    std::future::pending::<()>().await;
                }
                self.send(TurnEvent::Route("fast_read"));
                self.timing("fast_route");
                let reply = self.read_reply(intent).await;
                if !self.speak(reply.clone()).await {
                    self.send(TurnEvent::TextReply(reply.clone()));
                }
                let mut done_msgs = personal_turn_prefix;
                done_msgs.push(ChatMessage::user(text));
                done_msgs.push(ChatMessage::assistant(reply));
                self.send(TurnEvent::Done {
                    messages: done_msgs,
                    close: false,
                });
                return;
            }
            tools = decision.filter_tools(&tools, &text, &history);
            if let Some(context) = summary_block {
                dynamic_blocks.push(context);
            }
            if let Some(candidates) = retrieved
                && let Some(context) = candidates.render(decision.keep_memories.as_deref())
            {
                dynamic_blocks.push(context);
            }
        } else if let Some(gate) = self.formal_memory_gate() {
            if let Some(context) = gate.summary_prompt(scope.as_ref(), nv10_summary).await {
                dynamic_blocks.push(context);
            }
            // NV19-04: bounded, labelled read-only data; skipped for small talk; never blocks
            // beyond its own short timeout and adds nothing on any failure.
            if let Some(context) = gate.retrieve_prompt(scope.as_ref(), &text).await {
                dynamic_blocks.push(context);
            }
        }
        messages.extend(compact_stale_history(&history, 2));
        if !dynamic_blocks.is_empty() {
            messages.push(ChatMessage::system(dynamic_blocks.join("\n\n")));
        }
        let first_new = messages.len();
        messages.extend(personal_turn_prefix);
        let question = text.clone();
        messages.push(ChatMessage::user(text));
        // 保留名 end_conversation 始终由宿主自己持有（官方服务端默认加载的 handle_exit_intent 同理）：
        // 用户换着说法表示聊完了（没命中整句退出词）时由模型调用，说完告别语后结束这一轮对话
        tools.retain(|spec| spec.name != END_CONVERSATION_TOOL && spec.name != STAY_SILENT_TOOL);
        tools.push(end_conversation_tool());
        if allow_silent_this_turn {
            tools.push(stay_silent_tool());
        }
        if self.trace_on()
            && let Ok(mut map) = self.tool_descriptions.lock()
        {
            map.extend(
                tools
                    .iter()
                    .map(|spec| (spec.name.clone(), spec.description.clone())),
            );
        }
        self.send(TurnEvent::Route("llm"));
        let mut emotion_sent = false;
        let mut spoke_any = false;
        let mut filler_spoken = false;
        let mut rounds = 0;
        loop {
            // 轮中开窗不会撤回已经读入的个人上下文，真实轮次仍须逐次复查。
            if !self.simulated
                && self
                    .conversation
                    .personal_context
                    .as_ref()
                    .is_some_and(|personal| !personal.permitted(&self.context, scope.as_ref()))
            {
                self.send(TurnEvent::Done {
                    messages: vec![],
                    close: false,
                });
                return;
            }
            let (reply, speaking) = self
                .generate_split(&messages, &tools, &mut emotion_sent)
                .await;
            // 回复里既有要说的开场白又有工具调用：工具不等开场白合成完就开跑，执行工具时再一起等（n115）。
            // 有开场白就算这一轮已经开口（原先合成完才知道；只有开场白整句合成失败时两者不同）
            let overlap = reply.as_ref().is_ok_and(|reply| {
                !reply.tool_calls.is_empty() && moss_voice_providers::text::speakable(&reply.text)
            });
            let mut pending = None;
            let (spoke, streamed) = if overlap {
                pending = Some(speaking);
                (true, String::new())
            } else {
                let (streamed, spoke) = speaking.await;
                (spoke, streamed)
            };
            spoke_any |= spoke;
            let mut reply = match reply {
                Ok(reply) => reply,
                Err(error) => {
                    if spoke && !streamed.trim().is_empty() {
                        // 大模型说到一半出错：已经说出去的半句照样记进历史（n114），下一轮它才知道自己说过什么
                        messages.push(ChatMessage::assistant(streamed));
                    } else if rounds == 0 && !spoke_any {
                        // 首轮 0 字失败：不把孤立的用户问句写进历史，保留未提交的照片供用户重说时沿用
                        messages.truncate(first_new);
                    }
                    let reply_text = spoken_error_reply_with_picker(
                        &settings.error_reply,
                        ErrorStage::Llm,
                        &error,
                        Some(&self.phrase_picker),
                    );
                    self.send(TurnEvent::MarkTurnFailed);
                    self.send(TurnEvent::Failed(error));
                    self.speak_fixed(reply_text).await;
                    break;
                }
            };
            if reply.tool_calls.is_empty() {
                messages.push(ChatMessage::assistant(reply.text));
                break;
            }
            rounds += 1;
            messages.push(ChatMessage::assistant_tools(
                Some(reply.text),
                reply.tool_calls.clone(),
            ));
            // 抢跑：这一轮可能在用户话还没说完时就开始了，工具调用与退出工具都可能有副作用，等会话确认说完再执行
            self.wait_release().await;
            // 不正常执行工具的几种情况（超过轮数、不接话、结束对话、点歌混调）：先把开场白说完，与原先一致
            let special = rounds > settings.max_tool_rounds
                || reply.tool_calls.iter().any(|call| {
                    call.function.name == STAY_SILENT_TOOL
                        || call.function.name == END_CONVERSATION_TOOL
                })
                || (reply.tool_calls.len() != 1
                    && reply
                        .tool_calls
                        .iter()
                        .any(|call| call.function.name == "play_music"));
            if special && let Some(speech) = pending.take() {
                speech.await;
            }
            if rounds > settings.max_tool_rounds {
                // 不执行这一轮的工具；补上结果，保证历史中每个调用都有对应结果
                for call in &reply.tool_calls {
                    messages.push(ChatMessage::tool(
                        call.id.clone(),
                        "工具调用轮数超过上限，未执行",
                    ));
                }
                let error = ProviderError::with_category(
                    moss_voice_providers::DiagCategory::Model,
                    format!("工具调用超过 {} 轮，已停止", settings.max_tool_rounds),
                )
                .hint("大模型反复调用工具没有收尾：换个说法再试，或换一个更擅长工具调用的模型");
                let reply_text = spoken_error_reply_with_picker(
                    &settings.error_reply,
                    ErrorStage::ToolLimit,
                    &error,
                    Some(&self.phrase_picker),
                );
                self.send(TurnEvent::MarkTurnFailed);
                self.send(TurnEvent::Failed(error));
                self.speak_fixed(reply_text).await;
                break;
            }
            if reply
                .tool_calls
                .iter()
                .any(|call| call.function.name == STAY_SILENT_TOOL)
            {
                // 大模型判断这句不是对小智说的：只有它是这一轮的第一个决定、而且是唯一的调用时才当真——
                // 还没出声（没说话、没放过渡语）、没执行过工具，会话据此不回应或让暂停的回答接着说。
                // 混着别的工具（比如急停）时不当真：给它配一个结果，其余工具照常执行；
                // 已经出过声或执行过工具时，当这一轮正常说完（会话照常发 tts stop、记历史）。
                if allow_silent_this_turn
                    && rounds == 1
                    && !spoke_any
                    && !filler_spoken
                    && reply.tool_calls.len() == 1
                {
                    self.send(TurnEvent::NotForMe);
                    return;
                }
                for call in reply
                    .tool_calls
                    .iter()
                    .filter(|call| call.function.name == STAY_SILENT_TOOL)
                {
                    messages.push(ChatMessage::tool(
                        call.id.clone(),
                        "未执行：这句话需要正常处理",
                    ));
                }
                reply
                    .tool_calls
                    .retain(|call| call.function.name != STAY_SILENT_TOOL);
                if reply.tool_calls.is_empty() {
                    if rounds == 1 && !spoke_any {
                        continue;
                    }
                    break;
                }
            }
            if let Some(exit) = reply
                .tool_calls
                .iter()
                .find(|call| call.function.name == END_CONVERSATION_TOOL)
            {
                // 同一轮里的其他工具一律不执行（可能有副作用），补上结果保证历史配对
                for call in &reply.tool_calls {
                    messages.push(ChatMessage::tool(call.id.clone(), "对话已结束"));
                }
                self.send(TurnEvent::Closing);
                if !spoke_any {
                    let farewell = serde_json::from_str::<Value>(&exit.function.arguments)
                        .ok()
                        .and_then(|args| {
                            args["farewell"].as_str().map(str::trim).map(str::to_owned)
                        })
                        .filter(|text| !text.is_empty() && text.chars().count() <= 40)
                        .unwrap_or_else(|| settings.goodbye.clone());
                    self.speak_fixed(&farewell).await;
                }
                self.send(TurnEvent::Done {
                    messages: messages.split_off(first_new),
                    close: true,
                });
                return;
            }
            // Never mix a music playback request with any other tool in the
            // same model turn; other tools could have side effects.
            if reply
                .tool_calls
                .iter()
                .any(|call| call.function.name == "play_music")
                && reply.tool_calls.len() != 1
            {
                self.send(TurnEvent::MarkTurnFailed);
                self.send(TurnEvent::Failed(ProviderError::new(
                    "音乐播放不能和其他工具同时执行",
                )));
                self.speak_fixed("点歌请单独说，不要同时做别的操作").await;
                self.send(TurnEvent::Done {
                    messages: Vec::new(),
                    close: false,
                });
                return;
            }
            // Phase 4 / A08：进入真实工具执行前即不可逆置位，确保工具后第 2 次大模型请求超时/出错时备用请求严格 0 次
            self.failover_ledger.mark_tool_executed();
            if let Some(gate) = &self.gate
                && !gate.tool_latch.enter_tools()
            {
                // 会话已把这一轮作废、合并到新一轮重来：一个工具都不能执行，等任务被中止
                std::future::pending::<()>().await;
            }
            self.send(TurnEvent::ToolsStarted(reply.tool_calls.clone()));
            let mut direct = Vec::new();
            let mut music = None;
            let background = self.gate.as_ref().is_some_and(|gate| gate.allow_background)
                && !self.live_bench_window.as_ref().is_some_and(|check| check())
                && reply.tool_calls.iter().all(|call| {
                    is_slow_query_call(call)
                        || (call.function.name.contains("__")
                            && self
                                .conversation
                                .tools
                                .trusted_read_only(&call.function.name))
                });
            let tool_outcomes = if !spoke_any && !filler_spoken && rounds == 1 && background {
                // 只读慢查询（联网搜索、天气、新闻、知识库）：1 秒内返回就照常回答；
                // 再慢就交给后台继续查，这一轮先说一句就结束，用户可以接着聊，查好了会话再主动播报（n100）
                let mut running = BackgroundQuery {
                    question: question.clone(),
                    handle: tokio::spawn(self.tools_future(reply.tool_calls.clone())),
                };
                match tokio::time::timeout(SLOW_TOOL_FILLER_DELAY, &mut running.handle).await {
                    Ok(outcomes) => outcomes.unwrap_or_else(|_| {
                        reply
                            .tool_calls
                            .iter()
                            .cloned()
                            .map(|call| {
                                let failed = format!("工具 {} 执行失败", call.function.name);
                                (call, ToolOutcome::Reply(failed))
                            })
                            .collect()
                    }),
                    Err(_) => {
                        let bg_filler = self.pick_phrase(PhraseGroup::BackgroundQuery);
                        self.mark_reply_or_filler_started();
                        self.send(TurnEvent::Background(running));
                        self.send(TurnEvent::ToolsFinished(
                            reply
                                .tool_calls
                                .iter()
                                .map(|call| (call.id.clone(), BACKGROUND_TOOL_RESULT.to_owned()))
                                .collect(),
                        ));
                        self.speak_fixed(bg_filler).await;
                        for call in &reply.tool_calls {
                            messages
                                .push(ChatMessage::tool(call.id.clone(), BACKGROUND_TOOL_RESULT));
                        }
                        messages.push(ChatMessage::assistant(bg_filler));
                        break;
                    }
                }
            } else if !spoke_any
                && !filler_spoken
                && !self.wait_cue_sent()
                && rounds == 1
                && let Some(filler_group) = slow_tool_filler_group(&reply.tool_calls)
            {
                let running = self.run_tools(&reply.tool_calls);
                tokio::pin!(running);
                let delay = match filler_group {
                    PhraseGroup::SlowQuery => SLOW_TOOL_FILLER_DELAY,
                    PhraseGroup::SlowGenerate => SLOW_GENERATE_FILLER_DELAY,
                    PhraseGroup::SlowLook
                        if reply.tool_calls.iter().any(|call| {
                            call.function.name == crate::host_camera::CAMERA_LOOK_TOOL_NAME
                        }) =>
                    {
                        // 统一看图入口若命中“多源口头询问 / 不可用拒拍 / 视觉未开”会在几毫秒内返回 Speak，
                        // 留 80ms 早退窗避免先抢播“好，我看一眼”再反问选哪个摄像头。
                        SLOW_GENERATE_FILLER_DELAY
                    }
                    _ => Duration::ZERO,
                };
                let early = if delay.is_zero() {
                    None
                } else {
                    tokio::time::timeout(delay, &mut running).await.ok()
                };
                match early {
                    Some(outcomes) => outcomes,
                    None => {
                        // 一定要几秒的工具：闸门已放行，边应一声边跑工具（n113）；若等待提示语刚播过则不再叠播
                        if self.claim_filler_unless_wait_cue() {
                            let filler = self.pick_phrase(filler_group);
                            filler_spoken = true;
                            let (_, outcomes) = tokio::join!(self.speak_fixed(filler), running);
                            outcomes
                        } else {
                            running.await
                        }
                    }
                }
            } else if let Some(speech) = pending.take() {
                // 开场白边合成边播，工具同时跑（n115）
                let (_, outcomes) = tokio::join!(speech, self.run_tools(&reply.tool_calls));
                outcomes
            } else {
                self.run_tools(&reply.tool_calls).await
            };
            debug_assert!(pending.is_none(), "开场白必须在执行工具时等完");
            let mut finished = Vec::with_capacity(tool_outcomes.len());
            for (call, outcome) in tool_outcomes {
                let content = match outcome {
                    ToolOutcome::Reply(content) => content,
                    ToolOutcome::Speak(content) => {
                        direct.push(content.clone());
                        content
                    }
                    ToolOutcome::PlayMusic { track_id, title } => {
                        music = Some((track_id, title));
                        "歌曲已由设备会话接管，等待开始播放".into()
                    }
                };
                finished.push((call.id.clone(), content.clone()));
                messages.push(ChatMessage::tool(call.id, content));
            }
            self.send(TurnEvent::ToolsFinished(finished));
            if let Some((track_id, title)) = music {
                self.send(TurnEvent::PlayMusic { track_id, title });
                // Music is an independent playback source, not a spoken LLM answer.
                // Do not copy tool parameters/paths into persistent dialog history.
                self.send(TurnEvent::Done {
                    messages: Vec::new(),
                    close: false,
                });
                return;
            }
            if !direct.is_empty() {
                let spoken = direct.join("。");
                for sentence in direct {
                    self.speak_fixed(&sentence).await;
                }
                messages.push(ChatMessage::assistant(spoken));
                break;
            }
        }
        self.send(TurnEvent::Done {
            messages: messages.split_off(first_new),
            close: false,
        });
    }
}

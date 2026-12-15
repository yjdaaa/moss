use super::*;

impl Turn {
    pub(super) async fn fixed_tool(
        &self,
        name: &str,
        arguments: Value,
    ) -> crate::tools::ToolHostResult {
        let began = Instant::now();
        let arguments = arguments.to_string();
        let result = tokio::time::timeout(
            self.conversation.settings.tool_timeout,
            self.conversation
                .tools
                .call_raw(&self.context, name, &arguments),
        )
        .await
        .unwrap_or_else(|_| crate::tools::ToolHostResult {
            success: false,
            result: "工具执行超时".into(),
            detail: None,
        });
        let elapsed_ms = began.elapsed().as_millis() as u64;
        self.send(TurnEvent::ToolTiming {
            name: name.into(),
            ms: elapsed_ms,
        });
        if self.trace_on() {
            // 快路径直接调用的工具（不经大模型）：与大模型发起的工具调用一样记下参数、完整结果与耗时
            self.emit_trace(
                "tool_call",
                serde_json::json!({
                    "name": name,
                    "arguments": arguments,
                    "success": result.success,
                    "result_kind": "reply",
                    "result": result.result,
                    "elapsed_ms": elapsed_ms,
                    "fast_route": true,
                }),
            );
        }
        self.send(TurnEvent::ToolDebug {
            name: name.into(),
            arguments,
            result: result.result.clone(),
            ms: elapsed_ms,
            blocked: false,
            block_reason: None,
        });
        result
    }

    pub(super) async fn read_reply(&self, intent: crate::fast::ReadIntent) -> String {
        use crate::fast::{ReadIntent, body};
        use serde_json::json;
        if matches!(intent, ReadIntent::Status | ReadIntent::Connection) {
            let (tool, args) = if intent == ReadIntent::Status {
                ("laser_safe_action_tool", json!({"action":"status"}))
            } else {
                ("check_laser_connection_tool", json!({}))
            };
            let result = self.fixed_tool(tool, args).await;
            return if result.success {
                format!("查询结果：{}", result.result)
            } else {
                read_failure_speech(&result.result, "查询失败")
            };
        }
        let recent = self
            .fixed_tool("laser_workflow_tool", json!({"action":"recent"}))
            .await;
        if !recent.success {
            return read_failure_speech(&recent.result, "查询失败");
        }
        let recent = body(&recent);
        let active: Vec<&Value> = recent["workflows"]
            .as_array()
            .map(|items| items.iter().filter(|v| v["status"] == "sending").collect())
            .unwrap_or_default();
        if active.is_empty() {
            // 没有在途任务：不再一律回“没有找到”。材料只在加工中有意义，
            // 进度与剩余时间改为按最近一条记录回答终态（2026-11-02 用户要求）。
            if intent == ReadIntent::Material {
                return "没有找到正在发送的加工任务，无法确定当前加工进度或材料。".into();
            }
            let latest = recent["workflows"].as_array().and_then(|items| {
                items
                    .iter()
                    .max_by_key(|record| record["updated_at"].as_u64().unwrap_or(0))
            });
            return match latest {
                Some(record) => terminal_reply(record),
                None => "还没有任何加工任务记录。".into(),
            };
        }
        if active.len() != 1 {
            return "找到多个正在发送的任务，无法确定你询问的是哪个，请说明任务。".into();
        }
        let Some(id) = active[0]["workflow_id"].as_str() else {
            return "任务记录缺少编号，无法读取当前进度。".into();
        };
        let result = self
            .fixed_tool(
                "laser_workflow_tool",
                json!({"action":"status","workflow_id":id}),
            )
            .await;
        if !result.success {
            return read_failure_speech(&result.result, "查询失败");
        }
        let record = body(&result);
        if intent == ReadIntent::Material {
            let input = &record["input"];
            let (Some(material), Some(thickness)) =
                (input["material"].as_str(), input["thickness_mm"].as_f64())
            else {
                return "当前任务没有完整的材料与厚度记录，无法确定材料参数。".into();
            };
            let mut args = json!({"action":"get","material":material,"thickness_mm":thickness});
            for key in ["laser_mode", "engraving_mode"] {
                if let Some(v) = input[key].as_str() {
                    args[key] = json!(v);
                }
            }
            let result = self.fixed_tool("material_params_tool", args).await;
            if !result.success {
                return read_failure_speech(&result.result, "材料参数查询失败");
            }
            let params = body(&result);
            let (Some(power), Some(speed), Some(passes)) = (
                params["laser_max_power"].as_f64(),
                params["feed_rate"].as_f64(),
                params["passes"].as_u64(),
            ) else {
                return format!("当前材料是{material}，厚度{thickness}毫米；参数记录不完整。");
            };
            return format!(
                "当前材料是{material}，厚度{thickness}毫米；材料库建议功率{power}，速度每分钟{speed}毫米，{passes}次。建议参数不代表设备当前设置。"
            );
        }
        let progress = &record["send_result"];
        let prefix = match (
            progress["lines_sent"].as_u64(),
            progress["total_lines"].as_u64(),
        ) {
            (Some(sent), Some(total)) if total > 0 && sent <= total => format!(
                "已发送{sent}行，共{total}行，发送进度百分之{}。这不是物理加工完成比例。",
                sent.saturating_mul(100) / total
            ),
            _ => "当前任务没有可信的发送进度数据。".into(),
        };
        if intent == ReadIntent::Remaining {
            format!("{prefix}目前没有可信的剩余加工时间估计。")
        } else {
            prefix
        }
    }

    pub(super) async fn resolve_person(
        &self,
        identity: Option<crate::person_context::IdentityTask>,
    ) -> Result<Option<crate::person_context::PersonScope>, ()> {
        self.resolve_person_noting_short(identity)
            .await
            .map(|(scope, _)| scope)
    }

    /// 同 [`Self::resolve_person`]，另返回“这句太短、没做声纹比对”（只供“再说一遍”快路径参考，n211）。
    pub(super) async fn resolve_person_noting_short(
        &self,
        identity: Option<crate::person_context::IdentityTask>,
    ) -> Result<(Option<crate::person_context::PersonScope>, bool), ()> {
        let Some(personal) = &self.conversation.personal_context else {
            return Ok((None, false));
        };
        let (scope, verified, too_short) = match identity {
            Some(task) => match task.finish_outcome().await {
                crate::person_context::IdentityOutcome::Resolved(Some(scope)) => {
                    (Some(scope), true, false)
                }
                crate::person_context::IdentityOutcome::SkippedShortDuration => (None, false, true),
                crate::person_context::IdentityOutcome::Resolved(None)
                | crate::person_context::IdentityOutcome::Denied => (None, false, false),
            },
            None => (None, false, false),
        };
        if !personal.permitted(&self.context, scope.as_ref()) {
            return Err(());
        }
        self.send(TurnEvent::PersonResolved {
            scope: scope.clone(),
            verified,
        });
        Ok((scope, too_short))
    }

    pub(super) async fn fast_answer(
        &self,
        text: &str,
        identity: &mut Option<crate::person_context::IdentityTask>,
        personal_prefix: &mut Vec<ChatMessage>,
    ) -> bool {
        let stop = crate::fast::is_stop(text);
        let read = self
            .conversation
            .settings
            .read_only_shortcuts
            .then(|| crate::fast::read_intent(text))
            .flatten();
        if !stop && read.is_none() {
            return false;
        }
        if stop {
            let _ = identity.take();
        } else {
            // 仅整句停止快路径免等抢跑闸门；只读快答会打开串口/Telnet 握手并播报，须排在 TurnGate 放行与工具闩之后
            self.wait_release().await;
            if let Some(gate) = self.gate.as_ref().filter(|gate| gate.hold_llm)
                && let Some(fresh) = gate
                    .fresh_history
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take())
            {
                *personal_prefix = fresh;
            }
            if let Some(gate) = &self.gate
                && !gate.tool_latch.enter_tools()
            {
                std::future::pending::<()>().await;
            }
            if !self.simulated && self.resolve_person(identity.take()).await.is_err() {
                return true;
            }
        }
        self.timing("fast_route");
        if stop {
            self.send(TurnEvent::Route("fast_stop"));
            let effective_simulated =
                self.simulated || self.live_bench_window.as_ref().is_some_and(|check| check());
            if effective_simulated {
                let active_job = self
                    .conversation
                    .tools
                    .has_active_laser_job(&self.context)
                    .await;
                if active_job != Some(false) {
                    let reason = "模拟轮次的停止命令未执行".to_owned();
                    self.send(TurnEvent::StopSkipped(reason.clone()));
                    self.emit_trace(
                        "simulated_stop_skipped",
                        serde_json::json!({
                            "reason": &reason,
                            "active_job": active_job,
                            "text": text,
                        }),
                    );
                    let reply = "当前有加工任务正在运行，模拟轮次的停止命令未执行。".to_owned();
                    self.speak_fixed(&reply).await;
                    let mut done_msgs =
                        if !self.simulated && self.conversation.personal_context.is_some() {
                            std::mem::take(personal_prefix)
                        } else {
                            Vec::new()
                        };
                    done_msgs.push(ChatMessage::user(text));
                    done_msgs.push(ChatMessage::assistant(reply));
                    self.send(TurnEvent::Done {
                        messages: done_msgs,
                        close: false,
                    });
                    return true;
                }
            }
        } else if read.is_some() {
            self.send(TurnEvent::Route("fast_read"));
        }
        let reply = if stop {
            let result = self
                .fixed_tool(
                    "laser_safe_action_tool",
                    serde_json::json!({"action":"emergency_stop","confirmed":true}),
                )
                .await;
            if result.success {
                STOP_OK_SPEECH.into()
            } else {
                STOP_ERR_SPEECH.into()
            }
        } else if let Some(read) = read {
            self.read_reply(read).await
        } else {
            return false;
        };
        if stop {
            self.speak_fixed(&reply).await;
        } else if !self.speak(reply.clone()).await {
            self.send(TurnEvent::TextReply(reply.clone()));
        }
        let mut done_msgs = if !self.simulated && self.conversation.personal_context.is_some() {
            std::mem::take(personal_prefix)
        } else {
            Vec::new()
        };
        done_msgs.push(ChatMessage::user(text));
        done_msgs.push(ChatMessage::assistant(reply));
        self.send(TurnEvent::Done {
            messages: done_msgs,
            close: false,
        });
        true
    }
}

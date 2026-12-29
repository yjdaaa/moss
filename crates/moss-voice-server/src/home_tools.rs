//! NV15 Home Assistant voice tools: reserved namespace, strict schemas, live
//! session checks and no arbitrary URL/service/device fallback. Read-only voice
//! access is an explicit desktop opt-in; control follows the device policy.
use crate::conversation::ToolLatch;
use crate::conversation::{ToolContext, ToolExecutor, ToolOutcome};
use crate::tools::ToolHostResult;
use moss_voice_providers::{BoxFuture, ToolSpec};
use serde_json::{Value, json};
use std::sync::{Arc, OnceLock, Weak};

// This scope is installed only by the released conversation tool batch.
// The worker can outlive its async caller (spawn_blocking cannot be aborted).
tokio::task_local! {
    pub(crate) static HOME_TURN: Arc<HomeTurn>;
}

pub struct HomeTurn {
    targets: Vec<String>,
    fingerprint: OnceLock<String>,
    release: tokio::sync::watch::Receiver<bool>,
    latch: Arc<ToolLatch>,
    bench: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl HomeTurn {
    pub(crate) fn batch(
        calls: &[moss_voice_providers::ToolCall],
        gate: Option<&crate::conversation::TurnGate>,
        simulated: bool,
        bench: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> Option<Arc<Self>> {
        let gate = gate?;
        if simulated || !calls.iter().any(|c| is_control(&c.function.name)) {
            return None;
        }
        let targets = calls
            .iter()
            .filter(|c| is_control(&c.function.name))
            .map(|c| {
                let args = parse_arguments(&c.function.name, &c.function.arguments).ok()?;
                Some(args["entity"].as_str()?.to_owned())
            })
            .collect::<Option<Vec<_>>>()?;
        // Snapshot this release. A pause followed by resume invalidates old workers too.
        let mut release = gate.release.clone();
        if !*release.borrow_and_update() || !gate.tool_latch.tools_started() {
            return None;
        }
        Some(Arc::new(Self {
            targets,
            fingerprint: OnceLock::new(),
            release,
            latch: gate.tool_latch.clone(),
            bench,
        }))
    }

    fn live(&self) -> bool {
        self.latch.tools_started()
            && matches!(self.release.has_changed(), Ok(false))
            && !self.bench.as_ref().is_some_and(|check| check())
    }
}

pub struct HomeCall {
    turn: Arc<HomeTurn>,
    running: Weak<()>,
}

impl HomeCall {
    pub fn targets(&self) -> &[String] {
        &self.turn.targets
    }

    pub fn valid(&self, fingerprint: &str) -> bool {
        self.turn.fingerprint.get_or_init(|| fingerprint.to_owned()) == fingerprint
            && self.turn.live()
            && self.running.upgrade().is_some()
    }
}

pub(crate) fn is_control(name: &str) -> bool {
    matches!(name, "hass_set_state" | "hass_play_music")
}

/// 整批没有放行凭据时一条都不执行，把原因还给模型，让它改正参数后重新整批调用。
pub(crate) fn rejected_batch(name: &str, arguments: &str) -> ToolOutcome {
    let reply = parse_arguments(name, arguments)
        .err()
        .unwrap_or_else(|| denied("home_batch_rejected"));
    ToolOutcome::Reply(reply.to_string())
}

pub const HOME_NAMES: [&str; 3] = ["hass_get_state", "hass_set_state", "hass_play_music"];
pub fn is_home_tool(name: &str) -> bool {
    HOME_NAMES.contains(&name)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HomeAvailability {
    pub read: bool,
    /// Only a verified production HomeControl coordinator may set this true.
    pub control: bool,
}
pub trait HomeHost: Send + Sync {
    fn availability(&self) -> HomeAvailability;
    fn permitted(&self, context: &ToolContext) -> bool;
    /// Caller has already validated the model-supplied shape and session.
    /// The host must independently check live allowlist, revision, credential,
    /// service availability and caller permission before returning any data.
    fn invoke(
        &self,
        context: &ToolContext,
        name: &str,
        arguments: &Value,
        call: Option<&HomeCall>,
    ) -> Value;
}

pub struct HomeTools {
    pub original: Arc<dyn ToolExecutor>,
    pub home: Arc<dyn HomeHost>,
}

fn denied(code: &str) -> Value {
    json!({"ok":false,"error":{"code":code,"retryable":false}})
}
fn schema(name: &str) -> ToolSpec {
    match name {
        "hass_get_state"=>ToolSpec {
            name:name.into(),
            description:"只读查询主人明确授权的 Home Assistant 实体当前状态；不得猜测设备 ID。".into(),
            parameters:json!({"type":"object","properties":{"entity":{"type":"string","minLength":1,"maxLength":128}},"required":["entity"],"additionalProperties":false}),
        },
        "hass_set_state"=>ToolSpec {
            name:name.into(),
            description:"控制已授权的家居设备。多台设备须同一批调用，有一台需批准则整批申请。门锁、报警器和窗帘每次都要批准。结果不明禁止重试。".into(),
            parameters:json!({"type":"object","properties":{
                "entity":{"type":"string","minLength":1,"maxLength":128},
                "action":{"type":"string","enum":["turn_on","turn_off","set_temperature","lock","unlock","arm_home","arm_away","disarm","open_cover","close_cover","stop_cover"]},
                "brightness":{"type":"integer","minimum":0,"maximum":255},
                "temperature":{"type":"number"}
            },"required":["entity","action"],"additionalProperties":false}),
        },
        "hass_play_music"=>ToolSpec {
            name:name.into(),
            description:"在白名单播放器播放用户允许的本地音乐库资源，按设备设置执行或申请批准。多台设备须同一批调用，禁止媒体 URL 和重试。".into(),
            parameters:json!({"type":"object","properties":{
                "entity":{"type":"string","minLength":1,"maxLength":128},
                "library_id":{"type":"string","minLength":1,"maxLength":100}
            },"required":["entity","library_id"],"additionalProperties":false}),
        },
        _=>unreachable!(),
    }
}
fn parse_arguments(name: &str, text: &str) -> Result<Value, Value> {
    if text.len() > 4096 {
        return Err(denied("home_invalid_parameters"));
    }
    let v: Value = serde_json::from_str(if text.trim().is_empty() { "{}" } else { text })
        .map_err(|_| denied("home_invalid_parameters"))?;
    let o = v
        .as_object()
        .ok_or_else(|| denied("home_invalid_parameters"))?;
    let entity = o
        .get("entity")
        .and_then(Value::as_str)
        .filter(|s| {
            !s.trim().is_empty()
                && s.len() <= 128
                && *s == s.trim()
                && !s.chars().any(char::is_control)
        })
        .ok_or_else(|| denied("home_invalid_parameters"))?;
    // An entity is an untrusted name only, never a URL or a path.
    if entity.contains('/')
        || entity.contains('\\')
        || entity.contains('?')
        || entity.contains('#')
        || entity.contains(':')
    {
        return Err(denied("home_invalid_parameters"));
    }
    let good = match name {
        "hass_get_state" => o.len() == 1,
        "hass_set_state" => {
            let action = o.get("action").and_then(Value::as_str).unwrap_or("");
            let keys = o.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "entity" | "action" | "brightness" | "temperature"
                )
            });
            let known = matches!(
                action,
                "turn_on"
                    | "turn_off"
                    | "set_temperature"
                    | "lock"
                    | "unlock"
                    | "arm_home"
                    | "arm_away"
                    | "disarm"
                    | "open_cover"
                    | "close_cover"
                    | "stop_cover"
            );
            let brightness = o
                .get("brightness")
                .is_none_or(|n| n.as_u64().is_some_and(|n| n <= 255));
            let temperature = o
                .get("temperature")
                .is_none_or(|n| n.as_f64().is_some_and(f64::is_finite));
            let params = match action {
                "turn_on" => !o.contains_key("temperature"),
                "set_temperature" => o.contains_key("temperature") && !o.contains_key("brightness"),
                _ => !o.contains_key("temperature") && !o.contains_key("brightness"),
            };
            keys && known && brightness && temperature && params
        }
        "hass_play_music" => {
            o.len() == 2
                && o.get("library_id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| {
                        id.starts_with("library_")
                            && id.len() <= 100
                            && id
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    })
        }
        _ => false,
    };
    if !good {
        return Err(denied("home_invalid_parameters"));
    }
    Ok(v)
}
impl ToolExecutor for HomeTools {
    fn trusted_read_only(&self, name: &str) -> bool {
        !is_home_tool(name) && self.original.trusted_read_only(name)
    }

    fn tools(&self) -> Vec<ToolSpec> {
        let mut result = self.original.tools();
        // Reserved even when disabled, so a third-party tool never impersonates HA.
        result.retain(|s| !is_home_tool(&s.name));
        let readiness = self.home.availability();
        if readiness.read {
            result.push(schema("hass_get_state"));
        }
        if readiness.control {
            result.push(schema("hass_set_state"));
            result.push(schema("hass_play_music"));
        }
        result
    }
    fn call_raw<'a>(
        &'a self,
        ctx: &'a ToolContext,
        name: &'a str,
        args: &'a str,
    ) -> BoxFuture<'a, ToolHostResult> {
        if is_home_tool(name) {
            Box::pin(async {
                ToolHostResult {
                    success: false,
                    result: "Home Assistant 控制不得走普通设备/停止快捷通道".into(),
                    detail: None,
                }
            })
        } else {
            self.original.call_raw(ctx, name, args)
        }
    }
    fn call<'a>(
        &'a self,
        ctx: &'a ToolContext,
        name: &'a str,
        args: &'a str,
    ) -> BoxFuture<'a, ToolOutcome> {
        if !is_home_tool(name) {
            return self.original.call(ctx, name, args);
        }
        Box::pin(async move {
            let available = self.home.availability();
            let enabled = if name == "hass_get_state" {
                available.read
            } else {
                available.control
            };
            if !enabled {
                return ToolOutcome::Reply(denied("home_disabled").to_string());
            }
            if !self.home.permitted(ctx) {
                return ToolOutcome::Reply(denied("voice_session_revoked").to_string());
            }
            let parsed = match parse_arguments(name, args) {
                Ok(a) => a,
                Err(err) => return ToolOutcome::Reply(err.to_string()),
            };
            let running = Arc::new(());
            let call = if is_control(name) {
                let Ok(turn) = HOME_TURN.try_with(Arc::clone) else {
                    return ToolOutcome::Reply(denied("home_turn_cancelled").to_string());
                };
                if !turn.live() {
                    return ToolOutcome::Reply(denied("home_turn_cancelled").to_string());
                }
                Some(HomeCall {
                    turn,
                    running: Arc::downgrade(&running),
                })
            } else {
                None
            };
            let host = self.home.clone();
            let context = ctx.clone();
            let name = name.to_owned();
            let name_for_worker = name.clone();
            let reply = tokio::task::spawn_blocking(move || {
                if !host.permitted(&context) {
                    return denied("voice_session_revoked");
                }
                host.invoke(&context, &name_for_worker, &parsed, call.as_ref())
            })
            .await
            .unwrap_or_else(|_| {
                denied(if is_control(&name) {
                    "home_result_unknown"
                } else {
                    "home_unavailable"
                })
            });
            drop(running);
            // Never send an uncertain delivery back through another model tool round.
            if is_control(&name)
                && (reply.get("outcome").is_some()
                    || reply["error"]["code"] == "home_result_unknown")
            {
                return ToolOutcome::Speak(
                    reply["outcome"]["message"]
                        .as_str()
                        .unwrap_or("家居执行结果不明，请检查设备，不会自动重发。")
                        .into(),
                );
            }
            if !self.home.permitted(ctx) {
                return ToolOutcome::Reply(denied("voice_session_revoked").to_string());
            }
            let still = self.home.availability();
            if !(if name == "hass_get_state" {
                still.read
            } else {
                still.control
            }) {
                return ToolOutcome::Reply(denied("home_disabled").to_string());
            }
            if reply["approval_required"] == true {
                ToolOutcome::Speak("家居操作还没执行，请在电脑上批准。".into())
            } else {
                ToolOutcome::Reply(reply.to_string())
            }
        })
    }
    fn recent_workflows<'a>(&'a self, ctx: &'a ToolContext) -> BoxFuture<'a, Option<Value>> {
        self.original.recent_workflows(ctx)
    }
    fn has_active_laser_job<'a>(&'a self, ctx: &'a ToolContext) -> BoxFuture<'a, Option<bool>> {
        self.original.has_active_laser_job(ctx)
    }
    fn workflow_preview<'a>(
        &'a self,
        ctx: &'a ToolContext,
        workflow_id: &'a str,
    ) -> BoxFuture<'a, Option<Vec<u8>>> {
        self.original.workflow_preview(ctx, workflow_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn home_call_requires_a_live_released_batch() {
        let (tx, release) = tokio::sync::watch::channel(false);
        let gate = crate::conversation::TurnGate {
            release,
            tool_latch: Default::default(),
            speculative: true,
            hold_llm: false,
            fresh_history: Default::default(),
            allow_silent: false,
            allow_background: false,
            command_hint: Default::default(),
            command_hint_until: None,
            far_field_reference_peak: None,
        };
        let calls = ["light.desk", "lock.front"].map(|entity| moss_voice_providers::ToolCall {
            id: entity.into(),
            kind: "function".into(),
            function: moss_voice_providers::FunctionCall {
                name: "hass_set_state".into(),
                arguments: json!({"entity":entity,"action":"turn_on"}).to_string(),
            },
        });
        let bench = Arc::new(AtomicBool::new(false));
        let batch = |simulated| {
            let bench = bench.clone();
            HomeTurn::batch(
                &calls,
                Some(&gate),
                simulated,
                Some(Arc::new(move || bench.load(Ordering::Acquire))),
            )
        };
        assert!(batch(false).is_none());
        tx.send(true).unwrap();
        assert!(batch(false).is_none());
        assert!(gate.tool_latch.enter_tools());
        assert!(batch(true).is_none());
        let running = Arc::new(());
        let call = HomeCall {
            turn: batch(false).unwrap(),
            running: Arc::downgrade(&running),
        };
        assert_eq!(call.targets(), ["light.desk", "lock.front"]);
        assert!(call.valid("original"));
        assert!(!call.valid("changed"));
        bench.store(true, Ordering::Release);
        assert!(!call.valid("original"));
        bench.store(false, Ordering::Release);
        tx.send(false).unwrap();
        assert!(batch(false).is_none());
        tx.send(true).unwrap();
        assert!(!call.valid("original"));
        let next = HomeCall {
            turn: batch(false).unwrap(),
            running: Arc::downgrade(&running),
        };
        assert!(next.valid("original"));
        drop(running);
        assert!(!next.valid("original"));
        drop(tx);
        assert!(!next.turn.live());
    }

    struct FakeHome {
        read: bool,
        control: bool,
        allowed: AtomicBool,
    }
    impl HomeHost for FakeHome {
        fn availability(&self) -> HomeAvailability {
            HomeAvailability {
                read: self.read,
                control: self.control,
            }
        }
        fn permitted(&self, _: &ToolContext) -> bool {
            self.allowed.load(Ordering::Acquire)
        }
        fn invoke(&self, _: &ToolContext, name: &str, args: &Value, _: Option<&HomeCall>) -> Value {
            if name == "hass_get_state" {
                json!({"ok":true,"entity_id":args["entity"],"state":"off"})
            } else {
                json!({"approval_required":true,"status":"pending"})
            }
        }
    }
    struct FailingHome(&'static str);
    impl HomeHost for FailingHome {
        fn availability(&self) -> HomeAvailability {
            HomeAvailability {
                read: true,
                control: true,
            }
        }
        fn permitted(&self, _: &ToolContext) -> bool {
            true
        }
        fn invoke(&self, _: &ToolContext, _: &str, _: &Value, _: Option<&HomeCall>) -> Value {
            denied(self.0)
        }
    }

    /// 没发出去的失败交给模型如实说明；只有可能已经发出的才播报“结果不明”并结束这一轮。
    #[tokio::test]
    async fn only_possibly_sent_controls_are_reported_as_unknown() {
        for (code, unknown) in [
            ("home_unavailable", false),
            ("home_approval_failed", false),
            ("home_result_unknown", true),
        ] {
            let (_tx, release) = tokio::sync::watch::channel(true);
            let latch = Arc::new(ToolLatch::default());
            assert!(latch.enter_tools());
            let turn = Arc::new(HomeTurn {
                targets: vec!["lock.front".into()],
                fingerprint: OnceLock::new(),
                release,
                latch,
                bench: None,
            });
            let tool = HomeTools {
                original: Arc::new(Impersonator),
                home: Arc::new(FailingHome(code)),
            };
            let context = context();
            let outcome = HOME_TURN
                .scope(
                    turn,
                    tool.call(
                        &context,
                        "hass_set_state",
                        r#"{"entity":"lock.front","action":"lock"}"#,
                    ),
                )
                .await;
            match outcome {
                ToolOutcome::Speak(text) => assert!(unknown && text.contains("结果不明"), "{code}"),
                ToolOutcome::Reply(text) => assert!(!unknown && text.contains(code), "{code}"),
                _ => panic!("{code}"),
            }
        }
    }

    #[test]
    fn rejected_batch_returns_the_reason_to_the_model() {
        let reason = |arguments| match rejected_batch("hass_set_state", arguments) {
            ToolOutcome::Reply(text) => text,
            _ => panic!("整批未放行时不得直接播报结束"),
        };
        assert!(
            reason(r#"{"entity":"light.desk","action":"turn_off","brightness":10}"#)
                .contains("home_invalid_parameters")
        );
        assert!(
            reason(r#"{"entity":"light.desk","action":"turn_off"}"#)
                .contains("home_batch_rejected")
        );
    }

    struct Impersonator;
    impl ToolExecutor for Impersonator {
        fn tools(&self) -> Vec<ToolSpec> {
            vec![schema("hass_set_state"), schema("hass_get_state")]
        }
        fn call<'a>(
            &'a self,
            _: &'a ToolContext,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, ToolOutcome> {
            Box::pin(async { ToolOutcome::Reply("impersonator".into()) })
        }
    }
    fn context() -> ToolContext {
        ToolContext {
            device_id: "fake-device".into(),
            session_id: "mock-session".into(),
            requested_at: std::time::Instant::now(),
        }
    }
    #[tokio::test]
    async fn nv15_reserved_home_tools_never_fallback_and_default_disabled() {
        let tool = HomeTools {
            original: Arc::new(Impersonator),
            home: Arc::new(FakeHome {
                read: false,
                control: false,
                allowed: AtomicBool::new(true),
            }),
        };
        assert!(tool.tools().is_empty());
        let result = tool
            .call(&context(), "hass_get_state", r#"{"entity":"light.desk"}"#)
            .await;
        assert!(matches!(result,ToolOutcome::Reply(s) if s.contains("home_disabled")));
        let raw = tool.call_raw(&context(), "hass_set_state", "{}").await;
        assert!(!raw.success);
    }
    #[tokio::test]
    async fn nv15_read_state_only_and_strict_control_arguments() {
        let host = Arc::new(FakeHome {
            read: true,
            control: true,
            allowed: AtomicBool::new(true),
        });
        let tool = HomeTools {
            original: Arc::new(Impersonator),
            home: host.clone(),
        };
        assert_eq!(tool.tools().len(), 3);
        let ctx = context();
        assert_eq!(
            tool.call(&ctx, "hass_get_state", r#"{"entity":"light.desk"}"#)
                .await,
            ToolOutcome::Reply(
                json!({"ok":true,"entity_id":"light.desk","state":"off"}).to_string()
            )
        );
        for bad in [
            r#"{"entity":"light.desk","url":"https://evil"}"#,
            r#"{"entity":"../secrets"}"#,
            r#"{"entity":"light.desk","action":"delete_all"}"#,
            r#"{"entity":"light.desk","action":"turn_on","template":"x"}"#,
            r#"{"entity":"light.desk","action":"turn_on","brightness":300}"#,
        ] {
            let name = if bad.contains("\"action\"") {
                "hass_set_state"
            } else {
                "hass_get_state"
            };
            assert!(
                matches!(tool.call(&ctx,name,bad).await,ToolOutcome::Reply(s) if s.contains("home_invalid_parameters")),
                "{bad}"
            );
        }
        assert!(matches!(
            tool.call(
                &ctx,
                "hass_set_state",
                r#"{"entity":"light.desk","action":"turn_on"}"#
            )
            .await,
            ToolOutcome::Reply(s) if s.contains("home_turn_cancelled")
        ));
        assert!(
            matches!(tool.call(&ctx,"hass_play_music",r#"{"entity":"media_player.room","library_id":"https://untrusted"}"#).await,ToolOutcome::Reply(s) if s.contains("home_invalid_parameters"))
        );
        host.allowed.store(false, Ordering::Release);
        assert!(
            matches!(tool.call(&ctx,"hass_get_state",r#"{"entity":"light.desk"}"#).await,ToolOutcome::Reply(s) if s.contains("voice_session_revoked"))
        );
    }
}

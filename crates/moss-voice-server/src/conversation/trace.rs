use super::*;

#[derive(Default)]
pub(super) struct LlmRequestDedupState {
    date: Option<chrono::NaiveDate>,
    dir: Option<std::path::PathBuf>,
    clear_epoch: Option<u64>,
    system_sha256: Option<String>,
    tools_sha256: Option<String>,
}

/// 会话级 `llm_request` 去重缓存：同一会话同一天内首条静态系统提示词（`messages[0]`）或工具定义未变时
/// 仅记录 SHA-256 哈希；跨零点、换过程记录目录、清空过程记录或内容变化时重新写出全量，其余动态系统消息照常原位保留。
#[derive(Clone, Default)]
pub(crate) struct LlmRequestDedupCache {
    inner: Arc<Mutex<LlmRequestDedupState>>,
}

pub(super) fn sha256_hex_json(value: &Value) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub(super) fn build_llm_request_trace_payload_with(
    round: u32,
    fallback: bool,
    messages: &[ChatMessage],
    tools: &[ToolSpec],
    today: chrono::NaiveDate,
    trace_dir: Option<std::path::PathBuf>,
    clear_epoch: Option<u64>,
    dedup: Option<&LlmRequestDedupCache>,
) -> Value {
    // 仅对 messages[0]（n175 保证同会话逐字不变的静态主系统提示词）做哈希去重；
    // messages[1..] 中的时钟行、检索摘要等动态 system 消息与对话历史照常原位记录。
    let first_system = messages
        .first()
        .filter(|m| m.role == moss_voice_providers::Role::System);
    let tools_json: Vec<Value> = tools.iter().map(ToolSpec::to_openai).collect();
    let system_sha256 = first_system
        .map(|m| sha256_hex_json(&serde_json::to_value(m).unwrap_or(Value::Null)))
        .unwrap_or_else(|| sha256_hex_json(&Value::Null));
    let tools_sha256 = sha256_hex_json(&Value::Array(tools_json.clone()));

    let (system_same, tools_same) = if let Some(cache) = dedup {
        let mut guard = cache
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let same_context =
            guard.date == Some(today) && guard.dir == trace_dir && guard.clear_epoch == clear_epoch;
        let sys_same = same_context
            && first_system.is_some()
            && guard.system_sha256.as_deref() == Some(system_sha256.as_str());
        let tl_same = same_context
            && !tools_json.is_empty()
            && guard.tools_sha256.as_deref() == Some(tools_sha256.as_str());
        guard.date = Some(today);
        guard.dir = trace_dir;
        guard.clear_epoch = clear_epoch;
        guard.system_sha256 = first_system.map(|_| system_sha256.clone());
        guard.tools_sha256 = (!tools_json.is_empty()).then(|| tools_sha256.clone());
        (sys_same, tl_same)
    } else {
        (false, false)
    };

    let logged_messages: &[ChatMessage] = if system_same {
        &messages[1..]
    } else {
        messages
    };

    let mut map = serde_json::Map::new();
    map.insert("round".into(), Value::from(round));
    map.insert("fallback".into(), Value::from(fallback));
    map.insert("message_count".into(), Value::from(messages.len()));
    map.insert("tool_count".into(), Value::from(tools.len()));
    map.insert("system_sha256".into(), Value::from(system_sha256));
    map.insert("tools_sha256".into(), Value::from(tools_sha256));
    if system_same {
        map.insert("system_same".into(), Value::from(true));
    }
    if tools_same {
        map.insert("tools_same".into(), Value::from(true));
    }
    map.insert(
        "messages".into(),
        serde_json::to_value(logged_messages).unwrap_or(Value::Array(Vec::new())),
    );
    if !tools_same {
        map.insert("tools".into(), Value::Array(tools_json));
    }
    Value::Object(map)
}

#[derive(Clone)]
pub(crate) struct TurnTrace {
    pub trace: Option<laser_runtime::ProcessTrace>,
    pub flow: String,
    pub turn: u64,
    pub llm_dedup: Option<LlmRequestDedupCache>,
}

impl TurnTrace {
    pub(super) fn emit(&self, context: &ToolContext, kind: &'static str, data: Value) -> bool {
        let Some(ref trace) = self.trace else {
            return false;
        };
        if !trace.enabled() {
            return true;
        }
        crate::session::write_voice_trace(
            trace,
            &context.session_id,
            &context.device_id,
            &self.flow,
            self.turn,
            kind,
            data,
        );
        true
    }
}

/// n150 主合成限流后暂停“下一句提前合成”预取的冷却时长（到期自动恢复；常连本轮对话结束也会立即重置）。
pub(crate) const TTS_PREFETCH_COOLDOWN: Duration = Duration::from_secs(180);

/// n150 同一会话内的“下一句提前合成”预取闸门：触发限流后冷却期改逐句合成，
/// 冷却到期或本轮对话结束（`end_conversation`）时自动恢复预取。
#[derive(Debug)]
pub(crate) struct TtsPrefetchGate {
    disabled_until: Mutex<Option<Instant>>,
    cooldown: Duration,
}

impl Default for TtsPrefetchGate {
    fn default() -> Self {
        Self::new(TTS_PREFETCH_COOLDOWN)
    }
}

impl TtsPrefetchGate {
    pub(crate) fn new(cooldown: Duration) -> Self {
        Self {
            disabled_until: Mutex::new(None),
            cooldown,
        }
    }

    pub(crate) fn is_disabled(&self) -> bool {
        let mut guard = self
            .disabled_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match *guard {
            Some(until) if Instant::now() < until => true,
            Some(_) => {
                *guard = None;
                false
            }
            None => false,
        }
    }

    /// 触发限流后暂停预取。返回 `true` 表示本次是从“启用”转为“暂停”，用于避免同一次冷却内重复发警告。
    pub(crate) fn disable_for_cooldown(&self) -> bool {
        let now = Instant::now();
        let mut guard = self
            .disabled_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let was_disabled = guard.is_some_and(|until| now < until);
        *guard = Some(now + self.cooldown);
        !was_disabled
    }

    /// 立即恢复预取（常连会话 `end_conversation` 时调用）。
    pub(crate) fn reset(&self) {
        let mut guard = self
            .disabled_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *guard = None;
    }
}

impl Turn {
    /// 完整过程记录是否打开（开关每 2 秒最多读一次设置文件）。
    pub(super) fn trace_on(&self) -> bool {
        if let Some(ref tt) = self.turn_trace {
            return tt
                .trace
                .as_ref()
                .is_some_and(laser_runtime::ProcessTrace::enabled);
        }
        self.conversation
            .process_trace
            .as_ref()
            .is_some_and(laser_runtime::ProcessTrace::enabled)
    }

    pub(super) fn build_llm_request_trace_payload(
        &self,
        round: u32,
        fallback: bool,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
    ) -> Value {
        let today = chrono::Local::now().date_naive();
        let trace = self.turn_trace.as_ref().and_then(|tt| tt.trace.as_ref());
        let trace_dir = trace.map(laser_runtime::ProcessTrace::dir);
        let clear_epoch = trace.map(laser_runtime::ProcessTrace::clear_epoch);
        let dedup = self
            .turn_trace
            .as_ref()
            .and_then(|tt| tt.llm_dedup.as_ref());
        build_llm_request_trace_payload_with(
            round,
            fallback,
            messages,
            tools,
            today,
            trace_dir,
            clear_epoch,
            dedup,
        )
    }

    pub(super) fn emit_trace(&self, kind: &'static str, data: Value) {
        if let Some(ref tt) = self.turn_trace {
            let _ = tt.emit(&self.context, kind, data);
            return;
        }
        if self.trace_on() {
            self.send(TurnEvent::Trace { kind, data });
        }
    }
}

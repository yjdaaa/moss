use super::*;

/// 一次测试的结果（不含密钥）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestResult {
    pub section: Section,
    pub ok: bool,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// 实际请求的完整地址（即将写入配置的值，供页面显示）
    pub final_url: String,
    pub detail: String,
    /// 语音合成测试成功时附带的音频 data URL（供页面点击“试听”播放，不含密钥）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_data_url: Option<String>,
    /// 大模型测试附带“关闭思考”参数时的结果：`applied` 已带上；`unsupported` 服务不认、已去掉重测
    /// （调用方据此记入 `moss_voice_providers::openai::mark_thinking_off_unsupported`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_off: Option<String>,
}

/// 一次模型列表读取的结果（不含密钥）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelsListResult {
    pub section: Section,
    pub ok: bool,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub models: Vec<String>,
    /// 服务商 `/models` 条目自带分类元数据时解析出的模型可用分区（供前端融合筛选）
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_sections: std::collections::BTreeMap<String, Vec<Section>>,
    pub detail: String,
    /// 只填了裸域名、`/models` 404 而 `/v1/models` 读通时，建议改填的基础地址（`<域名>/v1`）：
    /// 对话与语音接口不会自动补 `/v1`，不改的话列表读得出来、对话却会 404（前端给一键改用按钮）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_url: Option<String>,
}

pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// 将测试合成得到的音频字节封装为浏览器可直接播放的 `data:audio/...;base64,...`。
pub fn audio_data_url(bytes: &[u8], content_type: &str) -> String {
    let mime = if bytes.starts_with(b"RIFF") || content_type.contains("wav") {
        "audio/wav"
    } else if content_type.contains("ogg") {
        "audio/ogg"
    } else {
        "audio/mpeg"
    };
    format!("data:{mime};base64,{}", encode_base64(bytes))
}

fn build_blocking_client(no_proxy: bool) -> Result<reqwest::blocking::Client, String> {
    blocking_client_with_timeout(no_proxy, CONNECT_TIMEOUT, TEST_TIMEOUT)
}

pub(super) fn blocking_client_with_timeout(
    no_proxy: bool,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<reqwest::blocking::Client, String> {
    moss_ai_protocol::http_client::blocking_client_builder(
        moss_ai_protocol::http_client::HttpClientOptions {
            connect_timeout,
            no_proxy,
            disable_retries: true,
        },
    )
    .timeout(timeout)
    .tcp_nodelay(true)
    .pool_max_idle_per_host(8)
    .build()
    .map_err(|_| "无法创建网络客户端".to_owned())
}

/// 供连续单槽大模型探针复用的共享阻塞客户端池（按 `(no_proxy, connect_timeout)` 分池，不保存任何密钥；每次请求仍独立携带鉴权头与总超时）。
pub(super) fn pooled_blocking_client_with_connect_timeout(
    no_proxy: bool,
    connect_timeout: Duration,
) -> Result<reqwest::blocking::Client, String> {
    const MAX_POOLED_CLIENTS: usize = 16;
    static POOL: OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<(bool, Duration), reqwest::blocking::Client>>,
    > = OnceLock::new();
    let cache = POOL.get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));
    let key = (no_proxy, connect_timeout);
    if let Ok(guard) = cache.lock()
        && let Some(existing) = guard.get(&key)
    {
        return Ok(existing.clone());
    }
    let built = moss_ai_protocol::http_client::blocking_client_builder(
        moss_ai_protocol::http_client::HttpClientOptions {
            connect_timeout,
            no_proxy,
            disable_retries: true,
        },
    )
    .tcp_nodelay(true)
    .pool_max_idle_per_host(8)
    .pool_idle_timeout(Duration::from_secs(90))
    .build()
    .map_err(|_| "无法创建网络客户端".to_owned())?;
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= MAX_POOLED_CLIENTS && !guard.contains_key(&key) {
            guard.clear();
        }
        return Ok(guard.entry(key).or_insert(built).clone());
    }
    Ok(built)
}

pub(super) fn client() -> Result<&'static reqwest::blocking::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| build_blocking_client(false))
        .as_ref()
        .map_err(Clone::clone)
}

pub(super) fn client_for_url(url: &str) -> Result<&'static reqwest::blocking::Client, String> {
    let is_loopback = reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|u| u.host_str().map(moss_ai_protocol::ssrf::is_loopback_host))
        .unwrap_or(false);
    if !is_loopback {
        return client();
    }
    static LOOPBACK_CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    LOOPBACK_CLIENT
        .get_or_init(|| build_blocking_client(true))
        .as_ref()
        .map_err(Clone::clone)
}

pub(super) fn describe_send_error(error: &reqwest::Error) -> String {
    describe_send_error_kind(error.is_connect(), error.is_timeout())
}

/// 建连失败优先于总超时。两边同时为真时说连不上，不报「请求超时」。
pub fn describe_send_error_kind(is_connect: bool, is_timeout: bool) -> String {
    if is_connect {
        "无法连接到该地址".into()
    } else if is_timeout {
        "请求超时".into()
    } else {
        "请求失败（网络或 TLS 错误）".into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ReadStreamError {
    Timeout,
    Oversize,
    Io(String),
}

impl ReadStreamError {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::Timeout => "响应读取超时".to_owned(),
            Self::Oversize => "响应内容过大".to_owned(),
            Self::Io(msg) => msg,
        }
    }
}

pub(super) fn io_error_is_timeout(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) {
        return true;
    }
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if let Some(req_err) = e.downcast_ref::<reqwest::Error>()
            && req_err.is_timeout()
        {
            return true;
        }
        let lower = e.to_string().to_ascii_lowercase();
        if lower.contains("timed out") || lower.contains("timeout") {
            return true;
        }
        cur = e.source();
    }
    false
}

pub(super) fn read_limited_bytes_structured(
    response: reqwest::blocking::Response,
    limit: u64,
    deadline: Option<std::time::Instant>,
) -> Result<Vec<u8>, ReadStreamError> {
    let mut bytes = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| {
            if io_error_is_timeout(&err)
                || deadline.is_some_and(|dl| std::time::Instant::now() >= dl)
            {
                ReadStreamError::Timeout
            } else {
                ReadStreamError::Io("响应读取失败".to_owned())
            }
        })?;
    if bytes.len() as u64 > limit {
        return Err(ReadStreamError::Oversize);
    }
    Ok(bytes)
}

pub(super) fn read_limited_bytes(
    response: reqwest::blocking::Response,
    limit: u64,
) -> Result<Vec<u8>, String> {
    read_limited_bytes_structured(response, limit, None).map_err(ReadStreamError::into_message)
}

pub(super) fn read_limited(response: reqwest::blocking::Response) -> Result<Vec<u8>, String> {
    read_limited_bytes(response, MAX_RESPONSE_BYTES)
}

/// 检测千问开放平台 / 百炼 / Qwen Cloud 的按量地址与 `sk-sp-` 套餐密钥混填（绝不回显密钥内容）。
pub fn token_plan_auth_hint(url: &str, api_key: &str) -> Option<String> {
    let key = api_key.trim();
    if key.is_empty() {
        return None;
    }
    let cleaned = clean_url_input(url);
    let parsed = reqwest::Url::parse(&cleaned).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if !is_alibaba_compat_host(&host) {
        return None;
    }
    let is_plan_host = host.starts_with("token-plan.");
    let is_plan_key = key.starts_with("sk-sp-");
    if is_plan_key && !is_plan_host {
        let suggested = if host == "qianwenaiapi.com" || host.ends_with(".qianwenaiapi.com") {
            "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
        } else if host == "qwencloudapi.com" || host.ends_with(".qwencloudapi.com") {
            "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1"
        } else if host == "dashscope-intl.aliyuncs.com" {
            "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1"
        } else {
            "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"
        };
        return Some(format!(
            "检测到 sk-sp- 开头的 Token Plan 套餐密钥，不能用于按量地址，请改填套餐专属地址 {suggested}"
        ));
    }
    if !is_plan_key && is_plan_host {
        let suggested = if host.ends_with(".qianwenaiapi.com") {
            "https://maas.qianwenaiapi.com/compatible-mode/v1"
        } else if host.ends_with(".qwencloudapi.com") {
            "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1"
        } else {
            "https://dashscope.aliyuncs.com/compatible-mode/v1"
        };
        return Some(format!(
            "当前为 Token Plan 套餐专属地址（需 sk-sp- 开头密钥）；按量付费密钥请改填 {suggested}"
        ));
    }
    None
}

pub(super) fn http_error_detail_for_url(
    code: u16,
    bytes: &[u8],
    secret: Option<&str>,
    url: Option<&str>,
) -> String {
    let hint = error_hint(bytes, secret);
    let plan_note = if matches!(code, 401 | 403) {
        url.zip(secret)
            .and_then(|(u, k)| token_plan_auth_hint(u, k))
    } else {
        None
    };
    let detail = if code == 401 || code == 403 {
        match plan_note {
            Some(note) => format!("鉴权失败（HTTP {code}）：{note}"),
            None => format!("鉴权失败（HTTP {code}），请检查密钥"),
        }
    } else if code == 402 {
        format!(
            "账户余额不足（HTTP {code}；若已开通 ClinePass 等包月订阅，请选用 cline-pass/ 前缀模型）"
        )
    } else if code == 404 {
        format!("地址不存在（HTTP {code}），请检查地址")
    } else {
        format!("HTTP {code}")
    };
    if hint.is_empty() {
        detail
    } else {
        format!("{detail}：{hint}")
    }
}

pub(super) fn http_error_detail(code: u16, bytes: &[u8], secret: Option<&str>) -> String {
    http_error_detail_for_url(code, bytes, secret, None)
}

/// 从错误响应里取一段可读的说明（只取 `error.message` 一类字段，截断，并脱敏）。
pub(super) fn sanitize_and_bound_error_text(raw: &str, secret: Option<&str>) -> String {
    let replaced = match secret.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sec) => raw.replace(sec, "***"),
        None => raw.to_owned(),
    };
    let redacted = crate::redact::redact_line(&replaced);
    let mut short: String = redacted.chars().take(160).collect();
    if redacted.chars().count() > 160 {
        short.push('…');
    }
    short
}

pub(super) fn error_hint(bytes: &[u8], secret: Option<&str>) -> String {
    let text = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.pointer("/data/error/message"))
                .or_else(|| value.get("message"))
                .or_else(|| value.pointer("/data/message"))
                .or_else(|| value.get("error"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    if text.is_empty() {
        String::new()
    } else {
        sanitize_and_bound_error_text(&text, secret)
    }
}

/// 仅当上游返回 HTTP/1.1 且未声明 `Connection: close` 时，流式提前命中 `tool_calls` 后尝试排空极短尾帧以复用 TCP 连接。
pub(super) fn response_allows_http11_keepalive(response: &reqwest::blocking::Response) -> bool {
    response.version() == reqwest::Version::HTTP_11
        && !response
            .headers()
            .get_all(reqwest::header::CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case("close")))
}

/// 在已确认 `tool_calls` 后排空 HTTP/1.1 Keep-Alive 剩余尾字节至 EOF（忽略排空异常，不影响已成功判定）。
pub(super) fn drain_sse_tail_for_keepalive<R: BufRead>(
    reader: &mut R,
    mut total_bytes: u64,
    deadline: Option<Instant>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) {
    let mut line = String::new();
    while total_bytes <= MAX_RESPONSE_BYTES {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire))
            || deadline.is_some_and(|dl| Instant::now() >= dl)
        {
            break;
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(count) => total_bytes += count as u64,
        }
    }
}

/// 内置的一段短音频（1 秒、16 kHz、16 位单声道的低音量 440 Hz 正弦波 WAV）。
pub fn test_wav() -> Vec<u8> {
    let rate: u32 = 16_000;
    let samples = rate as usize;
    let data_len = (samples * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // 单声道
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for index in 0..samples {
        let t = index as f64 / rate as f64;
        let value = ((t * 440.0 * std::f64::consts::TAU).sin() * 1200.0) as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav
}

//! 自建声音克隆流式语音合成客户端（GPT-SoVITS `api_v2.py` 与 IndexTTS 兼容流式接口）。
//!
//! - 直连本机或局域网 N 卡主机上的 `POST <base>/tts`（`streaming_mode: true`、`media_type: "wav"`）；
//! - 首个分块由 [`StreamingWavDecoder`] 增量解析 WAV 头（自动适配 22.05 / 24 / 32 / 48 kHz 与 16-bit / 32-bit float），
//!   后续音频字节逐块转为单声道 `Pcm` 推送给播放泵，打断对话（`chunks.closed()`）时立即断开连接释放显存；
//! - 客户端强制 `.no_proxy()` 与 `redirect(Policy::none())`，防止本机系统代理或 TUN 劫持局域网 N 卡请求；
//! - 本机回环与局域网私网（含 Tailscale / ZeroTier `100.64.0.0/10`）允许 `http://`，公网地址强制要求 `https://`。

use std::net::IpAddr;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::openai::{MAX_AUDIO_BYTES, MAX_ERROR_BYTES, describe_send_error, read_body};
use crate::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts};

pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:9880";
pub const DEFAULT_TTS_URL: &str = "http://127.0.0.1:9880/tts";
pub const DEFAULT_MODEL: &str = "gpt-sovits";
pub const INDEXTTS_MODEL: &str = "indextts";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 从发出请求到收到第一块有效音频采样的合计超时上限（含等待响应头与等待首包音频流）。
/// N 卡自建克隆正常首响约 0.3～4 秒；若显卡进程卡死或网络黑洞，原“等响应头 30s + 等首块 30s”最坏会阻塞本轮 60 秒，
/// 收紧至合计不超过 15 秒以便及时报错或走本地兜底，不影响首块到达后的分块空闲（20s）与整句总上限（90s）。
pub const FIRST_AUDIO_TIMEOUT: Duration = Duration::from_secs(15);
const CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(20);
const STREAM_TOTAL_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_WAV_HEADER_BYTES: usize = 8 * 1024;
/// 自回归克隆模型在过短半句上易跳调，首句逗号切分放宽到 12 字以兼顾首响与稳定度。
pub const CLONE_FIRST_PAUSE_MIN_CHARS: usize = 12;

fn probe_client() -> Result<reqwest::Client, ProviderError> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            moss_ai_protocol::http_client::async_client_builder(
                moss_ai_protocol::http_client::HttpClientOptions {
                    connect_timeout: CONNECT_TIMEOUT,
                    no_proxy: true,
                    disable_retries: true,
                },
            )
            .tcp_nodelay(true)
            .pool_max_idle_per_host(4)
            .build()
            .map_err(|_| "无法创建自建克隆网络客户端".to_owned())
        })
        .clone()
        .map_err(ProviderError::new)
}

fn client() -> Result<reqwest::Client, ProviderError> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(concat!("moss/", env!("CARGO_PKG_VERSION")))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_TIMEOUT)
                .tcp_nodelay(true)
                .pool_max_idle_per_host(4)
                .build()
                .map_err(|_| "无法创建自建克隆网络客户端".to_owned())
        })
        .clone()
        .map_err(ProviderError::new)
}

/// 规范化自建克隆服务地址为完整 `/tts` 端点；空串使用本机默认 `http://127.0.0.1:9880/tts`。
pub fn gpt_sovits_tts_url(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return DEFAULT_TTS_URL.to_owned();
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return trimmed.to_owned();
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return trimmed.to_owned();
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return trimmed.to_owned();
    }
    let origin = match parsed.port() {
        Some(port) => format!(
            "{}://{}:{port}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default()
        ),
        None => format!(
            "{}://{}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default()
        ),
    };
    let mut path = parsed.path().trim_end_matches('/');
    for suffix in ["/v1/audio/speech", "/audio/speech", "/v1", "/tts"] {
        if let Some(stripped) = path.strip_suffix(suffix) {
            path = stripped.trim_end_matches('/');
            break;
        }
    }
    format!("{origin}{path}/tts")
}

/// 校验自建克隆服务地址并返回规范化后的 `/tts` URL。
/// 连不上服务时的下一步。地址在本机时，多半是这台电脑没启动服务，引导到一键准备的本机声音克隆。
fn unreachable_hint(tts_url: &str, model: &str) -> &'static str {
    let local = reqwest::Url::parse(tts_url).ok().is_some_and(|url| {
        let host = url.host_str().unwrap_or_default();
        let host = host.trim_start_matches('[').trim_end_matches(']');
        host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    });
    let indextts = model.trim().eq_ignore_ascii_case(INDEXTTS_MODEL);
    match (local, indextts) {
        (true, true) => {
            "这台电脑上没有运行 IndexTTS 服务。可在语音中心「本机声音克隆」一键准备并试听，由 MOSS 自动下载并启动；手动部署时先启动 indextts_server.py"
        }
        (true, false) => {
            "这台电脑上没有运行 GPT-SoVITS 服务。可在语音中心「本机声音克隆」一键准备 GPT-SoVITS，由 MOSS 自动下载并启动；已自己安装的，先在它的目录运行 python api_v2.py -a 127.0.0.1 -p 9880 再测试"
        }
        (false, true) => "请确认 N 卡电脑已启动 indextts_server.py（端口 9881）且防火墙放行",
        (false, false) => {
            "请确认 N 卡电脑已启动 GPT-SoVITS（python api_v2.py -a 0.0.0.0 -p 9880）且防火墙放行"
        }
    }
}

pub fn validate_gpt_sovits_url(raw: &str) -> Result<String, ProviderError> {
    let url = gpt_sovits_tts_url(raw);
    if !(url.starts_with("http://") || url.starts_with("https://"))
        || url
            .chars()
            .any(|c| c.is_whitespace() || c == '<' || c == '>' || c.is_control())
    {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "自建克隆地址无效（须以 http:// 或 https:// 开头，不含空白或占位符）",
        ));
    }
    let parsed = reqwest::Url::parse(&url).map_err(|_| {
        ProviderError::with_category(DiagCategory::Config, "自建克隆服务地址格式无效")
    })?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "自建克隆服务地址不能包含账号或密码",
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "自建克隆服务地址不能包含查询参数（?）或片段（#）",
        ));
    }
    let host = parsed.host_str().ok_or_else(|| {
        ProviderError::with_category(DiagCategory::Config, "自建克隆服务地址缺少主机名")
    })?;
    if parsed.scheme() == "http" && !moss_ai_protocol::ssrf::is_private_or_loopback_host(host) {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "自建克隆公网地址必须使用 https://（仅本机或局域网 N 卡地址允许 http://）",
        ));
    }
    Ok(url)
}

/// 按文本内容推断 GPT-SoVITS `api_v2.py` 语种标识：
/// 含汉字统一返回 `"zh"`（`api_v2` 的 `"zh"` 原生支持纯中文与中英混读），纯拉丁字母返回 `"en"`。
pub fn infer_text_lang(text: &str) -> &'static str {
    let mut has_han = false;
    let mut has_latin = false;
    for ch in text.chars() {
        if matches!(ch, '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}' | '\u{31F0}'..='\u{31FF}')
        {
            return "ja";
        }
        if matches!(ch, '\u{AC00}'..='\u{D7A3}' | '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}')
        {
            return "ko";
        }
        if matches!(
            ch,
            '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}'
        ) {
            has_han = true;
        } else if ch.is_ascii_alphabetic() {
            has_latin = true;
        }
    }
    if has_han {
        "zh"
    } else if has_latin {
        "en"
    } else {
        "zh"
    }
}

#[derive(Debug, Clone, Copy)]
struct WavStreamFormat {
    channels: usize,
    sample_rate: u32,
    is_float32: bool,
}

enum DecoderState {
    Header {
        buf: Vec<u8>,
    },
    Data {
        fmt: WavStreamFormat,
        remaining: Option<usize>,
        carry: Vec<u8>,
    },
}

/// 增量 WAV 流解码器：兼容 `data` 长度为 `0` 或 `0xFFFFFFFF` 的流式 WAV 头，任意分片边界安全。
struct StreamingWavDecoder {
    state: DecoderState,
}

impl Default for StreamingWavDecoder {
    fn default() -> Self {
        Self {
            state: DecoderState::Header {
                buf: Vec::with_capacity(64),
            },
        }
    }
}

impl StreamingWavDecoder {
    fn push(&mut self, incoming: &[u8]) -> Result<Option<Pcm>, ProviderError> {
        if incoming.is_empty() {
            return Ok(None);
        }
        match &mut self.state {
            DecoderState::Header { buf } => {
                if buf.len().saturating_add(incoming.len()) > MAX_WAV_HEADER_BYTES
                    && buf.len() < MAX_WAV_HEADER_BYTES
                {
                    let take = MAX_WAV_HEADER_BYTES - buf.len();
                    buf.extend_from_slice(&incoming[..take]);
                    if let Some((fmt, remaining, data_offset)) = Self::try_parse_header(buf)? {
                        let tail = &buf[data_offset..];
                        let mut combined = Vec::with_capacity(tail.len() + incoming.len() - take);
                        combined.extend_from_slice(tail);
                        combined.extend_from_slice(&incoming[take..]);
                        self.state = DecoderState::Data {
                            fmt,
                            remaining,
                            carry: Vec::new(),
                        };
                        return self.push_data(&combined);
                    }
                    return Err(Self::not_wav_error(buf));
                }
                buf.extend_from_slice(incoming);
                if let Some((fmt, remaining, data_offset)) = Self::try_parse_header(buf)? {
                    let tail = buf[data_offset..].to_vec();
                    self.state = DecoderState::Data {
                        fmt,
                        remaining,
                        carry: Vec::new(),
                    };
                    return self.push_data(&tail);
                }
                if buf.len() > MAX_WAV_HEADER_BYTES {
                    return Err(Self::not_wav_error(buf));
                }
                Ok(None)
            }
            DecoderState::Data { .. } => self.push_data(incoming),
        }
    }

    fn finish(&self) -> Result<(), ProviderError> {
        if let DecoderState::Header { buf } = &self.state {
            return Err(Self::not_wav_error(buf));
        }
        Ok(())
    }

    fn push_data(&mut self, mut bytes: &[u8]) -> Result<Option<Pcm>, ProviderError> {
        let DecoderState::Data {
            fmt,
            remaining,
            carry,
        } = &mut self.state
        else {
            unreachable!();
        };
        if let Some(rem) = remaining {
            if *rem == 0 {
                return Ok(None);
            }
            if bytes.len() > *rem {
                bytes = &bytes[..*rem];
            }
            *rem -= bytes.len();
        }
        if bytes.is_empty() {
            return Ok(None);
        }
        let sample_width = if fmt.is_float32 { 4 } else { 2 };
        let frame_bytes = fmt.channels * sample_width;
        let mut merged = Vec::with_capacity(carry.len() + bytes.len());
        merged.append(carry);
        merged.extend_from_slice(bytes);
        let frames = merged.len() / frame_bytes;
        let consumed = frames * frame_bytes;
        carry.extend_from_slice(&merged[consumed..]);
        if frames == 0 {
            return Ok(None);
        }
        let mono = Self::decode_frames(&merged[..consumed], *fmt, frames);
        Ok(Some(Pcm {
            samples: mono,
            sample_rate: fmt.sample_rate,
        }))
    }

    fn decode_frames(data: &[u8], fmt: WavStreamFormat, frames: usize) -> Vec<i16> {
        let ch = fmt.channels;
        if fmt.is_float32 {
            (0..frames)
                .map(|frame| {
                    let sum: f32 = (0..ch)
                        .map(|c| {
                            let at = (frame * ch + c) * 4;
                            f32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
                        })
                        .sum();
                    ((sum / ch as f32).clamp(-1.0, 1.0) * 32767.0) as i16
                })
                .collect()
        } else {
            (0..frames)
                .map(|frame| {
                    let sum: i32 = (0..ch)
                        .map(|c| {
                            let at = (frame * ch + c) * 2;
                            i16::from_le_bytes([data[at], data[at + 1]]) as i32
                        })
                        .sum();
                    (sum / ch as i32) as i16
                })
                .collect()
        }
    }

    fn try_parse_header(
        buf: &[u8],
    ) -> Result<Option<(WavStreamFormat, Option<usize>, usize)>, ProviderError> {
        if buf.len() < 12 {
            return Ok(None);
        }
        if &buf[..4] != b"RIFF" || &buf[8..12] != b"WAVE" {
            return Err(Self::not_wav_error(buf));
        }
        let mut at = 12usize;
        let mut format: Option<WavStreamFormat> = None;
        while at + 8 <= buf.len() {
            let id = &buf[at..at + 4];
            let size_u32 = u32::from_le_bytes([buf[at + 4], buf[at + 5], buf[at + 6], buf[at + 7]]);
            let size = size_u32 as usize;
            let body = at + 8;
            if id == b"data" {
                let fmt = format.ok_or_else(|| {
                    ProviderError::with_category(DiagCategory::Audio, "合成返回的 WAV 缺少 fmt 头")
                })?;
                let remaining = (size_u32 != 0 && size_u32 != u32::MAX).then_some(size);
                return Ok(Some((fmt, remaining, body)));
            }
            if size > MAX_WAV_HEADER_BYTES {
                return Err(Self::not_wav_error(buf));
            }
            let next = body.saturating_add(size).saturating_add(size & 1);
            if next > buf.len() {
                return Ok(None);
            }
            if id == b"fmt " {
                if size < 16 {
                    return Err(Self::not_wav_error(buf));
                }
                let tag = u16::from_le_bytes([buf[body], buf[body + 1]]);
                let channels = u16::from_le_bytes([buf[body + 2], buf[body + 3]]) as usize;
                let rate = u32::from_le_bytes([
                    buf[body + 4],
                    buf[body + 5],
                    buf[body + 6],
                    buf[body + 7],
                ]);
                let bits = u16::from_le_bytes([buf[body + 14], buf[body + 15]]);
                if channels == 0 || channels > 8 || !(8_000..=192_000).contains(&rate) {
                    return Err(Self::not_wav_error(buf));
                }
                let is_float32 = match (tag, bits) {
                    (1, 16) => false,
                    (3, 32) => true,
                    _ => {
                        return Err(ProviderError::with_category(
                            DiagCategory::Audio,
                            format!("不支持的 WAV 编码（格式 {tag}，{bits} 位）"),
                        ));
                    }
                };
                format = Some(WavStreamFormat {
                    channels,
                    sample_rate: rate,
                    is_float32,
                });
            }
            at = next;
        }
        Ok(None)
    }

    fn not_wav_error(buf: &[u8]) -> ProviderError {
        if let Ok(text) = std::str::from_utf8(buf) {
            let trimmed = text.trim();
            if trimmed.starts_with('{')
                && let Ok(val) = serde_json::from_str::<Value>(trimmed)
                && let Some(msg) = extract_json_error_message(&val)
            {
                return classify_upstream_error(200, &msg, DEFAULT_MODEL);
            }
        }
        ProviderError::with_category(
            DiagCategory::Audio,
            "自建克隆服务返回的不是有效 WAV 音频（请确认连接的是 GPT-SoVITS api_v2.py 或 indextts_server.py）",
        )
    }
}

fn extract_json_error_message(val: &Value) -> Option<String> {
    for ptr in ["/message", "/detail", "/error/message", "/Exception"] {
        if let Some(s) = val.pointer(ptr).and_then(Value::as_str).map(str::trim)
            && !s.is_empty()
        {
            return Some(s.to_owned());
        }
    }
    None
}

fn classify_upstream_error(status: u16, raw_msg: &str, model: &str) -> ProviderError {
    let lower = raw_msg.to_ascii_lowercase();
    let is_indextts = model.trim().eq_ignore_ascii_case(INDEXTTS_MODEL);
    if status == 401 || status == 403 {
        return ProviderError::with_category(DiagCategory::Auth, "自建克隆服务鉴权失败")
            .hint("请检查语音合成密钥是否与 N 卡服务端设置的 --api-key 一致")
            .detail(raw_msg);
    }
    if status == 404 {
        return ProviderError::with_category(DiagCategory::Config, "自建克隆服务未找到 /tts 接口")
            .hint("GPT-SoVITS 请使用新版 api_v2.py（python api_v2.py -a 0.0.0.0 -p 9880），旧版 api.py 不支持该协议")
            .detail(raw_msg);
    }
    if lower.contains("prompt_text") {
        return ProviderError::with_category(
            DiagCategory::Config,
            "GPT-SoVITS 需要填写参考音频原话",
        )
        .hint("请在“参考音频原话”栏填入参考 .wav 里说的那句话（社区角色包一般自带）")
        .detail(raw_msg);
    }
    if lower.contains("ref_audio")
        || lower.contains("no such file")
        || lower.contains("not exist")
        || lower.contains("filenotfound")
        || raw_msg.contains("参考音频")
    {
        return ProviderError::with_category(
            DiagCategory::Config,
            "服务端未找到指定的参考音频文件",
        )
        .hint(if is_indextts {
            "启动 indextts_server.py 时挂上 --ref-audio examples/voice_01.wav 即可用 default，或在“参考音频路径”填 --voices-dir 下的 .wav 文件名"
        } else {
            "请核对“参考音频路径”在服务端真实存在（可直接填社区角色包自带的参考 .wav 路径）"
        })
        .detail(raw_msg);
    }
    let category = if (400..500).contains(&status) {
        DiagCategory::Config
    } else {
        DiagCategory::Model
    };
    let head = if status == 200 {
        "自建克隆服务返回错误".to_owned()
    } else {
        format!("自建克隆服务返回 HTTP {status}")
    };
    ProviderError::with_category(category, head).detail(raw_msg)
}

#[derive(Debug, Clone)]
pub struct GptSovitsTts {
    client: reqwest::Client,
    tts_url: String,
    api_key: String,
    model: String,
    ref_audio_path: String,
    prompt_text: String,
    speed: f32,
    first_audio_timeout: Duration,
    managed: bool,
    synthesized_once: Option<Arc<AtomicBool>>,
}

impl GptSovitsTts {
    pub fn new(
        url: &str,
        api_key: &str,
        model: &str,
        ref_audio_path: &str,
        prompt_text: &str,
        speed: f32,
    ) -> Result<Self, ProviderError> {
        let tts_url = validate_gpt_sovits_url(url)?;
        let model_clean = model.trim();
        let model = if model_clean.is_empty() {
            DEFAULT_MODEL.to_owned()
        } else {
            model_clean.to_owned()
        };
        let is_indextts = model.eq_ignore_ascii_case(INDEXTTS_MODEL);
        let ref_audio_path = ref_audio_path.trim().to_owned();
        if ref_audio_path.is_empty() {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                if is_indextts {
                    "IndexTTS 需参考音频：启动服务挂上 --ref-audio（可用官方 examples 示例 .wav）时填 default 即可，否则填服务端 .wav 路径"
                } else {
                    "GPT-SoVITS 需填服务端参考 .wav 路径（可直接填角色包自带的参考 .wav 及下方原话）"
                },
            ));
        }
        if !is_indextts && ref_audio_path.eq_ignore_ascii_case("default") {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "GPT-SoVITS 不支持填 default，请填写服务端上的真实参考 .wav 路径（可直接用角色包自带音频与原话）",
            ));
        }
        if ref_audio_path.len() > 512 || ref_audio_path.chars().any(char::is_control) {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "参考音频路径过长或包含非法控制字符",
            ));
        }
        let prompt_text = prompt_text.trim().to_owned();
        if prompt_text.chars().count() > 500 || prompt_text.chars().any(char::is_control) {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "参考音频原话不能超过 500 字或包含控制字符",
            ));
        }
        if !(0.5..=2.0).contains(&speed) {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "自建克隆语速须在 0.5 ~ 2.0 之间",
            ));
        }
        Ok(Self {
            client: client()?,
            tts_url,
            api_key: api_key.trim().to_owned(),
            model,
            ref_audio_path,
            prompt_text,
            speed,
            first_audio_timeout: FIRST_AUDIO_TIMEOUT,
            managed: false,
            synthesized_once: None,
        })
    }

    /// 关闭 reqwest 0.13 底层自动重试（供 AI 整链与离线合成横评使用，保证实际外发次数不超过预扣配额）。
    pub fn without_http_retries(mut self) -> Result<Self, ProviderError> {
        self.client = probe_client()?;
        Ok(self)
    }

    /// 槽位真测：另建不自动重试的客户端，首包等待用调用方预算。日常 15 秒常量不动。
    pub fn for_slot_probe(
        url: &str,
        api_key: &str,
        model: &str,
        ref_audio_path: &str,
        prompt_text: &str,
        speed: f32,
        timeout: Duration,
    ) -> Result<Self, ProviderError> {
        let mut tts = Self::new(url, api_key, model, ref_audio_path, prompt_text, speed)?;
        tts.client = probe_client()?;
        tts.first_audio_timeout = timeout;
        Ok(tts)
    }

    /// 调整等待首块音频的上限。自建服务沿用默认的 15 秒；MOSS 自己启动的本机实例在 CPU 上首句要更久，由调用方放宽。
    pub fn with_first_audio_timeout(mut self, timeout: Duration) -> Self {
        self.first_audio_timeout = timeout;
        self
    }

    /// 标记为 MOSS 自己启动的本机受管实例：连不上时提示重新试听启动，而不是让用户手动部署。
    pub fn managed(mut self) -> Self {
        self.managed = true;
        self
    }

    /// 绑定受管实例的“已成功合成过一次”标记：首次完整合成成功后自动置位，超时文案按首句与后续区分。
    pub fn with_synthesized_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.synthesized_once = Some(flag);
        self
    }

    fn managed_first_audio_timeout_error(&self, already_warmed: bool) -> ProviderError {
        if already_warmed {
            ProviderError::with_category(DiagCategory::Model, "本机声音克隆引擎合成响应超时")
                .hint("本机克隆进程当前无响应，可在语音中心重启语音服务或重新试听")
        } else {
            ProviderError::with_category(DiagCategory::Model, "本机声音克隆引擎首句合成等待超时")
                .hint("若本机正在运行其他占用显存或内存的大型程序，可先关闭后再重新试听")
        }
    }

    async fn speak(
        &self,
        text: &str,
        chunks: &UnboundedSender<Pcm>,
    ) -> Result<Option<u16>, ProviderError> {
        const LABEL: &str = "自建克隆语音合成";
        if chunks.is_closed() {
            return Ok(None);
        }
        let clean_text = text.trim();
        if clean_text.is_empty() {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "自建克隆合成文本为空",
            ));
        }
        let started = Instant::now();
        let deadline = started + STREAM_TOTAL_TIMEOUT;
        let first_audio_deadline = started + self.first_audio_timeout.min(STREAM_TOTAL_TIMEOUT);
        let text_lang = infer_text_lang(clean_text);
        let prompt_lang = infer_text_lang(&self.prompt_text);
        let body = json!({
            "text": clean_text,
            "text_lang": text_lang,
            "ref_audio_path": self.ref_audio_path,
            "prompt_text": self.prompt_text,
            "prompt_lang": prompt_lang,
            "media_type": "wav",
            "streaming_mode": true,
            "text_split_method": "cut5",
            "speed_factor": self.speed,
        });

        let mut req = self.client.post(&self.tts_url).json(&body);
        if !self.api_key.is_empty() {
            req = req.header("Authorization", format!("Bearer {}", self.api_key));
        }

        let already_warmed = self
            .synthesized_once
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire));
        let send_budget = first_audio_deadline.saturating_duration_since(Instant::now());
        let response = tokio::select! {
            biased;
            _ = chunks.closed() => return Ok(None),
            res = tokio::time::timeout(send_budget, req.send()) => res,
        }
        .map_err(|_| {
            if self.managed {
                self.managed_first_audio_timeout_error(already_warmed)
            } else {
                ProviderError::with_category(DiagCategory::Network, "连接自建克隆服务超时")
                    .hint("请检查 N 卡机器 IP 与端口是否可达，以及防火墙是否放行")
            }
        })?
        .map_err(|err| {
            describe_send_error(LABEL, &err).hint(if self.managed {
                if self.model.eq_ignore_ascii_case(INDEXTTS_MODEL) {
                    "本机 IndexTTS 进程已退出，可在语音中心「本机声音克隆」重新试听以重新启动"
                } else {
                    "本机 GPT-SoVITS 进程已退出，可在语音中心「本机声音克隆」重新试听以重新启动"
                }
            } else {
                unreachable_hint(&self.tts_url, &self.model)
            })
        })?;

        let status = response.status();
        let http_status = status.as_u16();
        if !status.is_success() {
            let err_budget =
                CHUNK_IDLE_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
            let err_bytes = tokio::select! {
                biased;
                _ = chunks.closed() => return Ok(None),
                res = tokio::time::timeout(err_budget, read_body(LABEL, response, MAX_ERROR_BYTES)) => {
                    res.ok().and_then(Result::ok).unwrap_or_default()
                }
            };
            let raw_text = String::from_utf8_lossy(&err_bytes);
            let msg = serde_json::from_str::<Value>(&raw_text)
                .ok()
                .and_then(|val| extract_json_error_message(&val))
                .unwrap_or_else(|| raw_text.trim().to_owned());
            return Err(classify_upstream_error(http_status, &msg, &self.model));
        }

        let mut response = response;
        let mut decoder = StreamingWavDecoder::default();
        let mut total_bytes = 0usize;
        let mut total_samples = 0usize;
        let mut got_first_audio = false;

        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(ProviderError::with_category(
                    DiagCategory::Network,
                    "自建克隆合成总耗时超时",
                ));
            }
            if !got_first_audio && now >= first_audio_deadline {
                return Err(if self.managed {
                    self.managed_first_audio_timeout_error(already_warmed)
                } else {
                    ProviderError::with_category(
                        DiagCategory::Network,
                        "自建克隆服务等待首块音频超时",
                    )
                });
            }
            let wait_budget = if got_first_audio {
                CHUNK_IDLE_TIMEOUT.min(deadline.saturating_duration_since(now))
            } else {
                first_audio_deadline
                    .saturating_duration_since(now)
                    .min(deadline.saturating_duration_since(now))
            };

            let next_chunk = tokio::select! {
                biased;
                _ = chunks.closed() => return Ok(Some(http_status)),
                res = tokio::time::timeout(wait_budget, response.chunk()) => res,
            }
            .map_err(|_| {
                if self.managed && !got_first_audio {
                    self.managed_first_audio_timeout_error(already_warmed)
                } else if self.managed {
                    ProviderError::with_category(
                        DiagCategory::Model,
                        "本机声音克隆引擎合成音频流中断超时",
                    )
                    .hint("本机克隆进程中途卡住，可在语音中心重启语音服务或重新试听")
                } else {
                    let msg = if got_first_audio {
                        "自建克隆服务等待音频流超时"
                    } else {
                        "自建克隆服务等待首块音频超时"
                    };
                    ProviderError::with_category(DiagCategory::Network, msg)
                }
            })?
            .map_err(|err| describe_send_error(LABEL, &err))?;

            let Some(bytes) = next_chunk else {
                break;
            };
            total_bytes = total_bytes.saturating_add(bytes.len());
            if total_bytes > MAX_AUDIO_BYTES {
                return Err(ProviderError::with_category(
                    DiagCategory::Audio,
                    "自建克隆返回的音频流超过大小上限",
                ));
            }
            if let Some(pcm) = decoder.push(&bytes)?
                && !pcm.samples.is_empty()
            {
                got_first_audio = true;
                total_samples = total_samples.saturating_add(pcm.samples.len());
                if chunks.send(pcm).is_err() {
                    return Ok(Some(http_status));
                }
            }
        }

        decoder.finish()?;
        if total_samples == 0 {
            return Err(ProviderError::with_category(
                DiagCategory::Audio,
                "自建克隆服务未返回任何音频采样",
            ));
        }
        if let Some(flag) = &self.synthesized_once {
            flag.store(true, Ordering::Release);
        }
        Ok(Some(http_status))
    }

    /// 槽位真测：合成并返回上游真实 HTTP 状态码。
    pub async fn synthesize_with_status(
        &self,
        text: &str,
    ) -> Result<(Option<u16>, Pcm), ProviderError> {
        let (tx, mut rx) = unbounded_channel::<Pcm>();
        let status = self.speak(text, &tx).await?;
        drop(tx);
        let mut merged = Vec::new();
        let mut sample_rate = 0u32;
        while let Some(part) = rx.recv().await {
            if sample_rate == 0 {
                sample_rate = part.sample_rate;
            }
            merged.extend_from_slice(&part.samples);
        }
        if merged.is_empty() || sample_rate == 0 {
            return Err(ProviderError::with_category(
                DiagCategory::Audio,
                "自建克隆服务未返回有效音频",
            ));
        }
        Ok((
            status,
            Pcm {
                samples: merged,
                sample_rate,
            },
        ))
    }
}

impl Tts for GptSovitsTts {
    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move { self.synthesize_with_status(text).await.map(|(_, pcm)| pcm) })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move { self.speak(text, &chunks).await.map(|_| ()) })
    }

    fn model_name(&self) -> Option<String> {
        Some(self.model.clone())
    }

    fn first_pause_min_chars(&self) -> usize {
        CLONE_FIRST_PAUSE_MIN_CHARS
    }

    fn supports_startup_prewarm(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn url_normalization_and_private_host_guard() {
        assert_eq!(gpt_sovits_tts_url(""), "http://127.0.0.1:9880/tts");
        assert_eq!(
            gpt_sovits_tts_url("http://192.168.0.2:9880"),
            "http://192.168.0.2:9880/tts"
        );
        assert_eq!(
            gpt_sovits_tts_url("http://192.168.0.2:9880/tts/"),
            "http://192.168.0.2:9880/tts"
        );
        assert_eq!(
            gpt_sovits_tts_url("http://100.64.0.2:9881/v1/audio/speech"),
            "http://100.64.0.2:9881/tts"
        );

        assert!(validate_gpt_sovits_url("http://127.0.0.1:9880").is_ok());
        assert!(validate_gpt_sovits_url("http://localhost:9880").is_ok());
        assert!(validate_gpt_sovits_url("http://192.168.0.2:9880").is_ok());
        assert!(validate_gpt_sovits_url("http://10.0.0.2:9880").is_ok());
        assert!(validate_gpt_sovits_url("http://172.16.0.2:9880").is_ok());
        assert!(validate_gpt_sovits_url("http://100.64.0.2:9881").is_ok());
        assert!(validate_gpt_sovits_url("https://tts.example.com:8443").is_ok());

        // 公网明文 HTTP 拒绝
        let err = validate_gpt_sovits_url("http://tts.example.com:9880").unwrap_err();
        assert!(err.message.contains("https://"));
        assert!(validate_gpt_sovits_url("http://8.8.8.8:9880").is_err());
        assert!(validate_gpt_sovits_url("http://user:pass@127.0.0.1:9880").is_err());
    }

    #[test]
    fn infer_language_for_mixed_and_latin_text() {
        assert_eq!(infer_text_lang("你好，我是 MOSS，准备检查 G-code。"), "zh");
        assert_eq!(infer_text_lang("Hello world, check settings."), "en");
        assert_eq!(infer_text_lang("こんにちは"), "ja");
        assert_eq!(infer_text_lang("안녕하세요"), "ko");
        assert_eq!(infer_text_lang("12345"), "zh");
    }

    #[test]
    fn streaming_wav_decoder_handles_byte_by_byte_unbounded_stream() {
        // 模拟 api_v2.py wave_header_chunk：data size 写为 0（Python wave 空头常见写法），采样率 32000 Hz
        let mut stream = crate::wav::encode_wav(&[], 32_000);
        let expected: Vec<i16> = vec![1200, -1200, 32000, -32000, 0, 42];
        for s in &expected {
            stream.extend_from_slice(&s.to_le_bytes());
        }

        let mut decoder = StreamingWavDecoder::default();
        let mut collected = Vec::new();
        let mut rate = 0;
        for byte in &stream {
            if let Some(pcm) = decoder.push(std::slice::from_ref(byte)).unwrap() {
                rate = pcm.sample_rate;
                collected.extend_from_slice(&pcm.samples);
            }
        }
        decoder.finish().unwrap();
        assert_eq!(rate, 32_000);
        assert_eq!(collected, expected);

        // 畸形极小或极大采样率须直接拒绝，防止下游重采样 OOM 或整型溢出
        for bad_rate in [0u32, 1, 4_000, 500_000, 0x9000_0000] {
            let bad = crate::wav::encode_wav(&[10, 20], bad_rate);
            let mut dec = StreamingWavDecoder::default();
            assert!(dec.push(&bad).is_err(), "rate {bad_rate} should fail");
        }
    }

    #[tokio::test]
    async fn streams_chunks_from_mock_api_v2_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = vec![0u8; 4096];
            let n = sock.read(&mut req_buf).await.unwrap();
            let req_str = String::from_utf8_lossy(&req_buf[..n]);
            assert!(req_str.starts_with("POST /tts HTTP/1.1"));
            assert!(req_str.contains("\"streaming_mode\":true"));
            assert!(req_str.contains("\"ref_audio_path\":\"voices/moss.wav\""));
            assert!(req_str.contains("\"prompt_text\":\"让人类永远保持理智\""));

            // 构造 data size = 0xFFFFFFFF 的流式 WAV 头 + 两批分块 PCM
            let mut header = crate::wav::encode_wav(&[], 24_000);
            header[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
            header[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
            let chunk1: Vec<u8> = [100i16, 200, 300]
                .into_iter()
                .flat_map(i16::to_le_bytes)
                .collect();
            let chunk2: Vec<u8> = [-100i16, -200, -300]
                .into_iter()
                .flat_map(i16::to_le_bytes)
                .collect();

            sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .await
            .unwrap();
            for part in [&header[..], &chunk1[..], &chunk2[..]] {
                let head = format!("{:X}\r\n", part.len());
                sock.write_all(head.as_bytes()).await.unwrap();
                sock.write_all(part).await.unwrap();
                sock.write_all(b"\r\n").await.unwrap();
                sock.flush().await.unwrap();
            }
            sock.write_all(b"0\r\n\r\n").await.unwrap();
        });

        let tts = GptSovitsTts::new(
            &format!("http://{addr}"),
            "",
            "gpt-sovits",
            "voices/moss.wav",
            "让人类永远保持理智",
            1.0,
        )
        .unwrap();

        let (tx, mut rx) = unbounded_channel();
        tts.synthesize_stream("木板放好了", tx).await.unwrap();
        server.await.unwrap();

        let mut all = Vec::new();
        let mut sr = 0;
        while let Some(chunk) = rx.recv().await {
            sr = chunk.sample_rate;
            all.extend_from_slice(&chunk.samples);
        }
        assert_eq!(sr, 24_000);
        assert_eq!(all, vec![100, 200, 300, -100, -200, -300]);
    }

    #[test]
    fn unreachable_hint_is_specific_to_engine_and_location() {
        for url in [
            "http://127.0.0.1:9881/tts",
            "http://localhost:9880/tts",
            "http://[::1]:9881/tts",
        ] {
            let index = unreachable_hint(url, "indextts");
            assert!(
                index.contains("本机声音克隆") && index.contains("IndexTTS"),
                "{url}"
            );
            assert!(!index.contains("GPT-SoVITS"), "{url}");
            assert!(unreachable_hint(url, " IndexTTS ").contains("indextts_server.py"));
            let sovits = unreachable_hint(url, "gpt-sovits");
            assert!(
                sovits.contains("本机声音克隆")
                    && sovits.contains("一键准备 GPT-SoVITS")
                    && sovits.contains("api_v2.py -a 127.0.0.1"),
                "{url}"
            );
            assert!(!sovits.contains("indextts_server.py"), "{url}");
            assert_eq!(unreachable_hint(url, ""), sovits);
        }
        for url in ["http://192.168.0.2:9880/tts", "http://100.64.0.2:9881/tts"] {
            let index = unreachable_hint(url, "indextts");
            assert!(
                index.contains("N 卡电脑") && index.contains("9881"),
                "{url}"
            );
            assert!(!index.contains("本机声音克隆"), "{url}");
            let sovits = unreachable_hint(url, "gpt-sovits");
            assert!(
                sovits.contains("-a 0.0.0.0 -p 9880") && sovits.contains("防火墙"),
                "{url}"
            );
            assert!(!sovits.contains("本机声音克隆"), "{url}");
        }
    }

    #[tokio::test]
    async fn maps_missing_prompt_text_400_to_actionable_hint() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = vec![0u8; 2048];
            let _ = sock.read(&mut req_buf).await.unwrap();
            let body = r#"{"message":"prompt_text cannot be empty"}"#;
            let resp = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let tts = GptSovitsTts::new(
            &format!("http://{addr}"),
            "",
            "gpt-sovits",
            "ref.wav",
            "",
            1.0,
        )
        .unwrap();
        let err = tts.synthesize("测试").await.unwrap_err();
        assert_eq!(err.category, DiagCategory::Config);
        assert!(err.message.contains("参考音频原话"));
        assert!(
            err.hint
                .as_deref()
                .unwrap_or_default()
                .contains("参考音频原话")
        );
    }

    #[tokio::test]
    async fn first_audio_timeout_bounds_header_plus_first_chunk_wait() {
        assert_eq!(FIRST_AUDIO_TIMEOUT, Duration::from_secs(15));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        // 假服务器先延迟 70ms 返回 HTTP 200 头，随后挂起不发任何音频分块
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = vec![0u8; 2048];
            let _ = sock.read(&mut req_buf).await.unwrap();
            tokio::time::sleep(Duration::from_millis(70)).await;
            let _ = sock
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nTransfer-Encoding: chunked\r\n\r\n",
                )
                .await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let tts = GptSovitsTts::new(
            &format!("http://{addr}"),
            "",
            "indextts",
            "default",
            "",
            1.0,
        )
        .unwrap();
        assert_eq!(tts.first_audio_timeout, Duration::from_secs(15));
        assert!(!tts.supports_startup_prewarm());

        let fast_timeout_tts = tts.with_first_audio_timeout(Duration::from_millis(160));
        let started = Instant::now();
        let err = fast_timeout_tts
            .synthesize("测试首块超时")
            .await
            .unwrap_err();
        let elapsed = started.elapsed();
        server.abort();

        assert_eq!(err.category, DiagCategory::Network);
        assert!(
            err.message.contains("首块音频超时"),
            "unexpected error message: {}",
            err.message
        );
        // 若响应头与首块分开各计 160ms 将耗时 >= 230ms；共用同一个 160ms 预算时应在 ~160ms 立即报错
        assert!(
            elapsed < Duration::from_millis(220),
            "响应头 + 首块等待必须共享同一个超时上限，实际耗时: {elapsed:?}"
        );
    }

    #[test]
    fn managed_instance_can_widen_the_first_audio_budget_without_touching_the_default() {
        let plain = GptSovitsTts::new(
            "http://127.0.0.1:9880",
            "k",
            "gpt-sovits",
            "ref_1.wav",
            "",
            1.0,
        )
        .unwrap();
        assert_eq!(plain.first_audio_timeout, FIRST_AUDIO_TIMEOUT);
        assert!(!plain.managed);
        let managed = plain
            .with_first_audio_timeout(Duration::from_secs(60))
            .managed();
        assert_eq!(managed.first_audio_timeout, Duration::from_secs(60));
        assert!(managed.managed);
    }

    #[tokio::test]
    async fn managed_timeout_distinguishes_first_utterance_from_subsequent_hangs() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let synthesized_once = Arc::new(AtomicBool::new(false));

        let server = tokio::spawn(async move {
            for seq in 0..3 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    if seq == 1 {
                        // 第 2 次请求：正常返回一段有效 WAV
                        let wav = crate::wav::encode_wav(&[800, -800, 1200, -1200], 24_000);
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            wav.len()
                        );
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.write_all(&wav).await;
                    } else {
                        // 第 1 次（首句未热身）与第 3 次（热身后中途卡死）：挂起超时
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                });
            }
        });

        let make_tts = || {
            GptSovitsTts::new(
                &format!("http://{addr}"),
                "k",
                "indextts",
                "default",
                "",
                1.0,
            )
            .unwrap()
            .with_first_audio_timeout(Duration::from_millis(80))
            .managed()
            .with_synthesized_flag(synthesized_once.clone())
        };

        // 1) 首句超时：报“首句合成等待超时”，且未标记为已成功合成
        let err1 = make_tts().synthesize("第一句").await.unwrap_err();
        assert_eq!(err1.category, DiagCategory::Model);
        assert!(
            err1.message.contains("首句合成等待超时"),
            "{}",
            err1.message
        );
        assert!(!synthesized_once.load(Ordering::Acquire));

        // 2) 成功合成一次后：标记置位
        let ok_pcm = make_tts().synthesize("第二句").await.unwrap();
        assert_eq!(ok_pcm.samples.len(), 4);
        assert!(synthesized_once.load(Ordering::Acquire));

        // 3) 后续句子中途卡住：不再误报“首句”，改报运行期合成响应超时
        let err3 = make_tts().synthesize("第三句").await.unwrap_err();
        assert_eq!(err3.category, DiagCategory::Model);
        assert!(err3.message.contains("合成响应超时"), "{}", err3.message);
        assert!(!err3.message.contains("首句"), "{}", err3.message);

        server.abort();
    }

    #[tokio::test]
    async fn gpt_sovits_without_http_retries_sends_at_most_once() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                hits_bg.fetch_add(1, Ordering::SeqCst);
                let body = br#"{"message":"busy"}"#;
                let resp = format!(
                    "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.write_all(body).await;
            }
        });

        let tts = GptSovitsTts::new(
            &format!("http://{addr}"),
            "",
            "gpt-sovits",
            "ref.wav",
            "参考原话",
            1.0,
        )
        .unwrap()
        .without_http_retries()
        .unwrap();
        assert!(tts.synthesize("测试").await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 1, "自建克隆禁重试后仅发 1 次");
        server.abort();
    }
}

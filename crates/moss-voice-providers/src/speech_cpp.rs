//! `speech.cpp`（Qwen3-TTS 0.6B CustomVoice）常驻 worker 客户端（JSON Lines over stdin/stdout）。
//!
//! - MOSS 懒加载 `speech worker <gguf>` 常驻子进程，避免每次合成重新加载 1.2 GB 权重；
//! - 输出严格按 24 kHz i16le 单声道 base64 `chunk` 流式推送；打断或取消时立即下发
//!   `cancel` 并抽空终态消息以保持管道对齐，异常时直接终止子进程避免半帧错位；
//! - Qwen3-TTS 不支持 `speed` 参数（`speech.cpp v0.10.1` 传入 `speed` 会报错拒绝），请求体严禁附带 `speed`；
//!   1.7B 另接受说话指令 `instructions`（语速靠它粗调，n126），0.6B 对非空指令报 `unsupported`，空指令不发送。

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts, scrub_diagnostic_text};

pub const SPEECH_CPP_SAMPLE_RATE: u32 = 24_000;
/// Qwen3-TTS 稳态采样参数（`speech.cpp` 默认 `temperature = 0.9`、`top_p = 1.0` 随机性过高，易引发乱顿、大喘气与跨句音高突变）。
pub const SPEECH_CPP_TEMPERATURE: f64 = 0.6;
pub const SPEECH_CPP_TOP_P: f64 = 0.8;
pub const SPEECH_CPP_TOP_K: u32 = 30;
pub const SPEECH_CPP_REPETITION_PENALTY: f64 = 1.08;
pub const SPEECH_CPP_CODE_PREDICTOR_TEMPERATURE: f64 = 0.6;
pub const SPEECH_CPP_CODE_PREDICTOR_TOP_P: f64 = 0.8;
pub const SPEECH_CPP_CODE_PREDICTOR_TOP_K: u32 = 30;

/// 按音色母语与待合成文本锁定 `speech.cpp` 的 `language` 标签（n182 / n183）：
///
/// - 中文音色（`vivian` / `serena` / `uncle_fu` / `dylan` / `eric`）除日文句子（假名不少于汉字时判 `"ja"`，排除中译名常用的间隔号
///   `・` `\u{30FB}`；中文里夹着颜文字的 `ノ` 或日文品牌名时仍按中文读）或韩文谚文（判 `"ko"`）外一律固定传 `"zh"`——单独成段的纯英文 / 纯字母 / 纯数字（如 `"OK."`、`"Qwen3 model."`）也保持 `"zh"`，
///   避免同一轮逐段合成中途切到 `"en"` 导致前后变腔像换了人（Qwen3-TTS 在 `"zh"` 下能正常念英文词，`dylan` / `eric` 仍保留北京/四川方言）；
/// - 英文音色（`ryan` / `aiden`）、日文音色（`ono_anna`）、韩文音色（`sohee`）及未知音色名保持按文本脚本推断：
///   含假名判 `"ja"`、含谚文判 `"ko"`、含汉字一律判 `"zh"`、纯拉丁字母判 `"en"`，纯数字等无文字脚本片段按英文声线选 `"en"`、其余选 `"zh"`。
pub fn infer_speech_language(text: &str, voice: &str) -> &'static str {
    let chinese_voice = matches!(voice, "vivian" | "serena" | "uncle_fu" | "dylan" | "eric");
    let mut kana = 0usize;
    let mut han = 0usize;
    let mut has_latin = false;
    for ch in text.chars() {
        if matches!(ch, '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}' | '\u{31F0}'..='\u{31FF}')
        {
            kana += 1;
        } else if matches!(ch, '\u{AC00}'..='\u{D7A3}' | '\u{1100}'..='\u{11FF}' | '\u{3131}'..='\u{318E}')
        {
            return "ko";
        } else if matches!(ch, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}') {
            han += 1;
        } else if ch.is_ascii_alphabetic() {
            has_latin = true;
        }
    }
    if kana > 0 && (!chinese_voice || kana >= han) {
        return "ja";
    }
    if chinese_voice || han > 0 {
        "zh"
    } else if has_latin || matches!(voice, "ryan" | "aiden") {
        "en"
    } else {
        "zh"
    }
}
const READY_TIMEOUT: Duration = Duration::from_secs(90);
const SYNTHESIZE_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const SYNTHESIZE_TOTAL_TIMEOUT: Duration = Duration::from_secs(180);
const CANCEL_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const STDERR_TAIL_LIMIT: usize = 24;

use moss_process::JobHandle;

type StreamSpawner =
    dyn Fn(&dyn Fn() -> bool) -> Result<SpawnedStreams, ProviderError> + Send + Sync;

struct SpawnedStreams {
    reader: Box<dyn std::io::Read + Send>,
    writer: Box<dyn Write + Send>,
    child: Option<Child>,
    job: Option<JobHandle>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
}

/// 推理设备尝试顺序（n155）：探测到且剩余显存够用的独显在前（剩余显存从大到小），最后一项恒为 `None`
/// （不传 `--device`，沿用 speech.cpp 默认 `auto`）。某个设备启动失败（报错、握手超时、提前退出）就换下一个；
/// 成功的那个被记住，之后子进程自愈重启直接沿用。这样核显、独显、双显卡、小显存独显、驱动异常的机器都能出声，
/// 最差退回默认 `auto`，不会比修复前更糟。
pub(crate) struct DevicePlan {
    candidates: Vec<Option<String>>,
    current: AtomicUsize,
    /// `speech devices` 只列出 CPU、没有任何 GPU（含核显）：推理会跑在 CPU 上，超时需要放宽
    cpu_only: bool,
}

impl DevicePlan {
    fn new(mut candidates: Vec<Option<String>>) -> Self {
        candidates.retain(Option::is_some);
        candidates.dedup();
        candidates.push(None);
        Self {
            candidates,
            current: AtomicUsize::new(0),
            cpu_only: false,
        }
    }

    fn current(&self) -> Option<String> {
        let idx = self
            .current
            .load(Ordering::SeqCst)
            .min(self.candidates.len() - 1);
        self.candidates[idx].clone()
    }

    /// 换到下一个候选；已经是最后一个（默认 `auto`）时返回 `false`。
    fn advance(&self) -> bool {
        let idx = self.current.load(Ordering::SeqCst);
        if idx + 1 >= self.candidates.len() {
            return false;
        }
        self.current.store(idx + 1, Ordering::SeqCst);
        true
    }
}

fn device_label(device: Option<&str>) -> String {
    device.map_or_else(
        || "默认自动选择（auto）".to_owned(),
        |d| format!("设备 {d}"),
    )
}

struct WorkerIo {
    writer: Box<dyn Write + Send>,
    rx: Receiver<Result<Value, String>>,
}

struct WorkerInner {
    model_path: PathBuf,
    role: &'static str,
    generation: AtomicU64,
    child_gen: AtomicU64,
    ready_gen: AtomicU64,
    terminated_by_host: AtomicBool,
    next_id: AtomicU64,
    respawn_lock: Mutex<()>,
    spawner: Option<Arc<StreamSpawner>>,
    device_plan: Option<Arc<DevicePlan>>,
    /// 超时放宽倍数（1～3）：跑在 CPU 上、或本机可用内存吃紧时放宽，慢电脑上不至于刚要加载完就被杀
    timeout_factor: u32,
    io: Mutex<Option<WorkerIo>>,
    child: Mutex<Option<Child>>,
    stderr_tail: Mutex<Arc<Mutex<VecDeque<String>>>>,
    job: Mutex<Option<JobHandle>>,
}

impl WorkerInner {
    fn kill_child_quiet(&self) {
        self.ready_gen.store(0, Ordering::SeqCst);
        self.child_gen.store(0, Ordering::SeqCst);
        self.reap_child();
    }

    fn kill_child_with_reason(&self, reason: &str) {
        self.ready_gen.store(0, Ordering::SeqCst);
        if self.child_gen.swap(0, Ordering::SeqCst) != 0
            && self.child.lock().ok().is_some_and(|c| c.is_some())
            && let Some(observer) = crate::local::helper_observer()
        {
            observer.exited(self.role, reason);
        }
        self.reap_child();
    }

    fn reap_child(&self) {
        if let Ok(mut job) = self.job.lock()
            && let Some(job) = job.take()
        {
            job.terminate();
        }
        if let Ok(mut slot) = self.child.lock()
            && let Some(mut child) = slot.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stderr_hint(&self) -> String {
        let Ok(tail_arc) = self.stderr_tail.lock().map(|g| g.clone()) else {
            return String::new();
        };
        let Ok(lines) = tail_arc.lock() else {
            return String::new();
        };
        let joined: Vec<&str> = lines.iter().rev().take(4).map(String::as_str).collect();
        if joined.is_empty() {
            String::new()
        } else {
            let ordered: Vec<&str> = joined.into_iter().rev().collect();
            scrub_diagnostic_text(&ordered.join(" | "))
        }
    }
}

impl Drop for WorkerInner {
    fn drop(&mut self) {
        self.terminated_by_host.store(true, Ordering::SeqCst);
        self.kill_child_with_reason("MOSS 不再使用它，已结束");
    }
}

fn model_err(message: impl Into<String>) -> ProviderError {
    ProviderError::with_category(DiagCategory::Model, message)
}

fn prepend_library_search_path(cmd: &mut Command, exe: &Path) {
    let Some(dir) = exe.parent() else {
        return;
    };
    let var = if cfg!(target_os = "macos") {
        Some("DYLD_LIBRARY_PATH")
    } else if cfg!(target_os = "linux") {
        Some("LD_LIBRARY_PATH")
    } else if cfg!(windows) {
        Some("PATH")
    } else {
        None
    };
    let Some(var) = var else {
        return;
    };
    let mut paths = vec![dir.to_path_buf()];
    if let Some(existing) = std::env::var_os(var) {
        paths.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        cmd.env(var, joined);
    }
}

/// 解析一行里的显存（`8.3 GB, 7.5 GB free`）：返回 `(总量 MB, 剩余 MB)`，缺哪项哪项为 `None`。
fn parse_speech_device_memory_mb(line: &str) -> (Option<u64>, Option<u64>) {
    let mut total = None;
    let mut free = None;
    for part in line.split(',') {
        let tokens: Vec<&str> = part.split_whitespace().collect();
        let (num_raw, unit, is_free) = match tokens.as_slice() {
            [num, unit] => (*num, *unit, false),
            [num, unit, tag] if tag.eq_ignore_ascii_case("free") => (*num, *unit, true),
            _ => continue,
        };
        let Ok(val) = num_raw.parse::<f64>() else {
            continue;
        };
        if !val.is_finite() || val < 0.0 {
            continue;
        }
        let mb = if unit.eq_ignore_ascii_case("GB") || unit.eq_ignore_ascii_case("GiB") {
            (val * 1024.0).round() as u64
        } else if unit.eq_ignore_ascii_case("MB") || unit.eq_ignore_ascii_case("MiB") {
            val.round() as u64
        } else {
            continue;
        };
        if is_free {
            free = free.or(Some(mb));
        } else {
            total = total.or(Some(mb));
        }
    }
    (total, free)
}

/// 从 `speech devices` 表格里挑独显候选（第 2 列为 `gpu`；`igpu` 核显与 `cpu` 交给默认 `auto`）：
/// 剩余显存已知且低于 `need_mb` 的独显直接跳过（如 2 GB 小显存独显装不下 1.7B），其余按剩余显存（未知时按总量）从大到小排。
fn speech_device_candidates(devices_output: &str, need_mb: u64) -> Vec<String> {
    let mut gpus: Vec<(String, u64)> = devices_output
        .lines()
        .filter_map(|raw_line| {
            let line = raw_line.trim();
            let mut cols = line.split_whitespace();
            let name = cols.next()?;
            let kind = cols.next()?;
            if !kind.eq_ignore_ascii_case("gpu") {
                return None;
            }
            let (total, free) = parse_speech_device_memory_mb(line);
            if free.is_some_and(|f| f < need_mb) {
                return None;
            }
            Some((name.to_owned(), free.or(total).unwrap_or(0)))
        })
        .collect();
    gpus.sort_by_key(|a| std::cmp::Reverse(a.1));
    gpus.into_iter().map(|(name, _)| name).collect()
}

/// 估算加载模型所需显存：权重文件大小 × 1.3 + 512 MB（激活、KV 与解码器余量）。只用来跳过明显装不下的独显，
/// 估不准也无妨——候选启动失败会自动换下一个。
fn estimated_vram_need_mb(model_path: &Path) -> u64 {
    let weights_mb = std::fs::metadata(model_path)
        .map(|m| m.len() / (1024 * 1024))
        .unwrap_or(0);
    weights_mb.saturating_mul(13) / 10 + 512
}

pub fn estimated_speech_need_bytes(model_path: &Path) -> u64 {
    estimated_vram_need_mb(model_path).saturating_mul(1024 * 1024)
}

/// 运行 `speech devices`（3 秒超时，输出最多读 64 KiB）；失败或旧版不支持时返回空串，交给默认 `auto`。
fn probe_speech_devices(exe: &Path) -> String {
    let mut cmd = Command::new(exe);
    if let Some(exe_dir) = exe.parent() {
        cmd.current_dir(exe_dir);
    }
    cmd.arg("devices")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    prepend_library_search_path(&mut cmd, exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(mut child) = cmd.spawn() else {
        return String::new();
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return String::new();
    };
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buf = Vec::new();
        let res = stdout.take(64 * 1024).read_to_end(&mut buf).map(|_| buf);
        let _ = tx.send(res);
    });
    let out = match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(buf)) => String::from_utf8_lossy(&buf).into_owned(),
        _ => String::new(),
    };
    // 输出超过 64 KiB 时子进程可能卡在写管道上：先 kill 再 wait，绝不无限等待
    let _ = child.kill();
    let _ = child.wait();
    out
}

/// 生成设备尝试顺序：`MOSS_SPEECH_CPP_DEVICE` 手动指定的设备排最前；macOS 交给默认（Metal）；
/// 其余平台探测独显候选；无论哪种，最后都兜底默认 `auto`。
fn plan_speech_devices(exe: &Path, model_path: &Path) -> DevicePlan {
    let mut candidates = Vec::new();
    if let Ok(raw) = std::env::var("MOSS_SPEECH_CPP_DEVICE") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            candidates.push(Some(trimmed.to_owned()));
        }
    }
    let mut cpu_only = false;
    if !cfg!(target_os = "macos") {
        let need_mb = estimated_vram_need_mb(model_path);
        let devices = probe_speech_devices(exe);
        cpu_only = devices_are_cpu_only(&devices);
        candidates.extend(
            speech_device_candidates(&devices, need_mb)
                .into_iter()
                .map(Some),
        );
    }
    let mut plan = DevicePlan::new(candidates);
    plan.cpu_only = cpu_only;
    plan
}

/// 探测输出里有设备行、但没有任何 `gpu` / `igpu`：只能跑 CPU。输出为空（旧版或探测失败）按未知处理，返回 `false`。
fn devices_are_cpu_only(devices_output: &str) -> bool {
    let kinds: Vec<String> = devices_output
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1).map(str::to_ascii_lowercase))
        .collect();
    kinds.iter().any(|k| k == "cpu") && !kinds.iter().any(|k| k == "gpu" || k == "igpu")
}

fn extract_worker_error(msg: &Value, fallback: &str) -> String {
    msg.get("error")
        .and_then(|err| err.get("message").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(scrub_diagnostic_text)
        .unwrap_or_else(|| fallback.to_owned())
}

fn decode_pcm_base64(encoded: &str) -> Result<Pcm, ProviderError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| model_err("Qwen3-TTS 返回了无效的音频编码"))?;
    if !bytes.len().is_multiple_of(2) {
        return Err(model_err("Qwen3-TTS 返回的 PCM 字节长度无效"));
    }
    let samples = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| i16::from_le_bytes(pair))
        .collect();
    Ok(Pcm {
        samples,
        sample_rate: SPEECH_CPP_SAMPLE_RATE,
    })
}

/// 运行中的 `speech worker <model.gguf>` 子进程句柄；克隆共享同一进程。
#[derive(Clone)]
pub struct SpeechCppWorker {
    inner: Arc<WorkerInner>,
}

enum ChunkSink<'a> {
    Collect(&'a mut Vec<i16>),
    Stream(&'a UnboundedSender<Pcm>),
}

impl SpeechCppWorker {
    /// 启动 `speech worker <model_path>` 并等待 `"ready"` 握手完成。
    pub fn spawn(exe: &Path, model_path: &Path) -> Result<Self, ProviderError> {
        Self::spawn_as(exe, model_path, "Qwen3-TTS 合成程序")
    }

    /// 同 [`Self::spawn`]，指定在完整过程记录里的角色名称。
    pub fn spawn_as(
        exe: &Path,
        model_path: &Path,
        role: &'static str,
    ) -> Result<Self, ProviderError> {
        Self::spawn_as_cancellable(exe, model_path, role, &|| false)
    }

    /// 同 [`Self::spawn_as`]，支持在等待 `"ready"` 握手期间外部取消（如用户卸载模型或退出宿主）。
    pub fn spawn_as_cancellable(
        exe: &Path,
        model_path: &Path,
        role: &'static str,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, ProviderError> {
        if !exe.is_file() {
            return Err(model_err(
                "未找到 speech.cpp 推理程序，请先下载 Qwen3-TTS 模型",
            ));
        }
        if !model_path.is_file() {
            return Err(model_err("Qwen3-TTS 模型文件缺失，请重新下载"));
        }
        // 加载前看本机内存（n157）：物理内存都装不下就直接说清楚（宿主会改用备用合成），吃紧则放宽超时并记一笔
        let need_bytes = estimated_vram_need_mb(model_path).saturating_mul(1024 * 1024);
        let fit = moss_process::sysmem::memory_fit(need_bytes);
        if let moss_process::sysmem::MemoryFit::TooSmall {
            total_bytes,
            need_bytes,
        } = fit
        {
            return Err(model_err(format!(
                "这台电脑内存 {} 装不下 Qwen3-TTS（约需 {}），请换更小的合成模型",
                moss_process::sysmem::gib_text(total_bytes),
                moss_process::sysmem::gib_text(need_bytes),
            )));
        }
        if let moss_process::sysmem::MemoryFit::Tight {
            available_bytes,
            need_bytes,
        } = fit
            && let Some(obs) = crate::local::helper_observer()
        {
            obs.stderr_line(
                role,
                &format!(
                    "本机可用内存偏少（{} / 约需 {}），加载可能较慢，已放宽超时",
                    moss_process::sysmem::gib_text(available_bytes),
                    moss_process::sysmem::gib_text(need_bytes),
                ),
            );
        }
        let exe_buf = exe.to_path_buf();
        let model_buf = model_path.to_path_buf();
        let plan = Arc::new(plan_speech_devices(exe, model_path));
        let timeout_factor = (1 + u32::from(plan.cpu_only) + fit.timeout_factor() - 1).min(3);
        let plan_for_spawner = plan.clone();
        let spawner: Arc<StreamSpawner> = Arc::new(move |cancelled| {
            if cancelled() {
                return Err(model_err("Qwen3-TTS 推理进程已退出"));
            }
            let device = plan_for_spawner.current();
            Self::spawn_child_streams(&exe_buf, &model_buf, role, device.as_deref())
        });
        Self::from_spawner_internal(
            model_path.to_path_buf(),
            role,
            spawner,
            Some(plan),
            timeout_factor,
            is_cancelled,
        )
    }

    fn spawn_child_streams(
        exe: &Path,
        model_path: &Path,
        role: &'static str,
        preferred_device: Option<&str>,
    ) -> Result<SpawnedStreams, ProviderError> {
        if !exe.is_file() {
            return Err(model_err(
                "未找到 speech.cpp 推理程序，请先下载 Qwen3-TTS 模型",
            ));
        }
        if !model_path.is_file() {
            return Err(model_err("Qwen3-TTS 模型文件缺失，请重新下载"));
        }
        let observer = crate::local::helper_observer();
        let mut cmd = Command::new(exe);
        cmd.arg("worker").arg(model_path);
        if let Some(dev) = preferred_device {
            cmd.args(["--device", dev]);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        prepend_library_search_path(&mut cmd, exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|err| model_err(format!("启动 Qwen3-TTS 推理进程失败：{err}")))?;
        let pid = child.id();
        if let Some(ref obs) = observer {
            obs.started(role, Some(pid));
        }
        let job = JobHandle::for_child(&child);
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| model_err("Qwen3-TTS 推理进程缺少标准输入"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| model_err("Qwen3-TTS 推理进程缺少标准输出"))?;
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LIMIT)));
        if let Some(stderr) = child.stderr.take() {
            let tail = stderr_tail.clone();
            std::thread::Builder::new()
                .name("speech-cpp-stderr".into())
                .spawn(move || {
                    use std::io::Read as _;
                    let mut reader = BufReader::new(stderr);
                    let mut chunk = Vec::new();
                    let mut deduper = crate::local::StderrLineDeduper::new();
                    let emit = |line: &str| {
                        if let Some(ref obs) = observer {
                            obs.stderr_line(role, line);
                        }
                        if let Ok(mut buf) = tail.lock() {
                            if buf.len() >= STDERR_TAIL_LIMIT {
                                buf.pop_front();
                            }
                            buf.push_back(line.trim().to_owned());
                        }
                    };
                    loop {
                        chunk.clear();
                        let mut limited = (&mut reader).take(crate::local::STDERR_CHUNK as u64);
                        match limited.read_until(b'\n', &mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let text = String::from_utf8_lossy(&chunk);
                                let text = text.trim_end_matches(['\r', '\n']);
                                if !text.trim().is_empty() {
                                    deduper.push(text, emit);
                                }
                            }
                        }
                    }
                    deduper.flush(emit);
                })
                .ok();
        }
        Ok(SpawnedStreams {
            reader: Box::new(stdout),
            writer: Box::new(stdin),
            child: Some(child),
            job,
            stderr_tail,
        })
    }

    fn from_spawner_internal(
        model_path: PathBuf,
        role: &'static str,
        spawner: Arc<StreamSpawner>,
        device_plan: Option<Arc<DevicePlan>>,
        timeout_factor: u32,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, ProviderError> {
        let inner = Arc::new(WorkerInner {
            model_path,
            role,
            generation: AtomicU64::new(0),
            child_gen: AtomicU64::new(0),
            ready_gen: AtomicU64::new(0),
            terminated_by_host: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            respawn_lock: Mutex::new(()),
            spawner: Some(spawner.clone()),
            device_plan,
            timeout_factor: timeout_factor.clamp(1, 3),
            io: Mutex::new(None),
            child: Mutex::new(None),
            stderr_tail: Mutex::new(Arc::new(Mutex::new(VecDeque::new()))),
            job: Mutex::new(None),
        });
        Self::start_with_device_fallback(&inner, &spawner, is_cancelled)?;
        Ok(Self { inner })
    }

    /// 按设备计划逐个尝试启动并完成握手：某个设备失败就换下一个（最后是默认 `auto`），
    /// 全部失败才报错；取消或宿主已停止时立即返回，不再换设备。
    fn start_with_device_fallback(
        inner: &Arc<WorkerInner>,
        spawner: &Arc<StreamSpawner>,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(), ProviderError> {
        loop {
            let streams = (spawner)(is_cancelled)?;
            let Err(err) = Self::install_streams_and_wait_ready(inner, streams, is_cancelled)
            else {
                return Ok(());
            };
            if is_cancelled() || inner.terminated_by_host.load(Ordering::SeqCst) {
                return Err(err);
            }
            let Some(plan) = inner.device_plan.as_ref() else {
                return Err(err);
            };
            let failed = plan.current();
            if !plan.advance() {
                return Err(err);
            }
            if let Some(obs) = crate::local::helper_observer() {
                obs.stderr_line(
                    inner.role,
                    &format!(
                        "用{}启动失败（{}），改用{}重试",
                        device_label(failed.as_deref()),
                        err.message,
                        device_label(plan.current().as_deref()),
                    ),
                );
            }
        }
    }

    /// 用自定义输入/输出流建立 worker 客户端并完成 `"ready"` 握手（单测使用）。
    pub fn from_streams(
        reader: Box<dyn std::io::Read + Send>,
        writer: Box<dyn Write + Send>,
        model_path: PathBuf,
    ) -> Result<Self, ProviderError> {
        let inner = Arc::new(WorkerInner {
            model_path,
            role: "Qwen3-TTS 合成程序",
            generation: AtomicU64::new(0),
            child_gen: AtomicU64::new(0),
            ready_gen: AtomicU64::new(0),
            terminated_by_host: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            respawn_lock: Mutex::new(()),
            spawner: None,
            device_plan: None,
            timeout_factor: 1,
            io: Mutex::new(None),
            child: Mutex::new(None),
            stderr_tail: Mutex::new(Arc::new(Mutex::new(VecDeque::new()))),
            job: Mutex::new(None),
        });
        let streams = SpawnedStreams {
            reader,
            writer,
            child: None,
            job: None,
            stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
        };
        Self::install_streams_and_wait_ready(&inner, streams, &|| false)?;
        Ok(Self { inner })
    }

    fn install_streams_and_wait_ready(
        inner: &Arc<WorkerInner>,
        streams: SpawnedStreams,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(), ProviderError> {
        let SpawnedStreams {
            reader,
            writer,
            child,
            job,
            stderr_tail,
        } = streams;
        let my_gen = inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        inner.ready_gen.store(0, Ordering::SeqCst);
        if let Ok(mut slot) = inner.child.lock() {
            *slot = child;
        }
        if let Ok(mut slot) = inner.job.lock() {
            *slot = job;
        }
        if let Ok(mut slot) = inner.stderr_tail.lock() {
            *slot = stderr_tail;
        }
        inner.child_gen.store(my_gen, Ordering::SeqCst);

        let (tx, rx) = channel::<Result<Value, String>>();
        let weak = Arc::downgrade(inner);
        std::thread::Builder::new()
            .name("speech-cpp-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => {
                            if let Some(inner) = weak.upgrade() {
                                let _ = inner.ready_gen.compare_exchange(
                                    my_gen,
                                    0,
                                    Ordering::SeqCst,
                                    Ordering::SeqCst,
                                );
                                if inner
                                    .child_gen
                                    .compare_exchange(my_gen, 0, Ordering::SeqCst, Ordering::SeqCst)
                                    .is_ok()
                                    && inner.child.lock().ok().is_some_and(|c| c.is_some())
                                    && let Some(obs) = crate::local::helper_observer()
                                {
                                    let status = inner
                                        .child
                                        .lock()
                                        .ok()
                                        .and_then(|mut c| c.as_mut()?.try_wait().ok().flatten())
                                        .map(crate::local::exit_status_text)
                                        .unwrap_or_else(|| "标准输出关闭".into());
                                    obs.exited(inner.role, &format!("意外退出（{status}）"));
                                }
                            }
                            let _ = tx.send(Err("Qwen3-TTS 推理进程已退出".to_owned()));
                            return;
                        }
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            match serde_json::from_str::<Value>(trimmed) {
                                Ok(val) => {
                                    if tx.send(Ok(val)).is_err() {
                                        return;
                                    }
                                }
                                Err(_) => {
                                    let _ = tx.send(Err("Qwen3-TTS 输出了无效的协议行".to_owned()));
                                    return;
                                }
                            }
                        }
                        Err(_) => {
                            let _ = tx.send(Err("读取 Qwen3-TTS 输出失败".to_owned()));
                            return;
                        }
                    }
                }
            })
            .map_err(|err| model_err(format!("创建 Qwen3-TTS 读线程失败：{err}")))?;

        let ready_deadline = Instant::now() + READY_TIMEOUT * inner.timeout_factor;
        let ready = loop {
            if is_cancelled() {
                inner.kill_child_with_reason("操作已取消，MOSS 结束了它");
                return Err(model_err("已取消加载 Qwen3-TTS 模型"));
            }
            let remaining = ready_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break Err(RecvTimeoutError::Timeout);
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Err(RecvTimeoutError::Timeout) => continue,
                other => break other,
            }
        };

        match ready {
            Ok(Ok(msg)) => match msg.get("type").and_then(Value::as_str) {
                Some("ready") => {
                    if is_cancelled() {
                        inner.kill_child_with_reason("操作已取消，MOSS 结束了它");
                        return Err(model_err("已取消加载 Qwen3-TTS 模型"));
                    }
                    let mut io_slot = inner
                        .io
                        .lock()
                        .map_err(|_| model_err("Qwen3-TTS 推理通道不可用"))?;
                    *io_slot = Some(WorkerIo { writer, rx });
                    inner.ready_gen.store(my_gen, Ordering::SeqCst);
                    if inner.child_gen.load(Ordering::SeqCst) != my_gen || is_cancelled() {
                        inner.ready_gen.store(0, Ordering::SeqCst);
                        *io_slot = None;
                        drop(io_slot);
                        inner.kill_child_quiet();
                        return Err(model_err("Qwen3-TTS 推理进程启动时提前退出"));
                    }
                    Ok(())
                }
                Some("fatal") => {
                    let detail = extract_worker_error(&msg, "模型加载失败");
                    inner.kill_child_with_reason(&format!("启动失败：{detail}"));
                    Err(model_err(format!("Qwen3-TTS 启动失败：{detail}")))
                }
                other => {
                    let kind = other.unwrap_or("unknown");
                    inner.kill_child_with_reason(&format!("握手响应异常（{kind}）"));
                    Err(model_err(format!("Qwen3-TTS 握手响应异常（{kind}）")))
                }
            },
            Ok(Err(reason)) => {
                let hint = inner.stderr_hint();
                inner.kill_child_with_reason(&reason);
                Err(if hint.is_empty() {
                    model_err(reason)
                } else {
                    model_err(reason).detail(hint)
                })
            }
            Err(RecvTimeoutError::Timeout) => {
                let hint = inner.stderr_hint();
                inner.kill_child_with_reason("模型加载超时，MOSS 结束了它");
                let err = model_err("Qwen3-TTS 模型加载超时，请确认显存/内存充足后重试");
                Err(if hint.is_empty() {
                    err
                } else {
                    err.detail(hint)
                })
            }
            Err(RecvTimeoutError::Disconnected) => {
                let hint = inner.stderr_hint();
                inner.kill_child_with_reason("启动时提前退出");
                let err = model_err("Qwen3-TTS 推理进程启动时提前退出");
                Err(if hint.is_empty() {
                    err
                } else {
                    err.detail(hint)
                })
            }
        }
    }

    pub fn model_path(&self) -> &Path {
        &self.inner.model_path
    }

    pub fn is_alive(&self) -> bool {
        self.inner.ready_gen.load(Ordering::SeqCst) != 0
    }

    pub fn terminate(&self) {
        self.inner.terminated_by_host.store(true, Ordering::SeqCst);
        self.inner.kill_child_quiet();
        let _respawn_guard = self.inner.respawn_lock.lock();
        self.inner.kill_child_quiet();
        if let Ok(mut slot) = self.inner.io.lock() {
            *slot = None;
        }
    }

    pub fn terminate_with_reason(&self, reason: &str) {
        self.inner.terminated_by_host.store(true, Ordering::SeqCst);
        self.inner.kill_child_with_reason(reason);
        let _respawn_guard = self.inner.respawn_lock.lock();
        self.inner.kill_child_with_reason(reason);
        if let Ok(mut slot) = self.inner.io.lock() {
            *slot = None;
        }
    }

    fn ensure_alive_or_respawn(&self) -> Result<(), ProviderError> {
        if self.is_alive() {
            return Ok(());
        }
        if self.inner.terminated_by_host.load(Ordering::SeqCst) {
            return Err(model_err("Qwen3-TTS 推理进程已退出"));
        }
        let _respawn_guard = self
            .inner
            .respawn_lock
            .lock()
            .map_err(|_| model_err("Qwen3-TTS 推理通道不可用"))?;
        if self.is_alive() {
            return Ok(());
        }
        if self.inner.terminated_by_host.load(Ordering::SeqCst) {
            return Err(model_err("Qwen3-TTS 推理进程已退出"));
        }
        let Some(spawner) = self.inner.spawner.clone() else {
            return Err(model_err("Qwen3-TTS 推理进程已退出"));
        };
        if let Ok(mut slot) = self.inner.io.lock() {
            *slot = None;
        }
        self.inner.reap_child();
        let cancelled = || self.inner.terminated_by_host.load(Ordering::SeqCst);
        Self::start_with_device_fallback(&self.inner, &spawner, &cancelled)?;
        if self.inner.terminated_by_host.load(Ordering::SeqCst) {
            self.inner.kill_child_quiet();
            if let Ok(mut slot) = self.inner.io.lock() {
                *slot = None;
            }
            return Err(model_err("Qwen3-TTS 推理进程已退出"));
        }
        Ok(())
    }

    pub fn synthesize_blocking(&self, text: &str, voice: &str) -> Result<Pcm, ProviderError> {
        self.synthesize_blocking_with(text, voice, "")
    }

    /// 带说话指令合成（`instructions` 为空时请求里不带该字段，n126）。
    pub fn synthesize_blocking_with(
        &self,
        text: &str,
        voice: &str,
        instructions: &str,
    ) -> Result<Pcm, ProviderError> {
        let mut samples = Vec::new();
        self.run_synthesize(text, voice, instructions, ChunkSink::Collect(&mut samples))?;
        Ok(Pcm {
            samples,
            sample_rate: SPEECH_CPP_SAMPLE_RATE,
        })
    }

    pub fn synthesize_stream_blocking(
        &self,
        text: &str,
        voice: &str,
        instructions: &str,
        chunks: UnboundedSender<Pcm>,
    ) -> Result<(), ProviderError> {
        self.run_synthesize(text, voice, instructions, ChunkSink::Stream(&chunks))
    }

    fn run_synthesize(
        &self,
        text: &str,
        voice: &str,
        instructions: &str,
        mut sink: ChunkSink<'_>,
    ) -> Result<(), ProviderError> {
        if text.trim().is_empty() {
            return Ok(());
        }
        let mut io_guard = loop {
            if !self.is_alive()
                && let ChunkSink::Stream(tx) = &sink
                && tx.is_closed()
            {
                return Ok(());
            }
            self.ensure_alive_or_respawn()?;
            let guard = self
                .inner
                .io
                .lock()
                .map_err(|_| model_err("Qwen3-TTS 推理通道不可用"))?;
            if guard.is_some() {
                break guard;
            }
            drop(guard);
            if self.inner.terminated_by_host.load(Ordering::SeqCst) || self.inner.spawner.is_none()
            {
                return Err(model_err("Qwen3-TTS 推理进程已退出"));
            }
        };
        let Some(io) = io_guard.as_mut() else {
            return Err(model_err("Qwen3-TTS 推理进程已退出"));
        };

        let id = self
            .inner
            .next_id
            .fetch_add(1, Ordering::SeqCst)
            .to_string();
        // speech.cpp v0.10.1 的 Qwen3-TTS 不支持 speed 与 code_predictor_repetition_penalty，传入会被 worker 拒绝；
        // 显式锁定当句语种并收紧主解码器与声码预测器采样参数，消除跨句跳调、乱停顿与喘气尾音；
        // 说话指令只有 1.7B 接受，空串不发送（0.6B 对非空指令报 unsupported）。
        let language = infer_speech_language(text, voice);
        let mut req = json!({
            "type": "synthesize",
            "id": id,
            "text": text,
            "voice": voice,
            "language": language,
            "temperature": SPEECH_CPP_TEMPERATURE,
            "top_p": SPEECH_CPP_TOP_P,
            "top_k": SPEECH_CPP_TOP_K,
            "repetition_penalty": SPEECH_CPP_REPETITION_PENALTY,
            "code_predictor_temperature": SPEECH_CPP_CODE_PREDICTOR_TEMPERATURE,
            "code_predictor_top_p": SPEECH_CPP_CODE_PREDICTOR_TOP_P,
            "code_predictor_top_k": SPEECH_CPP_CODE_PREDICTOR_TOP_K,
        });
        let instructions = instructions.trim();
        if !instructions.is_empty() {
            req["instructions"] = Value::String(instructions.to_owned());
        }
        let mut line = serde_json::to_string(&req)
            .map_err(|err| model_err(format!("序列化 Qwen3-TTS 请求失败：{err}")))?;
        line.push('\n');
        if let Err(err) = io
            .writer
            .write_all(line.as_bytes())
            .and_then(|()| io.writer.flush())
        {
            Self::drop_io_and_kill(io_guard, &self.inner, &format!("发送请求失败：{err}"));
            return Err(model_err(format!("向 Qwen3-TTS 发送请求失败：{err}")));
        }

        let factor = self.inner.timeout_factor;
        let hard_deadline = Instant::now() + SYNTHESIZE_TOTAL_TIMEOUT * factor;
        let mut idle_deadline =
            (Instant::now() + SYNTHESIZE_IDLE_TIMEOUT * factor).min(hard_deadline);
        loop {
            if let ChunkSink::Stream(tx) = &sink
                && tx.is_closed()
            {
                if Self::send_cancel_and_drain(io, &id).is_err() {
                    Self::drop_io_and_kill(
                        io_guard,
                        &self.inner,
                        "取消合成排空超时，MOSS 重启回收",
                    );
                }
                return Ok(());
            }

            let deadline = idle_deadline.min(hard_deadline);
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                Self::drop_io_and_kill(io_guard, &self.inner, "合成超时，MOSS 结束了它");
                return Err(model_err("Qwen3-TTS 合成超时"));
            }
            match io
                .rx
                .recv_timeout(remaining.min(Duration::from_millis(100)))
            {
                Ok(Ok(msg)) => {
                    match msg.get("id").and_then(Value::as_str) {
                        Some(got_id) if got_id != id => continue,
                        Some(_) => {}
                        None => {
                            let reason = if matches!(
                                msg.get("type").and_then(Value::as_str),
                                Some("fatal" | "error")
                            ) {
                                extract_worker_error(&msg, "Qwen3-TTS 推理进程异常")
                            } else {
                                "Qwen3-TTS 返回了缺少请求编号的协议消息".to_owned()
                            };
                            Self::drop_io_and_kill(io_guard, &self.inner, &reason);
                            return Err(model_err(reason));
                        }
                    }
                    match msg.get("type").and_then(Value::as_str) {
                        Some("chunk") => {
                            idle_deadline = (Instant::now() + SYNTHESIZE_IDLE_TIMEOUT * factor)
                                .min(hard_deadline);
                            let decoded = msg
                                .get("pcm")
                                .and_then(Value::as_str)
                                .ok_or_else(|| model_err("Qwen3-TTS 缺少音频数据"))
                                .and_then(decode_pcm_base64);
                            let pcm = match decoded {
                                Ok(pcm) => pcm,
                                Err(err) => {
                                    Self::drop_io_and_kill(io_guard, &self.inner, &err.to_string());
                                    return Err(err);
                                }
                            };
                            match &mut sink {
                                ChunkSink::Collect(buf) => buf.extend_from_slice(&pcm.samples),
                                ChunkSink::Stream(tx) => {
                                    if tx.send(pcm).is_err() {
                                        if Self::send_cancel_and_drain(io, &id).is_err() {
                                            Self::drop_io_and_kill(
                                                io_guard,
                                                &self.inner,
                                                "取消合成排空超时，MOSS 重启回收",
                                            );
                                        }
                                        return Ok(());
                                    }
                                }
                            }
                        }
                        Some("progress") => {
                            idle_deadline = (Instant::now() + SYNTHESIZE_IDLE_TIMEOUT * factor)
                                .min(hard_deadline);
                            continue;
                        }
                        Some("end") => break Ok(()),
                        Some("cancelled") => break Ok(()),
                        Some("error") => {
                            let reason = extract_worker_error(&msg, "Qwen3-TTS 合成失败");
                            break Err(model_err(reason));
                        }
                        other => {
                            let kind = other.unwrap_or("unknown");
                            Self::drop_io_and_kill(
                                io_guard,
                                &self.inner,
                                &format!("返回了意外的协议消息（{kind}）"),
                            );
                            return Err(model_err(format!(
                                "Qwen3-TTS 返回了意外的协议消息（{kind}）"
                            )));
                        }
                    }
                }
                Ok(Err(reason)) => {
                    let hint = self.inner.stderr_hint();
                    Self::drop_io_and_kill(io_guard, &self.inner, &reason);
                    let err = model_err(reason);
                    return Err(if hint.is_empty() {
                        err
                    } else {
                        err.detail(hint)
                    });
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    Self::drop_io_and_kill(io_guard, &self.inner, "推理进程已退出");
                    return Err(model_err("Qwen3-TTS 推理进程已退出"));
                }
            }
        }
    }

    fn drop_io_and_kill(
        mut io_guard: std::sync::MutexGuard<'_, Option<WorkerIo>>,
        inner: &WorkerInner,
        reason: &str,
    ) {
        inner.ready_gen.store(0, Ordering::SeqCst);
        *io_guard = None;
        drop(io_guard);
        inner.kill_child_with_reason(reason);
    }

    fn send_cancel_and_drain(io: &mut WorkerIo, id: &str) -> Result<(), ()> {
        let cancel_line = format!("{}\n", json!({"type": "cancel", "id": id}));
        if io
            .writer
            .write_all(cancel_line.as_bytes())
            .and_then(|()| io.writer.flush())
            .is_err()
        {
            return Err(());
        }
        let deadline = Instant::now() + CANCEL_DRAIN_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(());
            }
            match io.rx.recv_timeout(remaining) {
                Ok(Ok(msg)) => {
                    match msg.get("id").and_then(Value::as_str) {
                        Some(got_id) if got_id == id => {}
                        Some(_) => continue,
                        None => return Err(()),
                    }
                    if matches!(
                        msg.get("type").and_then(Value::as_str),
                        Some("end" | "error" | "cancelled")
                    ) {
                        return Ok(());
                    }
                }
                _ => return Err(()),
            }
        }
    }
}

/// 基于 `speech.cpp`（Qwen3-TTS 0.6B / 1.7B CustomVoice）的本地语音合成提供方。
pub struct SpeechCppTts {
    pub worker: SpeechCppWorker,
    pub voice: String,
    /// 说话指令（1.7B 靠它粗调语速；空串表示不带，n126）
    pub instructions: String,
}

impl Tts for SpeechCppTts {
    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        let worker = self.worker.clone();
        let text = text.to_owned();
        let voice = self.voice.clone();
        let instructions = self.instructions.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                worker.synthesize_blocking_with(&text, &voice, &instructions)
            })
            .await
            .map_err(|_| model_err("Qwen3-TTS 合成任务异常结束"))?
        })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        let worker = self.worker.clone();
        let text = text.to_owned();
        let voice = self.voice.clone();
        let instructions = self.instructions.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                worker.synthesize_stream_blocking(&text, &voice, &instructions, chunks)
            })
            .await
            .map_err(|_| model_err("Qwen3-TTS 流式合成任务异常结束"))?
        })
    }

    fn first_pause_min_chars(&self) -> usize {
        crate::text::QWEN3_FIRST_PAUSE_MIN_CHARS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;
    use std::sync::mpsc;

    fn memory_pipe() -> (ChannelReader, ChannelWriter) {
        let (tx, rx) = mpsc::channel();
        (
            ChannelReader {
                rx,
                buf: VecDeque::new(),
            },
            ChannelWriter { tx },
        )
    }

    struct ChannelReader {
        rx: Receiver<Vec<u8>>,
        buf: VecDeque<u8>,
    }

    impl std::io::Read for ChannelReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            while self.buf.is_empty() {
                match self.rx.recv() {
                    Ok(chunk) => self.buf.extend(chunk),
                    Err(_) => return Ok(0),
                }
            }
            let n = out.len().min(self.buf.len());
            for slot in out.iter_mut().take(n) {
                *slot = self.buf.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    struct ChannelWriter {
        tx: mpsc::Sender<Vec<u8>>,
    }

    impl Write for ChannelWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tx
                .send(buf.to_vec())
                .map_err(|_| std::io::Error::new(ErrorKind::BrokenPipe, "closed"))?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn encode_samples(samples: &[i16]) -> String {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn worker_streams_24khz_pcm_and_omits_speed_field() {
        let (client_in_r, mut server_out_w) = memory_pipe();
        let (mut server_in_r, client_out_w) = memory_pipe();

        let server = std::thread::spawn(move || {
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "ready", "protocol": 4, "version": "0.10.1"})
            )
            .unwrap();
            let mut reader = BufReader::new(&mut server_in_r);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["type"], "synthesize");
            assert_eq!(req["voice"], "vivian");
            assert_eq!(req["text"], "你好，我是 MOSS，工作台已就绪");
            assert_eq!(req["language"], "zh", "中英夹杂句须显式锁死 zh：{req}");
            assert_eq!(req["temperature"], SPEECH_CPP_TEMPERATURE);
            assert_eq!(req["top_p"], SPEECH_CPP_TOP_P);
            assert_eq!(req["top_k"], SPEECH_CPP_TOP_K);
            assert_eq!(req["repetition_penalty"], SPEECH_CPP_REPETITION_PENALTY);
            assert_eq!(
                req["code_predictor_temperature"],
                SPEECH_CPP_CODE_PREDICTOR_TEMPERATURE
            );
            assert_eq!(req["code_predictor_top_p"], SPEECH_CPP_CODE_PREDICTOR_TOP_P);
            assert_eq!(req["code_predictor_top_k"], SPEECH_CPP_CODE_PREDICTOR_TOP_K);
            assert!(
                req.get("code_predictor_repetition_penalty").is_none(),
                "speech.cpp 不支持 code_predictor_repetition_penalty：{req}"
            );
            assert!(
                req.get("speed").is_none(),
                "Qwen3-TTS 不得传入 speed 字段：{req}"
            );
            assert!(
                req.get("instructions").is_none(),
                "空说话指令不发送（0.6B 拒收非空指令）：{req}"
            );
            let id = req["id"].as_str().unwrap();
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "progress", "id": id, "done": 0.5})
            )
            .unwrap();
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "chunk", "id": id, "seq": 0, "pcm": encode_samples(&[100, -200])})
            )
            .unwrap();
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "chunk", "id": id, "seq": 1, "pcm": encode_samples(&[300])})
            )
            .unwrap();
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "end", "id": id, "samples": 3, "stop": "complete"})
            )
            .unwrap();
        });

        let worker = SpeechCppWorker::from_streams(
            Box::new(client_in_r),
            Box::new(client_out_w),
            PathBuf::from("qwen3.gguf"),
        )
        .unwrap();
        assert!(worker.is_alive());

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tts = SpeechCppTts {
            worker: worker.clone(),
            voice: "vivian".into(),
            instructions: "  ".into(),
        };
        assert_eq!(
            tts.first_pause_min_chars(),
            crate::text::QWEN3_FIRST_PAUSE_MIN_CHARS
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        rt.block_on(tts.synthesize_stream("你好，我是 MOSS，工作台已就绪", tx))
            .unwrap();
        let mut received = Vec::new();
        while let Ok(chunk) = rx.try_recv() {
            assert_eq!(chunk.sample_rate, 24_000);
            received.extend(chunk.samples);
        }
        assert_eq!(received, vec![100, -200, 300]);
        server.join().unwrap();
    }

    #[test]
    fn worker_sends_speaking_instructions_for_qwen3_tts_1_7b() {
        let (client_in_r, mut server_out_w) = memory_pipe();
        let (mut server_in_r, client_out_w) = memory_pipe();

        let server = std::thread::spawn(move || {
            writeln!(server_out_w, "{}", json!({"type": "ready", "protocol": 4})).unwrap();
            let mut reader = BufReader::new(&mut server_in_r);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["voice"], "serena");
            assert_eq!(req["instructions"], "请用比平时稍慢的语速说话。");
            assert!(req.get("speed").is_none(), "仍不发送 speed：{req}");
            let id = req["id"].as_str().unwrap();
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "chunk", "id": id, "seq": 0, "pcm": encode_samples(&[7])})
            )
            .unwrap();
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "end", "id": id, "samples": 1, "stop": "complete"})
            )
            .unwrap();
        });

        let worker = SpeechCppWorker::from_streams(
            Box::new(client_in_r),
            Box::new(client_out_w),
            PathBuf::from("qwen3-1.7b.gguf"),
        )
        .unwrap();
        let tts = SpeechCppTts {
            worker,
            voice: "serena".into(),
            instructions: "请用比平时稍慢的语速说话。".into(),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let pcm = rt.block_on(tts.synthesize("慢一点")).unwrap();
        assert_eq!(pcm.samples, vec![7]);
        server.join().unwrap();
    }

    #[test]
    fn infer_speech_language_locks_text_script_without_breaking_cross_lingual_voices() {
        assert_eq!(
            infer_speech_language("你好，我是 MOSS，木板放好跟我说一声。", "serena"),
            "zh"
        );
        assert_eq!(
            infer_speech_language("三毫米椴木刻字把握较大，主要留意别切不透。", "dylan"),
            "zh",
            "方言声线传 zh 时 speech.cpp 自动保留北京/四川方言"
        );
        assert_eq!(
            infer_speech_language("外语声线在对话里说中文也要按中文发音", "ryan"),
            "zh"
        );
        assert_eq!(
            infer_speech_language("卡尔・蔡司镜片不能直接用二氧化碳激光切", "vivian"),
            "zh",
            "中译名间隔号不得误判为日文假名"
        );
        assert_eq!(
            infer_speech_language("Hi, I'm MOSS. Put your board down.", "ryan"),
            "en"
        );
        assert_eq!(
            infer_speech_language("明日の東京は晴れです。", "ono_anna"),
            "ja"
        );
        assert_eq!(
            infer_speech_language("안녕하세요, 준비되었습니다.", "sohee"),
            "ko"
        );
        assert_eq!(infer_speech_language("120", "vivian"), "zh");
        // 中文里夹颜文字或日文品牌名：中文音色仍按中文读，日文音色照常判日语
        assert_eq!(
            infer_speech_language("好的，已经准备好了(^_^)ノ", "vivian"),
            "zh"
        );
        assert_eq!(
            infer_speech_language("这款ソニー相机的镜头不能直接切", "serena"),
            "zh"
        );
        assert_eq!(infer_speech_language("这款ソニー相机", "ono_anna"), "ja");
        assert_eq!(infer_speech_language("120", "aiden"), "en");

        // n183：5 个中文音色遇到单独成段的纯英文 / 字母数字也固定按 zh 读，避免整轮前后变腔；遇到日文假名与韩文谚文仍切 ja / ko
        for zh_voice in ["vivian", "serena", "uncle_fu", "dylan", "eric"] {
            assert_eq!(
                infer_speech_language("OK.", zh_voice),
                "zh",
                "{zh_voice} 读纯英文短段应保持 zh"
            );
            assert_eq!(
                infer_speech_language("Qwen3 model.", zh_voice),
                "zh",
                "{zh_voice} 读英文词组应保持 zh"
            );
            assert_eq!(
                infer_speech_language("明日の東京は晴れです。", zh_voice),
                "ja",
                "{zh_voice} 遇到日文假名仍判 ja"
            );
            assert_eq!(
                infer_speech_language("안녕하세요, 준비되었습니다.", zh_voice),
                "ko",
                "{zh_voice} 遇到韩文谚文仍判 ko"
            );
        }

        // 英文、日文、韩文与未知音色保持原有脚本推断规则
        for en_voice in ["ryan", "aiden"] {
            assert_eq!(infer_speech_language("OK.", en_voice), "en");
            assert_eq!(infer_speech_language("Qwen3 model.", en_voice), "en");
            assert_eq!(infer_speech_language("请确认木板位置。", en_voice), "zh");
        }
        for other_voice in ["ono_anna", "sohee", "unknown_custom"] {
            assert_eq!(infer_speech_language("Qwen3 model.", other_voice), "en");
            assert_eq!(infer_speech_language("请确认木板位置。", other_voice), "zh");
            assert_eq!(infer_speech_language("120", other_voice), "zh");
        }
    }

    #[test]
    fn n183_chinese_voice_worker_keeps_zh_language_across_english_and_chinese_segments() {
        let (client_in_r, mut server_out_w) = memory_pipe();
        let (mut server_in_r, client_out_w) = memory_pipe();

        let server = std::thread::spawn(move || {
            writeln!(server_out_w, "{}", json!({"type": "ready", "protocol": 4})).unwrap();
            let mut reader = BufReader::new(&mut server_in_r);
            for expected_text in ["OK.", "Qwen3 model.", "好的，参数已经记下了。"] {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(req["voice"], "uncle_fu");
                assert_eq!(req["text"], expected_text);
                assert_eq!(
                    req["language"], "zh",
                    "中文音色跨纯英文与中文分句必须全程保持 language=zh：{req}"
                );
                let id = req["id"].as_str().unwrap();
                writeln!(
                    server_out_w,
                    "{}",
                    json!({"type": "chunk", "id": id, "seq": 0, "pcm": encode_samples(&[42])})
                )
                .unwrap();
                writeln!(
                    server_out_w,
                    "{}",
                    json!({"type": "end", "id": id, "samples": 1, "stop": "complete"})
                )
                .unwrap();
            }
        });

        let worker = SpeechCppWorker::from_streams(
            Box::new(client_in_r),
            Box::new(client_out_w),
            PathBuf::from("qwen3-1.7b.gguf"),
        )
        .unwrap();
        let tts = SpeechCppTts {
            worker,
            voice: "uncle_fu".into(),
            instructions: String::new(),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for seg in ["OK.", "Qwen3 model.", "好的，参数已经记下了。"] {
            let pcm = rt.block_on(tts.synthesize(seg)).unwrap();
            assert_eq!(pcm.samples, vec![42]);
        }
        server.join().unwrap();
    }

    #[test]
    fn worker_cancels_and_drains_on_dropped_receiver_without_losing_alignment() {
        let (client_in_r, mut server_out_w) = memory_pipe();
        let (mut server_in_r, client_out_w) = memory_pipe();

        let server = std::thread::spawn(move || {
            writeln!(server_out_w, "{}", json!({"type": "ready", "protocol": 4})).unwrap();
            let mut reader = BufReader::new(&mut server_in_r);

            let mut line1 = String::new();
            reader.read_line(&mut line1).unwrap();
            let req1: Value = serde_json::from_str(&line1).unwrap();
            let id1 = req1["id"].as_str().unwrap().to_owned();
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "chunk", "id": id1, "seq": 0, "pcm": encode_samples(&[11, 22])})
            )
            .unwrap();

            // 客户端放弃接收后应收到 cancel，并回传 cancelled 后才能对齐下一句
            let mut line2 = String::new();
            reader.read_line(&mut line2).unwrap();
            let req2: Value = serde_json::from_str(&line2).unwrap();
            assert_eq!(req2["type"], "cancel");
            assert_eq!(req2["id"], id1);
            writeln!(server_out_w, "{}", json!({"type": "cancelled", "id": id1})).unwrap();

            let mut line3 = String::new();
            reader.read_line(&mut line3).unwrap();
            let req3: Value = serde_json::from_str(&line3).unwrap();
            assert_eq!(req3["type"], "synthesize");
            let id3 = req3["id"].as_str().unwrap().to_owned();
            writeln!(
                server_out_w,
                "{}",
                json!({"type": "chunk", "id": id3, "seq": 0, "pcm": encode_samples(&[777])})
            )
            .unwrap();
            writeln!(server_out_w, "{}", json!({"type": "end", "id": id3})).unwrap();
        });

        let worker = SpeechCppWorker::from_streams(
            Box::new(client_in_r),
            Box::new(client_out_w),
            PathBuf::from("qwen3.gguf"),
        )
        .unwrap();

        let (tx1, rx1) = tokio::sync::mpsc::unbounded_channel();
        drop(rx1);
        worker
            .synthesize_stream_blocking("被打断的句子", "vivian", "", tx1)
            .unwrap();

        let next = worker.synthesize_blocking("恢复下一句", "serena").unwrap();
        assert_eq!(
            next,
            Pcm {
                samples: vec![777],
                sample_rate: 24_000,
            }
        );
        server.join().unwrap();
    }

    #[test]
    fn worker_reports_fatal_handshake_and_synthesis_errors() {
        let (client_in_r, mut server_out_w) = memory_pipe();
        let (_server_in_r, client_out_w) = memory_pipe();
        writeln!(
            server_out_w,
            "{}",
            json!({"type": "fatal", "error": {"code": "model_file", "message": "bad gguf"}})
        )
        .unwrap();
        let err = SpeechCppWorker::from_streams(
            Box::new(client_in_r),
            Box::new(client_out_w),
            PathBuf::from("bad.gguf"),
        )
        .err()
        .expect("fatal handshake must error");
        assert!(err.message.contains("bad gguf"), "{}", err.message);

        let (client_in_r, mut server_out_w) = memory_pipe();
        let (mut server_in_r, client_out_w) = memory_pipe();
        let server = std::thread::spawn(move || {
            writeln!(server_out_w, "{}", json!({"type": "ready", "protocol": 4})).unwrap();
            let mut line = String::new();
            BufReader::new(&mut server_in_r)
                .read_line(&mut line)
                .unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            writeln!(
                server_out_w,
                "{}",
                json!({
                    "type": "error",
                    "id": req["id"],
                    "error": {"code": "out_of_range", "option": "voice", "message": "unknown voice"}
                })
            )
            .unwrap();
        });
        let worker = SpeechCppWorker::from_streams(
            Box::new(client_in_r),
            Box::new(client_out_w),
            PathBuf::from("qwen3.gguf"),
        )
        .unwrap();
        let err = worker.synthesize_blocking("hi", "invalid").unwrap_err();
        assert!(err.message.contains("unknown voice"), "{}", err.message);
        server.join().unwrap();
    }

    #[test]
    fn malformed_chunk_or_missing_id_kills_worker_and_clears_channel() {
        for bad_frame in [
            json!({"type": "chunk", "seq": 0}),
            json!({"type": "chunk", "id": "REQ_ID", "seq": 0}),
            json!({"type": "chunk", "id": "REQ_ID", "seq": 0, "pcm": "%%%"}),
        ] {
            let (client_in_r, mut server_out_w) = memory_pipe();
            let (mut server_in_r, client_out_w) = memory_pipe();
            let server = std::thread::spawn(move || {
                writeln!(server_out_w, "{}", json!({"type": "ready", "protocol": 4})).unwrap();
                let mut line = String::new();
                BufReader::new(&mut server_in_r)
                    .read_line(&mut line)
                    .unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                let mut frame = bad_frame;
                if frame.get("id").and_then(Value::as_str) == Some("REQ_ID") {
                    frame["id"] = req["id"].clone();
                }
                writeln!(server_out_w, "{frame}").unwrap();
            });
            let worker = SpeechCppWorker::from_streams(
                Box::new(client_in_r),
                Box::new(client_out_w),
                PathBuf::from("qwen3.gguf"),
            )
            .unwrap();
            assert!(worker.is_alive());
            let err = worker.synthesize_blocking("hi", "vivian").unwrap_err();
            assert!(!err.message.is_empty());
            assert!(!worker.is_alive(), "损坏协议帧必须结束 worker 并清空通道");
            let second_err = worker.synthesize_blocking("hi", "vivian").unwrap_err();
            assert!(
                second_err.message.contains("已停止") || second_err.message.contains("已退出"),
                "{}",
                second_err.message
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn device_candidates_adapt_to_igpu_dgpu_small_vram_and_unknown_memory() {
        let need = 3_000;
        let dual_gpu = "\
Vulkan0    igpu  Intel(R) RaptorLake-S Mobile Graphics Controller, 8.4 GB, 7.7 GB free
Vulkan1    gpu   NVIDIA GeForce RTX 4060 Laptop GPU, 8.3 GB, 7.5 GB free
CPU        cpu   13th Gen Intel(R) Core(TM) i7-13650HX, 16.8 GB, 5.4 GB free
";
        assert_eq!(
            speech_device_candidates(dual_gpu, need),
            vec!["Vulkan1"],
            "双显卡只把独显列为候选，核显交给 auto"
        );

        let multi_discrete = "\
Vulkan0    igpu  Intel(R) UHD Graphics, 16.0 GB, 15.0 GB free
Vulkan1    gpu   NVIDIA T600, 4.0 GB, 3.8 GB free
Vulkan2    gpu   NVIDIA GeForce RTX 4080, 16.0 GB, 15.2 GB free
";
        assert_eq!(
            speech_device_candidates(multi_discrete, need),
            vec!["Vulkan2", "Vulkan1"],
            "多张独显按剩余显存从大到小"
        );

        let small_vram = "\
Vulkan0    igpu  Intel(R) Iris Xe Graphics, 8.0 GB, 7.1 GB free
Vulkan1    gpu   NVIDIA GeForce MX450, 2.0 GB, 1.8 GB free
";
        assert!(
            speech_device_candidates(small_vram, need).is_empty(),
            "2 GB 小显存独显装不下时跳过，交给默认 auto"
        );

        let igpu_only = "\
Vulkan0    igpu  Intel(R) Iris Xe Graphics, 8.0 GB, 7.1 GB free
CPU        cpu   Intel Core i5, 16.0 GB, 10.0 GB free
";
        assert!(
            speech_device_candidates(igpu_only, need).is_empty(),
            "仅核显与 CPU 时不指定设备"
        );

        let unknown_free = "CUDA0      gpu   NVIDIA GeForce RTX 3060\n";
        assert_eq!(
            speech_device_candidates(unknown_free, need),
            vec!["CUDA0"],
            "剩余显存读不到时不猜，保留为候选（失败会自动换下一个）"
        );
        assert!(
            speech_device_candidates("", need).is_empty(),
            "旧版不支持 devices 时沿用 auto"
        );

        assert!(!devices_are_cpu_only(dual_gpu), "有独显不算只有 CPU");
        assert!(!devices_are_cpu_only(igpu_only), "有核显不算只有 CPU");
        assert!(
            devices_are_cpu_only("CPU        cpu   Intel Core i5, 16.0 GB, 10.0 GB free\n"),
            "只列出 CPU 时放宽超时"
        );
        assert!(!devices_are_cpu_only(""), "探测不到按未知处理，不放宽");

        assert_eq!(
            parse_speech_device_memory_mb("x, 8.3 GB, 7.5 GB free"),
            (Some(8499), Some(7680))
        );
        assert_eq!(
            parse_speech_device_memory_mb("NVIDIA RTX 3060"),
            (None, None)
        );

        let plan = DevicePlan::new(vec![Some("Vulkan1".into()), Some("Vulkan1".into())]);
        assert_eq!(plan.current().as_deref(), Some("Vulkan1"));
        assert!(plan.advance());
        assert_eq!(plan.current(), None, "最后一项恒为默认 auto");
        assert!(!plan.advance());
    }

    #[test]
    fn failed_preferred_device_falls_back_to_auto_and_respawn_keeps_working_device() {
        let devices_seen = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
        let plan = Arc::new(DevicePlan::new(vec![Some("Vulkan1".into())]));
        let plan_for_spawner = plan.clone();
        let seen = devices_seen.clone();
        let spawner: Arc<StreamSpawner> = Arc::new(move |_cancelled| {
            let device = plan_for_spawner.current();
            seen.lock().unwrap().push(device.clone());
            let (client_in_r, mut server_out_w) = memory_pipe();
            let (mut server_in_r, client_out_w) = memory_pipe();
            std::thread::spawn(move || {
                if device.is_some() {
                    // 独显驱动异常 / 显存不足：握手阶段直接 fatal
                    writeln!(
                        server_out_w,
                        "{}",
                        json!({"type": "fatal", "error": {"message": "vk::Device::allocateMemory: ErrorOutOfDeviceMemory"}})
                    )
                    .unwrap();
                    return;
                }
                writeln!(server_out_w, "{}", json!({"type": "ready", "protocol": 4})).unwrap();
                let mut reader = BufReader::new(&mut server_in_r);
                let mut line = String::new();
                let mut served = 0;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let _req: Value = serde_json::from_str(&line).unwrap();
                    served += 1;
                    if served == 1 {
                        // auto 下第 1 句后进程意外退出，触发自愈重启
                        drop(server_out_w);
                        return;
                    }
                }
            });
            Ok(SpawnedStreams {
                reader: Box::new(client_in_r),
                writer: Box::new(client_out_w),
                child: None,
                job: None,
                stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
            })
        });

        let worker = SpeechCppWorker::from_spawner_internal(
            PathBuf::from("qwen3-1.7b.gguf"),
            "Qwen3-TTS 合成程序",
            spawner,
            Some(plan.clone()),
            1,
            &|| false,
        )
        .expect("独显启动失败应自动退回默认 auto 并成功握手");
        assert!(worker.is_alive());
        assert_eq!(
            *devices_seen.lock().unwrap(),
            vec![Some("Vulkan1".to_owned()), None]
        );

        // auto 下进程退出后自愈重启：直接沿用已验证可用的 auto，不再先撞一次坏掉的独显
        assert!(worker.synthesize_blocking("第一句", "vivian").is_err());
        let _ = worker.synthesize_blocking("第二句", "vivian");
        assert_eq!(
            *devices_seen.lock().unwrap(),
            vec![Some("Vulkan1".to_owned()), None, None],
            "自愈重启沿用成功的设备"
        );
        worker.terminate();
    }

    #[test]
    fn startup_fails_only_after_every_device_including_auto_fails() {
        let attempts = Arc::new(AtomicU64::new(0));
        let plan = Arc::new(DevicePlan::new(vec![
            Some("Vulkan2".into()),
            Some("Vulkan1".into()),
        ]));
        let count = attempts.clone();
        let spawner: Arc<StreamSpawner> = Arc::new(move |_cancelled| {
            count.fetch_add(1, Ordering::SeqCst);
            let (client_in_r, mut server_out_w) = memory_pipe();
            let (_server_in_r, client_out_w) = memory_pipe();
            std::thread::spawn(move || {
                writeln!(
                    server_out_w,
                    "{}",
                    json!({"type": "fatal", "error": {"message": "model load failed"}})
                )
                .unwrap();
            });
            Ok(SpawnedStreams {
                reader: Box::new(client_in_r),
                writer: Box::new(client_out_w),
                child: None,
                job: None,
                stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
            })
        });
        let err = SpeechCppWorker::from_spawner_internal(
            PathBuf::from("qwen3-1.7b.gguf"),
            "Qwen3-TTS 合成程序",
            spawner,
            Some(plan),
            1,
            &|| false,
        )
        .err()
        .expect("全部设备都失败时才报错");
        assert!(err.message.contains("启动失败"), "{}", err.message);
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            3,
            "Vulkan2 → Vulkan1 → auto 各试一次"
        );
    }

    #[test]
    fn worker_auto_respawns_after_unexpected_exit_until_host_terminates() {
        let spawn_count = Arc::new(AtomicU64::new(0));
        let count_for_spawner = spawn_count.clone();

        let spawner: Arc<StreamSpawner> = Arc::new(move |_cancelled| {
            let turn = count_for_spawner.fetch_add(1, Ordering::SeqCst) + 1;
            let (client_in_r, mut server_out_w) = memory_pipe();
            let (mut server_in_r, client_out_w) = memory_pipe();
            std::thread::spawn(move || {
                writeln!(server_out_w, "{}", json!({"type": "ready", "protocol": 4})).unwrap();
                let mut reader = BufReader::new(&mut server_in_r);
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let req: Value = serde_json::from_str(&line).unwrap();
                    let id = req["id"].as_str().unwrap();
                    if turn == 1 {
                        // 第 1 代进程在请求中途崩溃退出（关闭 stdout）
                        drop(server_out_w);
                        return;
                    }
                    // 第 2 代自愈拉起的常驻进程正常流式返回音频并继续等待后续请求，直到宿主关闭 stdin
                    writeln!(
                        server_out_w,
                        "{}",
                        json!({"type": "chunk", "id": id, "seq": 0, "pcm": encode_samples(&[42, -42])})
                    )
                    .unwrap();
                    writeln!(
                        server_out_w,
                        "{}",
                        json!({"type": "end", "id": id, "samples": 2, "stop": "complete"})
                    )
                    .unwrap();
                }
            });
            Ok(SpawnedStreams {
                reader: Box::new(client_in_r),
                writer: Box::new(client_out_w),
                child: None,
                job: None,
                stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
            })
        });

        let worker = SpeechCppWorker::from_spawner_internal(
            PathBuf::from("qwen3-1.7b.gguf"),
            "Qwen3-TTS 合成程序",
            spawner,
            None,
            1,
            &|| false,
        )
        .unwrap();
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);

        // 第 1 次合成遭遇子进程退出报错，worker 标为未存活
        let first_err = worker.synthesize_blocking("第一句", "vivian").unwrap_err();
        assert!(
            first_err.message.contains("已退出"),
            "{}",
            first_err.message
        );
        assert!(!worker.is_alive());

        // 下一句合成自动拉起第 2 代 worker 恢复出声，不再整场会话永久失声
        let pcm = worker
            .synthesize_blocking("第二句恢复发声", "vivian")
            .expect("子进程意外退出后下一句应自动重启恢复");
        assert_eq!(pcm.samples, vec![42, -42]);
        assert_eq!(spawn_count.load(Ordering::SeqCst), 2);
        assert!(worker.is_alive());

        // 宿主主动调用 terminate() 停服后，严禁再次自动拉起子进程
        worker.terminate();
        assert!(!worker.is_alive());
        let after_term = worker
            .synthesize_blocking("停服后不得拉起", "vivian")
            .unwrap_err();
        assert!(
            after_term.message.contains("已退出"),
            "{}",
            after_term.message
        );
        assert_eq!(spawn_count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_requests_wait_for_respawn_ready_and_recover_after_queued_crash() {
        let spawn_count = Arc::new(AtomicU64::new(0));
        let count_for_spawner = spawn_count.clone();
        let (gen1_req_tx, gen1_req_rx) = channel::<()>();
        let gen1_req_tx = Arc::new(Mutex::new(Some(gen1_req_tx)));
        let (crash_gen1_tx, crash_gen1_rx) = channel::<()>();
        let crash_gen1_rx = Arc::new(Mutex::new(Some(crash_gen1_rx)));
        let (gen2_started_tx, gen2_started_rx) = channel::<()>();
        let gen2_started_tx = Arc::new(Mutex::new(Some(gen2_started_tx)));
        let (allow_gen2_ready_tx, allow_gen2_ready_rx) = channel::<()>();
        let allow_gen2_ready_rx = Arc::new(Mutex::new(Some(allow_gen2_ready_rx)));

        let spawner: Arc<StreamSpawner> = Arc::new(move |_cancelled| {
            let turn = count_for_spawner.fetch_add(1, Ordering::SeqCst) + 1;
            let (client_in_r, mut server_out_w) = memory_pipe();
            let (mut server_in_r, client_out_w) = memory_pipe();
            let gen1_req_tx = gen1_req_tx.clone();
            let crash_gen1_rx = crash_gen1_rx.clone();
            let gen2_started_tx = gen2_started_tx.clone();
            let allow_gen2_ready_rx = allow_gen2_ready_rx.clone();

            std::thread::spawn(move || {
                if turn == 2 {
                    if let Some(tx) = gen2_started_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = allow_gen2_ready_rx.lock().unwrap().take() {
                        let _ = rx.recv();
                    }
                }
                writeln!(server_out_w, "{}", json!({"type": "ready", "protocol": 4})).unwrap();
                let mut reader = BufReader::new(&mut server_in_r);
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let req: Value = serde_json::from_str(&line).unwrap();
                    let id = req["id"].as_str().unwrap().to_owned();
                    if turn == 1 {
                        if let Some(tx) = gen1_req_tx.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        if let Some(rx) = crash_gen1_rx.lock().unwrap().take() {
                            let _ = rx.recv();
                        }
                        drop(server_out_w);
                        return;
                    }
                    writeln!(
                        server_out_w,
                        "{}",
                        json!({"type": "chunk", "id": id, "seq": 0, "pcm": encode_samples(&[99])})
                    )
                    .unwrap();
                    writeln!(
                        server_out_w,
                        "{}",
                        json!({"type": "end", "id": id, "samples": 1, "stop": "complete"})
                    )
                    .unwrap();
                }
            });
            Ok(SpawnedStreams {
                reader: Box::new(client_in_r),
                writer: Box::new(client_out_w),
                child: None,
                job: None,
                stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
            })
        });

        let worker = SpeechCppWorker::from_spawner_internal(
            PathBuf::from("qwen3-1.7b.gguf"),
            "Qwen3-TTS 合成程序",
            spawner,
            None,
            1,
            &|| false,
        )
        .unwrap();

        // 句子 1 占用 io 锁，句子 2 排队阻塞在 io 锁外
        let w1 = worker.clone();
        let t1 = std::thread::spawn(move || w1.synthesize_blocking("句子一", "vivian"));
        gen1_req_rx.recv().unwrap();

        let w2 = worker.clone();
        let t2 = std::thread::spawn(move || w2.synthesize_blocking("排队句子二", "vivian"));
        std::thread::sleep(Duration::from_millis(20));
        crash_gen1_tx.send(()).unwrap();
        assert!(t1.join().unwrap().is_err(), "第 1 句因进程退出应报错");

        // 排队唤醒的句子 2 触发第 2 代重拉；在收到 ready 之前 is_alive() 必须保持 false，
        // 且此时并发进入的句子 3 必须等待重拉完成而非拿到空 io 直接报错
        gen2_started_rx.recv().unwrap();
        assert!(!worker.is_alive(), "重拉尚未收到 ready 前不得提前标为存活");
        let w3 = worker.clone();
        let t3 = std::thread::spawn(move || w3.synthesize_blocking("并发句子三", "vivian"));
        std::thread::sleep(Duration::from_millis(20));
        allow_gen2_ready_tx.send(()).unwrap();

        assert_eq!(t2.join().unwrap().unwrap().samples, vec![99]);
        assert_eq!(t3.join().unwrap().unwrap().samples, vec![99]);
        assert_eq!(spawn_count.load(Ordering::SeqCst), 2);
        worker.terminate();
    }
}

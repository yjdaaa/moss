//! 本机声音克隆的硬件建议与受管 IndexTTS。外部自建服务从不经由本模块启动。

use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    audio_cpp,
    laya_env::{SetupHost, SystemHost, parse_driver_cuda, run_python_command},
    managed_gpt_sovits::{self, Backend, CudaVerdict, GptSovitsVariant},
    managed_python::{self, fetch_from_any},
    onejev,
};

pub use crate::managed_python::DownloadMirrors;

const GIB: u64 = 1 << 30;
const INDEX_MIN_RAM: u64 = 12 * GIB;
const INDEX_INSTALL_SPACE: u64 = 24 * GIB;
const NATIVE_MIN_RAM: u64 = 5 * GIB;
const NATIVE_INSTALL_SPACE: u64 = 7 * GIB;
const INDEX_COMMIT: &str = "d9e41aac89fd00b3d71497fddb287b7f24613712";
const INDEX_REVISION: &str = "c39ce5ba981572cb187443877ff559dfb246ce63";
const INDEX_SOURCE_HASH: &str = "38ad78b770c1f09dd2028347713f2137d818aca2658ac4be6fccc000af3ba4f3";
const INDEX_SOURCE_SIZE: u64 = 35_764_973;
struct ModelRepo {
    repo: &'static str,
    revision: &'static str,
    folder: &'static str,
    files: &'static [(&'static str, u64)],
}

const INDEX_WEIGHTS: &[ModelRepo] = &[
    ModelRepo {
        repo: "IndexTeam/IndexTTS-2.5",
        revision: INDEX_REVISION,
        folder: "checkpoints",
        files: &[
            ("LICENSE", 10553),
            ("config.yaml", 2860),
            ("codec.pth", 607290935),
            ("gpt.pth", 3259599833),
            ("s2mel.pth", 414908601),
            ("feat1.pt", 57170),
            ("feat2.pt", 374866),
            ("wav2vec2bert_stats.pt", 9343),
            ("multilingual_zh_ja_yue_char_del.tiktoken", 907395),
        ],
    },
    ModelRepo {
        repo: "facebook/w2v-bert-2.0",
        revision: "da985ba0987f70aaeb84a80f2851cfac8c697a7b",
        folder: "checkpoints/hf_cache/w2v-bert-2.0",
        files: &[
            ("config.json", 1874),
            ("model.safetensors", 2322063736),
            ("preprocessor_config.json", 275),
        ],
    },
    ModelRepo {
        repo: "nvidia/bigvgan_v2_22khz_80band_256x",
        revision: "633ff708ed5b74903e86ff1298cf4a98e921c513",
        folder: "checkpoints/hf_cache/bigvgan",
        files: &[("config.json", 1405), ("bigvgan_generator.pt", 449228171)],
    },
    ModelRepo {
        repo: "funasr/campplus",
        revision: "e4b6ede7ce16997aff4ae69fbca1f0175e2afede",
        folder: "checkpoints/hf_cache",
        files: &[("campplus_cn_common.bin", 28036335)],
    },
];

// Hub SDK 以相同 local_dir 续传已保存的分片。只重试传输中断。
const DOWNLOAD_WEIGHTS: &str = r#"
import json
from pathlib import Path
import sys
import time
from huggingface_hub import hf_hub_download
from huggingface_hub.errors import LocalEntryNotFoundError
from requests.exceptions import ChunkedEncodingError, ConnectionError, Timeout
repo, revision, folder, files = sys.argv[1:]
transient = (ChunkedEncodingError, ConnectionError, Timeout)
for name, size in json.loads(files):
    for attempt in range(4):
        target = Path(folder) / name
        force = target.is_file() and target.stat().st_size != size
        try:
            result = hf_hub_download(repo, name, revision=revision, local_dir=folder, force_download=force)
        except LocalEntryNotFoundError as error:
            if attempt == 3 or not isinstance(error.__cause__, transient):
                raise
        except transient:
            if attempt == 3:
                raise
        else:
            if Path(result).stat().st_size == size:
                break
            if attempt == 3:
                raise OSError(f'{name} size mismatch')
        time.sleep(2 ** attempt)
"#;

/// [`DOWNLOAD_WEIGHTS`] 按 `[文件名, 字节数]` 逐项校验大小，两边格式必须一致。
fn weight_file_list(model: &ModelRepo) -> Result<String, String> {
    serde_json::to_string(model.files).map_err(|e| e.to_string())
}

fn weights_present(source: &Path, model: &ModelRepo) -> bool {
    let folder = source.join(model.folder);
    model.files.iter().all(|(name, size)| {
        folder
            .join(name)
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() == *size)
    })
}

/// 已下载的权重字节数：完整的目标文件，加上 Hub SDK 在各目录 `.cache/huggingface/download` 里的未完成分片。
fn weights_downloaded(source: &Path) -> u64 {
    INDEX_WEIGHTS
        .iter()
        .map(|model| {
            let folder = source.join(model.folder);
            let complete: u64 = model
                .files
                .iter()
                .filter(|(name, size)| {
                    folder
                        .join(name)
                        .metadata()
                        .is_ok_and(|meta| meta.is_file() && meta.len() == *size)
                })
                .map(|(_, size)| size)
                .sum();
            complete + partial_bytes(&folder.join(".cache").join("huggingface").join("download"))
        })
        .sum()
}

fn partial_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => partial_bytes(&path),
                Ok(kind)
                    if kind.is_file()
                        && path.extension().is_some_and(|ext| ext == "incomplete") =>
                {
                    entry.metadata().map(|meta| meta.len()).unwrap_or(0)
                }
                _ => 0,
            }
        })
        .sum()
}

fn weights_total() -> u64 {
    INDEX_WEIGHTS
        .iter()
        .flat_map(|model| model.files.iter())
        .map(|(_, size)| size)
        .sum()
}

pub(crate) fn weights_progress_text(done: u64, total: u64) -> String {
    let done = done.min(total);
    format!(
        "下载模型权重（{} / {}，{}%）",
        moss_process::sysmem::gib_text(done),
        moss_process::sysmem::gib_text(total),
        done * 100 / total.max(1)
    )
}

/// 安装工具输出的最后一行，截短后作为阶段说明。
pub(crate) fn stage_with_line(stage: &str, line: &str) -> Option<String> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let short: String = line.chars().take(72).collect();
    Some(format!("{stage}：{}", crate::redact::redact_line(&short)))
}

/// IndexTTS 加载时的内存估算：权重本体加约 2 GB 的 Python、PyTorch 与 CUDA 上下文。
/// IndexTTS 2.5 加载需要的内存估算。
pub fn index_memory_need() -> u64 {
    weights_total() + 2 * GIB
}

/// 本机当前可用内存；读不到为 `None`。
pub fn available_memory_bytes() -> Option<u64> {
    moss_process::sysmem::system_memory().and_then(|m| m.available_bytes)
}

/// 已经有另一个受管模型进程在跑时，再起一个（试听 v5 时对话还占着 v2ProPlus 或 IndexTTS）
/// 要多占 5～6 GiB，而 `memory_fit` 只比较物理内存总量，挡不住这种情况：
/// 这里要求新进程需要的内存装得进当前可用内存，装不下就说明怎么办，而不是把电脑拖进换页。
/// 读不到可用内存时按未知处理、不拦截（与 `memory_fit` 一致）。
pub fn second_worker_check(
    other_alive: bool,
    label: &str,
    need_bytes: u64,
    available_bytes: Option<u64>,
) -> Result<(), String> {
    use moss_process::sysmem::gib_text;
    match available_bytes {
        Some(available) if other_alive && available < need_bytes => Err(format!(
            "已有另一个本机声音克隆在运行，再启动 {label} 约需 {} 内存，现在只剩 {} 可用。请先停止正在使用的声音克隆（在「语音合成」里改用别的来源）再试听",
            gib_text(need_bytes),
            gib_text(available)
        )),
        _ => Ok(()),
    }
}

const INDEX_LOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// 受管 IndexTTS 已成功合成过至少一次后的单句首块音频超时：
/// 算子与参考音特征均已就绪，正常首响为数秒；若桥接中途卡住，在 25 秒内报错或走备用合成，不再每句傻等 60～90 秒。
pub const STEADY_AUDIO_TIMEOUT: Duration = Duration::from_secs(25);

/// 受管 IndexTTS 首句音频等待上限：桥接不在写 `ready` 前跑预热句，首次推理需做参考录音特征提取与 CUDA/CPU 算子初始化，
/// 物理内存吃紧触发换页时更慢，放宽至 60～90 秒（常规自建客户端默认 15 秒不够）。
pub fn first_audio_timeout() -> Duration {
    audio_timeout_for(false, moss_process::sysmem::memory_fit(index_memory_need()))
}

pub(crate) fn audio_timeout_for(
    synthesized_once: bool,
    fit: moss_process::sysmem::MemoryFit,
) -> Duration {
    if synthesized_once {
        return STEADY_AUDIO_TIMEOUT;
    }
    match fit {
        moss_process::sysmem::MemoryFit::Tight { .. } => Duration::from_secs(90),
        _ => Duration::from_secs(60),
    }
}

/// 按本机内存决定加载等待时间。装不下时直接说明原因，由宿主改用备用合成。
fn index_load_budget(
    fit: moss_process::sysmem::MemoryFit,
) -> Result<(Duration, Option<String>), String> {
    use moss_process::sysmem::{MemoryFit, gib_text};
    match fit {
        MemoryFit::TooSmall {
            total_bytes,
            need_bytes,
        } => Err(format!(
            "这台电脑内存 {} 装不下 IndexTTS 2.5（约需 {}），请在「本机声音克隆」改用 Qwen3-TTS",
            gib_text(total_bytes),
            gib_text(need_bytes)
        )),
        MemoryFit::Tight {
            available_bytes,
            need_bytes,
        } => Ok((
            INDEX_LOAD_TIMEOUT * fit.timeout_factor(),
            Some(format!(
                "本机可用内存偏少（{} / 约需 {}），加载可能较慢，已放宽等待时间",
                gib_text(available_bytes),
                gib_text(need_bytes)
            )),
        )),
        MemoryFit::Fits => Ok((INDEX_LOAD_TIMEOUT, None)),
    }
}

const BRIDGE: &[u8] = include_bytes!("../../../scripts/voice-bridge/indextts_server.py");
pub const SAMPLE_WAV: &[u8] = include_bytes!("../../../scripts/voice-bridge/voices/xiaoxiao.wav");
pub const SAMPLE_TRANSCRIPT: &str = "你好，我是小智，木板放好之后随时跟我说一声。";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    IndexTts,
    Qwen,
    /// 受管 GPT-SoVITS v2ProPlus（默认版本，CPU 也能用）。
    GptSovits,
    /// 受管 GPT-SoVITS v5（音色更像，参考录音必须 3～10 秒并带原话）。
    GptSovitsV5,
}

impl Engine {
    /// 受管 GPT-SoVITS 的模型版本；其他引擎为 `None`。
    pub fn gpt_sovits_variant(self) -> Option<GptSovitsVariant> {
        match self {
            Self::GptSovits => Some(GptSovitsVariant::V2ProPlus),
            Self::GptSovitsV5 => Some(GptSovitsVariant::V5),
            Self::IndexTts | Self::Qwen => None,
        }
    }

    pub fn from_variant(variant: GptSovitsVariant) -> Self {
        match variant {
            GptSovitsVariant::V2ProPlus => Self::GptSovits,
            GptSovitsVariant::V5 => Self::GptSovitsV5,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub engine: Engine,
    pub backend: String,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestedCloneStatus {
    pub engine: Engine,
    pub generation_ok: bool,
    pub warm: bool,
}

#[derive(Debug, Serialize)]
pub struct Recommendation {
    pub candidates: Vec<Candidate>,
    pub ram_gib: Option<u64>,
    pub index_free_disk_gib: Option<u64>,
    pub qwen_free_disk_gib: Option<u64>,
    pub index_note: String,
    pub qwen_note: String,
    /// IndexTTS 不可选时的原因分类，供前端给出对应的处理入口；可选时为 `None`。
    /// 取值：`platform` / `no_nvidia` / `gpu_unreadable` / `update_driver` / `unsupported_gpu` / `free_vram` / `memory` / `disk`。
    /// 只有 `update_driver`（驱动已装但 CUDA 版本太低）才引导去下载驱动。
    pub index_fix: Option<&'static str>,
    /// 受管 GPT-SoVITS v2ProPlus 的说明：可用时写明用 GPU 还是 CPU，不可用时写明缺什么。
    pub gpt_sovits_note: String,
    /// v2ProPlus 完全不可选的原因：`platform` / `memory` / `disk`；可选（含 CPU）时为 `None`。
    pub gpt_sovits_fix: Option<&'static str>,
    /// 没用 GPU 加速的原因：`no_nvidia` / `gpu_unreadable` / `update_driver` / `unsupported_gpu` / `free_vram`；
    /// 用了 GPU 或本机没有 GPU 方案（macOS）时为 `None`。
    pub gpt_sovits_gpu_fix: Option<&'static str>,
    pub gpt_sovits_v5_note: String,
    pub gpt_sovits_v5_fix: Option<&'static str>,
    pub gpt_sovits_v5_gpu_fix: Option<&'static str>,
    /// 两个 GPT-SoVITS 版本的下载量、磁盘占用与准备状态（体积为估算）。
    pub gpt_sovits_variants: Vec<GptSovitsInfo>,
    /// 当前内存里有效待启用的试听状态（不返回一次性回执字符串本身）。
    pub tested: Option<TestedCloneStatus>,
    /// 当前已启用且未被 Colab 接管的受管克隆引擎。
    pub active_engine: Option<Engine>,
}

/// 受管 GPT-SoVITS 单个版本的概况，供前端在准备前展示体积与状态。
#[derive(Debug, PartialEq, Serialize)]
pub struct GptSovitsInfo {
    pub engine: Engine,
    pub label: &'static str,
    /// 本机会用的后端（`cuda` / `cpu`）；不可选时为 `None`。
    pub backend: Option<&'static str>,
    /// 需要下载的数据量（MB，权重与源码文件大小之和，准确值）。
    pub download_mb: u64,
    /// 准备完成后在磁盘上的占用（GB，估算）。
    pub install_gb: u64,
    pub prepared: bool,
    /// 两个版本共用一个 Python 环境，已按 CPU 准备好、但现在显卡达标时为 `true`：
    /// 前端据此给「改用显卡重新准备」（`prepare` 传 `switch_backend: "cuda"`，由宿主按当前判定再校验）。
    pub cuda_switch_available: bool,
    /// 参考录音必须带原话（v5）。
    pub needs_prompt_text: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NvidiaGpu {
    pub(crate) uuid: String,
    pub(crate) compute: (u16, u16),
    pub(crate) total_mib: u64,
    pub(crate) free_mib: u64,
}

fn parse_compute(raw: &str) -> Option<(u16, u16)> {
    let (major, minor) = raw.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn parse_gpus(stdout: &str) -> Vec<NvidiaGpu> {
    stdout
        .lines()
        .filter_map(|line| {
            let [uuid, compute, total, free] = line
                .split(',')
                .map(str::trim)
                .collect::<Vec<_>>()
                .try_into()
                .ok()?;
            let uuid: &str = uuid;
            if !uuid.starts_with("GPU-")
                || !uuid.bytes().all(|b| {
                    b.is_ascii_hexdigit() || b == b'-' || b == b'G' || b == b'P' || b == b'U'
                })
            {
                return None;
            }
            Some(NvidiaGpu {
                uuid: uuid.to_owned(),
                compute: parse_compute(compute)?,
                total_mib: total.parse().ok()?,
                free_mib: free.parse().ok()?,
            })
        })
        .collect()
}

fn index_gpu(gpus: &[NvidiaGpu], driver: Option<(u32, u32)>) -> Option<&NvidiaGpu> {
    if driver? < (12, 8) {
        return None;
    }
    // CUDA 12.8 版 PyTorch 与 v2.5 BF16 的交集。8 GB 显卡可能报告略少于 8192 MiB。
    gpus.iter()
        .filter(|gpu| {
            (8..=12).contains(&gpu.compute.0) && gpu.total_mib >= 7600 && gpu.free_mib >= 5400
        })
        .max_by_key(|gpu| gpu.free_mib)
}

/// IndexTTS 对本机 NVIDIA 显卡的判定，能说清具体差在哪一项。
#[derive(Debug, PartialEq, Eq)]
enum GpuVerdict {
    Eligible,
    /// 没有 `nvidia-smi` 或驱动读不出 CUDA 版本：多半是没有 NVIDIA 显卡的电脑，不引导去下载驱动。
    NoNvidia,
    /// 驱动版本读到了，但没读到显卡列表（无输出或型号信息是 `[N/A]`）。
    NoGpuList,
    OldDriver((u32, u32)),
    /// 显卡都不满足显存或 BF16 要求；记录显存最大的一块。
    Unsupported {
        total_mib: u64,
        compute: (u16, u16),
    },
    /// 有符合要求的显卡，但空闲显存不够；记录空闲最多的一块。
    LowFreeVram {
        free_mib: u64,
    },
}

impl GpuVerdict {
    fn fix(&self) -> Option<&'static str> {
        match self {
            Self::Eligible => None,
            Self::NoNvidia => Some("no_nvidia"),
            Self::NoGpuList => Some("gpu_unreadable"),
            Self::OldDriver(_) => Some("update_driver"),
            Self::Unsupported { .. } => Some("unsupported_gpu"),
            Self::LowFreeVram { .. } => Some("free_vram"),
        }
    }

    fn note(&self) -> String {
        match self {
            Self::Eligible => String::new(),
            Self::NoNvidia => "没有检测到 NVIDIA 显卡或驱动（找不到 nvidia-smi）。IndexTTS 需要 RTX 30 系及以上的 NVIDIA 显卡；如果电脑有这样的显卡，请先安装 NVIDIA 官方显卡驱动".into(),
            Self::NoGpuList => "NVIDIA 驱动已安装，但没能读到显卡信息（nvidia-smi 没有返回显卡列表）。可以点「重新检测」，仍不行时更新 NVIDIA 驱动".into(),
            Self::OldDriver((major, minor)) => format!(
                "显卡驱动支持的 CUDA 为 {major}.{minor}，IndexTTS 需要 12.8 以上，请更新 NVIDIA 显卡驱动"
            ),
            Self::Unsupported { total_mib, compute } => {
                let gb = (*total_mib as f64 / 1024.0).round();
                let problem = match compute.0 {
                    8..=12 => format!("这块显卡显存只有 {gb} GB"),
                    0..8 => format!("这块显卡不支持 BF16（显存 {gb} GB）"),
                    _ => format!("这块显卡的架构还不在 IndexTTS 已验证范围内（显存 {gb} GB）"),
                };
                format!("{problem}，IndexTTS 需要 RTX 30 系及以上、约 8 GB 显存的 NVIDIA 显卡")
            }
            Self::LowFreeVram { free_mib } => format!(
                "显卡空闲显存只有 {:.1} GB，IndexTTS 需要约 5.3 GB，可能被游戏或其他 AI 程序占用",
                *free_mib as f64 / 1024.0
            ),
        }
    }
}

/// 已在运行的 IndexTTS 进程自己占着显存，不再按空闲显存判断。
fn index_verdict(gpus: &[NvidiaGpu], driver: Option<(u32, u32)>, running: bool) -> GpuVerdict {
    if running {
        return GpuVerdict::Eligible;
    }
    let Some(driver) = driver else {
        return GpuVerdict::NoNvidia;
    };
    if driver < (12, 8) {
        return GpuVerdict::OldDriver(driver);
    }
    if gpus.is_empty() {
        return GpuVerdict::NoGpuList;
    }
    if index_gpu(gpus, Some(driver)).is_some() {
        return GpuVerdict::Eligible;
    }
    let capable = |gpu: &&NvidiaGpu| (8..=12).contains(&gpu.compute.0) && gpu.total_mib >= 7600;
    if let Some(gpu) = gpus.iter().filter(capable).max_by_key(|gpu| gpu.free_mib) {
        return GpuVerdict::LowFreeVram {
            free_mib: gpu.free_mib,
        };
    }
    match gpus.iter().max_by_key(|gpu| gpu.total_mib) {
        Some(gpu) => GpuVerdict::Unsupported {
            total_mib: gpu.total_mib,
            compute: gpu.compute,
        },
        None => GpuVerdict::NoGpuList,
    }
}

const NVIDIA_PROBE_CACHE_TTL: Duration = Duration::from_secs(30);

struct NvidiaProbeCacheEntry {
    captured_at: Instant,
    gpus: Vec<NvidiaGpu>,
    driver: Option<(u32, u32)>,
}

static NVIDIA_PROBE_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<NvidiaProbeCacheEntry>>> =
    std::sync::OnceLock::new();

fn probe_nvidia_cached_with(
    cache: &std::sync::Mutex<Option<NvidiaProbeCacheEntry>>,
    now: Instant,
    cancel: &AtomicBool,
    probe_fn: impl FnOnce() -> (Vec<NvidiaGpu>, Option<(u32, u32)>),
) -> (Vec<NvidiaGpu>, Option<(u32, u32)>) {
    if cancel.load(Ordering::Acquire) {
        return (Vec::new(), None);
    }
    if let Some(entry) = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        && now.saturating_duration_since(entry.captured_at) < NVIDIA_PROBE_CACHE_TTL
    {
        return (entry.gpus.clone(), entry.driver);
    }
    let (gpus, driver) = probe_fn();
    if !cancel.load(Ordering::Acquire) {
        *cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(NvidiaProbeCacheEntry {
            captured_at: now,
            gpus: gpus.clone(),
            driver,
        });
    }
    (gpus, driver)
}

pub(crate) fn probe_nvidia(cancel: &AtomicBool) -> (Vec<NvidiaGpu>, Option<(u32, u32)>) {
    let cache = NVIDIA_PROBE_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    probe_nvidia_cached_with(cache, Instant::now(), cancel, || {
        let host = SystemHost;
        let Some(smi) = host.nvidia_smi() else {
            return (Vec::new(), None);
        };
        let run = |args: &[String]| {
            host.run(
                &smi,
                args,
                cancel,
                Some(Duration::from_secs(4)),
                &mut |_| {},
            )
            .ok()
        };
        let driver = run(&[]).as_deref().and_then(parse_driver_cuda);
        if driver.is_none() {
            return (Vec::new(), None);
        }
        let gpus = run(&[
            "--query-gpu=uuid,compute_cap,memory.total,memory.free".into(),
            "--format=csv,noheader,nounits".into(),
        ])
        .map(|out| parse_gpus(&out))
        .unwrap_or_default();
        (gpus, driver)
    })
}

struct Environment<'a> {
    gpt_platform: bool,
    /// 按 [`GptSovitsVariant::ALL`] 的顺序。
    gpt_cuda: [CudaVerdict; 2],
    gpt_prepared: [Option<Backend>; 2],
    index_platform: bool,
    index_gpu: GpuVerdict,
    native_backend: Option<&'a str>,
    ram: Option<u64>,
    index_disk: Option<u64>,
    qwen_disk: Option<u64>,
    native_runtime_installed: bool,
    index_installed: bool,
    native_installed: bool,
}

fn recommend(env: Environment<'_>) -> Recommendation {
    let Environment {
        gpt_platform,
        gpt_cuda,
        gpt_prepared,
        index_platform,
        index_gpu,
        native_backend,
        ram,
        index_disk,
        qwen_disk,
        native_runtime_installed,
        index_installed,
        native_installed,
    } = env;
    let mut candidates = Vec::new();
    let (index_note, index_fix) = if !index_platform {
        (
            "受管 IndexTTS 需要 64 位 Windows 或 Linux 和 NVIDIA CUDA".to_owned(),
            Some("platform"),
        )
    } else if index_gpu != GpuVerdict::Eligible {
        (index_gpu.note(), index_gpu.fix())
    } else if let Some(bytes) = ram.filter(|bytes| *bytes < INDEX_MIN_RAM) {
        (
            format!(
                "本机内存 {}，IndexTTS 建议至少 12 GB 物理内存",
                moss_process::sysmem::gib_text(bytes)
            ),
            Some("memory"),
        )
    } else if let Some(bytes) =
        index_disk.filter(|bytes| !index_installed && *bytes < INDEX_INSTALL_SPACE)
    {
        (
            format!(
                "磁盘剩余 {}，首次准备 IndexTTS 建议预留 24 GB 磁盘空间",
                moss_process::sysmem::gib_text(bytes)
            ),
            Some("disk"),
        )
    } else {
        let reason = "已检测到满足 IndexTTS 建议条件的 NVIDIA 显卡";
        candidates.push(Candidate {
            engine: Engine::IndexTts,
            backend: "cuda".into(),
            reason,
        });
        (reason.to_owned(), None)
    };
    let qwen_note = if let Some(backend) = native_backend {
        if ram.is_some_and(|bytes| bytes < NATIVE_MIN_RAM) {
            "Qwen3-TTS 克隆需要至少 5 GB 物理内存".to_owned()
        } else if !native_installed && qwen_disk.is_some_and(|bytes| bytes < NATIVE_INSTALL_SPACE) {
            "首次准备 Qwen3-TTS 克隆建议预留 7 GB 磁盘空间".to_owned()
        } else if !native_runtime_installed && qwen_disk.is_some_and(|bytes| bytes < GIB / 2) {
            "准备 Qwen3-TTS 推理组件需要约 500 MB 磁盘空间".to_owned()
        } else {
            let reason = match backend {
                "metal" => "可尝试 Metal 加速",
                "vulkan" => "已检测到 Vulkan，准备时会检查显卡和可用显存",
                "cuda" => "已检测到 CUDA 推理组件，准备时会检查显卡和可用显存",
                _ => "可使用 CPU，合成可能较慢",
            };
            candidates.push(Candidate {
                engine: Engine::Qwen,
                backend: backend.into(),
                reason,
            });
            reason.to_owned()
        }
    } else {
        "当前系统和架构没有可自动下载的 Qwen3-TTS 克隆组件".to_owned()
    };
    // 两个版本共用一个 Python 环境（torch 只有一个后端）：任何一个版本已准备好，另一个就沿用同一后端，
    // 不能各按各的显卡判定，否则准备第二个会把环境换成另一种 torch，第一个的标记随之失效
    let env_backend = gpt_prepared.iter().flatten().next().copied();
    let gpt = GptSovitsVariant::ALL
        .into_iter()
        .zip(gpt_cuda)
        .zip(gpt_prepared)
        .map(|((variant, cuda), prepared)| {
            gpt_sovits_option(
                variant,
                gpt_platform,
                &cuda,
                prepared,
                env_backend,
                ram,
                index_disk,
            )
        })
        .collect::<Vec<_>>();
    let mut infos = Vec::new();
    let mut notes = Vec::new();
    for option in gpt {
        if let Some(candidate) = option.candidate {
            candidates.push(candidate);
        }
        infos.push(option.info);
        notes.push((option.note, option.fix, option.gpu_fix));
    }
    let [
        (gpt_sovits_note, gpt_sovits_fix, gpt_sovits_gpu_fix),
        (gpt_sovits_v5_note, gpt_sovits_v5_fix, gpt_sovits_v5_gpu_fix),
    ]: [_; 2] = notes
        .try_into()
        .unwrap_or_else(|_| unreachable!("固定两个版本"));
    Recommendation {
        candidates,
        ram_gib: ram.map(|n| n / GIB),
        index_free_disk_gib: index_disk.map(|n| n / GIB),
        qwen_free_disk_gib: qwen_disk.map(|n| n / GIB),
        index_note,
        qwen_note,
        index_fix,
        gpt_sovits_note,
        gpt_sovits_fix,
        gpt_sovits_gpu_fix,
        gpt_sovits_v5_note,
        gpt_sovits_v5_fix,
        gpt_sovits_v5_gpu_fix,
        gpt_sovits_variants: infos,
        tested: None,
        active_engine: None,
    }
}

struct GptOption {
    candidate: Option<Candidate>,
    note: String,
    fix: Option<&'static str>,
    gpu_fix: Option<&'static str>,
    info: GptSovitsInfo,
}

/// 受管 GPT-SoVITS 单个版本的可选性：平台、内存、磁盘三道门槛，通过后按显卡判定选 CUDA 或 CPU。
/// 内存与磁盘门槛是估算值（见 `managed_gpt_sovits`），已准备好的版本不再查磁盘。
/// `env_backend`：共用环境已按这个后端准备好（任一版本已准备好时有值），本版本沿用它。
fn gpt_sovits_option(
    variant: GptSovitsVariant,
    platform: bool,
    cuda: &CudaVerdict,
    prepared: Option<Backend>,
    env_backend: Option<Backend>,
    ram: Option<u64>,
    disk: Option<u64>,
) -> GptOption {
    let engine = Engine::from_variant(variant);
    let eligible = matches!(cuda, CudaVerdict::Eligible { .. });
    let planned = prepared.or(env_backend).unwrap_or(if eligible {
        Backend::Cuda
    } else {
        Backend::Cpu
    });
    // 改用显卡要重新下载 CUDA 版 torch（数 GB），磁盘不够时不给这个入口
    let cuda_switch_available = env_backend == Some(Backend::Cpu)
        && eligible
        && disk.is_none_or(|bytes| bytes >= managed_gpt_sovits::cuda_switch_bytes());
    let info = |backend: Option<Backend>| GptSovitsInfo {
        engine,
        label: variant.label(),
        backend: backend.map(Backend::as_str),
        download_mb: managed_gpt_sovits::download_bytes(variant) / 1_000_000,
        install_gb: managed_gpt_sovits::install_bytes(variant, planned).div_ceil(GIB),
        prepared: prepared.is_some(),
        cuda_switch_available: backend.is_some() && cuda_switch_available,
        needs_prompt_text: variant.needs_prompt_text(),
    };
    let blocked = |note: String, fix: &'static str| GptOption {
        candidate: None,
        note,
        fix: Some(fix),
        gpu_fix: None,
        info: info(None),
    };
    if !platform {
        return blocked(
            format!(
                "{} 需要 64 位 Windows / Linux 或 Apple 芯片 macOS",
                variant.label()
            ),
            "platform",
        );
    }
    let need_ram = variant.ram_need();
    if let Some(bytes) = ram.filter(|bytes| *bytes < need_ram) {
        return blocked(
            format!(
                "本机内存 {}，{} 估计需要至少 {} 物理内存",
                moss_process::sysmem::gib_text(bytes),
                variant.label(),
                moss_process::sysmem::gib_text(need_ram)
            ),
            "memory",
        );
    }
    let need_disk = managed_gpt_sovits::install_bytes(variant, planned);
    if prepared.is_none()
        && let Some(bytes) = disk.filter(|bytes| *bytes < need_disk)
    {
        return blocked(
            format!(
                "磁盘剩余 {}，首次准备 {} 估计需要预留 {} 磁盘空间",
                moss_process::sysmem::gib_text(bytes),
                variant.label(),
                moss_process::sysmem::gib_text(need_disk)
            ),
            "disk",
        );
    }
    let reason = match planned {
        Backend::Cuda if eligible => "已检测到可用的 NVIDIA 显卡，使用 CUDA 加速",
        Backend::Cuda => "沿用已准备好的显卡加速环境，显卡暂时不可用时自动退到 CPU",
        Backend::Cpu => "使用 CPU 合成，速度较慢",
    };
    let gpu_fix = if planned == Backend::Cpu {
        cuda.fix()
    } else {
        None
    };
    GptOption {
        candidate: Some(Candidate {
            engine,
            backend: planned.as_str().into(),
            reason,
        }),
        note: match planned {
            Backend::Cuda => cuda.note(),
            Backend::Cpu => match (prepared, cuda) {
                (Some(_), CudaVerdict::Eligible { .. }) => "使用 CPU 合成，速度较慢".to_owned(),
                _ => cuda.note(),
            },
        },
        fix: None,
        gpu_fix,
        info: info(Some(planned)),
    }
}

pub fn detect(
    models_root: &Path,
    native_root: &Path,
    native_installed: bool,
    index_running: bool,
    gpt_running: bool,
    cancel: &AtomicBool,
) -> Recommendation {
    let (gpus, driver) = probe_nvidia(cancel);
    let native = audio_cpp::detect_audiocpp_env(native_root);
    let native_backend = native["backend"]
        .as_str()
        .filter(|_| native["ready"] == true);
    let disk = |root: &Path| {
        root.ancestors()
            .find(|p| p.is_dir())
            .and_then(|path| fs4::available_space(path).ok())
    };
    let gpt_cuda = GptSovitsVariant::ALL.map(|variant| {
        if cfg!(target_os = "macos") {
            CudaVerdict::NotApplicable
        } else {
            managed_gpt_sovits::cuda_verdict(&gpus, driver, variant, gpt_running)
        }
    });
    recommend(Environment {
        gpt_platform: managed_gpt_sovits::platform_supported(),
        gpt_cuda,
        gpt_prepared: GptSovitsVariant::ALL
            .map(|variant| managed_gpt_sovits::prepared_backend(models_root, variant)),
        index_platform: cfg!(all(
            any(windows, target_os = "linux"),
            target_arch = "x86_64"
        )),
        index_gpu: index_verdict(&gpus, driver, index_running),
        native_backend,
        ram: moss_process::sysmem::system_memory().map(|m| m.total_bytes),
        index_disk: disk(models_root),
        qwen_disk: disk(native_root),
        index_installed: is_prepared(models_root),
        native_installed,
        native_runtime_installed: native["installed"] == true,
    })
}

fn index_root(models_root: &Path) -> PathBuf {
    models_root.join(".runtime").join("indextts-2.5-d9e41aa")
}

fn source(root: &Path) -> PathBuf {
    root.join(format!("index-tts-{INDEX_COMMIT}"))
}

fn venv_python(source: &Path) -> PathBuf {
    source.join(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    })
}

pub fn is_prepared(models_root: &Path) -> bool {
    let root = index_root(models_root);
    let source = source(&root);
    root.join("prepared").is_file()
        && venv_python(&source).is_file()
        && INDEX_WEIGHTS
            .iter()
            .all(|model| weights_present(&source, model))
}

pub fn prepare_index(
    models_root: &Path,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    let root = index_root(models_root);
    fs::create_dir_all(&root).map_err(|e| format!("创建 IndexTTS 目录失败：{e}"))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("prepare.lock"))
        .map_err(|e| format!("打开 IndexTTS 准备锁失败：{e}"))?;
    use fs4::fs_std::FileExt;
    if !lock
        .try_lock_exclusive()
        .map_err(|e| format!("锁定 IndexTTS 目录失败：{e}"))?
    {
        return Err("另一个 MOSS 实例正在准备 IndexTTS".into());
    }
    if is_prepared(models_root) {
        return Ok(());
    }
    let source_dir = source(&root);
    if !source_dir.join("uv.lock").is_file() {
        report("下载 IndexTTS 官方程序");
        let stage = root.join("source.download");
        fs::create_dir_all(&stage).map_err(|e| format!("创建 IndexTTS 下载目录失败：{e}"))?;
        let archive = stage.join("source.tar.gz");
        // github.com 的归档地址会跳到 codeload，内容相同；加速前缀只认 github.com 地址
        let mut urls = mirrors.github_urls(&format!(
            "https://github.com/index-tts/index-tts/archive/{INDEX_COMMIT}.tar.gz"
        ));
        urls.pop();
        urls.push(format!(
            "https://codeload.github.com/index-tts/index-tts/tar.gz/{INDEX_COMMIT}"
        ));
        fetch_from_any(
            &urls,
            INDEX_SOURCE_HASH,
            INDEX_SOURCE_SIZE,
            &archive,
            cancel,
            &|done| {
                report(&format!(
                    "下载 IndexTTS 官方程序（{} MB）",
                    done / 1_000_000
                ))
            },
        )?;
        onejev::extract_tar_gz(&archive, &stage, cancel)?;
        fs::rename(source(&stage), &source_dir)
            .map_err(|e| format!("安装 IndexTTS 程序失败：{e}"))?;
        let _ = fs::remove_dir_all(stage);
    }
    const DEPS_STAGE: &str = "准备 IndexTTS 专用 Python 和 CUDA 依赖";
    report(DEPS_STAGE);
    let mut deps_line = |line: &str| {
        if let Some(text) = stage_with_line(DEPS_STAGE, line) {
            report(&text);
        }
    };
    let python = managed_python::python(&root, "3.11", mirrors, cancel, &mut deps_line)?;
    let mut sync = managed_python::uv(&root, mirrors, cancel)?;
    sync.current_dir(&source_dir)
        .env("UV_PROJECT_ENVIRONMENT", ".venv")
        .args(["sync", "--frozen", "--no-dev", "--python"])
        .arg(python);
    run_python_command(
        sync,
        cancel,
        Some(Duration::from_secs(3600)),
        &mut deps_line,
    )
    .map_err(|e| format!("准备 IndexTTS 的 Python 依赖失败：{e}"))?;
    let total = weights_total();
    let finished = AtomicBool::new(false);
    // 下载脚本不逐字节汇报，另起线程按磁盘上的已下载字节数刷新进度。
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !finished.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
                report(&weights_progress_text(
                    weights_downloaded(&source_dir),
                    total,
                ));
                for _ in 0..10 {
                    if finished.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        let result = download_weights(&root, &source_dir, mirrors, cancel);
        finished.store(true, Ordering::Release);
        result
    })?;
    fs::write(root.join("prepared"), INDEX_REVISION)
        .map_err(|e| format!("保存 IndexTTS 准备状态失败：{e}"))?;
    Ok(())
}

fn download_weights(
    root: &Path,
    source_dir: &Path,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
) -> Result<(), String> {
    for model in INDEX_WEIGHTS {
        if weights_present(source_dir, model) {
            continue;
        }
        let files = weight_file_list(model)?;
        let mut last_error = String::new();
        // 官方与 hf-mirror 都试；同一目录里的未完成分片换端点后接着续传
        for endpoint in mirrors.hf_endpoints() {
            let mut download = index_command(root);
            download.env("HF_ENDPOINT", endpoint).args([
                "-c",
                DOWNLOAD_WEIGHTS,
                model.repo,
                model.revision,
                model.folder,
                &files,
            ]);
            match run_python_command(
                download,
                cancel,
                Some(Duration::from_secs(3600)),
                &mut |_| {},
            ) {
                Ok(_) => {
                    last_error.clear();
                    break;
                }
                Err(error) if cancel.load(Ordering::Acquire) => return Err(error),
                Err(error) => last_error = format!("{endpoint}：{error}"),
            }
        }
        if !last_error.is_empty() {
            return Err(format!("下载 {} 失败：{last_error}", model.repo));
        }
        if !weights_present(source_dir, model) {
            return Err(format!("{} 权重文件不完整，请重试", model.repo));
        }
    }
    Ok(())
}

/// 受管 IndexTTS 私有 Python 的启动命令。
/// `-I` 隔离用户环境与当前目录（它隐含 `-E` 会忽略 `PYTHONUTF8`，故用 `-X utf8` 保证中文 Windows 上报错日志为 UTF-8）；
/// 同时固定无头绘图后端 `MPLBACKEND=Agg`、持久化缓存目录并关闭上游运行期 ModelScope 探测。
fn index_command(root: &Path) -> Command {
    let source = source(root);
    let mut command = Command::new(venv_python(&source));
    command
        .current_dir(source)
        .args(["-I", "-X", "utf8"])
        .env("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
        .env("HF_HOME", root.join("hf"))
        .env("TORCH_HOME", root.join("torch"))
        .env("MPLBACKEND", "Agg")
        .env("MPLCONFIGDIR", root.join("cache").join("mpl"))
        .env("MOSS_JIEBA_CACHE_DIR", root.join("cache").join("jieba"))
        .env("USE_MODELSCOPE", "false")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH");
    command
}

pub struct IndexWorker {
    child: Child,
    _job: Option<moss_process::JobHandle>,
    _files: WorkerFiles,
    port: u16,
    token: String,
    synthesized_once: Arc<AtomicBool>,
}

/// 受管实例的临时目录，实例结束时删除。
pub(crate) struct WorkerFiles(PathBuf);

impl WorkerFiles {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for WorkerFiles {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl IndexWorker {
    pub fn start(
        models_root: &Path,
        voices_dir: &Path,
        cancel: &AtomicBool,
        shutdown: &AtomicBool,
    ) -> Result<Self, String> {
        if !is_prepared(models_root) {
            return Err("IndexTTS 尚未准备，请先准备和试听".into());
        }
        let (load_timeout, memory_note) =
            index_load_budget(moss_process::sysmem::memory_fit(index_memory_need()))?;
        if let Some(note) = &memory_note {
            laser_runtime::app_log::info("voice", format!("IndexTTS：{note}"));
        }
        let with_note = |message: String| match &memory_note {
            Some(note) => format!("{message}（{note}）"),
            None => message,
        };
        let (gpus, driver) = probe_nvidia(cancel);
        let gpu =
            index_gpu(&gpus, driver).ok_or_else(|| index_verdict(&gpus, driver, false).note())?;
        let root = index_root(models_root);
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| format!("生成 IndexTTS 鉴权密钥失败：{e}"))?;
        let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| format!("生成 IndexTTS 实例编号失败：{e}"))?;
        let name = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let files = WorkerFiles(root.join(format!("worker-{name}")));
        fs::create_dir(&files.0).map_err(|e| format!("创建 IndexTTS 实例目录失败：{e}"))?;
        let script = files.0.join("indextts_server.py");
        fs::write(&script, BRIDGE).map_err(|e| format!("写入 IndexTTS 本机桥接程序失败：{e}"))?;
        let ready = files.0.join("ready");
        let sample = files.0.join("xiaoxiao.wav");
        fs::write(&sample, SAMPLE_WAV).map_err(|e| format!("写入示例参考音频失败：{e}"))?;
        fs::create_dir_all(voices_dir).map_err(|e| format!("创建参考音目录失败：{e}"))?;
        let log = files.0.join("stderr.log");
        let stderr = fs::File::create(&log).map_err(|e| format!("打开 IndexTTS 日志失败：{e}"))?;
        let _ = fs::create_dir_all(root.join("cache").join("mpl"));
        let _ = fs::create_dir_all(root.join("cache").join("jieba"));
        let mut command = index_command(&root);
        command
            .arg(&script)
            .args(["--host", "127.0.0.1", "--port", "0", "--ready-file"])
            .arg(&ready)
            .arg("--ref-audio")
            .arg(sample)
            .arg("--voices-dir")
            .arg(voices_dir)
            .arg("--require-cuda")
            .env("CUDA_VISIBLE_DEVICES", &gpu.uuid)
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("INDEXTTS_API_KEY", &token)
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr));
        if managed_gpt_sovits::WATCH_PARENT_VIA_STDIN {
            command.arg("--watch-parent").stdin(Stdio::piped());
        } else {
            command.stdin(Stdio::null());
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("无法启动 IndexTTS：{e}"))?;
        // Windows 下标准库先 spawn 再 AssignProcessToJobObject，存在极短窗口期供 .venv 启动器派生内层 python.exe；详见 moss-process 与 safety.md §4.9。
        let job = moss_process::JobHandle::for_child(&child);
        let job = managed_gpt_sovits::ensure_job_guard(
            &mut child,
            job,
            managed_gpt_sovits::WATCH_PARENT_VIA_STDIN,
            "IndexTTS 2.5",
        )?;
        let mut worker = Self {
            child,
            _job: job,
            _files: files,
            port: 0,
            token,
            synthesized_once: Arc::new(AtomicBool::new(false)),
        };
        let deadline = Instant::now() + load_timeout;
        loop {
            if cancel.load(Ordering::Acquire) || shutdown.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            if !worker.is_alive() {
                return Err(with_note(format!("IndexTTS 加载失败：{}", log_tail(&log))));
            }
            if let Ok(value) = fs::read_to_string(&ready)
                && let Ok(port) = value.trim().parse::<u16>()
                && port != 0
            {
                worker.port = port;
                return Ok(worker);
            }
            if Instant::now() >= deadline {
                return Err(with_note(format!(
                    "等待 IndexTTS 加载模型超时：{}",
                    log_tail(&log)
                )));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// 当前合成请求的首块音频等待上限：首句使用 60～90 秒冷启动预算，成功合成过一次后收紧至 [`STEADY_AUDIO_TIMEOUT`]。
    pub fn audio_timeout(&self) -> Duration {
        audio_timeout_for(
            self.synthesized_once.load(Ordering::Acquire),
            moss_process::sysmem::memory_fit(index_memory_need()),
        )
    }

    pub fn synthesized_flag(&self) -> Arc<AtomicBool> {
        self.synthesized_once.clone()
    }

    pub fn has_synthesized(&self) -> bool {
        self.synthesized_once.load(Ordering::Acquire)
    }

    pub fn stop(&mut self) {
        if let Some(job) = self._job.take() {
            job.terminate_and_wait();
        }
        #[cfg(unix)]
        if self.is_alive()
            && let Ok(pgid) = i32::try_from(self.child.id())
        {
            // 子进程由本实例单独创建了进程组。
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    #[doc(hidden)]
    pub fn from_child_for_test(child: Child, work_dir: PathBuf) -> Self {
        let job = moss_process::JobHandle::for_child(&child);
        Self {
            child,
            _job: job,
            _files: WorkerFiles::new(work_dir),
            port: 1,
            token: "test-token".into(),
            synthesized_once: Arc::new(AtomicBool::new(false)),
        }
    }

    #[doc(hidden)]
    pub fn with_port_for_test(mut self, port: u16) -> Self {
        self.port = port;
        self
    }
}

#[doc(hidden)]
pub fn fake_install_index_for_test(models_root: &Path) {
    let root = index_root(models_root);
    let source = source(&root);
    let sparse = |path: &Path, size: u64| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(path).unwrap().set_len(size).unwrap();
    };
    sparse(&venv_python(&source), 1);
    for model in INDEX_WEIGHTS {
        let folder = source.join(model.folder);
        for &(name, size) in model.files {
            sparse(&folder.join(name), size);
        }
    }
    fs::write(root.join("prepared"), INDEX_REVISION).unwrap();
}

impl Drop for IndexWorker {
    fn drop(&mut self) {
        self.stop();
        // Windows 先结束进程再释放文件。
    }
}

pub(crate) fn log_tail(path: &Path) -> String {
    let mut tail = Vec::new();
    if let Ok(mut file) = fs::File::open(path)
        && let Ok(meta) = file.metadata()
        && file
            .seek(SeekFrom::Start(meta.len().saturating_sub(4096)))
            .is_ok()
    {
        let _ = file.take(4096).read_to_end(&mut tail);
    }
    String::from_utf8_lossy(&tail)
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(crate::redact::redact_line)
        .unwrap_or_else(|| "进程未输出错误详情".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Environment<'static> {
        Environment {
            gpt_platform: false,
            gpt_cuda: [CudaVerdict::NoNvidia, CudaVerdict::NoNvidia],
            gpt_prepared: [None, None],
            index_platform: true,
            index_gpu: GpuVerdict::Eligible,
            native_backend: Some("vulkan"),
            ram: Some(16 * GIB),
            index_disk: Some(100 * GIB),
            qwen_disk: Some(100 * GIB),
            native_runtime_installed: false,
            index_installed: false,
            native_installed: false,
        }
    }

    #[test]
    fn recommends_cuda_for_multiple_compatible_nvidia_generations() {
        let devices = parse_gpus(
            "GPU-aaaa, 6.1, 16384, 16000\nGPU-bbbb, 8.9, 8188, 5959\nGPU-cccc, 8.6, 12288, 8500\nGPU-dddd, 12.0, 16000, 2200\nGPU-eeee, N/A, 8192, 8192\n",
        );
        assert_eq!(index_gpu(&devices, Some((12, 8))).unwrap().uuid, "GPU-cccc");
        assert_eq!(
            index_gpu(&devices[..2], Some((12, 9))).unwrap().uuid,
            "GPU-bbbb"
        );
        assert!(index_gpu(&devices, Some((12, 7))).is_none());
        assert!(index_gpu(&devices[3..], Some((13, 0))).is_none());
        assert!(index_gpu(&devices, None).is_none());
        assert_eq!(recommend(env()).candidates[0].engine, Engine::IndexTts);
    }

    fn gpu(compute: (u16, u16), total_mib: u64, free_mib: u64) -> NvidiaGpu {
        NvidiaGpu {
            uuid: "GPU-aaaa".into(),
            compute,
            total_mib,
            free_mib,
        }
    }

    #[test]
    fn index_verdict_names_the_exact_missing_requirement() {
        // (a) 没有 nvidia-smi：多半没有 NVIDIA 显卡，不引导去下载驱动
        let verdict = index_verdict(&[], None, false);
        assert_eq!(verdict, GpuVerdict::NoNvidia);
        assert_eq!(verdict.fix(), Some("no_nvidia"));
        assert!(verdict.note().contains("没有检测到"));
        // (a2) 驱动版本读到了、显卡列表读不到：不能说“没有驱动”
        let verdict = index_verdict(&[], Some((12, 8)), false);
        assert_eq!(verdict, GpuVerdict::NoGpuList);
        assert_eq!(verdict.fix(), Some("gpu_unreadable"));
        assert!(verdict.note().contains("显卡信息") && !verdict.note().contains("没有检测到"));
        // (b) 驱动过旧
        let ok = [gpu((8, 9), 12288, 11000)];
        let verdict = index_verdict(&ok, Some((12, 4)), false);
        assert_eq!(verdict, GpuVerdict::OldDriver((12, 4)));
        assert_eq!(verdict.fix(), Some("update_driver"));
        assert!(verdict.note().contains("12.4") && verdict.note().contains("12.8"));
        // (c) 显卡不支持：显存不够，或计算能力低于 8.0（无 BF16）
        let small = [gpu((8, 6), 6144, 6000)];
        let verdict = index_verdict(&small, Some((12, 8)), false);
        assert_eq!(verdict.fix(), Some("unsupported_gpu"));
        assert!(verdict.note().contains("6 GB"));
        let old = [gpu((6, 1), 8192, 8000)];
        let verdict = index_verdict(&old, Some((12, 8)), false);
        assert_eq!(verdict.fix(), Some("unsupported_gpu"));
        assert!(verdict.note().contains("BF16"));
        // (d) 显卡合格但空闲显存不够
        let busy = [gpu((8, 9), 12288, 3174)];
        let verdict = index_verdict(&busy, Some((12, 8)), false);
        assert_eq!(verdict, GpuVerdict::LowFreeVram { free_mib: 3174 });
        assert_eq!(verdict.fix(), Some("free_vram"));
        assert!(verdict.note().contains("3.1 GB") && verdict.note().contains("5.3 GB"));
        // (e) 合格
        let verdict = index_verdict(&ok, Some((12, 8)), false);
        assert_eq!(verdict, GpuVerdict::Eligible);
        assert_eq!(verdict.fix(), None);
        // 多块显卡：空闲显存够的那块决定结果，不合格的显卡不影响
        let mixed = [gpu((6, 1), 16384, 16000), gpu((8, 6), 12288, 8500)];
        assert_eq!(
            index_verdict(&mixed, Some((12, 8)), false),
            GpuVerdict::Eligible
        );
    }

    #[test]
    fn running_worker_bypasses_the_gpu_verdict() {
        assert_eq!(index_verdict(&[], None, true), GpuVerdict::Eligible);
        let busy = [gpu((8, 9), 12288, 100)];
        assert_eq!(
            index_verdict(&busy, Some((12, 8)), true),
            GpuVerdict::Eligible
        );
    }

    #[test]
    fn recommendation_carries_a_fix_code_and_specific_note_for_each_blocker() {
        let blocked = |env: Environment<'static>| {
            let rec = recommend(env);
            assert!(rec.candidates.iter().all(|c| c.engine != Engine::IndexTts));
            rec
        };
        let rec = blocked(Environment {
            index_platform: false,
            ..env()
        });
        assert_eq!(rec.index_fix, Some("platform"));
        let rec = blocked(Environment {
            index_gpu: GpuVerdict::OldDriver((12, 4)),
            ..env()
        });
        assert_eq!(rec.index_fix, Some("update_driver"));
        assert!(rec.index_note.contains("12.4"));
        let rec = blocked(Environment {
            ram: Some(8 * GIB),
            ..env()
        });
        assert_eq!(rec.index_fix, Some("memory"));
        assert!(rec.index_note.contains("8.0 GB"));
        let rec = blocked(Environment {
            index_disk: Some(10 * GIB),
            ..env()
        });
        assert_eq!(rec.index_fix, Some("disk"));
        let rec = recommend(env());
        assert_eq!(rec.index_fix, None);
        let json = serde_json::to_value(&rec).unwrap();
        assert!(json["index_fix"].is_null());
        let json = serde_json::to_value(recommend(Environment {
            index_gpu: GpuVerdict::LowFreeVram { free_mib: 3174 },
            ..env()
        }))
        .unwrap();
        assert_eq!(json["index_fix"], "free_vram");
    }

    #[test]
    fn recommends_vulkan_metal_and_cpu_when_cuda_cannot_run() {
        for backend in ["vulkan", "metal", "cpu"] {
            let rec = recommend(Environment {
                index_platform: backend != "metal",
                index_gpu: GpuVerdict::NoNvidia,
                native_backend: Some(backend),
                ..env()
            });
            assert_eq!(rec.candidates.len(), 1);
            assert_eq!(rec.candidates[0].engine, Engine::Qwen);
            assert_eq!(rec.candidates[0].backend, backend);
        }
    }

    #[test]
    fn rejects_known_limits_with_an_installed_model_exception_for_disk() {
        for limited in [
            Environment {
                ram: Some(4 * GIB),
                ..env()
            },
            Environment {
                index_disk: Some(2 * GIB),
                qwen_disk: Some(2 * GIB),
                ..env()
            },
            Environment {
                index_platform: false,
                native_backend: None,
                ..env()
            },
        ] {
            assert!(recommend(limited).candidates.is_empty());
        }
        assert_eq!(
            recommend(Environment {
                index_disk: Some(10 * GIB),
                qwen_disk: Some(10 * GIB),
                ..env()
            })
            .candidates[0]
                .engine,
            Engine::Qwen
        );
        assert_eq!(
            recommend(Environment {
                index_disk: Some(2 * GIB),
                qwen_disk: Some(2 * GIB),
                index_installed: true,
                native_installed: true,
                ..env()
            })
            .candidates
            .len(),
            2
        );
        assert_eq!(
            recommend(Environment {
                ram: None,
                index_disk: None,
                qwen_disk: None,
                ..env()
            })
            .candidates
            .len(),
            2
        );
    }

    #[test]
    fn weight_download_list_carries_expected_sizes() {
        let list: Vec<(String, u64)> =
            serde_json::from_str(&weight_file_list(&INDEX_WEIGHTS[3]).unwrap()).unwrap();
        assert_eq!(list, [("campplus_cn_common.bin".to_owned(), 28_036_335)]);
        assert!(DOWNLOAD_WEIGHTS.contains("for name, size in json.loads(files)"));
    }

    #[test]
    fn weight_progress_counts_complete_files_and_partial_downloads() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path();
        let campplus = source.join("checkpoints/hf_cache");
        fs::create_dir_all(campplus.join(".cache/huggingface/download")).unwrap();
        fs::File::create(campplus.join("campplus_cn_common.bin"))
            .unwrap()
            .set_len(28_036_335)
            .unwrap();
        // 大小不对的目标文件会被重新下载，不计入。
        let bigvgan = source.join("checkpoints/hf_cache/bigvgan");
        fs::create_dir_all(bigvgan.join(".cache/huggingface/download/sub")).unwrap();
        fs::write(bigvgan.join("config.json"), b"partial").unwrap();
        fs::File::create(bigvgan.join(".cache/huggingface/download/sub/x.etag.incomplete"))
            .unwrap()
            .set_len(1000)
            .unwrap();
        fs::write(bigvgan.join(".cache/huggingface/download/x.lock"), b"").unwrap();
        assert_eq!(weights_downloaded(source), 28_036_335 + 1000);
        let total = weights_total();
        assert!(weights_progress_text(total * 2, total).contains("100%"));
        assert!(weights_progress_text(0, total).contains("0%"));
    }

    #[test]
    fn index_load_budget_follows_local_model_memory_rules() {
        use moss_process::sysmem::MemoryFit;
        let need = index_memory_need();
        assert!(need > 8 * GIB && need < 12 * GIB);
        let error = index_load_budget(MemoryFit::TooSmall {
            total_bytes: 8 * GIB,
            need_bytes: need,
        })
        .unwrap_err();
        assert!(error.contains("Qwen3-TTS"));
        let (wait, note) = index_load_budget(MemoryFit::Tight {
            available_bytes: 4 * GIB,
            need_bytes: need,
        })
        .unwrap();
        assert_eq!(wait, INDEX_LOAD_TIMEOUT * 2);
        assert!(note.unwrap().contains("放宽"));
        assert_eq!(
            index_load_budget(MemoryFit::Fits).unwrap(),
            (INDEX_LOAD_TIMEOUT, None)
        );
    }

    fn gpt_env() -> Environment<'static> {
        Environment {
            gpt_platform: true,
            gpt_cuda: [CudaVerdict::NotApplicable, CudaVerdict::NotApplicable],
            ..env()
        }
    }

    fn gpt_candidates(rec: &Recommendation) -> Vec<(Engine, &str)> {
        rec.candidates
            .iter()
            .filter(|c| c.engine.gpt_sovits_variant().is_some())
            .map(|c| (c.engine, c.backend.as_str()))
            .collect()
    }

    #[test]
    fn gpt_sovits_is_offered_on_cpu_without_nvidia_and_on_cuda_with_a_good_gpu() {
        let rec = recommend(gpt_env());
        assert_eq!(
            gpt_candidates(&rec),
            vec![(Engine::GptSovits, "cpu"), (Engine::GptSovitsV5, "cpu")]
        );
        assert_eq!(rec.gpt_sovits_fix, None);
        assert_eq!(
            rec.gpt_sovits_gpu_fix, None,
            "macOS 没有 GPU 方案，不提示装驱动"
        );
        assert!(rec.gpt_sovits_note.contains("CPU"));
        // 没有 NVIDIA 显卡的电脑：仍可用 CPU，不引导去下载驱动
        let rec = recommend(Environment {
            gpt_cuda: [CudaVerdict::NoNvidia, CudaVerdict::NoNvidia],
            ..gpt_env()
        });
        assert_eq!(gpt_candidates(&rec)[0], (Engine::GptSovits, "cpu"));
        assert_eq!(rec.gpt_sovits_gpu_fix, Some("no_nvidia"));
        assert_ne!(rec.gpt_sovits_gpu_fix, Some("install_driver"));
        assert!(rec.gpt_sovits_note.contains("没有检测到"));
        // 驱动在、显卡列表读不到：单独的原因，措辞不说“没有驱动”
        let rec = recommend(Environment {
            gpt_cuda: [CudaVerdict::NoGpuList, CudaVerdict::NoGpuList],
            ..gpt_env()
        });
        assert_eq!(rec.gpt_sovits_gpu_fix, Some("gpu_unreadable"));
        assert_eq!(rec.gpt_sovits_v5_gpu_fix, Some("gpu_unreadable"));
        assert!(!rec.gpt_sovits_note.contains("没有检测到"));
        // 合格的 NVIDIA 显卡：用 CUDA
        let eligible = || CudaVerdict::Eligible {
            uuid: "GPU-aaaa".into(),
            half: true,
        };
        let rec = recommend(Environment {
            gpt_cuda: [eligible(), eligible()],
            ..gpt_env()
        });
        assert_eq!(
            gpt_candidates(&rec),
            vec![(Engine::GptSovits, "cuda"), (Engine::GptSovitsV5, "cuda")]
        );
        assert_eq!(rec.gpt_sovits_gpu_fix, None);
        // v5 更吃显存：空闲显存只够 v2 时，v5 退到 CPU 并说明原因
        let rec = recommend(Environment {
            gpt_cuda: [
                eligible(),
                CudaVerdict::LowFreeVram {
                    free_mib: 3000,
                    need_mib: 3800,
                },
            ],
            ..gpt_env()
        });
        assert_eq!(
            gpt_candidates(&rec),
            vec![(Engine::GptSovits, "cuda"), (Engine::GptSovitsV5, "cpu")]
        );
        assert_eq!(rec.gpt_sovits_v5_gpu_fix, Some("free_vram"));
        assert!(rec.gpt_sovits_v5_note.contains("2.9 GB"));
    }

    #[test]
    fn gpt_sovits_blockers_are_classified_and_stated_as_estimates() {
        let rec = recommend(Environment {
            gpt_platform: false,
            ..gpt_env()
        });
        assert!(gpt_candidates(&rec).is_empty());
        assert_eq!(rec.gpt_sovits_fix, Some("platform"));
        assert_eq!(rec.gpt_sovits_v5_fix, Some("platform"));
        let rec = recommend(Environment {
            ram: Some(4 * GIB),
            ..gpt_env()
        });
        assert!(gpt_candidates(&rec).is_empty());
        assert_eq!(rec.gpt_sovits_fix, Some("memory"));
        assert!(rec.gpt_sovits_note.contains("估计"));
        let rec = recommend(Environment {
            index_disk: Some(3 * GIB),
            ..gpt_env()
        });
        assert!(gpt_candidates(&rec).is_empty());
        assert_eq!(rec.gpt_sovits_fix, Some("disk"));
        assert!(rec.gpt_sovits_note.contains("估计"));
        // 已准备好的版本不再被磁盘门槛挡住，并沿用准备时的后端
        let rec = recommend(Environment {
            index_disk: Some(GIB),
            gpt_prepared: [Some(Backend::Cuda), None],
            ..gpt_env()
        });
        assert_eq!(gpt_candidates(&rec), vec![(Engine::GptSovits, "cuda")]);
        assert_eq!(rec.gpt_sovits_v5_fix, Some("disk"));
        // 已按 CUDA 准备好、显卡此刻被占满时仍保持 CUDA，由启动时再退到 CPU，不重装环境
        let rec = recommend(Environment {
            gpt_cuda: [
                CudaVerdict::LowFreeVram {
                    free_mib: 500,
                    need_mib: 2800,
                },
                CudaVerdict::NoNvidia,
            ],
            gpt_prepared: [Some(Backend::Cuda), None],
            ..gpt_env()
        });
        assert_eq!(gpt_candidates(&rec)[0], (Engine::GptSovits, "cuda"));
    }

    #[test]
    fn second_variant_follows_the_prepared_environment_backend() {
        let eligible = || CudaVerdict::Eligible {
            uuid: "GPU-aaaa".into(),
            half: true,
        };
        let backend_of = |rec: &Recommendation, engine: Engine| {
            rec.candidates
                .iter()
                .find(|c| c.engine == engine)
                .map(|c| c.backend.clone())
        };
        // v2ProPlus 已按 CPU 准备好（当时显卡不达标），现在 v5 的显卡判定合格：
        // v5 仍按 CPU 准备，不能把共用环境换成 CUDA 版 torch 而让 v2ProPlus 失效
        let rec = recommend(Environment {
            gpt_cuda: [eligible(), eligible()],
            gpt_prepared: [Some(Backend::Cpu), None],
            ..gpt_env()
        });
        assert_eq!(
            backend_of(&rec, Engine::GptSovitsV5).as_deref(),
            Some("cpu")
        );
        assert_eq!(rec.gpt_sovits_v5_gpu_fix, None);
        // 反过来：v5 已按 CUDA 准备好，v2ProPlus 沿用 CUDA，即使它此刻的判定是 CPU
        let rec = recommend(Environment {
            gpt_cuda: [CudaVerdict::NoNvidia, eligible()],
            gpt_prepared: [None, Some(Backend::Cuda)],
            ..gpt_env()
        });
        assert_eq!(backend_of(&rec, Engine::GptSovits).as_deref(), Some("cuda"));
        assert_eq!(rec.gpt_sovits_gpu_fix, None);
        assert_eq!(rec.gpt_sovits_variants[0].backend, Some("cuda"));
        // 都没准备好时各按自己的判定
        let rec = recommend(Environment {
            gpt_cuda: [
                eligible(),
                CudaVerdict::LowFreeVram {
                    free_mib: 3000,
                    need_mib: 3800,
                },
            ],
            ..gpt_env()
        });
        assert_eq!(backend_of(&rec, Engine::GptSovits).as_deref(), Some("cuda"));
        assert_eq!(
            backend_of(&rec, Engine::GptSovitsV5).as_deref(),
            Some("cpu")
        );
    }

    #[test]
    fn cpu_environment_offers_a_cuda_switch_only_when_the_gpu_now_qualifies() {
        let eligible = || CudaVerdict::Eligible {
            uuid: "GPU-aaaa".into(),
            half: true,
        };
        let switch = |rec: &Recommendation| {
            rec.gpt_sovits_variants
                .iter()
                .map(|v| v.cuda_switch_available)
                .collect::<Vec<_>>()
        };
        // 按 CPU 准备过，现在显卡达标：两个版本都能「改用显卡重新准备」，准备状态与后端不变
        let rec = recommend(Environment {
            gpt_cuda: [eligible(), eligible()],
            gpt_prepared: [Some(Backend::Cpu), None],
            ..gpt_env()
        });
        assert_eq!(switch(&rec), [true, true]);
        assert!(rec.gpt_sovits_variants[0].prepared);
        assert_eq!(rec.gpt_sovits_variants[0].backend, Some("cpu"));
        // 显卡仍不达标（含驱动太旧、计算能力太低）：不给入口
        for verdict in [
            CudaVerdict::OldDriver((12, 4)),
            CudaVerdict::Unsupported {
                total_mib: 8192,
                compute: (6, 1),
            },
            CudaVerdict::NoNvidia,
        ] {
            let rec = recommend(Environment {
                gpt_cuda: [verdict, CudaVerdict::NoNvidia],
                gpt_prepared: [Some(Backend::Cpu), None],
                ..gpt_env()
            });
            assert_eq!(switch(&rec), [false, false]);
        }
        // 已经是 CUDA 环境，或什么都没准备：没有“改用”可言
        let rec = recommend(Environment {
            gpt_cuda: [eligible(), eligible()],
            gpt_prepared: [Some(Backend::Cuda), None],
            ..gpt_env()
        });
        assert_eq!(switch(&rec), [false, false]);
        let rec = recommend(Environment {
            gpt_cuda: [eligible(), eligible()],
            ..gpt_env()
        });
        assert_eq!(switch(&rec), [false, false]);
        // 磁盘放不下 CUDA 版 torch 时不给入口
        let rec = recommend(Environment {
            gpt_cuda: [eligible(), eligible()],
            gpt_prepared: [Some(Backend::Cpu), None],
            index_disk: Some(GIB),
            ..gpt_env()
        });
        assert_eq!(switch(&rec), [false, false]);
        let json = serde_json::to_value(recommend(gpt_env())).unwrap();
        assert_eq!(
            json["gpt_sovits_variants"][0]["cuda_switch_available"],
            false
        );
    }

    #[test]
    fn second_managed_worker_needs_free_memory_not_just_enough_total() {
        let need = 7 * GIB;
        // 没有别的受管进程在跑：不拦（总内存是否够由 memory_fit 判断）
        assert!(second_worker_check(false, "GPT-SoVITS v5", need, Some(GIB)).is_ok());
        // 另一个在跑、可用内存装得下：放行
        assert!(second_worker_check(true, "GPT-SoVITS v5", need, Some(9 * GIB)).is_ok());
        // 另一个在跑、可用内存不够：拒绝，写明需要与剩余，并告诉用户先停掉正在用的
        let error = second_worker_check(true, "GPT-SoVITS v5", need, Some(3 * GIB)).unwrap_err();
        assert!(error.contains("GPT-SoVITS v5"), "{error}");
        assert!(
            error.contains("7.0 GB") && error.contains("3.0 GB"),
            "{error}"
        );
        assert!(error.contains("先停止正在使用的声音克隆"), "{error}");
        // 读不到可用内存：按未知处理，不拦
        assert!(second_worker_check(true, "IndexTTS 2.5", need, None).is_ok());
    }

    #[test]
    fn gpt_sovits_recommendation_json_matches_the_frontend_contract() {
        let json = serde_json::to_value(recommend(gpt_env())).unwrap();
        for key in [
            "gpt_sovits_note",
            "gpt_sovits_fix",
            "gpt_sovits_gpu_fix",
            "gpt_sovits_v5_note",
            "gpt_sovits_v5_fix",
            "gpt_sovits_v5_gpu_fix",
            "gpt_sovits_variants",
        ] {
            assert!(json.get(key).is_some(), "缺少 {key}");
        }
        let candidates = json["candidates"].as_array().unwrap();
        assert!(candidates.iter().any(|c| c["engine"] == "gpt_sovits"));
        assert!(candidates.iter().any(|c| c["engine"] == "gpt_sovits_v5"));
        let variants = json["gpt_sovits_variants"].as_array().unwrap();
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[0]["engine"], "gpt_sovits");
        assert_eq!(variants[0]["needs_prompt_text"], false);
        assert_eq!(variants[1]["engine"], "gpt_sovits_v5");
        assert_eq!(variants[1]["needs_prompt_text"], true);
        assert_eq!(variants[0]["backend"], "cpu");
        assert_eq!(variants[0]["prepared"], false);
        assert!(variants[0]["download_mb"].as_u64().unwrap() > 1900);
        assert!(
            variants[1]["download_mb"].as_u64().unwrap()
                > variants[0]["download_mb"].as_u64().unwrap()
        );
        assert_eq!(
            serde_json::from_str::<Engine>("\"gpt_sovits_v5\"").unwrap(),
            Engine::GptSovitsV5
        );
        assert_eq!(
            serde_json::from_str::<Engine>("\"gpt_sovits\"").unwrap(),
            Engine::GptSovits
        );
        assert_eq!(
            Engine::from_variant(GptSovitsVariant::V5).gpt_sovits_variant(),
            Some(GptSovitsVariant::V5)
        );
    }

    #[test]
    fn install_output_becomes_a_short_stage_line() {
        assert_eq!(stage_with_line("准备依赖", "   "), None);
        let text = stage_with_line(
            "准备依赖",
            &format!("Downloading torch {}", "x".repeat(200)),
        )
        .unwrap();
        assert!(text.starts_with("准备依赖：Downloading torch"));
        assert!(text.chars().count() <= "准备依赖：".chars().count() + 72);
    }

    #[test]
    fn bundled_sample_passes_the_existing_clone_validation() {
        let wav = crate::models::audio_data_url(SAMPLE_WAV, "audio/wav");
        audio_cpp::parse_clone_wav_upload(&wav, "xiaoxiao.wav").unwrap();
        audio_cpp::sanitize_clone_transcript(SAMPLE_TRANSCRIPT).unwrap();
    }

    #[test]
    fn index_audio_timeout_uses_long_budget_only_before_first_synthesis() {
        use moss_process::sysmem::MemoryFit;
        let need = index_memory_need();
        assert_eq!(
            audio_timeout_for(false, MemoryFit::Fits),
            Duration::from_secs(60)
        );
        assert_eq!(
            audio_timeout_for(
                false,
                MemoryFit::Tight {
                    available_bytes: 4 * GIB,
                    need_bytes: need,
                }
            ),
            Duration::from_secs(90)
        );
        // 一旦该 worker 成功合成过一次，无论内存宽裕或偏紧都收紧至 20～30 秒短超时
        assert_eq!(
            audio_timeout_for(true, MemoryFit::Fits),
            STEADY_AUDIO_TIMEOUT
        );
        assert_eq!(
            audio_timeout_for(
                true,
                MemoryFit::Tight {
                    available_bytes: 4 * GIB,
                    need_bytes: need,
                }
            ),
            STEADY_AUDIO_TIMEOUT
        );
        assert!(
            (Duration::from_secs(20)..=Duration::from_secs(30)).contains(&STEADY_AUDIO_TIMEOUT)
        );
    }

    #[test]
    fn windows_index_bridge_does_not_watch_parent_via_stdin_and_isolates_python_utf8() {
        let source = include_str!("managed_clone.rs");
        let spawn = &source[source
            .find("if managed_gpt_sovits::WATCH_PARENT_VIA_STDIN {")
            .unwrap()..];
        assert!(spawn.starts_with(
            "if managed_gpt_sovits::WATCH_PARENT_VIA_STDIN {\n            command.arg(\"--watch-parent\").stdin(Stdio::piped());\n        } else {\n            command.stdin(Stdio::null());"
        ));
        assert_eq!(source.matches(".arg(\"--watch-parent\")").count(), 1);
        assert!(
            spawn.contains(
                "let job = moss_process::JobHandle::for_child(&child);\n        let job = managed_gpt_sovits::ensure_job_guard(\n            &mut child,\n            job,\n            managed_gpt_sovits::WATCH_PARENT_VIA_STDIN,\n            \"IndexTTS 2.5\",\n        )?;"
            ),
            "IndexWorker::start 必须在 spawn 后立即经 ensure_job_guard 校验 Job 守卫"
        );

        // 行为核验：不通过 stdin 监视父进程（Windows 路径）且缺少 Job 句柄时，ensure_job_guard 必须立即终止子进程并报错
        let mut unguarded = if cfg!(windows) {
            Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        } else {
            Command::new("sleep").arg("30").spawn().unwrap()
        };
        let guard_err =
            managed_gpt_sovits::ensure_job_guard(&mut unguarded, None, false, "IndexTTS 2.5")
                .err()
                .unwrap();
        assert!(
            guard_err.contains("IndexTTS 2.5") && guard_err.contains("Job Object"),
            "{guard_err}"
        );
        assert!(unguarded.try_wait().unwrap().is_some());

        let command = index_command(Path::new("index-root"));
        let args: Vec<_> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["-I", "-X", "utf8"]);
        let envs: Vec<_> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(envs.contains(&("MPLBACKEND".into(), Some("Agg".into()))));
        assert!(envs.contains(&("USE_MODELSCOPE".into(), Some("false".into()))));
        assert!(envs.contains(&("PYTHONHOME".into(), None)));
        assert!(envs.contains(&("PYTHONPATH".into(), None)));
    }

    #[test]
    fn nvidia_probe_cache_reuses_within_ttl_and_skips_cancelled_runs() {
        let cache = std::sync::Mutex::new(None);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let t0 = Instant::now();
        let active = AtomicBool::new(false);
        let cancelled = AtomicBool::new(true);

        // 取消状态下直接返回空且不写缓存
        let (gpus, driver) = probe_nvidia_cached_with(&cache, t0, &cancelled, || {
            calls.fetch_add(1, Ordering::SeqCst);
            (vec![gpu((8, 9), 12288, 9000)], Some((12, 8)))
        });
        assert!(gpus.is_empty() && driver.is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // 首次正常探测写缓存，30 秒内直接命中不重复调用
        let first = probe_nvidia_cached_with(&cache, t0, &active, || {
            calls.fetch_add(1, Ordering::SeqCst);
            (vec![gpu((8, 9), 12288, 9000)], Some((12, 8)))
        });
        assert_eq!(first.1, Some((12, 8)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let within_ttl =
            probe_nvidia_cached_with(&cache, t0 + Duration::from_secs(29), &active, || {
                calls.fetch_add(1, Ordering::SeqCst);
                (Vec::new(), None)
            });
        assert_eq!(within_ttl, first);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 满 30 秒重新探测
        let expired =
            probe_nvidia_cached_with(&cache, t0 + NVIDIA_PROBE_CACHE_TTL, &active, || {
                calls.fetch_add(1, Ordering::SeqCst);
                (vec![gpu((8, 9), 12288, 7500)], Some((12, 9)))
            });
        assert_eq!(expired.1, Some((12, 9)));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

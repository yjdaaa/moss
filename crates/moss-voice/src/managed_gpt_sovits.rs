//! 受管 GPT-SoVITS（内置语音技术书 n214）：固定上游提交的源码、MOSS 自带依赖锁的私有 Python、
//! 逐文件核对的权重，以及只暴露合成接口的本机桥接进程。
//!
//! 与受管 IndexTTS 的区别：
//! - 源码不下整包压缩包（GitHub 归档接口会中途断流且不能续传），按 `source-manifest.json` 逐文件从
//!   `raw.githubusercontent.com` 固定提交下载，每个文件核对大小与 SHA-256；
//! - 上游没有锁文件，依赖由 `assets/gpt_sovits/pyproject.toml` + `uv.lock` 固定，按显卡判定选 `cpu` / `cu128`；
//! - 权重、G2PW、NLTK、OpenJTalk 词典与语种检测模型都在准备阶段下载并校验，首次运行不再联网；
//! - 不运行上游 `api_v2.py`，由 `scripts/voice-bridge/gpt_sovits_server.py` 提供唯一的 `POST /tts`。

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    laya_env::run_python_command,
    local_models::safe_relative,
    managed_clone::{
        NvidiaGpu, WorkerFiles, log_tail, probe_nvidia, stage_with_line, weights_progress_text,
    },
    managed_python::{self, DownloadMirrors},
    onejev,
    resumable_download::{downloaded_bytes, fetch_resumable, fetch_resumable_adaptive},
};

const GIB: u64 = 1 << 30;
pub const COMMIT: &str = "6d51ffceafbf240145619af4c92408a6e54b7924";
const SOURCE_MANIFEST: &str = include_str!("../assets/gpt_sovits/source-manifest.json");
const PYPROJECT: &str = include_str!("../assets/gpt_sovits/pyproject.toml");
const UV_LOCK: &str = include_str!("../assets/gpt_sovits/uv.lock");
const BRIDGE: &[u8] = include_bytes!("../../../scripts/voice-bridge/gpt_sovits_server.py");
/// 桥接程序与源码清单、依赖锁任一变化都要求重新准备。
const BRIDGE_REVISION: u32 = 1;

const HF_PRETRAINED_REPO: &str = "lj1995/GPT-SoVITS";
const HF_PRETRAINED_REVISION: &str = "8f8857563c040d542de108a2c18b0425abd6c9c5";
const HF_ASSETS_REPO: &str = "XXXXRT/GPT-SoVITS-Pretrained";
const HF_ASSETS_REVISION: &str = "0c47645e02a7bc3688d7b263b0042c81e3cd82cd";
const MODELSCOPE_ASSETS: &str =
    "https://www.modelscope.cn/models/XXXXRT/GPT-SoVITS-Pretrained/resolve/master";
/// v5 预训练权重在 ModelScope 上的固定提交镜像源（落盘前仍强制校验原厂大小与 SHA-256）。
const MODELSCOPE_V5_MIRRORS: [&str; 2] = [
    "https://www.modelscope.cn/models/YinLai/yinlai-gptsovits-v5/resolve/d27db9896f08f50d99946342801e9d431fcc8921",
    "https://www.modelscope.cn/models/drz8848/GPT-SoVITS-v5-Pretrained/resolve/c1fbcaa2c17892ebeb08540b2c1d5f9f75b293bf",
];

/// 国内网络下换用的 PyPI / PyTorch 镜像前缀（路径结构与官方一致；轮子的 SHA-256 仍由 `uv.lock` 固定）。
const PYPI_FILES: &str = "https://files.pythonhosted.org/packages/";
const PYPI_FILES_MIRROR: &str = "https://pypi.tuna.tsinghua.edu.cn/packages/";
const PYPI_SIMPLE: &str = "https://pypi.org/simple";
const PYPI_SIMPLE_MIRROR: &str = "https://pypi.tuna.tsinghua.edu.cn/simple";
const TORCH_FILES: &str = "https://download-r2.pytorch.org/whl/";
const TORCH_FILES_MIRROR: &str = "https://mirrors.nju.edu.cn/pytorch/whl/";

// 磁盘与内存估算（2026-12-05 在 Apple 芯片 macOS 上用 CPU 版实测：安装目录合计 3.7 GB，其中 Python 环境 1.5 GB；
// 就绪后常驻内存 4.8 GiB、合成后 5.1 GiB）。CUDA 版环境没有实测，按锁文件里 PyTorch 与 NVIDIA 运行库轮子的大小估算。
const SOURCE_BYTES: u64 = 20_000_000;
/// 环境目录占用加安装过程中轮子缓存与压缩包的临时占用。
const ENV_BYTES_CPU: u64 = 2 * GIB;
const ENV_BYTES_CUDA: u64 = 10 * GIB;
/// 安装后占用的盘上空间之外再留的工作余量。
const DISK_HEADROOM: u64 = GIB;
/// 就绪后 v2ProPlus 的常驻内存实测约 5.1 GiB，v5 多一个声码器与更大的声学模型，按 +1 GiB 估算；各留约 1 GiB 余量。
const RAM_NEED_V2: u64 = 6 * GIB;
const RAM_NEED_V5: u64 = 7 * GIB;
const LOAD_TIMEOUT: Duration = Duration::from_secs(900);
/// CUDA 空闲显存下限估算（MiB）：fp16 权重加激活与 CUDA 上下文，v5 的声学模型更大。
const GPU_NEED_MIB_V2: u64 = 2800;
const GPU_NEED_MIB_V5: u64 = 3800;
/// 上游以 4 GB（含 0.4 余量）为 GPU 可用下限。
const GPU_MIN_TOTAL_MIB: u64 = 3600;
/// 锁定的 torch 2.7.1+cu128 官方轮子只带 sm_75 及以上的计算内核（Pascal / Volta 已被移除），
/// 更老的显卡装上 CUDA 版也跑不起来。见 `assets/gpt_sovits/uv.lock`。
const GPU_MIN_COMPUTE: (u16, u16) = (7, 5);

/// 内置参考示例在桥接程序里的文件名（没有保存过用户参考录音时使用）。
pub const SAMPLE_VOICE: &str = "moss_sample.wav";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GptSovitsVariant {
    /// v2ProPlus：默认，权重约 2 GB，参考录音可不带原话，CPU 可用。
    #[serde(rename = "gpt_sovits")]
    V2ProPlus,
    /// v5：音色更像、48 kHz，参考录音必须 3～10 秒并带原话。
    #[serde(rename = "gpt_sovits_v5")]
    V5,
}

impl GptSovitsVariant {
    pub const ALL: [Self; 2] = [Self::V2ProPlus, Self::V5];

    pub fn id(self) -> &'static str {
        match self {
            Self::V2ProPlus => "gpt_sovits",
            Self::V5 => "gpt_sovits_v5",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::V2ProPlus => "GPT-SoVITS v2ProPlus",
            Self::V5 => "GPT-SoVITS v5",
        }
    }

    fn bridge_version(self) -> &'static str {
        match self {
            Self::V2ProPlus => "v2ProPlus",
            Self::V5 => "v5turbo",
        }
    }

    /// v5 的声学模型要求参考录音必须有原话。
    pub fn needs_prompt_text(self) -> bool {
        matches!(self, Self::V5)
    }

    fn gpu_need_mib(self) -> u64 {
        match self {
            Self::V2ProPlus => GPU_NEED_MIB_V2,
            Self::V5 => GPU_NEED_MIB_V5,
        }
    }

    /// 内存下限估算（字节）：就绪后的常驻内存加余量。
    pub fn ram_need(self) -> u64 {
        match self {
            Self::V2ProPlus => RAM_NEED_V2,
            Self::V5 => RAM_NEED_V5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Cpu,
    Cuda,
}

impl Backend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Cuda => "cuda",
        }
    }

    fn uv_extra(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Cuda => "cu128",
        }
    }
}

// ---------------------------------------------------------------------------
// 校验表
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    /// `lj1995/GPT-SoVITS` 的 `pretrained_models/<rel>`，ModelScope 的 `XXXXRT/GPT-SoVITS-Pretrained` 有同名同哈希文件。
    Pretrained,
    /// `lj1995/GPT-SoVITS` 的 v5 权重，ModelScope 固定提交镜像仓库提供同名同哈希文件。
    PretrainedV5,
    /// `XXXXRT/GPT-SoVITS-Pretrained` 仓库根目录的压缩包。
    AssetArchive,
    /// `XXXXRT/GPT-SoVITS-Pretrained` 的 `pretrained_models/<rel>`。
    AssetPretrained,
}

struct Weight {
    /// 相对 `pretrained_models/`（Pretrained 系列）或仓库根（压缩包）的路径。
    rel: &'static str,
    size: u64,
    sha256: &'static str,
    host: Host,
}

const fn weight(rel: &'static str, size: u64, sha256: &'static str, host: Host) -> Weight {
    Weight {
        rel,
        size,
        sha256,
        host,
    }
}

const SHARED_WEIGHTS: &[Weight] = &[
    weight(
        "chinese-hubert-base/config.json",
        1_449,
        "c3e5060a1277e0f078cc6be9da4528a605dba6ece93018981fe2c820e5c7b103",
        Host::Pretrained,
    ),
    weight(
        "chinese-hubert-base/preprocessor_config.json",
        212,
        "dcd684124d06722947939d41ea6ae58dbf10968c60a11a29f23ddc602c64a29b",
        Host::Pretrained,
    ),
    weight(
        "chinese-hubert-base/pytorch_model.bin",
        188_811_417,
        "24164f129c66499d1346e2aa55f183250c223161ec2770c0da3d3b08cf432d3c",
        Host::Pretrained,
    ),
    weight(
        "chinese-roberta-wwm-ext-large/config.json",
        963,
        "3d57de2fd7e80d0e5c8ff194f0bbb6baa10df7e43fc262a0cc71298a78b0a3e5",
        Host::Pretrained,
    ),
    weight(
        "chinese-roberta-wwm-ext-large/pytorch_model.bin",
        651_225_145,
        "e53a693acc59ace251d143d068096ae0d7b79e4b1b503fa84c9dcf576448c1d8",
        Host::Pretrained,
    ),
    weight(
        "chinese-roberta-wwm-ext-large/tokenizer.json",
        268_962,
        "173796956820ea27bd14f76bf28162607ff4254807e2948253eb5b46f5bb643b",
        Host::Pretrained,
    ),
    weight(
        "s1v3.ckpt",
        155_284_856,
        "87133414860ea14ff6620c483a3db5ed07b44be42e2c3fcdad65523a729a745a",
        Host::Pretrained,
    ),
    weight(
        "fast_langdetect/lid.176.bin",
        131_266_198,
        "7e69ec5451bc261cc7844e49e4792a85d7f09c06789ec800fc4a44aec362764e",
        Host::AssetPretrained,
    ),
    weight(
        "G2PWModel.zip",
        588_856_634,
        "46292be0374a49308069233cd5c147ae4c41806558e4781a2467a31a4d8099da",
        Host::AssetArchive,
    ),
    weight(
        "nltk_data.zip",
        9_924_448,
        "eb3ec26ace3f9ccbb08a6d333e26f0941c47e230ece0717dc992bdb7e99808dd",
        Host::AssetArchive,
    ),
    weight(
        "open_jtalk_dic_utf_8-1.11.tar.gz",
        23_646_843,
        "fe6ba0e43542cef98339abdffd903e062008ea170b04e7e2a35da805902f382a",
        Host::AssetArchive,
    ),
];

const V2_WEIGHTS: &[Weight] = &[
    weight(
        "v2Pro/s2Gv2ProPlus.pth",
        200_125_741,
        "d42a22bbbf65fb2bbdd45ad6a66841156977db45c7aabe0a6992ff378d9c7d3b",
        Host::Pretrained,
    ),
    weight(
        "sv/pretrained_eres2netv2w24s4ep4.ckpt",
        107_528_697,
        "4f5a0bf73c61eb41b174e1bb54e7ee3c83233892be8e0af1f187024e8e581a35",
        Host::Pretrained,
    ),
];

const V5_WEIGHTS: &[Weight] = &[
    weight(
        "gsv-v5-pretrained/s2Gv5turbo.pth",
        766_406_144,
        "287b32a06b7d486f5303ec520468b0728fb01aac8b0f5d86fd5455c9a1d3e022",
        Host::PretrainedV5,
    ),
    weight(
        "gsv-v5-pretrained/vocoder.pth",
        57_761_163,
        "b7543c83222aa2105bb4efb56845086bc5f2eeba61243d723ffa062052b3221f",
        Host::PretrainedV5,
    ),
];

fn weights_of(variant: GptSovitsVariant) -> impl Iterator<Item = &'static Weight> {
    let own = match variant {
        GptSovitsVariant::V2ProPlus => V2_WEIGHTS,
        GptSovitsVariant::V5 => V5_WEIGHTS,
    };
    SHARED_WEIGHTS.iter().chain(own.iter())
}

fn is_archive(weight: &Weight) -> bool {
    weight.host == Host::AssetArchive
}

/// 该变体需要下载的总字节数（权重 + 压缩包 + 源码文件）。
pub fn download_bytes(variant: GptSovitsVariant) -> u64 {
    weights_of(variant).map(|w| w.size).sum::<u64>() + manifest().total_bytes()
}

/// 该变体在盘上的估算占用：下载的权重与解压后的资源、源码与 Python 环境。
pub fn install_bytes(variant: GptSovitsVariant, backend: Backend) -> u64 {
    let env = match backend {
        Backend::Cpu => ENV_BYTES_CPU,
        Backend::Cuda => ENV_BYTES_CUDA,
    };
    let files: u64 = weights_of(variant).map(|w| w.size).sum();
    // 压缩包解压后保留一份解压结果、删除压缩包，最大约为压缩包大小的 1.1 倍
    files + files / 10 + SOURCE_BYTES + env + DISK_HEADROOM
}

/// 把共用环境从 CPU 换成 CUDA 版 torch 需要的剩余磁盘空间（估算）：
/// 新环境先装入暂存目录、替换成功后才删除旧 CPU 环境（旧环境已占空间不在剩余磁盘里，暂存环境与轮子缓存峰值约 `ENV_BYTES_CUDA`）。
pub fn cuda_switch_bytes() -> u64 {
    ENV_BYTES_CUDA + DISK_HEADROOM
}

fn weight_urls(weight: &Weight, mirrors: &DownloadMirrors) -> Vec<String> {
    let mut hf = Vec::new();
    for endpoint in mirrors.hf_endpoints() {
        hf.push(match weight.host {
            Host::Pretrained | Host::PretrainedV5 => format!(
                "{endpoint}/{HF_PRETRAINED_REPO}/resolve/{HF_PRETRAINED_REVISION}/{}",
                weight.rel
            ),
            Host::AssetArchive => format!(
                "{endpoint}/{HF_ASSETS_REPO}/resolve/{HF_ASSETS_REVISION}/{}",
                weight.rel
            ),
            Host::AssetPretrained => format!(
                "{endpoint}/{HF_ASSETS_REPO}/resolve/{HF_ASSETS_REVISION}/pretrained_models/{}",
                weight.rel
            ),
        });
    }
    let modelscope: Vec<String> = match weight.host {
        Host::Pretrained | Host::AssetPretrained => vec![format!(
            "{MODELSCOPE_ASSETS}/pretrained_models/{}",
            weight.rel
        )],
        Host::AssetArchive => vec![format!("{MODELSCOPE_ASSETS}/{}", weight.rel)],
        Host::PretrainedV5 => MODELSCOPE_V5_MIRRORS
            .iter()
            .map(|base| format!("{base}/{}", weight.rel))
            .collect(),
    };
    let mut urls = Vec::new();
    if mirrors.prefer_domestic() {
        urls.extend(modelscope);
        urls.extend(hf);
    } else {
        urls.extend(hf);
        urls.extend(modelscope);
    }
    urls
}

// ---------------------------------------------------------------------------
// 源码清单
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct SourceFile {
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct SourceManifest {
    files: Vec<SourceFile>,
}

impl SourceManifest {
    fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

fn manifest() -> &'static SourceManifest {
    static MANIFEST: OnceLock<SourceManifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        serde_json::from_str(SOURCE_MANIFEST).expect("source-manifest.json 是仓库自带的固定文件")
    })
}

fn source_url(path: &str) -> String {
    format!("https://raw.githubusercontent.com/RVC-Boss/GPT-SoVITS/{COMMIT}/{path}")
}

// ---------------------------------------------------------------------------
// 目录
// ---------------------------------------------------------------------------

fn root(models_root: &Path) -> PathBuf {
    models_root.join(".runtime").join("gpt-sovits-6d51ffc")
}

fn source_dir(root: &Path) -> PathBuf {
    root.join("source")
}

fn env_dir(root: &Path) -> PathBuf {
    root.join("env")
}

fn staging_env_dir(root: &Path) -> PathBuf {
    root.join("env-staging")
}

fn pretrained_dir(root: &Path) -> PathBuf {
    source_dir(root)
        .join("GPT_SoVITS")
        .join("pretrained_models")
}

fn venv_python_in(env: &Path) -> PathBuf {
    env.join(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    })
}

fn venv_python(root: &Path) -> PathBuf {
    venv_python_in(&env_dir(root))
}

fn weight_dest(root: &Path, weight: &Weight) -> PathBuf {
    if is_archive(weight) {
        root.join("downloads").join(weight.rel)
    } else {
        pretrained_dir(root).join(weight.rel)
    }
}

/// 压缩包解压后的标志文件与大小：存在即说明已解压完整，压缩包可以删除。
struct Extracted {
    sentinel: &'static str,
    size: u64,
}

fn extracted_of(archive: &str) -> Option<Extracted> {
    match archive {
        "G2PWModel.zip" => Some(Extracted {
            sentinel: "source/GPT_SoVITS/text/G2PWModel/g2pW.onnx",
            size: 635_212_732,
        }),
        "nltk_data.zip" => Some(Extracted {
            sentinel: "nltk_data/taggers/averaged_perceptron_tagger_eng/averaged_perceptron_tagger_eng.weights.json",
            size: 5_677_744,
        }),
        "open_jtalk_dic_utf_8-1.11.tar.gz" => Some(Extracted {
            sentinel: "jtalk/open_jtalk_dic_utf_8-1.11/sys.dic",
            size: 103_073_776,
        }),
        _ => None,
    }
}

fn file_has_size(path: &Path, size: u64) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.len() == size)
}

fn weight_ready(root: &Path, weight: &Weight) -> bool {
    if is_archive(weight)
        && let Some(done) = extracted_of(weight.rel)
    {
        return file_has_size(&root.join(done.sentinel), done.size);
    }
    file_has_size(&weight_dest(root, weight), weight.size)
}

fn weights_ready(root: &Path, variant: GptSovitsVariant) -> bool {
    weights_of(variant).all(|w| weight_ready(root, w))
}

fn source_ready(root: &Path) -> bool {
    let marker = source_dir(root).join(".moss-source");
    fs::read_to_string(marker).is_ok_and(|text| text.trim() == COMMIT)
        && manifest()
            .files
            .iter()
            .all(|f| file_has_size(&source_dir(root).join(&f.path), f.size))
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct EnvMarker {
    backend: Backend,
    lock: String,
}

fn lock_digest() -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(PYPROJECT.as_bytes());
    hasher.update(UV_LOCK.as_bytes());
    hasher.update(BRIDGE_REVISION.to_le_bytes());
    crate::local_models::hex(&hasher.finalize())
}

fn env_marker(root: &Path) -> Option<EnvMarker> {
    serde_json::from_str(&fs::read_to_string(env_dir(root).join("backend.json")).ok()?).ok()
}

fn env_ready(root: &Path, backend: Backend) -> bool {
    venv_python(root).is_file()
        && env_marker(root).is_some_and(|m| m.backend == backend && m.lock == lock_digest())
}

fn prepared_marker(root: &Path, variant: GptSovitsVariant) -> PathBuf {
    root.join(format!("prepared-{}", variant.id()))
}

/// 该变体准备时选定的后端；没有准备好返回 `None`。
pub fn prepared_backend(models_root: &Path, variant: GptSovitsVariant) -> Option<Backend> {
    let root = root(models_root);
    let backend = fs::read_to_string(prepared_marker(&root, variant))
        .ok()
        .and_then(|text| serde_json::from_str::<Backend>(&format!("\"{}\"", text.trim())).ok())?;
    (source_ready(&root) && env_ready(&root, backend) && weights_ready(&root, variant))
        .then_some(backend)
}

pub fn is_prepared(models_root: &Path, variant: GptSovitsVariant) -> bool {
    prepared_backend(models_root, variant).is_some()
}

/// 两个版本共用一个 Python 环境（torch 只有一个后端）：任一版本已准备好时返回环境的后端，都没有时为 `None`。
pub fn shared_backend(models_root: &Path) -> Option<Backend> {
    GptSovitsVariant::ALL
        .into_iter()
        .find_map(|variant| prepared_backend(models_root, variant))
}

/// 准备到 `backend` 是否要同步共用环境。
pub fn env_needs_sync(models_root: &Path, backend: Backend) -> bool {
    !env_ready(&root(models_root), backend)
}

/// 同目录先写临时文件再改名替换，避免并发状态查询读到截空的半截文件。
fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    static NEXT_TMP: AtomicUsize = AtomicUsize::new(0);
    let parent = target
        .parent()
        .ok_or_else(|| "缺少目标文件所在目录".to_owned())?;
    fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "state".into());
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.tmp.{}_{seq}", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("写入临时文件失败：{e}"))?;
    if let Err(error) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("替换状态文件失败：{error}"));
    }
    Ok(())
}

/// 原子写入版本准备标记；内容未变化时不重写。
fn write_marker(root: &Path, variant: GptSovitsVariant, backend: Backend) -> Result<(), String> {
    let marker = prepared_marker(root, variant);
    if fs::read_to_string(&marker).is_ok_and(|text| text.trim() == backend.as_str()) {
        return Ok(());
    }
    write_atomic(&marker, backend.as_str().as_bytes())
        .map_err(|e| format!("保存 GPT-SoVITS 准备状态失败：{e}"))
}

/// 环境换了后端后，立即让已准备好且权重齐全的版本跟着指向新后端（权重与后端无关，仍然有效）。
fn rebind_markers(root: &Path, backend: Backend) -> Result<(), String> {
    for variant in GptSovitsVariant::ALL {
        let marker = prepared_marker(root, variant);
        if marker.is_file() && weights_ready(root, variant) {
            write_marker(root, variant, backend)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 显卡判定
// ---------------------------------------------------------------------------

/// 本机显卡能否用 CUDA 跑受管 GPT-SoVITS（torch 2.7.1 + CUDA 12.8 轮子）。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CudaVerdict {
    Eligible {
        uuid: String,
        /// Ampere（计算能力 8.0）及以上用半精度；更老的显卡（含 GTX 16 系的半精度缺陷）用单精度。
        half: bool,
    },
    /// 这类电脑没有 CUDA 方案（Apple 芯片 macOS），固定用 CPU。
    NotApplicable,
    /// 没有 `nvidia-smi` 或读不出驱动版本：多半是没有 NVIDIA 显卡的电脑，也可能是装了显卡但没装驱动，
    /// 两者分不开，所以不引导去下载驱动。
    NoNvidia,
    /// 驱动版本读到了，但没读到可用的显卡列表（`nvidia-smi` 无输出，或型号信息是 `[N/A]`）。
    NoGpuList,
    OldDriver((u32, u32)),
    Unsupported {
        total_mib: u64,
        compute: (u16, u16),
    },
    LowFreeVram {
        free_mib: u64,
        need_mib: u64,
    },
}

impl CudaVerdict {
    /// 为什么没用 CUDA；可用时为 `None`。取值与受管 IndexTTS 的显卡原因一致。
    pub(crate) fn fix(&self) -> Option<&'static str> {
        match self {
            Self::Eligible { .. } | Self::NotApplicable => None,
            Self::NoNvidia => Some("no_nvidia"),
            Self::NoGpuList => Some("gpu_unreadable"),
            Self::OldDriver(_) => Some("update_driver"),
            Self::Unsupported { .. } => Some("unsupported_gpu"),
            Self::LowFreeVram { .. } => Some("free_vram"),
        }
    }

    pub(crate) fn note(&self) -> String {
        match self {
            Self::Eligible { .. } => "已检测到可用的 NVIDIA 显卡，使用 CUDA 加速".into(),
            Self::NotApplicable => "这台电脑没有 GPU 加速方案，使用 CPU 合成（速度较慢）".into(),
            Self::NoNvidia => "没有检测到 NVIDIA 显卡或驱动（找不到 nvidia-smi），使用 CPU 合成（速度较慢）；如果电脑有 NVIDIA 显卡，装好官方驱动后可重新检测".into(),
            Self::NoGpuList => "NVIDIA 驱动已安装，但没能读到显卡信息（nvidia-smi 没有返回显卡列表），先使用 CPU 合成；可以点「重新检测」，仍不行时更新 NVIDIA 驱动".into(),
            Self::OldDriver((major, minor)) => format!(
                "显卡驱动支持的 CUDA 为 {major}.{minor}，GPU 加速需要 12.8 以上，先使用 CPU 合成；更新 NVIDIA 驱动后可改用显卡重新准备"
            ),
            Self::Unsupported { compute, .. } if *compute < GPU_MIN_COMPUTE => format!(
                "显卡计算能力只有 {}.{}，太旧了：GPU 加速用的 PyTorch 2.7（CUDA 12.8）只支持计算能力 {}.{} 及以上的显卡（GTX 16 / RTX 20 系及更新），使用 CPU 合成",
                compute.0, compute.1, GPU_MIN_COMPUTE.0, GPU_MIN_COMPUTE.1
            ),
            Self::Unsupported { total_mib, compute } => format!(
                "最大的显卡显存约 {:.0} GB、计算能力 {}.{}，显存达不到 GPU 加速的条件（需要约 4 GB 显存），使用 CPU 合成",
                *total_mib as f64 / 1024.0,
                compute.0,
                compute.1
            ),
            Self::LowFreeVram { free_mib, need_mib } => format!(
                "显卡空闲显存只有 {:.1} GB（估计需要约 {:.1} GB），可能被其他程序占用，先使用 CPU 合成",
                *free_mib as f64 / 1024.0,
                *need_mib as f64 / 1024.0
            ),
        }
    }
}

/// `running`：同一进程里受管实例已占着显存，不再按空闲显存判断。
pub(crate) fn cuda_verdict(
    gpus: &[NvidiaGpu],
    driver: Option<(u32, u32)>,
    variant: GptSovitsVariant,
    running: bool,
) -> CudaVerdict {
    let Some(driver) = driver else {
        return CudaVerdict::NoNvidia;
    };
    if driver < (12, 8) {
        return CudaVerdict::OldDriver(driver);
    }
    if gpus.is_empty() {
        return CudaVerdict::NoGpuList;
    }
    let need_mib = variant.gpu_need_mib();
    let capable =
        |gpu: &&NvidiaGpu| gpu.compute >= GPU_MIN_COMPUTE && gpu.total_mib >= GPU_MIN_TOTAL_MIB;
    let best = gpus
        .iter()
        .filter(capable)
        .filter(|gpu| running || gpu.free_mib >= need_mib)
        .max_by_key(|gpu| gpu.free_mib);
    if let Some(gpu) = best {
        return CudaVerdict::Eligible {
            uuid: gpu.uuid.clone(),
            half: gpu.compute.0 >= 8,
        };
    }
    if let Some(gpu) = gpus.iter().filter(capable).max_by_key(|gpu| gpu.free_mib) {
        return CudaVerdict::LowFreeVram {
            free_mib: gpu.free_mib,
            need_mib,
        };
    }
    // 没有合格的显卡：优先说计算能力最高的那块为什么不行（显存够但太旧，还是够新但显存小）
    match gpus.iter().max_by_key(|gpu| (gpu.compute, gpu.total_mib)) {
        Some(gpu) => CudaVerdict::Unsupported {
            total_mib: gpu.total_mib,
            compute: gpu.compute,
        },
        None => CudaVerdict::NoGpuList,
    }
}

// ---------------------------------------------------------------------------
// 准备
// ---------------------------------------------------------------------------

/// 受管 GPT-SoVITS 当前系统是否可用：64 位 Windows / Linux，或 Apple 芯片 macOS。
pub fn platform_supported() -> bool {
    cfg!(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    ))
}

fn validated_target(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let path = Path::new(rel);
    if !safe_relative(path) {
        return Err(format!("源码清单含不安全路径：{rel}"));
    }
    Ok(base.join(path))
}

fn install_source(
    root: &Path,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    let source = source_dir(root);
    if source_ready(root) {
        return Ok(());
    }
    let files = &manifest().files;
    let total = files.len();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let failure: Mutex<Option<String>> = Mutex::new(None);
    report(&format!("下载 GPT-SoVITS 程序文件（0/{total}）"));
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                loop {
                    if failure.lock().map(|f| f.is_some()).unwrap_or(true)
                        || cancel.load(Ordering::Acquire)
                    {
                        return;
                    }
                    let index = next.fetch_add(1, Ordering::AcqRel);
                    let Some(file) = files.get(index) else {
                        return;
                    };
                    let result = validated_target(&source, &file.path).and_then(|dest| {
                        fetch_resumable(
                            &mirrors.github_urls(&source_url(&file.path)),
                            &file.sha256,
                            file.size,
                            &dest,
                            cancel,
                            &|_| {},
                        )
                    });
                    match result {
                        Ok(()) => {
                            let count = done.fetch_add(1, Ordering::AcqRel) + 1;
                            report(&format!("下载 GPT-SoVITS 程序文件（{count}/{total}）"));
                        }
                        Err(error) => {
                            if let Ok(mut slot) = failure.lock()
                                && slot.is_none()
                            {
                                *slot = Some(format!("下载 {} 失败：{error}", file.path));
                            }
                            return;
                        }
                    }
                }
            });
        }
    });
    if cancel.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if let Some(error) = failure.into_inner().ok().flatten() {
        return Err(error);
    }
    fs::write(source.join(".moss-source"), COMMIT)
        .map_err(|e| format!("保存 GPT-SoVITS 程序状态失败：{e}"))?;
    Ok(())
}

/// 国内镜像：只替换下载前缀，轮子的 SHA-256 仍由锁文件校验。
fn mirrored_lock(text: &str) -> String {
    text.replace(PYPI_FILES, PYPI_FILES_MIRROR)
        .replace(PYPI_SIMPLE, PYPI_SIMPLE_MIRROR)
        .replace(TORCH_FILES, TORCH_FILES_MIRROR)
}

/// 暂存环境目录的清理守卫：安装中途失败或取消时自动删掉暂存目录，切换成功后解除。
struct StagingCleanup<'a> {
    path: &'a Path,
    armed: bool,
}

impl<'a> StagingCleanup<'a> {
    fn new(path: &'a Path) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagingCleanup<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(self.path);
        }
    }
}

type BuildVenvFn<'a> = dyn Fn(&Path, Backend, &DownloadMirrors, &AtomicBool, &mut dyn FnMut(&str)) -> Result<(), String>
    + 'a;

fn sync_env_with(
    root: &Path,
    backend: Backend,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str) + Sync),
    around_swap: &mut dyn FnMut(&mut dyn FnMut() -> Result<(), String>) -> Result<(), String>,
    build_venv: &BuildVenvFn<'_>,
) -> Result<(), String> {
    if env_ready(root, backend) {
        return Ok(());
    }
    let env = env_dir(root);
    let staging = staging_env_dir(root);
    let old = root.join("env-old");
    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_dir_all(&old);
    let mut cleanup = StagingCleanup::new(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("创建 GPT-SoVITS 暂存环境目录失败：{e}"))?;
    fs::write(staging.join("pyproject.toml"), PYPROJECT)
        .map_err(|e| format!("写入依赖声明失败：{e}"))?;
    const STAGE: &str = "准备 GPT-SoVITS 专用 Python 和依赖";
    report(STAGE);
    let mut line = |text: &str| {
        if let Some(stage) = stage_with_line(STAGE, text) {
            report(&stage);
        }
    };
    build_venv(&staging, backend, mirrors, cancel, &mut line)?;
    if cancel.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if !venv_python_in(&staging).is_file() {
        return Err("GPT-SoVITS 暂存环境缺少 Python 可执行文件".into());
    }
    // 轮子缓存在锁定到暂存环境后不再需要（CUDA 版数 GB），清掉省磁盘
    let _ = fs::remove_dir_all(root.join("cache"));
    let marker = EnvMarker {
        backend,
        lock: lock_digest(),
    };
    let marker_bytes = serde_json::to_vec(&marker).map_err(|e| e.to_string())?;
    write_atomic(&staging.join("backend.json"), &marker_bytes)
        .map_err(|e| format!("保存 GPT-SoVITS 环境状态失败：{e}"))?;
    // 暂存环境已完整就绪：由宿主停掉所有在跑的 GPT 进程并拦住新启动，再把旧环境移走、换上新环境并立即同步标记
    around_swap(&mut || {
        if env.exists() {
            fs::rename(&env, &old)
                .map_err(|e| format!("移走旧 GPT-SoVITS 环境失败（是否有进程仍在占用）：{e}"))?;
        }
        if let Err(error) = fs::rename(&staging, &env) {
            if old.exists() {
                let _ = fs::rename(&old, &env);
            }
            return Err(format!("启用新 GPT-SoVITS 环境失败：{error}"));
        }
        cleanup.disarm();
        let rebind = rebind_markers(root, backend);
        let _ = fs::remove_dir_all(&old);
        rebind
    })
}

fn is_uv_network_error(error: &str, output: &str) -> bool {
    let err_trimmed = error.trim();
    if err_trimmed == "已取消"
        || err_trimmed == "命令超时"
        || err_trimmed.starts_with("无法运行 ")
        || err_trimmed.starts_with("等待进程失败")
        || err_trimmed.starts_with("写入依赖锁失败")
    {
        return false;
    }
    let combined = format!("{error}\n{output}").to_ascii_lowercase();
    const NON_NETWORK_MARKERS: &[&str] = &[
        "hash mismatch",
        "hashes do not match",
        "no space left",
        "not enough space",
        "disk full",
        "os error 28",
        "os error 112",
        "permission denied",
        "read-only file system",
        "the build backend returned an error",
    ];
    if NON_NETWORK_MARKERS.iter().any(|m| combined.contains(m)) {
        return false;
    }
    const NETWORK_MARKERS: &[&str] = &[
        "failed to fetch",
        "failed to download",
        "request failed",
        "are you offline",
        "could not connect",
        "error sending request",
        "error decoding response body",
        "broken pipe",
        "unexpected eof",
        "connection refused",
        "connection reset",
        "connection aborted",
        "network is unreachable",
        "no route to host",
        "host is unreachable",
        "timed out",
        "timeout",
        "dns error",
        "failed to lookup address",
        "name or service not known",
        "nodename nor servname",
        "temporary failure in name resolution",
        "no such host",
        "tls",
        "ssl",
        "certificate",
        "handshake",
        "http status server error",
        "500 internal server error",
        "502 bad gateway",
        "503 service unavailable",
        "504 gateway timeout",
        "429 too many requests",
    ];
    NETWORK_MARKERS.iter().any(|m| combined.contains(m))
}

fn sync_uv_with_fallback(
    prefer_domestic: bool,
    cancel: &AtomicBool,
    mut run_sync: impl FnMut(&str, Option<&str>) -> Result<(), (String, bool)>,
) -> Result<(), String> {
    let outcome = if prefer_domestic {
        // 配了国内镜像：先走镜像，镜像缺文件或不通时再用官方锁
        let mirrored = mirrored_lock(UV_LOCK);
        match run_sync(&mirrored, Some(PYPI_SIMPLE_MIRROR)) {
            Ok(()) => Ok(()),
            Err((error, _)) if cancel.load(Ordering::Acquire) => Err(error),
            Err((mirror_err, _)) => run_sync(UV_LOCK, None).map_err(|(official_err, _)| {
                if cancel.load(Ordering::Acquire) {
                    official_err
                } else {
                    format!("国内镜像失败（{mirror_err}）；回退官方源亦失败（{official_err}）")
                }
            }),
        }
    } else {
        // 未显式配镜像时：仅在官方源发生网络类错误时回退国内 PyPI / PyTorch 镜像锁
        match run_sync(UV_LOCK, None) {
            Ok(()) => Ok(()),
            Err((error, _)) if cancel.load(Ordering::Acquire) => Err(error),
            Err((official_err, true)) => {
                let mirrored = mirrored_lock(UV_LOCK);
                run_sync(&mirrored, Some(PYPI_SIMPLE_MIRROR)).map_err(|(mirror_err, _)| {
                    if cancel.load(Ordering::Acquire) {
                        mirror_err
                    } else {
                        format!("官方源失败（{official_err}）；回退国内镜像亦失败（{mirror_err}）")
                    }
                })
            }
            Err((official_err, false)) => Err(official_err),
        }
    };
    outcome.map_err(|detail| format!("准备 GPT-SoVITS 的 Python 依赖失败：{detail}"))
}

fn sync_env(
    root: &Path,
    backend: Backend,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str) + Sync),
    around_swap: &mut dyn FnMut(&mut dyn FnMut() -> Result<(), String>) -> Result<(), String>,
) -> Result<(), String> {
    sync_env_with(
        root,
        backend,
        mirrors,
        cancel,
        report,
        around_swap,
        &|staging, backend, mirrors, cancel, line| {
            let python = managed_python::python(root, "3.11", mirrors, cancel, line)?;
            sync_uv_with_fallback(mirrors.prefer_domestic(), cancel, |lock, build_index| {
                fs::write(staging.join("uv.lock"), lock)
                    .map_err(|e| (format!("写入依赖锁失败：{e}"), false))?;
                let mut sync = managed_python::uv(root, mirrors, cancel).map_err(|e| (e, false))?;
                sync.current_dir(staging)
                    .env("UV_PROJECT_ENVIRONMENT", ".venv")
                    .args([
                        "sync",
                        "--frozen",
                        "--no-dev",
                        "--extra",
                        backend.uv_extra(),
                        "--python",
                    ])
                    .arg(&python);
                if let Some(index) = build_index {
                    // 纯 Python 源码包（jieba、distance）的构建依赖 setuptools 从这个索引取
                    sync.env("UV_DEFAULT_INDEX", index);
                }
                let mut captured = String::new();
                let mut sink = |text: &str| {
                    if captured.len() < 16 * 1024 {
                        captured.push_str(text);
                        captured.push('\n');
                    }
                    line(text);
                };
                match run_python_command(sync, cancel, Some(Duration::from_secs(7200)), &mut sink) {
                    Ok(_) => Ok(()),
                    Err(raw) => {
                        let is_net = is_uv_network_error(&raw, &captured);
                        Err((raw, is_net))
                    }
                }
            })
        },
    )
}

fn extract_archive(root: &Path, weight: &Weight, cancel: &AtomicBool) -> Result<(), String> {
    let Some(done) = extracted_of(weight.rel) else {
        return Ok(());
    };
    if file_has_size(&root.join(done.sentinel), done.size) {
        return Ok(());
    }
    let archive = weight_dest(root, weight);
    let stage = root.join("extract.tmp");
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).map_err(|e| format!("创建解压目录失败：{e}"))?;
    // 压缩包的 SHA-256 已在下载时核对，解压前不再重复读取
    let (top, target) = match weight.rel {
        "G2PWModel.zip" => {
            onejev::extract_zip_with_symlinks(&archive, &stage, cancel, false)?;
            (
                stage.join("G2PWModel"),
                source_dir(root)
                    .join("GPT_SoVITS")
                    .join("text")
                    .join("G2PWModel"),
            )
        }
        "nltk_data.zip" => {
            onejev::extract_zip_with_symlinks(&archive, &stage, cancel, false)?;
            (stage.join("nltk_data"), root.join("nltk_data"))
        }
        _ => {
            onejev::extract_tar_gz(&archive, &stage, cancel)?;
            (
                stage.join("open_jtalk_dic_utf_8-1.11"),
                root.join("jtalk").join("open_jtalk_dic_utf_8-1.11"),
            )
        }
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let _ = fs::remove_dir_all(&target);
    fs::rename(&top, &target).map_err(|e| format!("安装 {} 失败：{e}", weight.rel))?;
    let _ = fs::remove_dir_all(&stage);
    if !file_has_size(&root.join(done.sentinel), done.size) {
        return Err(format!("{} 解压后缺少关键文件，请重试", weight.rel));
    }
    let _ = fs::remove_file(&archive);
    Ok(())
}

fn download_weights(
    root: &Path,
    variant: GptSovitsVariant,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    let total: u64 = weights_of(variant).map(|w| w.size).sum();
    let counted = |w: &Weight| {
        if weight_ready(root, w) {
            w.size
        } else {
            downloaded_bytes(&weight_dest(root, w), w.size)
        }
    };
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        // 下载按文件顺序进行，另起线程按磁盘上的已下载字节数刷新总进度
        scope.spawn(|| {
            while !finished.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
                let done: u64 = weights_of(variant).map(counted).sum();
                report(&weights_progress_text(done, total));
                for _ in 0..10 {
                    if finished.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        let result = (|| {
            for weight in weights_of(variant) {
                if weight_ready(root, weight) {
                    continue;
                }
                fetch_resumable_adaptive(
                    &weight_urls(weight, mirrors),
                    weight.sha256,
                    weight.size,
                    &weight_dest(root, weight),
                    cancel,
                    &|_| {},
                )
                .map_err(|e| format!("下载 {} 失败：{e}", weight.rel))?;
                extract_archive(root, weight, cancel)?;
            }
            Ok(())
        })();
        finished.store(true, Ordering::Release);
        result
    })
}

/// 共用环境已按另一个后端准备好、又没有明确要求换后端时拒绝：悄悄换会让另一个版本的标记失效。
fn check_shared_backend(
    models_root: &Path,
    backend: Backend,
    switch_backend: bool,
) -> Result<(), String> {
    match shared_backend(models_root) {
        Some(existing) if existing != backend && !switch_backend => Err(format!(
            "两个 GPT-SoVITS 版本共用一个环境，现在已按{}准备好；要换后端请在「本机声音克隆」点「改用显卡重新准备」",
            match existing {
                Backend::Cuda => "显卡加速",
                Backend::Cpu => "CPU",
            }
        )),
        _ => Ok(()),
    }
}

/// 把依赖锁、权重、源码准备到可启动状态（不启动）。已准备好的部分跳过，中断后可续。
///
/// 两个版本共用一个 Python 环境：已有版本按某个后端准备好后，另一个版本必须用同一后端；
/// `switch_backend` 为 `true` 时才允许换成另一个后端。
pub fn prepare(
    models_root: &Path,
    variant: GptSovitsVariant,
    backend: Backend,
    switch_backend: bool,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    prepare_with_swap_guard(
        models_root,
        variant,
        backend,
        switch_backend,
        mirrors,
        cancel,
        report,
        &mut |swap| swap(),
    )
}

/// 与 [`prepare`] 相同，但在新建或替换 Python 环境的暂存目录就绪后、真正替换环境目录前经 `around_env_swap`
/// 通知宿主停掉所有在跑的实例并拦住新启动；中途失败或取消清理暂存目录，原环境与标记保持不变。
#[allow(clippy::too_many_arguments)]
pub fn prepare_with_swap_guard(
    models_root: &Path,
    variant: GptSovitsVariant,
    backend: Backend,
    switch_backend: bool,
    mirrors: &DownloadMirrors,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str) + Sync),
    around_env_swap: &mut dyn FnMut(&mut dyn FnMut() -> Result<(), String>) -> Result<(), String>,
) -> Result<(), String> {
    if !platform_supported() {
        return Err("受管 GPT-SoVITS 需要 64 位 Windows / Linux 或 Apple 芯片 macOS".into());
    }
    let root = root(models_root);
    fs::create_dir_all(&root).map_err(|e| format!("创建 GPT-SoVITS 目录失败：{e}"))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("prepare.lock"))
        .map_err(|e| format!("打开 GPT-SoVITS 准备锁失败：{e}"))?;
    use fs4::fs_std::FileExt;
    if !lock
        .try_lock_exclusive()
        .map_err(|e| format!("锁定 GPT-SoVITS 目录失败：{e}"))?
    {
        return Err("另一个 MOSS 实例正在准备 GPT-SoVITS".into());
    }
    check_shared_backend(models_root, backend, switch_backend)?;
    if prepared_backend(models_root, variant) == Some(backend) {
        return Ok(());
    }
    install_source(&root, mirrors, cancel, report)?;
    sync_env(&root, backend, mirrors, cancel, report, around_env_swap)?;
    download_weights(&root, variant, mirrors, cancel, report)?;
    write_marker(&root, variant, backend)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 运行
// ---------------------------------------------------------------------------

/// 是否用标准输入监视宿主（`--watch-parent`：宿主关闭管道即退出）。
/// Windows 不用：对照实验确认 Windows 下管道 `stdin` 配合 `--watch-parent` 会导致桥接启动卡死，改为 `Stdio::null()` 后消失；
/// 具体机制推断为后台 `watch_parent` 线程 `sys.stdin.buffer.read(1)` 持有的 UCRT `fd 0` 锁与主线程导入 `torch` / `numpy` 时的标准输入检查互锁（机制属推断，尚未作符号级确证）。
/// Windows 上宿主退出改由 Job 对象（`KILL_ON_JOB_CLOSE`）兜底结束进程。
pub(crate) const WATCH_PARENT_VIA_STDIN: bool = !cfg!(windows);

pub struct GptSovitsWorker {
    child: Child,
    _job: Option<moss_process::JobHandle>,
    _files: WorkerFiles,
    port: u16,
    token: String,
    variant: GptSovitsVariant,
    device: Backend,
    fell_back_from_cuda: bool,
    cuda_fallback_reason: Option<String>,
    synthesized_once: Arc<AtomicBool>,
}

/// 受管私有 Python 的启动命令。`-I` 隔离用户环境与当前目录，但它隐含 `-E`，会让 `PYTHONUTF8` /
/// `PYTHONIOENCODING` 失效；中文 Windows 上桥接程序的日志会按 cp936 写出，`log_tail` 就是乱码。
/// 所以编码用命令行参数 `-X utf8` 指定，环境变量只作兜底。
fn python_command(root: &Path) -> Command {
    let mut command = Command::new(venv_python(root));
    command
        .args(["-I", "-X", "utf8"])
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH");
    command
}

struct Attempt {
    device: Backend,
    gpu_uuid: Option<String>,
    half: bool,
}

/// 不用标准输入监视宿主（Windows）时，宿主退出全靠 Job Object 结束进程树；绑定失败必须立即杀掉子进程并报错。
pub(crate) fn ensure_job_guard(
    child: &mut Child,
    job: Option<moss_process::JobHandle>,
    watch_parent_via_stdin: bool,
    label: &str,
) -> Result<Option<moss_process::JobHandle>, String> {
    if !watch_parent_via_stdin && job.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "无法将 {label} 纳入进程管理对象（Job Object），已终止子进程"
        ));
    }
    Ok(job)
}

impl GptSovitsWorker {
    /// 启动受管实例并等到预热合成成功。有 CUDA 时先试 CUDA，加载失败再退到 CPU，不因加速失败而不可用。
    pub fn start(
        models_root: &Path,
        variant: GptSovitsVariant,
        voices_dir: &Path,
        sample_wav: &[u8],
        sample_text: &str,
        cancel: &AtomicBool,
        shutdown: &AtomicBool,
    ) -> Result<Self, String> {
        let Some(prepared) = prepared_backend(models_root, variant) else {
            return Err(format!("{} 尚未准备，请先准备和试听", variant.label()));
        };
        use moss_process::sysmem::{MemoryFit, gib_text};
        let load_timeout = match moss_process::sysmem::memory_fit(variant.ram_need()) {
            MemoryFit::TooSmall {
                total_bytes,
                need_bytes,
            } => {
                return Err(format!(
                    "这台电脑内存 {} 装不下 {}（约需 {}），请在「本机声音克隆」改用 Qwen3-TTS",
                    gib_text(total_bytes),
                    variant.label(),
                    gib_text(need_bytes)
                ));
            }
            fit @ MemoryFit::Tight { .. } => LOAD_TIMEOUT * fit.timeout_factor(),
            MemoryFit::Fits => LOAD_TIMEOUT,
        };
        let mut attempts = Vec::new();
        let mut cuda_skip_note: Option<String> = None;
        if prepared == Backend::Cuda {
            let (gpus, driver) = probe_nvidia(cancel);
            match cuda_verdict(&gpus, driver, variant, false) {
                CudaVerdict::Eligible { uuid, half } => {
                    attempts.push(Attempt {
                        device: Backend::Cuda,
                        gpu_uuid: Some(uuid),
                        half,
                    });
                }
                verdict => {
                    cuda_skip_note = Some(verdict.note());
                }
            }
        }
        attempts.push(Attempt {
            device: Backend::Cpu,
            gpu_uuid: None,
            half: false,
        });
        let mut last = String::new();
        let mut cuda_failure: Option<String> = cuda_skip_note;
        for attempt in attempts {
            match Self::spawn(
                models_root,
                variant,
                voices_dir,
                sample_wav,
                sample_text,
                &attempt,
                load_timeout,
                cancel,
                shutdown,
            ) {
                Ok(mut worker) => {
                    if prepared == Backend::Cuda && worker.device == Backend::Cpu {
                        worker.fell_back_from_cuda = true;
                        worker.cuda_fallback_reason = cuda_failure;
                    }
                    return Ok(worker);
                }
                Err(error)
                    if cancel.load(Ordering::Acquire) || shutdown.load(Ordering::Acquire) =>
                {
                    return Err(error);
                }
                Err(error) => {
                    laser_runtime::app_log::warn(
                        "voice",
                        format!(
                            "{} 在 {} 上启动失败：{error}",
                            variant.label(),
                            attempt.device.as_str()
                        ),
                    );
                    if attempt.device == Backend::Cuda {
                        cuda_failure = Some(error.clone());
                    }
                    last = error;
                }
            }
        }
        Err(last)
    }

    fn spawn(
        models_root: &Path,
        variant: GptSovitsVariant,
        voices_dir: &Path,
        sample_wav: &[u8],
        sample_text: &str,
        attempt: &Attempt,
        load_timeout: Duration,
        cancel: &AtomicBool,
        shutdown: &AtomicBool,
    ) -> Result<Self, String> {
        let root = root(models_root);
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| format!("生成鉴权密钥失败：{e}"))?;
        let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| format!("生成实例编号失败：{e}"))?;
        let name = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let files = WorkerFiles::new(root.join(format!("worker-{name}")));
        fs::create_dir(files.path()).map_err(|e| format!("创建实例目录失败：{e}"))?;
        let script = files.path().join("gpt_sovits_server.py");
        fs::write(&script, BRIDGE).map_err(|e| format!("写入本机桥接程序失败：{e}"))?;
        let sample = files.path().join(SAMPLE_VOICE);
        fs::write(&sample, sample_wav).map_err(|e| format!("写入示例参考音频失败：{e}"))?;
        let ready = files.path().join("ready");
        let work = files.path().join("work");
        fs::create_dir_all(voices_dir).map_err(|e| format!("创建参考音目录失败：{e}"))?;
        let log = files.path().join("stderr.log");
        let stderr = fs::File::create(&log).map_err(|e| format!("打开日志失败：{e}"))?;
        let source = source_dir(&root);
        let mut command = python_command(&root);
        command
            .current_dir(&source)
            .arg(&script)
            .args(["--host", "127.0.0.1", "--port", "0", "--source-dir"])
            .arg(&source)
            .arg("--voices-dir")
            .arg(voices_dir)
            .arg("--work-dir")
            .arg(&work)
            .arg("--sample-ref")
            .arg(&sample)
            .args(["--sample-text", sample_text])
            .args(["--version", variant.bridge_version()])
            .args(["--device", attempt.device.as_str()])
            .arg("--ready-file")
            .arg(&ready)
            .env("GPT_SOVITS_API_KEY", &token)
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("HF_HOME", root.join("hf"))
            .env("TORCH_HOME", root.join("torch"))
            .env("NLTK_DATA", root.join("nltk_data"))
            .env("MPLBACKEND", "Agg")
            .env("MPLCONFIGDIR", root.join("cache").join("mpl"))
            .env("MOSS_JIEBA_CACHE_DIR", root.join("cache").join("jieba"))
            .env(
                "OPEN_JTALK_DICT_DIR",
                root.join("jtalk").join("open_jtalk_dic_utf_8-1.11"),
            )
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr));
        if WATCH_PARENT_VIA_STDIN {
            command.arg("--watch-parent").stdin(Stdio::piped());
        } else {
            command.stdin(Stdio::null());
        }
        if attempt.half {
            command.arg("--half");
        }
        if let Some(uuid) = &attempt.gpu_uuid {
            command.env("CUDA_VISIBLE_DEVICES", uuid);
        } else {
            command.env("CUDA_VISIBLE_DEVICES", "");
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
            .map_err(|e| format!("无法启动 {}：{e}", variant.label()))?;
        // Windows 下标准库先 spawn 再 AssignProcessToJobObject，存在极短窗口期供 .venv 启动器派生内层 python.exe；详见 moss-process 与 safety.md §4.9。
        let job = moss_process::JobHandle::for_child(&child);
        let job = ensure_job_guard(&mut child, job, WATCH_PARENT_VIA_STDIN, variant.label())?;
        let mut worker = Self {
            child,
            _job: job,
            _files: files,
            port: 0,
            token,
            variant,
            device: attempt.device,
            fell_back_from_cuda: false,
            cuda_fallback_reason: None,
            synthesized_once: Arc::new(AtomicBool::new(false)),
        };
        let deadline = Instant::now() + load_timeout;
        loop {
            if cancel.load(Ordering::Acquire) || shutdown.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            if !worker.is_alive() {
                return Err(format!("{} 加载失败：{}", variant.label(), log_tail(&log)));
            }
            if let Ok(value) = fs::read_to_string(&ready)
                && let Ok(port) = value.trim().parse::<u16>()
                && port != 0
            {
                worker.port = port;
                return Ok(worker);
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "等待 {} 加载模型超时：{}",
                    variant.label(),
                    log_tail(&log)
                ));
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

    pub fn variant(&self) -> GptSovitsVariant {
        self.variant
    }

    /// 桥接进程号，供实测内存占用。
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// 实际使用的设备：CUDA 加载失败退到 CPU 时为 CPU。
    pub fn device(&self) -> Backend {
        self.device
    }

    /// 环境按 CUDA 准备但本次因显卡或启动失败退回 CPU 运行时为 `true`。
    pub fn fell_back_from_cuda(&self) -> bool {
        self.fell_back_from_cuda
    }

    pub fn cuda_fallback_reason(&self) -> Option<&str> {
        self.cuda_fallback_reason.as_deref()
    }

    /// 当前合成请求的首块音频等待上限：首句按设备给足冷启动预算，成功合成过一次后收紧至 20～30 秒。
    pub fn audio_timeout(&self) -> Duration {
        audio_timeout_for(self.device, self.synthesized_once.load(Ordering::Acquire))
    }

    pub fn synthesized_flag(&self) -> Arc<AtomicBool> {
        self.synthesized_once.clone()
    }

    /// 终止子进程与已纳入 Job 的进程并等待其退出（Windows 下受限于 `spawn` 后绑定 Job 的极短窗口期，仅保证等待已入 Job 的进程退尽；见 `moss-process`）。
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
    pub fn from_child_for_test(
        child: Child,
        work_dir: PathBuf,
        variant: GptSovitsVariant,
        device: Backend,
    ) -> Self {
        let job = moss_process::JobHandle::for_child(&child);
        Self {
            child,
            _job: job,
            _files: WorkerFiles::new(work_dir),
            port: 1,
            token: "test-token".into(),
            variant,
            device,
            fell_back_from_cuda: false,
            cuda_fallback_reason: None,
            synthesized_once: Arc::new(AtomicBool::new(false)),
        }
    }

    #[doc(hidden)]
    pub fn with_port_for_test(mut self, port: u16) -> Self {
        self.port = port;
        self
    }
}

impl Drop for GptSovitsWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

pub const STEADY_AUDIO_TIMEOUT_CPU: Duration = Duration::from_secs(30);
pub const STEADY_AUDIO_TIMEOUT_CUDA: Duration = Duration::from_secs(20);

/// 首句音频的等待上限：CPU 或冷启动比 GPU 慢得多，自建服务默认的 15 秒不够。
pub fn first_audio_timeout(device: Backend) -> Duration {
    audio_timeout_for(device, false)
}

pub(crate) fn audio_timeout_for(device: Backend, synthesized_once: bool) -> Duration {
    match (device, synthesized_once) {
        (Backend::Cpu, false) => Duration::from_secs(60),
        (Backend::Cuda, false) => Duration::from_secs(30),
        (Backend::Cpu, true) => STEADY_AUDIO_TIMEOUT_CPU,
        (Backend::Cuda, true) => STEADY_AUDIO_TIMEOUT_CUDA,
    }
}

/// 参考录音与模型版本是否匹配；不匹配时返回告诉用户怎么办的中文说明。
pub fn check_reference(
    variant: GptSovitsVariant,
    duration_secs: f64,
    transcript: &str,
) -> Result<(), String> {
    if variant.needs_prompt_text() {
        if duration_secs > 10.0 {
            return Err(format!(
                "GPT-SoVITS v5 要求参考录音 3～10 秒，当前约 {duration_secs:.1} 秒。请在「本机声音克隆」重新录一段 5～8 秒的清晰录音，并填写录音里说的原话"
            ));
        }
        if transcript.trim().is_empty() {
            return Err(
                "GPT-SoVITS v5 需要参考录音的原话。请在「本机声音克隆」填写参考录音里说的那句话"
                    .into(),
            );
        }
    }
    Ok(())
}

/// v2ProPlus 的参考录音超过 10 秒时桥接程序只取开头 9 秒，原话对不上，所以不带原话。
pub fn prompt_text_for(variant: GptSovitsVariant, duration_secs: f64, transcript: &str) -> String {
    if variant == GptSovitsVariant::V2ProPlus && duration_secs > 10.0 {
        String::new()
    } else {
        transcript.trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(compute: (u16, u16), total_mib: u64, free_mib: u64) -> NvidiaGpu {
        NvidiaGpu {
            uuid: "GPU-aaaa".into(),
            compute,
            total_mib,
            free_mib,
        }
    }

    #[test]
    fn source_manifest_is_complete_and_safe() {
        let manifest = manifest();
        assert!(SOURCE_MANIFEST.contains(&format!("\"commit\": \"{COMMIT}\"")));
        assert!(manifest.files.len() > 100);
        for file in &manifest.files {
            assert!(
                safe_relative(Path::new(&file.path)),
                "不安全路径 {}",
                file.path
            );
            assert_eq!(file.sha256.len(), 64, "{}", file.path);
            assert!(file.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        // 桥接程序用到的关键文件必须在清单里；上游自带的 HTTP 服务与训练脚本不在
        let has = |path: &str| manifest.files.iter().any(|f| f.path == path);
        for needed in [
            "GPT_SoVITS/TTS_infer_pack/TTS.py",
            "GPT_SoVITS/text/chinese2.py",
            "GPT_SoVITS/text/g2pw/onnx_api.py",
            "tools/audio_sr.py",
            "tools/AP_BWE_main/models/model.py",
            "tools/i18n/i18n.py",
            "GPT_SoVITS/sv.py",
            "LICENSE",
        ] {
            assert!(has(needed), "清单缺少 {needed}");
        }
        for banned in ["api_v2.py", "api.py", "webui.py", "GPT_SoVITS/s2_train.py"] {
            assert!(!has(banned), "清单不应包含 {banned}");
        }
        assert!(manifest.total_bytes() < 25_000_000);
    }

    #[test]
    fn weight_tables_are_consistent() {
        for variant in GptSovitsVariant::ALL {
            let mut seen = std::collections::HashSet::new();
            for weight in weights_of(variant) {
                assert!(seen.insert(weight.rel), "重复项 {}", weight.rel);
                assert_eq!(weight.sha256.len(), 64, "{}", weight.rel);
                assert!(weight.size > 0);
                assert!(safe_relative(Path::new(weight.rel)));
            }
        }
        let v2 = download_bytes(GptSovitsVariant::V2ProPlus);
        let v5 = download_bytes(GptSovitsVariant::V5);
        assert!(v2 > 1_900_000_000 && v2 < 2_300_000_000, "{v2}");
        assert!(v5 > v2 && v5 < 3_000_000_000, "{v5}");
        assert!(
            install_bytes(GptSovitsVariant::V2ProPlus, Backend::Cuda)
                > install_bytes(GptSovitsVariant::V2ProPlus, Backend::Cpu)
        );
        // v5 权重具备独立的固定提交 ModelScope 镜像候选源
        assert!(V5_WEIGHTS.iter().all(|w| w.host == Host::PretrainedV5));
    }

    #[test]
    fn download_sources_follow_the_mirror_setting() {
        let shared = &SHARED_WEIGHTS[7];
        assert_eq!(shared.rel, "fast_langdetect/lid.176.bin");
        let plain = weight_urls(shared, &DownloadMirrors::from_setting(None));
        assert!(
            plain[0]
                .starts_with("https://huggingface.co/XXXXRT/GPT-SoVITS-Pretrained/resolve/0c47")
        );
        assert!(plain[1].starts_with("https://hf-mirror.com/"));
        assert!(
            plain
                .last()
                .unwrap()
                .starts_with("https://www.modelscope.cn/")
        );
        let domestic = weight_urls(
            shared,
            &DownloadMirrors::from_setting(Some("https://hf-mirror.com")),
        );
        assert!(domestic[0].starts_with("https://www.modelscope.cn/models/XXXXRT/"));
        assert!(domestic[0].ends_with("/pretrained_models/fast_langdetect/lid.176.bin"));
        assert!(domestic[1].starts_with("https://hf-mirror.com/"));
        let v5_plain = weight_urls(&V5_WEIGHTS[0], &DownloadMirrors::from_setting(None));
        assert_eq!(v5_plain.len(), 4);
        assert!(v5_plain[0].starts_with("https://huggingface.co/lj1995/GPT-SoVITS/resolve/8f88"));
        assert!(v5_plain[2].starts_with(
            "https://www.modelscope.cn/models/YinLai/yinlai-gptsovits-v5/resolve/d27db989"
        ));
        assert!(v5_plain[3].starts_with(
            "https://www.modelscope.cn/models/drz8848/GPT-SoVITS-v5-Pretrained/resolve/c1fbcaa2"
        ));
        let v5_domestic = weight_urls(
            &V5_WEIGHTS[0],
            &DownloadMirrors::from_setting(Some("https://hf-mirror.com")),
        );
        assert_eq!(v5_domestic.len(), 4);
        assert!(v5_domestic[0].starts_with(
            "https://www.modelscope.cn/models/YinLai/yinlai-gptsovits-v5/resolve/d27db989"
        ));
        assert!(v5_domestic[1].starts_with(
            "https://www.modelscope.cn/models/drz8848/GPT-SoVITS-v5-Pretrained/resolve/c1fbcaa2"
        ));
        assert!(v5_domestic[2].starts_with("https://hf-mirror.com/lj1995/GPT-SoVITS/resolve/8f88"));
        let archive = weight_urls(
            &SHARED_WEIGHTS[8],
            &DownloadMirrors::from_setting(Some("mirror")),
        );
        assert_eq!(
            archive[0],
            "https://www.modelscope.cn/models/XXXXRT/GPT-SoVITS-Pretrained/resolve/master/G2PWModel.zip"
        );
    }

    #[test]
    fn source_files_use_the_github_accelerator_prefix() {
        let mirrors = DownloadMirrors::from_setting(Some("https://ghfast.top/https://github.com"));
        let urls = mirrors.github_urls(&source_url("GPT_SoVITS/utils.py"));
        assert_eq!(urls.len(), 2);
        assert!(urls[0].starts_with(
            "https://ghfast.top/https://raw.githubusercontent.com/RVC-Boss/GPT-SoVITS/6d51ffce"
        ));
        assert!(
            urls[1].starts_with("https://raw.githubusercontent.com/RVC-Boss/GPT-SoVITS/6d51ffce")
        );
    }

    #[test]
    fn domestic_lock_only_swaps_download_prefixes() {
        assert!(UV_LOCK.contains(PYPI_FILES) && UV_LOCK.contains(TORCH_FILES));
        let mirrored = mirrored_lock(UV_LOCK);
        assert!(!mirrored.contains(PYPI_FILES));
        assert!(!mirrored.contains(TORCH_FILES));
        assert!(mirrored.contains(PYPI_FILES_MIRROR) && mirrored.contains(TORCH_FILES_MIRROR));
        // 哈希与大小不动
        let count = |text: &str| text.matches("hash = \"sha256:").count();
        assert_eq!(count(&mirrored), count(UV_LOCK));
        assert_eq!(mirrored.lines().count(), UV_LOCK.lines().count());
    }

    #[test]
    fn lock_covers_all_supported_platforms_with_wheels() {
        // 依赖声明与锁文件配套：两个后端、三个平台都能装到预编译轮子
        assert!(PYPROJECT.contains("cu128") && PYPROJECT.contains("cpu"));
        for needle in ["win_amd64", "manylinux", "macosx_11_0_arm64"] {
            assert!(UV_LOCK.contains(needle), "锁文件缺少 {needle} 轮子");
        }
        assert!(UV_LOCK.contains("2.7.1+cu128") && UV_LOCK.contains("2.7.1+cpu"));
        assert!(UV_LOCK.contains("pyopenjtalk-plus"));
        // 不能把上游 WebUI / 训练依赖带进来
        for banned in [
            "name = \"gradio\"",
            "name = \"funasr\"",
            "name = \"modelscope\"",
        ] {
            assert!(!UV_LOCK.contains(banned), "不应包含 {banned}");
        }
    }

    #[test]
    fn variant_ids_match_the_frontend_contract() {
        assert_eq!(
            serde_json::to_string(&GptSovitsVariant::V2ProPlus).unwrap(),
            "\"gpt_sovits\""
        );
        assert_eq!(
            serde_json::to_string(&GptSovitsVariant::V5).unwrap(),
            "\"gpt_sovits_v5\""
        );
        assert_eq!(GptSovitsVariant::V2ProPlus.id(), "gpt_sovits");
        assert_eq!(GptSovitsVariant::V5.bridge_version(), "v5turbo");
        assert_eq!(serde_json::to_string(&Backend::Cuda).unwrap(), "\"cuda\"");
    }

    #[test]
    fn cuda_verdict_picks_gpus_by_generation_and_memory() {
        let v2 = GptSovitsVariant::V2ProPlus;
        let ampere = [gpu((8, 6), 8192, 7000)];
        assert_eq!(
            cuda_verdict(&ampere, Some((12, 8)), v2, false),
            CudaVerdict::Eligible {
                uuid: "GPU-aaaa".into(),
                half: true
            }
        );
        // GTX 16 系 / 20 系计算能力 7.5：用 CUDA 但不开半精度
        let turing = [gpu((7, 5), 6144, 5500)];
        assert!(matches!(
            cuda_verdict(&turing, Some((12, 9)), v2, false),
            CudaVerdict::Eligible { half: false, .. }
        ));
        // 锁定的 torch cu128 轮子只带 sm_75 及以上的内核：Pascal（6.1）、Volta（7.0）不走 CUDA，
        // 说明里写清计算能力和下限，不能装完 10 GB 才发现跑不起来
        for old in [(6, 1), (7, 0), (7, 2)] {
            let verdict = cuda_verdict(&[gpu(old, 8192, 7000)], Some((12, 8)), v2, false);
            assert_eq!(verdict.fix(), Some("unsupported_gpu"), "{old:?}");
            let note = verdict.note();
            assert!(
                note.contains(&format!("{}.{}", old.0, old.1))
                    && note.contains("7.5")
                    && note.contains("CPU"),
                "{note}"
            );
        }
        // 没有 nvidia-smi：多半是没有 NVIDIA 显卡的电脑，不引导去下载驱动
        let verdict = cuda_verdict(&[], None, v2, false);
        assert_eq!(verdict, CudaVerdict::NoNvidia);
        assert_eq!(verdict.fix(), Some("no_nvidia"));
        assert_ne!(verdict.fix(), Some("install_driver"));
        // 驱动读到了但显卡列表读不到：单独说明，不说“没有驱动”
        let verdict = cuda_verdict(&[], Some((12, 8)), v2, false);
        assert_eq!(verdict, CudaVerdict::NoGpuList);
        assert_eq!(verdict.fix(), Some("gpu_unreadable"));
        assert!(verdict.note().contains("显卡信息") && !verdict.note().contains("没有检测到"));
        let verdict = cuda_verdict(&ampere, Some((12, 4)), v2, false);
        assert_eq!(verdict, CudaVerdict::OldDriver((12, 4)));
        assert!(verdict.note().contains("12.4") && verdict.note().contains("12.8"));
        let small = [gpu((8, 6), 2048, 2000)];
        let verdict = cuda_verdict(&small, Some((12, 8)), v2, false);
        assert_eq!(verdict.fix(), Some("unsupported_gpu"));
        assert!(verdict.note().contains("2 GB"));
        // 空闲显存不足：v2 需要约 2.7 GB，v5 约 3.7 GB
        let busy = [gpu((8, 9), 12288, 3000)];
        assert!(matches!(
            cuda_verdict(&busy, Some((12, 8)), v2, false),
            CudaVerdict::Eligible { .. }
        ));
        let verdict = cuda_verdict(&busy, Some((12, 8)), GptSovitsVariant::V5, false);
        assert_eq!(verdict.fix(), Some("free_vram"));
        assert!(verdict.note().contains("2.9 GB"));
        // 已有受管实例在跑：不再按空闲显存判断
        assert!(matches!(
            cuda_verdict(&busy, Some((12, 8)), GptSovitsVariant::V5, true),
            CudaVerdict::Eligible { .. }
        ));
        // 多块显卡：合格那块决定结果（老卡显存再大也不算）
        let mixed = [gpu((6, 1), 16384, 16000), gpu((8, 6), 8192, 7000)];
        assert!(matches!(
            cuda_verdict(&mixed, Some((12, 8)), v2, false),
            CudaVerdict::Eligible { half: true, .. }
        ));
    }

    #[test]
    fn reference_rules_per_variant() {
        let v2 = GptSovitsVariant::V2ProPlus;
        let v5 = GptSovitsVariant::V5;
        assert!(check_reference(v2, 25.0, "").is_ok());
        assert!(check_reference(v5, 6.0, "你好").is_ok());
        let long = check_reference(v5, 12.3, "你好").unwrap_err();
        assert!(long.contains("12.3") && long.contains("3～10 秒") && long.contains("重新录"));
        let silent = check_reference(v5, 6.0, "  ").unwrap_err();
        assert!(silent.contains("原话"));
        assert_eq!(prompt_text_for(v2, 12.0, "原话"), "");
        assert_eq!(prompt_text_for(v2, 8.0, " 原话 "), "原话");
        assert_eq!(prompt_text_for(v5, 8.0, "原话"), "原话");
    }

    #[test]
    fn first_audio_budget_is_longer_than_the_self_hosted_default() {
        assert!(first_audio_timeout(Backend::Cpu) >= Duration::from_secs(60));
        assert!(first_audio_timeout(Backend::Cuda) > Duration::from_secs(15));
        assert_eq!(
            audio_timeout_for(Backend::Cpu, true),
            STEADY_AUDIO_TIMEOUT_CPU
        );
        assert_eq!(
            audio_timeout_for(Backend::Cuda, true),
            STEADY_AUDIO_TIMEOUT_CUDA
        );
    }

    #[test]
    fn readiness_requires_source_env_and_weights() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!is_prepared(temp.path(), GptSovitsVariant::V2ProPlus));
        assert_eq!(prepared_backend(temp.path(), GptSovitsVariant::V5), None);
        let root = root(temp.path());
        fs::create_dir_all(&root).unwrap();
        fs::write(prepared_marker(&root, GptSovitsVariant::V2ProPlus), "cpu").unwrap();
        // 只有标记、没有源码 / 环境 / 权重，不算准备好
        assert!(!is_prepared(temp.path(), GptSovitsVariant::V2ProPlus));
        let weight = &SHARED_WEIGHTS[6];
        let dest = weight_dest(&root, weight);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"short").unwrap();
        assert!(!weight_ready(&root, weight));
        fs::File::create(&dest)
            .unwrap()
            .set_len(weight.size)
            .unwrap();
        assert!(weight_ready(&root, weight));
        // 压缩包以解压后的标志文件为准
        let g2pw = &SHARED_WEIGHTS[8];
        assert!(!weight_ready(&root, g2pw));
        let sentinel = root.join(extracted_of(g2pw.rel).unwrap().sentinel);
        fs::create_dir_all(sentinel.parent().unwrap()).unwrap();
        fs::File::create(&sentinel)
            .unwrap()
            .set_len(635_212_732)
            .unwrap();
        assert!(weight_ready(&root, g2pw));
    }

    /// 用稀疏文件假装已准备好：源码、权重（含压缩包的标志文件）、私有 Python 与环境标记。
    fn fake_install(models_root: &Path, variants: &[GptSovitsVariant], backend: Backend) {
        let root = root(models_root);
        let sparse = |path: &Path, size: u64| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::File::create(path).unwrap().set_len(size).unwrap();
        };
        for file in &manifest().files {
            sparse(&source_dir(&root).join(&file.path), file.size);
        }
        fs::write(source_dir(&root).join(".moss-source"), COMMIT).unwrap();
        for &variant in variants {
            for weight in weights_of(variant) {
                match extracted_of(weight.rel) {
                    Some(done) if is_archive(weight) => {
                        sparse(&root.join(done.sentinel), done.size)
                    }
                    _ => sparse(&weight_dest(&root, weight), weight.size),
                }
            }
            fs::write(prepared_marker(&root, variant), backend.as_str()).unwrap();
        }
        sparse(&venv_python(&root), 1);
        write_env_marker(&root, backend);
    }

    fn write_env_marker(root: &Path, backend: Backend) {
        let marker = EnvMarker {
            backend,
            lock: lock_digest(),
        };
        fs::create_dir_all(env_dir(root)).unwrap();
        fs::write(
            env_dir(root).join("backend.json"),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn second_variant_must_follow_the_shared_environment_backend() {
        let temp = tempfile::tempdir().unwrap();
        let (v2, v5) = (GptSovitsVariant::V2ProPlus, GptSovitsVariant::V5);
        assert_eq!(shared_backend(temp.path()), None);
        // 还没有任何版本准备好：想用哪个后端都行
        assert!(check_shared_backend(temp.path(), Backend::Cuda, false).is_ok());
        fake_install(temp.path(), &[v2], Backend::Cpu);
        assert_eq!(shared_backend(temp.path()), Some(Backend::Cpu));
        assert_eq!(prepared_backend(temp.path(), v5), None);
        // 沿用环境的后端可以；悄悄换成 CUDA 会让 v2ProPlus 失效，必须拒绝，说清怎么换
        assert!(check_shared_backend(temp.path(), Backend::Cpu, false).is_ok());
        let error = check_shared_backend(temp.path(), Backend::Cuda, false).unwrap_err();
        assert!(
            error.contains("共用一个环境")
                && error.contains("CPU")
                && error.contains("改用显卡重新准备")
        );
        // 明确要求换后端才放行
        assert!(check_shared_backend(temp.path(), Backend::Cuda, true).is_ok());
        assert!(env_needs_sync(temp.path(), Backend::Cuda));
        assert!(!env_needs_sync(temp.path(), Backend::Cpu));
    }

    #[test]
    fn switching_the_shared_backend_keeps_both_variants_prepared() {
        let temp = tempfile::tempdir().unwrap();
        let (v2, v5) = (GptSovitsVariant::V2ProPlus, GptSovitsVariant::V5);
        fake_install(temp.path(), &[v2, v5], Backend::Cpu);
        assert_eq!(prepared_backend(temp.path(), v2), Some(Backend::Cpu));
        assert_eq!(prepared_backend(temp.path(), v5), Some(Backend::Cpu));
        // 环境换成 CUDA 后，不重写标记的话两个版本都会读成“尚未准备”
        let root = root(temp.path());
        write_env_marker(&root, Backend::Cuda);
        assert_eq!(prepared_backend(temp.path(), v2), None);
        assert_eq!(prepared_backend(temp.path(), v5), None);
        rebind_markers(&root, Backend::Cuda).unwrap();
        assert_eq!(prepared_backend(temp.path(), v2), Some(Backend::Cuda));
        assert_eq!(prepared_backend(temp.path(), v5), Some(Backend::Cuda));
        // 权重不全的版本不会被错误地标成已准备
        let weight = weights_of(v5).find(|w| !is_archive(w)).unwrap();
        fs::remove_file(weight_dest(&root, weight)).unwrap();
        rebind_markers(&root, Backend::Cpu).unwrap();
        assert_eq!(
            fs::read_to_string(prepared_marker(&root, v5)).unwrap(),
            "cuda"
        );
    }

    #[test]
    fn staged_env_switch_preserves_cpu_on_failure_and_rebinds_markers_immediately_on_success() {
        use std::cell::Cell;
        let temp = tempfile::tempdir().unwrap();
        let (v2, v5) = (GptSovitsVariant::V2ProPlus, GptSovitsVariant::V5);
        fake_install(temp.path(), &[v2, v5], Backend::Cpu);
        let root_dir = root(temp.path());
        fs::write(venv_python(&root_dir), b"cpu-venv").unwrap();
        let mirrors = DownloadMirrors::from_setting(None);

        // 1. 切换途中安装依赖失败：清理暂存目录，不触发停进程与目录替换，原 CPU 环境与两个版本标记保持不变
        let swap_called = Cell::new(false);
        let error = sync_env_with(
            &root_dir,
            Backend::Cuda,
            &mirrors,
            &AtomicBool::new(false),
            &|_| {},
            &mut |swap| {
                swap_called.set(true);
                swap()
            },
            &|staging, _, _, _, _| {
                let partial = venv_python_in(staging);
                fs::create_dir_all(partial.parent().unwrap()).unwrap();
                fs::write(&partial, b"half-cuda").unwrap();
                Err("模拟下载 CUDA 轮子失败".into())
            },
        )
        .unwrap_err();
        assert!(error.contains("CUDA"));
        assert!(!swap_called.get());
        assert!(!staging_env_dir(&root_dir).exists());
        assert_eq!(fs::read(venv_python(&root_dir)).unwrap(), b"cpu-venv");
        assert_eq!(env_marker(&root_dir).unwrap().backend, Backend::Cpu);
        assert_eq!(prepared_backend(temp.path(), v2), Some(Backend::Cpu));
        assert_eq!(prepared_backend(temp.path(), v5), Some(Backend::Cpu));

        // 2. 切换途中用户取消（含等待停进程阶段取消）：同样删掉暂存目录，原 CPU 环境与两个标记不变
        let cancel = AtomicBool::new(false);
        let error = sync_env_with(
            &root_dir,
            Backend::Cuda,
            &mirrors,
            &cancel,
            &|_| {},
            &mut |_swap| {
                cancel.store(true, Ordering::Release);
                Err("已取消准备".into())
            },
            &|staging, _, _, _, _| {
                let py = venv_python_in(staging);
                fs::create_dir_all(py.parent().unwrap()).unwrap();
                fs::write(py, b"cuda-venv").unwrap();
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.contains("取消"));
        assert!(!staging_env_dir(&root_dir).exists());
        assert_eq!(fs::read(venv_python(&root_dir)).unwrap(), b"cpu-venv");
        assert_eq!(prepared_backend(temp.path(), v2), Some(Backend::Cpu));
        assert_eq!(prepared_backend(temp.path(), v5), Some(Backend::Cpu));

        // 3. 从 v5 切显卡（v2 已按 CPU 准备好，v5 权重尚未下载）：环境换好当刻立即同步 v2 的标记为 cuda，
        // 即使后续 v5 权重下载失败，v2 也不会退回未准备
        let temp2 = tempfile::tempdir().unwrap();
        fake_install(temp2.path(), &[v2], Backend::Cpu);
        let root2 = root(temp2.path());
        let swapped = Cell::new(false);
        sync_env_with(
            &root2,
            Backend::Cuda,
            &mirrors,
            &AtomicBool::new(false),
            &|_| {},
            &mut |swap| {
                swapped.set(true);
                swap()
            },
            &|staging, _, _, _, _| {
                let py = venv_python_in(staging);
                fs::create_dir_all(py.parent().unwrap()).unwrap();
                fs::write(py, b"cuda-venv").unwrap();
                Ok(())
            },
        )
        .unwrap();
        assert!(swapped.get());
        assert!(!staging_env_dir(&root2).exists());
        assert!(!root2.join("env-old").exists());
        assert_eq!(fs::read(venv_python(&root2)).unwrap(), b"cuda-venv");
        assert_eq!(env_marker(&root2).unwrap().backend, Backend::Cuda);
        assert_eq!(prepared_backend(temp2.path(), v2), Some(Backend::Cuda));
        assert_eq!(prepared_backend(temp2.path(), v5), None);
    }

    #[test]
    fn write_marker_skips_unchanged_content_and_replaces_via_temp_file() {
        let temp = tempfile::tempdir().unwrap();
        let root_dir = root(temp.path());
        fs::create_dir_all(&root_dir).unwrap();
        let v2 = GptSovitsVariant::V2ProPlus;
        let marker = prepared_marker(&root_dir, v2);

        write_marker(&root_dir, v2, Backend::Cpu).unwrap();
        assert_eq!(fs::read_to_string(&marker).unwrap(), "cpu");
        let past = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs::File::options()
            .write(true)
            .open(&marker)
            .unwrap()
            .set_modified(past)
            .unwrap();

        // 内容不变时不重写文件
        write_marker(&root_dir, v2, Backend::Cpu).unwrap();
        assert_eq!(fs::metadata(&marker).unwrap().modified().unwrap(), past);

        // 内容变化时经同目录临时文件 + rename 替换，不留临时文件
        write_marker(&root_dir, v2, Backend::Cuda).unwrap();
        assert_eq!(fs::read_to_string(&marker).unwrap(), "cuda");
        assert_ne!(fs::metadata(&marker).unwrap().modified().unwrap(), past);
        let leftovers = fs::read_dir(&root_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn missing_job_guard_kills_child_when_not_watching_stdin() {
        let spawn_sleeper = || {
            if cfg!(windows) {
                Command::new("ping")
                    .args(["-n", "30", "127.0.0.1"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap()
            } else {
                Command::new("sleep").arg("30").spawn().unwrap()
            }
        };
        let mut unguarded = spawn_sleeper();
        let error = ensure_job_guard(&mut unguarded, None, false, "GPT-SoVITS v2ProPlus")
            .err()
            .unwrap();
        assert!(error.contains("Job Object"), "{error}");
        assert!(unguarded.try_wait().unwrap().is_some());

        let mut stdin_watched = spawn_sleeper();
        assert!(
            ensure_job_guard(&mut stdin_watched, None, true, "GPT-SoVITS v2ProPlus")
                .unwrap()
                .is_none()
        );
        assert!(stdin_watched.try_wait().unwrap().is_none());
        let _ = stdin_watched.kill();
        let _ = stdin_watched.wait();
    }

    #[test]
    fn windows_bridge_does_not_watch_the_parent_through_stdin() {
        // Windows 管道 stdin + --watch-parent 实测卡死，改由 Job 对象兜底；其他平台仍靠关闭标准输入结束桥接
        assert_eq!(WATCH_PARENT_VIA_STDIN, !cfg!(windows));
        let source = include_str!("managed_gpt_sovits.rs");
        let spawn = &source[source.find("if WATCH_PARENT_VIA_STDIN {").unwrap()..];
        assert!(spawn.starts_with(
            "if WATCH_PARENT_VIA_STDIN {\n            command.arg(\"--watch-parent\").stdin(Stdio::piped());\n        } else {\n            command.stdin(Stdio::null());"
        ));
        assert_eq!(source.matches(".arg(\"--watch-parent\")").count(), 1);
    }

    #[test]
    fn worker_python_ignores_user_env_but_keeps_utf8_via_command_line() {
        let command = python_command(Path::new("root"));
        let args: Vec<_> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        // `-I` 隐含 `-E`，PYTHONUTF8 / PYTHONIOENCODING 会被忽略；`-X utf8` 才让中文日志按 UTF-8 写出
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
        assert!(envs.contains(&("PYTHONUTF8".into(), Some("1".into()))));
        assert!(envs.contains(&("PYTHONHOME".into(), None)));
        assert!(envs.contains(&("PYTHONPATH".into(), None)));
    }

    #[cfg(unix)]
    #[test]
    fn stop_terminates_the_worker_process_and_waits_for_it() {
        use std::os::unix::process::CommandExt;
        let temp = tempfile::tempdir().unwrap();
        let child = Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let mut worker = GptSovitsWorker {
            child,
            _job: None,
            _files: WorkerFiles::new(temp.path().join("worker")),
            port: 1,
            token: String::new(),
            variant: GptSovitsVariant::V5,
            device: Backend::Cpu,
            fell_back_from_cuda: false,
            cuda_fallback_reason: None,
            synthesized_once: Arc::new(AtomicBool::new(false)),
        };
        assert!(worker.is_alive());
        worker.stop();
        assert!(!worker.is_alive());
    }

    #[test]
    fn bridge_script_exposes_only_the_synthesis_endpoint() {
        let script = std::str::from_utf8(BRIDGE).unwrap();
        assert!(script.contains("GPT_SOVITS_API_KEY"));
        assert!(script.contains("HF_HUB_OFFLINE"));
        for forbidden in [
            "/control",
            "set_gpt_weights",
            "set_sovits_weights",
            "set_refer_audio",
        ] {
            // 说明文字里可以提到被去掉的接口，路由判断里不能出现
            assert!(
                !script.contains(&format!("== \"{forbidden}\"")),
                "桥接程序不应处理 {forbidden}"
            );
        }
        assert!(script.contains("!= \"/tts\""));
    }

    #[test]
    fn uv_sync_falls_back_to_domestic_mirror_only_on_network_errors_and_keeps_both_reasons() {
        // 1. 网络类错误（含最后一行是 help: 提示、前文输出含 Failed to fetch）才返回 true
        assert!(is_uv_network_error(
            "╰─▶ client error (Connect): operation timed out",
            "× Failed to download `torch==2.7.1`\n├─▶ Request failed after 3 retries"
        ));
        assert!(is_uv_network_error(
            "help: Consider enabling network access",
            "× Failed to download distributions\n├─▶ Failed to fetch: `https://pypi.org/simple/setuptools/`"
        ));
        assert!(is_uv_network_error(
            "HTTP status server error (502 Bad Gateway) for url (https://pypi.org/simple/)",
            ""
        ));
        assert!(is_uv_network_error("tls handshake eof", ""));

        // 构建错误、磁盘空间不足、进程级超时、哈希校验不符、取消均不得误判为网络错误
        assert!(!is_uv_network_error(
            "SyntaxError: invalid syntax",
            "× Failed to build `jieba==0.42.1`\n╰─▶ The build backend returned an error"
        ));
        assert!(!is_uv_network_error(
            "No space left on device (os error 28)",
            "× Failed to download and build `torch==2.7.1`"
        ));
        assert!(!is_uv_network_error("命令超时", "Downloading torch..."));
        assert!(!is_uv_network_error(
            "Hash mismatch for `torch==2.7.1`",
            "× Failed to download `torch==2.7.1`"
        ));
        assert!(!is_uv_network_error("已取消", ""));

        let cancel = AtomicBool::new(false);

        // 2. 未选镜像时，非网络错误（构建失败 / 磁盘满 / 命令超时）只跑官方源，不触碰国内镜像
        for non_net in [
            "The build backend returned an error",
            "No space left on device (os error 28)",
            "命令超时",
        ] {
            let mut calls = Vec::new();
            let err = sync_uv_with_fallback(false, &cancel, |lock, index| {
                calls.push((lock.contains(PYPI_FILES_MIRROR), index.map(str::to_owned)));
                Err((non_net.to_owned(), is_uv_network_error(non_net, "")))
            })
            .unwrap_err();
            assert_eq!(
                calls,
                vec![(false, None)],
                "非网络错误不应回退国内镜像: {non_net}"
            );
            assert!(err.contains(non_net), "{err}");
        }

        // 3. 未选镜像且官方源报网络错误时，自动回退国内镜像锁 + 清华构建索引
        let mut net_calls = Vec::new();
        sync_uv_with_fallback(false, &cancel, |lock, index| {
            let mirrored = lock.contains(PYPI_FILES_MIRROR);
            net_calls.push((mirrored, index.map(str::to_owned)));
            if !mirrored {
                Err(("Connection reset by peer".into(), true))
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert_eq!(
            net_calls,
            vec![(false, None), (true, Some(PYPI_SIMPLE_MIRROR.to_owned()))]
        );

        // 4. 官方网络错误且回退国内镜像也失败时，错误信息同时保留双方原因
        let both_err = sync_uv_with_fallback(false, &cancel, |lock, _| {
            if !lock.contains(PYPI_FILES_MIRROR) {
                Err(("pypi.org 连接超时".into(), true))
            } else {
                Err(("镜像返回 HTTP 503".into(), true))
            }
        })
        .unwrap_err();
        assert!(
            both_err.contains("pypi.org 连接超时") && both_err.contains("镜像返回 HTTP 503"),
            "回退失败时应同时保留官方与镜像原因：{both_err}"
        );
    }
}

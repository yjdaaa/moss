//! 本地模型的下载、校验与安装（内置语音技术书 §7，NV6）。
//!
//! - 模型不打进安装包，按需从 sherpa-onnx 官方发布地址下载到运行目录 `models/`；
//! - 下载时边写边算 SHA-256，与内置清单比对，不一致即删除，不安装；镜像地址可改，校验不变，所以换镜像也安全；
//! - 压缩包（tar.bz2）先解到临时目录，只接受普通文件与目录，拒绝绝对路径、`..`、链接，核对必需文件后再整体改名就位；
//! - 一个模型同一时间只有一个下载；取消立即生效（状态马上变为已取消，卡住的连接在线程结束时清理）；
//! - 判停、识别、合成各有几个可选模型（[`ModelKind`]），用户在语音中心选用；个别模型另需附加文件
//!   （Matcha 的声码器），与压缩包一起下载、各自校验后放进模型目录。

use std::collections::HashMap;
use std::fs;
#[cfg(test)]
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::time::Duration;

use serde::Serialize;
#[cfg(test)]
use sha2::{Digest, Sha256};

use crate::resumable_download::fetch_resumable;

/// sherpa-onnx 官方发布地址（可在语音中心换成镜像；校验值不变）
pub const DEFAULT_BASE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";
/// Laya 多语言决策模型官方发布地址與国内镜像回退地址（SHA-256 校验值恒定不变）
pub const DEFAULT_LAYA_BASE: &str =
    "https://huggingface.co/convaiinnovations/laya-multilingual/resolve/main";
pub const DEFAULT_LAYA_MIRROR_BASE: &str =
    "https://hf-mirror.com/convaiinnovations/laya-multilingual/resolve/main";
/// OneJev 1.6 多模态决策模型 GGUF 官方发布地址（SHA-256 校验值恒定不变，支持 hf-mirror 自动回退）
pub const DEFAULT_ONEJEV_0_8B_BASE: &str =
    "https://huggingface.co/mradermacher/OneJev1.6-0.8B-GGUF/resolve/main";
pub const DEFAULT_ONEJEV_4B_BASE: &str =
    "https://huggingface.co/mradermacher/OneJev1.6-4B-GGUF/resolve/main";
pub const DEFAULT_ONEJEV_9B_BASE: &str =
    "https://huggingface.co/mradermacher/OneJev1.6-9B-GGUF/resolve/main";
/// 本地视觉模型 Qwen3-VL（阿里官方 GGUF，Apache-2.0；2026-11-08 n74），与 OneJev 共用 llama.cpp 推理引擎
pub const DEFAULT_QWEN3_VL_2B_BASE: &str =
    "https://huggingface.co/Qwen/Qwen3-VL-2B-Instruct-GGUF/resolve/main";
pub const DEFAULT_QWEN3_VL_4B_BASE: &str =
    "https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct-GGUF/resolve/main";
/// 本地语音合成 Qwen3-TTS 0.6B CustomVoice GGUF（Apache-2.0；speech.cpp 原生推理，n87）
pub const DEFAULT_QWEN3_TTS_0_6B_BASE: &str =
    "https://huggingface.co/sakasegawa/Qwen3-TTS-12Hz-0.6B-CustomVoice-GGUF/resolve/main";
/// 本地语音合成 Qwen3-TTS 1.7B CustomVoice GGUF（Apache-2.0；同一 speech.cpp 运行时，接受说话指令，n126）
pub const DEFAULT_QWEN3_TTS_1_7B_BASE: &str =
    "https://huggingface.co/sakasegawa/Qwen3-TTS-12Hz-1.7B-CustomVoice-GGUF/resolve/main";
/// 本地语音合成 Qwen3-TTS 1.7B Base 零样本声音克隆 GGUF（Apache-2.0；audio.cpp 原生推理，支持 hf-mirror 与 ModelScope 回退，n131）
pub const DEFAULT_QWEN3_TTS_1_7B_CLONE_BASE: &str =
    "https://huggingface.co/audio-cpp/audio.cpp-gguf/resolve/main/Qwen3-TTS-12Hz-1.7B-Base-GGUF";
pub const MODELSCOPE_QWEN3_TTS_1_7B_CLONE_BASE: &str = "https://www.modelscope.cn/models/HereIsMark/audio.cpp-gguf/resolve/master/Qwen3-TTS-12Hz-1.7B-Base-GGUF";
/// 按说话指令调语速的合成模型（speech.cpp 的 `instructions` 只有 Qwen3-TTS 1.7B 接受，n126）
pub const QWEN3_TTS_1_7B_ID: &str = "qwen3_tts_1_7b";
/// 本地零样本声音克隆合成模型（Qwen3-TTS 1.7B Base + audio.cpp，n131）
pub const QWEN3_TTS_1_7B_CLONE_ID: &str = "qwen3_tts_1_7b_clone";
/// 新一代本地视觉模型 Qwen3.5（Unsloth GGUF，Apache-2.0；n87），与 OneJev 共用 llama.cpp 推理引擎
pub const DEFAULT_QWEN3_5_2B_BASE: &str =
    "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/main";
pub const DEFAULT_QWEN3_5_4B_BASE: &str =
    "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main";
/// HuggingFace 根地址：MOSS 原声 VITS（`moss_vits`）的文件分属两个仓库，路径写成
/// `<组织>/<仓库>/resolve/<修订>/<文件>`，装到模型目录时只留文件名（见 [`installed_rel_path`]）；镜像回退照旧换成 hf-mirror
pub const HUGGINGFACE_ROOT: &str = "https://huggingface.co";
/// 流式 Paraformer 中英双语识别（Apache-2.0；sherpa-onnx 官方 int8 ONNX 仓库固定提交，支持 hf-mirror 自动回退，n168）
pub const DEFAULT_STREAMING_PARAFORMER_BASE: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-streaming-paraformer-bilingual-zh-en/resolve/8e40c43232a1c5c66c82111efc5820d3accca11b";
/// 小智官方服务端全量动态补字分片包（`78/xiaozhi-fonts` `noto-v1-full`，SIL OFL 1.1；2026-11-12 n83）
pub const DEFAULT_XIAOZHI_FONTS_BASE: &str = "https://files.xiaozhi.me/assets/fonts";
pub const XIAOZHI_NOTO_V1_FULL_ID: &str = "xiaozhi_noto_v1_full";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archive {
    /// 单个文件，原样放到 `models/<file>`
    File,
    /// tar.bz2，解出顶层目录 `models/<dir>`
    TarBz2 { dir: &'static str },
    /// tar.gz，解压到 `models/<dir>`（支持无外层包裹目录的平铺归档，如 `noto-v1-full.tar.gz`）
    TarGz {
        dir: &'static str,
        base_url: &'static str,
    },
    /// 多文件模型目录，逐个文件校验 SHA-256 后组装为 `models/<dir>`
    Directory {
        dir: &'static str,
        base_url: &'static str,
    },
}

/// 模型类别：判停、命令词检测、识别、合成、Jev 决策等各自选用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    Vad,
    Asr,
    Tts,
    Jev,
    Speaker,
    /// 本地视觉理解（看图回答，n74）
    Vision,
    /// 小智屏幕全量动态补字分片包（服务端按需抠字下发，n83）
    Font,
    /// 命令词检测（停止 / 退出命令词抗噪，随本地判停运行，n101）
    Kws,
}

/// 辅助程序加载模型的方式（与 `moss-voice-local-proto` 的引擎及本地决策/合成服务对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    SileroVad,
    TenVad,
    /// 整段识别
    SenseVoice,
    /// 流式识别：边说边识别
    StreamingTransducer,
    /// 流式 Paraformer：阿里中英双语流式识别（n168）
    StreamingParaformer,
    /// Qwen3-ASR 0.6B（中英方言高精度识别，n87）
    Qwen3Asr,
    /// FireRedASR2-CTC（中英轻量高精度，n87）
    FireRedAsr2Ctc,
    Kokoro,
    Matcha,
    /// ZipVoice Distill 4 步流匹配合成（n87）
    ZipVoice,
    /// Qwen3-TTS 0.6B / 1.7B CustomVoice，由 `speech.cpp` 独立 worker 运行（n87 / n126）
    SpeechCppTts,
    /// Qwen3-TTS 1.7B Base 零样本声音克隆，由 `audio.cpp` `audiocpp_server` 运行（n131）
    AudioCppTts,
    /// 单说话人中文 VITS（注音符号输入；MOSS 原声，n122）与 MeloTTS 中英双语 VITS（n169）
    Vits,
    Laya,
    OneJev,
    CampPlus,
    /// llama.cpp `llama-server` + 视觉投影（mmproj），提供 OpenAI 兼容 `/v1/chat/completions`（n74）
    LlamaVision,
    /// LVGL CBIN 字形分片包（由 `moss-voice-server` 按需解析下发，不进推理子进程，n83）
    XiaozhiFont,
    /// sherpa-onnx 关键词检测 zipformer（命令词，n101）
    Kws,
}

impl Engine {
    /// 是否运行在 MOSS 自动下载的 llama.cpp 推理引擎上（OneJev 与本地视觉模型共用一份）。
    pub fn uses_llama_runtime(self) -> bool {
        matches!(self, Engine::OneJev | Engine::LlamaVision)
    }

    /// 是否运行在 MOSS 自动下载的 `speech.cpp` 推理引擎上（Qwen3-TTS 使用）。
    pub fn uses_speech_runtime(self) -> bool {
        matches!(self, Engine::SpeechCppTts)
    }

    /// 是否运行在 MOSS 自动下载的 `audio.cpp` 推理引擎上（Qwen3-TTS Base 声音克隆使用，n131）。
    pub fn uses_audiocpp_runtime(self) -> bool {
        matches!(self, Engine::AudioCppTts)
    }
}

/// 与压缩包一起下载、放进模型目录的附加文件（同样校验 SHA-256）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtraFile {
    /// 相对发布地址的路径；放进模型目录时用其文件名
    pub path: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

/// 多音色合成模型的音色范围（单音色模型为空）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Voices {
    /// 默认音色编号（切换到该模型时界面填入）
    pub default: i32,
    /// 最大音色编号
    pub max: i32,
    /// 音色说明（哪些编号是中文女声 / 男声）
    pub hint: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: &'static str,
    pub kind: ModelKind,
    pub engine: Engine,
    pub label: &'static str,
    /// 优缺点（一两句，显示在模型名下方；速度为本机实测，见内置语音技术书 §7）
    pub note: &'static str,
    /// 相对发布地址的路径
    pub path: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    pub archive: Archive,
    /// 安装后必须存在的文件或目录（相对 `models/<dir>`；单文件模型为空）
    pub required: &'static [&'static str],
    /// 附加文件（只用于压缩包模型）
    pub extras: &'static [ExtraFile],
    pub voices: Option<Voices>,
}

impl ModelSpec {
    /// 需要下载的总字节数（含附加文件）。
    pub fn download_size(&self) -> u64 {
        self.size + self.extras.iter().map(|extra| extra.size).sum::<u64>()
    }

    /// 合成模型能否按“本地合成语速”调速（非合成模型为 `None`，2026-11-25 n126）。
    /// `speech.cpp` 上的 Qwen3-TTS 0.6B 拒收 `speed` 也不接受说话指令，界面不显示语速框；
    /// 1.7B 同样拒收 `speed`，但能按说话指令粗调（见 [`Self::tts_speed_by_instructions`]）。
    pub fn tts_speed_adjustable(&self) -> Option<bool> {
        (self.kind == ModelKind::Tts).then(|| {
            (!self.engine.uses_speech_runtime() && !self.engine.uses_audiocpp_runtime())
                || self.tts_speed_by_instructions()
        })
    }

    /// 语速是否靠说话指令粗调（Qwen3-TTS 1.7B，n126）。
    pub fn tts_speed_by_instructions(&self) -> bool {
        self.id == QWEN3_TTS_1_7B_ID
    }
}

const KOKORO_FILES: [&str; 6] = [
    "voices.bin",
    "tokens.txt",
    "lexicon-zh.txt",
    "lexicon-us-en.txt",
    "espeak-ng-data",
    "dict",
];
const LAYA_MULTILINGUAL_FILES: [&str; 6] = [
    "model.safetensors",
    "config.json",
    "rl_agent_config.json",
    "encoder/config.json",
    "tokenizer/tokenizer_config.json",
    "tokenizer/tokenizer.json",
];

const LAYA_MULTILINGUAL_EXTRAS: [ExtraFile; 5] = [
    ExtraFile {
        path: "config.json",
        sha256: "7add7c041b53f7091e65908553af79ab3f077946e5f2312d510ae13b17c7c134",
        size: 160,
    },
    ExtraFile {
        path: "rl_agent_config.json",
        sha256: "25061739243b617ad88d1219ba6f8a9c86c5881ca28df024fa2d9b3b2fcc30c6",
        size: 472,
    },
    ExtraFile {
        path: "encoder/config.json",
        sha256: "83f6916d13ef0f556ac461f28308dc2bffa7ebeadee8ec9e2db5812020ea5bb4",
        size: 1_938,
    },
    ExtraFile {
        path: "tokenizer/tokenizer_config.json",
        sha256: "424b69444bf7b5809dc2cd2e36d0bd71b8055124dd24274d6db3c655d38205e7",
        size: 502,
    },
    ExtraFile {
        path: "tokenizer/tokenizer.json",
        sha256: "609d8f4c067cd3950f88594c5a802616cea245823836ef5848ee4fc40aab5b6f",
        size: 34_363_188,
    },
];

const ONEJEV_0_8B_FILES: [&str; 2] = [
    "OneJev1.6-0.8B.Q8_0.gguf",
    "OneJev1.6-0.8B.mmproj-Q8_0.gguf",
];
const ONEJEV_0_8B_EXTRAS: [ExtraFile; 1] = [ExtraFile {
    path: "OneJev1.6-0.8B.mmproj-Q8_0.gguf",
    sha256: "231e2ba51cd7f4c8092009428e249fd5cb2c2562a4c306cadba682f354fffdf4",
    size: 115_923_712,
}];

const ONEJEV_4B_FILES: [&str; 2] = ["OneJev1.6-4B.Q4_K_M.gguf", "OneJev1.6-4B.mmproj-Q8_0.gguf"];
const ONEJEV_4B_EXTRAS: [ExtraFile; 1] = [ExtraFile {
    path: "OneJev1.6-4B.mmproj-Q8_0.gguf",
    sha256: "bb24088d1d1a051677a16811facb39a6cfd1f3fbb0e6139695fc5ab2f48dbe77",
    size: 366_894_656,
}];

const ONEJEV_9B_FILES: [&str; 2] = ["OneJev1.6-9B.Q4_K_M.gguf", "OneJev1.6-9B.mmproj-Q8_0.gguf"];
const ONEJEV_9B_EXTRAS: [ExtraFile; 1] = [ExtraFile {
    path: "OneJev1.6-9B.mmproj-Q8_0.gguf",
    sha256: "40d295bdd324b1a1c8b716c6b4e6a88152db13338bba4097cac60ea536ed6cbd",
    size: 624_229_728,
}];

const QWEN3_VL_2B_FILES: [&str; 2] = [
    "Qwen3VL-2B-Instruct-Q4_K_M.gguf",
    "mmproj-Qwen3VL-2B-Instruct-Q8_0.gguf",
];
const QWEN3_VL_2B_EXTRAS: [ExtraFile; 1] = [ExtraFile {
    path: "mmproj-Qwen3VL-2B-Instruct-Q8_0.gguf",
    sha256: "f9a68fabba69c3b81e153367b2c7521030b0fa8bb0de400c9599c8e6725f9c82",
    size: 445_053_216,
}];
const QWEN3_VL_4B_FILES: [&str; 2] = [
    "Qwen3VL-4B-Instruct-Q4_K_M.gguf",
    "mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf",
];
const QWEN3_VL_4B_EXTRAS: [ExtraFile; 1] = [ExtraFile {
    path: "mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf",
    sha256: "30ba2c7dd3127a4561b6cba9d13d0f711c91bdb38742e2f56d73c8cb596bd06d",
    size: 453_974_304,
}];
const QWEN3_5_2B_FILES: [&str; 2] = ["Qwen3.5-2B-Q4_K_M.gguf", "mmproj-F16.gguf"];
const QWEN3_5_2B_EXTRAS: [ExtraFile; 1] = [ExtraFile {
    path: "mmproj-F16.gguf",
    sha256: "7035e9cb8d7c6a9681d07eef9a364783e86ea4cd73faab2eabb4f43a101830c7",
    size: 668_227_264,
}];
const QWEN3_5_4B_FILES: [&str; 2] = ["Qwen3.5-4B-Q4_K_M.gguf", "mmproj-F16.gguf"];
const QWEN3_5_4B_EXTRAS: [ExtraFile; 1] = [ExtraFile {
    path: "mmproj-F16.gguf",
    sha256: "cd88edcf8d031894960bb0c9c5b9b7e1fea6ebee02b9f7ce925a00d12891f864",
    size: 672_423_616,
}];

const XIAOZHI_NOTO_V1_FULL_FILES: [&str; 29] = [
    "manifest.json",
    "14_1/latin.cbin",
    "14_1/cjk_sc.cbin",
    "14_1/cjk_tc.cbin",
    "14_1/cjk_jp.cbin",
    "14_1/cjk_kr.cbin",
    "14_1/thai.cbin",
    "14_1/arabic.cbin",
    "16_4/latin.cbin",
    "16_4/cjk_sc.cbin",
    "16_4/cjk_tc.cbin",
    "16_4/cjk_jp.cbin",
    "16_4/cjk_kr.cbin",
    "16_4/thai.cbin",
    "16_4/arabic.cbin",
    "20_4/latin.cbin",
    "20_4/cjk_sc.cbin",
    "20_4/cjk_tc.cbin",
    "20_4/cjk_jp.cbin",
    "20_4/cjk_kr.cbin",
    "20_4/thai.cbin",
    "20_4/arabic.cbin",
    "30_4/latin.cbin",
    "30_4/cjk_sc.cbin",
    "30_4/cjk_tc.cbin",
    "30_4/cjk_jp.cbin",
    "30_4/cjk_kr.cbin",
    "30_4/thai.cbin",
    "30_4/arabic.cbin",
];

/// MOSS 原声 VITS 的附加文件：sherpa-onnx 官方中文 VITS（`csukuangfj/vits-zh-hf-fanchen-C`）的注音词表与数字 / 日期 / 电话读法规则。
/// 它与 MOSS 模型同为 CjangCjengh `chinese_cleaners` 的 50 个符号且顺序一致（`tokens.txt` 与 `moss.json` 符号表逐字节相同，2026-11-25 核对）。
const MOSS_VITS_EXTRAS: [ExtraFile; 5] = [
    ExtraFile {
        path: "csukuangfj/vits-zh-hf-fanchen-C/resolve/a2beb33fb9dd3f20861a7ee09823b2fe0cee7a6d/tokens.txt",
        sha256: "34b035b9aeb070df6188b022f29c00e0e142c7ade9f25611ced65db5e9cc8402",
        size: 331,
    },
    ExtraFile {
        path: "csukuangfj/vits-zh-hf-fanchen-C/resolve/a2beb33fb9dd3f20861a7ee09823b2fe0cee7a6d/lexicon.txt",
        sha256: "9af2824e49e731bf615927c768fdc36bbbe894cac57d8e0088d9c94331b07320",
        size: 2_457_843,
    },
    ExtraFile {
        path: "csukuangfj/vits-zh-hf-fanchen-C/resolve/a2beb33fb9dd3f20861a7ee09823b2fe0cee7a6d/number.fst",
        sha256: "743f402181fcfebf76cc2f0546b71fa26476e626fbe4e460fb7b4c3a7a8bd5bd",
        size: 64_482,
    },
    ExtraFile {
        path: "csukuangfj/vits-zh-hf-fanchen-C/resolve/a2beb33fb9dd3f20861a7ee09823b2fe0cee7a6d/date.fst",
        sha256: "eb8aa079ae3cb81d8f4404992f39d61a0cb990947512b5b8d1e54d1f6980e718",
        size: 59_154,
    },
    ExtraFile {
        path: "csukuangfj/vits-zh-hf-fanchen-C/resolve/a2beb33fb9dd3f20861a7ee09823b2fe0cee7a6d/phone.fst",
        sha256: "1ac2b6fa56b1442320c4de7db08353bab8963a2b57f365eebcdd3a2d3562f8d7",
        size: 88_630,
    },
];

/// 本地视觉模型的主权重与视觉投影文件名（`local_vision` 启动 llama-server 用）。
pub fn vision_model_files(id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        "qwen3_vl_2b" => Some((QWEN3_VL_2B_FILES[0], QWEN3_VL_2B_FILES[1])),
        "qwen3_vl_4b" => Some((QWEN3_VL_4B_FILES[0], QWEN3_VL_4B_FILES[1])),
        "qwen3_5_2b" => Some((QWEN3_5_2B_FILES[0], QWEN3_5_2B_FILES[1])),
        "qwen3_5_4b" => Some((QWEN3_5_4B_FILES[0], QWEN3_5_4B_FILES[1])),
        _ => None,
    }
}

const STREAMING_PARAFORMER_FILES: [&str; 3] =
    ["encoder.int8.onnx", "decoder.int8.onnx", "tokens.txt"];

const STREAMING_PARAFORMER_EXTRAS: [ExtraFile; 2] = [
    ExtraFile {
        path: "decoder.int8.onnx",
        sha256: "f3cca9f77bb9d93c8fcbfb63ae617b6b1ee96818df3aa3b151c40658fe38594f",
        size: 71_664_561,
    },
    ExtraFile {
        path: "tokens.txt",
        sha256: "59aba8873a2ed1e122c25fee421e25f283b63290efbde85c1f01a853d83cb6e6",
        size: 75_756,
    },
];

const MELO_TTS_ZH_EN_FILES: [&str; 7] = [
    "model.onnx",
    "lexicon.txt",
    "tokens.txt",
    "dict",
    "phone.fst",
    "date.fst",
    "number.fst",
];

/// 内置清单。SHA-256 取自官方发布页对各资产给出的摘要（并与实际下载的文件逐一核对一致）。
/// 前三项是 NV6 的默认模型，其余为可选模型。
pub const CATALOG: [ModelSpec; 29] = [
    ModelSpec {
        id: "campplus_sv_zh_cn_16k_common",
        kind: ModelKind::Speaker,
        engine: Engine::CampPlus,
        label: "CampPlus 声纹（中文 16kHz）",
        note: "仅准备模型文件，真人阈值未标定；下载不会开启声纹采集或身份识别。",
        path: "speaker-recongition-models/3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx",
        sha256: "f682b514c05d947ee3fa91cd6ec6c5c7543479a128373fa29b1faedccd21fd11",
        size: 28_281_138,
        archive: Archive::File,
        required: &[],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "silero_vad",
        kind: ModelKind::Vad,
        engine: Engine::SileroVad,
        label: "Silero 判停（旧版 v4）",
        note: "敲击声不误触发；持续风扇、气泵噪声下不如 v6.2 准。",
        path: "asr-models/silero_vad.onnx",
        sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
        size: 643_854,
        archive: Archive::File,
        required: &[],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "silero_vad_v6",
        kind: ModelKind::Vad,
        engine: Engine::SileroVad,
        label: "Silero v6.2 判停",
        note: "敲击声与持续机器噪声都不误触发，机器噪声下错字比旧版少约三成，句中停顿不截断。",
        path: "silero_vad.onnx",
        sha256: "1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3",
        size: 2_327_524,
        archive: Archive::Directory {
            dir: "silero-vad-v6.2",
            base_url: "https://raw.githubusercontent.com/snakers4/silero-vad/v6.2/src/silero_vad/data",
        },
        required: &["silero_vad.onnx"],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "ten_vad",
        kind: ModelKind::Vad,
        engine: Engine::TenVad,
        label: "TEN-VAD 判停（声网）",
        note: "开口响应比 Silero 快，但突发噪声偶有误触发。许可限制：不得用于与声网竞争的产品。",
        path: "asr-models/ten-vad.onnx",
        sha256: "718cb7eef47e3cf5ddbe7e967a7503f46b8b469c0706872f494dfa921b486206",
        size: 332_211,
        archive: Archive::File,
        required: &[],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "sense_voice",
        kind: ModelKind::Asr,
        engine: Engine::SenseVoice,
        label: "SenseVoice 2024（中英，带标点）",
        note: "普通话主力，说话中每半秒增量出字，说完约 0.1 秒收尾；固定中文模式防短句误判语种。",
        path: "asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2",
        sha256: "7d1efa2138a65b0b488df37f8b89e3d91a60676e416f515b952358d83dfd347e",
        size: 163_002_883,
        archive: Archive::TarBz2 {
            dir: "sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17",
        },
        required: &["model.int8.onnx", "tokens.txt"],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "sense_voice_2025",
        kind: ModelKind::Asr,
        engine: Engine::SenseVoice,
        label: "SenseVoice 2025 粤语增强版（不带标点）",
        note: "非 2024 版升级：专为粤语微调，不带标点；说普通话请选 2024 版。",
        path: "asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2",
        sha256: "7305f7905bfcf77fa0b39388a313f3da35c68d971661a65475b56fb2162c8e63",
        size: 165_783_878,
        archive: Archive::TarBz2 {
            dir: "sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09",
        },
        required: &["model.int8.onnx", "tokens.txt"],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "x_asr_streaming",
        kind: ModelKind::Asr,
        engine: Engine::StreamingTransducer,
        label: "X-ASR 流式识别（中英，带标点）",
        note: "边说边识别，说完约 0.1 秒出字，响应最快；只认中英，启动加载约 3.5 秒。",
        path: "asr-models/sherpa-onnx-x-asr-480ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05.tar.bz2",
        sha256: "fa5f63d618e5a01526e275a358bb7772e403f84808a4769fba52cffd8160bf74",
        size: 133_895_136,
        archive: Archive::TarBz2 {
            dir: "sherpa-onnx-x-asr-480ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05",
        },
        required: &[
            "encoder.int8.onnx",
            "decoder.onnx",
            "joiner.int8.onnx",
            "tokens.txt",
        ],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "paraformer_streaming",
        kind: ModelKind::Asr,
        engine: Engine::StreamingParaformer,
        label: "Paraformer 流式识别（中英双语）",
        note: "小智官方免费配置同款思路：阿里 Paraformer 中英双语流式识别，边说边出字。",
        // csukuangfj/sherpa-onnx-streaming-paraformer-bilingual-zh-en（仅取 int8 权重，免下 1 GB 全量包；2026-11-29 实际下载核对）
        path: "encoder.int8.onnx",
        sha256: "81a70226a8934e6ed92aa1d4fc486b428b5398e2f2619ed4897b7294cab90e9a",
        size: 165_462_184,
        archive: Archive::Directory {
            dir: "sherpa-onnx-streaming-paraformer-bilingual-zh-en",
            base_url: DEFAULT_STREAMING_PARAFORMER_BASE,
        },
        required: &STREAMING_PARAFORMER_FILES,
        extras: &STREAMING_PARAFORMER_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "kokoro",
        kind: ModelKind::Tts,
        engine: Engine::Kokoro,
        label: "Kokoro 合成 v1.0（中英，8 中文音色）",
        note: "音质自然、整段回答不卡顿；合成 1 秒语音约需 0.5 秒。",
        path: "tts-models/kokoro-multi-lang-v1_0.tar.bz2",
        // 2026-10-26 官方以原文件名重新上传（内容目录不变），2026-11-14 实际下载核对
        sha256: "60703707bc05ccd48d60e1eb723f38b07d6e474795a0b6a588d7220400e0f7a4",
        size: 349_886_476,
        archive: Archive::TarBz2 {
            dir: "kokoro-multi-lang-v1_0",
        },
        required: &[
            "model.onnx",
            KOKORO_FILES[0],
            KOKORO_FILES[1],
            KOKORO_FILES[2],
            KOKORO_FILES[3],
            KOKORO_FILES[4],
            KOKORO_FILES[5],
        ],
        extras: &[],
        voices: Some(Voices {
            default: 50,
            max: 53,
            hint: "45–48 中文女声，49–52 中文男声",
        }),
    },
    ModelSpec {
        id: "kokoro_v11",
        kind: ModelKind::Tts,
        engine: Engine::Kokoro,
        label: "Kokoro 合成 v1.1（中英，100 中文音色）",
        note: "中文音色最多，但合成偏慢（1 秒语音约需 1 秒），慢电脑等待明显。",
        path: "tts-models/kokoro-int8-multi-lang-v1_1.tar.bz2",
        // 2026-10-26 官方以原文件名重新上传（内容目录不变），2026-11-14 实际下载核对
        sha256: "259c9c8bc906d6078e4e0570421885dabb68b539c2f970fcbb890a58eeaf3e9c",
        size: 147_052_523,
        archive: Archive::TarBz2 {
            dir: "kokoro-int8-multi-lang-v1_1",
        },
        required: &[
            "model.int8.onnx",
            KOKORO_FILES[0],
            KOKORO_FILES[1],
            KOKORO_FILES[2],
            KOKORO_FILES[3],
            KOKORO_FILES[4],
            KOKORO_FILES[5],
        ],
        extras: &[],
        voices: Some(Voices {
            default: 3,
            max: 102,
            hint: "3–57 中文女声，58–102 中文男声",
        }),
    },
    ModelSpec {
        id: "matcha_zh_en",
        kind: ModelKind::Tts,
        engine: Engine::Matcha,
        label: "Matcha 合成（中英，极速）",
        note: "合成最快（1 秒语音约 0.04 秒），适合低配电脑；单女声，音质偏平。",
        path: "tts-models/matcha-icefall-zh-en.tar.bz2",
        sha256: "271b804af570400d3bcdcb53bf6e53cc9f75180ee763b9f13eb5eaf2b0d086ef",
        size: 79_033_838,
        archive: Archive::TarBz2 {
            dir: "matcha-icefall-zh-en",
        },
        required: &[
            "model-steps-3.onnx",
            "tokens.txt",
            "lexicon.txt",
            "espeak-ng-data",
            "vocos-16khz-univ.onnx",
        ],
        extras: &[ExtraFile {
            path: "vocoder-models/vocos-16khz-univ.onnx",
            sha256: "b599142a1fb8ff03de3e84ac35ff537c619e56f4267a6fe894851a42844acf9e",
            size: 53_882_848,
        }],
        voices: None,
    },
    ModelSpec {
        id: "melo_tts_zh_en",
        kind: ModelKind::Tts,
        engine: Engine::Vits,
        label: "MeloTTS 中英合成（单女声）",
        note: "中英混着说更自然，适合念英文单词和型号。",
        // k2-fsa/sherpa-onnx tts-models 发布页 vits-melo-tts-zh_en.tar.bz2（2024-11-03 上传，MIT 许可；2026-11-29 实际下载核对）
        path: "tts-models/vits-melo-tts-zh_en.tar.bz2",
        sha256: "e58351ed7149f290a54534538badd4077cdbe6fddc964b24d0bee870415d1514",
        size: 167_006_755,
        archive: Archive::TarBz2 {
            dir: "vits-melo-tts-zh_en",
        },
        required: &MELO_TTS_ZH_EN_FILES,
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "onejev_1_6_0_8b",
        kind: ModelKind::Jev,
        engine: Engine::OneJev,
        label: "OneJev 1.6 · 0.8B（轻量极速，推荐）",
        note: "日常实时语音筛选主力，支持看图质检，免装 Python。",
        path: "OneJev1.6-0.8B.Q8_0.gguf",
        sha256: "1225c4f8d907636c2d4725ae5ca33a2ba32a64e84efc6a09052839790970b3ae",
        size: 811_844_096,
        archive: Archive::Directory {
            dir: "onejev_1_6_0_8b",
            base_url: DEFAULT_ONEJEV_0_8B_BASE,
        },
        required: &ONEJEV_0_8B_FILES,
        extras: &ONEJEV_0_8B_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "onejev_1_6_4b",
        kind: ModelKind::Jev,
        engine: Engine::OneJev,
        label: "OneJev 1.6 · 4B（均衡）",
        note: "适合 8 GB 以上独显或 16 GB 以上内存 Mac，加工反馈与复杂语义更准。",
        path: "OneJev1.6-4B.Q4_K_M.gguf",
        sha256: "8a12b976e7d2ea60fb603720ce07e2ef5e85b9b8a2a5519cb0bf2cc72aacac8d",
        size: 2_708_805_024,
        archive: Archive::Directory {
            dir: "onejev_1_6_4b",
            base_url: DEFAULT_ONEJEV_4B_BASE,
        },
        required: &ONEJEV_4B_FILES,
        extras: &ONEJEV_4B_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "onejev_1_6_9b",
        kind: ModelKind::Jev,
        engine: Engine::OneJev,
        label: "OneJev 1.6 · 9B（高精度）",
        note: "适合高配显卡或大内存 Mac 的离线看图质检；实时语音超时会自动回退主模型。",
        path: "OneJev1.6-9B.Q4_K_M.gguf",
        sha256: "2b3b2007465427fafb5060f0d5172d9c37c2349021f22532ae741fd823f0d738",
        size: 5_629_109_696,
        archive: Archive::Directory {
            dir: "onejev_1_6_9b",
            base_url: DEFAULT_ONEJEV_9B_BASE,
        },
        required: &ONEJEV_9B_FILES,
        extras: &ONEJEV_9B_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "laya_multilingual",
        kind: ModelKind::Jev,
        engine: Engine::Laya,
        label: "Laya 多语言决策（322M）",
        note: "纯文本多语言分诊模型，需额外准备 Python 运行环境。",
        path: "model.safetensors",
        sha256: "9d628fd971b700382ac6f65920a86f149777b2e748e0c955fb3b19695aa8f204",
        size: 643_835_514,
        archive: Archive::Directory {
            dir: "laya_multilingual",
            base_url: DEFAULT_LAYA_BASE,
        },
        required: &LAYA_MULTILINGUAL_FILES,
        extras: &LAYA_MULTILINGUAL_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "qwen3_vl_2b",
        kind: ModelKind::Vision,
        engine: Engine::LlamaVision,
        label: "Qwen3-VL · 2B 本地视觉（推荐）",
        note: "断网看图、认材料与读字，轻量够用；无独显时单张图约数秒。",
        path: "Qwen3VL-2B-Instruct-Q4_K_M.gguf",
        sha256: "089d75c52f4b7ffc56ba998ffc50aae89fcafc755f9e7208aacca281dca6c2ae",
        size: 1_107_409_952,
        archive: Archive::Directory {
            dir: "qwen3_vl_2b",
            base_url: DEFAULT_QWEN3_VL_2B_BASE,
        },
        required: &QWEN3_VL_2B_FILES,
        extras: &QWEN3_VL_2B_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "qwen3_vl_4b",
        kind: ModelKind::Vision,
        engine: Engine::LlamaVision,
        label: "Qwen3-VL · 4B 本地视觉（更准）",
        note: "描述与读字更准，适合 16 GB 以上内存或独显；纯 CPU 明显偏慢。",
        path: "Qwen3VL-4B-Instruct-Q4_K_M.gguf",
        sha256: "66358cb18bb6b3b1b6675aa412c7a88ef01d228f481184d13668e5201c730a0a",
        size: 2_497_281_664,
        archive: Archive::Directory {
            dir: "qwen3_vl_4b",
            base_url: DEFAULT_QWEN3_VL_4B_BASE,
        },
        required: &QWEN3_VL_4B_FILES,
        extras: &QWEN3_VL_4B_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: XIAOZHI_NOTO_V1_FULL_ID,
        kind: ModelKind::Font,
        engine: Engine::XiaozhiFont,
        label: "小智全量补字库（48,662 字）",
        note: "覆盖简繁日韩泰阿生僻字（如“椴”“𠮷”），小智显示缺字时由服务端按句补发。",
        path: "noto-v1-full.tar.gz",
        sha256: "1fd0097a449856a34476cb4c8653f9bea276c632b231c4d6ba10eb91b238cdc3",
        size: 17_411_352,
        archive: Archive::TarGz {
            dir: "noto_v1_full",
            base_url: DEFAULT_XIAOZHI_FONTS_BASE,
        },
        required: &XIAOZHI_NOTO_V1_FULL_FILES,
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "qwen3_tts_0_6b",
        kind: ModelKind::Tts,
        engine: Engine::SpeechCppTts,
        label: "Qwen3-TTS 0.6B（高自然度中文）",
        note: "中文自然度与韵律接近云端，9 个原生音色、固定自然语速，免装 Python。",
        path: "Qwen3-TTS-12Hz-0.6B-CustomVoice-Q8_0.gguf",
        sha256: "f606ea3981aa42762b16db9a94826d2d560eb60f0b102001618f40d5a2f78cc6",
        size: 1_213_534_464,
        archive: Archive::Directory {
            dir: "qwen3-tts-0.6b-customvoice",
            base_url: DEFAULT_QWEN3_TTS_0_6B_BASE,
        },
        required: &["Qwen3-TTS-12Hz-0.6B-CustomVoice-Q8_0.gguf"],
        extras: &[],
        voices: Some(Voices {
            default: 0,
            max: 8,
            hint: "0 Vivian 女声（默认），1 Serena 女声，2 Uncle_Fu 老傅男声；方言：3 Dylan 北京口音，4 Eric 四川话；5 Ryan / 6 Aiden 英文男声；7 Ono_Anna 日语女声；8 Sohee 韩语女声",
        }),
    },
    // 2026-11-25 n126：同一 speech.cpp 运行时，比 0.6B 更自然，且接受说话指令，语速靠指令粗调
    ModelSpec {
        id: QWEN3_TTS_1_7B_ID,
        kind: ModelKind::Tts,
        engine: Engine::SpeechCppTts,
        label: "Qwen3-TTS 1.7B（高自然度中文，可调语速）",
        note: "比 0.6B 更自然，9 个原生音色；语速靠说话指令粗调（约 0.55x～1.2x，不精确）；体积约 0.6B 的两倍、合成更慢，免装 Python。",
        path: "Qwen3-TTS-12Hz-1.7B-CustomVoice-Q8_0.gguf",
        sha256: "1bc0ef69547c003507b6536639a6080c8856382f4d0963b15d4475528330592d",
        size: 2_287_780_352,
        archive: Archive::Directory {
            dir: "qwen3-tts-1.7b-customvoice",
            base_url: DEFAULT_QWEN3_TTS_1_7B_BASE,
        },
        required: &["Qwen3-TTS-12Hz-1.7B-CustomVoice-Q8_0.gguf"],
        extras: &[],
        voices: Some(Voices {
            default: 0,
            max: 8,
            hint: "0 Vivian 女声（默认），1 Serena 女声，2 Uncle_Fu 老傅男声；方言：3 Dylan 北京口音，4 Eric 四川话；5 Ryan / 6 Aiden 英文男声；7 Ono_Anna 日语女声；8 Sohee 韩语女声",
        }),
    },
    ModelSpec {
        id: QWEN3_TTS_1_7B_CLONE_ID,
        kind: ModelKind::Tts,
        engine: Engine::AudioCppTts,
        label: "Qwen3-TTS 1.7B 声音克隆（离线复刻）",
        note: "上传 5～20 秒清晰干声即可断网克隆任意人声（如 550W 原声），24 kHz 流式首声约 0.15～0.3 秒；常驻约 5.2 GB 内存，不支持调语速，免装 Python。",
        path: "qwen3-tts-12hz-1.7b-base-q8_0_v2.gguf",
        sha256: "92641a8022d521efd79a5db45e952589b3f2b781680f9abfcf26f075d37b86c6",
        size: 2_695_186_240,
        archive: Archive::Directory {
            dir: "qwen3-tts-1.7b-base-clone",
            base_url: DEFAULT_QWEN3_TTS_1_7B_CLONE_BASE,
        },
        required: &["qwen3-tts-12hz-1.7b-base-q8_0_v2.gguf"],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "zipvoice_distill",
        kind: ModelKind::Tts,
        engine: Engine::ZipVoice,
        label: "ZipVoice Distill（中英快合成）",
        note: "中文节奏自然，提供标准 / 柔和两套女声。注意：权重仅限非商用（CC-BY-NC-4.0）。",
        path: "tts-models/sherpa-onnx-zipvoice-distill-int8-zh-en-emilia.tar.bz2",
        sha256: "77219c8b40f4ee8d73a7f902305ff6c1128ef9b54461c41b4ca6ed890b6c2803",
        size: 109_162_785,
        archive: Archive::TarBz2 {
            dir: "sherpa-onnx-zipvoice-distill-int8-zh-en-emilia",
        },
        required: &[
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "tokens.txt",
            "lexicon.txt",
            "espeak-ng-data",
            "vocos_24khz.onnx",
            "test_wavs/news-female.wav",
            "test_wavs/news-female-2.wav",
        ],
        extras: &[ExtraFile {
            path: "vocoder-models/vocos_24khz.onnx",
            sha256: "bcb3b970e384161c4d634f0bb9e999ff1c471b34c9bc0b1049a5014065ed3cc0",
            size: 54_157_409,
        }],
        voices: Some(Voices {
            default: 0,
            max: 1,
            hint: "0 标准新闻女声（默认），1 柔和新闻女声",
        }),
    },
    ModelSpec {
        id: "moss_vits",
        kind: ModelKind::Tts,
        engine: Engine::Vits,
        label: "MOSS 原声（流浪地球，VITS）",
        note: "电影 MOSS 声线，合成快（1 秒语音约 0.2 秒）；小样本电影台词微调模型，生僻字音偶有生硬，16 kHz 单音色、只念中文，安装后另占约 115 MB 派生文件。注意：权重仅限非商用。",
        // OpenMOSS/moss-vits-onnx-model（2023-09-09 提交，2026-11-25 实际下载核对）
        path: "OpenMOSS/moss-vits-onnx-model/resolve/715b76a3fd2b3168fe10be0bdfa0ed9977515030/moss.onnx",
        sha256: "8d60b3217ed0fbd7e63345eaaade01ebb9925892ba784affb2c037ac31802652",
        size: 113_731_226,
        archive: Archive::Directory {
            dir: "moss-vits-zh",
            base_url: HUGGINGFACE_ROOT,
        },
        required: &[
            "moss.onnx",
            "tokens.txt",
            "lexicon.txt",
            "number.fst",
            "date.fst",
            "phone.fst",
        ],
        extras: &MOSS_VITS_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "qwen3_asr_0_6b",
        kind: ModelKind::Asr,
        engine: Engine::Qwen3Asr,
        label: "Qwen3-ASR 0.6B（噪声 / 方言更准）",
        note: "持续机器噪声、方言与专业词识别更准，比 SenseVoice 慢约 5 倍，支持热词。",
        path: "asr-models/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2",
        sha256: "393f8a14e2f5fb96746aaab342997a40641001fbd5bf9592a080a8329178ee96",
        size: 878_702_423,
        archive: Archive::TarBz2 {
            dir: "sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25",
        },
        required: &[
            "conv_frontend.onnx",
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "tokenizer",
        ],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "firered_asr2_ctc",
        kind: ModelKind::Asr,
        engine: Engine::FireRedAsr2Ctc,
        label: "FireRedASR2-CTC（中英备选）",
        note: "中英备选模型，不带标点、英文较弱；一般场景直接用 SenseVoice 即可。",
        path: "asr-models/sherpa-onnx-fire-red-asr2-ctc-zh_en-int8-2026-02-25.tar.bz2",
        sha256: "1da8b737ecc5e29f36759a4460c754863e7c919a4ba325aea187331fbfc83274",
        size: 520_516_278,
        archive: Archive::TarBz2 {
            dir: "sherpa-onnx-fire-red-asr2-ctc-zh_en-int8-2026-02-25",
        },
        required: &["model.int8.onnx", "tokens.txt"],
        extras: &[],
        voices: None,
    },
    ModelSpec {
        id: "qwen3_5_2b",
        kind: ModelKind::Vision,
        engine: Engine::LlamaVision,
        label: "Qwen3.5 · 2B 本地视觉",
        note: "新一代 2B 视觉模型，认材料与铭牌读字比 Qwen3-VL 同档更准。",
        path: "Qwen3.5-2B-Q4_K_M.gguf",
        sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
        size: 1_280_835_840,
        archive: Archive::Directory {
            dir: "qwen3.5-2b-q4_k_m",
            base_url: DEFAULT_QWEN3_5_2B_BASE,
        },
        required: &QWEN3_5_2B_FILES,
        extras: &QWEN3_5_2B_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "qwen3_5_4b",
        kind: ModelKind::Vision,
        engine: Engine::LlamaVision,
        label: "Qwen3.5 · 4B 本地视觉（高精度）",
        note: "复杂工件、模糊标签与中英细节更稳，适合 16 GB 以上内存或独显。",
        path: "Qwen3.5-4B-Q4_K_M.gguf",
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        size: 2_740_937_888,
        archive: Archive::Directory {
            dir: "qwen3.5-4b-q4_k_m",
            base_url: DEFAULT_QWEN3_5_4B_BASE,
        },
        required: &QWEN3_5_4B_FILES,
        extras: &QWEN3_5_4B_EXTRAS,
        voices: None,
    },
    ModelSpec {
        id: "kws_zipformer_zh",
        kind: ModelKind::Kws,
        engine: Engine::Kws,
        label: "命令词抗噪",
        note: "监听“停 / 停下 / 急停 / 退下 / 退一下 / 再见”，噪声大听错短命令时纠偏；长句仍以识别为准。",
        path: "kws-models/sherpa-onnx-kws-zipformer-wenetspeech-3.3M-2024-01-01.tar.bz2",
        // 2026-11-15 实际下载核对
        sha256: "b2f7c89690dc8ce4c6ed6afeab7cd800c36ad1421fb6b6302b4a4b194cf7f35f",
        size: 32_654_866,
        archive: Archive::TarBz2 {
            dir: "sherpa-onnx-kws-zipformer-wenetspeech-3.3M-2024-01-01",
        },
        required: &[
            "encoder-epoch-12-avg-2-chunk-16-left-64.int8.onnx",
            "decoder-epoch-12-avg-2-chunk-16-left-64.onnx",
            "joiner-epoch-12-avg-2-chunk-16-left-64.int8.onnx",
            "tokens.txt",
        ],
        extras: &[],
        voices: None,
    },
];

pub fn spec(id: &str) -> Option<&'static ModelSpec> {
    CATALOG.iter().find(|spec| spec.id == id)
}

/// 指定类别中的模型（id 不存在或类别不符时为空）。
pub fn spec_of(id: &str, kind: ModelKind) -> Option<&'static ModelSpec> {
    spec(id).filter(|spec| spec.kind == kind)
}

/// 目录模型里文件装到哪（相对模型目录）：HuggingFace 仓库限定路径 `<组织>/<仓库>/resolve/<修订>/<文件>`
/// 只留 `<文件>`，其余原样（如 Laya 的 `encoder/config.json`）。
pub fn installed_rel_path(path: &str) -> &str {
    let mut parts = path.splitn(5, '/');
    match (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) {
        (Some(org), Some(repo), Some("resolve"), Some(rev), Some(rest))
            if !org.is_empty() && !repo.is_empty() && !rev.is_empty() && !rest.is_empty() =>
        {
            rest
        }
        _ => path,
    }
}

fn base_name(path: &'static str) -> &'static str {
    path.rsplit('/').next().unwrap_or(path)
}

fn file_name(spec: &ModelSpec) -> &'static str {
    base_name(spec.path)
}

/// 安装后的位置（单文件为文件路径，压缩包为目录）。
pub fn install_path(root: &Path, spec: &ModelSpec) -> PathBuf {
    match spec.archive {
        Archive::File => root.join(file_name(spec)),
        Archive::TarBz2 { dir } | Archive::TarGz { dir, .. } | Archive::Directory { dir, .. } => {
            root.join(dir)
        }
    }
}

fn extra_file_installed(dir: &Path, extra: &ExtraFile) -> bool {
    let file_path = dir.join(installed_rel_path(extra.path));
    let Ok(meta) = file_path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    if meta.len() == extra.size {
        return true;
    }
    let is_config_json = extra.path == "config.json"
        || extra.path.ends_with("/config.json")
        || extra.path.ends_with("_config.json");
    if is_config_json && (2..=65_536).contains(&meta.len()) {
        return fs::read(&file_path)
            .ok()
            .and_then(|bytes| {
                serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes).ok()
            })
            .is_some_and(|obj| !obj.is_empty());
    }
    false
}

/// 模型是否已完整安装。
pub(crate) fn runtime_missing(root: &Path, spec: &ModelSpec) -> bool {
    (spec.engine.uses_speech_runtime() && crate::speech_cpp::resolve_speech_binary(root).is_none())
        || (spec.engine.uses_audiocpp_runtime()
            && crate::audio_cpp::resolve_audiocpp_binary(root).is_none())
        || (spec.engine.uses_llama_runtime() && crate::onejev::resolve_llama_server(root).is_none())
}

pub fn installed(root: &Path, spec: &ModelSpec) -> bool {
    let path = install_path(root, spec);
    match spec.archive {
        Archive::File => path
            .metadata()
            .map(|meta| meta.is_file() && meta.len() == spec.size)
            .unwrap_or(false),
        Archive::TarBz2 { .. } => {
            path.is_dir() && spec.required.iter().all(|item| path.join(item).exists())
        }
        Archive::TarGz { .. } => {
            path.is_dir()
                && spec.required.iter().all(|item| {
                    path.join(item)
                        .metadata()
                        .map(|m| m.is_file() && m.len() > 0)
                        .unwrap_or(false)
                })
        }
        Archive::Directory { .. } => {
            path.is_dir()
                && path
                    .join(installed_rel_path(spec.path))
                    .metadata()
                    .map(|m| m.is_file() && m.len() == spec.size)
                    .unwrap_or(false)
                && spec
                    .extras
                    .iter()
                    .all(|extra| extra_file_installed(&path, extra))
                && spec.required.iter().all(|item| path.join(item).exists())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Progress {
    Downloading {
        done: u64,
        total: u64,
    },
    /// OneJev：正在下载三档共用的推理引擎 llama-server（2026-11-07）
    PreparingRuntime {
        done: u64,
        total: u64,
    },
    /// OneJev：另一档正在安装推理引擎，排队等待（可取消）
    WaitingRuntime,
    Verifying,
    Installing,
    Failed {
        message: String,
    },
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelStatus {
    pub id: &'static str,
    pub kind: ModelKind,
    pub engine: Engine,
    pub label: &'static str,
    pub note: &'static str,
    /// 下载大小（含附加文件）
    pub size: u64,
    /// 是否边说边识别
    pub streaming: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voices: Option<Voices>,
    /// 合成模型能否调语速（仅合成模型有此字段）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_adjustable: Option<bool>,
    pub installed: bool,
    pub runtime_missing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
}

struct Task {
    progress: Progress,
    cancel: Arc<AtomicBool>,
    /// 递增的任务号：旧线程结束时发现已不是当前任务就不改状态
    generation: u64,
}

/// 参数：模型 id 与这次下载的任务号（[`ModelManager::download_tracked`] 返回的那个）。
type InstallHook = Arc<dyn Fn(&'static str, u64) + Send + Sync>;

pub struct ModelManager {
    root: PathBuf,
    fallbacks: Vec<PathBuf>,
    overrides: HashMap<&'static str, PathBuf>,
    tasks: Arc<Mutex<HashMap<&'static str, Task>>>,
    generation: std::sync::atomic::AtomicU64,
    /// 安装最后一步（改名就位）与删除互斥：删除先拿到锁则安装看到取消标志放弃，安装先完成则删除随后删掉（2026-11-07）
    install_lock: Arc<Mutex<()>>,
    /// 模型下载校验并安装就位后的异步通知钩子（用于触发本地 TTS 试听音频后台预缓存）
    on_installed: Arc<Mutex<Option<InstallHook>>>,
}

impl ModelManager {
    /// `root` 为新下载模型的默认写入目录（运行目录下的 `models/`，或免安装便携版同目录 `models/`）。
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            fallbacks: Vec::new(),
            overrides: HashMap::new(),
            tasks: Arc::default(),
            generation: std::sync::atomic::AtomicU64::new(1),
            install_lock: Arc::default(),
            on_installed: Arc::default(),
        }
    }

    pub fn set_on_installed(&self, hook: impl Fn(&'static str, u64) + Send + Sync + 'static) {
        if let Ok(mut slot) = self.on_installed.lock() {
            *slot = Some(Arc::new(hook));
        }
    }

    /// 追加只读回退模型目录：主目录未安装某模型时按序查找，兼容旧安装目录、卸载重装换盘及便携版互切。
    pub fn with_fallback_root(mut self, fallback: PathBuf) -> Self {
        if fallback != self.root && !self.fallbacks.contains(&fallback) {
            self.fallbacks.push(fallback);
        }
        self
    }

    pub fn with_fallback_roots(mut self, fallbacks: impl IntoIterator<Item = PathBuf>) -> Self {
        for fallback in fallbacks {
            self = self.with_fallback_root(fallback);
        }
        self
    }

    /// 为指定模型 id 覆盖存放父目录（例如通过 `MOSS_LAYA_ROOT` 指向 `<path>/models`）。
    pub fn with_root_override(mut self, id: &'static str, custom_root: PathBuf) -> Self {
        self.overrides.insert(id, custom_root);
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 新下载该模型时的目标父目录（只走显式覆盖或主目录，从不写入历史回退目录）。
    pub fn write_root_for(&self, id: &str) -> &Path {
        self.overrides
            .get(id)
            .map(PathBuf::as_path)
            .unwrap_or(&self.root)
    }

    fn candidate_roots_for<'a>(&'a self, id: &str) -> Vec<&'a Path> {
        let mut out: Vec<&'a Path> = Vec::with_capacity(2 + self.fallbacks.len());
        if let Some(ov) = self.overrides.get(id) {
            out.push(ov.as_path());
        }
        if !out.contains(&self.root.as_path()) {
            out.push(self.root.as_path());
        }
        for fb in &self.fallbacks {
            let p = fb.as_path();
            if !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    fn installed_root_for_spec(&self, spec: &ModelSpec) -> Option<&Path> {
        self.candidate_roots_for(spec.id)
            .into_iter()
            .find(|cand| installed(cand, spec))
    }

    /// 模型已安装时返回实际所在父目录（供同目录定位 `.runtime` / `.tts-previews`），未安装时返回下载目标父目录。
    pub fn root_for(&self, id: &str) -> &Path {
        spec(id)
            .and_then(|s| self.installed_root_for_spec(s))
            .unwrap_or_else(|| self.write_root_for(id))
    }

    /// `speech.cpp` 运行时所在的模型根目录：优先已安装的 Qwen3-TTS（0.6B / 1.7B）所在根目录，
    /// 都没装时为 0.6B 的写入根目录（n126 起两档共用同一运行时）。
    pub fn speech_runtime_root(&self) -> &Path {
        CATALOG
            .iter()
            .filter(|spec| spec.engine.uses_speech_runtime())
            .find_map(|spec| self.installed_root_for_spec(spec))
            .unwrap_or_else(|| self.write_root_for("qwen3_tts_0_6b"))
    }

    /// `audio.cpp` 运行时所在的模型根目录：优先已安装的克隆模型所在目录，未安装时指向其写入目录（n131）。
    pub fn audiocpp_runtime_root(&self) -> &Path {
        CATALOG
            .iter()
            .filter(|spec| spec.engine.uses_audiocpp_runtime())
            .find_map(|spec| self.installed_root_for_spec(spec))
            .unwrap_or_else(|| self.write_root_for(QWEN3_TTS_1_7B_CLONE_ID))
    }

    pub fn path_if_installed(&self, id: &str) -> Option<PathBuf> {
        let spec = spec(id)?;
        let root = self.installed_root_for_spec(spec)?;
        Some(install_path(root, spec))
    }

    pub fn status(&self) -> Vec<ModelStatus> {
        let tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        CATALOG
            .iter()
            .map(|spec| {
                let root = self.installed_root_for_spec(spec);
                ModelStatus {
                    id: spec.id,
                    kind: spec.kind,
                    engine: spec.engine,
                    label: spec.label,
                    note: spec.note,
                    size: spec.download_size(),
                    streaming: matches!(
                        spec.engine,
                        Engine::StreamingTransducer
                            | Engine::StreamingParaformer
                            | Engine::SenseVoice
                            | Engine::Qwen3Asr
                            | Engine::FireRedAsr2Ctc
                    ),
                    voices: spec.voices,
                    speed_adjustable: spec.tts_speed_adjustable(),
                    installed: root.is_some(),
                    runtime_missing: root.is_some_and(|root| runtime_missing(root, spec)),
                    progress: tasks.get(spec.id).map(|task| task.progress.clone()),
                }
            })
            .collect()
    }

    /// 这个模型最近一次下载的任务号与进度；没有任务（没下过或已装好）时为 `None`。
    pub fn download_state(&self, id: &str) -> Option<(u64, Progress)> {
        let tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tasks
            .get(id)
            .map(|task| (task.generation, task.progress.clone()))
    }

    pub fn busy(progress: &Progress) -> bool {
        matches!(
            progress,
            Progress::Downloading { .. }
                | Progress::PreparingRuntime { .. }
                | Progress::WaitingRuntime
                | Progress::Verifying
                | Progress::Installing
        )
    }

    /// 本进程管理的所有模型目录（默认目录 + 外置覆盖目录 + 回退目录，去重）。
    pub fn all_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.root.clone()];
        for root in self.overrides.values().chain(self.fallbacks.iter()) {
            if !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        roots
    }

    /// 清理上次运行中途退出（强关、崩溃、断电）留下的半截文件：`.download/`、`.extract-*`、`.trash-*`。
    /// 只在没有下载任务时执行（桌面启动时调用）；返回清掉的条目数（2026-11-07）。
    pub fn clean_leftovers(&self) -> usize {
        let idle = self
            .tasks
            .lock()
            .map(|tasks| !tasks.values().any(|task| Self::busy(&task.progress)))
            .unwrap_or(false);
        if !idle {
            return 0;
        }
        let mut removed = 0;
        for root in self.all_roots() {
            let Ok(entries) = fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !(name == ".download"
                    || name.starts_with(".extract-")
                    || name.starts_with(".trash-"))
                {
                    continue;
                }
                let path = entry.path();
                let is_real_dir = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir());
                let result = if is_real_dir {
                    fs::remove_dir_all(&path)
                } else {
                    fs::remove_file(&path)
                };
                if result.is_ok() {
                    removed += 1;
                }
            }
        }
        removed
    }

    /// 同一目录下是否还有已安装或正在下载且需要 llama.cpp / speech.cpp 运行时的模型。
    fn runtime_still_needed(&self, root: &Path, uses_runtime: impl Fn(Engine) -> bool) -> bool {
        let tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        CATALOG
            .iter()
            .filter(|spec| uses_runtime(spec.engine))
            .any(|spec| {
                installed(root, spec)
                    || (self.write_root_for(spec.id) == root
                        && tasks
                            .get(spec.id)
                            .is_some_and(|task| Self::busy(&task.progress)))
            })
    }

    fn onejev_still_needed(&self, root: &Path) -> bool {
        self.runtime_still_needed(root, Engine::uses_llama_runtime)
    }

    fn speech_still_needed(&self, root: &Path) -> bool {
        self.runtime_still_needed(root, Engine::uses_speech_runtime)
    }

    fn audiocpp_still_needed(&self, root: &Path) -> bool {
        self.runtime_still_needed(root, Engine::uses_audiocpp_runtime)
    }

    /// 开始下载（后台线程）。`base` 为发布地址或镜像。
    pub fn download(&self, id: &str, base: &str) -> Result<(), String> {
        self.download_tracked(id, base).map(|_| ())
    }

    pub fn download_tracked(&self, id: &str, base: &str) -> Result<u64, String> {
        let spec = *spec(id).ok_or_else(|| format!("未知模型：{id}"))?;
        self.start_download(spec, base, self.write_root_for(id).to_path_buf(), false)
    }

    pub fn repair_runtime(&self, id: &str, base: &str) -> Result<u64, String> {
        let spec = *spec(id).ok_or_else(|| format!("未知模型：{id}"))?;
        if !(spec.engine.uses_llama_runtime()
            || spec.engine.uses_speech_runtime()
            || spec.engine.uses_audiocpp_runtime())
        {
            return Err("这个模型没有独立的推理组件".into());
        }
        let root = self.installed_root_for_spec(&spec).ok_or("请先下载模型")?;
        self.start_download(spec, base, root.to_path_buf(), true)
    }

    /// 与 [`download`](Self::download) 相同，但使用给定的清单项（测试用）。
    pub fn download_spec(&self, spec: ModelSpec, base: &str) -> Result<(), String> {
        self.start_download(
            spec,
            base,
            self.write_root_for(spec.id).to_path_buf(),
            false,
        )
        .map(|_| ())
    }

    fn start_download(
        &self,
        spec: ModelSpec,
        base: &str,
        root: PathBuf,
        runtime_only: bool,
    ) -> Result<u64, String> {
        let trimmed_base = base.trim().trim_end_matches('/');
        if !(trimmed_base.starts_with("https://") || trimmed_base.starts_with("http://"))
            || trimmed_base.contains(char::is_whitespace)
        {
            return Err("下载地址必须以 http:// 或 https:// 开头".into());
        }
        let candidate_bases = resolve_download_bases(&spec, trimmed_base);
        let cancel = Arc::new(AtomicBool::new(false));
        let generation = self.generation.fetch_add(1, Ordering::SeqCst);
        {
            let mut tasks = self.tasks.lock().map_err(|_| "内部错误".to_owned())?;
            if tasks
                .get(spec.id)
                .is_some_and(|task| Self::busy(&task.progress))
            {
                return Err("该模型正在下载".into());
            }
            tasks.insert(
                spec.id,
                Task {
                    progress: if runtime_only {
                        Progress::WaitingRuntime
                    } else {
                        Progress::Downloading {
                            done: 0,
                            total: spec.download_size(),
                        }
                    },
                    cancel: cancel.clone(),
                    generation,
                },
            );
        }
        let tasks = self.tasks.clone();
        let install_lock = self.install_lock.clone();
        let on_installed = self.on_installed.clone();
        std::thread::Builder::new()
            .name(format!("model-download-{}", spec.id))
            .spawn(move || {
                let report = |progress: Progress| {
                    if let Ok(mut tasks) = tasks.lock()
                        && let Some(task) = tasks.get_mut(spec.id)
                        && task.generation == generation
                        && !matches!(task.progress, Progress::Cancelled)
                    {
                        task.progress = progress;
                    }
                };
                let result = if runtime_only {
                    prepare_model_runtime(
                        &root,
                        spec.engine,
                        candidate_bases.first().map(String::as_str),
                        &cancel,
                        &report,
                    )
                } else {
                    run_download(
                        &root,
                        &spec,
                        &candidate_bases,
                        generation,
                        &cancel,
                        &install_lock,
                        &report,
                    )
                };
                let mut notify_installed = false;
                if let Ok(mut tasks) = tasks.lock()
                    && let Some(task) = tasks.get(spec.id)
                    && task.generation == generation
                {
                    match result {
                        // 安装完成：去掉任务，状态由“已安装”体现
                        Ok(()) => {
                            tasks.remove(spec.id);
                            notify_installed = true;
                        }
                        Err(message) if !cancel.load(Ordering::SeqCst) => {
                            if let Some(task) = tasks.get_mut(spec.id) {
                                task.progress = Progress::Failed { message };
                            }
                        }
                        Err(_) => {}
                    }
                }
                if notify_installed
                    && let Ok(slot) = on_installed.lock()
                    && let Some(hook) = slot.clone()
                {
                    hook(spec.id, generation);
                }
            })
            .map_err(|error| {
                if let Ok(mut tasks) = self.tasks.lock()
                    && tasks
                        .get(spec.id)
                        .is_some_and(|task| task.generation == generation)
                {
                    tasks.remove(spec.id);
                }
                format!("创建下载线程失败：{error}")
            })?;
        Ok(generation)
    }

    pub fn cancel(&self, id: &str) {
        self.cancel_owned(id, None);
    }

    pub fn cancel_generation(&self, id: &str, generation: u64) {
        self.cancel_owned(id, Some(generation));
    }

    fn cancel_owned(&self, id: &str, generation: Option<u64>) {
        if let Ok(mut tasks) = self.tasks.lock()
            && let Some(task) = tasks.get_mut(id)
            && generation.is_none_or(|id| id == task.generation)
            && Self::busy(&task.progress)
        {
            task.cancel.store(true, Ordering::SeqCst);
            task.progress = Progress::Cancelled;
        }
    }

    /// 删除当前正在使用的模型副本（下载中时先取消）。
    ///
    /// 按候选目录顺序只删除第一个已安装的副本（与 [`path_if_installed`](Self::path_if_installed) 一致），
    /// 其余只读回退目录里的同名副本保持不动。
    /// 先把模型整体改名到 `.trash-*` 再删：文件被占用时改名失败、模型原样保留，不会留下删了一半的目录；
    /// 改名后删不掉的残留在下次启动时由 [`clean_leftovers`](Self::clean_leftovers) 清掉。
    /// 删掉同目录最后一档 OneJev 时，一并删除 MOSS 自动下载的推理引擎（2026-11-07）。
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let spec = spec(id).ok_or_else(|| format!("未知模型：{id}"))?;
        self.cancel(id);
        let cands: Vec<PathBuf> = self
            .candidate_roots_for(spec.id)
            .into_iter()
            .map(Path::to_path_buf)
            .collect();
        let removed_root = {
            let _guard = self
                .install_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Ok(mut tasks) = self.tasks.lock() {
                tasks.remove(spec.id);
            }
            let target = cands
                .iter()
                .find(|root| installed(root, spec))
                .or_else(|| {
                    cands
                        .iter()
                        .find(|root| fs::symlink_metadata(install_path(root, spec)).is_ok())
                })
                .cloned();
            if let Some(ref root) = target {
                remove_installed(root, spec)?;
            }
            target
        };
        let root = removed_root.unwrap_or_else(|| self.write_root_for(spec.id).to_path_buf());
        if spec.kind == ModelKind::Tts {
            crate::tts_voices::remove_model_previews(&root, spec.id);
        }
        if spec.engine.uses_llama_runtime() && !self.onejev_still_needed(&root) {
            crate::onejev::remove_managed_runtime(&root)?;
        }
        if spec.engine.uses_speech_runtime() && !self.speech_still_needed(&root) {
            crate::speech_cpp::remove_managed_runtime(&root)?;
        }
        if spec.engine.uses_audiocpp_runtime() && !self.audiocpp_still_needed(&root) {
            crate::audio_cpp::remove_managed_runtime(&root)?;
        }
        Ok(())
    }
}

/// 把已安装的模型改名到回收目录后删除；不存在时视为成功。
fn remove_installed(root: &Path, spec: &ModelSpec) -> Result<(), String> {
    let path = install_path(root, spec);
    if fs::symlink_metadata(&path).is_err() {
        return Ok(());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let trash = root.join(format!(".trash-{}-{stamp}", spec.id));
    fs::rename(&path, &trash).map_err(|error| {
        format!("删除失败（模型文件可能正被其他程序占用，关闭后重试）：{error}")
    })?;
    let is_real_dir = fs::symlink_metadata(&trash).is_ok_and(|m| m.file_type().is_dir());
    let _ = if is_real_dir {
        fs::remove_dir_all(&trash)
    } else {
        fs::remove_file(&trash)
    };
    Ok(())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 一个要下载的文件（模型本体或附加文件）。
struct Item {
    path: &'static str,
    sha256: &'static str,
    size: u64,
}

fn hf_mirror_for(base_url: &str) -> String {
    match base_url.strip_prefix("https://huggingface.co") {
        Some(suffix) => format!("https://hf-mirror.com{suffix}"),
        None => DEFAULT_LAYA_MIRROR_BASE.to_owned(),
    }
}

/// 为给定模型解析下载候选地址列表（主地址 + 镜像兜底）。
/// `Archive::Directory`（如 HuggingFace 上的 `OneJev` / `laya_multilingual`）不与 sherpa-onnx GitHub Release 混用路径。
fn resolve_download_bases(spec: &ModelSpec, trimmed_base: &str) -> Vec<String> {
    match spec.archive {
        // 不在 HuggingFace 上的目录模型（GitHub raw 上的 Silero v6.2）：HF 镜像对它没用；
        // 用户配的是 GitHub 加速前缀（如 `https://ghfast.top/https://github.com/...`）就给原地址也套上，再兜底原地址
        Archive::Directory { base_url, .. } if !base_url.starts_with("https://huggingface.co") => {
            if is_loopback_test_base(trimmed_base) {
                return vec![trimmed_base.to_owned()];
            }
            let mut bases = Vec::new();
            if let Some(at) = trimmed_base.find("https://github.com").filter(|&at| at > 0) {
                bases.push(format!("{}{base_url}", &trimmed_base[..at]));
            }
            bases.push(base_url.to_owned());
            bases
        }
        Archive::Directory { base_url, .. } => {
            let mirror_url = hf_mirror_for(base_url);
            let mut bases = if trimmed_base == DEFAULT_BASE {
                vec![base_url.to_owned(), mirror_url]
            } else if trimmed_base.contains("k2-fsa/sherpa-onnx") {
                // 用户填写的是 sherpa-onnx GitHub 发布镜像：目录模型优先走对应仓库的 HF 国内镜像，再兜底官方 HF
                vec![mirror_url, base_url.to_owned()]
            } else if let Some(suffix) = base_url.strip_prefix("https://huggingface.co")
                && !trimmed_base.contains("/resolve/")
                && (trimmed_base.contains("hf-mirror") || trimmed_base.contains("huggingface"))
            {
                let rewritten = format!("{trimmed_base}{suffix}");
                if rewritten == base_url {
                    vec![rewritten, mirror_url]
                } else {
                    vec![rewritten, base_url.to_owned()]
                }
            } else if trimmed_base == base_url {
                vec![base_url.to_owned(), mirror_url]
            } else if trimmed_base == mirror_url {
                vec![mirror_url, base_url.to_owned()]
            } else {
                vec![trimmed_base.to_owned()]
            };
            if spec.id == QWEN3_TTS_1_7B_CLONE_ID
                && !is_loopback_test_base(trimmed_base)
                && (bases.contains(&base_url.to_owned())
                    || bases.contains(&hf_mirror_for(base_url)))
                && !bases
                    .iter()
                    .any(|b| b == MODELSCOPE_QWEN3_TTS_1_7B_CLONE_BASE)
            {
                // 国内镜像优先时把魔搭 ModelScope 排在直连 HuggingFace 之前作为第二国内回退源
                if bases.first().is_some_and(|b| b.contains("hf-mirror")) {
                    bases.insert(1, MODELSCOPE_QWEN3_TTS_1_7B_CLONE_BASE.to_owned());
                } else {
                    bases.push(MODELSCOPE_QWEN3_TTS_1_7B_CLONE_BASE.to_owned());
                }
            }
            bases
        }
        Archive::TarGz { base_url, .. } => {
            if trimmed_base == DEFAULT_BASE
                || trimmed_base == base_url
                || trimmed_base.contains("k2-fsa/sherpa-onnx")
                || trimmed_base.contains("hf-mirror")
                || trimmed_base.contains("huggingface")
            {
                vec![base_url.to_owned()]
            } else if is_loopback_test_base(trimmed_base) {
                vec![trimmed_base.to_owned()]
            } else {
                vec![trimmed_base.to_owned(), base_url.to_owned()]
            }
        }
        _ => vec![trimmed_base.to_owned()],
    }
}

pub(crate) fn is_loopback_test_base(base: &str) -> bool {
    base.starts_with("http://127.0.0.1")
        || base.starts_with("http://localhost")
        || base.starts_with("http://[::1]")
}

fn prepare_model_runtime(
    root: &Path,
    engine: Engine,
    mirror: Option<&str>,
    cancel: &AtomicBool,
    report: &dyn Fn(Progress),
) -> Result<(), String> {
    let progress = |progress| match progress {
        crate::onejev::RuntimeProgress::Waiting => report(Progress::WaitingRuntime),
        crate::onejev::RuntimeProgress::Downloading { done, total } => {
            report(Progress::PreparingRuntime { done, total })
        }
    };
    if engine.uses_llama_runtime() {
        crate::onejev::ensure_llama_runtime(root, mirror, cancel, &progress)?;
    } else if engine.uses_speech_runtime() {
        crate::speech_cpp::ensure_speech_runtime(root, mirror, cancel, &progress)?;
    } else if engine.uses_audiocpp_runtime() {
        crate::audio_cpp::ensure_audiocpp_runtime(root, mirror, cancel, &progress)?;
    }
    Ok(())
}

fn run_download(
    root: &Path,
    spec: &ModelSpec,
    bases: &[String],
    generation: u64,
    cancel: &AtomicBool,
    install_lock: &Mutex<()>,
    report: &dyn Fn(Progress),
) -> Result<(), String> {
    let staging = root.join(".download");
    fs::create_dir_all(&staging).map_err(|error| format!("创建下载目录失败：{error}"))?;
    let items: Vec<Item> = std::iter::once(Item {
        path: spec.path,
        sha256: spec.sha256,
        size: spec.size,
    })
    .chain(spec.extras.iter().map(|extra| Item {
        path: extra.path,
        sha256: extra.sha256,
        size: extra.size,
    }))
    .collect();
    let staged: Vec<PathBuf> = items
        .iter()
        .enumerate()
        // 文件名带任务号：取消后立刻重下时，旧线程收尾不会删掉新任务的临时文件
        .map(|(idx, item)| {
            staging.join(format!(
                "{}-{generation}-{idx}-{}",
                spec.id,
                base_name(item.path)
            ))
        })
        .collect();
    let total = spec.download_size();
    let result = (|| {
        if !bases.iter().any(|b| is_loopback_test_base(b)) {
            prepare_model_runtime(
                root,
                spec.engine,
                bases.first().map(String::as_str),
                cancel,
                report,
            )?;
            report(Progress::Downloading { done: 0, total });
        }
        let mut offset = 0;
        for (item, dest) in items.iter().zip(&staged) {
            let progress = |done: u64| {
                report(Progress::Downloading {
                    done: offset + done,
                    total,
                })
            };
            let urls: Vec<String> = bases
                .iter()
                .map(|base| format!("{base}/{}", item.path))
                .collect();
            fetch(item, &urls, dest, cancel, &progress)?;
            offset += item.size;
        }
        report(Progress::Verifying);
        report(Progress::Installing);
        install(
            root,
            spec,
            &staged[0],
            &staged[1..],
            generation,
            cancel,
            install_lock,
        )
    })();
    for dest in &staged {
        let _ = fs::remove_file(dest);
        let mut part_name = dest.file_name().map(|n| n.to_owned()).unwrap_or_default();
        part_name.push(".part");
        let _ = fs::remove_file(dest.with_file_name(part_name));
    }
    result
}

/// 模型下载重定向目标主机黑名单（防 SSRF：拦截本机/局域网域名与一切非公网单播 IP，不得与明文 HTTP 局域网白名单混用）。
fn is_blocked_redirect_host(host: &str) -> bool {
    let clean = host.trim().trim_matches(['[', ']']).trim_end_matches('.');
    if clean.is_empty() {
        return true;
    }
    let lower = clean.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = clean.parse::<std::net::IpAddr>() {
        return !moss_ai_protocol::ssrf::is_public_ip(ip);
    }
    false
}

pub(crate) fn safe_model_redirect_policy(
    initial_loopback: bool,
    initial_https: bool,
) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("重定向次数过多");
        }
        let next = attempt.url();
        if initial_https && next.scheme() != "https" {
            return attempt.error("禁止从 HTTPS 降级重定向到非加密地址");
        }
        if !matches!(next.scheme(), "https" | "http") {
            return attempt.error("不支持的重定向协议");
        }
        let Some(host) = next.host_str() else {
            return attempt.error("重定向地址缺少主机名");
        };
        if !initial_loopback && is_blocked_redirect_host(host) {
            return attempt.error("禁止重定向到本机或局域网地址");
        }
        attempt.follow()
    })
}

fn fetch(
    item: &Item,
    urls: &[String],
    dest: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> Result<(), String> {
    fetch_resumable(urls, item.sha256, item.size, dest, cancel, progress)
}

/// 压缩包内的路径是否安全（相对路径、无 `..`）。
pub(crate) fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

/// 安装最后一步：持锁复核取消标志后把成品改名就位（与 [`ModelManager::delete`] 互斥）。
fn place(
    install_lock: &Mutex<()>,
    cancel: &AtomicBool,
    from: &Path,
    target: &Path,
    is_dir: bool,
) -> Result<(), String> {
    let _guard = install_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cancel.load(Ordering::SeqCst) {
        return Err("已取消".to_owned());
    }
    let _ = if is_dir {
        fs::remove_dir_all(target)
    } else {
        fs::remove_file(target)
    };
    fs::rename(from, target).map_err(|error| format!("安装失败：{error}"))
}

fn install(
    root: &Path,
    spec: &ModelSpec,
    part: &Path,
    extras: &[PathBuf],
    generation: u64,
    cancel: &AtomicBool,
    install_lock: &Mutex<()>,
) -> Result<(), String> {
    let target = install_path(root, spec);
    match spec.archive {
        Archive::File => place(install_lock, cancel, part, &target, false),
        Archive::TarBz2 { dir } => {
            let extract = root.join(format!(".extract-{}-{generation}", spec.id));
            let _ = fs::remove_dir_all(&extract);
            fs::create_dir_all(&extract).map_err(|error| format!("创建解压目录失败：{error}"))?;
            let result = (|| {
                let file =
                    fs::File::open(part).map_err(|error| format!("读取压缩包失败：{error}"))?;
                let mut archive =
                    tar::Archive::new(bzip2::read::BzDecoder::new(std::io::BufReader::new(file)));
                let entries = archive.entries().map_err(|_| "压缩包无法读取".to_owned())?;
                for entry in entries {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("已取消".to_owned());
                    }
                    let mut entry = entry.map_err(|_| "压缩包已损坏".to_owned())?;
                    let path = entry
                        .path()
                        .map_err(|_| "压缩包路径无效".to_owned())?
                        .into_owned();
                    if !safe_relative(&path) {
                        return Err(format!("压缩包含不安全的路径：{}", path.display()));
                    }
                    let kind = entry.header().entry_type();
                    if !(kind.is_file() || kind.is_dir()) {
                        // 链接等特殊条目一律跳过
                        continue;
                    }
                    if !entry
                        .unpack_in(&extract)
                        .map_err(|error| format!("解压失败：{error}"))?
                    {
                        return Err(format!("压缩包含不安全的路径：{}", path.display()));
                    }
                }
                let unpacked = extract.join(dir);
                // 附加文件放进模型目录（已校验）
                for (extra, file) in spec.extras.iter().zip(extras) {
                    fs::create_dir_all(&unpacked).map_err(|error| format!("安装失败：{error}"))?;
                    fs::rename(file, unpacked.join(base_name(extra.path)))
                        .map_err(|error| format!("安装失败：{error}"))?;
                }
                if let Some(missing) = spec
                    .required
                    .iter()
                    .find(|item| !unpacked.join(item).exists())
                {
                    return Err(format!("压缩包缺少 {missing}"));
                }
                place(install_lock, cancel, &unpacked, &target, true)
            })();
            let _ = fs::remove_dir_all(&extract);
            result
        }
        Archive::TarGz { dir, .. } => {
            let extract = root.join(format!(".extract-{}-{generation}", spec.id));
            let _ = fs::remove_dir_all(&extract);
            let unpacked = extract.join(dir);
            fs::create_dir_all(&unpacked).map_err(|error| format!("创建解压目录失败：{error}"))?;
            let result = (|| {
                let file =
                    fs::File::open(part).map_err(|error| format!("读取压缩包失败：{error}"))?;
                let mut archive =
                    tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(file)));
                let entries = archive.entries().map_err(|_| "压缩包无法读取".to_owned())?;
                for entry in entries {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("已取消".to_owned());
                    }
                    let mut entry = entry.map_err(|_| "压缩包已损坏".to_owned())?;
                    let path = entry
                        .path()
                        .map_err(|_| "压缩包路径无效".to_owned())?
                        .into_owned();
                    if !safe_relative(&path) {
                        return Err(format!("压缩包含不安全的路径：{}", path.display()));
                    }
                    let kind = entry.header().entry_type();
                    if !(kind.is_file() || kind.is_dir()) {
                        continue;
                    }
                    if kind.is_dir()
                        && !path
                            .components()
                            .any(|component| matches!(component, Component::Normal(_)))
                    {
                        continue;
                    }
                    if !entry
                        .unpack_in(&unpacked)
                        .map_err(|error| format!("解压失败：{error}"))?
                    {
                        return Err(format!("压缩包含不安全的路径：{}", path.display()));
                    }
                }
                for (extra, file) in spec.extras.iter().zip(extras) {
                    fs::rename(file, unpacked.join(base_name(extra.path)))
                        .map_err(|error| format!("安装失败：{error}"))?;
                }
                if let Some(missing) = spec.required.iter().find(|item| {
                    !unpacked
                        .join(item)
                        .metadata()
                        .map(|m| m.is_file() && m.len() > 0)
                        .unwrap_or(false)
                }) {
                    return Err(format!("压缩包缺少 {missing}"));
                }
                place(install_lock, cancel, &unpacked, &target, true)
            })();
            let _ = fs::remove_dir_all(&extract);
            result
        }
        Archive::Directory { dir, .. } => {
            let extract = root.join(format!(".extract-{}-{generation}", spec.id));
            let _ = fs::remove_dir_all(&extract);
            fs::create_dir_all(&extract).map_err(|error| format!("创建安装目录失败：{error}"))?;
            let result = (|| {
                let unpacked = extract.join(dir);
                let all_files = std::iter::once((spec.path, part)).chain(
                    spec.extras
                        .iter()
                        .map(|e| e.path)
                        .zip(extras.iter().map(PathBuf::as_path)),
                );
                for (rel_path, src_part) in all_files {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("已取消".to_owned());
                    }
                    let rel = Path::new(installed_rel_path(rel_path));
                    if !safe_relative(rel) {
                        return Err(format!("模型包含不安全的路径：{}", rel.display()));
                    }
                    let dest = unpacked.join(rel);
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent).map_err(|error| format!("安装失败：{error}"))?;
                    }
                    fs::rename(src_part, &dest).map_err(|error| format!("安装失败：{error}"))?;
                }
                if let Some(missing) = spec
                    .required
                    .iter()
                    .find(|item| !unpacked.join(item).exists())
                {
                    return Err(format!("模型目录缺少 {missing}"));
                }
                place(install_lock, cancel, &unpacked, &target, true)
            })();
            let _ = fs::remove_dir_all(&extract);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::fake_http::serve_once;

    #[test]
    fn github_hosted_directory_models_ignore_huggingface_mirrors() {
        let silero = spec("silero_vad_v6").unwrap();
        let Archive::Directory { base_url, .. } = silero.archive else {
            panic!("silero_vad_v6 是目录模型");
        };
        // 默认与 HF 镜像：只有 GitHub raw 原地址（不会落到 Laya 的镜像上）
        assert_eq!(
            resolve_download_bases(silero, DEFAULT_BASE),
            vec![base_url.to_owned()]
        );
        assert_eq!(
            resolve_download_bases(silero, "https://hf-mirror.com"),
            vec![base_url.to_owned()]
        );
        // GitHub 加速前缀：先走加速，再兜底原地址
        assert_eq!(
            resolve_download_bases(
                silero,
                "https://ghfast.top/https://github.com/k2-fsa/sherpa-onnx/releases/download"
            ),
            vec![
                format!("https://ghfast.top/{base_url}"),
                base_url.to_owned()
            ]
        );
        // HuggingFace 上的目录模型仍是“原地址 + HF 国内镜像”
        let laya = spec("laya_multilingual").unwrap();
        assert_eq!(resolve_download_bases(laya, DEFAULT_BASE).len(), 2);
    }

    fn tar_bz2(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (path, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_entry_type(tar::EntryType::Regular);
            // 直接写入名字字段，允许构造含 `..` 的恶意条目
            let name = path.as_bytes();
            header.as_old_mut().name[..name.len()].copy_from_slice(name);
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn sha(bytes: &[u8]) -> &'static str {
        Box::leak(hex(&Sha256::digest(bytes)).into_boxed_str())
    }

    fn spec_for(
        bytes: &[u8],
        archive: Archive,
        path: &'static str,
        required: &'static [&'static str],
    ) -> ModelSpec {
        ModelSpec {
            id: "test",
            kind: ModelKind::Tts,
            engine: Engine::Matcha,
            label: "测试",
            note: "",
            path,
            sha256: sha(bytes),
            size: bytes.len() as u64,
            archive,
            required,
            extras: &[],
            voices: None,
        }
    }

    fn wait(manager: &ModelManager) -> Option<Progress> {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let progress = manager
                .tasks
                .lock()
                .unwrap()
                .get("test")
                .map(|task| task.progress.clone());
            match &progress {
                Some(progress) if ModelManager::busy(progress) => {}
                _ => return progress,
            }
            assert!(std::time::Instant::now() < deadline, "下载未结束");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn archive_is_verified_extracted_and_installed() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().join("models"));
        let bytes = tar_bz2(&[
            ("pkg/model.onnx", b"model"),
            ("pkg/tokens.txt", b"a 1"),
            ("pkg/sub/x.txt", b"x"),
        ]);
        let spec = spec_for(
            &bytes,
            Archive::TarBz2 { dir: "pkg" },
            "tts-models/pkg.tar.bz2",
            &["model.onnx", "tokens.txt", "sub"],
        );
        let (url, requests) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/octet-stream\r\n",
            bytes,
        );
        manager.download_spec(spec, &format!("{url}/")).unwrap();
        assert_eq!(wait(&manager), None, "成功后任务移除");
        assert!(
            requests
                .recv()
                .unwrap()
                .head
                .starts_with("GET /tts-models/pkg.tar.bz2 ")
        );
        let root = dir.path().join("models");
        assert!(installed(&root, &spec));
        assert_eq!(fs::read(root.join("pkg/sub/x.txt")).unwrap(), b"x");
        assert!(!root.join(".extract-test").exists());
        assert!(
            fs::read_dir(root.join(".download"))
                .unwrap()
                .next()
                .is_none(),
            "临时文件已清理"
        );
    }

    /// 按清单造出“已安装”的模型（大文件用 set_len 生成稀疏文件，不真的写入数据）。
    fn fake_install(root: &Path, spec: &ModelSpec) {
        let path = install_path(root, spec);
        let sized = |file: PathBuf, size: u64| {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::File::create(&file).unwrap().set_len(size).unwrap();
        };
        match spec.archive {
            Archive::File => sized(path, spec.size),
            _ => {
                if matches!(spec.archive, Archive::Directory { .. }) {
                    sized(path.join(installed_rel_path(spec.path)), spec.size);
                    for extra in spec.extras {
                        sized(path.join(installed_rel_path(extra.path)), extra.size);
                    }
                }
                for item in spec.required {
                    if !path.join(item).exists() {
                        sized(path.join(item), 1);
                    }
                }
            }
        }
        assert!(installed(root, spec), "{} 未造成已安装", spec.id);
    }

    /// 2026-11-07：中途退出留下的半截文件启动时清掉；删除先改名到回收目录再删，不留残留。
    #[test]
    fn leftovers_are_cleaned_and_delete_goes_through_trash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("models");
        let laya_root = dir.path().join("external").join("models");
        let manager = ModelManager::new(root.clone())
            .with_root_override("laya_multilingual", laya_root.clone());
        let kokoro = spec("kokoro").unwrap();
        fake_install(&root, kokoro);
        fs::create_dir_all(root.join(".download")).unwrap();
        fs::write(
            root.join(".download").join("onejev_1_6_9b-3-0-x.gguf.part"),
            b"half",
        )
        .unwrap();
        fs::create_dir_all(root.join(".extract-kokoro-7").join("pkg")).unwrap();
        fs::create_dir_all(root.join(".extract-llama-macos-arm64")).unwrap();
        fs::create_dir_all(root.join(".trash-kokoro-1")).unwrap();
        fs::create_dir_all(laya_root.join(".download")).unwrap();
        assert_eq!(manager.clean_leftovers(), 5);
        let left: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(
            left,
            vec![std::ffi::OsString::from(base_name_dir(kokoro))],
            "只剩已安装的模型"
        );
        assert!(!laya_root.join(".download").exists(), "外置目录也清理");

        manager.delete("kokoro").unwrap();
        assert!(!install_path(&root, kokoro).exists());
        assert!(
            fs::read_dir(&root).unwrap().next().is_none(),
            "删除后不留 .trash 残留"
        );
        // 安装最后一步看到取消标志就放弃，不会在删除之后又装回去
        let cancelled = AtomicBool::new(true);
        let staged = dir.path().join("staged");
        fs::create_dir_all(&staged).unwrap();
        assert!(
            place(
                &Mutex::new(()),
                &cancelled,
                &staged,
                &install_path(&root, kokoro),
                true
            )
            .is_err()
        );
        assert!(!install_path(&root, kokoro).exists());
    }

    fn base_name_dir(spec: &ModelSpec) -> &'static str {
        match spec.archive {
            Archive::TarBz2 { dir }
            | Archive::TarGz { dir, .. }
            | Archive::Directory { dir, .. } => dir,
            Archive::File => base_name(spec.path),
        }
    }

    /// 2026-11-07：删掉最后一档 OneJev 时一并删除 MOSS 下载的推理引擎；用户自己放的 llama/ 不动。
    #[test]
    fn deleting_the_last_onejev_removes_the_managed_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("models");
        let manager = ModelManager::new(root.clone());
        let small = spec("onejev_1_6_0_8b").unwrap();
        let mid = spec("onejev_1_6_4b").unwrap();
        fake_install(&root, small);
        fake_install(&root, mid);
        let managed = root.join(".runtime").join("llama-b12167").join("platform");
        fs::create_dir_all(&managed).unwrap();
        fs::write(managed.join("llama-server"), b"bin").unwrap();
        fs::create_dir_all(root.join("llama")).unwrap();
        fs::write(root.join("llama").join("llama-server"), b"user").unwrap();

        manager.delete(mid.id).unwrap();
        assert!(
            managed.join("llama-server").is_file(),
            "还有 0.8B 在用，推理引擎保留"
        );
        manager.delete(small.id).unwrap();
        assert!(
            !root.join(".runtime").exists(),
            "最后一档删掉后推理引擎一起删"
        );
        assert!(
            root.join("llama").join("llama-server").is_file(),
            "用户自备的 llama/ 不动"
        );
        // 删除非 OneJev 模型不影响推理引擎
        fs::create_dir_all(&managed).unwrap();
        manager.delete("kokoro").unwrap();
        assert!(managed.is_dir());
    }

    /// 按请求路径回应的本机 HTTP 服务（每个连接一个请求）。
    fn serve_paths(files: Vec<(&'static str, Vec<u8>)>) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().take(files.len()) {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let body = files
                    .iter()
                    .find(|(name, _)| path == format!("/{name}"))
                    .map(|(_, body)| body.clone());
                let head = match &body {
                    Some(body) => format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    ),
                    None => {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned()
                    }
                };
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&body.unwrap_or_default()).unwrap();
            }
        });
        url
    }

    #[test]
    fn extra_files_are_downloaded_verified_and_placed_in_model_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("models");
        let manager = ModelManager::new(root.clone());
        let archive = tar_bz2(&[("pkg/model.onnx", b"am")]);
        let vocoder = b"vocoder-bytes".to_vec();
        let extras: &'static [ExtraFile] = Box::leak(
            vec![ExtraFile {
                path: "voc/vocos.onnx",
                sha256: sha(&vocoder),
                size: vocoder.len() as u64,
            }]
            .into_boxed_slice(),
        );
        let spec = ModelSpec {
            extras,
            ..spec_for(
                &archive,
                Archive::TarBz2 { dir: "pkg" },
                "tts/pkg.tar.bz2",
                &["model.onnx", "vocos.onnx"],
            )
        };
        let url = serve_paths(vec![
            ("tts/pkg.tar.bz2", archive.clone()),
            ("voc/vocos.onnx", vocoder.clone()),
        ]);
        manager.download_spec(spec, &url).unwrap();
        assert_eq!(
            wait(&manager),
            None,
            "{:?}",
            manager
                .tasks
                .lock()
                .unwrap()
                .get("test")
                .map(|task| task.progress.clone())
        );
        assert!(installed(&root, &spec));
        assert_eq!(fs::read(root.join("pkg/vocos.onnx")).unwrap(), vocoder);
        // 附加文件校验不一致：整体不安装
        fs::remove_dir_all(root.join("pkg")).unwrap();
        let url = serve_paths(vec![
            ("tts/pkg.tar.bz2", archive),
            ("voc/vocos.onnx", b"vocoder-bytez".to_vec()),
        ]);
        manager.download_spec(spec, &url).unwrap();
        assert!(
            matches!(wait(&manager), Some(Progress::Failed { message }) if message.contains("SHA-256"))
        );
        assert!(!root.join("pkg").exists());
        assert!(
            fs::read_dir(root.join(".download"))
                .unwrap()
                .next()
                .is_none(),
            "临时文件已清理"
        );
    }

    #[test]
    fn hf_repo_qualified_paths_install_flat_into_model_dir() {
        assert_eq!(
            installed_rel_path("OpenMOSS/moss-vits-onnx-model/resolve/715b/moss.onnx"),
            "moss.onnx"
        );
        assert_eq!(
            installed_rel_path("org/repo/resolve/rev/sub/file.txt"),
            "sub/file.txt"
        );
        assert_eq!(
            installed_rel_path("encoder/config.json"),
            "encoder/config.json"
        );
        assert_eq!(installed_rel_path("a/b/resolve//x"), "a/b/resolve//x");
        assert_eq!(installed_rel_path("model.onnx"), "model.onnx");

        // 两个仓库的文件装进同一个模型目录，只留文件名；已安装判断与安装位置一致
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("models");
        let manager = ModelManager::new(root.clone());
        let model = b"onnx-bytes".to_vec();
        let lexicon = b"lexicon-bytes".to_vec();
        let extras: &'static [ExtraFile] = Box::leak(
            vec![ExtraFile {
                path: "org/b/resolve/r2/lexicon.txt",
                sha256: sha(&lexicon),
                size: lexicon.len() as u64,
            }]
            .into_boxed_slice(),
        );
        let spec = ModelSpec {
            extras,
            ..spec_for(
                &model,
                Archive::Directory {
                    dir: "multi",
                    base_url: "https://example.test",
                },
                "org/a/resolve/r1/model.onnx",
                &["model.onnx", "lexicon.txt"],
            )
        };
        let url = serve_paths(vec![
            ("org/a/resolve/r1/model.onnx", model.clone()),
            ("org/b/resolve/r2/lexicon.txt", lexicon.clone()),
        ]);
        manager.download_spec(spec, &url).unwrap();
        assert_eq!(wait(&manager), None);
        assert!(installed(&root, &spec));
        assert_eq!(fs::read(root.join("multi/model.onnx")).unwrap(), model);
        assert_eq!(fs::read(root.join("multi/lexicon.txt")).unwrap(), lexicon);
        assert!(!root.join("multi/org").exists(), "不保留仓库层级");
    }

    #[test]
    fn moss_vits_spec_pulls_two_pinned_hf_repos_with_mirror_fallback() {
        let vits = spec_of("moss_vits", ModelKind::Tts).unwrap();
        assert_eq!(vits.engine, Engine::Vits);
        assert!(vits.voices.is_none(), "单音色");
        assert_eq!(
            vits.download_size(),
            113_731_226 + 331 + 2_457_843 + 64_482 + 59_154 + 88_630
        );
        // 路径都钉在具体提交上（不跟 main 变），装进目录后正好是 required 里的文件
        let installed_names: Vec<&str> = std::iter::once(vits.path)
            .chain(vits.extras.iter().map(|e| e.path))
            .inspect(|p| assert!(!p.contains("/resolve/main/"), "{p}"))
            .map(installed_rel_path)
            .collect();
        for item in vits.required {
            assert!(installed_names.contains(item), "{item}");
        }
        assert_eq!(
            resolve_download_bases(vits, DEFAULT_BASE),
            vec![
                HUGGINGFACE_ROOT.to_owned(),
                "https://hf-mirror.com".to_owned()
            ]
        );
        assert_eq!(
            resolve_download_bases(vits, "https://hf-mirror.com"),
            vec![
                "https://hf-mirror.com".to_owned(),
                HUGGINGFACE_ROOT.to_owned()
            ]
        );
        let dir = tempfile::tempdir().unwrap();
        fake_install(dir.path(), vits);
        assert!(dir.path().join("moss-vits-zh/moss.onnx").is_file());
    }

    #[test]
    fn checksum_mismatch_and_truncation_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("models");
        let manager = ModelManager::new(root.clone());
        let good = b"0123456789".to_vec();
        let mut spec = spec_for(&good, Archive::File, "asr-models/vad.onnx", &[]);
        let (url, _) = serve_once("HTTP/1.1 200 OK", "", b"0123456780".to_vec());
        manager.download_spec(spec, &url).unwrap();
        match wait(&manager) {
            Some(Progress::Failed { message }) => assert!(message.contains("SHA-256"), "{message}"),
            other => panic!("{other:?}"),
        }
        assert!(!root.join("vad.onnx").exists(), "校验失败不安装");
        let url = serve_paths(vec![("asr-models/vad.onnx", b"01234".to_vec()); 4]);
        manager.download_spec(spec, &url).unwrap();
        assert!(
            matches!(wait(&manager), Some(Progress::Failed { message }) if message.contains("不完整"))
        );
        assert!(
            fs::read_dir(root.join(".download"))
                .unwrap()
                .next()
                .is_none(),
            "截断失败后 .part 临时文件已清理"
        );
        let (url, _) = serve_once("HTTP/1.1 404 Not Found", "", Vec::new());
        manager.download_spec(spec, &url).unwrap();
        assert!(
            matches!(wait(&manager), Some(Progress::Failed { message }) if message.contains("404"))
        );
        // 正确的单文件模型
        let (url, _) = serve_once("HTTP/1.1 200 OK", "", good.clone());
        manager.download_spec(spec, &url).unwrap();
        assert_eq!(wait(&manager), None);
        assert_eq!(fs::read(root.join("vad.onnx")).unwrap(), good);
        spec.size += 1;
        assert!(!installed(&root, &spec), "大小不符视为未安装");
        assert!(
            manager
                .download_spec(spec, "ftp://x")
                .unwrap_err()
                .contains("http")
        );
    }

    #[test]
    fn interrupted_model_download_resumes_range_without_double_part_suffix() {
        use std::io::{BufRead, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("models");
        let manager = ModelManager::new(root.clone());
        let body: Vec<u8> = (0..65_536u32).map(|i| (i % 251) as u8).collect();
        let spec = spec_for(&body, Archive::File, "asr-models/vad.onnx", &[]);

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen_ranges = Arc::new(Mutex::new(Vec::new()));
        let seen_staging = Arc::new(Mutex::new(Vec::new()));
        let ranges_srv = seen_ranges.clone();
        let staging_srv = seen_staging.clone();
        let download_dir = root.join(".download");
        let body_srv = body.clone();
        std::thread::spawn(move || {
            for (round, stream) in listener.incoming().take(2).enumerate() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range: Option<String> = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(val) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = Some(val.trim().to_owned());
                    }
                }
                if round == 1 {
                    let mut names: Vec<String> = fs::read_dir(&download_dir)
                        .unwrap()
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect();
                    names.sort();
                    *staging_srv.lock().unwrap() = names;
                }
                ranges_srv.lock().unwrap().push(range.clone());
                if round == 0 {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body_srv.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body_srv[..20_000]);
                } else {
                    let start: usize = range
                        .as_deref()
                        .unwrap_or("0-")
                        .trim_end_matches('-')
                        .parse()
                        .unwrap();
                    let payload = &body_srv[start..];
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nConnection: close\r\n\r\n",
                        payload.len(),
                        body_srv.len() - 1,
                        body_srv.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(payload);
                }
                let _ = stream.flush();
            }
        });

        manager.download_spec(spec, &url).unwrap();
        assert_eq!(wait(&manager), None);
        assert_eq!(
            *seen_ranges.lock().unwrap(),
            vec![None, Some("20000-".to_owned())]
        );
        assert_eq!(
            *seen_staging.lock().unwrap(),
            vec!["test-1-0-vad.onnx.part".to_owned()],
            "续传期间只生成单层 .part，不得出现 .part.part"
        );
        assert_eq!(fs::read(root.join("vad.onnx")).unwrap(), body);
        assert!(
            fs::read_dir(root.join(".download"))
                .unwrap()
                .next()
                .is_none(),
            "安装完成后临时文件已清理"
        );
    }

    #[test]
    fn path_traversal_entries_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("models");
        let manager = ModelManager::new(root.clone());
        let bytes = tar_bz2(&[("pkg/model.onnx", b"m"), ("pkg/../../evil.txt", b"pwned")]);
        let spec = spec_for(
            &bytes,
            Archive::TarBz2 { dir: "pkg" },
            "x/pkg.tar.bz2",
            &["model.onnx"],
        );
        let (url, _) = serve_once("HTTP/1.1 200 OK", "", bytes);
        manager.download_spec(spec, &url).unwrap();
        match wait(&manager) {
            Some(Progress::Failed { message }) => assert!(message.contains("不安全"), "{message}"),
            other => panic!("{other:?}"),
        }
        assert!(!dir.path().join("evil.txt").exists() && !root.join("evil.txt").exists());
        assert!(!installed(&root, &spec));
        assert!(!root.join(".extract-test").exists());
    }

    #[test]
    fn missing_required_files_fail_and_catalog_is_consistent() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().join("models"));
        let bytes = tar_bz2(&[("pkg/model.onnx", b"m")]);
        let spec = spec_for(
            &bytes,
            Archive::TarBz2 { dir: "pkg" },
            "x/pkg.tar.bz2",
            &["model.onnx", "tokens.txt"],
        );
        let (url, _) = serve_once("HTTP/1.1 200 OK", "", bytes);
        manager.download_spec(spec, &url).unwrap();
        assert!(
            matches!(wait(&manager), Some(Progress::Failed { message }) if message.contains("tokens.txt"))
        );
        let digests = CATALOG.iter().map(|spec| spec.sha256).chain(
            CATALOG
                .iter()
                .flat_map(|spec| spec.extras.iter().map(|extra| extra.sha256)),
        );
        for digest in digests {
            assert_eq!(digest.len(), 64, "{digest}");
            assert!(
                digest
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            );
        }
        let mut ids: Vec<_> = CATALOG.iter().map(|spec| spec.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), CATALOG.len(), "模型 id 不重复");
        for spec in CATALOG {
            assert!(spec.size > 0 && !spec.note.is_empty(), "{}", spec.id);
            // 附加文件只用于压缩包或多文件目录模型，且安装检查包含它
            for extra in spec.extras {
                match spec.archive {
                    Archive::TarBz2 { .. } | Archive::TarGz { .. } => assert!(
                        spec.required.contains(&base_name(extra.path)),
                        "{}",
                        spec.id
                    ),
                    Archive::Directory { .. } => assert!(
                        spec.required.contains(&installed_rel_path(extra.path)),
                        "{}",
                        spec.id
                    ),
                    Archive::File => panic!("unexpected extra file for {}", spec.id),
                }
            }
            // 多音色只用于合成模型，默认音色在范围内
            if let Some(voices) = spec.voices {
                assert_eq!(spec.kind, ModelKind::Tts);
                assert!((0..=voices.max).contains(&voices.default), "{}", spec.id);
            }
            let kind = match spec.engine {
                Engine::SileroVad | Engine::TenVad => ModelKind::Vad,
                Engine::SenseVoice
                | Engine::StreamingTransducer
                | Engine::StreamingParaformer
                | Engine::Qwen3Asr
                | Engine::FireRedAsr2Ctc => ModelKind::Asr,
                Engine::Kokoro
                | Engine::Matcha
                | Engine::ZipVoice
                | Engine::SpeechCppTts
                | Engine::AudioCppTts
                | Engine::Vits => ModelKind::Tts,
                Engine::Laya | Engine::OneJev => ModelKind::Jev,
                Engine::CampPlus => ModelKind::Speaker,
                Engine::LlamaVision => ModelKind::Vision,
                Engine::XiaozhiFont => ModelKind::Font,
                Engine::Kws => ModelKind::Kws,
            };
            assert_eq!(spec.kind, kind, "{} 的引擎与类别一致", spec.id);
        }
        assert!(spec_of("ten_vad", ModelKind::Vad).is_some());
        assert!(spec_of("ten_vad", ModelKind::Asr).is_none(), "类别不符");
        let matcha = super::spec("matcha_zh_en").unwrap();
        assert_eq!(matcha.download_size(), 79_033_838 + 53_882_848);
        let status = manager.status();
        assert_eq!(status.len(), CATALOG.len());
        assert_eq!(
            status
                .iter()
                .find(|model| model.id == "matcha_zh_en")
                .unwrap()
                .size,
            matcha.download_size()
        );
        assert!(
            status
                .iter()
                .find(|model| model.id == "x_asr_streaming")
                .unwrap()
                .streaming
        );
        assert!(
            status
                .iter()
                .all(|model| !model.installed && model.progress.is_none())
        );
        assert!(manager.download("nope", DEFAULT_BASE).is_err());
        assert!(manager.delete("kokoro").is_ok(), "未安装时删除也成功");
    }

    /// 访问真实发布地址（不在常规测试中运行）：`cargo test -p moss-voice real_download -- --ignored`
    #[test]
    #[ignore]
    fn real_download_silero() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(dir.path().join("models"));
        manager.download("silero_vad", DEFAULT_BASE).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        while manager.status()[0]
            .progress
            .as_ref()
            .is_some_and(ModelManager::busy)
        {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(200));
        }
        let status = &manager.status()[0];
        assert!(status.installed, "{status:?}");
        assert!(manager.path_if_installed("silero_vad").is_some());
    }

    #[test]
    fn traversal_check_rules() {
        assert!(safe_relative(Path::new("a/b.txt")));
        assert!(safe_relative(Path::new("./a")));
        assert!(!safe_relative(Path::new("../a")));
        assert!(!safe_relative(Path::new("a/../../b")));
        assert!(!safe_relative(Path::new("/etc/passwd")));
        assert!(!safe_relative(Path::new("")));
    }

    #[test]
    fn directory_model_ignores_sherpa_github_mirror_and_supports_hf_mirrors() {
        let laya = super::spec("laya_multilingual").unwrap();
        assert_eq!(
            resolve_download_bases(laya, DEFAULT_BASE),
            vec![
                DEFAULT_LAYA_BASE.to_owned(),
                DEFAULT_LAYA_MIRROR_BASE.to_owned()
            ]
        );
        assert_eq!(
            resolve_download_bases(
                laya,
                "https://ghfast.top/https://github.com/k2-fsa/sherpa-onnx/releases/download"
            ),
            vec![
                DEFAULT_LAYA_MIRROR_BASE.to_owned(),
                DEFAULT_LAYA_BASE.to_owned()
            ]
        );
        assert_eq!(
            resolve_download_bases(laya, "https://hf-mirror.com"),
            vec![
                DEFAULT_LAYA_MIRROR_BASE.to_owned(),
                DEFAULT_LAYA_BASE.to_owned()
            ]
        );
        assert_eq!(
            resolve_download_bases(laya, "http://127.0.0.1:19999/laya"),
            vec!["http://127.0.0.1:19999/laya".to_owned()]
        );

        let onejev = super::spec("onejev_1_6_0_8b").unwrap();
        let expected_mirror = "https://hf-mirror.com/mradermacher/OneJev1.6-0.8B-GGUF/resolve/main";
        assert_eq!(
            resolve_download_bases(onejev, DEFAULT_BASE),
            vec![
                DEFAULT_ONEJEV_0_8B_BASE.to_owned(),
                expected_mirror.to_owned()
            ]
        );
        assert_eq!(
            resolve_download_bases(onejev, "https://hf-mirror.com"),
            vec![
                expected_mirror.to_owned(),
                DEFAULT_ONEJEV_0_8B_BASE.to_owned()
            ]
        );
    }

    #[test]
    fn directory_model_installed_accepts_patched_config_json_but_rejects_broken_weights() {
        let dir = tempfile::tempdir().unwrap();
        let laya = super::spec("laya_multilingual").unwrap();
        let model_dir = dir.path().join("laya_multilingual");
        fs::create_dir_all(model_dir.join("encoder")).unwrap();
        fs::create_dir_all(model_dir.join("tokenizer")).unwrap();

        let write_sized = |rel: &str, len: u64| {
            let f = fs::File::create(model_dir.join(rel)).unwrap();
            f.set_len(len).unwrap();
        };
        write_sized("model.safetensors", laya.size);
        write_sized("config.json", 160);
        write_sized("rl_agent_config.json", 472);
        write_sized("encoder/config.json", 1_938);
        write_sized("tokenizer/tokenizer.json", 34_363_188);

        // 本地为兼容新版 transformers 修补或转为 CRLF 的有效 JSON 对象（545 字节 != 502）仍视为已安装
        fs::write(
            model_dir.join("tokenizer/tokenizer_config.json"),
            br#"{"bos_token":"<bos>","tokenizer_class":"PreTrainedTokenizerFast","unk_token":"<unk>"}"#,
        )
        .unwrap();
        assert!(installed(dir.path(), laya));

        // 损坏的非 JSON 内容不可视为已安装
        fs::write(
            model_dir.join("tokenizer/tokenizer_config.json"),
            b"{broken",
        )
        .unwrap();
        assert!(!installed(dir.path(), laya));

        // 恢复合法配置，但主权重或词表大小不符时必须拒绝
        fs::write(
            model_dir.join("tokenizer/tokenizer_config.json"),
            br#"{"tokenizer_class":"PreTrainedTokenizerFast"}"#,
        )
        .unwrap();
        write_sized("tokenizer/tokenizer.json", 1024);
        assert!(!installed(dir.path(), laya));
    }

    #[test]
    fn fallback_roots_recognize_legacy_installs_while_new_downloads_use_primary_root() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("appdata").join("models");
        let legacy = dir.path().join("install").join("models");
        fs::create_dir_all(&legacy).unwrap();

        let kokoro = super::spec("kokoro").unwrap();
        let onejev_small = super::spec("onejev_1_6_0_8b").unwrap();
        let onejev_mid = super::spec("onejev_1_6_4b").unwrap();
        fake_install(&legacy, kokoro);
        fake_install(&legacy, onejev_small);
        fake_install(&legacy, onejev_mid);
        let legacy_runtime = legacy
            .join(".runtime")
            .join("llama-b12167")
            .join("platform");
        fs::create_dir_all(&legacy_runtime).unwrap();
        fs::write(legacy_runtime.join("llama-server"), b"bin").unwrap();

        let manager = ModelManager::new(primary.clone()).with_fallback_root(legacy.clone());
        assert_eq!(manager.root(), primary.as_path());
        assert_eq!(manager.write_root_for("kokoro"), primary.as_path());
        assert_eq!(
            manager.root_for("kokoro"),
            legacy.as_path(),
            "回退目录已安装模型时 root_for 指向模型实际所在目录以便同目录定位运行时与缓存"
        );
        assert_eq!(manager.write_root_for("silero_vad"), primary.as_path());
        assert_eq!(
            manager.root_for("silero_vad"),
            primary.as_path(),
            "未安装的模型默认指向主写入目录"
        );
        assert_eq!(
            manager.path_if_installed("kokoro"),
            Some(install_path(&legacy, kokoro))
        );
        assert!(
            manager
                .status()
                .iter()
                .find(|m| m.id == "kokoro")
                .unwrap()
                .installed
        );

        // 新下载落入 primary，不写入 legacy 回退目录
        let payload = b"vad-bytes-test".to_vec();
        let custom = spec_for(&payload, Archive::File, "asr-models/vad.onnx", &[]);
        let (url, _) = serve_once("HTTP/1.1 200 OK", "", payload.clone());
        manager.download_spec(custom, &url).unwrap();
        assert_eq!(wait(&manager), None);
        assert!(primary.join("vad.onnx").is_file());
        assert!(!legacy.join("vad.onnx").exists());

        // 删除回退目录中的模型与对应受管运行时
        manager.delete(onejev_mid.id).unwrap();
        assert!(
            legacy_runtime.join("llama-server").is_file(),
            "回退目录仍有另一档 OneJev 时保留该目录的推理引擎"
        );
        manager.delete(onejev_small.id).unwrap();
        assert!(
            !legacy.join(".runtime").exists(),
            "回退目录最后一档 OneJev 删除后一并清理该目录的受管推理引擎"
        );
        manager.delete("kokoro").unwrap();
        assert!(manager.path_if_installed("kokoro").is_none());
    }

    #[test]
    fn delete_removes_only_active_copy_when_both_primary_and_fallback_have_model() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("appdata").join("models");
        let fallback = dir.path().join("install").join("models");
        fs::create_dir_all(&primary).unwrap();
        fs::create_dir_all(&fallback).unwrap();

        let kokoro = super::spec("kokoro").unwrap();
        fake_install(&primary, kokoro);
        fake_install(&fallback, kokoro);

        let manager = ModelManager::new(primary.clone()).with_fallback_root(fallback.clone());
        assert_eq!(
            manager.path_if_installed("kokoro"),
            Some(install_path(&primary, kokoro))
        );

        manager.delete("kokoro").unwrap();
        assert!(
            !install_path(&primary, kokoro).exists(),
            "主目录当前使用中的模型副本应被删除"
        );
        assert!(
            install_path(&fallback, kokoro).exists(),
            "只读回退目录里的同名模型副本不得被一并删除"
        );
        assert_eq!(
            manager.path_if_installed("kokoro"),
            Some(install_path(&fallback, kokoro))
        );
    }

    #[test]
    fn redirect_blacklist_blocks_non_public_ips_and_local_domains_while_allowing_public_ips() {
        for blocked in [
            "[::ffff:a9fe:a9fe]",
            "::ffff:a9fe:a9fe",
            "[::ffff:7f00:1]",
            "::ffff:7f00:1",
            "[64:ff9b::a9fe:a9fe]",
            "64:ff9b::1",
            "198.18.0.1",
            "198.19.255.254",
            "100.64.0.1",
            "100.127.255.254",
            "169.254.169.254",
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "0.0.0.0",
            "255.255.255.255",
            "[::1]",
            "[::]",
            "[fc00::1]",
            "[fe80::1]",
            "localhost",
            "LOCALHOST.",
            ".localhost",
            "sub.localhost",
            ".local",
            "printer.local",
            "PRINTER.LOCAL.",
            "",
        ] {
            assert!(
                is_blocked_redirect_host(blocked),
                "expected {blocked:?} to be blocked by redirect SSRF blacklist"
            );
        }

        for mapped_url in [
            "https://[::ffff:169.254.169.254]/latest/meta-data/",
            "https://[::ffff:127.0.0.1]/admin",
        ] {
            let parsed = reqwest::Url::parse(mapped_url).unwrap();
            let host = parsed.host_str().unwrap();
            assert!(
                is_blocked_redirect_host(host),
                "normalized URL host {host} from {mapped_url} must be blocked"
            );
        }

        for allowed in [
            "93.184.216.34",
            "2606:2800:220:1:248:1893:25c8:1946",
            "[2606:2800:220:1:248:1893:25c8:1946]",
            "huggingface.co",
            "hf-mirror.com",
        ] {
            assert!(
                !is_blocked_redirect_host(allowed),
                "expected public target {allowed:?} NOT to be blocked"
            );
        }

        for location_header in [
            "Location: http://[::ffff:a9fe:a9fe]/latest/meta-data/\r\n",
            "Location: http://[::ffff:7f00:1]/admin\r\n",
            "Location: http://198.18.0.1/internal\r\n",
            "Location: http://100.64.0.1/cgnat\r\n",
            "Location: http://[64:ff9b::a9fe:a9fe]/nat64\r\n",
            "Location: http://nas.local/model.onnx\r\n",
            "Location: http://sub.localhost/model.onnx\r\n",
        ] {
            let (origin, rx) = serve_once("HTTP/1.1 302 Found", location_header, Vec::new());
            let client = reqwest::blocking::Client::builder()
                .no_proxy()
                .redirect(safe_model_redirect_policy(false, false))
                .build()
                .unwrap();
            let err = client
                .get(format!("{origin}/model.onnx"))
                .send()
                .expect_err(location_header);
            let _ = rx.recv();
            let debug = format!("{err:?}");
            assert!(
                debug.contains("禁止重定向到本机或局域网地址"),
                "unexpected error for {location_header:?}: {debug}"
            );
        }
    }
}

#[cfg(test)]
mod local_vision_catalog_tests {
    use super::*;

    /// n74：本地视觉模型两档都用 llama.cpp 推理引擎（与 OneJev 共用、删最后一个才删引擎），
    /// 启动用的文件名与下载清单一致，来源是阿里官方仓库。
    #[test]
    fn vision_models_share_llama_runtime_and_list_their_files() {
        for id in ["qwen3_vl_2b", "qwen3_vl_4b"] {
            let spec = spec_of(id, ModelKind::Vision).expect(id);
            assert_eq!(spec.engine, Engine::LlamaVision);
            assert!(spec.engine.uses_llama_runtime());
            let (gguf, mmproj) = vision_model_files(id).unwrap();
            assert_eq!(gguf, spec.path);
            assert_eq!(spec.required, &[gguf, mmproj]);
            assert_eq!(spec.extras.len(), 1);
            assert_eq!(spec.extras[0].path, mmproj);
            assert_eq!(spec.sha256.len(), 64);
            match spec.archive {
                Archive::Directory { dir, base_url } => {
                    assert_eq!(dir, id);
                    assert!(
                        base_url.starts_with("https://huggingface.co/Qwen/"),
                        "{base_url}"
                    );
                }
                other => panic!("{id} 应为多文件目录：{other:?}"),
            }
        }
        assert!(Engine::OneJev.uses_llama_runtime());
        assert!(!Engine::SenseVoice.uses_llama_runtime());
        assert!(vision_model_files("onejev_1_6_4b").is_none());
        assert_eq!(
            spec("qwen3_vl_2b").unwrap().download_size(),
            1_107_409_952 + 445_053_216
        );
    }

    #[test]
    fn tar_gz_flat_font_bundle_handles_dot_root_and_resolves_cdn_urls() {
        let font = spec_of(XIAOZHI_NOTO_V1_FULL_ID, ModelKind::Font).unwrap();
        assert_eq!(font.engine, Engine::XiaozhiFont);
        assert!(!font.engine.uses_llama_runtime());
        assert_eq!(
            resolve_download_bases(font, DEFAULT_BASE),
            vec![DEFAULT_XIAOZHI_FONTS_BASE.to_owned()]
        );
        assert_eq!(
            resolve_download_bases(
                font,
                "https://ghfast.top/https://github.com/k2-fsa/sherpa-onnx/releases/download"
            ),
            vec![DEFAULT_XIAOZHI_FONTS_BASE.to_owned()]
        );
        assert_eq!(
            resolve_download_bases(font, "https://hf-mirror.com"),
            vec![DEFAULT_XIAOZHI_FONTS_BASE.to_owned()]
        );
        assert_eq!(
            resolve_download_bases(font, "http://127.0.0.1:19999/fonts"),
            vec!["http://127.0.0.1:19999/fonts".to_owned()]
        );

        // 模拟官方 noto-v1-full.tar.gz 的 `./` 根目录与平铺子路径结构
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        let append_entry = |builder: &mut tar::Builder<flate2::write::GzEncoder<Vec<u8>>>,
                            name: &str,
                            entry_type: tar::EntryType,
                            body: &[u8]| {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(if entry_type == tar::EntryType::Directory {
                0o755
            } else {
                0o644
            });
            header.set_entry_type(entry_type);
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_cksum();
            builder.append(&header, body).unwrap();
        };
        append_entry(&mut builder, "./", tar::EntryType::Directory, b"");
        append_entry(&mut builder, "./20_4/", tar::EntryType::Directory, b"");
        append_entry(
            &mut builder,
            "./manifest.json",
            tar::EntryType::Regular,
            br#"{"version":1,"bundle_id":"noto-v1"}"#,
        );
        append_entry(
            &mut builder,
            "./20_4/cjk_sc.cbin",
            tar::EntryType::Regular,
            b"cbin-bytes",
        );
        let bytes = builder.into_inner().unwrap().finish().unwrap();
        let sha_hex: &'static str = Box::leak(hex(&Sha256::digest(&bytes)).into_boxed_str());
        let custom_spec = ModelSpec {
            id: "test",
            kind: ModelKind::Font,
            engine: Engine::XiaozhiFont,
            label: "测试字库",
            note: "test",
            path: "noto-v1-full.tar.gz",
            sha256: sha_hex,
            size: bytes.len() as u64,
            archive: Archive::TarGz {
                dir: "noto_v1_full",
                base_url: DEFAULT_XIAOZHI_FONTS_BASE,
            },
            required: &["manifest.json", "20_4/cjk_sc.cbin"],
            extras: &[],
            voices: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("models");
        let manager = ModelManager::new(root.clone());
        let (url, _) = crate::models::fake_http::serve_once("HTTP/1.1 200 OK", "", bytes);
        manager.download_spec(custom_spec, &url).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while manager
            .tasks
            .lock()
            .unwrap()
            .get("test")
            .is_some_and(|t| ModelManager::busy(&t.progress))
        {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(installed(&root, &custom_spec));
        assert_eq!(
            fs::read(root.join("noto_v1_full/20_4/cjk_sc.cbin")).unwrap(),
            b"cbin-bytes"
        );
    }

    #[test]
    fn n87_models_have_expected_kinds_runtimes_and_files() {
        for id in ["qwen3_5_2b", "qwen3_5_4b"] {
            let spec = spec_of(id, ModelKind::Vision).expect(id);
            assert!(spec.engine.uses_llama_runtime());
            let (gguf, mmproj) = vision_model_files(id).unwrap();
            assert_eq!(gguf, spec.path);
            assert_eq!(spec.required, &[gguf, mmproj]);
        }

        let qwen_tts = spec_of("qwen3_tts_0_6b", ModelKind::Tts).unwrap();
        assert_eq!(qwen_tts.engine, Engine::SpeechCppTts);
        assert!(qwen_tts.engine.uses_speech_runtime());
        assert!(!qwen_tts.engine.uses_llama_runtime());
        assert_eq!(qwen_tts.voices.unwrap().max, 8);
        assert_eq!(
            qwen_tts.tts_speed_adjustable(),
            Some(false),
            "0.6B 不支持调语速"
        );
        assert!(!qwen_tts.tts_speed_by_instructions());
        let qwen_tts_17 = spec_of(QWEN3_TTS_1_7B_ID, ModelKind::Tts).unwrap();
        assert!(
            qwen_tts_17.engine.uses_speech_runtime(),
            "1.7B 与 0.6B 共用 speech.cpp 运行时"
        );
        assert_eq!(
            qwen_tts_17.voices, qwen_tts.voices,
            "1.7B 与 0.6B 同一套 9 个音色"
        );
        assert!(qwen_tts_17.tts_speed_by_instructions());
        assert_eq!(
            qwen_tts_17.tts_speed_adjustable(),
            Some(true),
            "1.7B 靠说话指令调语速"
        );
        assert_eq!(qwen_tts_17.download_size(), 2_287_780_352);
        let qwen_clone = spec_of(QWEN3_TTS_1_7B_CLONE_ID, ModelKind::Tts).unwrap();
        assert_eq!(qwen_clone.engine, Engine::AudioCppTts);
        assert!(qwen_clone.engine.uses_audiocpp_runtime());
        assert!(!qwen_clone.engine.uses_speech_runtime());
        assert!(
            qwen_clone.voices.is_none(),
            "克隆模型使用自定义上传参考音色，无内置编号表"
        );
        assert_eq!(
            qwen_clone.tts_speed_adjustable(),
            Some(false),
            "1.7B Base 克隆模型不支持调语速"
        );
        assert_eq!(qwen_clone.download_size(), 2_695_186_240);
        assert_eq!(
            resolve_download_bases(qwen_clone, DEFAULT_BASE),
            vec![
                DEFAULT_QWEN3_TTS_1_7B_CLONE_BASE.to_owned(),
                "https://hf-mirror.com/audio-cpp/audio.cpp-gguf/resolve/main/Qwen3-TTS-12Hz-1.7B-Base-GGUF".to_owned(),
                MODELSCOPE_QWEN3_TTS_1_7B_CLONE_BASE.to_owned(),
            ]
        );
        assert_eq!(
            resolve_download_bases(
                qwen_clone,
                "https://ghfast.top/https://github.com/k2-fsa/sherpa-onnx/releases/download"
            ),
            vec![
                "https://hf-mirror.com/audio-cpp/audio.cpp-gguf/resolve/main/Qwen3-TTS-12Hz-1.7B-Base-GGUF".to_owned(),
                MODELSCOPE_QWEN3_TTS_1_7B_CLONE_BASE.to_owned(),
                DEFAULT_QWEN3_TTS_1_7B_CLONE_BASE.to_owned(),
            ]
        );
        for id in [
            "kokoro",
            "kokoro_v11",
            "matcha_zh_en",
            "melo_tts_zh_en",
            "zipvoice_distill",
            "moss_vits",
        ] {
            let spec = spec_of(id, ModelKind::Tts).unwrap();
            assert_eq!(spec.tts_speed_adjustable(), Some(true), "{id} 支持调语速");
        }
        assert_eq!(
            spec_of("silero_vad", ModelKind::Vad)
                .unwrap()
                .tts_speed_adjustable(),
            None
        );

        let zipvoice = spec_of("zipvoice_distill", ModelKind::Tts).unwrap();
        assert_eq!(zipvoice.engine, Engine::ZipVoice);
        assert_eq!(zipvoice.voices.unwrap().max, 1);
        assert_eq!(zipvoice.download_size(), 109_162_785 + 54_157_409);

        let qwen_asr = spec_of("qwen3_asr_0_6b", ModelKind::Asr).unwrap();
        assert_eq!(qwen_asr.engine, Engine::Qwen3Asr);
        let firered = spec_of("firered_asr2_ctc", ModelKind::Asr).unwrap();
        assert_eq!(firered.engine, Engine::FireRedAsr2Ctc);

        // Silero v6.2 固定到发布标签，不跟 master 变动；目录包内是同名模型文件
        let silero6 = spec_of("silero_vad_v6", ModelKind::Vad).unwrap();
        assert_eq!(silero6.engine, Engine::SileroVad);
        assert!(matches!(
            silero6.archive,
            Archive::Directory { base_url, .. } if base_url.contains("/silero-vad/v6.2/")
        ));
        assert_eq!(silero6.required, &[silero6.path]);

        let paraformer = spec_of("paraformer_streaming", ModelKind::Asr).unwrap();
        assert_eq!(paraformer.engine, Engine::StreamingParaformer);
        assert_eq!(
            paraformer.download_size(),
            165_462_184 + 71_664_561 + 75_756
        );
        assert_eq!(
            paraformer.required,
            &["encoder.int8.onnx", "decoder.int8.onnx", "tokens.txt"]
        );
        let para_bases = resolve_download_bases(paraformer, DEFAULT_BASE);
        assert_eq!(para_bases[0], DEFAULT_STREAMING_PARAFORMER_BASE);
        assert!(para_bases[1].starts_with("https://hf-mirror.com/"));

        let melo = spec_of("melo_tts_zh_en", ModelKind::Tts).unwrap();
        assert_eq!(melo.engine, Engine::Vits);
        assert_eq!(melo.voices, None);
        assert_eq!(melo.download_size(), 167_006_755);
        assert_eq!(melo.required, &MELO_TTS_ZH_EN_FILES);
        assert_eq!(
            resolve_download_bases(melo, DEFAULT_BASE),
            vec![DEFAULT_BASE.to_owned()]
        );
    }
}

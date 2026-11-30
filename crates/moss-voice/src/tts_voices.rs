//! 本地语音合成（TTS）模型包的语言包说明、全量音色清单与本机试听 WAV 缓存管理。
//!
//! 设计目标：
//! - 点击任意本地 TTS 合成模型名称即可查看其支持的语言包、全部音色编号/代号/性别及代表性试听句（即使模型尚未下载）；
//! - 模型下载完成（或启动发现已安装但缺试听缓存）后，由桌面端在后台静默把各音色试听语音合成并原子缓存到
//!   `<models_root>/.tts-previews/<model_id>/v1/sid_<speaker>.wav`，点击试听直接秒读本机磁盘；
//! - 删除本地合成模型时同步清理对应的 `.tts-previews/<model_id>` 缓存目录。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::local_models::{ModelKind, ModelSpec, spec_of};

/// 试听缓存协议版本：调整默认试听句、采样参数或口语引导指令时递增目录号，无感失效并清理旧缓存。
pub const PREVIEW_CACHE_VERSION: &str = "v4";

pub const SAMPLE_ZH: &str = "你好，我是 MOSS，木板放好跟我说一声，我先帮你看下位置和参数。";
pub const SAMPLE_EN_US: &str = "Hi, I'm MOSS. Put your board down whenever you're ready, and we'll check the settings together.";
pub const SAMPLE_EN_GB: &str = "Hello, I'm MOSS. Pop your board on the bed whenever you're ready, and I'll check the settings for you.";
pub const SAMPLE_ACCENT: &str = "Hello, I'm MOSS. 你好，木板放好跟我说一声就行。";

const KOKORO_V10_CODES: [&str; 54] = [
    "af_alloy",
    "af_aoede",
    "af_bella",
    "af_heart",
    "af_jessica",
    "af_kore",
    "af_nicole",
    "af_nova",
    "af_river",
    "af_sarah",
    "af_sky",
    "am_adam",
    "am_echo",
    "am_eric",
    "am_fenrir",
    "am_liam",
    "am_michael",
    "am_onyx",
    "am_puck",
    "am_santa",
    "bf_alice",
    "bf_emma",
    "bf_isabella",
    "bf_lily",
    "bm_daniel",
    "bm_fable",
    "bm_george",
    "bm_lewis",
    "ef_dora",
    "em_alex",
    "ff_siwis",
    "hf_alpha",
    "hf_beta",
    "hm_omega",
    "hm_psi",
    "if_sara",
    "im_nicola",
    "jf_alpha",
    "jf_gongitsune",
    "jf_nezumi",
    "jf_tebukuro",
    "jm_kumo",
    "pf_dora",
    "pm_alex",
    "pm_santa",
    "zf_xiaobei",
    "zf_xiaoni",
    "zf_xiaoxiao",
    "zf_xiaoyi",
    "zm_yunjian",
    "zm_yunxi",
    "zm_yunxia",
    "zm_yunyang",
    "em_santa",
];

const KOKORO_V11_CODES: [&str; 103] = [
    "af_maple", "af_sol", "bf_vale", "zf_001", "zf_002", "zf_003", "zf_004", "zf_005", "zf_006",
    "zf_007", "zf_008", "zf_017", "zf_018", "zf_019", "zf_021", "zf_022", "zf_023", "zf_024",
    "zf_026", "zf_027", "zf_028", "zf_032", "zf_036", "zf_038", "zf_039", "zf_040", "zf_042",
    "zf_043", "zf_044", "zf_046", "zf_047", "zf_048", "zf_049", "zf_051", "zf_059", "zf_060",
    "zf_067", "zf_070", "zf_071", "zf_072", "zf_073", "zf_074", "zf_075", "zf_076", "zf_077",
    "zf_078", "zf_079", "zf_083", "zf_084", "zf_085", "zf_086", "zf_087", "zf_088", "zf_090",
    "zf_092", "zf_093", "zf_094", "zf_099", "zm_009", "zm_010", "zm_011", "zm_012", "zm_013",
    "zm_014", "zm_015", "zm_016", "zm_020", "zm_025", "zm_029", "zm_030", "zm_031", "zm_033",
    "zm_034", "zm_035", "zm_037", "zm_041", "zm_045", "zm_050", "zm_052", "zm_053", "zm_054",
    "zm_055", "zm_056", "zm_057", "zm_058", "zm_061", "zm_062", "zm_063", "zm_064", "zm_065",
    "zm_066", "zm_068", "zm_069", "zm_080", "zm_081", "zm_082", "zm_089", "zm_091", "zm_095",
    "zm_096", "zm_097", "zm_098", "zm_100",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TtsLanguagePack {
    pub code: &'static str,
    pub label: &'static str,
    pub count: usize,
    pub sample_text: &'static str,
    pub recommended: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TtsSpeakerMeta {
    pub id: i32,
    pub code: &'static str,
    pub name: String,
    pub gender: &'static str,
    pub gender_label: &'static str,
    pub lang: &'static str,
    pub lang_label: &'static str,
    pub sample_text: &'static str,
    pub recommended_for_zh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TtsModelVoiceCatalog {
    pub model_id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub default_speaker: i32,
    pub languages: Vec<TtsLanguagePack>,
    /// 按日常实用优先级排序（中文普通话在前，其余语种在后；同语种内按音色编号升序）
    pub speakers: Vec<TtsSpeakerMeta>,
}

fn title_case_ascii(raw: &str) -> String {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn parse_kokoro_code(code: &'static str, id: i32) -> TtsSpeakerMeta {
    let (prefix, stem) = code.split_once('_').unwrap_or(("", code));
    let gender = if prefix.ends_with('f') {
        "female"
    } else {
        "male"
    };
    let gender_label = if gender == "female" {
        "女声"
    } else {
        "男声"
    };

    match prefix {
        "zf" | "zm" => {
            let name = match code {
                "zf_xiaobei" => "晓北".to_owned(),
                "zf_xiaoni" => "晓妮".to_owned(),
                "zf_xiaoxiao" => "晓晓".to_owned(),
                "zf_xiaoyi" => "晓伊".to_owned(),
                "zm_yunjian" => "云健".to_owned(),
                "zm_yunxi" => "云希".to_owned(),
                "zm_yunxia" => "云夏".to_owned(),
                "zm_yunyang" => "云扬".to_owned(),
                _ if stem.chars().all(|c| c.is_ascii_digit()) => {
                    format!("中文{gender_label} {stem}")
                }
                _ => title_case_ascii(stem),
            };
            TtsSpeakerMeta {
                id,
                code,
                name,
                gender,
                gender_label,
                lang: "zh",
                lang_label: "中文普通话（中英混读）",
                sample_text: SAMPLE_ZH,
                recommended_for_zh: true,
            }
        }
        "af" | "am" => TtsSpeakerMeta {
            id,
            code,
            name: title_case_ascii(stem),
            gender,
            gender_label,
            lang: "en-US",
            lang_label: "美式英语 (en-US)",
            sample_text: SAMPLE_EN_US,
            recommended_for_zh: false,
        },
        "bf" | "bm" => TtsSpeakerMeta {
            id,
            code,
            name: title_case_ascii(stem),
            gender,
            gender_label,
            lang: "en-GB",
            lang_label: "英式英语 (en-GB)",
            sample_text: SAMPLE_EN_GB,
            recommended_for_zh: false,
        },
        _ => {
            let origin = match prefix.chars().next().unwrap_or(' ') {
                'e' => "西语声线",
                'f' => "法语声线",
                'h' => "印地语声线",
                'i' => "意语声线",
                'j' => "日语声线",
                'p' => "葡语声线",
                _ => "扩展声线",
            };
            TtsSpeakerMeta {
                id,
                code,
                name: format!("{}（{origin}）", title_case_ascii(stem)),
                gender,
                gender_label,
                lang: "accent",
                lang_label: "多语种扩展声线",
                sample_text: SAMPLE_ACCENT,
                recommended_for_zh: false,
            }
        }
    }
}

fn lang_sort_rank(lang: &str) -> u8 {
    match lang {
        "zh" => 0,
        "zh-dialect" => 1,
        "en-US" => 2,
        "en-GB" => 3,
        _ => 4,
    }
}

const QWEN3_TTS_SPEAKERS: [(&str, &str, &str, &str); 9] = [
    ("vivian", "Vivian", "female", "zh"),
    ("serena", "Serena", "female", "zh"),
    ("uncle_fu", "Uncle_Fu（老傅）", "male", "zh"),
    ("dylan", "Dylan（北京口音）", "male", "zh-dialect"),
    ("eric", "Eric（四川话·非普通话）", "male", "zh-dialect"),
    ("ryan", "Ryan", "male", "en-US"),
    ("aiden", "Aiden", "male", "en-US"),
    ("ono_anna", "Ono_Anna", "female", "accent"),
    ("sohee", "Sohee", "female", "accent"),
];

/// Qwen3-TTS CustomVoice 音色编号对应的 `speech.cpp` 说话人标识。
pub fn qwen3_tts_voice_slug(speaker: i32) -> &'static str {
    usize::try_from(speaker)
        .ok()
        .and_then(|idx| QWEN3_TTS_SPEAKERS.get(idx))
        .map(|(slug, _, _, _)| *slug)
        .unwrap_or("vivian")
}

/// Qwen3-TTS 1.7B 默认自然日常口语引导指令（1.0x 标准语速同样启用，避免无指令退回生硬朗读腔）。
pub const QWEN3_TTS_DEFAULT_INSTRUCTIONS: &str =
    "用自然温和的日常聊天口吻说话，语调松弛平稳、衔接连贯，像熟人当面交流，不要播音朗读腔。";

/// Qwen3-TTS 1.7B 按“本地合成语速”融合自然口语语气与五档语速指令（n126 / n182）。
/// `speech.cpp` 的 Qwen3-TTS 拒收 `speed`，1.7B 靠 `instructions` 同时引导自然聊天口吻与粗调语速；
/// 不支持说话指令的模型（含 0.6B，它对非空指令报 `unsupported`）一律返回空串，请求里不带该字段。
pub fn speech_tts_instructions(spec: &ModelSpec, speed: f32) -> &'static str {
    if !spec.tts_speed_by_instructions() {
        return "";
    }
    if !speed.is_finite() {
        return QWEN3_TTS_DEFAULT_INSTRUCTIONS;
    }
    if speed <= 0.65 {
        "用自然温和的日常聊天口吻，用很慢的语速一字一句平稳地说。"
    } else if speed <= 0.9 {
        "用自然温和的日常聊天口吻，请用比平时稍慢的语速平稳连贯地说话。"
    } else if speed < 1.1 {
        QWEN3_TTS_DEFAULT_INSTRUCTIONS
    } else if speed < 1.35 {
        "用自然干练的日常聊天口吻，请用比平时稍快的语速利落连贯地说话。"
    } else {
        "用自然干练的日常聊天口吻，用非常快的语速利落连贯地说完。"
    }
}

fn build_qwen3_tts_speaker(idx: usize) -> TtsSpeakerMeta {
    let (slug, display, gender, lang) = QWEN3_TTS_SPEAKERS[idx];
    let (gender_label, lang_label, sample_text, recommended_for_zh) = match (gender, lang) {
        ("female", "zh") => ("女声", "中文普通话（中英混读）", SAMPLE_ZH, true),
        ("male", "zh") => ("男声", "中文普通话（中英混读）", SAMPLE_ZH, true),
        ("male", "zh-dialect") => (
            "男声",
            "中文方言 / 地方口音（非标准普通话）",
            SAMPLE_ZH,
            false,
        ),
        ("male", "en-US") => ("男声", "美式英语 (en-US)", SAMPLE_EN_US, false),
        _ => ("女声", "多语种扩展声线（日/韩）", SAMPLE_ACCENT, false),
    };
    TtsSpeakerMeta {
        id: idx as i32,
        code: slug,
        name: display.to_owned(),
        gender,
        gender_label,
        lang,
        lang_label,
        sample_text,
        recommended_for_zh,
    }
}

/// 查询指定本地合成模型（`kokoro` / `kokoro_v11` / `matcha_zh_en` / `melo_tts_zh_en` / `qwen3_tts_0_6b` / `qwen3_tts_1_7b` / `zipvoice_distill` / `moss_vits`）的语言包与全量音色目录。
pub fn tts_voice_catalog(model_id: &str) -> Option<TtsModelVoiceCatalog> {
    let spec = spec_of(model_id, ModelKind::Tts)?;
    let default_speaker = spec.voices.map(|v| v.default).unwrap_or(0);
    let mut speakers: Vec<TtsSpeakerMeta> = match spec.id {
        "kokoro" => KOKORO_V10_CODES
            .iter()
            .enumerate()
            .map(|(idx, code)| parse_kokoro_code(code, idx as i32))
            .collect(),
        "kokoro_v11" => KOKORO_V11_CODES
            .iter()
            .enumerate()
            .map(|(idx, code)| parse_kokoro_code(code, idx as i32))
            .collect(),
        "matcha_zh_en" => vec![TtsSpeakerMeta {
            id: 0,
            code: "matcha_zh_en",
            name: "标准中英女声".to_owned(),
            gender: "female",
            gender_label: "女声",
            lang: "zh",
            lang_label: "中文普通话（中英混读）",
            sample_text: SAMPLE_ZH,
            recommended_for_zh: true,
        }],
        "melo_tts_zh_en" => vec![TtsSpeakerMeta {
            id: 0,
            code: "melo_zh_en",
            name: "MeloTTS 中英女声".to_owned(),
            gender: "female",
            gender_label: "女声",
            lang: "zh",
            lang_label: "中文普通话（中英混读）",
            sample_text: SAMPLE_ZH,
            recommended_for_zh: true,
        }],
        "qwen3_tts_0_6b" | "qwen3_tts_1_7b" => (0..QWEN3_TTS_SPEAKERS.len())
            .map(build_qwen3_tts_speaker)
            .collect(),
        "zipvoice_distill" => vec![
            TtsSpeakerMeta {
                id: 0,
                code: "news-female",
                name: "标准新闻女声".to_owned(),
                gender: "female",
                gender_label: "女声",
                lang: "zh",
                lang_label: "中文普通话（中英混读）",
                sample_text: SAMPLE_ZH,
                recommended_for_zh: true,
            },
            TtsSpeakerMeta {
                id: 1,
                code: "news-female-2",
                name: "柔和新闻女声".to_owned(),
                gender: "female",
                gender_label: "女声",
                lang: "zh",
                lang_label: "中文普通话（中英混读）",
                sample_text: SAMPLE_ZH,
                recommended_for_zh: true,
            },
        ],
        "moss_vits" => vec![TtsSpeakerMeta {
            id: 0,
            code: "moss",
            name: "MOSS 原声（流浪地球）".to_owned(),
            gender: "male",
            gender_label: "男声",
            lang: "zh",
            lang_label: "中文普通话（只念中文）",
            sample_text: SAMPLE_ZH,
            recommended_for_zh: true,
        }],
        crate::local_models::QWEN3_TTS_1_7B_CLONE_ID => vec![TtsSpeakerMeta {
            id: 0,
            code: "custom_clone",
            name: "参考录音克隆声线（在下方上传 WAV）".to_owned(),
            gender: "neutral",
            gender_label: "克隆",
            lang: "zh",
            lang_label: "中英等 10 语种零样本克隆",
            sample_text: SAMPLE_ZH,
            recommended_for_zh: true,
        }],
        _ => return None,
    };

    speakers.sort_by_key(|s| (lang_sort_rank(s.lang), s.id));

    let count_lang = |code: &str| speakers.iter().filter(|s| s.lang == code).count();
    let mut languages = Vec::new();
    let zh_count = count_lang("zh");
    if zh_count > 0 {
        languages.push(TtsLanguagePack {
            code: "zh",
            label: "中文普通话（中英混读）",
            count: zh_count,
            sample_text: SAMPLE_ZH,
            recommended: true,
            note: Some("内置中文词典与数字/日期读法规则，日常中文与英文术语混读最自然"),
        });
    }
    let dialect_count = count_lang("zh-dialect");
    if dialect_count > 0 {
        languages.push(TtsLanguagePack {
            code: "zh-dialect",
            label: "中文方言 / 地方口音（非标准普通话）",
            count: dialect_count,
            sample_text: SAMPLE_ZH,
            recommended: false,
            note: Some("四川话、北京口音等特色方言声线；日常标准普通话播报请选上方普通话分组音色"),
        });
    }
    let us_count = count_lang("en-US");
    if us_count > 0 {
        languages.push(TtsLanguagePack {
            code: "en-US",
            label: "美式英语 (en-US)",
            count: us_count,
            sample_text: SAMPLE_EN_US,
            recommended: false,
            note: Some("内置美式英语词典，适合纯英文播报；直接读中文会带外语口音"),
        });
    }
    let gb_count = count_lang("en-GB");
    if gb_count > 0 {
        languages.push(TtsLanguagePack {
            code: "en-GB",
            label: "英式英语 (en-GB)",
            count: gb_count,
            sample_text: SAMPLE_EN_GB,
            recommended: false,
            note: Some("英式发音声线，适合英文播报；直接读中文会带外语口音"),
        });
    }
    let accent_count = count_lang("accent");
    if accent_count > 0 {
        languages.push(TtsLanguagePack {
            code: "accent",
            label: "多语种扩展声线（西/法/印/意/日/葡）",
            count: accent_count,
            sample_text: SAMPLE_ACCENT,
            recommended: false,
            note: Some(
                "权重自带的多国发音人声线；当前离线引擎加载中英双语词库，读中文会带明显外语腔调",
            ),
        });
    }

    Some(TtsModelVoiceCatalog {
        model_id: spec.id,
        label: spec.label,
        note: spec.note,
        default_speaker,
        languages,
        speakers,
    })
}

/// 查找单个音色的定义与代表性试听句。
pub fn tts_speaker_meta(model_id: &str, speaker: i32) -> Option<TtsSpeakerMeta> {
    let catalog = tts_voice_catalog(model_id)?;
    catalog.speakers.into_iter().find(|s| s.id == speaker)
}

/// 后台自动预缓存顺序：默认音色第一 → 其余中文音色 → 英语及多语种音色。
/// 零样本克隆模型（`qwen3_tts_1_7b_clone`）音色随用户上传录音动态变化，不预烘静态试听文件。
pub fn tts_warmup_plan(model_id: &str) -> Vec<TtsSpeakerMeta> {
    if model_id == crate::local_models::QWEN3_TTS_1_7B_CLONE_ID {
        return Vec::new();
    }
    let Some(mut catalog) = tts_voice_catalog(model_id) else {
        return Vec::new();
    };
    let default_id = catalog.default_speaker;
    catalog.speakers.sort_by_key(|s| {
        let is_default = if s.id == default_id { 0u8 } else { 1u8 };
        (is_default, lang_sort_rank(s.lang), s.id)
    });
    catalog.speakers
}

/// 指定模型试听缓存根目录：`<models_root>/.tts-previews/<model_id>`。
pub fn model_preview_root(models_root: &Path, model_id: &str) -> Option<PathBuf> {
    let spec = spec_of(model_id, ModelKind::Tts)?;
    Some(models_root.join(".tts-previews").join(spec.id))
}

/// 单个音色试听 WAV 文件路径：`<models_root>/.tts-previews/<model_id>/v1/sid_<speaker>.wav`。
pub fn preview_wav_path(models_root: &Path, model_id: &str, speaker: i32) -> Option<PathBuf> {
    let root = model_preview_root(models_root, model_id)?;
    tts_speaker_meta(model_id, speaker)?;
    Some(
        root.join(PREVIEW_CACHE_VERSION)
            .join(format!("sid_{speaker}.wav")),
    )
}

fn looks_like_valid_wav(bytes: &[u8]) -> bool {
    bytes.len() > 128 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

fn is_plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir() && !is_link_or_reparse(&m))
}

fn is_plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file() && !is_link_or_reparse(&m))
}

fn is_preview_version_dir(name: &str) -> bool {
    name.strip_prefix('v')
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn verified_existing_preview_version_dir(models_root: &Path, model_id: &str) -> Option<PathBuf> {
    let spec = spec_of(model_id, ModelKind::Tts)?;
    let previews_base = models_root.join(".tts-previews");
    if !is_plain_dir(&previews_base) {
        return None;
    }
    let model_dir = previews_base.join(spec.id);
    if !is_plain_dir(&model_dir) {
        return None;
    }
    let version_dir = model_dir.join(PREVIEW_CACHE_VERSION);
    if !is_plain_dir(&version_dir) {
        return None;
    }
    Some(version_dir)
}

fn ensure_plain_preview_version_dir(models_root: &Path, model_id: &str) -> Result<PathBuf, String> {
    let spec =
        spec_of(model_id, ModelKind::Tts).ok_or_else(|| "未知的合成模型或音色编号".to_owned())?;
    let mut cur = models_root.to_path_buf();
    for seg in [".tts-previews", spec.id, PREVIEW_CACHE_VERSION] {
        cur.push(seg);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_link_or_reparse(&meta) || !meta.file_type().is_dir() {
                    return Err("试听缓存目录包含符号链接或非目录节点，拒绝写入".into());
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&cur).map_err(|e| format!("创建试听缓存目录失败：{e}"))?;
                let meta =
                    fs::symlink_metadata(&cur).map_err(|e| format!("校验试听缓存目录失败：{e}"))?;
                if is_link_or_reparse(&meta) || !meta.file_type().is_dir() {
                    return Err("试听缓存目录校验未通过".into());
                }
            }
            Err(err) => return Err(format!("读取试听缓存目录状态失败：{err}")),
        }
    }
    Ok(cur)
}

pub fn has_cached_preview(models_root: &Path, model_id: &str, speaker: i32) -> bool {
    if tts_speaker_meta(model_id, speaker).is_none() {
        return false;
    }
    let Some(version_dir) = verified_existing_preview_version_dir(models_root, model_id) else {
        return false;
    };
    let path = version_dir.join(format!("sid_{speaker}.wav"));
    if !is_plain_file(&path) {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if meta.len() <= 128 {
        return false;
    }
    use std::io::Read as _;
    let mut header = [0u8; 12];
    file.read_exact(&mut header).is_ok() && &header[0..4] == b"RIFF" && &header[8..12] == b"WAVE"
}

pub fn read_cached_preview(models_root: &Path, model_id: &str, speaker: i32) -> Option<Vec<u8>> {
    tts_speaker_meta(model_id, speaker)?;
    let version_dir = verified_existing_preview_version_dir(models_root, model_id)?;
    let path = version_dir.join(format!("sid_{speaker}.wav"));
    if !is_plain_file(&path) {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    looks_like_valid_wav(&bytes).then_some(bytes)
}

pub fn write_cached_preview_atomic(
    models_root: &Path,
    model_id: &str,
    speaker: i32,
    wav_bytes: &[u8],
) -> Result<PathBuf, String> {
    if !looks_like_valid_wav(wav_bytes) {
        return Err("试听 WAV 数据无效或过短".into());
    }
    if tts_speaker_meta(model_id, speaker).is_none() {
        return Err("未知的合成模型或音色编号".into());
    }
    if fs::symlink_metadata(models_root).is_err() {
        fs::create_dir_all(models_root).map_err(|e| format!("创建模型根目录失败：{e}"))?;
    }
    if !is_plain_dir(models_root) {
        return Err("模型根目录无效或包含符号链接".into());
    }
    let parent = ensure_plain_preview_version_dir(models_root, model_id)?;
    let dst = parent.join(format!("sid_{speaker}.wav"));
    if let Ok(existing) = fs::symlink_metadata(&dst)
        && (is_link_or_reparse(&existing) || !existing.file_type().is_file())
    {
        return Err("目标试听缓存文件为符号链接或非常规文件，拒绝覆盖".into());
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(
        "sid_{speaker}.wav.tmp.{}_{nanos}",
        std::process::id()
    ));
    fs::write(&tmp, wav_bytes).map_err(|e| format!("写入试听缓存临时文件失败：{e}"))?;
    if let Err(e) = fs::rename(&tmp, &dst) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("落盘试听缓存文件失败：{e}"));
    }
    prune_stale_preview_versions(models_root, model_id);
    Ok(dst)
}

/// 清理指定模型目录下旧版本（`v<数字>` 且非当前 [`PREVIEW_CACHE_VERSION`]，如 `v1`～`v3`）的试听缓存子目录；
/// 逐级校验普通非链接目录，不触碰 `prosody-v1` 等非试听派生目录或任何符号链接/重解析点。
pub fn prune_stale_preview_versions(models_root: &Path, model_id: &str) {
    let Some(spec) = spec_of(model_id, ModelKind::Tts) else {
        return;
    };
    let previews_base = models_root.join(".tts-previews");
    if !is_plain_dir(&previews_base) {
        return;
    }
    let root = previews_base.join(spec.id);
    if !is_plain_dir(&root) {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !is_preview_version_dir(name_str) || name_str == PREVIEW_CACHE_VERSION {
            continue;
        }
        let path = entry.path();
        if is_plain_dir(&path) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

pub fn remove_model_previews(models_root: &Path, model_id: &str) {
    let Some(spec) = spec_of(model_id, ModelKind::Tts) else {
        return;
    };
    let previews_base = models_root.join(".tts-previews");
    if !is_plain_dir(&previews_base) {
        return;
    }
    let dir = previews_base.join(spec.id);
    if is_plain_dir(&dir) {
        let _ = fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn qwen3_tts_1_7b_maps_speed_to_coarse_instructions_and_0_6b_never_gets_any() {
        let big = crate::local_models::spec_of("qwen3_tts_1_7b", ModelKind::Tts).unwrap();
        let small = crate::local_models::spec_of("qwen3_tts_0_6b", ModelKind::Tts).unwrap();
        assert_eq!(
            speech_tts_instructions(big, 1.0),
            QWEN3_TTS_DEFAULT_INSTRUCTIONS,
            "1.7B 默认语速也启用自然日常口语引导"
        );
        assert_eq!(
            speech_tts_instructions(big, 0.95),
            QWEN3_TTS_DEFAULT_INSTRUCTIONS
        );
        assert_eq!(
            speech_tts_instructions(big, f32::NAN),
            QWEN3_TTS_DEFAULT_INSTRUCTIONS
        );
        for speed in [0.5, 0.8, 1.0, 1.2, 2.0] {
            assert!(
                speech_tts_instructions(big, speed).contains("日常聊天口吻"),
                "五档语速均保持自然聊天口吻引导: {speed}"
            );
        }
        assert!(speech_tts_instructions(big, 0.8).contains("稍慢"));
        assert!(speech_tts_instructions(big, 0.5).contains("很慢"));
        assert!(speech_tts_instructions(big, 1.2).contains("稍快"));
        assert!(speech_tts_instructions(big, 2.0).contains("非常快"));
        for speed in [0.5, 0.8, 1.0, 1.2, 2.0] {
            assert_eq!(
                speech_tts_instructions(small, speed),
                "",
                "0.6B 拒收非空指令"
            );
        }
        let catalog = tts_voice_catalog("qwen3_tts_1_7b").unwrap();
        assert_eq!(catalog.speakers.len(), 9, "1.7B 与 0.6B 同一套 9 个音色");
    }

    use super::*;
    use crate::local_models::{CATALOG, ModelKind};

    #[test]
    fn every_tts_model_in_catalog_has_complete_voice_and_language_metadata() {
        for spec in CATALOG.iter().filter(|s| s.kind == ModelKind::Tts) {
            let cat = tts_voice_catalog(spec.id).expect(spec.id);
            assert_eq!(cat.model_id, spec.id);
            assert!(!cat.languages.is_empty());
            let expected_total = spec.voices.map(|v| (v.max + 1) as usize).unwrap_or(1);
            assert_eq!(
                cat.speakers.len(),
                expected_total,
                "{} 音色总数须与 ModelSpec::voices 对齐",
                spec.id
            );
            let sum_by_lang: usize = cat.languages.iter().map(|l| l.count).sum();
            assert_eq!(sum_by_lang, expected_total);
            // 中文普通话始终排在首位，预热计划把默认音色放在第 0 位
            assert_eq!(cat.languages[0].code, "zh");
            assert_eq!(cat.speakers[0].lang, "zh");
            let warmup = tts_warmup_plan(spec.id);
            if spec.id == crate::local_models::QWEN3_TTS_1_7B_CLONE_ID {
                assert!(warmup.is_empty(), "动态参考音色克隆模型不预烘静态试听文件");
            } else {
                assert_eq!(warmup.len(), expected_total);
                assert_eq!(warmup[0].id, cat.default_speaker);
            }
        }
        let qwen_cat = tts_voice_catalog("qwen3_tts_0_6b").unwrap();
        let eric = qwen_cat.speakers.iter().find(|s| s.id == 4).unwrap();
        assert_eq!(
            eric.lang, "zh-dialect",
            "四川话音色单独归入方言组防误选为标准普通话"
        );
        assert!(!eric.recommended_for_zh);
        assert!(tts_voice_catalog("silero_vad").is_none());
        assert!(tts_voice_catalog("../evil").is_none());
    }

    #[test]
    fn preview_cache_roundtrip_validates_wav_and_cleans_up_on_remove() {
        let dir = tempfile::tempdir().unwrap();
        let mut fake_wav = Vec::with_capacity(200);
        fake_wav.extend_from_slice(b"RIFF");
        fake_wav.extend_from_slice(&(192u32).to_le_bytes());
        fake_wav.extend_from_slice(b"WAVE");
        fake_wav.resize(200, 0u8);

        assert!(!has_cached_preview(dir.path(), "kokoro", 45));
        let model_root = model_preview_root(dir.path(), "kokoro").unwrap();
        let stale_v1 = model_root.join("v1");
        let stale_v3 = model_root.join("v3");
        let non_version_vocab = model_root.join("vocab-v1");
        let prosody_dir = model_root.join("prosody-v1");
        fs::create_dir_all(&stale_v1).unwrap();
        fs::create_dir_all(&stale_v3).unwrap();
        fs::create_dir_all(&non_version_vocab).unwrap();
        fs::create_dir_all(&prosody_dir).unwrap();
        fs::write(stale_v3.join("sid_45.wav"), &fake_wav).unwrap();
        fs::write(non_version_vocab.join("keep.txt"), b"keep").unwrap();
        fs::write(prosody_dir.join("lexicon.txt"), b"keep").unwrap();
        assert!(!has_cached_preview(dir.path(), "kokoro", 45));

        write_cached_preview_atomic(dir.path(), "kokoro", 45, &fake_wav).unwrap();
        assert!(has_cached_preview(dir.path(), "kokoro", 45));
        assert!(
            !stale_v1.exists() && !stale_v3.exists(),
            "写入新版本试听缓存时自动清退旧版本目录 v1/v3"
        );
        assert!(
            non_version_vocab.join("keep.txt").is_file()
                && prosody_dir.join("lexicon.txt").is_file(),
            "非 v<数字> 派生目录（vocab-v1 / prosody-v1）不得被误删"
        );
        assert_eq!(
            read_cached_preview(dir.path(), "kokoro", 45).unwrap().len(),
            200
        );

        // 拒绝越界音色与损坏 WAV
        assert!(write_cached_preview_atomic(dir.path(), "kokoro", 999, &fake_wav).is_err());
        assert!(write_cached_preview_atomic(dir.path(), "kokoro", 46, b"not-a-wav").is_err());

        remove_model_previews(dir.path(), "kokoro");
        assert!(!has_cached_preview(dir.path(), "kokoro", 45));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = tempfile::tempdir().unwrap();
            let outside_v3 = outside.path().join("v3");
            fs::create_dir_all(&outside_v3).unwrap();
            let outside_marker = outside_v3.join("must_stay.txt");
            fs::write(&outside_marker, b"safe").unwrap();

            let link_root = tempfile::tempdir().unwrap();
            let previews_parent = link_root.path().join(".tts-previews");
            fs::create_dir_all(&previews_parent).unwrap();
            symlink(outside.path(), previews_parent.join("kokoro")).unwrap();

            prune_stale_preview_versions(link_root.path(), "kokoro");
            remove_model_previews(link_root.path(), "kokoro");
            assert!(
                write_cached_preview_atomic(link_root.path(), "kokoro", 45, &fake_wav).is_err(),
                "父级为软链时拒绝写入"
            );
            assert!(
                outside_marker.is_file(),
                "父级为软链时 prune / remove 绝不越界删除外部目录"
            );
        }
    }
}

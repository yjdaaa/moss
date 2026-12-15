//! 语音链路模型组合的真机实测与试跑估算耗时持久化（`<runtime_root>/voice-scheme-latencies.json`）。
//!
//! 覆盖全部本地预设与云端 / Edge / Colab / 受管声音克隆混搭组合；仅记录脱敏后的组合标识
//! （`{vad}|{kws}|{asr}|{tts}@{llm}`）与纯数值毫秒耗时，绝不保存任何对话文本、音频、设备地址或密钥。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use moss_voice::local_models::{self, ModelKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 每套（本地模型组合 + 当前大模型）最多保留最近多少轮真实小智开口耗时（滑动窗口）。
pub(super) const SCHEME_REAL_WINDOW: usize = 10;
const MAX_SCHEME_KEYS: usize = 64;
const SCHEME_LATENCY_FILE: &str = "voice-scheme-latencies.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct SchemeLatencyEntry {
    /// 最近最多 [`SCHEME_REAL_WINDOW`] 轮真实小智对话的有效 `voice_to_voice_ms`（按时间旧 → 新排列）。
    #[serde(default)]
    pub real_samples_ms: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_updated_at_ms: Option<u64>,
    /// 最近一次「测一下」（连贯试跑）估算的 `first_audio_ms`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_updated_at_ms: Option<u64>,
}

impl SchemeLatencyEntry {
    fn last_touched_ms(&self) -> u64 {
        self.real_updated_at_ms
            .unwrap_or(0)
            .max(self.estimate_updated_at_ms.unwrap_or(0))
    }
}

pub(super) struct SchemeLatencyStore {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, SchemeLatencyEntry>>,
    save_lock: Mutex<()>,
}

/// 校验并规范化模型标签（允许可选折叠连续空白为 `_` 以兼容受管声音克隆展示名如 `GPT-SoVITS v2ProPlus`）。
/// 折叠空白前先做脱敏一致性核验，确保 `Bearer ...` / `token ...` / URL / IP / 路径 / 密钥一概拦截，
/// 同时显式拒绝 `fallback` 与 `unknown` 防止降级或未配置轮次污染真机统计。
fn normalize_safe_model_tag(raw: &str, collapse_whitespace: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 120 {
        return None;
    }
    if trimmed.chars().any(char::is_control) {
        return None;
    }
    if !collapse_whitespace && trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let redacted = moss_voice::redact::redact_line(trimmed);
    let scrubbed = moss_voice_providers::scrub_diagnostic_text(&redacted);
    if scrubbed != trimmed {
        return None;
    }
    let normalized = if collapse_whitespace {
        trimmed.split_whitespace().collect::<Vec<_>>().join("_")
    } else {
        trimmed.to_owned()
    };
    if normalized.is_empty() || normalized.len() > 120 {
        return None;
    }
    if normalized.contains("://")
        || normalized.contains("..")
        || normalized.contains(['?', '&', '=', '#', '\\', '@', '|'])
        || normalized.starts_with(['/', '~'])
    {
        return None;
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        // 拦截类似 C:... 的盘符路径前缀，但放行 qwen3:8b 等含单字符前缀外带冒号的正常标签
        if bytes.len() == 2 || matches!(bytes[2], b'/' | b'\\') {
            return None;
        }
    }
    let lower = normalized.to_ascii_lowercase();
    if lower == "fallback"
        || lower == "unknown"
        || lower.starts_with("sk-")
        || lower.starts_with("bearer")
        || lower.contains("api_key")
    {
        return None;
    }
    Some(normalized)
}

impl SchemeLatencyStore {
    pub(super) fn load(runtime_root: &Path) -> Arc<Self> {
        let path = runtime_root.join(SCHEME_LATENCY_FILE);
        let loaded = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<BTreeMap<String, SchemeLatencyEntry>>(&raw).ok())
            .map(Self::sanitize_map)
            .unwrap_or_default();
        Arc::new(Self {
            path,
            entries: Mutex::new(loaded),
            save_lock: Mutex::new(()),
        })
    }

    fn validate_stored_key(key: &str) -> Option<String> {
        let (base, llm) = key.split_once('@')?;
        let mut parts = base.split('|');
        let vad = parts.next()?;
        let kws = parts.next()?;
        let asr = parts.next()?;
        let tts = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        Self::combo_key(vad, Some(kws), asr, tts, llm)
    }

    fn sanitize_map(
        raw: BTreeMap<String, SchemeLatencyEntry>,
    ) -> BTreeMap<String, SchemeLatencyEntry> {
        let mut out = BTreeMap::new();
        for (key, mut entry) in raw {
            let Some(clean_key) = Self::validate_stored_key(&key) else {
                continue;
            };
            if entry.real_samples_ms.len() > SCHEME_REAL_WINDOW {
                let drop_n = entry.real_samples_ms.len() - SCHEME_REAL_WINDOW;
                entry.real_samples_ms.drain(0..drop_n);
            }
            if entry.real_samples_ms.is_empty() && entry.estimate_ms.is_none() {
                continue;
            }
            out.insert(clean_key, entry);
        }
        Self::trim_map(&mut out);
        out
    }

    fn trim_map(map: &mut BTreeMap<String, SchemeLatencyEntry>) {
        while map.len() > MAX_SCHEME_KEYS {
            let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, entry)| entry.last_touched_ms())
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&oldest_key);
        }
    }

    pub(super) fn combo_key(
        vad: &str,
        kws: Option<&str>,
        asr: &str,
        tts: &str,
        llm: &str,
    ) -> Option<String> {
        let vad = vad.trim();
        if vad != "energy" && local_models::spec_of(vad, ModelKind::Vad).is_none() {
            return None;
        }
        let kws_str = match kws.map(str::trim).filter(|s| !s.is_empty() && *s != "-") {
            Some(id) if local_models::spec_of(id, ModelKind::Kws).is_some() => id,
            Some(_) => return None,
            None => "-",
        };
        let asr_trimmed = asr.trim();
        let asr_clean = if local_models::spec_of(asr_trimmed, ModelKind::Asr).is_some() {
            asr_trimmed.to_owned()
        } else {
            normalize_safe_model_tag(asr_trimmed, true)?
        };
        let tts_trimmed = tts.trim();
        let tts_clean = if local_models::spec_of(tts_trimmed, ModelKind::Tts).is_some() {
            tts_trimmed.to_owned()
        } else {
            normalize_safe_model_tag(tts_trimmed, true)?
        };
        let llm_clean = normalize_safe_model_tag(llm, false)?;
        Some(format!(
            "{vad}|{kws_str}|{asr_clean}|{tts_clean}@{llm_clean}"
        ))
    }

    /// 从一组标准诊断标签（`VAD:` / `Kws:` / `ASR:` / `TTS:` / `LLM:`）构造组合键；
    /// 运行中 `Conversation::model_labels()`、`TurnTiming.models` 与停止态配置推断共用同一入口。
    pub(super) fn combo_key_from_labels(labels: &[String]) -> Option<String> {
        let mut vad = None;
        let mut kws = None;
        let mut asr = None;
        let mut tts = None;
        let mut llm = None;
        for item in labels {
            if let Some(v) = item.strip_prefix("VAD:") {
                vad = Some(v);
            } else if let Some(v) = item.strip_prefix("Kws:") {
                kws = Some(v);
            } else if let Some(v) = item.strip_prefix("ASR:") {
                asr = Some(v);
            } else if let Some(v) = item.strip_prefix("TTS:") {
                tts = Some(v);
            } else if let Some(v) = item.strip_prefix("LLM:") {
                llm = Some(v);
            }
        }
        Self::combo_key(vad?, kws, asr?, tts?, llm?)
    }

    pub(super) fn combo_key_from_timing(
        timing: &moss_voice_server::TurnTiming,
    ) -> Option<(String, u64)> {
        if timing.simulated {
            return None;
        }
        let ms = timing.voice_to_voice_ms?;
        let key = Self::combo_key_from_labels(&timing.models)?;
        Some((key, ms))
    }

    pub(super) fn record_real_turn(self: &Arc<Self>, timing: &moss_voice_server::TurnTiming) {
        let Some((key, ms)) = Self::combo_key_from_timing(timing) else {
            return;
        };
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            let entry = guard.entry(key).or_default();
            entry.real_samples_ms.push(ms);
            if entry.real_samples_ms.len() > SCHEME_REAL_WINDOW {
                let drop_n = entry.real_samples_ms.len() - SCHEME_REAL_WINDOW;
                entry.real_samples_ms.drain(0..drop_n);
            }
            let prev_at = entry.real_updated_at_ms.unwrap_or(0);
            entry.real_updated_at_ms = Some(prev_at.max(timing.at_ms));
            Self::trim_map(&mut guard);
        }
        self.schedule_flush();
    }

    pub(super) fn record_estimate(self: &Arc<Self>, key: String, estimate_ms: u64, at_ms: u64) {
        let Some(clean_key) = Self::validate_stored_key(&key) else {
            return;
        };
        {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            let entry = guard.entry(clean_key).or_default();
            entry.estimate_ms = Some(estimate_ms);
            let prev_at = entry.estimate_updated_at_ms.unwrap_or(0);
            entry.estimate_updated_at_ms = Some(prev_at.max(at_ms));
            Self::trim_map(&mut guard);
        }
        self.schedule_flush();
    }

    pub(super) fn snapshot_json(&self) -> Value {
        let guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        serde_json::to_value(&*guard).unwrap_or_else(|_| serde_json::json!({}))
    }

    fn schedule_flush(self: &Arc<Self>) {
        let store = Arc::clone(self);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(move || store.flush_now());
        } else {
            store.flush_now();
        }
    }

    fn flush_now(&self) {
        static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
        let _io = self.save_lock.lock().unwrap_or_else(|p| p.into_inner());
        let snapshot = self
            .entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Ok(bytes) = serde_json::to_vec(&snapshot) else {
            return;
        };
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp = parent.join(format!(
                ".{SCHEME_LATENCY_FILE}.{}.{seq}.tmp",
                std::process::id()
            ));
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

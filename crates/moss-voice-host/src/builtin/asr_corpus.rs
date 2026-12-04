//! 「对话记录与排障」过程记录录音试听、真值标注、问题标记与回归集宿主管理入口（仅经 `voice_asr_corpus_manage` 供受信任主窗口调用）。
//!
//! 隐私与安全边界：
//! - 仅提供 `set_process_trace`、`trace_audio`、`trace_label`、`trace_mark_issue`、`trace_unmark_issue`、`regression_list`、`regression_delete` 过程记录与回归集操作，以及 n213 的对话记录管理（`chat_log_list`、`chat_log_stats`、`chat_log_delete`、`chat_log_clear_process_trace`，实现见 `chat_log.rs`）；
//! - 录音读取、`.label.json` 写入与 `<runtime>/voice-bench/regression/<case-id>/` 读写前逐级校验祖先非符号链接/重解析点，Unix 权限 `0700`/`0600`，绝不暴露本机绝对路径；
//! - 录音、真值标注、问题标记与回归集绝不进入 `diagnostics_bundle()`、`ProcessTrace` 附件或声纹识别链路。

use std::path::{Path, PathBuf};

use moss_voice::CenterError;
use serde_json::{Value, json};

use super::*;

pub const REGRESSION_DIR_REL: &str = "voice-bench/regression";
const MAX_TRACE_WAV_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LABEL_JSON_BYTES: u64 = 256 * 1024;
const MAX_REGRESSION_CASES: usize = 500;
const VALID_CORPUS_TAGS: &[&str] = &["命令词", "数字", "材料名", "有噪声"];
pub(super) const VALID_ISSUE_TYPES: &[&str] = &[
    "asr_wrong",
    "reply_or_action_wrong",
    "premature_interrupt",
    "voice_wrong",
    // 2026-11-29 n152：该回答却没出声（没回复或没播报），与“声音不对”（音色、语速）分开统计
    "no_reply",
    // n153：不该回却回了 / 反应太慢 / 插话打断不了
    "false_trigger",
    "too_slow",
    "cannot_interrupt",
    "other",
];

fn validate_case_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return Err("回归用例编号须为 1~96 位字母、数字、下划线或连字符".into());
    }
    if trimmed.starts_with('.')
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("回归用例编号包含非法字符或路径段".into());
    }
    let upper = trimmed.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return Err("回归用例编号不能使用系统保留名称".into());
    }
    Ok(trimmed.to_owned())
}

fn derive_regression_case_id(date: &str, stem: &str) -> String {
    let raw = format!("{date}_{stem}");
    let mut out = String::with_capacity(raw.len().min(96));
    for ch in raw.chars() {
        if out.len() >= 96 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "case".to_owned()
    } else {
        out
    }
}

fn validate_optional_tool_name(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if text.len() > 100
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
    {
        return Err("期望工具名仅允许 1~100 位字母、数字、下划线、点、冒号或连字符".into());
    }
    Ok(Some(text.to_owned()))
}

#[derive(Debug, Clone)]
pub(super) struct TraceVoiceEntry {
    pub stem: String,
    pub rel_path: String,
    pub path: PathBuf,
    pub modified_ms: u64,
}

fn check_trace_ancestry(
    trace_root: &Path,
    runtime_root: &Path,
    target: &Path,
) -> Result<(), String> {
    if trace_root.starts_with(runtime_root) {
        super::bench_recordings::ensure_safe_existing_ancestry(runtime_root, target)
    } else {
        super::bench_recordings::ensure_not_symlink(trace_root)?;
        super::bench_recordings::ensure_safe_existing_ancestry(trace_root, target)
    }
}

/// 扫描某日 `<trace_root>/<date>/voice-files/` 下的全部普通（非软链）WAV 附件，供状态查询、试听与真值标注复用。
pub(super) fn index_trace_voice_wavs(
    trace_root: &Path,
    runtime_root: &Path,
    date: &str,
) -> Result<Vec<TraceVoiceEntry>, String> {
    if date.len() != 10 || !date.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Err("过程记录日期格式非法".into());
    }
    let voice_files_dir = trace_root.join(date).join("voice-files");
    check_trace_ancestry(trace_root, runtime_root, &voice_files_dir)?;
    let Ok(dir_meta) = std::fs::symlink_metadata(&voice_files_dir) else {
        return Ok(Vec::new());
    };
    if super::bench_recordings::is_link_or_reparse(&dir_meta) || !dir_meta.is_dir() {
        return Ok(Vec::new());
    }
    let read_dir = std::fs::read_dir(&voice_files_dir)
        .map_err(|e| format!("读取过程记录录音目录失败：{e}"))?;
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if super::bench_recordings::is_link_or_reparse(&meta) || !meta.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(stem) = file_name.strip_suffix(".wav") else {
            continue;
        };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        entries.push(TraceVoiceEntry {
            stem: stem.to_owned(),
            rel_path: format!("{date}/voice-files/{file_name}"),
            path,
            modified_ms,
        });
    }
    Ok(entries)
}

/// 在已扫描的当日过程记录 WAV 列表中定位某一轮用户录音：
/// 优先精确命中 `preferred_rel`（`ProcessTrace::save_file` 返回的 `date/voice-files/{HHMMSSmmm}-{seq:06}-{dev_short}-t{turn}-user.wav`）；
/// 否则匹配 `{HHMMSSmmm}-{seq:06}-{dev_short}-t{turn}-user.wav` 或无前缀 `{dev_short}-t{turn}-user.wav`，同日多会话按最接近 `at_ms_hint` 消歧。
pub(super) fn match_trace_voice_wav<'a>(
    entries: &'a [TraceVoiceEntry],
    dev_short: &str,
    turn: u64,
    at_ms_hint: u64,
    preferred_rel: Option<&str>,
) -> Option<&'a TraceVoiceEntry> {
    if let Some(rel) = preferred_rel.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = rel.replace('\\', "/");
        if let Some(hit) = entries.iter().find(|e| e.rel_path == normalized) {
            return Some(hit);
        }
    }
    let bare_stem = format!("{dev_short}-t{turn}-user");
    let suffix = format!("-{bare_stem}");
    let mut candidates: Vec<&TraceVoiceEntry> = entries
        .iter()
        .filter(|e| e.stem == bare_stem || e.stem.ends_with(&suffix))
        .collect();
    if candidates.is_empty() {
        return None;
    }
    if candidates.len() == 1 {
        return Some(candidates[0]);
    }
    if at_ms_hint > 0 {
        candidates.sort_by_key(|e| (e.modified_ms.abs_diff(at_ms_hint), e.stem.as_str()));
        return Some(candidates[0]);
    }
    candidates.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| b.stem.cmp(&a.stem))
    });
    Some(candidates[0])
}

/// 安全读取单个 `.label.json`（校验祖先非软链/重解析点且文件体积不超过 256 KiB）。
pub(super) fn read_label_json_safe(
    base_root: &Path,
    runtime_root: &Path,
    path: &Path,
) -> Option<Value> {
    check_trace_ancestry(base_root, runtime_root, path).ok()?;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if super::bench_recordings::is_link_or_reparse(&meta)
        || !meta.is_file()
        || meta.len() > MAX_LABEL_JSON_BYTES
    {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

impl BuiltinVoice {
    fn trace_root_dir(&self) -> PathBuf {
        self.host
            .api_service
            .process_trace()
            .map(|t| t.directory_status().dir)
            .unwrap_or_else(|| {
                self.host
                    .runtime_root
                    .path
                    .join(laser_runtime::process_trace::TRACE_DIR)
            })
    }

    pub(super) fn regression_root(&self) -> PathBuf {
        self.host
            .runtime_root
            .path
            .join("voice-bench")
            .join("regression")
    }

    fn ensure_voice_files_dir(
        &self,
        trace_root: &Path,
        date: &str,
    ) -> Result<PathBuf, CenterError> {
        let voice_files_dir = trace_root.join(date).join("voice-files");
        if trace_root.starts_with(&self.host.runtime_root.path) {
            super::bench_recordings::ensure_safe_dir_under(
                &self.host.runtime_root.path,
                &voice_files_dir,
            )
            .map_err(internal)?;
        } else {
            super::bench_recordings::ensure_not_symlink(trace_root).map_err(internal)?;
            if !trace_root.exists() {
                std::fs::create_dir_all(trace_root).map_err(|e| internal(e.to_string()))?;
            }
            super::bench_recordings::ensure_safe_dir_under(trace_root, &voice_files_dir)
                .map_err(internal)?;
        }
        Ok(voice_files_dir)
    }

    fn scan_regression_cases(&self) -> Result<Vec<Value>, String> {
        let root = self.regression_root();
        super::bench_recordings::ensure_safe_existing_ancestry(
            &self.host.runtime_root.path,
            &root,
        )?;
        let Ok(root_meta) = std::fs::symlink_metadata(&root) else {
            return Ok(Vec::new());
        };
        if super::bench_recordings::is_link_or_reparse(&root_meta) || !root_meta.is_dir() {
            return Ok(Vec::new());
        }
        let read_dir = std::fs::read_dir(&root).map_err(|e| format!("扫描回归集目录失败：{e}"))?;
        let mut cases = Vec::new();
        for entry in read_dir.flatten() {
            if cases.len() >= MAX_REGRESSION_CASES {
                break;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if validate_case_id(&name).is_err() {
                continue;
            }
            let case_dir = entry.path();
            let Ok(dir_meta) = std::fs::symlink_metadata(&case_dir) else {
                continue;
            };
            if super::bench_recordings::is_link_or_reparse(&dir_meta) || !dir_meta.is_dir() {
                continue;
            }
            let case_json_path = case_dir.join("case.json");
            let audio_wav_path = case_dir.join("audio.wav");
            let (Ok(json_meta), Ok(wav_meta)) = (
                std::fs::symlink_metadata(&case_json_path),
                std::fs::symlink_metadata(&audio_wav_path),
            ) else {
                continue;
            };
            if super::bench_recordings::is_link_or_reparse(&json_meta)
                || !json_meta.is_file()
                || json_meta.len() > MAX_LABEL_JSON_BYTES
                || super::bench_recordings::is_link_or_reparse(&wav_meta)
                || !wav_meta.is_file()
                || wav_meta.len() > MAX_TRACE_WAV_BYTES
            {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&case_json_path) else {
                continue;
            };
            let Ok(mut parsed) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            if let Some(obj) = parsed.as_object_mut() {
                obj.insert("case_id".into(), Value::String(name));
                obj.insert("audio_bytes".into(), Value::from(wav_meta.len()));
            }
            cases.push(parsed);
        }
        cases.sort_by(|a, b| {
            let ta = a.get("created_at_ms").and_then(Value::as_u64).unwrap_or(0);
            let tb = b.get("created_at_ms").and_then(Value::as_u64).unwrap_or(0);
            tb.cmp(&ta).then_with(|| {
                let ia = a.get("case_id").and_then(Value::as_str).unwrap_or("");
                let ib = b.get("case_id").and_then(Value::as_str).unwrap_or("");
                ib.cmp(ia)
            })
        });
        Ok(cases)
    }

    fn summarize_regression_cases(cases: &[Value]) -> Value {
        let mut passed_count = 0usize;
        let mut failed_count = 0usize;
        let mut untested_count = 0usize;
        let mut last_run_at_ms: Option<u64> = None;
        for c in cases {
            let replay = c.get("last_replay").filter(|v| v.is_object());
            if let Some(r) = replay {
                if let Some(at) = r.get("at_ms").and_then(Value::as_u64) {
                    last_run_at_ms = Some(last_run_at_ms.map_or(at, |prev| prev.max(at)));
                }
                match r.get("passed").and_then(Value::as_bool) {
                    Some(true) => passed_count += 1,
                    Some(false) => failed_count += 1,
                    None => untested_count += 1,
                }
            } else {
                untested_count += 1;
            }
        }
        json!({
            "dir_rel": REGRESSION_DIR_REL,
            "total_cases": cases.len(),
            "passed_count": passed_count,
            "failed_count": failed_count,
            "untested_count": untested_count,
            "last_run_at_ms": last_run_at_ms,
        })
    }

    /// 供 `voice_builtin_status` 返回的无音频、无绝对路径轻量回归集统计（绝不进入 `diagnostics_bundle`）。
    pub(super) fn regression_summary(&self) -> Value {
        let cases = self.scan_regression_cases().unwrap_or_default();
        Self::summarize_regression_cases(&cases)
    }

    fn remove_regression_case_dir(&self, case_id: &str) -> Result<bool, CenterError> {
        let safe_id = validate_case_id(case_id)
            .map_err(|msg| CenterError::new("asr_corpus_invalid", 400, &msg))?;
        let case_dir = self.regression_root().join(&safe_id);
        super::bench_recordings::ensure_safe_existing_ancestry(
            &self.host.runtime_root.path,
            &case_dir,
        )
        .map_err(internal)?;
        let Ok(meta) = std::fs::symlink_metadata(&case_dir) else {
            return Ok(false);
        };
        if super::bench_recordings::is_link_or_reparse(&meta) {
            return Err(internal("拒绝删除符号链接回归用例目录"));
        }
        if !meta.is_dir() {
            return Ok(false);
        }
        let entries = std::fs::read_dir(&case_dir)
            .map_err(|e| internal(format!("读取回归用例目录失败：{e}")))?;
        for entry in entries.flatten() {
            let p = entry.path();
            let Ok(fm) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if super::bench_recordings::is_link_or_reparse(&fm) {
                return Err(internal("拒绝删除符号链接回归用例文件"));
            }
            if fm.is_file() {
                std::fs::remove_file(&p)
                    .map_err(|e| internal(format!("删除回归用例文件失败：{e}")))?;
            }
        }
        std::fs::remove_dir(&case_dir)
            .map_err(|e| internal(format!("删除回归用例目录失败：{e}")))?;
        Ok(true)
    }

    pub fn asr_corpus_manage(&self, input: &Value) -> Result<Value, CenterError> {
        let invalid = |msg: &str| CenterError::new("asr_corpus_invalid", 400, msg);
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");

        match action {
            "set_process_trace" => {
                let enabled = input
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| invalid("完整过程记录开关须为布尔值"))?;
                let ctrl = super::debug_inject::DesktopProcessTraceControl {
                    settings_file: self.settings_file(),
                    trace: self.host.api_service.process_trace().cloned(),
                };
                use moss_voice_server::debug_api::ProcessTraceControl as _;
                let res = ctrl.set_enabled(enabled).map_err(internal)?;
                self.invalidate_status_probe_cache();
                Ok(json!({
                    "process_trace_enabled": res.enabled,
                    "previous_enabled": res.previous_enabled,
                }))
            }
            "trace_audio" => {
                let date = input
                    .get("date")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.len() == 10 && s.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
                    .ok_or_else(|| invalid("缺少有效的记录日期"))?;
                let device_id = input
                    .get("device_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let turn = input.get("turn").and_then(Value::as_u64).unwrap_or(0);
                let at_ms_hint = input.get("at_ms").and_then(Value::as_u64).unwrap_or(0);
                let preferred_rel = input
                    .get("trace_audio_file")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let dev_short = moss_voice_server::device_short(device_id);
                let trace_root = self
                    .host
                    .api_service
                    .process_trace()
                    .map(|t| t.directory_status().dir)
                    .unwrap_or_else(|| {
                        self.host
                            .runtime_root
                            .path
                            .join(laser_runtime::process_trace::TRACE_DIR)
                    });
                let trace_entries =
                    index_trace_voice_wavs(&trace_root, &self.host.runtime_root.path, date)
                        .map_err(internal)?;
                let Some(hit) = match_trace_voice_wav(
                    &trace_entries,
                    &dev_short,
                    turn,
                    at_ms_hint,
                    preferred_rel,
                ) else {
                    return Err(CenterError::new(
                        "trace_audio_not_found",
                        404,
                        "未找到该轮过程记录录音",
                    ));
                };
                check_trace_ancestry(&trace_root, &self.host.runtime_root.path, &hit.path)
                    .map_err(internal)?;
                let meta =
                    std::fs::symlink_metadata(&hit.path).map_err(|e| internal(e.to_string()))?;
                if super::bench_recordings::is_link_or_reparse(&meta) || !meta.is_file() {
                    return Err(invalid("拒绝读取符号链接录音文件"));
                }
                if meta.len() > MAX_TRACE_WAV_BYTES {
                    return Err(invalid("录音文件超过 16 MB 上限，拒绝读取"));
                }
                let wav = std::fs::read(&hit.path).map_err(|e| internal(e.to_string()))?;
                let audio_data_url = moss_voice::models::audio_data_url(&wav, "audio/wav");
                Ok(json!({
                    "date": date,
                    "turn": turn,
                    "trace_audio_file": hit.rel_path,
                    "audio_data_url": audio_data_url,
                }))
            }
            "trace_label" => {
                let date = input
                    .get("date")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.len() == 10 && s.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
                    .ok_or_else(|| invalid("缺少有效的记录日期"))?;
                let reference_text = input
                    .get("reference_text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && s.chars().count() <= 500)
                    .ok_or_else(|| invalid("正确文字不能为空且不超过 500 字"))?;
                let device_id = input
                    .get("device_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let session_id = input
                    .get("session_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let turn = input.get("turn").and_then(Value::as_u64).unwrap_or(0);
                let at_ms_hint = input.get("at_ms").and_then(Value::as_u64).unwrap_or(0);
                let preferred_rel = input
                    .get("trace_audio_file")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let raw_text = input
                    .get("raw_text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let corrected_text = input
                    .get("corrected_text")
                    .and_then(Value::as_str)
                    .unwrap_or(raw_text);
                let input_source = input
                    .get("input_source")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("live_mic");
                let verified_correct = input
                    .get("verified_correct")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let tags: Vec<String> = input
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .filter(|t| VALID_CORPUS_TAGS.contains(t))
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let dev_short = moss_voice_server::device_short(device_id);
                let bare_stem = format!("{dev_short}-t{turn}-user");
                let turn_id = moss_voice_server::sanitize_turn_id(session_id, turn);
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let label_source = if input_source == "e2e_playback" {
                    "e2e-playback"
                } else {
                    "manual"
                };
                let label_json = json!({
                    "turn_id": turn_id,
                    "turn": turn,
                    "device_id": device_id,
                    "session_id": session_id,
                    "date": date,
                    "input_source": input_source,
                    "raw_text": raw_text,
                    "corrected_text": corrected_text,
                    "reference_text": reference_text,
                    "verified_correct": verified_correct,
                    "tags": tags,
                    "updated_at_ms": now_ms,
                    "label_source": label_source,
                });
                let trace_root = self.trace_root_dir();
                let trace_entries =
                    index_trace_voice_wavs(&trace_root, &self.host.runtime_root.path, date)
                        .map_err(internal)?;
                let matched_stem = match_trace_voice_wav(
                    &trace_entries,
                    &dev_short,
                    turn,
                    at_ms_hint,
                    preferred_rel,
                )
                .map(|e| e.stem.clone())
                .unwrap_or(bare_stem);
                let voice_files_dir = self.ensure_voice_files_dir(&trace_root, date)?;
                let trace_label_path = voice_files_dir.join(format!("{matched_stem}.label.json"));
                let existing_issue = read_label_json_safe(
                    &trace_root,
                    &self.host.runtime_root.path,
                    &trace_label_path,
                )
                .and_then(|v| v.get("issue").cloned())
                .filter(|v| v.is_object());
                let mut label_json = label_json;
                if let Some(issue_obj) = existing_issue
                    && let Some(map) = label_json.as_object_mut()
                {
                    map.insert("issue".into(), issue_obj);
                }
                let serialized = format!(
                    "{}\n",
                    serde_json::to_string_pretty(&label_json).unwrap_or_default()
                );
                super::bench_recordings::write_private_atomic(
                    &trace_label_path,
                    serialized.as_bytes(),
                )
                .map_err(internal)?;

                if let Some(trace) = self
                    .host
                    .api_service
                    .process_trace()
                    .filter(|t| t.enabled())
                {
                    let flow = format!("语音·{dev_short}·第{turn}轮");
                    let step = format!(
                        "记录识别真值[音源：{input_source}]：原识别「{raw_text}」→ 正确文字「{reference_text}」"
                    );
                    trace.record("voice", &flow, "user_asr_label", &step, label_json.clone());
                }
                self.invalidate_status_probe_cache();
                Ok(json!({
                    "ok": true,
                    "label": label_json,
                }))
            }
            "trace_mark_issue" => {
                let date = input
                    .get("date")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.len() == 10 && s.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
                    .ok_or_else(|| invalid("缺少有效的记录日期"))?;
                let issue_type = input
                    .get("issue_type")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| VALID_ISSUE_TYPES.contains(s))
                    .ok_or_else(|| {
                        invalid(
                            "问题类型无效（仅支持 asr_wrong / reply_or_action_wrong / premature_interrupt / voice_wrong / no_reply / false_trigger / too_slow / cannot_interrupt / other）",
                        )
                    })?;
                let note = input
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or_default();
                if note.chars().count() > 500 {
                    return Err(invalid("期望说明不能超过 500 字"));
                }
                let expected_text = input
                    .get("expected_text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(txt) = expected_text
                    && txt.chars().count() > 500
                {
                    return Err(invalid("期望正确文字不能超过 500 字"));
                }
                let expected_tool =
                    validate_optional_tool_name(input.get("expected_tool").and_then(Value::as_str))
                        .map_err(|msg| invalid(&msg))?;
                let should_reply = match input.get("should_reply") {
                    None | Some(Value::Null) => None,
                    Some(Value::Bool(b)) => Some(*b),
                    Some(_) => return Err(invalid("should_reply 须为布尔值或 null")),
                };
                let max_latency_ms = match input.get("max_latency_ms") {
                    None | Some(Value::Null) => None,
                    Some(v) => {
                        let n = v
                            .as_u64()
                            .ok_or_else(|| invalid("时延上限须为 100~120000 的整数毫秒"))?;
                        if !(100..=120_000).contains(&n) {
                            return Err(invalid("时延上限须在 100~120000 毫秒之间"));
                        }
                        Some(n)
                    }
                };
                let device_id = input
                    .get("device_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let session_id = input
                    .get("session_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let turn = input.get("turn").and_then(Value::as_u64).unwrap_or(0);
                let at_ms_hint = input.get("at_ms").and_then(Value::as_u64).unwrap_or(0);
                let preferred_rel = input
                    .get("trace_audio_file")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let raw_text = input
                    .get("raw_text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let corrected_text = input
                    .get("corrected_text")
                    .and_then(Value::as_str)
                    .unwrap_or(raw_text);
                let reply = input
                    .get("reply")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let spoken = input
                    .get("spoken")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let outcome = input
                    .get("outcome")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let input_source = input
                    .get("input_source")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("live_mic");

                let dev_short = moss_voice_server::device_short(device_id);
                let trace_root = self.trace_root_dir();
                let trace_entries =
                    index_trace_voice_wavs(&trace_root, &self.host.runtime_root.path, date)
                        .map_err(internal)?;
                let Some(hit) = match_trace_voice_wav(
                    &trace_entries,
                    &dev_short,
                    turn,
                    at_ms_hint,
                    preferred_rel,
                ) else {
                    return Err(CenterError::new(
                        "trace_audio_not_found",
                        404,
                        "该轮未保存原始录音，无法标记问题并加入回归集（请先开启完整过程记录）",
                    ));
                };
                check_trace_ancestry(&trace_root, &self.host.runtime_root.path, &hit.path)
                    .map_err(internal)?;
                let wav_meta =
                    std::fs::symlink_metadata(&hit.path).map_err(|e| internal(e.to_string()))?;
                if super::bench_recordings::is_link_or_reparse(&wav_meta) || !wav_meta.is_file() {
                    return Err(invalid("拒绝读取符号链接录音文件"));
                }
                if wav_meta.len() > MAX_TRACE_WAV_BYTES {
                    return Err(invalid("录音文件超过 16 MB 上限，拒绝加入回归集"));
                }
                let wav_bytes = std::fs::read(&hit.path).map_err(|e| internal(e.to_string()))?;

                let voice_files_dir = self.ensure_voice_files_dir(&trace_root, date)?;
                let trace_label_path = voice_files_dir.join(format!("{}.label.json", hit.stem));
                let existing_label = read_label_json_safe(
                    &trace_root,
                    &self.host.runtime_root.path,
                    &trace_label_path,
                );
                let existing_case_id = existing_label
                    .as_ref()
                    .and_then(|v| v.get("issue"))
                    .and_then(|v| v.get("case_id"))
                    .and_then(Value::as_str)
                    .and_then(|s| validate_case_id(s).ok());
                let case_id =
                    existing_case_id.unwrap_or_else(|| derive_regression_case_id(date, &hit.stem));

                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let turn_id = moss_voice_server::sanitize_turn_id(session_id, turn);

                // 自动写入回归集 <runtime>/voice-bench/regression/<case-id>/{audio.wav,case.json}
                let case_dir = self.regression_root().join(&case_id);
                super::bench_recordings::ensure_safe_dir_under(
                    &self.host.runtime_root.path,
                    &case_dir,
                )
                .map_err(internal)?;
                let reg_wav_path = case_dir.join("audio.wav");
                super::bench_recordings::write_private_atomic(&reg_wav_path, &wav_bytes)
                    .map_err(internal)?;

                let reg_case_path = case_dir.join("case.json");
                let existing_case = if reg_case_path.exists() {
                    super::bench_recordings::ensure_safe_existing_ancestry(
                        &self.host.runtime_root.path,
                        &reg_case_path,
                    )
                    .map_err(internal)?;
                    std::fs::symlink_metadata(&reg_case_path)
                        .ok()
                        .filter(|m| {
                            !super::bench_recordings::is_link_or_reparse(m)
                                && m.is_file()
                                && m.len() <= MAX_LABEL_JSON_BYTES
                        })
                        .and_then(|_| std::fs::read_to_string(&reg_case_path).ok())
                        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                } else {
                    None
                };
                let created_at_ms = existing_case
                    .as_ref()
                    .and_then(|v| v.get("created_at_ms"))
                    .and_then(Value::as_u64)
                    .unwrap_or(now_ms);
                let prev_last_replay = existing_case
                    .as_ref()
                    .and_then(|v| v.get("last_replay"))
                    .cloned()
                    .unwrap_or(Value::Null);

                let effective_ref_text = expected_text.map(str::to_owned).or_else(|| {
                    existing_label
                        .as_ref()
                        .and_then(|v| v.get("reference_text"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                });

                let issue_obj = json!({
                    "type": issue_type,
                    "note": note,
                    "expected_text": expected_text,
                    "expected_tool": expected_tool,
                    "should_reply": should_reply,
                    "max_latency_ms": max_latency_ms,
                    "case_id": case_id,
                    "marked_at_ms": now_ms,
                });

                let tools_val = input
                    .get("tools")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let regression_case = json!({
                    "case_id": case_id,
                    "created_at_ms": created_at_ms,
                    "updated_at_ms": now_ms,
                    "issue_type": issue_type,
                    "note": note,
                    "source": {
                        "date": date,
                        "device_id": device_id,
                        "session_id": session_id,
                        "turn": turn,
                        "turn_id": turn_id,
                        "input_source": input_source,
                        "trace_audio_file": hit.rel_path,
                        "raw_asr": raw_text,
                        "corrected_asr": corrected_text,
                        "reply": reply,
                        "spoken": spoken,
                        "outcome": outcome,
                        "tools": tools_val,
                    },
                    "expect": {
                        "text": expected_text,
                        "tool": expected_tool,
                        "should_reply": should_reply,
                        "max_latency_ms": max_latency_ms,
                    },
                    "last_replay": prev_last_replay,
                });
                let case_serialized = format!(
                    "{}\n",
                    serde_json::to_string_pretty(&regression_case).unwrap_or_default()
                );
                super::bench_recordings::write_private_atomic(
                    &reg_case_path,
                    case_serialized.as_bytes(),
                )
                .map_err(internal)?;

                let existing_tags: Vec<String> = existing_label
                    .as_ref()
                    .and_then(|v| v.get("tags"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .filter(|t| VALID_CORPUS_TAGS.contains(t))
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let existing_verified = existing_label
                    .as_ref()
                    .and_then(|v| v.get("verified_correct"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let label_source = if input_source == "e2e_playback" {
                    "e2e-playback"
                } else {
                    "manual"
                };
                let mut label_json = json!({
                    "turn_id": turn_id,
                    "turn": turn,
                    "device_id": device_id,
                    "session_id": session_id,
                    "date": date,
                    "input_source": input_source,
                    "raw_text": raw_text,
                    "corrected_text": corrected_text,
                    "verified_correct": existing_verified,
                    "tags": existing_tags,
                    "updated_at_ms": now_ms,
                    "label_source": label_source,
                    "issue": issue_obj,
                });
                if let Some(ref_txt) = effective_ref_text
                    && let Some(map) = label_json.as_object_mut()
                {
                    map.insert("reference_text".into(), Value::String(ref_txt));
                }
                let label_serialized = format!(
                    "{}\n",
                    serde_json::to_string_pretty(&label_json).unwrap_or_default()
                );
                super::bench_recordings::write_private_atomic(
                    &trace_label_path,
                    label_serialized.as_bytes(),
                )
                .map_err(internal)?;

                if let Some(trace) = self
                    .host
                    .api_service
                    .process_trace()
                    .filter(|t| t.enabled())
                {
                    let flow = format!("语音·{dev_short}·第{turn}轮");
                    let step = format!("标记问题轮次（{issue_type}）并加入回归集：{case_id}");
                    trace.record("voice", &flow, "user_issue_mark", &step, issue_obj);
                }
                self.invalidate_status_probe_cache();
                Ok(json!({
                    "ok": true,
                    "case_id": case_id,
                    "label": label_json,
                    "regression_case": regression_case,
                    "regression": self.regression_summary(),
                }))
            }
            "trace_unmark_issue" => {
                let date = input
                    .get("date")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.len() == 10 && s.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
                    .ok_or_else(|| invalid("缺少有效的记录日期"))?;
                let device_id = input
                    .get("device_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let turn = input.get("turn").and_then(Value::as_u64).unwrap_or(0);
                let at_ms_hint = input.get("at_ms").and_then(Value::as_u64).unwrap_or(0);
                let preferred_rel = input
                    .get("trace_audio_file")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let remove_regression = input
                    .get("remove_regression")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let dev_short = moss_voice_server::device_short(device_id);
                let bare_stem = format!("{dev_short}-t{turn}-user");
                let trace_root = self.trace_root_dir();
                let trace_entries =
                    index_trace_voice_wavs(&trace_root, &self.host.runtime_root.path, date)
                        .map_err(internal)?;
                let matched_stem = match_trace_voice_wav(
                    &trace_entries,
                    &dev_short,
                    turn,
                    at_ms_hint,
                    preferred_rel,
                )
                .map(|e| e.stem.clone())
                .unwrap_or(bare_stem);
                let voice_files_dir = trace_root.join(date).join("voice-files");
                let trace_label_path = voice_files_dir.join(format!("{matched_stem}.label.json"));
                let mut existing_label = read_label_json_safe(
                    &trace_root,
                    &self.host.runtime_root.path,
                    &trace_label_path,
                );
                let case_id = input
                    .get("case_id")
                    .and_then(Value::as_str)
                    .and_then(|s| validate_case_id(s).ok())
                    .or_else(|| {
                        existing_label
                            .as_ref()
                            .and_then(|v| v.get("issue"))
                            .and_then(|v| v.get("case_id"))
                            .and_then(Value::as_str)
                            .and_then(|s| validate_case_id(s).ok())
                    })
                    .unwrap_or_else(|| derive_regression_case_id(date, &matched_stem));
                if let Some(label_val) = existing_label.as_mut()
                    && let Some(map) = label_val.as_object_mut()
                {
                    map.remove("issue");
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    map.insert("updated_at_ms".into(), Value::from(now_ms));
                    let _ = self.ensure_voice_files_dir(&trace_root, date)?;
                    let serialized = format!(
                        "{}\n",
                        serde_json::to_string_pretty(label_val).unwrap_or_default()
                    );
                    super::bench_recordings::write_private_atomic(
                        &trace_label_path,
                        serialized.as_bytes(),
                    )
                    .map_err(internal)?;
                }
                let removed_regression = if remove_regression {
                    self.remove_regression_case_dir(&case_id)?
                } else {
                    false
                };
                self.invalidate_status_probe_cache();
                Ok(json!({
                    "ok": true,
                    "case_id": case_id,
                    "removed_regression": removed_regression,
                    "regression": self.regression_summary(),
                }))
            }
            "regression_list" => {
                let cases = self.scan_regression_cases().map_err(internal)?;
                let summary = Self::summarize_regression_cases(&cases);
                Ok(json!({
                    "ok": true,
                    "dir_rel": REGRESSION_DIR_REL,
                    "summary": summary,
                    "cases": cases,
                }))
            }
            "regression_delete" => {
                let clear = input.get("clear").and_then(Value::as_bool).unwrap_or(false);
                let deleted_count = if clear {
                    let confirmed = input
                        .get("confirmed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if !confirmed {
                        return Err(CenterError::new(
                            "confirmation_required",
                            400,
                            "清空全部回归用例前需要明确确认",
                        ));
                    }
                    let cases = self.scan_regression_cases().map_err(internal)?;
                    let mut count = 0usize;
                    for c in &cases {
                        if let Some(cid) = c.get("case_id").and_then(Value::as_str)
                            && self.remove_regression_case_dir(cid)?
                        {
                            count += 1;
                        }
                    }
                    count
                } else {
                    let raw_id = input
                        .get("case_id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| invalid("缺少要删除的回归用例编号"))?;
                    usize::from(self.remove_regression_case_dir(raw_id)?)
                };
                self.invalidate_status_probe_cache();
                let cases = self.scan_regression_cases().map_err(internal)?;
                let summary = Self::summarize_regression_cases(&cases);
                Ok(json!({
                    "ok": true,
                    "deleted_count": deleted_count,
                    "summary": summary,
                    "cases": cases,
                }))
            }
            // n213：对话记录的搜索翻页、统计、删单条与清空过程记录（同属“对话记录与排障”面板）
            "chat_log_list"
            | "chat_log_stats"
            | "chat_log_delete"
            | "chat_log_clear_process_trace" => self.chat_log_action(action, input),
            _ => Err(invalid("不支持的过程记录标注操作")),
        }
    }
}

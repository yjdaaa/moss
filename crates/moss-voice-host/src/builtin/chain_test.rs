//! 全链路五步连贯试跑（桌面按钮与本机 AI 调试入口共用，通过内部选项隔离行为差异）。

use std::time::Duration;

use laser_runtime::provider_registry::SlotProbeErrorCategory;
use moss_voice_server::jev::DecisionError;
use serde::Serialize;

use super::slot_probe::provider_error_to_category;
use super::*;

const CHAIN_STEP_KEYS: [&str; 5] = ["vad", "asr", "jev", "llm", "tts"];
const DEFAULT_CHAIN_PROMPT: &str = "你好，三毫米椴木刻字一般要注意什么？";
const MAX_AUDIO_BASE64_LEN: usize = 6 * 1024 * 1024;
/// 与真机会话 `moss_voice_server::session::PREROLL_MS`（1000 ms）一致：Silero / TEN-VAD 确认起音晚 0.4~0.9 秒，必须留足 1 秒前置音频才不会削掉句首字音。
const PREROLL_SAMPLES_16K: usize = 16_000;
const TAIL_PAD_SAMPLES_16K: usize = 3_200;

/// 整链试跑内部选项：桌面按钮保持原行为不变；本机 AI 调试入口启用句数上限、总时限、取消与禁写方案估算。
pub(super) struct ChainTestOptions {
    /// 尾步合成句数上限（桌面 `None` 不限；AI 调试入口 `Some(3)`）。
    pub(super) max_tts_sentences: Option<usize>,
    /// 整链总时限（桌面 `None`；AI 调试入口 `Some(180s)`）。
    pub(super) total_timeout: Option<Duration>,
    /// 外部取消信号（客户端断连或停机置 `true`）。
    pub(super) cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
    /// 是否将估算耗时落盘到 `voice-scheme-latencies.json`（桌面 `true`；AI 调试入口 `false`）。
    pub(super) record_scheme_latency: bool,
    /// 关闭 reqwest 0.13 底层自动重试（AI 调试入口 `true`，确保实际外发次数不超过预扣配额）。
    pub(super) disable_http_retries: bool,
    /// 云端 Jev 未绑定时按 `not_run` 跳过而非中断整链（桌面 `false`；AI 调试入口 `true`）。
    pub(super) skip_unbound_jev: bool,
    /// 是否执行重型本地合成显存冲突预检（桌面 `false` 保持原行为不变；AI 调试入口 `true`，全仓仅此一处检查）。
    pub(super) check_vram_conflict: bool,
    /// 在完成显存冲突预检后、任何本地进程启动与上游外发前执行的钩子（AI 调试入口用于原子预扣配额）。
    pub(super) before_outbound: Option<Box<dyn FnOnce() -> Result<(), CenterError>>>,
}

impl ChainTestOptions {
    pub(super) fn desktop_default() -> Self {
        Self {
            max_tts_sentences: None,
            total_timeout: None,
            cancel_rx: None,
            record_scheme_latency: true,
            disable_http_retries: false,
            skip_unbound_jev: false,
            check_vram_conflict: false,
            before_outbound: None,
        }
    }
}

/// 单个步骤的结构化元数据（本机 AI 调试接口返回，不含音频或对话原文）。
#[derive(Debug, Clone, Serialize)]
pub(super) struct ChainStepStructured {
    pub(super) key: &'static str,
    pub(super) status: &'static str,
    pub(super) elapsed_ms: Option<u64>,
    pub(super) first_token_ms: Option<u64>,
    pub(super) provider_id: Option<String>,
    pub(super) provider_name: Option<String>,
    pub(super) model_id: Option<String>,
    pub(super) source: Option<&'static str>,
    pub(super) fallback: bool,
    pub(super) category: Option<SlotProbeErrorCategory>,
}

impl ChainStepStructured {
    fn not_run(key: &'static str) -> Self {
        Self {
            key,
            status: "not_run",
            elapsed_ms: None,
            first_token_ms: None,
            provider_id: None,
            provider_name: None,
            model_id: None,
            source: None,
            fallback: false,
            category: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct StepIdentity {
    provider_id: Option<String>,
    provider_name: Option<String>,
    model_id: Option<String>,
    source: Option<&'static str>,
}

/// 整链试跑的结构化结果（供 `/debug/v1/voice/chain-test` 脱敏组装）。
#[derive(Debug, Clone)]
pub(super) struct ChainTestStructured {
    pub(super) ok: bool,
    pub(super) failed_step: Option<String>,
    pub(super) total_ms: u64,
    pub(super) prepare_ms: Option<u64>,
    pub(super) first_audio_ms: Option<u64>,
    pub(super) input_source: &'static str,
    pub(super) steps: Vec<ChainStepStructured>,
    pub(super) recognized_chars: Option<usize>,
    pub(super) reply_chars: Option<usize>,
}

pub(super) struct ChainTestOutcome {
    pub(super) desktop_json: Value,
    pub(super) structured: ChainTestStructured,
}

enum AwaitControl<T> {
    Ready(T),
    Cancelled,
    TimedOut,
}

fn check_cancelled(cancel_rx: Option<&tokio::sync::watch::Receiver<bool>>) -> bool {
    cancel_rx.is_some_and(|rx| *rx.borrow())
}

fn check_timed_out(deadline: Option<std::time::Instant>) -> bool {
    deadline.is_some_and(|dl| std::time::Instant::now() >= dl)
}

async fn wait_for_cancel(cancel_rx: Option<tokio::sync::watch::Receiver<bool>>) {
    match cancel_rx {
        Some(mut rx) => {
            if *rx.borrow() {
                return;
            }
            while rx.changed().await.is_ok() {
                if *rx.borrow() {
                    return;
                }
            }
            std::future::pending::<()>().await;
        }
        None => std::future::pending::<()>().await,
    }
}

async fn wait_for_deadline(deadline: Option<std::time::Instant>) {
    match deadline {
        Some(dl) => {
            let rem = dl.saturating_duration_since(std::time::Instant::now());
            if !rem.is_zero() {
                tokio::time::sleep(rem).await;
            }
        }
        None => std::future::pending::<()>().await,
    }
}

async fn await_with_control<F, T>(
    fut: F,
    cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
    deadline: Option<std::time::Instant>,
) -> AwaitControl<T>
where
    F: std::future::Future<Output = T>,
{
    if check_cancelled(cancel_rx.as_ref()) {
        return AwaitControl::Cancelled;
    }
    if check_timed_out(deadline) {
        return AwaitControl::TimedOut;
    }
    tokio::select! {
        biased;
        _ = wait_for_cancel(cancel_rx) => AwaitControl::Cancelled,
        _ = wait_for_deadline(deadline) => AwaitControl::TimedOut,
        res = fut => AwaitControl::Ready(res),
    }
}

fn decision_error_to_category(err: Option<&DecisionError>) -> SlotProbeErrorCategory {
    match err {
        Some(DecisionError::Timeout) => SlotProbeErrorCategory::Timeout,
        Some(DecisionError::RateLimited { .. }) => SlotProbeErrorCategory::RateLimit,
        Some(DecisionError::HttpStatus(code)) => SlotProbeErrorCategory::from_http_status(*code),
        Some(DecisionError::Connectivity) => SlotProbeErrorCategory::Connectivity,
        Some(DecisionError::InvalidResponse) => SlotProbeErrorCategory::Application,
        Some(DecisionError::Failed) | None => SlotProbeErrorCategory::Unknown,
    }
}

/// 校验并解码整链输入录音 `audio_wav_base64`（纯本地校验，不触发网络或配额消耗）。
pub(super) fn decode_chain_test_recording_wav(
    b64_input: &str,
) -> Result<(Vec<i16>, String, String), CenterError> {
    use base64::Engine as _;
    if b64_input.len() > MAX_AUDIO_BASE64_LEN {
        return Err(CenterError::new(
            "model_input_invalid",
            400,
            "测试录音体积过大（请控制在 10 秒以内）",
        ));
    }
    let clean_b64 = b64_input
        .split_once(',')
        .map(|(_, body)| body)
        .unwrap_or(b64_input)
        .trim();
    let wav_bytes = base64::engine::general_purpose::STANDARD
        .decode(clean_b64)
        .map_err(|_| CenterError::new("model_input_invalid", 400, "测试录音 Base64 编码无效"))?;
    let decoded = moss_voice_providers::wav::decode_wav(&wav_bytes)
        .map_err(|e| CenterError::new("model_input_invalid", 400, e.to_string()))?;
    let mut mono_16k = if decoded.sample_rate == 16_000 {
        decoded.samples
    } else {
        moss_voice_providers::resample::Resampler::new(decoded.sample_rate, 16_000)
            .process(&decoded.samples)
    };
    if mono_16k.len() > 16_000 * 15 {
        mono_16k.truncate(16_000 * 15);
    }
    if mono_16k.len() < 3_200 {
        return Err(CenterError::new(
            "model_input_invalid",
            400,
            "录音时间太短（不足 0.2 秒），请录制一句完整的话",
        ));
    }
    let secs = mono_16k.len() as f64 / 16_000.0;
    let preview_wav = moss_voice_providers::wav::encode_wav(&mono_16k, 16_000);
    let data_url = moss_voice::models::audio_data_url(&preview_wav, "audio/wav");
    // 前后留足静音段（前 500ms、后 800ms）以便本地 Silero / TEN-VAD 建立底噪收口并留够命令词抗噪尾音窗口
    let mut framed = Vec::with_capacity(8_000 + mono_16k.len() + 12_800);
    framed.resize(8_000, 0i16);
    framed.extend_from_slice(&mono_16k);
    framed.resize(framed.len() + 12_800, 0i16);
    Ok((framed, format!("麦克风真声录音（{secs:.1} 秒）"), data_url))
}

fn cancelled_center_error() -> CenterError {
    CenterError::new("test_cancelled", 409, "整链测试已取消")
}

impl BuiltinVoice {
    /// 仅使用当前账本里的语音槽位，前端不能指定预连地址。
    pub fn preconnect_voice_jev(&self) -> Result<Value, CenterError> {
        if let Some(target) = self.resolve_cloud_voice_jev()? {
            moss_voice_server::jev::preconnect(
                &target.endpoint,
                crate::fallback_runtime().handle(),
            );
        }
        Ok(Value::Null)
    }

    /// 整条语音链路端到端连贯试跑（桌面按钮入口，原行为与返回字段保持不变）。
    pub fn chain_test(&self, input: &Value) -> Result<Value, CenterError> {
        self.run_chain_test_with_options(input, ChainTestOptions::desktop_default())
            .map(|out| out.desktop_json)
    }

    /// 整条语音链路端到端连贯试跑（内部完整入口，支持桌面默认与 AI 调试入口选项）：
    /// `测试录音 → 1. 拾音判停 → 2. 语音识别 → 3. Jev 粗筛 → 4. 大模型回复 → 5. 语音合成`。
    pub(super) fn run_chain_test_with_options(
        &self,
        input: &Value,
        opts: ChainTestOptions,
    ) -> Result<ChainTestOutcome, CenterError> {
        use moss_voice_providers::{ChatMessage, Llm as _};

        let Ok(_single_flight) = self.chain_test_lock.try_lock() else {
            return Err(CenterError::new(
                "chain_test_busy",
                409,
                "正在试跑整个流程，请等待当前试跑完成",
            ));
        };

        let strip_leading_screen_emoji = |text: &str| -> String {
            let is_screen_emoji = |c: char| {
                matches!(
                    c as u32,
                    0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F | 0x200D | 0x2B50 | 0x2B55
                )
            };
            text.trim_start_matches(|c: char| is_screen_emoji(c) || c.is_whitespace())
                .trim_end()
                .to_owned()
        };

        let truncate_chars = |text: &str, max_chars: usize| -> String {
            let clean = text.trim();
            if clean.chars().count() <= max_chars {
                clean.to_owned()
            } else {
                let prefix: String = clean.chars().take(max_chars).collect();
                format!("{prefix}…")
            }
        };

        let started_all = std::time::Instant::now();
        let deadline = opts.total_timeout.map(|d| started_all + d);
        let cancel_rx = opts.cancel_rx.clone();

        let raw_b64 = input
            .get("audio_wav_base64")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let input_source: &'static str = if raw_b64.is_some() {
            "recording"
        } else {
            "synthesized"
        };

        let mut steps = serde_json::Map::new();
        let mut structured_steps: Vec<ChainStepStructured> = CHAIN_STEP_KEYS
            .into_iter()
            .map(ChainStepStructured::not_run)
            .collect();
        let set_structured =
            |list: &mut [ChainStepStructured], key: &'static str, step: ChainStepStructured| {
                if let Some(slot) = list.iter_mut().find(|s| s.key == key) {
                    *slot = step;
                }
            };

        let make_outcome = |ok: bool,
                            desktop_failed_step: Option<&str>,
                            structured_failed_step: Option<&str>,
                            total_ms: u64,
                            prepare_ms: Option<u64>,
                            first_audio_ms: Option<u64>,
                            seed_source: &str,
                            input_audio: Option<String>,
                            recognized: Option<String>,
                            reply: Option<String>,
                            reply_audio: Option<String>,
                            steps: &serde_json::Map<String, Value>,
                            structured_steps: &[ChainStepStructured],
                            summary: String|
         -> ChainTestOutcome {
            let mut full_steps = steps.clone();
            for key in CHAIN_STEP_KEYS {
                full_steps.entry(key.to_owned()).or_insert_with(|| {
                    serde_json::json!({
                        "ok": true,
                        "skipped": true,
                        "elapsed_ms": 0,
                        "detail": "未执行（前序环节未通过）",
                    })
                });
            }
            let recognized_chars = recognized.as_ref().map(|t| t.chars().count());
            let reply_chars = reply.as_ref().map(|t| t.chars().count());
            let desktop_json = serde_json::json!({
                "section": "chain",
                "ok": ok,
                "failed_step": desktop_failed_step,
                "total_ms": total_ms,
                "first_audio_ms": Value::Null,
                "first_audio_breakdown": Value::Null,
                "seed_source": seed_source,
                "input_audio_data_url": input_audio,
                "recognized_text": recognized,
                "reply_text": reply,
                "reply_audio_data_url": reply_audio,
                "steps": full_steps,
                "detail": summary,
            });
            let structured = ChainTestStructured {
                ok,
                failed_step: structured_failed_step.map(str::to_owned),
                total_ms,
                prepare_ms,
                first_audio_ms,
                input_source,
                steps: structured_steps.to_vec(),
                recognized_chars,
                reply_chars,
            };
            ChainTestOutcome {
                desktop_json,
                structured,
            }
        };

        if check_cancelled(cancel_rx.as_ref()) {
            return Err(cancelled_center_error());
        }

        let settings = self.settings();
        let (effective_local, override_forces_local_tts) =
            apply_chain_test_local_override(&settings.builtin_local, input)?;
        let experience = &effective_local;
        let colab = self.active_colab(&settings)?;
        let colab_takes_tts = colab.is_some() && !override_forces_local_tts;

        // 显存冲突保护仅在 AI 调试入口启用（全仓整链唯一预检点），桌面按钮行为保持不变
        if opts.check_vram_conflict {
            self.precheck_chain_vram_conflict(experience, colab_takes_tts)?;
        }
        if let Some(hook) = opts.before_outbound {
            hook()?;
        }

        // 将取消信号与总时限截止桥接到原子布尔，供 AudioCpp / 受管克隆加载阶段即时中断；
        // LocalHelper / SpeechCpp 等阻塞启动无法中途中断，但在返回后立刻复查并回收子进程、绝不再外发。
        let load_abort = Arc::new(std::sync::atomic::AtomicBool::new(
            check_cancelled(cancel_rx.as_ref()) || check_timed_out(deadline),
        ));
        let load_watcher = if cancel_rx.is_some() || deadline.is_some() {
            let flag = load_abort.clone();
            let c_rx = cancel_rx.clone();
            Some(crate::fallback_runtime().spawn(async move {
                tokio::select! {
                    _ = wait_for_cancel(c_rx) => {}
                    _ = wait_for_deadline(deadline) => {}
                }
                flag.store(true, std::sync::atomic::Ordering::Release);
            }))
        } else {
            None
        };
        struct AbortWatcherOnDrop(Option<tokio::task::JoinHandle<()>>);
        impl Drop for AbortWatcherOnDrop {
            fn drop(&mut self) {
                if let Some(h) = self.0.take() {
                    h.abort();
                }
            }
        }
        let _load_watcher_guard = AbortWatcherOnDrop(load_watcher);

        let missing_local = |on: bool, id: &str, kind: ModelKind| -> Option<String> {
            let spec = local_models::spec_of(id, kind)?;
            (on && self.models.path_if_installed(spec.id).is_none()).then(|| spec.label.to_owned())
        };
        let missing_vad = missing_local(experience.vad, &experience.vad_model, ModelKind::Vad);
        let missing_asr = missing_local(experience.asr, &experience.asr_model, ModelKind::Asr);
        let missing_tts = missing_local(experience.tts, &experience.tts_model, ModelKind::Tts);
        let fallback_note = |missing: &Option<String>| {
            missing
                .as_ref()
                .map(|label| format!("（本地“{label}”还没下载，和实际对话一样先用它）"))
                .unwrap_or_default()
        };

        let fallback_speed = self
            .effective_fallback_tts_speed_with_registry(experience, colab.as_ref().map(|(c, _)| c));
        // 内置服务已运行且加载了同款本地模型时直接复用，否则按需启动隔离的临时 LocalHelper（结束即自动回收）
        let (mut local_parts, _helper_guard) = match self.local_parts_for_chain_test(
            experience,
            colab_takes_tts,
            fallback_speed,
            (cancel_rx.is_some() || deadline.is_some()).then_some(&load_abort),
        ) {
            Ok(pair) => pair,
            Err(err) if err.code == "vram_conflict" => return Err(err),
            Err(err) => {
                let msg = err.message.clone();
                let installed = |kind: ModelKind| {
                    experience
                        .selected(kind)
                        .is_some_and(|spec| self.models.path_if_installed(spec.id).is_some())
                };
                let vad_uses_local = installed(ModelKind::Vad);
                let asr_uses_local = installed(ModelKind::Asr);
                let target = if msg.contains("本地判停") || msg.contains("命令词抗噪") {
                    "vad"
                } else if msg.contains("本地识别") {
                    "asr"
                } else if msg.contains("本地合成")
                    || msg.contains("本地语音合成")
                    || msg.contains("音色")
                    || msg.contains("speech")
                    || msg.contains("audiocpp")
                    || msg.contains("克隆")
                {
                    "tts"
                } else if vad_uses_local {
                    "vad"
                } else if asr_uses_local {
                    "asr"
                } else {
                    "tts"
                };
                let prep_ms = started_all.elapsed().as_millis() as u64;
                steps.insert(
                        target.to_owned(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                    );
                set_structured(
                    &mut structured_steps,
                    target,
                    ChainStepStructured {
                        key: target,
                        status: "failed",
                        elapsed_ms: Some(0),
                        first_token_ms: None,
                        provider_id: None,
                        provider_name: None,
                        model_id: None,
                        source: Some("local"),
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Setting),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some(target),
                    Some(target),
                    prep_ms,
                    Some(prep_ms),
                    None,
                    "",
                    None,
                    None,
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    format!("本地模型加载未通过：{msg}"),
                ));
            }
        };

        if check_cancelled(cancel_rx.as_ref()) {
            return Err(cancelled_center_error());
        }
        if check_timed_out(deadline) {
            let prep_ms = started_all.elapsed().as_millis() as u64;
            let msg = "本地模型加载超时（超出整链总时限）".to_owned();
            steps.insert(
                "vad".into(),
                serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": prep_ms, "detail": msg }),
            );
            set_structured(
                &mut structured_steps,
                "vad",
                ChainStepStructured {
                    key: "vad",
                    status: "failed",
                    elapsed_ms: Some(prep_ms),
                    first_token_ms: None,
                    provider_id: None,
                    provider_name: None,
                    model_id: None,
                    source: Some("local"),
                    fallback: false,
                    category: Some(SlotProbeErrorCategory::Timeout),
                },
            );
            return Ok(make_outcome(
                false,
                Some("vad"),
                Some("vad"),
                prep_ms,
                Some(prep_ms),
                None,
                "",
                None,
                None,
                None,
                None,
                &steps,
                &structured_steps,
                msg,
            ));
        }

        // 预先记录本次配置预期使用的合成来源，供构造失败时如实上报（绝不把本地/克隆失败误标成 cloud）
        let expected_tts_identity = if colab_takes_tts && let Some((c, _)) = colab.as_ref() {
            StepIdentity {
                provider_id: None,
                provider_name: Some("Colab".into()),
                model_id: Some(c.tts_model.clone()),
                source: Some("colab"),
            }
        } else if let Some(engine) = experience.managed_clone_engine() {
            StepIdentity {
                provider_id: None,
                provider_name: Some("本机克隆".into()),
                model_id: Some(engine.to_owned()),
                source: Some("local"),
            }
        } else if experience.tts {
            StepIdentity {
                provider_id: None,
                provider_name: None,
                model_id: Some(experience.tts_model.clone()),
                source: Some("local"),
            }
        } else {
            StepIdentity {
                provider_id: None,
                provider_name: None,
                model_id: None,
                source: Some("cloud"),
            }
        };

        // 提前构造主 TTS（第 5 棒必用；免麦模式下第 0 棒也可借它生成真实中文人声种子录音）
        // 返回 `(tts, 中文展示标签, 用于组合键的诊断标签, 结构化身份)`。
        let local_tts_taken = local_parts.tts.take();
        let build_main_tts =
            || -> Result<(Arc<dyn Tts>, String, Option<String>, StepIdentity), String> {
                if colab_takes_tts && let Some((c, c_key)) = colab.as_ref() {
                    let mut tts =
                        OpenAiTts::new(&c.url, c_key, &c.tts_model, &c.tts_voice, c.tts_speed)
                            .map_err(|e| e.to_string())?;
                    if opts.disable_http_retries {
                        tts = tts.without_http_retries().map_err(|e| e.to_string())?;
                    }
                    return Ok((
                        Arc::new(tts),
                        format!("Colab {}", c.tts_model),
                        Some(format!("colab/{}", c.tts_model)),
                        StepIdentity {
                            provider_id: None,
                            provider_name: Some("Colab".into()),
                            model_id: Some(c.tts_model.clone()),
                            source: Some("colab"),
                        },
                    ));
                }
                if let Some(managed) = self.managed_clone_tts(experience, &load_abort, false) {
                    let engine = experience
                        .managed_gpt_sovits
                        .map_or("IndexTTS", |variant| variant.label());
                    return match managed {
                        Ok((tts, label)) => Ok((
                            tts,
                            format!("本地 {label}"),
                            Some(label.clone()),
                            StepIdentity {
                                provider_id: None,
                                provider_name: None,
                                model_id: Some(label),
                                source: Some("local"),
                            },
                        )),
                        Err(error) => local_parts
                            .fallback_tts
                            .clone()
                            .map(|tts| {
                                (
                                    tts,
                                    format!("本地备用合成（{engine} 启动失败：{}）", error.message),
                                    None,
                                    StepIdentity {
                                        provider_id: None,
                                        provider_name: None,
                                        model_id: Some("local_fallback".into()),
                                        source: Some("local"),
                                    },
                                )
                            })
                            .ok_or(error.message),
                    };
                }
                if experience.tts && missing_tts.is_none() {
                    let spec = local_models::spec_of(&experience.tts_model, ModelKind::Tts);
                    let label = spec
                        .map(|s| s.label)
                        .unwrap_or(experience.tts_model.as_str());
                    let Some(t) = local_tts_taken.as_ref() else {
                        return Err(format!(
                            "本地语音合成模型“{label}”尚未下载：请到下方“本地模型”下载，或在顶部切换为云端"
                        ));
                    };
                    let diag_tag = Some(experience.tts_model.clone());
                    return Ok((
                        t.clone(),
                        format!("本地 {label}"),
                        diag_tag,
                        StepIdentity {
                            provider_id: None,
                            provider_name: None,
                            model_id: Some(experience.tts_model.clone()),
                            source: Some("local"),
                        },
                    ));
                }
                match self.resolve_cloud_voice_tts_detailed(None, opts.disable_http_retries) {
                    Ok(Some(resolved)) => Ok((
                        resolved.tts,
                        format!("{}{}", resolved.display_label, fallback_note(&missing_tts)),
                        Some(resolved.model_tag),
                        StepIdentity {
                            provider_id: Some(resolved.provider_id),
                            provider_name: Some(resolved.provider_name),
                            model_id: Some(resolved.model_id),
                            source: Some("cloud"),
                        },
                    )),
                    Ok(None) => {
                        if let Some(label) = &missing_tts {
                            return Err(format!(
                                "本地语音合成模型“{label}”尚未下载，云端语音合成也未配置：请到下方“本地模型”下载，或在统一模型供应商账本绑定语音合成"
                            ));
                        }
                        Err("云端语音合成尚未配置：请在统一模型供应商账本绑定语音合成，或在顶部切换为本地模型".into())
                    }
                    Err(err) => Err(err.message),
                }
            };
        let main_tts = build_main_tts();
        let fallback_seed_tts = local_parts.fallback_tts.take();

        // ---------------- 第 0 棒：准备 16 kHz 单声道测试录音 ----------------
        let prompt_text = input
            .get("prompt_text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(80).collect::<String>())
            .unwrap_or_else(|| DEFAULT_CHAIN_PROMPT.to_owned());

        let (test_pcm_16k, seed_source, input_audio_url) = if let Some(b64_input) = raw_b64 {
            let (framed, source_label, data_url) = decode_chain_test_recording_wav(b64_input)?;
            (framed, source_label, Some(data_url))
        } else {
            let seed_tts: Arc<dyn Tts> = match (&main_tts, &fallback_seed_tts) {
                (Ok((t, _, _, _)), _) => t.clone(),
                (Err(_), Some(fb)) => fb.clone(),
                (Err(err_msg), None) => {
                    let prep_ms = started_all.elapsed().as_millis() as u64;
                    steps.insert(
                        "tts".into(),
                        serde_json::json!({
                            "ok": false,
                            "skipped": false,
                            "elapsed_ms": 0,
                            "detail": err_msg,
                        }),
                    );
                    // AI 结构化返回中，种子录音失败单独表达为 failed_step: "seed"，五步均保持 not_run
                    return Ok(make_outcome(
                        false,
                        Some("tts"),
                        Some("seed"),
                        prep_ms,
                        Some(prep_ms),
                        None,
                        "",
                        None,
                        None,
                        None,
                        None,
                        &steps,
                        &structured_steps,
                        format!(
                            "无法生成免麦测试人声（{err_msg}）；请先配置好语音合成，或直接点「更多 → 用麦克风试跑」测试前四步"
                        ),
                    ));
                }
            };
            let seed_ctl = crate::block_on(await_with_control(
                seed_tts.synthesize(&prompt_text),
                cancel_rx.clone(),
                deadline,
            ));
            let seed_pcm = match seed_ctl {
                AwaitControl::Cancelled => return Err(cancelled_center_error()),
                AwaitControl::TimedOut => {
                    let prep_ms = started_all.elapsed().as_millis() as u64;
                    let msg = "生成测试录音超时（超出整链总时限）".to_owned();
                    steps.insert(
                        "tts".into(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": prep_ms, "detail": msg }),
                    );
                    return Ok(make_outcome(
                        false,
                        Some("tts"),
                        Some("seed"),
                        prep_ms,
                        Some(prep_ms),
                        None,
                        "",
                        None,
                        None,
                        None,
                        None,
                        &steps,
                        &structured_steps,
                        msg,
                    ));
                }
                AwaitControl::Ready(Ok(pcm)) if !pcm.samples.is_empty() && pcm.sample_rate > 0 => {
                    pcm
                }
                AwaitControl::Ready(Ok(_)) => {
                    let prep_ms = started_all.elapsed().as_millis() as u64;
                    let msg = "生成测试录音失败：语音合成返回了空音频".to_owned();
                    steps.insert(
                        "tts".into(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                    );
                    return Ok(make_outcome(
                        false,
                        Some("tts"),
                        Some("seed"),
                        prep_ms,
                        Some(prep_ms),
                        None,
                        "",
                        None,
                        None,
                        None,
                        None,
                        &steps,
                        &structured_steps,
                        msg,
                    ));
                }
                AwaitControl::Ready(Err(e)) => {
                    let prep_ms = started_all.elapsed().as_millis() as u64;
                    let msg = format!("生成测试录音失败（语音合成不通）：{e}");
                    steps.insert(
                        "tts".into(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": e.to_string() }),
                    );
                    return Ok(make_outcome(
                        false,
                        Some("tts"),
                        Some("seed"),
                        prep_ms,
                        Some(prep_ms),
                        None,
                        "",
                        None,
                        None,
                        None,
                        None,
                        &steps,
                        &structured_steps,
                        msg,
                    ));
                }
            };
            let mono_16k = if seed_pcm.sample_rate == 16_000 {
                seed_pcm.samples
            } else {
                moss_voice_providers::resample::Resampler::new(seed_pcm.sample_rate, 16_000)
                    .process(&seed_pcm.samples)
            };
            let preview_wav = moss_voice_providers::wav::encode_wav(&mono_16k, 16_000);
            let data_url = moss_voice::models::audio_data_url(&preview_wav, "audio/wav");
            let mut framed = Vec::with_capacity(8_000 + mono_16k.len() + 12_800);
            framed.resize(8_000, 0i16);
            framed.extend_from_slice(&mono_16k);
            framed.resize(framed.len() + 12_800, 0i16);
            (
                framed,
                format!("内置测试人声：“{}”", truncate_chars(&prompt_text, 24)),
                Some(data_url),
            )
        };

        if experience.jev_filter_enabled
            && moss_voice::settings::canonical_local_jev_model(&experience.jev_model).is_none()
            && let Err(err) = self.preconnect_voice_jev()
        {
            // 此处只预连。识别完成后仍按当时的账本重新解析目标和密钥。
            laser_runtime::app_log::warn("moss-voice", format!("Jev 预连已跳过：{}", err.code));
        }

        let prepare_ms = Some(started_all.elapsed().as_millis() as u64);

        if check_cancelled(cancel_rx.as_ref()) {
            return Err(cancelled_center_error());
        }

        // ---------------- 第 1 棒：1. 拾音判停 (VAD + 命令词抗噪) ----------------
        let vad_started = std::time::Instant::now();
        let addon_suffix = if local_parts.kws_active.is_some() {
            "（+ 命令词抗噪）"
        } else {
            ""
        };
        let (mut vad, vad_label, vad_model_id): (Box<dyn Vad>, String, String) = if experience.vad
            && missing_vad.is_none()
        {
            let spec = local_models::spec_of(&experience.vad_model, ModelKind::Vad);
            let label = spec
                .map(|s| s.label)
                .unwrap_or(experience.vad_model.as_str());
            let Some(factory) = local_parts.vad.as_ref() else {
                let msg = format!(
                    "本地判停模型“{label}”尚未下载：请到下方“本地模型”下载，或在顶部改回内置能量判停"
                );
                steps.insert(
                    "vad".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "vad",
                    ChainStepStructured {
                        key: "vad",
                        status: "failed",
                        elapsed_ms: Some(0),
                        first_token_ms: None,
                        provider_id: None,
                        provider_name: None,
                        model_id: Some(experience.vad_model.clone()),
                        source: Some("local"),
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Setting),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("vad"),
                    Some("vad"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    None,
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            };
            let Some(instance) = factory.create(16_000, &VadConfig::default()) else {
                let msg = format!("本地判停模型“{label}”初始化流失败");
                steps.insert(
                    "vad".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "vad",
                    ChainStepStructured {
                        key: "vad",
                        status: "failed",
                        elapsed_ms: Some(0),
                        first_token_ms: None,
                        provider_id: None,
                        provider_name: None,
                        model_id: Some(experience.vad_model.clone()),
                        source: Some("local"),
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Application),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("vad"),
                    Some("vad"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    None,
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            };
            (
                instance,
                format!("本地 {label}{addon_suffix}"),
                experience.vad_model.clone(),
            )
        } else {
            (
                Box::new(EnergyVad::new(16_000, VadConfig::default())),
                format!("内置能量判停{}{addon_suffix}", fallback_note(&missing_vad)),
                "energy".to_owned(),
            )
        };

        let mut speech_start_idx: Option<usize> = None;
        let mut speech_end_idx: Option<usize> = None;
        let mut in_speech = false;
        let mut segment_count = 0usize;
        let mut heard_keyword: Option<moss_voice_providers::local::CommandKeyword> = None;
        let mut vad_error_notice: Option<String> = None;
        for (chunk_i, frame) in test_pcm_16k.chunks(320).enumerate() {
            let sample_pos = chunk_i * 320;
            let events = vad.accept(frame);
            if let Some(notice) = vad.take_notice() {
                vad_error_notice = Some(notice);
                break;
            }
            for ev in events {
                match ev {
                    VadEvent::SpeechStart => {
                        if speech_start_idx.is_none() {
                            speech_start_idx = Some(sample_pos);
                        }
                        if !in_speech {
                            segment_count += 1;
                            in_speech = true;
                        }
                    }
                    VadEvent::SpeechEnd if speech_start_idx.is_some() => {
                        speech_end_idx = Some(sample_pos + frame.len());
                        in_speech = false;
                    }
                    VadEvent::Keyword(kind) => {
                        heard_keyword = Some(kind);
                    }
                    _ => {}
                }
            }
        }
        if in_speech {
            speech_end_idx = None;
        }
        let vad_ms = vad_started.elapsed().as_millis() as u64;
        if let Some(notice) = vad_error_notice {
            let msg = format!("本地判停推理异常：{notice}");
            steps.insert(
                "vad".into(),
                serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": vad_ms, "detail": msg }),
            );
            set_structured(
                &mut structured_steps,
                "vad",
                ChainStepStructured {
                    key: "vad",
                    status: "failed",
                    elapsed_ms: Some(vad_ms),
                    first_token_ms: None,
                    provider_id: None,
                    provider_name: None,
                    model_id: Some(vad_model_id),
                    source: Some("local"),
                    fallback: false,
                    category: Some(SlotProbeErrorCategory::Application),
                },
            );
            return Ok(make_outcome(
                false,
                Some("vad"),
                Some("vad"),
                started_all.elapsed().as_millis() as u64,
                prepare_ms,
                None,
                &seed_source,
                input_audio_url,
                None,
                None,
                None,
                &steps,
                &structured_steps,
                msg,
            ));
        }
        let Some(start_idx) = speech_start_idx else {
            let msg = "判停未检测到有效人声（录音音量过低或全为静音）".to_owned();
            steps.insert(
                "vad".into(),
                serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": vad_ms, "detail": msg }),
            );
            set_structured(
                &mut structured_steps,
                "vad",
                ChainStepStructured {
                    key: "vad",
                    status: "failed",
                    elapsed_ms: Some(vad_ms),
                    first_token_ms: None,
                    provider_id: None,
                    provider_name: None,
                    model_id: Some(vad_model_id),
                    source: Some("local"),
                    fallback: false,
                    category: Some(SlotProbeErrorCategory::Application),
                },
            );
            return Ok(make_outcome(
                false,
                Some("vad"),
                Some("vad"),
                started_all.elapsed().as_millis() as u64,
                prepare_ms,
                None,
                &seed_source,
                input_audio_url,
                None,
                None,
                None,
                &steps,
                &structured_steps,
                msg,
            ));
        };
        let raw_end_idx = speech_end_idx
            .unwrap_or(test_pcm_16k.len())
            .min(test_pcm_16k.len());
        let seg_from = start_idx.saturating_sub(PREROLL_SAMPLES_16K);
        let seg_to = raw_end_idx
            .saturating_add(TAIL_PAD_SAMPLES_16K)
            .min(test_pcm_16k.len());
        let speech_segment = &test_pcm_16k[seg_from..seg_to];
        let start_ms_audio = (start_idx * 1000) / 16_000;
        let end_ms_audio = (raw_end_idx * 1000) / 16_000;
        let merge_note = if segment_count > 1 {
            format!("（合并 {segment_count} 段气口）")
        } else if speech_end_idx.is_some() {
            " 并准确判停".to_owned()
        } else {
            "（至音频末尾）".to_owned()
        };
        steps.insert(
            "vad".into(),
            serde_json::json!({
                "ok": true,
                "skipped": false,
                "elapsed_ms": vad_ms,
                "detail": format!(
                    "{vad_label}：检出语音 {start_ms_audio}→{end_ms_audio} ms{merge_note}（耗时 {vad_ms} ms）"
                ),
            }),
        );
        set_structured(
            &mut structured_steps,
            "vad",
            ChainStepStructured {
                key: "vad",
                status: "passed",
                elapsed_ms: Some(vad_ms),
                first_token_ms: None,
                provider_id: None,
                provider_name: None,
                model_id: Some(vad_model_id),
                source: Some("local"),
                fallback: false,
                category: None,
            },
        );

        if check_cancelled(cancel_rx.as_ref()) {
            return Err(cancelled_center_error());
        }

        // ---------------- 第 2 棒：2. 语音识别 (ASR：对齐真机优先流式会话识别，失败回退整段) ----------------
        let asr_started = std::time::Instant::now();
        let hotwords = self.hotwords(experience);
        let streaming_asr: Option<Arc<dyn StreamingAsr>>;
        let (asr_provider, asr_label, asr_diag_tag, asr_identity): (
            Arc<dyn Asr>,
            String,
            String,
            StepIdentity,
        ) = if experience.asr && missing_asr.is_none() {
            let spec = local_models::spec_of(&experience.asr_model, ModelKind::Asr);
            let label = spec
                .map(|s| s.label)
                .unwrap_or(experience.asr_model.as_str());
            let Some(local_asr) = local_parts.asr.take() else {
                let msg = format!(
                    "本地语音识别模型“{label}”尚未下载：请到下方“本地模型”下载，或在顶部切换为云端"
                );
                steps.insert(
                    "asr".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "asr",
                    ChainStepStructured {
                        key: "asr",
                        status: "failed",
                        elapsed_ms: Some(0),
                        first_token_ms: None,
                        provider_id: None,
                        provider_name: None,
                        model_id: Some(experience.asr_model.clone()),
                        source: Some("local"),
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Setting),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("asr"),
                    Some("asr"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    None,
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            };
            streaming_asr = local_parts.streaming_asr.take();
            (
                Arc::new(local_asr),
                format!("本地 {label}"),
                experience.asr_model.clone(),
                StepIdentity {
                    provider_id: None,
                    provider_name: None,
                    model_id: Some(experience.asr_model.clone()),
                    source: Some("local"),
                },
            )
        } else {
            match self.resolve_cloud_voice_asr_detailed(&hotwords, opts.disable_http_retries) {
                Ok(Some(resolved)) => {
                    streaming_asr = resolved.streaming_asr;
                    (
                        resolved.asr,
                        format!("{}{}", resolved.display_label, fallback_note(&missing_asr)),
                        resolved.model_id.clone(),
                        StepIdentity {
                            provider_id: Some(resolved.provider_id),
                            provider_name: Some(resolved.provider_name),
                            model_id: Some(resolved.model_id),
                            source: Some("cloud"),
                        },
                    )
                }
                Ok(None) => {
                    let msg = match &missing_asr {
                        Some(label) => format!(
                            "本地语音识别模型“{label}”尚未下载，云端语音识别也未配置：请到下方“本地模型”下载，或在统一模型供应商账本绑定语音识别"
                        ),
                        None => "云端语音识别尚未配置：请在统一模型供应商账本绑定语音识别，或在顶部切换为本地模型".to_owned(),
                    };
                    steps.insert(
                        "asr".into(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                    );
                    set_structured(
                        &mut structured_steps,
                        "asr",
                        ChainStepStructured {
                            key: "asr",
                            status: "failed",
                            elapsed_ms: Some(0),
                            first_token_ms: None,
                            provider_id: None,
                            provider_name: None,
                            model_id: None,
                            source: Some("cloud"),
                            fallback: false,
                            category: Some(SlotProbeErrorCategory::Setting),
                        },
                    );
                    return Ok(make_outcome(
                        false,
                        Some("asr"),
                        Some("asr"),
                        started_all.elapsed().as_millis() as u64,
                        prepare_ms,
                        None,
                        &seed_source,
                        input_audio_url,
                        None,
                        None,
                        None,
                        &steps,
                        &structured_steps,
                        msg,
                    ));
                }
                Err(err) => {
                    let msg = err.message;
                    steps.insert(
                        "asr".into(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                    );
                    set_structured(
                        &mut structured_steps,
                        "asr",
                        ChainStepStructured {
                            key: "asr",
                            status: "failed",
                            elapsed_ms: Some(0),
                            first_token_ms: None,
                            provider_id: None,
                            provider_name: None,
                            model_id: None,
                            source: Some("cloud"),
                            fallback: false,
                            category: Some(SlotProbeErrorCategory::Setting),
                        },
                    );
                    return Ok(make_outcome(
                        false,
                        Some("asr"),
                        Some("asr"),
                        started_all.elapsed().as_millis() as u64,
                        prepare_ms,
                        None,
                        &seed_source,
                        input_audio_url,
                        None,
                        None,
                        None,
                        &steps,
                        &structured_steps,
                        msg,
                    ));
                }
            }
        };

        let asr_ctl = crate::block_on(await_with_control(
            async {
                if let Some(streaming) = streaming_asr.as_ref() {
                    let stream = streaming.start();
                    for chunk in speech_segment.chunks(1_600) {
                        stream.feed(chunk);
                    }
                    match stream.finish().await {
                        Ok(text) if !text.trim().is_empty() => Ok(text),
                        _ => asr_provider.transcribe(speech_segment, 16_000).await,
                    }
                } else {
                    asr_provider.transcribe(speech_segment, 16_000).await
                }
            },
            cancel_rx.clone(),
            deadline,
        ));
        let raw_heard = match asr_ctl {
            AwaitControl::Cancelled => return Err(cancelled_center_error()),
            AwaitControl::TimedOut => {
                let asr_ms = asr_started.elapsed().as_millis() as u64;
                let msg = "语音识别超时（超出整链总时限）".to_owned();
                steps.insert(
                    "asr".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": asr_ms, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "asr",
                    ChainStepStructured {
                        key: "asr",
                        status: "failed",
                        elapsed_ms: Some(asr_ms),
                        first_token_ms: None,
                        provider_id: asr_identity.provider_id,
                        provider_name: asr_identity.provider_name,
                        model_id: asr_identity.model_id,
                        source: asr_identity.source,
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Timeout),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("asr"),
                    Some("asr"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    None,
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            }
            AwaitControl::Ready(Ok(text)) => text,
            AwaitControl::Ready(Err(err)) => {
                let asr_ms = asr_started.elapsed().as_millis() as u64;
                let category = provider_error_to_category(&err);
                let msg = err.to_string();
                steps.insert(
                    "asr".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": asr_ms, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "asr",
                    ChainStepStructured {
                        key: "asr",
                        status: "failed",
                        elapsed_ms: Some(asr_ms),
                        first_token_ms: None,
                        provider_id: asr_identity.provider_id,
                        provider_name: asr_identity.provider_name,
                        model_id: asr_identity.model_id,
                        source: asr_identity.source,
                        fallback: false,
                        category: Some(category),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("asr"),
                    Some("asr"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    None,
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    format!("语音识别未通过：{msg}"),
                ));
            }
        };
        let asr_ms = asr_started.elapsed().as_millis() as u64;
        let corrections =
            moss_voice::settings::effective_asr_corrections(&experience.custom_asr_corrections);
        let mut recognized_text =
            moss_voice_server::conversation::apply_asr_corrections(raw_heard.trim(), &corrections);
        let mut kws_fused_note = "";
        if let Some(kind) = heard_keyword
            && let Some(fused) =
                moss_voice_server::conversation::fuse_command_keyword_hint(kind, &recognized_text)
        {
            recognized_text = fused.to_owned();
            kws_fused_note = " · 命令词抗噪纠偏";
        }
        if !moss_voice_providers::text::speakable(&recognized_text)
            || moss_voice_server::fast::is_noise_filler(&recognized_text)
        {
            let msg = "识别结果为空或仅为语气杂音（未能从该段语音识别出有效文字）".to_owned();
            steps.insert(
                "asr".into(),
                serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": asr_ms, "detail": msg }),
            );
            set_structured(
                &mut structured_steps,
                "asr",
                ChainStepStructured {
                    key: "asr",
                    status: "failed",
                    elapsed_ms: Some(asr_ms),
                    first_token_ms: None,
                    provider_id: asr_identity.provider_id,
                    provider_name: asr_identity.provider_name,
                    model_id: asr_identity.model_id,
                    source: asr_identity.source,
                    fallback: false,
                    category: Some(SlotProbeErrorCategory::Application),
                },
            );
            return Ok(make_outcome(
                false,
                Some("asr"),
                Some("asr"),
                started_all.elapsed().as_millis() as u64,
                prepare_ms,
                None,
                &seed_source,
                input_audio_url,
                None,
                None,
                None,
                &steps,
                &structured_steps,
                msg,
            ));
        }
        steps.insert(
            "asr".into(),
            serde_json::json!({
                "ok": true,
                "skipped": false,
                "elapsed_ms": asr_ms,
                "detail": format!(
                    "{asr_label} → “{}”{kws_fused_note}（{asr_ms} ms）",
                    truncate_chars(&recognized_text, 22)
                ),
            }),
        );
        set_structured(
            &mut structured_steps,
            "asr",
            ChainStepStructured {
                key: "asr",
                status: "passed",
                elapsed_ms: Some(asr_ms),
                first_token_ms: None,
                provider_id: asr_identity.provider_id,
                provider_name: asr_identity.provider_name,
                model_id: asr_identity.model_id,
                source: asr_identity.source,
                fallback: false,
                category: None,
            },
        );

        if check_cancelled(cancel_rx.as_ref()) {
            return Err(cancelled_center_error());
        }

        // ---------------- 第 3 棒：3. Jev 前置粗筛 ----------------
        let jev_model = moss_voice::settings::validate_jev_model(&experience.jev_model)
            .unwrap_or_else(|_| moss_voice::settings::default_jev_model());
        let local_jev_id = moss_voice::settings::canonical_local_jev_model(&jev_model);
        let local_budget = local_jev_id
            .and_then(|id| moss_voice::onejev::local_jev_budget(id, self.onejev_uses_gpu(id)));
        let jev_options = JevFilterOptions {
            enabled: experience.jev_filter_enabled,
            unfinished_hold: !local_budget.is_some_and(|b| b.hold_ms.is_none()),
            ..JevFilterOptions::default()
        };
        if !jev_options.active() {
            steps.insert(
                "jev".into(),
                serde_json::json!({
                    "ok": true,
                    "skipped": true,
                    "elapsed_ms": 0,
                    "detail": "已关闭，识别文本直通大模型",
                }),
            );
        } else if moss_voice_server::fast::is_stop(&recognized_text) {
            steps.insert(
                "jev".into(),
                serde_json::json!({
                    "ok": true,
                    "skipped": true,
                    "elapsed_ms": 0,
                    "detail": "命中急停短令，按真机快路径免 Jev 直通",
                }),
            );
        } else if moss_voice_server::conversation::is_default_exit_phrase(&recognized_text) {
            steps.insert(
                "jev".into(),
                serde_json::json!({
                    "ok": true,
                    "skipped": true,
                    "elapsed_ms": 0,
                    "detail": "命中退出短令，按真机快路径免 Jev 直通",
                }),
            );
        } else if moss_voice_server::fast::read_intent(&recognized_text).is_some() {
            steps.insert(
                "jev".into(),
                serde_json::json!({
                    "ok": true,
                    "skipped": true,
                    "elapsed_ms": 0,
                    "detail": "命中本地只读快答，按真机快路径免 Jev 直通",
                }),
            );
        } else {
            let jev_started = std::time::Instant::now();
            enum JevInit {
                Ready(VoiceJevFilter, StepIdentity),
                SkipUnbound,
                Failed(String, StepIdentity),
            }
            let jev_init = if let Some(local_id) = local_jev_id {
                let id_info = StepIdentity {
                    provider_id: None,
                    provider_name: None,
                    model_id: Some(local_id.to_owned()),
                    source: Some("local"),
                };
                if self.models.path_if_installed(local_id).is_none() {
                    JevInit::Failed(format!("本地决策模型“{local_id}”尚未下载"), id_info)
                } else if let Err(msg) = self.ensure_local_jev_running_for(local_id, true) {
                    JevInit::Failed(msg, id_info)
                } else {
                    let reader: moss_voice_server::jev::SecretReader =
                        Arc::new(|| Some("moss-local-jev".to_owned()));
                    let upstream_model =
                        moss_voice::settings::local_jev_upstream_model_name(local_id);
                    let mut client = OpenRouterDecisionClient::with_endpoint(
                        moss_voice::models::DEFAULT_LOCAL_LAYA_DECISIONS_URL,
                        reader,
                        upstream_model,
                    );
                    if opts.disable_http_retries {
                        client = client.with_retries_disabled();
                    }
                    let client = Arc::new(client);
                    let filter = match local_budget {
                        Some(budget) => VoiceJevFilter::new(client, jev_options).with_timeouts(
                            std::time::Duration::from_millis(budget.turn_ms),
                            std::time::Duration::from_millis(budget.hold_ms.unwrap_or(0)),
                        ),
                        None => VoiceJevFilter::new(client, jev_options),
                    };
                    JevInit::Ready(filter, id_info)
                }
            } else {
                match self.resolve_cloud_voice_jev() {
                    Ok(Some(RegistryCloudJev {
                        provider_id,
                        provider_name,
                        endpoint,
                        model,
                        allow_anonymous_loopback,
                        secret_reader,
                    })) => {
                        let id_info = StepIdentity {
                            provider_id: Some(provider_id),
                            provider_name: Some(provider_name),
                            model_id: Some(model.clone()),
                            source: Some("cloud"),
                        };
                        let mut client =
                            OpenRouterDecisionClient::with_endpoint(endpoint, secret_reader, model)
                                .with_optional_loopback_auth(allow_anonymous_loopback);
                        if opts.disable_http_retries {
                            client = client.with_retries_disabled();
                        }
                        JevInit::Ready(VoiceJevFilter::new(Arc::new(client), jev_options), id_info)
                    }
                    Ok(None) if opts.skip_unbound_jev => JevInit::SkipUnbound,
                    Ok(None) => JevInit::Failed(
                        "尚未在统一模型供应商账本绑定语音 Jev 槽位：请前往统一模型供应商账本绑定，或在顶部关闭 Jev"
                            .into(),
                        StepIdentity {
                            source: Some("cloud"),
                            ..StepIdentity::default()
                        },
                    ),
                    Err(err) => JevInit::Failed(
                        err.message,
                        StepIdentity {
                            source: Some("cloud"),
                            ..StepIdentity::default()
                        },
                    ),
                }
            };
            match jev_init {
                JevInit::SkipUnbound => {
                    steps.insert(
                        "jev".into(),
                        serde_json::json!({
                            "ok": true,
                            "skipped": true,
                            "elapsed_ms": 0,
                            "detail": "未绑定语音 Jev 槽位，直通大模型",
                        }),
                    );
                }
                JevInit::Failed(msg, jev_id) => {
                    let jev_ms = jev_started.elapsed().as_millis() as u64;
                    steps.insert(
                        "jev".into(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": jev_ms, "detail": msg }),
                    );
                    set_structured(
                        &mut structured_steps,
                        "jev",
                        ChainStepStructured {
                            key: "jev",
                            status: "failed",
                            elapsed_ms: Some(jev_ms),
                            first_token_ms: None,
                            provider_id: jev_id.provider_id,
                            provider_name: jev_id.provider_name,
                            model_id: jev_id.model_id,
                            source: jev_id.source,
                            fallback: false,
                            category: Some(SlotProbeErrorCategory::Setting),
                        },
                    );
                    return Ok(make_outcome(
                        false,
                        Some("jev"),
                        Some("jev"),
                        started_all.elapsed().as_millis() as u64,
                        prepare_ms,
                        None,
                        &seed_source,
                        input_audio_url,
                        Some(recognized_text),
                        None,
                        None,
                        &steps,
                        &structured_steps,
                        format!("Jev 前置粗筛未通过：{msg}"),
                    ));
                }
                JevInit::Ready(filter, jev_id) => {
                    let specs = self.jev_tool_specs(&settings.builtin_music)?;
                    let total_specs = specs.len();
                    let run_hold = |steps: &mut serde_json::Map<String, Value>,
                                    structured_steps: &mut [ChainStepStructured]|
                     -> Result<(), Result<String, CenterError>> {
                        if moss_voice_server::fast::normalized(&recognized_text)
                            .chars()
                            .count()
                            < 2
                        {
                            steps.insert(
                                "jev".into(),
                                serde_json::json!({
                                    "ok": true,
                                    "skipped": true,
                                    "elapsed_ms": 0,
                                    "detail": "单字短句按真机规则免查尾音续听",
                                }),
                            );
                            return Ok(());
                        }
                        let hold_ctl = crate::block_on(await_with_control(
                            filter.check_unfinished_hold(&recognized_text, &[], &specs),
                            cancel_rx.clone(),
                            deadline,
                        ));
                        let jev_ms = jev_started.elapsed().as_millis() as u64;
                        let hold = match hold_ctl {
                            AwaitControl::Cancelled => return Err(Err(cancelled_center_error())),
                            AwaitControl::TimedOut => {
                                let msg = "Jev 尾音续听检测超时（超出整链总时限）".to_owned();
                                steps.insert(
                                    "jev".into(),
                                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": jev_ms, "detail": msg }),
                                );
                                set_structured(
                                    structured_steps,
                                    "jev",
                                    ChainStepStructured {
                                        key: "jev",
                                        status: "failed",
                                        elapsed_ms: Some(jev_ms),
                                        first_token_ms: None,
                                        provider_id: jev_id.provider_id.clone(),
                                        provider_name: jev_id.provider_name.clone(),
                                        model_id: jev_id.model_id.clone(),
                                        source: jev_id.source,
                                        fallback: false,
                                        category: Some(SlotProbeErrorCategory::Timeout),
                                    },
                                );
                                return Err(Ok(msg));
                            }
                            AwaitControl::Ready(h) => h,
                        };
                        if !hold.applied {
                            let msg = format!(
                                "Jev（{jev_model}）请求超时或未返回有效判断，请检查密钥、余额或本地进程状态"
                            );
                            steps.insert(
                                "jev".into(),
                                serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": jev_ms, "detail": msg }),
                            );
                            set_structured(
                                structured_steps,
                                "jev",
                                ChainStepStructured {
                                    key: "jev",
                                    status: "failed",
                                    elapsed_ms: Some(jev_ms),
                                    first_token_ms: None,
                                    provider_id: jev_id.provider_id.clone(),
                                    provider_name: jev_id.provider_name.clone(),
                                    model_id: jev_id.model_id.clone(),
                                    source: jev_id.source,
                                    fallback: false,
                                    category: Some(decision_error_to_category(
                                        hold.failure.as_ref(),
                                    )),
                                },
                            );
                            return Err(Ok(msg));
                        }
                        let state_label = if hold.unfinished {
                            "未说完续听"
                        } else {
                            "已说完放行"
                        };
                        steps.insert(
                            "jev".into(),
                            serde_json::json!({
                                "ok": true,
                                "skipped": false,
                                "elapsed_ms": jev_ms,
                                "detail": format!("尾音续听检测：{state_label}（{jev_ms} ms）"),
                            }),
                        );
                        set_structured(
                            structured_steps,
                            "jev",
                            ChainStepStructured {
                                key: "jev",
                                status: "passed",
                                elapsed_ms: Some(jev_ms),
                                first_token_ms: None,
                                provider_id: jev_id.provider_id.clone(),
                                provider_name: jev_id.provider_name.clone(),
                                model_id: jev_id.model_id.clone(),
                                source: jev_id.source,
                                fallback: false,
                                category: None,
                            },
                        );
                        Ok(())
                    };
                    if !jev_options.tool_prune
                        && !jev_options.fast_route
                        && !jev_options.memory_filter
                    {
                        match run_hold(&mut steps, &mut structured_steps) {
                            Ok(()) => {}
                            Err(Err(cancel_err)) => return Err(cancel_err),
                            Err(Ok(msg)) => {
                                return Ok(make_outcome(
                                    false,
                                    Some("jev"),
                                    Some("jev"),
                                    started_all.elapsed().as_millis() as u64,
                                    prepare_ms,
                                    None,
                                    &seed_source,
                                    input_audio_url,
                                    Some(recognized_text),
                                    None,
                                    None,
                                    &steps,
                                    &structured_steps,
                                    msg,
                                ));
                            }
                        }
                    } else {
                        let sample_memories = if jev_options.memory_filter {
                            vec![
                                "常用材料：3mm 东北椴木，刻字功率 35%、速度 1800 mm/min".to_owned(),
                            ]
                        } else {
                            Vec::new()
                        };
                        let dec_ctl = crate::block_on(await_with_control(
                            filter.evaluate_turn(&recognized_text, &[], &specs, &sample_memories),
                            cancel_rx.clone(),
                            deadline,
                        ));
                        let jev_ms = jev_started.elapsed().as_millis() as u64;
                        let decision = match dec_ctl {
                            AwaitControl::Cancelled => return Err(cancelled_center_error()),
                            AwaitControl::TimedOut => {
                                let msg = "Jev 粗筛超时（超出整链总时限）".to_owned();
                                steps.insert(
                                    "jev".into(),
                                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": jev_ms, "detail": msg }),
                                );
                                set_structured(
                                    &mut structured_steps,
                                    "jev",
                                    ChainStepStructured {
                                        key: "jev",
                                        status: "failed",
                                        elapsed_ms: Some(jev_ms),
                                        first_token_ms: None,
                                        provider_id: jev_id.provider_id,
                                        provider_name: jev_id.provider_name,
                                        model_id: jev_id.model_id,
                                        source: jev_id.source,
                                        fallback: false,
                                        category: Some(SlotProbeErrorCategory::Timeout),
                                    },
                                );
                                return Ok(make_outcome(
                                    false,
                                    Some("jev"),
                                    Some("jev"),
                                    started_all.elapsed().as_millis() as u64,
                                    prepare_ms,
                                    None,
                                    &seed_source,
                                    input_audio_url,
                                    Some(recognized_text),
                                    None,
                                    None,
                                    &steps,
                                    &structured_steps,
                                    msg,
                                ));
                            }
                            AwaitControl::Ready(d) => d,
                        };
                        if decision.local_bypass {
                            if jev_options.unfinished_hold {
                                match run_hold(&mut steps, &mut structured_steps) {
                                    Ok(()) => {}
                                    Err(Err(cancel_err)) => return Err(cancel_err),
                                    Err(Ok(msg)) => {
                                        return Ok(make_outcome(
                                            false,
                                            Some("jev"),
                                            Some("jev"),
                                            started_all.elapsed().as_millis() as u64,
                                            prepare_ms,
                                            None,
                                            &seed_source,
                                            input_audio_url,
                                            Some(recognized_text),
                                            None,
                                            None,
                                            &steps,
                                            &structured_steps,
                                            msg,
                                        ));
                                    }
                                }
                            } else {
                                steps.insert(
                                    "jev".into(),
                                    serde_json::json!({
                                        "ok": true,
                                        "skipped": true,
                                        "elapsed_ms": jev_ms,
                                        "detail": "当前句式按真机规则本地直通大模型",
                                    }),
                                );
                            }
                        } else if !decision.applied {
                            let msg = format!(
                                "Jev（{jev_model}）请求超时或未返回有效判断，请检查密钥、余额或本地进程状态"
                            );
                            steps.insert(
                                "jev".into(),
                                serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": jev_ms, "detail": msg }),
                            );
                            set_structured(
                                &mut structured_steps,
                                "jev",
                                ChainStepStructured {
                                    key: "jev",
                                    status: "failed",
                                    elapsed_ms: Some(jev_ms),
                                    first_token_ms: None,
                                    provider_id: jev_id.provider_id,
                                    provider_name: jev_id.provider_name,
                                    model_id: jev_id.model_id,
                                    source: jev_id.source,
                                    fallback: false,
                                    category: Some(decision_error_to_category(
                                        decision.failure.as_ref(),
                                    )),
                                },
                            );
                            return Ok(make_outcome(
                                false,
                                Some("jev"),
                                Some("jev"),
                                started_all.elapsed().as_millis() as u64,
                                prepare_ms,
                                None,
                                &seed_source,
                                input_audio_url,
                                Some(recognized_text),
                                None,
                                None,
                                &steps,
                                &structured_steps,
                                msg,
                            ));
                        } else {
                            let kept_specs =
                                decision.filter_tools(&specs, &recognized_text, &[]).len();
                            let route_note = if decision.fast_read.is_some() {
                                "命中只读状态快答"
                            } else {
                                "常规对话路由"
                            };
                            steps.insert(
                                "jev".into(),
                                serde_json::json!({
                                    "ok": true,
                                    "skipped": false,
                                    "elapsed_ms": jev_ms,
                                    "detail": format!("{route_note} · 工具保留 {kept_specs}/{total_specs}（{jev_ms} ms）"),
                                }),
                            );
                            set_structured(
                                &mut structured_steps,
                                "jev",
                                ChainStepStructured {
                                    key: "jev",
                                    status: "passed",
                                    elapsed_ms: Some(jev_ms),
                                    first_token_ms: None,
                                    provider_id: jev_id.provider_id,
                                    provider_name: jev_id.provider_name,
                                    model_id: jev_id.model_id,
                                    source: jev_id.source,
                                    fallback: false,
                                    category: None,
                                },
                            );
                        }
                    }
                }
            }
        }

        if check_cancelled(cancel_rx.as_ref()) {
            return Err(cancelled_center_error());
        }

        // ---------------- 第 4 棒：4. 大模型回复 (LLM) ----------------
        let llm_started = std::time::Instant::now();
        let (llm_url, llm_key, llm_model, llm_label, llm_identity) = match self
            .resolve_voice_llm(colab.as_ref())
        {
            Ok(Some(resolved)) => (
                resolved.url,
                resolved.api_key,
                resolved.model.clone(),
                resolved.display_label,
                StepIdentity {
                    provider_id: resolved.provider_id,
                    provider_name: resolved.provider_name,
                    model_id: Some(resolved.model),
                    source: Some(if colab.is_some() { "colab" } else { "cloud" }),
                },
            ),
            Ok(None) => {
                let msg = "云端大模型尚未配置：请在统一模型供应商账本绑定语音对话模型".to_owned();
                steps.insert(
                        "llm".into(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                    );
                set_structured(
                    &mut structured_steps,
                    "llm",
                    ChainStepStructured {
                        key: "llm",
                        status: "failed",
                        elapsed_ms: Some(0),
                        first_token_ms: None,
                        provider_id: None,
                        provider_name: None,
                        model_id: None,
                        source: Some("cloud"),
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Setting),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("llm"),
                    Some("llm"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            }
            Err(err) => {
                let msg = err.message;
                steps.insert(
                        "llm".into(),
                        serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                    );
                set_structured(
                    &mut structured_steps,
                    "llm",
                    ChainStepStructured {
                        key: "llm",
                        status: "failed",
                        elapsed_ms: Some(0),
                        first_token_ms: None,
                        provider_id: None,
                        provider_name: None,
                        model_id: None,
                        source: Some("cloud"),
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Setting),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("llm"),
                    Some("llm"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            }
        };
        let llm_client = match OpenAiLlm::new(&llm_url, &llm_key, &llm_model).and_then(|c| {
            let c = c
                .with_fast_reply(true)
                .with_web_search(settings.builtin_plugins.llm_web_search);
            if opts.disable_http_retries {
                c.without_http_retries()
            } else {
                Ok(c)
            }
        }) {
            Ok(c) => c,
            Err(e) => {
                let msg = e.to_string();
                let category = provider_error_to_category(&e);
                steps.insert(
                    "llm".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "llm",
                    ChainStepStructured {
                        key: "llm",
                        status: "failed",
                        elapsed_ms: Some(0),
                        first_token_ms: None,
                        provider_id: llm_identity.provider_id,
                        provider_name: llm_identity.provider_name,
                        model_id: llm_identity.model_id,
                        source: llm_identity.source,
                        fallback: false,
                        category: Some(category),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("llm"),
                    Some("llm"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    format!("大模型初始化失败：{msg}"),
                ));
            }
        };
        self.persona.configure(persona_config(experience));
        let sys_prompt = format!(
            "{}\n（当前未连接硬件执行器，直接按角色自然口语作答即可。）",
            moss_voice_server::conversation::build_turn_system_prompt(
                &self.persona.system_prompt(),
                true,
                false,
            )
        );
        let messages = vec![
            ChatMessage::system(sys_prompt),
            ChatMessage::user(recognized_text.clone()),
        ];
        let first_pause_min = main_tts
            .as_ref()
            .map(|(tts, _, _, _)| tts.first_pause_min_chars())
            .unwrap_or(moss_voice_providers::text::DEFAULT_FIRST_PAUSE_MIN_CHARS);
        let llm_ctl = crate::block_on(await_with_control(
            async {
                use moss_voice_providers::text::{
                    DEFAULT_NEXT_END_MIN_CHARS, Segmenter, ThinkFilter,
                };
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                let t0 = llm_started;
                let first_slot = Arc::new(Mutex::new(None::<u64>));
                let first_clone = first_slot.clone();
                let first_sentence_slot = Arc::new(Mutex::new(None::<u64>));
                let first_sentence_clone = first_sentence_slot.clone();
                let drain = tokio::spawn(async move {
                    let mut think = ThinkFilter::default();
                    let mut segmenter = Segmenter::new()
                        .with_min_chars(first_pause_min, DEFAULT_NEXT_END_MIN_CHARS);
                    let mut sentences = Vec::new();
                    while let Some(chunk) = rx.recv().await {
                        let clean_delta = think.push(&chunk);
                        if !clean_delta.is_empty() {
                            if let Ok(mut guard) = first_clone.lock()
                                && guard.is_none()
                            {
                                *guard = Some(t0.elapsed().as_millis() as u64);
                            }
                            let produced = segmenter.push(&clean_delta, std::time::Instant::now());
                            if produced.iter().any(|s| !s.trim().is_empty())
                                && let Ok(mut guard) = first_sentence_clone.lock()
                                && guard.is_none()
                            {
                                *guard = Some(t0.elapsed().as_millis() as u64);
                            }
                            sentences.extend(produced);
                        }
                    }
                    let tail = think.finish();
                    if !tail.is_empty() {
                        let produced = segmenter.push(&tail, std::time::Instant::now());
                        if produced.iter().any(|s| !s.trim().is_empty())
                            && let Ok(mut guard) = first_sentence_clone.lock()
                            && guard.is_none()
                        {
                            *guard = Some(t0.elapsed().as_millis() as u64);
                        }
                        sentences.extend(produced);
                    }
                    if let Some(rest) = segmenter.finish() {
                        if !rest.trim().is_empty()
                            && let Ok(mut guard) = first_sentence_clone.lock()
                            && guard.is_none()
                        {
                            *guard = Some(t0.elapsed().as_millis() as u64);
                        }
                        sentences.push(rest);
                    }
                    sentences
                });
                let reply = llm_client.chat(&messages, &[], tx).await;
                let sentences = drain.await.unwrap_or_default();
                let first_ms = first_slot.lock().ok().and_then(|g| *g);
                let first_sent_ms = first_sentence_slot.lock().ok().and_then(|g| *g);
                (reply, first_ms, first_sent_ms, sentences)
            },
            cancel_rx.clone(),
            deadline,
        ));
        let (llm_outcome, first_delta_ms, first_sentence_ms, segmented_sentences) = match llm_ctl {
            AwaitControl::Cancelled => return Err(cancelled_center_error()),
            AwaitControl::TimedOut => {
                let llm_ms = llm_started.elapsed().as_millis() as u64;
                let msg = "大模型请求超时（超出整链总时限）".to_owned();
                steps.insert(
                    "llm".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": llm_ms, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "llm",
                    ChainStepStructured {
                        key: "llm",
                        status: "failed",
                        elapsed_ms: Some(llm_ms),
                        first_token_ms: None,
                        provider_id: llm_identity.provider_id,
                        provider_name: llm_identity.provider_name,
                        model_id: llm_identity.model_id,
                        source: llm_identity.source,
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Timeout),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("llm"),
                    Some("llm"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            }
            AwaitControl::Ready(tuple) => tuple,
        };
        let llm_ms = llm_started.elapsed().as_millis() as u64;
        let llm_first_sentence_ms = first_sentence_ms.unwrap_or(llm_ms).min(llm_ms);
        let raw_reply_text = match llm_outcome {
            Ok(rep) => moss_voice_providers::text::strip_think(&rep.text)
                .trim()
                .to_owned(),
            Err(e) => {
                let category = provider_error_to_category(&e);
                let msg = e.to_string();
                steps.insert(
                    "llm".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": llm_ms, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "llm",
                    ChainStepStructured {
                        key: "llm",
                        status: "failed",
                        elapsed_ms: Some(llm_ms),
                        first_token_ms: first_delta_ms,
                        provider_id: llm_identity.provider_id,
                        provider_name: llm_identity.provider_name,
                        model_id: llm_identity.model_id,
                        source: llm_identity.source,
                        fallback: false,
                        category: Some(category),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("llm"),
                    Some("llm"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    None,
                    None,
                    &steps,
                    &structured_steps,
                    format!("大模型请求未通过：{msg}"),
                ));
            }
        };
        let reply_text = strip_leading_screen_emoji(&raw_reply_text);
        if reply_text.is_empty() {
            let msg = "大模型未返回可读回复内容".to_owned();
            steps.insert(
                "llm".into(),
                serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": llm_ms, "detail": msg }),
            );
            set_structured(
                &mut structured_steps,
                "llm",
                ChainStepStructured {
                    key: "llm",
                    status: "failed",
                    elapsed_ms: Some(llm_ms),
                    first_token_ms: first_delta_ms,
                    provider_id: llm_identity.provider_id,
                    provider_name: llm_identity.provider_name,
                    model_id: llm_identity.model_id,
                    source: llm_identity.source,
                    fallback: false,
                    category: Some(SlotProbeErrorCategory::Application),
                },
            );
            return Ok(make_outcome(
                false,
                Some("llm"),
                Some("llm"),
                started_all.elapsed().as_millis() as u64,
                prepare_ms,
                None,
                &seed_source,
                input_audio_url,
                Some(recognized_text),
                None,
                None,
                &steps,
                &structured_steps,
                msg,
            ));
        }
        let first_note = first_delta_ms
            .map(|ms| format!("首字 {ms} ms · "))
            .unwrap_or_default();
        steps.insert(
            "llm".into(),
            serde_json::json!({
                "ok": true,
                "skipped": false,
                "elapsed_ms": llm_ms,
                "detail": format!(
                    "{llm_label} → “{}”（{first_note}共 {llm_ms} ms）",
                    truncate_chars(&reply_text, 22)
                ),
            }),
        );
        set_structured(
            &mut structured_steps,
            "llm",
            ChainStepStructured {
                key: "llm",
                status: "passed",
                elapsed_ms: Some(llm_ms),
                first_token_ms: first_delta_ms,
                provider_id: llm_identity.provider_id,
                provider_name: llm_identity.provider_name,
                model_id: llm_identity.model_id,
                source: llm_identity.source,
                fallback: false,
                category: None,
            },
        );

        if check_cancelled(cancel_rx.as_ref()) {
            return Err(cancelled_center_error());
        }

        // ---------------- 第 5 棒：5. 语音合成 (TTS：对齐真机按 Segmenter 分句流式合成与边界淡入淡出) ----------------
        let tts_started = std::time::Instant::now();
        let (tts_provider, tts_label, tts_diag_tag, tts_identity) = match main_tts {
            Ok(quad) => quad,
            Err(msg) => {
                steps.insert(
                    "tts".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "elapsed_ms": 0, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "tts",
                    ChainStepStructured {
                        key: "tts",
                        status: "failed",
                        elapsed_ms: Some(0),
                        first_token_ms: None,
                        provider_id: expected_tts_identity.provider_id,
                        provider_name: expected_tts_identity.provider_name,
                        model_id: expected_tts_identity.model_id,
                        source: expected_tts_identity.source,
                        fallback: false,
                        category: Some(SlotProbeErrorCategory::Setting),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("tts"),
                    Some("tts"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    Some(reply_text),
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            }
        };
        let mut sentences_to_speak: Vec<String> = segmented_sentences
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        if sentences_to_speak.is_empty() {
            let mut fallback = moss_voice_providers::text::clean_for_speech(&reply_text);
            if fallback.trim().is_empty() {
                fallback = "收到。".to_owned();
            }
            sentences_to_speak.push(fallback);
        }
        if let Some(max_sentences) = opts.max_tts_sentences {
            sentences_to_speak.truncate(max_sentences.max(1));
        }
        let sentence_count = sentences_to_speak.len();
        let mut tts_first_chunk_ms: Option<u64> = None;
        let tts_ctl = crate::block_on(await_with_control(
            async {
                use moss_voice_server::audio::{
                    BOUNDARY_FADE_MS, clause_silence_bounds_ms, fade_head_i16, fade_tail_i16,
                    trim_trailing_silence_i16,
                };
                let mut merged_samples: Vec<i16> = Vec::new();
                let mut out_rate: u32 = 0;
                for sentence in &sentences_to_speak {
                    let (chunks_tx, mut chunks_rx) =
                        tokio::sync::mpsc::unbounded_channel::<moss_voice_providers::Pcm>();
                    let synth_fut = tts_provider.synthesize_stream(sentence, chunks_tx);
                    let need_first_chunk = tts_first_chunk_ms.is_none();
                    let collect_fut = async {
                        let mut clause = Vec::new();
                        let mut clause_rate: u32 = 0;
                        let mut first_chunk_at: Option<u64> = None;
                        while let Some(pcm) = chunks_rx.recv().await {
                            if pcm.samples.is_empty() || pcm.sample_rate == 0 {
                                continue;
                            }
                            if need_first_chunk && first_chunk_at.is_none() {
                                first_chunk_at = Some(tts_started.elapsed().as_millis() as u64);
                            }
                            if clause_rate == 0 {
                                clause_rate = pcm.sample_rate;
                            }
                            if pcm.sample_rate == clause_rate {
                                clause.extend_from_slice(&pcm.samples);
                            } else {
                                let resampled = moss_voice_providers::resample::Resampler::new(
                                    pcm.sample_rate,
                                    clause_rate,
                                )
                                .process(&pcm.samples);
                                clause.extend_from_slice(&resampled);
                            }
                        }
                        (clause, clause_rate, first_chunk_at)
                    };
                    let (synth_res, (mut clause_samples, clause_rate, first_chunk_at)) =
                        tokio::join!(synth_fut, collect_fut);
                    synth_res?;
                    if tts_first_chunk_ms.is_none() {
                        tts_first_chunk_ms = first_chunk_at;
                    }
                    if clause_samples.is_empty() || clause_rate == 0 {
                        continue;
                    }
                    if out_rate == 0 {
                        out_rate = clause_rate;
                    } else if clause_rate != out_rate {
                        clause_samples =
                            moss_voice_providers::resample::Resampler::new(clause_rate, out_rate)
                                .process(&clause_samples);
                    }
                    let (keep_ms, trigger_ms) = clause_silence_bounds_ms(sentence);
                    trim_trailing_silence_i16(&mut clause_samples, out_rate, keep_ms, trigger_ms);
                    fade_head_i16(&mut clause_samples, out_rate, BOUNDARY_FADE_MS);
                    fade_tail_i16(&mut clause_samples, out_rate, BOUNDARY_FADE_MS);
                    merged_samples.extend_from_slice(&clause_samples);
                }
                Ok::<_, moss_voice_providers::ProviderError>(moss_voice_providers::Pcm {
                    samples: merged_samples,
                    sample_rate: out_rate,
                })
            },
            cancel_rx.clone(),
            deadline,
        ));
        let reply_pcm = match tts_ctl {
            AwaitControl::Cancelled => return Err(cancelled_center_error()),
            AwaitControl::TimedOut => {
                let tts_ms = tts_started.elapsed().as_millis() as u64;
                let msg = "语音合成超时（超出整链总时限）".to_owned();
                steps.insert(
                    "tts".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "fallback": tts_diag_tag.is_none(), "elapsed_ms": tts_ms, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "tts",
                    ChainStepStructured {
                        key: "tts",
                        status: "failed",
                        elapsed_ms: Some(tts_ms),
                        first_token_ms: tts_first_chunk_ms,
                        provider_id: tts_identity.provider_id,
                        provider_name: tts_identity.provider_name,
                        model_id: tts_identity.model_id,
                        source: tts_identity.source,
                        fallback: tts_diag_tag.is_none(),
                        category: Some(SlotProbeErrorCategory::Timeout),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("tts"),
                    Some("tts"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    Some(reply_text),
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            }
            AwaitControl::Ready(Ok(pcm)) if !pcm.samples.is_empty() && pcm.sample_rate > 0 => pcm,
            AwaitControl::Ready(Ok(_)) => {
                let tts_ms = tts_started.elapsed().as_millis() as u64;
                let msg = "语音合成返回了空音频".to_owned();
                steps.insert(
                    "tts".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "fallback": tts_diag_tag.is_none(), "elapsed_ms": tts_ms, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "tts",
                    ChainStepStructured {
                        key: "tts",
                        status: "failed",
                        elapsed_ms: Some(tts_ms),
                        first_token_ms: tts_first_chunk_ms,
                        provider_id: tts_identity.provider_id,
                        provider_name: tts_identity.provider_name,
                        model_id: tts_identity.model_id,
                        source: tts_identity.source,
                        fallback: tts_diag_tag.is_none(),
                        category: Some(SlotProbeErrorCategory::Application),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("tts"),
                    Some("tts"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    Some(reply_text),
                    None,
                    &steps,
                    &structured_steps,
                    msg,
                ));
            }
            AwaitControl::Ready(Err(e)) => {
                let tts_ms = tts_started.elapsed().as_millis() as u64;
                let category = provider_error_to_category(&e);
                let msg = e.to_string();
                steps.insert(
                    "tts".into(),
                    serde_json::json!({ "ok": false, "skipped": false, "fallback": tts_diag_tag.is_none(), "elapsed_ms": tts_ms, "detail": msg }),
                );
                set_structured(
                    &mut structured_steps,
                    "tts",
                    ChainStepStructured {
                        key: "tts",
                        status: "failed",
                        elapsed_ms: Some(tts_ms),
                        first_token_ms: tts_first_chunk_ms,
                        provider_id: tts_identity.provider_id,
                        provider_name: tts_identity.provider_name,
                        model_id: tts_identity.model_id,
                        source: tts_identity.source,
                        fallback: tts_diag_tag.is_none(),
                        category: Some(category),
                    },
                );
                return Ok(make_outcome(
                    false,
                    Some("tts"),
                    Some("tts"),
                    started_all.elapsed().as_millis() as u64,
                    prepare_ms,
                    None,
                    &seed_source,
                    input_audio_url,
                    Some(recognized_text),
                    Some(reply_text),
                    None,
                    &steps,
                    &structured_steps,
                    format!("语音合成未通过：{msg}"),
                ));
            }
        };
        let tts_ms = tts_started.elapsed().as_millis() as u64;
        let tts_first_chunk_ms = tts_first_chunk_ms.unwrap_or(tts_ms).min(tts_ms);
        let first_audio_ms = asr_ms
            .saturating_add(llm_first_sentence_ms)
            .saturating_add(tts_first_chunk_ms);
        let reply_secs = reply_pcm.samples.len() as f64 / reply_pcm.sample_rate as f64;
        let reply_wav =
            moss_voice_providers::wav::encode_wav(&reply_pcm.samples, reply_pcm.sample_rate);
        let reply_audio_url = moss_voice::models::audio_data_url(&reply_wav, "audio/wav");
        let clause_note = if sentence_count > 1 {
            format!("（分 {sentence_count} 句流式合成）")
        } else {
            String::new()
        };
        steps.insert(
            "tts".into(),
            serde_json::json!({
                "ok": true,
                "skipped": false,
                "fallback": tts_diag_tag.is_none(),
                "elapsed_ms": tts_ms,
                "detail": format!("{tts_label} → 合成 {reply_secs:.1} 秒语音{clause_note}（{tts_ms} ms）"),
            }),
        );
        set_structured(
            &mut structured_steps,
            "tts",
            ChainStepStructured {
                key: "tts",
                status: "passed",
                elapsed_ms: Some(tts_ms),
                first_token_ms: Some(tts_first_chunk_ms),
                provider_id: tts_identity.provider_id,
                provider_name: tts_identity.provider_name,
                model_id: tts_identity.model_id,
                source: tts_identity.source,
                fallback: tts_diag_tag.is_none(),
                category: None,
            },
        );

        let total_ms = started_all.elapsed().as_millis() as u64;
        let mut outcome = make_outcome(
            true,
            None,
            None,
            total_ms,
            prepare_ms,
            Some(first_audio_ms),
            &seed_source,
            input_audio_url,
            Some(recognized_text),
            Some(reply_text),
            Some(reply_audio_url),
            &steps,
            &structured_steps,
            format!("五步流程全部试跑通过（总耗时 {total_ms} ms），可点击下方按钮试听合成回复"),
        );
        if let Some(obj) = outcome.desktop_json.as_object_mut() {
            obj.insert("first_audio_ms".into(), serde_json::json!(first_audio_ms));
            obj.insert(
                "first_audio_breakdown".into(),
                serde_json::json!({
                    "asr_ms": asr_ms,
                    "first_sentence_ms": llm_first_sentence_ms,
                    "tts_first_chunk_ms": tts_first_chunk_ms,
                }),
            );
        }
        let recorded_combo_key = if opts.record_scheme_latency {
            tts_diag_tag.and_then(|tts_tag| {
                let vad_id = local_parts.vad_active.unwrap_or("energy");
                let llm_id = match colab.as_ref() {
                    Some((c, _)) => format!("colab/{}", c.llm_model),
                    None => llm_model.clone(),
                };
                SchemeLatencyStore::combo_key(
                    vad_id,
                    local_parts.kws_active,
                    &asr_diag_tag,
                    &tts_tag,
                    &llm_id,
                )
            })
        } else {
            None
        };
        if let Some(ref combo_key) = recorded_combo_key {
            self.scheme_latencies.record_estimate(
                combo_key.clone(),
                first_audio_ms,
                (now() * 1000.0) as u64,
            );
        }
        if let Some(obj) = outcome.desktop_json.as_object_mut() {
            obj.insert("combo_key".into(), serde_json::json!(recorded_combo_key));
        }
        Ok(outcome)
    }
}

/// n165：单次方案卡片「测一下」允许在内存中覆盖本地模型组合字段，不写盘、不重启服务，大模型沿用当前设置。
pub(super) fn apply_chain_test_local_override(
    base: &moss_voice::settings::BuiltinLocal,
    input: &Value,
) -> Result<(moss_voice::settings::BuiltinLocal, bool), CenterError> {
    let Some(ov) = input.get("local_override").filter(|v| !v.is_null()) else {
        return Ok((base.clone(), false));
    };
    let Some(map) = ov.as_object() else {
        return Err(CenterError::new(
            "model_input_invalid",
            400,
            "local_override 必须是对象",
        ));
    };
    let mut out = base.clone();
    let check_id = |id: &str, kind: ModelKind, name: &str| -> Result<String, CenterError> {
        let trimmed = id.trim();
        let Some(spec) = local_models::spec_of(trimmed, kind) else {
            return Err(CenterError::new(
                "model_input_invalid",
                400,
                format!("未知或类别不符的本地{name}模型：{trimmed}"),
            ));
        };
        Ok(spec.id.to_owned())
    };
    if let Some(v) = map.get("vad").and_then(Value::as_bool) {
        out.vad = v;
    }
    if let Some(id) = map.get("vad_model").and_then(Value::as_str) {
        out.vad_model = check_id(id, ModelKind::Vad, "判停")?;
    }
    if let Some(v) = map.get("kws").and_then(Value::as_bool) {
        out.kws = v;
    }
    if let Some(id) = map.get("kws_model").and_then(Value::as_str) {
        out.kws_model = check_id(id, ModelKind::Kws, "命令词抗噪")?;
    }
    if let Some(v) = map.get("asr").and_then(Value::as_bool) {
        out.asr = v;
    }
    if let Some(id) = map.get("asr_model").and_then(Value::as_str) {
        out.asr_model = check_id(id, ModelKind::Asr, "语音识别")?;
    }
    let mut force_local_tts = false;
    if let Some(v) = map.get("tts").and_then(Value::as_bool) {
        out.tts = v;
        out.managed_indextts = false;
        out.managed_gpt_sovits = None;
        force_local_tts = v;
    }
    if let Some(id) = map.get("tts_model").and_then(Value::as_str) {
        let next_tts = check_id(id, ModelKind::Tts, "语音合成")?;
        if next_tts != out.tts_model
            && let Some(spec) = local_models::spec_of(&next_tts, ModelKind::Tts)
        {
            out.tts_speaker = spec.voices.map(|voices| voices.default).unwrap_or(0);
            if next_tts == local_models::QWEN3_TTS_1_7B_ID && !(0.6..=1.4).contains(&out.tts_speed)
            {
                out.tts_speed = 1.0;
            }
        }
        out.tts_model = next_tts;
    }
    Ok((out, force_local_tts))
}

#[cfg(test)]
mod scheme_override_tests {
    use super::*;

    #[test]
    fn n165_chain_test_local_override_switches_combo_in_memory_and_validates_ids() {
        let base = moss_voice::settings::BuiltinLocal {
            vad: true,
            vad_model: "silero_vad_v6".into(),
            kws: true,
            kws_model: "kws_zipformer_zh".into(),
            asr: true,
            asr_model: "qwen3_asr_0_6b".into(),
            tts: true,
            tts_model: "kokoro".into(),
            tts_speaker: 50,
            managed_indextts: true,
            managed_gpt_sovits: Some(moss_voice::managed_gpt_sovits::GptSovitsVariant::V2ProPlus),
            ..Default::default()
        };
        let (same, forced) =
            apply_chain_test_local_override(&base, &serde_json::json!({})).unwrap();
        assert_eq!(same.vad_model, "silero_vad_v6");
        assert!(!forced);
        assert!(same.managed_indextts);
        assert!(same.managed_gpt_sovits.is_some());

        let (ten, forced_tts) = apply_chain_test_local_override(
            &base,
            &serde_json::json!({
                "local_override": {
                    "vad": true,
                    "vad_model": "ten_vad",
                    "kws": false,
                    "asr": true,
                    "asr_model": "x_asr_streaming",
                    "tts": true,
                    "tts_model": "qwen3_tts_1_7b"
                }
            }),
        )
        .unwrap();
        assert!(forced_tts);
        assert_eq!(ten.vad_model, "ten_vad");
        assert!(!ten.kws);
        assert_eq!(ten.asr_model, "x_asr_streaming");
        assert_eq!(ten.tts_model, "qwen3_tts_1_7b");
        assert!(
            !ten.managed_indextts,
            "方案卡覆盖 tts 时必须清零受管 IndexTTS"
        );
        assert!(
            ten.managed_gpt_sovits.is_none(),
            "方案卡覆盖 tts 时必须同步清零受管 GPT-SoVITS，避免误测成受管克隆"
        );
        assert_eq!(ten.tts_speaker, 0, "切换合成模型时默认音色同步归位");

        let err = apply_chain_test_local_override(
            &base,
            &serde_json::json!({ "local_override": { "vad_model": "nonexistent_vad" } }),
        )
        .unwrap_err();
        assert_eq!(err.status, 400);
    }
}

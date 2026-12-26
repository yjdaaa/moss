//! 统一模型供应商账本（Provider Registry）与内置语音域的桥接层。
//!
//! 职责边界：
//! - 按来源优先级矩阵解析语音 5 槽（`voice_llm` / `voice_vision` / `voice_tts` / `voice_asr` / `voice_jev`）；
//! - 严格执行三态 Fail-Closed：槽位未绑定（`Unbound`）即未配置（0 外发、绝不回读旧设置）；处于 `RegistryRef` 但供应商停用、删键、范围失配或账本损坏时直接拒发；
//! - 为 `voice_llm` 提供单层备用槽（`fallback_llm`），与 Colab 临时接管互斥不叠两层；
//! - 实现 `RegistrySyncNotifier` 回调，在账本变更后于锁外即时热换语音流水线或注入 `Revoked*` 立即止血。

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use serde::Deserialize;

use laser_runtime::provider_registry::{
    ProviderRegistryError, RegistrySyncNotifier, RegistrySyncOutcome, SlotBindingInspection,
    SlotResolution, inspect_slot_binding, parse_slot_kind, registry_write_lock,
    resolve_fallback_for_outbound, resolve_slot_for_outbound,
};
use moss_ai_protocol::catalog::resolve_slot_effective_url;
use moss_ai_protocol::registry::{
    CredentialBindingScope, ModelSlotKind, ProviderProtocolFamily, SlotExtras, validate_model_id,
    validate_provider_id,
};
use moss_ai_protocol::url::llm_base_url;
use serde_json::{Value, json};

use super::*;

pub(super) struct RegistrySyncCallback {
    pub(super) voice: Weak<BuiltinVoice>,
}

impl RegistrySyncNotifier for RegistrySyncCallback {
    fn notify_registry_changed(&self, saved_revision: u64) -> RegistrySyncOutcome {
        let Some(voice) = self.voice.upgrade() else {
            return RegistrySyncOutcome::not_running(saved_revision);
        };
        // 改了云端绑定也算改选：当场核对，改过去又改回来也不会被下载完成抢回
        voice.refresh_enable_after_download();
        voice.sync_provider_registry(saved_revision)
    }
}

/// 解析后的语音大模型目标（覆盖 Colab 临时接管与统一账本 `RegistryRef`）。
#[derive(Clone)]
pub(super) struct ResolvedVoiceLlm {
    pub(super) provider_id: Option<String>,
    pub(super) provider_name: Option<String>,
    pub(super) url: String,
    pub(super) api_key: String,
    pub(super) model: String,
    pub(super) diag_label: String,
    pub(super) display_label: String,
    pub(super) is_loopback: bool,
    /// 单层备用大模型 `(compat_base_url, api_key, model_id)`；绝不套第二层。
    pub(super) fallback: Option<(String, String, String)>,
}

/// 面向视觉与对话看图继承的统一端点快照（来自统一账本，含范围与密钥代次）。
#[derive(Clone)]
pub(super) struct ResolvedVisionEndpoint {
    pub(super) url: String,
    pub(super) model: String,
    pub(super) api_key: Option<String>,
    pub(super) is_loopback: bool,
    pub(super) origin_kind: String,
    pub(super) binding_scope: String,
    pub(super) key_revision: u64,
}

impl ResolvedVisionEndpoint {
    pub(super) fn probe_key(&self) -> super::vision::DialogVisionProbeKey {
        super::vision::DialogVisionProbeKey {
            origin_kind: self.origin_kind.clone(),
            url: self.url.trim().to_owned(),
            model: self.model.trim().to_owned(),
            binding_scope: self.binding_scope.clone(),
            credential_fingerprint: moss_voice_providers::openai::credential_fingerprint(
                self.api_key.as_deref().unwrap_or(""),
            ),
        }
    }

    pub(super) fn fingerprint_text(&self) -> String {
        format!(
            "{}|{}|{}|{}|rev={}|key={}",
            self.origin_kind,
            self.url.trim(),
            self.model.trim(),
            self.binding_scope,
            self.key_revision,
            self.api_key
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty())
        )
    }
}

/// 视觉/对话槽位解析三态（Fail-Closed）：
/// 严禁把“账本已绑定但停用/删键/范围失配/损坏”的错误吞成 `Unbound` 导致 Auto 模式照片静默回退给对话大模型。
#[derive(Clone)]
pub(super) enum VisionSlotEndpoint {
    /// 未绑定统一账本（未配置，零外发）。
    Unbound,
    /// 已解析出统一账本有效端点。
    Ready(ResolvedVisionEndpoint),
    /// 槽位已绑定统一账本（或账本损坏/数据库锁失败）且当前失效：必须 fail-closed 拒绝外发，绝不静默漂移。
    RegistryInvalid { reason: String },
}

impl VisionSlotEndpoint {
    pub(super) fn as_ready(&self) -> Option<&ResolvedVisionEndpoint> {
        match self {
            Self::Ready(ep) => Some(ep),
            Self::Unbound | Self::RegistryInvalid { .. } => None,
        }
    }

    pub(super) fn fingerprint_text(&self) -> String {
        match self {
            Self::Unbound => "unbound".into(),
            Self::Ready(ep) => ep.fingerprint_text(),
            Self::RegistryInvalid { reason } => format!("registry_invalid|{reason}"),
        }
    }
}

/// 解析后的云端语音识别提供方（带真实供应商与模型身份，供整链与热换共用）。
pub(super) struct ResolvedCloudVoiceAsr {
    pub(super) provider_id: String,
    pub(super) provider_name: String,
    pub(super) model_id: String,
    pub(super) is_loopback: bool,
    pub(super) asr: Arc<dyn Asr>,
    pub(super) streaming_asr: Option<Arc<dyn StreamingAsr>>,
    pub(super) diag_label: String,
    pub(super) display_label: String,
}

/// 解析后的云端语音合成提供方（`conversation()`、热换、整链与 `tts_bench` 共用）。
pub(super) struct ResolvedCloudVoiceTts {
    pub(super) protocol: ProviderProtocolFamily,
    pub(super) provider_id: String,
    pub(super) provider_name: String,
    pub(super) model_id: String,
    pub(super) is_loopback: bool,
    pub(super) tts: Arc<dyn Tts>,
    pub(super) streaming: bool,
    pub(super) diag_label: String,
    pub(super) display_label: String,
    pub(super) model_tag: String,
    pub(super) bench_label: String,
    pub(super) voice: String,
    pub(super) speed: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FallbackSlotFingerprint {
    provider_id: String,
    model_id: String,
    protocol: Option<String>,
    base_url: Option<String>,
    binding_scope: Option<String>,
    key_revision: u64,
    enabled: bool,
    has_key: bool,
    cloud_egress_confirmed: bool,
    outbound_ok: bool,
    effective_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VoiceSlotFingerprint {
    binding_mode: &'static str,
    provider_id: Option<String>,
    model_id: Option<String>,
    protocol: Option<String>,
    base_url: Option<String>,
    binding_scope: Option<String>,
    key_revision: u64,
    enabled: bool,
    has_key: bool,
    voice: Option<String>,
    prompt_text: Option<String>,
    speed_bits: Option<u32>,
    fallback: Option<Box<FallbackSlotFingerprint>>,
    pub(super) outbound_ok: bool,
    effective_url: Option<String>,
    error_tag: Option<String>,
}

/// 5 个语音槽的统一账本运行期指纹：仅当某个槽的摘要变化时才重建对应组件，
/// 避免修改 `draw_image` / `laser_feedback` 或无关供应商时误清照片、误重建流水线或重复预热付费 TTS。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VoiceRegistryFingerprint {
    pub(super) voice_llm: VoiceSlotFingerprint,
    pub(super) voice_asr: VoiceSlotFingerprint,
    pub(super) voice_tts: VoiceSlotFingerprint,
    pub(super) voice_vision: VoiceSlotFingerprint,
    pub(super) voice_jev: VoiceSlotFingerprint,
}

pub(super) struct RegistryCloudJev {
    pub(super) provider_id: String,
    pub(super) provider_name: String,
    pub(super) endpoint: String,
    pub(super) model: String,
    pub(super) is_loopback: bool,
    pub(super) allow_anonymous_loopback: bool,
    pub(super) secret_reader: moss_voice_server::jev::SecretReader,
}

pub(super) fn scope_fingerprint_string(scope: &CredentialBindingScope) -> String {
    format!(
        "{}|{}|{}",
        scope.protocol.as_str(),
        scope.canonical_origin,
        scope.approved_service_path_prefix
    )
}

/// 各协议族在 `voice_tts` 槽位未显式填写 `extras.voice` 时的默认音色（需用户必填音色/参考音频的协议返回 `""`）。
pub(crate) fn default_registry_tts_voice(protocol: ProviderProtocolFamily) -> &'static str {
    match protocol {
        ProviderProtocolFamily::DashScope => "Cherry",
        ProviderProtocolFamily::EdgeTts => moss_voice_providers::edge::DEFAULT_TTS_VOICE,
        ProviderProtocolFamily::DoubaoWs | ProviderProtocolFamily::GptSovits => "",
        // 留空时用模型自带的默认音色
        ProviderProtocolFamily::FishAudio => "",
        ProviderProtocolFamily::ElevenLabs => {
            moss_ai_protocol::catalog::elevenlabs_default_voice_id(
                std::time::UNIX_EPOCH
                    .elapsed()
                    .unwrap_or_default()
                    .as_secs(),
            )
        }
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => "alloy",
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::GeminiNative
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::AssemblyAi => "",
    }
}

/// 校验 `voice_tts` 统一账本槽位的协议专属 `extras` 是否满足运行期构造条件（与具体 `Tts::new` 门禁保持同源）。
fn registry_tts_extras_ready(
    protocol: ProviderProtocolFamily,
    model_id: &str,
    extras: &SlotExtras,
) -> Result<(), &'static str> {
    let voice = extras.voice.as_deref().map(str::trim).unwrap_or_default();
    match protocol {
        ProviderProtocolFamily::DoubaoWs => {
            if voice.is_empty() {
                return Err("豆包合成需要填写音色");
            }
            Ok(())
        }
        ProviderProtocolFamily::EdgeTts => {
            if !voice.is_empty()
                && (voice.len() > 64
                    || !voice
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
            {
                return Err("微软 Edge 音色名称格式不正确");
            }
            Ok(())
        }
        ProviderProtocolFamily::GptSovits => {
            let is_indextts = model_id
                .trim()
                .eq_ignore_ascii_case(moss_voice_providers::gpt_sovits::INDEXTTS_MODEL);
            if voice.is_empty() {
                return Err(if is_indextts {
                    "IndexTTS 需填写参考音频（或 default）"
                } else {
                    "GPT-SoVITS 需填写服务端参考 .wav 路径"
                });
            }
            if !is_indextts && voice.eq_ignore_ascii_case("default") {
                return Err("GPT-SoVITS 不支持填 default，请填写服务端上的真实参考 .wav 路径");
            }
            Ok(())
        }
        ProviderProtocolFamily::ElevenLabs => {
            if !voice.is_empty() {
                moss_ai_protocol::url::validate_elevenlabs_voice_id(voice)?;
            }
            Ok(())
        }
        ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::LocalGateway
        | ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::GeminiNative
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::AssemblyAi
        | ProviderProtocolFamily::FishAudio => Ok(()),
    }
}

fn registry_tts_model_tag(protocol: ProviderProtocolFamily, model_id: &str, voice: &str) -> String {
    if protocol == ProviderProtocolFamily::EdgeTts {
        let trimmed = voice.trim();
        let effective = if trimmed.is_empty() {
            moss_voice_providers::edge::DEFAULT_TTS_VOICE
        } else {
            trimmed
        };
        format!("edge/{effective}")
    } else {
        model_id.to_owned()
    }
}

fn slot_effective_url(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    base_url: &str,
    model_id: &str,
) -> Result<String, ProviderRegistryError> {
    resolve_slot_effective_url(slot, protocol, base_url, model_id)
        .map_err(ProviderRegistryError::InvalidInput)
}

fn chat_base_url_from_effective(effective_url: &str) -> String {
    effective_url
        .strip_suffix("/chat/completions")
        .unwrap_or(effective_url)
        .to_owned()
}

fn map_registry_err(err: ProviderRegistryError) -> CenterError {
    CenterError::new(err.error_code(), err.status_code(), err.user_message())
}

impl BuiltinVoice {
    pub(super) fn registry_forbid_ports(&self) -> Vec<u16> {
        self.host.api_service.forbid_loopback_ports()
    }

    /// 解析语音大模型非 Colab 基础源（供 `resolve_voice_llm` 与 Colab 备用槽共用）。
    fn resolve_non_colab_voice_llm(&self) -> Result<Option<ResolvedVoiceLlm>, CenterError> {
        let forbid_ports = self.registry_forbid_ports();
        let resolution = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            let primary_res = resolve_slot_for_outbound(
                &db,
                ModelSlotKind::VoiceLlm,
                &forbid_ports,
                |p, m, _| slot_effective_url(ModelSlotKind::VoiceLlm, p.protocol, &p.base_url, m),
            );
            match primary_res {
                Ok(SlotResolution::UseRegistry(target)) => {
                    let fb = if let Some(fb_ref) = target.fallback.as_ref() {
                        match resolve_fallback_for_outbound(&db, fb_ref, &forbid_ports, |p, m| {
                            slot_effective_url(ModelSlotKind::VoiceLlm, p.protocol, &p.base_url, m)
                        }) {
                            Ok(fb_out) => Some((
                                chat_base_url_from_effective(&fb_out.effective_url),
                                fb_out.api_key().unwrap_or_default().to_owned(),
                                fb_ref.model_id.clone(),
                            )),
                            Err(err) => {
                                laser_runtime::app_log::warn(
                                    "voice",
                                    format!(
                                        "voice_llm 备用槽核验未通过，已忽略备用仅用主槽：{}",
                                        err.user_message()
                                    ),
                                );
                                None
                            }
                        }
                    } else {
                        None
                    };
                    Ok(Some((target, fb)))
                }
                Ok(SlotResolution::Unbound) => Ok(None),
                Err(err) => Err(map_registry_err(err)),
            }
        }?;

        let Some((target, fallback)) = resolution else {
            return Ok(None);
        };
        let base_url = chat_base_url_from_effective(&target.outbound.effective_url);
        let api_key = target.outbound.api_key().unwrap_or_default().to_owned();
        let filtered_fallback = fallback.filter(|(fb_url, _, fb_model)| {
            llm_base_url(fb_url) != llm_base_url(&base_url)
                || fb_model.trim() != target.model_id.trim()
        });
        Ok(Some(ResolvedVoiceLlm {
            provider_id: Some(target.outbound.provider_id.clone()),
            provider_name: Some(target.outbound.provider_name.clone()),
            url: base_url,
            api_key,
            model: target.model_id.clone(),
            diag_label: format!("LLM:{}", target.model_id),
            display_label: format!("{} {}", target.outbound.provider_name, target.model_id),
            is_loopback: target.outbound.is_loopback(),
            fallback: filtered_fallback,
        }))
    }

    /// 按来源优先级矩阵解析当前生效语音大模型：
    /// 1. Colab T4 激活时临时接管主槽，且单层复用非 Colab 账本主模型作 8s 备用（绝不叠两层备用）；
    /// 2. 否则按 `ModelSlotKind::VoiceLlm`（未绑定返回 `Ok(None)`，异常 fail-closed）。
    pub(super) fn resolve_voice_llm(
        &self,
        colab: Option<&(moss_voice::colab::BuiltinColab, String)>,
    ) -> Result<Option<ResolvedVoiceLlm>, CenterError> {
        if let Some((c, c_key)) = colab {
            let colab_fallback = self
                .resolve_non_colab_voice_llm()
                .ok()
                .flatten()
                .filter(|non_colab| {
                    !non_colab.url.trim().is_empty()
                        && !non_colab.model.trim().is_empty()
                        && (!non_colab.api_key.trim().is_empty() || non_colab.is_loopback)
                        && (llm_base_url(&non_colab.url) != llm_base_url(&c.url)
                            || non_colab.model.trim() != c.llm_model.trim())
                })
                .map(|non_colab| (non_colab.url, non_colab.api_key, non_colab.model));
            return Ok(Some(ResolvedVoiceLlm {
                provider_id: None,
                provider_name: Some("Colab".into()),
                url: c.url.clone(),
                api_key: c_key.clone(),
                model: c.llm_model.clone(),
                diag_label: format!("LLM:colab/{}", c.llm_model),
                display_label: format!("Colab {}", c.llm_model),
                is_loopback: false,
                fallback: colab_fallback,
            }));
        }
        self.resolve_non_colab_voice_llm()
    }

    /// 解析云端语音识别提供方（带真实供应商身份及是否关闭 reqwest 重试选项）。
    pub(super) fn resolve_cloud_voice_asr_detailed(
        &self,
        hotwords: &[String],
        disable_http_retries: bool,
    ) -> Result<Option<ResolvedCloudVoiceAsr>, CenterError> {
        let forbid_ports = self.registry_forbid_ports();
        let resolution = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            resolve_slot_for_outbound(&db, ModelSlotKind::VoiceAsr, &forbid_ports, |p, m, _| {
                slot_effective_url(ModelSlotKind::VoiceAsr, p.protocol, &p.base_url, m)
            })
            .map_err(map_registry_err)?
        };
        match resolution {
            SlotResolution::UseRegistry(target) => {
                let api_key = target.outbound.api_key().unwrap_or_default();
                let invalid = |error: moss_voice_providers::ProviderError| {
                    CenterError::new("builtin_models_invalid", 400, error.to_string())
                };
                let provider_id = target.outbound.provider_id.clone();
                let provider_name = target.outbound.provider_name.clone();
                let model_id = target.model_id.clone();
                let diag_label = format!("ASR:{model_id}");
                let display_label = format!("{provider_name} {model_id}");
                let (asr, streaming_asr): (Arc<dyn Asr>, Option<Arc<dyn StreamingAsr>>) =
                    match target.outbound.protocol {
                        ProviderProtocolFamily::DoubaoWs => {
                            let doubao = Arc::new(
                                DoubaoAsr::new(
                                    &target.outbound.effective_url,
                                    api_key,
                                    &target.model_id,
                                )
                                .map_err(invalid)?
                                .with_hotwords(hotwords),
                            );
                            let streaming: Arc<dyn StreamingAsr> = doubao.clone();
                            (doubao, Some(streaming))
                        }
                        ProviderProtocolFamily::Deepgram => {
                            let deepgram = Arc::new(
                                DeepgramAsr::new(
                                    &target.outbound.effective_url,
                                    api_key,
                                    &target.model_id,
                                    hotwords,
                                )
                                .map_err(invalid)?,
                            );
                            let streaming: Arc<dyn StreamingAsr> = deepgram.clone();
                            (deepgram, Some(streaming))
                        }
                        ProviderProtocolFamily::AssemblyAi => {
                            let assemblyai = Arc::new(
                                AssemblyAiAsr::new(
                                    &target.outbound.effective_url,
                                    api_key,
                                    &target.model_id,
                                    hotwords,
                                )
                                .map_err(invalid)?,
                            );
                            let streaming: Arc<dyn StreamingAsr> = assemblyai.clone();
                            (assemblyai, Some(streaming))
                        }
                        ProviderProtocolFamily::OpenAiCompat
                        | ProviderProtocolFamily::LocalGateway => {
                            let mut client = OpenAiAsr::new(
                                &target.outbound.effective_url,
                                api_key,
                                &target.model_id,
                                Some("zh"),
                            )
                            .map_err(invalid)?
                            .with_hotwords(hotwords);
                            if disable_http_retries {
                                client = client.without_http_retries().map_err(invalid)?;
                            }
                            (Arc::new(client), None)
                        }
                        ProviderProtocolFamily::OpenRouter
                        | ProviderProtocolFamily::TypeSafe
                        | ProviderProtocolFamily::DashScope
                        | ProviderProtocolFamily::GeminiNative
                        | ProviderProtocolFamily::EdgeTts
                        | ProviderProtocolFamily::GptSovits
                        | ProviderProtocolFamily::ElevenLabs
                        | ProviderProtocolFamily::FishAudio => {
                            return Err(CenterError::new(
                                "builtin_models_invalid",
                                400,
                                format!(
                                    "语音识别槽位不支持协议 {}",
                                    target.outbound.protocol.as_str()
                                ),
                            ));
                        }
                    };
                Ok(Some(ResolvedCloudVoiceAsr {
                    provider_id,
                    provider_name,
                    model_id,
                    is_loopback: target.outbound.is_loopback(),
                    asr,
                    streaming_asr,
                    diag_label,
                    display_label,
                }))
            }
            SlotResolution::Unbound => Ok(None),
        }
    }

    /// 解析云端语音识别提供方（仅在未启用已安装本地 ASR 时调用）。
    /// 返回 `(provider, streaming_asr, diag_label, display_label, model_tag)`。
    pub(super) fn resolve_cloud_voice_asr(
        &self,
        hotwords: &[String],
    ) -> Result<
        Option<(
            Arc<dyn Asr>,
            Option<Arc<dyn StreamingAsr>>,
            String,
            String,
            String,
        )>,
        CenterError,
    > {
        self.resolve_cloud_voice_asr_detailed(hotwords, false)
            .map(|opt| {
                opt.map(|r| {
                    (
                        r.asr,
                        r.streaming_asr,
                        r.diag_label,
                        r.display_label,
                        r.model_id,
                    )
                })
            })
    }

    /// 解析云端语音合成提供方（仅在 Colab / 受管克隆 / 本地 TTS 均未激活时调用）；支持横评覆盖语速与关闭 reqwest 重试。
    pub(super) fn resolve_cloud_voice_tts_with_speed(
        &self,
        speed_override: Option<f32>,
    ) -> Result<Option<ResolvedCloudVoiceTts>, CenterError> {
        self.resolve_cloud_voice_tts_detailed(speed_override, false)
    }

    pub(super) fn resolve_cloud_voice_tts_detailed(
        &self,
        speed_override: Option<f32>,
        disable_http_retries: bool,
    ) -> Result<Option<ResolvedCloudVoiceTts>, CenterError> {
        let forbid_ports = self.registry_forbid_ports();
        let resolution = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            resolve_slot_for_outbound(&db, ModelSlotKind::VoiceTts, &forbid_ports, |p, m, _| {
                slot_effective_url(ModelSlotKind::VoiceTts, p.protocol, &p.base_url, m)
            })
            .map_err(map_registry_err)?
        };
        match resolution {
            SlotResolution::UseRegistry(target) => {
                let api_key = target.outbound.api_key().unwrap_or_default();
                let invalid = |error: moss_voice_providers::ProviderError| {
                    CenterError::new("builtin_models_invalid", 400, error.to_string())
                };
                let speed = speed_override
                    .unwrap_or_else(|| target.extras.speed.unwrap_or(1.0))
                    .clamp(0.5, 2.0);
                let protocol = target.outbound.protocol;
                let default_voice = default_registry_tts_voice(protocol);
                let voice = target
                    .extras
                    .voice
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(default_voice)
                    .to_owned();
                let provider_id = target.outbound.provider_id.clone();
                let provider_name = target.outbound.provider_name.clone();
                let model_id = target.model_id.clone();
                let model_tag = registry_tts_model_tag(protocol, &model_id, &voice);
                let diag_label = format!("TTS:{model_tag}");
                let display_label = if protocol == ProviderProtocolFamily::EdgeTts {
                    format!("{provider_name} {voice}")
                } else {
                    format!("{provider_name} {model_id}")
                };
                let bench_label = format!("云端合成（{provider_name} / {model_id}）");
                let (tts, streaming): (Arc<dyn Tts>, bool) = match protocol {
                    ProviderProtocolFamily::DashScope => {
                        let mut client = DashscopeTts::new(
                            &target.outbound.effective_url,
                            api_key,
                            &model_id,
                            &voice,
                            speed,
                        )
                        .map_err(invalid)?;
                        if disable_http_retries {
                            client = client.without_http_retries().map_err(invalid)?;
                        }
                        (Arc::new(client), true)
                    }
                    ProviderProtocolFamily::DoubaoWs => {
                        let mut client = DoubaoTts::new(
                            &target.outbound.effective_url,
                            api_key,
                            &model_id,
                            &voice,
                            speed,
                        )
                        .map_err(invalid)?;
                        if disable_http_retries {
                            client = client.without_connection_reuse();
                        }
                        (Arc::new(client), true)
                    }
                    ProviderProtocolFamily::FishAudio => (
                        Arc::new(
                            FishTts::new(
                                &target.outbound.effective_url,
                                api_key,
                                &model_id,
                                &voice,
                                speed,
                            )
                            .map_err(invalid)?,
                        ),
                        true,
                    ),
                    ProviderProtocolFamily::ElevenLabs => (
                        Arc::new(
                            ElevenLabsTts::new(
                                &target.outbound.effective_url,
                                api_key,
                                &model_id,
                                &voice,
                                speed,
                            )
                            .map_err(invalid)?,
                        ),
                        true,
                    ),
                    ProviderProtocolFamily::Deepgram => (
                        Arc::new(
                            DeepgramTts::new(
                                &target.outbound.effective_url,
                                api_key,
                                &model_id,
                                speed,
                            )
                            .map_err(invalid)?,
                        ),
                        false,
                    ),
                    ProviderProtocolFamily::EdgeTts => (
                        Arc::new(
                            EdgeTts::new(&target.outbound.effective_url, &voice, speed)
                                .map_err(invalid)?,
                        ),
                        true,
                    ),
                    ProviderProtocolFamily::GptSovits => {
                        let prompt_text = target
                            .extras
                            .prompt_text
                            .as_deref()
                            .map(str::trim)
                            .unwrap_or_default();
                        let mut client = GptSovitsTts::new(
                            &target.outbound.effective_url,
                            api_key,
                            &model_id,
                            &voice,
                            prompt_text,
                            speed,
                        )
                        .map_err(invalid)?;
                        if disable_http_retries {
                            client = client.without_http_retries().map_err(invalid)?;
                        }
                        (Arc::new(client), true)
                    }
                    ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
                        let mut client = OpenAiTts::new(
                            &target.outbound.effective_url,
                            api_key,
                            &model_id,
                            &voice,
                            speed,
                        )
                        .map_err(invalid)?;
                        if disable_http_retries {
                            client = client.without_http_retries().map_err(invalid)?;
                        }
                        (Arc::new(client), false)
                    }
                    ProviderProtocolFamily::OpenRouter
                    | ProviderProtocolFamily::TypeSafe
                    | ProviderProtocolFamily::GeminiNative
                    | ProviderProtocolFamily::AssemblyAi => {
                        return Err(CenterError::new(
                            "builtin_models_invalid",
                            400,
                            format!("语音合成槽位不支持协议 {}", protocol.as_str()),
                        ));
                    }
                };
                Ok(Some(ResolvedCloudVoiceTts {
                    protocol,
                    provider_id,
                    provider_name,
                    model_id,
                    is_loopback: target.outbound.is_loopback(),
                    tts,
                    streaming,
                    diag_label,
                    display_label,
                    model_tag,
                    bench_label,
                    voice,
                    speed,
                }))
            }
            SlotResolution::Unbound => Ok(None),
        }
    }

    /// 解析云端语音合成提供方（仅在 Colab / 受管克隆 / 本地 TTS 均未激活时调用）。
    /// 返回 `(provider, streaming_tts, diag_label, display_label, model_tag)`。
    pub(super) fn resolve_cloud_voice_tts(
        &self,
    ) -> Result<Option<(Arc<dyn Tts>, bool, String, String, String)>, CenterError> {
        self.resolve_cloud_voice_tts_with_speed(None).map(|opt| {
            opt.map(|r| {
                (
                    r.tts,
                    r.streaming,
                    r.diag_label,
                    r.display_label,
                    r.model_tag,
                )
            })
        })
    }

    /// 解析云端 Jev 粗筛配置（仅当未启用本地 OneJev / Laya 时调用）。
    pub(super) fn resolve_cloud_voice_jev(&self) -> Result<Option<RegistryCloudJev>, CenterError> {
        let forbid_ports = self.registry_forbid_ports();
        let resolution = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            resolve_slot_for_outbound(&db, ModelSlotKind::VoiceJev, &forbid_ports, |p, m, _| {
                slot_effective_url(ModelSlotKind::VoiceJev, p.protocol, &p.base_url, m)
            })
            .map_err(map_registry_err)?
        };
        match resolution {
            SlotResolution::Unbound => Ok(None),
            SlotResolution::UseRegistry(target) => {
                let expected_provider_id = target.outbound.provider_id.clone();
                let expected_scope = target.outbound.binding_scope.clone();
                let is_loopback = target.outbound.is_loopback();
                let allow_anonymous_loopback =
                    target.outbound.protocol == ProviderProtocolFamily::LocalGateway && is_loopback;
                let endpoint = target.outbound.effective_url.clone();
                let model = target.model_id.clone();
                let db = self.host.db.clone();
                let api_service = self.host.api_service.clone();
                let expected_provider_id_for_reader = expected_provider_id.clone();
                let secret_reader: moss_voice_server::jev::SecretReader = Arc::new(move || {
                    let live_ports = api_service.forbid_loopback_ports();
                    let guard = db.lock().ok()?;
                    match resolve_slot_for_outbound(
                        &guard,
                        ModelSlotKind::VoiceJev,
                        &live_ports,
                        |p, m, _| {
                            slot_effective_url(ModelSlotKind::VoiceJev, p.protocol, &p.base_url, m)
                        },
                    ) {
                        Ok(SlotResolution::UseRegistry(live))
                            if live.outbound.provider_id == expected_provider_id_for_reader
                                && live.outbound.binding_scope == expected_scope =>
                        {
                            Some(live.outbound.api_key().unwrap_or_default().to_owned())
                        }
                        _ => None,
                    }
                });
                Ok(Some(RegistryCloudJev {
                    provider_id: expected_provider_id,
                    provider_name: target.outbound.provider_name,
                    endpoint,
                    model,
                    is_loopback,
                    allow_anonymous_loopback,
                    secret_reader,
                }))
            }
        }
    }

    /// 读取云端视觉专用槽与对话大模型槽的有效端点（供 `DesktopVisionFactory`、`vision_status`、`vision_save` 与 `vision_test` 共享）。
    /// 返回三态 `(dedicated_cloud_vision, dialog_llm)`：任一槽位在统一账本中停用/删键/范围失配/损坏或数据库锁失败时返回
    /// `VisionSlotEndpoint::RegistryInvalid`，确保 Auto / Dedicated / DialogLlm 全路径 fail-closed，绝不静默回退到对话模型。
    pub(super) fn resolve_vision_slot_endpoints(
        host: &laser_host::HostApplication,
        _settings: &moss_voice::settings::VoiceSettings,
    ) -> (VisionSlotEndpoint, VisionSlotEndpoint) {
        let forbid_ports = host.api_service.forbid_loopback_ports();
        let Ok(db) = host.db.lock() else {
            let reason = "数据库锁失败".to_owned();
            return (
                VisionSlotEndpoint::RegistryInvalid {
                    reason: reason.clone(),
                },
                VisionSlotEndpoint::RegistryInvalid { reason },
            );
        };

        let vision_endpoint = match resolve_slot_for_outbound(
            &db,
            ModelSlotKind::VoiceVision,
            &forbid_ports,
            |p, m, _| slot_effective_url(ModelSlotKind::VoiceVision, p.protocol, &p.base_url, m),
        ) {
            Ok(SlotResolution::UseRegistry(target)) => {
                VisionSlotEndpoint::Ready(ResolvedVisionEndpoint {
                    url: chat_base_url_from_effective(&target.outbound.effective_url),
                    model: target.model_id,
                    api_key: target.outbound.api_key().map(str::to_owned),
                    is_loopback: target.outbound.is_loopback(),
                    origin_kind: format!("registry:{}", target.outbound.protocol.as_str()),
                    binding_scope: scope_fingerprint_string(&target.outbound.binding_scope),
                    key_revision: target.outbound.key_revision,
                })
            }
            Ok(SlotResolution::Unbound) => VisionSlotEndpoint::Unbound,
            Err(err) => VisionSlotEndpoint::RegistryInvalid {
                reason: err.user_message(),
            },
        };

        let dialog_endpoint = match resolve_slot_for_outbound(
            &db,
            ModelSlotKind::VoiceLlm,
            &forbid_ports,
            |p, m, _| slot_effective_url(ModelSlotKind::VoiceLlm, p.protocol, &p.base_url, m),
        ) {
            Ok(SlotResolution::UseRegistry(target)) => {
                VisionSlotEndpoint::Ready(ResolvedVisionEndpoint {
                    url: chat_base_url_from_effective(&target.outbound.effective_url),
                    model: target.model_id,
                    api_key: target.outbound.api_key().map(str::to_owned),
                    is_loopback: target.outbound.is_loopback(),
                    origin_kind: format!("registry:{}", target.outbound.protocol.as_str()),
                    binding_scope: scope_fingerprint_string(&target.outbound.binding_scope),
                    key_revision: target.outbound.key_revision,
                })
            }
            Ok(SlotResolution::Unbound) => VisionSlotEndpoint::Unbound,
            Err(err) => VisionSlotEndpoint::RegistryInvalid {
                reason: err.user_message(),
            },
        };

        (vision_endpoint, dialog_endpoint)
    }

    /// 按统一账本 + 本地/Colab 优先判断单个语音分区是否就绪（`status` 与 `chat_ready` 共用）。
    pub(super) fn section_ready_with_registry(
        &self,
        section: Section,
        settings: &moss_voice::VoiceSettings,
        colab_key_configured: bool,
    ) -> bool {
        let local = &settings.builtin_local;
        let colab_active = settings.builtin_colab.active(colab_key_configured);
        match section {
            Section::Llm => {
                if colab_active {
                    return true;
                }
            }
            Section::Asr => {
                if local.asr && self.models.path_if_installed(&local.asr_model).is_some() {
                    return true;
                }
            }
            Section::Tts => {
                if colab_active {
                    return true;
                }
                if local.managed_clone_active() {
                    return local.managed_clone_prepared(self.models.root());
                }
                if local.tts && self.models.path_if_installed(&local.tts_model).is_some() {
                    return true;
                }
            }
        }
        let slot = match section {
            Section::Llm => ModelSlotKind::VoiceLlm,
            Section::Asr => ModelSlotKind::VoiceAsr,
            Section::Tts => ModelSlotKind::VoiceTts,
        };
        let Ok(db) = self.host.db.lock() else {
            return false;
        };
        match inspect_slot_binding(&db, slot) {
            Ok(SlotBindingInspection::RegistryRef {
                protocol,
                model_id,
                extras,
                valid,
                ..
            }) => {
                valid
                    && (slot != ModelSlotKind::VoiceTts
                        || registry_tts_extras_ready(protocol, &model_id, &extras).is_ok())
            }
            Ok(SlotBindingInspection::Unbound { .. }) | Err(_) => false,
        }
    }

    fn db_lock_corrupted_slot_json() -> Value {
        json!({
            "binding_mode": "corrupted",
            "valid": false,
            "reason": "数据库锁失败",
        })
    }

    /// 导出只读的 5 槽统一账本绑定摘要（绝不含任何明文密钥），供语音中心状态与视觉状态卡片展示。
    pub(super) fn inspect_voice_registry_bindings(&self) -> Value {
        let slots = [
            ModelSlotKind::VoiceLlm,
            ModelSlotKind::VoiceVision,
            ModelSlotKind::VoiceTts,
            ModelSlotKind::VoiceAsr,
            ModelSlotKind::VoiceJev,
        ];
        let mut out = serde_json::Map::new();
        let Ok(db) = self.host.db.lock() else {
            for slot in slots {
                out.insert(
                    slot.as_str().to_owned(),
                    Self::db_lock_corrupted_slot_json(),
                );
            }
            return Value::Object(out);
        };
        for slot in slots {
            out.insert(
                slot.as_str().to_owned(),
                Self::inspect_one_slot_json(&db, slot),
            );
        }
        Value::Object(out)
    }

    pub(super) fn inspect_single_voice_slot_json(&self, slot: ModelSlotKind) -> Value {
        let Ok(db) = self.host.db.lock() else {
            return Self::db_lock_corrupted_slot_json();
        };
        Self::inspect_one_slot_json(&db, slot)
    }

    fn inspect_one_slot_json(db: &laser_runtime::RuntimeDb, slot: ModelSlotKind) -> Value {
        match inspect_slot_binding(db, slot) {
            Ok(SlotBindingInspection::Unbound { .. }) => json!({
                "binding_mode": "unbound",
            }),
            Ok(SlotBindingInspection::RegistryRef {
                registry_revision,
                provider_id,
                provider_name,
                protocol,
                model_id,
                enabled,
                has_key,
                extras,
                fallback,
                valid,
                reason,
                expected_binding_scope,
                ..
            }) => {
                let tts_extra_err = (slot == ModelSlotKind::VoiceTts)
                    .then(|| registry_tts_extras_ready(protocol, &model_id, &extras).err())
                    .flatten();
                let effective_valid = valid && tts_extra_err.is_none();
                let effective_reason = reason.or_else(|| tts_extra_err.map(str::to_owned));
                json!({
                    "binding_mode": "registry_ref",
                    "registry_revision": registry_revision,
                    "provider_id": provider_id,
                    "provider_name": provider_name,
                    "protocol": protocol.as_str(),
                    "model_id": model_id,
                    "enabled": enabled,
                    "has_key": has_key,
                    "voice": extras.voice,
                    "prompt_text": extras.prompt_text,
                    "speed": extras.speed,
                    "fallback": fallback.map(|fb| json!({
                        "provider_id": fb.provider_id,
                        "model_id": fb.model_id,
                        "cloud_egress_confirmed": fb.cloud_egress_confirmed,
                    })),
                    "valid": effective_valid,
                    "reason": effective_reason,
                    // 槽位记下的地址范围：协议、源站、路径前缀。不含密钥，源站没有账号和查询参数。
                    // 跟这次状态一起给主窗口；诊断包不复制 registry_bindings。
                    "expected_binding_scope": expected_binding_scope,
                })
            }
            Err(err) => json!({
                "binding_mode": "corrupted",
                "valid": false,
                "reason": err.user_message(),
            }),
        }
    }

    /// 供 `configured_combo_key` 读取统一账本已绑定的云端模型标签（不含密钥）。
    pub(super) fn registry_slot_model_tag(&self, slot: ModelSlotKind) -> Option<String> {
        let db = self.host.db.lock().ok()?;
        match inspect_slot_binding(&db, slot) {
            Ok(SlotBindingInspection::RegistryRef {
                protocol,
                model_id,
                extras,
                valid,
                ..
            }) => {
                let ready = valid
                    && (slot != ModelSlotKind::VoiceTts
                        || registry_tts_extras_ready(protocol, &model_id, &extras).is_ok());
                ready.then(|| {
                    if slot == ModelSlotKind::VoiceTts {
                        let voice = extras
                            .voice
                            .as_deref()
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                            .unwrap_or_else(|| default_registry_tts_voice(protocol));
                        registry_tts_model_tag(protocol, &model_id, voice)
                    } else {
                        model_id
                    }
                })
            }
            Ok(SlotBindingInspection::Unbound { .. }) | Err(_) => None,
        }
    }

    /// 读取云端回退 TTS 语速时读取 `voice_tts` 统一账本 `extras.speed`。
    pub(super) fn effective_cloud_tts_speed_from_registry(&self) -> Option<f32> {
        let db = self.host.db.lock().ok()?;
        match inspect_slot_binding(&db, ModelSlotKind::VoiceTts) {
            Ok(SlotBindingInspection::RegistryRef { extras, .. }) => extras.speed,
            _ => None,
        }
    }

    pub(super) fn effective_fallback_tts_speed_with_registry(
        &self,
        local: &BuiltinLocal,
        colab: Option<&moss_voice::colab::BuiltinColab>,
    ) -> f32 {
        let registry_speed = if colab.is_none() && !local.tts {
            self.effective_cloud_tts_speed_from_registry()
        } else {
            None
        };
        super::conversation::effective_fallback_tts_speed(local, colab, registry_speed)
    }

    /// 供 `classify_settings_change` / `effective_tts_backend` 判定语音槽账本绑定状态：
    /// - `Some(true)`：已绑定统一账本且有效；
    /// - `Some(false)`：已绑定统一账本但失效，或账本损坏/数据库锁异常；
    /// - `None`：未绑定统一账本。
    pub(super) fn voice_slot_registry_state(&self, slot: ModelSlotKind) -> Option<bool> {
        let Ok(db) = self.host.db.lock() else {
            return Some(false);
        };
        match inspect_slot_binding(&db, slot) {
            Ok(SlotBindingInspection::RegistryRef {
                protocol,
                model_id,
                extras,
                valid,
                ..
            }) => Some(
                valid
                    && (slot != ModelSlotKind::VoiceTts
                        || registry_tts_extras_ready(protocol, &model_id, &extras).is_ok()),
            ),
            Ok(SlotBindingInspection::Unbound { .. }) => None,
            Err(_) => Some(false),
        }
    }

    /// 读取单个语音槽的只读账本绑定详情（供 `tts_bench` 等宿主只读列表视图复用）。
    pub(super) fn inspect_voice_slot_binding(
        &self,
        slot: ModelSlotKind,
    ) -> Result<SlotBindingInspection, CenterError> {
        let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
        inspect_slot_binding(&db, slot).map_err(map_registry_err)
    }

    /// 检查三个核心语音分区（LLM / ASR / TTS）是否已全部就绪（复用 `chat_ready`）。
    pub(super) fn all_voice_chat_sections_ready(
        &self,
        settings: &moss_voice::VoiceSettings,
    ) -> bool {
        self.chat_ready(settings)
    }

    pub(super) fn has_colab_secret(&self) -> bool {
        self.host
            .db
            .lock()
            .ok()
            .and_then(|db| {
                db.get_secret(moss_voice::colab::COLAB_SECRET_NAME)
                    .ok()
                    .flatten()
            })
            .is_some_and(|v| !v.trim().is_empty())
    }

    /// 计算 5 个语音槽的当前统一账本指纹（单次短读 DB 锁，不触碰 `lifecycle` 锁），
    /// 供 `sync_provider_registry` 精确判定哪些槽位实际变动，跳过无关修改的重建、清图与预热。
    pub(super) fn compute_voice_registry_fingerprint(&self) -> VoiceRegistryFingerprint {
        let forbid_ports = self.registry_forbid_ports();
        let Ok(db) = self.host.db.lock() else {
            let err_fp = VoiceSlotFingerprint {
                binding_mode: "corrupted",
                provider_id: None,
                model_id: None,
                protocol: None,
                base_url: None,
                binding_scope: None,
                key_revision: 0,
                enabled: false,
                has_key: false,
                voice: None,
                prompt_text: None,
                speed_bits: None,
                fallback: None,
                outbound_ok: false,
                effective_url: None,
                error_tag: Some("db_lock_failed".into()),
            };
            return VoiceRegistryFingerprint {
                voice_llm: err_fp.clone(),
                voice_asr: err_fp.clone(),
                voice_tts: err_fp.clone(),
                voice_vision: err_fp.clone(),
                voice_jev: err_fp,
            };
        };

        let one = |slot: ModelSlotKind| -> VoiceSlotFingerprint {
            let insp = inspect_slot_binding(&db, slot);
            let outbound = resolve_slot_for_outbound(&db, slot, &forbid_ports, |p, m, _| {
                slot_effective_url(slot, p.protocol, &p.base_url, m)
            });
            let (outbound_ok, effective_url, error_tag, resolved_provider_meta, resolved_fallback) =
                match outbound {
                    Ok(SlotResolution::Unbound) => (false, None, None, None, None),
                    Ok(SlotResolution::UseRegistry(target)) => {
                        let tts_extra_err = (slot == ModelSlotKind::VoiceTts)
                            .then(|| {
                                registry_tts_extras_ready(
                                    target.outbound.protocol,
                                    &target.model_id,
                                    &target.extras,
                                )
                                .err()
                            })
                            .flatten();
                        let fb_fp = target.fallback.as_ref().map(|fb_ref| {
                            let fb_rec = laser_runtime::provider_registry::read_provider_record(
                                &db,
                                &fb_ref.provider_id,
                            )
                            .ok()
                            .flatten();
                            let fb_out = resolve_fallback_for_outbound(
                                &db,
                                fb_ref,
                                &forbid_ports,
                                |p, m| slot_effective_url(slot, p.protocol, &p.base_url, m),
                            );
                            Box::new(FallbackSlotFingerprint {
                                provider_id: fb_ref.provider_id.clone(),
                                model_id: fb_ref.model_id.clone(),
                                protocol: fb_rec
                                    .as_ref()
                                    .map(|r| r.protocol.as_str().to_owned()),
                                base_url: fb_rec.as_ref().map(|r| r.base_url.clone()),
                                binding_scope: fb_rec
                                    .as_ref()
                                    .map(|r| scope_fingerprint_string(&r.binding_scope)),
                                key_revision: fb_rec
                                    .as_ref()
                                    .map(|r| r.key_revision)
                                    .unwrap_or(0),
                                enabled: fb_rec.as_ref().is_some_and(|r| r.enabled),
                                has_key: fb_rec.as_ref().is_some_and(|r| {
                                    db.get_secret(&laser_runtime::provider_registry::provider_api_key_secret_name(&r.id))
                                        .ok()
                                        .flatten()
                                        .is_some_and(|k| !k.trim().is_empty())
                                }),
                                cloud_egress_confirmed: fb_ref.cloud_egress_confirmed,
                                outbound_ok: fb_out.is_ok(),
                                effective_url: fb_out.ok().map(|o| o.effective_url),
                            })
                        });
                        (
                            tts_extra_err.is_none(),
                            Some(target.outbound.effective_url),
                            tts_extra_err.map(|_| "missing_or_invalid_tts_voice".to_owned()),
                            Some((
                                target.outbound.base_url,
                                scope_fingerprint_string(&target.outbound.binding_scope),
                                target.outbound.key_revision,
                            )),
                            fb_fp,
                        )
                    }
                    Err(err) => (false, None, Some(err.error_code().to_owned()), None, None),
                };

            match insp {
                Ok(SlotBindingInspection::Unbound { .. }) => VoiceSlotFingerprint {
                    binding_mode: "unbound",
                    provider_id: None,
                    model_id: None,
                    protocol: None,
                    base_url: None,
                    binding_scope: None,
                    key_revision: 0,
                    enabled: false,
                    has_key: false,
                    voice: None,
                    prompt_text: None,
                    speed_bits: None,
                    fallback: None,
                    outbound_ok,
                    effective_url,
                    error_tag,
                },
                Ok(SlotBindingInspection::RegistryRef {
                    provider_id,
                    protocol,
                    model_id,
                    enabled,
                    has_key,
                    extras,
                    fallback,
                    ..
                }) => {
                    let rec =
                        laser_runtime::provider_registry::read_provider_record(&db, &provider_id)
                            .ok()
                            .flatten();
                    let (base_url, binding_scope, key_revision) = resolved_provider_meta
                        .map(|(u, s, rev)| (Some(u), Some(s), rev))
                        .unwrap_or_else(|| {
                            (
                                rec.as_ref().map(|r| r.base_url.clone()),
                                rec.as_ref()
                                    .map(|r| scope_fingerprint_string(&r.binding_scope)),
                                rec.as_ref().map(|r| r.key_revision).unwrap_or(0),
                            )
                        });
                    let fb = resolved_fallback.or_else(|| {
                        fallback.map(|fb_ref| {
                            let fb_rec = laser_runtime::provider_registry::read_provider_record(
                                &db,
                                &fb_ref.provider_id,
                            )
                            .ok()
                            .flatten();
                            Box::new(FallbackSlotFingerprint {
                                provider_id: fb_ref.provider_id,
                                model_id: fb_ref.model_id,
                                protocol: fb_rec
                                    .as_ref()
                                    .map(|r| r.protocol.as_str().to_owned()),
                                base_url: fb_rec.as_ref().map(|r| r.base_url.clone()),
                                binding_scope: fb_rec
                                    .as_ref()
                                    .map(|r| scope_fingerprint_string(&r.binding_scope)),
                                key_revision: fb_rec
                                    .as_ref()
                                    .map(|r| r.key_revision)
                                    .unwrap_or(0),
                                enabled: fb_rec.as_ref().is_some_and(|r| r.enabled),
                                has_key: fb_rec.as_ref().is_some_and(|r| {
                                    db.get_secret(&laser_runtime::provider_registry::provider_api_key_secret_name(&r.id))
                                        .ok()
                                        .flatten()
                                        .is_some_and(|k| !k.trim().is_empty())
                                }),
                                cloud_egress_confirmed: fb_ref.cloud_egress_confirmed,
                                outbound_ok: false,
                                effective_url: None,
                            })
                        })
                    });
                    VoiceSlotFingerprint {
                        binding_mode: "registry_ref",
                        provider_id: Some(provider_id),
                        model_id: Some(model_id),
                        protocol: Some(protocol.as_str().to_owned()),
                        base_url,
                        binding_scope,
                        key_revision,
                        enabled,
                        has_key,
                        voice: extras.voice,
                        prompt_text: extras.prompt_text,
                        speed_bits: extras.speed.map(f32::to_bits),
                        fallback: fb,
                        outbound_ok,
                        effective_url,
                        error_tag,
                    }
                }
                Err(err) => VoiceSlotFingerprint {
                    binding_mode: "corrupted",
                    provider_id: None,
                    model_id: None,
                    protocol: None,
                    base_url: None,
                    binding_scope: None,
                    key_revision: 0,
                    enabled: false,
                    has_key: false,
                    voice: None,
                    prompt_text: None,
                    speed_bits: None,
                    fallback: None,
                    outbound_ok: false,
                    effective_url: None,
                    error_tag: Some(err.error_code().to_owned()),
                },
            }
        };

        VoiceRegistryFingerprint {
            voice_llm: one(ModelSlotKind::VoiceLlm),
            voice_asr: one(ModelSlotKind::VoiceAsr),
            voice_tts: one(ModelSlotKind::VoiceTts),
            voice_vision: one(ModelSlotKind::VoiceVision),
            voice_jev: one(ModelSlotKind::VoiceJev),
        }
    }
}

/// 来源切换时前端带来的槽位快照。只比对这一路的供应商、模型和地址范围。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExpectedSlotBinding {
    pub provider_id: String,
    pub model_id: String,
    pub expected_binding_scope: CredentialBindingScope,
}

pub(super) const LOCAL_SOURCE_SWITCH_SLOTS: &[ModelSlotKind] = &[
    ModelSlotKind::VoiceLlm,
    ModelSlotKind::VoiceAsr,
    ModelSlotKind::VoiceTts,
    ModelSlotKind::VoiceJev,
];

pub(super) fn local_source_switch_key(key: &str) -> bool {
    matches!(
        key,
        "expected_slot_bindings"
            | "asr"
            | "asr_model"
            | "tts"
            | "tts_model"
            | "tts_speaker"
            | "vad"
            | "vad_model"
            | "jev_filter_enabled"
            | "jev_model"
    )
}

pub(super) fn parse_expected_slot_binding(raw: &Value) -> Result<ExpectedSlotBinding, String> {
    let parsed: ExpectedSlotBinding =
        serde_json::from_value(raw.clone()).map_err(|_| "核对绑定格式不正确".to_owned())?;
    validate_provider_id(&parsed.provider_id).map_err(str::to_owned)?;
    validate_model_id(&parsed.model_id).map_err(str::to_owned)?;
    Ok(parsed)
}

pub(super) fn parse_expected_slot_bindings(
    raw: &Value,
    allowed: &[ModelSlotKind],
) -> Result<BTreeMap<ModelSlotKind, ExpectedSlotBinding>, String> {
    let obj = raw.as_object().ok_or("核对绑定格式不正确")?;
    if obj.is_empty() {
        return Err("核对绑定不能为空".to_owned());
    }
    let mut out = BTreeMap::new();
    for (key, value) in obj {
        let Some(slot) = parse_slot_kind(key) else {
            return Err(format!("未知的槽位 {key}"));
        };
        if !allowed.contains(&slot) {
            return Err(format!("这个保存口不能核对{key}"));
        }
        out.insert(slot, parse_expected_slot_binding(value)?);
    }
    Ok(out)
}

/// 账本写锁。调用方必须先拿到它，再拿数据库锁。
pub(super) fn lock_registry_for_binding_check()
-> Result<std::sync::MutexGuard<'static, ()>, CenterError> {
    registry_write_lock()
        .lock()
        .map_err(|_| CenterError::new("voice_registry_lock_failed", 500, "供应商账本锁异常"))
}

/// 槽位上的供应商、模型、槽位记下的范围、供应商现在的范围，必须和用户点的那一家完全一致。
/// `check_ready` 时，身份一致但已经不能用（停用、缺密钥、合成音色不满足）返回 400，不写设置。
pub(super) fn ensure_expected_slot_binding(
    db: &laser_runtime::RuntimeDb,
    slot: ModelSlotKind,
    expected: &ExpectedSlotBinding,
    check_ready: bool,
) -> Result<(), CenterError> {
    let unavailable = |message: String| {
        CenterError::new(
            if slot == ModelSlotKind::VoiceVision {
                "vision_invalid"
            } else {
                "voice_settings_invalid"
            },
            400,
            message,
        )
    };
    match inspect_slot_binding(db, slot) {
        Ok(SlotBindingInspection::RegistryRef {
            provider_id,
            model_id,
            binding_scope,
            expected_binding_scope,
            protocol,
            extras,
            valid,
            reason,
            ..
        }) if provider_id == expected.provider_id
            && model_id == expected.model_id
            && binding_scope == expected.expected_binding_scope
            && expected_binding_scope == expected.expected_binding_scope =>
        {
            if !check_ready {
                return Ok(());
            }
            if !valid {
                return Err(unavailable(
                    reason.unwrap_or_else(|| "所选模型当前不可用".to_owned()),
                ));
            }
            if slot == ModelSlotKind::VoiceTts
                && let Err(message) = registry_tts_extras_ready(protocol, &model_id, &extras)
            {
                return Err(unavailable(message.to_owned()));
            }
            Ok(())
        }
        Ok(SlotBindingInspection::RegistryRef { .. } | SlotBindingInspection::Unbound { .. }) => {
            Err(CenterError::new(
                "voice_binding_changed",
                409,
                "这里的模型刚在别处改过",
            ))
        }
        Err(err) => Err(CenterError::new(
            "voice_registry_unavailable",
            500,
            err.user_message(),
        )),
    }
}

#[cfg(test)]
pub(super) fn test_create_registry_provider(
    host: &laser_host::HostApplication,
    name: &str,
    protocol: ProviderProtocolFamily,
    base_url: &str,
    api_key: Option<&str>,
) -> (String, CredentialBindingScope, u64) {
    use laser_runtime::provider_registry::{
        CreateProviderInput, create_provider, evaluate_registry_lifecycle, now_ms,
    };
    use moss_ai_protocol::registry::{KeyRequirement, LocalGatewayPreset};

    let db = host.db.lock().unwrap();
    let expected_rev = evaluate_registry_lifecycle(&db).unwrap().registry_revision;
    let res = create_provider(
        &db,
        CreateProviderInput {
            name: name.to_owned(),
            protocol,
            vendor_id: None,
            region_id: None,
            gateway_preset: (protocol == ProviderProtocolFamily::LocalGateway)
                .then_some(LocalGatewayPreset::CustomLoopback),
            enabled: true,
            base_url: base_url.to_owned(),
            key_requirement: if api_key.is_some() {
                KeyRequirement::Required
            } else {
                KeyRequirement::Optional
            },
            api_key: api_key.map(str::to_owned),
            expected_registry_revision: expected_rev,
        },
        now_ms(),
    )
    .expect("test_create_registry_provider failed");
    (
        res.data.record.id,
        res.data.record.binding_scope,
        res.registry_revision,
    )
}

#[cfg(test)]
pub(super) fn test_bind_registry_slot(
    host: &laser_host::HostApplication,
    slot: ModelSlotKind,
    provider_id: &str,
    model_id: &str,
    expected_binding_scope: CredentialBindingScope,
    extras: SlotExtras,
) -> u64 {
    use laser_runtime::provider_registry::{evaluate_registry_lifecycle, now_ms, set_slot_binding};
    use moss_ai_protocol::registry::SlotBinding;

    let db = host.db.lock().unwrap();
    let expected_rev = evaluate_registry_lifecycle(&db).unwrap().registry_revision;
    set_slot_binding(
        &db,
        slot,
        SlotBinding::RegistryRef {
            provider_id: provider_id.to_owned(),
            model_id: model_id.to_owned(),
            expected_binding_scope,
            extras,
            fallback: None,
        },
        expected_rev,
        now_ms(),
    )
    .expect("test_bind_registry_slot failed")
    .registry_revision
}

#[cfg(test)]
pub(super) fn test_bind_quick_slot(
    host: &laser_host::HostApplication,
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    base_url: &str,
    api_key: Option<&str>,
    model_id: &str,
    extras: SlotExtras,
) -> (String, CredentialBindingScope, u64) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(1);
    let name = format!(
        "test-{}-{}",
        slot.as_str(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let (pid, scope, _) = test_create_registry_provider(host, &name, protocol, base_url, api_key);
    let rev = test_bind_registry_slot(host, slot, &pid, model_id, scope.clone(), extras);
    (pid, scope, rev)
}

#[cfg(test)]
pub(super) fn test_unbind_registry_slot(
    host: &laser_host::HostApplication,
    slot: ModelSlotKind,
) -> u64 {
    use laser_runtime::provider_registry::{evaluate_registry_lifecycle, now_ms, set_slot_binding};
    use moss_ai_protocol::registry::SlotBinding;

    let db = host.db.lock().unwrap();
    let expected_rev = evaluate_registry_lifecycle(&db).unwrap().registry_revision;
    set_slot_binding(&db, slot, SlotBinding::Unbound {}, expected_rev, now_ms())
        .expect("test_unbind_registry_slot failed")
        .registry_revision
}

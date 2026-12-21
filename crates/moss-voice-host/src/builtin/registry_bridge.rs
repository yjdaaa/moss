//! 统一模型供应商账本（Provider Registry）与内置语音域的桥接层（Phase 4 / PR-10 & PR-11）。
//!
//! 职责边界：
//! - 按规划 §2.3 来源优先级矩阵解析语音 5 槽（`voice_llm` / `voice_vision` / `voice_tts` / `voice_asr` / `voice_jev`）；
//! - 严格执行四态 Fail-Closed：槽位处于 `RegistryRef` 但供应商停用、删键、范围失配或账本损坏时直接拒发，绝不静默回退旧独立配置；
//! - 为 `voice_llm` 提供单层备用槽（`fallback_llm`），与 Colab 临时接管互斥不叠两层；
//! - 为旧命令（`models_save` / `vision_save` / `jev_save`）提供 `409 slot_bound_to_registry` 写保护与只读状态摘要；
//! - 实现 `RegistrySyncNotifier` 回调，在账本变更后于锁外即时热换语音流水线或注入 `Revoked*` 立即止血。

use std::sync::{Arc, Weak};

use laser_runtime::provider_registry::{
    ProviderRegistryError, RegistrySyncNotifier, RegistrySyncOutcome, SlotBindingInspection,
    SlotResolution, inspect_slot_binding, resolve_fallback_for_outbound, resolve_slot_for_outbound,
};
use moss_ai_protocol::catalog::resolve_slot_effective_url;
use moss_ai_protocol::registry::{
    CredentialBindingScope, ModelSlotKind, ProviderProtocolFamily, SlotExtras,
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
        voice.sync_provider_registry(saved_revision)
    }
}

/// 解析后的语音大模型目标（统一覆盖 Colab 临时接管 / RegistryRef / LegacyStandalone）。
#[derive(Clone)]
pub(super) struct ResolvedVoiceLlm {
    pub(super) url: String,
    pub(super) api_key: String,
    pub(super) model: String,
    pub(super) diag_label: String,
    pub(super) display_label: String,
    pub(super) is_loopback: bool,
    /// 单层备用大模型 `(compat_base_url, api_key, model_id)`；绝不套第二层。
    pub(super) fallback: Option<(String, String, String)>,
}

/// 面向视觉与对话看图继承的统一端点快照（覆盖 RegistryRef 与 LegacyStandalone，含范围与密钥代次）。
#[derive(Clone)]
pub(super) struct ResolvedVisionEndpoint {
    pub(super) url: String,
    pub(super) model: String,
    pub(super) api_key: Option<String>,
    pub(super) is_loopback: bool,
    pub(super) origin_kind: String,
    pub(super) binding_scope: String,
    pub(super) key_revision: u64,
    pub(super) is_registry: bool,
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

/// 视觉/对话槽位解析三态（Phase 4 / A11 & §2.4 Fail-Closed）：
/// 严禁把“账本已绑定但停用/删键/范围失配/损坏”的错误吞成 `None` 导致 Auto 模式照片静默回退给对话大模型。
#[derive(Clone)]
pub(super) enum VisionSlotEndpoint {
    /// 未绑定统一账本（且旧独立配置未配置或未就绪）。
    Unbound,
    /// 已解析出可用端点（来自有效统一账本或旧独立配置）。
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

    pub(super) fn invalid_reason(&self) -> Option<&str> {
        match self {
            Self::RegistryInvalid { reason } => Some(reason.as_str()),
            Self::Unbound | Self::Ready(_) => None,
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

/// 解析后的云端语音合成提供方（`conversation()`、热换与 `tts_bench` 共用）。
pub(super) struct ResolvedCloudVoiceTts {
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

pub(super) enum ResolvedCloudJev {
    Legacy,
    Registry {
        endpoint: String,
        model: String,
        allow_anonymous_loopback: bool,
        secret_reader: moss_voice_server::jev::SecretReader,
    },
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
pub(super) fn default_registry_tts_voice(protocol: ProviderProtocolFamily) -> &'static str {
    match protocol {
        ProviderProtocolFamily::DashScope => "Cherry",
        ProviderProtocolFamily::EdgeTts => moss_voice_providers::edge::DEFAULT_TTS_VOICE,
        ProviderProtocolFamily::DoubaoWs | ProviderProtocolFamily::GptSovits => "",
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => "alloy",
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::GeminiNative => "",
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
        ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::LocalGateway
        | ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::GeminiNative => Ok(()),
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

    /// 供旧保存接口（`models_save` / `vision_save` / `jev_save`）做写保护：
    /// 槽位已绑定统一账本时返回 `409 slot_bound_to_registry`；账本损坏时 fail-closed 拒写。
    pub(super) fn ensure_slot_not_registry_bound(
        &self,
        slot: ModelSlotKind,
    ) -> Result<(), CenterError> {
        let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
        Self::ensure_slot_not_registry_bound_locked(&db, slot)
    }

    pub(super) fn ensure_slot_not_registry_bound_locked(
        db: &laser_runtime::RuntimeDb,
        slot: ModelSlotKind,
    ) -> Result<(), CenterError> {
        match inspect_slot_binding(db, slot) {
            Ok(SlotBindingInspection::Uninitialized)
            | Ok(SlotBindingInspection::LegacyStandalone { .. }) => Ok(()),
            Ok(SlotBindingInspection::RegistryRef {
                provider_name,
                model_id,
                ..
            }) => Err(CenterError::new(
                "slot_bound_to_registry",
                409,
                format!(
                    "当前用途槽（{}）已由统一模型供应商账本接管（{provider_name} / {model_id}），请前往「统一模型供应商账本」修改，或先切回旧独立配置",
                    slot.as_str()
                ),
            )),
            Err(err) => Err(map_registry_err(err)),
        }
    }

    /// 解析语音大模型非 Colab 基础源（供 `resolve_voice_llm` 与 Colab 备用槽共用）。
    fn resolve_non_colab_voice_llm_for_models(
        &self,
        models: &moss_voice::settings::BuiltinModels,
    ) -> Result<Option<ResolvedVoiceLlm>, CenterError> {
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
                Ok(SlotResolution::UseLegacyStandalone) => Ok(None),
                Err(err) => Err(map_registry_err(err)),
            }
        }?;

        if let Some((target, fallback)) = resolution {
            let base_url = chat_base_url_from_effective(&target.outbound.effective_url);
            let api_key = target.outbound.api_key().unwrap_or_default().to_owned();
            let filtered_fallback = fallback.filter(|(fb_url, _, fb_model)| {
                llm_base_url(fb_url) != llm_base_url(&base_url)
                    || fb_model.trim() != target.model_id.trim()
            });
            return Ok(Some(ResolvedVoiceLlm {
                url: base_url,
                api_key,
                model: target.model_id.clone(),
                diag_label: format!("LLM:{}", target.model_id),
                display_label: format!("{} {}", target.outbound.provider_name, target.model_id),
                is_loopback: target.outbound.is_loopback(),
                fallback: filtered_fallback,
            }));
        }

        let Some(llm) = &models.llm else {
            return Ok(None);
        };
        let api_key = self.secret(Section::Llm)?.unwrap_or_default();
        let is_loopback = reqwest::Url::parse(&llm.url)
            .ok()
            .and_then(|u| u.host_str().map(moss_ai_protocol::ssrf::is_loopback_host))
            .unwrap_or(false);
        Ok(Some(ResolvedVoiceLlm {
            url: llm.url.clone(),
            api_key,
            model: llm.model.clone(),
            diag_label: format!("LLM:{}", llm.model),
            display_label: format!("云端 {}", llm.model),
            is_loopback,
            fallback: None,
        }))
    }

    /// 按 §2.3 优先级矩阵解析当前生效语音大模型：
    /// 1. Colab T4 激活时临时接管主槽，且单层复用非 Colab 主模型作 8s 备用（绝不叠两层备用）；
    /// 2. 否则按 `ModelSlotKind::VoiceLlm`（`RegistryRef` 优先，异常 fail-closed，绝不回退旧配置）。
    pub(super) fn resolve_voice_llm_for_models(
        &self,
        models: &moss_voice::settings::BuiltinModels,
        colab: Option<&(moss_voice::colab::BuiltinColab, String)>,
    ) -> Result<Option<ResolvedVoiceLlm>, CenterError> {
        if let Some((c, c_key)) = colab {
            let colab_fallback = self
                .resolve_non_colab_voice_llm_for_models(models)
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
                url: c.url.clone(),
                api_key: c_key.clone(),
                model: c.llm_model.clone(),
                diag_label: format!("LLM:colab/{}", c.llm_model),
                display_label: format!("Colab {}", c.llm_model),
                is_loopback: false,
                fallback: colab_fallback,
            }));
        }
        self.resolve_non_colab_voice_llm_for_models(models)
    }

    pub(super) fn resolve_voice_llm(
        &self,
        settings: &moss_voice::VoiceSettings,
        colab: Option<&(moss_voice::colab::BuiltinColab, String)>,
    ) -> Result<Option<ResolvedVoiceLlm>, CenterError> {
        self.resolve_voice_llm_for_models(&settings.builtin_models, colab)
    }

    /// 解析云端语音识别提供方（仅在未启用已安装本地 ASR 时调用）。
    /// 返回 `(provider, streaming_asr, diag_label, display_label, model_tag)`。
    pub(super) fn resolve_cloud_voice_asr_for_models(
        &self,
        models: &moss_voice::settings::BuiltinModels,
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
                let diag_label = format!("ASR:{}", target.model_id);
                let display_label =
                    format!("{} {}", target.outbound.provider_name, target.model_id);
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
                        Ok(Some((
                            doubao,
                            Some(streaming),
                            diag_label,
                            display_label,
                            target.model_id,
                        )))
                    }
                    ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
                        let asr = Arc::new(
                            OpenAiAsr::new(
                                &target.outbound.effective_url,
                                api_key,
                                &target.model_id,
                                Some("zh"),
                            )
                            .map_err(invalid)?
                            .with_hotwords(hotwords),
                        );
                        Ok(Some((
                            asr,
                            None,
                            diag_label,
                            display_label,
                            target.model_id,
                        )))
                    }
                    ProviderProtocolFamily::OpenRouter
                    | ProviderProtocolFamily::TypeSafe
                    | ProviderProtocolFamily::DashScope
                    | ProviderProtocolFamily::GeminiNative
                    | ProviderProtocolFamily::EdgeTts
                    | ProviderProtocolFamily::GptSovits => Err(CenterError::new(
                        "builtin_models_invalid",
                        400,
                        format!(
                            "语音识别槽位不支持协议 {}",
                            target.outbound.protocol.as_str()
                        ),
                    )),
                }
            }
            SlotResolution::UseLegacyStandalone => {
                let Some(cloud) = &models.asr else {
                    return Ok(None);
                };
                let (asr, streaming, diag_label) =
                    self.build_cloud_asr_provider(cloud, hotwords)?;
                let display = if cloud.kind == ProviderKind::Doubao {
                    format!("豆包 {}", cloud.model)
                } else {
                    format!("云端 {}", cloud.model)
                };
                Ok(Some((
                    asr,
                    streaming,
                    diag_label,
                    display,
                    cloud.model.clone(),
                )))
            }
        }
    }

    pub(super) fn resolve_cloud_voice_asr(
        &self,
        settings: &moss_voice::VoiceSettings,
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
        self.resolve_cloud_voice_asr_for_models(&settings.builtin_models, hotwords)
    }

    /// 解析云端语音合成提供方（仅在 Colab / 受管克隆 / 本地 TTS 均未激活时调用）；支持横评覆盖语速。
    pub(super) fn resolve_cloud_voice_tts_for_models_with_speed(
        &self,
        models: &moss_voice::settings::BuiltinModels,
        speed_override: Option<f32>,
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
                let model_tag = registry_tts_model_tag(protocol, &target.model_id, &voice);
                let diag_label = format!("TTS:{model_tag}");
                let display_label = if protocol == ProviderProtocolFamily::EdgeTts {
                    format!("{} {voice}", target.outbound.provider_name)
                } else {
                    format!("{} {}", target.outbound.provider_name, target.model_id)
                };
                let bench_label = format!(
                    "云端合成（{} / {}）",
                    target.outbound.provider_name, target.model_id
                );
                let (tts, streaming): (Arc<dyn Tts>, bool) = match protocol {
                    ProviderProtocolFamily::DashScope => (
                        Arc::new(
                            DashscopeTts::new(
                                &target.outbound.effective_url,
                                api_key,
                                &target.model_id,
                                &voice,
                                speed,
                            )
                            .map_err(invalid)?,
                        ),
                        true,
                    ),
                    ProviderProtocolFamily::DoubaoWs => (
                        Arc::new(
                            DoubaoTts::new(
                                &target.outbound.effective_url,
                                api_key,
                                &target.model_id,
                                &voice,
                                speed,
                            )
                            .map_err(invalid)?,
                        ),
                        true,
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
                        (
                            Arc::new(
                                GptSovitsTts::new(
                                    &target.outbound.effective_url,
                                    api_key,
                                    &target.model_id,
                                    &voice,
                                    prompt_text,
                                    speed,
                                )
                                .map_err(invalid)?,
                            ),
                            true,
                        )
                    }
                    ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
                        (
                            Arc::new(
                                OpenAiTts::new(
                                    &target.outbound.effective_url,
                                    api_key,
                                    &target.model_id,
                                    &voice,
                                    speed,
                                )
                                .map_err(invalid)?,
                            ),
                            false,
                        )
                    }
                    ProviderProtocolFamily::OpenRouter
                    | ProviderProtocolFamily::TypeSafe
                    | ProviderProtocolFamily::GeminiNative => {
                        return Err(CenterError::new(
                            "builtin_models_invalid",
                            400,
                            format!("语音合成槽位不支持协议 {}", protocol.as_str()),
                        ));
                    }
                };
                Ok(Some(ResolvedCloudVoiceTts {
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
            SlotResolution::UseLegacyStandalone => {
                let Some(cloud) = &models.tts else {
                    return Ok(None);
                };
                let effective_speed = speed_override.unwrap_or(cloud.speed).clamp(0.5, 2.0);
                let mut effective_cloud = cloud.clone();
                effective_cloud.speed = effective_speed;
                let (tts, streaming, diag_label) =
                    self.build_cloud_tts_provider(&effective_cloud)?;
                let model_tag = Self::cloud_tts_model_tag(&effective_cloud);
                let provider_slug = match effective_cloud.kind {
                    ProviderKind::Doubao => "doubao",
                    ProviderKind::Dashscope => "dashscope",
                    ProviderKind::Edge => "edge",
                    ProviderKind::GptSovits => "gpt_sovits",
                    ProviderKind::Openai => "openai",
                }
                .to_owned();
                let display_label = match effective_cloud.kind {
                    ProviderKind::Doubao => format!("豆包 {}", effective_cloud.model),
                    ProviderKind::Dashscope => format!("千问 {}", effective_cloud.model),
                    ProviderKind::Edge => format!("微软 Edge {}", effective_cloud.voice),
                    ProviderKind::GptSovits => format!("自建克隆 {}", effective_cloud.model),
                    ProviderKind::Openai => format!("云端 {}", effective_cloud.model),
                };
                let bench_label =
                    format!("云端合成（{provider_slug} / {}）", effective_cloud.model);
                Ok(Some(ResolvedCloudVoiceTts {
                    tts,
                    streaming,
                    diag_label,
                    display_label,
                    model_tag,
                    bench_label,
                    voice: effective_cloud.voice,
                    speed: effective_speed,
                }))
            }
        }
    }

    /// 解析云端语音合成提供方（仅在 Colab / 受管克隆 / 本地 TTS 均未激活时调用）。
    /// 返回 `(provider, streaming_tts, diag_label, display_label, model_tag)`。
    pub(super) fn resolve_cloud_voice_tts_for_models(
        &self,
        models: &moss_voice::settings::BuiltinModels,
    ) -> Result<Option<(Arc<dyn Tts>, bool, String, String, String)>, CenterError> {
        self.resolve_cloud_voice_tts_for_models_with_speed(models, None)
            .map(|opt| {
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

    pub(super) fn resolve_cloud_voice_tts(
        &self,
        settings: &moss_voice::VoiceSettings,
    ) -> Result<Option<(Arc<dyn Tts>, bool, String, String, String)>, CenterError> {
        self.resolve_cloud_voice_tts_for_models(&settings.builtin_models)
    }

    pub(super) fn resolve_cloud_voice_tts_with_speed(
        &self,
        settings: &moss_voice::VoiceSettings,
        speed_override: Option<f32>,
    ) -> Result<Option<ResolvedCloudVoiceTts>, CenterError> {
        self.resolve_cloud_voice_tts_for_models_with_speed(&settings.builtin_models, speed_override)
    }

    /// 解析云端 Jev 粗筛配置（仅当未启用本地 OneJev / Laya 时调用）。
    pub(super) fn resolve_cloud_voice_jev(&self) -> Result<ResolvedCloudJev, CenterError> {
        let forbid_ports = self.registry_forbid_ports();
        let resolution = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            resolve_slot_for_outbound(&db, ModelSlotKind::VoiceJev, &forbid_ports, |p, m, _| {
                slot_effective_url(ModelSlotKind::VoiceJev, p.protocol, &p.base_url, m)
            })
            .map_err(map_registry_err)?
        };
        match resolution {
            SlotResolution::UseLegacyStandalone => Ok(ResolvedCloudJev::Legacy),
            SlotResolution::UseRegistry(target) => {
                let expected_provider_id = target.outbound.provider_id.clone();
                let expected_scope = target.outbound.binding_scope.clone();
                let allow_anonymous_loopback = target.outbound.protocol
                    == ProviderProtocolFamily::LocalGateway
                    && target.outbound.is_loopback();
                let endpoint = target.outbound.effective_url.clone();
                let model = target.model_id.clone();
                let db = self.host.db.clone();
                let api_service = self.host.api_service.clone();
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
                            if live.outbound.provider_id == expected_provider_id
                                && live.outbound.binding_scope == expected_scope =>
                        {
                            Some(live.outbound.api_key().unwrap_or_default().to_owned())
                        }
                        _ => None,
                    }
                });
                Ok(ResolvedCloudJev::Registry {
                    endpoint,
                    model,
                    allow_anonymous_loopback,
                    secret_reader,
                })
            }
        }
    }

    /// 读取云端视觉专用槽与对话大模型槽的有效端点（供 `DesktopVisionFactory`、`vision_status`、`vision_save` 与 `vision_test_draft` 共享）。
    /// 返回三态 `(dedicated_cloud_vision, dialog_llm)`：任一槽位在统一账本中停用/删键/范围失配/损坏时返回
    /// `VisionSlotEndpoint::RegistryInvalid`，确保 Auto / Dedicated / DialogLlm 全路径 fail-closed，绝不静默回退到旧配置或对话模型。
    pub(super) fn resolve_vision_registry_and_legacy_endpoints(
        host: &laser_host::HostApplication,
        settings: &moss_voice::settings::VoiceSettings,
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
                    is_registry: true,
                })
            }
            Ok(SlotResolution::UseLegacyStandalone) => {
                let setting = &settings.builtin_vision;
                let active_vis = setting.active_profile.as_deref();
                let vkey = match active_vis {
                    Some(pid) => {
                        super::settings::vision_profile_secret_locked(&db, pid, active_vis)
                            .ok()
                            .flatten()
                    }
                    None => db.get_secret("voice.vision.main").ok().flatten(),
                }
                .filter(|k| !k.trim().is_empty());
                if !setting.model.trim().is_empty()
                    && vkey.is_some()
                    && moss_voice_providers::vision::endpoint(&setting.url).is_ok()
                {
                    VisionSlotEndpoint::Ready(ResolvedVisionEndpoint {
                        url: setting.url.clone(),
                        model: setting.model.clone(),
                        api_key: vkey,
                        is_loopback: reqwest::Url::parse(&setting.url)
                            .ok()
                            .and_then(|u| {
                                u.host_str().map(moss_ai_protocol::ssrf::is_loopback_host)
                            })
                            .unwrap_or(false),
                        origin_kind: "legacy:vision".into(),
                        binding_scope: "legacy".into(),
                        key_revision: 0,
                        is_registry: false,
                    })
                } else {
                    VisionSlotEndpoint::Unbound
                }
            }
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
                    is_registry: true,
                })
            }
            Ok(SlotResolution::UseLegacyStandalone) => {
                let active_llm = settings.builtin_models.active_id(Section::Llm);
                let lkey = match active_llm {
                    Some(pid) => {
                        super::settings::profile_secret_locked(&db, Section::Llm, pid, active_llm)
                            .ok()
                            .flatten()
                    }
                    None => db.get_secret("voice.llm.main").ok().flatten(),
                }
                .filter(|k| !k.trim().is_empty());
                match settings.builtin_models.llm.as_ref().filter(|llm| {
                    llm.kind.is_openai()
                        && !llm.model.trim().is_empty()
                        && moss_voice_providers::vision::endpoint(&llm.url).is_ok()
                        && lkey.is_some()
                }) {
                    Some(llm) => VisionSlotEndpoint::Ready(ResolvedVisionEndpoint {
                        url: llm.url.clone(),
                        model: llm.model.clone(),
                        api_key: lkey,
                        is_loopback: reqwest::Url::parse(&llm.url)
                            .ok()
                            .and_then(|u| {
                                u.host_str().map(moss_ai_protocol::ssrf::is_loopback_host)
                            })
                            .unwrap_or(false),
                        origin_kind: format!("legacy:{:?}", llm.kind),
                        binding_scope: "legacy".into(),
                        key_revision: 0,
                        is_registry: false,
                    }),
                    None => VisionSlotEndpoint::Unbound,
                }
            }
            Err(err) => VisionSlotEndpoint::RegistryInvalid {
                reason: err.user_message(),
            },
        };

        (vision_endpoint, dialog_endpoint)
    }

    /// 按统一账本优先 + 本地/Colab 优先判断单个语音分区是否就绪（`status` 与 `chat_ready` 共用）。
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
                if colab_active
                    || local.managed_clone_prepared(self.models.root())
                    || (local.tts && self.models.path_if_installed(&local.tts_model).is_some())
                {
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
            Ok(SlotBindingInspection::Uninitialized)
            | Ok(SlotBindingInspection::LegacyStandalone { .. }) => {
                settings.builtin_section_ready_in(section, &self.models, colab_key_configured)
            }
            Err(_) => false,
        }
    }

    /// 导出只读的 5 槽统一账本绑定摘要（绝不含任何明文密钥），供语音中心状态与视觉状态卡片展示。
    pub(super) fn inspect_voice_registry_bindings(&self) -> Value {
        let Ok(db) = self.host.db.lock() else {
            return json!({});
        };
        let mut out = serde_json::Map::new();
        for slot in [
            ModelSlotKind::VoiceLlm,
            ModelSlotKind::VoiceVision,
            ModelSlotKind::VoiceTts,
            ModelSlotKind::VoiceAsr,
            ModelSlotKind::VoiceJev,
        ] {
            out.insert(
                slot.as_str().to_owned(),
                Self::inspect_one_slot_json(&db, slot),
            );
        }
        Value::Object(out)
    }

    pub(super) fn inspect_single_voice_slot_json(&self, slot: ModelSlotKind) -> Value {
        let Ok(db) = self.host.db.lock() else {
            return json!({ "binding_mode": "legacy_standalone" });
        };
        Self::inspect_one_slot_json(&db, slot)
    }

    fn inspect_one_slot_json(db: &laser_runtime::RuntimeDb, slot: ModelSlotKind) -> Value {
        match inspect_slot_binding(db, slot) {
            Ok(SlotBindingInspection::Uninitialized)
            | Ok(SlotBindingInspection::LegacyStandalone { .. }) => json!({
                "binding_mode": "legacy_standalone",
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
    pub(super) fn registry_slot_model_tag(&self, slot: ModelSlotKind) -> Option<Option<String>> {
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
                Some(ready.then(|| {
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
                }))
            }
            Ok(SlotBindingInspection::Uninitialized)
            | Ok(SlotBindingInspection::LegacyStandalone { .. }) => None,
            Err(_) => Some(None),
        }
    }

    /// 读取云端回退 TTS 语速时兼容 `voice_tts` 统一账本 `extras.speed`。
    pub(super) fn effective_cloud_tts_speed_from_registry(&self) -> Option<f32> {
        let db = self.host.db.lock().ok()?;
        match inspect_slot_binding(&db, ModelSlotKind::VoiceTts) {
            Ok(SlotBindingInspection::RegistryRef { extras, .. }) => extras.speed,
            _ => None,
        }
    }

    pub(super) fn effective_fallback_tts_speed_with_registry(
        &self,
        settings: &moss_voice::VoiceSettings,
        colab: Option<&moss_voice::colab::BuiltinColab>,
    ) -> f32 {
        if colab.is_none()
            && !settings.builtin_local.tts
            && let Some(speed) = self.effective_cloud_tts_speed_from_registry()
        {
            return if speed.is_finite() {
                speed.clamp(0.5, 2.0)
            } else {
                1.0
            };
        }
        super::conversation::effective_fallback_tts_speed(
            &settings.builtin_models,
            &settings.builtin_local,
            colab,
        )
    }

    /// 供 `classify_settings_change` / `effective_tts_backend` / `tts_bench` 判定语音槽账本绑定状态：
    /// - `Some(true)`：已绑定统一账本且有效；
    /// - `Some(false)`：已绑定统一账本但失效，或账本损坏/数据库锁异常；
    /// - `None`：未初始化或显式使用旧独立配置。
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
            Ok(SlotBindingInspection::Uninitialized)
            | Ok(SlotBindingInspection::LegacyStandalone { .. }) => None,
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
                    Ok(SlotResolution::UseLegacyStandalone) => (true, None, None, None, None),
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
                Ok(SlotBindingInspection::Uninitialized) => VoiceSlotFingerprint {
                    binding_mode: "uninitialized",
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
                Ok(SlotBindingInspection::LegacyStandalone { .. }) => VoiceSlotFingerprint {
                    binding_mode: "legacy_standalone",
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

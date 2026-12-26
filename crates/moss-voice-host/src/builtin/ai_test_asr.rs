//! 本机 AI 调试入口：云端 / 网关语音识别对比接口 `POST /debug/v1/asr/transcribe`。
//!
//! 边界与安全门禁：
//! - 只测云端 / 网关识别；本地识别由测评脚本直连 `moss-voice-local` 执行，不经本接口；
//! - 统一经 `VerifiedDebugBytes` 与 `DebugTestSession` 公共入口执行令牌代次核对、单飞互斥、
//!   激光任务与真实对话互斥、取消通道登记与 24 小时 100 次原子配额预扣；
//! - 关闭各层自动重试，流式协议单次送完且不走失败二次重发或备用模型，保证每次调用至多 1 次外发；
//! - 预扣前与外发前紧贴复核令牌代次、账本修订号与完整目标（供应商、模型、协议、地址、密钥），
//!   任一变更立即返 409 `config_changed` 且 0 外发；
//! - 热词、采样率（16 kHz）与语言参数与真实对话同口径，差异如实写入返回说明。

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use laser_runtime::provider_registry::{
    ProviderRegistryError, SlotBindingInspection, SlotResolution, inspect_slot_binding,
    read_registry_snapshot, resolve_slot_for_outbound, verify_provider_outbound_target,
};
use moss_ai_protocol::catalog::resolve_slot_effective_url;
use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily};
use moss_voice_providers::{Asr, ProviderError};
use moss_voice_server::debug_api::DebugAuthGrant;
use serde::Deserialize;
use serde_json::{Value, json};

use super::ai_test::{
    CancelOnDrop, DebugApiReject, HostAiTestState, VerifiedDebugBytes,
    sanitize_debug_provider_name, scrub_and_truncate_debug_text, slot_may_bill_and_reserve,
};
use super::chain_test::decode_wav_base64_to_pcm_16k;
use super::registry_bridge::{CloudAsrClient, build_cloud_voice_asr_client};
use super::slot_probe::provider_error_to_category;
use super::*;

const DEBUG_ASR_MAX_AUDIO_SECS: usize = 30;
const DEBUG_ASR_MIN_SAMPLES_16K: usize = 1_600;
const DEBUG_ASR_CALL_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DebugAsrTranscribeRequest {
    audio_wav_base64: String,
    #[serde(default)]
    accept_cost: bool,
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default)]
    model_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct ResolvedDebugAsrTarget {
    registry_revision: u64,
    provider_id: String,
    provider_name: String,
    model_id: String,
    protocol: ProviderProtocolFamily,
    effective_url: String,
    api_key: String,
    source: &'static str,
    may_bill: &'static str,
    reserve: u32,
}

fn asr_source_for(protocol: ProviderProtocolFamily, is_loopback: bool) -> &'static str {
    if protocol == ProviderProtocolFamily::LocalGateway || is_loopback {
        "local_gateway"
    } else {
        "cloud"
    }
}

fn asr_language_for(protocol: ProviderProtocolFamily) -> &'static str {
    match protocol {
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => "zh",
        ProviderProtocolFamily::Deepgram => "zh-CN",
        ProviderProtocolFamily::AssemblyAi => "zh",
        ProviderProtocolFamily::DoubaoWs => "bigmodel",
        _ => "unknown",
    }
}

fn is_streaming_asr_protocol(protocol: ProviderProtocolFamily) -> bool {
    matches!(
        protocol,
        ProviderProtocolFamily::DoubaoWs
            | ProviderProtocolFamily::Deepgram
            | ProviderProtocolFamily::AssemblyAi
    )
}

fn scrub_asr_error_message(err: &ProviderError, api_key: &str) -> String {
    let mut raw = err.message.clone();
    if let Some(detail) = err.detail.as_deref()
        && !detail.trim().is_empty()
    {
        raw.push('（');
        raw.push_str(detail.trim());
        raw.push('）');
    }
    if !api_key.is_empty() {
        raw = raw.replace(api_key, "***");
    }
    scrub_and_truncate_debug_text(&raw, 240)
}

fn map_asr_registry_err(err: ProviderRegistryError) -> DebugApiReject {
    let status = err.status_code();
    let code: &'static str = match err.error_code() {
        "registry_corrupted" => "registry_corrupted",
        "provider_not_found" => "model_not_found",
        _ => "slot_unavailable",
    };
    DebugApiReject::new(
        status,
        code,
        scrub_and_truncate_debug_text(&err.user_message(), 200),
        "请在 MOSS 桌面端「AI 中心」检查语音识别供应商配置、密钥与地址。",
        false,
    )
}

async fn wait_for_cancel_signal(mut cancel_rx: tokio::sync::watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

pub(super) async fn post_asr_transcribe(
    State(state): State<HostAiTestState>,
    verified: VerifiedDebugBytes,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: DebugAsrTranscribeRequest = match serde_json::from_slice(&verified.bytes) {
        Ok(parsed) => parsed,
        Err(err) => {
            return DebugApiReject::new(
                400,
                "invalid_request",
                format!("请求体 JSON 不合法或包含未知字段：{err}"),
                "请仅传入 {audio_wav_base64, accept_cost, provider_id?, model_id?}。",
                false,
            )
            .into_response();
        }
    };
    let explicit_target = match (req.provider_id, req.model_id) {
        (None, None) => None,
        (Some(pid), Some(mid)) => {
            let pid = pid.trim().to_owned();
            let mid = mid.trim().to_owned();
            if pid.is_empty() || mid.is_empty() {
                return DebugApiReject::new(
                    400,
                    "invalid_request",
                    "provider_id 与 model_id 均不能为空字符串",
                    "请同时提供非空的 provider_id 与 model_id，或两者都不传以使用当前 voice_asr 绑定。",
                    false,
                )
                .into_response();
            }
            Some((pid, mid))
        }
        _ => {
            return DebugApiReject::new(
                400,
                "invalid_request",
                "provider_id 与 model_id 必须同时提供或同时省略",
                "可先调用 GET /debug/v1/ai/models?slot=voice_asr 查看可用的 provider_id 与 model_id。",
                false,
            )
            .into_response();
        }
    };
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _cancel_on_drop = CancelOnDrop(cancel_tx.clone());
    let audio_b64 = req.audio_wav_base64;
    let accept_cost = req.accept_cost;

    match tokio::task::spawn_blocking(move || {
        builtin.execute_debug_asr_transcribe(
            verified.auth,
            &audio_b64,
            accept_cost,
            explicit_target,
            cancel_tx,
            cancel_rx,
        )
    })
    .await
    {
        Ok(Ok(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(Err(reject)) => reject.into_response(),
        Err(_) => DebugApiReject::new(
            500,
            "asr_transcribe_aborted",
            "云端语音识别调试任务异常中断",
            "请重试。",
            true,
        )
        .into_response(),
    }
}

impl BuiltinVoice {
    #[cfg(test)]
    fn fire_asr_debug_stage_hook(&self, stage: &'static str) {
        let cb = self
            .on_asr_debug_stage_for_test
            .lock()
            .ok()
            .and_then(|g| g.clone());
        if let Some(cb) = cb {
            cb(stage);
        }
    }

    /// 供 `GET /debug/v1/manifest` 汇报云端语音识别对比接口状态（只读、零发网）。
    pub(super) fn build_asr_debug_manifest_entry(&self) -> Value {
        let (available, may_bill, reserve, unavailable_reason, next_step) = {
            match self.inspect_voice_slot_binding(ModelSlotKind::VoiceAsr) {
                Ok(SlotBindingInspection::RegistryRef {
                    valid: true,
                    protocol,
                    base_url,
                    ..
                }) => {
                    let (bill, resv) =
                        slot_may_bill_and_reserve(ModelSlotKind::VoiceAsr, protocol, &base_url);
                    (true, bill, resv.max(1), None, None)
                }
                Ok(SlotBindingInspection::RegistryRef {
                    valid: false,
                    reason,
                    ..
                }) => (
                    false,
                    "unknown",
                    1u32,
                    Some(scrub_and_truncate_debug_text(
                        reason.as_deref().unwrap_or("云端语音识别槽当前不可用"),
                        200,
                    )),
                    Some("请在 MOSS 桌面端「AI 中心」检查语音识别供应商状态与密钥。".to_owned()),
                ),
                Ok(SlotBindingInspection::Unbound { .. }) => (
                    false,
                    "unknown",
                    1u32,
                    Some("尚未配置云端语音识别槽位（voice_asr 未绑定）".to_owned()),
                    Some(
                        "请在 MOSS 桌面端「AI 中心」为语音识别槽绑定云端或网关模型，或传入已登记的 provider_id 与 model_id。"
                            .to_owned(),
                    ),
                ),
                Err(err) => (
                    false,
                    "unknown",
                    1u32,
                    Some(scrub_and_truncate_debug_text(&err.message, 200)),
                    Some("请在 MOSS 桌面端「AI 中心」修复供应商账本配置。".to_owned()),
                ),
            }
        };
        json!({
            "id": "voice.asr.cloud",
            "domain": "voice",
            "method": "POST",
            "path": "/debug/v1/asr/transcribe",
            "risk": "safe",
            "may_bill": may_bill,
            "reserve": reserve,
            "available": available,
            "unavailable_reason": unavailable_reason,
            "next_step": next_step,
        })
    }

    /// 按当前统一账本解析并校验云端/网关语音识别目标（锁定账本修订号与真实密钥/地址，绝不读旧设置）。
    fn resolve_debug_asr_target(
        &self,
        explicit_target: Option<&(String, String)>,
    ) -> Result<ResolvedDebugAsrTarget, DebugApiReject> {
        let db = self.host.db.lock().map_err(|_| {
            DebugApiReject::new(
                500,
                "db_lock_failed",
                "运行时数据库锁失败",
                "请重试。",
                true,
            )
        })?;
        let forbid_ports = self.host.api_service.forbid_loopback_ports();

        if let Some((req_pid, req_mid)) = explicit_target {
            let (rev, candidates) =
                Self::collect_slot_candidate_models(&db, ModelSlotKind::VoiceAsr)?;
            let matched = candidates
                .into_iter()
                .find(|c| c.provider_id == *req_pid && c.model_id == *req_mid)
                .ok_or_else(|| {
                    DebugApiReject::new(
                        404,
                        "model_not_found",
                        format!(
                            "语音识别槽（voice_asr）候选列表中找不到供应商 {req_pid} 的模型 {req_mid}"
                        ),
                        "可调用 GET /debug/v1/ai/models?slot=voice_asr 查看已登记的可用模型。",
                        false,
                    )
                })?;
            let eff_url = resolve_slot_effective_url(
                ModelSlotKind::VoiceAsr,
                matched.protocol,
                &matched.base_url,
                &matched.model_id,
            )
            .map_err(|msg| {
                DebugApiReject::new(
                    400,
                    "invalid_request",
                    scrub_and_truncate_debug_text(&msg, 200),
                    "请检查供应商基础地址与识别模型名称。",
                    false,
                )
            })?;
            let outbound = verify_provider_outbound_target(
                &db,
                &matched.provider_id,
                &eff_url,
                &forbid_ports,
                true,
            )
            .map_err(map_asr_registry_err)?;
            let source = asr_source_for(outbound.protocol, outbound.is_loopback());
            let (may_bill, reserve) = slot_may_bill_and_reserve(
                ModelSlotKind::VoiceAsr,
                outbound.protocol,
                &matched.base_url,
            );
            return Ok(ResolvedDebugAsrTarget {
                registry_revision: rev,
                provider_id: outbound.provider_id.clone(),
                provider_name: sanitize_debug_provider_name(
                    &outbound.provider_name,
                    &outbound.provider_id,
                ),
                model_id: matched.model_id,
                protocol: outbound.protocol,
                effective_url: outbound.effective_url.clone(),
                api_key: outbound.api_key().unwrap_or_default().to_owned(),
                source,
                may_bill,
                reserve: reserve.max(1),
            });
        }

        let snapshot = read_registry_snapshot(&db).map_err(|err| {
            DebugApiReject::new(
                503,
                "registry_corrupted",
                scrub_and_truncate_debug_text(&err.user_message(), 200),
                "请在 MOSS 桌面端「AI 中心」修复供应商账本。",
                false,
            )
        })?;
        let rev = snapshot.registry_revision;
        match inspect_slot_binding(&db, ModelSlotKind::VoiceAsr) {
            Ok(SlotBindingInspection::Unbound { .. }) => {
                return Err(DebugApiReject::new(
                    409,
                    "slot_unbound",
                    "云端语音识别槽（voice_asr）尚未绑定模型；本地识别请由测评脚本直连本地模型执行",
                    "请在 MOSS 桌面端「AI 中心」为语音识别槽绑定云端或网关模型，或同时传入已登记的 provider_id 与 model_id。",
                    false,
                ));
            }
            Ok(SlotBindingInspection::RegistryRef {
                valid: false,
                reason,
                ..
            }) => {
                return Err(DebugApiReject::new(
                    409,
                    "slot_unavailable",
                    scrub_and_truncate_debug_text(
                        reason.as_deref().unwrap_or("云端语音识别槽当前不可用"),
                        200,
                    ),
                    "请在 MOSS 桌面端「AI 中心」检查语音识别供应商状态与密钥。",
                    false,
                ));
            }
            Ok(SlotBindingInspection::RegistryRef { valid: true, .. }) => {}
            Err(err) => {
                return Err(DebugApiReject::new(
                    503,
                    "registry_corrupted",
                    scrub_and_truncate_debug_text(&err.user_message(), 200),
                    "请在 MOSS 桌面端「AI 中心」修复供应商账本。",
                    false,
                ));
            }
        }

        let resolution =
            resolve_slot_for_outbound(&db, ModelSlotKind::VoiceAsr, &forbid_ports, |p, m, _| {
                resolve_slot_effective_url(ModelSlotKind::VoiceAsr, p.protocol, &p.base_url, m)
                    .map_err(ProviderRegistryError::InvalidInput)
            })
            .map_err(map_asr_registry_err)?;
        let SlotResolution::UseRegistry(target) = resolution else {
            return Err(DebugApiReject::new(
                409,
                "slot_unbound",
                "云端语音识别槽（voice_asr）尚未绑定模型",
                "请在 MOSS 桌面端「AI 中心」为语音识别槽绑定云端或网关模型。",
                false,
            ));
        };
        let source = asr_source_for(target.outbound.protocol, target.outbound.is_loopback());
        let (may_bill, reserve) = slot_may_bill_and_reserve(
            ModelSlotKind::VoiceAsr,
            target.outbound.protocol,
            &target.outbound.effective_url,
        );
        Ok(ResolvedDebugAsrTarget {
            registry_revision: rev,
            provider_id: target.outbound.provider_id.clone(),
            provider_name: sanitize_debug_provider_name(
                &target.outbound.provider_name,
                &target.outbound.provider_id,
            ),
            model_id: target.model_id,
            protocol: target.outbound.protocol,
            effective_url: target.outbound.effective_url.clone(),
            api_key: target.outbound.api_key().unwrap_or_default().to_owned(),
            source,
            may_bill,
            reserve: reserve.max(1),
        })
    }

    fn verify_asr_target_unchanged(
        &self,
        expected: &ResolvedDebugAsrTarget,
        explicit_target: Option<&(String, String)>,
    ) -> Result<(), DebugApiReject> {
        let current = match self.resolve_debug_asr_target(explicit_target) {
            Ok(target) => target,
            Err(_) => {
                return Err(DebugApiReject::new(
                    409,
                    "config_changed",
                    "云端语音识别绑定或供应商状态已变更，已中止本次请求（未发出上游请求）",
                    "请重新发起识别请求以按最新配置核验。",
                    true,
                ));
            }
        };
        if current != *expected {
            return Err(DebugApiReject::new(
                409,
                "config_changed",
                "云端语音识别账本版本、绑定目标或凭据已变更，已中止本次请求（未发出上游请求）",
                "请重新发起识别请求以按最新配置核验。",
                true,
            ));
        }
        Ok(())
    }

    fn execute_debug_asr_transcribe(
        self: &Arc<Self>,
        auth: DebugAuthGrant,
        audio_b64: &str,
        accept_cost: bool,
        explicit_target: Option<(String, String)>,
        cancel_tx: tokio::sync::watch::Sender<bool>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Value, DebugApiReject> {
        // 1. 纯本地 WAV 校验与 16 kHz 重采样（不抢锁、不预扣、不发网）
        let (pcm_16k, input_sample_rate) = decode_wav_base64_to_pcm_16k(
            audio_b64,
            DEBUG_ASR_MAX_AUDIO_SECS,
            DEBUG_ASR_MIN_SAMPLES_16K,
            false,
        )
        .map_err(|err| {
            DebugApiReject::new(
                400,
                "invalid_audio",
                scrub_and_truncate_debug_text(&err.message, 200),
                "请传入合法的 PCM WAV Base64（时长 0.1~30 秒）。",
                false,
            )
        })?;

        // 2. 公共会话入口：核对令牌代次 -> 单飞锁 -> 激光/真实对话互斥 -> 登记同代取消通道
        let session = self.begin_debug_test_session_with_cancel(auth, cancel_tx, cancel_rx)?;

        // 3. 在锁内解析目标并锁定账本修订号与完整凭据快照（不先估价后加锁）
        let target = self.resolve_debug_asr_target(explicit_target.as_ref())?;
        if target.may_bill != "no" && !accept_cost {
            return Err(DebugApiReject::new(
                403,
                "cost_not_accepted",
                format!(
                    "云端语音识别（{} / {}，may_bill={}，本次预扣 {} 次）可能产生上游费用，未传 accept_cost: true，已拒绝发网",
                    target.provider_name, target.model_id, target.may_bill, target.reserve
                ),
                "征得用户同意后传入 accept_cost: true 重新运行。",
                false,
            ));
        }

        // 4. 在预扣前完成热词读取与禁重试客户端构造，避免预扣与外发之间插入耗时步骤
        let settings = self.settings();
        let hotwords = self.hotwords(&settings.builtin_local);
        let client = build_cloud_voice_asr_client(
            target.protocol,
            &target.effective_url,
            &target.api_key,
            &target.model_id,
            &hotwords,
            true,
        )
        .map_err(|err| {
            DebugApiReject::new(
                err.status,
                "slot_unavailable",
                scrub_and_truncate_debug_text(&err.message, 200),
                "请检查云端语音识别供应商协议、地址与密钥配置。",
                false,
            )
        })?;

        // 5. 预扣前紧贴复核：令牌代次 -> 取消 -> 账本版本与目标一致
        #[cfg(test)]
        self.fire_asr_debug_stage_hook("before_reserve");
        session.verify_active()?;
        if *session.cancel_rx().borrow() {
            return Err(DebugApiReject::new(
                409,
                "test_cancelled",
                "云端语音识别请求已取消（未预扣配额、未发出上游请求）",
                "确认调试开关仍开启后重试。",
                false,
            ));
        }
        self.verify_asr_target_unchanged(&target, explicit_target.as_ref())?;

        // 6. 原子预扣配额（落盘成功才允许继续；预扣不退）
        let quota_after = session.reserve_quota(target.reserve)?;

        // 7. 外发前紧贴复核：令牌代次 -> 取消 -> 账本版本与完整目标（零耗时步骤在它与发网之间）
        #[cfg(test)]
        self.fire_asr_debug_stage_hook("before_outbound");
        session.verify_active()?;
        if *session.cancel_rx().borrow() {
            return Err(DebugApiReject::new(
                409,
                "test_cancelled",
                "云端语音识别请求已取消（未发出上游请求）",
                "确认调试开关仍开启后重试。",
                false,
            ));
        }
        self.verify_asr_target_unchanged(&target, explicit_target.as_ref())?;

        // 8. 单次外发（禁用重试，流式不走失败二次重发或备用；支持关开关/断连即时取消）
        let started = Instant::now();
        let cancel_rx = session.cancel_rx();
        enum AsrCallControl {
            Ready(Result<(Option<u16>, String), ProviderError>),
            Cancelled,
            TimedOut,
        }
        let call_result = crate::block_on(async {
            if *cancel_rx.borrow() {
                return AsrCallControl::Cancelled;
            }
            let fut = async {
                match &client {
                    CloudAsrClient::OpenAi(c) => c
                        .transcribe_with_status(&pcm_16k, 16_000)
                        .await
                        .map(|(status, text)| (Some(status), text)),
                    CloudAsrClient::Doubao(c) => c
                        .transcribe(&pcm_16k, 16_000)
                        .await
                        .map(|text| (None, text)),
                    CloudAsrClient::Deepgram(c) => c
                        .transcribe(&pcm_16k, 16_000)
                        .await
                        .map(|text| (None, text)),
                    CloudAsrClient::AssemblyAi(c) => c
                        .transcribe(&pcm_16k, 16_000)
                        .await
                        .map(|text| (None, text)),
                }
            };
            tokio::select! {
                biased;
                _ = wait_for_cancel_signal(cancel_rx) => AsrCallControl::Cancelled,
                timed = tokio::time::timeout(DEBUG_ASR_CALL_TIMEOUT, fut) => match timed {
                    Ok(res) => AsrCallControl::Ready(res),
                    Err(_) => AsrCallControl::TimedOut,
                },
            }
        });
        let elapsed_ms = started.elapsed().as_millis() as u64;

        let resampled = input_sample_rate != 16_000;
        let language = asr_language_for(target.protocol);
        let mut notes = vec![
            "返回模型原始识别文字，未套用真实对话的同音纠偏与命令词抗噪融合，便于与本地模型同口径对比字错率。"
                .to_owned(),
        ];
        if is_streaming_asr_protocol(target.protocol) {
            notes.push(
                "流式识别协议已离线一次送完整段音频且失败不触发二次整段重发，确保每次调用最多消耗 1 次配额（真实对话边说边传、流式失败会回退重发一次）。"
                    .to_owned(),
            );
        } else {
            notes.push(
                "已关闭底层 HTTP 自动重试且不走备用，确保每次调用最多发出 1 次上游请求。"
                    .to_owned(),
            );
        }
        if resampled {
            notes.push(format!(
                "输入音频原采样率为 {input_sample_rate} Hz，已按真实对话口径重采样至 16000 Hz。"
            ));
        }
        if target.source == "local_gateway" {
            notes.push(
                "经本机网关转发，无法确认实际识别模型是否在本机运行（网关可能转云计费）。"
                    .to_owned(),
            );
        }
        let parity = json!({
            "sample_rate": 16_000,
            "input_sample_rate": input_sample_rate,
            "resampled": resampled,
            "language": language,
            "hotwords_count": hotwords.len(),
            "raw_transcript_without_postprocess": true,
            "single_attempt_no_retry": true,
        });

        match call_result {
            AsrCallControl::Cancelled => {
                session.verify_active()?;
                Err(DebugApiReject::new(
                    409,
                    "test_cancelled",
                    "云端语音识别请求已被取消（客户端断开或测试中止）",
                    "如需继续请确认调试开关开启后重试。",
                    false,
                ))
            }
            AsrCallControl::TimedOut => Ok(json!({
                "ok": false,
                "text": "",
                "elapsed_ms": elapsed_ms,
                "provider_id": target.provider_id,
                "provider_name": target.provider_name,
                "model_id": target.model_id,
                "protocol": target.protocol.as_str(),
                "source": target.source,
                "http_status": Value::Null,
                "parity": parity,
                "notes": notes,
                "error": {
                    "code": "asr_timeout",
                    "category": "timeout",
                    "message": format!("云端语音识别超过 {} 秒未返回结果", DEBUG_ASR_CALL_TIMEOUT.as_secs()),
                },
                "quota": quota_after,
            })),
            AsrCallControl::Ready(Ok((http_status, raw_text))) => {
                let text = raw_text.trim().to_owned();
                if text.is_empty() {
                    return Ok(json!({
                        "ok": false,
                        "text": "",
                        "elapsed_ms": elapsed_ms,
                        "provider_id": target.provider_id,
                        "provider_name": target.provider_name,
                        "model_id": target.model_id,
                        "protocol": target.protocol.as_str(),
                        "source": target.source,
                        "http_status": http_status,
                        "parity": parity,
                        "notes": notes,
                        "error": {
                            "code": "empty_transcript",
                            "category": "application",
                            "message": "云端语音识别返回空文字（空文字不算成功）",
                        },
                        "quota": quota_after,
                    }));
                }
                Ok(json!({
                    "ok": true,
                    "text": text,
                    "elapsed_ms": elapsed_ms,
                    "provider_id": target.provider_id,
                    "provider_name": target.provider_name,
                    "model_id": target.model_id,
                    "protocol": target.protocol.as_str(),
                    "source": target.source,
                    "http_status": http_status,
                    "parity": parity,
                    "notes": notes,
                    "error": Value::Null,
                    "quota": quota_after,
                }))
            }
            AsrCallControl::Ready(Err(err)) => {
                let http_status = err.upstream_error.as_ref().and_then(|u| u.raw_status);
                let category = provider_error_to_category(&err);
                let message = scrub_asr_error_message(&err, &target.api_key);
                Ok(json!({
                    "ok": false,
                    "text": "",
                    "elapsed_ms": elapsed_ms,
                    "provider_id": target.provider_id,
                    "provider_name": target.provider_name,
                    "model_id": target.model_id,
                    "protocol": target.protocol.as_str(),
                    "source": target.source,
                    "http_status": http_status,
                    "parity": parity,
                    "notes": notes,
                    "error": {
                        "code": "asr_failed",
                        "category": category.as_str(),
                        "message": message,
                    },
                    "quota": quota_after,
                }))
            }
        }
    }
}

#[cfg(test)]
#[path = "ai_test_asr_tests.rs"]
mod tests;

// AI 自主测试统计与归因诊断模块：
// - 复用 `scripts/voice-bench/bench-common.mjs` 的 `percentile`；
// - 统计：始终写 n；n<5 仅给 min/median/max；n≥20 才给 P95；cold 单列不丢弃；备用合成单独归组；
// - 不编造指标与模型名：first_token_ms/headers_ms/first_reasoning_ms/first_audio_ms/prepare_ms 各自独立；未知模型写“未知”；
// - 归因只看实证：prepare_ms 为 null 不判未归因；single_pass_chain_fail 要求同 provider_id+model_id；仅凭 headers_ms 写“对方或网络，无法再细分”。

import { percentile } from "../voice-bench/bench-common.mjs";

export const JEV_TIMEOUT_THRESHOLD_MS = 750;
export const UNATTRIBUTED_MIN_MS = 500;
export const UNATTRIBUTED_MIN_RATIO = 0.25;
export const SLOW_FIRST_TOKEN_MS = 1500;
export const SLOW_FIRST_TOKEN_SHARE = 0.7;

export const SLOT_LABELS = Object.freeze({
  draw_image: "画板生图 / 改图",
  draw_text: "画板文本与微调",
  laser_feedback: "激光反馈分析",
  voice_llm: "语音对话模型",
  voice_vision: "语音视觉模型",
  voice_tts: "语音合成 TTS",
  voice_asr: "语音识别 ASR",
  voice_jev: "语音前置筛选",
  voice_vad: "拾音判停",
  voice_chain: "语音整链总计",
  camera_capture: "摄像头拍照与识图",
  voice_speaker: "声纹识别校验",
  voice_memory: "长期记忆隔离校验",
});

export const MODE_LABELS = Object.freeze({
  single: "单项",
  batch: "批量",
  chain: "整链",
  account: "账号检查",
  script: "脚本",
});

export const slotLabel = (slot) => (slot ? SLOT_LABELS[slot] || String(slot) : "");
export const modeLabel = (mode) => (mode ? MODE_LABELS[mode] || String(mode) : "");
export const numOrNull = (v) => (typeof v === "number" && Number.isFinite(v) ? v : null);

/**
 * 经逐个对照后端调试路由源码（moss-voice-host::builtin::{ai_test,chain_test,ai_test_senses,ai_test_asr,tts_bench,tts_bench_fish}
 * 与 moss-voice-server::debug_api）确认只可能发生在发起任何上游请求之前的 HTTP 4xx 拒绝码。
 * 注意：test_cancelled、config_changed、camera_view_revoked、debug_disabled、unauthorized、audio_too_large 等在外发后也可能返回，绝不列入。
 */
export const PRE_OUTBOUND_DEBUG_REJECT_CODES = Object.freeze(new Set([
  // 回环 / Host / Origin 入口中间件（进入路由前拦截）
  "loopback_only",
  "host_not_allowed",
  "origin_not_allowed",
  // 费用确认、全局单飞、激光/语音活动、显存冲突与旧版配额门禁（外发前拦截）
  "cost_not_accepted",
  "test_busy",
  "laser_job_active",
  "voice_turn_active",
  "vram_conflict",
  "quota_exhausted",
  // 请求体与参数校验（外发前拦截）
  "invalid_request",
  "invalid_input",
  "invalid_slot",
  "invalid_audio",
  "invalid_model_id",
  "invalid_text",
  "invalid_speed",
  "invalid_format",
  "invalid_fish_latency",
  "invalid_tts_override",
  // 槽位 / 供应商 / Colab / 云端 TTS 未绑定或不可用（外发前拦截）
  "model_not_found",
  "slot_unbound",
  "slot_unavailable",
  "colab_unavailable",
  "cloud_tts_requires_explicit_model",
  "cloud_tts_unconfigured",
  "cloud_tts_invalid",
  "builtin_models_invalid",
  "provider_not_found",
  "provider_disabled",
  "missing_api_key",
  "slot_binding_scope_mismatch",
  "effective_url_scope_mismatch",
  "secret_binding_scope_mismatch",
  "self_loopback_port_forbidden",
  "unknown_tts_model",
  "fallback_tts_unavailable",
  // 视觉未配置与摄像头未就绪 / 未开启看照片开关（仅抓拍与外发前拦截；途中关开关返回 camera_view_revoked，绝不列入）
  "vision_disabled",
  "vision_unsupported",
  "vision_unconfigured",
  "camera_view_consent_required",
  "camera_usb_disabled",
  "camera_not_configured",
  "camera_unsupported_platform",
  "camera_permission_not_determined",
  "camera_permission_denied",
  "camera_builtin_forbidden",
  "camera_device_not_found",
  "camera_lan_disabled",
  "camera_lan_not_ready",
  "camera_unavailable",
  "camera_busy",
]));

/**
 * 判断非 200 调试响应是否确定发生在任何上游外发之前（计 0 次）。
 * 其余 4xx、5xx、超时与断连一律返回 false，调用方须按本次最多次数计入 upper_bound。
 */
export function isPreOutboundDebugReject(httpStatus, errorCode) {
  if (!Number.isInteger(httpStatus) || httpStatus < 400 || httpStatus >= 500) return false;
  if (typeof errorCode !== "string" || !errorCode) return false;
  return PRE_OUTBOUND_DEBUG_REJECT_CODES.has(errorCode);
}

export function resolveStepIdentity(step) {
  const isFallback = Boolean(step?.key === "tts" && step?.fallback);
  const providerId = step?.provider_id ? String(step.provider_id) : (step?.source ? String(step.source) : "未知");
  const providerName = step?.provider_name
    ? String(step.provider_name)
    : step?.provider_id
      ? String(step.provider_id)
      : step?.source === "local"
        ? "本机"
        : step?.source === "colab"
          ? "Colab"
          : step?.source === "local_gateway"
            ? "本机网关"
            : "未知";
  const modelId = step?.model_id ? String(step.model_id) : "未知";
  return { isFallback, providerId, providerName, modelId };
}

/** 计算有效耗时（ms）统计；不填 0，不估算。 */
export function computeLatencyStats(rawValues) {
  const nums = rawValues.filter((v) => typeof v === "number" && Number.isFinite(v) && v >= 0).sort((a, b) => a - b);
  const n = nums.length;
  if (n === 0) {
    return { n: 0, min_ms: null, median_ms: null, max_ms: null, p90_ms: null, p95_ms: null, p95_note: "无有效耗时样本", stats_note: "有效耗时样本数为 0" };
  }
  const base = { n, min_ms: nums[0], median_ms: percentile(nums, 50), max_ms: nums[n - 1] };
  if (n < 5) {
    return { ...base, p90_ms: null, p95_ms: null, p95_note: `样本不足（n=${n}，需 n≥20 才计算 P95）`, stats_note: `n=${n}（<5），仅报告中位数 / 最小 / 最大` };
  }
  if (n < 20) {
    return { ...base, p90_ms: percentile(nums, 90), p95_ms: null, p95_note: `样本不足（n=${n}，需 n≥20 才计算 P95）`, stats_note: `n=${n}（<20），P95 样本不足` };
  }
  return { ...base, p90_ms: percentile(nums, 90), p95_ms: percentile(nums, 95), p95_note: null, stats_note: null };
}

export function expandMetricItems(samples) {
  const items = [];
  for (const s of samples) {
    if (!s || s.status === "not_tested") continue;
    const voided = Boolean(s.voided);
    if (s.mode === "chain" && Array.isArray(s.steps)) {
      const srcLabel = s.input_source === "recording" ? "真人录音" : s.input_source === "synthesized" ? "合成声音" : "未知";
      items.push({
        group_key: `chain_total::${s.input_source || "未知"}`,
        label: `语音整链总计（${srcLabel}）`,
        test_id: s.test_id, slot: "voice_chain", mode: "chain",
        provider_id: "chain", provider_name: "整链", model_id: s.input_source || "未知",
        fallback: false, cold: Boolean(s.cold), ok: Boolean(s.ok && !voided), voided,
        elapsed_ms: voided ? null : numOrNull(s.elapsed_ms),
        first_token_ms: null,
        headers_ms: null,
        first_reasoning_ms: null,
        first_audio_ms: voided ? null : numOrNull(s.first_audio_ms),
        prepare_ms: voided ? null : numOrNull(s.prepare_ms),
        evidence: s.evidence,
      });
      for (const step of s.steps) {
        if (!step || step.status === "not_run") continue;
        const slot = `voice_${step.key}`;
        const { isFallback, providerId, providerName, modelId } = resolveStepIdentity(step);
        items.push({
          group_key: `${slot}::${isFallback ? "fallback" : "primary"}::${providerId}::${modelId}::chain`,
          label: `${slotLabel(slot)}${isFallback ? " [备用合成]" : ""} · ${providerName} / ${modelId}`,
          test_id: s.test_id, slot, mode: "chain",
          provider_id: providerId, provider_name: providerName, model_id: modelId,
          fallback: isFallback, cold: Boolean(s.cold), ok: step.status === "passed" && !voided, voided,
          elapsed_ms: voided ? null : numOrNull(step.elapsed_ms),
          first_token_ms: voided ? null : numOrNull(step.first_token_ms),
          headers_ms: null, first_reasoning_ms: null, first_audio_ms: null, prepare_ms: null,
          evidence: step.source === "local" || step.source === "local_gateway" ? "local_real" : s.evidence,
        });
      }
      continue;
    }

    const slot = s.slot || s.test_id;
    const isFallback = Boolean(s.fallback);
    const providerId = s.provider_id || s.domain || "未知";
    const providerName = s.provider_name || providerId;
    const modelId = s.model_id || (s.mode === "script" ? s.test_id : "未知");
    items.push({
      group_key: `${slot}::${isFallback ? "fallback" : "primary"}::${providerId}::${modelId}::${s.mode || "single"}`,
      label: `${slotLabel(slot) || s.test_id}${isFallback ? " [备用合成]" : ""} · ${providerName} / ${modelId}`,
      test_id: s.test_id, slot, mode: s.mode || "single",
      provider_id: providerId, provider_name: providerName, model_id: modelId,
      fallback: isFallback, cold: Boolean(s.cold), ok: Boolean(s.ok && !voided), voided,
      elapsed_ms: voided ? null : numOrNull(s.elapsed_ms),
      first_token_ms: voided ? null : numOrNull(s.first_token_ms),
      headers_ms: voided ? null : numOrNull(s.headers_ms ?? s.stages?.headers_ms),
      first_reasoning_ms: voided ? null : numOrNull(s.first_reasoning_ms ?? s.stages?.first_reasoning_ms),
      first_audio_ms: null, prepare_ms: null,
      evidence: s.evidence,
    });
  }
  return items;
}

export function summarizeSampleGroups(samples) {
  const byKey = new Map();
  for (const item of expandMetricItems(samples)) {
    if (!byKey.has(item.group_key)) {
      const { cold: _c, ok: _o, voided: _v, elapsed_ms: _e, first_token_ms: _ft, headers_ms: _h, first_reasoning_ms: _fr, first_audio_ms: _fa, prepare_ms: _p, ...meta } = item;
      byKey.set(item.group_key, { ...meta, entries: [] });
    }
    byKey.get(item.group_key).entries.push(item);
  }
  return [...byKey.values()].map(({ entries, ...meta }) => {
    const valid = entries.filter((e) => !e.voided);
    const okEntries = valid.filter((e) => e.ok);
    const cold = entries.find((e) => e.cold) || null;
    return {
      ...meta,
      n: valid.length,
      ok_count: okEntries.length,
      failed_count: valid.length - okEntries.length,
      voided_count: entries.length - valid.length,
      cold_sample: cold
        ? {
            ok: cold.ok, voided: cold.voided, elapsed_ms: cold.elapsed_ms,
            first_token_ms: cold.first_token_ms, headers_ms: cold.headers_ms,
            first_reasoning_ms: cold.first_reasoning_ms, first_audio_ms: cold.first_audio_ms, prepare_ms: cold.prepare_ms,
          }
        : null,
      all: computeLatencyStats(okEntries.map((e) => e.elapsed_ms)),
      warm: computeLatencyStats(okEntries.filter((e) => !e.cold).map((e) => e.elapsed_ms)),
    };
  });
}

export function diagnoseSamples(samples, context = {}) {
  const findings = [];
  const seen = new Set();
  const push = (item) => {
    const sig = `${item.owner}|${item.target}|${item.code || item.summary}`;
    if (!seen.has(sig)) {
      seen.add(sig);
      findings.push(item);
    }
  };

  // 单测通仅在 slot + provider_id + model_id 三者都具备且完全一致时才参与“单测通而整链失败”对比
  const passedSingleKeys = new Set(context.passedSingleKeys || []);
  const callsPerTarget = new Map();
  for (const s of samples) {
    if (!s || s.status === "not_tested") continue;
    if ((s.mode === "single" || s.mode === "account") && s.ok && !s.voided && s.slot && s.provider_id && s.model_id) {
      passedSingleKeys.add(`${s.slot}::${s.provider_id}::${s.model_id}`);
    }
    const key = `${s.provider_id || ""}/${s.model_id || ""}`;
    callsPerTarget.set(key, (callsPerTarget.get(key) || 0) + 1);
  }
  const suspectedLocalBurst = Boolean(context.suspectedLocalBurst) || Number(context.concurrency ?? 1) > 1;

  for (const s of samples) {
    if (!s || s.status === "not_tested") continue;

    if (s.voided) {
      const vTarget = s.slot ? `${s.slot}(${s.provider_name || s.provider_id || "未知"}/${s.model_id || "未知"})` : s.test_id;
      if (s.error?.code === "contract_mismatch") {
        push({
          owner: "moss", label: "MOSS", code: "contract_mismatch", target: vTarget,
          summary: `后端响应不符合契约：${s.error.message || "字段校验失败"}`,
          evidence: ["voided=true", "error_code=contract_mismatch", ...(s.error.message ? [s.error.message] : [])],
          next_step: "检查 MOSS 后端调试接口返回字段与身份一致性（不归咎模型供应商）。",
        });
      } else {
        push({
          owner: "indeterminate", label: "无法区分", code: "mid_run_disconnect", target: vTarget,
          summary: "请求中途断开，该条样本已作废；仅凭断连无法区分本机网络/代理与上游故障",
          evidence: ["voided=true", `error=${s.error?.message || s.error?.code || "connection dropped"}`],
          next_step: "检查本机网络与代理稳定性后重测。",
        });
      }
      continue;
    }

    if (s.mode === "chain" && Array.isArray(s.steps)) {
      const executed = s.steps.filter((st) => st && st.status !== "not_run");
      const stepSumMs = executed.reduce((acc, st) => acc + (numOrNull(st.elapsed_ms) ?? 0), 0);
      const prepareMs = numOrNull(s.prepare_ms);
      const totalMs = numOrNull(s.elapsed_ms);

      // 未归因耗时须先减去 prepare_ms；prepare_ms 为 null 时不得得出“未归因 -> MOSS”
      if (totalMs !== null && totalMs > 0 && prepareMs !== null) {
        const unattributedMs = Math.round(totalMs - prepareMs - stepSumMs);
        const ratio = unattributedMs / totalMs;
        if (unattributedMs >= UNATTRIBUTED_MIN_MS && ratio >= UNATTRIBUTED_MIN_RATIO) {
          push({
            owner: "moss", label: "MOSS", code: "unattributed_chain_overhead", target: "ai.chain",
            summary: `整链扣除准备耗时与各步骤后存在较大未归因耗时（${unattributedMs} ms，占总耗时 ${(ratio * 100).toFixed(1)}%）`,
            evidence: [`total_ms=${totalMs} ms`, `prepare_ms=${prepareMs} ms`, `steps_sum_ms=${Math.round(stepSumMs)} ms`, `unattributed_ms=${unattributedMs} ms`],
            next_step: "检查 MOSS 整链调度、音频编解码、本地队列或锁等待耗时。",
          });
        }
      }

      for (const st of executed) {
        const stepSlot = `voice_${st.key}`;
        const stepTarget = `${stepSlot}(${st.provider_name || st.provider_id || st.source || "未知"}/${st.model_id || "未知"})`;

        if (st.key === "tts" && st.fallback === true) {
          push({
            owner: "third_party", label: "主合成降级", code: "tts_fallback_substituted", target: stepTarget,
            summary: "主合成未通过，由备用合成顶替（该样本不算主链通过）",
            evidence: [`step=tts`, `fallback=true`, ...(st.category ? [`category=${st.category}`] : [])],
            next_step: "查看主 TTS 失败原因（鉴权/超时/网络）并单独测 voice_tts 槽位。",
          });
        }

        if (st.key === "jev" && typeof st.elapsed_ms === "number" && st.elapsed_ms > JEV_TIMEOUT_THRESHOLD_MS) {
          push({
            owner: "moss_setting", label: "MOSS 设置", code: "jev_exceeds_750ms", target: stepTarget,
            summary: `整链粗筛（jev）耗时 ${Math.round(st.elapsed_ms)} ms 超过 ${JEV_TIMEOUT_THRESHOLD_MS} ms 时限（真实对话会自动放行，不中断回答）`,
            evidence: [`step=jev`, `elapsed_ms=${st.elapsed_ms} ms > ${JEV_TIMEOUT_THRESHOLD_MS} ms`, `status=${st.status}`],
            next_step: "检查 Jev 槽位所选模型/节点距离；真实对话超 750 ms 会自动放行进入主模型。",
          });
        }

        if (st.status === "failed" && st.provider_id && st.model_id && passedSingleKeys.has(`${stepSlot}::${st.provider_id}::${st.model_id}`)) {
          push({
            owner: "moss", label: "MOSS", code: "single_pass_chain_fail", target: stepTarget,
            summary: `同一模型（${st.provider_id}/${st.model_id}）单测通过但整链该步骤失败，指向 MOSS 整链装配或参数传递问题`,
            evidence: [`单槽位 ${stepSlot} (${st.provider_id}/${st.model_id}) 本轮通过`, `整链步骤 ${st.key} 失败（category=${st.category || "unknown"}）`],
            next_step: "对比单模型测试与整链对该槽位的请求体、音频格式与超时设置。",
          });
        }

        if (st.source === "cloud" && typeof st.first_token_ms === "number" && st.first_token_ms >= SLOW_FIRST_TOKEN_MS && totalMs !== null && prepareMs !== null) {
          const localOverhead = Math.max(0, totalMs - prepareMs - stepSumMs);
          if (localOverhead < UNATTRIBUTED_MIN_MS) {
            push({
              owner: "third_party", label: "第三方", code: "chain_cloud_slow_first_token", target: stepTarget,
              summary: `云端步骤 ${st.key} 首字等待 ${Math.round(st.first_token_ms)} ms 偏慢，而本机未归因开销仅 ${Math.round(localOverhead)} ms`,
              evidence: [`step=${st.key} source=cloud`, `first_token_ms=${st.first_token_ms} ms`, `unattributed_ms=${Math.round(localOverhead)} ms`],
              next_step: "耗时主要在第三方云端生成，报告说明即可，不为第三方慢改架构。",
            });
          }
        }

        if (st.status === "failed") {
          classifyErrorCategory({
            target: stepTarget, httpStatus: null, category: st.category || "unknown",
            errorCode: null, errorMessage: null, elapsedMs: st.elapsed_ms,
            suspectedLocalBurst, callsToTarget: callsPerTarget.get(`${st.provider_id || ""}/${st.model_id || ""}`) || 1, push,
          });
        }
      }
      continue;
    }

    const target = s.slot ? `${s.slot}(${s.provider_name || s.provider_id || "未知"}/${s.model_id || "未知"})` : s.test_id;

    // 首包 / 首思考归因：headers_ms 含网络与上游，不能写死“属第三方因素”
    const elapsedMs = numOrNull(s.elapsed_ms);
    const headersMs = numOrNull(s.headers_ms ?? s.stages?.headers_ms);
    const firstReasoningMs = numOrNull(s.first_reasoning_ms ?? s.stages?.first_reasoning_ms);
    if (s.ok && elapsedMs !== null && elapsedMs > 0) {
      if (firstReasoningMs !== null && headersMs !== null && headersMs < 500 && firstReasoningMs - headersMs >= SLOW_FIRST_TOKEN_MS) {
        const thinkingWait = Math.round(firstReasoningMs - headersMs);
        push({
          owner: "third_party", label: "第三方", code: "slow_reasoning_upstream", target,
          summary: `建连与响应头仅 ${Math.round(headersMs)} ms，上游思考/生成首段等待 ${thinkingWait} ms`,
          evidence: [`elapsed_ms=${elapsedMs} ms`, `headers_ms=${headersMs} ms`, `first_reasoning_ms=${firstReasoningMs} ms`],
          next_step: "响应头返回快而模型首段推理慢，耗时主要在第三方上游处理。",
        });
      } else if (headersMs !== null && headersMs >= SLOW_FIRST_TOKEN_MS && (headersMs / elapsedMs >= SLOW_FIRST_TOKEN_SHARE || elapsedMs - headersMs < 500)) {
        push({
          owner: "indeterminate", label: "对方或网络", code: "slow_headers_indeterminate", target,
          summary: `响应头等待 ${Math.round(headersMs)} ms（占总耗时 ${((headersMs / elapsedMs) * 100).toFixed(1)}%），仅凭 headers_ms 无法区分网络与对方处理耗时，结论：对方或网络，无法再细分`,
          evidence: [`elapsed_ms=${elapsedMs} ms`, `headers_ms=${headersMs} ms`, `first_reasoning_ms=${firstReasoningMs ?? "null"}`],
          next_step: "如需细分网络与对方处理，请对比直连探测或过程记录分段耗时。",
        });
      }
    }

    if (!s.ok) {
      classifyErrorCategory({
        target, httpStatus: s.http_status ?? null, category: s.error?.category || s.category || "unknown",
        errorCode: s.error?.code || null, errorMessage: s.error?.message || null, elapsedMs,
        suspectedLocalBurst, callsToTarget: callsPerTarget.get(`${s.provider_id || ""}/${s.model_id || ""}`) || 1, push,
      });
    }
  }
  return findings;
}

function classifyErrorCategory({ target, httpStatus, category, errorCode, errorMessage, elapsedMs, suspectedLocalBurst, callsToTarget, push }) {
  const cat = String(category || "unknown").toLowerCase();
  const codeStr = String(errorCode || "");
  const ev = [...(httpStatus !== null ? [`http_status=${httpStatus}`] : []), `category=${cat}`, ...(codeStr ? [`error_code=${codeStr}`] : [])];

  if (httpStatus === 401 || httpStatus === 403 || ["authentication", "authorization", "quota"].includes(cat) || /insufficient|balance|余额/i.test(`${codeStr} ${errorMessage || ""}`)) {
    push({ owner: "account_config", label: "账号配置", code: `account_${httpStatus || cat}`, target, summary: "鉴权失败、权限不足或账户余额/配额不足", evidence: ev, next_step: "请用户在 MOSS「AI 中心」检查该供应商 API Key、权限及余额。" });
    return;
  }
  if (httpStatus === 429 || cat === "rate_limit") {
    if (suspectedLocalBurst) {
      push({ owner: "moss", label: "MOSS", code: "rate_limit_local_excess", target, summary: "触发 429 限流，且检测到本侧并发或短窗多发请求", evidence: [...ev, `本轮同目标请求数=${callsToTarget}`], next_step: "排查 MOSS 是否存在重复发包或并发过高。" });
    } else {
      push({ owner: "pending", label: "待定", code: "rate_limit_pending", target, summary: "收到 429 限流；本次串行单并发测试未发现本侧多发，需确认是否另有会话共用账号或上游限流", evidence: [...ev, `本次并发=1，向该目标发送 ${callsToTarget} 次`], next_step: "确认无其他会话共用同密钥后，结合过程记录复核。" });
    }
    return;
  }
  if ((typeof httpStatus === "number" && httpStatus >= 500 && httpStatus < 600) || cat === "server") {
    push({ owner: "third_party", label: "第三方", code: `upstream_5xx_${httpStatus || "server"}`, target, summary: `上游返回服务端错误（${httpStatus ?? "5xx"}）`, evidence: ev, next_step: "属于第三方服务端故障，等待对方恢复或切换模型。" });
    return;
  }
  if (cat === "content_filtered") {
    push({ owner: "third_party", label: "第三方", code: "content_filtered", target, summary: "请求被上游内容审核策略拦截", evidence: ev, next_step: "检查测试提示词或切换上游供应商。" });
    return;
  }
  if (httpStatus === 400 || httpStatus === 422 || cat === "invalid_request" || cat === "application") {
    push({ owner: "moss", label: "MOSS", code: `moss_request_${httpStatus || cat}`, target, summary: `上游拒绝请求格式或协议参数（${httpStatus ?? cat}），指向 MOSS 请求构造或协议适配问题`, evidence: ev, next_step: "检查 moss-ai-protocol 请求体字段、参数范围与响应解析。" });
    return;
  }
  if (cat === "setting") {
    push({ owner: "moss_setting", label: "MOSS 设置", code: "moss_setting", target, summary: "MOSS 本地槽位或服务设置不完整/不匹配", evidence: ev, next_step: "在 MOSS 桌面端检查对应槽位绑定或服务设置。" });
    return;
  }
  push({
    owner: "indeterminate", label: "无法区分", code: `indeterminate_${cat}`, target,
    summary: "连接失败或请求超时且缺乏服务端状态码证据，无法区分本机网络/代理与第三方故障",
    evidence: [`http_status=${httpStatus ?? "null"}`, `category=${cat}`, `elapsed_ms=${elapsedMs ?? "null"}`, ...(codeStr ? [`error_code=${codeStr}`] : [])],
    next_step: "查看过程记录分段耗时或直连对方接口对照后再判定。",
  });
}

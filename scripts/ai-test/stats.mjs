// AI 自主测试统计与归因诊断模块：
// - 复用 `scripts/voice-bench/bench-common.mjs` 的 `percentile`，不重复实现分位数计算；
// - 统计规则：始终写 n；n < 5 只给中位数/最小/最大；n >= 20 才给 P95（否则 null 并附原因）；
//   首条冷启动标 cold 单列不丢弃；整链备用合成单独归组；
// - 归因规则：只按真实状态码、分段耗时、单测/整链对照与未归因差值输出结论，每条附依据，不猜。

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
});

export const MODE_LABELS = Object.freeze({
  single: "单项",
  batch: "批量",
  chain: "整链",
  account: "账号检查",
  script: "脚本",
});

export function slotLabel(slot) {
  if (!slot) return "";
  return SLOT_LABELS[slot] || String(slot);
}

export function modeLabel(mode) {
  if (!mode) return "";
  return MODE_LABELS[mode] || String(mode);
}

/** 计算一组有效耗时（毫秒）的统计量；不造 0、不估算。 */
export function computeLatencyStats(rawValues) {
  const nums = rawValues
    .filter((v) => typeof v === "number" && Number.isFinite(v) && v >= 0)
    .sort((a, b) => a - b);
  const n = nums.length;
  if (n === 0) {
    return {
      n: 0,
      min_ms: null,
      median_ms: null,
      max_ms: null,
      p90_ms: null,
      p95_ms: null,
      p95_note: "无有效耗时样本",
      stats_note: "有效耗时样本数为 0",
    };
  }
  const minMs = nums[0];
  const maxMs = nums[n - 1];
  const medianMs = percentile(nums, 50);
  if (n < 5) {
    return {
      n,
      min_ms: minMs,
      median_ms: medianMs,
      max_ms: maxMs,
      p90_ms: null,
      p95_ms: null,
      p95_note: `样本不足（n=${n}，需 n≥20 才计算 P95）`,
      stats_note: `n=${n}（<5），仅报告中位数 / 最小 / 最大`,
    };
  }
  if (n < 20) {
    return {
      n,
      min_ms: minMs,
      median_ms: medianMs,
      max_ms: maxMs,
      p90_ms: percentile(nums, 90),
      p95_ms: null,
      p95_note: `样本不足（n=${n}，需 n≥20 才计算 P95）`,
      stats_note: `n=${n}（<20），P95 样本不足`,
    };
  }
  return {
    n,
    min_ms: minMs,
    median_ms: medianMs,
    max_ms: maxMs,
    p90_ms: percentile(nums, 90),
    p95_ms: percentile(nums, 95),
    p95_note: null,
    stats_note: null,
  };
}

/**
 * 将样本（含单模型样本与整链展开后的分步样本）按分组统计：
 * - 首条（cold: true）单列保存，不丢弃；
 * - 备用合成（fallback: true）单独归组，不混入主合成统计。
 */
export function expandMetricItems(samples) {
  const items = [];
  for (const s of samples) {
    if (!s || s.status === "not_tested") continue;
    if (s.mode === "chain" && Array.isArray(s.steps)) {
      // 整链总耗时分组
      items.push({
        group_key: `chain_total::${s.input_source || "unknown"}`,
        label: `语音整链总计（${s.input_source === "recording" ? "真人录音" : s.input_source === "synthesized" ? "合成声音" : "未知音源"}）`,
        test_id: s.test_id,
        slot: "voice_chain",
        mode: "chain",
        provider_id: "chain",
        provider_name: "整链",
        model_id: s.input_source || "unknown",
        fallback: false,
        cold: Boolean(s.cold),
        ok: Boolean(s.ok && !s.voided),
        voided: Boolean(s.voided),
        elapsed_ms: s.voided ? null : s.elapsed_ms,
        first_token_ms: s.voided ? null : (s.first_audio_ms ?? null),
        evidence: s.evidence,
      });
      for (const step of s.steps) {
        if (!step || step.status === "not_run") continue;
        const slot = `voice_${step.key}`;
        const isFallback = Boolean(step.key === "tts" && step.fallback);
        const providerId = isFallback
          ? "local_fallback"
          : step.source === "local"
            ? "local"
            : step.source === "colab"
              ? "colab"
              : (step.provider_id || step.source || "unknown");
        const providerName = isFallback
          ? "本机（备用合成）"
          : step.source === "local"
            ? "本机"
            : step.source === "colab"
              ? "Colab"
              : (step.provider_name || providerId);
        const modelId = isFallback
          ? (step.model_id ? `备用合成:${step.model_id}` : "备用合成")
          : (step.model_id || (step.key === "vad" ? "energy" : "unknown"));
        items.push({
          group_key: `${slot}::${isFallback ? "fallback" : "primary"}::${providerId}::${modelId}::chain`,
          label: `${slotLabel(slot)}${isFallback ? " [备用合成]" : ""} · ${providerName} / ${modelId}`,
          test_id: s.test_id,
          slot,
          mode: "chain",
          provider_id: providerId,
          provider_name: providerName,
          model_id: modelId,
          fallback: isFallback,
          cold: Boolean(s.cold),
          ok: step.status === "passed" && !s.voided,
          voided: Boolean(s.voided),
          elapsed_ms: s.voided ? null : step.elapsed_ms,
          first_token_ms: s.voided ? null : (step.first_token_ms ?? null),
          evidence: step.source === "local" ? "local_real" : s.evidence,
        });
      }
      continue;
    }

    const slot = s.slot || s.test_id;
    const isFallback = Boolean(s.fallback);
    const providerId = s.provider_id || s.domain || "local";
    const providerName = s.provider_name || providerId;
    const modelId = s.model_id || s.test_id;
    items.push({
      group_key: `${slot}::${isFallback ? "fallback" : "primary"}::${providerId}::${modelId}::${s.mode || "single"}`,
      label: `${slotLabel(slot) || s.test_id}${isFallback ? " [备用合成]" : ""} · ${providerName} / ${modelId}`,
      test_id: s.test_id,
      slot,
      mode: s.mode || "single",
      provider_id: providerId,
      provider_name: providerName,
      model_id: modelId,
      fallback: isFallback,
      cold: Boolean(s.cold),
      ok: Boolean(s.ok && !s.voided),
      voided: Boolean(s.voided),
      elapsed_ms: s.voided ? null : s.elapsed_ms,
      first_token_ms: s.voided ? null : (s.first_token_ms ?? s.stages?.headers_ms ?? null),
      evidence: s.evidence,
    });
  }
  return items;
}

export function summarizeSampleGroups(samples) {
  const items = expandMetricItems(samples);
  const byKey = new Map();
  for (const item of items) {
    if (!byKey.has(item.group_key)) {
      byKey.set(item.group_key, {
        group_key: item.group_key,
        label: item.label,
        test_id: item.test_id,
        slot: item.slot,
        mode: item.mode,
        provider_id: item.provider_id,
        provider_name: item.provider_name,
        model_id: item.model_id,
        fallback: item.fallback,
        evidence: item.evidence,
        entries: [],
      });
    }
    byKey.get(item.group_key).entries.push(item);
  }

  const groups = [];
  for (const g of byKey.values()) {
    const validEntries = g.entries.filter((e) => !e.voided);
    const okEntries = validEntries.filter((e) => e.ok);
    const failedEntries = validEntries.filter((e) => !e.ok);
    const voidedCount = g.entries.filter((e) => e.voided).length;
    const coldEntry = g.entries.find((e) => e.cold) || null;
    const warmOkEntries = okEntries.filter((e) => !e.cold);

    const allLatency = computeLatencyStats(okEntries.map((e) => e.elapsed_ms));
    const warmLatency = computeLatencyStats(warmOkEntries.map((e) => e.elapsed_ms));

    groups.push({
      group_key: g.group_key,
      label: g.label,
      test_id: g.test_id,
      slot: g.slot,
      mode: g.mode,
      provider_id: g.provider_id,
      provider_name: g.provider_name,
      model_id: g.model_id,
      fallback: g.fallback,
      evidence: g.evidence,
      n: validEntries.length,
      ok_count: okEntries.length,
      failed_count: failedEntries.length,
      voided_count: voidedCount,
      cold_sample: coldEntry
        ? {
            ok: coldEntry.ok,
            voided: coldEntry.voided,
            elapsed_ms: coldEntry.elapsed_ms,
            first_token_ms: coldEntry.first_token_ms,
          }
        : null,
      all: allLatency,
      warm: warmLatency,
    });
  }
  return groups;
}

/**
 * 按规则归因（绝不猜）：
 * - 对方 5xx 或首字慢而本机耗时小 -> 第三方 (`third_party`)
 * - 429 -> 先查是否本侧多发，否则待定 (`moss` 或 `pending`)
 * - 401/403/余额 -> 账号配置 (`account_config`)
 * - 400/422、单测通而整链失败、未归因耗时偏大 -> MOSS (`moss`)
 * - 整链粗筛（jev）超 750 ms -> MOSS 设置 (`moss_setting`，注明真实对话会放行)
 * - 连不上 / 超时且证据不足 -> 无法区分 (`indeterminate`)
 */
export function diagnoseSamples(samples, context = {}) {
  const findings = [];
  const seen = new Set();
  const pushFinding = (item) => {
    const sig = `${item.owner}|${item.target}|${item.code || item.summary}`;
    if (seen.has(sig)) return;
    seen.add(sig);
    findings.push(item);
  };

  // 收集本轮中已通过的单槽位测试，用于判断“单测通而整链失败”
  const passedSingleSlots = new Set(context.passedSingleSlots || []);
  for (const s of samples) {
    if (s && (s.mode === "single" || s.mode === "account") && s.ok && !s.voided && s.slot) {
      passedSingleSlots.add(s.slot);
    }
  }

  // 统计同一 provider+model 在短窗内的实际发包次数，用于 429 判定
  const callsPerTarget = new Map();
  for (const s of samples) {
    if (!s || s.status === "not_tested") continue;
    const key = `${s.provider_id || ""}/${s.model_id || ""}`;
    callsPerTarget.set(key, (callsPerTarget.get(key) || 0) + 1);
  }
  const declaredConcurrency = Number(context.concurrency ?? 1);
  const suspectedLocalBurst = Boolean(context.suspectedLocalBurst) || declaredConcurrency > 1;

  for (const s of samples) {
    if (!s || s.status === "not_tested") continue;

    // 1. 整链样本专项分析
    if (s.mode === "chain" && Array.isArray(s.steps)) {
      const executedSteps = s.steps.filter((st) => st && st.status !== "not_run");
      const stepSumMs = executedSteps.reduce(
        (acc, st) => acc + (typeof st.elapsed_ms === "number" && Number.isFinite(st.elapsed_ms) ? st.elapsed_ms : 0),
        0,
      );

      // 未归因耗时偏大 -> MOSS
      if (typeof s.elapsed_ms === "number" && Number.isFinite(s.elapsed_ms) && s.elapsed_ms > 0) {
        const unattributedMs = Math.round(s.elapsed_ms - stepSumMs);
        const ratio = unattributedMs / s.elapsed_ms;
        if (unattributedMs >= UNATTRIBUTED_MIN_MS && ratio >= UNATTRIBUTED_MIN_RATIO) {
          pushFinding({
            owner: "moss",
            label: "MOSS",
            code: "unattributed_chain_overhead",
            target: "ai.chain",
            summary: `整链存在较大未归因耗时（${unattributedMs} ms，占总耗时 ${(ratio * 100).toFixed(1)}%）`,
            evidence: [
              `整链 total_ms=${s.elapsed_ms} ms`,
              `已执行步骤耗时之和=${Math.round(stepSumMs)} ms`,
              `未归因差值=${unattributedMs} ms（超过 ${UNATTRIBUTED_MIN_MS} ms 且占比 ≥ ${UNATTRIBUTED_MIN_RATIO * 100}%）`,
            ],
            next_step: "检查 MOSS 整链调度、音频编码/解码、本地队列或锁等待耗时。",
          });
        }
      }

      // 分步归因
      for (const st of executedSteps) {
        const stepSlot = `voice_${st.key}`;
        const stepTarget = `${stepSlot}(${st.provider_name || st.provider_id || st.source || "未知"}/${st.model_id || "未知"})`;

        // 整链粗筛（jev）超 750 ms -> MOSS 设置（真实对话会放行）
        if (st.key === "jev" && typeof st.elapsed_ms === "number" && st.elapsed_ms > JEV_TIMEOUT_THRESHOLD_MS) {
          pushFinding({
            owner: "moss_setting",
            label: "MOSS 设置",
            code: "jev_exceeds_750ms",
            target: stepTarget,
            summary: `整链粗筛（jev）耗时 ${Math.round(st.elapsed_ms)} ms 超过 ${JEV_TIMEOUT_THRESHOLD_MS} ms 时限（真实对话会自动放行，不中断回答）`,
            evidence: [
              `step=jev`,
              `elapsed_ms=${st.elapsed_ms} ms > ${JEV_TIMEOUT_THRESHOLD_MS} ms`,
              `status=${st.status}`,
              ...(st.category ? [`category=${st.category}`] : []),
            ],
            next_step: "可检查 Jev 槽位所选模型/节点距离，或在语音中心确认是否需要切换更低延迟的筛选模型；真实对话超时会自动放行给主模型。",
          });
        }

        // 单测通而整链失败 -> MOSS
        if (st.status === "failed" && passedSingleSlots.has(stepSlot)) {
          pushFinding({
            owner: "moss",
            label: "MOSS",
            code: "single_pass_chain_fail",
            target: stepTarget,
            summary: `${slotLabel(stepSlot)} 单模型测试通过，但整链该步骤失败，指向 MOSS 整链装配或参数传递问题`,
            evidence: [
              `单槽位 ${stepSlot} 本轮测试通过`,
              `整链步骤 ${st.key} 失败（category=${st.category || "unknown"}，elapsed_ms=${st.elapsed_ms ?? "null"}）`,
            ],
            next_step: "对比单模型测试与内置语音整链对该槽位的请求体、音频格式、超时与回退配置。",
          });
        }

        // 整链中云端步骤首字慢而本机开销小 -> 第三方
        if (
          st.source === "cloud" &&
          typeof st.first_token_ms === "number" &&
          st.first_token_ms >= SLOW_FIRST_TOKEN_MS &&
          typeof s.elapsed_ms === "number" &&
          s.elapsed_ms > 0
        ) {
          const localOverhead = Math.max(0, s.elapsed_ms - stepSumMs);
          if (localOverhead < UNATTRIBUTED_MIN_MS) {
            pushFinding({
              owner: "third_party",
              label: "第三方",
              code: "chain_cloud_slow_first_token",
              target: stepTarget,
              summary: `云端步骤 ${st.key} 首字/首包等待 ${Math.round(st.first_token_ms)} ms 偏慢，而本机未归因开销仅 ${Math.round(localOverhead)} ms`,
              evidence: [
                `step=${st.key} source=cloud`,
                `first_token_ms=${st.first_token_ms} ms`,
                `step_elapsed_ms=${st.elapsed_ms ?? "null"} ms`,
                `本机未归因开销=${Math.round(localOverhead)} ms`,
              ],
              next_step: "耗时主要在第三方云端响应，报告中说明即可，不为第三方慢改 MOSS 架构。",
            });
          }
        }

        if (st.status === "failed") {
          classifyErrorCategory({
            target: stepTarget,
            httpStatus: null,
            category: st.category || "unknown",
            errorCode: null,
            errorMessage: null,
            elapsedMs: st.elapsed_ms,
            suspectedLocalBurst,
            callsToTarget: callsPerTarget.get(`${st.provider_id || ""}/${st.model_id || ""}`) || 1,
            pushFinding,
          });
        }
      }
      continue;
    }

    // 2. 单模型样本分析
    const target = s.slot
      ? `${s.slot}(${s.provider_name || s.provider_id || "未知"}/${s.model_id || "未知"})`
      : s.test_id;

    if (s.voided) {
      pushFinding({
        owner: "indeterminate",
        label: "无法区分",
        code: "mid_run_disconnect",
        target,
        summary: "请求中途断开，该条样本已作废；仅凭断连无法区分本机网络/代理与上游故障",
        evidence: [
          `voided=true`,
          `error=${s.error?.message || s.error?.code || "connection dropped"}`,
        ],
        next_step: "检查本机网络与代理稳定性后重测，或与直连上游接口对比分段日志。",
      });
      continue;
    }

    // 首字慢而本机耗时小 -> 第三方（基于 stages.headers_ms / first_reasoning_ms）
    if (s.ok && s.stages && typeof s.elapsed_ms === "number" && s.elapsed_ms > 0) {
      const firstMs =
        typeof s.stages.first_reasoning_ms === "number"
          ? s.stages.first_reasoning_ms
          : typeof s.stages.headers_ms === "number"
            ? s.stages.headers_ms
            : null;
      if (firstMs !== null && firstMs >= SLOW_FIRST_TOKEN_MS) {
        const share = firstMs / s.elapsed_ms;
        const remainderMs = Math.max(0, s.elapsed_ms - firstMs);
        if (share >= SLOW_FIRST_TOKEN_SHARE || remainderMs < 500) {
          pushFinding({
            owner: "third_party",
            label: "第三方",
            code: "slow_first_token_upstream",
            target,
            summary: `上游首包/首字等待 ${Math.round(firstMs)} ms（占总耗时 ${(share * 100).toFixed(1)}%），非首字本机与后续耗时仅 ${Math.round(remainderMs)} ms`,
            evidence: [
              `elapsed_ms=${s.elapsed_ms} ms`,
              ...(typeof s.stages.headers_ms === "number" ? [`headers_ms=${s.stages.headers_ms} ms`] : []),
              ...(typeof s.stages.first_reasoning_ms === "number" ? [`first_reasoning_ms=${s.stages.first_reasoning_ms} ms`] : []),
              `其余耗时=${Math.round(remainderMs)} ms`,
            ],
            next_step: "首字等待主要由上游模型推理/排队引起，属第三方因素。",
          });
        }
      }
    }

    if (!s.ok) {
      classifyErrorCategory({
        target,
        httpStatus: s.http_status ?? null,
        category: s.error?.category || s.category || "unknown",
        errorCode: s.error?.code || null,
        errorMessage: s.error?.message || null,
        elapsedMs: s.elapsed_ms,
        suspectedLocalBurst,
        callsToTarget: callsPerTarget.get(`${s.provider_id || ""}/${s.model_id || ""}`) || 1,
        pushFinding,
      });
    }
  }

  return findings;
}

function classifyErrorCategory({
  target,
  httpStatus,
  category,
  errorCode,
  errorMessage,
  elapsedMs,
  suspectedLocalBurst,
  callsToTarget,
  pushFinding,
}) {
  const cat = String(category || "unknown").toLowerCase();
  const codeStr = String(errorCode || "");
  const msgStr = String(errorMessage || "");

  // 401 / 403 / 余额 -> 账号配置
  if (
    httpStatus === 401 ||
    httpStatus === 403 ||
    cat === "authentication" ||
    cat === "authorization" ||
    cat === "quota" ||
    /insufficient|balance|余额/i.test(`${codeStr} ${msgStr}`)
  ) {
    pushFinding({
      owner: "account_config",
      label: "账号配置",
      code: `account_${httpStatus || cat}`,
      target,
      summary: "鉴权失败、权限不足或账户余额/配额不足",
      evidence: [
        ...(httpStatus !== null ? [`http_status=${httpStatus}`] : []),
        `category=${cat}`,
        ...(codeStr ? [`error_code=${codeStr}`] : []),
      ],
      next_step: "请用户在 MOSS「AI 中心」检查该供应商 API Key、模型权限及账户余额。",
    });
    return;
  }

  // 429 -> 先查是否自己多发，否则待定
  if (httpStatus === 429 || cat === "rate_limit") {
    if (suspectedLocalBurst) {
      pushFinding({
        owner: "moss",
        label: "MOSS",
        code: "rate_limit_local_excess",
        target,
        summary: "触发 429 限流，且检测到本侧并发或短窗多发请求",
        evidence: [
          ...(httpStatus !== null ? [`http_status=${httpStatus}`] : []),
          `category=${cat}`,
          `本轮同目标请求数=${callsToTarget}，存在并发/重复发包线索`,
        ],
        next_step: "排查 MOSS 是否存在重复发包或并发过高问题。",
      });
    } else {
      pushFinding({
        owner: "pending",
        label: "待定",
        code: "rate_limit_pending",
        target,
        summary: "收到 429 限流；本次串行单并发测试未发现本侧多发，需进一步确认是否另有会话共用账号或上游自身限流",
        evidence: [
          ...(httpStatus !== null ? [`http_status=${httpStatus}`] : []),
          `category=${cat}`,
          `本次测试并发=1，向该目标共发送 ${callsToTarget} 次`,
        ],
        next_step: "先确认没有其他设备/会话共用同一密钥，再查看过程记录判断是否上游限流。",
      });
    }
    return;
  }

  // 对方 5xx -> 第三方
  if ((typeof httpStatus === "number" && httpStatus >= 500 && httpStatus < 600) || cat === "server") {
    pushFinding({
      owner: "third_party",
      label: "第三方",
      code: `upstream_5xx_${httpStatus || "server"}`,
      target,
      summary: `上游返回服务端错误（${httpStatus ?? "5xx"}）`,
      evidence: [
        ...(httpStatus !== null ? [`http_status=${httpStatus}`] : []),
        `category=${cat}`,
        ...(codeStr ? [`error_code=${codeStr}`] : []),
      ],
      next_step: "属于第三方服务端故障，等待对方恢复或改用其他供应商/模型。",
    });
    return;
  }

  // 内容审核拦截 -> 第三方
  if (cat === "content_filtered") {
    pushFinding({
      owner: "third_party",
      label: "第三方",
      code: "content_filtered",
      target,
      summary: "请求被上游内容审核策略拦截",
      evidence: [
        ...(httpStatus !== null ? [`http_status=${httpStatus}`] : []),
        `category=${cat}`,
      ],
      next_step: "检查测试提示词或切换上游供应商。",
    });
    return;
  }

  // 400 / 422 或协议应用错误 -> MOSS
  if (httpStatus === 400 || httpStatus === 422 || cat === "invalid_request" || cat === "application") {
    pushFinding({
      owner: "moss",
      label: "MOSS",
      code: `moss_request_${httpStatus || cat}`,
      target,
      summary: `上游拒绝请求格式或协议参数（${httpStatus ?? cat}），指向 MOSS 请求构造或协议适配问题`,
      evidence: [
        ...(httpStatus !== null ? [`http_status=${httpStatus}`] : []),
        `category=${cat}`,
        ...(codeStr ? [`error_code=${codeStr}`] : []),
      ],
      next_step: "检查 moss-ai-protocol 对该协议/模型的请求体字段、参数范围与响应解析逻辑。",
    });
    return;
  }

  // 配置/设置问题 -> MOSS 设置
  if (cat === "setting") {
    pushFinding({
      owner: "moss_setting",
      label: "MOSS 设置",
      code: "moss_setting",
      target,
      summary: "MOSS 本地槽位或服务设置不完整/不匹配",
      evidence: [
        `category=${cat}`,
        ...(codeStr ? [`error_code=${codeStr}`] : []),
      ],
      next_step: "在 MOSS 桌面端检查对应槽位绑定、模型能力标签或本地服务设置。",
    });
    return;
  }

  // 连不上 / 超时且证据不足 -> 无法区分
  pushFinding({
    owner: "indeterminate",
    label: "无法区分",
    code: `indeterminate_${cat}`,
    target,
    summary: "连接失败或请求超时且缺乏服务端状态码证据，无法区分本机网络/代理问题与第三方故障",
    evidence: [
      `http_status=${httpStatus ?? "null"}`,
      `category=${cat}`,
      `elapsed_ms=${elapsedMs ?? "null"}`,
      ...(codeStr ? [`error_code=${codeStr}`] : []),
    ],
    next_step: "可查看过程记录分段耗时，或用直连对方接口做一次对照，再判定归属。",
  });
}

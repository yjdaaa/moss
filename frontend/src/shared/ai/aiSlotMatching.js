// 槽位模型匹配、内置预设合并、分桶排序与槽位绑定副作用规划。
import {
  ASSEMBLYAI_BUILTIN_MODELS,
  DASHSCOPE_BUILTIN_IMAGE_MODELS,
  DASHSCOPE_BUILTIN_TTS_MODELS,
  DEEPGRAM_BUILTIN_ASR_MODELS,
  DEEPGRAM_BUILTIN_TTS_MODELS,
  DOUBAO_BUILTIN_ASR_MODELS,
  DOUBAO_BUILTIN_TTS_MODELS,
  EDGE_TTS_BUILTIN_MODELS,
  ELEVENLABS_BUILTIN_MODELS,
  FISH_AUDIO_BUILTIN_MODELS,
  GPT_SOVITS_BUILTIN_MODELS,
  OPENROUTER_BUILTIN_JEV_MODELS,
  TYPESAFE_BUILTIN_JEV_MODELS,
  allowedImageDialectsForProtocol,
  bindingScopeStale,
  isFallbackCloudEgress,
  selectProviderById,
  slotAllowsFallback,
  slotRequiredCapability,
} from "./aiProviderPresets.js";
import {
  effectiveModelCapabilities,
  inferModelMaker,
  isDedicatedAudioProtocolModel,
  isJevModelId,
} from "./aiModelCatalog.js";

function isDashscopeMultimodalTtsModelId(modelId) {
  const lower = String(modelId || "").trim().toLowerCase();
  if (!lower) return false;
  const slashIdx = lower.lastIndexOf("/");
  const base = slashIdx >= 0 ? lower.slice(slashIdx + 1) : lower;
  if (isDedicatedAudioProtocolModel(base)) return false;
  return (
    base === "qwen3-tts"
    || base.startsWith("qwen3-tts-")
    || base === "qwen-tts"
    || base.startsWith("qwen-tts-")
  );
}

function validateOfficialJevModelForProtocol(protocol, modelId) {
  const model = String(modelId || "").trim();
  if (protocol === "typesafe") {
    if (!model) return "请选择或填写 Jev 模型名称（如 jev-latest）";
    if (model.length > 64 || model.includes("..") || !/^jev-[A-Za-z0-9._-]+$/.test(model)) {
      return "TypeSafe 官方直连模型须以 jev- 开头（如 jev-latest）";
    }
    return "";
  }
  if (protocol === "openrouter") {
    if (!model) return "请选择或填写 Jev 模型名称（如 typesafe/jev-1.14）";
    if (model.length > 64 || model.includes("..") || !/^typesafe\/jev-[A-Za-z0-9._-]+$/.test(model)) {
      return "OpenRouter 的 Jev 模型须以 typesafe/jev- 开头（如 typesafe/jev-1.14 或 typesafe/jev-1.13）";
    }
    return "";
  }
  return "";
}

/**
 * 统一的槽位绑定构造与副作用预览纯函数（底部待确认条预告、点击确认保存与手填模型共用同一套真相）：
 * 返回 `{ binding, warnings, error }`；`warnings` 提前列出跨服务商清空音色、清空改图模型、
 * 清空不兼容出图方言、清空原云端备用等提醒，彻底避免手填模型静默丢失备用模型。
 */
export function buildSlotBindingPlan({
  slotId,
  provider,
  modelId,
  currentBinding = null,
  providers = [],
  catalog = null,
  forEdit = false,
} = {}) {
  const effectiveForEdit = Boolean(forEdit && slotId === "draw_image");
  const trimmedModelId = String(modelId || "").trim();
  const isBound = currentBinding?.mode === "registry_ref" && Boolean(currentBinding.provider_id);
  const boundProvider = isBound ? selectProviderById(providers, currentBinding.provider_id) : null;

  if (effectiveForEdit) {
    if (!isBound || !boundProvider) {
      return { binding: null, warnings: [], error: "请先选定生图服务商与模型" };
    }
    if (provider?.id && boundProvider?.id && provider.id !== boundProvider.id) {
      return { binding: null, warnings: [], error: "生图服务商已变更，请重新选择改图模型" };
    }
    const prevExtras = { ...(currentBinding.extras || {}) };
    if (!trimmedModelId || trimmedModelId === currentBinding.model_id) {
      delete prevExtras.edit_model_id;
    } else {
      prevExtras.edit_model_id = trimmedModelId;
    }
    return {
      binding: {
        mode: "registry_ref",
        provider_id: boundProvider.id,
        model_id: currentBinding.model_id,
        expected_binding_scope: boundProvider.binding_scope,
        extras: prevExtras,
      },
      warnings: [],
      error: "",
    };
  }

  if (!provider || !provider.id) {
    return { binding: null, warnings: [], error: "请先选择服务商" };
  }
  if (!trimmedModelId) {
    return { binding: null, warnings: [], error: "请先填写模型 ID" };
  }

  if ((slotId === "voice_asr" || slotId === "voice_tts") && isDedicatedAudioProtocolModel(trimmedModelId)) {
    return {
      binding: null,
      warnings: [],
      error: "实时（-realtime）和文件转写（-filetrans）模型需要专用接口，当前语音识别和合成槽位不支持",
    };
  }

  if (slotId === "laser_feedback" || slotId === "voice_jev") {
    const jevErr = validateOfficialJevModelForProtocol(provider.protocol, trimmedModelId);
    if (jevErr) {
      return { binding: null, warnings: [], error: jevErr };
    }
  }

  const warnings = [];
  const sameProvider = Boolean(isBound && currentBinding.provider_id === provider.id);
  const prevExtras = sameProvider && currentBinding.extras ? { ...currentBinding.extras } : {};

  if (slotId === "draw_image") {
    const prevDialect = isBound ? currentBinding.extras?.image_dialect : "";
    const allowedDialects = allowedImageDialectsForProtocol(provider.protocol);
    if (prevDialect && prevDialect !== "auto") {
      if (allowedDialects.some((d) => d.id === prevDialect)) {
        prevExtras.image_dialect = prevDialect;
      } else {
        delete prevExtras.image_dialect;
        warnings.push("新服务商不支持当前出图方式，切换后会恢复为自动识别");
      }
    }
    if (!sameProvider) {
      delete prevExtras.edit_model_id;
      if (isBound && currentBinding.extras?.edit_model_id) {
        warnings.push(`跨服务商切换会清空当前改图模型（${currentBinding.extras.edit_model_id}）`);
      }
    }
  }

  if (slotId === "voice_tts") {
    if (!sameProvider) {
      delete prevExtras.voice;
      delete prevExtras.prompt_text;
      delete prevExtras.speed;
      if (isBound && currentBinding.extras?.voice) {
        warnings.push(`跨服务商切换会清空当前音色（${currentBinding.extras.voice}）`);
      }
      if (isBound && currentBinding.extras?.prompt_text) {
        warnings.push("跨服务商切换会清空参考原话");
      }
    } else {
      if (provider.protocol !== "gpt_sovits") {
        delete prevExtras.prompt_text;
      }
      if (provider.protocol === "dashscope" && isDashscopeMultimodalTtsModelId(trimmedModelId)) {
        if (prevExtras.speed != null) {
          warnings.push("该模型固定语速，切换后会清空原语速设置");
        }
        delete prevExtras.speed;
      }
    }
  }

  let nextFallback = null;
  if (slotAllowsFallback(slotId, catalog) && currentBinding?.fallback?.provider_id) {
    const fb = currentBinding.fallback;
    const fbProv = selectProviderById(providers, fb.provider_id);
    const isDuplicate = fb.provider_id === provider.id && fb.model_id === trimmedModelId;
    const wouldLeakToCloud = Boolean(
      fbProv
        && isFallbackCloudEgress(provider, fbProv)
        && !(boundProvider?.protocol === "local_gateway" && fb.cloud_egress_confirmed),
    );
    if (wouldLeakToCloud) {
      warnings.push("切至本机主模型会清空原云端备用，避免本机内容静默出网");
    } else if (isDuplicate) {
      warnings.push("新主模型与原备用模型相同，切换后会清空原备用设置");
    } else if (fbProv && fbProv.id !== provider.id && bindingScopeStale(fb, fbProv)) {
      // 外发许可只对用户确认时的那个源站有效
      warnings.push(`备用服务商「${fbProv.name}」的地址改过，切换后会取消备用，需要时请重新选`);
    } else if (fbProv) {
      nextFallback = {
        provider_id: fb.provider_id,
        model_id: fb.model_id,
        expected_binding_scope: fbProv.binding_scope,
        cloud_egress_confirmed: isFallbackCloudEgress(provider, fbProv)
          ? Boolean(fb.cloud_egress_confirmed)
          : false,
      };
    }
  }

  return {
    binding: {
      mode: "registry_ref",
      provider_id: provider.id,
      model_id: trimmedModelId,
      expected_binding_scope: provider.binding_scope,
      extras: prevExtras,
      ...(nextFallback ? { fallback: nextFallback } : {}),
    },
    warnings,
    error: "",
  };
}

/**
 * 判定单条模型是否匹配目标用途槽位：返回 `"match" | "unknown" | "mismatch"`。
 * - `voice_asr` / `voice_tts`：严格排除 `-realtime` / `-filetrans` 专用接口模型（哪怕存在手工 `capability_overrides` 也一律返 `"mismatch"` 落入隐藏区）；
 * - `voice_jev` / `laser_feedback`：ID 命中 `/(^|\/)jev[-_.]/i` 直接返 `"match"`（永不被 `chat` 过滤误杀）；
 *   其余若未手工覆写且 `provenance === "unknown"` 且有效能力为空返 `"unknown"`，否则返 `"mismatch"`；
 * - 其他槽位：用户手工 `capability_overrides` 数组严格优先；未覆写时以有效能力匹配，
 *   `public_catalog` 与 `upstream_metadata`/`heuristic_rule` 同属已知来源，仅 `provenance === "unknown"` 且有效能力为空返 `"unknown"`。
 */
export function slotModelMatch(slotId, model, { forEdit = false } = {}) {
  if (!model || typeof model !== "object") return "mismatch";
  if ((slotId === "voice_asr" || slotId === "voice_tts") && isDedicatedAudioProtocolModel(model.id)) {
    return "mismatch";
  }
  const isJevSlot = slotId === "voice_jev" || slotId === "laser_feedback";
  if (isJevSlot) {
    if (isJevModelId(model.id)) return "match";
    if (Array.isArray(model.capability_overrides)) return "mismatch";
    const eff = effectiveModelCapabilities(model);
    if (model.provenance === "unknown" && eff.length === 0) return "unknown";
    return "mismatch";
  }

  const reqCap = slotRequiredCapability(slotId, { forEdit });
  if (!reqCap) return "mismatch";

  if (Array.isArray(model.capability_overrides)) {
    return model.capability_overrides.includes(reqCap) ? "match" : "mismatch";
  }
  const eff = effectiveModelCapabilities(model);
  if (eff.includes(reqCap)) return "match";
  if (model.provenance === "unknown" && eff.length === 0) return "unknown";
  return "mismatch";
}

function mergeSlotModelsForProvider(slotId, provider) {
  const baseModels = Array.isArray(provider?.models) ? provider.models : [];
  const merged = [];
  const seen = new Set();

  let enrichPresets = null;
  let appendPresets = [];
  if (slotId === "draw_image" && provider?.protocol === "dashscope") {
    enrichPresets = new Map(DASHSCOPE_BUILTIN_IMAGE_MODELS.map((p) => [p.id, p]));
    appendPresets = DASHSCOPE_BUILTIN_IMAGE_MODELS;
  } else if (slotId === "voice_tts" && provider?.protocol === "dashscope") {
    enrichPresets = new Map(DASHSCOPE_BUILTIN_TTS_MODELS.map((p) => [p.id, p]));
    appendPresets = DASHSCOPE_BUILTIN_TTS_MODELS;
  } else if ((slotId === "laser_feedback" || slotId === "voice_jev") && provider?.protocol === "typesafe") {
    appendPresets = TYPESAFE_BUILTIN_JEV_MODELS;
  } else if ((slotId === "laser_feedback" || slotId === "voice_jev") && provider?.protocol === "openrouter") {
    appendPresets = OPENROUTER_BUILTIN_JEV_MODELS;
  } else if (slotId === "voice_asr" && provider?.protocol === "doubao_ws") {
    appendPresets = DOUBAO_BUILTIN_ASR_MODELS;
  } else if (slotId === "voice_asr" && provider?.protocol === "deepgram") {
    appendPresets = DEEPGRAM_BUILTIN_ASR_MODELS;
  } else if (slotId === "voice_asr" && provider?.protocol === "assemblyai") {
    appendPresets = ASSEMBLYAI_BUILTIN_MODELS;
  } else if (slotId === "voice_tts") {
    if (provider?.protocol === "doubao_ws") appendPresets = DOUBAO_BUILTIN_TTS_MODELS;
    else if (provider?.protocol === "edge_tts") appendPresets = EDGE_TTS_BUILTIN_MODELS;
    else if (provider?.protocol === "gpt_sovits") appendPresets = GPT_SOVITS_BUILTIN_MODELS;
    else if (provider?.protocol === "fish_audio") appendPresets = FISH_AUDIO_BUILTIN_MODELS;
    else if (provider?.protocol === "deepgram") appendPresets = DEEPGRAM_BUILTIN_TTS_MODELS;
    else if (provider?.protocol === "elevenlabs") appendPresets = ELEVENLABS_BUILTIN_MODELS;
  }

  for (const m of baseModels) {
    if (m?.id && !seen.has(m.id)) {
      seen.add(m.id);
      const preset = enrichPresets?.get(m.id);
      // 远端列表未手工覆写能力时，补齐内置预设已标注的能力（如 image_edit / image_gen / tts），保留手工 capability_overrides 优先
      if (preset && !Array.isArray(m.capability_overrides)) {
        const baseCaps = Array.isArray(m.detected_capabilities) ? m.detected_capabilities : [];
        const mergedCaps = [...new Set([...baseCaps, ...preset.detected_capabilities])];
        merged.push({
          ...m,
          display_name: m.display_name || preset.display_name,
          detected_capabilities: mergedCaps,
        });
      } else {
        merged.push(m);
      }
    }
  }
  for (const preset of appendPresets) {
    if (!seen.has(preset.id)) {
      seen.add(preset.id);
      merged.push(preset);
    }
  }

  // 豆包与 Deepgram 同一账号同时涵盖识别与合成模型，在对应槽位过滤掉仅声明另一方向的静态条目以免误选
  if ((provider?.protocol === "doubao_ws" || provider?.protocol === "deepgram") && (slotId === "voice_asr" || slotId === "voice_tts")) {
    return merged.filter((m) => {
      const caps = effectiveModelCapabilities(m);
      if (caps.length === 0) return true;
      return slotId === "voice_asr" ? caps.includes("asr") : caps.includes("tts");
    });
  }
  return merged;
}

function slotModelSortScore(slotId, model, { forEdit = false } = {}) {
  const caps = new Set(effectiveModelCapabilities(model));
  if (slotId === "draw_image" || slotId === "draw_edit") {
    if (forEdit || slotId === "draw_edit") {
      if (caps.has("image_edit")) return 0;
      if (caps.has("image_gen")) return 1;
      return 2;
    }
    if (caps.has("image_gen") && caps.has("image_edit")) return 0;
    if (caps.has("image_gen")) return 1;
    if (caps.has("image_edit")) return 2;
    return 3;
  }
  if (slotId === "voice_vision") {
    if (caps.has("vision")) return 0;
    if (caps.has("chat")) return 1;
    return 2;
  }
  if (slotId === "voice_tts") {
    if (caps.has("tts")) return 0;
    return 1;
  }
  if (slotId === "voice_asr") {
    if (caps.has("asr")) return 0;
    return 1;
  }
  if (slotId === "voice_jev" || slotId === "laser_feedback") {
    if (isJevModelId(model.id)) return 0;
    if (caps.has("chat") && !caps.has("reasoning")) return 1;
    if (caps.has("chat")) return 2;
    return 3;
  }
  if (caps.has("chat") && !caps.has("reasoning")) return 0;
  if (caps.has("chat")) return 1;
  if (caps.has("reasoning")) return 2;
  return 3;
}

/**
 * 基于合并内置预设后的模型列表，按 `slotModelMatch` 与搜索词拆分为 `{ matched, unknown, hidden, total }`。
 * 豆包自动隔离 ASR / TTS；`matched` 内按槽位偏好排序。
 */
export function partitionSlotModels(slotId, provider, { forEdit = false, query = "" } = {}) {
  if (!provider || typeof provider !== "object") {
    return { matched: [], unknown: [], hidden: [], total: 0 };
  }
  const merged = mergeSlotModelsForProvider(slotId, provider);
  const needle = String(query || "").trim().toLowerCase();
  const filtered = needle
    ? merged.filter((m) => {
      if (String(m.id || "").toLowerCase().includes(needle)) return true;
      if (String(m.display_name || "").toLowerCase().includes(needle)) return true;
      if (typeof m.family === "string" && m.family.toLowerCase().includes(needle)) return true;
      const maker = inferModelMaker(m);
      return maker !== "其他" && maker.toLowerCase().includes(needle);
    })
    : merged;

  const matchedIndexed = [];
  const unknown = [];
  const hidden = [];

  for (let idx = 0; idx < filtered.length; idx += 1) {
    const model = filtered[idx];
    const verdict = slotModelMatch(slotId, model, { forEdit });
    if (verdict === "match") {
      matchedIndexed.push({ model, score: slotModelSortScore(slotId, model, { forEdit }), idx });
    } else if (verdict === "unknown") {
      unknown.push(model);
    } else {
      hidden.push(model);
    }
  }

  matchedIndexed.sort((a, b) => (a.score - b.score) || (a.idx - b.idx));
  const matched = matchedIndexed.map((item) => item.model);
  return {
    matched,
    unknown,
    hidden,
    total: matched.length + unknown.length + hidden.length,
  };
}

/**
 * 按槽位用途与有效能力对模型候选排序并标注提示（docs/developer/api-contracts/ai-providers.md §3.2c）：
 * - `draw_image`（生图）：置顶 `image_gen`（兼含 `image_edit` 标「可改图」），百炼协议合并内置原生生图模型预设；
 * - `draw_image`（改图覆写 `forEdit=true`）：置顶 `image_edit`；
 * - `draw_text` / `laser_feedback`：置顶非 `reasoning` 的轻量 `chat` 模型，其次 `reasoning` 模型，其余靠后。
 */
export function rankSlotModelCandidates(slotId, provider, { forEdit = false } = {}) {
  const filteredMerged = mergeSlotModelsForProvider(slotId, provider);

  return filteredMerged
    .map((model, idx) => {
      const caps = new Set(effectiveModelCapabilities(model));
      const tags = [];
      if (slotId === "draw_image") {
        if (caps.has("image_edit")) tags.push("可改图");
        else if (caps.has("image_gen")) tags.push("生图");
      } else if (slotId === "voice_vision") {
        if (caps.has("vision")) tags.push("视觉识图");
      } else if (slotId === "voice_tts") {
        if (caps.has("tts")) tags.push("语音合成");
      } else if (slotId === "voice_asr") {
        if (caps.has("asr")) tags.push("语音识别");
      } else if (caps.has("reasoning")) {
        tags.push("深度思考·可能较慢");
      } else if (caps.has("chat")) {
        tags.push("推荐文本");
      }
      const baseLabel = model.display_name || model.id;
      const label = tags.length ? `${baseLabel}（${tags.join(" / ")}）` : baseLabel;
      return { id: model.id, label, score: slotModelSortScore(slotId, model, { forEdit }), idx };
    })
    .sort((a, b) => (a.score - b.score) || (a.idx - b.idx))
    .map(({ id, label }) => ({ id, label }));
}

/** 判断指定槽位所选模型是否为深度思考/推理模型（用于 `draw_text` 15 秒超时风险提醒）。 */
export function isReasoningModelSelected(provider, modelId) {
  const id = String(modelId || "").trim();
  if (!id) return false;
  const models = Array.isArray(provider?.models) ? provider.models : [];
  const found = models.find((m) => m?.id === id);
  if (found) {
    return effectiveModelCapabilities(found).includes("reasoning");
  }
  const lower = id.toLowerCase();
  return /(?:^|[-_/:])(r1|qwq|o1|o3|o4-mini|thinking|reasoner)(?:$|[-_/:.])/.test(lower);
}

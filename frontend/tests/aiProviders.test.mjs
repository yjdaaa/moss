// 统一模型供应商账本（PR-06）前端纯逻辑与组件门禁单测（严格对齐后端扁平 DTO 与枚举）。
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  AI_CAPABILITY_KEYS,
  AI_PROVIDER_PROTOCOLS,
  AI_SLOT_DEFS,
  DASHSCOPE_BUILTIN_IMAGE_MODELS,
  DASHSCOPE_BUILTIN_TTS_MODELS,
  DRAWER_CAP_FILTERS,
  LOCAL_GATEWAY_PRESETS,
  MAKER_ORDER,
  OPENROUTER_BUILTIN_JEV_MODELS,
  TYPESAFE_BUILTIN_JEV_MODELS,
  aiProtocolInfo,
  allowedImageDialectsForProtocol,
  allowedProtocolsForSlot,
  buildExpectedEditTarget,
  buildRegistryEditConsentKey,
  buildSlotBindingPlan,
  compactModelCapTags,
  createAiProvider,
  dashscopeTokenPlanKeyError,
  detectKeyVendorMismatch,
  effectiveModelCapabilities,
  filterLatestPerFamily,
  formatContextWindow,
  generateDrawAiRequestId,
  getModelCatalogSyncStatus,
  groupModelsByMaker,
  inferModelMaker,
  isDedicatedAudioProtocolModel,
  isDrawAiTargetChanged,
  isFallbackCloudEgress,
  isJevModelId,
  cleanupLegacySecrets,
  setAiSlotBinding,
  setModelCatalogAutoSync,
  isProviderAllowedForSlot,
  isReasoningModelSelected,
  isRegistryConflict,
  modelFullCapSummary,
  modelMatchesDrawerCapFilter,
  modelShortDisplayName,
  normalizeDashscopeProviderBaseUrl,
  partitionSlotModels,
  protocolIsKeyless,
  protocolSupportsHttpTest,
  protocolUsesStaticModelPresets,
  slotSupportsModelProbe,
  testAiProvider,
  testAiSlotModel,
  providerScopeMayHaveChanged,
  providerUsedSlots,
  rankSlotModelCandidates,
  resolveProviderVendorId,
  selectProviderById,
  slotAllowsFallback,
  slotModelMatch,
  suggestDashscopeProtocolForDraft,
  syncModelCatalogNow,
  updateAiProvider,
  validateCustomHttpsProviderUrl,
} from "../src/shared/ai/aiProviders.js";
import { FALLBACK_AI_CATALOG } from "../src/shared/ai/aiCatalog.js";
import {
  applyAiRegistryMutationResult,
  closeKeyManagerDrawer,
  getAiRegistryState,
  getKeyManagerDrawerState,
  openKeyManagerDrawer,
  refreshAiRegistry,
  refreshModelCatalogStatus,
  resetAiRegistryStoreForTests,
  retryAiRegistryVoiceSyncPoll,
  subscribeAiRegistry,
  syncModelCatalogAndRefresh,
  updateModelCatalogAutoSync,
} from "../src/shared/ai/aiRegistryStore.js";
import { buildDrawAiGenerateRequest, drawAiReadiness } from "../src/features/draw/drawAiGenerate.js";

/** 静态渲染点不了按钮，直接打开某家供应商的第二层。 */
const atProvider = (id) => ({ initialView: { kind: "provider", id } });

test("RegistryRef 改图授权缓存键隔离同源不同租户路径与协议，expected_target 包含完整四元组", () => {
  const chA = {
    readiness: "ready",
    binding_mode: "registry_ref",
    provider_id: "p_ds",
    provider_name: "百炼中转",
    protocol: "dashscope",
    model: "qwen-image-edit",
    binding_scope: {
      protocol: "dashscope",
      canonical_origin: "https://relay.example:443",
      approved_service_path_prefix: "/tenant-a",
    },
  };
  const chB = {
    ...chA,
    binding_scope: {
      ...chA.binding_scope,
      approved_service_path_prefix: "/tenant-b",
    },
  };
  const keyA = buildRegistryEditConsentKey(chA);
  const keyB = buildRegistryEditConsentKey(chB);
  assert.notEqual(keyA, keyB, "同源不同租户路径必须隔离本地同意缓存键");
  const otherProtocolKey = buildRegistryEditConsentKey({
    ...chA,
    protocol: "openai_compat",
    binding_scope: { ...chA.binding_scope, protocol: "openai_compat" },
  });
  assert.ok(otherProtocolKey);
  assert.notEqual(keyA, otherProtocolKey, "同源同租户仅换协议也必须重新确认");
  assert.equal(
    keyA,
    "moss.draw.aiEditConsent.v2:p_ds:dashscope:https://relay.example:443:/tenant-a",
  );
  assert.equal(buildRegistryEditConsentKey({ binding_mode: "unbound" }), "");

  const target = buildExpectedEditTarget({ draw_edit: chA, registry_revision: 7 });
  assert.deepEqual(target, {
    provider_id: "p_ds",
    protocol: "dashscope",
    binding_scope: {
      protocol: "dashscope",
      canonical_origin: "https://relay.example:443",
      approved_service_path_prefix: "/tenant-a",
    },
    registry_revision: 7,
  });
  for (const registry_revision of [undefined, null, "7", -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
    assert.equal(buildExpectedEditTarget({ draw_edit: chA, registry_revision }), null);
  }
  for (const change of [
    { readiness: "invalid" }, { provider_id: "" }, { provider_id: 42 }, { binding_scope: null },
    { protocol: "openrouter" }, { binding_scope: { ...chA.binding_scope, canonical_origin: "" } },
    { binding_scope: { ...chA.binding_scope, approved_service_path_prefix: undefined } },
  ]) {
    assert.equal(buildExpectedEditTarget({ draw_edit: { ...chA, ...change }, registry_revision: 7 }), null);
  }
  assert.equal(buildExpectedEditTarget({ draw_edit: { binding_mode: "unbound" }, registry_revision: 7 }), null);
});

test("扁平 RegistryProviderView 查找、8 项能力数组覆写、4 项本机预设与槽位排序严格对齐后端契约", () => {
  const providers = [
    { id: "p_first", name: "第一项", protocol: "openrouter", has_key: true, models: [] },
    { id: "p_second", name: "第二项", protocol: "dashscope", has_key: true, models: [] },
  ];
  assert.equal(selectProviderById(providers, "p_missing"), null);
  assert.equal(selectProviderById(providers, ""), null);
  assert.equal(selectProviderById(providers, "p_second")?.name, "第二项");

  // 与后端 ModelCapability 严格 8 项枚举一致
  assert.deepEqual([...AI_CAPABILITY_KEYS].sort(), [
    "asr",
    "chat",
    "image_edit",
    "image_gen",
    "reasoning",
    "tool_use",
    "tts",
    "vision",
  ]);
  // 与后端 LocalGatewayPreset 严格 4 项一致且 Magpie 端口为 3425、One-API 默认 required
  assert.deepEqual(
    LOCAL_GATEWAY_PRESETS.map((p) => [p.id, p.defaultBaseUrl, p.defaultKeyRequirement]),
    [
      ["ollama", "http://127.0.0.1:11434/v1", "optional"],
      ["magpie", "http://127.0.0.1:3425/v1", "optional"],
      ["one_api", "http://127.0.0.1:3000/v1", "required"],
      ["custom_loopback", "http://127.0.0.1:1234/v1", "optional"],
    ],
  );

  // capability_overrides 为整表替换数组，null 时回落 detected_capabilities
  assert.deepEqual(
    effectiveModelCapabilities({
      detected_capabilities: ["chat", "vision"],
      capability_overrides: ["image_gen", "image_edit"],
    }),
    ["image_gen", "image_edit"],
  );
  assert.deepEqual(
    effectiveModelCapabilities({
      detected_capabilities: ["chat", "vision"],
      capability_overrides: null,
    }),
    ["chat", "vision"],
  );

  // 百炼生图槽位合并内置原生图片模型并置顶；同名模型的手工 capability_overrides 必须优先于内置预设（M1）
  const dsProv = {
    id: "p_ds",
    protocol: "dashscope",
    models: [
      { id: "qwen-image-plus", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: [] },
      { id: "deepseek-r1", detected_capabilities: ["chat", "reasoning"], capability_overrides: null },
      { id: "qwen-turbo", detected_capabilities: ["chat"], capability_overrides: null },
    ],
  };
  const imgRanked = rankSlotModelCandidates("draw_image", dsProv);
  assert.equal(imgRanked[0].id, "qwen-image-2.0-pro");
  assert.match(imgRanked[0].label, /可改图/);
  const overriddenPlus = imgRanked.find((m) => m.id === "qwen-image-plus");
  assert.ok(overriddenPlus);
  assert.doesNotMatch(overriddenPlus.label, /可改图|生图/, "M1: 真实目录中的手工能力覆写必须优先于内置预设");
  const textRanked = rankSlotModelCandidates("draw_text", dsProv);
  assert.equal(textRanked[0].id, "qwen-turbo");
  assert.equal(textRanked[1].id, "deepseek-r1");
  assert.equal(isReasoningModelSelected(dsProv, "deepseek-r1"), true);
  assert.equal(isReasoningModelSelected(dsProv, "qwen-turbo"), false);

  assert.equal(isRegistryConflict({ status: 409, data: { detail: { error_code: "registry_revision_conflict" } } }), true);
  assert.equal(isDrawAiTargetChanged({ status: 409, data: { detail: { error_code: "draw_ai_target_changed" } } }), true);
  assert.equal(
    providerScopeMayHaveChanged(
      { protocol: "dashscope", base_url: "https://relay.example/tenant-a/compatible-mode/v1" },
      { protocol: "dashscope", base_url: "https://relay.example/tenant-b/compatible-mode/v1" },
    ),
    true,
  );
});

test("drawAiReadiness 支持四态通道与匿名本机网关，停用或失效时明确拦截", () => {
  const anonStatus = {
    registry_revision: 1,
    draw_edit: { readiness: "unconfigured", binding_mode: "unbound" },
    can_edit: true,
    draw_image: { readiness: "ready", binding_mode: "registry_ref", provider_id: "p_local", model: "flux-local" },
    draw_text: { readiness: "disabled", binding_mode: "registry_ref", provider_id: "p_ol", reason: "供应商「本机 Ollama」已停用" },
  };
  assert.equal(drawAiReadiness(anonStatus, "line_art").ready, true);
  const textBlocked = drawAiReadiness(anonStatus, "simple_svg");
  assert.equal(textBlocked.ready, false);
  assert.match(textBlocked.reason, /已停用/);

  const invalidStatus = {
    ...anonStatus,
    draw_image: { readiness: "invalid", binding_mode: "registry_ref", reason: "统一供应商账本状态异常" },
  };
  const invRes = drawAiReadiness(invalidStatus, "line_art");
  assert.equal(invRes.ready, false);
  assert.match(invRes.reason, /状态异常/);
});

test("Phase 4：全部 8 槽开放绑定，仅 draw_text 与 voice_llm 支持单层备用，只读端不渲染写表单", async () => {
  assert.equal(AI_SLOT_DEFS.length, 8);
  assert.equal(AI_SLOT_DEFS.filter((d) => d.phaseLocked).length, 0);
  assert.deepEqual(
    AI_SLOT_DEFS.filter((d) => d.supportsFallback).map((d) => d.id),
    ["draw_text", "voice_llm"],
  );
  assert.deepEqual(allowedProtocolsForSlot("voice_tts"), [
    "dashscope",
    "openai_compat",
    "local_gateway",
    "doubao_ws",
    "edge_tts",
    "gpt_sovits",
    "fish_audio",
    "deepgram",
    "elevenlabs",
  ]);
  assert.deepEqual(allowedProtocolsForSlot("voice_asr"), [
    "openai_compat",
    "local_gateway",
    "doubao_ws",
    "deepgram",
    "assemblyai",
  ]);
  assert.equal(isProviderAllowedForSlot("voice_asr", { protocol: "dashscope" }), false, "voice_asr 排除无 /audio/transcriptions 的百炼协议");
  assert.equal(isProviderAllowedForSlot("voice_asr", { protocol: "edge_tts" }), false);
  assert.equal(isProviderAllowedForSlot("voice_asr", { protocol: "gpt_sovits" }), false);
  assert.equal(isProviderAllowedForSlot("voice_asr", { protocol: "doubao_ws" }), true);
  for (const nonVoiceAudioSlot of ["draw_image", "draw_text", "laser_feedback", "voice_llm", "voice_vision", "voice_jev"]) {
    for (const voiceProto of ["doubao_ws", "edge_tts", "gpt_sovits"]) {
      assert.equal(
        isProviderAllowedForSlot(nonVoiceAudioSlot, { protocol: voiceProto }),
        false,
        `${nonVoiceAudioSlot} 严禁允许绑定语音专用协议 ${voiceProto}`,
      );
    }
  }
  assert.equal(protocolSupportsHttpTest("typesafe"), true);
  assert.equal(protocolSupportsHttpTest("doubao_ws"), false);
  assert.equal(protocolSupportsHttpTest("edge_tts"), false);
  assert.equal(protocolSupportsHttpTest("gpt_sovits"), false);
  assert.equal(protocolUsesStaticModelPresets("typesafe"), false);
  assert.equal(protocolUsesStaticModelPresets("doubao_ws"), true);
  assert.equal(protocolUsesStaticModelPresets("edge_tts"), true);
  assert.equal(protocolUsesStaticModelPresets("gpt_sovits"), true);
  assert.equal(protocolUsesStaticModelPresets("openrouter"), false);
  assert.equal(protocolIsKeyless("edge_tts"), true);
  assert.equal(protocolIsKeyless("doubao_ws"), false);
  assert.equal(aiProtocolInfo("doubao_ws")?.keyPlaceholder, "API Key 或旧版 APPID:Token");
  assert.deepEqual(
    rankSlotModelCandidates("voice_asr", {
      id: "p_db",
      protocol: "doubao_ws",
      models: [
        { id: "volc.seedasr.sauc.duration", detected_capabilities: ["asr"], capability_overrides: null },
        { id: "seed-tts-2.0", detected_capabilities: ["tts"], capability_overrides: null },
      ],
    }).map((m) => m.id),
    [
      "volc.seedasr.sauc.duration",
      "volc.bigasr.sauc.duration",
      "volc.bigasr.sauc.concurrent",
      "volc.seedasr.sauc.concurrent",
    ],
    "豆包 voice_asr 候选列表应过滤仅 TTS 资源并补齐内置 ASR 资源预设",
  );
  assert.equal(
    rankSlotModelCandidates("voice_tts", { id: "p_edge", protocol: "edge_tts", models: [] })[0]?.id,
    "edge-tts",
  );
  assert.deepEqual(
    rankSlotModelCandidates("voice_tts", { id: "p_sov", protocol: "gpt_sovits", models: [] }).map((m) => m.id),
    ["gpt-sovits", "indextts"],
  );
  assert.deepEqual(allowedProtocolsForSlot("laser_feedback"), ["openrouter", "typesafe", "local_gateway"]);
  assert.deepEqual(allowedProtocolsForSlot("voice_jev"), ["openrouter", "typesafe", "local_gateway"]);
  const tsProto = aiProtocolInfo("typesafe");
  assert.ok(tsProto, "协议清单应包含 typesafe");
  assert.equal(tsProto.label, "TypeSafe 官方直连");
  assert.equal(tsProto.defaultBaseUrl, "https://api.typesafe.ai/v1");
  assert.equal(tsProto.allowsOptionalKey, false);
  assert.ok(AI_PROVIDER_PROTOCOLS.some((p) => p.id === "typesafe"));
  for (const nonJevSlot of ["draw_image", "draw_text", "voice_llm", "voice_vision", "voice_tts", "voice_asr"]) {
    assert.equal(
      allowedProtocolsForSlot(nonJevSlot).includes("typesafe"),
      false,
      `${nonJevSlot} 严禁允许绑定 typesafe 协议`,
    );
    assert.equal(
      isProviderAllowedForSlot(nonJevSlot, { protocol: "typesafe" }),
      false,
      `${nonJevSlot} 须拒绝 typesafe 供应商`,
    );
  }
  assert.equal(isProviderAllowedForSlot("laser_feedback", { protocol: "typesafe" }), true);
  assert.equal(isProviderAllowedForSlot("voice_jev", { protocol: "typesafe" }), true);
  const tsRanked = rankSlotModelCandidates("voice_jev", { id: "p_ts", protocol: "typesafe", models: [] });
  assert.equal(tsProto.usesStaticPresetModels, false);
  const tsVendor = FALLBACK_AI_CATALOG.vendors.find((vendor) => vendor.id === "typesafe");
  assert.equal(tsVendor.discovery, "openai_models");
  assert.equal(tsVendor.official_only, true);
  assert.equal(tsVendor.auth_scheme, "authorization_bearer");
  const tsIds = ["jev-latest", "jev-preview", "jev-1.16.0", "jev-1.14.0", "jev-1.13.0"];
  assert.deepEqual(tsRanked.map((model) => model.id), tsIds);
  assert.deepEqual(TYPESAFE_BUILTIN_JEV_MODELS, tsVendor.static_models.map(({ id, label }) => ({
    id, display_name: label, detected_capabilities: [], capability_overrides: null, provenance: "heuristic_rule",
  })));
  assert.ok(tsVendor.static_models.every((model) => model.capabilities.length === 0));
  const online = { id: "jev-preview", display_name: "Preview", detected_capabilities: [], provenance: "upstream_metadata" };
  const merged = rankSlotModelCandidates("laser_feedback", { protocol: "typesafe", models: [online] });
  assert.equal(merged.length, 5);
  assert.equal(merged.find((model) => model.id === online.id).label, "Preview");
  assert.equal(isProviderAllowedForSlot("voice_llm", { protocol: "gemini_native" }), false);
  assert.equal(isProviderAllowedForSlot("voice_llm", { protocol: "dashscope" }), true);
  assert.equal(
    isFallbackCloudEgress({ protocol: "local_gateway" }, { protocol: "dashscope" }),
    true,
  );
  assert.equal(
    isFallbackCloudEgress({ protocol: "dashscope" }, { protocol: "openrouter" }),
    false,
  );

  const server = await getViteSsrServer();
  const ssrStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
  const { InlineSlotConfigurator } = await server.ssrLoadModule(
    "/src/shared/ai/components/InlineSlotConfigurator.jsx",
  );
  const { KeyManagerDrawer } = await server.ssrLoadModule(
    "/src/shared/ai/components/KeyManagerDrawer.jsx",
  );
  ssrStore.resetAiRegistryStoreForTests();
  try {
    // 非桌面只读态不渲染写入按钮与换密钥/添加/清理入口
    const readonlyCfgHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: true }),
    );
    assert.match(readonlyCfgHtml, /仅支持在电脑端主窗口修改/);
    assert.doesNotMatch(readonlyCfgHtml, /更多厂商|替换密钥|保存并拉取/);

    ssrStore.openKeyManagerDrawer({ openAdd: true });
    const readonlyDrawerHtml = renderToStaticMarkup(
      React.createElement(KeyManagerDrawer, { disabled: true }),
    );
    assert.match(readonlyDrawerHtml, /仅支持在电脑端主窗口修改/);
    assert.doesNotMatch(readonlyDrawerHtml, /添加服务商|清理旧密钥|保存并拉取/);
    ssrStore.closeKeyManagerDrawer();

    // 全部 8 个正交用途槽位均可渲染原地配置器，且不含“从旧配置导入 / 账本”旧文案
    for (const id of [
      "draw_image",
      "draw_text",
      "laser_feedback",
      "voice_llm",
      "voice_vision",
      "voice_tts",
      "voice_asr",
      "voice_jev",
    ]) {
      const slotHtml = renderToStaticMarkup(
        React.createElement(InlineSlotConfigurator, { slotId: id, disabled: false }),
      );
      assert.match(slotHtml, new RegExp(`data-slot-configurator="${id}"`));
      assert.doesNotMatch(slotHtml, /待 Phase 4 接入|从旧配置导入|沿用老设置|去账本绑定/);
    }
  } finally {
    ssrStore.resetAiRegistryStoreForTests();
  }
});

test("百炼新增生图预设、远端刷新能力防冲掉、openai_compat 百炼域名切换引导与改图独立就绪状态", async () => {
  const presetMap = new Map(DASHSCOPE_BUILTIN_IMAGE_MODELS.map((m) => [m.id, m.detected_capabilities]));
  for (const id of [
    "qwen-image-2.0-pro",
    "qwen-image-3.0-pro",
    "qwen-image-3.0",
    "qwen-image-2.1-pro",
    "qwen-image-plus",
    "wan2.7-image-pro",
    "wan2.7-image",
  ]) {
    assert.deepEqual(presetMap.get(id), ["image_gen", "image_edit"], `${id} 应标注生图+改图`);
  }
  assert.deepEqual(presetMap.get("z-image-turbo"), ["image_gen"], "z-image-turbo 仅支持生图，不得标注 image_edit");

  // 远端刷新返回缺少 image_edit 或空 detected_capabilities 时，不得冲掉内置预设已标注的能力
  const refreshedProv = {
    id: "p_ds_refresh",
    protocol: "dashscope",
    models: [
      { id: "qwen-image-2.0-pro", detected_capabilities: ["image_gen"], capability_overrides: null },
      { id: "wan2.7-image-pro", detected_capabilities: ["image_gen"], capability_overrides: null },
      { id: "z-image-turbo", detected_capabilities: [], capability_overrides: null },
    ],
  };
  const rankedGen = rankSlotModelCandidates("draw_image", refreshedProv, { forEdit: false });
  assert.match(rankedGen.find((m) => m.id === "qwen-image-2.0-pro")?.label || "", /可改图/, "刷新目录缺 image_edit 时不应冲掉内置改图标签");
  assert.match(rankedGen.find((m) => m.id === "wan2.7-image-pro")?.label || "", /可改图/);
  const zTurboGen = rankedGen.find((m) => m.id === "z-image-turbo");
  assert.match(zTurboGen?.label || "", /（生图）/, "刷新目录空能力时 z-image-turbo 仍保留内置生图标签");
  assert.doesNotMatch(zTurboGen?.label || "", /可改图/);

  const rankedEdit = rankSlotModelCandidates("draw_image", refreshedProv, { forEdit: true });
  const editIdxWan27 = rankedEdit.findIndex((m) => m.id === "wan2.7-image-pro");
  const editIdxZTurbo = rankedEdit.findIndex((m) => m.id === "z-image-turbo");
  assert.ok(editIdxWan27 >= 0 && editIdxZTurbo > editIdxWan27, "改图候选排序中 wan2.7-image-pro 必须排在仅文生图的 z-image-turbo 之前");

  // 百炼按量域名在 openai_compat 下的非阻断协议切换引导（排除 token-plan.*）
  for (const [raw, expectedBase] of [
    ["https://dashscope.aliyuncs.com/compatible-mode/v1", "https://dashscope.aliyuncs.com"],
    ["https://dashscope-intl.aliyuncs.com/v1/", "https://dashscope-intl.aliyuncs.com"],
    ["https://maas.qianwenaiapi.com/compatible-mode/v1/models", "https://maas.qianwenaiapi.com"],
    ["https://ws-01.cn-beijing.maas.aliyuncs.com/compatible-mode/v1", "https://ws-01.cn-beijing.maas.aliyuncs.com"],
    ["https://ap-southeast-1.maas.qwencloudapi.com/v1", "https://ap-southeast-1.maas.qwencloudapi.com"],
  ]) {
    assert.equal(normalizeDashscopeProviderBaseUrl(raw), expectedBase);
    const suggestion = suggestDashscopeProtocolForDraft({ protocol: "openai_compat", base_url: raw });
    assert.ok(suggestion, `${raw} 应提示切换为百炼协议`);
    assert.equal(suggestion.suggestedProtocol, "dashscope");
    assert.equal(suggestion.suggestedBaseUrl, expectedBase);
  }
  assert.equal(
    suggestDashscopeProtocolForDraft({
      protocol: "openai_compat",
      base_url: "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
    }),
    null,
    "Token Plan 套餐域名仅支持对话，不得引导切换为百炼生图/语音协议",
  );
  assert.equal(
    suggestDashscopeProtocolForDraft({ protocol: "dashscope", base_url: "https://dashscope.aliyuncs.com" }),
    null,
  );
  assert.equal(
    suggestDashscopeProtocolForDraft({ protocol: "openai_compat", base_url: "https://api.openai.com/v1" }),
    null,
  );

  // InlineSlotConfigurator（draw_image）：绑定仅文生图模型 z-image-turbo 时，显式提示不支持参考改图并提供独立改图模型选择
  const server = await getViteSsrServer();
  const ssrStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
  const { InlineSlotConfigurator } = await server.ssrLoadModule(
    "/src/shared/ai/components/InlineSlotConfigurator.jsx",
  );
  ssrStore.resetAiRegistryStoreForTests();
  try {
    await ssrStore.applyAiRegistryMutationResult(
      {
        registry_revision: 3,
        data: {
          id: "p_ds_img",
          name: "阿里云百炼",
          vendor_id: "dashscope",
          protocol: "dashscope",
          enabled: true,
          base_url: "https://dashscope.aliyuncs.com",
          key_requirement: "required",
          has_key: true,
          key_hint: "sk-••••1234",
          models: [
            { id: "z-image-turbo", detected_capabilities: ["image_gen"], capability_overrides: null, provenance: "heuristic_rule" },
            { id: "qwen-image-2.0-pro", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null, provenance: "heuristic_rule" },
          ],
        },
      },
      { sync: false },
    );
    await ssrStore.applyAiRegistryMutationResult(
      {
        registry_revision: 4,
        data: { mode: "registry_ref", provider_id: "p_ds_img", model_id: "z-image-turbo", extras: {} },
      },
      { sync: false, slot: "draw_image" },
    );

    const zImageHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "draw_image", disabled: false, ...atProvider("p_ds_img") }),
    );
    assert.match(zImageHtml, /z-image-turbo/);
    assert.match(zImageHtml, /未标注改图能力，建议在下方单独选一个可改图模型/);
    assert.match(zImageHtml, /参考改图模型/);
    assert.match(zImageHtml, /qwen-image-2\.0-pro/);
    assert.doesNotMatch(zImageHtml, /去账本绑定|总开关/);
  } finally {
    ssrStore.resetAiRegistryStoreForTests();
  }
});

test("Phase 3 生图协议方言过滤与 request_id 生成严格对齐后端契约", () => {
  assert.deepEqual(
    allowedImageDialectsForProtocol("gemini_native").map((o) => o.id),
    ["auto"],
  );
  assert.deepEqual(
    allowedImageDialectsForProtocol("dashscope").map((o) => o.id),
    ["auto"],
  );
  assert.deepEqual(
    allowedImageDialectsForProtocol("openrouter").map((o) => o.id),
    ["auto", "images_endpoint", "chat_multimodal"],
  );
  assert.deepEqual(
    allowedImageDialectsForProtocol("openai_compat").map((o) => o.id),
    ["auto", "images_endpoint", "chat_multimodal"],
  );

  const reqId = generateDrawAiRequestId();
  assert.match(reqId, /^req-[A-Za-z0-9_.-]{6,}$/);
  const body = buildDrawAiGenerateRequest({
    preset: "photo_engrave",
    prompt: "一只柴犬",
    requestId: reqId,
  });
  assert.equal(body.request_id, reqId);
});

test("aiRegistryStore 总管抽屉全局控制支持跨页定位服务商、直达添加并在关闭时复位", () => {
  resetAiRegistryStoreForTests();
  try {
    assert.equal(getKeyManagerDrawerState().open, false);
    openKeyManagerDrawer({ focusProviderId: "  p_dash  ", openAdd: false });
    const opened = getKeyManagerDrawerState();
    assert.equal(opened.open, true);
    assert.equal(opened.focusProviderId, "p_dash");
    assert.equal(opened.openAdd, false);
    assert.equal(opened.nonce, 1);

    openKeyManagerDrawer({ openAdd: true });
    const addState = getKeyManagerDrawerState();
    assert.equal(addState.open, true);
    assert.equal(addState.focusProviderId, "");
    assert.equal(addState.openAdd, true);
    assert.equal(addState.nonce, 2);

    closeKeyManagerDrawer();
    const closed = getKeyManagerDrawerState();
    assert.equal(closed.open, false);
    assert.equal(closed.focusProviderId, "");
    assert.equal(closed.openAdd, false);
  } finally {
    resetAiRegistryStoreForTests();
  }
});

test("第 5 批：allowedProtocolsForSlot / slotAllowsFallback 优先采用服务端目录并向后兼容静态回退，create/update 透传 vendor_id/region_id，清理与解绑严格限制请求字段", async () => {
  // 不传 catalog 时完全沿用静态回退表
  assert.deepEqual(allowedProtocolsForSlot("voice_asr"), ["openai_compat", "local_gateway", "doubao_ws", "deepgram", "assemblyai"]);
  assert.equal(slotAllowsFallback("draw_text"), true);
  assert.equal(slotAllowsFallback("voice_llm"), true);
  assert.equal(slotAllowsFallback("draw_image"), false);

  // 传入服务端 catalog 时优先走服务端声明
  const mockCatalog = {
    version: 1,
    vendors: [],
    slots: [
      {
        id: "voice_asr",
        label: "语音识别 ASR",
        accepted_wires: ["openai_transcribe"],
        accepted_legacy_protocols: ["local_gateway"],
        policies: ["supports_single_layer_fallback"],
      },
      {
        id: "draw_text",
        label: "画板文本与微调",
        accepted_wires: ["openai_chat"],
        accepted_legacy_protocols: ["openrouter"],
        policies: ["no_fallback"],
      },
    ],
  };
  assert.deepEqual(allowedProtocolsForSlot("voice_asr", mockCatalog), ["local_gateway"]);
  assert.equal(isProviderAllowedForSlot("voice_asr", { protocol: "openai_compat" }, mockCatalog), false);
  assert.equal(isProviderAllowedForSlot("voice_asr", { protocol: "local_gateway" }, mockCatalog), true);
  assert.equal(slotAllowsFallback("voice_asr", mockCatalog), true);
  assert.equal(slotAllowsFallback("draw_text", mockCatalog), false);

  // createAiProvider / updateAiProvider 透传可选 vendor_id/region_id，且剔除空串或孤立 region_id
  const prevFetch = globalThis.fetch;
  const captured = [];
  try {
    globalThis.fetch = async (url, init) => {
      captured.push({ url: String(url), method: init?.method, body: JSON.parse(init?.body || "{}") });
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({ success: true, result: { registry_revision: 2 } }),
      };
    };

    await createAiProvider({
      name: "百炼国际",
      protocol: "dashscope",
      base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
      key_requirement: "required",
      api_key: "sk-demo",
      vendor_id: " dashscope ",
      region_id: " intl_singapore ",
      expected_registry_revision: 1,
    });
    assert.equal(captured[0].body.vendor_id, "dashscope");
    assert.equal(captured[0].body.region_id, "intl_singapore");

    await updateAiProvider("p_1", {
      name: "自定义中转",
      protocol: "openai_compat",
      enabled: true,
      base_url: "https://relay.example.com/v1",
      key_requirement: "required",
      key_action: { action: "keep" },
      vendor_id: "",
      region_id: "orphan_region",
      expected_registry_revision: 2,
    });
    assert.equal("vendor_id" in captured[1].body, false, "空 vendor_id 应省略以触发后端自动推导");
    assert.equal("region_id" in captured[1].body, false, "无 vendor_id 时严禁单独发送孤立 region_id");

    await cleanupLegacySecrets({ expectedRegistryRevision: 3 });
    assert.match(captured[2].url, /[/]api[/]ai[/]providers[/]cleanup-legacy$/);
    assert.equal(captured[2].method, "POST");
    assert.deepEqual(captured[2].body, { expected_registry_revision: 3 });
    await setAiSlotBinding("draw_image", { mode: "unbound" }, 4);
    assert.match(captured[3].url, /[/]api[/]ai[/]slots[/]draw_image$/);
    assert.equal(captured[3].method, "PUT");
    assert.deepEqual(captured[3].body, { binding: { mode: "unbound" }, expected_registry_revision: 4 });
  } finally {
    globalThis.fetch = prevFetch;
  }
});

test("slotModelMatch：能力真筛选、手工 capability_overrides 优先、unknown 独立归类、Jev 永不被 chat 过滤误杀", () => {
  // 1) Jev 决策槽位：jev-* / typesafe/jev-* 即使 detected_capabilities 与 capability_overrides 均为空也恒返回 match
  for (const jevSlot of ["voice_jev", "laser_feedback"]) {
    assert.equal(isJevModelId("jev-latest"), true);
    assert.equal(isJevModelId("typesafe/jev-1.14"), true);
    assert.equal(isJevModelId("typesafe/jev_1.15"), true);
    assert.equal(isJevModelId("my-org/jev.2"), true);
    assert.equal(isJevModelId("onejev-1.6"), false);

    assert.equal(
      slotModelMatch(jevSlot, { id: "jev-latest", detected_capabilities: [], capability_overrides: null, provenance: "heuristic_rule" }),
      "match",
      `${jevSlot} 下 jev-latest 绝不能被 chat 过滤误杀`,
    );
    assert.equal(
      slotModelMatch(jevSlot, { id: "typesafe/jev-1.14", detected_capabilities: [], capability_overrides: [], provenance: "heuristic_rule" }),
      "match",
      `${jevSlot} 下 typesafe/jev-1.14 恒返回 match`,
    );
    assert.equal(
      slotModelMatch(jevSlot, { id: "custom-mystery-v1", detected_capabilities: [], capability_overrides: null, provenance: "unknown" }),
      "unknown",
    );
    assert.equal(
      slotModelMatch(jevSlot, { id: "openai/gpt-4o-mini", detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "upstream_metadata" }),
      "mismatch",
    );
    assert.equal(
      slotModelMatch(jevSlot, { id: "text-embedding-3-small", detected_capabilities: [], capability_overrides: null, provenance: "heuristic_rule" }),
      "mismatch",
    );
  }

  // 2) 用户手工 capability_overrides 严格优先于 detected_capabilities 与 provenance
  assert.equal(
    slotModelMatch("draw_image", {
      id: "qwen-plus",
      detected_capabilities: ["chat"],
      capability_overrides: ["image_gen"],
      provenance: "heuristic_rule",
    }),
    "match",
  );
  assert.equal(
    slotModelMatch("voice_llm", {
      id: "qwen-plus",
      detected_capabilities: ["chat"],
      capability_overrides: ["image_gen"],
      provenance: "heuristic_rule",
    }),
    "mismatch",
  );
  assert.equal(
    slotModelMatch("draw_image", {
      id: "custom-unknown",
      detected_capabilities: [],
      capability_overrides: [],
      provenance: "unknown",
    }),
    "mismatch",
    "手工设为空数组 capability_overrides 时应为 mismatch 而非 unknown",
  );

  // 3) 自动检测与 unknown 判定
  assert.equal(
    slotModelMatch("draw_image", { id: "z-image-turbo", detected_capabilities: ["image_gen"], capability_overrides: null, provenance: "heuristic_rule" }),
    "match",
  );
  assert.equal(
    slotModelMatch("draw_image", { id: "z-image-turbo", detected_capabilities: ["image_gen"], capability_overrides: null, provenance: "heuristic_rule" }, { forEdit: true }),
    "mismatch",
  );
  assert.equal(
    slotModelMatch("draw_image", { id: "qwen-image-edit", detected_capabilities: ["image_edit"], capability_overrides: null, provenance: "heuristic_rule" }, { forEdit: true }),
    "match",
  );
  assert.equal(
    slotModelMatch("voice_vision", { id: "qwen-vl-max", detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "heuristic_rule" }),
    "match",
  );
  assert.equal(
    slotModelMatch("voice_vision", { id: "qwen-plus", detected_capabilities: ["chat"], capability_overrides: null, provenance: "heuristic_rule" }),
    "mismatch",
  );
  assert.equal(
    slotModelMatch("voice_tts", { id: "mystery-model", detected_capabilities: [], capability_overrides: null, provenance: "unknown" }),
    "unknown",
  );
  assert.equal(
    slotModelMatch("voice_asr", { id: "bge-large", detected_capabilities: [], capability_overrides: null, provenance: "heuristic_rule" }),
    "mismatch",
  );
});

test("partitionSlotModels：合并预设、拆分为 matched/unknown/hidden/total、豆包隔离 ASR/TTS 与搜索过滤", () => {
  const dsProv = {
    id: "p_ds",
    protocol: "dashscope",
    models: [
      { id: "qwen-plus", detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "heuristic_rule" },
      { id: "qwen-mystery", display_name: "神秘自定义模型", detected_capabilities: [], capability_overrides: null, provenance: "unknown" },
      { id: "qwen-image-plus", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: [], provenance: "heuristic_rule" },
    ],
  };

  // draw_image：内置生图模型合并进来，qwen-image-plus 因手工覆写 [] 进入 hidden，qwen-mystery 进入 unknown，qwen-plus 进入 hidden
  const imgPart = partitionSlotModels("draw_image", dsProv);
  assert.equal(imgPart.total, imgPart.matched.length + imgPart.unknown.length + imgPart.hidden.length);
  assert.ok(imgPart.matched.some((m) => m.id === "qwen-image-2.0-pro"));
  assert.ok(imgPart.matched.some((m) => m.id === "z-image-turbo"));
  assert.equal(imgPart.matched.some((m) => m.id === "qwen-image-edit"), false, "仅改图模型不应出现在生图 matched 中");
  assert.equal(imgPart.matched.some((m) => m.id === "qwen-image-plus"), false, "手工清空能力的模型必须从 matched 隐藏");
  assert.deepEqual(imgPart.unknown.map((m) => m.id), ["qwen-mystery"]);
  assert.ok(imgPart.hidden.some((m) => m.id === "qwen-plus"));
  assert.ok(imgPart.hidden.some((m) => m.id === "qwen-image-plus"));

  // draw_image forEdit=true：仅 image_edit 模型进 matched，z-image-turbo 进 hidden
  const editPart = partitionSlotModels("draw_image", dsProv, { forEdit: true });
  assert.ok(editPart.matched.some((m) => m.id === "qwen-image-2.0-pro"));
  assert.ok(editPart.matched.some((m) => m.id === "qwen-image-edit"));
  assert.equal(editPart.matched.some((m) => m.id === "z-image-turbo"), false);
  assert.ok(editPart.hidden.some((m) => m.id === "z-image-turbo"));

  // 搜索词同时匹配 id 与 display_name
  const searched = partitionSlotModels("draw_image", dsProv, { query: "神秘" });
  assert.equal(searched.total, 1);
  assert.deepEqual(searched.unknown.map((m) => m.id), ["qwen-mystery"]);
  assert.deepEqual(searched.matched, []);
  assert.deepEqual(searched.hidden, []);

  // 百炼 voice_tts 合并内置 TTS 模型
  assert.ok(DASHSCOPE_BUILTIN_TTS_MODELS.length >= 5);
  const dsTts = partitionSlotModels("voice_tts", dsProv);
  assert.ok(dsTts.matched.some((m) => m.id === "qwen3-tts-flash"));
  assert.ok(dsTts.matched.some((m) => m.id === "cosyvoice-v3.5-flash"));
  assert.ok(dsTts.hidden.some((m) => m.id === "qwen-plus"));

  // OpenRouter voice_jev 合并 typesafe/jev-* 并把对话模型归入 hidden
  assert.ok(OPENROUTER_BUILTIN_JEV_MODELS.some((m) => m.id === "typesafe/jev-1.14"));
  const orProv = {
    id: "p_or",
    protocol: "openrouter",
    models: [
      { id: "openai/gpt-4o-mini", detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "upstream_metadata" },
      { id: "vendor/unknown-x", detected_capabilities: [], capability_overrides: null, provenance: "unknown" },
    ],
  };
  const jevPart = partitionSlotModels("voice_jev", orProv);
  assert.deepEqual(jevPart.matched.map((m) => m.id), ["typesafe/jev-1.14", "typesafe/jev-1.13"]);
  assert.deepEqual(jevPart.unknown.map((m) => m.id), ["vendor/unknown-x"]);
  assert.deepEqual(jevPart.hidden.map((m) => m.id), ["openai/gpt-4o-mini"]);

  // 豆包继续隔离 ASR 与 TTS
  const doubaoProv = {
    id: "p_db",
    protocol: "doubao_ws",
    models: [
      { id: "volc.seedasr.sauc.duration", detected_capabilities: ["asr"], capability_overrides: null, provenance: "heuristic_rule" },
      { id: "seed-tts-2.0", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
    ],
  };
  const dbAsr = partitionSlotModels("voice_asr", doubaoProv);
  assert.ok(dbAsr.matched.every((m) => effectiveModelCapabilities(m).includes("asr")));
  assert.equal(dbAsr.hidden.some((m) => m.id === "seed-tts-2.0"), false, "豆包 ASR 必须隔离 TTS 模型");
  const dbTts = partitionSlotModels("voice_tts", doubaoProv);
  assert.ok(dbTts.matched.every((m) => effectiveModelCapabilities(m).includes("tts")));
  assert.equal(dbTts.hidden.some((m) => m.id === "volc.seedasr.sauc.duration"), false, "豆包 TTS 必须隔离 ASR 模型");
});

test("detectKeyVendorMismatch、sk-sp- 非对话槽位拦截与自定义 HTTPS 地址防呆", () => {
  // 明显跨厂商前缀 -> 返回目标建议厂商
  assert.deepEqual(
    detectKeyVendorMismatch("sk-or-v1-1234567890abcdef", "dashscope", FALLBACK_AI_CATALOG),
    { suggestedVendorId: "openrouter", suggestedVendorName: "OpenRouter" },
  );
  assert.deepEqual(
    detectKeyVendorMismatch("AIzaSyD1234567890abcdef", "dashscope", FALLBACK_AI_CATALOG),
    { suggestedVendorId: "gemini", suggestedVendorName: "Google Gemini 原生接口" },
  );
  assert.deepEqual(
    detectKeyVendorMismatch("sk-proj-1234567890abcdef", "dashscope", FALLBACK_AI_CATALOG),
    { suggestedVendorId: "openai", suggestedVendorName: "OpenAI" },
  );
  assert.deepEqual(
    detectKeyVendorMismatch("sk-sp-1234567890abcdef", "openai", FALLBACK_AI_CATALOG),
    { suggestedVendorId: "dashscope", suggestedVendorName: "阿里云百炼 DashScope" },
  );

  // 同厂商、通用 sk-、自定义中转或短输入 -> null
  assert.equal(detectKeyVendorMismatch("sk-or-v1-1234567890abcdef", "openrouter", FALLBACK_AI_CATALOG), null);
  assert.equal(detectKeyVendorMismatch("AIzaSyD1234567890abcdef", "gemini_native", FALLBACK_AI_CATALOG), null);
  assert.equal(detectKeyVendorMismatch("sk-1234567890abcdef", "dashscope", FALLBACK_AI_CATALOG), null);
  assert.equal(detectKeyVendorMismatch("sk-or-v1-1234567890abcdef", "custom_openai_compat", FALLBACK_AI_CATALOG), null);
  assert.equal(detectKeyVendorMismatch("sk-", "dashscope", FALLBACK_AI_CATALOG), null);
  assert.equal(detectKeyVendorMismatch("sk-sp-1234567890abcdef", "dashscope", FALLBACK_AI_CATALOG), null);

  // 百炼 sk-sp- 套餐密钥：对话槽放行，非对话槽拦截并给出明确中文提示
  for (const chatSlot of ["voice_llm", "draw_text"]) {
    assert.equal(dashscopeTokenPlanKeyError("sk-sp-1234567890", chatSlot), "");
    assert.equal(detectKeyVendorMismatch("sk-sp-1234567890", "dashscope", FALLBACK_AI_CATALOG, chatSlot), null);
  }
  for (const nonChatSlot of ["draw_image", "voice_tts", "voice_vision", "voice_asr", "voice_jev", "laser_feedback"]) {
    const msg = dashscopeTokenPlanKeyError("sk-sp-1234567890", nonChatSlot);
    assert.match(msg, /套餐密钥|sk-sp-/);
    assert.match(msg, /文本对话/);
    const hit = detectKeyVendorMismatch("sk-sp-1234567890", "dashscope", FALLBACK_AI_CATALOG, nonChatSlot);
    assert.equal(hit?.tokenPlanBlocked, true);
    assert.match(hit?.message || "", /sk-sp-/);
  }

  // 自定义 HTTPS 兼容地址：拦截明文 HTTP 与本机/内网 IP
  assert.equal(validateCustomHttpsProviderUrl("http://api.example.com/v1", FALLBACK_AI_CATALOG).ok, false);
  assert.match(validateCustomHttpsProviderUrl("http://127.0.0.1:11434/v1", FALLBACK_AI_CATALOG).error, /本机网关/);
  assert.match(validateCustomHttpsProviderUrl("https://127.0.0.1:8443/v1", FALLBACK_AI_CATALOG).error, /本机网关/);
  assert.match(validateCustomHttpsProviderUrl("https://192.168.1.20/v1", FALLBACK_AI_CATALOG).error, /本机网关/);
  assert.match(validateCustomHttpsProviderUrl("https://10.0.0.5/v1", FALLBACK_AI_CATALOG).error, /本机网关/);
  assert.equal(validateCustomHttpsProviderUrl("https://relay.example.com/v1", FALLBACK_AI_CATALOG).ok, true);

  // resolveProviderVendorId 与 providerUsedSlots 辅助函数
  assert.equal(
    resolveProviderVendorId({ protocol: "dashscope", base_url: "https://dashscope.aliyuncs.com" }, FALLBACK_AI_CATALOG),
    "dashscope",
  );
  const used = providerUsedSlots({
    slots: {
      voice_llm: { mode: "registry_ref", provider_id: "p_1", model_id: "qwen-plus", fallback: { provider_id: "p_2", model_id: "gpt-4o-mini" } },
      draw_image: { mode: "registry_ref", provider_id: "p_1", model_id: "qwen-image-2.0-pro" },
    },
  }, "p_1");
  assert.deepEqual(used.map((u) => u.slotId), ["draw_image", "voice_llm"]);
  const usedFb = providerUsedSlots({
    slots: {
      voice_llm: { mode: "registry_ref", provider_id: "p_1", model_id: "qwen-plus", fallback: { provider_id: "p_2", model_id: "gpt-4o-mini" } },
    },
  }, "p_2");
  assert.equal(usedFb.length, 1);
  assert.equal(usedFb[0].isFallback, true);
});

test("aiRegistryStore 同步与 InlineSlotConfigurator / KeyManagerDrawer SSR 渲染契约（零工程黑话、只读态守门）", async () => {
  // 1) Node 直接导入的 store 模块行为验证
  resetAiRegistryStoreForTests();
  try {
    await applyAiRegistryMutationResult(
      {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            registry_revision: 5,
            data: {
              id: "p_bl",
              name: "阿里云百炼",
              vendor_id: "dashscope",
              protocol: "dashscope",
              enabled: true,
              base_url: "https://dashscope.aliyuncs.com",
              key_requirement: "required",
              has_key: true,
              key_hint: "sk-ab••••9f2c",
              models: [
                { id: "qwen-plus", detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "heuristic_rule" },
                { id: "qwen-unlabeled", detected_capabilities: [], capability_overrides: null, provenance: "unknown" },
                { id: "qwen-image-2.0-pro", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null, provenance: "heuristic_rule" },
              ],
            },
            voice_sync: { saved_registry_revision: 5, applied_voice_registry_revision: 5, applied_mode: "hot_swapped" },
          },
        },
      },
      { sync: false },
    );
    await applyAiRegistryMutationResult(
      {
        registry_revision: 6,
        data: { mode: "registry_ref", provider_id: "p_bl", model_id: "qwen-plus", extras: {} },
      },
      { sync: false, slot: "voice_llm" },
    );

    const st = getAiRegistryState();
    assert.equal(st.snapshot.registry_revision, 6);
    assert.equal(st.snapshot.providers[0].key_hint, "sk-ab••••9f2c");
    assert.equal(st.snapshot.slots.voice_llm.model_id, "qwen-plus");
    assert.equal(st.voiceSync.applied_mode, "hot_swapped");

    openKeyManagerDrawer({ focusProviderId: "p_bl", openAdd: false });
    assert.equal(getKeyManagerDrawerState().open, true);
    assert.equal(getKeyManagerDrawerState().focusProviderId, "p_bl");
    closeKeyManagerDrawer();
    assert.equal(getKeyManagerDrawerState().open, false);
  } finally {
    resetAiRegistryStoreForTests();
  }

  // 2) Vite SSR 模块图内同步验证 InlineSlotConfigurator 与 KeyManagerDrawer 渲染契约
  const server = await getViteSsrServer();
  const ssrStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
  const { InlineSlotConfigurator } = await server.ssrLoadModule("/src/shared/ai/components/InlineSlotConfigurator.jsx");
  const { KeyManagerDrawer } = await server.ssrLoadModule("/src/shared/ai/components/KeyManagerDrawer.jsx");

  ssrStore.resetAiRegistryStoreForTests();
  try {
    await ssrStore.applyAiRegistryMutationResult(
      {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            registry_revision: 5,
            data: {
              id: "p_bl",
              name: "阿里云百炼",
              vendor_id: "dashscope",
              protocol: "dashscope",
              enabled: true,
              base_url: "https://dashscope.aliyuncs.com",
              key_requirement: "required",
              has_key: true,
              key_hint: "sk-ab••••9f2c",
              models: [
                { id: "qwen-plus", detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "heuristic_rule" },
                { id: "qwen-unlabeled", detected_capabilities: [], capability_overrides: null, provenance: "unknown" },
                { id: "qwen-image-2.0-pro", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null, provenance: "heuristic_rule" },
              ],
            },
            voice_sync: { saved_registry_revision: 5, applied_voice_registry_revision: 5, applied_mode: "hot_swapped" },
          },
        },
      },
      { sync: false },
    );
    await ssrStore.applyAiRegistryMutationResult(
      {
        registry_revision: 6,
        data: { mode: "registry_ref", provider_id: "p_bl", model_id: "qwen-plus", extras: {} },
      },
      { sync: false, slot: "voice_llm" },
    );

    const cfgHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: false, ...atProvider("p_bl") }),
    );
    assert.match(cfgHtml, /阿里云百炼/);
    assert.match(cfgHtml, /sk-ab••••9f2c/);
    assert.match(cfgHtml, /替换密钥/);
    assert.match(cfgHtml, /能做对话的模型 · 1 个/);
    assert.match(cfgHtml, /data-single-maker="Qwen"/, "直连单出品方应直显模型，不渲染折叠组头");
    assert.doesNotMatch(cfgHtml, /data-maker-group-toggle=/, "单出品方严禁渲染出品方折叠按钮");
    assert.match(cfgHtml, /qwen-plus/);
    assert.match(cfgHtml, /data-anchor-bar="voice_llm"/);
    assert.match(cfgHtml, /正在用/);
    assert.doesNotMatch(cfgHtml, /收起模型|使用云端模型/, "第二层不再有收起或二次确认按钮");
    assert.ok(
      cfgHtml.indexOf("data-provider-address") < cfgHtml.indexOf("data-keybar-provider")
        && cfgHtml.indexOf("data-keybar-provider") < cfgHtml.indexOf("data-model-id"),
      "自上而下是地址、密钥、模型",
    );

    const listHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: false }),
    );
    assert.match(listHtml, /data-source-screen="list"/, "默认先看到供应商列表");
    assert.match(listHtml, /dashscope\.aliyuncs\.com · 1 个可用模型 · 当前 qwen-plus/);
    assert.match(listHtml, /sk-ab••••9f2c/);
    assert.match(listHtml, /aria-checked="true"[^>]*data-use-source="p_bl"/);
    assert.doesNotMatch(listHtml, /data-model-id=/);
    assert.match(cfgHtml, /还有 1 个没标能力/);
    assert.match(cfgHtml, /已隐藏 1 个不能对话的/);
    assert.match(cfgHtml, /改能力/);
    assert.match(listHtml, /备用大模型/);
    assert.doesNotMatch(cfgHtml, /备用大模型/, "备用大模型和某一家供应商无关，只在供应商列表那层出现");
    assert.doesNotMatch(cfgHtml, /账本|配置版本 #/, "原地配置器界面严禁出现“账本”或“配置版本 #N”工程黑话");

    const readonlyCfgHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: true, ...atProvider("p_bl") }),
    );
    assert.match(readonlyCfgHtml, /仅支持在电脑端主窗口修改/);
    assert.doesNotMatch(readonlyCfgHtml, /替换密钥/);

    ssrStore.openKeyManagerDrawer({ focusProviderId: "p_bl", openAdd: false });
    const drawerHtml = renderToStaticMarkup(
      React.createElement(KeyManagerDrawer, { disabled: false }),
    );
    assert.match(drawerHtml, /模型与密钥/);
    assert.match(drawerHtml, /添加服务商/);
    assert.match(drawerHtml, /sk-ab••••9f2c/);
    assert.match(drawerHtml, /查看模型 \/ 改能力 \(3\)/);
    assert.match(drawerHtml, /清理旧密钥/);
    assert.doesNotMatch(drawerHtml, /账本|配置版本 #/, "密钥总管抽屉严禁出现“账本”或“配置版本 #N”工程黑话");

    const readonlyDrawerHtml = renderToStaticMarkup(
      React.createElement(KeyManagerDrawer, { disabled: true }),
    );
    assert.match(readonlyDrawerHtml, /仅支持在电脑端主窗口修改/);
    assert.doesNotMatch(readonlyDrawerHtml, /清理旧密钥/);

    ssrStore.closeKeyManagerDrawer();
    const closedDrawerHtml = renderToStaticMarkup(React.createElement(KeyManagerDrawer, {}));
    assert.equal(closedDrawerHtml, "");
  } finally {
    ssrStore.resetAiRegistryStoreForTests();
  }
});

test("aiRegistryStore：voice_sync pending 持续轮询、满 60 秒超时停轮询、retryVoiceSyncPoll 立即刷新并重启轮询直至收敛", async () => {
  const waitUntil = async (predicate, timeoutMs = 1000) => {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (predicate()) return;
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    assert.fail("等待条件成立超时");
  };

  let fakeNow = 1_000;
  resetAiRegistryStoreForTests({
    pollIntervalMs: 10,
    pollTimeoutMs: 60_000,
    now: () => fakeNow,
  });

  const prevFetch = globalThis.fetch;
  let fetchCount = 0;
  let serverSyncMode = "pending";
  let unsub = null;
  let unsubExtra = null;

  try {
    globalThis.fetch = async (url) => {
      assert.match(String(url), /[/]api[/]ai[/]providers$/);
      fetchCount += 1;
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({
          success: true,
          result: {
            schema_version: 1,
            initialized: true,
            registry_revision: 10,
            lifecycle: "registry_active",
            providers: [],
            slots: {},
            voice_sync: {
              saved_registry_revision: 10,
              applied_voice_registry_revision: serverSyncMode === "pending" ? 9 : 10,
              applied_mode: serverSyncMode,
            },
          },
        }),
      };
    };

    unsub = subscribeAiRegistry(() => {});

    // 1) 收到 pending 变更后在 60 秒窗口内自动轮询（不重叠、不误判超时）
    await applyAiRegistryMutationResult(
      {
        registry_revision: 10,
        voice_sync: {
          saved_registry_revision: 10,
          applied_voice_registry_revision: 9,
          applied_mode: "pending",
        },
      },
      { sync: false },
    );
    assert.equal(getAiRegistryState().voiceSync?.applied_mode, "pending");
    assert.equal(getAiRegistryState().voiceSyncTimedOut, false);

    fakeNow = 30_000;
    await waitUntil(() => fetchCount >= 2);
    assert.equal(getAiRegistryState().voiceSyncTimedOut, false, "未满 60 秒前不得标记超时");

    // 2) 满 60 秒触发超时并彻底停止轮询；期间新增订阅者不得偷偷重启轮询
    fakeNow = 61_000;
    await waitUntil(() => getAiRegistryState().voiceSyncTimedOut === true);
    const countAtTimeout = fetchCount;
    unsubExtra = subscribeAiRegistry(() => {});
    await new Promise((resolve) => setTimeout(resolve, 40));
    assert.equal(fetchCount, countAtTimeout, "超时后应停止轮询，新增订阅者也不得私自重启");

    // 3) SSR 验证 InlineSlotConfigurator 在超时态明确展示「立即刷新」按钮
    const server = await getViteSsrServer();
    const ssrStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
    const { InlineSlotConfigurator } = await server.ssrLoadModule("/src/shared/ai/components/InlineSlotConfigurator.jsx");
    let ssrNow = 1_000;
    ssrStore.resetAiRegistryStoreForTests({ pollIntervalMs: 5, pollTimeoutMs: 60_000, now: () => ssrNow });
    const ssrUnsub = ssrStore.subscribeAiRegistry(() => {});
    try {
      await ssrStore.applyAiRegistryMutationResult(
        {
          registry_revision: 10,
          voice_sync: { saved_registry_revision: 10, applied_voice_registry_revision: 9, applied_mode: "pending" },
        },
        { sync: false },
      );
      const pendingHtml = renderToStaticMarkup(React.createElement(InlineSlotConfigurator, { slotId: "voice_llm" }));
      assert.match(pendingHtml, /正在同步最新模型配置/);
      ssrNow = 61_000;
      await waitUntil(() => ssrStore.getAiRegistryState().voiceSyncTimedOut === true);
      const timedOutHtml = renderToStaticMarkup(React.createElement(InlineSlotConfigurator, { slotId: "voice_llm" }));
      assert.match(timedOutHtml, /语音服务热同步等待超时/);
      assert.match(timedOutHtml, /立即刷新/);
    } finally {
      ssrUnsub();
      ssrStore.resetAiRegistryStoreForTests();
    }

    // 4) 点击「立即刷新」调用 retryAiRegistryVoiceSyncPoll：复位超时态、立即发一次请求、若仍 pending 则重开新 60 秒窗口
    const countBeforeRetry = fetchCount;
    await retryAiRegistryVoiceSyncPoll();
    assert.equal(getAiRegistryState().voiceSyncTimedOut, false, "retryAiRegistryVoiceSyncPoll 必须清除超时标志");
    assert.equal(fetchCount, countBeforeRetry + 1, "retryAiRegistryVoiceSyncPoll 必须立即发一次刷新请求");

    // 推进到距重启后 30 秒（新窗口未满 60 秒），继续轮询；随后后端收敛为 hot_swapped，自动停轮询
    fakeNow = 91_000;
    await waitUntil(() => fetchCount >= countBeforeRetry + 2);
    assert.equal(getAiRegistryState().voiceSyncTimedOut, false, "重启后的新 60 秒窗口内不得提前超时");

    serverSyncMode = "hot_swapped";
    await waitUntil(() => getAiRegistryState().voiceSync?.applied_mode === "hot_swapped");
    const countAfterConverged = fetchCount;
    await new Promise((resolve) => setTimeout(resolve, 40));
    assert.equal(fetchCount, countAfterConverged, "收敛为 hot_swapped 后必须彻底停止后台轮询");
    assert.equal(getAiRegistryState().voiceSyncTimedOut, false);
  } finally {
    unsubExtra?.();
    unsub?.();
    globalThis.fetch = prevFetch;
    resetAiRegistryStoreForTests();
  }
});

test("Batch 1C：slotModelMatch 兼容 public_catalog、inferModelMaker、formatContextWindow、filterLatestPerFamily 与 groupModelsByMaker", () => {
  // 1) slotModelMatch：public_catalog 与 upstream_metadata/heuristic_rule 同属已知来源，严格低于 capability_overrides，Jev 防误杀
  assert.equal(
    slotModelMatch("voice_vision", {
      id: "kimi-k2.5",
      detected_capabilities: ["chat", "vision", "tool_use"],
      capability_overrides: null,
      provenance: "public_catalog",
    }),
    "match",
  );
  assert.equal(
    slotModelMatch("draw_image", {
      id: "kimi-k2.5",
      detected_capabilities: ["chat", "vision"],
      capability_overrides: null,
      provenance: "public_catalog",
    }),
    "mismatch",
  );
  assert.equal(
    slotModelMatch("voice_llm", {
      id: "bge-m3",
      detected_capabilities: [],
      capability_overrides: null,
      provenance: "public_catalog",
    }),
    "mismatch",
    "public_catalog 已确认无对话能力的模型归入 mismatch 而非 unknown",
  );
  assert.equal(
    slotModelMatch("voice_vision", {
      id: "kimi-k2.5",
      detected_capabilities: ["chat", "vision"],
      capability_overrides: ["chat"],
      provenance: "public_catalog",
    }),
    "mismatch",
    "手工 capability_overrides 必须严格优先于 public_catalog",
  );
  assert.equal(
    slotModelMatch("draw_image", {
      id: "kimi-k2.5",
      detected_capabilities: ["chat"],
      capability_overrides: ["image_gen"],
      provenance: "public_catalog",
    }),
    "match",
  );
  for (const jevSlot of ["voice_jev", "laser_feedback"]) {
    assert.equal(
      slotModelMatch(jevSlot, {
        id: "typesafe/jev-1.14",
        detected_capabilities: [],
        capability_overrides: null,
        provenance: "public_catalog",
      }),
      "match",
      `${jevSlot} 下 jev-* 绝不能被 public_catalog 误杀`,
    );
    assert.equal(
      slotModelMatch(jevSlot, {
        id: "deepseek/deepseek-v3",
        detected_capabilities: ["chat"],
        capability_overrides: null,
        provenance: "public_catalog",
      }),
      "mismatch",
    );
  }

  // 2) MAKER_ORDER 与 inferModelMaker：优先取后端 maker，离线纯函数准确推导
  assert.deepEqual(MAKER_ORDER, [
    "DeepSeek",
    "Qwen",
    "智谱",
    "MiniMax",
    "阶跃星辰",
    "Kimi",
    "豆包",
    "OpenAI",
    "Claude",
    "Gemini",
    "xAI",
    "Llama",
    "Mistral",
    "其他",
  ]);
  assert.equal(inferModelMaker({ id: "custom-model-x", maker: "智谱" }), "智谱", "优先采信后端视图 maker");
  assert.equal(inferModelMaker({ id: "openai/gpt-4o", maker: "其他" }), "其他", "后端明确返回其他时保持尊重");
  const makerCases = [
    [{ id: "deepseek-ai/DeepSeek-V3" }, "DeepSeek"],
    [{ id: "deepseek/deepseek-r1-distill-qwen-32b" }, "DeepSeek"],
    [{ id: "qwen-vl-max" }, "Qwen"],
    [{ id: "Pro/Qwen/Qwen3-235B-A22B" }, "Qwen"],
    [{ id: "qwq-32b" }, "Qwen"],
    [{ id: "qvq-72b" }, "Qwen"],
    [{ id: "wan2.7-image" }, "Qwen"],
    [{ id: "wanx2.1-imageedit" }, "Qwen"],
    [{ id: "cosyvoice-v3.5-flash" }, "Qwen"],
    [{ id: "z-image-turbo" }, "Qwen"],
    [{ id: "ZHIPU/GLM-5.4" }, "智谱"],
    [{ id: "zai-org/GLM-4.7" }, "智谱"],
    [{ id: "MiniMaxAI/MiniMax-M2.5" }, "MiniMax"],
    [{ id: "abab6.5s-chat" }, "MiniMax"],
    [{ id: "stepfun/step-3.5-flash" }, "阶跃星辰"],
    [{ id: "stepaudio-3-chat" }, "阶跃星辰"],
    [{ id: "moonshotai/Kimi-K2.5" }, "Kimi"],
    [{ id: "moonshot-v1-128k" }, "Kimi"],
    [{ id: "doubao-seed-1.6" }, "豆包"],
    [{ id: "volc.seedasr.sauc.duration" }, "豆包"],
    [{ id: "openai/gpt-4o-mini" }, "OpenAI"],
    [{ id: "o3-mini" }, "OpenAI"],
    [{ id: "anthropic/claude-sonnet-4" }, "Claude"],
    [{ id: "google/gemini-2.5-pro" }, "Gemini"],
    [{ id: "nano-banana-2.1" }, "Gemini"],
    [{ id: "gemini-nano-banana-3" }, "Gemini"],
    [{ id: "x-ai/grok-4" }, "xAI"],
    [{ id: "meta-llama/llama-3.3-70b-instruct" }, "Llama"],
    [{ id: "codellama-34b" }, "Llama"],
    [{ id: "mistralai/mistral-large-2411" }, "Mistral"],
    [{ id: "voxtral-mini" }, "Mistral"],
    [{ id: "gpt-sovits" }, "其他"],
    [{ id: "typesafe/jev-1.14" }, "其他"],
    [{ id: "flux-local" }, "其他"],
  ];
  for (const [input, expected] of makerCases) {
    assert.equal(inferModelMaker(input), expected, `${input.id} 应归入 ${expected}`);
  }

  // 3) formatContextWindow：合法正整数紧凑格式化，无效值返回空串
  assert.equal(formatContextWindow(1_000_000), "1M");
  assert.equal(formatContextWindow(1_048_576), "1M");
  assert.equal(formatContextWindow(1_500_000), "1.5M");
  assert.equal(formatContextWindow(2_000_000), "2M");
  assert.equal(formatContextWindow(2_097_152), "2M");
  assert.equal(formatContextWindow(128_000), "128K");
  assert.equal(formatContextWindow(131_072), "128K");
  assert.equal(formatContextWindow(200_000), "200K");
  assert.equal(formatContextWindow(32_768), "32K");
  assert.equal(formatContextWindow(512), "512");
  for (const invalid of [null, undefined, 0, -100, NaN, Infinity, "128000", 12.5]) {
    assert.equal(formatContextWindow(invalid), "", `无效值 ${String(invalid)} 应返回空串`);
  }

  // 4) filterLatestPerFamily：默认折叠旧款、同日并列保留、正在用/手改/手加永不折叠、无日期不误藏
  const familyModels = [
    // DeepSeek v3/v4 同词干：旧款被折叠，最新保留
    { id: "deepseek-v3-2024-12-26", family: "deepseek", release_date: "2024-12-26" },
    { id: "deepseek-v3-0324", family: "deepseek", release_date: "2025-03-24" },
    { id: "deepseek-v4", family: "deepseek", release_date: "2026-08-01" },
    // 同日并列保留（GLM-5.4 两条不同渠道 ID），旧代 GLM-4.5 / GLM-5.0 折叠
    { id: "glm-4.5", display_name: "GLM-4.5", family: "glm", release_date: "2025-07-28" },
    { id: "glm-5.4", display_name: "GLM-5.4", family: "glm", release_date: "2026-03-01" },
    { id: "ZHIPU/GLM-5.4", display_name: "GLM-5.4", family: "glm", release_date: "2026-03-01" },
    { id: "glm-5.0", display_name: "GLM-5.0", family: "glm", release_date: "2025-11-01" },
    // 正在用（pinnedIds）的旧款永不折叠（与 qwen-plus-2026-08-03 同词干）
    { id: "qwen-plus-2024-06-01", family: "qwen-plus", release_date: "2024-06-01" },
    // 手工添加（source === "manual"）的旧款永不折叠
    { id: "qwen-plus-2024-07-01", family: "qwen-plus", release_date: "2024-07-01", source: "manual" },
    // 手工改过能力（capability_overrides 为数组）的旧款永不折叠
    { id: "qwen-plus-2024-08-01", family: "qwen-plus", release_date: "2024-08-01", capability_overrides: ["chat"] },
    { id: "qwen-plus-2025-01-25", family: "qwen-plus", release_date: "2025-01-25" },
    { id: "qwen-plus-2026-08-03", family: "qwen-plus", release_date: "2026-08-03" },
    // GPT-5.4 vs GPT-5.5 同词干正常折叠
    { id: "gpt-5.4", family: "gpt", release_date: "2026-03-05" },
    { id: "gpt-5.5", family: "gpt", release_date: "2026-04-23" },
    // 无 family 且无 release_date、无日期后缀：永不折叠
    { id: "custom-mystery-a" },
    { id: "custom-mystery-b" },
    // 有 family 但无 release_date：滚动别名不误藏
    { id: "qwen-plus", family: "qwen-plus" },
    // 无 family/release_date 但带日期后缀与 :free tag：按日期保留最新、同日并列保留
    { id: "openai/gpt-4o-2024-05-13" },
    { id: "openai/gpt-4o-2024-08-06" },
    { id: "openai/gpt-4o-2024-08-06:free" },
    // 无 family/release_date 仅有无年份 4 位后缀：不瞎猜顺序，全部保留不误藏
    { id: "kimi-k2-0324" },
    { id: "kimi-k2-1226" },
  ];
  const latestRes = filterLatestPerFamily(familyModels, { pinnedIds: new Set(["qwen-plus-2024-06-01"]) });
  const visibleIds = latestRes.visible.map((m) => m.id);
  assert.equal(
    latestRes.collapsedCount,
    7,
    "应折叠 deepseek-v3-2024-12-26、deepseek-v3-0324、glm-4.5、glm-5.0、qwen-plus-2025-01-25、gpt-5.4、openai/gpt-4o-2024-05-13 共 7 个旧款",
  );
  assert.equal(visibleIds.includes("deepseek-v3-2024-12-26"), false);
  assert.equal(visibleIds.includes("deepseek-v3-0324"), false);
  assert.equal(visibleIds.includes("deepseek-v4"), true);
  assert.equal(visibleIds.includes("glm-4.5"), false);
  assert.equal(visibleIds.includes("glm-5.4"), true);
  assert.equal(visibleIds.includes("ZHIPU/GLM-5.4"), true);
  assert.equal(visibleIds.includes("glm-5.0"), false);
  assert.equal(visibleIds.includes("qwen-plus-2024-06-01"), true, "pinnedIds 永不折叠");
  assert.equal(visibleIds.includes("qwen-plus-2024-07-01"), true, "source=manual 永不折叠");
  assert.equal(visibleIds.includes("qwen-plus-2024-08-01"), true, "capability_overrides 永不折叠");
  assert.equal(visibleIds.includes("qwen-plus-2025-01-25"), false);
  assert.equal(visibleIds.includes("qwen-plus-2026-08-03"), true);
  assert.equal(visibleIds.includes("gpt-5.4"), false);
  assert.equal(visibleIds.includes("gpt-5.5"), true);
  assert.equal(visibleIds.includes("custom-mystery-a"), true, "无 family 和 release_date 永不折叠");
  assert.equal(visibleIds.includes("custom-mystery-b"), true);
  assert.equal(visibleIds.includes("qwen-plus"), true, "无日期滚动别名永不误藏");
  assert.equal(visibleIds.includes("openai/gpt-4o-2024-05-13"), false);
  assert.equal(visibleIds.includes("openai/gpt-4o-2024-08-06"), true);
  assert.equal(visibleIds.includes("openai/gpt-4o-2024-08-06:free"), true);
  assert.equal(visibleIds.includes("kimi-k2-0324"), true, "无年份 4 位后缀不误藏");
  assert.equal(visibleIds.includes("kimi-k2-1226"), true);

  // 5) groupModelsByMaker：按 MAKER_ORDER 排序、跳过空组、同组重名消歧
  const grouped = groupModelsByMaker([
    { id: "mistralai/mistral-large", display_name: "Mistral Large" },
    { id: "glm-5.4", display_name: "GLM-5.4" },
    { id: "ZHIPU/GLM-5.4", display_name: "GLM-5.4" },
    { id: "ZHIPU/GLM-4.5", display_name: "GLM-4.5" },
    { id: "deepseek/deepseek-v3", display_name: "DeepSeek V3" },
    { id: "flux-local" },
  ]);
  assert.deepEqual(
    grouped.map((g) => g.maker),
    ["DeepSeek", "智谱", "Mistral", "其他"],
    "分组必须严格遵循 MAKER_ORDER 且不返回空组",
  );
  const zhipuGroup = grouped.find((g) => g.maker === "智谱");
  assert.equal(zhipuGroup.models.length, 3, "重名两条模型必须都保留");
  assert.equal(zhipuGroup.duplicateNames.has("glm-5.4"), true);
  assert.equal(zhipuGroup.duplicateNames.has("glm-4.5"), false);
  assert.equal(modelShortDisplayName({ id: "ZHIPU/GLM-5.4", display_name: null }), "GLM-5.4");
  assert.equal(modelShortDisplayName({ id: "ZHIPU/GLM-5.4", display_name: "ZHIPU/GLM-5.4" }), "GLM-5.4");

  // 6) R1 Important #1 & #2 回归：特化变体分桶不互藏在售主力款 + ID 显式日期优先于基础款旧日期
  const variantSplit = filterLatestPerFamily([
    // gpt-luna：主力款不被 healthcare 藏掉，但旧代 5.6 仍折叠
    { id: "gpt-5.6-luna", family: "gpt-luna", release_date: "2026-05-01" },
    { id: "gpt-6-luna", family: "gpt-luna", release_date: "2026-09-22" },
    { id: "gpt-6-luna-pro", family: "gpt-luna", release_date: "2026-09-22" },
    { id: "gpt-6-luna-healthcare", family: "gpt-luna", release_date: "2026-12-11" },
    // gpt-terra：主力款不被 healthcare 藏掉
    { id: "gpt-5.6-terra", family: "gpt-terra", release_date: "2026-05-01" },
    { id: "gpt-6.1-terra", family: "gpt-terra", release_date: "2026-10-26" },
    { id: "gpt-6.1-terra-healthcare", family: "gpt-terra", release_date: "2026-12-11" },
    // minimax-m：m4 主力款不被 m4-highspeed 藏掉，旧代 m3 / m2.7-highspeed 各自折叠
    { id: "minimax-m3", family: "minimax-m", release_date: "2026-06-01" },
    { id: "minimax-m4", family: "minimax-m", release_date: "2026-12-03" },
    { id: "minimax-m2.7-highspeed", family: "minimax-m", release_date: "2026-03-18" },
    { id: "minimax-m4-highspeed", family: "minimax-m", release_date: "2026-12-14" },
    // glm-flash：5.3-flash 不被 5.3-flashx 藏掉，也不被 6 位快照 260828 压掉，旧代 4.7 各自折叠
    { id: "glm-4.7-flash", family: "glm-flash", release_date: "2026-01-19" },
    { id: "glm-4.7-flashx", family: "glm-flash", release_date: "2026-01-19" },
    { id: "glm-5.3-flash", family: "glm-flash", release_date: "2026-08-26" },
    { id: "glm-5-3-flash-260828", family: "glm-flash", release_date: "2026-08-26" },
    { id: "glm-5.3-flashx", family: "glm-flash", release_date: "2026-09-18" },
  ]);
  const variantVis = new Set(variantSplit.visible.map((m) => m.id));
  for (const mustStay of [
    "gpt-6-luna",
    "gpt-6-luna-pro",
    "gpt-6-luna-healthcare",
    "gpt-6.1-terra",
    "gpt-6.1-terra-healthcare",
    "minimax-m4",
    "minimax-m4-highspeed",
    "glm-5.3-flash",
    "glm-5-3-flash-260828",
    "glm-5.3-flashx",
  ]) {
    assert.equal(variantVis.has(mustStay), true, `主力款/独立变体 ${mustStay} 绝不能被互藏`);
  }
  for (const mustFold of ["gpt-5.6-luna", "gpt-5.6-terra", "minimax-m3", "minimax-m2.7-highspeed", "glm-4.7-flash", "glm-4.7-flashx"]) {
    assert.equal(variantVis.has(mustFold), false, `同变体旧代 ${mustFold} 应正常折叠`);
  }

  // Important #2：ID 自带显式完整日期（YYYY-MM-DD / YYYYMMDD）优先于基础款旧 release_date
  const idDateWins = filterLatestPerFamily([
    { id: "qwen3.8-max", family: "qwen-max", release_date: "2026-08-03" },
    { id: "qwen3.8-max-2026-12-10", family: "qwen-max", release_date: "2026-08-03" },
  ]);
  assert.deepEqual(
    idDateWins.visible.map((m) => m.id),
    ["qwen3.8-max-2026-12-10"],
    "ID 显式日期 2026-12-10 必须优先于基础款旧日期 2026-08-03",
  );
  const olderIdDateFolds = filterLatestPerFamily([
    { id: "claude-opus-4-5", family: "claude-opus", release_date: "2025-11-24" },
    { id: "claude-opus-4-5-20251101", family: "claude-opus", release_date: "2025-11-24" },
  ]);
  assert.deepEqual(
    olderIdDateFolds.visible.map((m) => m.id),
    ["claude-opus-4-5"],
    "ID 显式旧日期 20251101 应折叠于较新的基础款 2025-11-24 之下",
  );

  // 用真实内置快照样本强制断言（严禁缺失时静默跳过）+ 遍历全量 500 条快照的通用词干不变量
  const snapshotPath = path.resolve(
    path.dirname(fileURLToPath(import.meta.url)),
    "../../crates/moss-ai-protocol/data/model_catalog_snapshot.json",
  );
  assert.ok(fs.existsSync(snapshotPath), "内置 model_catalog_snapshot.json 必须存在");
  const snap = JSON.parse(fs.readFileSync(snapshotPath, "utf8"));
  const snapEntries = Object.entries(snap.models || {});
  assert.ok(snapEntries.length >= 400, `内置快照模型数过少: ${snapEntries.length}`);
  const snapModels = snapEntries.map(([id, rec]) => ({
    id,
    display_name: rec.n || null,
    family: rec.f || null,
    release_date: rec.r || null,
  }));

  // 显式核对全部 9 组关键模型均存在于真实快照且不被异词干变体藏掉
  const mustExistInSnapshot = [
    "kimi-k3",
    "kimi-k2.8-preview",
    "gemini-4-neon",
    "gemini-4-hydrogen",
    "gemini-4-carbon",
    "gemini-4-argon",
    "gemini-helium",
    "gpt-5.5",
    "gpt-daybreak-red-latest",
    "gemma-4-31b-it",
    "gemma-4-12b-it",
    "mimo-v2.6-flash",
    "mimo-v2.6-flash-mopd",
    "gpt-6-luna",
    "gpt-6-luna-healthcare",
    "gpt-6.1-terra",
    "gpt-6.1-terra-healthcare",
    "minimax-m4",
    "minimax-m4-highspeed",
    "glm-5.3-flash",
    "glm-5.3-flashx",
  ];
  for (const id of mustExistInSnapshot) {
    assert.ok(snap.models[id], `真实快照必须包含回归样本 ${id}`);
  }

  // gpt-5.5 不被 gpt-daybreak-red-latest 藏掉（真实快照子集，不含更晚代同词干 gpt-5.6）
  const gptPair = filterLatestPerFamily([
    { id: "gpt-5.5", family: snap.models["gpt-5.5"].f, release_date: snap.models["gpt-5.5"].r },
    {
      id: "gpt-daybreak-red-latest",
      family: snap.models["gpt-daybreak-red-latest"].f,
      release_date: snap.models["gpt-daybreak-red-latest"].r,
    },
  ]);
  assert.deepEqual(
    gptPair.visible.map((m) => m.id),
    ["gpt-5.5", "gpt-daybreak-red-latest"],
    "gpt-5.5 绝不能被 gpt-daybreak-red-latest 藏掉",
  );

  // 全量 500 条真实快照过滤：9 组关键主力款与参数尺寸/非版本词变体全部保留
  const snapFiltered = filterLatestPerFamily(snapModels);
  const snapVisible = new Set(snapFiltered.visible.map((m) => m.id));
  for (const mustKeep of [
    "kimi-k3",
    "kimi-k2.8-preview",
    "gemini-4-neon",
    "gemini-4-hydrogen",
    "gemini-4-carbon",
    "gemini-4-argon",
    "gemini-helium",
    "gpt-5.6",
    "gpt-daybreak-red-latest",
    "gemma-4-31b-it",
    "gemma-4-12b-it",
    "mimo-v2.6-flash",
    "mimo-v2.6-flash-mopd",
    "gpt-6-luna",
    "gpt-6-luna-healthcare",
    "gpt-6.1-terra",
    "gpt-6.1-terra-healthcare",
    "minimax-m4",
    "minimax-m4-highspeed",
    "glm-5.3-flash",
    "glm-5.3-flashx",
  ]) {
    assert.ok(snap.models[mustKeep], `真实快照必须包含 ${mustKeep}`);
    assert.equal(snapVisible.has(mustKeep), true, `全量快照过滤下 ${mustKeep} 不得被藏掉`);
  }

  // 通用不变量：全量 500 条真实快照中，任意被折叠模型必须存在同出品方、剥离日期与版本号后词干严格一致的保留模型
  const independentStem = (modelId) => {
    const tail = modelId.trim().toLowerCase().replace(/^~/, "").split("/").pop().replace(/:[^/]+$/, "");
    const stripped = tail
      .replace(/-(?:202\d-\d{2}-\d{2}|202\d\d{4}|\d{2}-202\d|(?:2[3-9]|3\d)\d{4}|\d{2}-\d{2}|\d{4})$/, "");
    return stripped
      .replace(/_/g, "-")
      .split("-")
      .filter((seg) => seg && !/^\d+(?:\.\d+)*$/.test(seg))
      .map((seg) => seg.replace(/^([a-z]+)\d+(?:\.\d+)*$/, "$1"))
      .join("-");
  };
  const retainedByStem = new Map();
  for (const m of snapFiltered.visible) {
    const key = `${inferModelMaker(m)}::${independentStem(m.id)}`;
    const list = retainedByStem.get(key) || [];
    list.push(m);
    retainedByStem.set(key, list);
  }
  assert.ok(snapFiltered.collapsedCount > 0, "全量快照中应存在正常折叠的同词干旧版本");
  for (const m of snapModels) {
    if (snapVisible.has(m.id)) continue;
    const key = `${inferModelMaker(m)}::${independentStem(m.id)}`;
    const winners = retainedByStem.get(key) || [];
    assert.ok(
      winners.length > 0,
      `不变量违背：被折叠模型 ${m.id}（词干 ${key}）缺少同词干保留模型`,
    );
    assert.ok(
      winners.some((w) => independentStem(w.id) === independentStem(m.id)),
      `不变量违背：被折叠模型 ${m.id} 与保留模型词干不一致`,
    );
  }
});

test("Batch 1C SSR：聚合多家族默认每系最新+横向紧凑胶囊+重名消歧+抽屉目录摘要", async () => {
  const server = await getViteSsrServer();
  const ssrStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
  const { InlineSlotConfigurator } = await server.ssrLoadModule("/src/shared/ai/components/InlineSlotConfigurator.jsx");
  const { KeyManagerDrawer } = await server.ssrLoadModule("/src/shared/ai/components/KeyManagerDrawer.jsx");

  const aggModels = [
    { id: "deepseek/deepseek-v3-2024-12-26", display_name: "DeepSeek V3", maker: "DeepSeek", family: "deepseek-v3", release_date: "2024-12-26", context_window: 131_072, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
    { id: "deepseek/deepseek-v3-0324", display_name: "DeepSeek V3", maker: "DeepSeek", family: "deepseek-v3", release_date: "2025-03-24", context_window: 131_072, detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "public_catalog" },
    { id: "deepseek/deepseek-r1", display_name: "DeepSeek R1", maker: "DeepSeek", family: "deepseek-r1", release_date: "2025-05-28", context_window: 131_072, detected_capabilities: ["chat", "reasoning"], capability_overrides: null, provenance: "public_catalog" },
    { id: "qwen/qwen3-max-2025-01-01", display_name: "Qwen3 Max", maker: "Qwen", family: "qwen3-max", release_date: "2025-01-01", context_window: 131_072, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
    { id: "qwen/qwen3-max", display_name: "Qwen3 Max", maker: "Qwen", family: "qwen3-max", release_date: "2025-09-01", context_window: 262_144, detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "public_catalog" },
    { id: "qwen/qwen3-vl", display_name: "Qwen3 VL", maker: "Qwen", family: "qwen3-vl", release_date: "2025-09-10", context_window: 131_072, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "glm-5.4", display_name: "GLM-5.4", maker: "智谱", family: "glm-5", release_date: "2026-03-01", context_window: 131_072, detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "public_catalog" },
    { id: "ZHIPU/GLM-5.4", display_name: "GLM-5.4", maker: "智谱", family: "glm-5", release_date: "2026-03-01", context_window: 131_072, detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "public_catalog" },
    { id: "glm-5.0", display_name: "GLM-5.0", maker: "智谱", family: "glm-5", release_date: "2025-11-01", context_window: 131_072, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
    { id: "minimax/minimax-m2", display_name: "MiniMax M2", maker: "MiniMax", family: "minimax-m2", release_date: "2025-10-01", context_window: 1_000_000, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
    { id: "stepfun/step-3", display_name: "Step 3", maker: "阶跃星辰", family: "step-3", release_date: "2025-07-30", context_window: 128_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "moonshotai/kimi-k2.5", display_name: "Kimi K2.5", maker: "Kimi", family: "kimi-k2", release_date: "2026-01-20", context_window: 262_144, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "moonshotai/kimi-k2-2025-07-11", display_name: "Kimi K2", maker: "Kimi", family: "kimi-k2", release_date: "2025-07-11", context_window: 131_072, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
    { id: "bytedance/doubao-seed-1.6", display_name: "Doubao Seed 1.6", maker: "豆包", family: "doubao-seed", release_date: "2025-06-15", context_window: 256_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "openai/gpt-4o-2024-05-13", display_name: "GPT-4o", maker: "OpenAI", family: "gpt-4o", release_date: "2024-05-13", context_window: 128_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "openai/gpt-4o", display_name: "GPT-4o", maker: "OpenAI", family: "gpt-4o", release_date: "2024-11-20", context_window: 128_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "openai/gpt-4.1", display_name: "GPT-4.1", maker: "OpenAI", family: "gpt-4.1", release_date: "2025-04-14", context_window: 1_048_576, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "openai/o4-mini", display_name: "o4-mini", maker: "OpenAI", family: "o4", release_date: "2025-04-16", context_window: 200_000, detected_capabilities: ["chat", "reasoning"], capability_overrides: null, provenance: "public_catalog" },
    { id: "anthropic/claude-sonnet-4", display_name: "Claude Sonnet 4", maker: "Claude", family: "claude-sonnet", release_date: "2025-05-22", context_window: 200_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "anthropic/claude-opus-4", display_name: "Claude Opus 4", maker: "Claude", family: "claude-opus", release_date: "2025-05-22", context_window: 200_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "google/gemini-2.5-pro", display_name: "Gemini 2.5 Pro", maker: "Gemini", family: "gemini-pro", release_date: "2025-06-17", context_window: 1_048_576, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "google/gemini-2.5-flash", display_name: "Gemini 2.5 Flash", maker: "Gemini", family: "gemini-flash", release_date: "2025-06-17", context_window: 1_048_576, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "x-ai/grok-4", display_name: "Grok 4", maker: "xAI", family: "grok", release_date: "2025-07-09", context_window: 256_000, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
    { id: "meta-llama/llama-4-maverick", display_name: "Llama 4 Maverick", maker: "Llama", family: "llama-4", release_date: "2025-04-05", context_window: 1_048_576, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
    { id: "mistralai/mistral-large-2411", display_name: "Mistral Large", maker: "Mistral", family: "mistral-large", release_date: "2024-11-18", context_window: 128_000, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
    { id: "custom-extra-chat", display_name: "Custom Chat", maker: "其他", detected_capabilities: ["chat"], capability_overrides: null, provenance: "heuristic_rule" },
  ];

  const prevFetch = globalThis.fetch;
  ssrStore.resetAiRegistryStoreForTests();
  try {
    globalThis.fetch = async () => ({
      ok: true,
      status: 200,
      headers: { get: () => "application/json" },
      json: async () => ({
        success: true,
        result: {
          schema_version: 1,
          initialized: true,
          lifecycle: "registry_active",
          registry_revision: 8,
          model_catalog_meta: {
            source: "models.dev",
            generated_at: "2026-12-22",
            model_count: 420,
            is_synced: false,
          },
          providers: [
            {
              id: "p_or_agg",
              name: "OpenRouter 聚合",
              vendor_id: "openrouter",
              protocol: "openrouter",
              enabled: true,
              base_url: "https://openrouter.ai/api/v1",
              key_requirement: "required",
              has_key: true,
              key_hint: "sk-or••••1234",
              models: aggModels,
            },
          ],
          slots: {
            voice_llm: { mode: "registry_ref", provider_id: "p_or_agg", model_id: "glm-5.4", extras: {} },
          },
        },
      }),
    });
    await ssrStore.refreshAiRegistry({ silent: true, includeCatalog: false });

    const cfgHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: false, ...atProvider("p_or_agg") }),
    );
    assert.match(cfgHtml, /每系最新/);
    assert.match(cfgHtml, /全部/);
    assert.match(cfgHtml, /另有 5 个旧款/);
    assert.match(cfgHtml, /data-maker-batch-toggle="expand"/, ">12 模型且仅锚点组展开时应提供「全部展开」按钮");
    assert.match(cfgHtml, /data-compact-pill="true"/);
    assert.match(cfgHtml, /data-maker-expanded="false" data-maker-group="DeepSeek"/, "非锚点组在 >12 模型下默认收起");
    assert.match(cfgHtml, /data-maker-expanded="true" data-maker-group="智谱"/, "包含正在用模型 glm-5.4 的智谱组默认自动展开");
    assert.match(cfgHtml, /data-disambig-id="glm-5\.4"/);
    assert.match(cfgHtml, /data-disambig-id="ZHIPU\/GLM-5\.4"/);
    assert.match(cfgHtml, />128K</);
    assert.doesNotMatch(cfgHtml, /data-model-id="glm-5\.0"/, "默认每系最新应折叠已展开组内的旧代快照 glm-5.0");
    assert.doesNotMatch(cfgHtml, /全选|全不选|仅所选|仅看用量/, "单选配置器严禁出现多选用量按钮");

    // 未绑定槽位（如 draw_text）渲染同一聚合服务商时：无在用锚点则兜底自动展开第一组 DeepSeek（绝不出现全闭合首屏），并验证旧快照折叠与全展开上下文标签
    const unboundFirstOpenHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "draw_text", disabled: false, ...atProvider("p_or_agg") }),
    );
    assert.match(unboundFirstOpenHtml, /data-maker-expanded="true" data-maker-group="DeepSeek"/, "无锚点命中时必须默认展开第一组");
    assert.match(unboundFirstOpenHtml, /data-model-id="deepseek\/deepseek-v3-0324"/);
    assert.match(unboundFirstOpenHtml, /data-compact-caps="思考"/, "紧凑胶囊直标核心思考能力短标");
    assert.doesNotMatch(unboundFirstOpenHtml, /data-model-id="deepseek\/deepseek-v3-2024-12-26"/, "默认每系最新应折叠旧快照");

    const { ModelMakerGroups } = await server.ssrLoadModule("/src/shared/ai/components/ModelMakerGroups.jsx");
    const latestVisible = filterLatestPerFamily(partitionSlotModels("voice_llm", ssrStore.getAiRegistryState().snapshot.providers[0]).matched).visible;
    const allOpenGroupsHtml = renderToStaticMarkup(
      React.createElement(ModelMakerGroups, {
        providerId: "p_or_agg",
        groups: groupModelsByMaker(latestVisible),
        totalCount: latestVisible.length,
        useCompactPills: true,
        manualByProvider: { p_or_agg: Object.fromEntries(MAKER_ORDER.map((m) => [m, true])) },
        renderModel: (m) => React.createElement(
          "div",
          { key: m.id, "data-model-id": m.id },
          formatContextWindow(m.context_window),
        ),
      }),
    );
    assert.match(allOpenGroupsHtml, /data-maker-batch-toggle="collapse"/, "全展开态应切换为「全部收起」");
    assert.match(allOpenGroupsHtml, />1M</);
    assert.match(allOpenGroupsHtml, /data-model-id="deepseek\/deepseek-v3-0324"/);
    assert.doesNotMatch(allOpenGroupsHtml, /data-model-id="deepseek\/deepseek-v3-2024-12-26"/);

    ssrStore.openKeyManagerDrawer({ focusProviderId: "p_or_agg", openAdd: false });
    const drawerHtml = renderToStaticMarkup(
      React.createElement(KeyManagerDrawer, { disabled: false }),
    );
    assert.match(drawerHtml, /id="ai-km-model-catalog"/);
    assert.match(drawerHtml, /模型能力目录 · 2026-12-22 · 420 个模型/);
    assert.match(drawerHtml, /内置快照/);
    assert.match(drawerHtml, /id="ai-km-catalog-auto-sync"/);
    assert.match(drawerHtml, /id="ai-km-catalog-sync-btn"/);
    assert.match(drawerHtml, /仅匿名拉取公开目录，不发密钥或模型名/);
    assert.doesNotMatch(drawerHtml, /账本|配置版本 #/);
    ssrStore.closeKeyManagerDrawer();
  } finally {
    globalThis.fetch = prevFetch;
    ssrStore.resetAiRegistryStoreForTests();
  }
});

test("Batch 2C：model-catalog API 包装、aiRegistryStore 回退/开关/立即更新自动刷新快照与抽屉 SSR 契约", async () => {
  const prevFetch = globalThis.fetch;
  resetAiRegistryStoreForTests();
  try {
    // 1) 三个 API 包装函数的路径、方法与请求体严格对齐后端契约
    const calls = [];
    globalThis.fetch = async (url, init = {}) => {
      calls.push({
        url: String(url),
        method: init.method || "GET",
        body: init.body ? JSON.parse(init.body) : null,
      });
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({
          success: true,
          result: {
            auto_sync_enabled: true,
            source: "models.dev",
            generated_at: "2026-12-22",
            model_count: 420,
            is_synced: false,
            has_etag: false,
          },
        }),
      };
    };

    await getModelCatalogSyncStatus();
    await setModelCatalogAutoSync(false);
    await setModelCatalogAutoSync(1);
    await syncModelCatalogNow();

    assert.equal(calls.length, 4);
    assert.match(calls[0].url, /[/]api[/]ai[/]providers[/]model-catalog$/);
    assert.equal(calls[0].method, "GET");
    assert.match(calls[1].url, /[/]api[/]ai[/]providers[/]model-catalog[/]settings$/);
    assert.equal(calls[1].method, "PUT");
    assert.deepEqual(calls[1].body, { auto_sync_enabled: false });
    assert.deepEqual(calls[2].body, { auto_sync_enabled: true });
    assert.match(calls[3].url, /[/]api[/]ai[/]providers[/]model-catalog[/]sync$/);
    assert.equal(calls[3].method, "POST");
    assert.deepEqual(calls[3].body, {});

    // 2) 未 mock model-catalog 接口（404 或 catch-all 空结构）时优雅回退 snapshot.model_catalog_meta + 默认 auto_sync_enabled: true
    resetAiRegistryStoreForTests();
    let catalogRouteMode = "catchall";
    let providersVersion = 1;
    let providersFetches = 0;
    let releaseSlowInitialProviders = null;

    globalThis.fetch = async (url, init = {}) => {
      const urlStr = String(url);
      const method = init.method || "GET";
      if (urlStr.endsWith("/api/ai/providers") && method === "GET") {
        providersFetches += 1;
        const callVer = providersVersion;
        if (releaseSlowInitialProviders) {
          const waiter = releaseSlowInitialProviders;
          releaseSlowInitialProviders = null;
          await waiter.promise;
        }
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              schema_version: 1,
              initialized: true,
              lifecycle: "registry_active",
              registry_revision: callVer,
              model_catalog_meta: {
                source: "models.dev",
                generated_at: callVer >= 2 ? "2026-12-23" : "2026-12-22",
                model_count: callVer >= 2 ? 512 : 420,
                is_synced: callVer >= 2,
              },
              providers: [
                {
                  id: "p_or",
                  name: "OpenRouter",
                  protocol: "openrouter",
                  enabled: true,
                  base_url: "https://openrouter.ai/api/v1",
                  key_requirement: "required",
                  has_key: true,
                  models: [
                    {
                      id: "openai/gpt-5.6-fresh",
                      detected_capabilities: callVer >= 2 ? ["chat", "vision"] : [],
                      capability_overrides: null,
                      provenance: callVer >= 2 ? "public_catalog" : "unknown",
                    },
                  ],
                },
              ],
              slots: {},
            },
          }),
        };
      }
      if (urlStr.endsWith("/api/ai/providers/model-catalog") && method === "GET") {
        if (catalogRouteMode === "catchall") {
          return {
            ok: true,
            status: 200,
            headers: { get: () => "application/json" },
            json: async () => ({ success: true, result: { approvals: [], items: [] } }),
          };
        }
        if (catalogRouteMode === "404") {
          return {
            ok: false,
            status: 404,
            headers: { get: () => "application/json" },
            json: async () => ({ success: false, result: "Not Found" }),
          };
        }
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              auto_sync_enabled: true,
              source: "models.dev",
              generated_at: "2026-12-22",
              model_count: 420,
              is_synced: false,
              last_checked_at_ms: 1734861000000,
              has_etag: false,
            },
          }),
        };
      }
      if (urlStr.endsWith("/api/ai/providers/model-catalog/settings") && method === "PUT") {
        const body = JSON.parse(init.body || "{}");
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              auto_sync_enabled: Boolean(body.auto_sync_enabled),
              source: "models.dev",
              generated_at: "2026-12-22",
              model_count: 420,
              is_synced: false,
              last_checked_at_ms: 1734861000000,
              has_etag: false,
            },
          }),
        };
      }
      if (urlStr.endsWith("/api/ai/providers/model-catalog/sync") && method === "POST") {
        if (catalogRouteMode === "sync_busy") {
          return {
            ok: false,
            status: 429,
            headers: { get: () => "application/json" },
            json: async () => ({
              success: false,
              result: "目录正在更新中，请稍候",
              detail: { error_code: "model_catalog_sync_busy" },
            }),
          };
        }
        providersVersion = 2;
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              outcome: "updated",
              status: {
                auto_sync_enabled: false,
                source: "models.dev",
                generated_at: "2026-12-23",
                model_count: 512,
                is_synced: true,
                last_checked_at_ms: 1734864600000,
                last_synced_at_ms: 1734864600000,
                has_etag: true,
              },
            },
          }),
        };
      }
      throw new Error(`Unexpected fetch: ${method} ${urlStr}`);
    };

    await refreshAiRegistry({ silent: true, includeCatalog: false });
    const fallbackCatchall = await refreshModelCatalogStatus({ force: true });
    assert.equal(fallbackCatchall?.auto_sync_enabled, true);
    assert.equal(fallbackCatchall?.generated_at, "2026-12-22");
    assert.equal(fallbackCatchall?.model_count, 420);
    assert.equal(fallbackCatchall?.is_synced, false);
    assert.equal(getAiRegistryState().error, "");

    catalogRouteMode = "404";
    const fallback404 = await refreshModelCatalogStatus({ force: true });
    assert.equal(fallback404?.auto_sync_enabled, true);
    assert.equal(fallback404?.model_count, 420);

    // 3) 真实状态拉取与自动更新开关切换
    catalogRouteMode = "real";
    const loadedStatus = await refreshModelCatalogStatus({ force: true });
    assert.equal(loadedStatus?.last_checked_at_ms, 1734861000000);

    const toggleOff = await updateModelCatalogAutoSync(false);
    assert.equal(toggleOff.ok, true);
    assert.equal(getAiRegistryState().modelCatalogStatus?.auto_sync_enabled, false);

    // 4) 429 忙碌报错：保留原状态、不触发快照重拉、重置 syncing
    catalogRouteMode = "sync_busy";
    const fetchesBeforeBusy = providersFetches;
    const busyRes = await syncModelCatalogAndRefresh();
    assert.equal(busyRes.ok, false);
    assert.equal(busyRes.errorCode, "model_catalog_sync_busy");
    assert.equal(getAiRegistryState().modelCatalogSyncing, false);
    assert.equal(providersFetches, fetchesBeforeBusy, "同步失败时不应额外重拉快照");
    assert.equal(getAiRegistryState().modelCatalogStatus?.generated_at, "2026-12-22");

    // 5) 立即更新成功：即使已有在途旧快照请求，仍强制重拉 /api/ai/providers 且旧响应不得回滚新能力
    catalogRouteMode = "real";
    let resolveSlow;
    releaseSlowInitialProviders = { promise: new Promise((r) => { resolveSlow = r; }) };
    const staleInflight = refreshAiRegistry({ silent: true, includeCatalog: false });

    const syncRes = await syncModelCatalogAndRefresh();
    assert.equal(syncRes.ok, true);
    assert.equal(syncRes.outcome, "updated");
    assert.equal(syncRes.status?.is_synced, true);
    assert.equal(syncRes.status?.model_count, 512);
    assert.equal(getAiRegistryState().modelCatalogSyncing, false);
    assert.deepEqual(
      getAiRegistryState().snapshot?.providers?.[0]?.models?.[0]?.detected_capabilities,
      ["chat", "vision"],
      "syncModelCatalogAndRefresh 成功后必须立刻刷新快照让新能力生效",
    );

    // 放行在途旧快照请求：不得用旧结果覆盖刚刷新好的最新能力
    resolveSlow();
    await staleInflight;
    assert.deepEqual(
      getAiRegistryState().snapshot?.providers?.[0]?.models?.[0]?.detected_capabilities,
      ["chat", "vision"],
      "先发起后返回的旧快照请求不得覆盖同步后拉回的新能力",
    );
    assert.equal(getAiRegistryState().modelCatalogStatus?.is_synced, true);
    assert.equal(getAiRegistryState().modelCatalogStatus?.has_etag, true);

    // 6) SSR 验证 KeyManagerDrawer 在在线已同步态与只读禁用态的精确渲染
    const server = await getViteSsrServer();
    const ssrStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
    const { KeyManagerDrawer } = await server.ssrLoadModule("/src/shared/ai/components/KeyManagerDrawer.jsx");
    ssrStore.resetAiRegistryStoreForTests();
    try {
      await ssrStore.refreshModelCatalogStatus({ force: true });
      await ssrStore.syncModelCatalogAndRefresh();
      ssrStore.openKeyManagerDrawer({});
      const syncedHtml = renderToStaticMarkup(React.createElement(KeyManagerDrawer, { disabled: false }));
      assert.match(syncedHtml, /id="ai-km-model-catalog"/);
      assert.match(syncedHtml, /模型能力目录 · 2026-12-23 · 512 个模型/);
      assert.match(syncedHtml, /已在线同步/);
      assert.match(syncedHtml, /上次检查/);
      assert.match(syncedHtml, /自动更新（每 24 小时）/);
      assert.match(syncedHtml, /仅匿名拉取公开目录，不发密钥或模型名/);
      assert.match(syncedHtml, /id="ai-km-catalog-sync-btn"[^>]*>.*立即更新/);
      assert.doesNotMatch(syncedHtml, /id="ai-km-catalog-sync-btn"[^>]*disabled/);

      const readonlyHtml = renderToStaticMarkup(React.createElement(KeyManagerDrawer, { disabled: true }));
      assert.match(readonlyHtml, /id="ai-km-model-catalog"/);
      assert.match(readonlyHtml, /<button[^>]*id="ai-km-catalog-auto-sync"[^>]*disabled=""/);
      assert.match(readonlyHtml, /<button[^>]*(?:disabled=""[^>]*id="ai-km-catalog-sync-btn"|id="ai-km-catalog-sync-btn"[^>]*disabled="")/);
      ssrStore.closeKeyManagerDrawer();
    } finally {
      ssrStore.resetAiRegistryStoreForTests();
    }

    // 7) R1 Important #1 + Nit #3 回归：
    //    (a) 旧快照 + 后台已同步出新目录状态 → refreshModelCatalogStatus 自动强制重拉 /api/ai/providers 使模型能力实时一致；
    //    (b) 同步在途期间中途开关抽屉触发 refreshModelCatalogStatus 返回旧 last_checked_at_ms，sync 304 返回的新时间仍以最新单调序号生效。
    resetAiRegistryStoreForTests();
    let bgSynced = false;
    let providersHitsR1 = 0;
    let releasePending304 = null;
    globalThis.fetch = async (url, init = {}) => {
      const urlStr = String(url);
      const method = init.method || "GET";
      if (urlStr.endsWith("/api/ai/providers") && method === "GET") {
        providersHitsR1 += 1;
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              schema_version: 1,
              initialized: true,
              lifecycle: "registry_active",
              registry_revision: 1,
              model_catalog_meta: {
                source: "models.dev",
                generated_at: bgSynced ? "2026-12-24T08:00:00Z" : "2026-12-22",
                model_count: bgSynced ? 530 : 420,
                is_synced: bgSynced,
              },
              providers: [
                {
                  id: "p_bg",
                  name: "OpenRouter",
                  protocol: "openrouter",
                  enabled: true,
                  base_url: "https://openrouter.ai/api/v1",
                  key_requirement: "required",
                  has_key: true,
                  models: [
                    {
                      id: "openai/gpt-bg-sync",
                      detected_capabilities: bgSynced ? ["chat", "tool_use"] : [],
                      capability_overrides: null,
                      provenance: bgSynced ? "public_catalog" : "unknown",
                    },
                  ],
                },
              ],
              slots: {},
            },
          }),
        };
      }
      if (urlStr.endsWith("/api/ai/providers/model-catalog") && method === "GET") {
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              auto_sync_enabled: true,
              source: "models.dev",
              generated_at: bgSynced ? "2026-12-24T08:00:00Z" : "2026-12-22",
              model_count: bgSynced ? 530 : 420,
              is_synced: bgSynced,
              last_checked_at_ms: 1734900000000,
              has_etag: bgSynced,
            },
          }),
        };
      }
      if (urlStr.endsWith("/api/ai/providers/model-catalog/sync") && method === "POST") {
        if (releasePending304) {
          const waiter = releasePending304;
          releasePending304 = null;
          await waiter.promise;
        }
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              outcome: "not_modified",
              status: {
                auto_sync_enabled: true,
                source: "models.dev",
                generated_at: "2026-12-24T08:00:00Z",
                model_count: 530,
                is_synced: true,
                last_checked_at_ms: 1734999999000,
                has_etag: true,
              },
            },
          }),
        };
      }
      throw new Error(`Unexpected fetch: ${method} ${urlStr}`);
    };

    // (a) 先拿到旧快照，再模拟后台完成同步；此时打开抽屉调用 refreshModelCatalogStatus 必须自动重拉 /api/ai/providers
    await refreshAiRegistry({ silent: true, includeCatalog: false });
    assert.deepEqual(getAiRegistryState().snapshot?.providers?.[0]?.models?.[0]?.detected_capabilities, []);
    bgSynced = true;
    const hitsBeforeBgCheck = providersHitsR1;
    await refreshModelCatalogStatus({ force: true });
    assert.equal(providersHitsR1, hitsBeforeBgCheck + 1, "目录状态与现有快照 model_catalog_meta 不一致时必须自动重拉快照");
    assert.deepEqual(
      getAiRegistryState().snapshot?.providers?.[0]?.models?.[0]?.detected_capabilities,
      ["chat", "tool_use"],
      "自动重拉快照后全站共享快照必须立刻反映后台同步的新能力",
    );
    assert.equal(getAiRegistryState().modelCatalogStatus?.last_checked_at_ms, 1734900000000);

    // (b) 同步在途期间开关抽屉重拉了旧 last_checked_at_ms，随后 304 返回的新时间仍必须生效
    let resolve304;
    releasePending304 = { promise: new Promise((r) => { resolve304 = r; }) };
    const inflightSync = syncModelCatalogAndRefresh();
    await refreshModelCatalogStatus({ force: true });
    assert.equal(getAiRegistryState().modelCatalogStatus?.last_checked_at_ms, 1734900000000);
    resolve304();
    const res304 = await inflightSync;
    assert.equal(res304.ok, true);
    assert.equal(res304.outcome, "not_modified");
    assert.equal(
      getAiRegistryState().modelCatalogStatus?.last_checked_at_ms,
      1734999999000,
      "sync 途中开关抽屉后，304 返回的新 last_checked_at_ms 必须以最新单调序号写入",
    );
  } finally {
    globalThis.fetch = prevFetch;
    resetAiRegistryStoreForTests();
  }
});

test("两层收起与先选后确认纯逻辑：-realtime/-filetrans 硬排除、buildSlotBindingPlan 保备用与副作用预告、compactModelCapTags 与抽屉能力筛选", () => {
  // 1) -realtime / -filetrans 在 voice_asr 与 voice_tts 下即使有手工 capability_overrides 也必须排除出 matched 归入 hidden
  assert.equal(isDedicatedAudioProtocolModel("qwen-asr-realtime"), true);
  assert.equal(isDedicatedAudioProtocolModel("paraformer-filetrans-v2"), true);
  assert.equal(isDedicatedAudioProtocolModel("openai/gpt-4o-realtime-preview"), true);
  assert.equal(isDedicatedAudioProtocolModel("distil-whisper-large-v3"), false);
  assert.equal(isDedicatedAudioProtocolModel("indextts-2"), false);
  assert.equal(isDedicatedAudioProtocolModel("assemblyai-stt-3-7-realtime"), false, "AssemblyAI 走专用流式协议，官方模型名自带 -realtime");

  // Deepgram 同一账号在识别与合成槽只列对应方向；ElevenLabs / AssemblyAI 预设齐全且不被隐藏
  const presetIds = (slotId, protocol) => {
    const vendor = FALLBACK_AI_CATALOG.vendors.find((v) => v.id === protocol);
    const models = vendor.static_models.map(({ id, label, capabilities }) => ({
      id, display_name: label, detected_capabilities: capabilities, capability_overrides: null,
    }));
    const { matched } = partitionSlotModels(slotId, { id: "p", protocol, models });
    return matched.map((m) => m.id).sort();
  };
  assert.deepEqual(presetIds("voice_asr", "deepgram"), ["nova-2", "nova-3"]);
  assert.deepEqual(presetIds("voice_tts", "deepgram"), [
    "aura-2-andromeda-en", "aura-2-apollo-en", "aura-2-arcas-en", "aura-2-helena-en", "aura-2-thalia-en", "aura-asteria-en",
  ]);
  assert.deepEqual(presetIds("voice_tts", "elevenlabs"), ["eleven_flash_v2_5", "eleven_multilingual_v2"]);
  assert.deepEqual(presetIds("voice_asr", "assemblyai"), [
    "assemblyai-stt-3-7-realtime", "assemblyai-stt-3-7-realtime-agent", "universal-3-6-pro",
  ]);

  for (const [slotId, cap] of [["voice_asr", "asr"], ["voice_tts", "tts"]]) {
    for (const badId of ["qwen-asr-realtime", "paraformer-filetrans", "indextts-2-realtime"]) {
      assert.equal(
        slotModelMatch(slotId, {
          id: badId,
          detected_capabilities: [cap],
          capability_overrides: [cap],
          provenance: "heuristic_rule",
        }),
        "mismatch",
        `${slotId} 必须硬排除专用流式/文件转写模型 ${badId}（即使手工覆写能力也不放行）`,
      );
      const plan = buildSlotBindingPlan({
        slotId,
        provider: { id: "p_1", name: "测试", protocol: "openai_compat", binding_scope: { protocol: "openai_compat", canonical_origin: "https://api.example.com:443", approved_service_path_prefix: "/v1" } },
        modelId: badId,
      });
      assert.equal(plan.binding, null);
      assert.match(plan.error, /专用接口/);
    }
  }

  const audioProv = {
    id: "p_oa",
    protocol: "openai_compat",
    models: [
      { id: "distil-whisper-large-v3", detected_capabilities: ["asr"], capability_overrides: null, provenance: "heuristic_rule" },
      { id: "qwen-asr-realtime", detected_capabilities: ["asr"], capability_overrides: ["asr"], provenance: "heuristic_rule" },
      { id: "paraformer-filetrans", detected_capabilities: ["asr"], capability_overrides: null, provenance: "heuristic_rule" },
    ],
  };
  const asrPart = partitionSlotModels("voice_asr", audioProv);
  assert.deepEqual(asrPart.matched.map((m) => m.id), ["distil-whisper-large-v3"]);
  assert.ok(asrPart.hidden.some((m) => m.id === "qwen-asr-realtime"));
  assert.ok(asrPart.hidden.some((m) => m.id === "paraformer-filetrans"));

  // 2) buildSlotBindingPlan：同协议切换或手填模型保留已确认的云端备用模型，跨服务商/切本机准确产出副作用 warnings
  const localProv = {
    id: "p_local",
    name: "本机 Magpie",
    protocol: "local_gateway",
    binding_scope: { protocol: "local_gateway", canonical_origin: "http://127.0.0.1:3425", approved_service_path_prefix: "/v1" },
  };
  const dashProv = {
    id: "p_dash",
    name: "阿里云百炼",
    protocol: "dashscope",
    binding_scope: { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" },
  };
  const orProv = {
    id: "p_or",
    name: "OpenRouter",
    protocol: "openrouter",
    binding_scope: { protocol: "openrouter", canonical_origin: "https://openrouter.ai:443", approved_service_path_prefix: "/api/v1" },
  };
  const sovitsProv = {
    id: "p_sov",
    name: "GPT-SoVITS",
    protocol: "gpt_sovits",
    binding_scope: { protocol: "gpt_sovits", canonical_origin: "http://127.0.0.1:9880", approved_service_path_prefix: "" },
  };
  const providers = [localProv, dashProv, orProv, sovitsProv];

  // (a) 本机主模型已确认云端备用 → 手填/切换另一个本机模型时完整保留 fallback，绝不静默丢失
  const keepFallbackPlan = buildSlotBindingPlan({
    slotId: "draw_text",
    provider: localProv,
    modelId: "llama3.3-manual",
    currentBinding: {
      mode: "registry_ref",
      provider_id: "p_local",
      model_id: "qwen2.5-local",
      extras: {},
      fallback: {
        provider_id: "p_dash",
        model_id: "qwen-plus",
        expected_binding_scope: dashProv.binding_scope,
        cloud_egress_confirmed: true,
      },
    },
    providers,
  });
  assert.equal(keepFallbackPlan.error, "");
  assert.deepEqual(keepFallbackPlan.warnings, []);
  assert.equal(keepFallbackPlan.binding.model_id, "llama3.3-manual");
  assert.deepEqual(keepFallbackPlan.binding.fallback, {
    provider_id: "p_dash",
    model_id: "qwen-plus",
    expected_binding_scope: dashProv.binding_scope,
    cloud_egress_confirmed: true,
  });

  // (b) 云端主模型 + 云端备用（未做本机出网确认）→ 切至本机主模型时必须自动清空原云端备用并给出预警，防止静默出网
  // 备用供应商换过地址：旧的外发许可不能沿用到新源站，清掉并说明
  const cloudScope = { protocol: "openai_compat", canonical_origin: "https://a.example.com:443", approved_service_path_prefix: "" };
  const gatewayScope = { protocol: "local_gateway", canonical_origin: "http://127.0.0.1:11434", approved_service_path_prefix: "" };
  const fallbackPlan = (fbProviderScope, fallback = {}) => {
    const gateway = { id: "p_gw", name: "本机网关", protocol: "local_gateway", binding_scope: gatewayScope };
    return buildSlotBindingPlan({
      slotId: "voice_llm",
      provider: gateway,
      modelId: "qwen-b",
      currentBinding: {
        mode: "registry_ref", provider_id: "p_gw", model_id: "qwen-a", expected_binding_scope: gatewayScope, extras: {},
        fallback: { provider_id: "p_cloud", model_id: "chat", expected_binding_scope: cloudScope, cloud_egress_confirmed: true, ...fallback },
      },
      providers: [gateway, { id: "p_cloud", name: "云端甲", protocol: "openai_compat", binding_scope: fbProviderScope }],
    });
  };
  const movedFallback = fallbackPlan({ ...cloudScope, canonical_origin: "https://b.example.com:443" });
  assert.equal(movedFallback.binding.fallback, undefined, "备用供应商地址变了，不能带着旧许可指到新源站");
  assert.match(movedFallback.warnings.join(), /云端甲.*地址改过.*取消备用/);
  assert.equal(fallbackPlan(cloudScope).binding.fallback.cloud_egress_confirmed, true, "地址没变照旧保留");

  const dropUnconfirmedCloudFallback = buildSlotBindingPlan({
    slotId: "voice_llm",
    provider: localProv,
    modelId: "qwen2.5-local",
    currentBinding: {
      mode: "registry_ref",
      provider_id: "p_or",
      model_id: "openai/gpt-4o",
      extras: {},
      fallback: {
        provider_id: "p_dash",
        model_id: "qwen-plus",
        expected_binding_scope: dashProv.binding_scope,
        cloud_egress_confirmed: false,
      },
    },
    providers,
  });
  assert.equal(dropUnconfirmedCloudFallback.binding.fallback, undefined);
  assert.ok(dropUnconfirmedCloudFallback.warnings.some((w) => w.includes("清空原云端备用")));

  // (c) 跨服务商切换 TTS 与生图：提前预告清空音色、参考原话、改图模型与不兼容出图方言
  const crossTtsPlan = buildSlotBindingPlan({
    slotId: "voice_tts",
    provider: dashProv,
    modelId: "qwen3-tts-flash",
    currentBinding: {
      mode: "registry_ref",
      provider_id: "p_sov",
      model_id: "gpt-sovits",
      extras: { voice: "voices/ref.wav", prompt_text: "测试原话", speed: 1.2 },
    },
    providers,
  });
  assert.deepEqual(crossTtsPlan.binding.extras, {});
  assert.ok(crossTtsPlan.warnings.some((w) => w.includes("清空当前音色")));
  assert.ok(crossTtsPlan.warnings.some((w) => w.includes("清空参考原话")));

  const crossImgPlan = buildSlotBindingPlan({
    slotId: "draw_image",
    provider: dashProv,
    modelId: "qwen-image-2.0-pro",
    currentBinding: {
      mode: "registry_ref",
      provider_id: "p_or",
      model_id: "vendor/gen",
      extras: { edit_model_id: "vendor/edit", image_dialect: "chat_multimodal" },
    },
    providers,
  });
  assert.deepEqual(crossImgPlan.binding.extras, {});
  assert.ok(crossImgPlan.warnings.some((w) => w.includes("出图方式")));
  assert.ok(crossImgPlan.warnings.some((w) => w.includes("改图模型")));

  // (d) M1 回归：draw_image 改图专属分支（forEdit=true）同服务商放行、跟生图同模型清空 edit_model_id、跨服务商漂移必须硬拒绝防串写
  const unboundEditPlan = buildSlotBindingPlan({
    slotId: "draw_image",
    provider: orProv,
    modelId: "vendor/edit",
    currentBinding: { mode: "unbound" },
    providers,
    forEdit: true,
  });
  assert.equal(unboundEditPlan.binding, null);
  assert.match(unboundEditPlan.error, /请先选定生图服务商与模型/);

  const sameProvEditPlan = buildSlotBindingPlan({
    slotId: "draw_image",
    provider: orProv,
    modelId: "vendor/edit",
    currentBinding: {
      mode: "registry_ref",
      provider_id: "p_or",
      model_id: "vendor/gen",
      extras: { image_dialect: "chat_multimodal" },
    },
    providers,
    forEdit: true,
  });
  assert.equal(sameProvEditPlan.error, "");
  assert.deepEqual(sameProvEditPlan.binding, {
    mode: "registry_ref",
    provider_id: "p_or",
    model_id: "vendor/gen",
    expected_binding_scope: orProv.binding_scope,
    extras: { image_dialect: "chat_multimodal", edit_model_id: "vendor/edit" },
  });

  const followGenEditPlan = buildSlotBindingPlan({
    slotId: "draw_image",
    provider: orProv,
    modelId: "",
    currentBinding: {
      mode: "registry_ref",
      provider_id: "p_or",
      model_id: "vendor/gen",
      extras: { image_dialect: "chat_multimodal", edit_model_id: "vendor/edit" },
    },
    providers,
    forEdit: true,
  });
  assert.equal(followGenEditPlan.error, "");
  assert.deepEqual(followGenEditPlan.binding?.extras, { image_dialect: "chat_multimodal" });

  const driftedEditPlan = buildSlotBindingPlan({
    slotId: "draw_image",
    provider: orProv,
    modelId: "vendor/or-edit",
    currentBinding: {
      mode: "registry_ref",
      provider_id: "p_dash",
      model_id: "qwen-image-2.0-pro",
      extras: {},
    },
    providers,
    forEdit: true,
  });
  assert.equal(driftedEditPlan.binding, null, "M1: 生图服务商已变更为 B 家时绝不得把 A 家改图模型落到 B 家名下");
  assert.equal(driftedEditPlan.error, "生图服务商已变更，请重新选择改图模型");

  // 3) compactModelCapTags、modelFullCapSummary 与抽屉能力筛选函数
  const richModel = {
    id: "moonshotai/kimi-k2.5",
    context_window: 262_144,
    detected_capabilities: ["chat", "tool_use", "vision", "reasoning"],
    capability_overrides: null,
  };
  assert.deepEqual(compactModelCapTags(richModel, { slotId: "voice_llm" }), ["看图", "思考"]);
  assert.deepEqual(compactModelCapTags(richModel, { slotId: "voice_vision" }), ["思考"]);
  assert.deepEqual(compactModelCapTags({ id: "qwen-image-2.0-pro", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null }, { slotId: "draw_image", forEdit: false }), ["可改图"]);
  assert.deepEqual(compactModelCapTags({ id: "qwen-image-2.0-pro", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null }, { slotId: "draw_image", forEdit: true }), []);
  assert.deepEqual(compactModelCapTags({ id: "qwen-plus", detected_capabilities: ["chat", "tool_use"], capability_overrides: null }, { inDrawer: true }), ["对话"]);
  assert.deepEqual(compactModelCapTags({ id: "typesafe/jev-1.14", detected_capabilities: [], capability_overrides: null }, { inDrawer: true }), ["Jev"]);
  assert.deepEqual(compactModelCapTags({ id: "mystery-v1", detected_capabilities: [], capability_overrides: null }, { inDrawer: true }), ["未标注"]);
  assert.match(modelFullCapSummary(richModel), /moonshotai\/kimi-k2\.5 .* 256K/);

  assert.deepEqual(DRAWER_CAP_FILTERS.map((f) => f.id), ["all", "chat", "vision", "image", "asr", "tts", "jev", "unlabeled"]);
  assert.equal(modelMatchesDrawerCapFilter(richModel, "vision"), true);
  assert.equal(modelMatchesDrawerCapFilter(richModel, "image"), false);
  assert.equal(modelMatchesDrawerCapFilter({ id: "typesafe/jev-1.14", detected_capabilities: [], capability_overrides: null }, "jev"), true);
  assert.equal(modelMatchesDrawerCapFilter({ id: "typesafe/jev-1.14", detected_capabilities: [], capability_overrides: null }, "unlabeled"), false);
  assert.equal(modelMatchesDrawerCapFilter({ id: "mystery-v1", detected_capabilities: [], capability_overrides: null }, "unlabeled"), true);
});

test("SSR 契约：ModelMakerGroups 搜索强制展开/收起摘要与 InlineSlotConfigurator 本地/Colab runtimeOverride", async () => {
  const server = await getViteSsrServer();
  const ssrStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
  const { ModelMakerGroups } = await server.ssrLoadModule("/src/shared/ai/components/ModelMakerGroups.jsx");
  const { InlineSlotConfigurator } = await server.ssrLoadModule("/src/shared/ai/components/InlineSlotConfigurator.jsx");

  // 1) ModelMakerGroups：<=12 模型多出品方默认全展；手动收起含在用/待确认模型的组显摘要徽标；搜索强制展开
  const twoGroups = groupModelsByMaker([
    { id: "deepseek/deepseek-v3", display_name: "DeepSeek V3", maker: "DeepSeek" },
    { id: "moonshotai/kimi-k2.5", display_name: "Kimi K2.5", maker: "Kimi" },
  ]);
  const smallOpenHtml = renderToStaticMarkup(
    React.createElement(ModelMakerGroups, {
      providerId: "p_test",
      groups: twoGroups,
      totalCount: 2,
      renderModel: (m) => React.createElement("span", { key: m.id, "data-m": m.id }, m.id),
    }),
  );
  assert.match(smallOpenHtml, /data-maker-batch-toggle="collapse"/, "<=12 模型默认全部展开");
  assert.match(smallOpenHtml, /data-m="deepseek\/deepseek-v3"/);
  assert.match(smallOpenHtml, /data-m="moonshotai\/kimi-k2\.5"/);

  const collapsedSummaryHtml = renderToStaticMarkup(
    React.createElement(ModelMakerGroups, {
      providerId: "p_test",
      groups: twoGroups,
      totalCount: 2,
      activeSummary: { modelId: "moonshotai/kimi-k2.5", label: "Kimi K2.5", badgeLabel: "正在用", isOverride: false },
      pendingSummary: { modelId: "deepseek/deepseek-v3", label: "DeepSeek V3" },
      manualByProvider: { p_test: { DeepSeek: false, Kimi: false } },
      renderModel: (m) => React.createElement("span", { key: m.id, "data-m": m.id }, m.id),
    }),
  );
  assert.match(collapsedSummaryHtml, /data-maker-batch-toggle="expand"/);
  assert.match(collapsedSummaryHtml, /data-maker-summary="pending"[^>]*>待确认 · DeepSeek V3</);
  assert.match(collapsedSummaryHtml, /data-maker-summary="active"[^>]*>正在用 · Kimi K2\.5</);
  assert.doesNotMatch(collapsedSummaryHtml, /data-m=/);

  const searchForcedOpenHtml = renderToStaticMarkup(
    React.createElement(ModelMakerGroups, {
      providerId: "p_test",
      groups: twoGroups,
      totalCount: 2,
      hasSearchQuery: true,
      manualByProvider: { p_test: { DeepSeek: false, Kimi: false } },
      renderModel: (m) => React.createElement("span", { key: m.id, "data-m": m.id }, m.id),
    }),
  );
  assert.match(searchForcedOpenHtml, /data-m="moonshotai\/kimi-k2\.5"/, "搜索词激活时必须强制展开手动收起的命中组");

  // 2) InlineSlotConfigurator：已存密钥但不支持当前槽位提示 + 本地模型 / Colab 接管态绝不显示假「正在用」+ 抽屉按非零能力单选胶囊
  ssrStore.resetAiRegistryStoreForTests();
  try {
    const drawerModels = Array.from({ length: 14 }, (_, idx) => ({
      id: idx === 0
        ? "moonshotai/kimi-k2.5"
        : idx === 1
          ? "openai/whisper-large-v3"
          : idx === 2
            ? "custom/unlabeled-x"
            : `deepseek/deepseek-chat-${idx}`,
      display_name: `Model ${idx}`,
      maker: idx === 0 ? "Kimi" : idx === 1 ? "OpenAI" : idx === 2 ? "其他" : "DeepSeek",
      detected_capabilities: idx === 0
        ? ["chat", "vision"]
        : idx === 1
          ? ["asr"]
          : idx === 2
            ? []
            : ["chat"],
      capability_overrides: null,
      provenance: idx === 2 ? "unknown" : "public_catalog",
    }));

    await ssrStore.applyAiRegistryMutationResult(
      {
        registry_revision: 12,
        data: {
          id: "p_dash_saved",
          name: "阿里云百炼",
          vendor_id: "dashscope",
          protocol: "dashscope",
          enabled: true,
          base_url: "https://dashscope.aliyuncs.com",
          key_requirement: "required",
          has_key: true,
          key_hint: "sk-ds••••1111",
          models: [
            { id: "qwen-plus", detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
            { id: "qwen3-tts-flash", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
            { id: "qwen-tts-realtime", detected_capabilities: ["tts"], capability_overrides: ["tts"], provenance: "heuristic_rule" },
          ],
        },
      },
      { sync: false },
    );
    await ssrStore.applyAiRegistryMutationResult(
      {
        registry_revision: 13,
        data: {
          id: "p_or_14",
          name: "OpenRouter",
          vendor_id: "openrouter",
          protocol: "openrouter",
          enabled: true,
          base_url: "https://openrouter.ai/api/v1",
          key_requirement: "required",
          has_key: true,
          key_hint: "sk-or••••2222",
          models: drawerModels,
        },
      },
      { sync: false },
    );
    await ssrStore.applyAiRegistryMutationResult(
      {
        registry_revision: 14,
        data: { mode: "registry_ref", provider_id: "p_dash_saved", model_id: "qwen3-tts-flash", extras: {} },
      },
      { sync: false, slot: "voice_tts" },
    );
    await ssrStore.applyAiRegistryMutationResult(
      {
        registry_revision: 15,
        data: { mode: "registry_ref", provider_id: "p_dash_saved", model_id: "qwen-plus", extras: {} },
      },
      { sync: false, slot: "voice_llm" },
    );

    // voice_asr 下阿里云百炼与 OpenRouter 已存密钥但协议不支持 → 显示安静解释提示
    const asrUnsupportedHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_asr", disabled: false }),
    );
    assert.match(asrUnsupportedHtml, /data-unsupported-providers-hint="true"/);
    assert.match(asrUnsupportedHtml, /阿里云百炼、OpenRouter 已存密钥，但 MOSS 的语音识别接不了它们的接口/);

    // 本地模型在用：如实写当前实际来源，同一个「使用这个模型」按钮直接用回已保存的云端模型
    const ttsProviderId = ssrStore.getAiRegistryState().snapshot.slots.voice_tts.provider_id;
    const localOverrideHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, {
        slotId: "voice_tts",
        disabled: false,
        ...atProvider(ttsProviderId),
        runtimeOverride: { active: true, text: "当前实际用本地模型（Qwen3-TTS 1.7B）", canSwitchToCloud: true, impact: "切换时服务可能重启" },
        async onSwitchToCloud() {},
      }),
    );
    assert.match(localOverrideHtml, /data-anchor-state="override"/);
    assert.match(localOverrideHtml, /已保存/);
    assert.match(localOverrideHtml, /当前实际用本地模型（Qwen3-TTS 1\.7B） · 切换时服务可能重启/);
    assert.match(localOverrideHtml, /data-confirm-model-btn="true"[^>]*><span[^>]*>使用这个模型/);
    assert.doesNotMatch(localOverrideHtml, /正在用/, "本地模型在用时云端配置器绝不得显示假的「正在用」");

    // Colab 接管：不能切换，不给切换按钮并讲清原因
    const colabOverrideHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, {
        slotId: "voice_llm",
        disabled: false,
        ...atProvider("p_dash_saved"),
        runtimeOverride: { active: true, text: "当前实际用 Colab 临时接管（qwen3-vl-8b）", canSwitchToCloud: false, lockedReason: "关闭接管后才会用到" },
      }),
    );
    assert.match(colabOverrideHtml, /data-anchor-state="override"/);
    assert.match(colabOverrideHtml, /当前实际用 Colab 临时接管（qwen3-vl-8b） · 关闭接管后才会用到/);
    assert.doesNotMatch(colabOverrideHtml, /data-confirm-model-btn="true"/);
    assert.doesNotMatch(colabOverrideHtml, /正在用/, "Colab 临时接管时绝不得显示假的「正在用」");
  } finally {
    ssrStore.closeKeyManagerDrawer();
    ssrStore.resetAiRegistryStoreForTests();
  }
});

test("槽位真推理探针、免费账号检查超时与贴底测连 SSR 文案", async () => {
  for (const id of ["draw_image", "draw_text", "laser_feedback", "voice_llm", "voice_vision", "voice_asr", "voice_tts", "voice_jev"]) {
    assert.equal(slotSupportsModelProbe(id), true, id);
  }
  for (const id of ["", "nope", "draw_edit"]) {
    assert.equal(slotSupportsModelProbe(id), false, id);
  }

  const calls = [];
  const timeouts = [];
  const prevFetch = globalThis.fetch;
  const prevSetTimeout = globalThis.setTimeout;
  globalThis.setTimeout = (fn, ms, ...args) => {
    const n = Number(ms);
    if (n === 35_000 || n === 15_000 || n === 12_000 || n === 25_000) timeouts.push(n);
    return prevSetTimeout(fn, ms, ...args);
  };
  globalThis.fetch = async (url, init = {}) => {
    calls.push({
      url: typeof url === "string" ? url : String(url?.url || url),
      method: init.method,
      body: init.body,
    });
    return {
      ok: true,
      status: 200,
      json: async () => ({ success: true, result: {} }),
    };
  };
  try {
    await testAiSlotModel("draw_text", { provider_id: "p", model_id: "m" });
    assert.ok(timeouts.includes(35_000), `槽位探针默认超时应为 35000，实际 ${timeouts.join(",")}`);
    assert.equal(timeouts.includes(25_000), false);
    assert.match(calls.at(-1).url, /\/api\/ai\/slots\/draw_text\/test$/);
    assert.equal(calls.at(-1).method, "POST");
    assert.deepEqual(JSON.parse(calls.at(-1).body), { provider_id: "p", model_id: "m" });

    const beforeCustom = timeouts.length;
    await testAiSlotModel("draw/text", { provider_id: "p" }, { timeoutMs: 12_000 });
    assert.ok(timeouts.slice(beforeCustom).includes(12_000));
    assert.match(calls.at(-1).url, /\/api\/ai\/slots\/draw%2Ftext\/test$/);

    const beforeAccount = timeouts.length;
    await testAiProvider({ provider_id: "p_3" });
    const accountTimeouts = timeouts.slice(beforeAccount);
    assert.ok(accountTimeouts.includes(15_000), `账号检查超时应为 15000，实际 ${accountTimeouts.join(",")}`);
    assert.equal(accountTimeouts.includes(25_000), false);
    assert.match(calls.at(-1).url, /\/api\/ai\/providers\/test$/);
    assert.deepEqual(JSON.parse(calls.at(-1).body), { provider_id: "p_3" });
  } finally {
    globalThis.fetch = prevFetch;
    globalThis.setTimeout = prevSetTimeout;
  }

  const server = await getViteSsrServer();
  const ssrStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
  const { InlineSlotConfigurator } = await server.ssrLoadModule("/src/shared/ai/components/InlineSlotConfigurator.jsx");
  const { KeyManagerDrawer } = await server.ssrLoadModule("/src/shared/ai/components/KeyManagerDrawer.jsx");

  const providerView = (view) => ({
    ok: true,
    status: 200,
    data: { success: true, result: { registry_revision: view.revision, data: view.data } },
  });
  const slotView = (revision, binding) => providerView({ revision, data: binding });

  ssrStore.resetAiRegistryStoreForTests();
  try {
    await ssrStore.applyAiRegistryMutationResult(providerView({
      revision: 30,
      data: {
        id: "p_ds",
        name: "阿里云百炼",
        vendor_id: "dashscope",
        protocol: "dashscope",
        enabled: true,
        base_url: "https://dashscope.aliyuncs.com",
        key_requirement: "required",
        has_key: true,
        key_hint: "sk-ds••••1111",
        models: [
          { id: "qwen-plus", detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
          { id: "qwen-image-2.0-pro", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null, provenance: "heuristic_rule" },
          { id: "qwen-image-edit", detected_capabilities: ["image_edit"], capability_overrides: null, provenance: "heuristic_rule" },
        ],
      },
    }), { sync: false });
    await ssrStore.applyAiRegistryMutationResult(providerView({
      revision: 31,
      data: {
        id: "p_ts",
        name: "TypeSafe",
        vendor_id: "typesafe",
        protocol: "typesafe",
        enabled: true,
        base_url: "https://typesafe.example/v1",
        key_requirement: "required",
        has_key: true,
        key_hint: "ts-••••1234",
        models: [{ id: "jev-preview", detected_capabilities: [], capability_overrides: null, provenance: "upstream_metadata" }],
      },
    }), { sync: false });
    for (const [revision, id, name, protocol] of [
      [32, "p_db", "豆包语音", "doubao_ws"],
      [33, "p_edge", "微软 Edge 朗读", "edge_tts"],
      [34, "p_sv", "GPT-SoVITS", "gpt_sovits"],
    ]) {
      await ssrStore.applyAiRegistryMutationResult(providerView({
        revision,
        data: {
          id,
          name,
          protocol,
          enabled: true,
          base_url: "http://127.0.0.1:9",
          key_requirement: protocol === "edge_tts" ? "none" : "required",
          has_key: protocol !== "edge_tts",
          key_hint: null,
          models: [{ id: protocol === "doubao_ws" ? "seed-tts-2.0" : protocol, detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" }],
        },
      }), { sync: false });
    }

    const unboundHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "draw_text", disabled: false, ...atProvider("p_ds") }),
    );
    assert.equal(unboundHtml.includes('data-slot-test-btn="true"'), false, "未选模型不得渲染测连按钮");

    await ssrStore.applyAiRegistryMutationResult(
      slotView(35, { mode: "registry_ref", provider_id: "p_ds", model_id: "qwen-plus", extras: {} }),
      { sync: false, slot: "draw_text" },
    );
    const drawTextHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "draw_text", disabled: false, ...atProvider("p_ds") }),
    );
    const drawTextBtn = drawTextHtml.match(/<button[^>]*data-slot-test-btn="true"[^>]*>/)?.[0] || "";
    assert.match(drawTextBtn, /data-test-provider-id="p_ds"/);
    assert.match(drawTextBtn, /data-test-model-id="qwen-plus"/);
    assert.match(drawTextBtn, /data-test-for-edit="false"/);
    assert.match(drawTextBtn, /手动发 1 次最小推理验证当前模型（可能产生极少量费用），只测这一个，不保存/);
    assert.match(drawTextHtml, /测试这个模型/);
    assert.equal(drawTextHtml.split("测试这个模型").length - 1, 1, "测试入口只有底部状态条这一个");
    assert.doesNotMatch(drawTextHtml, /检查账号|测试连接/);

    await ssrStore.applyAiRegistryMutationResult(
      slotView(36, { mode: "registry_ref", provider_id: "p_ds", model_id: "qwen-image-2.0-pro", extras: {} }),
      { sync: false, slot: "draw_image" },
    );
    const genHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "draw_image", disabled: false, ...atProvider("p_ds") }),
    );
    const genBtn = genHtml.match(/<button[^>]*data-slot-test-btn="true"[^>]*>/)?.[0] || "";
    assert.match(genHtml, /检查账号/);
    assert.match(genBtn, /data-test-model-id="qwen-image-2\.0-pro"/);
    assert.match(genBtn, /data-test-for-edit="false"/);
    assert.match(genBtn, /免费检查账号与列表，不自动生成测试图（避免产生费用）/);
    assert.doesNotMatch(genHtml, /测试这个模型/);

    await ssrStore.applyAiRegistryMutationResult(
      slotView(37, {
        mode: "registry_ref",
        provider_id: "p_ds",
        model_id: "qwen-image-2.0-pro",
        extras: { edit_model_id: "qwen-image-edit" },
      }),
      { sync: false, slot: "draw_image" },
    );
    const editHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "draw_image", forEdit: true, disabled: false }),
    );
    const editBtn = editHtml.match(/<button[^>]*data-slot-test-btn="true"[^>]*>/)?.[0] || "";
    assert.match(editBtn, /data-test-model-id="qwen-image-edit"/);
    assert.match(editBtn, /data-test-for-edit="true"/);

    await ssrStore.applyAiRegistryMutationResult(
      slotView(38, {
        mode: "registry_ref",
        provider_id: "p_ds",
        model_id: "qwen-image-2.0-pro",
        extras: { edit_model_id: "" },
      }),
      { sync: false, slot: "draw_image" },
    );
    const followHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "draw_image", forEdit: true, disabled: false }),
    );
    const followBtn = followHtml.match(/<button[^>]*data-slot-test-btn="true"[^>]*>/)?.[0] || "";
    assert.match(followBtn, /data-test-model-id="qwen-image-2\.0-pro"/);
    assert.match(followBtn, /data-test-for-edit="true"/);

    await ssrStore.applyAiRegistryMutationResult(
      slotView(39, { mode: "registry_ref", provider_id: "p_ds", model_id: "qwen-plus", extras: {} }),
      { sync: false, slot: "voice_llm" },
    );
    const voiceLlmHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: false, ...atProvider("p_ds") }),
    );
    const voiceLlmBtn = voiceLlmHtml.match(/<button[^>]*data-slot-test-btn="true"[^>]*>/)?.[0] || "";
    assert.match(voiceLlmHtml, /测试这个模型/);
    assert.match(voiceLlmBtn, /手动发 1 次最小流式对话与工具测试，只测这一个，不保存/);
    assert.doesNotMatch(voiceLlmBtn, /disabled/);
    assert.doesNotMatch(voiceLlmHtml, /检查账号|data-slot-test-unsupported/);

    await ssrStore.applyAiRegistryMutationResult(
      slotView(40, { mode: "registry_ref", provider_id: "p_ds", model_id: "qwen-plus", extras: {} }),
      { sync: false, slot: "voice_vision" },
    );
    const voiceVisionHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_vision", disabled: false, ...atProvider("p_ds") }),
    );
    const voiceVisionBtn = voiceVisionHtml.match(/<button[^>]*data-slot-test-btn="true"[^>]*>/)?.[0] || "";
    assert.match(voiceVisionHtml, /测试这个模型/);
    assert.match(voiceVisionBtn, /手动发 1 张 32×32 小图验证当前视觉模型，只测这一个，不保存/);
    assert.doesNotMatch(voiceVisionBtn, /disabled/);
    assert.doesNotMatch(voiceVisionHtml, /检查账号|data-slot-test-unsupported/);

    await ssrStore.applyAiRegistryMutationResult(
      slotView(41, { mode: "registry_ref", provider_id: "p_db", model_id: "volc.seedasr.sauc.duration", extras: {} }),
      { sync: false, slot: "voice_asr" },
    );
    const voiceAsrHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_asr", disabled: false, ...atProvider("p_db") }),
    );
    const voiceAsrBtn = voiceAsrHtml.match(/<button[^>]*data-slot-test-btn="true"[^>]*>/)?.[0] || "";
    assert.match(voiceAsrHtml, /测试这个模型/);
    assert.match(voiceAsrBtn, /手动发 1 秒测试音频验证当前语音识别模型，只测这一个，不保存/);
    assert.doesNotMatch(voiceAsrBtn, /disabled/);
    assert.doesNotMatch(voiceAsrHtml, /检查账号|data-slot-test-unsupported/);

    const ttsProbeCases = [
      [42, "p_db", "seed-tts-2.0", "手动发 1 次最小合成（「你好」）测试当前模型与音色，只测这一个，不保存"],
      [43, "p_edge", "edge_tts", "手动合成「你好」测试当前朗读音色（免费），只测这一个，不保存"],
      [44, "p_sv", "gpt_sovits", "手动发 1 次最小合成（「你好」）测试当前模型与音色，只测这一个，不保存"],
    ];
    for (const [revision, providerId, modelId, title] of ttsProbeCases) {
      await ssrStore.applyAiRegistryMutationResult(
        slotView(revision, { mode: "registry_ref", provider_id: providerId, model_id: modelId, extras: {} }),
        { sync: false, slot: "voice_tts" },
      );
      const html = renderToStaticMarkup(
        React.createElement(InlineSlotConfigurator, { slotId: "voice_tts", disabled: false, ...atProvider(providerId) }),
      );
      const btn = html.match(/<button[^>]*data-slot-test-btn="true"[^>]*>/)?.[0] || "";
      assert.match(html, /测试这个模型/, modelId);
      assert.match(btn, new RegExp(title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")), modelId);
      assert.doesNotMatch(btn, /disabled/, modelId);
      assert.doesNotMatch(html, /检查账号|data-slot-test-unsupported/, modelId);
    }

    ssrStore.openKeyManagerDrawer({ openAdd: false });
    const drawerHtml = renderToStaticMarkup(React.createElement(KeyManagerDrawer, { disabled: false }));
    const card = (id) => {
      const start = drawerHtml.indexOf(`data-km-provider-id="${id}"`);
      assert.ok(start >= 0, `缺少服务商卡片 ${id}`);
      const next = drawerHtml.indexOf('data-km-provider-id="', start + 10);
      return drawerHtml.slice(start, next === -1 ? undefined : next);
    };
    const tsCard = card("p_ts");
    assert.match(tsCard, /检查账号/);
    assert.match(tsCard, /仅发 1 次免费只读请求检查账号与密钥，不测试具体模型/);
    assert.doesNotMatch(tsCard, /最小决策|可能产生极少量费用/);
    assert.doesNotMatch(drawerHtml, /最小决策|可能产生极少量费用/);
    for (const id of ["p_db", "p_edge", "p_sv"]) {
      const html = card(id);
      assert.match(html, /data-km-no-probe="true"/);
      assert.match(html, /无免费账号检查，请在语音中心测试模型/);
      assert.doesNotMatch(html, /<button[^>]*>[\s\S]*检查账号/);
    }
  } finally {
    ssrStore.closeKeyManagerDrawer();
    ssrStore.resetAiRegistryStoreForTests();
  }
});

test("testAiProvider / testAiSlotModel 把 signal 交给 fetch，调用方中止会打断请求且不算超时", async () => {
  const seen = [];
  const prevFetch = globalThis.fetch;
  globalThis.fetch = (url, init = {}) => new Promise((_, reject) => {
    seen.push({ url: String(url), signal: init.signal });
    if (init.signal?.aborted) {
      reject(new DOMException("aborted", "AbortError"));
      return;
    }
    init.signal?.addEventListener("abort", () => {
      reject(new DOMException("aborted", "AbortError"));
    }, { once: true });
  });
  try {
    const slotCtl = new AbortController();
    const slotPending = testAiSlotModel(
      "draw_text",
      { provider_id: "p", model_id: "m" },
      { signal: slotCtl.signal },
    );
    assert.equal(seen.length, 1);
    assert.match(seen[0].url, /\/api\/ai\/slots\/draw_text\/test$/);
    assert.equal(seen[0].signal.aborted, false);
    slotCtl.abort();
    const slotRes = await slotPending;
    assert.equal(seen[0].signal.aborted, true);
    assert.equal(slotRes.ok, false);
    assert.equal(slotRes.timedOut, undefined);
    assert.match(slotRes.data.result, /网络连接失败/);

    const providerCtl = new AbortController();
    const providerPending = testAiProvider({ provider_id: "p_3" }, { signal: providerCtl.signal });
    assert.match(seen[1].url, /\/api\/ai\/providers\/test$/);
    providerCtl.abort();
    const providerRes = await providerPending;
    assert.equal(seen[1].signal.aborted, true);
    assert.equal(providerRes.ok, false);
    assert.equal(providerRes.timedOut, undefined);
  } finally {
    globalThis.fetch = prevFetch;
  }
});

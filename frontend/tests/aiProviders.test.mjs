// 统一模型供应商账本（PR-06）前端纯逻辑与组件门禁单测（严格对齐后端扁平 DTO 与枚举）。
import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  AI_CAPABILITY_KEYS,
  AI_PROVIDER_PROTOCOLS,
  AI_SLOT_DEFS,
  DASHSCOPE_BUILTIN_IMAGE_MODELS,
  DASHSCOPE_BUILTIN_TTS_MODELS,
  LOCAL_GATEWAY_PRESETS,
  OPENROUTER_BUILTIN_JEV_MODELS,
  aiProtocolInfo,
  allowedImageDialectsForProtocol,
  allowedProtocolsForSlot,
  buildExpectedEditTarget,
  buildRegistryEditConsentKey,
  createAiProvider,
  dashscopeTokenPlanKeyError,
  detectKeyVendorMismatch,
  effectiveModelCapabilities,
  generateDrawAiRequestId,
  isDrawAiTargetChanged,
  isFallbackCloudEgress,
  isJevModelId,
  cleanupLegacySecrets,
  setAiSlotBinding,
  isProviderAllowedForSlot,
  isReasoningModelSelected,
  isRegistryConflict,
  normalizeDashscopeProviderBaseUrl,
  partitionSlotModels,
  protocolIsKeyless,
  protocolSupportsHttpTest,
  protocolUsesStaticModelPresets,
  providerScopeMayHaveChanged,
  providerUsedSlots,
  rankSlotModelCandidates,
  resolveProviderVendorId,
  selectProviderById,
  slotAllowsFallback,
  slotModelMatch,
  suggestDashscopeProtocolForDraft,
  updateAiProvider,
  validateCustomHttpsProviderUrl,
} from "../src/aiProviders.js";
import { FALLBACK_AI_CATALOG } from "../src/aiCatalog.js";
import {
  applyAiRegistryMutationResult,
  closeKeyManagerDrawer,
  getAiRegistryState,
  getKeyManagerDrawerState,
  openKeyManagerDrawer,
  resetAiRegistryStoreForTests,
  retryAiRegistryVoiceSyncPoll,
  subscribeAiRegistry,
} from "../src/aiRegistryStore.js";
import { buildDrawAiGenerateRequest, drawAiReadiness } from "../src/drawAiGenerate.js";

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
  ]);
  assert.deepEqual(allowedProtocolsForSlot("voice_asr"), [
    "openai_compat",
    "local_gateway",
    "doubao_ws",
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
  assert.equal(protocolUsesStaticModelPresets("typesafe"), true);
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
  assert.equal(tsRanked[0]?.id, "jev-latest", "typesafe 决策槽位未拉取目录时内置 jev-latest 候选");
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
  const ssrStore = await server.ssrLoadModule("/src/aiRegistryStore.js");
  const { InlineSlotConfigurator } = await server.ssrLoadModule(
    "/src/components/ai/InlineSlotConfigurator.jsx",
  );
  const { KeyManagerDrawer } = await server.ssrLoadModule(
    "/src/components/ai/KeyManagerDrawer.jsx",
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
  const ssrStore = await server.ssrLoadModule("/src/aiRegistryStore.js");
  const { InlineSlotConfigurator } = await server.ssrLoadModule(
    "/src/components/ai/InlineSlotConfigurator.jsx",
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
        data: {
          slot: "draw_image",
          binding: { mode: "registry_ref", provider_id: "p_ds_img", model_id: "z-image-turbo", extras: {} },
        },
      },
      { sync: false },
    );

    const zImageHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "draw_image", disabled: false }),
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
  assert.deepEqual(allowedProtocolsForSlot("voice_asr"), ["openai_compat", "local_gateway", "doubao_ws"]);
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
        data: {
          slot: "voice_llm",
          binding: { mode: "registry_ref", provider_id: "p_bl", model_id: "qwen-plus", extras: {} },
        },
      },
      { sync: false },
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
  const ssrStore = await server.ssrLoadModule("/src/aiRegistryStore.js");
  const { InlineSlotConfigurator } = await server.ssrLoadModule("/src/components/ai/InlineSlotConfigurator.jsx");
  const { KeyManagerDrawer } = await server.ssrLoadModule("/src/components/ai/KeyManagerDrawer.jsx");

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
        data: {
          slot: "voice_llm",
          binding: { mode: "registry_ref", provider_id: "p_bl", model_id: "qwen-plus", extras: {} },
        },
      },
      { sync: false },
    );

    const cfgHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: false }),
    );
    assert.match(cfgHtml, /阿里云百炼/);
    assert.match(cfgHtml, /sk-ab••••9f2c/);
    assert.match(cfgHtml, /替换密钥/);
    assert.match(cfgHtml, /qwen-plus/);
    assert.match(cfgHtml, /还有 1 个没标能力/);
    assert.match(cfgHtml, /已隐藏 1 个不能对话的/);
    assert.match(cfgHtml, /改能力/);
    assert.match(cfgHtml, /单层备用大模型/);
    assert.doesNotMatch(cfgHtml, /账本|配置版本 #/, "原地配置器界面严禁出现“账本”或“配置版本 #N”工程黑话");

    const readonlyCfgHtml = renderToStaticMarkup(
      React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: true }),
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
    const ssrStore = await server.ssrLoadModule("/src/aiRegistryStore.js");
    const { InlineSlotConfigurator } = await server.ssrLoadModule("/src/components/ai/InlineSlotConfigurator.jsx");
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

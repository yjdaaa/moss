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
  LOCAL_GATEWAY_PRESETS,
  aiProtocolInfo,
  allowedImageDialectsForProtocol,
  allowedProtocolsForSlot,
  buildExpectedEditTarget,
  buildRegistryEditConsentKey,
  createAiProvider,
  effectiveModelCapabilities,
  generateDrawAiRequestId,
  isDrawAiTargetChanged,
  isFallbackCloudEgress,
  isImportSnapshotChanged,
  isProviderAllowedForSlot,
  isReasoningModelSelected,
  isRegistryConflict,
  normalizeDashscopeProviderBaseUrl,
  protocolIsKeyless,
  protocolSupportsHttpTest,
  protocolUsesStaticModelPresets,
  providerScopeMayHaveChanged,
  rankSlotModelCandidates,
  selectProviderById,
  slotAllowsFallback,
  suggestDashscopeProtocolForDraft,
  updateAiProvider,
} from "../src/aiProviders.js";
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
  assert.equal(buildRegistryEditConsentKey({ binding_mode: "legacy_standalone" }), "");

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
  assert.equal(buildExpectedEditTarget({ draw_edit: { binding_mode: "legacy_standalone" }, registry_revision: 7 }), null);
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
  assert.equal(isImportSnapshotChanged({ status: 409, data: { detail: { error_code: "import_snapshot_changed" } } }), true);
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
    settings: { enabled: true, provider: "openrouter", base_url: "https://openrouter.ai/api/v1", image_model: "", edit_model: "", svg_model: "" },
    has_key: false,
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
  const { AiProviderRegistryPanel, DrawAiRegistryChannelBanner } = await server.ssrLoadModule(
      "/src/components/draw/AiProviderRegistryPanel.jsx",
    );
    const readonlyHtml = renderToStaticMarkup(React.createElement(AiProviderRegistryPanel, { canEdit: false }));
    assert.match(readonlyHtml, /只能在电脑端主窗口里管理/);
    assert.doesNotMatch(readonlyHtml, /ai-reg-add-btn/);

    const editorHtml = renderToStaticMarkup(React.createElement(AiProviderRegistryPanel, { canEdit: true }));
    assert.doesNotMatch(editorHtml, /待 Phase 4 接入/);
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
      assert.match(editorHtml, new RegExp(`ai-slot-mode-${id}`));
    }

    const bannerHtml = renderToStaticMarkup(
      React.createElement(DrawAiRegistryChannelBanner, {
        status: {
          draw_image: { binding_mode: "registry_ref", provider_name: "本机 Magpie", model: "flux", readiness: "ready" },
          draw_text: { binding_mode: "registry_ref", provider_name: "本机 Ollama", model: "qwen2.5", readiness: "disabled", reason: "已停用" },
        },
        onOpenRegistry() {},
      }),
    );
    assert.match(bannerHtml, /本机 Magpie/);
    assert.match(bannerHtml, /本机 Ollama/);
    assert.match(bannerHtml, /已停用/);

    const { DrawAiSettingsPanel } = await server.ssrLoadModule(
      "/src/components/draw/DrawAiSettingsPanel.jsx",
    );
    const bothBoundHtml = renderToStaticMarkup(
      React.createElement(DrawAiSettingsPanel, {
        status: {
          can_edit: true,
          has_key: false,
          settings: { enabled: false, provider: "openrouter", base_url: "https://openrouter.ai/api/v1" },
          draw_image: { binding_mode: "registry_ref", provider_name: "本机 Magpie", model: "flux", readiness: "ready" },
          draw_text: { binding_mode: "registry_ref", provider_name: "本机 Ollama", model: "qwen2.5", readiness: "ready" },
        },
      }),
    );
    const enabledIdx = bothBoundHtml.indexOf("draw-ai-enabled");
    const saveMatches = bothBoundHtml.match(/id="draw-ai-settings-save"/g) || [];
    const saveIdx = bothBoundHtml.indexOf('id="draw-ai-settings-save"');
    const foldIdx = bothBoundHtml.indexOf("draw-ai-legacy-fold");
    assert.ok(enabledIdx > -1 && foldIdx > enabledIdx, "总开关必须在折叠区之外");
    assert.equal(saveMatches.length, 1, "全接管时 #draw-ai-settings-save 只能渲染一次，不得重复 id");
    assert.ok(saveIdx > -1 && saveIdx < foldIdx, "全接管时独立保存按钮必须位于折叠区之前");

    const oneBoundHtml = renderToStaticMarkup(
      React.createElement(DrawAiSettingsPanel, {
        status: {
          can_edit: true,
          has_key: true,
          settings: { enabled: true, provider: "openrouter", base_url: "https://openrouter.ai/api/v1" },
          draw_image: { binding_mode: "registry_ref", provider_name: "本机 Magpie", model: "flux", readiness: "ready" },
          draw_text: { binding_mode: "legacy_standalone", readiness: "ready" },
        },
      }),
    );
    assert.doesNotMatch(oneBoundHtml, /draw-ai-legacy-fold/, "仅一项接管时不得折叠另一项仍在使用的旧配置");
    assert.match(oneBoundHtml, /文本与微调.*仍在使用下方旧独立配置/);
    assert.match(oneBoundHtml, /id="draw-ai-image-model"[^>]*disabled=""/, "已被统一账号接管的生图旧输入框应禁用");
    assert.match(oneBoundHtml, /id="draw-ai-edit-model"[^>]*disabled=""/, "已被统一账号接管的改图旧输入框应禁用");
    assert.doesNotMatch(oneBoundHtml, /id="draw-ai-svg-model"[^>]*disabled=""/, "未接管的 SVG 文本模型输入框保持可编辑");
});

test("百炼新增生图预设、远端刷新能力防冲掉、openai_compat 百炼域名切换引导与 !enabled 非假就绪状态", async () => {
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

  // DrawAiRegistryChannelBanner：呈现 draw_edit 状态，且 !enabled 时不显示“已就绪”
  const server = await getViteSsrServer();
  const { DrawAiRegistryChannelBanner } = await server.ssrLoadModule(
    "/src/components/draw/AiProviderRegistryPanel.jsx",
  );

  const zImageEnabledHtml = renderToStaticMarkup(
    React.createElement(DrawAiRegistryChannelBanner, {
      status: {
        settings: { enabled: true },
        draw_image: { binding_mode: "registry_ref", provider_name: "阿里云百炼", model: "z-image-turbo", readiness: "ready" },
        draw_edit: {
          binding_mode: "registry_ref",
          provider_name: "阿里云百炼",
          model: "z-image-turbo",
          readiness: "invalid",
          reason: "z-image-turbo 仅支持文生图，不支持参考改图",
        },
        draw_text: { binding_mode: "legacy_standalone", readiness: "unconfigured" },
      },
    }),
  );
  assert.match(zImageEnabledHtml, /生图：[\s\S]*?z-image-turbo · 已就绪/);
  assert.match(zImageEnabledHtml, /改图：[\s\S]*?配置失效（z-image-turbo 仅支持文生图，不支持参考改图）/, "必须清晰呈现 draw_edit 不支持的原因");

  const masterOffHtml = renderToStaticMarkup(
    React.createElement(DrawAiRegistryChannelBanner, {
      status: {
        settings: { enabled: false },
        draw_image: { binding_mode: "registry_ref", provider_name: "阿里云百炼", model: "qwen-image-3.0-pro", readiness: "ready" },
        draw_edit: { binding_mode: "registry_ref", provider_name: "阿里云百炼", model: "qwen-image-3.0-pro", readiness: "ready" },
      },
      onEnableDrawAi() {},
    }),
  );
  assert.doesNotMatch(masterOffHtml, /已就绪/, "总开关关闭时严禁显示令人误解的「已就绪」");
  assert.match(masterOffHtml, /已绑定（待开启下方 AI 生图总开关）/);
  assert.match(masterOffHtml, /id="draw-ai-banner-enable-btn"/);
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

test("aiRegistryFocus 跨页直达提示读取一次即清空并归一化非法视图", async () => {
  const { requestAiRegistryGoto, takeAiRegistryGoto } = await import("../src/aiRegistryFocus.js");
  const store = new Map();
  const fakeStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => store.set(k, String(v)),
    removeItem: (k) => store.delete(k),
  };
  requestAiRegistryGoto({ slot: "voice_tts", view: "invalid_view" }, fakeStorage);
  assert.deepEqual(takeAiRegistryGoto(fakeStorage), { slot: "voice_tts", view: "slots" });
  assert.equal(takeAiRegistryGoto(fakeStorage), null, "跳转意图读取一次后必须清空");
});

test("第 5 批：allowedProtocolsForSlot / slotAllowsFallback 优先采用服务端目录并向后兼容静态回退，create/update 透传 vendor_id/region_id", async () => {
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
  } finally {
    globalThis.fetch = prevFetch;
  }
});

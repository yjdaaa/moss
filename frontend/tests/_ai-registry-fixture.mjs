// 「供应商列表 → 供应商详情」浏览器测试共用夹具：有状态的假模型账本 + 假内置语音服务。
// 只在本机回环页面里跑，不发任何外部请求；密钥全部是假的。
import assert from "node:assert/strict";
import { openTestPage, registerFixtureMount } from "./_harness.mjs";
import { FALLBACK_AI_CATALOG } from "../src/shared/ai/aiCatalog.js";

export const FAKE_KEYS = Object.freeze({
  p_deepgram: "fakekey-deepgram-0123456789abcdef-tail",
  p_assembly: "fakekey-assembly-0123456789abcdef-tail",
  p_custom: "sk-" + "fakekey-custom-0123456789abcdef-tail",
});

const hintOf = (raw) => (raw ? `${raw.slice(0, 4)}••••${raw.slice(-4)}` : null);
export const model = (id, caps, label = null) => ({
  id, display_name: label, detected_capabilities: caps, capability_overrides: null, provenance: caps.length ? "heuristic_rule" : "unknown",
});

function scopeOf(protocol, baseUrl) {
  const u = new URL(baseUrl);
  const tls = u.protocol === "https:" || u.protocol === "wss:";
  return {
    protocol,
    canonical_origin: `${u.protocol}//${u.hostname}:${u.port || (tls ? "443" : "80")}`,
    approved_service_path_prefix: "",
  };
}

export function provider(id, name, protocol, vendorId, baseUrl, models, extra = {}) {
  return {
    id, name, vendor_id: vendorId, region_id: null, protocol, gateway_preset: null, enabled: true,
    base_url: baseUrl, binding_scope: scopeOf(protocol, baseUrl), key_requirement: "required", key_revision: 1,
    models, has_key: Boolean(FAKE_KEYS[id]), key_hint: hintOf(FAKE_KEYS[id]), ...extra,
  };
}

/** 绑定某家供应商的某个模型；地址范围取供应商当前的。 */
export const bind = (state, providerId, modelId, extras = {}) => ({
  mode: "registry_ref",
  provider_id: providerId,
  model_id: modelId,
  expected_binding_scope: state.providers.find((p) => p.id === providerId).binding_scope,
  extras,
});

export function createFixtureState() {
  const registry = {
    schema_version: 1,
    initialized: true,
    lifecycle: "registry_active",
    registry_revision: 7,
    model_catalog_meta: { source: "models.dev", generated_at: "2026-12-22", model_count: 420, is_synced: false },
    providers: [
      provider("p_deepgram", "Deepgram", "deepgram", "deepgram", "https://api.deepgram.com", [
        model("nova-3", ["asr"], "Nova-3"),
        model("nova-2", ["asr"], "Nova-2"),
        model("aura-2-thalia-en", ["tts"], "Thalia（英文朗读）"),
      ]),
      provider("p_assembly", "AssemblyAI", "assemblyai", "assemblyai", "https://api.assemblyai.com", [
        model("universal-streaming-multilingual", ["asr"], "Universal Streaming"),
      ]),
      provider("p_custom", "自建中转", "openai_compat", "custom_openai_compat", "https://relay.example.com/v1", [
        model("fake-chat", ["chat", "tool_use"], "Fake Chat"),
        model("fake-vision", ["chat", "vision"], "Fake Vision"),
        model("fake-image", ["image_gen", "image_edit"], "Fake Image"),
        model("whisper-1", ["asr"], "Whisper"),
      ]),
      provider("p_edge", "微软 Edge 在线朗读", "edge_tts", "edge_tts", "wss://speech.platform.bing.com", [
        model("edge-tts", ["tts"], "微软 Edge 在线朗读"),
      ], { key_requirement: "optional", key_revision: 0 }),
      provider("p_nokey", "OpenAI", "openai_compat", "openai", "https://api.openai.com/v1", [
        model("gpt-fake", ["chat", "tool_use"], "GPT Fake"),
        model("whisper-fake", ["asr"], "Whisper Fake"),
      ], { key_revision: 0 }),
    ],
    slots: Object.fromEntries(
      ["voice_llm", "voice_vision", "voice_tts", "voice_asr", "voice_jev", "draw_image", "draw_text", "laser_feedback"]
        .map((slot) => [slot, { mode: "unbound" }]),
    ),
  };
  registry.slots.voice_llm = bind(registry, "p_custom", "fake-chat");
  registry.slots.voice_tts = bind(registry, "p_edge", "edge-tts", { voice: "zh-CN-XiaoxiaoNeural" });
  registry.slots.draw_image = bind(registry, "p_custom", "fake-image");
  return {
    registry,
    keys: { ...FAKE_KEYS },
    local: { asr: true, asr_model: "qwen3_asr_0_6b", tts: false, tts_model: "kokoro" },
    running: true,
    colab: false,
    // "ok" | "restart_fails"：服务还在跑时，来源写盘后重启失败，整次保存返回错误。
    // 服务已经停着时保存成功并标明未运行，由单独的启动命令失败。
    localSaveMode: "ok",
    // 账本保存成功之后，刷新整份账本却失败
    refreshFails: false,
    // 模拟“别的入口”在保存落库后立刻插进来：`afterSlotPut(state)` 只执行一次
    afterSlotPut: null,
    // 让某类请求停在半路：`gates.reveal` / `gates.slotPut` 等是测试持有的 Promise；
    // `registryGet` / `visionStatus` 先取当时的数据再停住，回来的就是旧响应
    gates: {},
    // 语音服务保存来源之前插进来的“别的入口”，只执行一次
    beforeLocalSave: null,
    // 写槽位之前插进来的“别的入口”：`beforeSlotPut(state, slot)`
    beforeSlotPut: null,
    feedbackEnabled: false,
    providerCreates: [],
    modelRefreshes: [],
    registryGets: 0,
    vision: {
      settings: { source: "dedicated", use_dialog_llm: false, keep_in_history: false, local_model: "qwen3_vl_4b", voice_cameras: { lan_enabled: true } },
      saveFails: false,
      // 覆盖状态里的 `ready` / `resolved_target` / `unavailable_reason`
      status: null,
    },
    // 本地模型的安装与下载状态，以及后端记着的「下完自动启用」
    localModels: structuredClone([...LOCAL_MODELS, ...VISION_MODELS.map((m) => ({ kind: "vision", ...m }))]),
    enableAfterDownload: { vision: null, tts: null },
    downloads: [],
    downloadFails: "",
    // 额外挂上「本地模型与磁盘」分组
    mountLocalModels: false,
    visionSaves: [],
    builtinStatusCalls: 0,
    visionStatusCalls: 0,
    localSaveEntered: 0,
    slotPuts: [],
    providerPuts: [],
    providerDeletes: [],
    reveals: [],
    localSaves: [],
    // 每次 voice_local_save 的原始载荷，包含被 409 拦下、没有写入的那一次。
    localSaveAttempts: [],
    starts: 0,
  };
}

const VISION_MODELS = [
  { id: "qwen3_vl_2b", label: "Qwen3-VL · 2B", size: 1_900_000_000, installed: false },
  { id: "qwen3_vl_4b", label: "Qwen3-VL · 4B", size: 3_300_000_000, installed: true },
];

const LOCAL_MODELS = [
  { id: "qwen3_asr_0_6b", kind: "asr", label: "Qwen3-ASR 0.6B", size: 640_000_000, installed: true, note: "中文准，支持热词" },
  { id: "sense_voice", kind: "asr", label: "SenseVoice", size: 230_000_000, installed: true, note: "体积小、速度快" },
  { id: "paraformer_streaming", kind: "asr", label: "Paraformer 流式", size: 220_000_000, installed: false, streaming: true },
  { id: "kokoro", kind: "tts", label: "Kokoro", size: 330_000_000, installed: true, note: "轻量多音色" },
  { id: "qwen3_tts_1_7b", kind: "tts", label: "Qwen3-TTS 1.7B", size: 2_300_000_000, installed: false },
  { id: "qwen3_tts_1_7b_clone", kind: "tts", engine: "audio_cpp_tts", label: "Qwen3-TTS 1.7B 声音克隆", size: 2_600_000_000, installed: true },
];

function sameScope(left, right) {
  return JSON.stringify(left) === JSON.stringify(right);
}

/** 身份已经对上，但供应商停用、缺密钥或豆包没填音色。返回后端会给的原因。 */
function unusableReason(state, slot) {
  const view = bindingView(state, slot);
  if (view.binding_mode !== "registry_ref" || view.valid) return "";
  return view.reason || "所选模型当前不可用";
}

/** 核对字段与当前槽位、供应商范围一致才允许写入。不一致时调用方什么都不能改。 */
function expectedBindingMatches(state, slot, expected) {
  const binding = state.registry.slots[slot];
  const provider = state.registry.providers.find((item) => item.id === binding?.provider_id);
  return Boolean(
    expected
    && binding?.mode === "registry_ref"
    && provider
    && binding.provider_id === expected.provider_id
    && binding.model_id === expected.model_id
    && sameScope(binding.expected_binding_scope, expected.expected_binding_scope)
    && sameScope(provider.binding_scope, expected.expected_binding_scope),
  );
}

function bindingView(state, slot) {
  const binding = state.registry.slots[slot];
  if (binding?.mode !== "registry_ref") return { binding_mode: "unbound" };
  const p = state.registry.providers.find((item) => item.id === binding.provider_id);
  const stale = JSON.stringify(p.binding_scope) !== JSON.stringify(binding.expected_binding_scope);
  // 与真实后端一致：豆包合成没填音色时判不可用
  const missingVoice = slot === "voice_tts" && p.protocol === "doubao_ws" && !binding.extras?.voice;
  const valid = Boolean(p.enabled && !stale && !missingVoice && (p.has_key || p.key_requirement === "optional"));
  return {
    binding_mode: "registry_ref",
    registry_revision: state.registry.registry_revision,
    provider_id: p.id,
    provider_name: p.name,
    protocol: p.protocol,
    model_id: binding.model_id,
    voice: binding.extras?.voice,
    enabled: p.enabled,
    has_key: p.has_key,
    fallback: binding.fallback || null,
    expected_binding_scope: binding.expected_binding_scope,
    valid,
    ...(valid ? {} : { reason: stale ? "供应商地址或协议已变更，请重新保存槽位绑定" : missingVoice ? "豆包合成需要填写音色" : "服务商已停用或缺少密钥" }),
  };
}

export function voiceStatus(state) {
  return {
    running: state.running,
    mode: "chat",
    voice_sync: state.registry.voice_sync,
    devices: [],
    sessions: [],
    local: {
      settings: { managed_indextts: false, managed_gpt_sovits: "", jev_filter_enabled: false, jev_model: "jev-latest", ...state.local },
      models: structuredClone(state.localModels),
      enable_after_download: structuredClone(state.enableAfterDownload),
      colab: { active: state.colab, enabled: state.colab },
    },
    jev: {
      voice_enabled: false,
      feedback_enabled: state.feedbackEnabled,
      feedback_ready: state.registry.slots.laser_feedback.mode === "registry_ref",
      feedback_model: state.registry.slots.laser_feedback.model_id,
    },
    registry_bindings: Object.fromEntries(
      ["voice_llm", "voice_vision", "voice_tts", "voice_asr", "voice_jev"].map((slot) => [slot, bindingView(state, slot)]),
    ),
  };
}

export function visionStatus(state) {
  const { settings } = state.vision;
  const binding = bindingView(state, "voice_vision");
  const llm = bindingView(state, "voice_llm");
  const visionModels = state.localModels.filter((m) => m.kind === "vision").map(({ id, label, size, installed }) => ({ id, label, size, installed }));
  const local = visionModels.find((m) => m.id === settings.local_model);
  const target = settings.source === "dialog_llm"
    ? { kind: "dialog_llm", model: llm.model_id, label: llm.model_id, vision_support: "supports" }
    : local
      ? { kind: "local", model: local.id, label: local.label }
      : settings.source === "auto"
        ? { kind: "local", model: "qwen3_vl_4b", label: "Qwen3-VL · 4B" }
        : { kind: "cloud", model: binding.model_id, label: binding.model_id };
  return {
    settings: structuredClone(settings),
    source: settings.source,
    ready: true,
    unavailable_reason: null,
    registry_binding: binding,
    resolved_target: target,
    dialog_llm: { configured: true, url: "https://relay.example.com/v1", model: llm.model_id, vision_support: "supports" },
    colab_override: { active: state.colab, url: "", model: state.colab ? "qwen3-vl-8b" : "" },
    local_models: visionModels,
    local_runtime: local ? { state: "ready", accelerator: "Metal" } : null,
    ...state.vision.status,
  };
}

/** 后端下载完成并校验通过：装好，还等着启用就换过去。 */
export function finishDownload(state, id) {
  const model = state.localModels.find((m) => m.id === id);
  model.installed = true;
  delete model.progress;
  const task = state.enableAfterDownload[model.kind];
  if (task?.model_id !== id || task.state !== "waiting") return;
  state.enableAfterDownload[model.kind] = null;
  if (model.kind === "vision") Object.assign(state.vision.settings, { source: "dedicated", use_dialog_llm: false, local_model: id });
  else Object.assign(state.local, { tts: true, tts_model: id, tts_speaker: task.speaker });
}

/** 后端没能自动启用：下载失败或用户改选了别的。 */
export function stopEnable(state, kind, message) {
  Object.assign(state.enableAfterDownload[kind], { state: "stopped", message });
}

async function voiceInvoke(state, command, args) {
  if (command === "voice_local_model_download") {
    state.downloads.push(structuredClone(args));
    if (state.downloadFails) return { error: { code: "local_model_download_failed", message: state.downloadFails, status: 409 } };
    const model = state.localModels.find((m) => m.id === args.id);
    model.progress ??= { state: "downloading", done: model.size * 0.35, total: model.size };
    if (args.enable) state.enableAfterDownload[model.kind] = { model_id: args.id, speaker: args.speaker ?? 0, state: "waiting", message: null };
    return { value: voiceStatus(state) };
  }
  if (command === "voice_local_model_cancel") {
    const model = state.localModels.find((m) => m.id === args.id);
    model.progress = { state: "cancelled" };
    if (state.enableAfterDownload[model.kind]?.model_id === args.id) stopEnable(state, model.kind, "下载已取消");
    return { value: voiceStatus(state) };
  }
  if (command === "voice_builtin_models_list") {
    const model = state.localModels.find((m) => m.id === args.input.model_id);
    return { value: {
      model_id: model.id, label: model.label, installed: model.installed, caching: false, cached_count: 0, total_count: 0, default_speaker: 0,
      languages: [{ code: "zh", label: "中文普通话", count: 2, sample_text: "你好，我是 MOSS 语音助手。", recommended: true }],
      speakers: [[0, "晓北"], [1, "云希"]].map(([id, name]) => ({
        id, name, code: `zf_${id}`, gender: "female", gender_label: "女声", lang: "zh", lang_label: "中文普通话", sample_text: "你好，我是 MOSS 语音助手。", recommended_for_zh: true, cached: false,
      })),
    } };
  }
  if (command === "voice_vision_status") {
    state.visionStatusCalls += 1;
    const value = visionStatus(state);
    const gate = state.gates.visionStatus;
    if (gate) {
      state.gates.visionStatus = null;
      await gate;
    }
    return { value };
  }
  if (command === "voice_vision_save") {
    state.beforeVisionSave?.(state);
    const expected = args.input?.expected_slot_binding;
    if (expected != null && !expectedBindingMatches(state, "voice_vision", expected)) {
      return { error: { code: "voice_binding_changed", message: "这里的模型刚在别处改过", status: 409 } };
    }
    const next = args.input.settings;
    const cloud = next?.source === "dedicated" && !next?.local_model;
    if (expected != null && cloud) {
      const reason = unusableReason(state, "voice_vision");
      if (reason) return { error: { code: "vision_invalid", message: reason, status: 400 } };
    }
    state.visionSaves.push(structuredClone(next));
    if (state.vision.saveFails) return { error: { code: "vision_invalid", message: "视觉设置写入失败" } };
    // 与真实后端一致：没带 voice_cameras 时保留已保存的摄像头设置
    state.vision.settings = { ...next, voice_cameras: next.voice_cameras ?? state.vision.settings.voice_cameras };
    return { value: visionStatus(state) };
  }
  if (command === "voice_builtin_status") {
    state.builtinStatusCalls += 1;
    const snapshot = voiceStatus(state);
    const gate = state.gates.builtinStatus;
    if (gate) {
      state.gates.builtinStatus = null;
      await gate;
    }
    return { value: snapshot };
  }
  if (command === "voice_local_save") {
    state.localSaveEntered += 1;
    state.localSaveAttempts.push(structuredClone(args.settings));
    const hold = state.gates.localSave;
    if (hold) {
      state.gates.localSave = null;
      await hold;
    }
    const expected = args.settings?.expected_slot_bindings;
    if (expected != null) {
      const slots = Object.entries(expected);
      const matched = slots.length > 0 && slots.every(([slot, want]) => expectedBindingMatches(state, slot, want));
      if (!matched) {
        return { error: { code: "voice_binding_changed", message: "这里的模型刚在别处改过", status: 409 } };
      }
      for (const [slot] of slots) {
        const reason = unusableReason(state, slot);
        if (reason) return { error: { code: "voice_settings_invalid", message: reason, status: 400 } };
      }
    }
    const { beforeLocalSave } = state;
    state.beforeLocalSave = null;
    beforeLocalSave?.(state);
    state.localSaves.push(args.settings);
    const applied = { ...args.settings };
    delete applied.expected_slot_bindings;
    // 与真实后端一致：改合成来源会清掉受管克隆标记
    if ("tts" in applied) Object.assign(state.local, { managed_indextts: false, managed_gpt_sovits: "" });
    Object.assign(state.local, applied);
    if (state.localSaveMode === "restart_fails") {
      const wasRunning = state.running;
      state.running = false;
      if (wasRunning) {
        return { error: { code: "builtin_start_failed", message: "端口被占用，内置语音服务没有启动" } };
      }
      return { value: { ...voiceStatus(state), restarted: false, hot_applied: false } };
    }
    // 与真实后端一致：服务本来停着时，保存成功不会把它标成运行中。
    if (!state.running) {
      return { value: { ...voiceStatus(state), restarted: false, hot_applied: false } };
    }
    return { value: { ...voiceStatus(state), restarted: true, hot_applied: false } };
  }
  if (command === "voice_builtin_start") {
    state.starts += 1;
    if (state.localSaveMode === "restart_fails") {
      return { error: { code: "builtin_start_failed", message: "端口被占用，内置语音服务没有启动" } };
    }
    state.running = true;
    return { value: voiceStatus(state) };
  }
  if (command === "get_export_settings") {
    return { value: { dir: null, effective_dir: "<downloads>", available: true, ask_each_time: false } };
  }
  return { error: { code: "fixture_unavailable", message: `夹具未实现 ${command}` } };
}

async function handleApi(route, state) {
  const req = route.request();
  const url = new URL(req.url());
  const { pathname } = url;
  if (!pathname.startsWith("/api/")) {
    if (url.hostname === "127.0.0.1" || url.hostname === "localhost") return route.continue();
    return route.abort();
  }
  const json = (body, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
  const ok = (result) => json({ success: true, result });
  const fail = (status, code, message) => json({ success: false, result: message, detail: { error_code: code } }, status);
  const conflict = () => fail(409, "registry_revision_conflict", "配置已在其他位置更新");
  const body = () => JSON.parse(req.postData() || "{}");
  const { registry } = state;
  const method = req.method();
  if (pathname === "/api/ai-providers/catalog") return ok(FALLBACK_AI_CATALOG);
  if (pathname === "/api/ai/providers" && method === "GET") {
    state.registryGets += 1;
    if (state.refreshFails) return fail(503, "runtime_unavailable", "读取账本失败");
    const snapshot = structuredClone(registry);
    await state.gates.registryGet;
    return ok(snapshot);
  }
  if (pathname === "/api/ai/providers" && method === "POST") {
    const b = body();
    state.providerCreates.push(b);
    if (b.expected_registry_revision !== registry.registry_revision) return conflict();
    const created = provider(`p_new_${state.providerCreates.length}`, b.name, b.protocol, b.vendor_id, b.base_url, [], {
      key_requirement: b.key_requirement, key_revision: b.api_key ? 1 : 0, has_key: Boolean(b.api_key), key_hint: hintOf(b.api_key),
    });
    registry.providers.push(created);
    registry.registry_revision += 1;
    return ok({ registry_revision: registry.registry_revision, data: created });
  }
  const modelRefresh = pathname.match(/^\/api\/ai\/providers\/([^/]+)\/models\/refresh$/);
  if (modelRefresh && method === "POST") {
    const found = registry.providers.find((p) => p.id === decodeURIComponent(modelRefresh[1]));
    state.modelRefreshes.push(found.id);
    if (found.protocol === "edge_tts") found.models = [model("edge-tts", ["tts"], "微软 Edge 在线朗读")];
    registry.registry_revision += 1;
    return ok({ registry_revision: registry.registry_revision, partial_refresh: false, discovered_count: found.models.length, provider: found });
  }
  if (pathname === "/api/ai/providers/model-catalog") {
    return ok({ auto_sync_enabled: false, source: "models.dev", generated_at: "2026-12-22", model_count: 420, is_synced: false, has_etag: false });
  }
  const reveal = pathname.match(/^\/api\/ai\/providers\/([^/]+)\/key\/reveal$/);
  if (reveal && method === "POST") {
    const id = decodeURIComponent(reveal[1]);
    state.reveals.push(id);
    await state.gates.reveal;
    return state.keys[id] ? ok({ api_key: state.keys[id] }) : fail(400, "missing_api_key", "该供应商缺少可用 API Key，请先在供应商账本填写密钥");
  }
  const slotMatch = pathname.match(/^\/api\/ai\/slots\/([^/]+)$/);
  if (slotMatch && method === "PUT") {
    const b = body();
    state.slotPuts.push({ slot: slotMatch[1], binding: b.binding });
    await state.gates.slotPut;
    state.beforeSlotPut?.(state, slotMatch[1]);
    if (b.expected_registry_revision !== registry.registry_revision) return conflict();
    const refs = b.binding.mode === "registry_ref" ? [b.binding, ...(b.binding.fallback ? [b.binding.fallback] : [])] : [];
    for (const ref of refs) {
      const scope = registry.providers.find((p) => p.id === ref.provider_id).binding_scope;
      if (JSON.stringify(scope) !== JSON.stringify(ref.expected_binding_scope)) {
        return fail(400, "slot_scope_mismatch", "供应商地址或协议已变更，请重新保存槽位绑定");
      }
    }
    registry.slots[slotMatch[1]] = b.binding;
    registry.registry_revision += 1;
    const saved = { registry_revision: registry.registry_revision, data: b.binding };
    const { afterSlotPut } = state;
    state.afterSlotPut = null;
    afterSlotPut?.(state);
    return ok(saved);
  }
  const providerMatch = pathname.match(/^\/api\/ai\/providers\/([^/]+)$/);
  if (providerMatch && method === "PUT") {
    const found = registry.providers.find((p) => p.id === decodeURIComponent(providerMatch[1]));
    const b = body();
    state.providerPuts.push({ id: found.id, body: b });
    if (b.expected_registry_revision !== registry.registry_revision) return conflict();
    const nextScope = scopeOf(b.protocol, b.base_url);
    // 与真实后端一致：换了源站且存有旧密钥时，必须同时重填或清空密钥
    if (nextScope.canonical_origin !== found.binding_scope.canonical_origin && found.has_key && b.key_action.action === "keep") {
      return fail(400, "binding_scope_changed_requires_key_reset", "更换服务地址后，请重新填写密钥");
    }
    found.base_url = b.base_url;
    found.binding_scope = nextScope;
    found.enabled = b.enabled;
    if (b.key_action.action === "set") state.keys[found.id] = b.key_action.value;
    if (b.key_action.action === "clear") delete state.keys[found.id];
    if (b.key_action.action !== "keep") {
      found.key_revision += 1;
      found.has_key = Boolean(state.keys[found.id]);
      found.key_hint = hintOf(state.keys[found.id]);
    }
    registry.registry_revision += 1;
    return ok({ registry_revision: registry.registry_revision, data: found });
  }
  if (providerMatch && method === "DELETE") {
    const id = decodeURIComponent(providerMatch[1]);
    const b = body();
    state.providerDeletes.push({ id, body: b });
    if (b.expected_registry_revision !== registry.registry_revision) return conflict();
    const used = Object.entries(registry.slots).filter(([, slot]) => slot.provider_id === id || slot.fallback?.provider_id === id);
    // 与真实后端一致：在用又没确认解除时拒绝；确认后同一次写入里解除绑定、清掉备用
    if (used.length > 0 && !b.unbind_in_use) return fail(409, "provider_in_use", "这个服务商正在被使用");
    for (const [kind, slot] of used) {
      if (slot.provider_id === id) registry.slots[kind] = { mode: "unbound" };
      else delete slot.fallback;
    }
    registry.providers = registry.providers.filter((p) => p.id !== id);
    delete state.keys[id];
    registry.registry_revision += 1;
    return ok({ registry_revision: registry.registry_revision, data: id });
  }
  return fail(503, "fixture_unavailable", `夹具未实现 ${method} ${pathname}`);
}

/** 供应商换了服务地址（在别处改的）：已保存的绑定还停在旧地址范围。 */
export function moveProvider(state, id, baseUrl) {
  const found = state.registry.providers.find((p) => p.id === id);
  found.base_url = baseUrl;
  found.binding_scope = scopeOf(found.protocol, baseUrl);
  state.registry.registry_revision += 1;
}

/** 打开夹具页：识别 / 大模型 / 合成 / 视觉 / Jev 真实卡片与快捷方案（真实状态轮询钩子）+ 画板生图与独立改图槽位。`setup(state)` 在打开页面前改初始状态。 */
export async function openRegistryFixture({ viewport = { width: 1280, height: 900 }, setup } = {}) {
  const state = createFixtureState();
  setup?.(state);
  const env = await openTestPage({ viewport });
  const { context, page, fixtureUrl } = env;
  const pageErrors = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));
  await context.route("**/*", (route) => handleApi(route, state));
  await page.exposeFunction("__mossFixtureInvoke", (command, args) => voiceInvoke(state, command, args));
  await page.addInitScript(() => {
    // 与真实桌面端一致：Rust 端 emit 的事件只有 event.listen 收得到，不会变成 DOM 事件
    const listeners = new Map();
    window.__EMIT_TAURI_EVENT__ = (name) => { for (const fn of listeners.get(name) || []) fn({ event: name, payload: null }); };
    window.__TAURI_LISTENER_COUNT__ = (name) => listeners.get(name)?.size || 0;
    window.__TAURI__ = {
      core: {
        invoke: async (command, args) => {
          if (command === "get_backend_origin") return window.location.origin;
          if (command === "get_desktop_session") return "a".repeat(64);
          const { value, error } = await window.__mossFixtureInvoke(command, args || {});
          if (error) throw error;
          return value;
        },
      },
      event: {
        listen: async (name, fn) => {
          await window.__TAURI_LISTEN_GATE__;
          if (window.__TAURI_LISTEN_FAILS__) throw new Error("event.listen 不可用");
          if (!listeners.has(name)) listeners.set(name, new Set());
          listeners.get(name).add(fn);
          return () => listeners.get(name).delete(fn);
        },
      },
    };
  });
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }, { mountLocalModels }) => {
    const { refreshDesktopSession } = await import("/src/shared/api/authSession.js");
    await refreshDesktopSession();
    const h = React.createElement;
    const { BuiltinModelGroups } = await import("/src/features/voice/builtin/BuiltinModelGroups.jsx");
    const { LocalModelsGroup } = await import("/src/features/voice/builtin/LocalModelsGroup.jsx");
    const { BuiltinJevGroup } = await import("/src/features/voice/builtin/BuiltinJevGroup.jsx");
    const { SchemeCardsSection } = await import("/src/features/voice/builtin/SchemeCardsSection.jsx");
    const { useBuiltinStatus } = await import("/src/features/voice/builtin/useBuiltinStatus.js");
    const { InlineSlotConfigurator } = await import("/src/shared/ai/components/InlineSlotConfigurator.jsx");
    const { VoiceGroup } = await import("/src/ui/VoiceLayout.jsx");
    const { default: VoiceVisionCard } = await import("/src/features/voice/VoiceVisionCard.jsx");
    const { AppDialogHost } = await import("/src/ui/AppDialog.jsx");
    const { KeyManagerDrawer } = await import("/src/shared/ai/components/KeyManagerDrawer.jsx");
    function Harness() {
      const builtin = useBuiltinStatus();
      if (!builtin.status) return null;
      return h("main", { style: { maxWidth: 880, margin: "0 auto", padding: 16, display: "grid", gap: 12 } },
        h(BuiltinModelGroups, { builtin }),
        h(VoiceVisionCard, { status: builtin.status, onStatus: builtin.setStatus }),
        mountLocalModels && h(LocalModelsGroup, { builtin }),
        h(VoiceGroup, { id: "fixture-draw", title: "画板生图", persistFold: false },
          h(InlineSlotConfigurator, { slotId: "draw_image" })),
        h(VoiceGroup, { id: "fixture-draw-edit", title: "画板改图", persistFold: false },
          h(InlineSlotConfigurator, { slotId: "draw_image", forEdit: true })),
        h(BuiltinJevGroup, { builtin }),
        h(SchemeCardsSection, { builtin }),
        h(KeyManagerDrawer),
        h(AppDialogHost));
    }
    createRoot(rootEl).render(h(Harness));
  }, { mountLocalModels: state.mountLocalModels });
  await page.goto(fixtureUrl, { waitUntil: "domcontentloaded" });
  await page.locator("#voice-group-builtin-model-asr").waitFor({ state: "visible" });
  return { ...env, state, pageErrors };
}

/** 展开某张卡片，返回它的分组容器。 */
export async function openGroup(page, section) {
  const group = page.locator(`#voice-group-${section}`);
  await group.locator("> .voice-group-h, [data-group-toggle]").first().click();
  return group;
}

/** 从列表进某家供应商，选中模型并点确认按钮。 */
export async function pickModel(cfg, providerId, modelId) {
  await cfg.locator(`[data-open-source="${providerId}"]`).click();
  await cfg.locator(`[data-model-id="${modelId}"] [data-model-pick]`).click();
  await cfg.locator('[data-confirm-model-btn="true"]').click();
}

/** 让页面里的共享账本重新读一次后端，相当于“别的入口改过之后刷新到了”。 */
export const refreshRegistry = (page) => page.evaluate(async () => {
  const { refreshAiRegistry } = await import("/src/shared/ai/aiRegistryStore.js");
  await refreshAiRegistry({ silent: true, force: true });
});

/** 场景运行器：一个场景失败不挡后面的场景，`finish()` 最后一起报。 */
export function createScenarios() {
  const failures = [];
  return {
    async scenario(name, setup, run) {
      const env = await openRegistryFixture({ setup });
      env.page.setDefaultTimeout(6_000);
      try {
        await run(env);
        assert.deepEqual(env.pageErrors, [], "页面不能有未捕获异常");
        console.log(`✓ ${name}`);
      } catch (error) {
        failures.push(name);
        console.error(`✗ ${name}\n  ${String(error.message).split("\n").slice(0, 6).join("\n  ")}`);
      } finally {
        await env.close();
      }
    },
    finish() {
      if (failures.length === 0) return;
      console.error(`\n${failures.length} 个场景失败：\n- ${failures.join("\n- ")}`);
      process.exitCode = 1;
    },
  };
}

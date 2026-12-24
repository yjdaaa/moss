// 统一模型与密钥双层配置端到端浏览器实测（mock 严格按 Rust 真实序列化 DTO 与 deny_unknown_fields 校验）：
// 1. 「偏好设置 › 模型与密钥」唤出 KeyManagerDrawer（Esc 只关抽屉不关偏好设置）、未初始化禁用清理、离线前缀识别（0 外网/AI 请求）；
// 2. 新增本机 Magpie、阿里云百炼与 TypeSafe（0 自动测连 + TypeSafe「检查账号」无付费提示 + 零「账本」黑话）；
// 3. 原地一行换密钥（跨厂商前缀拦截 0 写入、保存新密钥后 key_hint 即时更新）、409 乐观并发冲突自动刷新重试、严格 UpsertProviderModelInput；
// 4. 清理旧密钥 showConfirm 二次确认（只发 expected_registry_revision，不影响现有服务商与槽位）；
// 5. 画板「AI 生图」顶部紧凑模型条 + 原地 InlineSlotConfigurator：能力真筛选、未标注一键补标、原地改 8 项能力实时同步且不静默解绑、
//    409 槽位冲突自动刷新、出图方言持久化、生成取消携带同一 request_id；
// 6. draw_text 本地→云端单层备用强制 showConfirm 出网确认 + 抽屉在用槽位一键跳转 /draw；
// 7. 画板底部选中浮条安全红线：draw_text=disabled 0 穿透、断言 A06（expected_target + 409 重弹新目标确认）、I11、慢请求取消与 P1-B 并发取消；
// 8. 非桌面只读端拦截：偏好设置与画板均只读，KeyManagerDrawer 仅只读提示且 0 次拉取/写入 /api/ai/providers。
// Run: node scripts/test-frontend-browser.mjs tests/ai-providers.browser.mjs (from repo root)
import assert from "node:assert/strict";
import { FIXTURE_SHELL_PATH, openTestPage, registerFixtureMount } from "./_harness.mjs";
import { FALLBACK_AI_CATALOG } from "../src/aiCatalog.js";

const PNG_8 =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP4z8CAFWEXHbQSACj/P8Fu7N9hAAAAAElFTkSuQmCC";

const VALID_GATEWAY_PRESETS = new Set(["ollama", "magpie", "one_api", "custom_loopback"]);
const VALID_CAPS = new Set(["chat", "tool_use", "vision", "image_gen", "image_edit", "reasoning", "tts", "asr"]);

function mockKeyHint(rawKey, protocol = "") {
  const s = String(rawKey || "").trim();
  if (!s) return null;
  if (protocol === "doubao_ws" && /^\d+:/.test(s)) return "••••";
  if (s.length < 12) return "••••";
  return `${s.slice(0, 5)}••••${s.slice(-4)}`;
}

const INITIAL_SCENE = JSON.stringify({
  version: 1,
  elements: [
    {
      id: "bmp-a06",
      type: "image",
      fileId: "file-bmp-a06",
      status: "saved",
      scale: [1, 1],
      x: 620,
      y: 160,
      width: 80,
      height: 80,
      angle: 0,
      strokeColor: "transparent",
      backgroundColor: "transparent",
      fillStyle: "solid",
      strokeWidth: 1,
      strokeStyle: "solid",
      roughness: 0,
      opacity: 100,
      groupIds: [],
      frameId: null,
      roundness: null,
      seed: 1,
      version: 1,
      versionNonce: 1,
      isDeleted: false,
      boundElements: null,
      updated: 1,
      link: null,
      locked: false,
    },
  ],
  appState: { viewBackgroundColor: "#ffffff", scrollX: 0, scrollY: 0, zoom: { value: 1 } },
  files: { "file-bmp-a06": { id: "file-bmp-a06", mimeType: "image/png", dataURL: PNG_8, created: 1700000000000 } },
  filesDropped: false,
});

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 960 } });
try {
  let registry = {
    schema_version: 1,
    initialized: false,
    lifecycle: "uninitialized",
    registry_revision: 0,
    model_catalog_meta: {
      source: "models.dev",
      generated_at: "2026-12-22",
      model_count: 420,
      is_synced: false,
    },
    providers: [],
    slots: {
      draw_image: { mode: "unbound" },
      draw_text: { mode: "unbound" },
      laser_feedback: { mode: "unbound" },
    },
  };
  let drawStatus = {
    can_edit: true,
    registry_revision: 0,
    draw_image: { readiness: "unconfigured", binding_mode: "unbound" },
    draw_edit: { readiness: "unconfigured", binding_mode: "unbound" },
    draw_text: { readiness: "unconfigured", binding_mode: "unbound" },
  };
  let simulateNextSlotConflict = false;
  let simulateNextEditDrift = false;
  let simulateNextEditDriftToDisabledText = false;
  let simulateNextEditSlow = false;
  let holdNextSettingsRequest = false;
  let holdNextSlotTest = false;
  let releaseHeldSlotTest = null;
  let heldSlotTestDone = null;
  let heldSlotTestHits = 0;
  let driftDrawImageProviderOnNextGet = false;
  let savedDrawImageBinding = null;
  let releaseSlowSettings = null;
  let slowSettingsHandlerDone = null;
  let settingsSlowHits = 0;
  let drawStateGetHits = 0;
  const pendingSlowRequests = new Map();
  let aiParseRequests = 0;
  const aiEditPayloads = [];
  const aiGeneratePayloads = [];
  const aiCancelPayloads = [];
  const testProviderPayloads = [];
  const slotTestPayloads = [];
  let manualAccountChecks = 0;
  let typesafeRefreshes = 0;
  let typesafeFallback = true;
  const createProviderPayloads = [];
  const updateProviderPayloads = [];
  const upsertModelPayloads = [];
  const cleanupPayloads = [];
  const slotPutPayloads = [];
  let modelCatalogState = {
    auto_sync_enabled: true,
    source: "models.dev",
    generated_at: "2026-12-22",
    model_count: 420,
    is_synced: false,
    has_etag: false,
  };
  let nextCatalogSyncMode = "not_modified";
  let catalogStatusGetHits = 0;
  let providersGetHits = 0;
  const catalogSettingsPayloads = [];
  const catalogSyncHits = [];
  let catalogHits = 0;
  const aiOutboundHits = [];
  const VALID_VENDOR_REGIONS = new Map(
    FALLBACK_AI_CATALOG.vendors.map((v) => [v.id, new Set((v.regions || []).map((r) => r.id))]),
  );

  const pageErrors = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));

  await page.addInitScript(({ initialScene }) => {
    window.__TAURI__ = {
      core: {
        invoke: async (command) => {
          if (command === "get_backend_origin") return window.location.origin;
          if (command === "get_desktop_session") return "a".repeat(64);
          if (command === "get_export_settings") {
            return { dir: null, effective_dir: "<downloads>", available: true, ask_each_time: false };
          }
          throw new Error(`Synthetic Tauri command unavailable: ${command}`);
        },
      },
      event: { listen: async () => () => {} },
    };
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "127.0.0.1");
    if (!localStorage.getItem("moss.draw.scene.v1")) localStorage.setItem("moss.draw.scene.v1", initialScene);
  }, { initialScene: INITIAL_SCENE });

  let savedDrawState = {
    exists: true,
    scene: INITIAL_SCENE,
    last_preview: null,
    form: { material: "椴木", thickness_mm: "3" },
    last_accepted_fingerprint: null,
  };

  function syncDrawStatusFromSlot(slot, binding) {
    const prov = binding?.provider_id ? registry.providers.find((p) => p.id === binding.provider_id) : null;
    if (slot === "draw_image") {
      if (binding?.mode === "registry_ref" && prov) {
        const ch = {
          readiness: prov.enabled ? "ready" : "disabled",
          binding_mode: "registry_ref",
          provider_id: prov.id,
          provider_name: prov.name,
          protocol: prov.protocol,
          model: binding.model_id,
          binding_scope: prov.binding_scope,
        };
        drawStatus = {
          ...drawStatus,
          registry_revision: registry.registry_revision,
          draw_image: ch,
          draw_edit: { ...ch, model: binding.extras?.edit_model_id || binding.model_id },
        };
      } else {
        drawStatus = {
          ...drawStatus,
          registry_revision: registry.registry_revision,
          draw_image: { readiness: "unconfigured", binding_mode: "unbound" },
          draw_edit: { readiness: "unconfigured", binding_mode: "unbound" },
        };
      }
    } else if (slot === "draw_text") {
      if (binding?.mode === "registry_ref" && prov) {
        drawStatus = {
          ...drawStatus,
          registry_revision: registry.registry_revision,
          draw_text: {
            readiness: prov.enabled ? "ready" : "disabled",
            binding_mode: "registry_ref",
            provider_id: prov.id,
            provider_name: prov.name,
            protocol: prov.protocol,
            model: binding.model_id,
            binding_scope: prov.binding_scope,
          },
        };
      } else {
        drawStatus = {
          ...drawStatus,
          registry_revision: registry.registry_revision,
          draw_text: { readiness: "unconfigured", binding_mode: "unbound" },
        };
      }
    }
  }

  await context.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const json = (body, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
    const body = () => JSON.parse(req.postData() || "{}");
    const isLoopback = url.hostname === "127.0.0.1" || url.hostname === "localhost" || url.hostname === "[::1]";
    if (
      !isLoopback
      || url.pathname.startsWith("/api/ai/")
      || url.pathname.startsWith("/api/ai-providers/")
      || url.pathname.startsWith("/api/draw/ai-")
      || url.pathname.startsWith("/api/jev/")
      || url.pathname.startsWith("/v1/")
    ) {
      aiOutboundHits.push(`${req.method()} ${url.href}`);
    }

    if (url.pathname === "/api/ai-providers/catalog") {
      assert.equal(req.method(), "GET");
      catalogHits += 1;
      return json({ success: true, result: FALLBACK_AI_CATALOG });
    }

    if (url.pathname === "/api/ai/providers") {
      if (req.method() === "GET") {
        providersGetHits += 1;
        if (driftDrawImageProviderOnNextGet && registry.slots.draw_image?.mode === "registry_ref") {
          driftDrawImageProviderOnNextGet = false;
          savedDrawImageBinding = JSON.parse(JSON.stringify(registry.slots.draw_image));
          registry.slots.draw_image = {
            ...savedDrawImageBinding,
            provider_id: "p_2",
            model_id: "qwen-image-2.0-pro",
          };
        }
        return json({ success: true, result: registry });
      }
      if (req.method() === "POST") {
        const b = body();
        createProviderPayloads.push(b);
        if (b.gateway_preset != null && !VALID_GATEWAY_PRESETS.has(b.gateway_preset)) {
          return json({ success: false, result: `未知 gateway_preset: ${b.gateway_preset}` }, 400);
        }
        if (b.region_id != null && !b.vendor_id) {
          return json({ success: false, result: "传入 region_id 时必须同时指定 vendor_id" }, 400);
        }
        if (b.vendor_id != null) {
          const validRegions = VALID_VENDOR_REGIONS.get(b.vendor_id);
          if (!validRegions) return json({ success: false, result: `未知 vendor_id: ${b.vendor_id}` }, 400);
          if (b.region_id != null && !validRegions.has(b.region_id)) {
            return json({ success: false, result: `未知 region_id: ${b.region_id}` }, 400);
          }
        }
        registry.initialized = true;
        registry.lifecycle = "registry_active";
        registry.registry_revision += 1;
        const id = `p_${registry.providers.length + 1}`;
        const parsedUrl = new URL(b.base_url);
        const port = parsedUrl.port || (parsedUrl.protocol === "https:" || parsedUrl.protocol === "wss:" ? "443" : "80");
        const scope = {
          protocol: b.protocol,
          canonical_origin: `${parsedUrl.protocol}//${parsedUrl.hostname}:${port}`,
          approved_service_path_prefix: "",
        };
        const flatItem = {
          id,
          name: b.name,
          vendor_id: b.vendor_id ?? null,
          region_id: b.region_id ?? null,
          protocol: b.protocol,
          gateway_preset: b.gateway_preset || null,
          enabled: b.enabled,
          base_url: b.base_url,
          binding_scope: scope,
          key_requirement: b.key_requirement,
          key_revision: b.api_key ? 1 : 0,
          models: [],
          has_key: Boolean(b.api_key),
          key_hint: mockKeyHint(b.api_key, b.protocol),
        };
        registry.providers.push(flatItem);
        return json({ success: true, result: { registry_revision: registry.registry_revision, data: flatItem } });
      }
    }

    if (url.pathname === "/api/ai/providers/model-catalog" && req.method() === "GET") {
      catalogStatusGetHits += 1;
      return json({ success: true, result: { ...modelCatalogState } });
    }

    if (url.pathname === "/api/ai/providers/model-catalog/settings" && req.method() === "PUT") {
      const b = body();
      const keys = Object.keys(b);
      if (keys.length !== 1 || keys[0] !== "auto_sync_enabled" || typeof b.auto_sync_enabled !== "boolean") {
        return json({ success: false, result: "请求体字段不合法" }, 400);
      }
      catalogSettingsPayloads.push(b);
      modelCatalogState = { ...modelCatalogState, auto_sync_enabled: b.auto_sync_enabled };
      return json({ success: true, result: { ...modelCatalogState } });
    }

    if (url.pathname === "/api/ai/providers/model-catalog/sync" && req.method() === "POST") {
      const b = body();
      if (Object.keys(b).length !== 0) {
        return json({ success: false, result: "同步接口不接受额外字段" }, 400);
      }
      catalogSyncHits.push({ mode: nextCatalogSyncMode });
      if (nextCatalogSyncMode === "error") {
        return json({
          success: false,
          result: "更新模型目录失败：连接目录源超时",
          detail: { error_code: "model_catalog_sync_failed" },
        }, 502);
      }
      if (nextCatalogSyncMode === "not_modified") {
        modelCatalogState = {
          ...modelCatalogState,
          last_checked_at_ms: Date.UTC(2026, 11, 22, 10, 30, 0),
        };
        return json({
          success: true,
          result: { outcome: "not_modified", status: { ...modelCatalogState } },
        });
      }
      if (nextCatalogSyncMode === "kept_builtin_newer") {
        modelCatalogState = {
          ...modelCatalogState,
          last_checked_at_ms: Date.UTC(2026, 11, 22, 10, 32, 0),
        };
        return json({
          success: true,
          result: { outcome: "kept_builtin_newer", status: { ...modelCatalogState } },
        });
      }
      modelCatalogState = {
        ...modelCatalogState,
        generated_at: "2026-12-23",
        model_count: 518,
        is_synced: true,
        last_checked_at_ms: Date.UTC(2026, 11, 22, 10, 35, 0),
        last_synced_at_ms: Date.UTC(2026, 11, 22, 10, 35, 0),
        has_etag: true,
      };
      registry.model_catalog_meta = {
        source: modelCatalogState.source,
        generated_at: modelCatalogState.generated_at,
        model_count: modelCatalogState.model_count,
        is_synced: true,
      };
      const aggProv = registry.providers.find((p) => p.id === "p_or_agg");
      const freshModel = aggProv?.models?.find((m) => m.id === "openai/gpt-5.6-fresh");
      if (freshModel) {
        freshModel.detected_capabilities = ["chat", "vision"];
        freshModel.provenance = "public_catalog";
        freshModel.maker = "OpenAI";
        freshModel.family = "gpt-5.6-fresh";
        freshModel.release_date = "2026-12-23";
        freshModel.context_window = 262_144;
      }
      return json({
        success: true,
        result: { outcome: "updated", status: { ...modelCatalogState } },
      });
    }

    if (
      url.pathname.startsWith("/api/ai/providers/")
      && url.pathname.split("/").length === 5
      && req.method() === "PUT"
    ) {
      const pid = decodeURIComponent(url.pathname.split("/")[4]);
      const b = body();
      updateProviderPayloads.push({ pid, body: b });
      const found = registry.providers.find((p) => p.id === pid);
      if (!found) return json({ success: false, result: "供应商不存在" }, 404);
      if (b.expected_registry_revision !== registry.registry_revision) {
        return json({
          success: false,
          result: "配置已被其他窗口更新",
          detail: { error_code: "registry_revision_conflict", current_revision: registry.registry_revision },
        }, 409);
      }
      found.name = b.name;
      found.protocol = b.protocol;
      found.gateway_preset = b.gateway_preset ?? null;
      found.enabled = b.enabled;
      found.base_url = b.base_url;
      found.key_requirement = b.key_requirement;
      if (b.key_action?.action === "clear") {
        found.has_key = false;
        found.key_hint = null;
      }
      if (b.key_action?.action === "set") {
        found.has_key = true;
        found.key_hint = mockKeyHint(b.key_action.value, found.protocol);
      }
      registry.registry_revision += 1;
      return json({ success: true, result: { registry_revision: registry.registry_revision, data: found } });
    }

    if (url.pathname === "/api/ai/providers/test") {
      const b = body();
      testProviderPayloads.push(b);
      return json({
        success: true,
        result: {
          ok: true,
          mode: "account_only",
          http_status: 200,
          elapsed_ms: 320,
          message: "账号检查通过，未测试具体模型",
        },
      });
    }

    if (url.pathname === "/api/ai/providers/cleanup-legacy") {
      const b = body();
      cleanupPayloads.push(b);
      assert.equal(req.method(), "POST");
      assert.deepEqual(b, { expected_registry_revision: registry.registry_revision });
      registry.registry_revision += 1;
      return json({
        success: true,
        result: {
          registry_revision: registry.registry_revision,
          deleted_secret_names: ["draw_ai_api_key", "jev_api_key", "voice.tts.main"],
        },
      });
    }

    if (url.pathname.endsWith("/models/refresh") && url.pathname.startsWith("/api/ai/providers/")) {
      const pid = decodeURIComponent(url.pathname.split("/")[4]);
      const found = registry.providers.find((p) => p.id === pid);
      if (found) {
        if (found.protocol === "local_gateway") {
          found.models = [
            {
              id: "flux-local",
              display_name: "Flux Local",
              detected_capabilities: ["image_gen", "image_edit"],
              capability_overrides: null,
              provenance: "upstream_metadata",
            },
            {
              id: "qwen2.5-local",
              display_name: "Qwen 2.5 Local",
              detected_capabilities: ["chat", "tool_use"],
              capability_overrides: null,
              provenance: "heuristic_rule",
            },
            {
              id: "mystery-unlabeled",
              display_name: "未标注自定义模型",
              detected_capabilities: [],
              capability_overrides: null,
              provenance: "unknown",
            },
          ];
        } else if (found.protocol === "dashscope") {
          found.models = [
            {
              id: "qwen-plus",
              display_name: "Qwen Plus",
              detected_capabilities: ["chat", "tool_use"],
              capability_overrides: null,
              provenance: "heuristic_rule",
            },
            {
              id: "qwen-image-2.0-pro",
              display_name: "通义万相 2.0 Pro",
              detected_capabilities: ["image_gen", "image_edit"],
              capability_overrides: null,
              provenance: "heuristic_rule",
            },
          ];
        } else if (found.protocol === "typesafe") {
          typesafeRefreshes += 1;
          const presets = FALLBACK_AI_CATALOG.vendors.find((vendor) => vendor.id === "typesafe").static_models;
          found.models = typesafeFallback
            ? presets.map(({ id, label }) => ({
              id, display_name: label, detected_capabilities: [], capability_overrides: null, provenance: "heuristic_rule",
            }))
            : [{ id: "jev-preview", display_name: "Preview", detected_capabilities: [], provenance: "upstream_metadata" }];
        } else if (found.protocol === "doubao_ws") {
          found.models = [
            {
              id: "seed-tts-2.0",
              display_name: "豆包语音合成 2.0",
              detected_capabilities: ["tts"],
              capability_overrides: null,
              provenance: "heuristic_rule",
            },
            {
              id: "volc.seedasr.sauc.duration",
              display_name: "豆包流式识别",
              detected_capabilities: ["asr"],
              capability_overrides: null,
              provenance: "heuristic_rule",
            },
          ];
        } else if (found.protocol === "edge_tts") {
          found.models = [
            {
              id: "edge-tts",
              display_name: "微软 Edge 在线朗读",
              detected_capabilities: ["tts"],
              capability_overrides: null,
              provenance: "heuristic_rule",
            },
          ];
        } else if (found.protocol === "gpt_sovits") {
          found.models = [
            {
              id: "gpt-sovits",
              display_name: "GPT-SoVITS / IndexTTS",
              detected_capabilities: ["tts"],
              capability_overrides: null,
              provenance: "heuristic_rule",
            },
          ];
        } else if (["deepgram", "fish_audio", "elevenlabs", "assemblyai"].includes(found.protocol)) {
          const { static_models } = FALLBACK_AI_CATALOG.vendors.find((vendor) => vendor.id === found.protocol);
          found.models = static_models.map(({ id, label, capabilities }) => ({
            id, display_name: label, detected_capabilities: capabilities, capability_overrides: null, provenance: "heuristic_rule",
          }));
        }
        registry.registry_revision += 1;
      }
      return json({
        success: true,
        result: {
          registry_revision: registry.registry_revision,
          partial_refresh: found?.protocol === "typesafe" && typesafeFallback,
          discovered_count: found?.models?.length || 0,
          provider: found,
        },
      });
    }

    if (url.pathname.includes("/models/") && url.pathname.startsWith("/api/ai/providers/")) {
      const parts = url.pathname.split("/");
      const pid = decodeURIComponent(parts[4]);
      const mid = decodeURIComponent(parts[6]);
      const found = registry.providers.find((p) => p.id === pid);
      if (found && req.method() === "PUT") {
        const b = body();
        // 严格校验 Rust #[serde(deny_unknown_fields)] UpsertProviderModelInput
        const allowedKeys = new Set(["display_name", "capability_overrides", "expected_registry_revision"]);
        for (const k of Object.keys(b)) {
          if (!allowedKeys.has(k)) {
            return json({ success: false, result: `unknown field '${k}'` }, 400);
          }
        }
        if (b.capability_overrides !== null && b.capability_overrides !== undefined) {
          if (!Array.isArray(b.capability_overrides)) {
            return json({ success: false, result: "capability_overrides must be array" }, 400);
          }
          for (const cap of b.capability_overrides) {
            if (!VALID_CAPS.has(cap)) {
              return json({ success: false, result: `unknown capability '${cap}'` }, 400);
            }
          }
        }
        upsertModelPayloads.push({ pid, mid, body: b });
        const idx = found.models.findIndex((m) => m.id === mid);
        const existing = idx >= 0 ? found.models[idx] : null;
        const entry = {
          ...(existing || {}),
          id: mid,
          display_name: b.display_name ?? (existing ? existing.display_name : null),
          detected_capabilities: existing ? existing.detected_capabilities : [],
          capability_overrides: b.capability_overrides ?? null,
          provenance: existing ? existing.provenance : "heuristic_rule",
        };
        if (idx >= 0) found.models[idx] = entry;
        else found.models.push(entry);
        registry.registry_revision += 1;
        return json({ success: true, result: { registry_revision: registry.registry_revision, data: found } });
      }
    }

    const slotTestMatch = url.pathname.match(/^\/api\/ai\/slots\/([^/]+)\/test$/);
    if (slotTestMatch && req.method() === "POST") {
      const slot = decodeURIComponent(slotTestMatch[1]);
      const b = body();
      slotTestPayloads.push({ slot, body: b });
      const probeBase = {
        ok: true,
        slot,
        provider_id: b.provider_id,
        model_id: b.model_id,
        mode: "model_probe",
        protocol: "openai_compat",
        http_status: 200,
        elapsed_ms: 420,
        message: "模型可用",
        warning: null,
      };
      const slotWarnings = {
        voice_llm: "能聊天但未调工具",
        voice_asr: "能识别，但这段测试音频偏短",
        voice_vision: "思考占满了输出",
      };
      const result = slot === "draw_image"
        ? {
          ok: true,
          slot,
          provider_id: b.provider_id,
          model_id: b.model_id,
          mode: "account_only",
          protocol: "local_gateway",
          http_status: 200,
          elapsed_ms: 18,
          message: "账号检查通过，未测试具体模型",
          warning: null,
        }
        : slot === "voice_jev"
          ? {
            ...probeBase,
            protocol: "typesafe",
            elapsed_ms: 910,
            warning: "响应超过 0.75 秒，对话时可能觉得慢",
          }
          : slot === "voice_tts"
            ? {
              ...probeBase,
              elapsed_ms: 620,
              audio_data_url: "data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=",
            }
            : slotWarnings[slot]
              ? { ...probeBase, warning: slotWarnings[slot] }
              : probeBase;
      if (holdNextSlotTest) {
        holdNextSlotTest = false;
        heldSlotTestHits += 1;
        let markDone = () => {};
        heldSlotTestDone = new Promise((resolve) => {
          markDone = resolve;
        });
        try {
          await new Promise((resolve) => {
            const timer = setTimeout(() => resolve("timeout"), 12_000);
            releaseHeldSlotTest = (why) => {
              clearTimeout(timer);
              resolve(why || "release");
            };
          });
          return await json({ success: true, result });
        } catch {
          return;
        } finally {
          releaseHeldSlotTest = null;
          markDone();
        }
      }
      return json({ success: true, result });
    }

    if (url.pathname.startsWith("/api/ai/slots/")) {
      const slot = url.pathname.split("/").pop();
      const b = body();
      assert.equal(req.method(), "PUT");
      slotPutPayloads.push({ slot, body: b });
      assert.ok(["unbound", "registry_ref"].includes(b.binding.mode));
      if (b.binding.mode === "unbound") assert.deepEqual(b.binding, { mode: "unbound" });
      if (simulateNextSlotConflict) {
        simulateNextSlotConflict = false;
        registry.registry_revision += 5;
        return json({
          success: false,
          result: "配置已被其他窗口更新",
          detail: { error_code: "registry_revision_conflict", current_revision: registry.registry_revision },
        }, 409);
      }
      registry.slots[slot] = b.binding;
      registry.registry_revision += 1;
      syncDrawStatusFromSlot(slot, b.binding);
      return json({
        success: true,
        result: { registry_revision: registry.registry_revision, data: { slot, binding: b.binding } },
      });
    }

    if (url.pathname === "/api/draw/ai-settings") {
      assert.equal(req.method(), "GET");
      if (holdNextSettingsRequest) {
        holdNextSettingsRequest = false;
        settingsSlowHits += 1;
        let markDone;
        slowSettingsHandlerDone = new Promise((resolve) => {
          markDone = resolve;
        });
        try {
          await new Promise((resolve) => {
            releaseSlowSettings = resolve;
          });
          return await json({ success: true, result: drawStatus });
        } catch {
          return;
        } finally {
          markDone();
        }
      }
      return json({ success: true, result: drawStatus });
    }

    if (url.pathname === "/api/draw/ai-parse-instruction") {
      aiParseRequests += 1;
      return route.abort("blockedbyclient");
    }

    if (url.pathname === "/api/draw/ai-generate") {
      const b = body();
      aiGeneratePayloads.push(b);
      await new Promise((resolve) => {
        const timer = setTimeout(() => {
          pendingSlowRequests.delete(b.request_id);
          resolve();
        }, 4000);
        pendingSlowRequests.set(b.request_id, () => {
          clearTimeout(timer);
          pendingSlowRequests.delete(b.request_id);
          resolve();
        });
      });
      try {
        return await json({
          success: false,
          result: "已取消等待（云端已受理的异步生图可能仍计费）",
          detail: { error_code: "draw_ai_cancelled" },
        }, 409);
      } catch {
        return;
      }
    }

    if (url.pathname === "/api/draw/ai-cancel") {
      const b = body();
      aiCancelPayloads.push(b);
      pendingSlowRequests.get(b.request_id)?.();
      return json({
        success: true,
        result: { cancelled: true, status: "accepted", request_id: b.request_id },
      });
    }

    if (url.pathname === "/api/draw/ai-edit") {
      const b = body();
      aiEditPayloads.push(b);
      if (simulateNextEditSlow) {
        simulateNextEditSlow = false;
        await new Promise((resolve) => {
          const timer = setTimeout(() => {
            pendingSlowRequests.delete(b.request_id);
            resolve();
          }, 4000);
          pendingSlowRequests.set(b.request_id, () => {
            clearTimeout(timer);
            pendingSlowRequests.delete(b.request_id);
            resolve();
          });
        });
        try {
          return await json({
            success: false,
            result: "已取消等待（云端已受理的异步生图可能仍计费）",
            detail: { error_code: "draw_ai_cancelled" },
          }, 409);
        } catch {
          return;
        }
      }
      if (simulateNextEditDriftToDisabledText) {
        simulateNextEditDriftToDisabledText = false;
        drawStatus = {
          ...drawStatus,
          registry_revision: drawStatus.registry_revision + 1,
          draw_text: {
            readiness: "disabled",
            binding_mode: "registry_ref",
            provider_id: "p_1",
            reason: "服务商「本机 Magpie」已停用",
          },
        };
        return json({
          success: false,
          result: "AI 改图目标服务已变化，请重新确认",
          detail: { error_code: "draw_ai_target_changed" },
        }, 409);
      }
      if (simulateNextEditDrift) {
        simulateNextEditDrift = false;
        drawStatus = {
          ...drawStatus,
          registry_revision: drawStatus.registry_revision + 1,
          draw_edit: {
            ...drawStatus.draw_edit,
            binding_scope: {
              protocol: "dashscope",
              canonical_origin: "https://relay.example:443",
              approved_service_path_prefix: "/tenant-b",
            },
          },
        };
        return json({
          success: false,
          result: "AI 改图目标服务已变化，请重新确认",
          detail: { error_code: "draw_ai_target_changed" },
        }, 409);
      }
      return json({
        success: true,
        result: {
          preset: "line_art",
          output: { kind: "bitmap", image_data_url: PNG_8, width_px: 8, height_px: 8 },
          warnings: [],
        },
      });
    }

    if (url.pathname === "/api/draw/state") {
      if (req.method() === "GET") {
        drawStateGetHits += 1;
        return json({ success: true, result: savedDrawState });
      }
      const patch = body();
      savedDrawState = { ...savedDrawState, ...(typeof patch.scene === "string" ? { scene: patch.scene } : {}) };
      return json({ success: true, result: savedDrawState });
    }

    if (url.pathname === "/api/system/info") {
      return json({
        success: true,
        result: {
          version: "0.5.0",
          preferred_port: 9666,
          actual_port: 9666,
          can_edit_operator_settings: true,
          can_write_reference_data: true,
          machine_profiles: { targets: {} },
          mcp: {},
          voice: { mode: "builtin" },
        },
      });
    }

    if (url.pathname === "/api/ui/material-options") {
      return json({ success: true, result: { power_scale: 1000, materials: [{ name: "椴木", thicknesses: [3], surface: false }] } });
    }

    if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/v1/")) {
      return json({ success: true, result: { approvals: [], items: [], workflows: [], jobs: [] } });
    }
    if (url.origin === new URL(local).origin) return route.continue();
    return route.abort("blockedbyclient");
  });

  await page.goto(new URL("/draw", local).href, { waitUntil: "domcontentloaded" });
  await page.locator(".ob-board-stage .excalidraw canvas.interactive").waitFor({ state: "visible", timeout: 15_000 });
  for (let i = 0; i < 40 && drawStateGetHits < 1; i += 1) {
    await page.waitForTimeout(25);
  }
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));

  // ── 1) 「偏好设置 › 模型与密钥」呼出 KeyManagerDrawer + 未初始化禁用清理 + Esc 只关抽屉 + 离线前缀识别 ──
  await page.locator(".ob-side button", { hasText: "偏好设置" }).click();
  await page.locator("#settings-ai-models-section").waitFor({ state: "visible" });
  assert.doesNotMatch((await page.locator(".settings-modal").textContent()) || "", /账本/, "偏好设置不得出现「账本」黑话");
  const settingsScroll = await page.locator(".settings-modal .mat-modal-body").evaluate((el) => {
    const { scrollbarWidth, scrollbarColor } = getComputedStyle(el);
    return { scrollbarWidth, scrollbarColor, hitWidth: getComputedStyle(el, "::-webkit-scrollbar").width };
  });
  assert.equal(settingsScroll.scrollbarWidth, "auto", "WebView2 设置弹窗不得覆盖全局滚动条宽度");
  assert.equal(settingsScroll.scrollbarColor, "auto", "WebView2 设置弹窗不得覆盖全局滚动条颜色");
  assert.equal(settingsScroll.hitWidth, "10px", "设置弹窗沿用全局滚动条命中区");
  await page.locator("#settings-open-key-manager-btn").click();
  const drawer = page.locator('[data-testid="key-manager-drawer-root"]');
  await drawer.waitFor({ state: "visible" });
  assert.ok(catalogHits >= 1, "打开抽屉应拉取 GET /api/ai-providers/catalog");
  assert.doesNotMatch((await drawer.textContent()) || "", /账本|配置版本 #/, "抽屉界面严禁出现「账本」或「配置版本 #」");
  await drawer.locator("#ai-km-model-catalog").waitFor({ state: "visible" });
  const catalogStatusDeadline = Date.now() + 5_000;
  while (catalogStatusGetHits < 1 && Date.now() < catalogStatusDeadline) {
    await page.waitForTimeout(25);
  }
  assert.ok(catalogStatusGetHits >= 1, "打开抽屉应拉取 GET /api/ai/providers/model-catalog");
  assert.equal(await drawer.locator('[data-testid="ai-km-catalog-meta"]').textContent(), "模型能力目录 · 2026-12-22 · 420 个模型");
  assert.equal(await drawer.locator('[data-testid="ai-km-catalog-badge"]').textContent(), "内置快照");
  assert.match((await drawer.locator("#ai-km-model-catalog").textContent()) || "", /仅匿名拉取公开目录，不发密钥或模型名/);

  // 默认勾选「自动更新（每 24 小时）」开关，切换时发送 PUT /api/ai/providers/model-catalog/settings
  const autoSyncToggle = drawer.locator("#ai-km-catalog-auto-sync");
  const syncCatalogBtn = drawer.locator("#ai-km-catalog-sync-btn");
  assert.equal(await autoSyncToggle.isChecked(), true, "自动更新开关必须默认开启");
  assert.equal(await autoSyncToggle.isDisabled(), false);
  assert.equal(await syncCatalogBtn.isDisabled(), false);

  await autoSyncToggle.click();
  await drawer.locator('[data-testid="ai-km-catalog-feedback"]', { hasText: "已关闭自动更新" }).waitFor({ state: "visible" });
  assert.deepEqual(catalogSettingsPayloads.at(-1), { auto_sync_enabled: false });
  assert.equal(await autoSyncToggle.isChecked(), false);

  await autoSyncToggle.click();
  await drawer.locator('[data-testid="ai-km-catalog-feedback"]', { hasText: "已开启每 24 小时自动更新" }).waitFor({ state: "visible" });
  assert.deepEqual(catalogSettingsPayloads.at(-1), { auto_sync_enabled: true });
  assert.equal(await autoSyncToggle.isChecked(), true);

  // 点击「立即更新」：覆盖 not_modified（显示上次检查时间）、kept_builtin_newer 与 502 失败回退本地目录
  nextCatalogSyncMode = "not_modified";
  await syncCatalogBtn.click();
  await drawer.locator('[data-testid="ai-km-catalog-feedback"]', { hasText: "已是最新目录，无需重复下载" }).waitFor({ state: "visible" });
  assert.equal(catalogSyncHits.length, 1);
  await drawer.locator('[data-testid="ai-km-catalog-checked"]').waitFor({ state: "visible" });
  assert.match((await drawer.locator('[data-testid="ai-km-catalog-checked"]').textContent()) || "", /上次检查/);

  nextCatalogSyncMode = "kept_builtin_newer";
  await syncCatalogBtn.click();
  await drawer.locator('[data-testid="ai-km-catalog-feedback"]', { hasText: "当前内置目录已最新" }).waitFor({ state: "visible" });

  nextCatalogSyncMode = "error";
  await syncCatalogBtn.click();
  const errFeedback = drawer.locator('[data-testid="ai-km-catalog-feedback"]');
  await errFeedback.filter({ hasText: "继续沿用本地目录" }).waitFor({ state: "visible" });
  assert.equal(await errFeedback.textContent(), "更新失败：连接目录源超时，继续沿用本地目录", "后端带「更新模型目录失败：」前缀时不得出现重复失败前缀");
  assert.equal(await drawer.locator('[data-testid="ai-km-catalog-badge"]').textContent(), "内置快照");

  assert.equal(
    await drawer.locator(".ai-km-foot button", { hasText: "清理旧密钥" }).isDisabled(),
    true,
    "未初始化时不得清理旧密钥",
  );

  // 按 Escape 仅关闭抽屉，偏好设置弹窗保持打开
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "detached" });
  assert.equal(await page.locator("#settings-ai-models-section").isVisible(), true, "Esc 关闭抽屉时不得把底层偏好设置一起关掉");
  await page.locator("#settings-open-key-manager-btn").click();
  await drawer.waitFor({ state: "visible" });

  // 添加服务商：粘贴 OpenRouter Key 前缀纯离线高亮识别（确认前 0 次 AI 或外网请求）
  await drawer.locator(".ai-km-head button", { hasText: "添加服务商" }).click();
  const vendorSearch = drawer.locator('input[aria-label="搜索厂商或粘贴密钥识别"]');
  await vendorSearch.waitFor({ state: "visible" });
  const hitsBeforePasteKey = aiOutboundHits.length;
  await vendorSearch.fill("sk-or-" + "demo123456");
  await drawer.locator(".ai-inline-vcard", { hasText: "OpenRouter" }).waitFor({ state: "visible" });
  assert.match((await drawer.locator(".ai-inline-vcard", { hasText: "OpenRouter" }).textContent()) || "", /已识别密钥/);
  await page.waitForTimeout(80);
  assert.deepEqual(aiOutboundHits.slice(hitsBeforePasteKey), [], "离线前缀识别阶段必须 0 次 AI 或外网请求");

  // 点 OpenRouter 核验带入已粘贴密钥，再点返回不落盘
  await drawer.locator(".ai-inline-vcard", { hasText: "OpenRouter" }).click();
  assert.equal(await drawer.locator(".ai-inline-connect-form .ai-inline-key-input").inputValue(), "sk-or-" + "demo123456");
  await drawer.locator(".ai-inline-connect-form button", { hasText: "返回" }).click();
  await vendorSearch.fill("");

  // ── 2) 新增本机 Magpie（0 槽位自动绑定）、阿里云百炼（带 key_hint）、TypeSafe（0 自动付费测连 + 计费提示） ──
  await drawer.locator(".ai-inline-vcard", { hasText: "Magpie" }).click();
  await drawer.locator('.ai-inline-connect-form[data-connect-vendor="magpie"]').waitFor({ state: "visible" });
  await drawer.locator(".ai-inline-connect-form button", { hasText: "保存并拉取列表" }).click();
  await drawer.locator('[data-km-provider-id="p_1"]').waitFor({ state: "visible" });
  assert.equal(createProviderPayloads[0].vendor_id, "magpie");
  assert.equal(createProviderPayloads[0].region_id, "loopback");
  assert.equal(createProviderPayloads[0].gateway_preset, "magpie");
  assert.deepEqual(registry.slots.draw_image, { mode: "unbound" }, "新增服务商绝不得自动绑定槽位");

  // 新增阿里云百炼
  await drawer.locator(".ai-km-head button", { hasText: "添加服务商" }).click();
  await drawer.locator(".ai-inline-vcard", { hasText: "阿里云百炼" }).click();
  const dashForm = drawer.locator('.ai-inline-connect-form[data-connect-vendor="dashscope"]');
  await dashForm.locator(".ai-inline-key-input").fill("sk-ba" + "ilian9a8b");
  await dashForm.locator("button", { hasText: "保存并拉取列表" }).click();
  await drawer.locator('[data-km-provider-id="p_2"]').waitFor({ state: "visible" });
  const p2Card = drawer.locator('[data-km-provider-id="p_2"]');
  assert.match((await p2Card.textContent()) || "", /sk-ba••••9a8b/, "服务商卡片必须展示脱敏 key_hint");
  assert.doesNotMatch((await p2Card.textContent()) || "", /ilian9a8b/, "界面绝不得回显明文密钥");

  // 新增 TypeSafe：首次免费刷新失败时明确显示内置预设，手动刷新可恢复、0 自动账号检查，检查按钮不再提示付费
  const testHitsBeforeTypeSafe = testProviderPayloads.length;
  await drawer.locator(".ai-km-head button", { hasText: "添加服务商" }).click();
  await drawer.locator(".ai-inline-vcard", { hasText: "TypeSafe" }).click();
  const tsForm = drawer.locator('.ai-inline-connect-form[data-connect-vendor="typesafe"]');
  await tsForm.locator(".ai-inline-key-input").fill("ts-live-demo-1234");
  await tsForm.locator("button", { hasText: "保存并拉取列表" }).click();
  const tsCard = drawer.locator('[data-km-provider-id="p_3"]');
  await tsCard.waitFor({ state: "visible" });
  await drawer.locator('[role="status"]', { hasText: "已回退到 5 个内置预设模型" }).waitFor({ state: "visible" });
  assert.equal(typesafeRefreshes, 1);
  for (const id of ["jev-latest", "jev-preview", "jev-1.16.0", "jev-1.14.0", "jev-1.13.0"]) {
    assert.ok((await tsCard.textContent()).includes(id), `应展示 ${id}`);
  }
  const tsRefresh = tsCard.getByRole("button", { name: "刷新列表", exact: true });
  assert.equal(await tsRefresh.getAttribute("title"), "仅发 1 次免费只读请求获取模型列表");
  typesafeFallback = false;
  await tsRefresh.click();
  await drawer.locator('[role="status"]', { hasText: "已刷新 1 个模型" }).waitFor({ state: "visible" });
  assert.equal(typesafeRefreshes, 2);
  assert.equal(testProviderPayloads.length, testHitsBeforeTypeSafe, "新增 TypeSafe 绝不得自动触发账号检查");
  const tsCheckBtn = drawer.locator('[data-km-provider-id="p_3"] button', { hasText: "检查账号" });
  assert.equal(
    await tsCheckBtn.getAttribute("title"),
    "仅发 1 次免费只读请求检查账号与密钥，不测试具体模型",
    "TypeSafe 检查账号必须是免费只读，不得再提示付费决策",
  );
  assert.doesNotMatch((await tsCard.textContent()) || "", /最小决策|可能产生极少量费用/);
  await tsCheckBtn.click();
  await tsCard.locator('[role="status"]', { hasText: "账号检查通过，未测试具体模型（320 ms）" }).waitFor({ state: "visible" });
  manualAccountChecks += 1;
  assert.deepEqual(testProviderPayloads.at(-1), { provider_id: "p_3" });
  assert.equal(testProviderPayloads.length, testHitsBeforeTypeSafe + manualAccountChecks);

  // ── 3) 原地一行换密钥（跨厂商拦截 + key_hint 刷新）+ 409 版本冲突 + 抽屉手填模型与清理旧密钥二次确认 ──
  await p2Card.locator("button", { hasText: "替换密钥" }).click();
  await p2Card.locator(".ai-inline-key-input").fill("AIzaSy" + "DemoCrossVendor123");
  assert.equal(
    await p2Card.locator("button", { hasText: "保存新密钥" }).isDisabled(),
    true,
    "跨厂商密钥前缀必须被离线拦截",
  );
  await p2Card.locator(".ai-inline-key-input").fill("sk-ne" + "wkey7c6d");
  await p2Card.locator("button", { hasText: "保存新密钥" }).click();
  await p2Card.locator("text=sk-ne••••7c6d").waitFor({ state: "visible" });
  assert.equal(updateProviderPayloads[0].body.key_action.action, "set");

  // 409 乐观并发冲突：后台 revision +3 → 切换启停触发 409 自动刷新最新状态并允许二次点击成功
  registry.registry_revision += 3;
  const bumpedRev = registry.registry_revision;
  await p2Card.locator('[role="switch"]').click();
  await drawer.locator('[role="alert"]', { hasText: "配置已在其他位置更新" }).waitFor({ state: "visible" });
  await p2Card.locator('[role="switch"]').click();
  await drawer.locator('[role="status"]', { hasText: "已停用" }).waitFor({ state: "visible" });
  assert.equal(updateProviderPayloads.at(-1).body.expected_registry_revision, bumpedRev);
  // 重新启用百炼供后续备用测试使用
  await p2Card.locator('[role="switch"]').click();
  await drawer.locator('[role="status"]', { hasText: "已启用" }).waitFor({ state: "visible" });

  // 展开 Magpie 查看模型 → 手工添加模型校验严格 UpsertProviderModelInput
  const p1Card = drawer.locator('[data-km-provider-id="p_1"]');
  await p1Card.locator("button", { hasText: "查看模型 / 改能力" }).click();
  await p1Card.locator(".ai-inline-manual-row input").fill("qwen2.5-custom");
  await p1Card.locator(".ai-inline-manual-row button", { hasText: "添加" }).click();
  await p1Card.locator('[data-km-model-id="qwen2.5-custom"]').waitFor({ state: "visible" });
  assert.equal(upsertModelPayloads.length, 1);
  assert.deepEqual(upsertModelPayloads[0].body.capability_overrides, ["chat"]);
  assert.equal("detected_capabilities" in upsertModelPayloads[0].body, false);

  // 清理旧密钥：必须走 showConfirm 二次确认；取消 0 请求；确认仅发 expected_registry_revision
  const cleanupRev = registry.registry_revision;
  await drawer.locator(".ai-km-foot button", { hasText: "清理旧密钥" }).click();
  const cleanupDialog = page.locator('[data-testid="app-dialog"]');
  await cleanupDialog.waitFor({ state: "visible" });
  assert.match((await cleanupDialog.textContent()) || "", /画板、Jev 与语音/);
  assert.equal(cleanupPayloads.length, 0);
  await cleanupDialog.locator("button", { hasText: "取消" }).click();
  await cleanupDialog.waitFor({ state: "detached" });
  assert.equal(cleanupPayloads.length, 0, "取消清理不得发起请求");

  await drawer.locator(".ai-km-foot button", { hasText: "清理旧密钥" }).click();
  await cleanupDialog.waitFor({ state: "visible" });
  await cleanupDialog.locator("button", { hasText: "清理旧密钥" }).click();
  await drawer.locator('[role="status"]', { hasText: "已清理 3 项旧密钥" }).waitFor({ state: "visible" });
  assert.deepEqual(cleanupPayloads, [{ expected_registry_revision: cleanupRev }]);
  assert.equal(registry.providers[1].has_key, true, "清理旧密钥不得影响当前服务商密钥");

  // 关闭抽屉，核对偏好设置中的汇总已即时更新，再关偏好设置
  await drawer.locator('button[aria-label="关闭抽屉"]').click();
  await drawer.waitFor({ state: "detached" });
  assert.match((await page.locator("#settings-ai-models-summary").textContent()) || "", /已接入 3 家服务商/);
  await page.locator(".settings-modal .mat-modal-close").click();
  await page.locator(".settings-modal").waitFor({ state: "detached" });

  // ── 4) 画板「AI 生图」顶部紧凑模型条 + 原地选型：能力真筛选、未标注一键补标、8 项能力实时同步、409 冲突、出图方言、取消生图 ──
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-ai-tab-settings, #draw-ai-tab-registry").count(), 0, "旧多余页签已彻底移除");
  const imgCfg = page.locator('#draw-ai-inline-config [data-slot-configurator="draw_image"]');
  await imgCfg.waitFor({ state: "visible" });

  // 默认首家可用服务商 Magpie 已激活并展开：验证能力真筛选（主列表仅有 flux-local，qwen2.5-local/qwen2.5-custom 归入隐藏区，mystery-unlabeled 归入未标注区）及单出品方无组头
  await imgCfg.locator(".ai-inline-pill.is-on", { hasText: "Magpie" }).waitFor({ state: "visible" });
  assert.equal(await imgCfg.getAttribute("data-picker-collapsed"), "false", "首次进入应默认展开模型区");
  await imgCfg.locator('[data-model-id="flux-local"]').waitFor({ state: "visible" });
  assert.equal(await imgCfg.locator(".ai-inline-maker-group.is-single-maker").count(), 1, "单出品方应直接展示模型");
  assert.equal(await imgCfg.locator("[data-maker-group-toggle]").count(), 0, "单出品方不得显示折叠组头");
  assert.equal(await imgCfg.locator("[data-maker-batch-toggle]").count(), 0, "单出品方不得显示全收/全展按钮");
  assert.equal(await imgCfg.locator('[data-model-id="qwen2.5-local"]').count(), 0, "纯对话模型不应出现在生图主列表");
  await imgCfg.locator(".ai-inline-fold", { hasText: "已隐藏" }).waitFor({ state: "visible" });

  // 展开未标注折叠区 → 一键「标为能做生图」→ 立即升入主列表并可点选
  await imgCfg.locator(".ai-inline-fold", { hasText: "还有 1 个没标能力" }).click();
  await imgCfg.locator('[data-model-id="mystery-unlabeled"] button', { hasText: "标为能做生图" }).click();
  await imgCfg.locator('[role="status"]', { hasText: "已将 mystery-unlabeled 标为能做「生图」" }).waitFor({ state: "visible" });
  assert.equal(await imgCfg.locator(".ai-inline-fold", { hasText: "没标能力" }).count(), 0);
  await imgCfg.locator('[data-model-id="mystery-unlabeled"]').waitFor({ state: "visible" });

  // 先选后确认 + Esc 取消草稿不关外层弹窗 + 409 冲突刷新保留待确认选择不自动重试 + 确认只发 1 次 PUT 并自动收起 + 外层收起/换模型展开
  const slotPutsBeforeImg = slotPutPayloads.length;
  await imgCfg.locator('[data-model-id="flux-local"] .ai-inline-model-pick').click();
  await imgCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, slotPutsBeforeImg, "点选模型不得发送 PUT 请求");
  await page.keyboard.press("Escape");
  assert.equal(await imgCfg.getAttribute("data-slot-dirty"), "false", "Esc 应清空待确认模型草稿");
  assert.equal(await page.locator("#draw-ai-modal").isVisible(), true, "待确认草稿态按 Esc 不得关闭外层画板生图弹窗");

  simulateNextSlotConflict = true;
  await imgCfg.locator('[data-model-id="flux-local"] .ai-inline-model-pick').click();
  await imgCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, slotPutsBeforeImg, "重新点选模型仍不得发送 PUT 请求");
  await imgCfg.locator('[data-confirm-model-btn="true"]').click();
  await imgCfg.locator('[role="alert"]', { hasText: "配置已在其他位置更新" }).waitFor({ state: "visible" });
  await page.waitForTimeout(80);
  assert.equal(slotPutPayloads.length, slotPutsBeforeImg + 1, "409 冲突刷新后绝不得自动重发 PUT 请求");
  assert.equal(await imgCfg.getAttribute("data-picker-collapsed"), "false", "409 失败时模型区不得收起");
  assert.equal(await imgCfg.locator('[data-anchor-state="pending"]').count(), 1, "409 刷新后必须保留贴底条待确认状态");
  assert.equal(await imgCfg.locator('[data-model-id="flux-local"][data-model-state="pending"]').count(), 1, "409 刷新后必须保留原模型待确认高亮");

  assert.equal((await imgCfg.locator('[data-confirm-model-btn="true"]').innerText()).trim(), "使用这个模型");
  await imgCfg.locator('[data-confirm-model-btn="true"]').click();
  await page.locator('#draw-ai-channel-draw_image[data-channel-ready="true"]').waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, slotPutsBeforeImg + 2, "点击「使用这个模型」必须只发 1 次 PUT 请求");
  assert.equal(await imgCfg.getAttribute("data-picker-collapsed"), "true", "无警告确认成功后外层服务商模型区应自动收起");
  assert.equal(await imgCfg.locator(".ai-inline-model-list").count(), 0);

  // 收起后底部栏不在，贴底锚点条的「检查账号」仍对准已绑定模型，且 0 次出图
  const genBeforeImgCheck = aiGeneratePayloads.length;
  const editBeforeImgCheck = aiEditPayloads.length;
  const putsBeforeImgCheck = slotPutPayloads.length;
  const slotTestsBeforeImg = slotTestPayloads.length;
  assert.equal(await imgCfg.locator(".ai-inline-bottom-bar").count(), 0, "收起后不得再从底部栏测连");
  const imgCheckBtn = imgCfg.locator('[data-anchor-bar="draw_image"] [data-slot-test-btn="true"]');
  await imgCheckBtn.waitFor({ state: "visible" });
  assert.match((await imgCheckBtn.textContent()) || "", /检查账号/);
  assert.equal(await imgCheckBtn.getAttribute("title"), "免费检查账号与列表，不自动生成测试图（避免产生费用）");
  assert.equal(await imgCheckBtn.getAttribute("data-test-provider-id"), "p_1");
  assert.equal(await imgCheckBtn.getAttribute("data-test-model-id"), "flux-local");
  assert.equal(await imgCheckBtn.getAttribute("data-test-for-edit"), "false");
  await imgCheckBtn.click();
  await imgCfg.locator('[data-slot-test-result="ok"]', { hasText: "账号检查通过，未测试具体模型（18 ms）" }).waitFor({ state: "visible" });
  assert.equal(slotTestPayloads.length, slotTestsBeforeImg + 1);
  assert.deepEqual(slotTestPayloads.at(-1), {
    slot: "draw_image",
    body: { provider_id: "p_1", model_id: "flux-local", for_edit: false },
  });
  assert.equal(aiGeneratePayloads.length, genBeforeImgCheck, "检查账号不得发出生图请求");
  assert.equal(aiEditPayloads.length, editBeforeImgCheck, "检查账号不得发出改图请求");
  assert.equal(slotPutPayloads.length, putsBeforeImgCheck, "检查账号不得改绑定");

  // 点击贴底条「换模型」展开外层模型区；再次点击当前已选服务商胶囊可收起/展开
  await imgCfg.locator('[data-toggle-picker-btn="true"]').click();
  assert.equal(await imgCfg.getAttribute("data-picker-collapsed"), "false");
  await imgCfg.locator('[data-model-id="flux-local"][data-model-state="active"]').waitFor({ state: "visible" });
  await imgCfg.locator(".ai-inline-pill.is-on", { hasText: "Magpie" }).click();
  assert.equal(await imgCfg.getAttribute("data-picker-collapsed"), "true", "再次点击已激活服务商胶囊应收起模型区");
  await imgCfg.locator(".ai-inline-pill.is-on", { hasText: "Magpie" }).click();
  assert.equal(await imgCfg.getAttribute("data-picker-collapsed"), "false", "收起态点击服务商胶囊应重新展开模型区");

  // 原地改 8 项能力实时同步且不静默解绑：点「改能力」→ 核对 8 个能力芯片 → 取消「生图」后置顶标黄提醒而不解绑 → 再勾回「生图」
  await imgCfg.locator('[data-model-id="flux-local"] button', { hasText: "改能力" }).click();
  assert.equal(await imgCfg.locator('[data-model-id="flux-local"] .ai-inline-cap-toggle').count(), 8, "必须提供全部 8 项能力标签");
  await imgCfg.locator('[data-model-id="flux-local"] .ai-inline-cap-toggle', { hasText: "生图" }).click();
  await imgCfg.locator(".ai-inline-pinned-warn").waitFor({ state: "visible" });
  assert.equal(registry.slots.draw_image.mode, "registry_ref", "改能力后绝不得静默解绑正在使用的模型");
  await imgCfg.locator('.ai-inline-pinned-warn [data-model-id="flux-local"] .ai-inline-cap-toggle', { hasText: "生图" }).click();
  await imgCfg.locator(".ai-inline-pinned-warn").waitFor({ state: "detached" });

  // 高级出图方式持久化到 extras.image_dialect
  await imgCfg.locator(".ai-inline-advanced > summary").click();
  await imgCfg.locator('select[aria-label="出图方式"]').selectOption("chat_multimodal");
  await imgCfg.locator('[role="status"]', { hasText: "已更新出图方式" }).waitFor({ state: "visible" });
  assert.equal(registry.slots.draw_image?.extras?.image_dialect, "chat_multimodal");
  assert.equal(await imgCfg.locator('select[aria-label="单层备用大模型"]').count(), 0, "draw_image 不应提供单层备用控件");

  // 改图模式：跟生图同模型时仍传生图模型，且 for_edit=true，0 次出图
  await page.locator("#draw-ai-channel-draw_edit").click();
  const editCfg = page.locator('#draw-ai-inline-config [data-slot-configurator="draw_image"]');
  const editCheckBtn = editCfg.locator('[data-slot-test-btn="true"]');
  await editCheckBtn.waitFor({ state: "visible" });
  assert.match((await editCheckBtn.textContent()) || "", /检查账号/);
  assert.equal(await editCheckBtn.getAttribute("data-test-for-edit"), "true");
  assert.equal(await editCheckBtn.getAttribute("data-test-model-id"), "flux-local", "跟生图同模型时检查改图账号仍传生图模型");
  const genBeforeEditCheck = aiGeneratePayloads.length;
  const aiEditBeforeEditCheck = aiEditPayloads.length;
  const putsBeforeEditCheck = slotPutPayloads.length;
  await editCheckBtn.click();
  await editCfg.locator('[data-slot-test-result="ok"]', { hasText: "账号检查通过，未测试具体模型（18 ms）" }).waitFor({ state: "visible" });
  assert.deepEqual(slotTestPayloads.at(-1), {
    slot: "draw_image",
    body: { provider_id: "p_1", model_id: "flux-local", for_edit: true },
  });
  assert.equal(aiGeneratePayloads.length, genBeforeEditCheck, "改图检查账号不得发出生图请求");
  assert.equal(aiEditPayloads.length, aiEditBeforeEditCheck, "改图检查账号不得发出改图请求");
  assert.equal(slotPutPayloads.length, putsBeforeEditCheck, "改图检查账号不得改绑定");

  // ── 5) draw_text 本地→云端单层备用出网确认 + 跨服务商浏览保留双锚点 + 手填模型走统一确认流不丢备用 + 取消生图携带同一 request_id ──
  await page.locator("#draw-ai-channel-draw_text").click();
  const txtCfg = page.locator('#draw-ai-inline-config [data-slot-configurator="draw_text"]');
  await txtCfg.waitFor({ state: "visible" });
  await txtCfg.locator(".ai-inline-pill.is-on", { hasText: "Magpie" }).waitFor({ state: "visible" });

  // R2-1：模拟 macOS WebKit 点击按钮不获焦，在 React 处理点选前让焦点落回 body。
  const slotPutsBeforeTxt = slotPutPayloads.length;
  const textModelPick = txtCfg.locator('[data-model-id="qwen2.5-local"] .ai-inline-model-pick');
  await textModelPick.evaluate((button) => {
    button.addEventListener("click", () => document.activeElement?.blur(), { once: true });
  });
  await textModelPick.click();
  const pendingBar = txtCfg.locator('[data-anchor-state="pending"]');
  await pendingBar.waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, slotPutsBeforeTxt, "draw_text 点选模型不得发 PUT");
  assert.equal(await txtCfg.evaluate((root) => document.activeElement === root), true, "按钮未获焦时应由配置器根节点接收快捷键");
  await page.keyboard.press("Enter");
  assert.equal(slotPutPayloads.length, slotPutsBeforeTxt, "单按 Enter 不得确认模型");

  await page.evaluate(() => document.activeElement?.blur());
  assert.equal(await page.evaluate(() => document.activeElement === document.body), true);
  await page.keyboard.press("ControlOrMeta+Enter");
  assert.equal(await txtCfg.getAttribute("data-slot-dirty"), "true");
  assert.equal(slotPutPayloads.length, slotPutsBeforeTxt, "焦点在配置器外时不得确认模型");
  await pendingBar.click({ position: { x: 6, y: 6 } });
  assert.equal(await txtCfg.evaluate((root) => document.activeElement === root), true, "点回确认条空白处应恢复配置器焦点");
  await page.keyboard.press("ControlOrMeta+Enter");
  await page.locator('#draw-ai-channel-draw_text[data-channel-ready="true"]').waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, slotPutsBeforeTxt + 1, "⌘/Ctrl+Enter 使用这个模型应仅发 1 次 PUT");
  assert.equal(registry.slots.draw_text?.model_id, "qwen2.5-local");

  const fbSelect = txtCfg.locator('select[aria-label="单层备用大模型"]');
  await fbSelect.selectOption("p_2|qwen-plus");
  const egressDialog = page.locator('[data-testid="app-dialog"]');
  await egressDialog.waitFor({ state: "visible" });
  assert.match((await egressDialog.textContent()) || "", /云端备用模型/);
  await egressDialog.locator("button", { hasText: "取消" }).click();
  await egressDialog.waitFor({ state: "detached" });
  assert.equal(registry.slots.draw_text?.fallback, undefined, "未确认本机切云端出网时绝不得写入备用");

  await fbSelect.selectOption("p_2|qwen-plus");
  await egressDialog.waitFor({ state: "visible" });
  await egressDialog.locator("button", { hasText: "同意并启用" }).click();
  await txtCfg.locator('[role="status"]', { hasText: "已设备用模型" }).waitFor({ state: "visible" });
  assert.equal(registry.slots.draw_text?.fallback?.provider_id, "p_2");
  assert.equal(registry.slots.draw_text?.fallback?.model_id, "qwen-plus");
  assert.equal(registry.slots.draw_text?.fallback?.cloud_egress_confirmed, true);

  // 用例 3 & 4：切到直连单出品方「阿里云百炼」无组头直见模型，点选 qwen-plus 为待确认后切回 Magpie 再切回百炼，原在用与待确认均可见不丢失
  const slotPutsBeforeBrowse = slotPutPayloads.length;
  await txtCfg.locator(".ai-inline-pill", { hasText: "阿里云百炼" }).click();
  await txtCfg.locator('[data-single-maker="Qwen"] [data-model-id="qwen-plus"]').waitFor({ state: "visible" });
  assert.equal(await txtCfg.locator("[data-maker-group-toggle]").count(), 0, "直连百炼单出品方不得渲染组头");
  await txtCfg.locator('[data-model-id="qwen-plus"] .ai-inline-model-pick').click();
  await txtCfg.locator('[data-model-id="qwen-plus"][data-model-state="pending"]').waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, slotPutsBeforeBrowse, "待确认选型期间 0 次 PUT");
  assert.match((await txtCfg.locator('[data-anchor-bar="draw_text"]').textContent()) || "", /将换成 阿里云百炼 DashScope · qwen-plus/);
  assert.match((await txtCfg.locator('[data-anchor-bar="draw_text"]').textContent()) || "", /当前：Magpie（本机聚合网关） · qwen2\.5-local/);
  assert.match((await txtCfg.locator('[data-anchor-warnings="true"]').textContent()) || "", /原备用设置/, "主模型与原备用重合时贴底条提前预告");

  // 待确认态「测试这个模型」携带待确认的新模型，不发 PUT；只浏览别家不清结果；换成另一个模型立即清空
  const putsBeforeProbe = slotPutPayloads.length;
  const slotTestsBeforeProbe = slotTestPayloads.length;
  const probeBtn = txtCfg.locator('[data-slot-test-btn="true"]');
  await probeBtn.waitFor({ state: "visible" });
  assert.match((await probeBtn.textContent()) || "", /测试这个模型/);
  assert.equal(await probeBtn.getAttribute("title"), "手动发 1 次最小推理验证当前模型（可能产生极少量费用），只测这一个，不保存");
  assert.equal(await probeBtn.getAttribute("data-test-provider-id"), "p_2");
  assert.equal(await probeBtn.getAttribute("data-test-model-id"), "qwen-plus");
  await probeBtn.click();
  await txtCfg.locator('[data-slot-test-result="ok"]', { hasText: "模型可用（420 ms）" }).waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, putsBeforeProbe, "测试这个模型不得保存绑定");
  assert.equal(slotTestPayloads.length, slotTestsBeforeProbe + 1);
  assert.deepEqual(slotTestPayloads.at(-1), {
    slot: "draw_text",
    body: { provider_id: "p_2", model_id: "qwen-plus" },
  });
  assert.equal(testProviderPayloads.length, testHitsBeforeTypeSafe + manualAccountChecks, "槽位真推理不得走服务商账号检查");

  await txtCfg.locator(".ai-inline-pill", { hasText: "Magpie" }).click();
  await page.waitForTimeout(80);
  assert.equal(await txtCfg.locator('[data-slot-test-btn="true"]').getAttribute("data-test-model-id"), "qwen-plus", "浏览别家时仍测待确认模型");
  assert.equal(await txtCfg.locator('[data-slot-test-result="ok"]').count(), 1, "只换浏览对象不得清掉测试结果");

  // m3：原地换掉待确认服务商的密钥后，旧的「可用」结果必须马上消失，测试目标仍是该模型
  await txtCfg.locator(".ai-inline-pill", { hasText: "阿里云百炼" }).click();
  assert.equal(await txtCfg.locator('[data-slot-test-result="ok"]').count(), 1, "切回待确认服务商不得丢掉刚测出的结果");
  await txtCfg.locator('[data-keybar-provider="p_2"] button', { hasText: "替换密钥" }).click();
  await txtCfg.locator('[data-keybar-provider="p_2"] .ai-inline-key-input').fill("sk-ab" + "cslot9z8y");
  await txtCfg.locator('[data-keybar-provider="p_2"] button', { hasText: "保存新密钥" }).click();
  await txtCfg.locator('[data-slot-test-result]').waitFor({ state: "detached" });
  assert.equal(
    await txtCfg.locator('[data-slot-test-btn="true"]').getAttribute("data-test-model-id"),
    "qwen-plus",
    "换密钥后测试目标仍是待确认模型",
  );
  await txtCfg.locator(".ai-inline-pill", { hasText: "Magpie" }).click();
  await txtCfg.locator('[data-model-id="qwen2.5-custom"] .ai-inline-model-pick').click();
  await txtCfg.locator('[data-model-id="qwen2.5-custom"][data-model-state="pending"]').waitFor({ state: "visible" });
  await txtCfg.locator('[data-slot-test-result]').waitFor({ state: "detached" });
  assert.equal(await txtCfg.locator('[data-slot-test-btn="true"]').getAttribute("data-test-model-id"), "qwen2.5-custom");
  assert.equal(slotPutPayloads.length, putsBeforeProbe, "换待确认模型仍不得发 PUT");

  await txtCfg.locator(".ai-inline-pill", { hasText: "阿里云百炼" }).click();
  await txtCfg.locator('[data-model-id="qwen-plus"] .ai-inline-model-pick').click();
  await txtCfg.locator('[data-model-id="qwen-plus"][data-model-state="pending"]').waitFor({ state: "visible" });

  await txtCfg.locator(".ai-inline-pill", { hasText: "Magpie" }).click();
  await txtCfg.locator('[data-model-id="qwen2.5-local"][data-model-state="active"]').waitFor({ state: "visible" });
  assert.match((await txtCfg.locator('[data-model-id="qwen2.5-local"]').textContent()) || "", /正在用/, "切回原服务商浏览时原在用模型标记不丢");
  assert.equal(await txtCfg.locator(".ai-inline-pill.has-pending", { hasText: "阿里云百炼" }).count(), 1, "待确认服务商胶囊保留待确认指示点");
  assert.match((await txtCfg.locator('[data-anchor-bar="draw_text"]').textContent()) || "", /将换成 阿里云百炼 DashScope · qwen-plus/, "切换服务商浏览绝不丢失待确认草稿");

  await txtCfg.locator(".ai-inline-pill", { hasText: "阿里云百炼" }).click();
  await txtCfg.locator('[data-model-id="qwen-plus"][data-model-state="pending"]').waitFor({ state: "visible" });

  // Minor #1 回归：存在待确认草稿时点开「更多厂商」面板，贴底当前模型确认条仍保持常驻可见
  await txtCfg.locator(".ai-inline-pill.is-more").click();
  await txtCfg.locator(".ai-inline-vendor-picker").waitFor({ state: "visible" });
  await txtCfg.locator('[data-anchor-bar="draw_text"][data-anchor-state="pending"]').waitFor({ state: "visible" });
  assert.equal(await txtCfg.locator('[data-confirm-model-btn="true"]').isVisible(), true, "打开更多厂商面板时待确认条不得消失");
  await txtCfg.locator(".ai-inline-pill.is-more").click();
  await txtCfg.locator(".ai-inline-vendor-picker").waitFor({ state: "detached" });

  // M2 回归（密钥框焦点隔离）：焦点在原地替换密钥输入框时按 ⌘/Ctrl+Enter 绝不误提交待确认模型（0 PUT），按 Esc 仅退出密钥编辑不丢模型草稿
  await txtCfg.locator('[data-keybar-provider="p_2"] button', { hasText: "替换密钥" }).click();
  const keyInput = txtCfg.locator('[data-keybar-provider="p_2"] .ai-inline-key-input');
  await keyInput.waitFor({ state: "visible" });
  await keyInput.focus();
  await page.keyboard.press("ControlOrMeta+Enter");
  await page.waitForTimeout(60);
  assert.equal(slotPutPayloads.length, slotPutsBeforeBrowse, "M2: 焦点在密钥输入框按 ⌘/Ctrl+Enter 不得误确认模型");
  assert.equal(await txtCfg.getAttribute("data-slot-dirty"), "true");
  await page.keyboard.press("Escape");
  assert.equal(await keyInput.count(), 0, "密钥框内按 Esc 应先收起密钥输入");
  assert.equal(await txtCfg.getAttribute("data-slot-dirty"), "true", "密钥框内按 Esc 不得顺带清掉模型待确认草稿");

  await txtCfg.locator('[data-cancel-model-btn="true"]').click();
  assert.equal(await txtCfg.getAttribute("data-slot-dirty"), "false");
  assert.equal(slotPutPayloads.length, slotPutsBeforeBrowse, "取消待确认草稿 0 次 PUT");

  const isSlotTestUrl = (urlStr) => {
    try {
      return /\/api\/ai\/slots\/[^/]+\/test$/.test(new URL(urlStr).pathname);
    } catch {
      return false;
    }
  };
  const beginHeldSlotTest = async (click) => {
    const hitsBefore = heldSlotTestHits;
    const settled = Promise.any([
      page.waitForResponse((res) => isSlotTestUrl(res.url()), { timeout: 8_000 }),
      page.waitForEvent("requestfailed", { predicate: (req) => isSlotTestUrl(req.url()), timeout: 8_000 }),
    ]);
    // async 函数若直接 return 这个 Promise，会在返回前把它等完。请求还挂着时既没有响应也没有失败，8 秒就超时。
    // 包成对象交回去，等调用方点停止或换模型之后再 await。多挂的 catch 只防止中途断言失败时变成未处理拒绝。
    settled.catch(() => {});
    holdNextSlotTest = true;
    await click();
    const deadline = Date.now() + 3_000;
    while (heldSlotTestHits <= hitsBefore && Date.now() < deadline) {
      await page.waitForTimeout(20);
    }
    assert.equal(heldSlotTestHits, hitsBefore + 1, "挂起的槽位测试请求应已进入路由");
    return { settled };
  };
  const finishHeldSlotTest = async (settled) => {
    let outcome;
    try {
      outcome = await settled;
    } finally {
      releaseHeldSlotTest?.("release");
      holdNextSlotTest = false;
      if (heldSlotTestDone) {
        const done = heldSlotTestDone;
        heldSlotTestDone = null;
        await done;
      }
    }
    return outcome;
  };
  const assertSlotTestAborted = (outcome, label) => {
    assert.equal(typeof outcome?.failure, "function", `${label}应中止挂起请求，而不是正常返回`);
    assert.match(outcome.failure()?.errorText || "", /ABORTED|aborted/i, label);
  };

  // m2：测试进行中不锁点选、确认、取消和换厂商；换模型或停止都会中止旧请求，且不把旧结果写到新模型
  await txtCfg.locator(".ai-inline-pill", { hasText: "Magpie" }).click();
  await txtCfg.locator('[data-model-id="qwen2.5-local"][data-model-state="active"]').waitFor({ state: "visible" });
  const putsBeforeAbort = slotPutPayloads.length;
  const { settled: switchSettled } = await beginHeldSlotTest(() => txtCfg.locator('[data-slot-test-btn="true"]').click());
  await txtCfg.locator('[data-slot-test-running="true"]', { hasText: "停止测试" }).waitFor({ state: "visible" });
  const customPick = txtCfg.locator('[data-model-id="qwen2.5-custom"] .ai-inline-model-pick');
  assert.equal(await customPick.isDisabled(), false, "测试进行中仍可点选其他模型");
  assert.equal(
    await txtCfg.locator(".ai-inline-pill", { hasText: "阿里云百炼" }).isDisabled(),
    false,
    "测试进行中仍可换厂商",
  );
  await customPick.click();
  await txtCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
  assert.equal(await txtCfg.locator('[data-confirm-model-btn="true"]').isDisabled(), false, "测试进行中仍可点确认");
  assert.equal(await txtCfg.locator('[data-cancel-model-btn="true"]').isDisabled(), false, "测试进行中仍可取消");
  assertSlotTestAborted(await finishHeldSlotTest(switchSettled), "切换待确认模型");
  assert.equal(await txtCfg.locator('[data-slot-test-result]').count(), 0, "旧测试结果不得写到新模型上");
  assert.doesNotMatch(
    (await txtCfg.locator('[data-anchor-bar="draw_text"]').textContent()) || "",
    /网络连接失败|模型可用/,
  );
  assert.equal(await txtCfg.locator('[data-slot-test-btn="true"]').getAttribute("data-test-model-id"), "qwen2.5-custom");
  assert.equal(slotPutPayloads.length, putsBeforeAbort, "切换模型中止测试不得发 PUT");

  const { settled: stopSettled } = await beginHeldSlotTest(() => txtCfg.locator('[data-slot-test-btn="true"]').click());
  const stopBtn = txtCfg.locator('[data-slot-test-running="true"]', { hasText: "停止测试" });
  await stopBtn.waitFor({ state: "visible" });
  assert.equal(await txtCfg.locator('[data-confirm-model-btn="true"]').isDisabled(), false, "停止前确认按钮仍可点");
  await stopBtn.click();
  assertSlotTestAborted(await finishHeldSlotTest(stopSettled), "点击停止测试");
  await txtCfg.locator('[data-slot-test-result="warn"]', { hasText: "已停止测试" }).waitFor({ state: "visible" });
  assert.doesNotMatch((await txtCfg.locator('[data-anchor-bar="draw_text"]').textContent()) || "", /网络连接失败/);
  assert.equal(await txtCfg.locator('[data-confirm-model-btn="true"]').isDisabled(), false);
  await txtCfg.locator('[data-cancel-model-btn="true"]').click();
  assert.equal(await txtCfg.getAttribute("data-slot-dirty"), "false");
  assert.equal(slotPutPayloads.length, putsBeforeAbort, "停止测试不得改绑定");

  // m3：待确认服务商停用后，测试按钮仍指向该模型并禁用，绝不改去测正在用的旧模型
  await txtCfg.locator(".ai-inline-pill", { hasText: "阿里云百炼" }).click();
  await txtCfg.locator('[data-model-id="qwen-plus"] .ai-inline-model-pick').click();
  await txtCfg.locator('[data-model-id="qwen-plus"][data-model-state="pending"]').waitFor({ state: "visible" });
  const dashscope = registry.providers.find((p) => p.id === "p_2");
  assert.ok(dashscope, "缺少阿里云百炼服务商");
  dashscope.enabled = false;
  await txtCfg.locator("button", { hasText: "刷新列表" }).click();
  const blockedBtn = txtCfg.locator('[data-slot-test-blocked="true"]');
  await blockedBtn.waitFor({ state: "visible" });
  assert.equal(await blockedBtn.isDisabled(), true);
  assert.equal(await blockedBtn.getAttribute("data-test-provider-id"), "p_2");
  assert.equal(await blockedBtn.getAttribute("data-test-model-id"), "qwen-plus");
  assert.match(await blockedBtn.getAttribute("title") || "", /已停用/);
  const disabledAnchor = (await txtCfg.locator('[data-anchor-bar="draw_text"]').textContent()) || "";
  assert.match(disabledAnchor, /将换成/);
  assert.match(disabledAnchor, /qwen-plus/);
  assert.equal(await blockedBtn.getAttribute("data-test-model-id"), "qwen-plus", "停用后不得改去测正在用的旧模型");
  // 先保持停用：百炼仍不在胶囊里，手填会落在正在用的 Magpie 上。提前改回启用会在添加模型的拉取里把界面切回百炼，待确认行就看不见。
  await txtCfg.locator('[data-cancel-model-btn="true"]').click();
  assert.equal(await txtCfg.getAttribute("data-slot-dirty"), "false");

  // 用例 5：手填模型走统一「添加并选中 → 使用这个模型」闭环，绝不静默丢掉已设好的云端备用模型
  // 百炼停用后列表已落回正在用的 Magpie。这时再点 Magpie 会收起列表，手填按钮就没了。
  const manualBtn = txtCfg.locator("button", { hasText: "手填模型 ID" });
  if (await manualBtn.count() === 0) {
    await txtCfg.locator(".ai-inline-pill", { hasText: "Magpie" }).click();
  }
  await manualBtn.click();
  await txtCfg.locator(".ai-inline-manual-row input").fill("llama3.3-local-manual");
  await txtCfg.locator(".ai-inline-manual-row button", { hasText: "添加并选中" }).click();
  await txtCfg.locator('[data-model-id="llama3.3-local-manual"][data-model-state="pending"]').waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, slotPutsBeforeBrowse, "手填「添加并选中」仅入目录并置待确认，确认前不发槽位 PUT");
  assert.equal(await txtCfg.locator('[data-anchor-warnings="true"]').count(), 0, "同网关切换主模型不应误报清空已确认备用");
  assert.equal(await txtCfg.evaluate((root) => document.activeElement === root), true, "手填行移除后应由配置器根节点接收快捷键");
  dashscope.enabled = true;
  await page.keyboard.press("ControlOrMeta+Enter");
  await txtCfg.locator('[role="status"]', { hasText: "已换成 Magpie（本机聚合网关） · llama3.3-local-manual" }).waitFor({ state: "visible" });
  assert.equal(slotPutPayloads.length, slotPutsBeforeBrowse + 1);
  assert.equal(registry.slots.draw_text?.model_id, "llama3.3-local-manual");
  assert.deepEqual(
    {
      provider_id: registry.slots.draw_text?.fallback?.provider_id,
      model_id: registry.slots.draw_text?.fallback?.model_id,
      cloud_egress_confirmed: registry.slots.draw_text?.fallback?.cloud_egress_confirmed,
    },
    { provider_id: "p_2", model_id: "qwen-plus", cloud_egress_confirmed: true },
    "手填模型点「使用这个模型」后必须完整保留既有云端备用模型，不得静默丢失",
  );

  // m3：改图待确认模型遇到「生图服务商已变更」时，测试按钮禁用，绝不改去测新的生图模型
  await page.locator("#draw-ai-channel-draw_edit").click();
  const editProbeCfg = page.locator('#draw-ai-inline-config [data-slot-configurator="draw_image"]');
  await editProbeCfg.waitFor({ state: "visible" });
  driftDrawImageProviderOnNextGet = true;
  try {
    await editProbeCfg.locator("button", { hasText: "手填模型 ID" }).click();
    await editProbeCfg.locator(".ai-inline-manual-row input").fill("edit-only-probe");
    await editProbeCfg.locator(".ai-inline-manual-row button", { hasText: "添加并选中" }).click();
    const blockedEdit = editProbeCfg.locator('[data-slot-test-blocked="true"]');
    await blockedEdit.waitFor({ state: "visible" });
    assert.equal(await blockedEdit.isDisabled(), true);
    assert.equal(await blockedEdit.getAttribute("data-test-provider-id"), "p_1");
    assert.equal(await blockedEdit.getAttribute("data-test-model-id"), "edit-only-probe");
    assert.match(await blockedEdit.getAttribute("title") || "", /生图服务商已变更/);
    const editAnchor = (await editProbeCfg.locator('[data-anchor-bar="draw_image"]').textContent()) || "";
    assert.match(editAnchor, /将换成/);
    assert.match(editAnchor, /edit-only-probe/);
    assert.equal(await blockedEdit.getAttribute("data-test-model-id"), "edit-only-probe");
  } finally {
    driftDrawImageProviderOnNextGet = false;
    if (savedDrawImageBinding) {
      registry.slots.draw_image = savedDrawImageBinding;
      savedDrawImageBinding = null;
    }
  }
  await editProbeCfg.locator("button", { hasText: "刷新列表" }).click();
  await editProbeCfg.locator('[data-slot-test-blocked="true"]').waitFor({ state: "detached" });
  // 错误消失后待确认草稿还在。不取消就切文字通道，会弹出「放弃未确认的模型选择」并停在改图。
  await editProbeCfg.locator('[data-cancel-model-btn="true"]').click();
  await page.locator('#draw-ai-inline-config [data-slot-configurator="draw_image"][data-slot-dirty="false"]').waitFor({ state: "visible" });
  await page.locator("#draw-ai-channel-draw_text").click();
  await txtCfg.waitFor({ state: "visible" });

  // 一键收起配置器 → 发起生成并点取消 → 验证 POST /api/draw/ai-cancel 携带同一 request_id
  await page.locator("#draw-ai-config-collapse").click();
  await page.locator("#draw-ai-inline-config").waitFor({ state: "detached" });
  await page.locator("#draw-ai-prompt").fill("一只柴犬");
  await page.locator("#draw-ai-generate").click();
  await page.locator("#draw-ai-cancel").waitFor({ state: "visible", timeout: 5_000 });
  await page.locator("#draw-ai-cancel").click();
  const cancelDeadline = Date.now() + 5_000;
  while (aiCancelPayloads.length < 1 && Date.now() < cancelDeadline) {
    await page.waitForTimeout(50);
  }
  assert.equal(aiGeneratePayloads.length, 1);
  assert.equal(aiCancelPayloads.length, 1);
  assert.ok(aiGeneratePayloads[0].request_id, "ai-generate 必须发送 request_id");
  assert.equal(aiCancelPayloads[0].request_id, aiGeneratePayloads[0].request_id, "ai-cancel 必须携带同一次生成的 request_id");
  assert.match((await page.locator("#draw-ai-message").textContent()) || "", /已取消等待/);
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "detached" });

  // ── 6) 抽屉点击在用槽位胶囊（画板生图）自动关闭抽屉并打开 AI 生图对应配置区 ──
  await page.locator(".ob-side button", { hasText: "偏好设置" }).click();
  await page.locator("#settings-open-key-manager-btn").click();
  await drawer.waitFor({ state: "visible" });
  await drawer.locator(".ai-km-slot-pill.is-clickable", { hasText: "画板生图" }).click();
  await drawer.waitFor({ state: "detached" });
  await page.locator('#draw-ai-inline-config [data-slot-configurator="draw_image"]').waitFor({ state: "visible" });
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "detached" });

  // ── 7) 画板底部选中浮条安全红线（A06 / I11 / P1-B 全部保留） ──
  const canvasBox = await page.locator(".ob-board-stage .excalidraw canvas.interactive").boundingBox();
  await page.mouse.click(canvasBox.x + 660, canvasBox.y + 200);
  await page.locator(".draw-ai-bar").waitFor({ state: "visible", timeout: 10_000 });

  async function assertDrawTextDisabled() {
    const dialogs = page.locator('[role="dialog"]:visible, [role="alertdialog"]:visible');
    const status = page.locator('.draw-status-text[role="status"]');
    await status.filter({ hasText: /已停用/ }).or(dialogs).first().waitFor({ state: "visible", timeout: 5_000 });
    assert.equal(await dialogs.count(), 0, "draw_text 停用时不应弹出上传确认框");
    assert.match(await status.innerText(), /已停用/);
    assert.equal(aiParseRequests, 0, "draw_text 停用时不应调用 ai-parse-instruction");
  }

  // 7a) draw_text=disabled 时必须报错中止，0 次穿透调用 /api/draw/ai-edit
  drawStatus = {
    ...drawStatus,
    registry_revision: 20,
    draw_text: {
      readiness: "disabled",
      binding_mode: "registry_ref",
      provider_id: "p_1",
      provider_name: "本机 Magpie",
      reason: "服务商「本机 Magpie」已停用",
    },
    draw_edit: {
      readiness: "ready",
      binding_mode: "registry_ref",
      provider_id: "p_2",
      provider_name: "阿里云百炼",
      protocol: "dashscope",
      model: "qwen-image-edit",
      binding_scope: {
        protocol: "dashscope",
        canonical_origin: "https://relay.example:443",
        approved_service_path_prefix: "/tenant-a",
      },
    },
  };
  await page.locator(".draw-ai-bar-input").fill("给它戴顶草帽");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  await assertDrawTextDisabled();
  assert.equal(aiEditPayloads.length, 0, "draw_text 停用时绝不允许静默穿透到付费 ai-edit");

  // 7b) 断言 A06：RegistryRef 改图发送完整 expected_target，遇 409 draw_ai_target_changed 刷新并重弹 /tenant-b 确认框
  drawStatus = {
    ...drawStatus,
    draw_text: { readiness: "unconfigured", binding_mode: "unbound" },
  };
  simulateNextEditDrift = true;
  await page.locator(".draw-ai-bar-input").fill("给它戴顶草帽");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  const dialog = page.locator('[data-testid="app-dialog"]');
  await dialog.waitFor({ state: "visible", timeout: 5_000 });
  assert.match((await dialog.textContent()) || "", /\/tenant-a/);
  await dialog.locator("button", { hasText: "发送并修改" }).click();

  await page.locator("text=目标服务已变更").waitFor({ state: "visible", timeout: 5_000 });
  assert.match((await dialog.textContent()) || "", /\/tenant-b/);
  await dialog.locator("button", { hasText: "发送并修改" }).click();

  const deadline = Date.now() + 5_000;
  while (aiEditPayloads.length < 2 && Date.now() < deadline) {
    await page.waitForTimeout(60);
  }
  assert.equal(aiEditPayloads.length, 2);
  assert.equal(aiEditPayloads[0].expected_target.binding_scope.approved_service_path_prefix, "/tenant-a");
  assert.equal(aiEditPayloads[0].expected_target.registry_revision, 20);
  assert.equal(aiEditPayloads[1].expected_target.binding_scope.approved_service_path_prefix, "/tenant-b");
  assert.equal(aiEditPayloads[1].expected_target.registry_revision, 21);

  // 7c) I11：409 刷新后发现 draw_text 变为 disabled → 必须直接报错中止，0 次第二次上传
  simulateNextEditDriftToDisabledText = true;
  await page.locator(".draw-ai-bar-input").fill("再加一点边框");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  await assertDrawTextDisabled();
  assert.equal(aiEditPayloads.length, 3, "I11: 409 刷新发现 draw_text 停用后绝不得再次发起 ai-edit 上传");

  // 7d) 慢改图取消携带同一 request_id + P1-B 慢读取取消 0 发起改图
  drawStatus = { ...drawStatus, draw_text: { readiness: "unconfigured", binding_mode: "unbound" } };
  simulateNextEditSlow = true;
  const prevEditCount = aiEditPayloads.length;
  const prevCancelCount = aiCancelPayloads.length;
  await page.locator(".draw-ai-bar-input").fill("改成复古版画风格");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  await page.locator("#draw-ai-bar-cancel").waitFor({ state: "visible", timeout: 5_000 });
  const editStartDeadline = Date.now() + 5_000;
  while (aiEditPayloads.length <= prevEditCount && Date.now() < editStartDeadline) {
    await page.waitForTimeout(20);
  }
  await page.locator("#draw-ai-bar-cancel").click();
  const editCancelDeadline = Date.now() + 5_000;
  while (aiCancelPayloads.length <= prevCancelCount && Date.now() < editCancelDeadline) {
    await page.waitForTimeout(50);
  }
  assert.equal(aiCancelPayloads[prevCancelCount].request_id, aiEditPayloads[prevEditCount].request_id);

  // P1-B：慢 /api/draw/ai-settings 期间取消，0 次发起付费 /api/draw/ai-edit
  const editCountBeforeSlowSettings = aiEditPayloads.length;
  const isSettingsUrl = (urlStr) => new URL(urlStr).pathname === "/api/draw/ai-settings";
  const slowSettingsBrowserSettled = Promise.any([
    page.waitForResponse((res) => isSettingsUrl(res.url()), { timeout: 5_000 }),
    page.waitForEvent("requestfailed", { predicate: (req) => isSettingsUrl(req.url()), timeout: 5_000 }),
  ]);
  holdNextSettingsRequest = true;
  await page.locator(".draw-ai-bar-input").fill("加一点复古花纹");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  await page.locator("#draw-ai-bar-cancel").waitFor({ state: "visible", timeout: 5_000 });
  const settingsHitDeadline = Date.now() + 3_000;
  while (settingsSlowHits < 1 && Date.now() < settingsHitDeadline) {
    await page.waitForTimeout(20);
  }
  await page.locator("#draw-ai-bar-cancel").click();
  await page.locator("#draw-ai-bar-cancel").waitFor({ state: "hidden", timeout: 5_000 });
  releaseSlowSettings();
  releaseSlowSettings = null;
  await Promise.all([slowSettingsBrowserSettled, slowSettingsHandlerDone]);
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(aiEditPayloads.length, editCountBeforeSlowSettings, "读取设置期间取消绝不得继续发起付费 /api/draw/ai-edit");

  // 7e) P1-B 10b 回归：取消进行中的慢改图后立刻发起新一轮，旧流程收尾绝不得清空新一轮的取消按钮或覆写进行中状态
  const editCountBeforeRapidRestart = aiEditPayloads.length;
  const cancelCountBeforeRapidRestart = aiCancelPayloads.length;
  simulateNextEditSlow = true;
  await page.locator(".draw-ai-bar-input").fill("第一轮慢重绘");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  await page.locator("#draw-ai-bar-cancel").waitFor({ state: "visible", timeout: 5_000 });
  const firstEditDeadline = Date.now() + 5_000;
  while (aiEditPayloads.length <= editCountBeforeRapidRestart && Date.now() < firstEditDeadline) {
    await page.waitForTimeout(20);
  }
  assert.equal(aiEditPayloads.length, editCountBeforeRapidRestart + 1, "第一轮应已进入慢 ai-edit");
  simulateNextEditSlow = true;
  await page.locator("#draw-ai-bar-cancel").click();
  await page.locator(".draw-ai-bar-input").fill("第二轮紧接着开始");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  const secondEditDeadline = Date.now() + 5_000;
  while (aiEditPayloads.length <= editCountBeforeRapidRestart + 1 && Date.now() < secondEditDeadline) {
    await page.waitForTimeout(20);
  }
  assert.equal(aiEditPayloads.length, editCountBeforeRapidRestart + 2, "第二轮应立即发起新的 ai-edit");
  await page.evaluate(() => new Promise((r) => setTimeout(() => requestAnimationFrame(r), 80)));
  assert.equal(await page.locator("#draw-ai-bar-cancel").isVisible(), true, "旧流程收尾绝不得把新一轮的取消按钮清掉");
  assert.match(
    await page.locator('.draw-status-text[role="status"]').innerText(),
    /正在进行云端语义重绘/,
    "旧流程取消文案绝不得覆盖新一轮的进行中状态",
  );
  await page.locator("#draw-ai-bar-cancel").click();
  const secondCancelDeadline = Date.now() + 5_000;
  while (aiCancelPayloads.length < cancelCountBeforeRapidRestart + 2 && Date.now() < secondCancelDeadline) {
    await page.waitForTimeout(30);
  }
  assert.equal(aiCancelPayloads.length, cancelCountBeforeRapidRestart + 2);
  assert.equal(
    aiCancelPayloads[cancelCountBeforeRapidRestart + 1].request_id,
    aiEditPayloads[editCountBeforeRapidRestart + 1].request_id,
    "取消第二轮必须携带第二轮的 request_id",
  );
  await page.locator("#draw-ai-bar-cancel").waitFor({ state: "hidden", timeout: 5_000 });

  // ── 7f) 3 个语音协议回归（doubao_ws 禁 HTTP 测连、edge_tts 隐藏密钥框、gpt_sovits prompt_text 保存与切回百炼零外溢） ──
  await page.locator(".ob-side button", { hasText: "偏好设置" }).click();
  await page.locator("#settings-open-key-manager-btn").click();
  await drawer.waitFor({ state: "visible" });

  // 豆包语音：单框密钥占位、隐藏数字 APPID、抽屉卡片不渲染死掉的检查按钮并标注载入预设
  await drawer.locator(".ai-km-head button", { hasText: "添加服务商" }).click();
  await drawer.locator(".ai-inline-vcard", { hasText: "豆包" }).click();
  const doubaoForm = drawer.locator('.ai-inline-connect-form[data-connect-vendor="doubao"]');
  await doubaoForm.waitFor({ state: "visible" });
  assert.match(
    (await doubaoForm.locator(".ai-inline-key-input").getAttribute("placeholder")) || "",
    /API Key 或旧版 APPID:Token/,
  );
  await doubaoForm.locator(".ai-inline-key-input").fill("123456:legacy-token");
  await doubaoForm.locator("button", { hasText: "保存并载入预设" }).click();
  const doubaoCard = drawer.locator('[data-km-provider-id="p_4"]');
  await doubaoCard.waitFor({ state: "visible" });
  assert.doesNotMatch((await doubaoCard.textContent()) || "", /123456/, "豆包旧 APPID:Token 绝不得在界面回显数字 APPID");
  assert.equal(await doubaoCard.locator("button", { hasText: "检查账号" }).count(), 0, "doubao_ws 不得渲染死掉的检查账号按钮");
  assert.match((await doubaoCard.locator("[data-km-no-probe]").textContent()) || "", /无免费账号检查，请在语音中心测试模型/);
  assert.equal(await doubaoCard.locator("button", { hasText: "载入预设" }).isVisible(), true);

  // Edge 朗读：免密钥不显示密钥输入框，保存后免密且禁用 HTTP 测试
  await drawer.locator(".ai-km-head button", { hasText: "添加服务商" }).click();
  await drawer.locator(".ai-inline-vcard", { hasText: "Edge" }).click();
  const edgeForm = drawer.locator('.ai-inline-connect-form[data-connect-vendor="edge_tts"]');
  await edgeForm.waitFor({ state: "visible" });
  assert.equal(await edgeForm.locator('input[type="password"], .ai-inline-key-input').count(), 0, "edge_tts 免密钥不得显示密钥输入框");
  await edgeForm.locator("button", { hasText: "保存并载入预设" }).click();
  const edgeCard = drawer.locator('[data-km-provider-id="p_5"]');
  await edgeCard.waitFor({ state: "visible" });
  const edgeCreated = createProviderPayloads.at(-1);
  assert.equal(edgeCreated.protocol, "edge_tts");
  assert.equal(edgeCreated.key_requirement, "optional");
  assert.equal(edgeCreated.api_key, null);
  assert.equal(await edgeCard.locator("button", { hasText: "检查账号" }).count(), 0, "edge_tts 不得渲染死掉的检查账号按钮");
  assert.match((await edgeCard.locator("[data-km-no-probe]").textContent()) || "", /无免费账号检查，请在语音中心测试模型/);

  // GPT-SoVITS 自建克隆：默认地址 http://127.0.0.1:9880，保存后禁用 HTTP 测试
  await drawer.locator(".ai-km-head button", { hasText: "添加服务商" }).click();
  await drawer.locator(".ai-inline-vcard", { hasText: "GPT-SoVITS" }).click();
  const sovitsForm = drawer.locator('.ai-inline-connect-form[data-connect-vendor="gpt_sovits"]');
  await sovitsForm.waitFor({ state: "visible" });
  assert.equal(await sovitsForm.locator("input.mono").first().inputValue(), "http://127.0.0.1:9880");
  await sovitsForm.locator("button", { hasText: "保存并载入预设" }).click();
  const sovitsCard = drawer.locator('[data-km-provider-id="p_6"]');
  await sovitsCard.waitFor({ state: "visible" });
  assert.equal(await sovitsCard.locator("button", { hasText: "检查账号" }).count(), 0, "gpt_sovits 不得渲染死掉的检查账号按钮");
  assert.match((await sovitsCard.locator("[data-km-no-probe]").textContent()) || "", /无免费账号检查，请在语音中心测试模型/);

  // Deepgram / Fish Audio / ElevenLabs / AssemblyAI：只填密钥即可保存，地址自动带出，密钥必填
  for (const [vendorId, label, baseUrl] of [
    ["deepgram", "Deepgram", "wss://api.deepgram.com/v1/listen"],
    ["fish_audio", "Fish Audio", "https://api.fish.audio"],
    ["elevenlabs", "ElevenLabs", "https://api.elevenlabs.io"],
    ["assemblyai", "AssemblyAI", "wss://streaming.assemblyai.com/v3/ws"],
  ]) {
    await drawer.locator(".ai-km-head button", { hasText: "添加服务商" }).click();
    await drawer.locator(".ai-inline-vcard", { hasText: label }).click();
    const form = drawer.locator(`.ai-inline-connect-form[data-connect-vendor="${vendorId}"]`);
    await form.waitFor({ state: "visible" });
    await form.locator(".ai-inline-key-input").fill("fixture-key-123456");
    await form.locator("button", { hasText: "保存并载入预设" }).click();
    await form.waitFor({ state: "detached" });
    const created = createProviderPayloads.at(-1);
    assert.equal(created.protocol, vendorId);
    assert.equal(created.vendor_id, vendorId);
    assert.equal(created.base_url, baseUrl);
    assert.equal(created.key_requirement, "required");
    const { id } = registry.providers.find((p) => p.protocol === vendorId);
    const card = drawer.locator(`[data-km-provider-id="${id}"]`);
    await card.waitFor({ state: "visible" });
    assert.equal(await card.locator("button", { hasText: "检查账号" }).count(), 0, `${vendorId} 不得渲染死掉的检查账号按钮`);
  }

  await drawer.locator('button[aria-label="关闭抽屉"]').click();
  await drawer.waitFor({ state: "detached" });
  await page.locator(".settings-modal .mat-modal-close").click();
  await page.locator(".settings-modal").waitFor({ state: "detached" });

  // 在同一有状态 mock 后端下实测 InlineSlotConfigurator(slotId="voice_tts") + BuiltinModelGroup 本地/Colab 接管态 + SettingsModal/JevSettingsSection 脏态联动：
  // 1) doubao_ws / edge_tts / gpt_sovits 在槽位锚点条走「测试这个模型」（抽屉仍无免费账号检查），edge_tts 不显示密钥输入框；不支持 voice_tts 的已存密钥服务商（TypeSafe）给出温和解释；
  // 2) -realtime / -filetrans 即使有手工 capability_overrides=["tts"] 也硬排除进隐藏区并标「需要专用接口」；
  // 3) gpt_sovits 确认绑定后保存 prompt_text 到 extras.prompt_text；切回阿里云百炼待确认期间锁定声音参数区并预告清空音色/原话，确认后零残留且语速禁用；
  // 4) 用例 6：BuiltinModelGroup 本地模型 / Colab 接管时不显假「正在用」，提供独立「使用云端模型」，待确认主按钮显「保存为云端模型」，切页签弹确认拦截；
  // 5) 跨片联调：SettingsModal 内 JevSettingsSection 有待确认草稿时标题显「· 未保存」，关闭偏好设置触发丢弃确认框。
  registry.providers.find((p) => p.id === "p_2")?.models.push({
    id: "qwen-tts-realtime",
    display_name: "Qwen TTS Realtime",
    detected_capabilities: ["tts"],
    capability_overrides: ["tts"],
    provenance: "heuristic_rule",
  });
  registry.providers.find((p) => p.id === "p_2")?.models.push({
    id: "qwen-vl-max",
    display_name: "Qwen VL Max",
    detected_capabilities: ["vision", "chat"],
    capability_overrides: ["vision"],
    provenance: "heuristic_rule",
  });
  registry.slots.voice_llm = { mode: "registry_ref", provider_id: "p_2", model_id: "qwen-plus", extras: {} };
  registry.slots.voice_asr = { mode: "registry_ref", provider_id: "p_4", model_id: "volc.seedasr.sauc.duration", extras: {} };
  registry.slots.voice_vision = { mode: "registry_ref", provider_id: "p_2", model_id: "qwen-vl-max", extras: {} };
  registry.registry_revision += 1;

  const voiceTtsPage = await context.newPage();
  const voiceTtsErrors = [];
  const voiceLocalSaves = [];
  let settingsClosedCount = 0;
  voiceTtsPage.on("pageerror", (err) => voiceTtsErrors.push(err.message));
  try {
    await voiceTtsPage.addInitScript(() => {
      window.__mossVoiceLocalSaves = [];
      window.__TAURI__ = {
        core: {
          invoke: async (command, args) => {
            if (command === "get_backend_origin") return window.location.origin;
            if (command === "get_desktop_session") return "a".repeat(64);
            if (command === "voice_local_save") {
              window.__mossVoiceLocalSaves.push(args);
              return { running: false, local: { settings: { tts: false, asr: false } } };
            }
            if (command === "voice_builtin_models_list" && args.section === "tts_voices") {
              window.__voiceListCalls = [...(window.__voiceListCalls || []), args.input];
              return { ok: true, voices: [{ voice_id: "fixtureVoice01", name: "我的音色 A" }] };
            }
            if (command === "get_export_settings") {
              return { dir: null, effective_dir: "<downloads>", available: true, ask_each_time: false };
            }
            throw new Error(`Synthetic Tauri command unavailable: ${command}`);
          },
        },
        event: { listen: async () => () => {} },
      };
    });
    await registerFixtureMount(voiceTtsPage, async ({ React, createRoot, rootEl }) => {
      const { useState } = React;
      const { refreshDesktopSession } = await import("/src/authSession.js");
      await refreshDesktopSession();
      const { InlineSlotConfigurator } = await import("/src/components/ai/InlineSlotConfigurator.jsx");
      const { BuiltinModelGroup } = await import("/src/components/voice-builtin/BuiltinModelGroup.jsx");
      const { SettingsModal } = await import("/src/components/SettingsModal.jsx");
      const { AppDialogHost } = await import("/src/components/AppDialog.jsx");

      function HostHarness() {
        const [settingsOpen, setSettingsOpen] = useState(false);
        const [closedHits, setClosedHits] = useState(0);
        const [rawTtsHidden, setRawTtsHidden] = useState(false);
        const [ttsLocalOn, setTtsLocalOn] = useState(true);
        const [ttsCloudReady, setTtsCloudReady] = useState(false);
        const [busy, setBusy] = useState("");
        const ttsStatus = {
          running: true,
          local: {
            settings: { tts: ttsLocalOn, tts_model: "qwen3_tts_1_7b" },
            models: [{ id: "qwen3_tts_1_7b", kind: "tts", label: "Qwen3-TTS 1.7B", size: 2_300_000_000, installed: true }],
            colab: { active: false },
          },
          registry_bindings: {
            voice_tts: {
              binding_mode: "registry_ref",
              provider_id: "p_2",
              provider_name: "阿里云百炼",
              protocol: "dashscope",
              model_id: "qwen3-tts-flash",
              valid: ttsCloudReady,
              ...(ttsCloudReady ? {} : { reason: "服务商已停用或缺少密钥" }),
            },
          },
        };
        const llmColabStatus = {
          running: true,
          local: {
            settings: {},
            models: [],
            colab: { active: true, enabled: true, llm_model: "qwen3-vl-8b" },
          },
          registry_bindings: {
            voice_llm: {
              binding_mode: "registry_ref",
              provider_id: "p_2",
              provider_name: "阿里云百炼",
              protocol: "dashscope",
              model_id: "qwen-plus",
              valid: true,
            },
          },
        };
        return React.createElement(
          "main",
          { style: { maxWidth: 820, padding: 16, margin: "0 auto" } },
          React.createElement(
            "button",
            { id: "fixture-toggle-hide-raw-tts", type: "button", onClick: () => setRawTtsHidden((v) => !v) },
            "切换隐藏底层配置器",
          ),
          React.createElement(
            "button",
            { id: "fixture-toggle-tts-cloud-ready", type: "button", onClick: () => setTtsCloudReady((v) => !v) },
            "切换云端合成就绪态",
          ),
          React.createElement(
            "div",
            { id: "fixture-raw-tts", hidden: rawTtsHidden },
            React.createElement(InlineSlotConfigurator, { slotId: "voice_tts", disabled: false }),
          ),
          React.createElement(
            "div",
            { id: "fixture-builtin-tts" },
            React.createElement(BuiltinModelGroup, {
              section: "tts",
              builtin: {
                status: ttsStatus,
                setStatus: (next) => {
                  if (next?.local?.settings?.tts === false) setTtsLocalOn(false);
                },
                busy,
                setBusy,
                refresh: async () => {},
              },
            }),
          ),
          React.createElement(
            "div",
            { id: "fixture-builtin-llm-colab" },
            React.createElement(BuiltinModelGroup, {
              section: "llm",
              builtin: { status: llmColabStatus, setStatus: () => {}, busy: "", setBusy: () => {}, refresh: async () => {} },
            }),
          ),
          React.createElement(
            "div",
            { id: "fixture-voice-jev-probe" },
            React.createElement(InlineSlotConfigurator, {
              slotId: "voice_jev",
              disabled: false,
              runtimeOverride: { active: true, label: "本地模型", detail: "OneJev", canSwitchToCloud: false },
            }),
          ),
          React.createElement(
            "div",
            { id: "fixture-voice-asr-probe" },
            React.createElement(InlineSlotConfigurator, { slotId: "voice_asr", disabled: false }),
          ),
          React.createElement(
            "div",
            { id: "fixture-voice-vision-probe" },
            React.createElement(InlineSlotConfigurator, { slotId: "voice_vision", disabled: false }),
          ),
          React.createElement(
            "button",
            { id: "fixture-open-web-settings", type: "button", onClick: () => setSettingsOpen(true) },
            `打开无语音中心偏好设置(${closedHits})`,
          ),
          React.createElement(SettingsModal, {
            visible: settingsOpen,
            systemInfo: { version: "0.5.0", preferred_port: 9666, actual_port: 9666, can_edit_operator_settings: true, mcp: {} },
            onClose: () => {
              setSettingsOpen(false);
              setClosedHits((n) => n + 1);
            },
          }),
          React.createElement(AppDialogHost),
        );
      }

      createRoot(rootEl).render(React.createElement(HostHarness));
    });
    await voiceTtsPage.goto(new URL(FIXTURE_SHELL_PATH, local).href, { waitUntil: "domcontentloaded" });
    const ttsCfg = voiceTtsPage.locator('#fixture-raw-tts [data-slot-configurator="voice_tts"]');
    await ttsCfg.waitFor({ state: "visible", timeout: 10_000 });

    // TypeSafe 已存密钥但协议不支持 voice_tts → 显示解释提示
    assert.match(
      (await ttsCfg.locator('[data-unsupported-providers-hint="true"]').textContent()) || "",
      /TypeSafe.*已存密钥，但 MOSS 的语音合成接不了/,
    );

    // 豆包 / Edge / GPT-SoVITS 待确认时走「测试这个模型」。尚未绑定，extras 必须是空对象。
    const accountChecksBeforeVoiceProto = testProviderPayloads.length;
    const slotTestsBeforeVoiceProto = slotTestPayloads.length;
    await ttsCfg.locator(".ai-inline-pill", { hasText: "豆包" }).click();
    await ttsCfg.locator('[data-model-id="seed-tts-2.0"] .ai-inline-model-pick').click();
    await ttsCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
    const doubaoProbe = ttsCfg.locator('[data-slot-test-btn="true"]');
    await doubaoProbe.waitFor({ state: "visible" });
    assert.match((await doubaoProbe.textContent()) || "", /测试这个模型/);
    assert.equal(await doubaoProbe.getAttribute("title"), "手动发 1 次最小合成（「你好」）测试当前模型与音色，只测这一个，不保存");
    assert.equal(await doubaoProbe.getAttribute("data-test-provider-id"), "p_4");
    assert.equal(await doubaoProbe.getAttribute("data-test-model-id"), "seed-tts-2.0");
    await doubaoProbe.click();
    await ttsCfg.locator('[data-slot-test-result="ok"]', { hasText: "模型可用（620 ms）" }).waitFor({ state: "visible" });
    await ttsCfg.locator('[data-slot-test-preview="true"]', { hasText: "试听" }).waitFor({ state: "visible" });
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: { provider_id: "p_4", model_id: "seed-tts-2.0", extras: {} },
    });

    const ttsAsrCfg = voiceTtsPage.locator('#fixture-voice-asr-probe [data-slot-configurator="voice_asr"]');
    assert.equal(await ttsCfg.locator(".ai-inline-pill", { hasText: "AssemblyAI" }).count(), 0, "AssemblyAI 只做识别，合成槽不得出现");
    assert.equal(await ttsAsrCfg.locator(".ai-inline-pill", { hasText: "AssemblyAI" }).count(), 1);
    assert.equal(await ttsAsrCfg.locator(".ai-inline-pill", { hasText: "ElevenLabs" }).count(), 0, "ElevenLabs 只做合成，识别槽不得出现");
    assert.equal(await ttsAsrCfg.locator(".ai-inline-pill", { hasText: "Deepgram" }).count(), 1);

    // Deepgram 同一账号也能合成：只列英文朗读音色，识别模型不混进来
    await ttsCfg.locator(".ai-inline-pill", { hasText: "Deepgram" }).click();
    assert.equal(await ttsCfg.locator('[data-model-id="nova-2"]').count(), 0, "识别模型不得出现在合成槽");
    const auraRow = ttsCfg.locator('[data-model-id="aura-2-thalia-en"]');
    assert.match((await auraRow.textContent()) || "", /英文朗读/);
    await auraRow.locator(".ai-inline-model-pick").click();
    await ttsCfg.locator('[data-model-id="aura-2-thalia-en"][data-model-state="pending"]').waitFor({ state: "visible" });
    const auraProbe = ttsCfg.locator('[data-slot-test-btn="true"]');
    assert.match((await auraProbe.getAttribute("title")) || "", /Hello/);
    await auraProbe.click();
    await ttsCfg.locator('[data-slot-test-preview="true"]', { hasText: "试听" }).waitFor({ state: "visible" });
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: { provider_id: registry.providers.find((p) => p.protocol === "deepgram").id, model_id: "aura-2-thalia-en", extras: {} },
    });

    // ElevenLabs：确认使用后才显示音色；点「刷新音色」才读列表，选中的音色随测试与保存带上
    const elevenId = registry.providers.find((p) => p.protocol === "elevenlabs").id;
    await ttsCfg.locator(".ai-inline-pill", { hasText: "ElevenLabs" }).click();
    await ttsCfg.locator('[data-model-id="eleven_multilingual_v2"] .ai-inline-model-pick').click();
    await ttsCfg.locator('[data-confirm-model-btn="true"]').click();
    const voiceField = ttsCfg.getByLabel("音色", { exact: true });
    await voiceField.waitFor({ state: "visible" });
    assert.match((await voiceField.getAttribute("placeholder")) || "", /默认音色/);
    assert.equal(await voiceTtsPage.evaluate(() => window.__voiceListCalls), undefined, "未点刷新不得读取音色");
    await ttsCfg.locator("button", { hasText: "刷新音色" }).click();
    await ttsCfg.locator("option", { hasText: "我的音色 A" }).waitFor({ state: "attached" });
    assert.deepEqual(await voiceTtsPage.evaluate(() => window.__voiceListCalls), [{ provider_id: elevenId }]);
    await voiceField.selectOption("fixtureVoice01");
    await ttsCfg.locator('[data-slot-test-btn="true"]').click();
    await ttsCfg.locator('[data-slot-test-preview="true"]', { hasText: "试听" }).waitFor({ state: "visible" });
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: { provider_id: elevenId, model_id: "eleven_multilingual_v2", extras: { voice: "fixtureVoice01" } },
    });
    await ttsCfg.locator("button", { hasText: "保存声音设置" }).click();
    await ttsCfg.locator('[role="status"]', { hasText: "声音设置已保存" }).waitFor({ state: "visible" });
    assert.equal(registry.slots.voice_tts?.extras?.voice, "fixtureVoice01");

    const slotTestsBeforeFish = slotTestPayloads.length;
    await ttsCfg.locator(".ai-inline-pill", { hasText: "Fish Audio" }).click();
    await ttsCfg.locator('[data-model-id="s3-pro-free"] .ai-inline-model-pick').click();
    await ttsCfg.locator('[data-model-id="s3-pro-free"][data-model-state="pending"]').waitFor({ state: "visible" });
    await ttsCfg.locator('[data-slot-test-btn="true"]').click();
    await ttsCfg.locator('[data-slot-test-preview="true"]', { hasText: "试听" }).waitFor({ state: "visible" });
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: { provider_id: registry.providers.find((p) => p.protocol === "fish_audio").id, model_id: "s3-pro-free", extras: {} },
    });

    await ttsCfg.locator(".ai-inline-pill", { hasText: "Edge" }).click();
    assert.equal(await ttsCfg.locator('input[type="password"], .ai-inline-key-input').count(), 0, "voice_tts 下 edge_tts 不得显示密钥输入框");
    await ttsCfg.locator('[data-model-id="edge-tts"] .ai-inline-model-pick').click();
    await ttsCfg.locator('[data-model-id="edge-tts"][data-model-state="pending"]').waitFor({ state: "visible" });
    await ttsCfg.locator("[data-slot-test-result]").waitFor({ state: "detached" });
    const edgeProbe = ttsCfg.locator('[data-slot-test-btn="true"]');
    assert.match((await edgeProbe.textContent()) || "", /测试这个模型/);
    assert.equal(await edgeProbe.getAttribute("title"), "手动合成「你好」测试当前朗读音色（免费），只测这一个，不保存");
    assert.equal(await edgeProbe.getAttribute("data-test-model-id"), "edge-tts");
    await edgeProbe.click();
    await ttsCfg.locator('[data-slot-test-preview="true"]', { hasText: "试听" }).waitFor({ state: "visible" });
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: { provider_id: "p_5", model_id: "edge-tts", extras: {} },
    });

    // 选 GPT-SoVITS → 点选并确认绑定 gpt-sovits → 显示参考原话 prompt_text 并保存
    await ttsCfg.locator(".ai-inline-pill", { hasText: "GPT-SoVITS" }).click();
    await ttsCfg.locator('[data-model-id="gpt-sovits"] .ai-inline-model-pick').click();
    await ttsCfg.locator('[data-model-id="gpt-sovits"][data-model-state="pending"]').waitFor({ state: "visible" });
    const sovitsPendingProbe = ttsCfg.locator('[data-slot-test-btn="true"]');
    assert.match((await sovitsPendingProbe.textContent()) || "", /测试这个模型/);
    assert.equal(
      await sovitsPendingProbe.getAttribute("title"),
      "手动发 1 次最小合成（「你好」）测试当前模型与音色，只测这一个，不保存",
    );
    assert.equal(testProviderPayloads.length, accountChecksBeforeVoiceProto, "语音槽位真推理不得发账号检查");
    assert.equal(slotTestPayloads.length, slotTestsBeforeFish + 2);
    assert.equal(slotTestsBeforeFish, slotTestsBeforeVoiceProto + 3);
    await ttsCfg.locator('[data-confirm-model-btn="true"]').click();
    const promptInput = ttsCfg.locator("label", { hasText: "参考原话" }).locator("input");
    await promptInput.waitFor({ state: "visible" });
    await ttsCfg.locator("label", { hasText: "音色" }).locator("input").fill("voices/ref.wav");
    await promptInput.fill("这是一句参考录音里的原话。");
    await ttsCfg.locator("button", { hasText: "保存声音设置" }).click();
    await ttsCfg.locator('[role="status"]', { hasText: "声音设置已保存" }).waitFor({ state: "visible" });
    assert.equal(registry.slots.voice_tts?.extras?.voice, "voices/ref.wav");
    assert.equal(registry.slots.voice_tts?.extras?.prompt_text, "这是一句参考录音里的原话。");

    // 已绑定且同服务商：测试带上表单里的音色与参考原话，并可原地试听；改音色后结果与播放一起清掉。
    await voiceTtsPage.evaluate(() => {
      window.__previewLog = [];
      window.Audio = class {
        constructor(url) {
          this.src = String(url || "");
          this.paused = true;
          this.onended = null;
          this.onerror = null;
          window.__previewLog.push(["create", this.src.slice(0, 32)]);
        }
        play() {
          this.paused = false;
          window.__previewLog.push(["play"]);
          return Promise.resolve();
        }
        pause() {
          this.paused = true;
          window.__previewLog.push(["pause"]);
        }
      };
    });
    const putsBeforeBoundProbe = slotPutPayloads.length;
    const boundProbe = ttsCfg.locator('[data-anchor-bar="voice_tts"] [data-slot-test-btn="true"]');
    await boundProbe.click();
    await ttsCfg.locator('[data-slot-test-result="ok"]', { hasText: "模型可用（620 ms）" }).waitFor({ state: "visible" });
    const previewBtn = ttsCfg.locator('[data-slot-test-preview="true"]');
    await previewBtn.filter({ hasText: "试听" }).waitFor({ state: "visible" });
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: {
        provider_id: "p_6",
        model_id: "gpt-sovits",
        extras: { voice: "voices/ref.wav", prompt_text: "这是一句参考录音里的原话。" },
      },
    });
    assert.equal(slotPutPayloads.length, putsBeforeBoundProbe, "试听测试不得改绑定");
    await previewBtn.click();
    await previewBtn.filter({ hasText: "停止" }).waitFor({ state: "visible" });
    assert.deepEqual(await voiceTtsPage.evaluate(() => window.__previewLog), [
      ["create", "data:audio/wav;base64,UklGRiQAAA"],
      ["play"],
    ]);
    await ttsCfg.locator("label", { hasText: "音色" }).locator("input").fill("voices/other.wav");
    await ttsCfg.locator("[data-slot-test-result]").waitFor({ state: "detached" });
    assert.equal(await ttsCfg.locator("[data-slot-test-preview]").count(), 0, "改音色后试听按钮必须消失");
    assert.deepEqual(await voiceTtsPage.evaluate(() => window.__previewLog.at(-1)), ["pause"]);

    // m3：play() 还挂着时立刻停止。pause() 让这次 play() 以 AbortError 拒绝，不得误报拦截，按钮回到「试听」。
    await ttsCfg.locator('[data-anchor-bar="voice_tts"] [data-slot-test-btn="true"]').click();
    const abortPreviewBtn = ttsCfg.locator('[data-slot-test-preview="true"]');
    await abortPreviewBtn.filter({ hasText: "试听" }).waitFor({ state: "visible" });
    await voiceTtsPage.evaluate(() => {
      const proto = HTMLAudioElement.prototype;
      const nativePlay = proto.play;
      const nativePause = proto.pause;
      window.__previewAudioRestore = { nativePlay, nativePause, Audio: window.Audio };
      window.__previewAbortLog = [];
      window.Audio = function Audio(src) {
        const el = document.createElement("audio");
        if (src != null) el.src = String(src);
        return el;
      };
      proto.play = function play() {
        window.__previewAbortLog.push("play");
        return new Promise((resolve, reject) => {
          this.__previewPlay = { resolve, reject };
        });
      };
      proto.pause = function pause() {
        window.__previewAbortLog.push("pause");
        const pending = this.__previewPlay;
        this.__previewPlay = null;
        if (pending) {
          pending.reject(new DOMException(
            "The play() request was interrupted by a call to pause().",
            "AbortError",
          ));
        }
        try {
          nativePause.call(this);
        } catch {
          // 还没加载完的媒体元素 pause 可能抛错；play() 仍要按中断拒绝。
        }
      };
    });
    await abortPreviewBtn.click();
    await abortPreviewBtn.filter({ hasText: "停止" }).waitFor({ state: "visible" });
    await abortPreviewBtn.click();
    await voiceTtsPage.waitForTimeout(80);
    assert.deepEqual(
      await voiceTtsPage.evaluate(() => window.__previewAbortLog),
      ["play", "pause"],
      "停止必须打断尚未完成的 play()",
    );
    await abortPreviewBtn.filter({ hasText: "试听" }).waitFor({ state: "visible" });
    assert.equal(await abortPreviewBtn.getAttribute("aria-pressed"), "false", "停止后试听按钮必须复位");
    assert.equal(await ttsCfg.locator("[data-slot-test-preview-hint]").count(), 0, "AbortError 不得出现试听失败提示");
    assert.doesNotMatch(
      (await ttsCfg.locator("[data-slot-test-result]").textContent()) || "",
      /浏览器拦截了播放|试听播放失败|浏览器无法播放/,
    );
    await voiceTtsPage.evaluate(() => {
      const saved = window.__previewAudioRestore;
      HTMLAudioElement.prototype.play = saved.nativePlay;
      HTMLAudioElement.prototype.pause = saved.nativePause;
      window.Audio = saved.Audio;
      delete window.__previewAudioRestore;
    });

    await ttsCfg.locator('[data-toggle-picker-btn="true"]').click();
    await ttsCfg.locator('[data-model-id="indextts"] .ai-inline-model-pick').click();
    await ttsCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
    await ttsCfg.locator('[data-slot-test-btn="true"]').click();
    await ttsCfg.locator('[data-slot-test-preview="true"]').waitFor({ state: "visible" });
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: {
        provider_id: "p_6",
        model_id: "indextts",
        extras: { voice: "voices/other.wav", prompt_text: "这是一句参考录音里的原话。" },
      },
    }, "同一服务商的待确认草稿要带上当前表单音色");
    await ttsCfg.locator('[data-cancel-model-btn="true"]').click();

    // 切回阿里云百炼：验证 qwen-tts-realtime 被硬排除入隐藏区并标「需要专用接口」；
    // 点选 qwen3-tts-flash 待确认期间声音参数区锁定并预告清空音色/原话，确认后参考原话零残留且固定语速禁用
    await ttsCfg.locator(".ai-inline-pill", { hasText: "阿里云百炼" }).click();
    assert.equal(await ttsCfg.locator('.ai-inline-model-list > .ai-inline-maker-group [data-model-id="qwen-tts-realtime"]').count(), 0, "-realtime 模型即使手工标 tts 也不得进主列表");
    await ttsCfg.locator(".ai-inline-fold", { hasText: "已隐藏" }).click();
    await ttsCfg.locator('[data-model-id="qwen-tts-realtime"] [data-dedicated-protocol-tag="true"]').waitFor({ state: "visible" });

    await ttsCfg.locator('[data-model-id="qwen3-tts-flash"] .ai-inline-model-pick').click();
    await ttsCfg.locator('[data-tts-extras-locked="true"]').waitFor({ state: "visible" });
    assert.match((await ttsCfg.locator('[data-anchor-warnings="true"]').textContent()) || "", /清空当前音色/);
    assert.match((await ttsCfg.locator('[data-anchor-warnings="true"]').textContent()) || "", /清空参考原话/);
    await ttsCfg.locator('[data-slot-test-btn="true"]').click();
    await ttsCfg.locator('[data-slot-test-result="ok"]').waitFor({ state: "visible" });
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: { provider_id: "p_2", model_id: "qwen3-tts-flash", extras: {} },
    }, "跨服务商待确认不得把旧音色发给新厂商");
    await ttsCfg.locator('[data-confirm-model-btn="true"]').click();
    await ttsCfg.locator('[role="status"]', { hasText: "qwen3-tts-flash" }).waitFor({ state: "visible" });
    assert.equal(await ttsCfg.locator("label", { hasText: "参考原话" }).count(), 0, "非 gpt_sovits 协议绝不得显示参考原话输入框");
    assert.equal("prompt_text" in (registry.slots.voice_tts?.extras || {}), false, "切回非 gpt_sovits 后 extras 绝不得残留 prompt_text");
    assert.equal(
      await ttsCfg.locator("label", { hasText: "语速" }).locator("input").isDisabled(),
      true,
      "百炼 qwen3-tts-flash 固定语速输入框须处于禁用态",
    );
    assert.match((await ttsCfg.textContent()) || "", /语速调节不生效/);

    // M2 回归（上层弹窗与隐藏容器快捷键作用域隔离）：
    // ① 底层 ttsCfg 存在未确认草稿时，打开顶层 SettingsModal 按 Esc 仅关闭顶层设置窗，绝不先清掉底层草稿；
    // ② 底层 ttsCfg 所在容器被 hidden 隐藏时，按 ⌘/Ctrl+Enter 与 Esc 绝不误触发隐藏草稿确认或清空（0 PUT）。
    await ttsCfg.locator('[data-toggle-picker-btn="true"]').click();
    await ttsCfg.locator('[data-model-id="cosyvoice-v3.5-flash"] .ai-inline-model-pick').click();
    await ttsCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
    const putsBeforeScopeGuard = slotPutPayloads.length;

    await voiceTtsPage.locator("#fixture-open-web-settings").click();
    const topSettings = voiceTtsPage.locator(".settings-modal");
    await topSettings.waitFor({ state: "visible" });
    await voiceTtsPage.keyboard.press("Escape");
    await topSettings.waitFor({ state: "detached" });
    assert.equal(await ttsCfg.getAttribute("data-slot-dirty"), "true", "M2: 顶层设置窗打开时按 Esc 必须只关设置窗，不得先清底层草稿");

    await voiceTtsPage.locator("#fixture-toggle-hide-raw-tts").click();
    await voiceTtsPage.keyboard.press("ControlOrMeta+Enter");
    await voiceTtsPage.keyboard.press("Escape");
    await voiceTtsPage.waitForTimeout(60);
    assert.equal(slotPutPayloads.length, putsBeforeScopeGuard, "M2: 隐藏容器内的未确认草稿绝不得抢 ⌘/Ctrl+Enter 发 PUT");
    await voiceTtsPage.locator("#fixture-toggle-hide-raw-tts").click();
    assert.equal(await ttsCfg.getAttribute("data-slot-dirty"), "true", "M2: 隐藏容器内的草稿也不应被隐藏期的 Esc 清空");
    await ttsCfg.locator('[data-cancel-model-btn="true"]').click();
    assert.equal(await ttsCfg.getAttribute("data-slot-dirty"), "false");

    // 用例 6 + M4 就绪门禁回归：BuiltinModelGroup 本地模型运行态（先测云端未就绪时「使用云端模型」禁用且 0 调用，就绪后启用）与 Colab 临时接管态
    const builtinTts = voiceTtsPage.locator("#fixture-builtin-tts");
    await builtinTts.locator("#voice-group-builtin-model-tts > .voice-group-h").click();
    await builtinTts.locator("#voice-model-tab-tts-cloud").click();
    const hostTtsCfg = builtinTts.locator('[data-slot-configurator="voice_tts"]');
    await hostTtsCfg.waitFor({ state: "visible" });
    assert.equal(await hostTtsCfg.locator(".ai-inline-inuse").count(), 0, "本地模型接管时云端列表绝不得显示假的「正在用」");
    const switchBtn = hostTtsCfg.locator('[data-switch-to-cloud-btn="true"]');
    await switchBtn.waitFor({ state: "visible" });
    // n247：分组外框是唯一一层边框，嵌进来的配置器、密钥条、附加设置都不再套框；选模型的卡片与贴底确认条仍有边框
    const frames = await hostTtsCfg.evaluate((cfg) => {
      const seen = (el) => {
        const css = getComputedStyle(el);
        const visible = ["Top", "Right", "Bottom", "Left"].some(
          (side) => parseFloat(css[`border${side}Width`]) > 0 && css[`border${side}Style`] !== "none" && !/^rgba\(.*, 0\)$|^transparent$/.test(css[`border${side}Color`]),
        );
        return visible || css.boxShadow.includes("inset");
      };
      const group = cfg.closest(".voice-group");
      const framed = (sel) => [...cfg.querySelectorAll(sel)].filter(seen).map((el) => el.className);
      return {
        group: seen(group),
        wrap: seen(cfg.closest(".voice-inline-slot-wrap")),
        binding: [...group.querySelectorAll(".voice-binding-bar")].filter(seen).length,
        cfg: seen(cfg),
        inner: framed(".ai-inline-keybar:not(.is-warn), .ai-inline-extra-card, .ai-inline-advanced, .ai-inline-vendor-picker"),
        keybars: cfg.querySelectorAll(".ai-inline-keybar").length,
        items: framed("[data-model-id]").length,
        bar: seen(cfg.querySelector("[data-anchor-bar]")),
        blur: getComputedStyle(cfg.closest(".voice-inline-slot-wrap")).backdropFilter,
      };
    });
    assert.ok(frames.keybars > 0 && frames.items > 0, `配置器已渲染密钥条与模型：${JSON.stringify(frames)}`);
    assert.deepEqual(
      { group: frames.group, wrap: frames.wrap, binding: frames.binding, cfg: frames.cfg, inner: frames.inner, bar: frames.bar, blur: frames.blur },
      { group: true, wrap: false, binding: 0, cfg: false, inner: [], bar: true, blur: "none" },
      "只留分组这一层外框",
    );
    assert.equal(await switchBtn.isDisabled(), true, "M4: 云端绑定未就绪时「使用云端模型」必须禁用");
    assert.match((await hostTtsCfg.locator('[data-anchor-bar="voice_tts"]').textContent()) || "", /服务商已停用或缺少密钥/);
    assert.equal((await voiceTtsPage.evaluate(() => window.__mossVoiceLocalSaves)).length, 0);

    await voiceTtsPage.locator("#fixture-toggle-tts-cloud-ready").click();
    assert.equal(await switchBtn.isDisabled(), false, "M4: 云端绑定恢复就绪后「使用云端模型」应解除禁用");
    assert.match((await hostTtsCfg.locator('[data-anchor-bar="voice_tts"]').textContent()) || "", /云端已选.*当前实际用 本地模型（Qwen3-TTS 1\.7B）/);

    // 本地接管态「测试这个模型」打云端已绑定的合成模型，并注明测的不是正在跑的本地模型
    const putsBeforeHostCheck = slotPutPayloads.length;
    const slotTestsBeforeHostCheck = slotTestPayloads.length;
    const accountsBeforeHostCheck = testProviderPayloads.length;
    const hostCheckBtn = hostTtsCfg.locator('[data-anchor-bar="voice_tts"] [data-slot-test-btn="true"]');
    await hostCheckBtn.waitFor({ state: "visible" });
    assert.match((await hostCheckBtn.textContent()) || "", /测试这个模型/);
    assert.equal(await hostCheckBtn.getAttribute("title"), "手动发 1 次最小合成（「你好」）测试当前模型与音色，只测这一个，不保存");
    assert.equal(await hostCheckBtn.getAttribute("data-test-provider-id"), "p_2");
    assert.equal(await hostCheckBtn.getAttribute("data-test-model-id"), "qwen3-tts-flash");
    await hostCheckBtn.click();
    await hostTtsCfg.locator('[data-slot-test-result="ok"]', { hasText: "模型可用（620 ms）" }).waitFor({ state: "visible" });
    await hostTtsCfg.locator('[data-slot-test-preview="true"]', { hasText: "试听" }).waitFor({ state: "visible" });
    assert.match(
      (await hostTtsCfg.locator("[data-slot-test-cloud-note]").textContent()) || "",
      /本次测的是云端已选模型/,
    );
    assert.equal(slotTestPayloads.length, slotTestsBeforeHostCheck + 1);
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_tts",
      body: { provider_id: "p_2", model_id: "qwen3-tts-flash", extras: {} },
    });
    assert.equal(testProviderPayloads.length, accountsBeforeHostCheck, "语音合成真推理不得走服务商账号检查");
    assert.equal(slotPutPayloads.length, putsBeforeHostCheck, "测试这个模型不得改绑定");

    // 在本地接管态下点选另一个云端模型：主按钮文案为「保存为云端模型」、分组标题显「未保存」徽标、切回「本地模型」页签弹确认拦截
    await hostTtsCfg.locator('[data-model-id="cosyvoice-v3.5-flash"] .ai-inline-model-pick').click();
    assert.match((await hostTtsCfg.locator('[data-confirm-model-btn="true"]').textContent()) || "", /保存为云端模型/);
    assert.equal((await hostTtsCfg.locator('[data-save-only-note="true"]').innerText()).trim(), "暂不切换", "只保存不切换时旁边说清楚");
    const saveOnlyAnchor = (await hostTtsCfg.locator('[data-anchor-bar="voice_tts"]').textContent()) || "";
    assert.match(saveOnlyAnchor, /将保存为云端模型/);
    assert.doesNotMatch(saveOnlyAnchor, /将换成|正在切换/, "本地接管时不说会切换");
    assert.equal((await hostTtsCfg.locator('[data-tts-extras-locked="true"] .ai-inline-pending-lock-hint').innerText()).trim(), "保存后可设置音色与语速");
    await builtinTts.locator(".voice-group-h .voice-dirty", { hasText: "未保存" }).waitFor({ state: "visible" });
    await builtinTts.locator("#voice-model-tab-tts-local").click();
    const tabDiscardDialog = voiceTtsPage.locator('[data-testid="app-dialog"]');
    await tabDiscardDialog.waitFor({ state: "visible" });
    assert.match((await tabDiscardDialog.textContent()) || "", /有尚未确认的模型切换，切换页签会放弃该选择/);
    await tabDiscardDialog.locator("button", { hasText: "留在这里" }).click();
    await tabDiscardDialog.waitFor({ state: "detached" });
    assert.equal(await hostTtsCfg.getAttribute("data-slot-dirty"), "true", "取消切换页签后未确认云端模型草稿仍保留");
    await hostTtsCfg.locator('[data-cancel-model-btn="true"]').click();

    // 点击独立「使用云端模型」按钮：触发 voice_local_save({ tts: false })，切完后恢复「正在用」
    await hostTtsCfg.locator('[data-switch-to-cloud-btn="true"]').click();
    await hostTtsCfg.locator('[data-anchor-state="active"]').waitFor({ state: "visible" });
    const savedCalls = await voiceTtsPage.evaluate(() => window.__mossVoiceLocalSaves);
    voiceLocalSaves.push(...savedCalls);
    assert.equal(voiceLocalSaves.length, 1);
    assert.deepEqual(voiceLocalSaves[0], { settings: { tts: false } });

    // Colab 临时接管（canSwitchToCloud=false）：显示「云端已选 · 当前实际用 Colab 临时接管」，无假「正在用」且无「使用云端模型」按钮
    const builtinColab = voiceTtsPage.locator("#fixture-builtin-llm-colab");
    await builtinColab.locator("#voice-group-builtin-model-llm > .voice-group-h").click();
    const colabLlmCfg = builtinColab.locator('[data-slot-configurator="voice_llm"]');
    await colabLlmCfg.waitFor({ state: "visible" });
    assert.equal(await colabLlmCfg.locator(".ai-inline-inuse").count(), 0, "Colab 接管时绝不得显示假的「正在用」");
    assert.match((await colabLlmCfg.locator('[data-anchor-bar="voice_llm"]').textContent()) || "", /云端已选.*当前实际用 Colab 临时接管（qwen3-vl-8b）/);
    assert.equal(await colabLlmCfg.locator('[data-switch-to-cloud-btn="true"]').count(), 0, "Colab 接管不可一键切回云端");

    const putsBeforeLlmProbe = slotPutPayloads.length;
    const accountsBeforeLlmProbe = testProviderPayloads.length;
    const llmProbeBtn = colabLlmCfg.locator('[data-slot-test-btn="true"]');
    assert.match((await llmProbeBtn.textContent()) || "", /测试这个模型/);
    assert.equal(await llmProbeBtn.getAttribute("title"), "手动发 1 次最小流式对话与工具测试，只测这一个，不保存");
    await llmProbeBtn.click();
    const llmResult = colabLlmCfg.locator('[data-slot-test-result="warn"]');
    await llmResult.waitFor({ state: "visible" });
    assert.match((await llmResult.textContent()) || "", /模型可用（420 ms）/);
    assert.match((await llmResult.textContent()) || "", /能聊天但未调工具/);
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_llm",
      body: { provider_id: "p_2", model_id: "qwen-plus" },
    });
    assert.equal(slotPutPayloads.length, putsBeforeLlmProbe, "voice_llm 测试不得保存绑定");
    assert.equal(testProviderPayloads.length, accountsBeforeLlmProbe, "voice_llm 真推理不得走账号检查");

    const asrCfg = voiceTtsPage.locator('#fixture-voice-asr-probe [data-slot-configurator="voice_asr"]');
    const asrBtn = asrCfg.locator('[data-slot-test-btn="true"]');
    await asrBtn.waitFor({ state: "visible" });
    assert.equal(await asrBtn.getAttribute("title"), "手动发 1 秒测试音频验证当前语音识别模型，只测这一个，不保存");
    await asrBtn.click();
    const asrResult = asrCfg.locator('[data-slot-test-result="warn"]');
    await asrResult.waitFor({ state: "visible" });
    assert.match((await asrResult.textContent()) || "", /能识别，但这段测试音频偏短/);
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_asr",
      body: { provider_id: "p_4", model_id: "volc.seedasr.sauc.duration" },
    });

    const visionCfg = voiceTtsPage.locator('#fixture-voice-vision-probe [data-slot-configurator="voice_vision"]');
    const visionBtn = visionCfg.locator('[data-slot-test-btn="true"]');
    await visionBtn.waitFor({ state: "visible" });
    assert.equal(await visionBtn.getAttribute("title"), "手动发 1 张 32×32 小图验证当前视觉模型，只测这一个，不保存");
    await visionBtn.click();
    const visionResult = visionCfg.locator('[data-slot-test-result="warn"]');
    await visionResult.waitFor({ state: "visible" });
    assert.match((await visionResult.textContent()) || "", /思考占满了输出/);
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_vision",
      body: { provider_id: "p_2", model_id: "qwen-vl-max" },
    });

    // voice_jev 待确认态真推理：携带 jev-preview、展示慢速预警与云端说明，不发 PUT，也不走账号检查
    const voiceJevCfg = voiceTtsPage.locator('#fixture-voice-jev-probe [data-slot-configurator="voice_jev"]');
    await voiceJevCfg.waitFor({ state: "visible" });
    const putsBeforeJev = slotPutPayloads.length;
    const slotTestsBeforeJev = slotTestPayloads.length;
    const accountBeforeJev = testProviderPayloads.length;
    await voiceJevCfg.locator(".ai-inline-pill", { hasText: "TypeSafe" }).click();
    await voiceJevCfg.locator('[data-model-id="jev-preview"] .ai-inline-model-pick').click();
    await voiceJevCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
    const jevBtn = voiceJevCfg.locator('[data-slot-test-btn="true"]');
    await jevBtn.waitFor({ state: "visible" });
    assert.match((await jevBtn.textContent()) || "", /测试这个模型/);
    assert.equal(await jevBtn.getAttribute("title"), "手动发 1 次最小推理验证当前模型（可能产生极少量费用），只测这一个，不保存");
    assert.equal(await jevBtn.getAttribute("data-test-provider-id"), "p_3");
    assert.equal(await jevBtn.getAttribute("data-test-model-id"), "jev-preview");
    await jevBtn.click();
    const jevResult = voiceJevCfg.locator('[data-slot-test-result="warn"]');
    await jevResult.waitFor({ state: "visible" });
    assert.match((await jevResult.textContent()) || "", /模型可用（910 ms）/);
    assert.match((await jevResult.textContent()) || "", /0\.75/);
    assert.match((await voiceJevCfg.locator("[data-slot-test-cloud-note]").textContent()) || "", /本次测的是云端已选模型/);
    assert.equal(slotPutPayloads.length, putsBeforeJev, "voice_jev 测试不得保存绑定");
    assert.equal(slotTestPayloads.length, slotTestsBeforeJev + 1);
    assert.deepEqual(slotTestPayloads.at(-1), {
      slot: "voice_jev",
      body: { provider_id: "p_3", model_id: "jev-preview" },
    });
    assert.equal(testProviderPayloads.length, accountBeforeJev, "voice_jev 真推理不得走服务商账号检查");
    await voiceJevCfg.locator('[data-cancel-model-btn="true"]').click();
    await voiceJevCfg.locator("[data-slot-test-result]").waitFor({ state: "detached" });
    assert.equal(await voiceJevCfg.getAttribute("data-slot-dirty"), "false");

    // 跨片联调：无语音中心环境下的 SettingsModal 内嵌 JevSettingsSection 有待确认草稿时，外层感知 dirty 并在关闭时弹确认
    await voiceTtsPage.locator("#fixture-open-web-settings").click();
    const webSettings = voiceTtsPage.locator(".settings-modal");
    await webSettings.waitFor({ state: "visible" });
    await webSettings.locator("#settings-jev .ob-fold-toggle").click();
    const jevCfg = webSettings.locator('#settings-jev [data-slot-configurator="laser_feedback"]');
    await jevCfg.waitFor({ state: "visible" });
    await jevCfg.locator(".ai-inline-pill", { hasText: "TypeSafe" }).click();
    const jevRefresh = jevCfg.getByRole("button", { name: "刷新列表", exact: true });
    assert.equal(await jevRefresh.getAttribute("title"), "仅发 1 次免费只读请求获取模型列表");
    typesafeFallback = true;
    await jevRefresh.click();
    await jevCfg.getByText(/已回退到 5 个内置预设模型/).waitFor({ state: "visible" });
    assert.equal(typesafeRefreshes, 3);
    await jevCfg.locator('[data-model-id="jev-latest"] .ai-inline-model-pick').click();
    await jevCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
    await webSettings.locator("#settings-jev .ob-fold-summary", { hasText: "未保存" }).waitFor({ state: "visible" });
    await webSettings.locator(".mat-modal-close").click();
    const settingsDiscardDialog = voiceTtsPage.locator('[data-testid="app-dialog"]');
    await settingsDiscardDialog.waitFor({ state: "visible" });
    assert.match((await settingsDiscardDialog.textContent()) || "", /模型选择草稿/, "Minor #6: 偏好设置关闭确认框须明确点名模型选择草稿");
    await settingsDiscardDialog.locator("button", { hasText: "取消" }).click();
    await settingsDiscardDialog.waitFor({ state: "detached" });
    assert.equal(await webSettings.isVisible(), true, "取消丢弃后偏好设置必须保持打开");
    await webSettings.locator(".mat-modal-close").click();
    await settingsDiscardDialog.waitFor({ state: "visible" });
    await settingsDiscardDialog.locator("button", { hasText: "丢弃并关闭" }).click();
    await webSettings.waitFor({ state: "detached" });
    settingsClosedCount = Number(/\((.+)\)/.exec((await voiceTtsPage.locator("#fixture-open-web-settings").textContent()) || "")?.[1] || 0);
    assert.equal(settingsClosedCount, 2);

    assert.deepEqual(voiceTtsErrors, [], `voice_tts 与宿主联调夹具页不应抛错: ${voiceTtsErrors.join("; ")}`);
  } finally {
    registry.slots.voice_llm = { mode: "unbound" };
    registry.slots.voice_asr = { mode: "unbound" };
    registry.slots.voice_vision = { mode: "unbound" };
    registry.registry_revision += 1;
    await voiceTtsPage.close();
  }

  // ── 7g) 聚合账号端到端实测（>24 多家族模型默认每系最新 + 横向紧凑胶囊 + 重名补短 ID + 上下文标签 + 切全部与搜索旧款 + 原地改 8 项能力 + 抽屉分组） ──
  const aggProviderId = "p_or_agg";
  registry.providers.push({
    id: aggProviderId,
    name: "OpenRouter 聚合",
    vendor_id: "openrouter",
    region_id: "default",
    protocol: "openrouter",
    gateway_preset: null,
    enabled: true,
    base_url: "https://openrouter.ai/api/v1",
    binding_scope: {
      protocol: "openrouter",
      canonical_origin: "https://openrouter.ai:443",
      approved_service_path_prefix: "/api/v1",
    },
    key_requirement: "required",
    key_revision: 1,
    has_key: true,
    key_hint: "sk-or••••9999",
    models: [
      { id: "deepseek/deepseek-v3-2024-12-26", display_name: "DeepSeek V3", maker: "DeepSeek", family: "deepseek-v3", release_date: "2024-12-26", context_window: 131_072, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
      { id: "deepseek/deepseek-v3-0324", display_name: "DeepSeek V3", maker: "DeepSeek", family: "deepseek-v3", release_date: "2025-03-24", context_window: 131_072, detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "public_catalog" },
      { id: "deepseek/deepseek-r1", display_name: "DeepSeek R1", maker: "DeepSeek", family: "deepseek-r1", release_date: "2025-05-28", context_window: 131_072, detected_capabilities: ["chat", "reasoning"], capability_overrides: null, provenance: "public_catalog" },
      { id: "qwen/qwen3-max-2025-01-01", display_name: "Qwen3 Max", maker: "Qwen", family: "qwen3-max", release_date: "2025-01-01", context_window: 131_072, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
      { id: "qwen/qwen3-max", display_name: "Qwen3 Max", maker: "Qwen", family: "qwen3-max", release_date: "2025-09-01", context_window: 262_144, detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "public_catalog" },
      { id: "qwen/qwen3-vl", display_name: "Qwen3 VL", maker: "Qwen", family: "qwen3-vl", release_date: "2025-09-10", context_window: 131_072, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
      { id: "glm-5.4", display_name: "GLM-5.4", maker: "智谱", family: "glm-5", release_date: "2026-03-01", context_window: 131_072, detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "public_catalog" },
      { id: "ZHIPU/GLM-5.4", display_name: "GLM-5.4", maker: "智谱", family: "glm-5", release_date: "2026-03-01", context_window: 131_072, detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "public_catalog" },
      { id: "glm-5.0", display_name: "GLM-5.0", maker: "智谱", family: "glm-5", release_date: "2025-11-01", context_window: 131_072, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
      { id: "minimax/minimax-m4", display_name: "MiniMax M4", maker: "MiniMax", family: "minimax-m", release_date: "2026-12-03", context_window: 1_000_000, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
      { id: "minimax/minimax-m4-highspeed", display_name: "MiniMax M4 Highspeed", maker: "MiniMax", family: "minimax-m", release_date: "2026-12-14", context_window: 1_000_000, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
      { id: "stepfun/step-3", display_name: "Step 3", maker: "阶跃星辰", family: "step-3", release_date: "2025-07-30", context_window: 128_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
      { id: "moonshotai/kimi-k2.5", display_name: "Kimi K2.5", maker: "Kimi", family: "kimi-k2", release_date: "2026-01-20", context_window: 262_144, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
      { id: "moonshotai/kimi-k2-2025-07-11", display_name: "Kimi K2", maker: "Kimi", family: "kimi-k2", release_date: "2025-07-11", context_window: 131_072, detected_capabilities: ["chat"], capability_overrides: null, provenance: "public_catalog" },
      { id: "bytedance/doubao-seed-1.6", display_name: "Doubao Seed 1.6", maker: "豆包", family: "doubao-seed", release_date: "2025-06-15", context_window: 256_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
      { id: "openai/gpt-6-luna", display_name: "GPT-6 Luna", maker: "OpenAI", family: "gpt-luna", release_date: "2026-09-22", context_window: 128_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
      { id: "openai/gpt-6-luna-healthcare", display_name: "GPT-6 Luna Healthcare", maker: "OpenAI", family: "gpt-luna", release_date: "2026-12-11", context_window: 128_000, detected_capabilities: ["chat", "vision"], capability_overrides: null, provenance: "public_catalog" },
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
      { id: "openai/gpt-4o-2024-01-01", display_name: "手加旧版 GPT-4o", maker: "OpenAI", family: "gpt-4o", release_date: "2024-01-01", source: "manual", detected_capabilities: ["chat"], capability_overrides: null, provenance: "heuristic_rule" },
      { id: "openai/whisper-large-v3", display_name: "Whisper Large V3", maker: "OpenAI", detected_capabilities: ["asr"], capability_overrides: null, provenance: "public_catalog" },
      { id: "openai/gpt-5.6-fresh", display_name: "GPT-5.6 Fresh", detected_capabilities: [], capability_overrides: null, provenance: "unknown" },
      { id: "custom/mystery-unlabeled", display_name: "Mystery Unlabeled", detected_capabilities: [], capability_overrides: null, provenance: "unknown" },
    ],
  });
  registry.registry_revision += 1;

  const aggPage = await context.newPage();
  const aggErrors = [];
  aggPage.on("pageerror", (err) => aggErrors.push(err.message));
  try {
    await registerFixtureMount(aggPage, async ({ React, createRoot, rootEl }) => {
      const { InlineSlotConfigurator } = await import("/src/components/ai/InlineSlotConfigurator.jsx");
      const { KeyManagerDrawer } = await import("/src/components/ai/KeyManagerDrawer.jsx");
      const { openKeyManagerDrawer } = await import("/src/aiRegistryStore.js");
      const { AppDialogHost } = await import("/src/components/AppDialog.jsx");
      createRoot(rootEl).render(
        React.createElement(
          "main",
          { style: { maxWidth: 820, padding: 16, margin: "0 auto" } },
          React.createElement(
            "button",
            {
              id: "fixture-open-km",
              type: "button",
              onClick: () => openKeyManagerDrawer({ focusProviderId: "p_or_agg" }),
            },
            "打开抽屉",
          ),
          React.createElement(InlineSlotConfigurator, { slotId: "voice_llm", disabled: false }),
          React.createElement(KeyManagerDrawer, { disabled: false }),
          React.createElement(AppDialogHost),
        ),
      );
    });
    await aggPage.goto(new URL(FIXTURE_SHELL_PATH, local).href, { waitUntil: "domcontentloaded" });
    const llmCfg = aggPage.locator('[data-slot-configurator="voice_llm"]');
    await llmCfg.waitFor({ state: "visible", timeout: 10_000 });

    // 切到 OpenRouter 聚合账号：默认进入「每系最新」+ 横向紧凑胶囊 + 另有 5 个旧款，且 >12 模型无锚点时默认仅展开第一组 DeepSeek
    await llmCfg.locator(".ai-inline-pill", { hasText: "OpenRouter 聚合" }).click();
    const latestBtn = llmCfg.locator(".ai-inline-seg-btn", { hasText: "每系最新" });
    const allBtn = llmCfg.locator(".ai-inline-seg-btn", { hasText: "全部" });
    await latestBtn.waitFor({ state: "visible" });
    assert.equal(await latestBtn.getAttribute("aria-pressed"), "true", "超过 24 个模型时必须默认选中「每系最新」");
    assert.match((await llmCfg.locator(".ai-inline-count").textContent()) || "", /能做对话的模型 · 24 个 · 另有 5 个旧款/);
    assert.doesNotMatch((await llmCfg.textContent()) || "", /全选|全不选|仅所选|仅看用量/, "不得出现多选用量控件");

    // 核对 13 个出品方分组顺序，默认仅第一组 DeepSeek 展开，其余组闭合且顶部显示「全部展开」
    const makerOrderRendered = await llmCfg
      .locator("[data-maker-group]")
      .evaluateAll((els) => els.map((e) => e.getAttribute("data-maker-group")));
    assert.deepEqual(
      makerOrderRendered,
      ["DeepSeek", "Qwen", "智谱", "MiniMax", "阶跃星辰", "Kimi", "豆包", "OpenAI", "Claude", "Gemini", "xAI", "Llama", "Mistral"],
    );
    assert.equal(await llmCfg.locator('[data-maker-group="DeepSeek"]').getAttribute("data-maker-expanded"), "true", "无锚点时默认展开第一组 DeepSeek");
    assert.equal(await llmCfg.locator('[data-maker-group="Kimi"]').getAttribute("data-maker-expanded"), "false", ">12 模型下非锚点组默认收起");

    // R2-2：没有手动展开记录时，清空搜索应同时保留首组和新选中的模型组。
    const searchInput = llmCfg.locator('input[aria-label="搜索模型"]');
    const kimiGroup = llmCfg.locator('[data-maker-group="Kimi"]');
    const kimiModel = llmCfg.locator('[data-model-id="moonshotai/kimi-k2.5"]');
    await searchInput.fill("kimi");
    await kimiModel.locator(".ai-inline-model-pick").click();
    assert.equal(await kimiModel.getAttribute("data-model-state"), "pending");
    await searchInput.fill("");
    assert.equal(await kimiGroup.getAttribute("data-maker-expanded"), "true", "清空搜索后待确认的 Kimi 组应保持展开");
    assert.equal(await kimiGroup.locator('[data-model-id="moonshotai/kimi-k2.5"][data-model-state="pending"]').isVisible(), true);
    assert.equal(await llmCfg.locator('[data-maker-group="DeepSeek"]').getAttribute("data-maker-expanded"), "true", "新锚点不得挤掉首组 DeepSeek");
    await llmCfg.locator('[data-cancel-model-btn="true"]').click();
    assert.equal(await kimiGroup.getAttribute("data-maker-expanded"), "false", "取消草稿后应恢复原默认展开状态");

    // Minor #5 回归：首次默认展开首组 DeepSeek 后，手动展开 Kimi 组并点选其中模型，首组 DeepSeek 必须保持展开不被弹关跳动
    await llmCfg.locator('[data-maker-group-toggle="Kimi"]').click();
    await llmCfg.locator('[data-model-id="moonshotai/kimi-k2.5"] .ai-inline-mpill-pick').click();
    assert.equal(
      await llmCfg.locator('[data-maker-group="DeepSeek"]').getAttribute("data-maker-expanded"),
      "true",
      "Minor #5: 手动展开其他出品方并点选模型时，原已展开的首组 DeepSeek 不得突然收起",
    );
    assert.equal(await llmCfg.locator('[data-maker-group="Kimi"]').getAttribute("data-maker-expanded"), "true");
    await llmCfg.locator('[data-cancel-model-btn="true"]').click();

    await llmCfg.locator('[data-maker-batch-toggle="expand"]').click();
    await llmCfg.locator('[data-maker-batch-toggle="collapse"]').waitFor({ state: "visible" });
    assert.ok((await llmCfg.locator('[data-compact-pill="true"]').count()) > 12, "全展后超过 12 个模型必须为横向紧凑胶囊");
    assert.equal(await llmCfg.locator('[data-model-id="deepseek/deepseek-v3-2024-12-26"]').count(), 0, "旧快照默认应折叠");
    assert.equal(await llmCfg.locator('[data-model-id="openai/gpt-4o-2024-01-01"]').count(), 1, "同词干 source=manual 旧版永不折叠");
    assert.equal(await llmCfg.locator('[data-model-id="minimax/minimax-m4"]').count(), 1, "minimax-m4 不得被 highspeed 变体藏掉");
    assert.equal(await llmCfg.locator('[data-model-id="minimax/minimax-m4-highspeed"]').count(), 1);
    assert.equal(await llmCfg.locator('[data-model-id="openai/gpt-6-luna"]').count(), 1, "gpt-6-luna 不得被 healthcare 变体藏掉");
    assert.equal(await llmCfg.locator('[data-model-id="openai/gpt-6-luna-healthcare"]').count(), 1);
    assert.equal(await llmCfg.locator('[data-model-id="moonshotai/kimi-k2.5"] [data-compact-caps="看图"]').count(), 1, "紧凑胶囊应直标核心区分能力");

    // 重名 GLM-5.4 两条均保留并各自补显精简 ID 与上下文标签 128K
    const zhipuSection = llmCfg.locator('[data-maker-group="智谱"]');
    await zhipuSection.locator('[data-model-id="glm-5.4"] [data-disambig-id="glm-5.4"]').waitFor({ state: "visible" });
    await zhipuSection.locator('[data-model-id="ZHIPU/GLM-5.4"] [data-disambig-id="ZHIPU/GLM-5.4"]').waitFor({ state: "visible" });
    assert.match((await zhipuSection.locator('[data-model-id="glm-5.4"]').textContent()) || "", /128K/);
    assert.match((await llmCfg.locator('[data-model-id="google/gemini-2.5-pro"]').textContent()) || "", /1M/);

    // 用例 4：Kimi 组单独收起 → 搜索词强制展开已收起的命中组 → 清空搜索自动恢复收起态；并测「全部收起 / 全部展开」批量切换
    await llmCfg.locator('[data-maker-group-toggle="Kimi"]').click();
    assert.equal(await llmCfg.locator('[data-maker-group="Kimi"]').getAttribute("data-maker-expanded"), "false");
    assert.equal(await llmCfg.locator('[data-model-id="moonshotai/kimi-k2.5"]').count(), 0);
    assert.equal(await llmCfg.locator('[data-maker-batch-toggle="expand"]').count(), 1, "有任一组收起时批量按钮显示「全部展开」");

    await searchInput.fill("2.5");
    assert.equal(await llmCfg.locator('[data-maker-group="Kimi"]').getAttribute("data-maker-expanded"), "true", "多出品方搜索命中时必须强制展开已收起的 Kimi 组");
    await llmCfg.locator('[data-model-id="moonshotai/kimi-k2.5"]').waitFor({ state: "visible" });
    await searchInput.fill("kimi-k2.5");
    await llmCfg.locator('[data-single-maker="Kimi"] [data-model-id="moonshotai/kimi-k2.5"]').waitFor({ state: "visible" });
    await searchInput.fill("");
    assert.equal(await llmCfg.locator('[data-maker-group="Kimi"]').getAttribute("data-maker-expanded"), "false", "清空搜索后应恢复用户手动收起态");

    await llmCfg.locator('[data-maker-batch-toggle="expand"]').click();
    await llmCfg.locator('[data-maker-batch-toggle="collapse"]').click();
    assert.equal(await llmCfg.locator('[data-maker-group][data-maker-expanded="true"]').count(), 0, "全部收起后所有出品方组均闭合");
    await llmCfg.locator('[data-maker-batch-toggle="expand"]').click();

    // 搜索框有输入时自动搜索全部模型，绝不漏搜旧款
    await searchInput.fill("2024-12-26");
    await llmCfg.locator('[data-model-id="deepseek/deepseek-v3-2024-12-26"]').waitFor({ state: "visible" });
    await searchInput.fill("");
    assert.equal(await llmCfg.locator('[data-model-id="deepseek/deepseek-v3-2024-12-26"]').count(), 0);

    // 切「全部」显示旧款，点旧款胶囊进待确认（收起组头显示待确认摘要），点「使用这个模型」落盘并自动收起，点「换模型」重开后切回「每系最新」在用旧款永不折叠
    await allBtn.click();
    assert.equal(await allBtn.getAttribute("aria-pressed"), "true");
    const putsBeforeAggConfirm = slotPutPayloads.length;
    await llmCfg.locator('[data-model-id="deepseek/deepseek-v3-2024-12-26"] .ai-inline-mpill-pick').click();
    assert.equal(slotPutPayloads.length, putsBeforeAggConfirm, "聚合胶囊点选仅置待确认，0 次 PUT");
    await llmCfg.locator('[data-maker-group-toggle="DeepSeek"]').click();
    await llmCfg.locator('[data-maker-group="DeepSeek"] [data-maker-summary="pending"]').waitFor({ state: "visible" });
    await llmCfg.locator('[data-confirm-model-btn="true"]').click();
    await llmCfg.locator('[role="status"]', { hasText: "deepseek/deepseek-v3-2024-12-26" }).waitFor({ state: "visible" });
    assert.equal(slotPutPayloads.length, putsBeforeAggConfirm + 1);
    assert.equal(registry.slots.voice_llm?.model_id, "deepseek/deepseek-v3-2024-12-26");
    assert.equal(await llmCfg.getAttribute("data-picker-collapsed"), "true");

    await llmCfg.locator('[data-toggle-picker-btn="true"]').click();
    assert.equal(await llmCfg.getAttribute("data-picker-collapsed"), "false");
    await latestBtn.click();
    await llmCfg.locator('[data-model-id="deepseek/deepseek-v3-2024-12-26"].is-selected').waitFor({ state: "visible" });
    await llmCfg.locator('[data-maker-group-toggle="DeepSeek"]').click();
    await llmCfg.locator('[data-maker-group="DeepSeek"] [data-maker-summary="active"]').waitFor({ state: "visible" });
    await llmCfg.locator('[data-maker-group-toggle="DeepSeek"]').click();

    // 点胶囊尾部按钮在对应出品方分组正下方展开 8 项能力编辑器并实时同步
    await zhipuSection.locator('[data-model-id="glm-5.4"] .ai-inline-mpill-cap-btn').click();
    const capPanel = zhipuSection.locator('.ai-inline-maker-cap-panel[data-editing-model-id="glm-5.4"]');
    await capPanel.waitFor({ state: "visible" });
    assert.equal(await capPanel.locator(".ai-inline-cap-toggle").count(), 8);
    await capPanel.locator(".ai-inline-cap-toggle", { hasText: "视觉识图" }).click();
    const syncDeadline = Date.now() + 5_000;
    while (
      !registry.providers.find((p) => p.id === aggProviderId)?.models.find((m) => m.id === "glm-5.4")?.capability_overrides?.includes("vision")
      && Date.now() < syncDeadline
    ) {
      await aggPage.waitForTimeout(30);
    }
    const updatedGlm = registry.providers.find((p) => p.id === aggProviderId)?.models.find((m) => m.id === "glm-5.4");
    assert.ok(updatedGlm?.capability_overrides?.includes("vision"), "胶囊尾部改能力必须同步落盘");

    // 同步前 openai/gpt-5.6-fresh 仍为未标注模型，不在主胶囊列表中
    assert.equal(await llmCfg.locator('[data-model-id="openai/gpt-5.6-fresh"]').count(), 0, "在线同步前未标注新模型不应出现在匹配列表");

    // 抽屉展开聚合账号「查看模型 / 改能力」：超过 12 个模型按出品方分组展示、支持单选能力胶囊筛选与搜索，并测试「立即更新」updated 后实时刷新全站模型能力
    await aggPage.locator("#fixture-open-km").click();
    const aggDrawer = aggPage.locator('[data-testid="key-manager-drawer-root"]');
    await aggDrawer.waitFor({ state: "visible" });
    assert.equal(await aggDrawer.locator('[data-testid="ai-km-catalog-meta"]').textContent(), "模型能力目录 · 2026-12-22 · 420 个模型");
    assert.equal(await aggDrawer.locator('[data-testid="ai-km-catalog-badge"]').textContent(), "内置快照");

    nextCatalogSyncMode = "updated";
    const providersHitsBeforeSync = providersGetHits;
    await aggDrawer.locator("#ai-km-catalog-sync-btn").click();
    await aggDrawer.locator('[data-testid="ai-km-catalog-feedback"]', {
      hasText: "已更新至最新目录（518 个模型），各页模型能力已自动刷新",
    }).waitFor({ state: "visible" });
    assert.equal(await aggDrawer.locator('[data-testid="ai-km-catalog-meta"]').textContent(), "模型能力目录 · 2026-12-23 · 518 个模型");
    assert.equal(await aggDrawer.locator('[data-testid="ai-km-catalog-badge"]').textContent(), "已在线同步");
    assert.ok(providersGetHits > providersHitsBeforeSync, "目录 updated 后必须自动重拉 GET /api/ai/providers");

    const aggCard = aggDrawer.locator(`[data-km-provider-id="${aggProviderId}"]`);
    await aggCard.locator("button", { hasText: "查看模型 / 改能力" }).click();
    await aggCard.locator('[data-km-maker-group="DeepSeek"][data-maker-expanded="true"]').waitFor({ state: "visible" });
    await aggCard.locator('[data-maker-batch-toggle="expand"]').click();
    await aggCard.locator('[data-km-maker-group="智谱"] [data-km-model-id="ZHIPU/GLM-5.4"]').waitFor({ state: "visible" });
    // 三段式抽屉布局防顶飞断言：展开长模型列表后，顶部头栏与底部模型目录栏仍完全贴在可视抽屉内且中间主区独立滚动
    const drawerLayout = await aggDrawer.evaluate((root) => {
      const aside = root.querySelector(".ai-km-drawer");
      const head = root.querySelector(".ai-km-head");
      const body = root.querySelector(".ai-km-body");
      const foot = root.querySelector(".ai-km-foot");
      const asideRect = aside.getBoundingClientRect();
      const headRect = head.getBoundingClientRect();
      const footRect = foot.getBoundingClientRect();
      const bodyCs = getComputedStyle(body);
      return {
        headInView: headRect.top >= asideRect.top - 1 && headRect.bottom <= asideRect.bottom + 1,
        footInView: footRect.top >= asideRect.top - 1 && footRect.bottom <= asideRect.bottom + 1,
        bodyOverflowY: bodyCs.overflowY,
        bodyMinHeight: bodyCs.minHeight,
        bodyScrollbarGutter: bodyCs.scrollbarGutter,
        bodyScrollbarColor: bodyCs.scrollbarColor,
        bodyScrollbarWidth: bodyCs.scrollbarWidth,
      };
    });
    assert.equal(drawerLayout.headInView, true, "展开长模型列表后顶部头栏不得被顶出可视区");
    assert.equal(drawerLayout.footInView, true, "展开长模型列表后底部固定栏不得被顶出可视区");
    assert.equal(drawerLayout.bodyOverflowY, "auto");
    assert.equal(drawerLayout.bodyMinHeight, "0px");
    assert.equal(drawerLayout.bodyScrollbarGutter, "stable");
    assert.equal(drawerLayout.bodyScrollbarColor, "auto", "Chromium 121+ / Windows WebView2 须保持 scrollbar-color: auto 以生效全局 ::-webkit-scrollbar");
    assert.equal(drawerLayout.bodyScrollbarWidth, "auto", "Chromium 121+ 须保持 scrollbar-width: auto 以避免系统 15px 粗滚动条覆盖");

    // 用例 7 后半：抽屉 >12 模型按非零能力单选胶囊筛选（0 计数的 Jev/合成不渲染）+ 与搜索词叠加 + 不支持协议的「识别」提示
    const capFilters = aggCard.locator(`[data-km-cap-filters="${aggProviderId}"]`);
    await capFilters.waitFor({ state: "visible" });
    assert.equal(await capFilters.locator('[data-km-cap-filter="jev"]').count(), 0, "数量为 0 的能力筛选项不得渲染");
    assert.equal(await capFilters.locator('[data-km-cap-filter="tts"]').count(), 0);
    await capFilters.locator('[data-km-cap-filter="asr"]').click();
    await aggCard.locator('[data-km-cap-unsupported="voice_asr"]').waitFor({ state: "visible" });
    await aggCard.locator('[data-km-model-id="openai/whisper-large-v3"]').waitFor({ state: "visible" });
    assert.equal(await aggCard.locator('[data-km-model-id="deepseek/deepseek-r1"]').count(), 0);

    await capFilters.locator('[data-km-cap-filter="unlabeled"]').click();
    await aggCard.locator('[data-km-model-id="custom/mystery-unlabeled"]').waitFor({ state: "visible" });
    assert.equal(await aggCard.locator('[data-km-cap-unsupported]').count(), 0);

    await capFilters.locator('[data-km-cap-filter="vision"]').click();
    await aggCard.locator(".ai-km-models-toolbar input").fill("智谱");
    await aggCard.locator('[data-km-model-id="glm-5.4"]').waitFor({ state: "visible" });
    assert.equal(await aggCard.locator('[data-km-model-id="ZHIPU/GLM-5.4"]').count(), 0, "看图筛选+智谱搜索只保留刚补标了 vision 的 glm-5.4");
    assert.equal(await aggCard.locator('[data-km-model-id="deepseek/deepseek-r1"]').count(), 0);
    await aggDrawer.locator('button[aria-label="关闭抽屉"]').click();
    await aggDrawer.waitFor({ state: "detached" });

    // 无需刷新页面：原页已挂载的 InlineSlotConfigurator 立即拿到同步后的最新能力与 256K 上下文
    const freshPill = llmCfg.locator('[data-maker-group="OpenAI"] [data-model-id="openai/gpt-5.6-fresh"]');
    await freshPill.waitFor({ state: "visible" });
    assert.match((await freshPill.textContent()) || "", /256K/);

    assert.deepEqual(aggErrors, [], `聚合账号夹具页不应抛错: ${aggErrors.join("; ")}`);
  } finally {
    await aggPage.close();
  }

  assert.equal(
    testProviderPayloads.length,
    testHitsBeforeTypeSafe + manualAccountChecks,
    "未点击检查账号不得自动发起请求",
  );
  assert.deepEqual(pageErrors, [], `桌面端页面不应出现未捕获异常: ${pageErrors.join("; ")}`);

  // ── 8) 非桌面只读端拦截（无桌面会话时偏好设置、KeyManagerDrawer 与 AI 生图均严格只读，0 次请求 /api/ai/providers） ──
  const roContext = await context.browser().newContext({ viewport: { width: 1280, height: 860 } });
  const roPage = await roContext.newPage();
  const roErrors = [];
  const roRegistryRequests = [];
  roPage.on("pageerror", (err) => roErrors.push(err.message));
  try {
    await roContext.route("**/*", async (route) => {
      const req = route.request();
      const url = new URL(req.url());
      const json = (body, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
      if (url.pathname.startsWith("/api/ai/")) {
        roRegistryRequests.push(`${req.method()} ${url.pathname}`);
        return json({ success: false, result: "仅电脑端主窗口可访问", detail: { error_code: "desktop_session_required" } }, 403);
      }
      if (url.pathname === "/api/draw/ai-settings") {
        return json({
          success: true,
          result: {
            can_edit: false,
            registry_revision: 1,
            draw_image: { readiness: "unconfigured", binding_mode: "unbound" },
            draw_edit: { readiness: "unconfigured", binding_mode: "unbound" },
            draw_text: { readiness: "unconfigured", binding_mode: "unbound" },
          },
        });
      }
      if (url.pathname === "/api/draw/state") {
        return json({ success: true, result: savedDrawState });
      }
      if (url.pathname === "/api/system/info") {
        return json({
          success: true,
          result: {
            version: "0.5.0",
            can_edit_operator_settings: false,
            can_write_reference_data: false,
            machine_profiles: { targets: {} },
            mcp: {},
            voice: null,
          },
        });
      }
      if (url.pathname === "/api/ui/material-options") {
        return json({ success: true, result: { power_scale: 1000, materials: [{ name: "椴木", thicknesses: [3], surface: false }] } });
      }
      if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/v1/")) {
        return json({ success: true, result: { approvals: [], items: [], workflows: [], jobs: [] } });
      }
      if (url.origin === new URL(local).origin) return route.continue();
      return route.abort("blockedbyclient");
    });

    await roPage.goto(new URL("/draw", local).href, { waitUntil: "domcontentloaded" });
    await roPage.locator(".ob-board-stage .excalidraw canvas.interactive").waitFor({ state: "visible", timeout: 15_000 });

    // 只读端偏好设置 → 查看模型与密钥抽屉：只读横幅、无添加/清理按钮、0 次请求 /api/ai/*
    await roPage.locator(".ob-side button", { hasText: "偏好设置" }).click();
    await roPage.locator("#settings-ai-models-summary").waitFor({ state: "visible" });
    assert.match((await roPage.locator("#settings-ai-models-summary").textContent()) || "", /电脑端主窗口/);
    await roPage.locator("#settings-open-key-manager-btn").click();
    const roDrawer = roPage.locator('[data-testid="key-manager-drawer-root"]');
    await roDrawer.waitFor({ state: "visible" });
    assert.match((await roDrawer.textContent()) || "", /仅支持在电脑端主窗口修改/);
    assert.equal(await roDrawer.locator("button", { hasText: "添加服务商" }).count(), 0);
    assert.equal(await roDrawer.locator("button", { hasText: "清理旧密钥" }).count(), 0);
    await roDrawer.locator("#ai-km-model-catalog").waitFor({ state: "visible" });
    assert.equal(await roDrawer.locator("#ai-km-catalog-auto-sync").isDisabled(), true, "只读态必须禁用自动更新开关");
    assert.equal(await roDrawer.locator("#ai-km-catalog-sync-btn").isDisabled(), true, "只读态必须禁用立即更新按钮");
    await roDrawer.locator('button[aria-label="关闭抽屉"]').click();
    await roDrawer.waitFor({ state: "detached" });
    await roPage.locator(".settings-modal .mat-modal-close").click();
    await roPage.locator(".settings-modal").waitFor({ state: "detached" });

    // 只读端 AI 生图弹窗：顶部状态条不可编辑，不挂载原地配置器
    await roPage.locator("#draw-ai-generate-btn").click();
    await roPage.locator("#draw-ai-readonly-note").waitFor({ state: "visible" });
    assert.equal(await roPage.locator("#draw-ai-inline-config").count(), 0);
    assert.equal(await roPage.locator("#draw-ai-channel-draw_image").evaluate((el) => el.tagName), "SPAN");
    assert.deepEqual(roRegistryRequests, [], "只读端不得发起 /api/ai/* 读写请求");
    assert.deepEqual(roErrors, [], `只读端页面不应出现未捕获异常: ${roErrors.join("; ")}`);
  } finally {
    await roContext.close();
  }

  console.log("PASS ai-providers.browser.mjs (KeyManagerDrawer + InlineSlotConfigurator + A06/I11/P1-B + Readonly Gate)");
} finally {
  await close();
}

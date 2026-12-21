// 统一模型供应商账本（PR-06）与断言 A06 真实浏览器实测（mock 严格按 Rust 真实序列化 DTO 与 deny_unknown_fields 校验）：
// 1. 扁平 RegistryProviderView 渲染、新增本机匿名网关、草稿测连、刷新模型、严格 UpsertProviderModelInput 补录与数组型能力覆写；
// 2. 编辑已有密钥云端供应商可选择清空密钥（KeyAction::Clear）；清理旧密钥发送真实键名 draw_ai_api_key / jev_api_key；
// 3. 两步旧配置非破坏导入（含 409 import_snapshot_changed 重预览恢复、max_providers=32 上限提示、created_count 展示，绝不改动槽位）；
// 4. 双窗口乐观并发冲突（409 registry_revision_conflict 自动刷新最新账本并提示）；
// 5. 画板 draw_text 处于 disabled 时，底部一句话微调必须报错中止，0 次穿透调用 /api/draw/ai-edit；
// 6. 断言 A06：RegistryRef 改图发送完整 expected_target，遇 409 draw_ai_target_changed 时刷新配置并重弹新目标确认框。
// Run: node scripts/test-frontend-browser.mjs tests/ai-providers.browser.mjs (from repo root)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";
import { FALLBACK_AI_CATALOG } from "../src/aiCatalog.js";

const PNG_8 =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP4z8CAFWEXHbQSACj/P8Fu7N9hAAAAAElFTkSuQmCC";

const VALID_GATEWAY_PRESETS = new Set(["ollama", "magpie", "one_api", "custom_loopback"]);
const VALID_CAPS = new Set(["chat", "tool_use", "vision", "image_gen", "image_edit", "reasoning", "tts", "asr"]);
const VALID_LEGACY_SECRETS = new Set(["draw_ai_api_key", "jev_api_key"]);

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
  // 严格按 Rust RegistrySnapshot + #[serde(flatten)] RegistryProviderView 扁平结构
  let registry = {
    schema_version: 1,
    initialized: true,
    registry_revision: 1,
    providers: [],
    slots: {
      draw_image: { mode: "legacy_standalone" },
      draw_text: { mode: "legacy_standalone" },
      laser_feedback: { mode: "legacy_standalone" },
    },
  };
  let drawStatus = {
    settings: { enabled: true, provider: "openrouter", base_url: "https://openrouter.ai/api/v1", image_model: "", edit_model: "", svg_model: "" },
    has_key: false,
    can_edit: true,
    registry_revision: 1,
    draw_image: { readiness: "unconfigured", binding_mode: "legacy_standalone" },
    draw_edit: { readiness: "unconfigured", binding_mode: "legacy_standalone" },
    draw_text: { readiness: "unconfigured", binding_mode: "legacy_standalone" },
  };
  let importPreviewCalls = 0;
  let importDriftedOnce = false;
  let simulateNextImportLostResponse = false;
  let importIdemReceipts = new Map();
  let simulateNextSlotConflict = false;
  let simulateNextEditDrift = false;
  let simulateNextEditDriftToDisabledText = false;
  let simulateNextEditSlow = false;
  let holdNextSettingsRequest = false;
  let releaseSlowSettings = null;
  let slowSettingsHandlerDone = null;
  let settingsSlowHits = 0;
  let drawStateGetHits = 0;
  const pendingSlowRequests = new Map();
  let aiParseRequests = 0;
  const aiEditPayloads = [];
  const aiGeneratePayloads = [];
  const aiCancelPayloads = [];
  const draftTestPayloads = [];
  const createProviderPayloads = [];
  const updateProviderPayloads = [];
  const importCommitPayloads = [];
  const upsertModelPayloads = [];
  const cleanupPayloads = [];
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
          throw new Error(`Synthetic Tauri command unavailable: ${command}`);
        },
      },
      event: { listen: async () => () => {} },
    };
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "127.0.0.1");
    if (!localStorage.getItem("moss.draw.scene.v1")) localStorage.setItem("moss.draw.scene.v1", initialScene);
  }, { initialScene: INITIAL_SCENE });

  let savedDrawState = { exists: true, scene: INITIAL_SCENE, last_preview: null, form: { material: "椴木", thickness_mm: "3" }, last_accepted_fingerprint: null };
  let pendingVoiceSyncQueue = [];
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
      if (req.method() !== "GET") {
        return json({ success: false, result: "仅支持 GET 请求" }, 405);
      }
      catalogHits += 1;
      return json({ success: true, result: FALLBACK_AI_CATALOG });
    }

    if (url.pathname === "/api/ai/providers") {
      if (req.method() === "GET") {
        const nextVoiceSync = pendingVoiceSyncQueue.length > 0
          ? pendingVoiceSyncQueue.shift()
          : registry.voice_sync;
        if (nextVoiceSync) {
          registry.voice_sync = nextVoiceSync;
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
          if (!validRegions) {
            return json({ success: false, result: `未知 vendor_id: ${b.vendor_id}` }, 400);
          }
          if (b.region_id != null && !validRegions.has(b.region_id)) {
            return json({ success: false, result: `未知 region_id: ${b.region_id}` }, 400);
          }
        }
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
          key_ownership: "registry",
        };
        registry.providers.push(flatItem);
        return json({ success: true, result: { registry_revision: registry.registry_revision, data: flatItem } });
      }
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
          result: "账本已被其他窗口更新",
          detail: { error_code: "registry_revision_conflict", current_revision: registry.registry_revision },
        }, 409);
      }
      if (b.region_id != null && !b.vendor_id) {
        return json({ success: false, result: "传入 region_id 时必须同时指定 vendor_id" }, 400);
      }
      if (b.vendor_id != null) {
        const validRegions = VALID_VENDOR_REGIONS.get(b.vendor_id);
        if (!validRegions || (b.region_id != null && !validRegions.has(b.region_id))) {
          return json({ success: false, result: "非法 vendor_id 或 region_id" }, 400);
        }
      }
      found.name = b.name;
      if (b.vendor_id !== undefined) found.vendor_id = b.vendor_id;
      if (b.region_id !== undefined) found.region_id = b.region_id;
      found.protocol = b.protocol;
      found.gateway_preset = b.gateway_preset ?? null;
      found.enabled = b.enabled;
      found.base_url = b.base_url;
      found.key_requirement = b.key_requirement;
      if (b.key_action?.action === "clear") found.has_key = false;
      if (b.key_action?.action === "set") found.has_key = true;
      registry.registry_revision += 1;
      return json({ success: true, result: { registry_revision: registry.registry_revision, data: found } });
    }
    if (url.pathname === "/api/ai/providers/test") {
      const b = body();
      if (b.draft?.gateway_preset != null && !VALID_GATEWAY_PRESETS.has(b.draft.gateway_preset)) {
        return json({ success: false, result: `未知 gateway_preset: ${b.draft.gateway_preset}` }, 400);
      }
      draftTestPayloads.push(b);
      return json({ success: true, result: { ok: true, http_status: 200, elapsed_ms: 12, message: "连接正常" } });
    }
    if (url.pathname === "/api/ai/providers/cleanup-legacy") {
      const b = body();
      for (const name of b.secret_names || []) {
        if (!VALID_LEGACY_SECRETS.has(name)) {
          return json({ success: false, result: `非法旧密钥键名: ${name}` }, 400);
        }
      }
      cleanupPayloads.push(b);
      return json({
        success: true,
        result: {
          registry_revision: registry.registry_revision,
          deleted_secret_names: ["draw_ai_api_key"],
          skipped_referenced_names: ["jev_api_key"],
        },
      });
    }
    if (url.pathname.endsWith("/models/refresh") && url.pathname.startsWith("/api/ai/providers/")) {
      const pid = decodeURIComponent(url.pathname.split("/")[4]);
      const found = registry.providers.find((p) => p.id === pid);
      if (found) {
        // M2：返回 65 个模型，验证第 61～65 个模型均可通过分页与搜索管理
        found.models = [
          {
            id: "flux-local",
            display_name: "Flux Local",
            detected_capabilities: ["image_gen", "image_edit"],
            capability_overrides: null,
          },
          ...Array.from({ length: 64 }, (_, i) => ({
            id: `model-${String(i + 2).padStart(3, "0")}`,
            display_name: null,
            detected_capabilities: ["chat"],
            capability_overrides: null,
          })),
        ];
        registry.registry_revision += 1;
      }
      return json({
        success: true,
        result: { registry_revision: registry.registry_revision, partial_refresh: false, discovered_count: found?.models?.length || 0, provider: found },
      });
    }
    if (url.pathname.includes("/models/") && url.pathname.startsWith("/api/ai/providers/")) {
      const parts = url.pathname.split("/");
      const pid = decodeURIComponent(parts[4]);
      const mid = decodeURIComponent(parts[6]);
      const found = registry.providers.find((p) => p.id === pid);
      if (found && req.method() === "PUT") {
        const b = body();
        // 严格模拟 Rust #[serde(deny_unknown_fields)] UpsertProviderModelInput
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
        const entry = {
          id: mid,
          display_name: b.display_name ?? null,
          detected_capabilities: idx >= 0 ? found.models[idx].detected_capabilities : [],
          capability_overrides: b.capability_overrides ?? null,
        };
        if (idx >= 0) found.models[idx] = entry;
        else found.models.push(entry);
        registry.registry_revision += 1;
        return json({ success: true, result: { registry_revision: registry.registry_revision, data: found } });
      }
    }
    if (url.pathname === "/api/ai/providers/import-legacy") {
      const b = body();
      if (b.dry_run) {
        importPreviewCalls += 1;
        return json({
          success: true,
          result: {
            preview_token: `tok-${importPreviewCalls}`,
            registry_revision: registry.registry_revision,
            max_providers: 32,
            exceeds_limit_count: 1,
            conflicts: [],
            candidates: [
              {
                candidate_id: "cand-draw",
                suggested_name: "旧画板百炼",
                protocol: "dashscope",
                base_url: "https://relay.example/tenant-a/compatible-mode/v1",
                has_key: true,
                already_imported: false,
              },
            ],
          },
        });
      }
      importCommitPayloads.push(b);
      if (importIdemReceipts.has(b.import_idempotency_key)) {
        const saved = importIdemReceipts.get(b.import_idempotency_key);
        return json({ success: true, result: { ...saved, idempotent_replay: true } });
      }
      if (!importDriftedOnce) {
        importDriftedOnce = true;
        return json({
          success: false,
          result: "旧配置在预览后已变化，请重新预览",
          detail: { error_code: "import_snapshot_changed" },
        }, 409);
      }
      registry.registry_revision += 1;
      registry.providers.push({
        id: "p_imported_ds",
        name: "旧画板百炼",
        protocol: "dashscope",
        gateway_preset: null,
        enabled: true,
        base_url: "https://relay.example/tenant-a/compatible-mode/v1",
        binding_scope: {
          protocol: "dashscope",
          canonical_origin: "https://relay.example:443",
          approved_service_path_prefix: "/tenant-a",
        },
        key_requirement: "required",
        key_revision: 1,
        models: [{ id: "qwen-image-edit", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null }],
        has_key: true,
        key_ownership: "registry",
      });
      const receipt = {
        registry_revision: registry.registry_revision,
        created_provider_ids: ["p_imported_ds"],
        created_count: 1,
        idempotent_replay: false,
      };
      importIdemReceipts.set(b.import_idempotency_key, receipt);
      if (simulateNextImportLostResponse) {
        simulateNextImportLostResponse = false;
        return route.abort("failed");
      }
      return json({ success: true, result: receipt });
    }
    if (url.pathname.startsWith("/api/ai/slots/")) {
      const slot = url.pathname.split("/").pop();
      const b = body();
      if (simulateNextSlotConflict) {
        simulateNextSlotConflict = false;
        registry.registry_revision += 5;
        return json({
          success: false,
          result: "账本已被其他窗口更新",
          detail: { error_code: "registry_revision_conflict", current_revision: registry.registry_revision },
        }, 409);
      }
      registry.slots[slot] = b.binding;
      registry.registry_revision += 1;
      if (slot === "draw_image") {
        if (b.binding?.mode === "registry_ref") {
          drawStatus = {
            ...drawStatus,
            registry_revision: registry.registry_revision,
            draw_image: {
              readiness: "ready",
              binding_mode: "registry_ref",
              provider_id: b.binding.provider_id,
              model: b.binding.model_id,
            },
          };
        } else {
          drawStatus = {
            ...drawStatus,
            registry_revision: registry.registry_revision,
            draw_image: { readiness: "unconfigured", binding_mode: "legacy_standalone" },
          };
        }
      }
      return json({ success: true, result: { registry_revision: registry.registry_revision } });
    }
    if (url.pathname === "/api/draw/ai-settings") {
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
      // 模拟慢上游，等待测试点击取消按钮后立即放行收尾（带兜底上限防卡死）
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
            reason: "供应商「本机 Ollama」已停用",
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
      return json({ success: true, result: { version: "0.5.0", can_edit_operator_settings: true, can_write_reference_data: true, machine_profiles: { targets: {} }, mcp: {}, voice: { mode: "official" } } });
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

  // 1) 打开 AI 生图弹窗 → 切到「供应商账本」页，新增本机匿名网关（验证 Magpie 3425）、测连、刷新模型、严格补录模型与数组覆写能力
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-tab-registry").waitFor({ state: "visible" });
  await page.locator("#draw-ai-tab-registry").click();
  await page.locator("#ai-provider-registry-panel").waitFor({ state: "visible" });
  assert.equal(await page.locator("#ai-reg-accounts-pane").isVisible(), true, "默认应显示「我的账号」分区");
  assert.equal(await page.locator("#ai-reg-slots").isVisible(), false, "默认应隐藏「功能模型分配」分区");

  await page.locator("#ai-reg-add-btn").click();
  await page.locator("#ai-reg-name").fill("本机 Magpie");
  await page.locator("#ai-reg-protocol").selectOption("local_gateway");
  await page.locator("#ai-reg-gateway-preset").selectOption("magpie");
  assert.equal(await page.locator("#ai-reg-base-url").inputValue(), "http://127.0.0.1:3425/v1");
  await page.locator("#ai-reg-test-draft-btn").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  assert.equal(draftTestPayloads.length, 1);
  assert.equal(draftTestPayloads[0].draft.gateway_preset, "magpie");

  await page.locator("#ai-reg-save-btn").click();
  await page.locator('[data-provider-id="p_1"]').waitFor({ state: "visible" });
  await page.locator('[data-provider-more="p_1"]').click();
  await page.locator('[data-provider-id="p_1"] button', { hasText: "刷新模型" }).click();
  await page.locator("#ai-reg-catalog").waitFor({ state: "visible" });
  assert.match(await page.locator("#ai-reg-catalog").textContent(), /flux-local/);

  // M2：验证分页与搜索可触达第 65 个模型
  await page.locator("#ai-reg-catalog-next").click();
  await page.locator('#ai-reg-catalog [data-model-id="model-065"]').waitFor({ state: "visible" });
  await page.locator("#ai-reg-model-search").fill("model-065");
  assert.equal(await page.locator("#ai-reg-catalog .ai-registry-model-row").count(), 1);
  await page.locator("#ai-reg-model-search").fill("");

  // 手工补录模型 + 能力标签数组覆写（严格拒绝 detected_capabilities 与非数组覆写）
  await page.locator("#ai-reg-manual-model-id").fill("qwen2.5-custom");
  await page.locator("#ai-reg-add-model-btn").click();
  await page.locator("#ai-reg-model-search").fill("qwen2.5-custom");
  await page.locator("#ai-reg-catalog code", { hasText: "qwen2.5-custom" }).waitFor({ state: "visible" });
  assert.equal(upsertModelPayloads.length, 1);
  assert.deepEqual(upsertModelPayloads[0].body.capability_overrides, ["chat"]);
  assert.equal("detected_capabilities" in upsertModelPayloads[0].body, false);

  // 2) 两步旧配置导入：先展开「维护 ▾」；校验旧副本安全边界说明（I14）、遇 409 重预览恢复、以及真实 UI 重试同幂等键返回 idempotent_replay=true 不重复建项
  await page.locator("#ai-reg-maintenance-toggle").click();
  await page.locator("#ai-reg-import-btn").click();
  await page.locator("#ai-reg-import-wizard").waitFor({ state: "visible" });
  const secNote = await page.locator("#ai-reg-import-security-note").textContent();
  assert.match(secNote, /旧 Jev 密钥副本/);
  assert.match(secNote, /降级/);
  assert.match(await page.locator("#ai-reg-import-limit-warn").textContent(), /32 条上限/);
  await page.locator("#ai-reg-import-commit").click();
  await page.locator("#ai-reg-import-repreview").waitFor({ state: "visible" });
  await page.locator("#ai-reg-import-repreview").click();
  await page.locator("#ai-reg-import-commit").waitFor({ state: "visible" });
  // I14：模拟服务端已提交并记录幂等回执但响应在网络上丢失，用户直接在界面再次点击「确认导入」重发同一幂等键
  simulateNextImportLostResponse = true;
  await page.locator("#ai-reg-import-commit").click();
  await page.locator("#ai-reg-error").waitFor({ state: "visible" });
  await page.locator("#ai-reg-import-commit").click();
  await page.locator('[data-provider-id="p_imported_ds"]').waitFor({ state: "visible" });
  assert.match(await page.locator("#ai-reg-message").textContent(), /新增 1 项.*幂等重放/);
  assert.equal(importCommitPayloads.length, 3);
  assert.equal(
    importCommitPayloads[1].import_idempotency_key,
    importCommitPayloads[2].import_idempotency_key,
    "I14: UI 响应丢失后重试必须携带完全相同的 import_idempotency_key",
  );
  assert.equal(registry.providers.length, 2, "相同幂等键重试不得重复创建供应商");
  assert.equal(registry.slots.draw_image.mode, "legacy_standalone", "旧配置导入绝不得自动切换槽位");

  // B2 + I4：编辑已有密钥的云端百炼供应商 → 填新密钥再切回 keep/clear 与改地址时，绝不得把隐藏密钥落盘或外发；
  // 且打开编辑表单后若后台仅其他内容推进版本（目标未变）：首次保存仍携带旧版本触发 409，随后同步版本并允许二次点击保存成功
  await page.locator('[data-provider-id="p_imported_ds"] button', { hasText: "编辑" }).click();
  await page.locator("#ai-reg-key-action").waitFor({ state: "visible" });
  const keyActionOpts = await page.locator("#ai-reg-key-action option").evaluateAll((els) => els.map((e) => e.value));
  assert.ok(keyActionOpts.includes("clear"), "编辑已有密钥的云端供应商必须允许选择清空密钥");
  await page.locator("#ai-reg-key-action").selectOption("set");
  await page.locator("#ai-reg-api-key").fill("hidden-secret-must-not-leak");
  await page.locator("#ai-reg-key-action").selectOption("keep");
  await page.locator("#ai-reg-save-btn").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  assert.equal(updateProviderPayloads.length, 1);
  assert.deepEqual(updateProviderPayloads[0].body.key_action, { action: "keep" }, "B2: 切回 keep 后绝不得把残留草稿密钥当成 set 保存");

  // B2 测连分支 + I4 冲突后可正常重试：先改 clear + 改址测草稿（api_key 必须为 null），再切回合法地址并在后台推进版本
  await page.locator('[data-provider-id="p_imported_ds"] button', { hasText: "编辑" }).click();
  const baseRevWhenOpened = registry.registry_revision;
  await page.locator("#ai-reg-key-action").selectOption("set");
  await page.locator("#ai-reg-api-key").fill("hidden-secret-for-test-draft");
  await page.locator("#ai-reg-key-action").selectOption("clear");
  await page.locator("#ai-reg-base-url").fill("https://relay.example/tenant-other/compatible-mode/v1");
  await page.locator("#ai-reg-test-draft-btn").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  const lastDraftTest = draftTestPayloads[draftTestPayloads.length - 1];
  assert.equal(lastDraftTest.draft.api_key, null, "B2: 离开 set 或改址后草稿测连绝不得外发隐藏密钥");
  // 切回原地址+保留原密钥，仅修改名称；模拟另一窗口修改了其他槽位使账本版本 +3（当前目标指纹未变）
  await page.locator("#ai-reg-base-url").fill("https://relay.example/tenant-a/compatible-mode/v1");
  await page.locator("#ai-reg-key-action").selectOption("keep");
  await page.locator("#ai-reg-name").fill("旧画板百炼（改名）");
  registry.registry_revision += 3;
  const bumpedRev = registry.registry_revision;
  await page.locator("#ai-reg-save-btn").click();
  await page.locator("#ai-reg-error").waitFor({ state: "visible" });
  assert.equal(
    updateProviderPayloads[updateProviderPayloads.length - 1].body.expected_registry_revision,
    baseRevWhenOpened,
    "I4: 首次保存必须携带打开表单时的基准修订号触发 409",
  );
  // 二次点击保存必须使用同步后的最新修订号并成功提交（验证 I4 不卡死）
  await page.locator("#ai-reg-save-btn").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  assert.equal(
    updateProviderPayloads[updateProviderPayloads.length - 1].body.expected_registry_revision,
    bumpedRev,
    "I4: 目标未变化时冲突刷新后再次保存应携带最新修订号成功提交",
  );

  // 清理未引用旧密钥 → 发送真实键名 draw_ai_api_key / jev_api_key 并正确展示结果
  await page.locator("#ai-reg-cleanup-btn").click();
  const confirmCleanup = page.locator('[role="alertdialog"], [role="dialog"]').last();
  await confirmCleanup.waitFor({ state: "visible" });
  await confirmCleanup.locator("button", { hasText: "确认清理" }).click();
  await page.locator("#ai-reg-message", { hasText: "draw_ai_api_key" }).waitFor({ state: "visible" });
  assert.deepEqual(cleanupPayloads[0].secret_names, ["draw_ai_api_key", "jev_api_key"]);

  // 3) 双窗口乐观并发冲突：模拟 409 registry_revision_conflict → 界面提示并自动拉取最新 revision
  simulateNextSlotConflict = true;
  await page.locator("#ai-reg-view-slots").click();
  assert.equal(await page.locator("#ai-reg-accounts-pane").isVisible(), false, "切到「功能模型分配」后应隐藏「我的账号」");
  assert.equal(await page.locator("#ai-slot-editor-draw_image").isVisible(), false, "未展开前编辑区必须真正隐藏");
  await page.locator("#ai-slot-toggle-draw_image").click();
  assert.equal(await page.locator("#ai-slot-editor-draw_image").isVisible(), true, "点击展开后编辑区应可见");
  await page.locator("#ai-slot-mode-draw_image").selectOption("registry_ref");
  await page.locator("#ai-slot-provider-draw_image").selectOption("p_1");
  await page.locator("#ai-slot-model-draw_image").fill("flux-local");
  await page.locator("#ai-slot-save-draw_image").click();
  await page.locator("#ai-reg-error").waitFor({ state: "visible" });
  assert.match(await page.locator("#ai-reg-error").textContent(), /另一窗口/);

  // 关闭弹窗，测试底部浮条两个核心安全场景
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "hidden" });

  const canvasBox = await page.locator(".ob-board-stage .excalidraw canvas.interactive").boundingBox();
  await page.mouse.click(canvasBox.x + 660, canvasBox.y + 200);
  await page.locator(".draw-ai-bar").waitFor({ state: "visible", timeout: 10_000 });

  async function assertDrawTextDisabled() {
    const dialogs = page.locator('[role="dialog"]:visible, [role="alertdialog"]:visible');
    const status = page.locator('.draw-status-pill[role="status"]');
    await status.filter({ hasText: /已停用/ }).or(dialogs).first().waitFor({ state: "visible", timeout: 5_000 });
    assert.equal(await dialogs.count(), 0, "draw_text 停用时不应弹出上传确认框");
    assert.match(await status.innerText(), /已停用/);
    assert.equal(aiParseRequests, 0, "draw_text 停用时不应调用 ai-parse-instruction");
  }

  // 4) draw_text=disabled 时提交自然语言指令：必须报错中止，0 次穿透调用 /api/draw/ai-edit
  drawStatus = {
    ...drawStatus,
    registry_revision: 10,
    draw_text: {
      readiness: "disabled",
      binding_mode: "registry_ref",
      provider_id: "p_1",
      provider_name: "本机 Ollama",
      reason: "供应商「本机 Ollama」已停用",
    },
    draw_edit: {
      readiness: "ready",
      binding_mode: "registry_ref",
      provider_id: "p_imported_ds",
      provider_name: "旧画板百炼",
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

  // 5) 断言 A06：draw_text=unconfigured、draw_edit=registry_ref(tenant-a) → 遇 409 draw_ai_target_changed 刷新并重弹 /tenant-b 确认框
  drawStatus = {
    ...drawStatus,
    draw_text: { readiness: "unconfigured", binding_mode: "legacy_standalone" },
  };
  simulateNextEditDrift = true;
  await page.locator(".draw-ai-bar-input").fill("给它戴顶草帽");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  const dialog = page.locator('[role="alertdialog"], [role="dialog"]').last();
  await dialog.waitFor({ state: "visible", timeout: 5_000 });
  assert.match(await dialog.textContent(), /\/tenant-a/);
  await dialog.locator("button", { hasText: "发送并修改" }).click();

  await page.locator("text=目标服务已变更").waitFor({ state: "visible", timeout: 5_000 });
  const dialog2 = page.locator('[role="alertdialog"], [role="dialog"]').last();
  assert.match(await dialog2.textContent(), /\/tenant-b/);
  await dialog2.locator("button", { hasText: "发送并修改" }).click();

  const deadline = Date.now() + 5_000;
  while (aiEditPayloads.length < 2 && Date.now() < deadline) {
    await page.waitForTimeout(60);
  }
  assert.equal(aiEditPayloads.length, 2);
  assert.equal(aiEditPayloads[0].expected_target.binding_scope.approved_service_path_prefix, "/tenant-a");
  assert.equal(aiEditPayloads[0].expected_target.registry_revision, 10);
  assert.equal(aiEditPayloads[1].expected_target.binding_scope.approved_service_path_prefix, "/tenant-b");
  assert.equal(aiEditPayloads[1].expected_target.registry_revision, 11);

  // 6) I11：409 刷新后发现 draw_text 变为 disabled → 必须直接报错中止，0 次第二次上传
  simulateNextEditDriftToDisabledText = true;
  await page.locator(".draw-ai-bar-input").fill("再加一点边框");
  await page.locator(".draw-ai-bar-form button[type='submit']").click();
  await assertDrawTextDisabled();
  assert.equal(aiEditPayloads.length, 3, "I11: 409 刷新发现 draw_text 停用后绝不得再次发起 ai-edit 上传");

  // 7) I14：模拟降级回旧版本（/api/draw/ai-settings 不含 draw_image/draw_text 四态字段）再升回新版，核对槽位绑定与四态就绪度完整恢复
  const savedV2Status = structuredClone(drawStatus);
  drawStatus = {
    settings: {
      enabled: true,
      provider: "openrouter",
      base_url: "https://openrouter.ai/api/v1",
      image_model: "openai/gpt-image-1",
      edit_model: "",
      svg_model: "",
    },
    has_key: true,
    can_edit: true,
  };
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "hidden" });

  // 恢复新版四态响应并再次打开弹窗与账本面板，核对原供应商与通道状态完整保留
  drawStatus = savedV2Status;
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await page.locator("#draw-ai-tab-registry").click();
  await page.locator('[data-provider-id="p_imported_ds"]').waitFor({ state: "visible" });
  assert.equal(await page.locator("#ai-slot-mode-draw_image").inputValue(), "legacy_standalone");

  // 8) Phase 3：为 draw_image 槽位选择 chat_multimodal 生图方言并持久化到 extras.image_dialect
  await page.locator("#ai-reg-view-slots").click();
  await page.locator("#ai-slot-toggle-draw_image").click();
  await page.locator("#ai-slot-mode-draw_image").selectOption("registry_ref");
  await page.locator("#ai-slot-provider-draw_image").selectOption("p_1");
  await page.locator("#ai-slot-model-draw_image").fill("flux-chat-img");
  await page.locator("#ai-slot-dialect-draw_image").selectOption("chat_multimodal");
  await page.locator("#ai-slot-save-draw_image").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  assert.equal(registry.slots.draw_image?.extras?.image_dialect, "chat_multimodal");

  // 9) Phase 3：切回「生成」页发起生成，点击「取消」按钮必须真实调用 POST /api/draw/ai-cancel 并携带同一 request_id
  await page.locator("#draw-ai-tab-generate").click();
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
  assert.match(await page.locator("#draw-ai-message").textContent(), /已取消等待/);
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "hidden" });

  // 10) Phase 3 选中浮条取消闭环：在慢 /api/draw/ai-edit 期间点击 #draw-ai-bar-cancel 必须发送同一 request_id 的 /api/draw/ai-cancel
  drawStatus = {
    ...drawStatus,
    draw_text: { readiness: "unconfigured", binding_mode: "legacy_standalone" },
    draw_edit: {
      readiness: "ready",
      binding_mode: "registry_ref",
      provider_id: "p_imported_ds",
      provider_name: "旧画板百炼",
      protocol: "dashscope",
      model: "qwen-image-edit",
      binding_scope: {
        protocol: "dashscope",
        canonical_origin: "https://relay.example:443",
        approved_service_path_prefix: "/tenant-b",
      },
    },
  };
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
  assert.equal(aiEditPayloads.length, prevEditCount + 1, "应发起 1 次慢 ai-edit");
  assert.equal(aiCancelPayloads.length, prevCancelCount + 1, "点击浮条取消必须调用 /api/draw/ai-cancel");
  assert.equal(
    aiCancelPayloads[prevCancelCount].request_id,
    aiEditPayloads[prevEditCount].request_id,
    "浮条取消必须携带同一次 ai-edit 的 request_id",
  );

  // 10a) P1-B 回归：慢 /api/draw/ai-settings 空窗期间点击 #draw-ai-bar-cancel，必须立即取消且 0 次发起付费 /api/draw/ai-edit
  const editCountBeforeSlowSettings = aiEditPayloads.length;
  const parseCountBeforeSlowSettings = aiParseRequests;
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
  assert.equal(settingsSlowHits, 1, "应进入慢 /api/draw/ai-settings 请求");
  await page.locator("#draw-ai-bar-cancel").click();
  await page.locator("#draw-ai-bar-cancel").waitFor({ state: "hidden", timeout: 5_000 });
  assert.match(await page.locator('.draw-status-pill[role="status"]').innerText(), /已取消/);
  assert.equal(typeof releaseSlowSettings, "function", "应捕获慢 /api/draw/ai-settings 放行回调");
  releaseSlowSettings();
  releaseSlowSettings = null;
  await Promise.all([slowSettingsBrowserSettled, slowSettingsHandlerDone]);
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(aiEditPayloads.length, editCountBeforeSlowSettings, "读取设置期间取消绝不得继续发起付费 /api/draw/ai-edit");
  assert.equal(aiParseRequests, parseCountBeforeSlowSettings, "读取设置期间取消不应发 parse 请求");

  // 10b) P1-B 回归：取消进行中的慢改图后立刻发起新一轮，旧流程收尾绝不得清空新一轮的取消按钮或覆写状态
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
  // 取消第一轮并立刻发起第二轮慢 ai-edit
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
    await page.locator('.draw-status-pill[role="status"]').innerText(),
    /正在进行云端语义重绘/,
    "旧流程取消文案绝不得覆盖新一轮的进行中状态",
  );
  // 再取消第二轮，验证收到的 ai-cancel 携带的是第二轮的新 request_id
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

  // 11) Phase 4：验证语音 5 槽已开放绑定、voice_llm 本机→云端单层备用强制勾选出网确认、voice_tts 音色/语速透传，且非文本槽绝无备用控件
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await page.locator("#draw-ai-tab-registry").click();
  await page.locator('[data-provider-id="p_imported_ds"]').waitFor({ state: "visible" });
  await page.locator("#ai-reg-view-slots").click();
  await page.locator("#ai-slot-toggle-voice_llm").click();
  await page.locator("#ai-slot-mode-voice_llm").waitFor({ state: "visible" });
  assert.equal(await page.locator("#ai-slot-fallback-provider-draw_image").count(), 0, "draw_image 不应提供备用控件");
  assert.equal(await page.locator("#ai-slot-fallback-provider-voice_vision").count(), 0, "voice_vision 不应提供备用控件");
  assert.equal(await page.locator("#ai-slot-fallback-provider-voice_tts").count(), 0, "voice_tts 不应提供备用控件");

  // 绑定 voice_llm：主槽本机网关 p_1 + 备用云端 p_imported_ds；未勾选出网确认时必须拦截
  await page.locator("#ai-slot-mode-voice_llm").selectOption("registry_ref");
  await page.locator("#ai-slot-provider-voice_llm").selectOption("p_1");
  await page.locator("#ai-slot-model-voice_llm").fill("qwen2.5:7b");
  await page.locator("#ai-slot-card-voice_llm .ai-registry-fallback-fold > summary").click();
  await page.locator("#ai-slot-fallback-provider-voice_llm").selectOption("p_imported_ds");
  await page.locator("#ai-slot-fallback-model-voice_llm").fill("qwen-plus");
  await page.locator("#ai-slot-fallback-egress-voice_llm").waitFor({ state: "visible" });
  await page.locator("#ai-slot-save-voice_llm").click();
  await page.locator("#ai-reg-error").waitFor({ state: "visible" });
  assert.match(await page.locator("#ai-reg-error").textContent(), /出网确认/);
  assert.equal(registry.slots.voice_llm, undefined, "未确认本机切云端出网时不应写入槽位");

  await page.locator("#ai-slot-fallback-egress-voice_llm").check();
  await page.locator("#ai-slot-save-voice_llm").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  assert.equal(registry.slots.voice_llm?.mode, "registry_ref");
  assert.equal(registry.slots.voice_llm?.fallback?.provider_id, "p_imported_ds");
  assert.equal(registry.slots.voice_llm?.fallback?.model_id, "qwen-plus");
  assert.equal(registry.slots.voice_llm?.fallback?.cloud_egress_confirmed, true);

  // 绑定 voice_tts：校验支持调语速模型的音色与语速 extras 透传，以及 qwen3-tts-flash 固定语速禁用态与提示
  await page.locator("#ai-slot-toggle-voice_tts").click();
  await page.locator("#ai-slot-mode-voice_tts").selectOption("registry_ref");
  await page.locator("#ai-slot-provider-voice_tts").selectOption("p_imported_ds");
  await page.locator("#ai-slot-model-voice_tts").fill("qwen-audio-3.1-tts-flash");
  await page.locator("#ai-slot-voice-voice_tts").fill("longanhuan_v3.1");
  await page.locator("#ai-slot-speed-voice_tts").fill("1.2");
  await page.locator("#ai-slot-save-voice_tts").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  assert.equal(registry.slots.voice_tts?.extras?.voice, "longanhuan_v3.1");
  assert.equal(registry.slots.voice_tts?.extras?.speed, 1.2);

  await page.locator("#ai-slot-model-voice_tts").fill("qwen3-tts-flash");
  assert.equal(
    await page.locator("#ai-slot-speed-voice_tts").isDisabled(),
    true,
    "百炼 qwen3-tts-flash 不支持语速调节，语速输入框须处于禁用态",
  );
  await page.locator("#ai-slot-tts-note-voice_tts").waitFor({ state: "visible" });
  assert.match(
    (await page.locator("#ai-slot-tts-note-voice_tts").textContent()) || "",
    /语速调节不生效/,
  );
  await page.locator("#ai-slot-reset-voice_tts").click();

  // 12) P0 第 2/3 轮前端轮询回归：
  // 12a) pending 期间持续轮询（至少 2 次同修订号 pending → 第 3 次落地）且绝不覆盖用户正在其他槽位输入的未保存草稿；
  const pendingRev = registry.registry_revision + 1;
  pendingVoiceSyncQueue = [
    {
      saved_registry_revision: pendingRev,
      applied_voice_registry_revision: registry.registry_revision,
      applied_mode: "pending",
      revoked_slots: [],
    },
    {
      saved_registry_revision: pendingRev,
      applied_voice_registry_revision: registry.registry_revision,
      applied_mode: "pending",
      revoked_slots: [],
    },
    {
      saved_registry_revision: pendingRev,
      applied_voice_registry_revision: registry.registry_revision,
      applied_mode: "pending",
      revoked_slots: [],
    },
    {
      saved_registry_revision: pendingRev,
      applied_voice_registry_revision: pendingRev,
      applied_mode: "hot_swapped_with_revoked",
      last_sync_error: "voice_llm: 供应商已停用",
      revoked_slots: ["voice_llm"],
    },
  ];
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "hidden" });
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await page.locator("#draw-ai-tab-registry").click();
  await page.locator("#ai-reg-voice-sync-pending").waitFor({ state: "visible", timeout: 5_000 });
  await page.locator("#ai-reg-view-slots").click();
  await page.locator("#ai-slot-toggle-voice_tts").click();
  // 在 pending 轮询期间修改 voice_tts 的未保存草稿，验证多轮轮询及最终落地均不会把用户输入重置回去，且显示「未保存」提示
  await page.locator("#ai-slot-model-voice_tts").fill("unsaved-draft-during-pending");
  await page.locator("#ai-slot-card-voice_tts .ai-registry-dirty-chip").waitFor({ state: "visible", timeout: 5_000 });
  await page.locator("#ai-reg-voice-sync-notice").waitFor({ state: "visible", timeout: 8_000 });
  assert.equal(await page.locator("#ai-reg-voice-sync-pending").count(), 0, "同步落地后 pending 提示必须消失");
  const syncNoticeText = await page.locator("#ai-reg-voice-sync-notice").textContent();
  assert.match(syncNoticeText || "", /voice_llm/, "最终提示必须展示已阻断的 voice_llm 槽位");
  assert.equal(pendingVoiceSyncQueue.length, 0, "必须完成全部轮询直至离开 pending");
  assert.equal(
    await page.locator("#ai-slot-model-voice_tts").inputValue(),
    "unsaved-draft-during-pending",
    "pending 持续轮询与落地绝不得覆盖用户在槽位输入框里的未保存草稿",
  );

  // 12b) 60 秒超时后点击“立即刷新”必须重启轮询链（即使首次刷新仍返回同修订号 pending，后续轮询仍能等到最终态）
  const timeoutRev = pendingRev + 1;
  await page.evaluate(() => {
    const origNow = Date.now.bind(Date);
    let offset = 0;
    window.__mossTestAdvanceNow = (ms) => {
      offset += ms;
    };
    Date.now = () => origNow() + offset;
  });
  pendingVoiceSyncQueue = [
    {
      saved_registry_revision: timeoutRev,
      applied_voice_registry_revision: pendingRev,
      applied_mode: "pending",
      revoked_slots: [],
    },
  ];
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "hidden" });
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await page.locator("#draw-ai-tab-registry").click();
  await page.locator("#ai-reg-voice-sync-pending").waitFor({ state: "visible", timeout: 5_000 });
  // 推进虚拟时钟超过 60s，触发超时并显示“立即刷新”按钮
  await page.evaluate(() => window.__mossTestAdvanceNow(61_000));
  await page.locator("#ai-reg-voice-sync-retry").waitFor({ state: "visible", timeout: 5_000 });
  // 准备重试响应：第 1 次（点击立即刷新触发）与第 2 次（重启的轮询链）仍返同修订号 pending，第 3 次返最终态
  pendingVoiceSyncQueue = [
    {
      saved_registry_revision: timeoutRev,
      applied_voice_registry_revision: pendingRev,
      applied_mode: "pending",
      revoked_slots: [],
    },
    {
      saved_registry_revision: timeoutRev,
      applied_voice_registry_revision: pendingRev,
      applied_mode: "pending",
      revoked_slots: [],
    },
    {
      saved_registry_revision: timeoutRev,
      applied_voice_registry_revision: timeoutRev,
      applied_mode: "hot_swapped_with_revoked",
      last_sync_error: "voice_asr: 供应商已停用",
      revoked_slots: ["voice_asr"],
    },
  ];
  await page.locator("#ai-reg-voice-sync-retry").click();
  await page.locator("#ai-reg-voice-sync-notice").waitFor({ state: "visible", timeout: 8_000 });
  assert.equal(await page.locator("#ai-reg-voice-sync-pending").count(), 0, "重试收敛后 pending 提示必须消失");
  const retryNoticeText = await page.locator("#ai-reg-voice-sync-notice").textContent();
  assert.match(retryNoticeText || "", /voice_asr/, "重试后轮询链必须收敛到最终态并展示 voice_asr");
  assert.equal(pendingVoiceSyncQueue.length, 0, "点击立即刷新后必须继续完成后续轮询而非卡死");

  // 13) 跨页直达跳转 + 取消修改 + 关闭重置标签回归：
  // 13a) 改草稿 → 点「取消修改」应恢复原值并清除「未保存」标记
  await page.locator("#ai-reg-view-slots").click();
  await page.locator("#ai-slot-toggle-voice_tts").click();
  const originalTtsModel = await page.locator("#ai-slot-model-voice_tts").inputValue();
  await page.locator("#ai-slot-model-voice_tts").fill("temp-edit-to-reset");
  await page.locator("#ai-slot-card-voice_tts .ai-registry-dirty-chip").waitFor({ state: "visible", timeout: 5_000 });
  await page.locator("#ai-slot-reset-voice_tts").click();
  assert.equal(
    await page.locator("#ai-slot-model-voice_tts").inputValue(),
    originalTtsModel,
    "点击取消修改后输入框值必须恢复为原值",
  );
  assert.equal(
    await page.locator("#ai-slot-card-voice_tts .ai-registry-dirty-chip").count(),
    0,
    "点击取消修改后应清除「未保存」标记",
  );
  // 13b) 关闭弹窗后重新通过事件直达：先确认未展开态，再验证直达切页、隐藏「我的账号」并展开指定行
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "hidden" });
  await page.evaluate(() => {
    sessionStorage.setItem("moss_ai_registry_goto", JSON.stringify({ slot: "voice_tts", view: "slots" }));
    window.dispatchEvent(new CustomEvent("moss:ai-registry-goto", { detail: { slot: "voice_tts", view: "slots" } }));
  });
  await page.locator("#ai-slot-editor-voice_tts").waitFor({ state: "visible", timeout: 5_000 });
  assert.equal(await page.locator("#ai-reg-view-slots").getAttribute("aria-selected"), "true");
  assert.equal(await page.locator("#ai-reg-accounts-pane").isVisible(), false);
  assert.equal(await page.locator("#ai-slot-toggle-voice_tts").getAttribute("aria-expanded"), "true");
  // 13c) 弹窗已打开时再次派发另一槽位跳转事件（纯 detail 兜底），应立即切到对应行
  await page.evaluate(() => {
    window.dispatchEvent(new CustomEvent("moss:ai-registry-goto", { detail: { slot: "draw_image", view: "slots" } }));
  });
  await page.locator("#ai-slot-editor-draw_image").waitFor({ state: "visible", timeout: 5_000 });
  assert.equal(await page.locator("#ai-slot-toggle-draw_image").getAttribute("aria-expanded"), "true");
  assert.equal(await page.locator("#ai-slot-editor-voice_tts").isVisible(), false, "切到 draw_image 后 voice_tts 应收起");
  // 13d) 关闭后普通重开应回到「生成」页而非停在「账号与模型」
  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "hidden" });
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-ai-tab-generate").getAttribute("aria-selected"), "true");

  // 14) 第 5 批：GET /api/ai-providers/catalog 驱动三入口（选厂商 / 只粘 Key / 只粘地址）+ 确认前零联网 + 保存后兼容槽位一键跳转
  assert.ok(catalogHits >= 1, "打开账本面板后应拉取 GET /api/ai-providers/catalog");
  assert.equal(createProviderPayloads[0]?.vendor_id, "magpie", "步骤 1 新增 Magpie 应携带 vendor_id=magpie");
  assert.equal(createProviderPayloads[0]?.region_id, "loopback", "步骤 1 新增 Magpie 应携带 region_id=loopback");

  await page.locator("#draw-ai-tab-registry").click();
  await page.locator("#ai-reg-add-btn").click();
  await page.locator("#ai-reg-entry-modes").waitFor({ state: "visible" });

  // 14a) 入口 1「选厂商」：点选多区域百炼 → 切换不同源站区域自动联动地址、Key 占位符，并清空跨源站草稿 api_key
  await page.locator("#ai-reg-vendor-dashscope").click();
  await page.locator("#ai-reg-region").waitFor({ state: "visible" });
  assert.equal(
    await page.locator("#ai-reg-base-url").inputValue(),
    "https://dashscope.aliyuncs.com/compatible-mode/v1",
  );
  await page.locator("#ai-reg-api-key").fill("sk-cn-temp");
  await page.locator("#ai-reg-region").selectOption("intl_singapore");
  assert.equal(
    await page.locator("#ai-reg-base-url").inputValue(),
    "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
  );
  assert.equal(
    await page.locator("#ai-reg-api-key").inputValue(),
    "",
    "Nit #6: 切换到不同源站区域时必须清空已填草稿密钥",
  );
  assert.equal(await page.locator("#ai-reg-api-key").getAttribute("placeholder"), "sk-...");
  await page.locator("#ai-reg-region").selectOption("token_plan");
  assert.equal(await page.locator("#ai-reg-api-key").getAttribute("placeholder"), "sk-sp-...");

  // 14b) 入口 2「只粘 Key」：
  // - 粘入 sk-or-* 离线高亮建议厂商，确认前 0 次 API 请求、确认后保留 Key 切入厂商表单；
  // - 点取消清空 keyOnlyInput 明文状态；
  // - 粘入自定义 OpenAI 兼容 Key 走面板内联地址确认，一次性同时带入 base_url 与 api_key 绝不丢 Key！
  await page.locator("#ai-reg-entry-key").click();
  await page.locator("#ai-reg-key-only-input").waitFor({ state: "visible" });
  assert.equal(await page.locator("#ai-reg-save-btn").count(), 0, "只粘 Key 确认厂商前严禁暴露保存/发网按钮");
  const reqCountBeforePasteKey = aiOutboundHits.length;
  await page.locator("#ai-reg-key-only-input").fill("sk-or-demo-key");
  await page.locator("#ai-reg-key-confirm-openrouter").waitFor({ state: "visible" });
  await page.waitForTimeout(80);
  assert.deepEqual(aiOutboundHits.slice(reqCountBeforePasteKey), [], "只粘 Key 确认厂商前必须 0 次 AI 或外网请求");
  await page.locator("#ai-reg-key-confirm-openrouter").click();
  assert.equal(await page.locator("#ai-reg-entry-vendor").getAttribute("aria-selected"), "true");
  assert.equal(await page.locator("#ai-reg-protocol").inputValue(), "openrouter");
  assert.equal(await page.locator("#ai-reg-base-url").inputValue(), "https://openrouter.ai/api/v1");
  assert.equal(await page.locator("#ai-reg-api-key").inputValue(), "sk-or-demo-key", "确认厂商后必须保留已粘入的 Key");

  // Nit #5：在只粘 Key 填入密钥后点「取消」，重开新增表单切到只粘 Key 必须为空（不残留明文 Key）
  await page.locator("#ai-reg-entry-key").click();
  await page.locator("#ai-reg-key-only-input").fill("sk-temp-cancel");
  await page.locator("#ai-reg-cancel-btn").click();
  await page.locator("#ai-reg-add-btn").click();
  await page.locator("#ai-reg-entry-key").click();
  assert.equal(await page.locator("#ai-reg-key-only-input").inputValue(), "", "Nit #5: 点击取消后必须清空 keyOnlyInput 明文状态");

  // Important #2：只粘 Key 选择无默认地址的「其他 OpenAI 兼容地址」，就地填写自定义地址后一次性带入地址与密钥，绝不误清 Key
  await page.locator("#ai-reg-key-only-input").fill("sk-relay-keep");
  await page.locator("#ai-reg-key-confirm-custom_openai_compat").click();
  await page.locator("#ai-reg-key-inline-url").waitFor({ state: "visible" });
  await page.locator("#ai-reg-key-inline-url").fill("https://my-relay.example.com/v1/models");
  assert.match((await page.locator("#ai-reg-key-inline-url-status").textContent()) || "", /仅发免费 \/models 校验/);
  await page.locator("#ai-reg-key-inline-confirm").click();
  assert.equal(await page.locator("#ai-reg-entry-vendor").getAttribute("aria-selected"), "true");
  assert.equal(await page.locator("#ai-reg-protocol").inputValue(), "openai_compat");
  assert.equal(await page.locator("#ai-reg-base-url").inputValue(), "https://my-relay.example.com/v1");
  assert.equal(
    await page.locator("#ai-reg-api-key").inputValue(),
    "sk-relay-keep",
    "Important #2: 自定义 OpenAI 兼容路径带入地址后必须完整保留刚粘入的 Key",
  );

  // 14c) 入口 3「只粘地址」：拦截敏感 query → 未命中标注仅发免费 /models 校验 → 命中 TypeSafe 保存并一键跳至兼容槽位绑定
  await page.locator("#ai-reg-entry-url").click();
  await page.locator("#ai-reg-url-only-input").fill("https://api.openai.com/v1?api-key=leak123");
  await page.locator("#ai-reg-url-error").waitFor({ state: "visible" });
  assert.equal(await page.locator("#ai-reg-url-apply-btn").isDisabled(), true, "携带密钥 query 的地址必须禁止应用");

  await page.locator("#ai-reg-url-only-input").fill("https://relay-unknown.example/v1/models");
  await page.locator("#ai-reg-url-match-status").waitFor({ state: "visible" });
  assert.match((await page.locator("#ai-reg-url-match-status").textContent()) || "", /OpenAI 兼容.*仅发免费 \/models 校验/);

  const reqCountBeforePasteUrl = aiOutboundHits.length;
  await page.locator("#ai-reg-url-only-input").fill("https://api.typesafe.ai/v1/systemone");
  assert.match((await page.locator("#ai-reg-url-match-status").textContent()) || "", /TypeSafe 官方直连/);
  assert.deepEqual(aiOutboundHits.slice(reqCountBeforePasteUrl), [], "只粘地址识别阶段必须纯离线 0 次 AI 或外网请求");
  const testHitsBeforeTypeSafe = draftTestPayloads.length;
  await page.locator("#ai-reg-url-apply-btn").click();
  assert.equal(await page.locator("#ai-reg-protocol").inputValue(), "typesafe");
  assert.equal(await page.locator("#ai-reg-base-url").inputValue(), "https://api.typesafe.ai/v1");
  assert.equal(
    (await page.locator("#ai-reg-draft-test-note").textContent()) || "",
    "会发 1 次最小决策请求（可能产生极少量费用）",
    "TypeSafe 测试连接按钮旁必须直白标注计费提示",
  );
  await page.locator("#ai-reg-name").fill("TypeSafe 直连");
  await page.locator("#ai-reg-api-key").fill("ts-live-key-demo");
  await page.locator("#ai-reg-save-btn").click();
  await page.locator("#ai-reg-post-save-slots").waitFor({ state: "visible" });
  assert.equal(draftTestPayloads.length, testHitsBeforeTypeSafe, "粘贴与保存 TypeSafe 账号绝不得自动触发付费测试连接");
  const lastCreated = createProviderPayloads[createProviderPayloads.length - 1];
  assert.equal(lastCreated.vendor_id, "typesafe");
  assert.equal(lastCreated.region_id, "default");

  // TypeSafe 仅支持决策槽位：可绑定列表只出现 laser_feedback 与 voice_jev，点击一键跳至 laser_feedback 并预填账号与默认模型
  assert.equal(await page.locator("#ai-reg-bind-slot-laser_feedback").isVisible(), true);
  assert.equal(await page.locator("#ai-reg-bind-slot-voice_jev").isVisible(), true);
  assert.equal(await page.locator("#ai-reg-bind-slot-draw_image").count(), 0, "TypeSafe 保存后不应推荐不兼容的 draw_image 槽位");
  await page.locator("#ai-reg-bind-slot-laser_feedback").click();
  await page.locator("#ai-slot-editor-laser_feedback").waitFor({ state: "visible" });
  assert.equal(await page.locator("#ai-slot-mode-laser_feedback").inputValue(), "registry_ref");
  assert.equal(await page.locator("#ai-slot-model-laser_feedback").inputValue(), "jev-latest");
  await page.locator("#ai-slot-save-laser_feedback").click();
  await page.locator("#ai-reg-message", { hasText: "激光反馈分析" }).waitFor({ state: "visible" });
  assert.equal(registry.slots.laser_feedback?.mode, "registry_ref");
  assert.equal(registry.slots.laser_feedback?.model_id, "jev-latest");

  // 15) 第 6A 批：3 语音协议（doubao_ws 单框密钥 + edge_tts 免密 + gpt_sovits 参考原话 prompt_text）与 HTTP 探测禁用 / 读取内置预设提示
  await page.locator("#ai-reg-view-accounts").click();

  // 15a) 豆包语音：单框密钥占位「API Key 或旧版 APPID:Token」、禁用 HTTP 测试连接、刷新按钮标注「读取内置预设」
  await page.locator("#ai-reg-add-btn").click();
  await page.locator("#ai-reg-vendor-doubao").click();
  assert.equal(await page.locator("#ai-reg-protocol").inputValue(), "doubao_ws");
  assert.equal(await page.locator("#ai-reg-api-key").getAttribute("placeholder"), "API Key 或旧版 APPID:Token");
  assert.equal(await page.locator("#ai-reg-test-draft-btn").isDisabled(), true, "doubao_ws 草稿应禁用 HTTP 测试连接");
  assert.match((await page.locator("#ai-reg-draft-test-note").textContent()) || "", /不支持 HTTP 探测/);
  await page.locator("#ai-reg-api-key").fill("123456:legacy-token");
  await page.locator("#ai-reg-save-btn").click();
  await page.locator("#ai-reg-post-save-slots").waitFor({ state: "visible" });
  const doubaoProvId = registry.providers[registry.providers.length - 1].id;
  assert.equal(await page.locator("#ai-reg-bind-slot-voice_asr").isVisible(), true);
  assert.equal(await page.locator("#ai-reg-bind-slot-voice_tts").isVisible(), true);
  assert.equal(await page.locator("#ai-reg-bind-slot-draw_image").count(), 0);
  assert.equal(
    await page.locator(`[data-provider-id="${doubaoProvId}"] button`, { hasText: "不支持 HTTP 探测" }).isDisabled(),
    true,
  );
  await page.locator(`[data-provider-more="${doubaoProvId}"]`).click();
  assert.match(
    (await page.locator(`[data-provider-id="${doubaoProvId}"] .ai-registry-item-more`).textContent()) || "",
    /刷新模型 · 读取内置预设/,
  );

  // 15b) Edge 在线朗读：免密钥输入（不渲染 #ai-reg-api-key），一键保存为免密可用
  await page.locator("#ai-reg-add-btn").click();
  await page.locator("#ai-reg-vendor-edge_tts").click();
  assert.equal(await page.locator("#ai-reg-protocol").inputValue(), "edge_tts");
  assert.equal(await page.locator("#ai-reg-api-key").count(), 0, "edge_tts 免密钥模式不应显示 API Key 输入框");
  await page.locator("#ai-reg-keyless-note").waitFor({ state: "visible" });
  await page.locator("#ai-reg-save-btn").click();
  const edgeCreated = createProviderPayloads[createProviderPayloads.length - 1];
  assert.equal(edgeCreated.protocol, "edge_tts");
  assert.equal(edgeCreated.key_requirement, "optional");
  assert.equal(edgeCreated.api_key, null);

  // 15c) GPT-SoVITS 自建克隆：绑定到 voice_tts 时显示可选参考原话 prompt_text，切回百炼时绝不把 prompt_text 外溢到非 gpt_sovits 槽位
  await page.locator("#ai-reg-add-btn").click();
  await page.locator("#ai-reg-vendor-gpt_sovits").click();
  assert.equal(await page.locator("#ai-reg-protocol").inputValue(), "gpt_sovits");
  assert.equal(await page.locator("#ai-reg-base-url").inputValue(), "http://127.0.0.1:9880");
  await page.locator("#ai-reg-save-btn").click();
  await page.locator("#ai-reg-bind-slot-voice_tts").waitFor({ state: "visible" });
  await page.locator("#ai-reg-bind-slot-voice_tts").click();
  await page.locator("#ai-slot-prompt-text-voice_tts").waitFor({ state: "visible" });
  assert.equal(await page.locator("#ai-slot-model-voice_tts").inputValue(), "gpt-sovits");
  await page.locator("#ai-slot-voice-voice_tts").fill("voices/ref.wav");
  await page.locator("#ai-slot-prompt-text-voice_tts").fill("这是一句参考录音里的原话。");
  await page.locator("#ai-slot-save-voice_tts").click();
  await page.locator("#ai-reg-message", { hasText: "语音合成 TTS" }).waitFor({ state: "visible" });
  assert.equal(registry.slots.voice_tts?.extras?.prompt_text, "这是一句参考录音里的原话。");

  // 切换同一 voice_tts 槽位回百炼供应商：prompt_text 输入框立即隐藏，且保存后的 extras 不含 prompt_text
  await page.locator("#ai-slot-provider-voice_tts").selectOption("p_imported_ds");
  assert.equal(await page.locator("#ai-slot-prompt-text-voice_tts").count(), 0, "非 gpt_sovits 协议不应显示 prompt_text 输入框");
  await page.locator("#ai-slot-model-voice_tts").fill("qwen-audio-3.1-tts-flash");
  await page.locator("#ai-slot-voice-voice_tts").fill("Cherry");
  await page.locator("#ai-slot-save-voice_tts").click();
  await page.locator("#ai-reg-message", { hasText: "语音合成 TTS" }).waitFor({ state: "visible" });
  assert.equal("prompt_text" in (registry.slots.voice_tts?.extras || {}), false, "切回非 gpt_sovits 后保存绝不得残留 prompt_text");
  assert.equal(draftTestPayloads.length, testHitsBeforeTypeSafe, "全程新增/刷新/绑定均不得自动发起测试连接请求");

  await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
  await page.locator("#draw-ai-modal").waitFor({ state: "hidden" });

  assert.deepEqual(pageErrors, [], `页面不应出现未捕获异常: ${pageErrors.join("; ")}`);
  console.log("PASS ai-providers.browser.mjs (PR-06 + Phase 3 A06/A10 + Phase 4 Voice 5 Slots & Pending Poll)");
} finally {
  await close();
}

// 创作画板「AI 生图」弹窗（DA-09）真实浏览器实测（后端全部 mock，不连真实模型）：
// 1. 未配置时打开弹窗进入「模型设置」，通过账本绑定后生图。
// 2. 黑白线稿生成 → 结果卡片 → 拖阈值滑块只调 /api/draw/local-op（reprocess），不再调用生图接口。
// 3. 「放到画布」：空画布上线稿位图照单一刻法放（不强行分层）、尺寸按后端建议（1 mm = 4 单位）；剪影 SVG 走导入清洗，
//    切割必须分层：剪影进切割层，原有线稿自动进图片雕刻层（不变成“未归层、不雕刻”）。
// 4. 「再来一张」并排保留两张；Ctrl/⌘+Z 原生撤销只撤掉刚放的剪影；再放一次后用浮条「撤回本次修改（AI 生图）」，图层还原。
// 5. 账本切换服务不可复用旧密钥，解绑后不再发送生成请求。
// Run: node scripts/test-frontend-browser.mjs tests/draw-ai-generate.browser.mjs (from repo root)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

const PNG_8 =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP4z8CAFWEXHbQSACj/P8Fu7N9hAAAAAElFTkSuQmCC";
const RING_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" width="30mm" height="30mm" viewBox="0 0 30 30"><path fill="#000000" fill-rule="evenodd" d="M5 5 L25 5 L25 25 L5 25 Z M10 10 L20 10 L20 20 L10 20 Z"/></svg>';

const EMPTY_SCENE = JSON.stringify({
  version: 1,
  elements: [],
  appState: { viewBackgroundColor: "#ffffff", scrollX: 0, scrollY: 0, zoom: { value: 1 } },
  files: {},
  filesDropped: false,
});

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 960 } });
try {
  const provider = {
    id: "p_router", name: "OpenRouter", protocol: "openrouter", base_url: "https://openrouter.ai/api/v1",
    enabled: true, has_key: true, key_requirement: "required", key_revision: 1,
    binding_scope: { protocol: "openrouter", canonical_origin: "https://openrouter.ai:443", approved_service_path_prefix: "/api/v1" },
    models: [{ id: "vendor/img", detected_capabilities: ["image_gen", "image_edit"] }],
  };
  const unbound = { binding_mode: "unbound", readiness: "unconfigured" };
  let binding = { mode: "unbound" };
  let revision = 4;
  const slotWrites = [];
  const providerWrites = [];
  const unexpectedDrawWrites = [];
  const generateRequests = [];
  const localOps = [];
  let drawStateGetHits = 0;

  const pageErrors = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));
  await page.addInitScript(({ scene }) => {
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
    if (!localStorage.getItem("moss.draw.scene.v1")) localStorage.setItem("moss.draw.scene.v1", scene);
  }, { scene: EMPTY_SCENE });

  let savedDrawState = { exists: true, scene: EMPTY_SCENE, last_preview: null, form: { material: "椴木", thickness_mm: "3" }, last_accepted_fingerprint: null };
  await context.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const json = (body, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
    const body = () => JSON.parse(req.postData() || "{}");
    if (url.pathname === "/api/draw/ai-settings") {
      assert.equal(req.method(), "GET");
      const image = binding.mode === "registry_ref" ? {
        binding_mode: binding.mode, readiness: "ready", provider_id: provider.id, provider_name: provider.name,
        protocol: provider.protocol, binding_scope: provider.binding_scope, model: binding.model_id,
      } : unbound;
      return json({ success: true, result: {
        can_edit: true, registry_revision: revision, draw_image: image, draw_edit: image, draw_text: unbound,
      } });
    }
    if (url.pathname === "/api/ai/providers" && req.method() === "GET") {
      return json({ success: true, result: {
        initialized: true, lifecycle: "registry_active", registry_revision: revision, providers: [provider],
        slots: { draw_image: binding, draw_text: { mode: "unbound" } },
      } });
    }
    if (url.pathname === "/api/ai/slots/draw_image") {
      assert.equal(req.method(), "PUT");
      slotWrites.push(body());
      binding = body().binding;
      revision += 1;
      return json({ success: true, result: { registry_revision: revision } });
    }
    if (url.pathname.startsWith("/api/ai/") && req.method() !== "GET") providerWrites.push(url.pathname);
    if (url.pathname === "/api/draw/ai-generate") {
      const request = body();
      generateRequests.push(request);
      if (request.preset === "cut_silhouette") {
        return json({ success: true, result: { preset: "cut_silhouette", layer: "cut", size: { width_mm: 30, height_mm: 30 }, output: { kind: "svg", svg: RING_SVG }, stats: { island_count: 1, removed_island_count: 0, dropout_count: 1 }, model: "vendor/img", warnings: ["沿剪影切割时会掉出 1 块内部（如字母 O 的中间），需要保留的话请改用雕刻"] } });
      }
      return json({ success: true, result: { preset: "line_art", layer: "image", size: { width_mm: 40, height_mm: 20 }, output: { kind: "bitmap", image_data_url: PNG_8, width_px: 8, height_px: 4, original_data_url: PNG_8 }, stats: { island_count: 1, removed_island_count: 0, dropout_count: 0 }, model: "vendor/img", warnings: [] } });
    }
    if (url.pathname.startsWith("/api/draw/ai-") && req.method() !== "GET") unexpectedDrawWrites.push(url.pathname);
    if (url.pathname === "/api/draw/local-op") {
      localOps.push(body());
      return json({ success: true, result: { action: "reprocess", bitmap: { image_data_url: PNG_8, width_px: 8, height_px: 4 }, stats: { island_count: 1, removed_island_count: 0, dropout_count: 0 }, warnings: [] } });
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
      return json({ success: true, result: { version: "0.4.0", can_edit_operator_settings: true, can_write_reference_data: true, machine_profiles: { targets: {} }, mcp: {}, voice: { mode: "official" } } });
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

  const savedScene = () => page.evaluate(() => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}"));
  const waitScene = async (predicate, label) => {
    const deadline = Date.now() + 6_000;
    let scene;
    while (Date.now() < deadline) {
      scene = await savedScene();
      if (predicate(scene)) return scene;
      await page.waitForTimeout(25);
    }
    throw new Error(`等待画布状态超时：${label}\n${JSON.stringify(scene).slice(0, 800)}`);
  };
  const live = (scene) => (scene.elements || []).filter((el) => !el.isDeleted);

  // 1. 未绑定时直接进入模型设置，跳转到账本完成绑定。
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await page.locator("#draw-ai-settings").waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-ai-tab-settings").getAttribute("aria-selected"), "true");
  assert.equal(await page.locator("[data-channel-key]").filter({ hasText: "未绑定" }).count(), 3);
  assert.equal(await page.locator("#draw-ai-settings input, #draw-ai-settings select").count(), 0);
  await page.getByRole("button", { name: "去账本绑定" }).click();
  await page.locator("#ai-slot-mode-draw_image").waitFor({ state: "visible" });
  assert.equal(await page.locator("#ai-slot-mode-draw_image").inputValue(), "unbound");
  await page.locator("#ai-slot-mode-draw_image").selectOption("registry_ref");
  await page.locator("#ai-slot-provider-draw_image").selectOption("p_router");
  await page.locator("#ai-slot-model-draw_image").fill("vendor/img");
  await page.locator("#ai-slot-save-draw_image").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  assert.deepEqual(slotWrites, [{
    expected_registry_revision: 4,
    binding: {
      mode: "registry_ref", provider_id: "p_router", model_id: "vendor/img",
      expected_binding_scope: provider.binding_scope, extras: {},
    },
  }]);
  await page.locator("#draw-ai-tab-settings").click();
  await page.locator('[data-channel-key="draw_image"]').filter({ hasText: "vendor/img · 已就绪" }).waitFor();
  assert.match(await page.locator('[data-channel-key="draw_edit"]').textContent(), /已就绪/);
  assert.match(await page.locator('[data-channel-key="draw_text"]').textContent(), /未绑定/);

  // 2. 生成线稿 + 阈值滑块只走本地重调
  await page.locator("#draw-ai-tab-generate").click();
  await page.locator("#draw-ai-preset-line_art").click();
  await page.locator("#draw-ai-prompt").fill("一只猫");
  await page.locator("#draw-ai-generate").click();
  await page.locator(".draw-ai-result").first().waitFor({ state: "visible" });
  assert.equal(generateRequests.length, 1);
  assert.deepEqual(
    { preset: generateRequests[0].preset, prompt: generateRequests[0].prompt, long: generateRequests[0].target_long_side_mm },
    { preset: "line_art", prompt: "一只猫", long: 50 },
  );
  assert.ok(generateRequests[0].work_area?.width_mm > 0, "带上幅面供后端封顶");
  await page.locator(".draw-ai-threshold").first().fill("90");
  const deadline = Date.now() + 4_000;
  while (localOps.length === 0 && Date.now() < deadline) await page.waitForTimeout(50);
  assert.equal(localOps.length, 1, "滑块防抖后调一次本地重调");
  assert.deepEqual([localOps[0].action, localOps[0].threshold], ["reprocess", 90]);
  assert.equal(generateRequests.length, 1, "重调不再调用生图接口");

  // 3. 放到空画布 → 进图片雕刻层，尺寸 40×20 mm = 160×80 单位
  await page.locator(".draw-ai-place").first().click();
  let scene = await waitScene((s) => live(s).some((el) => el.type === "image"), "线稿落画布");
  const bitmap = live(scene).find((el) => el.type === "image");
  assert.deepEqual([bitmap.width, bitmap.height], [160, 80]);
  assert.ok(!scene.layers?.image?.elementIds?.length, "没分层的画布放图片不强行分层");
  assert.match(await page.locator("#draw-ai-message").innerText(), /已放到画布：黑白线稿/);

  // 4. 再来一张剪影 → 并排两张；SVG 清洗后落画布并进切割层
  await page.locator("#draw-ai-preset-cut_silhouette").click();
  assert.equal((await page.locator("#draw-ai-generate").innerText()).trim(), "再来一张");
  await page.locator("#draw-ai-generate").click();
  await page.waitForFunction(() => document.querySelectorAll(".draw-ai-result").length === 2);
  assert.match(await page.locator("#draw-ai-message").innerText(), /掉出 1 块/);
  await page.locator(".draw-ai-place").first().click();
  scene = await waitScene((s) => live(s).length === 2, "剪影落画布");
  const vector = live(scene).find((el) => el.customData?.moss_vector);
  assert.ok(vector, "剪影作为导入矢量落画布");
  assert.deepEqual([vector.width, vector.height], [120, 120]);
  assert.deepEqual(scene.layers?.cut?.elementIds, [vector.id]);
  assert.deepEqual(scene.layers?.image?.elementIds, [bitmap.id], "切换成分层时原有线稿自动进图片雕刻层");
  assert.match(await page.locator("#draw-ai-message").innerText(), /画布改为分层加工/);

  // 原生撤销：只撤掉刚放的剪影（审查发现过撤成上一步的线稿）
  await page.locator("#draw-ai-modal .icon-button").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "detached" });
  const canvasBox = await page.locator(".ob-board-stage .excalidraw canvas.interactive").boundingBox();
  await page.mouse.click(canvasBox.x + canvasBox.width - 60, canvasBox.y + canvasBox.height - 60);
  await page.keyboard.press("ControlOrMeta+z");
  scene = await waitScene((s) => live(s).length === 1, "原生撤销剪影");
  assert.equal(live(scene)[0].id, bitmap.id, "留下的是之前的线稿");

  // 再放一次剪影，用浮条撤回：剪影删除、图层还原到放之前
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await page.locator(".draw-ai-place").first().click();
  scene = await waitScene((s) => live(s).some((el) => el.customData?.moss_vector), "再次放剪影");
  await page.locator("#draw-ai-modal .icon-button").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "detached" });
  await page.locator("#draw-ai-bar-undo").waitFor({ state: "visible" });
  assert.match(await page.locator("#draw-ai-bar-undo").innerText(), /AI 生图/);
  await page.locator("#draw-ai-bar-undo").click();
  scene = await waitScene((s) => live(s).length === 1, "浮条撤回剪影");
  assert.deepEqual(scene.layers?.cut?.elementIds || [], []);

  // 5. 账本中更换协议和地址时不可复用已存密钥或携带未保存密钥。
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-tab-registry").click();
  await page.locator('[data-provider-id="p_router"] button', { hasText: "编辑" }).click();
  const protocol = page.locator("#ai-reg-protocol");
  const base = page.locator("#ai-reg-base-url");
  const key = page.locator("#ai-reg-api-key");
  const keep = page.locator('#ai-reg-key-action option[value="keep"]');
  assert.equal(await protocol.inputValue(), "openrouter");
  await protocol.selectOption("openai_compat");
  assert.equal(await base.inputValue(), "https://api.openai.com/v1");
  assert.equal(await keep.evaluate((option) => option.disabled), true, "不能保留原密钥");
  assert.equal(await page.locator("#ai-reg-key-action").inputValue(), "set");
  assert.equal(await key.inputValue(), "");
  await page.locator("#ai-reg-save-btn").click();
  await page.locator("#ai-reg-error").waitFor({ state: "visible" });
  assert.deepEqual(providerWrites, [], "未填写新密钥不得跨目标保存");
  await key.fill("mock-compat-key");
  await protocol.selectOption("dashscope");
  assert.equal(await key.inputValue(), "");
  assert.equal(await base.inputValue(), "https://dashscope.aliyuncs.com");
  await key.fill("mock-dashscope-key");
  await base.fill("https://relay.example/v1");
  assert.equal(await key.inputValue(), "");
  await protocol.selectOption("openai_compat");
  assert.equal(await base.inputValue(), "https://relay.example/v1");
  assert.equal(await keep.evaluate((option) => option.disabled), true, "不能保留原密钥");
  assert.equal(await page.locator("#ai-reg-key-action").inputValue(), "set");
  await page.locator("#ai-reg-cancel-btn").click();
  assert.deepEqual(providerWrites, [], "切换协议和地址不得自动保存或外发密钥");

  // 主动解除绑定后，模型和密钥不应残留在请求中，生图与改图立即不可用。
  await page.locator("#ai-reg-view-slots").click();
  await page.locator("#ai-slot-toggle-draw_image").click();
  await page.locator("#ai-slot-mode-draw_image").selectOption("unbound");
  await page.locator("#ai-slot-save-draw_image").click();
  await page.locator("#ai-reg-message").waitFor({ state: "visible" });
  assert.deepEqual(slotWrites[1], { binding: { mode: "unbound" }, expected_registry_revision: 5 });
  await page.locator("#draw-ai-tab-settings").click();
  await page.locator('[data-channel-key="draw_image"]').filter({ hasText: "未绑定" }).waitFor();
  assert.equal(await page.locator("[data-channel-key]").filter({ hasText: "未绑定" }).count(), 3);
  const sent = generateRequests.length;
  await page.locator("#draw-ai-tab-generate").click();
  await page.locator("#draw-ai-generate").click();
  await page.locator("#draw-ai-settings").waitFor({ state: "visible" });
  assert.equal(generateRequests.length, sent, "未绑定时不得发送生成请求");

  assert.deepEqual(unexpectedDrawWrites, [], "设置页不能向画板提交配置或测连");
  assert.deepEqual(pageErrors, [], `页面不应抛错：${pageErrors.join(" | ")}`);
  console.log("draw-ai-generate browser test passed");
} finally {
  await close();
}

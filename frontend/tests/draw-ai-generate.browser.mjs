// 创作画板「AI 生图」弹窗（DA-09）真实浏览器实测（后端全部 mock，不连真实模型）：
// 1. 无旧「模型设置 / 账号与模型」页签；未配置时顶部紧凑模型条自动展开原地 InlineSlotConfigurator，点选模型不直接发 PUT，
//    有未确认草稿时按 Esc 仅清草稿不关弹窗、点「生成」被拦截并脉冲提醒、点「收起」弹确认拦截，点「使用这个模型」只发 1 次 PUT 后允许生成。
// 2. 黑白线稿生成 → 结果卡片 → 拖阈值滑块只调 /api/draw/local-op（reprocess），不再调用生图接口。
// 3. 「放到画布」：空画布上线稿位图照单一刻法放（不强行分层）、尺寸按后端建议（1 mm = 4 单位）；剪影 SVG 走导入清洗，
//    切割必须分层：剪影进切割层，原有线稿自动进图片雕刻层（不变成“未归层、不雕刻”）。
// 4. 「再来一张」并排保留两张；Ctrl/⌘+Z 原生撤销只撤掉刚放的剪影；再放一次后用浮条「撤回本次修改（AI 生图）」，图层还原。
// 5. 原地替换密钥拦截跨厂商前缀且取消清空草稿（0 外发）；解绑后不再发送生成请求。
// Run: node scripts/test-frontend-browser.mjs tests/draw-ai-generate.browser.mjs (from repo root)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";
import { FALLBACK_AI_CATALOG } from "../src/aiCatalog.js";

const PNG_8 =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP4z8CAFWEXHbQSACj/P8Fu7N9hAAAAAElFTkSuQmCC";
const RING_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" width="30mm" height="30mm" viewBox="0 0 30 30"><path fill="#000000" fill-rule="evenodd" d="M5 5 L25 5 L25 25 L5 25 Z M10 10 L20 10 L20 20 L10 20 Z"/></svg>';

const FAKE_KEY = "sk-or-" + "fakekey-router-0123456789-1234";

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
    id: "p_router", name: "OpenRouter", vendor_id: "openrouter", protocol: "openrouter", base_url: "https://openrouter.ai/api/v1",
    enabled: true, has_key: true, key_hint: "sk-or••••1234", key_requirement: "required", key_revision: 1,
    binding_scope: { protocol: "openrouter", canonical_origin: "https://openrouter.ai:443", approved_service_path_prefix: "/api/v1" },
    models: ["vendor/img", "vendor/img-2"].map((id) => ({ id, detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null, provenance: "upstream_metadata" })),
  };
  const unbound = { binding_mode: "unbound", readiness: "unconfigured" };
  let binding = { mode: "unbound" };
  let revision = 4;
  const slotWrites = [];
  const providerWrites = [];
  const unexpectedDrawWrites = [];
  const generateRequests = [];
  const localOps = [];
  const cancelRequests = [];
  let generateGate = null;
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
    if (url.pathname === "/api/ai-providers/catalog") {
      return json({ success: true, result: FALLBACK_AI_CATALOG });
    }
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
      return json({ success: true, result: { registry_revision: revision, data: binding } });
    }
    if (url.pathname === "/api/ai/providers/p_router/key/reveal") return json({ success: true, result: { api_key: FAKE_KEY } });
    if (url.pathname.startsWith("/api/ai/") && req.method() !== "GET") providerWrites.push(url.pathname);
    if (url.pathname === "/api/draw/ai-cancel") cancelRequests.push(body());
    if (url.pathname === "/api/draw/ai-generate") {
      const request = body();
      generateRequests.push(request);
      await generateGate;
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
  /** 不刷新页面切路由：画板常驻隐藏，弹窗挂在 body 上。 */
  const goto = async (path) => {
    await page.evaluate((to) => {
      history.pushState({}, "", to);
      dispatchEvent(new PopStateEvent("popstate"));
    }, path);
    await page.locator("#draw-keepalive").waitFor({ state: path === "/draw" ? "visible" : "hidden" });
  };
  const live = (scene) => (scene.elements || []).filter((el) => !el.isDeleted);

  // 1. 未绑定时打开弹窗：无多余页签，顶部模型条 3 路均为「未设置」，原地自动展开 draw_image 选型；
  //    验证先选后确认闭环：点选模型 0 次 PUT、Esc 只清草稿不关弹窗、有待确认草稿时点「生成」被拦截提醒、收起弹二次确认、点「使用这个模型」发 1 次 PUT 后才允许生成
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  const inlineCfg = page.locator('#draw-ai-inline-config [data-slot-configurator="draw_image"]');
  await inlineCfg.waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-ai-tab-settings, #draw-ai-tab-registry").count(), 0, "不再展示旧模型设置 / 账号与模型页签");
  assert.equal(await page.locator("#draw-ai-model-bar [data-channel-key]").filter({ hasText: "未设置" }).count(), 3);

  assert.equal(await inlineCfg.getAttribute("data-source-screen"), "list", "先显示供应商列表");
  const openRouterProvider = () => inlineCfg.locator('[data-open-source="p_router"]').click();
  await openRouterProvider();
  // 1a) 点选模型仅写入待确认草稿（0 次 PUT），按 Esc 仅取消草稿而不关闭外层 AI 生图弹窗
  await inlineCfg.locator('[data-model-id="vendor/img"] .ai-inline-model-pick').click();
  await inlineCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
  assert.equal(slotWrites.length, 0, "点选模型不得直接发送 PUT 请求");
  await page.keyboard.press("Escape");
  assert.equal(await inlineCfg.getAttribute("data-slot-dirty"), "false", "Esc 应取消待确认模型草稿");
  assert.equal(await page.locator("#draw-ai-modal").isVisible(), true, "存在待确认草稿时按 Esc 不得顺带关闭外层 AI 生图弹窗");
  assert.equal(await page.locator('[data-testid="app-dialog"]').count(), 0);

  // 1a-M3) 未绑定生图槽时在「生图」点选模型未确认 → 切「改图」选「放弃并切换」→ 子组件彻底重建清零草稿，切回「生图」无残留草稿
  await inlineCfg.locator('[data-model-id="vendor/img"] .ai-inline-model-pick').click();
  await inlineCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
  await page.locator("#draw-ai-channel-draw_edit").click();
  const switchDiscardDialog = page.locator('[data-testid="app-dialog"]');
  await switchDiscardDialog.waitFor({ state: "visible" });
  await switchDiscardDialog.locator("button", { hasText: "放弃并切换" }).click();
  await switchDiscardDialog.waitFor({ state: "detached" });
  assert.equal(await inlineCfg.getAttribute("data-slot-dirty"), "false", "M3: 放弃并切换后子组件必须彻底清零未确认草稿");
  assert.equal(await inlineCfg.locator('[data-anchor-state="pending"]').count(), 0);
  await page.locator("#draw-ai-channel-draw_image").click();
  assert.equal(await page.locator('[data-testid="app-dialog"]').count(), 0, "M3: 无残留草稿时切回生图不应误弹确认框");
  assert.equal(await inlineCfg.getAttribute("data-slot-dirty"), "false");
  assert.equal(slotWrites.length, 0);

  // 1b) 切换生图/改图后回到供应商列表，重新进入再次点选模型形成待确认草稿 → 填好描述点「生成」必须立即拦截（0 生图请求）并提示先确认 + 脉冲提醒确认条
  await openRouterProvider();
  await inlineCfg.locator('[data-model-id="vendor/img"] .ai-inline-model-pick').click();
  await inlineCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
  await page.locator("#draw-ai-preset-line_art").click();
  await page.locator("#draw-ai-prompt").fill("一只猫");
  await page.locator("#draw-ai-generate").click();
  assert.equal(generateRequests.length, 0, "有待确认模型时点「生成」必须被拦截，绝不得按旧配置或未绑定发起请求");
  assert.match(
    (await page.locator("#draw-ai-message").textContent()) || "",
    /你选了新模型但还没点「使用这个模型」，请先确认或取消后再生成/,
  );
  await inlineCfg.locator('[data-anchor-bar="draw_image"].is-nudged').waitFor({ state: "visible" });

  // 1c) 有待确认草稿时点击「收起，回到画图」触发 showConfirm 二次确认，选「留在这里」保留草稿
  await page.locator("#draw-ai-config-collapse").click();
  const discardDialog = page.locator('[data-testid="app-dialog"]');
  await discardDialog.waitFor({ state: "visible" });
  assert.match((await discardDialog.textContent()) || "", /放弃未确认的模型选择/);
  await discardDialog.locator("button", { hasText: "留在这里" }).click();
  await discardDialog.waitFor({ state: "detached" });
  assert.equal(await inlineCfg.getAttribute("data-slot-dirty"), "true", "取消放弃后待确认草稿必须完整保留");
  assert.equal(slotWrites.length, 0);

  // 1d) 点击「使用这个模型」仅发 1 次 PUT 请求，成功后停在当前供应商、模型列表不收起，且拦截提示自动清除
  assert.equal((await inlineCfg.locator('[data-confirm-model-btn="true"]').innerText()).trim(), "使用这个模型", "按钮文字与拦截提示一致");
  await inlineCfg.locator('[data-confirm-model-btn="true"]').click();
  await page.locator('#draw-ai-channel-draw_image[data-channel-ready="true"]').waitFor({ state: "visible" });
  assert.deepEqual(slotWrites, [{
    expected_registry_revision: 4,
    binding: {
      mode: "registry_ref", provider_id: "p_router", model_id: "vendor/img",
      expected_binding_scope: provider.binding_scope, extras: {},
    },
  }]);
  assert.equal(await inlineCfg.locator('[data-model-id="vendor/img"][data-model-state="active"]').isVisible(), true, "确认后模型列表不收起");
  assert.match((await page.locator("#draw-ai-channel-draw_image").textContent()) || "", /OpenRouter · vendor\/img/);
  assert.equal(await page.locator("#draw-ai-channel-draw_edit").getAttribute("data-channel-ready"), "true");
  assert.equal(await page.locator("#draw-ai-channel-draw_text").getAttribute("data-channel-ready"), "false");
  // 1e) 画板常驻、弹窗挂在 body 上：切到别的页面后完整密钥必须清掉，弹窗里填的描述不能丢
  await inlineCfg.locator("[data-key-reveal-btn]").click();
  await inlineCfg.locator('[data-key-value="plain"]').waitFor({ state: "visible" });
  await goto("/");
  assert.equal(await page.evaluate((key) => document.documentElement.outerHTML.includes(key), FAKE_KEY), false, "离开画板后完整密钥不能留在页面上");
  await goto("/draw");
  assert.equal(await page.locator("#draw-ai-prompt").inputValue(), "一只猫", "清密钥不能丢掉弹窗里的其他填写");
  assert.equal(await inlineCfg.locator("[data-key-value]").getAttribute("data-key-value"), "masked");

  // 1f) 切到别的页面后弹窗看不见、不挡点击、不抢焦点、不吃快捷键也不锁滚动；待确认草稿、描述和预设回来都还在
  const modelPick = inlineCfg.locator('[data-model-id="vendor/img-2"] .ai-inline-model-pick');
  await modelPick.click();
  await inlineCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
  await page.locator("#draw-ai-preset-cut_silhouette").click();
  await goto("/");
  assert.equal(await page.locator("#draw-ai-modal").isVisible(), false, "别的页面上不能看见 AI 生图弹窗");
  const { width, height } = page.viewportSize();
  assert.equal(
    await page.evaluate(([x, y]) => Boolean(document.elementFromPoint(x, y)?.closest(".modal-backdrop")), [width / 2, height / 2]),
    false,
    "不能挡住别的页面的点击",
  );
  assert.equal(await page.evaluate(() => Boolean(document.activeElement?.closest(".modal-backdrop"))), false, "不能占着焦点");
  const writesBefore = slotWrites.length;
  await page.keyboard.press("Tab");
  assert.equal(await page.evaluate(() => Boolean(document.activeElement?.closest(".modal-backdrop"))), false, "Tab 不能跳进看不见的弹窗");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Control+Enter");
  assert.equal(await page.evaluate(() => {
    const event = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
    document.body.dispatchEvent(event);
    return event.defaultPrevented;
  }), false, "看不见的弹窗不能拦 Tab");
  assert.equal(await page.evaluate(() => {
    const scrollable = [...document.querySelectorAll("*")].find((el) => (
      /auto|scroll/.test(getComputedStyle(el).overflowY) && el.scrollHeight > el.clientHeight + 40 && el.getClientRects().length > 0
    ));
    scrollable.scrollTop = 40;
    return scrollable.scrollTop;
  }) > 0, true, "不能锁住别的页面滚动");
  await goto("/draw");
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await inlineCfg.locator('[data-anchor-state="pending"]').waitFor({ state: "visible" });
  assert.match(await inlineCfg.locator("[data-anchor-bar]").innerText(), /vendor\/img-2/, "待确认草稿要还在");
  assert.equal(slotWrites.length, writesBefore);
  assert.equal(await page.locator("#draw-ai-prompt").inputValue(), "一只猫");
  assert.equal(await page.locator("#draw-ai-preset-cut_silhouette").evaluate((el) => el.classList.contains("is-active") || el.getAttribute("aria-pressed") === "true" || el.getAttribute("aria-checked") === "true"), true, "预设要还在");
  await page.locator("#draw-ai-preset-line_art").click();
  await inlineCfg.locator('[data-cancel-model-btn="true"]').click();

  await page.locator("#draw-ai-config-collapse").click();
  await page.locator("#draw-ai-inline-config").waitFor({ state: "detached" });

  // 2. 确认后点「生成」正常请求生图 + 阈值滑块只走本地重调
  let finishGenerate;
  generateGate = new Promise((resolve) => { finishGenerate = resolve; });
  await page.locator("#draw-ai-generate").click();
  // 生成途中离开画板：不取消、不重发，回来结果在
  await page.locator("#draw-ai-message", { hasText: "正在生成" }).waitFor({ state: "visible" });
  await goto("/");
  finishGenerate();
  generateGate = null;
  await page.locator(".draw-ai-result").first().waitFor({ state: "attached" });
  assert.equal(await page.locator(".draw-ai-result").first().isVisible(), false, "结果不能弹到别的页面上");
  await goto("/draw");
  await page.locator(".draw-ai-result").first().waitFor({ state: "visible" });
  assert.deepEqual(cancelRequests, [], "切页不能取消生成");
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

  // 5. 原地替换密钥拦截跨厂商前缀（0 写入）+ 主动解除绑定后不再发送生成请求
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-channel-draw_image").click();
  await openRouterProvider();
  // 5a) 添加供应商：厂商全部展开、只滚动弹窗；内层再限高滚动会把最后一行厂商截掉，看着像被下面的预设盖住
  await inlineCfg.locator('[data-source-back="true"]').click();
  await inlineCfg.locator('[data-add-provider-btn="true"]').click();
  const vendorPicker = inlineCfg.locator(".ai-inline-vendor-picker");
  await vendorPicker.waitFor({ state: "visible" });
  const viewport = page.viewportSize();
  for (const size of [viewport, { width: 620, height: 720 }]) {
    await page.setViewportSize(size);
    const layout = await vendorPicker.evaluate((el) => ({
      hidden: el.scrollHeight - el.clientHeight,
      sideways: document.querySelector(".draw-ai-modal").scrollWidth - document.querySelector(".draw-ai-modal").clientWidth,
      gap: document.querySelector(".draw-ai-presets").getBoundingClientRect().top - el.lastElementChild.getBoundingClientRect().bottom,
    }));
    assert.ok(layout.hidden <= 1, `${size.width}px 宽：厂商列表有 ${layout.hidden}px 被截掉`);
    assert.ok(layout.gap > 0, `${size.width}px 宽：工艺预设压住厂商列表 ${-layout.gap}px`);
    assert.ok(layout.sideways <= 1, `${size.width}px 宽：弹窗不能横向滚动`);
    if (process.env.MOSS_SHOT_DIR) {
      await page.locator("#draw-ai-preset-line_art").scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${process.env.MOSS_SHOT_DIR}/draw-ai-add-${size.width}.png` });
    }
  }
  await page.setViewportSize(viewport);
  await inlineCfg.locator('[data-source-back="true"]').click();
  await openRouterProvider();
  await page.locator('#draw-ai-inline-config [data-keybar-provider="p_router"]').waitFor({ state: "visible" });
  assert.match((await page.locator('#draw-ai-inline-config [data-keybar-provider="p_router"]').textContent()) || "", /sk-or••••1234/);
  await page.locator('#draw-ai-inline-config [data-keybar-provider="p_router"] button', { hasText: "替换密钥" }).click();
  await page.locator("#draw-ai-inline-config .ai-inline-key-input").fill("AIzaSyD1234567890abcdef");
  assert.equal(
    await page.locator("#draw-ai-inline-config button", { hasText: "保存新密钥" }).isDisabled(),
    true,
    "跨厂商密钥前缀必须被离线拦截",
  );
  await page.locator("#draw-ai-inline-config button", { hasText: "取消" }).click();
  assert.deepEqual(providerWrites, [], "取消替换不得外发或写入密钥");

  // 主动解除绑定后，三通道回到未设置，点击生成自动展开配置且不发送生成请求
  await page.locator("#draw-ai-inline-config button", { hasText: "暂不使用" }).click();
  await page.locator('#draw-ai-channel-draw_image[data-channel-ready="false"]').waitFor({ state: "visible" });
  assert.deepEqual(slotWrites[1], { binding: { mode: "unbound" }, expected_registry_revision: 5 });
  assert.equal(await page.locator("#draw-ai-model-bar [data-channel-key]").filter({ hasText: "未设置" }).count(), 3);
  await page.locator("#draw-ai-config-collapse").click();
  await page.locator("#draw-ai-inline-config").waitFor({ state: "detached" });
  const sent = generateRequests.length;
  await page.locator("#draw-ai-generate").click();
  await page.locator("#draw-ai-inline-config").waitFor({ state: "visible" });
  assert.equal(generateRequests.length, sent, "未绑定时不得发送生成请求");

  assert.deepEqual(unexpectedDrawWrites, [], "不得向画板提交非法配置或测连");
  assert.deepEqual(pageErrors, [], `页面不应抛错：${pageErrors.join(" | ")}`);
  console.log("draw-ai-generate browser test passed");
} finally {
  await close();
}

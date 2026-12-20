// 创作画板「AI 生图」弹窗（DA-09）真实浏览器实测（后端全部 mock，不连真实模型）：
// 1. 未配置时打开弹窗直接停在「模型设置」页；保存开关、密钥、模型后回「生成」页可用，密钥输入框不回显。
// 2. 黑白线稿生成 → 结果卡片 → 拖阈值滑块只调 /api/draw/local-op（reprocess），不再调用生图接口。
// 3. 「放到画布」：空画布上线稿位图照单一刻法放（不强行分层）、尺寸按后端建议（1 mm = 4 单位）；剪影 SVG 走导入清洗，
//    切割必须分层：剪影进切割层，原有线稿自动进图片雕刻层（不变成“未归层、不雕刻”）。
// 4. 「再来一张」并排保留两张；Ctrl/⌘+Z 原生撤销只撤掉刚放的剪影；再放一次后用浮条「撤回本次修改（AI 生图）」，图层还原。
// 5. 切换协议跟随默认地址、保留自定义地址，换服务必须重填密钥，测试与模型列表只读已保存的设置。
// Run: node scripts/test-frontend-browser.mjs tests/draw-ai-generate.browser.mjs (from repo root)
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { createServer } from "vite";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const root = path.dirname(fileURLToPath(new URL("../package.json", import.meta.url)));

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

const vite = await createServer({ root, server: { host: "127.0.0.1", port: 0, strictPort: false }, logLevel: "error" });
let browser;
try {
  await vite.listen();
  const local = vite.resolvedUrls?.local?.[0];
  if (!local) throw new Error("Vite loopback server URL unavailable");

  let aiStatus = {
    settings: { enabled: false, provider: "openrouter", base_url: "https://openrouter.ai/api/v1", image_model: "", edit_model: "", svg_model: "" },
    has_key: false,
    can_edit: true,
  };
  const settingsPosts = [];
  const testRequests = [];
  const generateRequests = [];
  const localOps = [];

  browser = await chromium.launch({
    headless: true,
    channel: process.env.PLAYWRIGHT_CHANNEL || (process.platform === "win32" ? "msedge" : undefined),
  });
  const context = await browser.newContext({ serviceWorkers: "block", viewport: { width: 1440, height: 960 } });
  const page = await context.newPage();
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
      if (req.method() === "POST") {
        const patch = body();
        settingsPosts.push(patch);
        if (patch.settings) aiStatus = { ...aiStatus, settings: { ...aiStatus.settings, ...patch.settings } };
        if (patch.api_key) aiStatus = { ...aiStatus, has_key: true };
      }
      return json({ success: true, result: aiStatus });
    }
    if (url.pathname === "/api/draw/ai-test") {
      const request = body();
      testRequests.push(request);
      const result = request.action === "models"
        ? { models: [{ id: "qwen-turbo", name: "qwen-turbo", supports_edit: false }] }
        : { message: "连接正常，密钥可用" };
      return json({ success: true, result });
    }
    if (url.pathname === "/api/draw/ai-generate") {
      const request = body();
      generateRequests.push(request);
      if (request.preset === "cut_silhouette") {
        return json({ success: true, result: { preset: "cut_silhouette", layer: "cut", size: { width_mm: 30, height_mm: 30 }, output: { kind: "svg", svg: RING_SVG }, stats: { island_count: 1, removed_island_count: 0, dropout_count: 1 }, model: "vendor/img", warnings: ["沿剪影切割时会掉出 1 块内部（如字母 O 的中间），需要保留的话请改用雕刻"] } });
      }
      return json({ success: true, result: { preset: "line_art", layer: "image", size: { width_mm: 40, height_mm: 20 }, output: { kind: "bitmap", image_data_url: PNG_8, width_px: 8, height_px: 4, original_data_url: PNG_8 }, stats: { island_count: 1, removed_island_count: 0, dropout_count: 0 }, model: "vendor/img", warnings: [] } });
    }
    if (url.pathname === "/api/draw/local-op") {
      localOps.push(body());
      return json({ success: true, result: { action: "reprocess", bitmap: { image_data_url: PNG_8, width_px: 8, height_px: 4 }, stats: { island_count: 1, removed_island_count: 0, dropout_count: 0 }, warnings: [] } });
    }
    if (url.pathname === "/api/draw/state") {
      if (req.method() === "GET") return json({ success: true, result: savedDrawState });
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
  await page.waitForTimeout(850);

  const savedScene = () => page.evaluate(() => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}"));
  const waitScene = async (predicate, label) => {
    const deadline = Date.now() + 6_000;
    let scene;
    while (Date.now() < deadline) {
      scene = await savedScene();
      if (predicate(scene)) return scene;
      await page.waitForTimeout(80);
    }
    throw new Error(`等待画布状态超时：${label}\n${JSON.stringify(scene).slice(0, 800)}`);
  };
  const live = (scene) => (scene.elements || []).filter((el) => !el.isDeleted);

  // 1. 未配置 → 直接停在模型设置页；有账本入口且无旧密钥时旧独立表单默认折叠、主推「管理账号与模型」，展开后仍可保存旧配置并出现迁往账本提示
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
  await page.locator("#draw-ai-settings").waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-ai-tab-settings").getAttribute("aria-selected"), "true");
  await page.locator("#draw-ai-registry-guide-btn").waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-ai-legacy-fold").getAttribute("open"), null, "无旧密钥且有账本入口时旧独立配置应默认折叠");
  await page.locator("#draw-ai-legacy-fold > summary").click();
  await page.locator("#draw-ai-enabled").check();
  await page.locator("#draw-ai-api-key").fill("sk-or-browser-test");
  await page.locator("#draw-ai-image-model").fill("vendor/img");
  await page.locator("#draw-ai-settings-save").click();
  await page.locator("#draw-ai-settings-message").waitFor({ state: "visible" });
  await page.locator("#draw-ai-legacy-migrate-notice").waitFor({ state: "visible" });
  assert.equal(settingsPosts.length, 1);
  assert.equal(settingsPosts[0].api_key, "sk-or-browser-test");
  assert.equal(settingsPosts[0].settings.enabled, true);
  assert.equal(settingsPosts[0].settings.image_model, "vendor/img");
  assert.equal(await page.locator("#draw-ai-api-key").inputValue(), "", "保存后不回显密钥");
  assert.match(await page.locator("#draw-ai-api-key").getAttribute("placeholder"), /已填写/);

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

  // 5. 跨协议、跨源切换，不能带上旧服务的已存或未保存密钥。
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-tab-settings").click();
  const provider = page.locator("#draw-ai-provider");
  const base = page.locator("#draw-ai-base-url");
  const key = page.locator("#draw-ai-api-key");
  assert.equal(await provider.inputValue(), "openrouter");
  await provider.selectOption("openai_compat");
  assert.equal(await base.inputValue(), "https://api.openai.com/v1");
  assert.match(await page.locator("#draw-ai-image-model").getAttribute("placeholder"), /gpt-image/);
  assert.equal(await page.locator("#draw-ai-settings-save").isDisabled(), true);
  assert.equal(await page.locator("#draw-ai-settings-test").isDisabled(), true);
  await key.fill("mock-compat-key");
  await provider.selectOption("dashscope");
  assert.equal(await key.inputValue(), "");
  assert.equal(await base.inputValue(), "https://dashscope.aliyuncs.com");
  assert.match(await page.locator("#draw-ai-edit-model").getAttribute("placeholder"), /qwen-image-2\.0/);
  await base.fill("https://relay.example/v1");
  await provider.selectOption("openai_compat");
  assert.equal(await base.inputValue(), "https://relay.example/v1");
  await provider.selectOption("dashscope");
  await base.fill("https://dashscope-intl.aliyuncs.com/compatible-mode/v1");
  await key.fill("mock-dashscope-key");
  await page.locator("#draw-ai-image-model").fill("qwen-image-plus");
  await page.locator("#draw-ai-edit-model").fill("qwen-image-edit-plus");
  await page.locator("#draw-ai-svg-model").fill("qwen-turbo");
  await page.locator("#draw-ai-settings-save").click();
  await page.locator("#draw-ai-settings-message").filter({ hasText: "已保存" }).waitFor();
  assert.equal(await key.inputValue(), "");
  assert.equal(settingsPosts.length, 2);
  assert.deepEqual(settingsPosts[1], {
    settings: {
      enabled: true, provider: "dashscope", base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
      image_model: "qwen-image-plus", edit_model: "qwen-image-edit-plus", svg_model: "qwen-turbo",
    },
    api_key: "mock-dashscope-key",
  });
  await page.locator("#draw-ai-settings-test").click();
  await page.locator("#draw-ai-settings-message").filter({ hasText: "连接正常" }).waitFor();
  await page.locator("#draw-ai-settings-models").click();
  await page.locator("#draw-ai-image-models option[value='qwen-turbo']").waitFor({ state: "attached" });
  assert.deepEqual(testRequests, [{ action: "test" }, { action: "models" }]);
  await provider.selectOption("openrouter");
  assert.equal(await page.locator("#draw-ai-image-models option").count(), 0, "切换服务后不保留旧列表");
  assert.equal(await page.locator("#draw-ai-image-model").inputValue(), "", "切换协议后清空旧模型名");
  assert.equal(await page.locator("#draw-ai-svg-model").inputValue(), "", "切换协议后清空旧文本模型名");

  assert.deepEqual(pageErrors, [], `页面不应抛错：${pageErrors.join(" | ")}`);
  console.log("draw-ai-generate browser test passed");
} finally {
  await browser?.close();
  await vite.close();
}

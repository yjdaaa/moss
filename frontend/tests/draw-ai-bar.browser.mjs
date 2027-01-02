// 创作画板底部选中浮条（DA-05）真实浏览器实测：
// 1. 未选中不显示；多选只提示“请单选 1 个图形再微调”；矢量单选时「去杂点」禁用。
// 2. 矢量「加粗线条」直接改线宽；Ctrl/⌘+Z 原生撤销能找回（DA-05a：updateScene 带 captureUpdate IMMEDIATELY）。
// 3. 「撤回本次修改」还原元素；之后又改了画布（方向键挪一下）按钮立即作废。
// 4. 位图「加粗线条」走 /api/draw/local-op（带按图片分辨率算的半径与 mm 尺寸），换成新图且按补边比例放大、中心不动；撤回换回原图。
// 5. 位图「加切割外框」：外框作为闭合红线落画布；原来没分层时原图进图片雕刻层、外框进切割层；撤回后外框删除、图层还原。
// 6. 一句话输入（DA-12）：“加粗一点”走本地规则不调改图；对位图说“给它戴顶帽子”第一次先弹确认，确认后调 /api/draw/ai-edit，
//    结果按宽高比放进原包围盒原位替换，可撤回；第二次不再询问。
// Run: node scripts/test-frontend-browser.mjs tests/draw-ai-bar.browser.mjs (from repo root)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

// 不透明 8×8 PNG（Excalidraw 对 image 元素按像素 alpha 做命中检测）
const PNG_8 =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP4z8CAFWEXHbQSACj/P8Fu7N9hAAAAAElFTkSuQmCC";

const base = {
  angle: 0,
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
};

const INITIAL_SCENE = JSON.stringify({
  version: 1,
  elements: [
    {
      ...base,
      id: "bmp-1",
      type: "image",
      fileId: "file-bmp-1",
      status: "saved",
      scale: [1, 1],
      x: 600,
      y: 160,
      width: 80,
      height: 80,
      strokeColor: "transparent",
      backgroundColor: "transparent",
      fillStyle: "solid",
      strokeWidth: 1,
    },
    {
      ...base,
      id: "vec-1",
      type: "rectangle",
      x: 760,
      y: 160,
      width: 80,
      height: 80,
      strokeColor: "#1971c2",
      backgroundColor: "#1971c2",
      fillStyle: "solid",
      strokeWidth: 2,
    },
  ],
  appState: { viewBackgroundColor: "#ffffff", scrollX: 0, scrollY: 0, zoom: { value: 1 } },
  files: { "file-bmp-1": { id: "file-bmp-1", mimeType: "image/png", dataURL: PNG_8, created: 1700000000000 } },
  filesDropped: false,
});

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 960 } });
try {
  const localOps = [];
  const channel = {
    binding_mode: "registry_ref",
    readiness: "ready",
    provider_id: "p_router",
    provider_name: "OpenRouter",
    protocol: "openrouter",
    model: "vendor/img",
    binding_scope: {
      protocol: "openrouter",
      canonical_origin: "https://openrouter.ai:443",
      approved_service_path_prefix: "/api/v1",
    },
  };
  let editChannel = channel;
  const aiEdits = [];
  const aiParses = [];
  let drawStateGetHits = 0;
  const pageErrors = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));
  await page.addInitScript(({ initialScene }) => {
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "127.0.0.1");
    if (!localStorage.getItem("moss.draw.scene.v1")) localStorage.setItem("moss.draw.scene.v1", initialScene);
  }, { initialScene: INITIAL_SCENE });

  let savedDrawState = { exists: true, scene: INITIAL_SCENE, last_preview: null, form: { material: "椴木", thickness_mm: "3" }, last_accepted_fingerprint: null };
  await context.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const json = (body, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
    if (url.pathname === "/api/draw/local-op") {
      const body = JSON.parse(req.postData() || "{}");
      localOps.push(body);
      if (body.action === "add_cut_frame") {
        return json({
          success: true,
          result: {
            action: "add_cut_frame",
            cut_frame: [[[-2, -2], [22, -2], [22, 22], [-2, 22], [-2, -2]]],
            stats: { island_count: 0, removed_island_count: 0, dropout_count: 0 },
            warnings: [],
          },
        });
      }
      // 模拟加粗补了白边：8×8 → 10×10
      return json({
        success: true,
        result: {
          action: body.action,
          bitmap: { image_data_url: PNG_8, width_px: 10, height_px: 10 },
          stats: { island_count: 1, removed_island_count: 0, dropout_count: 0 },
          warnings: [],
        },
      });
    }
    if (url.pathname === "/api/draw/ai-settings") {
      assert.equal(req.method(), "GET");
      return json({ success: true, result: {
        can_edit: true,
        registry_revision: 8,
        draw_image: channel,
        draw_edit: editChannel,
        draw_text: { ...channel, model: "vendor/text" },
      } });
    }
    if (url.pathname === "/api/draw/ai-parse-instruction") {
      const body = JSON.parse(req.postData() || "{}");
      aiParses.push(body);
      if (body.instruction.includes("模拟解析失败")) {
        return json({ success: false, result: "模型服务出错（HTTP 502）", detail: { error_code: "draw_ai_upstream_failed" } }, 502);
      }
      if (body.instruction.includes("模拟异常路由")) {
        return json({ success: true, result: { route: "unexpected_route" } });
      }
      if (body.instruction.includes("80mm") && body.instruction.includes("切割层")) {
        return json({
          success: true,
          result: {
            route: "local",
            actions: [
              { action: "scale_to_mm", width_mm: 80 },
              { action: "move_to_layer", layer: "cut" },
            ],
          },
        });
      }
      return json({ success: true, result: { route: "semantic_edit" } });
    }
    if (url.pathname === "/api/draw/ai-edit") {
      const body = JSON.parse(req.postData() || "{}");
      aiEdits.push(body);
      if (body.instruction === "模拟解绑") {
        return json({ success: false, detail: { error_code: "draw_ai_not_configured" } }, 409);
      }
      return json({
        success: true,
        result: {
          preset: "photo_engrave",
          layer: "image",
          size: body.size,
          output: { kind: "bitmap", image_data_url: PNG_8, width_px: 16, height_px: 8 },
          stats: { island_count: 0, removed_island_count: 0, dropout_count: 0 },
          model: "vendor/edit",
          warnings: [],
        },
      });
    }
    if (url.pathname === "/api/draw/state") {
      if (req.method() === "GET") {
        drawStateGetHits += 1;
        return json({ success: true, result: savedDrawState });
      }
      const patch = JSON.parse(req.postData() || "{}");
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

  const waitTwoFrames = () =>
    page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));

  await page.goto(new URL("/draw", local).href, { waitUntil: "domcontentloaded" });
  const canvas = page.locator("#draw-keepalive .excalidraw canvas.interactive");
  await canvas.waitFor({ state: "visible", timeout: 15_000 });
  for (let i = 0; i < 40 && drawStateGetHits < 1; i += 1) {
    await page.waitForTimeout(25);
  }
  await waitTwoFrames();

  const clickAt = async (x, y, modifiers = []) => {
    await page.evaluate(() => {
      document.querySelector("#draw-keepalive").parentElement.scrollTo(0, 0);
      window.scrollTo(0, 0);
      window.dispatchEvent(new Event("resize"));
      window.dispatchEvent(new Event("pagehide"));
    });
    await waitTwoFrames();
    const box = await canvas.boundingBox();
    const scene = await savedScene();
    const scrollX = Number(scene?.appState?.scrollX) || 0;
    const scrollY = Number(scene?.appState?.scrollY) || 0;
    const zoom = Number(scene?.appState?.zoom?.value) || 1;
    const clientX = box.x + (x + scrollX) * zoom;
    const clientY = box.y + (y + scrollY) * zoom;
    for (const key of modifiers) await page.keyboard.down(key);
    await page.mouse.click(clientX, clientY);
    for (const key of modifiers) await page.keyboard.up(key);
  };
  // 读本机保存的画布（onChange 后 600 ms 防抖写入）
  const savedScene = () => page.evaluate(() => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}"));
  const waitScene = async (predicate, label) => {
    const deadline = Date.now() + 6_000;
    let scene;
    while (Date.now() < deadline) {
      scene = await savedScene();
      if (predicate(scene)) return scene;
      await page.waitForTimeout(25);
    }
    throw new Error(`等待画布状态超时：${label}\n${JSON.stringify(scene).slice(0, 600)}`);
  };
  const byId = (scene, id) => (scene.elements || []).find((el) => el.id === id);
  const bar = page.locator("#draw-ai-bar");

  // 1. 未选中不显示；多选提示；矢量单选不渲染仅用于位图的去杂点
  assert.equal(await bar.count(), 0, "未选中时不显示浮条");
  await clickAt(800, 200);
  await bar.waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-ai-bar-denoise").count(), 0, "矢量不渲染仅用于位图的去杂点按钮");
  await clickAt(640, 200, ["Shift"]);
  await page.locator("#draw-ai-bar-hint").waitFor({ state: "visible" });
  assert.match(await page.locator("#draw-ai-bar-hint").innerText(), /请单选 1 个图形/);
  assert.equal(await page.locator("#draw-ai-bar-thicken").count(), 0);

  // 2. 矢量加粗 + 原生撤销
  await clickAt(800, 200);
  await page.locator("#draw-ai-bar-thicken").waitFor({ state: "visible" });
  await page.locator("#draw-ai-bar-thicken").click();
  await waitScene((s) => byId(s, "vec-1")?.strokeWidth === 3, "矢量线宽 2 → 3");
  assert.equal(localOps.length, 0, "矢量加粗不调后端");
  await page.locator("#draw-ai-bar-undo").waitFor({ state: "visible" });
  await clickAt(800, 200);
  await page.keyboard.press("ControlOrMeta+z");
  await waitScene((s) => byId(s, "vec-1")?.strokeWidth === 2, "Ctrl/⌘+Z 原生撤销找回线宽");

  // 3. 浮条撤回，以及之后又改画布就作废
  await clickAt(800, 200);
  await page.locator("#draw-ai-bar-thicken").click();
  await waitScene((s) => byId(s, "vec-1")?.strokeWidth === 3, "再次加粗");
  await page.locator("#draw-ai-bar-undo").click();
  await waitScene((s) => byId(s, "vec-1")?.strokeWidth === 2, "浮条撤回");
  await clickAt(800, 200);
  await page.locator("#draw-ai-bar-thicken").click();
  await waitScene((s) => byId(s, "vec-1")?.strokeWidth === 3, "第三次加粗");
  await page.locator("#draw-ai-bar-undo").waitFor({ state: "visible" });
  await clickAt(800, 200);
  await page.keyboard.press("ArrowRight");
  await waitScene((s) => byId(s, "vec-1")?.x === 761, "方向键挪 1 个单位");
  await page.locator("#draw-ai-bar-undo").waitFor({ state: "detached", timeout: 3_000 });

  // 4. 位图加粗：调后端、换图、补边放大且中心不动；撤回换回原图
  await clickAt(640, 200);
  await page.locator("#draw-ai-bar-denoise").waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-ai-bar-denoise").isDisabled(), false);
  await page.locator("#draw-ai-bar-thicken").click();
  let scene = await waitScene((s) => byId(s, "bmp-1")?.fileId !== "file-bmp-1", "位图换成新图");
  assert.equal(localOps.length, 1);
  assert.equal(localOps[0].action, "thicken");
  assert.equal(localOps[0].radius_px, 1, "8 像素 / 20 mm 的小图半径取 1");
  assert.deepEqual(localOps[0].size, { width_mm: 20, height_mm: 20 }, "80 画布单位 = 20 mm");
  assert.match(localOps[0].image_data_url, /^data:image\/png;base64,/);
  const grown = byId(scene, "bmp-1");
  assert.deepEqual([grown.x, grown.y, grown.width, grown.height], [590, 150, 100, 100], "8→10 像素按比例放大、中心不动");
  await page.locator("#draw-ai-bar-undo").click();
  scene = await waitScene((s) => byId(s, "bmp-1")?.fileId === "file-bmp-1", "撤回换回原图");
  assert.deepEqual([byId(scene, "bmp-1").x, byId(scene, "bmp-1").width], [600, 80]);

  // 5. 位图加切割外框：外框落画布并分层；撤回删外框、还原图层
  await clickAt(640, 200);
  await page.locator("#draw-ai-bar-cut-frame").click();
  scene = await waitScene((s) => (s.elements || []).some((el) => el.customData?.moss_cut_frame && !el.isDeleted), "外框落画布");
  const cutOp = localOps.at(-1);
  assert.equal(cutOp.action, "add_cut_frame");
  assert.equal(cutOp.offset_mm, 2);
  const frame = scene.elements.find((el) => el.customData?.moss_cut_frame);
  assert.equal(frame.type, "line");
  assert.deepEqual([frame.x, frame.y], [592, 152], "(-2 mm, -2 mm) → 元素左上角外 8 个单位");
  assert.deepEqual(frame.points.at(-1), [0, 0], "闭合");
  assert.deepEqual(scene.layers?.cut?.elementIds, [frame.id], "外框进切割层");
  assert.deepEqual(scene.layers?.image?.elementIds, ["bmp-1"], "原来没分层时原图进图片雕刻层");
  assert.deepEqual(scene.layers?.engrave?.elementIds, ["vec-1"], "其余矢量图形自动进矢量雕刻层，不会变成不雕刻");
  await page.locator("#draw-ai-bar-undo").click();
  scene = await waitScene(
    (s) => !(s.elements || []).some((el) => el.customData?.moss_cut_frame && !el.isDeleted),
    "撤回删外框",
  );
  assert.ok(!scene.layers || (!scene.layers.cut?.elementIds?.length && !scene.layers.image?.elementIds?.length), `图层还原：${JSON.stringify(scene.layers)}`);

  // 6. 一句话输入：本地规则 → 轻量文本模型解析确定性复合动作 → 位图语义重绘
  await clickAt(800, 200);
  await page.locator("#draw-edit").click();
  await page.locator("#draw-ai-bar-input").fill("线条加粗一点");
  await page.locator("#draw-ai-bar-run").click();
  await waitScene((s) => byId(s, "vec-1")?.strokeWidth === 5, "一句话加粗矢量 3 → 5（约 1.5 倍）");
  assert.equal(aiEdits.length, 0, "本地规则命中不调 AI 改图");
  assert.equal(aiParses.length, 0, "本地规则命中不调文本解析");

  // 复合指令：经 /api/draw/ai-parse-instruction 返回 2 步本地动作并在单次原子撤回内完成
  await clickAt(800, 200);
  await page.locator("#draw-edit").click();
  await page.locator("#draw-ai-bar-input").fill("缩到 80mm 宽并挪到切割层");
  await page.locator("#draw-ai-bar-run").click();
  scene = await waitScene(
    (s) => byId(s, "vec-1")?.width === 320 && s.layers?.cut?.elementIds?.includes("vec-1"),
    "文本模型解析复合指令：80mm 宽(320)并移到切割层",
  );
  assert.equal(aiParses.length, 1);
  assert.equal(aiParses[0].is_bitmap, false);
  assert.equal(aiEdits.length, 0, "确定性复合操作不走云端重绘");
  await page.locator("#draw-ai-bar-undo").click();
  scene = await waitScene(
    (s) => byId(s, "vec-1")?.width === 80 && !s.layers?.cut?.elementIds?.includes("vec-1"),
    "一次撤回同时还原尺寸与图层",
  );

  await clickAt(800, 200);
  await page.locator("#draw-edit").click();
  await page.locator("#draw-ai-bar-input").fill("给它戴顶帽子");
  await page.locator("#draw-ai-bar-run").click();
  await page.waitForFunction(() => /只能用在图片/.test(document.body.innerText));
  assert.equal(aiEdits.length, 0, "矢量不走 AI 改图");

  const lastOps = localOps.length;
  await clickAt(640, 200);
  for (const [state, reason] of [
    [{ binding_mode: "unbound", readiness: "unconfigured" }, "未绑定改图模型"],
    [{ ...channel, binding_scope: null }, "无法确认改图服务"],
  ]) {
    editChannel = state;
    await page.locator("#draw-edit").click();
    await page.locator("#draw-ai-bar-input").fill("给它戴顶帽子");
    await page.locator("#draw-ai-bar-run").click();
    await page.locator("#draw-status-text").filter({ hasText: reason }).waitFor({ state: "visible" });
    assert.equal(aiEdits.length, 0, "目标不明确时不得上传图片");
    assert.equal(await page.getByRole("button", { name: "发送并修改" }).count(), 0);
  }
  editChannel = channel;
  await page.locator("#draw-edit").click();
  await page.locator("#draw-ai-bar-input").fill("给它戴顶帽子");
  await page.locator("#draw-ai-bar-run").click();
  const confirmBtn = page.getByRole("button", { name: "发送并修改" });
  await confirmBtn.waitFor({ state: "visible" });
  assert.equal(aiEdits.length, 0, "确认前不外发图片");
  await confirmBtn.click();
  scene = await waitScene((s) => byId(s, "bmp-1")?.fileId !== "file-bmp-1", "AI 改图原位替换");
  await page.waitForFunction(() => /已走云端语义重绘/.test(document.body.innerText));
  assert.equal(aiEdits.length, 1);
  assert.equal(aiEdits[0].instruction, "给它戴顶帽子");
  assert.deepEqual(aiEdits[0].expected_target, {
    registry_revision: 8,
    provider_id: "p_router",
    protocol: "openrouter",
    binding_scope: channel.binding_scope,
  });
  assert.deepEqual(Object.keys(aiEdits[0]).sort(), ["expected_target", "image_data_url", "instruction", "request_id", "size"]);
  assert.deepEqual(aiEdits[0].size, { width_mm: 20, height_mm: 20 });
  assert.match(aiEdits[0].image_data_url, /^data:image\/png;base64,/);
  assert.equal(localOps.length, lastOps, "AI 改图不经本地微调");
  const edited = byId(scene, "bmp-1");
  assert.deepEqual([edited.x, edited.y, edited.width, edited.height], [600, 180, 80, 40], "2:1 新图放进原 80×80 框、居中");
  await page.locator("#draw-ai-bar-undo").click();
  await waitScene((s) => byId(s, "bmp-1")?.fileId === "file-bmp-1", "撤回 AI 改图");

  await clickAt(640, 200);
  await page.locator("#draw-edit").click();
  await page.locator("#draw-ai-bar-input").fill("再画个领结");
  await page.locator("#draw-ai-bar-run").click();
  await waitScene((s) => byId(s, "bmp-1")?.fileId !== "file-bmp-1", "第二次直接改图");
  assert.equal(aiEdits.length, 2, "第二次不再询问");

  // 文本模型解析接口出错或返回未知 route 时直接报错，绝不静默升级为付费云端语义重绘
  await clickAt(640, 200);
  await page.locator("#draw-edit").click();
  await page.locator("#draw-ai-bar-input").fill("模拟解析失败宽度改80");
  await page.locator("#draw-ai-bar-run").click();
  await page.waitForFunction(() => /解析指令失败：模型服务出错（HTTP 502）/.test(document.body.innerText));
  assert.equal(aiEdits.length, 2, "解析接口报错绝不静默发图重绘");

  await clickAt(640, 200);
  await page.locator("#draw-edit").click();
  await page.locator("#draw-ai-bar-input").fill("模拟异常路由宽度改80");
  await page.locator("#draw-ai-bar-run").click();
  await page.waitForFunction(() => /模型没有返回有效的微调指令，未发起重绘/.test(document.body.innerText));
  assert.equal(aiEdits.length, 2, "解析返回非法 route 绝不静默发图重绘");

  await page.locator("#draw-edit").click();
  await page.locator("#draw-ai-bar-input").fill("模拟解绑");
  await page.locator("#draw-ai-bar-run").click();
  await page.locator("#draw-status-text").filter({ hasText: "未绑定模型" }).waitFor({ state: "visible" });
  assert.equal(aiEdits.length, 3, "409 未配置时不得重试上传");
  for (const edit of aiEdits) assert.deepEqual(edit.expected_target, aiEdits[0].expected_target);

  // 画布上方只有一条 13px 单行状态条：同步正常无告警段，工具提示随工具切换，Excalidraw 自带提示不重复出现
  await page.locator("#draw-ai-bar-clear-sel").click(); // 取消选中
  const statusBar = page.locator("#draw-status-bar");
  const barReport = () => statusBar.evaluate((bar) => {
    const main = document.querySelector("#draw-keepalive").parentElement;
    const root = document.scrollingElement;
    const tops = [...bar.children].filter((el) => el.offsetParent !== null).map((el) => Math.round(el.getBoundingClientRect().top));
    const stage = document.querySelector("#draw-keepalive");
    const nativeHint = [...document.querySelectorAll(".excalidraw .HintViewer")].filter((el) => el.offsetParent !== null).length;
    return {
      fontSizes: [...bar.children].map((el) => getComputedStyle(el).fontSize),
      sameLine: new Set(tops).size === 1,
      height: bar.getBoundingClientRect().height,
      backdrop: getComputedStyle(bar).backdropFilter,
      nativeHint,
      nativeText: stage.innerText.includes("要移动画布"),
      overflow: [main.scrollHeight - main.clientHeight, main.scrollWidth - main.clientWidth,
        root.scrollHeight - root.clientHeight, root.scrollWidth - root.clientWidth],
    };
  });
  const assertBar = async (label) => {
    const r = await barReport();
    assert.ok(r.fontSizes.every((size) => size === "13px"), `${label}：状态条统一 13px（${r.fontSizes}）`);
    assert.ok(r.sameLine && r.height <= 32, `${label}：状态条必须单行（高 ${r.height}）`);
    assert.equal(r.backdrop, "none", `${label}：状态条不得用 backdrop-filter`);
    assert.ok(r.nativeHint === 0 && !r.nativeText, `${label}：Excalidraw 自带提示不得重复出现`);
    assert.ok(r.overflow.every((px) => px <= 0), `${label}：画板不得出现滚动或横向溢出（${r.overflow}）`);
  };
  const pickTool = async (name) => {
    if (name === "rectangle") await page.click("#draw-tool-shape");
    await page.click(`#draw-tool-${name}`);
  };
  await page.locator("#draw-tool-hint").filter({ hasText: "移动画布：按住滚轮或空格拖动" }).waitFor({ state: "visible", timeout: 5_000 });
  assert.equal(await page.locator("#draw-sync-warning").count(), 0, "同步正常时不渲染告警段");
  await assertBar("同步正常");
  await pickTool("rectangle");
  await page.locator("#draw-tool-hint").filter({ hasText: "拖动画矩形" }).waitFor({ state: "visible" });
  await pickTool("eraser");
  await page.locator("#draw-tool-hint").filter({ hasText: "擦除" }).waitFor({ state: "visible" });

  // 同步失败：同一行末尾出现告警段，悬停可看完整说明；空间不够先收操作提示，状态与告警保留
  const syncRoute = (route) => (route.request().method() === "POST" ? route.abort() : route.fallback());
  await context.route("**/api/draw/state", syncRoute);
  const canvasRect = await canvas.boundingBox();
  await pickTool("rectangle");
  await page.mouse.move(canvasRect.x + 480, canvasRect.y + 420);
  await page.mouse.down();
  await page.mouse.move(canvasRect.x + 560, canvasRect.y + 470, { steps: 4 });
  await page.mouse.up();
  const syncWarn = page.locator('#draw-sync-warning[role="alert"]');
  await syncWarn.waitFor({ state: "visible" });
  assert.equal(await syncWarn.innerText(), "暂未同步到本机服务");
  assert.match(await syncWarn.getAttribute("title"), /画布已保存在本地浏览器，但暂未同步到本机服务/);
  await syncWarn.hover();
  await assertBar("暂未同步");
  const originalViewport = page.viewportSize();
  for (const [width, height] of [[820, 1000], [375, 844]]) {
    await page.setViewportSize({ width, height });
    await waitTwoFrames();
    await assertBar(`暂未同步 ${width}px`);
    const warnFits = await syncWarn.evaluate((el) => {
      const r = el.getBoundingClientRect();
      return el.scrollWidth <= el.clientWidth && r.left >= 0 && r.right <= innerWidth;
    });
    assert.ok(warnFits, `${width}px：告警段必须完整可见`);
    assert.ok(await page.locator("#draw-status-text").isVisible(), `${width}px：状态段必须保留`);
  }
  assert.equal(await page.locator("#draw-tool-hint").isVisible(), false, "375px 有告警时先收起操作提示");

  // 375px 弹层占满画板：同步告警改在弹层顶部单行显示且真能看到，关闭后回到画布上方状态条
  const drawerWarn = page.locator("#draw-panel-sync");
  assert.equal(await drawerWarn.isVisible(), false, "弹层收起时不显示弹层内告警");
  const assertDrawerWarn = async (label) => {
    await page.waitForFunction(() => document.querySelector("#draw-panel").getAnimations().length === 0);
    const r = await drawerWarn.evaluate((el) => {
      const b = el.getBoundingClientRect();
      const hit = (x) => document.elementFromPoint(x, b.top + b.height / 2) === el;
      const drawer = document.querySelector("#draw-panel").getBoundingClientRect();
      return {
        inView: b.left >= 0 && b.right <= innerWidth && b.top >= 0 && b.bottom <= innerHeight,
        nearTop: b.top - drawer.top <= 70,
        oneLine: b.height <= 32 && el.scrollWidth <= el.clientWidth,
        hit: hit(b.left + 20) && hit(b.left + b.width / 2) && hit(b.right - 20),
      };
    });
    assert.deepEqual(r, { inView: true, nearTop: true, oneLine: true, hit: true }, label);
    assert.equal(await drawerWarn.innerText(), "暂未同步到本机服务");
    assert.match(await drawerWarn.getAttribute("title"), /画布已保存在本地浏览器，但暂未同步到本机服务/);
    assert.equal(await syncWarn.isVisible(), false, `${label}：被盖住的状态条不重复播报`);
  };
  await page.locator("#draw-tab-craft-btn").click();
  await assertDrawerWarn("375px 工艺与图层弹层");
  await page.locator("#draw-panel-close").click();
  await page.click("#draw-dock-preview-summary");
  await assertDrawerWarn("375px 刀路与发送弹层");
  await page.locator("#draw-panel-close").click();
  await syncWarn.waitFor({ state: "visible" });
  await page.locator("#draw-panel").waitFor({ state: "detached" });
  assert.ok(await syncWarn.evaluate((el) => {
    const b = el.getBoundingClientRect();
    return document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2) === el;
  }), "关闭弹层后画布上方告警重新可见");
  await page.setViewportSize(originalViewport);
  await page.locator("#draw-tab-craft-btn").click();
  await assertDrawerWarn("宽屏也只在弹层内播报一次");
  await page.locator("#draw-panel-close").click();
  assert.ok(await syncWarn.isVisible());

  // 恢复同步后告警段消失
  // 焦点从弹层回到底栏。先在画板上画一个选中图形，再删除，确认收到新的场景写入。
  await page.click("#draw-tool-shape");
  await page.click("#draw-tool-star");
  await bar.waitFor();
  const withStar = await waitScene((s) => s.elements?.some((el) => el.type === "line" && el.points?.length === 11), "恢复同步前的星形");
  const star = withStar.elements.find((el) => el.type === "line" && el.points?.length === 11);
  await context.unroute("**/api/draw/state", syncRoute);
  const saved = page.waitForResponse((r) => r.url().endsWith("/api/draw/state")
    && r.request().method() === "POST" && Boolean(r.request().postDataJSON()?.scene) && r.ok());
  await page.locator("#draw-keepalive .excalidraw").first().focus();
  await page.keyboard.press("Delete");
  await waitScene((s) => !byId(s, star.id), "删除星形后写入本地");
  await saved;
  await syncWarn.waitFor({ state: "detached" });
  assert.equal(byId(JSON.parse(savedDrawState.scene), star.id), undefined);

  assert.deepEqual(pageErrors, [], `页面不应抛错：${pageErrors.join(" | ")}`);
  console.log("draw-ai-bar browser test passed");
} finally {
  await close();
}

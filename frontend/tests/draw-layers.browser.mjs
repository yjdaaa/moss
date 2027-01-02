// 创作画板独立图层面板（r95 / r96，S3）真实浏览器实测：
// 1. 图层面板默认收起；无任何元素归层时点「生成预览」保持旧单一刻法请求（不带 layers）。
// 2. 气泵开关按设备三态能力显示：Unknown -> 禁用并提示“固件未报告气泵”；Absent -> 禁用并提示“这台机器没有气泵引脚”；
//    Present(M8) -> 可开关，切割层默认开、雕刻层默认关，并注明空跑模式下气泵照常开关。
// 3. 选中位图元素时「放入线条雕刻 / 放入切割」禁用并说明原因，图片只能放入图片雕刻层；矢量元素归入雕刻与切割层，
//    未归层元素显示“这些元素没放进任何图层，不会雕刻”；参数越界即时红字提示。
// 4. 生成多图层预览请求体包含显式 element_ids、逐层功率/速度/遍数/气泵、raster_image_data_url 与 raster_frame，且不含互斥单模式字段。
// 5. 在画布上删除已归层元素后，该元素立即从图层移出（成员数同步扣减，后续请求不再包含）；
//    删除时还没回来的旧预览不能用来开刻。
// Run: node scripts/test-frontend-browser.mjs tests/draw-layers.browser.mjs (from repo root)
import assert from "node:assert/strict";
import { openTestPage, trackApiRequests } from "./_harness.mjs";

// 不透明 8×8 PNG（Excalidraw 0.18 对 image 元素按像素 alpha 做命中检测，透明像素会穿透点击）
const OPAQUE_TEST_PNG =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP4z8CAFWEXHbQSACj/P8Fu7N9hAAAAAElFTkSuQmCC";

function makeRectElement(id, x, y, width, height, color) {
  return {
    id,
    type: "rectangle",
    x,
    y,
    width,
    height,
    angle: 0,
    strokeColor: color,
    backgroundColor: color,
    fillStyle: "solid",
    strokeWidth: 2,
    strokeStyle: "solid",
    roughness: 0,
    opacity: 100,
    groupIds: [],
    frameId: null,
    roundness: null,
    seed: 10,
    version: 1,
    versionNonce: 1,
    isDeleted: false,
    boundElements: null,
    updated: 1,
    link: null,
    locked: false,
  };
}

const INITIAL_SCENE = JSON.stringify({
  version: 1,
  elements: [
    {
      id: "bmp-1",
      type: "image",
      fileId: "file-bmp-1",
      status: "saved",
      scale: [1, 1],
      x: 160,
      y: 160,
      width: 70,
      height: 70,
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
    makeRectElement("eng-1", 280, 160, 70, 70, "#1971c2"),
    makeRectElement("cut-1", 400, 160, 70, 70, "#e03131"),
    makeRectElement("extra-1", 520, 160, 60, 60, "#2f9e44"),
  ],
  appState: {
    viewBackgroundColor: "#ffffff",
    scrollX: 0,
    scrollY: 0,
    zoom: { value: 1 },
  },
  files: {
    "file-bmp-1": {
      id: "file-bmp-1",
      mimeType: "image/png",
      dataURL: OPAQUE_TEST_PNG,
      created: 1700000000000,
    },
  },
  filesDropped: false,
});

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 960 } });
const settled = trackApiRequests(page);
try {
  let mockAirCapability = { state: "unknown", command: null };
  let mockFeatures = null;
  let savedDrawState = {
    exists: true,
    scene: INITIAL_SCENE,
    last_preview: null,
    form: { material: "椴木", thickness_mm: "3" },
    last_accepted_fingerprint: null,
  };
  const previewRequests = [];
  let holdNextPreview = false;
  let releasePreview = null;
  let drawStateGetHits = 0;
  let connectionCheckHits = 0;

  const pageErrors = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));

  await page.addInitScript(({ initialScene }) => {
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "127.0.0.1");
    localStorage.setItem("laser-forge-telnet-port", "23");
    if (!localStorage.getItem("moss.draw.scene.v1")) {
      localStorage.setItem("moss.draw.scene.v1", initialScene);
    }
  }, { initialScene: INITIAL_SCENE });

  await context.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const json = (body, status = 200) =>
      route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });

    if (url.pathname === "/api/system/info") {
      return json({
        success: true,
        result: {
          version: "0.4.0",
          laser_dry_run_enabled: false,
          dry_run_max_feed_mm_min: 2000,
          active_job_count: 0,
          can_edit_operator_settings: true,
          can_write_reference_data: true,
          can_acknowledge_stop: true,
          machine_profiles: { targets: {} },
          laser_framing_shape: "box",
          mcp: {},
          voice: { mode: "official" },
        },
      });
    }
    if (url.pathname === "/api/engrave-route") {
      return json({ success: true, result: { route: "vector" } });
    }
    if (url.pathname === "/api/ui/material-options") {
      return json({
        success: true,
        result: {
          power_scale: 1000,
          materials: [{ name: "椴木", thicknesses: [3, 5], surface: false }],
        },
      });
    }
    if (url.pathname === "/api/ui/material-recommendation") {
      const laserMode = url.searchParams.get("laser_mode");
      const engMode = url.searchParams.get("engraving_mode");
      if (laserMode === "cut") {
        return json({
          success: true,
          result: { laser_max_power: 850, feed_rate: 360, passes: 2, pixel_size_mm: 0.1 },
        });
      }
      if (engMode === "raster") {
        return json({
          success: true,
          result: { laser_max_power: 300, feed_rate: 2400, passes: 1, pixel_size_mm: 0.1 },
        });
      }
      return json({
        success: true,
        result: { laser_max_power: 450, feed_rate: 1600, passes: 1, pixel_size_mm: 0.1 },
      });
    }
    if (url.pathname === "/api/draw/state") {
      if (req.method() === "GET") {
        drawStateGetHits += 1;
        return json({ success: true, result: savedDrawState });
      }
      const patch = JSON.parse(req.postData() || "{}");
      savedDrawState = {
        ...savedDrawState,
        exists: true,
        ...(typeof patch.scene === "string" ? { scene: patch.scene } : {}),
        ...(typeof patch.last_preview === "string" ? { last_preview: patch.last_preview } : {}),
        ...(patch.form ? { form: { ...savedDrawState.form, ...patch.form } } : {}),
      };
      return json({ success: true, result: savedDrawState });
    }
    if (url.pathname === "/api/connection/check") {
      connectionCheckHits += 1;
      return json({
        success: true,
        result: {
          connected: true,
          network_connected: true,
          serial_connected: false,
          summary: "控制器已连接 ($32=1 就绪)",
          machine_limits: { x_travel_mm: 200, y_travel_mm: 200 },
          features: mockFeatures,
          capabilities: {
            air_assist: mockAirCapability,
          },
        },
      });
    }
    if (url.pathname === "/api/draw/preview") {
      const body = JSON.parse(req.postData() || "{}");
      previewRequests.push(body);
      if (holdNextPreview) {
        holdNextPreview = false;
        await new Promise((resolve) => { releasePreview = resolve; });
      }
      const wfId = `wf-draw-test-${previewRequests.length}`;
      const isLayered = Boolean(body.layers);
      return json({
        success: true,
        result: {
          workflow_id: wfId,
          status: "preview_ready",
          source_type: "draw",
          next_actions: ["status", "cancel", "confirm_send"],
          artifacts: {
            mode: isLayered ? "layers" : body.mode,
            gcode_file: `${wfId}.gcode`,
            gcode_sha256: "a".repeat(64),
            width_mm: 50,
            height_mm: 20,
            frame_mm: { min_x: 0, min_y: 0, max_x: 50, max_y: 20 },
            time_estimate: { estimated_seconds: 12 },
          },
          draw_lab: {
            content_fingerprint: "b".repeat(64),
            job_summary: {
              can_send: true,
              material: body.material,
              thickness_mm: body.thickness_mm,
              mode: isLayered ? "layers" : body.mode,
              actual_width_mm: 50,
              actual_height_mm: 20,
              estimated_seconds: 12,
              estimated_display: "12 秒",
            },
          },
          web: {
            gcode_preview_url: OPAQUE_TEST_PNG,
            gcode_download_url: `/preview?path=${wfId}.gcode&download=1`,
          },
        },
      });
    }
    if (url.pathname === "/api/jobs/stop-targets") {
      return json({ success: true, result: { jobs: [], can_acknowledge_stop: true } });
    }
    if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/v1/")) {
      return json({ success: true, result: { approvals: [], items: [], workflows: [] } });
    }
    if (url.origin === new URL(local).origin) {
      return route.continue();
    }
    return route.abort("blockedbyclient");
  });

  const waitTwoFrames = () =>
    page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const waitUntil = async (predicate, label, timeoutMs = 5_000) => {
    const deadline = Date.now() + timeoutMs;
    while (!predicate() && Date.now() < deadline) {
      await page.waitForTimeout(20);
    }
    assert.ok(predicate(), `等待超时：${label}`);
  };

  await page.goto(new URL("/draw", local).href, { waitUntil: "domcontentloaded" });
  await page.locator("#draw-tab-craft-btn").click();
  await page.locator("#draw-layers-panel").waitFor({ state: "attached", timeout: 15_000 });
  const canvas = page.locator("#draw-keepalive .excalidraw canvas.interactive");
  await canvas.waitFor({ state: "visible", timeout: 15_000 });
  // 等待启动静默握手（600ms）与画布状态初始化完成
  await waitUntil(() => drawStateGetHits >= 1 && connectionCheckHits >= 1, "首次启动静默握手与画布状态加载");
  await waitTwoFrames();

  // 1. 图层面板默认收起；未归层时生成预览不带 layers
  assert.equal(
    await page.locator("#draw-layers-panel-toggle").evaluate((el) => el.ariaExpanded === "true"),
    false,
    "没有元素归层时图层面板默认收起",
  );
  await waitUntil(() => previewRequests.length > 0, "自动草稿");
  assert.equal(previewRequests[0].origin, "center", "首个自动草稿的起点");
  assert.equal(previewRequests[0].draft, true, "首个自动预览应是草稿");
  assert.equal(previewRequests.length, 1, "打开页面只应自动出一次草稿");
  assert.equal("layers" in previewRequests[0], false, "无元素归层时不得发送 layers 字段");
  assert.equal(previewRequests[0].mode, "vector", "首个自动草稿的刻法");

  // 2. 自动预览不干扰「怎么刻」。展开图层面板（Unknown -> Absent -> Present M8）
  await page.locator("#draw-layers-panel-toggle").click();
  assert.equal(await page.locator("#draw-layers-panel-toggle").evaluate((el) => el.ariaExpanded === "true"), true, "点一下应展开图层面板");
  assert.equal(await page.locator("#draw-layer-air-cut").isDisabled(), true, "不知道有没有气泵时不能开吹气");
  assert.match(await page.locator("#draw-layers-air-status").innerText(), /机器没说有没有气泵，先不能开/);

  // 切换固件为 Absent（NO_PIN）并触发一次连接探测
  mockAirCapability = { state: "absent", command: null };
  mockFeatures = { has_air_assist: false, air_assist: mockAirCapability };
  const connect = async () => {
    await page.click("#draw-panel-close");
    await page.click("#draw-more");
    await page.click("#draw-dock-connection");
  };
  await connect();
  const probeBtn = page.getByRole("button", { name: /连接设备|重新检测|握手探测|测试连接/ }).first();
  await probeBtn.waitFor({ state: "visible", timeout: 5_000 });
  await probeBtn.click();
  await page.locator("#device-conn-close").click();
  await page.locator("#device-connection-modal").waitFor({ state: "detached" });
  await page.locator("#draw-tab-craft-btn").click();
  await page.waitForFunction(
    () => document.querySelector("#draw-layers-air-status")?.textContent?.includes("这台机器没有接气泵"),
  );
  assert.equal(await page.locator("#draw-layer-air-cut").isDisabled(), true);

  // 切换固件为 Present（M8）并再次握手探测
  mockAirCapability = { state: "present", command: "M8" };
  mockFeatures = { has_air_assist: true, air_assist: mockAirCapability };
  await connect();
  await probeBtn.click();
  await page.locator("#device-conn-close").click();
  await page.locator("#device-connection-modal").waitFor({ state: "detached" });
  await page.locator("#draw-tab-craft-btn").click();
  await page.waitForFunction(
    () => document.querySelector("#draw-layer-air-cut") && !document.querySelector("#draw-layer-air-cut").disabled,
  );
  assert.equal(await page.locator("#draw-layer-air-cut").isChecked(), true, "Present 下切割层气泵默认开启");
  assert.equal(await page.locator("#draw-layer-air-image").isChecked(), false, "图片雕刻层气泵默认关闭");
  assert.equal(await page.locator("#draw-layer-air-engrave").isChecked(), false, "线条雕刻层气泵默认关闭");
  assert.match(await page.locator("#draw-layers-air-status").innerText(), /空跑时也会吹/);
  assert.doesNotMatch(await page.locator("#draw-layers-air-status").innerText(), /M[789]/);

  // 3. 在真实画布上点选元素归层，验证位图禁入矢量/切割层与未归层元素提示
  const clickCanvasAt = async (sceneX, sceneY, reopen = true) => {
    await page.click("#draw-panel-close");
    await page.evaluate(() => {
      document.querySelector("#draw-keepalive").parentElement.scrollTo(0, 0);
      window.scrollTo(0, 0);
      window.dispatchEvent(new Event("resize"));
      window.dispatchEvent(new Event("pagehide"));
    });
    await waitTwoFrames();
    const box = await canvas.boundingBox();
    assert.ok(box, "Excalidraw 交互画布尺寸应可用");
    const scene = await page.evaluate(() => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}"));
    const scrollX = Number(scene?.appState?.scrollX) || 0;
    const scrollY = Number(scene?.appState?.scrollY) || 0;
    const zoom = Number(scene?.appState?.zoom?.value) || 1;
    await page.mouse.click(box.x + (sceneX + scrollX) * zoom, box.y + (sceneY + scrollY) * zoom);
    if (reopen) await page.click("#draw-tab-craft-btn");
  };

  // 点击位图 bmp-1 中心 (195, 195)
  await clickCanvasAt(195, 195);
  await page.waitForFunction(
    () => document.querySelector("#draw-layer-assign-image") && !document.querySelector("#draw-layer-assign-image").disabled,
    null,
    { timeout: 5_000 },
  );
  assert.equal(await page.locator("#draw-layer-assign-engrave").isDisabled(), true, "选中位图时线条雕刻按钮必须禁用");
  assert.equal(await page.locator("#draw-layer-assign-cut").isDisabled(), true, "选中位图时切割按钮必须禁用");
  assert.match(await page.locator("#draw-layer-assign-reason").innerText(), /图片只能放入图片雕刻层/);
  await page.locator("#draw-layer-assign-image").click();
  assert.equal((await page.locator("#draw-layer-count-image").innerText()).trim(), "1 个");

  // 点击矢量矩形 eng-1 中心 (315, 195) -> 放入线条雕刻
  await clickCanvasAt(315, 195);
  await page.waitForFunction(
    () => document.querySelector("#draw-layer-assign-engrave") && !document.querySelector("#draw-layer-assign-engrave").disabled,
    null,
    { timeout: 5_000 },
  );
  await page.locator("#draw-layer-assign-engrave").click();
  assert.equal((await page.locator("#draw-layer-count-engrave").innerText()).trim(), "1 个");

  // 点击矢量矩形 cut-1 中心 (435, 195) -> 放入切割
  await clickCanvasAt(435, 195);
  await page.waitForFunction(
    () => document.querySelector("#draw-layer-assign-cut") && !document.querySelector("#draw-layer-assign-cut").disabled,
    null,
    { timeout: 5_000 },
  );
  await page.locator("#draw-layer-assign-cut").click();
  assert.equal((await page.locator("#draw-layer-count-cut").innerText()).trim(), "1 个");

  // extra-1 未放入任何图层：必须提示“这些元素没放进任何图层，不会雕刻”
  await page.locator("#draw-layer-unassigned-notice").waitFor({ state: "visible" });
  assert.match(
    await page.locator("#draw-layer-unassigned-notice").innerText(),
    /这些元素没放进任何图层，不会雕刻/,
  );

  // 4. 参数越界即时提示，修正后生成多图层预览并核对请求体与画布本地保存
  await page.locator("#draw-layer-power-cut").fill("150");
  await page.locator("#draw-layer-error-cut").waitFor({ state: "visible" });
  assert.match(await page.locator("#draw-layer-error-cut").innerText(), /1 ~ 100%/);

  await settled(); // 归层触发的预览可能还没到，别算成改功率后的那一次
  const beforeEdit = previewRequests.length;
  await page.locator("#draw-layer-power-cut").fill("82");
  assert.equal(await page.locator("#draw-layer-error-cut").count(), 0);

  const waitForPreviewCount = async (expectedCount) => {
    const deadline = Date.now() + 8_000;
    while (previewRequests.length < expectedCount && Date.now() < deadline) {
      await page.waitForTimeout(40);
    }
    assert.equal(previewRequests.length, expectedCount);
  };

  await waitForPreviewCount(beforeEdit + 1);
  const layeredReq = previewRequests.at(-1);
  assert.equal("mode" in layeredReq, false, "多图层请求不得含单模式 mode");
  assert.equal("vector_style" in layeredReq, false);
  assert.equal("manual_params" in layeredReq, false);
  assert.equal(layeredReq.layers.version, 1);
  assert.match(layeredReq.layers.raster_image_data_url, /^data:image\/png;base64,/);
  assert.deepEqual(layeredReq.layers.raster_frame, { x: 160, y: 160, width: 70, height: 70 });
  assert.deepEqual(layeredReq.layers.items, [
    {
      kind: "image",
      element_ids: ["bmp-1"],
      power_percent: 30,
      feed_rate: 2400,
      passes: 1,
      air: false,
    },
    {
      kind: "engrave",
      element_ids: ["eng-1"],
      vector_style: "outline",
      power_percent: 45,
      feed_rate: 1600,
      passes: 1,
      air: false,
    },
    {
      kind: "cut",
      element_ids: ["cut-1"],
      power_percent: 82,
      feed_rate: 360,
      passes: 2,
      air: true,
    },
  ]);

  const storedScene = await page.evaluate(() => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}"));
  assert.deepEqual(storedScene.layers?.cut?.elementIds, ["cut-1"], "图层归属应随画布保存在本地状态");

  // 刷新页面后：有元素归层时图层面板应自动展开，打开「怎么刻」可见成员数完整恢复
  const reloadStateHitsBefore = drawStateGetHits;
  const beforeReload = previewRequests.length;
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator("#draw-tab-craft-btn").click();
  await page.locator("#draw-layers-panel").waitFor({ state: "attached", timeout: 15_000 });
  await canvas.waitFor({ state: "visible", timeout: 15_000 });
  await waitUntil(() => drawStateGetHits > reloadStateHitsBefore, "刷新后画布状态加载");
  await page.waitForFunction(() => document.querySelector("#draw-layers-panel-toggle")?.ariaExpanded === "true", null, { timeout: 5_000 });
  assert.equal(
    await page.locator("#draw-layers-panel-toggle").evaluate((el) => el.ariaExpanded === "true"),
    true,
    "有元素归层时图层面板应自动展开",
  );
  await page.locator('#draw-panel[data-panel="craft"]').waitFor();
  assert.equal((await page.locator("#draw-layer-count-cut").innerText()).trim(), "1 个");

  // 5. 删除已归层的 cut-1：成员数立即变 0，之后的请求不再含 cut 层。
  // 刷新后会自动补一次草稿（那时 cut-1 还在），先等它发完，免得把它当成删除后的请求。
  await waitForPreviewCount(beforeReload + 1);
  const send = page.locator("#draw-dock-send-btn");
  await page.locator("#draw-dock-send-btn:enabled").waitFor();
  // 最容易出错的时刻：带着 cut-1 的预览还没回来就删掉它
  const beforeHeld = previewRequests.length;
  holdNextPreview = true;
  await page.locator("#draw-layer-power-cut").fill("83");
  await waitForPreviewCount(beforeHeld + 1);
  assert.deepEqual(previewRequests.at(-1).layers.items.map((it) => it.kind), ["image", "engrave", "cut"]);
  await clickCanvasAt(435, 195, false);
  await page.keyboard.press("Delete");
  await page.click("#draw-tab-craft-btn");
  await page.waitForFunction(
    () => document.querySelector("#draw-layer-count-cut")?.textContent?.trim() === "0 个",
  );
  assert.equal(previewRequests.length, beforeHeld + 1, "旧预览没回来前不重复提交");
  assert.equal(await send.isDisabled(), true, "删除后旧预览不能开刻");
  await page.evaluate(() => {
    const button = document.querySelector("#draw-dock-send-btn");
    window.__sendLit = 0;
    new MutationObserver(() => { if (!button.isConnected || !button.disabled) window.__sendLit += 1; })
      .observe(button, { attributes: true, attributeFilter: ["disabled"] });
  });
  holdNextPreview = true;
  const releaseStale = releasePreview;
  releasePreview = null;
  releaseStale();
  await waitForPreviewCount(beforeHeld + 2);
  assert.deepEqual(
    previewRequests.at(-1).layers.items.map((it) => it.kind),
    ["image", "engrave"],
    "删除画布元素后应同步从切割图层移出",
  );
  assert.equal(await page.evaluate(() => window.__sendLit), 0, "带着已删图形的旧结果回来时，开刻按钮一次都不能亮");
  assert.equal(await send.isDisabled(), true);
  await waitUntil(() => releasePreview, "新预览已到后端");
  releasePreview();
  await page.locator("#draw-dock-send-btn:enabled").waitFor();
  assert.equal(previewRequests.length, beforeHeld + 2);

  assert.deepEqual(pageErrors, [], `页面不应出现未捕获异常: ${pageErrors.join("; ")}`);
} finally {
  await close();
}

// 画板材料板真实浏览器验收：平移缩放同步（误差 ≤ 1 px）、真实毫米比例、填尺寸校验、
// 拖标签移动、拖角改大小、键盘微调、锁定与解锁、换材料保尺寸位置、越界提醒不拦预览/开刻、
// 不改导出与 sceneRev 且零新请求、刷新保留与损坏回退、板子上画图框选、弹层隐藏把手、居中视图。
import assert from "node:assert/strict";
import { openApp, openAppEnv } from "./_appFixture.mjs";
import { trackApiRequests } from "./_harness.mjs";

const RECT_ID = "board-test-rect";
const INIT_RECT = {
  id: RECT_ID,
  type: "rectangle",
  x: 100,
  y: 120,
  width: 200,
  height: 100,
  angle: 0,
  strokeColor: "#1e1e1e",
  backgroundColor: "transparent",
  fillStyle: "solid",
  strokeWidth: 2,
  strokeStyle: "solid",
  roughness: 0,
  opacity: 100,
  groupIds: [],
  frameId: null,
  roundness: null,
  seed: 7,
  version: 1,
  versionNonce: 1,
  isDeleted: false,
  boundElements: null,
  updated: 1,
  link: null,
  locked: false,
};

function makeScene(elements, appState = {}) {
  return JSON.stringify({
    version: 1,
    elements,
    appState: { viewBackgroundColor: "transparent", scrollX: 0, scrollY: 0, zoom: { value: 1 }, ...appState },
    files: {},
    filesDropped: false,
  });
}

const env = await openAppEnv();
let drawPreviewCount = 0;
let drawStatePostCount = 0;
let lastPreviewPayload = null;
let lastPreviewRecord = null;
let simulateFillOverscanMm = 0;
let serverScene = makeScene([INIT_RECT]);

const { page, st, open, context } = await openApp(env, {
  kind: "desktop",
  viewport: { width: 1360, height: 850 },
  theme: "light",
  handler: async (path, body, state) => {
    if (path === "/api/draw/state") {
      if (body && Object.keys(body).length > 0) {
        drawStatePostCount += 1;
        return { ok: true };
      }
      return { exists: true, scene: serverScene };
    }
    if (path === "/api/workflow" && body?.action === "status" && lastPreviewRecord && body.workflow_id === lastPreviewRecord.workflow_id) {
      return lastPreviewRecord;
    }
    if (path === "/api/draw/preview") {
      drawPreviewCount += 1;
      lastPreviewPayload = body;
      const liveEls = (body.scene_json?.elements || []).filter((e) => e && !e.isDeleted);
      let spanW = 200;
      let spanH = 100;
      if (liveEls.length > 0) {
        const minX = Math.min(...liveEls.map((e) => e.x));
        const minY = Math.min(...liveEls.map((e) => e.y));
        const maxX = Math.max(...liveEls.map((e) => e.x + Math.abs(e.width || 0)));
        const maxY = Math.max(...liveEls.map((e) => e.y + Math.abs(e.height || 0)));
        spanW = Math.max(maxX - minX, 1);
        spanH = Math.max(maxY - minY, 1);
      }
      const autoW = spanW * 0.25;
      const autoH = spanH * 0.25;
      const explicitW = Number(body.width_mm) || 0;
      const explicitH = Number(body.height_mm) || 0;
      const extraOverscan = !explicitW && !explicitH ? simulateFillOverscanMm * 2 : 0;
      const reqW = (explicitW || autoW) + extraOverscan;
      const reqH = explicitH || (explicitW ? explicitW * (autoH / autoW) : autoH);
      const canvasMmPerUnit = explicitW ? explicitW / spanW : explicitH ? explicitH / spanH : 0.25;
      const record = state.workflow(`draw-board-${drawPreviewCount}`);
      lastPreviewRecord = {
        ...record,
        draft: true,
        source_type: "draw",
        artifacts: {
          ...record.artifacts,
          origin: body.origin,
          width_mm: reqW,
          height_mm: reqH,
          canvas_mm_per_unit: canvasMmPerUnit,
          frame_mm: { min_x: -reqW / 2, max_x: reqW / 2, min_y: -reqH / 2, max_y: reqH / 2 },
        },
        draw_lab: {
          content_fingerprint: "c".repeat(64),
          job_summary: {
            can_send: true,
            mode: "vector",
            material: body.material || "椴木",
            requested_thickness_mm: 3,
            actual_width_mm: reqW,
            actual_height_mm: reqH,
            estimated_seconds: 12,
          },
        },
      };
      return lastPreviewRecord;
    }
  },
});

const ready = () => page.locator("#draw-dock-send-btn:enabled").filter({ hasText: "开始雕刻" }).waitFor();
const boardBox = () => page.locator("#draw-material-board").boundingBox();
const stageBox = () => page.locator('[data-testid="draw-stage"]').boundingBox();
const readSceneView = () =>
  page.evaluate(() => {
    const raw = localStorage.getItem("moss.draw.scene.v1");
    if (!raw) return null;
    return JSON.parse(raw);
  });

page.setDefaultTimeout(10000);

const settled = trackApiRequests(page);

try {
  await open("/draw");
  await ready();

  // 1. 首次未保存过板子位置：已有图案时板子自动对准图案中心，默认 100 × 80 mm
  const board = page.locator("#draw-material-board");
  await board.waitFor({ state: "visible" });
  assert.equal(await board.getAttribute("data-width-mm"), "100");
  assert.equal(await board.getAttribute("data-height-mm"), "80");
  assert.match(await page.innerText("#draw-board-handle"), /椴木 100 × 80 mm/);

  // 2. 平移和缩放后，板子与图案的相对位置误差 ≤ 1 px
  // 先用居中视图，再连续缩放与滚轮平移，对比屏幕上的板子框与图案在视口里的理论位置
  const measureBoardVsRect = async () => {
    await page.waitForTimeout(100);
    const stage = await stageBox();
    const b = await boardBox();
    // 触发一次 pagehide 强制把最新 scrollX/scrollY/zoom 写入本地场景存储以便读取实时视口状态
    await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
    const scene = await readSceneView();
    const el = scene.elements.find((e) => e.id === RECT_ID);
    const app = scene.appState;
    const z = app.zoom.value;
    const rectLeft = stage.x + (el.x + app.scrollX) * z;
    const rectTop = stage.y + (el.y + app.scrollY) * z;
    const rectW = el.width * z;
    const rectH = el.height * z;
    return {
      zoom: z,
      board: b,
      rect: { left: rectLeft, top: rectTop, width: rectW, height: rectH },
      dxLeft: (rectLeft - b.x) / z,
      dyTop: (rectTop - b.y) / z,
      widthRatio: rectW / b.width,
      heightRatio: rectH / b.height,
    };
  };

  const m0 = await measureBoardVsRect();
  // 图案宽 50 mm / 材料宽 100 mm = 0.5；图案高 25 mm / 材料高 80 mm = 0.3125
  assert.ok(Math.abs(m0.widthRatio - 0.5) < 0.01, `初始宽比应约 0.5，实测 ${m0.widthRatio}`);
  assert.ok(Math.abs(m0.heightRatio - 25 / 80) < 0.01, `初始高比应约 0.3125，实测 ${m0.heightRatio}`);
  // A-16：电脑端首次进入有图形的画板自动居中，板子中心落在画布可视区中心附近，不被左上角或工具条压住
  const initStage = await stageBox();
  const boardCenterX = m0.board.x + m0.board.width / 2;
  const boardCenterY = m0.board.y + m0.board.height / 2;
  const stageCenterX = initStage.x + initStage.width / 2;
  const stageCenterY = initStage.y + initStage.height / 2;
  assert.ok(Math.abs(boardCenterX - stageCenterX) < 120, `首次进画板板子应水平居中，偏差=${Math.round(boardCenterX - stageCenterX)}px`);
  assert.ok(Math.abs(boardCenterY - stageCenterY) < 120, `首次进画板板子应垂直居中，偏差=${Math.round(boardCenterY - stageCenterY)}px`);

  // 放大两次 + 用滚轮平移画布
  await page.locator('.m-draw-zoom button[aria-label="放大"]').click();
  await page.locator('.m-draw-zoom button[aria-label="放大"]').click();
  const sBox = await stageBox();
  await page.mouse.move(sBox.x + sBox.width / 2, sBox.y + sBox.height / 2);
  await page.mouse.wheel(140, -90);
  const m1 = await measureBoardVsRect();
  assert.ok(m1.zoom > m0.zoom, "点击放大应提高缩放倍率");
  // 场景坐标下的相对位移乘以新缩放倍率，屏幕像素误差必须 ≤ 1 px
  const errX = Math.abs((m1.rect.left - m1.board.x) - m0.dxLeft * m1.zoom);
  const errY = Math.abs((m1.rect.top - m1.board.y) - m0.dyTop * m1.zoom);
  assert.ok(errX <= 1 && errY <= 1, `平移缩放后板子与图案相对误差超 1px: dx=${errX}, dy=${errY}`);
  assert.ok(Math.abs(m1.widthRatio - 0.5) < 0.01, `缩放后图案:板子比例不变: ${m1.widthRatio}`);

  // 缩小后再检查一次
  await page.locator('.m-draw-zoom button[aria-label="缩小"]').click();
  await page.locator('.m-draw-zoom button[aria-label="缩小"]').click();
  await page.locator('.m-draw-zoom button[aria-label="缩小"]').click();
  await page.mouse.wheel(-120, 80);
  const m2 = await measureBoardVsRect();
  const errX2 = Math.abs((m2.rect.left - m2.board.x) - m0.dxLeft * m2.zoom);
  const errY2 = Math.abs((m2.rect.top - m2.board.y) - m0.dyTop * m2.zoom);
  assert.ok(errX2 <= 1 && errY2 <= 1, `缩小平移后相对误差超 1px: dx=${errX2}, dy=${errY2}`);

  // 复位居中
  await page.click("#draw-fit-view");
  await page.waitForTimeout(100);

  // 3. 点板子标签打开「刻在什么上」填尺寸（含清空/非法输入校验，板子不能消失），填 150 × 100 mm 按比例变
  const prevBox = await boardBox();
  await page.click("#draw-board-handle");
  await page.locator('#draw-panel[data-panel="material"]').waitFor();
  assert.match(await page.innerText("#draw-panel"), /板子只用来对照摆放.*起点/);
  await page.fill("#draw-board-width-mm", "");
  assert.equal(await board.getAttribute("data-width-mm"), "100", "清空输入时不让板子消失");
  await page.fill("#draw-board-width-mm", "0");
  await page.locator("#draw-board-width-mm-err").waitFor();
  assert.equal(await board.getAttribute("data-width-mm"), "100", "填 0 时保持原尺寸");
  await page.fill("#draw-board-width-mm", "150");
  await page.fill("#draw-board-height-mm", "100");
  await page.click("#draw-panel-close");
  await page.waitForTimeout(80);
  const resizedBox = await boardBox();
  assert.ok(Math.abs(resizedBox.width / prevBox.width - 1.5) < 0.02, `宽度 100->150 应放大 1.5 倍，实测 ${resizedBox.width / prevBox.width}`);
  assert.ok(Math.abs(resizedBox.height / prevBox.height - 1.25) < 0.02, `高度 80->100 应放大 1.25 倍，实测 ${resizedBox.height / prevBox.height}`);
  assert.match(await page.innerText("#draw-board-handle"), /椴木 150 × 100 mm/);

  // 4. 在「大小和起点」另填成品宽度 = 75 mm，屏幕上 图案:板子 必须等于 75 : 150 = 0.5
  await page.click("#draw-size");
  await page.fill("#draw-width-mm", "75");
  await page.click("#draw-panel-close");
  await ready();
  const mForm = await measureBoardVsRect();
  assert.ok(Math.abs(mForm.widthRatio - 75 / 150) < 0.015, `成品宽 75 / 板子 150 应为 0.5，实测 ${mForm.widthRatio}`);

  // 5. 换材料只换样图和名字，不改尺寸和位置
  const beforeMatBox = await boardBox();
  const beforeBg = await board.evaluate((el) => getComputedStyle(el).backgroundImage);
  await page.click("#draw-dock-material");
  await page.locator("#draw-material-list").getByRole("button", { name: /亚克力/ }).first().click();
  await page.waitForTimeout(80);
  const afterMatBox = await boardBox();
  const afterBg = await board.evaluate((el) => getComputedStyle(el).backgroundImage);
  assert.match(await page.innerText("#draw-board-handle"), /亚克力 150 × 100 mm/);
  assert.notEqual(beforeBg, afterBg, "换材料后底板样图应切换");
  assert.ok(Math.abs(afterMatBox.x - beforeMatBox.x) <= 0.5 && Math.abs(afterMatBox.width - beforeMatBox.width) <= 0.5, "换材料不改板子位置和尺寸");

  // 6. 拖标签移动、拖角改大小、键盘方向键微调，且前后导出/sceneRev 不变、没有新请求、不让预览过期
  await ready();
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  const sceneBeforeDrag = await page.evaluate(() => localStorage.getItem("moss.draw.scene.v1"));
  await settled();
  const previewCountBefore = drawPreviewCount;
  const statePostBefore = drawStatePostCount;
  const postsBefore = st.posts.length;

  // 6a. 拖标签把板子往右移出图案，触发越界提醒
  const handleBox = await page.locator("#draw-board-handle").boundingBox();
  const boxBeforeMove = await boardBox();
  await page.mouse.move(handleBox.x + handleBox.width / 2, handleBox.y + handleBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(handleBox.x + handleBox.width / 2 + 260, handleBox.y + handleBox.height / 2 + 120, { steps: 8 });
  await page.mouse.up();
  await page.waitForTimeout(80);
  const boxAfterMove = await boardBox();
  assert.ok(boxAfterMove.x - boxBeforeMove.x > 200, "拖标签应平滑移动板子");
  assert.equal(await page.locator('#draw-panel[data-panel="material"]').count(), 0, "拖动结束不得误开材料弹层");

  // 越界提醒出现，且不拦开刻按钮
  await page.locator("#draw-board-overflow").waitFor({ state: "visible" });
  assert.match(await page.innerText("#draw-board-overflow"), /图案有一部分在板子外面/);
  assert.equal(await page.isDisabled("#draw-dock-send-btn"), false, "越界只提醒，不拦开刻");

  // 拖回原位，越界提醒消失
  const handleMoved = await page.locator("#draw-board-handle").boundingBox();
  await page.mouse.move(handleMoved.x + handleMoved.width / 2, handleMoved.y + handleMoved.height / 2);
  await page.mouse.down();
  await page.mouse.move(handleMoved.x + handleMoved.width / 2 - 260, handleMoved.y + handleMoved.height / 2 - 120, { steps: 8 });
  await page.mouse.up();
  await page.locator("#draw-board-overflow").waitFor({ state: "detached" });

  // 6b. 拖右下角把手改大小
  const resizeHandle = await page.locator("#draw-board-resize-handle").boundingBox();
  const widthBeforeResize = Number(await board.getAttribute("data-width-mm"));
  const heightBeforeResize = Number(await board.getAttribute("data-height-mm"));
  await page.mouse.move(resizeHandle.x + resizeHandle.width / 2, resizeHandle.y + resizeHandle.height / 2);
  await page.mouse.down();
  await page.mouse.move(resizeHandle.x + resizeHandle.width / 2 + 60, resizeHandle.y + resizeHandle.height / 2 + 40, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(80);
  const widthAfterResize = Number(await board.getAttribute("data-width-mm"));
  const heightAfterResize = Number(await board.getAttribute("data-height-mm"));
  assert.ok(widthAfterResize > widthBeforeResize && heightAfterResize > heightBeforeResize, "拖角把手应增大板子长宽");

  // 6c. 方向键微调位置
  const boxBeforeKey = await boardBox();
  await page.focus("#draw-board-handle");
  await page.keyboard.press("Shift+ArrowRight");
  await page.waitForTimeout(50);
  const boxAfterKey = await boardBox();
  assert.ok(boxAfterKey.x > boxBeforeKey.x + 5, "聚焦把手后按方向键应微调板子位置");

  // 6d. 锁住后拖不动，标签仍显示尺寸和锁的状态；解锁恢复
  await page.click("#draw-board-lock-btn");
  assert.equal(await board.getAttribute("data-locked"), "true");
  assert.match(await page.innerText("#draw-board-handle"), /已锁/);
  assert.equal(await page.locator("#draw-board-resize-handle").count(), 0, "锁住后隐藏改大小角把手");
  const lockedBox = await boardBox();
  const lockedHandle = await page.locator("#draw-board-handle").boundingBox();
  await page.mouse.move(lockedHandle.x + lockedHandle.width / 2, lockedHandle.y + lockedHandle.height / 2);
  await page.mouse.down();
  await page.mouse.move(lockedHandle.x + lockedHandle.width / 2 + 120, lockedHandle.y + lockedHandle.height / 2 + 80, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(60);
  // 若误触发了弹层先关掉（锁定拖完回弹不移板子）
  if (await page.locator("#draw-panel-close").isVisible()) await page.click("#draw-panel-close");
  const afterLockedDrag = await boardBox();
  assert.ok(Math.abs(afterLockedDrag.x - lockedBox.x) < 0.5 && Math.abs(afterLockedDrag.y - lockedBox.y) < 0.5, "锁住后拖动标签板子不动");
  await page.focus("#draw-board-handle");
  await page.keyboard.press("Shift+ArrowRight");
  await page.waitForTimeout(50);
  const afterLockedKey = await boardBox();
  assert.ok(Math.abs(afterLockedKey.x - lockedBox.x) < 0.5, "锁住后方向键不移动板子");

  // 等待超过自动预览防抖（500 ms）与场景保存防抖（600 ms），确认零新请求、预览未过期、scene 未变
  await page.waitForTimeout(800);
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  await settled();
  const sceneAfterDrag = await page.evaluate(() => localStorage.getItem("moss.draw.scene.v1"));
  assert.equal(drawPreviewCount, previewCountBefore, "拖改锁板子不得触发任何新预览请求");
  assert.equal(drawStatePostCount, statePostBefore, "拖改锁板子不得同步 /api/draw/state");
  assert.equal(st.posts.length, postsBefore, "拖改锁板子不得发出任何写请求");
  assert.equal(await page.isDisabled("#draw-dock-send-btn"), false, "移动板子不让预览过期");
  assert.deepEqual(JSON.parse(sceneAfterDrag).elements, JSON.parse(sceneBeforeDrag).elements, "导出/保存的画布元素完全不变");
  assert.equal(lastPreviewPayload?.scene_json?.elements?.some((el) => String(el.id).includes("board-material")), false);

  // 7. Excalidraw 自带弹层（搜索侧栏）打开时把手一起隐藏
  await page.click("#draw-more");
  await page.getByText("搜索文字", { exact: true }).click();
  await page.locator(".m-draw-stage .excalidraw .sidebar").waitFor({ state: "visible" });
  assert.equal(await page.locator("#draw-board-handle").isVisible(), false, "Excalidraw 侧栏打开时材料板把手隐藏");
  await page.keyboard.press("Escape");
  await page.locator(".m-draw-stage .excalidraw .sidebar").waitFor({ state: "hidden" });
  await page.locator("#draw-board-handle").waitFor({ state: "visible" });

  // 8. 切页与刷新页面后保留尺寸、位置、锁定状态
  const savedW = await board.getAttribute("data-width-mm");
  const savedH = await board.getAttribute("data-height-mm");
  const savedBoardJson = await page.evaluate(() => localStorage.getItem("moss.draw.board.v1"));
  const beforeReloadMeasure = await measureBoardVsRect();
  for (const nextPath of ["/", "/draw"]) {
    await page.evaluate((url) => {
      history.pushState({}, "", url);
      dispatchEvent(new PopStateEvent("popstate"));
    }, nextPath);
    await page.locator("#draw-keepalive").waitFor({ state: nextPath === "/draw" ? "visible" : "hidden" });
  }
  assert.equal(await board.getAttribute("data-width-mm"), savedW, "切页回来后板子宽度保留");
  assert.equal(await board.getAttribute("data-height-mm"), savedH, "切页回来后板子高度保留");
  assert.equal(await board.getAttribute("data-locked"), "true", "切页回来后板子锁定状态保留");
  await page.reload({ waitUntil: "domcontentloaded" });
  await ready();
  await page.waitForTimeout(100);
  const reloadedBoardJson = await page.evaluate(() => localStorage.getItem("moss.draw.board.v1"));
  assert.equal(await board.getAttribute("data-width-mm"), savedW);
  assert.equal(await board.getAttribute("data-height-mm"), savedH);
  assert.equal(await board.getAttribute("data-locked"), "true");
  assert.deepEqual(JSON.parse(reloadedBoardJson), JSON.parse(savedBoardJson), "刷新后本机保存的板子坐标/尺寸/锁定状态完整一致");
  const afterReloadMeasure = await measureBoardVsRect();
  const reloadErrX = Math.abs((afterReloadMeasure.rect.left - afterReloadMeasure.board.x) - beforeReloadMeasure.dxLeft * afterReloadMeasure.zoom);
  const reloadErrY = Math.abs((afterReloadMeasure.rect.top - afterReloadMeasure.board.y) - beforeReloadMeasure.dyTop * afterReloadMeasure.zoom);
  assert.ok(
    reloadErrX <= 1.5 && reloadErrY <= 1.5,
    `刷新后板子与图案相对位置保留: zoom ${beforeReloadMeasure.zoom}->${afterReloadMeasure.zoom} err=(${reloadErrX}, ${reloadErrY}) before=${JSON.stringify(beforeReloadMeasure.board)} after=${JSON.stringify(afterReloadMeasure.board)}`,
  );

  // 解锁并在板子上画一个新矩形 + 框选，确认板子不抢画布事件
  await page.click("#draw-board-lock-btn");
  assert.equal(await board.getAttribute("data-locked"), "false");
  const drawArea = await boardBox();
  await page.click("#draw-tool-shape");
  await page.click("#draw-tool-rectangle");
  await page.mouse.move(drawArea.x + 25, drawArea.y + 25);
  await page.mouse.down();
  await page.mouse.move(drawArea.x + 95, drawArea.y + 85, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(120);
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  const afterDraw = await readSceneView();
  assert.ok(afterDraw.elements.filter((e) => !e.isDeleted).length >= 2, "在板子上能正常画图");

  // 框选刚画的图形
  await page.click("#draw-tool-selection");
  await page.mouse.move(drawArea.x + 15, drawArea.y + 15);
  await page.mouse.down();
  await page.mouse.move(drawArea.x + 110, drawArea.y + 100, { steps: 6 });
  await page.mouse.up();
  await page.locator("#draw-ai-bar").waitFor({ state: "visible" });

  // 9. 存储内容损坏回退默认 100 × 80，且空画布“让图案回到画面中间”把板子放进画面
  serverScene = makeScene([]);
  await page.evaluate(() => {
    localStorage.setItem("moss.draw.board.v1", "{corrupted");
    localStorage.removeItem("moss.draw.scene.v1");
  });
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.getByText("想画什么？").waitFor();
  assert.equal(await board.getAttribute("data-width-mm"), "100");
  assert.equal(await board.getAttribute("data-height-mm"), "80");
  assert.equal(await board.getAttribute("data-locked"), "false");
  // 把空画布拖离视口再点“让图案回到画面中间”，板子回到视口内
  const stBox = await stageBox();
  await page.mouse.move(stBox.x + stBox.width / 2, stBox.y + stBox.height / 2);
  await page.mouse.wheel(800, 600);
  await page.waitForTimeout(80);
  await page.click("#draw-fit-view");
  await page.waitForTimeout(100);
  const fittedEmpty = await boardBox();
  assert.ok(
    fittedEmpty.x >= stBox.x && fittedEmpty.x + fittedEmpty.width <= stBox.x + stBox.width
      && fittedEmpty.y >= stBox.y && fittedEmpty.y + fittedEmpty.height <= stBox.y + stBox.height,
    "空画布居中视图应把板子完整放进画面",
  );

  // 10. 空板 → 手画图形 → 带 3 mm 过扫描（width_mm 比图案宽 6 mm，但 canvas_mm_per_unit=0.25）的预览返回后，
  // 板子屏幕尺寸分毫不变，刷新恢复上次预览后同样保持不变
  simulateFillOverscanMm = 3;
  const emptyBoardW = fittedEmpty.width;
  const emptyBoardH = fittedEmpty.height;
  // 清空前面留下的手填成品宽度，模拟真正留空场景
  await page.click("#draw-size");
  await page.fill("#draw-width-mm", "");
  await page.fill("#draw-height-mm", "");
  await page.click("#draw-panel-close");
  await page.waitForTimeout(80);
  const beforeDrawBox = await boardBox();
  assert.ok(
    Math.abs(beforeDrawBox.width - emptyBoardW) <= 1 && Math.abs(beforeDrawBox.height - emptyBoardH) <= 1,
    "清空成品宽度后空板尺寸不变",
  );

  // 在空板正中手画一个宽约板子一半的矩形（约 50 × 25 mm）
  await page.click("#draw-tool-shape");
  await page.click("#draw-tool-rectangle");
  await page.mouse.move(beforeDrawBox.x + beforeDrawBox.width * 0.25, beforeDrawBox.y + beforeDrawBox.height * 0.35);
  await page.mouse.down();
  await page.mouse.move(beforeDrawBox.x + beforeDrawBox.width * 0.75, beforeDrawBox.y + beforeDrawBox.height * 0.65, { steps: 6 });
  await page.mouse.up();
  // 画完刚停手（预览尚未返回时）：板子屏幕尺寸必须不变
  const rightAfterDrawBox = await boardBox();
  assert.ok(
    Math.abs(rightAfterDrawBox.width - beforeDrawBox.width) <= 1
      && Math.abs(rightAfterDrawBox.height - beforeDrawBox.height) <= 1,
    `画完未出预览前板子不得缩小或跳变: before=${beforeDrawBox.width}x${beforeDrawBox.height}, after=${rightAfterDrawBox.width}x${rightAfterDrawBox.height}`,
  );
  // 等待自动预览返回（宽含 6 mm 过扫描，但 canvas_mm_per_unit=0.25）
  await ready();
  await page.waitForTimeout(80);
  const afterPreviewBox = await boardBox();
  assert.ok(
    Math.abs(afterPreviewBox.width - beforeDrawBox.width) <= 1
      && Math.abs(afterPreviewBox.height - beforeDrawBox.height) <= 1,
    `带过扫描预览返回后板子屏幕尺寸必须分毫不变: before=${beforeDrawBox.width}x${beforeDrawBox.height}, after=${afterPreviewBox.width}x${afterPreviewBox.height}`,
  );
  // 刷新页面并通过 /api/workflow status 恢复同一份带过扫描的预览：板子仍按 canvas_mm_per_unit 保持真实比例
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  serverScene = await page.evaluate(() => localStorage.getItem("moss.draw.scene.v1"));
  await page.reload({ waitUntil: "domcontentloaded" });
  await ready();
  await page.waitForTimeout(100);
  const restoredBox = await boardBox();
  const restoredScene = await readSceneView();
  const restoredZoom = restoredScene?.appState?.zoom?.value || 1;
  const expectedBoardPx = 100 * 4 * restoredZoom;
  assert.ok(
    Math.abs(restoredBox.width - expectedBoardPx) <= 1.5,
    `重开恢复上次预览后应沿用 canvas_mm_per_unit=0.25: got=${restoredBox.width}, expected=${expectedBoardPx}`,
  );

  assert.deepEqual(st.errors, []);
  console.log("✓ 画板材料板桌面端验收通过");

  // 11. 手机端真实触控验收（CDP Input.dispatchTouchEvent）：390×844、360×740、844×390
  const touchDrag = async (cdp, x0, y0, x1, y1, steps = 8) => {
    await cdp.send("Input.dispatchTouchEvent", {
      type: "touchStart",
      touchPoints: [{ x: Math.round(x0), y: Math.round(y0), id: 1 }],
    });
    for (let i = 1; i <= steps; i += 1) {
      const t = i / steps;
      await cdp.send("Input.dispatchTouchEvent", {
        type: "touchMove",
        touchPoints: [{ x: Math.round(x0 + (x1 - x0) * t), y: Math.round(y0 + (y1 - y0) * t), id: 1 }],
      });
    }
    // 手指在目标位置停稳再松开，避免浏览器将连续 move 当成惯性甩动。
    await new Promise((resolve) => setTimeout(resolve, 150));
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  const touchPinch = async (cdp, cx, cy, r0, r1, steps = 8) => {
    const pts = (r) => [
      { x: Math.round(cx - r), y: Math.round(cy), id: 1 },
      { x: Math.round(cx + r), y: Math.round(cy), id: 2 },
    ];
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: pts(r0) });
    for (let i = 1; i <= steps; i += 1) {
      const r = r0 + ((r1 - r0) * i) / steps;
      await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: pts(r) });
    }
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  const hitsSelf = (pg, selector) =>
    pg.locator(selector).first().evaluate((el) => {
      const r = el.getBoundingClientRect();
      const target = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return Boolean(target && (el === target || el.contains(target)));
    });
  const rectsOverlap = (a, b) =>
    Boolean(a && b && a.x < b.x + b.width - 1 && a.x + a.width > b.x + 1 && a.y < b.y + b.height - 1 && a.y + a.height > b.y + 1);

  for (const vp of [
    { name: "390x844", width: 390, height: 844, fullInteraction: true },
    { name: "360x740", width: 360, height: 740, fullInteraction: false },
    { name: "844x390", width: 844, height: 390, fullInteraction: false },
  ]) {
    // 模拟电脑大屏存下的偏远视口，验证手机首次进入自动把图案和板子一起放进画面
    const desktopScene = makeScene([INIT_RECT], { scrollX: -950, scrollY: -720, zoom: { value: 1.6 } });
    const mob = await openApp(env, {
      kind: "local",
      touch: true,
      viewport: { width: vp.width, height: vp.height },
      theme: "light",
      handler: async (path, body, state) => {
        if (path === "/api/draw/state") return { exists: true, scene: desktopScene };
        if (path === "/api/draw/preview") {
          const rec = state.workflow(`mob-${vp.name}`);
          return {
            ...rec,
            draft: true,
            source_type: "draw",
            artifacts: { ...rec.artifacts, origin: "center", width_mm: 50, height_mm: 25, canvas_mm_per_unit: 0.25 },
            draw_lab: {
              content_fingerprint: "m".repeat(64),
              job_summary: {
                can_send: true,
                mode: "vector",
                material: "椴木",
                requested_thickness_mm: 3,
                actual_width_mm: 50,
                actual_height_mm: 25,
                estimated_seconds: 12,
              },
            },
          };
        }
      },
    });
    const mp = mob.page;
    mp.setDefaultTimeout(10000);
    try {
      await mob.open("/draw");
      await mp.locator("#draw-dock-send-btn:enabled").waitFor();
      await mp.waitForTimeout(250);
      const cdp = await mob.context.newCDPSession(mp);

      // 11a. 首次进入自动放进画面：整块板子落在画布区域内
      const mStage = await mp.locator('[data-testid="draw-stage"]').boundingBox();
      const mBoard = await mp.locator("#draw-material-board").boundingBox();
      assert.ok(
        mBoard.x >= mStage.x - 1 && mBoard.x + mBoard.width <= mStage.x + mStage.width + 1
          && mBoard.y >= mStage.y - 1 && mBoard.y + mBoard.height <= mStage.y + mStage.height + 1,
        `${vp.name} 首次进入应完整看到整块板: board=${JSON.stringify(mBoard)}, stage=${JSON.stringify(mStage)}`,
      );

      // 11b. 触控把手 ≥ 44 px、中心命中自己、不压急停/工具条/走边框/开始雕刻
      const mHandle = await mp.locator("#draw-board-handle").boundingBox();
      const mLock = await mp.locator("#draw-board-lock-btn").boundingBox();
      const mResize = await mp.locator("#draw-board-resize-handle").boundingBox();
      assert.ok(mHandle.height >= 44, `${vp.name} 标签高应 ≥44，实测 ${mHandle.height}`);
      assert.ok(mLock.width >= 44 && mLock.height >= 44, `${vp.name} 锁按钮应 ≥44×44`);
      assert.ok(mResize.width >= 44 && mResize.height >= 44, `${vp.name} 角把手应 ≥44×44`);
      assert.ok(await hitsSelf(mp, "#draw-board-handle"), `${vp.name} 标签中心应命中自身`);
      assert.ok(await hitsSelf(mp, "#draw-board-lock-btn"), `${vp.name} 锁按钮中心应命中自身`);
      assert.ok(await hitsSelf(mp, "#nav-estop"), `${vp.name} 急停可点`);
      assert.ok(await hitsSelf(mp, "#draw-frame"), `${vp.name} 走边框可点`);
      assert.ok(await hitsSelf(mp, "#draw-dock-send-btn"), `${vp.name} 开始雕刻可点`);
      const mBar = await mp.locator(".m-draw-board-bar").boundingBox();
      const mTools = await mp.locator(".m-draw-tools").boundingBox();
      const mFrame = await mp.locator("#draw-frame").boundingBox();
      const mSend = await mp.locator("#draw-dock-send-btn").boundingBox();
      assert.equal(rectsOverlap(mBar, mTools), false, `${vp.name} 标签不得与顶部工具条重叠`);
      assert.equal(rectsOverlap(mBar, mFrame), false, `${vp.name} 标签不得压住走边框`);
      assert.equal(rectsOverlap(mBar, mSend), false, `${vp.name} 标签不得压住开始雕刻`);

      // 11c. 把板子往上拖靠近顶栏：标签自动夹进安全区，依然居中命中自己且不被工具条或状态条盖住
      await touchDrag(
        cdp,
        mHandle.x + mHandle.width / 2,
        mHandle.y + mHandle.height / 2,
        mHandle.x + mHandle.width / 2,
        mStage.y + 8,
        8,
      );
      await mp.waitForTimeout(120);
      assert.ok(await hitsSelf(mp, "#draw-board-handle"), `${vp.name} 板子贴近上沿后标签仍应夹在可见区且点得到`);
      const clampedBar = await mp.locator(".m-draw-board-bar").boundingBox();
      const clampedTools = await mp.locator(".m-draw-tools").boundingBox();
      assert.equal(rectsOverlap(clampedBar, clampedTools), false, `${vp.name} 夹住后的标签不得被工具条盖住`);
      // 拖偏后越界提醒应完整可见、不被省略号截断
      await mp.locator("#draw-board-overflow").waitFor({ state: "visible" });
      const overflowOk = await mp.locator("#draw-board-overflow").evaluate((el) => {
        const r = el.getBoundingClientRect();
        return r.width > 0 && el.scrollWidth <= el.clientWidth + 1 && el.textContent.includes("图案有一部分在板子外面");
      });
      assert.ok(overflowOk, `${vp.name} 越界提醒应完整显示不被省略号截断`);

      if (vp.fullInteraction) {
        // 先居中再逐项测真实触摸拖动、改大小、锁定解锁、双指缩放与单指画图
        await mp.click("#draw-more");
        await mp.click("#draw-fit-view-menu");
        await mp.waitForTimeout(150);

        const b0 = await mp.locator("#draw-material-board").boundingBox();
        const h0 = await mp.locator("#draw-board-handle").boundingBox();
        await touchDrag(cdp, h0.x + h0.width / 2, h0.y + h0.height / 2, h0.x + h0.width / 2 + 45, h0.y + h0.height / 2 + 25, 8);
        await mp.waitForTimeout(100);
        const bMoved = await mp.locator("#draw-material-board").boundingBox();
        assert.ok(bMoved.x - b0.x > 30, "手机真实触摸拖动标签应移动板子");

        // 真实触摸拖右下角改大小
        const wBefore = Number(await mp.locator("#draw-material-board").getAttribute("data-width-mm"));
        const r0 = await mp.locator("#draw-board-resize-handle").boundingBox();
        await touchDrag(cdp, r0.x + r0.width / 2, r0.y + r0.height / 2, r0.x + r0.width / 2 + 36, r0.y + r0.height / 2 + 24, 8);
        await mp.waitForTimeout(100);
        const wAfter = Number(await mp.locator("#draw-material-board").getAttribute("data-width-mm"));
        assert.ok(wAfter > wBefore, `手机拖角把手应增大板子宽度: ${wBefore} -> ${wAfter}`);

        // 真实触摸锁住 -> 拖不动 -> 解锁
        const lock = mp.locator("#draw-board-lock-btn");
        await lock.tap();
        await mp.locator('#draw-board-lock-btn[aria-pressed="true"]').waitFor();
        assert.equal(await mp.locator("#draw-material-board").getAttribute("data-locked"), "true");
        const bLocked = await mp.locator("#draw-material-board").boundingBox();
        const hLocked = await mp.locator("#draw-board-handle").boundingBox();
        await touchDrag(cdp, hLocked.x + hLocked.width / 2, hLocked.y + hLocked.height / 2, hLocked.x + hLocked.width / 2 + 60, hLocked.y + hLocked.height / 2 + 40, 6);
        await mp.waitForTimeout(80);
        if (await mp.locator("#draw-panel-close").isVisible()) await mp.click("#draw-panel-close");
        const bAfterLocked = await mp.locator("#draw-material-board").boundingBox();
        assert.ok(Math.abs(bAfterLocked.x - bLocked.x) < 1 && Math.abs(bAfterLocked.y - bLocked.y) < 1, "手机锁住后触摸拖不动");
        await lock.tap();
        await mp.locator('#draw-board-lock-btn[aria-pressed="false"]').waitFor();
        assert.equal(await mp.locator("#draw-material-board").getAttribute("data-locked"), "false");

        // 双指缩放：验证缩放后板子与图案相对屏幕位置误差 ≤ 1 px
        const readMobGeometry = async () => {
          await mp.waitForTimeout(120);
          await mp.evaluate(() => window.dispatchEvent(new Event("pagehide")));
          const stBox = await mp.locator('[data-testid="draw-stage"]').boundingBox();
          const bdBox = await mp.locator("#draw-material-board").boundingBox();
          const sc = await mp.evaluate(() => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}"));
          const el = (sc.elements || []).find((e) => e.id === RECT_ID);
          const z = sc.appState.zoom.value;
          const rx = stBox.x + (el.x + sc.appState.scrollX) * z;
          const ry = stBox.y + (el.y + sc.appState.scrollY) * z;
          return { zoom: z, bdBox, rx, ry, dx: (rx - bdBox.x) / z, dy: (ry - bdBox.y) / z };
        };
        const p0 = await readMobGeometry();
        await touchPinch(cdp, mStage.x + mStage.width / 2, mStage.y + mStage.height * 0.58, 35, 95, 10);
        const p1 = await readMobGeometry();
        assert.ok(Math.abs(p1.zoom - p0.zoom) > 0.05, `双指捏合应改变缩放倍率: ${p0.zoom} -> ${p1.zoom}`);
        const pErrX = Math.abs((p1.rx - p1.bdBox.x) - p0.dx * p1.zoom);
        const pErrY = Math.abs((p1.ry - p1.bdBox.y) - p0.dy * p1.zoom);
        assert.ok(pErrX <= 1 && pErrY <= 1, `双指缩放后相对位置误差应 ≤ 1px: dx=${pErrX}, dy=${pErrY}`);

        // 单指在板子上画图不会误拖板子
        await mp.click("#draw-more");
        await mp.click("#draw-fit-view-menu");
        await mp.waitForTimeout(150);
        const bdStay = await mp.locator("#draw-material-board").boundingBox();
        await mp.click("#draw-tool-shape");
        await mp.click("#draw-tool-rectangle");
        await touchDrag(cdp, bdStay.x + 28, bdStay.y + 28, bdStay.x + 88, bdStay.y + 72, 6);
        await mp.waitForTimeout(150);
        const bdAfterDraw = await mp.locator("#draw-material-board").boundingBox();
        assert.ok(Math.abs(bdAfterDraw.x - bdStay.x) < 1 && Math.abs(bdAfterDraw.y - bdStay.y) < 1, "单指在板子上画图不得误拖板子");
        await mp.evaluate(() => window.dispatchEvent(new Event("pagehide")));
        const drawnCount = await mp.evaluate(() => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}").elements?.filter((e) => !e.isDeleted).length || 0);
        assert.ok(drawnCount >= 2, "手机单指在板子上应正常画出新图形");
      }

      assert.deepEqual(mob.st.errors, [], `${vp.name} 页面无异常`);
    } finally {
      await mob.context.close();
    }
  }
  console.log("✓ 画板材料板桌面 + 手机端真实触摸验收全部通过");
} finally {
  await context.close();
  await env.close();
}

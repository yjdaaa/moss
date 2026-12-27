// TwinSheet 纯状态逻辑、1:1 真实比例工作区（含中心负坐标与左下角起点）、实时进度与深浅调色板测试。
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { parseGcodeToolpath } from "../src/features/twin/twinState.js";
import {
  detectToolpathOriginKind,
  formatTwinClock,
  isLiveTwinSource,
  resolveTwinLiveProgress,
  resolveTwinSheetWorkspace,
} from "../src/features/twin/twinSheetState.js";
import {
  DEMO_90MM_CENTER_GCODE,
  DEMO_BOTTOM_LEFT_GCODE,
  DEMO_MOSS_CENTER_GCODE,
} from "../src/features/twin/twinDemoSources.js";
import { applyStagePalette, stagePalette } from "../src/twin/stagePalette.js";
import {
  burnStyleFor,
  claimTwinStageOwner,
  isActiveTwinStageOwner,
  releaseTwinStageOwner,
} from "../src/twin/stageVisuals.js";

test("resolveTwinSheetWorkspace：90 mm 图案按真实 1:1 比例显示不变形，且绝不读旧页 80 mm 本地配置", () => {
  const tp90 = parseGcodeToolpath(DEMO_90MM_CENTER_GCODE);
  assert.equal(tp90.bounds.widthMm, 90);
  assert.equal(tp90.bounds.heightMm, 45);
  assert.equal(tp90.bounds.minX, -45);
  assert.equal(tp90.bounds.maxX, 45);

  const ws = resolveTwinSheetWorkspace(tp90, { material: "椴木", thickness_mm: 3 }, null);
  assert.equal(ws.toolpathScaleX, 1, "90 mm 图案 X 轴不得被压缩变形");
  assert.equal(ws.toolpathScaleY, 1, "90 mm 图案 Y 轴不得被压缩变形");
  assert.equal(ws.material.autoSize, true);
  assert.ok(ws.material.widthMm >= 90 && ws.material.widthMm <= ws.xTravelMm);
  assert.ok(ws.material.heightMm >= 45 && ws.material.heightMm <= ws.yTravelMm);
  assert.equal(ws.originKind, "center");

  // 验证世界坐标中刀路包围盒完全落在木板内且居中对称
  const worldMinX = ws.toolpathOffsetX + tp90.bounds.minX * ws.toolpathScaleX;
  const worldMaxX = ws.toolpathOffsetX + tp90.bounds.maxX * ws.toolpathScaleX;
  const worldMinY = ws.toolpathOffsetY + tp90.bounds.minY * ws.toolpathScaleY;
  const worldMaxY = ws.toolpathOffsetY + tp90.bounds.maxY * ws.toolpathScaleY;
  assert.ok(Math.abs((worldMaxX - worldMinX) - 90) < 0.01, "世界坐标宽度必须严格等于 90 mm");
  assert.ok(Math.abs((worldMaxY - worldMinY) - 45) < 0.01, "世界坐标高度必须严格等于 45 mm");
  assert.ok(worldMinX >= ws.offsetX - 0.01 && worldMaxX <= ws.offsetX + ws.material.widthMm + 0.01);
  assert.ok(worldMinY >= ws.offsetY - 0.01 && worldMaxY <= ws.offsetY + ws.material.heightMm + 0.01);
  // 中心起点 (0, 0) 应恰好落在木板正中
  const boardCenterX = ws.offsetX + ws.material.widthMm / 2;
  const boardCenterY = ws.offsetY + ws.material.heightMm / 2;
  assert.ok(Math.abs(ws.toolpathOffsetX - boardCenterX) < 0.15, "正中间起点 (0,0) 应落在木板水平正中");
  assert.ok(Math.abs(ws.toolpathOffsetY - boardCenterY) < 0.15, "正中间起点 (0,0) 应落在木板垂直正中");
});

test("resolveTwinSheetWorkspace：左下角起点和中心起点图案都精确落在木板内", () => {
  const tpBl = parseGcodeToolpath(DEMO_BOTTOM_LEFT_GCODE);
  assert.equal(detectToolpathOriginKind(tpBl.bounds), "bottom_left");
  const wsBl = resolveTwinSheetWorkspace(tpBl, { material: "樱桃木", thickness_mm: 4 }, { x_travel_mm: 100, y_travel_mm: 100 });
  assert.equal(wsBl.toolpathScaleX, 1);
  assert.equal(wsBl.toolpathScaleY, 1);
  assert.equal(wsBl.originKind, "bottom_left");
  const blWorldMinX = wsBl.toolpathOffsetX + tpBl.bounds.minX;
  const blWorldMaxX = wsBl.toolpathOffsetX + tpBl.bounds.maxX;
  const blWorldMinY = wsBl.toolpathOffsetY + tpBl.bounds.minY;
  const blWorldMaxY = wsBl.toolpathOffsetY + tpBl.bounds.maxY;
  assert.ok(blWorldMinX >= wsBl.offsetX - 0.01 && blWorldMaxX <= wsBl.offsetX + wsBl.material.widthMm + 0.01);
  assert.ok(blWorldMinY >= wsBl.offsetY - 0.01 && blWorldMaxY <= wsBl.offsetY + wsBl.material.heightMm + 0.01);
  // 左下角起点 (0, 0) 应落在图案左下角，且左右留白对称
  const leftMargin = blWorldMinX - wsBl.offsetX;
  const rightMargin = (wsBl.offsetX + wsBl.material.widthMm) - blWorldMaxX;
  assert.ok(Math.abs(leftMargin - rightMargin) < 0.15, "左下角起点图案应在木板上居中留白");

  // 超过默认 100 mm 的 140×70 mm 图案同样 1:1 显示不被压扁
  const tpLarge = parseGcodeToolpath("G21 G90\nG0 X-70 Y-35\nM3 S500\nG1 X70 Y35 F1200\nM5 S0\n");
  const wsLarge = resolveTwinSheetWorkspace(tpLarge, { material: "胡桃木" }, { x_travel_mm: 100, y_travel_mm: 100 });
  assert.equal(wsLarge.toolpathScaleX, 1);
  assert.equal(wsLarge.toolpathScaleY, 1);
  assert.ok(wsLarge.xTravelMm >= 140);
  assert.ok(wsLarge.material.widthMm >= 140);

  // MOSS 演示刀路（带显式木牌外框 78×46 mm）同样完美居中
  const tpMoss = parseGcodeToolpath(DEMO_MOSS_CENTER_GCODE);
  const wsMoss = resolveTwinSheetWorkspace(tpMoss, { boardWidthMm: 78, boardHeightMm: 46, material: "椴木" });
  assert.equal(wsMoss.material.widthMm, 78);
  assert.equal(wsMoss.material.heightMm, 46);
  assert.equal(wsMoss.toolpathScaleX, 1);
  assert.equal(wsMoss.toolpathScaleY, 1);
});

test("实时进度与时间格式化：读不到真实进度就写进度未知，绝不用旧数字冒充", () => {
  assert.equal(formatTwinClock(0), "0:00");
  assert.equal(formatTwinClock(101), "1:41");
  assert.equal(formatTwinClock(3665), "1:01:05");
  assert.equal(formatTwinClock(NaN), "--:--");

  assert.equal(isLiveTwinSource({ status: "sending" }), true);
  assert.equal(isLiveTwinSource({ status: "preview_ready", send_result: { running: true } }), true);
  assert.equal(isLiveTwinSource({ status: "preview_ready" }), false);

  // 正常流式发送
  const okLive = resolveTwinLiveProgress({
    toolpath: { totalLines: 100 },
    sendResult: { running: true, lines_sent: 42, total_lines: 100 },
    progressUnknown: false,
  });
  assert.equal(okLive.known, true);
  assert.equal(okLive.percent, 42);
  assert.equal(okLive.label, "实时 · 跟着机器走 · 42%");

  // 轮询出错 / 断连 → 必须报进度未知，不能继续报 42%
  const failedLive = resolveTwinLiveProgress({
    toolpath: { totalLines: 100 },
    sendResult: { running: true, lines_sent: 42, total_lines: 100 },
    progressUnknown: true,
  });
  assert.equal(failedLive.known, false);
  assert.equal(failedLive.percent, null);
  assert.equal(failedLive.label, "实时 · 进度未知");

  // 缺少行数且无 SD 百分比 → 进度未知
  const missingLines = resolveTwinLiveProgress({
    toolpath: { totalLines: 100 },
    sendResult: { running: true },
    progressUnknown: false,
  });
  assert.equal(missingLines.known, false);
  assert.equal(missingLines.label, "实时 · 进度未知");

  // SD 脱机汇报真实百分比
  const sdLive = resolveTwinLiveProgress({
    toolpath: { totalLines: 0 },
    sendResult: { running: true },
    telemetry: { sd: { percent: 67.8 } },
    progressUnknown: false,
  });
  assert.equal(sdLive.known, true);
  assert.equal(sdLive.percent, 67);
  assert.equal(sdLive.label, "实时 · 跟着机器走 · 67%");
});

test("stagePalette 原地更新浅色与深色灯光、阴影与待刻刀路线色，不重建场景", () => {
  const light = stagePalette("light");
  const dark = stagePalette("dark");
  assert.notDeepEqual(light.todoLineRgb, dark.todoLineRgb, "浅色和深色主题的待刻刀路线色须分开适配对比度");

  const mockColor = () => ({ hex: 0, setHex(v) { this.hex = v; } });
  let renderRequested = 0;
  const ctx = {
    hemiLight: { color: mockColor(), groundColor: mockColor(), intensity: 0 },
    keyLight: { color: mockColor(), intensity: 0 },
    rimLight: { color: mockColor(), intensity: 0 },
    scene: { environmentIntensity: 0 },
    renderer: { toneMappingExposure: 0 },
    shadowFloorMat: { opacity: 0 },
    vectorCutLine: { material: { uniforms: { uTodoColor: { value: { r: 0, g: 0, b: 0, set(r, g, b) { this.r = r; this.g = g; this.b = b; } } } } } },
    spotRingMesh: { material: { color: mockColor() } },
    requestRender: () => { renderRequested += 1; },
  };
  applyStagePalette(ctx, "light");
  assert.equal(ctx.theme, "light");
  assert.equal(ctx.shadowFloorMat.opacity, light.shadowOpacity);
  assert.equal(ctx.vectorCutLine.material.uniforms.uTodoColor.value.r, light.todoLineRgb[0]);
  assert.equal(renderRequested, 1);

  applyStagePalette(ctx, "dark");
  assert.equal(ctx.theme, "dark");
  assert.equal(ctx.shadowFloorMat.opacity, dark.shadowOpacity);
  assert.equal(ctx.vectorCutLine.material.uniforms.uTodoColor.value.r, dark.todoLineRgb[0]);
  assert.equal(renderRequested, 2);
});

test("burnStyleFor 采信 materials/materialLook.js 的真实刻痕色与混合模式，且画布所有权栈支持并存互斥与归还", () => {
  const bass = burnStyleFor("椴木", { kind: "basswood", ink: "#4a2a10", blend: "multiply" });
  assert.equal(bass.rgb, "74, 42, 16");
  assert.equal(bass.blend, "multiply");

  const acr = burnStyleFor("亚克力", { kind: "acrylic", ink: "#ffffff", blend: "normal" });
  assert.equal(acr.rgb, "255, 255, 255");
  assert.equal(acr.blend, "normal");

  // 画布所有权互斥：旧页先占 → 弹层接管（通知旧页让位）→ 弹层关闭（通知旧页收回）
  const events = [];
  const oldPage = Symbol("old-page");
  const sheet = Symbol("sheet");
  claimTwinStageOwner(oldPage, {
    onDisplaced: () => events.push("old-displaced"),
    onReclaim: () => events.push("old-reclaim"),
  });
  assert.equal(isActiveTwinStageOwner(oldPage), true);

  claimTwinStageOwner(sheet, {
    onDisplaced: () => events.push("sheet-displaced"),
    onReclaim: () => events.push("sheet-reclaim"),
  });
  assert.equal(isActiveTwinStageOwner(oldPage), false);
  assert.equal(isActiveTwinStageOwner(sheet), true);

  releaseTwinStageOwner(sheet);
  assert.equal(isActiveTwinStageOwner(oldPage), true);
  assert.deepEqual(events, ["old-displaced", "old-reclaim"]);
  releaseTwinStageOwner(oldPage);
});

test("TwinSheet 源码安全门禁：懒加载三维代码、不静态导入 three、不读旧材料缓存、不含机器运动入口", () => {
  const sheetSrc = readFileSync(new URL("../src/features/twin/TwinSheet.jsx", import.meta.url), "utf8");
  assert.match(sheetSrc, /lazy\(\(\)\s*=>\s*import\("\.\/TwinCanvas\.jsx"\)\)/, "TwinSheet 必须懒加载 TwinCanvas");
  assert.doesNotMatch(sheetSrc, /from\s+["']three["']/, "TwinSheet 本体不得静态引入 three");
  assert.doesNotMatch(sheetSrc, /TwinStage3D/, "TwinSheet 本体不得静态引入 TwinStage3D");
  assert.doesNotMatch(sheetSrc, /moss_yisu_material_config_v1/, "TwinSheet 不得读取旧材料配置");
  assert.doesNotMatch(sheetSrc, /confirm_send|\/api\/device\/framing|\/api\/safe-action/, "TwinSheet 内严禁放任何让机器动的动作");
  assert.match(sheetSrc, /abandonOnEstop=\{false\}/, "按急停不得关闭立体看看弹层");
  assert.match(sheetSrc, /onEstopPressed\(/, "按急停须立即暂停播放");
});

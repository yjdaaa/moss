import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";

const { classifyMakeFile, handleMakeDxfFile, routeMakeFile } = await ssrLoadModule("/src/engrave/makeFileRouter.js");
const { resolveMakeOriginPolicy } = await ssrLoadModule("/src/features/make/makeOriginPolicy.js");
const { computeSlabLayout } = await ssrLoadModule("/src/features/make/MakePreviewStage.jsx");

const SIMPLE_DXF = [
  "0", "SECTION",
  "2", "HEADER",
  "9", "$INSUNITS",
  "70", "4",
  "0", "ENDSEC",
  "0", "SECTION",
  "2", "ENTITIES",
  "0", "LINE",
  "10", "0", "20", "0",
  "11", "40", "21", "0",
  "0", "LINE",
  "10", "40", "20", "0",
  "11", "40", "21", "20",
  "0", "LINE",
  "10", "40", "20", "20",
  "11", "0", "21", "20",
  "0", "LINE",
  "10", "0", "20", "20",
  "11", "0", "21", "0",
  "0", "ENDSEC",
  "0", "EOF",
].join("\n");

test("makeFileRouter：.svg / .dxf 仅本地清洗移交画板、绝不上传；.gcode / .nc 走上传；不支持的后缀拒绝", async () => {
  assert.equal(classifyMakeFile({ name: "logo.SVG", type: "" }), "svg");
  assert.equal(classifyMakeFile({ name: "part.dxf", type: "" }), "dxf");
  assert.equal(classifyMakeFile({ name: "cut.gcode", type: "" }), "gcode");
  assert.equal(classifyMakeFile({ name: "cut.NC", type: "" }), "gcode");
  assert.equal(classifyMakeFile({ name: "snow.jpg", type: "image/jpeg" }), "image");
  assert.equal(classifyMakeFile({ name: "bad.exe", type: "" }), "unsupported");

  // 1) .svg 绝不调用 uploadRaw
  let uploadCalls = 0;
  const offered = [];
  const navs = [];
  const svgFile = {
    name: "badge.svg",
    type: "image/svg+xml",
    size: 120,
    text: async () => "<svg viewBox='0 0 20 10'><rect width='20' height='10'/></svg>",
  };
  const svgRes = await routeMakeFile(svgFile, {
    mode: "file",
    uploadRaw: async () => {
      uploadCalls += 1;
      return { ok: true, data: { success: true } };
    },
    extractSvg: () => ({
      data: { version: 1, size: [20, 10], paths: [] },
      sizeMm: { width: 20, height: 10 },
      ignored: {},
      report: null,
      svg: "<svg/>",
    }),
    offerVector: (payload) => offered.push(payload),
    onNavigate: (path) => navs.push(path),
    alert: () => {},
  });
  assert.equal(svgRes.route, "draw");
  assert.equal(svgRes.ok, true);
  assert.equal(uploadCalls, 0, ".svg 绝不能调用上传接口");
  assert.equal(offered.length, 1);
  assert.deepEqual(navs, ["/draw"]);

  // 2) .dxf 真实本地解析后移交画板，绝不调用 uploadRaw
  const dxfFile = {
    name: "bracket.dxf",
    type: "",
    size: SIMPLE_DXF.length,
    text: async () => SIMPLE_DXF,
  };
  const dxfRes = await routeMakeFile(dxfFile, {
    mode: "file",
    uploadRaw: async () => {
      uploadCalls += 1;
      return { ok: true, data: { success: true } };
    },
    offerVector: (payload) => offered.push(payload),
    onNavigate: (path) => navs.push(path),
    alert: () => {},
  });
  assert.equal(dxfRes.route, "draw");
  assert.equal(dxfRes.ok, true);
  assert.equal(uploadCalls, 0, ".dxf 绝不能调用上传接口");
  assert.equal(offered.length, 2);
  assert.equal(offered[1].kind, "dxf");
  assert.equal(offered[1].sizeMm.width, 40);
  assert.equal(offered[1].sizeMm.height, 20);
  assert.deepEqual(navs, ["/draw", "/draw"]);

  // 3) .gcode / .nc 上传解析
  const gcodeFile = { name: "box.nc", type: "text/plain", size: 64 };
  const gcodeRes = await routeMakeFile(gcodeFile, {
    mode: "file",
    uploadRaw: async (_file, name) => {
      uploadCalls += 1;
      return { ok: true, data: { success: true, result: { file_path: `uploads/${name}` } } };
    },
    alert: () => {},
  });
  assert.equal(gcodeRes.route, "gcode");
  assert.equal(gcodeRes.ok, true);
  assert.equal(gcodeRes.filePath, "uploads/box.nc");
  assert.equal(uploadCalls, 1);

  // 4) 超大 DXF 直接本地拒绝，不上传
  let alerted = "";
  const bigDxf = await handleMakeDxfFile(
    { name: "huge.dxf", size: 99 * 1024 * 1024, text: async () => "" },
    { alert: (m) => { alerted = m; } },
  );
  assert.equal(bigDxf.ok, false);
  assert.match(alerted, /太大/);
  assert.equal(uploadCalls, 1);
});

test("【安全】回归 2 & 4 & 5：文件起点不可选且按 X0 Y0、无范围不画红十字；照片默认正中间；统一用“正中间”", () => {
  const filePolicy = resolveMakeOriginPolicy({ tool: "file", textOrigin: "center" });
  assert.equal(filePolicy.canChoose, false, "打开文件一律不可选起点");
  assert.equal(filePolicy.origin, "file_defined");
  assert.match(filePolicy.subtitle, /X0 Y0/);
  assert.match(filePolicy.footerHint, /X0 Y0/);
  assert.doesNotMatch(`${filePolicy.valueLabel}${filePolicy.subtitle}${filePolicy.footerHint}`, /左下角|开发中/);

  // 即使外部误传额外参数，文件也绝不能放开选择
  const filePolicyForced = resolveMakeOriginPolicy({
    tool: "file",
    textOrigin: "center",
    allowNonTextCenterOrigin: true,
  });
  assert.equal(filePolicyForced.canChoose, false);

  // 文件无 frame_mm 时算不出 X0 Y0 位置 -> 不画红十字
  const gcodeNoFrame = computeSlabLayout({
    workflow: { source_type: "gcode", artifacts: { width_mm: 54, height_mm: 36 } },
    origin: "file_defined",
  });
  assert.equal(gcodeNoFrame.showOriginCrosshair, false, "算不出 X0 Y0 时不得画红十字");

  // 文件有真实 frame_mm 时按真实 X0 Y0 位置画红十字
  const gcodeWithFrame = computeSlabLayout({
    workflow: {
      source_type: "gcode",
      artifacts: {
        width_mm: 40,
        height_mm: 20,
        board_width_mm: 80,
        board_height_mm: 40,
        frame_mm: { min_x: -10, max_x: 30, min_y: 0, max_y: 20 },
      },
    },
    origin: "file_defined",
  });
  assert.equal(gcodeWithFrame.showOriginCrosshair, true);
  assert.equal(gcodeWithFrame.originXPct, 37.5);
  assert.equal(gcodeWithFrame.originYPct, 75);

  // 文字与照片统一用“正中间”（不用“木牌中心”），且照片放开选择默认正中间
  const textCenter = resolveMakeOriginPolicy({
    tool: "text",
    textOrigin: "center",
    workflowOriginNote: "开刻前把激光头移到木牌中心",
  });
  assert.equal(textCenter.canChoose, true);
  assert.equal(textCenter.valueLabel, "正中间");
  assert.doesNotMatch(textCenter.footerHint, /木牌中心/);
  assert.match(textCenter.footerHint, /正中间/);

  const photoDefault = resolveMakeOriginPolicy({ tool: "image", imageOrigin: "center" });
  assert.equal(photoDefault.canChoose, true, "照片应放开选择正中间 / 左下角");
  assert.equal(photoDefault.origin, "center");
  assert.equal(photoDefault.valueLabel, "正中间");
  assert.match(photoDefault.footerHint, /正中间/);
});

test("computeSlabLayout：按真实数据计算木板比例与起点红十字位置", () => {
  const centerLayout = computeSlabLayout({
    workflow: { artifacts: { width_mm: 40, height_mm: 20, board_width_mm: 80, board_height_mm: 40 } },
    origin: "center",
  });
  assert.equal(centerLayout.boardW, 80);
  assert.equal(centerLayout.boardH, 40);
  assert.equal(centerLayout.artWidthPct, 50);
  assert.equal(centerLayout.artHeightPct, 50);
  assert.equal(centerLayout.originXPct, 50);
  assert.equal(centerLayout.originYPct, 50);

  const lowerLeftLayout = computeSlabLayout({
    workflow: { artifacts: { width_mm: 40, height_mm: 20, board_width_mm: 80, board_height_mm: 40 } },
    origin: "lower_left",
  });
  assert.equal(lowerLeftLayout.originXPct, 25);
  assert.equal(lowerLeftLayout.originYPct, 75);
});

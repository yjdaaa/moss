import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";

const { MAX_UPLOAD_BYTES, classifyMakeFile, decideHomeMakePick, handleMakeDxfFile, routeMakeFile } = await ssrLoadModule("/src/engrave/makeFileRouter.js");
const { resolveMakeOriginPolicy } = await ssrLoadModule("/src/features/make/makeOriginPolicy.js");
const { computeSlabLayout } = await ssrLoadModule("/src/features/make/MakePreviewStage.jsx");
const { claimIncomingMakeFile } = await ssrLoadModule("/src/features/make/makeSheetHooks.js");
const { isBitmapImagePath, resolveOriginalPhotoCandidates } = await ssrLoadModule("/src/features/make/useOriginalPhoto.js");
const { clampSplit, splitValueText, computeBurnClipLeftPct } = await ssrLoadModule("/src/features/make/PhotoCompareOverlay.jsx");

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

test("computeSlabLayout：统一毫米坐标换算（居中、左下角含过扫描、木牌外框、照片描边、两点对位、缺数据）", () => {
  // 1) 写字居中（带木牌外框 80×40，文字/外框 40×20 居中）
  const centerLayout = computeSlabLayout({
    workflow: {
      source_type: "text",
      artifacts: {
        width_mm: 40,
        height_mm: 20,
        board_width_mm: 80,
        board_height_mm: 40,
        origin: "center",
        frame_mm: { min_x: -20, max_x: 20, min_y: -10, max_y: 10 },
        frame_hull_mm: [[-20, -10], [20, -10], [20, 10], [-20, 10]],
      },
    },
    origin: "center",
    isTransparent: true,
  });
  assert.equal(centerLayout.showOriginCrosshair, true);
  assert.equal(centerLayout.boardW, 80);
  assert.equal(centerLayout.boardH, 40);
  assert.equal(centerLayout.artWidthPct, 50);
  assert.equal(centerLayout.artHeightPct, 50);
  assert.equal(centerLayout.leftPct, 25);
  assert.equal(centerLayout.topPct, 25);
  assert.equal(centerLayout.originXPct, 50);
  assert.equal(centerLayout.originYPct, 50);

  // 2) 带木牌左下角起刻：木牌 60×30，外框内缩 2mm（[2,58]×[2,28]），红十字在木牌左下角 (0,0)
  const boardLowerLeft = computeSlabLayout({
    workflow: {
      source_type: "text",
      artifacts: {
        width_mm: 56,
        height_mm: 26,
        board_width_mm: 60,
        board_height_mm: 30,
        origin: "lower_left",
        frame_mm: { min_x: 2, max_x: 58, min_y: 2, max_y: 28 },
        frame_hull_mm: [[2, 2], [58, 2], [58, 28], [2, 28]],
      },
    },
    origin: "lower_left",
    isTransparent: true,
  });
  assert.equal(boardLowerLeft.showOriginCrosshair, true);
  assert.equal(boardLowerLeft.boardW, 60);
  assert.equal(boardLowerLeft.boardH, 30);
  assert.ok(Math.abs(boardLowerLeft.originXPct - 0) < 0.05, `红十字 X 应在 0%，实际 ${boardLowerLeft.originXPct}`);
  assert.ok(Math.abs(boardLowerLeft.originYPct - 100) < 0.05, `红十字 Y 应在 100%，实际 ${boardLowerLeft.originYPct}`);
  assert.ok(Math.abs(boardLowerLeft.leftPct - (2 / 60) * 100) < 0.1);
  assert.ok(Math.abs(boardLowerLeft.topPct - (2 / 30) * 100) < 0.1);

  // 3) 极扁长文字居中（如 61×10.9 mm）：墨迹中心必须与红十字中心完全重合（偏差 < 0.1%）
  const flatText = computeSlabLayout({
    workflow: {
      source_type: "text",
      artifacts: {
        width_mm: 61,
        height_mm: 10.9,
        origin: "center",
        frame_mm: { min_x: -30.5, max_x: 30.5, min_y: -5.45, max_y: 5.45 },
        frame_hull_mm: [[-30.5, -5.45], [30.5, -5.45], [30.5, 5.45], [-30.5, 5.45]],
      },
    },
    origin: "center",
    isTransparent: true,
  });
  assert.equal(flatText.showOriginCrosshair, true);
  const flatCenterX = flatText.leftPct + flatText.artWidthPct / 2;
  const flatCenterY = flatText.topPct + flatText.artHeightPct / 2;
  assert.ok(Math.abs(flatCenterX - flatText.originXPct) < 0.1, `扁长文字 X 中心偏差过大: ${flatCenterX} vs ${flatText.originXPct}`);
  assert.ok(Math.abs(flatCenterY - flatText.originYPct) < 0.1, `扁长文字 Y 中心偏差过大: ${flatCenterY} vs ${flatText.originYPct}`);

  // 4) 照片涂满左下角（60×40 mm + 过扫描 2.5 mm，不透明图）：
  // frame_mm 为 [0, 65]×[0, 40]，图像真实幅面必须扣掉左右过扫描落在 [2.5, 62.5]×[0, 40]，红十字仍在 (0,0)
  const photoLowerLeft = computeSlabLayout({
    workflow: {
      source_type: "image",
      artifacts: {
        engraving_mode: "raster",
        width_mm: 60,
        height_mm: 40,
        origin: "lower_left",
        scan_options: { overscan_mm: 2.5 },
        frame_mm: { min_x: 0, max_x: 65, min_y: 0, max_y: 40 },
        frame_hull_mm: [[5, 2], [60, 2], [60, 38], [5, 38]],
      },
    },
    origin: "lower_left",
    isTransparent: false,
  });
  assert.equal(photoLowerLeft.showOriginCrosshair, true);
  // 图案宽 60mm，红十字在图案左边缘左侧 2.5mm 处、与图案底边齐平
  const expectedOverscanPct = (2.5 / photoLowerLeft.boardW) * 100;
  const actualOverscanPct = photoLowerLeft.leftPct - photoLowerLeft.originXPct;
  assert.ok(
    Math.abs(actualOverscanPct - expectedOverscanPct) < 0.15,
    `照片左下角起刻红十字应在图片左缘左侧 2.5 mm（${expectedOverscanPct.toFixed(2)}%），实际差 ${actualOverscanPct.toFixed(2)}%`,
  );
  assert.ok(
    Math.abs(photoLowerLeft.topPct + photoLowerLeft.artHeightPct - photoLowerLeft.originYPct) < 0.1,
    "照片左下角起刻红十字 Y 应对齐图片底边",
  );
  assert.ok(
    Math.abs(photoLowerLeft.artWidthPct - (60 / photoLowerLeft.boardW) * 100) < 0.15,
    "不透明照片宽度应为真实 60 mm（扣掉 2×2.5 过扫描）",
  );

  // 5) 照片描边（透明图，总幅面 60×40 居中 [-30,30]×[-20,20]，但实际轮廓只在右侧 [0, 25]×[-10, 15]）：
  // 透明图墨迹框必须对到 frame_hull_mm 而不是整幅 60×40
  const photoOutline = computeSlabLayout({
    workflow: {
      source_type: "image",
      artifacts: {
        engraving_mode: "outline",
        width_mm: 60,
        height_mm: 40,
        origin: "center",
        frame_mm: { min_x: -30, max_x: 30, min_y: -20, max_y: 20 },
        frame_hull_mm: [[0, -10], [25, -10], [25, 15], [0, 15]],
      },
    },
    origin: "center",
    isTransparent: true,
  });
  assert.equal(photoOutline.showOriginCrosshair, true);
  assert.ok(
    Math.abs(photoOutline.leftPct - photoOutline.originXPct) < 0.1,
    `照片描边透明图左缘 x=0 应对准红十字 X (${photoOutline.originXPct}%)，实际 ${photoOutline.leftPct}%`,
  );
  assert.ok(
    Math.abs(photoOutline.artWidthPct - (25 / photoOutline.boardW) * 100) < 0.15,
    "照片描边透明图宽度应对准 hull 宽 25 mm",
  );

  // 6) 两点对位：原点 (0,0) 在第 2 个标记点（图案在 [-50, -10]×[5, 25]），不得瞎猜右下角
  const regLayout = computeSlabLayout({
    workflow: {
      source_type: "text",
      registration: { start_point: "mark_2" },
      artifacts: {
        width_mm: 40,
        height_mm: 20,
        origin: "registration_mark_2",
        frame_mm: { min_x: -50, max_x: -10, min_y: 5, max_y: 25 },
        frame_hull_mm: [[-50, 5], [-10, 5], [-10, 25], [-50, 25]],
      },
    },
    origin: "point2",
    isTransparent: true,
  });
  assert.equal(regLayout.showOriginCrosshair, true);
  assert.ok(regLayout.originXPct > regLayout.leftPct + regLayout.artWidthPct, "对位原点 x=0 应在图案最右 x=-10 的右侧");
  assert.ok(regLayout.originYPct > regLayout.topPct + regLayout.artHeightPct, "对位原点 y=0 应在图案最底 y=5 的下方");
  assert.ok(regLayout.originXPct > 0 && regLayout.originXPct < 100 && regLayout.originYPct > 0 && regLayout.originYPct < 100, "红十字应在木板范围内完整可见");

  // 7) 缺坐标数据（无 frame_mm 且无 frame_hull_mm）：无论文字/照片/G 码一律不画红十字，不猜
  const missingCoords = computeSlabLayout({
    workflow: {
      source_type: "text",
      artifacts: { width_mm: 40, height_mm: 20 },
    },
    origin: "center",
    isTransparent: true,
  });
  assert.equal(missingCoords.showOriginCrosshair, false, "缺 frame_mm 与 frame_hull_mm 时绝不猜红十字位置");

  // 8) compareBox：光栅照片与 artBox 严格重合；线稿照片按整图对齐并给出刻痕相对偏移
  assert.equal(photoLowerLeft.compareBox.leftPct, photoLowerLeft.leftPct);
  assert.equal(photoLowerLeft.compareBox.topPct, photoLowerLeft.topPct);
  assert.equal(photoLowerLeft.compareBox.widthPct, photoLowerLeft.artWidthPct);
  assert.equal(photoLowerLeft.compareBox.heightPct, photoLowerLeft.artHeightPct);
  assert.equal(photoLowerLeft.compareBox.burnLeftPct, 0);
  assert.equal(photoLowerLeft.compareBox.burnWidthPct, 100);

  // photoOutline：frame_mm [-30,30]×[-20,20]（宽 60），hull [0,25]×[-10,15]（左偏 30/60=50%，宽 25/60=41.67%）
  assert.ok(Math.abs(photoOutline.compareBox.burnLeftPct - 50) < 0.1, `线稿刻痕左偏应为 50%，实际 ${photoOutline.compareBox.burnLeftPct}`);
  assert.ok(Math.abs(photoOutline.compareBox.burnWidthPct - 41.67) < 0.1, `线稿刻痕宽度比应为 41.67%，实际 ${photoOutline.compareBox.burnWidthPct}`);
  assert.ok(Math.abs(photoOutline.compareBox.burnTopPct - 12.5) < 0.1, `线稿刻痕上偏应为 12.5%，实际 ${photoOutline.compareBox.burnTopPct}`);
  assert.ok(Math.abs(photoOutline.compareBox.burnHeightPct - 62.5) < 0.1, `线稿刻痕高度比应为 62.5%，实际 ${photoOutline.compareBox.burnHeightPct}`);
});

test("incomingFile 消费去重、原图候选解析与照片对比纯函数", () => {
  const handled = new Set();
  const fakeFile = { name: "sunset.jpg", size: 1024 };

  // 未打开时不消费，打开后同一 seq 只消费一次，新 seq 正常消费
  assert.equal(claimIncomingMakeFile(false, { seq: 0, file: fakeFile, mode: "image" }, handled), null);
  assert.equal(handled.size, 0);

  const first = claimIncomingMakeFile(true, { seq: 0, file: fakeFile, mode: "image" }, handled);
  assert.deepEqual(first, { seq: 0, file: fakeFile, mode: "image" });
  assert.equal(claimIncomingMakeFile(true, { seq: 0, file: fakeFile, mode: "image" }, handled), null, "同一 seq 绝不重复处理");

  const second = claimIncomingMakeFile(true, { seq: 1, file: { name: "part.gcode" }, mode: "file" }, handled);
  assert.equal(second?.seq, 1);
  assert.equal(second?.mode, "file");
  assert.equal(claimIncomingMakeFile(true, { seq: Number.NaN, file: fakeFile, mode: "image" }, handled), null);
  assert.equal(claimIncomingMakeFile(true, null, handled), null);

  // 原图候选解析：本地缩略图优先；历史回填跳过 latest_upload / svg / gcode 并去重
  assert.equal(isBitmapImagePath("1735300000_cat.jpg"), true);
  assert.equal(isBitmapImagePath("photo.WEBP"), true);
  assert.equal(isBitmapImagePath("latest_upload"), false);
  assert.equal(isBitmapImagePath("logo.svg"), false);
  assert.equal(isBitmapImagePath("cut.gcode"), false);

  assert.deepEqual(
    resolveOriginalPhotoCandidates({ thumbUrl: "blob:local-1", filePath: "cat.jpg", fallbackPath: "img-src.png" }),
    [{ key: "thumb:blob:local-1", kind: "direct", url: "blob:local-1" }],
  );
  assert.deepEqual(
    resolveOriginalPhotoCandidates({ thumbUrl: "", filePath: "cat.jpg", fallbackPath: "img-src-1.png" }),
    [
      { key: "preview:cat.jpg", kind: "preview", path: "cat.jpg" },
      { key: "preview:img-src-1.png", kind: "preview", path: "img-src-1.png" },
    ],
  );
  assert.deepEqual(
    resolveOriginalPhotoCandidates({ thumbUrl: "", filePath: "latest_upload", fallbackPath: "img-src-2.png" }),
    [{ key: "preview:img-src-2.png", kind: "preview", path: "img-src-2.png" }],
  );
  assert.deepEqual(resolveOriginalPhotoCandidates({ thumbUrl: "", filePath: "latest_upload", fallbackPath: "" }), []);

  // 分界夹紧、无障碍朗读文案与子区域刻痕裁切换算
  assert.equal(clampSplit(-10), 0);
  assert.equal(clampSplit(150), 100);
  assert.equal(clampSplit("not-a-number"), 50);
  assert.equal(splitValueText(0), "只看刻出来");
  assert.equal(splitValueText(100), "只看原图");
  assert.equal(splitValueText(35), "原图占 35%，刻出来占 65%");
  assert.equal(computeBurnClipLeftPct(40, 0, 100), 40);
  assert.equal(computeBurnClipLeftPct(25, 50, 50), 0);
  assert.equal(computeBurnClipLeftPct(75, 50, 50), 50);
  assert.equal(computeBurnClipLeftPct(100, 50, 50), 100);
});

test("decideHomeMakePick：首页直选分流复用 classifyMakeFile，合规进弹层、矢量/超限/不匹配直接交 routeMakeFile", () => {
  const img = { name: "cat.jpg", type: "image/jpeg", size: 1024 };
  const bigImg = { name: "huge.png", type: "image/png", size: MAX_UPLOAD_BYTES + 1 };
  const gc = { name: "tag.gcode", type: "", size: 512 };
  const bigGc = { name: "big.nc", type: "", size: MAX_UPLOAD_BYTES + 1 };
  const svg = { name: "icon.svg", type: "image/svg+xml", size: 256 };
  const dxf = { name: "part.dxf", type: "", size: 256 };
  const bad = { name: "readme.docx", type: "", size: 64 };

  assert.equal(decideHomeMakePick(null, "image").action, "ignore");
  assert.deepEqual(decideHomeMakePick(img, "image"), { action: "open_make", kind: "image", mode: "image", file: img });
  assert.deepEqual(decideHomeMakePick(gc, "file"), { action: "open_make", kind: "gcode", mode: "file", file: gc });

  assert.equal(decideHomeMakePick(svg, "file").action, "route_direct");
  assert.equal(decideHomeMakePick(dxf, "file").action, "route_direct");
  assert.equal(decideHomeMakePick(svg, "image").action, "route_direct");
  assert.equal(decideHomeMakePick(bigImg, "image").action, "route_direct");
  assert.equal(decideHomeMakePick(bigGc, "file").action, "route_direct");
  assert.equal(decideHomeMakePick(gc, "image").action, "route_direct");
  assert.equal(decideHomeMakePick(img, "file").action, "route_direct");
  assert.equal(decideHomeMakePick(bad, "file").action, "route_direct");
  assert.equal(decideHomeMakePick(bad, "image").action, "route_direct");
});

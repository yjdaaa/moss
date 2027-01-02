import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  normalizeAirAssistCapability,
  probeControllerConnection,
  resolveAirAssistCapability,
  syncHardwareMachineFeatures,
} from "../src/shared/device/deviceConnection.js";
import * as drawLayersMod from "../src/features/draw/drawLayers.js";
import {
  DRAW_LAYER_KINDS,
  UNASSIGNED_ELEMENTS_NOTICE,
  assignElementsToDrawLayer,
  buildDrawPreviewRequest,
  computeDrawElementsBounds,
  createEmptyDrawLayersState,
  needsDrawImageFrame,
  drawLayersSignature,
  effectiveLayerAir,
  isBitmapDrawElement,
  layerModeReadonlyLabel,
  pruneDeletedLayerElements,
  removeElementsFromDrawLayers,
  resolveAirAssistToggleView,
  resolveDrawLayersMembership,
  resolveLayerAssignmentButtons,
  validateLayerParams,
} from "../src/features/draw/drawLayers.js";
import { DEFAULT_FILL_SETTINGS, applyMaterialLayer } from "../src/shared/materials/fillOptions.js";
import { parseDrawScene, serializeDrawScene } from "../src/features/draw/drawScenePersist.js";
import { DRY_RUN_CONFIRM_MESSAGE } from "../src/shared/device/laserBenchPrompt.js";

function memoryStorage() {
  const map = new Map();
  return {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: (k) => map.delete(k),
  };
}

const SAMPLE_ELEMENTS = [
  { id: "bmp-1", type: "image", x: 10, y: 20, width: 60, height: 40, fileId: "f1" },
  {
    id: "svg-1",
    type: "image",
    x: 80,
    y: 20,
    width: 40,
    height: 40,
    customData: { moss_vector: { version: 1, size: [10, 10], paths: [] } },
  },
  { id: "rect-1", type: "rectangle", x: 0, y: 0, width: 100, height: 80 },
  { id: "txt-1", type: "text", containerId: "rect-1", x: 10, y: 10, width: 30, height: 12, text: "A" },
  { id: "extra-1", type: "ellipse", x: 130, y: 10, width: 20, height: 20 },
  { id: "ref-1", type: "image", x: 0, y: 0, width: 300, height: 200, customData: { moss_reference: true } },
];

const BASE_FORM = {
  material: "椴木",
  thickness_mm: "3",
  width_mm: "60",
  height_mm: "",
  image_strategy: "raster",
  vector_style: "outline",
  image_mode: "auto",
  line_interval_scale: "",
  vector_simplify_factor: "3",
  connection_mode: "network",
  network_host: "127.0.0.1",
  network_telnet_port: "23",
};

const SAMPLE_RECS = {
  image: { powerPct: 35, feedMpm: 2400, passes: 1, hasRec: true },
  engrave: { powerPct: 45, feedMpm: 1600, passes: 1, hasRec: true },
  cut: { powerPct: 85, feedMpm: 380, passes: 2, hasRec: true },
};

test("无元素归层时请求构造不带 layers，保持单一刻法请求逐字节兼容", () => {
  const emptyLayers = createEmptyDrawLayersState();
  const built = buildDrawPreviewRequest({
    form: BASE_FORM,
    drawMode: "vector",
    effectiveVectorStyle: "cut",
    maxWidthMm: 200,
    maxHeightMm: 180,
    imageDataUrl: "data:image/png;base64,FULL",
    scene: { type: "excalidraw", version: 2, elements: SAMPLE_ELEMENTS },
    elements: SAMPLE_ELEMENTS,
    layersState: emptyLayers,
    layerRecs: SAMPLE_RECS,
    airCapability: { state: "present", command: "M8" },
    fillPayload: { cut_options: { kerf_mm: 0.1 } },
    motionPayload: { machine_motion: { x_accel_mm_s2: 1200 } },
    selection: ["rect-1"],
    manualParams: { power_percent: 75, feed_rate: 420, passes: 2 },
  });

  assert.equal(built.error, undefined);
  assert.equal(built.layered, false);
  assert.equal("layers" in built.payload, false, "未归层时严禁附带 layers 字段");
  assert.equal(built.payload.mode, "vector");
  assert.equal(built.payload.vector_style, "cut");
  assert.equal(built.payload.laser_mode, "cut");
  assert.deepEqual(built.payload.selected_element_ids, ["rect-1"]);
  assert.deepEqual(built.payload.manual_params, { power_percent: 75, feed_rate: 420, passes: 2 });
  assert.equal(
    drawLayersSignature(emptyLayers, SAMPLE_ELEMENTS, { layerRecs: SAMPLE_RECS }),
    "",
    "未归层时多图层签名为空串，不改变旧预览快照",
  );
});

test("图片只能放入图片雕刻层；导入 SVG 视作矢量可入雕刻或切割层", () => {
  assert.equal(isBitmapDrawElement(SAMPLE_ELEMENTS[0]), true, "普通插入图片是位图");
  assert.equal(isBitmapDrawElement(SAMPLE_ELEMENTS[1]), false, "带 moss_vector 的导入 SVG 不是位图");
  assert.equal(isBitmapDrawElement(SAMPLE_ELEMENTS[5]), false, "摄像头参考底图不参与加工");

  const noneSelected = resolveLayerAssignmentButtons(SAMPLE_ELEMENTS, []);
  assert.equal(noneSelected.image.disabled, true);
  assert.equal(noneSelected.engrave.disabled, true);
  assert.equal(noneSelected.cut.disabled, true);
  assert.match(noneSelected.image.reason, /先在画布上选中/);

  const bitmapSelected = resolveLayerAssignmentButtons(SAMPLE_ELEMENTS, ["bmp-1"]);
  assert.equal(bitmapSelected.image.disabled, false);
  assert.equal(bitmapSelected.engrave.disabled, true);
  assert.equal(bitmapSelected.cut.disabled, true);
  assert.match(bitmapSelected.engrave.reason, /图片只能放入图片雕刻层/);
  assert.match(bitmapSelected.cut.reason, /切割层只收线条图形/);
  assert.match(bitmapSelected.disableNotice, /图片只能放入图片雕刻层/);

  const empty = createEmptyDrawLayersState();
  assert.match(assignElementsToDrawLayer(empty, SAMPLE_ELEMENTS, ["bmp-1"], "engrave").error, /图片雕刻层/);
  assert.match(assignElementsToDrawLayer(empty, SAMPLE_ELEMENTS, ["bmp-1"], "cut").error, /切割层只收线条图形/);

  const svgAssigned = assignElementsToDrawLayer(empty, SAMPLE_ELEMENTS, ["svg-1"], "cut");
  assert.equal(svgAssigned.error, "");
  assert.deepEqual(svgAssigned.state.cut.elementIds, ["svg-1"]);
});

test("有元素归层时构造显式 layers 请求：顺序、element_ids、参数、气泵、raster_frame 与未归层提示准确", () => {
  let state = createEmptyDrawLayersState();
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["bmp-1"], "image").state;
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["svg-1"], "engrave").state;
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["rect-1"], "cut").state;
  // 修改切割层功率为 90%，其余沿用材料推荐
  state = {
    ...state,
    cut: { ...state.cut, power: "90" },
  };

  const membership = resolveDrawLayersMembership(state, SAMPLE_ELEMENTS);
  assert.equal(membership.hasAssignedLayers, true);
  assert.deepEqual(
    membership.members.cut.map((el) => el.id),
    ["rect-1", "txt-1"],
    "未单独归层的容器绑定文字自动跟随容器进入切割层",
  );
  assert.deepEqual(
    membership.unassignedElements.map((el) => el.id),
    ["extra-1"],
    "参考底图不算未归层，仅统计未归层有效图形",
  );
  assert.equal(membership.unassignedNotice, UNASSIGNED_ELEMENTS_NOTICE);

  const rasterFrame = computeDrawElementsBounds(membership.members.image);
  assert.deepEqual(rasterFrame, { x: 10, y: 20, width: 60, height: 40 });

  const built = buildDrawPreviewRequest({
    form: { ...BASE_FORM, vector_style: "fill" },
    drawMode: "vector",
    effectiveVectorStyle: "fill",
    maxWidthMm: 200,
    maxHeightMm: 180,
    imageDataUrl: "data:image/png;base64,ALL_ASSIGNED",
    scene: { type: "excalidraw", version: 2, elements: SAMPLE_ELEMENTS },
    elements: SAMPLE_ELEMENTS,
    layersState: state,
    layerRecs: SAMPLE_RECS,
    airCapability: { state: "present", command: "M8" },
    rasterImageDataUrl: "data:image/png;base64,RASTER_ONLY",
    rasterFrame,
    imagePayload: { image_mode: "jarvis", line_interval_scale: 0.8 },
    motionPayload: { machine_motion: { x_accel_mm_s2: 1500 } },
    selection: ["bmp-1"],
    manualParams: { power_percent: 50, feed_rate: 1000, passes: 1 },
  });

  assert.equal(built.error, undefined);
  assert.equal(built.layered, true);
  assert.equal(built.unassignedNotice, "这些元素没放进任何图层，不会雕刻");

  // 顶层互斥单模式字段必须全部剔除
  for (const forbidden of ["mode", "vector_style", "laser_mode", "manual_params", "selected_element_ids"]) {
    assert.equal(forbidden in built.payload, false, `多图层请求不得携带顶层 ${forbidden}`);
  }
  assert.equal(built.payload.image_mode, "jarvis");
  assert.equal(built.payload.line_interval_scale, 0.8);
  assert.equal(built.payload.layers.version, 1);
  assert.equal(built.payload.layers.raster_image_data_url, "data:image/png;base64,RASTER_ONLY");
  assert.deepEqual(built.payload.layers.raster_frame, { x: 10, y: 20, width: 60, height: 40 });
  assert.deepEqual(
    built.payload.layers.items.map((it) => it.kind),
    DRAW_LAYER_KINDS,
  );
  assert.deepEqual(built.payload.layers.items, [
    {
      kind: "image",
      element_ids: ["bmp-1"],
      power_percent: 35,
      feed_rate: 2400,
      passes: 1,
      air: false,
    },
    {
      kind: "engrave",
      element_ids: ["svg-1"],
      vector_style: "fill",
      power_percent: 45,
      feed_rate: 1600,
      passes: 1,
      air: false,
    },
    {
      kind: "cut",
      element_ids: ["rect-1", "txt-1"],
      power_percent: 90,
      feed_rate: 380,
      passes: 2,
      air: true,
    },
  ]);
});

test("气泵三态能力：Present 可开关且切割默认开；Absent 与 Unknown 禁用、写明原因并强制关闭；空跑说明保留气泵", async () => {
  const presentM8 = resolveAirAssistToggleView({ state: "present", command: "M8" });
  assert.equal(presentM8.canEnable, true);
  assert.equal(presentM8.command, "M8");
  assert.equal(presentM8.disabledReason, "");
  assert.equal(effectiveLayerAir("cut", null, presentM8), true, "有气泵时切割层默认开");
  assert.equal(effectiveLayerAir("engrave", null, presentM8), false, "雕刻层默认关");
  assert.equal(effectiveLayerAir("image", true, presentM8), true, "有气泵时允许显式改开雕刻层");
  assert.equal(effectiveLayerAir("cut", false, presentM8), false, "有气泵时允许显式关掉切割层");

  const presentM7 = resolveAirAssistToggleView({ state: "present", command: "m7" });
  assert.equal(presentM7.canEnable, true);
  assert.equal(presentM7.command, "M7");

  const absent = resolveAirAssistToggleView({ state: "absent", command: null });
  assert.equal(absent.canEnable, false);
  assert.equal(absent.disabledReason, "这台机器没有气泵引脚");
  assert.equal(effectiveLayerAir("cut", true, absent), false, "无气泵引脚时即使曾存 true 也强制为 false");

  const unknown = resolveAirAssistToggleView({ state: "unknown", command: null });
  assert.equal(unknown.canEnable, false);
  assert.equal(unknown.disabledReason, "固件未报告气泵");
  assert.equal(effectiveLayerAir("cut", null, unknown), false);

  assert.deepEqual(normalizeAirAssistCapability({ state: "present", command: "M99" }), {
    state: "unknown",
    command: null,
  });

  // 连接探测与本地缓存读取闭环
  const storage = memoryStorage();
  const form = { connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "23" };
  const outcome = await probeControllerConnection(
    async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          network_connected: true,
          summary: "FluidNC 就绪",
          features: { has_air_assist: true, air_assist: { state: "present", command: "M7" } },
          capabilities: { air_assist: { state: "present", command: "M7" } },
        },
      },
    }),
    form,
  );
  assert.deepEqual(resolveAirAssistCapability(form, outcome.status, storage), {
    state: "present",
    command: "M7",
  });
  syncHardwareMachineFeatures(outcome.status.features, form, storage);
  assert.deepEqual(
    resolveAirAssistCapability(form, { connected: false }, storage),
    { state: "present", command: "M7" },
    "未重探测前可从该目标握手缓存读取上次能力",
  );

  assert.match(DRY_RUN_CONFIRM_MESSAGE, /气泵照常开关/);
});

test("参数范围即时校验、删除元素同步移出图层、随画布序列化恢复与只读刻法说明", () => {
  const rec = SAMPLE_RECS.engrave;
  assert.equal(validateLayerParams({ power: null, feed: null, passes: null }, rec).valid, true);
  assert.match(validateLayerParams({ power: "0", feed: null, passes: null }, rec).firstError, /1 ~ 100%/);
  assert.match(validateLayerParams({ power: "101", feed: null, passes: null }, rec).firstError, /1 ~ 100%/);
  assert.match(validateLayerParams({ power: null, feed: "99", passes: null }, rec).firstError, /100 ~ 6000/);
  assert.match(validateLayerParams({ power: null, feed: "6001", passes: null }, rec).firstError, /100 ~ 6000/);
  assert.match(validateLayerParams({ power: null, feed: "1200.5", passes: null }, rec).firstError, /整数/);
  assert.match(validateLayerParams({ power: null, feed: null, passes: "0" }, rec).firstError, /1 ~ 5/);
  assert.match(validateLayerParams({ power: null, feed: null, passes: "6" }, rec).firstError, /1 ~ 5/);

  assert.equal(layerModeReadonlyLabel("image"), "逐行刻");
  assert.equal(layerModeReadonlyLabel("engrave", { engraveVectorStyle: "outline" }), "只描边");
  assert.equal(layerModeReadonlyLabel("engrave", { engraveVectorStyle: "fill" }), "填满");
  assert.equal(layerModeReadonlyLabel("cut"), "切穿，先里后外");

  // 归层 -> 删除元素自动移出；未变时保持同一引用
  let state = createEmptyDrawLayersState();
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["rect-1", "extra-1"], "cut").state;
  const unchanged = pruneDeletedLayerElements(state, SAMPLE_ELEMENTS);
  assert.equal(unchanged, state, "元素未删减时必须保持同一对象引用");

  const afterDelete = SAMPLE_ELEMENTS.map((el) =>
    el.id === "extra-1" ? { ...el, isDeleted: true } : el,
  );
  const pruned = pruneDeletedLayerElements(state, afterDelete);
  assert.deepEqual(pruned.cut.elementIds, ["rect-1"], "删除画布元素时同步从图层移出");

  const unassigned = removeElementsFromDrawLayers(pruned, ["rect-1"], afterDelete);
  assert.deepEqual(unassigned.cut.elementIds, []);

  // 随画布保存与恢复
  const rawWithLayers = serializeDrawScene(SAMPLE_ELEMENTS, { scrollX: 0 }, {}, pruned);
  const restored = parseDrawScene(rawWithLayers);
  assert.deepEqual(restored.layers.cut.elementIds, ["rect-1"]);

  const rawWithoutLayers = serializeDrawScene(SAMPLE_ELEMENTS, { scrollX: 0 }, {}, createEmptyDrawLayersState());
  const parsedNoLayers = JSON.parse(rawWithoutLayers);
  assert.equal("layers" in parsedNoLayers, false, "无图层配置时画布存档不写多余 layers 字段");
});

test("P3：buildDrawPreviewRequest 支持二进制上传后的 imageFile / rasterImageFile 资源引用并保持内联兼容", () => {
  const form = {
    material: "椴木",
    thickness_mm: "3",
    width_mm: "60",
    height_mm: "60",
    vector_style: "outline",
  };
  const single = buildDrawPreviewRequest({
    form,
    mode: "raster",
    effectiveVectorStyle: "outline",
    imageDataUrl: null,
    imageFile: "1700000000_abcdef0123_draw-canvas.png",
    scene: { type: "excalidraw", version: 2, elements: SAMPLE_ELEMENTS },
    elements: SAMPLE_ELEMENTS,
  });
  assert.equal(single.layered, false);
  assert.equal(single.payload.image_file, "1700000000_abcdef0123_draw-canvas.png");
  assert.equal("image_data_url" in single.payload, false, "传 imageFile 时不再携带大 Base64 image_data_url");

  let state = createEmptyDrawLayersState();
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["bmp-1"], "image").state;
  const layered = buildDrawPreviewRequest({
    form,
    mode: "vector",
    effectiveVectorStyle: "outline",
    imageDataUrl: null,
    imageFile: "1700000000_abcdef0123_draw-canvas.png",
    rasterImageDataUrl: null,
    rasterImageFile: "1700000000_9876543210_draw-raster-layer.png",
    rasterFrame: { x: 0, y: 0, width: 100, height: 80 },
    scene: { type: "excalidraw", version: 2, elements: SAMPLE_ELEMENTS },
    elements: SAMPLE_ELEMENTS,
    layersState: state,
    layerRecs: SAMPLE_RECS,
  });
  assert.equal(layered.layered, true);
  assert.equal(layered.payload.image_file, "1700000000_abcdef0123_draw-canvas.png");
  assert.equal(layered.payload.layers.raster_image_file, "1700000000_9876543210_draw-raster-layer.png");
  assert.equal("raster_image_data_url" in layered.payload.layers, false);
});

test("A2-1：多图层图片+切割层透传光栅扫描参数、默认切缝不覆盖材料库、组合材料推荐并渲染扫描面板", async () => {
  let state = createEmptyDrawLayersState();
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["bmp-1"], "image").state;
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["rect-1"], "cut").state;
  const membership = resolveDrawLayersMembership(state, SAMPLE_ELEMENTS);
  const rasterFrame = computeDrawElementsBounds(membership.members.image);

  const scanFillSettings = {
    ...DEFAULT_FILL_SETTINGS,
    bidirectional: true,
    scanOffsetMm: "0.18",
    scanOffsetTable: [{ speed: "2000", offset: "0.22" }],
    overscanAuto: false,
    overscanMm: "3.5",
  };

  // 1) 图片层 + 切割层（无矢量填充层）：必须带 fill_options（光栅扫描子集），且未改动默认切割项时不上送全零 cut_options 覆盖材料库
  const imagePlusCut = buildDrawPreviewRequest({
    form: { ...BASE_FORM, vector_style: "outline" },
    drawMode: "vector",
    effectiveVectorStyle: "outline",
    imageDataUrl: "data:image/png;base64,MAIN",
    scene: { type: "excalidraw", version: 2, elements: SAMPLE_ELEMENTS },
    elements: SAMPLE_ELEMENTS,
    layersState: state,
    layerRecs: SAMPLE_RECS,
    rasterImageDataUrl: "data:image/png;base64,RASTER",
    rasterFrame,
    fillSettings: scanFillSettings,
  });
  assert.equal(imagePlusCut.error, undefined);
  assert.deepEqual(imagePlusCut.payload.fill_options, {
    bidirectional: true,
    scan_offset_mm: 0.18,
    scan_offset_table: [[2000, 0.22]],
    overscan_mm: 3.5,
  });
  assert.equal(
    imagePlusCut.payload.cut_options,
    undefined,
    "用户未改默认切割项且材料库尚未套用时，不得上送 kerf_mm: 0 覆盖后端材料库",
  );

  // 2) 材料库已套用切缝补偿 0.15 时如实上送；用户显式把材料库 0.15 改回 0 时应上送 0 覆盖
  const withMaterialKerf = buildDrawPreviewRequest({
    form: { ...BASE_FORM, vector_style: "outline" },
    drawMode: "vector",
    effectiveVectorStyle: "outline",
    imageDataUrl: "data:image/png;base64,MAIN",
    scene: { type: "excalidraw", version: 2, elements: SAMPLE_ELEMENTS },
    elements: SAMPLE_ELEMENTS,
    layersState: state,
    layerRecs: SAMPLE_RECS,
    rasterImageDataUrl: "data:image/png;base64,RASTER",
    rasterFrame,
    fillSettings: { ...scanFillSettings, kerfMm: "0.15" },
    materialApplied: ["kerfMm"],
  });
  assert.equal(withMaterialKerf.payload.cut_options?.kerf_mm, 0.15);

  const userZeroedKerf = buildDrawPreviewRequest({
    form: { ...BASE_FORM, vector_style: "outline" },
    drawMode: "vector",
    effectiveVectorStyle: "outline",
    imageDataUrl: "data:image/png;base64,MAIN",
    scene: { type: "excalidraw", version: 2, elements: SAMPLE_ELEMENTS },
    elements: SAMPLE_ELEMENTS,
    layersState: state,
    layerRecs: SAMPLE_RECS,
    rasterImageDataUrl: "data:image/png;base64,RASTER",
    rasterFrame,
    fillSettings: { ...scanFillSettings, kerfMm: "0" },
    materialApplied: ["kerfMm"],
  });
  assert.equal(userZeroedKerf.payload.cut_options?.kerf_mm, 0, "用户显式把材料库切缝改为 0 时应生效");

  // 3) 多图层扫描签名：图片 + 切割层改双向/扫描偏移/过扫描必须令预览签名变化
  assert.equal(typeof drawLayersMod.drawLayersFillSignature, "function");
  const sigA = drawLayersMod.drawLayersFillSignature(scanFillSettings, {
    hasImageLayer: true,
    hasEngraveLayer: false,
    hasCutLayer: true,
    engraveStyle: "outline",
  });
  const sigB = drawLayersMod.drawLayersFillSignature(
    { ...scanFillSettings, bidirectional: false },
    { hasImageLayer: true, hasEngraveLayer: false, hasCutLayer: true, engraveStyle: "outline" },
  );
  assert.notEqual(sigA, sigB, "图片+切割层切换双向扫描必须使签名变化");

  // 4) 多图层材料推荐组合：同时保留图片层 fill_options 与切割层 cut_options
  assert.equal(typeof drawLayersMod.composeLayeredMaterialRecommendation, "function");
  const combined = drawLayersMod.composeLayeredMaterialRecommendation({
    layerRecs: {
      image: {
        hasRec: true,
        rawRec: {
          material: "椴木",
          thickness_mm: 3,
          matched_thickness_mm: 3,
          match: "exact",
          laser_mode: "engrave",
          engraving_mode: "raster",
          fill_options: { overscan_mm: 3, bidirectional: false },
        },
      },
      engrave: { hasRec: false, rawRec: null },
      cut: {
        hasRec: true,
        rawRec: {
          material: "椴木",
          thickness_mm: 3,
          matched_thickness_mm: 3,
          match: "exact",
          laser_mode: "cut",
          cut_options: { kerf_mm: 0.15, overcut_mm: 0.4 },
        },
      },
    },
    counts: membership.counts,
    engraveLayerStyle: "outline",
  });
  assert.ok(combined);
  const applied = applyMaterialLayer(DEFAULT_FILL_SETTINGS, combined);
  assert.equal(applied.settings.kerfMm, "0.15");
  assert.equal(applied.settings.overcutMm, "0.4");
  assert.equal(applied.settings.overscanAuto, false);
  assert.equal(applied.settings.overscanMm, "3");
  assert.equal(applied.settings.bidirectional, false);

  // 5) DrawMaterialCard SSR：图片 + 切割层必须同时显示切割设置与光栅扫描设置
  const server = await getViteSsrServer();
  const { DrawMaterialCard } = await server.ssrLoadModule("/src/features/draw/DrawMaterialCard.jsx");
    const renderCard = (extra = {}) =>
      renderToStaticMarkup(
        React.createElement(DrawMaterialCard, {
          form: {
            ...BASE_FORM,
            vector_style: "outline",
            image_strategy: "raster",
            image_mode: "dither",
            line_interval_scale: "1",
            halftone_cell_mm: "0.8",
            halftone_angle_deg: "45",
            gray_min_power_percent: "0",
            vector_simplify_factor: "3",
          },
          updateForm: () => {},
          drawMode: "vector",
          engraveRoute: "vector",
          setEngraveRoute: () => {},
          engraveRouteSaving: false,
          engraveRouteReadOnly: false,
          applyImageQualityPreset: () => {},
          materialLibrary: [{ name: "椴木", thicknesses: [3], surface: false }],
          materialMode: "library",
          materialSelectValue: "椴木",
          handleMaterialSelectChange: () => {},
          handleThicknessSelectChange: () => {},
          handleReturnToLibrary: () => {},
          materialRefreshBusy: false,
          refreshMaterialLibrary: () => {},
          selectedOnly: false,
          setSelectedOnly: () => {},
          selectionKey: "",
          hasSceneImages: true,
          fillSettings: scanFillSettings,
          updateFillSettings: () => {},
          materialApplied: ["kerfMm"],
          materialLayer: { key: "k", label: "椴木 3mm 切割" },
          saveFillToMaterial: () => {},
          hasRec: true,
          recPowerPct: 40,
          recFeedMpm: 1500,
          recPasses: 1,
          customParams: false,
          setCustomParams: () => {},
          customPower: "40",
          setCustomPower: "40",
          customFeed: "1500",
          setCustomFeed: () => {},
          customPasses: "1",
          setCustomPasses: () => {},
          layersPanelOpen: true,
          layersState: state,
          layersMembership: membership,
          layerRecs: SAMPLE_RECS,
          ...extra,
        }),
      );
    const htmlImageCut = renderCard();
    assert.match(htmlImageCut, /id="draw-cut-kerf"/, "图片+切割层应显示切割设置");
    assert.match(htmlImageCut, /id="draw-scan-fill-bidirectional"/, "图片+切割层应显示光栅扫描设置");
    assert.match(htmlImageCut, /id="draw-scan-fill-offset"/, "图片+切割层应显示双向扫描偏移");

    let fillState = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["svg-1"], "engrave").state;
    const fillMembership = resolveDrawLayersMembership(fillState, SAMPLE_ELEMENTS);
    const htmlImageFillCut = renderCard({
      form: {
        ...BASE_FORM,
        vector_style: "fill",
        image_strategy: "raster",
        image_mode: "dither",
        line_interval_scale: "1",
        halftone_cell_mm: "0.8",
        halftone_angle_deg: "45",
        gray_min_power_percent: "0",
        vector_simplify_factor: "3",
      },
      layersState: fillState,
      layersMembership: fillMembership,
    });
    assert.match(htmlImageFillCut, /id="draw-fill-offset"/, "含矢量填充层时由主面板展示扫描设置");
    assert.doesNotMatch(htmlImageFillCut, /id="draw-scan-fill-bidirectional"/, "含矢量填充层时不重复渲染独立扫描面板");

    // 6) 矢量填充层选沿轮廓填：主面板不显示扫描设置，但图片层仍要用，独立扫描面板、请求与签名都得带上
    const contourSettings = { ...scanFillSettings, grouping: "contour" };
    const htmlContour = renderCard({
      form: { ...BASE_FORM, vector_style: "fill", image_strategy: "raster", image_mode: "dither", line_interval_scale: "1" },
      layersState: fillState,
      layersMembership: fillMembership,
      fillSettings: contourSettings,
    });
    assert.doesNotMatch(htmlContour, /id="draw-fill-offset"/);
    assert.match(htmlContour, /id="draw-scan-fill-offset"/);
    const layerFlags = { hasImageLayer: true, hasEngraveLayer: true, hasCutLayer: false, engraveStyle: "fill" };
    assert.deepEqual(drawLayersMod.drawLayersFillPayload(contourSettings, layerFlags).fill_options, {
      grouping: "contour",
      bidirectional: true,
      scan_offset_mm: 0.18,
      scan_offset_table: [[2000, 0.22]],
      overscan_mm: 3.5,
    });
    assert.notEqual(
      drawLayersMod.drawLayersFillSignature(contourSettings, layerFlags),
      drawLayersMod.drawLayersFillSignature({ ...contourSettings, overscanMm: "1" }, layerFlags),
    );
    assert.deepEqual(
      drawLayersMod.drawLayersFillPayload(contourSettings, { ...layerFlags, hasImageLayer: false }).fill_options,
      { grouping: "contour" },
    );
});

test("A2-3：多图层签名纳入各层推荐线距 pixelSizeMm", () => {
  let state = createEmptyDrawLayersState();
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["bmp-1"], "image").state;
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["svg-1"], "engrave").state;

  const sigA = drawLayersSignature(state, SAMPLE_ELEMENTS, {
    layerRecs: {
      ...SAMPLE_RECS,
      image: { ...SAMPLE_RECS.image, pixelSizeMm: 0.1 },
      engrave: { ...SAMPLE_RECS.engrave, pixelSizeMm: 0.1 },
    },
    engraveVectorStyle: "fill",
  });
  const sigB = drawLayersSignature(state, SAMPLE_ELEMENTS, {
    layerRecs: {
      ...SAMPLE_RECS,
      image: { ...SAMPLE_RECS.image, pixelSizeMm: 0.15 },
      engrave: { ...SAMPLE_RECS.engrave, pixelSizeMm: 0.1 },
    },
    engraveVectorStyle: "fill",
  });
  const sigC = drawLayersSignature(state, SAMPLE_ELEMENTS, {
    layerRecs: {
      ...SAMPLE_RECS,
      image: { ...SAMPLE_RECS.image, pixelSizeMm: 0.1 },
      engrave: { ...SAMPLE_RECS.engrave, pixelSizeMm: 0.08 },
    },
    engraveVectorStyle: "fill",
  });
  assert.notEqual(sigA, sigB, "图片层线距变化必须使多图层签名变化");
  assert.notEqual(sigA, sigC, "矢量填充层线距变化必须使多图层签名变化");
});

test("C1-5：表面通用材料禁止放入切割层，无推荐时不捏造兜底 80/400，手改图层可标已手动改并恢复推荐值", async () => {
  const layersMod = await import("../src/features/draw/drawLayers.js");
  assert.equal(typeof layersMod.hasLayerManualOverride, "function");
  assert.equal(typeof layersMod.resetDrawLayerParams, "function");

  let state = createEmptyDrawLayersState();

  // 1. 表面通用材料禁止放入切割层
  const btnsSurface = resolveLayerAssignmentButtons(SAMPLE_ELEMENTS, ["rect-1"], state, {
    surfaceOnlyMaterial: true,
  });
  assert.equal(btnsSurface.engrave.disabled, false);
  assert.equal(btnsSurface.cut.disabled, true);
  assert.match(btnsSurface.cut.reason, /表面/);

  const assignCutRefused = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["rect-1"], "cut", {
    surfaceOnlyMaterial: true,
  });
  assert.match(assignCutRefused.error || "", /表面/);
  assert.deepEqual(assignCutRefused.state.cut.elementIds, []);

  // 2. 推荐查询失败（hasRec:false）时不显示兜底 80% / 400
  const noRec = layersMod.resolveLayerRecommendation("cut", {
    cut: { powerPct: null, feedMpm: null, passes: null, hasRec: false },
  });
  assert.equal(noRec.hasRec, false);
  const noRecValidation = validateLayerParams({ power: null, feed: null, passes: null }, noRec);
  assert.equal(noRecValidation.inputs.power, "");
  assert.equal(noRecValidation.inputs.feed, "");
  assert.equal(noRecValidation.valid, false);
  assert.match(noRecValidation.firstError, /没有推荐参数/);

  // 3. 手改图层参数标记「已手动改」，点击恢复推荐值清空手动覆盖并保留成员与气泵
  state = assignElementsToDrawLayer(state, SAMPLE_ELEMENTS, ["rect-1"], "engrave").state;
  state = {
    ...state,
    engrave: { ...state.engrave, power: "72", feed: "900", air: true },
  };
  assert.equal(layersMod.hasLayerManualOverride(state.engrave), true);
  const reset = layersMod.resetDrawLayerParams(state, "engrave");
  assert.equal(layersMod.hasLayerManualOverride(reset.engrave), false);
  assert.deepEqual(reset.engrave.elementIds, ["rect-1"]);
  assert.equal(reset.engrave.air, true);

  // 4. SSR 验证 DrawLayersPanel 渲染无推荐提示、表面禁切提示、已手动改徽标与恢复推荐按钮
  const server = await getViteSsrServer();
  const { DrawLayersPanel } = await server.ssrLoadModule("/src/features/draw/DrawLayersPanel.jsx");
    const membership = resolveDrawLayersMembership(state, SAMPLE_ELEMENTS);
    const html = renderToStaticMarkup(
      React.createElement(DrawLayersPanel, {
        open: true,
        layersState: state,
        membership,
        assignButtons: btnsSurface,
        layerRecs: {
          image: SAMPLE_RECS.image,
          engrave: SAMPLE_RECS.engrave,
          cut: { powerPct: null, feedMpm: null, passes: null, hasRec: false },
        },
        airCapability: { state: "present", command: "M8" },
        engraveVectorStyle: "outline",
        surfaceOnlyMaterial: true,
      }),
    );
    assert.match(html, /<button(?=[^>]*id="draw-layer-assign-cut")[^>]*disabled=""/);
    assert.match(html, /id="draw-layer-no-rec-cut"[\s\S]*?没有推荐参数/);
    assert.doesNotMatch(html, /id="draw-layer-power-cut"[^>]*value="80"/, "无推荐时不得显示兜底 80%");
    assert.doesNotMatch(html, /id="draw-layer-feed-cut"[^>]*value="400"/, "无推荐时不得显示兜底 400");
    assert.match(html, /id="draw-layer-manual-engrave"[^>]*> · 已手动改/);
    assert.match(html, /id="draw-layer-reset-engrave"[\s\S]*?恢复推荐值/);
});

test("宽高留空按图片加工统一带紧致 image_frame，手填宽/高与纯矢量不带", () => {
  const [bitmap, svg, rect, text, , reference] = SAMPLE_ELEMENTS;
  const form = { ...BASE_FORM, width_mm: "" };
  const tight = { x: 80, y: 20, width: 40, height: 40 };
  const request = (mode, elements, sizes = {}) => buildDrawPreviewRequest({
    form: { ...form, ...sizes }, mode, elements, imageFile: "draw.png",
    imageFrame: needsDrawImageFrame(elements, mode, { ...form, ...sizes }) ? computeDrawElementsBounds(elements) : null,
  }).payload;
  for (const mode of ["raster", "outline"]) {
    assert.deepEqual(request(mode, [svg]).image_frame, tight);
    for (const sizes of [{ width_mm: "80" }, { height_mm: "40" }]) {
      assert.ok(!("image_frame" in request(mode, [svg], sizes)));
      assert.ok(!("image_frame" in request(mode, [bitmap, rect], sizes)));
    }
    assert.deepEqual(
      request(mode, [bitmap, rect, text, reference]).image_frame,
      computeDrawElementsBounds([bitmap, rect, text, reference]),
    );
    assert.ok(!("image_frame" in request(mode, [reference])));
  }
  assert.ok(!("image_frame" in request("vector", [svg, reference])));
  assert.ok(!("image_frame" in request("vector", [rect, text, reference])));
  assert.deepEqual(request("vector", [bitmap, svg]).image_frame, { x: 10, y: 20, width: 110, height: 40 });
  assert.deepEqual(request("vector", [bitmap, rect]).image_frame, computeDrawElementsBounds([bitmap, rect]));
  assert.ok(!("image_frame" in request("raster", [{ ...svg, opacity: 0 }, reference])));
  assert.equal(needsDrawImageFrame([svg, bitmap], "vector", form, [bitmap]), true);
  assert.equal(needsDrawImageFrame([svg], "vector", form, [svg]), true);
  assert.equal(needsDrawImageFrame([rect], "vector", form, []), false);
  const layersState = assignElementsToDrawLayer(createEmptyDrawLayersState(), [svg], [svg.id], "image").state;
  const built = buildDrawPreviewRequest({
    form, elements: [svg], layersState, layerRecs: SAMPLE_RECS,
    imageFrame: tight, imageFile: "draw.png",
    rasterImageFile: "layer.png", rasterFrame: tight,
  });
  assert.deepEqual(built.payload.image_frame, tight);
  assert.deepEqual(built.payload.layers.raster_frame, tight);
});

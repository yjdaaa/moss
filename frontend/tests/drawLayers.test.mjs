import assert from "node:assert/strict";
import test from "node:test";
import {
  normalizeAirAssistCapability,
  probeControllerConnection,
  resolveAirAssistCapability,
  syncHardwareMachineFeatures,
} from "../src/deviceConnection.js";
import {
  DRAW_LAYER_KINDS,
  UNASSIGNED_ELEMENTS_NOTICE,
  assignElementsToDrawLayer,
  buildDrawPreviewRequest,
  computeDrawElementsBounds,
  createEmptyDrawLayersState,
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
} from "../src/drawLayers.js";
import { parseDrawScene, serializeDrawScene } from "../src/drawScenePersist.js";
import { DRY_RUN_CONFIRM_MESSAGE } from "../src/laserBenchPrompt.js";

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

test("位图只能放入图片雕刻层；导入 SVG 视作矢量可入雕刻或切割层", () => {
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
  assert.match(bitmapSelected.engrave.reason, /位图只能放入图片雕刻层/);
  assert.match(bitmapSelected.cut.reason, /切割层只接受矢量/);
  assert.match(bitmapSelected.disableNotice, /位图只能放入图片雕刻层/);

  const empty = createEmptyDrawLayersState();
  assert.match(assignElementsToDrawLayer(empty, SAMPLE_ELEMENTS, ["bmp-1"], "engrave").error, /图片雕刻层/);
  assert.match(assignElementsToDrawLayer(empty, SAMPLE_ELEMENTS, ["bmp-1"], "cut").error, /切割层只接受矢量/);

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

  assert.equal(layerModeReadonlyLabel("image"), "光栅扫描");
  assert.equal(layerModeReadonlyLabel("engrave", { engraveVectorStyle: "outline" }), "矢量轮廓");
  assert.equal(layerModeReadonlyLabel("engrave", { engraveVectorStyle: "fill" }), "矢量填充");
  assert.equal(layerModeReadonlyLabel("cut"), "矢量切割（先内后外）");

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

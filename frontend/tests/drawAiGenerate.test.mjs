import assert from "node:assert/strict";
import test from "node:test";
import { getViteSsrServer } from "./_viteSsr.mjs";
import { readPageSource } from "./pageSource.mjs";
import {
  buildDrawAiGenerateRequest,
  canvasSizeFromMm,
  DRAW_AI_PRESETS,
  DRAW_AI_PROVIDERS,
  drawAiProvider,
  switchDrawAiProvider,
  drawAiServiceChanged,
  drawAiErrorMessage,
  drawAiPlacementOrigin,
  drawAiPreset,
  drawAiReadiness,
  shouldAssignDrawAiLayer,
  drawAiBitmapSizeMm,
} from "../src/drawAiGenerate.js";

const ready = {
  settings: { enabled: true, image_model: "vendor/img", svg_model: "vendor/txt" },
  has_key: true,
  can_edit: true,
};

test("协议切换替换旧默认地址并清空旧模型名，保留自定义中转", () => {
  assert.deepEqual(
    DRAW_AI_PROVIDERS.map(({ id, baseUrl, imageModel, editModel }) => [id, baseUrl, imageModel, editModel]),
    [
      ["openrouter", "https://openrouter.ai/api/v1", "google/gemini-2.5-flash-image", "google/gemini-2.5-flash-image"],
      ["openai_compat", "https://api.openai.com/v1", "gpt-image-2.6-flare", "gpt-image-2.6-flare"],
      ["dashscope", "https://dashscope.aliyuncs.com", "qwen-image-2.0-pro", "qwen-image-2.0-pro"],
    ],
  );
  assert.equal(drawAiProvider().id, "openrouter");
  const legacy = { enabled: true, base_url: " https://openrouter.ai/api/v1/ ", image_model: "vendor/img", edit_model: "vendor/edit", svg_model: "vendor/txt" };
  const compat = switchDrawAiProvider(legacy, "openai_compat");
  assert.deepEqual(compat, {
    enabled: true,
    provider: "openai_compat",
    base_url: "https://api.openai.com/v1",
    image_model: "",
    edit_model: "",
    svg_model: "",
  });
  const compatWithModels = { ...compat, image_model: "gpt-image-1", svg_model: "gpt-4o-mini" };
  assert.equal(switchDrawAiProvider(compatWithModels, "openai_compat").image_model, "gpt-image-1", "未换协议时保留模型名");
  const dashFromCompat = switchDrawAiProvider(compatWithModels, "dashscope");
  assert.equal(dashFromCompat.base_url, "https://dashscope.aliyuncs.com");
  assert.equal(dashFromCompat.image_model, "");
  assert.equal(dashFromCompat.svg_model, "");
  const custom = { ...compatWithModels, base_url: "https://proxy.example/v1" };
  const dashscope = switchDrawAiProvider(custom, "dashscope");
  assert.equal(dashscope.base_url, custom.base_url);
  assert.equal(dashscope.image_model, "");
  assert.equal(drawAiServiceChanged(custom, dashscope), true, "同源换协议也不能沿用旧密钥");
  assert.equal(drawAiServiceChanged(custom, compat), true);
  assert.equal(drawAiServiceChanged(custom, { ...custom, base_url: "https://proxy.example:443/v2" }), false);
  assert.equal(drawAiServiceChanged(custom, { ...custom, base_url: "https://proxy.example:8443/v1" }), true);
  assert.equal(drawAiServiceChanged(custom, { ...custom, base_url: "https://" }), true);
});

test("six presets match the backend ids and land on the documented layers", () => {
  assert.deepEqual(
    DRAW_AI_PRESETS.map((p) => [p.id, p.layer]),
    [
      ["line_art", "image"],
      ["cut_silhouette", "cut"],
      ["stamp_seal", "engrave"],
      ["woodcut", "image"],
      ["photo_engrave", "image"],
      ["simple_svg", "engrave"],
    ],
  );
  assert.equal(drawAiPreset("nope").id, "line_art");
});

test("readiness explains what is missing and only desktop is sent to settings", () => {
  assert.equal(drawAiReadiness(null, "line_art").ready, false);
  assert.deepEqual(drawAiReadiness(ready, "line_art"), { ready: true, reason: "", openSettings: false });
  const off = drawAiReadiness({ ...ready, settings: { ...ready.settings, enabled: false } }, "line_art");
  assert.equal(off.openSettings, true);
  assert.match(off.reason, /还没开启.*模型设置/);
  assert.match(drawAiReadiness({ ...ready, has_key: false }, "line_art").reason, /密钥/);
  assert.match(drawAiReadiness({ ...ready, settings: { ...ready.settings, svg_model: "" } }, "simple_svg").reason, /SVG 文本模型/);
  assert.equal(drawAiReadiness({ ...ready, settings: { ...ready.settings, svg_model: "" } }, "line_art").ready, true);
  assert.match(drawAiReadiness({ ...ready, has_key: false, settings: { ...ready.settings, provider: "dashscope" } }, "line_art").reason, /还没填 AI 生图密钥/);
  const phone = drawAiReadiness({ ...ready, has_key: false, can_edit: false }, "line_art");
  assert.equal(phone.openSettings, false);
  assert.match(phone.reason, /电脑端/);
});

test("request body trims prompt and only carries valid sizes", () => {
  assert.deepEqual(
    buildDrawAiGenerateRequest({ preset: "woodcut", prompt: "  山 ", longSideMm: "60", workArea: { width_mm: 300, height_mm: 200 }, rasterPxPerMm: 10 }),
    { preset: "woodcut", prompt: "山", target_long_side_mm: 60, work_area: { width_mm: 300, height_mm: 200 }, raster_px_per_mm: 10 },
  );
  assert.deepEqual(
    buildDrawAiGenerateRequest({ preset: "woodcut", prompt: "山", longSideMm: "", workArea: { width_mm: 0 }, rasterPxPerMm: 99 }),
    { preset: "woodcut", prompt: "山" },
  );
  assert.equal(buildDrawAiGenerateRequest({ preset: "line_art", prompt: "猫", centerline: true }).centerline, true);
  assert.equal("centerline" in buildDrawAiGenerateRequest({ preset: "woodcut", prompt: "山", centerline: true }), false, "只对线稿");
});

test("placement helpers: size, origin and when to assign a layer", () => {
  assert.deepEqual(canvasSizeFromMm({ width_mm: 50, height_mm: 25 }), { width: 200, height: 100 });
  assert.deepEqual(drawAiPlacementOrigin([]), { x: 0, y: 0 });
  assert.deepEqual(
    drawAiPlacementOrigin([{ x: 10, y: 30, width: 100 }, { x: 200, y: 5, width: -20 }, { x: 999, y: 0, width: 1, isDeleted: true }]),
    { x: 260, y: 5 },
  );
  assert.equal(shouldAssignDrawAiLayer({ layered: false, layer: "image" }), false, "没分层时图片照单一刻法刻，之后画的也照常刻");
  assert.equal(shouldAssignDrawAiLayer({ layered: false, layer: "engrave" }), false);
  assert.equal(shouldAssignDrawAiLayer({ layered: false, layer: "cut" }), true, "切割只能靠切割层");
  assert.equal(shouldAssignDrawAiLayer({ layered: true, layer: "image" }), true);
  // 本地重调后宽高比可能变：长边保持、按实际像素比例
  assert.deepEqual(
    drawAiBitmapSizeMm({ size: { width_mm: 40, height_mm: 20 }, output: { width_px: 100, height_px: 100 } }),
    { width_mm: 40, height_mm: 40 },
  );
  assert.deepEqual(
    drawAiBitmapSizeMm({ size: { width_mm: 40, height_mm: 20 }, output: { width_px: 50, height_px: 200 } }),
    { width_mm: 10, height_mm: 40 },
  );
});

test("error message prefers backend Chinese text", () => {
  assert.equal(drawAiErrorMessage({ status: 409, data: { success: false, result: "上一张还在生成" } }), "上一张还在生成");
  assert.equal(drawAiErrorMessage({ status: 502, data: {} }), "HTTP 502");
  assert.equal(drawAiErrorMessage(null), "请求失败");
});

test("settings panel renders unconfigured, configured and read-only states", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const server = await getViteSsrServer();
  const { DrawAiSettingsPanel } = await server.ssrLoadModule("/src/components/draw/DrawAiSettingsPanel.jsx");
    const render = (status) => renderToStaticMarkup(React.createElement(DrawAiSettingsPanel, { status, onSaved() {} }));
    const base = { enabled: false, provider: "openrouter", base_url: "https://openrouter.ai/api/v1", image_model: "", edit_model: "", svg_model: "" };
    const empty = render({ settings: base, has_key: false, can_edit: true });
    assert.match(empty, /id="draw-ai-api-key"[^>]*placeholder="sk-or-\.\.\."/);
    assert.match(empty, /id="draw-ai-settings-test"[^>]*disabled=""/, "没密钥不能测试连接");
    assert.doesNotMatch(empty, /删除密钥/);
    assert.match(empty, /id="draw-ai-provider"/);
    for (const { id, label } of DRAW_AI_PROVIDERS) {
      assert.ok(empty.includes(label));
      const readonly = render({ settings: { ...base, provider: id }, has_key: true, can_edit: false });
      assert.ok(readonly.includes(label + " 密钥：已填写"));
      assert.doesNotMatch(readonly, /draw-ai-provider|draw-ai-api-key/);
    }
    assert.match(empty, /一句话微调/);
    const done = render({ settings: { ...base, enabled: true, image_model: "vendor/img" }, has_key: true, can_edit: true });
    assert.match(done, /已填写（不显示/);
    assert.match(done, /id="draw-ai-enabled"[^>]*checked=""/);
    assert.match(done, /value="vendor\/img"/);
    assert.match(done, /删除密钥/);
    assert.doesNotMatch(done, /id="draw-ai-settings-test"[^>]*disabled=""/);
    const phone = render({ settings: { ...base, enabled: true }, has_key: true, can_edit: false });
    assert.match(phone, /只能在电脑端的创作画板里修改/);
    assert.match(phone, /OpenRouter 密钥：已填写/);
    assert.doesNotMatch(phone, /draw-ai-api-key/, "只读时不出现输入框");
});

test("G2：未分层画布遇路线“转图片”放矢量或放后位图与矢量混排时自动开启分层", async () => {
  const bmp = { id: "bmp-1", type: "image", fileId: "f1", x: 0, y: 0, width: 100, height: 100 };
  const vec = { id: "vec-1", type: "rectangle", x: 0, y: 0, width: 40, height: 40 };
  const svgVec = { id: "svg-1", type: "image", fileId: "f2", customData: { moss_vector: { version: 1 } } };
  const refPhoto = { id: "ref-1", type: "image", fileId: "f3", customData: { moss_reference: true } };

  // 1) 未分层画布 + 全局路线“转图片” + 放矢量（如中心线或印章）→ 必须自动分层，避免被当位图/双线
  assert.equal(
    shouldAssignDrawAiLayer({ layered: false, layer: "engrave", engraveRoute: "image", existingElements: [] }),
    true,
    "路线为“转图片”时放矢量结果必须自动开启分层",
  );
  // 2) 未分层画布已有位图 + 新放矢量 → 自动分层，避免整幅退回光栅
  assert.equal(
    shouldAssignDrawAiLayer({ layered: false, layer: "engrave", engraveRoute: "vector", existingElements: [bmp] }),
    true,
    "已有位图再放矢量时必须自动分层",
  );
  // 3) 未分层画布已有矢量 + 新放位图 → 自动分层
  assert.equal(
    shouldAssignDrawAiLayer({ layered: false, layer: "image", engraveRoute: "vector", existingElements: [vec] }),
    true,
    "已有矢量再放位图时必须自动分层",
  );
  assert.equal(
    shouldAssignDrawAiLayer({ layered: false, layer: "image", engraveRoute: "vector", existingElements: [svgVec] }),
    true,
    "已有导入 SVG 矢量再放位图时必须自动分层",
  );
  // 4) 仅参考底图不参与雕刻，不算位图冲突；纯同类不强行分层
  assert.equal(
    shouldAssignDrawAiLayer({ layered: false, layer: "engrave", engraveRoute: "vector", existingElements: [refPhoto] }),
    false,
    "参考底图不算位图元素",
  );
  assert.equal(
    shouldAssignDrawAiLayer({ layered: false, layer: "image", engraveRoute: "vector", existingElements: [bmp] }),
    false,
    "同为位图不强行分层",
  );

  // 5) DrawPage.placeAiResult 必须把 engraveRoute 与已有元素传给自动分层判断，并输出“已自动分层：”提示
  const { planDrawAiLayerAssignment } = await import("../src/drawAiGenerate.js");
  const { SURFACE_CUT_DISABLED_REASON } = await import("../src/drawLayers.js");

  const cutPlan = planDrawAiLayerAssignment({
    layered: false,
    layer: "cut",
    engraveRoute: "vector",
    existingElements: [],
    surfaceOnlyMaterial: true,
  });
  assert.equal(cutPlan.needsCutFallbackConfirm, true, "表面通用材料放切割结果须先征求确认或提示");
  assert.equal(cutPlan.blockedReason, SURFACE_CUT_DISABLED_REASON);
  assert.equal(cutPlan.fallbackLayer, "engrave");
  assert.equal(cutPlan.assign, false, "未确认前不得先开启分层");

  const drawPageSrc = readPageSource("pages/DrawPage.jsx");
  const placeStart = drawPageSrc.indexOf("const placeAiResult =");
  const placeBlock = drawPageSrc.slice(placeStart, drawPageSrc.indexOf("useEffect(() => {", placeStart));
  assert.match(placeBlock, /engraveRoute/, "placeAiResult 必须传入当前雕刻路线 engraveRoute");
  assert.match(placeBlock, /已自动分层：/, "自动开启分层后必须给出“已自动分层：…”提示");
});

test("G3：表面通用材料放剪影切割不先开分层也不留未归层元素，先提示或经确认改放矢量雕刻层", async () => {
  const { planDrawAiLayerAssignment } = await import("../src/drawAiGenerate.js");
  const { SURFACE_CUT_DISABLED_REASON } = await import("../src/drawLayers.js");

  const cutPlan = planDrawAiLayerAssignment({
    layered: false,
    layer: "cut",
    engraveRoute: "vector",
    existingElements: [],
    surfaceOnlyMaterial: true,
  });
  assert.equal(cutPlan.needsCutFallbackConfirm, true, "表面通用材料放切割结果须先征求确认或提示");
  assert.equal(cutPlan.blockedReason, SURFACE_CUT_DISABLED_REASON);
  assert.equal(cutPlan.fallbackLayer, "engrave");
  assert.equal(cutPlan.assign, false, "未确认前不得先开启分层");

  const drawPageSrc = readPageSource("pages/DrawPage.jsx");
  const placeStart = drawPageSrc.indexOf("const placeAiResult =");
  const placeBlock = drawPageSrc.slice(placeStart, drawPageSrc.indexOf("useEffect(() => {", placeStart));
  assert.match(
    placeBlock,
    /isSurfaceOnlyLibMat[\s\S]{0,400}showConfirm|needsCutFallbackConfirm[\s\S]{0,400}showConfirm/,
    "表面通用材料放切割结果时须在改图层前弹窗提示或询问改放矢量雕刻层",
  );
  assert.doesNotMatch(
    placeBlock,
    /if \(outcome\.error\) notes\.push\(`没放进图层/,
    "图层归层失败时不得继续提交半成品分层与未归层元素",
  );
});

/** 驱动真实 React 函数组件（支持 useState / useRef / useCallback / useEffect）用于节点单测。 */
function createReactComponentDriver(React, Component) {
  const internals = React.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED;
  const slots = [];
  const effects = [];
  let cursor = 0;

  const depsChanged = (prev, next) => {
    if (!prev || !next || prev.length !== next.length) return true;
    for (let i = 0; i < prev.length; i += 1) {
      if (!Object.is(prev[i], next[i])) return true;
    }
    return false;
  };

  const dispatcher = {
    useState(initial) {
      const idx = cursor++;
      if (!(idx in slots)) {
        slots[idx] = typeof initial === "function" ? initial() : initial;
      }
      const setState = (updater) => {
        const prev = slots[idx];
        slots[idx] = typeof updater === "function" ? updater(prev) : updater;
      };
      return [slots[idx], setState];
    },
    useRef(initial) {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = { current: initial };
      return slots[idx];
    },
    useCallback(fn, deps) {
      const idx = cursor++;
      if (!(idx in slots) || depsChanged(slots[idx].deps, deps)) {
        slots[idx] = { fn, deps };
      }
      return slots[idx].fn;
    },
    useMemo(fn, deps) {
      const idx = cursor++;
      if (!(idx in slots) || depsChanged(slots[idx].deps, deps)) {
        slots[idx] = { value: fn(), deps };
      }
      return slots[idx].value;
    },
    useEffect(fn, deps) {
      const idx = cursor++;
      const prev = slots[idx];
      if (!prev || depsChanged(prev.deps, deps)) {
        slots[idx] = { deps, cleanup: prev?.cleanup };
        effects.push({ idx, fn });
      }
    },
  };

  const render = (props) => {
    const prevDispatcher = internals.ReactCurrentDispatcher.current;
    internals.ReactCurrentDispatcher.current = dispatcher;
    let tree;
    try {
      cursor = 0;
      tree = Component(props);
    } finally {
      internals.ReactCurrentDispatcher.current = prevDispatcher;
    }
    while (effects.length) {
      const eff = effects.shift();
      if (typeof slots[eff.idx]?.cleanup === "function") slots[eff.idx].cleanup();
      const cleanup = eff.fn();
      if (typeof cleanup === "function") slots[eff.idx].cleanup = cleanup;
    }
    return tree;
  };

  const cleanupAll = () => {
    for (const slot of slots) {
      if (slot && typeof slot.cleanup === "function") slot.cleanup();
    }
  };

  return { render, cleanupAll };
}

function findElement(node, predicate) {
  if (!node || typeof node !== "object") return null;
  if (Array.isArray(node)) {
    for (const child of node) {
      const hit = findElement(child, predicate);
      if (hit) return hit;
    }
    return null;
  }
  if (predicate(node)) return node;
  if (node.children) {
    const hit = findElement(node.children, predicate);
    if (hit) return hit;
  }
  if (node.props?.children) {
    return findElement(node.props.children, predicate);
  }
  return null;
}

function textContent(node) {
  if (node == null || typeof node === "boolean") return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textContent).join("");
  if (typeof node === "object") {
    return textContent(node.props?.children ?? node.children ?? "");
  }
  return "";
}

test("G5：按当前图片层有效线距算 rasterPxPerMm 传给弹窗，生图与 reprocess 都携带且 reprocess 展示 warnings 并更新卡片尺寸", async () => {
  const React = (await import("react")).default;
  const mod = await import("../src/drawAiGenerate.js");

  assert.equal(typeof mod.effectiveDrawAiRasterPxPerMm, "function", "应导出 effectiveDrawAiRasterPxPerMm 计算有效像素密度");
  assert.equal(mod.effectiveDrawAiRasterPxPerMm({}), 10, "缺省 0.1 mm → 10 px/mm");
  assert.equal(mod.effectiveDrawAiRasterPxPerMm({ pixelSizeMm: 0.1, lineIntervalScale: "0.8" }), 12.5);
  assert.ok(
    Math.abs(mod.effectiveDrawAiRasterPxPerMm({ pixelSizeMm: 0.08, lineIntervalScale: "1.5" }) - 1 / 0.12) < 0.01,
    "0.08 × 1.5 = 0.12 mm → ~8.333 px/mm",
  );
  assert.equal(mod.effectiveDrawAiRasterPxPerMm({ pixelSizeMm: 0.005, lineIntervalScale: "1" }), 50, "上限夹紧到 50");
  assert.equal(mod.effectiveDrawAiRasterPxPerMm({ pixelSizeMm: 2, lineIntervalScale: "2" }), 1, "下限夹紧到 1");

  const drawPageSrc = readPageSource("pages/DrawPage.jsx");
  assert.match(drawPageSrc, /<AiGenerateModal[\s\S]{0,260}rasterPxPerMm=/, "DrawPage 必须把计算好的 rasterPxPerMm 传给 AiGenerateModal");

  const server = await getViteSsrServer();
  const prevFetch = globalThis.fetch;
  const prevDoc = globalThis.document;
  const prevWindow = globalThis.window;
  const prevSetTimeout = globalThis.setTimeout;
  const prevClearTimeout = globalThis.clearTimeout;
  const posted = [];
  const pendingTimers = [];
  try {
    globalThis.document = { body: { nodeType: 1 }, activeElement: null, addEventListener() {}, removeEventListener() {} };
    globalThis.setTimeout = (fn) => {
      const id = pendingTimers.length + 1;
      pendingTimers.push({ id, fn, cancelled: false });
      return id;
    };
    globalThis.clearTimeout = (id) => {
      const item = pendingTimers.find((t) => t.id === id);
      if (item) item.cancelled = true;
    };
    globalThis.window = {
      location: { origin: "http://127.0.0.1:8080" },
      addEventListener() {},
      removeEventListener() {},
      setTimeout: globalThis.setTimeout,
      clearTimeout: globalThis.clearTimeout,
    };
    globalThis.fetch = async (url, opts = {}) => {
      const target = String(url);
      const body = opts.body ? JSON.parse(opts.body) : null;
      if (opts.method === "POST") posted.push({ url: target, body });
      if (target.endsWith("/api/draw/ai-settings")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({ success: true, result: ready }),
          text: async () => JSON.stringify({ success: true, result: ready }),
        };
      }
      if (target.endsWith("/api/draw/ai-generate")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              preset: "line_art",
              layer: "image",
              size: { width_mm: 40, height_mm: 20 },
              output: {
                kind: "bitmap",
                image_data_url: "data:image/png;base64,AA==",
                original_data_url: "data:image/png;base64,ORIG==",
                width_px: 400,
                height_px: 200,
              },
              stats: { island_count: 1, removed_island_count: 0, dropout_count: 0 },
              model: "vendor/img",
              warnings: [],
            },
          }),
          text: async () => "",
        };
      }
      if (target.endsWith("/api/draw/local-op")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: true,
            result: {
              action: "reprocess",
              bitmap: {
                image_data_url: "data:image/png;base64,REPROC==",
                width_px: 200,
                height_px: 400,
              },
              stats: { island_count: 1, removed_island_count: 0, dropout_count: 0 },
              warnings: ["原图分辨率不够，按这个尺寸雕刻会有点糊"],
            },
          }),
          text: async () => "",
        };
      }
      throw new Error(`unexpected fetch: ${target}`);
    };

    const { AiGenerateModal } = await server.ssrLoadModule("/src/components/draw/AiGenerateModal.jsx");
    const props = { open: true, onClose() {}, workArea: { width_mm: 300, height_mm: 200 }, rasterPxPerMm: 12.5, onPlace: async () => "" };
    const driver = createReactComponentDriver(React, AiGenerateModal);
    try {
      let tree = driver.render(props);
      await new Promise((resolve) => prevSetTimeout(resolve, 0));
      tree = driver.render(props);

      const promptInput = findElement(tree, (n) => n.props?.id === "draw-ai-prompt");
      assert.ok(promptInput, "应渲染提示词输入框");
      promptInput.props.onChange({ target: { value: "一只猫" } });
      tree = driver.render(props);

      const genBtn = findElement(tree, (n) => n.props?.id === "draw-ai-generate");
      await genBtn.props.onClick();
      tree = driver.render(props);

      const genPost = posted.find((p) => p.url.endsWith("/api/draw/ai-generate"));
      assert.ok(genPost, "应发起生图请求");
      assert.equal(genPost.body.raster_px_per_mm, 12.5, "生图请求必须携带 raster_px_per_mm");

      const slider = findElement(tree, (n) => n.props?.className === "draw-ai-threshold");
      assert.ok(slider, "应渲染黑白阈值滑块");
      slider.props.onChange({ target: { value: "90" } });
      tree = driver.render(props);
      for (const t of pendingTimers.filter((x) => !x.cancelled)) {
        await t.fn();
      }
      tree = driver.render(props);

      const reprocPost = posted.find((p) => p.url.endsWith("/api/draw/local-op"));
      assert.ok(reprocPost, "滑块防抖后应发起 local-op reprocess 请求");
      assert.equal(reprocPost.body.raster_px_per_mm, 12.5, "reprocess 请求必须携带 raster_px_per_mm");

      const msgEl = findElement(tree, (n) => n.props?.id === "draw-ai-message");
      assert.match(textContent(msgEl), /原图分辨率不够/, "reprocess 后必须显示返回的 warnings");

      const caption = findElement(tree, (n) => n.type === "figcaption");
      assert.match(textContent(caption), /20×40 mm/, "reprocess 改变像素宽高比后，卡片尺寸显示应更新为 20×40 mm");
    } finally {
      driver.cleanupAll();
    }
  } finally {
    globalThis.fetch = prevFetch;
    globalThis.document = prevDoc;
    globalThis.window = prevWindow;
    globalThis.setTimeout = prevSetTimeout;
    globalThis.clearTimeout = prevClearTimeout;
  }
});

test("G8：模型设置改了接口地址或填了未保存新密钥时，测试连接与读取可用模型禁用并提示先保存", async () => {
  const React = (await import("react")).default;
  const server = await getViteSsrServer();
  const { DrawAiSettingsPanel } = await server.ssrLoadModule("/src/components/draw/DrawAiSettingsPanel.jsx");
    const status = {
      settings: {
        enabled: true,
        provider: "openrouter",
        base_url: "https://openrouter.ai/api/v1",
        image_model: "vendor/img",
        edit_model: "",
        svg_model: "vendor/txt",
      },
      has_key: true,
      can_edit: true,
    };
    const props = { status, onSaved() {} };
    const driver = createReactComponentDriver(React, DrawAiSettingsPanel);
    try {
      let tree = driver.render(props);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-test").props.disabled, false);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-models").props.disabled, false);
      assert.doesNotMatch(textContent(tree), /请先保存修改再测试/);

      // 1) 输入未保存新密钥 → 两个按钮禁用并提示“请先保存修改再测试”
      findElement(tree, (n) => n.props?.id === "draw-ai-api-key").props.onChange({ target: { value: "sk-or-unsaved" } });
      tree = driver.render(props);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-test").props.disabled, true, "新密钥未保存时测试连接应禁用");
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-models").props.disabled, true, "新密钥未保存时读取模型应禁用");
      assert.match(textContent(tree), /请先保存修改再测试/);

      // 清空新密钥恢复可用
      findElement(tree, (n) => n.props?.id === "draw-ai-api-key").props.onChange({ target: { value: "" } });
      tree = driver.render(props);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-test").props.disabled, false);

      // 2) 修改接口地址未保存 → 两个按钮禁用并提示“请先保存修改再测试”
      findElement(tree, (n) => n.props?.id === "draw-ai-base-url").props.onChange({ target: { value: "https://proxy.example/v1" } });
      tree = driver.render(props);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-test").props.disabled, true, "base_url 未保存时测试连接应禁用");
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-models").props.disabled, true, "base_url 未保存时读取模型应禁用");
      assert.match(textContent(tree), /请先保存修改再测试/);

      // 改回已存地址恢复可用；仅修改模型名不禁用读取可用模型
      findElement(tree, (n) => n.props?.id === "draw-ai-base-url").props.onChange({ target: { value: "https://openrouter.ai/api/v1" } });
      findElement(tree, (n) => n.props?.id === "draw-ai-image-model").props.onChange({ target: { value: "vendor/img-2" } });
      tree = driver.render(props);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-test").props.disabled, false);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-settings-models").props.disabled, false);
      assert.doesNotMatch(textContent(tree), /请先保存修改再测试/);

      const field = (id) => findElement(tree, (n) => n.props?.id === "draw-ai-" + id).props;
      const change = (id, value) => {
        field(id).onChange({ target: { value } });
        tree = driver.render(props);
      };
      change("api-key", "draft-key");
      change("provider", "openai_compat");
      assert.equal(field("base-url").value, "https://api.openai.com/v1");
      assert.equal(field("api-key").value, "", "切换协议应清掉尚未保存的密钥");
      assert.match(field("image-model").placeholder, /gpt-image/);
      assert.equal(field("settings-save").disabled, true, "不可带已存旧密钥跨服务保存");
      assert.match(textContent(tree), /重新填写密钥/);
      change("api-key", "new-key");
      assert.equal(field("settings-save").disabled, false);
      change("base-url", "https://relay.example/v1");
      assert.equal(field("api-key").value, "", "改到另一个中转站也不能沿用未保存的密钥");
      change("provider", "dashscope");
      assert.equal(field("base-url").value, "https://relay.example/v1");
      assert.match(field("edit-model").placeholder, /qwen-image-2\.0/);
      assert.match(field("svg-model").placeholder, /qwen-/);
      change("base-url", status.settings.base_url);
      assert.equal(field("settings-test").disabled, true, "只改协议但地址不变也必须先保存");
      assert.equal(field("settings-models").disabled, true);
    } finally {
      driver.cleanupAll();
    }
});

test("DrawAiSettingsPanel 账本引导默认折叠、无入口兜底展开与存量旧密钥迁移提示（4 种状态）", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const server = await getViteSsrServer();
  const { DrawAiSettingsPanel } = await server.ssrLoadModule("/src/components/draw/DrawAiSettingsPanel.jsx");
    const baseSettings = {
      enabled: false,
      provider: "openrouter",
      base_url: "https://openrouter.ai/api/v1",
      image_model: "",
      edit_model: "",
      svg_model: "",
    };
    const legacySlot = { binding_mode: "legacy_standalone", readiness: "unconfigured", protocol: "openrouter" };
    const registryImageSlot = {
      binding_mode: "registry_ref",
      readiness: "ready",
      provider_id: "p_1",
      provider_name: "本机 Magpie",
      protocol: "local_gateway",
      model: "flux",
    };
    const registryTextSlot = {
      binding_mode: "registry_ref",
      readiness: "ready",
      provider_id: "p_2",
      provider_name: "本机 Ollama",
      protocol: "local_gateway",
      model: "qwen2.5",
    };
    const renderHtml = (props) => renderToStaticMarkup(React.createElement(DrawAiSettingsPanel, { onSaved() {}, ...props }));

    // ① 有 onOpenRegistry 且无旧密钥 → 旧表单默认折叠，主推「管理账号与模型」入口可见且可点击
    const unconfiguredDesktopStatus = {
      can_edit: true,
      has_key: false,
      settings: baseSettings,
      draw_image: legacySlot,
      draw_edit: legacySlot,
      draw_text: legacySlot,
      registry_revision: 0,
    };
    const guideHtml = renderHtml({ status: unconfiguredDesktopStatus, onOpenRegistry() {} });
    assert.match(guideHtml, /id="draw-ai-registry-guide"/, "有账本入口且无旧密钥时应显示主推引导卡");
    assert.match(guideHtml, /id="draw-ai-registry-guide-btn"[^>]*class="primary-button"[^>]*>管理账号与模型</, "主推按钮应醒目呈现");
    assert.match(guideHtml, /<details class="ai-registry-legacy-fold" id="draw-ai-legacy-fold">/, "旧独立配置应默认折叠且不带 open");
    assert.doesNotMatch(guideHtml, /id="draw-ai-legacy-migrate-notice"/, "无旧密钥时不显示存量迁移提示");
    const guideSaveMatches = guideHtml.match(/id="draw-ai-settings-save"/g) || [];
    assert.equal(guideSaveMatches.length, 1, "折叠时保存按钮只能渲染一次");
    assert.ok(
      guideHtml.indexOf('id="draw-ai-settings-save"') < guideHtml.indexOf('id="draw-ai-legacy-fold"'),
      "折叠时保存按钮应保留在折叠区之外，保证总开关可直接保存",
    );

    // 部分槽位已迁账本且无旧密钥时仍折叠旧表单，且不重复渲染第二个管理按钮
    const partialNoKeyHtml = renderHtml({
      status: {
        ...unconfiguredDesktopStatus,
        draw_image: registryImageSlot,
        draw_edit: registryImageSlot,
        registry_revision: 1,
      },
      onOpenRegistry() {},
    });
    assert.match(partialNoKeyHtml, /id="draw-ai-registry-guide-btn"/);
    assert.match(partialNoKeyHtml, /id="draw-ai-legacy-fold"/);
    assert.doesNotMatch(partialNoKeyHtml, /id="draw-ai-open-registry-btn"/, "已有主推引导按钮时不重复渲染横幅按钮");

    // 真实组件点击测试：点击主推按钮触发 onOpenRegistry
    let guideClicks = 0;
    const guideDriver = createReactComponentDriver(React, DrawAiSettingsPanel);
    try {
      const tree = guideDriver.render({
        status: unconfiguredDesktopStatus,
        onSaved() {},
        onOpenRegistry: () => {
          guideClicks += 1;
        },
      });
      const guideBtn = findElement(tree, (n) => n.props?.id === "draw-ai-registry-guide-btn");
      assert.ok(guideBtn, "应渲染主推引导按钮");
      guideBtn.props.onClick();
      assert.equal(guideClicks, 1, "点击主推引导按钮应调用 onOpenRegistry");
    } finally {
      guideDriver.cleanupAll();
    }

    // ② 无 onOpenRegistry（对应 AiGenerateModal 中 !(status.can_edit && hasDesktopSession()) 的独立 moss-host serve 回环页）→ 旧表单默认展开，不锁死也不弹账本入口
    const noEntryEmptyHtml = renderHtml({ status: unconfiguredDesktopStatus });
    assert.doesNotMatch(noEntryEmptyHtml, /id="draw-ai-legacy-fold"/, "无账本入口时旧表单必须默认展开");
    assert.doesNotMatch(noEntryEmptyHtml, /id="draw-ai-registry-guide"/, "无账本入口时不显示账本引导");
    assert.doesNotMatch(noEntryEmptyHtml, /id="draw-ai-legacy-migrate-notice"/, "无账本入口时不显示迁移提示");
    assert.match(noEntryEmptyHtml, /id="draw-ai-api-key"/);
    assert.match(noEntryEmptyHtml, /id="draw-ai-settings-save"/);

    const noEntryWithKeyHtml = renderHtml({
      status: { ...unconfiguredDesktopStatus, has_key: true, settings: { ...baseSettings, enabled: true, image_model: "vendor/img" } },
    });
    assert.doesNotMatch(noEntryWithKeyHtml, /id="draw-ai-legacy-fold"/);
    assert.doesNotMatch(noEntryWithKeyHtml, /id="draw-ai-legacy-migrate-notice"/);

    // ③ 有旧密钥且槽位未迁账本 + 有 onOpenRegistry → 显示迁往账本提示与直达按钮，并保持旧表单展开
    const legacyActiveStatus = {
      can_edit: true,
      has_key: true,
      settings: { ...baseSettings, enabled: true, image_model: "vendor/img", svg_model: "vendor/txt" },
      draw_image: { ...legacySlot, readiness: "ready", model: "vendor/img" },
      draw_edit: { ...legacySlot, readiness: "ready", model: "vendor/img" },
      draw_text: { ...legacySlot, readiness: "ready", model: "vendor/txt" },
      registry_revision: 0,
    };
    const migrateHtml = renderHtml({ status: legacyActiveStatus, onOpenRegistry() {} });
    assert.match(migrateHtml, /id="draw-ai-legacy-migrate-notice"/, "存量旧密钥且未迁账本时应显示迁移提示");
    assert.match(migrateHtml, /id="draw-ai-legacy-migrate-btn"/, "应提供直达账号与模型的迁移按钮");
    assert.doesNotMatch(migrateHtml, /id="draw-ai-legacy-fold"/, "存量旧密钥仍在用时不得折叠旧表单");
    assert.doesNotMatch(migrateHtml, /id="draw-ai-registry-guide"/);

    // 部分槽位未迁（draw_text 或 draw_edit 仍停在旧独立配置）同样显示迁移提示且不折叠
    const partialLegacyTextHtml = renderHtml({
      status: {
        ...legacyActiveStatus,
        draw_image: registryImageSlot,
        draw_edit: registryImageSlot,
        registry_revision: 2,
      },
      onOpenRegistry() {},
    });
    assert.match(partialLegacyTextHtml, /id="draw-ai-legacy-migrate-notice"/);
    assert.match(partialLegacyTextHtml, /文本与微调.*旧独立密钥/);
    assert.doesNotMatch(partialLegacyTextHtml, /id="draw-ai-legacy-fold"/);
    assert.doesNotMatch(partialLegacyTextHtml, /id="draw-ai-open-registry-btn"/);

    const partialLegacyEditHtml = renderHtml({
      status: {
        ...legacyActiveStatus,
        draw_image: registryImageSlot,
        draw_edit: { ...legacySlot, readiness: "ready", model: "vendor/edit" },
        draw_text: registryTextSlot,
        registry_revision: 2,
      },
      onOpenRegistry() {},
    });
    assert.match(partialLegacyEditHtml, /id="draw-ai-legacy-migrate-notice"/, "draw_edit 仍在旧配置时也应显示迁移提示");
    assert.doesNotMatch(partialLegacyEditHtml, /id="draw-ai-legacy-fold"/);

    // 真实组件点击测试：点击迁移按钮触发 onOpenRegistry
    let migrateClicks = 0;
    const migrateDriver = createReactComponentDriver(React, DrawAiSettingsPanel);
    try {
      const tree = migrateDriver.render({
        status: legacyActiveStatus,
        onSaved() {},
        onOpenRegistry: () => {
          migrateClicks += 1;
        },
      });
      const migrateBtn = findElement(tree, (n) => n.props?.id === "draw-ai-legacy-migrate-btn");
      assert.ok(migrateBtn, "应渲染迁移按钮");
      migrateBtn.props.onClick();
      assert.equal(migrateClicks, 1, "点击迁移按钮应调用 onOpenRegistry");
    } finally {
      migrateDriver.cleanupAll();
    }

    // ④ 已有槽位全迁账本（即使旧密钥尚未清理，has_key: true）→ 不弹多余旧密钥迁移提示，旧表单保持折叠
    const fullyMigratedHtml = renderHtml({
      status: {
        can_edit: true,
        has_key: true,
        settings: { ...baseSettings, enabled: true },
        draw_image: registryImageSlot,
        draw_edit: registryImageSlot,
        draw_text: registryTextSlot,
        registry_revision: 3,
      },
      onOpenRegistry() {},
    });
    assert.doesNotMatch(fullyMigratedHtml, /id="draw-ai-legacy-migrate-notice"/, "全迁账本后不得弹多余旧密钥迁移提示");
    assert.doesNotMatch(fullyMigratedHtml, /id="draw-ai-registry-guide"/);
    assert.match(fullyMigratedHtml, /id="draw-ai-legacy-fold"/, "全迁账本后旧独立配置应折叠");
    assert.match(fullyMigratedHtml, /id="draw-ai-open-registry-btn"/, "全迁账本后由状态横幅提供管理账号与模型入口");
});

test("AiGenerateModal 仅在 can_edit && hasDesktopSession() 同时成立时暴露账本页，无桌面会话回环页保持旧表单展开", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const server = await getViteSsrServer();
  const prevFetch = globalThis.fetch;
  const prevDoc = globalThis.document;
  const prevWindow = globalThis.window;
  const unconfiguredStatus = {
    can_edit: true,
    has_key: false,
    settings: {
      enabled: false,
      provider: "openrouter",
      base_url: "https://openrouter.ai/api/v1",
      image_model: "",
      edit_model: "",
      svg_model: "",
    },
    draw_image: { binding_mode: "legacy_standalone", readiness: "unconfigured", protocol: "openrouter" },
    draw_edit: { binding_mode: "legacy_standalone", readiness: "unconfigured", protocol: "openrouter" },
    draw_text: { binding_mode: "legacy_standalone", readiness: "unconfigured", protocol: "openrouter" },
    registry_revision: 0,
  };
  let authMod = null;
  try {
    globalThis.document = { body: { nodeType: 1 }, activeElement: null, addEventListener() {}, removeEventListener() {} };
    globalThis.window = {
      location: { origin: "http://127.0.0.1:9666", hostname: "127.0.0.1", port: "9666", protocol: "http:" },
      addEventListener() {},
      removeEventListener() {},
      setTimeout: globalThis.setTimeout,
      clearTimeout: globalThis.clearTimeout,
    };
    globalThis.fetch = async (url) => {
      const target = String(url);
      if (target.endsWith("/api/draw/ai-settings")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({ success: true, result: unconfiguredStatus }),
          text: async () => JSON.stringify({ success: true, result: unconfiguredStatus }),
        };
      }
      throw new Error(`unexpected fetch: ${target}`);
    };

    authMod = await server.ssrLoadModule("/src/authSession.js");
    const { AiGenerateModal } = await server.ssrLoadModule("/src/components/draw/AiGenerateModal.jsx");
    const { DrawAiSettingsPanel } = await server.ssrLoadModule("/src/components/draw/DrawAiSettingsPanel.jsx");
    const { AiProviderRegistryPanel } = await server.ssrLoadModule("/src/components/draw/AiProviderRegistryPanel.jsx");

    // 1) 独立 moss-host serve 回环页：can_edit=true 但 hasDesktopSession()=false
    authMod.clearDesktopSession();
    assert.equal(authMod.hasDesktopSession(), false);
    const loopbackProps = {
      open: true,
      onClose() {},
      workArea: { width_mm: 300, height_mm: 200 },
      rasterPxPerMm: 10,
      onPlace: async () => "",
      initialTab: "registry",
    };
    const loopbackDriver = createReactComponentDriver(React, AiGenerateModal);
    try {
      let tree = loopbackDriver.render(loopbackProps);
      await new Promise((resolve) => setTimeout(resolve, 0));
      tree = loopbackDriver.render(loopbackProps);

      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-tab-registry"), null, "无桌面会话时不得渲染「账号与模型」标签");
      assert.equal(findElement(tree, (n) => n.type === AiProviderRegistryPanel), null, "无桌面会话时即使传入 initialTab=registry 也不得挂载账本面板");
      const settingsEl = findElement(tree, (n) => n.type === DrawAiSettingsPanel);
      assert.ok(settingsEl, "无桌面会话时应回落渲染模型设置面板");
      assert.equal(settingsEl.props.onOpenRegistry, undefined, "无桌面会话时不得向设置面板透传 onOpenRegistry");

      const settingsHtml = renderToStaticMarkup(React.createElement(DrawAiSettingsPanel, settingsEl.props));
      assert.doesNotMatch(settingsHtml, /id="draw-ai-legacy-fold"/, "无桌面会话回环页旧独立表单必须保持默认展开");
      assert.doesNotMatch(settingsHtml, /id="draw-ai-registry-guide"/);
      assert.match(settingsHtml, /id="draw-ai-api-key"/);
    } finally {
      loopbackDriver.cleanupAll();
    }

    // 2) Tauri 桌面主窗口：can_edit=true 且 hasDesktopSession()=true
    globalThis.window.__TAURI__ = {
      core: {
        invoke: async (cmd) => (cmd === "get_desktop_session" ? "a".repeat(64) : null),
      },
    };
    assert.equal(await authMod.refreshDesktopSession(), true);
    assert.equal(authMod.hasDesktopSession(), true);

    const desktopProps = {
      open: true,
      onClose() {},
      workArea: { width_mm: 300, height_mm: 200 },
      rasterPxPerMm: 10,
      onPlace: async () => "",
    };
    const desktopDriver = createReactComponentDriver(React, AiGenerateModal);
    try {
      let tree = desktopDriver.render(desktopProps);
      await new Promise((resolve) => setTimeout(resolve, 0));
      tree = desktopDriver.render(desktopProps);

      assert.ok(findElement(tree, (n) => n.props?.id === "draw-ai-tab-registry"), "桌面主窗口应渲染「账号与模型」标签");
      const settingsEl = findElement(tree, (n) => n.type === DrawAiSettingsPanel);
      assert.ok(settingsEl, "未配置时桌面主窗口自动切到模型设置面板");
      assert.equal(typeof settingsEl.props.onOpenRegistry, "function", "桌面主窗口应透传 onOpenRegistry");

      const settingsHtml = renderToStaticMarkup(React.createElement(DrawAiSettingsPanel, settingsEl.props));
      assert.match(settingsHtml, /id="draw-ai-legacy-fold"/, "桌面主窗口无旧密钥时旧独立表单应默认折叠");
      assert.match(settingsHtml, /id="draw-ai-registry-guide-btn"/, "桌面主窗口无旧密钥时应展示主推引导按钮");

      // 点击 onOpenRegistry 切到账本页并挂载 AiProviderRegistryPanel
      settingsEl.props.onOpenRegistry();
      tree = desktopDriver.render(desktopProps);
      const regPanel = findElement(tree, (n) => n.type === AiProviderRegistryPanel);
      assert.ok(regPanel, "桌面主窗口点击入口后应挂载 AiProviderRegistryPanel");
      assert.equal(regPanel.props.canEdit, true);
    } finally {
      desktopDriver.cleanupAll();
    }
  } finally {
    authMod?.clearDesktopSession();
    globalThis.fetch = prevFetch;
    globalThis.document = prevDoc;
    globalThis.window = prevWindow;
  }
});

test("AiProviderRegistryPanel 交互：openai_compat 百炼域名一键切协议、历史百炼 voice_asr 温和提示与总开关未开提醒", async () => {
  const React = (await import("react")).default;
  const server = await getViteSsrServer();
  const prevFetch = globalThis.fetch;
  const snapshot = {
    schema_version: 1,
    initialized: true,
    registry_revision: 3,
    providers: [
      {
        id: "p_ds",
        name: "我的百炼",
        protocol: "dashscope",
        enabled: true,
        base_url: "https://dashscope.aliyuncs.com",
        has_key: true,
        key_requirement: "required",
        key_revision: 1,
        binding_scope: {
          protocol: "dashscope",
          canonical_origin: "https://dashscope.aliyuncs.com:443",
          approved_service_path_prefix: "",
        },
        models: [],
      },
    ],
    slots: {
      draw_image: {
        mode: "registry_ref",
        provider_id: "p_ds",
        model_id: "wan2.7-image-pro",
        expected_binding_scope: {
          protocol: "dashscope",
          canonical_origin: "https://dashscope.aliyuncs.com:443",
          approved_service_path_prefix: "",
        },
        extras: {},
      },
      draw_text: { mode: "legacy_standalone" },
      laser_feedback: { mode: "legacy_standalone" },
      voice_llm: { mode: "legacy_standalone" },
      voice_vision: { mode: "legacy_standalone" },
      voice_tts: {
        mode: "registry_ref",
        provider_id: "p_ds",
        model_id: "qwen3-tts-flash",
        expected_binding_scope: {
          protocol: "dashscope",
          canonical_origin: "https://dashscope.aliyuncs.com:443",
          approved_service_path_prefix: "",
        },
        extras: {},
      },
      voice_asr: {
        mode: "registry_ref",
        provider_id: "p_ds",
        model_id: "fun-asr-flash",
        expected_binding_scope: {
          protocol: "dashscope",
          canonical_origin: "https://dashscope.aliyuncs.com:443",
          approved_service_path_prefix: "",
        },
        extras: {},
      },
      voice_jev: { mode: "legacy_standalone" },
    },
  };
  try {
    globalThis.fetch = async (url) => {
      if (String(url).endsWith("/api/ai/providers")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({ success: true, result: snapshot }),
          text: async () => JSON.stringify({ success: true, result: snapshot }),
        };
      }
      throw new Error(`unexpected fetch: ${url}`);
    };

    const { AiProviderRegistryPanel } = await server.ssrLoadModule("/src/components/draw/AiProviderRegistryPanel.jsx");
    let enableCalls = 0;
    const props = {
      canEdit: true,
      drawAiStatus: { settings: { enabled: false } },
      onEnableDrawAi: async () => {
        enableCalls += 1;
      },
    };
    const driver = createReactComponentDriver(React, AiProviderRegistryPanel);
    try {
      let tree = driver.render(props);
      await new Promise((resolve) => setTimeout(resolve, 0));
      tree = driver.render(props);

      // 1) 新建账号：选 openai_compat 输入百炼按量域名 → 出现一键切换提示，点击后切 dashscope、规范化地址并保留刚填的 api_key
      findElement(tree, (n) => n.props?.id === "ai-reg-add-btn").props.onClick();
      tree = driver.render(props);
      findElement(tree, (n) => n.props?.id === "ai-reg-protocol").props.onChange({ target: { value: "openai_compat" } });
      tree = driver.render(props);
      findElement(tree, (n) => n.props?.id === "ai-reg-base-url").props.onChange({
        target: { value: "https://dashscope.aliyuncs.com/compatible-mode/v1" },
      });
      findElement(tree, (n) => n.props?.id === "ai-reg-api-key").props.onChange({ target: { value: "sk-bailian-demo" } });
      tree = driver.render(props);

      const compatHint = findElement(tree, (n) => n.props?.id === "ai-reg-dashscope-compat-hint");
      assert.ok(compatHint, "应展示百炼协议切换提示");
      assert.equal(findElement(tree, (n) => n.props?.id === "ai-reg-save-btn").props.disabled, false, "提示为非阻断，保存按钮保持可点");

      findElement(tree, (n) => n.props?.id === "ai-reg-switch-dashscope-btn").props.onClick();
      tree = driver.render(props);
      assert.equal(findElement(tree, (n) => n.props?.id === "ai-reg-protocol").props.value, "dashscope");
      assert.equal(findElement(tree, (n) => n.props?.id === "ai-reg-base-url").props.value, "https://dashscope.aliyuncs.com");
      assert.equal(findElement(tree, (n) => n.props?.id === "ai-reg-api-key").props.value, "sk-bailian-demo", "新建草稿同源切协议保留已填密钥");
      assert.equal(findElement(tree, (n) => n.props?.id === "ai-reg-dashscope-compat-hint"), null);

      // 2) 切到功能分配：画板未开总开关时展示非假就绪提醒与一键开启按钮；历史百炼 voice_asr 展示温和提示；qwen3-tts-flash 禁用语速
      findElement(tree, (n) => n.props?.id === "ai-reg-view-slots").props.onClick();
      tree = driver.render(props);
      assert.ok(findElement(tree, (n) => n.props?.id === "ai-reg-draw-master-off-notice"), "画板未开总开关时应显示顶部提醒");
      assert.match(textContent(findElement(tree, (n) => n.props?.id === "ai-slot-toggle-draw_image")), /待开启 AI 生图总开关/);

      await findElement(tree, (n) => n.props?.id === "ai-reg-enable-draw-ai-btn").props.onClick();
      assert.equal(enableCalls, 1, "点击一键开启按钮应触发 onEnableDrawAi");

      assert.match(
        textContent(findElement(tree, (n) => n.props?.id === "ai-slot-toggle-voice_asr")),
        /无 \/audio\/transcriptions 接口/,
        "历史已绑百炼 voice_asr 在摘要层温和提示切换",
      );
      findElement(tree, (n) => n.props?.id === "ai-slot-toggle-voice_asr").props.onClick();
      tree = driver.render(props);
      assert.match(
        textContent(findElement(tree, (n) => n.props?.id === "ai-slot-incompatible-hint-voice_asr")),
        /阿里云百炼不提供 \/audio\/transcriptions/,
      );

      findElement(tree, (n) => n.props?.id === "ai-slot-toggle-voice_tts").props.onClick();
      tree = driver.render(props);
      assert.equal(findElement(tree, (n) => n.props?.id === "ai-slot-speed-voice_tts").props.disabled, true);
      assert.match(textContent(findElement(tree, (n) => n.props?.id === "ai-slot-tts-note-voice_tts")), /语速调节不生效/);
    } finally {
      driver.cleanupAll();
    }
  } finally {
    globalThis.fetch = prevFetch;
  }
});

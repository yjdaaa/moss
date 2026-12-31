import assert from "node:assert/strict";
import test from "node:test";
import { getViteSsrServer } from "./_viteSsr.mjs";
import { readPageSource } from "./pageSource.mjs";
import {
  buildDrawAiGenerateRequest,
  canvasSizeFromMm,
  DRAW_AI_PRESETS,
  drawAiErrorMessage,
  drawAiPlacementOrigin,
  drawAiPreset,
  drawAiReadiness,
  shouldAssignDrawAiLayer,
  drawAiBitmapSizeMm,
} from "../src/features/draw/drawAiGenerate.js";

const unbound = { binding_mode: "unbound", readiness: "unconfigured" };
const ready = {
  registry_revision: 4,
  can_edit: true,
  draw_image: { readiness: "ready", binding_mode: "registry_ref", provider_name: "OpenRouter", model: "vendor/img" },
  draw_edit: { readiness: "ready", binding_mode: "registry_ref", provider_name: "OpenRouter", model: "vendor/edit" },
  draw_text: { readiness: "ready", binding_mode: "registry_ref", provider_name: "本机 Ollama", model: "vendor/txt" },
};

test("模型账号跨协议、源站、端口和租户路径不可复用旧密钥", async () => {
  const { providerScopeMayHaveChanged } = await import("../src/shared/ai/aiProviders.js");
  const saved = { protocol: "openrouter", base_url: "https://proxy.example/v1" };
  assert.equal(providerScopeMayHaveChanged(saved, { ...saved, base_url: saved.base_url + "/" }), false);
  assert.equal(providerScopeMayHaveChanged(saved, { ...saved, protocol: "openai_compat" }), true);
  for (const base_url of ["https://proxy.example/v2", "https://proxy.example:8443/v1", "https://other.example/v1", "https://"]) {
    assert.equal(providerScopeMayHaveChanged(saved, { ...saved, base_url }), true);
  }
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
  const off = drawAiReadiness({ ...ready, draw_image: unbound }, "line_art");
  assert.equal(off.openSettings, true);
  assert.match(off.reason, /未绑定生图模型.*顶部模型条/);
  assert.doesNotMatch(off.reason, /账号与模型|模型设置|账本/);
  assert.match(drawAiReadiness({ ...ready, draw_text: unbound }, "simple_svg").reason, /SVG 文本模型/);
  assert.equal(drawAiReadiness({ ...ready, draw_text: unbound }, "line_art").ready, true);
  assert.equal(drawAiReadiness({ ...ready, draw_image: unbound }, "simple_svg").ready, true);
  assert.equal(drawAiReadiness({ ...ready, draw_edit: unbound }, "line_art").ready, true);
  for (const readiness of ["disabled", "invalid", "unconfigured"]) {
    const draw_image = { binding_mode: "registry_ref", readiness, reason: "请检查账号" };
    const blocked = drawAiReadiness({ ...ready, draw_image }, "line_art");
    assert.equal(blocked.ready, false);
    assert.match(blocked.reason, /请检查账号/);
  }
  assert.equal(drawAiReadiness({ ...ready, draw_image: undefined }, "line_art").ready, false);
  const phone = drawAiReadiness({ ...ready, draw_image: unbound, can_edit: false }, "line_art");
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
  const notConfiguredMsg = drawAiErrorMessage({ status: 409, data: { detail: { error_code: "draw_ai_not_configured" } } });
  assert.match(notConfiguredMsg, /未绑定模型.*顶部模型条|模型与密钥/);
  assert.doesNotMatch(notConfiguredMsg, /账号与模型|账本/);
  assert.equal(drawAiErrorMessage(null), "请求失败");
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
  const { planDrawAiLayerAssignment } = await import("../src/features/draw/drawAiGenerate.js");
  const { SURFACE_CUT_DISABLED_REASON } = await import("../src/features/draw/drawLayers.js");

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
  const placeSrc = readPageSource("features/draw/drawAiPlace.js");
  assert.match(drawPageSrc, /placeAiResultOnCanvas\(\{[\s\S]{0,400}engraveRoute/, "DrawPage 必须把 engraveRoute 传给 placeAiResultOnCanvas");
  assert.match(placeSrc, /engraveRoute/, "placeAiResultOnCanvas 必须传入当前雕刻路线 engraveRoute");
  assert.match(placeSrc, /已自动分层：/, "自动开启分层后必须给出“已自动分层：…”提示");
});

test("G3：表面通用材料放剪影切割不先开分层也不留未归层元素，先提示或经确认改放矢量雕刻层", async () => {
  const { planDrawAiLayerAssignment } = await import("../src/features/draw/drawAiGenerate.js");
  const { SURFACE_CUT_DISABLED_REASON } = await import("../src/features/draw/drawLayers.js");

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
  const placeSrc = readPageSource("features/draw/drawAiPlace.js");
  assert.match(drawPageSrc, /placeAiResultOnCanvas\(\{[\s\S]{0,400}isSurfaceOnlyLibMat/, "DrawPage 必须把 isSurfaceOnlyLibMat 传给 placeAiResultOnCanvas");
  assert.match(placeSrc, /showConfirmFn\s*=\s*showConfirm/, "placeAiResultOnCanvas 默认确认框必须指向 showConfirm");
  assert.match(
    placeSrc,
    /isSurfaceOnlyLibMat[\s\S]{0,400}showConfirmFn|needsCutFallbackConfirm[\s\S]{0,400}showConfirmFn/,
    "表面通用材料放切割结果时须在改图层前弹窗提示或询问改放矢量雕刻层",
  );
  assert.doesNotMatch(
    placeSrc,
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
    const hit = findElement(node.props.children, predicate);
    if (hit) return hit;
  }
  if (node.props?.footer) {
    const hit = findElement(node.props.footer, predicate);
    if (hit) return hit;
  }
  if (node.props?.action) {
    const hit = findElement(node.props.action, predicate);
    if (hit) return hit;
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
  const mod = await import("../src/features/draw/drawAiGenerate.js");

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

    const { AiGenerateModal } = await server.ssrLoadModule("/src/features/draw/AiGenerateModal.jsx");
    const props = { open: true, onClose() {}, workArea: { width_mm: 300, height_mm: 200 }, rasterPxPerMm: 12.5, onPlace: async () => "" };
    const driver = createReactComponentDriver(React, AiGenerateModal);
    try {
      let tree = driver.render(props);
      await new Promise((resolve) => prevSetTimeout(resolve, 0));
      tree = driver.render(props);

      const promptInput = findElement(tree, (n) => n.props?.id === "draw-ai-prompt");
      assert.ok(promptInput, "应渲染提示词输入框");
      promptInput.props.onChange("一只猫");
      tree = driver.render(props);

      const genBtn = findElement(tree, (n) => n.props?.id === "draw-ai-generate");
      await genBtn.props.onClick();
      tree = driver.render(props);

      const genPost = posted.find((p) => p.url.endsWith("/api/draw/ai-generate"));
      assert.ok(genPost, "应发起生图请求");
      assert.equal(genPost.body.raster_px_per_mm, 12.5, "生图请求必须携带 raster_px_per_mm");

      const slider = findElement(tree, (n) => n.props?.["data-draw-ai-threshold"]);
      assert.ok(slider, "应渲染黑白阈值滑块");
      slider.props.onChange(90);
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

test("AI 生图首屏风格说明与底部模型摘要：只报告当前预设所用通道并保留恒定费用外发提示", async () => {
  const {
    formatSelectedPresetSummary,
    formatFooterModelSummary,
  } = await import("../src/features/draw/aiGenerateView.js");

  assert.match(formatSelectedPresetSummary("line_art", { centerline: false }), /白底粗黑线.*图片雕刻层/);
  assert.match(formatSelectedPresetSummary("line_art", { centerline: true }), /单线矢量.*线条雕刻层/);
  assert.match(formatSelectedPresetSummary("cut_silhouette"), /切割层/);
  assert.match(formatSelectedPresetSummary("simple_svg"), /线条雕刻层/);

  const allReady = formatFooterModelSummary(ready, "line_art");
  assert.match(allReady.fullLine, /用OpenRouter（vendor\/img）生图/);
  assert.equal(allReady.otherIssuesText, "");
  assert.match(allReady.fullLine, /描述会发送给绑定的模型，可能产生费用/);

  const editBroken = formatFooterModelSummary({
    ...ready,
    draw_edit: { binding_mode: "registry_ref", readiness: "invalid", model: "z-image-turbo" },
    draw_text: unbound,
  }, "line_art");
  assert.match(editBroken.fullLine, /用OpenRouter（vendor\/img）生图/);
  assert.doesNotMatch(editBroken.fullLine, /改图配置失效|文字未设置/);
  assert.match(editBroken.fullLine, /描述会发送给绑定的模型，可能产生费用/);

  const noneReady = formatFooterModelSummary({ can_edit: true, draw_image: unbound, draw_edit: unbound, draw_text: unbound }, "line_art");
  assert.match(noneReady.fullLine, /未设置生图模型/);
  assert.match(noneReady.fullLine, /描述会发送给绑定的模型，可能产生费用/);
});

test("AiGenerateModal 首屏六种风格样图 + 底部换模型入口 + 展开三通道原地 InlineSlotConfigurator，且严格守门非桌面只读态", async () => {
  const React = (await import("react")).default;
  const server = await getViteSsrServer();
  const prevFetch = globalThis.fetch;
  const prevDoc = globalThis.document;
  const prevWindow = globalThis.window;
  let currentSettings = {
    can_edit: true,
    draw_image: unbound,
    draw_edit: unbound,
    draw_text: unbound,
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
          json: async () => ({ success: true, result: currentSettings }),
          text: async () => JSON.stringify({ success: true, result: currentSettings }),
        };
      }
      throw new Error(`unexpected fetch: ${target}`);
    };

    authMod = await server.ssrLoadModule("/src/shared/api/authSession.js");
    const { AiGenerateModal } = await server.ssrLoadModule("/src/features/draw/AiGenerateModal.jsx");
    const { InlineSlotConfigurator } = await server.ssrLoadModule("/src/shared/ai/components/InlineSlotConfigurator.jsx");

    // 1) 独立 moss-host serve 回环页：can_edit=true 但 hasDesktopSession()=false → 严格只读，不挂载 InlineSlotConfigurator
    authMod.clearDesktopSession();
    assert.equal(authMod.hasDesktopSession(), false);
    const loopbackProps = {
      open: true,
      onClose() {},
      workArea: { width_mm: 300, height_mm: 200 },
      rasterPxPerMm: 10,
      onPlace: async () => "",
      initialConfigSlot: "draw_image",
      configSlotNonce: 1,
    };
    const loopbackDriver = createReactComponentDriver(React, AiGenerateModal);
    try {
      let tree = loopbackDriver.render(loopbackProps);
      await new Promise((resolve) => setTimeout(resolve, 0));
      tree = loopbackDriver.render(loopbackProps);

      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-tab-settings"), null, "不得再渲染旧「模型设置」页签");
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-tab-registry"), null, "不得再渲染旧「账号与模型」页签");
      assert.equal(findElement(tree, (n) => n.type === InlineSlotConfigurator), null, "无桌面会话时即使传入 initialConfigSlot 也不得挂载原地配置器");
      const readonlyNote = findElement(tree, (n) => n.props?.id === "draw-ai-readonly-note");
      assert.ok(readonlyNote, "无桌面会话时应展示只读提示");
      assert.match(textContent(readonlyNote), /电脑端主窗口/);
      const imgChip = findElement(tree, (n) => n.props?.id === "draw-ai-channel-draw_image");
      assert.equal(imgChip.type(imgChip.props).type, "span", "只读态顶部模型条不可点击编辑");
      assert.match(textContent(imgChip), /未设置/);
      assert.doesNotMatch(textContent(tree), /账本/, "界面严禁出现「账本」黑话");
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

      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-tab-settings"), null);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-tab-registry"), null);
      // 未配置时首屏保持六种风格样图可见，并直接写明未配置原因与一键「去配置」入口
      assert.equal(findElement(tree, (n) => n.type === InlineSlotConfigurator), null, "首屏先显示风格样图与未配置提示，不直接盖住画图界面");
      const notReady = findElement(tree, (n) => n.props?.id === "draw-ai-not-ready");
      assert.ok(notReady, "未配置时首屏必须直接写明");
      assert.match(textContent(notReady), /未设置生图模型/);
      assert.match(textContent(findElement(tree, (n) => n.props?.id === "draw-ai-footer-model")), /描述会发送给绑定的模型，可能产生费用/);
      const setupBtn = findElement(tree, (n) => n.props?.id === "draw-ai-setup-btn");
      assert.ok(setupBtn, "桌面可写态必须提供一键去配置按钮");
      setupBtn.props.onClick();
      tree = desktopDriver.render(desktopProps);

      const inlineCfg = findElement(tree, (n) => n.type === InlineSlotConfigurator);
      assert.ok(inlineCfg, "点击去配置后原地展开 InlineSlotConfigurator");
      assert.equal(inlineCfg.props.slotId, "draw_image");
      assert.equal(inlineCfg.props.disabled, false);

      // 一键收起回到画图
      findElement(tree, (n) => n.props?.id === "draw-ai-config-collapse").props.onClick();
      tree = desktopDriver.render(desktopProps);
      assert.equal(findElement(tree, (n) => n.type === InlineSlotConfigurator), null, "点收起后应隐藏原地配置器");

      // 切到几何标牌并点底栏唯一主按钮「去选模型」→ 自动展开 draw_text 原地配置器而不发起生成
      findElement(tree, (n) => n.props?.id === "draw-ai-preset-simple_svg").props.onClick();
      tree = desktopDriver.render(desktopProps);
      assert.equal(findElement(tree, (n) => n.props?.id === "draw-ai-generate"), null, "未绑定模型时不重复显示第二颗蓝主按钮");
      await findElement(tree, (n) => n.props?.id === "draw-ai-setup-btn").props.onClick();
      tree = desktopDriver.render(desktopProps);
      const textCfg = findElement(tree, (n) => n.type === InlineSlotConfigurator);
      assert.ok(textCfg, "文字未配置时点击去选模型应原地展开 draw_text 配置器");
      assert.equal(textCfg.props.slotId, "draw_text");

      // 已就绪状态下底栏只报告当前预设用到的通道（不塞无关改图/文字异常），点「换模型」可展开三通道查看并切到改图
      currentSettings = {
        ...ready,
        draw_edit: {
          binding_mode: "registry_ref",
          provider_name: "阿里云百炼",
          model: "z-image-turbo",
          readiness: "invalid",
          reason: "z-image-turbo 仅支持文生图，不支持参考改图",
        },
        draw_text: unbound,
      };
      const partialDriver = createReactComponentDriver(React, AiGenerateModal);
      try {
        let pTree = partialDriver.render(desktopProps);
        await new Promise((resolve) => setTimeout(resolve, 0));
        pTree = partialDriver.render(desktopProps);
        assert.equal(findElement(pTree, (n) => n.type === InlineSlotConfigurator), null, "生图已就绪时默认收起配置器");
        const footerText = textContent(findElement(pTree, (n) => n.props?.id === "draw-ai-footer-model"));
        assert.match(footerText, /OpenRouter（vendor\/img）/);
        assert.match(footerText, /描述会发送给绑定的模型，可能产生费用/);
        assert.doesNotMatch(footerText, /改图配置失效|文字未设置/, "文生图底栏不混入无关通道异常");
        findElement(pTree, (n) => n.props?.id === "draw-ai-switch-model-btn").props.onClick();
        pTree = partialDriver.render(desktopProps);
        const editChip = findElement(pTree, (n) => n.props?.id === "draw-ai-channel-draw_edit");
        assert.equal(editChip.props["data-channel-ready"], "false");
        assert.match(textContent(editChip), /z-image-turbo · 配置失效/);
        assert.equal(findElement(pTree, (n) => n.props?.id === "draw-ai-channel-draw_image").props["data-channel-ready"], "true");
        // 点「改图」原地展开 draw_image forEdit=true
        editChip.props.onClick();
        pTree = partialDriver.render(desktopProps);
        const editCfg = findElement(pTree, (n) => n.type === InlineSlotConfigurator);
        assert.ok(editCfg);
        assert.equal(editCfg.props.slotId, "draw_image");
        assert.equal(editCfg.props.forEdit, true);
      } finally {
        partialDriver.cleanupAll();
      }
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

test("JevSettingsSection 与 SettingsHome 接入原地选型与「模型与密钥」抽屉入口（零账本黑话）", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const server = await getViteSsrServer();
  const { JevSettingsSection } = await server.ssrLoadModule("/src/shared/ai/components/JevSettingsSection.jsx");
  const { SettingsHome } = await server.ssrLoadModule("/src/features/settings/SettingsHome.jsx");

  const jevHtml = renderToStaticMarkup(React.createElement(JevSettingsSection, { frame: "settings" }));
  assert.match(jevHtml, /data-slot-configurator="laser_feedback"/, "JevSettingsSection 须原地嵌入 laser_feedback 配置器");
  assert.doesNotMatch(jevHtml, /去账本绑定|账本/, "JevSettingsSection 不得残留「去账本绑定」旧按钮或「账本」黑话");

  const settingsHtml = renderToStaticMarkup(React.createElement(SettingsHome, { section: "ai" }));
  assert.match(settingsHtml, /data-testid="key-manager-page"/);
  assert.match(settingsHtml, /密钥只存在这台电脑/);
  assert.doesNotMatch(settingsHtml, /settings-open-key-manager-btn/);
  assert.match(settingsHtml, /data-slot-configurator="laser_feedback"/);
  assert.doesNotMatch(settingsHtml, /账本/, "偏好设置不得出现「账本」黑话");
});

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
} from "../src/drawAiGenerate.js";

const unbound = { binding_mode: "unbound", readiness: "unconfigured" };
const ready = {
  registry_revision: 4,
  can_edit: true,
  draw_image: { readiness: "ready", binding_mode: "registry_ref", model: "vendor/img" },
  draw_edit: { readiness: "ready", binding_mode: "registry_ref", model: "vendor/edit" },
  draw_text: { readiness: "ready", binding_mode: "registry_ref", model: "vendor/txt" },
};

test("模型账号跨协议、源站、端口和租户路径不可复用旧密钥", async () => {
  const { providerScopeMayHaveChanged } = await import("../src/aiProviders.js");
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
  assert.match(off.reason, /未绑定生图模型.*模型设置/);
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
  assert.match(drawAiErrorMessage({ status: 409, data: { detail: { error_code: "draw_ai_not_configured" } } }), /未绑定模型/);
  assert.equal(drawAiErrorMessage(null), "请求失败");
});

test("settings panel renders unconfigured, configured and read-only states", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const server = await getViteSsrServer();
  const { DrawAiSettingsPanel } = await server.ssrLoadModule("/src/components/draw/DrawAiSettingsPanel.jsx");
  const render = (status, onOpenRegistry) => renderToStaticMarkup(
    React.createElement(DrawAiSettingsPanel, { status, onOpenRegistry }),
  );
  const open = () => {};
  const empty = render({ ...ready, draw_image: unbound, draw_edit: unbound, draw_text: unbound }, open);
  assert.equal(empty.match(/未绑定/g).length, 3);
  assert.equal(empty.match(/去账本绑定/g).length, 1);
  const done = render(ready, open);
  assert.equal(done.match(/已就绪/g).length, 3);
  assert.match(done, /vendor[/]img.*vendor[/]edit.*vendor[/]txt/);
  const partial = render({ ...ready, draw_edit: unbound }, open);
  assert.match(partial, /改图：<[/]strong><span>未绑定/);
  assert.doesNotMatch(partial, /vendor[/]edit/);
  const phone = render({ ...ready, can_edit: false }, open);
  const web = render(ready);
  for (const html of [phone, web]) {
    assert.match(html, /电脑端/);
    assert.equal(html.match(/已就绪/g).length, 3);
    assert.doesNotMatch(html, /<button|去账本绑定/);
  }
  for (const html of [empty, done, partial, phone, web]) {
    assert.doesNotMatch(html, /<input|<select|<form|测试连接|读取可用模型|删除密钥|保存|总开关/);
  }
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

test("AiGenerateModal 仅在 can_edit && hasDesktopSession() 同时成立时暴露账本页，无桌面会话的回环页只读", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const server = await getViteSsrServer();
  const prevFetch = globalThis.fetch;
  const prevDoc = globalThis.document;
  const prevWindow = globalThis.window;
  const unconfiguredStatus = {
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
      assert.doesNotMatch(settingsHtml, /<input|<select|<button|去账本绑定/);
      assert.match(settingsHtml, /电脑端/);
      assert.equal(settingsHtml.match(/未绑定/g).length, 3);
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
      assert.doesNotMatch(settingsHtml, /<input|<select|测试连接/);
      assert.match(settingsHtml, /去账本绑定/);

      // 点击 onOpenRegistry 切到账本页并挂载 AiProviderRegistryPanel
      settingsEl.props.onOpenRegistry();
      tree = desktopDriver.render(desktopProps);
      const regPanel = findElement(tree, (n) => n.type === AiProviderRegistryPanel);
      assert.ok(regPanel, "桌面主窗口点击入口后应挂载 AiProviderRegistryPanel");
      assert.equal(regPanel.props.canEdit, true);
      assert.equal(regPanel.props.initialView, "slots");
      assert.equal(regPanel.props.initialFocusSlot, "draw_image");
      findElement(tree, (n) => n.props?.id === "draw-ai-tab-generate").props.onClick();
      tree = desktopDriver.render(desktopProps);
      findElement(tree, (n) => n.props?.id === "draw-ai-preset-simple_svg").props.onClick();
      tree = desktopDriver.render(desktopProps);
      await findElement(tree, (n) => n.props?.id === "draw-ai-generate").props.onClick();
      tree = desktopDriver.render(desktopProps);
      findElement(tree, (n) => n.type === DrawAiSettingsPanel).props.onOpenRegistry();
      tree = desktopDriver.render(desktopProps);
      assert.equal(findElement(tree, (n) => n.type === AiProviderRegistryPanel).props.initialFocusSlot, "draw_text");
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

test("AiProviderRegistryPanel 交互：openai_compat 百炼域名一键切协议、历史百炼 voice_asr 温和提示与未绑定状态", async () => {
  const React = (await import("react")).default;
  const server = await getViteSsrServer();
  const prevFetch = globalThis.fetch;
  const snapshot = {
    schema_version: 1,
    initialized: true,
    lifecycle: "registry_active",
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
      draw_text: { mode: "unbound" },
      laser_feedback: { mode: "unbound" },
      voice_llm: { mode: "unbound" },
      voice_vision: { mode: "unbound" },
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
      voice_jev: { mode: "unbound" },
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
    const props = { canEdit: true };
    const driver = createReactComponentDriver(React, AiProviderRegistryPanel);
    try {
      let tree = driver.render(props);
      for (const id of ["ai-slot-mode-draw_image", "ai-slot-save-draw_image"]) {
        assert.equal(findElement(tree, (n) => n.props?.id === id).props.disabled, true, "读取账本前禁止覆盖绑定");
      }
      await new Promise((resolve) => setTimeout(resolve, 0));
      tree = driver.render(props);
      assert.equal(findElement(tree, (n) => n.props?.id === "ai-slot-mode-draw_image").props.disabled, false);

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

      // 2) 切到功能分配：检查画板的绑定摘要，历史百炼 voice_asr 展示温和提示；qwen3-tts-flash 禁用语速
      findElement(tree, (n) => n.props?.id === "ai-reg-view-slots").props.onClick();
      tree = driver.render(props);
      assert.match(textContent(findElement(tree, (n) => n.props?.id === "ai-slot-toggle-draw_image")), /我的百炼.*wan2.7-image-pro/);
      assert.match(textContent(findElement(tree, (n) => n.props?.id === "ai-slot-toggle-draw_text")), /不使用（未绑定）/);
      const drawGroup = findElement(tree, (n) => n.props?.["data-slot-group"] === "draw");
      assert.ok(drawGroup);
      assert.doesNotMatch(textContent(drawGroup), /总开关|一键开启|沿用老设置/);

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

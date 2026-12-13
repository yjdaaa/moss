import assert from "node:assert/strict";
import test from "node:test";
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

const ready = {
  settings: { enabled: true, image_model: "vendor/img", svg_model: "vendor/txt" },
  has_key: true,
  can_edit: true,
};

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
  const { createServer } = await import("vite");
  const server = await createServer({
    configFile: false,
    appType: "custom",
    logLevel: "silent",
    server: { middlewareMode: true },
  });
  try {
    const { DrawAiSettingsPanel } = await server.ssrLoadModule("/src/components/draw/DrawAiSettingsPanel.jsx");
    const render = (status) => renderToStaticMarkup(React.createElement(DrawAiSettingsPanel, { status, onSaved() {} }));
    const base = { enabled: false, provider: "openrouter", base_url: "https://openrouter.ai/api/v1", image_model: "", edit_model: "", svg_model: "" };
    const empty = render({ settings: base, has_key: false, can_edit: true });
    assert.match(empty, /id="draw-ai-api-key"[^>]*placeholder="sk-or-\.\.\."/);
    assert.match(empty, /id="draw-ai-settings-test"[^>]*disabled=""/, "没密钥不能测试连接");
    assert.doesNotMatch(empty, /删除密钥/);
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
  } finally {
    await server.close();
  }
});

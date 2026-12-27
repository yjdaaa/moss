import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

// 通过真正的做作品弹层及更多设置验证各类草稿，省略无关的网络与发送副作用。
export async function makeRenderer(server) {
  const { MakeSheet } = await server.ssrLoadModule("/src/features/make/MakeSheet.jsx");
  const { MakeMoreSheet } = await server.ssrLoadModule("/src/features/make/MakeMoreSheet.jsx");
  const { DEFAULT_IMAGE_EXTRAS } = await server.ssrLoadModule("/src/shared/engrave/workbenchParams.js");
  const { DEFAULT_FILL_SETTINGS } = await server.ssrLoadModule("/src/shared/materials/fillOptions.js");
  return (tool, overrides = {}, more = false, props = {}) => {
    const draft = {
      activeTool: tool === "file" ? "gcode" : tool,
      textContent: "MOSS", textStyleEffective: "outline", textBorder: { shape: "none" },
      textOrigin: "center", imageOrigin: "lower_left", engraveRoute: "vector",
      selectedMaterial: "椴木", selectedThickness: "3",
      imageMode: "jarvis", imageEngravingMode: "raster", imageFields: {},
      imageExtras: DEFAULT_IMAGE_EXTRAS, uploadedImagePath: "photo.png",
      ...overrides,
      assets: { materials: [], ...overrides.assets },
      calibration: { fillSettings: DEFAULT_FILL_SETTINGS, materialApplied: [], maxWidthMm: 200, maxHeightMm: 200, ...overrides.calibration },
    };
    const engrave = { draft, preview: {}, framing: {}, send: {}, gcodeExport: {} };
    return renderToStaticMarkup(React.createElement(more ? MakeMoreSheet : MakeSheet, { open: true, tool, draft, engrave, ...props }));
  };
}

// 数字孪生本地 G-code 后台解析 Worker：将超大 .gcode 文本解析移出浏览器主线程，
// 解析完成后通过 Transferable ArrayBuffer 零拷贝回传紧凑刀路包，保证主线程 60fps 零卡顿。

import { parseGcodeCompact } from "./twinBundle.js";

function collectTransferables(toolpath) {
  const seen = new Set();
  const addView = (v) => {
    if (v && v.buffer instanceof ArrayBuffer) {
      seen.add(v.buffer);
    }
  };
  if (toolpath?.raster) {
    addView(toolpath.raster.maskU8);
    const r = toolpath.raster.rows;
    if (r) {
      addView(r.yMm);
      addView(r.xStartMm);
      addView(r.xEndMm);
      addView(r.cumSecStart);
      addView(r.cumSecEnd);
      addView(r.gridRow);
      addView(r.lineStart);
      addView(r.lineEnd);
      addView(r.reverse);
    }
  }
  if (toolpath?.packed) {
    const p = toolpath.packed;
    addView(p.endpoints);
    addView(p.cumSec);
    addView(p.cumLen);
    addView(p.lineNum);
    addView(p.feedRate);
    addView(p.powerU8);
    addView(p.flagsU8);
  }
  return Array.from(seen);
}

self.onmessage = (event) => {
  const { seq, gcodeText, options } = event.data || {};
  try {
    const toolpath = parseGcodeCompact(gcodeText, options);
    const transfer = collectTransferables(toolpath);
    self.postMessage({ seq, ok: true, toolpath }, transfer);
  } catch (err) {
    self.postMessage({
      seq,
      ok: false,
      error: err instanceof Error ? err.message : String(err),
    });
  }
};

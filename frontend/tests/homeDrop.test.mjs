import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createHookHost } from "./_hookHost.mjs";
import { ssrLoadModule } from "./_viteSsr.mjs";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

const { classifyDragItem } = await ssrLoadModule("/src/engrave/makeFileRouter.js");
const {
  decideDroppedFiles,
  isFileDragEvent,
  isInsideExcalidrawTarget,
  resolveDropPrompt,
} = await ssrLoadModule("/src/app/homeDropState.js");
const { useShellSheets } = await ssrLoadModule("/src/app/useShellSheets.js");

test("tauri.conf.json 显式禁用 Tauri 原生拖放拦截，确保桌面主窗口能收到网页拖放", () => {
  const conf = JSON.parse(
    fs.readFileSync(path.join(REPO_ROOT, "apps/desktop/src-tauri/tauri.conf.json"), "utf8"),
  );
  const mainWin = conf?.app?.windows?.find((w) => w.label === "main");
  assert.ok(mainWin, "tauri.conf.json 应包含 main 窗口");
  assert.equal(mainWin.dragDropEnabled, false, "main 窗口必须设 dragDropEnabled: false");
});

test("isFileDragEvent 只认文件拖放，忽略文字或页面元素拖放", () => {
  assert.equal(isFileDragEvent(null), false);
  assert.equal(isFileDragEvent({ types: ["text/plain", "text/html"] }), false);
  assert.equal(isFileDragEvent({ types: ["Files"] }), true);
  assert.equal(isFileDragEvent({ types: [], items: [{ kind: "string", type: "text/plain" }] }), false);
  assert.equal(isFileDragEvent({ types: [], items: [{ kind: "file", type: "image/png" }] }), true);
  assert.equal(isFileDragEvent({ types: [], files: [{ name: "a.png" }] }), true);
});

test("classifyDragItem 与 resolveDropPrompt：明确类型给具体提示，拿不到类型时用通用说法不猜", () => {
  assert.equal(classifyDragItem({ items: [{ kind: "file", type: "image/jpeg" }] }), "image");
  assert.equal(classifyDragItem({ items: [{ kind: "file", type: "image/svg+xml" }] }), "svg");
  assert.equal(classifyDragItem({ items: [{ kind: "file", type: "application/dxf" }] }), "dxf");
  assert.equal(classifyDragItem({ items: [{ kind: "file", type: "" }] }), "unknown");
  assert.equal(classifyDragItem({ items: [{ kind: "file", type: "text/plain" }] }), "unknown");
  assert.equal(classifyDragItem({ items: [{ kind: "file", type: "application/octet-stream" }] }), "unknown");
  assert.equal(
    classifyDragItem({
      items: [
        { kind: "file", type: "image/png" },
        { kind: "file", type: "image/jpeg" },
      ],
    }),
    "multiple",
  );
  assert.equal(classifyDragItem({ files: [{ name: "plate.gcode", type: "" }] }), "gcode");
  assert.equal(classifyDragItem({ files: [{ name: "doc.docx", type: "" }] }), "unsupported");

  assert.equal(resolveDropPrompt("image").title, "松手，刻这张照片");
  assert.equal(resolveDropPrompt("svg").title, "松手，放到画板里");
  assert.equal(resolveDropPrompt("dxf").title, "松手，放到画板里");
  assert.equal(resolveDropPrompt("gcode").title, "松手，打开这个 G 码");
  assert.equal(resolveDropPrompt("multiple").title, "一次请只放一个文件");
  assert.equal(resolveDropPrompt("unsupported").title, "这种文件打不开");
  assert.equal(resolveDropPrompt("unknown").title, "松手就打开");
  assert.match(resolveDropPrompt("unknown").subtitle, /不会开始刻/);
});

test("decideDroppedFiles 复用 makeFileRouter 分类：照片/SVG/DXF/G 码/不支持/多文件准确分流", () => {
  const img = { name: "cat.jpg", type: "image/jpeg", size: 1024 };
  const svg = { name: "flower.svg", type: "image/svg+xml", size: 512 };
  const dxf = { name: "part.dxf", type: "", size: 512 };
  const gc = { name: "sign.gcode", type: "", size: 256 };
  const nc = { name: "sign.NC", type: "", size: 256 };
  const bad = { name: "manual.docx", type: "", size: 128 };

  assert.deepEqual(decideDroppedFiles([]), { action: "ignore" });
  assert.deepEqual(decideDroppedFiles([img]), {
    action: "make",
    kind: "image",
    tool: "image",
    mode: "image",
    file: img,
  });
  assert.deepEqual(decideDroppedFiles([gc]), {
    action: "make",
    kind: "gcode",
    tool: "file",
    mode: "file",
    file: gc,
  });
  assert.deepEqual(decideDroppedFiles([nc]), {
    action: "make",
    kind: "gcode",
    tool: "file",
    mode: "file",
    file: nc,
  });
  assert.deepEqual(decideDroppedFiles([svg]), { action: "vector", kind: "svg", file: svg });
  assert.deepEqual(decideDroppedFiles([dxf]), { action: "vector", kind: "dxf", file: dxf });

  const multi = decideDroppedFiles([img, svg]);
  assert.equal(multi.action, "reject");
  assert.equal(multi.reason, "multiple");
  assert.match(multi.message, /一次/);

  const unsup = decideDroppedFiles([bad]);
  assert.equal(unsup.action, "reject");
  assert.equal(unsup.reason, "unsupported");
  assert.match(unsup.message, /manual\.docx/);
  assert.match(unsup.message, /SVG/);
  assert.match(unsup.message, /DXF/);
  assert.match(unsup.message, /G 码/);
});

test("isInsideExcalidrawTarget 识别画板内部节点以保留 Excalidraw 自带拖放", () => {
  assert.equal(isInsideExcalidrawTarget(null), false);
  assert.equal(isInsideExcalidrawTarget({ closest: (sel) => (sel === ".excalidraw" ? {} : null) }), true);
  assert.equal(isInsideExcalidrawTarget({ closest: () => null }), false);
});

test("useShellSheets.openMakeWithFile 按两路约定生成递增 seq 的 incomingFile，关闭或普通打开时清空", async () => {
  const origWin = globalThis.window;
  globalThis.window = { addEventListener() {}, removeEventListener() {} };
  try {
    const host = createHookHost(() =>
      useShellSheets({
        engraveRef: { current: { draft: {}, preview: {}, send: {} } },
        activeJobsRef: { current: [] },
        recentWorksRef: { current: [] },
        navigateRef: { current: () => {} },
        cancelStartupProbeRef: { current: () => {} },
        activateMaterials: () => {},
      }),
    );
    host.render({});
    assert.equal(host.current().incomingFile, null);
    assert.equal(host.current().makeSheet.open, false);

    const imgFile = { name: "lake.jpg", type: "image/jpeg" };
    host.current().openMakeWithFile(imgFile, "image");
    await Promise.resolve();
    assert.deepEqual(host.current().makeSheet, { open: true, tool: "image" });
    assert.deepEqual(host.current().incomingFile, { seq: 1, file: imgFile, mode: "image" });

    const gcodeFile = { name: "tag.gcode", type: "" };
    host.current().openMakeWithFile(gcodeFile, "file");
    await Promise.resolve();
    assert.deepEqual(host.current().makeSheet, { open: true, tool: "file" });
    assert.deepEqual(host.current().incomingFile, { seq: 2, file: gcodeFile, mode: "file" });

    host.current().closeMakeSheet();
    await Promise.resolve();
    assert.equal(host.current().makeSheet.open, false);
    assert.equal(host.current().incomingFile, null);

    host.current().openMake("text", null);
    await Promise.resolve();
    assert.deepEqual(host.current().makeSheet, { open: true, tool: "text" });
    assert.equal(host.current().incomingFile, null);

    host.unmount();
  } finally {
    globalThis.window = origWin;
  }
});

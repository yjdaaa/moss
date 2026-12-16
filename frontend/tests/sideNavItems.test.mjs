// 左侧主导航可见项（2026-12-16 Phase 1：摄像头支持本机 USB 实时预览，桌面端全链路与本机安全浏览器均可见）。
import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const frontendRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("摄像头导航在桌面端全链路及本机安全浏览器可见，手机/不支持环境隐藏", async () => {
  const server = await createServer({
    root: frontendRoot,
    configFile: false,
    appType: "custom",
    logLevel: "silent",
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, hmr: false, watch: null },
  });
  try {
    const { visibleNavItems } = await server.ssrLoadModule("/src/components/SideNav.jsx");
    const labels = (...args) => visibleNavItems(...args).map((item) => item.label);
    const paths = (...args) => visibleNavItems(...args).map((item) => item.path);
    assert.deepEqual(
      labels(false),
      ["雕刻工作台", "创作画板", "材料实验室", "数字孪生", "AI 中心"],
      "远程/不支持摄像头的网页端没有语音中心与摄像头，但显示 AI 中心",
    );
    assert.deepEqual(
      labels(false, null, true),
      ["雕刻工作台", "创作画板", "材料实验室", "数字孪生", "AI 中心", "摄像头"],
      "本机安全浏览器支持 USB 摄像头时显示摄像头，但不显示语音中心",
    );
    assert.deepEqual(
      labels(true, "builtin"),
      ["雕刻工作台", "创作画板", "材料实验室", "数字孪生", "AI 中心", "摄像头", "语音中心"],
    );
    assert.deepEqual(
      labels(true, "official"),
      ["雕刻工作台", "创作画板", "材料实验室", "数字孪生", "AI 中心", "摄像头", "语音中心"],
      "官方小智链路下摄像头页仍可用于本机 USB 实时预览",
    );
    assert.deepEqual(
      labels(true, null),
      ["雕刻工作台", "创作画板", "材料实验室", "数字孪生", "AI 中心", "摄像头", "语音中心"],
      "桌面端语音模式尚未读到时也直接显示摄像头",
    );
    assert.ok(paths(false).includes("/ai"), "非桌面端导航包含 /ai");
    assert.ok(paths(true, "builtin").includes("/ai"), "桌面内置链路导航包含 /ai");
    assert.ok(paths(true, "official").includes("/camera"), "桌面官方链路导航包含 /camera");
    assert.ok(paths(true, null).includes("/camera"), "桌面链路未读到时导航也包含 /camera");
  } finally {
    await server.close();
  }
});

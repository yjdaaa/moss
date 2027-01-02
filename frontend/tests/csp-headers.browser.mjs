// 真实生产构建产物 + 真实 laser-api HTTP 响应头（CSP + X-Content-Type-Options: nosniff）浏览器回归测试。
// 覆盖：首页、画板（含 Excalidraw 离线字体、SVG 导入、PNG 与场景 JSON 导出）、数字孪生 3D（WebGL + Worker）、
// 摄像头页（blob: 图片）、语音页（data:audio/wav 试听）、设置页，以及非回环主机（模拟局域网手机）访问。
// 断言零 CSP 违规、零内联脚本、零外部字体请求、零页面异常与零控制台错误。
// Run: node tests/csp-headers.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { build as viteBuild } from "vite";
import { FRONTEND_ROOT, openTestEnv } from "./_harness.mjs";

const REPO_ROOT = path.resolve(FRONTEND_ROOT, "..");
const HTTP_RS_PATH = path.join(REPO_ROOT, "crates", "laser-api", "src", "http.rs");
const DIST_DIR = path.join(FRONTEND_ROOT, "dist");

/** 从 crates/laser-api/src/http.rs 读取真实 UI_CONTENT_SECURITY_POLICY，避免测试与后端漂移。 */
function loadBackendCsp() {
  const src = fs.readFileSync(HTTP_RS_PATH, "utf8");
  const match = /pub const UI_CONTENT_SECURITY_POLICY:\s*&str\s*=\s*concat!\(([\s\S]*?)\);/.exec(src);
  assert.ok(match, "未能从 crates/laser-api/src/http.rs 解析 UI_CONTENT_SECURITY_POLICY");
  const parts = Array.from(match[1].matchAll(/"([^"]*)"/g), (m) => m[1]);
  assert.ok(parts.length > 0, "UI_CONTENT_SECURITY_POLICY 不能为空");
  return parts.join("");
}

/** 与 crates/laser-api/src/files.rs::embedded_content_type 一致的 MIME 映射。 */
const MIME_BY_EXT = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".webp": "image/webp",
  ".gif": "image/gif",
  ".bmp": "image/bmp",
  ".ico": "image/x-icon",
  ".svg": "image/svg+xml",
  ".wasm": "application/wasm",
};

const TINY_PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
  "base64",
);
// 极短有效 PCM WAV（44 字节头 + 4 字节静音样本），用于验证 media-src 对 data:audio/wav 的放行
const TINY_WAV_DATA_URL = "data:audio/wav;base64,UklGRigAAABXQVZFZm10IBIAAAABAAEARKwAAIhYAQACABAAAABkYXRhAgAAAAEA";

function buildMockApiResponse(pathname) {
  switch (pathname) {
    case "/api/system/info":
      return {
        version: "0.7.2",
        actual_port: 9666,
        web_host: "127.0.0.1",
        mcp: { configured: false, connected: false, tools_count: 8, recent_events: [], endpoints: [] },
        voice: { mode: "builtin", device_sessions: 0, phase: "idle", level: 0 },
        can_edit_operator_settings: true,
        can_write_reference_data: true,
        can_acknowledge_stop: true,
        machine_profiles: { targets: {} },
      };
    case "/api/ui/material-options":
      return { materials: [{ name: "椴木", thicknesses: [3] }] };
    case "/api/ui/material-recommendation":
      return {
        material: "椴木",
        thickness_mm: 3,
        matched_thickness_mm: 3,
        match: "exact",
        laser_mode: "engrave",
        laser_max_power: 400,
        feed_rate: 1800,
        passes: 1,
        pixel_size_mm: 0.1,
      };
    case "/api/jobs/stop-targets":
      return { jobs: [], air_assist_manual_off_required: false, manual_air_off_alerts: [], can_acknowledge_stop: true };
    case "/api/machines":
      return { machines: [] };
    case "/v1/approvals":
      return { approvals: [] };
    case "/api/workflow":
      return { workflows: [], total: 0 };
    case "/api/draw/state":
      return {};
    case "/api/draw/preview":
      return {
        workflow_id: "wf-csp-1",
        status: "preview_ready",
        next_actions: ["confirm_send"],
        artifacts: {
          mode: "vector",
          width_mm: 20,
          height_mm: 20,
          frame_mm: { min_x: 0, max_x: 20, min_y: 0, max_y: 20 },
          actual_params: { laser_max_power: 400, power_scale: 1000, feed_rate: 1800, passes: 1 },
        },
        web: { image_preview_url: "/preview?path=a.png", gcode_preview_url: "/preview?path=b.png" },
      };
    case "/api/camera/mjpeg/settings":
      return { configured: false, enabled: false, url: "" };
    case "/api/ai/readiness":
    case "/api/draw/ai-settings":
      return { can_edit: true, draw_text: { ready: false, binding_mode: "unbound" }, draw_image: { ready: false, binding_mode: "unbound" } };
    case "/api/ui/runtime-config":
      return {
        connection: {
          default_mode: "network",
          preferred_modes: ["network", "serial"],
          serial: { default_port: "", baudrate: 115200 },
          network: { default_host: "", telnet_port: 23 },
        },
        upload: { gcode_suffixes: [".gcode", ".nc"] },
      };
    case "/api/ui/serial-ports":
      return { ports: [] };
    case "/api/system/lan-info":
      return {
        lan_access_saved: false,
        lan_access_active: false,
        web_host: "127.0.0.1",
        port: 9666,
        addresses: [],
        restart_required: false,
        static_pin_set: false,
        paired_devices_count: 0,
      };
    case "/v1/capabilities":
      return { command_execution: false, strict_mode: false };
    default:
      return {};
  }
}

function resolveBuiltDistCheck(distDir) {
  const prebuiltIndex = path.join(distDir, "index.html");
  if (!fs.existsSync(prebuiltIndex)) return false;
  const html = fs.readFileSync(prebuiltIndex, "utf8");
  const xiaolaiDir = path.join(distDir, "assets", "excalidraw-fonts", "fonts", "Xiaolai");
  const libDir = path.join(distDir, "assets", "excalidraw-fonts", "fonts", "Liberation");
  return html.includes("/assets/theme-boot.js") && fs.existsSync(xiaolaiDir) && !fs.existsSync(libDir);
}

async function resolveBuiltDist() {
  if (resolveBuiltDistCheck(DIST_DIR)) {
    return { dir: DIST_DIR, cleanup: () => {} };
  }
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "moss-csp-dist-"));
  await viteBuild({
    root: FRONTEND_ROOT,
    build: { outDir: tmpDir, emptyOutDir: true },
    logLevel: "error",
  });
  return {
    dir: tmpDir,
    cleanup: () => fs.rmSync(tmpDir, { recursive: true, force: true }),
  };
}

function assertBuiltArtifactsClean(distDir) {
  const indexHtml = fs.readFileSync(path.join(distDir, "index.html"), "utf8");
  const scriptTags = Array.from(indexHtml.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi));
  assert.ok(scriptTags.length >= 2, "构建后的 index.html 应含 theme-boot 与主入口外部脚本");
  for (const [, attrs, body] of scriptTags) {
    assert.match(attrs, /\bsrc\s*=\s*["']\/assets\//i, `构建后的 index.html 脚本必须从 /assets/ 外链加载: <script${attrs}>`);
    assert.equal(body.trim(), "", "构建后的 index.html 禁止内联脚本体");
  }
  const assetsDir = path.join(distDir, "assets");
  for (const entry of fs.readdirSync(assetsDir)) {
    if (!entry.endsWith(".js")) continue;
    const text = fs.readFileSync(path.join(assetsDir, entry), "utf8");
    assert.ok(!text.includes("https://esm.sh/"), `生产构建产物 ${entry} 不得残留 esm.sh 外链字体地址`);
  }
  const xiaolaiDir = path.join(assetsDir, "excalidraw-fonts", "fonts", "Xiaolai");
  const xiaolaiShards = fs.readdirSync(xiaolaiDir).filter((f) => f.endsWith(".woff2"));
  assert.ok(xiaolaiShards.length >= 200, `Xiaolai 全量分片应随构建输出，当前仅 ${xiaolaiShards.length} 个`);
  assert.equal(
    fs.existsSync(path.join(assetsDir, "excalidraw-fonts", "fonts", "Liberation")),
    false,
    "serverSide 专用 GPLv2 Liberation v1.05 字体不得打进主仓构建产物",
  );
  assert.equal(
    fs.existsSync(path.join(assetsDir, "excalidraw-fonts", "OFL.txt")),
    true,
    "SIL OFL 1.1 完整许可文本 OFL.txt 必须随自托管字体一并输出",
  );
}

function startProdCspServer(distDir, csp) {
  const servedAssets = new Set();
  const server = new http.Server((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const pathname = url.pathname;
    if (pathname === "/v1/events") {
      res.writeHead(200, { "Content-Type": "text/event-stream; charset=utf-8", "Cache-Control": "no-cache" });
      res.end("event: ready\ndata: {}\n\n");
      return;
    }
    if (pathname.startsWith("/api/") || pathname.startsWith("/v1/")) {
      res.writeHead(200, {
        "Content-Type": "application/json; charset=utf-8",
        "Cache-Control": "no-store",
        "X-Content-Type-Options": "nosniff",
      });
      res.end(JSON.stringify({ success: true, result: buildMockApiResponse(pathname) }));
      return;
    }
    if (pathname === "/preview") {
      res.writeHead(200, {
        "Content-Type": "image/png",
        "Cache-Control": "no-store",
        "X-Content-Type-Options": "nosniff",
      });
      res.end(TINY_PNG);
      return;
    }
    const isAsset = pathname.startsWith("/assets/") || pathname.startsWith("/vendor/") || pathname.startsWith("/fonts/")
      || pathname === "/theme-boot.js" || pathname === "/favicon.ico";
    let filePath = isAsset ? path.join(distDir, pathname.slice(1)) : path.join(distDir, "index.html");
    if (!filePath.startsWith(distDir) || !fs.existsSync(filePath) || fs.statSync(filePath).isDirectory()) {
      if (isAsset) {
        res.writeHead(404, { "Content-Type": "application/json; charset=utf-8", "Cache-Control": "no-store" });
        res.end(JSON.stringify({ success: false, result: "未找到路径" }));
        return;
      }
      filePath = path.join(distDir, "index.html");
    }
    const ext = path.extname(filePath).toLowerCase();
    const contentType = MIME_BY_EXT[ext] || "application/octet-stream";
    const headers = {
      "Content-Type": contentType,
      "Cache-Control": "no-store",
      "X-Content-Type-Options": "nosniff",
    };
    if (contentType.startsWith("text/html")) {
      headers["Content-Security-Policy"] = csp;
    } else {
      servedAssets.add(pathname);
    }
    res.writeHead(200, headers);
    res.end(fs.readFileSync(filePath));
  });
  return { server, servedAssets };
}

const csp = loadBackendCsp();
const { dir: builtDistDir, cleanup: cleanupDist } = await resolveBuiltDist();
assertBuiltArtifactsClean(builtDistDir);

const { server, servedAssets } = startProdCspServer(builtDistDir, csp);
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const { port } = server.address();
const base = `http://127.0.0.1:${port}`;

const env = await openTestEnv({
  viteUrl: `${base}/`,
  launchOptions: { args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] },
});

try {
  const context = await env.newContext({
    viewport: { width: 1366, height: 900 },
    locale: "zh-CN",
    reducedMotion: "reduce",
  });
  const cspViolations = [];
  const consoleErrors = [];
  const pageErrors = [];
  const badResponses = [];
  const externalRequests = [];

  await context.addInitScript(() => {
    window.__cspViolations = [];
    window.addEventListener("securitypolicyviolation", (event) => {
      window.__cspViolations.push({
        directive: event.violatedDirective,
        effective: event.effectiveDirective,
        blockedURI: event.blockedURI,
        sourceFile: event.sourceFile,
      });
    });
    window.__savedExports = [];
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          if (cmd === "get_desktop_session") return "a".repeat(64);
          if (cmd === "get_backend_origin") return location.origin;
          if (cmd === "save_export_file") {
            const arr = Array.isArray(args?.bytes) ? args.bytes : [];
            window.__savedExports.push({ filename: args?.filename, bytes: arr.length });
            window.__lastExportBytes = arr;
            return `/tmp/${args?.filename || "export.bin"}`;
          }
          return null;
        },
      },
      event: { listen: async () => () => {} },
    };
  });

  const page = await context.newPage();
  page.setDefaultTimeout(15_000);
  await page.route("**/*", async (route) => {
    const reqUrl = route.request().url();
    if (
      reqUrl.startsWith(base)
      || reqUrl.startsWith(`http://localhost:${port}`)
      || reqUrl.startsWith("data:")
      || reqUrl.startsWith("blob:")
    ) {
      await route.continue();
      return;
    }
    externalRequests.push(reqUrl);
    await route.abort();
  });
  page.on("console", (msg) => {
    if (msg.type() !== "error") return;
    const text = msg.text();
    // 新版 Chromium 对 Excalidraw 0.18 自身注册的 window unload 监听器会发出非 CSP 权限策略提示，与 CSP 无关
    if (text.includes("Permissions policy violation: unload")) return;
    consoleErrors.push(text);
  });
  page.on("pageerror", (err) => pageErrors.push(err.message));
  page.on("response", (res) => {
    if (res.status() >= 400) badResponses.push(`${res.status()} ${res.url()}`);
  });

  const flushViolations = async (tag) => {
    const list = await page.evaluate(() => window.__cspViolations.splice(0));
    for (const item of list) cspViolations.push({ tag, ...item });
  };

  // 1. 首页：验证真实 HTML CSP 与 nosniff 响应头、首帧主题脚本与字体正常加载
  const homeResp = await page.goto(`${base}/`, { waitUntil: "domcontentloaded" });
  assert.equal(homeResp.headers()["content-security-policy"], csp, "首页 HTML 必须携带后端 CSP 头");
  assert.equal(homeResp.headers()["x-content-type-options"], "nosniff", "首页响应必须带 nosniff");
  await page.locator("#root > *").first().waitFor();
  const bootedTheme = await page.evaluate(() => document.documentElement.dataset.theme);
  assert.ok(bootedTheme === "light" || bootedTheme === "dark", `首帧外部脚本 theme-boot.js 应正常执行，当前 theme=${bootedTheme}`);
  assert.ok(servedAssets.has("/assets/theme-boot.js"), "theme-boot.js 应作为静态资源返回");
  await page.waitForTimeout(300);
  await flushViolations("home");

  // 2. 画板：文字（Excalidraw 自托管拉丁与中文手写 Xiaolai 字体）、SVG 导入、PNG 导出与场景 JSON 导出
  const drawResp = await page.goto(`${base}/draw`, { waitUntil: "domcontentloaded" });
  assert.equal(drawResp.headers()["content-security-policy"], csp);
  await page.locator(".excalidraw canvas.interactive").waitFor();
  await page.click("#draw-tool-shape");
  await page.click("#draw-tool-star");
  await page.click("#draw-tool-text");
  const canvasBox = await page.locator(".excalidraw canvas.interactive").boundingBox();
  await page.mouse.click(canvasBox.x + canvasBox.width / 2, canvasBox.y + canvasBox.height / 2);
  await page.keyboard.type("MOSS 激光雕刻测试 123");
  await page.keyboard.press("Escape");
  // 等浏览器实际加载中文手写回退字体 Xiaolai 分片（document.fonts 与网络请求双重核对）
  await page.waitForFunction(() => (
    Array.from(document.fonts).some((f) => f.family.includes("Xiaolai") && f.status === "loaded")
  ), undefined, { timeout: 10_000 });
  const loadedXiaolaiFaces = await page.evaluate(() => (
    Array.from(document.fonts)
      .filter((f) => f.family.includes("Xiaolai") && f.status === "loaded")
      .map((f) => f.unicodeRange)
  ));
  assert.ok(loadedXiaolaiFaces.length >= 1, "document.fonts 必须实际加载至少一个 Xiaolai 中文分片");
  assert.ok(
    [...servedAssets].some((p) => p.startsWith("/assets/excalidraw-fonts/fonts/Xiaolai/Xiaolai-Regular-")),
    `网络记录必须实际从本机加载 Xiaolai woff2 分片: ${[...servedAssets].join(", ")}`,
  );

  await page.setInputFiles("#draw-import-svg-input", {
    name: "badge.svg",
    mimeType: "image/svg+xml",
    buffer: Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><rect width="20" height="20" fill="#000"/></svg>'),
  });
  await page.getByText("已导入 badge.svg", { exact: true }).waitFor();

  // 导出 PNG（走 exportToBlob + Excalidraw 字体渲染）并关掉完成提示框
  await page.click("#draw-more");
  await page.click("#draw-export-png");
  await page.locator('[data-testid="app-dialog"]').getByText(/导出完成/).waitFor();
  await page.click('[data-dialog-action="cancel"]');
  await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });

  // 导出场景 JSON
  await page.click("#draw-more");
  await page.click("#draw-save-scene");
  await page.locator('[data-testid="app-dialog"]').getByText(/导出完成/).waitFor();
  await page.click('[data-dialog-action="cancel"]');
  await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });

  const savedExports = await page.evaluate(() => window.__savedExports);
  assert.equal(savedExports.length, 2, `画板应完成 PNG 与场景 JSON 两次导出: ${JSON.stringify(savedExports)}`);
  assert.equal(savedExports[0].filename, "excalidraw-laser-lab.png");
  assert.ok(savedExports[0].bytes > 100, `导出的 PNG 应有真实图像字节: ${savedExports[0].bytes}`);
  assert.equal(savedExports[1].filename, "excalidraw-laser-lab.excalidraw.json");
  assert.ok(
    [...servedAssets].some((p) => p.startsWith("/assets/excalidraw-fonts/fonts/Excalifont/")),
    `画板文字应从同源加载 Excalifont 离线字体: ${[...servedAssets].join(", ")}`,
  );
  await flushViolations("draw");

  // 2b. 固定中文字形导出比对：
  //     自托管 Xiaolai 导出 PNG === 改动前从 esm.sh 加载原版 Xiaolai 导出 PNG !== 屏蔽 Xiaolai 退回系统字体导出 PNG
  const fixedChineseScene = JSON.stringify({
    type: "excalidraw",
    version: 2,
    elements: [
      {
        id: "cn-glyph-check",
        type: "text",
        x: 100,
        y: 100,
        width: 240,
        height: 46,
        angle: 0,
        strokeColor: "#1e1e1e",
        backgroundColor: "transparent",
        fillStyle: "solid",
        strokeWidth: 2,
        strokeStyle: "solid",
        roughness: 0,
        opacity: 100,
        groupIds: [],
        frameId: null,
        index: "a0",
        roundness: null,
        seed: 42,
        version: 1,
        versionNonce: 42,
        isDeleted: false,
        boundElements: null,
        updated: 1,
        link: null,
        locked: false,
        text: "激光雕刻字形",
        fontSize: 36,
        fontFamily: 5,
        textAlign: "left",
        verticalAlign: "top",
        containerId: null,
        originalText: "激光雕刻字形",
        autoResize: true,
        lineHeight: 1.25,
      },
    ],
    appState: { viewBackgroundColor: "#ffffff" },
    files: {},
  });
  const upstreamFontsRoot = path.join(FRONTEND_ROOT, "node_modules", "@excalidraw", "excalidraw", "dist", "prod", "fonts");

  const exportChineseScenePng = async (mode) => {
    const subCtx = await env.newContext({
      viewport: { width: 1280, height: 800 },
      locale: "zh-CN",
      reducedMotion: "reduce",
    });
    const subExtReqs = [];
    const subViolations = [];
    await subCtx.addInitScript((m) => {
      window.__subViolations = [];
      window.addEventListener("securitypolicyviolation", (e) => {
        window.__subViolations.push({ directive: e.violatedDirective, blockedURI: e.blockedURI });
      });
      if (m === "online-xiaolai") {
        // 模拟改动前从 esm.sh 加载原版 Xiaolai 字体
        window.EXCALIDRAW_ASSET_PATH = "https://esm.sh/@excalidraw/excalidraw@0.18.1/dist/prod/";
      }
      window.__TAURI__ = {
        core: {
          invoke: async (cmd, args) => {
            if (cmd === "get_desktop_session") return "a".repeat(64);
            if (cmd === "get_backend_origin") return location.origin;
            if (cmd === "save_export_file") {
              window.__exportedPng = args?.bytes || [];
              return "/tmp/glyph-check.png";
            }
            return null;
          },
        },
        event: { listen: async () => () => {} },
      };
    }, mode);
    const subPage = await subCtx.newPage();
    subPage.setDefaultTimeout(15_000);
    await subPage.route("**/*", async (route) => {
      const reqUrl = route.request().url();
      if (mode === "online-xiaolai" && reqUrl.startsWith("https://esm.sh/@excalidraw/excalidraw@0.18.1/dist/prod/fonts/")) {
        const rel = reqUrl.slice("https://esm.sh/@excalidraw/excalidraw@0.18.1/dist/prod/fonts/".length);
        const abs = path.join(upstreamFontsRoot, rel);
        if (fs.existsSync(abs)) {
          await route.fulfill({
            status: 200,
            headers: { "Content-Type": "font/woff2", "Access-Control-Allow-Origin": "*" },
            body: fs.readFileSync(abs),
          });
          return;
        }
      }
      if (mode === "online-xiaolai" && reqUrl === `${base}/draw`) {
        // 模拟改动前无 CSP 限制，允许从 esm.sh 拉原版字体
        const resp = await route.fetch();
        const headers = { ...resp.headers() };
        delete headers["content-security-policy"];
        await route.fulfill({ response: resp, headers });
        return;
      }
      if (mode === "system-fallback" && reqUrl.includes("/fonts/Xiaolai/")) {
        await route.abort();
        return;
      }
      if (reqUrl.startsWith(base) || reqUrl.startsWith("data:") || reqUrl.startsWith("blob:")) {
        await route.continue();
        return;
      }
      subExtReqs.push(reqUrl);
      await route.abort();
    });
    try {
      await subPage.goto(`${base}/draw`, { waitUntil: "domcontentloaded" });
      await subPage.locator(".excalidraw canvas.interactive").waitFor();
      await subPage.setInputFiles("#draw-import-scene-input", {
        name: "cn-glyph.excalidraw.json",
        mimeType: "application/json",
        buffer: Buffer.from(fixedChineseScene, "utf8"),
      });
      await subPage.getByText(/已导入场景：cn-glyph\.excalidraw\.json/).waitFor();
      if (mode !== "system-fallback") {
        await subPage.waitForFunction(() => (
          Array.from(document.fonts).some((f) => f.family.includes("Xiaolai") && f.status === "loaded")
        ), undefined, { timeout: 10_000 });
      } else {
        await subPage.waitForTimeout(300);
      }
      await subPage.click("#draw-more");
      await subPage.click("#draw-export-png");
      await subPage.locator('[data-testid="app-dialog"]').getByText(/导出完成/).waitFor();
      const bytes = await subPage.evaluate(() => window.__exportedPng);
      const vs = await subPage.evaluate(() => window.__subViolations);
      subViolations.push(...vs);
      return { png: Buffer.from(bytes), extReqs: subExtReqs, violations: subViolations };
    } finally {
      await subCtx.close();
    }
  };

  const selfHostedGlyph = await exportChineseScenePng("self-hosted");
  const onlineXiaolaiGlyph = await exportChineseScenePng("online-xiaolai");
  const systemFallbackGlyph = await exportChineseScenePng("system-fallback");
  assert.deepEqual(selfHostedGlyph.extReqs, [], "自托管 Xiaolai 导出中文不得发外部请求");
  assert.deepEqual(selfHostedGlyph.violations, [], "自托管 Xiaolai 导出中文不得有 CSP 违规");
  assert.ok(selfHostedGlyph.png.length > 100);
  assert.ok(
    selfHostedGlyph.png.equals(onlineXiaolaiGlyph.png),
    "自托管 Xiaolai 导出中文 PNG 必须与改动前联网加载 Xiaolai 逐字节一致",
  );
  assert.ok(
    !selfHostedGlyph.png.equals(systemFallbackGlyph.png),
    "自托管 Xiaolai 导出中文 PNG 必须与回退系统字体结果不同（证明真实使用手写字形）",
  );

  // 3. 数字孪生 3D（WebGL + gcodeWorker 模块 Worker）
  await page.goto(`${base}/device/twin`, { waitUntil: "domcontentloaded" });
  await page.locator("[data-testid=twin-sheet] canvas").waitFor({ timeout: 30_000 });
  await page.waitForTimeout(500);
  await flushViolations("twin");

  // 4. 摄像头页 + blob: 图片帧加载
  await page.goto(`${base}/device/camera`, { waitUntil: "domcontentloaded" });
  await page.locator("#root > *").first().waitFor();
  const blobImgOk = await page.evaluate(async () => {
    const res = await fetch("/preview?path=a.png");
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    try {
      const img = new Image();
      img.src = url;
      await img.decode();
      return img.naturalWidth === 1 && img.naturalHeight === 1;
    } finally {
      URL.revokeObjectURL(url);
    }
  });
  assert.equal(blobImgOk, true, "摄像头/鉴权预览所需的 blob: 图片在 CSP 下必须可解码");
  await flushViolations("camera");

  // 5. 语音页 + data:audio/wav 试听加载
  await page.goto(`${base}/device/voice`, { waitUntil: "domcontentloaded" });
  await page.locator("#root > *").first().waitFor();
  const audioOk = await page.evaluate(async (wavUrl) => {
    const audio = document.createElement("audio");
    audio.src = wavUrl;
    document.body.appendChild(audio);
    try {
      await new Promise((resolve, reject) => {
        audio.onloadedmetadata = resolve;
        audio.onerror = () => reject(new Error("audio load failed"));
      });
      return true;
    } finally {
      audio.remove();
    }
  }, TINY_WAV_DATA_URL);
  assert.equal(audioOk, true, "语音试听所需的 data:audio/wav 在 CSP 下必须可加载");
  await flushViolations("voice");

  // 6. 设置页
  await page.goto(`${base}/settings`, { waitUntil: "domcontentloaded" });
  await page.locator("#root > *").first().waitFor();
  await page.waitForTimeout(300);
  await flushViolations("settings");

  // 7. 局域网手机同头访问（不同主机名 + 手机视口，验证 'self' 跟随当前访问源站正常工作）
  const phoneCtx = await env.newContext({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
    locale: "zh-CN",
    reducedMotion: "reduce",
  });
  await phoneCtx.addInitScript(() => {
    window.__cspViolations = [];
    window.addEventListener("securitypolicyviolation", (event) => {
      window.__cspViolations.push({ directive: event.violatedDirective, blockedURI: event.blockedURI });
    });
  });
  const phonePage = await phoneCtx.newPage();
  const phoneErrors = [];
  phonePage.on("pageerror", (err) => phoneErrors.push(err.message));
  phonePage.on("console", (msg) => {
    if (msg.type() === "error" && !msg.text().includes("Permissions policy violation: unload")) {
      phoneErrors.push(msg.text());
    }
  });
  const phoneResp = await phonePage.goto(`http://localhost:${port}/`, { waitUntil: "domcontentloaded" });
  assert.equal(phoneResp.headers()["content-security-policy"], csp);
  assert.equal(phoneResp.headers()["x-content-type-options"], "nosniff");
  await phonePage.locator("#root > *").first().waitFor();
  await phonePage.waitForTimeout(300);
  const phoneViolations = await phonePage.evaluate(() => window.__cspViolations);
  assert.deepEqual(phoneViolations, [], `局域网手机访问不得有 CSP 违规: ${JSON.stringify(phoneViolations)}`);
  assert.deepEqual(phoneErrors, [], `局域网手机访问不得有控制台/页面错误: ${JSON.stringify(phoneErrors)}`);

  assert.deepEqual(externalRequests, [], `真实构建产物在全部 6 页不得向外部域名发请求: ${externalRequests.join(", ")}`);
  assert.deepEqual(badResponses, [], `不得有 >=400 资源响应: ${badResponses.join(", ")}`);
  assert.deepEqual(cspViolations, [], `不得有 CSP 违规: ${JSON.stringify(cspViolations)}`);
  assert.deepEqual(pageErrors, [], `不得有未捕获页面错误: ${pageErrors.join("; ")}`);
  assert.deepEqual(consoleErrors, [], `不得有控制台错误: ${consoleErrors.join("; ")}`);
  console.log("csp-headers browser: OK");
} finally {
  await env.close();
  server.close();
  server.closeAllConnections?.();
  cleanupDist();
}

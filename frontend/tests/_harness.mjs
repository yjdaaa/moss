// 前端 Playwright 浏览器测试共用运行环境助手。
// 优先复用 scripts/test-frontend-browser.mjs 注入的共享 Vite dev server（MOSS_TEST_VITE_URL）
// 与共享 Playwright BrowserServer（MOSS_TEST_BROWSER_WS）；单独直接运行 `node tests/foo.browser.mjs` 时
// 自动回退到独立 Vite + 独立 Chromium，保证零额外配置即可照常运行。
import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createServer, preview } from "vite";

const require = createRequire(import.meta.url);

export const FRONTEND_ROOT = path.dirname(fileURLToPath(new URL("../package.json", import.meta.url)));
export const FIXTURE_SHELL_PATH = "/__moss_fixture.html";

const FIXTURE_SHELL_HTML = `<!doctype html>
<html>
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
  </head>
  <body>
    <div id="root"></div>
    <script type="module">
      import React from "react";
      import { createRoot } from "react-dom/client";
      import "/src/ui/index.css";
      if (typeof window.__MOSS_FIXTURE_MOUNT__ === "function") {
        await window.__MOSS_FIXTURE_MOUNT__({
          React,
          createRoot,
          rootEl: document.getElementById("root"),
        });
      }
    </script>
  </body>
</html>`;

async function loadChromium(env = process.env) {
  const pw = env.PLAYWRIGHT_MODULE
    ? await import(pathToFileURL(env.PLAYWRIGHT_MODULE).href)
    : require("playwright");
  return pw.chromium;
}

/** 规范化 Vite 服务根地址，确保以斜杠结尾（与 vite.resolvedUrls.local[0] 一致）。 */
function normalizeLocalUrl(raw) {
  const trimmed = String(raw).trim();
  if (!trimmed) return "";
  return trimmed.endsWith("/") ? trimmed : `${trimmed}/`;
}

/**
 * 共享只读单组件夹具壳中间件：
 * 拦截 GET /__moss_fixture.html，经 server.transformIndexHtml 注入 @react-refresh preamble 与正式入口同序的两份样式，
 * 不在服务端保存任何测试状态，支持多个浏览器测试并发加载与 page.reload()。
 */
export function createFixtureShellPlugin() {
  return {
    name: "moss-shared-fixture-shell",
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const urlPath = (req.url || "").split("?")[0];
        if (urlPath !== FIXTURE_SHELL_PATH) {
          next();
          return;
        }
        try {
          const html = await server.transformIndexHtml(FIXTURE_SHELL_PATH, FIXTURE_SHELL_HTML);
          res.statusCode = 200;
          res.setHeader("Content-Type", "text/html; charset=utf-8");
          res.end(html);
        } catch (err) {
          next(err);
        }
      });
    },
  };
}

/** 等真实条件成立；超时就报错，`describe` 可以是函数，用来写清当时的现场。 */
export async function waitUntil(predicate, describe, timeoutMs = 5_000) {
  const deadline = Date.now() + timeoutMs;
  while (!(await predicate())) {
    if (Date.now() > deadline) {
      throw new Error(`${timeoutMs / 1000} 秒内没有等到：${typeof describe === "function" ? await describe() : describe}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

/**
 * 记下页面还没收到回应的接口请求，返回 `settled()`：等在途请求全部落定、并连续 150 ms 没有新请求。
 * “不得再发请求”这类断言先等它，再取基线，前一步晚到的请求就不会算到后一步头上。要在打开页面前调用。
 */
export function trackApiRequests(page) {
  const pending = new Set();
  let quietSince = Date.now();
  const done = (request) => {
    if (pending.delete(request)) quietSince = Date.now();
  };
  // 整页跳转会丢弃旧页面的在途请求，被拦截的那些不一定再报结束；页内切换地址不算
  let navigating = false;
  page.on("framenavigated", (frame) => {
    if (!navigating || frame !== page.mainFrame()) return;
    navigating = false;
    pending.clear();
    quietSince = Date.now();
  });
  page.on("request", (request) => {
    if (request.isNavigationRequest() && request.frame() === page.mainFrame()) navigating = true;
    if (!/^\/(api|v1)\//.test(new URL(request.url()).pathname)) return;
    pending.add(request);
    quietSince = Date.now();
  });
  page.on("requestfinished", done);
  page.on("requestfailed", done);
  return () => {
    quietSince = Date.now();
    return waitUntil(
      () => pending.size === 0 && Date.now() - quietSince >= 150,
      () => `在途请求落定，还剩 ${[...pending].map((r) => `${r.method()} ${new URL(r.url()).pathname}`).join("；") || "0 个（一直有新请求）"}`,
      10_000,
    );
  };
}

/** 解析本机 Playwright 浏览器通道：显式环境变量优先，其次按平台回退本机可用浏览器。 */
export function resolveLocalPlaywrightChannel(chromium, env = process.env, platform = process.platform) {
  if (env.PLAYWRIGHT_CHANNEL) return env.PLAYWRIGHT_CHANNEL;
  if (platform === "win32") return "msedge";
  if (platform === "darwin") {
    let bundledOk = false;
    try {
      bundledOk = existsSync(chromium.executablePath());
    } catch {
      bundledOk = false;
    }
    if (!bundledOk && existsSync("/Applications/Google Chrome.app")) {
      return "chrome";
    }
  }
  return undefined;
}

/**
 * 在指定 page 上注册单组件夹具挂载回调（经 addInitScript 注入，自动兼容首次加载与 page.reload()）。
 * 回调在浏览器端执行，接收 `{ React, createRoot, rootEl }` 与可选可序列化参数 `arg`。
 */
export async function registerFixtureMount(page, mountFn, arg = undefined) {
  if (typeof mountFn !== "function") {
    throw new TypeError("registerFixtureMount 需要传入挂载函数");
  }
  const payload = arg === undefined ? "undefined" : JSON.stringify(arg);
  await page.addInitScript(
    `window.__MOSS_FIXTURE_MOUNT__ = (env) => (${mountFn.toString()})(env, ${payload});`,
  );
}

/**
 * 打开隔离的浏览器测试环境：
 * - 有 MOSS_TEST_VITE_URL（且 viteMode === "dev"）时复用共享 Vite，关闭时不停止共享服务；
 * - 有 MOSS_TEST_BROWSER_WS 时通过 chromium.connect() 接入共享浏览器，关闭时仅销毁本测试创建的
 *   BrowserContext 并断开当前客户端连接，绝不终止共享 BrowserServer；
 * - 任一环境变量缺失时自动回退到独立启动 Vite / Chromium。
 */
export async function openTestEnv(options = {}) {
  const {
    root = FRONTEND_ROOT,
    viteMode = "dev",
    viteUrl = viteMode === "dev" ? process.env.MOSS_TEST_VITE_URL : "",
    launchOptions = {},
    viteOptions = {},
  } = options;
  const wantsNo3d = Array.isArray(launchOptions?.args) && launchOptions.args.includes("--disable-3d-apis");
  const defaultBrowserWs = wantsNo3d
    ? process.env.MOSS_TEST_BROWSER_NO3D_WS
    : process.env.MOSS_TEST_BROWSER_WS;
  const browserWs = options.browserWs !== undefined ? options.browserWs : defaultBrowserWs;

  let vite = null;
  let local = normalizeLocalUrl(viteUrl || "");
  const sharedVite = Boolean(local);

  if (!sharedVite) {
    if (viteMode === "preview") {
      vite = await preview({
        root,
        preview: { host: "127.0.0.1", port: 0, strictPort: false },
        logLevel: "error",
        ...viteOptions,
      });
    } else {
      const extraPlugins = Array.isArray(viteOptions.plugins) ? viteOptions.plugins : [];
      vite = await createServer({
        root,
        server: { host: "127.0.0.1", port: 0, strictPort: false },
        logLevel: "error",
        ...viteOptions,
        plugins: [createFixtureShellPlugin(), ...extraPlugins],
      });
      await vite.listen();
    }
    local = normalizeLocalUrl(vite.resolvedUrls?.local?.[0] || "");
    if (!local) {
      await vite.close().catch(() => {});
      throw new Error("Vite loopback server URL unavailable");
    }
  }

  let browser = null;
  const wsEndpoint = String(browserWs || "").trim();
  const sharedBrowser = Boolean(wsEndpoint);

  try {
    const chromium = await loadChromium(process.env);
    if (sharedBrowser) {
      browser = await chromium.connect(wsEndpoint);
    } else {
      const channel = resolveLocalPlaywrightChannel(chromium, process.env, process.platform);
      browser = await chromium.launch({
        headless: true,
        ...(channel ? { channel } : {}),
        ...launchOptions,
      });
    }
  } catch (err) {
    if (vite) await vite.close().catch(() => {});
    throw err;
  }

  const trackedContexts = new Set();
  const newContext = async (contextOptions = {}) => {
    const merged = { serviceWorkers: "block", ...contextOptions };
    const context = await browser.newContext(merged);
    trackedContexts.add(context);
    return context;
  };
  const newPage = async (contextOptions = {}) => {
    const context = await newContext(contextOptions);
    try {
      const page = await context.newPage();
      return { context, page };
    } catch (err) {
      await context.close().catch(() => {});
      trackedContexts.delete(context);
      throw err;
    }
  };

  let closed = false;
  const close = async () => {
    if (closed) return;
    closed = true;
    const contextsToClose = new Set(trackedContexts);
    if (browser) {
      for (const ctx of browser.contexts()) contextsToClose.add(ctx);
    }
    await Promise.allSettled([...contextsToClose].map((ctx) => ctx.close()));
    trackedContexts.clear();
    if (browser) {
      // 对 connect() 返回的客户端句柄，browser.close() 仅断开当前客户端连接，不会关闭共享 BrowserServer；
      // 对 launch() 返回的独立实例，browser.close() 会关闭该 Chromium 进程。
      await browser.close().catch(() => {});
    }
    if (vite) {
      await vite.close().catch(() => {});
    }
  };

  return {
    local,
    base: local.slice(0, -1),
    fixtureUrl: new URL(FIXTURE_SHELL_PATH.slice(1), local).href,
    browser,
    sharedVite,
    sharedBrowser,
    newContext,
    newPage,
    close,
  };
}

/**
 * 便捷入口：在 openTestEnv 基础上自动创建一个独立隔离的 BrowserContext 与 Page。
 * 返回 `{ local, base, fixtureUrl, browser, context, page, sharedVite, sharedBrowser, newContext, newPage, close }`。
 */
export async function openTestPage(options = {}) {
  const { viewport, serviceWorkers = "block", contextOptions = {}, ...envOptions } = options;
  const env = await openTestEnv(envOptions);
  try {
    const merged = {
      serviceWorkers,
      ...(viewport ? { viewport } : {}),
      ...contextOptions,
    };
    const context = await env.newContext(merged);
    const page = await context.newPage();
    return { ...env, context, page };
  } catch (err) {
    await env.close();
    throw err;
  }
}

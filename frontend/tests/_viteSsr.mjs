import { after } from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

export const FRONTEND_ROOT = fileURLToPath(new URL("..", import.meta.url));

let sharedPromise = null;

/** 获取当前测试进程内共享的轻量 Vite SSR 实例（禁 HMR/WS/文件监听/依赖扫描，消除 24678 端口冲突与 esbuild 竞态）。 */
export function getViteSsrServer() {
  if (!sharedPromise) {
    sharedPromise = createServer({
      root: FRONTEND_ROOT,
      configFile: false,
      appType: "custom",
      logLevel: "silent",
      optimizeDeps: { noDiscovery: true, entries: [] },
      server: { middlewareMode: true, ws: false, hmr: false, watch: null },
    });
  }
  return sharedPromise;
}

/** 复用进程内共享 Vite SSR 实例加载模块；仅在用例要求重新求值模块顶层状态时传 `{ fresh: true }`。 */
export async function ssrLoadModule(specifier, { fresh = false } = {}) {
  const server = await getViteSsrServer();
  if (fresh) {
    server.moduleGraph.invalidateAll();
  }
  return server.ssrLoadModule(specifier);
}

/** 关闭当前进程内共享的 Vite SSR 实例（默认由顶层 after 钩子在当前测试文件结束时统一关闭）。 */
export async function closeViteSsrServer() {
  const pending = sharedPromise;
  sharedPromise = null;
  if (!pending) return;
  const server = await pending;
  await server.close();
}

after(closeViteSsrServer);

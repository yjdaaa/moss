import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const pkg = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));
const frontendVersion = (process.env.MOSS_RELEASE_VERSION || "").trim() || pkg.version;

const EXCALIDRAW_LOCALE_STUB_ID = "\0moss-excalidraw-locale-stub";
const EXCALIDRAW_LOCALE_STUB = `
export const alerts = {}, buttons = {}, canvasError = {}, clearCanvasDialog = {}, colorPicker = {},
  colors = {}, confirmDialog = {}, encrypted = {}, errorDialog = {}, errorSplash = {}, errors = {},
  exportDialog = {}, headings = {}, helpDialog = {}, hints = {}, imageExportDialog = {}, labels = {},
  library = {}, mermaid = {}, overwriteConfirm = {}, publishDialog = {}, publishSuccessDialog = {},
  roomDialog = {}, stats = {}, toast = {}, toolBar = {}, welcomeScreen = {};
export default {};
`;

const EXCALIDRAW_MERMAID_STUB_ID = "\0moss-excalidraw-mermaid-stub";
const EXCALIDRAW_MERMAID_STUB = `
export async function parseMermaidToExcalidraw() {
  throw new Error("MOSS 激光画板未内置 Mermaid 流程图转换");
}
export default { parseMermaidToExcalidraw };
`;

// 画板固定使用中文（回退英文），且激光雕刻画板不使用 Mermaid 流程图/数学公式转换；
// 将约 60 个未用外语包及 @excalidraw/mermaid-to-excalidraw（连带 mermaid/cytoscape/katex）替换为轻量空模块。
function stubUnusedExcalidrawModules() {
  return {
    name: "moss-stub-unused-excalidraw-modules",
    enforce: "pre",
    resolveId(source, importer) {
      if (source === "@excalidraw/mermaid-to-excalidraw") {
        return EXCALIDRAW_MERMAID_STUB_ID;
      }
      if (
        importer &&
        importer.replace(/\\/g, "/").includes("/@excalidraw/excalidraw/dist/prod/") &&
        source.startsWith("./locales/")
      ) {
        const filename = source.slice("./locales/".length).split("?")[0];
        if (!/^(en-|zh-|percentages-)/.test(filename)) {
          return EXCALIDRAW_LOCALE_STUB_ID;
        }
      }
      return null;
    },
    load(id) {
      if (id === EXCALIDRAW_LOCALE_STUB_ID) {
        return EXCALIDRAW_LOCALE_STUB;
      }
      if (id === EXCALIDRAW_MERMAID_STUB_ID) {
        return EXCALIDRAW_MERMAID_STUB;
      }
      const normalized = id.replace(/\\/g, "/");
      if (normalized.includes("/@excalidraw/mermaid-to-excalidraw/")) {
        return EXCALIDRAW_MERMAID_STUB;
      }
      const marker = "/@excalidraw/excalidraw/dist/prod/locales/";
      const idx = normalized.indexOf(marker);
      if (idx === -1) return null;
      const filename = normalized.slice(idx + marker.length).split("?")[0];
      if (/^(en-|zh-|percentages-)/.test(filename)) return null;
      return EXCALIDRAW_LOCALE_STUB;
    },
  };
}

// 2026-11-07（n67）：独立的语音隐私安全窗口页面已取消，只剩主入口。
export default defineConfig({
  // 浏览器测试并发时每条执行线各用一份依赖预构建缓存（scripts/test-frontend-browser.mjs 设置），
  // 避免多个 Vite 同时改写 node_modules/.vite 导致页面取到已被删除的依赖分片；未设置时沿用默认目录。
  cacheDir: process.env.MOSS_VITE_CACHE_DIR || undefined,
  plugins: [react(), stubUnusedExcalidrawModules()],
  define: {
    __MOSS_FRONTEND_VERSION__: JSON.stringify(frontendVersion),
  },
  optimizeDeps: {
    entries: ["index.html"],
    exclude: ["@excalidraw/mermaid-to-excalidraw"],
  },
  server: {
    host: "127.0.0.1",
    port: 5177,
    strictPort: true,
  },
  build: {
    rollupOptions: {
      input: {
        main: resolve(process.cwd(), "index.html"),
      },
      output: {
        manualChunks(id) {
          if (id.includes("/node_modules/three/") || id.includes("\\node_modules\\three\\")) {
            return "vendor-three";
          }
          return undefined;
        },
      },
    },
  },
});

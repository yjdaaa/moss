import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";

const pkg = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));
const frontendVersion = (process.env.MOSS_RELEASE_VERSION || "").trim() || pkg.version;

// 仅自托管浏览器画板实际使用且许可为 SIL OFL 1.1 / MIT 的 7 套字体（含 Xiaolai 全部 209 个 unicode-range 分片）；
// 刻意排除 Excalidraw 自带的 LiberationSans-Regular.woff2（实查 SFNT 元数据为 2009 年 v1.05，属 GPLv2 + Font Exception，
// 且 Excalidraw 仅将其标为 serverSide: true，浏览器端并不使用）。
const EXCALIDRAW_LOCAL_FONT_FAMILIES = [
  "Cascadia",
  "ComicShanns",
  "Excalifont",
  "Lilita",
  "Nunito",
  "Virgil",
  "Xiaolai",
];
const EXCALIDRAW_FONTS_SRC_DIR = resolve(
  process.cwd(),
  "node_modules/@excalidraw/excalidraw/dist/prod/fonts",
);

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
// 将约 60 个未用外语包及 @excalidraw/mermaid-to-excalidraw（连带 mermaid/cytoscape/katex）替换为轻量空模块；
// 同时消除 Excalidraw 0.18 默认回退 https://esm.sh 拉字体的行为：将 SIL OFL 1.1 / MIT 的 7 套浏览器字体
// （含中文手写回退字体 Xiaolai 全部 woff2 分片）随 /assets/excalidraw-fonts/ 自托管；仅将浏览器不用的 serverSide 字体
// Liberation Sans（v1.05 GPLv2+FE）标为 local 且不随包分发，确保在严格 CSP（font-src 'self' data:）与离线环境下零外链、零报错；
// 并把 public 里的 theme-boot.js / favicon.ico / GeistMono-Variable.woff2 同发一份到 /assets/ 下，使局域网手机免鉴权直出。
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
    transform(code, id) {
      const normalized = id.replace(/\\/g, "/");
      if (!normalized.includes("/@excalidraw/excalidraw/dist/prod/") || !code.includes("ASSETS_FALLBACK_URL")) {
        return null;
      }
      let next = code;
      const fallbackUrlRe = /P\(([A-Za-z0-9_$]+),"ASSETS_FALLBACK_URL",`https:\/\/esm\.sh\/[\s\S]*?\/dist\/prod\/`\)/;
      if (!fallbackUrlRe.test(next)) {
        throw new Error("无法在 Excalidraw 产物中定位 ASSETS_FALLBACK_URL，请核对 @excalidraw/excalidraw 版本");
      }
      next = next.replace(fallbackUrlRe, 'P($1,"ASSETS_FALLBACK_URL","/assets/excalidraw-fonts/")');

      const createUrlsReturnRe = /return ([A-Za-z0-9_$]+)\.push\(new URL\(([A-Za-z0-9_$]+),([A-Za-z0-9_$]+)\.ASSETS_FALLBACK_URL\)\),\1\}/;
      if (!createUrlsReturnRe.test(next)) {
        throw new Error("无法在 Excalidraw 产物中定位 createUrls 回退逻辑，请核对 @excalidraw/excalidraw 版本");
      }
      next = next.replace(
        createUrlsReturnRe,
        'if(/^\\.?\\/?fonts\\/Liberation\\//.test($2))return[];if(!$1.length)$1.push(new URL($2,this.normalizeBaseUrl($3.ASSETS_FALLBACK_URL)));return $1}',
      );

      const liberationMetaRe = /(\[[A-Za-z0-9_$]+\["Liberation Sans"\]\]:\{metrics:\{[^}]+\}),(serverSide:!0\})/;
      if (!liberationMetaRe.test(next)) {
        throw new Error("无法在 Excalidraw 产物中定位 Liberation Sans 字体元数据，请核对 @excalidraw/excalidraw 版本");
      }
      next = next.replace(liberationMetaRe, "$1,local:!0,$2");
      return { code: next, map: null };
    },
    generateBundle() {
      for (const family of EXCALIDRAW_LOCAL_FONT_FAMILIES) {
        const familyDir = join(EXCALIDRAW_FONTS_SRC_DIR, family);
        if (!existsSync(familyDir)) continue;
        for (const entry of readdirSync(familyDir)) {
          if (!entry.endsWith(".woff2")) continue;
          this.emitFile({
            type: "asset",
            fileName: `assets/excalidraw-fonts/fonts/${family}/${entry}`,
            source: readFileSync(join(familyDir, entry)),
          });
        }
      }
      const publicDir = resolve(process.cwd(), "public");
      for (const [srcRel, dstRel] of [
        ["theme-boot.js", "assets/theme-boot.js"],
        ["favicon.ico", "assets/favicon.ico"],
        ["fonts/GeistMono-Variable.woff2", "assets/fonts/GeistMono-Variable.woff2"],
        ["fonts/OFL.txt", "assets/excalidraw-fonts/OFL.txt"],
      ]) {
        const abs = join(publicDir, srcRel);
        if (existsSync(abs)) {
          this.emitFile({ type: "asset", fileName: dstRel, source: readFileSync(abs) });
        }
      }
    },
  };
}

// 在生产构建后把 index.html 与 CSS 对 public 静态资源的引用切到 /assets/ 下，
// 使局域网手机在未配对与已配对状态下都能直接 200 获取首帧脚本、图标与字体。
function rewriteBuiltPublicAssetUrls() {
  return {
    name: "moss-rewrite-built-public-asset-urls",
    enforce: "post",
    transformIndexHtml(html, ctx) {
      if (!ctx?.bundle) return html;
      return html
        .replace('src="/theme-boot.js"', 'src="/assets/theme-boot.js"')
        .replace('href="/favicon.ico"', 'href="/assets/favicon.ico"');
    },
    generateBundle(_options, bundle) {
      for (const item of Object.values(bundle)) {
        if (item.type === "asset" && typeof item.source === "string" && item.fileName.endsWith(".css")) {
          item.source = item.source.replaceAll(
            "/fonts/GeistMono-Variable.woff2",
            "/assets/fonts/GeistMono-Variable.woff2",
          );
        }
      }
    },
  };
}

// 2026-11-07（n67）：独立的语音隐私安全窗口页面已取消，只剩主入口。
export default defineConfig({
  // 浏览器测试并发时每条执行线各用一份依赖预构建缓存（scripts/test-frontend-browser.mjs 设置），
  // 避免多个 Vite 同时改写 node_modules/.vite 导致页面取到已被删除的依赖分片；未设置时沿用默认目录。
  cacheDir: process.env.MOSS_VITE_CACHE_DIR || undefined,
  plugins: [react(), stubUnusedExcalidrawModules(), rewriteBuiltPublicAssetUrls()],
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

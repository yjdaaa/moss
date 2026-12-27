#!/usr/bin/env node
// 激光雕刻「刻出来的图形对不对」自动几何比对脚本（完全隔离：独立 moss-host + 真实浏览器独立参照物）。
// 用法：
//   node scripts/laser-bench/laser-geometry-bench.mjs
//   node scripts/laser-bench/laser-geometry-bench.mjs --case draw_rect_outline,svg_evenodd_holes
//   node scripts/laser-bench/laser-geometry-bench.mjs --svg path/to/file.svg --style fill --width 40
//   node scripts/laser-bench/laser-geometry-bench.mjs --out-dir /tmp/out --keep-runtime
//
// 退出码：0 全部通过（且有效用例 >= 1）；1 存在比对不通过或运行错误；3 没测（缺浏览器或 moss-host）；4 参数错。

import { existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  REPO_ROOT,
  defaultBenchRoot,
  defaultRedactOpts,
  formatRunId,
  mdCell,
  redactLaserText,
  redactLaserValue,
  registerSignalCleanup,
  resolveHostBinary,
  sha256Hex,
  startIsolatedHost,
} from "./bench-common.mjs";
import { GcodeParseError, parseGcodeGeometry } from "./gcode-geometry.mjs";
import {
  BUILTIN_GEOMETRY_CASES,
  buildAnalyticDrawOracle,
  buildAsymmetricTestImage,
  buildBlankPngDataUrl,
  computeSpecAutoOverscanMm,
  findFontForGeometryTest,
  getBuiltinCaseIds,
} from "./geometry-cases.mjs";
import {
  compareGeometry,
  exactEuclideanDistanceTransform,
  extractMaskBoundary,
  mmToGrid,
  renderDiffPng,
} from "./geometry-compare.mjs";

const FRONTEND_DIR = join(REPO_ROOT, "frontend");
const SVG_IMPORT_FILE = join(FRONTEND_DIR, "src", "shared", "engrave", "svgImport.js");
const VALID_STYLES = new Set(["canvas", "outline", "fill", "cut"]);
const DEFAULT_CONCURRENCY = 2;
const DEFAULT_WORK_AREA_W = 300;
const DEFAULT_WORK_AREA_H = 200;

function makeArgError(message) {
  const err = new Error(message);
  err.exitCode = 4;
  return err;
}

export function parseGeometryCliArgs(argv = process.argv.slice(2)) {
  const opts = {
    cases: [],
    svgFile: "",
    style: "",
    widthMm: null,
    selfCheck: false,
    outDir: "",
    keepRuntime: false,
    hostBin: "",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const raw = argv[i];
    const eq = raw.indexOf("=");
    const flag = eq >= 0 ? raw.slice(0, eq) : raw;
    const nextVal = () => {
      const val = eq >= 0 ? raw.slice(eq + 1) : argv[++i];
      if (!val || (eq < 0 && val.startsWith("--"))) throw makeArgError(`${flag} 缺少取值`);
      return val;
    };

    if (flag === "-h" || flag === "--help") {
      opts.help = true;
    } else if (flag === "--keep-runtime") {
      if (eq >= 0) throw makeArgError("--keep-runtime 不接受等号赋值");
      opts.keepRuntime = true;
    } else if (flag === "--self-check") {
      if (eq >= 0) throw makeArgError("--self-check 不接受等号赋值");
      opts.selfCheck = true;
    } else if (flag === "--case" || flag === "--scenario") {
      for (const part of nextVal().split(",").map((s) => s.trim()).filter(Boolean)) {
        if (!opts.cases.includes(part)) opts.cases.push(part);
      }
    } else if (flag === "--svg") {
      opts.svgFile = nextVal();
    } else if (flag === "--style") {
      const style = nextVal().trim().toLowerCase();
      if (!VALID_STYLES.has(style)) {
        throw makeArgError(`--style 仅支持 canvas / outline / fill / cut（收到：${style}）`);
      }
      opts.style = style;
    } else if (flag === "--width") {
      const n = Number(nextVal());
      if (!Number.isFinite(n) || n <= 0 || n > 2000) {
        throw makeArgError("--width 必须是 (0, 2000] 范围内的正数（单位 mm）");
      }
      opts.widthMm = n;
    } else if (flag === "--out-dir") {
      opts.outDir = resolve(nextVal());
    } else if (flag === "--host-bin") {
      opts.hostBin = resolve(nextVal());
    } else {
      throw makeArgError(`未知参数：${raw}`);
    }
  }

  if (opts.svgFile && opts.cases.length > 0) {
    throw makeArgError("--svg 与 --case 不能同时使用");
  }
  if (!opts.svgFile && (opts.style || opts.widthMm !== null)) {
    throw makeArgError("--style 与 --width 仅在与 --svg 一起使用时有效");
  }
  const validIds = new Set(getBuiltinCaseIds());
  for (const id of opts.cases) {
    if (!validIds.has(id)) {
      throw makeArgError(`未知几何比对用例：${id}（可用：${[...validIds].join(", ")}）`);
    }
  }
  return opts;
}

/**
 * 检查 moss-host 构建产物的新鲜度（M3）：
 * 记录二进制构建时间；若 crates/、apps/moss-host 或根 Cargo.toml/Cargo.lock 中有比它更新的源码，
 * 判定为已过期（fresh: false），绝不能拿旧程序充当本次测试结果。
 */
export function inspectHostBinaryFreshness(exePath, repoRoot = REPO_ROOT) {
  const absExe = resolve(exePath);
  const absRoot = resolve(repoRoot);
  if (!existsSync(absExe)) {
    return {
      exists: false,
      fresh: false,
      relPath: null,
      builtAt: null,
      binMtimeMs: null,
      newestSourceRel: null,
      newestSourceAt: null,
      newestSourceMtimeMs: null,
      reason: "找不到 moss-host 可执行文件",
      howToFix: "请先执行 cargo build -p moss-host（或 cargo build -p moss-host --release）。",
    };
  }
  const binMtimeMs = statSync(absExe).mtimeMs;
  const builtAt = new Date(binMtimeMs).toISOString();
  const rawRel = relative(absRoot, absExe).replace(/\\/g, "/");
  const relPath = rawRel && !rawRel.startsWith("..") && !isAbsolute(rawRel) ? rawRel : basename(absExe);

  let newestSourceMtimeMs = 0;
  let newestSourceRel = null;
  const checkFile = (absFile) => {
    try {
      const st = statSync(absFile);
      if (!st.isFile()) return;
      if (st.mtimeMs > newestSourceMtimeMs) {
        newestSourceMtimeMs = st.mtimeMs;
        newestSourceRel = relative(absRoot, absFile).replace(/\\/g, "/");
      }
    } catch { /* ignore */ }
  };
  const walkSourceDir = (dir) => {
    if (!existsSync(dir)) return;
    let entries;
    try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return; }
    for (const ent of entries) {
      if (ent.isSymbolicLink()) continue;
      const name = ent.name;
      if (name === "target" || name === "node_modules" || name === ".git") continue;
      const full = join(dir, name);
      if (ent.isDirectory()) {
        walkSourceDir(full);
      } else if (ent.isFile() && (name.endsWith(".rs") || name === "Cargo.toml")) {
        checkFile(full);
      }
    }
  };

  walkSourceDir(join(absRoot, "crates"));
  walkSourceDir(join(absRoot, "apps", "moss-host"));
  checkFile(join(absRoot, "Cargo.toml"));
  checkFile(join(absRoot, "Cargo.lock"));

  const newestSourceAt = newestSourceMtimeMs > 0 ? new Date(newestSourceMtimeMs).toISOString() : null;
  const fresh = newestSourceMtimeMs <= binMtimeMs;
  return {
    exists: true,
    fresh,
    relPath,
    builtAt,
    binMtimeMs,
    newestSourceRel,
    newestSourceAt,
    newestSourceMtimeMs: newestSourceMtimeMs || null,
    reason: fresh
      ? null
      : `moss-host 构建产物已过期（${relPath} 构建于 ${builtAt}，但源码 ${newestSourceRel} 更新于 ${newestSourceAt}），不能拿旧程序充当本次结果`,
    howToFix: fresh ? null : "请先重新编译：cargo build -p moss-host（或 cargo build -p moss-host --release）后再运行。",
  };
}

/**
 * 检查本机是否具备可启动的 Playwright Chromium / Chrome / Edge 浏览器。
 * 供 laser-geometry-bench.mjs 与 scripts/ai-test/runners.mjs 的 doctor 共用唯一判定逻辑。
 */
export function detectPlaywrightBrowser({
  frontendDir = FRONTEND_DIR,
  env = process.env,
  platform = process.platform,
} = {}) {
  if (env.MOSS_DISABLE_BROWSER === "1") {
    return {
      available: false,
      channel: undefined,
      executablePath: null,
      reason: "环境变量 MOSS_DISABLE_BROWSER=1 禁用了浏览器",
      howToFix: "取消 MOSS_DISABLE_BROWSER 环境变量，并确保已安装 Playwright Chromium 或本机 Chrome/Edge。",
    };
  }
  const pwDir = join(frontendDir, "node_modules", "playwright");
  if (!existsSync(pwDir)) {
    return {
      available: false,
      channel: undefined,
      executablePath: null,
      reason: "未安装前端 Playwright 依赖（frontend/node_modules/playwright 不存在）",
      howToFix: "在 frontend/ 执行 npm ci 并确认 Chrome/Edge 或执行 npx playwright install chromium。",
    };
  }

  if (env.PLAYWRIGHT_EXECUTABLE_PATH) {
    const exe = resolve(env.PLAYWRIGHT_EXECUTABLE_PATH);
    if (existsSync(exe)) {
      return { available: true, channel: undefined, executablePath: exe, reason: null, howToFix: null };
    }
    return {
      available: false,
      channel: undefined,
      executablePath: null,
      reason: "PLAYWRIGHT_EXECUTABLE_PATH 指向的浏览器可执行文件不存在",
      howToFix: "修正 PLAYWRIGHT_EXECUTABLE_PATH 或取消该变量以使用默认浏览器。",
    };
  }

  const macChromeApp = "/Applications/Google Chrome.app";
  const macEdgeApp = "/Applications/Microsoft Edge.app";
  const winEdgePaths = [
    "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
    "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
  ];
  const winChromePaths = [
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
    "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
  ];
  const linuxBrowsers = ["/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/google-chrome", "/usr/bin/google-chrome-stable"];

  if (env.PLAYWRIGHT_CHANNEL) {
    const ch = String(env.PLAYWRIGHT_CHANNEL).trim();
    if (platform === "darwin") {
      if (ch === "chrome" && !existsSync(macChromeApp)) {
        return { available: false, channel: ch, executablePath: null, reason: "指定了 PLAYWRIGHT_CHANNEL=chrome，但未安装 Google Chrome", howToFix: "安装 Google Chrome 或改用已安装的 Playwright Chromium。" };
      }
      if (ch === "msedge" && !existsSync(macEdgeApp)) {
        return { available: false, channel: ch, executablePath: null, reason: "指定了 PLAYWRIGHT_CHANNEL=msedge，但未安装 Microsoft Edge", howToFix: "安装 Microsoft Edge 或取消 PLAYWRIGHT_CHANNEL。" };
      }
      if (!["chrome", "msedge", "chromium", "chrome-beta", "msedge-beta"].includes(ch)) {
        return { available: false, channel: ch, executablePath: null, reason: `未知浏览器通道 PLAYWRIGHT_CHANNEL=${ch}`, howToFix: "设置有效通道（chrome/msedge）或取消该变量。" };
      }
    }
    return { available: true, channel: ch, executablePath: null, reason: null, howToFix: null };
  }

  let bundledExe = null;
  try {
    const req = createRequire(join(frontendDir, "package.json"));
    const pw = req("playwright");
    const candidate = pw?.chromium?.executablePath?.();
    if (candidate && existsSync(candidate)) bundledExe = candidate;
  } catch {
    bundledExe = null;
  }
  if (bundledExe) {
    return { available: true, channel: undefined, executablePath: bundledExe, reason: null, howToFix: null };
  }

  if (platform === "darwin" && existsSync(macChromeApp)) {
    return { available: true, channel: "chrome", executablePath: null, reason: null, howToFix: null };
  }
  if (platform === "win32") {
    if (winEdgePaths.some((p) => existsSync(p))) {
      return { available: true, channel: "msedge", executablePath: null, reason: null, howToFix: null };
    }
    if (winChromePaths.some((p) => existsSync(p))) {
      return { available: true, channel: "chrome", executablePath: null, reason: null, howToFix: null };
    }
  }
  if (platform === "linux") {
    const found = linuxBrowsers.find((p) => existsSync(p));
    if (found) {
      return { available: true, channel: undefined, executablePath: found, reason: null, howToFix: null };
    }
  }

  return {
    available: false,
    channel: undefined,
    executablePath: null,
    reason: "未找到可用的 Playwright Chromium 或本机 Chrome/Edge 浏览器",
    howToFix: "在 frontend/ 执行 npx playwright install chromium，或安装本机 Chrome/Edge。",
  };
}

/** 整理 SVG 导入功能明确跳过的内容，逐项标注「没刻，原因是…」，绝不悄悄忽略。 */
export function extractSkippedSvgItems(ignored = {}, report = {}) {
  const items = [];
  const textCount = Number(report?.skippedTextCount ?? ignored?.text ?? 0);
  if (textCount > 0) {
    const samples = Array.isArray(report?.skippedTexts) ? report.skippedTexts.filter(Boolean) : [];
    const excerpt = samples.length > 0 ? `（含「${samples.join("」「")}」${textCount > samples.length ? "等" : ""}）` : "";
    items.push({
      kind: "text",
      count: textCount,
      message: `文字 ${textCount} 段${excerpt}：没刻，原因是 SVG 矢量导入不渲染未转曲文字（需先在设计软件转曲或改用工作台矢量文字）`,
    });
  }
  const imgCount = Number(ignored?.image ?? 0);
  if (imgCount > 0) {
    items.push({
      kind: "image",
      count: imgCount,
      message: `图片 <image> ${imgCount} 个：没刻，原因是 SVG 矢量导入安全清洗会移除位图/外链图片`,
    });
  }
  const useExt = Number(report?.useDroppedExternal ?? 0);
  if (useExt > 0) {
    items.push({
      kind: "use_external",
      count: useExt,
      message: `外部 <use> 引用 ${useExt} 个：没刻，原因是仅允许展开同文件 #id 引用，外链/脚本协议已丢弃`,
    });
  }
  const useCycle = Number(report?.useDroppedCycle ?? 0);
  if (useCycle > 0) {
    items.push({
      kind: "use_cycle",
      count: useCycle,
      message: `循环 <use> 引用 ${useCycle} 个：没刻，原因是存在循环引用已截停`,
    });
  }
  const useLimit = Number(report?.useDroppedLimit ?? 0);
  if (useLimit > 0) {
    items.push({
      kind: "use_limit",
      count: useLimit,
      message: `超限 <use> 引用 ${useLimit} 个：没刻，原因是展开超过数量/字节/路径上限已截停`,
    });
  }
  const useMissing = Number(report?.useDroppedMissing ?? 0);
  if (useMissing > 0) {
    items.push({
      kind: "use_missing",
      count: useMissing,
      message: `缺失目标 <use> 引用 ${useMissing} 个：没刻，原因是引用的 #id 不存在或不可展开`,
    });
  }
  const foCount = Number(ignored?.foreignObject ?? 0);
  if (foCount > 0) {
    items.push({
      kind: "foreignObject",
      count: foCount,
      message: `嵌入网页 <foreignObject> ${foCount} 个：没刻，原因是 SVG 矢量导入不支持嵌入 HTML`,
    });
  }
  for (const [tag, countRaw] of Object.entries(ignored || {})) {
    const count = Number(countRaw) || 0;
    if (count <= 0) continue;
    if (["text", "image", "foreignObject", "use", "script"].includes(tag)) continue;
    items.push({
      kind: tag,
      count,
      message: `<${tag}> 元素 ${count} 个：没刻，原因是 SVG 矢量导入安全白名单不支持该标签`,
    });
  }
  return items;
}

// ---------- 本地极简静态服务（仅托管 svgImport.js，免启动 Vite） ----------

async function startMinimalSvgModuleServer() {
  const svgImportSource = readFileSync(SVG_IMPORT_FILE, "utf8");
  const server = http.createServer((req, res) => {
    const urlPath = (req.url || "/").split("?")[0];
    if (urlPath === "/svgImport.js") {
      res.writeHead(200, { "Content-Type": "application/javascript; charset=utf-8" });
      res.end(svgImportSource);
      return;
    }
    res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
    res.end("<!doctype html><html><head><meta charset='utf-8'></head><body></body></html>");
  });
  await new Promise((resolvePromise) => server.listen(0, "127.0.0.1", resolvePromise));
  const { port } = server.address();
  return {
    baseUrl: `http://127.0.0.1:${port}`,
    close: () => new Promise((resolvePromise) => server.close(resolvePromise)),
  };
}

// ---------- 浏览器侧：产品导入路径（svgImport.js）与完全独立的浏览器原生 SVG/文字参照物 ----------

async function runProductSvgImport(page, svgText) {
  return page.evaluate(async (rawSvg) => {
    const mod = await import("/svgImport.js");
    try {
      const out = mod.extractSvgVectors(rawSvg);
      return {
        ok: true,
        data: out.data,
        sizeMm: out.sizeMm,
        ignored: out.ignored,
        report: out.report,
        summary: mod.ignoredSummary(out.ignored, out.report),
      };
    } catch (err) {
      // 即使报错（如纯文字 SVG），也尝试运行 sanitizeSvgText 以便列出跳过原因
      let fallbackReport = null;
      let fallbackIgnored = null;
      try {
        const s = mod.sanitizeSvgText(rawSvg);
        fallbackReport = s.report;
        fallbackIgnored = s.dropped;
      } catch { /* 无效 XML */ }
      return {
        ok: false,
        error: err?.message || String(err),
        ignored: fallbackIgnored,
        report: fallbackReport,
      };
    }
  }, svgText);
}

/**
 * 独立 SVG 参照物（零依赖 svgImport.js！）：
 * 直接交给 Chromium 原生 Blink/Skia SVG 引擎把原始 SVG 渲染为高分辨率像素掩码，
 * 并按 r139（白不刻且遮挡下层 / 轮廓白压深描边 / 切割不看颜色）产出应刻像素图与物理毫米外框。
 */
async function renderIndependentSvgOracle(page, rawSvgText, vectorStyle, { spotWidthMm = 0.12 } = {}) {
  return page.evaluate(async ({ svgText, style, spotMm }) => {
    const UNIT_MM = { "": 25.4 / 96, px: 25.4 / 96, mm: 1, cm: 10, in: 25.4, pt: 25.4 / 72, pc: 25.4 / 6, q: 0.25 };
    const parseLenMm = (val) => {
      const m = /^\s*([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)\s*(px|mm|cm|in|pt|pc|q)?\s*$/i.exec(String(val ?? ""));
      if (!m) return null;
      const n = Number(m[1]);
      if (!Number.isFinite(n) || n <= 0) return null;
      return n * UNIT_MM[(m[2] || "").toLowerCase()];
    };
    const parseVb = (val) => {
      const parts = String(val ?? "").trim().split(/[\s,]+/).filter(Boolean).map(Number);
      if (parts.length !== 4 || parts.some((n) => !Number.isFinite(n)) || parts[2] <= 0 || parts[3] <= 0) return null;
      return { x: parts[0], y: parts[1], w: parts[2], h: parts[3] };
    };
    const isWhiteRgb = (rgbStr) => {
      const m = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)/.exec(String(rgbStr ?? "").trim().toLowerCase());
      return Boolean(m) && Number(m[1]) > 245 && Number(m[2]) > 245 && Number(m[3]) > 245;
    };
    const isVisiblePaint = (val) => {
      const s = String(val ?? "").trim().toLowerCase();
      if (!s || s === "none" || s === "transparent") return false;
      if (/^rgba\(.*,\s*0(\.0+)?\s*\)$/.test(s)) return false;
      return true;
    };

    // 仅去除脚本与事件属性保安全，绝不修改任何几何、transform、viewBox、use/symbol 或 CSS 规则
    const stripScriptsOnly = (xml) => {
      const doc = new DOMParser().parseFromString(xml, "image/svg+xml");
      const root = doc.documentElement;
      if (!root || doc.getElementsByTagName("parsererror").length > 0 || root.localName !== "svg") {
        throw new Error("原始 SVG 无法由浏览器 XML 解析器解析");
      }
      for (const bad of Array.from(root.querySelectorAll("script, foreignObject, image"))) {
        bad.remove();
      }
      const walk = (el) => {
        for (const attr of Array.from(el.attributes || [])) {
          if (/^on/i.test(attr.name)) el.removeAttribute(attr.name);
          if ((attr.name === "href" || attr.name === "xlink:href") && !/^#/.test(String(attr.value || "").trim())) {
            el.removeAttribute(attr.name);
          }
          if (attr.name === "style") {
            el.setAttribute("style", attr.value.replace(/@import[^;]*;?/gi, "").replace(/url\s*\([^)]*\)/gi, "#000000"));
          }
        }
        if (el.localName === "style") {
          el.textContent = String(el.textContent || "").replace(/@import[^;]*;?/gi, "").replace(/url\s*\([^)]*\)/gi, "#000000");
        }
        for (const ch of Array.from(el.children || [])) walk(ch);
      };
      walk(root);
      root.setAttribute("xmlns", "http://www.w3.org/2000/svg");
      return { doc, root };
    };

    const renderSvgToRgba = async (svgMarkup, canvasW, canvasH) => {
      const b64 = btoa(unescape(encodeURIComponent(svgMarkup)));
      const img = new Image();
      await new Promise((resolveLoad, rejectLoad) => {
        img.onload = resolveLoad;
        img.onerror = () => rejectLoad(new Error("Chromium 原生渲染 SVG 失败"));
        img.src = `data:image/svg+xml;base64,${b64}`;
      });
      const canvas = document.createElement("canvas");
      canvas.width = canvasW;
      canvas.height = canvasH;
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      ctx.clearRect(0, 0, canvasW, canvasH);
      ctx.drawImage(img, 0, 0, canvasW, canvasH);
      return ctx.getImageData(0, 0, canvasW, canvasH).data;
    };

    const { doc, root } = stripScriptsOnly(svgText);
    const vb = parseVb(root.getAttribute("viewBox"));
    const wAttrMm = parseLenMm(root.getAttribute("width"));
    const hAttrMm = parseLenMm(root.getAttribute("height"));

    let unitMm = UNIT_MM.px;
    let docWmm;
    let docHmm;
    let vbX = 0;
    let vbY = 0;
    let vbW;
    let vbH;

    // 用浏览器原生 getBBox() 与声明 viewBox 取并集，防止曲线/椭圆弧伸出 viewBox 时被参照物裁切
    const probeHost = document.createElement("div");
    probeHost.style.cssText = "position:fixed;left:-100000px;top:0;opacity:0;pointer-events:none;";
    document.body.appendChild(probeHost);
    let bbox = null;
    try {
      const clone = root.cloneNode(true);
      if (vb) {
        clone.setAttribute("width", String(vb.w));
        clone.setAttribute("height", String(vb.h));
      }
      probeHost.appendChild(clone);
      const bb = clone.getBBox();
      if (Number.isFinite(bb.x) && Number.isFinite(bb.y) && bb.width >= 0 && bb.height >= 0 && (bb.width > 0 || bb.height > 0)) {
        bbox = { x: bb.x, y: bb.y, w: bb.width, h: bb.height };
      }
    } catch {
      bbox = null;
    } finally {
      probeHost.remove();
    }

    if (vb) {
      unitMm = wAttrMm ? (wAttrMm / vb.w) : (hAttrMm ? (hAttrMm / vb.h) : UNIT_MM.px);
      vbX = bbox ? Math.min(vb.x, bbox.x) : vb.x;
      vbY = bbox ? Math.min(vb.y, bbox.y) : vb.y;
      const right = bbox ? Math.max(vb.x + vb.w, bbox.x + bbox.w) : (vb.x + vb.w);
      const bottom = bbox ? Math.max(vb.y + vb.h, bbox.y + bbox.h) : (vb.y + vb.h);
      vbW = Math.max(1e-3, right - vbX);
      vbH = Math.max(1e-3, bottom - vbY);
      docWmm = vbW * unitMm;
      docHmm = vbH * unitMm;
    } else if (wAttrMm && hAttrMm) {
      const baseW = wAttrMm / unitMm;
      const baseH = hAttrMm / unitMm;
      vbX = bbox ? Math.min(0, bbox.x) : 0;
      vbY = bbox ? Math.min(0, bbox.y) : 0;
      const right = bbox ? Math.max(baseW, bbox.x + bbox.w) : baseW;
      const bottom = bbox ? Math.max(baseH, bbox.y + bbox.h) : baseH;
      vbW = Math.max(1e-3, right - vbX);
      vbH = Math.max(1e-3, bottom - vbY);
      docWmm = vbW * unitMm;
      docHmm = vbH * unitMm;
    } else if (bbox) {
      vbX = bbox.x - 2;
      vbY = bbox.y - 2;
      vbW = Math.max(1, bbox.width + 4);
      vbH = Math.max(1, bbox.height + 4);
      docWmm = vbW * unitMm;
      docHmm = vbH * unitMm;
    } else {
      throw new Error("原始 SVG 缺少尺寸且浏览器 getBBox 为空");
    }

    // 四周额外留 2mm 缓冲区，确保贴边描边不被画布边缘截断
    const padMm = 2.0;
    const padUser = padMm / unitMm;
    const renderWmm = docWmm + 2 * padMm;
    const renderHmm = docHmm + 2 * padMm;
    const pxPerMm = Math.max(6, Math.min(24, Math.floor(1400 / Math.max(renderWmm, renderHmm))));
    const canvasW = Math.max(16, Math.ceil(renderWmm * pxPerMm));
    const canvasH = Math.max(16, Math.ceil(renderHmm * pxPerMm));
    const actualPxPerMmX = canvasW / renderWmm;
    const actualPxPerMmY = canvasH / renderHmm;

    const setRenderViewport = (svgEl) => {
      svgEl.setAttribute("viewBox", `${vbX - padUser} ${vbY - padUser} ${vbW + 2 * padUser} ${vbH + 2 * padUser}`);
      svgEl.setAttribute("width", String(canvasW));
      svgEl.setAttribute("height", String(canvasH));
      svgEl.setAttribute("preserveAspectRatio", "none");
      svgEl.setAttribute("overflow", "visible");
    };

    // 借助离屏 Shadow DOM 读取 Chromium 计算后的原生样式（包括 CSS 类与继承）
    const measureHost = document.createElement("div");
    measureHost.style.cssText = "position:fixed;left:-100000px;top:0;width:10px;height:10px;overflow:hidden;opacity:0;pointer-events:none;";
    document.body.appendChild(measureHost);
    let styledSvg;
    let noWhiteSvg = null;
    try {
      const shadow = measureHost.attachShadow({ mode: "closed" });
      const workRoot = root.cloneNode(true);
      setRenderViewport(workRoot);
      shadow.appendChild(workRoot);

      const GEOM_SEL = "path, rect, circle, ellipse, line, polyline, polygon";
      const allGeom = Array.from(workRoot.querySelectorAll(GEOM_SEL));
      const strokePx = Math.max(1.2, spotMm * Math.min(actualPxPerMmX, actualPxPerMmY));

      if (style === "cut") {
        // 切割不看颜色：所有非透明/非隐藏图形一律按 1.5px non-scaling-stroke 描轮廓
        for (const el of allGeom) {
          if (el.closest("defs") && !el.closest("symbol")) continue;
          const cs = getComputedStyle(el);
          if (cs.display === "none" || cs.visibility === "hidden" || Number(cs.opacity) === 0) continue;
          const hasFill = isVisiblePaint(cs.fill) && Number(cs.fillOpacity) !== 0;
          const hasStroke = isVisiblePaint(cs.stroke) && Number(cs.strokeOpacity) !== 0 && parseFloat(cs.strokeWidth) !== 0;
          if (!hasFill && !hasStroke) {
            el.style.setProperty("display", "none", "important");
            continue;
          }
          el.style.setProperty("fill", "none", "important");
          el.style.setProperty("stroke", "#000000", "important");
          el.style.setProperty("stroke-width", "1.5px", "important");
          el.style.setProperty("vector-effect", "non-scaling-stroke", "important");
        }
        // symbol/defs 里被 <use> 引用的图形也经样式表按同样轮廓渲染
        const stEl = doc.createElementNS("http://www.w3.org/2000/svg", "style");
        stEl.textContent = "symbol path, symbol rect, symbol circle, symbol ellipse, symbol line, symbol polyline, symbol polygon { fill: none !important; stroke: #000000 !important; stroke-width: 1.5px !important; vector-effect: non-scaling-stroke !important; }";
        workRoot.appendChild(stEl);
        styledSvg = new XMLSerializer().serializeToString(workRoot);
      } else if (style === "outline") {
        // 轮廓：深色图形只描边；白色闭合图形只有压在下方深色填充上才描边
        const whiteCandidates = [];
        const darkFillSnapRoot = workRoot.cloneNode(true);
        const snapGeoms = Array.from(darkFillSnapRoot.querySelectorAll(GEOM_SEL));

        for (let i = 0; i < allGeom.length; i += 1) {
          const el = allGeom[i];
          const snapEl = snapGeoms[i];
          if (el.closest("defs")) continue;
          const cs = getComputedStyle(el);
          if (cs.display === "none" || cs.visibility === "hidden" || Number(cs.opacity) === 0) continue;
          const fillVis = isVisiblePaint(cs.fill) && Number(cs.fillOpacity) !== 0;
          const strokeVis = isVisiblePaint(cs.stroke) && Number(cs.strokeOpacity) !== 0 && parseFloat(cs.strokeWidth) !== 0;
          const fillW = fillVis && isWhiteRgb(cs.fill);
          const strokeW = strokeVis && isWhiteRgb(cs.stroke);
          const hasDark = (fillVis && !fillW) || (strokeVis && !strokeW);

          if (hasDark) {
            el.style.setProperty("fill", "none", "important");
            el.style.setProperty("stroke", "#000000", "important");
            el.style.setProperty("stroke-width", "1.5px", "important");
            el.style.setProperty("vector-effect", "non-scaling-stroke", "important");
            if (!(fillVis && !fillW)) snapEl.style.setProperty("display", "none", "important");
          } else if (fillW && el.localName !== "line" && el.localName !== "polyline") {
            snapEl.style.setProperty("display", "none", "important");
            whiteCandidates.push({ el, index: i });
          } else {
            el.style.setProperty("display", "none", "important");
            snapEl.style.setProperty("display", "none", "important");
          }
        }
        // symbol 内非隐藏图形按轮廓描边
        const stEl = doc.createElementNS("http://www.w3.org/2000/svg", "style");
        stEl.textContent = "symbol path, symbol rect, symbol circle, symbol ellipse, symbol line, symbol polyline, symbol polygon { fill: none !important; stroke: #000000 !important; stroke-width: 1.5px !important; vector-effect: non-scaling-stroke !important; }";
        workRoot.appendChild(stEl);

        if (whiteCandidates.length > 0) {
          const darkFillRgba = await renderSvgToRgba(new XMLSerializer().serializeToString(darkFillSnapRoot), canvasW, canvasH);
          for (const { el } of whiteCandidates) {
            // 单独渲染该白色候选，检测是否与深色底重合
            const probeRoot = workRoot.cloneNode(true);
            for (const g of Array.from(probeRoot.querySelectorAll(GEOM_SEL))) {
              if (!g.closest("defs")) g.style.setProperty("display", "none", "important");
            }
            const idx = allGeom.indexOf(el);
            const target = Array.from(probeRoot.querySelectorAll(GEOM_SEL))[idx];
            if (target) {
              target.style.removeProperty("display");
              target.style.setProperty("fill", "#000000", "important");
              target.style.setProperty("stroke", "none", "important");
              const probeRgba = await renderSvgToRgba(new XMLSerializer().serializeToString(probeRoot), canvasW, canvasH);
              let overlaps = false;
              for (let p = 3; p < probeRgba.length; p += 4) {
                if (probeRgba[p] > 127 && darkFillRgba[p] > 127) {
                  overlaps = true;
                  break;
                }
              }
              if (overlaps) {
                el.style.setProperty("fill", "none", "important");
                el.style.setProperty("stroke", "#000000", "important");
                el.style.setProperty("stroke-width", "1.5px", "important");
                el.style.setProperty("vector-effect", "non-scaling-stroke", "important");
              } else {
                el.style.setProperty("display", "none", "important");
              }
            }
          }
        }
        styledSvg = new XMLSerializer().serializeToString(workRoot);
      } else {
        // fill / canvas：使用 Chromium 原生合成（白色自然遮挡下层！）
        const noWhiteRoot = workRoot.cloneNode(true);
        const noWhiteGeoms = Array.from(noWhiteRoot.querySelectorAll(GEOM_SEL));
        let sawWhite = false;

        for (let i = 0; i < allGeom.length; i += 1) {
          const el = allGeom[i];
          const nwEl = noWhiteGeoms[i];
          if (el.closest("defs")) continue;
          const cs = getComputedStyle(el);
          if (cs.display === "none" || cs.visibility === "hidden" || Number(cs.opacity) === 0) continue;
          const fillVis = isVisiblePaint(cs.fill) && Number(cs.fillOpacity) !== 0;
          const strokeVis = isVisiblePaint(cs.stroke) && Number(cs.strokeOpacity) !== 0 && parseFloat(cs.strokeWidth) !== 0;
          const fillW = fillVis && isWhiteRgb(cs.fill);
          const strokeW = strokeVis && isWhiteRgb(cs.stroke);
          const isClosedTag = !["line", "polyline"].includes(el.localName);

          if (fillW || strokeW) {
            sawWhite = true;
            if (fillW) nwEl.style.setProperty("fill", "none", "important");
            if (strokeW) nwEl.style.setProperty("stroke", "none", "important");
          }
          if (style === "fill" && isClosedTag && !fillVis && strokeVis && !strokeW) {
            el.style.setProperty("fill", "#000000", "important");
            nwEl.style.setProperty("fill", "#000000", "important");
          }
          if (strokeVis && !strokeW) {
            el.style.setProperty("stroke-width", `${strokePx.toFixed(2)}px`, "important");
            el.style.setProperty("vector-effect", "non-scaling-stroke", "important");
            nwEl.style.setProperty("stroke-width", `${strokePx.toFixed(2)}px`, "important");
            nwEl.style.setProperty("vector-effect", "non-scaling-stroke", "important");
          }
        }
        styledSvg = new XMLSerializer().serializeToString(workRoot);
        if (sawWhite) noWhiteSvg = new XMLSerializer().serializeToString(noWhiteRoot);
      }
    } finally {
      measureHost.remove();
    }

    const rgba = await renderSvgToRgba(styledSvg, canvasW, canvasH);
    const noWhiteRgba = noWhiteSvg ? await renderSvgToRgba(noWhiteSvg, canvasW, canvasH) : null;

    const fullMask = new Uint8Array(canvasW * canvasH);
    const fullWhiteOcc = noWhiteRgba ? new Uint8Array(canvasW * canvasH) : null;
    let minC = canvasW, maxC = -1, minR = canvasH, maxR = -1;

    for (let r = 0; r < canvasH; r += 1) {
      const rowOff = r * canvasW;
      for (let c = 0; c < canvasW; c += 1) {
        const idx = rowOff + c;
        const p = idx * 4;
        const a = rgba[p + 3];
        const isWhite = rgba[p] > 245 && rgba[p + 1] > 245 && rgba[p + 2] > 245;
        const burned = a > 96 && !isWhite;
        if (burned) {
          fullMask[idx] = 1;
          if (c < minC) minC = c;
          if (c > maxC) maxC = c;
          if (r < minR) minR = r;
          if (r > maxR) maxR = r;
        } else if (fullWhiteOcc && noWhiteRgba) {
          const na = noWhiteRgba[p + 3];
          const nWhite = noWhiteRgba[p] > 245 && noWhiteRgba[p + 1] > 245 && noWhiteRgba[p + 2] > 245;
          if (na > 96 && !nWhite) fullWhiteOcc[idx] = 1;
        }
      }
    }

    if (maxC < minC || maxR < minR) {
      return { ok: false, error: "Chromium 原生渲染原始 SVG 未发现任何可见可刻像素" };
    }

    const cropW = maxC - minC + 1;
    const cropH = maxR - minR + 1;
    const croppedMask = new Uint8Array(cropW * cropH);
    const croppedOcc = fullWhiteOcc ? new Uint8Array(cropW * cropH) : null;
    for (let r = 0; r < cropH; r += 1) {
      const srcOff = (minR + r) * canvasW + minC;
      const dstOff = r * cropW;
      for (let c = 0; c < cropW; c += 1) {
        croppedMask[dstOff + c] = fullMask[srcOff + c];
        if (croppedOcc) croppedOcc[dstOff + c] = fullWhiteOcc[srcOff + c];
      }
    }

    // 扣除轮廓 1.5px 描边带来的半像素外扩，还原真实几何外框尺寸（mm）
    const strokeMarginPx = (style === "outline" || style === "cut") ? 1.0 : 0;
    const tightWmm = Math.max(0.1, (cropW - strokeMarginPx) / actualPxPerMmX);
    const tightHmm = Math.max(0.1, (cropH - strokeMarginPx) / actualPxPerMmY);

    const maskToB64 = (arr) => {
      let bin = "";
      for (let i = 0; i < arr.length; i += 0x8000) {
        bin += String.fromCharCode(...arr.subarray(i, i + 0x8000));
      }
      return btoa(bin);
    };

    return {
      ok: true,
      cropW,
      cropH,
      tightWmm,
      tightHmm,
      hasFills: style === "fill" || style === "canvas",
      maskBase64: maskToB64(croppedMask),
      occBase64: croppedOcc ? maskToB64(croppedOcc) : null,
      pxPerMm: Number(actualPxPerMmX.toFixed(2)),
    };
  }, { svgText: rawSvgText, style: vectorStyle, spotMm: spotWidthMm });
}

/** 独立文字参照物：用完全相同的字体文件在 Chromium 中经 FontFace + Canvas 2D 独立渲染。 */
async function renderIndependentTextOracle(page, { text, fontSfntBase64, fontSizeMm, letterSpacingMm = 0, textFill = "outline" }) {
  return page.evaluate(async ({ txt, b64, sizeMm, spacingMm }) => {
    const raw = atob(b64);
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i += 1) bytes[i] = raw.charCodeAt(i);
    const family = `MossOracleFont_${Date.now()}_${Math.floor(Math.random() * 1e6)}`;
    const face = new FontFace(family, bytes.buffer);
    await face.load();
    document.fonts.add(face);

    const pxPerMm = 20;
    const emPx = sizeMm * pxPerMm;
    const spacingPx = spacingMm * pxPerMm;
    const padPx = Math.ceil(emPx * 0.8);
    const chars = Array.from(txt);

    const canvas = document.createElement("canvas");
    const tmpCtx = canvas.getContext("2d");
    tmpCtx.font = `${emPx}px "${family}"`;
    tmpCtx.fontKerning = "none";
    const totalAdvance = chars.reduce((sum, ch) => sum + tmpCtx.measureText(ch).width + spacingPx, 0);

    canvas.width = Math.max(64, Math.ceil(totalAdvance + padPx * 2));
    canvas.height = Math.max(64, Math.ceil(emPx * 2.4 + padPx));
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.fillStyle = "#000000";
    ctx.font = `${emPx}px "${family}"`;
    ctx.fontKerning = "none";
    ctx.textBaseline = "alphabetic";

    let cursorX = padPx;
    const baselineY = Math.round(padPx + emPx * 1.1);
    for (const ch of chars) {
      ctx.fillText(ch, cursorX, baselineY);
      cursorX += ctx.measureText(ch).width + spacingPx;
    }

    const rgba = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
    let minC = canvas.width, maxC = -1, minR = canvas.height, maxR = -1;
    for (let r = 0; r < canvas.height; r += 1) {
      const off = r * canvas.width;
      for (let c = 0; c < canvas.width; c += 1) {
        if (rgba[(off + c) * 4 + 3] >= 110) {
          if (c < minC) minC = c;
          if (c > maxC) maxC = c;
          if (r < minR) minR = r;
          if (r > maxR) maxR = r;
        }
      }
    }
    document.fonts.delete(face);

    if (maxC < minC || maxR < minR) {
      return { ok: false, error: "浏览器独立渲染文字未产出任何墨迹像素" };
    }
    const cropW = maxC - minC + 1;
    const cropH = maxR - minR + 1;
    const mask = new Uint8Array(cropW * cropH);
    for (let r = 0; r < cropH; r += 1) {
      const srcOff = (minR + r) * canvas.width + minC;
      const dstOff = r * cropW;
      for (let c = 0; c < cropW; c += 1) {
        if (rgba[(srcOff + c) * 4 + 3] >= 110) mask[dstOff + c] = 1;
      }
    }

    // 分块转 base64 避免超长参数爆栈
    let bin = "";
    for (let i = 0; i < mask.length; i += 0x8000) {
      bin += String.fromCharCode(...mask.subarray(i, i + 0x8000));
    }
    return {
      ok: true,
      cropW,
      cropH,
      inkWmm: cropW / pxPerMm,
      inkHmm: cropH / pxPerMm,
      pxPerMm,
      maskBase64: btoa(bin),
    };
  }, { txt: text, b64: fontSfntBase64, sizeMm: fontSizeMm, spacingMm: letterSpacingMm, fillMode: textFill });
}

function decodeBase64Mask(b64) {
  const buf = Buffer.from(b64, "base64");
  return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
}

// ---------- M4：真实 G-code 破坏自检（水平镜像、放大 3%、平移 1 mm、删连续出光、多加一线） ----------

const SELF_CHECK_PERTURBATIONS = Object.freeze([
  { id: "mirror_x", label: "水平镜像" },
  { id: "scale_plus_3pct", label: "放大 3%" },
  { id: "translate_1mm", label: "平移 1 mm" },
  { id: "delete_burn_chunk", label: "删连续出光" },
  { id: "add_extra_line", label: "多加一条线" },
]);

/** 判断应刻参照物图形本身是否左右镜像对称（镜像后几何基本不变，不能拿镜像变异来计入通过）。 */
export function isExpectedHorizontallySymmetric(diffData, expectedBounds) {
  if (!diffData || !diffData.grid || !expectedBounds) return false;
  const { grid, expectedMask } = diffData;
  const { width, height, minX, maxY, pixelMm } = grid;
  const expCx = (expectedBounds.minX + expectedBounds.maxX) / 2;
  const distToExpPx = exactEuclideanDistanceTransform(expectedMask, width, height);

  let total = 0;
  let close = 0;
  let maxDistMm = 0;
  for (let r = 0; r < height; r += 1) {
    const off = r * width;
    for (let c = 0; c < width; c += 1) {
      if (!expectedMask[off + c]) continue;
      total += 1;
      const xMm = minX + (c + 0.5) * pixelMm;
      const mirrorX = 2 * expCx - xMm;
      const [mc] = mmToGrid(grid, mirrorX, maxY - (r + 0.5) * pixelMm);
      const col = Math.round(mc);
      let dMm;
      if (col >= 0 && col < width) {
        dMm = distToExpPx[off + col] * pixelMm;
      } else {
        dMm = Infinity;
      }
      if (dMm > maxDistMm) maxDistMm = dMm;
      if (dMm <= 0.15) close += 1;
    }
  }
  if (total === 0) return false;
  return maxDistMm <= 0.25 && close / total >= 0.985;
}

/** 追踪模态坐标，对真实 G-code 全部 G0/G1 运动坐标施加精确几何变换（保留 G92、S、F、M 与注释）。 */
function transformRealGcodeMotion(gcodeText, mapWorkXY) {
  const lines = gcodeText.split(/\r?\n/);
  let curX = 0;
  let curY = 0;
  let motionMode = "G0";
  let distanceMode = "G90";
  const out = [];

  for (const raw of lines) {
    const codePart = raw.split(";")[0].trim();
    if (!codePart) {
      out.push(raw);
      continue;
    }
    const upper = codePart.toUpperCase();
    if (/\bG90\b/.test(upper)) distanceMode = "G90";
    if (/\bG91\b/.test(upper)) distanceMode = "G91";
    const gm = /\bG0*([0123])\b/.exec(upper);
    if (gm) motionMode = `G${gm[1]}`;

    const xm = /\bX([+-]?(?:\d+(?:\.\d*)?|\.\d+))/i.exec(codePart);
    const ym = /\bY([+-]?(?:\d+(?:\.\d*)?|\.\d+))/i.exec(codePart);

    if (/\bG92\b/.test(upper)) {
      if (xm) curX = Number(xm[1]);
      if (ym) curY = Number(ym[1]);
      out.push(raw);
      continue;
    }

    if ((xm || ym) && (motionMode === "G0" || motionMode === "G1") && distanceMode === "G90") {
      if (xm) curX = Number(xm[1]);
      if (ym) curY = Number(ym[1]);
      const [nx, ny] = mapWorkXY(curX, curY);
      let rebuilt = codePart;
      if (xm) {
        rebuilt = rebuilt.replace(/\bX[+-]?(?:\d+(?:\.\d*)?|\.\d+)/i, `X${nx.toFixed(3)}`);
      } else {
        rebuilt = `${rebuilt} X${nx.toFixed(3)}`;
      }
      if (ym) {
        rebuilt = rebuilt.replace(/\bY[+-]?(?:\d+(?:\.\d*)?|\.\d+)/i, `Y${ny.toFixed(3)}`);
      } else {
        rebuilt = `${rebuilt} Y${ny.toFixed(3)}`;
      }
      out.push(rebuilt);
    } else {
      out.push(raw);
    }
  }
  return out.join("\n");
}

/** 对真实生成的 G-code 施加指定破坏变异，用于自检比对引擎是否能稳定抓错。 */
export function applyRealGcodeDestructiveMutation(gcodeText, parsed, kind) {
  const wb = parsed.workBounds;
  if (!wb) throw new Error("原始 G-code 无出光范围，无法执行破坏自检");
  const wcx = (wb.minX + wb.maxX) / 2;
  const wcy = (wb.minY + wb.maxY) / 2;

  if (kind === "mirror_x") {
    return transformRealGcodeMotion(gcodeText, (x, y) => [2 * wcx - x, y]);
  }
  if (kind === "scale_plus_3pct") {
    return transformRealGcodeMotion(gcodeText, (x, y) => [
      wcx + (x - wcx) * 1.03,
      wcy + (y - wcy) * 1.03,
    ]);
  }
  if (kind === "translate_1mm") {
    return transformRealGcodeMotion(gcodeText, (x, y) => [x + 1.0, y]);
  }
  if (kind === "delete_burn_chunk") {
    // 找一段连续出光（按累计长度从 20% 起到 45%，至少占 1 条完整出光段），将区间内激光置为 S0
    const segs = parsed.segments;
    const totalLen = parsed.stats.totalBurnLengthMm;
    const startAt = totalLen * 0.2;
    const endAt = totalLen * 0.45;
    let acc = 0;
    const dropLines = new Set();
    let restoreLine = null;
    let restoreS = null;
    for (let i = 0; i < segs.length; i += 1) {
      const s = segs[i];
      const nextAcc = acc + s.lengthMm;
      if (nextAcc >= startAt && (acc < endAt || dropLines.size === 0)) {
        dropLines.add(s.lineNo);
      } else if (dropLines.size > 0 && restoreLine === null && !dropLines.has(s.lineNo)) {
        restoreLine = s.lineNo;
        restoreS = s.s;
      }
      acc = nextAcc;
    }
    const lines = gcodeText.split(/\r?\n/);
    for (const ln of dropLines) {
      const idx = ln - 1;
      if (idx < 0 || idx >= lines.length) continue;
      if (/\bS\d+(?:\.\d+)?/i.test(lines[idx])) {
        lines[idx] = lines[idx].replace(/\bS\d+(?:\.\d+)?/i, "S0");
      } else {
        lines[idx] = `${lines[idx]} S0`;
      }
    }
    if (restoreLine !== null && restoreS !== null) {
      const idx = restoreLine - 1;
      if (idx >= 0 && idx < lines.length && !/\bS\d+(?:\.\d+)?/i.test(lines[idx])) {
        lines[idx] = `${lines[idx]} S${restoreS}`;
      }
    }
    return lines.join("\n");
  }
  if (kind === "add_extra_line") {
    const extraX = wb.maxX + 1.5;
    const extraY0 = wb.minY;
    const extraY1 = wb.minY + Math.min(6.0, Math.max(3.0, wb.height * 0.5));
    const power = Math.max(100, Math.round(parsed.stats.maxS || 400));
    const injected = [
      "M4 S0",
      `G0 X${extraX.toFixed(3)} Y${extraY0.toFixed(3)} S0`,
      `G1 X${extraX.toFixed(3)} Y${extraY1.toFixed(3)} S${power} F1800`,
      "S0",
    ];
    const lines = gcodeText.split(/\r?\n/);
    const endIdx = lines.findIndex((l) => /^\s*(M5|M2|M30)\b/i.test(l));
    if (endIdx >= 0) {
      lines.splice(endIdx, 0, ...injected);
    } else {
      lines.push(...injected, "M5", "M2");
    }
    return lines.join("\n");
  }
  throw new Error(`未知破坏自检类型：${kind}`);
}

function runCaseSelfCheck({ caseId, gcodeText, actualParsed, cmp, expected, sourceKind, lineSpacingMm, expectedPasses }) {
  const symmetricX = isExpectedHorizontallySymmetric(cmp.diffData, expected.bounds);
  const outcomes = {};
  for (const mut of SELF_CHECK_PERTURBATIONS) {
    if (mut.id === "mirror_x" && symmetricX) {
      outcomes[mut.id] = {
        status: "skipped_symmetric",
        reason: "原图形本身左右对称，水平镜像后几何不变（跳过，不计入通过）",
      };
      continue;
    }
    try {
      const mutatedGcode = applyRealGcodeDestructiveMutation(gcodeText, actualParsed, mut.id);
      const mutatedParsed = parseGcodeGeometry(mutatedGcode);
      const mutatedCmp = compareGeometry({
        expected,
        actualParsed: mutatedParsed,
        sourceKind,
        lineSpacingMm,
        expectedPasses,
      });
      outcomes[mut.id] = mutatedCmp.passed
        ? { status: "missed", reason: "破坏变异后仍判通过（漏抓）" }
        : { status: "caught", reason: mutatedCmp.failures[0] || "已判不通过" };
    } catch (err) {
      outcomes[mut.id] = { status: "caught", reason: `解析或比对报错拦截：${err?.message || err}` };
    }
  }
  return { id: caseId, symmetricX, outcomes };
}

// ---------- 后端 HTTP 请求与单用例执行 ----------

async function apiPostJson(baseUrl, route, body) {
  const res = await fetch(`${baseUrl}${route}`, {
    method: "POST",
    headers: { Accept: "application/json", "Content-Type": "application/json" },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(30_000),
  });
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = { raw: text.slice(0, 300) }; }
  return { ok: res.ok, status: res.status, data };
}

async function fetchGcodeText(baseUrl, gcodeFile) {
  const res = await fetch(`${baseUrl}/preview?path=${encodeURIComponent(gcodeFile)}`, {
    signal: AbortSignal.timeout(20_000),
  });
  if (!res.ok) throw new Error(`下载 G-code 失败（HTTP ${res.status}）`);
  const buf = Buffer.from(await res.arrayBuffer());
  return { text: buf.toString("utf8"), bytes: buf.length, sha256: sha256Hex(buf) };
}

function computeSvgExpectedBounds({ tightWmm, tightHmm, style, requestedWidthMm, hasFills, overscanMm, workAreaW, workAreaH }) {
  const reachX = hasFills ? overscanMm : 0;
  const reachY = 0;

  if (requestedWidthMm !== null && requestedWidthMm !== undefined) {
    // 显式指定宽度时：对齐前端画板导入（4 px/mm + 四周 16 画板单位留边）
    const wCanvas = Math.max(tightWmm, 0.25) * 4;
    const hCanvas = Math.max(tightHmm, 0.25) * 4;
    const frameW = wCanvas + 32;
    const frameH = hCanvas + 32;
    const targetW = requestedWidthMm;
    const targetH = targetW * (frameH / frameW);
    const scale = Math.min((targetW - 2 * reachX) / frameW, (targetH - 2 * reachY) / frameH);
    const ox = (targetW - frameW * scale) / 2;
    const oy = (targetH - frameH * scale) / 2;
    const minX = ox + 16 * scale;
    const maxX = minX + wCanvas * scale;
    const maxY = targetH - (oy + 16 * scale);
    const minY = maxY - hCanvas * scale;
    return {
      bounds: { minX, minY, maxX, maxY, width: maxX - minX, height: maxY - minY },
      targetW,
      targetH,
    };
  }

  // 原尺寸 1:1（r70 / r71）：无 16 单位留边，超出幅面时按文档公式等比缩小
  const needW = tightWmm + 2 * reachX;
  const needH = tightHmm + 2 * reachY;
  let scale = 1;
  if (needW > workAreaW + 1e-9 || needH > workAreaH + 1e-9) {
    const margin = (a) => Math.max(a * 0.02, 2.0);
    const roomW = Math.max(workAreaW - 2 * margin(workAreaW), workAreaW * 0.5) - 2 * reachX;
    const roomH = Math.max(workAreaH - 2 * margin(workAreaH), workAreaH * 0.5) - 2 * reachY;
    scale = Math.min(roomW / tightWmm, roomH / tightHmm, 1);
  }
  const finalW = tightWmm * scale;
  const finalH = tightHmm * scale;
  const minX = reachX;
  const minY = reachY;
  void style;
  return {
    bounds: { minX, minY, maxX: minX + finalW, maxY: minY + finalH, width: finalW, height: finalH },
    targetW: finalW + 2 * reachX,
    targetH: finalH + 2 * reachY,
  };
}

async function runSingleCase(caseSpec, ctx) {
  const { baseUrl, page, fontInfo, diffDir, gcodeDir, selfCheck = false } = ctx;
  const t0 = Date.now();
  const baseOut = {
    id: caseSpec.id,
    category: caseSpec.category,
    title: caseSpec.title,
    style: caseSpec.vectorStyle || caseSpec.textFill || caseSpec.engravingMode || "default",
    status: "error",
    passed: false,
    elapsedMs: 0,
    diffFile: null,
    gcodeFile: null,
    skippedContent: [],
    failures: [],
    metrics: null,
    tolerances: null,
    suspectedSource: null,
    sourceLabel: caseSpec.sourceLabel || null,
    selfCheck: null,
  };

  try {
    let gcodeRes;
    let expected;
    let sourceKind;
    let lineSpacingMm = 0.1;
    let expectedPasses = 1;
    let skippedContent = [];
    // 同一请求改成“激光头对准图案正中间”再生成一次；文字用例自带两种起点，不用重跑
    let centerRequest = null;

    if (caseSpec.category === "draw") {
      sourceKind = "draw";
      const overscanMm = computeSpecAutoOverscanMm(1800, 1000);
      const blankPng = buildBlankPngDataUrl(Math.round(caseSpec.widthMm * 10), Math.round(caseSpec.heightMm * 10));
      const reqBody = {
        image_data_url: blankPng,
        scene_json: caseSpec.scene,
        material: "椴木",
        thickness_mm: 3,
        ...(caseSpec.cutIds
          ? {
              layers: {
                version: 1,
                items: [
                  {
                    kind: "engrave",
                    vector_style: caseSpec.vectorStyle,
                    passes: 1,
                    element_ids: caseSpec.scene.elements.map((el) => el.id).filter((id) => !caseSpec.cutIds.includes(id)),
                  },
                  { kind: "cut", passes: 1, element_ids: caseSpec.cutIds },
                ],
              },
              cut_options: { kerf_mm: 0 },
            }
          : { mode: "vector", vector_style: caseSpec.vectorStyle }),
        width_mm: caseSpec.widthMm,
        height_mm: caseSpec.heightMm,
        work_area_width_mm: DEFAULT_WORK_AREA_W,
        work_area_height_mm: DEFAULT_WORK_AREA_H,
        ...(caseSpec.vectorStyle === "cut" ? { cut_options: { kerf_mm: 0 } } : {}),
      };
      const apiRes = await apiPostJson(baseUrl, "/api/draw/preview", reqBody);
      centerRequest = { path: "/api/draw/preview", body: { ...reqBody, origin: "center" } };
      if (!apiRes.ok || apiRes.data?.success !== true) {
        throw new Error(`画板预览接口失败（HTTP ${apiRes.status}）：${apiRes.data?.result || apiRes.data?.error || "未知错误"}`);
      }
      const r = apiRes.data.result;
      const gFile = r.artifacts?.gcode_file || r.gcode_file;
      if (!gFile) throw new Error("画板预览未返回 gcode_file");
      const reportedOverscan = r.artifacts?.fill_options?.overscan_mm ?? overscanMm;
      lineSpacingMm = r.artifacts?.fill_options?.spacing_mm ?? 0.1;
      expectedPasses = r.artifacts?.actual_params?.passes ?? 1;
      gcodeRes = await fetchGcodeText(baseUrl, gFile);
      expected = buildAnalyticDrawOracle(caseSpec.scene, {
        vectorStyle: caseSpec.vectorStyle,
        widthMm: caseSpec.widthMm,
        heightMm: caseSpec.heightMm,
        overscanMm: reportedOverscan,
        cutIds: caseSpec.cutIds,
      });
    } else if (caseSpec.category === "svg") {
      sourceKind = "svg";
      const style = caseSpec.vectorStyle || "canvas";
      // 1. 产品路径：真实浏览器内运行 frontend/src/svgImport.js
      const imported = await runProductSvgImport(page, caseSpec.svg);
      skippedContent = extractSkippedSvgItems(imported.ignored, imported.report);
      if (!imported.ok) {
        baseOut.skippedContent = skippedContent;
        baseOut.status = "failed";
        baseOut.failures = [
          `SVG 导入失败：${imported.error}`,
          ...skippedContent.map((s) => s.message),
        ];
        baseOut.elapsedMs = Date.now() - t0;
        return baseOut;
      }

      // 2. 独立参照物路径：Chromium 原生渲染原始 SVG（完全不用 extractSvgVectors 输出）
      const oracleRender = await renderIndependentSvgOracle(page, caseSpec.svg, style);
      if (!oracleRender.ok) {
        throw new Error(`独立 SVG 参照物渲染失败：${oracleRender.error}`);
      }

      // 3. 按前端 useDrawBoardIO.js 同款结构送入 /api/draw/preview
      // 元素框是 data.size（四周含线条粗细），不是图形净尺寸 sizeMm
      const wCanvas = Math.max(imported.data.size[0], 0.25) * 4;
      const hCanvas = Math.max(imported.data.size[1], 0.25) * 4;
      const scene = {
        type: "excalidraw",
        version: 2,
        elements: [
          {
            id: "svg-item-1",
            type: "image",
            x: 0,
            y: 0,
            width: wCanvas,
            height: hCanvas,
            angle: 0,
            scale: [1, 1],
            opacity: 100,
            isDeleted: false,
            customData: {
              moss_vector: { ...imported.data, canvas_mm_per_unit: 0.25 },
            },
          },
        ],
      };
      const blankPng = buildBlankPngDataUrl(Math.round(wCanvas + 32), Math.round(hCanvas + 32));
      const reqBody = {
        image_data_url: blankPng,
        scene_json: scene,
        material: "椴木",
        thickness_mm: 3,
        mode: "vector",
        vector_style: style,
        work_area_width_mm: DEFAULT_WORK_AREA_W,
        work_area_height_mm: DEFAULT_WORK_AREA_H,
        ...(caseSpec.widthMm !== null && caseSpec.widthMm !== undefined ? { width_mm: caseSpec.widthMm } : {}),
        ...(style === "cut" ? { cut_options: { kerf_mm: 0 } } : {}),
      };
      const apiRes = await apiPostJson(baseUrl, "/api/draw/preview", reqBody);
      centerRequest = { path: "/api/draw/preview", body: { ...reqBody, origin: "center" } };
      if (!apiRes.ok || apiRes.data?.success !== true) {
        throw new Error(`SVG 画板预览失败（HTTP ${apiRes.status}）：${apiRes.data?.result || apiRes.data?.error || "未知错误"}`);
      }
      const r = apiRes.data.result;
      const gFile = r.artifacts?.gcode_file || r.gcode_file;
      if (!gFile) throw new Error("SVG 预览未返回 gcode_file");
      gcodeRes = await fetchGcodeText(baseUrl, gFile);

      const hasFills = Boolean(r.artifacts?.fill_options);
      const overscanMm = hasFills ? (r.artifacts?.fill_options?.overscan_mm ?? computeSpecAutoOverscanMm(1800, 1000)) : 0;
      lineSpacingMm = r.artifacts?.fill_options?.spacing_mm ?? 0.1;
      expectedPasses = r.artifacts?.actual_params?.passes ?? 1;

      const { bounds } = computeSvgExpectedBounds({
        tightWmm: oracleRender.tightWmm,
        tightHmm: oracleRender.tightHmm,
        style,
        requestedWidthMm: caseSpec.widthMm ?? null,
        hasFills,
        overscanMm,
        workAreaW: DEFAULT_WORK_AREA_W,
        workAreaH: DEFAULT_WORK_AREA_H,
      });

      const mask = decodeBase64Mask(oracleRender.maskBase64);
      const whiteOcclusionMask = oracleRender.occBase64 ? decodeBase64Mask(oracleRender.occBase64) : null;
      expected = {
        kind: (style === "outline" || style === "cut") ? "outline" : "fill",
        mask,
        maskW: oracleRender.cropW,
        maskH: oracleRender.cropH,
        bounds,
        whiteOcclusionMask,
      };
    } else if (caseSpec.category === "text") {
      sourceKind = "text";
      if (!fontInfo) {
        baseOut.status = "not_tested";
        baseOut.failures = ["未在本机找到同时包含中文与英文的 TTF/OTF/TTC 系统字体，文字用例未测"];
        baseOut.elapsedMs = Date.now() - t0;
        return baseOut;
      }
      const reqBody = {
        text: caseSpec.text,
        font_path: fontInfo.fontPath,
        font_size_mm: caseSpec.fontSizeMm,
        letter_spacing_mm: caseSpec.letterSpacingMm ?? 0,
        text_fill: caseSpec.textFill,
        origin: caseSpec.origin || "lower_left",
        material: "椴木",
        thickness_mm: 3,
        work_area_width_mm: DEFAULT_WORK_AREA_W,
        work_area_height_mm: DEFAULT_WORK_AREA_H,
      };
      const apiRes = await apiPostJson(baseUrl, "/api/text-task/generate", reqBody);
      if (!apiRes.ok || apiRes.data?.success !== true) {
        throw new Error(`文字预览接口失败（HTTP ${apiRes.status}）：${apiRes.data?.result || apiRes.data?.error || "未知错误"}`);
      }
      const r = apiRes.data.result;
      const gFile = r.artifacts?.gcode_file || r.gcode_file;
      if (!gFile) throw new Error("文字预览未返回 gcode_file");
      gcodeRes = await fetchGcodeText(baseUrl, gFile);

      const oracleText = await renderIndependentTextOracle(page, {
        text: caseSpec.text,
        fontSfntBase64: fontInfo.sfntBase64,
        fontSizeMm: caseSpec.fontSizeMm,
        letterSpacingMm: caseSpec.letterSpacingMm ?? 0,
        textFill: caseSpec.textFill,
      });
      if (!oracleText.ok) throw new Error(oracleText.error);

      const rawMask = decodeBase64Mask(oracleText.maskBase64);
      const isOutline = caseSpec.textFill === "outline";
      const mask = isOutline ? extractMaskBoundary(rawMask, oracleText.cropW, oracleText.cropH) : rawMask;
      const overX = isOutline ? 0 : (r.artifacts?.fill_options?.overscan_mm ?? r.fill_options?.overscan_mm ?? computeSpecAutoOverscanMm(1800, 1000));
      lineSpacingMm = r.artifacts?.fill_options?.spacing_mm ?? r.fill_options?.spacing_mm ?? 0.1;

      const bounds = caseSpec.origin === "center"
        ? {
            minX: -oracleText.inkWmm / 2,
            maxX: oracleText.inkWmm / 2,
            minY: -oracleText.inkHmm / 2,
            maxY: oracleText.inkHmm / 2,
            width: oracleText.inkWmm,
            height: oracleText.inkHmm,
          }
        : {
            minX: overX,
            maxX: overX + oracleText.inkWmm,
            minY: 0,
            maxY: oracleText.inkHmm,
            width: oracleText.inkWmm,
            height: oracleText.inkHmm,
          };

      expected = {
        kind: isOutline ? "outline" : "fill",
        mask,
        maskW: oracleText.cropW,
        maskH: oracleText.cropH,
        bounds,
      };
    } else if (caseSpec.category === "image") {
      sourceKind = "image";
      const synth = buildAsymmetricTestImage(120, 90);
      const up = await apiPostJson(baseUrl, "/api/upload", {
        filename: `${caseSpec.id}.png`,
        content_base64: synth.dataUrl,
      });
      if (!up.ok || !up.data?.result?.file_path) {
        throw new Error(`上传测试图片失败（HTTP ${up.status}）`);
      }
      const previewBody = {
        action: "preview",
        source_type: "image",
        image_file: up.data.result.file_path,
        material: "椴木",
        thickness_mm: 3,
        width_mm: caseSpec.widthMm,
        engraving_mode: caseSpec.engravingMode || "raster",
        image_mode: caseSpec.imageMode || "threshold",
        ...(caseSpec.threshold !== undefined ? { threshold: caseSpec.threshold } : {}),
        work_area_width_mm: DEFAULT_WORK_AREA_W,
        work_area_height_mm: DEFAULT_WORK_AREA_H,
      };
      const prev = await apiPostJson(baseUrl, "/api/workflow", previewBody);
      if (!prev.ok || prev.data?.success !== true) {
        throw new Error(`图片预览失败（HTTP ${prev.status}）：${prev.data?.result || prev.data?.error || "未知错误"}`);
      }
      const r = prev.data.result;
      const gFile = r.artifacts?.gcode_file;
      if (!gFile) throw new Error("图片预览未返回 gcode_file");
      gcodeRes = await fetchGcodeText(baseUrl, gFile);

      const isOutline = caseSpec.engravingMode === "outline";
      const targetW = caseSpec.widthMm;
      const targetH = (caseSpec.widthMm * synth.height) / synth.width;
      const overscanMm = isOutline ? 0 : (r.artifacts?.scan_options?.overscan_mm ?? computeSpecAutoOverscanMm(1800, 1000));
      lineSpacingMm = r.artifacts?.pixel_size_mm ?? 0.1;

      centerRequest = {
        path: "/api/workflow",
        body: { ...previewBody, origin: "center" },
        // 图片按整张图的中心算，四周白边也算在内
        head: [overscanMm + targetW / 2, targetH / 2],
      };

      // 从源图像素独立求紧致墨迹框（不含四周白边）
      let minC = synth.width, maxC = -1, minR = synth.height, maxR = -1;
      for (let row = 0; row < synth.height; row += 1) {
        for (let col = 0; col < synth.width; col += 1) {
          if (synth.binaryMask[row * synth.width + col]) {
            if (col < minC) minC = col;
            if (col > maxC) maxC = col;
            if (row < minR) minR = row;
            if (row > maxR) maxR = row;
          }
        }
      }
      const cropW = maxC - minC + 1;
      const cropH = maxR - minR + 1;
      const croppedSrc = new Uint8Array(cropW * cropH);
      for (let row = 0; row < cropH; row += 1) {
        for (let col = 0; col < cropW; col += 1) {
          croppedSrc[row * cropW + col] = synth.binaryMask[(minR + row) * synth.width + (minC + col)];
        }
      }
      const mmPerSrcX = targetW / synth.width;
      const mmPerSrcY = targetH / synth.height;
      const minX = overscanMm + minC * mmPerSrcX;
      const maxX = overscanMm + (maxC + 1) * mmPerSrcX;
      // 图像 row=0 对应顶边 y=targetH，row=height-1 对应底边 y=0
      const maxY = targetH - minR * mmPerSrcY;
      const minY = targetH - (maxR + 1) * mmPerSrcY;
      // 光栅扫描行 y_mm = height - pixel_size - line*pixel_size，整图在 y 轴向下偏半像素，这里直接用真实图像几何坐标
      expected = {
        kind: isOutline ? "outline" : "fill",
        mask: isOutline ? extractMaskBoundary(croppedSrc, cropW, cropH) : croppedSrc,
        maskW: cropW,
        maskH: cropH,
        bounds: { minX, minY, maxX, maxY, width: maxX - minX, height: maxY - minY },
      };
    } else {
      throw new Error(`未知用例类别：${caseSpec.category}`);
    }

    // 保存实际 G-code 副本（只记相对文件名）
    const safeTag = caseSpec.id.replace(/[^A-Za-z0-9._-]/g, "_");
    const gcodeFileName = `${safeTag}.gcode`;
    writeFileSync(join(gcodeDir, gcodeFileName), gcodeRes.text, "utf8");
    baseOut.gcodeFile = `gcode/${gcodeFileName}`;

    // 独立解析 G-code（不认识的运动指令直接抛 GcodeParseError）
    const actualParsed = parseGcodeGeometry(gcodeRes.text);

    // 执行几何比对
    const cmp = compareGeometry({
      expected,
      actualParsed,
      sourceKind,
      lineSpacingMm,
      expectedPasses,
    });

    // 保存三联分色差异图 PNG（只记相对文件名）
    const diffFileName = `${safeTag}.png`;
    writeFileSync(join(diffDir, diffFileName), renderDiffPng(cmp.diffData));
    baseOut.diffFile = `diffs/${diffFileName}`;
    baseOut.metrics = cmp.metrics;
    baseOut.tolerances = cmp.tolerances;
    baseOut.skippedContent = skippedContent;
    baseOut.failures = [...cmp.failures];

    // 正中间起刻：把刀路挪回左下角坐标后，必须和同一份参照物对得上
    if (centerRequest) {
      const centered = await apiPostJson(baseUrl, centerRequest.path, centerRequest.body);
      const file = centered.data?.result?.artifacts?.gcode_file || centered.data?.result?.gcode_file;
      if (!centered.ok || centered.data?.success !== true || !file) {
        throw new Error(`正中间起刻预览失败（HTTP ${centered.status}）：${centered.data?.result || centered.data?.error || "未知错误"}`);
      }
      const [headX, headY] = centerRequest.head || [
        (expected.bounds.minX + expected.bounds.maxX) / 2,
        (expected.bounds.minY + expected.bounds.maxY) / 2,
      ];
      const centeredCmp = compareGeometry({
        expected,
        actualParsed: shiftParsedGcode(parseGcodeGeometry((await fetchGcodeText(baseUrl, file)).text), headX, headY),
        sourceKind,
        lineSpacingMm,
        expectedPasses,
      });
      baseOut.failures.push(...centeredCmp.failures.map((line) => `正中间起刻：${line}`));
    }

    // 规则 5：被导入功能明确跳过的内容不能算通过也不能悄悄忽略
    if (skippedContent.length > 0) {
      baseOut.failures.push(
        `SVG 中存在 ${skippedContent.length} 类被导入跳过而未刻的内容：${skippedContent.map((s) => s.message).join("；")}`,
      );
    }

    baseOut.passed = baseOut.failures.length === 0;
    baseOut.status = baseOut.passed ? "passed" : "failed";
    if (selfCheck && baseOut.passed) {
      baseOut.selfCheck = runCaseSelfCheck({
        caseId: caseSpec.id,
        gcodeText: gcodeRes.text,
        actualParsed,
        cmp,
        expected,
        sourceKind,
        lineSpacingMm,
        expectedPasses,
      });
    }
    if (!baseOut.passed) {
      baseOut.suspectedSource =
        sourceKind === "svg"
          ? "frontend/src/svgImport.js 或 crates/laser-api/src/sketch.rs / generation/draw.rs"
          : sourceKind === "draw"
            ? "crates/laser-api/src/sketch.rs / generation/draw.rs / crates/laser-core/src/vector_plan"
            : sourceKind === "text"
              ? "crates/laser-core/src/font.rs / engine.rs"
              : "crates/laser-core/src/image_job.rs / gcode/raster.rs / trace.rs";
    }
  } catch (err) {
    baseOut.status = err instanceof GcodeParseError ? "failed" : "error";
    baseOut.passed = false;
    baseOut.failures = [err?.message || String(err)];
  }
  baseOut.elapsedMs = Date.now() - t0;
  return baseOut;
}

/** 整体平移解析后的刀路（只挪几何，统计不变）。 */
function shiftParsedGcode(parsed, dx, dy) {
  const box = (b) => b && { ...b, minX: b.minX + dx, maxX: b.maxX + dx, minY: b.minY + dy, maxY: b.maxY + dy };
  return {
    ...parsed,
    segments: parsed.segments.map((s) => ({ ...s, x1: s.x1 + dx, x2: s.x2 + dx, y1: s.y1 + dy, y2: s.y2 + dy })),
    bounds: box(parsed.bounds),
  };
}

// ---------- 归档报告渲染 ----------

function buildGeometryReportMd(summary) {
  const lines = [
    `# MOSS 激光雕刻图形几何比对报告（${summary.runId}）`,
    "",
    `- **总体结论**：\`${summary.status}\`（通过 ${summary.passedCases}/${summary.totalCases}，失败 ${summary.failedCases}，出错 ${summary.errorCases}，未测 ${summary.notTestedCases}）`,
    `- **执行时间**：${summary.startedAt} ~ ${summary.finishedAt}（总耗时 ${summary.durationMs} ms）`,
    `- **所用程序**：${summary.hostBinary?.relPath ? `\`${summary.hostBinary.relPath}\`（构建于 ${summary.hostBinary.builtAt}，${summary.hostBinary.fresh ? "最新" : "已过期"}）` : "未知"}`,
    `- **运行环境**：独立隔离 \`moss-host\` + 真实 Chromium 浏览器独立参照物（未碰真机、未联网计费）`,
    "",
  ];

  if (summary.precheckBlocked) {
    lines.push("## 未测原因", "", `- ${summary.blockReason}`, "");
    if (summary.nextStep) lines.push(`- 下一步：${summary.nextStep}`, "");
    return `${lines.join("\n")}\n`;
  }

  lines.push(
    "## 1. 逐项结果总览",
    "",
    "| 用例 ID | 类型 | 刻法 | 结论 | 尺寸应刻→实刻 (mm) | 位置偏移 | 核心几何误差 | 重复刻 | 耗时(ms) | 差异图 |",
    "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
  );
  for (const r of summary.results) {
    const m = r.metrics;
    const sizeText = m
      ? `${m.expectedWidthMm.toFixed(1)}×${m.expectedHeightMm.toFixed(1)} → ${m.actualWidthMm.toFixed(1)}×${m.actualHeightMm.toFixed(1)}`
      : "—";
    const posText = m?.centerOffsetMm != null ? `${m.centerOffsetMm.toFixed(2)} mm` : "—";
    let errText = "—";
    if (m?.contour) {
      errText = `漏≤${m.contour.maxMissingDistMm.toFixed(2)}mm / 多≤${m.contour.maxExtraDistMm.toFixed(2)}mm`;
    } else if (m?.fill) {
      const holePart = m.holes?.length ? ` / 孔:${m.holes.every((h) => h.ok) ? "净" : "脏"}` : "";
      errText = `漏${(m.fill.missingRatio * 100).toFixed(1)}% / 多${(m.fill.extraRatio * 100).toFixed(1)}% / IoU=${m.fill.iou.toFixed(3)}${holePart}`;
    }
    const dupText = m?.duplicateBurn ? `${m.duplicateBurn.lengthMm.toFixed(2)} mm` : "—";
    const diffLink = r.diffFile ? `\`${r.diffFile}\`` : "—";
    lines.push(
      `| \`${mdCell(r.id)}\` | ${mdCell(r.category)} | ${mdCell(r.style)} | \`${r.status}\` | ${sizeText} | ${posText} | ${errText} | ${dupText} | ${r.elapsedMs} | ${diffLink} |`,
    );
  }
  lines.push("");

  const failed = summary.results.filter((r) => !r.passed);
  if (failed.length > 0) {
    lines.push("## 2. 未通过 / 跳过内容明细", "");
    for (const r of failed) {
      lines.push(`### \`${r.id}\` — ${r.title}（\`${r.status}\`）`, "");
      if (r.sourceLabel) lines.push(`- 文件名：\`${r.sourceLabel}\``);
      if (r.diffFile) lines.push(`- 差异图：\`${r.diffFile}\`（左：应刻参考 ｜ 中：实刻刀路 ｜ 右：绿命中 / 蓝漏刻 / 红多刻 / 橙重复）`);
      if (r.gcodeFile) lines.push(`- G-code：\`${r.gcodeFile}\``);
      if (r.suspectedSource) lines.push(`- 关联源码位置：\`${r.suspectedSource}\``);
      if (r.skippedContent?.length) {
        lines.push("- **被导入跳过的内容**：");
        for (const s of r.skippedContent) lines.push(`  - ${s.message}`);
      }
      if (r.failures?.length) {
        lines.push("- **不通过原因**：");
        for (const f of r.failures) lines.push(`  - ${f}`);
      }
      lines.push("");
    }
  }

  if (summary.selfCheck?.enabled) {
    const sc = summary.selfCheck;
    const symList = sc.skippedSymmetricCases.length > 0
      ? sc.skippedSymmetricCases.map((id) => `\`${id}\``).join("、")
      : "无";
    lines.push(
      "## 3. 真实 G-code 破坏自检（`--self-check`）",
      "",
      `- **抓到 / 应抓到**：**${sc.caughtCount} / ${sc.expectedCatchCount}**（漏抓 ${sc.missedCount}，因图形左右对称跳过镜像 ${sc.skippedSymmetricCount} 项：${symList}）`,
      "",
      "| 用例 ID | 水平镜像 | 放大 3% | 平移 1 mm | 删连续出光 | 多加一条线 |",
      "| --- | --- | --- | --- | --- | --- |",
    );
    const fmtSt = (o) => {
      if (!o) return "—";
      if (o.status === "caught") return "抓到";
      if (o.status === "skipped_symmetric") return "跳过（左右对称）";
      return "**漏抓**";
    };
    for (const c of sc.cases) {
      lines.push(
        `| \`${mdCell(c.id)}\` | ${fmtSt(c.outcomes.mirror_x)} | ${fmtSt(c.outcomes.scale_plus_3pct)} | ${fmtSt(c.outcomes.translate_1mm)} | ${fmtSt(c.outcomes.delete_burn_chunk)} | ${fmtSt(c.outcomes.add_extra_line)} |`,
      );
    }
    lines.push("");
  }

  lines.push(
    `## ${summary.selfCheck?.enabled ? 4 : 3}. 容差依据说明`,
    "",
    "- 轮廓类（双向最大距离）：画板 ≤ 0.30 mm、SVG/图片 ≤ 0.40 mm、文字 ≤ 0.45 mm（含采样分辨率 ~0.05 mm/px、曲线拆折线误差 ≤ 0.02 mm、SVG 0.05 mm 采样 + 0.01 mm 简化与浏览器抗锯齿边缘）。",
    "- 填充/光栅类（M5 光斑口径对齐）：实刻按光斑直径（`max(线间距×1.2, 0.12 mm)`）还原，应刻参照物同步按光斑半宽（`spotWidthMm / 2`）外扩后再比面积，抵消正常边界光斑外扩；总漏刻/多刻面积占比收紧至 ≤ 4%（文字 ≤ 5%），边缘带外内部漏刻/外部多刻 ≤ 1.5%（文字 ≤ 3%），封闭孔洞与白色遮挡留白内允许刻入 ≤ 5%（文字 ≤ 8%）。",
    "- 填充内部重复描线（M1）：通过长度加权主扫描角 + 多方向连续链排除 + `lineSpacingMm` 等距行族识别扫描线；非扫描出光线落在合并后外边界内部（距外边界 > 边缘带）上限 0.50 mm，方向不限；紧贴外框豁免仅限真正贴着合并后外边界的 2 重扫描/描边。",
    "- 尺寸与位置：尺寸容差 `max(0.20~0.30 mm, 1.5%~2.0%)`，中心位置容差 `0.30~0.40 mm`；D4 对称检测识别左右镜像、上下颠倒与 90°/180° 旋转；单遍共线重迭重复刻上限 `max(0.50 mm, 总出光 2%)`。",
    "",
  );
  return `${lines.join("\n")}\n`;
}

// ---------- 主流程 ----------

async function runWithConcurrency(items, limit, worker) {
  const results = new Array(items.length);
  let cursor = 0;
  const lanes = Array.from({ length: Math.min(limit, items.length) }, async (_, laneIdx) => {
    while (cursor < items.length) {
      const idx = cursor++;
      results[idx] = await worker(items[idx], idx, laneIdx);
    }
  });
  await Promise.all(lanes);
  return results;
}

export async function runGeometryBench(argv = process.argv.slice(2)) {
  const opts = parseGeometryCliArgs(argv);
  if (opts.help) {
    console.log(`用法：node scripts/laser-bench/laser-geometry-bench.mjs [选项]

选项：
  --case <id1,id2>            仅运行指定内置用例（可用：${getBuiltinCaseIds().join(", ")}）
  --svg <文件>                对单个用户 SVG 文件执行独立图形比对
  --style <刻法>              配合 --svg：canvas（默认）/ outline / fill / cut
  --width <mm>                配合 --svg：指定成品宽度（mm），省略按 SVG 1:1 原尺寸
  --self-check                对真实跑出的 G-code 逐项施加 5 类破坏变异验证比对引擎抓错能力
  --out-dir <目录>            指定归档输出目录（默认 <runtime-or-tmp>/laser-bench/geom-<run-id>/）
  --keep-runtime              保留隔离临时运行目录以便排障
  --host-bin <路径>           指定 moss-host 可执行文件`);
    return { exitCode: 0, summary: null };
  }

  // 验证用户 --svg 文件参数
  let userSvgText = null;
  let userSvgName = null;
  let extraRedactPaths = [];
  if (opts.svgFile) {
    const absSvg = resolve(opts.svgFile);
    if (!existsSync(absSvg) || lstatSync(absSvg).isSymbolicLink() || !statSync(absSvg).isFile()) {
      throw makeArgError(`指定的 SVG 文件不存在或不可读：${basename(opts.svgFile)}`);
    }
    userSvgText = readFileSync(absSvg, "utf8");
    userSvgName = basename(absSvg);
    extraRedactPaths.push(dirname(absSvg));
  }

  const runId = formatRunId("geom");
  const outDir = opts.outDir || join(defaultBenchRoot(), runId);
  const diffDir = join(outDir, "diffs");
  const gcodeDir = join(outDir, "gcode");
  mkdirSync(outDir, { recursive: true });
  const startedAtMs = Date.now();
  const startedAt = new Date(startedAtMs).toISOString();
  const redactOpts = defaultRedactOpts({ extraPaths: [outDir, REPO_ROOT, ...extraRedactPaths] });

  const writeBlockedSummary = (reason, nextStep, hostBinaryMeta = null) => {
    const summary = redactLaserValue(
      {
        schemaVersion: 1,
        runId,
        startedAt,
        finishedAt: new Date().toISOString(),
        durationMs: Date.now() - startedAtMs,
        status: "not_tested",
        precheckBlocked: true,
        blockReason: reason,
        nextStep,
        hostBinary: hostBinaryMeta,
        totalCases: 0,
        passedCases: 0,
        failedCases: 0,
        errorCases: 0,
        notTestedCases: 0,
        results: [],
      },
      redactOpts,
    );
    writeFileSync(join(outDir, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`, "utf8");
    writeFileSync(join(outDir, "report.md"), redactLaserText(buildGeometryReportMd(summary), redactOpts), "utf8");
    console.error(`[laser-geometry] 未测（退出码 3）：${reason}`);
    return { exitCode: 3, summary, outDir };
  };

  // 前提 1：moss-host 可执行文件存在且非过期旧产物（M3）
  let hostExe;
  try {
    hostExe = opts.hostBin || resolveHostBinary(REPO_ROOT);
    if (!existsSync(hostExe)) throw new Error("指定的 moss-host 不存在");
  } catch (err) {
    return writeBlockedSummary(
      err?.message || "找不到 moss-host 可执行文件",
      "请先执行 cargo build -p moss-host --release 或 cargo build -p moss-host。",
    );
  }
  const freshness = inspectHostBinaryFreshness(hostExe, REPO_ROOT);
  const hostBinaryMeta = {
    relPath: freshness.relPath,
    builtAt: freshness.builtAt,
    fresh: freshness.fresh,
    newestSourceRel: freshness.newestSourceRel,
    newestSourceAt: freshness.newestSourceAt,
  };
  if (!freshness.fresh) {
    return writeBlockedSummary(freshness.reason, freshness.howToFix, hostBinaryMeta);
  }

  // 前提 2：真实浏览器可用性
  const browserCheck = detectPlaywrightBrowser();
  if (!browserCheck.available) {
    return writeBlockedSummary(browserCheck.reason, browserCheck.howToFix, hostBinaryMeta);
  }

  // 组装待测用例列表
  const targetCases = opts.svgFile
    ? [
        {
          id: `user_svg_${userSvgName.replace(/\.svg$/i, "").replace(/[^A-Za-z0-9._-]/g, "_")}`,
          category: "svg",
          title: `用户 SVG：${userSvgName}（${opts.style || "canvas"}）`,
          sourceLabel: userSvgName,
          vectorStyle: opts.style || "canvas",
          widthMm: opts.widthMm,
          svg: userSvgText,
        },
      ]
    : opts.cases.length > 0
      ? opts.cases.map((id) => BUILTIN_GEOMETRY_CASES.find((c) => c.id === id))
      : [...BUILTIN_GEOMETRY_CASES];

  mkdirSync(diffDir, { recursive: true });
  mkdirSync(gcodeDir, { recursive: true });

  const tempRuntimeDir = mkdtempSync(join(tmpdir(), "moss-geom-rt-"));
  const fullRedactOpts = defaultRedactOpts({
    runtimeDir: tempRuntimeDir,
    extraPaths: [outDir, REPO_ROOT, ...extraRedactPaths],
  });

  let host = null;
  let modServer = null;
  let browser = null;
  const cleanup = async () => {
    if (browser) {
      await browser.close().catch(() => {});
      browser = null;
    }
    if (modServer) {
      await modServer.close().catch(() => {});
      modServer = null;
    }
    if (host) {
      await host.stop().catch(() => {});
      host = null;
    }
    if (!opts.keepRuntime) {
      try { rmSync(tempRuntimeDir, { recursive: true, force: true }); } catch { /* ignore */ }
    }
  };
  const unregisterSignals = registerSignalCleanup(cleanup);

  try {
    // 启动 Chromium（如运行期报找不到可执行文件同样按 not_tested 退出 3）
    try {
      const req = createRequire(join(FRONTEND_DIR, "package.json"));
      const pw = process.env.PLAYWRIGHT_MODULE
        ? await import(pathToFileURL(process.env.PLAYWRIGHT_MODULE).href)
        : req("playwright");
      browser = await pw.chromium.launch({
        headless: true,
        ...(browserCheck.executablePath ? { executablePath: browserCheck.executablePath } : {}),
        ...(browserCheck.channel ? { channel: browserCheck.channel } : {}),
      });
    } catch (err) {
      await cleanup();
      return writeBlockedSummary(
        `无法启动 Playwright Chromium 浏览器：${err?.message || err}`,
        "请在 frontend/ 执行 npx playwright install chromium，或确认本机 Chrome/Edge 可用。",
      );
    }

    modServer = await startMinimalSvgModuleServer();
    host = await startIsolatedHost({
      exePath: hostExe,
      runtimeDir: tempRuntimeDir,
      enableProcessTrace: false,
    });

    // 若包含文字用例，准备同一系统字体与独立 SFNT buffer
    let fontInfo = null;
    if (targetCases.some((c) => c.category === "text")) {
      const found = findFontForGeometryTest("回R");
      if (found) {
        fontInfo = {
          fontPath: found.fontPath,
          sfntBase64: found.sfntBuffer.toString("base64"),
        };
      }
    }

    // 为每条并发通道开独立隔离 Page（默认并发 2，低内存不占满 16GB 机器）
    const laneCount = Math.min(DEFAULT_CONCURRENCY, targetCases.length);
    const contexts = [];
    const pages = [];
    for (let i = 0; i < laneCount; i += 1) {
      const context = await browser.newContext({ serviceWorkers: "block" });
      const page = await context.newPage();
      await page.goto(`${modServer.baseUrl}/`);
      contexts.push(context);
      pages.push(page);
    }

    const results = await runWithConcurrency(targetCases, laneCount, async (caseSpec, _idx, laneIdx) => {
      return runSingleCase(caseSpec, {
        baseUrl: host.baseUrl,
        page: pages[laneIdx],
        fontInfo,
        diffDir,
        gcodeDir,
        selfCheck: opts.selfCheck,
      });
    });

    for (const ctx of contexts) await ctx.close().catch(() => {});

    const safeResults = results.map((r) => redactLaserValue(r, fullRedactOpts));
    const passedCases = safeResults.filter((r) => r.status === "passed").length;
    const failedCases = safeResults.filter((r) => r.status === "failed").length;
    const errorCases = safeResults.filter((r) => r.status === "error").length;
    const notTestedCases = safeResults.filter((r) => r.status === "not_tested").length;

    let selfCheckSummary = null;
    if (opts.selfCheck) {
      const scCases = safeResults.map((r) => r.selfCheck).filter(Boolean);
      let expectedCatchCount = 0;
      let caughtCount = 0;
      let missedCount = 0;
      let skippedSymmetricCount = 0;
      const skippedSymmetricCases = [];
      for (const c of scCases) {
        if (c.symmetricX) skippedSymmetricCases.push(c.id);
        for (const o of Object.values(c.outcomes)) {
          if (o.status === "skipped_symmetric") {
            skippedSymmetricCount += 1;
          } else {
            expectedCatchCount += 1;
            if (o.status === "caught") caughtCount += 1;
            else missedCount += 1;
          }
        }
      }
      selfCheckSummary = {
        enabled: true,
        mutations: SELF_CHECK_PERTURBATIONS.map((m) => m.id),
        expectedCatchCount,
        caughtCount,
        missedCount,
        skippedSymmetricCount,
        skippedSymmetricCases,
        cases: scCases,
      };
    }

    let overallStatus = "passed";
    let exitCode = 0;
    if (errorCases > 0) {
      overallStatus = "error";
      exitCode = 1;
    } else if (failedCases > 0) {
      overallStatus = "failed";
      exitCode = 1;
    } else if (passedCases === 0) {
      overallStatus = "not_tested";
      exitCode = 3;
    } else if (notTestedCases > 0) {
      overallStatus = "failed";
      exitCode = 1;
    } else if (selfCheckSummary && (selfCheckSummary.missedCount > 0 || selfCheckSummary.expectedCatchCount === 0)) {
      overallStatus = "failed";
      exitCode = 1;
    }

    const summary = redactLaserValue(
      {
        schemaVersion: 1,
        runId,
        startedAt,
        finishedAt: new Date().toISOString(),
        durationMs: Date.now() - startedAtMs,
        status: overallStatus,
        precheckBlocked: false,
        blockReason: null,
        hostBinary: hostBinaryMeta,
        selfCheck: selfCheckSummary,
        totalCases: safeResults.length,
        passedCases,
        failedCases,
        errorCases,
        notTestedCases,
        results: safeResults,
      },
      fullRedactOpts,
    );

    const jsonl = `${safeResults.map((r) => JSON.stringify(r)).join("\n")}\n`;
    writeFileSync(join(outDir, "cases.jsonl"), jsonl, "utf8");
    writeFileSync(join(outDir, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`, "utf8");
    writeFileSync(join(outDir, "report.md"), redactLaserText(buildGeometryReportMd(summary), fullRedactOpts), "utf8");

    const scText = selfCheckSummary
      ? `；自检抓错 ${selfCheckSummary.caughtCount}/${selfCheckSummary.expectedCatchCount}（跳过对称 ${selfCheckSummary.skippedSymmetricCount}）`
      : "";
    console.log(
      `[laser-geometry] 完成：status=${overallStatus} 通过 ${passedCases}/${safeResults.length}（失败 ${failedCases}、出错 ${errorCases}、未测 ${notTestedCases}${scText}，耗时 ${summary.durationMs} ms）`,
    );
    for (const r of safeResults) {
      const icon = r.passed ? "PASS" : r.status === "not_tested" ? "SKIP" : "FAIL";
      console.log(`  [${icon}] ${r.id.padEnd(28)} (${r.elapsedMs} ms) ${r.diffFile || ""}${r.passed ? "" : ` — ${r.failures[0] || ""}`}`);
    }
    return { exitCode, summary, outDir };
  } finally {
    unregisterSignals();
    await cleanup();
  }
}

async function main() {
  try {
    const res = await runGeometryBench(process.argv.slice(2));
    process.exitCode = res.exitCode;
  } catch (err) {
    console.error(`[laser-geometry] ${err?.message || err}`);
    process.exitCode = Number.isInteger(err?.exitCode) ? err.exitCode : 1;
  }
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url))) {
  await main();
}

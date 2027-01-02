/**
 * SVG 矢量导入（2026-11-26；2026-11-28 r80 补齐 `<use>` / `<symbol>` 安全展开、`<text>` 提示与工作台直导）：
 * 把外部 SVG 转成画板里一个带矢量轮廓的图片元素。
 *
 * - 画布上显示的是清洗后的 SVG 原图（孔洞、颜色与设计软件一致），可拖动、缩放、旋转、翻转；
 * - 刀路用的是同一份轮廓：元素的 `customData.moss_vector`（版本 1），由后端 `sketch.rs::push_vector_image`
 *   放进元素框后按画板刻法（按画布颜色 / 轮廓 / 填充 / 切割）规划，不经过位图；
 * - 几何交给浏览器原生 SVG 引擎（变换、圆弧、单位、CSS 类样式都按标准算），在 Shadow DOM 里离屏测量，
 *   样式不会漏到应用界面；
 * - 安全：仅在内存中展开同文件 `#id` 引用的 `<use>` / `<symbol>`（受嵌套深度、展开元素总数与循环检测保护；
 *   外链、`data:`、`javascript:` 一律丢弃），展开后再按严格白名单清洗（只留图形元素与几何 / 样式属性，
 *   去掉脚本、事件属性、外链、`<image>`、`<foreignObject>`、`<text>` 等，`url(...)` 改纯色），清洗后才插入页面，
 *   且原始 SVG 绝不上传到后端目录。
 */

const SVG_NS = "http://www.w3.org/2000/svg";
const XLINK_NS = "http://www.w3.org/1999/xlink";
import { encodeSvgBase64DataUrl, sanitizeSceneFilesWith, sanitizeStyleText, sanitizeSvgElementAttr, sanitizeSvgStylesheet } from "./svgStyleSanitizer.js";
export { sanitizeStyleText };

export const SVG_IMPORT_LIMITS = Object.freeze({
  maxBytes: 5 * 1024 * 1024,
  /** 与后端 `MAX_VECTOR_IMAGE_POINTS` / `MAX_VECTOR_IMAGE_PATHS` 一致 */
  maxPoints: 400_000,
  maxPaths: 20_000,
  /** `<use>` 嵌套展开的最大深度（防恶意嵌套或循环） */
  maxUseDepth: 8,
  /** `<use>` 展开期间允许克隆的最大元素总数（防指数爆炸） */
  maxExpandedElements: 20_000,
  /** `<use>` 展开期间允许累计的几何与属性数据上限（字节，2 × maxBytes，防小文件大放大卡死界面） */
  maxExpandedBytes: 10 * 1024 * 1024,
  /** 测量前允许渲染几何元素的总几何数据上限（字节，覆盖 `d` / `points` 等） */
  maxGeometryBytes: 10 * 1024 * 1024,
  /** 测量前与展开期允许的总路径段数上限，防 `getTotalLength` / `getPointAtLength` 卡死主线程 */
  maxPathSegments: 250_000,
  /** 沿路径取点的间距（mm）；总点数超上限时自动放宽 */
  sampleStepMm: 0.05,
  /** 折线化后的简化容差（mm） */
  simplifyMm: 0.01,
});

export const SKIPPED_TEXT_GUIDANCE = "文字请在首页“写几个字”里重新写，或在设计软件里先把文字转成曲线再导出";

const MAX_SKIPPED_TEXT_SAMPLES = 3;
const MAX_SKIPPED_TEXT_EXCERPT_CHARS = 16;

const UNIT_MM = { "": 25.4 / 96, px: 25.4 / 96, mm: 1, cm: 10, in: 25.4, pt: 25.4 / 72, pc: 25.4 / 6, q: 0.25 };

/** SVG 长度（`100mm`、`3in`、`200`）换算成毫米；百分比、非正数或认不出的返回 null。 */
export function parseSvgLengthMm(value) {
  const match = /^\s*([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)\s*(px|mm|cm|in|pt|pc|q)?\s*$/i.exec(String(value ?? ""));
  if (!match) return null;
  const number = Number(match[1]);
  if (!Number.isFinite(number) || number <= 0) return null;
  return number * UNIT_MM[(match[2] || "").toLowerCase()];
}

/** 带符号的 SVG 坐标 / 尺寸换算为当前根 SVG 用户单位；不带单位直接按用户单位取值。 */
function parseSvgUserLength(value, unitMm, { requirePositive = false } = {}) {
  const match = /^\s*([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)\s*(px|mm|cm|in|pt|pc|q)?\s*$/i.exec(String(value ?? ""));
  if (!match) return null;
  const number = Number(match[1]);
  if (!Number.isFinite(number)) return null;
  if (requirePositive && number <= 0) return null;
  const unit = (match[2] || "").toLowerCase();
  if (!unit) return number;
  return (number * UNIT_MM[unit]) / (unitMm > 0 ? unitMm : UNIT_MM.px);
}

/** `viewBox="x y w h"`（逗号或空格分隔）；宽高须为正。 */
export function parseViewBox(value) {
  const parts = String(value ?? "")
    .trim()
    .split(/[\s,]+/)
    .filter(Boolean)
    .map(Number);
  if (parts.length !== 4 || parts.some((n) => !Number.isFinite(n)) || parts[2] <= 0 || parts[3] <= 0) return null;
  return { x: parts[0], y: parts[1], w: parts[2], h: parts[3] };
}

/**
 * 一个 SVG 用户单位等于多少毫米：有 viewBox 且宽 / 高带单位时按“物理宽度 ÷ viewBox 宽度”，
 * 否则按 CSS 像素（96 dpi，Inkscape、Figma、浏览器的约定）。
 */
export function svgUserUnitMm({ width, height, viewBox }) {
  const box = parseViewBox(viewBox);
  const widthMm = parseSvgLengthMm(width);
  const heightMm = parseSvgLengthMm(height);
  if (box) {
    if (widthMm) return widthMm / box.w;
    if (heightMm) return heightMm / box.h;
  }
  return UNIT_MM.px;
}

const ALLOWED_ELEMENTS = new Set(["svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "defs", "style", "title", "desc"]);
const GEOMETRY_ELEMENTS = new Set(["path", "rect", "circle", "ellipse", "line", "polyline", "polygon"]);
const EXPANDABLE_USE_TARGETS = new Set(["g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "symbol", "svg", "use"]);
const ALLOWED_ATTRS = new Set([
  "id", "class", "style", "transform", "d", "x", "y", "width", "height", "rx", "ry", "cx", "cy", "r",
  "x1", "y1", "x2", "y2", "points", "fill", "fill-rule", "fill-opacity", "stroke", "stroke-width",
  "stroke-opacity", "opacity", "display", "visibility", "viewBox", "preserveAspectRatio", "clip-rule",
]);
/** `<use>` / `<symbol>` 展开到 `<g>` 时继承的展示属性白名单（绝不放行事件或链接属性）。 */
const USE_STYLE_ATTRS = [
  "class", "style", "fill", "fill-rule", "fill-opacity", "stroke", "stroke-width",
  "stroke-opacity", "opacity", "display", "visibility", "clip-rule",
];
/** 设计软件常带、本来就不画出来的元素：去掉但不算“忽略了的图形” */
const SILENT_DROPS = new Set(["metadata", "namedview", "lineargradient", "radialgradient", "stop", "clippath", "mask", "pattern", "filter", "symbol", "marker", "sodipodi:namedview"]);

/** 清洗画板场景 `files` 中的 SVG data URL 并拦截外部 URL（非 SVG 位图保持不变）。 */
export function sanitizeSceneFiles(files, options = undefined) {
  return sanitizeSceneFilesWith(files, (text) => sanitizeSvgText(text, options));
}

function fmtTransformNumber(value) {
  const rounded = Math.round(value * 1e6) / 1e6;
  return Object.is(rounded, -0) ? "0" : String(rounded);
}

function combineTransforms(...parts) {
  return parts
    .map((part) => String(part ?? "").trim())
    .filter(Boolean)
    .join(" ");
}

function translateTransform(x, y) {
  if (Math.abs(x) <= 1e-9 && Math.abs(y) <= 1e-9) return "";
  return `translate(${fmtTransformNumber(x)} ${fmtTransformNumber(y)})`;
}

function copyAllowedAttrs(fromEl, toEl, allowList, { skipId = false } = {}) {
  for (const attr of Array.from(fromEl.attributes || [])) {
    const name = attr.name;
    if (skipId && name === "id") continue;
    if (!allowList.has(name)) continue;
    toEl.setAttribute(name, attr.value);
  }
}

const USE_STYLE_ATTR_SET = new Set(USE_STYLE_ATTRS);

function readUseHref(element) {
  const direct = element.getAttribute("href");
  if (direct !== null && direct !== "") return direct;
  if (typeof element.getAttributeNS === "function") {
    const nsVal = element.getAttributeNS(XLINK_NS, "href");
    if (nsVal !== null && nsVal !== "") return nsVal;
  }
  const prefixed = element.getAttribute("xlink:href");
  if (prefixed !== null && prefixed !== "") return prefixed;
  return "";
}

/** 解析 `<use>` 引用：仅放行同文件 `#id`，外链 / `data:` / `javascript:` 一律拒绝。 */
export function parseUseReference(rawHref) {
  const trimmed = String(rawHref ?? "").trim();
  if (!trimmed) return { kind: "missing", id: "" };
  const match = /^#([^\s#]+)$/.exec(trimmed);
  if (match) return { kind: "local", id: match[1] };
  return { kind: "external", id: "" };
}

/**
 * 计算 `<symbol>`（或被 `<use>` 引用的 `<svg>`）的 `viewBox` 缩放变换。
 * 默认按 `xMidYMid meet` 等比居中缩放；遇到非默认 `preserveAspectRatio` 时退化为默认并标记提示。
 */
export function computeSymbolViewBoxTransform({ viewBox, preserveAspectRatio, useWidth, useHeight, symbolWidth, symbolHeight }) {
  const box = parseViewBox(viewBox);
  if (!box) return { transform: "", parFallback: false };

  const rawPar = String(preserveAspectRatio ?? "")
    .trim()
    .replace(/\s+/g, " ")
    .replace(/^defer\s+/i, "");
  const parFallback = Boolean(rawPar && rawPar !== "xMidYMid meet" && rawPar !== "xMidYMid");

  const width = useWidth ?? symbolWidth ?? null;
  const height = useHeight ?? symbolHeight ?? null;

  let scale = 1;
  let offsetX = 0;
  let offsetY = 0;
  if (width !== null || height !== null) {
    const targetW = width !== null ? width : height * (box.w / box.h);
    const targetH = height !== null ? height : width * (box.h / box.w);
    scale = Math.min(targetW / box.w, targetH / box.h);
    offsetX = (targetW - box.w * scale) / 2;
    offsetY = (targetH - box.h * scale) / 2;
  }

  const parts = [];
  const offPart = translateTransform(offsetX, offsetY);
  if (offPart) parts.push(offPart);
  if (Math.abs(scale - 1) > 1e-9) parts.push(`scale(${fmtTransformNumber(scale)})`);
  const shiftPart = translateTransform(-box.x, -box.y);
  if (shiftPart) parts.push(shiftPart);

  return { transform: parts.join(" "), parFallback };
}

const GEOMETRY_PRIMITIVE_ATTRS = ["x", "y", "width", "height", "rx", "ry", "cx", "cy", "r", "x1", "y1", "x2", "y2"];
const PATH_CMD_NUMS = Object.freeze({
  H: 1, V: 1,
  M: 2, L: 2, T: 2,
  Q: 4, S: 4,
  C: 6,
  A: 7,
});

function isAsciiDigit(code) {
  return code >= 48 && code <= 57;
}

function advanceSvgNumber(text, start) {
  const len = text.length;
  let i = start;
  if (i < len && (text.charCodeAt(i) === 43 || text.charCodeAt(i) === 45)) i += 1;
  let hasDigits = false;
  while (i < len && isAsciiDigit(text.charCodeAt(i))) {
    hasDigits = true;
    i += 1;
  }
  if (i < len && text.charCodeAt(i) === 46) {
    i += 1;
    while (i < len && isAsciiDigit(text.charCodeAt(i))) {
      hasDigits = true;
      i += 1;
    }
  }
  if (!hasDigits) return start + 1;
  if (i < len && (text.charCodeAt(i) === 101 || text.charCodeAt(i) === 69)) {
    let exp = i + 1;
    if (exp < len && (text.charCodeAt(exp) === 43 || text.charCodeAt(exp) === 45)) exp += 1;
    const expStart = exp;
    while (exp < len && isAsciiDigit(text.charCodeAt(exp))) exp += 1;
    if (exp > expStart) i = exp;
  }
  return i;
}

/** 线性扫描估算 SVG `<path d="...">` 的路径段数（无正则回溯，覆盖隐式重复坐标参数）。 */
export function estimatePathSegments(d) {
  const text = String(d ?? "");
  const len = text.length;
  let segments = 0;
  let numsPerSeg = 0;
  let numsInCmd = 0;
  let i = 0;
  while (i < len) {
    const code = text.charCodeAt(i);
    if (code <= 32 || code === 44) {
      i += 1;
      continue;
    }
    if ((code >= 65 && code <= 90) || (code >= 97 && code <= 122)) {
      if (numsInCmd > 0) {
        segments += 1;
        numsInCmd = 0;
      }
      const cmd = text[i].toUpperCase();
      if (cmd === "Z") {
        segments += 1;
        numsPerSeg = 0;
      } else {
        numsPerSeg = PATH_CMD_NUMS[cmd] || 2;
      }
      i += 1;
      continue;
    }
    if (isAsciiDigit(code) || code === 46 || code === 43 || code === 45) {
      i = advanceSvgNumber(text, i);
      if (numsPerSeg > 0) {
        numsInCmd += 1;
        if (numsInCmd === numsPerSeg) {
          segments += 1;
          numsInCmd = 0;
        }
      }
      continue;
    }
    i += 1;
  }
  if (numsInCmd > 0) segments += 1;
  return segments;
}

function countSvgNumbers(text) {
  const str = String(text ?? "");
  const len = str.length;
  let count = 0;
  let i = 0;
  while (i < len) {
    const code = str.charCodeAt(i);
    if (isAsciiDigit(code) || code === 46 || code === 43 || code === 45) {
      const next = advanceSvgNumber(str, i);
      if (next > i) count += 1;
      i = Math.max(next, i + 1);
    } else {
      i += 1;
    }
  }
  return count;
}

function measureAttrBytes(element, allowList) {
  let bytes = 0;
  for (const attr of Array.from(element?.attributes || [])) {
    if (allowList && !allowList.has(attr.name)) continue;
    bytes += String(attr.name).length + String(attr.value ?? "").length + 4;
  }
  return bytes;
}

function measureElementGeometryMetrics(element, cache = null) {
  if (cache && cache.has(element)) return cache.get(element);
  const tag = String(element?.localName || "").toLowerCase();
  let geometryBytes = 0;
  let segments = 0;
  if (tag === "path") {
    const d = String(element.getAttribute("d") || "");
    geometryBytes = d.length;
    segments = estimatePathSegments(d);
  } else if (tag === "polyline" || tag === "polygon") {
    const pts = String(element.getAttribute("points") || "");
    geometryBytes = pts.length;
    segments = pts.trim() ? Math.max(1, Math.floor(countSvgNumbers(pts) / 2)) : 0;
  } else if (GEOMETRY_ELEMENTS.has(tag)) {
    for (const attr of GEOMETRY_PRIMITIVE_ATTRS) {
      const val = element.getAttribute(attr);
      if (val !== null) geometryBytes += String(val).length;
    }
    segments = 1;
  }
  const metrics = {
    geometryBytes,
    attrBytes: measureAttrBytes(element, ALLOWED_ATTRS),
    segments,
  };
  if (cache) cache.set(element, metrics);
  return metrics;
}

/** 测量前按总几何数据量与路径段数做预检，避免把超大展开图喂给 `getTotalLength` / `getPointAtLength` 卡死主线程。 */
export function checkSvgGeometryBudget(elements, limits = SVG_IMPORT_LIMITS) {
  const effectiveLimits = resolveSvgLimits(limits);
  let totalGeometryBytes = 0;
  let totalPathSegments = 0;
  for (const el of elements) {
    const m = measureElementGeometryMetrics(el);
    totalGeometryBytes += m.geometryBytes;
    totalPathSegments += m.segments;
  }
  if (totalGeometryBytes > effectiveLimits.maxGeometryBytes) {
    throw new Error(
      `SVG 几何数据太大（约 ${(totalGeometryBytes / 1024 / 1024).toFixed(1)} MB，上限 ${(effectiveLimits.maxGeometryBytes / 1024 / 1024).toFixed(1)} MB），请先在设计软件里简化路径`,
    );
  }
  if (totalPathSegments > effectiveLimits.maxPathSegments) {
    throw new Error(
      `SVG 路径段数太多（${totalPathSegments} 段，上限 ${effectiveLimits.maxPathSegments}），请先在设计软件里简化路径`,
    );
  }
  return { totalGeometryBytes, totalPathSegments };
}

function resolveSvgLimits(limits) {
  const merged = { ...SVG_IMPORT_LIMITS, ...(limits || {}) };
  if (limits?.maxBytes && limits.maxExpandedBytes === undefined) {
    merged.maxExpandedBytes = limits.maxBytes * 2;
  }
  if (limits?.maxBytes && limits.maxGeometryBytes === undefined) {
    merged.maxGeometryBytes = limits.maxBytes * 2;
  }
  return merged;
}

function consumeExpansionBudget(budget, limits, report, { elements = 1, bytes = 0, segments = 0 } = {}) {
  if (
    budget.exceeded
    || budget.count + elements > limits.maxExpandedElements
    || budget.bytes + bytes > limits.maxExpandedBytes
    || budget.segments + segments > limits.maxPathSegments
  ) {
    budget.exceeded = true;
    report.useDroppedLimit += 1;
    return false;
  }
  budget.count += elements;
  budget.bytes += bytes;
  budget.segments += segments;
  return true;
}

function createEmptyReport() {
  return {
    useExpanded: 0,
    useDroppedExternal: 0,
    useDroppedCycle: 0,
    useDroppedLimit: 0,
    useDroppedMissing: 0,
    preserveAspectRatioFallback: 0,
    expandedBytes: 0,
    expandedSegments: 0,
    skippedTextCount: 0,
    skippedTexts: [],
    dropped: {},
  };
}

function recordSkippedText(element, report) {
  report.skippedTextCount += 1;
  report.dropped.text = (report.dropped.text || 0) + 1;
  const raw = String(element?.textContent ?? "").replace(/\s+/g, " ").trim();
  if (!raw || report.skippedTexts.length >= MAX_SKIPPED_TEXT_SAMPLES) return;
  const chars = Array.from(raw);
  const excerpt = chars.length > MAX_SKIPPED_TEXT_EXCERPT_CHARS
    ? `${chars.slice(0, MAX_SKIPPED_TEXT_EXCERPT_CHARS).join("")}…`
    : raw;
  report.skippedTexts.push(excerpt);
}

function recordNonSilentDrop(element, report) {
  const tag = String(element?.localName || "");
  const key = String(element?.nodeName || tag).toLowerCase();
  if (!SILENT_DROPS.has(key) && !SILENT_DROPS.has(tag.toLowerCase())) {
    report.dropped[tag] = (report.dropped[tag] || 0) + 1;
  }
}

function indexSvgIds(root) {
  const idMap = new Map();
  const walk = (node) => {
    for (const child of Array.from(node.childNodes || [])) {
      if (child.nodeType !== 1) continue;
      if (child.namespaceURI === SVG_NS) {
        const id = String(child.getAttribute("id") || "").trim();
        if (id && !idMap.has(id)) idMap.set(id, child);
        walk(child);
      }
    }
  };
  const rootId = String(root.getAttribute("id") || "").trim();
  if (rootId) idMap.set(rootId, root);
  walk(root);
  return idMap;
}

function expandUseElement(useEl, ctx, depth, activeIds) {
  const { doc, idMap, unitMm, limits, budget, report } = ctx;
  const ref = parseUseReference(readUseHref(useEl));
  if (ref.kind === "external") {
    report.useDroppedExternal += 1;
    return null;
  }
  if (ref.kind !== "local") {
    report.useDroppedMissing += 1;
    return null;
  }
  const targetId = ref.id;
  if (activeIds.has(targetId)) {
    report.useDroppedCycle += 1;
    return null;
  }
  if (depth > limits.maxUseDepth || budget.exceeded) {
    report.useDroppedLimit += 1;
    return null;
  }
  const target = idMap.get(targetId);
  if (!target) {
    report.useDroppedMissing += 1;
    return null;
  }
  const targetTag = target.localName;
  if (targetTag === "text") {
    recordSkippedText(target, report);
    return null;
  }
  if (!EXPANDABLE_USE_TARGETS.has(targetTag)) {
    report.useDroppedMissing += 1;
    return null;
  }

  const ux = parseSvgUserLength(useEl.getAttribute("x"), unitMm) ?? 0;
  const uy = parseSvgUserLength(useEl.getAttribute("y"), unitMm) ?? 0;
  const wrapperTransform = combineTransforms(useEl.getAttribute("transform"), translateTransform(ux, uy));
  const wrapperBytes = measureAttrBytes(useEl, USE_STYLE_ATTR_SET) + (wrapperTransform ? wrapperTransform.length + 14 : 0);
  if (!consumeExpansionBudget(budget, limits, report, { elements: 1, bytes: wrapperBytes, segments: 0 })) {
    return null;
  }

  const wrapper = doc.createElementNS(SVG_NS, "g");
  copyAllowedAttrs(useEl, wrapper, USE_STYLE_ATTR_SET);
  if (wrapperTransform) wrapper.setAttribute("transform", wrapperTransform);

  const nextActive = new Set(activeIds);
  nextActive.add(targetId);

  if (targetTag === "use") {
    const inner = expandUseElement(target, ctx, depth + 1, nextActive);
    if (!inner) return null;
    wrapper.appendChild(inner);
    report.useExpanded += 1;
    return wrapper;
  }

  if (targetTag === "symbol" || targetTag === "svg") {
    const { transform: vbTransform, parFallback } = computeSymbolViewBoxTransform({
      viewBox: target.getAttribute("viewBox"),
      preserveAspectRatio: target.getAttribute("preserveAspectRatio"),
      useWidth: parseSvgUserLength(useEl.getAttribute("width"), unitMm, { requirePositive: true }),
      useHeight: parseSvgUserLength(useEl.getAttribute("height"), unitMm, { requirePositive: true }),
      symbolWidth: parseSvgUserLength(target.getAttribute("width"), unitMm, { requirePositive: true }),
      symbolHeight: parseSvgUserLength(target.getAttribute("height"), unitMm, { requirePositive: true }),
    });
    const symTransform = combineTransforms(target.getAttribute("transform"), vbTransform);
    const symBytes = measureAttrBytes(target, USE_STYLE_ATTR_SET) + (symTransform ? symTransform.length + 14 : 0);
    if (!consumeExpansionBudget(budget, limits, report, { elements: 1, bytes: symBytes, segments: 0 })) {
      return null;
    }
    const symGroup = doc.createElementNS(SVG_NS, "g");
    copyAllowedAttrs(target, symGroup, USE_STYLE_ATTR_SET);
    if (parFallback) report.preserveAspectRatioFallback += 1;
    if (symTransform) symGroup.setAttribute("transform", symTransform);

    const ok = copyChildrenExpandingUses(target, symGroup, ctx, depth + 1, nextActive);
    if (!ok) return null;
    wrapper.appendChild(symGroup);
    report.useExpanded += 1;
    return wrapper;
  }

  const cloned = cloneElementExpandingUses(target, ctx, depth + 1, nextActive);
  if (!cloned) return null;
  wrapper.appendChild(cloned);
  report.useExpanded += 1;
  return wrapper;
}

function cloneElementExpandingUses(sourceEl, ctx, depth, activeIds) {
  const { doc, limits, budget, report, metricsCache } = ctx;
  const metrics = measureElementGeometryMetrics(sourceEl, metricsCache);
  const bytes = Math.max(metrics.geometryBytes, metrics.attrBytes);
  if (!consumeExpansionBudget(budget, limits, report, { elements: 1, bytes, segments: metrics.segments })) {
    return null;
  }
  const cloned = doc.createElementNS(SVG_NS, sourceEl.localName);
  copyAllowedAttrs(sourceEl, cloned, ALLOWED_ATTRS, { skipId: true });
  const ok = copyChildrenExpandingUses(sourceEl, cloned, ctx, depth, activeIds);
  if (!ok) return null;
  return cloned;
}

function copyChildrenExpandingUses(sourceParent, destParent, ctx, depth, activeIds) {
  const { report, budget } = ctx;
  for (const child of Array.from(sourceParent.childNodes || [])) {
    if (child.nodeType !== 1) continue;
    if (child.namespaceURI !== SVG_NS) {
      recordNonSilentDrop(child, report);
      continue;
    }
    const tag = child.localName;
    if (tag === "defs" || tag === "symbol") continue;
    if (tag === "text") {
      recordSkippedText(child, report);
      continue;
    }
    if (tag === "use") {
      const expanded = expandUseElement(child, ctx, depth, activeIds);
      if (expanded) {
        destParent.appendChild(expanded);
      } else if (budget.exceeded) {
        return false;
      }
      continue;
    }
    if (!ALLOWED_ELEMENTS.has(tag)) {
      recordNonSilentDrop(child, report);
      continue;
    }
    if (tag === "style") continue;
    const clonedChild = cloneElementExpandingUses(child, ctx, depth, activeIds);
    if (!clonedChild) return false;
    destParent.appendChild(clonedChild);
  }
  return true;
}

function sumRenderedGeometry(root, metricsCache) {
  let bytes = 0;
  let segments = 0;
  const walk = (parent) => {
    for (const child of Array.from(parent.childNodes || [])) {
      if (child.nodeType !== 1 || child.namespaceURI !== SVG_NS) continue;
      const tag = child.localName;
      if (tag === "defs" || tag === "symbol" || tag === "use") continue;
      if (GEOMETRY_ELEMENTS.has(tag)) {
        const m = measureElementGeometryMetrics(child, metricsCache);
        bytes += m.geometryBytes;
        segments += m.segments;
      }
      walk(child);
    }
  };
  walk(root);
  return { bytes, segments };
}

function expandRenderedUses(root, ctx) {
  const walk = (parent, ancestorIds) => {
    for (const child of Array.from(parent.childNodes || [])) {
      if (child.nodeType !== 1) continue;
      if (child.namespaceURI !== SVG_NS) continue;
      const tag = child.localName;
      if (tag === "defs" || tag === "symbol") continue;
      if (tag === "use") {
        const expanded = expandUseElement(child, ctx, 1, ancestorIds);
        if (expanded) {
          parent.insertBefore(expanded, child);
        }
        child.remove();
        continue;
      }
      const childId = String(child.getAttribute("id") || "").trim();
      const nextAncestors = childId ? new Set([...ancestorIds, childId]) : ancestorIds;
      walk(child, nextAncestors);
    }
  };
  const rootId = String(root.getAttribute("id") || "").trim();
  walk(root, rootId ? new Set([rootId]) : new Set());
}

/**
 * 白名单清洗 SVG 文本（需要 `DOMParser` / `XMLSerializer`，浏览器里运行）。
 * 1. 先在内存中安全展开同文件 `#id` 的 `<use>` / `<symbol>`（深度、元素总数、几何字节、路径段数与循环均受控）；
 * 2. 再全树按白名单清洗，记录跳过 `<text>` 摘录与其他被忽略元素。
 * 返回 `{ svg, dropped, report }`。
 */
export function sanitizeSvgText(
  text,
  { DOMParserImpl = globalThis.DOMParser, XMLSerializerImpl = globalThis.XMLSerializer, limits = SVG_IMPORT_LIMITS } = {},
) {
  const effectiveLimits = resolveSvgLimits(limits);
  const doc = new DOMParserImpl().parseFromString(String(text ?? ""), "image/svg+xml");
  const root = doc.documentElement;
  if (!root || doc.getElementsByTagName("parsererror").length > 0 || root.localName !== "svg") {
    throw new Error("这个文件不是有效的 SVG，打不开");
  }
  const unitMm = svgUserUnitMm({
    width: root.getAttribute("width"),
    height: root.getAttribute("height"),
    viewBox: root.getAttribute("viewBox"),
  });
  const report = createEmptyReport();
  const idMap = indexSvgIds(root);
  const metricsCache = new Map();
  const baseGeometry = sumRenderedGeometry(root, metricsCache);
  const budget = { count: 0, bytes: baseGeometry.bytes, segments: baseGeometry.segments, exceeded: false };

  // 阶段 1：安全展开渲染树里的同文件 <use> / <symbol>
  expandRenderedUses(root, { doc, idMap, unitMm, limits: effectiveLimits, budget, report, metricsCache });
  report.expandedBytes = Math.max(0, budget.bytes - baseGeometry.bytes);
  report.expandedSegments = Math.max(0, budget.segments - baseGeometry.segments);

  // 阶段 2：全树严格白名单清洗（展开后的全部元素同样过白名单）
  const clean = (element, { insideDefs = false } = {}) => {
    for (const attr of Array.from(element.attributes || [])) {
      const name = attr.name;
      if (!ALLOWED_ATTRS.has(name)) {
        element.removeAttribute(name);
        continue;
      }
      sanitizeSvgElementAttr(element, name, attr.value);
    }
    for (const child of Array.from(element.childNodes || [])) {
      if (child.nodeType === 8 || child.nodeType === 7) {
        child.remove();
        continue;
      }
      if (child.nodeType !== 1) {
        // 文本只留在 <style> 里
        if (element.localName !== "style") child.remove();
        continue;
      }
      const tag = child.localName;
      if (tag === "text" && child.namespaceURI === SVG_NS) {
        if (!insideDefs) recordSkippedText(child, report);
        child.remove();
        continue;
      }
      if (!ALLOWED_ELEMENTS.has(tag) || child.namespaceURI !== SVG_NS) {
        // <defs> 里未被引用的模板 <use> 直接移除，不误报为可见图形被丢弃
        if (!(insideDefs && tag === "use" && child.namespaceURI === SVG_NS)) {
          recordNonSilentDrop(child, report);
        }
        child.remove();
        continue;
      }
      if (tag === "style") {
        const cleaned = sanitizeSvgStylesheet(child.textContent);
        if (!cleaned) { child.remove(); continue; }
        child.textContent = cleaned;
        for (const attr of Array.from(child.attributes || [])) child.removeAttribute(attr.name);
        continue;
      }
      clean(child, { insideDefs: insideDefs || tag === "defs" });
    }
  };
  clean(root, { insideDefs: false });

  const totalUseDropped =
    report.useDroppedExternal + report.useDroppedCycle + report.useDroppedLimit + report.useDroppedMissing;
  if (totalUseDropped > 0) {
    report.dropped.use = (report.dropped.use || 0) + totalUseDropped;
  }

  root.setAttribute("xmlns", SVG_NS);
  return { svg: new XMLSerializerImpl().serializeToString(root), dropped: report.dropped, report };
}

/** 按相邻采样点的跳变拆子路径（`getPointAtLength` 跨过 moveto 时坐标会跳）。 */
export function splitAtJumps(points, maxGap) {
  const out = [];
  let current = [];
  for (const point of points) {
    const last = current[current.length - 1];
    if (last && Math.hypot(point[0] - last[0], point[1] - last[1]) > maxGap) {
      if (current.length > 0) out.push(current);
      current = [];
    }
    current.push(point);
  }
  if (current.length > 0) out.push(current);
  return out;
}

function perpendicularDistance(p, a, b) {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const len = Math.hypot(dx, dy);
  if (len < 1e-12) return Math.hypot(p[0] - a[0], p[1] - a[1]);
  return Math.abs(dy * p[0] - dx * p[1] + b[0] * a[1] - b[1] * a[0]) / len;
}

/** Ramer–Douglas–Peucker 折线简化（迭代实现，长路径不爆栈）；首尾点保留。 */
export function simplifyPolyline(points, tolerance) {
  if (points.length <= 2) return points.slice();
  const keep = new Uint8Array(points.length);
  keep[0] = 1;
  keep[points.length - 1] = 1;
  const stack = [[0, points.length - 1]];
  while (stack.length > 0) {
    const [start, end] = stack.pop();
    let maxDistance = -1;
    let index = -1;
    for (let i = start + 1; i < end; i += 1) {
      const d = perpendicularDistance(points[i], points[start], points[end]);
      if (d > maxDistance) {
        maxDistance = d;
        index = i;
      }
    }
    if (index !== -1 && maxDistance > tolerance) {
      keep[index] = 1;
      stack.push([start, index], [index, end]);
    }
  }
  return points.filter((_, i) => keep[i]);
}

export function signedArea(ring) {
  let sum = 0;
  for (let i = 0; i < ring.length; i += 1) {
    const [x1, y1] = ring[i];
    const [x2, y2] = ring[(i + 1) % ring.length];
    sum += x1 * y2 - x2 * y1;
  }
  return sum / 2;
}

function pointInRing([x, y], ring) {
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i, i += 1) {
    const [xi, yi] = ring[i];
    const [xj, yj] = ring[j];
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
  }
  return inside;
}

/**
 * 奇偶规则（`fill-rule: evenodd`）换成等价的方向：按嵌套层数，偶数层逆时针、奇数层顺时针，
 * 后端统一按非零规则填充即可得到同样的孔洞。
 */
export function orientForEvenOdd(rings) {
  return rings.map((ring, i) => {
    const probe = ring[0];
    let depth = 0;
    rings.forEach((other, j) => {
      if (j !== i && other.length >= 3 && pointInRing(probe, other)) depth += 1;
    });
    const wantPositive = depth % 2 === 0;
    const positive = signedArea(ring) > 0;
    return positive === wantPositive ? ring : ring.slice().reverse();
  });
}

/** 由采样得到的子路径（已是毫米坐标）整理成一个图形：填充图形的子路径一律闭合；开放线只在描边时保留。 */
export function shapeFromSubpaths(subpaths, { fill, stroke, evenOdd, closeGap, ...paint }) {
  const rings = [];
  const open = [];
  for (const sub of subpaths) {
    if (sub.length < 2) continue;
    const first = sub[0];
    const last = sub[sub.length - 1];
    const closed = sub.length >= 3 && Math.hypot(first[0] - last[0], first[1] - last[1]) <= closeGap;
    if ((closed || fill) && sub.length >= 3) {
      const ring = closed ? sub.slice(0, -1) : sub.slice();
      if (ring.length >= 3 && Math.abs(signedArea(ring)) > 1e-9) rings.push(ring);
      else if (stroke) open.push(sub);
    } else if (stroke) {
      open.push(sub);
    }
  }
  return { rings: evenOdd ? orientForEvenOdd(rings) : rings, open, fill, stroke, ...paint };
}

const round = (value) => Math.round(value * 1000) / 1000;

/**
 * 把所有图形平移到左上角为原点，生成 `customData.moss_vector`。没有可刻图形时返回 null。
 * 坐标保留 3 位小数（微米级），闭合环首尾补成同一点。`margin` 是四周给线条粗细留的空（见 `strokeMargins`），
 * 一并算进 `size`，轮廓在框里的位置随之错开，刀路尺寸不变。
 */
export function buildVectorData(shapes, margin = { left: 0, top: 0, right: 0, bottom: 0 }) {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const shape of shapes) {
    for (const line of [...shape.rings, ...shape.open]) {
      for (const [x, y] of line) {
        if (x < minX) minX = x;
        if (y < minY) minY = y;
        if (x > maxX) maxX = x;
        if (y > maxY) maxY = y;
      }
    }
  }
  if (!Number.isFinite(minX)) return null;
  const move = (line) => line.map(([x, y]) => [round(x - minX + margin.left), round(y - minY + margin.top)]);
  const paths = shapes
    .filter((shape) => shape.rings.length > 0 || shape.open.length > 0)
    .map((shape) => ({
      rings: shape.rings.map((ring) => {
        const moved = move(ring);
        moved.push(moved[0].slice());
        return moved;
      }),
      open: shape.open.map(move),
      fill: Boolean(shape.fill),
      stroke: Boolean(shape.stroke),
      // 白色表示不刻：后端据此把它盖住的内容扣掉
      ...(shape.fill && shape.fillWhite ? { fill_white: true } : {}),
      ...(shape.stroke && shape.strokeWhite ? { stroke_white: true, stroke_width: round(shape.strokeWidthMm) } : {}),
    }));
  return {
    version: 1,
    size: [round(maxX - minX + margin.left + margin.right), round(maxY - minY + margin.top + margin.bottom)],
    paths,
  };
}

/** 导入图形在画布上的最小边长（mm）：一条横线也要有可见的高度；与元素框、显示 SVG 一致。 */
export const MIN_VECTOR_IMAGE_MM = 0.25;

/** 图形集合的外框（mm）。 */
export function shapesBounds(shapes) {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const shape of shapes) {
    for (const line of [...shape.rings, ...shape.open]) {
      for (const [x, y] of line) {
        minX = Math.min(minX, x);
        minY = Math.min(minY, y);
        maxX = Math.max(maxX, x);
        maxY = Math.max(maxY, y);
      }
    }
  }
  return { minX, minY, maxX, maxY };
}

/**
 * 描边往轮廓外多画多少（mm）。图片元素只显示框内的部分，框只贴着轮廓时，最外侧的线会被裁掉一半，
 * 转图片雕刻时也就真的少刻。尖角按 SVG 的斜接规则伸得更远，超过 `miterLimit` 时浏览器改成平角。
 */
function strokeMargins(shapes) {
  const box = shapesBounds(shapes);
  const ink = { ...box };
  for (const shape of shapes) {
    if (!shape.stroke) continue;
    const half = (shape.strokeWidthMm || 0) / 2 + 0.1; // 折线简化与抗锯齿的误差
    const grow = (line, closed) => line.forEach(([x, y], i) => {
      const prev = line[i - 1] || (closed ? line[line.length - 1] : null);
      const next = line[i + 1] || (closed ? line[0] : null);
      let reach = half * Math.SQRT2;
      if (prev && next) {
        const turn = Math.abs(Math.atan2(prev[1] - y, prev[0] - x) - Math.atan2(next[1] - y, next[0] - x));
        const ratio = 1 / Math.max(Math.sin(turn / 2), 1e-6);
        reach = half * (ratio <= (shape.miterLimit ?? 1) ? ratio : 1);
      }
      ink.minX = Math.min(ink.minX, x - reach);
      ink.minY = Math.min(ink.minY, y - reach);
      ink.maxX = Math.max(ink.maxX, x + reach);
      ink.maxY = Math.max(ink.maxY, y + reach);
    });
    shape.rings.forEach((line) => grow(line, true));
    shape.open.forEach((line) => grow(line, false));
  }
  return { left: box.minX - ink.minX, top: box.minY - ink.minY, right: ink.maxX - box.maxX, bottom: ink.maxY - box.maxY };
}

/** 改写根元素的 viewBox / 宽高，让 SVG 正好显示给定的用户坐标框。 */
function cropSvgText(svgText, { x, y, w, h, widthMm, heightMm }, { DOMParserImpl = globalThis.DOMParser, XMLSerializerImpl = globalThis.XMLSerializer } = {}) {
  const doc = new DOMParserImpl().parseFromString(svgText, "image/svg+xml");
  const root = doc.documentElement;
  const fmt = (n) => String(Math.round(n * 1e6) / 1e6);
  root.setAttribute("viewBox", `${fmt(x)} ${fmt(y)} ${fmt(w)} ${fmt(h)}`);
  root.setAttribute("width", `${fmt(widthMm)}mm`);
  root.setAttribute("height", `${fmt(heightMm)}mm`);
  root.setAttribute("preserveAspectRatio", "none");
  return new XMLSerializerImpl().serializeToString(root);
}

export function countVectorPoints(data) {
  return (data?.paths || []).reduce(
    (sum, path) => sum + [...path.rings, ...path.open].reduce((n, line) => n + line.length, 0),
    0,
  );
}

function visiblePaint(value) {
  const paint = String(value ?? "").trim().toLowerCase();
  if (!paint || paint === "none" || paint === "transparent") return false;
  if (/^rgba\(.*,\s*0(\.0+)?\s*\)$/.test(paint)) return false;
  return true;
}

/** 计算后的颜色（`rgb(…)` / `rgba(…)`）是不是白色：三个通道都大于 245，与后端 `sketch.rs::paint` 一致。 */
export function isWhitePaint(value) {
  const rgb = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)/.exec(String(value ?? "").trim().toLowerCase());
  return Boolean(rgb) && rgb.slice(1, 4).every((channel) => Number(channel) > 245);
}

/**
 * 在浏览器里测量清洗后的 SVG：每个图形元素沿路径取点、套上累计变换、换算成毫米并简化。
 * 返回 `{ data, sizeMm, ignored, report, svg }`。
 */
export function extractSvgVectors(svgText, { document: doc = globalThis.document, limits = SVG_IMPORT_LIMITS } = {}) {
  const effectiveLimits = resolveSvgLimits(limits);
  if (String(svgText ?? "").length > effectiveLimits.maxBytes) {
    throw new Error(`SVG 文件太大（上限 ${Math.round(effectiveLimits.maxBytes / 1024 / 1024)} MB），请先在设计软件里简化`);
  }
  const { svg, dropped, report } = sanitizeSvgText(svgText, { limits: effectiveLimits });
  const host = doc.createElement("div");
  host.setAttribute("aria-hidden", "true");
  // 不能用 visibility:hidden：会被子元素继承，图形全被当成“隐藏”跳过
  host.style.cssText = "position:fixed;left:-100000px;top:0;width:10px;height:10px;overflow:hidden;opacity:0;pointer-events:none;";
  doc.body.appendChild(host);
  try {
    const shadow = host.attachShadow({ mode: "closed" });
    const holder = doc.createElement("div");
    shadow.appendChild(holder);
    const parsedDoc = new globalThis.DOMParser().parseFromString(svg, "image/svg+xml");
    const parsedRoot = parsedDoc.documentElement;
    if (!parsedRoot || parsedDoc.getElementsByTagName("parsererror").length > 0 || parsedRoot.localName !== "svg") {
      throw new Error("这个文件不是有效的 SVG，打不开");
    }
    const root = doc.importNode(parsedRoot, true);
    holder.appendChild(root);
    const unitMm = svgUserUnitMm({
      width: root.getAttribute("width"),
      height: root.getAttribute("height"),
      viewBox: root.getAttribute("viewBox"),
    });
    // 让视口像素正好等于 viewBox 用户单位，getCTM() 即“元素 → 用户单位”的变换
    const box = parseViewBox(root.getAttribute("viewBox"));
    if (box) {
      root.setAttribute("width", String(box.w));
      root.setAttribute("height", String(box.h));
      root.setAttribute("preserveAspectRatio", "none");
    }
    const elements = Array.from(root.querySelectorAll(Array.from(GEOMETRY_ELEMENTS).join(","))).filter(
      (el) => !el.closest("defs"),
    );
    if (elements.length > effectiveLimits.maxPaths) {
      throw new Error(`SVG 图形太多（${elements.length} 个，上限 ${effectiveLimits.maxPaths}），请先在设计软件里合并或简化`);
    }
    checkSvgGeometryBudget(elements, effectiveLimits);
    const measured = [];
    let totalLengthMm = 0;
    for (const el of elements) {
      const style = globalThis.getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden" || Number(style.opacity) === 0) continue;
      const fill = visiblePaint(style.fill) && Number(style.fillOpacity) !== 0;
      const stroke = visiblePaint(style.stroke) && Number(style.strokeOpacity) !== 0 && parseFloat(style.strokeWidth) !== 0;
      if (!fill && !stroke) continue;
      const matrix = el.getCTM();
      if (!matrix) continue;
      const length = el.getTotalLength();
      if (!(length > 0)) continue;
      // 变换后的最大伸缩倍数，换算采样间距
      const stretch = Math.max(Math.hypot(matrix.a, matrix.b), Math.hypot(matrix.c, matrix.d)) || 1;
      totalLengthMm += length * stretch * unitMm;
      measured.push({
        el,
        matrix,
        length,
        stretch,
        paint: {
          fill,
          stroke,
          evenOdd: style.fillRule === "evenodd",
          fillWhite: isWhitePaint(style.fill),
          strokeWhite: isWhitePaint(style.stroke),
          strokeWidthMm: (parseFloat(style.strokeWidth) || 0) * stretch * unitMm,
          miterLimit: style.strokeLinejoin === "miter" ? Number(style.strokeMiterlimit) : 1,
        },
      });
    }
    const stepMm = Math.max(effectiveLimits.sampleStepMm, totalLengthMm / (effectiveLimits.maxPoints * 0.9));
    const shapes = [];
    for (const { el, matrix, length, stretch, paint } of measured) {
      const stepUser = stepMm / (stretch * unitMm);
      const count = Math.max(2, Math.ceil(length / stepUser));
      const points = [];
      for (let i = 0; i <= count; i += 1) {
        const p = el.getPointAtLength((length * i) / count);
        points.push([(matrix.a * p.x + matrix.c * p.y + matrix.e) * unitMm, (matrix.b * p.x + matrix.d * p.y + matrix.f) * unitMm]);
      }
      const gap = stepMm * 1.5 + 1e-6;
      const subpaths = splitAtJumps(points, gap).map((sub) => simplifyPolyline(sub, effectiveLimits.simplifyMm));
      shapes.push(shapeFromSubpaths(subpaths, { ...paint, closeGap: gap }));
    }
    const margin = strokeMargins(shapes);
    const data = buildVectorData(shapes, margin);
    if (!data) {
      const extra = ignoredSummary(dropped, report);
      throw new Error(
        extra
          ? `SVG 里没有可刻的图形（${extra}）`
          : "SVG 里没有可刻的图形（路径没有填充也没有描边，或文字没有转曲）",
      );
    }
    if (countVectorPoints(data) > effectiveLimits.maxPoints) {
      throw new Error(`SVG 轮廓点数超过 ${effectiveLimits.maxPoints}，请先在设计软件里简化路径`);
    }
    // 显示用的 SVG 裁到图形外框加线条粗细：画布上的图片与刀路轮廓按同一个框对齐（原画幅四周留白不能算进去）
    const bounds = shapesBounds(shapes);
    const widthMm = Math.max(data.size[0], MIN_VECTOR_IMAGE_MM);
    const heightMm = Math.max(data.size[1], MIN_VECTOR_IMAGE_MM);
    const cropped = cropSvgText(svg, {
      x: (bounds.minX - margin.left) / unitMm + (box ? box.x : 0),
      y: (bounds.minY - margin.top) / unitMm + (box ? box.y : 0),
      w: widthMm / unitMm,
      h: heightMm / unitMm,
      widthMm,
      heightMm,
    });
    const sizeMm = { width: round(bounds.maxX - bounds.minX), height: round(bounds.maxY - bounds.minY) };
    return { data, sizeMm, ignored: dropped, report, svg: cropped };
  } finally {
    host.remove();
  }
}

const IGNORED_LABEL = { image: "位图", use: "引用图形 <use>", foreignObject: "嵌入网页", script: "脚本", a: "链接" };

function isStructuredReport(value) {
  return Boolean(
    value
    && typeof value === "object"
    && ("useExpanded" in value || "useDroppedExternal" in value || "skippedTextCount" in value || "skippedTexts" in value),
  );
}

/**
 * 统一 SVG 导入结果提示（r80）：区分
 * - 已展开的复用图形 N 个
 * - 因外部链接 / 超限 / 循环（/ 目标缺失）丢弃 N 个
 * - 跳过文字 N 段（带内容摘录与工作台『矢量文字』/ 转曲引导）
 * - 其他被忽略的标签
 * 兼容旧调用 `ignoredSummary(dropped)` 与新调用 `ignoredSummary(dropped, report)` / `ignoredSummary(report)`。
 */
export function ignoredSummary(ignoredOrReport, maybeReport = null) {
  const report = isStructuredReport(maybeReport)
    ? maybeReport
    : isStructuredReport(ignoredOrReport)
      ? ignoredOrReport
      : null;
  const dropped = report ? (report.dropped || (ignoredOrReport !== report ? ignoredOrReport : {}) || {}) : (ignoredOrReport || {});
  const sections = [];

  if (report?.useExpanded > 0) {
    sections.push(`已展开的复用图形 ${report.useExpanded} 个`);
  }

  if (report) {
    const reasons = [];
    if (report.useDroppedExternal > 0) reasons.push("外部链接");
    if (report.useDroppedLimit > 0) reasons.push("超限");
    if (report.useDroppedCycle > 0) reasons.push("循环");
    if (report.useDroppedMissing > 0) reasons.push("目标缺失");
    const totalUseDropped =
      (report.useDroppedExternal || 0)
      + (report.useDroppedLimit || 0)
      + (report.useDroppedCycle || 0)
      + (report.useDroppedMissing || 0);
    if (totalUseDropped > 0) {
      sections.push(`因${reasons.join(" / ")}丢弃 ${totalUseDropped} 个`);
    }
    if (report.preserveAspectRatioFallback > 0) {
      sections.push(`非默认缩放对齐已按默认居中处理 ${report.preserveAspectRatioFallback} 个`);
    }
  }

  const textCount = report ? (report.skippedTextCount || 0) : (Number(dropped.text) || 0);
  if (textCount > 0) {
    const samples = Array.isArray(report?.skippedTexts) ? report.skippedTexts.filter(Boolean) : [];
    const excerptPart = samples.length > 0
      ? `${samples.map((s) => `「${s}」`).join("、")}${textCount > samples.length ? "等" : ""}；`
      : "";
    sections.push(`跳过文字 ${textCount} 段（${excerptPart}${SKIPPED_TEXT_GUIDANCE}）`);
  }

  const otherParts = Object.entries(dropped)
    .filter(([tag, n]) => n > 0 && tag !== "text" && !(report && tag === "use"))
    .map(([tag, n]) => `${IGNORED_LABEL[tag] || `<${tag}>`} ${n} 个`);
  if (otherParts.length > 0) {
    sections.push(`已忽略：${otherParts.join("、")}`);
  }

  return sections.join("；");
}

/** 导入 SVG 后的提示：画布上只说一句，`lost` 是没能导入、需要用户另外处理的内容（没有时为空）。 */
export function svgImportNotice({ name, ignored, report }) {
  const lost = Object.values(report?.dropped || ignored || {}).some((n) => n > 0) || report?.skippedTextCount > 0;
  return { status: `已导入 ${name}`, lost: lost ? ignoredSummary(ignored, report) : "" };
}

/** 判断所选文件是否为 SVG 矢量图（不走后端位图上传）。 */
export function isSvgFile(file) {
  if (!file) return false;
  if (/\.svg$/i.test(String(file.name || ""))) return true;
  return String(file.type || "").toLowerCase() === "image/svg+xml";
}

/** 工作台 → 创作画板的内存矢量移交（不写 localStorage，也不上传原始 SVG 到后端）。 */
export const DRAW_VECTOR_EVENT = "moss:draw-vector";
let pendingDrawVector = null;

export function offerDrawVector(payload) {
  pendingDrawVector = payload && payload.data && typeof payload.svg === "string" ? payload : null;
  if (pendingDrawVector && typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
    window.dispatchEvent(new CustomEvent(DRAW_VECTOR_EVENT));
  }
}

export function takeDrawVector() {
  const out = pendingDrawVector;
  pendingDrawVector = null;
  return out;
}

/**
 * 工作台图片入口收到 `.svg` 时的本地矢量导入路由（r80）：
 * 仅在前端解析清洗并通过内存移交给创作画板，绝不调用 `/api/upload` 存盘原始 SVG。
 */
export async function handleWorkbenchSvgFile(
  file,
  {
    extractSvg = extractSvgVectors,
    offerVector = offerDrawVector,
    onNavigate = null,
    addLog = null,
    alert = null,
    limits = SVG_IMPORT_LIMITS,
  } = {},
) {
  if (!isSvgFile(file)) return { handled: false };
  try {
    if (Number(file.size) > limits.maxBytes) {
      throw new Error(`SVG 文件太大（上限 ${Math.round(limits.maxBytes / 1024 / 1024)} MB），请先在设计软件里简化`);
    }
    addLog?.("FILE", `正在本地解析 SVG 矢量图: ${file.name}...`, "info");
    const text = await file.text();
    const parsed = extractSvg(text, { limits });
    offerVector({
      name: file.name || "import.svg",
      data: parsed.data,
      sizeMm: parsed.sizeMm,
      ignored: parsed.ignored,
      report: parsed.report,
      svg: parsed.svg,
      fromWorkbench: true,
    });
    const detail = ignoredSummary(parsed.ignored, parsed.report);
    const sizeText = `${parsed.sizeMm.width.toFixed(1)} × ${parsed.sizeMm.height.toFixed(1)} mm`;
    addLog?.(
      "FILE",
      `已解析 SVG 矢量图 ${file.name}（${sizeText}${detail ? `；${detail}` : ""}），已转入创作画板按矢量规划`,
      detail ? "warn" : "ok",
    );
    onNavigate?.("/draw");
    return { handled: true, ok: true, parsed };
  } catch (error) {
    const msg = error?.message || String(error);
    addLog?.("FILE", `SVG 导入失败: ${msg}`, "error");
    alert?.(msg, { title: "无法导入 SVG 矢量图", tone: "warning" });
    return { handled: true, ok: false, error: msg };
  }
}

/** 画布单位：导入时 1 mm 放成多少画布像素（只影响画布上的显示大小，成品尺寸由“宽 / 高”决定）。 */
export const SVG_CANVAS_PX_PER_MM = 4;

/** 是否为带矢量轮廓的导入 SVG 图片元素（这类图片矢量模式可刻，不算位图）。 */
export function isVectorImageElement(element) {
  return Boolean(element && element.type === "image" && element.customData?.moss_vector?.version === 1);
}

/** 清洗后的 SVG 文本转 data URL（画布显示用）。 */
export const svgDataUrl = encodeSvgBase64DataUrl;

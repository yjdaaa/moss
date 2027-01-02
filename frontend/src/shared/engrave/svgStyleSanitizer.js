// SVG 样式与展示属性严格白名单清洗（仅保留激光矢量测量与显示实际用到的属性和值）。
// 优先调用浏览器原生 CSSOM（Constructable CSSStyleSheet + 惰性离线文档声明解析，不触发网络请求）；
// 在无浏览器 CSSOM 的环境（如 Node 单测）退回 fail-closed 字符串层解析，凡含反斜杠转义一律丢弃。

const SVG_NS = "http://www.w3.org/2000/svg";

const CSS_NAMED_COLORS = new Set([
  "aliceblue", "antiquewhite", "aqua", "aquamarine", "azure", "beige", "bisque", "black", "blanchedalmond", "blue",
  "blueviolet", "brown", "burlywood", "cadetblue", "chartreuse", "chocolate", "coral", "cornflowerblue", "cornsilk",
  "crimson", "cyan", "darkblue", "darkcyan", "darkgoldenrod", "darkgray", "darkgreen", "darkgrey", "darkkhaki",
  "darkmagenta", "darkolivegreen", "darkorange", "darkorchid", "darkred", "darksalmon", "darkseagreen",
  "darkslateblue", "darkslategray", "darkslategrey", "darkturquoise", "darkviolet", "deeppink", "deepskyblue",
  "dimgray", "dimgrey", "dodgerblue", "firebrick", "floralwhite", "forestgreen", "fuchsia", "gainsboro", "ghostwhite",
  "gold", "goldenrod", "gray", "green", "greenyellow", "grey", "honeydew", "hotpink", "indianred", "indigo", "ivory",
  "khaki", "lavender", "lavenderblush", "lawngreen", "lemonchiffon", "lightblue", "lightcoral", "lightcyan",
  "lightgoldenrodyellow", "lightgray", "lightgreen", "lightgrey", "lightpink", "lightsalmon", "lightseagreen",
  "lightskyblue", "lightslategray", "lightslategrey", "lightsteelblue", "lightyellow", "lime", "limegreen", "linen",
  "magenta", "maroon", "mediumaquamarine", "mediumblue", "mediumorchid", "mediumpurple", "mediumseagreen",
  "mediumslateblue", "mediumspringgreen", "mediumturquoise", "mediumvioletred", "midnightblue", "mintcream",
  "mistyrose", "moccasin", "navajowhite", "navy", "oldlace", "olive", "olivedrab", "orange", "orangered", "orchid",
  "palegoldenrod", "palegreen", "paleturquoise", "palevioletred", "papayawhip", "peachpuff", "peru", "pink", "plum",
  "powderblue", "purple", "rebeccapurple", "red", "rosybrown", "royalblue", "saddlebrown", "salmon", "sandybrown",
  "seagreen", "seashell", "sienna", "silver", "skyblue", "slateblue", "slategray", "slategrey", "snow", "springgreen",
  "steelblue", "tan", "teal", "thistle", "tomato", "turquoise", "violet", "wheat", "white", "whitesmoke", "yellow",
  "yellowgreen", "transparent", "currentcolor",
]);

/** 仅放行 SVG 矢量测量与画布显示实际读取的 CSS 属性，其余（background、filter、clip-path、cursor、--* 等）一律丢弃。 */
export const ALLOWED_CSS_PROPERTIES = new Set([
  "fill", "stroke", "color",
  "fill-opacity", "stroke-opacity", "opacity",
  "fill-rule", "clip-rule",
  "stroke-width", "stroke-linejoin", "stroke-linecap", "stroke-miterlimit", "stroke-dasharray", "stroke-dashoffset",
  "display", "visibility",
  "transform", "transform-origin", "transform-box",
]);

export const SANITIZED_PRESENTATION_ATTRS = new Set([
  "fill", "stroke", "fill-rule", "clip-rule",
  "fill-opacity", "stroke-opacity", "opacity",
  "stroke-width", "stroke-linejoin", "stroke-linecap", "stroke-miterlimit", "stroke-dasharray", "stroke-dashoffset",
  "display", "visibility", "transform",
]);

const KEYWORD_WHITELIST = Object.freeze({
  "fill-rule": new Set(["nonzero", "evenodd", "inherit"]),
  "clip-rule": new Set(["nonzero", "evenodd", "inherit"]),
  "stroke-linejoin": new Set(["miter", "round", "bevel", "arcs", "miter-clip", "inherit"]),
  "stroke-linecap": new Set(["butt", "round", "square", "inherit"]),
  display: new Set(["none", "inline", "block", "inline-block", "contents", "inherit", "initial", "unset"]),
  visibility: new Set(["visible", "hidden", "collapse", "inherit", "initial", "unset"]),
  "transform-box": new Set(["content-box", "border-box", "fill-box", "stroke-box", "view-box", "inherit"]),
});

const TRANSFORM_FNS = new Set([
  "matrix", "translate", "translatex", "translatey", "scale", "scalex", "scaley", "rotate", "skew", "skewx", "skewy",
]);
const ORIGIN_KEYWORDS = new Set(["left", "center", "right", "top", "bottom"]);
const SAFE_PSEUDO_RE = /^:(?:first-child|last-child|only-child|first-of-type|last-of-type|only-of-type|root|empty|nth-child|nth-last-child|nth-of-type|nth-last-of-type|not)\b/i;

const NUM_PATTERN = "[+-]?(?:\\d+\\.?\\d*|\\.\\d+)(?:e[+-]?\\d+)?";
const HEX_COLOR_RE = /^#(?:[0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const RGB_COLOR_RE = new RegExp(
  `^rgba?\\(\\s*${NUM_PATTERN}%?(?:[\\s,]+${NUM_PATTERN}%?){2}(?:\\s*[,/]\\s*${NUM_PATTERN}%?)?\\s*\\)$`,
  "i",
);
const HSL_COLOR_RE = new RegExp(
  `^hsla?\\(\\s*${NUM_PATTERN}(?:deg|rad|grad|turn)?(?:[\\s,]+${NUM_PATTERN}%?){2}(?:\\s*[,/]\\s*${NUM_PATTERN}%?)?\\s*\\)$`,
  "i",
);
const OPACITY_RE = new RegExp(`^(${NUM_PATTERN})(%?)$`, "i");
const LENGTH_RE = new RegExp(`^(${NUM_PATTERN})(px|mm|cm|in|pt|pc|q|em|rem|ex|ch|%)?$`, "i");
const TRANSFORM_ARG_RE = new RegExp(`^${NUM_PATTERN}(?:px|mm|cm|in|pt|pc|q|em|rem|ex|ch|%|deg|rad|grad|turn)?$`, "i");
const URL_PAINT_RE = /^url\(\s*(?:"([^"]*)"|'([^']*)'|([^)\s"']+))\s*\)(?:\s+(.+))?$/i;
const FORBIDDEN_VALUE_RE = /[\\<>{};]|\/\*|\*\/|:\/\//;

function stripCssComments(text) {
  const src = String(text ?? "");
  let out = "";
  let i = 0;
  while (i < src.length) {
    const start = src.indexOf("/*", i);
    if (start === -1) {
      out += src.slice(i);
      break;
    }
    out += src.slice(i, start);
    const end = src.indexOf("*/", start + 2);
    if (end === -1) break; // 未闭合注释截断丢弃后续内容，避免绕过
    out += " ";
    i = end + 2;
  }
  return out;
}

function sanitizeColorValue(val) {
  const lower = val.toLowerCase();
  if (CSS_NAMED_COLORS.has(lower)) return lower;
  if (HEX_COLOR_RE.test(val)) return val;
  if (RGB_COLOR_RE.test(val) || HSL_COLOR_RE.test(val)) return val;
  return null;
}

function isLocalFragmentRef(target) {
  if (!target || target.length < 2 || !target.startsWith("#")) return false;
  const id = target.slice(1);
  return !/[\s"'()\\<>;{}?/:=#]/.test(id);
}

function sanitizePaintValue(val) {
  const lower = val.toLowerCase();
  if (lower === "none" || lower === "inherit") return lower;
  const urlMatch = URL_PAINT_RE.exec(val);
  if (urlMatch) {
    const target = urlMatch[1] ?? urlMatch[2] ?? urlMatch[3] ?? "";
    if (!isLocalFragmentRef(target)) return null;
    if (urlMatch[4]) {
      const fb = urlMatch[4].trim();
      if (fb.toLowerCase() !== "none" && !sanitizeColorValue(fb)) return null;
    }
    // 同文档渐变/图案引用转为纯黑，保留原有“按有填充/描边处理”语义且零外链风险
    return "#000000";
  }
  return sanitizeColorValue(val);
}

function sanitizeOpacityValue(val) {
  if (val.toLowerCase() === "inherit") return "inherit";
  const m = OPACITY_RE.exec(val);
  if (!m) return null;
  const n = Number(m[1]);
  return Number.isFinite(n) ? val : null;
}

function sanitizeLengthValue(val, { allowNegative = false } = {}) {
  if (val.toLowerCase() === "inherit") return "inherit";
  const m = LENGTH_RE.exec(val);
  if (!m) return null;
  const n = Number(m[1]);
  if (!Number.isFinite(n)) return null;
  if (!allowNegative && n < 0) return null;
  return val;
}

function sanitizeDasharrayValue(val) {
  const lower = val.toLowerCase();
  if (lower === "none" || lower === "inherit") return lower;
  const parts = val.split(/[\s,]+/).filter(Boolean);
  if (parts.length === 0 || parts.length > 64) return null;
  return parts.every((p) => sanitizeLengthValue(p) !== null) ? val : null;
}

function sanitizeTransformValue(val) {
  const lower = val.toLowerCase();
  if (lower === "none" || lower === "inherit") return lower;
  const fnRe = /([a-z]+)\s*\(([^()]*)\)/gi;
  let cursor = 0;
  let count = 0;
  let match;
  while ((match = fnRe.exec(val)) !== null) {
    if (val.slice(cursor, match.index).trim() !== "") return null;
    const fn = match[1].toLowerCase();
    if (!TRANSFORM_FNS.has(fn)) return null;
    const args = match[2].trim().split(/[\s,]+/).filter(Boolean);
    if (args.length === 0 || args.length > 6) return null;
    if (!args.every((arg) => TRANSFORM_ARG_RE.test(arg))) return null;
    cursor = match.index + match[0].length;
    count += 1;
  }
  if (count === 0 || val.slice(cursor).trim() !== "") return null;
  return val;
}

function sanitizeTransformOriginValue(val) {
  if (val.toLowerCase() === "inherit") return "inherit";
  const parts = val.split(/\s+/).filter(Boolean);
  if (parts.length === 0 || parts.length > 3) return null;
  for (const part of parts) {
    if (ORIGIN_KEYWORDS.has(part.toLowerCase())) continue;
    if (sanitizeLengthValue(part, { allowNegative: true }) === null) return null;
  }
  return val;
}

/** 按属性名对单个 CSS 值做严格白名单校验，不通过返回 null。 */
export function sanitizeCssPropertyValue(rawProp, rawValue) {
  const prop = String(rawProp ?? "").trim().toLowerCase();
  if (!ALLOWED_CSS_PROPERTIES.has(prop)) return null;
  const val = String(rawValue ?? "").trim();
  if (!val || FORBIDDEN_VALUE_RE.test(val)) return null;

  if (prop === "fill" || prop === "stroke") return sanitizePaintValue(val);
  if (prop === "color") return val.toLowerCase() === "inherit" ? "inherit" : sanitizeColorValue(val);
  if (prop === "opacity" || prop === "fill-opacity" || prop === "stroke-opacity") return sanitizeOpacityValue(val);
  if (prop === "stroke-width") return sanitizeLengthValue(val, { allowNegative: false });
  if (prop === "stroke-dashoffset") return sanitizeLengthValue(val, { allowNegative: true });
  if (prop === "stroke-dasharray") return sanitizeDasharrayValue(val);
  if (prop === "stroke-miterlimit") {
    if (val.toLowerCase() === "inherit") return "inherit";
    const m = OPACITY_RE.exec(val);
    return m && !m[2] && Number.isFinite(Number(m[1])) && Number(m[1]) >= 0 ? val : null;
  }
  if (prop === "transform") return sanitizeTransformValue(val);
  if (prop === "transform-origin") return sanitizeTransformOriginValue(val);
  const kwSet = KEYWORD_WHITELIST[prop];
  if (kwSet) {
    const lower = val.toLowerCase();
    return kwSet.has(lower) ? lower : null;
  }
  return null;
}

function sanitizeSelectorText(rawSelector) {
  const sel = String(rawSelector ?? "").trim();
  if (!sel || /[<\\"'[\]{};@]|\/\*|\*\/|:\/\/|\burl\s*\(/i.test(sel)) return null;
  // 校验所有伪类必须是结构伪类，拒绝任何带 scheme/未知伪类文本
  for (let i = 0; i < sel.length; i += 1) {
    if (sel[i] === ":" && !SAFE_PSEUDO_RE.test(sel.slice(i))) return null;
  }
  return sel;
}

let inertStyleEl = null;

function getInertStyleElement() {
  if (inertStyleEl) return inertStyleEl;
  const impl = globalThis.document?.implementation;
  if (!impl || typeof impl.createHTMLDocument !== "function") return null;
  // 惰性文档（defaultView === null）无浏览上下文，设置 style 不会触发任何网络请求
  const doc = impl.createHTMLDocument("");
  inertStyleEl = typeof doc.createElementNS === "function"
    ? doc.createElementNS(SVG_NS, "g")
    : doc.createElement("div");
  return inertStyleEl;
}

function collectAllowedDeclarationsFromCssom(styleDecl) {
  const decls = [];
  for (let i = 0; i < styleDecl.length; i += 1) {
    const prop = String(styleDecl[i] || "").toLowerCase();
    if (!ALLOWED_CSS_PROPERTIES.has(prop)) continue;
    const cleanVal = sanitizeCssPropertyValue(prop, styleDecl.getPropertyValue(prop));
    if (!cleanVal) continue;
    const important = styleDecl.getPropertyPriority(prop) === "important" ? " !important" : "";
    decls.push(`${prop}:${cleanVal}${important}`);
  }
  return decls;
}

function sanitizeInlineStyleFallback(rawText) {
  const stripped = stripCssComments(rawText);
  if (!stripped.trim() || stripped.includes("{") || stripped.includes("}")) return "";
  const decls = [];
  for (const part of stripped.split(";")) {
    const trimmed = part.trim();
    if (!trimmed || trimmed.includes("\\")) continue;
    const colon = trimmed.indexOf(":");
    if (colon <= 0) continue;
    const prop = trimmed.slice(0, colon).trim().toLowerCase();
    if (!ALLOWED_CSS_PROPERTIES.has(prop)) continue;
    let valText = trimmed.slice(colon + 1).trim();
    let important = "";
    if (/!\s*important$/i.test(valText)) {
      valText = valText.replace(/!\s*important$/i, "").trim();
      important = " !important";
    }
    const cleanVal = sanitizeCssPropertyValue(prop, valText);
    if (!cleanVal) continue;
    decls.push(`${prop}:${cleanVal}${important}`);
  }
  return decls.join(";");
}

function sanitizeStylesheetFallback(rawText) {
  const src = stripCssComments(rawText);
  const rules = [];
  let i = 0;
  const len = src.length;
  while (i < len) {
    while (i < len && /[\s;]/.test(src[i])) i += 1;
    if (i >= len) break;
    // 全部 @ 规则一律跳过（含 @import / @font-face / @media / @\69mport 等）
    if (src[i] === "@") {
      while (i < len && src[i] !== ";" && src[i] !== "{") i += 1;
      if (i < len && src[i] === ";") {
        i += 1;
      } else if (i < len && src[i] === "{") {
        let depth = 1;
        i += 1;
        while (i < len && depth > 0) {
          if (src[i] === "{") depth += 1;
          else if (src[i] === "}") depth -= 1;
          i += 1;
        }
      }
      continue;
    }
    const brace = src.indexOf("{", i);
    if (brace === -1) break;
    const semi = src.indexOf(";", i);
    if (semi !== -1 && semi < brace) {
      i = semi + 1;
      continue;
    }
    const rawSel = src.slice(i, brace).trim();
    const close = src.indexOf("}", brace + 1);
    if (close === -1) break;
    const body = src.slice(brace + 1, close);
    i = close + 1;
    if (body.includes("{")) continue;
    const sel = sanitizeSelectorText(rawSel);
    if (!sel) continue;
    const decls = sanitizeInlineStyleFallback(body);
    if (decls) rules.push(`${sel}{${decls}}`);
  }
  return rules.join("");
}

/** 清洗 SVG `<style>` 样式表文本：仅保留白名单属性与值的普通样式规则，丢弃全部 `@` 规则与外链。 */
export function sanitizeSvgStylesheet(text) {
  const src = String(text ?? "");
  if (!src.trim()) return "";
  if (typeof globalThis.CSSStyleSheet === "function" && typeof globalThis.CSSStyleSheet.prototype?.replaceSync === "function") {
    const sheet = new globalThis.CSSStyleSheet();
    sheet.replaceSync(src);
    const rules = [];
    for (const rule of Array.from(sheet.cssRules || [])) {
      // 仅保留 CSSStyleRule (type === 1)，丢弃 @import / @font-face / @media / @supports 等所有 @ 规则
      if (rule.type !== 1) continue;
      const sel = sanitizeSelectorText(rule.selectorText);
      if (!sel) continue;
      const decls = collectAllowedDeclarationsFromCssom(rule.style);
      if (decls.length > 0) rules.push(`${sel}{${decls.join(";")}}`);
    }
    return rules.join("");
  }
  return sanitizeStylesheetFallback(src);
}

/** 清洗单个 SVG 元素上经白名单放行的样式与展示属性。 */
export function sanitizeSvgElementAttr(element, name, value) {
  if (name === "style") {
    const cleaned = sanitizeSvgInlineStyle(value);
    if (cleaned) element.setAttribute(name, cleaned);
    else element.removeAttribute(name);
    return true;
  }
  if (SANITIZED_PRESENTATION_ATTRS.has(name)) {
    const cleaned = sanitizeSvgPresentationAttr(name, value);
    if (cleaned !== null) element.setAttribute(name, cleaned);
    else element.removeAttribute(name);
    return true;
  }
  return false;
}

/** 清洗 SVG `style="..."` 行内样式声明列表。 */
export function sanitizeSvgInlineStyle(text) {
  const src = String(text ?? "");
  if (!src.trim()) return "";
  const el = getInertStyleElement();
  if (el) {
    el.style.cssText = "";
    el.style.cssText = src;
    const decls = collectAllowedDeclarationsFromCssom(el.style);
    el.style.cssText = "";
    return decls.join(";");
  }
  return sanitizeInlineStyleFallback(src);
}

/** 清洗 SVG presentation 属性（如 `fill` / `stroke` / `transform` / `opacity` 等），非法返回 null（调用方移除该属性）。 */
export function sanitizeSvgPresentationAttr(attrName, rawValue) {
  const prop = String(attrName ?? "").trim().toLowerCase();
  if (!SANITIZED_PRESENTATION_ATTRS.has(prop)) return null;
  const src = String(rawValue ?? "").trim();
  if (!src) return null;
  // SVG transform 属性支持无单位数字（如 rotate(90 50 50)），不经 CSS setProperty，直接走严格函数白名单
  if (prop === "transform") {
    if (src.includes("\\")) return null;
    return sanitizeTransformValue(stripCssComments(src).trim());
  }
  const el = getInertStyleElement();
  if (el) {
    el.style.cssText = "";
    el.style.setProperty(prop, src);
    const parsed = el.style.getPropertyValue(prop);
    el.style.cssText = "";
    return sanitizeCssPropertyValue(prop, parsed);
  }
  if (src.includes("\\")) return null;
  return sanitizeCssPropertyValue(prop, stripCssComments(src).trim());
}

/** 通用样式文本白名单入口（兼容 `<style>` 样式表与行内声明两种调用）。 */
export function sanitizeStyleText(text) {
  const src = String(text ?? "");
  const trimmed = stripCssComments(src).trim();
  if (!trimmed) return "";
  if (trimmed.includes("{") || trimmed.startsWith("@")) {
    return sanitizeSvgStylesheet(src);
  }
  return sanitizeSvgInlineStyle(src);
}

const MAX_CLEAN_SVG_CACHE = 128;
const cleanSvgDataUrlCache = new Map();
const EXTERNAL_FILE_URL_RE = /^\s*(?:https?:|\/\/|javascript:|vbscript:|file:)/i;
const SVG_DATA_URL_RE = /^\s*data:\s*image\/svg\+xml([^,]*),(.*)$/is;

export function encodeSvgBase64DataUrl(svg) {
  const bytes = new TextEncoder().encode(svg);
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return `data:image/svg+xml;base64,${btoa(binary)}`;
}

function decodeSvgDataUrl(dataURL) {
  const match = SVG_DATA_URL_RE.exec(String(dataURL ?? ""));
  if (!match) return null;
  const meta = match[1] || "";
  const payload = match[2] || "";
  if (/;base64\b/i.test(meta)) {
    try {
      const bin = atob(payload.replace(/\s+/g, ""));
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
      return new TextDecoder("utf-8").decode(bytes);
    } catch {
      return null;
    }
  }
  try {
    return decodeURIComponent(payload);
  } catch {
    return null;
  }
}

/** 清洗画板场景 `files` 里的 SVG data URL，并拒绝外部/脚本 URL；非 SVG 位图保持不变。 */
export function sanitizeSceneFilesWith(files, sanitizeSvg) {
  if (!files || typeof files !== "object") return files;
  const out = {};
  for (const [id, entry] of Object.entries(files)) {
    if (!entry || typeof entry !== "object") continue;
    const rawUrl = typeof entry.dataURL === "string" ? entry.dataURL : "";
    if (EXTERNAL_FILE_URL_RE.test(rawUrl)) continue;
    const isSvg = String(entry.mimeType || "").toLowerCase().includes("svg") || SVG_DATA_URL_RE.test(rawUrl);
    if (!isSvg) {
      out[id] = entry;
      continue;
    }
    const cached = cleanSvgDataUrlCache.get(rawUrl);
    if (cached) {
      out[id] = { ...entry, mimeType: "image/svg+xml", dataURL: cached };
      continue;
    }
    const decoded = decodeSvgDataUrl(rawUrl);
    if (!decoded) continue;
    try {
      const { svg } = sanitizeSvg(decoded);
      const cleanUrl = encodeSvgBase64DataUrl(svg);
      if (cleanSvgDataUrlCache.size >= MAX_CLEAN_SVG_CACHE) cleanSvgDataUrlCache.clear();
      cleanSvgDataUrlCache.set(rawUrl, cleanUrl);
      cleanSvgDataUrlCache.set(cleanUrl, cleanUrl);
      out[id] = { ...entry, mimeType: "image/svg+xml", dataURL: cleanUrl };
    } catch {
      // 无 DOMParser、SVG 损坏或超限时 fail-closed 丢弃，绝不放行未清洗 SVG
    }
  }
  return out;
}

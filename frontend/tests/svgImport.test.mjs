// 创作画板与工作台导入 SVG 的纯函数单测（2026-11-26；2026-11-28 r80 扩展）；
// 依赖真实浏览器 SVG 引擎（getCTM / getTotalLength / Shadow DOM）的测量部分见 svg-import.browser.mjs。
import assert from "node:assert/strict";
import test from "node:test";
import fs from "node:fs";
import {
  SKIPPED_TEXT_GUIDANCE,
  SVG_IMPORT_LIMITS,
  buildVectorData,
  isWhitePaint,
  checkSvgGeometryBudget,
  computeSymbolViewBoxTransform,
  countVectorPoints,
  estimatePathSegments,
  svgImportNotice,
  handleWorkbenchSvgFile,
  ignoredSummary,
  isSvgFile,
  isVectorImageElement,
  offerDrawVector,
  orientForEvenOdd,
  parseSvgLengthMm,
  parseUseReference,
  parseViewBox,
  sanitizeStyleText,
  sanitizeSvgText,
  shapeFromSubpaths,
  signedArea,
  simplifyPolyline,
  splitAtJumps,
  svgUserUnitMm,
  takeDrawVector,
} from "../src/shared/engrave/svgImport.js";
import { hasSceneImageElements, parseImportedSceneJson } from "../src/shared/engrave/drawConnection.js";
import { parseDrawScene, serializeDrawScene } from "../src/features/draw/drawScenePersist.js";

const SVG_NS = "http://www.w3.org/2000/svg";
const XLINK_NS = "http://www.w3.org/1999/xlink";

/** 轻量内存 XML/SVG DOM 替身，供 Node 端直接单测 `sanitizeSvgText` 的 `<use>` 展开与白名单清洗。 */
class MiniNode {
  constructor(nodeType, { localName = "", nodeName = "", namespaceURI = SVG_NS, textContent = "" } = {}) {
    this.nodeType = nodeType;
    this.localName = localName;
    this.nodeName = nodeName || localName;
    this.namespaceURI = namespaceURI;
    this._text = textContent;
    this.parentNode = null;
    this.childNodes = [];
    this._attrs = new Map();
  }

  get attributes() {
    return Array.from(this._attrs.entries()).map(([name, value]) => ({ name, value }));
  }

  get textContent() {
    if (this.nodeType === 3) return this._text;
    return this.childNodes.map((c) => c.textContent).join("");
  }

  set textContent(val) {
    this.childNodes = [];
    if (val !== "" && val !== null && val !== undefined) {
      const t = new MiniNode(3, { textContent: String(val) });
      t.parentNode = this;
      this.childNodes.push(t);
    }
  }

  getAttribute(name) {
    return this._attrs.has(name) ? this._attrs.get(name) : null;
  }

  getAttributeNS(ns, local) {
    if (ns === XLINK_NS && this._attrs.has(`xlink:${local}`)) return this._attrs.get(`xlink:${local}`);
    return null;
  }

  setAttribute(name, value) {
    this._attrs.set(name, String(value));
  }

  removeAttribute(name) {
    this._attrs.delete(name);
  }

  appendChild(node) {
    if (node.parentNode) node.remove();
    node.parentNode = this;
    this.childNodes.push(node);
    return node;
  }

  insertBefore(newNode, refNode) {
    if (newNode.parentNode) newNode.remove();
    const idx = this.childNodes.indexOf(refNode);
    newNode.parentNode = this;
    if (idx === -1) this.childNodes.push(newNode);
    else this.childNodes.splice(idx, 0, newNode);
    return newNode;
  }

  remove() {
    if (!this.parentNode) return;
    const idx = this.parentNode.childNodes.indexOf(this);
    if (idx >= 0) this.parentNode.childNodes.splice(idx, 1);
    this.parentNode = null;
  }
}

class MiniDocument {
  constructor(root, hasError = false) {
    this.documentElement = root;
    this._hasError = hasError;
  }

  createElementNS(ns, tag) {
    return new MiniNode(1, { localName: tag, nodeName: tag, namespaceURI: ns });
  }

  getElementsByTagName(name) {
    if (name === "parsererror") return this._hasError ? [{}] : [];
    const out = [];
    const walk = (n) => {
      if (!n) return;
      if (n.nodeType === 1 && n.localName === name) out.push(n);
      for (const c of n.childNodes) walk(c);
    };
    walk(this.documentElement);
    return out;
  }
}

class MiniDOMParser {
  parseFromString(xml) {
    const src = String(xml ?? "");
    const tokenRe = /<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<\/([A-Za-z_][\w:.-]*)\s*>|<([A-Za-z_][\w:.-]*)((?:\s+[^<>]*?)?)\s*(\/?)>|([^<]+)/g;
    const stack = [];
    let root = null;
    let match;
    while ((match = tokenRe.exec(src)) !== null) {
      if (match[0].startsWith("<!--") || match[0].startsWith("<?")) continue;
      if (match[1]) {
        const closed = stack.pop();
        if (!closed || closed.nodeName !== match[1]) return new MiniDocument(null, true);
        continue;
      }
      if (match[2]) {
        const fullTag = match[2];
        const rawAttrs = match[3] || "";
        const selfClosing = Boolean(match[4]);
        const attrRe = /([A-Za-z_][\w:.-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
        const attrs = [];
        let am;
        while ((am = attrRe.exec(rawAttrs)) !== null) {
          attrs.push([am[1], am[2] ?? am[3] ?? ""]);
        }
        const parent = stack[stack.length - 1] || null;
        const explicitNs = attrs.find(([k]) => k === "xmlns")?.[1];
        const ns = explicitNs || parent?.namespaceURI || SVG_NS;
        const localName = fullTag.includes(":") ? fullTag.split(":")[1] : fullTag;
        const el = new MiniNode(1, { localName, nodeName: fullTag, namespaceURI: ns });
        for (const [k, v] of attrs) {
          if (k === "xmlns" || k.startsWith("xmlns:")) continue;
          el.setAttribute(k, v);
        }
        if (parent) parent.appendChild(el);
        else if (!root) root = el;
        if (!selfClosing) stack.push(el);
        continue;
      }
      if (match[5] && stack.length > 0) {
        const t = new MiniNode(3, { textContent: match[5] });
        stack[stack.length - 1].appendChild(t);
      }
    }
    if (stack.length > 0 || !root) return new MiniDocument(null, true);
    return new MiniDocument(root, false);
  }
}

class MiniXMLSerializer {
  serializeToString(node) {
    if (node.nodeType === 3) return node.textContent;
    const attrs = node.attributes.map((a) => ` ${a.name}="${a.value}"`).join("");
    if (node.childNodes.length === 0) return `<${node.localName}${attrs}/>`;
    const inner = node.childNodes.map((c) => this.serializeToString(c)).join("");
    return `<${node.localName}${attrs}>${inner}</${node.localName}>`;
  }
}

const miniSanitize = (svg, limits) =>
  sanitizeSvgText(svg, { DOMParserImpl: MiniDOMParser, XMLSerializerImpl: MiniXMLSerializer, limits });

test("SVG 长度与 viewBox 换算成毫米", () => {
  assert.equal(parseSvgLengthMm("100mm"), 100);
  assert.equal(parseSvgLengthMm("2cm"), 20);
  assert.equal(parseSvgLengthMm("1in"), 25.4);
  assert.equal(parseSvgLengthMm("72pt"), 25.4);
  assert.ok(Math.abs(parseSvgLengthMm("96") - 25.4) < 1e-9, "无单位按 CSS 像素 96 dpi");
  assert.equal(parseSvgLengthMm("50%"), null);
  assert.equal(parseSvgLengthMm("-3mm"), null);
  assert.deepEqual(parseViewBox("0,0 200 100"), { x: 0, y: 0, w: 200, h: 100 });
  assert.equal(parseViewBox("0 0 0 100"), null);
  assert.equal(svgUserUnitMm({ width: "20mm", height: "10mm", viewBox: "200 100" }), 25.4 / 96);
  assert.equal(svgUserUnitMm({ width: "20mm", height: "10mm", viewBox: "0 0 200 100" }), 0.1);
  assert.equal(svgUserUnitMm({ width: null, height: "10mm", viewBox: "0 0 200 100" }), 0.1);
  assert.ok(Math.abs(svgUserUnitMm({ width: "200", viewBox: null }) - 25.4 / 96) < 1e-12, "没有 viewBox 时用户单位就是像素");
});

test("采样点按跳变拆子路径，折线简化保留拐角", () => {
  const pts = [[0, 0], [0.05, 0], [0.1, 0], [5, 5], [5.05, 5]];
  assert.deepEqual(splitAtJumps(pts, 0.1), [[[0, 0], [0.05, 0], [0.1, 0]], [[5, 5], [5.05, 5]]]);
  const line = Array.from({ length: 101 }, (_, i) => [i / 10, 0]);
  assert.deepEqual(simplifyPolyline(line, 0.01), [[0, 0], [10, 0]], "直线只剩两个端点");
  const corner = [...Array.from({ length: 11 }, (_, i) => [i, 0]), ...Array.from({ length: 10 }, (_, i) => [10, i + 1])];
  assert.deepEqual(simplifyPolyline(corner, 0.01), [[0, 0], [10, 0], [10, 10]], "拐角点保留");
});

test("奇偶规则按嵌套层数换成方向，非零规则保持原方向", () => {
  const outer = [[0, 0], [10, 0], [10, 10], [0, 10]];
  const hole = [[3, 3], [7, 3], [7, 7], [3, 7]]; // 与外圈同向：奇偶规则下是孔，非零规则下不是
  const [o, h] = orientForEvenOdd([outer, hole]);
  assert.ok(signedArea(o) > 0 && signedArea(h) < 0, "外圈与孔方向相反，后端非零填充得到同样的孔");
  const shape = shapeFromSubpaths([[...outer, outer[0]], [...hole, hole[0]]], { fill: true, stroke: false, evenOdd: false, closeGap: 0.1 });
  assert.equal(shape.rings.length, 2);
  assert.ok(signedArea(shape.rings[0]) > 0 && signedArea(shape.rings[1]) > 0, "非零规则不改方向");
});

test("填充图形的开放子路径按闭合处理，只描边的开放线保留为线", () => {
  const open = [[0, 0], [10, 0], [10, 10]];
  const filled = shapeFromSubpaths([open], { fill: true, stroke: false, evenOdd: false, closeGap: 0.1 });
  assert.equal(filled.rings.length, 1);
  assert.equal(filled.open.length, 0);
  const stroked = shapeFromSubpaths([open], { fill: false, stroke: true, evenOdd: false, closeGap: 0.1 });
  assert.equal(stroked.rings.length, 0);
  assert.deepEqual(stroked.open, [open]);
  const neither = shapeFromSubpaths([open], { fill: false, stroke: false, evenOdd: false, closeGap: 0.1 });
  assert.equal(neither.rings.length + neither.open.length, 0);
});

test("矢量数据平移到左上角原点、闭合环首尾相同，空图形返回 null", () => {
  const data = buildVectorData([
    { rings: [[[5, 5], [15, 5], [15, 10]]], open: [[[5, 20], [9.12345, 20]]], fill: true, stroke: true },
    { rings: [], open: [], fill: false, stroke: true },
  ]);
  assert.equal(data.version, 1);
  assert.deepEqual(data.size, [10, 15]);
  assert.equal(data.paths.length, 1, "没有几何的图形不写入");
  assert.deepEqual(data.paths[0].rings[0], [[0, 0], [10, 0], [10, 5], [0, 0]]);
  assert.deepEqual(data.paths[0].open[0], [[0, 15], [4.123, 15]], "坐标保留 3 位小数");
  assert.equal(countVectorPoints(data), 6);
  assert.equal(buildVectorData([{ rings: [], open: [], fill: true, stroke: true }]), null);
});

test("白色填充与描边单独标记，透明与彩色不标", () => {
  assert.ok(isWhitePaint("rgb(255, 255, 255)") && isWhitePaint("rgba(250, 248, 246, 0.9)"));
  assert.ok(!isWhitePaint("rgb(245, 255, 255)") && !isWhitePaint("rgb(0, 0, 0)") && !isWhitePaint("none"));
  const ring = [[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]];
  const paint = { fill: true, stroke: true, evenOdd: false, closeGap: 0.1, strokeWidthMm: 0.51234 };
  const data = buildVectorData([
    shapeFromSubpaths([ring], { ...paint, fillWhite: true, strokeWhite: false }),
    shapeFromSubpaths([ring], { ...paint, fillWhite: false, strokeWhite: true }),
    shapeFromSubpaths([ring], { ...paint, fill: false, fillWhite: true, strokeWhite: false }),
  ]);
  const marks = data.paths.map(({ rings: _rings, open: _open, ...rest }) => rest);
  assert.deepEqual(marks, [
    { fill: true, stroke: true, fill_white: true },
    { fill: true, stroke: true, stroke_white: true, stroke_width: 0.512 },
    { fill: false, stroke: true },
  ]);
});

test("样式清洗去掉外链与 @import；r80 统一导入提示区分展开、丢弃原因与跳过文字", () => {
  assert.equal(sanitizeStyleText("@import url(http://x/a.css); .a{fill:url(#g)}"), ".a{fill:#000000}");
  assert.equal(sanitizeStyleText("background:url( 'http://x' )"), "");

  // 兼容旧入参
  const legacy = ignoredSummary({ text: 2, image: 1, use: 0 });
  assert.match(legacy, /跳过文字 2 段/);
  assert.match(legacy, new RegExp(SKIPPED_TEXT_GUIDANCE));
  assert.match(legacy, /已忽略：位图 1 个/);
  assert.equal(ignoredSummary({}), "");

  // 结构化 r80 报告
  const summary = ignoredSummary(
    { text: 2, image: 1, use: 3 },
    {
      useExpanded: 4,
      useDroppedExternal: 1,
      useDroppedLimit: 1,
      useDroppedCycle: 1,
      useDroppedMissing: 0,
      preserveAspectRatioFallback: 1,
      skippedTextCount: 2,
      skippedTexts: ["你好世界", "MOSS"],
      dropped: { text: 2, image: 1, use: 3 },
    },
  );
  assert.match(summary, /已展开的复用图形 4 个/);
  assert.match(summary, /因外部链接 \/ 超限 \/ 循环丢弃 3 个/);
  assert.match(summary, /非默认缩放对齐已按默认居中处理 1 个/);
  assert.match(summary, /跳过文字 2 段（「你好世界」、「MOSS」；文字请在首页“写几个字”里重新写/);
  assert.match(summary, /已忽略：位图 1 个/);
});

test("r80 <use> 引用校验与 <symbol> viewBox 缩放计算", () => {
  assert.deepEqual(parseUseReference("#icon_1"), { kind: "local", id: "icon_1" });
  assert.deepEqual(parseUseReference("  #a-b.c  "), { kind: "local", id: "a-b.c" });
  assert.equal(parseUseReference("http://example.invalid/a.svg#icon").kind, "external");
  assert.equal(parseUseReference("https://example.invalid/a.svg#icon").kind, "external");
  assert.equal(parseUseReference("data:image/svg+xml,<svg/>").kind, "external");
  assert.equal(parseUseReference("javascript:alert(1)").kind, "external");
  assert.equal(parseUseReference("other.svg#icon").kind, "external");
  assert.equal(parseUseReference("").kind, "missing");

  const exact = computeSymbolViewBoxTransform({
    viewBox: "0 0 100 100",
    useWidth: 20,
    useHeight: 20,
  });
  assert.equal(exact.parFallback, false);
  assert.equal(exact.transform, "scale(0.2)");

  const centered = computeSymbolViewBoxTransform({
    viewBox: "10 20 100 50",
    preserveAspectRatio: "none",
    useWidth: 20,
    useHeight: 20,
  });
  assert.equal(centered.parFallback, true, "非默认 preserveAspectRatio 退化为默认并标记提示");
  assert.equal(centered.transform, "translate(0 5) scale(0.2) translate(-10 -20)");
});

test("r80 内存展开 <use>/<symbol>（viewBox 缩放、嵌套、transform 叠加）并严格过白名单", () => {
  const raw =
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100mm" height="100mm" viewBox="0 0 100 100">' +
      '<defs>' +
        '<symbol id="sym" viewBox="0 0 100 100" preserveAspectRatio="xMinYMin slice" onclick="evil()">' +
          '<rect x="0" y="0" width="100" height="100" onload="evil()"/>' +
        '</symbol>' +
        '<g id="pair">' +
          '<use href="#sym" x="0" y="0" width="10" height="10"/>' +
          '<use xlink:href="#sym" x="20" y="0" width="10" height="10"/>' +
        '</g>' +
      '</defs>' +
      '<use href="#pair" transform="rotate(90)" x="5" y="10" fill="url(#g)" stroke="url(http://example.invalid/x)" onclick="evil()"/>' +
    '</svg>';

  const { svg, report } = miniSanitize(raw);
  assert.equal(report.useExpanded, 3, "外层 pair + 内层 2 个 sym 均已展开");
  assert.equal(report.preserveAspectRatioFallback, 2);
  assert.equal(report.useDroppedExternal, 0);
  assert.doesNotMatch(svg, /<use|<symbol|onclick|onload|href|example\.invalid|stroke=/i);
  assert.match(svg, /transform="rotate\(90\) translate\(5 10\)"/, "叠加 transform 与 x/y 平移");
  assert.match(svg, /transform="scale\(0\.1\)"/, "symbol viewBox 100→10 缩放到 0.1");
  assert.match(svg, /fill="#000000"/, "展开后本地 url(#g) 仍按有填充清洗，外链 stroke 已丢弃");
  assert.equal((svg.match(/<rect\b/g) || []).length, 2, "展开得到 2 个矩形");
});

test("r80 拒绝外链 / data: / javascript: 的 <use>，截停循环引用与深度 / 元素超限", () => {
  // 1. 外部链接、data:、javascript: 一律丢弃
  const extSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">' +
      '<rect id="ok" width="10" height="10"/>' +
      '<use href="https://example.invalid/a.svg#ok"/>' +
      '<use xlink:href="javascript:alert(1)"/>' +
      '<use href="data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="/>' +
      '<use href="#missing"/>' +
    '</svg>';
  const extRes = miniSanitize(extSvg);
  assert.equal(extRes.report.useExpanded, 0);
  assert.equal(extRes.report.useDroppedExternal, 3);
  assert.equal(extRes.report.useDroppedMissing, 1);
  assert.doesNotMatch(extRes.svg, /<use|example\.invalid|javascript:|data:/i);

  // 2. 直接自循环与互相循环立刻截停（零死循环、不生成多余拷贝）
  const cycleSvg =
    '<svg xmlns="http://www.w3.org/2000/svg">' +
      '<defs>' +
        '<g id="a"><use href="#b"/></g>' +
        '<g id="b"><use href="#a"/></g>' +
      '</defs>' +
      '<g id="self"><rect width="5" height="5"/><use href="#self" x="10"/></g>' +
      '<use href="#a"/>' +
    '</svg>';
  const cycleRes = miniSanitize(cycleSvg);
  assert.ok(cycleRes.report.useDroppedCycle >= 2, `应检测到直接与互相循环: ${JSON.stringify(cycleRes.report)}`);
  assert.equal((cycleRes.svg.match(/<rect\b/g) || []).length, 1, "自循环不再多展开副本");

  // 3. 嵌套深度超限截停
  const deepSvg =
    '<svg xmlns="http://www.w3.org/2000/svg">' +
      '<defs>' +
        '<g id="d0"><rect width="2" height="2"/></g>' +
        '<g id="d1"><use href="#d0"/></g>' +
        '<g id="d2"><use href="#d1"/></g>' +
        '<g id="d3"><use href="#d2"/></g>' +
      '</defs>' +
      '<use href="#d3"/>' +
    '</svg>';
  const deepRes = miniSanitize(deepSvg, { maxUseDepth: 2 });
  assert.ok(deepRes.report.useDroppedLimit >= 1, "超过 maxUseDepth 应停止展开并计数");
  const renderedDeep = deepRes.svg.replace(/<defs>[\s\S]*?<\/defs>/g, "");
  assert.equal((renderedDeep.match(/<rect\b/g) || []).length, 0, "渲染区不应展开超过深度的矩形");

  // 4. 指数展开炸弹触发元素总数上限立即截停
  const bombSvg =
    '<svg xmlns="http://www.w3.org/2000/svg">' +
      '<defs>' +
        '<g id="b0"><rect width="1" height="1"/><rect width="1" height="1"/></g>' +
        '<g id="b1"><use href="#b0"/><use href="#b0"/><use href="#b0"/><use href="#b0"/></g>' +
        '<g id="b2"><use href="#b1"/><use href="#b1"/><use href="#b1"/><use href="#b1"/></g>' +
      '</defs>' +
      '<use href="#b2"/>' +
    '</svg>';
  const bombRes = miniSanitize(bombSvg, { maxExpandedElements: 12 });
  assert.ok(bombRes.report.useDroppedLimit >= 1, "触发 maxExpandedElements 上限应停止展开");
  assert.doesNotMatch(bombRes.svg, /<use/);
});

test("r81 小文件大放大：<use> 复用长路径/点列在默认上限内截停并提示，测量前同样按字节与段数拦截", () => {
  // 1. 估算路径段数覆盖显式指令、隐式重复坐标、贝塞尔与闭合
  assert.equal(estimatePathSegments("M0 0 L10 0 L10 10 Z"), 4);
  assert.equal(estimatePathSegments("M0 0 L1 1 2 2 3 3 4 4"), 5);
  assert.equal(estimatePathSegments("M0 0 H10 20 V30 C1 2 3 4 5 6 7 8 9 10 11 12 Z"), 7);

  // 2. 小文件（约 24 KB）内一条 2500 段路径被多层 <use> 放大 4096 倍（元素数远低于 20000，但展开数据约 100 MB / 1000 万段）
  const heavyD = `M0 0 ${"L1 1 2 0 ".repeat(1250)}`;
  const ampSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100">' +
      "<defs>" +
        `<path id="heavy" d="${heavyD}" fill="none" stroke="#000"/>` +
        `<g id="lv1">${'<use href="#heavy"/>'.repeat(8)}</g>` +
        `<g id="lv2">${'<use href="#lv1"/>'.repeat(8)}</g>` +
        `<g id="lv3">${'<use href="#lv2"/>'.repeat(8)}</g>` +
        `<g id="lv4">${'<use href="#lv3"/>'.repeat(8)}</g>` +
      "</defs>" +
      '<use href="#lv4"/>' +
    "</svg>";
  assert.ok(ampSvg.length < 30 * 1024, `原始测试文件应为小文件，当前 ${ampSvg.length} B`);

  const t0 = Date.now();
  const ampRes = miniSanitize(ampSvg);
  const elapsedMs = Date.now() - t0;
  assert.ok(ampRes.report.useDroppedLimit >= 1, "默认上限应拦截小文件大放大");
  assert.ok(
    ampRes.report.expandedBytes <= SVG_IMPORT_LIMITS.maxExpandedBytes,
    `展开字节应受限: ${ampRes.report.expandedBytes} <= ${SVG_IMPORT_LIMITS.maxExpandedBytes}`,
  );
  assert.ok(
    ampRes.report.expandedSegments <= SVG_IMPORT_LIMITS.maxPathSegments,
    `展开路径段数应受限: ${ampRes.report.expandedSegments} <= ${SVG_IMPORT_LIMITS.maxPathSegments}`,
  );
  assert.ok(
    ampRes.svg.length <= SVG_IMPORT_LIMITS.maxExpandedBytes + ampSvg.length * 2,
    `序列化后体积不应爆炸: ${ampRes.svg.length}`,
  );
  assert.match(ignoredSummary(ampRes.dropped, ampRes.report), /因超限丢弃/);
  assert.ok(elapsedMs < 3000, `小文件放大截停应在合理时间内完成，实际耗时 ${elapsedMs} ms`);

  // 3. 纯字节放大（单条长坐标字符串段数很少，但字节超 maxExpandedBytes）也截停
  const paddedD = `M0 0 L${"0".repeat(400)}1 ${"0".repeat(400)}2`;
  const byteBombSvg =
    '<svg xmlns="http://www.w3.org/2000/svg">' +
      `<defs><path id="wide" d="${paddedD}"/></defs>` +
      `${'<use href="#wide"/>'.repeat(10)}` +
    "</svg>";
  const byteRes = miniSanitize(byteBombSvg, { maxExpandedBytes: 2000, maxPathSegments: 10_000 });
  assert.ok(byteRes.report.useDroppedLimit >= 1, "超出 maxExpandedBytes 时应停止继续展开");
  const renderedWide = byteRes.svg.replace(/<defs>[\s\S]*?<\/defs>/g, "");
  assert.ok((renderedWide.match(/<path\b/g) || []).length < 10, "后续 <use> 不应被展开");

  // 4. 测量前预检：总几何字节或总路径段数超限时直接抛错，不进入 getTotalLength()
  const fakeLongPath = {
    localName: "path",
    attributes: [{ name: "d", value: "M0 0 L10 10" }],
    getAttribute: (k) => (k === "d" ? `M0 0 ${"L1 1 ".repeat(120)}` : null),
  };
  assert.throws(
    () => checkSvgGeometryBudget([fakeLongPath], { maxGeometryBytes: 100 }),
    /SVG 几何数据太大/,
  );
  assert.throws(
    () => checkSvgGeometryBudget([fakeLongPath], { maxPathSegments: 50 }),
    /SVG 路径段数太多/,
  );
});

test("r80 跳过 <text> 记录截断文字摘录并附工作台『矢量文字』与转曲引导", () => {
  const svgWithText =
    '<svg xmlns="http://www.w3.org/2000/svg">' +
      '<rect width="20" height="10"/>' +
      '<text x="0" y="10">这是一段很长很长超过十六个字符会被截断的标题文字</text>' +
      '<text x="0" y="20"><tspan>副标题</tspan></text>' +
      '<text x="0" y="30">第三段</text>' +
      '<text x="0" y="40">第四段</text>' +
    '</svg>';
  const { svg, report } = miniSanitize(svgWithText);
  assert.doesNotMatch(svg, /<text/i);
  assert.equal(report.skippedTextCount, 4);
  assert.equal(report.skippedTexts.length, 3, "最多展示前 3 段摘录");
  assert.ok(report.skippedTexts[0].endsWith("…"), `超长文字应截断: ${report.skippedTexts[0]}`);
  assert.equal(report.skippedTexts[1], "副标题");
  const notice = svgImportNotice({ name: "card.svg", ignored: report.dropped, report });
  assert.equal(notice.status, "已导入 card.svg");
  assert.match(notice.lost, /跳过文字 4 段（.*「副标题」.*等；/);
  assert.match(notice.lost, new RegExp(SKIPPED_TEXT_GUIDANCE));
  assert.equal(svgImportNotice({ name: "ok.svg", ignored: {}, report: { dropped: {}, useExpanded: 3 } }).lost, "", "没丢内容就不打扰");
});

test("r80 工作台 .svg 路由：本地解析并移交画板，绝不上传原始 SVG 到后端", async () => {
  assert.equal(isSvgFile({ name: "logo.SVG", type: "" }), true);
  assert.equal(isSvgFile({ name: "icon", type: "image/svg+xml" }), true);
  assert.equal(isSvgFile({ name: "photo.png", type: "image/png" }), false);

  const logs = [];
  const alerts = [];
  const nav = [];
  const parsedStub = {
    data: { version: 1, size: [40, 20], paths: [{ rings: [[[0, 0], [40, 0], [40, 20], [0, 20], [0, 0]]], open: [], fill: true, stroke: false }] },
    sizeMm: { width: 40, height: 20 },
    ignored: { text: 1 },
    report: { useExpanded: 2, useDroppedExternal: 0, useDroppedCycle: 0, useDroppedLimit: 0, useDroppedMissing: 0, preserveAspectRatioFallback: 0, skippedTextCount: 1, skippedTexts: ["铭牌"], dropped: { text: 1 } },
    svg: '<svg xmlns="http://www.w3.org/2000/svg"/>',
  };
  const fakeSvgFile = {
    name: "badge.svg",
    type: "image/svg+xml",
    size: 128,
    text: async () => "<svg/>",
  };
  const res = await handleWorkbenchSvgFile(fakeSvgFile, {
    extractSvg: () => parsedStub,
    offerVector: offerDrawVector,
    onNavigate: (path) => nav.push(path),
    addLog: (tag, msg, level) => logs.push({ tag, msg, level }),
    alert: (msg) => alerts.push(msg),
  });
  assert.equal(res.handled, true);
  assert.equal(res.ok, true);
  assert.deepEqual(nav, ["/draw"]);
  assert.equal(alerts.length, 0);
  const handed = takeDrawVector();
  assert.equal(handed?.name, "badge.svg");
  assert.equal(handed?.fromWorkbench, true);
  assert.equal(handed?.report?.useExpanded, 2);
  assert.equal(takeDrawVector(), null, "内存移交取一次即清空");

  // 确认后端 IMAGE_UPLOAD_SUFFIXES 与 routeMakeFile 未放开 .svg 走 /api/upload
  const backendFiles = fs.readFileSync(new URL("../../crates/laser-api/src/files.rs", import.meta.url), "utf8");
  const suffixMatch = /IMAGE_UPLOAD_SUFFIXES[^=]*=\s*&\[([^\]]+)\]/.exec(backendFiles);
  assert.ok(suffixMatch && !suffixMatch[1].includes(".svg"), "后端 IMAGE_UPLOAD_SUFFIXES 绝不包含 .svg");
  const router = fs.readFileSync(new URL("../src/engrave/makeFileRouter.js", import.meta.url), "utf8");
  const svgBranch = router.slice(router.indexOf('if (kind === "svg")'), router.indexOf('if (kind === "dxf")'));
  assert.match(svgBranch, /await handleWorkbenchSvgFile[\s\S]*return \{ kind: "svg", route: "draw"/);
  assert.doesNotMatch(svgBranch, /uploadRaw|\/api\/upload/);
});

test("带矢量轮廓的导入 SVG 不算位图，矢量模式照样可刻", () => {
  const vector = { type: "image", customData: { moss_vector: { version: 1, size: [1, 1], paths: [] } } };
  assert.equal(isVectorImageElement(vector), true);
  assert.equal(isVectorImageElement({ type: "image" }), false);
  assert.equal(hasSceneImageElements([vector]), false);
  assert.equal(hasSceneImageElements([vector, { type: "image" }]), true);
  assert.equal(hasSceneImageElements([{ type: "image", isDeleted: true }]), false);
});

test("摄像头参考底图：默认可选中半透明垫底、按镜像 / 旋转摆正，不算位图", async () => {
  const { drawReferenceSkeleton, isDrawReferenceElement, offerDrawReference, takeDrawReference } = await import("../src/shared/engrave/drawReference.js");
  const skeleton = drawReferenceSkeleton({ fileId: "f", naturalWidth: 640, naturalHeight: 480, mirror: true, flip180: true, device: "小智" });
  assert.equal(skeleton.width, 480);
  assert.equal(skeleton.height, 360);
  const sized = drawReferenceSkeleton({ fileId: "f2", naturalWidth: 640, naturalHeight: 480, widthMm: 200 });
  assert.equal(sized.width, 800);
  assert.equal(sized.height, 600);
  assert.equal(skeleton.locked, false);
  assert.equal(skeleton.opacity, 45);
  assert.deepEqual(skeleton.scale, [-1, 1]);
  assert.equal(skeleton.angle, Math.PI);
  assert.equal(isDrawReferenceElement(skeleton), true);
  assert.equal(hasSceneImageElements([skeleton]), false, "参考底图不让矢量模式退回光栅");
  assert.equal(isDrawReferenceElement({ type: "image" }), false);
  offerDrawReference({ dataUrl: "data:image/jpeg;base64,AA" });
  assert.equal(takeDrawReference()?.dataUrl, "data:image/jpeg;base64,AA");
  assert.equal(takeDrawReference(), null, "取一次即清空");
});

test("SVG 样式白名单：拦截转义、@规则、image-set、src、cross-fade、var()、注释拆分与外链 presentation 属性", () => {
  const bypassCases = [
    ["CSS 十六进制转义 url", "a{fill:\\75rl(https://x.test/a)}"],
    ["CSS 十六进制转义 @import", '@\\69mport "https://x.test/a";'],
    ["background image-set", 'a{background:image-set("https://x.test/a" 1x)}'],
    ["注释拆分 @import", '@/*c*/import "https://x.test/a";'],
    ["注释拆分 url", "a{fill:/*c*/url(/*d*/https://x.test/a)}"],
    ["大写 @IMPORT 与 URL", '@IMPORT url("HTTPS://X.TEST/A"); A{FILL:URL(HTTPS://X.TEST/B)}'],
    ["src() 函数", 'a{fill:src("https://x.test/a")}'],
    ["cross-fade() 函数", 'a{fill:cross-fade(url(https://x.test/a), #000)}'],
    ["@font-face 外链字体", '@font-face{font-family:x;src:url("https://x.test/font.woff2")}'],
    ["自定义属性加 var()", ":root{--u:url(https://x.test/a)} a{fill:var(--u)}"],
    ["带片段的外链 url", 'a{fill:url("https://x.test/a#grad")}'],
    ["行内 style 转义与 image-set", 'fill:\\75rl(https://x.test/a); background:image-set("https://x.test/b" 1x)'],
  ];
  for (const [label, css] of bypassCases) {
    const cleaned = sanitizeStyleText(css);
    assert.doesNotMatch(cleaned, /x\.test|https?:|@import|@font-face|image-set|cross-fade|\bsrc\s*\(|\bvar\s*\(/i, `${label} 清洗后不得残留外链或危险语法: ${cleaned}`);
  }

  // 设计软件常规 class + <style> 与 url(#渐变) 语义必须保留
  const designCss =
    '.st0, .cls-1{fill:url(#渐变);stroke:#231815;stroke-width:1.5mm;stroke-opacity:0.8;fill-rule:evenodd;opacity:0.9;stroke-linejoin:round;stroke-miterlimit:4;stroke-linecap:butt;transform:translate(10px, 20px) rotate(45deg);background:image-set("https://x.test/bg" 1x)}';
  const cleanedDesign = sanitizeStyleText(designCss);
  assert.doesNotMatch(cleanedDesign, /x\.test|background|image-set/i);
  assert.match(cleanedDesign, /fill:\s*#000000/i, "url(#渐变) 保留按有填充处理");
  assert.match(cleanedDesign, /stroke:\s*(?:#231815|rgb\(35,\s*24,\s*21\))/i);
  assert.match(cleanedDesign, /stroke-width:\s*1\.5mm/i);
  assert.match(cleanedDesign, /fill-rule:\s*evenodd/i);
  assert.match(cleanedDesign, /transform:\s*translate\(10px,\s*20px\)\s*rotate\(45deg\)/i);

  // presentation 属性（fill / stroke 等）也检查外链与转义，仅保留本地 url(#渐变)
  const attrSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20">' +
      '<style>@\\69mport "https://x.test/s.css"; .a{fill:\\75rl(https://x.test/f);background:image-set("https://x.test/bg" 1x)}</style>' +
      '<rect class="a" x="0" y="0" width="10" height="10" fill="url(https://x.test/attr)" stroke="\\75rl(https://x.test/stroke)"/>' +
      '<rect x="10" y="0" width="10" height="10" fill="url(#渐变)" stroke="url(https://x.test/ext#g)"/>' +
    "</svg>";
  const attrRes = miniSanitize(attrSvg);
  const attrSvgWithoutNs = attrRes.svg.replaceAll('xmlns="http://www.w3.org/2000/svg"', "");
  assert.doesNotMatch(attrSvgWithoutNs, /x\.test|https?:|image-set|@\\?69mport|\\75rl/i);
  assert.match(attrRes.svg, /fill="#000000"/, "本地 url(#渐变) 仍映射为 #000000");

  // 画板场景存盘 / 重开 / 导入必须原样逐字节保留 data: SVG 条目（含文字、位图、渐变、损坏与超限 SVG），仅导入场景时拒绝非 data: 外链
  const richSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60">' +
      '<defs><linearGradient id="g"><stop offset="0%" stop-color="#000"/><stop offset="100%" stop-color="#fff"/></linearGradient></defs>' +
      '<rect width="100" height="60" fill="url(#g)"/>' +
      '<image href="data:image/png;base64,iVBORw0KGgo=" width="20" height="20"/>' +
      '<text x="10" y="40">保留原样文字</text>' +
    "</svg>";
  const richUrl = `data:image/svg+xml;base64,${Buffer.from(richSvg, "utf8").toString("base64")}`;
  const corruptUrl = `data:image/svg+xml;base64,${Buffer.from("<svg><unclosed-broken", "utf8").toString("base64")}`;
  const oversizedSvg = `<svg xmlns="http://www.w3.org/2000/svg"><path d="${"M0 0 ".repeat(1_050_000)}"/></svg>`;
  assert.ok(oversizedSvg.length > SVG_IMPORT_LIMITS.maxBytes, "超限样本应大于 5 MB");
  const oversizedUrl = `data:image/svg+xml;base64,${Buffer.from(oversizedSvg, "utf8").toString("base64")}`;

  // 1) serializeDrawScene -> parseDrawScene：含文字/内嵌位图/渐变与损坏 SVG 逐字节不变，条目一个不少
  const persistElements = [
    { id: "e-rich", type: "image", fileId: "f-rich", isDeleted: false },
    { id: "e-corrupt", type: "image", fileId: "f-corrupt", isDeleted: false },
  ];
  const persistFiles = {
    "f-rich": { id: "f-rich", mimeType: "image/svg+xml", dataURL: richUrl, created: 1 },
    "f-corrupt": { id: "f-corrupt", mimeType: "image/svg+xml", dataURL: corruptUrl, created: 2 },
  };
  const savedRaw = serializeDrawScene(persistElements, {}, persistFiles);
  const restored = parseDrawScene(savedRaw);
  assert.deepEqual(Object.keys(restored.files).sort(), ["f-corrupt", "f-rich"]);
  assert.equal(restored.files["f-rich"].dataURL, richUrl, "含文字/位图/渐变的 SVG 存盘重开后必须逐字节一致");
  assert.equal(restored.files["f-corrupt"].dataURL, corruptUrl, "损坏 SVG 存盘重开后必须逐字节保留不丢条目");

  // 2) parseImportedSceneJson：保留全部 data:（含超限 >5MB 与损坏 SVG），仅拒绝非 data: 外部链接并计数
  const imported = parseImportedSceneJson(JSON.stringify({
    type: "excalidraw",
    elements: [
      { id: "e-rich", type: "image", fileId: "f-rich" },
      { id: "e-corrupt", type: "image", fileId: "f-corrupt" },
      { id: "e-big", type: "image", fileId: "f-big" },
    ],
    files: {
      "f-rich": { id: "f-rich", mimeType: "image/svg+xml", dataURL: richUrl },
      "f-corrupt": { id: "f-corrupt", mimeType: "image/svg+xml", dataURL: corruptUrl },
      "f-big": { id: "f-big", mimeType: "image/svg+xml", dataURL: oversizedUrl },
      "f-png": { id: "f-png", mimeType: "image/png", dataURL: "data:image/png;base64,AAAA" },
      "f-ext-https": { id: "f-ext-https", mimeType: "image/png", dataURL: "https://x.test/leak.png" },
      "f-ext-http": { id: "f-ext-http", mimeType: "image/svg+xml", dataURL: "http://x.test/a.svg" },
      "f-ext-js": { id: "f-ext-js", mimeType: "image/png", dataURL: "javascript:alert(1)" },
    },
  }));
  assert.equal(imported.error, undefined);
  assert.equal(imported.rejectedFilesCount, 3, "必须拒绝 3 条非 data: 外部/脚本链接并上报数量");
  assert.deepEqual(Object.keys(imported.files).sort(), ["f-big", "f-corrupt", "f-png", "f-rich"]);
  assert.equal(imported.files["f-rich"].dataURL, richUrl);
  assert.equal(imported.files["f-corrupt"].dataURL, corruptUrl);
  assert.equal(imported.files["f-big"].dataURL, oversizedUrl, "超限 SVG 场景条目不得被静默丢弃");
  assert.equal(imported.files["f-png"].dataURL, "data:image/png;base64,AAAA");
});

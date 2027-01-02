// 创作画板导入 SVG：在真实浏览器 SVG 引擎里测量与清洗（2026-11-26；2026-11-28 r80 扩展 <use>/<symbol> 与 <text> 提示）
// 验证：单位与 viewBox 换算、变换与 CSS 类样式、奇偶规则孔洞、开放线、白名单清洗（脚本不执行、外链/循环/超限丢弃）、
// <use>/<symbol> 安全展开后图形数量与几何坐标准确、<text> 跳过内容提示、错误提示。
// Run: PLAYWRIGHT_CHANNEL=chrome node tests/svg-import.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

const { local, page, close } = await openTestPage();
try {
  const errors = [];
  page.on("pageerror", (err) => errors.push(err.message));
  await page.goto(new URL("src/shared/engrave/svgImport.js", local).href);

  const run = (svg, limits = undefined) =>
    page.evaluate(async ({ text, opts }) => {
      const mod = await import("/src/shared/engrave/svgImport.js");
      try {
        const out = mod.extractSvgVectors(text, opts ? { limits: opts } : undefined);
        const area = (ring) => mod.signedArea(ring.slice(0, -1));
        return {
          ok: true,
          size: [out.sizeMm.width, out.sizeMm.height],
          frame: out.data.size,
          paths: out.data.paths.map((p) => ({
            rings: p.rings.length,
            open: p.open.length,
            fill: p.fill,
            stroke: p.stroke,
            areas: p.rings.map(area),
            openFirst: p.open[0]?.[0],
            openLast: p.open[0]?.[p.open[0].length - 1],
          })),
          ignored: out.ignored,
          report: out.report,
          summary: mod.ignoredSummary(out.ignored, out.report),
          svg: out.svg,
          hostsLeft: document.querySelectorAll("div[aria-hidden='true']").length,
        };
      } catch (error) {
        return { ok: false, message: error.message };
      }
    }, { text: svg, opts: limits });

  // 1. viewBox + 毫米宽高，奇偶规则孔洞
  const holed = await run(
    '<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 200 200"><path fill-rule="evenodd" d="M0 0H200V200H0Z M50 50H150V150H50Z"/></svg>',
  );
  assert.ok(holed.ok, holed.message);
  assert.ok(Math.abs(holed.size[0] - 20) < 0.01 && Math.abs(holed.size[1] - 20) < 0.01, `按毫米换算：${holed.size}`);
  assert.equal(holed.paths.length, 1);
  assert.equal(holed.paths[0].rings, 2, "外框与孔是同一图形的两个环");
  assert.ok(holed.paths[0].fill && !holed.paths[0].stroke, "默认填充黑色、无描边");
  assert.ok(Math.sign(holed.paths[0].areas[0]) !== Math.sign(holed.paths[0].areas[1]), "奇偶规则的孔换成反方向");
  assert.ok(Math.abs(Math.abs(holed.paths[0].areas[0]) - 400) < 1, `外框面积约 400 mm²：${holed.paths[0].areas[0]}`);
  assert.equal(holed.hostsLeft, 0, "测量用的离屏容器用完即删");

  // 2. 组变换 + <style> 类样式（只描边的圆），无 viewBox 按 96 dpi
  const circle = await run(
    '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><style>.ring{fill:none;stroke:#e00;stroke-width:1}</style><g transform="translate(10,0) scale(2)"><circle class="ring" cx="5" cy="5" r="5"/></g></svg>',
  );
  assert.ok(circle.ok, circle.message);
  const diameter = (20 * 25.4) / 96;
  assert.ok(Math.abs(circle.size[0] - diameter) < 0.02, `scale(2) 后直径 20px ≈ ${diameter.toFixed(3)} mm：${circle.size[0]}`);
  assert.ok(!circle.paths[0].fill && circle.paths[0].stroke, "CSS 类样式生效：不填只描");
  assert.equal(circle.paths[0].rings, 1);
  const expectedArea = Math.PI * (diameter / 2) ** 2;
  assert.ok(Math.abs(Math.abs(circle.paths[0].areas[0]) - expectedArea) / expectedArea < 0.01, "圆的折线面积误差 < 1%");

  // 3. 开放直线：1 英寸长
  const line = await run('<svg xmlns="http://www.w3.org/2000/svg"><line x1="0" y1="0" x2="96" y2="0" stroke="black"/></svg>');
  assert.ok(line.ok, line.message);
  assert.equal(line.paths[0].open, 1);
  assert.equal(line.paths[0].rings, 0);
  assert.ok(Math.abs(line.paths[0].openLast[0] - line.paths[0].openFirst[0] - 25.4) < 0.01);

  // 4. 白名单清洗：脚本、事件属性、外链、foreignObject、image、text 与外部/javascript: <use> 都去掉，脚本不执行；同文件 <use> 安全展开
  const hostile = await run(
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" onload="window.__pwned=1" viewBox="0 0 30 10" width="30mm">' +
      '<script>window.__pwned=2</script><foreignObject><div xmlns="http://www.w3.org/1999/xhtml">x</div></foreignObject>' +
      '<image href="http://example.invalid/a.png"/><text>hi</text>' +
      '<use href="http://example.invalid/x.svg#r"/><use xlink:href="javascript:window.__pwned=4"/><use href="#r" x="15"/>' +
      '<style>@import url(http://example.invalid/x.css); .f{fill:url(http://example.invalid/g)}</style>' +
      '<rect id="r" class="f" x="0" y="0" width="10" height="10" onclick="window.__pwned=3" style="stroke:url(#g)"/></svg>',
  );
  assert.ok(hostile.ok, hostile.message);
  assert.equal(await page.evaluate(() => window.__pwned), undefined, "脚本与事件属性都没执行");
  assert.doesNotMatch(hostile.svg, /script|onload|onclick|foreignObject|<image|<text|<use|example\.invalid|@import|javascript:/i);
  assert.deepEqual(hostile.ignored, { script: 1, foreignObject: 1, image: 1, text: 1, use: 2 });
  assert.equal(hostile.report.useExpanded, 1, "同文件 #r 已安全展开");
  assert.equal(hostile.report.useDroppedExternal, 2, "外链与 javascript: 引用已丢弃");
  assert.equal(hostile.paths.length, 2, "原矩形与展开的复用矩形均保留");
  assert.ok(hostile.paths[0].fill && hostile.paths[0].stroke, "url() 引用的渐变改成纯色，仍算填充 / 描边");

  // 4b. 画幅四周有留白：显示用的 SVG 裁到图形外框，画布图片与刀路轮廓同框对齐
  const margin = await run(
    '<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect x="20" y="30" width="20" height="10"/></svg>',
  );
  assert.ok(margin.ok, margin.message);
  assert.ok(Math.abs(margin.size[0] - 20) < 0.01 && Math.abs(margin.size[1] - 10) < 0.01, `${margin.size}`);
  assert.match(margin.svg, /viewBox="20 30 20 10"/, "裁到图形外框");
  assert.match(margin.svg, /width="20mm"/);
  assert.match(margin.svg, /height="10mm"/);

  // 4c. 线条有粗细：最外侧的线（含尖角）必须整条画在框里，否则画布上看着被切掉，转图片雕刻时会真少刻
  const inked = await page.evaluate(async () => {
    const mod = await import("/src/shared/engrave/svgImport.js");
    const out = mod.extractSvgVectors(
      '<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="30mm" viewBox="0 0 60 30"><g fill="none" stroke="black" stroke-width="2"><path d="M10 20 Q 15 10 20 20 Q 25 10 30 20"/><path d="M35 20 L 40 8 L 45 20"/></g></svg>',
    );
    const img = new Image();
    img.src = mod.svgDataUrl(out.svg);
    await img.decode();
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(out.data.size[0] * 20);
    canvas.height = Math.round(out.data.size[1] * 20);
    const ctx = canvas.getContext("2d");
    ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
    const { data, width, height } = ctx.getImageData(0, 0, canvas.width, canvas.height);
    let edge = 0;
    for (let y = 0; y < height; y += 1) {
      for (let x = 0; x < width; x += 1) {
        if ((x === 0 || y === 0 || x === width - 1 || y === height - 1) && data[(y * width + x) * 4 + 3] > 40) edge += 1;
      }
    }
    return { edge, frame: out.data.size, size: [out.sizeMm.width, out.sizeMm.height], first: out.data.paths[1].open[0][1] };
  });
  assert.equal(inked.edge, 0, "线条不能贴着框边被裁掉");
  assert.ok(Math.abs(inked.size[0] - 35) < 0.05 && Math.abs(inked.size[1] - 12) < 0.05, `图形尺寸不含线条粗细：${inked.size}`);
  assert.ok(inked.frame[0] < 40 && inked.frame[1] < 18, `只留线条需要的空：${inked.frame}`);
  assert.ok(inked.first[1] > 0.9, "尖角在框里往下错开");

  // 5. 错误提示（纯文字 SVG 给出跳过文字内容与转曲/矢量文字引导）
  const notSvg = await run("<html><body>hi</body></html>");
  assert.equal(notSvg.ok, false);
  assert.match(notSvg.message, /不是有效的 SVG/);
  const empty = await run('<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10" fill="none"/><text>只有文字</text></svg>');
  assert.equal(empty.ok, false);
  assert.match(empty.message, /没有可刻的图形/);
  assert.match(empty.message, /跳过文字 1 段（「只有文字」；文字请在首页“写几个字”里重新写/);

  // 6. r80：带 <use> + <symbol viewBox> + 嵌套 + transform 叠加的 SVG 展开后图形数量与尺寸完全正确
  const useGrid = await run(
    '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100mm" height="100mm" viewBox="0 0 100 100">' +
      '<symbol id="icon" viewBox="0 0 100 100"><rect x="0" y="0" width="100" height="100"/></symbol>' +
      '<symbol id="icon-par" viewBox="0 0 100 50" preserveAspectRatio="none"><rect x="0" y="0" width="100" height="50"/></symbol>' +
      '<defs>' +
        '<g id="pair">' +
          '<use href="#icon" x="0" y="0" width="10" height="10"/>' +
          '<use xlink:href="#icon" x="15" y="0" width="10" height="10"/>' +
        '</g>' +
      '</defs>' +
      '<use href="#pair" x="0" y="0"/>' +
      '<use href="#pair" transform="translate(0 20)" x="5"/>' +
      '<use href="#icon-par" x="0" y="40" width="20" height="20"/>' +
    '</svg>',
  );
  assert.ok(useGrid.ok, useGrid.message);
  assert.equal(useGrid.paths.length, 5, "展开 2 组复用对（4 个）+ 1 个 symbol 图标共 5 个图形");
  assert.ok(Math.abs(useGrid.size[0] - 30) < 0.05 && Math.abs(useGrid.size[1] - 55) < 0.05, `外框应为 30×55 mm：${useGrid.size}`);
  assert.equal(useGrid.report.useExpanded, 7);
  assert.equal(useGrid.report.preserveAspectRatioFallback, 1);
  assert.doesNotMatch(useGrid.svg, /<use|<symbol/i);
  assert.match(useGrid.summary, /已展开的复用图形 7 个/);
  assert.match(useGrid.summary, /非默认缩放对齐已按默认居中处理 1 个/);

  // 7. r80：循环引用与元素超限在真实浏览器里安全截停且不阻塞，并展示跳过文字内容
  const cyclic = await run(
    '<svg xmlns="http://www.w3.org/2000/svg" width="50mm" height="50mm" viewBox="0 0 50 50">' +
      '<defs><g id="ca"><use href="#cb"/></g><g id="cb"><use href="#ca"/></g></defs>' +
      '<g id="self"><rect x="0" y="0" width="10" height="10"/><use href="#self" x="15"/></g>' +
      '<use href="#ca"/>' +
      '<text x="0" y="20">雕刻铭牌标题</text>' +
    '</svg>',
  );
  assert.ok(cyclic.ok, cyclic.message);
  assert.equal(cyclic.paths.length, 1, "循环引用不生成重复图形，只保留有效矩形");
  assert.ok(cyclic.report.useDroppedCycle >= 2);
  assert.match(cyclic.summary, /因循环丢弃/);
  assert.match(cyclic.summary, /跳过文字 1 段（「雕刻铭牌标题」；文字请在首页“写几个字”里重新写/);

  const bomb = await run(
    '<svg xmlns="http://www.w3.org/2000/svg" width="50mm" height="50mm" viewBox="0 0 50 50">' +
      '<defs>' +
        '<g id="b0"><rect width="2" height="2"/><rect x="3" width="2" height="2"/></g>' +
        '<g id="b1"><use href="#b0"/><use href="#b0"/><use href="#b0"/><use href="#b0"/></g>' +
        '<g id="b2"><use href="#b1"/><use href="#b1"/><use href="#b1"/><use href="#b1"/></g>' +
      '</defs>' +
      '<rect x="0" y="0" width="10" height="10"/>' +
      '<use href="#b2"/>' +
    '</svg>',
    { maxExpandedElements: 12 },
  );
  assert.ok(bomb.ok, bomb.message);
  assert.ok(bomb.report.useDroppedLimit >= 1, "超限炸弹应截停并计数");
  assert.match(bomb.summary, /超限/);

  // 8. 样式清洗绕过防护：真实浏览器导入各种 CSS 转义/外链/@规则/var()/presentation 属性变体时外部请求严格为 0
  const externalRequests = [];
  await page.route("**/*", async (route) => {
    const reqUrl = route.request().url();
    if (reqUrl.startsWith(local) || reqUrl.startsWith("data:") || reqUrl.startsWith("blob:")) {
      await route.continue();
      return;
    }
    externalRequests.push(reqUrl);
    await route.abort();
  });

  const bypassSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20">' +
      "<style>" +
        '@\\69mport "https://x.test/import-esc";' +
        '@/*c*/import "https://x.test/import-cmt";' +
        '@IMPORT url("HTTPS://X.TEST/import-upper");' +
        '@font-face{font-family:evil;src:url("https://x.test/font.woff2");}' +
        ":root{--evil:url(https://x.test/var);}" +
        '.bad1{fill:\\75rl(https://x.test/fill-esc);background:image-set("https://x.test/imgset" 1x);}' +
        '.bad2{fill:/*c*/url(/*d*/https://x.test/cmt);stroke:src("https://x.test/src");}' +
        ".bad3{fill:cross-fade(url(https://x.test/cf), #000);stroke:var(--evil);}" +
        ".good{fill:url(#渐变);stroke:#112233;stroke-width:1.5;fill-rule:evenodd;opacity:0.8;}" +
        ".hidden{display:none;}" +
      "</style>" +
      '<rect class="bad1" x="0" y="0" width="8" height="8" style="fill:\\75rl(https://x.test/inline-esc);background:image-set(\'https://x.test/inline-imgset\' 1x)"/>' +
      '<rect class="bad2" x="10" y="0" width="8" height="8" fill="url(https://x.test/attr-url)" stroke="\\75rl(https://x.test/attr-esc)"/>' +
      '<rect class="bad3" x="20" y="0" width="8" height="8" fill="URL(HTTPS://X.TEST/attr-upper)" stroke="url(https://x.test/ext#frag)"/>' +
      '<path class="good" d="M30 0H38V8H30Z M32 2H36V6H32Z"/>' +
      '<rect class="hidden" x="0" y="10" width="8" height="8" fill="#000"/>' +
    "</svg>";
  const bypassRes = await run(bypassSvg);
  assert.ok(bypassRes.ok, bypassRes.message);
  const bypassSvgNoNs = bypassRes.svg.replaceAll('xmlns="http://www.w3.org/2000/svg"', "");
  assert.doesNotMatch(bypassSvgNoNs, /x\.test|https?:|@import|@font-face|image-set|cross-fade|\bsrc\s*\(|\bvar\s*\(/i, `清洗后不得含外部地址或危险函数: ${bypassRes.svg}`);
  assert.equal(bypassRes.paths.length, 4, "4 个可见图形保留，display:none 的隐藏图形跳过");
  assert.ok(bypassRes.paths[3].fill && bypassRes.paths[3].stroke && bypassRes.paths[3].rings === 2, "url(#渐变) 与 fill-rule:evenodd 正常生效");

  // 把清洗后的 SVG 转成图片、经场景存盘再打开也必须只含清洗结果且外部请求为 0
  const sceneCheck = await page.evaluate(async ({ cleanedSvg, rawDirtySvg }) => {
    const mod = await import("/src/shared/engrave/svgImport.js");
    const { parseImportedSceneJson } = await import("/src/shared/engrave/drawConnection.js");
    const { parseDrawScene, serializeDrawScene } = await import("/src/features/draw/drawScenePersist.js");
    const img = new Image();
    img.src = mod.svgDataUrl(cleanedSvg);
    await img.decode();

    const dirtyUrl = mod.svgDataUrl(rawDirtySvg);
    const imported = parseImportedSceneJson(JSON.stringify({
      type: "excalidraw",
      elements: [{ id: "e1", type: "image", fileId: "f1" }],
      files: {
        f1: { id: "f1", mimeType: "image/svg+xml", dataURL: dirtyUrl },
        f2: { id: "f2", mimeType: "image/png", dataURL: "https://x.test/external.png" },
      },
    }));
    const savedRaw = serializeDrawScene(
      [{ id: "e1", type: "image", fileId: "f1", isDeleted: false }],
      {},
      { f1: { id: "f1", mimeType: "image/svg+xml", dataURL: dirtyUrl } },
    );
    const restored = parseDrawScene(savedRaw);
    const decodeB64 = (u) => new TextDecoder().decode(Uint8Array.from(atob(u.split(",")[1]), (c) => c.charCodeAt(0)));
    return {
      importedHasExt: Boolean(imported.files?.f2),
      importedSvg: decodeB64(imported.files.f1.dataURL),
      restoredSvg: decodeB64(restored.files.f1.dataURL),
    };
  }, { cleanedSvg: bypassRes.svg, rawDirtySvg: bypassSvg });
  assert.equal(sceneCheck.importedHasExt, false, "导入场景丢弃外部图片 URL");
  assert.doesNotMatch(sceneCheck.importedSvg.replaceAll('xmlns="http://www.w3.org/2000/svg"', ""), /x\.test|https?:|@import|@font-face|image-set|cross-fade|\bsrc\s*\(|\bvar\s*\(/i);
  assert.doesNotMatch(sceneCheck.restoredSvg.replaceAll('xmlns="http://www.w3.org/2000/svg"', ""), /x\.test|https?:|@import|@font-face|image-set|cross-fade|\bsrc\s*\(|\bvar\s*\(/i);
  await new Promise((r) => setTimeout(r, 150));
  assert.deepEqual(externalRequests, [], `导入恶意 SVG 期间外部请求必须为 0，实际: ${externalRequests.join(", ")}`);

  // 9. Illustrator / Inkscape / Figma 常见 class + <style> + 渐变 + 行内样式兼容验证
  const designSvg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="20mm" viewBox="0 0 60 20">' +
      '<style type="text/css">' +
        ".st0{fill:none;stroke:#231815;stroke-width:1.2;stroke-miterlimit:10;stroke-linejoin:round;}" +
        ".st1{fill:url(#SVGID_1_);stroke:none;}" +
        ".moved{fill:#000;transform:translate(20px, 0px);}" +
        ".off-vis{visibility:hidden;} .off-op{opacity:0;}" +
      "</style>" +
      '<rect class="st0" x="0" y="0" width="10" height="10"/>' +
      '<rect class="st1" x="15" y="0" width="10" height="10"/>' +
      '<path style="fill:#0000ff;fill-opacity:1;fill-rule:evenodd;stroke:#000000;stroke-width:0.5px;stroke-opacity:1" d="M30 0H40V10H30Z M33 3H37V7H33Z"/>' +
      '<g style="color:#222"><rect x="45" y="0" width="10" height="10" fill="currentColor" stroke="none"/></g>' +
      '<rect class="moved" x="0" y="10" width="5" height="5"/>' +
      '<rect class="off-vis" x="0" y="0" width="5" height="5" fill="#000"/>' +
      '<rect class="off-op" x="0" y="0" width="5" height="5" fill="#000"/>' +
    "</svg>";
  const designRes = await run(designSvg);
  assert.ok(designRes.ok, designRes.message);
  assert.equal(designRes.paths.length, 5, "5 个可见图形保留，visibility:hidden 与 opacity:0 跳过");
  assert.ok(!designRes.paths[0].fill && designRes.paths[0].stroke, "Illustrator .st0 只描边");
  assert.ok(designRes.paths[1].fill && !designRes.paths[1].stroke, "Illustrator url(#SVGID_1_) 按有填充处理");
  assert.ok(designRes.paths[2].fill && designRes.paths[2].stroke && designRes.paths[2].rings === 2, "Inkscape 行内样式与 evenodd 孔洞保留");
  assert.ok(designRes.paths[3].fill && !designRes.paths[3].stroke, "Figma currentColor 填充保留");
  assert.ok(designRes.paths[4].fill, "CSS transform 图形保留");

  assert.deepEqual(errors, []);
  console.log("svg-import browser: OK");
} finally {
  await close();
}

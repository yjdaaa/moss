// 创作画板导入 SVG：在真实浏览器 SVG 引擎里测量与清洗（2026-11-26；2026-11-28 r80 扩展 <use>/<symbol> 与 <text> 提示）
// 验证：单位与 viewBox 换算、变换与 CSS 类样式、奇偶规则孔洞、开放线、白名单清洗（脚本不执行、外链/循环/超限丢弃）、
// <use>/<symbol> 安全展开后图形数量与几何坐标准确、<text> 跳过内容提示、错误提示。
// Run: PLAYWRIGHT_CHANNEL=chrome node tests/svg-import.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { openTestEnv, openTestPage, waitUntil } from "./_harness.mjs";
import { openApp } from "./_appFixture.mjs";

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

  // 把清洗后的 SVG 转成图片加载也不得触发任何外部请求
  await page.evaluate(async (cleanedSvg) => {
    const mod = await import("/src/shared/engrave/svgImport.js");
    const img = new Image();
    img.src = mod.svgDataUrl(cleanedSvg);
    await img.decode();
  }, bypassRes.svg);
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

  // 10. 端到端验证画板真实场景链路：
  // (a) 含 <image href="https://x.test/...">、外链 CSS、<script>、<text>、渐变的 SVG 经 Excalidraw 图片工具插入、
  //     自动存盘、刷新重开、导出 PNG 与激光预览，外部请求严格为 0、脚本不执行、未内联进 DOM，且原样保留 dataURL；
  // (b) 导入 .excalidraw.json 仅拒绝非 data: 外部链接并弹提示，保留 data:image/svg+xml 逐字节不变；
  // (c) 画布一次拖入多个 SVG 文件时依次导入不互相覆盖，且合并保留每个文件的“忽略了哪些内容”提示。
  const appEnv = await openTestEnv({ viteUrl: local });
  try {
    const persistedDrawState = {};
    const app = await openApp(appEnv, {
      kind: "desktop",
      viewport: { width: 1280, height: 800 },
      handler: (p, body) => {
        if (p === "/api/draw/state") {
          if (body && typeof body === "object" && Object.keys(body).length > 0) {
            Object.assign(persistedDrawState, body);
          }
          return { ...persistedDrawState };
        }
        return undefined;
      },
    });
    const drawPage = app.page;
    drawPage.setDefaultTimeout(12_000);
    const sceneExtReqs = [];
    await app.context.addInitScript(() => {
      // 让 Excalidraw 图片工具（browser-fs-access）退回标准 <input type="file"> 以便 Playwright 拦截 filechooser
      delete window.showOpenFilePicker;
    });
    await app.context.route("**/*", async (route) => {
      const u = route.request().url();
      if (u.includes("x.test")) {
        sceneExtReqs.push(u);
        await route.abort();
        return;
      }
      await route.fallback();
    });

    await app.open("/draw");
    await drawPage.locator(".excalidraw canvas.interactive").waitFor();

    const hostileSceneSvg =
      '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80" viewBox="0 0 120 80">' +
        '<defs><linearGradient id="g1"><stop offset="0%" stop-color="#000"/><stop offset="100%" stop-color="#666"/></linearGradient></defs>' +
        '<style>@import "https://x.test/imp1"; @\\69mport "https://x.test/imp2"; .x{fill:\\75rl(https://x.test/css);background:image-set("https://x.test/bg" 1x)}</style>' +
        "<script>window.__pwned_scene = 1;</script>" +
        '<image href="https://x.test/ext-img.png" width="40" height="40"/>' +
        '<rect class="x" x="5" y="5" width="50" height="30" fill="url(#g1)" onload="window.__pwned_scene = 2"/>' +
        '<text x="10" y="65" font-size="16" fill="#000">保留字形</text>' +
      "</svg>";

    // 10a. 通过 Excalidraw 自带图片工具插入该 SVG
    const [chooser] = await Promise.all([
      drawPage.waitForEvent("filechooser"),
      drawPage.click("#draw-tool-image"),
    ]);
    await chooser.setFiles({
      name: "scene-hostile.svg",
      mimeType: "image/svg+xml",
      buffer: Buffer.from(hostileSceneSvg, "utf8"),
    });
    const canvasBox = await drawPage.locator(".excalidraw canvas.interactive").boundingBox();
    await drawPage.mouse.click(canvasBox.x + canvasBox.width / 2, canvasBox.y + canvasBox.height / 2);
    // 等待自动存盘落盘到 localStorage（600ms 防抖）
    await drawPage.waitForFunction(() => {
      const raw = localStorage.getItem("moss.draw.scene.v1") || "";
      return raw.includes("image/svg+xml");
    }, undefined, { timeout: 8_000 });
    const savedBeforeReload = await drawPage.evaluate(() => {
      const parsed = JSON.parse(localStorage.getItem("moss.draw.scene.v1"));
      const svgEntry = Object.values(parsed.files || {}).find((f) => f?.mimeType === "image/svg+xml");
      return {
        dataURL: svgEntry?.dataURL || "",
        pwned: window.__pwned_scene ?? null,
        domScripts: document.querySelectorAll("svg script").length,
        domExtImgs: document.querySelectorAll("svg image").length,
      };
    });
    assert.ok(savedBeforeReload.dataURL.startsWith("data:image/svg+xml;"), "图片工具插入的 SVG 应存入场景 files");
    assert.equal(savedBeforeReload.pwned, null, "SVG 作为图片插入画板不得执行脚本");
    assert.equal(savedBeforeReload.domScripts, 0, "场景 SVG 不得内联 script 到页面 DOM");
    assert.equal(savedBeforeReload.domExtImgs, 0, "场景 SVG 不得内联 image 到页面 DOM");
    const savedDecoded = Buffer.from(savedBeforeReload.dataURL.split(",")[1], "base64").toString("utf8");
    assert.match(savedDecoded, /保留字形/, "未经静默清洗，保留场景 SVG 内的原始文字");

    // 导出 PNG 并等待导出完成弹窗后关闭
    await drawPage.click("#draw-more");
    await drawPage.click("#draw-export-png");
    await drawPage.locator('[data-testid="app-dialog"]').getByText(/导出完成|已取消导出/).waitFor();
    await drawPage.click('[data-dialog-action="cancel"], [data-dialog-action="confirm"]');
    await drawPage.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });

    // 显式触发激光预览（经过 exportScene -> exportToBlob），并等待请求落定后再关面板
    if (!app.st.posts.some((p) => p.path === "/api/draw/preview")) {
      await drawPage.click("#draw-more");
      await drawPage.click("#draw-tab-send-btn");
      await drawPage.locator("#draw-dock-preview-btn:enabled").waitFor();
      await drawPage.click("#draw-dock-preview-btn");
      await waitUntil(
        () => app.st.posts.some((p) => p.path === "/api/draw/preview"),
        () => `激光预览 /api/draw/preview 发出，已发 POST: ${app.st.posts.map((p) => p.path).join(",")}`,
        12_000,
      );
      await drawPage.click("#draw-panel-close");
    }
    assert.ok(app.st.posts.some((p) => p.path === "/api/draw/preview"), "应完成至少一次激光预览（exportToBlob）");

    // 刷新页面重开场景，确认 dataURL 逐字节一致且无外链、无脚本执行
    await drawPage.reload({ waitUntil: "domcontentloaded" });
    await drawPage.locator(".excalidraw canvas.interactive").waitFor();
    await drawPage.waitForTimeout(500);
    const afterReload = await drawPage.evaluate(() => {
      const parsed = JSON.parse(localStorage.getItem("moss.draw.scene.v1"));
      const svgEntry = Object.values(parsed.files || {}).find((f) => f?.mimeType === "image/svg+xml");
      return {
        dataURL: svgEntry?.dataURL || "",
        pwned: window.__pwned_scene ?? null,
        domScripts: document.querySelectorAll("svg script").length,
      };
    });
    assert.equal(afterReload.dataURL, savedBeforeReload.dataURL, "重开后场景 SVG dataURL 必须逐字节一致");
    assert.equal(afterReload.pwned, null);
    assert.equal(afterReload.domScripts, 0);

    // 10b. 导入 .excalidraw.json：拒绝非 data: 外链并提示用户，同时原样保留含文字/渐变的 data: SVG
    const keepUrl = `data:image/svg+xml;base64,${Buffer.from(hostileSceneSvg, "utf8").toString("base64")}`;
    await drawPage.setInputFiles("#draw-import-scene-input", {
      name: "ext-and-svg.excalidraw.json",
      mimeType: "application/json",
      buffer: Buffer.from(JSON.stringify({
        type: "excalidraw",
        version: 2,
        elements: [{ id: "svg-keep", type: "image", x: 0, y: 0, width: 120, height: 80, fileId: "f-keep", status: "saved", isDeleted: false }],
        files: {
          "f-keep": { id: "f-keep", mimeType: "image/svg+xml", dataURL: keepUrl, created: 1 },
          "f-ext": { id: "f-ext", mimeType: "image/png", dataURL: "https://x.test/should-drop.png", created: 2 },
        },
      }), "utf8"),
    });
    await drawPage.locator('[data-testid="app-dialog"]').getByText(/非 data: 链接的外部图片/).waitFor();
    await drawPage.click('[data-dialog-action="confirm"]');
    await drawPage.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });
    await drawPage.waitForFunction((expectedUrl) => {
      const raw = localStorage.getItem("moss.draw.scene.v1");
      if (!raw) return false;
      const p = JSON.parse(raw);
      return p.files?.["f-keep"]?.dataURL === expectedUrl && !p.files?.["f-ext"];
    }, keepUrl, { timeout: 8_000 });

    // 10c. 画布一次拖入 2 个带 <text> 的 SVG：依次导入不互相覆盖，且合并提示两份忽略文字
    await drawPage.evaluate(() => {
      const target = document.querySelector(".excalidraw canvas.interactive");
      const dt = new DataTransfer();
      dt.items.add(new File(
        ['<svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="10mm" viewBox="0 0 10 10"><rect width="10" height="10"/><text>甲</text></svg>'],
        "multi-a.svg",
        { type: "image/svg+xml" },
      ));
      dt.items.add(new File(
        ['<svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="10mm" viewBox="0 0 10 10"><circle cx="5" cy="5" r="5"/><text>乙</text></svg>'],
        "multi-b.svg",
        { type: "image/svg+xml" },
      ));
      target.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt }));
    });
    const multiDialog = drawPage.locator('[data-testid="app-dialog"]');
    await multiDialog.getByText(/multi-a\.svg.*「甲」.*multi-b\.svg.*「乙」/).waitFor();
    await drawPage.click('[data-dialog-action="confirm"]');
    await multiDialog.waitFor({ state: "detached" });
    await drawPage.waitForFunction(() => {
      const raw = localStorage.getItem("moss.draw.scene.v1");
      if (!raw) return false;
      const names = (JSON.parse(raw).elements || []).map((e) => e.customData?.source_name).filter(Boolean);
      return names.includes("multi-a.svg") && names.includes("multi-b.svg");
    }, undefined, { timeout: 8_000 });

    // 10d. 读文件期间用户清掉了画布：导入完成后只多出新图，不能把读文件前的旧画布写回来
    await drawPage.evaluate(() => {
      const original = File.prototype.text;
      File.prototype.text = function text() {
        if (this.name !== "slow.svg") return original.call(this);
        File.prototype.text = original;
        window.__slowRead = true;
        return new Promise((done) => { window.__finishSlowRead = () => done(original.call(this)); });
      };
      const dt = new DataTransfer();
      dt.items.add(new File(
        ['<svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="10mm" viewBox="0 0 10 10"><rect width="10" height="10"/></svg>'],
        "slow.svg",
        { type: "image/svg+xml" },
      ));
      document.querySelector(".excalidraw canvas.interactive")
        .dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt }));
    });
    await drawPage.waitForFunction(() => window.__slowRead === true);
    await drawPage.click("#draw-more");
    await drawPage.click("#draw-clear-canvas");
    await drawPage.click('[data-dialog-action="confirm"]');
    await drawPage.waitForFunction(() => {
      const raw = localStorage.getItem("moss.draw.scene.v1");
      return !raw || !(JSON.parse(raw).elements || []).some((e) => !e.isDeleted);
    }, undefined, { timeout: 8_000 });
    await drawPage.evaluate(() => window.__finishSlowRead());
    const sceneNames = () => drawPage.evaluate(() => (
      (JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}").elements || [])
        .filter((e) => !e.isDeleted).map((e) => e.customData?.source_name || e.id)
    ));
    await drawPage.waitForFunction(() => (localStorage.getItem("moss.draw.scene.v1") || "").includes("slow.svg"), undefined, { timeout: 8_000 });
    assert.deepEqual(await sceneNames(), ["slow.svg"], "读文件期间删掉的图形不得被写回");

    await drawPage.waitForTimeout(200);
    assert.deepEqual(sceneExtReqs, [], `画板场景全链路不得触发任何外部请求，实际: ${sceneExtReqs.join(", ")}`);
    assert.deepEqual(app.st.errors, [], `画板场景全链路不得产生页面异常: ${app.st.errors.join("; ")}`);
  } finally {
    await appEnv.close();
  }

  console.log("svg-import browser: OK");
} finally {
  await close();
}

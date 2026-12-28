// 平板布局与触控体验浏览器验收测试：
// 覆盖 768×1024、820×1180、884×1104、1024×768、1180×820、1366×1024、600×960、673×841（触屏）：
// - 各主要页面无横向溢出、可点控件 ≥ 44px、急停中心与四角直达可点；
// - 竖放设备/设置/材料走左右两栏（保留底部导航）、切换与返回规则同电脑两栏；
// - 作品页搜索与分类同行、3~4 列；创作窗口预览占比 ≥ 40%、设置两列、底栏按钮不超宽；
// - 竖放弹层（材料/功率/移头/连接/搜索/确认框/正在雕刻面板）限宽不贴满屏、绝不压急停；
// - 横放无快捷键提示、首次进画板自动居中全板、创作窗口右栏自滚且底栏可见；
// - 旋转（820×1180 ↔ 1180×820）与软键盘弹出不乱跳布局、不丢内容/弹层/画布；
// - 真实触摸（CDP Input.dispatchTouchEvent）拖动照片对比分界与画板材料板。
// Run: node scripts/test-frontend-browser.mjs tests/tablet-layout.browser.mjs
import assert from "node:assert/strict";
import { deflateSync } from "node:zlib";
import { openApp, openAppEnv } from "./_appFixture.mjs";

const TABBAR = '[data-testid="phone-tabbar"]';

const PORTRAIT_SIZES = [
  { name: "p600", width: 600, height: 960, minCols: 3, maxCols: 4 },
  { name: "p673", width: 673, height: 841, minCols: 3, maxCols: 4 },
  { name: "p768", width: 768, height: 1024, minCols: 3, maxCols: 4 },
  { name: "p820", width: 820, height: 1180, minCols: 4, maxCols: 4 },
  { name: "p884", width: 884, height: 1104, minCols: 4, maxCols: 4 },
];

const LANDSCAPE_SIZES = [
  { name: "l1024", width: 1024, height: 768, minCols: 4, maxCols: 4 },
  { name: "l1180", width: 1180, height: 820, minCols: 4, maxCols: 4 },
  { name: "l1366", width: 1366, height: 1024, minCols: 4, maxCols: 4 },
];

const RECENT_ITEMS = [
  ["wf-t1", "山野木牌", "椴木", "completed"],
  ["wf-t2", "工具箱铭牌", "阳极氧化铝", "completed"],
  ["wf-t3", "亚克力挂牌", "亚克力", "completed"],
  ["wf-t4", "小猫杯垫", "胡桃木", "completed"],
  ["wf-t5", "生日祝福牌", "椴木", "completed"],
  ["wf-t6", "皮革钥匙扣", "皮革", "completed"],
];

function makeRecent(st) {
  return RECENT_ITEMS.map(([id, name, material, status], idx) =>
    st.workflow(id, {
      status,
      display_name: name,
      updated_at: 1766500000 - idx * 3600,
      input: { text: name, material, thickness_mm: material === "阳极氧化铝" ? null : 3, origin: "center" },
    }),
  );
}

const CRC_TABLE = (() => {
  const tbl = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    tbl[n] = c >>> 0;
  }
  return tbl;
})();

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const tag = Buffer.from(type, "ascii");
  const crcBuf = Buffer.alloc(4);
  let c = 0xffffffff;
  for (const b of tag) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  for (const b of data) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  crcBuf.writeUInt32BE((c ^ 0xffffffff) >>> 0, 0);
  return Buffer.concat([len, tag, data, crcBuf]);
}

function makeTinyPng(width = 160, height = 110) {
  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const rowStart = y * (stride + 1);
    raw[rowStart] = 0;
    for (let x = 0; x < width; x += 1) {
      const off = rowStart + 1 + x * 4;
      raw[off] = (x * 2) & 0xff;
      raw[off + 1] = (y * 2) & 0xff;
      raw[off + 2] = 160;
      raw[off + 3] = 255;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw, { level: 1 })),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

async function touchDrag(cdp, x0, y0, x1, y1, steps = 10) {
  await cdp.send("Input.dispatchTouchEvent", {
    type: "touchStart",
    touchPoints: [{ x: Math.round(x0), y: Math.round(y0), id: 1 }],
  });
  for (let i = 1; i <= steps; i += 1) {
    const t = i / steps;
    await cdp.send("Input.dispatchTouchEvent", {
      type: "touchMove",
      touchPoints: [{ x: Math.round(x0 + (x1 - x0) * t), y: Math.round(y0 + (y1 - y0) * t), id: 1 }],
    });
  }
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
}

function rectsClose(a, b, eps = 0.5) {
  if (!a || !b) return false;
  return (
    Math.abs(a.left - b.left) <= eps &&
    Math.abs(a.top - b.top) <= eps &&
    Math.abs(a.width - b.width) <= eps &&
    Math.abs(a.height - b.height) <= eps
  );
}

function formatDrawGeometry(g) {
  if (!g) return "geometry=null";
  const fmt = (r) =>
    r
      ? `(${r.left.toFixed(1)},${r.top.toFixed(1)})..(${r.right.toFixed(1)},${r.bottom.toFixed(1)})[${r.width.toFixed(1)}x${r.height.toFixed(1)}]`
      : "missing";
  const margins =
    g.stage && g.board
      ? `margins=[L:${(g.board.left - g.stage.left).toFixed(1)},R:${(g.stage.right - g.board.right).toFixed(1)},T:${(g.board.top - g.stage.top).toFixed(1)},B:${(g.stage.bottom - g.board.bottom).toFixed(1)}]`
      : "margins=n/a";
  return `vp=${g.viewport.width}x${g.viewport.height}, ready=${g.ready}, inStage=${g.inStage}, stage=${fmt(g.stage)}, board=${fmt(g.board)}, bar=${fmt(g.bar)}, ${margins}, centerDx=${Number.isFinite(g.centerDx) ? g.centerDx.toFixed(1) : "inf"}`;
}

async function readDrawBoardGeometry(page) {
  return page.evaluate(() => {
    const toBox = (el) => {
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height };
    };
    const stageEl = document.querySelector('[data-testid="draw-stage"]');
    const boardEl = document.querySelector('[data-testid="draw-board"]');
    const barEl = document.querySelector('[data-testid="draw-bottom"]');
    const stage = toBox(stageEl);
    const board = toBox(boardEl);
    const bar = toBox(barEl);
    const ready = boardEl?.getAttribute("data-ready") === "true";
    const hasDims = Boolean(stage && board && stage.width > 0 && stage.height > 0 && board.width > 0 && board.height > 0);
    const inStage = Boolean(
      hasDims &&
      board.left >= stage.left - 2 &&
      board.right <= stage.right + 2 &&
      board.top >= stage.top - 2 &&
      board.bottom <= stage.bottom + 2,
    );
    const centerDx = hasDims ? Math.abs((board.left + board.right) / 2 - (stage.left + stage.right) / 2) : Infinity;
    return {
      ready,
      inStage,
      centerDx,
      stageW: stage ? stage.width : 0,
      viewport: { width: window.innerWidth, height: window.innerHeight },
      stage,
      board,
      bar,
    };
  });
}

async function waitForDrawBoardInStageAndStable(page, label, { timeoutMs = 5000, pollMs = 50, stableSamples = 3 } = {}) {
  const started = Date.now();
  let prev = null;
  let streak = 0;
  let last = null;
  while (Date.now() - started <= timeoutMs) {
    await page.evaluate(() =>
      Promise.race([
        new Promise((r) => window.requestAnimationFrame(() => r())),
        new Promise((r) => setTimeout(r, 50)),
      ]),
    );
    last = await readDrawBoardGeometry(page);
    if (!last.ready || !last.inStage) {
      streak = 0;
    } else {
      const stable = streak > 0 && rectsClose(prev.board, last.board) && rectsClose(prev.stage, last.stage)
        && ((!last.bar && !prev.bar) || rectsClose(prev.bar, last.bar));
      streak = stable ? streak + 1 : 1;
      if (streak >= stableSamples) return last;
    }
    prev = last;
    if (Date.now() - started + pollMs > timeoutMs) break;
    await page.waitForTimeout(pollMs);
  }
  assert.fail(
    `${label}：${timeoutMs}ms 内材料板未完整进入画面或未稳定（连续稳定采样=${streak}/${stableSamples}，${formatDrawGeometry(last)}）`,
  );
}

async function assertCleanTouchPage(page, label, { checkControls = true } = {}) {
  const res = await page.evaluate((shouldCheckControls) => {
    const INSET = 5;
    const estop = document.getElementById("nav-estop");
    const proxy = document.getElementById("app-dialog-estop");
    if (!estop) return { ok: false, reason: "缺少 #nav-estop" };
    const r = estop.getBoundingClientRect();
    const pts = [
      [r.left + r.width / 2, r.top + r.height / 2],
      [r.left + INSET, r.top + INSET],
      [r.right - INSET, r.top + INSET],
      [r.left + INSET, r.bottom - INSET],
      [r.right - INSET, r.bottom - INSET],
    ];
    const estopHit = pts.every(([x, y]) => {
      if (x <= 0 || y <= 0 || x >= window.innerWidth || y >= window.innerHeight) return false;
      const top = document.elementFromPoint(x, y);
      return Boolean(top && (estop.contains(top) || (proxy && proxy.contains(top))));
    });

    const small = [];
    if (shouldCheckControls) {
      for (const el of document.querySelectorAll("button, a, input, select, [role=radio], [role=switch]")) {
        if (el.closest(".excalidraw")) continue;
        if (el.matches('input[type="file"], input[type="range"], input[type="checkbox"], input[type="radio"]')) continue;
        const cs = getComputedStyle(el);
        if (cs.visibility === "hidden" || cs.display === "none") continue;
        const rect = el.getBoundingClientRect();
        if (rect.width <= 2 || rect.height <= 2) continue;
        if (rect.bottom <= 0 || rect.top >= window.innerHeight || rect.right <= 0 || rect.left >= window.innerWidth) continue;
        if (rect.height < 43.5) {
          small.push(`${el.id || el.dataset?.testid || String(el.className).slice(0, 28) || el.tagName}:${rect.height.toFixed(1)}`);
        }
      }
    }

    return {
      ok: estopHit && document.documentElement.scrollWidth <= window.innerWidth + 1 && small.length === 0,
      estopHit,
      estopH: r.height,
      overflowX: document.documentElement.scrollWidth - window.innerWidth,
      small,
      cls: document.documentElement.className,
    };
  }, checkControls);

  assert.equal(res.estopHit, true, `${label}：急停中心与四角必须全部直接可点`);
  assert.ok(res.estopH >= 43.5, `${label}：平板急停高度 ≥ 44px（实际 ${res.estopH}）`);
  assert.ok(res.overflowX <= 1, `${label}：不得横向溢出（overflowX=${res.overflowX}）`);
  assert.deepEqual(res.small, [], `${label}：可点控件高度不得小于 44px（发现：${res.small.join(", ")}）`);
  return res;
}

const env = await openAppEnv();
try {
  // ========== 1. 竖放平板全尺寸矩阵（600×960、673×841、768×1024、820×1180、884×1104） ==========
  for (const vp of PORTRAIT_SIZES) {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: { width: vp.width, height: vp.height },
      touch: true,
      theme: vp.name === "p768" ? "dark" : "light",
    });
    try {
      st.recent = makeRecent(st);
      page.setDefaultTimeout(8000);

      // 首页：类名、底栏、四入口两列、样图高度充分
      await open("/");
      await page.getByTestId("home-make-grid").waitFor();
      const homeCheck = await assertCleanTouchPage(page, `${vp.name} 首页`);
      assert.match(homeCheck.cls, /\bis-tablet\b/);
      assert.match(homeCheck.cls, /\bis-tablet-portrait\b/);
      assert.equal(await page.locator(TABBAR).isVisible(), true, `${vp.name}：竖放平板保留底部导航`);
      const makeMetrics = await page.locator('[data-testid="home-make-grid"] .m-make').evaluateAll((els) => {
        const lefts = new Set(els.map((el) => Math.round(el.getBoundingClientRect().left)));
        const artH = els[0]?.querySelector(".m-make-art")?.getBoundingClientRect().height || 0;
        return { cols: lefts.size, artH };
      });
      assert.equal(makeMetrics.cols, 2, `${vp.name}：首页四入口为两列`);
      assert.ok(makeMetrics.artH >= 128, `${vp.name}：首页样图完整放大（实际高 ${makeMetrics.artH}px）`);

      // 作品页：搜索与分类同行 + 3~4 列
      await open("/?p=works");
      await page.getByTestId("works-grid").waitFor();
      await assertCleanTouchPage(page, `${vp.name} 作品页`);
      const worksMetrics = await page.evaluate(() => {
        const s = document.querySelector(".m-works-search")?.getBoundingClientRect();
        const f = document.querySelector(".m-works-filter")?.getBoundingClientRect();
        const items = [...document.querySelectorAll('[data-testid="works-grid"] [data-testid="work-item"]')];
        const lefts = new Set(items.map((el) => Math.round(el.getBoundingClientRect().left)));
        return {
          sameRow: Boolean(s && f && Math.abs(s.top - f.top) <= 6),
          cols: lefts.size,
        };
      });
      assert.equal(worksMetrics.sameRow, true, `${vp.name}：作品页搜索与分类同一行`);
      assert.ok(
        worksMetrics.cols >= vp.minCols && worksMetrics.cols <= vp.maxCols,
        `${vp.name}：作品页列数应在 ${vp.minCols}~${vp.maxCols}，实际 ${worksMetrics.cols}`,
      );

      // 设备、设置、材料：两栏 SplitLayout + 底部导航保留 + 可切换与返回
      for (const route of ["/device", "/settings", "/material-lab"]) {
        await open(route);
        await page.locator('[data-split="true"]').waitFor();
        await assertCleanTouchPage(page, `${vp.name} ${route}`);
        const sideW = await page.locator(".m-split-side").evaluate((el) => el.getBoundingClientRect().width);
        assert.ok(sideW >= 188 && sideW <= 250, `${vp.name} ${route}：左栏宽度合理（实际 ${sideW}）`);
        assert.equal(await page.locator(TABBAR).isVisible(), true, `${vp.name} ${route}：保留底部导航`);
      }

      // 竖放平板切换与返回规则（以 820×1180 为代表完整走完设备/设置/材料切换与深层返回）
      if (vp.name === "p820") {
        await open("/settings");
        await page.getByTestId("settings-entry-ai").click();
        assert.equal(new URL(page.url()).pathname, "/settings/ai");
        assert.equal(await page.getByTestId("settings-entry-ai").getAttribute("aria-current"), "page");
        await page.goBack();
        assert.equal(new URL(page.url()).pathname, "/settings");
        await open("/settings/advanced/checkup");
        assert.equal(await page.getByTestId("settings-entry-advanced").getAttribute("aria-current"), "page");
        assert.equal(await page.locator('[data-page="settings-sub"] .m-link-back').count(), 1, "第三层保留右栏返回链接");

        await open("/material-lab");
        await page.locator('[data-testid="material-item"][data-material-name="亚克力"]').click();
        await page.locator('[data-testid="material-detail-page"][data-material-name="亚克力"]').waitFor();
        assert.equal(await page.locator('[data-testid="material-item"][data-material-name="亚克力"]').getAttribute("aria-current"), "page");

        await open("/device/laser/fix");
        await page.getByTestId("fine-cal-page").waitFor();
        assert.equal(await page.getByTestId("device-entry-laser").getAttribute("aria-current"), "page");
        assert.equal(await page.getByTestId("fine-cal-back").count(), 1, "/device/laser/fix 保留返回雕刻机");
      }

      // 创作窗口：预览高度 ≥ 40% 可用高度、设置两列排组、底部按钮不拉成超宽一条
      await open("/");
      await page.getByTestId("home-make-text").click();
      await page.getByTestId("make-sheet").waitFor();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await assertCleanTouchPage(page, `${vp.name} 创作窗口`);
      const makeSheetStats = await page.evaluate(() => {
        const sheet = document.querySelector('[data-testid="make-sheet"]').getBoundingClientRect();
        const body = document.querySelector(".m-make-sheet-body").getBoundingClientRect();
        const pv = document.querySelector('[data-testid="make-preview"]').getBoundingClientRect();
        const groups = [...document.querySelectorAll(".m-make-form > .m-group")];
        const groupLefts = new Set(groups.map((g) => Math.round(g.getBoundingClientRect().left)));
        const pri = document.querySelector('[data-testid="make-primary-btn"]').getBoundingClientRect();
        return {
          ratio: pv.height / body.height,
          pvH: pv.height,
          cols: groupLefts.size,
          priRatio: pri.width / sheet.width,
        };
      });
      assert.ok(
        makeSheetStats.ratio >= 0.4,
        `${vp.name}：创作窗口预览高度占比应 ≥ 40%（实际 ${(makeSheetStats.ratio * 100).toFixed(1)}%，pvH=${makeSheetStats.pvH}）`,
      );
      assert.equal(makeSheetStats.cols, 2, `${vp.name}：创作窗口设置区应两列排组`);
      assert.ok(makeSheetStats.priRatio <= 0.55, `${vp.name}：底部主按钮不得拉成一整条超宽（占比 ${(makeSheetStats.priRatio * 100).toFixed(1)}%）`);

      // 画板：底栏压缩、无溢出、首次进入看到整块板
      await open("/draw");
      await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 10_000 });
      await waitForDrawBoardInStageAndStable(page, `${vp.name} 画板`);
      await assertCleanTouchPage(page, `${vp.name} 画板`);
      const drawFit = await readDrawBoardGeometry(page);
      const drawFitDiag = formatDrawGeometry(drawFit);
      assert.equal(drawFit.inStage, true, `${vp.name}：首次进画板整块材料板须完整落在画面内（${drawFitDiag}）`);
      assert.ok(drawFit.bar?.height > 0, `${vp.name}：竖放画板底栏应可见（${drawFitDiag}）`);
      assert.ok(drawFit.bar.height <= 125, `${vp.name}：竖放画板底栏应精简为更少行（实际高 ${drawFit.bar.height}px，${drawFitDiag}）`);

      assert.deepEqual(st.errors, [], `${vp.name} 全程无页面异常`);
    } finally {
      await context.close();
    }
  }

  // ========== 2. 横放平板全尺寸矩阵（1024×768、1180×820、1366×1024） ==========
  for (const vp of LANDSCAPE_SIZES) {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: { width: vp.width, height: vp.height },
      touch: true,
      theme: vp.name === "l1024" ? "dark" : "light",
    });
    try {
      st.recent = makeRecent(st);
      page.setDefaultTimeout(8000);

      for (const route of ["/", "/?p=works", "/material-lab", "/device", "/settings"]) {
        await open(route);
        await page.waitForTimeout(300);
        const check = await assertCleanTouchPage(page, `${vp.name} ${route}`);
        assert.match(check.cls, /\bis-tablet\b/);
        assert.match(check.cls, /\bis-tablet-landscape\b/);
        assert.equal(await page.locator(TABBAR).count(), 0, `${vp.name}：横放平板走顶部页签，无底栏`);
        assert.equal(await page.locator("#nav-search kbd").count(), 0, `${vp.name}：横放平板顶栏搜索不显示快捷键`);
      }

      // 全局搜索：不显示任何快捷键提示
      await page.getByTestId("top-search-btn").click();
      await page.getByTestId("global-search-modal").waitFor();
      await assertCleanTouchPage(page, `${vp.name} 全局搜索`);
      assert.equal(await page.locator(".m-gsearch kbd").count(), 0, `${vp.name}：全局搜索不显示键盘快捷键提示`);
      await page.keyboard.press("Escape");
      await page.getByTestId("global-search-modal").waitFor({ state: "detached" });

      // 首次进画板：自动把板子放进画面中央（不再缩在左上角）
      await open("/draw");
      await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 10_000 });
      await waitForDrawBoardInStageAndStable(page, `${vp.name} 画板`);
      await assertCleanTouchPage(page, `${vp.name} 画板`);
      const boardCenter = await readDrawBoardGeometry(page);
      const boardCenterDiag = formatDrawGeometry(boardCenter);
      assert.equal(boardCenter.inStage, true, `${vp.name}：横放平板首次进画板能看到整块板（${boardCenterDiag}）`);
      assert.ok(
        boardCenter.centerDx <= boardCenter.stageW * 0.12,
        `${vp.name}：板子居中而非缩在左上角（dx=${boardCenter.centerDx}，${boardCenterDiag}）`,
      );

      // 创作窗口横放：右栏独立可滚，底部按钮始终可见可点
      await open("/");
      await page.getByTestId("home-make-image").click();
      await page.getByTestId("make-sheet").waitFor();
      await page.waitForTimeout(300);
      await assertCleanTouchPage(page, `${vp.name} 创作窗口`);
      const makeLand = await page.evaluate(() => {
        const form = document.querySelector(".m-make-form");
        const pri = document.querySelector('[data-testid="make-primary-btn"]').getBoundingClientRect();
        const cs = getComputedStyle(form);
        return {
          overflowY: cs.overflowY,
          priVisible: pri.bottom <= window.innerHeight + 1 && pri.height >= 44,
        };
      });
      assert.equal(makeLand.overflowY, "auto", `${vp.name}：右栏支持独立滚动`);
      assert.equal(makeLand.priVisible, true, `${vp.name}：底部按钮始终可见`);

      assert.deepEqual(st.errors, [], `${vp.name} 全程无页面异常`);
    } finally {
      await context.close();
    }
  }

  // ========== 3. 竖放平板全部弹层限宽与急停直达（材料/功率/移头/连接/搜索/确认框/正在雕刻） ==========
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: { width: 820, height: 1180 },
      touch: true,
      theme: "light",
    });
    try {
      st.recent = makeRecent(st);
      await open("/");

      // 全局搜索
      await page.getByTestId("top-search-btn").click();
      const gsearch = page.getByTestId("global-search-modal");
      await gsearch.waitFor();
      const gsBox = await gsearch.boundingBox();
      assert.ok(gsBox.width <= 620, `竖放搜索弹层限宽不贴满屏（实际 ${gsBox.width}）`);
      await assertCleanTouchPage(page, "p820 搜索弹层");
      await page.keyboard.press("Escape");

      // 设备连接弹层
      await page.locator("#nav-hardware-status").click();
      const conn = page.locator("#device-connection-modal");
      await conn.waitFor();
      const connBox = await conn.boundingBox();
      assert.ok(connBox.width <= 600, `竖放设备连接弹层限宽（实际 ${connBox.width}）`);
      await assertCleanTouchPage(page, "p820 设备连接弹层");
      await page.keyboard.press("Escape");

      // 材料与功率挑选卡 + 开刻确认框
      await page.getByTestId("home-make-text").click();
      await page.getByTestId("make-sheet").waitFor();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.getByTestId("make-row-material").click();
      const popMat = page.locator(".m-pop");
      await popMat.waitFor();
      const popMatBox = await popMat.boundingBox();
      assert.ok(popMatBox.width <= 520, `竖放材料挑选卡限宽（实际 ${popMatBox.width}）`);
      await assertCleanTouchPage(page, "p820 材料挑选卡");
      await page.keyboard.press("Escape");

      await page.getByTestId("make-row-power").click();
      const popPow = page.locator(".m-pop");
      await popPow.waitFor();
      const popPowBox = await popPow.boundingBox();
      assert.ok(popPowBox.width <= 520, `竖放功率挑选卡限宽（实际 ${popPowBox.width}）`);
      await assertCleanTouchPage(page, "p820 功率挑选卡");
      await page.keyboard.press("Escape");

      // 确认框
      await page.getByTestId("make-primary-btn").click();
      const dlg = page.getByTestId("app-dialog");
      await dlg.waitFor();
      const dlgBox = await dlg.boundingBox();
      assert.ok(dlgBox.width <= 520, `竖放确认框限宽（实际 ${dlgBox.width}）`);
      await assertCleanTouchPage(page, "p820 开刻确认框");
      await page.keyboard.press("Escape");
      await page.keyboard.press("Escape");

      // 移动激光头弹层
      await open("/device/laser");
      await page.locator("#laser-open-jog").click();
      const jog = page.locator("#laser-jog");
      await jog.waitFor();
      const jogBox = await jog.boundingBox();
      assert.ok(jogBox.width <= 600, `竖放移头弹层限宽（实际 ${jogBox.width}）`);
      await assertCleanTouchPage(page, "p820 移头弹层");
      await page.keyboard.press("Escape");

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // 正在雕刻面板限宽 + 首页运行态大卡片
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: { width: 820, height: 1180 },
      touch: true,
      theme: "light",
      jobs: [{
        job_id: "job-tab-run",
        workflow_id: "wf-t1",
        mode: "network",
        target: "192.0.2.10:23",
        state: "running",
        phase: "streaming",
        lines_sent: 48,
        total_lines: 100,
        elapsed_ms: 44_000,
      }],
    });
    try {
      st.recent = makeRecent(st);
      await open("/");
      const dock = page.locator("#job-progress-dock");
      await dock.waitFor();
      const dockBox = await dock.boundingBox();
      assert.ok(dockBox.width <= 520, `竖放正在雕刻面板应限宽不贴满整屏（实际 ${dockBox.width}）`);
      await assertCleanTouchPage(page, "p820 正在雕刻面板");
      await page.locator("#job-progress-minimize").click();
      await dock.waitFor({ state: "detached" });
      await assertCleanTouchPage(page, "p820 正在雕刻首页");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 4. 旋转（820×1180 ↔ 1180×820）与软键盘弹出不丢状态、不跳布局 ==========
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: { width: 820, height: 1180 },
      touch: true,
      theme: "light",
    });
    try {
      st.recent = makeRecent(st);

      // 4a. 材料页左栏搜索词跨旋转保留且 SplitTabView 不卸载
      await open("/material-lab");
      const matSearch = page.getByTestId("materials-search-input");
      await matSearch.fill("亚");
      await page.evaluate(() => {
        window.__matSearchNode = document.querySelector('[data-testid="materials-search-input"]');
      });
      await page.setViewportSize({ width: 1180, height: 820 });
      await page.waitForFunction(() => document.documentElement.classList.contains("is-tablet-landscape"));
      assert.equal(await matSearch.inputValue(), "亚", "竖转横材料搜索词不丢");
      assert.equal(
        await page.evaluate(() => window.__matSearchNode === document.querySelector('[data-testid="materials-search-input"]')),
        true,
        "竖转横左栏 DOM 不重建",
      );
      await page.setViewportSize({ width: 820, height: 1180 });
      await page.waitForFunction(() => document.documentElement.classList.contains("is-tablet-portrait"));
      assert.equal(await matSearch.inputValue(), "亚", "横转竖材料搜索词仍在");

      // 4b. 创作窗口打开 + 已填文字跨旋转保留 + 竖放/横放软键盘不跳布局
      await open("/");
      await page.getByTestId("home-make-text").click();
      await page.getByTestId("make-sheet").waitFor();
      const textInput = page.getByTestId("make-text-input");
      await textInput.fill("平板旋转保留测试");
      await textInput.focus();
      // 竖放弹软键盘：高度压矮但宽度不变 -> 不跳成手机横放，保留竖放平板布局与输入
      await page.setViewportSize({ width: 820, height: 500 });
      await page.waitForFunction(() => document.documentElement.classList.contains("is-keyboard-open"));
      const clsPortraitKbd = await page.evaluate(() => document.documentElement.className);
      assert.match(clsPortraitKbd, /\bis-tablet-portrait\b/, "竖放弹键盘保持竖放平板布局");
      assert.doesNotMatch(clsPortraitKbd, /\bis-phone-landscape\b/, "竖放弹键盘绝不误跳手机横放");
      assert.equal(await textInput.inputValue(), "平板旋转保留测试");
      await page.setViewportSize({ width: 820, height: 1180 });
      await page.waitForFunction(() => !document.documentElement.classList.contains("is-keyboard-open"));

      // 旋转到横放：弹层与文字仍在
      await page.setViewportSize({ width: 1180, height: 820 });
      await page.waitForFunction(() => document.documentElement.classList.contains("is-tablet-landscape"));
      assert.equal(await page.getByTestId("make-sheet").isVisible(), true, "竖转横创作弹层不关");
      assert.equal(await textInput.inputValue(), "平板旋转保留测试", "竖转横输入内容不丢");

      // 横放弹软键盘：高度压到 420，不跳成手机布局，输入内容不丢
      await textInput.focus();
      await page.setViewportSize({ width: 1180, height: 420 });
      await page.waitForTimeout(200);
      const clsLandKbd = await page.evaluate(() => document.documentElement.className);
      assert.match(clsLandKbd, /\bis-tablet-landscape\b/, "横放弹键盘保持横放平板布局");
      assert.doesNotMatch(clsLandKbd, /\bis-phone\b/, "横放弹键盘绝不跳成手机布局");
      assert.equal(await textInput.inputValue(), "平板旋转保留测试");
      await page.setViewportSize({ width: 1180, height: 820 });
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      // 4c. 画板旋转（横 ↔ 竖）保留画布与材料板
      await open("/draw");
      await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 10_000 });
      await page.setViewportSize({ width: 820, height: 1180 });
      await page.waitForFunction(() => document.documentElement.classList.contains("is-tablet-portrait"));
      assert.equal(await page.locator('[data-testid="draw-board"]').isVisible(), true, "画板旋转后材料板仍在");
      assert.equal(await page.locator(".excalidraw canvas.static").isVisible(), true, "画板旋转后画布仍在");

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 5. 真实触摸（CDP Input.dispatchTouchEvent）拖照片对比与画板材料板 ==========
  {
    const photoPng = makeTinyPng(240, 160);
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: { width: 820, height: 1180 },
      touch: true,
      theme: "light",
      handler: (p, body, state) => {
        if (p === "/api/upload" || p === "/api/upload/raw") {
          return {
            file_path: "uploads/tablet-photo.png",
            preview_url: "/preview?path=uploads/tablet-photo.png",
            size_bytes: photoPng.length,
          };
        }
        if (p === "/api/workflow" && body.action === "preview") {
          return state.workflow("wf-img-1", {
            source_type: "image",
            artifacts: {
              ...state.workflow("wf-img-1").artifacts,
              mode: "raster",
              image_file: "wf-img-1.png",
              source_image_file: "uploads/tablet-photo.png",
              width_mm: 60,
              height_mm: 40,
            },
          });
        }
        return null;
      },
    });
    try {
      const cdp = await context.newCDPSession(page);

      // 5a. 创作窗口照片对比：真实触摸拖动手柄改变分界
      await open("/");
      await page.getByTestId("home-make-image").click();
      await page.getByTestId("make-sheet").waitFor();
      await page.getByTestId("make-image-file-input").setInputFiles({
        name: "tablet-photo.png",
        mimeType: "image/png",
        buffer: photoPng,
      });
      const cmp = page.getByTestId("make-photo-compare");
      await cmp.waitFor({ timeout: 10_000 });
      const handle = page.getByTestId("make-compare-handle");
      await handle.waitFor();
      const beforeX = Number(await cmp.getAttribute("data-compare-x"));
      const cmpBox = await cmp.boundingBox();
      const hBox = await handle.boundingBox();
      await touchDrag(
        cdp,
        hBox.x + hBox.width / 2,
        hBox.y + hBox.height / 2,
        cmpBox.x + cmpBox.width * 0.2,
        hBox.y + hBox.height / 2,
        10,
      );
      await page.waitForTimeout(150);
      const afterX = Number(await cmp.getAttribute("data-compare-x"));
      assert.ok(afterX < beforeX - 15, `真实触摸拖对比线应左移分界（before=${beforeX}, after=${afterX}）`);
      await page.keyboard.press("Escape");

      // 5b. 画板材料板：真实触摸拖动手柄移动板子
      await open("/draw");
      const boardHandle = page.locator("#draw-board-handle");
      await boardHandle.waitFor({ timeout: 10_000 });
      await page.waitForTimeout(350);
      const b0 = await page.getByTestId("draw-board").boundingBox();
      const bh0 = await boardHandle.boundingBox();
      await touchDrag(
        cdp,
        bh0.x + bh0.width / 2,
        bh0.y + bh0.height / 2,
        bh0.x + bh0.width / 2 + 70,
        bh0.y + bh0.height / 2 + 45,
        10,
      );
      await page.waitForTimeout(200);
      const b1 = await page.getByTestId("draw-board").boundingBox();
      assert.ok(
        Math.hypot(b1.x - b0.x, b1.y - b0.y) >= 20,
        `真实触摸拖材料板手柄应移动板子（dx=${(b1.x - b0.x).toFixed(1)}, dy=${(b1.y - b0.y).toFixed(1)}）`,
      );

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 6. 慢速平板（1/4/8/14 倍 CPU 限速 × 各 5 次）首次进画板居中、用户平移后不拉回与电脑端不自动居中 ==========
  for (const rate of [1, 4, 8, 14]) {
    for (let attempt = 1; attempt <= 5; attempt += 1) {
      const { context, page, st, open } = await openApp(env, {
        kind: "local",
        viewport: { width: 1024, height: 768 },
        touch: true,
        theme: "light",
      });
      try {
        page.setDefaultTimeout(20_000);
        await open("/settings");
        const cdp = await context.newCDPSession(page);
        if (rate > 1) {
          await cdp.send("Emulation.setCPUThrottlingRate", { rate });
        }
        await open("/draw");
        await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 20_000 });
        const label = `慢平板 ${rate}x #${attempt}`;
        const firstReady = await readDrawBoardGeometry(page);
        const firstDiag = formatDrawGeometry(firstReady);
        assert.equal(firstReady.inStage, true, `${label}：data-ready=true 首帧整块材料板须已在画面内（${firstDiag}）`);
        assert.ok(
          firstReady.centerDx <= firstReady.stageW * 0.12,
          `${label}：data-ready=true 首帧材料板须居中而非偏左（dx=${firstReady.centerDx.toFixed(1)}，${firstDiag}）`,
        );
        const settled = await waitForDrawBoardInStageAndStable(page, label, { timeoutMs: 12_000 });
        const settledDiag = formatDrawGeometry(settled);
        assert.ok(
          settled.centerDx <= settled.stageW * 0.12,
          `${label}：稳定后材料板仍须保持居中（dx=${settled.centerDx.toFixed(1)}，${settledDiag}）`,
        );

        // 在 8x 最后一轮顺带验证：用户主动平移画布后，后续预览落定、切走再回来、旋转屏幕均绝不再把视图抢回中心
        if (rate === 8 && attempt === 5) {
          const stBox = settled.stage;
          await page.mouse.move(stBox.left + stBox.width / 2, stBox.top + stBox.height / 2);
          await page.mouse.wheel(320, 140);
          await page.waitForTimeout(200);
          const panned = await readDrawBoardGeometry(page);
          assert.ok(
            panned.centerDx > panned.stageW * 0.22,
            `用户主动平移后材料板应离开画面中心（实测 dx=${panned.centerDx.toFixed(1)}）`,
          );
          const pannedCenterX = (panned.board.left + panned.board.right) / 2;
          await page.evaluate(() => {
            history.pushState({}, "", "/settings");
            dispatchEvent(new PopStateEvent("popstate"));
          });
          await page.locator("#draw-keepalive").waitFor({ state: "hidden" });
          await page.evaluate(() => {
            history.pushState({}, "", "/draw");
            dispatchEvent(new PopStateEvent("popstate"));
          });
          await page.locator("#draw-keepalive").waitFor({ state: "visible" });
          await page.waitForTimeout(200);
          const afterSwitch = await readDrawBoardGeometry(page);
          const afterSwitchCenterX = (afterSwitch.board.left + afterSwitch.board.right) / 2;
          assert.ok(
            Math.abs(afterSwitchCenterX - pannedCenterX) <= 4,
            `切页再回画板不得把用户平移过的画布拉回中心（beforeCenterX=${pannedCenterX.toFixed(1)}, afterCenterX=${afterSwitchCenterX.toFixed(1)}）`,
          );
          await page.setViewportSize({ width: 820, height: 1180 });
          await page.waitForFunction(() => document.documentElement.classList.contains("is-tablet-portrait"));
          await page.setViewportSize({ width: 1024, height: 768 });
          await page.waitForFunction(() => document.documentElement.classList.contains("is-tablet-landscape"));
          await page.waitForTimeout(200);
          const afterRotate = await readDrawBoardGeometry(page);
          assert.ok(
            afterRotate.centerDx > afterRotate.stageW * 0.2,
            `旋转屏幕后仍保留用户平移后的视图，不得重跑首次居中（dx=${afterRotate.centerDx.toFixed(1)}）`,
          );
        }

        if (rate > 1) {
          await cdp.send("Emulation.setCPUThrottlingRate", { rate: 1 });
        }
        assert.deepEqual(st.errors, [], `${label} 无页面异常`);
      } finally {
        await context.close();
      }
    }
  }

  // 6b. 远端场景尚在恢复途中用户已主动平移画布时，恢复完成后绝不再抢回中心
  {
    let releaseState = null;
    const stateGate = new Promise((resolve) => {
      releaseState = resolve;
    });
    const delayedScene = JSON.stringify({
      version: 1,
      elements: [{
        id: "rect-delayed",
        type: "rectangle",
        x: 100,
        y: 200,
        width: 140,
        height: 90,
        angle: 0,
        strokeColor: "#1971c2",
        backgroundColor: "#1971c2",
        fillStyle: "solid",
        strokeWidth: 2,
        strokeStyle: "solid",
        roughness: 0,
        opacity: 100,
        groupIds: [],
        frameId: null,
        roundness: null,
        seed: 11,
        version: 1,
        versionNonce: 1,
        isDeleted: false,
        boundElements: null,
        updated: 1,
        link: null,
        locked: false,
      }],
      appState: { viewBackgroundColor: "transparent" },
      files: {},
      filesDropped: false,
    });
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: { width: 1024, height: 768 },
      touch: true,
      theme: "light",
      handler: async (p) => {
        if (p === "/api/draw/state") {
          await stateGate;
          return { exists: true, scene: delayedScene, last_preview: null, form: { material: "椴木", thickness_mm: "3" } };
        }
        return null;
      },
    });
    try {
      await open("/draw");
      await page.locator(".excalidraw canvas.interactive").waitFor({ timeout: 15_000 });
      const stageRect = await page.getByTestId("draw-stage").boundingBox();
      await page.mouse.move(stageRect.x + stageRect.width / 2, stageRect.y + stageRect.height / 2);
      await page.mouse.wheel(220, 120);
      await page.waitForTimeout(120);
      releaseState();
      await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 15_000 });
      await page.waitForTimeout(250);
      const afterHydrate = await readDrawBoardGeometry(page);
      assert.ok(
        afterHydrate.centerDx > afterHydrate.stageW * 0.25,
        `恢复途中用户已平移画布后，远端恢复完成不得再把视图抢回中心（实测 dx=${afterHydrate.centerDx.toFixed(1)}）`,
      );
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // 6c. 电脑鼠标端保持原有视图位置，不执行触屏首次自动居中
  {
    const offCenterDesktopScene = JSON.stringify({
      version: 1,
      elements: [{
        id: "rect-desk",
        type: "rectangle",
        x: 100,
        y: 200,
        width: 140,
        height: 90,
        angle: 0,
        strokeColor: "#1971c2",
        backgroundColor: "#1971c2",
        fillStyle: "solid",
        strokeWidth: 2,
        strokeStyle: "solid",
        roughness: 0,
        opacity: 100,
        groupIds: [],
        frameId: null,
        roundness: null,
        seed: 11,
        version: 1,
        versionNonce: 1,
        isDeleted: false,
        boundElements: null,
        updated: 1,
        link: null,
        locked: false,
      }],
      appState: { viewBackgroundColor: "transparent", scrollX: -260, scrollY: -120, zoom: { value: 1 } },
      files: {},
      filesDropped: false,
    });
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1280, height: 800 },
      touch: false,
      theme: "light",
      handler: (p) => {
        if (p === "/api/draw/state") {
          return { exists: true, scene: offCenterDesktopScene, last_preview: null, form: { material: "椴木", thickness_mm: "3" } };
        }
        return null;
      },
    });
    try {
      await open("/draw");
      await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 15_000 });
      await page.waitForTimeout(300);
      const deskGeom = await readDrawBoardGeometry(page);
      assert.ok(
        deskGeom.centerDx > 400,
        `电脑鼠标端首次进入画板应保留存档视口，不得自动居中（实测 dx=${deskGeom.centerDx.toFixed(1)}）`,
      );
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // 6d. /api/draw/state 迟迟不响应时，电脑端与触屏端均在 2 秒内暂对齐显示材料板；
  // 随后接口返回偏离中心的远端图形（即使旧预览 /api/workflow status 一直挂起），触屏端仍重新对齐并居中一次
  {
    const makeLateOffCenterScene = (id) =>
      JSON.stringify({
        version: 1,
        elements: [{
          id,
          type: "rectangle",
          x: 1400,
          y: 950,
          width: 160,
          height: 100,
          angle: 0,
          strokeColor: "#1971c2",
          backgroundColor: "#1971c2",
          fillStyle: "solid",
          strokeWidth: 2,
          strokeStyle: "solid",
          roughness: 0,
          opacity: 100,
          groupIds: [],
          frameId: null,
          roundness: null,
          seed: 19,
          version: 1,
          versionNonce: 1,
          isDeleted: false,
          boundElements: null,
          updated: 1,
          link: null,
          locked: false,
        }],
        appState: { viewBackgroundColor: "transparent", scrollX: 0, scrollY: 0, zoom: { value: 1 } },
        files: {},
        filesDropped: false,
      });

    // 电脑端：/api/draw/state 挂起时 2 秒内出现材料板且在画面内；放行后板子对齐新图形且不强拉视口
    let releaseDeskState = null;
    const deskStateGate = new Promise((resolve) => {
      releaseDeskState = resolve;
    });
    const deskApp = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1280, height: 800 },
      touch: false,
      theme: "light",
      handler: async (p) => {
        if (p === "/api/draw/state") {
          await deskStateGate;
          return {
            exists: true,
            scene: makeLateOffCenterScene("rect-late-desk"),
            last_preview: null,
            form: { material: "椴木", thickness_mm: "3" },
          };
        }
        return null;
      },
    });
    try {
      await deskApp.open("/draw");
      await deskApp.page.locator(".excalidraw canvas.interactive").waitFor({ timeout: 15_000 });
      const t0Desk = Date.now();
      await deskApp.page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 2000 });
      const deskAppearMs = Date.now() - t0Desk;
      const deskProv = await readDrawBoardGeometry(deskApp.page);
      assert.equal(deskProv.inStage, true, `电脑端 /api/draw/state 挂起时暂显板子须在画面内（${formatDrawGeometry(deskProv)}）`);
      assert.ok(deskAppearMs <= 2000, `电脑端材料板须在 2s 内出现（实际 ${deskAppearMs}ms）`);

      releaseDeskState();
      await deskApp.page.waitForFunction(
        () => (localStorage.getItem("moss.draw.scene.v1") || "").includes("rect-late-desk"),
        null,
        { timeout: 5000 },
      );
      await deskApp.page.waitForTimeout(150);
      const deskAfter = await readDrawBoardGeometry(deskApp.page);
      assert.ok(
        deskAfter.centerDx > 400,
        `电脑端迟到场景恢复后保持原视口不自动居中（实测 dx=${deskAfter.centerDx.toFixed(1)}）`,
      );
      assert.deepEqual(deskApp.st.errors, []);
    } finally {
      releaseDeskState?.();
      await deskApp.context.close();
    }

    // 触屏端：/api/draw/state 挂起时 2 秒内出现材料板且居中；放行偏心图形（且 /api/workflow status 挂起不回）后须重新居中并与图案对齐
    let releaseTouchState = null;
    const touchStateGate = new Promise((resolve) => {
      releaseTouchState = resolve;
    });
    let releaseHangWorkflow = null;
    const hangWorkflowGate = new Promise((resolve) => {
      releaseHangWorkflow = resolve;
    });
    const touchApp = await openApp(env, {
      kind: "local",
      viewport: { width: 1024, height: 768 },
      touch: true,
      theme: "light",
      handler: async (p, body) => {
        if (p === "/api/draw/state") {
          await touchStateGate;
          return {
            exists: true,
            scene: makeLateOffCenterScene("rect-late-touch"),
            last_preview: JSON.stringify({ workflowId: "wf-hang-1", sceneRev: "rect-late-touch:1:1", formSig: "{}" }),
            form: { material: "椴木", thickness_mm: "3" },
          };
        }
        if (p === "/api/workflow" && body?.action === "status" && body?.workflow_id === "wf-hang-1") {
          await hangWorkflowGate;
          return null;
        }
        return null;
      },
    });
    try {
      await touchApp.open("/draw");
      await touchApp.page.locator(".excalidraw canvas.interactive").waitFor({ timeout: 15_000 });
      const t0Touch = Date.now();
      await touchApp.page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 2000 });
      const touchAppearMs = Date.now() - t0Touch;
      const touchProv = await readDrawBoardGeometry(touchApp.page);
      assert.equal(touchProv.inStage, true, `触屏端 /api/draw/state 挂起时暂显板子须在画面内（${formatDrawGeometry(touchProv)}）`);
      assert.ok(touchAppearMs <= 2000, `触屏端材料板须在 2s 内出现（实际 ${touchAppearMs}ms）`);

      releaseTouchState();
      await touchApp.page.waitForFunction(
        () => (localStorage.getItem("moss.draw.scene.v1") || "").includes("rect-late-touch"),
        null,
        { timeout: 5000 },
      );
      const touchRestored = await waitForDrawBoardInStageAndStable(touchApp.page, "触屏迟到场景重居中", { timeoutMs: 5000 });
      assert.ok(
        touchRestored.centerDx <= touchRestored.stageW * 0.12,
        `触屏端迟到偏心图形恢复后须重新居中（dx=${touchRestored.centerDx.toFixed(1)}，${formatDrawGeometry(touchRestored)}）`,
      );
      await touchApp.page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
      const alignDiff = await touchApp.page.evaluate(() => {
        const stage = document.querySelector('[data-testid="draw-stage"]').getBoundingClientRect();
        const board = document.querySelector('[data-testid="draw-board"]').getBoundingClientRect();
        const scene = JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}");
        const el = (scene.elements || []).find((item) => item.id === "rect-late-touch");
        const z = scene.appState.zoom.value;
        const rectCx = stage.left + (el.x + el.width / 2 + scene.appState.scrollX) * z;
        const rectCy = stage.top + (el.y + el.height / 2 + scene.appState.scrollY) * z;
        const boardCx = (board.left + board.right) / 2;
        const boardCy = (board.top + board.bottom) / 2;
        return Math.hypot(rectCx - boardCx, rectCy - boardCy);
      });
      assert.ok(alignDiff <= 2, `触屏端迟到图形恢复后图案中心须与材料板中心对齐（误差 ${alignDiff.toFixed(2)}px）`);
      assert.deepEqual(touchApp.st.errors, []);
    } finally {
      releaseTouchState?.();
      releaseHangWorkflow?.();
      await touchApp.context.close();
    }
  }

  console.log("TABLET_LAYOUT_BROWSER_TEST=PASS");
} finally {
  await env.close();
}

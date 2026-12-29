// 平板画板几何测量与稳定等待助手，供 tablet-layout 与 tablet-draw-slow 共用。
import assert from "node:assert/strict";

export function rectsClose(a, b, eps = 0.5) {
  if (!a || !b) return false;
  return (
    Math.abs(a.left - b.left) <= eps &&
    Math.abs(a.top - b.top) <= eps &&
    Math.abs(a.width - b.width) <= eps &&
    Math.abs(a.height - b.height) <= eps
  );
}

export function formatDrawGeometry(g) {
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

export async function readDrawBoardGeometry(page) {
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

export async function waitForDrawBoardInStageAndStable(page, label, { timeoutMs = 5000, pollMs = 50, stableSamples = 3 } = {}) {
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

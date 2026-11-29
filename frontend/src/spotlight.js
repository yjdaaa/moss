/**
 * 卡片聚光（曜石设计）：光标在 .hud-card 上移动时写入 --mx / --my，供 CSS 径向渐变使用。
 * 通过 requestAnimationFrame 合并高回报率鼠标事件，避免每次 pointermove 触发同步强制重排。
 */
export function installCardSpotlight(doc = globalThis.document) {
  if (!doc?.addEventListener) return () => {};
  const reduce = globalThis.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;
  if (reduce) return () => {};

  const requestFrame = globalThis.requestAnimationFrame?.bind(globalThis);
  const cancelFrame = globalThis.cancelAnimationFrame?.bind(globalThis);
  let rafId = 0;
  let pendingTarget = null;
  let pendingX = 0;
  let pendingY = 0;
  let lastCard = null;
  let lastX = NaN;
  let lastY = NaN;

  const isScrolling = () => doc.documentElement?.dataset?.scrolling === "true";

  const flush = () => {
    rafId = 0;
    if (isScrolling()) return;
    const card = pendingTarget?.closest?.(".hud-card");
    if (!card) return;
    const rect = card.getBoundingClientRect();
    const x = Math.round(pendingX - rect.left);
    const y = Math.round(pendingY - rect.top);
    if (card === lastCard && x === lastX && y === lastY) return;
    lastCard = card;
    lastX = x;
    lastY = y;
    card.style.setProperty("--mx", `${x}px`);
    card.style.setProperty("--my", `${y}px`);
  };

  const onMove = (event) => {
    if (isScrolling()) return;
    pendingTarget = event.target;
    pendingX = event.clientX;
    pendingY = event.clientY;
    if (!requestFrame) {
      flush();
      return;
    }
    if (!rafId) {
      rafId = requestFrame(flush);
    }
  };

  doc.addEventListener("pointermove", onMove, { passive: true });
  return () => {
    if (rafId && cancelFrame) cancelFrame(rafId);
    doc.removeEventListener("pointermove", onMove);
  };
}

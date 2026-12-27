/**
 * 弹层收起视觉影子（只给眼睛看，绝不干扰真实弹层卸载、焦点、Esc、modalStack、DialogEstop 与急停）：
 * - 真实弹层照旧立即卸载；卸载或 open 变假前克隆面板外观挂到 body，按 ω=24 / ζ=1 约 0.2s 收完即删；
 * - 严格隔离：aria-hidden="true" + inert + pointer-events:none，剥除全部 id / data-* / name / role / tabindex 与旧遮罩类；
 * - 层级绝不高于原弹层，且硬封顶在 199（永远低于 --m-z-nav-estop: 200 与补位急停 2147483000）；
 * - 禁止影子的场景：减少动态效果、因急停关闭（按下急停时立即清掉全部已有影子）、同刻换成另一弹层、含密钥/密码的弹层；
 * - 画布/视频取不到有效像素时替换为静态底色块，绝不闪黑；保留收起前的内部滚动位置。
 */
import { useEffect, useLayoutEffect } from "react";
import { estopPressCount, onEstopPressed } from "../shared/job/estopBus.js";
import { SPRING_PRESETS, createSpring, prefersReducedMotion } from "./spring.js";

const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

/** 永远低于顶栏急停 --m-z-nav-estop (200) 与补位急停 (2147483000)。 */
const MAX_GHOST_Z_INDEX = 199;
/** 同一刻（React 同批 commit 或微任务内）开启新弹层时，取消刚生成的旧影子。 */
const REPLACE_WINDOW_MS = 80;
/** 急停触发后极短窗口内关闭的弹层均视为急停相关，不播放收起影子。 */
const ESTOP_SUPPRESS_MS = 160;
/** 即使后台页 RAF 被节流，最晚 420ms 必删（远小于 0.6s 上限）。 */
const MAX_GHOST_LIFETIME_MS = 420;
const SNAPSHOT_MAX_SIDE = 1024;

const SENSITIVE_SELECTORS = [
  '[data-sensitive-overlay="true"]',
  '[data-testid="key-manager-drawer-root"]',
  "[data-key-value]",
  "[data-key-reveal-btn]",
  'input[type="password"]',
  'input[data-secret-input="true"]',
  'input[autocomplete*="password" i]',
].join(", ");

const STRIP_ATTRS = [
  "id",
  "name",
  "role",
  "tabindex",
  "autofocus",
  "for",
  "form",
  "aria-modal",
  "aria-labelledby",
  "aria-describedby",
  "aria-live",
  "aria-label",
  "aria-controls",
  "aria-owns",
];

const STRIP_CLASSES = [
  "mat-modal-backdrop",
  "modal-backdrop",
  "send-overlay",
  "show",
  "m-scrim",
  "m-scrim-over",
];

const activeGhosts = new Set();
let estopInstalled = false;
let lastEstopAt = -Infinity;

function nowMs() {
  return globalThis.performance?.now ? globalThis.performance.now() : Date.now();
}

/** 立刻销毁并移除所有当前在屏的收起影子。 */
export function clearAllOverlayGhosts() {
  for (const ghost of [...activeGhosts]) {
    ghost.destroy();
  }
  activeGhosts.clear();
}

function ensureEstopListener() {
  if (estopInstalled || typeof window === "undefined") return;
  estopInstalled = true;
  onEstopPressed(() => {
    lastEstopAt = nowMs();
    clearAllOverlayGhosts();
  });
}

/** 新弹层打开时调用：若同一刻刚生成旧弹层影子，立即静默取消以免双影重叠。 */
export function notifyOverlayOpened() {
  ensureEstopListener();
  const current = nowMs();
  for (const ghost of [...activeGhosts]) {
    if (current - ghost.createdAt <= REPLACE_WINDOW_MS) {
      ghost.destroy();
    }
  }
}

/** 检测弹层内是否包含密钥、密码或显式敏感标记；命中时绝不创建影子。 */
export function containsSensitiveOverlayContent(root) {
  if (!root) return false;
  if (typeof root.matches === "function" && root.matches(SENSITIVE_SELECTORS)) return true;
  if (typeof root.querySelector === "function" && root.querySelector(SENSITIVE_SELECTORS)) return true;
  return false;
}

/** 递归清洗克隆节点：去掉全部 id / data-* / name / role / tabindex 及可能被当作弹层的旧类名。 */
export function sanitizeGhostTree(root) {
  if (!root || typeof root !== "object") return root;
  const cleanElement = (el) => {
    if (!el || el.nodeType !== 1) return;
    for (const attr of STRIP_ATTRS) {
      el.removeAttribute?.(attr);
    }
    if (el.attributes) {
      const dataNames = [];
      for (let i = 0; i < el.attributes.length; i += 1) {
        const attrName = el.attributes[i]?.name;
        if (attrName && attrName.startsWith("data-")) {
          dataNames.push(attrName);
        }
      }
      for (const name of dataNames) {
        el.removeAttribute(name);
      }
    }
    if (el.classList) {
      for (const cls of STRIP_CLASSES) {
        el.classList.remove(cls);
      }
    }
    const tag = typeof el.tagName === "string" ? el.tagName.toUpperCase() : "";
    if (tag === "SCRIPT" || tag === "IFRAME") {
      el.remove?.();
      return;
    }
    if (tag === "INPUT" || tag === "TEXTAREA") {
      const type = String(el.getAttribute?.("type") || "").toLowerCase();
      const auto = String(el.getAttribute?.("autocomplete") || "").toLowerCase();
      if (type === "password" || auto.includes("password")) {
        el.value = "";
        el.removeAttribute?.("value");
        if (tag === "TEXTAREA") el.textContent = "";
      }
    }
    if (el.children) {
      for (const child of [...el.children]) {
        cleanElement(child);
      }
    }
  };
  cleanElement(root);
  return root;
}

function collectScrollPositions(root) {
  const saved = [];
  const stack = [root];
  let idx = 0;
  while (stack.length > 0) {
    const el = stack.pop();
    if (el.scrollTop > 0 || el.scrollLeft > 0) {
      saved.push([idx, el.scrollTop, el.scrollLeft]);
    }
    idx += 1;
    const children = el.children;
    if (children) {
      for (let i = children.length - 1; i >= 0; i -= 1) {
        stack.push(children[i]);
      }
    }
  }
  return saved;
}

function restoreScrollPositions(root, saved) {
  if (!saved || saved.length === 0) return;
  let ptr = 0;
  const stack = [root];
  let idx = 0;
  while (stack.length > 0 && ptr < saved.length) {
    const el = stack.pop();
    if (idx === saved[ptr][0]) {
      el.scrollTop = saved[ptr][1];
      el.scrollLeft = saved[ptr][2];
      ptr += 1;
    }
    idx += 1;
    const children = el.children;
    if (children) {
      for (let i = children.length - 1; i >= 0; i -= 1) {
        stack.push(children[i]);
      }
    }
  }
}

function syncNonSensitiveFormValues(srcRoot, cloneRoot) {
  const srcInputs = srcRoot.querySelectorAll("input, textarea, select");
  const cloneInputs = cloneRoot.querySelectorAll("input, textarea, select");
  const count = Math.min(srcInputs.length, cloneInputs.length);
  for (let i = 0; i < count; i += 1) {
    const src = srcInputs[i];
    const dst = cloneInputs[i];
    if (!src || !dst || src.tagName !== dst.tagName) continue;
    const type = String(src.type || "").toLowerCase();
    const auto = String(src.getAttribute("autocomplete") || "").toLowerCase();
    const isSecret = type === "password" || src.hasAttribute("data-secret-input") || auto.includes("password");
    if (isSecret) {
      dst.value = "";
      continue;
    }
    if (type === "checkbox" || type === "radio") {
      dst.checked = src.checked;
    } else if (src.tagName === "SELECT") {
      dst.selectedIndex = src.selectedIndex;
    } else {
      dst.value = src.value;
    }
  }
}

function makeMediaFallback(doc, srcEl, win) {
  const placeholder = doc.createElement("div");
  placeholder.className = "m-ghost-media-fallback";
  const rect = srcEl.getBoundingClientRect?.();
  if (rect && rect.width > 0 && rect.height > 0) {
    placeholder.style.width = `${rect.width}px`;
    placeholder.style.height = `${rect.height}px`;
  }
  const cs = win?.getComputedStyle?.(srcEl);
  if (cs?.borderRadius) placeholder.style.borderRadius = cs.borderRadius;
  return placeholder;
}

function hasVisibleSamplePixels(ctx, w, h) {
  const coords = [
    [0.5, 0.5],
    [0.2, 0.2],
    [0.8, 0.2],
    [0.2, 0.8],
    [0.8, 0.8],
    [0.5, 0.2],
    [0.5, 0.8],
    [0.2, 0.5],
    [0.8, 0.5],
  ];
  for (const [rx, ry] of coords) {
    const px = Math.min(w - 1, Math.max(0, Math.floor(w * rx)));
    const py = Math.min(h - 1, Math.max(0, Math.floor(h * ry)));
    const data = ctx.getImageData(px, py, 1, 1).data;
    if (data[3] > 0) return true;
  }
  return false;
}

function snapshotMediaElements(doc, srcRoot, cloneRoot, win) {
  const srcMedia = srcRoot.querySelectorAll("canvas, video");
  const cloneMedia = cloneRoot.querySelectorAll("canvas, video");
  const count = Math.min(srcMedia.length, cloneMedia.length);
  for (let i = 0; i < count; i += 1) {
    const src = srcMedia[i];
    const dst = cloneMedia[i];
    if (!src || !dst || !dst.parentNode) continue;
    const isVideo = src.tagName === "VIDEO";
    const srcW = isVideo ? src.videoWidth : src.width;
    const srcH = isVideo ? src.videoHeight : src.height;
    const ready = isVideo ? src.readyState >= 2 && srcW > 0 && srcH > 0 : srcW > 0 && srcH > 0;

    let copied = null;
    if (ready) {
      try {
        const scale = Math.min(1, SNAPSHOT_MAX_SIDE / Math.max(srcW, srcH));
        const w = Math.max(1, Math.round(srcW * scale));
        const h = Math.max(1, Math.round(srcH * scale));
        const snap = doc.createElement("canvas");
        snap.width = w;
        snap.height = h;
        const ctx = snap.getContext("2d", { willReadFrequently: true });
        if (ctx) {
          ctx.drawImage(src, 0, 0, w, h);
          // WebGL 未开 preserveDrawingBuffer 时 drawImage 得到全透明，用静态底色代替防止闪黑
          if (hasVisibleSamplePixels(ctx, w, h)) {
            snap.className = dst.className || "";
            const rect = src.getBoundingClientRect?.();
            if (rect && rect.width > 0 && rect.height > 0) {
              snap.style.width = `${rect.width}px`;
              snap.style.height = `${rect.height}px`;
            }
            copied = snap;
          }
        }
      } catch {
        copied = null;
      }
    }
    dst.parentNode.replaceChild(copied || makeMediaFallback(doc, src, win), dst);
  }
}

export function resolveGhostZIndex(origZIndex) {
  const parsed = Number.parseInt(String(origZIndex ?? "115"), 10);
  const safeOrig = Number.isFinite(parsed) && parsed > 0 ? parsed : 115;
  return Math.min(safeOrig, MAX_GHOST_Z_INDEX);
}

/**
 * 为正在关闭/卸载的弹层创建一个只给眼睛看的收起影子。
 * 成功挂载返回句柄 `{ destroy }`；被任一安全/策略条件跳过时返回 `null`。
 */
export function spawnOverlayGhost({
  backdropEl,
  panelEl,
  sensitive = false,
  closedByEstop = false,
  openedAtEstopCount = null,
} = {}) {
  if (typeof document === "undefined" || typeof window === "undefined") return null;
  ensureEstopListener();

  if (sensitive || closedByEstop) return null;
  if (prefersReducedMotion(window)) return null;
  const now = nowMs();
  if (now - lastEstopAt <= ESTOP_SUPPRESS_MS) return null;
  if (openedAtEstopCount !== null && estopPressCount() !== openedAtEstopCount && now - lastEstopAt <= 500) {
    return null;
  }
  if (!backdropEl || !panelEl || !backdropEl.isConnected || !panelEl.isConnected) return null;
  if (backdropEl.hidden) return null;

  const backdropStyle = window.getComputedStyle(backdropEl);
  if (backdropStyle.display === "none" || backdropStyle.visibility === "hidden") return null;

  // 含密钥总管、明文/密文密码框或 RevealableKey 一律绝不克隆影子
  if (containsSensitiveOverlayContent(backdropEl) || containsSensitiveOverlayContent(panelEl)) {
    return null;
  }

  const rect = panelEl.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return null;

  const scrollPositions = collectScrollPositions(panelEl);
  const panelClone = panelEl.cloneNode(true);
  syncNonSensitiveFormValues(panelEl, panelClone);
  snapshotMediaElements(document, panelEl, panelClone, window);
  sanitizeGhostTree(panelClone);

  panelClone.classList.add("m-ghost-panel");
  panelClone.style.left = `${rect.left}px`;
  panelClone.style.top = `${rect.top}px`;
  panelClone.style.width = `${rect.width}px`;
  panelClone.style.height = `${rect.height}px`;

  const host = document.createElement("div");
  host.className = "m-ui m-ghost-layer";
  host.setAttribute("aria-hidden", "true");
  host.setAttribute("inert", "");
  host.inert = true;
  host.style.zIndex = String(resolveGhostZIndex(backdropStyle.zIndex));

  const bg = document.createElement("div");
  bg.className = "m-ghost-bg";
  host.appendChild(bg);
  host.appendChild(panelClone);
  document.body.appendChild(host);

  restoreScrollPositions(panelClone, scrollPositions);

  const isPhone = document.documentElement.classList.contains("is-phone");
  const phoneDropPx = Math.min(Math.max(rect.height * 0.55, 120), 340);
  let alive = true;
  let fallbackTimer = 0;

  const destroy = () => {
    if (!alive) return;
    alive = false;
    window.clearTimeout(fallbackTimer);
    spring.destroy();
    activeGhosts.delete(handle);
    host.remove();
  };

  const spring = createSpring({
    initial: 1,
    eps: 0.004,
    onUpdate: (v) => {
      if (!alive) return;
      const clamped = Math.min(1, Math.max(0, v));
      bg.style.opacity = String(clamped);
      if (isPhone) {
        panelClone.style.transform = `translate3d(0, ${(1 - clamped) * phoneDropPx}px, 0)`;
        panelClone.style.opacity = String(Math.min(1, Math.max(0, clamped * 1.6)));
      } else {
        panelClone.style.transform = `translate3d(0, ${(1 - clamped) * 24}px, 0) scale(${0.93 + 0.07 * clamped})`;
        panelClone.style.opacity = String(Math.min(1, Math.max(0, clamped * 1.25 - 0.25)));
      }
      if (clamped < 0.02) {
        destroy();
      }
    },
    onSettled: destroy,
  });

  const handle = { createdAt: now, destroy };
  activeGhosts.add(handle);
  fallbackTimer = window.setTimeout(destroy, MAX_GHOST_LIFETIME_MS);
  spring.go(0, SPRING_PRESETS.close);
  return handle;
}

/**
 * 挂在随弹层一同挂载/卸载的内层 Portal 宿主组件（`SheetPortal` / `AppDialogPortal`）顶层：
 * 因为宿主 FunctionComponent 是 Portal DOM 节点的父级 Fiber，React 18 在卸载它时
 * 会先同步执行此 `useLayoutEffect` cleanup（此时 DOM 仍在 document.body 上，rect 与 scrollTop 完好），
 * 随后立即移除真实弹层 DOM。
 */
export function useOverlayCloseGhost({
  backdropRef,
  panelRef,
  active = true,
  sensitive = false,
  closedByEstopRef = null,
  shouldSkip = null,
}) {
  useIsomorphicLayoutEffect(() => {
    if (!active) return undefined;
    const openedAtEstopCount = estopPressCount();
    notifyOverlayOpened();
    const backdropEl = backdropRef?.current;
    const panelEl = panelRef?.current;
    return () => {
      if (shouldSkip?.()) return;
      spawnOverlayGhost({
        backdropEl,
        panelEl,
        sensitive,
        closedByEstop: Boolean(closedByEstopRef?.current),
        openedAtEstopCount,
      });
    };
    // 仅在挂载/激活切换或卸载时记录与触发影子
  }, [active, sensitive]);
}

/** 仅供测试重置模块内部时间戳状态。 */
export function _resetOverlayGhostStateForTest() {
  clearAllOverlayGhosts();
  lastEstopAt = -Infinity;
}

/**
 * 状态胶囊原地展开/缩回纯几何与帧插值计算：
 * - 电脑端：面板右缘与上缘对齐状态胶囊（胶囊在急停左边，天然不压急停）；窗口极窄放不下时自动往里收或下移到急停安全线下方；
 * - 手机竖屏：从状态行往下展开，左右各留 14 px，严格低于急停安全线；
 * - 手机横屏或胶囊不可见时返回 null，退回普通 Sheet 样式；
 * - 动画每帧按同一标量弹簧值插值外壳位置/宽/高/圆角，内层内容按 min(w/Bw, h/Bh) 等比缩放，
 *   保证底部单台急停、停下来、确认停稳等按钮从第一帧到终帧全在可见框内、随时点得中、不被 overflow 裁切。
 */

export const CAPSULE_EDGE_GAP = 14;
export const CAPSULE_ESTOP_GAP = 8;

const SHEET_PREFERRED_WIDTHS = Object.freeze({
  lg: 950,
  md: 568,
  sm: 484,
  np: 454,
});

export function preferredWidthForSheetSize(size = "np") {
  return SHEET_PREFERRED_WIDTHS[size] || SHEET_PREFERRED_WIDTHS.np;
}

export function lerpNum(a, b, t) {
  return a + (b - a) * t;
}

/**
 * 纯函数：计算胶囊停靠终态盒模型与安全边界。
 * 返回 `null` 表示当前环境不做胶囊展开（手机横屏或胶囊不可见）。
 */
export function computeCapsuleDockLayout({
  originRect,
  estopRect = null,
  emergencyRect = null,
  viewport,
  isPhone = false,
  isPhoneLandscape = false,
  isTablet = false,
  size = "np",
  panelRadius = 22,
} = {}) {
  if (isPhoneLandscape) return null;
  if (!originRect || originRect.width <= 0 || originRect.height <= 0) return null;
  const vw = Number(viewport?.width) || 0;
  const vh = Number(viewport?.height) || 0;
  if (vw <= 0 || vh <= 0) return null;

  // 胶囊已完全滚出视口外时退回普通打开方式
  if (originRect.right <= 0 || originRect.left >= vw || originRect.bottom <= 0 || originRect.top >= vh) {
    return null;
  }

  const estopSafeTop = estopRect && estopRect.height > 0 ? Math.ceil(estopRect.bottom) + CAPSULE_ESTOP_GAP : 12;
  const emergencySafeTop = emergencyRect && emergencyRect.height > 0 ? Math.ceil(emergencyRect.bottom) + CAPSULE_ESTOP_GAP : 0;
  const safeTop = Math.max(estopSafeTop, emergencySafeTop);

  if (isPhone) {
    const availW = Math.floor(vw - CAPSULE_EDGE_GAP * 2);
    const width = Math.max(200, isTablet ? Math.min(preferredWidthForSheetSize(size), availW) : availW);
    const left = isTablet
      ? Math.max(CAPSULE_EDGE_GAP, Math.min(Math.round(originRect.left), vw - CAPSULE_EDGE_GAP - width))
      : Math.max(0, Math.round((vw - width) / 2));
    const top = Math.max(Math.round(originRect.top), safeTop);
    const maxHeight = Math.max(220, Math.floor(vh - top - CAPSULE_EDGE_GAP));
    return {
      mode: "phone",
      left,
      right: Math.max(0, vw - left - width),
      top,
      width,
      maxHeight,
      radius: panelRadius,
    };
  }

  // 电脑端：优先右缘、上缘对齐状态胶囊（位于急停左侧）；红条在场时整张面板避让到红条底边下方（且仍不压急停）
  const prefW = preferredWidthForSheetSize(size);
  const width = Math.max(260, Math.min(prefW, Math.floor(vw - CAPSULE_EDGE_GAP * 2)));
  let top = Math.max(CAPSULE_ESTOP_GAP, Math.round(originRect.top), emergencySafeTop);
  let rightEdge = Math.min(Math.round(originRect.right), vw - CAPSULE_EDGE_GAP);

  const hasEstop = Boolean(estopRect && estopRect.width > 0 && estopRect.height > 0);
  const collidesEstopVertically = hasEstop && top < estopRect.bottom + CAPSULE_ESTOP_GAP;

  if (collidesEstopVertically) {
    // 右缘严格守在急停左边至少 8px
    rightEdge = Math.min(rightEdge, Math.floor(estopRect.left) - CAPSULE_ESTOP_GAP);
  }

  let left = rightEdge - width;
  if (left < CAPSULE_EDGE_GAP) {
    if (collidesEstopVertically) {
      // 极窄窗口下急停左侧空间放不下整张面板：往里收并下移到急停与红条安全线下方，绝不出屏也不压急停
      top = Math.max(Math.round(originRect.bottom) + CAPSULE_ESTOP_GAP, safeTop);
      left = Math.max(CAPSULE_EDGE_GAP, Math.min(Math.round(originRect.right) - width, vw - CAPSULE_EDGE_GAP - width));
    } else {
      left = CAPSULE_EDGE_GAP;
    }
  }

  // 最后一层硬夹紧：绝不超出左右视口边界
  left = Math.max(CAPSULE_EDGE_GAP, Math.min(left, vw - CAPSULE_EDGE_GAP - width));
  const right = Math.max(CAPSULE_EDGE_GAP, vw - left - width);
  const maxHeight = Math.max(220, Math.floor(vh - top - CAPSULE_EDGE_GAP));

  return {
    mode: "desktop",
    left,
    right,
    top,
    width,
    maxHeight,
    radius: panelRadius,
  };
}

/**
 * 纯函数：给定起点胶囊矩形 A、终态面板矩形 B 与弹簧进度 v（可轻微过冲 > 1），
 * 计算当前帧外壳盒模型、等比内容缩放因子及透明度。
 * 保证即使在过冲峰值也不越出视口或侵入急停区域，且内层内容完整落于外壳框内不裁切按钮。
 */
export function computeCapsuleMorphFrame({
  from,
  to,
  v,
  viewport,
  estopRect = null,
  closing = false,
  offset = null,
} = {}) {
  const safeV = Number.isFinite(v) ? v : 1;
  const clamped = Math.min(1, Math.max(0, safeV));
  const vw = Number(viewport?.width) || 1440;
  const vh = Number(viewport?.height) || 900;

  // 若半途改向且新旧终态尺寸不同，offset 在前段平滑衰减至 0，保证起点零像素跳变
  const decay = offset ? Math.max(0, 1 - Math.abs(safeV - (offset.baseV ?? 0)) / Math.max(0.15, offset.span ?? 0.35)) : 0;

  let width = Math.max(24, lerpNum(from.width, to.width, safeV) + (offset ? offset.dw * decay : 0));
  let height = Math.max(24, lerpNum(from.height, to.height, safeV) + (offset ? offset.dh * decay : 0));
  let left = lerpNum(from.left, to.left, safeV) + (offset ? offset.dx * decay : 0);
  let top = lerpNum(from.top, to.top, safeV) + (offset ? offset.dy * decay : 0);
  const radius = Math.max(8, lerpNum(from.radius, to.radius, safeV));

  // 右对齐场景下过冲（safeV > 1）向左侧与下方自然伸展，绝不向右侵入急停或越出屏幕边缘
  if (safeV > 1) {
    const maxRight = estopRect && estopRect.width > 0 && top < estopRect.bottom + CAPSULE_ESTOP_GAP
      ? Math.floor(estopRect.left) - CAPSULE_ESTOP_GAP
      : vw - 6;
    if (left + width > maxRight) {
      left = maxRight - width;
    }
    if (left < 6) {
      left = 6;
      width = Math.min(width, Math.max(24, maxRight - left));
    }
    if (top + height > vh - 4) {
      height = Math.max(24, vh - 4 - top);
    }
  } else {
    left = Math.max(0, Math.min(left, vw - Math.min(width, vw)));
    top = Math.max(0, Math.min(top, vh - Math.min(height, vh)));
  }

  // 等比缩放取宽/高比例较小值，保证整张面板（含顶部收起与底部急停）始终完整落在外壳框内，绝不被 overflow:hidden 切掉
  const scaleW = to.width > 0 ? width / to.width : 1;
  const scaleH = to.height > 0 ? height / to.height : 1;
  const contentScale = Math.max(0.05, Math.min(scaleW, scaleH));
  const contentOffsetX = Math.max(0, (width - to.width * contentScale) / 2);

  // 展开前 50ms 即可清晰见按钮并点中；收起按演示节奏平滑淡出
  const contentOpacity = closing
    ? Math.min(1, Math.max(0, (clamped - 0.12) * 1.45))
    : Math.min(1, Math.max(0.18, (clamped - 0.02) * 3.5));

  return {
    left,
    top,
    width,
    height,
    radius,
    contentScale,
    contentOffsetX,
    contentOpacity,
    scrimOpacity: clamped,
  };
}

/** 读取浏览器中指定胶囊选择器的实时几何（找不到、隐藏或手机横屏时返回 null）。 */
export function measureOriginCapsule(originSelector, doc = globalThis.document, win = globalThis.window) {
  if (!originSelector || !doc || !win) return null;
  if (doc.documentElement.classList.contains("is-phone-landscape")) return null;
  const el = doc.querySelector(originSelector);
  if (!el || !el.isConnected) return null;
  const cs = win.getComputedStyle(el);
  if (cs.display === "none" || cs.visibility === "hidden") return null;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return null;
  const rawRadius = Number.parseFloat(cs.borderTopLeftRadius);
  const radius = Number.isFinite(rawRadius) && rawRadius > 0
    ? Math.min(rawRadius, rect.height / 2)
    : Math.round(rect.height / 2);
  return {
    el,
    rect: {
      left: rect.left,
      top: rect.top,
      right: rect.right,
      bottom: rect.bottom,
      width: rect.width,
      height: rect.height,
      radius,
    },
  };
}

/** 读取顶栏急停按钮矩形（用于防压急停硬护栏）。 */
export function measureNavEstopRect(doc = globalThis.document) {
  const el = doc?.getElementById?.("nav-estop");
  if (!el || !el.isConnected) return null;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return null;
  return rect;
}

/** 读取全站唯一紧急红条头栏矩形（用于任务面板避让红条）。 */
export function measureEmergencyBarHeadRect(doc = globalThis.document) {
  const el = doc?.getElementById?.("emergency-alert-bar-head");
  if (!el || !el.isConnected) return null;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return null;
  return rect;
}

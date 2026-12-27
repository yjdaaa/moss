import React, { useCallback, useEffect, useRef, useState } from "react";
import { ChevronsLeftRight } from "lucide-react";
import { Segmented } from "../../ui/index.js";
import { prefersReducedMotion } from "../../ui/spring.js";

export const COMPARE_MODES = Object.freeze([
  { value: "both", label: "左右对比" },
  { value: "photo", label: "原图" },
  { value: "burn", label: "刻出来" },
]);

/** 将分界百分比夹紧到 [0, 100]，非法输入回退 50。 */
export function clampSplit(value) {
  const num = Number(value);
  if (!Number.isFinite(num)) return 50;
  return Math.min(100, Math.max(0, Math.round(num * 100) / 100));
}

/** 生成滑块的无障碍朗读文案。 */
export function splitValueText(pct) {
  const rounded = Math.round(clampSplit(pct));
  if (rounded <= 0) return "只看刻出来";
  if (rounded >= 100) return "只看原图";
  return `原图占 ${rounded}%，刻出来占 ${100 - rounded}%`;
}

/**
 * 换算刻后图自身坐标下的左侧裁切百分比：
 * 照片光栅模式下 burnLeftPct=0、burnWidthPct=100，返回值等于 splitPct；
 * 线稿图标模式若刻痕包围盒小于原图，可确保分界线在刻痕图层上像素级对齐。
 */
export function computeBurnClipLeftPct(splitPct, burnLeftPct = 0, burnWidthPct = 100) {
  const split = clampSplit(splitPct);
  const w = Number(burnWidthPct);
  if (!Number.isFinite(w) || w <= 0) return 100;
  const left = Number.isFinite(Number(burnLeftPct)) ? Number(burnLeftPct) : 0;
  return clampSplit(((split - left) / w) * 100);
}

/**
 * 照片“原图 / 刻出来”对比交互状态：
 * - 首次载入或换新照片时从 94% 滑到 50%（减少动态效果时直接 50%）；
 * - 改参数不重来、不重置当前分界；
 * - 电脑端可在整张图上拖动；手机端仅在线/圆钮热区拦截拖拽，图面其余区域保持页面纵向滚动；
 * - 拖动时阻止 mousedown 默认失焦，拖完直接用左右方向键微调。
 */
export function usePhotoCompare({ enabled = false, photoKey = "" } = {}) {
  const [splitPct, setSplitPct] = useState(50);
  const [mode, setMode] = useState("both");
  const [dragging, setDragging] = useState(false);
  const [easing, setEasing] = useState(false);

  const containerRef = useRef(null);
  const rangeRef = useRef(null);
  const activePointerRef = useRef(null);
  const lastRevealedKeyRef = useRef("");
  const revealFramesRef = useRef({ raf1: 0, raf2: 0 });

  const cancelReveal = useCallback(() => {
    const { raf1, raf2 } = revealFramesRef.current;
    if (raf1 && typeof cancelAnimationFrame === "function") cancelAnimationFrame(raf1);
    if (raf2 && typeof cancelAnimationFrame === "function") cancelAnimationFrame(raf2);
    revealFramesRef.current = { raf1: 0, raf2: 0 };
  }, []);

  useEffect(() => () => {
    cancelReveal();
  }, [cancelReveal]);

  // 首次载入或换照片时从 94% 滑入 50%；减少动态效果时直接 50%；改参数不重来
  useEffect(() => {
    if (!enabled || !photoKey) {
      cancelReveal();
      return undefined;
    }
    if (lastRevealedKeyRef.current === photoKey) {
      return undefined;
    }
    lastRevealedKeyRef.current = photoKey;
    cancelReveal();
    setMode("both");
    setDragging(false);

    if (prefersReducedMotion() || typeof requestAnimationFrame !== "function") {
      setEasing(false);
      setSplitPct(50);
      return undefined;
    }

    setEasing(false);
    setSplitPct(94);
    const raf1 = requestAnimationFrame(() => {
      revealFramesRef.current.raf1 = 0;
      const raf2 = requestAnimationFrame(() => {
        revealFramesRef.current.raf2 = 0;
        setEasing(true);
        setSplitPct(50);
      });
      revealFramesRef.current.raf2 = raf2;
    });
    revealFramesRef.current.raf1 = raf1;
    return () => {
      cancelReveal();
    };
  }, [enabled, photoKey, cancelReveal]);

  const selectMode = useCallback(
    (nextMode) => {
      cancelReveal();
      const target = nextMode === "photo" ? 100 : nextMode === "burn" ? 0 : 50;
      setMode(nextMode);
      setDragging(false);
      setEasing(!prefersReducedMotion());
      setSplitPct(target);
    },
    [cancelReveal],
  );

  const pctFromClientX = useCallback((clientX) => {
    const rect = containerRef.current?.getBoundingClientRect?.();
    if (!rect || rect.width <= 0) return null;
    return clampSplit(((clientX - rect.left) / rect.width) * 100);
  }, []);

  const handlePointerDown = useCallback(
    (event) => {
      if (event.pointerType === "mouse" && event.button !== 0) return;
      const onHandle = Boolean(event.target?.closest?.("[data-cmp-handle]"));
      // 手机触屏只在分界线与圆钮热区接管拖拽，图面其余区域留给浏览器正常上下滚页
      if (event.pointerType === "touch" && !onHandle) return;

      cancelReveal();
      activePointerRef.current = event.pointerId;
      try {
        event.currentTarget.setPointerCapture?.(event.pointerId);
      } catch {
        // 合成测试事件可能没有真实 pointerId，忽略即可
      }
      setDragging(true);
      setEasing(false);
      setMode("both");
      const next = pctFromClientX(event.clientX);
      if (next !== null) setSplitPct(next);
      rangeRef.current?.focus?.({ preventScroll: true });
    },
    [cancelReveal, pctFromClientX],
  );

  const handleMouseDown = useCallback((event) => {
    // 阻止默认按下失焦，确保拖动结束后键盘左右方向键立即仍可调分界
    if (event.button === 0) {
      event.preventDefault();
    }
  }, []);

  const handlePointerMove = useCallback(
    (event) => {
      if (activePointerRef.current !== event.pointerId) return;
      const next = pctFromClientX(event.clientX);
      if (next !== null) setSplitPct(next);
    },
    [pctFromClientX],
  );

  const endDrag = useCallback((event) => {
    if (activePointerRef.current !== event.pointerId) return;
    activePointerRef.current = null;
    setDragging(false);
  }, []);

  const handleRangeChange = useCallback(
    (event) => {
      cancelReveal();
      const next = clampSplit(Number(event.target.value));
      setEasing(false);
      setSplitPct(next);
      setMode("both");
    },
    [cancelReveal],
  );

  return {
    splitPct,
    mode,
    solo: mode !== "both",
    dragging,
    easing,
    containerRef,
    rangeRef,
    selectMode,
    handlePointerDown,
    handleMouseDown,
    handlePointerMove,
    endDrag,
    handleRangeChange,
  };
}

/** 预览区左上角的「左右对比 / 原图 / 刻出来」切换条。 */
export function PhotoCompareModes({ mode, onChange }) {
  return (
    <div className="m-make-cmp-modes" data-testid="make-compare-modes">
      <Segmented
        size="sm"
        label="预览对比模式"
        value={mode}
        onChange={onChange}
        options={COMPARE_MODES}
      />
    </div>
  );
}

/**
 * 叠在 `.m-make-art-box` 上的原图/刻后双层对比组件：
 * - 刻后图与原图分别直接挂 `clip-path`（不在外层套孤立层叠上下文），保证木纹 `mix-blend-mode: multiply` 透出真实材质；
 * - 线靠左（< 14%）隐藏左侧“原图”标签，线靠右（> 86%）隐藏右侧“刻出来”标签。
 */
export function PhotoCompareArtBox({
  boxStyle,
  compareBox,
  originalUrl,
  burnUrl,
  inkBlendClass,
  compare,
  onOriginalError,
}) {
  const {
    splitPct,
    mode,
    solo,
    dragging,
    easing,
    containerRef,
    rangeRef,
    handlePointerDown,
    handleMouseDown,
    handlePointerMove,
    endDrag,
    handleRangeChange,
  } = compare;

  const isSubRect = Boolean(
    compareBox
      && (Math.abs(compareBox.burnLeftPct) > 0.05
        || Math.abs(compareBox.burnTopPct) > 0.05
        || Math.abs(compareBox.burnWidthPct - 100) > 0.05
        || Math.abs(compareBox.burnHeightPct - 100) > 0.05),
  );

  const burnClipLeftPct = isSubRect
    ? computeBurnClipLeftPct(splitPct, compareBox.burnLeftPct, compareBox.burnWidthPct)
    : splitPct;

  const burnInlineStyle = isSubRect
    ? {
        left: `${compareBox.burnLeftPct}%`,
        top: `${compareBox.burnTopPct}%`,
        width: `${compareBox.burnWidthPct}%`,
        height: `${compareBox.burnHeightPct}%`,
        right: "auto",
        bottom: "auto",
      }
    : undefined;

  const hideLeftTag = splitPct < 14;
  const hideRightTag = splitPct > 86;
  const roundedPct = Math.round(splitPct);

  const cls = [
    "m-make-art-box",
    "m-make-cmp",
    dragging && "is-dragging",
    solo && "is-solo",
    easing && "is-easing",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div
      ref={containerRef}
      className={cls}
      data-testid="make-photo-compare"
      data-compare-mode={mode}
      data-compare-x={String(roundedPct)}
      style={{
        ...boxStyle,
        "--cmp-x": `${splitPct}%`,
        "--cmp-burn-x": `${burnClipLeftPct}%`,
      }}
      onPointerDown={handlePointerDown}
      onMouseDown={handleMouseDown}
      onPointerMove={handlePointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onLostPointerCapture={endDrag}
    >
      {burnUrl ? (
        <img
          src={burnUrl}
          alt="雕刻效果预览"
          className={`m-make-burn-img m-make-burn-cmp${isSubRect ? " is-subrect" : ""} ${inkBlendClass}`}
          style={burnInlineStyle}
          draggable="false"
        />
      ) : null}

      <img
        src={originalUrl}
        alt="原图"
        className="m-make-orig-img"
        draggable="false"
        onError={onOriginalError}
      />

      <span className="m-make-cmp-handle" data-cmp-handle="true" data-testid="make-compare-handle">
        <span className="m-make-cmp-line" aria-hidden="true" />
        <span className="m-make-cmp-knob" aria-hidden="true">
          <ChevronsLeftRight aria-hidden="true" />
        </span>
      </span>

      <span
        className={`m-make-cmp-tag m-make-cmp-tag-l${hideLeftTag ? " is-hidden" : ""}`}
        data-testid="make-compare-tag-orig"
        aria-hidden="true"
      >
        原图
      </span>
      <span
        className={`m-make-cmp-tag m-make-cmp-tag-r${hideRightTag ? " is-hidden" : ""}`}
        data-testid="make-compare-tag-burn"
        aria-hidden="true"
      >
        刻出来
      </span>

      <input
        ref={rangeRef}
        type="range"
        min={0}
        max={100}
        step={1}
        value={roundedPct}
        aria-label="原图和刻出来的分界"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={roundedPct}
        aria-valuetext={splitValueText(splitPct)}
        data-testid="make-compare-slider"
        className="m-make-cmp-range"
        onChange={handleRangeChange}
      />
    </div>
  );
}

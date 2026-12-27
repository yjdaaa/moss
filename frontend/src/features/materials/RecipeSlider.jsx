import React, { useEffect, useId, useRef } from "react";
import {
  clampSliderInputValue,
  classifyTouchGesture,
  isAtRecommended,
  markerEdgeAlign,
  sliderPercent,
  snapSliderValue,
  valueFromClientX,
} from "./recipeSliderLogic.js";
import "./recipeSlider.css";

const cx = (...parts) => parts.filter(Boolean).join(" ");

/**
 * 配方弹层专用粗滑杆（功率、速度）：
 * - 40px 粗轨、填充条与大号数值；真实值超范围时照实显示；
 * - 有真实推荐值且在范围内时显示下方刻度“推荐 XX”，鼠标/触屏拖近轻轻吸住；
 * - 键盘与读屏逐格调不受吸附影响；触屏竖滑页面绝不误改数值；
 * - 底层仍为原生 `<input type="range">`，完整透传 `data-testid` 等属性。
 */
export const RecipeSlider = React.forwardRef(function RecipeSlider(
  {
    id,
    label,
    value,
    displayValue = null,
    unit = "",
    min = 0,
    max = 100,
    step = 1,
    recommended = null,
    recommendedText = null,
    recommendedSource = "",
    snapRadius = 0,
    disabled = false,
    onChange = null,
    className = "",
    ...rest
  },
  ref,
) {
  const autoId = useId();
  const inputId = id || autoId;
  const trackRef = useRef(null);
  const pointerActiveRef = useRef(false);
  const touchSessionRef = useRef(null);

  const latestRef = useRef({ min, max, step, recommended, snapRadius, disabled, onChange });
  latestRef.current = { min, max, step, recommended, snapRadius, disabled, onChange };

  // 鼠标/触控笔抬起或取消时清除拖动状态，避免后续键盘操作被误吸附
  useEffect(() => {
    const resetPointer = () => {
      pointerActiveRef.current = false;
    };
    window.addEventListener("pointerup", resetPointer);
    window.addEventListener("pointercancel", resetPointer);
    return () => {
      window.removeEventListener("pointerup", resetPointer);
      window.removeEventListener("pointercancel", resetPointer);
    };
  }, []);

  // 触屏手势锁：竖向滑页面不拦默认滚动、绝不误改数值；仅明确横向滑动才锁为拖动滑杆
  useEffect(() => {
    const track = trackRef.current;
    if (!track) return undefined;

    const findTouch = (touchList, targetId) => {
      for (let i = 0; i < touchList.length; i += 1) {
        if (touchList[i].identifier === targetId) return touchList[i];
      }
      return null;
    };

    const onTouchStart = (event) => {
      if (latestRef.current.disabled || event.touches.length !== 1) return;
      const touch = event.touches[0];
      touchSessionRef.current = {
        id: touch.identifier,
        startX: touch.clientX,
        startY: touch.clientY,
        mode: "pending",
      };
    };

    const onTouchMove = (event) => {
      const session = touchSessionRef.current;
      if (!session || latestRef.current.disabled) return;
      const touch = findTouch(event.touches, session.id);
      if (!touch) return;

      if (session.mode === "pending") {
        session.mode = classifyTouchGesture(touch.clientX - session.startX, touch.clientY - session.startY);
      }
      if (session.mode !== "slide") return;

      if (event.cancelable) event.preventDefault();
      const cfg = latestRef.current;
      const raw = valueFromClientX(touch.clientX, track.getBoundingClientRect(), {
        min: cfg.min,
        max: cfg.max,
        step: cfg.step,
      });
      const next = snapSliderValue(raw, {
        recommended: cfg.recommended,
        snapRadius: cfg.snapRadius,
        pointerActive: true,
        min: cfg.min,
        max: cfg.max,
      });
      cfg.onChange?.(next, event);
    };

    const endTouch = (event) => {
      const session = touchSessionRef.current;
      if (!session) return;
      if (findTouch(event.changedTouches, session.id) || event.touches.length === 0) {
        touchSessionRef.current = null;
      }
    };

    track.addEventListener("touchstart", onTouchStart, { passive: true });
    track.addEventListener("touchmove", onTouchMove, { passive: false });
    track.addEventListener("touchend", endTouch, { passive: true });
    track.addEventListener("touchcancel", endTouch, { passive: true });
    return () => {
      track.removeEventListener("touchstart", onTouchStart);
      track.removeEventListener("touchmove", onTouchMove);
      track.removeEventListener("touchend", endTouch);
      track.removeEventListener("touchcancel", endTouch);
    };
  }, []);

  const numVal = Number(value);
  const clampedVal = clampSliderInputValue(numVal, min, max);
  const fillPct = sliderPercent(numVal, min, max);
  const hasRecMarker = recommended != null
    && Number.isFinite(Number(recommended))
    && Number(recommended) >= min
    && Number(recommended) <= max;
  const recNum = hasRecMarker ? Number(recommended) : null;
  const recPct = hasRecMarker ? sliderPercent(recNum, min, max) : 0;
  const recAlign = markerEdgeAlign(recPct);
  const atRec = hasRecMarker && isAtRecommended(numVal, recNum);
  const outOfRange = Number.isFinite(numVal) && (numVal < min || numVal > max);

  const shownNumber = displayValue != null
    ? String(displayValue)
    : Number.isFinite(numVal)
      ? String(numVal)
      : "0";
  const tightUnit = unit === "%";
  const recLabelText = recommendedText != null
    ? recommendedText
    : hasRecMarker
      ? (tightUnit ? `${recNum}%` : String(recNum))
      : "";

  const handlePointerDown = (event) => {
    if (disabled || event.pointerType === "touch") return;
    pointerActiveRef.current = true;
  };

  const handleKeyDown = () => {
    pointerActiveRef.current = false;
  };

  const handleNativeChange = (event) => {
    if (disabled) return;
    // 触屏按住期间完全由 touchmove 手势锁驱动，阻止竖滑滚动时原生 range 抢先跳值
    if (touchSessionRef.current) return;
    const raw = Number(event.target.value);
    const next = snapSliderValue(raw, {
      recommended,
      snapRadius,
      pointerActive: pointerActiveRef.current,
      min,
      max,
    });
    onChange?.(next, event);
  };

  return (
    <div
      className={cx(
        "m-rsl",
        hasRecMarker && "has-rec",
        atRec && "is-rec",
        disabled && "is-disabled",
        outOfRange && "is-out-of-range",
        className,
      )}
      data-recipe-slider=""
      data-recommended={hasRecMarker ? String(recNum) : undefined}
      data-recommended-source={hasRecMarker && recommendedSource ? recommendedSource : undefined}
      data-at-recommended={atRec ? "true" : "false"}
    >
      <div className="m-rsl-hd">
        <label htmlFor={inputId} className="m-rsl-label">
          {label}
        </label>
        <output htmlFor={inputId} className="m-rsl-val m-num" data-slider-output="">
          <span>{shownNumber}</span>
          {unit ? (
            <small className={tightUnit ? "is-tight" : ""}>
              {tightUnit ? unit : ` ${unit}`}
            </small>
          ) : null}
        </output>
      </div>

      <div
        ref={trackRef}
        className="m-rsl-track"
        style={{ "--m-rsl-w": `max(18px, ${fillPct.toFixed(3)}%)` }}
      >
        <div className="m-rsl-fill" aria-hidden="true" />
        <input
          ref={ref}
          id={inputId}
          type="range"
          min={min}
          max={max}
          step={step}
          value={clampedVal}
          disabled={Boolean(disabled)}
          aria-description={hasRecMarker ? `推荐 ${recLabelText}` : undefined}
          onPointerDown={handlePointerDown}
          onKeyDown={handleKeyDown}
          onChange={handleNativeChange}
          className="m-rsl-input"
          {...rest}
        />
      </div>

      {hasRecMarker ? (
        <div
          className={cx("m-rsl-rec", `is-align-${recAlign}`)}
          style={{ "--m-rsl-p": `${recPct.toFixed(3)}%` }}
          aria-hidden="true"
          data-slider-rec-marker=""
        >
          <span className="m-rsl-tick" />
          <span className="m-rsl-rec-text">推荐 {recLabelText}</span>
        </div>
      ) : null}
    </div>
  );
});

import React, { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Check as CheckIcon, Eye, EyeOff, Loader2, Minus, Plus, Search, X } from "lucide-react";
import { useSlidingIndicator } from "../useSlidingIndicator.js";
import { useStepperHold } from "../useStepperHold.js";

const cx = (...parts) => parts.filter(Boolean).join(" ");
const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

function stepDecimals(step) {
  if (!Number.isFinite(step) || step <= 0) return 0;
  const text = String(step);
  const dot = text.indexOf(".");
  return dot === -1 ? 0 : text.length - dot - 1;
}

function roundToStep(value, step) {
  const decimals = stepDecimals(step);
  if (decimals === 0) return Math.round(value);
  const factor = 10 ** decimals;
  return Math.round(value * factor) / factor;
}

/** 步进器纯函数：解析输入文本并夹紧到 [min, max]，非法输入回退 fallback。 */
export function clampStepperValue(raw, { min = -Infinity, max = Infinity, step = 1, fallback = 0 } = {}) {
  const text = String(raw ?? "").trim();
  if (!text) return fallback;
  const parsed = Number(text);
  if (!Number.isFinite(parsed)) return fallback;
  const clamped = Math.min(max, Math.max(min, parsed));
  return roundToStep(clamped, step);
}

/** 步进器纯函数：按步长增减并夹紧到 [min, max]。 */
export function stepStepperValue(current, direction, { min = -Infinity, max = Infinity, step = 1 } = {}) {
  const base = Number.isFinite(current) ? current : 0;
  const next = roundToStep(base + direction * step, step);
  return Math.min(max, Math.max(min, next));
}

function estimateDisplayWeight(text) {
  let weight = 0;
  for (const ch of String(text)) {
    if (ch === "." || ch === "," || ch === ":" || ch === " ") weight += 0.55;
    else if (ch.charCodeAt(0) > 0x2e7f) weight += 1.9;
    else weight += 1;
  }
  return weight;
}

/** 步进器纯函数：按 [min, max] 与 step 推算最长可能展示文本，用于预留固定宽度避免长按时按钮左右晃动。 */
export function stepperLongestDisplayText({
  value,
  min = -Infinity,
  max = Infinity,
  step = 1,
  unit = "",
  formatValue = null,
} = {}) {
  const format = (v) => (formatValue ? formatValue(v) : unit ? `${v} ${unit}` : String(v));
  // 边界候选排在 value 之前，保证只要数值在 [min, max] 内变化，占位文本始终稳定不变
  const candidates = [];
  const decimals = stepDecimals(step);
  if (Number.isFinite(max)) {
    candidates.push(max);
    if (decimals > 0) candidates.push(stepStepperValue(max, -1, { min, max, step }));
  }
  if (Number.isFinite(min)) {
    candidates.push(min);
    if (decimals > 0) candidates.push(stepStepperValue(min, 1, { min, max, step }));
  }
  if (Number.isFinite(value)) candidates.push(value);
  let best = candidates.length > 0 ? format(candidates[0]) : format(value);
  let bestWeight = estimateDisplayWeight(best);
  for (let i = 1; i < candidates.length; i += 1) {
    const text = format(candidates[i]);
    const weight = estimateDisplayWeight(text);
    if (weight > bestWeight) {
      best = text;
      bestWeight = weight;
    }
  }
  return best;
}

/** 分段选择器键盘导航纯函数：跳过禁用项，支持左右/上下/Home/End 循环。 */
export function nextSegmentedIndex(options, currentIndex, key) {
  const list = Array.isArray(options) ? options : [];
  const enabledIndices = list.map((opt, i) => (opt && !opt.disabled ? i : -1)).filter((i) => i >= 0);
  if (enabledIndices.length === 0) return -1;
  if (key === "Home") return enabledIndices[0];
  if (key === "End") return enabledIndices[enabledIndices.length - 1];
  const dir = key === "ArrowRight" || key === "ArrowDown" ? 1 : key === "ArrowLeft" || key === "ArrowUp" ? -1 : 0;
  if (dir === 0) return -1;
  const pos = enabledIndices.indexOf(currentIndex);
  if (pos === -1) return dir > 0 ? enabledIndices[0] : enabledIndices[enabledIndices.length - 1];
  return enabledIndices[(pos + dir + enabledIndices.length) % enabledIndices.length];
}

export const Switch = React.forwardRef(function Switch(
  { checked = false, onChange, disabled = false, busy = false, label, id, className = "", ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      id={id}
      type="button"
      role="switch"
      aria-checked={Boolean(checked)}
      aria-label={label}
      aria-busy={busy || undefined}
      disabled={Boolean(disabled || busy)}
      onClick={() => onChange?.(!checked)}
      className={cx("m-switch", busy && "is-busy", className)}
      {...rest}
    />
  );
});

export function Segmented({
  value,
  onChange,
  options = [],
  size = "md",
  label,
  disabled = false,
  className = "",
  ...rest
}) {
  const itemRefs = useRef([]);
  const selectedIndex = options.findIndex((opt) => opt.value === value);
  const activeIndex = options.findIndex((opt) => opt.value === value && !opt.disabled && !disabled);
  const firstEnabledIndex = options.findIndex((opt) => !opt.disabled && !disabled);
  const tabStopIndex = activeIndex >= 0 ? activeIndex : firstEnabledIndex;
  const activeKey = selectedIndex >= 0 ? String(options[selectedIndex].value) : null;
  const layoutSignature = options.map((opt) => `${String(opt.value)}:${String(opt.label ?? "")}:${opt.disabled ? 1 : 0}`).join("|");
  const { containerRef, indicatorRef } = useSlidingIndicator({
    activeKey,
    getActiveElement: () => (selectedIndex >= 0 ? itemRefs.current[selectedIndex] : null),
    layoutSignature,
  });

  const handleKeyDown = (event, index) => {
    if (disabled || event.isComposing || event.keyCode === 229) return;
    const nextIdx = nextSegmentedIndex(options, index, event.key);
    if (nextIdx < 0) return;
    event.preventDefault();
    const target = options[nextIdx];
    itemRefs.current[nextIdx]?.focus();
    if (target && target.value !== value) {
      onChange?.(target.value);
    }
  };

  return (
    <div
      ref={containerRef}
      role="radiogroup"
      aria-label={label}
      className={cx("m-seg", size === "sm" && "m-seg-sm", className)}
      {...rest}
    >
      <span ref={indicatorRef} className="m-slide-ind" aria-hidden="true" />
      {options.map((opt, index) => {
        const selected = opt.value === value;
        const itemDisabled = Boolean(disabled || opt.disabled);
        return (
          <button
            key={String(opt.value)}
            ref={(el) => {
              itemRefs.current[index] = el;
            }}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={index === tabStopIndex ? 0 : -1}
            disabled={itemDisabled}
            onClick={() => {
              if (!itemDisabled && opt.value !== value) onChange?.(opt.value);
            }}
            onKeyDown={(e) => handleKeyDown(e, index)}
            className="m-seg-item"
          >
            {opt.icon}
            <span>{opt.label}</span>
          </button>
        );
      })}
    </div>
  );
}

export function Stepper({
  value,
  onChange,
  min = -Infinity,
  max = Infinity,
  step = 1,
  unit = "",
  label,
  decrementLabel = "减少",
  incrementLabel = "增加",
  disabled = false,
  formatValue = null,
  className = "",
  ...rest
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const inputRef = useRef(null);
  const valBtnRef = useRef(null);
  const restoreFocusRef = useRef(false);

  useIsomorphicLayoutEffect(() => {
    if (editing) {
      inputRef.current?.focus();
      inputRef.current?.select();
    } else if (restoreFocusRef.current) {
      restoreFocusRef.current = false;
      valBtnRef.current?.focus();
    }
  }, [editing]);

  const atMin = disabled || value <= min;
  const atMax = disabled || value >= max;
  const displayText = formatValue ? formatValue(value) : unit ? `${value} ${unit}` : String(value);
  const sizerText = stepperLongestDisplayText({ value, min, max, step, unit, formatValue });
  const { bindButton } = useStepperHold({
    value,
    min,
    max,
    step,
    disabled,
    onChange,
    stepValue: stepStepperValue,
  });

  const enterEdit = () => {
    if (disabled) return;
    setDraft(String(value));
    setEditing(true);
  };

  const commitDraft = (restoreFocus = false) => {
    const next = clampStepperValue(draft, { min, max, step, fallback: value });
    restoreFocusRef.current = restoreFocus;
    setEditing(false);
    if (next !== value) onChange?.(next);
  };

  const cancelEdit = () => {
    restoreFocusRef.current = true;
    setEditing(false);
  };

  return (
    <span className={cx("m-stepper", className)} role="group" aria-label={label} {...rest}>
      <button
        type="button"
        className="m-stepper-btn"
        aria-label={label ? `${label}：${decrementLabel}` : decrementLabel}
        disabled={atMin}
        {...bindButton(-1)}
      >
        <Minus aria-hidden="true" />
      </button>
      <span className="m-stepper-mid">
        <span className="m-stepper-sizer m-num" aria-hidden="true">
          {sizerText}
        </span>
        {editing ? (
          <input
            ref={inputRef}
            type="text"
            size={1}
            inputMode="decimal"
            aria-label={label ? `${label}数值` : "直接输入数值"}
            className="m-stepper-input m-num"
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={() => commitDraft(false)}
            onKeyDown={(e) => {
              if (e.isComposing || e.keyCode === 229) return;
              if (e.key === "Enter") {
                e.preventDefault();
                e.stopPropagation();
                commitDraft(true);
              } else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                cancelEdit();
              }
            }}
          />
        ) : (
          <button
            ref={valBtnRef}
            type="button"
            disabled={disabled}
            className="m-stepper-val m-num"
            aria-label={label ? `${label} ${displayText}，点击可直接输入` : `${displayText}，点击可直接输入`}
            title="点击直接输入数字"
            onClick={enterEdit}
            onKeyDown={(e) => {
              if (disabled) return;
              if (e.key === "ArrowUp") {
                e.preventDefault();
                if (!atMax) onChange?.(stepStepperValue(value, 1, { min, max, step }));
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                if (!atMin) onChange?.(stepStepperValue(value, -1, { min, max, step }));
              }
            }}
          >
            {displayText}
          </button>
        )}
      </span>
      <button
        type="button"
        className="m-stepper-btn"
        aria-label={label ? `${label}：${incrementLabel}` : incrementLabel}
        disabled={atMax}
        {...bindButton(1)}
      >
        <Plus aria-hidden="true" />
      </button>
    </span>
  );
}

export const Range = React.forwardRef(function Range(
  {
    value,
    onChange,
    min = 0,
    max = 100,
    step = 1,
    label = null,
    valueText = null,
    disabled = false,
    id,
    className = "",
    ...rest
  },
  ref,
) {
  const autoId = useId();
  const inputId = id || autoId;
  const input = (
    <input
      ref={ref}
      id={inputId}
      type="range"
      min={min}
      max={max}
      step={step}
      value={value}
      disabled={Boolean(disabled)}
      aria-label={!label ? rest["aria-label"] : undefined}
      onChange={(e) => onChange?.(Number(e.target.value), e)}
      className={cx("m-range", !label && className)}
      {...rest}
    />
  );

  if (!label && valueText == null) return input;
  return (
    <div className={cx("m-range-wrap", className)}>
      <div className="m-range-head">
        {label ? <label htmlFor={inputId}>{label}</label> : <span />}
        {valueText != null ? <span className="m-range-val m-num">{valueText}</span> : null}
      </div>
      {input}
    </div>
  );
});

export const Field = React.forwardRef(function Field(
  {
    type = "text",
    value = "",
    onChange,
    placeholder = "",
    label = null,
    hint = null,
    error = null,
    readOnly = false,
    disabled = false,
    busy = false,
    clearable = false,
    rows = 3,
    unit = null,
    id,
    className = "",
    inputClassName = "",
    ...rest
  },
  ref,
) {
  const autoId = useId();
  const fieldId = id || autoId;
  const hintId = hint ? `${fieldId}-hint` : undefined;
  const errId = error ? `${fieldId}-err` : undefined;
  const [showPassword, setShowPassword] = useState(false);

  const isTextarea = type === "textarea" || type === "display";
  const isDisplay = type === "display";
  const isSearch = type === "search";
  const isPassword = type === "password";
  const canClear = (isSearch || clearable) && !disabled && !readOnly && !busy && String(value).length > 0;
  const htmlType = isPassword ? (showPassword ? "text" : "password") : isSearch ? "text" : type;

  const describedBy = [errId, hintId].filter(Boolean).join(" ") || undefined;

  return (
    <div
      className={cx(
        "m-field",
        isTextarea && "m-field-textarea",
        isDisplay && "m-field-display",
        isSearch && "m-field-search",
        error && "is-error",
        readOnly && "is-readonly",
        (disabled || busy) && "is-disabled",
        className,
      )}
    >
      {label ? (
        <label htmlFor={fieldId} className="m-field-label">
          {label}
        </label>
      ) : null}
      <div className="m-field-box">
        {isSearch ? <Search className="m-field-icon" aria-hidden="true" /> : null}
        {isTextarea ? (
          <textarea
            ref={ref}
            id={fieldId}
            rows={rows}
            value={value}
            placeholder={placeholder}
            readOnly={readOnly || busy}
            disabled={disabled}
            aria-invalid={error ? true : undefined}
            aria-busy={busy || undefined}
            aria-describedby={describedBy}
            onChange={(e) => onChange?.(e.target.value, e)}
            className={cx("m-field-input", inputClassName)}
            {...rest}
          />
        ) : (
          <input
            ref={ref}
            id={fieldId}
            type={htmlType}
            value={value}
            placeholder={placeholder}
            readOnly={readOnly || busy}
            disabled={disabled}
            aria-invalid={error ? true : undefined}
            aria-busy={busy || undefined}
            aria-describedby={describedBy}
            data-secret-input={isPassword ? "true" : undefined}
            onChange={(e) => onChange?.(e.target.value, e)}
            className={cx("m-field-input", type === "number" && "m-num", inputClassName)}
            {...rest}
          />
        )}
        {unit ? <span className="m-field-unit m-num">{unit}</span> : null}
        {busy ? <Loader2 className="m-field-icon m-spinner-ic" aria-hidden="true" /> : null}
        {canClear ? (
          <button
            type="button"
            className="m-field-action"
            aria-label="清空输入"
            onClick={() => onChange?.("")}
          >
            <X aria-hidden="true" />
          </button>
        ) : null}
        {isPassword && !disabled ? (
          <button
            type="button"
            className="m-field-action"
            aria-label={showPassword ? "隐藏密码" : "显示密码"}
            onClick={() => setShowPassword((prev) => !prev)}
          >
            {showPassword ? <EyeOff aria-hidden="true" /> : <Eye aria-hidden="true" />}
          </button>
        ) : null}
      </div>
      {error ? (
        <div id={errId} role="alert" className="m-field-err">
          {error}
        </div>
      ) : null}
      {hint ? (
        <div id={hintId} className="m-field-hint">
          {hint}
        </div>
      ) : null}
    </div>
  );
});

export const Check = React.forwardRef(function Check(
  {
    checked = false,
    onChange,
    label = null,
    description = null,
    error = false,
    disabled = false,
    id,
    className = "",
    children = null,
    ...rest
  },
  ref,
) {
  const autoId = useId();
  const inputId = id || autoId;
  return (
    <label
      htmlFor={inputId}
      className={cx("m-check", checked && "is-checked", error && "is-error", disabled && "is-disabled", className)}
    >
      <input
        ref={ref}
        id={inputId}
        type="checkbox"
        checked={Boolean(checked)}
        disabled={Boolean(disabled)}
        aria-invalid={error ? true : undefined}
        onChange={(e) => onChange?.(e.target.checked, e)}
        className="m-check-native"
        {...rest}
      />
      <span className="m-check-box" aria-hidden="true">
        {checked ? <CheckIcon /> : null}
      </span>
      <span className="m-check-text">
        {label ?? children}
        {description ? <span className="m-check-desc">{description}</span> : null}
      </span>
    </label>
  );
});

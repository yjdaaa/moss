import React, { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronDown } from "lucide-react";
import { OPEN_MENU_ATTR } from "./useMenuEscape.js";
import { MODAL_FOCUSABLE_SELECTOR, resolveModalTabWrap } from "./useModalFocusTrap.js";
import { usePhoneLayout } from "../shared/lib/phoneLayout.js";
import { isEscapeKeyEvent, isTopmostModalBackdrop } from "./modalStack.js";
import { Row } from "./controls/List.jsx";

const cx = (...parts) => parts.filter(Boolean).join(" ");
const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

/**
 * 统一归一化平铺 `options` 与分组 `groups`（也支持在 `options` 里混写 `{ label, options: [...] }`）。
 * 返回 `[{ key, label, options }]`，供渲染与测试复用。
 */
export function normalizePickerGroups(options = [], groups = null) {
  if (Array.isArray(groups) && groups.length > 0) {
    return groups
      .filter((g) => g && Array.isArray(g.options))
      .map((g, idx) => ({
        key: String(g.key ?? g.label ?? `g-${idx}`),
        label: typeof g.label === "string" ? g.label : "",
        options: g.options,
      }));
  }
  const list = Array.isArray(options) ? options : [];
  const hasGroupedEntry = list.some((item) => item && Array.isArray(item.options));
  if (!hasGroupedEntry) {
    return list.length > 0 ? [{ key: "default", label: "", options: list }] : [];
  }
  const out = [];
  let flatBucket = [];
  const flushFlat = () => {
    if (flatBucket.length > 0) {
      out.push({ key: `flat-${out.length}`, label: "", options: flatBucket });
      flatBucket = [];
    }
  };
  for (const item of list) {
    if (!item) continue;
    if (Array.isArray(item.options)) {
      flushFlat();
      out.push({
        key: String(item.key ?? item.label ?? `g-${out.length}`),
        label: typeof item.label === "string" ? item.label : "",
        options: item.options,
      });
    } else {
      flatBucket.push(item);
    }
  }
  flushFlat();
  return out;
}

/**
 * 电脑端挑选浮层贴合触发行定位：下方空间不够时自动上翻，且始终不越过顶部急停安全线。
 */
export function computePickerPosition({
  anchorRect,
  popSize,
  viewport,
  safeTop = 16,
  margin = 12,
  gap = 6,
  matchAnchorWidth = false,
}) {
  const topFloor = Math.max(margin, safeTop);
  if (!anchorRect || !popSize || !viewport) {
    return { left: margin, top: topFloor, flipped: false };
  }
  const maxWidth = Math.max(160, viewport.width - margin * 2);
  const effectiveWidth = matchAnchorWidth
    ? Math.min(maxWidth, Math.max(popSize.width, Math.round(anchorRect.width)))
    : Math.min(maxWidth, popSize.width);

  const belowTop = anchorRect.bottom + gap;
  const fitsBelow = belowTop + popSize.height <= viewport.height - margin;
  const aboveTop = anchorRect.top - popSize.height - gap;
  const flipped = !fitsBelow && aboveTop >= topFloor;
  const rawTop = flipped
    ? aboveTop
    : fitsBelow
      ? belowTop
      : Math.max(topFloor, viewport.height - popSize.height - margin);
  const top = Math.max(topFloor, Math.round(rawTop));

  const rawLeft = matchAnchorWidth ? anchorRect.left : anchorRect.right - effectiveWidth;
  const maxLeft = Math.max(margin, viewport.width - effectiveWidth - margin);
  const left = Math.round(Math.min(maxLeft, Math.max(margin, rawLeft)));
  return {
    left,
    top,
    flipped,
    ...(matchAnchorWidth ? { minWidth: effectiveWidth } : {}),
  };
}

function readSafeTopPx() {
  if (typeof window === "undefined" || typeof document === "undefined") return 16;
  const raw = window.getComputedStyle(document.documentElement).getPropertyValue("--estop-safe-top");
  const parsed = Number.parseFloat(raw);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : 16;
}

/**
 * 挑选浮层（替代原生 <select>）：
 * - Portal 挂到 body（`--m-z-pop`），在弹窗/溢出容器内绝不被裁切；
 * - 电脑端贴着触发元素展开（近底自动上翻，不压急停），手机端为底部升起面板（行高 ≥ 48px）；
 * - 支持分组（`groups` 或 `{ label, options }`）、禁用项、长列表内部滚动、方向键/Home/End/PageUp/PageDown/首字速查、
 *   Esc 仅关自身、Tab 焦点循环与关闭后焦点归还。
 */
export function Picker({
  open = false,
  onClose = null,
  anchorRef = null,
  title = "",
  ariaLabel = "",
  listboxId = undefined,
  options = [],
  groups = null,
  value = undefined,
  onSelect = null,
  footer = null,
  children = null,
  matchAnchorWidth = false,
  className = "",
  ...rest
}) {
  const titleId = useId();
  const autoListId = useId();
  const resolvedListId = listboxId || autoListId;
  const isPhone = usePhoneLayout();
  const veilRef = useRef(null);
  const popRef = useRef(null);
  const onCloseRef = useRef(onClose);
  const typeaheadRef = useRef({ buf: "", timer: 0 });
  const [coords, setCoords] = useState(null);

  const normalizedGroups = normalizePickerGroups(options, groups);
  const totalOptionCount = normalizedGroups.reduce((sum, g) => sum + g.options.length, 0);

  useEffect(() => {
    onCloseRef.current = onClose;
  });

  useIsomorphicLayoutEffect(() => {
    if (!open || isPhone || typeof window === "undefined") {
      setCoords(null);
      return undefined;
    }
    const update = () => {
      const pop = popRef.current;
      const anchor = anchorRef?.current;
      if (!pop || !anchor) return;
      const pos = computePickerPosition({
        anchorRect: anchor.getBoundingClientRect(),
        popSize: { width: pop.offsetWidth || 308, height: pop.offsetHeight || 200 },
        viewport: { width: window.innerWidth, height: window.innerHeight },
        safeTop: readSafeTopPx(),
        matchAnchorWidth,
      });
      setCoords(pos);
    };
    update();
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, { capture: true, passive: true });
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
    };
  }, [open, isPhone, anchorRef, totalOptionCount, matchAnchorWidth]);

  useEffect(() => {
    if (!open || typeof document === "undefined" || typeof window === "undefined") return undefined;
    const previousFocus = document.activeElement;
    const anchorEl = anchorRef?.current || null;
    let skipRestoreFocus = false;
    const timer = window.setTimeout(() => {
      const root = popRef.current;
      // 初始聚焦可能晚于 Tab，保留用户已移到选项或紧急红条的焦点。
      if (!root || root.contains(document.activeElement) || document.activeElement?.closest?.("#emergency-alert-bar")) return;
      const selectedBtn = root.querySelector('[role="option"][aria-selected="true"]:not([disabled])');
      const firstFocusable = selectedBtn || root.querySelector(MODAL_FOCUSABLE_SELECTOR) || root;
      firstFocusable.focus?.();
      firstFocusable.scrollIntoView?.({ block: "nearest" });
    }, 0);

    const onOutsideMouseDown = (event) => {
      if (!popRef.current || popRef.current.contains(event.target)) return;
      if (event.target === veilRef.current) return;
      if (event.target?.closest?.("#emergency-alert-bar")) {
        // 点红条时立即收起临时下拉（不把焦点抢回旧触发器），避免 --m-z-pop 压住确认框
        skipRestoreFocus = true;
      }
      onCloseRef.current?.("outside");
    };

    const onEmergencyAction = () => {
      // 键盘在红条触发操作时同样立即收起下拉，避免遮压确认框
      skipRestoreFocus = true;
      onCloseRef.current?.("emergency");
    };

    const onKeyDown = (event) => {
      if (event.isComposing || event.keyCode === 229) return;
      if (isEscapeKeyEvent(event)) {
        if (!isTopmostModalBackdrop(veilRef.current)) return;
        event.preventDefault();
        event.stopPropagation();
        onCloseRef.current?.("escape");
        return;
      }
      if (!popRef.current || !isTopmostModalBackdrop(veilRef.current)) return;

      if (event.key === "Tab") {
        const target = resolveModalTabWrap({
          dialogEl: popRef.current,
          activeElement: document.activeElement,
          shiftKey: Boolean(event.shiftKey),
        });
        if (target) {
          event.preventDefault();
          target.focus();
        }
        return;
      }

      const items = Array.from(popRef.current.querySelectorAll('[role="option"]:not([disabled])'));
      if (items.length === 0) return;

      if (
        event.key === "ArrowDown"
        || event.key === "ArrowUp"
        || event.key === "Home"
        || event.key === "End"
        || event.key === "PageDown"
        || event.key === "PageUp"
      ) {
        event.preventDefault();
        const cur = items.indexOf(document.activeElement);
        let next = 0;
        if (event.key === "Home") next = 0;
        else if (event.key === "End") next = items.length - 1;
        else if (event.key === "PageDown") next = Math.min(items.length - 1, (cur < 0 ? 0 : cur) + 5);
        else if (event.key === "PageUp") next = Math.max(0, (cur < 0 ? 0 : cur) - 5);
        else if (event.key === "ArrowDown") next = cur < 0 ? 0 : (cur + 1) % items.length;
        else next = cur <= 0 ? items.length - 1 : cur - 1;
        items[next]?.focus();
        items[next]?.scrollIntoView?.({ block: "nearest" });
        return;
      }

      // 首字速查（不抢占选项上的空格选中行为）
      if (
        event.key.length === 1
        && event.key !== " "
        && !event.ctrlKey
        && !event.metaKey
        && !event.altKey
      ) {
        const ta = typeaheadRef.current;
        if (ta.timer) window.clearTimeout(ta.timer);
        ta.buf = `${ta.buf}${event.key.toLowerCase()}`;
        ta.timer = window.setTimeout(() => {
          ta.buf = "";
          ta.timer = 0;
        }, 500);
        const cur = items.indexOf(document.activeElement);
        const start = cur >= 0 ? (cur + 1) % items.length : 0;
        for (let offset = 0; offset < items.length; offset += 1) {
          const candidate = items[(start + offset) % items.length];
          const text = String(candidate.textContent || "").trim().toLowerCase();
          if (text.startsWith(ta.buf)) {
            event.preventDefault();
            candidate.focus();
            candidate.scrollIntoView?.({ block: "nearest" });
            break;
          }
        }
      }
    };

    const ta = typeaheadRef.current;
    window.addEventListener("mousedown", onOutsideMouseDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("moss:emergency-action", onEmergencyAction);
    return () => {
      window.clearTimeout(timer);
      if (ta.timer) window.clearTimeout(ta.timer);
      ta.buf = "";
      ta.timer = 0;
      window.removeEventListener("mousedown", onOutsideMouseDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("moss:emergency-action", onEmergencyAction);
      if (skipRestoreFocus) return;
      if (previousFocus && document.contains(previousFocus) && typeof previousFocus.focus === "function") {
        previousFocus.focus();
      } else if (anchorEl && document.contains(anchorEl)) {
        anchorEl.focus?.();
      }
    };
  }, [open, anchorRef]);

  if (!open) return null;

  const menuAttrs = {
    [OPEN_MENU_ATTR]: "true",
    "data-modal-layer": "picker",
  };

  const popStyle =
    !isPhone && coords
      ? {
          left: `${coords.left}px`,
          top: `${coords.top}px`,
          ...(coords.minWidth ? { width: `${coords.minWidth}px` } : {}),
        }
      : undefined;

  const renderOption = (opt) => {
    const selected = opt.value === value;
    const isDisabled = Boolean(opt.disabled);
    return (
      <Row
        key={String(opt.value)}
        role="option"
        aria-selected={selected}
        aria-disabled={isDisabled ? "true" : undefined}
        data-option-value={String(opt.value)}
        title={opt.label}
        subtitle={opt.subtitle}
        swatch={opt.swatch}
        leading={opt.icon}
        selected={selected}
        disabled={isDisabled}
        onClick={() => {
          if (isDisabled) return;
          onSelect?.(opt.value, opt);
          onClose?.("select");
        }}
      />
    );
  };

  const content = (
    <div
      ref={veilRef}
      className="m-ui m-veil"
      {...menuAttrs}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) {
          e.preventDefault();
          onClose?.("backdrop");
        }
      }}
    >
      <div
        ref={popRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={title ? titleId : undefined}
        aria-label={!title ? ariaLabel || "选择一项" : undefined}
        style={popStyle}
        data-flipped={coords?.flipped ? "true" : undefined}
        className={cx("m-pop", "m-raised", className)}
        {...rest}
      >
        {title ? (
          <div id={titleId} className="m-pop-head">
            {title}
          </div>
        ) : null}
        {children ? (
          <div className="m-pop-list">{children}</div>
        ) : (
          <div id={resolvedListId} className="m-pop-list" role="listbox" aria-label={title || ariaLabel || "选项"}>
            {normalizedGroups.map((group, gIdx) => {
              if (!group.label) {
                return (
                  <div key={group.key} className="m-pop-group">
                    {group.options.map(renderOption)}
                  </div>
                );
              }
              const groupLabelId = `${resolvedListId}-g-${gIdx}`;
              return (
                <div key={group.key} className="m-pop-group" role="group" aria-labelledby={groupLabelId}>
                  <div id={groupLabelId} className="m-pop-group-label" role="presentation">
                    {group.label}
                  </div>
                  {group.options.map(renderOption)}
                </div>
              );
            })}
          </div>
        )}
        {footer ? <div className="m-pop-foot">{footer}</div> : null}
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}

/**
 * 表单/工具条标准下拉选择器（统一替代原生 `<select>`）：
 * - 触发按钮自带 `aria-haspopup="listbox"`、`aria-expanded`、`aria-controls`、`data-value`、方向键/空格/回车展开；
 * - 下拉浮层直接复用 `Picker`（Portal 到 body，绝不被弹窗裁切，支持分组、禁用项、长列表滚动与触屏热区）。
 */
export const PickerSelect = React.forwardRef(function PickerSelect({
  id = undefined,
  title = "",
  ariaLabel = "",
  placeholder = "请选择…",
  displayText = "",
  value = "",
  options = [],
  groups = null,
  disabled = false,
  onSelect = null,
  matchAnchorWidth = true,
  className = "",
  pickerClassName = "",
  pickerTestId = undefined,
  ...rest
}, forwardedRef) {
  const [open, setOpen] = useState(false);
  const btnRef = useRef(null);
  const listboxId = useId();
  // 外部 ref 与浮层锚点必须是同一个按钮，扫描结束后才能把焦点交回来。
  const setButtonRef = (node) => {
    btnRef.current = node;
    if (typeof forwardedRef === "function") forwardedRef(node);
    else if (forwardedRef) forwardedRef.current = node;
  };

  const normalizedGroups = normalizePickerGroups(options, groups);
  const flatOptions = normalizedGroups.flatMap((g) => g.options);
  const currentOption = flatOptions.find((opt) => opt.value === value);
  const shownText = displayText || currentOption?.label || placeholder;
  const stringValue = value == null ? "" : String(value);

  const openMenu = () => {
    if (!disabled) setOpen(true);
  };

  return (
    <>
      <button
        ref={setButtonRef}
        type="button"
        id={id}
        disabled={Boolean(disabled)}
        value={stringValue}
        data-value={stringValue}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listboxId : undefined}
        aria-label={ariaLabel || undefined}
        aria-description={ariaLabel ? shownText : undefined}
        className={cx("m-picker-btn", !currentOption && !displayText && "is-placeholder", className)}
        onClick={openMenu}
        onKeyDown={(e) => {
          if (disabled) return;
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            openMenu();
          }
        }}
        {...rest}
      >
        <span className="m-picker-val">{shownText}</span>
        <ChevronDown className="m-picker-chev" aria-hidden="true" />
      </button>
      <Picker
        open={open}
        onClose={() => setOpen(false)}
        anchorRef={btnRef}
        title={title || ariaLabel}
        ariaLabel={ariaLabel || title}
        listboxId={listboxId}
        options={options}
        groups={groups}
        value={value}
        onSelect={(next, opt) => {
          // 与原生 select 一致：选回当前项不算改动，否则会误清已填密钥或重复切换来源
          if (next !== value) onSelect?.(next, opt);
        }}
        matchAnchorWidth={matchAnchorWidth}
        className={pickerClassName}
        data-testid={pickerTestId || (id ? `${id}-picker` : undefined)}
      />
    </>
  );
});

import React, { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { OPEN_MENU_ATTR } from "../components/useMenuEscape.js";
import { MODAL_FOCUSABLE_SELECTOR, resolveModalTabWrap } from "../components/useModalFocusTrap.js";
import { usePhoneLayout } from "../shared/lib/phoneLayout.js";
import { isEscapeKeyEvent, isTopmostModalBackdrop } from "./modalStack.js";
import { Row } from "./controls/List.jsx";

const cx = (...parts) => parts.filter(Boolean).join(" ");
const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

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
}) {
  const topFloor = Math.max(margin, safeTop);
  if (!anchorRect || !popSize || !viewport) {
    return { left: margin, top: topFloor, flipped: false };
  }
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

  const rawLeft = anchorRect.right - popSize.width;
  const maxLeft = Math.max(margin, viewport.width - popSize.width - margin);
  const left = Math.round(Math.min(maxLeft, Math.max(margin, rawLeft)));
  return { left, top, flipped };
}

function readSafeTopPx() {
  if (typeof window === "undefined" || typeof document === "undefined") return 16;
  const raw = window.getComputedStyle(document.documentElement).getPropertyValue("--estop-safe-top");
  const parsed = Number.parseFloat(raw);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : 16;
}

/**
 * 挑选浮层（替代原生 <select>）：
 * - 电脑端贴着触发行展开（近底自动上翻，不压急停）；
 * - 手机端为底部升起面板，带标题与遮罩；
 * - 支持 Esc、方向键上下移动、Tab 循环与关闭后焦点归还；
 * - 同时带 `data-open-menu` 与 `data-modal-layer` 以接入统一最顶层判定。
 */
export function Picker({
  open = false,
  onClose = null,
  anchorRef = null,
  title = "",
  options = [],
  value = undefined,
  onSelect = null,
  footer = null,
  children = null,
  className = "",
  ...rest
}) {
  const titleId = useId();
  const isPhone = usePhoneLayout();
  const veilRef = useRef(null);
  const popRef = useRef(null);
  const onCloseRef = useRef(onClose);
  const [coords, setCoords] = useState(null);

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
  }, [open, isPhone, anchorRef, options.length]);

  useEffect(() => {
    if (!open || typeof document === "undefined" || typeof window === "undefined") return undefined;
    const previousFocus = document.activeElement;
    const anchorEl = anchorRef?.current || null;
    const timer = window.setTimeout(() => {
      const root = popRef.current;
      if (!root) return;
      const selectedBtn = root.querySelector('[aria-selected="true"]:not([disabled])');
      const firstFocusable = selectedBtn || root.querySelector(MODAL_FOCUSABLE_SELECTOR) || root;
      firstFocusable.focus?.();
    }, 0);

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

      if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Home" || event.key === "End") {
        const items = Array.from(popRef.current.querySelectorAll('[role="option"]:not([disabled])'));
        if (items.length === 0) return;
        event.preventDefault();
        const cur = items.indexOf(document.activeElement);
        let next = 0;
        if (event.key === "Home") next = 0;
        else if (event.key === "End") next = items.length - 1;
        else if (event.key === "ArrowDown") next = cur < 0 ? 0 : (cur + 1) % items.length;
        else next = cur <= 0 ? items.length - 1 : cur - 1;
        items[next]?.focus();
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", onKeyDown, true);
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

  const popStyle = !isPhone && coords ? { left: `${coords.left}px`, top: `${coords.top}px` } : undefined;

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
          <div className="m-pop-list" role="listbox" aria-label={title || "选项"}>
            {options.map((opt) => {
              const selected = opt.value === value;
              return (
                <Row
                  key={String(opt.value)}
                  role="option"
                  aria-selected={selected}
                  title={opt.label}
                  subtitle={opt.subtitle}
                  swatch={opt.swatch}
                  leading={opt.icon}
                  selected={selected}
                  disabled={opt.disabled}
                  onClick={() => {
                    onSelect?.(opt.value, opt);
                    onClose?.("select");
                  }}
                />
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

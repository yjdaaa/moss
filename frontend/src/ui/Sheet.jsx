import React, { useEffect, useId, useLayoutEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { estopPressCount, onEstopPressed } from "../shared/job/estopBus.js";
import { useModalFocusTrap } from "./useModalFocusTrap.js";
import { isEscapeKeyEvent, isTopmostModalBackdrop } from "./modalStack.js";
import { notifyOverlayOpened, spawnOverlayGhost } from "./overlayGhost.js";
import { IconButton, LinkButton } from "./controls/Button.jsx";

const cx = (...parts) => parts.filter(Boolean).join(" ");
const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

const SHEET_LAYER_VARS = {
  sheet: "var(--m-z-sheet)",
  "sheet-2": "var(--m-z-sheet-2)",
  send: "var(--m-z-send)",
  preview: "var(--m-z-preview)",
  conn: "var(--m-z-conn)",
  allow: "var(--m-z-allow)",
  approval: "var(--m-z-approval)",
  auth: "var(--m-z-auth)",
  close: "var(--m-z-close)",
  dialog: "var(--m-z-dialog)",
};

const SHEET_SIZES = new Set(["lg", "md", "sm", "np"]);

export function resolveSheetLayerZIndex(layer = "sheet") {
  if (typeof layer === "number" && Number.isFinite(layer)) return layer;
  return SHEET_LAYER_VARS[layer] || SHEET_LAYER_VARS.sheet;
}

export function canSheetCloseOnEscape(event, { canClose = true, isTopmost = true } = {}) {
  return Boolean(canClose && isTopmost && isEscapeKeyEvent(event));
}

export function shouldCloseOnBackdropClick({ startedOnBackdrop = false, endedOnBackdrop = false, canClose = true } = {}) {
  return Boolean(startedOnBackdrop && endedOnBackdrop && canClose);
}

/**
 * 统一面板弹层（接口对齐 shell.md 3.10）：
 * - Portal 挂载到 body，自带 `.m-ui` 与 `data-modal-layer`；
 * - 支持 Esc 关最顶层、忽略中文输入法组合态、拖选防误关、忙时不可关、焦点循环与还原；
 * - 顶部始终让到 `--estop-safe-top` 以下，不压急停；
 * - `abandonOnEstop` 为真时，按下急停立即调用 `onClose("estop")` 收起。
 */
export function Sheet({
  open = false,
  active = true,
  onClose = null,
  title = "",
  size = "lg",
  canClose = true,
  initialFocusRef = null,
  layer = "sheet",
  abandonOnEstop = false,
  sensitive = false,
  headerLeft = undefined,
  headerRight = undefined,
  closeLabel = "取消",
  preserveInputFocus = false,
  backdropProps = null,
  escapeCheck = null,
  className = "",
  bodyClassName = "",
  children = null,
  footer = null,
  ...rest
}) {
  const titleId = useId();
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const backdropPressRef = useRef(false);
  const onCloseRef = useRef(onClose);
  const escapeCheckRef = useRef(escapeCheck);
  const closedByEstopRef = useRef(false);
  const latestVisRef = useRef({ open, active });
  latestVisRef.current = { open, active };

  useEffect(() => {
    onCloseRef.current = onClose;
    escapeCheckRef.current = escapeCheck;
  });

  useIsomorphicLayoutEffect(() => {
    if (!open || !active) return undefined;
    closedByEstopRef.current = false;
    const openedAtEstopCount = estopPressCount();
    notifyOverlayOpened();
    const backdropEl = backdropRef.current;
    const panelEl = dialogRef.current;
    return () => {
      // 仅因切页隐藏（open 仍为 true 且 active 变 false）时不产生收起影子
      if (latestVisRef.current.open && !latestVisRef.current.active) return;
      spawnOverlayGhost({
        backdropEl,
        panelEl,
        sensitive,
        closedByEstop: closedByEstopRef.current,
        openedAtEstopCount,
      });
    };
  }, [open, active, sensitive]);

  useModalFocusTrap({
    backdropRef,
    dialogRef,
    // 未显式指定初始焦点控件时，聚焦面板容器（tabIndex=-1，无蓝圈），按 Tab 后进入内部控件并显示焦点圈
    initialFocusRef: initialFocusRef || dialogRef,
    enabled: Boolean(open && active),
    preserveInputFocus,
  });

  useEffect(() => {
    if (!open || !active || typeof window === "undefined") return undefined;
    const onKeyDown = (event) => {
      if (!isEscapeKeyEvent(event)) return;
      if (escapeCheckRef.current && !escapeCheckRef.current(event)) return;
      if (!isTopmostModalBackdrop(backdropRef.current)) return;
      if (!canClose) {
        // 忙时不可关：阻止传给下层弹窗，同时不调用 preventDefault，以便 backNavigation 准确识别为 blocked
        event.stopPropagation();
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      onCloseRef.current?.("escape");
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, active, canClose]);

  useEffect(() => {
    if (!open || !abandonOnEstop) return undefined;
    return onEstopPressed(() => {
      closedByEstopRef.current = true;
      onCloseRef.current?.("estop");
    });
  }, [open, abandonOnEstop]);

  if (!open) return null;

  const resolvedSize = SHEET_SIZES.has(size) ? size : "lg";
  const zIndex = resolveSheetLayerZIndex(layer);

  const leftNode =
    headerLeft !== undefined ? (
      headerLeft
    ) : (
      <LinkButton
        disabled={!canClose}
        onClick={() => {
          if (canClose) onClose?.("close");
        }}
      >
        {closeLabel}
      </LinkButton>
    );

  const rightNode =
    headerRight !== undefined ? (
      headerRight
    ) : (
      <IconButton
        shape="square"
        size="sm"
        label="关闭"
        disabled={!canClose}
        onClick={() => {
          if (canClose) onClose?.("close");
        }}
      >
        <X aria-hidden="true" />
      </IconButton>
    );

  const content = (
    <div
      ref={backdropRef}
      className="m-ui m-scrim"
      data-modal-layer="sheet"
      data-sensitive-overlay={sensitive ? "true" : undefined}
      hidden={!active || undefined}
      style={{ zIndex }}
      {...(backdropProps || {})}
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        const started = backdropPressRef.current;
        backdropPressRef.current = false;
        if (
          shouldCloseOnBackdropClick({
            startedOnBackdrop: started,
            endedOnBackdrop: e.target === e.currentTarget,
            canClose,
          })
        ) {
          onClose?.("backdrop");
        }
      }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={title ? titleId : undefined}
        className={cx("m-sheet", `m-sheet-${resolvedSize}`, "m-raised", className)}
        {...rest}
      >
        <div className="m-sb">
          <div className="m-sb-left">{leftNode}</div>
          {title ? (
            <b id={titleId} className="m-sb-title">
              {title}
            </b>
          ) : (
            <span />
          )}
          <div className="m-sb-right">{rightNode}</div>
        </div>
        <div className={cx("m-sheet-body", bodyClassName)}>{children}</div>
        {footer ? <div className="m-sf">{footer}</div> : null}
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}

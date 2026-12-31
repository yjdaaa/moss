import React, { useEffect, useId, useRef } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { onEstopPressed } from "../shared/job/estopBus.js";
import { useModalFocusTrap } from "./useModalFocusTrap.js";
import { isEscapeKeyEvent, isTopmostModalBackdrop } from "./modalStack.js";
import { useOverlayCloseGhost } from "./overlayGhost.js";
import { useCapsuleSheet } from "./useCapsuleSheet.js";
import { IconButton, LinkButton } from "./controls/Button.jsx";

const cx = (...parts) => parts.filter(Boolean).join(" ");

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
export function Sheet({ open = false, ...props }) {
  if (!open) return null;
  return <SheetPortal open {...props} />;
}

function SheetPortal({
  open = true,
  active = true,
  onClose = null,
  title = "",
  size = "lg",
  canClose = true,
  initialFocusRef = null,
  layer = "sheet",
  abandonOnEstop = false,
  sensitive = false,
  originSelector = "",
  headerLeft = undefined,
  headerRight = undefined,
  closeLabel = "",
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
  const innerRef = useRef(null);
  const backdropPressRef = useRef(false);
  const onCloseRef = useRef(onClose);
  const escapeCheckRef = useRef(escapeCheck);
  const closedByEstopRef = useRef(false);
  const activeRef = useRef(active);
  activeRef.current = active;
  const capsuleSnapshotFnRef = useRef(null);

  useEffect(() => {
    onCloseRef.current = onClose;
    escapeCheckRef.current = escapeCheck;
  });

  useEffect(() => {
    if (open && active) closedByEstopRef.current = false;
  }, [open, active]);

  // 注意顺序：收起影子必须在 useCapsuleSheet 之前登记，以便卸载时先读取展开弹簧的实时位置和速度
  useOverlayCloseGhost({
    backdropRef,
    panelRef: dialogRef,
    active,
    sensitive,
    closedByEstopRef,
    originSelector,
    getCapsuleSnapshot: () => capsuleSnapshotFnRef.current?.() || null,
    // 仅因切页隐藏（Sheet 仍在挂载但 active 变 false）时不留收起影子
    shouldSkip: () => !activeRef.current,
  });

  const { getCapsuleSnapshot, pressedWhileOpeningRef } = useCapsuleSheet({
    backdropRef,
    panelRef: dialogRef,
    innerRef,
    originSelector,
    active,
    size: SHEET_SIZES.has(size) ? size : "lg",
  });
  capsuleSnapshotFnRef.current = getCapsuleSnapshot;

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
  const explicitCloseLabel = typeof closeLabel === "string" ? closeLabel.trim() : "";

  // 每个弹窗只留一个关闭入口：普通弹窗右上角“×”；传了“完成 / 收起 / 稍后处理”等文字时显示文字按钮并去掉“×”。
  const leftNode =
    headerLeft !== undefined ? (
      headerLeft
    ) : explicitCloseLabel ? (
      <LinkButton
        disabled={!canClose}
        onClick={() => {
          if (canClose) onClose?.("close");
        }}
      >
        {explicitCloseLabel}
      </LinkButton>
    ) : null;

  const rightNode =
    headerRight !== undefined ? (
      headerRight
    ) : explicitCloseLabel ? null : (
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
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget && !pressedWhileOpeningRef.current;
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
        <div ref={innerRef} className="m-sheet-inner">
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
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}

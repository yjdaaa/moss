import React, { useEffect, useId, useRef } from "react";
import { createPortal } from "react-dom";
import { AlertTriangle, CheckCircle2, Info, ShieldAlert, X } from "lucide-react";
import { isTopmostModalBackdrop } from "./modalStack.js";
import { useOverlayCloseGhost } from "./overlayGhost.js";
import { useModalFocusTrap } from "./useModalFocusTrap.js";
import { canSheetCloseOnEscape, resolveSheetLayerZIndex, shouldCloseOnBackdropClick } from "./Sheet.jsx";

const TONE_META = {
  info: { Icon: Info, cls: "" },
  success: { Icon: CheckCircle2, cls: "m-dlg-ic-ok" },
  warning: { Icon: AlertTriangle, cls: "m-dlg-ic-warn" },
  error: { Icon: ShieldAlert, cls: "m-dlg-ic-error" },
};

/**
 * 统一确认框视觉壳（与 AppDialog 共享 `.m-dlg.m-raised` 样式、警告图标、单一右上角关闭钮与焦点/急停避让）。
 * 供需要自带交互附加区（如画板多图层、SD 卡切换、重复发送防呆）的确认弹层复用。
 */
export function DialogFrame({
  id = undefined,
  title = "",
  tone = "warning",
  role = "dialog",
  layer = "send",
  canClose = true,
  closeLabel = "关闭",
  initialFocusRef = null,
  onClose = null,
  onKeyDown = null,
  footer = null,
  children = null,
  ...rest
}) {
  const titleId = useId();
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const backdropPressRef = useRef(false);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useOverlayCloseGhost({ backdropRef, panelRef: dialogRef });
  useModalFocusTrap({ backdropRef, dialogRef, initialFocusRef, enabled: true });

  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const onKey = (e) => {
      if (e.defaultPrevented) return;
      if (canSheetCloseOnEscape(e, { canClose, isTopmost: isTopmostModalBackdrop(backdropRef.current) })) {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current?.("escape");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [canClose]);

  const meta = TONE_META[tone] || TONE_META.warning;
  const { Icon, cls: iconToneClass } = meta;

  const content = (
    <div
      ref={backdropRef}
      className="m-ui m-scrim"
      style={{ zIndex: resolveSheetLayerZIndex(layer) }}
      data-modal-layer={layer}
      onMouseDown={(e) => {
        backdropPressRef.current = e.target === backdropRef.current && e.button === 0;
      }}
      onClick={(e) => {
        const started = backdropPressRef.current;
        backdropPressRef.current = false;
        if (shouldCloseOnBackdropClick({ startedOnBackdrop: started, endedOnBackdrop: e.target === backdropRef.current, canClose })) {
          onClose?.("backdrop");
        }
      }}
    >
      <div
        ref={dialogRef}
        id={id}
        tabIndex={-1}
        className="m-dlg m-raised"
        role={role}
        aria-modal="true"
        aria-labelledby={titleId}
        data-tone={tone}
        onKeyDown={onKeyDown}
        {...rest}
      >
        <div className="m-dlg-head">
          <h3 id={titleId} className="m-dlg-title-wrap">
            {tone !== "info" ? (
              <span className={`m-dlg-ic${iconToneClass ? ` ${iconToneClass}` : ""}`} aria-hidden="true">
                <Icon />
              </span>
            ) : null}
            <span className="m-dlg-title">{title}</span>
          </h3>
          <button
            type="button"
            className="m-iconbtn m-iconbtn-sm m-dlg-close mat-modal-close"
            disabled={!canClose}
            onClick={() => canClose && onClose?.("close")}
            title={closeLabel}
            aria-label={closeLabel}
          >
            <X aria-hidden="true" />
          </button>
        </div>

        <div className="m-dlg-body">{children}</div>

        {footer ? <div className="m-dlg-foot app-dialog-foot">{footer}</div> : null}
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}

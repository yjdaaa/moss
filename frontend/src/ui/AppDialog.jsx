import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AlertTriangle, CheckCircle2, Info, ShieldAlert, X } from "lucide-react";
import { abandonDialogs, enterKeyOutcome, getCurrentDialog, resolveDialog, setDialogDraftValue, subscribe, trapTabTarget } from "./appDialog.js";
import { useEstopAbandon } from "../shared/job/usePageEstop.js";
import { useOverlayCloseGhost } from "./overlayGhost.js";
import { Button } from "./controls/Button.jsx";
import { Check, Field } from "./controls/Inputs.jsx";
import { Warn } from "./controls/Display.jsx";
import { OriginBadge } from "./OriginBadge.jsx";

import { getTopmostModalContainer, getVisibleEmergencyBarFocusables, isTopmostModalBackdrop } from "./modalStack.js";

export { getTopmostModalContainer, isTopmostModalBackdrop };

const TONE_META = {
  info: { Icon: Info, cls: "" },
  success: { Icon: CheckCircle2, cls: "m-dlg-ic-ok" },
  warning: { Icon: AlertTriangle, cls: "m-dlg-ic-warn" },
  error: { Icon: ShieldAlert, cls: "m-dlg-ic-error" },
};

const DIALOG_FOCUSABLE =
  'button:not([disabled]), input:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/**
 * 全局应用内对话框宿主（版本三新样式）。
 * 挂载一次即可；由 appDialog.js 的 showAlert / showConfirm / showChoice / showPrompt / showEstopResult 驱动，
 * 自带 `.m-ui` 与 `.m-raised` 作用域隔离，在旧页面与新页面上均可正常渲染。
 */
export function AppDialogHost() {
  const [dialog, setDialog] = useState(() => getCurrentDialog());

  useEffect(() => subscribe(setDialog), []);
  // 按下急停即放弃排队中等待确认的对话框（等同 Esc）；上一次的急停结果留着，直到新结果顶替
  useEstopAbandon(abandonDialogs);

  if (!dialog) return null;
  return <AppDialogPortal key={dialog.id} dialog={dialog} />;
}

function AppDialogPortal({ dialog }) {
  const [promptText, setPromptText] = useState(() => (dialog.kind === "prompt" ? String(dialog.draftValue ?? dialog.defaultValue ?? "") : ""));
  const [checked, setChecked] = useState(false);
  const promptTextRef = useRef(promptText);
  const checkedRef = useRef(false);
  const confirmRef = useRef(null);
  const cancelRef = useRef(null);
  const checkRef = useRef(null);
  const inputRef = useRef(null);
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);

  useOverlayCloseGhost({
    backdropRef,
    panelRef: dialogRef,
  });

  useEffect(() => {
    const previousFocus = typeof document !== "undefined" ? document.activeElement : null;
    const initialText = dialog.kind === "prompt" ? String(dialog.draftValue ?? dialog.defaultValue ?? "") : "";
    setPromptText(initialText);
    promptTextRef.current = initialText;
    setChecked(false);
    checkedRef.current = false;

    const timer = window.setTimeout(() => {
      if (dialog.kind === "prompt") {
        inputRef.current?.focus();
        if (dialog.draftValue === undefined) inputRef.current?.select?.();
      } else if (dialog.defaultFocus === "cancel" && cancelRef.current) {
        cancelRef.current.focus();
      } else if (dialog.requireCheck) {
        (cancelRef.current || checkRef.current)?.focus();
      } else {
        confirmRef.current?.focus();
      }
    }, 30);

    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      const inEmergencyBar = Boolean(e.target?.closest?.("#emergency-alert-bar"));
      if (e.key === "Escape") {
        if (inEmergencyBar && document.getElementById("emergency-alert-list")) return;
        e.preventDefault();
        e.stopPropagation();
        // Esc 等同关闭：confirm 视为取消；choice 返回 "dismiss"；prompt 返回 null
        resolveDialog(dialog.id, null);
      } else if (e.key === "Enter") {
        if (inEmergencyBar) return;
        const action = e.target?.closest?.("[data-dialog-action]")?.getAttribute("data-dialog-action");
        e.preventDefault();
        e.stopPropagation();
        // 危险确认框里焦点不在按钮上（点了文字、弹出后 30 ms 内焦点没挪过来）时回车不确认，只把焦点拉回取消键；
        // 需要勾选确认时未勾选同样拦下回车。
        const outcome = enterKeyOutcome(dialog, action);
        const locked = Boolean(dialog.requireCheck) && !checkedRef.current;
        if (outcome === "dismiss") {
          resolveDialog(dialog.id, null);
        } else if (outcome === "cancel") {
          resolveDialog(dialog.id, dialog.kind === "prompt" ? null : false);
        } else if (outcome === "focus-cancel") {
          cancelRef.current?.focus();
        } else if (locked) {
          checkRef.current?.focus();
        } else {
          resolveDialog(dialog.id, dialog.kind === "prompt" ? promptTextRef.current : true);
        }
      } else if (e.key === "Tab") {
        // 模态弹窗：焦点在弹窗与可见紧急红条内循环，不跑到背后的页面
        const root = dialogRef.current;
        const dialogItems = root ? Array.from(root.querySelectorAll(DIALOG_FOCUSABLE)) : [];
        const barItems = getVisibleEmergencyBarFocusables(DIALOG_FOCUSABLE, document, window);
        const items = barItems.length > 0 ? [...dialogItems, ...barItems] : dialogItems;
        const curIdx = items.indexOf(document.activeElement);
        let target = trapTabTarget(items.length, curIdx, e.shiftKey);
        if (target === null && barItems.length > 0) {
          if (!e.shiftKey && curIdx === dialogItems.length - 1) target = dialogItems.length;
          else if (e.shiftKey && curIdx === dialogItems.length) target = dialogItems.length - 1;
        }
        if (target !== null) {
          e.preventDefault();
          items[target]?.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", onKey, true);
      if (
        previousFocus
        && typeof document !== "undefined"
        && document.contains(previousFocus)
        && typeof previousFocus.focus === "function"
      ) {
        previousFocus.focus();
      }
    };
  }, [dialog]);

  const meta = TONE_META[dialog.tone] || TONE_META.info;
  const { Icon, cls: iconToneClass } = meta;
  const isPrompt = dialog.kind === "prompt";
  const isConfirm = dialog.kind === "confirm" || dialog.kind === "choice" || isPrompt;
  const confirmLocked = Boolean(dialog.requireCheck) && !checked;
  const confirmVariant = dialog.danger || dialog.tone === "error" ? "danger" : "pri";

  const content = (
    <div ref={backdropRef} className="m-ui m-scrim m-scrim-over" data-modal-layer="dialog">
      <div
        ref={dialogRef}
        tabIndex={-1}
        className="m-dlg m-raised"
        role={isConfirm ? "alertdialog" : "dialog"}
        aria-modal="true"
        aria-labelledby={`app-dialog-title-${dialog.id}`}
        data-testid="app-dialog"
        data-tone={dialog.tone}
      >
        <div className="m-dlg-head">
          <h3 id={`app-dialog-title-${dialog.id}`} className="m-dlg-title-wrap">
            {dialog.tone !== "info" ? (
              <span className={`m-dlg-ic${iconToneClass ? ` ${iconToneClass}` : ""}`} aria-hidden="true">
                <Icon />
              </span>
            ) : null}
            <span className="m-dlg-title">{dialog.title}</span>
          </h3>
          <button
            type="button"
            className="m-iconbtn m-iconbtn-sm m-dlg-close mat-modal-close"
            data-dialog-action="dismiss"
            onClick={() => resolveDialog(dialog.id, null)}
            title={isConfirm ? "取消" : "关闭"}
            aria-label={isConfirm ? "取消" : "关闭"}
          >
            <X aria-hidden="true" />
          </button>
        </div>

        <div className="m-dlg-body">
          {dialog.message ? (
            dialog.origin ? (
              <div className="m-dlg-msg">
                {String(dialog.message).split("\n").map((line, idx) => {
                  const isOriginLine = line.startsWith("对刀起点：");
                  return (
                    <div key={idx} className={isOriginLine ? "m-dlg-origin-line app-dialog-origin-line" : undefined}>
                      {isOriginLine ? <OriginBadge origin={dialog.origin} /> : null}
                      <span>{line}</span>
                    </div>
                  );
                })}
              </div>
            ) : (
              <p className="m-dlg-msg">{dialog.message}</p>
            )
          ) : null}

          {dialog.items ? (
            <div className="m-dlg-list" data-testid="app-dialog-items">
              {dialog.items.map((item, idx) => (
                <div key={idx} className="m-row">
                  <span className="m-row-t">{item.label}</span>
                  <span className={`m-row-v ${item.mono ? "m-mono" : "m-num"}${item.origin ? " m-dlg-origin-val" : ""}`}>
                    {item.origin ? <OriginBadge origin={item.origin} /> : null}
                    {item.value}
                  </span>
                </div>
              ))}
            </div>
          ) : null}

          {dialog.warning ? (
            <Warn tone={dialog.warning.tone} title={dialog.warning.title || null} data-testid="app-dialog-warning">
              {dialog.warning.text}
            </Warn>
          ) : null}

          {dialog.requireCheck ? (
            <Check
              ref={checkRef}
              checked={checked}
              onChange={(next) => {
                setChecked(next);
                checkedRef.current = next;
              }}
              label={dialog.requireCheck.label}
              description={dialog.requireCheck.description || null}
              data-testid="app-dialog-check"
            />
          ) : null}

          {isPrompt ? (
            <Field
              ref={inputRef}
              type="text"
              value={promptText}
              placeholder={dialog.placeholder || ""}
              inputClassName="m-mono"
              onChange={(val) => {
                setPromptText(val);
                promptTextRef.current = val;
                setDialogDraftValue(dialog.id, val);
              }}
              data-testid="app-dialog-input"
            />
          ) : null}
        </div>

        <div className="m-dlg-foot app-dialog-foot">
          {isConfirm ? (
            <Button
              ref={cancelRef}
              variant="sec"
              data-dialog-action="cancel"
              onClick={() => resolveDialog(dialog.id, isPrompt ? null : false)}
            >
              {dialog.cancelText}
            </Button>
          ) : null}
          <Button
            ref={confirmRef}
            variant={confirmVariant}
            disabled={confirmLocked}
            data-dialog-action="confirm"
            data-estop={dialog.confirmsEstop ? "true" : undefined}
            onClick={() => resolveDialog(dialog.id, isPrompt ? promptText : true)}
          >
            {dialog.confirmText}
          </Button>
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}

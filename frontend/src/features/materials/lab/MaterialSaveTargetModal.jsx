import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Layers, X } from "lucide-react";
import { isTopmostModalBackdrop } from "../../../components/AppDialog.jsx";
import { useModalFocusTrap } from "../../../components/useModalFocusTrap.js";

/** 主按钮写明这次存到哪里，选项变了跟着变。 */
const CONFIRM_TEXT = { machine: "保存到这台机器", library: "保存到材料库", both: "两边都保存" };

/**
 * 选定材料参数保存位置的单选弹窗（r111）：
 * - 手动修改：2 项（只改这台机器 / 改通用推荐），默认不预选，未选不能确认；
 * - 标定选格：3 项（这台机器 / 通用推荐 / 两边都存），综合测试卡默认这台机器、普通矩阵默认通用推荐。
 * 外层按 visible 卸载以在下次打开时彻底重置单选状态。
 */
export function MaterialSaveTargetModal({ visible, ...props }) {
  if (!visible) return null;
  return <MaterialSaveTargetDialog {...props} />;
}

function MaterialSaveTargetDialog({
  title = "选择保存位置",
  subtitle = "",
  options = [],
  defaultChoice = "",
  onCancel,
  onConfirm,
}) {
  const [choice, setChoice] = useState(() => String(defaultChoice || ""));
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const confirmBtnRef = useRef(null);
  const backdropPressRef = useRef(false);

  useModalFocusTrap({
    backdropRef,
    dialogRef,
    initialFocusRef: choice ? confirmBtnRef : dialogRef,
  });

  useEffect(() => {
    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        if (!isTopmostModalBackdrop(backdropRef.current)) return;
        e.preventDefault();
        onCancel?.();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  const canConfirm = Boolean(choice && options.some((opt) => opt.value === choice));

  const content = (
    <div
      ref={backdropRef}
      id="mat-save-target-modal"
      className="mat-modal-backdrop mat-save-target-backdrop"
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        if (e.target !== e.currentTarget) backdropPressRef.current = false;
      }}
      onClick={(e) => {
        if (backdropPressRef.current && e.target === e.currentTarget) {
          onCancel?.();
        }
        backdropPressRef.current = false;
      }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        className="mat-modal mat-save-target-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="mat-save-target-title"
        onKeyDown={(e) => {
          if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
          if (e.key === "Enter" && canConfirm && e.target?.tagName === "INPUT") {
            e.preventDefault();
            onConfirm?.(choice);
          }
        }}
      >
        <div className="mat-modal-head">
          <h3 id="mat-save-target-title" className="close-confirm-heading">
            <Layers size={18} className="mat-form-icon" aria-hidden="true" />
            <span>{title}</span>
          </h3>
          <button type="button" className="mat-modal-close" onClick={onCancel} title="取消" aria-label="取消">
            <X size={16} />
          </button>
        </div>

        <div className="mat-modal-body">
          {subtitle ? <p className="close-confirm-note">{subtitle}</p> : null}
          <div className="close-confirm-row" role="radiogroup" aria-label={title}>
            {options.map((opt) => (
              <label
                key={opt.value}
                className={`close-confirm-option${choice === opt.value ? " is-active" : ""}`}
              >
                <input
                  id={`mat-save-target-${opt.value}`}
                  type="radio"
                  name="matSaveTargetChoice"
                  value={opt.value}
                  checked={choice === opt.value}
                  onChange={() => setChoice(opt.value)}
                  className="close-confirm-field"
                />
                <div>
                  <div className="close-confirm-box-3">{opt.title}</div>
                  {opt.detail ? <div className="close-confirm-box-4">{opt.detail}</div> : null}
                </div>
              </label>
            ))}
          </div>
        </div>

        <div className="mat-modal-foot">
          <button type="button" className="btn btn-ghost" onClick={onCancel}>
            取消
          </button>
          <button
            ref={confirmBtnRef}
            id="mat-save-target-confirm"
            type="button"
            className="btn btn-primary"
            disabled={!canConfirm}
            onClick={() => {
              if (canConfirm) onConfirm?.(choice);
            }}
          >
            {CONFIRM_TEXT[choice] || "请先选择保存位置"}
          </button>
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}

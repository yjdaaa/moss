import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { KeyRound, X } from "lucide-react";
import { storeAuthToken, clearAuthToken, readAuthToken, isRemoteMode } from "../shared/api/authSession.js";
import { postJson } from "../api/client.js";
import { isTopmostModalBackdrop } from "../ui/AppDialog.jsx";
import { useModalFocusTrap } from "../ui/useModalFocusTrap.js";

// 关闭时整个对话框卸载，下次打开输入框与报错从空白开始；Hooks 放在内层组件，保证每次渲染调用顺序一致
export function AuthModal({ visible, ...props }) {
  return visible ? <AuthModalDialog {...props} /> : null;
}

function AuthModalDialog({ onClose, onAuthenticated }) {
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const codeInputRef = useRef(null);
  const backdropPressRef = useRef(false);
  const currentToken = readAuthToken();

  useModalFocusTrap({ backdropRef, dialogRef, initialFocusRef: codeInputRef });

  useEffect(() => {
    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        if (!isTopmostModalBackdrop(backdropRef.current)) return;
        e.preventDefault();
        if (busy) return;
        onClose?.();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  const handlePair = async () => {
    const trimmed = code.trim();
    if (trimmed.length !== 6 || !/^\d{6}$/.test(trimmed)) {
      setError("请输入正确的 6 位数字配对码");
      return;
    }

    setBusy(true);
    setError("");

    try {
      const res = await postJson("/v1/auth/pair", { pairing_code: trimmed });
      setBusy(false);

      if (res.ok && res.data?.success) {
        const token = res.data.result?.token;
        if (token) {
          storeAuthToken(token);
          if (onAuthenticated) onAuthenticated(token);
          onClose();
          // 手机连接电脑：配对前各页面的数据请求都被拒绝了，刷新一次重新加载
          if (isRemoteMode()) window.location.reload();
        } else {
          setError("服务端未返回有效配对凭据");
        }
      } else {
        setError(res.data?.result || res.data?.detail || "配对失败：配对码无效或已过期");
      }
    } catch (e) {
      setBusy(false);
      setError(`配对网络异常: ${e.message}`);
    }
  };

  const handleClearToken = () => {
    clearAuthToken();
    setCode("");
    setError("");
    if (onAuthenticated) onAuthenticated("");
  };

  const content = (
    <div
      ref={backdropRef}
      className="mat-modal-backdrop auth-box"
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        if (e.target !== e.currentTarget) backdropPressRef.current = false;
      }}
      onClick={(e) => {
        if (backdropPressRef.current && e.target === e.currentTarget && !busy) {
          onClose?.();
        }
        backdropPressRef.current = false;
      }}
    >
      <div ref={dialogRef} className="mat-modal auth-box-2" role="dialog" aria-modal="true" aria-labelledby="auth-modal-title">
        <div className="mat-modal-head">
          <h3 id="auth-modal-title" className="auth-heading">
            <KeyRound size={18} />
            <span>局域网访问配对认证</span>
          </h3>
          <button type="button" className="mat-modal-close" onClick={onClose} title="关闭" aria-label="关闭" disabled={busy}>
            <X size={16} />
          </button>
        </div>

        <div className="mat-modal-body">
          <p className="auth-note">
            手机或局域网设备首次访问本机 MOSS 时需要配对：输入电脑「偏好设置 → 手机连接」里的 6 位配对码即可。
          </p>

          <div className="mat-field">
            <label htmlFor="auth-code-input">6 位配对码</label>
            <input
              ref={codeInputRef}
              id="auth-code-input"
              type="text"
              inputMode="numeric"
              maxLength={6}
              placeholder="例如：123456"
              value={code}
              onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))}
              onKeyDown={(e) => {
                if (e.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter" && !busy && code.trim().length === 6) {
                  e.preventDefault();
                  void handlePair();
                }
              }}
              className="text-input auth-field"
              autoComplete="off"
            />
          </div>

          {error && (
            <div className="auth-box-3">
              {error}
            </div>
          )}

          {currentToken && (
            <div className="auth-row">
              <span>当前设备已配对</span>
              <button
                type="button"
                onClick={handleClearToken}
                className="auth-btn"
              >
                清除配对
              </button>
            </div>
          )}
        </div>

        <div className="mat-modal-foot">
          <button type="button" className="btn btn-ghost" onClick={onClose} disabled={busy}>
            取消
          </button>
          <button type="button" className="btn btn-primary" onClick={handlePair} disabled={busy || code.length !== 6}>
            {busy ? "验证中..." : "提交配对"}
          </button>
        </div>
      </div>
    </div>
  );
  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}

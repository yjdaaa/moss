import React, { useRef, useState } from "react";
import { Button, Field, Row, Sheet } from "../ui/index.js";
import "../ui/pages/tools.css";
import { storeAuthToken, clearAuthToken, readAuthToken, isRemoteMode } from "../shared/api/authSession.js";
import { postJson } from "../api/client.js";
// 关闭时整个对话框卸载，下次打开输入框与报错从空白开始；Hooks 放在内层组件，保证每次渲染调用顺序一致
export function AuthModal({ visible, ...props }) {
  return visible ? <AuthModalDialog {...props} /> : null;
}

function AuthModalDialog({ onClose, onAuthenticated }) {
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const codeInputRef = useRef(null);
  const currentToken = readAuthToken();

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

  return (
    <Sheet open layer="auth" size="sm" sensitive title="局域网访问配对认证" headerLeft={null}
      id="auth-modal" onClose={onClose} canClose={!busy} initialFocusRef={codeInputRef}
      className="m-tools-dialog"
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>取消</Button>
          <Button variant="pri" busy={busy} onClick={handlePair} disabled={code.length !== 6}>提交配对</Button>
        </>
      }
    >
      <p className="m-tools-note">在电脑上打开「设置 → 用手机控制」，输入那里显示的配对码。</p>
      <Field
        ref={codeInputRef}
        id="auth-code-input"
        label="6 位配对码"
        inputMode="numeric"
        maxLength={6}
        value={code}
        error={error}
        onChange={(value) => setCode(value.replace(/\D/g, ""))}
        onKeyDown={(e) => {
          if (e.isComposing || e.keyCode === 229) return;
          if (e.key === "Enter" && !busy && code.trim().length === 6) {
            e.preventDefault();
            void handlePair();
          }
        }}
        autoComplete="off"
      />
      {currentToken && (
        <Row title="当前设备已配对" trailing={<Button size="sm" onClick={handleClearToken}>清除配对</Button>} />
      )}
    </Sheet>
  );
}

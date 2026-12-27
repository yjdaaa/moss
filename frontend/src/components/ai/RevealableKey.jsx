import React, { useContext, useEffect, useRef, useState } from "react";
import { Eye, EyeOff } from "lucide-react";
import { aiProviderErrorMessage, revealAiProviderKey } from "../../shared/ai/aiProviders.js";
import { HostPageContext } from "../../shared/lib/hostPage.js";
import { listenWindowHidden } from "../../shared/lib/windowHidden.js";
import { useVoiceSurfaceVisible } from "../VoiceLayout.jsx";

/**
 * 已存密钥：默认只显示头尾，点眼睛才向后端要完整内容，再点隐藏。
 * 明文只在本组件状态里。看不见它时（窗口收进托盘、页面隐藏、切到别的页面、所在分组收起）立即清掉，
 * 并让还没回来的响应作废；收不到托盘通知时干脆不显示。调用方以 `providerKeyTarget` 作 key，换供应商、地址或密钥时随卸载清除。
 */
export function RevealableKey({ provider, disabled = false }) {
  const [plain, setPlain] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const surfaceVisible = useVoiceSurfaceVisible();
  const hostPage = useContext(HostPageContext);
  const requestRef = useRef(0);
  const trayReadyRef = useRef(null);
  // 任一“看不见”的信号到来，或显示它的页面、分组变了，都清一次
  useEffect(() => {
    const forget = () => {
      requestRef.current += 1;
      setPlain("");
      setLoading(false);
    };
    const onVisibility = () => {
      if (document.hidden) forget();
    };
    const tray = listenWindowHidden(forget);
    trayReadyRef.current = tray.ready;
    window.addEventListener("pagehide", forget);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      forget();
      tray.stop();
      window.removeEventListener("pagehide", forget);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [surfaceVisible, hostPage]);

  const toggle = async () => {
    setError("");
    if (plain) {
      setPlain("");
      return;
    }
    const request = ++requestRef.current;
    setLoading(true);
    const trayReady = await trayReadyRef.current;
    if (request !== requestRef.current) return;
    if (!trayReady) {
      setLoading(false);
      setError("收不到窗口收进托盘的通知，为免密钥留在屏幕上，暂不显示完整密钥；重启 MOSS 后再试");
      return;
    }
    const res = await revealAiProviderKey(provider.id);
    if (request !== requestRef.current) return;
    setLoading(false);
    if (res.ok && res.data?.success) setPlain(res.data.result.api_key);
    else setError(aiProviderErrorMessage(res));
  };

  return (
    <span className="ai-inline-key-value">
      <span className={`mono ai-inline-key-text${plain ? " is-plain" : ""}`} data-key-value={plain ? "plain" : "masked"}>
        {plain || provider.key_hint || "已存密钥"}
      </span>
      {!disabled ? (
        <button
          type="button"
          className="ai-inline-icon-btn"
          data-key-reveal-btn="true"
          aria-pressed={Boolean(plain)}
          aria-label={`${plain ? "隐藏" : "显示"} ${provider.name} 的完整密钥`}
          title={plain ? "隐藏密钥" : "显示完整密钥"}
          disabled={loading}
          onClick={() => void toggle()}
        >
          {loading ? (
            <span className="ai-inline-spin" aria-hidden="true" />
          ) : plain ? (
            <EyeOff size={14} aria-hidden="true" />
          ) : (
            <Eye size={14} aria-hidden="true" />
          )}
        </button>
      ) : null}
      {error ? <span className="ai-inline-note is-warn" role="alert">{error}</span> : null}
    </span>
  );
}

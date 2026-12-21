import React, { useEffect, useState } from "react";
import { Link2 } from "lucide-react";
import { requestAiRegistryGoto } from "../aiRegistryFocus.js";
import { getJson, postJson } from "../api/client.js";
import { FoldHeader } from "./FoldHeader.jsx";
import { VoiceGroup, useVoiceSurfaceVisible } from "./VoiceLayout.jsx";

const sources = {
  local_jev: "本地 Jev",
  registry_local_gateway: "本机网关",
  registry_openrouter: "OpenRouter",
  registry_typesafe: "TypeSafe",
  unconfigured: "未配置",
};

export function JevSettingsSection({ frame = "settings", onBusyChange, builtin }) {
  const [status, setStatus] = useState(null);
  const [pending, setPending] = useState(null);
  const busy = pending !== null;
  const [error, setError] = useState("");
  const [readFailed, setReadFailed] = useState(false);
  const visible = useVoiceSurfaceVisible();
  const signal = JSON.stringify(builtin?.status?.jev);
  useEffect(() => {
    if (!visible || busy) return undefined;
    let current = true;
    const refresh = async () => {
      const res = await getJson("/api/jev/status");
      if (!current) return;
      const success = res.ok && res.data?.success;
      setReadFailed(!success);
      if (success) setStatus(res.data.result);
    };
    void refresh();
    const onVisibility = () => { if (!document.hidden) void refresh(); };
    globalThis.document?.addEventListener("visibilitychange", onVisibility);
    return () => {
      current = false;
      globalThis.document?.removeEventListener("visibilitychange", onVisibility);
    };
  }, [visible, signal, busy]);

  const toggle = async (enabled) => {
    setPending(enabled);
    onBusyChange?.(true);
    setError("");
    try {
      const res = await postJson("/api/settings", { jev_enabled: enabled });
      if (res.ok && res.data?.success) {
        setStatus({ ...status, enabled });
        void builtin?.refresh?.();
      } else {
        setError(res.data?.result || "保存 Jev 设置失败");
      }
    } finally {
      setPending(null);
      onBusyChange?.(false);
    }
  };

  const title = "Jev 加工反馈判断";
  const summary = status
    ? [status.enabled ? "已启用" : "未启用", sources[status.source] || status.provider, status.model].filter(Boolean).join(" · ")
    : readFailed ? "读取失败" : "读取中…";
  const prefix = frame === "voice" ? "voice-official-jev" : "settings-jev";
  const body = (
    <>
      <label className="settings-label">
        <input id={`${prefix}-enabled`} type="checkbox" checked={pending ?? Boolean(status?.enabled)}
          disabled={busy || !status} onChange={(event) => void toggle(event.target.checked)} />
        启用 Jev 判断加工反馈
      </label>
      {status && <p className="settings-text">{status.configured ? "已就绪" : status.reason || "未配置"} {status.endpoint}</p>}
      {readFailed && <span role="alert">读取 Jev 状态失败</span>}
      {error && <span role="alert">{error}</span>}
      <button type="button" className="voice-link-btn" id={`${prefix}-goto-registry`} disabled={busy}
        onClick={() => requestAiRegistryGoto({ slot: "laser_feedback", view: "slots" })}>
        去账本绑定加工反馈
      </button>
    </>
  );
  if (frame === "voice") {
    return <VoiceGroup id="official-jev" title={title} summary={summary}>{body}</VoiceGroup>;
  }
  return (
    <div className="ob-fold settings-box-3" id="settings-jev">
      <FoldHeader variant="section" id="settings-jev" icon={Link2} title={title} summary={summary} defaultOpen={false} />
      {body}
    </div>
  );
}

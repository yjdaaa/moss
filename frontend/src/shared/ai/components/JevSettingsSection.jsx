import React, { useCallback, useEffect, useRef, useState } from "react";
import { getJson, postJson } from "../../../api/client.js";
import { hasDesktopSession, isReadOnlyReferenceClient } from "../../api/authSession.js";
import { Check, Disclosure, Group, Pill, Warn } from "../../../ui/index.js";
import { InlineSlotConfigurator } from "./InlineSlotConfigurator.jsx";
import { VoiceSurfaceVisibleContext, useVoiceDirty, useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";
import "./aiModels.css";

/** 加工反馈开关关着时，选好的模型只算“已选用”。 */
export const FEEDBACK_IDLE_TEXT = "加工反馈没开启，开启后才会用到";

const sources = {
  local_jev: "本地 Jev",
  registry_local_gateway: "本机网关",
  registry_openrouter: "OpenRouter",
  registry_typesafe: "TypeSafe",
  unconfigured: "未配置",
};

function VoiceJevFrame({ title, summary, dirty, visible, open, setOpen, children }) {
  useVoiceDirty(dirty);
  return (
    <div className="m-ai-jev-root" id="voice-group-official-jev">
      <Group>
        <Disclosure
          title={
            <>
              {title}
              {dirty ? <>{" "}<Pill tone="warn" data-dirty-badge="true">未保存</Pill></> : null}
            </>
          }
          summary={summary}
          open={open}
          onOpenChange={setOpen}
          keepMounted
        >
          <VoiceSurfaceVisibleContext.Provider value={visible}>
            {children}
          </VoiceSurfaceVisibleContext.Provider>
        </Disclosure>
      </Group>
    </div>
  );
}

export function JevSettingsSection({ frame = "settings", onBusyChange, onDraftChange, builtin }) {
  const [status, setStatus] = useState(null);
  const [pending, setPending] = useState(null);
  const [slotDraftDirty, setSlotDraftDirty] = useState(false);
  const [open, setOpen] = useState(false);
  const busy = pending !== null;
  const [error, setError] = useState("");
  const [readFailed, setReadFailed] = useState(false);
  const mountedRef = useRef(true);
  const onDraftChangeRef = useRef(onDraftChange);
  onDraftChangeRef.current = onDraftChange;
  const parentVisible = useVoiceSurfaceVisible();
  const visible = Boolean(parentVisible);
  const bodyVisible = Boolean(parentVisible && (frame === "voice" ? open : true));
  const signal = JSON.stringify(builtin?.status?.jev);
  const canEditModels = hasDesktopSession() && !isReadOnlyReferenceClient();

  const handleSlotDraftChange = useCallback((draft) => {
    const dirty = Boolean(draft?.dirty);
    setSlotDraftDirty(dirty);
    onDraftChangeRef.current?.(dirty);
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      onDraftChangeRef.current?.(false);
    };
  }, []);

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

  const refreshStatus = async () => {
    const res = await getJson("/api/jev/status");
    if (!mountedRef.current) return;
    const success = res.ok && res.data?.success;
    setReadFailed(!success);
    if (success) setStatus(res.data.result);
  };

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
    <div className="m-ai-jev-root">
      <Check
        id={`${prefix}-enabled`}
        label="启用 Jev 判断加工反馈"
        description={status ? `${status.configured ? "已就绪" : status.reason || "未配置"}${status.endpoint ? ` · ${status.endpoint}` : ""}` : null}
        checked={pending ?? Boolean(status?.enabled)}
        disabled={busy || !status}
        onChange={(checked) => void toggle(checked)}
      />
      {readFailed ? <Warn tone="error">读取 Jev 状态失败</Warn> : null}
      {error ? <Warn tone="error">{error}</Warn> : null}
      <div className="m-ai-jev-slot">
        <InlineSlotConfigurator
          slotId="laser_feedback"
          compact
          disabled={!canEditModels || busy}
          idleReason={status?.enabled ? "" : FEEDBACK_IDLE_TEXT}
          runtimeBinding={status?.enabled ? { valid: status.configured, reason: status.reason, model_id: status.configured && status.model } : null}
          onDraftChange={handleSlotDraftChange}
          onChanged={() => {
            void refreshStatus();
            void builtin?.refresh?.();
          }}
        />
      </div>
    </div>
  );

  if (frame === "voice") {
    return (
      <VoiceJevFrame
        title={title}
        summary={summary}
        dirty={slotDraftDirty}
        visible={bodyVisible}
        open={open}
        setOpen={setOpen}
      >
        {body}
      </VoiceJevFrame>
    );
  }

  const foldSummary = slotDraftDirty ? `${summary} · 未保存` : summary;
  return (
    <div className="m-ai-jev-root" id="settings-jev">
      <Group>
        <Disclosure
          id="settings-jev-fold"
          title={title}
          summary={foldSummary}
          defaultOpen={false}
          keepMounted
        >
          {body}
        </Disclosure>
      </Group>
    </div>
  );
}

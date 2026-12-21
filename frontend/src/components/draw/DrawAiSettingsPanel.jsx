import React from "react";
import { DrawAiRegistryChannelBanner } from "./AiProviderRegistryPanel.jsx";

export function DrawAiSettingsPanel({ status, onOpenRegistry }) {
  if (!status) return <p className="draw-ai-muted">正在读取模型设置…</p>;
  const canBind = status.can_edit && onOpenRegistry;
  return (
    <div className="draw-ai-settings" id={canBind ? "draw-ai-settings" : "draw-ai-settings-readonly"}>
      <DrawAiRegistryChannelBanner status={status} onOpenRegistry={onOpenRegistry} />
      {!canBind ? <p className="draw-ai-muted">请在电脑端的创作画板里绑定模型。</p> : null}
    </div>
  );
}

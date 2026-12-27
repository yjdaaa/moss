import React from "react";
import { Check, RotateCcw } from "lucide-react";
import { LinkButton } from "../../../ui/index.js";
import {
  AI_CAPABILITY_KEYS,
  AI_CAPABILITY_LABELS,
  effectiveModelCapabilities,
} from "../aiProviders.js";
import "./aiModels.css";

/** 8 项模型能力芯片原地编辑器（点击即调用 upsertAiProviderModel 并全站同步）。 */
export function ModelCapabilityEditor({
  model,
  requiredCap = "",
  affectedBrokenSlots = [],
  disabled = false,
  busy = false,
  onToggleCap,
  onResetOverrides,
}) {
  const effCaps = new Set(effectiveModelCapabilities(model));
  const hasOverride = Array.isArray(model?.capability_overrides);
  return (
    <div className="m-ai-cap-editor">
      <div className="m-ai-cap-grid" role="group" aria-label={`调整 ${model.id} 的能力标签`}>
        {AI_CAPABILITY_KEYS.map((cap) => {
          const active = effCaps.has(cap);
          const isNeeded = Boolean(requiredCap && cap === requiredCap);
          return (
            <button
              key={cap}
              type="button"
              data-cap-toggle={cap}
              className={`m-ai-cap-toggle${active ? " is-on" : ""}${isNeeded ? " is-needed" : ""}`}
              aria-pressed={active}
              disabled={disabled || busy}
              onClick={() => onToggleCap?.(cap)}
            >
              <span className="m-ai-cap-box" aria-hidden="true">
                <Check size={10} strokeWidth={3.2} />
              </span>
              <span>{AI_CAPABILITY_LABELS[cap]}</span>
            </button>
          );
        })}
        {hasOverride && !disabled ? (
          <LinkButton
            disabled={busy}
            onClick={() => onResetOverrides?.()}
          >
            <RotateCcw size={12} aria-hidden="true" />
            {" "}恢复自动识别
          </LinkButton>
        ) : null}
      </div>
      {affectedBrokenSlots.length > 0 ? (
        <p className="m-ai-note is-warn" role="status">
          「{affectedBrokenSlots.join(" / ")}」正在使用该模型，但已缺少所需能力；已保留绑定，建议改选其他模型。
        </p>
      ) : (
        <p className="m-ai-note">勾选后立即同步到全部页面。</p>
      )}
    </div>
  );
}

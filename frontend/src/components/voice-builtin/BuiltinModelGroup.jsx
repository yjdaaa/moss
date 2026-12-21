import React from "react";
import { requestAiRegistryGoto } from "../../aiRegistryFocus.js";
import { MIX_SECTIONS, builtinSectionSourceView, voiceBindingReady, voiceBindingSummary } from "../../voiceState.js";
import { VoiceGroup } from "../VoiceLayout.jsx";
import { DashscopeCloneCard } from "./DashscopeCloneCard.jsx";

export function VoiceBinding({ section, binding }) {
  return (
    <div className="voice-hint voice-inline" id={`voice-registry-banner-${section}`}>
      <span>
        账本 · {voiceBindingSummary(binding)}
        {binding?.fallback?.model_id && ` · 备用 ${binding.fallback.model_id}`}
      </span>
      <button type="button" className="voice-link-btn" id={`voice-registry-goto-${section}`}
        onClick={() => requestAiRegistryGoto({ slot: `voice_${section}`, view: "slots" })}>
        去账本绑定
      </button>
    </div>
  );
}

export function BuiltinModelGroup({ section, builtin }) {
  const { status } = builtin;
  const view = builtinSectionSourceView(section, status);
  const binding = status.registry_bindings?.[`voice_${section}`];
  const ready = voiceBindingReady(binding);
  const active = view.source === "cloud";
  return (
    <VoiceGroup
      id={`builtin-model-${section}`}
      title={MIX_SECTIONS.find((item) => item.key === section).label}
      summary={view.activeText}
      tone={(active ? ready : view.localReady) ? "ok" : "warn"}
      defaultOpen={section === "llm" && active && !ready}
      persistFold={false}
    >
      <VoiceBinding section={section} binding={binding} />
      {section === "tts" && binding?.binding_mode === "registry_ref" && binding.protocol === "dashscope" && (
        <DashscopeCloneCard key={JSON.stringify([binding.provider_id, binding.model_id])} binding={binding} builtin={builtin} />
      )}
    </VoiceGroup>
  );
}

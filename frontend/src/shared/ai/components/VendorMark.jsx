import React from "react";
import {
  Cloud,
  Cpu,
  Globe,
  Layers,
  MessageSquare,
  Mic,
  Plug,
  ShieldAlert,
  Sparkles,
  Volume2,
  Zap,
} from "lucide-react";
import "./aiModels.css";

const VENDOR_VISUAL_META = Object.freeze({
  dashscope: { tone: "orange", Icon: Cloud },
  openrouter: { tone: "indigo", Icon: Globe },
  openai: { tone: "green", Icon: Sparkles },
  gemini: { tone: "blue", Icon: Sparkles },
  deepseek: { tone: "blue", Icon: Zap },
  moonshot: { tone: "teal", Icon: MessageSquare },
  zhipu: { tone: "blue", Icon: Layers },
  minimax: { tone: "indigo", Icon: Sparkles },
  volcengine: { tone: "teal", Icon: Cloud },
  xai: { tone: "indigo", Icon: Zap },
  groq: { tone: "orange", Icon: Zap },
  siliconflow: { tone: "indigo", Icon: Layers },
  typesafe: { tone: "indigo", Icon: ShieldAlert },
  doubao: { tone: "teal", Icon: Mic },
  edge_tts: { tone: "blue", Icon: Volume2 },
  deepgram: { tone: "green", Icon: Mic },
  fish_audio: { tone: "blue", Icon: Volume2 },
  elevenlabs: { tone: "indigo", Icon: Volume2 },
  assemblyai: { tone: "green", Icon: Mic },
  gpt_sovits: { tone: "green", Icon: Volume2 },
  ollama: { tone: "green", Icon: Cpu },
  magpie: { tone: "orange", Icon: Plug },
  one_api: { tone: "teal", Icon: Layers },
  custom_loopback: { tone: "gray", Icon: Cpu },
  custom_openai_compat: { tone: "gray", Icon: Plug },
});

/** 服务商图标徽章；`Icon` 供「本地模型」这类不在厂商目录里的来源使用。 */
export function VendorMark({ vendorId = "", size = "sm", Icon: OwnIcon = null }) {
  const meta = VENDOR_VISUAL_META[vendorId] || VENDOR_VISUAL_META.custom_openai_compat;
  const Icon = OwnIcon || meta.Icon;
  const iconSize = size === "lg" ? 17 : 14;
  return (
    <span
      className={`m-ai-vmark is-${meta.tone}${size === "lg" ? " is-lg" : ""}`}
      aria-hidden="true"
    >
      <Icon size={iconSize} strokeWidth={1.9} />
    </span>
  );
}

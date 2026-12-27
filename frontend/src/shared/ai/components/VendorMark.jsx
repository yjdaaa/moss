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

const VENDOR_VISUAL_META = Object.freeze({
  dashscope: { hue: 24, Icon: Cloud },
  openrouter: { hue: 252, Icon: Globe },
  openai: { hue: 162, Icon: Sparkles },
  gemini: { hue: 224, Icon: Sparkles },
  deepseek: { hue: 218, Icon: Zap },
  moonshot: { hue: 204, Icon: MessageSquare },
  zhipu: { hue: 214, Icon: Layers },
  minimax: { hue: 282, Icon: Sparkles },
  volcengine: { hue: 196, Icon: Cloud },
  xai: { hue: 240, Icon: Zap },
  groq: { hue: 18, Icon: Zap },
  siliconflow: { hue: 272, Icon: Layers },
  typesafe: { hue: 260, Icon: ShieldAlert },
  doubao: { hue: 186, Icon: Mic },
  edge_tts: { hue: 200, Icon: Volume2 },
  deepgram: { hue: 158, Icon: Mic },
  fish_audio: { hue: 212, Icon: Volume2 },
  elevenlabs: { hue: 232, Icon: Volume2 },
  assemblyai: { hue: 142, Icon: Mic },
  gpt_sovits: { hue: 168, Icon: Volume2 },
  ollama: { hue: 152, Icon: Cpu },
  magpie: { hue: 46, Icon: Plug },
  one_api: { hue: 190, Icon: Layers },
  custom_loopback: { hue: 248, Icon: Cpu },
  custom_openai_compat: { hue: 250, Icon: Plug },
});

/** 服务商图标徽章；`Icon` 供「本地模型」这类不在厂商目录里的来源使用。 */
export function VendorMark({ vendorId = "", size = "sm", Icon: OwnIcon = null }) {
  const meta = VENDOR_VISUAL_META[vendorId] || VENDOR_VISUAL_META.custom_openai_compat;
  const Icon = OwnIcon || meta.Icon;
  const iconSize = size === "lg" ? 17 : 14;
  return (
    <span
      className={`ai-inline-vmark${size === "lg" ? " is-lg" : ""}`}
      style={{ "--vmark-h": String(meta.hue) }}
      aria-hidden="true"
    >
      <Icon size={iconSize} strokeWidth={1.9} />
    </span>
  );
}

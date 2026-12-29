export const VOICE_ROOT = "/device/voice";
export const VOICE_GOTO_EVENT = "moss:voice-goto";

const groups = {
  "builtin-service": "help",
  "settings-builtinAdvanced": "adv",
  "official-jev": "model/more",
  "builtin-model-asr": "model/asr",
  "builtin-model-llm": "model/llm",
  "builtin-model-tts": "model/tts",
  "builtin-model-jev": "model/more",
  vision: "model/vis",
  "managed-clone": "clone",
  "local-models": "dl",
  experience: "role",
  "builtin-devices": "hw",
  "device-usb-provision": "usb",
  "screen-preview": "face",
  "wake-word": "wake",
  "device-firmware": "fw",
  "live-debug-traces": "chat",
  agent: "adv/developer",
  "home-approvals": "home",
  memory: "priv",
};
const targets = {
  "voice-local-vad-addons": "model/vad",
  "voice-local-colab-bridge": "model/more",
  "voice-experience-accuracy": "words",
};
const tabs = { service: "help", models: "model", devices: "hw", features: "more", privacy: "priv", records: "events" };

export function voicePathFor({ tab, group = "", target = "" }) {
  if (group === "ai-bench-hub") return { path: "/settings/advanced", anchor: target || "voice-group-ai-testing" };
  const slot = target.match(/^voice-builtin-mix-select-(asr|llm|tts|vision|vad|jev)$/)?.[1];
  const page = slot ? (slot === "vad" ? "model/vad" : groups[slot === "vision" ? slot : `builtin-model-${slot}`])
    : targets[target] || groups[group] || tabs[tab];
  const anchor = target || (group === "home-approvals" ? group : group ? `voice-group-${group}` : "");
  return { path: page ? `${VOICE_ROOT}/${page}` : VOICE_ROOT, anchor };
}

export function requestVoiceGoto(detail) {
  globalThis.window?.dispatchEvent?.(new CustomEvent(VOICE_GOTO_EVENT, { detail }));
}

export function isModelPage(path) {
  const section = path.split("/")[3];
  return path.startsWith(VOICE_ROOT + "/") && ["model", "clone", "dl", "role", "words", "tts"].includes(section);
}

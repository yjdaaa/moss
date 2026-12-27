import { VOICE_ROOT, voicePathFor } from "../../shared/lib/voiceRoutePaths.js";

export { VOICE_ROOT, voicePathFor };
export const VOICE_GOTO_EVENT = "moss:voice-goto";

export function requestVoiceGoto(detail) {
  globalThis.window?.dispatchEvent?.(new CustomEvent(VOICE_GOTO_EVENT, { detail }));
}

export function isModelPage(path) {
  const section = path.split("/")[3];
  return path.startsWith(VOICE_ROOT + "/") && ["model", "clone", "dl", "role", "words", "tts"].includes(section);
}

export {
  VOICE_GOTO_EVENT,
  VOICE_ROOT,
  isModelPage,
  requestVoiceGoto,
  voicePathFor,
} from "../../shared/lib/voiceRoutePaths.js";

const VOICE_MORE_SECTIONS = new Set(["music", "docs", "web", "home"]);

/**
 * 小智子页的上一层。"" 是小智根页，"priv" / "more" 是对应分组，null 表示按路径截断。
 * 官方小智的模型页，以及「刻东西、查材料、看图」，都回小智。
 */
export function voiceParentSection(section, { voiceMode = "", isModel = false } = {}) {
  if ((voiceMode === "official" && isModel) || section === "tools/strict") return "";
  if (section === "who") return "priv";
  if (VOICE_MORE_SECTIONS.has(section)) return "more";
  return null;
}

// Home Assistant 设置的客户端预校验，逐条对照 crates/moss-voice/src/settings.rs 的 BuiltinHomeAssistant 校验：
// 地址只允许“无账号、密码、参数、片段、子路径”的 HTTPS；别名去空白后小写不重复、不超过 64 个字符、无控制字符，
// 且不得长得像别的实体 ID（<允许的类型>.<字母数字_->）。后端仍是最终裁决，这里只为在写入令牌、撤销授权之前先拦下明显的错误。

export const HOME_ALIAS_MAX_CHARS = 64;
export const HOME_BASE_URL_MAX_BYTES = 512;
const HOME_DOMAINS = new Set(["light", "switch", "climate", "lock", "alarm_control_panel", "cover", "media_player"]);
const CONTROL_CHAR_ANY = /\p{Cc}/u;
const CONTROL_CHARS = /\p{Cc}/gu;
const UTF8_ENCODER = new TextEncoder();

const charCount = (text) => Array.from(text).length;
const clip = (text, max) => Array.from(text).slice(0, max).join("").trim();

/** 地址能通过后端校验时返回空串，否则返回给用户看的原因。 */
export function homeBaseUrlError(raw) {
  const text = String(raw ?? "").trim();
  if (!text) return "请先填写 Home Assistant 的 HTTPS 地址。";
  if (UTF8_ENCODER.encode(text).length > HOME_BASE_URL_MAX_BYTES) return "Home Assistant 地址过长（最多 512 字节）。";
  if (CONTROL_CHAR_ANY.test(text)) return "Home Assistant 地址里不能包含控制字符。";
  let url;
  try {
    url = new URL(text);
  } catch {
    return "Home Assistant 地址格式错误，应形如 https://homeassistant.local:8123 。";
  }
  if (url.protocol !== "https:") return "Home Assistant 地址必须以 https:// 开头。";
  if (!url.hostname) return "Home Assistant 地址缺少主机名。";
  if (url.username || url.password) return "地址里不能带账号或密码。";
  // 空的“?”和“#”在 URL 对象里读不出来，直接看原文
  if (text.includes("?") || text.includes("#")) return "地址里不能带参数或片段（? 和 # 之后的内容）。";
  if (url.pathname !== "/") return "地址不能带子路径，只填到端口，例如 https://homeassistant.local:8123 。";
  return "";
}

/** 别名是否长得像某个合法的实体 ID（后端会拒绝，防止别名冒充别的设备）。 */
export function aliasLooksLikeEntityId(alias) {
  const text = String(alias ?? "").trim().toLowerCase();
  const dot = text.indexOf(".");
  if (dot < 0) return false;
  const domain = text.slice(0, dot);
  const name = text.slice(dot + 1);
  return HOME_DOMAINS.has(domain) && name.length > 0 && /^[a-z0-9_-]+$/.test(name);
}

/**
 * 给勾选的设备取别名：优先用显示名；重名时加“（实体 ID）”后缀；放不进 64 个字符就退回裸实体 ID。
 * 显示名为空、长得像实体 ID（后端会拒绝）时改用实体 ID 里的名字部分。`taken` 是已占用别名（去空白、小写）的集合。
 */
export function pickHomeAlias(item, taken) {
  const entityId = String(item?.entity_id || "").trim();
  const isTaken = (alias) => taken.has(alias.trim().toLowerCase());
  const clean = (text) => String(text ?? "").replace(CONTROL_CHARS, " ").replace(/\s+/g, " ").trim();
  let base = clean(item?.name);
  if (aliasLooksLikeEntityId(base) && base.toLowerCase() !== entityId.toLowerCase()) base = "";
  if (!base) base = clean((entityId.split(".")[1] || "").replace(/_/g, " "));
  if (!base) base = entityId;
  base = clip(base, HOME_ALIAS_MAX_CHARS);
  if (!isTaken(base) && (!aliasLooksLikeEntityId(base) || base.toLowerCase() === entityId.toLowerCase())) return base;
  const suffixed = `${base}（${entityId}）`;
  if (charCount(suffixed) <= HOME_ALIAS_MAX_CHARS && !isTaken(suffixed)) return suffixed;
  if (charCount(entityId) <= HOME_ALIAS_MAX_CHARS && !isTaken(entityId)) return entityId;
  // 实体 ID 本身也放不下：把“.”换成空格再截断，避开“像实体 ID”的限制；仍冲突就交给保存时的后端校验报错
  return clip(entityId.replace(".", " "), HOME_ALIAS_MAX_CHARS);
}

/** 根据后端 `voice_home_save` 回执同步只读与控制开关状态（缺失字段时按已撤销 `false` 处理）。 */
export function homeSavePermissionState(result) {
  return {
    voiceReadEnabled: Boolean(result?.voice_read_enabled),
    voiceControlEnabled: Boolean(result?.voice_control_enabled),
  };
}

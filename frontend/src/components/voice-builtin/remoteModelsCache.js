import {
  chatOnlyGatewayName,
  modelsListKey,
  modelsListUrl,
  isDashscope,
  isDoubao,
  isEdge,
  ownKeyReusable,
} from "../../voiceState.js";

/** 已读取的服务商模型列表内存缓存（切换标签页或同服务商跨分区时直接复用，点“刷新列表”时强制重读）。 */
const REMOTE_MODELS_CACHE = new Map();

function remoteCacheKey(section, form, entry, peerKeySet = false) {
  const baseKey = modelsListKey(form, entry, peerKeySet, section);
  if (isDoubao(form) || isDashscope(form) || isEdge(form)) return baseKey;
  const hasKey = Boolean(String(form?.api_key || "").trim() || ownKeyReusable(entry, form, section) || peerKeySet);
  const isClineLlm = section === "llm" && chatOnlyGatewayName(form?.url) === "Cline (api.cline.bot)";
  return hasKey && !isClineLlm ? `shared:${baseKey}` : `${section}:${baseKey}`;
}

/** 提交非空密钥或删除供应商时，按规范化 `modelsUrl` 清除所有同源分区缓存，防止旧密钥模型列表残留。 */
function clearRemoteModelsCacheByUrl(rawUrl) {
  const targetUrl = modelsListUrl(rawUrl);
  if (!targetUrl) return 0;
  let removed = 0;
  for (const key of [...REMOTE_MODELS_CACHE.keys()]) {
    const jsonPart = key.replace(/^(?:shared|llm|asr|tts):/, "");
    try {
      const parsed = JSON.parse(jsonPart);
      if (Array.isArray(parsed) && parsed[1] === targetUrl) {
        REMOTE_MODELS_CACHE.delete(key);
        removed += 1;
      }
    } catch {
      // 非 OpenAI 兼容 JSON 键跳过
    }
  }
  return removed;
}

export { REMOTE_MODELS_CACHE, remoteCacheKey, clearRemoteModelsCacheByUrl };

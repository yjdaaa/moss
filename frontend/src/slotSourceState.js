// 模型槽位的唯一状态判断：“正在用”只在这里得出，“能不能选用”也只在这里检查。
// 列表、底部条、模型行、分组摘要和确认动作都用这里的结果，不各自推断。
import { bindingScopeStale, partitionSlotModels, protocolIsKeyless } from "./aiProviders.js";

export function providerNeedsKey(provider) {
  return provider.key_requirement === "required" && !provider.has_key && !protocolIsKeyless(provider.protocol);
}

/** 密钥草稿对应的目标：供应商、源站或已存密钥任何一样变了，之前填的草稿都不能再用。 */
export function providerKeyTarget(provider) {
  return JSON.stringify([provider.id, provider.base_url, provider.binding_scope, provider.key_revision]);
}

/** 来源已选中时该写什么：有问题写问题，承载它的服务没在运行只能写“已选用”。 */
export function selectedSourceLabel({ problem = "", idle = false }) {
  return problem || (idle ? "已选用" : "正在用");
}

/** 语音服务最近一次同步账本时，没用上这个槽位的原因；空串表示没有失败。 */
function voiceSyncProblem(sync, slotId) {
  if (sync?.applied_mode !== "error" && !sync?.revoked_slots?.includes(slotId)) return "";
  return `语音服务没有用上这个模型${sync.last_sync_error ? `：${sync.last_sync_error}` : ""}`;
}

/**
 * 已保存的云端绑定现在处于什么状态。
 * - `selected`：实际来源就是它；`label` 只有真的在用时才是“正在用”；`reason` 是要告诉用户的原因。
 * - `runtime`：用这个槽位的功能报告的 `{ valid, reason, provider_id?, model_id? }`，没有时只看账本。
 *   它按自己的节奏刷新，说的还是别的模型时不能当作已经生效。
 * - `sync`：语音槽位的同步结果 `voice_sync`。
 */
export function boundSlotState({ slotId, binding, provider, overridden = false, idle = false, runtime = null, sync = null }) {
  if (binding?.mode !== "registry_ref" || !provider) return { selected: false, label: "未设置", problem: false, reason: "" };
  const problem = !provider.enabled
    ? "已停用"
    : providerNeedsKey(provider)
      ? "缺少密钥"
      : bindingScopeStale(binding, provider)
        ? "需重新确认"
        : "";
  if (problem) return { selected: false, label: problem, problem: true, reason: "" };
  const confirmed = runtime?.binding_mode !== "unbound"
    && ["provider_id", "model_id"].every((key) => !runtime?.[key] || runtime[key] === binding[key]);
  if (runtime && confirmed && !runtime.valid) {
    return { selected: false, label: "暂不可用", problem: true, reason: runtime.reason || "这个模型现在用不了" };
  }
  if (overridden) return { selected: false, label: "已保存", problem: false, reason: "" };
  const syncProblem = idle ? "" : voiceSyncProblem(sync, slotId);
  if (syncProblem) return { selected: true, label: "没有生效", problem: true, reason: syncProblem };
  return {
    selected: true,
    label: selectedSourceLabel({ idle: idle || !confirmed || sync?.applied_mode === "pending" }),
    problem: false,
    reason: "",
  };
}

/**
 * 选用某家供应商（和某个模型）前的检查，不能用时返回给用户看的原因。
 * `modelId` 留空表示沿用已保存的模型：它是用户确认过的，能不能调用由后端判断。
 * `auto` 表示替用户恢复上次的模型：能力没有明确标上就不自动用，让用户自己确认。
 */
export function slotChoiceProblem({ slotId, provider, modelId = "", forEdit = false, auto = false }) {
  if (!provider) return "所选服务商已不可用，请重新选择";
  if (!provider.enabled) return `服务商「${provider.name}」已停用，请先重新启用`;
  if (providerNeedsKey(provider)) return `请先填写「${provider.name}」的密钥`;
  if (!modelId) return "";
  const { matched, unknown, hidden } = partitionSlotModels(slotId, provider, { forEdit });
  const isPicked = (m) => m.id === modelId;
  if (matched.some(isPicked) || (!auto && unknown.some(isPicked))) return "";
  return hidden.some(isPicked) || unknown.some(isPicked)
    ? `模型 ${modelId} 没有标这一项能力，请先点「改能力」补标，或改选别的模型`
    : `模型 ${modelId} 已不在「${provider.name}」的模型列表里，请重新选择`;
}

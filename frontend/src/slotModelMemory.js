/**
 * 每个槽位在每家供应商上次用的模型与专属设置（音色、语速等），供列表里切走再切回时直接恢复。
 * 只是本机界面偏好，不含密钥；存储不可用或内容损坏时当作没有记录，由用户重新选模型。
 */
const KEY = "moss_slot_last_models";

function readAll(storage) {
  try {
    const parsed = JSON.parse((storage ?? globalThis.localStorage)?.getItem(KEY) || "{}");
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch (_error) {
    return {};
  }
}

export function readSlotModel(slotId, providerId, storage) {
  const saved = readAll(storage)[`${slotId}:${providerId}`];
  return typeof saved?.model_id === "string" ? saved : null;
}

export function rememberSlotModel(slotId, binding, storage) {
  const all = readAll(storage);
  all[`${slotId}:${binding.provider_id}`] = { model_id: binding.model_id, extras: binding.extras || {} };
  try {
    (storage ?? globalThis.localStorage)?.setItem(KEY, JSON.stringify(all));
  } catch (_error) {
    // 忽略：只影响下次切回时要不要重新选模型
  }
}

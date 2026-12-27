// 统一模型供应商账本（Provider Registry）单项 / 增量 HTTP API 客户端。
import { deleteJson, getJson, postJson, putJson } from "../../api/client.js";

export function generateDrawAiRequestId() {
  const rand = typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
  return `req-${rand}`;
}

export function cancelDrawAiRequest(requestId, options) {
  const id = String(requestId || "").trim();
  if (!id) return Promise.resolve({ ok: false, status: 400, data: { success: false, result: "缺少 request_id" } });
  return postJson("/api/draw/ai-cancel", { request_id: id }, { timeoutMs: 5_000, ...options });
}

function normalizeProviderMutationBody(body) {
  if (!body || typeof body !== "object") return {};
  const payload = { ...body };
  if (Object.prototype.hasOwnProperty.call(payload, "vendor_id")) {
    const vid = typeof payload.vendor_id === "string" ? payload.vendor_id.trim() : payload.vendor_id;
    if (vid === "" || vid === undefined) {
      delete payload.vendor_id;
    } else {
      payload.vendor_id = vid;
    }
  }
  if (Object.prototype.hasOwnProperty.call(payload, "region_id")) {
    const rid = typeof payload.region_id === "string" ? payload.region_id.trim() : payload.region_id;
    if (!payload.vendor_id || rid === "" || rid === undefined) {
      delete payload.region_id;
    } else {
      payload.region_id = rid;
    }
  }
  return payload;
}

export function fetchAiProviders(options) {
  return getJson("/api/ai/providers", { timeoutMs: 15_000, ...options });
}

export function createAiProvider(body, options) {
  return postJson("/api/ai/providers", normalizeProviderMutationBody(body), { timeoutMs: 15_000, ...options });
}

export function updateAiProvider(providerId, body, options) {
  return putJson(
    `/api/ai/providers/${encodeURIComponent(providerId)}`,
    normalizeProviderMutationBody(body),
    { timeoutMs: 15_000, ...options },
  );
}

/** 整条更新接口的请求体：沿用已存字段，只改 `changes` 里给出的项；默认保留原密钥。 */
export function providerUpdateBody(provider, revision, changes = {}) {
  return {
    name: provider.name,
    protocol: provider.protocol,
    gateway_preset: provider.gateway_preset ?? null,
    enabled: provider.enabled,
    base_url: provider.base_url,
    key_requirement: provider.key_requirement,
    key_action: { action: "keep" },
    ...(provider.vendor_id ? { vendor_id: provider.vendor_id } : {}),
    ...(provider.vendor_id && provider.region_id ? { region_id: provider.region_id } : {}),
    ...changes,
    expected_registry_revision: revision,
  };
}

/** 读取完整密钥，只在用户点击“显示密钥”时调用；返回值不得写入共享状态、存储或日志。 */
export function revealAiProviderKey(providerId, options) {
  return postJson(`/api/ai/providers/${encodeURIComponent(providerId)}/key/reveal`, {}, { timeoutMs: 15_000, ...options });
}

/** `unbindInUse`：用户已确认，在用它的功能一起改为未设置；不带时后端拒绝删除在用的供应商。 */
export function deleteAiProvider(providerId, expectedRegistryRevision, { unbindInUse = false, ...options } = {}) {
  return deleteJson(
    `/api/ai/providers/${encodeURIComponent(providerId)}`,
    { expected_registry_revision: expectedRegistryRevision, ...(unbindInUse ? { unbind_in_use: true } : {}) },
    { timeoutMs: 15_000, ...options },
  );
}

export function testAiProvider(body, options) {
  // 全部协议现在只发免费只读 GET，15 秒足够。options.signal 交给 postJson，与超时合并成同一次 fetch 中止。
  return postJson("/api/ai/providers/test", body, { timeoutMs: 15_000, ...options });
}

export function testAiSlotModel(slotId, payload, { timeoutMs = 35_000, signal } = {}) {
  return postJson(
    `/api/ai/slots/${encodeURIComponent(slotId)}/test`,
    payload,
    { timeoutMs, signal },
  );
}

export function refreshAiProviderModels(providerId, options) {
  return postJson(`/api/ai/providers/${encodeURIComponent(providerId)}/models/refresh`, {}, { timeoutMs: 25_000, ...options });
}

export function upsertAiProviderModel(providerId, modelId, body, options) {
  return putJson(
    `/api/ai/providers/${encodeURIComponent(providerId)}/models/${encodeURIComponent(modelId)}`,
    body,
    { timeoutMs: 15_000, ...options },
  );
}

export function deleteAiProviderModel(providerId, modelId, expectedRegistryRevision, options) {
  return deleteJson(
    `/api/ai/providers/${encodeURIComponent(providerId)}/models/${encodeURIComponent(modelId)}`,
    { expected_registry_revision: expectedRegistryRevision },
    { timeoutMs: 15_000, ...options },
  );
}

export function setAiSlotBinding(slotKind, binding, expectedRegistryRevision, options) {
  return putJson(
    `/api/ai/slots/${encodeURIComponent(slotKind)}`,
    { binding, expected_registry_revision: expectedRegistryRevision },
    { timeoutMs: 15_000, ...options },
  );
}

export function cleanupLegacySecrets({ expectedRegistryRevision }, options) {
  return postJson(
    "/api/ai/providers/cleanup-legacy",
    { expected_registry_revision: expectedRegistryRevision },
    { timeoutMs: 15_000, ...options },
  );
}

export function getModelCatalogSyncStatus(options) {
  return getJson("/api/ai/providers/model-catalog", { timeoutMs: 15_000, ...options });
}

export function setModelCatalogAutoSync(enabled, options) {
  return putJson(
    "/api/ai/providers/model-catalog/settings",
    { auto_sync_enabled: Boolean(enabled) },
    { timeoutMs: 15_000, ...options },
  );
}

export function syncModelCatalogNow(options) {
  return postJson("/api/ai/providers/model-catalog/sync", {}, { timeoutMs: 25_000, ...options });
}

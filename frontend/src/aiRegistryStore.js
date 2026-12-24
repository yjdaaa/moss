// 全局统一模型与密钥共享状态模块：
// - 缓存并去重拉取 `GET /api/ai/providers` 快照与 `GET /api/ai-providers/catalog` 目录；
// - 任意一处修改密钥、能力或槽位绑定后，调用 `applyMutationResult(res)` 即时同步全部已挂载页面；
// - 统一托管全局「模型与密钥」总管抽屉开关与定位状态。
import { useCallback, useEffect, useSyncExternalStore } from "react";
import {
  aiProviderErrorCode,
  aiProviderErrorMessage,
  fetchAiProviders,
  getModelCatalogSyncStatus,
  setModelCatalogAutoSync,
  syncModelCatalogNow,
} from "./aiProviders.js";
import { FALLBACK_AI_CATALOG, fetchAiCatalog, peekAiCatalogCache } from "./aiCatalog.js";

export const AI_REGISTRY_CHANGED_EVENT = "moss:ai-registry-changed";
export const KEY_MANAGER_DRAWER_EVENT = "moss:key-manager-drawer";

const DEFAULT_VOICE_SYNC_POLL_INTERVAL_MS = 800;
const DEFAULT_VOICE_SYNC_POLL_TIMEOUT_MS = 60_000;

let voiceSyncPollIntervalMs = DEFAULT_VOICE_SYNC_POLL_INTERVAL_MS;
let voiceSyncPollTimeoutMs = DEFAULT_VOICE_SYNC_POLL_TIMEOUT_MS;
let nowFn = () => Date.now();

function createInitialRegistryState() {
  const cached = peekAiCatalogCache();
  return {
    snapshot: null,
    catalog: cached || FALLBACK_AI_CATALOG,
    catalogLoaded: Boolean(cached),
    modelCatalogStatus: null,
    modelCatalogLoading: false,
    modelCatalogSyncing: false,
    loading: false,
    error: "",
    forbidden: false,
    voiceSync: null,
    voiceSyncTimedOut: false,
    lastUpdatedAt: 0,
  };
}

function createInitialDrawerState() {
  return {
    open: false,
    focusProviderId: "",
    openAdd: false,
    nonce: 0,
  };
}

let registryState = createInitialRegistryState();
let drawerState = createInitialDrawerState();

const registryListeners = new Set();
const drawerListeners = new Set();

let inflightRefreshPromise = null;
let inflightCatalogPromise = null;
let inflightModelCatalogStatusPromise = null;
let refreshRequestSeq = 0;
let latestAppliedRefreshSeq = 0;
let modelCatalogStatusSeq = 0;
let latestAppliedModelCatalogStatusSeq = 0;
let voiceSyncTimer = null;
let voiceSyncStartedAt = 0;
let voiceSyncTickInFlight = false;
let voiceSyncPollEpoch = 0;

function isValidModelCatalogStatus(raw) {
  if (!raw || typeof raw !== "object") return false;
  return (
    typeof raw.auto_sync_enabled === "boolean"
    && typeof raw.source === "string"
    && typeof raw.generated_at === "string"
    && typeof raw.model_count === "number"
    && Number.isFinite(raw.model_count)
    && raw.model_count >= 0
    && typeof raw.is_synced === "boolean"
  );
}

function normalizeModelCatalogStatus(raw) {
  if (!isValidModelCatalogStatus(raw)) return null;
  const normalized = {
    auto_sync_enabled: raw.auto_sync_enabled,
    source: raw.source,
    generated_at: raw.generated_at,
    model_count: raw.model_count,
    is_synced: raw.is_synced,
    has_etag: Boolean(raw.has_etag),
  };
  if (typeof raw.last_checked_at_ms === "number" && Number.isFinite(raw.last_checked_at_ms) && raw.last_checked_at_ms > 0) {
    normalized.last_checked_at_ms = raw.last_checked_at_ms;
  }
  if (typeof raw.last_synced_at_ms === "number" && Number.isFinite(raw.last_synced_at_ms) && raw.last_synced_at_ms > 0) {
    normalized.last_synced_at_ms = raw.last_synced_at_ms;
  }
  return normalized;
}

function fallbackModelCatalogStatusFromSnapshot(snap, prevStatus = null) {
  const meta = snap?.model_catalog_meta;
  if (!meta || typeof meta !== "object") return prevStatus || null;
  const source = typeof meta.source === "string" ? meta.source.trim() : "";
  const generatedAt = typeof meta.generated_at === "string" ? meta.generated_at.trim() : "";
  const hasCount = typeof meta.model_count === "number" && Number.isFinite(meta.model_count) && meta.model_count >= 0;
  if (!generatedAt && !hasCount) return prevStatus || null;
  const next = {
    auto_sync_enabled: typeof prevStatus?.auto_sync_enabled === "boolean" ? prevStatus.auto_sync_enabled : true,
    source: source || prevStatus?.source || "models.dev",
    generated_at: generatedAt || prevStatus?.generated_at || "",
    model_count: hasCount ? meta.model_count : (prevStatus?.model_count ?? 0),
    is_synced: Boolean(meta.is_synced),
    has_etag: Boolean(prevStatus?.has_etag),
  };
  if (typeof prevStatus?.last_checked_at_ms === "number" && Number.isFinite(prevStatus.last_checked_at_ms) && prevStatus.last_checked_at_ms > 0) {
    next.last_checked_at_ms = prevStatus.last_checked_at_ms;
  }
  if (typeof prevStatus?.last_synced_at_ms === "number" && Number.isFinite(prevStatus.last_synced_at_ms) && prevStatus.last_synced_at_ms > 0) {
    next.last_synced_at_ms = prevStatus.last_synced_at_ms;
  }
  return next;
}

function hasCatalogMetaChanged(prevMeta, nextMeta) {
  if (!nextMeta || typeof nextMeta !== "object") return false;
  if (!prevMeta || typeof prevMeta !== "object") return true;
  return (
    prevMeta.source !== nextMeta.source
    || prevMeta.generated_at !== nextMeta.generated_at
    || prevMeta.model_count !== nextMeta.model_count
    || Boolean(prevMeta.is_synced) !== Boolean(nextMeta.is_synced)
  );
}

function catalogStatusDiffersFromSnapshot(snap, status) {
  const snapMeta = snap?.model_catalog_meta;
  if (!snapMeta || typeof snapMeta !== "object" || !status || typeof status !== "object") {
    return false;
  }
  return (
    snapMeta.source !== status.source
    || snapMeta.generated_at !== status.generated_at
    || snapMeta.model_count !== status.model_count
    || Boolean(snapMeta.is_synced) !== Boolean(status.is_synced)
  );
}

function emitRegistryChange() {
  for (const fn of registryListeners) {
    try {
      fn();
    } catch {
      // 单个订阅方异常不影响其他挂载页面同步
    }
  }
}

function emitDrawerChange() {
  for (const fn of drawerListeners) {
    try {
      fn();
    } catch {
      // 单个订阅方异常不影响抽屉状态同步
    }
  }
}

function setRegistryState(patch) {
  registryState = { ...registryState, ...patch };
  emitRegistryChange();
}

function dispatchRegistryChangedEvent(detail = null) {
  if (typeof globalThis.dispatchEvent !== "function" || typeof CustomEvent !== "function") return;
  try {
    globalThis.dispatchEvent(new CustomEvent(AI_REGISTRY_CHANGED_EVENT, { detail }));
  } catch {
    // 非浏览器环境忽略自定义事件派发
  }
}

function stopVoiceSyncPolling() {
  voiceSyncPollEpoch += 1;
  if (voiceSyncTimer != null) {
    clearTimeout(voiceSyncTimer);
    voiceSyncTimer = null;
  }
  voiceSyncStartedAt = 0;
}

function ensureVoiceSyncPolling() {
  if (registryListeners.size === 0 || registryState.forbidden) {
    stopVoiceSyncPolling();
    return;
  }
  if (registryState.voiceSync?.applied_mode !== "pending") {
    stopVoiceSyncPolling();
    if (registryState.voiceSyncTimedOut) {
      setRegistryState({ voiceSyncTimedOut: false });
    }
    return;
  }
  if (registryState.voiceSyncTimedOut) {
    stopVoiceSyncPolling();
    return;
  }
  if (voiceSyncTimer != null || voiceSyncTickInFlight) return;
  if (!voiceSyncStartedAt) {
    voiceSyncStartedAt = nowFn();
  }
  const epoch = voiceSyncPollEpoch;
  const tick = async () => {
    voiceSyncTimer = null;
    if (
      epoch !== voiceSyncPollEpoch
      || registryListeners.size === 0
      || registryState.voiceSync?.applied_mode !== "pending"
      || registryState.voiceSyncTimedOut
    ) {
      return;
    }
    if (nowFn() - voiceSyncStartedAt >= voiceSyncPollTimeoutMs) {
      stopVoiceSyncPolling();
      setRegistryState({ voiceSyncTimedOut: true });
      return;
    }
    voiceSyncTickInFlight = true;
    try {
      await refreshAiRegistry({ silent: true, includeCatalog: false });
    } finally {
      voiceSyncTickInFlight = false;
    }
    if (
      epoch !== voiceSyncPollEpoch
      || registryListeners.size === 0
      || registryState.voiceSync?.applied_mode !== "pending"
    ) {
      if (registryListeners.size === 0 || registryState.voiceSync?.applied_mode !== "pending") {
        stopVoiceSyncPolling();
      }
      return;
    }
    if (nowFn() - voiceSyncStartedAt >= voiceSyncPollTimeoutMs) {
      stopVoiceSyncPolling();
      setRegistryState({ voiceSyncTimedOut: true });
      return;
    }
    ensureVoiceSyncPolling();
  };
  voiceSyncTimer = setTimeout(() => {
    void tick();
  }, voiceSyncPollIntervalMs);
}

async function ensureCatalogLoaded({ force = false } = {}) {
  if (registryState.catalogLoaded && !force) return registryState.catalog;
  if (inflightCatalogPromise && !force) return inflightCatalogPromise;
  const task = (async () => {
    const loaded = await fetchAiCatalog({ force });
    if (loaded) {
      setRegistryState({ catalog: loaded, catalogLoaded: true });
      return loaded;
    }
    return registryState.catalog;
  })();
  inflightCatalogPromise = task;
  try {
    return await task;
  } finally {
    if (inflightCatalogPromise === task) {
      inflightCatalogPromise = null;
    }
  }
}

/** 刷新后端统一模型与供应商快照（自动去重并发请求，并按需同步目录）。 */
export async function refreshAiRegistry({
  silent = false,
  force = false,
  forceCatalog = false,
  includeCatalog = true,
} = {}) {
  if (includeCatalog && (!registryState.catalogLoaded || forceCatalog)) {
    void ensureCatalogLoaded({ force: forceCatalog });
  }
  if (inflightRefreshPromise && !force && !forceCatalog) {
    return inflightRefreshPromise;
  }
  if (!silent) {
    setRegistryState({ loading: true, error: "" });
  }
  const seq = ++refreshRequestSeq;
  const task = (async () => {
    try {
      let res = await fetchAiProviders();
      if (seq < latestAppliedRefreshSeq) {
        return registryState.snapshot;
      }
      // 版本比页面上的还低：要么这份响应乱序晚到，要么数据库重建过。再问一次，此刻的回答就是现状
      if (res?.data?.success && res.data.result?.registry_revision < registryState.snapshot?.registry_revision) {
        res = await fetchAiProviders();
        if (seq < latestAppliedRefreshSeq) {
          return registryState.snapshot;
        }
      }
      if (!res?.ok || !res?.data?.success) {
        latestAppliedRefreshSeq = seq;
        const code = aiProviderErrorCode(res);
        const forbidden = res?.status === 403 && (code === "desktop_session_required" || code === "lan_read_only");
        setRegistryState({
          loading: false,
          forbidden,
          error: aiProviderErrorMessage(res),
        });
        return null;
      }
      latestAppliedRefreshSeq = seq;
      const snap = res.data.result || null;
      const prevSnap = registryState.snapshot;
      const nextVoiceSync = snap?.voice_sync ?? registryState.voiceSync;
      const stillPending = nextVoiceSync?.applied_mode === "pending";
      const metaChanged = hasCatalogMetaChanged(prevSnap?.model_catalog_meta, snap?.model_catalog_meta);
      const nextModelCatalogStatus = (!registryState.modelCatalogStatus || metaChanged)
        ? fallbackModelCatalogStatusFromSnapshot(snap, registryState.modelCatalogStatus)
        : registryState.modelCatalogStatus;
      setRegistryState({
        snapshot: snap,
        modelCatalogStatus: nextModelCatalogStatus,
        loading: false,
        error: "",
        forbidden: false,
        voiceSync: nextVoiceSync || null,
        voiceSyncTimedOut: stillPending ? registryState.voiceSyncTimedOut : false,
        lastUpdatedAt: nowFn(),
      });
      ensureVoiceSyncPolling();
      return snap;
    } catch (err) {
      if (seq < latestAppliedRefreshSeq) {
        return registryState.snapshot;
      }
      latestAppliedRefreshSeq = seq;
      setRegistryState({
        loading: false,
        error: err?.message || "读取服务商与模型配置失败",
      });
      return null;
    }
  })();

  inflightRefreshPromise = task;
  try {
    return await task;
  } finally {
    if (inflightRefreshPromise === task) {
      inflightRefreshPromise = null;
    }
  }
}

/**
 * 拉取当前模型能力目录同步状态（未实现或未 mock 该接口时优雅回退 `snapshot.model_catalog_meta` + 默认自动更新开启）。
 * 若检测到后端目录元数据已变化（如后台 24h 自动同步已更新），立即强制刷新 `GET /api/ai/providers` 快照以让全站配置器实时一致。
 */
export async function refreshModelCatalogStatus({ force = false } = {}) {
  if (inflightModelCatalogStatusPromise && !force) {
    return inflightModelCatalogStatusPromise;
  }
  const seq = ++modelCatalogStatusSeq;
  setRegistryState({ modelCatalogLoading: true });
  const task = (async () => {
    try {
      const res = await getModelCatalogSyncStatus();
      if (seq < latestAppliedModelCatalogStatusSeq) {
        setRegistryState({ modelCatalogLoading: false });
        return registryState.modelCatalogStatus;
      }
      if (res?.ok && res?.data?.success) {
        const normalized = normalizeModelCatalogStatus(res.data.result);
        if (normalized) {
          latestAppliedModelCatalogStatusSeq = seq;
          const snapshotDrifted = catalogStatusDiffersFromSnapshot(registryState.snapshot, normalized);
          setRegistryState({
            modelCatalogStatus: normalized,
            modelCatalogLoading: false,
          });
          if (snapshotDrifted) {
            const refreshedSnap = await refreshAiRegistry({
              silent: true,
              force: true,
              includeCatalog: false,
            });
            if (seq >= latestAppliedModelCatalogStatusSeq) {
              setRegistryState({ modelCatalogStatus: normalized });
            }
            if (refreshedSnap) {
              dispatchRegistryChangedEvent({
                registry_revision: refreshedSnap.registry_revision ?? null,
                model_catalog_outcome: "background_synced",
              });
            }
          }
          return normalized;
        }
      }
      const code = aiProviderErrorCode(res);
      if (res?.status === 403 && (code === "desktop_session_required" || code === "lan_read_only")) {
        setRegistryState({
          modelCatalogLoading: false,
          forbidden: true,
        });
        return registryState.modelCatalogStatus;
      }
      const fallback = fallbackModelCatalogStatusFromSnapshot(
        registryState.snapshot,
        registryState.modelCatalogStatus,
      );
      setRegistryState({
        modelCatalogStatus: fallback,
        modelCatalogLoading: false,
      });
      return fallback;
    } catch {
      const fallback = fallbackModelCatalogStatusFromSnapshot(
        registryState.snapshot,
        registryState.modelCatalogStatus,
      );
      setRegistryState({
        modelCatalogStatus: fallback,
        modelCatalogLoading: false,
      });
      return fallback;
    }
  })();

  inflightModelCatalogStatusPromise = task;
  try {
    return await task;
  } finally {
    if (inflightModelCatalogStatusPromise === task) {
      inflightModelCatalogStatusPromise = null;
    }
  }
}

/** 切换模型能力目录 24 小时自动更新开关，并同步更新共享状态。 */
export async function updateModelCatalogAutoSync(enabled) {
  const nextEnabled = Boolean(enabled);
  const res = await setModelCatalogAutoSync(nextEnabled);
  if (!res?.ok || !res?.data?.success) {
    return {
      ok: false,
      status: registryState.modelCatalogStatus,
      error: aiProviderErrorMessage(res),
      errorCode: aiProviderErrorCode(res),
      res,
    };
  }
  const normalized = normalizeModelCatalogStatus(res.data.result);
  const nextStatus = normalized || (
    registryState.modelCatalogStatus
      ? { ...registryState.modelCatalogStatus, auto_sync_enabled: nextEnabled }
      : fallbackModelCatalogStatusFromSnapshot(registryState.snapshot, { auto_sync_enabled: nextEnabled })
  );
  const appliedSeq = ++modelCatalogStatusSeq;
  latestAppliedModelCatalogStatusSeq = appliedSeq;
  setRegistryState({ modelCatalogStatus: nextStatus });
  return {
    ok: true,
    status: nextStatus,
    res,
  };
}

/**
 * 立即从后端拉取最新模型能力目录，成功后立刻强制刷新 `GET /api/ai/providers` 快照
 * 以让全站已挂载的 `InlineSlotConfigurator` 与总管抽屉实时拿到最新能力、出品方与日期。
 */
export async function syncModelCatalogAndRefresh() {
  setRegistryState({ modelCatalogSyncing: true });
  try {
    const res = await syncModelCatalogNow();
    if (!res?.ok || !res?.data?.success) {
      setRegistryState({ modelCatalogSyncing: false });
      return {
        ok: false,
        outcome: null,
        status: registryState.modelCatalogStatus,
        error: aiProviderErrorMessage(res),
        errorCode: aiProviderErrorCode(res),
        res,
      };
    }
    const payload = res.data.result || {};
    const outcome = typeof payload.outcome === "string" ? payload.outcome : "";
    const normalized = normalizeModelCatalogStatus(payload.status);
    let appliedSeq = null;
    if (normalized) {
      appliedSeq = ++modelCatalogStatusSeq;
      latestAppliedModelCatalogStatusSeq = appliedSeq;
      setRegistryState({ modelCatalogStatus: normalized });
    }
    const refreshedSnap = await refreshAiRegistry({
      silent: true,
      force: true,
      includeCatalog: false,
    });
    if (normalized && appliedSeq != null && appliedSeq >= latestAppliedModelCatalogStatusSeq) {
      setRegistryState({ modelCatalogStatus: normalized });
    }
    if (outcome === "updated" || refreshedSnap) {
      dispatchRegistryChangedEvent({
        registry_revision: refreshedSnap?.registry_revision ?? registryState.snapshot?.registry_revision ?? null,
        model_catalog_outcome: outcome || null,
      });
    }
    setRegistryState({ modelCatalogSyncing: false });
    return {
      ok: true,
      outcome,
      status: normalized || registryState.modelCatalogStatus,
      res,
    };
  } catch (err) {
    setRegistryState({ modelCatalogSyncing: false });
    return {
      ok: false,
      outcome: null,
      status: registryState.modelCatalogStatus,
      error: err?.message || "更新模型目录失败",
      errorCode: "",
      res: null,
    };
  }
}

function unwrapMutationPayload(res) {
  if (!res || typeof res !== "object") return null;
  if (res.data && typeof res.data === "object" && Object.prototype.hasOwnProperty.call(res.data, "result")) {
    return res.data.success ? res.data.result : null;
  }
  return res;
}

function patchSnapshotWithMutation(prevSnap, payload, slot) {
  if (!payload || typeof payload !== "object") return prevSnap;
  const base = prevSnap && typeof prevSnap === "object"
    ? {
      ...prevSnap,
      providers: Array.isArray(prevSnap.providers) ? [...prevSnap.providers] : [],
      slots: prevSnap.slots && typeof prevSnap.slots === "object" ? { ...prevSnap.slots } : {},
    }
    : {
      schema_version: 1,
      initialized: true,
      registry_revision: 0,
      lifecycle: "registry_active",
      providers: [],
      slots: {},
    };

  if (Number.isSafeInteger(payload.registry_revision) && payload.registry_revision >= 0) {
    base.registry_revision = payload.registry_revision;
    base.initialized = true;
    if (base.lifecycle === "uninitialized") {
      base.lifecycle = "registry_active";
    }
  }

  if (payload.voice_sync && typeof payload.voice_sync === "object") {
    base.voice_sync = payload.voice_sync;
  }

  const upsertProviderView = (view) => {
    if (!view || typeof view !== "object" || typeof view.id !== "string" || !view.id) return;
    const idx = base.providers.findIndex((p) => p && p.id === view.id);
    if (idx >= 0) base.providers[idx] = view;
    else base.providers.push(view);
  };

  // 槽位保存接口的 data 就是绑定本身，不带槽位名，由调用方给出
  if (slot) {
    base.slots[slot] = payload.data;
  } else if (payload.provider && typeof payload.provider === "object" && payload.provider.id) {
    upsertProviderView(payload.provider);
  } else if (payload.data && typeof payload.data === "object") {
    const d = payload.data;
    if (typeof d.id === "string" && d.id && typeof d.protocol === "string") {
      upsertProviderView(d);
    } else if (typeof d.deleted_provider_id === "string" && d.deleted_provider_id) {
      base.providers = base.providers.filter((p) => p && p.id !== d.deleted_provider_id);
    }
  }

  return base;
}

/**
 * 接收任意写入接口（新增/编辑/删除服务商、换密钥、改能力、刷新模型、绑定槽位、清理旧密钥）的返回结果，
 * 立即增量更新共享快照与 `voiceSync` 提示并通知全部已挂载页面，随后按需静默核对全量快照。
 * 绑定槽位的结果要传 `slot`。返回值是核对后的快照，核对失败为 null，不代表写入失败。
 */
export function applyAiRegistryMutationResult(res, { sync = true, slot = "" } = {}) {
  const payload = unwrapMutationPayload(res);
  if (!payload) return Promise.resolve(registryState.snapshot);

  // 两次写入的回执乱序到达时，旧回执不能盖掉新快照，直接向后端核对
  if (payload.registry_revision < registryState.snapshot?.registry_revision) {
    return refreshAiRegistry({ silent: true, force: true, includeCatalog: false });
  }
  // 写入前发出的读取全部作废，不能把刚保存的内容退回去
  latestAppliedRefreshSeq = ++refreshRequestSeq;

  const nextSnapshot = patchSnapshotWithMutation(registryState.snapshot, payload, slot);
  const nextVoiceSync = payload.voice_sync ?? nextSnapshot?.voice_sync ?? registryState.voiceSync;
  const isPending = nextVoiceSync?.applied_mode === "pending";

  setRegistryState({
    snapshot: nextSnapshot,
    loading: false,
    error: "",
    voiceSync: nextVoiceSync || null,
    voiceSyncTimedOut: false,
    lastUpdatedAt: nowFn(),
  });
  if (isPending) {
    stopVoiceSyncPolling();
    voiceSyncStartedAt = nowFn();
  }
  ensureVoiceSyncPolling();
  dispatchRegistryChangedEvent({
    registry_revision: nextSnapshot?.registry_revision ?? null,
    voice_sync: nextVoiceSync || null,
  });

  if (sync) {
    return refreshAiRegistry({ silent: true, force: true, includeCatalog: false });
  }
  return Promise.resolve(nextSnapshot);
}

/** 重试超时后的语音热同步状态轮询。 */
export function retryAiRegistryVoiceSyncPoll() {
  stopVoiceSyncPolling();
  setRegistryState({ voiceSyncTimedOut: false });
  return refreshAiRegistry({ silent: false, includeCatalog: false });
}

/** 读取当前共享账本状态快照（同步只读）。 */
export function getAiRegistryState() {
  return registryState;
}

/** 订阅全局账本状态变化（自动联动 voice_sync pending 轮询启停）。 */
export function subscribeAiRegistry(listener) {
  registryListeners.add(listener);
  ensureVoiceSyncPolling();
  return () => {
    registryListeners.delete(listener);
    if (registryListeners.size === 0) {
      stopVoiceSyncPolling();
    }
  };
}

/**
 * 全局共享统一模型与密钥状态 Hook。
 * 多处同时挂载仅发一次 `GET /api/ai/providers` 与 `GET /api/ai-providers/catalog`，任意改动全局即时同步。
 */
export function useAiRegistry({ enabled = true, autoLoad = true } = {}) {
  const state = useSyncExternalStore(
    subscribeAiRegistry,
    getAiRegistryState,
    getAiRegistryState,
  );

  useEffect(() => {
    if (!enabled || !autoLoad) return;
    if (!state.snapshot && !state.loading && !state.forbidden && !state.error) {
      void refreshAiRegistry();
    }
  }, [enabled, autoLoad, state.snapshot, state.loading, state.forbidden, state.error]);

  const refresh = useCallback(
    (opts = {}) => refreshAiRegistry(opts),
    [],
  );

  const refreshCatalogStatus = useCallback(
    (opts = {}) => refreshModelCatalogStatus(opts),
    [],
  );

  const setCatalogAutoSync = useCallback(
    (nextEnabled) => updateModelCatalogAutoSync(nextEnabled),
    [],
  );

  const syncCatalogNow = useCallback(
    () => syncModelCatalogAndRefresh(),
    [],
  );

  const applyMutationResult = useCallback(
    (res, opts = {}) => applyAiRegistryMutationResult(res, opts),
    [],
  );

  const retryVoiceSyncPoll = useCallback(
    () => retryAiRegistryVoiceSyncPoll(),
    [],
  );

  return {
    snapshot: state.snapshot,
    catalog: state.catalog,
    catalogLoaded: state.catalogLoaded,
    modelCatalogStatus: state.modelCatalogStatus,
    modelCatalogLoading: state.modelCatalogLoading,
    modelCatalogSyncing: state.modelCatalogSyncing,
    loading: state.loading,
    error: state.error,
    forbidden: state.forbidden,
    voiceSync: state.voiceSync,
    voiceSyncTimedOut: state.voiceSyncTimedOut,
    refresh,
    refreshModelCatalogStatus: refreshCatalogStatus,
    updateModelCatalogAutoSync: setCatalogAutoSync,
    syncModelCatalogAndRefresh: syncCatalogNow,
    applyMutationResult,
    retryVoiceSyncPoll,
  };
}

// ── 全局「模型与密钥」总管抽屉控制 ──────────────────────────────────────────

export function openKeyManagerDrawer({ focusProviderId = "", openAdd = false } = {}) {
  drawerState = {
    open: true,
    focusProviderId: typeof focusProviderId === "string" ? focusProviderId.trim() : "",
    openAdd: Boolean(openAdd),
    nonce: drawerState.nonce + 1,
  };
  emitDrawerChange();
  if (typeof globalThis.dispatchEvent === "function" && typeof CustomEvent === "function") {
    try {
      globalThis.dispatchEvent(new CustomEvent(KEY_MANAGER_DRAWER_EVENT, { detail: drawerState }));
    } catch {
      // 非浏览器环境忽略
    }
  }
}

export function closeKeyManagerDrawer() {
  if (!drawerState.open && !drawerState.openAdd && !drawerState.focusProviderId) return;
  drawerState = {
    ...drawerState,
    open: false,
    openAdd: false,
    focusProviderId: "",
  };
  emitDrawerChange();
}

export function getKeyManagerDrawerState() {
  return drawerState;
}

function subscribeDrawer(listener) {
  drawerListeners.add(listener);
  return () => {
    drawerListeners.delete(listener);
  };
}

/** 订阅并控制全局「模型与密钥」总管抽屉开关与聚焦项。 */
export function useKeyManagerDrawerState() {
  const state = useSyncExternalStore(
    subscribeDrawer,
    getKeyManagerDrawerState,
    getKeyManagerDrawerState,
  );
  return {
    ...state,
    openDrawer: openKeyManagerDrawer,
    closeDrawer: closeKeyManagerDrawer,
  };
}

/** 仅用于单元测试重置模块级状态与定时器（可注入时钟与轮询间隔，默认还原生产值 800ms / 60_000ms）。 */
export function resetAiRegistryStoreForTests({
  pollIntervalMs = DEFAULT_VOICE_SYNC_POLL_INTERVAL_MS,
  pollTimeoutMs = DEFAULT_VOICE_SYNC_POLL_TIMEOUT_MS,
  now = () => Date.now(),
} = {}) {
  stopVoiceSyncPolling();
  voiceSyncTickInFlight = false;
  voiceSyncPollIntervalMs = pollIntervalMs;
  voiceSyncPollTimeoutMs = pollTimeoutMs;
  nowFn = now;
  inflightRefreshPromise = null;
  inflightCatalogPromise = null;
  inflightModelCatalogStatusPromise = null;
  refreshRequestSeq = 0;
  latestAppliedRefreshSeq = 0;
  modelCatalogStatusSeq = 0;
  latestAppliedModelCatalogStatusSeq = 0;
  registryState = createInitialRegistryState();
  drawerState = createInitialDrawerState();
  emitRegistryChange();
  emitDrawerChange();
}

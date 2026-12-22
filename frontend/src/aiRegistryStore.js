// 全局统一模型与密钥共享状态模块：
// - 缓存并去重拉取 `GET /api/ai/providers` 快照与 `GET /api/ai-providers/catalog` 目录；
// - 任意一处修改密钥、能力或槽位绑定后，调用 `applyMutationResult(res)` 即时同步全部已挂载页面；
// - 统一托管全局「模型与密钥」总管抽屉开关与定位状态。
import { useCallback, useEffect, useSyncExternalStore } from "react";
import { aiProviderErrorCode, aiProviderErrorMessage, fetchAiProviders } from "./aiProviders.js";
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
let voiceSyncTimer = null;
let voiceSyncStartedAt = 0;
let voiceSyncTickInFlight = false;
let voiceSyncPollEpoch = 0;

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
export async function refreshAiRegistry({ silent = false, forceCatalog = false, includeCatalog = true } = {}) {
  if (includeCatalog && (!registryState.catalogLoaded || forceCatalog)) {
    void ensureCatalogLoaded({ force: forceCatalog });
  }
  if (inflightRefreshPromise && !forceCatalog) {
    return inflightRefreshPromise;
  }
  if (!silent) {
    setRegistryState({ loading: true, error: "" });
  }
  const task = (async () => {
    try {
      const res = await fetchAiProviders();
      if (!res?.ok || !res?.data?.success) {
        const code = aiProviderErrorCode(res);
        const forbidden = res?.status === 403 && (code === "desktop_session_required" || code === "lan_read_only");
        setRegistryState({
          loading: false,
          forbidden,
          error: aiProviderErrorMessage(res),
        });
        return null;
      }
      const snap = res.data.result || null;
      const nextVoiceSync = snap?.voice_sync ?? registryState.voiceSync;
      const stillPending = nextVoiceSync?.applied_mode === "pending";
      setRegistryState({
        snapshot: snap,
        loading: false,
        error: "",
        forbidden: false,
        voiceSync: nextVoiceSync || null,
        voiceSyncTimedOut: stillPending ? registryState.voiceSyncTimedOut : false,
        lastUpdatedAt: Date.now(),
      });
      ensureVoiceSyncPolling();
      return snap;
    } catch (err) {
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

function unwrapMutationPayload(res) {
  if (!res || typeof res !== "object") return null;
  if (res.data && typeof res.data === "object" && Object.prototype.hasOwnProperty.call(res.data, "result")) {
    return res.data.success ? res.data.result : null;
  }
  return res;
}

function patchSnapshotWithMutation(prevSnap, payload) {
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

  if (payload.provider && typeof payload.provider === "object" && payload.provider.id) {
    upsertProviderView(payload.provider);
  } else if (payload.data && typeof payload.data === "object") {
    const d = payload.data;
    if (typeof d.id === "string" && d.id && typeof d.protocol === "string") {
      upsertProviderView(d);
    } else if (typeof d.deleted_provider_id === "string" && d.deleted_provider_id) {
      base.providers = base.providers.filter((p) => p && p.id !== d.deleted_provider_id);
    } else if (typeof d.slot === "string" && d.slot && d.binding && typeof d.binding === "object") {
      base.slots[d.slot] = d.binding;
    }
  }

  return base;
}

/**
 * 接收任意写入接口（新增/编辑/删除服务商、换密钥、改能力、刷新模型、绑定槽位、清理旧密钥）的返回结果，
 * 立即增量更新共享快照与 `voiceSync` 提示并通知全部已挂载页面，随后按需静默核对全量快照。
 */
export function applyAiRegistryMutationResult(res, { sync = true } = {}) {
  const payload = unwrapMutationPayload(res);
  if (!payload) return Promise.resolve(registryState.snapshot);

  const nextSnapshot = patchSnapshotWithMutation(registryState.snapshot, payload);
  const nextVoiceSync = payload.voice_sync ?? nextSnapshot?.voice_sync ?? registryState.voiceSync;
  const isPending = nextVoiceSync?.applied_mode === "pending";

  setRegistryState({
    snapshot: nextSnapshot,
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
    return refreshAiRegistry({ silent: true, includeCatalog: false });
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
    loading: state.loading,
    error: state.error,
    forbidden: state.forbidden,
    voiceSync: state.voiceSync,
    voiceSyncTimedOut: state.voiceSyncTimedOut,
    refresh,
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
  registryState = createInitialRegistryState();
  drawerState = createInitialDrawerState();
  emitRegistryChange();
  emitDrawerChange();
}

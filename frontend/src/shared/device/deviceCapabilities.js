import {
  MACHINE_FEATURES_EVENT,
  MACHINE_FEATURES_KEY,
  connectedTargetMismatch,
  connectionTargetKey,
  defaultStorage,
  isStorageLike,
  nextUpdatedAt,
  pruneTargetMap,
} from "./deviceTargetKey.js";
import { resolveStorageAndTarget } from "./deviceConnectionStorage.js";
import { syncHardwareWorkspaceLimits } from "./deviceWorkspaceLimits.js";

/**
 * 归一化后端 `/api/connection/check` 返回的气泵三态能力（r95 / S2）：
 * - `{ state: "present", command: "M8" | "M7" }`
 * - `{ state: "absent", command: null }`
 * - `{ state: "unknown", command: null }`
 */
export function normalizeAirAssistCapability(raw) {
  const state = typeof raw?.state === "string" ? raw.state.trim().toLowerCase() : "";
  if (state === "present") {
    const command = typeof raw?.command === "string" ? raw.command.trim().toUpperCase() : "";
    if (command === "M7" || command === "M8") {
      return { state: "present", command };
    }
  }
  if (state === "absent") {
    return { state: "absent", command: null };
  }
  return { state: "unknown", command: null };
}

function normalizeStoredFeatures(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const out = {};
  if (Array.isArray(raw.axes)) {
    out.axes = raw.axes.map((a) => String(a || "").trim().toLowerCase()).filter(Boolean);
  }
  if (typeof raw.has_air_assist === "boolean") out.has_air_assist = raw.has_air_assist;
  if (raw.air_assist && typeof raw.air_assist === "object") {
    out.air_assist = normalizeAirAssistCapability(raw.air_assist);
  }
  if (typeof raw.has_door === "boolean") out.has_door = raw.has_door;
  if (typeof raw.has_estop_or_fault_pin === "boolean") out.has_estop_or_fault_pin = raw.has_estop_or_fault_pin;
  if (typeof raw.speed_map === "string" && raw.speed_map.trim()) out.speed_map = raw.speed_map.trim();
  return Object.keys(out).length ? out : null;
}

export function readMachineFeaturesStore(storage = defaultStorage()) {
  try {
    const raw = storage?.getItem?.(MACHINE_FEATURES_KEY);
    if (!raw) return { targets: {} };
    const parsed = JSON.parse(raw);
    if (!parsed?.targets || typeof parsed.targets !== "object" || Array.isArray(parsed.targets)) {
      return { targets: {} };
    }
    const normalized = {};
    for (const [k, entry] of Object.entries(parsed.targets)) {
      const key = String(k || "").trim();
      const features = normalizeStoredFeatures(entry?.features ?? entry);
      if (key && features) {
        normalized[key] = {
          features,
          updated_at: Number.isFinite(Number(entry?.updated_at)) ? Number(entry.updated_at) : 0,
        };
      }
    }
    return { targets: pruneTargetMap(normalized) };
  } catch (_error) {
    return { targets: {} };
  }
}

export function resolveMachineFeaturesForTarget(storeOrStorage, target) {
  const key = connectionTargetKey(target);
  if (!key) return null;
  const store = isStorageLike(storeOrStorage)
    ? readMachineFeaturesStore(storeOrStorage)
    : storeOrStorage?.targets && typeof storeOrStorage.targets === "object"
      ? storeOrStorage
      : { targets: {} };
  return store.targets[key]?.features || null;
}

/**
 * 读取当前连接目标已知的固件气泵三态能力：
 * 只有当 `liveStatus` 已连接、通道与 `form` 一致且带有明确实时气泵数据时才优先取实时值；
 * 刷新页面恢复连接状态或跨通道查看时，回退读取 `form` 自身在 `moss.machineFeatures.v1` 中的握手缓存，
 * 都没有则为 `unknown`（绝不猜测、绝不串用另一通道）。
 */
export function resolveAirAssistCapability(form, liveStatus = null, storage = undefined) {
  if (liveStatus?.connected && !connectedTargetMismatch(liveStatus, form)) {
    const rawLive =
      liveStatus.airAssist
      ?? liveStatus.capabilities?.air_assist
      ?? liveStatus.features?.air_assist;
    if (rawLive && typeof rawLive === "object") {
      return normalizeAirAssistCapability(rawLive);
    }
  }
  const resolvedStorage = storage === undefined ? defaultStorage() : storage;
  const cached = resolveMachineFeaturesForTarget(resolvedStorage, form);
  if (cached?.air_assist) {
    return normalizeAirAssistCapability(cached.air_assist);
  }
  return { state: "unknown", command: null };
}

export function syncHardwareMachineFeatures(features, target = undefined, storage = undefined) {
  const { resolvedStorage, targetKey } = resolveStorageAndTarget(target, storage);
  if (!targetKey) return null;
  const store = readMachineFeaturesStore(resolvedStorage);
  const nextTargets = { ...store.targets };
  const clean = normalizeStoredFeatures(features);
  if (clean) {
    nextTargets[targetKey] = {
      features: clean,
      updated_at: nextUpdatedAt(store.targets),
    };
  } else {
    delete nextTargets[targetKey];
  }
  const saved = { targets: pruneTargetMap(nextTargets) };
  try {
    resolvedStorage?.setItem?.(MACHINE_FEATURES_KEY, JSON.stringify(saved));
  } catch (_error) {
    // ignore
  }
  try {
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent(MACHINE_FEATURES_EVENT, { detail: saved }));
    }
  } catch (_error) {
    // ignore
  }
  return clean;
}

/**
 * 消费 `/api/system/info` 透出的 `verified_connection_capabilities`（C1-2）：
 * 增量合并该目标的气泵三态到 `moss.machineFeatures.v1`（保留既有 `axes` / `speed_map` 等特征），
 * 并按固件行程刷新 `moss.workspaceLimits.v1`，供浏览器刷新与忙碌补握手完成后即时恢复真实能力。
 */
export function syncVerifiedCapabilitiesFromSystemInfo(verifiedCaps, storage = undefined) {
  const empty = { targetKey: "", airAssist: null, machineLimits: null, updated: false };
  if (!verifiedCaps || typeof verifiedCaps !== "object") return empty;
  const targetKey = connectionTargetKey(verifiedCaps.target_key);
  if (!targetKey) return empty;
  const resolvedStorage = storage === undefined ? defaultStorage() : storage;
  let updated = false;
  let airAssist = null;
  if (verifiedCaps.air_assist && typeof verifiedCaps.air_assist === "object") {
    airAssist = normalizeAirAssistCapability(verifiedCaps.air_assist);
    const existing = resolveMachineFeaturesForTarget(resolvedStorage, targetKey) || {};
    const prevAir = existing.air_assist ? normalizeAirAssistCapability(existing.air_assist) : null;
    if (!prevAir || prevAir.state !== airAssist.state || prevAir.command !== airAssist.command) {
      syncHardwareMachineFeatures(
        {
          ...existing,
          air_assist: airAssist,
          has_air_assist: airAssist.state === "present",
        },
        targetKey,
        storage,
      );
      updated = true;
    }
  }
  let machineLimits = null;
  if (verifiedCaps.machine_limits && typeof verifiedCaps.machine_limits === "object") {
    machineLimits = verifiedCaps.machine_limits;
    syncHardwareWorkspaceLimits(machineLimits, targetKey, storage);
    updated = true;
  }
  return { targetKey, airAssist, machineLimits, updated };
}

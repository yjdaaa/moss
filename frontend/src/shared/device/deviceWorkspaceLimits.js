import {
  DEFAULT_XY_TRAVEL_MM,
  DEFAULT_Z_TRAVEL_MM,
  MACHINE_MOTION_EVENT,
  MACHINE_MOTION_KEY,
  MAX_XY_TRAVEL_MM,
  MAX_Z_TRAVEL_MM,
  WORKSPACE_LIMITS_EVENT,
  WORKSPACE_LIMITS_KEY,
  connectionTargetKey,
  defaultStorage,
  formatDeviceIdentity,
  formatTargetAddressFromKey,
  isSameDeviceIdentity,
  isStorageLike,
  nextUpdatedAt,
  normalizeDeviceIdentity,
  normalizeTargetKey,
  pruneTargetMap,
} from "./deviceTargetKey.js";
import { resolveStorageAndTarget } from "./deviceConnectionStorage.js";

let backendWorkspaceManualReader = null;

/** 供 machineProfileSync.js 注入后端权威手填行程读取器（避免循环依赖）。 */
export function registerBackendWorkspaceManualReader(reader) {
  backendWorkspaceManualReader = typeof reader === "function" ? reader : null;
}

function validAxisValue(val, min, max) {
  const num = Number(val);
  if (val === null || val === undefined || val === "" || !Number.isFinite(num) || num <= 0) {
    return undefined;
  }
  return Math.min(max, Math.max(min, num));
}

function normalizeAxisTriple(raw) {
  if (!raw || typeof raw !== "object") return {};
  const out = {};
  const x = validAxisValue(raw.x ?? raw.x_travel_mm, 20, MAX_XY_TRAVEL_MM);
  const y = validAxisValue(raw.y ?? raw.y_travel_mm, 20, MAX_XY_TRAVEL_MM);
  const z = validAxisValue(raw.z ?? raw.z_travel_mm, 5, MAX_Z_TRAVEL_MM);
  if (x !== undefined) out.x = x;
  if (y !== undefined) out.y = y;
  if (z !== undefined) out.z = z;
  return out;
}

function normalizeSafetyMeta(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const out = {};
  if (raw.probed === true) out.probed = true;
  if (typeof raw.soft_limits_enabled === "boolean" || raw.soft_limits_enabled === null) {
    out.soft_limits_enabled = raw.soft_limits_enabled;
  }
  if (typeof raw.homing_enabled === "boolean" || raw.homing_enabled === null) {
    out.homing_enabled = raw.homing_enabled;
  }
  return Object.keys(out).length ? out : null;
}

/** 将后端 `laser_machine_profiles` 里的手填运动参数叠加到本地固件运动参数缓存上（C1-7 供广播与读取共用）。 */
export function overlayBackendManualMotion(localStore, backendProfiles) {
  const localTargets = localStore?.targets && typeof localStore.targets === "object" ? localStore.targets : {};
  const profTargets = backendProfiles?.targets && typeof backendProfiles.targets === "object" ? backendProfiles.targets : {};
  const allKeys = new Set([...Object.keys(localTargets), ...Object.keys(profTargets)]);
  const merged = {};
  for (const key of allKeys) {
    const local = localTargets[key];
    const prof = profTargets[key];
    const motion = {
      ...(local?.motion && typeof local.motion === "object" ? local.motion : {}),
      ...(prof?.manual_motion && typeof prof.manual_motion === "object" ? prof.manual_motion : {}),
    };
    if (!Object.keys(motion).length) continue;
    merged[key] = {
      motion,
      updated_at: Math.max(Number(local?.updated_at) || 0, Number(prof?.updated_at) || 0),
    };
  }
  return { targets: merged };
}

function clearMachineMotionForTargetKey(targetKey, storage, { isDefaultStorage = false } = {}) {
  const canonicalKey = normalizeTargetKey(targetKey);
  if (!canonicalKey) return;
  try {
    const raw = storage?.getItem?.(MACHINE_MOTION_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw);
    if (!parsed?.targets || typeof parsed.targets !== "object" || Array.isArray(parsed.targets)) return;
    let removed = false;
    const nextTargets = {};
    for (const [k, v] of Object.entries(parsed.targets)) {
      if (normalizeTargetKey(k) === canonicalKey) {
        removed = true;
        continue;
      }
      nextTargets[k] = v;
    }
    if (!removed) return;
    const nextStore = { targets: nextTargets };
    storage?.setItem?.(MACHINE_MOTION_KEY, JSON.stringify(nextStore));
    let broadcast = nextStore;
    if (isDefaultStorage && backendWorkspaceManualReader) {
      const backendProfiles = backendWorkspaceManualReader();
      if (backendProfiles) {
        broadcast = overlayBackendManualMotion(nextStore, backendProfiles);
      }
    }
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent(MACHINE_MOTION_EVENT, { detail: broadcast }));
    }
  } catch (_error) {
    // ignore storage errors
  }
}

function defaultWorkspaceLimits(targetKey = "") {
  return {
    x_travel_mm: DEFAULT_XY_TRAVEL_MM,
    y_travel_mm: DEFAULT_XY_TRAVEL_MM,
    z_travel_mm: DEFAULT_Z_TRAVEL_MM,
    sources: { x: "default", y: "default", z: "default" },
    hardware: { x: null, y: null, z: null },
    manual_values: { x: null, y: null, z: null },
    identity: null,
    safety: null,
    identity_changed_notice: "",
    has_manual: false,
    has_hardware: false,
    from_hardware: false,
    manual: false,
    target_key: targetKey,
  };
}

function parseWorkspaceLimitsStoreObject(parsed, { includeManual = false } = {}) {
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { targets: {} };
  }
  if (parsed.targets && typeof parsed.targets === "object" && !Array.isArray(parsed.targets)) {
    const rawEntries = [];
    for (const [rawKey, item] of Object.entries(parsed.targets)) {
      const key = normalizeTargetKey(rawKey);
      if (!key || !item || typeof item !== "object") continue;
      const hardware = normalizeAxisTriple(item.hardware);
      const manual = includeManual ? normalizeAxisTriple(item.manual) : {};
      const identity = normalizeDeviceIdentity(item.identity);
      const safety = normalizeSafetyMeta(item.safety);
      if (!Object.keys(hardware).length && !Object.keys(manual).length && !identity && !safety) continue;
      const updatedAt = Number.isFinite(Number(item.updated_at)) ? Number(item.updated_at) : 0;
      const entry = includeManual
        ? { hardware, manual, updated_at: updatedAt }
        : { hardware, updated_at: updatedAt };
      if (identity) entry.identity = identity;
      if (safety) entry.safety = safety;
      rawEntries.push({
        rawKey: String(rawKey || "").trim(),
        key,
        isCanonical: String(rawKey || "").trim() === key,
        entry,
      });
    }
    rawEntries.sort((a, b) =>
      (a.entry.updated_at - b.entry.updated_at)
      || (Number(a.isCanonical) - Number(b.isCanonical))
      || a.rawKey.localeCompare(b.rawKey),
    );
    const normalized = {};
    for (const { key, entry } of rawEntries) {
      const prev = normalized[key];
      if (!prev) {
        normalized[key] = entry;
      } else {
        const merged = {
          hardware: { ...prev.hardware, ...entry.hardware },
          ...(includeManual ? { manual: { ...prev.manual, ...entry.manual } } : {}),
          updated_at: Math.max(prev.updated_at || 0, entry.updated_at || 0),
        };
        if (entry.identity || prev.identity) merged.identity = entry.identity || prev.identity;
        if (entry.safety || prev.safety) merged.safety = entry.safety || prev.safety;
        normalized[key] = merged;
      }
    }
    return { targets: pruneTargetMap(normalized) };
  }
  // 兼容旧格式单条硬件握手缓存：有 target_key 且来自固件时迁移到 hardware 槽位；旧手填记录由 r78 一次性迁移到后端
  const legacyKey = normalizeTargetKey(typeof parsed.target_key === "string" ? parsed.target_key : "");
  if (!legacyKey) {
    return { targets: {} };
  }
  const axes = normalizeAxisTriple(parsed);
  if (!Object.keys(axes).length) {
    return { targets: {} };
  }
  if (includeManual && parsed.manual) {
    return { targets: { [legacyKey]: { hardware: {}, manual: axes, updated_at: 1 } } };
  }
  if (parsed.from_hardware) {
    return {
      targets: {
        [legacyKey]: includeManual
          ? { hardware: axes, manual: {}, updated_at: 1 }
          : { hardware: axes, updated_at: 1 },
      },
    };
  }
  return { targets: {} };
}

/** 直接读取本机 localStorage 里的原始工作区硬件握手缓存（仅 hardware / identity / safety，不含手填值与后端合并）。 */
export function readRawLocalWorkspaceLimitsStore(storage = defaultStorage()) {
  try {
    const raw = storage?.getItem?.(WORKSPACE_LIMITS_KEY);
    if (!raw) return { targets: {} };
    return parseWorkspaceLimitsStoreObject(JSON.parse(raw), { includeManual: false });
  } catch (_error) {
    return { targets: {} };
  }
}

/** 将后端 `laser_machine_profiles` 里的手填行程叠加到本地硬件握手缓存上（manual 槽位严格以后端为准）。 */
export function overlayBackendManualTravel(localStore, backendProfiles) {
  const localTargets = localStore?.targets && typeof localStore.targets === "object" ? localStore.targets : {};
  const profTargets = backendProfiles?.targets && typeof backendProfiles.targets === "object" ? backendProfiles.targets : {};
  const allKeys = new Set([...Object.keys(localTargets), ...Object.keys(profTargets)]);
  const merged = {};
  for (const key of allKeys) {
    const local = localTargets[key];
    const prof = profTargets[key];
    const hardware = local?.hardware && typeof local.hardware === "object" ? { ...local.hardware } : {};
    const manual = {};
    if (prof?.manual_travel) {
      if (prof.manual_travel.x_travel_mm !== undefined) manual.x = prof.manual_travel.x_travel_mm;
      if (prof.manual_travel.y_travel_mm !== undefined) manual.y = prof.manual_travel.y_travel_mm;
      if (prof.manual_travel.z_travel_mm !== undefined) manual.z = prof.manual_travel.z_travel_mm;
    }
    const identity = local?.identity || null;
    const safety = local?.safety || null;
    if (!Object.keys(hardware).length && !Object.keys(manual).length && !identity && !safety) continue;
    const entry = {
      hardware,
      manual,
      updated_at: Math.max(Number(local?.updated_at) || 0, Number(prof?.updated_at) || 0),
    };
    if (identity) entry.identity = identity;
    if (safety) entry.safety = safety;
    merged[key] = entry;
  }
  return { targets: pruneTargetMap(merged) };
}

/** 读取按 `target_key` 分桶保存的机器行程映射（最多保留 16 个目标；localStorage 仅存硬件握手缓存，manual 严格以后端为准）。 */
export function readWorkspaceLimitsStore(storage = undefined) {
  const isDefault = storage === undefined;
  const resolved = isDefault ? defaultStorage() : storage;
  const localStore = readRawLocalWorkspaceLimitsStore(resolved);
  if (isDefault && backendWorkspaceManualReader) {
    const backendProfiles = backendWorkspaceManualReader();
    if (backendProfiles) {
      return overlayBackendManualTravel(localStore, backendProfiles);
    }
  }
  return localStore;
}

function persistWorkspaceLimitsStore(
  store,
  storage,
  { isDefaultStorage = false, skipBackendOverlay = false, dropLegacyManualFor = "" } = {},
) {
  const clean = parseWorkspaceLimitsStoreObject(store, { includeManual: false });
  // 写入前保留 localStorage 中尚未完成 r78 迁移的旧 manual 条目（含旧单条格式）；
  // 同址换机（dropLegacyManualFor === key）时必须丢弃该目标的旧手填值，防止新机器迁移继承旧机器行程。
  // 对外读取与事件广播仍严格不含本地 manual，旧 manual 仅由 stripMigratedLegacyLocalStorage 在迁移成功后清除。
  const toPersist = { targets: { ...clean.targets } };
  try {
    const rawExisting = storage?.getItem?.(WORKSPACE_LIMITS_KEY);
    if (rawExisting) {
      const existingParsed = parseWorkspaceLimitsStoreObject(JSON.parse(rawExisting), { includeManual: true });
      for (const [key, entry] of Object.entries(existingParsed.targets || {})) {
        if (dropLegacyManualFor && key === dropLegacyManualFor) continue;
        if (!entry?.manual || !Object.keys(entry.manual).length) continue;
        const nextEntry = toPersist.targets[key];
        toPersist.targets[key] = nextEntry
          ? { ...nextEntry, manual: { ...entry.manual } }
          : { hardware: {}, manual: { ...entry.manual }, updated_at: Number(entry.updated_at) || 0 };
      }
    }
  } catch (_error) {
    // 原始缓存损坏时直接按干净硬件快照覆写
  }
  try {
    storage?.setItem?.(WORKSPACE_LIMITS_KEY, JSON.stringify(toPersist));
  } catch (_error) {
    // 存储受限时仅在当前会话广播
  }
  let broadcast = clean;
  if (isDefaultStorage && !skipBackendOverlay && backendWorkspaceManualReader) {
    const backendProfiles = backendWorkspaceManualReader();
    if (backendProfiles) {
      broadcast = overlayBackendManualTravel(clean, backendProfiles);
    }
  }
  try {
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent(WORKSPACE_LIMITS_EVENT, { detail: broadcast }));
    }
  } catch (_error) {
    // 非浏览器环境忽略事件广播
  }
  return broadcast;
}

/**
 * 按当前连接目标解析有效机器行程：同一目标逐轴按“手填 → 固件 → 默认（100/100/20 mm）”取值，
 * 并返回每轴来源（`manual` / `hardware` / `default`）与原始固件/手填槽位供界面展示。
 */
export function resolveWorkspaceLimitsForTarget(storeOrLimits, target) {
  const expectedKey = connectionTargetKey(target);
  if (!expectedKey) {
    return defaultWorkspaceLimits("");
  }
  const store = isStorageLike(storeOrLimits)
    ? readWorkspaceLimitsStore(storeOrLimits)
    : parseWorkspaceLimitsStoreObject(storeOrLimits, { includeManual: true });
  const entry = store.targets[expectedKey];
  if (!entry) {
    return defaultWorkspaceLimits(expectedKey);
  }
  const hw = entry.hardware || {};
  const man = entry.manual || {};
  const pickAxis = (axis, fallback) => {
    if (man[axis] !== undefined) return { value: man[axis], source: "manual" };
    if (hw[axis] !== undefined) return { value: hw[axis], source: "hardware" };
    return { value: fallback, source: "default" };
  };
  const rx = pickAxis("x", DEFAULT_XY_TRAVEL_MM);
  const ry = pickAxis("y", DEFAULT_XY_TRAVEL_MM);
  const rz = pickAxis("z", DEFAULT_Z_TRAVEL_MM);
  const sources = { x: rx.source, y: ry.source, z: rz.source };
  const hasManual = sources.x === "manual" || sources.y === "manual" || sources.z === "manual";
  const hasHardware = hw.x !== undefined || hw.y !== undefined || hw.z !== undefined;
  return {
    x_travel_mm: rx.value,
    y_travel_mm: ry.value,
    z_travel_mm: rz.value,
    sources,
    hardware: { x: hw.x ?? null, y: hw.y ?? null, z: hw.z ?? null },
    manual_values: { x: man.x ?? null, y: man.y ?? null, z: man.z ?? null },
    identity: normalizeDeviceIdentity(entry.identity),
    safety: normalizeSafetyMeta(entry.safety),
    identity_changed_notice: "",
    has_manual: hasManual,
    has_hardware: hasHardware,
    from_hardware: sources.x === "hardware" || sources.y === "hardware" || sources.z === "hardware",
    manual: hasManual,
    target_key: expectedKey,
  };
}

/**
 * 硬件握手成功后同步当前连接目标的固件行程、身份与软限位/回零状态：
 * - 同一目标的 `identity` 与此前记录两边都有值且不一致时，判定同地址换了机器：清空旧固件值与运动参数，跳过后端旧手填叠加，并返回提示文案；
 * - 未换机时只向 `localStorage` 写入该目标的硬件握手缓存（`hardware` / `identity` / `safety`），绝不写手填值，默认存储下叠加后端权威 `manual` 返回与广播；
 * - 握手未报行程或某轴未报时，清空该轴 `hardware`，无后端手填值时自动回退默认 100/20 mm。
 */
export function syncHardwareWorkspaceLimits(
  machineLimits,
  target = undefined,
  storage = undefined,
  handshakeMeta = undefined,
) {
  const { resolvedStorage, targetKey, isDefaultStorage } = resolveStorageAndTarget(target, storage);
  if (!targetKey) {
    return defaultWorkspaceLimits("");
  }
  // 握手只写 localStorage 的 hardware / identity / safety 槽位，不读写 localStorage 的手填值
  const store = readRawLocalWorkspaceLimitsStore(resolvedStorage);
  const prev = store.targets[targetKey] || { hardware: {}, updated_at: 0 };
  const metaSource = handshakeMeta && typeof handshakeMeta === "object" ? handshakeMeta : null;

  const incomingIdentity = normalizeDeviceIdentity(metaSource?.identity ?? machineLimits?.identity);
  const prevIdentity = normalizeDeviceIdentity(prev.identity);
  const backendSwapped = metaSource?.machineSwapped === true;
  const backendSwapNotice = typeof metaSource?.machineSwapNotice === "string" ? metaSource.machineSwapNotice.trim() : "";
  const localSwapped = Boolean(prevIdentity && incomingIdentity && !isSameDeviceIdentity(prevIdentity, incomingIdentity));
  const machineSwapped = backendSwapped || localSwapped;
  let identityChangedNotice = "";
  if (machineSwapped) {
    clearMachineMotionForTargetKey(targetKey, resolvedStorage, { isDefaultStorage });
    if (backendSwapNotice) {
      identityChangedNotice = backendSwapNotice;
    } else if (prevIdentity && incomingIdentity) {
      const addr = formatTargetAddressFromKey(targetKey);
      identityChangedNotice = `检测到 ${addr} 上的机器已更换（原 ${formatDeviceIdentity(prevIdentity)} → 新 ${formatDeviceIdentity(incomingIdentity)}），已重置行程与运动参数`;
    } else {
      identityChangedNotice = "检测到同地址换了机器，已清旧档案";
    }
  }

  const nextHardware = {};
  const x = validAxisValue(machineLimits?.x_travel_mm, 20, MAX_XY_TRAVEL_MM);
  const y = validAxisValue(machineLimits?.y_travel_mm, 20, MAX_XY_TRAVEL_MM);
  const z = validAxisValue(machineLimits?.z_travel_mm, 5, MAX_Z_TRAVEL_MM);
  if (x !== undefined) nextHardware.x = x;
  if (y !== undefined) nextHardware.y = y;
  if (z !== undefined) nextHardware.z = z;

  const rawSoft = metaSource?.softLimitsEnabled !== undefined
    ? metaSource.softLimitsEnabled
    : metaSource?.soft_limits_enabled !== undefined
      ? metaSource.soft_limits_enabled
      : machineLimits?.soft_limits_enabled;
  const rawHoming = metaSource?.homingEnabled !== undefined
    ? metaSource.homingEnabled
    : metaSource?.homing_enabled !== undefined
      ? metaSource.homing_enabled
      : machineLimits?.homing_enabled;
  const hasSafetySignal = Boolean(metaSource) || typeof rawSoft === "boolean" || typeof rawHoming === "boolean";
  const nextSafety = hasSafetySignal
    ? {
        probed: true,
        soft_limits_enabled: typeof rawSoft === "boolean" ? rawSoft : null,
        homing_enabled: typeof rawHoming === "boolean" ? rawHoming : null,
      }
    : (machineSwapped ? null : normalizeSafetyMeta(prev.safety));
  const nextIdentity = incomingIdentity || (machineSwapped ? null : prevIdentity);

  const nextTargets = { ...store.targets };
  if (!Object.keys(nextHardware).length && !nextIdentity && !nextSafety) {
    delete nextTargets[targetKey];
  } else {
    const entry = {
      hardware: nextHardware,
      updated_at: nextUpdatedAt(store.targets),
    };
    if (nextIdentity) entry.identity = nextIdentity;
    if (nextSafety) entry.safety = nextSafety;
    nextTargets[targetKey] = entry;
  }
  const savedStore = persistWorkspaceLimitsStore(
    { targets: nextTargets },
    resolvedStorage,
    {
      isDefaultStorage,
      skipBackendOverlay: machineSwapped,
      dropLegacyManualFor: machineSwapped ? targetKey : "",
    },
  );
  const resolved = resolveWorkspaceLimitsForTarget(savedStore, targetKey);
  return {
    ...resolved,
    identity_changed_notice: identityChangedNotice,
  };
}

/**
 * r66（I1）：当前连接目标已完成过握手，且固件未完整报告 X/Y 行程、软限位确认未开启或状态未知时，
 * 返回发送确认框要展示的风险提示（不阻断发送）；其余情况返回空串。
 */
export function resolveSoftLimitSendWarning(
  target = undefined,
  storage = undefined,
  liveStatus = null,
) {
  const { resolvedStorage, targetKey } = resolveStorageAndTarget(target, storage);
  if (!targetKey) return "";
  const entry = readRawLocalWorkspaceLimitsStore(resolvedStorage).targets[targetKey];
  const safety = entry?.safety ?? null;
  const probed = Boolean(safety?.probed || liveStatus?.connected);
  if (!probed) return "";
  if (Number.isFinite(entry?.hardware?.x) && Number.isFinite(entry?.hardware?.y)) {
    return "";
  }
  const softLimits = typeof liveStatus?.softLimitsEnabled === "boolean" || liveStatus?.softLimitsEnabled === null
    ? liveStatus.softLimitsEnabled
    : (safety?.soft_limits_enabled ?? null);
  if (softLimits === true) return "";
  if (softLimits === false) {
    return "固件未报告行程且软限位未开启，越界不会被拦截";
  }
  return "固件未报告行程且软限位状态未知，越界可能不会被拦截";
}

/** 生成界面显示的行程来源短文案（如“固件 300×200”、“手填 400×300”、“默认 100”）。 */
export function formatWorkspaceLimitsLabel(resolved) {
  const x = Number(resolved?.x_travel_mm) || DEFAULT_XY_TRAVEL_MM;
  const y = Number(resolved?.y_travel_mm) || DEFAULT_XY_TRAVEL_MM;
  const sx = resolved?.sources?.x || "default";
  const sy = resolved?.sources?.y || "default";
  const nameOf = (src) => (src === "manual" ? "手填" : src === "hardware" ? "固件" : "默认");
  if (sx === sy) {
    if (sx === "default" && x === DEFAULT_XY_TRAVEL_MM && y === DEFAULT_XY_TRAVEL_MM) {
      return `默认 ${DEFAULT_XY_TRAVEL_MM}`;
    }
    return `${nameOf(sx)} ${x}×${y}`;
  }
  return `X ${nameOf(sx)} ${x} · Y ${nameOf(sy)} ${y}`;
}

/** 当用户手填值大于该连接目标固件上报的行程时，返回安全提示文案；否则返回空串。 */
export function workspaceLimitsExceedsHardwareWarning(resolved) {
  const hwX = resolved?.hardware?.x;
  const hwY = resolved?.hardware?.y;
  const exceedsX = resolved?.sources?.x === "manual" && Number.isFinite(hwX) && resolved.x_travel_mm > hwX;
  const exceedsY = resolved?.sources?.y === "manual" && Number.isFinite(hwY) && resolved.y_travel_mm > hwY;
  if (!exceedsX && !exceedsY) return "";
  if (Number.isFinite(hwX) && Number.isFinite(hwY)) {
    return `大于固件报告的 ${hwX}×${hwY} mm，发送时仍按固件行程拦截`;
  }
  if (Number.isFinite(hwX)) {
    return `大于固件报告的 X ${hwX} mm，发送时仍按固件行程拦截`;
  }
  return `大于固件报告的 Y ${hwY} mm，发送时仍按固件行程拦截`;
}

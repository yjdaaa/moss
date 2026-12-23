/**
 * 折叠状态记忆：按 id 保存在 localStorage（只是界面偏好，读写失败时退回默认值）。
 * 站点数据被禁用时，读取 `globalThis.localStorage` 本身就抛 SecurityError，所以只在 try 内取它，不能写进默认参数。
 */
const PREFIX = "moss_ui_fold_";

/** 顶栏右上角状态胶囊（硬件 / 小智 / 审批）隐藏开关：保存在 localStorage，默认 false（不隐藏） */
export const HIDE_TOP_PILLS_KEY = "moss_hide_top_pills";

export function readFoldOpen(id, defaultOpen = true, storage) {
  try {
    const value = (storage ?? globalThis.localStorage)?.getItem(PREFIX + id);
    if (value === "open") return true;
    if (value === "closed") return false;
  } catch (_error) {
    // 存储不可用时按默认值显示
  }
  return defaultOpen;
}

export function writeFoldOpen(id, open, storage) {
  try {
    (storage ?? globalThis.localStorage)?.setItem(PREFIX + id, open ? "open" : "closed");
  } catch (_error) {
    // 忽略：只影响下次打开时的默认展开状态
  }
}

export function readHideTopPills(storage) {
  try {
    const value = (storage ?? globalThis.localStorage)?.getItem(HIDE_TOP_PILLS_KEY);
    return value === "1" || value === "true";
  } catch (_error) {
    return false;
  }
}

export function writeHideTopPills(hidden, storage) {
  try {
    (storage ?? globalThis.localStorage)?.setItem(HIDE_TOP_PILLS_KEY, hidden ? "1" : "0");
  } catch (_error) {
    // 忽略：只影响下次打开时的默认显示状态
  }
}

/** 左侧导航收起（只留图标）与顶栏精简（只留图标与急停）：界面偏好，默认都不收起（2026-11-09） */
export const SIDE_COLLAPSED_KEY = "moss_side_collapsed";
export const TOP_COMPACT_KEY = "moss_top_compact";

function readFlag(key, storage) {
  try {
    const value = (storage ?? globalThis.localStorage)?.getItem(key);
    return value === "1" || value === "true";
  } catch (_error) {
    return false;
  }
}

function writeFlag(key, on, storage) {
  try {
    (storage ?? globalThis.localStorage)?.setItem(key, on ? "1" : "0");
  } catch (_error) {
    // 忽略：只影响下次打开时的默认状态
  }
}

export const readSideCollapsed = (storage) => readFlag(SIDE_COLLAPSED_KEY, storage);
export const writeSideCollapsed = (on, storage) => writeFlag(SIDE_COLLAPSED_KEY, on, storage);
export const readTopCompact = (storage) => readFlag(TOP_COMPACT_KEY, storage);
export const writeTopCompact = (on, storage) => writeFlag(TOP_COMPACT_KEY, on, storage);

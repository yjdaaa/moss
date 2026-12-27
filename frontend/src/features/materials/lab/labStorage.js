export function writeLocalSafe(key, value) {
  try {
    globalThis.localStorage?.setItem(key, String(value ?? ""));
  } catch {
    // 存储被禁用时静默跳过
  }
}

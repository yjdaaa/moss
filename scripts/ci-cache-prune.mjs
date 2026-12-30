#!/usr/bin/env node
// 删除 main 上被新版本取代的 Rust 缓存，给 10 GB 配额腾位置。只认本仓库写入的缓存键，每组保留最新一份。
// 用法（仅由 ci.yml 的 cache-prune 任务调用）：GITHUB_TOKEN=... GITHUB_REPOSITORY=<所有者>/<仓库> node scripts/ci-cache-prune.mjs
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const MAIN_REF = "refs/heads/main";
// 第 1 个分组是用途、系统和架构，其后是工具链与清单哈希。键的写法改变后不再匹配，宁可不删。
const KNOWN_KEYS = [
  /^(v1-rust-(?:windows-test|windows-release|windows-offline-voice|macos-test|macos-release-(?:aarch64|x86_64)-apple-darwin|android-aarch64|android-aarch64-debug)-(?:Windows_NT|Darwin|Linux)-(?:x64|arm64))-[0-9a-f]{8}-[0-9a-f]{8}$/,
  /^(inc-v1-(?:Windows|macOS)-(?:X64|ARM64)-(?:debug|release))-[0-9a-z]+-[0-9a-f]{64}-[0-9a-f]{64}$/,
];

function cacheGroup(key) {
  for (const pattern of KNOWN_KEYS) {
    const match = pattern.exec(key);
    if (match) return match[1];
  }
  return null;
}

/** 选出可删除的旧缓存：同组内除最新一份之外的全部。 */
export function selectStaleCaches(caches) {
  const groups = new Map();
  for (const cache of caches) {
    const group = cache.ref === MAIN_REF ? cacheGroup(cache.key) : null;
    if (group) groups.set(group, [...(groups.get(group) ?? []), cache]);
  }
  return [...groups.values()].flatMap((group) =>
    group.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at) || b.id - a.id).slice(1));
}

export async function pruneCaches({ repository, token, request = fetch }) {
  const base = `https://api.github.com/repos/${repository}/actions/caches`;
  const call = (url, method) => request(url, { method, headers: { Accept: "application/vnd.github+json", Authorization: `Bearer ${token}` } });
  const caches = [];
  for (let page = 1; ; page += 1) {
    const response = await call(`${base}?ref=${encodeURIComponent(MAIN_REF)}&per_page=100&page=${page}`, "GET");
    if (!response.ok) throw new Error(`读取缓存列表失败：HTTP ${response.status}`);
    const batch = (await response.json()).actions_caches;
    caches.push(...batch);
    if (batch.length < 100) break;
  }
  const stale = selectStaleCaches(caches);
  for (const { id, key, size_in_bytes: size } of stale) {
    const response = await call(`${base}/${id}`, "DELETE");
    // 并行的另一次 main 运行可能已经删掉同一份。
    if (!response.ok && response.status !== 404) throw new Error(`删除缓存 ${key} 失败：HTTP ${response.status}`);
    console.log(`已删除旧缓存 ${key}（${Math.round(size / 1e6)} MB）`);
  }
  console.log(`main 共 ${caches.length} 份缓存，清理 ${stale.length} 份`);
  return stale;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await pruneCaches({ repository: process.env.GITHUB_REPOSITORY, token: process.env.GITHUB_TOKEN });
}

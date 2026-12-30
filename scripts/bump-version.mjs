#!/usr/bin/env node
// 把仓库版本提到下一个待发布版本：node scripts/bump-version.mjs <X.Y.Z>
// 只改版本文件与锁文件，不提交。README 徽章显示的是已发布版本，发版整理时再改。
import { execFileSync } from "node:child_process";
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { readProjectVersion } from "./release-prebuilt.mjs";

const ROOT = resolve(fileURLToPath(new URL("../", import.meta.url)));
const FILES = {
  "apps/desktop/src-tauri/tauri.conf.json": (v) => `  "version": "${v}",\n`,
  "Cargo.toml": (v) => `\nversion = "${v}"\n`,
  "apps/moss-voice-local/Cargo.toml": (v) => `\nversion = "${v}"\n`,
  "crates/moss-voice-local-proto/Cargo.toml": (v) => `\nversion = "${v}"\n`,
};

/** 先算出全部新内容再落盘，任何一个文件对不上都不会改到一半。 */
export function planBump(root, current, next) {
  return Object.entries(FILES).map(([rel, line]) => {
    const text = readFileSync(join(root, rel), "utf8").replaceAll("\r\n", "\n");
    if (text.split(line(current)).length !== 2) throw new Error(`${rel} 中应恰好有一处版本 ${current}`);
    return [join(root, rel), text.replace(line(current), line(next))];
  });
}

export function isNextVersion(current, next) {
  if (!/^\d+\.\d+\.\d+$/.test(next)) return false;
  const a = current.split(/[.-]/).slice(0, 3).map(Number);
  const b = next.split(".").map(Number);
  const i = b.findIndex((part, index) => part !== a[index]);
  return i >= 0 && b[i] > a[i];
}

function main() {
  const next = process.argv[2] ?? "";
  const current = readProjectVersion(ROOT);
  if (!isNextVersion(current, next)) throw new Error(`新版本 ${next || "（空）"} 必须是大于 ${current} 的 X.Y.Z`);
  for (const [path, text] of planBump(ROOT, current, next)) writeFileSync(path, text);
  const run = (command, args, cwd = ROOT) => execFileSync(command, args, { cwd, stdio: "inherit", shell: process.platform === "win32" });
  run("npm", ["version", next, "--no-git-tag-version", "--allow-same-version"], join(ROOT, "frontend"));
  run("cargo", ["update", "--workspace", "--offline"]);
  run("cargo", ["update", "--workspace", "--offline", "--manifest-path", "apps/moss-voice-local/Cargo.toml"]);
  console.log(`版本已从 ${current} 提到 ${next}`);
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}

#!/usr/bin/env node
// 重新生成受管 GPT-SoVITS 的 uv.lock（crates/moss-voice/assets/gpt_sovits/uv.lock）。
//
//   node scripts/voice-bridge/gen-gpt-sovits-uv-lock.mjs [--index <PyPI 镜像 simple 地址>]
//
// 在 pypi.org 很慢的网络里可用 --index 指向镜像（如清华 https://pypi.tuna.tsinghua.edu.cn/simple）解析；
// 镜像与 PyPI 的 packages/<aa>/<bb>/<hash>/<文件名> 路径一致，写锁后把地址统一改回 pypi.org / files.pythonhosted.org，
// 提交进仓库的锁文件只含官方地址，轮子的 SHA-256 不变。准备时 MOSS 在国内网络下再按用户设置换成镜像前缀。
// 需要 PATH 里有 uv；解析需要 Python 3.11（可设 UV_PYTHON_INSTALL_MIRROR 让 uv 走镜像下载）。

import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ASSETS = resolve(dirname(fileURLToPath(import.meta.url)), "../../crates/moss-voice/assets/gpt_sovits");
const MIRROR_FILES = [
  [/https:\/\/pypi\.tuna\.tsinghua\.edu\.cn\/packages\//g, "https://files.pythonhosted.org/packages/"],
  [/https:\/\/mirrors\.aliyun\.com\/pypi\/packages\//g, "https://files.pythonhosted.org/packages/"],
];

export function canonicalize(text, mirror) {
  let out = text;
  for (const [pattern, replacement] of MIRROR_FILES) out = out.replace(pattern, replacement);
  if (mirror) out = out.split(mirror.replace(/\/$/, "")).join("https://pypi.org/simple");
  return out;
}

function main() {
  const args = process.argv.slice(2);
  const at = args.indexOf("--index");
  const mirror = at >= 0 ? args[at + 1] : "";
  const command = ["lock", ...(mirror ? ["--default-index", mirror] : [])];
  const run = spawnSync("uv", command, { cwd: ASSETS, stdio: "inherit" });
  if (run.status !== 0) process.exit(run.status ?? 1);
  const file = join(ASSETS, "uv.lock");
  const text = canonicalize(readFileSync(file, "utf8"), mirror);
  if (/tuna|aliyun|mirrors\./.test(text)) {
    console.error("锁文件里仍有镜像地址，请检查 --index 参数");
    process.exit(1);
  }
  writeFileSync(file, text);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();

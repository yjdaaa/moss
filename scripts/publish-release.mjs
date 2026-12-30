#!/usr/bin/env node
// 标签发布流程里读写远端 Release 的部分（流程见 docs/developer/packaging-install.md §7）。
//   check-tag --tag --commit                                核对远端标签仍指向正在发布的提交
//   publish   --repo --tag --version --commit --sidecar-ready --dir --notes
// 只有 GitHub 明确回答 404 才当作“不存在”，其他接口错误一律停止。
import { spawnSync } from "node:child_process";
import { readdirSync, realpathSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const LATEST_JSON = "latest.json";

/** 本流程会产出的全部文件及 Release 上的说明；其他名字的远端资产不归它管。 */
export function knownAssets(version, sidecarReady) {
  return new Map([
    [`MOSS_${version}_x64-lite-setup.exe`, "Windows 轻量版安装包"],
    [`MOSS_${version}_windows_x64_portable.exe`, "Windows 单文件免安装便携版 (x64)"],
    [`MOSS_${version}_macos_universal.dmg`, `macOS 通用版安装包 (Apple Silicon + Intel，${sidecarReady ? "含" : "不含"}离线语音)`],
    [`MOSS_${version}_android_aarch64.apk`, "Android 手机端安装包 (arm64)"],
    ["SHA256SUMS.txt", "SHA-256 校验清单"],
    [`MOSS_${version}_x64-offline-voice-setup.exe`, "Windows 完整版安装包（含离线语音辅助程序）"],
    [`moss-voice-local-${version}-gpl-source.zip`, "离线语音辅助程序对应源码与许可清单 (GPLv3)"],
    [`MOSS_${version}_macos_universal.app.tar.gz`, "macOS 应用内更新包（由 MOSS 自动下载，无需手动安装）"],
    [LATEST_JSON, "应用内更新清单"],
  ]);
}

/** 核对本地待发布目录：前 5 个必有；离线语音与对应源码、更新包只随许可门禁出现；更新包与清单可因未配置私钥而缺。 */
export function assertLocalAssets(names, version, sidecarReady) {
  const all = [...knownAssets(version, sidecarReady).keys()];
  const required = all.slice(0, sidecarReady ? 7 : 5);
  const allowed = new Set([...required, LATEST_JSON, ...(sidecarReady ? [all[7]] : [])]);
  const missing = required.filter((name) => !names.includes(name));
  const extra = names.filter((name) => !allowed.has(name));
  if (missing.length || extra.length) {
    throw new Error(`待发布文件不符：缺少 ${missing.join("、") || "无"}；多出 ${extra.join("、") || "无"}`);
  }
}

/** a 比 b 新时为正。预发布版低于同号正式版。 */
export function compareVersions(a, b) {
  const parse = (version) => {
    const match = /^(\d+)\.(\d+)\.(\d+)(?:[.-](.+))?$/.exec(version);
    if (!match) throw new Error(`无法比较版本号：${version}`);
    return { core: match.slice(1, 4).map(Number), pre: match[4] };
  };
  const [x, y] = [parse(a), parse(b)];
  for (let i = 0; i < 3; i += 1) if (x.core[i] !== y.core[i]) return x.core[i] - y.core[i];
  if (!x.pre || !y.pre) return Number(!x.pre) - Number(!y.pre);
  return x.pre.localeCompare(y.pre, "en", { numeric: true });
}

function run(command, args) {
  const result = spawnSync(command, args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.error) throw result.error;
  return result;
}

export function assertRemoteTag(tag, commit) {
  const ref = `refs/tags/${tag}`;
  const result = run("git", ["ls-remote", "origin", ref, `${ref}^{}`]);
  if (result.status !== 0) throw new Error(`读取远端标签失败：${result.stderr.trim()}`);
  const refs = new Map(result.stdout.trim().split("\n").map((line) => line.split("\t").reverse()));
  // 附注标签的提交在 ^{} 一行，轻量标签只有它自己
  const actual = refs.get(`${ref}^{}`) ?? refs.get(ref);
  if (actual !== commit) {
    throw new Error(`远端标签 ${tag} 指向 ${actual ?? "（标签已不存在）"}，正在发布的是 ${commit}，已停止`);
  }
}

function api(path, args = [], { missingOk = false } = {}) {
  const result = run("gh", ["api", path, ...args]);
  if (result.status === 0) return result.stdout.trim() ? JSON.parse(result.stdout) : null;
  if (missingOk && /\(HTTP 404\)/.test(result.stderr)) return null;
  throw new Error(`gh api ${path} 失败：${result.stderr.trim()}`);
}

function findRelease(repo, tag) {
  const published = api(`repos/${repo}/releases/tags/${tag}`, [], { missingOk: true });
  if (published) return published;
  // 按标签查询看不到草稿；上次中途失败留下的草稿要接着用，不能再建一个
  const drafts = api(`repos/${repo}/releases?per_page=100`, ["--paginate", "--slurp"]).flat()
    .filter((release) => release.draft && release.tag_name === tag);
  if (drafts.length > 1) throw new Error(`标签 ${tag} 有 ${drafts.length} 个草稿 Release，请人工保留一个后重跑`);
  return drafts[0] ?? null;
}

export function publish({ repo, tag, version, commit, sidecarReady, dir, notes }) {
  const files = readdirSync(dir);
  assertLocalAssets(files, version, sidecarReady);
  const labels = knownAssets(version, sidecarReady);

  assertRemoteTag(tag, commit);
  const found = findRelease(repo, tag);
  const unknown = (found?.assets ?? []).map((asset) => asset.name).filter((name) => !labels.has(name));
  if (unknown.length) {
    throw new Error(`Release ${tag} 上有本流程不认识的资产：${unknown.join("、")}。未做任何改动，请人工处理后重跑`);
  }
  const latest = api(`repos/${repo}/releases/latest`, [], { missingOk: true });
  // 新版本只有高于当前 latest 才标记；已发布过的保持原状
  const makeLatest = !found || found.draft
    ? !latest || compareVersions(version, latest.tag_name.replace(/^v/, "")) > 0
    : latest?.id === found.id;

  // 新 Release 先建草稿，资产齐全后才公开
  const release = found ?? api(`repos/${repo}/releases`, [
    "-X", "POST", "-f", `tag_name=${tag}`, "-f", `target_commitish=${commit}`, "-f", `name=MOSS ${tag}`, "-F", "draft=true",
  ]);
  const upload = (names) => {
    const result = run("gh", ["release", "upload", tag, "--repo", repo, "--clobber", ...names.map((name) => `${join(dir, name)}#${labels.get(name)}`)]);
    if (result.status !== 0) throw new Error(`上传资产失败：${result.stderr.trim()}`);
  };
  // 更新清单最先删、最后传：中途失败时客户端只会查不到更新，不会拿到指向旧文件或已删文件的清单
  const stale = release.assets.filter((asset) => asset.name === LATEST_JSON || !files.includes(asset.name))
    .sort((a, b) => Number(b.name === LATEST_JSON) - Number(a.name === LATEST_JSON));
  for (const asset of stale) api(`repos/${repo}/releases/assets/${asset.id}`, ["-X", "DELETE"]);
  upload(files.filter((name) => name !== LATEST_JSON));
  if (files.includes(LATEST_JSON)) upload([LATEST_JSON]);

  const summary = (list) => JSON.stringify(list.map(({ name, size }) => `${name} (${size})`).sort());
  const actual = summary(api(`repos/${repo}/releases/${release.id}`).assets);
  const expected = summary(files.map((name) => ({ name, size: statSync(join(dir, name)).size })));
  if (actual !== expected) throw new Error(`Release 资产与本次清单不符：应为 ${expected}，实际 ${actual}`);

  assertRemoteTag(tag, commit);
  api(`repos/${repo}/releases/${release.id}`, [
    "-X", "PATCH", "-f", `name=MOSS ${tag}`, "-F", `body=@${notes}`, "-F", "draft=false", "-f", `make_latest=${makeLatest}`,
  ]);
  console.log(`[release] ${tag} 已发布，latest=${makeLatest}`);
}

function main() {
  const { positionals: [command], values } = parseArgs({
    allowPositionals: true,
    options: Object.fromEntries(["repo", "tag", "version", "commit", "sidecar-ready", "dir", "notes"].map((name) => [name, { type: "string" }])),
  });
  const need = { "check-tag": ["tag", "commit"], publish: ["repo", "tag", "version", "commit", "sidecar-ready", "dir", "notes"] }[command];
  if (!need) throw new Error(`未知命令：${command ?? "（空）"}`);
  for (const name of need) if (!values[name]) throw new Error(`缺少参数 --${name}`);
  if (command === "check-tag") assertRemoteTag(values.tag, values.commit);
  else publish({ ...values, sidecarReady: values["sidecar-ready"] === "true" });
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(`${process.env.GITHUB_ACTIONS ? "::error::" : ""}${error.message}`);
    process.exitCode = 1;
  }
}

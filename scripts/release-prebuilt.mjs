#!/usr/bin/env node
// 预打包产物的查找、清单与核验（发布流程见 docs/developer/packaging-install.md §7）。
//   version                                   从 tauri.conf.json 读取预打包版本
//   check-version --root --version            标签源码的版本必须等于标签版本
//   check-ci --repo --commit                  该提交在 main 上的全量 CI 必须已通过（没通过退出码 3）
//   wait-ci  --repo --commit                  等该提交的全量 CI 跑完，输出 passed=true|false（预打包开工前用）
//   find     --repo --commit --version [--sidecar-ready]        查找可直接发布的预打包
//   manifest --dir --out --commit --version [--sidecar-ready]   为未签名产物写清单
//   verify   --dir --manifest --commit --version [--sidecar-ready]
// 约定：找不到可用的预打包属正常情况（find 退出码 3，由标签流程改为从源码编译）；
// 接口报错、清单或校验和不符一律抛错（退出码 1），不得当作“没找到”。
import { createHash } from "node:crypto";
import { appendFileSync, createReadStream, readdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pipeline } from "node:stream/promises";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

export const PREBUILD_WORKFLOW = "prebuild-release.yml";
const CI_WORKFLOW = "ci.yml";
const NOT_READY_EXIT = 3;
const REPO_ROOT = resolve(fileURLToPath(new URL("../", import.meta.url)));
const VERSION_RE = /^\d+\.\d+\.\d+([.-][0-9A-Za-z.-]+)?$/;

export const manifestArtifactName = (version) => `release-manifest-v${version}`;

/** 一次完整构建应产出的未签名文件，多一个少一个都不发布。 */
export function expectedFiles(version, sidecarReady) {
  const files = [
    `MOSS_${version}_android_aarch64-unsigned.apk`,
    `MOSS_${version}_macos_universal.dmg`,
    `MOSS_${version}_windows_x64_portable.exe`,
    `MOSS_${version}_x64-lite-setup.exe`,
  ];
  if (sidecarReady) {
    files.push(
      `MOSS_${version}_macos_universal.app.tar.gz`,
      `MOSS_${version}_x64-offline-voice-setup.exe`,
      `moss-voice-local-${version}-gpl-source.zip`,
    );
  }
  return files.sort();
}

function requiredArtifacts(version, sidecarReady) {
  const names = [manifestArtifactName(version), "asset-windows-lite", "asset-macos-universal", "asset-android-apk"];
  return sidecarReady ? [...names, "asset-windows-offline-voice"] : names;
}

/** 返回未通过的原因，null 表示这次运行的来源可信且已成功。 */
export function rejectRun(run, { repo, commit, workflow = PREBUILD_WORKFLOW }) {
  // path 可能带 @分支 后缀
  if (run.path?.split("@")[0] !== `.github/workflows/${workflow}`) return "不是指定的工作流";
  if (run.repository?.full_name !== repo || run.head_repository?.full_name !== repo) return "来自其他仓库";
  if (run.event !== "push" || run.head_branch !== "main") return "不是 main 分支的推送";
  if (run.head_sha !== commit) return "提交与标签不同";
  if (run.status !== "completed") return `仍在运行或排队（${run.status}）`;
  if (run.conclusion !== "success") return `未成功（${run.conclusion}）`;
  return null;
}

export function rejectArtifacts(artifacts, { version, sidecarReady }) {
  const live = new Set(artifacts.filter((item) => !item.expired).map((item) => item.name));
  const missing = requiredArtifacts(version, sidecarReady).filter((name) => !live.has(name));
  if (missing.length === 0) return null;
  const expired = missing.filter((name) => artifacts.some((item) => item.name === name));
  if (expired.length > 0) return `产物已过期：${expired.join("、")}`;
  const other = artifacts.find((item) => item.name.startsWith("release-manifest-v"));
  if (other && missing.includes(manifestArtifactName(version))) {
    return `版本不符：预打包是 ${other.name.slice("release-manifest-v".length)}，标签是 ${version}`;
  }
  return `缺少产物：${missing.join("、")}`;
}

async function mainPushRuns({ repo, commit }, workflow, getJson) {
  const query = new URLSearchParams({ head_sha: commit, event: "push", branch: "main", per_page: "100" });
  return (await getJson(`/repos/${repo}/actions/workflows/${workflow}/runs?${query}`)).workflow_runs;
}

/** 全量 CI 没通过的原因，空数组表示已通过；接口错误直接向外抛。 */
export async function ciProblems({ repo, commit }, getJson) {
  const runs = await mainPushRuns({ repo, commit }, CI_WORKFLOW, getJson);
  if (runs.length === 0) return ["该提交在 main 上没有全量 CI 记录"];
  const reasons = runs.map((run) => [run.id, rejectRun(run, { repo, commit, workflow: CI_WORKFLOW })]);
  return reasons.some(([, reason]) => !reason) ? [] : reasons.map(([id, reason]) => `运行 ${id}：${reason}`);
}

/**
 * 等到同一提交的全量 CI 有结论，返回是否通过。CI 记录可能比预打包晚出现，所以没有记录也继续等。
 * 要连续查询十几分钟，单次接口故障（超时、5xx）只记下来，下一次再查；一直没有结论则抛错。
 */
export async function waitForCi(target, getJson, { attempts = 100, pause = () => sleep(30_000) } = {}) {
  let last = "";
  for (let i = 0; i < attempts; i += 1) {
    if (i > 0) await pause();
    try {
      const runs = await mainPushRuns(target, CI_WORKFLOW, getJson);
      if (runs.some((run) => !rejectRun(run, { ...target, workflow: CI_WORKFLOW }))) return true;
      if (runs.length > 0 && runs.every((run) => run.status === "completed")) return false;
      last = runs.length > 0 ? "仍在运行" : "还没有记录";
    } catch (error) {
      last = error.message;
      console.log(`[ci] ${last}`);
    }
  }
  throw new Error(`等不到全量 CI 的结论：${last}`);
}

/** 查找可用的预打包；getJson(path) 由调用方提供，接口错误直接向外抛。 */
export async function findPrebuilt({ repo, commit, version, sidecarReady }, getJson) {
  const runs = await mainPushRuns({ repo, commit }, PREBUILD_WORKFLOW, getJson);
  const reasons = [];
  for (const run of runs) {
    let reason = rejectRun(run, { repo, commit });
    if (!reason) {
      const { artifacts } = await getJson(`/repos/${repo}/actions/runs/${run.id}/artifacts?per_page=100`);
      reason = rejectArtifacts(artifacts, { version, sidecarReady });
    }
    if (!reason) return { runId: String(run.id), reasons };
    reasons.push(`运行 ${run.id}：${reason}`);
  }
  if (runs.length === 0) reasons.push("该提交没有预打包记录（可能只改了文档，或被后来的推送顶掉）");
  return { runId: "", reasons };
}

export async function githubJson(path) {
  const token = process.env.GH_TOKEN;
  const response = await fetch(`${process.env.GITHUB_API_URL || "https://api.github.com"}${path}`, {
    headers: {
      Accept: "application/vnd.github+json",
      "X-GitHub-Api-Version": "2022-11-28",
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
    },
    signal: AbortSignal.timeout(20_000),
  });
  if (!response.ok) throw new Error(`查询 GitHub 失败：HTTP ${response.status} ${path}`, { cause: response });
  return response.json();
}

async function describe(dir, name) {
  const path = join(dir, name);
  const hash = createHash("sha256");
  await pipeline(createReadStream(path), hash);
  return { name, size: statSync(path).size, sha256: hash.digest("hex") };
}

function assertExactFiles(names, { version, sidecarReady }) {
  const actual = [...names].sort();
  const expected = expectedFiles(version, sidecarReady);
  if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    throw new Error(`产物清单不符：应为 ${expected.join("、")}；实际 ${actual.join("、") || "空"}`);
  }
}

export async function createManifest({ dir, commit, version, sidecarReady }) {
  const names = readdirSync(dir).sort();
  assertExactFiles(names, { version, sidecarReady });
  const files = await Promise.all(names.map((name) => describe(dir, name)));
  const empty = files.find((file) => file.size === 0);
  if (empty) throw new Error(`产物为空文件：${empty.name}`);
  return { commit, version, sidecar_ready: sidecarReady, files };
}

export async function verifyManifest({ dir, manifest, commit, version, sidecarReady }) {
  if (manifest.commit !== commit) throw new Error(`提交不符：清单 ${manifest.commit}，标签 ${commit}`);
  if (manifest.version !== version) throw new Error(`版本不符：清单 ${manifest.version}，标签 ${version}`);
  if (manifest.sidecar_ready !== sidecarReady) {
    throw new Error(`离线语音许可门禁结论不符：清单 ${manifest.sidecar_ready}，当前 ${sidecarReady}`);
  }
  assertExactFiles(manifest.files.map((file) => file.name), { version, sidecarReady });
  assertExactFiles(readdirSync(dir), { version, sidecarReady });
  for (const expected of manifest.files) {
    const actual = await describe(dir, expected.name);
    if (actual.size !== expected.size || actual.sha256 !== expected.sha256) {
      throw new Error(`SHA-256 校验和不符：${expected.name}（清单 ${expected.sha256}，实际 ${actual.sha256}）`);
    }
  }
}

export function assertTagVersion(root, version) {
  const actual = readProjectVersion(root);
  if (actual === version) return;
  throw new Error(
    `标签版本 ${version} 与该提交 tauri.conf.json 的版本 ${actual} 不一致，继续构建会得到内部版本错误的安装包，已停止。` +
    "旧标签补 macOS DMG 请用手动工作流 release-macos.yml（它会改写并核对内部版本）；Windows 与 Android 没有对应的手动入口。",
  );
}

export function readProjectVersion(root = REPO_ROOT) {
  const { version } = JSON.parse(readFileSync(join(root, "apps/desktop/src-tauri/tauri.conf.json"), "utf8"));
  if (!VERSION_RE.test(version)) throw new Error(`tauri.conf.json 的版本号无效：${version}`);
  return version;
}

function output(name, value) {
  console.log(`${name}=${value}`);
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `${name}=${value}\n`);
}

async function main() {
  const { positionals: [command], values } = parseArgs({
    allowPositionals: true,
    options: {
      repo: { type: "string" }, commit: { type: "string" }, version: { type: "string" },
      dir: { type: "string" }, root: { type: "string" }, out: { type: "string" }, manifest: { type: "string" },
      "sidecar-ready": { type: "string", default: "false" },
    },
  });
  if (command === "version") return output("version", readProjectVersion());
  if (command === "check-version") {
    if (!values.root || !values.version) throw new Error("缺少参数 --root 或 --version");
    return assertTagVersion(values.root, values.version);
  }

  if (command === "check-ci" || command === "wait-ci") {
    if (!values.repo || !/^[0-9a-f]{40}$/.test(values.commit ?? "")) throw new Error("缺少参数 --repo 或有效的 --commit");
    if (command === "wait-ci") return output("passed", await waitForCi(values, githubJson));
    const problems = await ciProblems(values, githubJson);
    for (const problem of problems) console.log(`[ci] ${problem}`);
    if (problems.length > 0) {
      console.error(`${process.env.GITHUB_ACTIONS ? "::error::" : ""}全量 CI 没有通过，不能发版。通过后再打标签，或在 Actions 里重跑本次发布`);
      process.exitCode = NOT_READY_EXIT;
    } else console.log("[ci] 全量 CI 已通过");
    return undefined;
  }

  const need = { find: ["repo"], manifest: ["dir", "out"], verify: ["dir", "manifest"] }[command];
  if (!need) throw new Error(`未知命令：${command ?? "（空）"}`);
  for (const name of [...need, "commit", "version"]) {
    if (!values[name]) throw new Error(`缺少参数 --${name}`);
  }
  if (!/^[0-9a-f]{40}$/.test(values.commit)) throw new Error(`提交号无效：${values.commit}`);
  if (!VERSION_RE.test(values.version)) throw new Error(`版本号无效：${values.version}`);
  if (!["true", "false"].includes(values["sidecar-ready"])) throw new Error("--sidecar-ready 只能是 true 或 false");
  const target = { ...values, sidecarReady: values["sidecar-ready"] === "true" };

  if (command === "find") {
    const { runId, reasons } = await findPrebuilt(target, githubJson);
    for (const reason of reasons) console.log(`[prebuilt] ${reason}`);
    output("run_id", runId);
    if (!runId) process.exitCode = NOT_READY_EXIT;
  } else if (command === "manifest") {
    const manifest = await createManifest(target);
    writeFileSync(values.out, `${JSON.stringify(manifest, null, 2)}\n`);
    console.log(JSON.stringify(manifest, null, 2));
  } else {
    await verifyManifest({ ...target, manifest: JSON.parse(readFileSync(values.manifest, "utf8")) });
    console.log(`[prebuilt] 核验通过：${values.version} @ ${values.commit}`);
  }
}

// Node 会解析入口的符号链接，两边都取真实路径，否则经链接启动时会静默跳过核验。
if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    console.error(`${process.env.GITHUB_ACTIONS ? "::error::" : ""}${error.message}`);
    process.exitCode = 1;
  });
}

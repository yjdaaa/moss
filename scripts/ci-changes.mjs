#!/usr/bin/env node
// GitHub Actions CI 路径分流分类器（零外部 Action 依赖，异常或未知变更默认 fail-closed 全跑）。
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ZERO_SHA_RE = /^0+$/;
const DOCS_ONLY_RE = /^(?:docs\/|[^/]+\.md$|\.gitignore$|\.editorconfig$|LICENSE(?:\.[^/]+)?$|THIRD_PARTY_NOTICES\.md$)/;
const FORCE_ALL_RE = /^(?:\.github\/workflows\/ci\.yml$|Cargo\.(?:toml|lock)$|rust-toolchain\.toml$|\.config\/|\.cargo\/|scripts\/github-annotations\.mjs$|scripts\/ci-changes\.mjs$)/;
const BROWSER_RE = /^(?:frontend\/|scripts\/test-frontend-browser\.mjs$)/;
const FRONTEND_APP_RE = /^frontend\/(?:src\/|public\/|index\.html$|package(?:-lock)?\.json$|vite\.config\.|tests\/e2e\/)/;
// 被 apps/desktop/src-tauri 单元测试通过 include_str! 静态嵌入的前端契约文件，改动须同步触发 Rust 单测。
const RUST_COUPLED_FRONTEND_RE = /^frontend\/src\/(?:features\/voice\/(?:PrivacyPages|ExtensionPages|DisplayPages)\.jsx|pages\/VoicePage\.jsx|shared\/alerts\/alertsState\.js)$/;
// 只列已核对 lib.rs 中由 #[cfg(test)] mod tests 引入的模块。内联测试和未知包按产品改动处理。
const RUST_TEST_MODULE_RE = /^crates\/(?:laser-api|laser-mcp|moss-home|moss-lan-camera|moss-voice-server)\/src\/tests(?:\.rs|\/.+\.rs)$/;
// 与 CI 的 node --test tests/*.test.mjs 展开范围一致，浏览器夹具和 E2E 不在此范围内。
const FRONTEND_UNIT_RE = /^frontend\/tests\/[^/]+\.test\.mjs$/;
const RUST_RE = /^(?:crates\/|apps\/|scripts\/test_e2e\.mjs$)/;
const ANDROID_EXCLUDE_RE = /^apps\/moss-voice-local\//;
const SCRIPTS_UNIT_ONLY_RE = /^scripts\/(?:check-[^/]+\.mjs$|tests\/|verify\.mjs$|find-code|file-size-|frontend-layers-allowlist\.json$|archive-changelog\.mjs$|release-tag\.ps1$|release-prebuilt\.mjs$|publish-release\.mjs$|sign-release-assets\.sh$|bump-version\.mjs$|build-macos-installer\.sh$|build-windows-installer\.ps1$|quick-update-desktop\.|clean-build-cache\.|worktree-setup\.mjs$|voice-helper\/)/;

const ALL_TRUE = Object.freeze({
  browser: true,
  rust: true,
  windows_e2e: true,
  android: true,
  docs_only: false,
});

/** 根据本次变更的仓库相对路径列表，保守判定需要跑哪些重型 CI 任务。 */
export function classifyChangedFiles(files) {
  const normalized = (files ?? [])
    .map((f) => String(f).trim().replace(/\\/g, "/"))
    .filter(Boolean);
  if (normalized.length === 0) return { ...ALL_TRUE };

  let browser = false;
  let rust = false;
  let windowsE2e = false;
  let android = false;
  let allDocs = true;

  for (const rel of normalized) {
    if (DOCS_ONLY_RE.test(rel)) continue;
    allDocs = false;

    if (FORCE_ALL_RE.test(rel)) return { ...ALL_TRUE };

    if (FRONTEND_UNIT_RE.test(rel)) continue;
    if (RUST_TEST_MODULE_RE.test(rel)) {
      rust = true;
      continue;
    }

    let matched = false;
    if (BROWSER_RE.test(rel)) {
      browser = true;
      matched = true;
      if (FRONTEND_APP_RE.test(rel)) {
        windowsE2e = true;
      }
      if (RUST_COUPLED_FRONTEND_RE.test(rel)) {
        rust = true;
      }
    }
    if (RUST_RE.test(rel)) {
      rust = true;
      windowsE2e = true;
      if (!ANDROID_EXCLUDE_RE.test(rel)) {
        android = true;
      }
      matched = true;
    }
    if (!matched && SCRIPTS_UNIT_ONLY_RE.test(rel)) {
      // 静态门禁、脚本单测、打包脚本改动：由始终运行的 frontend-checks 覆盖，无需重编三端
      matched = true;
    }
    if (!matched) {
      // 未归类的根配置或其他路径：fail-closed 全量跑
      return { ...ALL_TRUE };
    }
  }

  return {
    browser,
    rust,
    windows_e2e: windowsE2e,
    android,
    docs_only: allDocs,
  };
}

// 保留完整工作区归档和特性组合，仅缩小 nextest 执行范围。
export function rustTestFilter(files) {
  const roots = new Set();
  for (const file of files ?? []) {
    if (DOCS_ONLY_RE.test(file)) continue;
    const match = /^(crates\/[\w-]+|apps\/moss-host|apps\/desktop\/src-tauri)\/src\/.+\.rs$/.exec(file);
    if (!match) return "all()";
    roots.add(match[1]);
  }
  if (!roots.size) return "all()";

  // --no-deps 仍列出每个成员的直接依赖，包含其他平台、dev 和改名依赖。
  const metadata = spawnSync("cargo", ["metadata", "--locked", "--no-deps", "--format-version", "1"], {
    cwd: fileURLToPath(new URL("../", import.meta.url)), encoding: "utf8", timeout: 15000,
  });
  if (metadata.status !== 0) {
    console.warn("[ci-changes] Cargo metadata unavailable, running all workspace tests");
    return "all()";
  }
  const { packages, workspace_root } = JSON.parse(metadata.stdout);
  const affected = new Set();
  for (const pkg of packages) {
    if (!/^[\w-]+$/.test(pkg.name)) return "all()";
    const dir = relative(workspace_root, dirname(pkg.manifest_path)).replaceAll("\\", "/");
    if (roots.delete(dir)) affected.add(pkg.name);
  }
  if (roots.size) return "all()";
  // Set 迭代会访问新加入的成员，走完传递依赖且不会因 dev 依赖环重复处理。
  for (const name of affected) {
    for (const pkg of packages) {
      if (pkg.dependencies.some((dep) => dep.path && dep.name === name)) affected.add(pkg.name);
    }
  }
  affected.add("laser-device");
  return [...affected].sort().map((name) => "package(=" + name + ")").join(" | ");
}

/**
 * main 最近一次通过的全量 CI 对应的提交。推送按它到当前提交的累计差异选测，
 * 否则上一次变红、这一次只改别处时，没修好的失败会被跳过而显示全绿。
 */
async function lastGreenCommit(env) {
  const url = `${env.GITHUB_API_URL || "https://api.github.com"}/repos/${env.GITHUB_REPOSITORY}/actions/workflows/ci.yml/runs?branch=main&event=push&status=success&per_page=1`;
  try {
    const response = await fetch(url, {
      headers: { Accept: "application/vnd.github+json", Authorization: `Bearer ${env.GH_TOKEN}` },
      signal: AbortSignal.timeout(20_000),
    });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return (await response.json()).workflow_runs[0]?.head_sha ?? "";
  } catch (error) {
    console.warn(`[ci-changes] 查不到最近一次通过的 CI，改跑全量：${error.message}`);
    return "";
  }
}

async function collectChangedFiles(env = process.env) {
  if (env.GITHUB_EVENT_NAME === "workflow_dispatch") return null;
  const isPr = env.GITHUB_EVENT_NAME === "pull_request";
  const head = (isPr ? "HEAD" : env.GITHUB_HEAD_SHA || "HEAD").trim();
  const base = (isPr ? env.GITHUB_BASE_SHA || "" : await lastGreenCommit(env)).trim();
  if (!base || ZERO_SHA_RE.test(base)) return null;

  // 推送的基准必须是当前提交的祖先：重跑旧提交或改写过历史时跑全量
  const verify = spawnSync("git", isPr ? ["cat-file", "-e", `${base}^{commit}`] : ["merge-base", "--is-ancestor", base, head], { stdio: "ignore" });
  if (verify.status !== 0) return null;

  const range = isPr ? `${base}...${head}` : `${base}..${head}`;
  const diff = spawnSync("git", ["-c", "core.quotePath=false", "diff", "--name-only", "--no-renames", range], { encoding: "utf8" });
  if (diff.status !== 0) return null;
  return diff.stdout.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
}

async function main() {
  const files = await collectChangedFiles(process.env);
  const result = files === null ? { ...ALL_TRUE } : classifyChangedFiles(files);
  result.rust_filter = result.rust ? rustTestFilter(files) : "all()";
  console.log(
    `[ci-changes] event=${process.env.GITHUB_EVENT_NAME || "local"} files=${files === null ? "<fallback-all>" : files.length} -> ${JSON.stringify(result)}`,
  );
  if (process.env.GITHUB_OUTPUT) {
    const lines = Object.entries(result)
      .map(([k, v]) => `${k}=${v}`)
      .join("\n");
    appendFileSync(process.env.GITHUB_OUTPUT, `${lines}\n`, "utf8");
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}

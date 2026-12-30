#!/usr/bin/env node
// GitHub Actions CI 路径分流分类器（零外部 Action 依赖，异常或未知变更默认 fail-closed 全跑）。
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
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
const SCRIPTS_UNIT_ONLY_RE = /^scripts\/(?:check-[^/]+\.mjs$|tests\/|verify\.mjs$|find-code|file-size-|frontend-layers-allowlist\.json$|archive-changelog\.mjs$|release-tag\.ps1$|build-macos-installer\.sh$|build-windows-installer\.ps1$|quick-update-desktop\.|clean-build-cache\.|worktree-setup\.mjs$|voice-helper\/)/;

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

function collectChangedFiles(env = process.env) {
  if (env.GITHUB_EVENT_NAME === "workflow_dispatch") return null;
  const isPr = env.GITHUB_EVENT_NAME === "pull_request";
  const head = (isPr ? "HEAD" : env.GITHUB_HEAD_SHA || "HEAD").trim();
  const base = (isPr ? env.GITHUB_BASE_SHA : env.GITHUB_BEFORE_SHA || "").trim();
  if (!base || ZERO_SHA_RE.test(base)) return null;

  const verify = spawnSync("git", ["cat-file", "-e", `${base}^{commit}`], { stdio: "ignore" });
  if (verify.status !== 0) return null;

  const range = isPr ? `${base}...${head}` : `${base}..${head}`;
  const diff = spawnSync("git", ["-c", "core.quotePath=false", "diff", "--name-only", "--no-renames", range], { encoding: "utf8" });
  if (diff.status !== 0) return null;
  return diff.stdout.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
}

function main() {
  const files = collectChangedFiles(process.env);
  const result = files === null ? { ...ALL_TRUE } : classifyChangedFiles(files);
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
  main();
}

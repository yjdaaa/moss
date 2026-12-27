#!/usr/bin/env node
// 仓库静态规范检查：PowerShell ASCII、Rust 整文件 allow、敏感文件与本机路径、提示词字数预算、提交信息格式。
// 用法：
//   node scripts/check-repo-hygiene.mjs
//   node scripts/check-repo-hygiene.mjs --staged
//   node scripts/check-repo-hygiene.mjs --commit-msg <file>
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import os from "node:os";
import { dirname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const PROMPT_DOC_PATH = "docs/integration/xiaozhi-prompts/latest.md";
export const CHANGELOG_PATH = "CHANGELOG.md";
// CHANGELOG 每项“一两句”：按 Unicode 码点计，600 约为三四句中文，留出文件名与符号的余量
export const CHANGELOG_ITEM_LIMIT = 600;
const CHANGELOG_LABELS = ["现象", "根因与修复", "验证", "关联"];
export const CONSOLE_PROMPT_LIMIT = 2000;
export const KB_PROMPT_LIMIT = 200;
export const MODULE_AGENTS_LINE_LIMIT = 20;
export const LEGACY_MODULE_AGENTS_LINE_LIMIT = 40;
export const EXTRA_AGENT_MODULES = ["apps/moss-voice-local", "frontend"];
export const LEGACY_40_LINE_AGENT_MODULES = new Set([
  "apps/desktop/src-tauri",
  "crates/laser-api",
  "crates/laser-device",
  "crates/laser-host",
  "crates/moss-mcp-client",
  "crates/moss-voice-host",
  "crates/moss-voice-server",
  "frontend",
]);
const AGENTS_BACKTICK_PREFIX_RE = /^(src|crates|apps|docs|scripts|frontend)\//;

const BINARY_EXT_RE =
  /\.(png|jpg|jpeg|gif|webp|ico|svg|woff2?|ttf|otf|bin|wav|mp3|ogg|onnx|pdf|zip|gz|tar|exe|dll|so|dylib|pyc|pyo|pyd)$/i;

const SYNTHETIC_TEST_USERS = new Set([
  "alice",
  "Alice",
  "bob",
  "demo",
  "someone",
  "me",
  "user",
  "old-user",
  "u",
  "Shared",
  "example",
]);

const USER_DIR_RE = /(?:^|[^A-Za-z0-9_.-])(\/Users\/([A-Za-z0-9._-]+)|[A-Za-z]:\\\\?Users\\\\?([A-Za-z0-9._-]+))/g;
const SECRET_RE =
  /\b(sk-[A-Za-z0-9_-]{24,}|ghp_[A-Za-z0-9]{24,}|github_pat_[A-Za-z0-9_]{24,}|AKIA[0-9A-Z]{16})\b|(dpapi-user-v1|keychain-user-v1):[A-Za-z0-9+/=_-]{24,}/;
const COMMIT_HEADER_RE = /^(feat|fix|refactor|docs|test|build|chore)!?: (\S.*)$/;

function normalizeRelPath(relPath) {
  return relPath.replace(/\\/g, "/");
}

function isSyntheticTestFile(relPath) {
  const norm = normalizeRelPath(relPath);
  if (norm.includes("/tests/") || norm.includes(".test.") || /(^|\/)tests?\//.test(norm)) {
    return true;
  }
  return /^(crates|apps)\/.*\.rs$/.test(norm);
}

/** 校验 PowerShell 脚本仅含 ASCII 字符（兼容 Windows PowerShell 5.1）。 */
export function checkPs1Ascii(relPath, text) {
  const violations = [];
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    for (let j = 0; j < line.length; j += 1) {
      const code = line.charCodeAt(j);
      if (code !== 9 && (code < 0x20 || code > 0x7e)) {
        violations.push({
          file: relPath,
          line: i + 1,
          reason: "PowerShell 脚本须保持纯 ASCII（兼容 Windows PowerShell 5.1）",
        });
        break;
      }
    }
  }
  return violations;
}

/** 禁止 Rust 源码整文件 #![allow(clippy::...)]。 */
export function checkRustInnerAllow(relPath, text) {
  const norm = normalizeRelPath(relPath);
  if (norm.startsWith("apps/desktop/src-tauri/gen/")) return [];
  if (!/^(crates|apps)\/.*\.rs$/.test(norm)) return [];
  const violations = [];
  const stripped = text
    .split(/\r?\n/)
    .map((line) => line.split("//")[0])
    .join("\n");
  const innerAllowRe = /#!\[allow\(([\s\S]*?)\)\]/g;
  let m;
  while ((m = innerAllowRe.exec(stripped)) !== null) {
    if (/\bclippy::/.test(m[1])) {
      const line = stripped.slice(0, m.index).split("\n").length;
      violations.push({
        file: norm,
        line,
        reason: "禁止整文件 #![allow(clippy::...)]，确需豁免请用带 reason 的 #[expect(...)]",
      });
    }
  }
  return violations;
}

/** 去掉单行 Rust 源码中的 // 注释（跳过普通/原始字符串与字符字面量，避免误截断 "http://..."）。 */
function stripRustLineComment(line) {
  let inString = false;
  let rawHashes = -1;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (rawHashes >= 0) {
      if (ch === '"') {
        let hashes = 0;
        while (hashes < rawHashes && line[i + 1 + hashes] === "#") hashes += 1;
        if (hashes === rawHashes) {
          i += hashes;
          rawHashes = -1;
        }
      }
      continue;
    }
    if (inString) {
      if (ch === "\\") {
        i += 1;
        continue;
      }
      if (ch === '"') inString = false;
      continue;
    }
    if (ch === "/" && line[i + 1] === "/") {
      return line.slice(0, i);
    }
    if (ch === "'" && line[i + 1] === '"' && line[i + 2] === "'") {
      i += 2;
      continue;
    }
    if (ch === "'" && line[i + 1] === "\\" && line[i + 2] && line[i + 3] === "'") {
      i += 3;
      continue;
    }
    if (ch === "r" && (i === 0 || !/[A-Za-z0-9_]/.test(line[i - 1]))) {
      let j = i + 1;
      while (line[j] === "#") j += 1;
      if (line[j] === '"') {
        rawHashes = j - (i + 1);
        i = j;
        continue;
      }
    }
    if (ch === '"') {
      inString = true;
    }
  }
  return line;
}

/** 禁止 crates/ 与 apps/ 生产 Rust 代码直接调用 eprintln!（须改用 laser_runtime::app_log）。 */
export function checkRustNoEprintln(relPath, text) {
  const norm = normalizeRelPath(relPath);
  if (!/^(crates|apps)\/.*\.rs$/.test(norm)) return [];
  if (
    norm === "crates/laser-runtime/src/app_log.rs" ||
    norm.startsWith("apps/moss-voice-local/") ||
    norm.startsWith("apps/desktop/src-tauri/gen/") ||
    /(^|\/)(tests\/|tests\.rs$|.*_tests?\.rs$|build\.rs$)/.test(norm)
  ) {
    return [];
  }
  const violations = [];
  const lines = text.split(/\r?\n/);
  let pendingCfgTest = false;
  let inCfgTest = false;
  let cfgTestDepth = 0;

  for (let i = 0; i < lines.length; i += 1) {
    const code = stripRustLineComment(lines[i]);
    if (!inCfgTest) {
      const cfgMatch = code.match(/^\s*#\[cfg\(\s*(?:all\([^)]*\btest\b[^)]*\)|test)\s*\)\](.*)$/);
      if (cfgMatch) {
        const rest = cfgMatch[1].trim();
        if (!rest) {
          pendingCfgTest = true;
        } else {
          const opens = (rest.match(/\{/g) || []).length;
          const closes = (rest.match(/\}/g) || []).length;
          if (opens > 0) {
            cfgTestDepth = opens - closes;
            inCfgTest = cfgTestDepth > 0;
            pendingCfgTest = false;
          } else if (/;\s*$/.test(rest)) {
            pendingCfgTest = false;
          } else {
            pendingCfgTest = true;
          }
        }
        continue;
      }
    }
    if (pendingCfgTest) {
      const opens = (code.match(/\{/g) || []).length;
      const closes = (code.match(/\}/g) || []).length;
      if (opens > 0) {
        cfgTestDepth = opens - closes;
        inCfgTest = cfgTestDepth > 0;
        pendingCfgTest = false;
        continue;
      }
      if (/;\s*$/.test(code)) {
        pendingCfgTest = false;
      }
      continue;
    }
    if (inCfgTest) {
      const opens = (code.match(/\{/g) || []).length;
      const closes = (code.match(/\}/g) || []).length;
      cfgTestDepth += opens - closes;
      if (cfgTestDepth <= 0) {
        inCfgTest = false;
        cfgTestDepth = 0;
      }
      continue;
    }
    if (/\beprintln!\s*\(/.test(code)) {
      violations.push({
        file: norm,
        line: i + 1,
        reason: "生产代码禁止直接调用 eprintln!，请改用 laser_runtime::app_log::{info,warn,error}",
      });
    }
  }
  return violations;
}

/** 检查待跟踪/暂存路径是否误纳了 .env、运行目录、私钥文件或 Python 字节码缓存。 */
export function checkTrackedPathPolicy(relPath) {
  const norm = normalizeRelPath(relPath);
  const base = norm.split("/").pop() ?? norm;
  const violations = [];
  if ((base === ".env" || base.startsWith(".env.")) && base !== ".env.example" && !base.endsWith(".env.example")) {
    violations.push({
      file: norm,
      reason: "禁止提交或跟踪真实 .env 文件（仅允许 .env.example）",
    });
  }
  if (norm === ".runtime" || norm.startsWith(".runtime/") || norm.includes("/.runtime/")) {
    violations.push({
      file: norm,
      reason: "禁止提交或跟踪 .runtime 运行目录文件",
    });
  }
  if (/\.(pem|key|p12|pfx)$/i.test(base)) {
    violations.push({
      file: norm,
      reason: "禁止提交或跟踪私钥/证书文件",
    });
  }
  if (
    norm === "__pycache__" ||
    norm.startsWith("__pycache__/") ||
    norm.includes("/__pycache__/") ||
    /\.py[cod]$/i.test(base)
  ) {
    violations.push({
      file: norm,
      reason: "禁止提交或跟踪 Python 字节码缓存文件（__pycache__/、*.py[cod]）",
    });
  }
  return violations;
}

function escapeRegExp(s) {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** 检查文本内容中是否泄漏当前机器主目录、真实本机用户路径或高置信度凭据串。 */
export function checkSensitiveContent(relPath, text, { homeDir = os.homedir() } = {}) {
  const norm = normalizeRelPath(relPath);
  if (BINARY_EXT_RE.test(norm)) return [];

  const violations = [];
  const allowSyntheticUsers = isSyntheticTestFile(norm);
  const skipGenericUserDir = norm.startsWith("tests/golden/");
  const normalizedHome = homeDir ? normalizeRelPath(homeDir).replace(/\/+$/, "") : "";
  const homePattern =
    normalizedHome.length >= 6
      ? new RegExp(`(?:^|[^A-Za-z0-9_.-])${escapeRegExp(normalizedHome)}(?:$|[\\\\/\\s"'\`])`)
      : null;
  const winHome = normalizedHome.replace(/\//g, "\\");
  const winHomePattern =
    winHome.length >= 6 && winHome !== normalizedHome
      ? new RegExp(`(?:^|[^A-Za-z0-9_.-])${escapeRegExp(winHome)}(?:$|[\\\\/\\s"'\`])`)
      : null;
  const escapedWinHome = winHome.replace(/\\/g, "\\\\");
  const escapedWinHomePattern =
    escapedWinHome.length >= 6 && escapedWinHome !== winHome && escapedWinHome !== normalizedHome
      ? new RegExp(`(?:^|[^A-Za-z0-9_.-])${escapeRegExp(escapedWinHome)}(?:$|[\\\\/\\s"'\`])`)
      : null;

  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (
      (homePattern && homePattern.test(line)) ||
      (winHomePattern && winHomePattern.test(line)) ||
      (escapedWinHomePattern && escapedWinHomePattern.test(line))
    ) {
      violations.push({
        file: norm,
        line: i + 1,
        reason: "禁止写入当前本机绝对路径（请改用相对路径或 <path> 占位）",
      });
      continue;
    }

    if (!skipGenericUserDir) {
      USER_DIR_RE.lastIndex = 0;
      let m;
      while ((m = USER_DIR_RE.exec(line)) !== null) {
        const user = m[2] || m[3];
        if (!allowSyntheticUsers || !SYNTHETIC_TEST_USERS.has(user)) {
          violations.push({
            file: norm,
            line: i + 1,
            reason: `禁止写入本机用户目录路径（${m[1]}，请改用 <path> 占位）`,
          });
          break;
        }
      }
    }

    if (SECRET_RE.test(line)) {
      violations.push({
        file: norm,
        line: i + 1,
        reason: "疑似包含真实密钥、令牌或已封存凭据密文",
      });
    }
  }
  return violations;
}

/** 校验小智控制台提示词与知识库正文 Unicode 码点数上限。 */
export function checkPromptBudget(text, relPath = PROMPT_DOC_PATH) {
  const violations = [];
  const specs = [
    { heading: "Console Prompt", limit: CONSOLE_PROMPT_LIMIT },
    { heading: "Knowledge Base Text", limit: KB_PROMPT_LIMIT },
  ];
  for (const { heading, limit } of specs) {
    const re = new RegExp(`## ${heading}\\s+\`\`\`text\\r?\\n([\\s\\S]*?)\\r?\\n\`\`\``);
    const match = text.match(re);
    if (!match) {
      violations.push({
        file: relPath,
        reason: `缺少 ## ${heading} 的 text 代码块`,
      });
      continue;
    }
    const count = [...match[1]].length;
    if (count > limit) {
      violations.push({
        file: relPath,
        reason: `${heading} 正文 ${count} 字符，超过上限 ${limit}`,
      });
    }
  }
  return violations;
}

/** 取 CHANGELOG [Unreleased] 段内的条目：[{ heading, line, items: [{ label, length, line }] }]。 */
export function parseUnreleasedEntries(text) {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((l) => /^## \[Unreleased\]/.test(l));
  if (start < 0) return [];
  const entries = [];
  for (let i = start + 1; i < lines.length; i += 1) {
    const line = lines[i];
    if (/^## /.test(line)) break;
    if (line.startsWith("### ")) {
      entries.push({ heading: line, line: i + 1, items: [] });
    } else if (entries.length > 0 && line.startsWith("- **")) {
      const label = line.slice(4).split("**")[0];
      entries.at(-1).items.push({ label, length: [...line].length, line: i + 1 });
    }
  }
  return entries;
}

/** 校验 CHANGELOG 新条目的四项格式与每项长度；knownHeadings 为已提交版本里的标题，这些旧条目不再检查。 */
export function checkChangelogEntries(text, { knownHeadings = new Set(), relPath = CHANGELOG_PATH } = {}) {
  const violations = [];
  // 发版提交里刚改名的版本段允许留一个；更早的应归档，避免根文件无限变长
  const released = text.split(/\r?\n/).filter((l) => /^## \[\d+\.\d+\.\d+/.test(l));
  if (released.length > 1) {
    violations.push({
      file: relPath,
      reason: `CHANGELOG.md 里有 ${released.length} 个已发布版本段，运行 node scripts/archive-changelog.mjs 归档到 docs/changelog/`,
    });
  }
  for (const entry of parseUnreleasedEntries(text)) {
    if (knownHeadings.has(entry.heading)) continue;
    const labels = entry.items.map((it) => it.label);
    if (labels.join("|") !== CHANGELOG_LABELS.join("|")) {
      violations.push({
        file: relPath,
        line: entry.line,
        reason: `CHANGELOG 条目正文须依次为 ${CHANGELOG_LABELS.map((l) => `**${l}**`).join("、")} 四项，当前为 ${labels.join("、") || "空"}`,
      });
    }
    for (const it of entry.items) {
      if (it.length > CHANGELOG_ITEM_LIMIT) {
        violations.push({
          file: relPath,
          line: it.line,
          reason: `CHANGELOG “${it.label}”一项 ${it.length} 字符，超过 ${CHANGELOG_ITEM_LIMIT}；只写结论，细节放文档或提交说明`,
        });
      }
    }
  }
  return violations;
}

function committedChangelogHeadings(root) {
  try {
    const head = execFileSync("git", ["show", `HEAD:${CHANGELOG_PATH}`], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      stdio: ["ignore", "pipe", "ignore"],
    });
    return new Set(head.split(/\r?\n/).filter((l) => l.startsWith("### ")));
  } catch {
    return new Set();
  }
}

function isWithinRoot(candidateAbs, rootAbs) {
  const normRoot = resolve(rootAbs);
  const normCand = resolve(candidateAbs);
  if (process.platform === "win32") {
    const r = normRoot.toLowerCase();
    const c = normCand.toLowerCase();
    return c === r || c.startsWith(`${r}${sep}`);
  }
  return normCand === normRoot || normCand.startsWith(`${normRoot}${sep}`);
}

function splitMarkdownLines(text) {
  if (!text) return [];
  const normalized = text.replace(/\r\n/g, "\n");
  const lines = normalized.split("\n");
  if (lines.length > 0 && lines[lines.length - 1] === "") {
    lines.pop();
  }
  return lines;
}

/** 读取根 Cargo.toml 的全部 workspace 成员目录，并附带 apps/moss-voice-local 与 frontend。 */
export function listRequiredAgentModules(root = REPO_ROOT) {
  const cargoPath = join(root, "Cargo.toml");
  const stripped = readFileSync(cargoPath, "utf8")
    .split(/\r?\n/)
    .map((line) => line.replace(/#.*$/, ""))
    .join("\n");
  const block = stripped.match(/^members\s*=\s*\[([\s\S]*?)\]/m);
  if (!block) {
    throw new Error("根 Cargo.toml 缺少 [workspace] members");
  }
  const seen = new Set();
  const modules = [];
  const pushMod = (raw) => {
    const clean = normalizeRelPath(raw.trim()).replace(/\/+$/, "");
    if (clean && !seen.has(clean)) {
      seen.add(clean);
      modules.push(clean);
    }
  };
  for (const m of block[1].matchAll(/"([^"]+)"/g)) {
    pushMod(m[1]);
  }
  for (const extra of EXTRA_AGENT_MODULES) {
    pushMod(extra);
  }
  return modules;
}

/** 校验单个模块 AGENTS.md 的行数上限、Markdown 相对链接与反引号路径有效性。 */
export function checkSingleModuleAgentsDoc(
  modDir,
  text,
  { root = REPO_ROOT, legacyModules = LEGACY_40_LINE_AGENT_MODULES } = {},
) {
  const normMod = normalizeRelPath(modDir).replace(/\/+$/, "");
  const agentsRelPath = `${normMod}/AGENTS.md`;
  const absModuleDir = join(root, normMod);
  const violations = [];
  const lines = splitMarkdownLines(text);
  const limit = legacyModules.has(normMod) ? LEGACY_MODULE_AGENTS_LINE_LIMIT : MODULE_AGENTS_LINE_LIMIT;

  if (lines.length > limit) {
    violations.push({
      file: agentsRelPath,
      line: limit + 1,
      reason: `模块 AGENTS.md 共 ${lines.length} 行，超过上限 ${limit} 行（只写指路与核心红线，细则留在 docs/developer/safety/*.md）`,
    });
  }

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const codeSpans = [];
    const backtickRe = /`([^`\n]+)`/g;
    let bm;
    while ((bm = backtickRe.exec(line)) !== null) {
      codeSpans.push([bm.index, bm.index + bm[0].length]);
      const token = bm[1].trim();
      if (!AGENTS_BACKTICK_PREFIX_RE.test(token)) continue;
      if (/[*{<]/.test(token)) continue;
      const cleanPath = token.split("::")[0];
      if (!cleanPath) continue;
      const baseDir = cleanPath.startsWith("src/") ? absModuleDir : root;
      const resolved = resolve(baseDir, cleanPath);
      if (!isWithinRoot(resolved, root) || !existsSync(resolved)) {
        violations.push({
          file: agentsRelPath,
          line: i + 1,
          reason: `反引号路径不存在：${cleanPath}`,
        });
      }
    }

    const linkRe = /!?\[(?:[^\[\]]|`[^`\n]*`)*\]\(([^)\n]+)\)/g;
    let lm;
    while ((lm = linkRe.exec(line)) !== null) {
      if (codeSpans.some(([s, e]) => lm.index >= s && lm.index < e)) continue;
      const rawTarget = lm[1].trim();
      const urlPart = rawTarget.replace(/^<|>$/g, "").split(/\s+/)[0];
      if (!urlPart || urlPart.startsWith("#") || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(urlPart)) continue;
      const relTarget = urlPart.split("#")[0].split("?")[0];
      if (!relTarget) continue;
      if (relTarget.startsWith("/")) {
        violations.push({
          file: agentsRelPath,
          line: i + 1,
          reason: `相对链接目标不存在：${relTarget}`,
        });
        continue;
      }
      const resolved = resolve(absModuleDir, relTarget);
      if (!isWithinRoot(resolved, root) || !existsSync(resolved)) {
        violations.push({
          file: agentsRelPath,
          line: i + 1,
          reason: `相对链接目标不存在：${relTarget}`,
        });
      }
    }
  }

  return violations;
}

/** 校验全部工作区成员（含 apps/moss-voice-local 与 frontend）均具备有效 AGENTS.md 与 CLAUDE.md。 */
export function checkModuleAgentDocs({
  root = REPO_ROOT,
  legacyModules = LEGACY_40_LINE_AGENT_MODULES,
} = {}) {
  const violations = [];
  let modules;
  try {
    modules = listRequiredAgentModules(root);
  } catch (err) {
    return [
      {
        file: "Cargo.toml",
        reason: err instanceof Error ? err.message : String(err),
      },
    ];
  }

  for (const modDir of modules) {
    const limit = legacyModules.has(modDir) ? LEGACY_MODULE_AGENTS_LINE_LIMIT : MODULE_AGENTS_LINE_LIMIT;
    const agentsRel = `${modDir}/AGENTS.md`;
    const claudeRel = `${modDir}/CLAUDE.md`;
    const agentsAbs = join(root, agentsRel);
    const claudeAbs = join(root, claudeRel);
    const checklistHint = `新增或迁移模块须同批补齐：1) ${agentsRel}（≤ 20 行）与 ${claudeRel}；2) scripts/check-crate-layers.mjs 的 LAYERS 分层登记；3) docs/developer/architecture.md 模块表`;

    const hasAgents = existsSync(agentsAbs) && statSync(agentsAbs).isFile();
    if (!hasAgents) {
      violations.push({
        file: agentsRel,
        reason: `缺少模块 AGENTS.md（上限 ${limit} 行）；${checklistHint}`,
      });
    } else {
      violations.push(
        ...checkSingleModuleAgentsDoc(modDir, readFileSync(agentsAbs, "utf8"), { root, legacyModules }),
      );
    }

    const hasClaude = existsSync(claudeAbs) && statSync(claudeAbs).isFile();
    if (!hasClaude) {
      violations.push({
        file: claudeRel,
        reason: `缺少模块 CLAUDE.md（导入 @AGENTS.md）；${checklistHint}`,
      });
    }
  }

  return violations;
}

/** 校验提交标题格式：<类型>: <中文结论>。合规返回 null，否则返回原因字符串。 */
export function checkCommitMessage(rawText) {
  const lines = rawText
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("#"));
  if (lines.length === 0) {
    return "提交信息不能为空；格式为 <类型>: <中文结论>（示例：fix: 修复串口重连状态同步）";
  }
  const header = lines[0];
  if (/^(Merge |Revert "|fixup! |squash! )/.test(header)) {
    return null;
  }
  const match = header.match(COMMIT_HEADER_RE);
  if (!match) {
    return "提交标题须符合 <类型>: <中文结论>（类型取 feat/fix/refactor/docs/test/build/chore，可加 !，冒号后保留空格）";
  }
  if (!/[\u4e00-\u9fff]/.test(match[2])) {
    return "提交标题冒号后须使用中文结论（至少包含中文描述）";
  }
  return null;
}

function listRepoFiles(root, stagedOnly) {
  const args = stagedOnly
    ? ["diff", "--cached", "--name-only", "-z", "--diff-filter=ACMR"]
    : ["ls-files", "-z", "--cached", "--others", "--exclude-standard"];
  const raw = execFileSync("git", args, { cwd: root, encoding: "utf8" });
  return raw.split("\0").filter(Boolean);
}

/** 执行完整仓库规范检查并返回违规列表。 */
export function checkRepoHygiene({ root = REPO_ROOT, files = null, stagedOnly = false, homeDir = os.homedir() } = {}) {
  const targetFiles = files ?? listRepoFiles(root, stagedOnly);
  const violations = [];
  let checkedPrompt = false;

  for (const rawPath of targetFiles) {
    const relPath = normalizeRelPath(rawPath);
    violations.push(...checkTrackedPathPolicy(relPath));
    if (BINARY_EXT_RE.test(relPath)) continue;

    let text;
    if (stagedOnly) {
      try {
        const objType = execFileSync("git", ["cat-file", "-t", `:${relPath}`], { cwd: root, encoding: "utf8" }).trim();
        if (objType !== "blob") continue;
        text = execFileSync("git", ["cat-file", "blob", `:${relPath}`], {
          cwd: root,
          encoding: "utf8",
          maxBuffer: 64 * 1024 * 1024,
        });
      } catch {
        continue;
      }
    } else {
      const absPath = join(root, relPath);
      if (!existsSync(absPath)) continue;
      try {
        if (!statSync(absPath).isFile()) continue;
      } catch {
        continue;
      }
      text = readFileSync(absPath, "utf8");
    }

    if (relPath.endsWith(".ps1")) {
      violations.push(...checkPs1Ascii(relPath, text));
    }
    violations.push(...checkRustInnerAllow(relPath, text));
    violations.push(...checkRustNoEprintln(relPath, text));
    violations.push(...checkSensitiveContent(relPath, text, { homeDir }));
    if (relPath === PROMPT_DOC_PATH) {
      violations.push(...checkPromptBudget(text, relPath));
      checkedPrompt = true;
    }
    if (relPath === CHANGELOG_PATH) {
      violations.push(...checkChangelogEntries(text, { knownHeadings: committedChangelogHeadings(root) }));
    }
  }

  if (!stagedOnly && !files && !checkedPrompt) {
    const promptAbs = join(root, PROMPT_DOC_PATH);
    if (existsSync(promptAbs)) {
      violations.push(...checkPromptBudget(readFileSync(promptAbs, "utf8"), PROMPT_DOC_PATH));
    }
  }
  if (!files && existsSync(join(root, "Cargo.toml"))) {
    violations.push(...checkModuleAgentDocs({ root }));
  }
  return violations;
}

function runCli() {
  const args = process.argv.slice(2);
  if (args[0] === "--commit-msg") {
    const msgFile = args[1];
    if (!msgFile) {
      console.error("用法：node scripts/check-repo-hygiene.mjs --commit-msg <file>");
      process.exitCode = 2;
      return;
    }
    const err = checkCommitMessage(readFileSync(msgFile, "utf8"));
    if (err) {
      console.error(`✗ ${err}`);
      process.exitCode = 1;
    }
    return;
  }

  const stagedOnly = args.includes("--staged");
  const violations = checkRepoHygiene({ stagedOnly });
  if (violations.length === 0) {
    console.log(stagedOnly ? "暂存区仓库规范检查通过" : "仓库规范检查通过");
    return;
  }
  for (const v of violations) {
    const loc = v.line ? `${v.file}:${v.line}` : v.file;
    console.error(`✗ ${loc}：${v.reason}`);
  }
  process.exitCode = 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  runCli();
}

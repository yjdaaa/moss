// 源码扫描器：工作区模块、Rust 函数索引、Tauri 命令（generate_handler!）与 MCP 工具（ToolCatalog）。
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const EXTRA_MODULES = ["apps/moss-voice-local", "frontend"];
const WALK_SKIP_DIRS = new Set(["target", "node_modules", "dist", "gen", ".git"]);

export function toPosixPath(p) {
  return String(p).replace(/\\/g, "/");
}

export function walkFiles(rootDir, relDir, predicate, out = []) {
  const absDir = relDir ? join(rootDir, relDir) : rootDir;
  if (!existsSync(absDir)) return out;
  const entries = readdirSync(absDir, { withFileTypes: true }).sort((a, b) =>
    a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
  );
  for (const entry of entries) {
    if (WALK_SKIP_DIRS.has(entry.name)) continue;
    const rel = relDir ? `${relDir}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      walkFiles(rootDir, rel, predicate, out);
    } else if (entry.isFile() && predicate(rel, entry.name)) {
      out.push(rel);
    }
  }
  return out;
}

/** 去掉单行 Rust 代码尾部的 // 注释（保留字符串字面量内的 //，如 "http://..."）。 */
export function stripRustLineComment(line) {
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
    if (ch === "/" && line[i + 1] === "/") return line.slice(0, i);
    if (ch === "'" && line[i + 1] === '"' && line[i + 2] === "'") {
      i += 2;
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
    if (ch === '"') inString = true;
  }
  return line;
}

export function lineNumberAt(text, offset) {
  let line = 1;
  for (let i = 0; i < offset && i < text.length; i += 1) {
    if (text.charCodeAt(i) === 10) line += 1;
  }
  return line;
}

export function findBalancedBlock(text, openBraceIdx, openCh = "{", closeCh = "}") {
  let depth = 0;
  let inString = false;
  for (let i = openBraceIdx; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (ch === "\\") i += 1;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === "/" && text[i + 1] === "/") {
      while (i < text.length && text[i] !== "\n") i += 1;
      continue;
    }
    if (ch === '"') {
      inString = true;
      continue;
    }
    if (ch === openCh) depth += 1;
    else if (ch === closeCh) {
      depth -= 1;
      if (depth === 0) return text.slice(openBraceIdx, i + 1);
    }
  }
  return text.slice(openBraceIdx);
}

/** 扫描工作区模块列表及其一句话职责与 AGENTS.md 位置。 */
export function scanModules(rootDir) {
  const cargoAbs = join(rootDir, "Cargo.toml");
  const members = [];
  if (existsSync(cargoAbs)) {
    const stripped = readFileSync(cargoAbs, "utf8")
      .split(/\r?\n/)
      .map((l) => l.replace(/#.*$/, ""))
      .join("\n");
    const block = stripped.match(/^members\s*=\s*\[([\s\S]*?)\]/m);
    if (block) {
      for (const m of block[1].matchAll(/"([^"]+)"/g)) {
        members.push(toPosixPath(m[1].trim()).replace(/\/+$/, ""));
      }
    }
  }
  for (const extra of EXTRA_MODULES) {
    if (existsSync(join(rootDir, extra)) && !members.includes(extra)) {
      members.push(extra);
    }
  }

  return members.map((modDir) => {
    const agentsFile = `${modDir}/AGENTS.md`;
    const hasAgents = existsSync(join(rootDir, agentsFile));
    return {
      module: modDir,
      description: extractModuleSummary(rootDir, modDir),
      agents_file: hasAgents ? agentsFile : null,
      agents_line: hasAgents ? 1 : null,
    };
  });
}

function cleanMarkdownInline(text) {
  return text
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
}

function firstSentence(text) {
  const clean = cleanMarkdownInline(text);
  const idx = clean.indexOf("。");
  return idx >= 0 ? clean.slice(0, idx) : clean.replace(/[.;；]+$/, "");
}

function extractModuleSummary(rootDir, modDir) {
  const cargoPath = join(rootDir, modDir, "Cargo.toml");
  if (existsSync(cargoPath)) {
    const cargoText = readFileSync(cargoPath, "utf8");
    const descMatch = cargoText.match(/^description\s*=\s*"([^"]+)"/m);
    if (descMatch && descMatch[1].trim()) {
      return firstSentence(descMatch[1]);
    }
  }
  const agentsPath = join(rootDir, modDir, "AGENTS.md");
  if (existsSync(agentsPath)) {
    const lines = readFileSync(agentsPath, "utf8").split(/\r?\n/);
    for (const raw of lines) {
      const trimmed = raw.trim();
      if (!trimmed || trimmed.startsWith("#") || trimmed.startsWith("-")) continue;
      const withoutGlobal = trimmed.replace(/^全局规则见[^。]*。\s*/, "");
      if (withoutGlobal) return firstSentence(withoutGlobal);
    }
  }
  return modDir;
}

export function resolveModuleForFile(relPath, modules) {
  const norm = toPosixPath(relPath);
  let best = null;
  for (const m of modules) {
    if (norm === m.module || norm.startsWith(`${m.module}/`)) {
      if (!best || m.module.length > best.module.length) best = m;
    }
  }
  return best;
}

/** 扫描指定目录下全部非测试 Rust 函数定义：Map<fnName, Array<{file, line, name, doc}>>。 */
export function buildRustFnIndex(rootDir, relDirs) {
  const byName = new Map();
  const byFile = new Map();
  const fnRe = /^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\b/;

  for (const relDir of relDirs) {
    const files = walkFiles(rootDir, relDir, (rel) => rel.endsWith(".rs"));
    for (const rel of files) {
      if (/(?:^|\/)(?:tests\/|tests\.rs$|.*_tests\.rs$)/.test(rel)) continue;
      const text = readFileSync(join(rootDir, rel), "utf8");
      indexRustFunctionsInText(rel, text, fnRe, byName, byFile);
    }
  }
  return { byName, byFile };
}

function indexRustFunctionsInText(rel, text, fnRe, byName, byFile) {
  const lines = text.split(/\r?\n/);
  const fileFns = [];
  let pendingCfgTest = false;
  let inCfgTest = false;
  let cfgDepth = 0;
  let docBuf = [];

  for (let i = 0; i < lines.length; i += 1) {
    const raw = lines[i];
    const trimmed = raw.trim();
    if (trimmed.startsWith("///") || trimmed.startsWith("//!")) {
      if (trimmed.startsWith("///")) {
        docBuf.push(trimmed.replace(/^\/\/\/\s?/, ""));
      }
      continue;
    }
    const code = stripRustLineComment(raw);
    if (!inCfgTest && /^\s*#\[cfg\(\s*(?:all\([^)]*\btest\b[^)]*\)|test)\s*\)\]/.test(code)) {
      const rest = code.replace(/^\s*#\[[^\]]+\]/, "").trim();
      const opens = (rest.match(/\{/g) || []).length;
      const closes = (rest.match(/\}/g) || []).length;
      if (opens > 0) {
        cfgDepth = opens - closes;
        inCfgTest = cfgDepth > 0;
      } else if (!/;\s*$/.test(rest)) {
        pendingCfgTest = true;
      }
      docBuf = [];
      continue;
    }
    if (pendingCfgTest) {
      const opens = (code.match(/\{/g) || []).length;
      const closes = (code.match(/\}/g) || []).length;
      if (opens > 0) {
        cfgDepth = opens - closes;
        inCfgTest = cfgDepth > 0;
        pendingCfgTest = false;
      } else if (/[,;]\s*$/.test(code)) {
        pendingCfgTest = false;
      }
      docBuf = [];
      continue;
    }
    if (inCfgTest) {
      cfgDepth += ((code.match(/\{/g) || []).length) - ((code.match(/\}/g) || []).length);
      if (cfgDepth <= 0) {
        inCfgTest = false;
        cfgDepth = 0;
      }
      docBuf = [];
      continue;
    }

    const m = code.match(fnRe);
    if (m) {
      const entry = {
        file: rel,
        line: i + 1,
        name: m[1],
        doc: docBuf.join(" ").trim(),
      };
      docBuf = [];
      fileFns.push(entry);
      const arr = byName.get(entry.name) ?? [];
      arr.push(entry);
      byName.set(entry.name, arr);
      continue;
    }
    if (trimmed && !trimmed.startsWith("#[")) {
      docBuf = [];
    }
  }
  byFile.set(rel, fileFns);
}

/** 从 apps/desktop/src-tauri/src/lib.rs 的 generate_handler![...] 解析全部 Tauri 命令及其处理函数位置。 */
export function scanTauriCommands(rootDir, fnIndex) {
  const libRel = "apps/desktop/src-tauri/src/lib.rs";
  const libAbs = join(rootDir, libRel);
  if (!existsSync(libAbs)) return [];
  const raw = readFileSync(libAbs, "utf8");
  const idx = raw.indexOf("generate_handler!");
  if (idx < 0) return [];
  const openBracket = raw.indexOf("[", idx);
  if (openBracket < 0) return [];
  const block = findBalancedBlock(raw, openBracket, "[", "]");
  const cleaned = block
    .slice(1, -1)
    .split(/\r?\n/)
    .map(stripRustLineComment)
    .join("\n")
    .replace(/#\[[^\]]*\]/g, "");

  const commands = [];
  for (const token of cleaned.split(",")) {
    const pathExpr = token.trim();
    if (!pathExpr) continue;
    const segs = pathExpr.split("::").map((s) => s.trim()).filter(Boolean);
    const name = segs[segs.length - 1];
    const modName = segs.length > 1 ? segs[segs.length - 2] : null;
    const expectedFile = modName ? `apps/desktop/src-tauri/src/${modName}.rs` : libRel;
    const candidates = fnIndex.byName.get(name) ?? [];
    const hit =
      candidates.find((c) => c.file === expectedFile) ??
      candidates.find((c) => c.file.startsWith("apps/desktop/src-tauri/src/")) ?? {
        file: expectedFile,
        line: lineNumberAt(raw, idx),
        name,
        doc: "",
      };
    commands.push({
      name,
      qualified: pathExpr,
      register_file: libRel,
      register_line: lineNumberAt(raw, raw.indexOf(pathExpr, openBracket)),
      handler_file: hit.file,
      handler_line: hit.line,
      handler_symbol: name,
      handler_doc: hit.doc,
    });
  }
  return commands;
}

/** 从 crates/laser-tools/src/lib.rs 的 ToolCatalog 解析全部 MCP 工具及其分发/执行函数位置。 */
export function scanMcpTools(rootDir, fnIndex) {
  const catalogRel = "crates/laser-tools/src/lib.rs";
  const dispatchRel = "crates/laser-mcp/src/dispatch.rs";
  const goldenRel = "tests/golden/mcp_tools.json";
  const catalogAbs = join(rootDir, catalogRel);
  if (!existsSync(catalogAbs)) return [];
  const catalogText = readFileSync(catalogAbs, "utf8");

  const toolNames = [];
  const devOnly = new Set();
  for (const constName of ["LASER_TOOLS", "DESKTOP_TOOLS"]) {
    const re = new RegExp(`const\\s+${constName}\\s*:\\s*\\[[^\\]]+\\]\\s*=\\s*\\[([\\s\\S]*?)\\];`);
    const m = catalogText.match(re);
    if (m) {
      for (const sm of m[1].matchAll(/"([A-Za-z0-9_]+)"/g)) {
        if (!toolNames.includes(sm[1])) toolNames.push(sm[1]);
      }
    }
  }
  const devBlock = catalogText.match(/pub\s+fn\s+developer_mode\s*\([^)]*\)\s*->\s*Self\s*\{([\s\S]*?)\n\s*\}/);
  if (devBlock) {
    for (const sm of devBlock[1].matchAll(/name:\s*"([A-Za-z0-9_]+)"[\s\S]{0,80}?developer_only:\s*true/g)) {
      devOnly.add(sm[1]);
      if (!toolNames.includes(sm[1])) toolNames.push(sm[1]);
    }
  }

  const goldenDescriptions = new Map();
  const goldenAbs = join(rootDir, goldenRel);
  if (existsSync(goldenAbs)) {
    try {
      const parsed = JSON.parse(readFileSync(goldenAbs, "utf8"));
      for (const t of parsed.tools ?? []) {
        if (t?.name && t?.description) goldenDescriptions.set(t.name, String(t.description));
      }
    } catch {
      // 忽略损坏的黄金样本，仅做说明增强
    }
  }

  const dispatchText = existsSync(join(rootDir, dispatchRel))
    ? readFileSync(join(rootDir, dispatchRel), "utf8")
    : "";
  const dispatchFnIdx = dispatchText.indexOf("fn dispatch_allowed");
  const dispatchStart = dispatchFnIdx >= 0 ? dispatchFnIdx : 0;

  return toolNames.map((name) => {
    const regIdx = catalogText.indexOf(`"${name}"`);
    const registerLine = regIdx >= 0 ? lineNumberAt(catalogText, regIdx) : 1;
    const handlers = [];

    if (dispatchText) {
      const armRe = new RegExp(`"${name}"\\s*=>`);
      const sub = dispatchText.slice(dispatchStart);
      const dm = sub.match(armRe);
      if (dm && dm.index !== undefined) {
        handlers.push({
          file: dispatchRel,
          line: lineNumberAt(dispatchText, dispatchStart + dm.index),
          symbol: "dispatch_allowed",
        });
      }
    }

    const baseStem = name.replace(/_tool$/, "");
    const execCandidates = [
      `execute_${baseStem}`,
      baseStem === "command_execution" ? "execute_command" : null,
    ].filter(Boolean);
    for (const execFn of execCandidates) {
      const hit = (fnIndex.byName.get(execFn) ?? []).find((c) => c.file === catalogRel);
      if (hit) {
        handlers.push({ file: hit.file, line: hit.line, symbol: hit.name });
        break;
      }
    }

    if (handlers.length === 0) {
      handlers.push({ file: catalogRel, line: registerLine, symbol: "ToolCatalog" });
    }

    return {
      name,
      developer_only: devOnly.has(name),
      register_file: catalogRel,
      register_line: registerLine,
      handlers,
      description: goldenDescriptions.get(name) ?? "",
    };
  });
}

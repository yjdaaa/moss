// 交叉引用与契约一致性扫描：关联前端调用位置、相关测试文件（最多列 5 个并注总数）及 --check 差异报告。
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { normalizeRoutePattern } from "./doc-scan.mjs";
import { stripRustLineComment, walkFiles } from "./rust-scan.mjs";

function escapeRegExp(s) {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** 为带 `{param}` 的路由构造可同时匹配字面量、JS `${...}` 模板串与测试具象路径的正则及静态锚点。 */
export function buildRouteMatcher(rawPath) {
  const segs = rawPath.split("/").filter(Boolean);
  let longestStatic = "";
  let curStatic = "";
  const regexParts = [];

  for (const seg of segs) {
    if (/\{[^}]+\}/.test(seg)) {
      if (curStatic.length > longestStatic.length) longestStatic = curStatic;
      curStatic = "";
      const suffix = seg.replace(/^\{[^}]+\}/, "");
      regexParts.push(`(?:\\$\\{[^}]+\\}|[^/"'\`?\\s]+)${escapeRegExp(suffix)}`);
    } else {
      curStatic += `/${seg}`;
      regexParts.push(escapeRegExp(seg));
    }
  }
  if (curStatic.length > longestStatic.length) longestStatic = curStatic;
  const anchor = longestStatic || "/";
  const trailing = rawPath.length > 1 && rawPath.endsWith("/") ? "\\/" : "";
  const pattern = `(?:["'\`]|\\^\\\\/)\\/${regexParts.join("(?:\\\\)?\\/")}${trailing}(?:\\?|["'\`$]|$)`;
  return {
    anchor,
    re: new RegExp(pattern),
  };
}

function stripJsCommentsPerLine(text) {
  const lines = text.split(/\r?\n/);
  const out = [];
  let inBlock = false;
  for (let i = 0; i < lines.length; i += 1) {
    let line = lines[i];
    if (inBlock) {
      const endIdx = line.indexOf("*/");
      if (endIdx < 0) {
        out.push("");
        continue;
      }
      line = line.slice(endIdx + 2);
      inBlock = false;
    }
    const trimmed = line.trim();
    if (trimmed.startsWith("//")) {
      out.push("");
      continue;
    }
    // 剔除单行 /* ... */ 并处理跨行 /* 起始
    line = line.replace(/\/\*[\s\S]*?\*\//g, " ");
    const openIdx = line.indexOf("/*");
    if (openIdx >= 0) {
      const beforeQuote = line.slice(0, openIdx);
      const quoteCount = (beforeQuote.match(/["'`]/g) || []).length;
      if (quoteCount % 2 === 0) {
        line = line.slice(0, openIdx);
        inBlock = true;
      }
    }
    out.push(line);
  }
  return out;
}

function detectHttpMethodHint(lines, idx) {
  const windowText = [
    lines[Math.max(0, idx - 1)] ?? "",
    lines[idx] ?? "",
    lines[Math.min(lines.length - 1, idx + 1)] ?? "",
    lines[Math.min(lines.length - 1, idx + 2)] ?? "",
  ].join(" ");
  const methods = [];
  if (/\bgetJson(?:Fn)?\s*\(|method\s*:\s*["']GET["']/.test(windowText)) methods.push("GET");
  if (
    /\bpostJson(?:Fn|Ref\.current)?\s*\(|\bsendEstopRequest\s*\(|method\s*:\s*["']POST["']/.test(
      windowText,
    )
  ) {
    methods.push("POST");
  }
  if (/\bputJson(?:Fn)?\s*\(|method\s*:\s*["']PUT["']/.test(windowText)) methods.push("PUT");
  if (/\bdeleteJson(?:Fn)?\s*\(|method\s*:\s*["']DELETE["']/.test(windowText)) {
    methods.push("DELETE");
  }
  return methods;
}

/** 扫描 frontend/src 全部源码，返回可复用的前端代码行索引。 */
export function loadFrontendFiles(rootDir) {
  const relFiles = walkFiles(
    rootDir,
    "frontend/src",
    (rel) => rel.endsWith(".js") || rel.endsWith(".jsx"),
  );
  return relFiles.map((file) => {
    const raw = readFileSync(join(rootDir, file), "utf8");
    return {
      file,
      raw,
      rawLines: raw.split(/\r?\n/),
      codeLines: stripJsCommentsPerLine(raw),
    };
  });
}

/** 为全部条目附加前端调用位置 `frontend_callers: [{file, line}]`。 */
export function attachFrontendCallers(entries, frontendFiles) {
  // 统计同路径多方法路由，以便仅在多方法共存时启用方法消歧
  const pathMethodCounts = new Map();
  for (const e of entries) {
    if (e.kind === "http") {
      pathMethodCounts.set(e.path, (pathMethodCounts.get(e.path) ?? 0) + 1);
    }
  }

  for (const entry of entries) {
    const hits = [];
    const contextNotes = [];
    const seen = new Set();
    const addHit = (f, lineIdx) => {
      const line = lineIdx + 1;
      const key = `${f.file}:${line}`;
      if (!seen.has(key)) {
        seen.add(key);
        hits.push({ file: f.file, line });
        if (contextNotes.length < 3) {
          const nearby = f.rawLines
            .slice(Math.max(0, lineIdx - 3), lineIdx + 1)
            .join(" ")
            .trim();
          if (nearby) contextNotes.push(nearby);
        }
      }
    };

    if (entry.kind === "http") {
      const { anchor, re } = buildRouteMatcher(entry.path);
      const multiMethod = (pathMethodCounts.get(entry.path) ?? 0) > 1;
      for (const f of frontendFiles) {
        if (!f.raw.includes(anchor)) continue;
        for (let i = 0; i < f.codeLines.length; i += 1) {
          const line = f.codeLines[i];
          if (!line || !line.includes(anchor)) continue;
          if (!re.test(line)) continue;
          if (multiMethod) {
            const hinted = detectHttpMethodHint(f.codeLines, i);
            if (hinted.length > 0 && !hinted.includes(entry.method)) continue;
          }
          addHit(f, i);
        }
      }
    } else {
      const literalRe = new RegExp(`["'\`]${escapeRegExp(entry.name)}["'\`]`);
      const wrapperSymbols = [];
      for (const f of frontendFiles) {
        if (!f.raw.includes(entry.name)) continue;
        for (let i = 0; i < f.codeLines.length; i += 1) {
          const line = f.codeLines[i];
          if (!line || !literalRe.test(line)) continue;
          addHit(f, i);
          // 识别 voiceApi.js 等前端 API 封装属性：`homeStatus: () => invokeVoice("voice_home_status")`
          const propMatch = line.match(/^\s*([A-Za-z_][A-Za-z0-9_]*)\s*:\s*\(/);
          if (propMatch && f.file.endsWith("voiceApi.js")) {
            wrapperSymbols.push(`voiceApi.${propMatch[1]}`);
          }
        }
      }
      for (const sym of wrapperSymbols) {
        const symRe = new RegExp(`\\b${escapeRegExp(sym)}\\s*\\(`);
        for (const f of frontendFiles) {
          if (!f.raw.includes(sym)) continue;
          for (let i = 0; i < f.codeLines.length; i += 1) {
            if (symRe.test(f.codeLines[i])) addHit(f, i);
          }
        }
      }
    }

    entry.frontend_callers = hits;
    entry.frontend_caller_count = hits.length;
    entry.frontend_context = contextNotes.join(" ");
  }
}

/** 收集仓库内全部测试切片（独立测试文件 + 生产 .rs 文件末尾 #[cfg(test)] 块）。 */
export function loadTestCorpus(rootDir) {
  const corpus = [];
  const isDedicatedRustTest = (rel) =>
    /(?:^|\/)(?:tests\/|benches\/|tests\.rs$|.*_tests?\.rs$)/.test(rel);

  for (const dir of ["crates", "apps"]) {
    const rsFiles = walkFiles(rootDir, dir, (rel) => rel.endsWith(".rs"));
    for (const file of rsFiles) {
      const raw = readFileSync(join(rootDir, file), "utf8");
      if (isDedicatedRustTest(file)) {
        corpus.push({ file, startLine: 1, text: raw });
      } else {
        const m = raw.match(/^\s*#\[cfg\(\s*(?:all\([^)]*\btest\b[^)]*\)|test)\s*\)\]\s*mod\s+/m);
        if (m && m.index !== undefined) {
          const startLine = raw.slice(0, m.index).split("\n").length;
          corpus.push({ file, startLine, text: raw.slice(m.index) });
        }
      }
    }
  }

  for (const [dir, pred] of [
    [
      "frontend/tests",
      (rel) => rel.endsWith(".mjs") || rel.endsWith(".js") || rel.endsWith(".jsx"),
    ],
    [
      "tests",
      (rel) =>
        !rel.startsWith("tests/fixtures/") &&
        (rel.endsWith(".rs") || rel.endsWith(".mjs") || rel.endsWith(".js") || rel.endsWith(".json")),
    ],
    ["scripts/tests", (rel) => rel.endsWith(".mjs")],
  ]) {
    for (const file of walkFiles(rootDir, dir, pred)) {
      corpus.push({
        file,
        startLine: 1,
        text: readFileSync(join(rootDir, file), "utf8"),
      });
    }
  }
  return corpus;
}

/** 为目标条目列表查找相关测试文件（记录总数与前 5 个 `文件:行号`）。 */
export function attachRelatedTests(targetEntries, testCorpus) {
  for (const entry of targetEntries) {
    if (Array.isArray(entry.tests)) continue;
    const matchedFiles = [];
    const seenFiles = new Set();

    let anchor;
    let lineMatcher;
    let methodWord = null;

    if (entry.kind === "http") {
      const built = buildRouteMatcher(entry.path);
      anchor = built.anchor;
      lineMatcher = built.re;
      methodWord = entry.method;
    } else {
      anchor = entry.name;
      const identRe = new RegExp(`(?:["'\`]${escapeRegExp(entry.name)}["'\`]|\\b${escapeRegExp(entry.name)}\\s*\\()`);
      lineMatcher = identRe;
    }

    for (const item of testCorpus) {
      if (seenFiles.has(item.file)) continue;
      if (!item.text.includes(anchor)) continue;
      const lines = item.text.split(/\r?\n/);
      let firstHitLine = null;
      let methodHitLine = null;

      for (let i = 0; i < lines.length; i += 1) {
        const line = lines[i];
        if (!line.includes(anchor)) continue;
        const clean = item.file.endsWith(".rs") ? stripRustLineComment(line) : line;
        if (!lineMatcher.test(clean)) continue;
        const actualLine = item.startLine + i;
        if (firstHitLine === null) firstHitLine = actualLine;
        if (methodWord) {
          const near = [
            lines[Math.max(0, i - 2)] ?? "",
            lines[Math.max(0, i - 1)] ?? "",
            line,
            lines[Math.min(lines.length - 1, i + 1)] ?? "",
          ].join(" ");
          const methodRe = new RegExp(
            `["']${methodWord}["']|\\bhttp_${methodWord.toLowerCase()}\\b|\\b${methodWord.toLowerCase()}Json\\b`,
          );
          if (methodRe.test(near)) {
            methodHitLine = actualLine;
            break;
          }
        } else {
          break;
        }
      }

      const chosenLine = methodHitLine ?? firstHitLine;
      if (chosenLine !== null) {
        seenFiles.add(item.file);
        matchedFiles.push({
          file: item.file,
          line: chosenLine,
          dedicatedTest: item.startLine === 1,
          methodConfirmed: methodHitLine !== null,
          sameModule: entry.module_dir ? item.file.startsWith(`${entry.module_dir}/`) : false,
        });
      }
    }

    matchedFiles.sort((a, b) => {
      if (a.methodConfirmed !== b.methodConfirmed) return a.methodConfirmed ? -1 : 1;
      if (a.dedicatedTest !== b.dedicatedTest) return a.dedicatedTest ? -1 : 1;
      if (a.sameModule !== b.sameModule) return a.sameModule ? -1 : 1;
      return a.file.localeCompare(b.file);
    });

    entry.test_count = matchedFiles.length;
    entry.tests = matchedFiles.slice(0, 5).map(({ file, line }) => ({ file, line }));
  }
}

/** 比对源码接口与契约文档，返回双向差异（--check，只报告不阻断）。 */
export function runContractCheck(index) {
  const inSourceNotInDocs = [];
  const inDocsNotInSource = [];

  const sourceHttpKeys = new Set();
  for (const e of index.entries) {
    if (e.kind === "http") {
      const key = `${e.method} ${normalizeRoutePattern(e.path)}`;
      sourceHttpKeys.add(key);
      if (!index.docIndex.documentedHttp.has(key)) {
        inSourceNotInDocs.push({
          kind: "http",
          name: e.name,
          file: e.handlers[0]?.file ?? e.register_file,
          line: e.handlers[0]?.line ?? e.register_line,
        });
      }
    } else if (e.kind === "tauri") {
      const mentions = (index.docIndex.identMentions.get(e.name) ?? []).filter(
        (m) => !m.isRemovedLine,
      );
      if (mentions.length === 0 && !index.docIndex.documentedTauri.has(e.name)) {
        inSourceNotInDocs.push({
          kind: "tauri",
          name: e.name,
          file: e.handlers[0]?.file ?? e.register_file,
          line: e.handlers[0]?.line ?? e.register_line,
        });
      }
    } else if (e.kind === "mcp") {
      if (!index.docIndex.documentedMcp.has(e.name)) {
        inSourceNotInDocs.push({
          kind: "mcp",
          name: e.name,
          file: e.register_file,
          line: e.register_line,
        });
      }
    }
  }

  for (const [key, docEntry] of index.docIndex.documentedHttp.entries()) {
    if (!sourceHttpKeys.has(key)) {
      inDocsNotInSource.push({
        kind: "http",
        name: `${docEntry.method} ${docEntry.path}`,
        file: docEntry.file,
        line: docEntry.line,
        section: docEntry.section,
      });
    }
  }

  const sourceTauriNames = new Set(
    index.entries.filter((e) => e.kind === "tauri").map((e) => e.name),
  );
  for (const [cmdName, docEntry] of index.docIndex.documentedTauri.entries()) {
    if (!sourceTauriNames.has(cmdName)) {
      inDocsNotInSource.push({
        kind: "tauri",
        name: cmdName,
        file: docEntry.file,
        line: docEntry.line,
        section: docEntry.section,
      });
    }
  }

  const sourceMcpNames = new Set(
    index.entries.filter((e) => e.kind === "mcp").map((e) => e.name),
  );
  for (const [toolName, docEntry] of index.docIndex.documentedMcp.entries()) {
    if (!sourceMcpNames.has(toolName)) {
      inDocsNotInSource.push({
        kind: "mcp",
        name: toolName,
        file: docEntry.file,
        line: docEntry.line,
        section: docEntry.section,
      });
    }
  }

  return {
    in_source_not_in_docs: inSourceNotInDocs,
    in_docs_not_in_source: inDocsNotInSource,
  };
}

// 契约文档扫描器：提取契约章节定位索引与已记录的 HTTP / Tauri / MCP 接口清单。
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  NON_MCP_CATALOG_IDENTS,
  NON_TAURI_CALL_NAMES,
  REMOVAL_LINE_RE,
  extractMethodsFromCell,
  extractPathsFromCell,
  isMossDocRoutePath,
  isTauriContractDocFile,
  lookupHttpContractDoc,
  lookupIdentContractDoc,
  normalizeRoutePattern,
  splitTableCells,
} from "./doc-rules.mjs";
import { walkFiles } from "./rust-scan.mjs";

export { lookupHttpContractDoc, lookupIdentContractDoc, normalizeRoutePattern };

/** 扫描全部契约文档，返回结构化的文档索引与 --check 所需的已记录集合。 */
export function scanContractDocs(rootDir) {
  const indexDoc = "docs/developer/api-contracts.md";
  const shardDocs = walkFiles(
    rootDir,
    "docs/developer/api-contracts",
    (rel) => rel.endsWith(".md"),
  );
  const laserDoc = "docs/laser/README.md";
  const behaviorDocs = [
    ...walkFiles(rootDir, "docs/developer/frontend-behavior", (rel) => rel.endsWith(".md")),
    ...(existsSync(join(rootDir, "docs/developer/feature-glossary.md"))
      ? ["docs/developer/feature-glossary.md"]
      : []),
    ...walkFiles(rootDir, "docs/developer/feature-glossary", (rel) => rel.endsWith(".md")),
  ];

  const contractFiles = [
    ...(existsSync(join(rootDir, indexDoc)) ? [indexDoc] : []),
    ...shardDocs,
    ...(existsSync(join(rootDir, laserDoc)) ? [laserDoc] : []),
  ];

  const httpLocations = new Map();
  const httpPathLocations = new Map();
  const routeTableSummaries = new Map();
  const documentedHttp = new Map();
  const documentedTauri = new Map();
  const identMentions = new Map();
  const documentedMcp = new Map();
  const behaviorKeywords = new Map();

  const recordHttpDoc = (method, rawPath, info, addToCheckSet = true) => {
    const cleanPath = rawPath.split("?")[0];
    if (!isMossDocRoutePath(cleanPath)) return;
    const normPath = normalizeRoutePattern(cleanPath);
    const entry = { ...info, rawPath: cleanPath, normPath };

    const pathArr = httpPathLocations.get(normPath) ?? [];
    pathArr.push(entry);
    httpPathLocations.set(normPath, pathArr);

    if (method) {
      const key = `${method} ${normPath}`;
      const arr = httpLocations.get(key) ?? [];
      arr.push(entry);
      httpLocations.set(key, arr);
      if (addToCheckSet && !documentedHttp.has(key)) {
        documentedHttp.set(key, {
          method,
          path: cleanPath,
          normPath,
          file: info.file,
          line: info.line,
          section: info.section,
        });
      }
    }
  };

  for (const rel of contractFiles) {
    const isIndex = rel === indexDoc;
    const text = readFileSync(join(rootDir, rel), "utf8");
    const lines = text.split(/\r?\n/);
    let fileTitle = "";
    let currentH2 = "";
    let currentSection = "";
    let currentSectionLine = 1;
    let inFence = false;
    let pendingHeadingPaths = [];

    const flushPendingHeadingPaths = (endLine) => {
      if (pendingHeadingPaths.length === 0) return;
      const multiPathHeading = pendingHeadingPaths.length > 1;
      for (const item of pendingHeadingPaths) {
        const normP = normalizeRoutePattern(item.path);
        const alreadyExplicit = [...documentedHttp.keys()].some((k) => k.endsWith(` ${normP}`));
        const sectionSnippet = lines
          .slice(item.line - 1, Math.min(endLine, item.line + 85))
          .join(" ");
        if (multiPathHeading && alreadyExplicit && item.methods.length === 0) {
          recordHttpDoc(
            null,
            item.path,
            {
              file: rel,
              line: item.line,
              section: item.section,
              fileTitle,
              summary: "",
              snippet: sectionSnippet,
              isIndex,
              isHeading: true,
              isDefinition: true,
            },
            false,
          );
          continue;
        }
        if (item.methods.length === 0) {
          const fallbackMethod =
            item.h2.includes("2.") || item.section.startsWith("### 2.")
              ? "GET"
              : item.h2.includes("3.") || item.section.startsWith("### 3.")
                ? "POST"
                : null;
          if (fallbackMethod) item.methods.push(fallbackMethod);
        }
        for (const m of item.methods) {
          recordHttpDoc(m, item.path, {
            file: rel,
            line: item.line,
            section: item.section,
            fileTitle,
            summary: "",
            snippet: sectionSnippet,
            isIndex,
            isHeading: true,
            isDefinition: true,
          });
        }
      }
      pendingHeadingPaths = [];
    };

    for (let i = 0; i < lines.length; i += 1) {
      const line = lines[i];
      const lineNo = i + 1;
      if (/^\s*```/.test(line)) {
        inFence = !inFence;
        continue;
      }
      if (inFence) continue;

      const headingMatch = line.match(/^(#{1,4})\s+(.+)$/);
      if (headingMatch) {
        flushPendingHeadingPaths(i);
        const level = headingMatch[1].length;
        const title = line.trim();
        if (level === 1 && !fileTitle) fileTitle = headingMatch[2].trim();
        if (level === 2) currentH2 = title;
        currentSection = title;
        currentSectionLine = lineNo;

        const explicitPaths = new Set();
        const headingMethodPathRe =
          /`?(GET|POST|PUT|DELETE)(?:\s*\/\s*(GET|POST|PUT|DELETE))*\s+`?(\/[A-Za-z0-9_./{}-]+)`?/g;
        let hm;
        while ((hm = headingMethodPathRe.exec(line)) !== null) {
          const p = hm[3];
          if (!isMossDocRoutePath(p)) continue;
          explicitPaths.add(p);
          const methods = extractMethodsFromCell(hm[0]);
          const snippet = lines.slice(i, Math.min(lines.length, i + 14)).join(" ");
          for (const m of methods) {
            recordHttpDoc(m, p, {
              file: rel,
              line: lineNo,
              section: currentSection,
              fileTitle,
              summary: "",
              snippet,
              isIndex,
              isHeading: true,
              isDefinition: true,
            });
          }
        }

        for (const pm of line.matchAll(/`(\/[A-Za-z0-9_./{}-]+)`/g)) {
          const p = pm[1];
          if (!isMossDocRoutePath(p) || explicitPaths.has(p)) continue;
          pendingHeadingPaths.push({
            path: p,
            line: lineNo,
            section: currentSection,
            h2: currentH2,
            methods: [],
          });
        }
        continue;
      }

      if (pendingHeadingPaths.length === 1) {
        if (/^\s*-\s*`?(GET|POST|PUT|DELETE)`?(?:\s*[：:{]|$)/.test(line)) {
          const m = line.match(/\b(GET|POST|PUT|DELETE)\b/)[1];
          if (!pendingHeadingPaths[0].methods.includes(m)) {
            pendingHeadingPaths[0].methods.push(m);
          }
        } else if (/GET\s*与\s*POST|`GET`\s*与\s*`POST`/.test(line)) {
          for (const m of ["GET", "POST"]) {
            if (!pendingHeadingPaths[0].methods.includes(m)) {
              pendingHeadingPaths[0].methods.push(m);
            }
          }
        }
      }

      const isRemovedLine = REMOVAL_LINE_RE.test(line);

      const cells = splitTableCells(line);
      if (cells && cells.length >= 2) {
        if (isIndex && cells.length >= 3) {
          const methods = extractMethodsFromCell(cells[0]);
          const paths = extractPathsFromCell(cells[1]);
          const summary = cells[2].replace(/`([^`]+)`/g, "$1").trim();
          for (const p of paths) {
            const np = normalizeRoutePattern(p);
            if (summary && !routeTableSummaries.has(np)) routeTableSummaries.set(np, summary);
          }
          if (methods.length > 0 && paths.length > 0) {
            const unambiguous = methods.length === 1 || paths.length === 1;
            for (const p of paths) {
              const docInfo = {
                file: rel,
                line: lineNo,
                section: currentSection,
                fileTitle,
                summary,
                snippet: line,
                isIndex: true,
                isHeading: false,
                isDefinition: true,
              };
              if (unambiguous) {
                for (const m of methods) recordHttpDoc(m, p, docInfo, !isRemovedLine);
              } else {
                recordHttpDoc(null, p, docInfo, false);
              }
            }
          }
        } else {
          const col0Paths = extractPathsFromCell(cells[0]);
          if (col0Paths.length > 0) {
            let methods = extractMethodsFromCell(cells[1]);
            if (methods.length === 0 && cells[0].includes("**POST**")) {
              methods = ["POST"];
            } else if (methods.length === 0 && currentH2.includes("GET 路由")) {
              methods = ["GET"];
            }
            const summary = (cells[2] ?? cells[1] ?? "").replace(/`([^`]+)`/g, "$1").trim();
            for (const p of col0Paths) {
              const np = normalizeRoutePattern(p);
              if (summary && !routeTableSummaries.has(np)) routeTableSummaries.set(np, summary);
              for (const m of methods) {
                recordHttpDoc(
                  m,
                  p,
                  {
                    file: rel,
                    line: lineNo,
                    section: currentSection,
                    fileTitle,
                    summary,
                    snippet: line,
                    isIndex: false,
                    isHeading: false,
                    isDefinition: true,
                  },
                  !isRemovedLine,
                );
              }
            }
          }
        }
      }

      if (!isRemovedLine) {
        const scrubbedUrls = line.replace(/https?:\/\/[^\s)`"']+/g, " ");
        const isDefBullet = /^\s*-\s*(?:\*\*|`)/.test(line);
        const proseRe =
          /(?:HTTP\s+)?`?(GET|POST|PUT|DELETE)(?:\s*\/\s*(GET|POST|PUT|DELETE))*\s+`?(\/(?:api|v1|debug\/v1|xiaozhi|mcp)\/[A-Za-z0-9_./{}-]+|\/preview)`?/g;
        let pm;
        while ((pm = proseRe.exec(scrubbedUrls)) !== null) {
          const p = pm[3].replace(/[.,;:)）]+$/, "");
          if (!isMossDocRoutePath(p)) continue;
          const methods = extractMethodsFromCell(pm[0]);
          const snippet = lines.slice(i, Math.min(lines.length, i + 4)).join(" ");
          for (const m of methods) {
            recordHttpDoc(m, p, {
              file: rel,
              line: lineNo,
              section: currentSection,
              fileTitle,
              summary: "",
              snippet,
              isIndex,
              isHeading: false,
              isDefinition: isDefBullet,
            });
          }
        }
        for (const bare of scrubbedUrls.matchAll(/`(\/(?:api|v1|debug\/v1)\/[A-Za-z0-9_./{}-]+)`/g)) {
          const p = bare[1];
          if (!isMossDocRoutePath(p)) continue;
          recordHttpDoc(
            null,
            p,
            {
              file: rel,
              line: lineNo,
              section: currentSection,
              fileTitle,
              summary: "",
              snippet: line,
              isIndex,
              isHeading: false,
              isDefinition: false,
            },
            false,
          );
        }
      }

      for (const bm of line.matchAll(/`([^`\n]+)`/g)) {
        const rawCode = bm[1].trim();
        for (const tm of rawCode.matchAll(/\b([a-z][a-z0-9_]*_tool)\b/g)) {
          const toolName = tm[1];
          const snippet = lines.slice(Math.max(0, i - 1), Math.min(lines.length, i + 3)).join(" ");
          const arr = identMentions.get(toolName) ?? [];
          arr.push({
            file: rel,
            line: lineNo,
            section: currentSection,
            sectionLine: currentSectionLine,
            fileTitle,
            snippet,
            isIndex,
            isRemovedLine,
          });
          identMentions.set(toolName, arr);
          if (
            !isRemovedLine &&
            !NON_MCP_CATALOG_IDENTS.has(toolName) &&
            !line.includes("仅在 MOSS 内置语音服务注册") &&
            !line.includes("BUILTIN_VOICE_ONLY_TOOLS") &&
            !documentedMcp.has(toolName)
          ) {
            documentedMcp.set(toolName, {
              name: toolName,
              file: rel,
              line: lineNo,
              section: currentSection,
            });
          }
        }

        const callMatch = rawCode.match(/^([a-z][a-z0-9_]{2,})\s*\(/);
        const isTauriCommandContext =
          /^\s*-\s*(?:\*\*[^*]+\*\*[：:\s]*)?`/.test(line) ||
          /(?:Tauri|桌面(?:端)?(?:新增)?|客户端新增|命令与参数|敏感命令)[^。；\n]*`/.test(line);
        if (
          callMatch &&
          isTauriCommandContext &&
          callMatch[1].includes("_") &&
          !NON_TAURI_CALL_NAMES.has(callMatch[1]) &&
          !callMatch[1].endsWith("_tool") &&
          isTauriContractDocFile(rel) &&
          !isRemovedLine
        ) {
          const cmdName = callMatch[1];
          if (!documentedTauri.has(cmdName)) {
            documentedTauri.set(cmdName, {
              name: cmdName,
              file: rel,
              line: lineNo,
              section: currentSection,
            });
          }
        }

        const plainIdent = rawCode.match(/^([a-z][a-z0-9_]{2,})(?:\s*\([\s\S]*\))?$/);
        if (plainIdent && plainIdent[1].includes("_") && !plainIdent[1].endsWith("_tool")) {
          const ident = plainIdent[1];
          const snippet = lines.slice(Math.max(0, i - 1), Math.min(lines.length, i + 4)).join(" ");
          const arr = identMentions.get(ident) ?? [];
          arr.push({
            file: rel,
            line: lineNo,
            section: currentSection,
            sectionLine: currentSectionLine,
            fileTitle,
            snippet,
            isIndex,
            isRemovedLine,
          });
          identMentions.set(ident, arr);
        }
      }
    }
    flushPendingHeadingPaths(lines.length);
  }

  for (const rel of behaviorDocs) {
    const text = readFileSync(join(rootDir, rel), "utf8");
    for (const rawLine of text.split(/\r?\n/)) {
      for (const pm of rawLine.matchAll(/`(\/(?:api|v1|debug\/v1)\/[A-Za-z0-9_./*{}-]+)`/g)) {
        const rawP = pm[1];
        if (rawP.endsWith("/*")) {
          const prefix = rawP.slice(0, -1);
          if (prefix.split("/").filter(Boolean).length < 2) continue;
          const prev = behaviorKeywords.get(prefix) ?? [];
          if (prev.length < 4) prev.push(rawLine.trim());
          behaviorKeywords.set(prefix, prev);
        } else {
          const norm = normalizeRoutePattern(rawP);
          const prev = behaviorKeywords.get(norm) ?? [];
          if (prev.length < 4) prev.push(rawLine.trim());
          behaviorKeywords.set(norm, prev);
        }
      }
    }
  }

  return {
    httpLocations,
    httpPathLocations,
    routeTableSummaries,
    documentedHttp,
    documentedTauri,
    documentedMcp,
    identMentions,
    behaviorKeywords,
  };
}

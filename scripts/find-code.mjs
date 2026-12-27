#!/usr/bin/env node
// 接口 / 命令 / 工具 / 模块实时定位命令（零第三方依赖、不落索引文件、每次现场扫源码）。
// 用法：
//   node scripts/find-code.mjs <关键词…> [--type http|tauri|mcp] [--limit N] [--json]
//   node scripts/find-code.mjs --list [http|tauri|mcp|modules] [--json]
//   node scripts/find-code.mjs --check [--json]
import { existsSync, realpathSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";

import {
  lookupHttpContractDoc,
  lookupIdentContractDoc,
  normalizeRoutePattern,
  scanContractDocs,
} from "./find-code/doc-scan.mjs";
import {
  parseHttpRoutesFromRust,
  scanAllHttpRoutes,
} from "./find-code/http-routes.mjs";
import {
  buildRustFnIndex,
  resolveModuleForFile,
  scanMcpTools,
  scanModules,
  scanTauriCommands,
} from "./find-code/rust-scan.mjs";
import {
  DEFAULT_RESULT_LIMIT,
  damerauLevenshtein,
  formatCheckText,
  formatListText,
  formatSearchText,
  prepareSearchFields,
  searchEntries,
  serializeEntryForJson,
  suggestClosestNames,
} from "./find-code/search-format.mjs";
import {
  attachFrontendCallers,
  attachRelatedTests,
  buildRouteMatcher,
  loadFrontendFiles,
  loadTestCorpus,
  runContractCheck,
} from "./find-code/xref-scan.mjs";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export {
  attachRelatedTests,
  buildRouteMatcher,
  damerauLevenshtein,
  normalizeRoutePattern,
  parseHttpRoutesFromRust,
  runContractCheck,
  searchEntries,
  suggestClosestNames,
};

const LIST_CATEGORIES = new Set(["http", "tauri", "mcp", "modules"]);
const ENTRY_TYPES = new Set(["http", "tauri", "mcp"]);

/** 现场扫描源码与契约文档，构建完整内存索引（默认不预扫全量测试文件，按命中条目惰性加载以保亚秒级延迟）。 */
export function buildCodeIndex(
  rootDir = REPO_ROOT,
  { includeFrontend = true, includeAllTests = false } = {},
) {
  const modules = scanModules(rootDir);
  const fnIndex = buildRustFnIndex(rootDir, [
    "crates/laser-api/src",
    "crates/moss-voice-server/src",
    "crates/moss-voice-host/src",
    "apps/desktop/src-tauri/src",
    "crates/laser-tools/src",
  ]);

  const httpRoutes = scanAllHttpRoutes(rootDir, fnIndex);
  const tauriCommands = scanTauriCommands(rootDir, fnIndex);
  const mcpTools = scanMcpTools(rootDir, fnIndex);
  const docIndex = scanContractDocs(rootDir);

  const entries = [];

  for (const r of httpRoutes) {
    const mod = resolveModuleForFile(r.handler_file, modules);
    const { contractDoc, summary, docSearchText } = lookupHttpContractDoc(
      r.method,
      r.path,
      docIndex,
    );
    entries.push({
      kind: "http",
      name: `${r.method} ${r.path}`,
      method: r.method,
      path: r.path,
      register_file: r.route_file,
      register_line: r.route_line,
      handlers: [
        {
          file: r.handler_file,
          line: r.handler_line,
          symbol: r.handler_symbol,
        },
      ],
      handler_doc: r.handler_doc,
      summary: summary || (r.handler_doc ? r.handler_doc.split("。")[0] : ""),
      contract_doc: contractDoc,
      doc_search_text: docSearchText,
      module_dir: mod?.module ?? null,
      module_description: mod?.description ?? "",
      module_agents: mod?.agents_file
        ? { module: mod.module, file: mod.agents_file, line: mod.agents_line }
        : null,
      frontend_callers: [],
      frontend_caller_count: 0,
      tests: null,
      test_count: 0,
    });
  }

  for (const c of tauriCommands) {
    const mod = resolveModuleForFile(c.handler_file, modules);
    const { contractDoc, docSearchText } = lookupIdentContractDoc(c.name, "tauri", docIndex);
    entries.push({
      kind: "tauri",
      name: c.name,
      method: null,
      path: null,
      register_file: c.register_file,
      register_line: c.register_line,
      handlers: [
        {
          file: c.handler_file,
          line: c.handler_line,
          symbol: c.handler_symbol,
        },
      ],
      handler_doc: c.handler_doc,
      summary: c.handler_doc ? c.handler_doc.split("。")[0] : "",
      contract_doc: contractDoc,
      doc_search_text: docSearchText,
      module_dir: mod?.module ?? null,
      module_description: mod?.description ?? "",
      module_agents: mod?.agents_file
        ? { module: mod.module, file: mod.agents_file, line: mod.agents_line }
        : null,
      frontend_callers: [],
      frontend_caller_count: 0,
      tests: null,
      test_count: 0,
    });
  }

  for (const t of mcpTools) {
    const mod = resolveModuleForFile(t.register_file, modules);
    const { contractDoc, docSearchText } = lookupIdentContractDoc(t.name, "mcp", docIndex);
    const firstSentence = t.description ? t.description.split("。")[0] : "";
    entries.push({
      kind: "mcp",
      name: t.name,
      method: null,
      path: null,
      developer_only: t.developer_only,
      register_file: t.register_file,
      register_line: t.register_line,
      handlers: t.handlers,
      handler_doc: t.description,
      summary: firstSentence,
      contract_doc: contractDoc,
      doc_search_text: `${t.description} ${docSearchText}`.trim(),
      module_dir: mod?.module ?? null,
      module_description: mod?.description ?? "",
      module_agents: mod?.agents_file
        ? { module: mod.module, file: mod.agents_file, line: mod.agents_line }
        : null,
      frontend_callers: [],
      frontend_caller_count: 0,
      tests: null,
      test_count: 0,
    });
  }

  if (includeFrontend) {
    const frontendFiles = loadFrontendFiles(rootDir);
    attachFrontendCallers(entries, frontendFiles);
  }

  for (const entry of entries) {
    prepareSearchFields(entry);
  }

  let testCorpus = null;
  if (includeAllTests) {
    testCorpus = loadTestCorpus(rootDir);
    attachRelatedTests(entries, testCorpus);
  }

  return {
    rootDir,
    modules,
    entries,
    docIndex,
    ensureTestsFor(targetEntries) {
      if (targetEntries.length === 0) return;
      if (!testCorpus) testCorpus = loadTestCorpus(rootDir);
      attachRelatedTests(targetEntries, testCorpus);
    },
  };
}

function usageText() {
  return [
    "用法：",
    "  node scripts/find-code.mjs <关键词…> [--type http|tauri|mcp] [--limit N] [--json]",
    "  node scripts/find-code.mjs --list [http|tauri|mcp|modules] [--json]",
    "  node scripts/find-code.mjs --check [--json]",
  ].join("\n");
}

export function parseCliArgs(argv) {
  let mode = "search";
  let listCategory = null;
  let json = false;
  let help = false;
  let typeFilter = null;
  let limit = DEFAULT_RESULT_LIMIT;
  const keywords = [];

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      help = true;
    } else if (arg === "--json") {
      json = true;
    } else if (arg === "--check") {
      mode = "check";
    } else if (arg === "--list") {
      mode = "list";
      const next = argv[i + 1];
      if (next && !next.startsWith("-")) {
        if (!LIST_CATEGORIES.has(next)) {
          return { error: `未知 --list 类别：${next}（可选 http | tauri | mcp | modules）` };
        }
        listCategory = next;
        i += 1;
      }
    } else if (arg === "--type") {
      const next = argv[i + 1];
      if (!next || !ENTRY_TYPES.has(next)) {
        return { error: `未知 --type 类型：${next ?? ""}（可选 http | tauri | mcp）` };
      }
      typeFilter = next;
      i += 1;
    } else if (arg === "--limit") {
      const n = Number.parseInt(argv[i + 1] ?? "", 10);
      if (!Number.isInteger(n) || n < 1 || n > 500) {
        return { error: "--limit 须为 1..500 的整数" };
      }
      limit = n;
      i += 1;
    } else if (arg.startsWith("-")) {
      return { error: `未知选项：${arg}` };
    } else {
      keywords.push(arg);
    }
  }

  if (!help && mode === "search" && keywords.length === 0) {
    return { error: "请提供至少一个查询关键词，或使用 --list / --check。" };
  }
  return { mode, listCategory, json, help, typeFilter, limit, keywords, error: null };
}

export function runCli(
  argv = process.argv.slice(2),
  { rootDir = REPO_ROOT, log = console.log, error = console.error } = {},
) {
  const t0 = performance.now();
  const parsed = parseCliArgs(argv);
  if (parsed.help) {
    log(usageText());
    return 0;
  }
  if (parsed.error) {
    error(`${parsed.error}\n${usageText()}`);
    return 2;
  }

  if (parsed.mode === "list") {
    const index = buildCodeIndex(rootDir, { includeFrontend: false, includeAllTests: false });
    const elapsedMs = Math.round(performance.now() - t0);
    if (parsed.json) {
      const cats = parsed.listCategory
        ? [parsed.listCategory]
        : ["http", "tauri", "mcp", "modules"];
      const items = [];
      for (const cat of cats) {
        if (cat === "modules") {
          for (const m of index.modules) {
            items.push({
              kind: "module",
              module: m.module,
              description: m.description,
              agents_file: m.agents_file,
              agents_line: m.agents_line,
            });
          }
        } else {
          for (const e of index.entries.filter((it) => it.kind === cat)) {
            items.push({
              kind: e.kind,
              name: e.name,
              method: e.method,
              path: e.path,
              handler: e.handlers[0] ?? null,
              contract_doc: e.contract_doc
                ? {
                    file: e.contract_doc.file,
                    line: e.contract_doc.line,
                    section: e.contract_doc.section,
                  }
                : null,
              module_agents: e.module_agents,
            });
          }
        }
      }
      log(
        JSON.stringify(
          {
            mode: "list",
            category: parsed.listCategory ?? "all",
            elapsed_ms: elapsedMs,
            count: items.length,
            items,
          },
          null,
          2,
        ),
      );
    } else {
      log(formatListText(parsed.listCategory, index.entries, index.modules));
    }
    return 0;
  }

  if (parsed.mode === "check") {
    const index = buildCodeIndex(rootDir, { includeFrontend: false, includeAllTests: false });
    const report = runContractCheck(index);
    const elapsedMs = Math.round(performance.now() - t0);
    if (parsed.json) {
      log(
        JSON.stringify(
          {
            mode: "check",
            elapsed_ms: elapsedMs,
            ...report,
          },
          null,
          2,
        ),
      );
    } else {
      log(formatCheckText(report, elapsedMs));
    }
    // 契约核查只报告，退出码恒为 0
    return 0;
  }

  const index = buildCodeIndex(rootDir, { includeFrontend: true, includeAllTests: false });
  const { keywords, hits } = searchEntries(index.entries, parsed.keywords, {
    typeFilter: parsed.typeFilter,
  });
  const shown = hits.slice(0, parsed.limit);
  index.ensureTestsFor(shown);
  const suggestions = hits.length === 0 ? suggestClosestNames(index.entries, keywords, 3) : [];
  const elapsedMs = Math.round(performance.now() - t0);

  if (parsed.json) {
    log(
      JSON.stringify(
        {
          mode: "search",
          keywords,
          elapsed_ms: elapsedMs,
          total: hits.length,
          shown: shown.length,
          truncated: hits.length > shown.length,
          remaining: Math.max(0, hits.length - shown.length),
          suggestions,
          results: shown.map(serializeEntryForJson),
        },
        null,
        2,
      ),
    );
  } else {
    log(
      formatSearchText(
        {
          keywords,
          total: hits.length,
          shown,
          suggestions,
          elapsedMs,
        },
        parsed.limit,
      ),
    );
  }
  return 0;
}

if (
  process.argv[1] &&
  existsSync(process.argv[1]) &&
  realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
) {
  const code = runCli();
  if (code !== 0) process.exitCode = code;
}

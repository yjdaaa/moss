// 检索评分、近似建议（无命中给 3 个最接近名称）与文本 / JSON 输出格式化。

export const DEFAULT_RESULT_LIMIT = 10;

function normalizeLoose(str) {
  return String(str).toLowerCase().replace(/[-_/]+/g, "_");
}

function escapeRegExp(s) {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** 统计关键词在文本中的正向命中次数（剔除“无<词> / 不用<词> / 不读<词> / 不占…<词> / 不挤占…<词>”等否定修饰）。 */
function countPositiveOccurrences(text, kw) {
  if (!text || !text.includes(kw)) return 0;
  let cleaned = text;
  if (/[\u4e00-\u9fff]/.test(kw)) {
    const negRe = new RegExp(
      `(?:无|不用|不使用|不读|不会使用|不占|不挤占[^，。；\\s]{0,8})${escapeRegExp(kw)}`,
      "g",
    );
    cleaned = cleaned.replace(negRe, " ");
  }
  let count = 0;
  let idx = 0;
  while ((idx = cleaned.indexOf(kw, idx)) !== -1) {
    count += 1;
    idx += kw.length;
  }
  return count;
}

/** 计算单个关键词在条目上的相关性得分（不匹配返回 0）。 */
function scoreKeywordOnEntry(entry, rawKw) {
  const kw = rawKw.toLowerCase();
  const looseKw = normalizeLoose(kw);
  const nameLower = entry.name.toLowerCase();
  const pathLower = (entry.path ?? entry.name).toLowerCase();
  const looseName = normalizeLoose(entry.name);

  let score = 0;
  if (nameLower === kw || pathLower === kw) {
    score += 220;
  } else if (nameLower.includes(kw)) {
    const segExact = pathLower.split(/[/_-]+/).includes(kw);
    score += segExact ? 130 : 100;
  } else if (looseKw.length >= 3 && looseName.includes(looseKw)) {
    score += 75;
  }

  if (countPositiveOccurrences(entry.summaryLower, kw) > 0) score += 55;
  if (countPositiveOccurrences(entry.sectionLower, kw) > 0) score += 45;
  if (countPositiveOccurrences(entry.handlerLower, kw) > 0) score += 26;
  const docCount = countPositiveOccurrences(entry.docBodyLower, kw);
  if (docCount > 0) {
    score += 16 + Math.min(28, (docCount - 1) * 7);
  }
  if (countPositiveOccurrences(entry.frontendLower, kw) > 0) score += 12;
  if (entry.moduleLower.includes(kw)) score += 6;

  return score;
}

/** 为条目预构建小写检索缓存字段。 */
export function prepareSearchFields(entry) {
  entry.summaryLower = (entry.summary ?? "").toLowerCase();
  entry.sectionLower = (entry.contract_doc?.section ?? "").toLowerCase();
  entry.handlerLower = [
    ...entry.handlers.map((h) => `${h.file} ${h.symbol ?? ""}`),
    entry.handler_doc ?? "",
  ]
    .join(" ")
    .toLowerCase();
  entry.docBodyLower = (entry.doc_search_text ?? "").toLowerCase();
  entry.frontendLower = [
    ...(entry.frontend_callers ?? []).map((c) => c.file),
    entry.frontend_context ?? "",
  ]
    .join(" ")
    .toLowerCase();
  entry.moduleLower = `${entry.module_dir ?? ""} ${entry.module_description ?? ""}`.toLowerCase();
}

/** 多词同时匹配（大小写不敏感，支持中文匹配契约标题与说明）。 */
export function searchEntries(entries, rawKeywords, { typeFilter = null } = {}) {
  const keywords = rawKeywords
    .flatMap((k) => String(k).trim().split(/\s+/))
    .filter(Boolean);

  const pool = typeFilter ? entries.filter((e) => e.kind === typeFilter) : entries;
  const scored = [];

  for (const entry of pool) {
    let total = 0;
    let allMatched = true;
    for (const kw of keywords) {
      const s = scoreKeywordOnEntry(entry, kw);
      if (s <= 0) {
        allMatched = false;
        break;
      }
      total += s;
    }
    if (allMatched) {
      scored.push({ entry, score: total });
    }
  }

  const kindOrder = { http: 0, tauri: 1, mcp: 2 };
  scored.sort((a, b) => {
    if (b.score !== a.score) return b.score - a.score;
    const ka = kindOrder[a.entry.kind] ?? 9;
    const kb = kindOrder[b.entry.kind] ?? 9;
    if (ka !== kb) return ka - kb;
    return a.entry.name.localeCompare(b.entry.name);
  });

  return {
    keywords,
    hits: scored.map((s) => s.entry),
  };
}

/** Damerau-Levenshtein 编辑距离（支持相邻字符对调拼写错误，如 actoin -> action）。 */
export function damerauLevenshtein(a, b) {
  const m = a.length;
  const n = b.length;
  if (m === 0) return n;
  if (n === 0) return m;
  const dp = Array.from({ length: m + 1 }, () => new Uint16Array(n + 1));
  for (let i = 0; i <= m; i += 1) dp[i][0] = i;
  for (let j = 0; j <= n; j += 1) dp[0][j] = j;

  for (let i = 1; i <= m; i += 1) {
    for (let j = 1; j <= n; j += 1) {
      const cost = a[i - 1] === b[j - 1] ? 0 : 1;
      let best = Math.min(dp[i - 1][j] + 1, dp[i][j - 1] + 1, dp[i - 1][j - 1] + cost);
      if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) {
        best = Math.min(best, dp[i - 2][j - 2] + 1);
      }
      dp[i][j] = best;
    }
  }
  return dp[m][n];
}

function bigramDice(a, b) {
  if (a.length < 2 || b.length < 2) return a === b ? 1 : 0;
  const gramsA = new Map();
  for (let i = 0; i < a.length - 1; i += 1) {
    const g = a.slice(i, i + 2);
    gramsA.set(g, (gramsA.get(g) ?? 0) + 1);
  }
  let inter = 0;
  for (let i = 0; i < b.length - 1; i += 1) {
    const g = b.slice(i, i + 2);
    const cnt = gramsA.get(g) ?? 0;
    if (cnt > 0) {
      inter += 1;
      gramsA.set(g, cnt - 1);
    }
  }
  return (2 * inter) / (a.length - 1 + (b.length - 1));
}

function stringSimilarity(query, candidate) {
  const q = query.toLowerCase();
  const c = candidate.toLowerCase();
  if (!q || !c) return 0;
  if (q === c) return 1;
  const maxLen = Math.max(q.length, c.length);
  const editSim = 1 - damerauLevenshtein(q, c) / maxLen;
  const dice = bigramDice(q, c);
  return editSim * 0.65 + dice * 0.35;
}

/** 没有命中时，给出 3 个最接近的名称。 */
export function suggestClosestNames(entries, keywords, count = 3) {
  const joinedQuery = keywords.join(" ").toLowerCase().trim();
  if (!joinedQuery) return [];
  const normQuery = joinedQuery.replace(/^(get|post|put|delete)\s+/i, "");

  const candidates = [];
  const seenNames = new Set();

  for (const entry of entries) {
    if (seenNames.has(entry.name)) continue;
    seenNames.add(entry.name);

    const tokens = new Set([entry.name.toLowerCase()]);
    if (entry.path) {
      tokens.add(entry.path.toLowerCase());
      for (const seg of entry.path.split("/").filter((s) => s && !s.startsWith("{"))) {
        tokens.add(seg.toLowerCase());
      }
    }
    for (const part of entry.name.toLowerCase().split(/[\s/]+/)) {
      if (part.length >= 3) tokens.add(part);
    }
    // 复合段滑窗（如 safe-action / voice_home）
    const subWords = (entry.path ?? entry.name)
      .toLowerCase()
      .split(/[/_-]+/)
      .filter((w) => w && !w.startsWith("{"));
    for (let i = 0; i < subWords.length; i += 1) {
      tokens.add(subWords[i]);
      if (i + 1 < subWords.length) {
        tokens.add(`${subWords[i]}-${subWords[i + 1]}`);
        tokens.add(`${subWords[i]}_${subWords[i + 1]}`);
      }
    }

    let bestScore = stringSimilarity(joinedQuery, entry.name);
    for (const tok of tokens) {
      const s = stringSimilarity(normQuery, tok);
      if (s > bestScore) bestScore = s;
    }
    if (entry.summary) {
      const sumScore = bigramDice(normQuery, entry.summary.toLowerCase()) * 0.85;
      if (sumScore > bestScore) bestScore = sumScore;
    }

    candidates.push({ name: entry.name, score: bestScore });
  }

  candidates.sort((a, b) => (b.score !== a.score ? b.score - a.score : a.name.localeCompare(b.name)));
  return candidates.slice(0, count).map((c) => c.name);
}

function kindBadge(entry) {
  if (entry.kind === "http") {
    if (entry.path?.startsWith("/debug/")) return "HTTP·调试";
    if (entry.path?.startsWith("/xiaozhi/") || entry.path?.startsWith("/mcp/")) return "HTTP·语音";
    return "HTTP";
  }
  if (entry.kind === "tauri") return "Tauri";
  if (entry.kind === "mcp") return "MCP";
  return entry.kind.toUpperCase();
}

export function serializeEntryForJson(entry) {
  return {
    kind: entry.kind,
    badge: kindBadge(entry),
    name: entry.name,
    method: entry.method ?? null,
    path: entry.path ?? null,
    summary: entry.summary || null,
    handlers: entry.handlers.map((h) => ({
      file: h.file,
      line: h.line,
      symbol: h.symbol ?? null,
    })),
    frontend_callers: entry.frontend_callers ?? [],
    frontend_caller_count: entry.frontend_caller_count ?? 0,
    contract_doc: entry.contract_doc
      ? {
          file: entry.contract_doc.file,
          line: entry.contract_doc.line,
          section: entry.contract_doc.section,
        }
      : null,
    tests: entry.tests ?? [],
    test_count: entry.test_count ?? 0,
    module_agents: entry.module_agents ?? null,
  };
}

export function formatSearchText(
  { keywords, total, shown, suggestions, elapsedMs },
  limit = DEFAULT_RESULT_LIMIT,
) {
  const lines = [];
  if (total === 0) {
    lines.push(`未找到同时匹配 [${keywords.join(", ")}] 的接口（耗时 ${elapsedMs} ms）。`);
    if (suggestions.length > 0) {
      lines.push(`最接近的 3 个名称：${suggestions.join(" 、 ")}`);
    }
    return lines.join("\n");
  }

  lines.push(
    `命中 ${total} 条（显示 ${shown.length} 条，耗时 ${elapsedMs} ms）：`,
  );

  for (let i = 0; i < shown.length; i += 1) {
    const e = shown[i];
    const sumSuffix = e.summary ? ` — ${e.summary.slice(0, 64)}${e.summary.length > 64 ? "…" : ""}` : "";
    lines.push(`\n[${i + 1}/${total}] [${kindBadge(e)}] ${e.name}${sumSuffix}`);

    const handlerStr = e.handlers
      .map((h) => (h.symbol ? `${h.file}:${h.line} (${h.symbol})` : `${h.file}:${h.line}`))
      .join(", ");
    lines.push(`  后端处理: ${handlerStr}`);

    const callers = e.frontend_callers ?? [];
    if (callers.length === 0) {
      lines.push("  前端调用: 无");
    } else {
      const shownCallers = callers.slice(0, 5).map((c) => `${c.file}:${c.line}`).join(", ");
      const moreNote =
        callers.length > 5 ? `（共 ${callers.length} 处，列前 5 处）` : `（共 ${callers.length} 处）`;
      lines.push(`  前端调用: ${shownCallers}${moreNote}`);
    }

    if (e.contract_doc) {
      lines.push(
        `  契约文档: ${e.contract_doc.file}:${e.contract_doc.line} (${e.contract_doc.section})`,
      );
    } else {
      lines.push("  契约文档: 未登记（可运行 --check 核查）");
    }

    const tests = e.tests ?? [];
    const testTotal = e.test_count ?? tests.length;
    if (testTotal === 0) {
      lines.push("  相关测试: 无（共 0 个）");
    } else {
      const testStr = tests.map((t) => `${t.file}:${t.line}`).join(", ");
      const testNote =
        testTotal > tests.length
          ? `（共 ${testTotal} 个，列前 ${tests.length} 个）`
          : `（共 ${testTotal} 个）`;
      lines.push(`  相关测试: ${testStr}${testNote}`);
    }

    if (e.module_agents?.file) {
      lines.push(`  模块规则: ${e.module_agents.file}:${e.module_agents.line}`);
    } else {
      lines.push("  模块规则: AGENTS.md:1");
    }
  }

  if (total > limit) {
    lines.push(
      `\n还有 ${total - limit} 条未显示；可追加更具体的路径段/功能词缩小范围（例如：node scripts/find-code.mjs ${keywords.join(" ")} <子词>），或加 --type http|tauri|mcp 过滤类型。`,
    );
  }
  return lines.join("\n");
}

export function formatListText(category, entries, modules) {
  const lines = [];
  const cats = category ? [category] : ["http", "tauri", "mcp", "modules"];
  for (const cat of cats) {
    if (cat === "modules") {
      for (const m of modules) {
        const ruleLoc = m.agents_file ? `${m.agents_file}:${m.agents_line}` : "无 AGENTS.md";
        lines.push(`[MODULE] ${m.module} — ${m.description} (${ruleLoc})`);
      }
    } else {
      for (const e of entries.filter((item) => item.kind === cat)) {
        const h = e.handlers[0];
        const hLoc = h ? `${h.file}:${h.line}` : `${e.register_file}:${e.register_line}`;
        const docLoc = e.contract_doc ? ` | 契约 ${e.contract_doc.file}:${e.contract_doc.line}` : "";
        lines.push(`[${kindBadge(e)}] ${e.name} -> ${hLoc}${docLoc}`);
      }
    }
  }
  return lines.join("\n");
}

export function formatCheckText(report, elapsedMs) {
  const { in_source_not_in_docs: srcOnly, in_docs_not_in_source: docOnly } = report;
  const lines = [
    `契约一致性核查完成（耗时 ${elapsedMs} ms）：源码有而契约文档未写 ${srcOnly.length} 项，契约文档写了而源码未见 ${docOnly.length} 项。`,
  ];
  lines.push("\n=== 源码里有、契约文档里没写 ===");
  if (srcOnly.length === 0) {
    lines.push("（无）");
  } else {
    for (const item of srcOnly) {
      lines.push(`- [${item.kind.toUpperCase()}] ${item.name} (${item.file}:${item.line})`);
    }
  }
  lines.push("\n=== 契约文档写了、源码里没有 ===");
  if (docOnly.length === 0) {
    lines.push("（无）");
  } else {
    for (const item of docOnly) {
      const sec = item.section ? ` ${item.section}` : "";
      lines.push(`- [${item.kind.toUpperCase()}] ${item.name} (${item.file}:${item.line}${sec})`);
    }
  }
  return lines.join("\n");
}

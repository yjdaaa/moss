/**
 * 搜索关键词拆分、匹配与高亮片段切分（纯函数，不拼接 HTML）。
 */

export function normalizeSearchTokens(query) {
  const raw = String(query ?? "").trim().toLowerCase();
  if (!raw) return [];
  const parts = raw.split(/\s+/).filter(Boolean);
  return [...new Set(parts)];
}

export function matchesSearchQuery(fields, query) {
  const tokens = normalizeSearchTokens(query);
  if (tokens.length === 0) return true;
  const haystack = (Array.isArray(fields) ? fields : [fields])
    .filter((v) => v != null && v !== "")
    .map((v) => String(v).toLowerCase())
    .join(" ");
  return tokens.every((tok) => haystack.includes(tok));
}

/**
 * 将文本切分为普通/高亮片段，支持多词与大小写不敏感匹配，自动合并重叠区间。
 * @returns {Array<{ text: string, match: boolean }>}
 */
export function splitHighlightParts(text, query) {
  const str = String(text ?? "");
  if (!str) return [];
  const tokens = normalizeSearchTokens(query);
  if (tokens.length === 0) return [{ text: str, match: false }];

  const lower = str.toLowerCase();
  const ranges = [];
  for (const tok of tokens) {
    let pos = 0;
    while (pos < lower.length) {
      const idx = lower.indexOf(tok, pos);
      if (idx === -1) break;
      ranges.push([idx, idx + tok.length]);
      pos = idx + tok.length;
    }
  }
  if (ranges.length === 0) return [{ text: str, match: false }];

  ranges.sort((a, b) => (a[0] !== b[0] ? a[0] - b[0] : b[1] - a[1]));
  const merged = [];
  for (const [start, end] of ranges) {
    const last = merged[merged.length - 1];
    if (last && start <= last[1]) {
      if (end > last[1]) last[1] = end;
    } else {
      merged.push([start, end]);
    }
  }

  const out = [];
  let cursor = 0;
  for (const [start, end] of merged) {
    if (start > cursor) {
      out.push({ text: str.slice(cursor, start), match: false });
    }
    out.push({ text: str.slice(start, end), match: true });
    cursor = end;
  }
  if (cursor < str.length) {
    out.push({ text: str.slice(cursor), match: false });
  }
  return out;
}

// 契约文档解析常量、路由参数规范化与最优章节匹配规则。

// 文档正文中提及的外部第三方上游路径（OpenRouter / TypeSafe / Home Assistant / Ollama / NewsNow / ElevenLabs 等），不属 MOSS 自身接口。
export const EXTERNAL_UPSTREAM_PATHS = new Set([
  "/v1/models",
  "/v1/systemone",
  "/v1/listen",
  "/v1/speak",
  "/v1/search",
  "/v1/chat/completions",
  "/v1/audio/speech",
  "/v1/text-to-speech",
  "/v1/voices",
  "/v1beta",
  "/v1beta/models",
  "/api/states",
  "/api/tags",
  "/api/show",
  "/api/s",
  "/api/v1",
  "/api/v1/retrieval",
  "/api/alpha/decisions",
  "/api/open/search/v2",
]);

export const REMOVAL_LINE_RE =
  /已于[^。；\n]*下线|已下线|下线删除|已不再|移除\s*`?(?:GET|POST|PUT|DELETE|\s)*\/|删除\s*`?[a-z0-9_]+_tool|都没有\s*`?\/|一律\s*404（A-68）/;

export const NON_MCP_CATALOG_IDENTS = new Set([
  "core_tool",
  "has_camera_tool",
  "external_tool",
  "expected_tool",
  "voice_timer_tool",
  "camera_look_tool",
]);

export const NON_TAURI_CALL_NAMES = new Set([
  "play_music",
  "get_weather",
  "get_lunar",
  "get_news",
  "web_search",
  "search_rag",
  "camera_frame",
  "diagnostics_bundle",
  "capture_jpeg",
  "inspect_slot_binding",
  "requires_no_token_plan_for",
  "compact_stale_history",
  "audit_client",
  "window_is_trusted_main",
  "is_trusted_mobile_main",
  "require_private_settings_window",
  "require_main_window",
  "require_status_window",
  "require_trusted_app_window",
  "require_window_lifecycle_access",
  "require_operator_settings_access",
]);

/** 判断契约分片是否承载 Tauri 桌面命令定义（覆盖 desktop-commands 及拆分前后的语音契约分片）。 */
export function isTauriContractDocFile(rel) {
  return /\/(?:desktop-commands|voice-xiaozhi|voice-capabilities|voice-device-ota|v1-auth-and-approvals|voice-diagnostics|voice-debug-api)\.md$/.test(
    rel,
  );
}

/** 将路由路径规范化以便源码与文档比对（动态段 `{id}` / `{token}.bin` 归一为 `{*}`）。 */
export function normalizeRoutePattern(rawPath) {
  const clean = String(rawPath).split("?")[0].trim();
  if (!clean.startsWith("/")) return clean;
  const trailingSlash = clean.length > 1 && clean.endsWith("/");
  const segs = clean
    .split("/")
    .filter((s, idx) => !(idx === 0 && s === ""))
    .filter((s) => s.length > 0)
    .map((seg) => (/\{[^}]+\}|<[^>]+>/.test(seg) ? "{*}" : seg));
  return `/${segs.join("/")}${trailingSlash ? "/" : ""}`;
}

export function isMossDocRoutePath(p) {
  if (!p || !p.startsWith("/")) return false;
  const clean = p.split("?")[0];
  if (clean.includes("*") || clean.includes("…") || clean.includes("...")) return false;
  if (/\{[^}]*,[^}]*\}/.test(clean)) return false;
  if (EXTERNAL_UPSTREAM_PATHS.has(clean)) return false;
  return (
    clean === "/preview" ||
    clean.startsWith("/api/") ||
    clean.startsWith("/v1/") ||
    clean.startsWith("/debug/v1/") ||
    clean.startsWith("/xiaozhi/") ||
    clean.startsWith("/mcp/")
  );
}

export function splitTableCells(line) {
  const trimmed = line.trim();
  if (!trimmed.startsWith("|") || !trimmed.endsWith("|")) return null;
  const cells = trimmed
    .slice(1, -1)
    .split("|")
    .map((c) => c.trim());
  if (cells.every((c) => /^[-:\s]+$/.test(c))) return null;
  return cells;
}

export function extractMethodsFromCell(cellText) {
  const methods = [];
  for (const m of cellText.matchAll(/\b(GET|POST|PUT|DELETE|PATCH)\b/g)) {
    if (!methods.includes(m[1])) methods.push(m[1]);
  }
  return methods;
}

export function extractPathsFromCell(cellText) {
  const paths = [];
  let lastDirPrefix = null;
  for (const m of cellText.matchAll(/`([^`]+)`/g)) {
    const token = m[1].trim().split("?")[0];
    if (token.startsWith("/")) {
      if (isMossDocRoutePath(token) && !paths.includes(token)) {
        paths.push(token);
      }
      const slashIdx = token.lastIndexOf("/");
      if (slashIdx > 0 && !token.includes("*")) {
        lastDirPrefix = token.slice(0, slashIdx + 1);
      }
    } else if (lastDirPrefix && /^[a-z0-9][a-z0-9_-]*$/.test(token)) {
      const expanded = `${lastDirPrefix}${token}`;
      if (isMossDocRoutePath(expanded) && !paths.includes(expanded)) {
        paths.push(expanded);
      }
    }
  }
  return paths;
}

/** 为单条 HTTP 路由选择最精确的契约文档章节定位。 */
export function lookupHttpContractDoc(method, path, docIndex) {
  const normPath = normalizeRoutePattern(path);
  const exactKey = `${method} ${normPath}`;
  const exactList = (docIndex.httpLocations.get(exactKey) ?? []).map((c) => ({
    ...c,
    exactMethod: true,
  }));
  const pathList = (docIndex.httpPathLocations.get(normPath) ?? []).map((c) => ({
    ...c,
    exactMethod: false,
  }));
  const candidates = [...exactList, ...pathList];
  const summary = docIndex.routeTableSummaries.get(normPath) ?? "";
  let extraText = "";
  for (const [k, lines] of docIndex.behaviorKeywords.entries()) {
    if (k.endsWith("/") ? normPath.startsWith(k) : normPath === k) {
      extraText += ` ${lines.join(" ")}`;
    }
  }

  if (candidates.length === 0) {
    return { contractDoc: null, summary, docSearchText: extraText.trim() };
  }

  const sorted = [...candidates].sort((a, b) => {
    if (a.isIndex !== b.isIndex) return a.isIndex ? 1 : -1;
    if (a.isHeading !== b.isHeading) return a.isHeading ? -1 : 1;
    const aDef = Boolean(a.isDefinition);
    const bDef = Boolean(b.isDefinition);
    if (aDef !== bDef) return aDef ? -1 : 1;
    if (a.exactMethod !== b.exactMethod) return a.exactMethod ? -1 : 1;
    return a.line - b.line;
  });
  const best = sorted[0];
  const seenLines = new Set();
  const snippets = sorted
    .filter((c) => {
      if (c.isIndex) return false;
      const k = `${c.file}:${c.line}`;
      if (seenLines.has(k)) return false;
      seenLines.add(k);
      return true;
    })
    .slice(0, 4)
    .map((c) => c.snippet)
    .join(" ");

  return {
    contractDoc: {
      file: best.file,
      line: best.line,
      section: best.section,
      fileTitle: best.fileTitle,
    },
    summary: summary || best.summary || "",
    docSearchText: `${summary} ${best.section} ${snippets} ${extraText}`.trim(),
  };
}

/** 为 Tauri 命令或 MCP 工具选择最精确的契约文档章节定位。 */
export function lookupIdentContractDoc(name, kind, docIndex) {
  const mentions = (docIndex.identMentions.get(name) ?? []).filter((m) => !m.isRemovedLine);
  if (mentions.length === 0) {
    return { contractDoc: null, docSearchText: "" };
  }
  const preferredFilePrefix =
    kind === "mcp" ? "docs/laser/README.md" : "docs/developer/api-contracts/";
  const sorted = [...mentions].sort((a, b) => {
    const aPref = a.file.startsWith(preferredFilePrefix) ? 0 : 1;
    const bPref = b.file.startsWith(preferredFilePrefix) ? 0 : 1;
    if (aPref !== bPref) return aPref - bPref;
    if (a.isIndex !== b.isIndex) return a.isIndex ? 1 : -1;
    return a.line - b.line;
  });
  const best = sorted[0];
  const snippets = sorted
    .slice(0, 2)
    .map((m) => m.snippet)
    .join(" ");
  return {
    contractDoc: {
      file: best.file,
      line: best.line,
      section: best.section,
      fileTitle: best.fileTitle,
    },
    docSearchText: `${best.section} ${snippets}`.trim(),
  };
}

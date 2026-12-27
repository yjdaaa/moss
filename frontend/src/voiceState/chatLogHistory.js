/**
 * 语音对话记录的长期保存（2026-12-04 n213）：保留时长档位、占用与统计文案、导出（JSON / Markdown）、
 * 危险操作确认文案，以及“实时状态切片 + 后端分页”合并用的纯函数。组件 `LiveDebugTraces.jsx` 只管渲染与调用。
 */
import { formatTraceBytes } from "../shared/lib/formatBytes.js";

/** 保留时长档位：`days` 为 0 表示永久（与 `settings.json` 的 `history_retention_days` 一致）。 */
export const CHAT_LOG_RETENTION_OPTIONS = [
  { days: 0, label: "永久" },
  { days: 365, label: "1 年" },
  { days: 90, label: "90 天" },
  { days: 30, label: "30 天" },
];

/** 读不懂的取值一律按永久处理，绝不显示成会删数据的档位。 */
export function normalizeRetentionDays(value) {
  const days = Number(value);
  return CHAT_LOG_RETENTION_OPTIONS.some((option) => option.days === days) ? days : 0;
}

export function retentionLabel(days) {
  return CHAT_LOG_RETENTION_OPTIONS.find((option) => option.days === normalizeRetentionDays(days))?.label ?? "永久";
}

function pad(n) {
  return String(n).padStart(2, "0");
}

/** 毫秒时间戳 → 本地 `YYYY-MM-DD`；无效返回空串。 */
export function formatLocalDate(ms) {
  const value = Number(ms);
  if (!Number.isFinite(value) || value <= 0) return "";
  const d = new Date(value);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** 毫秒时间戳 → 本地 `YYYY-MM-DD HH:mm:ss`。 */
export function formatLocalDateTime(ms) {
  const value = Number(ms);
  if (!Number.isFinite(value) || value <= 0) return "";
  const d = new Date(value);
  return `${formatLocalDate(value)} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

/** “共 N 条 · 占 X MB · 最早 YYYY-MM-DD”：占用 = 文字库估算 + 过程记录与录音。 */
export function chatLogStatsText(stats) {
  if (!stats) return "";
  const count = Number(stats.count) || 0;
  if (count === 0) return "还没有对话记录";
  const bytes = (Number(stats.approx_bytes) || 0) + (Number(stats.trace?.bytes) || 0);
  const oldest = formatLocalDate(stats.oldest_at_ms);
  return `共 ${count} 条 · 占 ${formatTraceBytes(bytes)}${oldest ? ` · 最早 ${oldest}` : ""}`;
}

/** 占用明细：文字与过程记录（录音）分开写，让用户知道大头在哪。 */
export function chatLogStatsDetail(stats) {
  if (!stats) return "";
  const text = formatTraceBytes(Number(stats.approx_bytes) || 0);
  const traceBytes = Number(stats.trace?.bytes) || 0;
  if (!traceBytes) return `其中文字约 ${text}，没有过程记录与录音。`;
  return `其中文字约 ${text}，过程记录与录音 ${formatTraceBytes(traceBytes)}（${Number(stats.trace?.days) || 0} 天）。`;
}

/** 改成更短的保留时长前，是否会删东西。 */
export function retentionWouldDelete(wouldDelete) {
  return Boolean(wouldDelete) && ((Number(wouldDelete.count) || 0) > 0 || (Number(wouldDelete.trace_days) || 0) > 0);
}

/** 改短保留时长前“先导出”有没有东西可导：导出只含对话文字，只有录音与过程记录要删时不提供，免得误以为已留底。 */
export function retentionCanExportFirst(wouldDelete) {
  return (Number(wouldDelete?.count) || 0) > 0;
}

/**
 * 改短保留时长的确认文案：写明条数、录音天数与大小、不能恢复。
 * 有对话文字要删时提示先导出（并说明导出里没有录音）；只有录音与过程记录要删时不提导出，
 * 因为导出文件里没有它们（2026-12-05：此前这时“先导出”会导出无关的文字，或提示没有可导出的记录）。
 */
export function retentionDeleteMessage(wouldDelete, days) {
  const count = Number(wouldDelete?.count) || 0;
  const bytes = Number(wouldDelete?.approx_bytes) || 0;
  const traceDays = Number(wouldDelete?.trace_days) || 0;
  const traceBytes = Number(wouldDelete?.trace_bytes) || 0;
  const parts = [];
  if (count > 0) parts.push(`${count} 条对话记录（约 ${formatTraceBytes(bytes)}）`);
  if (traceDays > 0) parts.push(`${traceDays} 天的过程记录与录音（约 ${formatTraceBytes(traceBytes)}）`);
  const head = `改成只保留 ${retentionLabel(days)}，将立即删除 ${parts.join("和")}，删除后不能恢复。`;
  if (count > 0) {
    return traceDays > 0
      ? `${head}\n建议先导出留底：导出只含对话文字，录音与过程记录不在导出文件里。`
      : `${head}\n建议先导出留底。`;
  }
  return `${head}\n这些只有录音与过程记录，没有对话文字可导出；要留底请先自行拷贝过程记录文件夹。`;
}

/** “先导出”完成后再确认一次的文案；同时要删录音时再提醒一遍导出里没有它们。 */
export function retentionAfterExportMessage(wouldDelete, days) {
  const traceDays = Number(wouldDelete?.trace_days) || 0;
  const head = `已导出对话文字。现在按“${retentionLabel(days)}”删除旧记录并保存吗？`;
  return traceDays > 0 ? `${head}\n导出里没有录音与过程记录，这 ${traceDays} 天的录音删除后不能恢复。` : head;
}

/** 改短保留时长的确认按钮文字（具体动词 + 数量）。 */
export function retentionConfirmText(wouldDelete) {
  const count = Number(wouldDelete?.count) || 0;
  return count > 0 ? `删除 ${count} 条并保存` : "删除旧录音并保存";
}

/** 清空全部对话记录的确认文案：写明条数，并说清过程记录与录音不受影响（两者共享一条时间线，按域拆不开）。 */
export function clearAllMessage(count) {
  return `将删除本机全部 ${count} 条对话记录，不能恢复。\n不会删除过程记录与录音（含激光操作记录），可用旁边的“清空过程记录与录音”单独清除。\n想留底请先导出。`;
}

/** 清空过程记录与录音的确认文案。 */
export function clearProcessTraceMessage(trace) {
  const days = Number(trace?.days) || 0;
  const size = formatTraceBytes(Number(trace?.bytes) || 0);
  return `将删除 ${days} 天的过程记录与录音（约 ${size}），其中也包含激光操作记录，不能恢复。\n对话文字记录不受影响。`;
}

/** 状态切片的“变化指纹”：新增、删除、结果或标注变化时才需要重读列表头部，不变就不发请求。 */
export function traceListSignature(traces) {
  if (!Array.isArray(traces)) return "";
  return traces
    .map((t) =>
      [
        t?.id ?? `${t?.session_id || ""}-${t?.turn ?? ""}`,
        t?.outcome || "",
        String(t?.spoken || "").length,
        t?.has_audio ? 1 : 0,
        t?.issue?.type || "",
        t?.reference_text || "",
      ].join(":"),
    )
    .join("|");
}

function rowOrder(a, b) {
  return (Number(b.at_ms) || 0) - (Number(a.at_ms) || 0) || (Number(b.id) || 0) - (Number(a.id) || 0);
}

/** 记住近期已提交删除的记录编号（有上限，避免常驻增长），过滤删除前已在途的分页或头部刷新响应。 */
export const RECENT_DELETED_CHAT_LOG_MAX = 256;
export function rememberDeletedChatLogId(deletedIds, id) {
  if (!(deletedIds instanceof Set) || id == null) return;
  deletedIds.delete(id);
  deletedIds.add(id);
  while (deletedIds.size > RECENT_DELETED_CHAT_LOG_MAX) {
    deletedIds.delete(deletedIds.values().next().value);
  }
}

function isDeletedRow(deletedIds, row) {
  return Boolean(deletedIds?.size) && deletedIds.has(row?.id);
}

/** 过滤分页响应里刚被删除的行，避免删除前发出的请求把已删记录当成新行并回列表。 */
export function filterDeletedChatLogPage(page, deletedIds) {
  if (!page || typeof page !== "object") return page;
  const items = Array.isArray(page.items) ? page.items : [];
  if (!deletedIds?.size) return page;
  const filtered = items.filter((row) => !isDeletedRow(deletedIds, row));
  return filtered.length === items.length ? page : { ...page, items: filtered };
}

/** 把重读到的头部并进已有列表：同编号的用新数据替换，新增的按时间排好，更早翻出来的页保持不动。 */
export function mergeChatLogHead(items, head, deletedIds = null) {
  const incoming = (Array.isArray(head) ? head : []).filter((row) => !isDeletedRow(deletedIds, row));
  const existing = (Array.isArray(items) ? items : []).filter((row) => !isDeletedRow(deletedIds, row));
  if (!existing.length) return incoming;
  const byId = new Map(incoming.map((row) => [row.id, row]));
  const kept = existing.map((row) => byId.get(row.id) ?? row);
  const known = new Set(existing.map((row) => row.id));
  const added = incoming.filter((row) => !known.has(row.id));
  return [...added, ...kept].sort(rowOrder);
}

/**
 * 重读头部后怎么更新列表（2026-12-05）。已翻出的列表靠游标接着往下翻，所以新头部必须与已有列表接得上：
 * - 头部最老的一行比已有最新的一行还新、且后面还有更多（`has_more`）：中间可能隔着没读到的行
 *   （例如标签页隐藏期间来了超过 30 轮），只合并会让那些行永远翻不到，所以整个换成新的第一页并重置游标；
 * - 没有更多（头部就是全部）或原列表为空：以头部为准（顺带去掉已被清理 / 删除的旧行）；
 * - 其余（头部与已有列表有重叠）：合并，已翻出的页与游标不动。
 * 返回 `{replace, items, hasMore, cursor}`；`replace` 为 false 时 `hasMore` / `cursor` 沿用调用方现有的。
 */
export function planChatLogHeadRefresh(items, page, deletedIds = null) {
  const head = (Array.isArray(page?.items) ? page.items : []).filter((row) => !isDeletedRow(deletedIds, row));
  const known = (Array.isArray(items) ? items : []).filter((row) => !isDeletedRow(deletedIds, row));
  const hasMore = Boolean(page?.has_more);
  const fresh = { replace: true, items: head, hasMore, cursor: page?.next_cursor ?? null };
  if (!known.length || !hasMore || !head.length) return fresh;
  const newestKnown = known.reduce((a, b) => (rowOrder(a, b) <= 0 ? a : b));
  const oldestHead = head.reduce((a, b) => (rowOrder(a, b) >= 0 ? a : b));
  if (rowOrder(oldestHead, newestKnown) < 0) return fresh;
  return { replace: false, items: mergeChatLogHead(known, head), hasMore: null, cursor: null };
}

/** 统计刷新的节流（毫秒）：距上次不足 `gapMs` 时返回还要等多久，可立即刷新返回 0。用户主动操作不走这里。 */
export const CHAT_LOG_STATS_MIN_GAP_MS = 30_000;
export function statsRefreshDelay(lastAtMs, nowMs, gapMs = CHAT_LOG_STATS_MIN_GAP_MS) {
  const last = Number(lastAtMs);
  if (!Number.isFinite(last) || last <= 0) return 0;
  // 夹在 0 ~ gapMs：系统时钟回拨时不会算出比一个间隔更长的等待
  return Math.min(gapMs, Math.max(0, gapMs - (Number(nowMs) - last)));
}

/** 追加下一页（按编号去重，并跳过近期已删除的记录）。 */
export function appendChatLogPage(items, page, deletedIds = null) {
  const existing = (Array.isArray(items) ? items : []).filter((row) => !isDeletedRow(deletedIds, row));
  const known = new Set(existing.map((row) => row.id));
  return [
    ...existing,
    ...(Array.isArray(page) ? page : []).filter((row) => !known.has(row.id) && !isDeletedRow(deletedIds, row)),
  ];
}

/** 导出文件名：`moss-chat-log-20261204-101500.json`。 */
export function chatLogExportFilename(ext, now = new Date()) {
  const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
  return `moss-chat-log-${stamp}.${ext}`;
}

function recordForExport(row) {
  return {
    at: formatLocalDateTime(row.at_ms),
    at_ms: row.at_ms,
    device_id: row.device_id || "",
    session_id: row.session_id || "",
    turn: row.turn,
    raw_asr: row.raw_asr || "",
    corrected_asr: row.corrected_asr || "",
    tools: Array.isArray(row.tools) ? row.tools : [],
    reply: row.reply || "",
    spoken: row.spoken || "",
    outcome: row.outcome || "",
    simulated: Boolean(row.simulated),
    bench_window: Boolean(row.bench_window),
    voice_to_voice_ms: row.voice_to_voice_ms ?? null,
  };
}

/** JSON 导出：时间从新到旧，内容已在保存时脱敏（密钥、令牌），不含录音。 */
export function buildChatLogJson(records, { query = "", exportedAt = new Date() } = {}) {
  return JSON.stringify(
    {
      app: "MOSS",
      kind: "voice_chat_logs",
      exported_at: formatLocalDateTime(exportedAt.getTime()),
      filter: query || null,
      count: records.length,
      records: records.map(recordForExport),
    },
    null,
    2,
  );
}

function mdLine(label, text) {
  const flat = String(text ?? "").trim();
  return flat ? `- **${label}**：${flat.replace(/\r?\n/g, "  \n  ")}` : "";
}

/** Markdown 导出：一轮一节，适合直接阅读与贴给别人。 */
export function buildChatLogMarkdown(records, { query = "", exportedAt = new Date(), deviceLabel = (id) => id } = {}) {
  const lines = [
    "# MOSS 语音对话记录",
    "",
    `导出时间：${formatLocalDateTime(exportedAt.getTime())} · 共 ${records.length} 条${query ? ` · 搜索：${query}` : ""}`,
    "",
  ];
  for (const row of records) {
    const head = [formatLocalDateTime(row.at_ms), `第 ${row.turn} 轮`, row.device_id ? deviceLabel(row.device_id) : ""]
      .filter(Boolean)
      .join(" · ");
    lines.push(`## ${head}`, "");
    const corrected = row.corrected_asr && row.corrected_asr !== row.raw_asr ? row.corrected_asr : "";
    const spoken = row.spoken && row.reply && row.spoken !== row.reply ? row.spoken : "";
    const tools = (Array.isArray(row.tools) ? row.tools : []).map(
      (t) => `${t.name}(${t.arguments || "{}"}) → ${t.result || "—"}`,
    );
    const body = [
      mdLine("你说", row.raw_asr || "—"),
      mdLine("纠偏后", corrected),
      ...tools.map((tool) => mdLine("工具调用", tool)),
      mdLine("MOSS 回复", row.reply),
      mdLine("屏幕已播", spoken),
      mdLine("结果", row.outcome),
    ].filter(Boolean);
    lines.push(...body, "");
  }
  return `${lines.join("\n").trimEnd()}\n`;
}

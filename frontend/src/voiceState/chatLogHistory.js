/**
 * 语音对话记录的长期保存（2026-12-04 n213）：保留时长档位、占用与统计文案、导出（JSON / Markdown）、
 * 危险操作确认文案，以及“实时状态切片 + 后端分页”合并用的纯函数。组件 `LiveDebugTraces.jsx` 只管渲染与调用。
 */
import { formatTraceBytes } from "../processTrace.js";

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

/** 改短保留时长的确认文案：写明条数、录音天数与大小、不能恢复，并提示先导出。 */
export function retentionDeleteMessage(wouldDelete, days) {
  const count = Number(wouldDelete?.count) || 0;
  const bytes = Number(wouldDelete?.approx_bytes) || 0;
  const traceDays = Number(wouldDelete?.trace_days) || 0;
  const traceBytes = Number(wouldDelete?.trace_bytes) || 0;
  const parts = [];
  if (count > 0) parts.push(`${count} 条对话记录（约 ${formatTraceBytes(bytes)}）`);
  if (traceDays > 0) parts.push(`${traceDays} 天的过程记录与录音（约 ${formatTraceBytes(traceBytes)}）`);
  return `改成只保留 ${retentionLabel(days)}，将立即删除 ${parts.join("和")}，删除后不能恢复。\n建议先导出留底。`;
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

/** 把重读到的头部并进已有列表：同编号的用新数据替换，新增的按时间排好，更早翻出来的页保持不动。 */
export function mergeChatLogHead(items, head) {
  const incoming = Array.isArray(head) ? head : [];
  if (!items.length) return incoming;
  const byId = new Map(incoming.map((row) => [row.id, row]));
  const kept = items.map((row) => byId.get(row.id) ?? row);
  const known = new Set(items.map((row) => row.id));
  const added = incoming.filter((row) => !known.has(row.id));
  return [...added, ...kept].sort(rowOrder);
}

/** 追加下一页（按编号去重）。 */
export function appendChatLogPage(items, page) {
  const known = new Set(items.map((row) => row.id));
  return [...items, ...(Array.isArray(page) ? page : []).filter((row) => !known.has(row.id))];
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

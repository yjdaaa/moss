// 对话记录长期保存（n213）的纯逻辑：保留时长档位、统计与确认文案、列表合并、JSON / Markdown 导出。
import test from "node:test";
import assert from "node:assert/strict";
import {
  CHAT_LOG_RETENTION_OPTIONS,
  RECENT_DELETED_CHAT_LOG_MAX,
  appendChatLogPage,
  buildChatLogJson,
  buildChatLogMarkdown,
  chatLogExportFilename,
  chatLogStatsDetail,
  chatLogStatsText,
  clearAllMessage,
  clearProcessTraceMessage,
  filterDeletedChatLogPage,
  formatLocalDate,
  mergeChatLogHead,
  normalizeRetentionDays,
  planChatLogHeadRefresh,
  rememberDeletedChatLogId,
  retentionAfterExportMessage,
  retentionCanExportFirst,
  retentionConfirmText,
  retentionDeleteMessage,
  retentionLabel,
  retentionWouldDelete,
  statsRefreshDelay,
  traceListSignature,
} from "../src/voiceState/chatLogHistory.js";

test("保留时长只有 永久 / 1 年 / 90 天 / 30 天，读不懂的一律按永久", () => {
  assert.deepEqual(
    CHAT_LOG_RETENTION_OPTIONS.map((o) => [o.days, o.label]),
    [[0, "永久"], [365, "1 年"], [90, "90 天"], [30, "30 天"]],
  );
  assert.equal(normalizeRetentionDays(undefined), 0);
  assert.equal(normalizeRetentionDays("90"), 90);
  assert.equal(normalizeRetentionDays(7), 0, "不在档位里不显示成会删数据的档位");
  assert.equal(retentionLabel(365), "1 年");
  assert.equal(retentionLabel(null), "永久");
});

test("统计行写成“共 N 条 · 占 X MB · 最早 YYYY-MM-DD”，占用含文字与录音", () => {
  const oldest = new Date(2026, 10, 2, 9, 30).getTime();
  const stats = { count: 120, approx_bytes: 3 * 1024 * 1024, oldest_at_ms: oldest, trace: { bytes: 5 * 1024 * 1024, days: 4 } };
  assert.equal(formatLocalDate(oldest), "2026-11-02");
  assert.equal(chatLogStatsText(stats), "共 120 条 · 占 8.0 MB · 最早 2026-11-02");
  assert.equal(chatLogStatsDetail(stats), "其中文字约 3.0 MB，过程记录与录音 5.0 MB（4 天）。");
  assert.equal(chatLogStatsText({ count: 0 }), "还没有对话记录");
  assert.equal(chatLogStatsDetail({ approx_bytes: 2048, trace: { bytes: 0 } }), "其中文字约 2.0 KB，没有过程记录与录音。");
  assert.equal(chatLogStatsText(null), "");
});

test("缩短保留时长的确认文案写明条数、录音天数与大小、不能恢复并建议先导出", () => {
  const would = { count: 42, approx_bytes: 120 * 1024, trace_days: 3, trace_bytes: 2 * 1024 * 1024 * 1024 };
  assert.equal(retentionWouldDelete(would), true);
  assert.equal(retentionWouldDelete({ count: 0, trace_days: 0 }), false);
  assert.equal(retentionWouldDelete(null), false);
  const message = retentionDeleteMessage(would, 90);
  assert.match(message, /只保留 90 天/);
  assert.match(message, /42 条对话记录（约 120 KB）/);
  assert.match(message, /3 天的过程记录与录音（约 2\.0 GB）/);
  assert.match(message, /不能恢复/);
  assert.match(message, /先导出/);
  assert.equal(retentionConfirmText(would), "删除 42 条并保存");
  assert.equal(retentionConfirmText({ count: 0, trace_days: 2 }), "删除旧录音并保存");
  assert.doesNotMatch(retentionDeleteMessage({ count: 0, approx_bytes: 0, trace_days: 1, trace_bytes: 10 }, 30), /0 条对话记录/);
});

test("清空对话记录的确认写明条数，并说清不会删除过程记录与录音", () => {
  const message = clearAllMessage(120);
  assert.match(message, /全部 120 条对话记录，不能恢复/);
  assert.match(message, /不会删除过程记录与录音/);
  assert.match(message, /清空过程记录与录音/);
  assert.match(clearProcessTraceMessage({ days: 5, bytes: 3 * 1024 * 1024 }), /5 天的过程记录与录音（约 3\.0 MB）.*激光操作记录/s);
});

test("实时状态切片的指纹：有新对话、结果或标注变化才变，其余不重读", () => {
  const base = [{ id: 2, outcome: "done", spoken: "好", has_audio: true }, { id: 1, outcome: "done", spoken: "" }];
  const sig = traceListSignature(base);
  assert.equal(traceListSignature(structuredClone(base)), sig);
  assert.notEqual(traceListSignature([{ id: 3, outcome: "done" }, ...base]), sig, "新增一轮");
  assert.notEqual(traceListSignature([{ ...base[0], outcome: "tts_failed" }, base[1]]), sig, "结果变化");
  assert.notEqual(traceListSignature([{ ...base[0], issue: { type: "no_reply" } }, base[1]]), sig, "问题标注变化");
  assert.equal(traceListSignature(undefined), "");
});

test("合并头部与翻页：同编号用新数据替换，新记录按时间排前，已翻出的旧页不动，翻页按编号去重", () => {
  const row = (id, at_ms, extra = {}) => ({ id, at_ms, raw_asr: `r${id}`, ...extra });
  const items = [row(5, 5000), row(4, 4000), row(3, 3000)];
  const merged = mergeChatLogHead(items, [row(6, 6000), row(5, 5000, { issue: { type: "other" } }), row(4, 4000)]);
  assert.deepEqual(merged.map((r) => r.id), [6, 5, 4, 3]);
  assert.equal(merged[1].issue.type, "other");
  assert.deepEqual(mergeChatLogHead([], [row(1, 1000)]).map((r) => r.id), [1]);
  assert.deepEqual(appendChatLogPage(items, [row(3, 3000), row(2, 2000)]).map((r) => r.id), [5, 4, 3, 2]);
  assert.deepEqual(appendChatLogPage(items, undefined).map((r) => r.id), [5, 4, 3]);
});

const records = [
  {
    id: 2,
    at_ms: new Date(2026, 11, 4, 10, 15, 32).getTime(),
    device_id: "aa:bb",
    session_id: "s1",
    turn: 3,
    raw_asr: "帮我切段木书签",
    corrected_asr: "帮我切椴木书签",
    tools: [{ name: "laser_workflow_tool", arguments: '{"action":"preview"}', result: "预览已生成" }],
    reply: "已准备预览，\n确认开始吗？",
    spoken: "已准备预览，",
    outcome: "interrupted",
    simulated: false,
    bench_window: false,
    voice_to_voice_ms: 1200,
  },
  { id: 1, at_ms: new Date(2026, 11, 4, 9, 0, 0).getTime(), device_id: "", turn: 1, raw_asr: "你好", corrected_asr: "你好", tools: [], reply: "我在", spoken: "我在", outcome: "done" },
];

test("导出 JSON：带导出时间、条数与搜索条件，保留工具调用，不含录音与本机路径", () => {
  const now = new Date(2026, 11, 4, 11, 0, 0);
  const parsed = JSON.parse(buildChatLogJson(records, { query: "椴木", exportedAt: now }));
  assert.equal(parsed.kind, "voice_chat_logs");
  assert.equal(parsed.exported_at, "2026-12-04 11:00:00");
  assert.equal(parsed.filter, "椴木");
  assert.equal(parsed.count, 2);
  assert.equal(parsed.records[0].at, "2026-12-04 10:15:32");
  assert.equal(parsed.records[0].corrected_asr, "帮我切椴木书签");
  assert.equal(parsed.records[0].tools[0].name, "laser_workflow_tool");
  assert.equal(parsed.records[0].voice_to_voice_ms, 1200);
  assert.equal(parsed.records[1].voice_to_voice_ms, null);
  assert.ok(!("has_audio" in parsed.records[0]) && !("trace_audio_file" in parsed.records[0]));
  assert.equal(JSON.parse(buildChatLogJson(records, { exportedAt: now })).filter, null, "没搜索时 filter 为空");
});

test("导出 Markdown：一轮一节，纠偏、工具、回复与屏幕已播分行，设备显示名字", () => {
  const md = buildChatLogMarkdown(records, { exportedAt: new Date(2026, 11, 4, 11, 0, 0), deviceLabel: (id) => `工坊小智 (${id})` });
  assert.match(md, /^# MOSS 语音对话记录/);
  assert.match(md, /共 2 条/);
  assert.match(md, /## 2026-12-04 10:15:32 · 第 3 轮 · 工坊小智 \(aa:bb\)/);
  assert.match(md, /- \*\*你说\*\*：帮我切段木书签/);
  assert.match(md, /- \*\*纠偏后\*\*：帮我切椴木书签/);
  assert.match(md, /- \*\*工具调用\*\*：laser_workflow_tool\(\{"action":"preview"\}\) → 预览已生成/);
  assert.match(md, /- \*\*MOSS 回复\*\*：已准备预览，\x20{2}\n\x20{2}确认开始吗？/);
  assert.match(md, /- \*\*屏幕已播\*\*：已准备预览，/);
  assert.match(md, /- \*\*结果\*\*：interrupted/);
  assert.match(md, /## 2026-12-04 09:00:00 · 第 1 轮\n/);
  assert.equal((md.match(/纠偏后/g) || []).length, 1, "纠偏结果与原话相同时不重复写");
  assert.equal((md.match(/屏幕已播/g) || []).length, 1, "已播与回复相同时不重复写");
  assert.match(buildChatLogMarkdown(records, { query: "椴木" }), /搜索：椴木/);
});

test("导出文件名带时间戳与扩展名", () => {
  assert.equal(chatLogExportFilename("json", new Date(2026, 11, 4, 10, 15, 32)), "moss-chat-log-20261204-101532.json");
  assert.equal(chatLogExportFilename("md", new Date(2026, 0, 2, 3, 4, 5)), "moss-chat-log-20260102-030405.md");
});

const row = (id, at_ms = id * 1000) => ({ id, at_ms, raw_asr: `第${id}句` });
const ids = (list) => list.map((r) => r.id);

test("标签页隐藏期间来了很多轮：头部与已有列表接不上就整个换成新的第一页并重置游标", () => {
  // 已有 1..3；隐藏期间新增 4..60，重读到的头部只有最新 30 条（31..60），后面还有更多
  const items = [row(3), row(2), row(1)];
  const head = Array.from({ length: 30 }, (_, i) => row(60 - i));
  const plan = planChatLogHeadRefresh(items, { items: head, has_more: true, next_cursor: { at_ms: 31000, id: 31 } });
  assert.equal(plan.replace, true, "只合并会让 4..30 永远翻不到");
  assert.deepEqual(ids(plan.items), ids(head));
  assert.equal(plan.hasMore, true);
  assert.deepEqual(plan.cursor, { at_ms: 31000, id: 31 }, "游标跟着新的第一页走");
});

test("头部与已有列表有重叠：合并，已翻出的页与游标保持不动", () => {
  const items = [row(40), row(39), row(10), row(9)]; // 其中 10、9 是用户翻出来的更早的页
  const head = [row(42), row(41), row(40), row(39)];
  const plan = planChatLogHeadRefresh(items, { items: head, has_more: true, next_cursor: { at_ms: 39000, id: 39 } });
  assert.equal(plan.replace, false);
  assert.deepEqual(ids(plan.items), [42, 41, 40, 39, 10, 9]);
});

test("头部最老的一行恰好是已有最新的一行也算接上", () => {
  const plan = planChatLogHeadRefresh([row(5), row(4)], { items: [row(6), row(5)], has_more: true, next_cursor: { at_ms: 5000, id: 5 } });
  assert.equal(plan.replace, false);
  assert.deepEqual(ids(plan.items), [6, 5, 4]);
});

test("同一时间戳的记录按编号比较新旧", () => {
  const items = [row(5, 9000)];
  // 头部最老的一行与已有最新同时间戳但编号更大 = 更新，说明中间可能漏了行
  const gap = planChatLogHeadRefresh(items, { items: [row(8, 9000), row(7, 9000)], has_more: true, next_cursor: { at_ms: 9000, id: 7 } });
  assert.equal(gap.replace, true);
  const overlap = planChatLogHeadRefresh(items, { items: [row(8, 9000), row(5, 9000)], has_more: true, next_cursor: { at_ms: 9000, id: 5 } });
  assert.equal(overlap.replace, false);
});

test("头部已是全部（没有更多）或原列表为空：以头部为准，顺带去掉已被清理或删除的旧行", () => {
  const pruned = planChatLogHeadRefresh([row(3), row(2), row(1)], { items: [row(3)], has_more: false, next_cursor: null });
  assert.equal(pruned.replace, true);
  assert.deepEqual(ids(pruned.items), [3]);
  assert.equal(pruned.hasMore, false);
  assert.equal(pruned.cursor, null);
  const cleared = planChatLogHeadRefresh([row(3), row(2)], { items: [], has_more: false, next_cursor: null });
  assert.equal(cleared.replace, true);
  assert.deepEqual(cleared.items, []);
  const first = planChatLogHeadRefresh([], { items: [row(2), row(1)], has_more: true, next_cursor: { at_ms: 1000, id: 1 } });
  assert.equal(first.replace, true);
  assert.deepEqual(first.cursor, { at_ms: 1000, id: 1 });
  assert.equal(planChatLogHeadRefresh(undefined, undefined).replace, true, "读不到就当空页");
});

test("统计刷新节流：距上次不足 30 秒要等剩余时间，首次与超时立即刷新", () => {
  assert.equal(statsRefreshDelay(0, 100_000), 0, "没刷新过立即刷");
  assert.equal(statsRefreshDelay(null, 100_000), 0);
  assert.equal(statsRefreshDelay(100_000, 105_000), 25_000);
  assert.equal(statsRefreshDelay(100_000, 130_000), 0);
  assert.equal(statsRefreshDelay(100_000, 500_000), 0);
  assert.equal(statsRefreshDelay(100_000, 100_000, 10_000), 10_000, "间隔可调");
  assert.equal(statsRefreshDelay(100_000, 90_000), 30_000, "时钟回拨不会算出超过一个间隔的等待");
});

test("只有录音与过程记录要删时不提供“先导出”，文案也不暗示导出能留底", () => {
  const recordingsOnly = { count: 0, approx_bytes: 0, trace_days: 3, trace_bytes: 5 * 1024 * 1024 };
  assert.equal(retentionCanExportFirst(recordingsOnly), false);
  const message = retentionDeleteMessage(recordingsOnly, 30);
  assert.match(message, /3 天的过程记录与录音/);
  assert.match(message, /没有对话文字可导出/);
  assert.doesNotMatch(message, /建议先导出/);
  assert.equal(retentionConfirmText(recordingsOnly), "删除旧录音并保存");
  assert.equal(retentionCanExportFirst(undefined), false);
});

test("文字与录音一起要删时，先导出只含文字这件事写明白，导出后再确认时再提醒一遍", () => {
  const both = { count: 12, approx_bytes: 4096, trace_days: 2, trace_bytes: 2 * 1024 * 1024 };
  assert.equal(retentionCanExportFirst(both), true);
  const message = retentionDeleteMessage(both, 90);
  assert.match(message, /建议先导出/);
  assert.match(message, /导出只含对话文字，录音与过程记录不在导出文件里/);
  const after = retentionAfterExportMessage(both, 90);
  assert.match(after, /已导出对话文字/);
  assert.match(after, /这 2 天的录音删除后不能恢复/);
  const textOnly = { count: 5, approx_bytes: 100, trace_days: 0, trace_bytes: 0 };
  assert.doesNotMatch(retentionDeleteMessage(textOnly, 30), /录音与过程记录不在导出/);
  assert.doesNotMatch(retentionAfterExportMessage(textOnly, 30), /录音/);
});

test("单条删除前在途的头部刷新或翻页响应不会把刚删掉的记录重新并回列表", () => {
  const deleted = new Set();
  rememberDeletedChatLogId(deleted, 40);
  // 删除前发出的 refreshHead 带回了已删的 40 与新来的 41
  const stalePage = { items: [row(41), row(40), row(39)], has_more: true, next_cursor: { at_ms: 39000, id: 39 } };
  const cleaned = filterDeletedChatLogPage(stalePage, deleted);
  assert.deepEqual(ids(cleaned.items), [41, 39]);

  // 即使 items 尚未完成重渲染仍含 40，planChatLogHeadRefresh / mergeChatLogHead / appendChatLogPage 也会一并剔除
  const mergedPlan = planChatLogHeadRefresh([row(40), row(39), row(10)], cleaned, deleted);
  assert.equal(mergedPlan.replace, false);
  assert.deepEqual(ids(mergedPlan.items), [41, 39, 10]);
  assert.deepEqual(ids(mergeChatLogHead([row(40), row(39)], [row(41), row(40)], deleted)), [41, 39]);
  assert.deepEqual(ids(appendChatLogPage([row(40), row(39)], [row(40), row(38)], deleted)), [39, 38]);

  // 近期删除集合有固定容量上限，按插入先后淘汰最老项
  for (let i = 1; i <= RECENT_DELETED_CHAT_LOG_MAX + 10; i += 1) {
    rememberDeletedChatLogId(deleted, 1000 + i);
  }
  assert.equal(deleted.size, RECENT_DELETED_CHAT_LOG_MAX);
  assert.equal(deleted.has(40), false);
  assert.equal(deleted.has(1000 + RECENT_DELETED_CHAT_LOG_MAX + 10), true);
});

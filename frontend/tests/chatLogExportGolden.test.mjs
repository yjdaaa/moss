// 对话记录导出的前后端一致性：桌面端由后端（moss-voice-host 的 chat_log/export.rs）流式写文件，
// 浏览器模式仍由这里的 buildChatLogJson / buildChatLogMarkdown 生成。两边都必须等于同一份黄金样本
// （tests/golden/chat_log_export/），改任何一边的格式都会让对方的测试失败。
//
// 有意改格式时重新生成 expected-*：`UPDATE_GOLDEN=1 node --test tests/chatLogExportGolden.test.mjs`，
// 然后同步改后端 export.rs 并跑 `cargo test -p moss-voice-host golden`，两边都过才算一致。
process.env.TZ = "UTC"; // 样本里的时间按 UTC 渲染，必须在任何 Date 使用之前设置
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { buildChatLogJson, buildChatLogMarkdown } from "../src/voiceState/chatLogHistory.js";

const golden = (name) => readFileSync(new URL(`../../tests/golden/chat_log_export/${name}`, import.meta.url), "utf8");
const input = JSON.parse(golden("rows.json"));
const exportedAt = new Date(input.exported_at_ms);
const deviceLabel = (id) => input.device_labels[id] ?? id;

if (process.env.UPDATE_GOLDEN === "1") {
  const write = (name, text) => writeFileSync(new URL(`../../tests/golden/chat_log_export/${name}`, import.meta.url), text);
  write("expected-all.json", buildChatLogJson(input.rows, { query: "", exportedAt }));
  write("expected-query.json", buildChatLogJson(input.rows, { query: input.query, exportedAt }));
  write("expected-empty.json", buildChatLogJson([], { query: "", exportedAt }));
  write("expected-all.md", buildChatLogMarkdown(input.rows, { query: "", exportedAt, deviceLabel }));
  write("expected-query.md", buildChatLogMarkdown(input.rows, { query: input.query, exportedAt, deviceLabel }));
}

test("前端 JSON 导出与黄金样本逐字节一致（后端流式写入有同一份样本测试）", () => {
  assert.equal(buildChatLogJson(input.rows, { query: "", exportedAt }), golden("expected-all.json"));
  assert.equal(buildChatLogJson(input.rows, { query: input.query, exportedAt }), golden("expected-query.json"));
  assert.equal(buildChatLogJson([], { query: "", exportedAt }), golden("expected-empty.json"));
});

test("前端 Markdown 导出与黄金样本逐字节一致", () => {
  assert.equal(buildChatLogMarkdown(input.rows, { query: "", exportedAt, deviceLabel }), golden("expected-all.md"));
  assert.equal(
    buildChatLogMarkdown(input.rows, { query: input.query, exportedAt, deviceLabel }),
    golden("expected-query.md"),
  );
});

test("样本覆盖了容易出错的边角：回车换行、全角空白、无效时间、空字段、被拦截的工具", () => {
  const rows = input.rows;
  assert.ok(rows.some((r) => r.reply.includes("\r\n")), "含 \\r\\n 的回复");
  assert.ok(rows.some((r) => r.at_ms === 0), "时间无效");
  assert.ok(rows.some((r) => r.raw_asr === ""), "空原话显示为 —");
  assert.ok(rows.some((r) => r.tools.some((t) => t.blocked && t.block_reason)), "被拦截的工具带原因");
  assert.ok(rows.some((r) => r.reply.trim() === "" && r.reply.length > 0), "只有空白的回复");
  assert.ok(rows.some((r) => r.voice_to_voice_ms === 0) && rows.some((r) => r.voice_to_voice_ms === null));
});

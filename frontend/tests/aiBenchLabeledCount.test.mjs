// 识别测评提示词里“已标注真值”的数量：状态里的 debug_traces 只是最近 30 条，总数要由调用方从后端取。
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { buildAiBenchPrompt } from "../src/shared/voice/voiceState.js";

const recent = (n) =>
  Array.from({ length: n }, (_, i) => ({ id: i + 1, has_audio: true, reference_text: `正确文字${i}` }));

test("给了全部历史的已标注数就用它，不再把最近 30 条当总数", () => {
  const status = { debug_traces: recent(30) };
  const prompt = buildAiBenchPrompt(status, "asr", { labeledCount: 1234 });
  assert.match(prompt, /当前已有 1234 条已标注真值/);
  assert.doesNotMatch(prompt, /只数了最近一小段/);
  assert.doesNotMatch(prompt, /已有 30 条/);
});

test("全部历史里确实一条都没有时才说尚未检测到，即使最近切片里有", () => {
  const zero = buildAiBenchPrompt({ debug_traces: [] }, "asr", { labeledCount: 0 });
  assert.match(zero, /当前尚未检测到已标真值的录音/);
  // 数量以后端为准：最近切片里数得到而后端说 0，信后端
  const stale = buildAiBenchPrompt({ debug_traces: recent(3) }, "asr", { labeledCount: 0 });
  assert.match(stale, /当前尚未检测到已标真值的录音/);
});

test("没取到全部历史的数量时只按最近一小段数，并写明没统计更早的", () => {
  const prompt = buildAiBenchPrompt({ debug_traces: recent(8) }, "asr");
  assert.match(prompt, /8 条已标注真值/);
  assert.match(prompt, /只数了最近一小段/);
  const none = buildAiBenchPrompt({ debug_traces: [] }, "asr");
  assert.match(none, /最近对话里尚未检测到已标真值的录音（更早的未统计）/);
  for (const bad of [null, undefined, "12", Number.NaN, Number.POSITIVE_INFINITY]) {
    assert.match(buildAiBenchPrompt({ debug_traces: recent(2) }, "asr", { labeledCount: bad }), /只数了最近一小段/, String(bad));
  }
});

test("复制识别测评提示词前向后端要全部历史的已标注数（只在这一种提示词时才遍历标注文件）", () => {
  const card = readFileSync(new URL("../src/components/voice-builtin/AiBenchAssistantCard.jsx", import.meta.url), "utf8");
  assert.match(card, /kind === "asr"[\s\S]{0,300}voiceApi\.chatLogStats\(undefined, \{ labels: true \}\)/);
  assert.match(card, /options\.labeledCount = /);
  const api = readFileSync(new URL("../src/shared/voice/voiceApi.js", import.meta.url), "utf8");
  assert.match(api, /chatLogStats: \(retentionDays, \{ labels = false \} = \{\}\)/);
});

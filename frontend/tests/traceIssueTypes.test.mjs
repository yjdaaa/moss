// n152 / n153：“这轮有问题”的类型清单、按原话自动归类与“其他”原话摘要。
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  TRACE_ISSUE_TYPES,
  inferIssueTypeFromNote,
  issueNoteExcerpt,
  traceIssueDisplayLabel,
} from "../src/shared/voice/voiceState.js";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

test("issue type keys stay in sync with the backend whitelist and the replay script labels", () => {
  const keys = TRACE_ISSUE_TYPES.map((t) => t.key);
  const rust = fs.readFileSync(path.join(ROOT, "crates/moss-voice-host/src/builtin/asr_corpus.rs"), "utf8");
  const whitelist = /VALID_ISSUE_TYPES: &\[&str\] = &\[([\s\S]*?)\];/.exec(rust)[1];
  const backend = [...whitelist.matchAll(/"([a-z_]+)"/g)].map((m) => m[1]);
  assert.deepEqual([...keys].sort(), [...backend].sort(), "前端类型清单须与后端 VALID_ISSUE_TYPES 一致");
  const replay = fs.readFileSync(path.join(ROOT, "scripts/voice-bench/regression-replay.mjs"), "utf8");
  for (const t of TRACE_ISSUE_TYPES) {
    assert.match(replay, new RegExp(`${t.key}: "${t.label.replace(/[/]/g, "\\/")}"`), `回放脚本需有 ${t.key} 的同名标签`);
  }
  assert.equal(keys.at(-1), "other", "“其他”放最后");
});

test("free-text notes are classified into the closest preset type", () => {
  const cases = [
    ["小智不出声", "no_reply"],
    ["说完话它一点反应都没有", "no_reply"],
    ["我没叫它，它自己回答了", "false_trigger"],
    ["电视在放新闻它就插嘴", "false_trigger"],
    ["等了好久才回", "too_slow"],
    ["反应太慢了", "too_slow"],
    ["我喊停它也不停，说个不停", "cannot_interrupt"],
    ["插话没用，打断不了", "cannot_interrupt"],
    ["我话还没说完就抢答", "premature_interrupt"],
    ["把椴木听成段木", "asr_wrong"],
    ["音色突然变了", "voice_wrong"],
    ["答非所问", "reply_or_action_wrong"],
  ];
  for (const [note, expected] of cases) {
    assert.equal(inferIssueTypeFromNote(note), expected, note);
  }
  assert.equal(inferIssueTypeFromNote("材料库名字显示乱码"), "", "对不上预设时返回空，由调用方记为“其他”");
  assert.equal(inferIssueTypeFromNote("   "), "");
});

test("“other” issues show an excerpt of the user's own words", () => {
  assert.equal(issueNoteExcerpt("材料库名字显示乱码。别的都正常"), "材料库名字显示乱码");
  assert.equal(issueNoteExcerpt("一二三四五六七八九十一二三四五六七八九十"), "一二三四五六七八九十一二三四五六七八…");
  assert.equal(traceIssueDisplayLabel({ type: "other", note: "材料库名字显示乱码" }), "其他 · 材料库名字显示乱码");
  assert.equal(traceIssueDisplayLabel({ type: "other", note: "" }), "其他");
  assert.equal(traceIssueDisplayLabel({ type: "no_reply", note: "小智不出声" }), "没出声 / 没回应", "预设类型只显示类型名");
});

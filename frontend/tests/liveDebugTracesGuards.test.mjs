// 「对话记录与排障」面板（LiveDebugTraces.jsx）的几处防护。纯逻辑部分的单测在 chatLogHistory.test.mjs，
// 这里只守住组件里把它们接上的关键写法（浏览器交互见 voice-center-devices.browser.mjs）。
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const source = readFileSync(new URL("../src/features/voice/builtin/useChatLog.js", import.meta.url), "utf8")
  + "\n"
  + readFileSync(new URL("../src/features/voice/builtin/LiveDebugTraces.jsx", import.meta.url), "utf8");
const fnBody = (name) => {
  const start = source.indexOf(`const ${name} = `);
  assert.ok(start >= 0, name);
  const rest = source.slice(start);
  const end = rest.search(/\n {2}\};?\n|\n {2}\}, \[[^\]]*\]\);\n/);
  return end > 0 ? rest.slice(0, end) : rest;
};

test("重读头部：响应回来时列表代号变了或正在看搜索结果就丢弃，接不上时整体替换并作废在途翻页", () => {
  const body = fnBody("refreshHead");
  assert.match(body, /const seq = listSeq\.current;/);
  assert.match(body, /seq !== listSeq\.current \|\| appliedQueryRef\.current/);
  assert.match(body, /planChatLogHeadRefresh\(itemsRef\.current, page\)/);
  assert.match(body, /plan\.replace[\s\S]*listSeq\.current \+= 1/);
  assert.match(body, /setCursor\(plan\.cursor\)/);
  // 丢弃发生在读到响应之后、改任何状态之前
  assert.ok(body.indexOf("seq !== listSeq.current") < body.indexOf("setItems("));
});

test("清空全部记录时作废在途的头部重读与翻页，免得过期响应把刚清掉的行加回来", () => {
  const body = fnBody("clearDebug");
  assert.match(body, /listSeq\.current \+= 1;[\s\S]*setItems\(\[\]\)/);
});

test("实时来新对话时统计走节流，用户自己的操作才立即读；卸载时清掉定时器", () => {
  assert.match(source, /statsRefreshDelay\(lastStatsAtRef\.current, Date\.now\(\)\)/);
  assert.match(source, /if \(!appliedQuery\) void refreshHead\(\);\s*loadStatsThrottled\(\);/);
  assert.match(source, /clearTimeout\(statsTimerRef\.current\)/);
  // 清空、保留时长、开关等操作后仍是立即读
  for (const name of ["clearDebug", "clearProcessTrace", "changeRetention", "toggleProcessTrace"]) {
    assert.match(fnBody(name), /loadStats\(\)/, name);
    assert.doesNotMatch(fnBody(name), /loadStatsThrottled/, name);
  }
});

test("桌面端导出走后端命令（页面不传路径与内容），浏览器模式保留原来的分页拼文件与下载", () => {
  const body = fnBody("exportHistory");
  assert.match(body, /if \(tauriInvoke\(\)\) \{[\s\S]*voiceApi\.chatLogExport\(\{ format, query: q, device_ids: deviceIdsFor\(q\) \}\)/);
  assert.match(body, /if \(!result\.saved\) return false;/);
  // 浏览器分支仍在
  assert.match(body, /new Blob\(\[content\]/);
  assert.match(body, /exportFile\(blob, chatLogExportFilename/);
  // 桌面分支不碰 blob / bytes
  const native = body.slice(body.indexOf("if (tauriInvoke())"), body.indexOf("const records = []"));
  assert.doesNotMatch(native, /Blob|exportFile|bytes/);
});

test("改短保留时长：只有录音要删时不提供先导出", () => {
  const body = fnBody("confirmRetentionDelete");
  assert.match(body, /if \(!retentionCanExportFirst\(wouldDelete\)\) \{[\s\S]*return showConfirm\(/);
  assert.ok(body.indexOf("retentionCanExportFirst") < body.indexOf("showChoice"), "先判断再弹带“先导出”的选择框");
  assert.match(body, /retentionAfterExportMessage\(wouldDelete, days\)/);
});

test("收起“高级：标记问题”不丢正在写的问题草稿", () => {
  const start = source.indexOf('id="voice-trace-advanced"');
  const block = source.slice(start, source.indexOf("<summary>", start));
  assert.match(block, /setIssueTools\(Boolean\(event\.currentTarget\.open\)\)/);
  assert.doesNotMatch(block, /setIssueDraftKey/, "收起时不清草稿");
});

test("单条删除提交后过滤在途刷新响应；refreshHead 被并发翻页顶掉时重置已见签名补跑一次", () => {
  const delBody = fnBody("deleteTrace");
  assert.match(delBody, /await voiceApi\.chatLogDelete\(item\.id\)/);
  assert.match(delBody, /rememberDeletedChatLogId\(deletedIdsRef\.current,\s*item\.id\)/);
  assert.match(delBody, /itemsRef\.current = itemsRef\.current\.filter/);

  const headBody = fnBody("refreshHead");
  assert.match(headBody, /filterDeletedChatLogPage\(rawPage,\s*deletedIdsRef\.current\)/);
  assert.match(
    headBody,
    /if \(!appliedQueryRef\.current\) \{\s*seenSignatureRef\.current = null;\s*setHeadRetry\(\(n\) => n \+ 1\);\s*\}/,
  );
  assert.match(source, /\[liveSignature,\s*surfaceVisible,\s*headRetry\]/);
});

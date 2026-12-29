import test from "node:test";
import assert from "node:assert/strict";
import { agentMode, agentModes, agentView, selectAgentMode } from "../src/voiceState/agent.js";

test("五档共用菜单，未知值回到询问，只有完全访问二次确认", async () => {
  assert.deepEqual(agentModes.map(item => item.value), ["ask", "accept_edits", "plan", "auto", "full_access"]);
  assert.equal(agentMode("unknown").value, "ask");
  assert.match(agentMode("auto").subtitle, /Codex 仅用工作区沙箱/);
  const writes = [];
  const save = input => writes.push(input);
  await selectAgentMode("ask", "full_access", async () => false, save);
  await selectAgentMode("ask", "ask", assert.fail, save);
  assert.equal(writes.length, 0);
  await selectAgentMode("ask", "full_access", async () => true, save);
  await selectAgentMode("full_access", "plan", assert.fail, save);
  assert.deepEqual(writes, [{ permission_mode: "full_access", confirm_full_access: true }, { permission_mode: "plan" }]);
  await assert.rejects(selectAgentMode("plan", "auto", assert.fail, async () => { throw Error("写入失败"); }), /写入失败/);
});

test("任务记录展示结果未知", () => {
  const view = agentView({
    configured: true,
    strict_mode: true,
    providers: [],
    runs: [{ id: "r1", provider: "codex", status: "result_unknown", output: "", error_code: "result_unknown" }],
  });
  assert.equal(view.runs[0].statusText, "结果未知");
});

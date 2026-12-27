import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync, spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { REPO_ROOT } from "../check-repo-hygiene.mjs";
import { targets } from "../agent-hooks/paths.mjs";

// PreToolUse 字段按以下官方文档构造，transcript 按 2026-12-27 本机 JSONL 结构脱敏构造。
// https://code.claude.com/docs/en/hooks
// https://developers.openai.com/codex/hooks
// https://antigravity.google/docs/hooks
const configs = { Claude: ".claude/settings.json", Codex: ".codex/hooks.json", Antigravity: ".agents/hooks.json" };
const rules = "# 模块规则\n先读安全文档。\n";
const path = "crates/demo/中文 文件.rs";
const patch = (file) => "*** Begin Patch\n*** Update File: " + file + "\n@@\n-a\n+b\n*** End Patch";
function sample(agent, id, { command, file = path, transcript } = {}) {
  if (agent === "Antigravity") return {
    hookEventName: "PreToolUse", conversationId: id, transcriptPath: transcript,
    toolCall: command ? { name: "run_command", args: { CommandLine: command } }
      : { name: "edit_file", args: { Path: file, Target: "a", Replacement: "b" } },
  };
  return { hook_event_name: "PreToolUse", session_id: id, transcript_path: transcript,
    tool_name: command ? "Bash" : agent === "Codex" ? "apply_patch" : "Edit",
    tool_input: command ? { command } : agent === "Codex" ? { command: patch(file) }
      : { file_path: file, old_string: "a", new_string: "b" } };
}

function sandbox(t, agent) {
  const cwd = mkdtempSync(join(tmpdir(), "moss 规则 "));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^(GIT_|MOSS_AGENT_HOOKS_OFF)/.test(k)));
  env.HOME = env.USERPROFILE = join(cwd, "home");
  env.CODEX_HOME = join(env.HOME, "custom");
  mkdirSync(env.HOME);
  const opts = { cwd, encoding: "utf8", env };
  execFileSync("git", ["init", "-q"], opts);
  const log = join(cwd, ".git/moss-agent-hooks/log.jsonl");
  const put = (file, text) => {
    mkdirSync(join(cwd, file, ".."), { recursive: true });
    writeFileSync(join(cwd, file), text);
    return join(cwd, file);
  };
  put("Cargo.toml", '[workspace]\nmembers = ["crates/demo"]\n');
  put("crates/demo/AGENTS.md", rules);
  put("frontend/AGENTS.md", "前端专属\n");
  const config = JSON.parse(readFileSync(join(REPO_ROOT, configs[agent])));
  const hook = Object.values(config)[0].PreToolUse[0].hooks[0];
  assert.equal(hook.timeout, 10);
  const script = join(REPO_ROOT, "scripts/agent-hooks/module-rules.mjs");
  const run = (input, options = {}) => {
    const result = spawnSync(process.execPath, [script, agent],
      { ...opts, input: typeof input === "string" ? input : JSON.stringify(input), ...options });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stderr, "");
    return result.stdout;
  };
  const entries = () => readFileSync(log, "utf8").trim().split("\n").map((line) => JSON.parse(line));
  const report = () => execFileSync(process.execPath, [join(REPO_ROOT, "scripts/agent-hooks/report.mjs"), "--days", "7"], opts);
  return { cwd, opts, put, script, run, entries, log, report, hook };
}

for (const agent of Object.keys(configs)) {
  test(agent + " 读过、未读、重试、无记录、路径和多模块", (t) => {
    const { run, put, entries, report, cwd, opts, hook } = sandbox(t, agent);
    const read = {
      Claude: { message: { content: [{ type: "tool_use", name: "Read", input: { file_path: "crates/demo/AGENTS.md" } }] } },
      Codex: completed(cwd, "cat AGENTS.md crates/demo/AGENTS.md; rg -n example"),
      Antigravity: planner("read_file", { Path: JSON.stringify(join(cwd, "crates/demo/CLAUDE.md")) }),
    };
    const transcript = put("记录 文件.jsonl", JSON.stringify(read[agent]));
    const invoke = (id, options) => run(sample(agent, id, options));
    assert.equal(invoke("read", { transcript }), "");
    assert.equal(entries()[0].result["crates/demo"], "已读放行");
    if (agent === "Claude") {
      put("记录 文件.jsonl", JSON.stringify({ attachment: { type: "nested_memory", path: "crates/demo/CLAUDE.md" } }));
      assert.equal(invoke("auto", { transcript }), "");
    }
    put("记录 文件.jsonl", JSON.stringify({ role: "user", content: "cat crates/demo/AGENTS.md" }));
    const deny = (id, options) => {
      const out = JSON.parse(invoke(id, options));
      const reason = out.reason ?? out.hookSpecificOutput.permissionDecisionReason;
      assert.ok(reason.includes(rules));
      assert.ok(reason.includes("看完按规则重试，同一会话不会再拦"));
      assert.deepEqual(out, agent === "Antigravity" ? { decision: "deny", reason } :
        { hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: reason } });
      assert.equal(invoke(id, options), "");
      assert.equal(entries().at(-1).result["crates/demo"], "重试放行");
      return reason;
    };
    deny("mention", { transcript });
    deny("missing");
    deny("windows", { file: path.replaceAll("/", "\\") });
    deny("sed", { command: "sed -i '' 's/a/b/' '" + path + "'" });
    deny("patch", { command: "apply_patch <<'PATCH'\n" + patch(path) + "\nPATCH" });
    assert.match(deny("both", { command: "tee '" + path + "' frontend/a" }), /前端专属/);
    for (const file of ["scripts/a", "crates/demo/AGENTS.md", "crates/demo/CLAUDE.md", "crates/demo/../../a"]) {
      assert.equal(invoke("skip", { file }), "");
    }
    assert.equal(invoke("skip", { command: "cat '" + path + "'; git diff frontend/a" }), "");
    assert.equal(run("{broken"), "");
    assert.equal(run({}), "");
    assert.equal(entries().at(-1).result, "出错放行");
    const summary = report();
    assert.match(summary, /漏读 6 次，出错 2 次/);
    assert.match(summary, /crates\/demo、frontend/);
    assert.match(summary, /可能没启用/);
    assert.equal(invoke("error", { transcript: cwd }), "");
    assert.equal(entries().at(-1).result["crates/demo"], "出错放行");
    assert.match(report(), /出错 3 次/);
    assert.equal(invoke("", {}), "");
    assert.equal(entries().at(-1).result, "出错放行");
    deny("", { transcript });
    deny("absolute", { file: join(cwd, path) });
    put("update.patch", "--- a/crates/demo/a\n+++ b/crates/demo/a\n");
    deny("git", { command: "git apply update.patch" });
    assert.equal(invoke("check", { command: "git apply --check update.patch" }), "");
    assert.doesNotMatch(JSON.stringify(entries()), /中文|文件|专属|安全文档|sed -i|\.jsonl/);
    for (const file of ["scripts/check-repo-hygiene.mjs", "scripts/agent-hooks"]) {
      cpSync(join(REPO_ROOT, file), join(cwd, file), { recursive: true });
    }
    const input = JSON.stringify(sample(agent, "config", { file: "../crates/demo/a" }));
    const output = execFileSyncForHook(hook.command, { ...opts, cwd: join(cwd, "frontend"), input });
    assert.match(output, /deny/);
    assert.equal(entries().at(-1).agent, agent);
  });

  test(agent + " 并发写入同一会话只拦一次，轮转保留完整行和重试状态", async (t) => {
    const { log, opts, script, run, entries } = sandbox(t, agent);
    const input = JSON.stringify(sample(agent, "parallel"));
    await Promise.all(Array.from({ length: 10 }, () => new Promise((ok, fail) => {
      const child = spawn(process.execPath, [script, agent], opts);
      child.on("error", fail);
      child.on("close", (code) => code === 0 ? ok() : fail(Error(String(code))));
      child.stdin.end(input);
    })));
    const rows = entries();
    assert.equal(rows.length, 10);
    assert.equal(rows.filter((r) => r.result["crates/demo"] === "漏读拦下").length, 1);
    const line = JSON.stringify(rows.at(-1)) + "\n";
    writeFileSync(log, line.repeat(Math.ceil(2097152 / Buffer.byteLength(line))));
    assert.equal(run(input), "");
    assert.ok(Math.abs(readFileSync(log).length - 1048576) < 1024);
    assert.equal(entries().at(-1).result["crates/demo"], "重试放行");
  });
}

function execFileSyncForHook(command, options) {
  const result = spawnSync(command, { ...options, shell: true });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  return result.stdout;
}

test("只取写入目标，忽略只读参数和示例代码", () => {
  const files = (command) => targets("Bash", { command }, process.cwd(), process.cwd());
  for (const command of [
    "perl -pi -e 's/foo/bar/' frontend/x", "echo a >> frontend/x", "tee -a frontend/x",
    "python -c \"open('frontend/x', 'w').write('x')\"",
    "python3 <<'PY'\nPath('frontend/x').write_text('x')\nPY",
    "node -e \"fs.writeFileSync('frontend/x','')\"",
    "git apply <<'EOF'\n--- /dev/null\n+++ b/frontend/x\nEOF",
  ]) assert.ok(files(command).includes(join(process.cwd(), "frontend/x")), command);
  for (const command of [
    "rg '>' frontend/x", "cat frontend/x > /dev/null", "echo 'sed -i frontend/x'", "python -c \"open('frontend/x','r')\"",
    "git apply --check foo.patch", "cat <<'EOF'\ntee frontend/x\nEOF",
  ]) assert.ok(!files(command).includes(join(process.cwd(), "frontend/x")), command);
});

function completed(cwd, command, exit = 0) {
  return { type: "event_msg", payload: { type: "item_completed", item: {
    type: "CommandExecution", command: ["/bin/zsh", "-lc", command], cwd: pathToFileURL(cwd).href,
    status: exit ? "failed" : "completed", exit_code: exit,
  } } };
}

function planner(name, args) {
  return { type: "PLANNER_RESPONSE", tool_calls: [{ name, args }] };
}

test("Codex 按完成事件的文件 URL 解码含空格的子目录，忽略失败及未执行的代码", (t) => {
  const { cwd, run, put, entries } = sandbox(t, "Codex");
  const cmd = "cat AGENTS.md";
  const dir = join(cwd, "crates/demo");
  const transcript = put("session", JSON.stringify(completed(dir, cmd)));
  assert.equal(run(sample("Codex", "ok", { transcript })), "");
  assert.equal(entries()[0].result["crates/demo"], "已读放行");
  put("session", [completed(dir, cmd, 1), { type: "response_item", payload: {
    type: "custom_tool_call", name: "exec", input: "cat crates/demo/AGENTS.md",
  } }].map((x) => JSON.stringify(x)).join("\n"));
  assert.match(run(sample("Codex", "bad", { transcript })), /deny/);
});

test("Antigravity 记录及 PreToolUse 同时支持普通值和 JSON 字符串", (t) => {
  const { run, put, entries } = sandbox(t, "Antigravity");
  for (const encode of [JSON.stringify, String]) {
    const transcript = put("session", JSON.stringify(planner("run_command", { CommandLine: encode("cat crates/demo/AGENTS.md") })));
    assert.equal(run(sample("Antigravity", "ok", { transcript, file: encode(path) })), "");
    assert.equal(entries().at(-1).result["crates/demo"], "已读放行");
    assert.match(run(sample("Antigravity", "file" + encode.name, { file: encode(path) })), /deny/);
    assert.match(run(sample("Antigravity", "cmd" + encode.name, { command: encode("tee frontend/x") })), /deny/);
  }
});

for (const agent of Object.keys(configs)) {
  test(agent + " 旧检出缺脚本时静默退出", (t) => {
    const { opts, hook } = sandbox(t, agent);
    assert.equal(execFileSyncForHook(hook.command, { ...opts, input: JSON.stringify(sample(agent, "old")) }), "");
  });
}

function linkedSandbox(t, opts) {
  const parent = mkdtempSync(join(tmpdir(), "其他 工作树 "));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  const linked = join(parent, "linked");
  const git = (...args) => execFileSync("git", ["-c", "core.hooksPath=empty", ...args], opts);
  git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--no-gpg-sign", "--allow-empty", "-qm", "test");
  git("worktree", "add", "-q", "--detach", linked);
  const other = join(parent, "other");
  git("init", "-q", other);
  return { linked, other, git };
}

test("跨工作树使用目标的模块清单与规则，已读按模块共享，排除其他仓库", (t) => {
  const { cwd, opts, put, run, entries } = sandbox(t, "Codex");
  const { linked, other, git } = linkedSandbox(t, opts);
  for (const dir of [linked, other]) {
    writeFileSync(join(dir, "Cargo.toml"), 'members = ["crates/demo","crates/new"]');
    for (const mod of ["demo", "new"]) {
      mkdirSync(join(dir, "crates", mod), { recursive: true });
      writeFileSync(join(dir, "crates", mod, "AGENTS.md"), "目标规则" + mod);
    }
  }
  for (const mod of ["demo", "new"]) {
    const file = join(linked, "crates", mod, "a");
    assert.match(run(sample("Codex", mod, { file })), new RegExp("目标规则" + mod));
  }
  assert.equal(run(sample("Codex", "other", { file: join(other, path) })), "");
  const nested = join(cwd, "crates/demo/nested");
  git("init", "-q", nested);
  assert.equal(run(sample("Codex", "nested", { file: join(nested, "x") })), "");
  for (const [i, root] of [linked, cwd].entries()) {
    const transcript = put("session", JSON.stringify(completed(root, "cat crates/demo/AGENTS.md")));
    assert.equal(run(sample("Codex", "shared" + i, { transcript, file: i ? join(linked, path) : path })), "");
    assert.equal(entries().at(-1).result["crates/demo"], "已读放行");
  }
  const transcript = put("session", JSON.stringify(completed(other, "cat crates/demo/AGENTS.md")));
  assert.match(run(sample("Codex", "foreign", { transcript })), /deny/);
});

test("报告只在当期漏读至少五次且无一次模块已读时告警", (t) => {
  const { put, report } = sandbox(t, "Codex");
  const rows = [];
  function add(result, time = new Date().toISOString()) {
    rows.push(JSON.stringify({ agent: "Codex", time, session: "s", result }));
    put(".git/moss-agent-hooks/log.jsonl", rows.join("\n"));
    return report();
  }
  const warn = /可能是对话记录格式变了，钩子认不出来/;
  const miss = { frontend: "漏读拦下", "crates/demo": "漏读拦下" };
  add("已读放行");
  add({ frontend: "已读放行" }, "2000-01-01T00:00:00Z");
  for (let i = 0; i < 4; i++) assert.doesNotMatch(add(miss), warn);
  assert.match(add(miss), warn);
  assert.match(add({ frontend: "重试放行" }), warn);
  assert.doesNotMatch(add({ frontend: "已读放行" }), warn);
});

test("超过 128 MiB 仍能找到开头的已读记录，缺少目标时仍拦", (t) => {
  const { run, put, entries } = sandbox(t, "Claude");
  const first = JSON.stringify({ message: { content: [{ type: "tool_use", name: "Read", input: { file_path: "crates/demo/AGENTS.md" } }] } });
  const transcript = put("session", first + "\n");
  const filler = JSON.stringify({ type: "user", content: "a".repeat(65536) }) + "\n";
  const chunk = filler.repeat(16);
  for (let i = 0; i < 129; i++) writeFileSync(transcript, chunk, { flag: "a" });
  assert.equal(run(sample("Claude", "long", { transcript })), "");
  assert.equal(entries()[0].result["crates/demo"], "已读放行");
  assert.match(run(sample("Claude", "long", { transcript, file: "frontend/a" })), /deny/);
});

// 会话样例只保留本机 2026-12-27 记录里与归属、工具执行和时间有关的字段。
function audit(t) {
  const box = sandbox(t, "Codex");
  const base = Date.now() - 3600000;
  const time = (seconds) => new Date(base + seconds * 1000).toISOString();
  const lines = (file, rows) => box.put(file, rows.map((row) => JSON.stringify(row)).join("\n"));
  function log(...rows) {
    lines(".git/moss-agent-hooks/log.jsonl", rows.map(([agent, session, seconds]) =>
      ({ agent, session, time: time(seconds), result: "已读放行" })));
  }
  function codex(id, seconds, { home = ".codex/sessions", cwd = box.cwd, session = id,
    tool = "CommandExecution", when = seconds + 1 } = {}) {
    lines("home/" + home + "/" + id + ".jsonl", [
      { type: "session_meta", payload: { id, session_id: session, timestamp: time(seconds), cwd } },
      { type: "event_msg", timestamp: time(when), payload: { type: "item_completed",
        item: { type: tool, status: "completed", command: ["private-command"] } } },
    ]);
  }
  return { ...box, log, lines, time, codex };
}

test("报告核对 Codex 多账号和归档，排除有日志、启用前、未执行、异仓及重复记录", (t) => {
  const { report, log, codex, time, cwd, opts } = audit(t);
  log(["Codex", "active", 10]);
  codex("active", 9);
  codex("early", 1);
  codex("inactive", 11, { tool: "AgentMessage" });
  codex("child", 11, { session: "active" });
  codex("missing", 15, { home: ".kettu/agents/codex~team1/archived_sessions", tool: "FileChange" });
  codex("missing", 15, { home: "custom/sessions" });
  codex("custom-only", 16, { home: "custom/archived_sessions" });
  codex("default-home", 18, { home: ".codex/archived_sessions" });
  const other = join(cwd, "nested");
  execFileSync("git", ["init", "-q", other], opts);
  codex("foreign", 11, { cwd: other });
  const out = report();
  assert.match(out, /Codex.*无钩子记录 3 个/);
  assert.equal(out.split("missing").length, 2);
  assert.ok(out.includes(time(15)));
  assert.match(out, /custom-only/);
  assert.match(out, /default-home/);
  assert.doesNotMatch(out, /active|early|child|foreign|private-command/);
  assert.ok(!out.includes(cwd));
  assert.match(out, /旧分支/);
});

test("报告区分轮转边界、启用交界与已删除工作树，无法核实的单独计数", (t) => {
  const { report, log, codex, cwd } = audit(t);
  log(["Claude", "first", 10], ["Codex", "observed", 40]);
  codex("observed", 12);
  codex("rotated", 5, { when: 60 });
  codex("before", 11, { when: 60 });
  codex("ended", 16);
  codex("overlap", 20, { when: 45, cwd: join(cwd + "-worktrees", "gone") });
  codex("unknown-id", 50, { cwd: join(tmpdir(), "no-such-moss-session", "gone") });
  const out = report();
  assert.match(out, /Codex.*无钩子记录 0 个/);
  assert.match(out, /启用交界.*1 个[^]*overlap/);
  assert.match(out, /按已删除工作树目录推断/);
  assert.match(out, /归属不明 1 个/);
  assert.doesNotMatch(out, /rotated|before|ended|unknown-id/);
});

test("报告按 Git 公共目录识别链接工作树，跨块读取中文事件，按开始时间排除旧会话", (t) => {
  const { report, log, lines, time, opts, codex } = audit(t);
  const { linked, other } = linkedSandbox(t, opts);
  log(["Codex", "first", -9 * 86400]);
  codex("expired", -8 * 86400, { cwd: linked, when: 11 });
  codex("outside", 21, { cwd: other });
  lines("home/.kettu/agents/codex~team/sessions/2026/12/27/linked.jsonl", [
    { type: "session_meta", payload: { id: "linked-id", timestamp: time(20), cwd: pathToFileURL(linked).href } },
    { type: "response_item", payload: { text: "私密内容".repeat(25000) } },
    { ...completed(linked, "hidden"), timestamp: time(21) },
  ]);
  const out = report();
  assert.match(out, /Codex.*无钩子记录 1 个[^]*linked-id/);
  assert.doesNotMatch(out, /expired|outside|私密内容|hidden|file:\/\//);
});

test("报告核对 Claude 嵌套子会话及 Antigravity 工具结果，排除仅读文件及未执行请求", (t) => {
  const { report, log, lines, time, cwd } = audit(t);
  log(["Claude", "parent", 10], ["Antigravity", "recorded", 10]);
  const claude = (sessionId, name) => [
    { type: "assistant", timestamp: time(20), sessionId, cwd, message: { content: [{ type: "tool_use", id: "t", name }] } },
    { type: "user", timestamp: time(21), sessionId, cwd, message: { content: [{ type: "tool_result", tool_use_id: "t" }] } },
  ];
  const project = "home/.claude/projects/project/";
  lines(project + "parent/subagents/nested/subagents/agent-x.jsonl", claude("parent", "Write"));
  lines(project + "only-read.jsonl", claude("only-read", "Read"));
  lines(project + "planned.jsonl", claude("planned", "Edit").slice(0, 1));
  lines(project + "resumed.jsonl", claude("claude-id", "Bash"));
  const agy = (id, name, done) => {
    const rows = [{ type: "USER_INPUT", created_at: time(20) },
      { ...planner(name, { Path: JSON.stringify(join(cwd, "a")) }), created_at: time(21), status: "DONE" }];
    if (done) rows.push({ type: "GENERIC", status: "DONE", created_at: time(22) });
    lines("home/.gemini/antigravity-cli/brain/" + id + "/.system_generated/logs/transcript.jsonl", rows);
  };
  agy("agy-id", "edit_file", true);
  agy("recorded", "write_file", true);
  agy("not-written", "write_file", false);
  agy("viewed", "read_file", true);
  const out = report();
  assert.match(out, /Claude.*无钩子记录 1 个[^]*claude-id/);
  assert.match(out, /Antigravity.*无钩子记录 1 个[^]*agy-id/);
  assert.doesNotMatch(out, /only-read|planned|agent-x|parent|recorded|not-written|viewed/);
});

test("报告在会话目录缺失、某家从未启用时不猜测", (t) => {
  const { report, log, codex } = audit(t);
  log(["Claude", "logged", 10]);
  codex("no-baseline", 20);
  const out = report();
  assert.match(out, /Claude.*无钩子记录 0 个/);
  assert.match(out, /可能没启用/);
  assert.doesNotMatch(out, /no-baseline/);
});

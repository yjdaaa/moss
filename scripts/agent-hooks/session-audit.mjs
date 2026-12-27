// 只由报告加载。只看会话元数据与已执行的工具，不保存命令或对话。
import { execFileSync } from "node:child_process";
import { closeSync, existsSync, openSync, readSync, readdirSync, realpathSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { argument } from "./paths.mjs";

function children(dir) {
  try { return readdirSync(dir, { withFileTypes: true }); }
  catch { return []; }
}

function* jsonFiles(dir) {
  for (const entry of children(dir)) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) yield* jsonFiles(path);
    else if (entry.isFile() && entry.name.endsWith(".jsonl")) yield path;
  }
}

function* sources(agent) {
  const home = homedir();
  if (agent === "Claude") {
    yield* jsonFiles(join(home, ".claude/projects"));
  } else if (agent === "Codex") {
    const homes = new Set([join(home, ".codex")]);
    if (process.env.CODEX_HOME) homes.add(resolve(process.env.CODEX_HOME));
    const agents = join(home, ".kettu/agents");
    for (const entry of children(agents)) {
      if (entry.name.startsWith("codex~")) homes.add(join(agents, entry.name));
    }
    for (const dir of homes) {
      yield* jsonFiles(join(dir, "sessions"));
      yield* jsonFiles(join(dir, "archived_sessions"));
    }
  } else {
    const brain = join(home, ".gemini/antigravity-cli/brain");
    for (const entry of children(brain)) {
      if (entry.isDirectory()) yield join(brain, entry.name, ".system_generated/logs/transcript.jsonl");
    }
  }
}

// 按需读取。找到执行凭证、发现会话过早或已有日志后，调用方可以提前结束。
function* events(file) {
  const fd = openSync(file, "r");
  try {
    const buf = Buffer.allocUnsafe(65536);
    let pending = [];
    let n;
    while ((n = readSync(fd, buf, 0, buf.length, null))) {
      let offset = 0;
      for (let i = 0; i < n; i++) {
        if (buf[i] !== 10) continue;
        const part = buf.subarray(offset, i);
        const line = pending.length ? Buffer.concat([...pending, part]) : part;
        pending = [];
        offset = i + 1;
        try { yield JSON.parse(line.toString()); } catch { /* 跳过损坏行 */ }
      }
      if (offset < n) pending.push(Buffer.from(buf.subarray(offset, n)));
    }
    if (pending.length) {
      try { yield JSON.parse(Buffer.concat(pending).toString()); } catch { /* 正在写的末行 */ }
    }
  } finally { closeSync(fd); }
}

function absolute(value) {
  if (typeof value !== "string") return;
  if (value.startsWith("file:")) {
    try { return fileURLToPath(value); } catch { return; }
  }
  if (isAbsolute(value)) return resolve(value);
}

function ownerLookup(repo) {
  const common = realpathSync(dirname(repo.dir));
  const worktrees = dirname(common) + "-worktrees";
  const cache = new Map();
  function lookup(cwd) {
    let dir = cwd;
    while (!existsSync(dir) && dirname(dir) !== dir) dir = dirname(dir);
    if (!existsSync(dir)) return "unknown";
    const full = resolve(realpathSync(dir), relative(dir, cwd));
    for (let at = dir; at !== dirname(at); at = dirname(at)) {
      if (!existsSync(join(at, ".git"))) continue;
      const gitDir = execFileSync("git", ["rev-parse", "--git-common-dir"], {
        cwd: at, timeout: 1000, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"],
        env: { ...process.env, GIT_DIR: undefined, GIT_COMMON_DIR: undefined, GIT_WORK_TREE: undefined },
      });
      return realpathSync(resolve(at, gitDir.trimEnd())) === common ? "same" : "other";
    }
    // 已删除的 Kettu 工作树只能按主检出旁的目录约定推断。现存的异仓不会走此分支。
    const rel = relative(worktrees, full);
    if (dir !== cwd && rel && !rel.startsWith("..") && !isAbsolute(rel)) return "inferred";
    return "unknown";
  }
  return (cwd) => {
    if (!cwd) return "unknown";
    if (!cache.has(cwd)) {
      try { cache.set(cwd, lookup(cwd)); } catch { cache.set(cwd, "unknown"); }
    }
    return cache.get(cwd);
  };
}

const claudeTools = new Set(["Edit", "Write", "MultiEdit", "NotebookEdit", "Bash", "PowerShell"]);
const agyTools = new Set(["write_file", "edit_file", "run_command"]);

function inspect(agent, file, logged, floor, first) {
  const session = { start: NaN, executed: false, afterFirst: false };
  const calls = new Set();
  let pending = [];
  if (agent === "Antigravity") session.id = basename(dirname(dirname(dirname(file))));
  for (const row of events(file)) {
    if (!row || typeof row !== "object") continue;
    const timestamp = Date.parse(row.timestamp ?? row.created_at);
    let ran = false;
    if (agent === "Codex") {
      const p = row.payload;
      if (row.type === "session_meta" && !session.id) {
        // 子线程 id 和钩子使用的 session_id 可不同。忽略 fork 带入的后续父会话头。
        session.id = p.session_id || p.id;
        session.alias = p.id;
        session.start = Date.parse(p.timestamp ?? row.timestamp);
        session.cwd = absolute(p.cwd);
      }
      if (row.type === "event_msg" && p?.type === "item_completed") {
        const item = p.item;
        ran = ["CommandExecution", "FileChange"].includes(item?.type)
          && ["completed", "failed"].includes(item.status);
        if (ran) session.cwd ??= absolute(item.cwd);
      }
    } else if (agent === "Claude") {
      session.id ??= row.sessionId;
      session.alias ??= row.agentId;
      session.cwd ??= absolute(row.cwd);
      if (!Number.isFinite(session.start)) session.start = timestamp;
      const content = row.message?.content;
      if (Array.isArray(content)) {
        for (const part of content) {
          if (row.type === "assistant" && part?.type === "tool_use" && claudeTools.has(part.name) && part.id) {
            calls.add(part.id);
          }
          if (row.type === "user" && part?.type === "tool_result" && calls.delete(part.tool_use_id)) ran = true;
        }
      }
    } else {
      if (!Number.isFinite(session.start)) session.start = timestamp;
      session.cwd ??= absolute(row.cwd ?? row.workspacePaths?.[0]);
      if (row.type === "PLANNER_RESPONSE" && Array.isArray(row.tool_calls)) {
        pending = row.tool_calls.map(({ name, args }) => {
          session.cwd ??= absolute(argument(args?.Cwd));
          const path = absolute(argument(args?.Path));
          if (path) session.path ??= dirname(path);
          return agyTools.has(name);
        });
      }
      if (row.type === "GENERIC" && ["DONE", "ERROR"].includes(row.status)) ran = pending.shift();
    }
    if (ran && (!Number.isFinite(timestamp) || timestamp >= session.start)) {
      session.executed = true;
      if (timestamp >= first) session.afterFirst = true;
    }
    if (!session.id || !Number.isFinite(session.start)) continue;
    if (session.start < floor || logged.has(session.id) || logged.has(session.alias)) break;
    if (session.executed && (session.start >= first || session.afterFirst) && (session.cwd || session.path)) break;
  }
  return session;
}

export function auditSessions(agent, rows, repo, floor) {
  const firstRow = rows.reduce((a, b) => Date.parse(a.time) <= Date.parse(b.time) ? a : b);
  const first = Date.parse(firstRow.time);
  const logged = new Set(rows.map((r) => r.session).filter(Boolean));
  const sessions = new Map();
  const owner = ownerLookup(repo);
  let unreadable = 0;
  for (const file of sources(agent)) {
    try {
      const info = statSync(file, { throwIfNoEntry: false });
      if (!info?.isFile() || info.mtimeMs < floor) continue;
      const s = inspect(agent, file, logged, floor, first);
      if (!Number.isFinite(s.start) || typeof s.id !== "string" || !/^[\w.-]{1,128}$/.test(s.id)) continue;
      if (logged.has(s.alias)) logged.add(s.id);
      // 同一会话的归档、恢复或子会话只计一次，保留最早的开始时间。
      const old = sessions.get(s.id);
      if (!old) sessions.set(s.id, s);
      else {
        old.start = Math.min(old.start, s.start);
        old.executed ||= s.executed;
        old.afterFirst ||= s.afterFirst;
        old.cwd ??= s.cwd;
        old.path ??= s.path;
      }
    } catch { unreadable++; }
  }
  const missing = [], overlap = [];
  let unknown = 0;
  const firstStart = sessions.get(firstRow.session)?.start ?? first;
  for (const s of sessions.values()) {
    if (logged.has(s.id) || !s.executed || s.start < floor) continue;
    // 首条日志之前已开始的并行会话单列，绝不并入缺记录数。
    if (s.start < first && (s.start < firstStart || !s.afterFirst)) continue;
    const kind = owner(s.cwd ?? s.path);
    if (kind === "other") continue;
    if (kind === "unknown") { unknown++; continue; }
    const group = s.start < first ? overlap : missing;
    group.push({ id: s.id, start: s.start, inferred: kind === "inferred" });
  }
  return { missing, overlap, unknown, unreadable };
}

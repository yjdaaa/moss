import { join } from "node:path";
import { agents, optional, repository } from "./log.mjs";
import { auditSessions } from "./session-audit.mjs";

const args = process.argv.slice(2);
if (args.length && (args.length !== 2 || args[0] !== "--days" || !/^[1-9]\d*$/.test(args[1]))) {
  console.error("用法 node scripts/agent-hooks/report.mjs [--days 7]");
  process.exit(2);
}
const days = Number(args[1] ?? 7);
const since = Date.now() - days * 86400000;
const checks = {
  Claude: "用 /hooks 查看 .claude/settings.json 的 PreToolUse",
  Codex: "用 /hooks 打开 PreToolUse，检查 .codex/hooks.json 来源、信任和启用状态",
  Antigravity: "检查工作区是否受信任和 .agents/hooks.json 是否加载",
};
const entries = [];
const repo = repository();
let damaged = 0;
let oldest = Infinity;
for (const line of optional(join(repo.dir, "log.jsonl")).split("\n")) {
  if (!line) continue;
  try {
    const row = JSON.parse(line);
    const time = Date.parse(row.time);
    if (!Number.isFinite(time) || !row.result) throw Error();
    entries.push(row);
    oldest = Math.min(oldest, time);
  } catch { damaged++; }
}
function listSessions(sessions) {
  for (const { id, start, inferred } of sessions.sort((a, b) => a.start - b.start)) {
    console.log("    " + id + "  " + new Date(start).toISOString() + (inferred ? "（按已删除工作树目录推断）" : ""));
  }
}
let needsReview = false;
console.log("最近 " + days + " 天的模块规则检查（只统计保留的日志，多模块同一次算一次）");
for (const agent of [...agents, "未知"]) {
  const all = entries.filter((row) => row.agent === agent);
  const recent = all.filter((row) => Date.parse(row.time) >= since);
  if (!recent.length && agent === "未知") continue;
  const modules = new Set();
  let hasRead = false;
  let missed = 0, errors = 0;
  for (const { result } of recent) {
    if (result === "出错放行") errors++;
    if (typeof result !== "object") continue;
    if (Object.values(result).includes("出错放行")) errors++;
    if (Object.values(result).includes("已读放行")) hasRead = true;
    const missing = Object.keys(result).filter((dir) => result[dir] === "漏读拦下");
    if (missing.length) missed++;
    for (const dir of missing) modules.add(dir);
  }
  console.log(agent + " 跑了 " + recent.length + " 次，漏读 " + missed + " 次，出错 " + errors +
    " 次，最近一次运行 " + (all.at(-1)?.time ?? "无记录"));
  if (modules.size) console.log("  漏读的模块有 " + [...modules].sort().join("、"));
  if (missed >= 5 && !hasRead) console.log("  可能是对话记录格式变了，钩子认不出来。请回放一条确实读过模块规则的会话核对。");
  if (!recent.length) console.log("  可能没启用，请" + checks[agent] + "，确认能运行 node 和 git。");
  if (agent === "未知" || !all.length) continue;
  const audit = auditSessions(agent, all, repo, Math.max(since, oldest));
  console.log("  " + agent + " 执行过匹配工具却无钩子记录 " + audit.missing.length + " 个，归属不明 " + audit.unknown + " 个");
  listSessions(audit.missing);
  if (audit.overlap.length) {
    console.log("  启用交界待核对 " + audit.overlap.length + " 个（首条日志前开始、之后执行过工具，不计入缺记录数）");
    listSessions(audit.overlap);
  }
  if (audit.unreadable) console.log("  无法读取的会话文件有 " + audit.unreadable + " 份");
  needsReview ||= audit.missing.length > 0 || audit.overlap.length > 0;
}
if (needsReview) console.log("无记录可能因为旧分支缺少脚本、钩子未启用或日志写入失败，请核对。时间为 UTC。");
if (damaged) console.log("无法解析的日志行数为 " + damaged);

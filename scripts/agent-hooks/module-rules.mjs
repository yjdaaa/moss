import { readFileSync, statSync } from "node:fs";
import { resolve, join } from "node:path";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { homedir } from "node:os";
import { listRequiredAgentModules } from "../check-repo-hygiene.mjs";
import { agents, record, repository } from "./log.mjs";
import { locate, readModules, targets } from "./paths.mjs";

const deadline = Date.now() + 7000;
const requested = process.argv.at(-1);
let agent = agents.find((a) => a.toLowerCase() === requested.toLowerCase());
let session = "", key;
const modules = new Map();

function identify(input) {
  const name = input.toolCall?.name ?? input.tool_name;
  agent ??= input.toolCall ? "Antigravity" : name === "apply_patch" || input.turn_id ? "Codex" : "Claude";
  const id = input.conversationId ?? input.session_id ?? input.sessionId;
  if (typeof id === "string" && id.length <= 256 && !/[\s/\\]/.test(id)) session = id;
  const transcript = input.transcriptPath ?? input.transcript_path;
  key = session || (typeof transcript === "string" && transcript);
  if (!key || (input.hook_event_name ?? input.hookEventName ?? "PreToolUse") !== "PreToolUse") throw Error();
}

// 文件和命令解析隔离在工作线程，主线程即使遇到阻塞或超时仍可记录并放行。
function inspect(input, root, claude) {
  const name = input.toolCall?.name ?? input.tool_name;
  const transcript = input.transcriptPath ?? input.transcript_path;
  const args = input.toolCall?.args ?? input.tool_input;
  const cwd = resolve(input.cwd || process.cwd(), args?.workdir || args?.Cwd || ".");
  const files = targets(name, args, cwd, root);
  if (files.length) {
    const dirs = listRequiredAgentModules(root).sort((a, b) => b.length - a.length);
    for (const file of files) {
      const item = locate(root, cwd, dirs, file);
      if (!item || item.rules || modules.has(item.dir)) continue;
      const path = join(root, item.dir, "AGENTS.md");
      modules.set(item.dir, null);
      if (!statSync(path).isFile()) throw Error();
      modules.set(item.dir, readFileSync(path, "utf8"));
    }
    if (modules.size && transcript) {
      const path = resolve(cwd, transcript.replace(/^~[/\\]/, () => homedir() + "/"));
      const info = statSync(path, { throwIfNoEntry: false });
      if (info && (!info.isFile() || info.size > 128 * 1024 * 1024)) throw Error();
      if (info) return readModules(readFileSync(path, "utf8"), root, cwd, dirs, claude);
    }
  }
  return new Set();
}

function check(input, root) {
  return new Promise((resolveCheck) => {
    const worker = new Worker(new URL(import.meta.url), {
      workerData: { input, root, claude: agent === "Claude" }, execArgv: [],
    });
    const timeout = setTimeout(() => {
      worker.terminate();
      resolveCheck(null);
    }, Math.max(1, deadline - Date.now()));
    worker.once("message", resolveCheck);
    worker.once("error", () => resolveCheck(null));
    worker.once("exit", () => {
      clearTimeout(timeout);
      resolveCheck(null);
    });
  });
}

async function run() {
  let checked;
  const { root, dir } = repository();
  const timer = setTimeout(() => process.stdin.destroy(Error()), Math.max(1, deadline - Date.now()));
  try {
    let raw = "";
    process.stdin.setEncoding("utf8");
    for await (const chunk of process.stdin) {
      raw += chunk;
      if (raw.length > 8 * 1024 * 1024) throw Error();
    }
    const input = JSON.parse(raw);
    identify(input);
    clearTimeout(timer);
    checked = await check(input, root);
  } catch { checked = null; }
  finally { clearTimeout(timer); }
  const reason = record(dir, agent ?? "未知", session, key, checked?.modules ?? modules, checked?.seen, deadline);
  if (reason) console.log(JSON.stringify(agent === "Antigravity" ? { decision: "deny", reason } :
    { hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: reason } }));
}

// 无法定位 Git 或写入日志时仍须放行，不能把原始异常（可能含输入）打到输出。
if (!isMainThread) {
  const { input, root, claude } = workerData;
  let seen;
  try { seen = inspect(input, root, claude); } catch { seen = null; }
  parentPort.postMessage({ modules, seen });
} else if (process.env.MOSS_AGENT_HOOKS_OFF !== "1") {
  run().catch(() => { console.error("模块规则钩子出错放行，无法写入记录。"); });
}

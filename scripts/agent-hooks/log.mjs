import { execFileSync } from "node:child_process";
import { appendFileSync, mkdirSync, readFileSync, renameSync, rmdirSync, statSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { createHash } from "node:crypto";

export const agents = ["Claude", "Codex", "Antigravity"];

export function repository() {
  const [root, common] = execFileSync("git", ["rev-parse", "--show-toplevel", "--git-common-dir"],
    { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: 1500 }).trimEnd().split(/\r?\n/);
  return { root, dir: resolve(common, "moss-agent-hooks") };
}

export function optional(file) {
  try { return readFileSync(file, "utf8"); }
  catch (e) {
    if (e.code !== "ENOENT") throw e;
    return "";
  }
}

function atomic(file, content) {
  writeFileSync(file + ".next", content, { mode: 0o600 });
  renameSync(file + ".next", file);
}

// 轮转、会话检查和追加共用短临界区。钩子被宿主强杀时遗留的空锁目录可回收。
export function record(dir, agent, session, key, modules, seen, deadline) {
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const lock = join(dir, "lock");
  const wait = new Int32Array(new SharedArrayBuffer(4));
  while (true) {
    try { mkdirSync(lock); break; }
    catch (e) {
      if (e.code !== "EEXIST" || Date.now() > deadline + 800) throw e;
      if (Date.now() - statSync(lock, { throwIfNoEntry: false })?.mtimeMs > 15000) {
        try { rmdirSync(lock); } catch { /* 另一进程已回收 */ }
      }
      Atomics.wait(wait, 0, 0, 5);
    }
  }
  try {
    const result = Object.create(null);
    let reason;
    try {
      if (!seen || Date.now() >= deadline) throw Error();
      if (modules.size) {
        const id = createHash("sha256").update(JSON.stringify([agent, key])).digest("hex");
        const state = join(dir, id + ".json");
        const denied = new Set(JSON.parse(optional(state) || "[]"));
        const missing = [];
        for (const [mod, rules] of modules) {
          if (denied.has(mod)) result[mod] = "重试放行";
          else if (seen.has(mod)) result[mod] = "已读放行";
          else {
            denied.add(mod);
            missing.push(mod + "/AGENTS.md\n" + rules);
            result[mod] = "漏读拦下";
          }
        }
        if (missing.length) {
          atomic(state, JSON.stringify([...denied]));
          reason = missing.join("\n\n") + "\n看完按规则重试，同一会话不会再拦";
        }
      }
    } catch {
      seen = null;
    }
    if (!seen) for (const mod of modules.keys()) result[mod] = "出错放行";
    const entry = { time: new Date().toISOString(), agent, session,
      result: modules.size ? result : seen ? "已读放行" : "出错放行" };
    const file = join(dir, "log.jsonl");
    const line = JSON.stringify(entry) + "\n";
    const size = statSync(file, { throwIfNoEntry: false })?.size ?? 0;
    if (size + Buffer.byteLength(line) > 2 * 1024 * 1024) {
      const bytes = readFileSync(file);
      const start = bytes.indexOf(10, Math.floor(size / 2));
      atomic(file, bytes.subarray(start + 1).toString() + line);
    } else appendFileSync(file, line, { mode: 0o600 });
    return reason;
  } finally { rmdirSync(lock); }
}

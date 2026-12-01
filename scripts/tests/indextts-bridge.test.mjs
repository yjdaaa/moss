import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import test from "node:test";
import { REPO_ROOT } from "../verify.mjs";

function hasPython3() {
  const probe = spawnSync("python3", ["-I", "-c", "import sys"], { encoding: "utf8" });
  return !probe.error && probe.status === 0;
}

test(
  "indextts_server.py 纯 Python 单测（python3 -I：浮点双量级量化、采样率映射、依赖报错与回环默认门禁）",
  { skip: !hasPython3() && "当前环境未安装 python3" },
  () => {
    const script = join(REPO_ROOT, "scripts", "voice-bridge", "test_indextts_server.py");
    const res = spawnSync("python3", ["-I", "-B", script], {
      cwd: REPO_ROOT,
      encoding: "utf8",
    });
    assert.equal(
      res.status,
      0,
      `indextts_server.py 单测失败 (exit=${res.status}):\nSTDOUT:\n${res.stdout}\nSTDERR:\n${res.stderr}`,
    );
  },
);

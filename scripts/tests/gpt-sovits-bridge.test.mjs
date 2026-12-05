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
  "gpt_sovits_server.py 纯 Python 单测（python3 -I：请求白名单、参考录音只取自 voices 目录、时长规则、只有 POST /tts、令牌与跨源门禁）",
  { skip: !hasPython3() && "当前环境未安装 python3" },
  () => {
    const script = join(REPO_ROOT, "scripts", "voice-bridge", "test_gpt_sovits_server.py");
    const res = spawnSync("python3", ["-I", "-B", script], {
      cwd: REPO_ROOT,
      encoding: "utf8",
    });
    assert.equal(
      res.status,
      0,
      `gpt_sovits_server.py 单测失败 (exit=${res.status}):\nSTDOUT:\n${res.stdout}\nSTDERR:\n${res.stderr}`,
    );
  },
);

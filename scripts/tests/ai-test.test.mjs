// MOSS AI 自主测试命令（scripts/ai-test.mjs）单元测试与防过期门禁检查：
// - 只用临时目录与本地 127.0.0.1 假服务，绝不访问正在运行的 MOSS、真实运行目录、真实设备或付费接口；
// - 假服务结果仅用于验证命令逻辑，不作为任何实机验收证据。

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { executeAiTest, parseAiTestArgs } from "../ai-test.mjs";
import { CSV_LEADING_HEADERS, buildArchiveArgs, buildSamplesCsv, compareArchives } from "../ai-test/archive.mjs";
import {
  L0_SCENARIOS_PATH,
  REGISTRY_PATH,
  loadRegistry,
  probeLocalLaserWeb,
  translateChildScriptOutcome,
} from "../ai-test/runners.mjs";
import { computeLatencyStats, diagnoseSamples, summarizeSampleGroups } from "../ai-test/stats.mjs";
import { encodeWavPcm16 } from "../voice-bench/asr-bench.mjs";
import { percentile } from "../voice-bench/bench-common.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const CLI_PATH = join(REPO_ROOT, "scripts", "ai-test.mjs");
const SKILL_PATH = join(REPO_ROOT, ".agents", "skills", "moss-test", "SKILL.md");

const VALID_EVIDENCE = new Set([
  "simulated",
  "software",
  "local_real",
  "cloud_real",
  "device_real",
  "device_readonly",
  "device_dryrun",
]);

function makeTempDir(prefix = "moss-ai-test-") {
  return mkdtempSync(join(tmpdir(), prefix));
}

function runCli(args, envExtra = {}) {
  return spawnSync(process.execPath, [CLI_PATH, ...args], {
    cwd: REPO_ROOT,
    env: { ...process.env, ...envExtra },
    encoding: "utf8",
    timeout: 20_000,
  });
}

function makeMinimalWav() {
  // 0.25s 16kHz PCM16 静音 WAV（供本地假服务测试 audio_wav_base64 透传）
  const pcm = Buffer.alloc(16_000 * 2 * 0.25);
  return encodeWavPcm16(pcm, 16_000);
}

async function startFakeDebugServer(handler) {
  const requests = [];
  let inFlight = 0;
  let maxConcurrent = 0;

  const server = http.createServer(async (req, res) => {
    inFlight += 1;
    if (inFlight > maxConcurrent) maxConcurrent = inFlight;
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const rawBody = Buffer.concat(chunks).toString("utf8");
    let jsonBody = null;
    try {
      jsonBody = rawBody ? JSON.parse(rawBody) : null;
    } catch {
      jsonBody = null;
    }
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const rec = {
      method: req.method,
      path: url.pathname,
      query: Object.fromEntries(url.searchParams.entries()),
      headers: req.headers,
      body: jsonBody,
    };
    requests.push(rec);
    try {
      await handler(rec, req, res, requests.length);
    } finally {
      inFlight -= 1;
    }
  });

  await new Promise((resolvePromise) => server.listen(0, "127.0.0.1", resolvePromise));
  const port = server.address().port;
  return {
    port,
    requests,
    getMaxConcurrent: () => maxConcurrent,
    close: () => new Promise((r) => server.close(r)),
  };
}

function writeFakeDebugRuntime(rtDir, port, token = "fake-debug-token-0123456789abcdef") {
  const debugDir = join(rtDir, "debug");
  mkdirSync(debugDir, { recursive: true });
  writeFileSync(join(debugDir, "voice-debug.json"), JSON.stringify({ port }), "utf8");
  writeFileSync(join(debugDir, "voice-debug.token"), token, "utf8");
  return token;
}

function sampleManifest(overrides = {}) {
  return {
    schema_version: 1,
    app_version: "0.9.0-test",
    expires_at: "2026-12-26T12:00:00Z",
    voice_service_running: true,
    busy: { test_running: false, voice_turn_active: false, laser_job_active: false },
    quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
    slots: [
      {
        slot: "draw_image",
        bound: true,
        provider_id: "p_img",
        provider_name: "假图像供应商",
        model_id: "img-v1",
        protocol: "openai_compat",
        may_bill: "no",
        reserve: 0,
        available: true,
        unavailable_reason: null,
        next_step: null,
      },
      {
        slot: "voice_llm",
        bound: true,
        provider_id: "p_llm",
        provider_name: "假对话供应商",
        model_id: "llm-fast",
        protocol: "openai_compat",
        may_bill: "yes",
        reserve: 1,
        available: true,
        unavailable_reason: null,
        next_step: null,
      },
      {
        slot: "voice_asr",
        bound: true,
        provider_id: "p_asr",
        provider_name: "假识别供应商",
        model_id: "asr-v1",
        protocol: "openai_compat",
        may_bill: "yes",
        reserve: 1,
        available: true,
        unavailable_reason: null,
        next_step: null,
      },
    ],
    tests: [
      {
        id: "ai.chain",
        domain: "voice",
        method: "POST",
        path: "/debug/v1/voice/chain-test",
        risk: "safe",
        may_bill: "yes",
        reserve: 4,
        available: true,
        unavailable_reason: null,
        next_step: null,
      },
    ],
    ...overrides,
  };
}

// ---------- 1. 防过期检查 ----------

test("防过期：registry.json 脚本与文档全部存在、字段完整、证据等级合法", () => {
  const reg = loadRegistry();
  assert.equal(reg.schema_version, 1);
  assert.ok(Array.isArray(reg.tests) && reg.tests.length >= 15);
  const seenIds = new Set();

  for (const item of reg.tests) {
    assert.ok(item.id && !seenIds.has(item.id), `重复或空 id: ${item.id}`);
    seenIds.add(item.id);
    for (const key of ["id", "domain", "title", "risk", "may_bill", "requires", "evidence", "runner", "status", "docs"]) {
      assert.ok(Object.hasOwn(item, key), `${item.id} 缺少字段 ${key}`);
    }
    assert.ok(["ready", "planned"].includes(item.status), `${item.id} 非法 status: ${item.status}`);
    assert.ok(["yes", "no", "unknown"].includes(item.may_bill), `${item.id} 非法 may_bill: ${item.may_bill}`);
    assert.ok(VALID_EVIDENCE.has(item.evidence), `${item.id} 非法 evidence: ${item.evidence}`);
    assert.ok(Array.isArray(item.requires));
    assert.ok(Array.isArray(item.docs) && item.docs.length > 0);
    for (const docPath of item.docs) {
      assert.ok(existsSync(join(REPO_ROOT, docPath)), `${item.id} 指向的文档不存在: ${docPath}`);
    }
    if (item.runner.type === "script") {
      assert.ok(existsSync(join(REPO_ROOT, item.runner.script)), `${item.id} 脚本不存在: ${item.runner.script}`);
    }
  }

  for (const senseId of ["camera.capture", "voice.speaker", "voice.memory"]) {
    const found = reg.tests.find((t) => t.id === senseId);
    assert.ok(found, `缺少登记项 ${senseId}`);
    assert.equal(found.status, "ready", `${senseId} 应已实现并标记为 ready`);
    assert.equal(found.runner.type, "debug_api");
  }
});

test("防过期：scripts/{laser,voice}-bench 下全部可执行脚本均已登记", () => {
  const reg = loadRegistry();
  const registeredScripts = new Set(
    reg.tests.filter((t) => t.runner?.script).map((t) => t.runner.script.replace(/\\/g, "/")),
  );
  const internalHelpers = new Set((reg.internal_helpers || []).map((p) => p.replace(/\\/g, "/")));

  for (const dirRel of ["scripts/laser-bench", "scripts/voice-bench"]) {
    const entries = readdirSync(join(REPO_ROOT, dirRel));
    for (const name of entries) {
      if (!name.endsWith(".mjs")) continue;
      const rel = `${dirRel}/${name}`;
      const content = readFileSync(join(REPO_ROOT, rel), "utf8");
      const isExecutable = content.startsWith("#!/") || /process\.argv\[1\]/.test(content);
      if (isExecutable) {
        assert.ok(
          registeredScripts.has(rel),
          `可执行脚本未在 ${REGISTRY_PATH} 中登记：${rel}`,
        );
      } else {
        assert.ok(
          internalHelpers.has(rel) || registeredScripts.has(rel),
          `模块文件未在 registry.json 登记或列入 internal_helpers：${rel}`,
        );
      }
    }
  }
});

test("防过期：L0 / 刀路生成 / L2 场景名与真实源码及 scenarios.json 完全一致", () => {
  const reg = loadRegistry();
  const l0Data = JSON.parse(readFileSync(L0_SCENARIOS_PATH, "utf8"));
  const l0Ids = (l0Data.scenarios || []).map((s) => s.id);
  const expectedGenIds = l0Ids.filter((id) => id.startsWith("gen_")).sort();

  const gcodeTest = reg.tests.find((t) => t.id === "laser.gcode");
  assert.deepEqual([...gcodeTest.runner.default_scenarios].sort(), expectedGenIds);

  // 核对 L2 场景名与 scripts/laser-bench/laser-dryrun-bench.mjs 中 runOne("dryrun_...") 一致
  const dryrunSrc = readFileSync(join(REPO_ROOT, "scripts", "laser-bench", "laser-dryrun-bench.mjs"), "utf8");
  const actualL2Ids = [...dryrunSrc.matchAll(/runOne\(\s*"(dryrun_[^"]+)"/g)].map((m) => m[1]).sort();
  const dryrunTest = reg.tests.find((t) => t.id === "laser.dryrun");
  assert.deepEqual([...dryrunTest.runner.valid_scenarios].sort(), actualL2Ids);
});

test("防过期：真机与付费项不在默认组合中，且拒绝 --all 与无点名运行", () => {
  const reg = loadRegistry();
  for (const id of ["laser.readonly", "laser.dryrun", "voice.live", "voice.e2e", "voice.regression", "camera.capture"]) {
    const def = reg.tests.find((t) => t.id === id);
    assert.equal(def.real_device, true, `${id} 必须标记 real_device: true`);
  }
  for (const id of ["voice.live", "voice.e2e", "voice.regression"]) {
    const def = reg.tests.find((t) => t.id === id);
    assert.equal(def.quota_exempt, true, `${id} 必须标记 quota_exempt: true`);
  }
  assert.throws(() => parseAiTestArgs(["run"]), (err) => err.exitCode === 4);
  assert.throws(() => parseAiTestArgs(["run", "--all"]), (err) => err.exitCode === 4);
});

test("防过期：SKILL 格式（仅 name/description，<200 行）且文档中全部 ai-test.mjs 命令可解析", () => {
  const skillText = readFileSync(SKILL_PATH, "utf8");
  const fmMatch = skillText.match(/^---\n([\s\S]*?)\n---\n([\s\S]*)$/);
  assert.ok(fmMatch, "SKILL.md 缺少 YAML frontmatter");
  const fmKeys = fmMatch[1]
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean)
    .map((l) => l.split(":")[0].trim());
  assert.deepEqual(fmKeys.sort(), ["description", "name"], "SKILL.md frontmatter 只允许 name 与 description");
  const bodyLines = fmMatch[2].split("\n").length;
  assert.ok(bodyLines < 200, `SKILL.md 正文 ${bodyLines} 行，必须 < 200 行`);

  const docsToScan = [
    SKILL_PATH,
    join(REPO_ROOT, "AGENTS.md"),
    join(REPO_ROOT, "docs", "README.md"),
    join(REPO_ROOT, "scripts", "laser-bench", "README.md"),
    join(REPO_ROOT, "scripts", "voice-bench", "README.md"),
  ];
  let checkedCommands = 0;
  for (const docPath of docsToScan) {
    const text = readFileSync(docPath, "utf8");
    for (const line of text.split(/\r?\n/)) {
      const m = line.match(/node\s+scripts\/ai-test\.mjs\s+([^\n`"]+)/);
      if (!m) continue;
      const tokens = m[1].trim().split(/\s+/).filter(Boolean);
      if (tokens.length === 0) continue;
      checkedCommands += 1;
      assert.doesNotThrow(
        () => parseAiTestArgs(tokens),
        `${docPath} 中的命令无法解析：node scripts/ai-test.mjs ${m[1]}`,
      );
    }
  }
  assert.ok(checkedCommands >= 6, `应至少提取校验 6 条文档命令，实际 ${checkedCommands}`);
});

// ---------- 2. 参数白名单与安全边界 ----------

test("参数校验：禁止透传选设备/地址参数、非法场景名与仓库内 --out-dir（退出码 4）", () => {
  const forbidden = [
    "--url",
    "--host",
    "--telnet-port",
    "--port",
    "--serial-port",
    "--mode",
    "--baudrate",
    "--token-file",
  ];
  for (const flag of forbidden) {
    assert.throws(
      () => parseAiTestArgs(["run", "laser.readonly", flag, "127.0.0.1"]),
      (err) => err.exitCode === 4,
      `未拦截禁止参数 ${flag}`,
    );
    assert.throws(
      () => parseAiTestArgs(["run", "laser.dryrun", `${flag}=value`]),
      (err) => err.exitCode === 4,
      `未拦截禁止等号参数 ${flag}=value`,
    );
  }

  // 非法场景名必须在启动子脚本前拦截
  assert.throws(() => parseAiTestArgs(["run", "laser.sim", "--scenario", "no_such_scenario"]), (err) => err.exitCode === 4);
  assert.throws(() => parseAiTestArgs(["run", "laser.gcode", "--scenario", "send_text_complete"]), (err) => err.exitCode === 4);
  assert.throws(() => parseAiTestArgs(["run", "laser.dryrun", "--scenario", "typo_scene"]), (err) => err.exitCode === 4);

  // --out-dir 落在仓库内必须拒绝
  const res = runCli(["run", "camera.capture", "--out-dir", join(REPO_ROOT, "tmp-bad-archive"), "--json"]);
  assert.equal(res.status, 4);
});

// ---------- 3. MOSS 未开 / planned 项（真实性核心） ----------

test("MOSS 未开时：list 与 doctor 可用，run ai.slot / laser.readonly / planned 全部退出 3 且不报通过", () => {
  const emptyRt = makeTempDir("moss-empty-rt-");
  try {
    const listRes = runCli(["list", "--runtime-dir", emptyRt, "--json"]);
    assert.equal(listRes.status, 0, listRes.stderr);
    const listObj = JSON.parse(listRes.stdout.trim());
    assert.equal(listObj.manifest_connected, false);
    assert.ok(listObj.tests.length >= 15);

    const docRes = runCli(["doctor", "--runtime-dir", emptyRt, "--json"]);
    assert.equal(docRes.status, 0, docRes.stderr);
    const docObj = JSON.parse(docRes.stdout.trim());
    assert.equal(docObj.manifest_connected, false);
    assert.equal(docObj.checks.debug_switch.ok, false);
    assert.equal(docObj.checks.debug_switch.owner, "user");

    const slotRes = runCli(["run", "ai.slot", "--slot", "voice_llm", "--runtime-dir", emptyRt, "--json"]);
    assert.equal(slotRes.status, 3, slotRes.stderr);
    const slotObj = JSON.parse(slotRes.stdout.trim());
    assert.equal(slotObj.status, "not_tested");
    assert.equal(slotObj.results[0].valid_samples, 0);
    assert.equal(slotObj.not_tested.length, 1);

    const l1Res = runCli(["run", "laser.readonly", "--runtime-dir", emptyRt, "--json"]);
    assert.equal(l1Res.status, 3, l1Res.stderr);
    const l1Obj = JSON.parse(l1Res.stdout.trim());
    assert.equal(l1Obj.status, "not_tested");
    assert.equal(l1Obj.results[0].valid_samples, 0);

    for (const pid of ["camera.capture", "voice.speaker", "voice.memory"]) {
      const pRes = runCli(["run", pid, "--runtime-dir", emptyRt, "--json"]);
      assert.equal(pRes.status, 3, `${pid} 应退出 3`);
      const pObj = JSON.parse(pRes.stdout.trim());
      assert.equal(pObj.status, "not_tested");
      assert.match(pObj.not_tested[0].reason, /未连接|未找到|调试/);
    }
  } finally {
    rmSync(emptyRt, { recursive: true, force: true });
  }
});

// ---------- 4. 本地假服务全链路测试 ----------

test("假服务：付费槽位缺 --accept-cost 时 0 次 POST 请求；draw_image 免费检查无需 --accept-cost", async () => {
  const rtDir = makeTempDir("moss-fake-cost-");
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sampleManifest()));
      return;
    }
    if (rec.path === "/debug/v1/ai/slots/draw_image/test") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          slot: "draw_image",
          provider_id: "p_img",
          provider_name: "假图像供应商",
          model_id: "img-v1",
          protocol: "openai_compat",
          elapsed_ms: 85,
          stages: null,
          http_status: 200,
          warning: null,
          error: null,
          quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
        }),
      );
      return;
    }
    res.writeHead(500);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);

    // 1. 付费槽位无 --accept-cost -> 0 次 POST，退出 3
    const blocked = await executeAiTest(["run", "ai.slot", "--slot", "voice_llm", "--runtime-dir", rtDir], {
      silent: true,
    });
    assert.equal(blocked.exitCode, 3);
    assert.equal(blocked.payload.status, "not_tested");
    assert.match(blocked.payload.not_tested[0].reason, /最多消耗 3 次/);
    const postCalls = server.requests.filter((r) => r.method === "POST");
    assert.equal(postCalls.length, 0, "缺 --accept-cost 时绝不能发出任何 POST 请求");

    // 2. draw_image 免费账号检查无需 --accept-cost
    const freeRes = await executeAiTest(
      ["run", "ai.slot", "--slot", "draw_image", "--count", "1", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(freeRes.exitCode, 0);
    assert.equal(freeRes.payload.status, "passed");
    const csv = readFileSync(join(freeRes.archiveDir, "samples.csv"), "utf8");
    assert.ok(csv.startsWith("\uFEFF" + CSV_LEADING_HEADERS.join(",")));
    assert.match(csv, /"账号检查"/);
    assert.match(freeRes.reportMd, /免费账号与连通检查/);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("假服务：单模型串行测速（并发=1）、cold 单列、440Hz 说明、公式注入防护与脱敏", async () => {
  const rtDir = makeTempDir("moss-fake-slot-");
  const secretToken = ["super", "secret", "debug", "token", "abcdef1234567890"].join("-");
  const fakeApiKey = ["sk", "live", "secret1234567890abcdef1234567890"].join("-");
  let callNum = 0;

  const server = await startFakeDebugServer(async (rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      const m = sampleManifest();
      m.slots = m.slots.map((s) => (s.slot === "voice_asr" ? { ...s, model_id: "+asr-model" } : s));
      res.end(JSON.stringify(m));
      return;
    }
    if (rec.path === "/debug/v1/ai/slots/voice_asr/test") {
      callNum += 1;
      await new Promise((r) => setTimeout(r, 15));
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          slot: "voice_asr",
          provider_id: "p_asr",
          provider_name: "=CMD('calc') 供应商",
          model_id: "+asr-model",
          protocol: "openai_compat",
          elapsed_ms: callNum === 1 ? 420 : 120 + callNum * 10,
          stages: { headers_ms: 80, first_reasoning_ms: null, tool_call_ms: null },
          http_status: 200,
          warning: `leak test ${fakeApiKey} Bearer ${secretToken} 192.168.50.9 /dev/cu.usbserial-1420 COM9 ${homedir()}/secret.txt`,
          error: null,
          quota: { unit: "upstream_requests", limit: 100, reserved: callNum, remaining: 100 - callNum },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port, secretToken);
    const res = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_asr", "--count", "3", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(res.exitCode, 0);
    assert.equal(server.getMaxConcurrent(), 1, "并发必须恒为 1");

    // 440 Hz 说明与第一段必先列未测项
    assert.match(res.reportMd, /440 Hz/);
    assert.match(res.reportMd, /只说明通和快，不说明准/);
    assert.ok(res.reportMd.indexOf("## 1. 未测项目与原因") < res.reportMd.indexOf("## 2. 执行总览与证据等级"));

    // run.json 必填元数据检查
    const runMeta = JSON.parse(readFileSync(join(res.archiveDir, "run.json"), "utf8"));
    assert.equal(runMeta.schema_version, 1);
    assert.equal(runMeta.app_version, "0.9.0-test");
    assert.ok(runMeta.git && "commit" in runMeta.git && "dirty" in runMeta.git);
    assert.equal(runMeta.platform, process.platform);
    assert.equal(runMeta.status, "passed");
    assert.ok(runMeta.started_at && runMeta.finished_at);

    // cold 单列且不丢弃
    const group = res.payload.stats_by_group[0];
    assert.equal(group.n, 3);
    assert.equal(group.cold_sample.elapsed_ms, 420);
    assert.equal(group.all.n, 3);
    assert.equal(group.all.p95_ms, null);
    assert.match(group.all.p95_note, /样本不足/);

    // CSV 前 8 列与公式注入防护
    const csv = readFileSync(join(res.archiveDir, "samples.csv"), "utf8");
    assert.ok(csv.startsWith("\uFEFF时间(UTC),用途,供应商,模型,测试方式,供应商ID,结果,耗时(ms),"));
    assert.match(csv, /"'=CMD/);
    assert.match(csv, /"'\+asr-model"/);

    // 全归档脱敏检查
    for (const file of ["run.json", "samples.jsonl", "samples.csv", "summary.json", "report.md"]) {
      const text = readFileSync(join(res.archiveDir, file), "utf8");
      assert.ok(!text.includes(secretToken), `${file} 泄漏了调试令牌`);
      assert.ok(!text.includes(fakeApiKey), `${file} 泄漏了 API Key`);
      assert.ok(!text.includes("192.168.50.9"), `${file} 泄漏了非回环 IP`);
      assert.ok(!text.includes("/dev/cu.usbserial-1420"), `${file} 泄漏了串口路径`);
      assert.ok(!text.includes("COM9"), `${file} 泄漏了 Windows 串口名`);
      assert.ok(!text.includes(homedir()), `${file} 泄漏了本机主目录路径`);
    }
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("假服务：401 立即停止不重试、409 忙只重试一次、中途断连样本作废", async () => {
  const rtDir = makeTempDir("moss-fake-retry-");
  let mode = "auth401";
  let postCount = 0;

  const server = await startFakeDebugServer((rec, req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sampleManifest()));
      return;
    }
    if (rec.path === "/debug/v1/ai/slots/voice_llm/test") {
      postCount += 1;
      if (mode === "auth401") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            ok: false,
            slot: "voice_llm",
            provider_id: "p_llm",
            provider_name: "假对话供应商",
            model_id: "llm-fast",
            protocol: "openai_compat",
            elapsed_ms: 45,
            stages: null,
            http_status: 401,
            warning: null,
            error: { code: "invalid_api_key", category: "authentication", message: "bad key" },
            quota: { unit: "upstream_requests", limit: 100, reserved: 1, remaining: 99 },
          }),
        );
        return;
      }
      if (mode === "busy_then_ok") {
        if (postCount === 1) {
          res.writeHead(409, { "Content-Type": "application/json" });
          res.end(JSON.stringify({ error: "test_busy", message: "忙", next_step: "稍等", retryable: true }));
          return;
        }
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            ok: true,
            slot: "voice_llm",
            provider_id: "p_llm",
            provider_name: "假对话供应商",
            model_id: "llm-fast",
            protocol: "openai_compat",
            elapsed_ms: 90,
            stages: null,
            http_status: 200,
            warning: null,
            error: null,
            quota: { unit: "upstream_requests", limit: 100, reserved: 1, remaining: 99 },
          }),
        );
        return;
      }
      if (mode === "busy_always") {
        res.writeHead(409, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: "voice_turn_active", message: "对话进行中", next_step: "等结束", retryable: true }));
        return;
      }
      if (mode === "disconnect") {
        req.socket.destroy();
        return;
      }
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);

    // 1. 401 立即停止，不发第 2、3 次
    postCount = 0;
    mode = "auth401";
    const r401 = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "3", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true, busyRetryDelayMs: 10 },
    );
    assert.equal(r401.exitCode, 1);
    assert.equal(postCount, 1, "401 后必须立即停止余下样本");
    assert.ok(r401.payload.diagnosis.some((d) => d.owner === "account_config"));

    // 2. 409 忙等一次再试一次成功
    postCount = 0;
    mode = "busy_then_ok";
    const rBusyOk = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "1", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true, busyRetryDelayMs: 10 },
    );
    assert.equal(rBusyOk.exitCode, 0);
    assert.equal(postCount, 2, "409 忙应只重试一次");

    // 3. 409 连续忙只试两次就停（退出 3）
    postCount = 0;
    mode = "busy_always";
    const rBusyFail = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "1", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true, busyRetryDelayMs: 10 },
    );
    assert.equal(rBusyFail.exitCode, 3);
    assert.equal(postCount, 2, "409 连续忙只能重试一次，绝不循环重试");

    // 4. 中途断连样本作废，elapsed_ms=null，不通过
    postCount = 0;
    mode = "disconnect";
    const rDrop = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "2", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true, busyRetryDelayMs: 10 },
    );
    assert.equal(rDrop.exitCode, 1);
    assert.equal(rDrop.payload.status, "error");
    assert.equal(rDrop.payload.results[0].voided_samples, 1);
    const jsonl = readFileSync(join(rDrop.archiveDir, "samples.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));
    assert.equal(jsonl[0].voided, true);
    assert.equal(jsonl[0].elapsed_ms, null);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("假服务：429 配额用尽立即停止不重试、指定模型不存在绝不顶替、list 合并运行时 manifest", async () => {
  const rtDir = makeTempDir("moss-fake-quota-");
  let postCount = 0;

  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sampleManifest()));
      return;
    }
    if (rec.path === "/debug/v1/ai/models") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          slot: rec.query.slot,
          models: [
            { provider_id: "p_llm", provider_name: "假对话供应商", model_id: "llm-fast", protocol: "openai_compat", may_bill: "yes", reserve: 1 },
          ],
        }),
      );
      return;
    }
    if (rec.path === "/debug/v1/ai/slots/voice_llm/test") {
      postCount += 1;
      res.writeHead(429, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: "quota_exhausted", message: "24小时配额已用尽", next_step: "明天再试", retryable: false }));
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);

    // list 合并运行时 manifest
    const listRes = await executeAiTest(["list", "--runtime-dir", rtDir, "--json"], { silent: true });
    assert.equal(listRes.exitCode, 0);
    assert.equal(listRes.payload.manifest_connected, true);
    assert.equal(listRes.payload.app_version, "0.9.0-test");
    assert.equal(listRes.payload.quota.remaining, 100);
    assert.equal(listRes.payload.slots.length, 3);

    // 指定不存在模型 -> 0 次 POST，绝不用默认绑定模型顶替
    postCount = 0;
    const noSub = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--model", "non-existent-model", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(noSub.exitCode, 3);
    assert.equal(postCount, 0);
    assert.match(noSub.payload.not_tested[0].reason, /未用其他模型顶替/);

    // 429 quota_exhausted -> 仅 1 次 POST，不重试，退出 3
    postCount = 0;
    const quotaOut = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "3", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(quotaOut.exitCode, 3);
    assert.equal(postCount, 1, "配额用尽必须立即停止，不重试");
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("假服务：ai.chain 优先选本机真人录音、无录音醒目标明合成音、备用合成单列与 Jev>750ms/未归因耗时归因", async () => {
  const rtNoRec = makeTempDir("moss-chain-norec-");
  const rtWithRec = makeTempDir("moss-chain-rec-");
  const seenBodies = [];

  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sampleManifest()));
      return;
    }
    if (rec.path === "/debug/v1/voice/chain-test") {
      seenBodies.push(rec.body);
      const hasAudio = Boolean(rec.body?.audio_wav_base64);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          failed_step: null,
          total_ms: 2600,
          prepare_ms: 200,
          first_audio_ms: 2300,
          input_source: hasAudio ? "recording" : "synthesized",
          steps: [
            { key: "vad", status: "passed", elapsed_ms: 30, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "silero", source: "local", fallback: false, category: null },
            { key: "asr", status: "passed", elapsed_ms: 150, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "sense_voice", source: "local", fallback: false, category: null },
            { key: "jev", status: "passed", elapsed_ms: 820, first_token_ms: null, provider_id: "p_jev", provider_name: "TypeSafe", model_id: "jev-1.14", source: "cloud", fallback: false, category: null },
            { key: "llm", status: "passed", elapsed_ms: 500, first_token_ms: 200, provider_id: "p_llm", provider_name: "假对话", model_id: "llm-fast", source: "cloud", fallback: false, category: null },
            { key: "tts", status: "passed", elapsed_ms: 200, first_token_ms: 80, provider_id: "local", provider_name: "本机", model_id: "kokoro", source: "local", fallback: !hasAudio, category: null },
          ],
          recognized_chars: 8,
          reply_chars: 12,
          quota: { unit: "upstream_requests", limit: 100, reserved: 4, remaining: 96 },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtNoRec, server.port);
    writeFakeDebugRuntime(rtWithRec, server.port);

    // 1. 无录音 + 备用合成顶替 -> 改用合成音并醒目标明、备用合成不算主链通过（exit 1）、Jev > 750ms -> MOSS 设置、扣除 prepare_ms 后未归因 700ms -> MOSS、备用合成单独归组
    const resSynth = await executeAiTest(
      ["run", "ai.chain", "--count", "1", "--accept-cost", "--runtime-dir", rtNoRec],
      { silent: true },
    );
    assert.equal(resSynth.exitCode, 1);
    assert.equal(seenBodies[0].audio_wav_base64, undefined);
    assert.match(resSynth.reportMd, /合成声音/);
    assert.match(resSynth.reportMd, /主合成未通过，由备用合成顶替/);
    assert.ok(resSynth.payload.stats_by_group.some((g) => g.slot === "voice_tts" && g.fallback === true));
    assert.ok(
      resSynth.payload.diagnosis.some((d) => d.owner === "moss_setting" && d.code === "jev_exceeds_750ms"),
      "Jev 超过 750 ms 应归因为 MOSS 设置",
    );
    assert.ok(
      resSynth.payload.diagnosis.some((d) => d.owner === "moss" && d.code === "unattributed_chain_overhead"),
      "整链未归因耗时偏大应归因为 MOSS",
    );

    // 2. 有真人录音 -> 自动读取并传 audio_wav_base64
    const spDir = join(rtWithRec, "voice-bench", "recordings", "测试说话人");
    mkdirSync(spDir, { recursive: true });
    const wavBuf = makeMinimalWav();
    writeFileSync(join(spDir, "turn_01.wav"), wavBuf);
    writeFileSync(join(spDir, "turn_01.json"), JSON.stringify({ text: "三毫米椴木怎么刻", speaker: "测试说话人" }), "utf8");

    const resRec = await executeAiTest(
      ["run", "ai.chain", "--count", "1", "--accept-cost", "--runtime-dir", rtWithRec],
      { silent: true },
    );
    assert.equal(resRec.exitCode, 0);
    assert.equal(seenBodies[1].audio_wav_base64, wavBuf.toString("base64"));
    assert.match(resRec.reportMd, /本机真人录音/);
  } finally {
    await server.close();
    rmSync(rtNoRec, { recursive: true, force: true });
    rmSync(rtWithRec, { recursive: true, force: true });
  }
});

// ---------- 5. 统计与归因纯函数覆盖 ----------

test("统计：n<5 仅给 min/median/max，n<20 P95 为 null，n>=20 给 P95（复用 bench-common percentile）", () => {
  const s0 = computeLatencyStats([]);
  assert.equal(s0.n, 0);
  assert.equal(s0.median_ms, null);
  assert.equal(s0.p95_ms, null);

  const s3 = computeLatencyStats([300, 100, 200]);
  assert.equal(s3.n, 3);
  assert.equal(s3.min_ms, 100);
  assert.equal(s3.median_ms, 200);
  assert.equal(s3.max_ms, 300);
  assert.equal(s3.p90_ms, null);
  assert.equal(s3.p95_ms, null);

  const s10 = computeLatencyStats([10, 20, 30, 40, 50, 60, 70, 80, 90, 100]);
  assert.equal(s10.n, 10);
  assert.equal(s10.p95_ms, null);
  assert.match(s10.p95_note, /样本不足/);

  const vals20 = Array.from({ length: 20 }, (_, i) => (i + 1) * 10);
  const s20 = computeLatencyStats(vals20);
  assert.equal(s20.n, 20);
  assert.equal(s20.p95_ms, percentile(vals20, 95));
  assert.equal(s20.p95_note, null);
});

test("归因：覆盖 5xx/首字慢第三方、429 待定/多发、401/403 账号配置、400/422 与单测通整链败 MOSS、超时无法区分", () => {
  const diag5xx = diagnoseSamples([
    { mode: "single", slot: "voice_llm", ok: false, voided: false, http_status: 503, category: "server", elapsed_ms: 200 },
  ]);
  assert.equal(diag5xx[0].owner, "third_party");

  const diagSlow = diagnoseSamples([
    { mode: "single", slot: "voice_llm", provider_id: "p1", model_id: "m1", ok: true, voided: false, elapsed_ms: 2100, stages: { headers_ms: 120, first_reasoning_ms: 1950, tool_call_ms: null } },
  ]);
  assert.equal(diagSlow[0].owner, "third_party");

  const diag429Pending = diagnoseSamples(
    [{ mode: "single", slot: "voice_llm", ok: false, voided: false, http_status: 429, category: "rate_limit", elapsed_ms: 80 }],
    { concurrency: 1 },
  );
  assert.equal(diag429Pending[0].owner, "pending");

  const diag429Burst = diagnoseSamples(
    [{ mode: "single", slot: "voice_llm", ok: false, voided: false, http_status: 429, category: "rate_limit", elapsed_ms: 80 }],
    { suspectedLocalBurst: true },
  );
  assert.equal(diag429Burst[0].owner, "moss");

  const diag422 = diagnoseSamples([
    { mode: "single", slot: "draw_text", ok: false, voided: false, http_status: 422, category: "invalid_request", elapsed_ms: 50 },
  ]);
  assert.equal(diag422[0].owner, "moss");

  const diagSinglePassChainFail = diagnoseSamples([
    { mode: "single", slot: "voice_llm", provider_id: "p1", model_id: "m1", ok: true, voided: false, elapsed_ms: 150 },
    {
      mode: "chain",
      ok: false,
      voided: false,
      elapsed_ms: 400,
      prepare_ms: 50,
      steps: [{ key: "llm", status: "failed", provider_id: "p1", model_id: "m1", elapsed_ms: 200, source: "cloud", fallback: false, category: "application" }],
    },
  ]);
  assert.ok(diagSinglePassChainFail.some((d) => d.owner === "moss" && d.code === "single_pass_chain_fail"));

  const diagTimeout = diagnoseSamples([
    { mode: "single", slot: "voice_llm", ok: false, voided: false, http_status: null, category: "timeout", elapsed_ms: 15000 },
  ]);
  assert.equal(diagTimeout[0].owner, "indeterminate");
});

// ---------- 6. 子脚本退出码与 summary 翻译（零样本绝不通过） ----------

test("子脚本翻译：L1/L2 precheckBlocked→3、L2 0/0 退出 0 拦截、激光安全违反→2、tts-bench 2→4", () => {
  // L1 precheckBlocked (blockReason) + exit 1 -> not_tested (3)
  const l1Blocked = translateChildScriptOutcome({
    kind: "laser_readonly",
    childExitCode: 1,
    summary: { precheckBlocked: true, blockReason: "未连接激光机", connected: false, safetyViolationCount: 0 },
  });
  assert.equal(l1Blocked.status, "not_tested");
  assert.equal(l1Blocked.exit_code, 3);

  // L1 connected=false 即使退出 0 也不得通过
  const l1NoConn = translateChildScriptOutcome({
    kind: "laser_readonly",
    childExitCode: 0,
    summary: { precheckBlocked: false, connected: false, safetyViolationCount: 0 },
  });
  assert.equal(l1NoConn.status, "not_tested");
  assert.equal(l1NoConn.exit_code, 3);

  // L2 precheckBlocked (precheckReason) + exit 1 -> not_tested (3)
  const l2Blocked = translateChildScriptOutcome({
    kind: "laser_dryrun",
    childExitCode: 1,
    summary: { precheckBlocked: true, precheckReason: "空跑开关未开", totalScenarios: 0, passedScenarios: 0, safetyViolationCount: 0 },
  });
  assert.equal(l2Blocked.status, "not_tested");
  assert.equal(l2Blocked.exit_code, 3);

  // L2 0/0 退出 0 -> 绝不通过（exit 1）
  const l2Zero = translateChildScriptOutcome({
    kind: "laser_dryrun",
    childExitCode: 0,
    summary: { precheckBlocked: false, totalScenarios: 0, passedScenarios: 0, safetyViolationCount: 0, errorViolationCount: 0 },
  });
  assert.notEqual(l2Zero.status, "passed");
  assert.equal(l2Zero.exit_code, 1);

  // M7: L2 全部选中场景均未测（如断点不可用/固件不支持回零）-> 如实返回 not_tested(3)
  const l2AllNotTested = translateChildScriptOutcome({
    kind: "laser_dryrun",
    childExitCode: 1,
    summary: {
      precheckBlocked: false,
      totalScenarios: 0,
      passedScenarios: 0,
      failedScenarios: 0,
      notTestedScenarios: 1,
      safetyViolationCount: 0,
      errorViolationCount: 0,
      scenarios: [{ id: "dryrun_cancel_and_resume", status: "not_tested" }],
    },
  });
  assert.equal(l2AllNotTested.status, "not_tested");
  assert.equal(l2AllNotTested.exit_code, 3);

  // M7: L2 部分通过 + 部分未测 -> 透传未测备注，不隐藏未测场景
  const l2PartialNotTested = translateChildScriptOutcome({
    kind: "laser_dryrun",
    childExitCode: 0,
    summary: {
      precheckBlocked: false,
      totalScenarios: 5,
      passedScenarios: 5,
      failedScenarios: 0,
      notTestedScenarios: 1,
      safetyViolationCount: 0,
      errorViolationCount: 0,
      scenarios: [
        { id: "dryrun_framing", status: "passed" },
        { id: "dryrun_home", status: "not_tested" },
      ],
    },
  });
  assert.equal(l2PartialNotTested.status, "passed");
  assert.ok(
    (l2PartialNotTested.notes || []).some((n) => n.includes("dryrun_home")),
    `统一命令必须如实透传未测场景说明：${JSON.stringify(l2PartialNotTested)}`,
  );

  // M2/M7: L2 存在未确认停稳作业 -> 即使其他字段正常也必须判 failed 且提示人工确认
  const l2UnconfirmedStop = translateChildScriptOutcome({
    kind: "laser_dryrun",
    childExitCode: 1,
    summary: {
      precheckBlocked: false,
      totalScenarios: 1,
      passedScenarios: 0,
      failedScenarios: 1,
      safetyViolationCount: 0,
      errorViolationCount: 1,
      unconfirmedStop: true,
    },
  });
  assert.equal(l2UnconfirmedStop.status, "failed");
  assert.match(l2UnconfirmedStop.reason || "", /可能仍在运动，请到机器旁确认，必要时按实体急停/);

  // 激光安全违反 -> exit 2
  const l0Safety = translateChildScriptOutcome({
    kind: "laser_sim",
    childExitCode: 2,
    summary: { totalScenarios: 1, passedScenarios: 0, failedScenarios: 1, safetyViolationCount: 1 },
  });
  assert.equal(l0Safety.exit_code, 2);

  // tts-bench 退出码 2 -> 参数错误（4）
  const ttsArgErr = translateChildScriptOutcome({
    kind: "voice_tts",
    childExitCode: 2,
    summary: null,
    stderr: "参数错误",
  });
  assert.equal(ttsArgErr.exit_code, 4);
});

test("子脚本费用门禁：voice.asr --models cloud 与 voice.live / voice.e2e 缺 --accept-cost 退出 3 且不启动子脚本", async () => {
  const rtDir = makeTempDir("moss-script-cost-");
  try {
    const asrCloud = await executeAiTest(
      ["run", "voice.asr", "--models", "cloud", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(asrCloud.exitCode, 3);
    assert.equal(asrCloud.payload.status, "not_tested");
    assert.match(asrCloud.payload.not_tested[0].reason, /--accept-cost/);

    const liveNoConsent = await executeAiTest(
      ["run", "voice.live", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(liveNoConsent.exitCode, 3);
    assert.match(liveNoConsent.payload.not_tested[0].reason, /不受 24 小时 100 次调试配额限制/);

    const e2eNoConsent = await executeAiTest(
      ["run", "voice.e2e", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(e2eNoConsent.exitCode, 3);
    assert.match(e2eNoConsent.payload.not_tested[0].reason, /不受 24 小时 100 次调试配额限制/);
  } finally {
    rmSync(rtDir, { recursive: true, force: true });
  }
});

// ---------- 7. compare 跨次对比与证据等级不一致警示 ----------

test("compare：对比两次归档延迟变化，并警示不同证据等级不可顶替", () => {
  const dirA = makeTempDir("moss-cmp-a-");
  const dirB = makeTempDir("moss-cmp-b-");
  try {
    const samplesA = [
      { mode: "single", test_id: "ai.slot", slot: "voice_llm", provider_id: "p1", provider_name: "P1", model_id: "m1", ok: true, voided: false, cold: true, elapsed_ms: 300, evidence: "local_real" },
      { mode: "single", test_id: "ai.slot", slot: "voice_llm", provider_id: "p1", provider_name: "P1", model_id: "m1", ok: true, voided: false, cold: false, elapsed_ms: 200, evidence: "local_real" },
    ];
    const samplesB = [
      { mode: "single", test_id: "ai.slot", slot: "voice_llm", provider_id: "p1", provider_name: "P1", model_id: "m1", ok: true, voided: false, cold: true, elapsed_ms: 500, evidence: "cloud_real" },
      { mode: "single", test_id: "ai.slot", slot: "voice_llm", provider_id: "p1", provider_name: "P1", model_id: "m1", ok: true, voided: false, cold: false, elapsed_ms: 400, evidence: "cloud_real" },
    ];
    writeFileSync(
      join(dirA, "summary.json"),
      JSON.stringify({
        run_id: "run-a",
        status: "passed",
        results: [{ test_id: "ai.slot", status: "passed", evidence: "local_real", valid_samples: 2 }],
        stats_by_group: summarizeSampleGroups(samplesA),
      }),
    );
    writeFileSync(
      join(dirB, "summary.json"),
      JSON.stringify({
        run_id: "run-b",
        status: "passed",
        results: [{ test_id: "ai.slot", status: "passed", evidence: "cloud_real", valid_samples: 2 }],
        stats_by_group: summarizeSampleGroups(samplesB),
      }),
    );

    const cmp = compareArchives(dirA, dirB);
    assert.equal(cmp.tests[0].evidence_mismatch, true);
    assert.ok(cmp.warnings.length >= 1, "证据等级不一致时必须发出警示");
    assert.equal(cmp.groups[0].median_delta_ms, 200);
    assert.equal(cmp.groups[0].p95_delta_ms, null);

    // CLI compare --json 验证
    const cliRes = runCli(["compare", dirA, dirB, "--json"]);
    assert.equal(cliRes.status, 0, cliRes.stderr);
    const parsed = JSON.parse(cliRes.stdout.trim());
    assert.equal(parsed.baseline.run_id, "run-a");
    assert.equal(parsed.target.run_id, "run-b");
  } finally {
    rmSync(dirA, { recursive: true, force: true });
    rmSync(dirB, { recursive: true, force: true });
  }
});

test("CSV 导出：无耗时样本写空串绝不写 0，且严格保持前 8 列顺序", () => {
  const csv = buildSamplesCsv([
    {
      at: "2026-12-25T10:00:00Z",
      test_id: "ai.slot",
      mode: "single",
      slot: "voice_llm",
      provider_id: "p1",
      provider_name: "供应商A",
      model_id: "m1",
      ok: false,
      voided: true,
      elapsed_ms: null,
      evidence: "cloud_real",
    },
  ]);
  const lines = csv.replace(/^\uFEFF/, "").trim().split("\r\n");
  assert.deepEqual(lines[0].split(",").slice(0, 8), [...CSV_LEADING_HEADERS]);
  const cols = lines[1].split(",");
  assert.equal(cols[6], '"失败"');
  assert.equal(cols[7], '""', "未测到耗时应为空串，绝不能填 0");
});

// ---------- 8. 续修回归测试（1–9 条） ----------

test("续修 #1：probeLocalLaserWeb 只认 laser_connected===true，请求失败不冒充空闲", async () => {
  const rtDir = makeTempDir("moss-probe-laser-");
  let stopStatus = 200;
  let sysStatus = 200;
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/api/health") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (rec.path === "/api/system/info") {
      res.writeHead(sysStatus, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          result: {
            laser_connected: false,
            laser_verified_connection: { mode: "network", fields: { network_host: "192.168.1.9" } },
            laser_dry_run_enabled: false,
          },
        }),
      );
      return;
    }
    if (rec.path === "/api/jobs/stop-targets") {
      res.writeHead(stopStatus, { "Content-Type": "application/json" });
      res.end(stopStatus === 200 ? JSON.stringify({ result: { jobs: [] } }) : "error");
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFileSync(
      join(rtDir, "settings.json"),
      JSON.stringify({
        web_port: server.port,
        laser_verified_connection: { mode: "network", fields: { network_host: "192.168.1.9" } },
      }),
      "utf8",
    );

    // 仅记住过历史连接但当前 laser_connected=false -> 必须判未连接
    const p1 = await probeLocalLaserWeb({ runtimeDir: rtDir });
    assert.equal(p1.laser_connected, false, "历史 laser_verified_connection 绝不能冒充当前已连接");

    // /api/jobs/stop-targets 请求失败 -> laser_idle 必须为 null（未知），绝不能判为 true
    stopStatus = 500;
    const p2 = await probeLocalLaserWeb({ runtimeDir: rtDir });
    assert.equal(p2.laser_idle, null, "stop-targets 失败时不得假定空闲");

    // /api/system/info 失败 -> laser_connected 必须为 null，laser.readonly 必须退出 3
    sysStatus = 500;
    const p3 = await probeLocalLaserWeb({ runtimeDir: rtDir });
    assert.equal(p3.laser_connected, null);
    const l1 = await executeAiTest(["run", "laser.readonly", "--runtime-dir", rtDir], { silent: true });
    assert.equal(l1.exitCode, 3);
    assert.equal(l1.payload.status, "not_tested");
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("M1：旧版 MOSS 缺少 laser_bench_run_lease=true 时，probeLocalLaserWeb 与 run laser.dryrun 必须拒绝并提示更新 MOSS（零运动请求）", async () => {
  const rtDir = makeTempDir("moss-m1-old-laser-");
  const motionHits = [];
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/api/health") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (rec.path === "/api/system/info") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          success: true,
          result: {
            version: "0.6.0-old", laser_bench_dry_run_enforced: true,
            laser_connected: true,
            laser_dry_run_enabled: true,
          },
        }),
      );
      return;
    }
    if (rec.path === "/api/jobs/stop-targets") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ success: true, result: { jobs: [] } }));
      return;
    }
    motionHits.push(`${rec.method} ${rec.path}`);
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ success: true, result: {} }));
  });
  try {
    writeFileSync(join(rtDir, "settings.json"), JSON.stringify({ web_port: server.port }), "utf8");
    const probed = await probeLocalLaserWeb({ runtimeDir: rtDir });
    assert.equal(probed.reachable, true);
    assert.equal(probed.laser_bench_run_lease, false);

    const runRes = await executeAiTest(["run", "laser.dryrun", "--runtime-dir", rtDir], { silent: true });
    assert.equal(runRes.exitCode, 3, `旧版 MOSS 必须按 not_tested(3) 拒绝，实际：${JSON.stringify(runRes.payload)}`);
    assert.equal(runRes.payload.status, "not_tested");
    const combinedMsg = `${runRes.payload.not_tested?.[0]?.reason || ""} ${runRes.payload.not_tested?.[0]?.next_step || ""}`;
    assert.match(combinedMsg, /请先更新\s*MOSS/, `必须提示请先更新 MOSS，实际：${combinedMsg}`);
    assert.deepEqual(motionHits, [], `旧版 MOSS 阻断时绝不得发出任何运动/设备请求，实际：${motionHits.join(", ")}`);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("续修 #2：first_token_ms 不造假，headers_ms/first_reasoning_ms/first_audio_ms/prepare_ms 各自本名成列", async () => {
  const rtDir = makeTempDir("moss-no-fake-ft-");
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sampleManifest()));
      return;
    }
    if (rec.path === "/debug/v1/ai/slots/voice_llm/test") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          slot: "voice_llm",
          provider_id: "p_llm",
          provider_name: "假对话",
          model_id: "llm-fast",
          protocol: "openai_compat",
          elapsed_ms: 420,
          stages: { headers_ms: 85, first_reasoning_ms: 210, tool_call_ms: null },
          http_status: 200,
          warning: null,
          error: null,
          quota: { unit: "upstream_requests", limit: 100, reserved: 1, remaining: 99 },
        }),
      );
      return;
    }
    if (rec.path === "/debug/v1/voice/chain-test") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          failed_step: null,
          total_ms: 1400,
          prepare_ms: 200,
          first_audio_ms: 1100,
          input_source: "synthesized",
          steps: [
            { key: "vad", status: "passed", elapsed_ms: 30, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "silero", source: "local", fallback: false, category: null },
            { key: "asr", status: "passed", elapsed_ms: 120, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "sense_voice", source: "local", fallback: false, category: null },
            { key: "jev", status: "passed", elapsed_ms: 110, first_token_ms: null, provider_id: "p_jev", provider_name: "TypeSafe", model_id: "jev-1.14", source: "cloud", fallback: false, category: null },
            { key: "llm", status: "passed", elapsed_ms: 500, first_token_ms: 190, provider_id: "p_llm", provider_name: "假对话", model_id: "llm-fast", source: "cloud", fallback: false, category: null },
            { key: "tts", status: "passed", elapsed_ms: 200, first_token_ms: 60, provider_id: "local", provider_name: "本机", model_id: "kokoro", source: "local", fallback: false, category: null },
          ],
          recognized_chars: 6,
          reply_chars: 10,
          quota: { unit: "upstream_requests", limit: 100, reserved: 4, remaining: 96 },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const slotRes = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "1", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    const slotSample = JSON.parse(readFileSync(join(slotRes.archiveDir, "samples.jsonl"), "utf8").trim());
    assert.equal(slotSample.first_token_ms, null, "单模型不得用 headers_ms 或 first_reasoning_ms 冒充 first_token_ms");
    assert.equal(slotSample.headers_ms, 85);
    assert.equal(slotSample.first_reasoning_ms, 210);
    assert.equal(slotRes.payload.stats_by_group[0].cold_sample.first_token_ms, null);

    const slotCsv = readFileSync(join(slotRes.archiveDir, "samples.csv"), "utf8").replace(/^\uFEFF/, "").trim().split("\r\n");
    const headers = slotCsv[0].split(",");
    for (const col of ["first_token_ms", "headers_ms", "first_reasoning_ms", "first_audio_ms", "prepare_ms"]) {
      assert.ok(headers.includes(col), `CSV 缺少独立列 ${col}`);
    }
    const rowCols = slotCsv[1].split(",");
    assert.equal(rowCols[headers.indexOf("first_token_ms")], '""');
    assert.equal(rowCols[headers.indexOf("headers_ms")], '"85"');
    assert.equal(rowCols[headers.indexOf("first_reasoning_ms")], '"210"');

    const chainRes = await executeAiTest(
      ["run", "ai.chain", "--count", "1", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    const chainSample = JSON.parse(readFileSync(join(chainRes.archiveDir, "samples.jsonl"), "utf8").trim());
    assert.equal(chainSample.first_token_ms, null, "整链不得把 first_audio_ms 填进 first_token_ms");
    assert.equal(chainSample.first_audio_ms, 1100);
    assert.equal(chainSample.prepare_ms, 200);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("续修 #3：整链 fallback=true（备用合成顶替）不算主链通过，写明原因", async () => {
  const rtDir = makeTempDir("moss-chain-fallback-");
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sampleManifest()));
      return;
    }
    if (rec.path === "/debug/v1/voice/chain-test") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          failed_step: null,
          total_ms: 1200,
          prepare_ms: 100,
          first_audio_ms: 950,
          input_source: "synthesized",
          steps: [
            { key: "vad", status: "passed", elapsed_ms: 20, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "silero", source: "local", fallback: false, category: null },
            { key: "asr", status: "passed", elapsed_ms: 120, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "sense_voice", source: "local", fallback: false, category: null },
            { key: "jev", status: "passed", elapsed_ms: 100, first_token_ms: null, provider_id: "p_jev", provider_name: "TypeSafe", model_id: "jev-1.14", source: "cloud", fallback: false, category: null },
            { key: "llm", status: "passed", elapsed_ms: 400, first_token_ms: 180, provider_id: "p_llm", provider_name: "假对话", model_id: "llm-fast", source: "cloud", fallback: false, category: null },
            { key: "tts", status: "passed", elapsed_ms: 200, first_token_ms: 70, provider_id: "local", provider_name: "本机", model_id: "kokoro", source: "local", fallback: true, category: null },
          ],
          recognized_chars: 5,
          reply_chars: 8,
          quota: { unit: "upstream_requests", limit: 100, reserved: 4, remaining: 96 },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const res = await executeAiTest(
      ["run", "ai.chain", "--count", "1", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(res.exitCode, 1, "备用合成顶替主合成时绝不能退出 0");
    assert.equal(res.payload.status, "failed");
    assert.equal(res.payload.results[0].passed_samples, 0);
    assert.equal(res.payload.results[0].failed_samples, 1);
    assert.match(res.reportMd, /主合成未通过，由备用合成顶替/);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("续修 #4：未知模型名写“未知”不写死默认名，local_gateway 注明无法确认是否在本机", async () => {
  const rtDir = makeTempDir("moss-unknown-model-");
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify(
          sampleManifest({
            slots: [
              {
                slot: "voice_llm",
                bound: true,
                provider_id: "gw1",
                provider_name: "本机网关",
                model_id: "qwen3:8b",
                protocol: "local_gateway",
                may_bill: "no",
                reserve: 0,
                available: true,
                unavailable_reason: null,
                next_step: null,
              },
            ],
          }),
        ),
      );
      return;
    }
    if (rec.path === "/debug/v1/ai/slots/voice_llm/test") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          slot: "voice_llm",
          provider_id: "gw1",
          provider_name: "本机网关",
          model_id: "qwen3:8b",
          protocol: "local_gateway",
          elapsed_ms: 120,
          stages: null,
          http_status: 200,
          warning: null,
          error: null,
          quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const gwRes = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "1", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(gwRes.exitCode, 0);
    assert.match(gwRes.reportMd, /经本机网关，无法确认实际模型是否在本机/);

    // 后端未给模型名时应写“未知”，绝不写死 energy 或 备用合成
    const unknownChainSamples = [
      {
        at: "2026-12-25T10:00:00Z",
        test_id: "ai.chain",
        mode: "chain",
        ok: false,
        voided: false,
        cold: true,
        elapsed_ms: 500,
        evidence: "local_real",
        steps: [
          { key: "vad", status: "passed", elapsed_ms: 10, provider_id: null, provider_name: null, model_id: null, source: "local", fallback: false },
          { key: "tts", status: "passed", elapsed_ms: 120, provider_id: null, provider_name: null, model_id: null, source: "local", fallback: true },
        ],
      },
    ];
    const groups = summarizeSampleGroups(unknownChainSamples);
    const vadGroup = groups.find((g) => g.slot === "voice_vad");
    const ttsGroup = groups.find((g) => g.slot === "voice_tts");
    assert.equal(vadGroup.model_id, "未知", "缺失 VAD model_id 不得写死 energy");
    assert.equal(ttsGroup.model_id, "未知", "缺失备用合成 model_id 不得写死 备用合成");
    const csv = buildSamplesCsv(unknownChainSamples);
    assert.ok(!csv.includes('"energy"'), "CSV 不得伪造 energy 模型名");
    assert.ok(!csv.includes('"备用合成"'), "CSV 模型列不得伪造 备用合成");
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("续修 #5：voice_asr 部分样本出错或坏 JSON 行均不能判 passed，且写明数量", () => {
  const partialFail = translateChildScriptOutcome({
    kind: "voice_asr",
    childExitCode: 0,
    resultsJsonlCount: 5,
    resultsJsonlOkCount: 4,
    resultsJsonlBadLines: 0,
  });
  assert.equal(partialFail.status, "failed");
  assert.equal(partialFail.exit_code, 1);
  assert.match(partialFail.reason, /失败 1/);

  const badJson = translateChildScriptOutcome({
    kind: "voice_asr",
    childExitCode: 0,
    resultsJsonlCount: 4,
    resultsJsonlOkCount: 4,
    resultsJsonlBadLines: 2,
  });
  assert.equal(badJson.status, "failed");
  assert.equal(badJson.exit_code, 1);
  assert.match(badJson.reason, /坏行 2/);
});

test("续修 #6：ai.chain 不要求 voice_service_running，只看 manifest available", async () => {
  const reg = loadRegistry();
  const chainDef = reg.tests.find((t) => t.id === "ai.chain");
  assert.ok(!chainDef.requires.includes("voice_service_running"), "registry 中 ai.chain 不应要求 voice_service_running");

  const rtDir = makeTempDir("moss-chain-nosvc-");
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sampleManifest({ voice_service_running: false })));
      return;
    }
    if (rec.path === "/debug/v1/voice/chain-test") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          failed_step: null,
          total_ms: 900,
          prepare_ms: 150,
          first_audio_ms: 700,
          input_source: "synthesized",
          steps: [
            { key: "vad", status: "passed", elapsed_ms: 20, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "silero", source: "local", fallback: false, category: null },
            { key: "asr", status: "passed", elapsed_ms: 200, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "sense_voice", source: "local", fallback: false, category: null },
            { key: "jev", status: "passed", elapsed_ms: 80, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "jev-local", source: "local", fallback: false, category: null },
            { key: "llm", status: "passed", elapsed_ms: 150, first_token_ms: 50, provider_id: "local", provider_name: "本机", model_id: "llm-local", source: "local", fallback: false, category: null },
            { key: "tts", status: "passed", elapsed_ms: 300, first_token_ms: 80, provider_id: "local", provider_name: "本机", model_id: "kokoro", source: "local", fallback: false, category: null },
          ],
          recognized_chars: 4,
          reply_chars: 6,
          quota: { unit: "upstream_requests", limit: 100, reserved: 4, remaining: 96 },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const res = await executeAiTest(
      ["run", "ai.chain", "--count", "1", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(res.exitCode, 0, "voice_service_running=false 时只要 manifest available=true 应允许执行整链");
    assert.equal(res.payload.status, "passed");
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("续修 #7：409 laser_job_active 直接停止不重试；配额用尽提示重开开关；整链默认超时 200 秒", async () => {
  const runnersMod = await import("../ai-test/runners.mjs");
  assert.equal(runnersMod.DEFAULT_CHAIN_TIMEOUT_MS, 200_000, "整链默认客户端超时应为 200 秒（大于后端 180 秒上限）");

  const rtDir = makeTempDir("moss-laser-busy-");
  let postCount = 0;
  let remainingQuota = 100;

  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify(
          sampleManifest({
            quota: { unit: "upstream_requests", limit: 100, reserved: 100 - remainingQuota, remaining: remainingQuota },
          }),
        ),
      );
      return;
    }
    if (rec.path === "/debug/v1/ai/slots/voice_llm/test") {
      postCount += 1;
      res.writeHead(409, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: "laser_job_active", message: "激光加工中", next_step: "等加工完成", retryable: false }));
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const busyRes = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "1", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true, busyRetryDelayMs: 5 },
    );
    assert.equal(busyRes.exitCode, 3);
    assert.equal(postCount, 1, "409 laser_job_active 必须直接停止，绝不重试");

    remainingQuota = 0;
    const quotaRes = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_llm", "--count", "1", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(quotaRes.exitCode, 3);
    assert.doesNotMatch(quotaRes.payload.not_tested[0].next_step, /等待 24 小时配额重置/);
    assert.match(quotaRes.payload.not_tested[0].next_step, /重新打开开关/);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("续修 #8：prepare_ms 扣除与 null 保护、single_pass_chain_fail 严格比对 provider+model、headers_ms 归因不写死第三方", () => {
  // prepare_ms=null 时不得产出未归因->MOSS
  const noPrep = diagnoseSamples([
    {
      mode: "chain",
      ok: true,
      voided: false,
      elapsed_ms: 2600,
      prepare_ms: null,
      steps: [{ key: "llm", status: "passed", elapsed_ms: 1000, source: "cloud", fallback: false }],
    },
  ]);
  assert.ok(!noPrep.some((d) => d.code === "unattributed_chain_overhead"), "prepare_ms 为 null 时不得误判未归因->MOSS");

  // 扣除 prepare_ms 后差值仅 100ms -> 不报错
  const smallGap = diagnoseSamples([
    {
      mode: "chain",
      ok: true,
      voided: false,
      elapsed_ms: 2600,
      prepare_ms: 1500,
      steps: [{ key: "llm", status: "passed", elapsed_ms: 1000, source: "cloud", fallback: false }],
    },
  ]);
  assert.ok(!smallGap.some((d) => d.code === "unattributed_chain_overhead"));

  // 扣除 prepare_ms 后仍剩 900ms -> 报 MOSS 并列 prepare_ms 依据
  const bigGap = diagnoseSamples([
    {
      mode: "chain",
      ok: true,
      voided: false,
      elapsed_ms: 2600,
      prepare_ms: 700,
      steps: [{ key: "llm", status: "passed", elapsed_ms: 1000, source: "cloud", fallback: false }],
    },
  ]);
  const gapFinding = bigGap.find((d) => d.code === "unattributed_chain_overhead");
  assert.ok(gapFinding && gapFinding.owner === "moss");
  assert.ok(gapFinding.evidence.some((e) => e.includes("prepare_ms=700")));

  // single_pass_chain_fail：provider_id 或 model_id 不同时不成立
  const diffModel = diagnoseSamples([
    { mode: "single", slot: "voice_llm", provider_id: "pA", model_id: "mA", ok: true, voided: false, elapsed_ms: 120 },
    {
      mode: "chain",
      ok: false,
      voided: false,
      elapsed_ms: 400,
      prepare_ms: 50,
      steps: [{ key: "llm", status: "failed", provider_id: "pB", model_id: "mB", elapsed_ms: 200, source: "cloud", fallback: false, category: "application" }],
    },
  ]);
  assert.ok(!diffModel.some((d) => d.code === "single_pass_chain_fail"), "不同 provider/model 不得判为单测通而整链失败");

  const sameModel = diagnoseSamples([
    { mode: "single", slot: "voice_llm", provider_id: "pA", model_id: "mA", ok: true, voided: false, elapsed_ms: 120 },
    {
      mode: "chain",
      ok: false,
      voided: false,
      elapsed_ms: 400,
      prepare_ms: 50,
      steps: [{ key: "llm", status: "failed", provider_id: "pA", model_id: "mA", elapsed_ms: 200, source: "cloud", fallback: false, category: "application" }],
    },
  ]);
  assert.ok(sameModel.some((d) => d.code === "single_pass_chain_fail" && d.owner === "moss"));

  // 仅凭 headers_ms 慢不能写死属第三方，应写“对方或网络，无法再细分”
  const headersOnly = diagnoseSamples([
    {
      mode: "single",
      slot: "voice_llm",
      provider_id: "pA",
      model_id: "mA",
      ok: true,
      voided: false,
      elapsed_ms: 2100,
      stages: { headers_ms: 1950, first_reasoning_ms: null, tool_call_ms: null },
    },
  ]);
  assert.ok(headersOnly.length >= 1);
  assert.notEqual(headersOnly[0].owner, "third_party", "仅凭 headers_ms 不得写死属第三方");
  assert.match(headersOnly[0].summary, /对方或网络，无法再细分/);
});

test("续修 #9：SKILL.md description 在前 200 字含触发词且 ≤1024 字符", () => {
  const skillText = readFileSync(SKILL_PATH, "utf8");
  const descMatch = skillText.match(/^description:\s*(.+)$/m);
  assert.ok(descMatch);
  const desc = descMatch[1].trim();
  assert.ok([...desc].length <= 1024, `description 长度 ${[...desc].length} 超过 1024`);
  const head200 = [...desc].slice(0, 200).join("");
  for (const kw of ["测试", "测速", "延迟", "语音慢", "整链", "模拟机", "空跑", "摄像头", "声纹", "记忆"]) {
    assert.ok(head200.includes(kw), `SKILL description 前 200 字缺少触发词：${kw}`);
  }
});

// ---------- 9. 续修第 3 轮：响应边界契约校验与 voice.live 说明 ----------

function fivePassedSteps(overrides = {}) {
  const base = [
    { key: "vad", status: "passed", elapsed_ms: 20, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "silero", source: "local", fallback: false, category: null },
    { key: "asr", status: "passed", elapsed_ms: 120, first_token_ms: null, provider_id: "local", provider_name: "本机", model_id: "sense_voice", source: "local", fallback: false, category: null },
    { key: "jev", status: "passed", elapsed_ms: 150, first_token_ms: null, provider_id: "p_jev", provider_name: "TypeSafe", model_id: "jev-1.14", source: "cloud", fallback: false, category: null },
    { key: "llm", status: "passed", elapsed_ms: 300, first_token_ms: 120, provider_id: "p_llm", provider_name: "假对话", model_id: "llm-fast", source: "cloud", fallback: false, category: null },
    { key: "tts", status: "passed", elapsed_ms: 180, first_token_ms: 60, provider_id: "local", provider_name: "本机", model_id: "kokoro", source: "local", fallback: false, category: null },
  ];
  return base.map((st) => (overrides[st.key] ? { ...st, ...overrides[st.key] } : st));
}

async function runContractCase({ path, responseBody, cliArgs, manifestOverrides = {} }) {
  const rtDir = makeTempDir("moss-contract-");
  let postCount = 0;
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sampleManifest(manifestOverrides)));
      return;
    }
    if (rec.path === path) {
      postCount += 1;
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(responseBody));
      return;
    }
    res.writeHead(404);
    res.end();
  });
  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const res = await executeAiTest([...cliArgs, "--runtime-dir", rtDir], { silent: true });
    const jsonlRaw = readFileSync(join(res.archiveDir, "samples.jsonl"), "utf8").trim();
    const samples = jsonlRaw ? jsonlRaw.split("\n").map((l) => JSON.parse(l)) : [];
    return { res, postCount, samples };
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
}

test("契约校验 #1：ai.slot 返回 ok:true 但缺 elapsed_ms -> error/退出1/作废/停余下请求/归因 MOSS", async () => {
  const { res, postCount, samples } = await runContractCase({
    path: "/debug/v1/ai/slots/voice_llm/test",
    responseBody: { ok: true, slot: "voice_llm", provider_id: "p_llm", provider_name: "假对话供应商", model_id: "llm-fast", protocol: "openai_compat" },
    cliArgs: ["run", "ai.slot", "--slot", "voice_llm", "--count", "3", "--accept-cost"],
  });
  assert.equal(postCount, 1, "契约不符必须立即停止余下请求");
  assert.equal(res.exitCode, 1);
  assert.equal(res.payload.status, "error");
  assert.equal(res.payload.results[0].valid_samples, 0);
  assert.equal(samples[0].voided, true);
  assert.equal(samples[0].error?.code, "contract_mismatch");
  assert.match(samples[0].error?.message || "", /elapsed_ms/);
  assert.ok(res.payload.diagnosis.some((d) => d.owner === "moss" && d.code === "contract_mismatch"));
});

test("契约校验 #2：ai.slot 返回了别的 provider_id/model_id -> error/退出1/contract_mismatch/归因 MOSS", async () => {
  const { res, postCount, samples } = await runContractCase({
    path: "/debug/v1/ai/slots/voice_llm/test",
    responseBody: { ok: true, slot: "voice_llm", provider_id: "pX", provider_name: "别的供应商", model_id: "mX", protocol: "openai_compat", elapsed_ms: 88 },
    cliArgs: ["run", "ai.slot", "--slot", "voice_llm", "--count", "3", "--accept-cost"],
  });
  assert.equal(postCount, 1);
  assert.equal(res.exitCode, 1);
  assert.equal(res.payload.status, "error");
  assert.equal(samples[0].voided, true);
  assert.equal(samples[0].error?.code, "contract_mismatch");
  assert.match(samples[0].error?.message || "", /provider_id|model_id/);
  assert.ok(res.payload.diagnosis.some((d) => d.owner === "moss" && d.code === "contract_mismatch"));
});

test("契约校验 #3：ai.slot 返回缺 provider_id/model_id -> 不得用 targetMeta 补上，直接 contract_mismatch", async () => {
  const { res, postCount, samples } = await runContractCase({
    path: "/debug/v1/ai/slots/voice_llm/test",
    responseBody: { ok: true, slot: "voice_llm", elapsed_ms: 75 },
    cliArgs: ["run", "ai.slot", "--slot", "voice_llm", "--count", "3", "--accept-cost"],
  });
  assert.equal(postCount, 1);
  assert.equal(res.exitCode, 1);
  assert.equal(res.payload.status, "error");
  assert.equal(samples[0].voided, true);
  assert.equal(samples[0].error?.code, "contract_mismatch");
  assert.equal(samples[0].provider_id, null, "样本中不得用 targetMeta 替后端补 provider_id");
  assert.equal(samples[0].model_id, null, "样本中不得用 targetMeta 替后端补 model_id");
  assert.ok(res.payload.diagnosis.some((d) => d.owner === "moss" && d.code === "contract_mismatch"));
});

test("契约校验 #4：ai.chain 返回 ok:true 但后三步为 not_run -> error/退出1/contract_mismatch/归因 MOSS", async () => {
  const { res, postCount, samples } = await runContractCase({
    path: "/debug/v1/voice/chain-test",
    responseBody: {
      ok: true,
      total_ms: 500,
      prepare_ms: 100,
      first_audio_ms: null,
      input_source: "synthesized",
      steps: fivePassedSteps({
        jev: { status: "not_run", elapsed_ms: null },
        llm: { status: "not_run", elapsed_ms: null },
        tts: { status: "not_run", elapsed_ms: null },
      }),
    },
    cliArgs: ["run", "ai.chain", "--count", "2", "--accept-cost"],
  });
  assert.equal(postCount, 1);
  assert.equal(res.exitCode, 1);
  assert.equal(res.payload.status, "error");
  assert.equal(samples[0].voided, true);
  assert.equal(samples[0].error?.code, "contract_mismatch");
  assert.ok(res.payload.diagnosis.some((d) => d.owner === "moss" && d.code === "contract_mismatch"));
});

test("契约校验 #5：ai.chain 返回 ok:true 且 steps:[] -> error/退出1/contract_mismatch/归因 MOSS", async () => {
  const { res, postCount, samples } = await runContractCase({
    path: "/debug/v1/voice/chain-test",
    responseBody: { ok: true, total_ms: 200, prepare_ms: 50, first_audio_ms: null, input_source: "synthesized", steps: [] },
    cliArgs: ["run", "ai.chain", "--count", "2", "--accept-cost"],
  });
  assert.equal(postCount, 1);
  assert.equal(res.exitCode, 1);
  assert.equal(res.payload.status, "error");
  assert.equal(samples[0].voided, true);
  assert.equal(samples[0].error?.code, "contract_mismatch");
  assert.ok(res.payload.diagnosis.some((d) => d.owner === "moss" && d.code === "contract_mismatch"));
});

test("契约校验 #6：ai.slot 返回 200 {} -> 只发 1 次、0 有效样本、作废并归因 MOSS（不怪模型）", async () => {
  const { res, postCount, samples } = await runContractCase({
    path: "/debug/v1/ai/slots/voice_llm/test",
    responseBody: {},
    cliArgs: ["run", "ai.slot", "--slot", "voice_llm", "--count", "3", "--accept-cost"],
  });
  assert.equal(postCount, 1, "200 {} 不得继续发第 2、3 次请求");
  assert.equal(res.exitCode, 1);
  assert.equal(res.payload.status, "error");
  assert.equal(res.payload.results[0].valid_samples, 0);
  assert.equal(res.payload.results[0].failed_samples, 0);
  assert.equal(res.payload.results[0].voided_samples, 1);
  assert.equal(samples[0].voided, true);
  assert.equal(samples[0].error?.code, "contract_mismatch");
  assert.equal(res.payload.diagnosis.length, 1);
  assert.equal(res.payload.diagnosis[0].owner, "moss");
});

test("契约例外与 voice.live 说明：jev 未绑定返回 not_run 放行并标注；voice.live 必带文字注入说明", async () => {
  const { res } = await runContractCase({
    path: "/debug/v1/voice/chain-test",
    responseBody: {
      ok: true,
      total_ms: 900,
      prepare_ms: 100,
      first_audio_ms: 750,
      input_source: "synthesized",
      steps: fivePassedSteps({ jev: { status: "not_run", elapsed_ms: null, provider_id: null, provider_name: null, model_id: null, source: null } }),
    },
    cliArgs: ["run", "ai.chain", "--count", "1", "--accept-cost"],
    manifestOverrides: {
      slots: [
        ...sampleManifest().slots,
        { slot: "voice_jev", bound: false, provider_id: null, provider_name: null, model_id: null, protocol: null, may_bill: "no", reserve: 0, available: false, unavailable_reason: "未绑定", next_step: null },
      ],
    },
  });
  assert.equal(res.exitCode, 0);
  assert.equal(res.payload.status, "passed");
  assert.match(res.reportMd, /粗筛没绑定，没测/);

  const rtDir = makeTempDir("moss-live-note-");
  try {
    const liveRes = await executeAiTest(["run", "voice.live", "--runtime-dir", rtDir], { silent: true });
    assert.ok(liveRes.payload.notes.some((n) => n.includes("文字注入，没有经过麦克风")));
    assert.match(liveRes.reportMd, /文字注入，没有经过麦克风/);
  } finally {
    rmSync(rtDir, { recursive: true, force: true });
  }
});

// ---------- 10. 摄像头、声纹、长期记忆三项真实接口接入测试 ----------

function sensesManifestFixture(sensesOverrides = {}) {
  return sampleManifest({
    senses: {
      camera: {
        ready: true,
        usb: { enabled: true, bound: true, permission: "authorized", connected_external: true, builtin_blocked: false, ready: true, reason: null },
        lan: { enabled: false, configured: false, ready: false, reason: "局域网摄像头未开启授权" },
        view_grant: { granted: true, expires_at: 1_900_000_300, ttl_secs: 300 },
        vision: { ready: true, source_kind: "cloud", model_id: "vl-1", may_bill: "yes", reserve: 1, reason: null },
        unavailable_reason: null,
        next_step: null,
      },
      speaker: {
        ready: true,
        model_installed: true,
        people_count: 2,
        min_people: 2,
        min_clips: 3,
        in_memory_clips_ready: true,
        calibration_state: "none",
        test_clips_persisted: false,
        unavailable_reason: null,
        next_step: null,
      },
      memory: {
        ready: true,
        formal_retrieval_enabled: false,
        formal_extraction_enabled: false,
        extract_llm: { ready: true, model_id: "llm-fast", may_bill: "yes", reserve: 1, reason: null },
      },
      ...sensesOverrides,
    },
  });
}

test("感知测试 #1：doctor 根据 manifest.senses 说出摄像头/声纹具体缺什么", async () => {
  const rtDir = makeTempDir("moss-senses-doctor-");
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify(
          sensesManifestFixture({
            camera: {
              ready: false,
              usb: { enabled: true, bound: true, permission: "not_determined", connected_external: false, builtin_blocked: false, ready: false, reason: "系统尚未授予 MOSS 摄像头权限" },
              lan: { enabled: false, configured: false, ready: false, reason: "局域网未开" },
              view_grant: { granted: false, expires_at: null, ttl_secs: 300 },
              vision: { ready: false, source_kind: "unconfigured", model_id: null, may_bill: "no", reserve: 0, reason: "未配置看图模型" },
              unavailable_reason: "系统尚未授予 MOSS 摄像头权限（绝不弹窗）",
              next_step: "请在桌面摄像头页完成系统授权。",
            },
            speaker: {
              ready: false,
              model_installed: true,
              people_count: 1,
              min_people: 2,
              min_clips: 3,
              in_memory_clips_ready: false,
              calibration_state: "none",
              test_clips_persisted: false,
              unavailable_reason: "已登记声纹人数不足：当前 1 人，还差 1 人",
              next_step: "请在语音中心登记至少 2 人声纹。",
            },
          }),
        ),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const res = await executeAiTest(["doctor", "--runtime-dir", rtDir, "--json"], { silent: true });
    assert.equal(res.exitCode, 0);
    assert.equal(res.payload.checks.camera_connected.ok, false);
    assert.match(res.payload.checks.camera_connected.detail, /系统尚未授予 MOSS 摄像头权限/);
    assert.equal(res.payload.checks.speaker_enrollment.ok, false);
    assert.match(res.payload.checks.speaker_enrollment.detail, /当前 1 人，还差 1 人/);
    const memTest = res.payload.tests.find((t) => t.id === "voice.memory");
    assert.equal(memTest.ready, true);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("归档 argv 仅保留白名单值，挂载卷、盘符、UNC 与自由文本不落盘", async () => {
  const rt = makeTempDir();
  try {
    for (const [i, path] of [
      "/Volumes/private-clip/录音 1.wav", "/mnt/private-clip/file.wav",
      "Q:\\private-clip\\take.wav", "\\\\server\\private-clip\\file.wav", "private-clip/relative.wav",
    ].entries()) {
      for (const flag of ["--profile", "--svg", "--corpus", "--corpus-dir", "--recordings-dir", "--regression-dir"]) {
        const safe = buildArchiveArgs({ targets: ["sample"] }, [{ flag, value: path }]);
        assert.deepEqual(safe.argv.slice(-2), [flag, "<path>"]);
      }
      const args = i % 2 ? ["--audio", path] : ["--audio=" + path];
      const res = await executeAiTest(["run", "ai.chain", ...args, "--count=2", "--prompt", "private-prompt",
        "--runtime-dir=" + rt, "--out-dir", join(rt, String(i))], { silent: true });
      const { argv } = JSON.parse(readFileSync(join(res.archiveDir, "run.json"), "utf8"));
      const line = argv.join(" ").replaceAll("=", " ");
      assert.doesNotMatch(line, /private-clip|private-prompt/);
      for (const flag of ["--runtime-dir", "--out-dir", "--audio"]) assert.ok(line.includes(flag + " <path>"), line);
      assert.match(line, /--count 2/);
    }
  } finally {
    rmSync(rt, { recursive: true, force: true });
  }
});

test("感知测试 #2：camera.capture 归档绝不保存图片，--describe 收费缺 --accept-cost 零请求，全黑判失败，契约校验拦截", async () => {
  const rtDir = makeTempDir("moss-senses-cam-");
  const jpeg = createRequire(join(REPO_ROOT, "frontend/package.json"))("jpeg-js");
  const data = Buffer.alloc(16 * 16 * 4);
  for (let i = 0; i < data.length; i += 4) data[i] = i % 256;
  const photo = jpeg.encode({ width: 16, height: 16, data }).data;
  const secretImgB64 = photo.toString("base64");
  let override = {};
  let mode = "ok_with_image";
  let postHits = 0;

  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sensesManifestFixture()));
      return;
    }
    if (rec.path === "/debug/v1/camera/capture") {
      postHits += 1;
      res.writeHead(200, { "Content-Type": "application/json" });
      if (mode === "ok_with_image") {
        res.end(
          JSON.stringify({
            ok: true,
            source: "usb",
            device_name: "USB Cam",
            width: 16,
            height: 16,
            bytes: photo.length,
            capture_ms: 88,
            quality: { ok: true, status: "ok", mean_luma: 120.5, luma_stddev: 40.2, dark_pixel_ratio: 0.02, sharpness_laplacian_var: 150.0, reason: null, warning: null },
            image: { mime: "image/jpeg", base64: secretImgB64 },
            vision: null,
            consent_consumed: true,
            ...override,
            quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
          }),
        );
      } else if (mode === "dark_fail") {
        res.end(
          JSON.stringify({
            ok: false,
            source: "usb",
            device_name: "USB Cam",
            width: 640,
            height: 480,
            bytes: 4000,
            capture_ms: 60,
            quality: { ok: false, status: "too_dark", mean_luma: 2.0, luma_stddev: 0.1, dark_pixel_ratio: 1.0, sharpness_laplacian_var: 0.0, reason: "画面近乎全黑", warning: null },
            image: null,
            vision: null,
            consent_consumed: false,
            quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
          }),
        );
      } else if (mode === "contract_bad") {
        res.end(
          JSON.stringify({
            ok: true,
            source: "usb",
            device_name: "USB Cam",
            width: 640,
            height: 480,
            bytes: 4000,
            capture_ms: 60,
            quality: { ok: false, status: "too_dark", mean_luma: 2.0, luma_stddev: 0.1, dark_pixel_ratio: 1.0, sharpness_laplacian_var: 0.0, reason: "全黑", warning: null },
            image: null,
            vision: null,
            consent_consumed: false,
          }),
        );
      }
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    // 1. --describe 缺 --accept-cost -> 0 请求，退出 3
    const noCost = await executeAiTest(["run", "camera.capture", "--describe", "--runtime-dir", rtDir], { silent: true });
    assert.equal(noCost.exitCode, 3);
    assert.equal(postHits, 0);

    // 2. --include-image 返回图片，但归档所有文件绝不存图片 base64
    const withImg = await executeAiTest(["run", "camera.capture", "--include-image", "--runtime-dir", rtDir], { silent: true });
    assert.equal(withImg.exitCode, 0);
    assert.equal(withImg.payload.status, "passed");
    for (const file of ["run.json", "samples.jsonl", "samples.csv", "summary.json", "report.md"]) {
      const content = readFileSync(join(withImg.archiveDir, file), "utf8");
      assert.ok(!content.includes(secretImgB64), `归档文件 ${file} 绝不得保存图片字节`);
    }

    for (const [label, patch] of [
      ["缺图", { image: null }],
      ["未消费许可", { consent_consumed: false }],
      ["类型错误", { image: { mime: "image/png", base64: secretImgB64 } }],
      ["空内容", { image: { mime: "image/jpeg", base64: "" } }],
      ["非规范 Base64", { image: { mime: "image/jpeg", base64: secretImgB64 + "!" } }],
      ["损坏的 JPEG", { image: { mime: "image/jpeg", base64: Buffer.alloc(photo.length).toString("base64") } }],
      ["长度不符", { bytes: photo.length + 1 }],
      ["尺寸不符", { width: 32 }],
    ]) {
      override = patch;
      const rejected = await executeAiTest(["run", "camera.capture", "--include-image", "--runtime-dir", rtDir], { silent: true });
      assert.equal(rejected.exitCode, 1, label);
      assert.ok(rejected.payload.diagnosis.some((d) => d.code === "contract_mismatch"), label);
      for (const file of ["run.json", "samples.jsonl", "samples.csv", "summary.json", "report.md"]) {
        assert.ok(!readFileSync(join(rejected.archiveDir, file), "utf8").includes(secretImgB64), label);
      }
    }

    // 3. 全黑画面 -> failed (exit 1)
    mode = "dark_fail";
    const dark = await executeAiTest(["run", "camera.capture", "--runtime-dir", rtDir], { silent: true });
    assert.equal(dark.exitCode, 1);
    assert.equal(dark.payload.status, "failed");

    // 4. 契约篡改（quality.ok=false 却 ok=true）-> contract_mismatch
    mode = "contract_bad";
    const bad = await executeAiTest(["run", "camera.capture", "--runtime-dir", rtDir], { silent: true });
    assert.equal(bad.exitCode, 1);
    assert.equal(bad.payload.status, "error");
    assert.ok(bad.payload.diagnosis.some((d) => d.owner === "moss" && d.code === "contract_mismatch"));
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("感知测试 #3：voice.speaker 旧标定结果不得算本次实测通过（退出 3），实时重算通过才退出 0", async () => {
  const rtDir = makeTempDir("moss-senses-spk-");
  let mode = "saved_only";
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sensesManifestFixture()));
      return;
    }
    if (rec.path === "/debug/v1/speaker/check") {
      res.writeHead(200, { "Content-Type": "application/json" });
      if (mode === "saved_only") {
        res.end(
          JSON.stringify({
            ok: false,
            is_live_measurement: false,
            measurement_mode: "saved_calibration_only",
            saved_calibration_valid: true,
            test_clips_persisted: false,
            authorizes_actions: false,
            calibration_state: "valid",
            calibrated_at: 1_735_000_000,
            people_count: 2,
            people: [{ label: "第 1 人", in_memory_test_clips: 0, required_test_clips: 3 }],
            saved_report: { threshold: 0.62, margin: 0.05, people: 2, genuine_trials: 6, genuine_accepted: 6, impostor_trials: 6, false_accepts: 0, max_impostor_score: 0.35 },
            note: "这是上次标定保存的结果，不是这次实测",
            next_step: "在桌面为每人各录满 3 段测试音",
            elapsed_ms: 3,
            quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
          }),
        );
      } else {
        res.end(
          JSON.stringify({
            ok: true,
            is_live_measurement: true,
            measurement_mode: "live_recomputed",
            test_clips_persisted: false,
            authorizes_actions: false,
            people_count: 2,
            people: [{ label: "第 1 人", test_clips: 3, genuine_trials: 3, genuine_accepted: 3, false_accepts: 0 }],
            report: { threshold: 0.62, margin: 0.05, people: 2, genuine_trials: 6, genuine_accepted: 6, impostor_trials: 6, false_accepts: 0, max_impostor_score: 0.35 },
            reason: null,
            elapsed_ms: 4,
            quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
          }),
        );
      }
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const savedRes = await executeAiTest(["run", "voice.speaker", "--runtime-dir", rtDir], { silent: true });
    assert.equal(savedRes.exitCode, 3, "上次标定结果绝不得算本次实测通过");
    assert.equal(savedRes.payload.status, "not_tested");
    assert.equal(savedRes.payload.results[0].valid_samples, 0);
    assert.match(savedRes.reportMd, /不是这次实测|上次标定/);

    mode = "live_ok";
    const liveRes = await executeAiTest(["run", "voice.speaker", "--runtime-dir", rtDir], { silent: true });
    assert.equal(liveRes.exitCode, 0);
    assert.equal(liveRes.payload.status, "passed");
    assert.equal(liveRes.payload.results[0].valid_samples, 1);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("感知测试 #4：voice.memory 隔离验证与 --extract 费用门禁及契约校验", async () => {
  const rtDir = makeTempDir("moss-senses-mem-");
  let postHits = 0;
  let uncleaned = false;
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sensesManifestFixture()));
      return;
    }
    if (rec.path === "/debug/v1/memory/check") {
      postHits += 1;
      const withExtract = Boolean(rec.body?.extract);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          total_ms: 45,
          temp_db_cleaned: !uncleaned,
          formal_store: { checked: true, readonly: true, db_exists: true, retrieval_enabled: false, extraction_enabled: false, active_memories_count: 2, total_rows_count: 2, query_ms: 1 },
          steps: [
            { key: "migrate_and_init", ok: true, elapsed_ms: 10 },
            { key: "write", ok: true, elapsed_ms: 5 },
            { key: "recall", ok: true, elapsed_ms: 5 },
            { key: "isolation", ok: true, elapsed_ms: 5 },
            { key: "delete_and_forget", ok: true, elapsed_ms: 5 },
            ...(withExtract ? [{ key: "extract", ok: true, elapsed_ms: 15, test_input_marked: true, extracted_count: 1, recalled: true, isolated: true }] : []),
          ],
          extract: withExtract ? { attempted: true, ok: true, test_input_marked: true, model_id: "llm-fast", extracted_count: 1, recalled: true, isolated: true } : null,
          quota: { unit: "upstream_requests", limit: 100, reserved: withExtract ? 1 : 0, remaining: withExtract ? 99 : 100 },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    // 1. 默认不带 --extract 免费直通
    const localRes = await executeAiTest(["run", "voice.memory", "--runtime-dir", rtDir], { silent: true });
    assert.equal(localRes.exitCode, 0);
    assert.equal(localRes.payload.results[0].evidence, "local_real");
    assert.equal(postHits, 1);

    // 2. --extract 缺 --accept-cost -> 0 请求，退出 3
    const noCost = await executeAiTest(["run", "voice.memory", "--extract", "--runtime-dir", rtDir], { silent: true });
    assert.equal(noCost.exitCode, 3);
    assert.equal(postHits, 1);

    // 3. --extract --accept-cost -> 通过，evidence=cloud_real
    const extOk = await executeAiTest(["run", "voice.memory", "--extract", "--accept-cost", "--runtime-dir", rtDir], { silent: true });
    assert.equal(extOk.exitCode, 0);
    assert.equal(extOk.payload.results[0].evidence, "cloud_real");
    assert.equal(postHits, 2);

    // 4. 临时库未清理却报 ok=true -> contract_mismatch
    uncleaned = true;
    const bad = await executeAiTest(["run", "voice.memory", "--runtime-dir", rtDir], { silent: true });
    assert.equal(bad.exitCode, 1);
    assert.equal(bad.payload.status, "error");
    assert.ok(bad.payload.diagnosis.some((d) => d.owner === "moss" && d.code === "contract_mismatch"));
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("感知测试 #5（M1）：voice.memory 返回 ok:false 且 temp_db_cleaned:false 时不得谎称临时库已清理", async () => {
  const rtDir = makeTempDir("moss-senses-mem-uncleaned-");
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(sensesManifestFixture()));
      return;
    }
    if (rec.path === "/debug/v1/memory/check") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: false,
          total_ms: 52,
          temp_db_cleaned: false,
          formal_store: { checked: true, readonly: true, db_exists: true, retrieval_enabled: false, extraction_enabled: false, active_memories_count: 1, total_rows_count: 1, query_ms: 1 },
          steps: [
            { key: "migrate_and_init", ok: true, elapsed_ms: 10 },
            { key: "write", ok: true, elapsed_ms: 5 },
            { key: "recall", ok: true, elapsed_ms: 5 },
            { key: "isolation", ok: true, elapsed_ms: 5 },
            { key: "delete_and_forget", ok: true, elapsed_ms: 5 },
          ],
          extract: null,
          quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);
    const res = await executeAiTest(["run", "voice.memory", "--runtime-dir", rtDir], { silent: true });
    assert.equal(res.exitCode, 1);
    assert.equal(res.payload.status, "failed");
    assert.doesNotMatch(res.reportMd, /并已清理/, "temp_db_cleaned=false 时报告绝不得写死“并已清理”");
    assert.match(res.reportMd, /清理失败|未清理/);
  } finally {
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("契约校验 #7（S6）：ai.chain 支持 source=local_gateway 并标注无法确认是否在本机，非法 source 判 contract_mismatch", async () => {
  const okGw = await runContractCase({
    path: "/debug/v1/voice/chain-test",
    responseBody: {
      ok: true,
      total_ms: 820,
      prepare_ms: 90,
      first_audio_ms: 600,
      input_source: "synthesized",
      steps: fivePassedSteps({
        jev: { source: "local_gateway" },
        llm: { source: "local_gateway" },
      }),
    },
    cliArgs: ["run", "ai.chain", "--count", "1", "--accept-cost"],
  });
  assert.equal(okGw.res.exitCode, 0);
  assert.equal(okGw.res.payload.status, "passed");
  assert.ok(
    okGw.res.payload.results[0].notes.some((n) => n.includes("经本机网关，无法确认实际模型是否在本机运行")),
    `local_gateway 整链必须附带本机网关提示，实际：${JSON.stringify(okGw.res.payload.results[0].notes)}`,
  );

  const badSource = await runContractCase({
    path: "/debug/v1/voice/chain-test",
    responseBody: {
      ok: true,
      total_ms: 820,
      prepare_ms: 90,
      first_audio_ms: 600,
      input_source: "synthesized",
      steps: fivePassedSteps({
        llm: { source: "mystery_source" },
      }),
    },
    cliArgs: ["run", "ai.chain", "--count", "1", "--accept-cost"],
  });
  assert.equal(badSource.res.exitCode, 1);
  assert.equal(badSource.res.payload.status, "error");
  assert.equal(badSource.samples[0].error?.code, "contract_mismatch");
});

test("voice.asr 云端识别走本机调试入口：预估次数拦截、--limit 限条数、点名缺失不通过与结果行契约核对", async () => {
  const { countResultsJsonl } = await import("../ai-test/runners.mjs");

  // 1. 补充任务 2（父脚本契约核对）：缺 hypothesis / 空 hypothesis / 缺 final_ms 即使 error 为 null 也绝不算成功
  const tmpJsonlDir = makeTempDir("moss-asr-jsonl-contract-");
  try {
    const f = join(tmpJsonlDir, "results.jsonl");
    writeFileSync(
      f,
      [
        JSON.stringify({ clip_id: "c1", model_id: "cloud:p1:m1", hypothesis: "三毫米椴木", final_ms: 120, error: null }),
        JSON.stringify({ clip_id: "c2", model_id: "cloud:p1:m1", final_ms: 120, error: null }), // 缺 hypothesis
        JSON.stringify({ clip_id: "c3", model_id: "cloud:p1:m1", hypothesis: "   ", final_ms: 120, error: null }), // 空文字
        JSON.stringify({ clip_id: "c4", model_id: "cloud:p1:m1", hypothesis: "椴木", error: null }), // 缺 final_ms
      ].join("\n") + "\n",
      "utf8",
    );
    const stats = countResultsJsonl(f);
    assert.equal(stats.ok, 1, `仅 1 条合法成功行，实际：${JSON.stringify(stats)}`);
    assert.ok(stats.failed + stats.contractErrors >= 3, `其余 3 条必须算失败/契约错：${JSON.stringify(stats)}`);
    const translated = translateChildScriptOutcome({
      kind: "voice_asr",
      childExitCode: 0,
      resultsJsonlCount: stats.total,
      resultsJsonlOkCount: stats.ok,
      resultsJsonlBadLines: stats.badLines,
      resultsJsonlContractErrors: stats.contractErrors,
      cloudIncluded: true,
    });
    assert.equal(translated.status, "failed");
    assert.equal(translated.exit_code, 1);

    // 补充任务 1（父脚本核对）：子脚本 summary 报告有 missing_models 时，即使 childExitCode=0 也绝不能判通过
    const missTranslated = translateChildScriptOutcome({
      kind: "voice_asr",
      childExitCode: 0,
      summary: {
        requested_models: ["sense_voice", "cloud"],
        executed_models: ["sense_voice"],
        missing_models: [{ id: "cloud", reason: "尚未配置云端语音识别槽位" }],
        counts: { expected: 2, executed: 1, succeeded: 1, failed: 0, untested: 1 },
      },
      resultsJsonlCount: 1,
      resultsJsonlOkCount: 1,
      resultsJsonlBadLines: 0,
      resultsJsonlContractErrors: 0,
      cloudIncluded: true,
    });
    assert.notEqual(missTranslated.status, "passed");
    assert.notEqual(missTranslated.exit_code, 0);
    assert.match(missTranslated.reason || "", /cloud/);
  } finally {
    rmSync(tmpJsonlDir, { recursive: true, force: true });
  }

  // 2. 端到端走 executeAiTest(["run", "voice.asr", ...]) + 假调试服务
  const rtDir = makeTempDir("moss-ai-test-voice-asr-");
  const corpusDay = join(rtDir, "asr-corpus", "2026-12-26");
  mkdirSync(corpusDay, { recursive: true });
  for (const [id, ref] of [
    ["a1", "三毫米椴木"],
    ["a2", "激光机停一下"],
    ["a3", "亚克力切割"],
  ]) {
    writeFileSync(join(corpusDay, `${id}.wav`), makeMinimalWav());
    writeFileSync(join(corpusDay, `${id}.label.json`), JSON.stringify({ turn_id: id, date: "2026-12-26", reference_text: ref }), "utf8");
  }

  let transcribeHits = 0;
  let quotaRemaining = 4;
  let asrBound = true;
  const server = await startFakeDebugServer((rec, _req, res) => {
    if (rec.path === "/debug/v1/manifest") {
      const m = sampleManifest({
        quota: { unit: "upstream_requests", limit: 100, reserved: 100 - quotaRemaining, remaining: quotaRemaining },
        slots: [
          {
            slot: "voice_asr",
            bound: asrBound,
            provider_id: asrBound ? "p_asr" : null,
            provider_name: asrBound ? "假识别供应商" : null,
            model_id: asrBound ? "asr-v1" : null,
            protocol: asrBound ? "openai_compat" : null,
            may_bill: asrBound ? "yes" : "unknown",
            reserve: 1,
            available: asrBound,
            unavailable_reason: asrBound ? null : "云端语音识别槽（voice_asr）尚未绑定模型",
          },
        ],
        tests: [
          {
            id: "voice.asr.cloud",
            domain: "voice",
            method: "POST",
            path: "/debug/v1/asr/transcribe",
            risk: "safe",
            may_bill: asrBound ? "yes" : "unknown",
            reserve: 1,
            available: asrBound,
            unavailable_reason: asrBound ? null : "云端语音识别槽（voice_asr）尚未绑定模型",
          },
        ],
      });
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(m));
      return;
    }
    if (rec.path === "/debug/v1/asr/transcribe") {
      transcribeHits += 1;
      quotaRemaining = Math.max(0, quotaRemaining - 1);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          text: "三毫米椴木",
          elapsed_ms: 88,
          provider_id: "p_asr",
          provider_name: "假识别供应商",
          model_id: "asr-v1",
          protocol: "openai_compat",
          source: "cloud",
          http_status: 200,
          quota: { unit: "upstream_requests", limit: 100, reserved: 100 - quotaRemaining, remaining: quotaRemaining },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  try {
    writeFakeDebugRuntime(rtDir, server.port);

    // 2a. 3 条 × 3 档默认噪声 = 9 次 > 剩余 4 次 -> 退出 3 不开跑，写清两个数（9 和 4）
    const overQuota = await executeAiTest(
      ["run", "voice.asr", "--models", "cloud", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(overQuota.exitCode, 3);
    assert.equal(transcribeHits, 0);
    assert.match(overQuota.payload.not_tested[0].reason, /9/);
    assert.match(overQuota.payload.not_tested[0].reason, /4/);

    // 2b. 同时点名已装本地模型 + 未配置云端 -> 退出 3（绝不因只跑了本地就判通过），写明 cloud 未配置
    const installedDir = join(rtDir, "models", "sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17");
    mkdirSync(installedDir, { recursive: true });
    // 辅助程序也用假文件（开跑前就因缺云端模型退出，不会执行），不依赖本机装过 MOSS
    process.env.MOSS_VOICE_LOCAL_EXE = join(rtDir, "moss-voice-local-stub");
    for (const file of [join(installedDir, "model.int8.onnx"), join(installedDir, "tokens.txt"), process.env.MOSS_VOICE_LOCAL_EXE]) writeFileSync(file, "stub");
    asrBound = false;
    const mixedArgs = ["run", "voice.asr", "--models", "sense_voice,cloud", "--noise-levels", "0", "--limit", "1", "--accept-cost", "--runtime-dir", rtDir];
    const mixedMissing = await executeAiTest(mixedArgs, { silent: true });
    assert.equal(mixedMissing.exitCode, 3, "点名的云端未配置时绝不能算通过");
    assert.match(mixedMissing.payload.not_tested[0].reason, /cloud|voice_asr|云端/);
    assert.equal(transcribeHits, 0);

    // 2c. 恢复绑定 + --limit 2 --noise-levels 0（2 次 <= 剩余 4 次）-> 全链路跑通返回 0
    asrBound = true;
    const okRun = await executeAiTest(
      ["run", "voice.asr", "--models", "cloud", "--noise-levels", "0", "--limit", "2", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(okRun.exitCode, 0, JSON.stringify(okRun.payload));
    assert.equal(transcribeHits, 2);
    assert.equal(okRun.payload.results[0].evidence, "cloud_real");
  } finally {
    delete process.env.MOSS_VOICE_LOCAL_EXE;
    await server.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

test("laser.geometry：登记、参数校验、退出码翻译与浏览器不可用返回 not_tested（退出码 3）", () => {
  const reg = loadRegistry();
  const geom = reg.tests.find((t) => t.id === "laser.geometry");
  assert.ok(geom, "缺少 laser.geometry 登记项");
  assert.equal(geom.domain, "laser");
  assert.equal(geom.real_device, false);
  assert.equal(geom.may_bill, "no");
  assert.equal(geom.evidence, "software");
  assert.equal(geom.status, "ready");
  assert.ok(geom.requires.includes("moss_host_binary") && geom.requires.includes("playwright_browser"));
  assert.ok(reg.tests.some((t) => t.id === "laser.gcode"), "必须保留原有 laser.gcode");

  // 参数校验
  assert.doesNotThrow(() => parseAiTestArgs(["run", "laser.geometry", "--case", "draw_rect_outline,svg_evenodd_holes"]));
  assert.doesNotThrow(() => parseAiTestArgs(["run", "laser.geometry", "--self-check"]));
  assert.doesNotThrow(() => parseAiTestArgs(["run", "laser.geometry", "--svg", "demo.svg", "--style", "fill", "--width", "30"]));
  assert.throws(() => parseAiTestArgs(["run", "laser.geometry", "--case", "unknown_case_xyz"]), (e) => e.exitCode === 4);
  assert.throws(() => parseAiTestArgs(["run", "laser.geometry", "--svg", "a.svg", "--style", "bad"]), (e) => e.exitCode === 4);
  assert.throws(() => parseAiTestArgs(["run", "laser.geometry", "--svg", "a.svg", "--case", "draw_rect_outline"]), (e) => e.exitCode === 4);
  assert.throws(() => parseAiTestArgs(["run", "laser.geometry", "--mode", "vector"]), (e) => e.exitCode === 4);

  // 子脚本结果翻译
  const tBlocked = translateChildScriptOutcome({
    kind: "laser_geometry",
    childExitCode: 3,
    summary: { precheckBlocked: true, blockReason: "缺少浏览器", nextStep: "安装 Chrome" },
  });
  assert.equal(tBlocked.status, "not_tested");
  assert.equal(tBlocked.exit_code, 3);

  const tZero = translateChildScriptOutcome({
    kind: "laser_geometry",
    childExitCode: 0,
    summary: { status: "passed", totalCases: 0, passedCases: 0, failedCases: 0, errorCases: 0 },
  });
  assert.equal(tZero.status, "error");
  assert.equal(tZero.exit_code, 1);

  const tFail = translateChildScriptOutcome({
    kind: "laser_geometry",
    childExitCode: 1,
    summary: { status: "failed", totalCases: 5, passedCases: 4, failedCases: 1, errorCases: 0 },
  });
  assert.equal(tFail.status, "failed");
  assert.equal(tFail.exit_code, 1);
  assert.equal(tFail.valid_samples, 5);

  const tPass = translateChildScriptOutcome({
    kind: "laser_geometry",
    childExitCode: 0,
    summary: { status: "passed", totalCases: 22, passedCases: 22, failedCases: 0, errorCases: 0 },
  });
  assert.equal(tPass.status, "passed");
  assert.equal(tPass.exit_code, 0);
  assert.equal(tPass.valid_samples, 22);

  const tMissedSelfCheck = translateChildScriptOutcome({
    kind: "laser_geometry",
    childExitCode: 1,
    summary: {
      status: "failed",
      totalCases: 22,
      passedCases: 22,
      failedCases: 0,
      errorCases: 0,
      selfCheck: { enabled: true, expectedCatchCount: 102, caughtCount: 101, missedCount: 1 },
    },
  });
  assert.equal(tMissedSelfCheck.status, "failed");
  assert.equal(tMissedSelfCheck.exit_code, 1);

  // 浏览器不可用时 doctor 标 BLOCKED 且 run laser.geometry 返回 not_tested（退出码 3）
  const emptyRt = makeTempDir("moss-geom-nobrowser-rt-");
  const outDir = makeTempDir("moss-geom-nobrowser-out-");
  try {
    const docRes = runCli(["doctor", "--runtime-dir", emptyRt, "--json"], { MOSS_DISABLE_BROWSER: "1" });
    assert.equal(docRes.status, 0);
    const doc = JSON.parse(docRes.stdout);
    const geomDoc = doc.tests.find((t) => t.id === "laser.geometry");
    assert.equal(geomDoc.ready, false);
    assert.ok(geomDoc.missing.some((m) => m.key === "playwright_browser"), "浏览器不可用时 doctor 必须指出缺 playwright_browser");

    const runRes = runCli(["run", "laser.geometry", "--runtime-dir", emptyRt, "--out-dir", outDir, "--json"], {
      MOSS_DISABLE_BROWSER: "1",
    });
    assert.equal(runRes.status, 3, `浏览器不可用必须退出码 3，实际 ${runRes.status}: ${runRes.stdout} ${runRes.stderr}`);
    const payload = JSON.parse(runRes.stdout);
    assert.equal(payload.status, "not_tested");
    assert.equal(payload.exit_code, 3);
  } finally {
    rmSync(emptyRt, { recursive: true, force: true });
    rmSync(outDir, { recursive: true, force: true });
  }
});

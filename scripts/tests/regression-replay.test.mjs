import assert from "node:assert/strict";
import { createServer } from "node:http";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { encodeWavPcm16 } from "../voice-bench/asr-bench.mjs";
import {
  NO_ONLINE_DEVICE_REPLAY_MESSAGE,
  evaluateRegressionCase,
  loadRegressionCases,
  runRegressionReplay,
  issueTypeLabel,
} from "../voice-bench/regression-replay.mjs";

function writeSyntheticWav(filePath, durationSecs = 0.25, sampleRate = 16_000) {
  const count = Math.round(durationSecs * sampleRate);
  const pcm = Buffer.alloc(count * 2);
  for (let i = 0; i < count; i += 1) {
    const sample = Math.round(Math.sin((2 * Math.PI * 440 * i) / sampleRate) * 6000);
    pcm.writeInt16LE(sample, i * 2);
  }
  writeFileSync(filePath, encodeWavPcm16(pcm, sampleRate));
}

function writeRegressionCase(runtimeDir, caseId, caseMeta, sampleRate = 16_000) {
  const dir = join(runtimeDir, "voice-bench", "regression", caseId);
  mkdirSync(dir, { recursive: true });
  writeSyntheticWav(join(dir, "audio.wav"), 0.25, sampleRate);
  writeFileSync(
    join(dir, "case.json"),
    `${JSON.stringify({ case_id: caseId, created_at_ms: 1_790_000_000_000, ...caseMeta }, null, 2)}\n`,
    "utf8",
  );
  return dir;
}

function setupRuntimeWithToken(prefix, token) {
  const runtimeDir = mkdtempSync(join(tmpdir(), prefix));
  mkdirSync(join(runtimeDir, "debug"), { recursive: true });
  writeFileSync(join(runtimeDir, "debug", "voice-debug.token"), `${token}\n`, "utf8");
  return runtimeDir;
}

function startFakeReplayServer({
  token,
  deviceId = "aa:bb:cc:dd:ee:01",
  sessionId = "sess-reg-1",
  online = true,
  openBenchStatus = 200,
  initialUserStopped = false,
  onInjectAudio,
}) {
  let benchWindowOpen = false;
  let lastClosed = initialUserStopped
    ? { device_id: deviceId, session_id: sessionId, reason: "user_stopped", closed_at: 1_790_000_000 }
    : null;
  let traceEnabled = false;
  let turnSeq = 0;
  const turns = new Map();
  const benchActions = [];
  const injectCalls = [];
  const traceCalls = [];

  const server = createServer(async (req, res) => {
    if ((req.headers.authorization || "") !== `Bearer ${token}`) {
      res.writeHead(401, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: "unauthorized" }));
      return;
    }
    const url = new URL(req.url || "/", "http://127.0.0.1");
    let body = {};
    if (req.method === "POST") {
      const chunks = [];
      for await (const c of req) chunks.push(c);
      const raw = Buffer.concat(chunks).toString("utf8");
      body = raw ? JSON.parse(raw) : {};
    }

    if (req.method === "GET" && url.pathname === "/debug/v1/devices") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          mode: "chat",
          active_laser_job: false,
          bench_windows: benchWindowOpen
            ? [{ device_id: deviceId, session_id: sessionId, active: true, max_minutes: 30 }]
            : [],
          bench_window_last_closed: lastClosed ? { [deviceId]: lastClosed } : {},
          devices: online
            ? [
                {
                  device_id: deviceId,
                  session_id: sessionId,
                  state: "listening",
                  audio_channel_open: true,
                  level: 0,
                  bench_window: benchWindowOpen
                    ? { device_id: deviceId, session_id: sessionId, active: true, max_minutes: 30 }
                    : null,
                  bench_window_last_closed: lastClosed,
                },
              ]
            : [],
        }),
      );
      return;
    }

    if (req.method === "POST" && url.pathname === "/debug/v1/bench-window") {
      benchActions.push({ ...body });
      if (body.action === "open") {
        if (openBenchStatus !== 200 || lastClosed?.reason === "user_stopped") {
          const code = openBenchStatus !== 200 ? openBenchStatus : 403;
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(
            JSON.stringify({
              error: code === 403 ? "bench_window_user_stopped" : "open_failed",
              message: "用户已结束测试，拒绝打开测试时间窗",
            }),
          );
          return;
        }
        benchWindowOpen = true;
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            device_id: deviceId,
            action: "open",
            bench_window: { device_id: deviceId, session_id: sessionId, active: true, max_minutes: body.max_minutes ?? 30 },
          }),
        );
        return;
      }
      if (body.action === "close") {
        const was = benchWindowOpen;
        benchWindowOpen = false;
        if (was) {
          lastClosed = { device_id: deviceId, session_id: sessionId, reason: "script_closed", closed_at: 1_790_000_010 };
        }
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ device_id: deviceId, action: "close", closed: was, bench_window: null }));
        return;
      }
    }

    if (req.method === "POST" && url.pathname === "/debug/v1/process-trace") {
      const prev = traceEnabled;
      traceEnabled = Boolean(body.enabled);
      traceCalls.push({ enabled: traceEnabled, flush: Boolean(body.flush) });
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ enabled: traceEnabled, previous_enabled: prev }));
      return;
    }

    if (req.method === "POST" && url.pathname === `/debug/v1/devices/${encodeURIComponent(deviceId)}/inject-audio`) {
      injectCalls.push({ benchWindowOpen, sample_rate: body.sample_rate });
      if (!benchWindowOpen) {
        res.writeHead(403, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: "bench_window_required", message: "必须在测试时间窗内注入" }));
        return;
      }
      turnSeq += 1;
      const turnId = `${sessionId}:${turnSeq}`;
      const detail = onInjectAudio({ turnSeq, turnId, body, closeAsUserStopped: () => {
        benchWindowOpen = false;
        lastClosed = { device_id: deviceId, session_id: sessionId, reason: "user_stopped", closed_at: 1_790_000_020 };
      } });
      turns.set(turnId, {
        turn_id: turnId,
        device_id: deviceId,
        session_id: sessionId,
        turn: turnSeq,
        simulated: true,
        bench_window: true,
        status: "done",
        outcome: "done",
        route: "llm",
        device_online: true,
        device_state: "listening",
        device_level: 0,
        playback: { frames: 6, underruns: 0, stall_ms: 0 },
        ...detail,
      });
      res.writeHead(202, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ turn_id: turnId, device_id: deviceId, session_id: sessionId, turn: turnSeq, simulated: true }));
      return;
    }

    if (req.method === "GET" && url.pathname.startsWith("/debug/v1/turns/")) {
      const turnId = decodeURIComponent(url.pathname.slice("/debug/v1/turns/".length));
      const d = turns.get(turnId);
      if (!d) {
        res.writeHead(404, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: "turn_not_found" }));
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(d));
      return;
    }

    res.writeHead(404, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ error: "not_found" }));
  });

  return new Promise((resolvePromise) => {
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      resolvePromise({
        url: `http://127.0.0.1:${port}`,
        benchActions,
        injectCalls,
        traceCalls,
        get benchWindowOpen() {
          return benchWindowOpen;
        },
        close: () => new Promise((done) => server.close(done)),
      });
    });
  });
}

test("n151 回归回放判定规则：文字匹配/不匹配/容许CER、工具命中（含门禁拦截）、应答与不应答、时延上限", () => {
  // 1. 全项通过（含全角/标点规范化匹配与被门禁安全拦截的工具命中）
  const passRes = evaluateRegressionCase(
    {
      expect: {
        text: "三毫米椴木书签！",
        tool: "laser_workflow_tool",
        should_reply: true,
        max_latency_ms: 1500,
      },
    },
    {
      status: "done",
      outcome: "done",
      route: "llm",
      injected_text: "三毫米段木书签",
      corrected_text: "三毫米椴木书签",
      tools: [{ name: "laser_workflow_tool", blocked: true, block_reason: "模拟门禁拦截" }],
      reply: "已生成 3 毫米椴木预览。",
      spoken: "已生成 3 毫米椴木预览。",
      stages_ms: { first_audio_frame: 820, turn_end: 1900 },
      playback: { frames: 8 },
    },
    { maxCer: 0 },
  );
  assert.equal(passRes.passed, true);
  assert.equal(passRes.cer, 0);
  assert.equal(passRes.latency_ms, 820);
  assert.equal(passRes.latency_metric, "first_audio_frame");

  // 2. 文字不匹配在 maxCer=0 时失败，在容许 CER=0.25 时通过
  const strictFail = evaluateRegressionCase(
    { expect: { text: "三毫米椴木" } },
    { status: "done", outcome: "done", corrected_text: "三毫米段木", reply: "好" },
    { maxCer: 0 },
  );
  assert.equal(strictFail.passed, false);
  assert.equal(strictFail.cer, 0.2);
  assert.match(strictFail.failure_reasons[0], /识别不匹配/);

  const tolerantPass = evaluateRegressionCase(
    { expect: { text: "三毫米椴木" } },
    { status: "done", outcome: "done", corrected_text: "三毫米段木", reply: "好" },
    { maxCer: 0.25 },
  );
  assert.equal(tolerantPass.passed, true);

  // 3. 期望不应答（should_reply=false）：ignored 通过，回复了则失败
  const ignorePass = evaluateRegressionCase(
    { expect: { should_reply: false } },
    { status: "done", outcome: "ignored", route: "ignored", reply: "", spoken: "", playback: { frames: 0 } },
  );
  assert.equal(ignorePass.passed, true);
  assert.equal(ignorePass.did_reply, false);

  const ignoreFail = evaluateRegressionCase(
    { expect: { should_reply: false } },
    { status: "done", outcome: "done", route: "llm", reply: "好的，我来帮你。", playback: { frames: 5 } },
  );
  assert.equal(ignoreFail.passed, false);
  assert.match(ignoreFail.failure_reasons[0], /期望不应回答/);

  // 4. 工具未命中 + 时延超限（回退到 turn_end）
  const toolLatFail = evaluateRegressionCase(
    { expect: { tool: "self.audio_speaker.set_volume", should_reply: true, max_latency_ms: 1000 } },
    {
      status: "done",
      outcome: "done",
      tools: [{ name: "laser_status_tool" }],
      reply: "设备空闲。",
      stages_ms: { turn_end: 1650 },
    },
  );
  assert.equal(toolLatFail.passed, false);
  assert.equal(toolLatFail.failure_reasons.length, 2);
  assert.match(toolLatFail.failure_reasons[0], /未调用期望工具 self\.audio_speaker\.set_volume/);
  assert.match(toolLatFail.failure_reasons[1], /时延超限.*1650 ms > 1000 ms/);
});

test("n151 loadRegressionCases 拒绝符号链接目录与损坏条目", () => {
  const runtimeDir = mkdtempSync(join(tmpdir(), "moss-n151-load-"));
  try {
    writeRegressionCase(runtimeDir, "case_ok", { issue_type: "asr_wrong", expect: { text: "测试" } });
    const outsideDir = join(runtimeDir, "outside-case");
    mkdirSync(outsideDir, { recursive: true });
    writeSyntheticWav(join(outsideDir, "audio.wav"));
    writeFileSync(join(outsideDir, "case.json"), JSON.stringify({ case_id: "sym_case" }), "utf8");
    symlinkSync(outsideDir, join(runtimeDir, "voice-bench", "regression", "sym_case"),
      process.platform === "win32" ? "junction" : "dir");

    const loaded = loadRegressionCases(join(runtimeDir, "voice-bench", "regression"));
    assert.deepEqual(loaded.map((c) => c.case_id), ["case_ok"]);
  } finally {
    rmSync(runtimeDir, { recursive: true, force: true });
  }
});

test("n151 端到端回放：无在线设备提示 --asr-only；时间窗外严禁注入；用户中途结束立即停止；通过/失败写回 case.json 与脱敏归档", async () => {
  const token = "n151_replay_secret_token_0123456789abcdef012345";
  const runtimeDir = setupRuntimeWithToken("moss-n151-e2e-", token);
  try {
    writeRegressionCase(runtimeDir, "case_01_pass", {
      created_at_ms: 1_790_000_001_000,
      issue_type: "asr_wrong",
      note: "椴木识别验证",
      expect: { text: "三毫米椴木", tool: "laser_workflow_tool", should_reply: true, max_latency_ms: 2000 },
    });
    writeRegressionCase(runtimeDir, "case_02_fail", {
      created_at_ms: 1_790_000_002_000,
      issue_type: "reply_or_action_wrong",
      note: "应调音量",
      expect: { text: "把你的音量调到五十", tool: "self.audio_speaker.set_volume", should_reply: true },
    });

    // 1. 无在线小智 -> 非 0 退出并提示可用 --asr-only，不开窗不注入
    const offlineSrv = await startFakeReplayServer({ token, online: false, onInjectAudio: () => ({}) });
    try {
      const res = await runRegressionReplay({ runtimeDir, url: offlineSrv.url, pollIntervalMs: 15 });
      assert.equal(res.exitCode, 1);
      assert.equal(res.errorMessage, NO_ONLINE_DEVICE_REPLAY_MESSAGE);
      assert.match(res.errorMessage, /--asr-only/);
      assert.equal(offlineSrv.benchActions.length, 0);
      assert.equal(offlineSrv.injectCalls.length, 0);
    } finally {
      await offlineSrv.close();
    }

    // 2. 服务端拒绝开窗（403 user_stopped）-> 严禁调用 inject-audio
    const blockedSrv = await startFakeReplayServer({
      token,
      online: true,
      initialUserStopped: true,
      onInjectAudio: () => ({}),
    });
    try {
      const res = await runRegressionReplay({ runtimeDir, url: blockedSrv.url, pollIntervalMs: 15 });
      assert.equal(res.exitCode, 1);
      assert.equal(blockedSrv.injectCalls.length, 0, "未打开测试时间窗绝不能注入音频");
    } finally {
      await blockedSrv.close();
    }

    // 3. 用户在第 1 条回放后点“立即结束测试” -> 第 2 条不再注入
    const midStopSrv = await startFakeReplayServer({
      token,
      online: true,
      onInjectAudio: ({ turnSeq, closeAsUserStopped }) => {
        if (turnSeq === 1) closeAsUserStopped();
        return {
          corrected_text: "三毫米椴木",
          tools: [{ name: "laser_workflow_tool" }],
          reply: "已生成预览。",
          stages_ms: { first_audio_frame: 500 },
        };
      },
    });
    try {
      const res = await runRegressionReplay({ runtimeDir, url: midStopSrv.url, pollIntervalMs: 15 });
      assert.equal(res.exitCode, 1);
      assert.equal(midStopSrv.injectCalls.length, 1, "用户结束测试后绝不能继续注入第 2 条");
      assert.equal(res.summary.stopped_early, true);
      assert.match(res.summary.stop_reason, /用户已结束测试/);
    } finally {
      await midStopSrv.close();
    }

    // 4. 完整回放（1 条通过 + 1 条失败）：写回 case.json.last_replay、脱敏归档、finally 关窗并恢复过程记录
    const replaySrv = await startFakeReplayServer({
      token,
      online: true,
      onInjectAudio: ({ turnSeq }) => {
        if (turnSeq === 1) {
          return {
            injected_text: "三毫米椴木",
            corrected_text: "三毫米椴木",
            tools: [{ name: "laser_workflow_tool" }],
            reply: "已生成 3 毫米椴木预览。",
            stages_ms: { first_audio_frame: 610, turn_end: 1100 },
          };
        }
        return {
          injected_text: "把你的音量调到五十",
          corrected_text: "把你的音量调到五十",
          tools: [],
          reply: "我没法调节音量。",
          stages_ms: { first_audio_frame: 700, turn_end: 1200 },
        };
      },
    });
    try {
      const res = await runRegressionReplay({ runtimeDir, url: replaySrv.url, pollIntervalMs: 15 });
      assert.equal(res.exitCode, 1, "存在失败用例应返回非 0");
      assert.equal(replaySrv.injectCalls.length, 2);
      assert.ok(replaySrv.injectCalls.every((c) => c.benchWindowOpen === true), "每次注入都在测试时间窗内");
      assert.equal(replaySrv.benchWindowOpen, false, "结束后 finally 必须关闭时间窗");
      assert.deepEqual(
        replaySrv.traceCalls.map((t) => t.enabled),
        [true, false],
        "结束后必须恢复过程记录开关原状",
      );
      assert.equal(res.summary.counts.passed, 1);
      assert.equal(res.summary.counts.failed, 1);

      // 校验写回 case.json
      const c1 = JSON.parse(
        readFileSync(join(runtimeDir, "voice-bench", "regression", "case_01_pass", "case.json"), "utf8"),
      );
      const c2 = JSON.parse(
        readFileSync(join(runtimeDir, "voice-bench", "regression", "case_02_fail", "case.json"), "utf8"),
      );
      assert.equal(c1.last_replay.passed, true);
      assert.equal(c1.last_replay.mode, "inject-audio");
      assert.equal(c1.last_replay.cer, 0);
      assert.equal(c2.last_replay.passed, false);
      assert.match(c2.last_replay.failure_reasons[0], /未调用期望工具/);

      // 校验归档与脱敏
      for (const f of ["results.jsonl", "summary.json", "report.md", "timeline.jsonl", "timeline.txt"]) {
        assert.ok(existsSync(join(res.archiveDir, f)), `归档缺少 ${f}`);
      }
      const reportMd = readFileSync(join(res.archiveDir, "report.md"), "utf8");
      assert.ok(!reportMd.includes(token), "报告绝不能泄露令牌");
      assert.ok(!reportMd.includes(runtimeDir), "报告绝不能泄露绝对路径");
      assert.match(reportMd, /case_01_pass.*通过/);
      assert.match(reportMd, /case_02_fail.*失败/);
    } finally {
      await replaySrv.close();
    }
  } finally {
    rmSync(runtimeDir, { recursive: true, force: true });
  }
});

test("n151 --asr-only 无需在线小智与调试令牌即可跑回归集识别对比、写回结果并输出归档", async () => {
  const runtimeDir = mkdtempSync(join(tmpdir(), "moss-n151-asronly-"));
  // 故意不创建 debug/voice-debug.token，验证 --asr-only 完全不依赖调试开关或在线设备
  try {
    writeRegressionCase(runtimeDir, "asr_case_1", {
      created_at_ms: 1_790_000_001_000,
      issue_type: "asr_wrong",
      expect: { text: "三毫米椴木" },
    });
    writeRegressionCase(runtimeDir, "asr_case_2", {
      created_at_ms: 1_790_000_002_000,
      issue_type: "voice_wrong",
      expect: {},
    });

    const fakeSecret = ["sk", "FakeAsrOnlySecret9876543210ABCDEF"].join("-");
    const res = await runRegressionReplay({
      runtimeDir,
      asrOnly: true,
      recognizers: [
        {
          id: "fake_local_asr",
          label: "Fake Local ASR",
          secret: fakeSecret,
          transcribe: async (_wavPath, { caseObj }) => ({
            text: caseObj.case_id === "asr_case_1" ? "三毫米椴木" : "随便说一句",
            finalMs: 120,
          }),
        },
      ],
    });
    assert.equal(res.exitCode, 0, `期望文字完全匹配时 --asr-only 应返回 0：${res.errorMessage}`);
    assert.equal(res.summary.mode, "asr-only");
    assert.equal(res.summary.counts.passed_cases, 1);
    assert.equal(res.summary.counts.unchecked_cases, 1);
    assert.equal(res.summary.by_model[0].avg_cer, 0);

    const c1 = JSON.parse(
      readFileSync(join(runtimeDir, "voice-bench", "regression", "asr_case_1", "case.json"), "utf8"),
    );
    assert.equal(c1.last_replay.mode, "asr-only");
    assert.equal(c1.last_replay.passed, true);
    assert.equal(c1.last_replay.cer, 0);

    const reportMd = readFileSync(join(res.archiveDir, "report.md"), "utf8");
    assert.ok(!reportMd.includes(fakeSecret), "脱敏不得泄露密钥");
    assert.ok(!reportMd.includes(runtimeDir), "脱敏不得泄露绝对路径");
    assert.match(reportMd, /asr_case_1.*通过/);
    assert.match(reportMd, /asr_case_2.*仅识别/);
  } finally {
    rmSync(runtimeDir, { recursive: true, force: true });
  }
});

test("n153 issue labels: preset types show the label, “other” carries an excerpt of the user's words", () => {
  assert.equal(issueTypeLabel("no_reply", "小智不出声"), "没出声 / 没回应");
  assert.equal(issueTypeLabel("too_slow"), "反应太慢");
  assert.equal(issueTypeLabel("other", "材料库名字显示乱码。别的正常"), "其他 · 材料库名字显示乱码");
  assert.equal(issueTypeLabel("other", ""), "其他");
});

test("n158 no_reply 强制校验真实语音帧输出，且不应答用例兼容服务端真实 ignored/not_for_me 状态", () => {
  // 1. no_reply 用例：即便生成了文字回复且未报错，只要 spoken 为空或 playback.frames=0 一律判失败
  const silentTextOnly = evaluateRegressionCase(
    {
      issue_type: "no_reply",
      expect: { should_reply: true },
    },
    {
      status: "done",
      outcome: "done",
      route: "llm",
      audio_channel_open: true,
      reply: "我不清楚你的声音情况。",
      spoken: "",
      playback: { frames: 0 },
    },
  );
  assert.equal(silentTextOnly.passed, false);
  assert.ok(silentTextOnly.failure_reasons.some((r) => /未播出语音/.test(r)));

  // 2. 服务端返回真实 status=tts_failed, outcome=tts_failed 时，did_reply 为 false 且明确失败
  const ttsFailedTurn = evaluateRegressionCase(
    {
      issue_type: "no_reply",
      expect: { should_reply: true },
    },
    {
      status: "tts_failed",
      outcome: "tts_failed",
      route: "llm",
      audio_channel_open: true,
      reply: "激光机现在没连上。",
      spoken: "",
      error: "Qwen3-TTS 推理进程已退出",
      playback: { frames: 0 },
    },
  );
  assert.equal(ttsFailedTurn.passed, false);
  assert.equal(ttsFailedTurn.did_reply, false);

  // 3. false_trigger 用例（should_reply: false）：服务端真实返回 status=ignored / not_for_me 时必须通过
  for (const st of ["ignored", "not_for_me"]) {
    const realSilentPass = evaluateRegressionCase(
      {
        issue_type: "false_trigger",
        expect: { should_reply: false },
      },
      {
        status: st,
        outcome: st,
        route: st,
        reply: "",
        spoken: "",
        playback: { frames: 0 },
      },
    );
    assert.equal(realSilentPass.passed, true, `${st} 应判通过：${realSilentPass.failure_reasons.join("; ")}`);
    assert.equal(realSilentPass.did_reply, false);
  }
});

test("regression-replay --asr-only --models cloud 改走本机调试入口并受 --accept-cost 与配额预估约束", async () => {
  const token = "reg_asr_debug_token_0123456789abcdef012345";
  const runtimeDir = setupRuntimeWithToken("moss-reg-cloud-asr-", token);
  let hits = 0;
  let remaining = 1;
  const server = createServer(async (req, res) => {
    if ((req.headers.authorization || "") !== `Bearer ${token}`) {
      res.writeHead(401, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: "unauthorized" }));
      return;
    }
    const url = new URL(req.url || "/", "http://127.0.0.1");
    if (req.method === "GET" && url.pathname === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          schema_version: 1,
          quota: { unit: "upstream_requests", limit: 100, reserved: 100 - remaining, remaining },
          slots: [
            {
              slot: "voice_asr",
              bound: true,
              provider_id: "p_reg",
              provider_name: "假云端",
              model_id: "whisper-1",
              protocol: "openai_compat",
              may_bill: "yes",
              reserve: 1,
              available: true,
            },
          ],
          tests: [
            {
              id: "voice.asr.cloud",
              path: "/debug/v1/asr/transcribe",
              may_bill: "yes",
              reserve: 1,
              available: true,
            },
          ],
        }),
      );
      return;
    }
    if (req.method === "POST" && url.pathname === "/debug/v1/asr/transcribe") {
      hits += 1;
      remaining = Math.max(0, remaining - 1);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          text: "三毫米椴木",
          elapsed_ms: 95,
          provider_id: "p_reg",
          provider_name: "假云端",
          model_id: "whisper-1",
          protocol: "openai_compat",
          source: "cloud",
          http_status: 200,
          quota: { unit: "upstream_requests", limit: 100, reserved: 100 - remaining, remaining },
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const port = server.address().port;
  writeFileSync(join(runtimeDir, "debug", "voice-debug.json"), JSON.stringify({ port }), "utf8");

  try {
    writeRegressionCase(runtimeDir, "rc_1", { issue_type: "asr_wrong", expect: { text: "三毫米椴木" } });
    writeRegressionCase(runtimeDir, "rc_2", { issue_type: "asr_wrong", expect: { text: "三毫米椴木" } });

    // 1. 缺 --accept-cost -> 退出 3，0 请求
    const noCost = await runRegressionReplay({
      runtimeDir,
      asrOnly: true,
      models: "cloud",
    });
    assert.equal(noCost.exitCode, 3);
    assert.equal(hits, 0);

    // 2. 2 条用例但配额仅剩 1 -> 退出 3 不开跑，0 请求
    const lowQ = await runRegressionReplay({
      runtimeDir,
      asrOnly: true,
      models: "cloud",
      acceptCost: true,
    });
    assert.equal(lowQ.exitCode, 3);
    assert.equal(hits, 0);

    // 3. 配额充足 + --accept-cost -> 走 /debug/v1/asr/transcribe 全部通过
    remaining = 10;
    const okRes = await runRegressionReplay({
      runtimeDir,
      asrOnly: true,
      models: "cloud",
      acceptCost: true,
    });
    assert.equal(okRes.exitCode, 0, okRes.errorMessage || "");
    assert.equal(hits, 2);
  } finally {
    await new Promise((r) => server.close(r));
    rmSync(runtimeDir, { recursive: true, force: true });
  }
});

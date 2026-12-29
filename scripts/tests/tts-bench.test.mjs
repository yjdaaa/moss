// n147 离线合成横评脚本（scripts/voice-bench/tts-bench.mjs）单元测试：
// - 参数解析与范围校验；
// - 默认只跑本机已安装且就绪的本地合成模型，绝不默认调用付费云端；`--models primary` 指向云端时阻止误调用；
// - 显式 `--models cloud` 才会请求云端；
// - 归档文件（audio/<model>/<sentence>.wav、results.jsonl、summary.json、report.md）齐全、脱敏、
//   按“与当前主合成的语速差、首块等待”排序，并输出“当前主合成 vs 当前兜底”语速与音色对比。

import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  DEFAULT_TTS_CORPUS_PATH,
  countSpeakableChars,
  loadTtsCorpus,
  parseTtsBenchArgs,
  runTtsBench,
  selectBenchModels,
} from "../voice-bench/tts-bench.mjs";

function makeMinimalWavBase64(sampleRate = 24_000, durationMs = 500) {
  const numSamples = Math.max(1, Math.round((sampleRate * durationMs) / 1000));
  const dataSize = numSamples * 2;
  const buf = Buffer.alloc(44 + dataSize);
  buf.write("RIFF", 0, 4, "ascii");
  buf.writeUInt32LE(36 + dataSize, 4);
  buf.write("WAVE", 8, 4, "ascii");
  buf.write("fmt ", 12, 4, "ascii");
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20);
  buf.writeUInt16LE(1, 22);
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 2, 28);
  buf.writeUInt16LE(2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36, 4, "ascii");
  buf.writeUInt32LE(dataSize, 40);
  return buf.toString("base64");
}

function makeSampleOverview() {
  return {
    primary: {
      id: "cloud",
      label: "云端合成（doubao / seed-tts-2.0）",
      kind: "cloud",
      provider: "doubao",
      model: "seed-tts-2.0",
      voice: "zh_female_vv_uranus_bigtts",
      speed: 1.2,
      speed_adjustable: true,
    },
    fallback: {
      id: "kokoro",
      label: "Kokoro 中文",
      kind: "local",
      provider: "local",
      model: "kokoro",
      voice: "50 · 小智",
      speed: 1.2,
      speed_adjustable: true,
    },
    models: [
      {
        id: "kokoro",
        label: "Kokoro 中文",
        kind: "local",
        provider: "local",
        installed: true,
        ready: true,
        reason: null,
        voice: "50 · 小智",
        speed: 1.2,
        speed_adjustable: true,
        is_primary: false,
        is_fallback: true,
        paid: false,
      },
      {
        id: "matcha_zh_en",
        label: "Matcha 中英双语",
        kind: "local",
        provider: "local",
        installed: true,
        ready: true,
        reason: null,
        voice: "0 · 默认中文",
        speed: 1.2,
        speed_adjustable: true,
        is_primary: false,
        is_fallback: false,
        paid: false,
      },
      {
        id: "qwen3_tts_0_6b",
        label: "Qwen3-TTS 0.6B",
        kind: "local",
        provider: "local",
        installed: false,
        ready: false,
        reason: "未安装",
        voice: "0 · Vivian",
        speed: 1.0,
        speed_adjustable: false,
        is_primary: false,
        is_fallback: false,
        paid: false,
      },
      {
        id: "cloud",
        label: "云端合成（doubao / seed-tts-2.0）",
        kind: "cloud",
        provider: "doubao",
        installed: true,
        ready: true,
        reason: null,
        voice: "zh_female_vv_uranus_bigtts",
        speed: 1.2,
        speed_adjustable: true,
        is_primary: true,
        is_fallback: false,
        paid: true,
      },
    ],
  };
}

function startFakeTtsBenchServer({ token, overview, onSynth }) {
  const synthCalls = [];
  const server = http.createServer(async (req, res) => {
    const auth = req.headers.authorization || "";
    if (auth !== `Bearer ${token}`) {
      res.writeHead(401, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: "unauthorized", message: "调试令牌无效" }));
      return;
    }
    const url = new URL(req.url, "http://127.0.0.1");
    if (req.method === "GET" && url.pathname === "/debug/v1/tts/models") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(overview));
      return;
    }
    if (req.method === "POST" && url.pathname === "/debug/v1/tts/synthesize") {
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      synthCalls.push(body);
      const reply = onSynth(body);
      res.writeHead(reply.status || 200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(reply.body));
      return;
    }
    res.writeHead(404, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ error: "not_found" }));
  });
  return new Promise((resolvePromise) => {
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolvePromise({
        port: addr.port,
        baseUrl: `http://127.0.0.1:${addr.port}`,
        synthCalls,
        close: () => new Promise((r) => server.close(() => r())),
      });
    });
  });
}

test("n147 横评参数解析、默认语料、默认排除云端与付费防误触", () => {
  const defaults = parseTtsBenchArgs([]);
  assert.equal(defaults.models, null);
  assert.equal(defaults.corpus, DEFAULT_TTS_CORPUS_PATH);
  assert.equal(defaults.speed, undefined);

  const parsed = parseTtsBenchArgs(["--models", "kokoro, cloud", "--speed", "1.25", "--timeout-ms", "30000"]);
  assert.deepEqual(parsed.models, ["kokoro", "cloud"]);
  assert.equal(parsed.speed, 1.25);
  assert.equal(parsed.timeoutMs, 30_000);

  assert.throws(() => parseTtsBenchArgs(["--speed", "2.5"]), /0\.5 到 2\.0/);
  assert.throws(() => parseTtsBenchArgs(["--unknown-flag"]), /未知参数/);

  const corpus = loadTtsCorpus(DEFAULT_TTS_CORPUS_PATH);
  assert.ok(corpus.sentences.length >= 6, "默认横评短语料应覆盖多类场景");
  assert.ok(countSpeakableChars("已生成 3 毫米椴木预览，FluidNC 正常。") > 10);

  const overview = makeSampleOverview();
  const defSel = selectBenchModels(overview, null);
  assert.deepEqual(
    defSel.selected.map((m) => m.id),
    ["kokoro", "matcha_zh_en"],
    "默认只选已安装且就绪的本地模型，绝不含云端与未安装模型",
  );
  assert.equal(defSel.cloudIncluded, false);
  assert.equal(defSel.cloudExcludedByDefault, true);
  assert.ok(defSel.skipped.some((s) => s.id === "cloud" && s.paid));

  assert.throws(
    () => selectBenchModels(overview, ["primary"]),
    /付费云端.*--models cloud/,
    "主合成为云端付费模型时，单独 --models primary 必须拒绝以防意外扣费",
  );

  const withCloud = selectBenchModels(overview, ["kokoro", "cloud"]);
  assert.deepEqual(
    withCloud.selected.map((m) => m.id),
    ["kokoro", "cloud"],
  );
  assert.equal(withCloud.cloudIncluded, true);
});

test("n147 离线合成横评默认只跑本地模型、按模型分目录归档音频且完全脱敏", async () => {
  const runtimeDir = mkdtempSync(join(tmpdir(), "moss-n147-tts-local-"));
  const debugToken = "fake_n147_tts_bench_token_abcdef0123456789";
  const overview = makeSampleOverview();

  const fake = await startFakeTtsBenchServer({
    token: debugToken,
    overview,
    onSynth: ({ model_id }) => {
      if (model_id === "kokoro") {
        return {
          status: 200,
          body: {
            model_id: "kokoro",
            label: "Kokoro 中文",
            kind: "local",
            voice: "50 · 小智",
            speed: 1.2,
            sample_rate: 24_000,
            first_chunk_ms: 80,
            total_ms: 190,
            duration_ms: 2000,
            rate_changed: false,
            audio_base64: makeMinimalWavBase64(24_000, 2000),
          },
        };
      }
      if (model_id === "matcha_zh_en") {
        return {
          status: 200,
          body: {
            model_id: "matcha_zh_en",
            label: "Matcha 中英双语",
            kind: "local",
            voice: "0 · 默认中文",
            speed: 1.2,
            sample_rate: 22_050,
            first_chunk_ms: 35,
            total_ms: 110,
            duration_ms: 1500,
            rate_changed: false,
            audio_base64: makeMinimalWavBase64(22_050, 1500),
          },
        };
      }
      throw new Error(`默认运行绝不应调用 ${model_id}`);
    },
  });

  try {
    mkdirSync(join(runtimeDir, "debug"), { recursive: true });
    writeFileSync(join(runtimeDir, "debug", "voice-debug.token"), `${debugToken}\n`, "utf8");
    writeFileSync(
      join(runtimeDir, "debug", "voice-debug.json"),
      JSON.stringify({ host: "127.0.0.1", port: fake.port }),
      "utf8",
    );

    const corpusPath = join(runtimeDir, "mini-corpus.json");
    writeFileSync(
      corpusPath,
      JSON.stringify({
        name: "n147-mini",
        sentences: [
          { id: "s1", label: "短句", text: "好的，马上处理。" },
          { id: "s2", label: "术语", text: "三毫米椴木切缝零点一五毫米。" },
        ],
      }),
      "utf8",
    );

    const res = await runTtsBench({
      runtimeDir,
      corpus: corpusPath,
    });

    assert.equal(res.exitCode, 0);
    assert.ok(res.archiveDir && existsSync(res.archiveDir));
    assert.ok(
      fake.synthCalls.every((c) => c.model_id !== "cloud"),
      "默认横评绝不能调用 cloud",
    );
    assert.equal(fake.synthCalls.length, 4);

    // 按模型分目录保存试听 WAV
    for (const rel of [
      "audio/kokoro/s1.wav",
      "audio/kokoro/s2.wav",
      "audio/matcha_zh_en/s1.wav",
      "audio/matcha_zh_en/s2.wav",
    ]) {
      const full = join(res.archiveDir, rel);
      assert.ok(existsSync(full), `缺少试听音频：${rel}`);
      assert.equal(readFileSync(full).subarray(0, 4).toString("ascii"), "RIFF");
    }

    // 归档文件齐全且零脱敏泄露
    for (const file of ["results.jsonl", "summary.json", "report.md"]) {
      const content = readFileSync(join(res.archiveDir, file), "utf8");
      assert.ok(!content.includes(debugToken), `${file} 泄露调试令牌`);
      assert.ok(!content.includes(runtimeDir), `${file} 泄露本机绝对路径`);
    }

    const summary = JSON.parse(readFileSync(join(res.archiveDir, "summary.json"), "utf8"));
    assert.equal(summary.cloud_included, false);
    assert.equal(summary.cloud_excluded_by_default, true);
    assert.equal(summary.counts.models_tested, 2);
    assert.equal(summary.counts.succeeded, 4);
    assert.equal(summary.counts.failed, 0);
    // 两者配置语速相同，按首块等待 P50 升序：matcha_zh_en(35ms) 应排在 kokoro(80ms) 前面
    assert.deepEqual(
      summary.models.map((m) => m.model_id),
      ["matcha_zh_en", "kokoro"],
    );
    assert.equal(summary.primary_vs_fallback.available, true);
    assert.equal(summary.primary_vs_fallback.primary.id, "cloud");
    assert.equal(summary.primary_vs_fallback.fallback.id, "kokoro");

    const report = readFileSync(join(res.archiveDir, "report.md"), "utf8");
    assert.match(report, /当前主合成 vs 当前兜底/);
    assert.match(report, /云端合成调用会产生服务商费用/);
    assert.match(report, /audio\/kokoro/);
    assert.match(report, /逐句明细/);
  } finally {
    await fake.close();
    rmSync(runtimeDir, { recursive: true, force: true });
  }
});

test("n147 显式 --models cloud 时按实测有效语速差排序并量化主合成与兜底差异", async () => {
  const runtimeDir = mkdtempSync(join(tmpdir(), "moss-n147-tts-cloud-"));
  const debugToken = "fake_n147_tts_cloud_token_0123456789abcdef";
  const overview = makeSampleOverview();

  // 单句 10 字：cloud=2000ms(5.0字/秒), matcha=1960ms(5.10字/秒, 差0.10), kokoro=3200ms(3.13字/秒, 差-1.87)
  const fake = await startFakeTtsBenchServer({
    token: debugToken,
    overview,
    onSynth: ({ model_id }) => {
      const cfg = {
        cloud: { label: overview.primary.label, kind: "cloud", voice: "zh_female_vv_uranus_bigtts", sr: 24_000, fc: 120, tot: 260, dur: 2000 },
        matcha_zh_en: { label: "Matcha 中英双语", kind: "local", voice: "0 · 默认中文", sr: 22_050, fc: 60, tot: 140, dur: 1960 },
        kokoro: { label: "Kokoro 中文", kind: "local", voice: "50 · 小智", sr: 24_000, fc: 45, tot: 150, dur: 3200 },
      }[model_id];
      return {
        status: 200,
        body: {
          model_id,
          label: cfg.label,
          kind: cfg.kind,
          voice: cfg.voice,
          speed: 1.2,
          sample_rate: cfg.sr,
          first_chunk_ms: cfg.fc,
          total_ms: cfg.tot,
          duration_ms: cfg.dur,
          rate_changed: false,
          audio_base64: makeMinimalWavBase64(cfg.sr, cfg.dur),
        },
      };
    },
  });

  try {
    mkdirSync(join(runtimeDir, "debug"), { recursive: true });
    writeFileSync(join(runtimeDir, "debug", "voice-debug.token"), debugToken, "utf8");
    writeFileSync(
      join(runtimeDir, "debug", "voice-debug.json"),
      JSON.stringify({ host: "127.0.0.1", port: fake.port }),
      "utf8",
    );
    const corpusPath = join(runtimeDir, "ten-chars.json");
    writeFileSync(
      corpusPath,
      JSON.stringify({
        name: "ten-chars",
        sentences: [{ id: "s1", label: "十字句", text: "激光机当前空闲请确认。" }],
      }),
      "utf8",
    );

    const res = await runTtsBench({
      runtimeDir,
      corpus: corpusPath,
      models: ["kokoro", "matcha_zh_en", "cloud"],
    });
    assert.equal(res.exitCode, 0);
    assert.equal(res.summary.cloud_included, true);
    const cloudCall = fake.synthCalls.find((c) => c.model_id === "cloud");
    assert.equal(cloudCall?.accept_cost, true, "显式 --models cloud 时必须携带 accept_cost: true");
    assert.ok(
      fake.synthCalls.filter((c) => c.model_id !== "cloud").every((c) => c.accept_cost !== true),
      "本地模型调用不应附带 accept_cost",
    );
    // 排序：与主合成有效语速差最小优先 -> cloud (0) -> matcha_zh_en (0.1) -> kokoro (1.87)
    assert.deepEqual(
      res.summary.models.map((m) => m.model_id),
      ["cloud", "matcha_zh_en", "kokoro"],
    );
    const pvf = res.summary.primary_vs_fallback;
    assert.ok(pvf.effective_cps_delta < -1.0, `兜底应显著慢于主合成，实际 ${pvf.effective_cps_delta}`);
    assert.match(pvf.diagnosis, /实测有效语速差异显著/);

    assert.deepEqual(res.summary.billable_requests, { kind: "actual", count: 1 });
    for (const failure of [
      { status: 429, data: { error: "quota_exhausted" } },
      { status: 502, data: { failure_category: "quota" } },
    ]) {
      let calls = 0;
      const stopped = await runTtsBench({
        runtimeDir, models: ["cloud"],
        synthesizeFn: async () => { calls++; return { ok: false, ...failure }; },
      });
      assert.equal(calls, 1);
      assert.equal(stopped.exitCode, 1);
      if (failure.status === 429) {
        assert.match(stopped.summary.stop_reason, /429 quota_exhausted.*更新 MOSS/);
        assert.deepEqual(stopped.summary.billable_requests, { kind: "actual", count: 0 });
      }
    }

    // 错误令牌返回非 0 退出码
    writeFileSync(join(runtimeDir, "debug", "voice-debug.token"), "wrong-token-value-1234", "utf8");
    const badAuth = await runTtsBench({ runtimeDir, corpus: corpusPath });
    assert.equal(badAuth.exitCode, 1);
    assert.match(badAuth.errorMessage, /调试令牌无效/);
  } finally {
    await fake.close();
    rmSync(runtimeDir, { recursive: true, force: true });
  }
});

test("tts-bench 云端计费统计：外发后 4xx 报 upper_bound 且次数不为 0，外发前拒绝报 actual 0，全成功报 actual", async () => {
  const runtimeDir = mkdtempSync(join(tmpdir(), "moss-tts-billable-"));
  const debugToken = "fake_tts_billable_token_0123456789abcdef";
  const overview = makeSampleOverview();
  let callIndex = 0;
  let synthHandler = () => ({ status: 500, body: { error: "unconfigured" } });

  const fake = await startFakeTtsBenchServer({
    token: debugToken,
    overview,
    onSynth: (body) => {
      callIndex += 1;
      return synthHandler(body, callIndex);
    },
  });

  const okReply = () => ({
    status: 200,
    body: {
      model_id: "cloud",
      label: overview.primary.label,
      kind: "cloud",
      voice: "zh_female_vv_uranus_bigtts",
      speed: 1.0,
      sample_rate: 24_000,
      first_chunk_ms: 80,
      total_ms: 190,
      duration_ms: 1000,
      rate_changed: false,
      audio_base64: makeMinimalWavBase64(24_000, 1000),
    },
  });

  try {
    mkdirSync(join(runtimeDir, "debug"), { recursive: true });
    writeFileSync(join(runtimeDir, "debug", "voice-debug.token"), debugToken, "utf8");
    writeFileSync(
      join(runtimeDir, "debug", "voice-debug.json"),
      JSON.stringify({ host: "127.0.0.1", port: fake.port }),
      "utf8",
    );
    const twoSentencesPath = join(runtimeDir, "two.json");
    writeFileSync(
      twoSentencesPath,
      JSON.stringify({
        name: "two",
        sentences: [
          { id: "s1", label: "句一", text: "第一句合成测试。" },
          { id: "s2", label: "句二", text: "第二句合成测试。" },
        ],
      }),
      "utf8",
    );
    const oneSentencePath = join(runtimeDir, "one.json");
    writeFileSync(
      oneSentencePath,
      JSON.stringify({
        name: "one",
        sentences: [{ id: "s1", label: "句一", text: "单句合成测试。" }],
      }),
      "utf8",
    );

    // 1. 全部成功（2 句）-> actual 2
    callIndex = 0;
    synthHandler = okReply;
    const allOk = await runTtsBench({ runtimeDir, corpus: twoSentencesPath, models: ["cloud"] });
    assert.equal(allOk.exitCode, 0);
    assert.deepEqual(allOk.summary.billable_requests, { kind: "actual", count: 2 });

    // 2. 外发后仍可能出现的 4xx（409 test_cancelled / 403 debug_disabled / 401 unauthorized / 413 audio_too_large）
    for (const [status, code] of [
      [409, "test_cancelled"],
      [403, "debug_disabled"],
      [401, "unauthorized"],
      [413, "audio_too_large"],
    ]) {
      callIndex = 0;
      synthHandler = () => ({ status, body: { error: code, message: `模拟外发后 ${code}` } });
      const r1 = await runTtsBench({ runtimeDir, corpus: oneSentencePath, models: ["cloud"] });
      assert.equal(r1.exitCode, 1);
      assert.deepEqual(r1.summary.billable_requests, { kind: "upper_bound", count: 1 }, `单句 ${code} 应报 upper_bound 1`);

      // 第 1 句成功、第 2 句触发该错误 -> 整次应报 upper_bound 2；且 401/403 在遇到时立即停止
      callIndex = 0;
      synthHandler = (_b, n) => (n === 1 ? okReply() : { status, body: { error: code, message: `模拟外发后 ${code}` } });
      const r2 = await runTtsBench({ runtimeDir, corpus: twoSentencesPath, models: ["cloud"] });
      assert.equal(r2.exitCode, 1);
      assert.deepEqual(r2.summary.billable_requests, { kind: "upper_bound", count: 2 }, `第 2 句 ${code} 应报 upper_bound 2`);
    }

    // 3. 确定发生在外发前的拒绝码 -> actual 0，且 401/402/403/429 立即停不发第 2 句
    for (const [status, code, immediateStop] of [
      [403, "cost_not_accepted", true],
      [403, "cloud_tts_requires_explicit_model", true],
      [429, "quota_exhausted", true],
      [409, "test_busy", false],
      [409, "laser_job_active", false],
      [404, "cloud_tts_unconfigured", false],
      [400, "cloud_tts_invalid", false],
    ]) {
      callIndex = 0;
      synthHandler = () => ({ status, body: { error: code, message: `外发前拒绝 ${code}` } });
      const pre = await runTtsBench({
        runtimeDir,
        corpus: immediateStop ? twoSentencesPath : oneSentencePath,
        models: ["cloud"],
      });
      assert.equal(pre.exitCode, 1);
      if (immediateStop) assert.equal(callIndex, 1, `${status} ${code} 应立即停止`);
      assert.deepEqual(
        pre.summary.billable_requests,
        { kind: "actual", count: 0 },
        `外发前拒绝 ${status} ${code} 应报 actual 0`,
      );
    }
  } finally {
    await fake.close();
    rmSync(runtimeDir, { recursive: true, force: true });
  }
});

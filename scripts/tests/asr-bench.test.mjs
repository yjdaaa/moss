import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

import {
  LOCAL_ASR_CATALOG,
  LOCAL_PROTO_VERSION,
  NO_LABELED_CORPUS_MESSAGE,
  classifyCommand,
  computeCer,
  isSafeHomophoneCandidate,
  mixNoiseBatchWithPython,
  readWavPcm16,
  resolveHelperExe,
  runAsrBench,
} from "../voice-bench/asr-bench.mjs";

const execFileAsync = promisify(execFile);
const SCRIPT_PATH = fileURLToPath(new URL("../voice-bench/asr-bench.mjs", import.meta.url));

/** 写入最小合法的 16 kHz 单声道 16-bit PCM WAV 合成音频（0.25 秒正弦波）。 */
function writeSyntheticWav16k(filePath, freqHz = 440, durationSec = 0.25) {
  const sampleRate = 16_000;
  const numSamples = Math.floor(sampleRate * durationSec);
  const dataSize = numSamples * 2;
  const buf = Buffer.alloc(44 + dataSize);
  buf.write("RIFF", 0, "ascii");
  buf.writeUInt32LE(36 + dataSize, 4);
  buf.write("WAVE", 8, "ascii");
  buf.write("fmt ", 12, "ascii");
  buf.writeUInt32LE(16, 16); // PCM chunk size
  buf.writeUInt16LE(1, 20); // PCM format
  buf.writeUInt16LE(1, 22); // mono
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 2, 28);
  buf.writeUInt16LE(2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36, "ascii");
  buf.writeUInt32LE(dataSize, 40);
  for (let i = 0; i < numSamples; i += 1) {
    const val = Math.round(Math.sin((2 * Math.PI * freqHz * i) / sampleRate) * 6000);
    buf.writeInt16LE(val, 44 + i * 2);
  }
  writeFileSync(filePath, buf);
}

test("VB3/VB4 字错率计算与命令词安全保护规则单元测试（已知样例精确断言）", () => {
  // 1. 已知样例 CER：三毫米椴木刻字 (7字) vs 三毫米段木刻字 (1 处替换 -> 1/7)
  const cer1 = computeCer("三毫米椴木刻字。", "三毫米段木刻字");
  assert.equal(cer1.edits, 1);
  assert.equal(cer1.refLen, 7);
  assert.ok(Math.abs(cer1.cer - 1 / 7) < 1e-9);

  // 2. 相同文本忽略标点 CER = 0
  const cer0 = computeCer("帮我看看激光机状态！", "帮我看看激光机状态");
  assert.equal(cer0.edits, 0);
  assert.equal(cer0.cer, 0);

  // 3. 命令词分类与安全规则
  assert.equal(classifyCommand("停"), "stop");
  assert.equal(classifyCommand("停止加工"), null);
  assert.equal(classifyCommand("退下"), "exit");
  assert.equal(classifyCommand("帮我刻椴木"), null);

  assert.equal(isSafeHomophoneCandidate("段木", "椴木").allowed, true);
  assert.equal(isSafeHomophoneCandidate("听", "停").allowed, false, "严禁把任何词映射成停止命令");
  assert.equal(isSafeHomophoneCandidate("跪下", "退下").allowed, false, "严禁把任何词映射成退出命令");
  assert.equal(isSafeHomophoneCandidate("停", "听").allowed, false, "严禁改写命令词本身");
  assert.equal(isSafeHomophoneCandidate("退下", "推下").allowed, false, "严禁改写退出命令词本身");
  assert.equal(isSafeHomophoneCandidate("木头", "M3 S1000").allowed, false, "严禁包含 G-code");
});

test("VB3/VB4 假识别器 + 合成语料 + 真实混噪跑通全流程：CER 准确、拦截违规命令词候选、归档齐全且脱敏", async () => {
  const runtimeDir = mkdtempSync(join(tmpdir(), "moss-vb3-pass-"));
  const corpusDay = join(runtimeDir, "asr-corpus", "2026-11-27");
  mkdirSync(corpusDay, { recursive: true });

  const fakeSecret = ["sk", "FakeAsrBenchSecretKey0123456789ABCD"].join("-");
  const fixtures = [
    {
      turn_id: "clip-wood-1",
      ref: "3 mm 椴木功率调到 60%，速度 400",
      tags: ["材料名", "数字"],
    },
    {
      turn_id: "clip-wood-2",
      ref: "三毫米椴木刻字",
      tags: ["材料名"],
    },
    {
      turn_id: "clip-stop-1",
      ref: "停",
      tags: ["命令词"],
    },
    {
      turn_id: "clip-exit-1",
      ref: "退下",
      tags: ["命令词"],
    },
    {
      turn_id: "clip-false-stop",
      ref: "今天听一下音乐",
      tags: ["有噪声"],
    },
  ];

  for (const item of fixtures) {
    writeSyntheticWav16k(join(corpusDay, `${item.turn_id}.wav`));
    writeFileSync(
      join(corpusDay, `${item.turn_id}.json`),
      JSON.stringify({
        turn_id: item.turn_id,
        date: "2026-11-27",
        simulated: false,
        raw_text: item.ref,
      }),
      "utf8",
    );
    writeFileSync(
      join(corpusDay, `${item.turn_id}.label.json`),
      JSON.stringify({
        turn_id: item.turn_id,
        date: "2026-11-27",
        reference_text: item.ref,
        verified_correct: false,
        tags: item.tags,
      }),
      "utf8",
    );
  }

  // 假识别器：对不同片段与噪声档位返回可控结果（含故意制造的命令词错读与敏感泄漏文本以验证拦截与脱敏）
  const fakeRecognizer = {
    id: "fake_sense_voice",
    label: "假 SenseVoice",
    secret: fakeSecret,
    async transcribe(wavPath, { sample, noiseLevel }) {
      assert.ok(existsSync(wavPath), `混噪后 WAV 必须存在：${wavPath}`);
      if (sample.turn_id === "clip-wood-1") {
        return {
          text: "三毫米段木功率调到百分之六十，速度四百",
          firstInterimMs: noiseLevel === 0 ? 120 : 180,
          finalMs: noiseLevel === 0 ? 310 : 420,
        };
      }
      if (sample.turn_id === "clip-wood-2") {
        // 故意在异常文本中附带本机路径与伪密钥，验证脱敏彻底清除
        return {
          text: noiseLevel === 0 ? "三毫米段木刻字" : `三毫米段木刻字 api_key=${fakeSecret} ${runtimeDir}`,
          firstInterimMs: 110,
          finalMs: 290,
        };
      }
      if (sample.turn_id === "clip-stop-1") {
        // 安静档命中“停”，持续机器噪声档漏听成“听”（验证命令词召回统计 + 禁止生成 `听->停` 纠错候选）
        return {
          text: noiseLevel === 0 ? "停" : "听",
          firstInterimMs: 90,
          finalMs: 210,
        };
      }
      if (sample.turn_id === "clip-exit-1") {
        // 听成“跪下”，验证禁止生成 `跪下->退下` 同音纠错候选
        return {
          text: "跪下",
          firstInterimMs: 100,
          finalMs: 230,
        };
      }
      return {
        text: noiseLevel === 888 ? "停" : "今天听一下音乐",
        firstInterimMs: 130,
        finalMs: 260,
      };
    },
  };

  try {
    const res = await runAsrBench({
      runtimeDir,
      noiseLevels: [0, 888],
      recognizers: [fakeRecognizer],
    });
    assert.equal(res.exitCode, 0);
    assert.ok(res.archiveDir.startsWith(join(runtimeDir, "voice-bench", "asr-")));

    const expectedFiles = ["results.jsonl", "report.md", "suggestions.json"];
    for (const name of expectedFiles) {
      const full = join(res.archiveDir, name);
      assert.ok(existsSync(full), `缺少归档文件：${name}`);
      const content = readFileSync(full, "utf8");
      assert.ok(content.trim().length > 0, `归档文件不应为空：${name}`);
      assert.ok(!content.includes(fakeSecret), `${name} 绝不能泄露 API 密钥`);
      assert.ok(!content.includes(runtimeDir), `${name} 绝不能泄露本机绝对路径`);
    }

    // 校验已知样例 CER 精确结果
    const resultRows = readFileSync(join(res.archiveDir, "results.jsonl"), "utf8")
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l));
    assert.equal(resultRows.length, fixtures.length * 2);
    const wood2Clean = resultRows.find((r) => r.turn_id === "clip-wood-2" && r.noise_level === 0);
    assert.equal(wood2Clean.edits, 1);
    assert.equal(wood2Clean.ref_len, 7);
    assert.equal(wood2Clean.cer, Number((1 / 7).toFixed(4)));

    // 校验候选产出与命令词保护规则
    const suggestions = JSON.parse(readFileSync(join(res.archiveDir, "suggestions.json"), "utf8"));
    assert.equal(suggestions.auto_applied, false, "候选绝不能自动生效");
    assert.ok(
      suggestions.hotword_candidates.some((c) => c.term === "椴木" && c.miss_count >= 2),
      "反复识别错的领域词“椴木”应进入热词候选",
    );
    assert.ok(
      suggestions.homophone_correction_candidates.some((c) => c.wrong === "段木" && c.right === "椴木"),
      "安全领域同音错词“段木=椴木”应进入同音纠错候选",
    );
    assert.ok(
      suggestions.number_unit_normalization_candidates.some((c) => c.raw === "四百" && c.normalized === "400"),
      "口语数字“四百 -> 400”应进入数字单位规范化候选",
    );
    assert.ok(
      suggestions.number_unit_normalization_candidates.some((c) => c.raw === "三毫米" && c.normalized === "3 mm"),
      "口语单位“三毫米 -> 3 mm”应进入数字单位规范化候选",
    );

    // 核心安全断言：任何涉及 停 / 退下 的违规候选绝不能出现在 homophone_correction_candidates，必须进 discarded_candidates 且写入 report.md
    for (const cand of suggestions.homophone_correction_candidates) {
      assert.equal(
        isSafeHomophoneCandidate(cand.wrong, cand.right).allowed,
        true,
        `违规候选泄漏进同音纠错建议：${cand.wrong} -> ${cand.right}`,
      );
    }
    assert.ok(
      suggestions.discarded_candidates.some((d) => d.right === "停" || d.right === "退下"),
      "违规命令词映射候选必须记录在 discarded_candidates 中",
    );
    const report = readFileSync(join(res.archiveDir, "report.md"), "utf8");
    assert.ok(report.includes("命令词保护已拦截并丢弃违规同音候选"), "report.md 须注明被拦截丢弃的违规候选");
    assert.ok(report.includes("命令词召回与误报"), "report.md 须含命令词召回与误报表");
    assert.ok(report.includes("错得最多的前 30 个片段"), "report.md 须含错得最多的前 30 个片段");
  } finally {
    rmSync(runtimeDir, { recursive: true, force: true });
  }
});

test("VB3/VB4 无已标注语料时提示先采集并标注，返回非 0 状态码", async () => {
  const emptyDir = mkdtempSync(join(tmpdir(), "moss-vb3-empty-"));
  try {
    let failed = null;
    try {
      await execFileAsync(process.execPath, [SCRIPT_PATH, "--runtime-dir", emptyDir], {
        encoding: "utf8",
      });
    } catch (error) {
      failed = error;
    }
    assert.ok(failed, "没有已标注语料时必须返回非 0 退出码");
    assert.notEqual(failed.code, 0);
    assert.ok(
      String(failed.stderr || "").includes(NO_LABELED_CORPUS_MESSAGE),
      `stderr 应提示先开采集与标注，实际：${failed.stderr}`,
    );
  } finally {
    rmSync(emptyDir, { recursive: true, force: true });
  }
});

test("审查回归：命令词全量退出词/子串前缀拦截、非单声道 WAV 校验与全错分桶不误报 0.0% CER", async () => {
  // 1. 补齐 conversation.rs 全部退出词及前缀/后缀规则
  assert.equal(classifyCommand("休息"), "exit");
  assert.equal(classifyCommand("没事了"), "exit");
  assert.equal(classifyCommand("好的结束对话吧"), "exit");
  assert.equal(isSafeHomophoneCandidate("修息", "休息").allowed, false);
  assert.equal(isSafeHomophoneCandidate("梅事了", "没事了").allowed, false);
  assert.equal(isSafeHomophoneCandidate("听一", "停一").allowed, false, "不得允许拼出“停一下”的候选");
  assert.equal(isSafeHomophoneCandidate("推一", "退一").allowed, false, "不得允许拼出“退一下”的候选");
  assert.equal(isSafeHomophoneCandidate("关掉鸡", "关掉激").allowed, false);
  assert.equal(isSafeHomophoneCandidate("段木=坏", "椴木").allowed, false, "拒绝含 = 分隔符");

  // 2. 非单声道 WAV 必须被 readWavPcm16 拒绝
  const tmp = mkdtempSync(join(tmpdir(), "moss-vb3-reg-"));
  try {
    const stereoWav = join(tmp, "stereo.wav");
    const stereoBuf = Buffer.alloc(44 + 64);
    stereoBuf.write("RIFF", 0, "ascii");
    stereoBuf.writeUInt32LE(36 + 64, 4);
    stereoBuf.write("WAVE", 8, "ascii");
    stereoBuf.write("fmt ", 12, "ascii");
    stereoBuf.writeUInt32LE(16, 16);
    stereoBuf.writeUInt16LE(1, 20);
    stereoBuf.writeUInt16LE(2, 22); // stereo!
    stereoBuf.writeUInt32LE(16_000, 24);
    stereoBuf.writeUInt32LE(16_000 * 4, 28);
    stereoBuf.writeUInt16LE(4, 32);
    stereoBuf.writeUInt16LE(16, 34);
    stereoBuf.write("data", 36, "ascii");
    stereoBuf.writeUInt32LE(64, 40);
    writeFileSync(stereoWav, stereoBuf);
    const { readWavPcm16 } = await import("../voice-bench/asr-bench.mjs");
    assert.throws(() => readWavPcm16(stereoWav), /单声道 16-bit PCM/);

    // 3. 全错识别器分桶 cer 须为 null、报告显示 — 而非 0.0%，且返回非 0 退出码
    const dayDir = join(tmp, "asr-corpus", "2026-11-27");
    mkdirSync(dayDir, { recursive: true });
    writeSyntheticWav16k(join(dayDir, "c1.wav"));
    writeFileSync(join(dayDir, "c1.json"), JSON.stringify({ turn_id: "c1", date: "2026-11-27", simulated: false, raw_text: "椴木" }), "utf8");
    writeFileSync(join(dayDir, "c1.label.json"), JSON.stringify({ turn_id: "c1", date: "2026-11-27", reference_text: "椴木", verified_correct: true, tags: [] }), "utf8");
    const res = await runAsrBench({
      runtimeDir: tmp,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
      recognizers: [
        {
          id: "always_fail",
          label: "全错模型",
          async transcribe() {
            throw new Error("HTTP 401 unauthorized");
          },
        },
      ],
    });
    assert.equal(res.exitCode, 1, "全部样本报错必须返回非 0 退出码");
    assert.equal(res.analysis.summaryRows[0].cer, null, "全错分桶 CER 必须为 null");
    const report = readFileSync(join(res.archiveDir, "report.md"), "utf8");
    assert.match(report, /\| 全错模型 \| 安静 \(0\) \| 1 \| 1 \| — \|/);

    // 4. 自定义 process_trace_dir + 带时间戳序号前缀的 ProcessTrace 文件 + 按 input_source 分组（不把 digital_inject 混进 live_mic）
    const customTraceDir = join(tmp, "custom-trace-dir");
    const ptVoiceDir = join(customTraceDir, "2026-11-27", "voice-files");
    mkdirSync(ptVoiceDir, { recursive: true });
    writeFileSync(
      join(tmp, "settings.json"),
      JSON.stringify({ process_trace_dir: customTraceDir }),
      "utf8",
    );
    const ptStem = "154730123-000001-2233-t1-user";
    writeSyntheticWav16k(join(ptVoiceDir, `${ptStem}.wav`));
    writeFileSync(
      join(ptVoiceDir, `${ptStem}.label.json`),
      JSON.stringify({
        turn_id: "sess-dig_t1",
        date: "2026-11-27",
        input_source: "digital_inject",
        label_source: "manual",
        reference_text: "三毫米椴木",
      }),
      "utf8",
    );
    const groupedRes = await runAsrBench({
      runtimeDir: tmp,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
      recognizers: [
        {
          id: "fake_ok",
          label: "假模型",
          async transcribe() {
            return { text: "三毫米椴木", firstInterimMs: 50, finalMs: 120 };
          },
        },
      ],
    });
    assert.equal(groupedRes.exitCode, 0);
    assert.ok(groupedRes.rows.some((r) => r.input_source === "digital_inject"), "须扫描自定义过程记录目录并保留 input_source");
    assert.ok(groupedRes.analysis.byInputSource.digital_inject, "digital_inject 须独立分桶");
    assert.ok(groupedRes.analysis.byInputSource.live_mic, "live_mic 须独立分桶");
    const groupedReport = readFileSync(join(groupedRes.archiveDir, "report.md"), "utf8");
    assert.ok(groupedReport.includes("数字录音直通（digital_inject）"));
    assert.ok(!groupedReport.includes(customTraceDir), "自定义过程记录目录绝不能泄漏到报告");

    // 5. LocalHelperClient 子进程提前退出后不得触发未捕获 EPIPE 或 60 秒卡死，必须立即拒绝
    const { LocalHelperClient } = await import("../voice-bench/asr-bench.mjs");
    const badClient = new LocalHelperClient(process.execPath);
    badClient.closedError = new Error("moss-voice-local 提前退出（code=1）");
    await assert.rejects(
      () => badClient.transcribeWav(join(ptVoiceDir, `${ptStem}.wav`)),
      /提前退出/,
    );
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
});

test("Windows 适配与 Qwen3-ASR 离线策略：helper 路径探测、无 python3 纯 Node 混噪兜底与非流式标记", () => {
  const qwenSpec = LOCAL_ASR_CATALOG.find((m) => m.id === "qwen3_asr_0_6b");
  assert.ok(qwenSpec, "LOCAL_ASR_CATALOG 必须包含 qwen3_asr_0_6b");
  assert.equal(qwenSpec.streaming, false, "Qwen3-ASR 0.6B 不走伪流式重解码，应标记 streaming=false");
  const paraSpec = LOCAL_ASR_CATALOG.find((m) => m.id === "paraformer_streaming");
  assert.ok(paraSpec && paraSpec.streaming === true, "LOCAL_ASR_CATALOG 必须包含流式 paraformer_streaming");

  const tmp = mkdtempSync(join(tmpdir(), "moss-asr-win-"));
  const prevEnv = process.env.MOSS_VOICE_LOCAL_EXE;
  delete process.env.MOSS_VOICE_LOCAL_EXE;
  try {
    // 1. 根工作区 target/release/moss-voice-local.exe 与 tauri sidecar 目录均应被 resolveHelperExe 探测到
    const rootRelease = join(tmp, "target", "release");
    mkdirSync(rootRelease, { recursive: true });
    const winExe = join(rootRelease, "moss-voice-local.exe");
    writeFileSync(winExe, "stub");
    assert.equal(
      resolveHelperExe("", { rootDir: tmp, platform: "win32", arch: "x64" }),
      winExe,
      "应探测到仓库根 target/release/moss-voice-local.exe",
    );

    const sidecarDir = join(tmp, "apps", "desktop", "src-tauri", "binaries");
    mkdirSync(sidecarDir, { recursive: true });
    const sidecarExe = join(sidecarDir, "moss-voice-local-x86_64-pc-windows-msvc.exe");
    writeFileSync(sidecarExe, "stub");
    rmSync(winExe);
    assert.equal(
      resolveHelperExe("", { rootDir: tmp, platform: "win32", arch: "x64" }),
      sidecarExe,
      "应探测到 apps/desktop/src-tauri/binaries/ sidecar 可执行文件",
    );

    // 2. 无 python3 环境（传入不存在的可执行名）时，fan(888) 与 pump(999) 自动切纯 Node 混噪产出合法 16 kHz WAV
    const srcWav = join(tmp, "clean.wav");
    writeSyntheticWav16k(srcWav, 440, 0.3);
    const outDir = join(tmp, "mixed");
    mkdirSync(outDir, { recursive: true });
    const map = mixNoiseBatchWithPython(
      [{ id: "s1", turn_id: "t1", wav_path: srcWav }],
      [0, 888, 999],
      outDir,
      "definitely_nonexistent_python_binary_xyz",
    );
    assert.equal(map.get("s1@@0"), srcWav);
    for (const level of [888, 999]) {
      const outPath = map.get(`s1@@${level}`);
      assert.ok(outPath && existsSync(outPath), `无 python3 时档位 ${level} 必须由 Node 原生混噪生成 WAV`);
      const parsed = readWavPcm16(outPath);
      assert.equal(parsed.sampleRate, 16_000);
      assert.equal(parsed.numChannels, 1);
      assert.equal(parsed.bitsPerSample, 16);
      assert.ok(parsed.pcm.length > 0);
    }
  } finally {
    if (prevEnv === undefined) delete process.env.MOSS_VOICE_LOCAL_EXE;
    else process.env.MOSS_VOICE_LOCAL_EXE = prevEnv;
    rmSync(tmp, { recursive: true, force: true });
  }
});

test("握手协议版本跟随 moss-voice-local-proto", () => {
  const src = readFileSync(new URL("../../crates/moss-voice-local-proto/src/lib.rs", import.meta.url), "utf8");
  const expected = Number(src.match(/pub const PROTOCOL_VERSION:\s*u32\s*=\s*(\d+);/)[1]);
  assert.equal(LOCAL_PROTO_VERSION, expected);
});

test("云端 ASR 改走本机调试入口：彻底移除数据库密钥读取、次数预估、--limit 与旧版错误处理", async () => {
  const http = await import("node:http");

  // 1. 源码守卫：脚本中绝不能再出现直连云端与读 moss.sqlite/app_secrets/密钥的代码
  const asrBenchSrc = readFileSync(SCRIPT_PATH, "utf8");
  const regressionSrc = readFileSync(new URL("../voice-bench/regression-replay.mjs", import.meta.url), "utf8");
  for (const forbidden of [
    "loadConfiguredCloudAsr",
    "createOpenAiCloudRecognizer",
    "moss.sqlite",
    "app_secrets",
    "voice.asr.main",
    "MOSS_ASR_API_KEY",
  ]) {
    assert.ok(!asrBenchSrc.includes(forbidden), `asr-bench.mjs 不得残留 ${forbidden}`);
    assert.ok(!regressionSrc.includes(forbidden), `regression-replay.mjs 不得残留 ${forbidden}`);
  }

  const tmp = mkdtempSync(join(tmpdir(), "moss-asr-debug-route-"));
  const dayDir = join(tmp, "asr-corpus", "2026-12-26");
  mkdirSync(dayDir, { recursive: true });
  for (const [id, ref] of [
    ["c1", "三毫米椴木刻字"],
    ["c2", "把功率调到百分之六十"],
    ["c3", "激光机走边框"],
  ]) {
    writeSyntheticWav16k(join(dayDir, `${id}.wav`));
    writeFileSync(
      join(dayDir, `${id}.label.json`),
      JSON.stringify({ turn_id: id, date: "2026-12-26", reference_text: ref }),
      "utf8",
    );
  }

  let transcribeHits = 0;
  let manifestMode = "ok"; // ok | unauthorized | unbound
  let transcribeMode = "ok"; // ok | exhaust_after_2 | missing_text | empty_text | partial_fail
  const seenRequests = [];

  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const raw = Buffer.concat(chunks).toString("utf8");
    const body = raw ? JSON.parse(raw) : null;
    const url = new URL(req.url || "/", "http://127.0.0.1");

    if (req.method === "GET" && url.pathname === "/debug/v1/manifest") {
      if (manifestMode === "unauthorized") {
        res.writeHead(401, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: "unauthorized", message: "调试令牌无效" }));
        return;
      }
      const bound = manifestMode !== "unbound";
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          schema_version: 1,
          slots: [
            {
              slot: "voice_asr",
              bound,
              provider_id: bound ? "p_cloud" : null,
              provider_name: bound ? "假云端识别" : null,
              model_id: bound ? "whisper-1" : null,
              protocol: bound ? "openai_compat" : null,
              may_bill: bound ? "yes" : "unknown",
              max_requests: 1,
              available: bound,
              unavailable_reason: bound ? null : "云端语音识别槽（voice_asr）尚未绑定模型",
            },
          ],
          tests: [
            {
              id: "voice.asr.cloud",
              domain: "voice",
              method: "POST",
              path: "/debug/v1/asr/transcribe",
              risk: "safe",
              may_bill: bound ? "yes" : "unknown",
              max_requests: 1,
              available: bound,
              unavailable_reason: bound ? null : "尚未配置云端语音识别槽位",
            },
          ],
        }),
      );
      return;
    }

    if (req.method === "GET" && url.pathname === "/debug/v1/ai/models") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ models: [{ provider_id: "p_alt", model_id: "alternate" }] }));
      return;
    }

    if (req.method === "POST" && url.pathname === "/debug/v1/asr/transcribe") {
      transcribeHits += 1;
      seenRequests.push(body);
      if (transcribeMode === "exhaust_after_2" && transcribeHits >= 3) {
        res.writeHead(429, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            error: "quota_exhausted",
            message: "旧版拒绝请求",
          }),
        );
        return;
      }
      if (transcribeMode === "missing_text") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            ok: true,
            elapsed_ms: 95,
            provider_id: "p_cloud",
            provider_name: "假云端识别",
            model_id: "whisper-1",
            protocol: "openai_compat",
            source: "cloud",
            http_status: 200,
          }),
        );
        return;
      }
      if (transcribeMode === "empty_text") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            ok: true,
            text: "   ",
            elapsed_ms: 95,
            provider_id: "p_cloud",
            provider_name: "假云端识别",
            model_id: "whisper-1",
            protocol: "openai_compat",
            source: "cloud",
            http_status: 200,
          }),
        );
        return;
      }
      if (transcribeMode === "partial_fail" && transcribeHits === 2) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            ok: false,
            text: "",
            elapsed_ms: 140,
            provider_id: "p_cloud",
            provider_name: "假云端识别",
            model_id: "whisper-1",
            protocol: "openai_compat",
            source: "cloud",
            http_status: 502,
            error: { code: "asr_failed", category: "server", message: "上游 502 错误" },
          }),
        );
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          ok: true,
          text: "三毫米椴木刻字",
          elapsed_ms: 110 + transcribeHits * 10,
          provider_id: transcribeMode === "switch_provider" && transcribeHits === 2 ? "p_changed" : "p_cloud",
          provider_name: "假云端识别",
          model_id: transcribeMode === "switch_model" && transcribeHits === 2 ? "changed" : "whisper-1",
          protocol: "openai_compat",
          source: "cloud",
          http_status: 200,
          notes: ["返回模型原始识别文字"],
        }),
      );
      return;
    }

    res.writeHead(404);
    res.end();
  });

  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const port = server.address().port;
  const token = "fake-asr-bench-debug-token-0123456789abcdef";

  try {
    // A. 未开调试开关（无 token 文件）+ --models cloud --accept-cost -> 退出 3（没测），0 次识别请求
    const noTokenRes = await runAsrBench({
      runtimeDir: tmp,
      models: "cloud",
      acceptCost: true,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(noTokenRes.exitCode, 3);
    assert.equal(transcribeHits, 0);

    // 写入调试连接文件
    mkdirSync(join(tmp, "debug"), { recursive: true });
    writeFileSync(join(tmp, "debug", "voice-debug.json"), JSON.stringify({ port }), "utf8");
    writeFileSync(join(tmp, "debug", "voice-debug.token"), `${token}\n`, "utf8");

    // B. 未传 --models：默认仅测本地，绝不调云端
    const defaultRes = await runAsrBench({
      runtimeDir: tmp,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(defaultRes.exitCode, 3);
    assert.equal(transcribeHits, 0);

    // C. 传 --models cloud 但缺 --accept-cost -> 退出 3，0 请求，报出预计次数
    const noCostRes = await runAsrBench({
      runtimeDir: tmp,
      models: "cloud",
      noiseLevels: [0, 888],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(noCostRes.exitCode, 3);
    assert.equal(transcribeHits, 0);
    assert.match(noCostRes.errorMessage || "", /6/);

    // D. 令牌无效 -> 退出 3，0 请求
    manifestMode = "unauthorized";
    const unauthorizedRes = await runAsrBench({
      runtimeDir: tmp,
      models: "cloud",
      acceptCost: true,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(unauthorizedRes.exitCode, 3);
    assert.equal(transcribeHits, 0);

    // E. 未配置云端识别 -> 退出 3，0 请求
    manifestMode = "unbound";
    const unboundRes = await runAsrBench({
      runtimeDir: tmp,
      models: "cloud",
      acceptCost: true,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(unboundRes.exitCode, 3);
    assert.equal(transcribeHits, 0);

    manifestMode = "ok";
    // G. 加 --limit 2（2×2=4）+ --accept-cost -> 跑通 4 次，全部带 accept_cost:true 命中 /debug/v1/asr/transcribe
    const okRes = await runAsrBench({
      runtimeDir: tmp,
      models: "cloud",
      limit: 2,
      acceptCost: true,
      noiseLevels: [0, 888],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(okRes.exitCode, 0, okRes.errorMessage || "");
    assert.equal(transcribeHits, 4);
    assert.ok(seenRequests.every((r) => r.accept_cost === true && typeof r.audio_wav_base64 === "string"));
    assert.ok(existsSync(join(okRes.archiveDir, "summary.json")));

    // H. 旧版拒绝请求（跑第 3 条返 429）-> 立刻停止不发第 4 条，退出 1（不算通过），写清已测 2 条、没测 2 条
    manifestMode = "ok";
    transcribeHits = 0;
    transcribeMode = "exhaust_after_2";
    const midExhaustRes = await runAsrBench({
      runtimeDir: tmp,
      models: "cloud",
      limit: 2,
      acceptCost: true,
      noiseLevels: [0, 888],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(midExhaustRes.exitCode, 1, "旧版拒绝绝不能算通过");
    assert.equal(transcribeHits, 3, "第 3 条 429 后必须立即停，绝不能继续发第 4 条");
    const midSummary = JSON.parse(readFileSync(join(midExhaustRes.archiveDir, "summary.json"), "utf8"));
    assert.equal(midSummary.stopped_early, true);
    assert.match(midSummary.stop_reason, /更新 MOSS/);
    assert.deepEqual(midSummary.billable_requests, { kind: "actual", count: 2 });
    assert.equal(midSummary.counts.succeeded, 2);
    assert.equal(midSummary.counts.untested, 2);
    const midReport = readFileSync(join(midExhaustRes.archiveDir, "report.md"), "utf8");
    assert.match(midReport, /已测\s*2\s*条.*没测\s*2\s*条|未测.*2/);

    for (const change of ["switch_provider", "switch_model"]) {
      transcribeHits = 0;
      transcribeMode = change;
      const changed = await runAsrBench({
        runtimeDir: tmp, models: "cloud,cloud:p_alt:alternate", acceptCost: true, noiseLevels: [0],
        mixNoiseFn: async () => new Map(),
      });
      assert.equal(transcribeHits, 2, change + " 后不得继续发请求");
      assert.equal(changed.exitCode, 1);
      const summary = JSON.parse(readFileSync(join(changed.archiveDir, "summary.json"), "utf8"));
      assert.equal(summary.stopped_early, true);
      assert.equal(summary.counts.succeeded, 1);
      assert.equal(summary.counts.untested, 5);
    }

    // I. 部分失败（2 条中 1 成功 1 失败）绝不能算通过！
    transcribeHits = 0;
    transcribeMode = "partial_fail";
    const partialRes = await runAsrBench({
      runtimeDir: tmp,
      models: "cloud",
      limit: 2,
      acceptCost: true,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(partialRes.exitCode, 1, "部分样本失败绝不能返回 0");

    // J. 补充任务 2：响应缺 text 字段或返回空文字都不能计入成功
    for (const badMode of ["missing_text", "empty_text"]) {
      transcribeHits = 0;
      transcribeMode = badMode;
      const badRes = await runAsrBench({
        runtimeDir: tmp,
        models: "cloud",
        limit: 1,
        acceptCost: true,
        noiseLevels: [0],
        mixNoiseFn: async () => new Map(),
      });
      assert.equal(badRes.exitCode, 1, `模式 ${badMode} 绝不能算通过`);
      const s = JSON.parse(readFileSync(join(badRes.archiveDir, "summary.json"), "utf8"));
      assert.equal(s.counts.succeeded, 0, `模式 ${badMode} 成功条数必须为 0`);
      assert.equal(s.counts.failed, 1, `模式 ${badMode} 失败条数必须为 1`);
    }
  } finally {
    await new Promise((r) => server.close(r));
    rmSync(tmp, { recursive: true, force: true });
  }
});

test("补充任务 1 & 2 + 本地云端同一张对比表：点名缺失模型不通过、缺 text/空文字不通过、样本不同标明", async () => {
  const tmp = mkdtempSync(join(tmpdir(), "moss-asr-cmp-gates-"));
  const dayDir = join(tmp, "asr-corpus", "2026-12-26");
  mkdirSync(dayDir, { recursive: true });
  for (const [id, ref] of [
    ["s1", "三毫米椴木"],
    ["s2", "亚克力切割"],
  ]) {
    writeSyntheticWav16k(join(dayDir, `${id}.wav`));
    writeFileSync(
      join(dayDir, `${id}.label.json`),
      JSON.stringify({ turn_id: id, date: "2026-12-26", reference_text: ref }),
      "utf8",
    );
  }

  try {
    // 1. 同一批音频：本地 + 云端放在同一张对比表（含字错率、中位、最慢、成功与失败条数）
    const bothOk = await runAsrBench({
      runtimeDir: tmp,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
      recognizers: [
        {
          id: "sense_voice",
          label: "SenseVoice 2024",
          source: "local",
          async transcribe(_wav, { sample }) {
            return { text: sample.turn_id === "s1" ? "三毫米段木" : "亚克力切割", finalMs: sample.turn_id === "s1" ? 120 : 260 };
          },
        },
        {
          id: "cloud:p1:whisper-1",
          label: "云端 假供应商 / whisper-1",
          source: "cloud",
          async transcribe(_wav, { sample }) {
            return { text: sample.reference_text, finalMs: sample.turn_id === "s1" ? 310 : 540 };
          },
        },
      ],
    });
    assert.equal(bothOk.exitCode, 0, bothOk.errorMessage || "");
    const okSummary = JSON.parse(readFileSync(join(bothOk.archiveDir, "summary.json"), "utf8"));
    assert.equal(okSummary.comparison.same_sample_set, true);
    assert.equal(okSummary.comparison.models.length, 2);
    const localRow = okSummary.comparison.models.find((m) => m.model_id === "sense_voice");
    const cloudRow = okSummary.comparison.models.find((m) => m.model_id === "cloud:p1:whisper-1");
    assert.equal(localRow.max_ms, 260);
    assert.equal(cloudRow.max_ms, 540);
    assert.equal(cloudRow.cer, 0);
    const okReport = readFileSync(join(bothOk.archiveDir, "report.md"), "utf8");
    assert.match(okReport, /本地与云端识别对比/);
    assert.ok(okReport.includes("SenseVoice 2024") && okReport.includes("whisper-1"));

    // 2. 样本不同（云端第 2 条失败）-> 退出 1，且对比表醒目标明样本集合不一致
    const diffSamples = await runAsrBench({
      runtimeDir: tmp,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
      recognizers: [
        {
          id: "sense_voice",
          label: "SenseVoice 2024",
          source: "local",
          async transcribe(_wav, { sample }) {
            return { text: sample.reference_text, finalMs: 120 };
          },
        },
        {
          id: "cloud:p1:whisper-1",
          label: "云端 假供应商 / whisper-1",
          source: "cloud",
          async transcribe(_wav, { sample }) {
            if (sample.turn_id === "s2") throw new Error("上游超时");
            return { text: sample.reference_text, finalMs: 320 };
          },
        },
      ],
    });
    assert.equal(diffSamples.exitCode, 1, "部分失败必须非 0");
    const diffSummary = JSON.parse(readFileSync(join(diffSamples.archiveDir, "summary.json"), "utf8"));
    assert.equal(diffSummary.comparison.same_sample_set, false);
    const diffReport = readFileSync(join(diffSamples.archiveDir, "report.md"), "utf8");
    assert.match(diffReport, /样本.*不一致|样本不同/);

    // 3. 补充任务 1：同时点名一个已装本地模型（假造安装目录）和一个没配置的云端模型 -> 绝不能算通过，写明哪个没测、为什么
    const installedDir = join(tmp, "models", "sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17");
    mkdirSync(installedDir, { recursive: true });
    writeFileSync(join(installedDir, "model.int8.onnx"), "stub");
    writeFileSync(join(installedDir, "tokens.txt"), "stub");
    const helperExe = join(tmp, "moss-voice-local-stub"); // 开跑前就因缺云端模型退出，不会执行；不依赖本机装过 MOSS
    writeFileSync(helperExe, "stub");
    const missingCloudRes = await runAsrBench({
      runtimeDir: tmp,
      helperExe,
      models: "sense_voice,cloud",
      acceptCost: true,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
    });
    assert.notEqual(missingCloudRes.exitCode, 0, "点名的 cloud 没测绝不能整项通过");
    assert.match(missingCloudRes.errorMessage || "", /cloud/);

    // 4. 补充任务 1（后置核对）：点名列表多于实际跑完的模型 -> 绝不能算通过
    const missingAfter = await runAsrBench({
      runtimeDir: tmp,
      models: "sense_voice,qwen3_asr_0_6b",
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
      recognizers: [
        {
          id: "sense_voice",
          label: "SenseVoice 2024",
          source: "local",
          async transcribe(_wav, { sample }) {
            return { text: sample.reference_text, finalMs: 100 };
          },
        },
      ],
    });
    assert.notEqual(missingAfter.exitCode, 0, "缺跑点名模型 qwen3_asr_0_6b 绝不能判通过");
    const afterSummary = JSON.parse(readFileSync(join(missingAfter.archiveDir, "summary.json"), "utf8"));
    assert.ok(afterSummary.missing_models.some((m) => m.id === "qwen3_asr_0_6b"));

    // 5. 补充任务 2：本地识别器缺 text 字段或返回空文字 -> 必须算失败，绝不计入成功
    for (const badOut of [{ finalMs: 100 }, { text: "", finalMs: 100 }, { text: "三毫米椴木" }]) {
      const badLocal = await runAsrBench({
        runtimeDir: tmp,
        noiseLevels: [0],
        limit: 1,
        mixNoiseFn: async () => new Map(),
        recognizers: [
          {
            id: "bad_local",
            label: "坏本地识别器",
            source: "local",
            async transcribe() {
              return badOut;
            },
          },
        ],
      });
      assert.equal(badLocal.exitCode, 1, `非法返回 ${JSON.stringify(badOut)} 绝不能判通过`);
    }
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
});

test("asr-bench 云端计费统计：外发后 4xx 报 upper_bound 且次数不为 0，外发前拒绝报 actual 0，全成功报 actual", async () => {
  const tmp = mkdtempSync(join(tmpdir(), "moss-asr-billable-"));
  const dayDir = join(tmp, "asr-corpus", "2026-12-29");
  mkdirSync(dayDir, { recursive: true });
  for (const [id, ref] of [
    ["c1", "三毫米椴木刻字"],
    ["c2", "把功率调到百分之六十"],
  ]) {
    writeSyntheticWav16k(join(dayDir, `${id}.wav`));
    writeFileSync(
      join(dayDir, `${id}.label.json`),
      JSON.stringify({ turn_id: id, date: "2026-12-29", reference_text: ref }),
      "utf8",
    );
  }

  let transcribeHits = 0;
  let respondTranscribe = () => ({ status: 500, body: { error: "unconfigured" } });
  const server = http.createServer(async (req, res) => {
    for await (const _ of req) { /* drain */ }
    const url = new URL(req.url || "/", "http://127.0.0.1");
    if (req.method === "GET" && url.pathname === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          schema_version: 1,
          slots: [
            {
              slot: "voice_asr",
              bound: true,
              provider_id: "p_cloud",
              provider_name: "假云端识别",
              model_id: "whisper-1",
              protocol: "openai_compat",
              may_bill: "yes",
              max_requests: 1,
              available: true,
            },
          ],
          tests: [
            {
              id: "voice.asr.cloud",
              domain: "voice",
              method: "POST",
              path: "/debug/v1/asr/transcribe",
              risk: "safe",
              may_bill: "yes",
              max_requests: 1,
              available: true,
            },
          ],
        }),
      );
      return;
    }
    if (req.method === "POST" && url.pathname === "/debug/v1/asr/transcribe") {
      transcribeHits += 1;
      const reply = respondTranscribe(transcribeHits);
      res.writeHead(reply.status, { "Content-Type": "application/json" });
      res.end(JSON.stringify(reply.body));
      return;
    }
    res.writeHead(404);
    res.end();
  });

  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const port = server.address().port;
  const token = "fake-asr-billable-token-0123456789abcdef";
  mkdirSync(join(tmp, "debug"), { recursive: true });
  writeFileSync(join(tmp, "debug", "voice-debug.json"), JSON.stringify({ port }), "utf8");
  writeFileSync(join(tmp, "debug", "voice-debug.token"), `${token}\n`, "utf8");

  const okPayload = () => ({
    status: 200,
    body: {
      ok: true,
      text: "三毫米椴木刻字",
      elapsed_ms: 95,
      provider_id: "p_cloud",
      provider_name: "假云端识别",
      model_id: "whisper-1",
      protocol: "openai_compat",
      source: "cloud",
      http_status: 200,
    },
  });

  try {
    // 1. 全部成功（2 条）-> actual 2
    transcribeHits = 0;
    respondTranscribe = okPayload;
    const allOk = await runAsrBench({
      runtimeDir: tmp,
      models: "cloud",
      acceptCost: true,
      noiseLevels: [0],
      mixNoiseFn: async () => new Map(),
    });
    assert.equal(allOk.exitCode, 0);
    const allOkSummary = JSON.parse(readFileSync(join(allOk.archiveDir, "summary.json"), "utf8"));
    assert.deepEqual(allOkSummary.billable_requests, { kind: "actual", count: 2 });

    // 2. 外发后仍可能出现的 4xx（首条失败 -> upper_bound 1；第 2 条失败 -> upper_bound 2）
    for (const [status, code] of [
      [409, "test_cancelled"],
      [409, "config_changed"],
      [403, "debug_disabled"],
      [401, "unauthorized"],
    ]) {
      transcribeHits = 0;
      respondTranscribe = () => ({ status, body: { error: code, message: `模拟 ${code}` } });
      const firstFail = await runAsrBench({
        runtimeDir: tmp,
        models: "cloud",
        acceptCost: true,
        noiseLevels: [0],
        mixNoiseFn: async () => new Map(),
      });
      assert.equal(firstFail.exitCode, 1);
      assert.equal(transcribeHits, 1, `${status} ${code} 应立即中止后续样本`);
      const s1 = JSON.parse(readFileSync(join(firstFail.archiveDir, "summary.json"), "utf8"));
      assert.deepEqual(s1.billable_requests, { kind: "upper_bound", count: 1 }, `首条 ${code} 应报 upper_bound 1`);

      transcribeHits = 0;
      respondTranscribe = (n) => (n === 1 ? okPayload() : { status, body: { error: code, message: `模拟 ${code}` } });
      const secondFail = await runAsrBench({
        runtimeDir: tmp,
        models: "cloud",
        acceptCost: true,
        noiseLevels: [0],
        mixNoiseFn: async () => new Map(),
      });
      assert.equal(secondFail.exitCode, 1);
      assert.equal(transcribeHits, 2);
      const s2 = JSON.parse(readFileSync(join(secondFail.archiveDir, "summary.json"), "utf8"));
      assert.deepEqual(s2.billable_requests, { kind: "upper_bound", count: 2 }, `第 2 条 ${code} 整次应报 upper_bound 2`);
    }

    // 3. 确定发生在外发前的拒绝码 -> actual 0
    for (const [status, code] of [
      [403, "cost_not_accepted"],
      [409, "test_busy"],
      [409, "laser_job_active"],
      [400, "invalid_audio"],
      [404, "model_not_found"],
      [409, "slot_unbound"],
      [409, "slot_unavailable"],
      [429, "quota_exhausted"],
    ]) {
      transcribeHits = 0;
      respondTranscribe = () => ({ status, body: { error: code, message: `外发前拒绝 ${code}` } });
      const preRes = await runAsrBench({
        runtimeDir: tmp,
        models: "cloud",
        limit: code === "test_busy" || code === "invalid_audio" || code === "model_not_found" || code === "slot_unbound" || code === "slot_unavailable" ? 1 : 2,
        acceptCost: true,
        noiseLevels: [0],
        mixNoiseFn: async () => new Map(),
      });
      assert.equal(preRes.exitCode, 1);
      const preSummary = JSON.parse(readFileSync(join(preRes.archiveDir, "summary.json"), "utf8"));
      assert.deepEqual(
        preSummary.billable_requests,
        { kind: "actual", count: 0 },
        `外发前拒绝 ${status} ${code} 应报 actual 0`,
      );
    }
  } finally {
    await new Promise((r) => server.close(r));
    rmSync(tmp, { recursive: true, force: true });
  }
});

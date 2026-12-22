// models.dev 内置快照生成脚本单元测试（离线夹具 + 真实内置快照契约验收）。
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  DEFAULT_OUTPUT_PATH,
  buildSnapshotFromModelsDevApi,
  normalizeModelsDevProvider,
  serializeCompactSnapshot,
} from "../sync-model-catalog-snapshot.mjs";

const SCRIPT_PATH = resolve(fileURLToPath(new URL("../sync-model-catalog-snapshot.mjs", import.meta.url)));

const SYNTHETIC_MODELS_DEV = {
  "alibaba-cn": {
    id: "alibaba-cn",
    models: {
      "qwen3.5-plus": {
        id: "qwen3.5-plus",
        name: "Qwen3.5 Plus",
        family: "qwen-plus",
        tool_call: true,
        reasoning: true,
        release_date: "2026-02-16",
        modalities: { input: ["text", "image", "video"], output: ["text"] },
        limit: { context: 1000000 },
      },
      "deepseek-v4-pro": {
        id: "deepseek-v4-pro",
        name: "DeepSeek V4 Pro",
        family: "deepseek-pro",
        tool_call: true,
        reasoning: true,
        release_date: "2026-04-24",
        modalities: { input: ["text"], output: ["text"] },
        limit: { context: 1000000 },
      },
      "qwen-vl-ocr": {
        id: "qwen-vl-ocr",
        name: "Qwen-VL OCR",
        family: "qwen-vl",
        tool_call: false,
        reasoning: false,
        release_date: "2024-10",
        modalities: { input: ["text", "image"], output: ["text"] },
        limit: { context: 34096 },
      },
      "qwen3-asr-flash": {
        id: "qwen3-asr-flash",
        name: "Qwen3-ASR Flash",
        family: "qwen-asr-flash",
        tool_call: false,
        reasoning: false,
        release_date: "2025-09-08",
        modalities: { input: ["audio"], output: ["text"] },
        limit: { context: 53248 },
      },
      "qwen3-omni-flash-realtime": {
        id: "qwen3-omni-flash-realtime",
        name: "Qwen3 Omni Realtime",
        modalities: { input: ["text", "audio"], output: ["text", "audio"] },
        limit: { context: 65536 },
      },
    },
  },
  alibaba: {
    id: "alibaba",
    models: {
      "qwen-vl-ocr": {
        id: "qwen-vl-ocr",
        name: "Qwen-VL OCR",
        family: "qwen-vl",
        tool_call: false,
        reasoning: false,
        release_date: "2024-10-28",
        modalities: { input: ["text", "image"], output: ["text"] },
        limit: { context: 38192 },
      },
    },
  },
  "alibaba-token-plan-cn": {
    id: "alibaba-token-plan-cn",
    models: {
      "wan2.7-image": {
        id: "wan2.7-image",
        name: "Wan2.7 Image",
        release_date: "2026-05-29",
        modalities: { input: ["text", "image"], output: ["image"] },
        limit: { context: 8192 },
      },
      "z-image-turbo": {
        id: "z-image-turbo",
        name: "Z-Image Turbo",
        release_date: "2026-03-01",
        modalities: { input: ["text", "image"], output: ["image"] },
        limit: { context: 8192 },
      },
      "happyhorse-1.1-t2v": {
        id: "happyhorse-1.1-t2v",
        name: "HappyHorse T2V",
        modalities: { input: ["text"], output: ["video"] },
      },
      "wan2.2-kf2v-flash": {
        id: "wan2.2-kf2v-flash",
        name: "Wan2.2 KF2V Flash",
        modalities: { input: ["text", "image"], output: ["text"] },
      },
    },
  },
  deepseek: {
    id: "deepseek",
    models: {
      "deepseek-v4-pro": {
        id: "deepseek-v4-pro",
        name: "DeepSeek V4 Pro",
        family: "deepseek-pro",
        tool_call: true,
        reasoning: true,
        release_date: "2026-08-13",
        modalities: { input: ["text"], output: ["text"] },
        limit: { context: 1048576 },
      },
    },
  },
  moonshotai: {
    id: "moonshotai",
    models: {
      "kimi-k2.6": {
        id: "kimi-k2.6",
        name: "Kimi K2.6",
        family: "kimi",
        tool_call: true,
        reasoning: true,
        release_date: "2026-04-20",
        modalities: { input: ["text", "image", "video"], output: ["text"] },
        limit: { context: 262144 },
      },
    },
  },
  "siliconflow-cn": {
    id: "siliconflow-cn",
    models: {
      "moonshotai/Kimi-K2.6": {
        id: "moonshotai/Kimi-K2.6",
        name: "moonshotai/Kimi-K2.6",
        family: "kimi",
        tool_call: true,
        reasoning: false,
        release_date: "2026-04-20",
        modalities: { input: ["text", "image"], output: ["text"] },
        limit: { context: 262000 },
      },
    },
  },
  openai: {
    id: "openai",
    models: {
      "gpt-4o": {
        id: "gpt-4o",
        name: "GPT-4o",
        family: "gpt",
        tool_call: true,
        reasoning: false,
        release_date: "2024-05-13",
        modalities: { input: ["text", "image"], output: ["text"] },
        limit: { context: 128000 },
      },
      "gpt-4o-audio-preview": {
        id: "gpt-4o-audio-preview",
        name: "GPT-4o Audio",
        family: "gpt",
        tool_call: true,
        reasoning: false,
        release_date: "2024-10-01",
        modalities: { input: ["text", "audio"], output: ["text", "audio"] },
        limit: { context: 128000 },
      },
      "text-embedding-3-large": {
        id: "text-embedding-3-large",
        name: "Embedding Large",
        modalities: { input: ["text"], output: ["text"] },
      },
    },
  },
  openrouter: {
    id: "openrouter",
    models: {
      "openai/gpt-4o": {
        id: "openai/gpt-4o",
        name: "GPT-4o",
        family: "gpt",
        tool_call: true,
        reasoning: false,
        release_date: "2024-05-13",
        modalities: { input: ["text", "image"], output: ["text"] },
        limit: { context: 128000 },
      },
      "thinkingmachines/inkling": {
        id: "thinkingmachines/inkling",
        name: "Inkling",
        family: "inkling",
        tool_call: true,
        reasoning: true,
        release_date: "2026-05-01",
        modalities: { input: ["text", "image"], output: ["text"] },
        limit: { context: 131072 },
      },
      "openrouter/auto": {
        id: "openrouter/auto",
        name: "Auto",
        modalities: { input: ["text", "image"], output: ["text", "image"] },
      },
      "~openai/gpt-latest": {
        id: "~openai/gpt-latest",
        name: "Proxy Latest",
        modalities: { input: ["text"], output: ["text"] },
      },
      "meta-llama/llama-guard-4-12b": {
        id: "meta-llama/llama-guard-4-12b",
        name: "Llama Guard",
        modalities: { input: ["text", "image"], output: ["text"] },
      },
      "google/gemma-4-31b-it:free": {
        id: "google/gemma-4-31b-it:free",
        name: "Gemma 4 Free",
        family: "gemma-free",
        tool_call: true,
        reasoning: true,
        release_date: "2026-04-01",
        modalities: { input: ["text", "image"], output: ["text"] },
        limit: { context: 131072 },
      },
    },
  },
  google: {
    id: "google",
    models: {
      "gemini-2.5-flash-preview-tts": {
        id: "gemini-2.5-flash-preview-tts",
        name: "Gemini TTS",
        family: "gemini-tts",
        release_date: "2025-05-01",
        modalities: { input: ["text"], output: ["audio"] },
        limit: { context: 8192 },
      },
    },
  },
  xai: {
    id: "xai",
    models: {
      "grok-imagine-video": {
        id: "grok-imagine-video",
        name: "Grok Video",
        modalities: { input: ["text", "image"], output: ["video"] },
      },
    },
  },
  volcengine: {
    id: "volcengine",
    models: {
      "doubao-seedance-1-0-pro": {
        id: "doubao-seedance-1-0-pro",
        name: "Doubao Seedance",
        modalities: { input: ["text"], output: ["text"] },
      },
    },
  },
  minimax: {
    id: "minimax",
    models: {
      "minimax-hailuo-02": {
        id: "minimax-hailuo-02",
        name: "MiniMax Hailuo",
        modalities: { input: ["text"], output: ["text"] },
      },
    },
  },
};

test("normalizeModelsDevProvider 覆盖主力厂商与别名映射", () => {
  assert.equal(normalizeModelsDevProvider("alibaba-cn")?.vendor, "dashscope");
  assert.equal(normalizeModelsDevProvider("alibaba")?.vendor, "dashscope");
  assert.equal(normalizeModelsDevProvider("dashscope")?.vendor, "dashscope");
  assert.equal(normalizeModelsDevProvider("deepseek")?.vendor, "deepseek");
  assert.equal(normalizeModelsDevProvider("zhipuai")?.vendor, "zhipu");
  assert.equal(normalizeModelsDevProvider("zhipu")?.vendor, "zhipu");
  assert.equal(normalizeModelsDevProvider("moonshotai")?.vendor, "moonshot");
  assert.equal(normalizeModelsDevProvider("moonshot")?.vendor, "moonshot");
  assert.equal(normalizeModelsDevProvider("minimax")?.vendor, "minimax");
  assert.equal(normalizeModelsDevProvider("volcengine")?.vendor, "volcengine");
  assert.equal(normalizeModelsDevProvider("ark")?.vendor, "volcengine");
  assert.equal(normalizeModelsDevProvider("siliconflow")?.vendor, "siliconflow");
  assert.equal(normalizeModelsDevProvider("siliconflow-cn")?.vendor, "siliconflow");
  assert.equal(normalizeModelsDevProvider("openrouter")?.vendor, "openrouter");
  assert.equal(normalizeModelsDevProvider("openai")?.vendor, "openai");
  assert.equal(normalizeModelsDevProvider("anthropic")?.vendor, "anthropic");
  assert.equal(normalizeModelsDevProvider("google")?.vendor, "google");
  assert.equal(normalizeModelsDevProvider("xai")?.vendor, "xai");
  assert.equal(normalizeModelsDevProvider("groq")?.vendor, "groq");
  assert.equal(normalizeModelsDevProvider("unknown-relay"), null);
});

test("buildSnapshotFromModelsDevApi 正确提取能力、处理 ctx 冲突、排除非生成模型并确定性排序", () => {
  const snap = buildSnapshotFromModelsDevApi(JSON.stringify(SYNTHETIC_MODELS_DEV), "2026-12-22");
  assert.equal(snap.source, "models.dev");
  assert.equal(snap.generated_at, "2026-12-22");

  // 键严格 ASCII 排序
  const keys = Object.keys(snap.models);
  const sorted = [...keys].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  assert.deepEqual(keys, sorted);

  // 所有来源一致时顶层写 ctx 且不冗余写 p
  assert.deepEqual(snap.models["gpt-4o"], {
    n: "GPT-4o",
    f: "gpt",
    r: "2024-05-13",
    c: ["chat", "tool_use", "vision"],
    ctx: 128000,
  });

  // 跨厂商 ctx / r 冲突时省略顶层 ctx，原厂 deepseek 优先作为顶层 r，差异写进 p
  assert.equal(snap.models["deepseek-v4-pro"].ctx, undefined);
  assert.equal(snap.models["deepseek-v4-pro"].r, "2026-08-13");
  assert.deepEqual(snap.models["deepseek-v4-pro"].p, {
    dashscope: { ctx: 1000000, r: "2026-04-24" },
    deepseek: { ctx: 1048576 },
  });

  // 同一厂商内部（alibaba vs alibaba-cn）ctx 冲突时顶层与该厂商 p 均不瞎填 ctx
  assert.equal(snap.models["qwen-vl-ocr"].ctx, undefined);
  assert.equal(snap.models["qwen-vl-ocr"].p, undefined);
  assert.equal(snap.models["qwen-vl-ocr"].r, "2024-10-01");

  // kimi-k2.6 跨厂商能力与 ctx 差异：原厂 moonshot 占顶层（含 vision + reasoning），siliconflow 差异落入 p
  assert.equal(snap.models["kimi-k2.6"].n, "Kimi K2.6");
  assert.deepEqual(snap.models["kimi-k2.6"].c, ["chat", "tool_use", "vision", "reasoning"]);
  assert.equal(snap.models["kimi-k2.6"].ctx, undefined);
  assert.deepEqual(snap.models["kimi-k2.6"].p, {
    moonshot: { ctx: 262144 },
    siliconflow: { c: ["chat", "tool_use", "vision"], ctx: 262000 },
  });

  // 纯生图/改图不误标 vision；z-image 永不标 image_edit
  assert.deepEqual(snap.models["wan2.7-image"].c, ["image_gen", "image_edit"]);
  assert.deepEqual(snap.models["z-image-turbo"].c, ["image_gen"]);

  // 纯 ASR / 纯 TTS 正确提取；音频对话模型绝不误标 tts/asr
  assert.deepEqual(snap.models["qwen3-asr-flash"].c, ["asr"]);
  assert.deepEqual(snap.models["gemini-2.5-flash-preview-tts"].c, ["tts"]);
  assert.deepEqual(snap.models["gpt-4o-audio-preview"].c, ["chat", "tool_use"]);

  // 排除 embedding / video / guard / realtime / openrouter meta；inkling 不被 kling 误杀
  assert.equal(snap.models["text-embedding-3-large"], undefined);
  assert.equal(snap.models["happyhorse-1.1-t2v"], undefined);
  assert.equal(snap.models["wan2.2-kf2v-flash"], undefined);
  assert.equal(snap.models["grok-imagine-video"], undefined);
  assert.equal(snap.models["doubao-seedance-1-0-pro"], undefined);
  assert.equal(snap.models["minimax-hailuo-02"], undefined);
  assert.equal(snap.models["qwen3-omni-flash-realtime"], undefined);
  assert.equal(snap.models["llama-guard-4-12b"], undefined);
  assert.equal(snap.models["auto"], undefined);
  assert.equal(snap.models["gpt-latest"], undefined);
  assert.ok(snap.models["inkling"], "inkling 不应被视频模型 kling 规则误杀");
  assert.equal(snap.models["gemma-4-31b-it"].f, "gemma");

  // 绝不包含 supported_endpoints 或任何端点字段
  const json = serializeCompactSnapshot(snap);
  assert.ok(!json.includes("supported_endpoints"));
  assert.ok(!json.includes("chat_completions"));
});

test("CLI --input 离线模式与确定性重复运行输出逐字节一致", () => {
  const dir = mkdtempSync(join(tmpdir(), "moss-catalog-sync-"));
  try {
    const inputPath = join(dir, "models-dev.json");
    const out1 = join(dir, "out1.json");
    const out2 = join(dir, "out2.json");
    writeFileSync(inputPath, JSON.stringify(SYNTHETIC_MODELS_DEV), "utf8");

    execFileSync(
      process.execPath,
      [SCRIPT_PATH, "--input", inputPath, "--output", out1, "--generated-at", "2026-12-22"],
      { stdio: "pipe" },
    );
    execFileSync(
      process.execPath,
      [SCRIPT_PATH, "--input", inputPath, "--output", out2, "--generated-at", "2026-12-22"],
      { stdio: "pipe" },
    );
    const b1 = readFileSync(out1, "utf8");
    const b2 = readFileSync(out2, "utf8");
    assert.equal(b1, b2);
    assert.ok(b1.endsWith("\n"));
    assert.ok(!b1.includes("\n  "), "输出必须为紧凑单行 JSON");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("畸形或空输入被严格拒绝", () => {
  assert.throws(() => buildSnapshotFromModelsDevApi("", "2026-12-22"));
  assert.throws(() => buildSnapshotFromModelsDevApi("[]", "2026-12-22"));
  assert.throws(() => buildSnapshotFromModelsDevApi("{}", "2026-12-22"));
  assert.throws(() => buildSnapshotFromModelsDevApi("{bad", "2026-12-22"));
  assert.throws(() => buildSnapshotFromModelsDevApi(JSON.stringify(SYNTHETIC_MODELS_DEV), ""));
  assert.throws(() =>
    buildSnapshotFromModelsDevApi(JSON.stringify(SYNTHETIC_MODELS_DEV), "2026-12-22\n"),
  );
  assert.throws(() =>
    buildSnapshotFromModelsDevApi(JSON.stringify(SYNTHETIC_MODELS_DEV), "2026-12-22\u0085"),
  );
});

test("仓库内置快照 crates/moss-ai-protocol/data/model_catalog_snapshot.json 满足体积、排序与核心模型契约", () => {
  const raw = readFileSync(DEFAULT_OUTPUT_PATH, "utf8");
  const bytes = Buffer.byteLength(raw, "utf8");
  assert.ok(bytes >= 40_000 && bytes <= 260_000, `内置快照体积异常：${bytes} bytes`);
  assert.ok(!raw.includes("supported_endpoints"), "快照绝不能包含端点字段");
  assert.ok(!raw.includes("api.deepseek.com"), "快照绝不能包含供应商 API 域名");

  const snap = JSON.parse(raw);
  assert.equal(snap.source, "models.dev");
  assert.match(snap.generated_at, /^\d{4}-\d{2}-\d{2}$/);
  const keys = Object.keys(snap.models);
  assert.ok(keys.length >= 200, `模型数过少：${keys.length}`);
  const sorted = [...keys].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  assert.deepEqual(keys, sorted, "内置快照键必须确定性排序");

  // 百炼 / Kimi 识图回归与主力国产模型存在性验证
  assert.ok(snap.models["qwen3.5-plus"]?.c.includes("vision"));
  assert.ok(snap.models["qwen3.5-flash"]?.c.includes("vision"));
  assert.ok(snap.models["qwen3-vl-plus"]?.c.includes("vision"));
  assert.ok(snap.models["kimi-k2.5"]?.c.includes("vision"));
  assert.ok(snap.models["kimi-k2.6"]?.c.includes("vision"));
  assert.ok(snap.models["kimi-k3"]?.c.includes("vision"));
  assert.ok(snap.models["glm-5"]?.c.includes("chat"));
  assert.ok(snap.models["minimax-m4"]?.c.includes("vision"));
  assert.ok(snap.models["deepseek-v4-pro"]?.c.includes("reasoning"));
  assert.ok(snap.models["gpt-4o"]?.c.includes("vision"));
});

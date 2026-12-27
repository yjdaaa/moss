import { test } from "node:test";
import assert from "node:assert/strict";
import { batchTargets, chainSamples, measureModel, saveTests, summarizeTests, testHistory, testsCsv } from "../src/shared/ai/modelTestHistory.js";
import { builtinSectionSourceView } from "../src/voiceState/modelSources.js";

const sample = { mode: "single", slot: "voice_jev", provider: "TypeSafe", providerId: "p", model: "jev-latest", ok: true, ms: 15 };
const binding = { provider_id: "p", model_id: sample.model, provider_name: sample.provider };

test("统计按用途、账号、模型与测试方式拆分，失败只影响成功率", () => {
  const rows = Array.from({ length: 20 }, (_, i) => ({ ...sample, ms: i+1 }));
  rows.push({ ...sample, ok: false, ms: 999 });
  for (const patch of [{ mode: "chain" }, { mode: "batch" }, { providerId: "q" }, { slot: "laser_feedback" }, { model: "other" }]) rows.push({ ...sample, ...patch, ok: false });
  const result = summarizeTests(rows);
  assert.equal(result.length, 6);
  assert.equal(result[0].p95, null);
  const group = result.at(-1);
  assert.deepEqual([group.count, group.successes, group.median, group.p95], [21,20,10.5,19]);
});

test("整链失败时保留实际执行步骤，跳过项、识别文字和录音不进入明细", () => {
  const status = { registry_bindings: { voice_jev: binding } };
  const rows = chainSamples(status, { recognized_text: "private", steps: {
    vad: { ok: true, elapsed_ms: 12 }, asr: { ok: true, elapsed_ms: 500 },
    jev: { ok: false, elapsed_ms: 751, detail: "private" }, llm: { ok: true, skipped: true, elapsed_ms: 0 },
  } }, { vad: false, asr: true, asr_model: "local_asr" });
  assert.deepEqual(rows.map(r => [r.model, r.ok]), [["energy",true],["local_asr",true],["jev-latest",false]]);
  assert.ok(!JSON.stringify(rows).includes("private"));
});

test("批量仅测试已启用的绑定主模型，跳过账号检查、备用和未绑定项", () => {
  const ref = { ...binding, mode: "registry_ref", fallback: { provider_id: "q" } };
  const targets = batchTargets({ registry_revision: 8, slots: { voice_jev: ref, voice_asr: { mode: "unbound" }, voice_tts: { ...ref, provider_id: "q" }, draw_image: ref },
    providers: [{ id: "p", enabled: true },{ id: "q", enabled: false }] });
  assert.deepEqual(targets.map(t => t.payload), [{ provider_id: "p", model_id: "jev-latest", expected_registry_revision: 8 }]);
});

test("本机克隆与备用合成不计入云端绑定", () => {
  const status = { local: { managed_clone_engine: "indextts", settings: { tts: false } }, registry_bindings: { voice_tts: binding } };
  for (const fallback of [false, true]) {
    const [row] = chainSamples(status, { steps: { tts: { ok: true, elapsed_ms: 9, fallback } } });
    assert.equal(row.providerId, "local");
    assert.equal(row.model, fallback ? "备用合成" : "indextts");
  }
});

test("Colab 接管合成时正常样本归入 Colab，备用合成归入本机", () => {
  const status = {
    local: {
      settings: { tts: false },
      colab: {
        enabled: true,
        active: true,
        url: "https://demo-t4.trycloudflare.com/v1",
        llm_model: "qwen3-vl-8b",
        tts_model: "qwen3-tts",
        tts_voice: "moss",
        key_configured: true,
      },
    },
    registry_bindings: { voice_tts: binding },
  };
  assert.equal(builtinSectionSourceView("tts", status).source, "colab");
  const [normal] = chainSamples(status, { steps: { tts: { ok: true, elapsed_ms: 9, fallback: false } } });
  assert.deepEqual([normal.providerId, normal.provider, normal.model], ["Colab", "Colab", "qwen3-tts"]);
  const [fallback] = chainSamples(status, { steps: { tts: { ok: true, elapsed_ms: 9, fallback: true } } });
  assert.deepEqual([fallback.providerId, fallback.provider, fallback.model], ["local", "本机", "备用合成"]);
});

test("CSV 转义引号、逗号、换行与公式前缀", () => {
  const csv = testsCsv([{ ...sample, at: "2026-12-24", model: ' =cmd,"a"\nb' }]);
  assert.ok(csv.includes(`"' =cmd,""a"" b"`));
  assert.equal(csv.split("\n").length, 2);
});

test("单测保留后端耗时，取消不入库，只保存最近 2000 条白名单字段", async (t) => {
  let raw = null;
  const prev = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: { getItem: () => raw, setItem: (_, value) => { raw = value; } } });
  t.after(() => {
    if (prev) Object.defineProperty(globalThis, "localStorage", prev);
    else delete globalThis.localStorage;
  });
  t.mock.method(globalThis, "fetch", async () => ({ ok: true, status: 200, json: async () => ({ success: true, result: { elapsed_ms: 247, audio_data_url: "private" } }) }));
  saveTests(Array.from({length: 2001}, (_,i) => ({ ...sample, ms: i, secret: "private" })));
  const controller = new AbortController();
  const invoke = () => measureModel("voice_jev", binding, { name: "demo" }, "single", controller.signal);
  await invoke();
  controller.abort();
  await invoke();
  const { rows } = testHistory();
  assert.deepEqual([rows.length, rows[0].ms, rows.at(-1).ms], [2000,2,247]);
  assert.ok(!raw.includes("private"));
  raw = "bad-json";
  saveTests([sample]);
  assert.ok(testHistory().error);
  assert.equal(raw, "bad-json");
});

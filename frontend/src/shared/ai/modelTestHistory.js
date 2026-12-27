import { AI_SLOT_DEFS, bindingScopeStale, slotDisplayName, testAiSlotModel } from "./aiProviders.js";
import { MIX_SECTIONS, builtinSectionSourceView, managedCloneActive } from "../../voiceState/modelSources.js";

const KEY = "moss_model_tests_v1";
const LIMIT = 2000;
const modes = { single: "单项", batch: "批量", chain: "整链", account: "账号检查" };
const listeners = new Set();
let saveError = "";

export function subscribeTests(listener) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function readRows(storage) {
  const rows = JSON.parse(storage.getItem(KEY) ?? "[]");
  if (!Array.isArray(rows) || !rows.every(r => r && typeof r.ok === "boolean"
    && Object.hasOwn(modes, r.mode) && Number.isFinite(r.ms) && r.ms >= 0
    && [r.at, r.slot, r.model, r.provider, r.providerId].every(s => typeof s === "string"))) {
    throw new Error("测试记录格式异常");
  }
  return rows.slice(-LIMIT);
}

export function testHistory() {
  if (typeof window === "undefined" && !globalThis.localStorage) return { rows: [], error: "" };
  try {
    return { rows: readRows(globalThis.localStorage), error: saveError };
  } catch {
    return { rows: [], error: "无法读取本机测试记录，请检查浏览器存储。" };
  }
}

export function saveTests(samples) {
  if (!samples.length) return;
  try {
    const storage = globalThis.localStorage;
    const rows = readRows(storage);
    const at = new Date().toISOString();
    for (const { mode, slot, providerId, provider, model, ok, ms } of samples) {
      rows.push({ at, mode, slot, providerId, provider, model, ok, ms: Math.round(ms) });
    }
    storage.setItem(KEY, JSON.stringify(rows.slice(-LIMIT)));
    saveError = "";
  } catch {
    saveError = "本次记录未保存，请检查本机存储空间或历史数据格式。";
  }
  for (const listener of listeners) listener();
}

export async function measureModel(slot, payload, provider, mode, signal) {
  const start = performance.now();
  let response;
  try {
    response = await testAiSlotModel(slot, payload, { signal });
    return response;
  } finally {
    if (!signal.aborted && response?.status !== 409) {
      const result = response?.data?.result;
      saveTests([{
        mode: slot === "draw_image" ? "account" : mode, slot,
        providerId: payload.provider_id, provider: provider.name || payload.provider_id, model: payload.model_id,
        ok: Boolean(response?.ok && response.data?.success),
        ms: Number.isFinite(result?.elapsed_ms) ? result.elapsed_ms : performance.now() - start,
      }]);
    }
  }
}

// 只测用户已绑定的主模型。生图槽的免费账号检查不能作为推理样本。
export function batchTargets(snapshot) {
  const targets = [];
  for (const { id: slot } of AI_SLOT_DEFS) {
    const binding = snapshot?.slots?.[slot];
    if (slot === "draw_image" || binding?.mode !== "registry_ref") continue;
    const provider = snapshot.providers.find(p => p.id === binding.provider_id);
    if (!provider?.enabled || !binding.model_id || bindingScopeStale(binding, provider)) continue;
    const payload = { provider_id: provider.id, model_id: binding.model_id, expected_registry_revision: snapshot.registry_revision };
    if (slot === "voice_tts" && binding.extras) {
      const { voice, speed, prompt_text } = binding.extras;
      payload.extras = { voice, speed, prompt_text };
    }
    targets.push({ slot, provider, payload });
  }
  return targets;
}

export function chainSamples(status, result, override = {}) {
  const samples = [];
  for (const { key } of MIX_SECTIONS) {
    const step = result?.steps?.[key];
    if (!step || step.skipped || !Number.isFinite(step.elapsed_ms) || typeof step.ok !== "boolean") continue;
    const slot = "voice_" + key;
    const binding = status.registry_bindings?.[slot];
    const view = builtinSectionSourceView(key, status);
    let model = binding?.model_id;
    let providerId = binding?.provider_id;
    let provider = binding?.provider_name || providerId;
    const local = override[key] ?? (view.source === "managed_index" || (view.localOn && (view.localReady || key === "jev")));
    if (local || key === "vad") {
      model = local ? override[key + "_model"] || view.selectedLocalModel?.id : "energy";
      providerId = "local";
      provider = "本机";
    }
    if (view.source === "managed_index" && !override.tts) model = managedCloneActive(status)?.engine;
    if (view.source === "colab" && !override[key]) {
      providerId = provider = "Colab";
      model = view.cloudModel;
    }
    if (key === "tts" && step.fallback) {
      providerId = "local";
      provider = "本机";
      model = "备用合成";
    }
    if (!model || !providerId) continue;
    samples.push({ mode: "chain", slot, providerId, provider, model, ok: step.ok, ms: step.elapsed_ms });
  }
  return samples;
}

export function summarizeTests(rows) {
  const groups = new Map();
  for (const row of rows) {
    const id = JSON.stringify([row.slot, row.providerId, row.model, row.mode]);
    if (!groups.has(id)) groups.set(id, { id, count: 0, times: [] });
    const group = groups.get(id);
    group.last = row;
    group.count++;
    if (row.ok) group.times.push(row.ms);
  }
  return [...groups.values()].reverse().map(({ id, count, times, last }) => {
    times.sort((a,b) => a - b);
    const n = times.length;
    const median = n ? (times[Math.floor((n-1)/2)] + times[Math.floor(n/2)]) / 2 : null;
    return { id, count, last, successes: n, median, p95: n ? times[Math.ceil(0.95*n)-1] : null };
  });
}

export function testLabels(row) {
  return [row.slot === "voice_vad" ? "拾音判停" : slotDisplayName(row.slot), row.provider, row.model, modes[row.mode]];
}

export function testsCsv(rows) {
  function cell(value) {
    const text = String(value).replace(/[\r\n\t]/g, " ");
    const prefix = /^\s*[=+@\-＝＋＠－]/u.test(text) ? "'" : "";
    return '"' + prefix + text.replaceAll('"', '""') + '"';
  }
  return "\uFEFF时间(UTC),用途,供应商,模型,测试方式,供应商ID,结果,耗时(ms)\r\n"
    + rows.map(r => [r.at, ...testLabels(r), r.providerId, r.ok ? "成功" : "失败", r.ms].map(cell).join(",")).join("\r\n");
}

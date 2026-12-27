import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { applyAiRegistryMutationResult, getAiRegistryState, refreshAiRegistry, resetAiRegistryStoreForTests } from "../src/shared/ai/aiRegistryStore.js";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
  resetAiRegistryStoreForTests();
});

test("绑定保存回执按槽位更新缓存：随后的整份刷新失败也不丢", async () => {
  resetAiRegistryStoreForTests();
  globalThis.fetch = async () => new Response(JSON.stringify({ success: false, result: "读取失败" }), { status: 503 });
  // 后端 PUT /api/ai/slots/{slot} 的 data 就是绑定本身，不带槽位名
  const binding = { mode: "registry_ref", provider_id: "p1", model_id: "m1", extras: {} };
  const refreshed = await applyAiRegistryMutationResult(
    { ok: true, data: { success: true, result: { registry_revision: 9, data: binding } } },
    { slot: "voice_asr" },
  );
  assert.equal(refreshed, null, "刷新失败");
  assert.equal(getAiRegistryState().snapshot.registry_revision, 9);
  assert.deepEqual(getAiRegistryState().snapshot.slots.voice_asr, binding);
});

const ledger = (revision, slots = {}) => ({ registry_revision: revision, initialized: true, lifecycle: "registry_active", providers: [], slots });
const receipt = (revision, model) => ({
  ok: true,
  data: { success: true, result: { registry_revision: revision, data: { mode: "registry_ref", provider_id: "p1", model_id: model, extras: {} } } },
});
/** 每次读取都停住，由测试决定先后与内容；返回已发出的读取。 */
function holdReads() {
  const reads = [];
  globalThis.fetch = () => new Promise((resolve) => {
    reads.push((snapshot) => resolve(new Response(JSON.stringify({ success: true, result: snapshot }), { status: 200 })));
  });
  return reads;
}
const tick = () => new Promise((resolve) => { setTimeout(resolve, 0); });
const current = () => getAiRegistryState().snapshot;

test("写入前发出的读取晚到，不能把快照退回旧版本；写入后要重新读一次", async () => {
  resetAiRegistryStoreForTests();
  const reads = holdReads();
  const early = refreshAiRegistry({ includeCatalog: false });
  await tick();
  const synced = applyAiRegistryMutationResult(receipt(9, "new"), { slot: "voice_asr" });
  await tick();
  assert.equal(reads.length, 2, "不能拿写入前的读取当核对结果");
  reads[0](ledger(8, { voice_asr: { mode: "registry_ref", provider_id: "p1", model_id: "old" } }));
  await early;
  assert.equal(current().registry_revision, 9);
  assert.equal(current().slots.voice_asr.model_id, "new");
  assert.equal(getAiRegistryState().loading, false, "作废的读取不能让页面一直显示加载中");
  reads[1](ledger(9, { voice_asr: { mode: "registry_ref", provider_id: "p1", model_id: "new" } }));
  assert.equal((await synced).registry_revision, 9);
});

test("两次写入的回执后发先到：旧回执不覆盖新快照", async () => {
  resetAiRegistryStoreForTests();
  holdReads();
  applyAiRegistryMutationResult(receipt(10, "second"), { slot: "voice_asr" });
  applyAiRegistryMutationResult(receipt(9, "first"), { slot: "voice_asr" });
  await tick();
  assert.equal(current().registry_revision, 10);
  assert.equal(current().slots.voice_asr.model_id, "second");
});

test("读到更低的版本要再问一次：乱序的旧响应丢掉，数据库重建过就照实接受", async () => {
  for (const [name, answer] of [["乱序", 9], ["重建", 1]]) {
    resetAiRegistryStoreForTests();
    const reads = holdReads();
    applyAiRegistryMutationResult(receipt(9, "m"), { slot: "voice_asr", sync: false });
    const refreshed = refreshAiRegistry({ silent: true, includeCatalog: false });
    await tick();
    reads[0](ledger(name === "乱序" ? 8 : 1));
    await tick();
    assert.equal(reads.length, 2, `${name}：要再读一次确认`);
    reads[1](ledger(answer));
    await refreshed;
    assert.equal(current().registry_revision, answer, name);
  }
});

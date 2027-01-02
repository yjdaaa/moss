import assert from "node:assert/strict";
import { bind } from "./_ai-registry-fixture.mjs";

export const cfgOf = (page, slot, root = "") => page.locator(`${root} [data-slot-configurator="${slot}"]`);
export const checked = (cfg, key) => cfg.locator(`[data-use-source="${key}"]`).getAttribute("aria-checked");
export const settle = (page) => page.waitForTimeout(250);
export const providerOf = (state, id) => state.registry.providers.find((p) => p.id === id);
export const cloudSwitchSave = (state, section, providerId, modelId) => ({
  [section]: false,
  expected_slot_bindings: {
    [`voice_${section}`]: {
      provider_id: providerId,
      model_id: modelId,
      expected_binding_scope: state.registry.slots[`voice_${section}`].expected_binding_scope,
    },
  },
});
export const waitUntil = async (page, predicate, timeoutMs = 2000) => {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await page.waitForTimeout(20);
  }
  assert.equal(predicate(), true);
};
/** 等页面账本读到这个槽位的绑定。waitForFunction 不等异步条件的结果，所以在这里反复读。 */
export const waitShownScope = async (page, slot) => {
  const shown = () => page.evaluate(async (name) => {
    const { getAiRegistryState } = await import("/src/shared/ai/aiRegistryStore.js");
    const saved = getAiRegistryState().snapshot?.slots?.[name];
    return Boolean(saved?.provider_id && saved?.model_id && saved?.expected_binding_scope);
  }, slot);
  const deadline = Date.now() + 5_000;
  while (!(await shown())) {
    assert.ok(Date.now() < deadline, `5 秒内页面账本没有读到 ${slot} 的绑定`);
    await page.waitForTimeout(20);
  }
};
export const useCloudVision = (state) => { state.registry.slots.voice_vision = bind(state.registry, "p_custom", "fake-vision"); };

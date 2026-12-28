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
export const useCloudVision = (state) => { state.registry.slots.voice_vision = bind(state.registry, "p_custom", "fake-vision"); };

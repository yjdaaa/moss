import test from "node:test";
import assert from "node:assert/strict";
import { feedbackSourceLabel } from "../src/shared/engrave/feedbackView.js";

test("加工反馈来源：区分 OpenRouter Jev、TypeSafe Jev、本机 Jev 与本地规则", () => {
  assert.equal(feedbackSourceLabel({ source: "openrouter" }), "OpenRouter Jev");
  assert.equal(feedbackSourceLabel({ source: "registry_openrouter" }), "OpenRouter Jev");
  assert.equal(feedbackSourceLabel({ source: "openrouter_fallback" }), "OpenRouter Jev");
  assert.equal(feedbackSourceLabel({ source: "openrouter_llm_reuse" }), "OpenRouter Jev");
  assert.equal(feedbackSourceLabel({ source: "typesafe" }), "TypeSafe Jev");
  assert.equal(feedbackSourceLabel({ source: "registry_typesafe" }), "TypeSafe Jev");
  assert.equal(feedbackSourceLabel({ source: "typesafe_fallback" }), "TypeSafe Jev");
  assert.equal(feedbackSourceLabel({ source: "local_jev", decision: { model: "onejev_1_6_4b" } }), "本机 Jev · onejev_1_6_4b");
  assert.equal(feedbackSourceLabel({ source: "registry_local_gateway", decision: { model: "jev-latest" } }), "本机 Jev · jev-latest");
  assert.equal(feedbackSourceLabel({ source: "local_jev" }), "本机 Jev");
  assert.equal(feedbackSourceLabel({ source: "local_rules" }), "本地规则");
  assert.equal(feedbackSourceLabel(null), "本地规则");
});

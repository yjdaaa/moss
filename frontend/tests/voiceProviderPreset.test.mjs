import assert from "node:assert/strict";
import test from "node:test";

import {
  EXPERIENCE_KEYS,
  VOICE_SCHEME_CARDS,
  localGroupPatch,
  localSettingsForm,
  schemeCardView,
} from "../src/shared/voice/voiceState.js";

test("推荐方案按实际搭配列出缺项、下载进度、失败原因与可用状态", () => {
  const rec = VOICE_SCHEME_CARDS.find((scheme) => scheme.id === "moss_recommended");
  const ids = [rec.vad, rec.kws, rec.asr, rec.tts];
  const view = (models) => schemeCardView(rec, { local: { models, settings: {} } });
  assert.equal(view([]).primaryButton.disabled, true, "清单没读到时不能套用");
  const models = ids.map((id) => ({ id, label: id, size: 100, installed: false }));
  assert.deepEqual(view(models).missingModels.map((m) => m.id), ids);
  models[1].progress = { state: "downloading", done: 50, total: 100 };
  assert.match(view(models).primaryButton.label, /下载中 \d+%/);
  assert.deepEqual(view(models).missingModels.filter((m) => !m.downloading).map((m) => m.id), [rec.vad, rec.asr, rec.tts]);
  models[1].progress = { state: "failed", message: "网络断了" };
  assert.equal(view(models).errorText, "网络断了");
  assert.deepEqual(view(models.map((m) => ({ ...m, installed: true }))).missingModels, []);
});

test("对话体验保存不带 Jev 粗筛开关（只在“模型”标签切换）", () => {
  const saved = localSettingsForm({});
  const patch = localGroupPatch(saved, { ...saved, jev_filter_enabled: true, barge_in_mode: "off" }, EXPERIENCE_KEYS);
  assert.deepEqual(patch, { barge_in_mode: "off" });
});

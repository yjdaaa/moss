import assert from "node:assert/strict";
import test from "node:test";

import {
  EXPERIENCE_KEYS,
  RECOMMENDED_LOCAL_MODELS,
  localGroupPatch,
  localSettingsForm,
  recommendedInstallView,
} from "../src/shared/voice/voiceState.js";

test("n213 ④⑤ 推荐方案安装状态：缺哪几个、下载中、已装好", () => {
  const rec = RECOMMENDED_LOCAL_MODELS;
  const model = (id, extra = {}) => ({ id, label: `L-${id}`, size: 100, installed: false, kind: "x", ...extra });
  assert.equal(recommendedInstallView([]).ready, false, "清单没读到时不报已装好");
  const none = recommendedInstallView([model(rec.vad), model(rec.asr), model(rec.tts)]);
  assert.equal(none.installed, false);
  assert.deepEqual(none.missing.map((item) => item.id), [rec.vad, rec.asr, rec.tts]);
  assert.deepEqual(none.toStart.map((item) => item.id), [rec.vad, rec.asr, rec.tts]);
  assert.match(none.text, /推荐方案还缺 3 个模型/);
  assert.equal(none.buttonLabel, "一键安装推荐方案");
  const all = recommendedInstallView([model(rec.vad, { installed: true }), model(rec.asr, { installed: true }), model(rec.tts, { installed: true })]);
  assert.equal(all.installed, true);
  assert.equal(all.text, "推荐方案已装好");
  assert.equal(all.buttonLabel, "");
  const downloading = recommendedInstallView([
    model(rec.vad, { installed: true }),
    model(rec.asr, { progress: { state: "downloading", done: 50, total: 100 } }),
    model(rec.tts),
  ]);
  assert.equal(downloading.downloading, true);
  assert.deepEqual(downloading.toStart.map((item) => item.id), [rec.tts], "只给还没在下载的模型发下载");
  assert.match(downloading.text, /推荐方案下载中 \d+%/);
  const failed = recommendedInstallView([
    model(rec.vad, { installed: true }),
    model(rec.asr, { progress: { state: "failed", message: "网络断了" } }),
    model(rec.tts, { installed: true }),
  ]);
  assert.equal(failed.failedText, "网络断了");
});

test("对话体验保存不带 Jev 粗筛开关（只在“模型”标签切换）", () => {
  const saved = localSettingsForm({});
  const patch = localGroupPatch(saved, { ...saved, jev_filter_enabled: true, barge_in_mode: "off" }, EXPERIENCE_KEYS);
  assert.deepEqual(patch, { barge_in_mode: "off" });
});

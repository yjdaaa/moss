import assert from "node:assert/strict";
import test from "node:test";

import {
  CLOUD_VENDOR_PRESETS,
  EXPERIENCE_KEYS,
  JEV_DETAIL_KEYS,
  RECOMMENDED_LOCAL_MODELS,
  emptyForm,
  localGroupPatch,
  localSettingsForm,
  matchVendorPreset,
  presetDivergence,
  presetNeedsAddress,
  providerCardView,
  recommendedInstallView,
  switchKind,
} from "../src/voiceState.js";

const preset = (section, id) => CLOUD_VENDOR_PRESETS[section].find((item) => item.id === id);
const formFor = (section, id, extra = {}) => ({
  ...emptyForm(section),
  url: preset(section, id).url,
  model: preset(section, id).model,
  name: preset(section, id).name,
  ...extra,
});

test("n213 ⑤ 选了常用厂商预设：与预设一致时首屏只有密钥，高级不自动展开", () => {
  const form = formFor("llm", "deepseek");
  const view = providerCardView("llm", form, "deepseek");
  assert.equal(view.preset.id, "deepseek");
  assert.deepEqual(view.diverged, []);
  assert.equal(view.showUrl, false, "地址收进高级");
  assert.equal(view.showModel, false, "预设带默认模型时模型收进高级");
  assert.equal(view.advancedForced, false);
  // 已保存的供应商没有“刚点的预设”，按内容对号也要得到同样结果
  const matched = providerCardView("llm", form, "");
  assert.equal(matched.preset.id, "deepseek");
  assert.equal(matched.advancedForced, false);
});

test("n213 ⑤ 偏离预设默认（地址、模型、接口类型、备注名、语速）时高级自动展开", () => {
  const base = formFor("llm", "deepseek");
  assert.deepEqual(presetDivergence("llm", { ...base, url: "https://proxy.example.test/v1" }, preset("llm", "deepseek")), ["url"]);
  assert.deepEqual(presetDivergence("llm", { ...base, model: "deepseek-reasoner" }, preset("llm", "deepseek")), ["model"]);
  assert.deepEqual(presetDivergence("llm", { ...base, name: "主力" }, preset("llm", "deepseek")), ["name"]);
  assert.deepEqual(presetDivergence("llm", { ...base, name: "" }, preset("llm", "deepseek")), [], "备注名留空不算偏离");
  assert.equal(providerCardView("llm", { ...base, model: "deepseek-reasoner" }, "deepseek").advancedForced, true);
  const tts = formFor("tts", "openai-tts", { voice: "alloy", speed: "1" });
  assert.deepEqual(presetDivergence("tts", tts, preset("tts", "openai-tts")), []);
  assert.deepEqual(presetDivergence("tts", { ...tts, speed: "1.25" }, preset("tts", "openai-tts")), ["speed"]);
  assert.deepEqual(presetDivergence("tts", { ...tts, voice: "nova" }, preset("tts", "openai-tts")), [], "音色是用户关心的选择，不算偏离");
  const dashscope = switchKind("tts", emptyForm("tts"), "dashscope");
  assert.deepEqual(presetDivergence("tts", { ...dashscope, name: "" }, preset("tts", "dashscope-tts")), [], "千问预设的默认值与切到千问接口后的默认一致");
});

test("n213 ⑤ 没选预设或选「自定义」：高级自动展开，地址与模型留在首屏", () => {
  const blank = emptyForm("llm");
  const view = providerCardView("llm", blank, "");
  assert.equal(view.preset, null);
  assert.equal(view.advancedForced, true);
  assert.equal(view.showUrl, true);
  assert.equal(view.showModel, true);
  const custom = providerCardView("llm", { ...blank, url: "https://x.example.test/v1" }, "custom");
  assert.equal(custom.preset, null, "刚点「自定义」按没有预设处理，即使地址碰巧与某个预设相同");
  assert.equal(custom.advancedForced, true);
  assert.equal(matchVendorPreset("llm", { ...blank, url: "https://nowhere.example.test/v1" }), null);
});

test("n213 ⑤ 自建服务与没有默认模型的预设把必须自己填的项留在首屏", () => {
  assert.equal(presetNeedsAddress(preset("tts", "gpt-sovits-tts")), true);
  assert.equal(presetNeedsAddress(preset("tts", "indextts-tts")), true);
  assert.equal(presetNeedsAddress(preset("llm", "ollama")), true);
  assert.equal(presetNeedsAddress(preset("llm", "deepseek")), false);
  const sovits = switchKind("tts", emptyForm("tts"), "gpt_sovits");
  const gpt = { ...sovits, url: "http://192.168.1.50:9880", model: "gpt-sovits", voice: "v", prompt_text: preset("tts", "gpt-sovits-tts").prompt_text };
  const view = providerCardView("tts", gpt, "gpt-sovits-tts");
  assert.equal(view.showUrl, true, "自建服务地址要自己填");
  assert.equal(view.diverged.includes("url"), false, "换成局域网地址不算偏离，它本来就要自己填");
  assert.equal(matchVendorPreset("tts", gpt).id, "gpt-sovits-tts");
  assert.equal(matchVendorPreset("tts", { ...gpt, model: "indextts" }).id, "indextts-tts", "自建克隆按引擎对号");
  const ollama = { ...emptyForm("llm"), url: "http://127.0.0.1:11434/v1", model: "" };
  assert.equal(providerCardView("llm", ollama, "ollama").showModel, true, "Ollama 预设没有默认模型，要自己填");
  const edge = providerCardView("tts", { ...emptyForm("tts"), kind: "edge", model: preset("tts", "edge-tts").model, voice: preset("tts", "edge-tts").voice }, "edge-tts");
  assert.equal(edge.preset.id, "edge-tts");
  assert.equal(edge.advancedForced, false, "微软 Edge 免密钥，与默认一致时高级不展开");
});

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

test("n213 ④ Jev 细项不再随对话体验保存（并入 Jev 组、勾选即生效）", () => {
  assert.deepEqual(JEV_DETAIL_KEYS, ["jev_unfinished_hold", "jev_fast_route", "jev_tool_prune", "jev_memory_filter"]);
  for (const key of JEV_DETAIL_KEYS) assert.equal(EXPERIENCE_KEYS.includes(key), false, `${key} 不属于对话体验组`);
  assert.equal(EXPERIENCE_KEYS.includes("read_only_shortcuts"), true, "快捷查询仍在对话体验");
  const saved = localSettingsForm({});
  const patch = localGroupPatch(saved, { ...saved, jev_tool_prune: false, barge_in_mode: "off" }, EXPERIENCE_KEYS);
  assert.deepEqual(patch, { barge_in_mode: "off" }, "对话体验保存不带 Jev 细项");
});

test("高级折叠：表单自己的输入校验出错时也自动展开，空白表单不弹开", async () => {
  const { providerAdvancedAutoOpen, sectionInputError, isSectionBlank } = await import("../src/voiceState.js");
  const view = { advancedForced: false };
  assert.equal(providerAdvancedAutoOpen(view), false);
  assert.equal(providerAdvancedAutoOpen(view, { testFailed: true }), true);
  assert.equal(providerAdvancedAutoOpen(view, { hints: true }), true);
  assert.equal(providerAdvancedAutoOpen({ advancedForced: true }), true);
  assert.equal(providerAdvancedAutoOpen(view, { inputError: "请选择系统音色" }), true);
  // 千问 / 百炼语音合成没有系统音色：补救在“高级”里，错误必须带出高级
  const form = { ...emptyForm("tts"), kind: "dashscope", api_key: "sk-abc", voice: "" };
  const inputError = sectionInputError("tts", form);
  assert.match(inputError, /请选择系统音色/);
  assert.equal(isSectionBlank(form), false);
  assert.equal(providerAdvancedAutoOpen(view, { inputError }), true);
});

test("n218 常用厂商预设胶囊高亮 activeVendorPresetId：覆盖自定义空地址、手改地址切走、同厂商换模型与 Jev 双预设", async () => {
  const { activeVendorPresetId, DEFAULT_JEV_DECISIONS_URL } = await import("../src/voiceState.js");
  const blank = emptyForm("llm");
  assert.equal(activeVendorPresetId("llm", blank, ""), "", "空白表单不高亮任何预设");
  assert.equal(activeVendorPresetId("llm", blank, "custom"), "custom", "刚点「自定义」即使地址尚空也高亮自定义");
  assert.equal(
    activeVendorPresetId("llm", { ...blank, url: "https://my-proxy.example.test/v1" }, ""),
    "custom",
    "已保存的自定义地址打开时自动高亮自定义",
  );
  assert.equal(
    activeVendorPresetId("llm", { ...blank, url: "https://my-proxy.example.test/v1" }, "deepseek"),
    "custom",
    "点选厂商后手改地址偏离该厂商，自动回退高亮自定义",
  );
  assert.equal(
    activeVendorPresetId("llm", { ...blank, url: "http://192.168.1.50:11434/v1" }, "ollama"),
    "ollama",
    "自建服务预设改为局域网地址仍保持该预设高亮",
  );
  assert.equal(
    activeVendorPresetId("vision", { url: "https://dashscope.aliyuncs.com/compatible-mode/v1/", model: "qwen-vl-max" }, ""),
    "bailian-vl",
    "视觉同厂商换其他模型或带尾斜杠仍高亮百炼预设",
  );
  assert.equal(activeVendorPresetId("vision", { url: "", model: "" }, "custom"), "custom", "视觉点「自定义」空地址高亮");
  assert.equal(
    activeVendorPresetId("jev", { url: DEFAULT_JEV_DECISIONS_URL, model: "typesafe/jev-1.14" }, ""),
    "openrouter-114",
  );
  assert.equal(
    activeVendorPresetId("jev", { url: DEFAULT_JEV_DECISIONS_URL, model: "typesafe/jev-1.13" }, ""),
    "openrouter-113",
  );
  const tsPreset = preset("jev", "typesafe-latest");
  assert.deepEqual(tsPreset, {
    id: "typesafe-latest",
    label: "TypeSafe 官方直连 · jev-latest",
    name: "TypeSafe Jev",
    url: "https://api.typesafe.ai/v1/systemone",
    model: "jev-latest",
  });
  assert.equal(
    activeVendorPresetId("jev", { url: "https://api.typesafe.ai/v1/systemone", model: "jev-latest" }, ""),
    "typesafe-latest",
  );
  assert.equal(
    providerCardView("jev", { url: "https://api.typesafe.ai/v1/systemone", model: "jev-latest", name: "TypeSafe Jev" }, "typesafe-latest").advancedForced,
    false,
    "选了 TypeSafe 官方直连预设且未偏离默认时高级默认收起",
  );
  assert.equal(activeVendorPresetId("jev", { url: "", model: "typesafe/jev-1.14" }, "custom"), "custom", "Jev 点「自定义中转」空地址高亮");
  assert.equal(
    activeVendorPresetId("jev", { url: "https://jev-b.example.test/v1/decisions", model: "typesafe/jev-1.14" }, ""),
    "custom",
    "Jev 已存自定义中转地址高亮自定义中转",
  );
});

test("点选固定地址厂商预设后在高级里改地址或接口类型：chosenPresetId 保留使地址框留在高级不跳位，胶囊高亮仍自动回退", async () => {
  const { activeVendorPresetId } = await import("../src/voiceState.js");
  const baseLlm = formFor("llm", "deepseek");
  // 清空或逐字改成自定义网关地址期间，chosenPresetId 保持 "deepseek"，showUrl 仍为 false（输入框不卸载重挂到首屏）
  const clearedView = providerCardView("llm", { ...baseLlm, url: "" }, "deepseek");
  assert.equal(clearedView.showUrl, false);
  assert.equal(clearedView.advancedForced, true);
  const editedLlm = { ...baseLlm, url: "https://gw.example.test/v1" };
  const editedView = providerCardView("llm", editedLlm, "deepseek");
  assert.equal(editedView.showUrl, false);
  assert.equal(editedView.showModel, false);
  assert.equal(editedView.advancedForced, true);
  assert.equal(activeVendorPresetId("llm", editedLlm, "deepseek"), "custom", "地址偏离后高亮回退为自定义");

  // 合成卡片点选豆包后在高级里切换接口类型：chosenPresetId 保留不让字段跳位，高亮跟随新接口类型
  const switchedDashscope = switchKind("tts", emptyForm("tts"), "dashscope");
  const ttsView = providerCardView("tts", switchedDashscope, "doubao-tts");
  assert.equal(ttsView.showUrl, false);
  assert.equal(ttsView.advancedForced, true);
  assert.equal(activeVendorPresetId("tts", switchedDashscope, "doubao-tts"), "dashscope-tts");
});

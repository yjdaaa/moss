import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import { inferDashscopeVoiceTargetModel, isDashscopeMultimodalTtsModel } from "../src/shared/voice/voiceState.js";

test("dashscope TTS：qwen3-tts* / qwen-tts* 识别为多模态系统音色模型并在界面提示固定语速与禁克隆", async () => {
  assert.equal(isDashscopeMultimodalTtsModel("qwen3-tts"), true);
  assert.equal(isDashscopeMultimodalTtsModel("qwen3-tts-flash"), true);
  assert.equal(isDashscopeMultimodalTtsModel("qwen-tts"), true);
  assert.equal(isDashscopeMultimodalTtsModel("qwen-tts-latest"), true);
  assert.equal(isDashscopeMultimodalTtsModel("qwen/qwen3-tts-flash"), true, "剥离 vendor/ 前缀后仍命中多模态 TTS");
  assert.equal(isDashscopeMultimodalTtsModel("alibaba/Qwen-TTS-Latest"), true, "大小写不敏感且剥离多层或厂商前缀");
  assert.equal(isDashscopeMultimodalTtsModel("qwen3-tts-flash-realtime"), false, "排除含 realtime 的纯 WebSocket 模型");
  assert.equal(isDashscopeMultimodalTtsModel("alibaba/qwen3-tts-vd-realtime"), false, "带前缀的 realtime 模型同样排除");
  assert.equal(isDashscopeMultimodalTtsModel("qwen3-tts_custom"), false, "仅匹配完整名或连字符 - 边界");
  assert.equal(isDashscopeMultimodalTtsModel("qwen-tts.v1"), false, "点号后缀不误判");
  assert.equal(isDashscopeMultimodalTtsModel("qwen-audio-3.1-tts-flash"), false);
  assert.equal(isDashscopeMultimodalTtsModel("cosyvoice-v3.5-flash"), false);

  assert.equal(inferDashscopeVoiceTargetModel("qwen-audio-3.1-tts-flash-moss-1234"), "qwen-audio-3.1-tts-flash");
  assert.equal(inferDashscopeVoiceTargetModel("COSYVOICE-V3.5-PLUS-demo"), "cosyvoice-v3.5-plus");
  assert.equal(inferDashscopeVoiceTargetModel("Cherry"), "");
  assert.equal(inferDashscopeVoiceTargetModel(""), "");

  const server = await getViteSsrServer();
  const { BuiltinModelGroup } = await server.ssrLoadModule("/src/features/voice/builtin/BuiltinModelGroup.jsx");
  const render = (protocol, model_id) => renderToStaticMarkup(React.createElement(BuiltinModelGroup, {
    section: "tts",
    builtin: { status: { registry_bindings: {
      voice_tts: { binding_mode: "registry_ref", protocol, model_id, provider_id: "a", enabled: true, has_key: true, valid: true },
    } } },
  }));
  const fixed = render("dashscope", "qwen3-tts-flash");
  assert.match(fixed, /仅支持系统音色/);
  assert.doesNotMatch(fixed, /type="file"/);
  const clone = render("dashscope", "qwen-audio-3.1-tts-flash");
  assert.match(clone, /上传录音复刻并绑定/);
  assert.match(clone, /读取复刻音色/);
  assert.doesNotMatch(clone, /type="password"/);
  assert.doesNotMatch(render("openai_compat", "qwen-audio-3.1-tts-flash"), /voice-dashscope-clone/);
});

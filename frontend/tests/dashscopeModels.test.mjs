import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  DASHSCOPE_MODEL_OPTIONS,
  canCloneDashscopeModel,
  classifyModelSections,
  dashscopeTtsSpeedNote,
  dashscopeTtsUrl,
  filterModelOptions,
  finalUrl,
  isDashscopeMultimodalTtsModel,
  isDashscopeTtsSpeedFixed,
  sectionFingerprint,
  ttsVoiceOptionsFor,
} from "../src/voiceState.js";

test("sections.js：排除 z-image / *-realtime / *-filetrans / fun-asr / paraformer，并在非 dashscope 下过滤百炼专属 TTS", () => {
  // 1) 生图 z-image、纯 WebSocket realtime、异步长音频 filetrans 均返回空分区（不污染 llm / asr / tts）
  for (const blocked of [
    "z-image-turbo",
    "z-image",
    "alibaba/z-image-turbo",
    "qwen3-asr-flash-realtime",
    "qwen3-asr-flash-realtime-2026-02-10",
    "qwen3-tts-flash-realtime",
    "qwen3-tts-vd-realtime",
    "qwen3-tts-vc-realtime",
    "fun-asr-realtime",
    "paraformer-realtime-v2",
    "qwen-omni-turbo-realtime",
    "qwen3-asr-flash-filetrans",
    "qwen-audio-3.1-asr-flash-filetrans",
    "paraformer-mtl-filetrans",
    // 百炼专有 ASR 不归入 OpenAI 兼容 /audio/transcriptions，也不误落入 llm
    "fun-asr-flash",
    "fun-asr-flash-2025-08-25",
    "fun-asr",
    "paraformer-v2",
    "paraformer-8k-v2",
  ]) {
    assert.deepEqual(classifyModelSections(blocked), [], `${blocked} 不应归入任何 OpenAI 兼容语音分区`);
  }

  // 正常多模态与兼容语音模型不受影响
  assert.deepEqual(classifyModelSections("qwen3.8-omni-flash"), ["llm", "asr", "tts"]);
  assert.deepEqual(classifyModelSections("FunAudioLLM/SenseVoiceSmall"), ["asr"]);
  assert.deepEqual(classifyModelSections("MOSS/CosyVoice2-0.5B"), ["tts"]);
  assert.deepEqual(classifyModelSections("qwen-audio-3.0-tts-plus"), ["tts"]);

  // 2) 非 dashscope（OpenAI 兼容）模式下，不把 qwen*-tts* / 百炼 cosyvoice* 推荐给 /audio/speech
  for (const nativeTts of [
    "qwen3-tts-flash",
    "qwen-tts",
    "qwen-tts-latest",
    "qwen-audio-3.1-tts-flash",
    "cosyvoice-v3.5-flash",
    "cosyvoice-v2",
  ]) {
    assert.deepEqual(
      classifyModelSections(nativeTts, { kind: "openai" }),
      [],
      `${nativeTts} 在 OpenAI 兼容模式下不得推荐给 /audio/speech`,
    );
  }
  assert.deepEqual(
    classifyModelSections("FunAudioLLM/CosyVoice2-0.5B", { kind: "openai", url: "https://api.siliconflow.cn/v1" }),
    ["tts"],
    "硅基流动等 OpenAI 兼容网关上的命名空间 CosyVoice 仍正常保留在 TTS",
  );
  assert.deepEqual(
    classifyModelSections("FunAudioLLM/CosyVoice2-0.5B", { kind: "openai", url: "https://dashscope.aliyuncs.com/compatible-mode/v1" }),
    [],
    "百炼域名下即使是带前缀的 cosyvoice 也不得推荐给 /audio/speech",
  );

  // 3) filterModelOptions：即使服务端 modelSections 返回音频模态，OpenAI 兼容模式仍拦截 realtime / fun-asr / 百炼专属 TTS
  const catalog = [
    "qwen3.8-flash",
    "z-image-turbo",
    "qwen3-asr-flash-realtime",
    "fun-asr-flash-2025-08-25",
    "paraformer-v2",
    "qwen3-tts-flash",
    "qwen3-tts-flash-realtime",
    "cosyvoice-v3.5-flash",
    "gpt-4o-mini-transcribe",
    "gpt-4o-mini-tts",
  ];
  const upstreamSections = {
    "qwen3-asr-flash-realtime": ["asr"],
    "fun-asr-flash-2025-08-25": ["asr"],
    "qwen3-tts-flash": ["tts"],
    "qwen3-tts-flash-realtime": ["tts"],
    "cosyvoice-v3.5-flash": ["tts"],
  };
  assert.deepEqual(
    filterModelOptions(catalog, "", false, { section: "llm", onlyMatched: true, modelSections: upstreamSections }).map((m) => m.id),
    ["qwen3.8-flash"],
  );
  assert.deepEqual(
    filterModelOptions(catalog, "", false, { section: "asr", onlyMatched: true, modelSections: upstreamSections }).map((m) => m.id),
    ["gpt-4o-mini-transcribe"],
  );
  assert.deepEqual(
    filterModelOptions(catalog, "", false, { section: "tts", onlyMatched: true, modelSections: upstreamSections }).map((m) => m.id),
    ["gpt-4o-mini-tts"],
  );
});

test("dashscope TTS：qwen3-tts* / qwen-tts* 地址预览切至 multimodal-generation/generation 并明确提示固定语速与禁克隆", async () => {
  assert.ok(DASHSCOPE_MODEL_OPTIONS.tts.some((m) => m.id === "qwen3-tts-flash"));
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

  assert.equal(
    dashscopeTtsUrl("https://dashscope.aliyuncs.com", "qwen3-tts-flash"),
    "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation",
  );
  assert.equal(
    dashscopeTtsUrl("https://dashscope.aliyuncs.com", "qwen/qwen3-tts-flash"),
    "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation",
  );
  assert.equal(
    dashscopeTtsUrl("https://dashscope.aliyuncs.com", "qwen3-tts-flash-realtime"),
    "https://dashscope.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer",
  );
  assert.equal(
    finalUrl("tts", "https://dashscope.aliyuncs.com/compatible-mode/v1", "dashscope", "qwen-tts-latest"),
    "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation",
  );
  assert.equal(
    finalUrl("tts", "https://relay.example/tenant-a/compatible-mode/v1", "dashscope", "qwen3-tts-flash"),
    "https://relay.example/tenant-a/api/v1/services/aigc/multimodal-generation/generation",
  );
  assert.equal(
    finalUrl("tts", "https://dashscope.aliyuncs.com", "dashscope", "qwen-audio-3.1-tts-flash"),
    "https://dashscope.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer",
  );
  assert.equal(
    finalUrl("tts", "https://dashscope.aliyuncs.com", "dashscope", "cosyvoice-v3.5-flash"),
    "https://dashscope.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer",
  );

  const qwen3Form = { kind: "dashscope", url: "https://dashscope.aliyuncs.com/api/v1", model: "qwen3-tts-flash", voice: "Cherry", speed: "1" };
  const audio31Form = { kind: "dashscope", url: "https://maas.qianwenaiapi.com/api/v1", model: "qwen-audio-3.1-tts-flash", voice: "longanhuan_v3.1", speed: "1" };
  assert.equal(isDashscopeTtsSpeedFixed(qwen3Form), true);
  assert.match(dashscopeTtsSpeedNote(qwen3Form), /仅支持系统音色.*语速.*不支持声音克隆/);
  assert.equal(canCloneDashscopeModel(qwen3Form), false);
  assert.equal(canCloneDashscopeModel({ ...qwen3Form, model: "qwen-tts-latest" }), false);
  assert.ok(ttsVoiceOptionsFor({ ...qwen3Form, model: "qwen-tts-latest" }).some((v) => v.id === "Cherry"));
  assert.equal(isDashscopeTtsSpeedFixed(audio31Form), false);
  assert.equal(dashscopeTtsSpeedNote(audio31Form), "");
  assert.notEqual(sectionFingerprint("tts", qwen3Form), sectionFingerprint("tts", { ...qwen3Form, model: "qwen-audio-3.1-tts-flash" }));

  // BuiltinModelGroup SSR：选 qwen3-tts-flash 时渲染 multimodal-generation 地址预览与固定语速提示、不渲染克隆按钮
  const server = await getViteSsrServer();
  const { BuiltinModelGroup } = await server.ssrLoadModule("/src/components/voice-builtin/BuiltinModelGroup.jsx");
  const html = renderToStaticMarkup(
    React.createElement(BuiltinModelGroup, {
      section: "tts",
      builtin: {
        busy: "",
        setStatus() {},
        status: {
          models: {
            tts: {
              configured: true,
              active_id: "default",
              profiles: [
                {
                  id: "default",
                  name: "百炼合成",
                  kind: "dashscope",
                  url: "https://dashscope.aliyuncs.com/api/v1",
                  model: "qwen3-tts-flash",
                  voice: "Cherry",
                  speed: 1,
                  key_set: true,
                },
              ],
            },
          },
          local: { settings: { tts: false } },
        },
      },
    }),
  );
  assert.match(html, /\/api\/v1\/services\/aigc\/multimodal-generation\/generation/);
  assert.match(html, /语速（当前模型固定语速）/);
  assert.match(html, /id="voice-builtin-model-speed-note-tts"[^>]*>仅支持系统音色，语速调节不生效，且不支持声音克隆/);
  assert.doesNotMatch(html, /id="voice-builtin-voice-clone-btn-tts"/);
});

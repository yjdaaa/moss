// AI 供应商只读目录客户端与纯离线匹配逻辑单测（第 5 批：前缀建议零联网保证、URL 精确源站与段边界匹配、槽位计算）。
import test from "node:test";
import assert from "node:assert/strict";
import {
  FALLBACK_AI_CATALOG,
  allowedProtocolsFromCatalog,
  analyzePastedProviderUrl,
  compatibleSlotsForVendor,
  fetchAiCatalog,
  matchVendorByUrl,
  peekAiCatalogCache,
  pickVendorDefaultBaseUrl,
  resetAiCatalogCache,
  slotAllowsFallbackFromCatalog,
  suggestVendorsByKeyPrefix,
  vendorsForSlot,
} from "../src/shared/ai/aiCatalog.js";

function buildFullServerCatalogFixture() {
  return {
    version: 1,
    wires: [
      "openai_chat",
      "openai_images",
      "gemini_generate",
      "dashscope_async_image",
      "openai_speech",
      "openai_transcribe",
      "dashscope_tts",
      "dashscope_asr",
      "doubao_asr_ws",
      "doubao_tts_ws",
      "edge_tts",
      "deepgram_asr_ws",
      "fish_tts",
      "local_engine",
      "decide_openrouter",
      "decide_systemone",
    ],
    vendors: [
      ...FALLBACK_AI_CATALOG.vendors,
      {
        id: "local_onejev",
        name: "本机 OneJev 1.6（内置决策引擎）",
        legacy_protocol: null,
        keys_url: null,
        auth_scheme: null,
        key_shape: "none",
        key_prefix_hints: [],
        discovery: "static_list",
        official_only: false,
        is_local: true,
        gateway_preset: null,
        regions: [
          {
            id: "loopback",
            label: "本机决策网关（127.0.0.1:18090）",
            endpoints: [{ wire: "decide_systemone", base_url: "http://127.0.0.1:18090/v1" }],
            extra_allowed_origins: [],
          },
        ],
        static_models: [{ id: "onejev_1_6_4b", label: "OneJev 1.6 4B", capabilities: [] }],
      },
      {
        id: "local_speech",
        name: "本机语音推理引擎",
        legacy_protocol: null,
        keys_url: null,
        auth_scheme: null,
        key_shape: "none",
        key_prefix_hints: [],
        discovery: "static_list",
        official_only: false,
        is_local: true,
        gateway_preset: null,
        regions: [],
        static_models: [
          { id: "sense_voice", label: "SenseVoice", capabilities: ["asr"] },
          { id: "kokoro", label: "Kokoro", capabilities: ["tts"] },
        ],
      },
    ],
    slots: FALLBACK_AI_CATALOG.slots,
  };
}

test("suggestVendorsByKeyPrefix 纯离线字节前缀匹配：零网络、零日志留痕、短输入与空白输入一律返空", () => {
  const catalog = buildFullServerCatalogFixture();
  const prevFetch = globalThis.fetch;
  const loggedItems = [];
  const origLog = console.log;
  const origWarn = console.warn;
  const origError = console.error;

  try {
    globalThis.fetch = () => {
      throw new Error("suggestVendorsByKeyPrefix 严禁发起任何网络请求");
    };
    console.log = (...args) => loggedItems.push(args.join(" "));
    console.warn = (...args) => loggedItems.push(args.join(" "));
    console.error = (...args) => loggedItems.push(args.join(" "));

    const ids = (rawKey) => suggestVendorsByKeyPrefix(catalog, rawKey).map((v) => v.id);

    // 空串、非字符串、短于 4 字节、含内部空格/换行/控制字符一律返回空数组
    for (const invalid of [
      "",
      "   ",
      null,
      undefined,
      "sk",
      "sk-",
      "AIz",
      "sk-or-v1 has-space",
      "sk-or-v1\nhas-newline",
      "sk-or-v1\thas-tab",
      "sk-or-v1\u0000null",
      "sk-or-v1\u007fdel",
      "unknown-prefix-token",
    ]) {
      assert.deepEqual(ids(invalid), [], `输入 ${String(invalid)} 应返回空数组`);
    }
    assert.deepEqual(suggestVendorsByKeyPrefix(null, "sk-or-v1-valid"), []);

    // 最长字节前缀优先匹配
    const sentinelSecret = "sk-or-v1-nolog99";
    assert.deepEqual(ids(sentinelSecret), ["openrouter"]);
    assert.deepEqual(ids(`  ${sentinelSecret}  `), ["openrouter"]);
    assert.deepEqual(ids("AIzaSyDemo123"), ["gemini"]);
    assert.deepEqual(ids("AIza"), ["gemini"], "恰好 4 字节的 AIza 前缀应命中 gemini");
    assert.deepEqual(ids("sk-proj-demo123"), ["openai"]);
    assert.deepEqual(ids("sk-sp-demo123"), ["dashscope"]);
    assert.deepEqual(ids("sk-demo1234"), ["openai", "dashscope", "siliconflow"]);

    // 多字节 UTF-8 字符不崩溃、不误命中
    assert.deepEqual(ids("🔑🔑"), []);
    assert.equal(
      loggedItems.some((line) => line.includes("nolog99")),
      false,
      "绝不允许把原始 Key 输出到控制台",
    );
  } finally {
    globalThis.fetch = prevFetch;
    console.log = origLog;
    console.warn = origWarn;
    console.error = origError;
  }
});

test("matchVendorByUrl 与 analyzePastedProviderUrl：精确源站+段边界匹配，拦截降级/伪域名/userinfo/敏感 query", () => {
  const catalog = buildFullServerCatalogFixture();
  const prevFetch = globalThis.fetch;
  try {
    globalThis.fetch = () => {
      throw new Error("URL 离线匹配严禁发起任何网络请求");
    };

    const hit = (url) => {
      const m = matchVendorByUrl(catalog, url);
      return m ? [m.vendor.id, m.region.id] : null;
    };

    // OpenRouter / TypeSafe / DashScope（多区域 + extra_allowed_origins）/ Gemini / SiliconFlow / Magpie / Ollama / OneAPI / 本机引擎
    assert.deepEqual(hit("https://openrouter.ai/api/v1"), ["openrouter", "default"]);
    assert.deepEqual(hit("https://openrouter.ai/api/v1/chat/completions"), ["openrouter", "default"]);
    assert.deepEqual(hit("https://openrouter.ai/api/alpha/decisions"), ["openrouter", "default"]);
    assert.deepEqual(hit("https://OPENROUTER.AI:443/api/v1/"), ["openrouter", "default"]);

    assert.deepEqual(hit("https://api.typesafe.ai/v1"), ["typesafe", "default"]);
    assert.deepEqual(hit("https://api.typesafe.ai/v1/systemone"), ["typesafe", "default"]);
    assert.deepEqual(hit("https://api.typesafe.ai"), ["typesafe", "default"]);

    assert.deepEqual(hit("https://dashscope.aliyuncs.com"), ["dashscope", "cn_beijing"]);
    assert.deepEqual(hit("https://dashscope.aliyuncs.com/compatible-mode/v1"), ["dashscope", "cn_beijing"]);
    assert.deepEqual(
      hit("https://dashscope.aliyuncs.com/api/v1/services/aigc/image-generation/generation"),
      ["dashscope", "cn_beijing"],
    );
    assert.deepEqual(hit("https://maas.qianwenaiapi.com/api/v1"), ["dashscope", "cn_qianwen_maas"]);
    assert.deepEqual(hit("https://dashscope-intl.aliyuncs.com/compatible-mode/v1"), ["dashscope", "intl_singapore"]);
    assert.deepEqual(
      hit("https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1"),
      ["dashscope", "intl_singapore"],
    );
    assert.deepEqual(
      hit("https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"),
      ["dashscope", "token_plan"],
    );
    assert.deepEqual(
      hit("https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"),
      ["dashscope", "token_plan"],
    );

    assert.deepEqual(hit("https://generativelanguage.googleapis.com/v1beta/models?pageSize=1"), ["gemini", "default"]);
    assert.deepEqual(hit("https://api.siliconflow.cn/v1/audio/speech"), ["siliconflow", "cn"]);
    assert.deepEqual(hit("http://127.0.0.1:3425/v1"), ["magpie", "loopback"]);
    assert.deepEqual(hit("http://localhost:3425/v1/models?kind=image"), ["magpie", "loopback"]);
    assert.deepEqual(hit("http://[::1]:11434/v1"), ["ollama", "loopback"]);
    assert.deepEqual(hit("http://127.0.0.1:3000/v1"), ["one_api", "loopback"]);
    assert.deepEqual(hit("http://127.0.0.1:8080/v1"), ["custom_loopback", "loopback"]);
    assert.deepEqual(hit("http://127.0.0.1:1234/v1"), ["custom_loopback", "loopback"]);
    assert.deepEqual(hit("http://127.0.0.1:18090/v1"), ["local_onejev", "loopback"]);
    assert.deepEqual(hit("http://127.0.0.1:18090/v1/systemone"), ["local_onejev", "loopback"]);

    // 安全红线拦截：明文 http 降级、错端口、伪域名、段边界越界、userinfo、敏感 query、# 片段、路径穿越
    for (const bad of [
      "",
      "   ",
      "https://unknown.example/v1",
      "http://openrouter.ai/api/v1",
      "https://openrouter.ai:8443/api/v1",
      "https://openrouter.ai.evil.example/api/v1",
      "https://evil-openrouter.ai/api/v1",
      "https://openrouter.ai/api/v10",
      "https://user:pass@openrouter.ai/api/v1",
      "https://@openrouter.ai/api/v1",
      "https://openrouter.ai/api/v1?key=demo123",
      "https://openrouter.ai/api/v1?api_key=demo123",
      "https://openrouter.ai/api/v1?api-key=demo123",
      "https://openrouter.ai/api/v1?API-KEY=demo123",
      "https://openrouter.ai/api/v1?token=demo123",
      "https://generativelanguage.googleapis.com/v1beta/models?x-goog-api-key=AIza123",
      "https://openrouter.ai/api/v1#frag",
      "https://openrouter.ai/api/v1#",
      "https://openrouter.ai/api/v1/../models",
      "https://openrouter.ai/api/v1/%2e%2e/models",
      "https://openrouter.ai/api%2fv1",
      "https://openrouter.ai\\api\\v1",
      "http://127.0.0.1:9999/v1",
      "ftp://openrouter.ai/api/v1",
    ]) {
      assert.equal(hit(bad), null, `预期拦截并返回 null: ${bad}`);
    }

    // analyzePastedProviderUrl：只粘地址入口回退分类与安全报错文案
    const hitQwenExtra = analyzePastedProviderUrl(
      catalog,
      "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1/models",
    );
    assert.equal(hitQwenExtra.ok, true);
    assert.equal(hitQwenExtra.vendor_id, "dashscope");
    assert.equal(hitQwenExtra.region_id, "intl_singapore");
    assert.equal(
      hitQwenExtra.base_url,
      "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
      "命中 extra_allowed_origins 时应保留用户粘贴的真实源站并剥离 /models 后缀",
    );

    const missCloud = analyzePastedProviderUrl(catalog, "https://relay.example.com/v1/models");
    assert.equal(missCloud.ok, true);
    assert.equal(missCloud.kind, "fallback_openai_compat");
    assert.equal(missCloud.vendor_id, "custom_openai_compat");
    assert.equal(missCloud.protocol, "openai_compat");
    assert.equal(missCloud.base_url, "https://relay.example.com/v1");
    assert.match(missCloud.summary, /免费 \/models 校验/);

    const missLoopback = analyzePastedProviderUrl(catalog, "http://127.0.0.1:9999/v1/chat/completions");
    assert.equal(missLoopback.ok, true);
    assert.equal(missLoopback.kind, "fallback_loopback");
    assert.equal(missLoopback.vendor_id, "custom_loopback");
    assert.equal(missLoopback.region_id, "loopback");
    assert.equal(missLoopback.protocol, "local_gateway");
    assert.equal(missLoopback.base_url, "http://127.0.0.1:9999/v1");
    assert.match(missLoopback.summary, /免费 \/models 校验/);

    // Nit #3：离线兜底表粘贴含 /systemone 或 /decisions 后缀的本机地址时，自动剥离操作后缀产出基础地址 .../v1
    const fallbackOneJev = analyzePastedProviderUrl(FALLBACK_AI_CATALOG, "http://127.0.0.1:18090/v1/systemone");
    assert.equal(fallbackOneJev.ok, true);
    assert.equal(fallbackOneJev.vendor_id, "custom_loopback");
    assert.equal(fallbackOneJev.base_url, "http://127.0.0.1:18090/v1");

    const fallbackDecisions = analyzePastedProviderUrl(FALLBACK_AI_CATALOG, "http://127.0.0.1:9000/v1/decisions");
    assert.equal(fallbackDecisions.ok, true);
    assert.equal(fallbackDecisions.base_url, "http://127.0.0.1:9000/v1");

    const httpDowngrade = analyzePastedProviderUrl(catalog, "http://openrouter.ai/api/v1");
    assert.equal(httpDowngrade.ok, false);
    assert.match(httpDowngrade.error, /https:\/\//);

    const wsDowngrade = analyzePastedProviderUrl(
      catalog,
      "ws://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
    );
    assert.equal(wsDowngrade.ok, false);
    assert.match(wsDowngrade.error, /wss:\/\//);

    // 第 6A 批：识别 doubao_ws / edge_tts / gpt_sovits（含 IndexTTS 9881 端口保留、/tts 剥尾与私网 http 放行）
    const hitDoubaoTts = analyzePastedProviderUrl(
      catalog,
      "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
    );
    assert.equal(hitDoubaoTts.ok, true);
    assert.equal(hitDoubaoTts.protocol, "doubao_ws");
    assert.equal(hitDoubaoTts.vendor_id, "doubao");
    assert.equal(hitDoubaoTts.key_requirement, "required");
    assert.equal(hitDoubaoTts.base_url, "wss://openspeech.bytedance.com/api/v3/tts/bidirection");
    assert.match(hitDoubaoTts.summary, /内置预设.*不自动发网络请求/);

    const hitEdge = analyzePastedProviderUrl(
      catalog,
      "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
    );
    assert.equal(hitEdge.ok, true);
    assert.equal(hitEdge.protocol, "edge_tts");
    assert.equal(hitEdge.vendor_id, "edge_tts");
    assert.equal(hitEdge.key_requirement, "optional");

    const hitSovits = analyzePastedProviderUrl(catalog, "http://127.0.0.1:9880/tts");
    assert.equal(hitSovits.ok, true);
    assert.equal(hitSovits.protocol, "gpt_sovits");
    assert.equal(hitSovits.vendor_id, "gpt_sovits");
    assert.equal(hitSovits.key_requirement, "optional");
    assert.equal(hitSovits.base_url, "http://127.0.0.1:9880");

    const hitIndexTts = analyzePastedProviderUrl(catalog, "http://127.0.0.1:9881/tts");
    assert.equal(hitIndexTts.ok, true);
    assert.equal(hitIndexTts.protocol, "gpt_sovits");
    assert.equal(hitIndexTts.base_url, "http://127.0.0.1:9881", "命中 9881 extra_allowed_origins 时须保留 9881 端口并剥离 /tts");

    const hitLanSovits = analyzePastedProviderUrl(catalog, "http://10.0.0.8:9880/tts");
    assert.equal(hitLanSovits.ok, true);
    assert.equal(hitLanSovits.protocol, "gpt_sovits");
    assert.equal(hitLanSovits.base_url, "http://10.0.0.8:9880");

    const blockedLanNonClone = analyzePastedProviderUrl(catalog, "http://10.0.0.8:11434/v1");
    assert.equal(blockedLanNonClone.ok, false);
    assert.match(blockedLanNonClone.error, /https:\/\//);

    const hitTypeSafe = analyzePastedProviderUrl(catalog, "https://api.typesafe.ai/v1");
    assert.equal(hitTypeSafe.ok, true);
    assert.match(hitTypeSafe.summary, /免费只读.*手动测试连接.*最小决策请求/);

    const queryLeak = analyzePastedProviderUrl(catalog, "https://api.openai.com/v1?api-key=sk-1234");
    assert.equal(queryLeak.ok, false);
    assert.match(queryLeak.error, /查询参数不能携带密钥/);
  } finally {
    globalThis.fetch = prevFetch;
  }
});

test("槽位协议计算、单层备用判定、厂商反查槽位与默认地址挑选与后端 8 槽矩阵完全一致", () => {
  const catalog = buildFullServerCatalogFixture();

  assert.deepEqual(allowedProtocolsFromCatalog(catalog, "voice_asr"), [
    "openai_compat",
    "local_gateway",
    "doubao_ws",
    "deepgram",
    "assemblyai",
  ]);
  assert.deepEqual(allowedProtocolsFromCatalog(catalog, "voice_tts"), [
    "dashscope",
    "openai_compat",
    "local_gateway",
    "doubao_ws",
    "edge_tts",
    "gpt_sovits",
    "fish_audio",
    "deepgram",
    "elevenlabs",
  ]);
  assert.deepEqual(allowedProtocolsFromCatalog(catalog, "laser_feedback"), ["openrouter", "typesafe", "local_gateway"]);
  assert.deepEqual(allowedProtocolsFromCatalog(catalog, "voice_jev"), ["openrouter", "typesafe", "local_gateway"]);
  assert.deepEqual(allowedProtocolsFromCatalog(catalog, "unknown_slot"), []);
  assert.deepEqual(allowedProtocolsFromCatalog(null, "voice_asr"), []);

  for (const slotId of [
    "draw_image",
    "draw_text",
    "laser_feedback",
    "voice_llm",
    "voice_vision",
    "voice_tts",
    "voice_asr",
    "voice_jev",
  ]) {
    const expectedFallback = slotId === "draw_text" || slotId === "voice_llm";
    assert.equal(slotAllowsFallbackFromCatalog(catalog, slotId), expectedFallback, `${slotId} fallback 策略应为 ${expectedFallback}`);
  }
  assert.equal(slotAllowsFallbackFromCatalog(null, "draw_text"), false);

  // vendorsForSlot：精确识别豆包 ASR/TTS 拆分、百炼排除 voice_asr、TypeSafe 仅决策槽位、GPT-SoVITS 仅 TTS
  const asrVendorIds = vendorsForSlot(catalog, "voice_asr").map((v) => v.id);
  assert.ok(asrVendorIds.includes("openai"));
  assert.ok(asrVendorIds.includes("siliconflow"));
  assert.ok(asrVendorIds.includes("doubao"));
  assert.ok(asrVendorIds.includes("local_speech"));
  assert.ok(!asrVendorIds.includes("dashscope"), "voice_asr 不得包含无 /audio/transcriptions 的百炼");
  assert.ok(!asrVendorIds.includes("edge_tts"), "voice_asr 不得包含仅 TTS 的 edge_tts");
  assert.ok(!asrVendorIds.includes("gpt_sovits"), "voice_asr 不得包含仅 TTS 的 gpt_sovits");

  const ttsVendorIds = vendorsForSlot(catalog, "voice_tts").map((v) => v.id);
  assert.ok(ttsVendorIds.includes("dashscope"));
  assert.ok(ttsVendorIds.includes("doubao"));
  assert.ok(ttsVendorIds.includes("edge_tts"));
  assert.ok(ttsVendorIds.includes("gpt_sovits"));
  assert.ok(!ttsVendorIds.includes("openrouter"));

  // Deepgram 一把密钥管识别与合成；Fish Audio、ElevenLabs 只做合成；AssemblyAI 只做识别。粘官方文档里的地址就能认出来
  assert.ok(asrVendorIds.includes("deepgram") && ttsVendorIds.includes("deepgram"));
  assert.ok(ttsVendorIds.includes("elevenlabs") && !asrVendorIds.includes("elevenlabs"));
  assert.ok(asrVendorIds.includes("assemblyai") && !ttsVendorIds.includes("assemblyai"));
  assert.ok(ttsVendorIds.includes("fish_audio") && !asrVendorIds.includes("fish_audio"));
  for (const [url, vendorId, baseUrl] of [
    ["wss://api.deepgram.com/v1/listen", "deepgram", "wss://api.deepgram.com/v1/listen"],
    ["https://api.deepgram.com/v1/listen", "deepgram", "wss://api.deepgram.com/v1/listen"],
    ["https://api.deepgram.com/v1/speak", "deepgram", "wss://api.deepgram.com/v1/listen"],
    ["https://api.elevenlabs.io", "elevenlabs", "https://api.elevenlabs.io"],
    ["https://api.elevenlabs.io/v1/text-to-speech", "elevenlabs", "https://api.elevenlabs.io"],
    ["wss://streaming.assemblyai.com/v3/ws", "assemblyai", "wss://streaming.assemblyai.com/v3/ws"],
    ["https://api.assemblyai.com/v2/transcript", "assemblyai", "wss://streaming.assemblyai.com/v3/ws"],
    ["https://api.fish.audio/v1/tts", "fish_audio", "https://api.fish.audio"],
  ]) {
    const matched = analyzePastedProviderUrl(catalog, url);
    assert.equal(matched.vendor_id, vendorId, url);
    assert.equal(matched.base_url, baseUrl, url);
  }

  // pickVendorDefaultBaseUrl：多区域挑选与空区域兜底
  const dashscope = catalog.vendors.find((v) => v.id === "dashscope");
  assert.equal(pickVendorDefaultBaseUrl(dashscope), "https://dashscope.aliyuncs.com/compatible-mode/v1");
  assert.equal(pickVendorDefaultBaseUrl(dashscope, "intl_singapore"), "https://dashscope-intl.aliyuncs.com/compatible-mode/v1");
  assert.equal(pickVendorDefaultBaseUrl(dashscope, "token_plan"), "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1");
  const customCompat = catalog.vendors.find((v) => v.id === "custom_openai_compat");
  assert.equal(pickVendorDefaultBaseUrl(customCompat), "");

  // compatibleSlotsForVendor：保存供应商后的兼容槽位推荐列表
  assert.deepEqual(
    compatibleSlotsForVendor(catalog, "typesafe", "typesafe").map((s) => s.id),
    ["laser_feedback", "voice_jev"],
  );
  assert.deepEqual(
    compatibleSlotsForVendor(catalog, "gemini", "gemini_native").map((s) => s.id),
    ["draw_image", "draw_text"],
  );
  assert.deepEqual(
    compatibleSlotsForVendor(catalog, "dashscope", "dashscope").map((s) => s.id),
    ["draw_image", "draw_text", "voice_llm", "voice_vision", "voice_tts"],
  );
  assert.deepEqual(
    compatibleSlotsForVendor(catalog, "ollama", "local_gateway").map((s) => s.id),
    ["draw_image", "draw_text", "voice_llm", "voice_vision"],
  );
  assert.deepEqual(
    compatibleSlotsForVendor(catalog, "doubao", "doubao_ws").map((s) => s.id),
    ["voice_tts", "voice_asr"],
  );
  assert.deepEqual(
    compatibleSlotsForVendor(catalog, "edge_tts", "edge_tts").map((s) => s.id),
    ["voice_tts"],
  );
  assert.deepEqual(
    compatibleSlotsForVendor(catalog, "gpt_sovits", "gpt_sovits").map((s) => s.id),
    ["voice_tts"],
  );
});

test("fetchAiCatalog：内存缓存去重，403 无桌面会话或网络失败优雅返回 null 且后续可恢复", async () => {
  const prevFetch = globalThis.fetch;
  let calls = 0;
  let nextMode = "forbidden";
  const serverCatalog = buildFullServerCatalogFixture();

  try {
    resetAiCatalogCache();
    assert.equal(peekAiCatalogCache(), null);

    globalThis.fetch = async (url) => {
      assert.ok(String(url).endsWith("/api/ai-providers/catalog"));
      calls += 1;
      if (nextMode === "forbidden") {
        return {
          ok: false,
          status: 403,
          headers: { get: () => "application/json" },
          json: async () => ({
            success: false,
            result: "需要桌面主窗口会话",
            detail: { error_code: "desktop_session_required" },
          }),
        };
      }
      if (nextMode === "network_error") {
        throw new Error("offline");
      }
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({ success: true, result: serverCatalog }),
      };
    };

    // 1) 无桌面会话 403 -> 返回 null 且不缓存失败态
    assert.equal(await fetchAiCatalog(), null);
    assert.equal(peekAiCatalogCache(), null);
    assert.equal(calls, 1);

    // 2) 网络离线异常 -> 返回 null 不抛错
    nextMode = "network_error";
    assert.equal(await fetchAiCatalog(), null);
    assert.equal(calls, 2);

    // 3) 恢复正常后并发调用共享同一次请求并写入内存缓存
    nextMode = "ok";
    const [r1, r2] = await Promise.all([fetchAiCatalog(), fetchAiCatalog()]);
    assert.equal(calls, 3, "并发拉取应复用同一 inflight 请求");
    assert.equal(r1?.version, 1);
    assert.equal(r1, r2);
    assert.equal(peekAiCatalogCache()?.vendors?.length, serverCatalog.vendors.length);

    // 4) 命中缓存不再请求网络；传 force=true 时强制刷新
    const cached = await fetchAiCatalog();
    assert.equal(cached, r1);
    assert.equal(calls, 3);
    await fetchAiCatalog({ force: true });
    assert.equal(calls, 4);
  } finally {
    resetAiCatalogCache();
    globalThis.fetch = prevFetch;
  }
});

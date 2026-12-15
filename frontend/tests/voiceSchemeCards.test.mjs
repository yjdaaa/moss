import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  SCHEME_LATENCY_STORAGE_KEY,
  SCHEME_NEED_DOWNLOAD_TEXT,
  SCHEME_REAL_WINDOW,
  VOICE_SCHEME_CARDS,
  comboLatencyView,
  comboModelIds,
  comboPatch,
  currentComboLatencyView,
  readSchemeLatencies,
  schemeCardView,
  schemeComboKey,
  schemeMeasuredText,
  syncSchemeLatenciesFromStatus,
  writeSchemeLatency,
} from "../src/voiceState.js";

function extractCatalogIdsFromRust() {
  const rustPath = fileURLToPath(new URL("../../crates/moss-voice/src/local_models.rs", import.meta.url));
  const src = fs.readFileSync(rustPath, "utf8");
  const constMap = new Map();
  for (const m of src.matchAll(/pub const ([A-Z0-9_]+):\s*&str\s*=\s*"([^"]+)";/g)) {
    constMap.set(m[1], m[2]);
  }
  const ids = new Set();
  for (const m of src.matchAll(/\bid:\s*(?:"([^"]+)"|([A-Z0-9_]+))\s*,/g)) {
    if (m[1]) ids.add(m[1]);
    else if (m[2] && constMap.has(m[2])) ids.add(constMap.get(m[2]));
  }
  return ids;
}

test("n165 / n199 方案卡片映射的模型 ID 全部存在于后端本地模型清单，去掉伪全本地与外部死数字，不改大模型", () => {
  const catalogIds = extractCatalogIdsFromRust();
  assert.ok(catalogIds.size >= 25, "成功读取后端本地模型清单");
  assert.equal(VOICE_SCHEME_CARDS.length, 4, "共 4 张方案卡片");

  const patchSignatures = new Set();
  for (const card of VOICE_SCHEME_CARDS) {
    const modelIds = comboModelIds(card);
    assert.ok(modelIds.length >= 3, `${card.id} 至少包含判停、识别、合成`);
    for (const id of modelIds) {
      assert.ok(catalogIds.has(id), `方案 ${card.id} 引用的模型 ${id} 必须存在于 local_models.rs`);
    }
    assert.match(card.modelsLine, /大模型：沿用当前/, `${card.id} 注明大模型沿用当前`);
    assert.ok(Array.isArray(card.modelSegments) && card.modelSegments.includes("大模型：沿用当前"));
    assert.doesNotMatch(card.modelsLine, /｜/, `${card.id} 不再含竖线分隔符`);
    for (const seg of card.modelSegments) {
      assert.doesNotMatch(seg, /｜/, `${card.id} 标签分段不含竖线分隔符`);
    }
    assert.ok(typeof card.sceneNote === "string" && card.sceneNote.length >= 10, `${card.id} 具备真实场景说明`);
    assert.equal("publishedSpeed" in card, false, `${card.id} 不再挂张冠李戴的外部参考延迟`);
    assert.equal("realWorldNote" in card, false, `${card.id} 不再硬编码固定秒数`);
    assert.doesNotMatch(card.title, /全本地/, `${card.id} 不把沿用云端大模型的方案误标为全本地`);
    assert.doesNotMatch(card.sceneNote, /\d+\.\d+\s*秒/, `${card.id} 说明不写死固定秒数`);

    const patch = comboPatch(card);
    assert.equal("llm" in patch, false, "不改大模型开关");
    assert.equal("jev_filter_enabled" in patch, false, "不改 Jev 开关");
    assert.equal("colab" in patch, false, "不改 Colab 配置");
    assert.equal("turn" in card, false, `${card.id} 不再含已删除的语义判停字段`);
    assert.doesNotMatch(card.modelsLine, /判断说完/, `${card.id} 不再展示语义判停`);

    const sig = JSON.stringify(patch);
    assert.equal(patchSignatures.has(sig), false, `${card.id} 与其他方案模型组合互不重撞`);
    patchSignatures.add(sig);
  }

  const byId = Object.fromEntries(VOICE_SCHEME_CARDS.map((c) => [c.id, c]));
  assert.equal(byId.moss_recommended.title, "抗噪最稳 · MOSS 推荐");
  assert.equal(byId.echokit.title, "轻量省内存 · 老电脑友好");
  assert.equal(byId.pipecat.title, "边说边识别 · 快响应");
  assert.equal(byId.ten.title, "安静环境 · 超轻判停");
});

test("n199 / n231 三档耗时优先级：真机实测（取最近窗口中位数）自动覆盖试跑估算、动态滑出旧峰值并按大模型隔离", async () => {
  const ten = VOICE_SCHEME_CARDS.find((c) => c.id === "ten");
  assert.ok(ten);

  // 1) 未下载：显示“缺 N 个模型 · 一键下载并使用”与“本机耗时：还没测”
  const unreadyStatus = {
    models: { llm: { model: "deepseek-chat" } },
    local: {
      settings: {},
      models: [
        { id: "ten_vad", kind: "vad", label: "TEN-VAD", size: 100, installed: false },
        { id: "x_asr_streaming", kind: "asr", label: "X-ASR 流式识别", size: 100, installed: false },
        { id: "kokoro", kind: "tts", label: "Kokoro", size: 100, installed: true },
      ],
    },
  };
  const v1 = schemeCardView(ten, unreadyStatus);
  assert.equal(v1.primaryButton.label, "缺 2 个模型 · 一键下载并使用", "缺模型时按钮直接写明缺几个，点了就是下载（n213）");
  assert.equal(v1.primaryButton.disabled, false);
  assert.equal(v1.measuredSource, "none");
  assert.equal(v1.measuredText, "本机耗时：还没测");

  // 2) 下载中：聚合进度显示“下载中 37%”并禁用按钮
  const downloadingStatus = {
    models: { llm: { model: "deepseek-chat" } },
    local: {
      settings: {},
      models: [
        {
          id: "ten_vad",
          kind: "vad",
          label: "TEN-VAD",
          size: 100,
          installed: false,
          progress: { state: "downloading", done: 50, total: 100 },
        },
        {
          id: "x_asr_streaming",
          kind: "asr",
          label: "X-ASR 流式识别",
          size: 100,
          installed: false,
          progress: { state: "downloading", done: 24, total: 100 },
        },
        { id: "kokoro", kind: "tts", label: "Kokoro", size: 100, installed: true },
      ],
    },
  };
  const v2 = schemeCardView(ten, downloadingStatus, {
    activeBatch: { id: "ten", batchIds: ["ten_vad", "x_asr_streaming"] },
  });
  assert.equal(v2.primaryButton.label, "下载中 37%");
  assert.equal(v2.primaryButton.disabled, true);
  assert.equal(v2.testButton.disabled, true);

  // 3) 下载失败：给出大白话原因并显示“重试”
  const failedStatus = {
    models: { llm: { model: "deepseek-chat" } },
    local: {
      settings: {},
      models: [
        {
          id: "ten_vad",
          kind: "vad",
          label: "TEN-VAD",
          size: 100,
          installed: false,
          progress: { state: "failed", message: "网络连接中断，请检查网络后重试" },
        },
        { id: "x_asr_streaming", kind: "asr", label: "X-ASR 流式识别", size: 100, installed: true },
        { id: "kokoro", kind: "tts", label: "Kokoro", size: 100, installed: true },
      ],
    },
  };
  const v3 = schemeCardView(ten, failedStatus);
  assert.equal(v3.primaryButton.label, "重试");
  assert.equal(v3.primaryButton.disabled, false);
  assert.equal(v3.errorText, "网络连接中断，请检查网络后重试");

  // 4) 仅有「测一下」试跑结果时：显示“本机试跑：约 0.9 秒（估算，不含小智收发音）”，同时兼容旧版数字缓存
  const store = new Map();
  const fakeStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, val) => store.set(k, String(val)),
  };
  const comboKey = schemeComboKey(ten, unreadyStatus);
  const mapAfterEstimate = writeSchemeLatency(comboKey, 860, fakeStorage);
  assert.ok(store.has(SCHEME_LATENCY_STORAGE_KEY));
  assert.equal(readSchemeLatencies(fakeStorage)[comboKey].estimateMs, 860);
  assert.equal(schemeMeasuredText(860), "本机试跑：约 0.9 秒（估算，不含小智收发音）");
  assert.equal(schemeMeasuredText(null), "本机耗时：还没测");

  const activeStatus = {
    models: { llm: { model: "deepseek-chat" } },
    local: {
      settings: comboPatch(ten),
      models: [
        { id: "ten_vad", kind: "vad", label: "TEN-VAD", size: 100, installed: true },
        { id: "x_asr_streaming", kind: "asr", label: "X-ASR 流式识别", size: 100, installed: true },
        { id: "kokoro", kind: "tts", label: "Kokoro", size: 100, installed: true },
      ],
    },
  };
  const v4 = schemeCardView(ten, activeStatus, {
    latencies: mapAfterEstimate,
    notes: { ten: SCHEME_NEED_DOWNLOAD_TEXT },
  });
  assert.equal(v4.active, true);
  assert.equal(v4.primaryButton.label, "使用中");
  assert.equal(v4.primaryButton.disabled, true);
  assert.equal(v4.measuredSource, "estimate");
  assert.equal(v4.measuredText, "本机试跑：约 0.9 秒（估算，不含小智收发音）");
  assert.deepEqual(v4.modelSegments, [
    "听：TEN-VAD",
    "识别：X-ASR 流式",
    "说：Kokoro",
    "大模型：沿用当前",
  ]);

  // 5) 真机对话轮次到达后：自动替换估算，取最近窗口内的中位数作主显示（悬停保留最快/最慢与估算），再点试跑也不冲掉真机实测
  const statusWithRealTurns = {
    ...activeStatus,
    timings: [
      // timings 在后端按新 → 旧排列；模拟轮次必须忽略
      {
        session_id: "s1",
        turn: 4,
        at_ms: 4000,
        simulated: true,
        voice_to_voice_ms: 4500,
        models: ["VAD:ten_vad", "LLM:deepseek-chat", "ASR:x_asr_streaming", "TTS:kokoro"],
      },
      {
        session_id: "s1",
        turn: 3,
        at_ms: 3000,
        voice_to_voice_ms: 1420,
        models: ["VAD:ten_vad", "LLM:deepseek-chat", "ASR:x_asr_streaming", "TTS:kokoro"],
      },
      {
        session_id: "s1",
        turn: 2,
        at_ms: 2000,
        voice_to_voice_ms: 1940,
        models: ["VAD:ten_vad", "LLM:deepseek-chat", "ASR:x_asr_streaming", "TTS:kokoro"],
      },
      {
        session_id: "s1",
        turn: 1,
        at_ms: 1000,
        voice_to_voice_ms: 1280,
        models: ["VAD:ten_vad", "LLM:deepseek-chat", "ASR:x_asr_streaming", "TTS:kokoro"],
      },
    ],
  };
  const syncedMap = syncSchemeLatenciesFromStatus(mapAfterEstimate, statusWithRealTurns, fakeStorage);
  assert.equal(
    syncSchemeLatenciesFromStatus(syncedMap, statusWithRealTurns, fakeStorage),
    syncedMap,
    "相同轮次重复轮询不产生新对象引用，避免无谓重渲染",
  );
  const afterRetest = writeSchemeLatency(comboKey, 720, fakeStorage, syncedMap);
  const v5 = schemeCardView(ten, activeStatus, { latencies: afterRetest });
  assert.equal(v5.measuredSource, "real");
  assert.equal(v5.measuredMs, 1420, "取最近 3 轮真机对话中位数（1280 / 1420 / 1940 → 1420）作主显示");
  assert.equal(v5.measuredText, "真机实测：约 1.4 秒开口（最近 3 轮中位数）");
  assert.match(v5.measuredHint, /最快约 1\.3 秒.*最慢约 1\.9 秒.*本机试跑估算约 0\.7 秒/);

  // 6) 动态滑动窗口：再新增 10 轮 1.32～1.50s 真机对话后，早先的 1.94s 自动滑出窗口，中位数更新为 1410ms (1.4s)
  const newerTimings = [];
  for (let i = SCHEME_REAL_WINDOW; i >= 1; i -= 1) {
    newerTimings.push({
      session_id: "s2",
      turn: i,
      at_ms: 10_000 + i * 100,
      voice_to_voice_ms: 1300 + i * 20, // 1320..1500, median = (1400+1420)/2 = 1410
      models: ["VAD:ten_vad", "LLM:deepseek-chat", "ASR:x_asr_streaming", "TTS:kokoro"],
    });
  }
  const slidMap = syncSchemeLatenciesFromStatus(afterRetest, { ...activeStatus, timings: newerTimings }, fakeStorage);
  const v6 = schemeCardView(ten, activeStatus, { latencies: slidMap });
  assert.equal(v6.measuredMs, 1410);
  assert.equal(v6.measuredText, `真机实测：约 1.4 秒开口（最近 ${SCHEME_REAL_WINDOW} 轮中位数）`);
  assert.match(v6.measuredHint, /最慢约 1\.5 秒/);

  // 7) 切换到另一家大模型后，旧大模型的耗时与旧版 v1 裸 scheme.id 键均不会串过去冒充新大模型
  fakeStorage.setItem(
    SCHEME_LATENCY_STORAGE_KEY,
    JSON.stringify({ ...slidMap, ten: 650, "ten_vad|-|x_asr_streaming|kokoro": 700 }),
  );
  const cleanedFromStorage = readSchemeLatencies(fakeStorage);
  assert.equal("ten" in cleanedFromStorage, false, "读取时自动剔除无模型结构的旧版 v1 裸键");
  const otherLlmView = schemeCardView(
    ten,
    { ...activeStatus, models: { llm: { model: "qwen3.6-flash" } } },
    { latencies: { ...cleanedFromStorage, ten: 650 } },
  );
  assert.equal(otherLlmView.measuredSource, "none");
  assert.equal(otherLlmView.measuredText, "本机耗时：还没测");

  // 7b) 满 50 轮 status.timings 连续轮询时：不发生第 1 轮倒灌与重复写盘，且误填密钥/URL 的 model 字段不落缓存
  const fiftyTurns = [];
  for (let i = 50; i >= 1; i -= 1) {
    fiftyTurns.push({
      session_id: "s50",
      turn: i,
      at_ms: 50_000 + i * 100,
      // 第 1 轮设极端峰值 9900ms，最新 10 轮（41..50）最高 1600ms
      voice_to_voice_ms: i === 1 ? 9900 : 1400 + (i % 10) * 20,
      models: ["VAD:ten_vad", "LLM:qwen3.6-flash", "ASR:x_asr_streaming", "TTS:kokoro"],
    });
  }
  const map50 = syncSchemeLatenciesFromStatus({}, { ...activeStatus, timings: fiftyTurns }, fakeStorage);
  assert.equal(
    syncSchemeLatenciesFromStatus(map50, { ...activeStatus, timings: fiftyTurns }, fakeStorage),
    map50,
    "50 轮满窗下再次轮询引用严格不变，无旧轮次倒灌",
  );
  const v50 = schemeCardView(
    ten,
    { ...activeStatus, models: { llm: { model: "qwen3.6-flash" } }, timings: fiftyTurns },
    { latencies: map50 },
  );
  assert.ok(v50.measuredMs < 2000, `第 1 轮 9900ms 峰值不得倒灌进最近 10 轮窗口：${v50.measuredMs}`);
  const badLlmMap = syncSchemeLatenciesFromStatus(
    {},
    {
      ...activeStatus,
      timings: [
        {
          session_id: "s-bad",
          turn: 1,
          at_ms: 99_000,
          voice_to_voice_ms: 1200,
          models: ["VAD:ten_vad", "LLM:sk-secret-leak", "ASR:x_asr_streaming", "TTS:kokoro"],
        },
        {
          session_id: "s-fb-tts",
          turn: 2,
          at_ms: 99_100,
          voice_to_voice_ms: 16200,
          models: ["VAD:ten_vad", "LLM:deepseek-chat", "ASR:x_asr_streaming", "TTS:fallback"],
        },
        {
          session_id: "s-fb-llm",
          turn: 3,
          at_ms: 99_200,
          voice_to_voice_ms: 9400,
          models: ["VAD:ten_vad", "LLM:fallback", "ASR:x_asr_streaming", "TTS:kokoro"],
        },
      ],
    },
    fakeStorage,
  );
  assert.deepEqual(badLlmMap, {}, "含密钥前缀或运行期降级 fallback 的轮次均不写入方案实测缓存");

  // 8) SSR 静态渲染校验
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { createServer } = await import("vite");
  const server = await createServer({
    root: fileURLToPath(new URL("../", import.meta.url)),
    logLevel: "silent",
    server: { middlewareMode: true },
  });
  try {
    const { SchemeCardsSection } = await server.ssrLoadModule(
      "/src/components/voice-builtin/SchemeCardsSection.jsx",
    );
    const html = renderToStaticMarkup(
      React.createElement(SchemeCardsSection, {
        builtin: {
          status: activeStatus,
          busy: "",
          refresh() {},
          setStatus() {},
          setBusy() {},
        },
      }),
    );
    assert.match(html, /一键套用方案/);
    assert.match(html, /id="voice-scheme-card-moss_recommended"/);
    assert.match(html, /id="voice-scheme-card-echokit"/);
    assert.match(html, /id="voice-scheme-card-pipecat"/);
    assert.match(html, /id="voice-scheme-card-ten"/);
    assert.match(html, /id="voice-scheme-desc-moss_recommended"/);
    assert.doesNotMatch(html, /开源参考延迟|全本地省钱/, "不再渲染张冠李戴的开源参考延迟或假全本地标题");
    assert.doesNotMatch(html, /voice-scheme-issue-input|voice-scheme-copy-diagnose|voice-scheme-diagnose-bar/, "n213：排查提示词只在「记录与诊断」，方案卡片不再重复一份");
    assert.match(html, /<span class="voice-scheme-seg">听：TEN-VAD<\/span>/, "首段也为独立胶囊标签");
    assert.match(html, /<span class="voice-scheme-seg">大模型：沿用当前<\/span>/, "每段模型说明独立包裹不断行");
    assert.doesNotMatch(html, /voice-scheme-sep|｜/, "卡片不渲染任何竖线分隔符，换行绝不留孤立符号");
    assert.match(html, /id="voice-scheme-apply-ten"[^>]*disabled=""[^>]*>使用中</);
  } finally {
    await server.close();
  }

  // 9) n231：顶部当前语音链路栏按后端 current_combo_key 展示（真机中位数优先、估算兜底、无 key 不展示）
  const edgeKey = "silero_vad_v6|-|qwen3_asr_0_6b|edge/zh-CN-XiaoxiaoNeural@deepseek-chat";
  const mixEst = currentComboLatencyView({
    current_combo_key: edgeKey,
    scheme_latencies: {
      [edgeKey]: { estimate_ms: 1_240, estimate_updated_at_ms: 1000 },
    },
  });
  assert.equal(mixEst.source, "estimate");
  assert.equal(mixEst.mixPillText, "本机试跑约 1.2 秒（估算）");

  const mixReal = currentComboLatencyView({
    current_combo_key: edgeKey,
    scheme_latencies: {
      [edgeKey]: {
        estimate_ms: 1_240,
        estimate_updated_at_ms: 1000,
        // 含 1 次冷启动 9800ms 偶发峰值，中位数稳健保持 1850ms，悬停仍可看到最慢约 9.8 秒
        real_samples_ms: [9_800, 1_850, 1_700],
        real_updated_at_ms: 2000,
      },
    },
  });
  assert.equal(mixReal.source, "real");
  assert.equal(mixReal.measuredMs, 1_850);
  assert.equal(mixReal.mixPillText, "这套组合真机约 1.9 秒（最近 3 轮）");
  assert.match(mixReal.hintText, /最快约 1\.7 秒.*最慢约 9\.8 秒.*本机试跑估算约 1\.2 秒/);

  // 共享 comboLatencyView 与方案卡/链路栏口径完全一致
  assert.equal(comboLatencyView({ real_samples_ms: [1_800] }).mixPillText, "这套组合真机约 1.8 秒（最近 1 轮）");
  assert.equal(currentComboLatencyView({ current_combo_key: null, scheme_latencies: {} }).mixPillText, "");

  // 受管克隆规范化键（GPT-SoVITS_v2ProPlus）经后端 scheme_latencies 直接命中
  const cloneKey = "silero_vad_v6|-|qwen3_asr_0_6b|GPT-SoVITS_v2ProPlus@deepseek-chat";
  const mixClone = currentComboLatencyView({
    current_combo_key: cloneKey,
    scheme_latencies: {
      [cloneKey]: { real_samples_ms: [1_620], real_updated_at_ms: 3000 },
    },
  });
  assert.equal(mixClone.source, "real");
  assert.equal(mixClone.measuredMs, 1_620);
  assert.equal(mixClone.mixPillText, "这套组合真机约 1.6 秒（最近 1 轮）");
});

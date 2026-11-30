import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  SCHEME_LATENCY_STORAGE_KEY,
  SCHEME_NEED_DOWNLOAD_TEXT,
  VOICE_SCHEME_CARDS,
  comboModelIds,
  comboPatch,
  readSchemeLatencies,
  schemeCardView,
  schemeMeasuredText,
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

test("n165 方案卡片映射的模型 ID 全部存在于后端本地模型清单，且固定口径文案准确、不改大模型", () => {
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

    const patch = comboPatch(card);
    assert.equal("llm" in patch, false, "不改大模型开关");
    assert.equal("jev_filter_enabled" in patch, false, "不改 Jev 开关");
    assert.equal("colab" in patch, false, "不改 Colab 配置");

    const sig = JSON.stringify(patch);
    assert.equal(patchSignatures.has(sig), false, `${card.id} 与其他方案模型组合互不重撞`);
    patchSignatures.add(sig);
  }

  const byId = Object.fromEntries(VOICE_SCHEME_CARDS.map((c) => [c.id, c]));
  assert.equal(byId.moss_recommended.publishedSpeed, null, "MOSS 推荐不写外部公布速度");
  assert.match(byId.moss_recommended.realWorldNote, /1\.7 秒.*2\.4 秒/, "MOSS 推荐标注小智真机实测参考速度");
  assert.equal(
    byId.echokit.publishedSpeed,
    "用户反馈本机全本地约 0.7 秒开口（个例，非统一测试）",
  );
  assert.equal(
    byId.pipecat.publishedSpeed,
    "第三方测：云端组合约 0.41 秒开口（Deepgram+Claude+Cartesia，未公开测试方法）",
  );
  assert.equal(
    byId.ten.publishedSpeed,
    "声网建议：识别 0.4～0.7 秒 + 大模型首字 0.25～1 秒（预算，非实测）",
  );
});

test("n165 方案卡片按钮状态（未下载 / 下载中百分比 / 失败重试 / 使用中）与本机实测一位小数缓存", async () => {
  const ten = VOICE_SCHEME_CARDS.find((c) => c.id === "ten");
  assert.ok(ten);

  // 1) 未下载：显示“一键使用”与“这台电脑实测：还没测”
  const unreadyStatus = {
    local: {
      settings: {},
      models: [
        { id: "ten_vad", kind: "vad", label: "TEN-VAD", size: 100, installed: true },
        { id: "smart_turn_v3", kind: "turn", label: "Smart Turn", size: 100, installed: false },
        { id: "x_asr_streaming", kind: "asr", label: "X-ASR 流式识别", size: 100, installed: false },
        { id: "kokoro", kind: "tts", label: "Kokoro", size: 100, installed: true },
      ],
    },
  };
  const v1 = schemeCardView(ten, unreadyStatus);
  assert.equal(v1.primaryButton.label, "一键使用");
  assert.equal(v1.primaryButton.disabled, false);
  assert.equal(v1.measuredText, "这台电脑实测：还没测");

  // 2) 下载中：聚合进度显示“下载中 37%”并禁用按钮
  const downloadingStatus = {
    local: {
      settings: {},
      models: [
        { id: "ten_vad", kind: "vad", label: "TEN-VAD", size: 100, installed: true },
        {
          id: "smart_turn_v3",
          kind: "turn",
          label: "Smart Turn",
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
    activeBatch: { id: "ten", batchIds: ["smart_turn_v3", "x_asr_streaming"] },
  });
  assert.equal(v2.primaryButton.label, "下载中 37%");
  assert.equal(v2.primaryButton.disabled, true);
  assert.equal(v2.testButton.disabled, true);

  // 3) 下载失败：给出大白话原因并显示“重试”
  const failedStatus = {
    local: {
      settings: {},
      models: [
        { id: "ten_vad", kind: "vad", label: "TEN-VAD", size: 100, installed: true },
        {
          id: "smart_turn_v3",
          kind: "turn",
          label: "Smart Turn",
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

  // 4) 已安装且正被当前设置使用：按钮显示“使用中”并置灰；缓存实测耗时按一位小数展示
  const store = new Map();
  const fakeStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, val) => store.set(k, String(val)),
  };
  const mapAfterWrite = writeSchemeLatency("ten", 860, fakeStorage);
  assert.deepEqual(readSchemeLatencies(fakeStorage), { ten: 860 });
  assert.ok(store.has(SCHEME_LATENCY_STORAGE_KEY));
  assert.equal(schemeMeasuredText(860), "这台电脑实测：约 0.9 秒（估算）");
  assert.equal(schemeMeasuredText(null), "这台电脑实测：还没测");

  const activeStatus = {
    local: {
      settings: comboPatch(ten),
      models: [
        { id: "ten_vad", kind: "vad", label: "TEN-VAD", size: 100, installed: true },
        { id: "smart_turn_v3", kind: "turn", label: "Smart Turn", size: 100, installed: true },
        { id: "x_asr_streaming", kind: "asr", label: "X-ASR 流式识别", size: 100, installed: true },
        { id: "kokoro", kind: "tts", label: "Kokoro", size: 100, installed: true },
      ],
    },
  };
  const v4 = schemeCardView(ten, activeStatus, {
    latencies: mapAfterWrite,
    notes: { ten: SCHEME_NEED_DOWNLOAD_TEXT },
  });
  assert.equal(v4.active, true);
  assert.equal(v4.primaryButton.label, "使用中");
  assert.equal(v4.primaryButton.disabled, true);
  assert.equal(v4.measuredText, "这台电脑实测：约 0.9 秒（估算）");
  assert.deepEqual(v4.modelSegments, [
    "听：TEN VAD",
    "判断说完：Smart Turn",
    "识别：流式 Zipformer",
    "说：Kokoro",
    "大模型：沿用当前",
  ]);

  // 5) SSR 静态渲染校验
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { createServer } = await import("vite");
  const server = await createServer({
    root: new URL("../", import.meta.url).pathname,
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
    assert.doesNotMatch(html, /id="voice-scheme-pub-moss_recommended"/, "MOSS 推荐无外部公布数字行");
    assert.match(html, /id="voice-scheme-real-moss_recommended"/, "MOSS 推荐展示小智真机实测速度");
    assert.match(html, /id="voice-scheme-issue-input"/, "方案区底部展示手动问题输入框");
    assert.match(html, /id="voice-scheme-copy-diagnose"/, "方案区底部展示只读排查提示词复制按钮");
    assert.match(html, /<span class="voice-scheme-seg">听：TEN VAD<\/span>/, "首段也为独立胶囊标签");
    assert.match(html, /<span class="voice-scheme-seg">大模型：沿用当前<\/span>/, "每段模型说明独立包裹不断行");
    assert.doesNotMatch(html, /voice-scheme-sep|｜/, "卡片不渲染任何竖线分隔符，换行绝不留孤立符号");
    assert.match(html, /id="voice-scheme-apply-ten"[^>]*disabled=""[^>]*>使用中</);
  } finally {
    await server.close();
  }
});

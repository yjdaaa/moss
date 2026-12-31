// n68（2026-11-07）记录与诊断：大白话映射、错误文字兜底、结果标签、事件筛选与覆盖提示。全部用合成数据。
import test from "node:test";
import assert from "node:assert/strict";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  VOICE_DIAG_CATEGORIES,
  VOICE_OUTCOMES,
  approvalListSummary,
  approvalOutcomeReason,
  dismissVoiceHint,
  filterVoiceEvents,
  formatEventTime,
  isVoiceTurnUnspoken,
  readDismissedVoiceHints,
  VOICE_TURN_LATENCY_HINT,
  builtinSetupChecklist,
  voiceDeviceHint,
  voiceErrorText,
  voiceEventDropNotices,
  voiceEventView,
  voiceLatencySummaryView,
  voiceOutcomeLabel,
  voiceTopbarTodo,
  voiceTurnLatencyText,
} from "../src/shared/voice/voiceState.js";

test("诊断分类闭集与 Rust DiagCategory 一致，每类都有大白话原因；出问题的类有下一步", () => {
  assert.deepEqual(Object.keys(VOICE_DIAG_CATEGORIES), [
    "general", "network", "auth", "quota", "config", "device", "firmware", "model", "audio", "internal",
  ]);
  for (const [key, meta] of Object.entries(VOICE_DIAG_CATEGORIES)) {
    assert.ok(meta.label && meta.cause, key);
    if (key !== "general") assert.ok(meta.next, `${key} 需要下一步建议`);
  }
  const causes = new Set(Object.values(VOICE_DIAG_CATEGORIES).map((meta) => meta.cause));
  assert.equal(causes.size, 10, "每一类的原因说法互不相同，用户能分清是哪类问题");
});

test("voiceErrorText：错误码优先、附具体原因与建议，任何输入都不输出 [object Object]", () => {
  assert.equal(voiceErrorText({ code: "voice_acl_denied", message: "" }), "这个操作只能在 MOSS 主窗口里做。");
  assert.equal(
    voiceErrorText({ code: "builtin_start_failed", message: "端口 8000 已被占用" }),
    "内置语音服务没能启动。具体原因：端口 8000 已被占用",
  );
  assert.equal(voiceErrorText({ code: "unknown_x", message: "具体原因" }), "具体原因");
  assert.equal(voiceErrorText({ code: "unknown_x" }), "操作失败（错误码 unknown_x）");
  assert.equal(voiceErrorText({ category: "quota" }), VOICE_DIAG_CATEGORIES.quota.cause);
  assert.equal(
    voiceErrorText({ message: "大模型返回 HTTP 401，密钥无效或没有权限", category: "auth", hint: "重新填写密钥" }),
    "大模型返回 HTTP 401，密钥无效或没有权限。重新填写密钥",
  );
  assert.equal(voiceErrorText({ message: { message: "嵌套原因" } }), "嵌套原因");
  assert.equal(voiceErrorText(new Error("网络连接失败")), "网络连接失败");
  assert.equal(voiceErrorText(null), "操作失败（没有收到具体原因）");
  assert.equal(voiceErrorText({}), "操作失败（没有收到具体原因）");
  assert.equal(voiceErrorText(42), "42");
  for (const input of [{}, { foo: 1 }, { message: {} }, { message: { a: 1 } }, [], { code: 5 }]) {
    assert.doesNotMatch(voiceErrorText(input), /\[object Object\]/, JSON.stringify(input));
  }
  assert.match(voiceErrorText({ foo: "bar" }), /原始信息：\{"foo":"bar"\}/);
});

test("每种对话结果都有中文标签，未知结果原样标出不冒充“未完成”", () => {
  for (const outcome of ["running", "done", "tts_failed", "interrupted", "ignored", "music_started", "disconnected", "failed"]) {
    const label = voiceOutcomeLabel(outcome);
    assert.equal(label, VOICE_OUTCOMES[outcome]);
    assert.doesNotMatch(label.text, /[a-z_]/, `${outcome} 必须是中文`);
  }
  assert.deepEqual(voiceOutcomeLabel("tts_failed"), { text: "合成失败未出声", tone: "bad" });
  assert.equal(voiceOutcomeLabel("ignored").text, "没识别出文字，已忽略");
  assert.equal(voiceOutcomeLabel("disconnected").text, "设备断开，本轮中止");
  assert.deepEqual(voiceOutcomeLabel("weird"), { text: "未知结果（weird）", tone: "off" });
  assert.equal(voiceOutcomeLabel(undefined).text, "未知结果");
});

test("事件视图：级别、分类、下一步（自带优先，问题类缺省用分类建议）、毫秒时间与技术细节", () => {
  const at = new Date(2026, 10, 7, 9, 5, 3, 45).getTime();
  const error = voiceEventView({ seq: 7, at: Math.floor(at / 1000), at_ms: at, level: "error", category: "auth", text: "对话出错：大模型返回 HTTP 401", hint: "重新填写密钥", detail: "服务方原话：invalid key" });
  assert.equal(error.levelText, "错误");
  assert.equal(error.tone, "bad");
  assert.equal(error.categoryLabel, "密钥/权限");
  assert.equal(error.hint, "重新填写密钥");
  assert.equal(error.cause, "");
  const laser = voiceEventView({ source: "laser", level: "error", category: "device", hint: "检查连接" });
  assert.equal(laser.cause, "");
  assert.equal(laser.hint, "检查连接");
  assert.equal(voiceEventView({ source: "laser", level: "warn", category: "device" }).hint, "");
  assert.equal(error.detail, "服务方原话：invalid key");
  assert.equal(error.time, "11-07 09:05:03.045");
  assert.equal(error.key, 7);
  const warn = voiceEventView({ at: 100, level: "warn", category: "device", text: "设备断开" });
  assert.equal(warn.hint, VOICE_DIAG_CATEGORIES.device.next, "没有自带建议时用分类建议");
  const info = voiceEventView({ at: 100, text: "识别完成：7 字" });
  assert.equal(info.level, "info");
  assert.equal(info.category, "general");
  assert.equal(info.hint, "", "日常记录不硬塞建议");
  const legacy = voiceEventView({ at: Math.floor(at / 1000), text: "旧格式" });
  assert.equal(legacy.time, "11-07 09:05:03", "只有秒时不编造毫秒");
  assert.equal(formatEventTime({}), "—");
  assert.equal(voiceEventView({ level: "panic", category: "nope", text: "x" }).level, "info");
});

test("“只看错误和警告”筛选保持新的在前；覆盖计数明确提示", () => {
  const events = [
    { seq: 4, level: "info", text: "a" },
    { seq: 3, level: "error", text: "b" },
    { seq: 2, level: "warn", text: "c" },
    { seq: 1, text: "d" },
  ];
  assert.deepEqual(filterVoiceEvents(events, true).map((e) => e.seq), [3, 2]);
  assert.equal(filterVoiceEvents(events, false), events);
  assert.deepEqual(filterVoiceEvents(null, true), []);
  assert.deepEqual(voiceEventDropNotices({ info: 0, problems: 0, timings: 0 }), []);
  assert.deepEqual(voiceEventDropNotices(undefined), []);
  assert.deepEqual(voiceEventDropNotices({ info: 40, problems: 2, timings: 5, max_info: 300, max_problems: 200, max_timings: 50 }), [
    "有 2 条较早的错误或警告已被覆盖（最多保留 200 条）",
    "有 40 条较早的日常记录已被覆盖（最多保留 300 条）",
    "有 5 轮较早的耗时记录已被覆盖（最多保留 50 轮）",
  ]);
});

test("审批列表标题不把 50 条上限当总数；失败原因带错误码", () => {
  assert.equal(approvalListSummary(0, 50, ""), "暂无");
  assert.equal(approvalListSummary(12, 50, ""), "最近 12 条");
  assert.equal(approvalListSummary(50, 50, ""), "最近 50 条（只显示最近 50 条）");
  assert.equal(approvalListSummary(3, 0, ""), "最近 3 条");
  assert.equal(approvalListSummary(3, 50, "网络连接失败"), "读取失败");
  assert.equal(approvalOutcomeReason({ outcome: { success: false, message: "控制器忙", error_code: "controller_busy" } }), "控制器忙（错误码 controller_busy）");
  assert.equal(approvalOutcomeReason({ outcome: { success: false, message: "", error_code: "approval_mismatch" } }), "错误码 approval_mismatch");
  assert.equal(approvalOutcomeReason({ outcome: { success: true, message: "已完成" } }), "");
  assert.equal(approvalOutcomeReason({}), "");
});

test("n247：设备地址提示只在没配通时出现，官方提示可关并记住，读写存储受限不抛错", () => {
  const map = new Map();
  const storage = {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
  };
  assert.deepEqual(readDismissedVoiceHints(storage), []);

  // 官方小智：无法自动判断是否配通，默认显示，点 × 后记住
  const official = voiceDeviceHint({ mode: "official", dismissed: [] });
  assert.equal(official.dismissKey, "ota_official");
  assert.ok(official.text.length > 0);
  const dismissed = dismissVoiceHint([], official.dismissKey, storage);
  assert.deepEqual(readDismissedVoiceHints(storage), ["ota_official"]);
  assert.equal(voiceDeviceHint({ mode: "official", dismissed }), null, "关掉后不再显示");

  // MOSS 内置服务：跟着三步配通清单走，没配通就一直在（没有 ×），全部完成自动消失；不受官方提示的关闭记录影响
  const builtin = voiceDeviceHint({ mode: "builtin", checklist: { visible: true, steps: [] }, dismissed });
  assert.equal(builtin.dismissKey, "", "没配通时不能关掉");
  assert.notEqual(builtin.text, official.text);
  assert.equal(voiceDeviceHint({ mode: "builtin", checklist: { visible: false, steps: [] }, dismissed: [] }), null, "配通后自动消失");
  assert.equal(voiceDeviceHint({ mode: "builtin", checklist: null, dismissed: [] }), null, "状态还没读到时不抢先显示");

  const throwingStorage = {
    getItem() {
      throw new Error("SecurityError");
    },
    setItem() {
      throw new Error("SecurityError");
    },
  };
  assert.deepEqual(readDismissedVoiceHints(throwingStorage), []);
  assert.deepEqual(dismissVoiceHint([], "ota_official", throwingStorage), ["ota_official"]);
});

test("n247：顶栏待办只有一个，克隆加载失败优先于「还差 N 步」，都配好后为空", () => {
  const unready = builtinSetupChecklist("builtin", {
    running: false,
    mode: "echo",
    registry_bindings: {},
    local: { settings: {}, models: [] },
    devices: [],
  });
  const steps = voiceTopbarTodo({ checklist: unready });
  assert.equal(steps.text, "还差 3 步");
  assert.equal(steps.tone, "warn");
  assert.equal(steps.target, "voice-builtin-checklist");
  for (const step of unready.steps) assert.ok(steps.title.includes(step.label), `悬停说明列出「${step.label}」`);

  const oneLeft = { visible: true, steps: unready.steps.map((step, i) => ({ ...step, done: i < 2 })) };
  const last = voiceTopbarTodo({ checklist: oneLeft });
  assert.equal(last.text, "还差 1 步");
  assert.ok(!last.title.includes(unready.steps[0].label), "已完成的步骤不列进待办");

  const failed = voiceTopbarTodo({ checklist: unready, cloneNotice: { state: "failed", text: "克隆模型加载失败：显存不足" } });
  assert.deepEqual(failed, {
    tone: "bad",
    text: "声音克隆加载失败",
    title: "克隆模型加载失败：显存不足",
    target: "voice-clone-load-status",
  });
  assert.equal(voiceTopbarTodo({ checklist: oneLeft, cloneNotice: { state: "loading", text: "加载中" } }).text, "还差 1 步", "只是在加载不算失败");
  assert.equal(voiceTopbarTodo({ checklist: { ...oneLeft, visible: false } }), null);
  assert.equal(voiceTopbarTodo({}), null, "官方小智或状态未返回时没有待办");
});

test("n159 语音链路测速统一：大白话一位小数文案、服务摘要单处展示与禁统计术语", async () => {
  assert.equal(voiceTurnLatencyText(1234), "说完到出声 1.2 秒");
  assert.equal(voiceTurnLatencyText(850), "说完到出声 0.9 秒");
  assert.equal(voiceTurnLatencyText(0), "说完到出声 0.0 秒");
  assert.equal(voiceTurnLatencyText(null), "", "未出声轮次为 null 时不显示 0.0 秒");
  assert.equal(voiceTurnLatencyText(undefined), "");
  assert.equal(voiceTurnLatencyText(Number.NaN), "");
  assert.equal(voiceTurnLatencyText(-10), "");
  assert.equal(VOICE_TURN_LATENCY_HINT, "从你说完到小智开始出声");

  assert.equal(voiceLatencySummaryView(null), null);
  assert.equal(
    voiceLatencySummaryView({
      latency_summary: { window: 20, sample_count: 0, latest_ms: null, median_ms: null, p90_ms: null },
    }),
    null,
  );
  const summaryView = voiceLatencySummaryView({
    latency_summary: {
      window: 20,
      sample_count: 8,
      latest_ms: 860,
      median_ms: 1240,
      p90_ms: 1620,
    },
  });
  assert.equal(summaryView.shortText, "小智开口约 1.2 秒");
  assert.equal(summaryView.hintText, "最近 8 轮的一般水平：从你说完到小智开始出声");
  assert.equal(summaryView.medianMs, 1240);
  assert.equal(summaryView.p90Ms, 1620);

  // SSR 渲染核验：仅在 BuiltinServicePanel 折叠摘要显示最近轮次一般水平，对话记录与计时列表显示一位小数，全界面不含“中位/P90/首帧/VAD”
  const [server, React, { renderToStaticMarkup }] = await Promise.all([
    getViteSsrServer(),
    import("react"),
    import("react-dom/server"),
  ]);
  const prevWindow = globalThis.window;
  globalThis.window = {
    location: { origin: "http://127.0.0.1:18888" },
    addEventListener() {},
    removeEventListener() {},
  };
  try {
    const [{ LiveDebugTraces }, { BuiltinServicePanel }, { BuiltinModelGroups }] = await Promise.all([
      server.ssrLoadModule("/src/features/voice/builtin/LiveDebugTraces.jsx"),
      server.ssrLoadModule("/src/features/voice/builtin/BuiltinServicePanel.jsx"),
      server.ssrLoadModule("/src/features/voice/builtin/BuiltinModelGroups.jsx"),
    ]);
    const status = {
      running: true,
      mode: "chat",
      ws_port: 8000,
      http_port: 8003,
      ota_url: "http://moss.local:8003/xiaozhi/ota/",
      sessions: [],
      devices: [],
      debug_enabled: true,
      latency_summary: {
        window: 20,
        sample_count: 6,
        latest_ms: 850,
        median_ms: 1240,
        p90_ms: 1480,
      },
      debug_traces: [
        {
          id: 1,
          turn: 1,
          session_id: "s-1",
          device_id: "dev-1",
          at: 1_790_000_001,
          raw_asr: "你好",
          corrected_asr: "你好",
          tools: [],
          reply: "我在待命。",
          spoken: "我在待命。",
          outcome: "done",
          voice_to_voice_ms: 850,
        },
        {
          id: 2,
          turn: 2,
          session_id: "s-1",
          device_id: "dev-1",
          at: 1_790_000_010,
          raw_asr: "嗯",
          corrected_asr: "嗯",
          tools: [],
          reply: "",
          spoken: "",
          outcome: "ignored",
          voice_to_voice_ms: null,
        },
      ],
      timings: [
        {
          session_id: "s-1",
          device_id: "dev-1",
          at_ms: 1_790_000_001_000,
          turn: 1,
          outcome: "done",
          voice_to_voice_ms: 850,
          models: ["qwen-asr", "qwen-llm", "qwen-tts"],
          stages: { recording_start: 0, vad_start: 120, vad_end: 800, first_audio_frame: 1650, turn_end: 2500 },
          tools: [],
        },
      ],
      registry_bindings: {
        voice_asr: { binding_mode: "registry_ref", valid: true, model_id: "asr-1" },
        voice_llm: { binding_mode: "registry_ref", valid: true, model_id: "llm-1" },
        voice_tts: { binding_mode: "registry_ref", valid: true, model_id: "tts-1", voice: "alloy" },
      },
      local: {
        settings: { vad: false, asr: false, tts: false, jev_filter_enabled: false },
        models: [],
      },
    };
    const tracesHtml = renderToStaticMarkup(
      React.createElement(LiveDebugTraces, { builtin: { status } }),
    );
    assert.match(tracesHtml, /title="从你说完到小智开始出声"[^>]*>说完到出声 0\.9 秒/, "对话记录与计时列表显示一位小数与大白话提示");
    assert.doesNotMatch(tracesHtml, /说完到出声 0\.0 秒/, "未出声轮次绝不显示 0.0 秒");
    assert.doesNotMatch(tracesHtml, /小智开口约|最近 6 轮/, "对话记录分组摘要不重复显示最近轮次汇总");

    const serviceHtml = renderToStaticMarkup(
      React.createElement(BuiltinServicePanel, { builtin: { status, busy: false, act() {} } }),
    );
    assert.match(
      serviceHtml,
      /data-voice-group-summary="true">运行中 · 对话模式 · 0 台在线 · <span title="最近 6 轮的一般水平：从你说完到小智开始出声">小智开口约 1\.2 秒<\/span>/,
      "最近轮次汇总只在服务面板折叠摘要行显示",
    );
    assert.doesNotMatch(serviceHtml, /voice-service-latency-summary/, "不保留重复胶囊");

    const modelsHtml = renderToStaticMarkup(
      React.createElement(BuiltinModelGroups, {
        builtin: { status, busy: false, setBusy() {}, setStatus() {} },
      }),
    );
    assert.doesNotMatch(modelsHtml, /voice-builtin-latency-summary|小智开口约/, "「对话流程」旁不再重复显示汇总胶囊");

    for (const html of [tracesHtml, serviceHtml, modelsHtml]) {
      assert.doesNotMatch(html, /中位|P90|首帧|VAD/, "界面不出现统计或协议术语");
    }

    // n173：「实际播报：未播出声音」仅在 audio_expected === true 且有回复、spoken 为空、非点歌/打断时显示；
    // 静音待机（audio_expected: false）与 2026-11-12 前缺字段的旧记录（undefined / null）一律不显示。
    assert.equal(
      isVoiceTurnUnspoken({ audio_expected: true, reply: "下午两点。", spoken: "", outcome: "tts_failed" }),
      true,
      "本应出声却未播出 → 显示",
    );
    assert.equal(
      isVoiceTurnUnspoken({ audio_expected: true, reply: "下午两点。", spoken: "", outcome: "done" }),
      true,
      "本应出声但 spoken 为空 → 显示",
    );
    assert.equal(
      isVoiceTurnUnspoken({ audio_expected: true, reply: "下午两点。", spoken: "下午两点。", outcome: "done" }),
      false,
      "已播出声音 → 不显示",
    );
    assert.equal(
      isVoiceTurnUnspoken({ audio_expected: true, reply: "[播放本地音乐] 晴天", spoken: "", outcome: "music_started" }),
      false,
      "点歌轮次 → 不显示",
    );
    assert.equal(
      isVoiceTurnUnspoken({ audio_expected: true, reply: "刚开口被打断", spoken: "", outcome: "interrupted" }),
      false,
      "中途打断 → 不显示",
    );
    assert.equal(
      isVoiceTurnUnspoken({ audio_expected: false, reply: "好的，已记录。", spoken: "", outcome: "done" }),
      false,
      "静音待机（audio_expected: false） → 不显示",
    );
    assert.equal(
      isVoiceTurnUnspoken({ audio_expected: false, reply: "合成失败了。", spoken: "", outcome: "tts_failed" }),
      false,
      "静音待机即便合成失败也不标未播出声音",
    );
    assert.equal(
      isVoiceTurnUnspoken({ reply: "早期旧记录回复", spoken: "", outcome: "done" }),
      false,
      "旧记录缺失 audio_expected → 不显示",
    );
    assert.equal(
      isVoiceTurnUnspoken({ audio_expected: null, reply: "迁移后旧行回复", spoken: "", outcome: "done" }),
      false,
      "迁移旧行 audio_expected: null → 不显示",
    );

    const mixedUnspokenHtml = renderToStaticMarkup(
      React.createElement(LiveDebugTraces, {
        builtin: {
          status: {
            ...status,
            debug_traces: [
              {
                id: 11,
                turn: 3,
                session_id: "s-live",
                device_id: "dev-1",
                at: 1_790_000_030,
                raw_asr: "现在几点",
                corrected_asr: "现在几点",
                tools: [],
                reply: "下午两点。",
                spoken: "",
                outcome: "tts_failed",
                audio_expected: true,
              },
              {
                id: 10,
                turn: 2,
                session_id: "s-silent",
                device_id: "dev-1",
                at: 1_790_000_020,
                raw_asr: "待机注入",
                corrected_asr: "待机注入",
                tools: [],
                reply: "好的，已记录。",
                spoken: "",
                outcome: "done",
                simulated: true,
                audio_expected: false,
              },
              {
                id: 9,
                turn: 1,
                session_id: "s-legacy",
                device_id: "dev-1",
                at: 1_788_000_000,
                raw_asr: "早期问题",
                corrected_asr: "早期问题",
                tools: [],
                reply: "早期未记 spoken 的回复",
                spoken: "",
                outcome: "done",
              },
            ],
          },
        },
      }),
    );
    assert.equal(
      (mixedUnspokenHtml.match(/data-unspoken-warning/g) || []).length,
      1,
      "三条无 spoken 记录中只有 audio_expected === true 的第 3 轮渲染未播出声音警告",
    );

    const { voicePromptCacheHitText } = await server.ssrLoadModule("/src/voiceState/diagnostics.js");
    assert.equal(
      voicePromptCacheHitText(1450, 1234),
      "提示词缓存命中 85%（1,234 / 1,450）",
    );
    assert.equal(
      voicePromptCacheHitText(1200, 0),
      "提示词缓存命中 0%（0 / 1,200）",
    );
    assert.equal(
      voicePromptCacheHitText(980, 980),
      "提示词缓存命中 100%（980 / 980）",
    );
    assert.equal(voicePromptCacheHitText(1450, null), "", "无缓存命中字段时记为未知不显示");
    assert.equal(voicePromptCacheHitText(null, null), "", "无 usage 时不显示");
    assert.equal(voicePromptCacheHitText(0, 0), "", "分母为 0 时不显示");
    assert.equal(voicePromptCacheHitText(1450, undefined), "");

    const cacheHtml = renderToStaticMarkup(
      React.createElement(LiveDebugTraces, {
        active: true,
        builtin: {
          status: {
            running: true,
            debug_enabled: true,
            process_trace_enabled: false,
            devices: [],
            timings: [],
            debug_traces: [
              {
                id: 21,
                turn: 2,
                session_id: "s-cache",
                device_id: "dev-1",
                at: 1_790_000_100,
                raw_asr: "继续",
                corrected_asr: "继续",
                tools: [],
                reply: "好的。",
                spoken: "好的。",
                outcome: "done",
                voice_to_voice_ms: 860,
                audio_expected: true,
                prompt_tokens: 1450,
                cached_prompt_tokens: 1234,
              },
              {
                id: 20,
                turn: 1,
                session_id: "s-cache",
                device_id: "dev-1",
                at: 1_790_000_050,
                raw_asr: "你好",
                corrected_asr: "你好",
                tools: [],
                reply: "你好。",
                spoken: "你好。",
                outcome: "done",
                voice_to_voice_ms: 920,
                audio_expected: true,
                prompt_tokens: 800,
                cached_prompt_tokens: null,
              },
            ],
          },
        },
      }),
    );
    assert.match(cacheHtml, /说完到出声 0\.9 秒/);
    assert.match(cacheHtml, /提示词缓存命中 85%（1,234 \/ 1,450）/);
    assert.equal(
      (cacheHtml.match(/data-prompt-cache-hit/g) || []).length,
      1,
      "只有返回了有效缓存命中数的轮次显示小字，未知轮次不显示",
    );
  } finally {
    globalThis.window = prevWindow;
  }
});

test("站点数据被禁用：取 localStorage 就抛 SecurityError 时，提示关闭记录退回空表且仍可关闭", () => {
  const prev = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    get() {
      throw new DOMException("denied", "SecurityError");
    },
  });
  try {
    assert.deepEqual(readDismissedVoiceHints(), []);
    assert.deepEqual(dismissVoiceHint([], "ota_official"), ["ota_official"]);
  } finally {
    if (prev) Object.defineProperty(globalThis, "localStorage", prev);
    else delete globalThis.localStorage;
  }
});

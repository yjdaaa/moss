/**
 * VC4 / VD4 / VD6 语音中心“AI 联调与测试”状态清单与一键提示词生成纯逻辑（不依赖 React，便于单测）。
 * 严禁在输出中包含任何调试令牌、API 密钥、设备 token、IP 地址或本机绝对路径。
 */

import { debugInjectStateView } from "./devices.js";

/** 与 `scripts/voice-bench/asr-bench.mjs` 的 `LOCAL_ASR_CATALOG` 对齐的本地识别模型 ID 清单（传给 `--models` 可只测已安装本地模型、跳过计费云端模型）。 */
export const LOCAL_ASR_BENCH_MODEL_IDS = [
  "sense_voice",
  "sense_voice_2025",
  "x_asr_streaming",
  "paraformer_streaming",
  "qwen3_asr_0_6b",
  "firered_asr2_ctc",
];

/** n151 真实对话问题标记类型清单（与后端 `VALID_ISSUE_TYPES` 及 `regression-replay.mjs` 对齐）。 */
export const TRACE_ISSUE_TYPES = [
  { key: "asr_wrong", label: "识别错了", hint: "听错词、漏字或数字术语不对" },
  { key: "reply_or_action_wrong", label: "回答或动作不对", hint: "回复内容、路由或工具调用不对" },
  { key: "premature_interrupt", label: "没说完就抢答", hint: "还没说完就被判停抢答或吞字" },
  { key: "no_reply", label: "没出声 / 没回应", hint: "该回答却没有声音或没有回复（选它会自动把“是否应答”设为应该回答）" },
  { key: "false_trigger", label: "不该回却回了", hint: "电视声、跟别人说话时插嘴（选它会自动把“是否应答”设为不应回答）" },
  { key: "too_slow", label: "反应太慢", hint: "等很久才回答（选它会自动填时延上限 3000 ms，可改）" },
  { key: "cannot_interrupt", label: "插话打断不了", hint: "它说话时插话或喊停，它不停" },
  { key: "voice_wrong", label: "声音不对", hint: "音色突切、语速忽快忽慢或卡顿" },
  { key: "other", label: "其他", hint: "上面都不像：用一句话写清楚，标签直接显示你的原话" },
];

export function traceIssueTypeLabel(type) {
  const found = TRACE_ISSUE_TYPES.find((item) => item.key === type);
  return found ? found.label : String(type || "其他");
}

/**
 * n153 按用户原话自动归类：只在本地做关键词匹配（不调模型），按顺序取第一个命中的类型，都不像返回空串。
 * 顺序有讲究：“没叫它却回了”先判不该回，“喊停它不停”先判打断不了，再判没出声。
 */
const ISSUE_TYPE_KEYWORDS = [
  ["false_trigger", /不该回|不该说话|不该答|不该理|插嘴|没叫它|没叫他|没喊它|没跟它说|电视|跟别人说|误唤醒|自己醒|乱回应|自言自语/],
  ["cannot_interrupt", /打断不了|打不断|停不下|停不了|喊停.*(没|不)|叫停.*(没|不)|插话.*(没用|不管用|不停)|说个不停/],
  ["premature_interrupt", /没说完|抢答|抢话|吞字|话还没|说一半就/],
  ["no_reply", /不出声|没出声|没声音|没有声音|声音都没|不说话|没说话|没反应|没有反应|反应都没|没回应|没有回应|没回答|没有回答|不回答|不理我|没理我|没动静|哑/],
  ["too_slow", /太慢|好慢|很慢|有点慢|反应慢|回得慢|等了|等半天|半天|好久|很久|延迟|迟迟/],
  ["asr_wrong", /听错|识别错|认错|听成|听岔|错字|漏字|没听清|听不清|听不懂|识别成|识别不对/],
  ["voice_wrong", /音色|语速|声音变|声音怪|变声|忽快忽慢|卡顿|结巴|断断续续|破音|口音/],
  ["reply_or_action_wrong", /答错|回答不对|回答错|答非所问|没执行|没去做|做错|动作不对|调错|乱说|胡说|说错/],
];

export function inferIssueTypeFromNote(note) {
  const text = String(note || "").replace(/\s+/g, "");
  if (!text) return "";
  for (const [key, pattern] of ISSUE_TYPE_KEYWORDS) {
    if (pattern.test(text)) return key;
  }
  return "";
}

/** 原话摘要：取第一句（遇句号、问号、感叹号、分号、换行即止），超过 maxChars 截断加省略号。 */
export function issueNoteExcerpt(note, maxChars = 18) {
  const first = String(note || "").trim().split(/[。！？!?；;\n]/)[0].trim();
  const chars = Array.from(first);
  return chars.length > maxChars ? `${chars.slice(0, maxChars).join("")}…` : first;
}

/** 问题胶囊上的文字：预设类型显示类型名；“其他”带原话摘要，让没对上预设的问题也一眼能看懂。 */
export function traceIssueDisplayLabel(issue) {
  const label = traceIssueTypeLabel(issue?.type);
  const excerpt = issue?.type === "other" ? issueNoteExcerpt(issue?.note) : "";
  return excerpt ? `${label} · ${excerpt}` : label;
}

/** n151 汇总本机回归集条数与最近一次回放通过数（无音频、无绝对路径）。 */
export function regressionSummaryView(status) {
  const reg =
    status?.regression && typeof status.regression === "object" ? status.regression : null;
  const totalCases = Math.max(0, Number(reg?.total_cases) || 0);
  const passedCount = Math.max(0, Number(reg?.passed_count) || 0);
  const failedCount = Math.max(0, Number(reg?.failed_count) || 0);
  const untestedCount = Math.max(
    0,
    Number.isFinite(Number(reg?.untested_count))
      ? Number(reg.untested_count)
      : Math.max(0, totalCases - passedCount - failedCount),
  );
  const checkedCount = passedCount + failedCount;
  const lastRunAtMs =
    Number.isFinite(Number(reg?.last_run_at_ms)) && Number(reg.last_run_at_ms) > 0
      ? Number(reg.last_run_at_ms)
      : null;

  let statusText = "暂无用例";
  let fixHint =
    "平时和小智说话发现不对，在下方「对话记录与排障」点“这轮有问题”即自动收入回归集。";
  if (totalCases > 0 && checkedCount > 0) {
    statusText = `共 ${totalCases} 条 · 最近通过 ${passedCount} / ${checkedCount}`;
    fixHint =
      failedCount > 0
        ? `仍有 ${failedCount} 条未通过，点下方“分析我标记的真实对话”让 AI 排查并复测。`
        : "最近一次回放全部通过；新增问题标注后可随时再次回放回归集。";
  } else if (totalCases > 0) {
    statusText = `共 ${totalCases} 条 · 尚未回放`;
    fixHint = "已收入真实问题录音，复制下方提示词发给 AI 分析修复或直接回放。";
  }

  return {
    dirRel: String(reg?.dir_rel || "voice-bench/regression"),
    totalCases,
    passedCount,
    failedCount,
    untestedCount,
    checkedCount,
    lastRunAtMs,
    statusText,
    fixHint,
    warn: failedCount > 0,
  };
}

function resolveLocalAsrBenchModelsArg(status) {
  const localModels = Array.isArray(status?.local?.models) ? status.local.models : [];
  const installedIds = localModels
    .filter((m) => m?.kind === "asr" && m?.installed === true && LOCAL_ASR_BENCH_MODEL_IDS.includes(m?.id))
    .map((m) => m.id);
  const chosen = installedIds.length > 0 ? installedIds : LOCAL_ASR_BENCH_MODEL_IDS;
  return chosen.join(",");
}

function summarizeBenchRecordingCoverage(benchRec, corpusCount) {
  if (!benchRec || typeof benchRec !== "object") {
    return {
      standardRecordedCount: null,
      onlineSampleCount: null,
      userSpeakers: [],
      wakeWordRecorded: false,
      wakeWordOnlineMatched: false,
      wakeWordReady: false,
      staleCount: 0,
    };
  }
  const speakers = Array.isArray(benchRec.speakers) ? benchRec.speakers : [];
  const userSpeakers = speakers.filter((s) => {
    const name = String(s?.speaker || "").trim().toLowerCase();
    const dir = String(s?.speaker_dir || "").trim().toLowerCase();
    return name !== "online" && dir !== "online";
  });
  const totalRecordings = Number.isFinite(Number(benchRec.total_recordings))
    ? Math.max(0, Number(benchRec.total_recordings))
    : null;
  const completeSpeakerCount = Number.isFinite(Number(benchRec.complete_speaker_count))
    ? Math.max(0, Number(benchRec.complete_speaker_count))
    : 0;

  let standardRecordedCount = null;
  if (Number.isFinite(benchRec.standard_recorded_count)) {
    standardRecordedCount = Math.min(corpusCount, Math.max(0, Number(benchRec.standard_recorded_count)));
  } else if (userSpeakers.length > 0) {
    standardRecordedCount = Math.min(
      corpusCount,
      Math.max(0, ...userSpeakers.map((s) => Number(s?.recorded_count) || 0)),
    );
  } else if (completeSpeakerCount > 0) {
    standardRecordedCount = corpusCount;
  } else if (totalRecordings === 0) {
    standardRecordedCount = 0;
  }

  let onlineSampleCount = null;
  if (Number.isFinite(benchRec.online_count)) {
    onlineSampleCount = Math.max(0, Number(benchRec.online_count));
  } else if (totalRecordings === 0) {
    onlineSampleCount = 0;
  } else if (
    totalRecordings !== null &&
    completeSpeakerCount > 0 &&
    totalRecordings === completeSpeakerCount * corpusCount
  ) {
    onlineSampleCount = 0;
  }

  const wakeWordRecorded = benchRec.wake_word_recorded === true;
  const wakeWordOnlineMatched = benchRec.wake_word_online_matched === true;
  const wakeWordReady = wakeWordRecorded || wakeWordOnlineMatched;
  const speakerStaleSum = userSpeakers.reduce(
    (sum, s) => sum + Math.max(0, Number(s?.stale_count) || 0),
    0,
  );
  const topStale = Number.isFinite(Number(benchRec.stale_recordings_count))
    ? Math.max(0, Number(benchRec.stale_recordings_count))
    : Number.isFinite(Number(benchRec.stale_count))
      ? Math.max(0, Number(benchRec.stale_count))
      : 0;
  const staleCount = Math.max(topStale, speakerStaleSum);

  return {
    standardRecordedCount,
    onlineSampleCount,
    userSpeakers,
    wakeWordRecorded,
    wakeWordOnlineMatched,
    wakeWordReady,
    staleCount,
  };
}

function sanitizeDeviceIdForPrompt(raw) {
  const s = String(raw || "").trim();
  if (!s || s.length > 64) return "";
  if (/[^A-Za-z0-9:_-]/.test(s)) return "";
  return s;
}

function stripSecretsAndPaths(text) {
  return String(text ?? "")
    .replace(/\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{6,}/gi, "$1 [REDACTED]")
    .replace(/\b(?:sk|rk|pk)-[A-Za-z0-9_-]{16,}\b/g, "[REDACTED]")
    .replace(/(?:\/Users|\/home|\/var\/folders|\/private\/var|\/tmp)\/[^\s"'<>`,;)\]]+/g, "<path>")
    .replace(/\b[A-Za-z]:\\(?:Users|Documents and Settings|ProgramData|Temp|Windows)[^\s"'<>`,;)\]]*/gi, "<path>");
}

/** 4 种对话/过程记录音源标签（供对话记录与排障、过程记录及离线识别测评统一展示）。 */
export const VOICE_INPUT_SOURCE_LABELS = {
  live_mic: { text: "小智实时说话", tone: "ok" },
  e2e_playback: { text: "整体测试外放录音", tone: "warn" },
  digital_inject: { text: "数字录音直通", tone: "info" },
  text_inject: { text: "文字直通（无音频）", tone: "off" },
};

export function voiceInputSourceView(trace) {
  const raw = String(trace?.input_source || "").trim();
  if (raw && Object.hasOwn(VOICE_INPUT_SOURCE_LABELS, raw)) {
    return { key: raw, ...VOICE_INPUT_SOURCE_LABELS[raw] };
  }
  if (trace?.bench_window) {
    return { key: "e2e_playback", ...VOICE_INPUT_SOURCE_LABELS.e2e_playback };
  }
  if (trace?.simulated) {
    return { key: "text_inject", ...VOICE_INPUT_SOURCE_LABELS.text_inject };
  }
  return { key: "live_mic", ...VOICE_INPUT_SOURCE_LABELS.live_mic };
}

/** 汇总本机联调就绪状态清单：主区聚焦 3 项必要状态（联调开关、小智在线、回归集条数与最近通过数），同时保留外放素材统计供高级分组使用。 */
export function aiBenchChecklistView(status) {
  const debugInject = debugInjectStateView(status);
  const sessions = Array.isArray(status?.sessions) ? status.sessions : [];
  const onlineDevices = sessions
    .map((s) => sanitizeDeviceIdForPrompt(s?.device_id))
    .filter(Boolean);
  const activeBenchWindows = sessions
    .filter((s) => s?.bench_window?.active === true)
    .map((s) => ({
      device_id: sanitizeDeviceIdForPrompt(s.device_id),
      max_minutes: Number(s.bench_window.max_minutes) || 30,
      expires_at: Number(s.bench_window.expires_at) || 0,
    }))
    .filter((w) => w.device_id);

  const corpusEnabled = status?.process_trace_enabled === true;
  const traces = Array.isArray(status?.debug_traces) ? status.debug_traces : [];
  const labeledCount = traces.filter((t) => Boolean(t?.has_audio && t?.reference_text)).length;
  const markedIssueCount = traces.filter((t) => Boolean(t?.issue && typeof t.issue === "object")).length;
  const totalCorpusCount = traces.filter((t) => Boolean(t?.has_audio)).length;
  const regression = regressionSummaryView(status);

  const benchRec =
    status?.bench_recordings && typeof status.bench_recordings === "object"
      ? status.bench_recordings
      : null;
  const corpusCount = Number(benchRec?.corpus_count) || 13;
  const totalRecordings = Number(benchRec?.total_recordings) || 0;
  const speakerCount = Number(benchRec?.speaker_count) || 0;
  const completeSpeakerCount = Number(benchRec?.complete_speaker_count) || 0;
  const benchSpeakers = Array.isArray(benchRec?.speakers) ? benchRec.speakers : [];
  const recordingsReady = completeSpeakerCount > 0;
  const coverage = summarizeBenchRecordingCoverage(benchRec, corpusCount);
  const { wakeWordRecorded, wakeWordOnlineMatched, wakeWordReady, staleCount } = coverage;
  const wakeStatusPart = wakeWordReady ? "唤醒词已就绪" : "唤醒词未录";
  const recordingsBaseStatus = recordingsReady
    ? `${completeSpeakerCount} 位说话人已录齐`
    : totalRecordings > 0
      ? `已缓存 ${totalRecordings} 条`
      : "按需准备";
  const recordingsStatusText = [
    recordingsBaseStatus,
    wakeStatusPart,
    staleCount > 0 ? `${staleCount} 句需重录` : "",
  ]
    .filter(Boolean)
    .join(" · ");
  const staleHintPrefix = staleCount > 0 ? `有 ${staleCount} 句句子已更新，请重录。` : "";
  const recordingsFixHint = wakeWordReady
    ? staleCount > 0
      ? `${staleHintPrefix}${wakeWordRecorded ? "唤醒词录音已就绪" : "网上样本已匹配当前唤醒词"}；网上能找到就不用你录，展开下方录音台可重录或补录。`
      : `${wakeWordRecorded ? "唤醒词录音已就绪" : "网上样本已匹配当前唤醒词"}，每次测试直接复用本机缓存的真人语音；网上能找到就不用你录，想补录可展开下方录音台。`
    : `${staleHintPrefix}网上能找到就不用你录；唤醒词找不到时请录一次，长期复用。需要测工作室术语也可展开下方自行录制。`;

  const items = [
    {
      key: "debug_inject",
      label: "允许 AI 联调开关",
      ok: debugInject.enabled,
      statusText: debugInject.enabled
        ? debugInject.port
          ? `已开启（127.0.0.1:${debugInject.port}）`
          : "已开启（等待服务启动）"
        : "未开启",
      fixHint: debugInject.enabled
        ? "已就绪；仅限本机 127.0.0.1，24 小时或关闭开关自动失效。"
        : "打开右侧开关允许本机联调脚本连接（仅限 127.0.0.1，24 小时自动关，测试期间锁死激光动作）。",
      goto: { tab: "records", group: "ai-bench-hub", target: "voice-debug-inject-switch" },
    },
    {
      key: "online_device",
      label: "小智连接状态",
      ok: onlineDevices.length > 0,
      statusText: onlineDevices.length > 0 ? `${onlineDevices.length} 台在线` : "无在线设备",
      fixHint:
        onlineDevices.length > 0
          ? "已连上小智，回放回归集走数字注入（不需要出声），自动锁死物理动作。"
          : "端到端回放需 1 台小智在线；不连小智也能用 --asr-only 核查识别层。",
      goto: { tab: "devices", group: "builtin-devices" },
    },
    {
      key: "regression",
      label: "问题回归集",
      ok: regression.totalCases > 0 && regression.failedCount === 0,
      warn: regression.warn,
      statusText: regression.statusText,
      fixHint: regression.fixHint,
      goto: { tab: "records", group: "live-debug-traces", target: "voice-live-debug" },
    },
  ];

  const recordingsSummaryItem = {
    key: "bench_recordings",
    label: "测试真人语音素材",
    ok: recordingsReady,
    warn: staleCount > 0,
    statusText: recordingsStatusText,
    fixHint: recordingsFixHint,
    goto: { tab: "records", group: "ai-bench-hub", target: "voice-bench-recordings-box" },
  };

  return {
    items,
    recordingsSummaryItem,
    readyCount: items.filter((item) => item.ok).length,
    totalCount: items.length,
    debugEnabled: debugInject.enabled,
    onlineDevices,
    activeBenchWindows,
    corpusEnabled,
    totalCorpusCount,
    labeledCount,
    markedIssueCount,
    regression,
    corpusCount,
    totalRecordings,
    speakerCount,
    completeSpeakerCount,
    benchSpeakers,
    recordingsReady,
    wakeWordRecorded,
    wakeWordOnlineMatched,
    wakeWordReady,
    staleRecordingsCount: staleCount,
    standardRecordedCount: coverage.standardRecordedCount,
    onlineSampleCount: coverage.onlineSampleCount,
  };
}

/**
 * 根据本机实时状态生成可直接粘贴给 Claude / Codex / agy 的联调提示词。
 * `kind`:
 * - `"analyze_issues"`（n151 主推：分析我标记的真实对话、对症最小修改并用回归集回放验证）
 * - `"replay_regression"`（n151：只回放回归集与汇报，不改代码）
 * - `"e2e"`（高级：外放全链路自动联调）
 * - `"text"`（文字直通）
 * - `"asr"`（离线识别测评）
 * 严禁包含任何令牌原文、API 密钥、设备 token 或本机绝对路径。
 */
export function buildAiBenchPrompt(status, kind = "analyze_issues", options = {}) {
  const view = aiBenchChecklistView(status);
  const targetArg = view.onlineDevices.length === 1 ? ` --device ${view.onlineDevices[0]}` : "";
  const compareDigital = Boolean(options?.compareDigital);
  const rawNoise = String(options?.noise || "").trim();
  const noiseArg = ["fan", "pump", "burst"].includes(rawNoise) ? ` --noise ${rawNoise} --noise-gain 0.22` : "";
  const digitalArg = compareDigital ? " --compare-digital" : "";
  const rawSpeaker = String(options?.speaker || "").trim();
  const safeSpeaker =
    rawSpeaker && rawSpeaker.length <= 32 && !/["'`\\/\r\n]/.test(rawSpeaker) && !rawSpeaker.includes("..")
      ? /\s/.test(rawSpeaker)
        ? ` --speaker "${rawSpeaker}"`
        : ` --speaker ${rawSpeaker}`
      : "";

  const debugStateText = view.debugEnabled
    ? "已开启"
    : "未开启（需用户在「语音中心 › 记录与诊断 › AI 联调与测试」开启）";
  const deviceStateText =
    view.onlineDevices.length === 0
      ? "暂无在线小智（端到端回放需 1 台小智在线；离线仅测识别层可用 --asr-only）"
      : `已有 ${view.onlineDevices.length} 台小智在线（${view.onlineDevices.join(", ")}）`;
  const regressionStateText =
    view.regression.totalCases > 0
      ? view.regression.checkedCount > 0
        ? `回归集 ${view.regression.totalCases} 条（最近通过 ${view.regression.passedCount} / ${view.regression.checkedCount}，未测 ${view.regression.untestedCount} 条）`
        : `回归集 ${view.regression.totalCases} 条（尚未回放）`
      : "回归集暂无用例（需用户在「对话记录与排障」对有录音的问题轮次点“这轮有问题”）";
  const localModelsArg = resolveLocalAsrBenchModelsArg(status);
  const wakePromptText = view.wakeWordRecorded
    ? "唤醒词已录"
    : view.wakeWordOnlineMatched
      ? "唤醒词网上已匹配"
      : "唤醒词未录";

  if (kind === "analyze_issues") {
    const prompt = [
      "# 分析我标记的真实对话并回放验证",
      "",
      "遵守仓库 `AGENTS.md` 与 `docs/developer/safety.md`（含 §4.6 / §4.7 联调与录音隐私边界）。",
      "",
      "## 目标",
      "读取我在「对话记录与排障」标记的真实对话问题与回归集，按问题类型诊断根因、做最小对症修改，并用回归集回放验证修复效果。",
      "",
      "## 前提与范围",
      `- 本机状态：调试注入开关${debugStateText}；${deviceStateText}；${regressionStateText}。`,
      "- 开关由用户操作；缺少标记用例或缺少在线设备时明确说明（无在线小智可先用 `--asr-only` 排查识别层），不让用户手动配合喊唤醒词。",
      "- 范围：只处理小智语音链路（只到“生成预览”），不要测试激光雕刻机（不跑 `scripts/laser-bench/*`、不开空跑模式）。",
      "",
      "## 读取问题与回放工具",
      "- 问题数据：读取 `<runtime>/voice-bench/regression/<case-id>/case.json`、`<runtime>/logs/process-trace/<date>/voice-files/*.label.json`（含 `issue` 字段）及同日 `timeline.jsonl` / 调试接口 `/debug/v1/devices/{id}/turns`。",
      `- 端到端数字注入回放（自动开测试时间窗、不需出声）：\`node scripts/voice-bench/regression-replay.mjs${targetArg}\``,
      `- 无需小智在线仅核查识别层（默认本地，云端 \`--models cloud\` 产生费用需先征得同意）：\`node scripts/voice-bench/regression-replay.mjs --asr-only --models ${localModelsArg}\``,
      "- 归档在 `<runtime>/voice-bench/regression-<run-id>/`，参数与判定规则见 `scripts/voice-bench/README.md`。",
      "",
      "## 流程",
      "如果你支持子代理，按以下角色分工；不支持就由你自己按同样的阶段顺序执行。",
      "1. 诊断（只测不改）：读取标记的问题轮次与过程记录，按类型（识别错了 / 回答或动作不对 / 没说完就抢答 / 没出声或没回应 / 不该回却回了 / 反应太慢 / 插话打断不了 / 声音不对 / 其他；「其他」以用户写的原话为准）归因，出诊断单与证据。",
      "2. 对症修复：一次修一个问题，最小改动并补测试。",
      "3. 独立复测：由未参与修复一方运行 `regression-replay.mjs` 复测；改了 MOSS 本体先跑 `node scripts/verify.mjs --finish` 快更并请用户重启 MOSS、确认调试注入开关仍开再回放（纯脚本或测试改动免快更重启）。变好保留，否则撤回。",
      "4. 提交前审查：未参与修复一方只审 diff，确认后本地提交。",
      "",
      "端到端回放一次只能跑一个，修复排队做；`--asr-only` 可并行。最多 3 轮。",
      "",
      "## 汇报与收尾",
      "- 明确报告修好几条、还剩几条，每条附回放前后证据（期望 vs 实测文字/CER、工具、应答、时延及归档路径）。",
      "- 收尾确认测试时间窗已关闭，并提醒用户关闭“允许本机 AI 调试注入”开关。",
    ].join("\n");
    return stripSecretsAndPaths(prompt);
  }

  if (kind === "replay_regression") {
    const prompt = [
      "# 回放小智语音回归集（只测不改）",
      "",
      "遵守仓库 `AGENTS.md` 与 `docs/developer/safety.md`（含 §4.6 / §4.7 联调安全边界）。",
      "",
      "## 约束",
      "- **只运行回放并汇报结果，禁止修改任何代码、语料、配置或测试**。",
      "- 只测小智语音回归集（测试时间窗锁死物理动作，仅到生成预览），不要测试激光雕刻机（不跑 `scripts/laser-bench/*`、不开空跑）。",
      "",
      "## 本机状态",
      `- 调试注入开关${debugStateText}；${deviceStateText}；${regressionStateText}。`,
      "",
      "## 运行命令",
      `- 在线小智端到端回放（自动开时间窗、不需出声）：\`node scripts/voice-bench/regression-replay.mjs${targetArg}\``,
      `- 无在线小智仅查识别层（默认本地，云端 \`--models cloud\` 产生费用需先征得同意）：\`node scripts/voice-bench/regression-replay.mjs --asr-only --models ${localModelsArg}\``,
      "- 归档在 `<runtime>/voice-bench/regression-<run-id>/`，详细参数见 `scripts/voice-bench/README.md`。",
      "",
      "## 汇报与收尾",
      "- 汇总总条数、通过数、失败数与分类型统计；逐条列出失败用例的期望 vs 实测证据（文字/CER、工具、应答、时延）和归档目录。",
      "- 确认测试时间窗已关闭，提醒用户按需关闭“允许本机 AI 调试注入”开关。",
    ].join("\n");
    return stripSecretsAndPaths(prompt);
  }

  if (kind === "text") {
    const prompt = [
      "# 真小智文字直通联调",
      "",
      "遵守仓库 `AGENTS.md` 与 `docs/developer/safety.md`（含 §4.6 联调安全边界）。",
      "",
      "## 前提",
      `- 本机状态：调试注入开关${debugStateText}；${deviceStateText}；${wakePromptText}。`,
      "- 开关由用户开，待机时脚本用唤醒词录音自动唤醒（缺录音或不能外放时降级仅服务端验证，不让用户手动喊）；预检不满足即暂停。只测语音（仅生成预览），不要测试激光雕刻机（不跑 `scripts/laser-bench/*`、不开空跑）。",
      "",
      "## 运行与归档",
      `- 运行：\`node scripts/voice-bench/live-xiaozhi-debug.mjs${targetArg}\``,
      "- 归档在 `<runtime>/voice-bench/<run-id>/`，详见 `scripts/voice-bench/README.md`。",
      "",
      "## 汇报与收尾",
      "- 汇总路径、耗时、合成降级、工具与门禁及异常项；改动后复测再汇报。",
      "- 收尾提醒用户关闭“允许本机 AI 调试注入”开关。",
    ].join("\n");
    return stripSecretsAndPaths(prompt);
  }

  if (kind === "asr") {
    const corpusLine =
      view.labeledCount > 0
        ? `当前已有 ${view.labeledCount} 条已标注真值的过程记录/识别语料。`
        : "当前尚未检测到已标真值的录音，可先跑整体测试或在「记录与诊断 › 对话记录与排障」确认真值。";
    const prompt = [
      "# 离线识别（ASR）测评与候选审核",
      "",
      "遵守仓库 `AGENTS.md` 与 `docs/developer/safety.md`（含 §4.7 录音隐私与候选边界）。",
      "",
      "## 前提",
      `- ${corpusLine}`,
      "- 本次只做小智语音离线识别测评，不要测试激光雕刻机（不跑 `scripts/laser-bench/*`、不连激光机、不开空跑）。",
      "",
      "## 运行与归档",
      `- 默认先测本地模型：\`node scripts/voice-bench/asr-bench.mjs --models ${localModelsArg} --noise-levels clean,fan,pump\``,
      "- 云端模型（`--models cloud`）会产生调用费用，按需单独跑一轮或先征求用户同意。",
      "- 归档输出在 `<runtime>/voice-bench/asr-<run-id>/`，参数与格式详见 `scripts/voice-bench/README.md`。",
      "",
      "## 汇报",
      "- 汇总按语音来源分组的字错率、命令词召回与误报、最差片段，以及 `suggestions.json` 候选审核意见（候选不自动生效）。",
    ].join("\n");
    return stripSecretsAndPaths(prompt);
  }

  // 主提示词（e2e）：精简为任务特有信息 + 引用项目规范 + 4 角色子代理分工
  const stdText =
    view.standardRecordedCount === null
      ? `未知 / ${view.corpusCount}`
      : `${view.standardRecordedCount} / ${view.corpusCount}`;
  const onlineText =
    view.onlineSampleCount === null ? "未知" : `${view.onlineSampleCount} 条`;
  const stalePromptSuffix = view.staleRecordingsCount > 0 ? `，${view.staleRecordingsCount} 句需重录` : "";
  const materialStatusLine = view.recordingsReady
    ? `标准语料已录 ${stdText} 句（${view.completeSpeakerCount} 位说话人已录齐），网上样本 ${onlineText}，${wakePromptText}${stalePromptSuffix}`
    : `标准语料已录 ${stdText} 句，网上样本 ${onlineText}，${wakePromptText}${stalePromptSuffix}`;

  const rawMaxOnline = options?.maxOnline;
  const maxOnline =
    rawMaxOnline !== undefined && Number.isInteger(Number(rawMaxOnline)) && Number(rawMaxOnline) >= 0
      ? Number(rawMaxOnline)
      : 20;
  const maxOnlineArg = ` --max-online ${maxOnline}`;

  const prompt = [
    "# 真小智语音链路自动联调",
    "",
    "遵守仓库 `AGENTS.md` 与 `docs/developer/safety.md`（含 §4.6 / §4.7 联调安全边界）。",
    "",
    "## 目标",
    "在真小智上自动联调语音链路，找出问题并对症改进。",
    "",
    "## 前提",
    "- 代码同步：先 `git pull`，再跑 `node scripts/verify.mjs --finish` 快更并提示用户重启 MOSS；遇冲突或验证失败即停，汇报失败项和最后 30 行输出。",
    `- 本机状态：调试注入开关${debugStateText}；${deviceStateText}；素材状态：${materialStatusLine}。`,
    "- 开关与小智摆放（30–50 cm）由用户完成；脚本会用唤醒词录音自动唤醒，缺唤醒录音时先找网上真人语音，找不到再请用户在 App「录制测试语料」录一次（长期复用），不让用户每次手动喊；预检不满足时暂停并告知缺少项。",
    "- 范围：只测小智语音（只到“生成预览”），不要测试激光雕刻机（不运行 `scripts/laser-bench/*`、不连激光机、不开激光空跑模式）。",
    "",
    "## 素材",
    "- 优先复用 `<runtime>/voice-bench/recordings/` 下的真人录音缓存。",
    "- 不够时从公开中文真人语音集按许可补充，转 16 kHz 单声道 WAV 放 `recordings/online/`，同名 `.json` 写 `text`、`dataset`、`license`、`source_url`。",
    "- 网上语音不含 13 句标准语料，缺失或过期旧录音句由文字直通覆盖。",
    "",
    "## 工具",
    `- 文字直通（跳过麦克风测后半段）：\`node scripts/voice-bench/live-xiaozhi-debug.mjs${targetArg}\``,
    `- 真机外放全链路（4 环节归因）：\`node scripts/voice-bench/xiaozhi-e2e.mjs${targetArg}${safeSpeaker}${maxOnlineArg} --max-minutes 30${digitalArg}${noiseArg}\``,
    `- 离线识别测评（默认先测本地模型，云端 \`--models cloud\` 会产生费用）：\`node scripts/voice-bench/asr-bench.mjs --models ${localModelsArg} --noise-levels clean,fan,pump\``,
    "- 离线合成横评（默认本地，云端 `--models cloud` 产生费用需先征得用户同意）：`node scripts/voice-bench/tts-bench.mjs`",
    "- 归档在 `<runtime>/voice-bench/`，参数与格式见 `scripts/voice-bench/README.md`。",
    "",
    "## 流程",
    "如果你支持子代理，按以下角色分工；不支持就由你自己按同样的阶段顺序执行。",
    "1. 诊断（只测不改）：跑脚本，按 4 环节排序出诊断单，附证据与怀疑位置。",
    "2. 对症修复：一次修一个问题，最小改动并补测试。",
    "3. 独立复测：由未参与修复的一方重跑；改了 MOSS 本体先跑 `node scripts/verify.mjs --finish` 快更并请用户重启 MOSS，核对调试注入开关仍开再复测（纯脚本或测试改动免快更重启）。变好保留，否则撤回。",
    "4. 提交前审查：未参与修复一方只审 diff，确认后本地提交。",
    "",
    "真机测试一次只能跑一个，修复排队做；离线比较可并行。最多 3 轮。",
    "",
    "## 汇报",
    "- 开头先给出素材覆盖率：标准语料 X / 13 句有真人录音、网上样本 N 条、工作室术语识别是否覆盖（未覆盖建议用户在 App「录制测试语料」录一遍）。",
    "- 附诊断单、每轮改动与指标变化、遗留问题及待确认事项。",
    "",
    "## 收尾",
    "- 确认时间窗已关，提醒用户关闭“允许本机 AI 调试注入”开关（按需关过程记录）。",
  ].join("\n");

  return stripSecretsAndPaths(prompt);
}

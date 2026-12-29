#!/usr/bin/env node
/**
 * n151 真实对话问题回归集回放脚本：
 * - 默认模式：读取 `<runtime>/voice-bench/regression/<case-id>/{audio.wav,case.json}`，
 *   经 `POST /debug/v1/devices/{id}/inject-audio` 注入到在线小智（自动开测试时间窗、
 *   严禁时间窗外注入、用户点击“立即结束测试”即停），逐条判定文字/工具/应答/时延，
 *   写回 `case.json.last_replay` 并输出脱敏归档 `<runtime>/voice-bench/regression-<run-id>/`。
 * - `--asr-only`：无需小智在线或调试令牌，复用 `asr-bench.mjs` 识别器离线跑回归集录音并汇总字错率。
 */

import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  DEFAULT_IDLE_WAIT_MS,
  DEFAULT_POLL_INTERVAL_MS,
  DEFAULT_TURN_TIMEOUT_MS,
  controlBenchWindow,
  debugFetch,
  defaultRuntimeDir,
  formatRunId,
  formatTtsFallbackBrief,
  getTurnDetail,
  listDebugDevices,
  mdCell,
  percentile,
  redactText,
  redactValue,
  registerSignalCleanup,
  resolveDebugConnection,
  resolveProcessTraceDir,
  setProcessTrace,
  sleep,
  sliceProcessTrace,
  writeTimelineFiles,
} from "./bench-common.mjs";
import {
  LOCAL_ASR_CATALOG,
  LocalHelperClient,
  computeCer,
  discoverInstalledLocalModels,
  normalizeForCer,
  parseCloudModelToken,
  prepareCloudAsrRecognizers,
  readWavPcm16,
  resolveHelperExe,
  validateRecognizerOutput,
} from "./asr-bench.mjs";

export const REGRESSION_DIR_REL = "voice-bench/regression";
export const EMPTY_REGRESSION_MESSAGE =
  "回归集为空：请先在 MOSS 桌面端「语音中心 › 记录与诊断 › 对话记录与排障」对保存了录音的问题轮次点击“这轮有问题”标记，标记后会自动加入回归集。";
export const NO_ONLINE_DEVICE_REPLAY_MESSAGE =
  "当前没有在线小智，无法执行端到端数字注入回放。如需不连小智仅核查识别层字错率，可运行：node scripts/voice-bench/regression-replay.mjs --asr-only";

export const ISSUE_TYPE_LABELS = {
  asr_wrong: "识别错了",
  reply_or_action_wrong: "回答或动作不对",
  premature_interrupt: "没说完就抢答",
  voice_wrong: "声音不对",
  no_reply: "没出声 / 没回应",
  false_trigger: "不该回却回了",
  too_slow: "反应太慢",
  cannot_interrupt: "插话打断不了",
  other: "其他",
};

/** “其他”类型带上用户原话摘要（第一句、最多 18 字），与桌面端问题胶囊一致。 */
export function issueTypeLabel(type, note = "") {
  const label = ISSUE_TYPE_LABELS[type] || String(type || "其他");
  if (type !== "other") return label;
  const first = String(note || "").trim().split(/[。！？!?；;\n]/)[0].trim();
  const chars = Array.from(first);
  const excerpt = chars.length > 18 ? `${chars.slice(0, 18).join("")}…` : first;
  return excerpt ? `${label} · ${excerpt}` : label;
}

function isSafeCaseId(raw) {
  const s = String(raw || "").trim();
  if (!s || s.length > 96) return false;
  if (s.startsWith(".") || s.includes("..")) return false;
  return /^[A-Za-z0-9_-]+$/.test(s);
}

function isNonSymlinkFile(filePath) {
  try {
    const st = lstatSync(filePath);
    return !st.isSymbolicLink() && st.isFile();
  } catch {
    return false;
  }
}

function isNonSymlinkDir(dirPath) {
  try {
    const st = lstatSync(dirPath);
    return !st.isSymbolicLink() && st.isDirectory();
  } catch {
    return false;
  }
}

function writeJsonAtomicNoSymlink(filePath, data) {
  if (existsSync(filePath)) {
    const st = lstatSync(filePath);
    if (st.isSymbolicLink() || !st.isFile()) {
      throw new Error(`拒绝覆盖符号链接或非普通文件：${filePath}`);
    }
  }
  const tmpPath = `${filePath}.tmp.${process.pid}.${Date.now()}.${Math.random().toString(16).slice(2, 10)}`;
  writeFileSync(tmpPath, `${JSON.stringify(data, null, 2)}\n`, { encoding: "utf8", mode: 0o600 });
  try {
    chmodSync(tmpPath, 0o600);
  } catch {
    // Windows 忽略 POSIX mode
  }
  renameSync(tmpPath, filePath);
}

/**
 * 扫描回归集目录 `<runtime>/voice-bench/regression/<case-id>/{audio.wav,case.json}`。
 * 自动跳过符号链接、非法目录名与损坏条目，按创建时间升序返回。
 */
export function loadRegressionCases(regressionDir, { caseIds = null } = {}) {
  if (!regressionDir || !existsSync(regressionDir) || !isNonSymlinkDir(regressionDir)) {
    return [];
  }
  const filterSet =
    Array.isArray(caseIds) && caseIds.length > 0
      ? new Set(caseIds.map((id) => String(id || "").trim()).filter(Boolean))
      : null;

  const entries = readdirSync(regressionDir, { withFileTypes: true });
  const cases = [];
  for (const entry of entries) {
    if (!isSafeCaseId(entry.name)) continue;
    if (filterSet && !filterSet.has(entry.name)) continue;
    const caseDir = join(regressionDir, entry.name);
    if (!isNonSymlinkDir(caseDir)) continue;
    const caseJsonPath = join(caseDir, "case.json");
    const audioWavPath = join(caseDir, "audio.wav");
    if (!isNonSymlinkFile(caseJsonPath) || !isNonSymlinkFile(audioWavPath)) continue;
    try {
      const parsed = JSON.parse(readFileSync(caseJsonPath, "utf8"));
      if (!parsed || typeof parsed !== "object") continue;
      cases.push({
        ...parsed,
        case_id: entry.name,
        case_dir: caseDir,
        case_json_path: caseJsonPath,
        audio_wav_path: audioWavPath,
        expect: parsed.expect && typeof parsed.expect === "object" ? parsed.expect : {},
        source: parsed.source && typeof parsed.source === "object" ? parsed.source : {},
      });
    } catch {
      // 跳过损坏的 case.json
    }
  }
  cases.sort((a, b) => {
    const ta = Number(a.created_at_ms) || 0;
    const tb = Number(b.created_at_ms) || 0;
    if (ta !== tb) return ta - tb;
    return String(a.case_id).localeCompare(String(b.case_id));
  });
  return cases;
}

/**
 * 判定单条回归用例在一次回放中的通过/失败与逐项证据。
 * - 文字：对 `expect.text` 与 `detail.corrected_text || detail.injected_text` 做跨端统一规范化后计算 CER，<= `maxCer`（默认 0）为通过；
 * - 工具：检查 `detail.tools` 中是否出现 `name === expect.tool`（时间窗内被 `sim_guard` 拦截的工具也会记入 `detail.tools` 并注明）；
 * - 应答：`expect.should_reply === true` 要求非 ignored 且有实质回复/播报；`false` 要求被忽略或无回复；
 * - 时延：`expect.max_latency_ms` 与 `stages_ms.first_audio_frame ?? stages_ms.turn_end ?? wallMs` 比较。
 */
export function evaluateRegressionCase(caseObj, detail, { maxCer = 0, wallMs = null } = {}) {
  const expect = caseObj?.expect && typeof caseObj.expect === "object" ? caseObj.expect : {};
  const checks = [];
  const failureReasons = [];

  if (!detail || typeof detail !== "object") {
    failureReasons.push("未获取到该轮回放明细");
    return {
      passed: false,
      checks: [{ name: "turn_detail", passed: false, detail: "未获取到该轮回放明细" }],
      failure_reasons: failureReasons,
      actual_text: "",
      cer: null,
      actual_tools: [],
      did_reply: false,
      latency_ms: wallMs,
      latency_metric: wallMs !== null ? "wall_ms" : null,
      tts_fallback_sentences: 0,
      tts_fallback_model: null,
      tts_fallback_reasons: [],
    };
  }

  const actualText = String(detail.corrected_text || detail.injected_text || "").trim();
  const rawAsr = String(detail.injected_text || "").trim();
  const tools = Array.isArray(detail.tools) ? detail.tools : [];
  const actualToolNames = tools.map((t) => String(t?.name || "")).filter(Boolean);
  const replyText = String(detail.reply || "").trim();
  const spokenText = String(detail.spoken || "").trim();
  const outcome = String(detail.outcome || "").trim();
  const route = String(detail.route || "").trim();
  const playbackFrames = Number(detail.playback?.frames) || 0;
  const didReply =
    outcome !== "ignored" &&
    outcome !== "not_for_me" &&
    outcome !== "tts_failed" &&
    outcome !== "failed" &&
    route !== "ignored" &&
    route !== "not_for_me" &&
    (Boolean(replyText || spokenText) || playbackFrames > 0);

  const stages = detail.stages_ms && typeof detail.stages_ms === "object" ? detail.stages_ms : {};
  let latencyMs = null;
  let latencyMetric = null;
  if (typeof stages.first_audio_frame === "number" && Number.isFinite(stages.first_audio_frame)) {
    latencyMs = stages.first_audio_frame;
    latencyMetric = "first_audio_frame";
  } else if (typeof stages.turn_end === "number" && Number.isFinite(stages.turn_end)) {
    latencyMs = stages.turn_end;
    latencyMetric = "turn_end";
  } else if (typeof wallMs === "number" && Number.isFinite(wallMs)) {
    latencyMs = wallMs;
    latencyMetric = "wall_ms";
  }

  // 0. 轮次基础完成态检查（若明确期望不应答且为 ignored / not_for_me 则不因未进入对话判错）
  const expectedSilentStatus =
    expect.should_reply === false &&
    (detail.status === "ignored" || detail.status === "not_for_me");
  if (detail.status && detail.status !== "done" && !expectedSilentStatus) {
    const msg = `轮次未正常完成（status=${detail.status}${detail.error ? `，error=${detail.error}` : ""}）`;
    checks.push({ name: "turn_status", passed: false, detail: msg });
    failureReasons.push(msg);
  } else if (detail.error && expect.should_reply !== false) {
    const msg = `轮次报错：${detail.error}`;
    checks.push({ name: "turn_status", passed: false, detail: msg });
    failureReasons.push(msg);
  }

  // 1. 期望文字检查（跨端统一规范化 + 可配置 maxCer）
  let cer = null;
  const expectText = String(expect.text || "").trim();
  if (expectText) {
    const cerRes = computeCer(expectText, actualText);
    cer = Number(cerRes.cer.toFixed(4));
    const normExp = normalizeForCer(expectText).join("");
    const normAct = normalizeForCer(actualText).join("");
    const textPass = maxCer <= 0 ? normExp === normAct : cer <= maxCer;
    const thresholdNote = maxCer <= 0 ? "精确匹配" : `CER <= ${(maxCer * 100).toFixed(1)}%`;
    const msg = textPass
      ? `识别匹配（期望「${expectText}」，实测「${actualText || "（空）"}」，CER ${(cer * 100).toFixed(1)}%）`
      : `识别不匹配（期望「${expectText}」，实测「${actualText || "（空）"}」，CER ${(cer * 100).toFixed(1)}%，要求 ${thresholdNote}）`;
    checks.push({
      name: "text",
      passed: textPass,
      expected: expectText,
      actual: actualText,
      cer,
      detail: msg,
    });
    if (!textPass) failureReasons.push(msg);
  }

  // 2. 期望工具检查
  const expectTool = String(expect.tool || "").trim();
  if (expectTool) {
    const matched = tools.find((t) => String(t?.name || "") === expectTool) || null;
    const toolPass = Boolean(matched);
    const msg = toolPass
      ? matched.blocked
        ? `命中期望工具 ${expectTool}（测试时间窗安全锁已按预期拦截执行）`
        : `命中期望工具 ${expectTool}`
      : `未调用期望工具 ${expectTool}（实际调用：${actualToolNames.length ? actualToolNames.join("、") : "无"}）`;
    checks.push({
      name: "tool",
      passed: toolPass,
      expected: expectTool,
      actual: actualToolNames,
      blocked: Boolean(matched?.blocked),
      detail: msg,
    });
    if (!toolPass) failureReasons.push(msg);
  }

  // 3. 是否应答检查（对 no_reply 用例额外要求在音频通道开启时真实发出语音帧，杜绝仅生成文字却静音漏判通过）
  const issueType = String(caseObj?.issue_type || "").trim();
  const requireAudibleOutput = issueType === "no_reply" && expect.should_reply !== false;
  if (typeof expect.should_reply === "boolean") {
    const replyPass = expect.should_reply === didReply;
    const msg = replyPass
      ? expect.should_reply
        ? `符合“应该回答”（实测回复「${(replyText || spokenText).slice(0, 40)}」）`
        : `符合“不应回答”（outcome=${outcome || "ignored"}）`
      : expect.should_reply
        ? `期望应该回答，但本轮未应答（outcome=${outcome || "unknown"}，route=${route || "unknown"}）`
        : `期望不应回答，但本轮仍回复了「${(replyText || spokenText).slice(0, 40)}」`;
    checks.push({
      name: "should_reply",
      passed: replyPass,
      expected: expect.should_reply,
      actual: didReply,
      detail: msg,
    });
    if (!replyPass) failureReasons.push(msg);
  }
  if (requireAudibleOutput && detail.audio_channel_open !== false) {
    const hasAudio = Boolean(spokenText) && (detail.playback == null || playbackFrames > 0);
    const audioMsg = hasAudio
      ? `实测已播出语音（frames=${playbackFrames || "n/a"}，播报「${spokenText.slice(0, 40)}」）`
      : replyText
        ? `仅生成回复文字「${replyText.slice(0, 32)}」但未播出语音（spoken=${spokenText ? "非空" : "空"}，playback.frames=${playbackFrames}）`
        : `本轮未播出任何语音（spoken 为空，playback.frames=${playbackFrames}）`;
    checks.push({
      name: "audible_output",
      passed: hasAudio,
      actual_frames: playbackFrames,
      actual_spoken: spokenText,
      detail: audioMsg,
    });
    if (!hasAudio) failureReasons.push(audioMsg);
  }

  // 4. 时延上限检查
  const maxLatencyMs =
    typeof expect.max_latency_ms === "number" && Number.isFinite(expect.max_latency_ms) && expect.max_latency_ms > 0
      ? expect.max_latency_ms
      : null;
  if (maxLatencyMs !== null) {
    const latencyPass = latencyMs !== null && latencyMs <= maxLatencyMs;
    const msg = latencyPass
      ? `时延达标（${latencyMs} ms <= ${maxLatencyMs} ms，口径 ${latencyMetric}）`
      : latencyMs === null
        ? `缺少时延数据，无法验证上限 ${maxLatencyMs} ms`
        : `时延超限（${latencyMs} ms > ${maxLatencyMs} ms，口径 ${latencyMetric}）`;
    checks.push({
      name: "max_latency_ms",
      passed: latencyPass,
      expected: maxLatencyMs,
      actual: latencyMs,
      metric: latencyMetric,
      detail: msg,
    });
    if (!latencyPass) failureReasons.push(msg);
  }

  if (checks.length === 0) {
    checks.push({
      name: "turn_completed",
      passed: true,
      detail: "未填结构化期望，本轮回放已顺利完成（请结合期望说明人工或由 AI 复核）",
    });
  }

  const ttsFallbackSentences = Number(detail.tts_fallback_sentences) || 0;
  const ttsFallbackModel = detail.tts_fallback_model || null;
  const ttsFallbackReasons = Array.isArray(detail.tts_fallback_reasons) ? detail.tts_fallback_reasons : [];

  return {
    passed: failureReasons.length === 0,
    checks,
    failure_reasons: failureReasons,
    raw_asr: rawAsr,
    actual_text: actualText,
    cer,
    actual_tools: actualToolNames,
    did_reply: didReply,
    reply: replyText,
    spoken: spokenText,
    route,
    outcome,
    latency_ms: latencyMs,
    latency_metric: latencyMetric,
    tts_fallback_sentences: ttsFallbackSentences,
    tts_fallback_model: ttsFallbackModel,
    tts_fallback_reasons: ttsFallbackReasons,
  };
}

function hasActiveBenchWindowForSession(dev, expectedSessionId) {
  if (!dev || dev.bench_window?.active !== true) return false;
  if (!expectedSessionId) return true;
  return !dev.bench_window.session_id || dev.bench_window.session_id === expectedSessionId;
}

function extractLastClosed(devicesPayload, dev, deviceId) {
  if (dev?.bench_window_last_closed && typeof dev.bench_window_last_closed === "object") {
    return dev.bench_window_last_closed;
  }
  const map = devicesPayload?.bench_window_last_closed;
  if (map && typeof map === "object" && deviceId && map[deviceId]) {
    return map[deviceId];
  }
  return null;
}

async function waitUntilDeviceReadyForInject({
  baseUrl,
  token,
  deviceId,
  boundSessionId,
  timeoutMs,
  pollIntervalMs,
}) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() <= deadline) {
    const res = await listDebugDevices(baseUrl, token);
    if (!res.ok) {
      return { ok: false, stopReason: res.data?.message || `查询设备失败（HTTP ${res.status}）` };
    }
    const dev = (res.data?.devices || []).find((d) => d.device_id === deviceId) || null;
    const lastClosed = extractLastClosed(res.data, dev, deviceId);
    if (!dev) {
      return {
        ok: false,
        stopReason:
          lastClosed?.reason === "user_stopped"
            ? "用户已结束测试，停止后续回归回放"
            : `设备 ${deviceId} 已离线，停止后续回归回放`,
      };
    }
    if (!hasActiveBenchWindowForSession(dev, boundSessionId)) {
      return {
        ok: false,
        stopReason:
          lastClosed?.reason === "user_stopped"
            ? "用户已结束测试（测试时间窗已关闭），停止后续回归回放"
            : `测试时间窗已关闭（原因：${lastClosed?.reason || "unknown"}），禁止在时间窗外注入`,
      };
    }
    if (dev.state === "idle" || dev.state === "listening") {
      return { ok: true, device: dev };
    }
    await sleep(pollIntervalMs);
  }
  return { ok: false, stopReason: "等待设备回到空闲/聆听超时" };
}

function buildInjectReportMarkdown(summary, rows) {
  const lines = [];
  lines.push("# 真实对话问题回归集回放报告");
  lines.push("");
  lines.push(`- 运行编号：\`${summary.run_id}\``);
  lines.push(`- 回放模式：\`${summary.mode}\``);
  lines.push(`- 设备：\`${summary.device_id}\``);
  lines.push(`- 允许字错率上限：\`${(summary.max_cer * 100).toFixed(1)}%\``);
  lines.push(
    `- 总计：${summary.counts.total} 条 · 通过 ${summary.counts.passed} · 失败 ${summary.counts.failed} · 跳过 ${summary.counts.skipped}`,
  );
  if (summary.latency.p50_ms !== null) {
    lines.push(
      `- 时延分位：P50 ${summary.latency.p50_ms} ms / P90 ${summary.latency.p90_ms} ms` +
        (summary.avg_cer !== null ? ` · 平均 CER ${(summary.avg_cer * 100).toFixed(1)}%` : ""),
    );
  }
  if (summary.stop_reason) {
    lines.push(`- **提前中止原因**：${summary.stop_reason}`);
  }
  lines.push("");
  lines.push("## 逐条结果与证据");
  lines.push("");
  lines.push("| 用例 | 问题类型 | 结论 | 期望文字 → 实测文字（CER） | 期望工具 → 实测工具 | 应答 / 时延 | 失败原因 / 说明 |");
  lines.push("| --- | --- | --- | --- | --- | --- | --- |");
  for (const r of rows) {
    const verdictText = r.verdict === "passed" ? "通过" : r.verdict === "skipped" ? "跳过" : "失败";
    const textCell = r.expect?.text
      ? `${mdCell(r.expect.text, 24)} → ${mdCell(r.actual_text || "（空）", 24)}${r.cer !== null ? ` (${(r.cer * 100).toFixed(1)}%)` : ""}`
      : mdCell(r.actual_text || "—", 32);
    const toolCell = r.expect?.tool
      ? `${mdCell(r.expect.tool, 22)} → ${mdCell((r.actual_tools || []).join(",") || "无", 22)}`
      : mdCell((r.actual_tools || []).join(",") || "—", 24);
    const replyLatCell = [
      r.did_reply ? "已应答" : "未应答",
      r.latency_ms !== null && r.latency_ms !== undefined ? `${r.latency_ms} ms` : "—",
      r.tts_fallback_sentences > 0
        ? formatTtsFallbackBrief({
            sentences: r.tts_fallback_sentences,
            model: r.tts_fallback_model,
            reasons: r.tts_fallback_reasons,
          })
        : "",
    ]
      .filter(Boolean)
      .join(" / ");
    const reasonText =
      r.failure_reasons?.length > 0
        ? r.failure_reasons.join("；")
        : r.skip_reason || r.note || "全部检查通过";
    lines.push(
      `| \`${mdCell(r.case_id, 36)}\` | ${mdCell(issueTypeLabel(r.issue_type, r.note), 40)} | ${verdictText} | ${textCell} | ${toolCell} | ${mdCell(replyLatCell, 36)} | ${mdCell(reasonText, 80)} |`,
    );
  }
  lines.push("");
  return `${lines.join("\n")}\n`;
}

function buildAsrOnlyReportMarkdown(summary, rows) {
  const lines = [];
  lines.push("# 回归集离线识别（--asr-only）回放报告");
  lines.push("");
  lines.push(`- 运行编号：\`${summary.run_id}\``);
  lines.push(`- 模式：\`asr-only\`（无需在线小智）`);
  lines.push(`- 允许字错率上限：\`${(summary.max_cer * 100).toFixed(1)}%\``);
  lines.push(
    `- 用例数：${summary.counts.total_cases} 条（含期望文字 ${summary.counts.checked_cases} 条 · 通过 ${summary.counts.passed_cases} · 失败 ${summary.counts.failed_cases} · 仅查看识别 ${summary.counts.unchecked_cases} 条）`,
  );
  lines.push("");
  lines.push("## 按识别模型汇总");
  lines.push("");
  lines.push("| 模型 | 校验条数 | 通过 | 失败 | 平均 CER | 耗时 P50 / P90 |");
  lines.push("| --- | --- | --- | --- | --- | --- |");
  for (const m of summary.by_model) {
    lines.push(
      `| ${mdCell(m.model_label || m.model_id, 32)} | ${m.checked} | ${m.passed} | ${m.failed} | ${m.avg_cer !== null ? `${(m.avg_cer * 100).toFixed(1)}%` : "—"} | ${m.p50_ms !== null ? `${m.p50_ms} / ${m.p90_ms} ms` : "—"} |`,
    );
  }
  lines.push("");
  lines.push("## 逐条识别明细");
  lines.push("");
  lines.push("| 用例 | 问题类型 | 模型 | 结论 | 期望文字 | 识别结果 | CER | 耗时 |");
  lines.push("| --- | --- | --- | --- | --- | --- | --- | --- |");
  for (const r of rows) {
    const verdictText =
      r.verdict === "passed" ? "通过" : r.verdict === "unchecked" ? "仅识别" : "失败";
    lines.push(
      `| \`${mdCell(r.case_id, 34)}\` | ${mdCell(issueTypeLabel(r.issue_type, r.note), 40)} | ${mdCell(r.model_id, 20)} | ${verdictText} | ${mdCell(r.expected_text || "（未填）", 28)} | ${mdCell(r.hypothesis || r.error || "（空）", 28)} | ${r.cer !== null ? `${(r.cer * 100).toFixed(1)}%` : "—"} | ${r.final_ms !== null ? `${r.final_ms} ms` : "—"} |`,
    );
  }
  lines.push("");
  return `${lines.join("\n")}\n`;
}

async function runAsrOnlyReplay(opts, cases, runtimeDir, redactOpts) {
  const runId = opts.runId || formatRunId("regression-asr");
  const archiveDir = resolve(opts.outDir || join(runtimeDir, "voice-bench", runId));
  mkdirSync(archiveDir, { recursive: true });
  const maxCer = opts.maxCer;
  const closers = [];
  const secretsToRedact = [];
  let cloudPrep;
  let recognizers = Array.isArray(opts.recognizers) ? [...opts.recognizers] : null;

  let existingHotwords = [];
  const settingsFile = join(runtimeDir, "settings.json");
  if (existsSync(settingsFile)) {
    try {
      const parsed = JSON.parse(readFileSync(settingsFile, "utf8"));
      existingHotwords = parsed?.voice?.builtin_local?.custom_hotwords || [];
    } catch {
      // 忽略无效设置文件
    }
  }

  const cleanup = () => {
    for (const fn of closers) {
      try {
        fn();
      } catch {
        // 忽略关闭异常
      }
    }
  };
  const unregisterSignals = registerSignalCleanup(cleanup);

  let pendingLocalSpecs = [];
  let helperExe = null;
  const requestedModels = opts.models
    ? String(opts.models)
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean)
    : null;
  const missingModels = [];
  let stoppedEarly = false;
  let stopReason = null;

  try {
    if (!recognizers) {
      recognizers = [];
      const localIdSet = new Set(LOCAL_ASR_CATALOG.map((m) => m.id));
      const installedLocal = discoverInstalledLocalModels(runtimeDir);
      const installedLocalMap = new Map(installedLocal.map((m) => [m.id, m]));

      if (requestedModels) {
        const localTokens = [];
        const cloudTokens = [];
        for (const tok of requestedModels) {
          if (tok === "cloud" || tok.startsWith("cloud:")) {
            if (!parseCloudModelToken(tok)) {
              return {
                exitCode: 4,
                archiveDir: null,
                summary: null,
                rows: [],
                errorMessage: `非法云端识别模型参数：${tok}（请用 cloud 或 cloud:<provider_id>:<model_id>）`,
              };
            }
            cloudTokens.push(tok);
          } else if (localIdSet.has(tok)) {
            localTokens.push(tok);
          } else {
            return {
              exitCode: 4,
              archiveDir: null,
              summary: null,
              rows: [],
              errorMessage: `未知识别模型：${tok}`,
            };
          }
        }
        for (const tok of localTokens) {
          const spec = installedLocalMap.get(tok);
          if (!spec) missingModels.push({ id: tok, reason: "该本地识别模型尚未安装" });
          else pendingLocalSpecs.push(spec);
        }
        if (pendingLocalSpecs.length > 0) {
          helperExe = resolveHelperExe(opts.helperExe);
          if (!helperExe) {
            return {
              exitCode: 3,
              archiveDir: null,
              summary: null,
              rows: [],
              errorMessage:
                "检测到已安装的本地识别模型，但找不到 moss-voice-local 可执行文件（可用 --helper 指定）",
            };
          }
        }
        if (cloudTokens.length > 0) {
          cloudPrep = await prepareCloudAsrRecognizers({
            runtimeDir,
            url: opts.url,
            tokenFile: opts.tokenFile,
            cloudTokens,
            acceptCost: Boolean(opts.acceptCost),
            clipsPerModel: cases.length,
          });
          if (cloudPrep.token) secretsToRedact.push(cloudPrep.token);
          if (!cloudPrep.ok) {
            return { exitCode: cloudPrep.exitCode, archiveDir: null, summary: null, rows: [], errorMessage: cloudPrep.errorMessage };
          }
          recognizers.push(...cloudPrep.recognizers);
        }
        if (missingModels.length > 0) {
          return {
            exitCode: 3,
            archiveDir: null,
            summary: null,
            rows: [],
            errorMessage: `以下点名识别模型未安装或不可用，未开跑：${missingModels.map((m) => `${m.id}（${m.reason}）`).join("；")}`,
          };
        }
      } else {
        if (installedLocal.length === 0) {
          return {
            exitCode: 3,
            archiveDir: null,
            summary: null,
            rows: [],
            errorMessage:
              "未找到可用的本地识别模型（请先在语音中心安装本地 ASR 模型，或在征得同意后使用 --models cloud --accept-cost）",
          };
        }
        helperExe = resolveHelperExe(opts.helperExe);
        if (!helperExe) {
          return {
            exitCode: 3,
            archiveDir: null,
            summary: null,
            rows: [],
            errorMessage:
              "检测到已安装的本地识别模型，但找不到 moss-voice-local 可执行文件（可用 --helper 指定）",
          };
        }
        pendingLocalSpecs = installedLocal;
      }

      if (pendingLocalSpecs.length > 0) {
        const localRecs = [];
        for (const spec of pendingLocalSpecs) {
          const client = new LocalHelperClient(helperExe);
          closers.push(() => client.close());
          await client.start();
          await client.loadAsr(spec.modelDir, spec.engine, existingHotwords);
          localRecs.push({
            id: spec.id,
            requestedToken: spec.id,
            label: spec.label,
            source: "local",
            transcribe: (wavPath) => client.transcribeWav(wavPath, { streaming: spec.streaming !== false }),
          });
        }
        recognizers = [...localRecs, ...recognizers];
      }
    }

    for (const rec of recognizers) {
      if (rec?.secret) secretsToRedact.push(rec.secret);
    }
    const effectiveRedact = {
      ...redactOpts,
      secrets: [...(redactOpts.secrets || []), ...secretsToRedact],
    };

    const rows = [];
    const byCase = new Map();
    let untestedRows = 0;
    for (const rec of recognizers) {
      if (stoppedEarly) { untestedRows += cases.length; continue; }
      for (let cIdx = 0; cIdx < cases.length; cIdx += 1) {
        const c = cases[cIdx];
        const expectedText = String(c.expect?.text || "").trim();
        let hypothesis = "";
        let cer = null;
        let finalMs = null;
        let error = null;
        let verdict = "unchecked";
        try {
          const out = await rec.transcribe(c.audio_wav_path, { caseObj: c });
          const validated = validateRecognizerOutput(out);
          if (!validated.ok) {
            error = validated.reason;
            verdict = "failed";
          } else {
            hypothesis = validated.text;
            finalMs = validated.finalMs;
            if (expectedText) {
              const cerRes = computeCer(expectedText, hypothesis);
              cer = Number(cerRes.cer.toFixed(4));
              const pass =
                maxCer <= 0
                  ? normalizeForCer(expectedText).join("") === normalizeForCer(hypothesis).join("")
                  : cer <= maxCer;
              verdict = pass ? "passed" : "failed";
            }
          }
        } catch (err) {
          if (err?.stopRun) {
            stoppedEarly = true;
            stopReason = String(err.message || err);
            untestedRows += cases.length - cIdx;
            break;
          }
          error = err?.message || String(err);
          verdict = "failed";
        }
        const row = {
          case_id: c.case_id,
          issue_type: c.issue_type || "other",
          note: c.note || "",
          model_id: rec.id,
          model_label: rec.label || rec.id,
          expected_text: expectedText || null,
          hypothesis,
          cer,
          final_ms: finalMs,
          verdict,
          error,
        };
        rows.push(row);
        if (!byCase.has(c.case_id)) byCase.set(c.case_id, []);
        byCase.get(c.case_id).push(row);
      }
    }

    // 写回每条用例的 last_replay（只记录脱敏字段）
    const nowMs = Date.now();
    let passedCases = 0;
    let failedCases = 0;
    let uncheckedCases = 0;
    for (const c of cases) {
      const caseRows = byCase.get(c.case_id) || [];
      const hasExpectText = Boolean(String(c.expect?.text || "").trim());
      const anyError = caseRows.some((r) => Boolean(r.error));
      const allPassed = caseRows.length > 0 && caseRows.every((r) => r.verdict === "passed");
      if (hasExpectText || anyError) {
        if (allPassed) passedCases += 1;
        else failedCases += 1;
      } else {
        uncheckedCases += 1;
      }
      if (opts.writeBack !== false) {
        const primaryRow = caseRows[0] || null;
        const fresh = JSON.parse(readFileSync(c.case_json_path, "utf8"));
        fresh.last_replay = {
          run_id: runId,
          mode: "asr-only",
          at_ms: nowMs,
          passed: hasExpectText || anyError ? allPassed : null,
          actual_text: primaryRow?.hypothesis || "",
          cer: primaryRow?.cer ?? null,
          failure_reasons: caseRows
            .filter((r) => r.verdict === "failed")
            .map((r) =>
              r.error
                ? `${r.model_id}: ${r.error}`
                : `${r.model_id}: 期望「${r.expected_text}」实测「${r.hypothesis || "（空）"}」（CER ${(r.cer * 100).toFixed(1)}%）`,
            ),
          models: caseRows.map((r) => ({
            model_id: r.model_id,
            hypothesis: r.hypothesis,
            cer: r.cer,
            verdict: r.verdict,
            error: r.error,
          })),
        };
        writeJsonAtomicNoSymlink(c.case_json_path, fresh);
      }
    }

    const byModel = recognizers.map((rec) => {
      const mRows = rows.filter((r) => r.model_id === rec.id);
      const checked = mRows.filter((r) => r.verdict === "passed" || r.verdict === "failed");
      const passed = mRows.filter((r) => r.verdict === "passed").length;
      const failed = mRows.filter((r) => r.verdict === "failed").length;
      const cers = mRows.map((r) => r.cer).filter((v) => typeof v === "number");
      const times = mRows.map((r) => r.final_ms).filter((v) => typeof v === "number");
      return {
        model_id: rec.id,
        model_label: rec.label || rec.id,
        total: mRows.length,
        checked: checked.length,
        passed,
        failed,
        avg_cer: cers.length ? Number((cers.reduce((a, b) => a + b, 0) / cers.length).toFixed(4)) : null,
        p50_ms: percentile(times, 50),
        p90_ms: percentile(times, 90),
      };
    });

    const redactedRows = rows.map((r) => redactValue(r, effectiveRedact));
    const executedModelIds = [...new Set(recognizers.map((r) => r.id))];
    const executedTokenSet = new Set(recognizers.flatMap((r) => [r.id, r.requestedToken].filter(Boolean)));
    if (Array.isArray(requestedModels)) {
      for (const tok of requestedModels) {
        const matched =
          executedTokenSet.has(tok) ||
          (tok === "cloud" && recognizers.some((r) => r.requestedToken === "cloud" || String(r.id).startsWith("cloud:")));
        if (!matched && !missingModels.some((m) => m.id === tok)) {
          missingModels.push({ id: tok, reason: "未实际执行该点名模型" });
        }
      }
    }

    const summary = redactValue(
      {
        run_id: runId,
        mode: "asr-only",
        max_cer: maxCer,
        requested_models: requestedModels,
        executed_models: executedModelIds,
        missing_models: missingModels,
        stopped_early: stoppedEarly,
        billable_requests: cloudPrep?.billableRequests ?? { kind: "actual", count: 0 },
        stop_reason: stopReason,
        counts: {
          total_cases: cases.length,
          checked_cases: passedCases + failedCases,
          passed_cases: passedCases,
          failed_cases: failedCases,
          unchecked_cases: uncheckedCases,
          untested_rows: untestedRows,
        },
        by_model: byModel,
      },
      effectiveRedact,
    );
    const reportMd = redactText(buildAsrOnlyReportMarkdown(summary, redactedRows), effectiveRedact);
    writeFileSync(
      join(archiveDir, "results.jsonl"),
      redactedRows.map((r) => JSON.stringify(r)).join("\n") + (redactedRows.length ? "\n" : ""),
      "utf8",
    );
    writeFileSync(join(archiveDir, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`, "utf8");
    writeFileSync(join(archiveDir, "report.md"), reportMd, "utf8");

    const hasMissing = missingModels.length > 0;
    return {
      exitCode: failedCases > 0 || stoppedEarly || untestedRows > 0 || hasMissing ? 1 : 0,
      archiveDir,
      summary,
      rows: redactedRows,
      errorMessage: hasMissing
        ? `点名模型未全部运行：${missingModels.map((m) => `${m.id}（${m.reason}）`).join("；")}`
        : stoppedEarly
          ? `回归识别中途停止（已测 ${rows.length} 条、没测 ${untestedRows} 条；原因：${stopReason}）`
          : null,
    };
  } finally {
    unregisterSignals();
    cleanup();
  }
}

export async function runRegressionReplay(options = {}) {
  const opts = {
    asrOnly: false,
    maxCer: 0,
    maxMinutes: 30,
    turnTimeoutMs: DEFAULT_TURN_TIMEOUT_MS,
    idleWaitMs: DEFAULT_IDLE_WAIT_MS,
    pollIntervalMs: DEFAULT_POLL_INTERVAL_MS,
    ...options,
  };
  const runtimeDir = resolve(opts.runtimeDir || defaultRuntimeDir());
  const regressionDir = resolve(opts.regressionDir || join(runtimeDir, "voice-bench", "regression"));
  const caseIds = opts.caseIds
    ? Array.isArray(opts.caseIds)
      ? opts.caseIds
      : String(opts.caseIds).split(",")
    : null;

  const cases = loadRegressionCases(regressionDir, { caseIds });
  if (cases.length === 0) {
    return {
      exitCode: 1,
      archiveDir: null,
      summary: null,
      rows: [],
      errorMessage: caseIds?.length
        ? `回归集中未找到指定用例：${caseIds.join(", ")}`
        : EMPTY_REGRESSION_MESSAGE,
    };
  }

  const baseRedactOpts = {
    paths: [runtimeDir, regressionDir, homedir(), process.cwd()],
    secrets: [],
  };

  if (opts.asrOnly) {
    return runAsrOnlyReplay(opts, cases, runtimeDir, baseRedactOpts);
  }

  // 端到端数字注入回放：需要本机调试令牌、在线小智、并开启测试时间窗
  const conn = resolveDebugConnection({
    runtimeDir,
    url: opts.url,
    tokenFile: opts.tokenFile,
  });
  const { baseUrl, token } = conn;
  const redactOpts = {
    ...baseRedactOpts,
    secrets: [token],
  };

  const devicesRes = await listDebugDevices(baseUrl, token);
  if (!devicesRes.ok) {
    return {
      exitCode: 1,
      archiveDir: null,
      summary: null,
      rows: [],
      errorMessage:
        devicesRes.data?.message || `无法访问本机调试入口（HTTP ${devicesRes.status}）`,
    };
  }
  const onlineDevices = Array.isArray(devicesRes.data?.devices) ? devicesRes.data.devices : [];
  if (onlineDevices.length === 0) {
    return {
      exitCode: 1,
      archiveDir: null,
      summary: null,
      rows: [],
      errorMessage: NO_ONLINE_DEVICE_REPLAY_MESSAGE,
    };
  }
  let targetDevice = null;
  if (opts.device) {
    targetDevice = onlineDevices.find((d) => d.device_id === opts.device) || null;
    if (!targetDevice) {
      return {
        exitCode: 1,
        archiveDir: null,
        summary: null,
        rows: [],
        errorMessage: `指定的设备 ${opts.device} 当前不在线（在线设备：${onlineDevices.map((d) => d.device_id).join(", ")}）。${NO_ONLINE_DEVICE_REPLAY_MESSAGE}`,
      };
    }
  } else {
    targetDevice = onlineDevices[0];
  }
  const deviceId = targetDevice.device_id;

  // 若用户此前已点“立即结束测试”，直接停止，不尝试开窗或注入
  const preClosed = extractLastClosed(devicesRes.data, targetDevice, deviceId);
  if (preClosed?.reason === "user_stopped") {
    return {
      exitCode: 1,
      archiveDir: null,
      summary: null,
      rows: [],
      errorMessage:
        "用户已在桌面点击“立即结束测试”，请在桌面重新开启联调开关授权后再回放回归集。",
    };
  }

  // 打开测试时间窗（硬前提：绝不在时间窗外调用 inject-audio）
  const maxMinutes = Math.max(1, Math.min(60, Math.round(Number(opts.maxMinutes) || 30)));
  const openWinRes = await controlBenchWindow(baseUrl, token, {
    deviceId,
    action: "open",
    maxMinutes,
  });
  if (!openWinRes.ok || openWinRes.data?.bench_window?.active !== true) {
    return {
      exitCode: 1,
      archiveDir: null,
      summary: null,
      rows: [],
      errorMessage:
        openWinRes.status === 403
          ? `用户已结束测试或权限受限（${openWinRes.data?.message || "HTTP 403"}），未打开测试时间窗，已禁止注入`
          : openWinRes.data?.message || `打开测试时间窗失败（HTTP ${openWinRes.status}），已禁止在时间窗外注入`,
    };
  }

  let benchWindowOpened = true;
  const boundSessionId = openWinRes.data.bench_window.session_id || targetDevice.session_id || "";
  const runId = opts.runId || formatRunId("regression");
  const archiveDir = resolve(opts.outDir || join(runtimeDir, "voice-bench", runId));
  const traceDir = resolveProcessTraceDir(runtimeDir);
  const startedAtMs = Date.now();
  let previousTraceEnabled = null;
  let cleanedUp = false;

  const cleanup = async () => {
    if (cleanedUp) return;
    cleanedUp = true;
    if (benchWindowOpened) {
      benchWindowOpened = false;
      try {
        await controlBenchWindow(baseUrl, token, { deviceId, action: "close" });
      } catch {
        // 尽力关闭测试时间窗
      }
    }
    if (previousTraceEnabled !== null) {
      try {
        await setProcessTrace(baseUrl, token, previousTraceEnabled, true);
      } catch {
        // 尽力恢复过程记录原状
      }
    }
  };
  const unregisterSignals = registerSignalCleanup(cleanup);

  const rows = [];
  let stopReason = null;

  try {
    const traceRes = await setProcessTrace(baseUrl, token, true, false);
    if (traceRes.ok && typeof traceRes.data?.previous_enabled === "boolean") {
      previousTraceEnabled = traceRes.data.previous_enabled;
    }

    for (const c of cases) {
      const caseStartedAt = Date.now();
      const ready = await waitUntilDeviceReadyForInject({
        baseUrl,
        token,
        deviceId,
        boundSessionId,
        timeoutMs: Math.min(opts.idleWaitMs, 100_000),
        pollIntervalMs: opts.pollIntervalMs,
      });
      if (!ready.ok) {
        stopReason = ready.stopReason;
        if (/用户已结束测试|时间窗已关闭/.test(stopReason)) {
          benchWindowOpened = false;
        }
        rows.push({
          case_id: c.case_id,
          issue_type: c.issue_type || "other",
          note: c.note || "",
          expect: c.expect,
          verdict: "skipped",
          skip_reason: stopReason,
          failure_reasons: [],
          actual_text: "",
          cer: null,
          actual_tools: [],
          did_reply: false,
          latency_ms: null,
          wall_ms: Date.now() - caseStartedAt,
          turn_id: null,
        });
        break;
      }

      let wav;
      try {
        wav = readWavPcm16(c.audio_wav_path);
      } catch (err) {
        const msg = `读取回归音频失败：${err?.message || String(err)}`;
        rows.push({
          case_id: c.case_id,
          issue_type: c.issue_type || "other",
          note: c.note || "",
          expect: c.expect,
          verdict: "failed",
          failure_reasons: [msg],
          actual_text: "",
          cer: null,
          actual_tools: [],
          did_reply: false,
          latency_ms: null,
          wall_ms: Date.now() - caseStartedAt,
          turn_id: null,
        });
        continue;
      }
      if (wav.sampleRate !== 16_000 && wav.sampleRate !== 24_000) {
        const msg = `回归音频采样率 ${wav.sampleRate} Hz 不受数字注入支持（仅支持 16000 或 24000 Hz 单声道 WAV）`;
        rows.push({
          case_id: c.case_id,
          issue_type: c.issue_type || "other",
          note: c.note || "",
          expect: c.expect,
          verdict: "failed",
          failure_reasons: [msg],
          actual_text: "",
          cer: null,
          actual_tools: [],
          did_reply: false,
          latency_ms: null,
          wall_ms: Date.now() - caseStartedAt,
          turn_id: null,
        });
        continue;
      }

      const injectRes = await debugFetch(
        baseUrl,
        token,
        `/debug/v1/devices/${encodeURIComponent(deviceId)}/inject-audio`,
        {
          method: "POST",
          body: {
            pcm_base64: wav.pcm.toString("base64"),
            sample_rate: wav.sampleRate,
            frame_ms: 60,
          },
          timeoutMs: 45_000,
        },
      );
      if (!injectRes.ok || !injectRes.data?.turn_id) {
        const msg = injectRes.data?.message || `数字音频注入失败（HTTP ${injectRes.status}）`;
        if (injectRes.status === 403) {
          benchWindowOpened = false;
          stopReason = `测试时间窗已失效（${msg}），停止后续回放`;
          rows.push({
            case_id: c.case_id,
            issue_type: c.issue_type || "other",
            note: c.note || "",
            expect: c.expect,
            verdict: "failed",
            failure_reasons: [stopReason],
            actual_text: "",
            cer: null,
            actual_tools: [],
            did_reply: false,
            latency_ms: null,
            wall_ms: Date.now() - caseStartedAt,
            turn_id: null,
          });
          break;
        }
        rows.push({
          case_id: c.case_id,
          issue_type: c.issue_type || "other",
          note: c.note || "",
          expect: c.expect,
          verdict: "failed",
          failure_reasons: [msg],
          actual_text: "",
          cer: null,
          actual_tools: [],
          did_reply: false,
          latency_ms: null,
          wall_ms: Date.now() - caseStartedAt,
          turn_id: null,
        });
        continue;
      }

      const turnId = injectRes.data.turn_id;
      const pollDeadline = Date.now() + opts.turnTimeoutMs;
      let detail = null;
      let timedOut = true;
      while (Date.now() <= pollDeadline) {
        const pollRes = await getTurnDetail(baseUrl, token, turnId);
        if (pollRes.ok && pollRes.data) {
          detail = pollRes.data;
          const terminal = detail.status && detail.status !== "running";
          const idleNow =
            !detail.device_online ||
            detail.device_state === "idle" ||
            detail.device_state === "listening";
          if (terminal && idleNow) {
            timedOut = false;
            break;
          }
        }
        await sleep(opts.pollIntervalMs);
      }

      const wallMs = Date.now() - caseStartedAt;
      let evalRes;
      if (timedOut) {
        evalRes = {
          passed: false,
          checks: [{ name: "timeout", passed: false, detail: `等待该轮结束超时（>${opts.turnTimeoutMs} ms）` }],
          failure_reasons: [`等待该轮结束超时（>${opts.turnTimeoutMs} ms）`],
          raw_asr: String(detail?.injected_text || ""),
          actual_text: String(detail?.corrected_text || detail?.injected_text || ""),
          cer: null,
          actual_tools: Array.isArray(detail?.tools) ? detail.tools.map((t) => String(t?.name || "")).filter(Boolean) : [],
          did_reply: false,
          reply: String(detail?.reply || ""),
          spoken: String(detail?.spoken || ""),
          route: String(detail?.route || ""),
          outcome: String(detail?.outcome || "timeout"),
          latency_ms: wallMs,
          latency_metric: "wall_ms",
          tts_fallback_sentences: Number(detail?.tts_fallback_sentences) || 0,
          tts_fallback_model: detail?.tts_fallback_model || null,
          tts_fallback_reasons: Array.isArray(detail?.tts_fallback_reasons) ? detail.tts_fallback_reasons : [],
        };
      } else {
        evalRes = evaluateRegressionCase(c, detail, { maxCer: opts.maxCer, wallMs });
      }

      const row = {
        case_id: c.case_id,
        issue_type: c.issue_type || "other",
        note: c.note || "",
        expect: c.expect,
        turn_id: turnId,
        verdict: evalRes.passed ? "passed" : "failed",
        ...evalRes,
        wall_ms: wallMs,
      };
      rows.push(row);

      if (opts.writeBack !== false) {
        const fresh = JSON.parse(readFileSync(c.case_json_path, "utf8"));
        fresh.last_replay = {
          run_id: runId,
          mode: "inject-audio",
          at_ms: Date.now(),
          passed: evalRes.passed,
          turn_id: turnId,
          actual_text: evalRes.actual_text,
          cer: evalRes.cer,
          actual_tools: evalRes.actual_tools,
          did_reply: evalRes.did_reply,
          latency_ms: evalRes.latency_ms,
          tts_fallback_sentences: evalRes.tts_fallback_sentences,
          failure_reasons: evalRes.failure_reasons,
        };
        writeJsonAtomicNoSymlink(c.case_json_path, fresh);
      }
    }
  } finally {
    unregisterSignals();
    await cleanup();
  }

  const finishedAtMs = Date.now();
  const passed = rows.filter((r) => r.verdict === "passed").length;
  const failed = rows.filter((r) => r.verdict === "failed").length;
  const skipped = rows.filter((r) => r.verdict === "skipped").length;
  const latencies = rows.map((r) => r.latency_ms).filter((v) => typeof v === "number");
  const cers = rows.map((r) => r.cer).filter((v) => typeof v === "number");

  const byIssueType = {};
  for (const r of rows) {
    const k = r.issue_type || "other";
    if (!byIssueType[k]) byIssueType[k] = { label: issueTypeLabel(k), total: 0, passed: 0, failed: 0, skipped: 0 };
    byIssueType[k].total += 1;
    if (r.verdict === "passed") byIssueType[k].passed += 1;
    else if (r.verdict === "skipped") byIssueType[k].skipped += 1;
    else byIssueType[k].failed += 1;
  }

  const redactedRows = rows.map((r) => redactValue(r, redactOpts));
  const summary = redactValue(
    {
      run_id: runId,
      mode: "inject-audio",
      device_id: deviceId,
      session_id: boundSessionId,
      started_at_ms: startedAtMs,
      finished_at_ms: finishedAtMs,
      max_cer: opts.maxCer,
      counts: {
        total: cases.length,
        executed: rows.length,
        passed,
        failed,
        skipped: skipped + Math.max(0, cases.length - rows.length),
      },
      avg_cer: cers.length ? Number((cers.reduce((a, b) => a + b, 0) / cers.length).toFixed(4)) : null,
      latency: {
        p50_ms: percentile(latencies, 50),
        p90_ms: percentile(latencies, 90),
      },
      by_issue_type: byIssueType,
      stopped_early: Boolean(stopReason),
      stop_reason: stopReason,
    },
    redactOpts,
  );
  const reportMd = redactText(buildInjectReportMarkdown(summary, redactedRows), redactOpts);
  const { jsonlLines, txtLines } = sliceProcessTrace(traceDir, startedAtMs, finishedAtMs, redactOpts);

  mkdirSync(archiveDir, { recursive: true });
  writeFileSync(
    join(archiveDir, "results.jsonl"),
    redactedRows.map((r) => JSON.stringify(r)).join("\n") + (redactedRows.length ? "\n" : ""),
    "utf8",
  );
  writeFileSync(join(archiveDir, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`, "utf8");
  writeFileSync(join(archiveDir, "report.md"), reportMd, "utf8");
  writeTimelineFiles(archiveDir, jsonlLines, txtLines);

  const exitCode = failed > 0 || Boolean(stopReason) ? 1 : 0;
  return {
    exitCode,
    archiveDir,
    summary,
    rows: redactedRows,
    errorMessage: stopReason,
  };
}

export function parseArgs(argv) {
  const opts = {
    asrOnly: false,
    acceptCost: false,
    regressionDir: null,
    caseIds: null,
    device: null,
    models: null,
    helperExe: "",
    maxCer: 0,
    maxMinutes: 30,
    turnTimeoutMs: DEFAULT_TURN_TIMEOUT_MS,
    pollIntervalMs: DEFAULT_POLL_INTERVAL_MS,
    runtimeDir: null,
    url: null,
    tokenFile: null,
    outDir: null,
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--asr-only") opts.asrOnly = true;
    else if (a === "--accept-cost") opts.acceptCost = true;
    else if (a === "--regression-dir") opts.regressionDir = argv[++i];
    else if (a === "--case" || a === "--cases") opts.caseIds = argv[++i];
    else if (a === "--device") opts.device = argv[++i];
    else if (a === "--models") opts.models = argv[++i];
    else if (a === "--helper") opts.helperExe = argv[++i] || "";
    else if (a === "--max-cer") opts.maxCer = Number(argv[++i]);
    else if (a === "--max-minutes") opts.maxMinutes = Number(argv[++i]);
    else if (a === "--turn-timeout-ms") opts.turnTimeoutMs = Number(argv[++i]);
    else if (a === "--poll-interval-ms") opts.pollIntervalMs = Number(argv[++i]);
    else if (a === "--runtime-dir") opts.runtimeDir = argv[++i];
    else if (a === "--url") opts.url = argv[++i];
    else if (a === "--token-file") opts.tokenFile = argv[++i];
    else if (a === "--out-dir") opts.outDir = argv[++i];
    else if (a === "--help" || a === "-h") opts.help = true;
    else throw new Error(`未知参数：${a}`);
  }
  if (!Number.isFinite(opts.maxCer) || opts.maxCer < 0 || opts.maxCer > 1) {
    throw new Error("--max-cer 须为 0 到 1 之间的数字");
  }
  if (!Number.isFinite(opts.maxMinutes) || opts.maxMinutes < 1 || opts.maxMinutes > 60) {
    throw new Error("--max-minutes 须为 1 到 60 之间的数字");
  }
  if (!Number.isFinite(opts.turnTimeoutMs) || opts.turnTimeoutMs < 500) {
    throw new Error("--turn-timeout-ms 须为不小于 500 的数字");
  }
  if (!Number.isFinite(opts.pollIntervalMs) || opts.pollIntervalMs < 20) {
    throw new Error("--poll-interval-ms 须为不小于 20 的数字");
  }
  return opts;
}

if (process.argv[1] && resolve(fileURLToPath(import.meta.url)) === resolve(process.argv[1])) {
  try {
    const opts = parseArgs(process.argv.slice(2));
    if (opts.help) {
      console.log(
        "用法: node scripts/voice-bench/regression-replay.mjs [--asr-only] [--models <list>] [--case <id1,id2>] [--device <id>] [--max-cer 0] [--max-minutes 30] [--regression-dir <path>] [--runtime-dir <path>] [--url http://127.0.0.1:<port>] [--token-file <path>] [--out-dir <path>]",
      );
      process.exit(0);
    }
    const res = await runRegressionReplay(opts);
    if (res.archiveDir) {
      console.log(res.archiveDir);
    }
    if (res.errorMessage) {
      console.error(redactText(res.errorMessage, { paths: [homedir(), process.cwd()] }));
    } else if (res.exitCode !== 0 && res.summary?.counts) {
      const c = res.summary.counts;
      const passed = c.passed ?? c.passed_cases ?? 0;
      const failed = c.failed ?? c.failed_cases ?? 0;
      console.error(`回归回放完成但存在失败用例：通过 ${passed} / 失败 ${failed}`);
    }
    process.exit(res.exitCode);
  } catch (error) {
    console.error(redactText(error?.message || String(error), { paths: [homedir(), process.cwd()] }));
    process.exit(1);
  }
}

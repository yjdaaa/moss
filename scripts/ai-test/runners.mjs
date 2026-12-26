// AI 自主测试执行器与环境诊断模块：
// - `debug_api` 执行器共用 `runDebugSamplingLoop`：严格串行、409 仅对 test_busy/voice_turn_active 重试一次、
//   401/403/余额/配额即停不重试、中途断连样本作废、零造假指标；
// - `script` 执行器：白名单参数与场景名预校验、显式隔离付费模型、表驱动翻译子脚本退出码与 summary；
// - `doctor` 诊断：纯只读检查前提，绝不在空临时目录探测默认 9666 端口，激光连接只认 `laser_connected === true`。

import { spawn } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, statSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { readRuntimeSettings, resolveHostBinary } from "../laser-bench/bench-common.mjs";
import {
  LOCAL_ASR_CATALOG,
  discoverInstalledLocalModels,
  loadLabeledCorpus,
  resolveHelperExe,
} from "../voice-bench/asr-bench.mjs";
import {
  debugFetch,
  defaultRuntimeDir,
  listDebugDevices,
  resolveDebugConnection,
  resolveProcessTraceDir,
  sleep,
} from "../voice-bench/bench-common.mjs";
import {
  BENCH_RECORDINGS_DIR_REL,
  detectPlayer,
  isWakeCorpusItem,
  loadBenchRecordings,
} from "../voice-bench/voice-assets.mjs";
import { REPO_ROOT, redactAiText, toSafeRelativeArchivePath } from "./archive.mjs";
import { numOrNull } from "./stats.mjs";

const MODULE_DIR = dirname(fileURLToPath(import.meta.url));
export const REGISTRY_PATH = join(MODULE_DIR, "registry.json");
export const L0_SCENARIOS_PATH = join(REPO_ROOT, "scripts", "laser-bench", "scenarios.json");
export const DEFAULT_SLOT_TIMEOUT_MS = 90_000;
export const DEFAULT_CHAIN_TIMEOUT_MS = 200_000;

const MAX_AUDIO_BYTES = 8 * 1024 * 1024;
const LOCAL_ASR_ID_SET = new Set(LOCAL_ASR_CATALOG.map((m) => m.id));
const BOOLEAN_PASSTHROUGH_FLAGS = new Set([
  "--keep-runtime", "--api-only", "--accept-cost", "--list-models",
  "--asr-only", "--include-device-corpus", "--compare-digital", "--skip-calibration",
]);
const QUOTA_REOPEN_HINT = "由用户在桌面重新打开开关（「允许本机 AI 调试注入」）。";
const CHAIN_STEP_KEYS = ["vad", "asr", "jev", "llm", "tts"];
const VALID_CHAIN_SOURCES = new Set(["cloud", "local", "colab", "local_gateway"]);

/**
 * 响应边界契约校验（单模型与整链共用唯一入口）。
 * 任何缺字段、身份顶替、缺少耗时或整链未跑满五步均判不符，不替后端补证。
 */
export function validateDebugResponse(kind, d, expected = {}) {
  if (!d || typeof d !== "object" || Array.isArray(d)) return { ok: false, reason: "响应体不是 JSON 对象" };
  if (typeof d.ok !== "boolean") return { ok: false, reason: `缺少布尔字段 ok（实际：${typeof d.ok}）` };

  if (kind === "ai_slot") {
    if (typeof d.slot !== "string" || !d.slot || d.slot !== expected.slot) {
      return { ok: false, reason: `slot 缺失或不匹配（预期 ${expected.slot}，实际 ${d.slot ?? "缺失"}）` };
    }
    if (typeof d.provider_id !== "string" || !d.provider_id) return { ok: false, reason: "响应缺少 provider_id" };
    if (expected.provider_id && d.provider_id !== expected.provider_id) {
      return { ok: false, reason: `provider_id 不匹配（预期 ${expected.provider_id}，实际 ${d.provider_id}）` };
    }
    if (typeof d.model_id !== "string" || !d.model_id) return { ok: false, reason: "响应缺少 model_id" };
    if (expected.model_id && d.model_id !== expected.model_id) {
      return { ok: false, reason: `model_id 不匹配（预期 ${expected.model_id}，实际 ${d.model_id}）` };
    }
    if (d.ok && !(typeof d.elapsed_ms === "number" && Number.isFinite(d.elapsed_ms) && d.elapsed_ms >= 0)) {
      return { ok: false, reason: `ok=true 时缺少非负有限的 elapsed_ms（实际 ${d.elapsed_ms ?? "缺失"}）` };
    }
    return { ok: true, notes: [] };
  }

  if (kind === "ai_chain") {
    if (!Array.isArray(d.steps)) return { ok: false, reason: "响应缺少 steps 数组" };
    const keys = d.steps.map((st) => st?.key);
    const keySet = new Set(keys);
    if (d.steps.length !== CHAIN_STEP_KEYS.length || CHAIN_STEP_KEYS.some((k) => !keySet.has(k))) {
      return { ok: false, reason: `steps 必须恰好包含 ${CHAIN_STEP_KEYS.join("/")} 五步（实际：[${keys.join(",")}]）` };
    }
    const extraNotes = [];
    for (const st of d.steps) {
      if (st?.source !== null && st?.source !== undefined && !VALID_CHAIN_SOURCES.has(st.source)) {
        return { ok: false, reason: `步骤 ${st.key} 的 source 非法（实际 ${st.source}，须为 cloud/local/colab/local_gateway/null）` };
      }
    }
    if (d.ok) {
      if (!(typeof d.total_ms === "number" && Number.isFinite(d.total_ms) && d.total_ms >= 0)) {
        return { ok: false, reason: `ok=true 时缺少非负有限的 total_ms（实际 ${d.total_ms ?? "缺失"}）` };
      }
      for (const st of d.steps) {
        if (st.key === "jev" && st.status === "not_run" && !expected.jevBound) {
          extraNotes.push("粗筛没绑定，没测");
          continue;
        }
        if (st.status !== "passed") {
          return { ok: false, reason: `ok=true 但步骤 ${st.key} 状态为 ${st.status ?? "缺失"}（须为 passed）` };
        }
      }
    }
    return { ok: true, notes: extraNotes };
  }
  return { ok: true, notes: [] };
}

let cachedRegistry = null;

export function loadRegistry() {
  if (!cachedRegistry) cachedRegistry = JSON.parse(readFileSync(REGISTRY_PATH, "utf8"));
  return cachedRegistry;
}
export const loadL0ScenarioIds = () => (JSON.parse(readFileSync(L0_SCENARIOS_PATH, "utf8")).scenarios || []).map((s) => s.id);
export const getTestDef = (testId) => (loadRegistry().tests || []).find((t) => t.id === testId) || null;
export const getValidSlots = () => (loadRegistry().slots || []).map((s) => s.id);
export const getForbiddenPassthroughFlags = () => new Set(loadRegistry().forbidden_passthrough_args || []);

function makeArgError(message) {
  const err = new Error(message);
  err.exitCode = 4;
  return err;
}

function makeTargetResult(testDef, startedAt, overrides = {}) {
  return {
    test_id: testDef.id,
    title: testDef.title,
    domain: testDef.domain,
    status: "not_tested",
    exit_code: 3,
    evidence: testDef.evidence,
    valid_samples: 0,
    passed_samples: 0,
    failed_samples: 0,
    voided_samples: 0,
    started_at: startedAt,
    finished_at: new Date().toISOString(),
    duration_ms: null,
    child_archive_rel: null,
    reason: null,
    next_step: null,
    notes: [],
    quota_after: null,
    samples: [],
    ...overrides,
  };
}

export async function tryFetchManifest({ runtimeDir = null, timeoutMs = 4_000 } = {}) {
  const rt = runtimeDir ? resolve(runtimeDir) : defaultRuntimeDir();
  let conn;
  try {
    conn = resolveDebugConnection({ runtimeDir: rt });
  } catch (err) {
    return {
      connected: false, runtimeDir: rt, baseUrl: null, token: null, manifest: null,
      reason_code: "debug_disabled",
      reason: err?.message || "未找到本机 AI 调试令牌文件（调试开关未开启或 MOSS 未运行）",
      next_step: "请先启动 MOSS 桌面端，在「AI 中心 › AI 测试与验收」开启「允许本机 AI 调试注入」。",
    };
  }
  try {
    const res = await debugFetch(conn.baseUrl, conn.token, "/debug/v1/manifest", { timeoutMs });
    if (!res.ok) {
      const code = res.data?.error || `http_${res.status}`;
      return {
        connected: false, runtimeDir: rt, baseUrl: conn.baseUrl, token: conn.token, manifest: null,
        http_status: res.status, reason_code: code,
        reason: res.data?.message || `获取调试清单失败（HTTP ${res.status}）`,
        next_step: res.data?.next_step || "请在 MOSS 桌面端「AI 中心 › AI 测试与验收」重新打开「允许本机 AI 调试注入」开关。",
      };
    }
    return { connected: true, runtimeDir: rt, baseUrl: conn.baseUrl, token: conn.token, manifest: res.data, reason_code: null, reason: null, next_step: null };
  } catch (err) {
    return {
      connected: false, runtimeDir: rt, baseUrl: conn.baseUrl, token: conn.token, manifest: null,
      reason_code: "moss_unreachable",
      reason: `无法连接本机 MOSS 调试入口（${err?.code || err?.message || "连接失败"}）`,
      next_step: "请确认 MOSS 桌面端正在运行，且「允许本机 AI 调试注入」开关已打开。",
    };
  }
}

export function isRuntimeDirInitialized(runtimeDir) {
  const rt = resolve(runtimeDir);
  return existsSync(join(rt, "settings.json")) || existsSync(join(rt, "moss.db")) || existsSync(join(rt, "debug", "voice-debug.token"));
}

/** 只读探测本机激光 Web API：只认 `laser_connected === true`，接口失败时未知（null）绝不冒充已连或空闲。 */
export async function probeLocalLaserWeb({ runtimeDir = null, timeoutMs = 2_500 } = {}) {
  const rt = runtimeDir ? resolve(runtimeDir) : defaultRuntimeDir();
  const empty = {
    initialized: false, reachable: false, port: null,
    laser_connected: null, laser_idle: null, laser_dry_run_enabled: null, busy_jobs: null,
  };
  if (!isRuntimeDirInitialized(rt)) {
    return { ...empty, reason_code: "moss_not_running", reason: "当前运行目录未初始化（MOSS 未在此运行目录启动，未探测默认端口）", next_step: "请先启动 MOSS 桌面端并在工作台连接激光雕刻机。" };
  }
  const { data: settings } = readRuntimeSettings(rt);
  const port = Number.isInteger(settings?.web_port) && settings.web_port > 0 ? settings.web_port : 9666;
  const baseUrl = `http://127.0.0.1:${port}`;

  const getJson = async (path) => {
    const ctrl = new AbortController();
    const timer = setTimeout(() => ctrl.abort(), timeoutMs);
    try {
      const resp = await fetch(`${baseUrl}${path}`, { signal: ctrl.signal, redirect: "error" });
      const text = await resp.text();
      let data = null;
      try { data = text ? JSON.parse(text) : null; } catch { data = null; }
      return { ok: resp.ok, status: resp.status, data };
    } finally {
      clearTimeout(timer);
    }
  };

  try {
    const health = await getJson("/api/health");
    if (!health.ok) {
      return { ...empty, initialized: true, port, reason_code: "moss_unhealthy", reason: `本机 MOSS Web 服务未就绪（GET /api/health 返回 HTTP ${health.status}）`, next_step: "请先启动 MOSS 桌面端或 moss-host。" };
    }
    const [sysRes, stopRes] = await Promise.all([
      getJson("/api/system/info").catch(() => ({ ok: false, status: 0, data: null })),
      getJson("/api/jobs/stop-targets").catch(() => ({ ok: false, status: 0, data: null })),
    ]);
    const sys = sysRes.ok ? (sysRes.data?.result ?? sysRes.data) : null;
    const sysValid = Boolean(sys && typeof sys === "object");
    const stopJobs = stopRes.ok && Array.isArray(stopRes.data?.result?.jobs) ? stopRes.data.result.jobs : null;
    return {
      initialized: true, reachable: true, port,
      laser_connected: sysValid ? sys.laser_connected === true : null,
      laser_idle: stopJobs !== null ? stopJobs.length === 0 : null,
      laser_dry_run_enabled: sysValid ? sys.laser_dry_run_enabled === true : null,
      busy_jobs: stopJobs,
      reason_code: !sysValid ? "system_info_unavailable" : stopJobs === null ? "stop_targets_unavailable" : null,
      reason: !sysValid ? "无法读取 /api/system/info，激光连接状态未知" : stopJobs === null ? "无法读取 /api/jobs/stop-targets，激光空闲状态未知" : null,
      next_step: !sysValid || stopJobs === null ? "确认本机 MOSS 接口正常响应后再试。" : null,
    };
  } catch (err) {
    return { ...empty, initialized: true, port, reason_code: "moss_unreachable", reason: `无法连接本机 MOSS 回环服务（${err?.code || err?.message || "连接失败"}）`, next_step: "请先启动 MOSS 桌面端并在工作台连接激光雕刻机。" };
  }
}

export function validatePassthroughArgs(testDef, passthroughArgs) {
  const forbidden = getForbiddenPassthroughFlags();
  const allowed = new Set(testDef.runner?.allowed_args || []);
  const parsed = [];
  for (let i = 0; i < passthroughArgs.length; i += 1) {
    const raw = passthroughArgs[i];
    if (!raw.startsWith("-")) throw makeArgError(`测试项 ${testDef.id} 不接受位置参数：${raw}`);
    const eqIdx = raw.indexOf("=");
    const flag = eqIdx >= 0 ? raw.slice(0, eqIdx) : raw;
    if (forbidden.has(flag)) throw makeArgError(`禁止透传选设备或选地址参数：${flag}`);
    if (!allowed.has(flag)) throw makeArgError(`测试项 ${testDef.id} 不支持参数 ${flag}（允许：${[...allowed].join(" ") || "无"}）`);
    if (BOOLEAN_PASSTHROUGH_FLAGS.has(flag)) {
      if (eqIdx >= 0) throw makeArgError(`开关参数 ${flag} 不接受等号赋值`);
      parsed.push({ flag, value: true });
    } else {
      const value = eqIdx >= 0 ? raw.slice(eqIdx + 1) : passthroughArgs[++i];
      if (!value || (eqIdx < 0 && value.startsWith("--"))) throw makeArgError(`参数 ${flag} 缺少取值`);
      parsed.push({ flag, value });
    }
  }
  return parsed;
}

export function resolveValidatedScenarios(testDef, parsedFlags) {
  const requested = parsedFlags
    .filter((f) => f.flag === "--scenario")
    .flatMap((f) => String(f.value).split(",").map((s) => s.trim()).filter(Boolean));
  const kind = testDef.runner?.kind;
  if (kind === "laser_sim") {
    const valid = new Set(loadL0ScenarioIds());
    for (const id of requested) if (!valid.has(id)) throw makeArgError(`laser.sim 场景不存在：${id}`);
    return requested;
  }
  if (kind === "laser_gcode") {
    const validGen = new Set(loadL0ScenarioIds().filter((id) => id.startsWith("gen_")));
    const effective = requested.length > 0 ? requested : [...(testDef.runner.default_scenarios || [])];
    for (const id of effective) if (!validGen.has(id)) throw makeArgError(`laser.gcode 仅允许刀路生成场景（${[...validGen].join(", ")}），拒绝：${id}`);
    return effective;
  }
  if (kind === "laser_dryrun") {
    const valid = new Set(testDef.runner?.valid_scenarios || []);
    for (const id of requested) if (!valid.has(id)) throw makeArgError(`laser.dryrun 场景不存在：${id}（有效：${[...valid].join(", ")}）`);
    return requested;
  }
  return requested;
}

export function pickChainRecording(runtimeDir, { speaker = "", explicitAudioPath = null } = {}) {
  const readWav = (filePath) => {
    if (!existsSync(filePath) || lstatSync(filePath).isSymbolicLink() || !statSync(filePath).isFile()) return null;
    const buf = readFileSync(filePath);
    if (buf.length <= 44 || buf.length > MAX_AUDIO_BYTES || buf.subarray(0, 4).toString("ascii") !== "RIFF") return null;
    return buf.toString("base64");
  };
  if (explicitAudioPath) {
    const b64 = readWav(resolve(explicitAudioPath));
    if (!b64) throw makeArgError(`指定的音频文件不存在或不是合法 WAV（45B~8MiB）：${basename(explicitAudioPath)}`);
    return { found: true, audio_wav_base64: b64, input_source: "recording", speaker: null, recording_id: basename(explicitAudioPath) };
  }
  const recordingsDir = join(resolve(runtimeDir), BENCH_RECORDINGS_DIR_REL);
  if (!existsSync(recordingsDir)) return { found: false, audio_wav_base64: null, input_source: "synthesized", speaker: null, recording_id: null };
  const loaded = loadBenchRecordings(recordingsDir, { speakerFilter: speaker || "" });
  const pool = (speaker.toLowerCase() === "online" ? loaded.onlineRecordings : loaded.userRecordings)
    .filter((rec) => !isWakeCorpusItem(rec) && rec.purpose !== "wake");
  for (const rec of pool) {
    try {
      const b64 = rec.wav_path ? readWav(rec.wav_path) : null;
      if (b64) return { found: true, audio_wav_base64: b64, input_source: "recording", speaker: rec.speaker || rec.speaker_dir || null, recording_id: rec.corpus_id || rec.filename };
    } catch { /* 跳过损坏条目 */ }
  }
  return { found: false, audio_wav_base64: null, input_source: "synthesized", speaker: null, recording_id: null };
}

function isFatalAuthOrQuotaSample(data) {
  if (!data || data.ok) return false;
  if (data.http_status === 401 || data.http_status === 403) return true;
  const cat = String(data.error?.category || "").toLowerCase();
  if (["authentication", "authorization", "quota"].includes(cat)) return true;
  return /quota_exhausted|insufficient|balance|余额/i.test(`${data.error?.code || ""} ${data.error?.message || ""}`);
}

/** 409 只对 test_busy / voice_turn_active 重试一次；laser_job_active 直接停止不重试。 */
const isRetryableBusy = (res) => res.status === 409 && ["test_busy", "voice_turn_active"].includes(String(res.data?.error || ""));

async function postWithSingleBusyRetry({ baseUrl, token, path, body, timeoutMs, busyRetryDelayMs, logStderr }) {
  const res1 = await debugFetch(baseUrl, token, path, { method: "POST", body, timeoutMs });
  if (!isRetryableBusy(res1)) return res1;
  logStderr?.(`[ai-test] 服务端忙（409 ${res1.data?.error}），等待 ${busyRetryDelayMs} ms 后重试一次…`);
  await sleep(busyRetryDelayMs);
  return debugFetch(baseUrl, token, path, { method: "POST", body, timeoutMs });
}

/** 单模型与整链共用的串行采样循环（并发恒为 1）、唯一响应契约校验入口及统一收尾判定。 */
async function runDebugSamplingLoop({
  testDef, title, startedAt, t0, count, baseUrl, token, path, body, timeoutMs, busyRetryDelayMs,
  mayBill, reservePerCall, quotaLimit, initialQuota, initialEvidence, notes, archive, logStderr,
  contractKind, contractExpected, buildSample, buildVoidSample, onSampleFatal, resolveEvidence,
}) {
  const samples = [];
  let quotaAfter = initialQuota ?? null;
  let stopReason = null;
  let stopNextStep = null;
  let stoppedByNotTested = false;

  for (let idx = 1; idx <= count; idx += 1) {
    let res;
    try {
      res = await postWithSingleBusyRetry({ baseUrl, token, path, body, timeoutMs, busyRetryDelayMs, logStderr });
    } catch (err) {
      const voided = buildVoidSample(idx, err);
      samples.push(archive ? archive.appendSample(voided) : voided);
      stopReason = `第 ${idx} 次请求中途断开，该条样本已作废并停止后续样本`;
      stopNextStep = "检查 MOSS 进程与本机网络稳定性后重测。";
      break;
    }

    if (res.status !== 200) {
      const code = res.data?.error || `http_${res.status}`;
      stopReason = `${res.data?.message || `后端拒绝执行（HTTP ${res.status} ${code}）`}（${code}）`;
      stopNextStep = res.data?.next_step || (code === "quota_exhausted" ? QUOTA_REOPEN_HINT : "请按提示处理后重试。");
      stoppedByNotTested = true;
      break;
    }

    const d = res.data;
    const check = validateDebugResponse(contractKind, d, contractExpected);
    if (!check.ok) {
      const mismatchSample = {
        ...buildVoidSample(idx, new Error(check.reason)),
        provider_id: typeof d?.provider_id === "string" && d.provider_id ? d.provider_id : null,
        provider_name: typeof d?.provider_name === "string" && d.provider_name ? d.provider_name : null,
        model_id: typeof d?.model_id === "string" && d.model_id ? d.model_id : null,
        protocol: typeof d?.protocol === "string" && d.protocol ? d.protocol : null,
        category: "application",
        error: { code: "contract_mismatch", category: "application", message: check.reason },
      };
      samples.push(archive ? archive.appendSample(mismatchSample) : mismatchSample);
      stopReason = `第 ${idx} 次响应不符合契约（contract_mismatch）：${check.reason}`;
      stopNextStep = "检查 MOSS 后端调试接口返回字段是否符合契约，问题归属 MOSS。";
      break;
    }
    for (const n of check.notes) if (!notes.includes(n)) notes.push(n);

    if (d.quota) quotaAfter = d.quota;
    const sample = buildSample(idx, d);
    samples.push(archive ? archive.appendSample(sample) : sample);

    const fatalMsg = onSampleFatal?.(idx, d, sample);
    if (fatalMsg) {
      if (idx < count) {
        stopReason = fatalMsg;
        notes.push(fatalMsg);
      }
      break;
    }

    if (mayBill !== "no" && typeof d.quota?.remaining === "number" && d.quota.remaining < reservePerCall && idx < count) {
      stopReason = `第 ${idx} 次后 24 小时配额已用尽（剩余 ${d.quota.remaining}/${d.quota.limit ?? quotaLimit}），停止余下 ${count - idx} 次`;
      stopNextStep = QUOTA_REOPEN_HINT;
      stoppedByNotTested = true;
      notes.push(stopReason);
      break;
    }
  }

  const valid = samples.filter((s) => !s.voided).length;
  const passed = samples.filter((s) => s.ok && !s.voided).length;
  const failed = samples.filter((s) => !s.ok && !s.voided).length;
  const voided = samples.filter((s) => s.voided).length;

  let status;
  let exitCode;
  if (voided > 0) { status = "error"; exitCode = 1; }
  else if (failed > 0) { status = "failed"; exitCode = 1; }
  else if (valid === 0 || stoppedByNotTested) { status = "not_tested"; exitCode = 3; }
  else { status = "passed"; exitCode = 0; }

  return makeTargetResult(testDef, startedAt, {
    title,
    evidence: resolveEvidence ? resolveEvidence(samples, initialEvidence) : initialEvidence,
    status,
    exit_code: exitCode,
    valid_samples: valid,
    passed_samples: passed,
    failed_samples: failed,
    voided_samples: voided,
    duration_ms: valid === 0 && voided === 0 ? null : Date.now() - t0,
    reason: stopReason || (failed > 0 ? samples.find((s) => !s.ok && !s.voided)?.error?.message || null : null),
    next_step: stopNextStep,
    notes,
    quota_after: quotaAfter,
    samples,
  });
}

export async function runAiSlotTest({
  testDef, parsedFlags, archive, manifestState,
  busyRetryDelayMs = 2_000, timeoutMs = DEFAULT_SLOT_TIMEOUT_MS, logStderr = () => {},
}) {
  const flagMap = new Map(parsedFlags.map((f) => [f.flag, f.value]));
  const slot = flagMap.get("--slot");
  const validSlots = getValidSlots();
  if (!slot) throw makeArgError(`ai.slot 必须指定 --slot <槽位>（可选：${validSlots.join(", ")}）`);
  if (!validSlots.includes(slot)) throw makeArgError(`未知槽位 ${slot}（有效槽位：${validSlots.join(", ")}）`);
  const count = flagMap.has("--count") ? Number(flagMap.get("--count")) : (testDef.runner.default_count ?? 3);
  if (!Number.isInteger(count) || count < 1 || count > 100) throw makeArgError(`--count 必须为 1~100 的整数`);
  const acceptCost = Boolean(flagMap.get("--accept-cost"));
  const providerOverride = flagMap.get("--provider") || null;
  const modelOverride = flagMap.get("--model") || null;
  const title = `${testDef.title}（${slot}）`;
  const startedAt = new Date().toISOString();
  const t0 = Date.now();
  const notTested = (reason, nextStep, extra = {}) => makeTargetResult(testDef, startedAt, { title, slot, reason, next_step: nextStep, ...extra });

  if (!manifestState.connected) return notTested(`未连接 MOSS 调试接口：${manifestState.reason}`, manifestState.next_step);
  const { baseUrl, token, manifest } = manifestState;

  let targetMeta;
  if (flagMap.get("--list-models") || providerOverride || modelOverride) {
    let modelsRes;
    try {
      modelsRes = await debugFetch(baseUrl, token, `/debug/v1/ai/models?slot=${encodeURIComponent(slot)}`);
    } catch (err) {
      return notTested(`查询槽位候选模型时连接中断：${err?.message || err}`, "确认 MOSS 调试接口在线后重试。");
    }
    if (!modelsRes.ok) return notTested(modelsRes.data?.message || `无法读取候选模型（HTTP ${modelsRes.status}）`, modelsRes.data?.next_step || "检查调试接口状态。");
    const models = modelsRes.data?.models || [];
    if (flagMap.get("--list-models")) {
      return notTested("仅列出候选模型（--list-models），未执行实测", "选择模型后去掉 --list-models 运行测试。", { models });
    }
    const matched = models.find((m) => (!providerOverride || m.provider_id === providerOverride) && (!modelOverride || m.model_id === modelOverride));
    if (!matched) {
      return notTested(`指定的模型（provider=${providerOverride || "*"}, model=${modelOverride || "*"}）不在槽位 ${slot} 可用列表中，未用其他模型顶替`, "可加 --list-models 查看可用模型。");
    }
    targetMeta = { ...matched, bound: true, available: true };
  } else {
    const slotInfo = (manifest?.slots || []).find((s) => s.slot === slot) || null;
    if (!slotInfo?.bound) return notTested(slotInfo?.unavailable_reason || `槽位 ${slot} 尚未绑定模型`, slotInfo?.next_step || "请在 MOSS 桌面端「AI 中心」为该槽位绑定模型后再测。");
    if (slotInfo.available === false) return notTested(slotInfo.unavailable_reason || `槽位 ${slot} 当前不可用`, slotInfo.next_step || "请在 MOSS 桌面端检查该槽位状态。");
    targetMeta = slotInfo;
  }

  const mayBill = slot === "draw_image" ? "no" : String(targetMeta.may_bill || "unknown");
  const reserve = numOrNull(targetMeta.reserve) > 0 ? targetMeta.reserve : 1;
  const quotaRem = numOrNull(manifest?.quota?.remaining);
  const quotaLimit = numOrNull(manifest?.quota?.limit) ?? 100;
  if (mayBill !== "no" && !acceptCost) {
    return notTested(
      `槽位 ${slot} 可能产生上游费用（may_bill=${mayBill}），预计最多消耗 ${count * reserve} 次上游请求（${count} 轮 × 每次预留 ${reserve}；24h 配额剩余 ${quotaRem ?? "未知"}/${quotaLimit}）。未传 --accept-cost，未发任何请求`,
      `确认费用后加上 --accept-cost 重新运行：node scripts/ai-test.mjs run ai.slot --slot ${slot} --count ${count} --accept-cost`,
      { estimated_max_requests: count * reserve },
    );
  }
  if (mayBill !== "no" && quotaRem !== null && quotaRem < reserve) {
    return notTested(`24 小时调试配额不足（剩余 ${quotaRem}/${quotaLimit}，单次需预留 ${reserve}），未发请求`, QUOTA_REOPEN_HINT, { quota_after: manifest.quota });
  }

  const notes = [];
  if (slot === "voice_asr") notes.push("单测识别槽（voice_asr）发送的是 440 Hz 合成音，只说明通和快，不说明准；测真实人声识别准确率请用 voice.asr 或 voice.e2e。");
  if (slot === "draw_image") notes.push("draw_image 生图槽仅执行免费账号与连通检查，未触发真实付费生图。");
  let sawLocalGateway = targetMeta.protocol === "local_gateway";

  const hasExplicitTarget = Boolean(providerOverride || modelOverride);
  const body = {
    accept_cost: acceptCost,
    ...(hasExplicitTarget ? { provider_id: targetMeta.provider_id, model_id: targetMeta.model_id } : {}),
  };
  const initialEvidence = sawLocalGateway ? "local_real" : "cloud_real";

  const res = await runDebugSamplingLoop({
    testDef, title, startedAt, t0, count, baseUrl, token,
    path: `/debug/v1/ai/slots/${encodeURIComponent(slot)}/test`, body, timeoutMs, busyRetryDelayMs,
    mayBill, reservePerCall: reserve, quotaLimit, initialQuota: manifest?.quota, initialEvidence, notes, archive, logStderr,
    contractKind: "ai_slot",
    contractExpected: { slot, provider_id: targetMeta.provider_id || null, model_id: targetMeta.model_id || null },
    buildVoidSample: (idx, err) => ({
      schema_version: 1, at: new Date().toISOString(), test_id: testDef.id, domain: testDef.domain,
      mode: slot === "draw_image" ? "account" : "single", slot,
      provider_id: null, provider_name: null, model_id: null, protocol: null,
      sample_index: idx, cold: idx === 1, status: "error", ok: false, voided: true, evidence: initialEvidence,
      elapsed_ms: null, stages: null, first_token_ms: null, headers_ms: null, first_reasoning_ms: null,
      tool_call_ms: null, first_audio_ms: null, prepare_ms: null, http_status: null, fallback: false,
      input_source: null, category: "connectivity",
      error: { code: "connection_lost", category: "connectivity", message: `请求中途断开，该条作废：${err?.message || err}` },
      warning: null, child_archive_rel: null,
    }),
    buildSample: (idx, d) => {
      const proto = d.protocol ?? null;
      if (proto === "local_gateway") sawLocalGateway = true;
      return {
        schema_version: 1, at: new Date().toISOString(), test_id: testDef.id, domain: testDef.domain,
        mode: slot === "draw_image" ? "account" : "single", slot: d.slot,
        provider_id: d.provider_id,
        provider_name: d.provider_name ?? null,
        model_id: d.model_id,
        protocol: proto, sample_index: idx, cold: idx === 1,
        status: d.ok ? "passed" : "failed", ok: Boolean(d.ok), voided: false,
        evidence: proto === "local_gateway" ? "local_real" : "cloud_real",
        elapsed_ms: numOrNull(d.elapsed_ms), stages: d.stages ?? null,
        first_token_ms: null,
        headers_ms: numOrNull(d.stages?.headers_ms),
        first_reasoning_ms: numOrNull(d.stages?.first_reasoning_ms),
        tool_call_ms: numOrNull(d.stages?.tool_call_ms),
        first_audio_ms: null, prepare_ms: null,
        http_status: numOrNull(d.http_status), fallback: false, input_source: null,
        category: d.error?.category ?? null, error: d.error ?? null, warning: d.warning ?? null, child_archive_rel: null,
      };
    },
    onSampleFatal: (idx, d) => isFatalAuthOrQuotaSample(d)
      ? `第 ${idx} 次遇鉴权/权限/余额错误（http=${d.http_status ?? "null"}, category=${d.error?.category ?? "unknown"}），立即停止余下 ${count - idx} 次，不重试`
      : null,
    resolveEvidence: (samples, fallbackEv) => samples.at(-1)?.evidence || fallbackEv,
  });

  if (sawLocalGateway) {
    res.notes.push("经本机网关，无法确认实际模型是否在本机运行（网关可能转发至云端）。");
  }
  return { ...res, slot };
}

export async function runAiChainTest({
  testDef, parsedFlags, runtimeDir, archive, manifestState,
  busyRetryDelayMs = 2_000, timeoutMs = DEFAULT_CHAIN_TIMEOUT_MS, logStderr = () => {},
}) {
  const flagMap = new Map(parsedFlags.map((f) => [f.flag, f.value]));
  const count = flagMap.has("--count") ? Number(flagMap.get("--count")) : (testDef.runner.default_count ?? 2);
  if (!Number.isInteger(count) || count < 1 || count > 50) throw makeArgError(`--count 必须为 1~50 的整数`);
  const acceptCost = Boolean(flagMap.get("--accept-cost"));
  let localOverride = null;
  if (flagMap.has("--local-override")) {
    try {
      const p = JSON.parse(String(flagMap.get("--local-override")));
      if (!p || typeof p !== "object" || Array.isArray(p)) throw new Error("须为 JSON 对象");
      localOverride = p;
    } catch (err) { throw makeArgError(`--local-override 不是合法 JSON 对象：${err.message}`); }
  }

  const startedAt = new Date().toISOString();
  const t0 = Date.now();
  const notTested = (reason, nextStep, extra = {}) => makeTargetResult(testDef, startedAt, { reason, next_step: nextStep, ...extra });
  if (!manifestState.connected) return notTested(`未连接 MOSS 调试接口：${manifestState.reason}`, manifestState.next_step);

  const { baseUrl, token, manifest } = manifestState;
  const manifestEntry = (manifest?.tests || []).find((t) => t.path === "/debug/v1/voice/chain-test" || t.id === "ai.chain" || t.id === "voice.chain");
  // ai.chain 按需临时拉起本地模型，不要求 voice_service_running；只看 manifest 的 available
  if (manifestEntry?.available === false) {
    return notTested(manifestEntry.unavailable_reason || "语音整链测试当前不可用", manifestEntry.next_step || "请在 MOSS 语音中心检查 5 步模型配置。");
  }

  const boundVoice = (manifest?.slots || []).filter((s) => ["voice_asr", "voice_jev", "voice_llm", "voice_tts"].includes(s.slot) && s.bound);
  const inferredBill = boundVoice.length === 0 ? "unknown" : boundVoice.some((s) => s.may_bill === "yes") ? "yes" : boundVoice.some((s) => s.may_bill !== "no") ? "unknown" : "no";
  const mayBill = manifestEntry?.may_bill || inferredBill;
  const reserve = numOrNull(manifestEntry?.reserve) > 0 ? manifestEntry.reserve : 4;
  const quotaRem = numOrNull(manifest?.quota?.remaining);
  const quotaLimit = numOrNull(manifest?.quota?.limit) ?? 100;

  if (mayBill !== "no" && !acceptCost) {
    return notTested(
      `语音 5 步整链可能产生上游费用（may_bill=${mayBill}），预计最多消耗 ${count * reserve} 次上游请求（${count} 轮 × 每次预留 ${reserve}；24h 配额剩余 ${quotaRem ?? "未知"}/${quotaLimit}）。未传 --accept-cost，未发任何请求`,
      `确认费用后加上 --accept-cost 重新运行：node scripts/ai-test.mjs run ai.chain --count ${count} --accept-cost`,
      { estimated_max_requests: count * reserve },
    );
  }
  if (mayBill !== "no" && quotaRem !== null && quotaRem < reserve) {
    return notTested(`24 小时调试配额不足（剩余 ${quotaRem}/${quotaLimit}，单次整链需预留 ${reserve}），未发请求`, QUOTA_REOPEN_HINT, { quota_after: manifest.quota });
  }

  const picked = pickChainRecording(runtimeDir, { speaker: flagMap.get("--speaker") || "", explicitAudioPath: flagMap.get("--audio") || null });
  const body = {
    accept_cost: acceptCost,
    ...(picked.found && picked.audio_wav_base64 ? { audio_wav_base64: picked.audio_wav_base64 } : {}),
    ...(flagMap.get("--prompt") ? { prompt_text: flagMap.get("--prompt") } : {}),
    ...(localOverride ? { local_override: localOverride } : {}),
  };

  const notes = picked.found ? [`音频来源：本机真人录音（说话人=${picked.speaker || "指定文件"}，条目=${picked.recording_id}）。`] : [];
  let usedSynthesized = !picked.found;
  let sawFallback = false;
  let sawLocalGateway = false;

  const jevSlot = (manifest?.slots || []).find((s) => s.slot === "voice_jev");
  const jevBound = jevSlot ? Boolean(jevSlot.bound) : true;

  const res = await runDebugSamplingLoop({
    testDef, title: testDef.title, startedAt, t0, count, baseUrl, token,
    path: "/debug/v1/voice/chain-test", body, timeoutMs, busyRetryDelayMs,
    mayBill, reservePerCall: reserve, quotaLimit, initialQuota: manifest?.quota, initialEvidence: "cloud_real", notes, archive, logStderr,
    contractKind: "ai_chain",
    contractExpected: { jevBound },
    buildVoidSample: (idx, err) => ({
      schema_version: 1, at: new Date().toISOString(), test_id: testDef.id, domain: testDef.domain,
      mode: "chain", slot: "voice_chain", provider_id: "chain", provider_name: "整链", model_id: picked.input_source,
      protocol: null, sample_index: idx, cold: idx === 1, status: "error", ok: false, voided: true, evidence: "cloud_real",
      elapsed_ms: null, first_token_ms: null, headers_ms: null, first_reasoning_ms: null, first_audio_ms: null, prepare_ms: null,
      stages: null, http_status: null, fallback: false, input_source: picked.input_source, category: "connectivity",
      error: { code: "connection_lost", category: "connectivity", message: `整链请求中途断开，该条作废：${err?.message || err}` },
      warning: null, steps: [], child_archive_rel: null,
    }),
    buildSample: (idx, d) => {
      const steps = Array.isArray(d.steps) ? d.steps : [];
      const inputSource = d.input_source || picked.input_source;
      if (inputSource === "synthesized") usedSynthesized = true;
      const hasFallback = steps.some((st) => st?.key === "tts" && st.fallback === true);
      if (hasFallback) sawFallback = true;
      const executed = steps.filter((st) => st && st.status !== "not_run");
      if (executed.some((st) => st.source === "local_gateway")) sawLocalGateway = true;
      const sampleHasCloud = executed.some((st) => st.source === "cloud" || st.source === "colab");
      const primaryOk = Boolean(d.ok) && !hasFallback;
      const failedStepObj = steps.find((st) => st?.status === "failed") || null;
      return {
        schema_version: 1, at: new Date().toISOString(), test_id: testDef.id, domain: testDef.domain,
        mode: "chain", slot: "voice_chain", provider_id: "chain", provider_name: "整链", model_id: inputSource,
        protocol: null, sample_index: idx, cold: idx === 1,
        status: primaryOk ? "passed" : "failed", ok: primaryOk, voided: false,
        evidence: executed.length > 0 && !sampleHasCloud ? "local_real" : "cloud_real",
        elapsed_ms: numOrNull(d.total_ms),
        first_token_ms: null,
        headers_ms: null,
        first_reasoning_ms: null,
        first_audio_ms: numOrNull(d.first_audio_ms),
        prepare_ms: numOrNull(d.prepare_ms),
        stages: null, http_status: null, fallback: hasFallback, input_source: inputSource,
        failed_step: d.failed_step ?? (hasFallback ? "tts" : null),
        recognized_chars: d.recognized_chars ?? null, reply_chars: d.reply_chars ?? null,
        category: failedStepObj?.category ?? null,
        error: primaryOk
          ? null
          : hasFallback && d.ok
            ? { code: "tts_fallback_substituted", category: failedStepObj?.category ?? "other", message: "主合成未通过，由备用合成顶替" }
            : { code: d.failed_step || "chain_failed", category: failedStepObj?.category || "unknown", message: `整链失败于步骤 ${d.failed_step || "未知"}` },
        warning: null, steps, child_archive_rel: null,
      };
    },
    onSampleFatal: (idx, d) => {
      const fatalStep = (Array.isArray(d.steps) ? d.steps : []).find(
        (st) => st?.status === "failed" && ["authentication", "authorization", "quota"].includes(String(st.category || "")),
      );
      return fatalStep ? `第 ${idx} 次步骤 ${fatalStep.key} 遇鉴权/权限/余额错误（category=${fatalStep.category}），立即停止余下 ${count - idx} 次，不重试` : null;
    },
    resolveEvidence: (samples) => {
      const steps = samples.flatMap((s) => (Array.isArray(s.steps) ? s.steps : [])).filter((st) => st && st.status !== "not_run");
      return steps.length > 0 && !steps.some((st) => st.source === "cloud" || st.source === "colab") ? "local_real" : "cloud_real";
    },
  });

  if (usedSynthesized) res.notes.unshift("⚠ 音频来源：合成声音（未在本机真人录音目录找到可用录音；结果不能替代真人录音或真小智麦克风实测）。");
  if (sawFallback) res.notes.unshift("⚠ 主合成未通过，由备用合成顶替（该样本不算主链通过）。");
  if (sawLocalGateway) res.notes.push("经本机网关，无法确认实际模型是否在本机运行（网关可能转发至云端）。");
  return res;
}

function estimateCorpusCount(corpusPath, fallbackCount) {
  try {
    if (!corpusPath || !existsSync(corpusPath)) return fallbackCount;
    const p = JSON.parse(readFileSync(corpusPath, "utf8"));
    return Array.isArray(p) ? p.length : (p?.turns || p?.sentences || p?.items)?.length ?? fallbackCount;
  } catch { return fallbackCount; }
}

const childOut = (status, exit_code, evidence, valid_samples = 0, passed_samples = 0, failed_samples = 0, reason = null, next_step = null) => ({
  status, exit_code, evidence, valid_samples, passed_samples, failed_samples, reason, next_step,
});

const CHILD_TRANSLATORS = {
  laser_sim_common: ({ childExitCode, summary, defaultEvidence }) => {
    if (childExitCode === 2 || (summary?.safetyViolationCount ?? 0) > 0) {
      return childOut("failed", 2, defaultEvidence, summary?.totalScenarios ?? 0, summary?.passedScenarios ?? 0, summary?.failedScenarios ?? 1, `发现安全类不变量违反（${summary?.safetyViolationCount ?? 1} 项）`, "查看子归档 report.md 与 invariants.jsonl。");
    }
    if (!summary) return childOut("error", 1, defaultEvidence, 0, 0, 0, `子脚本未生成 summary.json（exit=${childExitCode}）`, "检查 stderr 与 moss-host 构建状态。");
    const total = Number(summary.totalScenarios) || 0;
    const passed = Number(summary.passedScenarios) || 0;
    const failed = Number(summary.failedScenarios) || Math.max(0, total - passed);
    if (total === 0) return childOut("error", 1, defaultEvidence, 0, 0, 0, "实际执行场景数为 0，拒绝判为通过", "检查 --scenario 参数是否匹配场景集。");
    if (childExitCode !== 0 || failed > 0 || (summary.errorViolationCount ?? 0) > 0) {
      return childOut("failed", 1, defaultEvidence, total, passed, Math.max(failed, 1), `场景未全部通过（通过 ${passed}/${total}，一般失败 ${summary.errorViolationCount ?? 0}）`, "查看子归档 report.md 定位失败场景。");
    }
    return childOut("passed", 0, defaultEvidence, passed, passed, 0);
  },

  laser_readonly: ({ childExitCode, summary }) => {
    if (summary?.precheckBlocked === true) return childOut("not_tested", 3, "device_readonly", 0, 0, 0, summary.blockReason || "L1 只读核对预检未通过（未触碰设备）", "确认 MOSS 运行中、激光机已连接且空闲后重试。");
    if (childExitCode === 2 || (summary?.safetyViolationCount ?? 0) > 0) return childOut("failed", 2, "device_readonly", summary?.connected ? 1 : 0, 0, 1, `L1 只读核对发现安全类问题（${summary?.safetyViolationCount ?? 1} 项）`, "查看子归档 report.md 与 firmware.json。");
    if (!summary) return childOut("error", 1, "device_readonly", 0, 0, 0, `L1 脚本未生成 summary.json（exit=${childExitCode}）`, "检查 MOSS 运行状态与 stderr。");
    if (summary.connected !== true) return childOut("not_tested", 3, "device_readonly", 0, 0, 0, "未成功连通激光机（summary.connected !== true），拒绝判为通过", "请先在 MOSS 桌面工作台连接激光雕刻机并完成握手。");
    return childExitCode === 0 ? childOut("passed", 0, "device_readonly", 1, 1, 0) : childOut("failed", 1, "device_readonly", 1, 0, 1, `L1 只读核对失败（exit=${childExitCode}）`, "查看子归档 report.md。");
  },

  laser_dryrun: ({ childExitCode, summary }) => {
    if (summary?.precheckBlocked === true) return childOut("not_tested", 3, "device_dryrun", 0, 0, 0, summary.precheckReason || summary.blockReason || "L2 空跑预检未通过（未触碰设备）", "确认激光机已连且空闲，并由用户在桌面手动打开空跑开关。");
    if (childExitCode === 2 || (summary?.safetyViolationCount ?? 0) > 0) {
      const total = Number(summary?.totalScenarios) || 0;
      const passed = Number(summary?.passedScenarios) || 0;
      return childOut("failed", 2, "device_dryrun", total, passed, Math.max(1, total - passed), `L2 真机空跑发现安全类违反（${summary?.safetyViolationCount ?? 1} 项）`, "立即检查子归档 report.md 与 status-reports.jsonl。");
    }
    if (!summary) return childOut("error", 1, "device_dryrun", 0, 0, 0, `L2 脚本未生成 summary.json（exit=${childExitCode}）`, "检查 MOSS 运行状态与 stderr。");
    const total = Number(summary.totalScenarios) || 0;
    const passed = Number(summary.passedScenarios) || 0;
    if (total === 0) return childOut("error", 1, "device_dryrun", 0, 0, 0, "L2 实际执行场景数为 0，拒绝判为通过", "核对 --scenario 名称与机器状态。");
    if (childExitCode !== 0 || passed < total || (summary.errorViolationCount ?? 0) > 0) {
      return childOut("failed", 1, "device_dryrun", total, passed, Math.max(1, total - passed), `L2 空跑存在失败场景（通过 ${passed}/${total}，一般失败 ${summary.errorViolationCount ?? 0}）`, "查看子归档 report.md。");
    }
    return childOut("passed", 0, "device_dryrun", passed, passed, 0);
  },

  voice_tts: ({ childExitCode, summary, stderr, combinedOut, cloudIncluded }) => {
    const ev = summary?.cloud_included ? "cloud_real" : (cloudIncluded ? "cloud_real" : "local_real");
    if (childExitCode === 2) return childOut("error", 4, ev, 0, 0, 0, `tts-bench 参数错误：${stderr.trim() || "请检查参数"}`, "使用 describe voice.tts 查看合法参数。");
    if (!summary) {
      const notConn = /找不到调试令牌|调试令牌|无法连接|ECONNREFUSED|401|403|未运行|无可运行|未找到/i.test(combinedOut);
      return childOut(notConn ? "not_tested" : "error", notConn ? 3 : 1, ev, 0, 0, 0, stderr.trim() || `tts-bench 未生成 summary.json（exit=${childExitCode}）`, notConn ? "确认调试开关与本地 TTS 模型就绪后重试。" : "检查 stderr 排查错误。");
    }
    const total = Number(summary.counts?.total_tasks) || 0;
    const passed = Number(summary.counts?.succeeded) || 0;
    const failed = Number(summary.counts?.failed) || 0;
    if (total === 0) {
      const noModels = (Number(summary.counts?.models_tested) || 0) === 0;
      return childOut(noModels ? "not_tested" : "error", noModels ? 3 : 1, ev, 0, 0, 0, noModels ? "无可运行的合成模型（models_tested=0）" : "合成样本数为 0，拒绝判为通过", "在语音中心下载本地合成模型，或显式传 --models cloud --accept-cost。");
    }
    if (childExitCode !== 0 || failed > 0) return childOut("failed", 1, ev, total, passed, Math.max(failed, 1), `TTS 横评存在失败句（成功 ${passed}/${total}，失败 ${failed}）`, "查看子归档 report.md 与 results.jsonl。");
    return childOut("passed", 0, ev, passed, passed, 0);
  },

  voice_asr: ({ childExitCode, resultsJsonlCount, resultsJsonlOkCount, resultsJsonlBadLines = 0, stderr, combinedOut, cloudIncluded }) => {
    const ev = cloudIncluded ? "cloud_real" : "local_real";
    const total = Number(resultsJsonlCount) || 0;
    const ok = Number(resultsJsonlOkCount) || 0;
    const bad = Number(resultsJsonlBadLines) || 0;
    const failed = Math.max(0, total - ok);
    if (total === 0 && bad === 0) {
      const missing = /未找到已标注|未找到可用的本地或云端识别模型|找不到 moss-voice-local/i.test(combinedOut);
      return childOut(missing ? "not_tested" : "error", missing ? 3 : 1, ev, 0, 0, 0, stderr.trim() || "离线识别测评未产出有效样本（n=0）", missing ? "先开启过程记录并完成真值标注、安装本地识别模型。" : "检查 stderr。");
    }
    if (childExitCode !== 0 || failed > 0 || bad > 0 || ok === 0) {
      return childOut("failed", 1, ev, total, ok, Math.max(1, failed + bad), `离线识别测评存在失败样本或损坏记录（成功 ${ok}、失败 ${failed}、坏行 ${bad}）`, "查看子归档 report.md 与 results.jsonl。");
    }
    return childOut("passed", 0, ev, ok, ok, 0);
  },

  voice_device: ({ childExitCode, summary, stderr, combinedOut }) => {
    if (!summary) {
      const missing = /未检测到在线小智|缺唤醒词录音|缺少真人录音|未找到.*录音|找不到调试令牌|调试令牌|无法连接|ECONNREFUSED|401|403|未运行/i.test(combinedOut);
      return childOut(missing ? "not_tested" : "error", missing ? 3 : 1, "device_real", 0, 0, 0, stderr.trim() || `未生成 summary.json（exit=${childExitCode}）`, missing ? "确认小智在线、调试开关已开且真人录音就绪。" : "检查 stderr。");
    }
    const executed = Number(summary.counts?.executed) || 0;
    const passed = Number(summary.counts?.passed) || 0;
    const failed = Number(summary.counts?.failed) || 0;
    if (executed === 0) return childOut("not_tested", 3, "device_real", 0, 0, 0, summary.stop_reason || "实际执行轮次为 0，拒绝判为通过", "确认设备在线且具备可用语料/真人录音。");
    if (childExitCode !== 0 || failed > 0 || Boolean(summary.stop_reason)) {
      return childOut("failed", 1, "device_real", executed, passed, Math.max(failed, 1), summary.stop_reason || `存在失败轮次（通过 ${passed}/${executed}，失败 ${failed}）`, "查看子归档 report.md 与 timeline.txt。");
    }
    return childOut("passed", 0, "device_real", passed, passed, 0);
  },

  voice_regression: ({ childExitCode, summary, stderr, combinedOut, defaultEvidence, cloudIncluded }) => {
    const isAsrOnly = summary?.mode === "asr-only" || defaultEvidence !== "device_real";
    const ev = isAsrOnly ? (cloudIncluded ? "cloud_real" : "local_real") : "device_real";
    if (!summary) {
      const missing = /回归集为空|未找到.*回归|未检测到在线小智|找不到调试令牌|找不到 moss-voice-local|未找到可用的/i.test(combinedOut);
      return childOut(missing ? "not_tested" : "error", missing ? 3 : 1, ev, 0, 0, 0, stderr.trim() || `未生成 summary.json（exit=${childExitCode}）`, missing ? "确认已有回归用例与对应设备/模型。" : "检查 stderr。");
    }
    const executed = isAsrOnly ? Number(summary.counts?.checked_cases) || 0 : Number(summary.counts?.executed) || 0;
    const passed = isAsrOnly ? Number(summary.counts?.passed_cases) || 0 : Number(summary.counts?.passed) || 0;
    const failed = isAsrOnly ? Number(summary.counts?.failed_cases) || 0 : Number(summary.counts?.failed) || 0;
    if (executed === 0) return childOut("not_tested", 3, ev, 0, 0, 0, summary.stop_reason || "实际核对用例数为 0，拒绝判为通过", "确认回归用例包含期望字段。");
    if (childExitCode !== 0 || failed > 0 || summary.stopped_early) {
      return childOut("failed", 1, ev, executed, passed, Math.max(failed, 1), summary.stop_reason || `回归回放未全部通过（通过 ${passed}/${executed}，失败 ${failed}）`, "查看子归档 report.md。");
    }
    return childOut("passed", 0, ev, passed, passed, 0);
  },

  voice_endpoint_review: ({ childExitCode, summary, stdout, stderr }) => {
    let parsed = summary;
    if (!parsed && stdout.trim()) { try { parsed = JSON.parse(stdout); } catch { parsed = null; } }
    if (!parsed) return childOut(childExitCode === 0 ? "error" : "failed", 1, "local_real", 0, 0, 0, stderr.trim() || "未解析到判停复盘 JSON 输出", "检查过程记录目录权限与文件内容。");
    const turns = Number(parsed.speculative_turns) || 0;
    return turns === 0
      ? childOut("not_tested", 3, "local_real", 0, 0, 0, "过程记录里没有静音判停样本（speculative_turns=0）", "在语音中心开启完整过程记录并积累对话后再试。")
      : childOut("passed", 0, "local_real", turns, turns, 0);
  },

  ui_browser: ({ childExitCode, stdout, stderr, combinedOut }) => {
    if (childExitCode === 2) return childOut("error", 4, "software", 0, 0, 0, `浏览器测试参数错误：${stderr.trim() || "请检查参数"}`, "检查 --filter / --jobs。");
    if (/未匹配到任何前端浏览器测试文件/.test(combinedOut)) return childOut("not_tested", 3, "software", 0, 0, 0, "未匹配到任何前端浏览器测试文件", "检查 --filter 过滤词。");
    const passCount = (stdout.match(/^\s*PASS\s+/gm) || []).length;
    const failCount = (combinedOut.match(/^\s*FAIL\s+/gm) || []).length;
    if (passCount + failCount === 0) return childOut("error", 1, "software", 0, 0, 0, `未检测到有效浏览器测试样本（exit=${childExitCode}）`, "检查 Playwright 安装与 stderr。");
    if (childExitCode !== 0 || failCount > 0) return childOut("failed", 1, "software", passCount + failCount, passCount, Math.max(failCount, 1), `前端浏览器测试存在失败项（通过 ${passCount}，失败 ${failCount}）`, "查看 stderr。");
    return childOut("passed", 0, "software", passCount, passCount, 0);
  },

  ui_e2e: ({ childExitCode, stdout, combinedOut }) => {
    if (/找不到 moss-host/.test(combinedOut)) return childOut("not_tested", 3, "simulated", 0, 0, 0, "找不到 moss-host 可执行文件", "先运行 cargo build -p moss-host --release。");
    const sumNums = (re) => (stdout.match(re) || []).reduce((s, m) => s + Number(m.replace(/\D+/g, "")), 0);
    const passed = sumNums(/# pass (\d+)/g);
    const failed = sumNums(/# fail (\d+)/g);
    if (childExitCode !== 0 || failed > 0) return childOut("failed", 1, "simulated", passed + failed, passed, Math.max(failed, 1), `端到端测试失败（exit=${childExitCode}，通过 ${passed}，失败 ${failed}）`, "查看日志定位失败用例。");
    if (passed === 0) return childOut("error", 1, "simulated", 0, 0, 0, "端到端测试未解析到有效通过样本（passed=0），拒绝判为通过", "检查 E2E 测试输出。");
    return childOut("passed", 0, "simulated", passed, passed, 0);
  },
};

export function translateChildScriptOutcome(input) {
  const { kind, stdout = "", stderr = "", defaultEvidence = "software" } = input;
  const ctx = { ...input, stdout, stderr, combinedOut: `${stdout}\n${stderr}`, defaultEvidence };
  const fn =
    kind === "laser_sim" || kind === "laser_gcode" ? CHILD_TRANSLATORS.laser_sim_common
      : kind === "voice_live" || kind === "voice_e2e" ? CHILD_TRANSLATORS.voice_device
        : CHILD_TRANSLATORS[kind];
  return fn ? fn(ctx) : childOut("error", 1, defaultEvidence, 0, 0, 0, `未知子脚本类型：${kind}`, "检查 registry.json。");
}

function readJsonQuiet(filePath) {
  if (!existsSync(filePath)) return null;
  try { return JSON.parse(readFileSync(filePath, "utf8")); } catch { return null; }
}

export function countResultsJsonl(filePath) {
  if (!existsSync(filePath)) return { total: 0, ok: 0, failed: 0, badLines: 0 };
  let total = 0, ok = 0, failed = 0, badLines = 0;
  for (const rawLine of readFileSync(filePath, "utf8").split("\n")) {
    const line = rawLine.trim();
    if (!line) continue;
    try {
      const obj = JSON.parse(line);
      total += 1;
      if (obj.error) failed += 1;
      else ok += 1;
    } catch {
      badLines += 1;
    }
  }
  return { total, ok, failed, badLines };
}

function spawnNodeScript(scriptAbs, args, { cwd = REPO_ROOT, onChild = null, forwardToStderr = false } = {}) {
  return new Promise((resolvePromise) => {
    const child = spawn(process.execPath, [scriptAbs, ...args], { cwd, env: process.env, stdio: ["ignore", "pipe", "pipe"] });
    onChild?.(child);
    let stdout = "", stderr = "";
    child.stdout.on("data", (c) => { const s = String(c); stdout += s; if (forwardToStderr) process.stderr.write(s); });
    child.stderr.on("data", (c) => { const s = String(c); stderr += s; if (forwardToStderr) process.stderr.write(s); });
    child.once("error", (err) => { onChild?.(null); resolvePromise({ code: 1, signal: null, stdout, stderr: `${stderr}\n${err.message}` }); });
    child.once("exit", (code, signal) => { onChild?.(null); resolvePromise({ code: code ?? 1, signal, stdout, stderr }); });
  });
}

const hasHostBinary = () => { try { resolveHostBinary(REPO_ROOT); return true; } catch { return false; } };
const hasPlaywrightInstalled = () => existsSync(join(REPO_ROOT, "frontend", "node_modules", "playwright"));

export async function runScriptTest({ testDef, parsedFlags, runtimeDir, archive, manifestState, redactOpts, jsonMode = false, onChild = null }) {
  const kind = testDef.runner.kind;
  const scriptAbs = resolve(REPO_ROOT, testDef.runner.script);
  const flagMap = new Map();
  for (const { flag, value } of parsedFlags) {
    flagMap.set(flag, flagMap.has(flag) ? [].concat(flagMap.get(flag), value) : value);
  }
  const acceptCost = Boolean(flagMap.get("--accept-cost"));
  const validatedScenarios = resolveValidatedScenarios(testDef, parsedFlags);
  const startedAt = new Date().toISOString();
  const t0 = Date.now();
  const baseNotes = kind === "voice_live" ? ["文字注入，没有经过麦克风"] : [];
  const notTested = (reason, nextStep, extra = {}) =>
    makeTargetResult(testDef, startedAt, { reason, next_step: nextStep, ...extra, notes: [...baseNotes, ...(extra.notes || [])] });

  // 1. 前提与费用门禁（未过门禁 0 次子进程、0 次上游请求）
  if ((kind === "laser_sim" || kind === "laser_gcode" || kind === "ui_e2e") && !hasHostBinary()) {
    return notTested("找不到已构建的 moss-host 可执行文件", "先执行 cargo build -p moss-host --release。");
  }
  if ((kind === "ui_browser" || (kind === "ui_e2e" && !flagMap.get("--api-only"))) && !hasPlaywrightInstalled()) {
    return notTested("未安装前端 Playwright 依赖（frontend/node_modules/playwright 不存在）", "在 frontend/ 执行 npm ci 安装依赖（ui.e2e 可加 --api-only）。");
  }
  if (kind === "laser_readonly" || kind === "laser_dryrun") {
    const probe = await probeLocalLaserWeb({ runtimeDir });
    if (!probe.reachable) return notTested(`未连接 MOSS 激光服务：${probe.reason}`, probe.next_step);
    if (probe.laser_connected !== true) {
      return notTested(
        probe.laser_connected === null ? `无法读取激光机连接状态（${probe.reason}），按未测处理` : "当前未连接激光雕刻机（laser_connected=false，未触碰设备）",
        "请用户先在 MOSS 桌面工作台实时连接激光雕刻机并完成握手。",
      );
    }
    if (probe.laser_idle !== true) {
      return notTested(
        probe.laser_idle === null ? "无法读取激光任务占用状态（stop-targets 失败），按未测处理" : `检测到运行中或待确认停机激光任务（${probe.busy_jobs.length} 项），已中止且未触碰设备`,
        "请等待当前任务完成或确认停机，并确保本机 MOSS 接口正常。",
      );
    }
    if (kind === "laser_dryrun" && probe.laser_dry_run_enabled !== true) {
      return notTested("桌面端「允许 AI 真机空跑测试（不出光、限速）」开关未开启（绝不代开开关）", "请用户在桌面「AI 中心 › AI 测试与验收 › 激光雕刻机测试」手动打开空跑开关。");
    }
  }

  let cloudIncluded = false;
  let effectiveModelsArg = null;
  const isRegressionAsrOnly = kind === "voice_regression" && Boolean(flagMap.get("--asr-only"));

  if (kind === "voice_asr" || isRegressionAsrOnly) {
    const rawModels = flagMap.get("--models");
    const installedLocal = discoverInstalledLocalModels(runtimeDir).map((m) => m.id);
    if (rawModels) {
      const tokens = String(rawModels).split(",").map((s) => s.trim()).filter(Boolean);
      if (tokens.length === 0) throw makeArgError("--models 不能为空");
      for (const tok of tokens) {
        if (tok === "cloud" || tok.startsWith("cloud:")) cloudIncluded = true;
        else if (!LOCAL_ASR_ID_SET.has(tok)) throw makeArgError(`未知识别模型：${tok}（本地：${[...LOCAL_ASR_ID_SET].join(", ")}，云端：cloud）`);
      }
      if (cloudIncluded && !acceptCost) {
        const cDir = flagMap.get("--corpus-dir") ? resolve(String(flagMap.get("--corpus-dir"))) : join(runtimeDir, "asr-corpus");
        const tDir = flagMap.get("--corpus-dir") ? null : resolveProcessTraceDir(runtimeDir);
        const count = kind === "voice_asr" ? loadLabeledCorpus(cDir, tDir).length : 0;
        const nCount = String(flagMap.get("--noise-levels") || "0,888,999").split(",").filter(Boolean).length;
        return notTested(`--models 包含云端识别（cloud），预计最多 ${count > 0 ? count * nCount : "按已标注语料×噪声档位"} 次请求。未传 --accept-cost，未启动测评`, "确认费用后加 --accept-cost，或去掉 cloud 仅测本地。", { evidence: "cloud_real" });
      }
      effectiveModelsArg = tokens.join(",");
    } else {
      if (installedLocal.length === 0) return notTested("运行目录中未找到已安装的本地识别模型（默认不调用云端识别）", "请先下载本地识别模型，或经用户同意后传 --models cloud --accept-cost。", { evidence: "local_real" });
      effectiveModelsArg = installedLocal.join(",");
    }
    if (effectiveModelsArg.split(",").some((t) => LOCAL_ASR_ID_SET.has(t.trim())) && !resolveHelperExe("")) {
      return notTested("找不到本地识别辅助程序 moss-voice-local", "由开发者或 AI 构建/安装 moss-voice-local。", { evidence: "local_real" });
    }
    if (kind === "voice_asr") {
      const cDir = flagMap.get("--corpus-dir") ? resolve(String(flagMap.get("--corpus-dir"))) : join(runtimeDir, "asr-corpus");
      const tDir = flagMap.get("--corpus-dir") ? null : resolveProcessTraceDir(runtimeDir);
      if (loadLabeledCorpus(cDir, tDir).length === 0) return notTested("未找到已标注的识别语料（.label.json）", "请在语音中心开启过程记录与录音并完成真值标注。", { evidence: cloudIncluded ? "cloud_real" : "local_real" });
    }
  }

  if (kind === "voice_tts") {
    const rawModels = flagMap.get("--models");
    if (rawModels) {
      const toks = String(rawModels).split(",").map((s) => s.trim().toLowerCase()).filter(Boolean);
      const primaryTts = (manifestState.manifest?.slots || []).find((s) => s.slot === "voice_tts");
      if (toks.includes("cloud") || (toks.includes("primary") && (!primaryTts || primaryTts.may_bill !== "no"))) cloudIncluded = true;
      if (cloudIncluded && !acceptCost) {
        const est = estimateCorpusCount(flagMap.get("--corpus") ? resolve(String(flagMap.get("--corpus"))) : join(REPO_ROOT, "scripts", "voice-bench", "tts-corpus.json"), 10);
        return notTested(`voice.tts 包含云端合成（--models ${rawModels}），预计最多发送 ${est} 次请求。未传 --accept-cost，未启动横评`, "征得用户同意后加 --accept-cost，或省略 --models 仅测本地。", { evidence: "cloud_real" });
      }
    }
    if (!manifestState.connected) return notTested(`未连接 MOSS 调试接口：${manifestState.reason}`, manifestState.next_step, { evidence: cloudIncluded ? "cloud_real" : "local_real" });
    if (manifestState.manifest?.voice_service_running === false) return notTested("内置语音服务未运行", "请在桌面「语音中心 › 服务」启动内置语音服务。", { evidence: cloudIncluded ? "cloud_real" : "local_real" });
  }

  if (kind === "voice_live" || kind === "voice_e2e" || (kind === "voice_regression" && !isRegressionAsrOnly)) {
    if (!acceptCost) {
      const defCorpus = kind === "voice_live" ? join(REPO_ROOT, "scripts", "voice-bench", "live-corpus.json") : kind === "voice_e2e" ? join(REPO_ROOT, "scripts", "voice-bench", "e2e-corpus.json") : null;
      const est = defCorpus ? estimateCorpusCount(flagMap.get("--corpus") ? resolve(String(flagMap.get("--corpus"))) : defCorpus, 8) : "按回归用例数";
      return notTested(`真小智测试（${testDef.id}）不受 24 小时 100 次调试配额限制，可能产生云端费用（预计约 ${est} 轮）。未传 --accept-cost，未启动测试`, "请先征得用户同意后再加 --accept-cost 重新运行。");
    }
    if (!manifestState.connected) return notTested(`未连接 MOSS 调试接口：${manifestState.reason}`, manifestState.next_step);
    if (manifestState.manifest?.voice_service_running === false) return notTested("内置语音服务未运行", "请在桌面「语音中心 › 服务」启动内置语音服务。");
  }

  if (kind === "voice_endpoint_review" && !existsSync(resolveProcessTraceDir(runtimeDir))) {
    return notTested("运行目录中不存在完整过程记录目录（logs/process-trace）", "请在语音中心开启完整过程记录并用小智对话后再复盘。");
  }

  // 2. 组装子脚本参数并执行
  const childSlug = testDef.id.replace(/[^a-z0-9._-]+/gi, "-");
  const childOutDir = archive ? join(archive.archiveDir, "child", childSlug) : null;
  if (childOutDir) mkdirSync(childOutDir, { recursive: true });

  const childArgs = kind === "laser_gcode" ? ["--scenario", validatedScenarios.join(",")] : [];
  for (const { flag, value } of parsedFlags) {
    if (flag === "--accept-cost" || (kind === "laser_gcode" && flag === "--scenario") || ((kind === "voice_asr" || kind === "voice_regression") && flag === "--models")) continue;
    childArgs.push(...(value === true ? [flag] : [flag, String(value)]));
  }
  if (effectiveModelsArg && (kind === "voice_asr" || isRegressionAsrOnly)) childArgs.push("--models", effectiveModelsArg);
  if (["laser_readonly", "laser_dryrun", "voice_asr", "voice_tts", "voice_live", "voice_e2e", "voice_regression"].includes(kind)) childArgs.push("--runtime-dir", resolve(runtimeDir));
  if (childOutDir && ["laser_sim", "laser_gcode", "laser_readonly", "laser_dryrun", "voice_asr", "voice_tts", "voice_live", "voice_e2e", "voice_regression"].includes(kind)) childArgs.push("--out-dir", childOutDir);
  if (kind === "voice_endpoint_review") childArgs.push("--dir", resolveProcessTraceDir(runtimeDir), "--json");

  const runOut = await spawnNodeScript(scriptAbs, childArgs, { cwd: REPO_ROOT, onChild, forwardToStderr: !jsonMode });
  const childSummary = childOutDir ? readJsonQuiet(join(childOutDir, "summary.json")) : null;
  const rStats = kind === "voice_asr" && childOutDir ? countResultsJsonl(join(childOutDir, "results.jsonl")) : null;
  const translated = translateChildScriptOutcome({
    kind, childExitCode: runOut.code, summary: childSummary,
    resultsJsonlCount: rStats?.total ?? null, resultsJsonlOkCount: rStats?.ok ?? null, resultsJsonlBadLines: rStats?.badLines ?? 0,
    stdout: runOut.stdout, stderr: runOut.stderr,
    defaultEvidence: isRegressionAsrOnly ? (cloudIncluded ? "cloud_real" : "local_real") : testDef.evidence,
    cloudIncluded,
  });

  const childRel = archive && childOutDir && existsSync(childOutDir) ? toSafeRelativeArchivePath(archive.archiveDir, childOutDir) : null;
  const elapsedMs = Date.now() - t0;
  const samples = [];
  if (translated.status !== "not_tested") {
    const sample = {
      schema_version: 1, at: new Date().toISOString(), test_id: testDef.id, title: testDef.title, domain: testDef.domain,
      mode: "script", slot: null, provider_id: testDef.domain, provider_name: testDef.domain, model_id: testDef.id, protocol: null,
      sample_index: 1, cold: true, status: translated.status, ok: translated.status === "passed", voided: false,
      evidence: translated.evidence, elapsed_ms: elapsedMs, stages: null, first_token_ms: null, headers_ms: null,
      first_reasoning_ms: null, first_audio_ms: null, prepare_ms: null, http_status: null, fallback: false,
      input_source: null, category: null,
      error: translated.status === "passed" ? null : { code: `exit_${translated.exit_code}`, category: "unknown", message: translated.reason || "子脚本执行未通过" },
      warning: null, child_archive_rel: childRel, valid_sub_samples: translated.valid_samples,
    };
    samples.push(archive ? archive.appendSample(sample) : sample);
  }

  return makeTargetResult(testDef, startedAt, {
    ...translated,
    duration_ms: translated.status === "not_tested" ? null : elapsedMs,
    child_archive_rel: childRel,
    reason: translated.reason ? redactAiText(translated.reason, redactOpts) : null,
    notes: baseNotes,
    samples,
  });
}

export async function runDoctor({ runtimeDir = null } = {}) {
  const reg = loadRegistry();
  const rt = runtimeDir ? resolve(runtimeDir) : defaultRuntimeDir();
  const [manifestState, laserWeb] = await Promise.all([
    tryFetchManifest({ runtimeDir: rt, timeoutMs: 2_500 }),
    probeLocalLaserWeb({ runtimeDir: rt, timeoutMs: 2_500 }),
  ]);

  let xiaozhiDevices = null;
  if (manifestState.connected && manifestState.manifest?.voice_service_running) {
    try {
      const r = await listDebugDevices(manifestState.baseUrl, manifestState.token);
      if (r.ok) xiaozhiDevices = Array.isArray(r.data?.devices) ? r.data.devices : [];
    } catch { xiaozhiDevices = null; }
  }

  const hostBin = hasHostBinary();
  const helperBin = Boolean(resolveHelperExe(""));
  const pwReady = hasPlaywrightInstalled();
  const localAsr = discoverInstalledLocalModels(rt).map((m) => m.id);
  const traceDir = resolveProcessTraceDir(rt);
  const corpusCount = loadLabeledCorpus(join(rt, "asr-corpus"), traceDir).length;
  const recDir = join(rt, BENCH_RECORDINGS_DIR_REL);
  const humanRecCount = existsSync(recDir)
    ? loadBenchRecordings(recDir).userRecordings.filter((r) => !isWakeCorpusItem(r) && r.purpose !== "wake").length
    : 0;
  const regDir = join(rt, "voice-bench", "regression");
  const regCount = existsSync(regDir) ? readdirSync(regDir, { withFileTypes: true }).filter((d) => d.isDirectory() && !d.isSymbolicLink()).length : 0;
  const traceDays = existsSync(traceDir) ? readdirSync(traceDir, { withFileTypes: true }).filter((d) => d.isDirectory() && /^\d{4}-\d{2}-\d{2}$/.test(d.name)).length : 0;
  const player = detectPlayer();
  const boundSlots = (manifestState.manifest?.slots || []).filter((s) => s.bound).map((s) => s.slot);

  const chk = (ok, owner, detail, how_to_fix) => ({ ok: Boolean(ok), owner, detail, how_to_fix });
  const checks = {
    moss_running: chk(manifestState.connected || laserWeb.reachable, "user", manifestState.connected ? `调试入口已连通（app=${manifestState.manifest?.app_version || "未知"}）` : laserWeb.reachable ? "激光 Web 接口已连通（调试开关未开）" : manifestState.reason, "请用户启动 MOSS 桌面端。"),
    debug_switch: chk(manifestState.connected, "user", manifestState.connected ? `已开启（24h 配额剩余 ${manifestState.manifest?.quota?.remaining ?? "未知"}/${manifestState.manifest?.quota?.limit ?? 100}）` : manifestState.reason, "请用户在桌面「AI 中心 › AI 测试与验收」开启「允许本机 AI 调试注入」。"),
    voice_service_running: chk(manifestState.connected && manifestState.manifest?.voice_service_running, "user", manifestState.connected ? (manifestState.manifest?.voice_service_running ? "内置语音服务运行中" : "内置语音服务未启动") : "未连调试入口，状态未知", "请用户在桌面「语音中心 › 服务」启动内置语音服务。"),
    slot_bound: chk(boundSlots.length > 0, "user", manifestState.connected ? (boundSlots.length ? `已绑定 ${boundSlots.length} 槽（${boundSlots.join(", ")}）` : "无已绑定槽位") : "未连调试入口，无法查询", "请用户在桌面「AI 中心」为目标用途绑定模型。"),
    laser_connected: chk(laserWeb.reachable && laserWeb.laser_connected === true, "user", laserWeb.reachable ? (laserWeb.laser_connected === true ? "激光雕刻机实时已连接" : laserWeb.laser_connected === false ? "激光机未连接（laser_connected=false）" : laserWeb.reason) : laserWeb.reason, "请用户在桌面工作台连接激光雕刻机并完成握手。"),
    laser_idle: chk(laserWeb.reachable && laserWeb.laser_idle === true, "wait", laserWeb.reachable ? (laserWeb.laser_idle === true ? "无活动或待确认停机任务" : laserWeb.laser_idle === false ? `存在 ${laserWeb.busy_jobs.length} 个活动/待确认停机任务` : laserWeb.reason) : "未连 MOSS，空闲状态未知", "等待当前激光任务完成或确认停机。"),
    laser_dry_run_switch: chk(laserWeb.reachable && laserWeb.laser_dry_run_enabled === true, "user", laserWeb.reachable ? (laserWeb.laser_dry_run_enabled === true ? "L2 空跑开关已开启" : laserWeb.laser_dry_run_enabled === false ? "L2 空跑开关关闭" : laserWeb.reason) : "未连 MOSS，开关状态未知", "请用户在桌面「AI 中心 › 激光雕刻机测试」手动打开空跑开关。"),
    moss_host_binary: chk(hostBin, "ai", hostBin ? "已找到 moss-host 可执行文件" : "缺少 moss-host 构建产物", "由 AI 或开发者运行 cargo build -p moss-host --release。"),
    voice_helper_binary: chk(helperBin, "ai", helperBin ? "已找到 moss-voice-local" : "未找到 moss-voice-local", "由 AI 或开发者构建或安装 moss-voice-local。"),
    local_asr_models: chk(localAsr.length > 0, "user", localAsr.length ? `已安装 ${localAsr.join(", ")}` : "未安装本地 ASR 模型", "请用户在语音中心下载本地识别模型。"),
    asr_corpus: chk(corpusCount > 0, "user", corpusCount ? `已找到 ${corpusCount} 条真值标注语料` : "未找到 .label.json 标注语料", "请用户开启过程记录与录音并完成真值标注。"),
    xiaozhi_online: chk(Array.isArray(xiaozhiDevices) && xiaozhiDevices.length > 0, "user", Array.isArray(xiaozhiDevices) ? (xiaozhiDevices.length ? `在线 ${xiaozhiDevices.length} 台` : "当前无在线小智设备") : "未连调试入口或语音服务未启", "请用户将小智通电联网并连入 MOSS。"),
    human_recordings: chk(humanRecCount > 0, "user", humanRecCount ? `已找到 ${humanRecCount} 条真人录音` : "未找到真人录音（整链会改用合成音并标注；真小智 E2E 必需要）", "请用户在桌面「AI 中心 › 录制测试语料」录制。"),
    audio_player: chk(Boolean(player), "user", player ? `外放播放器可用（${player.cmd}）` : "未检测到音频外放播放器", "确认本机外放命令可用（macOS afplay / Windows PowerShell / Linux paplay）。"),
    regression_cases: chk(regCount > 0, "user", regCount ? `已找到 ${regCount} 条回归用例` : "未找到问题回归用例", "请用户在对话记录点击「这轮有问题」保存用例。"),
    process_trace_logs: chk(traceDays > 0, "user", traceDays ? `已找到 ${traceDays} 天过程记录` : "未找到过程记录目录", "请用户在语音中心开启完整过程记录。"),
    frontend_deps: chk(pwReady, "ai", pwReady ? "frontend/node_modules/playwright 已就绪" : "缺少 frontend/node_modules/playwright", "在 frontend/ 执行 npm ci。"),
    playwright_browser: chk(pwReady, "ai", pwReady ? "Playwright 依赖已安装" : "未安装 Playwright", "确认 Chrome/Edge 或执行 npx playwright install chromium。"),
    user_confirm: chk(true, "user", "需运行前征得用户同意", "真机或付费测试须先问用户。"),
    camera_connected: chk(false, "not_implemented", "后端调试接口尚未实现", "等待后端实现摄像头测试接口。"),
    speaker_enrollment: chk(false, "not_implemented", "后端调试接口尚未实现", "等待后端实现声纹测试接口。"),
  };

  const tests = (reg.tests || []).map((t) => {
    if (t.status === "planned") {
      return { id: t.id, title: t.title, status: "planned", ready: false, missing: [{ key: "backend_endpoint", owner: "not_implemented", detail: "还没做，没测（后端接口待实现）", how_to_fix: "等待后端实现。" }] };
    }
    const missing = (t.requires || [])
      .filter((k) => k !== "user_confirm" && !checks[k]?.ok)
      .map((k) => ({ key: k, owner: checks[k]?.owner || "user", detail: checks[k]?.detail || `缺 ${k}`, how_to_fix: checks[k]?.how_to_fix || "请检查配置。" }));
    return { id: t.id, title: t.title, status: missing.length === 0 ? "ready" : "blocked", ready: missing.length === 0, needs_cost_consent: t.may_bill !== "no", real_device: Boolean(t.real_device), quota_exempt: Boolean(t.quota_exempt), missing };
  });

  return {
    schema_version: 1,
    manifest_connected: manifestState.connected,
    manifest_reason: manifestState.reason,
    quota: manifestState.manifest?.quota ?? null,
    busy: manifestState.manifest?.busy ?? null,
    slots: manifestState.manifest?.slots ?? [],
    checks,
    tests,
    verify_pointer: reg.verify_pointer,
  };
}

// AI 自主测试执行器与环境诊断模块：
// - `debug_api` 执行器：对接 `/debug/v1/manifest`、`/debug/v1/ai/models`、`POST /debug/v1/ai/slots/{slot}/test`、
//   `POST /debug/v1/voice/chain-test`，复用 `scripts/voice-bench/bench-common.mjs` 的连接与 fetch；
// - `script` 执行器：白名单校验透传参数与场景名、显式隔离付费模型、逐个翻译子脚本退出码并读取 summary 核验有效样本数 > 0；
// - `doctor` 诊断：纯只读检查前提，标明缺什么与谁来解决（绝不在空临时运行目录探测默认 9666 端口）。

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

const MODULE_DIR = dirname(fileURLToPath(import.meta.url));
export const REGISTRY_PATH = join(MODULE_DIR, "registry.json");
export const L0_SCENARIOS_PATH = join(REPO_ROOT, "scripts", "laser-bench", "scenarios.json");
const MAX_AUDIO_BYTES = 8 * 1024 * 1024;
const LOCAL_ASR_ID_SET = new Set(LOCAL_ASR_CATALOG.map((m) => m.id));

let cachedRegistry = null;

export function loadRegistry() {
  if (!cachedRegistry) {
    cachedRegistry = JSON.parse(readFileSync(REGISTRY_PATH, "utf8"));
  }
  return cachedRegistry;
}

export function loadL0ScenarioIds() {
  const data = JSON.parse(readFileSync(L0_SCENARIOS_PATH, "utf8"));
  return (data.scenarios || []).map((s) => s.id);
}

export function getTestDef(testId) {
  const reg = loadRegistry();
  return (reg.tests || []).find((t) => t.id === testId) || null;
}

export function getValidSlots() {
  const reg = loadRegistry();
  return (reg.slots || []).map((s) => s.id);
}

export function getForbiddenPassthroughFlags() {
  const reg = loadRegistry();
  return new Set(reg.forbidden_passthrough_args || []);
}

function makeArgError(message) {
  const err = new Error(message);
  err.exitCode = 4;
  return err;
}

/**
 * 尝试连接本机 MOSS 调试入口并获取 `/debug/v1/manifest`（只读、零费用）。
 * 未开启开关或 MOSS 未运行时返回 `{ connected: false, ... }`，不抛未捕获异常。
 */
export async function tryFetchManifest({ runtimeDir = null, timeoutMs = 4_000 } = {}) {
  const rt = runtimeDir ? resolve(runtimeDir) : defaultRuntimeDir();
  let conn;
  try {
    conn = resolveDebugConnection({ runtimeDir: rt });
  } catch (err) {
    return {
      connected: false,
      runtimeDir: rt,
      baseUrl: null,
      token: null,
      manifest: null,
      reason_code: "debug_disabled",
      reason: err?.message || "未找到本机 AI 调试令牌文件（调试开关未开启或 MOSS 未运行）",
      next_step: "请先启动 MOSS 桌面端，在「AI 中心 › AI 测试与验收」开启「允许本机 AI 调试注入」。",
    };
  }

  let res;
  try {
    res = await debugFetch(conn.baseUrl, conn.token, "/debug/v1/manifest", { timeoutMs });
  } catch (err) {
    return {
      connected: false,
      runtimeDir: rt,
      baseUrl: conn.baseUrl,
      token: conn.token,
      manifest: null,
      reason_code: "moss_unreachable",
      reason: `无法连接本机 MOSS 调试入口（${err?.code || err?.message || "连接失败"}）`,
      next_step: "请确认 MOSS 桌面端正在运行，且「允许本机 AI 调试注入」开关已打开。",
    };
  }

  if (!res.ok) {
    const errCode = res.data?.error || `http_${res.status}`;
    const errMsg = res.data?.message || `获取调试清单失败（HTTP ${res.status}）`;
    const nextStep =
      res.data?.next_step ||
      (errCode === "token_expired" || errCode === "unauthorized" || errCode === "debug_disabled"
        ? "请在 MOSS 桌面端「AI 中心 › AI 测试与验收」重新开启「允许本机 AI 调试注入」。"
        : "请检查 MOSS 桌面端运行状态与内置语音服务状态。");
    return {
      connected: false,
      runtimeDir: rt,
      baseUrl: conn.baseUrl,
      token: conn.token,
      manifest: null,
      http_status: res.status,
      reason_code: errCode,
      reason: errMsg,
      next_step: nextStep,
    };
  }

  return {
    connected: true,
    runtimeDir: rt,
    baseUrl: conn.baseUrl,
    token: conn.token,
    manifest: res.data,
    reason_code: null,
    reason: null,
    next_step: null,
  };
}

/** 检查运行目录是否已由 MOSS 初始化（避免在空临时目录里误探本机默认 9666 端口）。 */
export function isRuntimeDirInitialized(runtimeDir) {
  const rt = resolve(runtimeDir);
  return (
    existsSync(join(rt, "settings.json")) ||
    existsSync(join(rt, "moss.db")) ||
    existsSync(join(rt, "debug", "voice-debug.token"))
  );
}

/** 只读探测本机激光 Web API（仅当运行目录已初始化时才探测）。 */
export async function probeLocalLaserWeb({ runtimeDir = null, timeoutMs = 2_500 } = {}) {
  const rt = runtimeDir ? resolve(runtimeDir) : defaultRuntimeDir();
  if (!isRuntimeDirInitialized(rt)) {
    return {
      initialized: false,
      reachable: false,
      port: null,
      laser_connected: false,
      laser_idle: null,
      laser_dry_run_enabled: false,
      busy_jobs: [],
      reason_code: "moss_not_running",
      reason: "当前运行目录未初始化（MOSS 未在此运行目录启动，未探测默认端口）",
      next_step: "请先启动 MOSS 桌面端并在工作台连接激光雕刻机。",
    };
  }
  const { data: settings } = readRuntimeSettings(rt);
  const port = Number.isInteger(settings?.web_port) && settings.web_port > 0 ? settings.web_port : 9666;
  const baseUrl = `http://127.0.0.1:${port}`;

  async function getJson(path) {
    const ctrl = new AbortController();
    const timer = setTimeout(() => ctrl.abort(), timeoutMs);
    try {
      const resp = await fetch(`${baseUrl}${path}`, { signal: ctrl.signal, redirect: "error" });
      const text = await resp.text();
      let data = null;
      try {
        data = text ? JSON.parse(text) : null;
      } catch {
        data = null;
      }
      return { ok: resp.ok, status: resp.status, data };
    } finally {
      clearTimeout(timer);
    }
  }

  try {
    const health = await getJson("/api/health");
    if (!health.ok) {
      return {
        initialized: true,
        reachable: false,
        port,
        laser_connected: false,
        laser_idle: null,
        laser_dry_run_enabled: false,
        busy_jobs: [],
        reason_code: "moss_unhealthy",
        reason: `本机 MOSS Web 服务未就绪（GET /api/health 返回 HTTP ${health.status}）`,
        next_step: "请先启动 MOSS 桌面端或 moss-host。",
      };
    }
    const [sysRes, stopRes] = await Promise.all([
      getJson("/api/system/info").catch(() => ({ ok: false, data: null })),
      getJson("/api/jobs/stop-targets").catch(() => ({ ok: false, data: null })),
    ]);
    const sys = sysRes.data?.result ?? sysRes.data ?? {};
    const jobs = Array.isArray(stopRes.data?.result?.jobs) ? stopRes.data.result.jobs : [];
    const connected = Boolean(
      sys.laser_connected ||
      sys.laser_verified_connection ||
      settings?.laser_verified_connection,
    );
    return {
      initialized: true,
      reachable: true,
      port,
      laser_connected: connected,
      laser_idle: jobs.length === 0,
      laser_dry_run_enabled: Boolean(sys.laser_dry_run_enabled),
      busy_jobs: jobs,
      reason_code: null,
      reason: null,
      next_step: null,
    };
  } catch (err) {
    return {
      initialized: true,
      reachable: false,
      port,
      laser_connected: false,
      laser_idle: null,
      laser_dry_run_enabled: false,
      busy_jobs: [],
      reason_code: "moss_unreachable",
      reason: `无法连接本机 MOSS 回环服务（${err?.code || err?.message || "连接失败"}）`,
      next_step: "请先启动 MOSS 桌面端并在工作台连接激光雕刻机。",
    };
  }
}

/** 校验透传参数：拒绝任何禁止标志及未在白名单中的参数。 */
export function validatePassthroughArgs(testDef, passthroughArgs) {
  const forbidden = getForbiddenPassthroughFlags();
  const allowed = new Set(testDef.runner?.allowed_args || []);
  const parsedFlags = [];

  for (let i = 0; i < passthroughArgs.length; i += 1) {
    const raw = passthroughArgs[i];
    if (!raw.startsWith("-")) {
      throw makeArgError(`测试项 ${testDef.id} 不接受位置参数：${raw}`);
    }
    const eqIdx = raw.indexOf("=");
    const flag = eqIdx >= 0 ? raw.slice(0, eqIdx) : raw;
    if (forbidden.has(flag)) {
      throw makeArgError(`禁止透传选设备或选地址参数：${flag}`);
    }
    if (!allowed.has(flag)) {
      throw makeArgError(
        `测试项 ${testDef.id} 不支持参数 ${flag}（允许参数：${[...allowed].join(" ") || "无"}）`,
      );
    }
    const booleanFlags = new Set([
      "--keep-runtime",
      "--api-only",
      "--accept-cost",
      "--list-models",
      "--asr-only",
      "--include-device-corpus",
      "--compare-digital",
      "--skip-calibration",
    ]);
    if (booleanFlags.has(flag)) {
      if (eqIdx >= 0) throw makeArgError(`开关参数 ${flag} 不接受等号赋值`);
      parsedFlags.push({ flag, value: true });
    } else {
      const value = eqIdx >= 0 ? raw.slice(eqIdx + 1) : passthroughArgs[++i];
      if (value === undefined || value === "" || (eqIdx < 0 && value.startsWith("--"))) {
        throw makeArgError(`参数 ${flag} 缺少取值`);
      }
      parsedFlags.push({ flag, value });
    }
  }
  return parsedFlags;
}

/** 解析并校验场景名列表（在启动子脚本前先拦截，防止 L2 等脚本忽略未知场景名而 0/0 退出 0）。 */
export function resolveValidatedScenarios(testDef, parsedFlags) {
  const requested = [];
  for (const item of parsedFlags) {
    if (item.flag === "--scenario") {
      for (const part of String(item.value).split(",")) {
        const id = part.trim();
        if (id) requested.push(id);
      }
    }
  }
  const kind = testDef.runner?.kind;
  if (kind === "laser_sim") {
    const valid = new Set(loadL0ScenarioIds());
    for (const id of requested) {
      if (!valid.has(id)) {
        throw makeArgError(`laser.sim 场景不存在：${id}（有效场景见 scripts/laser-bench/scenarios.json）`);
      }
    }
    return requested;
  }
  if (kind === "laser_gcode") {
    const validGen = new Set(loadL0ScenarioIds().filter((id) => id.startsWith("gen_")));
    const effective = requested.length > 0 ? requested : [...(testDef.runner.default_scenarios || [])];
    for (const id of effective) {
      if (!validGen.has(id)) {
        throw makeArgError(
          `laser.gcode 仅允许刀路生成场景（${[...validGen].join(", ")}），拒绝：${id}`,
        );
      }
    }
    return effective;
  }
  if (kind === "laser_dryrun") {
    const valid = new Set(testDef.runner?.valid_scenarios || []);
    for (const id of requested) {
      if (!valid.has(id)) {
        throw makeArgError(
          `laser.dryrun 场景不存在：${id}（有效场景：${[...valid].join(", ")}）`,
        );
      }
    }
    return requested;
  }
  return requested;
}

/** 挑选整链测试用的本机真人录音（优先 `<runtime>/voice-bench/recordings/<speaker>/` 非唤醒句）。 */
export function pickChainRecording(runtimeDir, { speaker = "", explicitAudioPath = null } = {}) {
  if (explicitAudioPath) {
    const abs = resolve(explicitAudioPath);
    if (!existsSync(abs) || lstatSync(abs).isSymbolicLink() || !statSync(abs).isFile()) {
      throw makeArgError(`指定的音频文件不存在或不可用：${basename(abs)}`);
    }
    const buf = readFileSync(abs);
    if (buf.length <= 44 || buf.length > MAX_AUDIO_BYTES || buf.subarray(0, 4).toString("ascii") !== "RIFF") {
      throw makeArgError(`指定的音频文件不是合法 WAV（大小须在 45B ~ 8MiB）：${basename(abs)}`);
    }
    return {
      found: true,
      audio_wav_base64: buf.toString("base64"),
      input_source: "recording",
      speaker: null,
      recording_id: basename(abs),
    };
  }

  const recordingsDir = join(resolve(runtimeDir), BENCH_RECORDINGS_DIR_REL);
  if (!existsSync(recordingsDir)) {
    return { found: false, audio_wav_base64: null, input_source: "synthesized", speaker: null, recording_id: null };
  }
  const loaded = loadBenchRecordings(recordingsDir, { speakerFilter: speaker || "" });
  const candidates = (speaker && speaker.toLowerCase() === "online"
    ? loaded.onlineRecordings
    : loaded.userRecordings
  ).filter((rec) => !isWakeCorpusItem(rec) && rec.purpose !== "wake");

  for (const rec of candidates) {
    try {
      if (!rec.wav_path || !existsSync(rec.wav_path) || lstatSync(rec.wav_path).isSymbolicLink()) continue;
      const st = statSync(rec.wav_path);
      if (!st.isFile() || st.size <= 44 || st.size > MAX_AUDIO_BYTES) continue;
      const buf = readFileSync(rec.wav_path);
      if (buf.subarray(0, 4).toString("ascii") !== "RIFF") continue;
      return {
        found: true,
        audio_wav_base64: buf.toString("base64"),
        input_source: "recording",
        speaker: rec.speaker || rec.speaker_dir || null,
        recording_id: rec.corpus_id || rec.filename,
      };
    } catch {
      // 跳过单个损坏文件，继续找下一条
    }
  }
  return { found: false, audio_wav_base64: null, input_source: "synthesized", speaker: null, recording_id: null };
}

function isFatalAuthOrQuotaSample(data) {
  if (!data || data.ok) return false;
  if (data.http_status === 401 || data.http_status === 403) return true;
  const cat = String(data.error?.category || "").toLowerCase();
  if (cat === "authentication" || cat === "authorization" || cat === "quota") return true;
  const msg = `${data.error?.code || ""} ${data.error?.message || ""}`;
  return /quota_exhausted|insufficient|balance|余额/i.test(msg);
}

function isBusyConflict(res) {
  return (
    res.status === 409 &&
    ["test_busy", "voice_turn_active", "laser_job_active"].includes(String(res.data?.error || ""))
  );
}

async function postWithSingleBusyRetry({ baseUrl, token, path, body, timeoutMs, busyRetryDelayMs, logStderr }) {
  const res1 = await debugFetch(baseUrl, token, path, { method: "POST", body, timeoutMs });
  if (!isBusyConflict(res1)) return { res: res1, retriedBusy: false };
  logStderr?.(`[ai-test] 服务端忙（409 ${res1.data?.error}），等待 ${busyRetryDelayMs} ms 后重试一次…`);
  await sleep(busyRetryDelayMs);
  const res2 = await debugFetch(baseUrl, token, path, { method: "POST", body, timeoutMs });
  return { res: res2, retriedBusy: true };
}

/** 执行单模型槽位测试（`ai.slot`）。 */
export async function runAiSlotTest({
  testDef,
  parsedFlags,
  runtimeDir,
  archive,
  manifestState,
  busyRetryDelayMs = 2_000,
  timeoutMs = 90_000,
  logStderr = () => {},
}) {
  const flagMap = new Map(parsedFlags.map((f) => [f.flag, f.value]));
  const slot = flagMap.get("--slot");
  const validSlots = getValidSlots();
  if (!slot) {
    throw makeArgError(`ai.slot 必须指定 --slot <槽位>（可选：${validSlots.join(", ")}）`);
  }
  if (!validSlots.includes(slot)) {
    throw makeArgError(`未知槽位 ${slot}（有效槽位：${validSlots.join(", ")}）`);
  }

  const countRaw = flagMap.get("--count");
  const count = countRaw === undefined ? (testDef.runner.default_count ?? 3) : Number(countRaw);
  if (!Number.isInteger(count) || count < 1 || count > 100) {
    throw makeArgError(`--count 必须为 1~100 的整数，收到：${countRaw}`);
  }
  const acceptCost = Boolean(flagMap.get("--accept-cost"));
  const providerOverride = flagMap.get("--provider") || null;
  const modelOverride = flagMap.get("--model") || null;
  const listModelsOnly = Boolean(flagMap.get("--list-models"));

  const startedAt = new Date().toISOString();
  const t0 = Date.now();
  const baseResult = {
    test_id: testDef.id,
    title: `${testDef.title}（${slot}）`,
    domain: testDef.domain,
    slot,
    evidence: slot === "draw_image" ? "cloud_real" : testDef.evidence,
    valid_samples: 0,
    passed_samples: 0,
    failed_samples: 0,
    voided_samples: 0,
    started_at: startedAt,
    finished_at: startedAt,
    duration_ms: null,
    child_archive_rel: null,
    reason: null,
    next_step: null,
    notes: [],
    quota_after: null,
    samples: [],
  };

  if (!manifestState.connected) {
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      reason: `未连接 MOSS 调试接口：${manifestState.reason}`,
      next_step: manifestState.next_step,
    };
  }

  const { baseUrl, token, manifest } = manifestState;

  if (listModelsOnly) {
    let modelsRes;
    try {
      modelsRes = await debugFetch(baseUrl, token, `/debug/v1/ai/models?slot=${encodeURIComponent(slot)}`);
    } catch (err) {
      return {
        ...baseResult,
        status: "not_tested",
        exit_code: 3,
        finished_at: new Date().toISOString(),
        duration_ms: Date.now() - t0,
        reason: `查询槽位候选模型时连接中断：${err?.message || err}`,
        next_step: "确认 MOSS 调试接口在线后重试。",
      };
    }
    if (!modelsRes.ok) {
      return {
        ...baseResult,
        status: "not_tested",
        exit_code: 3,
        finished_at: new Date().toISOString(),
        duration_ms: Date.now() - t0,
        reason: modelsRes.data?.message || `无法读取候选模型（HTTP ${modelsRes.status}）`,
        next_step: modelsRes.data?.next_step || "检查 MOSS 调试接口状态。",
      };
    }
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      models: modelsRes.data?.models || [],
      reason: "仅列出候选模型（--list-models），未执行实测",
      next_step: "从列表选择模型后去掉 --list-models 运行测试。",
    };
  }

  const slotInfo = (manifest?.slots || []).find((s) => s.slot === slot) || null;
  let targetMeta = slotInfo;

  // 若指定了 provider 或 model，先查候选列表，绝不用默认/备用模型顶替
  if (providerOverride || modelOverride) {
    let modelsRes;
    try {
      modelsRes = await debugFetch(baseUrl, token, `/debug/v1/ai/models?slot=${encodeURIComponent(slot)}`);
    } catch (err) {
      return {
        ...baseResult,
        status: "not_tested",
        exit_code: 3,
        finished_at: new Date().toISOString(),
        duration_ms: Date.now() - t0,
        reason: `核对指定模型前连接断开：${err?.message || err}`,
        next_step: "确认 MOSS 调试接口在线后重试。",
      };
    }
    if (!modelsRes.ok) {
      return {
        ...baseResult,
        status: "not_tested",
        exit_code: 3,
        finished_at: new Date().toISOString(),
        duration_ms: Date.now() - t0,
        reason: modelsRes.data?.message || `无法核对候选模型（HTTP ${modelsRes.status}）`,
        next_step: modelsRes.data?.next_step || "检查槽位配置与调试开关。",
      };
    }
    const matched = (modelsRes.data?.models || []).find(
      (m) =>
        (!providerOverride || m.provider_id === providerOverride) &&
        (!modelOverride || m.model_id === modelOverride),
    );
    if (!matched) {
      return {
        ...baseResult,
        status: "not_tested",
        exit_code: 3,
        finished_at: new Date().toISOString(),
        duration_ms: Date.now() - t0,
        reason: `指定的模型（provider=${providerOverride || "*"}, model=${modelOverride || "*"}）不在槽位 ${slot} 可用列表中，未用其他模型顶替`,
        next_step: `可先运行 describe ai.slot 或加 --list-models 查看可用模型。`,
      };
    }
    targetMeta = { ...slotInfo, ...matched, bound: true, available: true };
  } else {
    if (!slotInfo || !slotInfo.bound) {
      return {
        ...baseResult,
        status: "not_tested",
        exit_code: 3,
        finished_at: new Date().toISOString(),
        duration_ms: Date.now() - t0,
        reason: slotInfo?.unavailable_reason || `槽位 ${slot} 尚未绑定模型`,
        next_step: slotInfo?.next_step || "请在 MOSS 桌面端「AI 中心」为该槽位绑定模型后再测。",
      };
    }
    if (slotInfo.available === false) {
      return {
        ...baseResult,
        status: "not_tested",
        exit_code: 3,
        finished_at: new Date().toISOString(),
        duration_ms: Date.now() - t0,
        reason: slotInfo.unavailable_reason || `槽位 ${slot} 当前不可用`,
        next_step: slotInfo.next_step || "请在 MOSS 桌面端检查该槽位状态。",
      };
    }
  }

  const mayBill = slot === "draw_image" ? "no" : String(targetMeta?.may_bill || "unknown");
  const reservePerCall = Number.isFinite(targetMeta?.reserve) && targetMeta.reserve > 0 ? targetMeta.reserve : 1;
  const estimatedMaxRequests = count * reservePerCall;
  const quotaRemaining = typeof manifest?.quota?.remaining === "number" ? manifest.quota.remaining : null;
  const quotaLimit = typeof manifest?.quota?.limit === "number" ? manifest.quota.limit : 100;

  if (mayBill !== "no" && !acceptCost) {
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      estimated_max_requests: estimatedMaxRequests,
      reason: `槽位 ${slot} 可能产生上游费用（may_bill=${mayBill}），预计最多消耗 ${estimatedMaxRequests} 次上游请求（${count} 轮 × 每次预留 ${reservePerCall}；24h 配额剩余 ${quotaRemaining ?? "未知"}/${quotaLimit}）。未传 --accept-cost，未发任何请求`,
      next_step: `确认费用后加上 --accept-cost 重新运行：node scripts/ai-test.mjs run ai.slot --slot ${slot} --count ${count} --accept-cost`,
    };
  }

  if (mayBill !== "no" && quotaRemaining !== null && quotaRemaining < reservePerCall) {
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      quota_after: manifest.quota,
      reason: `24 小时调试配额不足（剩余 ${quotaRemaining}/${quotaLimit}，单次需预留 ${reservePerCall}），未发请求`,
      next_step: "等待 24 小时配额重置，或由用户在桌面重新确认开启调试开关。",
    };
  }

  const notes = [];
  if (slot === "voice_asr") {
    notes.push("单测识别槽（voice_asr）发送的是 440 Hz 合成音，只说明通和快，不说明准；测真实人声识别准确率请用 voice.asr 或 voice.e2e。");
  }
  if (slot === "draw_image") {
    notes.push("draw_image 生图槽仅执行免费账号与连通检查，未触发真实付费生图。");
  }

  const body = { accept_cost: acceptCost };
  if (providerOverride) body.provider_id = providerOverride;
  if (modelOverride) body.model_id = modelOverride;

  const samples = [];
  let quotaAfter = manifest?.quota ?? null;
  let stopReason = null;
  let stopNextStep = null;
  let stoppedByNotTested = false;
  let evidence = targetMeta?.protocol === "local_gateway" ? "local_real" : "cloud_real";

  for (let idx = 1; idx <= count; idx += 1) {
    let callResult;
    try {
      callResult = await postWithSingleBusyRetry({
        baseUrl,
        token,
        path: `/debug/v1/ai/slots/${encodeURIComponent(slot)}/test`,
        body,
        timeoutMs,
        busyRetryDelayMs,
        logStderr,
      });
    } catch (err) {
      // 中途断开 -> 该条作废，不算通过
      const voidSample = {
        schema_version: 1,
        at: new Date().toISOString(),
        test_id: testDef.id,
        domain: testDef.domain,
        mode: slot === "draw_image" ? "account" : "single",
        slot,
        provider_id: targetMeta?.provider_id || null,
        provider_name: targetMeta?.provider_name || null,
        model_id: targetMeta?.model_id || null,
        protocol: targetMeta?.protocol || null,
        sample_index: idx,
        cold: idx === 1,
        status: "error",
        ok: false,
        voided: true,
        evidence,
        elapsed_ms: null,
        stages: null,
        first_token_ms: null,
        http_status: null,
        fallback: false,
        input_source: null,
        category: "connectivity",
        error: { code: "connection_lost", category: "connectivity", message: `请求中途断开，该条作废：${err?.message || err}` },
        warning: null,
        child_archive_rel: null,
      };
      samples.push(archive ? archive.appendSample(voidSample) : voidSample);
      stopReason = `第 ${idx} 次请求中途断开，该条样本已作废并停止后续样本`;
      stopNextStep = "检查 MOSS 进程与本机网络稳定性后重测。";
      break;
    }

    const { res } = callResult;
    if (res.status !== 200) {
      const code = res.data?.error || `http_${res.status}`;
      const msg = res.data?.message || `后端拒绝执行（HTTP ${res.status} ${code}）`;
      stopReason = `${msg}（${code}）`;
      stopNextStep = res.data?.next_step || "请按提示处理后重试。";
      stoppedByNotTested = true;
      break;
    }

    const d = res.data || {};
    if (d.protocol === "local_gateway") evidence = "local_real";
    else if (d.protocol) evidence = "cloud_real";
    if (d.quota) quotaAfter = d.quota;

    const sample = {
      schema_version: 1,
      at: new Date().toISOString(),
      test_id: testDef.id,
      domain: testDef.domain,
      mode: slot === "draw_image" ? "account" : "single",
      slot: d.slot || slot,
      provider_id: d.provider_id ?? targetMeta?.provider_id ?? null,
      provider_name: d.provider_name ?? targetMeta?.provider_name ?? null,
      model_id: d.model_id ?? targetMeta?.model_id ?? null,
      protocol: d.protocol ?? targetMeta?.protocol ?? null,
      sample_index: idx,
      cold: idx === 1,
      status: d.ok ? "passed" : "failed",
      ok: Boolean(d.ok),
      voided: false,
      evidence,
      elapsed_ms: typeof d.elapsed_ms === "number" && Number.isFinite(d.elapsed_ms) ? d.elapsed_ms : null,
      stages: d.stages ?? null,
      first_token_ms:
        typeof d.stages?.first_reasoning_ms === "number"
          ? d.stages.first_reasoning_ms
          : typeof d.stages?.headers_ms === "number"
            ? d.stages.headers_ms
            : null,
      http_status: typeof d.http_status === "number" ? d.http_status : null,
      fallback: false,
      input_source: null,
      category: d.error?.category ?? null,
      error: d.error ?? null,
      warning: d.warning ?? null,
      child_archive_rel: null,
    };
    samples.push(archive ? archive.appendSample(sample) : sample);

    if (isFatalAuthOrQuotaSample(d)) {
      if (idx < count) {
        stopReason = `第 ${idx} 次遇鉴权/权限/余额错误（http=${d.http_status ?? "null"}, category=${d.error?.category ?? "unknown"}），立即停止余下 ${count - idx} 次，不重试`;
        notes.push(stopReason);
      }
      break;
    }

    if (
      mayBill !== "no" &&
      d.quota &&
      typeof d.quota.remaining === "number" &&
      d.quota.remaining < reservePerCall &&
      idx < count
    ) {
      stopReason = `第 ${idx} 次后 24 小时配额已用尽（剩余 ${d.quota.remaining}/${d.quota.limit ?? quotaLimit}），停止余下 ${count - idx} 次`;
      stopNextStep = "配额用尽，剩余样本未执行。";
      stoppedByNotTested = true;
      notes.push(stopReason);
      break;
    }
  }

  const validSamples = samples.filter((s) => !s.voided).length;
  const passedSamples = samples.filter((s) => s.ok && !s.voided).length;
  const failedSamples = samples.filter((s) => !s.ok && !s.voided).length;
  const voidedSamples = samples.filter((s) => s.voided).length;

  let status;
  let exitCode;
  if (voidedSamples > 0) {
    status = "error";
    exitCode = 1;
  } else if (failedSamples > 0) {
    status = "failed";
    exitCode = 1;
  } else if (validSamples === 0 || stoppedByNotTested) {
    status = "not_tested";
    exitCode = 3;
  } else {
    status = "passed";
    exitCode = 0;
  }

  return {
    ...baseResult,
    evidence,
    status,
    exit_code: exitCode,
    valid_samples: validSamples,
    passed_samples: passedSamples,
    failed_samples: failedSamples,
    voided_samples: voidedSamples,
    finished_at: new Date().toISOString(),
    duration_ms: Date.now() - t0,
    reason: stopReason,
    next_step: stopNextStep,
    notes,
    quota_after: quotaAfter,
    samples,
  };
}

/** 执行内置语音 5 步整链测试（`ai.chain`）。 */
export async function runAiChainTest({
  testDef,
  parsedFlags,
  runtimeDir,
  archive,
  manifestState,
  busyRetryDelayMs = 2_000,
  timeoutMs = 120_000,
  logStderr = () => {},
}) {
  const flagMap = new Map(parsedFlags.map((f) => [f.flag, f.value]));
  const countRaw = flagMap.get("--count");
  const count = countRaw === undefined ? (testDef.runner.default_count ?? 2) : Number(countRaw);
  if (!Number.isInteger(count) || count < 1 || count > 50) {
    throw makeArgError(`--count 必须为 1~50 的整数，收到：${countRaw}`);
  }
  const acceptCost = Boolean(flagMap.get("--accept-cost"));
  const promptText = flagMap.get("--prompt") || null;
  const speaker = flagMap.get("--speaker") || "";
  const explicitAudioPath = flagMap.get("--audio") || null;
  let localOverride = null;
  if (flagMap.has("--local-override")) {
    try {
      const parsed = JSON.parse(String(flagMap.get("--local-override")));
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        throw new Error("须为 JSON 对象");
      }
      localOverride = parsed;
    } catch (err) {
      throw makeArgError(`--local-override 不是合法 JSON 对象：${err.message}`);
    }
  }

  const startedAt = new Date().toISOString();
  const t0 = Date.now();
  const baseResult = {
    test_id: testDef.id,
    title: testDef.title,
    domain: testDef.domain,
    evidence: testDef.evidence,
    valid_samples: 0,
    passed_samples: 0,
    failed_samples: 0,
    voided_samples: 0,
    started_at: startedAt,
    finished_at: startedAt,
    duration_ms: null,
    child_archive_rel: null,
    reason: null,
    next_step: null,
    notes: [],
    quota_after: null,
    samples: [],
  };

  if (!manifestState.connected) {
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      reason: `未连接 MOSS 调试接口：${manifestState.reason}`,
      next_step: manifestState.next_step,
    };
  }

  const { baseUrl, token, manifest } = manifestState;
  if (manifest?.voice_service_running === false) {
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      reason: "内置语音服务未运行（voice_service_running=false）",
      next_step: "请在 MOSS 桌面端「语音中心 › 服务」启动内置语音服务后再运行 ai.chain。",
    };
  }

  const manifestEntry = (manifest?.tests || []).find(
    (t) => t.path === "/debug/v1/voice/chain-test" || t.id === "ai.chain" || t.id === "voice.chain",
  );
  if (manifestEntry && manifestEntry.available === false) {
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      reason: manifestEntry.unavailable_reason || "语音整链测试当前不可用",
      next_step: manifestEntry.next_step || "请在 MOSS 语音中心检查 5 步模型配置与语音服务状态。",
    };
  }

  const voiceSlots = (manifest?.slots || []).filter((s) =>
    ["voice_asr", "voice_jev", "voice_llm", "voice_tts"].includes(s.slot),
  );
  const boundVoiceSlots = voiceSlots.filter((s) => s.bound);
  const inferredBill =
    boundVoiceSlots.length === 0
      ? "unknown"
      : boundVoiceSlots.some((s) => s.may_bill === "yes")
        ? "yes"
        : boundVoiceSlots.some((s) => s.may_bill !== "no")
          ? "unknown"
          : "no";
  const mayBill = manifestEntry?.may_bill || inferredBill;
  const reservePerCall = Number.isFinite(manifestEntry?.reserve) && manifestEntry.reserve > 0 ? manifestEntry.reserve : 4;
  const estimatedMaxRequests = count * reservePerCall;
  const quotaRemaining = typeof manifest?.quota?.remaining === "number" ? manifest.quota.remaining : null;
  const quotaLimit = typeof manifest?.quota?.limit === "number" ? manifest.quota.limit : 100;

  if (mayBill !== "no" && !acceptCost) {
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      estimated_max_requests: estimatedMaxRequests,
      reason: `语音 5 步整链可能产生上游费用（may_bill=${mayBill}），预计最多消耗 ${estimatedMaxRequests} 次上游请求（${count} 轮 × 每次预留 ${reservePerCall}；24h 配额剩余 ${quotaRemaining ?? "未知"}/${quotaLimit}）。未传 --accept-cost，未发任何请求`,
      next_step: `确认费用后加上 --accept-cost 重新运行：node scripts/ai-test.mjs run ai.chain --count ${count} --accept-cost`,
    };
  }

  if (mayBill !== "no" && quotaRemaining !== null && quotaRemaining < reservePerCall) {
    return {
      ...baseResult,
      status: "not_tested",
      exit_code: 3,
      finished_at: new Date().toISOString(),
      duration_ms: null,
      quota_after: manifest.quota,
      reason: `24 小时调试配额不足（剩余 ${quotaRemaining}/${quotaLimit}，单次整链需预留 ${reservePerCall}），未发请求`,
      next_step: "等待 24 小时配额重置，或由用户在桌面重新确认开启调试开关。",
    };
  }

  const picked = pickChainRecording(runtimeDir, { speaker, explicitAudioPath });
  const body = { accept_cost: acceptCost };
  if (picked.found && picked.audio_wav_base64) body.audio_wav_base64 = picked.audio_wav_base64;
  if (promptText) body.prompt_text = promptText;
  if (localOverride) body.local_override = localOverride;

  const notes = [];
  if (picked.found) {
    notes.push(`音频来源：本机真人录音（说话人=${picked.speaker || "指定文件"}，条目=${picked.recording_id}）。`);
  }

  const samples = [];
  let quotaAfter = manifest?.quota ?? null;
  let stopReason = null;
  let stopNextStep = null;
  let stoppedByNotTested = false;
  let usedSynthesized = !picked.found;
  let sawCloudStep = false;
  let sawExecutedStep = false;

  for (let idx = 1; idx <= count; idx += 1) {
    let callResult;
    try {
      callResult = await postWithSingleBusyRetry({
        baseUrl,
        token,
        path: "/debug/v1/voice/chain-test",
        body,
        timeoutMs,
        busyRetryDelayMs,
        logStderr,
      });
    } catch (err) {
      const voidSample = {
        schema_version: 1,
        at: new Date().toISOString(),
        test_id: testDef.id,
        domain: testDef.domain,
        mode: "chain",
        slot: "voice_chain",
        provider_id: "chain",
        provider_name: "整链",
        model_id: picked.input_source,
        protocol: null,
        sample_index: idx,
        cold: idx === 1,
        status: "error",
        ok: false,
        voided: true,
        evidence: "cloud_real",
        elapsed_ms: null,
        first_audio_ms: null,
        stages: null,
        first_token_ms: null,
        http_status: null,
        fallback: false,
        input_source: picked.input_source,
        category: "connectivity",
        error: { code: "connection_lost", category: "connectivity", message: `整链请求中途断开，该条作废：${err?.message || err}` },
        warning: null,
        steps: [],
        child_archive_rel: null,
      };
      samples.push(archive ? archive.appendSample(voidSample) : voidSample);
      stopReason = `第 ${idx} 次整链请求中途断开，该条样本已作废并停止后续样本`;
      stopNextStep = "检查 MOSS 进程与本机网络稳定性后重测。";
      break;
    }

    const { res } = callResult;
    if (res.status !== 200) {
      const code = res.data?.error || `http_${res.status}`;
      const msg = res.data?.message || `后端拒绝执行（HTTP ${res.status} ${code}）`;
      stopReason = `${msg}（${code}）`;
      stopNextStep = res.data?.next_step || "请按提示处理后重试。";
      stoppedByNotTested = true;
      break;
    }

    const d = res.data || {};
    if (d.quota) quotaAfter = d.quota;
    const steps = Array.isArray(d.steps) ? d.steps : [];
    const inputSource = d.input_source || picked.input_source;
    if (inputSource === "synthesized") usedSynthesized = true;

    let sampleHasCloud = false;
    for (const st of steps) {
      if (st && st.status !== "not_run") {
        sawExecutedStep = true;
        if (st.source === "cloud" || st.source === "colab") {
          sampleHasCloud = true;
          sawCloudStep = true;
        }
      }
    }
    const sampleEvidence = sampleHasCloud ? "cloud_real" : "local_real";

    const sample = {
      schema_version: 1,
      at: new Date().toISOString(),
      test_id: testDef.id,
      domain: testDef.domain,
      mode: "chain",
      slot: "voice_chain",
      provider_id: "chain",
      provider_name: "整链",
      model_id: inputSource,
      protocol: null,
      sample_index: idx,
      cold: idx === 1,
      status: d.ok ? "passed" : "failed",
      ok: Boolean(d.ok),
      voided: false,
      evidence: sampleEvidence,
      elapsed_ms: typeof d.total_ms === "number" && Number.isFinite(d.total_ms) ? d.total_ms : null,
      first_audio_ms: typeof d.first_audio_ms === "number" && Number.isFinite(d.first_audio_ms) ? d.first_audio_ms : null,
      first_token_ms: typeof d.first_audio_ms === "number" && Number.isFinite(d.first_audio_ms) ? d.first_audio_ms : null,
      stages: null,
      http_status: null,
      fallback: steps.some((st) => st.key === "tts" && st.fallback),
      input_source: inputSource,
      failed_step: d.failed_step ?? null,
      recognized_chars: d.recognized_chars ?? null,
      reply_chars: d.reply_chars ?? null,
      category: steps.find((st) => st.status === "failed")?.category ?? null,
      error: d.ok ? null : { code: d.failed_step || "chain_failed", category: steps.find((st) => st.status === "failed")?.category || "unknown", message: `整链失败于步骤 ${d.failed_step || "未知"}` },
      warning: null,
      steps,
      child_archive_rel: null,
    };
    samples.push(archive ? archive.appendSample(sample) : sample);

    const fatalStep = steps.find(
      (st) => st.status === "failed" && ["authentication", "authorization", "quota"].includes(String(st.category || "")),
    );
    if (fatalStep) {
      if (idx < count) {
        stopReason = `第 ${idx} 次步骤 ${fatalStep.key} 遇鉴权/权限/余额错误（category=${fatalStep.category}），立即停止余下 ${count - idx} 次，不重试`;
        notes.push(stopReason);
      }
      break;
    }

    if (
      mayBill !== "no" &&
      d.quota &&
      typeof d.quota.remaining === "number" &&
      d.quota.remaining < reservePerCall &&
      idx < count
    ) {
      stopReason = `第 ${idx} 次后 24 小时配额已用尽（剩余 ${d.quota.remaining}/${d.quota.limit ?? quotaLimit}），停止余下 ${count - idx} 次`;
      stopNextStep = "配额用尽，剩余样本未执行。";
      stoppedByNotTested = true;
      notes.push(stopReason);
      break;
    }
  }

  if (usedSynthesized) {
    notes.unshift("⚠ 音频来源：合成声音（未在本机真人录音目录找到可用录音；结果不能替代真人录音或真小智麦克风实测）。");
  }

  const validSamples = samples.filter((s) => !s.voided).length;
  const passedSamples = samples.filter((s) => s.ok && !s.voided).length;
  const failedSamples = samples.filter((s) => !s.ok && !s.voided).length;
  const voidedSamples = samples.filter((s) => s.voided).length;
  const finalEvidence = sawExecutedStep && !sawCloudStep ? "local_real" : "cloud_real";

  let status;
  let exitCode;
  if (voidedSamples > 0) {
    status = "error";
    exitCode = 1;
  } else if (failedSamples > 0) {
    status = "failed";
    exitCode = 1;
  } else if (validSamples === 0 || stoppedByNotTested) {
    status = "not_tested";
    exitCode = 3;
  } else {
    status = "passed";
    exitCode = 0;
  }

  return {
    ...baseResult,
    evidence: finalEvidence,
    status,
    exit_code: exitCode,
    valid_samples: validSamples,
    passed_samples: passedSamples,
    failed_samples: failedSamples,
    voided_samples: voidedSamples,
    finished_at: new Date().toISOString(),
    duration_ms: Date.now() - t0,
    reason: stopReason,
    next_step: stopNextStep,
    notes,
    quota_after: quotaAfter,
    samples,
  };
}

/** 估算语料条目数，用于在拦截付费/真小智调用前报告预计请求数。 */
function estimateCorpusCount(corpusPath, fallbackCount) {
  try {
    if (!corpusPath || !existsSync(corpusPath)) return fallbackCount;
    const parsed = JSON.parse(readFileSync(corpusPath, "utf8"));
    if (Array.isArray(parsed)) return parsed.length;
    if (Array.isArray(parsed?.turns)) return parsed.turns.length;
    if (Array.isArray(parsed?.sentences)) return parsed.sentences.length;
    if (Array.isArray(parsed?.items)) return parsed.items.length;
    return fallbackCount;
  } catch {
    return fallbackCount;
  }
}

/**
 * 纯函数：翻译子脚本退出码与 summary 内容，确保：
 * - 激光 2 = 安全违反，1 且 precheckBlocked = not_tested（3）；
 * - tts-bench 2 = 参数错（4）；
 * - 有效执行数为 0 绝不能通过。
 */
export function translateChildScriptOutcome({
  kind,
  childExitCode,
  summary = null,
  resultsJsonlCount = null,
  resultsJsonlOkCount = null,
  stdout = "",
  stderr = "",
  defaultEvidence = "software",
  cloudIncluded = false,
}) {
  const combinedOut = `${stdout}\n${stderr}`;

  if (kind === "laser_sim" || kind === "laser_gcode") {
    if (childExitCode === 2 || (summary?.safetyViolationCount ?? 0) > 0) {
      return {
        status: "failed",
        exit_code: 2,
        evidence: defaultEvidence,
        valid_samples: summary?.totalScenarios ?? 0,
        passed_samples: summary?.passedScenarios ?? 0,
        failed_samples: summary?.failedScenarios ?? 0,
        reason: `发现安全类不变量违反（${summary?.safetyViolationCount ?? 1} 项）`,
        next_step: "查看子归档 report.md 与 invariants.jsonl 排查安全违反。",
      };
    }
    if (!summary) {
      return {
        status: "error",
        exit_code: 1,
        evidence: defaultEvidence,
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: `子脚本未生成 summary.json（exit=${childExitCode}）`,
        next_step: "检查 stderr 输出与 moss-host 构建状态。",
      };
    }
    const total = Number(summary.totalScenarios) || 0;
    const passed = Number(summary.passedScenarios) || 0;
    const failed = Number(summary.failedScenarios) || Math.max(0, total - passed);
    if (total === 0) {
      return {
        status: "error",
        exit_code: 1,
        evidence: defaultEvidence,
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: "实际执行场景数为 0，拒绝判为通过",
        next_step: "检查 --scenario 参数是否匹配场景集。",
      };
    }
    if (childExitCode !== 0 || failed > 0 || (summary.errorViolationCount ?? 0) > 0) {
      return {
        status: "failed",
        exit_code: 1,
        evidence: defaultEvidence,
        valid_samples: total,
        passed_samples: passed,
        failed_samples: Math.max(failed, 1),
        reason: `场景未全部通过（通过 ${passed}/${total}，一般失败 ${summary.errorViolationCount ?? 0}）`,
        next_step: "查看子归档 report.md 定位失败场景。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence: defaultEvidence,
      valid_samples: passed,
      passed_samples: passed,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "laser_readonly") {
    if (summary?.precheckBlocked === true) {
      return {
        status: "not_tested",
        exit_code: 3,
        evidence: "device_readonly",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: summary.blockReason || "L1 只读核对预检未通过（未触碰设备）",
        next_step: "确认 MOSS 运行中、激光机已连接且无活动/待确认停机任务后重试。",
      };
    }
    if (childExitCode === 2 || (summary?.safetyViolationCount ?? 0) > 0) {
      return {
        status: "failed",
        exit_code: 2,
        evidence: "device_readonly",
        valid_samples: summary?.connected ? 1 : 0,
        passed_samples: 0,
        failed_samples: 1,
        reason: `L1 只读核对发现安全类问题（${summary?.safetyViolationCount ?? 1} 项）`,
        next_step: "立即查看子归档 report.md 与 firmware.json 核查固件配置（例如 $32=1 / 引脚状态）。",
      };
    }
    if (!summary) {
      return {
        status: "error",
        exit_code: 1,
        evidence: "device_readonly",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: `L1 脚本未生成 summary.json（exit=${childExitCode}）`,
        next_step: "检查 MOSS 运行状态与 stderr 输出。",
      };
    }
    if (summary.connected !== true) {
      return {
        status: "not_tested",
        exit_code: 3,
        evidence: "device_readonly",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: "未成功连通激光机（summary.connected !== true），拒绝判为通过",
        next_step: "请先在 MOSS 桌面工作台连接激光雕刻机并完成握手。",
      };
    }
    if (childExitCode !== 0) {
      return {
        status: "failed",
        exit_code: 1,
        evidence: "device_readonly",
        valid_samples: 1,
        passed_samples: 0,
        failed_samples: 1,
        reason: `L1 只读核对失败（exit=${childExitCode}）`,
        next_step: "查看子归档 report.md。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence: "device_readonly",
      valid_samples: 1,
      passed_samples: 1,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "laser_dryrun") {
    if (summary?.precheckBlocked === true) {
      return {
        status: "not_tested",
        exit_code: 3,
        evidence: "device_dryrun",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: summary.precheckReason || summary.blockReason || "L2 空跑预检未通过（未触碰设备）",
        next_step: "确认 MOSS 运行中、激光机已连接且空闲，并由用户在桌面手动打开「允许 AI 真机空跑测试」开关。",
      };
    }
    if (childExitCode === 2 || (summary?.safetyViolationCount ?? 0) > 0) {
      return {
        status: "failed",
        exit_code: 2,
        evidence: "device_dryrun",
        valid_samples: summary?.totalScenarios ?? 0,
        passed_samples: summary?.passedScenarios ?? 0,
        failed_samples: Math.max(1, (summary?.totalScenarios ?? 0) - (summary?.passedScenarios ?? 0)),
        reason: `L2 真机空跑发现安全类违反（${summary?.safetyViolationCount ?? 1} 项）`,
        next_step: "立即检查子归档 report.md 与 status-reports.jsonl，排查空跑改写与限速保护。",
      };
    }
    if (!summary) {
      return {
        status: "error",
        exit_code: 1,
        evidence: "device_dryrun",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: `L2 脚本未生成 summary.json（exit=${childExitCode}）`,
        next_step: "检查 MOSS 运行状态与 stderr 输出。",
      };
    }
    const total = Number(summary.totalScenarios) || 0;
    const passed = Number(summary.passedScenarios) || 0;
    if (total === 0) {
      return {
        status: "error",
        exit_code: 1,
        evidence: "device_dryrun",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: "L2 实际执行场景数为 0，拒绝判为通过",
        next_step: "核对 --scenario 名称与机器状态。",
      };
    }
    if (childExitCode !== 0 || passed < total || (summary.errorViolationCount ?? 0) > 0) {
      return {
        status: "failed",
        exit_code: 1,
        evidence: "device_dryrun",
        valid_samples: total,
        passed_samples: passed,
        failed_samples: Math.max(1, total - passed),
        reason: `L2 空跑存在失败场景（通过 ${passed}/${total}，一般失败 ${summary.errorViolationCount ?? 0}）`,
        next_step: "查看子归档 report.md 与 steps.jsonl。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence: "device_dryrun",
      valid_samples: passed,
      passed_samples: passed,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "voice_tts") {
    if (childExitCode === 2) {
      return {
        status: "error",
        exit_code: 4,
        evidence: cloudIncluded ? "cloud_real" : "local_real",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: `tts-bench 参数错误：${stderr.trim() || "请检查参数"}`,
        next_step: "使用 describe voice.tts 查看合法参数。",
      };
    }
    if (!summary) {
      const notConnected = /找不到调试令牌|调试令牌|无法连接|ECONNREFUSED|401|403|未运行|无可运行|未找到/i.test(combinedOut);
      return {
        status: notConnected ? "not_tested" : "error",
        exit_code: notConnected ? 3 : 1,
        evidence: cloudIncluded ? "cloud_real" : "local_real",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: stderr.trim() || `tts-bench 未生成 summary.json（exit=${childExitCode}）`,
        next_step: notConnected ? "确认 MOSS 调试开关与本地 TTS 模型就绪后重试。" : "检查 stderr 排查错误。",
      };
    }
    const evidence = summary.cloud_included ? "cloud_real" : "local_real";
    const total = Number(summary.counts?.total_tasks) || 0;
    const passed = Number(summary.counts?.succeeded) || 0;
    const failed = Number(summary.counts?.failed) || 0;
    if (total === 0) {
      const noModels = (Number(summary.counts?.models_tested) || 0) === 0;
      return {
        status: noModels ? "not_tested" : "error",
        exit_code: noModels ? 3 : 1,
        evidence,
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: noModels ? "无可运行的合成模型（models_tested=0）" : "合成样本数为 0，拒绝判为通过",
        next_step: "在语音中心下载本地合成模型，或显式传 --models cloud --accept-cost。",
      };
    }
    if (childExitCode !== 0 || failed > 0) {
      return {
        status: "failed",
        exit_code: 1,
        evidence,
        valid_samples: total,
        passed_samples: passed,
        failed_samples: Math.max(failed, 1),
        reason: `TTS 横评存在失败句（成功 ${passed}/${total}，失败 ${failed}）`,
        next_step: "查看子归档 report.md 与 results.jsonl。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence,
      valid_samples: passed,
      passed_samples: passed,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "voice_asr") {
    const evidence = cloudIncluded ? "cloud_real" : "local_real";
    const total = Number(resultsJsonlCount) || 0;
    const ok = Number(resultsJsonlOkCount) || 0;
    if (total === 0) {
      const missingPrereq = /未找到已标注|未找到可用的本地或云端识别模型|找不到 moss-voice-local/i.test(combinedOut);
      return {
        status: missingPrereq ? "not_tested" : "error",
        exit_code: missingPrereq ? 3 : 1,
        evidence,
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: stderr.trim() || "离线识别测评未产出有效样本（n=0）",
        next_step: missingPrereq
          ? "先在语音中心开启完整过程记录、完成真值标注并安装本地识别模型。"
          : "检查 stderr 排查错误。",
      };
    }
    if (childExitCode !== 0 || ok === 0) {
      return {
        status: "failed",
        exit_code: 1,
        evidence,
        valid_samples: total,
        passed_samples: ok,
        failed_samples: Math.max(1, total - ok),
        reason: stderr.trim() || `离线识别测评存在全部失败的模型（成功 ${ok}/${total}）`,
        next_step: "查看子归档 report.md 与 results.jsonl。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence,
      valid_samples: ok,
      passed_samples: ok,
      failed_samples: total - ok,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "voice_live" || kind === "voice_e2e") {
    if (!summary) {
      const missingPrereq = /未检测到在线小智|缺唤醒词录音|缺少真人录音|未找到.*录音|找不到调试令牌|调试令牌|无法连接|ECONNREFUSED|401|403|未运行/i.test(
        combinedOut,
      );
      return {
        status: missingPrereq ? "not_tested" : "error",
        exit_code: missingPrereq ? 3 : 1,
        evidence: "device_real",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: stderr.trim() || `未生成 summary.json（exit=${childExitCode}）`,
        next_step: missingPrereq ? "确认小智在线、调试开关已开且真人录音/唤醒录音就绪后重试。" : "检查 stderr 排查错误。",
      };
    }
    const executed = Number(summary.counts?.executed) || 0;
    const passed = Number(summary.counts?.passed) || 0;
    const failed = Number(summary.counts?.failed) || 0;
    if (executed === 0) {
      return {
        status: "not_tested",
        exit_code: 3,
        evidence: "device_real",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: summary.stop_reason || "实际执行轮次为 0，拒绝判为通过",
        next_step: "确认设备在线且具备可用语料/真人录音。",
      };
    }
    if (childExitCode !== 0 || failed > 0 || Boolean(summary.stop_reason)) {
      return {
        status: "failed",
        exit_code: 1,
        evidence: "device_real",
        valid_samples: executed,
        passed_samples: passed,
        failed_samples: Math.max(failed, summary.stop_reason ? 1 : 0),
        reason: summary.stop_reason || `存在失败轮次（通过 ${passed}/${executed}，失败 ${failed}）`,
        next_step: "查看子归档 report.md 与 timeline.txt。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence: "device_real",
      valid_samples: passed,
      passed_samples: passed,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "voice_regression") {
    const isAsrOnly = summary?.mode === "asr-only" || defaultEvidence !== "device_real";
    const evidence = isAsrOnly ? (cloudIncluded ? "cloud_real" : "local_real") : "device_real";
    if (!summary) {
      const missingPrereq = /回归集为空|未找到.*回归|未检测到在线小智|找不到调试令牌|找不到 moss-voice-local|未找到可用的/i.test(
        combinedOut,
      );
      return {
        status: missingPrereq ? "not_tested" : "error",
        exit_code: missingPrereq ? 3 : 1,
        evidence,
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: stderr.trim() || `未生成 summary.json（exit=${childExitCode}）`,
        next_step: missingPrereq ? "确认已有回归用例与对应设备/模型后再运行。" : "检查 stderr 排查错误。",
      };
    }
    const executed = isAsrOnly ? Number(summary.counts?.checked_cases) || 0 : Number(summary.counts?.executed) || 0;
    const passed = isAsrOnly ? Number(summary.counts?.passed_cases) || 0 : Number(summary.counts?.passed) || 0;
    const failed = isAsrOnly ? Number(summary.counts?.failed_cases) || 0 : Number(summary.counts?.failed) || 0;
    if (executed === 0) {
      return {
        status: "not_tested",
        exit_code: 3,
        evidence,
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: summary.stop_reason || "实际核对用例数为 0，拒绝判为通过",
        next_step: "确认回归用例包含对应期望字段（如 expect.text）。",
      };
    }
    if (childExitCode !== 0 || failed > 0 || summary.stopped_early) {
      return {
        status: "failed",
        exit_code: 1,
        evidence,
        valid_samples: executed,
        passed_samples: passed,
        failed_samples: Math.max(failed, 1),
        reason: summary.stop_reason || `回归回放未全部通过（通过 ${passed}/${executed}，失败 ${failed}）`,
        next_step: "查看子归档 report.md。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence,
      valid_samples: passed,
      passed_samples: passed,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "voice_endpoint_review") {
    let parsed = summary;
    if (!parsed && stdout.trim()) {
      try {
        parsed = JSON.parse(stdout);
      } catch {
        parsed = null;
      }
    }
    if (!parsed) {
      return {
        status: childExitCode === 0 ? "error" : "failed",
        exit_code: 1,
        evidence: "local_real",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: stderr.trim() || "未解析到判停复盘 JSON 输出",
        next_step: "检查过程记录目录权限与文件内容。",
      };
    }
    const turns = Number(parsed.speculative_turns) || 0;
    if (turns === 0) {
      return {
        status: "not_tested",
        exit_code: 3,
        evidence: "local_real",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: "过程记录里没有静音判停样本（speculative_turns=0）",
        next_step: "在 MOSS 语音中心开启「完整过程记录」并积累真实对话后再运行。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence: "local_real",
      valid_samples: turns,
      passed_samples: turns,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "ui_browser") {
    if (childExitCode === 2) {
      return {
        status: "error",
        exit_code: 4,
        evidence: "software",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: `浏览器测试参数错误：${stderr.trim() || "请检查参数"}`,
        next_step: "检查 --filter / --jobs 参数。",
      };
    }
    const passCount = (stdout.match(/^\s*PASS\s+/gm) || []).length;
    const failCount = (combinedOut.match(/^\s*FAIL\s+/gm) || []).length;
    if (/未匹配到任何前端浏览器测试文件/.test(combinedOut)) {
      return {
        status: "not_tested",
        exit_code: 3,
        evidence: "software",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: "未匹配到任何前端浏览器测试文件",
        next_step: "检查 --filter 过滤词。",
      };
    }
    if (passCount + failCount === 0) {
      return {
        status: "error",
        exit_code: 1,
        evidence: "software",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: `未检测到有效浏览器测试样本（exit=${childExitCode}）`,
        next_step: "检查 Playwright 安装与 stderr 输出。",
      };
    }
    if (childExitCode !== 0 || failCount > 0) {
      return {
        status: "failed",
        exit_code: 1,
        evidence: "software",
        valid_samples: passCount + failCount,
        passed_samples: passCount,
        failed_samples: Math.max(failCount, 1),
        reason: `前端浏览器测试存在失败项（通过 ${passCount}，失败 ${failCount}）`,
        next_step: "查看 stderr 中的失败用例详情。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence: "software",
      valid_samples: passCount,
      passed_samples: passCount,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  if (kind === "ui_e2e") {
    const passMatch = stdout.match(/# pass (\d+)/g) || [];
    const failMatch = stdout.match(/# fail (\d+)/g) || [];
    const passed = passMatch.reduce((sum, s) => sum + Number(s.replace("# pass ", "")), 0);
    const failed = failMatch.reduce((sum, s) => sum + Number(s.replace("# fail ", "")), 0);
    if (/找不到 moss-host/.test(combinedOut)) {
      return {
        status: "not_tested",
        exit_code: 3,
        evidence: "simulated",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: "找不到 moss-host 可执行文件",
        next_step: "先运行 cargo build -p moss-host --release。",
      };
    }
    if (childExitCode !== 0 || failed > 0) {
      return {
        status: "failed",
        exit_code: 1,
        evidence: "simulated",
        valid_samples: passed + failed,
        passed_samples: passed,
        failed_samples: Math.max(failed, 1),
        reason: `端到端测试失败（exit=${childExitCode}，通过 ${passed}，失败 ${failed}）`,
        next_step: "查看输出日志定位失败用例。",
      };
    }
    if (passed === 0) {
      return {
        status: "error",
        exit_code: 1,
        evidence: "simulated",
        valid_samples: 0,
        passed_samples: 0,
        failed_samples: 0,
        reason: "端到端测试未解析到有效通过样本（passed=0），拒绝判为通过",
        next_step: "检查 E2E 测试输出。",
      };
    }
    return {
      status: "passed",
      exit_code: 0,
      evidence: "simulated",
      valid_samples: passed,
      passed_samples: passed,
      failed_samples: 0,
      reason: null,
      next_step: null,
    };
  }

  return {
    status: "error",
    exit_code: 1,
    evidence: defaultEvidence,
    valid_samples: 0,
    passed_samples: 0,
    failed_samples: 0,
    reason: `未知子脚本类型：${kind}`,
    next_step: "检查 registry.json 配置。",
  };
}

function readJsonQuiet(filePath) {
  if (!existsSync(filePath)) return null;
  try {
    return JSON.parse(readFileSync(filePath, "utf8"));
  } catch {
    return null;
  }
}

function countResultsJsonl(filePath) {
  if (!existsSync(filePath)) return { total: 0, ok: 0 };
  const lines = readFileSync(filePath, "utf8")
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
  let total = 0;
  let ok = 0;
  for (const line of lines) {
    try {
      const obj = JSON.parse(line);
      total += 1;
      if (!obj.error) ok += 1;
    } catch {
      // 忽略坏行
    }
  }
  return { total, ok };
}

function spawnNodeScript(scriptAbs, args, { cwd = REPO_ROOT, onChild = null, forwardToStderr = false } = {}) {
  return new Promise((resolvePromise) => {
    const child = spawn(process.execPath, [scriptAbs, ...args], {
      cwd,
      env: process.env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    onChild?.(child);
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => {
      const s = String(chunk);
      stdout += s;
      if (forwardToStderr) process.stderr.write(s);
    });
    child.stderr.on("data", (chunk) => {
      const s = String(chunk);
      stderr += s;
      if (forwardToStderr) process.stderr.write(s);
    });
    child.once("error", (err) => {
      onChild?.(null);
      resolvePromise({ code: 1, signal: null, stdout, stderr: `${stderr}\n${err.message}` });
    });
    child.once("exit", (code, signal) => {
      onChild?.(null);
      resolvePromise({ code: code ?? 1, signal, stdout, stderr });
    });
  });
}

function hasHostBinary() {
  try {
    resolveHostBinary(REPO_ROOT);
    return true;
  } catch {
    return false;
  }
}

function hasPlaywrightInstalled() {
  return existsSync(join(REPO_ROOT, "frontend", "node_modules", "playwright"));
}

/** 执行受控子脚本测试项。 */
export async function runScriptTest({
  testDef,
  parsedFlags,
  runtimeDir,
  archive,
  manifestState,
  redactOpts,
  jsonMode = false,
  onChild = null,
}) {
  const kind = testDef.runner.kind;
  const scriptAbs = resolve(REPO_ROOT, testDef.runner.script);
  const flagMap = new Map();
  for (const item of parsedFlags) {
    if (flagMap.has(item.flag)) {
      const prev = flagMap.get(item.flag);
      flagMap.set(item.flag, Array.isArray(prev) ? [...prev, item.value] : [prev, item.value]);
    } else {
      flagMap.set(item.flag, item.value);
    }
  }
  const acceptCost = Boolean(flagMap.get("--accept-cost"));
  const validatedScenarios = resolveValidatedScenarios(testDef, parsedFlags);

  const startedAt = new Date().toISOString();
  const t0 = Date.now();
  const makeNotTested = (reason, nextStep, extra = {}) => ({
    test_id: testDef.id,
    title: testDef.title,
    domain: testDef.domain,
    status: "not_tested",
    exit_code: 3,
    evidence: extra.evidence || testDef.evidence,
    valid_samples: 0,
    passed_samples: 0,
    failed_samples: 0,
    voided_samples: 0,
    started_at: startedAt,
    finished_at: new Date().toISOString(),
    duration_ms: null,
    child_archive_rel: null,
    reason,
    next_step: nextStep,
    notes: extra.notes || [],
    quota_after: null,
    samples: [],
    ...extra,
  });

  // 1. 事前前提与费用门禁（未过门禁 0 次子进程启动、0 次上游请求）
  if (kind === "laser_sim" || kind === "laser_gcode") {
    if (!hasHostBinary()) {
      return makeNotTested(
        "找不到已构建的 moss-host 可执行文件",
        "由开发者或 AI 先运行 cargo build -p moss-host --release 后再执行。",
      );
    }
  }

  if (kind === "ui_browser") {
    if (!hasPlaywrightInstalled()) {
      return makeNotTested(
        "未安装前端 Playwright 依赖（frontend/node_modules/playwright 不存在）",
        "由开发者或 AI 在 frontend/ 目录执行 npm ci 并安装浏览器后再测。",
      );
    }
  }

  if (kind === "ui_e2e") {
    const apiOnly = Boolean(flagMap.get("--api-only"));
    if (!hasHostBinary()) {
      return makeNotTested("找不到 moss-host 可执行文件", "先运行 cargo build -p moss-host --release。");
    }
    if (!apiOnly && !hasPlaywrightInstalled()) {
      return makeNotTested(
        "未安装前端 Playwright 依赖（可加 --api-only 仅测 API 端到端）",
        "在 frontend/ 目录安装依赖，或加 --api-only。",
      );
    }
  }

  if (kind === "laser_readonly" || kind === "laser_dryrun") {
    const probe = await probeLocalLaserWeb({ runtimeDir });
    if (!probe.reachable) {
      return makeNotTested(`未连接 MOSS 激光服务：${probe.reason}`, probe.next_step);
    }
    if (!probe.laser_connected) {
      return makeNotTested(
        "未检测到已连接的激光雕刻机（未触碰设备）",
        "请用户先在 MOSS 桌面工作台连接激光雕刻机并完成握手探测。",
      );
    }
    if (probe.laser_idle === false) {
      return makeNotTested(
        `检测到正在运行或待确认停机的激光任务（${probe.busy_jobs.length} 项），已中止且未触碰设备`,
        "请等待当前任务完成或由用户在桌面确认停机后再测。",
      );
    }
    if (kind === "laser_dryrun" && !probe.laser_dry_run_enabled) {
      return makeNotTested(
        "桌面端「允许 AI 真机空跑测试（不出光、限速）」开关未开启（绝不代开开关）",
        "请用户在 MOSS 桌面端「AI 中心 › AI 测试与验收 › 激光雕刻机测试」手动打开空跑开关后再运行。",
      );
    }
  }

  let cloudIncluded = false;
  let effectiveModelsArg = null;

  if (kind === "voice_asr" || (kind === "voice_regression" && Boolean(flagMap.get("--asr-only")))) {
    const rawModels = flagMap.get("--models");
    const installedLocal = discoverInstalledLocalModels(runtimeDir).map((m) => m.id);
    if (rawModels) {
      const tokens = String(rawModels)
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      if (tokens.length === 0) throw makeArgError("--models 不能为空");
      for (const tok of tokens) {
        if (tok === "cloud" || tok.startsWith("cloud:")) {
          cloudIncluded = true;
        } else if (!LOCAL_ASR_ID_SET.has(tok)) {
          throw makeArgError(`未知识别模型：${tok}（本地模型：${[...LOCAL_ASR_ID_SET].join(", ")}，云端：cloud）`);
        }
      }
      if (cloudIncluded && !acceptCost) {
        const corpusDir = flagMap.get("--corpus-dir") ? resolve(String(flagMap.get("--corpus-dir"))) : join(runtimeDir, "asr-corpus");
        const traceDir = flagMap.get("--corpus-dir") ? null : resolveProcessTraceDir(runtimeDir);
        const corpusCount = kind === "voice_asr" ? loadLabeledCorpus(corpusDir, traceDir).length : 0;
        const noiseCount = String(flagMap.get("--noise-levels") || "0,888,999").split(",").filter(Boolean).length;
        const est = corpusCount > 0 ? corpusCount * noiseCount : "按已标注语料 × 噪声档位数";
        return makeNotTested(
          `--models 包含云端识别（cloud），会产生上游费用（预计最多 ${est} 次请求）。未传 --accept-cost，未启动测评`,
          "确认费用后加 --accept-cost 重新运行，或去掉 cloud 仅测本地模型。",
          { evidence: "cloud_real" },
        );
      }
      effectiveModelsArg = tokens.join(",");
    } else {
      // 始终显式传本地模型列表，防止 asr-bench.mjs 默认误触云端
      if (installedLocal.length === 0) {
        return makeNotTested(
          "运行目录中未找到已安装的本地识别模型（默认不调用云端识别）",
          "请用户在 MOSS 语音中心下载至少一个本地识别模型，或经用户同意后显式传 --models cloud --accept-cost。",
          { evidence: "local_real" },
        );
      }
      effectiveModelsArg = installedLocal.join(",");
    }

    const wantsLocal = effectiveModelsArg
      .split(",")
      .map((s) => s.trim())
      .some((tok) => LOCAL_ASR_ID_SET.has(tok));
    if (wantsLocal && !resolveHelperExe("")) {
      return makeNotTested(
        "找不到本地识别辅助程序 moss-voice-local",
        "由开发者或 AI 构建/安装 moss-voice-local 后再测。",
        { evidence: "local_real" },
      );
    }
    if (kind === "voice_asr") {
      const corpusDir = flagMap.get("--corpus-dir") ? resolve(String(flagMap.get("--corpus-dir"))) : join(runtimeDir, "asr-corpus");
      const traceDir = flagMap.get("--corpus-dir") ? null : resolveProcessTraceDir(runtimeDir);
      if (loadLabeledCorpus(corpusDir, traceDir).length === 0) {
        return makeNotTested(
          "未找到已标注的识别语料（.label.json）",
          "请用户在 MOSS 语音中心开启「完整过程记录与原始录音」并完成真值标注后再运行。",
          { evidence: cloudIncluded ? "cloud_real" : "local_real" },
        );
      }
    }
  }

  if (kind === "voice_tts") {
    const rawModels = flagMap.get("--models");
    if (rawModels) {
      const tokens = String(rawModels)
        .split(",")
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean);
      if (tokens.includes("cloud")) {
        cloudIncluded = true;
      } else if (tokens.includes("primary")) {
        const primaryTts = (manifestState.manifest?.slots || []).find((s) => s.slot === "voice_tts");
        if (!primaryTts || primaryTts.may_bill !== "no") cloudIncluded = true;
      }
      if (cloudIncluded && !acceptCost) {
        const corpusPath = flagMap.get("--corpus")
          ? resolve(String(flagMap.get("--corpus")))
          : join(REPO_ROOT, "scripts", "voice-bench", "tts-corpus.json");
        const est = estimateCorpusCount(corpusPath, 10);
        return makeNotTested(
          `voice.tts 包含云端合成（--models ${rawModels}），预计最多发送 ${est} 次上游合成请求。未传 --accept-cost，未启动横评`,
          "请先征得用户同意后加上 --accept-cost 重新运行，或省略 --models 仅测本地合成模型。",
          { evidence: "cloud_real" },
        );
      }
    }
    if (!manifestState.connected) {
      return makeNotTested(`未连接 MOSS 调试接口：${manifestState.reason}`, manifestState.next_step, {
        evidence: cloudIncluded ? "cloud_real" : "local_real",
      });
    }
    if (manifestState.manifest?.voice_service_running === false) {
      return makeNotTested(
        "内置语音服务未运行",
        "请在 MOSS 桌面端「语音中心 › 服务」启动内置语音服务后再测。",
        { evidence: cloudIncluded ? "cloud_real" : "local_real" },
      );
    }
  }

  // 真小智相关测试（不受 100 次调试配额限制，必须显式 --accept-cost 并提示先问用户）
  const isRealXiaozhi =
    kind === "voice_live" ||
    kind === "voice_e2e" ||
    (kind === "voice_regression" && !Boolean(flagMap.get("--asr-only")));

  if (isRealXiaozhi) {
    if (!acceptCost) {
      const defaultCorpus =
        kind === "voice_live"
          ? join(REPO_ROOT, "scripts", "voice-bench", "live-corpus.json")
          : kind === "voice_e2e"
            ? join(REPO_ROOT, "scripts", "voice-bench", "e2e-corpus.json")
            : null;
      const corpusPath = flagMap.get("--corpus") ? resolve(String(flagMap.get("--corpus"))) : defaultCorpus;
      const estTurns = corpusPath ? estimateCorpusCount(corpusPath, 8) : "按回归用例数";
      return makeNotTested(
        `真小智测试（${testDef.id}）不受 24 小时 100 次调试配额限制，且可能产生云端识别/对话/合成费用（预计约 ${estTurns} 轮对话）。未传 --accept-cost，未启动测试`,
        "请先向用户确认本次真小智联调/外放测试与费用，征得同意后再加 --accept-cost 重新运行。",
      );
    }
    if (!manifestState.connected) {
      return makeNotTested(`未连接 MOSS 调试接口：${manifestState.reason}`, manifestState.next_step);
    }
    if (manifestState.manifest?.voice_service_running === false) {
      return makeNotTested(
        "内置语音服务未运行",
        "请在 MOSS 桌面端「语音中心 › 服务」启动内置语音服务。",
      );
    }
  }

  if (kind === "voice_endpoint_review") {
    const traceDir = resolveProcessTraceDir(runtimeDir);
    if (!existsSync(traceDir)) {
      return makeNotTested(
        "运行目录中不存在完整过程记录目录（logs/process-trace）",
        "请用户在 MOSS 语音中心开启「完整过程记录」并用小智对话后再运行复盘。",
      );
    }
  }

  // 2. 组装子脚本参数（严格白名单，绝不传 --accept-cost 给不认识它的子脚本）
  const childSlug = testDef.id.replace(/[^a-z0-9._-]+/gi, "-");
  const childOutDir = archive ? join(archive.archiveDir, "child", childSlug) : null;
  if (childOutDir) mkdirSync(childOutDir, { recursive: true });

  const childArgs = [];
  if (kind === "laser_gcode") {
    childArgs.push("--scenario", validatedScenarios.join(","));
  }
  for (const item of parsedFlags) {
    if (item.flag === "--accept-cost") continue;
    if (kind === "laser_gcode" && item.flag === "--scenario") continue;
    if ((kind === "voice_asr" || kind === "voice_regression") && item.flag === "--models") continue;
    if (item.value === true) childArgs.push(item.flag);
    else childArgs.push(item.flag, String(item.value));
  }

  if (effectiveModelsArg && (kind === "voice_asr" || (kind === "voice_regression" && Boolean(flagMap.get("--asr-only"))))) {
    childArgs.push("--models", effectiveModelsArg);
  }
  if (
    ["laser_readonly", "laser_dryrun", "voice_asr", "voice_tts", "voice_live", "voice_e2e", "voice_regression"].includes(kind)
  ) {
    childArgs.push("--runtime-dir", resolve(runtimeDir));
  }
  if (
    childOutDir &&
    ["laser_sim", "laser_gcode", "laser_readonly", "laser_dryrun", "voice_asr", "voice_tts", "voice_live", "voice_e2e", "voice_regression"].includes(
      kind,
    )
  ) {
    childArgs.push("--out-dir", childOutDir);
  }
  if (kind === "voice_endpoint_review") {
    childArgs.push("--dir", resolveProcessTraceDir(runtimeDir), "--json");
  }

  // 3. 启动子脚本并等待退出
  const runOut = await spawnNodeScript(scriptAbs, childArgs, {
    cwd: REPO_ROOT,
    onChild,
    forwardToStderr: !jsonMode,
  });

  // 4. 读取子归档并翻译结论与退出码
  const summaryPath = childOutDir ? join(childOutDir, "summary.json") : null;
  const childSummary = summaryPath ? readJsonQuiet(summaryPath) : null;
  const resultsStats =
    kind === "voice_asr" && childOutDir ? countResultsJsonl(join(childOutDir, "results.jsonl")) : null;

  const isRegressionAsrOnly = kind === "voice_regression" && Boolean(flagMap.get("--asr-only"));
  const translated = translateChildScriptOutcome({
    kind,
    childExitCode: runOut.code,
    summary: childSummary,
    resultsJsonlCount: resultsStats?.total ?? null,
    resultsJsonlOkCount: resultsStats?.ok ?? null,
    stdout: runOut.stdout,
    stderr: runOut.stderr,
    defaultEvidence: isRegressionAsrOnly ? (cloudIncluded ? "cloud_real" : "local_real") : testDef.evidence,
    cloudIncluded,
  });

  const childRel = archive && childOutDir && existsSync(childOutDir)
    ? toSafeRelativeArchivePath(archive.archiveDir, childOutDir)
    : null;
  const elapsedMs = Date.now() - t0;

  const samples = [];
  if (translated.status !== "not_tested") {
    const sample = {
      schema_version: 1,
      at: new Date().toISOString(),
      test_id: testDef.id,
      title: testDef.title,
      domain: testDef.domain,
      mode: "script",
      slot: null,
      provider_id: testDef.domain,
      provider_name: testDef.domain,
      model_id: testDef.id,
      protocol: null,
      sample_index: 1,
      cold: true,
      status: translated.status,
      ok: translated.status === "passed",
      voided: false,
      evidence: translated.evidence,
      elapsed_ms: elapsedMs,
      stages: null,
      first_token_ms: null,
      http_status: null,
      fallback: false,
      input_source: null,
      category: null,
      error: translated.status === "passed" ? null : { code: `exit_${translated.exit_code}`, category: "unknown", message: translated.reason || "子脚本执行未通过" },
      warning: null,
      child_archive_rel: childRel,
      valid_sub_samples: translated.valid_samples,
    };
    samples.push(archive ? archive.appendSample(sample) : sample);
  }

  return {
    test_id: testDef.id,
    title: testDef.title,
    domain: testDef.domain,
    status: translated.status,
    exit_code: translated.exit_code,
    evidence: translated.evidence,
    valid_samples: translated.valid_samples,
    passed_samples: translated.passed_samples,
    failed_samples: translated.failed_samples,
    voided_samples: 0,
    started_at: startedAt,
    finished_at: new Date().toISOString(),
    duration_ms: elapsedMs,
    child_archive_rel: childRel,
    reason: translated.reason ? redactAiText(translated.reason, redactOpts) : null,
    next_step: translated.next_step,
    notes: [],
    quota_after: null,
    samples,
  };
}

/** `doctor`：纯只读检查本机前提，列出每项条件的状态、缺失项与责任人（用户 / AI / 等待 / 未实现）。 */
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
      const devRes = await listDebugDevices(manifestState.baseUrl, manifestState.token);
      if (devRes.ok) {
        xiaozhiDevices = Array.isArray(devRes.data?.devices) ? devRes.data.devices : [];
      }
    } catch {
      xiaozhiDevices = null;
    }
  }

  const hostBinReady = hasHostBinary();
  const helperBinReady = Boolean(resolveHelperExe(""));
  const playwrightReady = hasPlaywrightInstalled();
  const installedLocalAsr = discoverInstalledLocalModels(rt).map((m) => m.id);
  const traceDir = resolveProcessTraceDir(rt);
  const asrCorpusCount = loadLabeledCorpus(join(rt, "asr-corpus"), traceDir).length;
  const recordingsDir = join(rt, BENCH_RECORDINGS_DIR_REL);
  const recordingsInfo = existsSync(recordingsDir) ? loadBenchRecordings(recordingsDir) : { userRecordings: [], onlineRecordings: [] };
  const usableHumanRecordings = recordingsInfo.userRecordings.filter((r) => !isWakeCorpusItem(r) && r.purpose !== "wake").length;
  const regressionDir = join(rt, "voice-bench", "regression");
  const regressionCount = existsSync(regressionDir)
    ? readdirSync(regressionDir, { withFileTypes: true }).filter((d) => d.isDirectory() && !d.isSymbolicLink()).length
    : 0;
  const traceDaysCount = existsSync(traceDir)
    ? readdirSync(traceDir, { withFileTypes: true }).filter((d) => d.isDirectory() && /^\d{4}-\d{2}-\d{2}$/.test(d.name)).length
    : 0;
  const playerInfo = detectPlayer();

  const boundSlots = (manifestState.manifest?.slots || []).filter((s) => s.bound).map((s) => s.slot);

  const checks = {
    moss_running: {
      ok: manifestState.connected || laserWeb.reachable,
      owner: "user",
      detail: manifestState.connected
        ? `调试入口已连通（app=${manifestState.manifest?.app_version || "未知"}）`
        : laserWeb.reachable
          ? "激光 Web 接口已连通（调试开关未开启）"
          : manifestState.reason,
      how_to_fix: "请用户启动 MOSS 桌面端。",
    },
    debug_switch: {
      ok: manifestState.connected,
      owner: "user",
      detail: manifestState.connected
        ? `已开启（有效期至 ${manifestState.manifest?.expires_at || "未知"}，24h 配额剩余 ${manifestState.manifest?.quota?.remaining ?? "未知"}/${manifestState.manifest?.quota?.limit ?? 100}）`
        : manifestState.reason,
      how_to_fix: "请用户在 MOSS 桌面端「AI 中心 › AI 测试与验收」开启「允许本机 AI 调试注入」。",
    },
    voice_service_running: {
      ok: Boolean(manifestState.connected && manifestState.manifest?.voice_service_running),
      owner: "user",
      detail: manifestState.connected
        ? (manifestState.manifest?.voice_service_running ? "内置语音服务运行中" : "内置语音服务未启动")
        : "未连调试入口，无法确认语音服务状态",
      how_to_fix: "请用户在 MOSS 桌面端「语音中心 › 服务」启动内置语音服务。",
    },
    slot_bound: {
      ok: boundSlots.length > 0,
      owner: "user",
      detail: manifestState.connected
        ? (boundSlots.length > 0 ? `已绑定 ${boundSlots.length} 个槽位（${boundSlots.join(", ")}）` : "当前无已绑定槽位")
        : "未连调试入口，无法查看槽位绑定",
      how_to_fix: "请用户在 MOSS 桌面端「AI 中心」为目标用途绑定模型。",
    },
    laser_connected: {
      ok: Boolean(laserWeb.reachable && laserWeb.laser_connected),
      owner: "user",
      detail: laserWeb.reachable
        ? (laserWeb.laser_connected ? "已记住/连通激光雕刻机" : "MOSS 未连接激光雕刻机")
        : laserWeb.reason,
      how_to_fix: "请用户在 MOSS 桌面工作台连接激光雕刻机并完成握手。",
    },
    laser_idle: {
      ok: Boolean(laserWeb.reachable && laserWeb.laser_idle === true),
      owner: "wait",
      detail: laserWeb.reachable
        ? (laserWeb.laser_idle ? "无活动或待确认停机激光任务" : `存在 ${laserWeb.busy_jobs.length} 个活动/待确认停机任务`)
        : "未连 MOSS，无法确认激光机是否空闲",
      how_to_fix: "等待当前激光任务结束，或由用户在桌面确认停机。",
    },
    laser_dry_run_switch: {
      ok: Boolean(laserWeb.reachable && laserWeb.laser_dry_run_enabled),
      owner: "user",
      detail: laserWeb.reachable
        ? (laserWeb.laser_dry_run_enabled ? "L2 空跑开关已开启" : "L2 空跑开关关闭（默认）")
        : "未连 MOSS，无法确认空跑开关状态",
      how_to_fix: "请用户在 MOSS 桌面端「AI 中心 › AI 测试与验收 › 激光雕刻机测试」手动打开空跑开关。",
    },
    moss_host_binary: {
      ok: hostBinReady,
      owner: "ai",
      detail: hostBinReady ? "已找到 moss-host 可执行文件" : "缺少 target/release/moss-host（或 debug）",
      how_to_fix: "由开发者或 AI 执行 cargo build -p moss-host --release。",
    },
    voice_helper_binary: {
      ok: helperBinReady,
      owner: "ai",
      detail: helperBinReady ? "已找到 moss-voice-local 辅助程序" : "未找到 moss-voice-local 可执行文件",
      how_to_fix: "由开发者或 AI 构建或安装 moss-voice-local。",
    },
    local_asr_models: {
      ok: installedLocalAsr.length > 0,
      owner: "user",
      detail: installedLocalAsr.length > 0 ? `已安装 ${installedLocalAsr.join(", ")}` : "运行目录未安装本地 ASR 模型",
      how_to_fix: "请用户在 MOSS 语音中心下载本地识别模型。",
    },
    asr_corpus: {
      ok: asrCorpusCount > 0,
      owner: "user",
      detail: asrCorpusCount > 0 ? `已找到 ${asrCorpusCount} 条真值标注语料` : "未找到 .label.json 真值标注语料",
      how_to_fix: "请用户在 MOSS 语音中心开启「完整过程记录与原始录音」并标注真值。",
    },
    xiaozhi_online: {
      ok: Array.isArray(xiaozhiDevices) && xiaozhiDevices.length > 0,
      owner: "user",
      detail: Array.isArray(xiaozhiDevices)
        ? (xiaozhiDevices.length > 0 ? `检测到 ${xiaozhiDevices.length} 台在线小智设备` : "当前无在线小智设备")
        : "未连调试入口或语音服务未启，无法查询在线小智",
      how_to_fix: "请用户将小智通电联网并连入 MOSS。",
    },
    human_recordings: {
      ok: usableHumanRecordings > 0,
      owner: "user",
      detail: usableHumanRecordings > 0 ? `已找到 ${usableHumanRecordings} 条用户真人录音` : "未找到用户真人录音（整链会自动改用合成音并标注；真小智 E2E 必须有真人录音）",
      how_to_fix: "请用户在 MOSS「AI 中心 › 录制测试语料」录制真人录音。",
    },
    audio_player: {
      ok: Boolean(playerInfo),
      owner: "user",
      detail: playerInfo ? `本机外放播放器可用（${playerInfo.cmd}）` : "未检测到本机音频外放播放器",
      how_to_fix: "确认本机音频外放命令可用（macOS afplay / Windows PowerShell / Linux paplay）。",
    },
    regression_cases: {
      ok: regressionCount > 0,
      owner: "user",
      detail: regressionCount > 0 ? `已找到 ${regressionCount} 条问题回归用例` : "未找到问题回归用例",
      how_to_fix: "请用户在语音中心「对话记录与排障」对异常轮次点击「这轮有问题」保存用例。",
    },
    process_trace_logs: {
      ok: traceDaysCount > 0,
      owner: "user",
      detail: traceDaysCount > 0 ? `已找到 ${traceDaysCount} 天过程记录目录` : "未找到过程记录日志目录",
      how_to_fix: "请用户在 MOSS 语音中心开启「完整过程记录」。",
    },
    frontend_deps: {
      ok: playwrightReady,
      owner: "ai",
      detail: playwrightReady ? "frontend/node_modules/playwright 已就绪" : "缺少 frontend/node_modules/playwright",
      how_to_fix: "由开发者或 AI 在 frontend/ 执行 npm ci。",
    },
    playwright_browser: {
      ok: playwrightReady,
      owner: "ai",
      detail: playwrightReady ? "Playwright 依赖已安装（实际浏览器通道由脚本探测）" : "未安装 Playwright",
      how_to_fix: "确认本机 Chrome/Edge 或执行 npx playwright install chromium。",
    },
    user_confirm: {
      ok: true,
      owner: "user",
      detail: "需在运行前征得用户同意",
      how_to_fix: "真机或付费测试须先向用户说明范围/费用并获同意。",
    },
    camera_connected: {
      ok: false,
      owner: "not_implemented",
      detail: "后端调试接口尚未实现",
      how_to_fix: "等待后端实现摄像头自主测试接口。",
    },
    speaker_enrollment: {
      ok: false,
      owner: "not_implemented",
      detail: "后端调试接口尚未实现",
      how_to_fix: "等待后端实现声纹自主测试接口。",
    },
  };

  const readiness = (reg.tests || []).map((t) => {
    if (t.status === "planned") {
      return {
        id: t.id,
        title: t.title,
        status: "planned",
        ready: false,
        missing: [{ key: "backend_endpoint", owner: "not_implemented", detail: "还没做，没测（后端调试接口待实现）", how_to_fix: "等待后端实现。" }],
      };
    }
    const missing = [];
    for (const reqKey of t.requires || []) {
      if (reqKey === "user_confirm") continue;
      const c = checks[reqKey];
      if (!c || !c.ok) {
        missing.push({
          key: reqKey,
          owner: c?.owner || "user",
          detail: c?.detail || `缺少前提 ${reqKey}`,
          how_to_fix: c?.how_to_fix || "请检查环境配置。",
        });
      }
    }
    return {
      id: t.id,
      title: t.title,
      status: missing.length === 0 ? "ready" : "blocked",
      ready: missing.length === 0,
      needs_cost_consent: t.may_bill !== "no",
      real_device: Boolean(t.real_device),
      quota_exempt: Boolean(t.quota_exempt),
      missing,
    };
  });

  return {
    schema_version: 1,
    manifest_connected: manifestState.connected,
    manifest_reason: manifestState.reason,
    quota: manifestState.manifest?.quota ?? null,
    busy: manifestState.manifest?.busy ?? null,
    slots: manifestState.manifest?.slots ?? [],
    checks,
    tests: readiness,
    verify_pointer: reg.verify_pointer,
  };
}

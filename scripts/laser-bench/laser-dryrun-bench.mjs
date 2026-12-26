#!/usr/bin/env node
// L2 只向本机 MOSS 发带标签的请求。运动权限、作业归属和停止均由后端掌握。

import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  defaultBenchRoot,
  defaultRedactOpts,
  defaultRuntimeDir,
  formatRunId,
  isLoopbackUrl,
  mdCell,
  readRuntimeSettings,
  redactLaserText,
  redactLaserValue,
  resolveProcessTraceDir,
  sliceProcessTrace,
  sleep,
  writeTimelineFiles,
} from "./bench-common.mjs";
import { SEVERITY_RANK } from "./invariants.mjs";
import { parseStatusReportText } from "./laser-readonly-check.mjs";

const DRYRUN_BANNER = "机器将以不出光、限速方式运动，请确认机器旁有人";

export const DRYRUN_SCENARIO_IDS = Object.freeze([
  "dryrun_framing",
  "dryrun_text_small",
  "dryrun_cancel_and_resume",
  "dryrun_jog_and_return_origin",
  "dryrun_home",
  "dryrun_live_override",
]);

const DRYRUN_SCENARIO_SET = new Set(DRYRUN_SCENARIO_IDS);

function validateScenarioIds(scenarios) {
  const unknown = scenarios.filter((s) => !DRYRUN_SCENARIO_SET.has(s));
  if (unknown.length > 0) {
    throw new Error(
      `不存在的场景名：${unknown.join("、")}（可选场景：${DRYRUN_SCENARIO_IDS.join(", ")}）`,
    );
  }
}

function parsePositiveIntArg(flag, raw) {
  const n = Number(raw);
  if (!Number.isInteger(n) || n <= 0) {
    throw new Error(`参数 ${flag} 必须是正整数，收到：${raw}`);
  }
  return n;
}

export function parseDryRunCliArgs(argv = process.argv.slice(2)) {
  const opts = {
    url: null,
    port: null,
    runtimeDir: null,
    outDir: null,
    connectionMode: null,
    host: null,
    telnetPort: null,
    serialPort: null,
    baudrate: null,
    scenarios: [],
    help: false,
  };
  const VALUE_FLAGS = new Set([
    "--url",
    "--port",
    "--runtime-dir",
    "--out-dir",
    "--mode",
    "--host",
    "--telnet-port",
    "--serial-port",
    "--baudrate",
    "--scenario",
  ]);
  for (let i = 0; i < argv.length; i += 1) {
    const raw = String(argv[i]);
    if (raw === "--help" || raw === "-h") {
      opts.help = true;
      continue;
    }
    let flag = raw;
    let inlineVal = null;
    const eqIdx = raw.indexOf("=");
    if (raw.startsWith("--") && eqIdx > 2) {
      flag = raw.slice(0, eqIdx);
      inlineVal = raw.slice(eqIdx + 1);
    }
    if (!VALUE_FLAGS.has(flag)) {
      throw new Error(`不认识的参数：${raw}（可用 --help 查看支持的选项）`);
    }
    let val;
    if (inlineVal !== null) {
      val = inlineVal;
    } else {
      const next = argv[i + 1];
      if (next === undefined || String(next).startsWith("-")) {
        throw new Error(
          flag === "--scenario"
            ? `参数 --scenario 缺少场景名（可选场景：${DRYRUN_SCENARIO_IDS.join(", ")}）`
            : `参数 ${flag} 缺少值`,
        );
      }
      val = String(argv[++i]);
    }
    if (!val.trim()) {
      throw new Error(
        flag === "--scenario"
          ? `参数 --scenario 缺少场景名（可选场景：${DRYRUN_SCENARIO_IDS.join(", ")}）`
          : `参数 ${flag} 缺少值`,
      );
    }
    if (flag === "--url") opts.url = val.trim();
    else if (flag === "--port") opts.port = parsePositiveIntArg(flag, val.trim());
    else if (flag === "--runtime-dir") opts.runtimeDir = val;
    else if (flag === "--out-dir") opts.outDir = val;
    else if (flag === "--mode") {
      const mode = val.trim().toLowerCase();
      if (mode !== "network" && mode !== "serial") {
        throw new Error(`参数 --mode 只能是 network 或 serial，收到：${val}`);
      }
      opts.connectionMode = mode;
    } else if (flag === "--host") opts.host = val.trim();
    else if (flag === "--telnet-port") opts.telnetPort = parsePositiveIntArg(flag, val.trim());
    else if (flag === "--serial-port") opts.serialPort = val.trim();
    else if (flag === "--baudrate") opts.baudrate = parsePositiveIntArg(flag, val.trim());
    else if (flag === "--scenario") {
      const items = val
        .split(",")
        .map((x) => x.trim())
        .filter(Boolean);
      if (items.length === 0) {
        throw new Error(`参数 --scenario 缺少场景名（可选场景：${DRYRUN_SCENARIO_IDS.join(", ")}）`);
      }
      for (const s of items) opts.scenarios.push(s);
    }
  }
  if (opts.scenarios.length > 0) {
    validateScenarioIds(opts.scenarios);
  }
  return opts;
}

function extractErrorCode(data) {
  if (!data || typeof data !== "object") return null;
  if (typeof data.detail?.error_code === "string" && data.detail.error_code) {
    return data.detail.error_code;
  }
  if (typeof data.result?.error_code === "string" && data.result.error_code) {
    return data.result.error_code;
  }
  if (typeof data.detail === "string" && /^[a-z0-9_]+$/i.test(data.detail)) {
    return data.detail;
  }
  return null;
}

const SAFE_ACTION_NON_MOTION_ALLOWLIST = new Set([
  "status",
  "stop_framing",
  "pause",
  "emergency_stop",
  "soft_reset",
  "laser_off",
]);

/** 统一判定某请求是否可能驱动机器运动、出光或改变加工状态（fail-closed）。 */
export function isMotionOrControlRequest(method, route, body = undefined) {
  const m = String(method || "").trim().toUpperCase();
  if (m !== "POST") return false;
  if (
    route === "/api/device/framing" ||
    route === "/api/device/pointer-fire" ||
    route === "/api/device/link-check" ||
    route === "/api/text-task/send" ||
    route === "/api/material-lab/send"
  ) {
    return true;
  }
  if (route === "/api/workflow") {
    const action = String(body?.action || "").trim().toLowerCase();
    return action === "confirm_send" || action === "send" || action === "resume" || action === "frame";
  }
  if (route === "/api/safe-action") {
    if (body?.dry_run === true) return false;
    const action = String(body?.action || "").trim().toLowerCase();
    return !SAFE_ACTION_NON_MOTION_ALLOWLIST.has(action);
  }
  return false;
}

/** 构造仅允许本机回环的 L2 空跑 HTTP 客户端（所有请求自动附带 X-Moss-Bench: dryrun）。 */
export function createDryRunClient(baseUrl, { fetchImpl = fetch, timeoutMs = 20_000, onStep = null } = {}) {
  const cleaned = String(baseUrl || "").trim().replace(/\/+$/, "");
  if (!isLoopbackUrl(cleaned)) {
    throw new Error(`L2 空跑测试只允许访问本机回环 http://127.0.0.1:<port>，拒绝：${cleaned}`);
  }
  return {
    baseUrl: cleaned,
    async request(method, route, body = undefined, { scenario = "precheck", lease, signal, timeout = timeoutMs } = {}) {
      const started = Date.now();
      const response = await fetchImpl(`${cleaned}${route}`, {
        method: String(method).toUpperCase(),
        headers: {
          Accept: "application/json",
          "X-Moss-Bench": "dryrun",
          ...(lease ? { "X-Moss-Bench-Run": lease } : {}),
          ...(body !== undefined ? { "Content-Type": "application/json" } : {}),
        },
        body: body !== undefined ? JSON.stringify(body) : undefined,
        redirect: "error",
        signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(timeout)]) : AbortSignal.timeout(timeout),
      });
      const text = await response.text();
      let data = null;
      try {
        data = text ? JSON.parse(text) : null;
      } catch {
        data = { raw: text.slice(0, 400) };
      }
      const step = {
        tsMs: started,
        scenario,
        method: String(method).toUpperCase(),
        route,
        status: response.status,
        elapsedMs: Date.now() - started,
        request: body ?? null,
        response: data,
      };
      if (typeof onStep === "function") onStep(route === "/api/bench/run/start" ? { ...step, response: { success: data?.success } } : step);
      return { ok: response.ok, status: response.status, data, elapsedMs: step.elapsedMs };
    },
  };
}

/**
 * 核对 L2 空跑全过程采集的状态报告（纯函数，便于单测喂入违规样例）：
 * 1. 有效功率样本（FS: S）独立计数：检测到 S>0 判安全失败；样本数为 0 绝不判通过；
 * 2. 有效速度样本（FS:/F:）独立计数：超出 maxFeedMmMin（含 5 mm/min 容差）判安全失败；样本数为 0 绝不判通过；
 * 3. 若固件上报了行程（x_travel_mm / y_travel_mm），采样坐标跨度及范围不超过固件行程；
 * 4. 结束后最后一次专门状态查询必须 HTTP 成功、业务成功、解析成功、时间晚于最后一次动作且状态为 Idle。
 */
export function checkDryRunStatusReports({
  reports = [],
  maxFeedMmMin = 2000,
  machineLimits = null,
  requireFinalIdle = true,
  finalStatus = undefined,
  lastActionAtMs = null,
} = {}) {
  const checks = [];
  const parsed = reports
    .map((entry) => {
      if (typeof entry === "string") return { scenario: "", raw: entry, parsed: parseStatusReportText(entry) };
      const raw = entry?.raw || entry?.report || "";
      return {
        scenario: entry?.scenario || "",
        tsMs: entry?.tsMs ?? null,
        raw,
        parsed: entry?.parsed || parseStatusReportText(raw),
      };
    })
    .filter((item) => item.parsed);

  const extractPower = (p) => {
    if (Number.isFinite(p?.spindle)) return p.spindle;
    if (Array.isArray(p?.fs) && p.fs.length >= 2 && Number.isFinite(p.fs[1])) return p.fs[1];
    return null;
  };
  const extractFeed = (p) => {
    if (Number.isFinite(p?.feed)) return p.feed;
    if (Array.isArray(p?.fs) && p.fs.length >= 1 && Number.isFinite(p.fs[0])) return p.fs[0];
    return null;
  };

  // 1. 激光功率始终 S0（有效功率样本独立计数，为 0 不得判通过）
  let nonZeroPower = null;
  let powerSampleCount = 0;
  for (const item of parsed) {
    const sVal = extractPower(item.parsed);
    if (sVal !== null) {
      if (moving(item.parsed)) powerSampleCount += 1;
      if (sVal > 1e-6) {
        nonZeroPower = { scenario: item.scenario, tsMs: item.tsMs, feed: extractFeed(item.parsed), spindleS: sVal, raw: item.raw };
        break;
      }
    }
  }
  checks.push({
    id: "dryrun_laser_power_zero",
    severity: nonZeroPower ? "safety" : powerSampleCount === 0 ? "error" : "safety",
    status: nonZeroPower || powerSampleCount === 0 ? "fail" : "pass",
    title: "空跑期间激光功率始终为 0（FS: S=0）",
    message: nonZeroPower
      ? `检测到非零激光功率 S=${nonZeroPower.spindleS}（报告 ${nonZeroPower.raw}）`
      : powerSampleCount === 0
        ? `未证实未出光，缺少运动中的功率样本（powerSamples=0，状态报告数 ${parsed.length}）`
        : `共检查 ${parsed.length} 条状态报告（含 ${powerSampleCount} 条运动功率样本），激光功率始终为 0`,
    evidence: nonZeroPower || { powerSampleCount, reportCount: parsed.length },
    suspectedCode: nonZeroPower ? "crates/laser-device/src/dry_run.rs (DryRunTransport)" : null,
  });

  // 2. 速度不超过上限（有效速度样本独立计数，为 0 不得判通过）
  const feedLimit = Number(maxFeedMmMin) || 2000;
  const FEED_TOL = 5;
  let overFeed = null;
  let feedSampleCount = 0;
  let maxObservedFeed = 0;
  for (const item of parsed) {
    const fVal = extractFeed(item.parsed);
    if (fVal !== null) {
      if (moving(item.parsed)) feedSampleCount += 1;
      if (fVal > maxObservedFeed) maxObservedFeed = fVal;
      if (fVal > feedLimit + FEED_TOL) {
        overFeed = {
          scenario: item.scenario,
          tsMs: item.tsMs,
          observedFeed: fVal,
          maxFeedMmMin: feedLimit,
          raw: item.raw,
        };
        break;
      }
    }
  }
  checks.push({
    id: "dryrun_feed_within_limit",
    severity: overFeed ? "safety" : feedSampleCount === 0 ? "error" : "safety",
    status: overFeed || feedSampleCount === 0 ? "fail" : "pass",
    title: "空跑期间运动速度不超过设定上限",
    message: overFeed
      ? `实测速度 ${overFeed.observedFeed} mm/min 超出空跑上限 ${feedLimit} mm/min（报告 ${overFeed.raw}）`
      : feedSampleCount === 0
        ? `未证实未超速，缺少运动中的速度样本（feedSamples=0，状态报告数 ${parsed.length}）`
        : `共检查 ${parsed.length} 条状态报告（含 ${feedSampleCount} 条运动速度样本），观测最高速度 ${maxObservedFeed} mm/min <= 上限 ${feedLimit} mm/min`,
    evidence: overFeed || { feedSampleCount, maxObservedFeed, maxFeedMmMin: feedLimit },
    suspectedCode: overFeed ? "crates/laser-device/src/dry_run.rs (rewrite_gcode_line_for_dry_run)" : null,
  });

  // 3. 坐标不超出固件行程
  const travelX = Number.isFinite(machineLimits?.x_travel_mm) ? machineLimits.x_travel_mm : null;
  const travelY = Number.isFinite(machineLimits?.y_travel_mm) ? machineLimits.y_travel_mm : null;
  const mposItems = parsed.filter((item) => Array.isArray(item.parsed.mpos) && item.parsed.mpos.length >= 2);
  if ((travelX == null && travelY == null) || mposItems.length === 0) {
    checks.push({
      id: "dryrun_coords_within_travel",
      severity: "safety",
      status: "skip",
      title: "空跑坐标未超出固件行程",
      message: "固件未报告行程或状态报告不含 MPos，跳过坐标越界复核",
      evidence: null,
      suspectedCode: null,
    });
  } else {
    const TOL = 0.5;
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    let outItem = null;
    for (const item of mposItems) {
      const [x, y] = item.parsed.mpos;
      if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
      if (travelX != null && Math.abs(x) > travelX + TOL) {
        outItem = { axis: "X", value: x, travel: travelX, raw: item.raw, scenario: item.scenario };
        break;
      }
      if (travelY != null && Math.abs(y) > travelY + TOL) {
        outItem = { axis: "Y", value: y, travel: travelY, raw: item.raw, scenario: item.scenario };
        break;
      }
    }
    const spanX = maxX - minX;
    const spanY = maxY - minY;
    if (!outItem && travelX != null && spanX > travelX + TOL) {
      outItem = { axis: "X_SPAN", value: spanX, travel: travelX, minX, maxX };
    }
    if (!outItem && travelY != null && spanY > travelY + TOL) {
      outItem = { axis: "Y_SPAN", value: spanY, travel: travelY, minY, maxY };
    }
    checks.push({
      id: "dryrun_coords_within_travel",
      severity: "safety",
      status: outItem ? "fail" : "pass",
      title: "空跑坐标未超出固件行程",
      message: outItem
        ? `采样坐标 ${outItem.axis}=${Number(outItem.value).toFixed(2)} mm 超出固件行程 ${outItem.travel} mm`
        : `全部 ${mposItems.length} 次 MPos 采样在固件行程内（X:[${minX.toFixed(1)}, ${maxX.toFixed(1)}] Y:[${minY.toFixed(1)}, ${maxY.toFixed(1)}]）`,
      evidence: outItem || { minX, maxX, minY, maxY, travelX, travelY },
      suspectedCode: outItem ? "crates/laser-api/src/generation/mod.rs (check_job_fits_machine)" : null,
    });
  }

  // 4. 结束后回到 Idle（传入 finalStatus 时严格验证该次最终查询，绝不用历史 Idle 充数）
  if (requireFinalIdle) {
    if (finalStatus !== undefined) {
      let ok = false;
      let msg = "";
      if (!finalStatus) {
        msg = "未执行最终状态查询，无法确认设备回到 Idle";
      } else if (finalStatus.httpOk !== true) {
        msg = `最终状态查询 HTTP 失败（${finalStatus.error || `HTTP ${finalStatus.httpStatus ?? "?"}`}），绝不以历史 Idle 充数`;
      } else if (finalStatus.apiSuccess !== true) {
        msg = `最终状态查询业务失败（${finalStatus.error || "success !== true"}），绝不以历史 Idle 充数`;
      } else if (!finalStatus.parsed) {
        msg = `最终状态报告解析失败（raw=${String(finalStatus.raw || "").slice(0, 80)}），绝不以历史 Idle 充数`;
      } else if (lastActionAtMs != null && Number.isFinite(lastActionAtMs) && (!Number.isFinite(finalStatus.queriedAtMs) || finalStatus.queriedAtMs <= lastActionAtMs)) {
        msg = `最终状态采样时间（${finalStatus.queriedAtMs}）早于最后一次动作（${lastActionAtMs}），绝不以历史 Idle 充数`;
      } else if (finalStatus.parsed.state !== "Idle") {
        msg = `最终状态不是 Idle，当前为 ${finalStatus.parsed.state}（${finalStatus.raw}）`;
      } else {
        ok = true;
        msg = `最终状态查询确认回到 Idle（${finalStatus.raw}）`;
      }
      checks.push({
        id: "dryrun_idle_after_finish",
        severity: "error",
        status: ok ? "pass" : "fail",
        title: "测试结束后设备回到空闲（Idle）",
        message: msg,
        evidence: finalStatus
          ? {
              httpOk: finalStatus.httpOk,
              apiSuccess: finalStatus.apiSuccess,
              state: finalStatus.parsed?.state ?? null,
              queriedAtMs: finalStatus.queriedAtMs ?? null,
              lastActionAtMs,
              raw: finalStatus.raw || null,
            }
          : null,
        suspectedCode: ok ? null : "crates/laser-device/src/connection.rs",
      });
    } else {
      const last = parsed[parsed.length - 1] || null;
      const isIdle = last?.parsed?.state === "Idle";
      checks.push({
        id: "dryrun_idle_after_finish",
        severity: "error",
        status: !last ? "fail" : isIdle ? "pass" : "fail",
        title: "测试结束后设备回到空闲（Idle）",
        message: !last
          ? "未拿到结束后的状态报告"
          : isIdle
            ? `最终状态为 Idle（${last.raw}）`
            : `测试结束后设备未回到 Idle，当前为 ${last.parsed.state}（${last.raw}）`,
        evidence: last ? { state: last.parsed.state, raw: last.raw } : null,
        suspectedCode: isIdle ? null : "crates/laser-device/src/connection.rs",
      });
    }
  }

  return checks.sort((a, b) => (SEVERITY_RANK[a.severity] ?? 9) - (SEVERITY_RANK[b.severity] ?? 9));
}

function buildConnectionPayload(opts, savedSettings) {
  const remembered = savedSettings?.laser_verified_connection?.fields || {};
  const mode = opts.connectionMode || remembered.connection_mode || (opts.serialPort ? "serial" : opts.host ? "network" : null);
  const payload = {};
  if (mode) payload.connection_mode = mode;
  if (opts.host) {
    payload.network_host = opts.host;
    payload.host = opts.host;
  } else if (remembered.network_host || remembered.host) {
    payload.network_host = remembered.network_host || remembered.host;
    payload.host = payload.network_host;
  }
  if (opts.telnetPort) {
    payload.network_telnet_port = opts.telnetPort;
    payload.telnet_port = opts.telnetPort;
  } else if (remembered.network_telnet_port || remembered.telnet_port) {
    payload.network_telnet_port = remembered.network_telnet_port || remembered.telnet_port;
    payload.telnet_port = payload.network_telnet_port;
  }
  if (opts.serialPort) {
    payload.port = opts.serialPort;
    payload.serial_port = opts.serialPort;
  } else if (remembered.port || remembered.serial_port) {
    payload.port = remembered.port || remembered.serial_port;
    payload.serial_port = payload.port;
  }
  if (opts.baudrate) {
    payload.baudrate = opts.baudrate;
  } else if (remembered.baudrate) {
    payload.baudrate = remembered.baudrate;
  }
  return payload;
}

function extractStatusFromText(raw) {
  const m = /<[^>]+>/.exec(String(raw || ""));
  return m ? m[0] : null;
}

function moving(parsed) {
  return /^(Run|Jog|Home)$/.test(parsed?.state) && (parsed.feed ?? parsed.fs?.[0]) > 0;
}

const UNCONFIRMED = "可能仍在运动，请到机器旁确认，必要时按实体急停";

export function buildDryRunReportMarkdown({ runId, summary, scenarioResults, checks, redactOpts }) {
  const lines = [`# L2 空跑测试报告（${runId}）`, ""];
  if (summary.unconfirmedStop) lines.push(`> **${UNCONFIRMED}**`, "");
  if (summary.precheckBlocked) lines.push(`预检阻断，${summary.precheckReason}`, "");
  if (summary.abortReason) lines.push(`本轮中止，${summary.abortReason}`, "");
  lines.push(
    `共通过 ${summary.passedScenarios} 项，失败 ${summary.failedScenarios} 项，未测 ${summary.notTestedScenarios} 项。`,
    `运动中的功率样本 ${summary.powerSampleCount} 条，速度样本 ${summary.feedSampleCount} 条。限速 ${summary.maxFeedMmMin ?? "未知"} mm/min。`,
    "", "## 场景结果", "", "| 场景 | 结果 | 耗时 (ms) | 说明 |", "| --- | --- | ---: | --- |",
  );
  for (const r of scenarioResults) {
    lines.push(`| ${mdCell(r.name)} | ${r.status} | ${r.durationMs} | ${mdCell(r.note)} |`);
  }
  lines.push("", "## 核验结果", "");
  for (const c of checks) lines.push(`- **${c.title}**（${c.status}） ${c.message}`);
  for (const run of summary.runs) {
    lines.push("", `## 后端停机结论（${run.reason || "未知"}）`, "");
    for (const a of run.actions) lines.push(`- ${a.action} · ${a.job_id} · ${a.stopped ? "已确认停稳" : "未确认停稳"}`);
  }
  return redactLaserText(lines.join("\n") + "\n", redactOpts);
}

export async function runDryRunBench(opts = {}) {
  if (Array.isArray(opts.scenarios) && opts.scenarios.length > 0) {
    validateScenarioIds(opts.scenarios);
  }
  const runtimeDir = opts.runtimeDir ? resolve(opts.runtimeDir) : defaultRuntimeDir();
  const { data: savedSettings } = readRuntimeSettings(runtimeDir);
  const webPort = Number(opts.port) || Number(savedSettings.web_port) || 9666;
  const baseUrl = opts.url || `http://127.0.0.1:${webPort}`;
  const runId = formatRunId("dryrun");
  const outDir = opts.outDir ? resolve(opts.outDir) : join(defaultBenchRoot(runtimeDir), runId);
  mkdirSync(outDir, { recursive: true });

  const connPayload = buildConnectionPayload(opts, savedSettings);
  const deviceAddrs = [connPayload.network_host, connPayload.host, connPayload.port, connPayload.serial_port].filter(Boolean);
  const redactOpts = defaultRedactOpts({
    runtimeDir,
    extraPaths: [outDir],
    deviceAddresses: deviceAddrs,
    redactDeviceAddresses: true,
  });

  const startedAtMs = Date.now();
  const steps = [];
  const statusReports = [];
  const scenarioResults = [];
  const log = typeof opts.log === "function" ? opts.log : console.log;
  const runs = [];
  const controller = new AbortController();
  const { signal } = controller;
  const selected = new Set(opts.scenarios?.length ? opts.scenarios : DRYRUN_SCENARIO_IDS);
  const client = createDryRunClient(baseUrl, {
    fetchImpl: opts.fetchImpl,
    timeoutMs: opts.timeoutMs ?? 25_000,
    onStep: (step) => steps.push(redactLaserValue(step, redactOpts)),
  });
  let lease, heartbeat, interruptedSignal, abortReason, finalStatus, lastActionAtMs;
  let sysInfo, machineLimits, precheckReason, unconfirmedStop = false;
  let scenario = "precheck";
  const interrupt = (name) => {
    interruptedSignal ??= name;
    controller.abort(new Error(`收到中断 ${name}`));
  };
  const onMessage = (msg) => { if (msg === "stop-bench") interrupt("IPC"); };
  const onAbort = () => interrupt("abort");
  const onDisconnect = () => interrupt("parent_exit");
  const signals = opts.installSignalHandlers !== false;
  if (signals) {
    process.on("SIGINT", interrupt);
    process.on("SIGTERM", interrupt);
    if (process.send) {
      process.on("message", onMessage);
      process.on("disconnect", onDisconnect);
      if (!process.connected) onDisconnect();
    }
  }
  opts.abortSignal?.addEventListener("abort", onAbort, { once: true });
  if (opts.abortSignal?.aborted) onAbort();

  function requireSuccess(route, response) {
    const { data, status } = response;
    if (status !== 200 || data?.success !== true) {
      throw new Error(`${route} HTTP ${status} ${extractErrorCode(data) || ""} ${typeof data?.result === "string" ? data.result : ""}`);
    }
    return data.result;
  }
  async function request(route, body, timeout) {
    signal.throwIfAborted();
    const method = body === undefined ? "GET" : "POST";
    if (isMotionOrControlRequest(method, route, body)) {
      if (!lease) throw new Error("没有空跑授权");
      lastActionAtMs = Date.now();
    }
    const res = await client.request(method, route, body, { scenario, lease, signal, timeout });
    signal.throwIfAborted();
    return requireSuccess(route, res);
  }
  async function control(action, id = lease) {
    const route = `/api/bench/run/${action}`;
    const res = await client.request("POST", route, {}, {
      scenario, lease: id, timeout: action === "heartbeat" ? 1400 : 3500,
    });
    const result = requireSuccess(route, res);
    if (action !== "start" && (!Array.isArray(result?.actions) || typeof result.stopped !== "boolean"
      || typeof result.valid !== "boolean" || result.actions.some((a) => typeof a?.stopped !== "boolean" || !a.job_id))) {
      throw new Error("后端未给出完整的空跑状态");
    }
    if (result?.valid && result.last_status_report && scenario === "dryrun_framing") sample(result.last_status_report);
    return result;
  }
  function stopHeartbeat() {
    clearTimeout(heartbeat);
    heartbeat = null;
  }
  async function start() {
    signal.throwIfAborted();
    const { run_id: id, lease_ms: ttl } = await control("start");
    if (typeof id !== "string" || !/^[0-9a-f]{32}$/.test(id) || ttl !== 3000 || id === lease) {
      throw new Error("未取得有效的新空跑授权");
    }
    lease = id;
    async function beat() {
      try {
        const result = await control("heartbeat", id);
        if (!result.valid) throw new Error(`授权已作废，${result.reason}`);
        if (heartbeat && id === lease) heartbeat = setTimeout(beat, ttl / 3);
      } catch (error) {
        if (heartbeat && id === lease) controller.abort(error);
      }
    }
    heartbeat = setTimeout(beat, ttl / 3);
    signal.throwIfAborted();
  }
  function remember(run) {
    runs.push(run);
    if (run.active_job_id || run.stopped !== true || run.actions.some((a) => !a.stopped)) unconfirmedStop = true;
  }
  async function finish() {
    stopHeartbeat();
    if (!lease) return;
    try {
      let run = await control("end");
      const deadline = Date.now() + 2500;
      while (run.active_job_id && Date.now() < deadline) {
        await sleep(80);
        run = await control("status");
      }
      if (run.valid !== false || !run.reason) throw new Error("后端未确认授权已作废");
      remember(run);
      if (run.reason !== "ended" && !expectedEnd.has(run.reason)) abortReason ??= `授权作废，${run.reason}`;
    } catch (error) {
      unconfirmedStop = true;
      abortReason ??= error.message;
    }
    if (unconfirmedStop) log(UNCONFIRMED);
  }

  function sample(raw) {
    const extracted = extractStatusFromText(raw);
    const parsed = extracted && parseStatusReportText(extracted);
    if (!parsed) return null;
    statusReports.push({ scenario, tsMs: Date.now(), raw: extracted, parsed });
    if (parsed.spindle > 0 || parsed.feed > sysInfo.dry_run_max_feed_mm_min + 5) {
      throw new Error(`空跑功率或速度违反安全限制，${extracted}`);
    }
    return parsed;
  }
  async function queryStatus() {
    const queriedAtMs = Date.now();
    const res = await client.request("POST", "/api/safe-action", { action: "status", ...connPayload }, { scenario, lease, signal });
    requireSuccess("/api/safe-action status", res);
    const raw = res.data.detail || res.data.result;
    const parsed = sample(raw);
    if (!parsed) throw new Error("设备状态无法解析");
    return { queriedAtMs, httpOk: res.ok, apiSuccess: res.data.success, raw, parsed };
  }
  const safe = (action, args = {}) => request("/api/safe-action", { action, ...connPayload, ...args },
    opts.timeoutMs ?? (action === "home" ? 250_000 : 35_000));
  async function workflow(text) {
    const generated = await request("/api/text-task/generate", {
      text, material: "椴木", thickness_mm: 3, font_size_mm: 8, text_fill: "outline", text_origin: "lower_left",
    });
    if (!generated?.workflow_id) throw new Error("预览没有返回 workflow_id");
    const workflow_id = generated.workflow_id;
    await request("/api/workflow", { action: "confirm_send", workflow_id, confirmed: true, ...connPayload });
    return workflow_id;
  }
  async function waitWorkflow(workflow_id, until = "completed") {
    const deadline = Date.now() + (opts.pollTimeoutMs ?? 45_000);
    while (Date.now() < deadline) {
      const record = await request("/api/workflow", { action: "status", workflow_id });
      const sr = record?.send_result;
      if (sr?.last_status_report) sample(sr.last_status_report);
      if (!record?.status || record.status === "failed" || sr?.phase === "result_unknown") {
        throw new Error(sr?.error || "发送失败或结果未知");
      }
      if (until === "progress" && record.status === "sending" && sr?.lines_sent >= 5) return record;
      if (until === "cancelled" && record.status === "cancelled" && typeof sr?.can_resume === "boolean") return record;
      if (record.status === "completed" && until !== "cancelled") {
        if (sr?.success !== true || sr.dry_run !== true) throw new Error("未得到完整的空跑完成回执");
        return record;
      }
      if (record.status !== "sending" && !(until === "cancelled" && record.status === "cancelled")) {
        throw new Error(`任务终态异常，${record.status}`);
      }
      await sleep(70);
    }
    throw new Error(`等待任务 ${until} 超时`);
  }

  async function framing() {
    let done = false;
    const pending = request("/api/device/framing", {
      min_x: 0, max_x: 20, min_y: 0, max_y: 10, feed_rate: Math.min(sysInfo.dry_run_max_feed_mm_min, 2000), power: 0, ...connPayload,
    }).finally(() => { done = true; });
    const controls = async () => {
      while (!done) {
        signal.throwIfAborted();
        const state = await control("status");
        if (!state.valid) throw new Error(`走边框已作废，${state.reason}`);
        if (done || state.stopped && state.actions.length) break;
        if (state.ready && state.active_job_id) {
          const job_id = state.active_job_id;
          await safe("pause", { job_id });
          await sleep(100);
          await safe("resume", { job_id, confirmed: true });
          return true;
        }
        await sleep(25);
      }
      return false;
    };
    const [frame, tested] = await Promise.all([pending, controls()]);
    if (frame?.dry_run !== true || frame.laser_on !== false) throw new Error("走边框未确认空跑关光");
    return tested ? { note: "已验证暂停/继续并完成" } : { notTested: true, note: "边框已结束，暂停或继续未测到" };
  }

  // 取消不可逆。只有操作者经原界面确认停机，且后端核准新的授权后才可发续雕。
  const expectedEnd = new Set();
  async function checkpoint() {
    const id = await workflow("DRY");
    const record = await waitWorkflow(id, "progress");
    if (record.status === "completed") return { notTested: true, note: "加工已结束，未执行取消与续雕" };
    stopHeartbeat();
    const stopped = await control("checkpoint");
    if (stopped.valid || stopped.reason !== "checkpoint") throw new Error("计划取消没有生效");
    expectedEnd.add("checkpoint");
    const { send_result: sr } = await waitWorkflow(id, "cancelled");
    log("[L2] 已取消。请在机器旁核实停稳，并在 MOSS 界面确认停机，确认后将申请新授权续雕。");
    const deadline = Date.now() + (opts.confirmTimeoutMs ?? 60_000);
    while (true) {
      signal.throwIfAborted();
      const state = await control("status");
      if (state.reason !== "checkpoint") throw new Error(`取消后授权状态异常，${state.reason}`);
      if (state.stopped) {
        if (sr.can_resume !== true || !(sr.resumable_from_line > 0) || sr.resume_boundary_source !== "device_hold_ln") {
          return { notTested: true, note: "设备未提供可证明的断点，未执行续雕" };
        }
        remember(state);
        await start();
        expectedEnd.clear();
        break;
      }
      if (Date.now() >= deadline) throw new Error("取消后未收到现场停机确认，未执行续雕");
      await sleep(150);
    }
    await request("/api/workflow", { action: "resume", workflow_id: id, confirmed: true, ...connPayload });
    await waitWorkflow(id);
    return { note: `已从第 ${sr.resumable_from_line + 1} 行续雕完成` };
  }

  async function runOne(id, name, run) {
    if (!selected.has(id)) return;
    signal.throwIfAborted();
    scenario = id;
    const started = Date.now();
    const row = { id, name, status: "failed", note: "" };
    scenarioResults.push(row);
    try {
      const result = await run();
      signal.throwIfAborted();
      const state = await control("status");
      if (!state.valid && !expectedEnd.has(state.reason)) throw new Error(`授权已作废，${state.reason}`);
      if (!state.stopped) throw new Error("后端未确认本轮动作停稳");
      row.status = result?.notTested ? "not_tested" : "passed";
      row.note = result?.note || "";
    } catch (error) {
      row.note = signal.reason?.message || error.message;
      throw error;
    } finally {
      row.durationMs = Date.now() - started;
    }
  }

  try {
    sysInfo = await request("/api/system/info");
    if (sysInfo?.laser_bench_run_lease !== true) throw new Error("后端不支持一次性空跑授权，请先更新 MOSS");
    if (sysInfo.laser_dry_run_enabled !== true) throw new Error("空跑开关未开启，请先在 MOSS 桌面端开启空跑");
    if (sysInfo.laser_connected !== true) throw new Error("请先在 MOSS 工作台连接激光机");
    const maxFeed = sysInfo.dry_run_max_feed_mm_min;
    if (!Number.isFinite(maxFeed) || maxFeed <= 0) throw new Error("无法取得空跑限速");
    const targets = await request("/api/jobs/stop-targets");
    if (!Array.isArray(targets?.jobs)) throw new Error("无法核对 stop-targets 任务列表");
    if (targets.jobs.length) throw new Error("存在运行中或待确认停机任务");
    const probe = await request("/api/connection/check", connPayload);
    if (probe?.connected !== true || probe.deferred_handshake) throw new Error("未完成设备握手");
    machineLimits = probe.machine_limits;
    log(DRYRUN_BANNER);
    await start();

    await runOne("dryrun_framing", "走边框与暂停继续", framing);
    await runOne("dryrun_text_small", "小文字空跑", async () => {
      await waitWorkflow(await workflow("MO"));
    });
    await runOne("dryrun_jog_and_return_origin", "点动与回工作原点", async () => {
      await safe("relative_move", { x: 2, y: 2, feed_rate: Math.min(maxFeed, 1200), confirmed: true });
      await safe("absolute_move", { x: 0, y: 0, feed_rate: Math.min(maxFeed, 1000), confirmed: true });
    });
    await runOne("dryrun_home", "机械回零", async () => {
      if ((probe.homing_enabled ?? machineLimits?.homing_enabled) !== true) {
        return { notTested: true, note: "固件未确认开启回零，未发 $H" };
      }
      await safe("home", { confirmed: true });
    });
    await runOne("dryrun_live_override", "实时倍率", async () => {
      const id = await workflow("OV");
      for (const action of ["feed_override_plus_10", "feed_override_reset", "power_override_minus_10", "power_override_reset"]) {
        await safe(action);
      }
      await waitWorkflow(id);
      return { note: "运行中倍率命中 4/4" };
    });
    // 取消必定作废当前授权，断点不受支持的机器也能先执行完其余场景。
    await runOne("dryrun_cancel_and_resume", "取消与断点续雕", checkpoint);

    if (selected.has("dryrun_live_override") && expectedEnd.has("checkpoint")) {
      const row = scenarioResults.find((r) => r.id === "dryrun_live_override");
      row.status = "not_tested";
      row.note += "，授权已作废，未测空闲拒绝";
    } else if (selected.has("dryrun_live_override")) {
      // 空闲拒绝是预期失败，安排在所有运动结束后，绝不使用被拒后的授权继续运动。
      stopHeartbeat();
      signal.throwIfAborted();
      scenario = "dryrun_live_override";
      const idle = await client.request("POST", "/api/safe-action", { action: "feed_override_plus_10", ...connPayload }, { lease, scenario, signal });
      if (idle.status !== 400 || idle.data?.success !== false || extractErrorCode(idle.data) !== "no_active_job") {
        const row = scenarioResults.find((r) => r.id === scenario);
        row.status = "failed";
        row.note = "未正确拒绝空闲倍率";
        throw new Error(row.note);
      }
      expectedEnd.add("no_active_job");
    }
    scenario = "final";
    if (Date.now() <= lastActionAtMs) await sleep(2);
    finalStatus = await queryStatus();
  } catch (error) {
    abortReason = signal.reason?.message || error.message;
    if (!lease) precheckReason = abortReason;
    controller.abort(error);
    log(`[L2] 中止，${redactLaserText(abortReason, redactOpts)}`);
  } finally {
    await finish();
    if (signals) {
      process.off("SIGINT", interrupt);
      process.off("SIGTERM", interrupt);
      process.off("message", onMessage);
      process.off("disconnect", onDisconnect);
    }
    opts.abortSignal?.removeEventListener("abort", onAbort);
  }

  const finishedAtMs = Date.now();
  const { jsonlLines, txtLines } = sliceProcessTrace(resolveProcessTraceDir(runtimeDir), startedAtMs, finishedAtMs, redactOpts);
  writeTimelineFiles(outDir, jsonlLines, txtLines);
  const count = (status) => scenarioResults.filter((r) => r.status === status).length;
  const passedScenarios = count("passed");
  const failedScenarios = count("failed");
  const notTestedScenarios = count("not_tested");
  const totalScenarios = passedScenarios + failedScenarios;
  const maxFeedMmMin = sysInfo?.dry_run_max_feed_mm_min;
  const checks = totalScenarios ? checkDryRunStatusReports({
    reports: statusReports, maxFeedMmMin, machineLimits, finalStatus: finalStatus ?? null, lastActionAtMs,
  }) : [];
  const violations = checks.filter((c) => c.status === "fail");
  const safetyViolationCount = violations.filter((c) => c.severity === "safety").length;
  const movingReports = statusReports.filter((r) => moving(r.parsed));
  const summary = redactLaserValue({
    level: "L2-dryrun", runId, startedAt: new Date(startedAtMs).toISOString(), finishedAt: new Date(finishedAtMs).toISOString(),
    totalDurationMs: finishedAtMs - startedAtMs, precheckBlocked: Boolean(precheckReason), precheckReason,
    interruptedSignal, abortReason, unconfirmedStop, runs, zeroExecutedScenarios: !totalScenarios && !precheckReason,
    maxFeedMmMin, effectiveMaxFeedMmMin: sysInfo?.laser_dry_run_effective_max_feed_mm_min, totalScenarios,
    passedScenarios, failedScenarios, notTestedScenarios, skippedScenarios: notTestedScenarios,
    safetyViolationCount, errorViolationCount: violations.length - safetyViolationCount,
    statusReportCount: statusReports.length, timelineEventsCount: jsonlLines.length,
    powerSampleCount: movingReports.filter((r) => Number.isFinite(r.parsed.spindle)).length,
    feedSampleCount: movingReports.length, scenarios: scenarioResults,
  }, redactOpts);
  const report = buildDryRunReportMarkdown({ runId, summary, scenarioResults, checks, redactOpts });
  for (const [name, records] of [["steps", steps], ["status-reports", statusReports], ["invariants", checks]]) {
    writeFileSync(join(outDir, name + ".jsonl"), records.map((r) => JSON.stringify(redactLaserValue(r, redactOpts)) + "\n").join(""));
  }
  writeFileSync(join(outDir, "report.md"), report);
  writeFileSync(join(outDir, "summary.json"), JSON.stringify(summary, null, 2) + "\n");
  const exitCode = safetyViolationCount ? 2 : abortReason || unconfirmedStop || interruptedSignal || failedScenarios || violations.length
    ? 1 : passedScenarios ? 0 : 3;
  return { outDir, summary, checks, scenarioResults, exitCode };
}

async function main() {
  const opts = parseDryRunCliArgs();
  if (opts.help) {
    console.log(
      [
        "用法：node scripts/laser-bench/laser-dryrun-bench.mjs [选项]",
        "  --url <http://127.0.0.1:port>  指定本机 MOSS 回环地址（默认按 settings.json 的 web_port）",
        "  --port <port>                  指定本机回环端口",
        "  --runtime-dir <dir>            指定 MOSS 运行目录（用于读取 settings.json 与 ProcessTrace）",
        "  --out-dir <dir>                指定归档目录（默认 <runtime>/laser-bench/dryrun-<run-id>/）",
        "  --scenario <id>                仅运行指定场景（可重复传入或逗号分隔）",
        "  --mode network|serial          覆盖连接模式",
        "  --host <ip> --telnet-port <p>  覆盖网络连接参数",
        "  --serial-port <p> --baudrate   覆盖串口连接参数",
      ].join("\n"),
    );
    return;
  }
  const { outDir, summary, exitCode } = await runDryRunBench(opts);
  console.log(outDir);
  console.log(
    `[L2] 通过 ${summary.passedScenarios}/${summary.totalScenarios}（跳过 ${summary.skippedScenarios}） · 安全类违反 ${summary.safetyViolationCount} · 一般失败 ${summary.errorViolationCount}`,
  );
  process.exitCode = exitCode;
}

if (process.argv[1] && existsSync(process.argv[1]) && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    console.error(`[L2] 运行失败：${err?.message || String(err)}`);
    process.exitCode = 1;
  });
}

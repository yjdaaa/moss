#!/usr/bin/env node
// MOSS AI 自主测试统一命令行入口：
// - 子命令：list / describe <id> / doctor / run <id> [...] / compare <目录A> <目录B>
// - 必须点名测试（不提供“全部跑一遍”）；真机项与付费项显式隔离；并发恒为 1；
// - 统一退出码：0 通过且至少一个有效样本；1 未通过或工具出错；2 违反安全检查；
//   3 没测（没连接 / 没授权 / 配额用完 / 未实现）；4 参数写错。

import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  buildRedactOpts,
  compareArchives,
  createRunArchive,
  readGitInfo,
  readRepoVersion,
  redactAiText,
  redactAiValue,
  resolveArchiveDir,
} from "./ai-test/archive.mjs";
import {
  getForbiddenPassthroughFlags,
  getTestDef,
  loadRegistry,
  runAiChainTest,
  runAiSlotTest,
  runDoctor,
  runScriptTest,
  tryFetchManifest,
  validatePassthroughArgs,
  resolveValidatedScenarios,
} from "./ai-test/runners.mjs";
import { diagnoseSamples, summarizeSampleGroups } from "./ai-test/stats.mjs";
import { defaultRuntimeDir, registerSignalCleanup } from "./voice-bench/bench-common.mjs";

const GLOBAL_VALUE_FLAGS = new Set(["--runtime-dir", "--out-dir"]);
const GLOBAL_BOOL_FLAGS = new Set(["--json", "-h", "--help"]);

function makeArgError(message) {
  const err = new Error(message);
  err.exitCode = 4;
  return err;
}

/**
 * 纯函数参数解析器（导出供防过期单测校验 SKILL / README 里的全部示例命令）。
 */
export function parseAiTestArgs(argv) {
  const reg = loadRegistry();
  const knownIds = new Set((reg.tests || []).map((t) => t.id));
  const forbiddenFlags = getForbiddenPassthroughFlags();

  const out = {
    command: null,
    help: false,
    json: false,
    runtimeDir: null,
    outDir: null,
    targets: [],
    compareDirs: [],
    passthrough: [],
  };

  if (!Array.isArray(argv) || argv.length === 0) {
    out.help = true;
    return out;
  }

  let i = 0;
  // 允许在子命令前先出现全局参数（如 --json / --runtime-dir）
  while (i < argv.length && argv[i].startsWith("-")) {
    const raw = argv[i];
    const eqIdx = raw.indexOf("=");
    const flag = eqIdx >= 0 ? raw.slice(0, eqIdx) : raw;
    if (flag === "-h" || flag === "--help") {
      out.help = true;
      return out;
    }
    if (flag === "--json") {
      if (eqIdx >= 0) throw makeArgError("--json 不接受等号赋值");
      out.json = true;
      i += 1;
      continue;
    }
    if (GLOBAL_VALUE_FLAGS.has(flag)) {
      const val = eqIdx >= 0 ? raw.slice(eqIdx + 1) : argv[++i];
      if (!val || (eqIdx < 0 && val.startsWith("--"))) throw makeArgError(`${flag} 缺少路径参数`);
      if (flag === "--runtime-dir") out.runtimeDir = val;
      if (flag === "--out-dir") out.outDir = val;
      i += 1;
      continue;
    }
    if (forbiddenFlags.has(flag)) {
      throw makeArgError(`禁止透传选设备或选地址参数：${flag}`);
    }
    throw makeArgError(`未知全局参数：${raw}`);
  }

  const cmd = argv[i];
  if (!cmd) {
    out.help = true;
    return out;
  }
  if (!["list", "describe", "doctor", "run", "compare"].includes(cmd)) {
    throw makeArgError(`未知子命令：${cmd}（可用子命令：list / describe / doctor / run / compare）`);
  }
  out.command = cmd;
  i += 1;

  const rest = argv.slice(i);
  const positional = [];
  for (let j = 0; j < rest.length; j += 1) {
    const raw = rest[j];
    const eqIdx = raw.indexOf("=");
    const flag = eqIdx >= 0 ? raw.slice(0, eqIdx) : raw;

    if (flag === "-h" || flag === "--help") {
      out.help = true;
      return out;
    }
    if (flag === "--json") {
      if (eqIdx >= 0) throw makeArgError("--json 不接受等号赋值");
      out.json = true;
      continue;
    }
    if (GLOBAL_VALUE_FLAGS.has(flag)) {
      const val = eqIdx >= 0 ? raw.slice(eqIdx + 1) : rest[++j];
      if (!val || (eqIdx < 0 && val.startsWith("--"))) throw makeArgError(`${flag} 缺少路径参数`);
      if (flag === "--runtime-dir") out.runtimeDir = val;
      if (flag === "--out-dir") out.outDir = val;
      continue;
    }
    if (raw.startsWith("-")) {
      if (flag === "--all") {
        throw makeArgError("不支持 --all（必须点名要跑的测试项，不提供“全部跑一遍”）");
      }
      if (forbiddenFlags.has(flag)) {
        throw makeArgError(`禁止透传选设备或选地址参数：${flag}`);
      }
      if (cmd !== "run") {
        throw makeArgError(`子命令 ${cmd} 不接受参数：${raw}`);
      }
      out.passthrough.push(raw);
      // 若为非布尔参数且未使用 = 赋值，顺带消费其值避免误判为位置参数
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
      if (eqIdx < 0 && !booleanFlags.has(flag)) {
        const nextVal = rest[j + 1];
        if (nextVal !== undefined && !nextVal.startsWith("--")) {
          out.passthrough.push(nextVal);
          j += 1;
        }
      }
      continue;
    }
    positional.push(raw);
  }

  if (cmd === "list" || cmd === "doctor") {
    if (positional.length > 0) {
      throw makeArgError(`子命令 ${cmd} 不接受位置参数：${positional.join(" ")}`);
    }
  } else if (cmd === "describe") {
    if (positional.length !== 1) {
      throw makeArgError("用法：node scripts/ai-test.mjs describe <测试ID>");
    }
    if (!knownIds.has(positional[0])) {
      throw makeArgError(`未知测试项：${positional[0]}（运行 list 查看全部已登记测试项）`);
    }
    out.targets = [positional[0]];
  } else if (cmd === "compare") {
    if (positional.length !== 2) {
      throw makeArgError("用法：node scripts/ai-test.mjs compare <目录A> <目录B>");
    }
    out.compareDirs = [positional[0], positional[1]];
  } else if (cmd === "run") {
    if (positional.length === 0) {
      throw makeArgError("run 必须显式点名至少一个测试项（不提供“全部跑一遍”），示例：run ai.slot --slot voice_llm");
    }
    const deduped = [];
    for (const id of positional) {
      if (!knownIds.has(id)) {
        throw makeArgError(`未知测试项：${id}（运行 list 查看全部已登记测试项）`);
      }
      if (!deduped.includes(id)) deduped.push(id);
    }
    out.targets = deduped;

    // 提前校验每个点名测试的透传参数与场景名（单目标完整校验；多目标时禁止混用不兼容参数）
    if (out.targets.length > 1 && out.passthrough.length > 0) {
      // 只允许 --accept-cost 作为多目标共享参数
      const nonAccept = out.passthrough.filter((a) => a !== "--accept-cost");
      if (nonAccept.length > 0) {
        throw makeArgError(
          `一次运行多个测试项时不能附带单项专用参数（${nonAccept.join(" ")}），请分条运行或仅传 --accept-cost`,
        );
      }
    }
    for (const id of out.targets) {
      const def = getTestDef(id);
      if (def.status === "planned") {
        if (out.passthrough.length > 0 && out.targets.length === 1) {
          // planned 测试不接收额外参数
          const nonAccept = out.passthrough.filter((a) => a !== "--accept-cost");
          if (nonAccept.length > 0) {
            throw makeArgError(`planned 测试项 ${id} 尚未实现，不支持参数：${nonAccept.join(" ")}`);
          }
        }
        continue;
      }
      const allowedArgs = out.targets.length === 1 ? out.passthrough : [];
      const parsedFlags = validatePassthroughArgs(def, allowedArgs);
      if (def.runner?.type === "script") {
        resolveValidatedScenarios(def, parsedFlags);
      }
      if (def.runner?.kind === "ai_slot" && out.targets.length === 1) {
        const flagMap = new Map(parsedFlags.map((f) => [f.flag, f.value]));
        const slot = flagMap.get("--slot");
        const validSlots = (reg.slots || []).map((s) => s.id);
        if (!slot) throw makeArgError(`ai.slot 必须指定 --slot <槽位>（可选：${validSlots.join(", ")}）`);
        if (!validSlots.includes(slot)) throw makeArgError(`未知槽位：${slot}（有效槽位：${validSlots.join(", ")}）`);
        if (flagMap.has("--count")) {
          const c = Number(flagMap.get("--count"));
          if (!Number.isInteger(c) || c < 1 || c > 100) throw makeArgError(`--count 必须为 1~100 的整数`);
        }
      }
      if (def.runner?.kind === "ai_chain" && out.targets.length === 1) {
        const flagMap = new Map(parsedFlags.map((f) => [f.flag, f.value]));
        if (flagMap.has("--count")) {
          const c = Number(flagMap.get("--count"));
          if (!Number.isInteger(c) || c < 1 || c > 50) throw makeArgError(`--count 必须为 1~50 的整数`);
        }
        if (flagMap.has("--local-override")) {
          try {
            const p = JSON.parse(String(flagMap.get("--local-override")));
            if (!p || typeof p !== "object" || Array.isArray(p)) throw new Error("需为对象");
          } catch (e) {
            throw makeArgError(`--local-override 不是合法 JSON 对象：${e.message}`);
          }
        }
      }
    }
  }

  return out;
}

function printHelp() {
  console.log(`用法：node scripts/ai-test.mjs <子命令> [选项]

MOSS AI 自主测试统一入口（并发恒为 1，必须点名测试，不提供“全部跑一遍”）。

子命令：
  list                          列出全部开放测试项（MOSS 未开也可用；已开时自动合并运行时 manifest）
  describe <id>                 查看单个测试项的边界、前提、允许参数与文档
  doctor                        只读核查当前环境缺什么前提、由谁解决
  run <id> [...] [测试参数]     点名运行指定测试项并归档到 <runtime>/ai-test/<run-id>/
  compare <目录A> <目录B>       对比两次归档的结论、证据等级与延迟统计

全局选项：
  --json                        stdout 只输出单行 JSON，日志走 stderr
  --runtime-dir <dir>           指定 MOSS 运行目录（默认系统运行目录或 MOSS_RUNTIME_DIR）
  --out-dir <dir>               指定归档输出目录（禁止写进仓库内）
  -h, --help                    显示帮助

统一退出码：
  0  通过且至少 1 个有效样本
  1  未通过或工具出错
  2  违反安全检查
  3  没测（没连接 / 没授权 / 缺 --accept-cost / 配额用完 / 未实现）
  4  参数写错

单测 / lint / 构建请直接用：node scripts/verify.mjs --affected --fmt-write`);
}

function mergeListWithManifest(reg, manifestState) {
  const runtimeTests = new Map();
  if (manifestState.connected && Array.isArray(manifestState.manifest?.tests)) {
    for (const t of manifestState.manifest.tests) {
      if (t.id) runtimeTests.set(t.id, t);
      if (t.path) runtimeTests.set(t.path, t);
    }
  }
  const tests = (reg.tests || []).map((t) => {
    const rt = runtimeTests.get(t.id) || (t.runner?.path ? runtimeTests.get(t.runner.path) : null) || null;
    return {
      id: t.id,
      domain: t.domain,
      title: t.title,
      status: t.status,
      risk: t.risk,
      real_device: Boolean(t.real_device),
      quota_exempt: Boolean(t.quota_exempt),
      may_bill: rt?.may_bill || t.may_bill,
      reserve: rt?.reserve ?? null,
      evidence: t.evidence,
      requires: t.requires,
      docs: t.docs,
      runtime_available: t.status === "planned" ? false : (rt ? Boolean(rt.available) : null),
      unavailable_reason: t.status === "planned" ? "还没做，没测（后端调试接口待实现）" : (rt?.unavailable_reason ?? null),
      next_step: rt?.next_step ?? null,
    };
  });
  return {
    schema_version: 1,
    manifest_connected: manifestState.connected,
    manifest_reason: manifestState.reason,
    app_version: manifestState.manifest?.app_version ?? null,
    voice_service_running: manifestState.manifest?.voice_service_running ?? null,
    quota: manifestState.manifest?.quota ?? null,
    busy: manifestState.manifest?.busy ?? null,
    slots: manifestState.manifest?.slots ?? [],
    tests,
    not_open: reg.not_open,
    verify_pointer: reg.verify_pointer,
  };
}

function formatListText(payload) {
  const lines = [
    "MOSS AI 自主测试清单",
    `- 运行时调试清单：${payload.manifest_connected ? `已连接（app=${payload.app_version ?? "未知"}，24h 配额剩余 ${payload.quota?.remaining ?? "未知"}/${payload.quota?.limit ?? 100}）` : `未连接（${payload.manifest_reason}）`}`,
    "",
    "已登记测试项（必须点名运行，不提供“全部跑一遍”）：",
  ];
  for (const t of payload.tests) {
    const flags = [];
    if (t.status === "planned") flags.push("planned/未实现");
    if (t.real_device) flags.push("真机");
    if (t.quota_exempt) flags.push("不受100次配额限制");
    flags.push(`计费:${t.may_bill}`);
    flags.push(`证据:${t.evidence}`);
    if (t.runtime_available === true) flags.push("运行时可用");
    if (t.runtime_available === false && t.status !== "planned") flags.push(`运行时不可用:${t.unavailable_reason || "见doctor"}`);
    lines.push(`  - ${t.id.padEnd(22)} [${t.domain}] ${t.title} (${flags.join(" · ")})`);
  }
  if (payload.slots.length > 0) {
    lines.push("", "当前 8 个 AI 槽位状态（来自运行时 manifest）：");
    for (const s of payload.slots) {
      lines.push(
        `  - ${String(s.slot).padEnd(16)} bound=${s.bound} available=${s.available} may_bill=${s.may_bill} model=${s.provider_name || s.provider_id || "—"}/${s.model_id || "—"}`,
      );
    }
  }
  lines.push("", "明确不开放给 AI 测试的红线项：");
  for (const f of payload.not_open || []) {
    lines.push(`  - ${f.title}：${f.reason}`);
  }
  lines.push("", `单测 / lint / 构建：${payload.verify_pointer.affected_command}（收尾：${payload.verify_pointer.finish_command}）`);
  return lines.join("\n");
}

function formatDescribeText(detail) {
  const lines = [
    `测试项：${detail.id} — ${detail.title}`,
    `- 领域：${detail.domain} | 状态：${detail.status} | 风险：${detail.risk} | 证据等级：${detail.evidence}`,
    `- 真机项：${detail.real_device ? "是（必须单独点名）" : "否"} | 计费：${detail.may_bill}${detail.quota_exempt ? "（不受 24h 100 次调试配额限制，须先问用户）" : ""}`,
    `- 说明：${detail.description}`,
    `- 前提：${(detail.requires || []).join(", ") || "无"}`,
    `- 允许参数：${(detail.runner?.allowed_args || []).join(" ") || "无"}`,
    `- 关联文档：${(detail.docs || []).join(", ") || "无"}`,
  ];
  if (detail.runner?.default_scenarios) {
    lines.push(`- 默认场景：${detail.runner.default_scenarios.join(", ")}`);
  }
  if (detail.runner?.valid_scenarios) {
    lines.push(`- 有效场景：${detail.runner.valid_scenarios.join(", ")}`);
  }
  if (detail.slots) {
    lines.push(`- 有效槽位（--slot）：${detail.slots.map((s) => s.id).join(", ")}`);
  }
  if (detail.status === "planned") {
    lines.push("- 注意：后端调试接口尚未实现，运行该项会明确返回“还没做，没测”并以退出码 3 退出。");
  }
  return lines.join("\n");
}

function formatDoctorText(doc) {
  const ownerLabel = { user: "用户", ai: "AI/开发者", wait: "等待任务结束", not_implemented: "待后端实现" };
  const lines = [
    "MOSS AI 自主测试前提检查（doctor，纯只读）",
    `- 运行时调试入口：${doc.manifest_connected ? `已连接（24h 配额剩余 ${doc.quota?.remaining ?? "未知"}/${doc.quota?.limit ?? 100}）` : `未连接（${doc.manifest_reason}）`}`,
    "",
    "各项测试就绪度：",
  ];
  for (const t of doc.tests) {
    if (t.status === "planned") {
      lines.push(`  [PLANNED] ${t.id.padEnd(22)} 还没做，没测（后端接口待实现）`);
    } else if (t.ready) {
      const note = t.needs_cost_consent ? "（需 --accept-cost）" : "";
      lines.push(`  [READY]   ${t.id.padEnd(22)} ${t.title}${note}`);
    } else {
      const missStr = t.missing
        .map((m) => `缺 ${m.key}［由${ownerLabel[m.owner] || m.owner}解决：${m.how_to_fix}］`)
        .join("；");
      lines.push(`  [BLOCKED] ${t.id.padEnd(22)} ${missStr}`);
    }
  }
  lines.push("", `单测 / lint / 构建：${doc.verify_pointer.affected_command}`);
  return lines.join("\n");
}

function formatCompareText(cmp) {
  const lines = [
    `归档对比：A=${cmp.baseline.run_id} (${cmp.baseline.status}) vs B=${cmp.target.run_id} (${cmp.target.status})`,
  ];
  if (cmp.warnings.length > 0) {
    lines.push("", "⚠ 证据等级/口径警示：");
    for (const w of cmp.warnings) lines.push(`  - ${w}`);
  }
  lines.push("", "测试项结论变化：");
  for (const t of cmp.tests) {
    lines.push(
      `  - ${t.test_id}: A=${t.a_status ?? "无"}(${t.a_evidence ?? "—"}, n=${t.a_valid_samples ?? "null"}) -> B=${t.b_status ?? "无"}(${t.b_evidence ?? "—"}, n=${t.b_valid_samples ?? "null"})`,
    );
  }
  if (cmp.groups.length > 0) {
    lines.push("", "分组延迟对比（ms）：");
    for (const g of cmp.groups) {
      const medDelta = g.median_delta_ms !== null ? `${g.median_delta_ms >= 0 ? "+" : ""}${g.median_delta_ms}ms (${g.median_delta_pct ?? "?"}%)` : "null";
      const p95Delta = g.p95_delta_ms !== null ? `${g.p95_delta_ms >= 0 ? "+" : ""}${g.p95_delta_ms}ms` : "null（需两端 n≥20）";
      lines.push(
        `  - ${g.label}: n=${g.n_a ?? "null"}→${g.n_b ?? "null"} | 中位数 ${g.median_ms_a ?? "null"}→${g.median_ms_b ?? "null"} (${medDelta}) | P95 ${g.p95_ms_a ?? "null"}→${g.p95_ms_b ?? "null"} (${p95Delta})`,
      );
    }
  }
  return lines.join("\n");
}

/** 根据多个子目标的执行结果聚合总体 status 与退出码（0 / 1 / 2 / 3）。 */
export function aggregateRunVerdict(results) {
  if (!Array.isArray(results) || results.length === 0) {
    return { status: "not_tested", exit_code: 3 };
  }
  if (results.some((r) => r.exit_code === 2)) {
    return { status: "failed", exit_code: 2 };
  }
  if (results.some((r) => r.status === "error")) {
    return { status: "error", exit_code: 1 };
  }
  if (results.some((r) => r.status === "failed" || r.exit_code === 1)) {
    return { status: "failed", exit_code: 1 };
  }
  if (results.some((r) => r.exit_code === 4)) {
    return { status: "error", exit_code: 4 };
  }
  const totalValid = results.reduce((sum, r) => sum + (Number(r.valid_samples) || 0), 0);
  if (results.some((r) => r.status === "not_tested" || r.exit_code === 3) || totalValid === 0) {
    return { status: "not_tested", exit_code: 3 };
  }
  return { status: "passed", exit_code: 0 };
}

/** 主程序逻辑（导出供测试直接调用或子进程调用）。 */
export async function executeAiTest(argv, options = {}) {
  const opts = parseAiTestArgs(argv);
  if (opts.help) {
    if (!options.silent) printHelp();
    return { exitCode: 0, payload: null };
  }

  const reg = loadRegistry();
  const runtimeDir = opts.runtimeDir ? resolve(opts.runtimeDir) : defaultRuntimeDir();
  const redactOpts = buildRedactOpts({ runtimeDir });

  if (opts.command === "list") {
    const manifestState = await tryFetchManifest({ runtimeDir, timeoutMs: options.manifestTimeoutMs ?? 2_000 });
    const payload = redactAiValue(mergeListWithManifest(reg, manifestState), buildRedactOpts({
      runtimeDir,
      extraSecrets: manifestState.token ? [manifestState.token] : [],
    }));
    if (!options.silent) {
      console.log(opts.json ? JSON.stringify(payload) : formatListText(payload));
    }
    return { exitCode: 0, payload };
  }

  if (opts.command === "describe") {
    const def = getTestDef(opts.targets[0]);
    const detail = {
      ...def,
      ...(def.id === "ai.slot" ? { slots: reg.slots } : {}),
    };
    if (!options.silent) {
      console.log(opts.json ? JSON.stringify(detail) : formatDescribeText(detail));
    }
    return { exitCode: 0, payload: detail };
  }

  if (opts.command === "doctor") {
    const rawDoc = await runDoctor({ runtimeDir });
    const doc = redactAiValue(rawDoc, redactOpts);
    if (!options.silent) {
      console.log(opts.json ? JSON.stringify(doc) : formatDoctorText(doc));
    }
    return { exitCode: 0, payload: doc };
  }

  if (opts.command === "compare") {
    const cmp = redactAiValue(compareArchives(opts.compareDirs[0], opts.compareDirs[1]), redactOpts);
    if (!options.silent) {
      console.log(opts.json ? JSON.stringify(cmp) : formatCompareText(cmp));
    }
    return { exitCode: 0, payload: cmp };
  }

  // run 子命令
  const { runId, archiveDir } = resolveArchiveDir({
    outDir: opts.outDir,
    runtimeDir,
    runId: options.runId || null,
  });

  const manifestState = await tryFetchManifest({ runtimeDir, timeoutMs: options.manifestTimeoutMs ?? 4_000 });
  const runRedactOpts = buildRedactOpts({
    runtimeDir,
    archiveDir,
    extraSecrets: manifestState.token ? [manifestState.token] : [],
  });

  const startedAtMs = Date.now();
  const startedAt = new Date(startedAtMs).toISOString();
  const gitInfo = readGitInfo();
  const initialRunMeta = {
    schema_version: 1,
    run_id: runId,
    app_version: manifestState.manifest?.app_version ?? readRepoVersion(),
    git: gitInfo,
    platform: process.platform,
    arch: process.arch,
    node_version: process.version,
    argv: argv.map((a) => redactAiText(a, runRedactOpts)),
    targets: opts.targets,
    started_at: startedAt,
    finished_at: null,
    duration_ms: null,
    status: "running",
    exit_code: null,
  };

  const archive = createRunArchive({ archiveDir, runMeta: initialRunMeta, redactOpts: runRedactOpts });
  let activeChild = null;
  const allSamples = [];
  const targetResults = [];
  let finalized = false;

  const finalizeRun = (overrideStatus = null, overrideExit = null) => {
    if (finalized) return null;
    finalized = true;
    const finishedAtMs = Date.now();
    const agg = overrideStatus ? { status: overrideStatus, exit_code: overrideExit ?? 1 } : aggregateRunVerdict(targetResults);
    const notTested = targetResults
      .filter((r) => r.status === "not_tested")
      .map((r) => ({
        test_id: r.test_id,
        title: r.title,
        reason: r.reason || "未满足执行前提",
        next_step: r.next_step || "请运行 doctor 查看缺失前提。",
      }));
    const statsByGroup = summarizeSampleGroups(allSamples);
    const diagnosis = diagnoseSamples(allSamples, { concurrency: 1 });
    const allNotes = [...new Set(targetResults.flatMap((r) => r.notes || []))];

    const finalRunMeta = {
      ...initialRunMeta,
      finished_at: new Date(finishedAtMs).toISOString(),
      duration_ms: Math.max(0, finishedAtMs - startedAtMs),
      status: agg.status,
      exit_code: agg.exit_code,
    };

    const summary = {
      schema_version: 1,
      run_id: runId,
      started_at: startedAt,
      finished_at: finalRunMeta.finished_at,
      duration_ms: finalRunMeta.duration_ms,
      status: agg.status,
      exit_code: agg.exit_code,
      not_tested: notTested,
      results: targetResults.map(({ samples: _omit, ...rest }) => rest),
      stats_by_group: statsByGroup,
      diagnosis,
      notes: allNotes,
    };

    return archive.finalize({ finalRunMeta, samples: allSamples, summary });
  };

  const unregisterSignals = registerSignalCleanup(async () => {
    if (activeChild && !activeChild.killed) {
      try {
        activeChild.kill("SIGTERM");
      } catch {
        // 忽略已退出子进程
      }
    }
    finalizeRun("error", 1);
  });

  const logStderr = (msg) => {
    if (!options.silent) process.stderr.write(`${redactAiText(msg, runRedactOpts)}\n`);
  };

  try {
    // 严格串行，并发恒为 1
    for (const targetId of opts.targets) {
      const def = getTestDef(targetId);
      const targetArgs = opts.targets.length === 1 ? opts.passthrough : opts.passthrough.filter((a) => a === "--accept-cost");

      if (def.status === "planned") {
        const now = new Date().toISOString();
        targetResults.push({
          test_id: def.id,
          title: def.title,
          domain: def.domain,
          status: "not_tested",
          exit_code: 3,
          evidence: def.evidence,
          valid_samples: 0,
          passed_samples: 0,
          failed_samples: 0,
          voided_samples: 0,
          started_at: now,
          finished_at: now,
          duration_ms: null,
          child_archive_rel: null,
          reason: "还没做，没测（后端调试接口尚未实现）",
          next_step: "等待后续后端实现该调试接口后再测。",
          notes: [],
          quota_after: null,
          samples: [],
        });
        continue;
      }

      const parsedFlags = validatePassthroughArgs(def, targetArgs);
      let res;
      if (def.runner.kind === "ai_slot") {
        res = await runAiSlotTest({
          testDef: def,
          parsedFlags,
          runtimeDir,
          archive,
          manifestState,
          busyRetryDelayMs: options.busyRetryDelayMs ?? 2_000,
          timeoutMs: options.requestTimeoutMs ?? 90_000,
          logStderr,
        });
      } else if (def.runner.kind === "ai_chain") {
        res = await runAiChainTest({
          testDef: def,
          parsedFlags,
          runtimeDir,
          archive,
          manifestState,
          busyRetryDelayMs: options.busyRetryDelayMs ?? 2_000,
          timeoutMs: options.requestTimeoutMs ?? 120_000,
          logStderr,
        });
      } else {
        res = await runScriptTest({
          testDef: def,
          parsedFlags,
          runtimeDir,
          archive,
          manifestState,
          redactOpts: runRedactOpts,
          jsonMode: opts.json,
          onChild: (child) => {
            activeChild = child;
          },
        });
      }
      targetResults.push(res);
      if (Array.isArray(res.samples)) allSamples.push(...res.samples);
    }

    const written = finalizeRun();
    const payload = {
      ...written.summary,
      archive_dir: redactAiText(archiveDir, buildRedactOpts({})),
    };
    if (!options.silent) {
      if (opts.json) {
        console.log(JSON.stringify(payload));
      } else {
        console.log(written.reportMd);
        console.error(`归档目录：${archiveDir}`);
      }
    }
    return { exitCode: written.summary.exit_code, payload, archiveDir, reportMd: written.reportMd };
  } finally {
    unregisterSignals();
  }
}

async function main() {
  const argv = process.argv.slice(2);
  const jsonMode = argv.includes("--json");
  try {
    const res = await executeAiTest(argv);
    process.exitCode = res.exitCode;
  } catch (err) {
    const exitCode = Number.isInteger(err?.exitCode) ? err.exitCode : 1;
    const message = redactAiText(err?.message || String(err), buildRedactOpts({}));
    if (jsonMode) {
      console.log(JSON.stringify({ schema_version: 1, status: "error", exit_code: exitCode, error: message }));
    } else {
      console.error(`[ai-test] ${message}`);
    }
    process.exitCode = exitCode;
  }
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url))) {
  await main();
}

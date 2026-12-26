// AI 自主测试统一归档与跨次对比模块：
// - 归档位置：`<runtime>/ai-test/<run-id>/`（支持 `--out-dir`，硬拒绝写进仓库内）；
// - 文件：`run.json`、`samples.jsonl`（实时追加）、`samples.csv`（前 8 列对齐桌面 `testsCsv` 含 BOM 与公式注入防护，指标各自本名成列）、`summary.json`、`report.md`；
// - 复用 `scripts/voice-bench/bench-common.mjs` 与 `scripts/laser-bench/bench-common.mjs` 的脱敏、run-id 与表格清洗。

import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { redactLaserText, redactLaserValue } from "../laser-bench/bench-common.mjs";
import { defaultRuntimeDir, formatRunId, mdCell } from "../voice-bench/bench-common.mjs";
import { modeLabel, numOrNull, resolveStepIdentity, slotLabel } from "./stats.mjs";

const MODULE_DIR = dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = resolve(MODULE_DIR, "..", "..");

export const CSV_LEADING_HEADERS = Object.freeze([
  "时间(UTC)", "用途", "供应商", "模型", "测试方式", "供应商ID", "结果", "耗时(ms)",
]);

export const CSV_EXTRA_HEADERS = Object.freeze([
  "测试ID", "样本序号", "冷启动", "证据等级", "备用合成",
  "first_token_ms", "headers_ms", "first_reasoning_ms", "first_audio_ms", "prepare_ms",
  "HTTP状态", "错误类别", "音源", "备注",
]);

export function isPathInsideRepo(targetPath, repoRoot = REPO_ROOT) {
  const rel = relative(resolve(repoRoot), resolve(targetPath));
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel));
}

export function resolveArchiveDir({ outDir = null, runtimeDir = null, runId = null, repoRoot = REPO_ROOT } = {}) {
  const finalRunId = runId || formatRunId("ai-test");
  const rt = runtimeDir ? resolve(runtimeDir) : defaultRuntimeDir();
  const dir = outDir ? resolve(outDir) : join(rt, "ai-test", finalRunId);
  if (isPathInsideRepo(dir, repoRoot)) {
    const err = new Error("归档目录（--out-dir）不得位于仓库目录内，请改到系统临时目录或 MOSS 运行目录之外。");
    err.exitCode = 4;
    throw err;
  }
  return { runId: finalRunId, runtimeDir: rt, archiveDir: dir };
}

const PATH_FLAGS = new Set([
  "--profile", "--audio", "--svg", "--corpus", "--corpus-dir", "--recordings-dir", "--regression-dir",
]);

// 只存解析过的开关、枚举和数值。新增参数默认隐去值，不靠猜测本机目录结构。
export function buildArchiveArgs(opts, flags) {
  const argv = ["run", ...opts.targets];
  const extraPaths = [];
  if (opts.json) argv.push("--json");
  if (opts.runtimeDir) argv.push("--runtime-dir", "<path>");
  if (opts.outDir) argv.push("--out-dir", "<path>");
  for (const { flag, value } of flags) {
    argv.push(flag);
    if (value === true) continue;
    if (flag === "--profile" && ["grbl", "fluidnc"].includes(value)) {
      argv.push(value);
    } else if (PATH_FLAGS.has(flag)) {
      argv.push("<path>");
      extraPaths.push(value);
      if (flag === "--svg") extraPaths.push(dirname(resolve(value)));
    } else if ((["--slot", "--source", "--style", "--scenario"].includes(flag) && /^[\w,-]+$/.test(value))
      || (["--count", "--limit", "--jobs", "--width", "--speed", "--timeout-ms"].includes(flag) && /^\d+(?:\.\d+)?$/.test(value))) {
      argv.push(value);
    } else {
      argv.push("[REDACTED]");
    }
  }
  return { argv, extraPaths };
}

export function buildRedactOpts({ runtimeDir = "", archiveDir = "", extraPaths = [], extraSecrets = [] } = {}) {
  const paths = [homedir(), tmpdir(), REPO_ROOT];
  if (runtimeDir) paths.push(resolve(runtimeDir));
  if (archiveDir) paths.push(resolve(archiveDir));
  for (const p of extraPaths) if (p) paths.push(p, resolve(p));
  return { paths, secrets: extraSecrets.filter((s) => typeof s === "string" && s.length >= 8), redactDeviceAddresses: true };
}

export const redactAiText = (raw, redactOpts = {}) => redactLaserText(raw, redactOpts);
export const redactAiValue = (value, redactOpts = {}) => redactLaserValue(value, redactOpts);

export function toSafeRelativeArchivePath(archiveDir, childDir) {
  if (!childDir) return null;
  const rel = relative(resolve(archiveDir), resolve(childDir)).replace(/\\/g, "/");
  return !rel || rel.startsWith("..") || isAbsolute(rel) ? null : rel;
}

export function readGitInfo(repoRoot = REPO_ROOT) {
  try {
    const exec = (args) => execFileSync("git", args, { cwd: repoRoot, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: 3000 }).trim();
    return { commit: exec(["rev-parse", "--short", "HEAD"]) || null, dirty: exec(["status", "--porcelain"]).length > 0 };
  } catch {
    return { commit: null, dirty: null };
  }
}

export function readRepoVersion(repoRoot = REPO_ROOT) {
  try {
    const p = join(repoRoot, "Cargo.toml");
    if (!existsSync(p)) return null;
    return readFileSync(p, "utf8").match(/^\s*version\s*=\s*"([^"]+)"/m)?.[1] ?? null;
  } catch {
    return null;
  }
}

/** 与 `frontend/src/modelTestHistory.js::testsCsv` 完全一致的单元格转义与公式注入防护。 */
export function csvCell(value) {
  const text = value === null || value === undefined ? "" : String(value).replace(/[\r\n\t]/g, " ");
  const prefix = /^\s*[=+@\-＝＋＠－]/u.test(text) ? "'" : "";
  return '"' + prefix + text.replaceAll('"', '""') + '"';
}

const msCell = (v, voided = false) => (!voided && numOrNull(v) !== null ? Math.round(v) : "");

export function buildSamplesCsv(samples, redactOpts = {}) {
  const rows = [];
  for (const s of samples) {
    if (!s || s.status === "not_tested") continue;
    const voided = Boolean(s.voided);

    if (s.mode === "chain" && Array.isArray(s.steps)) {
      const chainNotes = [voided && "中途断开已作废", s.fallback && "主合成未通过，由备用合成顶替", s.input_source === "synthesized" && "合成声音", s.error?.message].filter(Boolean);
      rows.push([
        s.at || "", slotLabel("voice_chain"), "整链", s.input_source || "未知", modeLabel("chain"), "chain",
        s.ok && !voided ? "成功" : "失败", msCell(s.elapsed_ms, voided),
        s.test_id || "ai.chain", s.sample_index ?? "", s.cold ? "true" : "false", s.evidence || "", s.fallback ? "true" : "false",
        "", "", "", msCell(s.first_audio_ms, voided), msCell(s.prepare_ms, voided),
        "", s.category || "", s.input_source || "", chainNotes.join("; "),
      ]);
      for (const step of s.steps) {
        if (!step || step.status === "not_run") continue;
        const { isFallback, providerId, providerName, modelId } = resolveStepIdentity(step);
        const stepNotes = [voided && "中途断开已作废", isFallback && "备用合成顶替", s.input_source === "synthesized" && "合成声音"].filter(Boolean);
        rows.push([
          s.at || "", slotLabel(`voice_${step.key}`), providerName, modelId, modeLabel("chain"), providerId,
          step.status === "passed" && !voided ? "成功" : "失败", msCell(step.elapsed_ms, voided),
          s.test_id || "ai.chain", s.sample_index ?? "", s.cold ? "true" : "false",
          step.source === "local" || step.source === "local_gateway" ? "local_real" : (s.evidence || ""), isFallback ? "true" : "false",
          msCell(step.first_token_ms, voided), "", "", "", "",
          "", step.category || "", s.input_source || "", stepNotes.join("; "),
        ]);
      }
      continue;
    }

    const modeKey = s.slot === "draw_image" ? "account" : (s.mode || "single");
    const notes = [voided && "中途断开已作废", s.warning, s.error?.message, s.child_archive_rel && `归档:${s.child_archive_rel}`].filter(Boolean);
    rows.push([
      s.at || "", slotLabel(s.slot) || s.title || s.test_id || "", s.provider_name || s.provider_id || s.domain || "未知",
      s.model_id || (s.mode === "script" ? s.test_id : "未知"), modeLabel(modeKey), s.provider_id || s.domain || "未知",
      s.ok && !voided ? "成功" : "失败", msCell(s.elapsed_ms, voided),
      s.test_id || "", s.sample_index ?? "", s.cold ? "true" : "false", s.evidence || "", s.fallback ? "true" : "false",
      msCell(s.first_token_ms, voided),
      msCell(s.headers_ms ?? s.stages?.headers_ms, voided),
      msCell(s.first_reasoning_ms ?? s.stages?.first_reasoning_ms, voided),
      "", "",
      s.http_status ?? "", s.error?.category || s.category || "", s.input_source || "", notes.join("; "),
    ]);
  }

  const headerLine = [...CSV_LEADING_HEADERS, ...CSV_EXTRA_HEADERS].join(",");
  const bodyLines = rows.map((row) => row.map((v) => csvCell(typeof v === "string" ? redactAiText(v, redactOpts) : v)).join(","));
  return `\uFEFF${headerLine}\r\n${bodyLines.join("\r\n")}${bodyLines.length ? "\r\n" : ""}`;
}

export function buildReportMarkdown({ runMeta, summary, redactOpts = {} }) {
  const lines = [
    `# MOSS AI 自主测试报告（${runMeta.run_id}）`,
    "",
    `- **总体结论**：\`${summary.status}\`（退出码 \`${summary.exit_code}\`）`,
    `- **时间范围**：${runMeta.started_at} ~ ${runMeta.finished_at}（耗时 ${runMeta.duration_ms} ms）`,
    `- **版本与平台**：app=\`${runMeta.app_version ?? "未知"}\` · git=\`${runMeta.git?.commit ?? "未知"}${runMeta.git?.dirty ? " (dirty)" : ""}\` · \`${runMeta.platform}/${runMeta.arch}\``,
    `- **点名项目**：${(runMeta.targets || []).map((t) => `\`${t}\``).join("、") || "无"}`,
    "",
    "## 1. 未测项目与原因",
    "",
  ];

  const stopWarning = summary.results?.find((r) => r.test_id === "laser.dryrun" && r.reason?.includes("可能仍在运动"));
  if (stopWarning) lines.splice(2, 0, "> **可能仍在运动，请到机器旁确认，必要时按实体急停**", "");
  const notTested = Array.isArray(summary.not_tested) ? summary.not_tested : [];
  if (notTested.length === 0) {
    lines.push("本次点名项目均已执行，无未测项目。", "");
  } else {
    lines.push("| 测试项 | 状态 | 未测原因 | 下一步由谁怎么解决 |", "| --- | --- | --- | --- |");
    for (const item of notTested) {
      lines.push(`| \`${mdCell(item.test_id)}\` | \`not_tested\` | ${mdCell(item.reason, 160)} | ${mdCell(item.next_step, 160)} |`);
    }
    lines.push("");
  }

  lines.push("## 2. 执行总览与证据等级", "");
  if (!Array.isArray(summary.results) || summary.results.length === 0) {
    lines.push("本次无执行记录。", "");
  } else {
    lines.push("| 测试项 | 结论 | 证据等级 | 有效样本 | 通过 / 失败 / 作废 | 耗时(ms) | 原始归档 |", "| --- | --- | --- | --- | --- | --- | --- |");
    for (const r of summary.results) {
      const link = r.child_archive_rel ? `\`${r.child_archive_rel}\`` : "`samples.jsonl`";
      const dur = numOrNull(r.duration_ms) !== null ? String(r.duration_ms) : "null";
      const ev = r.status === "not_tested" && (r.valid_samples ?? 0) === 0 ? "—" : `\`${mdCell(r.evidence || "—")}\``;
      lines.push(`| \`${mdCell(r.test_id)}\` | \`${mdCell(r.status)}\` | ${ev} | ${r.valid_samples ?? 0} | ${r.passed_samples ?? 0} / ${r.failed_samples ?? 0} / ${r.voided_samples ?? 0} | ${dur} | ${link} |`);
    }
    lines.push("");
  }

  let sec = 3;
  const notes = Array.isArray(summary.notes) ? summary.notes : [];
  if (notes.length > 0) {
    lines.push(`## ${sec++}. 重要说明`, "");
    for (const n of notes) lines.push(`- ${n}`);
    lines.push("");
  }

  lines.push(`## ${sec++}. 延迟与成功率统计`, "");
  const groups = Array.isArray(summary.stats_by_group) ? summary.stats_by_group : [];
  if (groups.length === 0) {
    lines.push("本次无有效延迟统计样本（n = 0）。", "");
  } else {
    lines.push("| 分组 | 证据等级 | n (成功/失败/作废) | 首次冷启动 cold(ms) | 最小(ms) | 中位数(ms) | 最大(ms) | P95(ms) | 统计说明 |", "| --- | --- | --- | --- | --- | --- | --- | --- | --- |");
    for (const g of groups) {
      const c = g.cold_sample;
      const coldText = c ? (c.voided ? "作废" : c.elapsed_ms !== null ? `${Math.round(c.elapsed_ms)}${c.ok ? "" : " (失败)"}` : "null") : "—";
      const fmt = (v) => (numOrNull(v) !== null ? String(Math.round(v)) : "null");
      const note = g.all.p95_note || g.all.stats_note || (g.fallback ? "备用合成单独归组" : "—");
      lines.push(`| ${mdCell(g.label, 90)} | \`${mdCell(g.evidence || "—")}\` | ${g.n} (${g.ok_count}/${g.failed_count}/${g.voided_count}) | ${coldText} | ${fmt(g.all.min_ms)} | ${fmt(g.all.median_ms)} | ${fmt(g.all.max_ms)} | ${fmt(g.all.p95_ms)} | ${mdCell(note, 90)} |`);
    }
    lines.push("");
  }

  lines.push(`## ${sec++}. 归因诊断`, "");
  const diag = Array.isArray(summary.diagnosis) ? summary.diagnosis : [];
  if (diag.length === 0) {
    lines.push("未发现需要归因的异常或超限项。", "");
  } else {
    for (const d of diag) {
      lines.push(`- **[${d.label}]** \`${d.target}\`：${d.summary}`);
      if (Array.isArray(d.evidence) && d.evidence.length > 0) lines.push(`  - 依据：${d.evidence.join("；")}`);
      if (d.next_step) lines.push(`  - 建议：${d.next_step}`);
    }
    lines.push("");
  }

  lines.push(
    `## ${sec}. 归档文件`, "",
    "- `run.json`：运行元数据（版本、提交号、平台、脱敏参数、起止时间与状态）",
    "- `samples.jsonl`：逐条完成的原始样本明细（实时追加）",
    "- `samples.csv`：表格导出（前 8 列对齐桌面导出，含 UTF-8 BOM、公式注入防护及各独立指标列）",
    "- `summary.json`：结构化汇总、分组统计与归因",
    "- `report.md`：本报告", "",
  );
  return redactAiText(lines.join("\n"), redactOpts);
}

export function createRunArchive({ archiveDir, runMeta, redactOpts }) {
  mkdirSync(archiveDir, { recursive: true });
  const samplesPath = join(archiveDir, "samples.jsonl");
  const runJsonPath = join(archiveDir, "run.json");
  writeFileSync(samplesPath, "", "utf8");
  writeFileSync(runJsonPath, `${JSON.stringify(redactAiValue(runMeta, redactOpts), null, 2)}\n`, "utf8");
  return {
    archiveDir,
    appendSample(sample) {
      const redacted = redactAiValue(sample, redactOpts);
      appendFileSync(samplesPath, `${JSON.stringify(redacted)}\n`, "utf8");
      return redacted;
    },
    finalize({ finalRunMeta, samples, summary }) {
      const safeRunMeta = redactAiValue(finalRunMeta, redactOpts);
      const safeSummary = redactAiValue(summary, redactOpts);
      const reportMd = buildReportMarkdown({ runMeta: safeRunMeta, summary: safeSummary, redactOpts });
      writeFileSync(runJsonPath, `${JSON.stringify(safeRunMeta, null, 2)}\n`, "utf8");
      writeFileSync(join(archiveDir, "samples.csv"), buildSamplesCsv(samples, redactOpts), "utf8");
      writeFileSync(join(archiveDir, "summary.json"), `${JSON.stringify(safeSummary, null, 2)}\n`, "utf8");
      writeFileSync(join(archiveDir, "report.md"), reportMd, "utf8");
      return { runMeta: safeRunMeta, summary: safeSummary, reportMd };
    },
  };
}

function readArchiveBundle(dirPath) {
  const absDir = resolve(dirPath);
  const summaryPath = join(absDir, "summary.json");
  if (!existsSync(summaryPath)) {
    const err = new Error("目录缺少 summary.json，无法对比（请确认目录是 ai-test 归档目录）");
    err.exitCode = 4;
    throw err;
  }
  let summary;
  try {
    summary = JSON.parse(readFileSync(summaryPath, "utf8"));
  } catch (e) {
    const err = new Error(`无法解析 summary.json：${e.message}`);
    err.exitCode = 4;
    throw err;
  }
  let runMeta = null;
  const runPath = join(absDir, "run.json");
  if (existsSync(runPath)) {
    try { runMeta = JSON.parse(readFileSync(runPath, "utf8")); } catch { runMeta = null; }
  }
  return { summary, runMeta };
}

export function compareArchives(dirA, dirB) {
  const a = readArchiveBundle(dirA);
  const b = readArchiveBundle(dirB);
  const warnings = [];
  const mapBy = (list, key) => new Map((list || []).map((x) => [x[key], x]));
  const resA = mapBy(a.summary.results, "test_id");
  const resB = mapBy(b.summary.results, "test_id");
  const grpA = mapBy(a.summary.stats_by_group, "group_key");
  const grpB = mapBy(b.summary.stats_by_group, "group_key");

  const tests = [...new Set([...resA.keys(), ...resB.keys()])].map((id) => {
    const ra = resA.get(id) || null;
    const rb = resB.get(id) || null;
    const evidenceMismatch = Boolean(ra?.evidence && rb?.evidence && ra.evidence !== rb.evidence);
    if (evidenceMismatch) warnings.push(`测试项 ${id} 两次证据等级不同（A=${ra.evidence}，B=${rb.evidence}），不可直接等价替代`);
    return {
      test_id: id, a_status: ra?.status ?? null, b_status: rb?.status ?? null,
      a_evidence: ra?.evidence ?? null, b_evidence: rb?.evidence ?? null,
      evidence_mismatch: evidenceMismatch,
      a_valid_samples: ra?.valid_samples ?? null, b_valid_samples: rb?.valid_samples ?? null,
    };
  });

  const delta = (va, vb) => (numOrNull(va) !== null && numOrNull(vb) !== null ? Math.round(vb - va) : null);
  const pct = (va, vb) => (numOrNull(va) !== null && va > 0 && numOrNull(vb) !== null ? Number((((vb - va) / va) * 100).toFixed(1)) : null);

  const groups = [...new Set([...grpA.keys(), ...grpB.keys()])].map((key) => {
    const ga = grpA.get(key) || null;
    const gb = grpB.get(key) || null;
    const evidenceMismatch = Boolean(ga?.evidence && gb?.evidence && ga.evidence !== gb.evidence);
    if (evidenceMismatch) warnings.push(`分组 ${ga?.label || gb?.label || key} 证据等级不同（A=${ga.evidence}，B=${gb.evidence}）`);
    const medA = ga?.all?.median_ms ?? null;
    const medB = gb?.all?.median_ms ?? null;
    const p95A = ga?.all?.p95_ms ?? null;
    const p95B = gb?.all?.p95_ms ?? null;
    return {
      group_key: key, label: gb?.label || ga?.label || key,
      evidence_a: ga?.evidence ?? null, evidence_b: gb?.evidence ?? null, evidence_mismatch: evidenceMismatch,
      n_a: ga?.n ?? null, n_b: gb?.n ?? null,
      median_ms_a: medA, median_ms_b: medB, median_delta_ms: delta(medA, medB), median_delta_pct: pct(medA, medB),
      p95_ms_a: p95A, p95_ms_b: p95B, p95_delta_ms: delta(p95A, p95B),
      cold_ms_a: ga?.cold_sample?.elapsed_ms ?? null, cold_ms_b: gb?.cold_sample?.elapsed_ms ?? null,
      cold_delta_ms: delta(ga?.cold_sample?.elapsed_ms ?? null, gb?.cold_sample?.elapsed_ms ?? null),
    };
  });

  const metaOf = ({ summary, runMeta }) => ({
    run_id: summary.run_id ?? runMeta?.run_id ?? null,
    status: summary.status ?? null,
    git_commit: runMeta?.git?.commit ?? null,
    started_at: summary.started_at ?? null,
  });
  return { schema_version: 1, baseline: metaOf(a), target: metaOf(b), warnings, tests, groups };
}

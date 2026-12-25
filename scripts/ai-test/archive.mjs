// AI 自主测试统一归档与跨次对比模块：
// - 归档位置：`<runtime>/ai-test/<run-id>/`（支持 `--out-dir`，但硬拒绝写进仓库目录内）；
// - 文件清单：`run.json`、`samples.jsonl`（逐条实时追加）、`samples.csv`（前 8 列与桌面导出 `testsCsv` 一致含 BOM 与公式注入防护）、`summary.json`、`report.md`；
// - 复用 `scripts/voice-bench/bench-common.mjs` 与 `scripts/laser-bench/bench-common.mjs` 的脱敏、run-id 与表格清洗，不另写一份；
// - 子脚本归档路径只记录相对路径，不落本机绝对路径或密钥。

import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { redactLaserText, redactLaserValue } from "../laser-bench/bench-common.mjs";
import { defaultRuntimeDir, formatRunId, mdCell } from "../voice-bench/bench-common.mjs";
import { modeLabel, slotLabel } from "./stats.mjs";

const MODULE_DIR = dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = resolve(MODULE_DIR, "..", "..");

export const CSV_LEADING_HEADERS = Object.freeze([
  "时间(UTC)",
  "用途",
  "供应商",
  "模型",
  "测试方式",
  "供应商ID",
  "结果",
  "耗时(ms)",
]);

export const CSV_EXTRA_HEADERS = Object.freeze([
  "测试ID",
  "样本序号",
  "冷启动",
  "证据等级",
  "备用合成",
  "首字耗时(ms)",
  "HTTP状态",
  "错误类别",
  "音源",
  "备注",
]);

/** 判断某路径是否位于仓库目录内部（含仓库根本身）。 */
export function isPathInsideRepo(targetPath, repoRoot = REPO_ROOT) {
  const absTarget = resolve(targetPath);
  const absRoot = resolve(repoRoot);
  const rel = relative(absRoot, absTarget);
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel));
}

/** 解析归档输出目录；拒绝写进仓库目录。 */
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

/** 构造统一脱敏选项（复用 bench-common + laser-bench 脱敏能力，同时清理令牌、绝对路径、非回环 IP 与串口名）。 */
export function buildRedactOpts({ runtimeDir = "", archiveDir = "", extraPaths = [], extraSecrets = [] } = {}) {
  const paths = [homedir(), tmpdir(), REPO_ROOT];
  if (runtimeDir) paths.push(resolve(runtimeDir));
  if (archiveDir) paths.push(resolve(archiveDir));
  for (const p of extraPaths) {
    if (p) paths.push(resolve(p));
  }
  return {
    paths,
    secrets: extraSecrets.filter((s) => typeof s === "string" && s.length >= 8),
    redactDeviceAddresses: true,
  };
}

export function redactAiText(raw, redactOpts = {}) {
  return redactLaserText(raw, redactOpts);
}

export function redactAiValue(value, redactOpts = {}) {
  return redactLaserValue(value, redactOpts);
}

/** 将子脚本归档路径转为相对当前归档目录的 POSIX 相对路径；不在当前归档目录内时返回 basename 或 null。 */
export function toSafeRelativeArchivePath(archiveDir, childDir) {
  if (!childDir) return null;
  const rel = relative(resolve(archiveDir), resolve(childDir)).replace(/\\/g, "/");
  if (!rel || rel.startsWith("..") || isAbsolute(rel)) {
    return null;
  }
  return rel;
}

/** 读取仓库 git 提交号与脏状态（只读，失败返回 null，不猜测）。 */
export function readGitInfo(repoRoot = REPO_ROOT) {
  try {
    const commit = execFileSync("git", ["rev-parse", "--short", "HEAD"], {
      cwd: repoRoot,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
      timeout: 3000,
    }).trim();
    const porcelain = execFileSync("git", ["status", "--porcelain"], {
      cwd: repoRoot,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
      timeout: 3000,
    }).trim();
    return {
      commit: commit || null,
      dirty: porcelain.length > 0,
    };
  } catch {
    return { commit: null, dirty: null };
  }
}

/** 读取仓库 Cargo.toml 中的版本（作为 MOSS 未运行时的参考版本，不伪造运行时版本）。 */
export function readRepoVersion(repoRoot = REPO_ROOT) {
  try {
    const cargoPath = join(repoRoot, "Cargo.toml");
    if (!existsSync(cargoPath)) return null;
    const text = readFileSync(cargoPath, "utf8");
    const m = text.match(/^\s*version\s*=\s*"([^"]+)"/m);
    return m ? m[1] : null;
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

/** 将样本数组转为 CSV 行（前 8 列严格对齐桌面 `testsCsv`，含 UTF-8 BOM 与公式注入防护）。 */
export function buildSamplesCsv(samples, redactOpts = {}) {
  const rows = [];
  for (const s of samples) {
    if (!s || s.status === "not_tested") continue;

    if (s.mode === "chain" && Array.isArray(s.steps)) {
      for (const step of s.steps) {
        if (!step || step.status === "not_run") continue;
        const slot = `voice_${step.key}`;
        const isFallback = Boolean(step.key === "tts" && step.fallback);
        const providerId = isFallback
          ? "local"
          : step.source === "local"
            ? "local"
            : step.source === "colab"
              ? "Colab"
              : (step.provider_id || step.source || "");
        const providerName = isFallback
          ? "本机"
          : step.source === "local"
            ? "本机"
            : step.source === "colab"
              ? "Colab"
              : (step.provider_name || providerId);
        const model = isFallback
          ? "备用合成"
          : (step.model_id || (step.key === "vad" ? "energy" : ""));
        const ms = !s.voided && typeof step.elapsed_ms === "number" && Number.isFinite(step.elapsed_ms)
          ? Math.round(step.elapsed_ms)
          : "";
        const firstToken = !s.voided && typeof step.first_token_ms === "number" && Number.isFinite(step.first_token_ms)
          ? Math.round(step.first_token_ms)
          : "";
        const noteParts = [];
        if (s.voided) noteParts.push("中途断开已作废");
        if (isFallback && step.model_id) noteParts.push(`兜底模型:${step.model_id}`);
        if (s.input_source === "synthesized") noteParts.push("合成声音");
        rows.push([
          s.at || "",
          slotLabel(slot),
          providerName,
          model,
          modeLabel("chain"),
          providerId,
          step.status === "passed" && !s.voided ? "成功" : "失败",
          ms,
          s.test_id || "ai.chain",
          s.sample_index ?? "",
          s.cold ? "true" : "false",
          step.source === "local" ? "local_real" : (s.evidence || ""),
          isFallback ? "true" : "false",
          firstToken,
          "",
          step.category || "",
          s.input_source || "",
          noteParts.join("; "),
        ]);
      }
      continue;
    }

    const modeKey = s.slot === "draw_image" ? "account" : (s.mode || "single");
    const ms = !s.voided && typeof s.elapsed_ms === "number" && Number.isFinite(s.elapsed_ms)
      ? Math.round(s.elapsed_ms)
      : "";
    const firstMs = !s.voided
      ? (typeof s.first_token_ms === "number"
          ? Math.round(s.first_token_ms)
          : typeof s.stages?.first_reasoning_ms === "number"
            ? Math.round(s.stages.first_reasoning_ms)
            : typeof s.stages?.headers_ms === "number"
              ? Math.round(s.stages.headers_ms)
              : "")
      : "";
    const noteParts = [];
    if (s.voided) noteParts.push("中途断开已作废");
    if (s.warning) noteParts.push(s.warning);
    if (s.error?.message) noteParts.push(s.error.message);
    if (s.child_archive_rel) noteParts.push(`归档:${s.child_archive_rel}`);

    rows.push([
      s.at || "",
      slotLabel(s.slot) || s.title || s.test_id || "",
      s.provider_name || s.provider_id || s.domain || "",
      s.model_id || s.test_id || "",
      modeLabel(modeKey),
      s.provider_id || s.domain || "",
      s.ok && !s.voided ? "成功" : "失败",
      ms,
      s.test_id || "",
      s.sample_index ?? "",
      s.cold ? "true" : "false",
      s.evidence || "",
      s.fallback ? "true" : "false",
      firstMs,
      s.http_status ?? "",
      s.error?.category || s.category || "",
      s.input_source || "",
      noteParts.join("; "),
    ]);
  }

  const headerLine = [...CSV_LEADING_HEADERS, ...CSV_EXTRA_HEADERS].join(",");
  const bodyLines = rows.map((row) =>
    row.map((val) => csvCell(typeof val === "string" ? redactAiText(val, redactOpts) : val)).join(","),
  );
  return `\uFEFF${headerLine}\r\n${bodyLines.join("\r\n")}${bodyLines.length > 0 ? "\r\n" : ""}`;
}

/** 构造 Markdown 诊断报告：第一段强制先列未测项目与原因，严格呈现证据等级、样本数与归因依据。 */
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

  const notTested = Array.isArray(summary.not_tested) ? summary.not_tested : [];
  if (notTested.length === 0) {
    lines.push("本次点名项目均已执行，无未测项目。", "");
  } else {
    lines.push("| 测试项 | 状态 | 未测原因 | 下一步由谁怎么解决 |");
    lines.push("| --- | --- | --- | --- |");
    for (const item of notTested) {
      lines.push(
        `| \`${mdCell(item.test_id)}\` | \`not_tested\` | ${mdCell(item.reason, 160)} | ${mdCell(item.next_step, 160)} |`,
      );
    }
    lines.push("");
  }

  lines.push("## 2. 执行总览与证据等级", "");
  if (!Array.isArray(summary.results) || summary.results.length === 0) {
    lines.push("本次无执行记录。", "");
  } else {
    lines.push("| 测试项 | 结论 | 证据等级 | 有效样本 | 通过 / 失败 / 作废 | 耗时(ms) | 原始归档 |");
    lines.push("| --- | --- | --- | --- | --- | --- | --- |");
    for (const r of summary.results) {
      const archiveLink = r.child_archive_rel ? `\`${r.child_archive_rel}\`` : "`samples.jsonl`";
      const durCell = typeof r.duration_ms === "number" && Number.isFinite(r.duration_ms) ? String(r.duration_ms) : "null";
      const evCell = r.status === "not_tested" && (r.valid_samples ?? 0) === 0 ? "—" : `\`${mdCell(r.evidence || "—")}\``;
      lines.push(
        `| \`${mdCell(r.test_id)}\` | \`${mdCell(r.status)}\` | ${evCell} | ${r.valid_samples ?? 0} | ${r.passed_samples ?? 0} / ${r.failed_samples ?? 0} / ${r.voided_samples ?? 0} | ${durCell} | ${archiveLink} |`,
      );
    }
    lines.push("");
  }

  let sectionNum = 3;
  const notes = Array.isArray(summary.notes) ? summary.notes : [];
  if (notes.length > 0) {
    lines.push(`## ${sectionNum}. 重要说明`, "");
    sectionNum += 1;
    for (const n of notes) {
      lines.push(`- ${n}`);
    }
    lines.push("");
  }

  lines.push(`## ${sectionNum}. 延迟与成功率统计`, "");
  sectionNum += 1;
  const groups = Array.isArray(summary.stats_by_group) ? summary.stats_by_group : [];
  if (groups.length === 0) {
    lines.push("本次无有效延迟统计样本（n = 0）。", "");
  } else {
    lines.push("| 分组 | 证据等级 | n (成功/失败/作废) | 首次冷启动 cold(ms) | 最小(ms) | 中位数(ms) | 最大(ms) | P95(ms) | 统计说明 |");
    lines.push("| --- | --- | --- | --- | --- | --- | --- | --- | --- |");
    for (const g of groups) {
      const coldText = g.cold_sample
        ? (g.cold_sample.voided
            ? "作废"
            : g.cold_sample.elapsed_ms !== null
              ? `${Math.round(g.cold_sample.elapsed_ms)}${g.cold_sample.ok ? "" : " (失败)"}`
              : "null")
        : "—";
      const fmt = (v) => (typeof v === "number" && Number.isFinite(v) ? String(Math.round(v)) : "null");
      const note = g.all.p95_note || g.all.stats_note || (g.fallback ? "备用合成单独归组" : "—");
      lines.push(
        `| ${mdCell(g.label, 90)} | \`${mdCell(g.evidence || "—")}\` | ${g.n} (${g.ok_count}/${g.failed_count}/${g.voided_count}) | ${coldText} | ${fmt(g.all.min_ms)} | ${fmt(g.all.median_ms)} | ${fmt(g.all.max_ms)} | ${fmt(g.all.p95_ms)} | ${mdCell(note, 90)} |`,
      );
    }
    lines.push("");
  }

  lines.push(`## ${sectionNum}. 归因诊断`, "");
  sectionNum += 1;
  const diag = Array.isArray(summary.diagnosis) ? summary.diagnosis : [];
  if (diag.length === 0) {
    lines.push("未发现需要归因的异常或超限项。", "");
  } else {
    for (const d of diag) {
      lines.push(`- **[${d.label}]** \`${d.target}\`：${d.summary}`);
      if (Array.isArray(d.evidence) && d.evidence.length > 0) {
        lines.push(`  - 依据：${d.evidence.join("；")}`);
      }
      if (d.next_step) {
        lines.push(`  - 建议：${d.next_step}`);
      }
    }
    lines.push("");
  }

  lines.push(
    `## ${sectionNum}. 归档文件`,
    "",
    "- `run.json`：运行元数据（版本、提交号、平台、脱敏参数、起止时间与状态）",
    "- `samples.jsonl`：逐条完成的原始样本明细（实时追加）",
    "- `samples.csv`：表格导出（前 8 列与桌面导出一致，含 UTF-8 BOM 与公式注入防护）",
    "- `summary.json`：结构化汇总、分组统计与归因",
    "- `report.md`：本报告",
    "",
  );

  return redactAiText(lines.join("\n"), redactOpts);
}

/** 创建一次运行的归档写入器：提前建目录并支持逐条实时追加 `samples.jsonl`。 */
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
      const csv = buildSamplesCsv(samples, redactOpts);
      const reportMd = buildReportMarkdown({ runMeta: safeRunMeta, summary: safeSummary, redactOpts });

      writeFileSync(runJsonPath, `${JSON.stringify(safeRunMeta, null, 2)}\n`, "utf8");
      writeFileSync(join(archiveDir, "samples.csv"), csv, "utf8");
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
    const err = new Error(`目录缺少 summary.json，无法对比（请确认目录是 ai-test 归档目录）`);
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
    try {
      runMeta = JSON.parse(readFileSync(runPath, "utf8"));
    } catch {
      runMeta = null;
    }
  }
  return { summary, runMeta };
}

/** 对比两次归档（目录 A 为基线，目录 B 为对比目标），严格检查证据等级一致性，不伪造缺失数字。 */
export function compareArchives(dirA, dirB) {
  const a = readArchiveBundle(dirA);
  const b = readArchiveBundle(dirB);

  const warnings = [];
  const resMapA = new Map((a.summary.results || []).map((r) => [r.test_id, r]));
  const resMapB = new Map((b.summary.results || []).map((r) => [r.test_id, r]));
  const allTestIds = [...new Set([...resMapA.keys(), ...resMapB.keys()])];

  const testDiffs = allTestIds.map((id) => {
    const ra = resMapA.get(id) || null;
    const rb = resMapB.get(id) || null;
    const evidenceMismatch = Boolean(ra?.evidence && rb?.evidence && ra.evidence !== rb.evidence);
    if (evidenceMismatch) {
      warnings.push(`测试项 ${id} 两次证据等级不同（A=${ra.evidence}，B=${rb.evidence}），不可直接等价替代`);
    }
    return {
      test_id: id,
      a_status: ra?.status ?? null,
      b_status: rb?.status ?? null,
      a_evidence: ra?.evidence ?? null,
      b_evidence: rb?.evidence ?? null,
      evidence_mismatch: evidenceMismatch,
      a_valid_samples: ra?.valid_samples ?? null,
      b_valid_samples: rb?.valid_samples ?? null,
    };
  });

  const groupMapA = new Map((a.summary.stats_by_group || []).map((g) => [g.group_key, g]));
  const groupMapB = new Map((b.summary.stats_by_group || []).map((g) => [g.group_key, g]));
  const allGroupKeys = [...new Set([...groupMapA.keys(), ...groupMapB.keys()])];

  const delta = (va, vb) =>
    typeof va === "number" && Number.isFinite(va) && typeof vb === "number" && Number.isFinite(vb)
      ? Math.round(vb - va)
      : null;
  const pctDelta = (va, vb) =>
    typeof va === "number" && Number.isFinite(va) && va > 0 && typeof vb === "number" && Number.isFinite(vb)
      ? Number((((vb - va) / va) * 100).toFixed(1))
      : null;

  const groupDiffs = allGroupKeys.map((key) => {
    const ga = groupMapA.get(key) || null;
    const gb = groupMapB.get(key) || null;
    const evidenceMismatch = Boolean(ga?.evidence && gb?.evidence && ga.evidence !== gb.evidence);
    if (evidenceMismatch) {
      warnings.push(`分组 ${ga?.label || gb?.label || key} 证据等级不同（A=${ga.evidence}，B=${gb.evidence}）`);
    }
    const medA = ga?.all?.median_ms ?? null;
    const medB = gb?.all?.median_ms ?? null;
    const p95A = ga?.all?.p95_ms ?? null;
    const p95B = gb?.all?.p95_ms ?? null;
    return {
      group_key: key,
      label: gb?.label || ga?.label || key,
      evidence_a: ga?.evidence ?? null,
      evidence_b: gb?.evidence ?? null,
      evidence_mismatch: evidenceMismatch,
      n_a: ga?.n ?? null,
      n_b: gb?.n ?? null,
      median_ms_a: medA,
      median_ms_b: medB,
      median_delta_ms: delta(medA, medB),
      median_delta_pct: pctDelta(medA, medB),
      p95_ms_a: p95A,
      p95_ms_b: p95B,
      p95_delta_ms: delta(p95A, p95B),
      cold_ms_a: ga?.cold_sample?.elapsed_ms ?? null,
      cold_ms_b: gb?.cold_sample?.elapsed_ms ?? null,
      cold_delta_ms: delta(ga?.cold_sample?.elapsed_ms ?? null, gb?.cold_sample?.elapsed_ms ?? null),
    };
  });

  return {
    schema_version: 1,
    baseline: {
      run_id: a.summary.run_id ?? a.runMeta?.run_id ?? null,
      status: a.summary.status ?? null,
      git_commit: a.runMeta?.git?.commit ?? null,
      started_at: a.summary.started_at ?? null,
    },
    target: {
      run_id: b.summary.run_id ?? b.runMeta?.run_id ?? null,
      status: b.summary.status ?? null,
      git_commit: b.runMeta?.git?.commit ?? null,
      started_at: b.summary.started_at ?? null,
    },
    warnings,
    tests: testDiffs,
    groups: groupDiffs,
  };
}

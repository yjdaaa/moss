// GitHub Actions 失败标注：运行日志要登录才能看，标注在运行页面和公开接口里直接可见。
// 1) 作为 node:test 报告器（默认导出），只输出失败项，与 tap 报告器一起用：
//    node --test --test-reporter=tap --test-reporter-destination=stdout \
//      --test-reporter=<本文件> --test-reporter-destination=stdout <测试文件...>
// 2) 作为 Rust 测试包装器（--rust），透传输出并保持原退出码，失败时按用例写 ::error 标注，
//    重跑后才通过的用例写 ::warning 标注（不稳定测试）：
//    node scripts/github-annotations.mjs --rust [--cwd <相对目录>] [--] cargo nextest run ...
import { spawn } from "node:child_process";
import { dirname, isAbsolute, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const MAX_RUST_ANNOTATIONS = 20;
const MAX_CAPTURE_CHARS = 4 * 1024 * 1024;
const ANSI_RE = /\u001b\[[0-9;?]*[A-Za-z]/g;
// 允许重跑时每次尝试带 TRY n 前缀，结果用缩写（TMT、ABRT、SEGV…），非末次尝试的序号位置是 (───)。
const NEXTEST_TAIL = String.raw`\s+\[[^\]]+\]\s+(?:\[\s*\d+(?:\/\d+)?\]\s+)?(?:\([^)]*\)\s+)?(\S+)\s+(.+?)\s*$`;
const NEXTEST_FAIL_RE = new RegExp(String.raw`^\s*(FAIL|TIMEOUT|LEAK-FAIL|EXECFAIL|ABORT|SIG[A-Z0-9]+|TRY \d+ (?!PASS|LEAK\s|SLOW)[A-Z][A-Z0-9-]*)` + NEXTEST_TAIL);
const NEXTEST_FLAKY_RE = new RegExp(String.raw`^\s*(?:FLAKY \d+\/\d+|TRY (?:[2-9]|\d{2,}) (?:PASS|LEAK))` + NEXTEST_TAIL);
const NEXTEST_SHORT_STATUS = { TMT: "TIMEOUT", ABRT: "ABORT" };
const NEXTEST_STOP_RE = /^\s*(?:PASS|SKIP|FAIL|TIMEOUT|LEAK-FAIL|EXECFAIL|ABORT|SIG[A-Z0-9]+|SLOW|LEAK|TERMINATING|TRY \d+ [A-Z0-9-]+|FLAKY \d+\/\d+)\s+\[|^\s*DELAY \d+\/\d+ by\b|^\s*(?:Cancelling|Summary|Stress test)\b|^─{4,}\s*$/;
const PANIC_LOC_RE = /panicked at\s+([^\r\n:]+?):(\d+):\d+:/;
const RUSTC_ARROW_RE = /^\s*-->\s+([^\r\n:]+?):(\d+):\d+/m;
const DOCTEST_LOC_RE = /^([^\s]+?\.rs)\s+-\s+.*?\(line\s+(\d+)\)/;

export const FLAKY_TITLE = "不稳定测试：";
// GitHub 每步每种级别最多保留 10 条标注，每条正文约 4000 字。
const MAX_STEP_ANNOTATIONS = 10;

/** 保留输出开头 3000 字，断言信息在那里。 */
export function githubAnnotation(level, file, title, output, line = undefined) {
  const escape = (text) => text.replace(/%/g, "%25").replace(/\r/g, "%0D").replace(/\n/g, "%0A");
  const property = (text) => escape(text).replace(/:/g, "%3A").replace(/,/g, "%2C");
  const props = [];
  if (file) props.push(`file=${property(file)}`);
  if (line !== undefined && line !== null && Number.isFinite(Number(line)) && Number(line) > 0) {
    props.push(`line=${Math.trunc(Number(line))}`);
  }
  props.push(`title=${property(title)}`);
  return `::${level} ${props.join(",")}::${escape(output.trim().slice(0, 3000) || title)}`;
}

export function githubErrorAnnotation(file, title, output, line = undefined) {
  return githubAnnotation("error", file, title, output, line);
}

/** 重跑后才通过的测试，每条带首次失败的原因。超过每步上限时，其余的合并进最后一条，每行一个名称。 */
export function flakyAnnotations(items) {
  const room = items.length > MAX_STEP_ANNOTATIONS ? MAX_STEP_ANNOTATIONS - 1 : items.length;
  const lines = items.slice(0, room).map((item) =>
    githubAnnotation("warning", item.file, `${FLAKY_TITLE}${item.title}`, item.output, item.line));
  const rest = items.slice(room).map((item) => item.title);
  if (rest.length > 0) {
    let fit = 0;
    for (let size = 0; fit < rest.length && size + rest[fit].length < 2800; fit += 1) size += rest[fit].length + 1;
    const names = [...rest.slice(0, fit), ...(fit < rest.length ? [`还有 ${rest.length - fit} 个写不下，见运行日志`] : [])];
    lines.push(githubAnnotation("warning", "", `${FLAKY_TITLE}另有 ${rest.length} 个`, names.join("\n")));
  }
  return lines;
}

export function stripAnsi(text) {
  return String(text || "").replace(ANSI_RE, "");
}

function normalizeRepoFile(rawPath, cwd = "") {
  if (!rawPath) return "";
  let cleaned = String(rawPath).trim().replaceAll("\\", "/").replace(/^\.\//, "");
  if (!cleaned) return "";
  if (isAbsolute(rawPath)) {
    const rel = relative(REPO_ROOT, rawPath).replaceAll("\\", "/");
    if (!rel.startsWith("..")) return rel;
    return cleaned;
  }
  const normCwd = String(cwd || "").trim().replaceAll("\\", "/").replace(/^\.\//, "").replace(/\/+$/, "");
  if (normCwd && !cleaned.startsWith(`${normCwd}/`) && cleaned !== normCwd) {
    return `${normCwd}/${cleaned}`;
  }
  return cleaned;
}

function extractLocation(detailText, fallbackName = "", cwd = "") {
  const panicMatch = detailText.match(PANIC_LOC_RE);
  if (panicMatch) {
    return { file: normalizeRepoFile(panicMatch[1], cwd), line: Number(panicMatch[2]) };
  }
  const arrowMatch = detailText.match(RUSTC_ARROW_RE);
  if (arrowMatch) {
    return { file: normalizeRepoFile(arrowMatch[1], cwd), line: Number(arrowMatch[2]) };
  }
  const docMatch = fallbackName.match(DOCTEST_LOC_RE);
  if (docMatch) {
    return { file: normalizeRepoFile(docMatch[1], cwd), line: Number(docMatch[2]) };
  }
  return { file: "", line: undefined };
}

function cleanBlockLines(lines) {
  return lines
    .map((line) => line.replace(/^ {4}/, ""))
    .join("\n")
    .trim();
}

/** 读 nextest 输出：失败过的用例（含首次失败的输出），以及其中重跑后通过的用例名。 */
function readNextest(lines, cwd) {
  // 先抓带详情的失败段，再用 Summary 补齐无详情的超时/异常终止
  const nextestMap = new Map();
  const flaky = new Set();
  let inSummary = false;
  let active = null;
  let stream = null;
  for (const line of lines) {
    if (/^\s*Summary\s+\[/.test(line)) {
      inSummary = true;
      active = null;
      stream = null;
      continue;
    }
    const flakyMatch = line.match(NEXTEST_FLAKY_RE);
    if (flakyMatch) flaky.add(`${flakyMatch[1]} ${flakyMatch[2]}`);
    const failMatch = line.match(NEXTEST_FAIL_RE);
    if (failMatch) {
      const [, rawStatus, pkg, testName] = failMatch;
      const shortStatus = rawStatus.replace(/^TRY \d+ /, "");
      const status = NEXTEST_SHORT_STATUS[shortStatus] ?? shortStatus;
      const key = `${pkg} ${testName}`;
      // 重复运行（--stress-*）和重跑会多次报告同一用例，只留首次的断言输出。
      const repeated = nextestMap.has(key);
      if (!repeated) {
        nextestMap.set(key, { status, title: key, stdout: [], stderr: [] });
      }
      if (!inSummary) {
        active = repeated ? null : nextestMap.get(key);
        stream = null;
      }
      continue;
    }
    if (active) {
      if (/^\s*stdout\s+─+/.test(line) || /^---\s+STDOUT:/.test(line)) {
        stream = "stdout";
        continue;
      }
      if (/^\s*stderr\s+─+/.test(line) || /^---\s+STDERR:/.test(line)) {
        stream = "stderr";
        continue;
      }
      if (NEXTEST_STOP_RE.test(line)) {
        active = null;
        stream = null;
        continue;
      }
      if (stream === "stderr") active.stderr.push(line);
      else if (stream === "stdout") active.stdout.push(line);
    }
  }
  const describe = (key) => {
    const item = nextestMap.get(key) ?? { status: "", title: key, stdout: [], stderr: [] };
    const stderrText = cleanBlockLines(item.stderr);
    const stdoutText = cleanBlockLines(item.stdout);
    const body = stderrText || stdoutText || (item.status ? `${item.status}: ${item.title}` : "没有取到首次失败的输出");
    const loc = extractLocation(`${stderrText}\n${stdoutText}`, item.title, cwd);
    return { file: loc.file, line: loc.line, title: item.title, status: item.status, output: body };
  };
  return {
    flaky: [...flaky].map(describe),
    failed: [...nextestMap.keys()].filter((key) => !flaky.has(key)).map(describe),
  };
}

/** 重跑后才通过的 nextest 用例，附首次失败的状态与输出。 */
export function parseFlakyTests(rawOutput, { cwd = "" } = {}) {
  return readNextest(stripAnsi(rawOutput).split(/\r?\n/), cwd).flaky
    .map(({ status, output, ...item }) => ({ ...item, output: status && status !== "FAIL" ? `${status}\n${output}` : output }));
}

/** 解析 cargo nextest / cargo test / cargo test --doc / 编译失败输出，提取失败条目。 */
export function parseRustTestFailures(rawOutput, { cwd = "" } = {}) {
  const text = stripAnsi(rawOutput);
  const lines = text.split(/\r?\n/);

  // 1. cargo nextest 输出
  const { failed } = readNextest(lines, cwd);
  if (failed.length > 0) {
    return failed.slice(0, MAX_RUST_ANNOTATIONS).map(({ status, title, ...item }) => (
      { ...item, title: status === "FAIL" ? title : `${title} (${status})` }));
  }

  // 2. 标准 cargo test / cargo test --doc (libtest)
  const libtestDetails = new Map();
  const libtestOrder = [];
  let currentName = null;
  let currentLines = [];
  const flushLibtest = () => {
    if (!currentName) return;
    if (!libtestDetails.has(currentName)) libtestOrder.push(currentName);
    libtestDetails.set(currentName, currentLines.join("\n").trim());
    currentName = null;
    currentLines = [];
  };
  for (const line of lines) {
    const hdr = line.match(/^---- (.+?) stdout ----\s*$/);
    if (hdr) {
      flushLibtest();
      currentName = hdr[1].trim();
      continue;
    }
    if (currentName) {
      if (/^failures:\s*$/.test(line) || /^test result:\s/.test(line)) {
        flushLibtest();
      } else {
        currentLines.push(line);
      }
    }
  }
  flushLibtest();

  for (const line of lines) {
    const m = line.match(/^test\s+(.+?)\s+\.\.\.\s+FAILED\s*$/);
    if (m) {
      const name = m[1].trim();
      if (!libtestDetails.has(name)) {
        libtestDetails.set(name, "");
        libtestOrder.push(name);
      }
    }
  }
  if (libtestOrder.length > 0) {
    const prefix = cwd ? `${String(cwd).replaceAll("\\", "/").replace(/\/+$/, "")} ` : "";
    return libtestOrder.slice(0, MAX_RUST_ANNOTATIONS).map((name) => {
      const detail = libtestDetails.get(name) || "";
      const loc = extractLocation(detail, name, cwd);
      return {
        file: loc.file,
        line: loc.line,
        title: `${prefix}${name}`,
        output: detail || `${prefix}${name} FAILED`,
      };
    });
  }

  // 3. 编译期错误兜底（cargo 未进入测试阶段就失败）
  const compileErrors = [];
  for (let i = 0; i < lines.length; i += 1) {
    if (!/^error(?:\[E\d+\])?:\s+/.test(lines[i])) continue;
    if (/^error:\s+(?:could not compile|aborting due to|test failed|process didn't exit successfully)/.test(lines[i])) continue;
    const snippet = [lines[i]];
    for (let j = i + 1; j < Math.min(lines.length, i + 10); j += 1) {
      if (lines[j].trim() === "" && snippet.length >= 2) break;
      if (/^(?:error|warning)(?:\[[^\]]+\])?:/.test(lines[j])) break;
      snippet.push(lines[j]);
    }
    const block = snippet.join("\n").trim();
    const loc = extractLocation(block, "", cwd);
    compileErrors.push({
      file: loc.file,
      line: loc.line,
      title: lines[i].trim().slice(0, 140),
      output: block,
    });
    if (compileErrors.length >= 5) break;
  }
  return compileErrors;
}

/** 将 Rust 失败输出格式化为 GitHub Actions ::error 标注行数组。 */
export function formatRustTestAnnotations(rawOutput, { cwd = "", commandLabel = "cargo test", exitCode = 1 } = {}) {
  const failures = parseRustTestFailures(rawOutput, { cwd });
  if (failures.length > 0) {
    return failures.map((item) => githubErrorAnnotation(item.file, item.title, item.output, item.line));
  }
  const clean = stripAnsi(rawOutput).trim();
  const tail = clean.length > 3000 ? clean.slice(-3000) : clean;
  return [
    githubErrorAnnotation("", `${commandLabel} failed (exit ${exitCode})`, tail || `${commandLabel} exited with code ${exitCode}`),
  ];
}

export function parseRustCliArgs(argv) {
  let cwd = "";
  let i = 0;
  if (argv[i] === "--rust") i += 1;
  while (i < argv.length) {
    const arg = argv[i];
    if (arg === "--") {
      i += 1;
      break;
    }
    if (arg === "--cwd") {
      cwd = argv[i + 1] || "";
      if (!cwd) throw new Error("--cwd 需要提供目录");
      i += 2;
      continue;
    }
    if (arg.startsWith("--cwd=")) {
      cwd = arg.slice("--cwd=".length);
      if (!cwd) throw new Error("--cwd 需要提供目录");
      i += 1;
      continue;
    }
    break;
  }
  const command = argv[i];
  const args = argv.slice(i + 1);
  if (!command) throw new Error("缺少要执行的 Rust 测试命令");
  return { cwd, command, args };
}

export async function runRustWithAnnotations(argv, { annotate = true, onOutput = () => {} } = {}) {
  const { cwd, command, args } = parseRustCliArgs(argv);
  const workdir = cwd ? resolve(REPO_ROOT, cwd) : process.cwd();
  let capturedOut = "";
  let capturedErr = "";
  const appendTail = (buf, chunk) => {
    const next = buf + chunk.toString("utf8");
    return next.length > MAX_CAPTURE_CHARS ? next.slice(-MAX_CAPTURE_CHARS) : next;
  };
  const exitCode = await new Promise((resolveExit, reject) => {
    const child = spawn(command, args, {
      cwd: workdir,
      stdio: ["inherit", "pipe", "pipe"],
      env: process.env,
    });
    child.stdout.on("data", (chunk) => {
      process.stdout.write(chunk);
      capturedOut = appendTail(capturedOut, chunk);
      onOutput(chunk.toString("utf8"));
    });
    child.stderr.on("data", (chunk) => {
      process.stderr.write(chunk);
      capturedErr = appendTail(capturedErr, chunk);
      onOutput(chunk.toString("utf8"));
    });
    child.on("error", reject);
    child.on("close", (code) => {
      resolveExit(typeof code === "number" ? code : 1);
    });
  });
  if (annotate) {
    const commandLabel = [command, ...args.slice(0, 2)].join(" ");
    const combined = [capturedErr, capturedOut].filter(Boolean).join("\n");
    const lines = flakyAnnotations(parseFlakyTests(combined, { cwd }));
    if (exitCode !== 0) lines.push(...formatRustTestAnnotations(combined, { cwd, commandLabel, exitCode }));
    for (const line of lines) {
      process.stdout.write(`${line}\n`);
    }
  }
  return exitCode;
}

export default async function* reporter(source) {
  for await (const { type, data } of source) {
    const error = data?.details?.error;
    // 外层用例只因子用例失败时不重复标注
    if (type !== "test:fail" || error?.failureType === "subtestsFailed") continue;
    const cause = error?.cause;
    const file = data.file ? relative(REPO_ROOT, data.file).replaceAll("\\", "/") : "";
    yield `${githubErrorAnnotation(file, data.name, String(cause?.stack ?? cause ?? error?.message ?? ""))}\n`;
  }
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url))) {
  try {
    process.exitCode = await runRustWithAnnotations(process.argv.slice(2));
  } catch (err) {
    console.error(err?.message || err);
    process.exitCode = 2;
  }
}

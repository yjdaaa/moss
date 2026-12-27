// 文件大小基线门禁测试：真实仓库零违规，纯函数覆盖阈值、#[cfg(test)] 剔除、基线只许变小、过期清理与豁免机制。
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  BASELINE_REL_PATH,
  DOC_LIMIT_BYTES,
  DOC_RATCHET_SHRINK_BYTES,
  DOC_SPLIT_GUIDANCE,
  PROD_LIMIT,
  PROD_RECOMMENDED,
  RATCHET_SHRINK_THRESHOLD,
  TEST_LIMIT,
  buildBaseline,
  checkFileSizes,
  classifyFileKind,
  countCodeLines,
  countDocBytes,
  isTrackedDeveloperDocPath,
  isTrackedSourcePath,
  planBaselineUpdate,
  runCli,
} from "../check-file-size.mjs";

function makeLines(n, prefix = "const x = 1;") {
  return Array.from({ length: n }, (_, i) => `${prefix} // ${i + 1}`).join("\n") + "\n";
}

function makeMemoryCheck(fileMap, baseline) {
  const files = Object.keys(fileMap);
  return checkFileSizes({
    files,
    baseline,
    readFile: (relPath) => fileMap[relPath] ?? null,
  });
}

test("当前仓库通过文件大小基线检查", () => {
  const res = checkFileSizes();
  assert.deepEqual(res.violations, []);
  assert.ok(res.stats.scanned > 500, "应扫描全仓受检源码文件");
});

test("路径过滤与生产/测试分类规则准确，支持跨平台反斜杠路径", () => {
  assert.equal(isTrackedSourcePath("crates/laser-core/src/lib.rs"), true);
  assert.equal(isTrackedSourcePath("frontend\\src\\pages\\HomePage.jsx"), true);
  assert.equal(isTrackedSourcePath("scripts/check-file-size.mjs"), true);
  assert.equal(isTrackedSourcePath("apps/desktop/src-tauri/gen/schemas/a.js"), false);
  assert.equal(isTrackedSourcePath("target/debug/build/out.rs"), false);
  assert.equal(isTrackedSourcePath("apps/moss-voice-local/target/debug/x.rs"), false);
  assert.equal(isTrackedSourcePath("frontend/dist/assets/index.js"), false);
  assert.equal(isTrackedSourcePath("frontend/node_modules/react/index.js"), false);
  assert.equal(isTrackedSourcePath("docs/example.js"), false);
  assert.equal(isTrackedSourcePath("README.md"), false);

  assert.equal(classifyFileKind("crates/laser-api/src/send.rs"), "prod");
  assert.equal(classifyFileKind("frontend/src/pages/HomePage.jsx"), "prod");
  assert.equal(classifyFileKind("tests/integration.rs"), "test");
  assert.equal(classifyFileKind("crates/laser-api/src/tests/camera.rs"), "test");
  assert.equal(classifyFileKind("crates/laser-api/src/tests.rs"), "test");
  assert.equal(classifyFileKind("crates/moss-voice-providers/src/deepgram_tests.rs"), "test");
  assert.equal(classifyFileKind("crates/foo/src/bar_test.rs"), "test");
  assert.equal(classifyFileKind("scripts/tests/file-size.test.mjs"), "test");
  assert.equal(classifyFileKind("frontend/tests/app.browser.mjs"), "test");
  assert.equal(classifyFileKind("frontend/tests/boot.smoke.mjs"), "test");
});

test("新生产文件超 800 行必失败且提示建议 500 行内，新测试文件超 2000 行必失败", () => {
  const emptyBaseline = { schema_version: 1, exemptions: {}, files: {} };

  const okRes = makeMemoryCheck(
    {
      "frontend/src/features/draw/ok.js": makeLines(PROD_LIMIT),
      "frontend/tests/ok.test.mjs": makeLines(TEST_LIMIT),
    },
    emptyBaseline,
  );
  assert.deepEqual(okRes.violations, []);

  const failRes = makeMemoryCheck(
    {
      "frontend/src/features/draw/tooBig.js": makeLines(PROD_LIMIT + 1),
      "frontend/tests/tooBig.test.mjs": makeLines(TEST_LIMIT + 1),
    },
    emptyBaseline,
  );
  assert.equal(failRes.violations.length, 2);
  const prodHit = failRes.violations.find((v) => v.file.endsWith("tooBig.js"));
  const testHit = failRes.violations.find((v) => v.file.endsWith("tooBig.test.mjs"));
  assert.match(prodHit.reason, new RegExp(`${PROD_LIMIT}`));
  assert.match(prodHit.reason, new RegExp(`${PROD_RECOMMENDED}`));
  assert.match(testHit.reason, new RegExp(`${TEST_LIMIT}`));
});

test(".rs 生产文件只统计非 #[cfg(test)] 生产行数，且不被注释/字符串/参数属性/前置单测辅助骗过", () => {
  // 1. 底部 mod tests 不计入生产行数
  const trailingTests = [
    ...Array.from({ length: 750 }, (_, i) => `fn f_${i}() {}`),
    "#[cfg(test)]",
    "mod tests {",
    ...Array.from({ length: 500 }, (_, i) => `    #[test] fn t_${i}() { let s = "}"; }`),
    "}",
  ].join("\n") + "\n";
  assert.equal(countCodeLines("crates/demo/src/a.rs", trailingTests), 750);

  // 2. 顶部 #[cfg(test)] use / 辅助函数 / 含结构体字面量的 const 数组均不得吞掉后续生产代码
  const earlyCfgItems = [
    "#[cfg(test)]",
    "use std::fmt;",
    "#[cfg(test)]",
    "const FIXTURES: &[Item] = &[",
    "    Item { a: 1 },",
    "    Item { a: 2 },",
    "];",
    "#[cfg(test)]",
    "fn helper(",
    "    a: u8,",
    ") -> Result<(), String> {",
    "    let brace = '{';",
    "    Ok(())",
    "}",
    ...Array.from({ length: 810 }, (_, i) => `pub fn prod_${i}() {}`),
    "#[cfg(all(test, desktop))]",
    "mod tests {",
    "    fn inside_test() {}",
    "}",
  ].join("\n") + "\n";
  assert.equal(countCodeLines("crates/demo/src/b.rs", earlyCfgItems), 810);

  // 3. 注释与原始字符串里的 #[cfg(test)] 不得触发跳过；形参里的 #[cfg(test)] 不得吞掉函数体
  const tricky = [
    "// #[cfg(test)]",
    "/* /* nested */ #[cfg(test)] */",
    'const DOC: &str = r#"',
    "#[cfg(test)]",
    'mod fake {}"#;',
    "#[cfg(any(windows, test))]",
    "fn cross_platform_prod() {}",
    "fn with_param(",
    "    #[cfg(test)] origin: Option<&str>,",
    ") {",
    "    let x = 1;",
    "    let y = 2;",
    "}",
  ].join("\n") + "\n";
  assert.equal(countCodeLines("crates/demo/src/c.rs", tricky), 13);

  // 4. 测试文件（_tests.rs / tests/）统计全文件行数，不剔除 #[cfg(test)]
  assert.equal(countCodeLines("crates/demo/src/foo_tests.rs", trailingTests), 1253);
});

test("棘轮规则：老文件增长 1 行必失败，缩小 1~49 行放行，缩小 >= 50 行或降回阈值以内必报 violation 要求收紧", () => {
  const baseline = {
    schema_version: 1,
    exemptions: {},
    files: {
      "crates/laser-api/src/big.rs": { kind: "prod", max_lines: 1000 },
      "frontend/tests/big.test.mjs": { kind: "test", max_lines: 2200 },
    },
  };

  // 相等 -> 通过
  const eqRes = makeMemoryCheck(
    {
      "crates/laser-api/src/big.rs": makeLines(1000, "fn a() {}"),
      "frontend/tests/big.test.mjs": makeLines(2200),
    },
    baseline,
  );
  assert.deepEqual(eqRes.violations, []);

  // 多 1 行 -> 必失败
  const grownRes = makeMemoryCheck(
    {
      "crates/laser-api/src/big.rs": makeLines(1001, "fn a() {}"),
      "frontend/tests/big.test.mjs": makeLines(2200),
    },
    baseline,
  );
  assert.equal(grownRes.violations.length, 1);
  assert.match(grownRes.violations[0].reason, /只许变小不许变大/);

  // 缩小 49 行（< RATCHET_SHRINK_THRESHOLD）且仍在阈值以上 -> 不误伤普通小修复
  const minorShrink = makeMemoryCheck(
    {
      "crates/laser-api/src/big.rs": makeLines(1000 - (RATCHET_SHRINK_THRESHOLD - 1), "fn a() {}"),
      "frontend/tests/big.test.mjs": makeLines(2200 - (RATCHET_SHRINK_THRESHOLD - 1)),
    },
    baseline,
  );
  assert.deepEqual(minorShrink.violations, []);

  // 缩小刚好 50 行且仍 > limit -> 必须报 violation 要求 --update-baseline 收紧上限
  const majorShrink = makeMemoryCheck(
    {
      "crates/laser-api/src/big.rs": makeLines(1000 - RATCHET_SHRINK_THRESHOLD, "fn a() {}"),
      "frontend/tests/big.test.mjs": makeLines(2200 - RATCHET_SHRINK_THRESHOLD),
    },
    baseline,
  );
  assert.equal(majorShrink.violations.length, 2);
  assert.ok(majorShrink.violations.every((v) => /棘轮收紧/.test(v.reason) && /--update-baseline/.test(v.reason)));

  // 降回阈值以内（含恰好等于 limit）-> 必须报 violation 要求 --update-baseline 移出基线
  const atLimit = makeMemoryCheck(
    {
      "crates/laser-api/src/big.rs": makeLines(PROD_LIMIT, "fn a() {}"),
      "frontend/tests/big.test.mjs": makeLines(TEST_LIMIT),
    },
    baseline,
  );
  assert.equal(atLimit.violations.length, 2);
  assert.ok(atLimit.violations.every((v) => /移出基线/.test(v.reason) && /--update-baseline/.test(v.reason)));

  const belowLimit = makeMemoryCheck(
    {
      "crates/laser-api/src/big.rs": makeLines(700, "fn a() {}"),
      "frontend/tests/big.test.mjs": makeLines(1500),
    },
    baseline,
  );
  assert.equal(belowLimit.violations.length, 2);
  assert.ok(belowLimit.violations.every((v) => /移出基线/.test(v.reason)));
});

test("基线含已删除文件必失败，防止基线漂移", () => {
  const baseline = {
    schema_version: 1,
    exemptions: {},
    files: {
      "crates/laser-api/src/deleted_legacy.rs": { kind: "prod", max_lines: 1200 },
    },
  };
  const res = makeMemoryCheck({ "crates/laser-api/src/small.rs": makeLines(50, "fn ok() {}") }, baseline);
  assert.equal(res.violations.length, 1);
  assert.equal(res.violations[0].file, "crates/laser-api/src/deleted_legacy.rs");
  assert.match(res.violations[0].reason, /已不存在/);
});

test("安全例外 exemptions 生效：合法放行、超上限/缺原因/重复登记/文件已删均拦截", () => {
  const validBaseline = {
    schema_version: 1,
    exemptions: {
      "crates/moss-ai-protocol/src/catalog.rs": {
        max_lines: 3500,
        reason: "静态模型数据目录表",
      },
    },
    files: {},
  };

  // 在豁免上限内 -> 通过
  assert.deepEqual(
    makeMemoryCheck({ "crates/moss-ai-protocol/src/catalog.rs": makeLines(3200, "const M: u8 = 0;") }, validBaseline).violations,
    [],
  );

  // 超过豁免上限 -> 失败
  const overEx = makeMemoryCheck(
    { "crates/moss-ai-protocol/src/catalog.rs": makeLines(3501, "const M: u8 = 0;") },
    validBaseline,
  );
  assert.equal(overEx.violations.length, 1);
  assert.match(overEx.violations[0].reason, /超过登记上限 3500/);

  // 缺少 reason -> 失败
  const missingReason = makeMemoryCheck(
    { "crates/moss-ai-protocol/src/catalog.rs": makeLines(1000, "const M: u8 = 0;") },
    {
      schema_version: 1,
      exemptions: { "crates/moss-ai-protocol/src/catalog.rs": { max_lines: 2000, reason: "  " } },
      files: {},
    },
  );
  assert.equal(missingReason.violations.length, 1);
  assert.match(missingReason.violations[0].reason, /reason/);

  // 豁免文件已删除 -> 失败
  const staleEx = makeMemoryCheck({ "crates/other/src/a.rs": makeLines(10, "fn a() {}") }, validBaseline);
  assert.equal(staleEx.violations.length, 1);
  assert.match(staleEx.violations[0].reason, /已不存在/);

  // 同时出现在 files 与 exemptions -> 失败
  const dup = makeMemoryCheck(
    { "crates/moss-ai-protocol/src/catalog.rs": makeLines(1000, "const M: u8 = 0;") },
    {
      schema_version: 1,
      exemptions: { "crates/moss-ai-protocol/src/catalog.rs": { max_lines: 2000, reason: "目录表" } },
      files: { "crates/moss-ai-protocol/src/catalog.rs": { kind: "prod", max_lines: 2000 } },
    },
  );
  assert.equal(dup.violations.length, 1);
  assert.match(dup.violations[0].reason, /同时出现/);
});

test("buildBaseline 在临时目录重建基线时保留有效 exemptions 并排除已降回阈值文件", (t) => {
  const tmpRoot = mkdtempSync(join(tmpdir(), "moss-file-size-"));
  t.after(() => rmSync(tmpRoot, { recursive: true, force: true }));
  mkdirSync(join(tmpRoot, "crates", "demo", "src"), { recursive: true });
  writeFileSync(join(tmpRoot, "crates", "demo", "src", "big.rs"), makeLines(950, "fn a() {}"), "utf8");
  writeFileSync(join(tmpRoot, "crates", "demo", "src", "exempt.rs"), makeLines(1100, "const X: u8 = 1;"), "utf8");
  writeFileSync(join(tmpRoot, "crates", "demo", "src", "small.rs"), makeLines(100, "fn b() {}"), "utf8");

  const next = buildBaseline({
    root: tmpRoot,
    existingBaseline: {
      exemptions: {
        "crates/demo/src/exempt.rs": { max_lines: 1500, reason: "数据表" },
        "crates/demo/src/gone.rs": { max_lines: 1200, reason: "已删除" },
      },
      files: {},
    },
  });
  assert.deepEqual(Object.keys(next.files), ["crates/demo/src/big.rs"]);
  assert.equal(next.files["crates/demo/src/big.rs"].max_lines, 950);
  assert.deepEqual(Object.keys(next.exemptions), ["crates/demo/src/exempt.rs"]);
});

test("--update-baseline 默认严格只降不升，拒绝抬高既有上限/新增超限文件/无基线新建，仅加 --allow-grow 才放行", (t) => {
  const tmpRoot = mkdtempSync(join(tmpdir(), "moss-file-size-cli-"));
  t.after(() => rmSync(tmpRoot, { recursive: true, force: true }));
  mkdirSync(join(tmpRoot, "crates", "demo", "src"), { recursive: true });
  mkdirSync(join(tmpRoot, "scripts"), { recursive: true });

  const baselinePath = join(tmpRoot, BASELINE_REL_PATH);
  const bigPath = join(tmpRoot, "crates", "demo", "src", "big.rs");
  const droppedPath = join(tmpRoot, "crates", "demo", "src", "dropped.rs");
  const roguePath = join(tmpRoot, "crates", "demo", "src", "rogue.rs");
  writeFileSync(bigPath, makeLines(950, "fn a() {}"), "utf8");
  writeFileSync(droppedPath, makeLines(860, "fn b() {}"), "utf8");

  const run = (argv) => {
    const out = [];
    const err = [];
    const code = runCli(argv, { root: tmpRoot, baselinePath, log: (m) => out.push(m), error: (m) => err.push(m) });
    return { code, out: out.join("\n"), err: err.join("\n") };
  };

  // 1. 单独传 --allow-grow 报参数错误
  assert.equal(run(["--allow-grow"]).code, 2);

  // 2. 尚无基线文件时默认 --update-baseline 拒绝新建，加 --allow-grow 允许首次建基线
  const noBase = run(["--update-baseline"]);
  assert.equal(noBase.code, 1);
  assert.match(noBase.err, /--allow-grow/);
  const initRes = run(["--update-baseline", "--allow-grow"]);
  assert.equal(initRes.code, 0);
  assert.equal(JSON.parse(readFileSync(baselinePath, "utf8")).files["crates/demo/src/big.rs"].max_lines, 950);

  // 3. 既有文件变大 1 行 -> 默认 --update-baseline 拒绝并保持原基线不变
  writeFileSync(bigPath, makeLines(951, "fn a() {}"), "utf8");
  const grownBlocked = run(["--update-baseline"]);
  assert.equal(grownBlocked.code, 1);
  assert.match(grownBlocked.err, /拒绝抬高既有基线上限/);
  assert.match(grownBlocked.err, /--allow-grow/);
  assert.equal(JSON.parse(readFileSync(baselinePath, "utf8")).files["crates/demo/src/big.rs"].max_lines, 950);

  // 4. 新增超限文件 -> 默认 --update-baseline 拒绝并保持原基线不变
  writeFileSync(bigPath, makeLines(950, "fn a() {}"), "utf8");
  writeFileSync(roguePath, makeLines(820, "fn r() {}"), "utf8");
  const addedBlocked = run(["--update-baseline"]);
  assert.equal(addedBlocked.code, 1);
  assert.match(addedBlocked.err, /拒绝新增超限文件进入基线/);
  assert.equal(JSON.parse(readFileSync(baselinePath, "utf8")).files["crates/demo/src/rogue.rs"], undefined);

  // 显式 --allow-grow 时允许纳入新增超限文件
  assert.equal(run(["--update-baseline", "--allow-grow"]).code, 0);
  assert.equal(JSON.parse(readFileSync(baselinePath, "utf8")).files["crates/demo/src/rogue.rs"].max_lines, 820);

  // 5. 纯收紧操作（调低 big、dropped 降回阈值以下、删除 rogue）-> 默认 --update-baseline 放行并落盘
  writeFileSync(bigPath, makeLines(880, "fn a() {}"), "utf8");
  writeFileSync(droppedPath, makeLines(750, "fn b() {}"), "utf8");
  rmSync(roguePath);
  // 收紧前检查必须因棘轮/过期报错
  assert.equal(run([]).code, 1);
  // 运行默认 --update-baseline 成功收紧，随后检查全绿
  const shrinkOk = run(["--update-baseline"]);
  assert.equal(shrinkOk.code, 0);
  const updated = JSON.parse(readFileSync(baselinePath, "utf8"));
  assert.deepEqual(Object.keys(updated.files), ["crates/demo/src/big.rs"]);
  assert.equal(updated.files["crates/demo/src/big.rs"].max_lines, 880);
  assert.equal(run([]).code, 0);

  // 6. 纯函数 planBaselineUpdate 覆盖内存只降不升校验
  const memPlan = planBaselineUpdate({
    files: ["crates/demo/src/big.rs"],
    existingBaseline: { schema_version: 1, exemptions: {}, files: { "crates/demo/src/big.rs": { kind: "prod", max_lines: 850 } } },
    readFile: () => makeLines(860, "fn a() {}"),
  });
  assert.equal(memPlan.ok, false);
  assert.equal(memPlan.rejected[0].kind, "grown");
});

test("开发者文档（docs/developer/**/*.md）60 KB 门禁：新文档超限、老文档变大报错并提示拆新分片，变小与正常通过，build-receipts.md 除外", () => {
  assert.equal(isTrackedDeveloperDocPath("docs/developer/safety/laser.md"), true);
  assert.equal(isTrackedDeveloperDocPath("docs\\developer\\api-contracts\\draw.md"), true);
  assert.equal(isTrackedDeveloperDocPath("docs/developer/build-receipts.md"), false);
  assert.equal(isTrackedDeveloperDocPath("docs/integration/draw-ai-design.md"), false);
  assert.equal(classifyFileKind("docs/developer/safety/laser.md"), "doc");

  // UTF-8 字节计数统一归一 CRLF -> LF
  assert.equal(countDocBytes("中文\r\n测试\r\n"), Buffer.byteLength("中文\n测试\n", "utf8"));

  const baseline = {
    schema_version: 1,
    exemptions: {},
    files: {
      "docs/developer/api-contracts/legacy-big.md": { kind: "doc", max_bytes: 80_000 },
    },
  };

  // 1. 正常大小新文档（<= 60 KB）、老文档保持不变与小幅变小、以及超大的 build-receipts.md 全部通过
  const okRes = makeMemoryCheck(
    {
      "docs/developer/safety/new-ok.md": "a".repeat(DOC_LIMIT_BYTES),
      "docs/developer/api-contracts/legacy-big.md": "a".repeat(79_000),
      "docs/developer/build-receipts.md": "a".repeat(200_000),
    },
    baseline,
  );
  assert.deepEqual(okRes.violations, []);

  // 2. 新文档超过 60 KB -> 报错并提示“把新内容写到新的分片，并在总入口加链接”
  const newOverRes = makeMemoryCheck(
    {
      "docs/developer/safety/new-over.md": "a".repeat(DOC_LIMIT_BYTES + 1),
      "docs/developer/api-contracts/legacy-big.md": "a".repeat(80_000),
    },
    baseline,
  );
  assert.equal(newOverRes.violations.length, 1);
  assert.equal(newOverRes.violations[0].file, "docs/developer/safety/new-over.md");
  assert.ok(newOverRes.violations[0].reason.includes(DOC_SPLIT_GUIDANCE));

  // 3. 基线老文档变大 1 字节 -> 报错只许变小并提示“把新内容写到新的分片，并在总入口加链接”
  const oldGrownRes = makeMemoryCheck(
    {
      "docs/developer/api-contracts/legacy-big.md": "a".repeat(80_001),
    },
    baseline,
  );
  assert.equal(oldGrownRes.violations.length, 1);
  assert.equal(oldGrownRes.violations[0].file, "docs/developer/api-contracts/legacy-big.md");
  assert.match(oldGrownRes.violations[0].reason, /只许变小不许变大/);
  assert.ok(oldGrownRes.violations[0].reason.includes(DOC_SPLIT_GUIDANCE));

  // 4. 老文档大幅缩小（>= DOC_RATCHET_SHRINK_BYTES）或降回 60 KB 内 -> 触发同一套棘轮收紧提示，且 --update-baseline 可收紧/移出
  const majorShrinkRes = makeMemoryCheck(
    {
      "docs/developer/api-contracts/legacy-big.md": "a".repeat(80_000 - DOC_RATCHET_SHRINK_BYTES),
    },
    baseline,
  );
  assert.equal(majorShrinkRes.violations.length, 1);
  assert.match(majorShrinkRes.violations[0].reason, /--update-baseline/);

  const tightened = planBaselineUpdate({
    files: ["docs/developer/api-contracts/legacy-big.md"],
    existingBaseline: baseline,
    readFile: () => "a".repeat(70_000),
  });
  assert.equal(tightened.ok, true);
  assert.equal(tightened.baseline.files["docs/developer/api-contracts/legacy-big.md"].max_bytes, 70_000);

  const droppedOut = planBaselineUpdate({
    files: ["docs/developer/api-contracts/legacy-big.md"],
    existingBaseline: baseline,
    readFile: () => "a".repeat(DOC_LIMIT_BYTES),
  });
  assert.equal(droppedOut.ok, true);
  assert.equal(droppedOut.baseline.files["docs/developer/api-contracts/legacy-big.md"], undefined);
});

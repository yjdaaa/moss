// 文件大小基线门禁测试：真实仓库零违规，纯函数覆盖阈值、#[cfg(test)] 剔除、基线只许变小、过期清理与豁免机制。
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  PROD_LIMIT,
  PROD_RECOMMENDED,
  TEST_LIMIT,
  buildBaseline,
  checkFileSizes,
  classifyFileKind,
  countCodeLines,
  isTrackedSourcePath,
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

test("老文件比基线多 1 行必失败，变小或降回阈值以下通过并提示收紧", () => {
  const baseline = {
    schema_version: 1,
    exemptions: {},
    files: {
      "crates/laser-api/src/big.rs": { kind: "prod", max_lines: 1000 },
    },
  };

  // 相等 -> 通过
  const eqRes = makeMemoryCheck({ "crates/laser-api/src/big.rs": makeLines(1000, "fn a() {}") }, baseline);
  assert.deepEqual(eqRes.violations, []);
  assert.deepEqual(eqRes.notices, []);

  // 多 1 行 -> 必失败
  const grownRes = makeMemoryCheck({ "crates/laser-api/src/big.rs": makeLines(1001, "fn a() {}") }, baseline);
  assert.equal(grownRes.violations.length, 1);
  assert.match(grownRes.violations[0].reason, /只许变小不许变大/);

  // 变小但仍超 800 -> 通过
  const shrunkRes = makeMemoryCheck({ "crates/laser-api/src/big.rs": makeLines(900, "fn a() {}") }, baseline);
  assert.deepEqual(shrunkRes.violations, []);

  // 降回 800 以内 -> 通过并给出 --update-baseline 收紧提示
  const belowRes = makeMemoryCheck({ "crates/laser-api/src/big.rs": makeLines(700, "fn a() {}") }, baseline);
  assert.deepEqual(belowRes.violations, []);
  assert.equal(belowRes.notices.length, 1);
  assert.match(belowRes.notices[0].message, /--update-baseline/);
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

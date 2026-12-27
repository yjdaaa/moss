// GitHub Actions 失败标注：转义规则与 node:test 报告器的真实输出。
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { githubErrorAnnotation } from "../github-annotations.mjs";

const REPORTER = pathToFileURL(fileURLToPath(new URL("../github-annotations.mjs", import.meta.url))).href;

test("标注转义换行与分隔符，没有输出时用标题", () => {
  assert.equal(
    githubErrorAnnotation("frontend/tests/a.mjs", "a:b,c", "AssertionError: 50%\n  at x:1\n"),
    "::error file=frontend/tests/a.mjs,title=a%3Ab%2Cc::AssertionError: 50%25%0A  at x:1",
  );
  assert.ok(githubErrorAnnotation("a", "标题", "").endsWith("::标题"));
});

test("报告器只标注失败的用例，外层不重复，退出码仍为失败", () => {
  const dir = mkdtempSync(join(tmpdir(), "moss-annotations-"));
  try {
    const file = join(dir, "sample.test.mjs");
    writeFileSync(file, `import test from "node:test";
test("好的", () => {});
test("外层", async (t) => { await t.test("坏的", () => { throw new Error("第一行"); }); });
`);
    const env = { ...process.env };
    delete env.NODE_TEST_CONTEXT;
    const result = spawnSync(process.execPath, ["--test", `--test-reporter=${REPORTER}`, "--test-reporter-destination=stdout", file], { encoding: "utf8", env });
    assert.equal(result.status, 1, result.stderr);
    const lines = result.stdout.trim().split("\n");
    assert.equal(lines.length, 1, result.stdout);
    assert.match(lines[0], /^::error file=.*title=坏的::Error: 第一行/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

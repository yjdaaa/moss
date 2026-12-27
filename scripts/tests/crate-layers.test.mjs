// crate 分层门禁：真实仓库必须零违规，规则本身用合成清单覆盖正反两面。
import { test } from "node:test";
import assert from "node:assert/strict";
import { LAYERS, checkLayers, edgeViolation, parseManifest } from "../check-crate-layers.mjs";

const known = new Set(Object.keys(LAYERS));

test("当前仓库的 crate 依赖符合分层规则", () => {
  assert.deepEqual(checkLayers(), []);
});

test("局域网摄像头只向下依赖，模拟网络仅供测试", () => {
  assert.equal(edgeViolation("laser-api", "moss-lan-camera", false), null);
  assert.equal(edgeViolation("moss-lan-camera", "moss-local-camera", false), null);
  assert.match(edgeViolation("moss-lan-camera", "laser-runtime", false), /同层依赖/);
  assert.match(edgeViolation("moss-lan-camera", "laser-api", false), /向上依赖/);
  const dep = 'moss-lan-camera = { path = "../moss-lan-camera", features = ["test-fixtures"] }';
  assert.equal(parseManifest(`[dependencies]\n${dep}`, known).normalTestFixturesFeature, true);
  assert.equal(parseManifest(`[dev-dependencies]\n${dep}`, known).normalTestFixturesFeature, false);
});

test("解析正式依赖、平台依赖、测试依赖和表头形式", () => {
  const parsed = parseManifest(
    `[package]
name = "moss-voice-server"
[dependencies]
moss-voice-providers = { path = "../moss-voice-providers" } # 注释
serde = "1"
[target.'cfg(windows)'.dependencies]
moss-xiaozhi-proto.workspace = true
[dependencies.laser-runtime]
path = "../laser-runtime"
[dev-dependencies]
laser-api = { path = "../laser-api" }
`,
    known,
  );
  assert.equal(parsed.name, "moss-voice-server");
  assert.deepEqual(parsed.normal.sort(), ["laser-runtime", "moss-voice-providers", "moss-xiaozhi-proto"]);
  assert.deepEqual(parsed.dev, ["laser-api"]);
});

test("拒绝跨业务域、向上、同层与依赖应用壳", () => {
  assert.match(edgeViolation("moss-voice-server", "laser-api", false), /跨业务域/);
  assert.match(edgeViolation("laser-core", "laser-host", false), /向上依赖/);
  assert.match(edgeViolation("laser-runtime", "moss-voice", false), /向上依赖/);
  assert.match(edgeViolation("laser-contracts", "moss-mcp-client", false), /同层依赖/);
  assert.match(edgeViolation("moss-ai-protocol", "laser-contracts", false), /同层依赖/);
  assert.match(edgeViolation("moss-ai-protocol", "laser-core", false), /向上依赖/);
  assert.match(edgeViolation("laser-core", "moss-ai-protocol", false), /禁止依赖 moss-ai-protocol/);
  assert.match(edgeViolation("laser-core", "moss-ai-protocol", true), /禁止依赖 moss-ai-protocol/);
  assert.match(edgeViolation("laser-device", "moss-ai-protocol", false), /禁止依赖 moss-ai-protocol/);
  assert.match(edgeViolation("laser-device", "moss-ai-protocol", true), /禁止依赖 moss-ai-protocol/);
  assert.match(edgeViolation("laser-tools", "moss-ai-protocol", false), /禁止依赖 moss-ai-protocol/);
  assert.match(edgeViolation("laser-tools", "moss-ai-protocol", true), /禁止依赖 moss-ai-protocol/);
  assert.match(edgeViolation("laser-host", "moss-desktop", false), /应用壳/);
  assert.match(edgeViolation("laser-api", "moss-host", true), /应用壳/);
  assert.match(edgeViolation("laser-api", "new-crate", false), /未登记/);
});

test("允许向下、同域与测试依赖跨域", () => {
  assert.equal(edgeViolation("laser-api", "laser-core", false), null);
  assert.equal(edgeViolation("laser-runtime", "moss-ai-protocol", false), null);
  assert.equal(edgeViolation("laser-api", "moss-ai-protocol", false), null);
  assert.equal(edgeViolation("moss-voice", "moss-ai-protocol", false), null);
  assert.equal(edgeViolation("moss-voice-providers", "moss-ai-protocol", false), null);
  assert.equal(edgeViolation("moss-voice-server", "laser-runtime", false), null);
  assert.equal(edgeViolation("moss-voice", "laser-contracts", false), null);
  assert.equal(edgeViolation("laser-host", "moss-voice", false), null);
  assert.equal(edgeViolation("moss-voice-host", "laser-host", false), null);
  assert.equal(edgeViolation("moss-voice-host", "moss-home", false), null);
  assert.equal(edgeViolation("moss-voice-host", "moss-agent", false), null);
  assert.equal(edgeViolation("moss-desktop", "moss-voice-host", false), null);
  assert.equal(edgeViolation("moss-voice-server", "laser-api", true), null);
});

test("校验 [lints] workspace = true 与 test-memory-secret-store 仅限 dev-dependencies", () => {
  const valid = parseManifest(
    `[package]
name = "laser-host"
[dependencies]
laser-runtime = { path = "../laser-runtime" }
[dev-dependencies]
laser-runtime = { path = "../laser-runtime", features = ["test-memory-secret-store"] }
[features]
default = []
test-memory-secret-store = []
[lints]
workspace = true
`,
    known,
  );
  assert.equal(valid.lintsWorkspace, true);
  assert.equal(valid.normalSecretTestFeature, false);

  const missingLints = parseManifest(`[package]\nname = "laser-host"\n`, known);
  assert.equal(missingLints.lintsWorkspace, false);

  const pkgLints = parseManifest(`[package]\nname = "laser-host"\nlints.workspace = true\n`, known);
  assert.equal(pkgLints.lintsWorkspace, true);

  for (const bad of [
    `[dependencies]\nlaser-runtime = { path = "../laser-runtime", features = ["test-memory-secret-store"] }\n`,
    `[dependencies]\nlaser-runtime = { path = "../laser-runtime", features = ['test-memory-secret-store'] }\n`,
    `[dependencies]\nlaser-runtime = {\n  path = "../laser-runtime",\n  features = ["test-memory-secret-store"]\n}\n`,
    `[target.'cfg(windows)'.dependencies]\nlaser-runtime = { path = "../laser-runtime", features = ["test-memory-secret-store"] }\n`,
    `[dependencies.laser-runtime]\nfeatures = ["test-memory-secret-store"]\n`,
    `[features]\ndefault = ["laser-runtime/test-memory-secret-store"]\n`,
  ]) {
    const parsed = parseManifest(`[package]\nname = "laser-host"\n[lints]\nworkspace = true\n${bad}`, known);
    assert.equal(parsed.normalSecretTestFeature, true, `应拦截正式依赖启用测试特性：\n${bad}`);
  }

  const badSql = parseManifest(
    `[package]\nname = "laser-api"\n[dependencies]\nlaser-runtime = { path = "../laser-runtime", features = ["test-sql-access"] }\nrusqlite = "0.32"\n[lints]\nworkspace = true\n`,
    known,
  );
  assert.equal(badSql.normalSqlTestFeature, true);
  assert.equal(badSql.directRusqlite, true);

  for (const snippet of [
    `[dependencies]\nrusqlite.workspace = true\n`,
    `[dependencies.rusqlite]\nworkspace = true\n`,
    `[dependencies]\n"rusqlite" = "0.32"\n`,
    `[dependencies]\nsql = { package = "rusqlite", workspace = true }\n`,
    `[dependencies.sql]\npackage = "rusqlite"\n`,
  ]) {
    const parsed = parseManifest(`[package]\nname = "laser-api"\n[lints]\nworkspace = true\n${snippet}`, known);
    assert.equal(parsed.directRusqlite, true, `应拦截重命名或表头形式的 rusqlite：\n${snippet}`);
  }

  for (const snippet of [
    `[features]\ntest-sql-access = ["laser-runtime/test-sql-access"]\n`,
    `[features]\ntest-memory-secret-store = ["laser-runtime/test-memory-secret-store"]\n`,
    `[dependencies]\nmoss-xiaozhi-display = { path = "../moss-xiaozhi-display", features = ["test-fixtures"] }\n`,
  ]) {
    const parsed = parseManifest(`[package]\nname = "laser-api"\n[lints]\nworkspace = true\n${snippet}`, known);
    assert.ok(
      parsed.normalSqlTestFeature || parsed.normalSecretTestFeature || parsed.normalTestFixturesFeature,
      `应拦截正式依赖或同名转发测试特性：\n${snippet}`,
    );
  }

  const runtimeSelfFeatures = parseManifest(
    `[package]\nname = "laser-runtime"\n[features]\ntest-memory-secret-store = []\ntest-sql-access = []\n[lints]\nworkspace = true\n`,
    known,
  );
  assert.equal(runtimeSelfFeatures.normalSecretTestFeature, false);
  assert.equal(runtimeSelfFeatures.normalSqlTestFeature, false);
});

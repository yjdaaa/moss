// AI 协议目录与受控厂商域名门禁单测：覆盖真实仓库通过、槽位协议/备用标志漂移拦截、新增硬编码域名拦截、白名单与测试文件跳过。
import { test } from "node:test";
import assert from "node:assert/strict";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { FALLBACK_AI_CATALOG } from "../../frontend/src/shared/ai/aiCatalog.js";
import {
  CONTROLLED_VENDOR_HOSTS,
  EXPECTED_SLOT_COUNT,
  FRONTEND_CATALOG_REL_PATH,
  HISTORICAL_VENDOR_HOST_ALLOWLIST,
  PROTOCOL_TO_AUTH_SCHEME,
  REPO_ROOT,
  RUST_CATALOG_REL_PATH,
  SINGLE_AUTH_MUTEX_ALLOWLIST,
  checkCatalogAuthSchemeDeterminism,
  checkProtocolCatalog,
  checkSlotMatrixConsistency,
  parseFrontendFallbackSlots,
  parseFrontendFallbackVendors,
  parseRustCatalogSlots,
  parseRustCatalogVendors,
  scanFileForDualAuthHeaders,
  scanFileForVendorHosts,
  shouldSkipDomainScan,
} from "../check-protocol-catalog.mjs";

const realRustCatalog = readFileSync(join(REPO_ROOT, RUST_CATALOG_REL_PATH), "utf8");
const realFrontendCatalog = readFileSync(join(REPO_ROOT, FRONTEND_CATALOG_REL_PATH), "utf8");

test("当前真实仓库通过协议目录与受控厂商域名静态门禁", () => {
  assert.deepEqual(checkProtocolCatalog(), []);
  const rustSlots = parseRustCatalogSlots(realRustCatalog);
  const jsSlots = parseFrontendFallbackSlots(realFrontendCatalog);
  assert.deepEqual(rustSlots.violations, []);
  assert.deepEqual(jsSlots.violations, []);
  assert.equal(rustSlots.slots.length, EXPECTED_SLOT_COUNT);
  assert.equal(jsSlots.slots.length, EXPECTED_SLOT_COUNT);
  for (const host of CONTROLLED_VENDOR_HOSTS) {
    assert.ok(realRustCatalog.includes(host), `后端 catalog.rs 应已统一纳管受控主机名 ${host}`);
  }
});

test("TypeSafe 的 5 个离线决策预设与 Rust 目录逐项同序，在线发现仍走 /models", () => {
  const vendor = FALLBACK_AI_CATALOG.vendors.find((item) => item.id === "typesafe");
  assert.equal(vendor.discovery, "openai_models");
  const presets = realRustCatalog.match(/const\s+TYPESAFE_STATIC_MODELS\b[^=]*=\s*&\[([\s\S]*?)\]\s*;/);
  assert.ok(presets);
  const entries = [...presets[1].matchAll(
    /StaticModelSpec\s*\{\s*id:\s*"([^"]+)",\s*label:\s*"([^"]+)",\s*capabilities:\s*&\[\s*\]\s*,?\s*\}/g,
  )];
  assert.equal(entries.length, 5);
  assert.deepEqual(vendor.static_models, entries.map(([, id, label]) => ({ id, label, capabilities: [] })));
});

test("拦截前后端 8 槽位增删、协议集合漂移与 SupportsSingleLayerFallback 标志漂移", () => {
  // 1) 前端漏掉 voice_jev 槽位
  const missingSlotJs = realFrontendCatalog.replace(
    /\{\s*id:\s*"voice_jev"[\s\S]*?\},\s*(?=\]\))/,
    "",
  );
  const missingHits = checkSlotMatrixConsistency(realRustCatalog, missingSlotJs);
  assert.ok(
    missingHits.some((v) => v.reason.includes("缺少后端槽位 \"voice_jev\"")),
    `应拦截前端缺失槽位，实际：${JSON.stringify(missingHits)}`,
  );

  // 2) 前端多出未定义第 9 槽位
  const extraSlotJs = realFrontendCatalog.replace(
    'id: "voice_jev",',
    'id: "voice_extra_ rogue",\n      label: "非法槽位",\n      accepted_wires: ["openai_chat"],\n      accepted_legacy_protocols: ["openai_compat"],\n      policies: ["no_fallback"],\n    },\n    {\n      id: "voice_jev",',
  );
  const extraHits = checkSlotMatrixConsistency(realRustCatalog, extraSlotJs);
  assert.ok(extraHits.some((v) => v.reason.includes("存在后端未定义的槽位")));

  // 3) 后端 SLOTS 被删减为 7 个槽位
  const fewerRust = realRustCatalog.replace(
    /(pub const SLOTS:\s*&\[SlotSpec\]\s*=\s*&\[[\s\S]*?)\bSLOT_VOICE_JEV\s*,?/,
    "$1",
  );
  const fewerHits = checkSlotMatrixConsistency(fewerRust, realFrontendCatalog);
  assert.ok(fewerHits.some((v) => v.reason.includes("SLOTS 槽位数须为 8")));
  assert.ok(fewerHits.some((v) => v.reason.includes("存在后端未定义的槽位 \"voice_jev\"")));

  // 4) 槽位协议集合漂移：往 voice_asr 偷加 dashscope
  const driftedProtoJs = realFrontendCatalog.replace(
    /(id:\s*"voice_asr"[\s\S]*?accepted_legacy_protocols:\s*\[)"openai_compat"/,
    '$1"dashscope", "openai_compat"',
  );
  const protoHits = checkSlotMatrixConsistency(realRustCatalog, driftedProtoJs);
  assert.equal(protoHits.length, 1);
  assert.match(protoHits[0].reason, /voice_asr.*accepted_legacy_protocols 前后端不一致/);

  // 5) 单层备用标志漂移：把 draw_text 的 supports_single_layer_fallback 改成 no_fallback
  const driftedFallbackJs = realFrontendCatalog.replace(
    /(id:\s*"draw_text"[\s\S]*?policies:\s*\[)"supports_single_layer_fallback"/,
    '$1"no_fallback"',
  );
  const fbHits = checkSlotMatrixConsistency(realRustCatalog, driftedFallbackJs);
  assert.equal(fbHits.length, 1);
  assert.match(fbHits[0].reason, /draw_text.*SupportsSingleLayerFallback 标志前后端不一致/);

  // 6) 同一槽位同时声明 supports_single_layer_fallback 与 no_fallback 冲突策略
  const conflictPolicyJs = realFrontendCatalog.replace(
    /(id:\s*"voice_llm"[\s\S]*?policies:\s*\[)"supports_single_layer_fallback"/,
    '$1"supports_single_layer_fallback", "no_fallback"',
  );
  const conflictHits = checkSlotMatrixConsistency(realRustCatalog, conflictPolicyJs);
  assert.ok(conflictHits.some((v) => v.reason.includes("同时包含")));
});

test("拦截任意新增业务文件硬编码 10 个受控厂商官方主机名并提示从 catalog 读取", () => {
  assert.equal(CONTROLLED_VENDOR_HOSTS.length, 10);
  for (const host of CONTROLLED_VENDOR_HOSTS) {
    const rustHits = scanFileForVendorHosts(
      "crates/laser-api/src/new_feature.rs",
      `pub fn endpoint() -> &'static str {\n    "https://${host}/v1"\n}\n`,
    );
    assert.equal(rustHits.length, 1, `Rust 新文件应拦截 ${host}`);
    assert.equal(rustHits[0].line, 2);
    assert.equal(rustHits[0].host, host);
    assert.match(rustHits[0].reason, /catalog/);

    const jsHits = scanFileForVendorHosts(
      "frontend/src/components/NewPanel.jsx",
      `const BASE = "https://${host}/v1";\n`,
    );
    assert.equal(jsHits.length, 1, `前端新文件应拦截 ${host}`);
    assert.equal(jsHits[0].line, 1);
    assert.match(jsHits[0].reason, /catalog/);
  }

  // 正则字面量转义点号形式（/https:\/\/api\.deepseek\.com/）同样必须拦截
  const regexHit = scanFileForVendorHosts(
    "frontend/src/utils/check.js",
    "export const RE = /^https:\\/\\/api\\.deepseek\\.com\\/v1/i;\n",
  );
  assert.equal(regexHit.length, 1);
  assert.equal(regexHit[0].host, "api.deepseek.com");
});

test("跳过真源目录、契约层、测试目录/文件、注释与 Rust #[cfg(test)]，且白名单仅放行指定历史域名", () => {
  // 路径级跳过规则
  for (const skipped of [
    "crates/moss-ai-protocol/src/catalog.rs",
    "crates/moss-ai-protocol/src/url.rs",
    "crates/moss-ai-protocol/src/registry.rs",
    "crates/laser-contracts/src/lib.rs",
    "frontend/src/shared/ai/aiCatalog.js",
    "crates/laser-api/tests/catalog_route.rs",
    "crates/laser-api/src/tests/ai_providers.rs",
    "crates/moss-voice-providers/src/openai/tests.rs",
    "crates/moss-voice-host/src/builtin/phase4_registry_tests.rs",
    "frontend/src/aiCatalog.test.mjs",
    "frontend/src/pages/DrawPage.browser.mjs",
  ]) {
    assert.equal(shouldSkipDomainScan(skipped), true, `应跳过 ${skipped}`);
    assert.deepEqual(
      scanFileForVendorHosts(skipped, 'const U = "https://api.deepseek.com/v1";\n'),
      [],
    );
  }

  // 非测试的 *_test.rs（如生产试跑模块 chain_test.rs）与其他 crate 的 url.rs 绝不漏扫
  assert.equal(shouldSkipDomainScan("crates/moss-voice-host/src/builtin/chain_test.rs"), false);
  assert.equal(shouldSkipDomainScan("crates/moss-voice/src/models/url.rs"), false);

  // 注释与 #[cfg(test)] 块内测试桩不误报，紧随其后的生产代码照常拦截
  const mixedRust = [
    "//! 文档注释提及 https://api.deepseek.com/v1 不报错",
    "#[cfg(test)]",
    "const TEST_ONLY: &str = \"https://api.moonshot.ai/v1\";",
    "",
    "#[cfg(test)]",
    "mod tests {",
    "    const BAD_BRACE: &str = \"{ unclosed brace in string\";",
    "    const U: &str = \"https://api.x.ai/v1\";",
    "}",
    "",
    "pub fn leaked_prod() -> &'static str {",
    "    \"https://api.minimax.io/v1\"",
    "}",
  ].join("\n");
  const mixedHits = scanFileForVendorHosts("crates/moss-voice/src/demo.rs", mixedRust);
  assert.equal(mixedHits.length, 1);
  assert.equal(mixedHits[0].line, 12);
  assert.equal(mixedHits[0].host, "api.minimax.io");

  // #[cfg(test)] 挂在结构体字段、初始化字段、枚举变体或 match 分支上时，绝不吞掉后续生产代码
  const fieldAndMatchRust = [
    "struct Holder {",
    "    #[cfg(test)]",
    "    probe: u32,",
    "}",
    'const AFTER_FIELD: &str = "https://api.deepseek.com/v1";',
    "fn build() -> Holder {",
    "    Holder {",
    "        #[cfg(test)]",
    "        probe: 1,",
    '        real: "https://api.moonshot.ai/v1",',
    "    }",
    "}",
    "fn dispatch(v: u8) -> &'static str {",
    "    match v {",
    "        #[cfg(test)]",
    '        0 => "https://api.x.ai/v1",',
    '        _ => "ok",',
    "    }",
    "}",
    'pub const AFTER_MATCH: &str = "https://api.groq.com/openai/v1";',
  ].join("\n");
  const fieldHits = scanFileForVendorHosts("crates/moss-voice/src/field_demo.rs", fieldAndMatchRust);
  assert.deepEqual(
    fieldHits.map((h) => ({ line: h.line, host: h.host })),
    [
      { line: 5, host: "api.deepseek.com" },
      { line: 10, host: "api.moonshot.ai" },
      { line: 20, host: "api.groq.com" },
    ],
  );

  // 历史白名单精确到域名：在仅允许 api.typesafe.ai 的历史文件中新塞入 api.x.ai 仍被拦截
  assert.ok("frontend/src/shared/ai/aiProviders.js" in HISTORICAL_VENDOR_HOST_ALLOWLIST);
  assert.deepEqual(
    scanFileForVendorHosts("frontend/src/shared/ai/aiProviders.js", 'const A = "https://api.typesafe.ai/v1";\n'),
    [],
  );
  const sneakHits = scanFileForVendorHosts(
    "frontend/src/shared/ai/aiProviders.js",
    'const A = "https://api.typesafe.ai/v1";\nconst B = "https://api.x.ai/v1";\n',
  );
  assert.equal(sneakHits.length, 1);
  assert.equal(sneakHits[0].line, 2);
  assert.equal(sneakHits[0].host, "api.x.ai");
});

test("语音 Jev 与模型分区均禁止重新硬编码 TypeSafe 官方域名", () => {
  for (const file of ["jev", "sections"]) {
    const path = `frontend/src/voiceState/${file}.js`;
    const hits = scanFileForVendorHosts(path, 'const endpoint = "https://api.typesafe.ai/v1";');
    assert.deepEqual(hits.map((hit) => hit.host), ["api.typesafe.ai"]);
  }
});

test("checkProtocolCatalog 在临时工作区端到端拦截新增违规文件", () => {
  const tmpRoot = mkdtempSync(join(tmpdir(), "moss-protocol-catalog-"));
  try {
    const rustDest = join(tmpRoot, RUST_CATALOG_REL_PATH);
    const jsDest = join(tmpRoot, FRONTEND_CATALOG_REL_PATH);
    mkdirSync(dirname(rustDest), { recursive: true });
    mkdirSync(dirname(jsDest), { recursive: true });
    cpSync(join(REPO_ROOT, RUST_CATALOG_REL_PATH), rustDest);
    cpSync(join(REPO_ROOT, FRONTEND_CATALOG_REL_PATH), jsDest);

    // 干净工作区通过
    assert.deepEqual(checkProtocolCatalog({ root: tmpRoot }), []);

    // 新增散落硬编码厂商域名文件即被拦截
    const rogueRel = "crates/laser-api/src/rogue_vendor.rs";
    mkdirSync(dirname(join(tmpRoot, rogueRel)), { recursive: true });
    writeFileSync(join(tmpRoot, rogueRel), 'pub const URL: &str = "https://api.siliconflow.com/v1";\n');

    const hits = checkProtocolCatalog({ root: tmpRoot });
    assert.equal(hits.length, 1);
    assert.equal(hits[0].file, rogueRel);
    assert.equal(hits[0].host, "api.siliconflow.com");

    // 新增双头并喷请求构建文件同样在端到端门禁中被立即拦截
    const dualAuthRel = "crates/laser-api/src/dual_auth_rogue.rs";
    writeFileSync(
      join(tmpRoot, dualAuthRel),
      [
        "pub fn spray(req: reqwest::RequestBuilder, key: &str) -> reqwest::RequestBuilder {",
        '    req.bearer_auth(key).header("x-api-key", key)',
        "}",
      ].join("\n"),
    );
    const dualHits = checkProtocolCatalog({ root: tmpRoot });
    assert.equal(dualHits.length, 2);
    assert.ok(dualHits.some((h) => h.file === dualAuthRel && h.fnName === "spray"));
  } finally {
    rmSync(tmpRoot, { recursive: true, force: true });
  }
});

test("目录 auth_scheme 唯一确定性：校验 13 协议 1:1 鉴权头映射、拦截悬空/错配/内置引擎越权与前后端漂移", () => {
  assert.deepEqual(Object.keys(PROTOCOL_TO_AUTH_SCHEME).sort(), [
    "assemblyai",
    "dashscope",
    "deepgram",
    "doubao_ws",
    "edge_tts",
    "elevenlabs",
    "fish_audio",
    "gemini_native",
    "gpt_sovits",
    "local_gateway",
    "openai_compat",
    "openrouter",
    "typesafe",
  ]);
  const rustVendors = parseRustCatalogVendors(realRustCatalog);
  const jsVendors = parseFrontendFallbackVendors(realFrontendCatalog);
  assert.deepEqual(rustVendors.violations, []);
  assert.deepEqual(jsVendors.violations, []);
  assert.deepEqual(checkCatalogAuthSchemeDeterminism(realRustCatalog, realFrontendCatalog), []);

  // 1) 后端 doubao_ws 厂商误填 AuthorizationBearer
  const wrongDoubaoRust = realRustCatalog.replace(
    /(id:\s*"doubao"[\s\S]*?auth_scheme:\s*)Some\(AuthHeaderScheme::DoubaoApiKeyOrPair\)/,
    "$1Some(AuthHeaderScheme::AuthorizationBearer)",
  );
  const doubaoHits = checkCatalogAuthSchemeDeterminism(wrongDoubaoRust, realFrontendCatalog);
  assert.ok(
    doubaoHits.some((v) => v.reason.includes('"doubao"') && v.reason.includes('"doubao_api_key_or_pair"')),
    `应拦截 doubao 鉴权方案漂移，实际：${JSON.stringify(doubaoHits)}`,
  );

  // 2) 后端 edge_tts 厂商把 Some(AuthHeaderScheme::None) 误写成 Option::None
  const missingEdgeAuthRust = realRustCatalog.replace(
    /(id:\s*"edge_tts"[\s\S]*?auth_scheme:\s*)Some\(AuthHeaderScheme::None\)/,
    "$1None",
  );
  const edgeHits = checkCatalogAuthSchemeDeterminism(missingEdgeAuthRust, realFrontendCatalog);
  assert.ok(
    edgeHits.some((v) => v.reason.includes('"edge_tts"') && v.reason.includes('"none"')),
    `应拦截 edge_tts 缺失显式 AuthHeaderScheme::None，实际：${JSON.stringify(edgeHits)}`,
  );

  // 3) 无协议内置引擎 local_onejev 被偷塞 auth_scheme
  const rogueLocalRust = realRustCatalog.replace(
    /(id:\s*"local_onejev"[\s\S]*?auth_scheme:\s*)None/,
    "$1Some(AuthHeaderScheme::AuthorizationBearer)",
  );
  const localHits = checkCatalogAuthSchemeDeterminism(rogueLocalRust, realFrontendCatalog);
  assert.ok(localHits.some((v) => v.reason.includes('"local_onejev"')));

  // 4) 前端 FALLBACK_AI_CATALOG.vendors 中 gemini 的 auth_scheme 漂移为 authorization_bearer
  const wrongGeminiJs = realFrontendCatalog.replace(
    /(id:\s*"gemini"[\s\S]*?auth_scheme:\s*)"x_goog_api_key"/,
    '$1"authorization_bearer"',
  );
  const geminiHits = checkCatalogAuthSchemeDeterminism(realRustCatalog, wrongGeminiJs);
  assert.ok(
    geminiHits.some((v) => v.reason.includes('"gemini"') && v.reason.includes('"x_goog_api_key"')),
  );
});

test("单一鉴权头扫描：拦截同一请求构建函数内双头并喷，并对分函数/生命周期/注释测试/纯脱敏/白名单互斥分支零误报", () => {
  // 1) 拦截 bearer_auth( 与 x-api-key / x-goog-api-key / x-api-access-key 同函数双喷
  for (const customHeader of ["x-api-key", "xi-api-key", "x-goog-api-key", "x-api-access-key"]) {
    const badRust = [
      "pub fn build_bad_req(client: &reqwest::Client, url: &str, key: &str) -> reqwest::RequestBuilder {",
      "    client",
      "        .post(url)",
      "        .bearer_auth(key)",
      `        .header("${customHeader}", key)`,
      "}",
    ].join("\n");
    const hits = scanFileForDualAuthHeaders("crates/laser-api/src/bad_client.rs", badRust);
    assert.equal(hits.length, 1, `应拦截 bearer_auth + ${customHeader}`);
    assert.equal(hits[0].line, 1);
    assert.equal(hits[0].fnName, "build_bad_req");
    assert.deepEqual(hits[0].schemes, ["bearer_auth", customHeader]);
  }

  // 2) 拦截手写 Authorization: Bearer 头与 x-api-key 双喷，以及前端 fetch 双头并喷
  const manualAuthRust = [
    "fn send_both(req: reqwest::RequestBuilder, k: &str) -> reqwest::RequestBuilder {",
    '    req.header("Authorization", format!("Bearer {k}")).header("X-Api-Key", k)',
    "}",
  ].join("\n");
  assert.equal(scanFileForDualAuthHeaders("crates/moss-voice/src/bad.rs", manualAuthRust).length, 1);

  const badJs = [
    "export function callUpstream(url, key) {",
    "  return fetch(url, {",
    "    headers: {",
    '      "Authorization": `Bearer ${key}`,',
    '      "x-api-key": key,',
    "    },",
    "  });",
    "}",
  ].join("\n");
  const jsHits = scanFileForDualAuthHeaders("frontend/src/api/badUpstream.js", badJs);
  assert.equal(jsHits.length, 1);
  assert.equal(jsHits[0].fnName, "callUpstream");

  // 3) 白名单显式互斥分支校验：真实 doubao.rs 与 async_upstream.rs 通过，一旦破坏互斥分支立即拦截
  assert.ok("crates/moss-voice-providers/src/doubao.rs" in SINGLE_AUTH_MUTEX_ALLOWLIST);
  const realDoubao = readFileSync(join(REPO_ROOT, "crates/moss-voice-providers/src/doubao.rs"), "utf8");
  assert.deepEqual(
    scanFileForDualAuthHeaders("crates/moss-voice-providers/src/doubao.rs", realDoubao),
    [],
  );

  // 若破坏 doubao.rs 的互斥分支（在 match 外额外塞入 X-Api-Key 或混入 bearer_auth）立即报错
  const brokenDoubao = [
    "pub fn auth_headers(api_key: &str, resource_id: &str) -> Vec<(&'static str, String)> {",
    '    vec![("X-Api-Key", api_key.to_owned()), ("X-Api-Access-Key", api_key.to_owned()), ("X-Api-Resource-Id", resource_id.to_owned())]',
    "}",
  ].join("\n");
  const brokenDoubaoHits = scanFileForDualAuthHeaders(
    "crates/moss-voice-providers/src/doubao.rs",
    brokenDoubao,
  );
  assert.equal(brokenDoubaoHits.length, 1);
  assert.match(brokenDoubaoHits[0].reason, /互斥分支/);

  // 若在 async_upstream.rs 的单一分支或 match 外同时调 bearer_auth 与 x-goog-api-key 立即报错
  const brokenUpstream = [
    "fn apply_protocol_auth(builder: reqwest::RequestBuilder, protocol: ProviderProtocolFamily, key: &str) -> reqwest::RequestBuilder {",
    "    let builder = builder.bearer_auth(key);",
    "    match protocol.auth_header_scheme() {",
    '        AuthHeaderScheme::XGoogApiKey => builder.header("x-goog-api-key", key),',
    "        _ => builder,",
    "    }",
    "}",
  ].join("\n");
  const brokenUpstreamHits = scanFileForDualAuthHeaders(
    "crates/laser-api/src/draw_ai_cloud/async_upstream.rs",
    brokenUpstream,
  );
  assert.equal(brokenUpstreamHits.length, 1);
  assert.equal(brokenUpstreamHits[0].fnName, "apply_protocol_auth");

  // 4) 误报回归用例：同文件不同函数（含泛型生命周期 'a）、注释/cfg(test)、纯脱敏名称表均不误报
  const cleanMultiFnRust = [
    "//! 文档注释示例：req.bearer_auth(k).header(\"x-api-key\", k)",
    "pub fn build_openai<'a>(req: reqwest::RequestBuilder, key: &'a str) -> reqwest::RequestBuilder {",
    "    req.bearer_auth(key)",
    "}",
    "",
    "pub fn build_gemini<'a>(req: reqwest::RequestBuilder, key: &'a str) -> reqwest::RequestBuilder {",
    '    req.header("x-goog-api-key", key)',
    "}",
    "",
    "pub fn is_sensitive_header_name(name: &str) -> bool {",
    '    matches!(name, "x-api-key" | "x-goog-api-key" | "x-api-access-key")',
    "}",
    "",
    "#[cfg(test)]",
    "mod tests {",
    "    fn synthetic_dual(req: reqwest::RequestBuilder, k: &str) -> reqwest::RequestBuilder {",
    '        req.bearer_auth(k).header("x-api-key", k)',
    "    }",
    "}",
  ].join("\n");
  assert.deepEqual(
    scanFileForDualAuthHeaders("crates/laser-api/src/clean_split.rs", cleanMultiFnRust),
    [],
  );
});

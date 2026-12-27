// scripts/find-code.mjs 单元测试：覆盖 5 种路由写法、真实仓库完整性、多词/中文检索、近似建议、--list/--json/--check 与 2s 耗时上限。
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { performance } from "node:perf_hooks";
import { test } from "node:test";

import {
  REPO_ROOT,
  buildCodeIndex,
  parseHttpRoutesFromRust,
  runCli,
  runContractCheck,
} from "../find-code.mjs";

// 共享一次真实仓库完整索引供完整性断言复用；CLI 测试单独测端到端冷启动耗时。
const REAL_INDEX = buildCodeIndex(REPO_ROOT, { includeFrontend: true, includeAllTests: false });

test("路由写法 1：元组匹配（单路径、多方法、a | b 多路径及跨元组 | 分支）", () => {
  const rust = `
    impl ApiService {
      fn route_demo(&self, method: &str, route: &str) -> Option<Vec<u8>> {
        match (method, route) {
          ("GET", "/api/demo/one") => Some(self.handle_one()),
          ("GET" | "POST", "/api/demo/state") => Some(self.handle_state()),
          ("POST", "/api/feedback" | "/api/jev/feedback")
          | ("GET", "/api/feedback/history") => {
            Some(self.handle_feedback())
          }
          _ => None,
        }
      }
    }
  `;
  const routes = parseHttpRoutesFromRust("crates/laser-api/src/routes/demo.rs", rust);
  const keys = routes.map((r) => `${r.method} ${r.path}`);
  assert.deepEqual(keys, [
    "GET /api/demo/one",
    "GET /api/demo/state",
    "POST /api/demo/state",
    "POST /api/feedback",
    "GET /api/feedback/history",
    "POST /api/jev/feedback",
  ]);
});

test("路由写法 2：方法前置守卫（if method != \"POST\" / \"GET\"）后的 match route 与 if route ==", () => {
  const rust = `
    impl ApiService {
      fn route_device(&self, method: &str, route: &str) -> Option<Vec<u8>> {
        if method != "POST" {
          return None;
        }
        match route {
          "/api/safe-action" => Some(self.handle_safe_action()),
          "/api/registration/read-position" | "/api/registration/preview" => {
            Some(self.handle_registration())
          }
          _ => None,
        }
      }
      fn route_preview(&self, method: &str, route: &str) -> Option<Vec<u8>> {
        if method != "GET" {
          return None;
        }
        if route == "/preview" {
          return Some(self.handle_preview_file());
        }
        None
      }
    }
  `;
  const routes = parseHttpRoutesFromRust("crates/laser-api/src/routes/device.rs", rust);
  assert.deepEqual(
    routes.map((r) => `${r.method} ${r.path}`),
    [
      "POST /api/registration/preview",
      "POST /api/registration/read-position",
      "POST /api/safe-action",
      "GET /preview",
    ],
  );
});

test("路由写法 3：直接 if 条件分支（method == && route == 与 if route == 嵌套 match method）", () => {
  const rust = `
    impl ApiService {
      fn route_wire(&self, method: &str, route: &str) -> Option<Vec<u8>> {
        if method == "POST" && route == "/v1/auth/challenge" {
          return Some(self.issue_challenge());
        }
        if route == "/api/ai/providers" {
          return Some(match method {
            "GET" => self.handle_providers_get(),
            "POST" => self.handle_providers_create(),
            _ => Vec::new(),
          });
        }
        None
      }
    }
  `;
  const routes = parseHttpRoutesFromRust("crates/laser-api/src/routes.rs", rust);
  assert.deepEqual(
    routes.map((r) => `${r.method} ${r.path}`),
    ["GET /api/ai/providers", "POST /api/ai/providers", "POST /v1/auth/challenge"],
  );
});

test("路由写法 4：strip_prefix 动态前缀、strip_suffix 后缀、split_once 与动作分发", () => {
  const rust = `
    impl ApiService {
      fn route_dynamic(&self, method: &str, route: &str) -> Option<Vec<u8>> {
        if method == "POST"
          && let Some(action) = route.strip_prefix("/api/bench/run/")
        {
          return Some(self.bench_run_route(action));
        }
        if let Some(rest) = route.strip_prefix("/api/ai/providers/") {
          if rest == "test" {
            if method == "POST" { return Some(self.handle_test()); }
          }
          if let Some(provider_id) = rest.strip_suffix("/models/refresh") {
            if method == "POST" { return Some(self.handle_refresh(provider_id)); }
          }
          if let Some((provider_id, encoded_model_id)) = rest.split_once("/models/") {
            return Some(match method {
              "PUT" => self.handle_upsert(provider_id, encoded_model_id),
              "DELETE" => self.handle_del(provider_id, encoded_model_id),
              _ => Vec::new(),
            });
          }
          if !rest.contains('/') {
            return Some(match method {
              "PUT" => self.handle_update(rest),
              "DELETE" => self.handle_remove(rest),
              _ => Vec::new(),
            });
          }
        }
        if let Some(slot_raw) = route.strip_prefix("/api/ai/slots/") {
          if let Some(slot) = slot_raw.strip_suffix("/test") {
            if method == "POST" { return Some(self.prepare_ai_slot_test(slot)); }
          }
          if method == "PUT" && !slot_raw.contains('/') {
            return Some(self.handle_ai_slot_put(slot_raw));
          }
        }
        let Some(rest) = route.strip_prefix("/v1/approvals/") else {
          return None;
        };
        let (approval_id, action) = match rest.split_once('/') {
          Some((id, act)) if !id.is_empty() => (id, act),
          _ => return None,
        };
        if method != "POST" {
          return None;
        }
        match action {
          "approve" => {
            Some(self.approve_and_execute(approval_id))
          }
          "reject" => {
            Some(self.reject_one(approval_id))
          }
          _ => None,
        }
      }
    }
  `;
  const routes = parseHttpRoutesFromRust("crates/laser-api/src/ai_providers/routes.rs", rust);
  assert.deepEqual(
    routes.map((r) => `${r.method} ${r.path}`),
    [
      "DELETE /api/ai/providers/{id}",
      "PUT /api/ai/providers/{id}",
      "DELETE /api/ai/providers/{id}/models/{model_id}",
      "PUT /api/ai/providers/{id}/models/{model_id}",
      "POST /api/ai/providers/{id}/models/refresh",
      "POST /api/ai/providers/test",
      "PUT /api/ai/slots/{slot}",
      "POST /api/ai/slots/{slot}/test",
      "POST /api/bench/run/{action}",
      "POST /v1/approvals/{id}/approve",
      "POST /v1/approvals/{id}/reject",
    ],
  );

  // 校验 match action / match method 分支行号精确落在各字符串分支行，不偏移到 `match ... {` 或上一分支 `}`
  const rustLines = rust.split("\n");
  const byKey = new Map(routes.map((r) => [`${r.method} ${r.path}`, r]));
  assert.match(rustLines[byKey.get("POST /v1/approvals/{id}/approve").route_line - 1], /"approve"\s*=>/);
  assert.match(rustLines[byKey.get("POST /v1/approvals/{id}/reject").route_line - 1], /"reject"\s*=>/);
  assert.match(rustLines[byKey.get("PUT /api/ai/providers/{id}").route_line - 1], /"PUT"\s*=>/);
  assert.match(rustLines[byKey.get("DELETE /api/ai/providers/{id}").route_line - 1], /"DELETE"\s*=>/);
  assert.match(
    rustLines[byKey.get("PUT /api/ai/providers/{id}/models/{model_id}").route_line - 1],
    /"PUT"\s*=>/,
  );
  assert.match(
    rustLines[byKey.get("DELETE /api/ai/providers/{id}/models/{model_id}").route_line - 1],
    /"DELETE"\s*=>/,
  );
});

test("真实仓库行号零偏移：/v1/approvals/{id}/{approve,reject} 及全部 219 个接口不落到 `}` 或 `match` 头", () => {
  const byName = new Map(REAL_INDEX.entries.map((e) => [e.name, e]));
  const desktopLines = readFileSync(
    join(REPO_ROOT, "crates/laser-api/src/approval/desktop.rs"),
    "utf8",
  ).split(/\r?\n/);

  const approveEntry = byName.get("POST /v1/approvals/{id}/approve");
  const rejectEntry = byName.get("POST /v1/approvals/{id}/reject");
  assert.ok(approveEntry && rejectEntry);
  assert.match(desktopLines[approveEntry.register_line - 1], /"approve"\s*=>\s*\{/);
  assert.match(desktopLines[rejectEntry.register_line - 1], /"reject"\s*=>\s*\{/);
  assert.match(desktopLines[approveEntry.handlers[0].line - 1], /"approve"\s*=>\s*\{|fn\s+approve_and_execute/);
  assert.match(desktopLines[rejectEntry.handlers[0].line - 1], /"reject"\s*=>\s*\{/);

  const fileCache = new Map();
  const lineAt = (rel, lineNo) => {
    if (!fileCache.has(rel)) {
      fileCache.set(rel, readFileSync(join(REPO_ROOT, rel), "utf8").split(/\r?\n/));
    }
    return (fileCache.get(rel)[lineNo - 1] ?? "").trim();
  };

  for (const entry of REAL_INDEX.entries) {
    const regLine = lineAt(entry.register_file, entry.register_line);
    assert.notEqual(regLine, "}", `${entry.name} register_line 误指闭合花括号`);
    assert.doesNotMatch(regLine, /^match\s+[A-Za-z_][A-Za-z0-9_]*\s*\{$/, `${entry.name} register_line 误指 match 头`);
    for (const h of entry.handlers) {
      const hLine = lineAt(h.file, h.line);
      assert.notEqual(hLine, "}", `${entry.name} handler_line 误指闭合花括号`);
      assert.doesNotMatch(hLine, /^match\s+[A-Za-z_][A-Za-z0-9_]*\s*\{$/, `${entry.name} handler_line 误指 match 头`);
    }
  }
});

test("路由写法 5：Axum .route(...) 单方法、链式多方法与跨模块处理器", () => {
  const rust = `
    pub fn build_router() -> Router {
      Router::new()
        .route(
          "/debug/v1/asr/transcribe",
          post(super::ai_test_asr::post_asr_transcribe),
        )
        .route("/xiaozhi/ota/", get(ota_get).post(ota_post))
        .route("/xiaozhi/notify/{file}", axum::routing::get(download))
    }
  `;
  const routes = parseHttpRoutesFromRust("crates/moss-voice-host/src/builtin/ai_test.rs", rust);
  assert.deepEqual(
    routes.map((r) => `${r.method} ${r.path} -> ${r.handler_symbol}`),
    [
      "POST /debug/v1/asr/transcribe -> post_asr_transcribe",
      "GET /xiaozhi/notify/{file} -> download",
      "GET /xiaozhi/ota/ -> ota_get",
      "POST /xiaozhi/ota/ -> ota_post",
    ],
  );
});

test("真实仓库完整性：Tauri 命令数与 generate_handler! 一致，MCP 工具数与 ToolCatalog 一致，核心 HTTP 路由全覆盖", () => {
  // 1. 独立直接解析 generate_handler![...] 条目数核对 Tauri 命令完整性
  const tauriLib = readFileSync(join(REPO_ROOT, "apps/desktop/src-tauri/src/lib.rs"), "utf8");
  const handlerBlock = tauriLib.match(/tauri::generate_handler!\[([\s\S]*?)\]\)/);
  assert.ok(handlerBlock, "应能定位 tauri::generate_handler![...]");
  const expectedTauriNames = handlerBlock[1]
    .split(/\r?\n/)
    .map((line) => line.replace(/\/\/.*$/, "").trim())
    .join(" ")
    .split(",")
    .map((item) => item.trim().split("::").pop())
    .filter(Boolean);

  const indexedTauri = REAL_INDEX.entries.filter((e) => e.kind === "tauri");
  assert.equal(indexedTauri.length, expectedTauriNames.length);
  assert.deepEqual(
    indexedTauri.map((e) => e.name).sort(),
    [...expectedTauriNames].sort(),
  );

  // 2. 独立解析 ToolCatalog (LASER_TOOLS + DESKTOP_TOOLS) 核对 MCP 工具完整性
  const toolsLib = readFileSync(join(REPO_ROOT, "crates/laser-tools/src/lib.rs"), "utf8");
  const laserToolsBlock = toolsLib.match(/const\s+LASER_TOOLS\s*:\s*\[[^\]]+\]\s*=\s*\[([\s\S]*?)\];/);
  const desktopToolsBlock = toolsLib.match(/const\s+DESKTOP_TOOLS\s*:\s*\[[^\]]+\]\s*=\s*\[([\s\S]*?)\];/);
  assert.ok(laserToolsBlock && desktopToolsBlock, "应能定位 LASER_TOOLS 与 DESKTOP_TOOLS");
  const expectedMcpNames = [
    ...[...laserToolsBlock[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]),
    ...[...desktopToolsBlock[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]),
  ];

  const indexedMcp = REAL_INDEX.entries.filter((e) => e.kind === "mcp");
  assert.equal(indexedMcp.length, expectedMcpNames.length);
  assert.deepEqual(indexedMcp.map((e) => e.name), expectedMcpNames);

  // 3. 核对必检 HTTP 路由覆盖（含 /api/camera/mjpeg/* 全套、动态槽位测试、审批与 /debug/v1 语音调试）
  const httpSet = new Set(
    REAL_INDEX.entries.filter((e) => e.kind === "http").map((e) => e.name),
  );
  const requiredHttpRoutes = [
    "POST /api/safe-action",
    "POST /api/workflow",
    "GET /api/camera/mjpeg/settings",
    "POST /api/camera/mjpeg/settings",
    "POST /api/camera/mjpeg/session",
    "POST /api/camera/mjpeg/stop",
    "GET /api/camera/mjpeg/stream",
    "POST /api/camera/mjpeg/stream",
    "POST /api/ai/slots/{slot}/test",
    "POST /v1/approvals/{id}/approve",
    "POST /debug/v1/asr/transcribe",
  ];
  for (const required of requiredHttpRoutes) {
    assert.ok(httpSet.has(required), `缺少必检 HTTP 路由：${required}`);
  }

  // 4. 校验所有条目的文件与行号均真实有效
  const lineCountCache = new Map();
  const countLines = (rel) => {
    if (!lineCountCache.has(rel)) {
      const abs = join(REPO_ROOT, rel);
      assert.ok(existsSync(abs), `引用文件不存在：${rel}`);
      lineCountCache.set(rel, readFileSync(abs, "utf8").split(/\r?\n/).length);
    }
    return lineCountCache.get(rel);
  };

  for (const entry of REAL_INDEX.entries) {
    assert.ok(entry.handlers.length >= 1, `${entry.name} 缺少后端处理函数定位`);
    for (const h of entry.handlers) {
      const maxLine = countLines(h.file);
      assert.ok(h.line >= 1 && h.line <= maxLine, `${h.file}:${h.line} 超出范围 1..${maxLine}`);
    }
    assert.ok(entry.module_agents?.file, `${entry.name} 缺少所属模块 AGENTS.md`);
    countLines(entry.module_agents.file);
    if (entry.contract_doc) {
      const maxDocLine = countLines(entry.contract_doc.file);
      assert.ok(
        entry.contract_doc.line >= 1 && entry.contract_doc.line <= maxDocLine,
        `${entry.contract_doc.file}:${entry.contract_doc.line} 超出范围`,
      );
    }
  }
});

test("CLI 端到端检索：大小写不敏感、多词同时匹配、中文匹配、超 10 条截断说明、无命中近似建议与 2 秒预算", () => {
  const captureCli = (args) => {
    const out = [];
    const err = [];
    const t0 = performance.now();
    const code = runCli(args, {
      rootDir: REPO_ROOT,
      log: (s) => out.push(s),
      error: (s) => err.push(s),
    });
    const elapsedMs = performance.now() - t0;
    return { code, stdout: out.join("\n"), stderr: err.join("\n"), elapsedMs };
  };

  // 1) 大小写不敏感 + JSON 结构完整性 + 单次运行 < 2000 ms
  const safeRes = captureCli(["SAFE-ACTION", "--json"]);
  assert.equal(safeRes.code, 0);
  assert.ok(safeRes.elapsedMs < 2000, `单次运行耗时 ${safeRes.elapsedMs.toFixed(1)} ms 超过 2000 ms`);
  const safeJson = JSON.parse(safeRes.stdout);
  assert.equal(safeJson.results[0].name, "POST /api/safe-action");
  assert.ok(safeJson.results[0].frontend_caller_count >= 1);
  assert.ok(safeJson.results[0].contract_doc.file.endsWith("device-connection-and-actions.md"));
  assert.ok(safeJson.results[0].tests.length <= 5);
  assert.ok(safeJson.results[0].test_count >= safeJson.results[0].tests.length);
  assert.equal(safeJson.results[0].module_agents.file, "crates/laser-api/AGENTS.md");

  // 2) 多词中文匹配（摄像头 + 预览）
  const multiRes = captureCli(["摄像头", "预览", "--json"]);
  assert.equal(multiRes.code, 0);
  const multiJson = JSON.parse(multiRes.stdout);
  assert.ok(multiJson.total >= 1);
  assert.ok(
    multiJson.results.some((r) => r.name.includes("/api/camera/mjpeg/")),
    "多词『摄像头 预览』应命中 /api/camera/mjpeg/* 路由",
  );

  // 3) 超出 10 条时默认只列 10 条并提示剩余数量与缩小范围方法
  const overflowRes = captureCli(["voice_home"]);
  assert.equal(overflowRes.code, 0);
  assert.match(overflowRes.stdout, /显示 10 条/);
  assert.match(overflowRes.stdout, /还有 \d+ 条未显示/);

  // 4) 零命中时给出 3 个最接近的名称
  const typoRes = captureCli(["safe-actoin", "--json"]);
  assert.equal(typoRes.code, 0);
  const typoJson = JSON.parse(typoRes.stdout);
  assert.equal(typoJson.total, 0);
  assert.equal(typoJson.suggestions.length, 3);
  assert.ok(typoJson.suggestions.includes("POST /api/safe-action"));
});

test("CLI --list [http|tauri|mcp|modules] 与 --check 双向契约差异检测", (t) => {
  const out = [];
  assert.equal(
    runCli(["--list", "modules", "--json"], {
      rootDir: REPO_ROOT,
      log: (s) => out.push(s),
    }),
    0,
  );
  const modJson = JSON.parse(out.join("\n"));
  assert.equal(modJson.category, "modules");
  assert.ok(modJson.count >= 25);
  assert.ok(modJson.items.every((m) => m.module && m.description && m.agents_file));

  // 真实仓库 --check 恒退出 0
  const checkOut = [];
  assert.equal(
    runCli(["--check", "--json"], {
      rootDir: REPO_ROOT,
      log: (s) => checkOut.push(s),
    }),
    0,
  );
  const realCheck = JSON.parse(checkOut.join("\n"));
  assert.ok(Array.isArray(realCheck.in_source_not_in_docs));
  assert.ok(Array.isArray(realCheck.in_docs_not_in_source));

  // 构造最小临时仓库，精确校验“源码有文档无”和“文档有源码无”双向检出
  const tmp = mkdtempSync(join(tmpdir(), "moss-find-code-"));
  t.after(() => rmSync(tmp, { recursive: true, force: true }));

  const write = (rel, content) => {
    const abs = join(tmp, rel);
    mkdirSync(join(abs, ".."), { recursive: true });
    writeFileSync(abs, content, "utf8");
  };

  write("Cargo.toml", '[workspace]\nmembers = ["crates/laser-api"]\n');
  write("crates/laser-api/AGENTS.md", "# laser-api\n\n负责 HTTP 路由。\n");
  write(
    "crates/laser-api/src/routes.rs",
    `
      impl ApiService {
        fn route(&self, method: &str, route: &str) -> Option<Vec<u8>> {
          match (method, route) {
            ("GET", "/api/documented") => Some(self.handle_doc()),
            ("POST", "/api/undocumented-in-doc") => Some(self.handle_undoc()),
            _ => None,
          }
        }
        fn handle_doc(&self) -> Vec<u8> { Vec::new() }
        fn handle_undoc(&self) -> Vec<u8> { Vec::new() }
      }
    `,
  );
  write(
    "docs/developer/api-contracts/general.md",
    [
      "# 通用契约",
      "## 2. GET 路由",
      "- `GET /api/documented`：已登记接口",
      "- `POST /api/ghost-only-in-doc`：源码已删除但文档遗留",
    ].join("\n"),
  );

  const tmpIdx = buildCodeIndex(tmp, { includeFrontend: false, includeAllTests: false });
  const diff = runContractCheck(tmpIdx);
  assert.deepEqual(
    diff.in_source_not_in_docs.map((x) => x.name),
    ["POST /api/undocumented-in-doc"],
  );
  assert.deepEqual(
    diff.in_docs_not_in_source.map((x) => x.name),
    ["POST /api/ghost-only-in-doc"],
  );
});

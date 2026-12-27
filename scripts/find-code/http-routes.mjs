// HTTP 路由结构化解析器：覆盖激光 API 与内置语音/调试服务的 5 种 Rust 路由写法并关联处理函数定义。
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  findBalancedBlock,
  lineNumberAt,
  stripRustLineComment,
  toPosixPath,
  walkFiles,
} from "./rust-scan.mjs";

const HTTP_METHODS = new Set(["GET", "POST", "PUT", "DELETE", "PATCH"]);

const NON_HANDLER_FNS = new Set([
  "http_json",
  "http_json_with_headers",
  "http_bytes_wire",
  "http_bytes_wire_with_cache",
  "http_options",
  "failure",
  "success",
  "query_param",
  "parse_json_object",
  "take_or_parse_json_object",
  "parse_strict_json",
  "header_value",
  "strip_identity_fields",
  "with_effective_store",
  "approval_service",
  "mark_launch_rejected_by_approval",
  "effective_material_library",
  "material_library_export_value",
  "camera_error_json",
]);

function isNonHandlerSymbol(fnName) {
  return (
    NON_HANDLER_FNS.has(fnName) ||
    fnName.startsWith("require_") ||
    fnName.startsWith("is_") ||
    fnName.startsWith("check_")
  );
}

function extractHandlerSymbolFromExpr(expr) {
  const clean = expr
    .split(/\r?\n/)
    .map(stripRustLineComment)
    .join(" ");
  for (const m of clean.matchAll(/\bcrate::([A-Za-z0-9_:]+)\s*\(/g)) {
    const last = m[1].split("::").pop();
    if (!isNonHandlerSymbol(last)) return m[1];
  }
  for (const m of clean.matchAll(/\bsuper::([A-Za-z0-9_:]+)\s*\(/g)) {
    const last = m[1].split("::").pop();
    if (!isNonHandlerSymbol(last)) return `super::${m[1]}`;
  }
  for (const m of clean.matchAll(/\bself\.([A-Za-z_][A-Za-z0-9_]*)\s*\(/g)) {
    if (!isNonHandlerSymbol(m[1])) return m[1];
  }
  const freeFn = clean.match(/\b(handle_[A-Za-z0-9_]+)\s*\(/);
  if (freeFn) return freeFn[1];
  return null;
}

function resolveHandlerLocation(symbol, routeFile, routeLine, fnIndex) {
  if (!symbol) {
    return { file: routeFile, line: routeLine, symbol: null, doc: "" };
  }
  const cratePrefix = routeFile.split("/src/")[0];
  const parts = symbol.split("::");
  const fnName = parts[parts.length - 1];
  const modHint = parts.length >= 2 ? parts[parts.length - 2] : null;
  const candidates = fnIndex?.byName.get(fnName) ?? [];
  if (candidates.length === 0) {
    return { file: routeFile, line: routeLine, symbol: fnName, doc: "" };
  }
  const sameFile =
    candidates.find((c) => c.file === routeFile && c.line >= routeLine - 5) ??
    candidates.find((c) => c.file === routeFile);
  if (sameFile && !modHint) {
    return { file: sameFile.file, line: sameFile.line, symbol: fnName, doc: sameFile.doc };
  }
  if (modHint && modHint !== "super" && modHint !== "crate") {
    const hinted = candidates.find(
      (c) =>
        c.file.startsWith(cratePrefix) &&
        (c.file.endsWith(`/${modHint}.rs`) || c.file.endsWith(`/${modHint}/mod.rs`)),
    );
    if (hinted) return { file: hinted.file, line: hinted.line, symbol: fnName, doc: hinted.doc };
  }
  if (sameFile) {
    return { file: sameFile.file, line: sameFile.line, symbol: fnName, doc: sameFile.doc };
  }
  const sameCrate = candidates.find((c) => c.file.startsWith(`${cratePrefix}/`));
  const picked = sameCrate ?? candidates[0];
  return { file: picked.file, line: picked.line, symbol: fnName, doc: picked.doc };
}

function isRoutePathCandidate(p) {
  if (!p || !p.startsWith("/") || p === "/") return false;
  if (p.startsWith("/assets/") || p.startsWith("/vendor/")) return false;
  return (
    p === "/preview" ||
    p.startsWith("/api/") ||
    p.startsWith("/v1/") ||
    p.startsWith("/debug/") ||
    p.startsWith("/xiaozhi/") ||
    p.startsWith("/mcp/")
  );
}

function findEnclosingBraceScopeEnd(text, pos) {
  let depth = 0;
  let inString = false;
  for (let i = pos; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (ch === "\\") i += 1;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') {
      inString = true;
      continue;
    }
    if (ch === "{") depth += 1;
    else if (ch === "}") {
      if (depth === 0) return i;
      depth -= 1;
    }
  }
  return text.length;
}

function normalizeParamName(rawVar) {
  if (!rawVar) return "id";
  if (rawVar === "provider_id" || rawVar === "approval_id" || rawVar === "rest") return "id";
  if (rawVar === "encoded_model_id") return "model_id";
  if (rawVar === "slot_raw") return "slot";
  return rawVar;
}

/**
 * 从单个 Rust 源码文本解析全部 HTTP 路由定义（覆盖 5 种写法）：
 * 1) 元组匹配 `("GET" | "POST", "/api/a" | "/api/b") => ...`
 * 2) 方法前置守卫 `if method != "POST"` 后的 `match route { "/api/..." => ... }` 与 `if route == "/..."`
 * 3) 条件分支 `if method == "POST" && route == "/..."` 或 `if route == "/..." { match method ... }`
 * 4) 前缀/后缀动态参数 `route.strip_prefix("/...")` + `strip_suffix` / `split_once` / 字面量子路由
 * 5) Axum `.route("/...", get(fn_a).post(fn_b))`
 */
export function parseHttpRoutesFromRust(relPath, rawText, fnIndex = null) {
  const normFile = toPosixPath(relPath);
  const cfgIdx = rawText.search(/^\s*#\[cfg\(\s*test\s*\)\]\s*mod\s+/m);
  const prodText = cfgIdx >= 0 ? rawText.slice(0, cfgIdx) : rawText;
  const text = prodText.split(/\r?\n/).map(stripRustLineComment).join("\n");
  const found = [];

  const pushRoute = (method, path, offset, exprText, explicitSymbol = null, priority = 1) => {
    const m = method.toUpperCase();
    if (!HTTP_METHODS.has(m) || !isRoutePathCandidate(path)) return;
    if (/_BODY_LIMIT|\*\s*1024\s*\*\s*1024|Some\(\s*\d+\s*\*\s*1024\s*\)/.test(exprText)) return;
    const routeLine = lineNumberAt(text, offset);
    const sym = explicitSymbol ?? extractHandlerSymbolFromExpr(exprText);
    const resolved = resolveHandlerLocation(sym, normFile, routeLine, fnIndex);
    found.push({
      method: m,
      path,
      route_file: normFile,
      route_line: routeLine,
      handler_file: resolved.file,
      handler_line: resolved.line,
      handler_symbol: resolved.symbol,
      handler_doc: resolved.doc,
      priority,
    });
  };

  // 写法 5：Axum .route("/...", get(...).post(...))
  const axumRe = /\.route\s*\(/g;
  let am;
  while ((am = axumRe.exec(text)) !== null) {
    const openIdx = text.indexOf("(", am.index);
    const callBlock = findBalancedBlock(text, openIdx, "(", ")");
    const pathMatch = callBlock.match(/^\(\s*"([^"]+)"\s*,([\s\S]*)\)$/);
    if (!pathMatch) continue;
    const routePath = pathMatch[1];
    const routerExpr = pathMatch[2];
    const verbRe =
      /(?:^|[^A-Za-z0-9_])(?:axum::routing::)?(get|post|put|delete|patch)\s*\(\s*([A-Za-z0-9_:]+)\s*\)/g;
    let vm;
    while ((vm = verbRe.exec(routerExpr)) !== null) {
      pushRoute(vm[1], routePath, am.index, routerExpr, vm[2], 3);
    }
  }

  // 写法 1：元组 match 分支 ("GET" | "POST", "/api/a" | "/api/b") | ("GET", "/api/c") => ...
  const tupleArmRe =
    /((?:\(\s*"(?:GET|POST|PUT|DELETE|PATCH)"(?:\s*\|\s*"(?:GET|POST|PUT|DELETE|PATCH)")*\s*,\s*"\/[^"]+"(?:\s*\|\s*"\/[^"]+")*\s*\)\s*\|?\s*)+)=>/g;
  let tm;
  while ((tm = tupleArmRe.exec(text)) !== null) {
    const lhs = tm[1];
    const rhsStart = tm.index + tm[0].length;
    const afterArrow = text.slice(rhsStart, rhsStart + 800);
    const trimmedRhs = afterArrow.trimStart();
    const wsDelta = afterArrow.length - trimmedRhs.length;
    const armExpr = trimmedRhs.startsWith("{")
      ? findBalancedBlock(text, rhsStart + wsDelta)
      : afterArrow.split(/,\s*\n/)[0];
    if (armExpr.includes("请通过标准 HTTP 流式通道访问")) continue;
    const pairRe =
      /\(\s*("(?:GET|POST|PUT|DELETE|PATCH)"(?:\s*\|\s*"(?:GET|POST|PUT|DELETE|PATCH)")*)\s*,\s*("\/[^"]+"(?:\s*\|\s*"\/[^"]+")*)\s*\)/g;
    let pm;
    while ((pm = pairRe.exec(lhs)) !== null) {
      const methods = [...pm[1].matchAll(/"([A-Z]+)"/g)].map((x) => x[1]);
      const pathsGroupOffset = pm[0].indexOf(pm[2]);
      for (const pathMatch of pm[2].matchAll(/"(\/[^"]+)"/g)) {
        const p = pathMatch[1];
        for (const method of methods) {
          pushRoute(
            method,
            p,
            tm.index + pm.index + pathsGroupOffset + pathMatch.index,
            armExpr,
            null,
            2,
          );
        }
      }
    }
  }

  // 写法 2：方法前置守卫 if method != "POST" / "GET" 之后的 match route 与 if route == "/..."（严格限制在当前函数体内）
  const guardRe = /if\s+method\s*!=\s*"(GET|POST|PUT|DELETE)"\s*\{\s*return\s+None;\s*\}/g;
  let gm;
  while ((gm = guardRe.exec(text)) !== null) {
    const guardedMethod = gm[1];
    const startAfterGuard = gm.index + gm[0].length;
    const fnEnd = findEnclosingBraceScopeEnd(text, startAfterGuard);
    const scope = text.slice(startAfterGuard, fnEnd);
    const matchRouteIdx = scope.search(/\bmatch\s+route\s*\{/);
    if (matchRouteIdx >= 0) {
      const braceIdx = scope.indexOf("{", matchRouteIdx);
      const matchBlock = findBalancedBlock(scope, braceIdx);
      const pathArmRe = /("\/[^"]+"(?:\s*\|\s*"\/[^"]+")*)\s*=>/g;
      let pam;
      while ((pam = pathArmRe.exec(matchBlock)) !== null) {
        const afterArm = pam.index + pam[0].length;
        const rhsTrim = matchBlock.slice(afterArm, afterArm + 260).trimStart();
        const armExpr = rhsTrim.startsWith("{")
          ? findBalancedBlock(matchBlock, matchBlock.indexOf("{", afterArm))
          : rhsTrim.split(",")[0];
        for (const pathMatch of pam[1].matchAll(/"(\/[^"]+)"/g)) {
          pushRoute(
            guardedMethod,
            pathMatch[1],
            startAfterGuard + braceIdx + pam.index + pathMatch.index,
            armExpr,
            null,
            2,
          );
        }
      }
    }
    const ifRouteRe = /if\s+route\s*==\s*"(\/[^"]+)"\s*\{/g;
    let irm;
    while ((irm = ifRouteRe.exec(scope)) !== null) {
      const bIdx = scope.indexOf("{", irm.index);
      const blk = findBalancedBlock(scope, bIdx);
      pushRoute(guardedMethod, irm[1], startAfterGuard + irm.index, blk, null, 2);
    }
  }

  // 流式摄像头专用入口：if route != "/api/camera/mjpeg/stream" || (method != "POST" && method != "GET")
  const streamGuardRe =
    /if\s+route\s*!=\s*"(\/[^"]+)"\s*\|\|\s*\(\s*method\s*!=\s*"(POST|GET)"\s*&&\s*method\s*!=\s*"(POST|GET)"\s*\)/g;
  let sgm;
  while ((sgm = streamGuardRe.exec(text)) !== null) {
    const sym = fnIndex?.byName.has("run_camera_stream")
      ? "run_camera_stream"
      : "try_prepare_camera_stream";
    pushRoute(sgm[2], sgm[1], sgm.index, sym, sym, 3);
    pushRoute(sgm[3], sgm[1], sgm.index, sym, sym, 3);
  }

  // 写法 3a：if method == "POST" && route == "/..."（或顺序相反）
  const directAndRe =
    /if\s+(?:method\s*==\s*"(GET|POST|PUT|DELETE)"\s*&&\s*route\s*==\s*"(\/[^"]+)"|route\s*==\s*"(\/[^"]+)"\s*&&\s*method\s*==\s*"(GET|POST|PUT|DELETE)")\s*\{/g;
  let dam;
  while ((dam = directAndRe.exec(text)) !== null) {
    const method = dam[1] || dam[4];
    const p = dam[2] || dam[3];
    const blk = findBalancedBlock(text, text.indexOf("{", dam.index));
    pushRoute(method, p, dam.index, blk, null, 2);
  }

  // 写法 3b：if route == "/..." { ... if method == "GET" / match method { ... } }
  const routeFirstRe = /if\s+route\s*==\s*"(\/[^"]+)"\s*\{/g;
  let rfm;
  while ((rfm = routeFirstRe.exec(text)) !== null) {
    const p = rfm[1];
    const blkBraceIdx = text.indexOf("{", rfm.index);
    const blk = findBalancedBlock(text, blkBraceIdx);
    parseMethodsInsideBlock(blk, blkBraceIdx, (method, subExpr, methodOffset) => {
      pushRoute(method, p, methodOffset, subExpr, null, 2);
    });
  }

  // 写法 4：动态前缀 route.strip_prefix("/...")
  parseStripPrefixRoutes(text, pushRoute);

  return dedupeHttpRoutes(found);
}

function parseMethodsInsideBlock(blockText, blockAbsOffset, onMethod) {
  const ifMethodRe = /if\s+method\s*==\s*"(GET|POST|PUT|DELETE)"(?:\s*&&[^{]+)?\s*\{/g;
  let imm;
  while ((imm = ifMethodRe.exec(blockText)) !== null) {
    const sub = findBalancedBlock(blockText, blockText.indexOf("{", imm.index));
    onMethod(imm[1], sub, blockAbsOffset + imm.index);
  }
  const matchMethodIdx = blockText.search(/\bmatch\s+method\s*\{/);
  if (matchMethodIdx >= 0) {
    const mbBraceIdx = blockText.indexOf("{", matchMethodIdx);
    const mb = findBalancedBlock(blockText, mbBraceIdx);
    const armRe = /"(GET|POST|PUT|DELETE)"\s*=>/g;
    let mam;
    while ((mam = armRe.exec(mb)) !== null) {
      const afterArm = mam.index + mam[0].length;
      const rhsTrim = mb.slice(afterArm, afterArm + 240).trimStart();
      const expr = rhsTrim.startsWith("{")
        ? findBalancedBlock(mb, mb.indexOf("{", afterArm))
        : rhsTrim.split(",")[0];
      onMethod(mam[1], expr, blockAbsOffset + mbBraceIdx + mam.index);
    }
  }
}

function parseStripPrefixRoutes(text, pushRoute) {
  const ifStripRe =
    /if\s+(?:method\s*==\s*"(GET|POST|PUT|DELETE)"\s*&&\s*)?let\s+Some\(([A-Za-z_][A-Za-z0-9_]*)\)\s*=\s*route\s*\.strip_prefix\(\s*"(\/[^"]+)"\s*\)\s*\{/g;
  let ism;
  while ((ism = ifStripRe.exec(text)) !== null) {
    const outerMethod = ism[1] || null;
    const varName = ism[2];
    const prefix = ism[3];
    const blkOffset = text.indexOf("{", ism.index);
    const blk = findBalancedBlock(text, blkOffset);

    if (outerMethod && !blk.includes(`${varName} ==`) && !blk.includes(`${varName}.strip_suffix`)) {
      pushRoute(outerMethod, `${prefix}{${normalizeParamName(varName)}}`, ism.index, blk, null, 2);
      continue;
    }

    const eqRe = new RegExp(`if\\s+${varName}\\s*==\\s*"([^"]+)"\\s*\\{`, "g");
    let eqm;
    while ((eqm = eqRe.exec(blk)) !== null) {
      const subBrace = blk.indexOf("{", eqm.index);
      const subBlk = findBalancedBlock(blk, subBrace);
      parseMethodsInsideBlock(subBlk, blkOffset + subBrace, (m, expr) => {
        pushRoute(m, `${prefix}${eqm[1]}`, blkOffset + eqm.index, expr, null, 2);
      });
    }

    const sufRe = new RegExp(
      `if\\s+let\\s+Some\\(([A-Za-z_][A-Za-z0-9_]*)\\)\\s*=\\s*${varName}\\.strip_suffix\\(\\s*"([^"]+)"\\s*\\)\\s*\\{`,
      "g",
    );
    let sfm;
    while ((sfm = sufRe.exec(blk)) !== null) {
      const param = normalizeParamName(sfm[1]);
      const subBrace = blk.indexOf("{", sfm.index);
      const subBlk = findBalancedBlock(blk, subBrace);
      parseMethodsInsideBlock(subBlk, blkOffset + subBrace, (m, expr) => {
        pushRoute(m, `${prefix}{${param}}${sfm[2]}`, blkOffset + sfm.index, expr, null, 2);
      });
    }

    const splitRe = new RegExp(
      `if\\s+let\\s+Some\\(\\(\\s*([A-Za-z_][A-Za-z0-9_]*)\\s*,\\s*([A-Za-z_][A-Za-z0-9_]*)\\s*\\)\\)\\s*=\\s*${varName}\\.split_once\\(\\s*"([^"]+)"\\s*\\)\\s*\\{`,
      "g",
    );
    let spm;
    while ((spm = splitRe.exec(blk)) !== null) {
      const p1 = normalizeParamName(spm[1]);
      const p2 = normalizeParamName(spm[2]);
      const subBrace = blk.indexOf("{", spm.index);
      const subBlk = findBalancedBlock(blk, subBrace);
      parseMethodsInsideBlock(subBlk, blkOffset + subBrace, (m, expr, methodOffset) => {
        pushRoute(m, `${prefix}{${p1}}${spm[3]}{${p2}}`, methodOffset, expr, null, 2);
      });
    }

    const singleSegRe = new RegExp(
      `if\\s+(?:method\\s*==\\s*"(GET|POST|PUT|DELETE)"\\s*&&\\s*)?!${varName}\\.contains\\('/'\\)\\s*\\{`,
      "g",
    );
    let ssm;
    while ((ssm = singleSegRe.exec(blk)) !== null) {
      const param = normalizeParamName(varName);
      const subBrace = blk.indexOf("{", ssm.index);
      const subBlk = findBalancedBlock(blk, subBrace);
      if (ssm[1]) {
        pushRoute(ssm[1], `${prefix}{${param}}`, blkOffset + ssm.index, subBlk, null, 2);
      } else {
        parseMethodsInsideBlock(subBlk, blkOffset + subBrace, (m, expr, methodOffset) => {
          pushRoute(m, `${prefix}{${param}}`, methodOffset, expr, null, 2);
        });
      }
    }
  }

  const letElseRe =
    /let\s+Some\(([A-Za-z_][A-Za-z0-9_]*)\)\s*=\s*route\.strip_prefix\(\s*"(\/[^"]+)"\s*\)\s*else\s*\{/g;
  let lem;
  while ((lem = letElseRe.exec(text)) !== null) {
    const varName = lem[1];
    const prefix = lem[2];
    const tail = text.slice(lem.index, lem.index + 2400);
    const splitMatch = tail.match(
      new RegExp(
        `let\\s+\\(\\s*([A-Za-z_][A-Za-z0-9_]*)\\s*,\\s*([A-Za-z_][A-Za-z0-9_]*)\\s*\\)\\s*=\\s*match\\s+${varName}\\.split_once\\('/'\\)`,
      ),
    );
    if (!splitMatch) continue;
    const idParam = normalizeParamName(splitMatch[1]);
    const actionVar = splitMatch[2];
    const methodGuard = tail.match(/if\s+method\s*!=\s*"(GET|POST|PUT|DELETE)"/);
    const method = methodGuard ? methodGuard[1] : "POST";
    const matchActionIdx = tail.search(new RegExp(`\\bmatch\\s+${actionVar}\\s*\\{`));
    if (matchActionIdx < 0) continue;
    const actionBraceIdx = tail.indexOf("{", matchActionIdx);
    const actionBlk = findBalancedBlock(tail, actionBraceIdx);
    const actArmRe = /"([A-Za-z0-9_-]+)"\s*=>/g;
    let aam;
    while ((aam = actArmRe.exec(actionBlk)) !== null) {
      const afterArm = aam.index + aam[0].length;
      const rhsTrim = actionBlk.slice(afterArm, afterArm + 240).trimStart();
      const armBody = rhsTrim.startsWith("{")
        ? findBalancedBlock(actionBlk, actionBlk.indexOf("{", afterArm))
        : rhsTrim.split(",")[0];
      pushRoute(
        method,
        `${prefix}{${idParam}}/${aam[1]}`,
        lem.index + actionBraceIdx + aam.index,
        armBody,
        null,
        2,
      );
    }
  }
}

function dedupeHttpRoutes(routes) {
  const byKey = new Map();
  for (const r of routes) {
    const key = `${r.method} ${r.path}`;
    const prev = byKey.get(key);
    if (
      !prev ||
      r.priority > prev.priority ||
      (r.priority === prev.priority && !prev.handler_symbol && r.handler_symbol)
    ) {
      byKey.set(key, r);
    }
  }
  return [...byKey.values()].sort((a, b) =>
    a.path === b.path ? a.method.localeCompare(b.method) : a.path.localeCompare(b.path),
  );
}

/** 扫描整个仓库的 HTTP 路由（laser-api + moss-voice-server + moss-voice-host）。 */
export function scanAllHttpRoutes(rootDir, fnIndex) {
  const scanRoots = [
    "crates/laser-api/src",
    "crates/moss-voice-server/src",
    "crates/moss-voice-host/src",
  ];
  const skipFiles = new Set([
    "crates/laser-api/src/access.rs",
    "crates/laser-api/src/process_trace.rs",
  ]);
  const all = [];
  for (const relDir of scanRoots) {
    const files = walkFiles(rootDir, relDir, (rel) => rel.endsWith(".rs"));
    for (const rel of files) {
      if (skipFiles.has(rel)) continue;
      if (/(?:^|\/)(?:tests\/|tests\.rs$|.*_tests\.rs$)/.test(rel)) continue;
      const text = readFileSync(join(rootDir, rel), "utf8");
      if (!text.includes('"/') && !text.includes(".route(")) continue;
      all.push(...parseHttpRoutesFromRust(rel, text, fnIndex));
    }
  }
  return dedupeHttpRoutes(all);
}

#!/usr/bin/env node
// AI 协议唯一真源目录与受控厂商域名静态防漂移门禁：
// 1. 校验 crates/moss-ai-protocol/src/catalog.rs 的 SLOTS（8 槽位 ID + accepted_legacy_protocols + SupportsSingleLayerFallback）
//    与 frontend/src/aiCatalog.js 的 FALLBACK_AI_CATALOG.slots 完全一致；
// 2. 扫描 crates/ 与 frontend/src/，拦截除现存历史合法位置白名单外任何新增硬编码受控厂商官方主机名。
// 用法：node scripts/check-protocol-catalog.mjs
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const RUST_CATALOG_REL_PATH = "crates/moss-ai-protocol/src/catalog.rs";
export const FRONTEND_CATALOG_REL_PATH = "frontend/src/aiCatalog.js";
export const EXPECTED_SLOT_COUNT = 8;

/** 受控厂商官方主机名清单（禁止在 catalog 之外新增散落硬编码）。 */
export const CONTROLLED_VENDOR_HOSTS = Object.freeze([
  "api.deepseek.com",
  "api.moonshot.ai",
  "api.moonshot.cn",
  "open.bigmodel.cn",
  "api.x.ai",
  "api.groq.com",
  "api.siliconflow.com",
  "api.minimax.io",
  "api.minimaxi.com",
  "api.typesafe.ai",
]);

/**
 * 现存历史合法位置精简显式白名单（精确约束到「文件 → 允许的历史主机名集合」）：
 * - 即使在白名单文件内，若新增该文件此前未收录的其他受控厂商域名，同样立即拦截；
 * - 任何新文件出现受控厂商官方主机名一律报错，须统一从 catalog 读取。
 */
export const HISTORICAL_VENDOR_HOST_ALLOWLIST = Object.freeze({
  // Jev 云端直连官方 TypeSafe /v1/models 列表端点（与 LegacyStandalone 兼容链路共用）
  "crates/laser-runtime/src/jev_feedback.rs": Object.freeze({
    hosts: Object.freeze(["api.typesafe.ai"]),
    reason: "Jev 官方 TypeSafe 模型列表端点常量",
  }),
  // 供应商账本落盘一致性与字段校验中针对 TypeSafe 官方源站的人话报错提示
  "crates/laser-runtime/src/provider_registry/storage.rs": Object.freeze({
    hosts: Object.freeze(["api.typesafe.ai"]),
    reason: "账本存储层 TypeSafe 官方源站校验报错文案",
  }),
  // 供应商账本有效请求源站复核中针对 TypeSafe 官方源站的人话报错提示
  "crates/laser-runtime/src/provider_registry/verify.rs": Object.freeze({
    hosts: Object.freeze(["api.typesafe.ai"]),
    reason: "账本请求校验层 TypeSafe 官方源站报错文案",
  }),
  // 前端协议族元数据表（AI_PROVIDER_PROTOCOLS）中 typesafe 协议默认基础地址兜底
  "frontend/src/aiProviders.js": Object.freeze({
    hosts: Object.freeze(["api.typesafe.ai"]),
    reason: "前端协议族元数据 typesafe 默认基础地址兜底",
  }),
  // 画板供应商账本面板中 TypeSafe 源站校验提示与说明文案
  "frontend/src/components/draw/AiProviderRegistryPanel.jsx": Object.freeze({
    hosts: Object.freeze(["api.typesafe.ai"]),
    reason: "画板账本面板 TypeSafe 源站提示文案",
  }),
  // 语音中心 LegacyStandalone 模式下 Jev 端点常量与官方域名校验
  "frontend/src/voiceState/jev.js": Object.freeze({
    hosts: Object.freeze(["api.typesafe.ai"]),
    reason: "语音中心 LegacyStandalone Jev 端点与主机校验",
  }),
  // 语音中心 LegacyStandalone 模式下历史云端预设与域名简称识别（后续统一收口至 catalog）
  "frontend/src/voiceState/sections.js": Object.freeze({
    hosts: Object.freeze([
      "api.deepseek.com",
      "api.groq.com",
      "api.moonshot.ai",
      "api.moonshot.cn",
      "api.typesafe.ai",
      "open.bigmodel.cn",
    ]),
    reason: "语音中心 LegacyStandalone 历史云端预设与域名识别",
  }),
});

const RUST_PROTOCOL_TO_WIRE = Object.freeze({
  OpenRouter: "openrouter",
  TypeSafe: "typesafe",
  OpenAiCompat: "openai_compat",
  DashScope: "dashscope",
  GeminiNative: "gemini_native",
  LocalGateway: "local_gateway",
});

const RUST_POLICY_TO_WIRE = Object.freeze({
  OfficialOrLoopbackOnly: "official_or_loopback_only",
  NoChatOnlyGateway: "no_chat_only_gateway",
  NoTokenPlanCredential: "no_token_plan_credential",
  NoFallback: "no_fallback",
  SupportsSingleLayerFallback: "supports_single_layer_fallback",
});

const SKIPPED_EXACT_FILES = new Set([
  RUST_CATALOG_REL_PATH,
  "crates/moss-ai-protocol/src/url.rs",
  "crates/moss-ai-protocol/src/registry.rs",
  FRONTEND_CATALOG_REL_PATH,
]);

const SCANNED_SOURCE_EXT_RE = /\.(rs|js|jsx|mjs|cjs|ts|tsx|json)$/i;
const RUST_CHAR_LITERAL_STICKY_RE = /'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^'\\\r\n])'/y;
const RUST_IDENT_STICKY_RE = /(?:r#)?([A-Za-z_][A-Za-z0-9_]*)/y;
const CFG_TEST_ATTR_RE = /^cfg\s*\(\s*(?:test|all\s*\([^)]*\btest\b[^)]*\))\s*\)$/;

const QUICK_HOST_PRECHECK_RE =
  /api\\?\.deepseek|api\\?\.moonshot|open\\?\.bigmodel|api\\?\.x\\?\.ai|api\\?\.groq|api\\?\.siliconflow|api\\?\.minimax|api\\?\.typesafe/i;

function buildControlledHostPattern(hosts) {
  const alternatives = hosts.map((host) =>
    host
      .split(".")
      .map((seg) => seg.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
      .join("\\\\?\\."),
  );
  return new RegExp(`(?:^|[^A-Za-z0-9_-])(${alternatives.join("|")})(?=$|[^A-Za-z0-9_-])`, "gi");
}

const CONTROLLED_HOST_RE = buildControlledHostPattern(CONTROLLED_VENDOR_HOSTS);

function normalizeRelPath(relPath) {
  return relPath.replace(/\\/g, "/").replace(/^\.\//, "");
}

/** 判断相对路径是否按门禁规则跳过受控厂商域名扫描（纯函数）。 */
export function shouldSkipDomainScan(relPath) {
  const norm = normalizeRelPath(relPath);
  if (!norm.startsWith("crates/") && !norm.startsWith("frontend/src/")) return true;
  if (!SCANNED_SOURCE_EXT_RE.test(norm)) return true;
  if (norm.startsWith("crates/laser-contracts/")) return true;
  if (SKIPPED_EXACT_FILES.has(norm)) return true;
  if (/(^|\/)(tests|__tests__|benches)\//.test(norm)) return true;
  const base = norm.slice(norm.lastIndexOf("/") + 1);
  if (/\.(test|browser)\.[^/]+$/i.test(base)) return true;
  if (norm.endsWith(".rs") && (base === "tests.rs" || base.endsWith("_tests.rs"))) return true;
  return false;
}

function preserveNewlinesOnly(slice) {
  return slice.replace(/[^\r\n]+/g, " ");
}

function matchRustRawStringOpen(text, index) {
  if (text[index] !== "r") return -1;
  if (index > 0) {
    const prev = text[index - 1];
    if (/[A-Za-z0-9_]/.test(prev)) {
      const isByteOrCStrPrefix =
        (prev === "b" || prev === "c") && (index < 2 || !/[A-Za-z0-9_]/.test(text[index - 2]));
      if (!isByteOrCStrPrefix) return -1;
    }
  }
  let j = index + 1;
  while (text[j] === "#") j += 1;
  return text[j] === '"' ? j - (index + 1) : -1;
}

function scanRustAttributeEnd(text, openBracketIdx) {
  let depth = 1;
  let i = openBracketIdx + 1;
  while (i < text.length && depth > 0) {
    const ch = text[i];
    if (ch === "/" && text[i + 1] === "/") {
      i += 2;
      while (i < text.length && text[i] !== "\n") i += 1;
      continue;
    }
    if (ch === "/" && text[i + 1] === "*") {
      let cDepth = 1;
      i += 2;
      while (i < text.length && cDepth > 0) {
        if (text[i] === "/" && text[i + 1] === "*") {
          cDepth += 1;
          i += 2;
        } else if (text[i] === "*" && text[i + 1] === "/") {
          cDepth -= 1;
          i += 2;
        } else {
          i += 1;
        }
      }
      continue;
    }
    const rawHashes = matchRustRawStringOpen(text, i);
    if (rawHashes >= 0) {
      i += 2 + rawHashes;
      while (i < text.length) {
        if (text[i] === '"') {
          let h = 0;
          while (h < rawHashes && text[i + 1 + h] === "#") h += 1;
          if (h === rawHashes) {
            i += 1 + rawHashes;
            break;
          }
        }
        i += 1;
      }
      continue;
    }
    if (ch === '"') {
      i += 1;
      while (i < text.length) {
        if (text[i] === "\\") {
          i += 2;
          continue;
        }
        if (text[i] === '"') {
          i += 1;
          break;
        }
        i += 1;
      }
      continue;
    }
    if (ch === "[") depth += 1;
    else if (ch === "]") depth -= 1;
    i += 1;
  }
  return i;
}

/**
 * 剥离 Rust 源码中的注释（// 与嵌套块注释）以及 #[cfg(test)] 标注的整个条目，
 * 同时保持原始行号严格一一对应。
 */
export function stripRustCommentsAndCfgTests(text) {
  const chunks = [];
  let i = 0;
  let cfgTest = null;

  const emitCode = (slice) => {
    chunks.push(cfgTest ? preserveNewlinesOnly(slice) : slice);
  };

  while (i < text.length) {
    const ch = text[i];

    // 行注释
    if (ch === "/" && text[i + 1] === "/") {
      let end = i + 2;
      while (end < text.length && text[end] !== "\n") end += 1;
      chunks.push(preserveNewlinesOnly(text.slice(i, end)));
      i = end;
      continue;
    }

    // 嵌套块注释
    if (ch === "/" && text[i + 1] === "*") {
      let depth = 1;
      let end = i + 2;
      while (end < text.length && depth > 0) {
        if (text[end] === "/" && text[end + 1] === "*") {
          depth += 1;
          end += 2;
        } else if (text[end] === "*" && text[end + 1] === "/") {
          depth -= 1;
          end += 2;
        } else {
          end += 1;
        }
      }
      chunks.push(preserveNewlinesOnly(text.slice(i, end)));
      i = end;
      continue;
    }

    // 原始字符串字面量 r#"..."#
    const rawHashes = matchRustRawStringOpen(text, i);
    if (rawHashes >= 0) {
      let end = i + 2 + rawHashes;
      while (end < text.length) {
        if (text[end] === '"') {
          let h = 0;
          while (h < rawHashes && text[end + 1 + h] === "#") h += 1;
          if (h === rawHashes) {
            end += 1 + rawHashes;
            break;
          }
        }
        end += 1;
      }
      emitCode(text.slice(i, end));
      i = end;
      continue;
    }

    // 普通字符串字面量 "..."
    if (ch === '"') {
      let end = i + 1;
      while (end < text.length) {
        if (text[end] === "\\") {
          end += 2;
          continue;
        }
        if (text[end] === '"') {
          end += 1;
          break;
        }
        end += 1;
      }
      emitCode(text.slice(i, end));
      i = end;
      continue;
    }

    // 字符字面量（精确区分生命周期 'a / 'static，用 sticky 正则避免切片拷贝）
    if (ch === "'") {
      RUST_CHAR_LITERAL_STICKY_RE.lastIndex = i;
      const charMatch = RUST_CHAR_LITERAL_STICKY_RE.exec(text);
      if (charMatch) {
        emitCode(charMatch[0]);
        i = RUST_CHAR_LITERAL_STICKY_RE.lastIndex;
        continue;
      }
      emitCode("'");
      i += 1;
      continue;
    }

    // 顶层或条目级 #[...] 属性识别
    if (ch === "#") {
      let k = i + 1;
      while (k < text.length && /\s/.test(text[k])) k += 1;
      if (text[k] === "[") {
        const attrEnd = scanRustAttributeEnd(text, k);
        const attrInner = text.slice(k + 1, attrEnd - 1).trim();
        if (!cfgTest && CFG_TEST_ATTR_RE.test(attrInner)) {
          cfgTest = {
            phase: "attrs_or_kw",
            sawConst: false,
            semiOnly: false,
            commaEnds: false,
            parenBracketDepth: 0,
            braceDepth: 0,
            sawBodyBrace: false,
          };
          chunks.push(preserveNewlinesOnly(text.slice(i, attrEnd)));
          i = attrEnd;
          continue;
        }
        if (cfgTest && cfgTest.phase === "attrs_or_kw" && cfgTest.parenBracketDepth === 0 && cfgTest.braceDepth === 0) {
          chunks.push(preserveNewlinesOnly(text.slice(i, attrEnd)));
          i = attrEnd;
          continue;
        }
      }
    }

    // 正在跳过 #[cfg(test)] 条目：跟踪条目起止边界
    if (cfgTest) {
      if (cfgTest.phase === "attrs_or_kw" && cfgTest.parenBracketDepth === 0 && cfgTest.braceDepth === 0) {
        if (/\s/.test(ch)) {
          chunks.push(ch === "\n" || ch === "\r" ? ch : " ");
          i += 1;
          continue;
        }
        RUST_IDENT_STICKY_RE.lastIndex = i;
        const identMatch = RUST_IDENT_STICKY_RE.exec(text);
        if (identMatch) {
          const full = identMatch[0];
          const word = identMatch[1];
          chunks.push(" ".repeat(full.length));
          i = RUST_IDENT_STICKY_RE.lastIndex;
          if (word === "pub") {
            let p = i;
            while (p < text.length && /\s/.test(text[p])) p += 1;
            if (text[p] === "(") {
              let pDepth = 1;
              p += 1;
              while (p < text.length && pDepth > 0) {
                if (text[p] === "(") pDepth += 1;
                else if (text[p] === ")") pDepth -= 1;
                p += 1;
              }
              chunks.push(preserveNewlinesOnly(text.slice(i, p)));
              i = p;
            }
            continue;
          }
          if (word === "async" || word === "unsafe" || word === "safe" || word === "default" || word === "auto" || word === "extern") {
            continue;
          }
          if (word === "const" && !cfgTest.sawConst) {
            cfgTest.sawConst = true;
            continue;
          }
          if (cfgTest.sawConst) {
            cfgTest.semiOnly = word !== "fn";
            cfgTest.commaEnds = false;
          } else {
            const isItemKw =
              word === "fn"
              || word === "impl"
              || word === "struct"
              || word === "enum"
              || word === "mod"
              || word === "trait"
              || word === "type"
              || word === "use"
              || word === "static"
              || word === "crate"
              || word === "union"
              || word === "macro_rules";
            cfgTest.semiOnly = word === "use" || word === "static" || word === "type" || word === "crate";
            // 非顶层条目关键字（如 struct 字段、初始化字段、enum 变体、match 分支）遇到同层逗号或外层右花括号即结束
            cfgTest.commaEnds = !isItemKw;
          }
          cfgTest.phase = "item";
          continue;
        }
        if (cfgTest.sawConst) {
          cfgTest.semiOnly = true;
          cfgTest.commaEnds = false;
        } else {
          cfgTest.commaEnds = true;
        }
        cfgTest.phase = "item";
      }

      if (ch === "(" || ch === "[") {
        cfgTest.parenBracketDepth += 1;
      } else if (ch === ")" || ch === "]") {
        cfgTest.parenBracketDepth = Math.max(0, cfgTest.parenBracketDepth - 1);
      } else if (ch === "{") {
        if (cfgTest.parenBracketDepth === 0 && cfgTest.braceDepth === 0) {
          cfgTest.sawBodyBrace = true;
        }
        cfgTest.braceDepth += 1;
      } else if (ch === "}") {
        if (cfgTest.braceDepth === 0 && cfgTest.parenBracketDepth === 0) {
          // 遇到外层作用域的收尾右花括号：结束跳过并把该 `}` 原样留给正式代码
          cfgTest = null;
          emitCode("}");
          i += 1;
          continue;
        }
        cfgTest.braceDepth = Math.max(0, cfgTest.braceDepth - 1);
        if (!cfgTest.semiOnly && cfgTest.sawBodyBrace && cfgTest.braceDepth === 0 && cfgTest.parenBracketDepth === 0) {
          chunks.push(" ");
          i += 1;
          cfgTest = null;
          continue;
        }
      } else if (ch === "," && cfgTest.commaEnds && cfgTest.braceDepth === 0 && cfgTest.parenBracketDepth === 0) {
        chunks.push(" ");
        i += 1;
        cfgTest = null;
        continue;
      } else if (ch === ";" && cfgTest.braceDepth === 0 && cfgTest.parenBracketDepth === 0) {
        chunks.push(" ");
        i += 1;
        cfgTest = null;
        continue;
      }

      chunks.push(ch === "\n" || ch === "\r" ? ch : " ");
      i += 1;
      continue;
    }

    // 连续普通代码段批量切片，避免逐字符拼接
    const plainStart = i;
    i += 1;
    while (i < text.length) {
      const c = text[i];
      if (c === "/" || c === '"' || c === "'" || c === "#" || c === "r") break;
      i += 1;
    }
    chunks.push(text.slice(plainStart, i));
  }

  return chunks.join("");
}

/** 剥离 JS/JSX/JSON 文本中的 // 与块注释，保留原始行号与字符串字面量。 */
export function stripJsComments(text) {
  const chunks = [];
  let i = 0;

  while (i < text.length) {
    const ch = text[i];

    if (ch === "\\" && text[i + 1] === "/") {
      chunks.push("\\/");
      i += 2;
      continue;
    }

    if (ch === "/" && text[i + 1] === "/") {
      let end = i + 2;
      while (end < text.length && text[end] !== "\n") end += 1;
      chunks.push(" ");
      i = end;
      continue;
    }

    if (ch === "/" && text[i + 1] === "*") {
      const closeIdx = text.indexOf("*/", i + 2);
      const end = closeIdx >= 0 ? closeIdx + 2 : text.length;
      chunks.push(preserveNewlinesOnly(text.slice(i, end)));
      i = end;
      continue;
    }

    if (ch === "'" || ch === '"' || ch === "`") {
      const end = skipStringLiteral(text, i);
      chunks.push(text.slice(i, end));
      i = end;
      continue;
    }

    const plainStart = i;
    i += 1;
    while (i < text.length) {
      const c = text[i];
      if (c === "/" || c === "\\" || c === "'" || c === '"' || c === "`") break;
      i += 1;
    }
    chunks.push(text.slice(plainStart, i));
  }

  return chunks.join("");
}

function skipStringLiteral(text, index) {
  const quote = text[index];
  let i = index + 1;
  while (i < text.length) {
    if (text[i] === "\\") {
      i += 2;
      continue;
    }
    if (text[i] === quote) return i + 1;
    if ((quote === "'" || quote === '"') && (text[i] === "\n" || text[i] === "\r")) return i + 1;
    i += 1;
  }
  return i;
}

function extractBalanced(text, openIndex, openChar, closeChar) {
  if (text[openIndex] !== openChar) return null;
  let depth = 1;
  let i = openIndex + 1;
  while (i < text.length && depth > 0) {
    const ch = text[i];
    if (ch === '"' || ch === "'" || ch === "`") {
      i = skipStringLiteral(text, i);
      continue;
    }
    if (ch === openChar) depth += 1;
    else if (ch === closeChar) depth -= 1;
    i += 1;
  }
  if (depth !== 0) return null;
  return {
    body: text.slice(openIndex + 1, i - 1),
    endIndex: i,
  };
}

function splitTopLevelCommaItems(body) {
  const items = [];
  let start = 0;
  let brace = 0;
  let bracket = 0;
  let paren = 0;
  let i = 0;
  while (i < body.length) {
    const ch = body[i];
    if (ch === '"' || ch === "'" || ch === "`") {
      i = skipStringLiteral(body, i);
      continue;
    }
    if (ch === "{") brace += 1;
    else if (ch === "}") brace = Math.max(0, brace - 1);
    else if (ch === "[") bracket += 1;
    else if (ch === "]") bracket = Math.max(0, bracket - 1);
    else if (ch === "(") paren += 1;
    else if (ch === ")") paren = Math.max(0, paren - 1);
    else if (ch === "," && brace === 0 && bracket === 0 && paren === 0) {
      const trimmed = body.slice(start, i).trim();
      if (trimmed) items.push(trimmed);
      start = i + 1;
    }
    i += 1;
  }
  const tail = body.slice(start).trim();
  if (tail) items.push(tail);
  return items;
}

function parseRustSlotBody(body, file, violations) {
  const idMatch = body.match(/\bid\s*:\s*"([^"]*)"/);
  if (!idMatch || !idMatch[1]) {
    violations.push({ file, reason: "SlotSpec 缺少有效的 id 字符串字段" });
    return null;
  }
  const id = idMatch[1];

  const protoField = body.match(/\baccepted_legacy_protocols\s*:\s*&\s*\[/);
  if (!protoField) {
    violations.push({ file, reason: `槽位 "${id}" 缺少 accepted_legacy_protocols 字段` });
    return null;
  }
  const protoOpen = protoField.index + protoField[0].length - 1;
  const protoBlock = extractBalanced(body, protoOpen, "[", "]");
  if (!protoBlock) {
    violations.push({ file, reason: `槽位 "${id}" 的 accepted_legacy_protocols 括号未闭合` });
    return null;
  }
  const acceptedLegacyProtocols = [];
  for (const rawItem of splitTopLevelCommaItems(protoBlock.body)) {
    const m = rawItem.match(/^(?:ProviderProtocolFamily::)?([A-Za-z0-9_]+)$/);
    const wire = m ? RUST_PROTOCOL_TO_WIRE[m[1]] : null;
    if (!wire) {
      violations.push({
        file,
        reason: `槽位 "${id}" 含未识别的协议族枚举项 "${rawItem}"`,
      });
    } else {
      acceptedLegacyProtocols.push(wire);
    }
  }

  const policyField = body.match(/\bpolicies\s*:\s*&\s*\[/);
  if (!policyField) {
    violations.push({ file, reason: `槽位 "${id}" 缺少 policies 字段` });
    return null;
  }
  const policyOpen = policyField.index + policyField[0].length - 1;
  const policyBlock = extractBalanced(body, policyOpen, "[", "]");
  if (!policyBlock) {
    violations.push({ file, reason: `槽位 "${id}" 的 policies 括号未闭合` });
    return null;
  }
  const policies = [];
  for (const rawItem of splitTopLevelCommaItems(policyBlock.body)) {
    const m = rawItem.match(/^(?:SlotPolicy::)?([A-Za-z0-9_]+)$/);
    const wire = m ? RUST_POLICY_TO_WIRE[m[1]] : null;
    if (!wire) {
      violations.push({
        file,
        reason: `槽位 "${id}" 含未识别的策略枚举项 "${rawItem}"`,
      });
    } else {
      policies.push(wire);
    }
  }

  if (policies.includes("supports_single_layer_fallback") && policies.includes("no_fallback")) {
    violations.push({
      file,
      reason: `槽位 "${id}" 的 policies 同时包含 SupportsSingleLayerFallback 与 NoFallback`,
    });
  }

  return {
    id,
    acceptedLegacyProtocols,
    supportsFallback: policies.includes("supports_single_layer_fallback") && !policies.includes("no_fallback"),
  };
}

/** 解析后端 crates/moss-ai-protocol/src/catalog.rs 中的 SLOTS 定义（纯函数）。 */
export function parseRustCatalogSlots(rustText, file = RUST_CATALOG_REL_PATH) {
  const violations = [];
  const cleaned = stripRustCommentsAndCfgTests(rustText);

  const slotConsts = new Map();
  const constRe = /\b(?:pub\s+)?const\s+([A-Z0-9_]+)\s*:\s*SlotSpec\s*=\s*SlotSpec\s*\{/g;
  let m;
  while ((m = constRe.exec(cleaned)) !== null) {
    const braceIdx = m.index + m[0].length - 1;
    const extracted = extractBalanced(cleaned, braceIdx, "{", "}");
    if (extracted) {
      slotConsts.set(m[1], extracted.body);
    }
  }

  const slotsDecl = cleaned.match(
    /\b(?:pub\s+)?const\s+SLOTS\s*:\s*&(?:'static\s+)?\[\s*SlotSpec(?:\s*;\s*\d+)?\s*\]\s*=\s*&\s*\[/,
  );
  if (!slotsDecl) {
    violations.push({ file, reason: "无法解析 pub const SLOTS: &[SlotSpec] 定义" });
    return { slots: [], violations };
  }
  const bracketOpen = slotsDecl.index + slotsDecl[0].length - 1;
  const slotsArray = extractBalanced(cleaned, bracketOpen, "[", "]");
  if (!slotsArray) {
    violations.push({ file, reason: "SLOTS 数组括号未闭合" });
    return { slots: [], violations };
  }

  const slots = [];
  for (const item of splitTopLevelCommaItems(slotsArray.body)) {
    const inlineMatch = item.match(/^SlotSpec\s*\{/);
    if (inlineMatch) {
      const inlineBody = extractBalanced(item, inlineMatch[0].length - 1, "{", "}");
      if (!inlineBody) {
        violations.push({ file, reason: "SLOTS 内联 SlotSpec 括号未闭合" });
        continue;
      }
      const parsed = parseRustSlotBody(inlineBody.body, file, violations);
      if (parsed) slots.push(parsed);
      continue;
    }
    const constBody = slotConsts.get(item);
    if (constBody === undefined) {
      violations.push({ file, reason: `SLOTS 引用了未解析到的 SlotSpec 常量 "${item}"` });
      continue;
    }
    const parsed = parseRustSlotBody(constBody, file, violations);
    if (parsed) slots.push(parsed);
  }

  return { slots, violations };
}

function findTopLevelJsProperty(objBody, propName) {
  let brace = 0;
  let bracket = 0;
  let paren = 0;
  let i = 0;
  while (i < objBody.length) {
    const ch = objBody[i];
    if (ch === '"' || ch === "'" || ch === "`") {
      const nextIdx = skipStringLiteral(objBody, i);
      if (brace === 0 && bracket === 0 && paren === 0 && (ch === '"' || ch === "'")) {
        const key = objBody.slice(i + 1, nextIdx - 1);
        let k = nextIdx;
        while (k < objBody.length && /\s/.test(objBody[k])) k += 1;
        if (key === propName && objBody[k] === ":") {
          return k + 1;
        }
      }
      i = nextIdx;
      continue;
    }
    if (ch === "{") brace += 1;
    else if (ch === "}") brace = Math.max(0, brace - 1);
    else if (ch === "[") bracket += 1;
    else if (ch === "]") bracket = Math.max(0, bracket - 1);
    else if (ch === "(") paren += 1;
    else if (ch === ")") paren = Math.max(0, paren - 1);
    else if (brace === 0 && bracket === 0 && paren === 0 && /[A-Za-z_$]/.test(ch)) {
      const prev = i > 0 ? objBody[i - 1] : "";
      if (!/[A-Za-z0-9_$.]/.test(prev)) {
        let end = i + 1;
        while (end < objBody.length && /[A-Za-z0-9_$]/.test(objBody[end])) end += 1;
        const ident = objBody.slice(i, end);
        let k = end;
        while (k < objBody.length && /\s/.test(objBody[k])) k += 1;
        if (ident === propName && objBody[k] === ":") {
          return k + 1;
        }
        i = end;
        continue;
      }
    }
    i += 1;
  }
  return -1;
}

function findNextUnquotedChar(text, startIdx, targetChar) {
  let i = startIdx;
  while (i < text.length) {
    const ch = text[i];
    if (ch === '"' || ch === "'" || ch === "`") {
      i = skipStringLiteral(text, i);
      continue;
    }
    if (ch === targetChar) return i;
    i += 1;
  }
  return -1;
}

function parseJsStringArrayProp(slotObjBody, propName, slotLabel, file, violations) {
  const valStart = findTopLevelJsProperty(slotObjBody, propName);
  if (valStart < 0) {
    violations.push({ file, reason: `FALLBACK_AI_CATALOG 槽位 ${slotLabel} 缺少 ${propName} 字段` });
    return null;
  }
  const openBracket = findNextUnquotedChar(slotObjBody, valStart, "[");
  if (openBracket < 0) {
    violations.push({ file, reason: `FALLBACK_AI_CATALOG 槽位 ${slotLabel} 的 ${propName} 不是数组` });
    return null;
  }
  const arr = extractBalanced(slotObjBody, openBracket, "[", "]");
  if (!arr) {
    violations.push({ file, reason: `FALLBACK_AI_CATALOG 槽位 ${slotLabel} 的 ${propName} 数组未闭合` });
    return null;
  }
  const values = [];
  for (const item of splitTopLevelCommaItems(arr.body)) {
    const m = item.match(/^(?:"([^"\\]*)"|'([^'\\]*)')$/);
    if (!m) {
      violations.push({
        file,
        reason: `FALLBACK_AI_CATALOG 槽位 ${slotLabel} 的 ${propName} 含非字符串字面量项 "${item}"`,
      });
    } else {
      values.push(m[1] ?? m[2]);
    }
  }
  return values;
}

/** 解析前端 frontend/src/aiCatalog.js 中的 FALLBACK_AI_CATALOG.slots 定义（纯函数）。 */
export function parseFrontendFallbackSlots(jsText, file = FRONTEND_CATALOG_REL_PATH) {
  const violations = [];
  const cleaned = stripJsComments(jsText);

  const declMatch = cleaned.match(/\bFALLBACK_AI_CATALOG\s*=/);
  if (!declMatch) {
    violations.push({ file, reason: "无法找到 FALLBACK_AI_CATALOG 定义" });
    return { slots: [], violations };
  }
  const catalogBrace = findNextUnquotedChar(cleaned, declMatch.index + declMatch[0].length, "{");
  if (catalogBrace < 0) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG 缺少对象字面量" });
    return { slots: [], violations };
  }
  const catalogObj = extractBalanced(cleaned, catalogBrace, "{", "}");
  if (!catalogObj) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG 对象字面量未闭合" });
    return { slots: [], violations };
  }

  const slotsValIdx = findTopLevelJsProperty(catalogObj.body, "slots");
  if (slotsValIdx < 0) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG 缺少顶层 slots 字段" });
    return { slots: [], violations };
  }
  const slotsBracket = findNextUnquotedChar(catalogObj.body, slotsValIdx, "[");
  if (slotsBracket < 0) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG.slots 不是数组字面量" });
    return { slots: [], violations };
  }
  const slotsArr = extractBalanced(catalogObj.body, slotsBracket, "[", "]");
  if (!slotsArr) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG.slots 数组未闭合" });
    return { slots: [], violations };
  }

  const slots = [];
  for (const item of splitTopLevelCommaItems(slotsArr.body)) {
    const openBrace = findNextUnquotedChar(item, 0, "{");
    if (openBrace < 0) {
      violations.push({ file, reason: `FALLBACK_AI_CATALOG.slots 含非对象条目 "${item}"` });
      continue;
    }
    const slotObj = extractBalanced(item, openBrace, "{", "}");
    if (!slotObj) {
      violations.push({ file, reason: "FALLBACK_AI_CATALOG.slots 条目对象未闭合" });
      continue;
    }
    const idValIdx = findTopLevelJsProperty(slotObj.body, "id");
    if (idValIdx < 0) {
      violations.push({ file, reason: "FALLBACK_AI_CATALOG.slots 条目缺少 id 字段" });
      continue;
    }
    const idSlice = slotObj.body.slice(idValIdx).trimStart();
    const idMatch = idSlice.match(/^(?:"([^"\\]+)"|'([^'\\]+)')/);
    if (!idMatch) {
      violations.push({ file, reason: "FALLBACK_AI_CATALOG.slots 条目 id 须为非空字符串字面量" });
      continue;
    }
    const id = idMatch[1] ?? idMatch[2];
    const acceptedLegacyProtocols = parseJsStringArrayProp(
      slotObj.body,
      "accepted_legacy_protocols",
      `"${id}"`,
      file,
      violations,
    );
    const policies = parseJsStringArrayProp(slotObj.body, "policies", `"${id}"`, file, violations);
    if (!acceptedLegacyProtocols || !policies) continue;

    if (policies.includes("supports_single_layer_fallback") && policies.includes("no_fallback")) {
      violations.push({
        file,
        reason: `FALLBACK_AI_CATALOG 槽位 "${id}" 的 policies 同时包含 supports_single_layer_fallback 与 no_fallback`,
      });
    }

    slots.push({
      id,
      acceptedLegacyProtocols,
      supportsFallback:
        policies.includes("supports_single_layer_fallback") && !policies.includes("no_fallback"),
    });
  }

  return { slots, violations };
}

/** 校验前后端 8 槽位协议矩阵（槽位 ID 集合、accepted_legacy_protocols 集合与 SupportsSingleLayerFallback）完全一致。 */
export function checkSlotMatrixConsistency(
  rustText,
  jsText,
  { rustFile = RUST_CATALOG_REL_PATH, jsFile = FRONTEND_CATALOG_REL_PATH } = {},
) {
  const rustParsed = parseRustCatalogSlots(rustText, rustFile);
  const jsParsed = parseFrontendFallbackSlots(jsText, jsFile);
  const violations = [...rustParsed.violations, ...jsParsed.violations];
  if (violations.length > 0) return violations;

  if (rustParsed.slots.length !== EXPECTED_SLOT_COUNT) {
    violations.push({
      file: rustFile,
      reason: `SLOTS 槽位数须为 ${EXPECTED_SLOT_COUNT}，当前解析为 ${rustParsed.slots.length}`,
    });
  }

  const rustById = new Map();
  for (const s of rustParsed.slots) {
    if (rustById.has(s.id)) {
      violations.push({ file: rustFile, reason: `SLOTS 存在重复槽位 ID "${s.id}"` });
    }
    rustById.set(s.id, s);
  }

  const jsById = new Map();
  for (const s of jsParsed.slots) {
    if (jsById.has(s.id)) {
      violations.push({ file: jsFile, reason: `FALLBACK_AI_CATALOG.slots 存在重复槽位 ID "${s.id}"` });
    }
    jsById.set(s.id, s);
  }

  for (const id of rustById.keys()) {
    if (!jsById.has(id)) {
      violations.push({
        file: jsFile,
        reason: `FALLBACK_AI_CATALOG.slots 缺少后端槽位 "${id}"（须与 ${rustFile} 保持同步）`,
      });
    }
  }

  for (const id of jsById.keys()) {
    if (!rustById.has(id)) {
      violations.push({
        file: jsFile,
        reason: `FALLBACK_AI_CATALOG.slots 存在后端未定义的槽位 "${id}"（须以 ${rustFile} 为唯一真源）`,
      });
    }
  }

  for (const [id, rustSlot] of rustById.entries()) {
    const jsSlot = jsById.get(id);
    if (!jsSlot) continue;

    const rustProtoSet = new Set(rustSlot.acceptedLegacyProtocols);
    const jsProtoSet = new Set(jsSlot.acceptedLegacyProtocols);
    if (rustProtoSet.size !== rustSlot.acceptedLegacyProtocols.length) {
      violations.push({
        file: rustFile,
        reason: `槽位 "${id}" 的 accepted_legacy_protocols 含有重复协议项`,
      });
    }
    if (jsProtoSet.size !== jsSlot.acceptedLegacyProtocols.length) {
      violations.push({
        file: jsFile,
        reason: `槽位 "${id}" 的 accepted_legacy_protocols 含有重复协议项`,
      });
    }

    const sameProtoSet =
      rustProtoSet.size === jsProtoSet.size && [...rustProtoSet].every((p) => jsProtoSet.has(p));
    if (!sameProtoSet) {
      violations.push({
        file: jsFile,
        reason: `槽位 "${id}" 的 accepted_legacy_protocols 前后端不一致：catalog.rs=[${rustSlot.acceptedLegacyProtocols.join(", ")}]，aiCatalog.js=[${jsSlot.acceptedLegacyProtocols.join(", ")}]`,
      });
    }

    if (rustSlot.supportsFallback !== jsSlot.supportsFallback) {
      violations.push({
        file: jsFile,
        reason: `槽位 "${id}" 的 SupportsSingleLayerFallback 标志前后端不一致：catalog.rs=${rustSlot.supportsFallback}，aiCatalog.js=${jsSlot.supportsFallback}`,
      });
    }
  }

  return violations;
}

/** 扫描单个源码文件中的受控厂商官方主机名（自动剥离注释与 Rust #[cfg(test)] 测试块，纯函数）。 */
export function scanFileForVendorHosts(
  relPath,
  text,
  { allowlist = HISTORICAL_VENDOR_HOST_ALLOWLIST } = {},
) {
  const norm = normalizeRelPath(relPath);
  if (shouldSkipDomainScan(norm)) return [];
  if (!QUICK_HOST_PRECHECK_RE.test(text)) return [];

  const cleaned = norm.endsWith(".rs")
    ? stripRustCommentsAndCfgTests(text)
    : stripJsComments(text);

  const allowedEntry = allowlist[norm];
  const allowedHosts = allowedEntry ? new Set(allowedEntry.hosts.map((h) => h.toLowerCase())) : null;

  const violations = [];
  const lines = cleaned.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (!QUICK_HOST_PRECHECK_RE.test(line)) continue;
    CONTROLLED_HOST_RE.lastIndex = 0;
    let m;
    while ((m = CONTROLLED_HOST_RE.exec(line)) !== null) {
      const canonicalHost = m[1].replace(/\\/g, "").toLowerCase();
      if (allowedHosts && allowedHosts.has(canonicalHost)) continue;
      violations.push({
        file: norm,
        line: i + 1,
        host: canonicalHost,
        reason: `检测到硬编码受控厂商官方主机名 "${canonicalHost}"；禁止在业务代码中新增散落厂商域名，请统一从 catalog（${RUST_CATALOG_REL_PATH} 或 GET /api/ai-providers/catalog / ${FRONTEND_CATALOG_REL_PATH}）读取`,
      });
    }
  }

  return violations;
}

function collectCandidateFiles(root, relDir, out) {
  const absDir = join(root, relDir);
  if (!existsSync(absDir)) return;
  const entries = readdirSync(absDir, { withFileTypes: true }).sort((a, b) =>
    a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
  );
  for (const ent of entries) {
    const relPath = `${relDir}/${ent.name}`;
    if (ent.isDirectory()) {
      if (
        ent.name === "tests" ||
        ent.name === "__tests__" ||
        ent.name === "benches" ||
        ent.name === "node_modules" ||
        ent.name === "dist" ||
        ent.name === "target" ||
        relPath === "crates/laser-contracts"
      ) {
        continue;
      }
      collectCandidateFiles(root, relPath, out);
    } else if (ent.isFile() && !shouldSkipDomainScan(relPath)) {
      out.push(relPath);
    }
  }
}

/** 扫描工作区 crates/ 与 frontend/src/ 的受控厂商域名散落情况。 */
export function checkVendorHostDrift({
  root = REPO_ROOT,
  allowlist = HISTORICAL_VENDOR_HOST_ALLOWLIST,
} = {}) {
  const candidates = [];
  collectCandidateFiles(root, "crates", candidates);
  collectCandidateFiles(root, "frontend/src", candidates);

  const violations = [];
  for (const relPath of candidates) {
    const text = readFileSync(join(root, relPath), "utf8");
    violations.push(...scanFileForVendorHosts(relPath, text, { allowlist }));
  }
  return violations;
}

/** 执行完整 AI 协议目录与受控厂商域名防漂移门禁检查。 */
export function checkProtocolCatalog({
  root = REPO_ROOT,
  allowlist = HISTORICAL_VENDOR_HOST_ALLOWLIST,
} = {}) {
  const violations = [];
  const rustAbs = join(root, RUST_CATALOG_REL_PATH);
  const jsAbs = join(root, FRONTEND_CATALOG_REL_PATH);

  if (!existsSync(rustAbs)) {
    violations.push({ file: RUST_CATALOG_REL_PATH, reason: "缺少后端唯一真源目录文件" });
  }
  if (!existsSync(jsAbs)) {
    violations.push({ file: FRONTEND_CATALOG_REL_PATH, reason: "缺少前端兜底目录文件" });
  }
  if (violations.length === 0) {
    const rustText = readFileSync(rustAbs, "utf8");
    const jsText = readFileSync(jsAbs, "utf8");
    violations.push(...checkSlotMatrixConsistency(rustText, jsText));
  }

  violations.push(...checkVendorHostDrift({ root, allowlist }));
  return violations;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const violations = checkProtocolCatalog();
  if (violations.length === 0) {
    console.log("AI 协议目录与受控域名检查通过");
  } else {
    for (const v of violations) {
      const loc = v.line ? `${v.file}:${v.line}` : v.file;
      console.error(`✗ ${loc}：${v.reason}`);
    }
    process.exitCode = 1;
  }
}

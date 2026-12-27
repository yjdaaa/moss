#!/usr/bin/env node
// AI 协议唯一真源目录、鉴权方案确定性、单鉴权头反双喷与受控厂商域名静态防漂移门禁：
// 1. 校验 crates/moss-ai-protocol/src/catalog.rs 的 SLOTS（8 槽位 ID + accepted_legacy_protocols + SupportsSingleLayerFallback）
//    与 frontend/src/aiCatalog.js 的 FALLBACK_AI_CATALOG.slots 完全一致；
// 2. 校验 catalog.rs 的 VENDORS 与 frontend/src/aiCatalog.js 的 FALLBACK_AI_CATALOG.vendors 中 auth_scheme 由协议族唯一确定；
// 3. 扫描 crates/ 与 frontend/src/，拦截同一请求构建函数内混用 bearer_auth( / Authorization 与 x-api-key / xi-api-key / x-goog-api-key / x-api-access-key
//    或同时喷多个密钥请求头（doubao.rs 与 async_upstream.rs 白名单函数强制校验显式互斥分支）；
// 4. 扫描 crates/ 与 frontend/src/，拦截除现存历史合法位置白名单外任何新增硬编码受控厂商官方主机名。
// 用法：node scripts/check-protocol-catalog.mjs
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const RUST_CATALOG_REL_PATH = "crates/moss-ai-protocol/src/catalog.rs";
export const FRONTEND_CATALOG_REL_PATH = "frontend/src/shared/ai/aiCatalog.js";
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
  "frontend/src/shared/ai/aiProviders.js": Object.freeze({
    hosts: Object.freeze(["api.typesafe.ai"]),
    reason: "前端协议族元数据 typesafe 默认基础地址兜底",
  }),
  // 画板供应商账本面板中 TypeSafe 源站校验提示与说明文案
  "frontend/src/components/draw/AiProviderRegistryPanel.jsx": Object.freeze({
    hosts: Object.freeze(["api.typesafe.ai"]),
    reason: "画板账本面板 TypeSafe 源站提示文案",
  }),
  // 预设匹配与纯对话网关识别
  "frontend/src/voiceState/sections.js": Object.freeze({
    hosts: Object.freeze([
      "api.deepseek.com",
      "api.groq.com",
      "api.moonshot.ai",
      "api.moonshot.cn",
      "open.bigmodel.cn",
    ]),
    reason: "语音预设匹配与纯对话网关识别",
  }),
});

export const RUST_PROTOCOL_TO_WIRE = Object.freeze({
  OpenRouter: "openrouter",
  TypeSafe: "typesafe",
  OpenAiCompat: "openai_compat",
  DashScope: "dashscope",
  GeminiNative: "gemini_native",
  LocalGateway: "local_gateway",
  DoubaoWs: "doubao_ws",
  EdgeTts: "edge_tts",
  GptSovits: "gpt_sovits",
  Deepgram: "deepgram",
  FishAudio: "fish_audio",
  ElevenLabs: "elevenlabs",
  AssemblyAi: "assemblyai",
});

/** 协议族 → 唯一合法鉴权头方案映射（严禁任一厂商条目偏离协议族唯一鉴权头或留空）。 */
export const PROTOCOL_TO_AUTH_SCHEME = Object.freeze({
  openrouter: "authorization_bearer",
  typesafe: "authorization_bearer",
  openai_compat: "authorization_bearer",
  dashscope: "authorization_bearer",
  gemini_native: "x_goog_api_key",
  local_gateway: "authorization_bearer",
  doubao_ws: "doubao_api_key_or_pair",
  edge_tts: "none",
  gpt_sovits: "authorization_bearer",
  deepgram: "authorization_token",
  fish_audio: "authorization_bearer",
  elevenlabs: "xi_api_key",
  assemblyai: "authorization_raw",
});

const RUST_AUTH_SCHEME_TO_WIRE = Object.freeze({
  AuthorizationBearer: "authorization_bearer",
  AuthorizationToken: "authorization_token",
  AuthorizationRaw: "authorization_raw",
  XiApiKey: "xi_api_key",
  XGoogApiKey: "x_goog_api_key",
  DoubaoApiKeyOrPair: "doubao_api_key_or_pair",
  None: "none",
});

/**
 * 单鉴权头互斥分发白名单：
 * - 仅允许在唯一鉴权分发点通过显式互斥 match 分支处理不同鉴权头，且每个分支最多只允许出现 1 种鉴权头、match 之外 0 种；
 * - 其余任何业务函数一律禁止同时出现两种鉴权头方案。
 */
export const SINGLE_AUTH_MUTEX_ALLOWLIST = Object.freeze({
  "crates/moss-voice-providers/src/doubao.rs": Object.freeze({
    functions: Object.freeze(["auth_headers"]),
    allowedSchemes: Object.freeze(["x-api-key", "x-api-access-key"]),
    requiredFunction: "auth_headers",
    scrutineePattern: /\bsplit_once\s*\(\s*':'\s*\)/,
    reason: "豆包单框密钥按纯数字 APPID:Token 与新版 API Key 显式互斥生成请求头",
  }),
  "crates/laser-api/src/draw_ai_cloud/async_upstream.rs": Object.freeze({
    functions: null,
    allowedSchemes: Object.freeze(["bearer_auth", "x-goog-api-key"]),
    requiredFunction: null,
    scrutineePattern: /\b(?:auth_scheme|auth_header_scheme|protocol)\b/,
    reason: "HTTP 上游唯一 AuthHeaderScheme 互斥鉴权分发点",
  }),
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

function parseRustVendorBody(body, file, violations) {
  const idMatch = body.match(/\bid\s*:\s*"([^"]*)"/);
  if (!idMatch || !idMatch[1]) {
    violations.push({ file, reason: "VendorSpec 缺少有效的 id 字符串字段" });
    return null;
  }
  const id = idMatch[1];

  const protoMatch = body.match(/\blegacy_protocol\s*:\s*([^,\n}]+)/);
  if (!protoMatch) {
    violations.push({ file, reason: `厂商 "${id}" 缺少 legacy_protocol 字段` });
    return null;
  }
  const protoRhs = protoMatch[1].trim();
  let legacyProtocol = null;
  if (!/^(?:Option::)?None$/.test(protoRhs)) {
    const someProto = protoRhs.match(
      /^(?:Option::)?Some\s*\(\s*(?:ProviderProtocolFamily::)?([A-Za-z0-9_]+)\s*\)$/,
    );
    const wire = someProto ? RUST_PROTOCOL_TO_WIRE[someProto[1]] : null;
    if (!wire) {
      violations.push({
        file,
        reason: `厂商 "${id}" 含未识别的 legacy_protocol "${protoRhs}"`,
      });
      return null;
    }
    legacyProtocol = wire;
  }

  const authMatch = body.match(/\bauth_scheme\s*:\s*([^,\n}]+)/);
  if (!authMatch) {
    violations.push({ file, reason: `厂商 "${id}" 缺少 auth_scheme 字段` });
    return null;
  }
  const authRhs = authMatch[1].trim();
  let authScheme = null;
  if (!/^(?:Option::)?None$/.test(authRhs)) {
    const someAuth = authRhs.match(
      /^(?:Option::)?Some\s*\(\s*(?:AuthHeaderScheme::)?([A-Za-z0-9_]+)\s*\)$/,
    );
    const wire = someAuth ? RUST_AUTH_SCHEME_TO_WIRE[someAuth[1]] : null;
    if (!wire) {
      violations.push({
        file,
        reason: `厂商 "${id}" 含未识别的 auth_scheme "${authRhs}"`,
      });
      return null;
    }
    authScheme = wire;
  }

  return { id, legacyProtocol, authScheme };
}

/** 解析后端 crates/moss-ai-protocol/src/catalog.rs 中的 VENDORS 鉴权定义（纯函数）。 */
export function parseRustCatalogVendors(rustText, file = RUST_CATALOG_REL_PATH) {
  const violations = [];
  const cleaned = stripRustCommentsAndCfgTests(rustText);

  const vendorConsts = new Map();
  const constRe = /\b(?:pub\s+)?const\s+([A-Z0-9_]+)\s*:\s*VendorSpec\s*=\s*VendorSpec\s*\{/g;
  let m;
  while ((m = constRe.exec(cleaned)) !== null) {
    const braceIdx = m.index + m[0].length - 1;
    const extracted = extractBalanced(cleaned, braceIdx, "{", "}");
    if (extracted) {
      vendorConsts.set(m[1], extracted.body);
    }
  }

  const vendorsDecl = cleaned.match(
    /\b(?:pub\s+)?const\s+VENDORS\s*:\s*&(?:'static\s+)?\[\s*VendorSpec(?:\s*;\s*\d+)?\s*\]\s*=\s*&\s*\[/,
  );
  if (!vendorsDecl) {
    violations.push({ file, reason: "无法解析 pub const VENDORS: &[VendorSpec] 定义" });
    return { vendors: [], violations };
  }
  const bracketOpen = vendorsDecl.index + vendorsDecl[0].length - 1;
  const vendorsArray = extractBalanced(cleaned, bracketOpen, "[", "]");
  if (!vendorsArray) {
    violations.push({ file, reason: "VENDORS 数组括号未闭合" });
    return { vendors: [], violations };
  }

  const vendors = [];
  for (const item of splitTopLevelCommaItems(vendorsArray.body)) {
    const inlineMatch = item.match(/^VendorSpec\s*\{/);
    if (inlineMatch) {
      const inlineBody = extractBalanced(item, inlineMatch[0].length - 1, "{", "}");
      if (!inlineBody) {
        violations.push({ file, reason: "VENDORS 内联 VendorSpec 括号未闭合" });
        continue;
      }
      const parsed = parseRustVendorBody(inlineBody.body, file, violations);
      if (parsed) vendors.push(parsed);
      continue;
    }
    const constBody = vendorConsts.get(item);
    if (constBody === undefined) {
      violations.push({ file, reason: `VENDORS 引用了未解析到的 VendorSpec 常量 "${item}"` });
      continue;
    }
    const parsed = parseRustVendorBody(constBody, file, violations);
    if (parsed) vendors.push(parsed);
  }

  return { vendors, violations };
}

function parseJsNullableStringProp(objBody, propName, ownerLabel, file, violations) {
  const valStart = findTopLevelJsProperty(objBody, propName);
  if (valStart < 0) {
    violations.push({ file, reason: `FALLBACK_AI_CATALOG 厂商 ${ownerLabel} 缺少 ${propName} 字段` });
    return { ok: false, value: null };
  }
  const slice = objBody.slice(valStart).trimStart();
  if (/^null(?=$|[\s,}])/.test(slice)) {
    return { ok: true, value: null };
  }
  const strMatch = slice.match(/^(?:"([^"\\]*)"|'([^'\\]*)')/);
  if (!strMatch) {
    violations.push({
      file,
      reason: `FALLBACK_AI_CATALOG 厂商 ${ownerLabel} 的 ${propName} 须为字符串字面量或 null`,
    });
    return { ok: false, value: null };
  }
  return { ok: true, value: strMatch[1] ?? strMatch[2] };
}

/** 解析前端 frontend/src/aiCatalog.js 中的 FALLBACK_AI_CATALOG.vendors 鉴权定义（纯函数）。 */
export function parseFrontendFallbackVendors(jsText, file = FRONTEND_CATALOG_REL_PATH) {
  const violations = [];
  const cleaned = stripJsComments(jsText);

  const declMatch = cleaned.match(/\bFALLBACK_AI_CATALOG\s*=/);
  if (!declMatch) {
    violations.push({ file, reason: "无法找到 FALLBACK_AI_CATALOG 定义" });
    return { vendors: [], violations };
  }
  const catalogBrace = findNextUnquotedChar(cleaned, declMatch.index + declMatch[0].length, "{");
  if (catalogBrace < 0) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG 缺少对象字面量" });
    return { vendors: [], violations };
  }
  const catalogObj = extractBalanced(cleaned, catalogBrace, "{", "}");
  if (!catalogObj) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG 对象字面量未闭合" });
    return { vendors: [], violations };
  }

  const vendorsValIdx = findTopLevelJsProperty(catalogObj.body, "vendors");
  if (vendorsValIdx < 0) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG 缺少顶层 vendors 字段" });
    return { vendors: [], violations };
  }
  const vendorsBracket = findNextUnquotedChar(catalogObj.body, vendorsValIdx, "[");
  if (vendorsBracket < 0) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG.vendors 不是数组字面量" });
    return { vendors: [], violations };
  }
  const vendorsArr = extractBalanced(catalogObj.body, vendorsBracket, "[", "]");
  if (!vendorsArr) {
    violations.push({ file, reason: "FALLBACK_AI_CATALOG.vendors 数组未闭合" });
    return { vendors: [], violations };
  }

  const vendors = [];
  for (const item of splitTopLevelCommaItems(vendorsArr.body)) {
    const openBrace = findNextUnquotedChar(item, 0, "{");
    if (openBrace < 0) {
      violations.push({ file, reason: `FALLBACK_AI_CATALOG.vendors 含非对象条目 "${item}"` });
      continue;
    }
    const vendorObj = extractBalanced(item, openBrace, "{", "}");
    if (!vendorObj) {
      violations.push({ file, reason: "FALLBACK_AI_CATALOG.vendors 条目对象未闭合" });
      continue;
    }
    const idRes = parseJsNullableStringProp(vendorObj.body, "id", "<unknown>", file, violations);
    if (!idRes.ok || !idRes.value) {
      if (idRes.ok) {
        violations.push({ file, reason: "FALLBACK_AI_CATALOG.vendors 条目 id 不能为空" });
      }
      continue;
    }
    const id = idRes.value;
    const protoRes = parseJsNullableStringProp(
      vendorObj.body,
      "legacy_protocol",
      `"${id}"`,
      file,
      violations,
    );
    const authRes = parseJsNullableStringProp(
      vendorObj.body,
      "auth_scheme",
      `"${id}"`,
      file,
      violations,
    );
    if (!protoRes.ok || !authRes.ok) continue;
    vendors.push({
      id,
      legacyProtocol: protoRes.value,
      authScheme: authRes.value,
    });
  }

  return { vendors, violations };
}

/** 校验前后端厂商目录的 auth_scheme 唯一确定性（由 legacy_protocol 1:1 唯一决定，严禁悬空、双方案或前后端漂移）。 */
export function checkCatalogAuthSchemeDeterminism(
  rustText,
  jsText,
  { rustFile = RUST_CATALOG_REL_PATH, jsFile = FRONTEND_CATALOG_REL_PATH } = {},
) {
  const rustParsed = parseRustCatalogVendors(rustText, rustFile);
  const jsParsed = parseFrontendFallbackVendors(jsText, jsFile);
  const violations = [...rustParsed.violations, ...jsParsed.violations];
  if (violations.length > 0) return violations;

  const rustById = new Map();
  for (const v of rustParsed.vendors) {
    if (rustById.has(v.id)) {
      violations.push({ file: rustFile, reason: `VENDORS 存在重复厂商 ID "${v.id}"` });
    }
    rustById.set(v.id, v);
    if (v.legacyProtocol !== null) {
      const expected = PROTOCOL_TO_AUTH_SCHEME[v.legacyProtocol];
      if (!expected) {
        violations.push({
          file: rustFile,
          reason: `厂商 "${v.id}" 使用了未登记唯一鉴权头映射的协议 "${v.legacyProtocol}"`,
        });
      } else if (v.authScheme !== expected) {
        violations.push({
          file: rustFile,
          reason: `厂商 "${v.id}"（协议 ${v.legacyProtocol}）的 auth_scheme 须唯一确定为 "${expected}"，实际为 ${v.authScheme === null ? "None" : `"${v.authScheme}"`}`,
        });
      }
    } else if (v.authScheme !== null) {
      violations.push({
        file: rustFile,
        reason: `无账本协议的内置引擎 "${v.id}" 的 auth_scheme 须为 None，实际为 "${v.authScheme}"`,
      });
    }
  }

  const jsSeen = new Set();
  for (const v of jsParsed.vendors) {
    if (jsSeen.has(v.id)) {
      violations.push({ file: jsFile, reason: `FALLBACK_AI_CATALOG.vendors 存在重复厂商 ID "${v.id}"` });
    }
    jsSeen.add(v.id);
    if (v.legacyProtocol !== null) {
      const expected = PROTOCOL_TO_AUTH_SCHEME[v.legacyProtocol];
      if (!expected) {
        violations.push({
          file: jsFile,
          reason: `FALLBACK_AI_CATALOG 厂商 "${v.id}" 使用了未知协议 "${v.legacyProtocol}"`,
        });
      } else if (v.authScheme !== expected) {
        violations.push({
          file: jsFile,
          reason: `FALLBACK_AI_CATALOG 厂商 "${v.id}"（协议 ${v.legacyProtocol}）的 auth_scheme 须唯一确定为 "${expected}"，实际为 ${v.authScheme === null ? "null" : `"${v.authScheme}"`}`,
        });
      }
    } else if (v.authScheme !== null) {
      violations.push({
        file: jsFile,
        reason: `FALLBACK_AI_CATALOG 无协议厂商 "${v.id}" 的 auth_scheme 须为 null，实际为 "${v.authScheme}"`,
      });
    }

    const rustVendor = rustById.get(v.id);
    if (!rustVendor) {
      violations.push({
        file: jsFile,
        reason: `FALLBACK_AI_CATALOG.vendors 存在后端未定义的厂商 "${v.id}"`,
      });
      continue;
    }
    if (rustVendor.legacyProtocol !== v.legacyProtocol || rustVendor.authScheme !== v.authScheme) {
      violations.push({
        file: jsFile,
        reason: `厂商 "${v.id}" 的协议/鉴权头前后端不一致：catalog.rs=(${rustVendor.legacyProtocol ?? "None"}, ${rustVendor.authScheme ?? "None"})，aiCatalog.js=(${v.legacyProtocol ?? "null"}, ${v.authScheme ?? "null"})`,
      });
    }
  }

  return violations;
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

const QUICK_AUTH_HEADER_PRECHECK_RE = /x-api-key|xi-api-key|x-goog-api-key|x-api-access-key/i;

const BEARER_AUTH_EMIT_RE =
  /\bbearer_auth\s*\(|(?:\.\s*(?:header|insert|append|set)\s*\(\s*(?:["']authorization["']|(?:[A-Za-z0-9_]+::)*AUTHORIZATION\b))|(?:(?:["']authorization["']|\bauthorization)\s*:\s*(?:`Bearer\b|["']Bearer\b))/i;
const X_API_KEY_LITERAL_RE = /["']x-api-key["']/i;
const XI_API_KEY_LITERAL_RE = /["']xi-api-key["']/i;
const X_GOOG_API_KEY_LITERAL_RE = /["']x-goog-api-key["']/i;
const X_API_ACCESS_KEY_LITERAL_RE = /["']x-api-access-key["']/i;
const REQUEST_BUILDER_CONTEXT_RE =
  /\bbearer_auth\s*\(|\.\s*header\s*\(|\bheaders(?:_mut)?\b|\bHeaderMap\b|\bHeaderValue\b|\binto_client_request\b|\bfetch\s*\(|\bnew\s+Headers\b|\bRequestBuilder\b|\bvec!\s*\[\s*\(\s*["']x-(?:api|goog)-/i;

function countLinesUpTo(text, index) {
  let line = 1;
  for (let i = 0; i < index && i < text.length; i += 1) {
    if (text[i] === "\n") line += 1;
  }
  return line;
}

function skipRustStringOrChar(text, index) {
  const rawHashes = matchRustRawStringOpen(text, index);
  if (rawHashes >= 0) {
    let end = index + 2 + rawHashes;
    while (end < text.length) {
      if (text[end] === '"') {
        let h = 0;
        while (h < rawHashes && text[end + 1 + h] === "#") h += 1;
        if (h === rawHashes) return end + 1 + rawHashes;
      }
      end += 1;
    }
    return end;
  }
  if (text[index] === '"') {
    let end = index + 1;
    while (end < text.length) {
      if (text[end] === "\\") {
        end += 2;
        continue;
      }
      if (text[end] === '"') return end + 1;
      end += 1;
    }
    return end;
  }
  if (text[index] === "'") {
    RUST_CHAR_LITERAL_STICKY_RE.lastIndex = index;
    if (RUST_CHAR_LITERAL_STICKY_RE.exec(text)) {
      return RUST_CHAR_LITERAL_STICKY_RE.lastIndex;
    }
    return index + 1;
  }
  return -1;
}

function extractBalancedRust(text, openIndex, openChar, closeChar) {
  if (text[openIndex] !== openChar) return null;
  let depth = 1;
  let i = openIndex + 1;
  while (i < text.length && depth > 0) {
    const skipped = skipRustStringOrChar(text, i);
    if (skipped > i) {
      i = skipped;
      continue;
    }
    const ch = text[i];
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

function extractRustFunctions(cleaned) {
  const fns = [];
  let i = 0;
  while (i < cleaned.length) {
    const skipped = skipRustStringOrChar(cleaned, i);
    if (skipped > i) {
      i = skipped;
      continue;
    }
    if (
      cleaned[i] === "f" &&
      cleaned[i + 1] === "n" &&
      (i === 0 || !/[A-Za-z0-9_]/.test(cleaned[i - 1])) &&
      /\s/.test(cleaned[i + 2] || "")
    ) {
      let k = i + 2;
      while (k < cleaned.length && /\s/.test(cleaned[k])) k += 1;
      RUST_IDENT_STICKY_RE.lastIndex = k;
      const identMatch = RUST_IDENT_STICKY_RE.exec(cleaned);
      if (identMatch) {
        const fnName = identMatch[1];
        let p = RUST_IDENT_STICKY_RE.lastIndex;
        while (p < cleaned.length && /\s/.test(cleaned[p])) p += 1;
        if (cleaned[p] === "<") {
          let angle = 1;
          p += 1;
          while (p < cleaned.length && angle > 0) {
            const sk = skipRustStringOrChar(cleaned, p);
            if (sk > p) {
              p = sk;
              continue;
            }
            if ((cleaned[p] === "-" || cleaned[p] === "=") && cleaned[p + 1] === ">") {
              p += 2;
              continue;
            }
            if (cleaned[p] === "<") angle += 1;
            else if (cleaned[p] === ">") angle -= 1;
            p += 1;
          }
          while (p < cleaned.length && /\s/.test(cleaned[p])) p += 1;
        }
        if (cleaned[p] === "(") {
          const params = extractBalancedRust(cleaned, p, "(", ")");
          if (params) {
            let s = params.endIndex;
            let paren = 0;
            let bracket = 0;
            let angle = 0;
            let bodyOpen = -1;
            while (s < cleaned.length) {
              const sk = skipRustStringOrChar(cleaned, s);
              if (sk > s) {
                s = sk;
                continue;
              }
              const ch = cleaned[s];
              if ((ch === "-" || ch === "=") && cleaned[s + 1] === ">") {
                s += 2;
                continue;
              }
              if (ch === "(") paren += 1;
              else if (ch === ")") paren = Math.max(0, paren - 1);
              else if (ch === "[") bracket += 1;
              else if (ch === "]") bracket = Math.max(0, bracket - 1);
              else if (ch === "<" && paren === 0 && bracket === 0) angle += 1;
              else if (ch === ">" && paren === 0 && bracket === 0 && angle > 0) angle -= 1;
              else if (paren === 0 && bracket === 0 && angle === 0) {
                if (ch === ";") break;
                if (ch === "{") {
                  bodyOpen = s;
                  break;
                }
              }
              s += 1;
            }
            if (bodyOpen >= 0) {
              const bodyBlock = extractBalancedRust(cleaned, bodyOpen, "{", "}");
              if (bodyBlock) {
                fns.push({
                  name: fnName,
                  startIndex: i,
                  bodyOpenIndex: bodyOpen,
                  bodyEndIndex: bodyBlock.endIndex,
                  line: countLinesUpTo(cleaned, i),
                });
              }
            }
          }
        }
      }
    }
    i += 1;
  }

  return fns.map((fn, idx) => {
    const bodyStart = fn.bodyOpenIndex + 1;
    const bodyClose = fn.bodyEndIndex - 1;
    const pieces = [];
    let cursor = bodyStart;
    for (let j = idx + 1; j < fns.length; j += 1) {
      const inner = fns[j];
      if (inner.startIndex >= bodyClose) break;
      if (inner.startIndex >= cursor && inner.bodyEndIndex <= bodyClose) {
        pieces.push(cleaned.slice(cursor, inner.startIndex));
        pieces.push(preserveNewlinesOnly(cleaned.slice(inner.startIndex, inner.bodyEndIndex)));
        cursor = inner.bodyEndIndex;
      }
    }
    pieces.push(cleaned.slice(cursor, bodyClose));
    return {
      name: fn.name,
      line: fn.line,
      ownBody: pieces.join(""),
    };
  });
}

function extractJsFunctions(cleaned) {
  const fns = [];
  let i = 0;
  while (i < cleaned.length) {
    const ch = cleaned[i];
    if (ch === '"' || ch === "'" || ch === "`") {
      i = skipStringLiteral(cleaned, i);
      continue;
    }
    if (
      cleaned.startsWith("function", i) &&
      (i === 0 || !/[A-Za-z0-9_$]/.test(cleaned[i - 1])) &&
      !/[A-Za-z0-9_$]/.test(cleaned[i + 8] || "")
    ) {
      let k = i + 8;
      while (k < cleaned.length && (/\s/.test(cleaned[k]) || cleaned[k] === "*")) k += 1;
      let fnName = "<anonymous>";
      if (/[A-Za-z_$]/.test(cleaned[k] || "")) {
        const start = k;
        while (k < cleaned.length && /[A-Za-z0-9_$]/.test(cleaned[k])) k += 1;
        fnName = cleaned.slice(start, k);
      }
      while (k < cleaned.length && /\s/.test(cleaned[k])) k += 1;
      if (cleaned[k] === "(") {
        const params = extractBalanced(cleaned, k, "(", ")");
        if (params) {
          let b = params.endIndex;
          while (b < cleaned.length && /\s/.test(cleaned[b])) b += 1;
          if (cleaned[b] === "{") {
            const body = extractBalanced(cleaned, b, "{", "}");
            if (body) {
              fns.push({
                name: fnName,
                startIndex: i,
                bodyOpenIndex: b,
                bodyEndIndex: body.endIndex,
                line: countLinesUpTo(cleaned, i),
              });
            }
          }
        }
      }
    } else if (cleaned[i] === "=" && cleaned[i + 1] === ">") {
      let b = i + 2;
      while (b < cleaned.length && /\s/.test(cleaned[b])) b += 1;
      if (cleaned[b] === "{") {
        const body = extractBalanced(cleaned, b, "{", "}");
        if (body) {
          fns.push({
            name: "<arrow>",
            startIndex: i,
            bodyOpenIndex: b,
            bodyEndIndex: body.endIndex,
            line: countLinesUpTo(cleaned, i),
          });
        }
      }
    }
    i += 1;
  }

  if (fns.length === 0) {
    return [{ name: "<module>", line: 1, ownBody: cleaned }];
  }

  return fns.map((fn, idx) => {
    const bodyStart = fn.bodyOpenIndex + 1;
    const bodyClose = fn.bodyEndIndex - 1;
    const pieces = [];
    let cursor = bodyStart;
    for (let j = idx + 1; j < fns.length; j += 1) {
      const inner = fns[j];
      if (inner.startIndex >= bodyClose) break;
      if (inner.startIndex >= cursor && inner.bodyEndIndex <= bodyClose) {
        pieces.push(cleaned.slice(cursor, inner.startIndex));
        pieces.push(preserveNewlinesOnly(cleaned.slice(inner.startIndex, inner.bodyEndIndex)));
        cursor = inner.bodyEndIndex;
      }
    }
    pieces.push(cleaned.slice(cursor, bodyClose));
    return {
      name: fn.name,
      line: fn.line,
      ownBody: pieces.join(""),
    };
  });
}

function detectAuthSchemesInCode(code) {
  const schemes = [];
  if (BEARER_AUTH_EMIT_RE.test(code)) schemes.push("bearer_auth");
  if (X_API_KEY_LITERAL_RE.test(code)) schemes.push("x-api-key");
  if (XI_API_KEY_LITERAL_RE.test(code)) schemes.push("xi-api-key");
  if (X_GOOG_API_KEY_LITERAL_RE.test(code)) schemes.push("x-goog-api-key");
  if (X_API_ACCESS_KEY_LITERAL_RE.test(code)) schemes.push("x-api-access-key");
  return schemes;
}

function splitRustMatchArms(matchBody) {
  const arms = [];
  let brace = 0;
  let bracket = 0;
  let paren = 0;
  let i = 0;
  let armStart = 0;
  while (i < matchBody.length) {
    const skipped = skipRustStringOrChar(matchBody, i);
    if (skipped > i) {
      i = skipped;
      continue;
    }
    const ch = matchBody[i];
    if (ch === "{") brace += 1;
    else if (ch === "}") brace = Math.max(0, brace - 1);
    else if (ch === "[") bracket += 1;
    else if (ch === "]") bracket = Math.max(0, bracket - 1);
    else if (ch === "(") paren += 1;
    else if (ch === ")") paren = Math.max(0, paren - 1);
    else if (
      brace === 0 &&
      bracket === 0 &&
      paren === 0 &&
      ch === "=" &&
      matchBody[i + 1] === ">"
    ) {
      let rhs = i + 2;
      while (rhs < matchBody.length && /\s/.test(matchBody[rhs])) rhs += 1;
      if (matchBody[rhs] === "{") {
        const block = extractBalancedRust(matchBody, rhs, "{", "}");
        if (!block) return null;
        let after = block.endIndex;
        while (after < matchBody.length && /\s/.test(matchBody[after])) after += 1;
        if (matchBody[after] === ",") after += 1;
        arms.push(matchBody.slice(armStart, after));
        armStart = after;
        i = after;
        continue;
      }
      let exprIdx = rhs;
      while (exprIdx < matchBody.length) {
        const sk = skipRustStringOrChar(matchBody, exprIdx);
        if (sk > exprIdx) {
          exprIdx = sk;
          continue;
        }
        const c = matchBody[exprIdx];
        if (c === "{") brace += 1;
        else if (c === "}") brace = Math.max(0, brace - 1);
        else if (c === "[") bracket += 1;
        else if (c === "]") bracket = Math.max(0, bracket - 1);
        else if (c === "(") paren += 1;
        else if (c === ")") paren = Math.max(0, paren - 1);
        else if (c === "," && brace === 0 && bracket === 0 && paren === 0) {
          arms.push(matchBody.slice(armStart, exprIdx + 1));
          armStart = exprIdx + 1;
          exprIdx += 1;
          break;
        }
        exprIdx += 1;
      }
      i = exprIdx;
      continue;
    }
    i += 1;
  }
  const tail = matchBody.slice(armStart).trim();
  if (tail) arms.push(tail);
  return arms;
}

function verifyRustExclusiveMatchInFn(fnBody, scrutineePattern) {
  let i = 0;
  while (i < fnBody.length) {
    const skipped = skipRustStringOrChar(fnBody, i);
    if (skipped > i) {
      i = skipped;
      continue;
    }
    if (
      fnBody.startsWith("match", i) &&
      (i === 0 || !/[A-Za-z0-9_]/.test(fnBody[i - 1])) &&
      /\s/.test(fnBody[i + 5] || "")
    ) {
      let s = i + 5;
      let paren = 0;
      let bracket = 0;
      let matchBrace = -1;
      while (s < fnBody.length) {
        const sk = skipRustStringOrChar(fnBody, s);
        if (sk > s) {
          s = sk;
          continue;
        }
        const c = fnBody[s];
        if (c === "(") paren += 1;
        else if (c === ")") paren = Math.max(0, paren - 1);
        else if (c === "[") bracket += 1;
        else if (c === "]") bracket = Math.max(0, bracket - 1);
        else if (c === "{" && paren === 0 && bracket === 0) {
          matchBrace = s;
          break;
        } else if (c === ";" && paren === 0 && bracket === 0) {
          break;
        }
        s += 1;
      }
      if (matchBrace >= 0) {
        const scrutinee = fnBody.slice(i + 5, matchBrace).trim();
        const block = extractBalancedRust(fnBody, matchBrace, "{", "}");
        if (block && (!scrutineePattern || scrutineePattern.test(scrutinee))) {
          const outside = `${fnBody.slice(0, i)} ${fnBody.slice(block.endIndex)}`;
          if (detectAuthSchemesInCode(outside).length === 0) {
            const arms = splitRustMatchArms(block.body);
            if (arms && arms.length >= 2) {
              const allArmsSingle = arms.every((arm) => detectAuthSchemesInCode(arm).length <= 1);
              const distinctAcrossArms = new Set(
                arms.flatMap((arm) => detectAuthSchemesInCode(arm)),
              );
              if (allArmsSingle && distinctAcrossArms.size >= 2) {
                return true;
              }
            }
          }
        }
      }
    }
    i += 1;
  }
  return false;
}

export function shouldSkipAuthHeaderScan(relPath) {
  const norm = normalizeRelPath(relPath);
  if (norm.endsWith(".json")) return true;
  return shouldSkipDomainScan(norm);
}

/**
 * 扫描单个源码文件中的双鉴权头并喷违规（纯函数）：
 * - 禁止同一请求构建函数内同时出现 `bearer_auth(`（或写 Authorization: Bearer）与 `x-api-key` / `x-goog-api-key` / `x-api-access-key`，
 *   或同时构造多种自定义密钥请求头；
 * - 白名单文件（如 `doubao.rs` 与 `async_upstream.rs`）强制校验显式互斥 match 分支（每个分支至多 1 种鉴权头，match 外 0 种）。
 */
export function scanFileForDualAuthHeaders(
  relPath,
  text,
  { allowlist = SINGLE_AUTH_MUTEX_ALLOWLIST } = {},
) {
  const norm = normalizeRelPath(relPath);
  if (shouldSkipAuthHeaderScan(norm)) return [];

  const allowEntry = allowlist[norm] || null;
  if (!allowEntry?.requiredFunction && !QUICK_AUTH_HEADER_PRECHECK_RE.test(text)) {
    return [];
  }

  const isRust = norm.endsWith(".rs");
  const cleaned = isRust ? stripRustCommentsAndCfgTests(text) : stripJsComments(text);
  const fns = isRust ? extractRustFunctions(cleaned) : extractJsFunctions(cleaned);
  const violations = [];

  if (allowEntry?.requiredFunction && isRust) {
    const targetFn = fns.find((f) => f.name === allowEntry.requiredFunction);
    if (!targetFn) {
      violations.push({
        file: norm,
        line: 1,
        reason: `白名单文件缺少必需的互斥鉴权函数 "${allowEntry.requiredFunction}"`,
      });
    } else {
      const schemes = detectAuthSchemesInCode(targetFn.ownBody);
      const allowedSet = new Set(allowEntry.allowedSchemes || []);
      const hasDisallowed = schemes.some((s) => !allowedSet.has(s));
      const mutexOk =
        !hasDisallowed &&
        schemes.length >= 2 &&
        verifyRustExclusiveMatchInFn(targetFn.ownBody, allowEntry.scrutineePattern);
      if (!mutexOk) {
        violations.push({
          file: norm,
          line: targetFn.line,
          fnName: targetFn.name,
          schemes,
          reason: `白名单鉴权函数 "${targetFn.name}" 破坏了显式互斥分支不变量（仅允许 [${[...allowedSet].join(", ")}] 在互斥 match 分支内各自独立出现，实际检测到 [${schemes.join(", ")}]）`,
        });
      }
    }
  }

  for (const fn of fns) {
    if (allowEntry?.requiredFunction && fn.name === allowEntry.requiredFunction) {
      continue;
    }
    const schemes = detectAuthSchemesInCode(fn.ownBody);
    if (schemes.length < 2) continue;
    if (!REQUEST_BUILDER_CONTEXT_RE.test(fn.ownBody)) continue;

    if (allowEntry && isRust) {
      const fnAllowed =
        allowEntry.functions === null ||
        (Array.isArray(allowEntry.functions) && allowEntry.functions.includes(fn.name));
      const allowedSet = new Set(allowEntry.allowedSchemes || []);
      const onlyAllowedSchemes = schemes.every((s) => allowedSet.has(s));
      if (
        fnAllowed &&
        onlyAllowedSchemes &&
        verifyRustExclusiveMatchInFn(fn.ownBody, allowEntry.scrutineePattern)
      ) {
        continue;
      }
    }

    violations.push({
      file: norm,
      line: fn.line,
      fnName: fn.name,
      schemes,
      reason: `函数 "${fn.name}" 同时出现多种鉴权头 [${schemes.join(", ")}]；严禁在同一请求构建函数中双头并喷密钥，请统一经 AuthHeaderScheme 单一鉴权方案分发`,
    });
  }

  return violations;
}

/** 扫描工作区 crates/ 与 frontend/src/ 的单鉴权头反双喷不变量。 */
export function checkSingleAuthHeaders({
  root = REPO_ROOT,
  allowlist = SINGLE_AUTH_MUTEX_ALLOWLIST,
} = {}) {
  const candidates = [];
  collectCandidateFiles(root, "crates", candidates);
  collectCandidateFiles(root, "frontend/src", candidates);

  const violations = [];
  for (const relPath of candidates) {
    if (shouldSkipAuthHeaderScan(relPath)) continue;
    const text = readFileSync(join(root, relPath), "utf8");
    violations.push(...scanFileForDualAuthHeaders(relPath, text, { allowlist }));
  }
  return violations;
}

/** 执行完整 AI 协议目录、鉴权方案确定性、单鉴权头与受控厂商域名防漂移门禁检查。 */
export function checkProtocolCatalog({
  root = REPO_ROOT,
  allowlist = HISTORICAL_VENDOR_HOST_ALLOWLIST,
  authAllowlist = SINGLE_AUTH_MUTEX_ALLOWLIST,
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
    violations.push(...checkCatalogAuthSchemeDeterminism(rustText, jsText));
  }

  violations.push(...checkVendorHostDrift({ root, allowlist }));
  violations.push(...checkSingleAuthHeaders({ root, allowlist: authAllowlist }));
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

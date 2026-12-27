// 文件大小计量纯函数：Rust 生产代码剔除顶层 #[cfg(test)] 后的行数统计，以及开发者文档 UTF-8 字节数统计。
const CFG_TEST_LINE_RE = /^\s*#\[cfg\(\s*(?:all\([^)]*\btest\b[^)]*\)|test)\s*\)\](.*)$/;

export function splitLines(text) {
  if (!text) return [];
  const normalized = text.replace(/\r\n/g, "\n");
  const lines = normalized.split("\n");
  if (lines.length > 0 && lines[lines.length - 1] === "") {
    lines.pop();
  }
  return lines;
}

/** 统计文档 UTF-8 字节数（统一按 LF 换行计算，保证 Windows 与 macOS/Linux 结果一致）。 */
export function countDocBytes(text) {
  if (!text) return 0;
  return Buffer.byteLength(String(text).replace(/\r\n/g, "\n"), "utf8");
}

/**
 * 剔除 Rust 注释（// 与可嵌套块注释）以及字符串/字符字面量内容，保留换行符使行号一一对应。
 * 用于准确跟踪顶层括号/花括号深度与识别真实 #[cfg(test)] 属性，避免注释或原始字符串误触。
 */
export function stripRustNonCode(text) {
  const out = [];
  let i = 0;
  const n = text.length;
  let blockDepth = 0;
  while (i < n) {
    const ch = text[i];
    const next = text[i + 1];
    if (blockDepth > 0) {
      if (ch === "/" && next === "*") {
        blockDepth += 1;
        out.push("  ");
        i += 2;
        continue;
      }
      if (ch === "*" && next === "/") {
        blockDepth -= 1;
        out.push("  ");
        i += 2;
        continue;
      }
      out.push(ch === "\n" ? "\n" : " ");
      i += 1;
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < n && text[i] !== "\n") {
        out.push(" ");
        i += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      blockDepth = 1;
      out.push("  ");
      i += 2;
      continue;
    }
    // 原始字符串 r#"..."# / br#"..."# / cr#"..."#（排除 r#ident 原始标识符）
    if (
      (ch === "r" || ((ch === "b" || ch === "c") && next === "r")) &&
      (i === 0 || !/[A-Za-z0-9_]/.test(text[i - 1]))
    ) {
      const start = i;
      const hashStart = ch === "r" ? i + 1 : i + 2;
      let j = hashStart;
      while (j < n && text[j] === "#") j += 1;
      if (j < n && text[j] === '"') {
        const hashes = j - hashStart;
        while (i <= j) {
          out.push(" ");
          i += 1;
        }
        while (i < n) {
          if (text[i] === '"') {
            let h = 0;
            while (h < hashes && text[i + 1 + h] === "#") h += 1;
            if (h === hashes) {
              for (let k = 0; k <= hashes; k += 1) {
                out.push(" ");
                i += 1;
              }
              break;
            }
          }
          out.push(text[i] === "\n" ? "\n" : " ");
          i += 1;
        }
        continue;
      }
      i = start;
    }
    if (ch === '"') {
      out.push(" ");
      i += 1;
      while (i < n) {
        if (text[i] === "\\") {
          out.push(text[i + 1] === "\n" ? " \n" : "  ");
          i += 2;
          continue;
        }
        if (text[i] === '"') {
          out.push(" ");
          i += 1;
          break;
        }
        out.push(text[i] === "\n" ? "\n" : " ");
        i += 1;
      }
      continue;
    }
    // 字符字面量（与生命周期 'a 区分；跳过转义字符如 '\'' / '\u{...}'）
    if (ch === "'") {
      if (next === "\\") {
        let j = i + 3;
        while (j < n && text[j] !== "'" && text[j] !== "\n" && j - i < 16) j += 1;
        if (j < n && text[j] === "'") {
          while (i <= j) {
            out.push(" ");
            i += 1;
          }
          continue;
        }
      } else if (i + 2 < n && text[i + 2] === "'" && next !== "\n") {
        out.push("   ");
        i += 3;
        continue;
      }
    }
    out.push(ch);
    i += 1;
  }
  return out.join("");
}

/** 统计单个源码文件的受检行数；对 .rs 生产文件排除所有顶层 #[cfg(test)] 项（含文件底部 mod tests）。 */
export function countSourceCodeLines(normRelPath, text, resolvedKind) {
  if (resolvedKind !== "prod" || !normRelPath.endsWith(".rs")) {
    return splitLines(text).length;
  }

  const cleanLines = splitLines(stripRustNonCode(text));
  let braceDepth = 0;
  let parenDepth = 0;
  let bracketDepth = 0;
  let pendingCfgTest = false;
  let inCfgTest = false;
  let cfgStartDepth = 0;
  let count = 0;

  const updateDelims = (s) => {
    let openedTopBlock = false;
    for (let k = 0; k < s.length; k += 1) {
      const c = s[k];
      if (c === "{") {
        if (braceDepth === 0 && parenDepth === 0 && bracketDepth === 0) {
          openedTopBlock = true;
        }
        braceDepth += 1;
      } else if (c === "}") {
        braceDepth = Math.max(0, braceDepth - 1);
      } else if (c === "(") {
        parenDepth += 1;
      } else if (c === ")") {
        parenDepth = Math.max(0, parenDepth - 1);
      } else if (c === "[") {
        bracketDepth += 1;
      } else if (c === "]") {
        bracketDepth = Math.max(0, bracketDepth - 1);
      }
    }
    return openedTopBlock;
  };

  for (let i = 0; i < cleanLines.length; i += 1) {
    const code = cleanLines[i];
    const trimmed = code.trim();

    if (inCfgTest) {
      updateDelims(code);
      if (braceDepth <= cfgStartDepth) {
        inCfgTest = false;
      }
      continue;
    }

    if (pendingCfgTest) {
      const beforeBrace = braceDepth;
      const openedTopBlock = updateDelims(code);
      if (openedTopBlock) {
        cfgStartDepth = beforeBrace;
        if (braceDepth > cfgStartDepth) inCfgTest = true;
        pendingCfgTest = false;
      } else if (parenDepth === 0 && bracketDepth === 0 && trimmed.endsWith(";")) {
        pendingCfgTest = false;
      }
      continue;
    }

    if (braceDepth === 0 && parenDepth === 0 && bracketDepth === 0) {
      const m = code.match(CFG_TEST_LINE_RE);
      if (m) {
        const rest = m[1].trim();
        if (!rest) {
          pendingCfgTest = true;
        } else {
          const beforeBrace = braceDepth;
          const openedTopBlock = updateDelims(rest);
          if (openedTopBlock) {
            cfgStartDepth = beforeBrace;
            if (braceDepth > cfgStartDepth) inCfgTest = true;
          } else if (!(parenDepth === 0 && bracketDepth === 0 && rest.endsWith(";"))) {
            pendingCfgTest = true;
          }
        }
        continue;
      }
    }

    count += 1;
    updateDelims(code);
  }
  return count;
}

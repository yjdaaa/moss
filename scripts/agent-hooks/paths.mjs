import { execFileSync } from "node:child_process";
import { closeSync, existsSync, openSync, readFileSync, readSync, realpathSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { listRequiredAgentModules } from "../check-repo-hygiene.mjs";

const slash = (s) => s.replaceAll("\\", "/");
const rule = /^(AGENTS|CLAUDE)\.md$/i;

function commonDir(cwd) {
  const common = execFileSync("git", ["rev-parse", "--git-common-dir"], {
    cwd, encoding: "utf8", timeout: 1500, stdio: ["ignore", "pipe", "ignore"],
    env: { ...process.env, GIT_DIR: undefined, GIT_WORK_TREE: undefined, GIT_COMMON_DIR: undefined },
  });
  return realpathSync(resolve(cwd, common.trimEnd()));
}

// 从文件所在目录向上找最近的检出，兼容尚未创建的文件和嵌套仓库。
// 只有遇到其他检出时才调用 Git，按公共目录判断归属，不猜工作树目录名。
export function moduleLocator(root, modules) {
  const trees = new Map([[root, root]]);
  const lists = new Map([[root, modules]]);
  let common;
  function treeOf(dir) {
    if (trees.has(dir)) return trees.get(dir);
    let tree;
    if (existsSync(join(dir, ".git"))) {
      common ??= commonDir(root);
      if (commonDir(dir) === common) tree = dir;
    } else if (dirname(dir) !== dir) {
      tree = treeOf(dirname(dir));
    }
    trees.set(dir, tree);
    return tree;
  }
  return (cwd, file) => {
    if (typeof file !== "string") return;
    const absolute = resolve(cwd, slash(file));
    const tree = treeOf(dirname(absolute));
    if (!tree) return;
    if (!lists.has(tree)) lists.set(tree, listRequiredAgentModules(tree).sort((a, b) => b.length - a.length));
    const path = slash(relative(tree, absolute));
    const dir = lists.get(tree).find((m) => path.startsWith(m + "/"));
    if (dir) return { tree, dir, rules: rule.test(path.slice(dir.length + 1)) };
  };
}

// Antigravity 的 transcript 把单个参数再次 JSON 编码，钩子输入也兼容未编码的值。
export function argument(value) {
  if (typeof value === "string" && value.startsWith('"') && value.endsWith('"')) {
    try { return JSON.parse(value); } catch { /* 保留命令本身的引号 */ }
  }
  return value;
}

function patchFiles(patch) {
  return Array.from(patch.matchAll(/^(?:\*\*\* (?:Add File|Update File|Delete File|Move to): |(?:---|\+\+\+) (?:[ab]\/)?)([^\t\r\n]+)/gm),
    (m) => m[1].trim());
}

// 仅拆分字面量，不展开变量、不执行命令。保留引号里的空格及 Windows 分隔符。
const redirect = Symbol("redirect");
function commands(source) {
  const tokens = source.match(/"(?:\\.|[^"\\])*"|'[^']*'|\\ |(?:\\ |[^\s"';&|>])+|>>?|&&|[;&|\n]/g) ?? [];
  const groups = [];
  let words = [];
  let comment = false;
  for (const token of tokens) {
    if (token.startsWith("#")) comment = true;
    if (token === "\n") comment = false;
    if (comment) continue;
    if (/^[;&|\n]+$/.test(token)) {
      if (words.length) groups.push(words);
      words = [];
    } else if (/^["']/.test(token)) {
      words.push(token.slice(1, -1).replace(/\\"/g, '"'));
    } else {
      if (token === ">" || token === ">>") words.push(redirect);
      else words.push(token.replaceAll("\\ ", " "));
    }
  }
  if (words.length) groups.push(words);
  return groups;
}

function programWrites(code) {
  const paths = [];
  for (const re of [
    /\b(?:writeFile(?:Sync)?|appendFile(?:Sync)?|createWriteStream)\s*\(\s*['"]([^'"]+)['"]/g,
    /\bopen\s*\(\s*['"]([^'"]+)['"]\s*,\s*(?:mode\s*=\s*)?['"][waxr][^'"]*['"]/g,
    /\bPath\s*\(\s*['"]([^'"]+)['"]\s*\)\s*\.\s*(?:write_text|write_bytes|touch)\s*\(/g,
  ]) {
    for (const m of code.matchAll(re)) {
      if (!/,\s*(?:mode\s*=\s*)?['"]r[^+'"]*['"]$/.test(m[0])) paths.push(m[1]);
    }
  }
  return paths;
}

function shellWrites(source, base, root) {
  const files = [];
  let cwd = base;
  const add = (file) => {
    if (typeof file === "string" && file && !file.startsWith("-")) files.push(resolve(cwd, slash(file)));
  };
  // 不把 heredoc 里的示例命令当成独立命令。
  source = source.replace(/^([^\n]*)<<-?\s*['"]?(\w+)['"]?[ \t]*\r?\n([\s\S]*?)^\t*\2\s*$/gm,
    (_, line, tag, body) => {
      if (/^\s*(?:git\s+apply|patch|apply_patch)\b/.test(line) && !/--(?:check|stat|dry-run)/.test(line)) {
        patchFiles(body).forEach(add);
      }
      if (/^\s*(?:python[\d.]*|node)\b/.test(line)) programWrites(body).forEach(add);
      return line;
    });
  for (const [cmd, ...args] of commands(source)) {
    if (cmd === "cd" && args[0]) cwd = resolve(cwd, slash(args[0]));
    const rest = [];
    for (let i = 0; i < args.length; i++) {
      if (args[i] === redirect) add(args[++i]);
      else rest.push(args[i]);
    }
    if (cmd === "tee") rest.forEach(add);
    if (/^(?:sed|gsed|perl)$/.test(cmd) && rest.some((x) => /^(-[a-zA-Z]*i|--in-place)/.test(x))) {
      for (let i = 0; i < rest.length; i++) {
        if (["-f", "--file", "-e", "--expression"].includes(rest[i])) i++;
        else add(rest[i]);
      }
    }
    if (/^(?:python[\d.]*|node)$/.test(cmd)) {
      const i = rest.findIndex((x) => ["-c", "-e", "--eval"].includes(x));
      if (i >= 0) programWrites(rest[i + 1] ?? "").forEach(add);
    }
    if ((cmd === "git" && rest[0] === "apply") || cmd === "patch" || cmd === "apply_patch") {
      if (rest.some((x) => /^--(check|stat|numstat|summary|dry-run)$/.test(x))) continue;
      for (const arg of rest.slice(cmd === "git" ? 1 : 0)) {
        if (arg.includes("\n")) patchFiles(arg).forEach(add);
        else if (!arg.startsWith("-") && arg !== "<") {
          const path = resolve(cwd, slash(arg));
          if (!relative(root, path).startsWith("..") && statSync(path, { throwIfNoEntry: false })?.isFile()
              && statSync(path).size <= 4 * 1024 * 1024) {
            patchFiles(readFileSync(path, "utf8")).forEach(add);
          }
        }
      }
    }
  }
  return files;
}

export function targets(name, args, cwd, root) {
  const value = (s) => {
    if (typeof s !== "string" || !s.trim()) throw Error();
    return s;
  };
  switch (name) {
    case "Edit": case "Write": case "MultiEdit": case "NotebookEdit":
    case "edit_file": case "write_file":
      return [value(args.file_path ?? args.notebook_path ?? argument(args.Path))];
    case "apply_patch": {
      const paths = patchFiles(value(args.command));
      if (!paths.length) throw Error();
      return paths;
    }
    case "Bash": case "run_command": case "PowerShell":
      return shellWrites(value(args.command ?? argument(args.CommandLine)), cwd, root);
    case "Read": case "read_file": return [];
    default: throw Error();
  }
}

function reader(cwd, claude, locate) {
  const seen = new Set();
  function read(path, auto = false, base = cwd) {
    if (typeof path !== "string" || (!auto && !/(AGENTS|CLAUDE)\.md$/i.test(path))) return;
    const item = locate(base, path);
    if (item && (item.rules || (auto && claude))) seen.add(item.dir);
  }
  function shell(cmd, base = cwd) {
    if (typeof cmd !== "string") return;
    for (const [tool, ...paths] of commands(cmd)) {
      if (tool === "cd" && typeof paths[0] === "string") base = resolve(base, slash(paths[0]));
      if (/^(cat|head|tail|less|more|sed|awk|type|Get-Content|gc|bat)$/.test(tool)
          && !paths.some((arg) => typeof arg === "string" && arg.startsWith("-i"))) {
        for (const path of paths) {
          if (path === redirect) break;
          read(path, false, base);
        }
      }
    }
  }
  function visit(event) {
    if (!event || typeof event !== "object" || event.role === "user" || event.type === "user") return;
    if (Array.isArray(event)) return event.forEach(visit);
    if (event.type === "event_msg" && event.payload?.type === "item_completed") {
      const item = event.payload.item;
      if (item?.type !== "CommandExecution" || item.status !== "completed" || item.exit_code !== 0
          || !Array.isArray(item.command)) return;
      let base = item.cwd || cwd;
      if (base.startsWith("file:")) {
        try { base = fileURLToPath(base); } catch { return; }
      }
      shell(item.command.at(-1), base);
    }
    if (event.type === "PLANNER_RESPONSE" && Array.isArray(event.tool_calls)) {
      for (const { name, args } of event.tool_calls) {
        if (name === "read_file") read(argument(args?.Path));
        if (name === "run_command") shell(argument(args?.CommandLine), argument(args?.Cwd) || cwd);
      }
    }
    if (!claude) return;
    if (event.name === "Read") read(event.input?.file_path, true);
    if (event.name === "Bash" || event.name === "PowerShell") shell(event.input?.command);
    if (event.type === "nested_memory") read(event.path ?? event.content?.path);
    for (const key of ["message", "content", "attachment"]) visit(event[key]);
  }
  function consume(transcript) {
    for (const line of transcript.split("\n")) {
      if (!/AGENTS\.md|CLAUDE\.md/i.test(line) && !(claude && line.includes('"Read"'))) continue;
      let event;
      try { event = JSON.parse(line); } catch { continue; } // 末行可能正在写入
      visit(event);
    }
  }
  return { consume, seen };
}

export function readModules(transcript, root, cwd, modules, claude) {
  const { consume, seen } = reader(cwd, claude, moduleLocator(root, modules));
  consume(transcript);
  return seen;
}

// 按完整 JSONL 行解码，避免 UTF-8 字符在块边界被截断。只保留当前未结束的一行。
export function scanTranscript(path, root, cwd, modules, claude, wanted = [], locate = moduleLocator(root, modules)) {
  const { consume, seen } = reader(cwd, claude, locate);
  const fd = openSync(path, "r");
  try {
    const buffer = Buffer.allocUnsafe(1024 * 1024);
    let fragments = [];
    let n;
    while ((n = readSync(fd, buffer, 0, buffer.length, null))) {
      const end = buffer.subarray(0, n).lastIndexOf(10) + 1;
      if (end) {
        const lines = buffer.subarray(0, end);
        consume((fragments.length ? Buffer.concat([...fragments, lines]) : lines).toString());
        if (wanted.length && wanted.every((dir) => seen.has(dir))) return seen;
        fragments = [];
      }
      if (end < n) fragments.push(Buffer.from(buffer.subarray(end, n)));
    }
    if (fragments.length) consume(Buffer.concat(fragments).toString());
    return seen;
  } finally { closeSync(fd); }
}

import { readFileSync, realpathSync, statSync } from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";

const slash = (s) => s.replaceAll("\\", "/");
const rule = /^(AGENTS|CLAUDE)\.md$/i;

export function locate(root, cwd, modules, file) {
  if (typeof file !== "string") return;
  const absolute = resolve(cwd, slash(file));
  let path = slash(relative(root, absolute));
  // macOS 临时目录等可能同时以符号链接和真实路径出现。
  if (path.startsWith("../")) {
    try { path = slash(relative(root, join(realpathSync(dirname(absolute)), basename(absolute)))); }
    catch { return; }
  }
  const dir = modules.find((m) => path.startsWith(m + "/"));
  if (dir) return { dir, rules: rule.test(path.slice(dir.length + 1)) };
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
      return [value(args.file_path ?? args.notebook_path ?? args.Path)];
    case "apply_patch": {
      const paths = patchFiles(value(args.command));
      if (!paths.length) throw Error();
      return paths;
    }
    case "Bash": case "run_command": case "PowerShell":
      return shellWrites(value(args.command ?? args.CommandLine), cwd, root);
    case "Read": case "read_file": return [];
    default: throw Error();
  }
}

export function readModules(transcript, root, cwd, modules, claude) {
  const seen = new Set();
  function read(path, auto = false, base = cwd) {
    const item = locate(root, base, modules, path);
    if (item && (item.rules || (auto && claude))) seen.add(item.dir);
  }
  function visit(event) {
    if (!event || typeof event !== "object") return;
    if (Array.isArray(event)) return event.forEach(visit);
    if (event.role === "user" || event.type === "user") return;
    const name = event.tool_name ?? event.name;
    let args = event.tool_input ?? event.input ?? event.args ?? event.arguments;
    if (typeof args === "string") {
      try { args = JSON.parse(args); } catch { return; }
    }
    if (name === "Read" || name === "read_file" || name === "view_file") {
      read(args?.file_path ?? args?.Path ?? args?.AbsolutePath, true);
    }
    if (["Bash", "exec_command", "shell_command", "run_command", "PowerShell"].includes(name)) {
      const cmd = args?.command ?? args?.cmd ?? args?.CommandLine;
      if (typeof cmd === "string") {
        let base = args.workdir ?? cwd;
        for (const [tool, ...paths] of commands(cmd)) {
          if (tool === "cd" && paths[0]) base = resolve(base, slash(paths[0]));
          if (/^(cat|head|tail|less|more|sed|awk|type|Get-Content|gc|bat)$/.test(tool)
              && !paths.some((arg) => typeof arg === "string" && arg.startsWith("-i"))) {
            for (const path of paths) {
              if (path === redirect) break;
              read(path, false, base);
            }
          }
        }
      }
    }
    if (claude && event.type === "nested_memory") read(event.path ?? event.content?.path);
    for (const key of ["payload", "message", "content", "toolCall", "toolCalls", "attachment", "functionCall"]) {
      visit(event[key]);
    }
  }
  for (const line of transcript.split("\n")) {
    if (!/AGENTS\.md|CLAUDE\.md/i.test(line) && !(claude && line.includes('"Read"'))) continue;
    try { visit(JSON.parse(line)); } catch { /* 忽略尚未写完的行 */ }
  }
  return seen;
}

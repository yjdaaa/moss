#!/usr/bin/env node
// 生成受管 GPT-SoVITS 的上游源码清单（crates/moss-voice/assets/gpt_sovits/source-manifest.json）。
//
// 受管 GPT-SoVITS 不下载整包源码压缩包（GitHub 归档接口会在中途断流且不支持续传），
// 而是按清单逐个文件从 raw.githubusercontent.com 固定提交下载，每个文件核对大小与 SHA-256。
// 本脚本是维护者升级固定提交时用的：逐文件下载（支持 Range 续传）、用 git blob 哈希与树信息交叉核对、写出清单。
//
//   node scripts/voice-bridge/gen-gpt-sovits-source-manifest.mjs [--commit <sha>] [--tree <tree.json>] [--cache <dir>] [--check]
//
// --tree 给出 `git/trees/<sha>?recursive=1` 的 JSON 时不再访问 GitHub API；--check 只校验现有清单与缓存，不写文件。

import { createHash } from "node:crypto";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const DEFAULT_COMMIT = "6d51ffceafbf240145619af4c92408a6e54b7924";
const REPO = "RVC-Boss/GPT-SoVITS";
const HERE = dirname(fileURLToPath(import.meta.url));
export const MANIFEST_PATH = resolve(
  HERE,
  "../../crates/moss-voice/assets/gpt_sovits/source-manifest.json",
);

// 推理用不到的上游内容：训练、WebUI、ASR / UVR5 / 切片等工具、Docker / 安装脚本 / 文档、
// 上游自带的 api / api_v2（MOSS 用自带桥接程序，不运行它们）、仅 Windows 的加速 DLL。
const EXCLUDED_PREFIXES = [
  ".github/",
  "docs/",
  "Docker/",
  "GPT_SoVITS/prepare_datasets/",
  "GPT_SoVITS/Accel/vendor/",
  "GPT_SoVITS/AR/data/",
  "GPT_SoVITS/configs/",
  "GPT_SoVITS/pretrained_models/",
  // 日文用户词典（17 MB CSV）只补少量生僻词读音；缺省时上游代码自动跳过，不影响合成
  "GPT_SoVITS/text/ja_userdic/",
  "requirements-py312-win-flash_attention/",
  "tools/asr/",
  "tools/denoise-model/",
  "tools/uvr5/",
];
const EXCLUDED_FILES = new Set([
  ".dockerignore",
  ".gitignore",
  ".pre-commit-config.yaml",
  "Colab-Inference.ipynb",
  "Colab-WebUI.ipynb",
  "Dockerfile",
  "README.md",
  "api.py",
  "api_v2.py",
  "docker-compose.yaml",
  "docker_build.sh",
  "extra-req.txt",
  "go-webui.bat",
  "go-webui.ps1",
  "install.ps1",
  "install.sh",
  "requirements.txt",
  "test_api_v2_streaming.py",
  "test_official_streaming.py",
  "webui.py",
  "GPT_SoVITS/download.py",
  "GPT_SoVITS/export_torch_script.py",
  "GPT_SoVITS/export_torch_script_v3v4.py",
  "GPT_SoVITS/inference_cli.py",
  "GPT_SoVITS/inference_gui.py",
  "GPT_SoVITS/inference_webui.py",
  "GPT_SoVITS/inference_webui_fast.py",
  "GPT_SoVITS/onnx_export.py",
  "GPT_SoVITS/s1_train.py",
  "GPT_SoVITS/s2_train.py",
  "GPT_SoVITS/s2_train_v3.py",
  "GPT_SoVITS/s2_train_v3_lora.py",
  "GPT_SoVITS/stream_v2pro.py",
  "tools/cmd-denoise.py",
  "tools/slice_audio.py",
  "tools/slicer2.py",
  "tools/subfix_webui.py",
  "tools/i18n/scan_i18n.py",
]);

/** 路径是否属于推理所需的上游文件。 */
export function isIncluded(path) {
  if (EXCLUDED_FILES.has(path)) return false;
  if (EXCLUDED_PREFIXES.some((prefix) => path.startsWith(prefix))) return false;
  if (path.endsWith(".gitignore") || path.endsWith(".md") || path.endsWith(".ipynb")) return false;
  // ONNX 导出与训练数据 / 损失模块不在推理导入链里
  if (/_onnx\.py$/.test(path)) return false;
  if (/^GPT_SoVITS\/module\/(data_utils|losses)\.py$/.test(path)) return false;
  return true;
}

function sha256Hex(buffer) {
  return createHash("sha256").update(buffer).digest("hex");
}

function gitBlobSha1(buffer) {
  return createHash("sha1")
    .update(`blob ${buffer.length}\0`)
    .update(buffer)
    .digest("hex");
}

async function fetchRange(url, start) {
  const headers = start > 0 ? { Range: `bytes=${start}-` } : {};
  return fetch(url, { headers });
}

/** 下载单个文件到 target：已有部分内容时用 Range 续传，断流重试。 */
async function download(url, target, size) {
  const part = `${target}.part`;
  if (size === 0) {
    writeFileSync(target, "");
    return;
  }
  for (let attempt = 0; attempt < 6; attempt++) {
    const have = existsSync(part) ? statSync(part).size : 0;
    if (have === size) break;
    if (have > size) {
      writeFileSync(part, "");
      continue;
    }
    try {
      const response = await fetchRange(url, have);
      if (response.status === 200 && have > 0) {
        writeFileSync(part, "");
      } else if (response.status !== 200 && response.status !== 206) {
        throw new Error(`HTTP ${response.status}`);
      }
      const reader = response.body.getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        appendFileSync(part, value);
      }
    } catch (error) {
      if (attempt === 5) throw new Error(`下载 ${url} 失败：${error.message}`);
      await new Promise((r) => setTimeout(r, 1000 * (attempt + 1)));
    }
  }
  renameSync(part, target);
}

async function loadTree(commit, treeFile) {
  if (treeFile) return JSON.parse(readFileSync(treeFile, "utf8"));
  const response = await fetch(
    `https://api.github.com/repos/${REPO}/git/trees/${commit}?recursive=1`,
    { headers: { "User-Agent": "moss-manifest-generator" } },
  );
  if (!response.ok) throw new Error(`读取提交树失败：HTTP ${response.status}`);
  return response.json();
}

function parseArgs(argv) {
  const args = { commit: DEFAULT_COMMIT, tree: "", cache: "", check: false };
  for (let i = 0; i < argv.length; i++) {
    const key = argv[i];
    if (key === "--check") args.check = true;
    else if (key === "--commit") args.commit = argv[++i];
    else if (key === "--tree") args.tree = argv[++i];
    else if (key === "--cache") args.cache = argv[++i];
    else throw new Error(`未知参数 ${key}`);
  }
  if (!/^[0-9a-f]{40}$/.test(args.commit)) throw new Error("--commit 需要 40 位提交哈希");
  if (!args.cache) throw new Error("需要 --cache <目录>：逐文件下载与续传的缓存目录");
  return args;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const tree = await loadTree(args.commit, args.tree);
  if (tree.truncated) throw new Error("提交树被截断，无法生成完整清单");
  const blobs = tree.tree
    .filter((entry) => entry.type === "blob" && isIncluded(entry.path))
    .sort((a, b) => (a.path < b.path ? -1 : 1));
  const files = new Array(blobs.length);
  let next = 0;
  async function worker() {
    for (;;) {
      const index = next++;
      if (index >= blobs.length) return;
      const blob = blobs[index];
      const target = join(args.cache, blob.path);
      mkdirSync(dirname(target), { recursive: true });
      if (!existsSync(target) || statSync(target).size !== blob.size) {
        await download(
          `https://raw.githubusercontent.com/${REPO}/${args.commit}/${blob.path}`,
          target,
          blob.size,
        );
      }
      const bytes = readFileSync(target);
      if (bytes.length !== blob.size || gitBlobSha1(bytes) !== blob.sha) {
        throw new Error(`${blob.path} 与提交树的大小或 git 哈希不一致`);
      }
      files[index] = { path: blob.path, size: blob.size, sha256: sha256Hex(bytes) };
      process.stderr.write(`ok ${blob.path}\n`);
    }
  }
  // 单连接在部分网络下很慢，并发下载
  await Promise.all(Array.from({ length: 8 }, worker));
  const manifest = { repo: REPO, commit: args.commit, files };
  const text = `${JSON.stringify(manifest, null, 1)}\n`;
  if (args.check) {
    if (readFileSync(MANIFEST_PATH, "utf8") !== text) {
      throw new Error("清单与上游提交不一致，请重新生成");
    }
    process.stderr.write("清单与缓存一致\n");
    return;
  }
  mkdirSync(dirname(MANIFEST_PATH), { recursive: true });
  writeFileSync(MANIFEST_PATH, text);
  const total = files.reduce((sum, file) => sum + file.size, 0);
  process.stderr.write(`写入 ${files.length} 个文件，共 ${total} 字节\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}

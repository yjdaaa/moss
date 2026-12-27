// 惰性复用的 G-code 解析 Web Worker 客户端封装（无 Worker 环境如 Node/SSR 时自动同步降级）。

import { parseGcodeToolpath } from "./parseGcodeToolpath.js";

let sharedWorker = null;
let nextReqSeq = 1;
const pending = new Map();

function ensureWorker() {
  if (sharedWorker) return sharedWorker;
  if (typeof Worker === "undefined") return null;
  try {
    const worker = new Worker(new URL("./gcodeWorker.js", import.meta.url), { type: "module" });
    worker.onmessage = (event) => {
      const { seq, ok, toolpath, error } = event.data || {};
      const entry = pending.get(seq);
      if (!entry) return;
      pending.delete(seq);
      if (ok) entry.resolve(toolpath);
      else entry.reject(new Error(error || "G-code 解析失败"));
    };
    const resetWorker = (reason) => {
      try {
        worker.terminate?.();
      } catch {
        // ignore already-terminated worker
      }
      if (sharedWorker === worker) {
        sharedWorker = null;
      }
      for (const [, entry] of pending) {
        entry.reject(new Error(reason));
      }
      pending.clear();
    };
    worker.onerror = (err) => {
      resetWorker(err?.message || "G-code Worker 异常终止");
    };
    worker.onmessageerror = () => {
      resetWorker("G-code Worker 消息反序列化失败");
    };
    sharedWorker = worker;
    return worker;
  } catch {
    return null;
  }
}

/**
 * 异步解析 G-code 文本：大文件（≥64 KB）在 Web Worker 后台线程零拷贝解析，小文件或无 Worker 环境直接同步解析。
 */
export function parseGcodeAsync(gcodeText, options = {}) {
  const text = typeof gcodeText === "string" ? gcodeText : "";
  if (text.length < 64 * 1024) {
    return Promise.resolve(parseGcodeToolpath(text, options));
  }
  const worker = ensureWorker();
  if (!worker) {
    return Promise.resolve(parseGcodeToolpath(text, options));
  }
  const seq = nextReqSeq++;
  return new Promise((resolve) => {
    pending.set(seq, {
      resolve,
      reject: () => resolve(parseGcodeToolpath(text, options)),
    });
    try {
      worker.postMessage({ seq, gcodeText: text, options });
    } catch {
      pending.delete(seq);
      resolve(parseGcodeToolpath(text, options));
    }
  });
}

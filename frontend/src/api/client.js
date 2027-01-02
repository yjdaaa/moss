import { fetchWithDesktopSession, readAuthToken, storeAuthToken, clearAuthToken, resolveApiUrl, getApiBaseUrl } from "../shared/api/authSession.js";

export { readAuthToken, storeAuthToken, clearAuthToken, resolveApiUrl, getApiBaseUrl };

/** 查询超时（供轮询显式传入，避免后端挂起拖死界面） */
export const DEFAULT_READ_TIMEOUT_MS = 15_000;

/** 本机发起任务/走边框/点射/安全动作后唤醒全局任务进度浮层，免等 3s 系统心跳。 */
export const JOB_WAKEUP_EVENT = "moss:job-wakeup";

const JOB_TRIGGER_PATHS = new Set([
  "/api/workflow",
  "/api/device/framing",
  "/api/device/pointer-fire",
  "/api/material-lab/send",
  "/api/safe-action",
  "/api/text-task/send",
  "/api/jobs/acknowledge-stop",
]);
const APPROVAL_EXECUTE_PATH_RE = /^\/v1\/approvals\/[^/]+\/approve$/;

function shouldWakeJobDock(path, body) {
  const route = String(path || "").split("?")[0];
  if (APPROVAL_EXECUTE_PATH_RE.test(route)) return true;
  if (!JOB_TRIGGER_PATHS.has(route)) return false;
  const action = body?.action;
  if (route === "/api/workflow" && (action === "recent" || action === "status" || action === "preview")) {
    return false;
  }
  if (route === "/api/safe-action" && action === "status") return false;
  return true;
}

function dispatchJobWakeup() {
  if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
    try {
      window.dispatchEvent(new CustomEvent(JOB_WAKEUP_EVENT));
    } catch {
      // 非浏览器测试环境忽略事件派发
    }
  }
}

/**
 * 统一 API fetch 客户端：自动注入 Bearer Token 与桌面会话，拦截 401；
 * 桌面会话失效（403 desktop_session_invalid）时重新取会话并只重试一次。
 *
 * @param {string} input
 * @param {RequestInit=} init
 * @returns {Promise<Response>}
 */
export async function apiFetch(input, init = {}) {
  const response = await fetchWithDesktopSession(fetch, input, init);
  if (response.status === 401) {
    window.dispatchEvent(new CustomEvent("laser-auth-required"));
  }
  return response;
}

/**
 * 可选超时（2026-11-05）：`timeoutMs` 为正数时用 AbortController 在到点后中止请求，
 * 并与调用方传入的 `signal` 合并；不传时行为与原来一致（不超时）。
 * 超时只说明前端不再等待，后端可能已经处理了请求。
 *
 * @param {import("./types.js").RequestOptions=} options
 */
function requestSignal({ signal, timeoutMs } = {}) {
  const ms = Number(timeoutMs);
  if (!(ms > 0) || typeof AbortController === "undefined") {
    return { signal, timedOut: () => false, done: () => {} };
  }
  const controller = new AbortController();
  let expired = false;
  const timer = setTimeout(() => {
    expired = true;
    controller.abort();
  }, ms);
  const onAbort = () => controller.abort();
  if (signal) {
    if (signal.aborted) controller.abort();
    else signal.addEventListener("abort", onAbort, { once: true });
  }
  return {
    signal: controller.signal,
    timedOut: () => expired,
    done: () => {
      clearTimeout(timer);
      signal?.removeEventListener?.("abort", onAbort);
    },
  };
}

/**
 * @param {string} path
 * @param {RequestInit} init
 * @param {import("./types.js").RequestOptions=} options
 * @returns {Promise<import("./types.js").JsonResult>}
 */
async function requestJson(path, init, options = {}) {
  const request = requestSignal(options);
  try {
    // 桌面会话刷新不接受 AbortSignal，连同正文读取一起受同一截止时间约束。
    const send = async () => {
      const response = await apiFetch(path, { ...init, signal: request.signal });
      const data = await response.json().catch((error) => {
        // 成功响应的正文没收全（多半是断在半路）：请求可能已经执行，按没有回音报告，不能说成失败
        if (request.timedOut() || response.ok) throw error;
        return {
          success: false,
          result: `HTTP ${response.status} 响应解析失败`,
        };
      });
      return { status: response.status, ok: response.ok, data };
    };
    if (!request.signal) return await send();
    const signal = request.signal;
    if (signal.aborted) throw signal.reason;
    let abort;
    const cancelled = new Promise((_, reject) => {
      abort = () => reject(signal.reason);
      signal.addEventListener("abort", abort, { once: true });
    });
    try {
      return await Promise.race([send(), cancelled]);
    } finally {
      signal.removeEventListener("abort", abort);
    }
  } catch (error) {
    if (request.timedOut()) {
      return {
        status: 0,
        ok: false,
        timedOut: true,
        data: { success: false, result: `请求超时（${Number(options.timeoutMs)} ms 未响应），后端是否已处理未知` },
      };
    }
    const message = error instanceof Error ? error.message : String(error);
    return {
      status: 0,
      ok: false,
      data: { success: false, result: `网络连接失败: ${message}` },
    };
  } finally {
    request.done();
  }
}

/**
 * GET JSON 请求并解析响应体；`options`：`{ signal, timeoutMs }`（均可选）
 *
 * @param {string} path
 * @param {import("./types.js").RequestOptions=} options
 * @returns {Promise<import("./types.js").JsonResult>}
 */
export async function getJson(path, options = {}) {
  return requestJson(path, {
    method: "GET",
    headers: { Accept: "application/json" },
  }, options);
}

/**
 * POST JSON 请求并解析响应体；`options`：`{ signal, timeoutMs }`（均可选）
 *
 * @param {string} path
 * @param {Record<string, *>=} body
 * @param {import("./types.js").RequestOptions=} options
 * @returns {Promise<import("./types.js").JsonResult>}
 */
export async function postJson(path, body = {}, options = {}) {
  const wake = shouldWakeJobDock(path, body);
  // 刷新会带出几个查询，浏览器对同一地址的连接数有限：急停必须第一个发出去，刷新留到之后
  if (wake && body?.action !== "emergency_stop" && !body?.confirm_token && !body?.unlock_token) dispatchJobWakeup();
  try {
    return await requestJson(path, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json",
      },
      body: JSON.stringify(body),
    }, options);
  } finally {
    if (wake) dispatchJobWakeup();
  }
}

/**
 * PUT JSON 请求并解析响应体；`options`：`{ signal, timeoutMs }`（均可选）
 *
 * @param {string} path
 * @param {Record<string, *>=} body
 * @param {import("./types.js").RequestOptions=} options
 * @returns {Promise<import("./types.js").JsonResult>}
 */
export async function putJson(path, body = {}, options = {}) {
  return requestJson(path, {
    method: "PUT",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json",
    },
    body: JSON.stringify(body),
  }, options);
}

/**
 * DELETE JSON 请求并解析响应体；`options`：`{ signal, timeoutMs }`（均可选）
 *
 * @param {string} path
 * @param {Record<string, *>=} body
 * @param {import("./types.js").RequestOptions=} options
 * @returns {Promise<import("./types.js").JsonResult>}
 */
export async function deleteJson(path, body = {}, options = {}) {
  return requestJson(path, {
    method: "DELETE",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json",
    },
    body: JSON.stringify(body),
  }, options);
}

async function blobToBase64Payload(blobOrFile) {
  if (typeof FileReader !== "undefined") {
    return await new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : "");
      reader.onerror = () => reject(new Error("本地文件读取失败"));
      reader.readAsDataURL(blobOrFile);
    });
  }
  const buf = await blobOrFile.arrayBuffer();
  const bytes = new Uint8Array(buf);
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

/**
 * 原始二进制上传（`POST /api/upload/raw`），免 Base64 膨胀与大 JSON 解析；
 * 仅在未指定 `purpose` 且后端返回 404（旧服务/未映射新路由）时回退至 `/api/upload` Base64 接口。
 *
 * @param {Blob | File} blobOrFile
 * @param {string} filename
 * @param {import("./types.js").RequestOptions & { purpose?: string }=} options
 * @returns {Promise<import("./types.js").JsonResult>}
 */
export async function uploadRawFile(blobOrFile, filename, options = {}) {
  const safeName = String(filename || (blobOrFile && "name" in blobOrFile ? blobOrFile.name : "") || "upload.bin").trim();
  const purpose = typeof options.purpose === "string" ? options.purpose.trim() : "";
  const url = purpose
    ? `/api/upload/raw?purpose=${encodeURIComponent(purpose)}`
    : "/api/upload/raw";
  const res = await requestJson(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/octet-stream",
      "X-Upload-Filename": encodeURIComponent(safeName),
      Accept: "application/json",
    },
    body: blobOrFile,
  }, options);
  // 带 purpose（如画板内部导图）绝不回退到用户 uploads/，由调用方平滑回退内联 data URL
  if (res.status !== 404 || purpose) {
    return res;
  }
  const contentBase64 = await blobToBase64Payload(blobOrFile);
  return postJson("/api/upload", {
    filename: safeName,
    content_base64: contentBase64,
  }, options);
}

/**
 * 后端产物预览地址：已是绝对路径（`/preview?...`）则原样使用，否则按文件名拼 `/preview?path=`
 *
 * @param {string} path
 * @returns {string}
 */
export function previewResourcePath(path) {
  return path.startsWith("/") ? path : `/preview?path=${encodeURIComponent(path)}`;
}

/**
 * 读取文本预览资源（G-code 等）。非 2xx 时返回 `{ ok:false, error }`，绝不把错误页当正文。
 *
 * @param {string} path
 * @param {import("./types.js").RequestOptions=} options
 * @returns {Promise<import("./types.js").PreviewTextResult>}
 */
export async function fetchPreviewText(path, options = {}) {
  if (!path) return { ok: false, status: 0, text: "", error: "缺少资源路径" };
  const request = requestSignal(options);
  try {
    const response = await apiFetch(previewResourcePath(path), { signal: request.signal });
    if (!response.ok) {
      return { ok: false, status: response.status, text: "", error: `资源读取失败（HTTP ${response.status}）` };
    }
    return { ok: true, status: response.status, text: await response.text(), error: "" };
  } catch (error) {
    if (request.timedOut()) {
      return {
        ok: false,
        status: 0,
        timedOut: true,
        text: "",
        error: `资源读取超时（${Number(options.timeoutMs)} ms 未响应）`,
      };
    }
    const message = error instanceof Error ? error.message : String(error);
    return { ok: false, status: 0, text: "", error: `资源读取失败：${message}` };
  } finally {
    request.done();
  }
}

/**
 * 获取规范二进制数字孪生刀路包（`GET /api/twin/bundle?workflow_id=...`，MTPB v1）。
 * 非 2xx 或响应不是 MTPB 二进制时返回 `{ ok: false }`，供调用方平滑回退 `/preview`。
 *
 * @param {string} workflowId
 * @param {import("./types.js").RequestOptions=} options
 * @returns {Promise<{ ok: boolean, status: number, buffer: ArrayBuffer | null, error: string }>}
 */
export async function fetchTwinBundle(workflowId, options = {}) {
  const id = String(workflowId || "").trim();
  if (!id) return { ok: false, status: 0, buffer: null, error: "缺少 workflow_id" };
  const request = requestSignal(options);
  try {
    const response = await apiFetch(`/api/twin/bundle?workflow_id=${encodeURIComponent(id)}`, {
      method: "GET",
      headers: { Accept: "application/octet-stream" },
      signal: request.signal,
    });
    if (!response.ok) {
      return { ok: false, status: response.status, buffer: null, error: `二进制刀路读取失败（HTTP ${response.status}）` };
    }
    const contentType = String(response.headers?.get?.("content-type") || "").toLowerCase();
    if (contentType && !contentType.includes("octet-stream")) {
      return { ok: false, status: response.status, buffer: null, error: "响应不是二进制刀路包" };
    }
    const buffer = await response.arrayBuffer();
    if (!buffer || buffer.byteLength < 96) {
      return { ok: false, status: response.status, buffer: null, error: "二进制刀路包长度不足" };
    }
    const magic = new Uint8Array(buffer, 0, 4);
    if (magic[0] !== 0x4d || magic[1] !== 0x54 || magic[2] !== 0x50 || magic[3] !== 0x42) {
      return { ok: false, status: response.status, buffer: null, error: "二进制刀路包魔数不匹配" };
    }
    return { ok: true, status: response.status, buffer, error: "" };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return { ok: false, status: 0, buffer: null, error: `二进制刀路读取失败：${message}` };
  } finally {
    request.done();
  }
}

/**
 * 打开流式 SSE 实时事件订阅（`GET /v1/events?stream=1&workflow_id=...`），
 * 复用 `apiFetch` 自动携带桌面会话头与 Bearer Token，支持随时 `close()` 断开。
 *
 * @param {string} workflowId
 * @param {{ onReady?: (data: any) => void, onUpdate?: (data: any) => void, onDone?: (data: any) => void, onError?: (err: any) => void }} handlers
 * @returns {{ close: () => void }}
 */
export function openTwinEventStream(workflowId, handlers = {}) {
  const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
  let closed = false;
  const close = () => {
    closed = true;
    try {
      controller?.abort();
    } catch {
      // ignore abort errors
    }
  };
  const id = String(workflowId || "").trim();
  const url = `/v1/events?stream=1&workflow_id=${encodeURIComponent(id)}`;

  (async () => {
    try {
      const response = await apiFetch(url, {
        method: "GET",
        headers: { Accept: "text/event-stream" },
        signal: controller?.signal,
      });
      const contentType = String(response.headers?.get?.("content-type") || "").toLowerCase();
      if (!response.ok || !contentType.includes("text/event-stream") || !response.body?.getReader) {
        if (!closed) handlers.onError?.(new Error(`SSE 不可用（HTTP ${response.status}）`));
        return;
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder("utf-8");
      let buf = "";
      while (!closed) {
        const { done, value } = await reader.read();
        if (done || closed) break;
        buf += decoder.decode(value, { stream: true });
        let sep = buf.indexOf("\n\n");
        while (sep !== -1) {
          const frame = buf.slice(0, sep);
          buf = buf.slice(sep + 2);
          let eventName = "message";
          const dataLines = [];
          for (const rawLine of frame.split(/\r?\n/)) {
            if (!rawLine || rawLine.startsWith(":")) continue;
            if (rawLine.startsWith("event:")) eventName = rawLine.slice(6).trim();
            else if (rawLine.startsWith("data:")) dataLines.push(rawLine.slice(5).trimStart());
          }
          if (dataLines.length > 0) {
            let parsed = null;
            try {
              parsed = JSON.parse(dataLines.join("\n"));
            } catch {
              parsed = null;
            }
            if (parsed !== null) {
              if (eventName === "ready") handlers.onReady?.(parsed);
              else if (eventName === "update") handlers.onUpdate?.(parsed);
              else if (eventName === "done") {
                handlers.onDone?.(parsed);
                close();
                return;
              }
            }
          }
          sep = buf.indexOf("\n\n");
        }
      }
      if (!closed) handlers.onError?.(new Error("SSE 连接已关闭"));
    } catch (err) {
      if (!closed) handlers.onError?.(err);
    }
  })();

  return { close };
}

/**
 * 获取预览资源 Blob URL (用于鉴权模式下的图片预览)
 *
 * @param {string} path
 * @param {import("./types.js").RequestOptions=} options
 * @returns {Promise<string>}
 */
export async function fetchPreviewBlobUrl(path, options = {}) {
  if (!path) return "";
  const url = previewResourcePath(path);
  const request = requestSignal(options);
  try {
    const response = await apiFetch(url, { signal: request.signal });
    if (!response.ok) return "";
    const blob = await response.blob();
    return URL.createObjectURL(blob);
  } catch (_e) {
    return "";
  } finally {
    request.done();
  }
}

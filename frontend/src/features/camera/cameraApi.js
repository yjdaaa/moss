import { DEFAULT_READ_TIMEOUT_MS, apiFetch, getJson, postJson } from "../../api/client.js";
import { MJPEG_MAX_FRAME_BYTES, createBinaryJpegFrameReader, mjpegErrorText } from "./cameraState.js";

function extractApiError(status, data, fallback = "") {
  const code = data?.detail?.error_code || data?.error_code || "";
  const rawMessage = typeof data?.result === "string" ? data.result : "";
  const message = mjpegErrorText(code, rawMessage || fallback);
  const err = new Error(message);
  err.status = status;
  err.code = code;
  return err;
}

/** 读取已保存的局域网 MJPEG 配置（仅桌面主窗口；绝不返回账号密码）。 */
export async function getMjpegSettings({ signal, timeoutMs = DEFAULT_READ_TIMEOUT_MS } = {}) {
  const res = await getJson("/api/camera/mjpeg/settings", { signal, timeoutMs });
  if (!res.ok || !res.data?.success) {
    throw extractApiError(res.status, res.data);
  }
  return res.data.result;
}

/** 保存局域网 MJPEG 配置与可选 HTTPS Basic Auth 凭据（需带 `expectedRevision` 并发版本校验）。 */
export async function saveMjpegSettings({ expectedRevision, url, credentials }) {
  const res = await postJson(
    "/api/camera/mjpeg/settings",
    {
      action: "save",
      expected_revision: Number(expectedRevision) || 0,
      url: String(url || "").trim(),
      credentials,
    },
    { timeoutMs: DEFAULT_READ_TIMEOUT_MS },
  );
  if (!res.ok || !res.data?.success) {
    throw extractApiError(res.status, res.data);
  }
  return res.data.result;
}

/** 清除已保存的局域网 MJPEG 配置与凭据。 */
export async function forgetMjpegSettings({ expectedRevision }) {
  const res = await postJson(
    "/api/camera/mjpeg/settings",
    {
      action: "forget",
      expected_revision: Number(expectedRevision) || 0,
    },
    { timeoutMs: DEFAULT_READ_TIMEOUT_MS },
  );
  if (!res.ok || !res.data?.success) {
    throw extractApiError(res.status, res.data);
  }
  return res.data.result;
}

/** 创建一次性预览会话票据（仅桌面端；默认不分享给手机，5 秒有效）。 */
export async function createMjpegSession({ expectedRevision, shareLan = false }) {
  const res = await postJson(
    "/api/camera/mjpeg/session",
    {
      expected_revision: Number(expectedRevision) || 0,
      share_lan: Boolean(shareLan),
    },
    { timeoutMs: DEFAULT_READ_TIMEOUT_MS },
  );
  if (!res.ok || !res.data?.success) {
    throw extractApiError(res.status, res.data);
  }
  return res.data.result;
}

/** 通知后端立刻停止指定桌面 MJPEG 会话（卸载 / pagehide 时支持 keepalive），并返回可选 `lastError`。 */
export async function stopMjpegSession(sessionId, { keepalive = false, timeoutMs = 1500 } = {}) {
  const id = String(sessionId || "").trim();
  if (!id) return { ok: false, stopped: false, lastError: null };
  const controller = !keepalive && typeof AbortController !== "undefined" ? new AbortController() : null;
  const timer = controller ? setTimeout(() => controller.abort(), timeoutMs) : null;
  try {
    const resp = await apiFetch("/api/camera/mjpeg/stop", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json",
      },
      body: JSON.stringify({ session_id: id }),
      keepalive: Boolean(keepalive),
      ...(controller ? { signal: controller.signal } : {}),
    });
    if (!resp.ok || keepalive) {
      return { ok: resp.ok, stopped: false, lastError: null };
    }
    const data = await resp.json().catch(() => null);
    const result = data?.result || {};
    const rawErr = result?.last_error;
    const lastError =
      rawErr && typeof rawErr === "object" && (rawErr.code || rawErr.message)
        ? {
            code: String(rawErr.code || "").trim(),
            message: String(rawErr.message || "").trim(),
          }
        : null;
    return {
      ok: true,
      stopped: Boolean(result?.stopped),
      lastError,
    };
  } catch {
    return { ok: false, stopped: false, lastError: null };
  } finally {
    if (timer) clearTimeout(timer);
  }
}

/**
 * 打开二进制 MJPEG 代理长流（`[4 字节大端长度][完整已校验 JPEG]`）：
 * - `mode === "desktop"`：`POST /api/camera/mjpeg/stream` 消费一次性 `sessionId`；
 * - `mode === "lan"`：`GET /api/camera/mjpeg/stream` 旁观电脑端显式分享的画面。
 */
export async function openMjpegBinaryStream({
  mode = "desktop",
  sessionId = "",
  signal,
  onConnected,
  onFrame,
  onError,
  onClose,
}) {
  let reader = null;
  try {
    const isDesktop = mode === "desktop";
    const init = isDesktop
      ? {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Accept: "application/octet-stream, application/json",
          },
          body: JSON.stringify({ session_id: String(sessionId || "") }),
          signal,
          cache: "no-store",
        }
      : {
          method: "GET",
          headers: {
            Accept: "application/octet-stream, application/json",
          },
          signal,
          cache: "no-store",
        };

    const response = await apiFetch("/api/camera/mjpeg/stream", init);
    if (!response.ok) {
      const data = await response.json().catch(() => null);
      const err = extractApiError(
        response.status,
        data,
        `局域网视频连接失败（HTTP ${response.status}）`,
      );
      onError?.(err);
      return;
    }
    if (!response.body || typeof response.body.getReader !== "function") {
      onError?.(new Error("当前浏览器不支持流式读取局域网视频"));
      return;
    }

    onConnected?.();
    reader = response.body.getReader();
    // 使用 O(n) 精确预分配帧读取器，消除小块传输下的二次方内存复制（修复 I8）
    const frameReader = createBinaryJpegFrameReader(MJPEG_MAX_FRAME_BYTES);

    while (true) {
      const { value, done } = await reader.read();
      if (signal?.aborted) {
        onClose?.({ aborted: true });
        return;
      }
      if (value && value.byteLength > 0) {
        let aborted = false;
        frameReader.push(value, (jpegBytes) => {
          if (signal?.aborted) {
            aborted = true;
            return;
          }
          onFrame?.(new Blob([jpegBytes], { type: "image/jpeg" }));
        });
        if (aborted || signal?.aborted) {
          onClose?.({ aborted: true });
          return;
        }
      }
      if (done) {
        onClose?.({ aborted: Boolean(signal?.aborted) });
        return;
      }
    }
  } catch (err) {
    if (signal?.aborted || err?.name === "AbortError") {
      onClose?.({ aborted: true });
      return;
    }
    const wrapped = err instanceof Error ? err : new Error(String(err || "局域网视频连接中断"));
    onError?.(wrapped);
  } finally {
    if (reader) {
      try {
        await reader.cancel();
      } catch {
        // 忽略已关闭读取器的取消错误
      }
    }
  }
}

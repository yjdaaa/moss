import { useEffect, useRef, useState } from "react";
import { apiFetch, previewResourcePath } from "../../api/client.js";

const BITMAP_EXT_RE = /\.(png|jpe?g|bmp|gif|webp)(?:$|[?#])/i;

/** 判断路径是否指向可作为对比原图的位图文件（排除 latest_upload / svg / gcode 等）。 */
export function isBitmapImagePath(rawPath) {
  const text = String(rawPath || "").trim();
  if (!text) return false;
  return BITMAP_EXT_RE.test(text);
}

/**
 * 解析照片对比原图候选列表：
 * 1. 优先使用本次上传生成的本地缩略图 `thumbUrl`（零网络请求、保留完整原色）；
 * 2. 从历史作品回填且无本地缩略图时，依次尝试已有的 `/preview?path=` 接口读取原始上传文件与后端原图快照；
 * 3. 都取不到时返回空列表，界面退回只展示刻后预览，绝不留空白或破图。
 */
export function resolveOriginalPhotoCandidates({ thumbUrl = "", filePath = "", fallbackPath = "" } = {}) {
  const thumb = String(thumbUrl || "").trim();
  if (thumb) {
    return [{ key: `thumb:${thumb}`, kind: "direct", url: thumb }];
  }
  const seen = new Set();
  const out = [];
  for (const raw of [filePath, fallbackPath]) {
    const trimmed = String(raw || "").trim();
    if (!trimmed || seen.has(trimmed) || !isBitmapImagePath(trimmed)) continue;
    seen.add(trimmed);
    out.push({ key: `preview:${trimmed}`, kind: "preview", path: trimmed });
  }
  return out;
}

function decodeImageOk(url, signal) {
  return new Promise((resolve) => {
    if (!url || signal?.aborted || typeof Image === "undefined") {
      resolve(false);
      return;
    }
    const img = new Image();
    img.decoding = "async";
    let settled = false;
    const finish = (ok) => {
      if (settled) return;
      settled = true;
      signal?.removeEventListener?.("abort", onAbort);
      resolve(ok);
    };
    const onAbort = () => finish(false);
    signal?.addEventListener?.("abort", onAbort, { once: true });
    img.onload = () => finish((img.naturalWidth || img.width || 0) > 0 && (img.naturalHeight || img.height || 0) > 0);
    img.onerror = () => finish(false);
    img.src = url;
  });
}

/**
 * 加载并校验“刻张照片”的原图资源：
 * - 绝不吊销外部传入的 `thumbUrl`（其生命周期归 `useEngraveDraft`）；
 * - 仅回收本 hook 经 `apiFetch` 自建的 ObjectURL；
 * - 仅在换图或候选变化且尚未命中时重新加载，改雕刻参数不重复拉取。
 */
export function useOriginalPhoto({
  enabled = false,
  thumbUrl = "",
  filePath = "",
  fallbackPath = "",
} = {}) {
  const trimmedThumb = String(thumbUrl || "").trim();
  const trimmedPath = String(filePath || "").trim();
  const trimmedFallback = String(fallbackPath || "").trim();

  // 稳定照片标识：改雕刻参数（精细/反色/材料/宽度）时不变，换照片时改变
  const photoKey = trimmedThumb
    ? `thumb:${trimmedThumb}`
    : trimmedPath
      ? `path:${trimmedPath}`
      : trimmedFallback
        ? `src:${trimmedFallback}`
        : "";

  const [state, setState] = useState({
    url: "",
    ready: false,
    failed: false,
    sourceKey: "",
    photoKey: "",
  });

  const ownedUrlRef = useRef("");
  const loadedSourceKeyRef = useRef("");
  const seqRef = useRef(0);

  const replaceOwnedUrl = (nextOwned) => {
    const prev = ownedUrlRef.current;
    if (prev && prev !== nextOwned && prev.startsWith("blob:")) {
      URL.revokeObjectURL(prev);
    }
    ownedUrlRef.current = nextOwned && nextOwned.startsWith("blob:") ? nextOwned : "";
  };

  useEffect(() => () => {
    seqRef.current += 1;
    loadedSourceKeyRef.current = "";
    replaceOwnedUrl("");
  }, []);

  useEffect(() => {
    if (!enabled) {
      seqRef.current += 1;
      loadedSourceKeyRef.current = "";
      replaceOwnedUrl("");
      setState((prev) => (prev.url || prev.ready || prev.failed ? { url: "", ready: false, failed: false, sourceKey: "", photoKey: "" } : prev));
      return undefined;
    }

    const candidates = resolveOriginalPhotoCandidates({
      thumbUrl: trimmedThumb,
      filePath: trimmedPath,
      fallbackPath: trimmedFallback,
    });

    if (candidates.length === 0) {
      seqRef.current += 1;
      loadedSourceKeyRef.current = "";
      replaceOwnedUrl("");
      setState({ url: "", ready: false, failed: true, sourceKey: "", photoKey });
      return undefined;
    }

    // 已经从当前首选候选成功加载时，忽略后续 workflow 到达带来的 fallbackPath 变化
    if (loadedSourceKeyRef.current && candidates.some((c) => c.key === loadedSourceKeyRef.current)) {
      return undefined;
    }

    const seq = ++seqRef.current;
    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;

    loadedSourceKeyRef.current = "";
    replaceOwnedUrl("");
    setState({ url: "", ready: false, failed: false, sourceKey: "", photoKey });

    (async () => {
      for (const candidate of candidates) {
        if (seqRef.current !== seq || controller?.signal?.aborted) return;

        if (candidate.kind === "direct") {
          const ok = await decodeImageOk(candidate.url, controller?.signal);
          if (seqRef.current !== seq || controller?.signal?.aborted) return;
          if (ok) {
            loadedSourceKeyRef.current = candidate.key;
            setState({
              url: candidate.url,
              ready: true,
              failed: false,
              sourceKey: candidate.key,
              photoKey,
            });
            return;
          }
          continue;
        }

        try {
          const res = await apiFetch(previewResourcePath(candidate.path), { signal: controller?.signal });
          if (seqRef.current !== seq || controller?.signal?.aborted) return;
          if (!res.ok) continue;
          const contentType = String(res.headers?.get?.("content-type") || "").toLowerCase();
          if (contentType && !contentType.startsWith("image/")) continue;
          const blob = await res.blob();
          if (seqRef.current !== seq || controller?.signal?.aborted) return;
          if (!blob || blob.size <= 0) continue;
          const objUrl = URL.createObjectURL(blob);
          const ok = await decodeImageOk(objUrl, controller?.signal);
          if (seqRef.current !== seq || controller?.signal?.aborted) {
            URL.revokeObjectURL(objUrl);
            return;
          }
          if (!ok) {
            URL.revokeObjectURL(objUrl);
            continue;
          }
          replaceOwnedUrl(objUrl);
          loadedSourceKeyRef.current = candidate.key;
          setState({
            url: objUrl,
            ready: true,
            failed: false,
            sourceKey: candidate.key,
            photoKey,
          });
          return;
        } catch {
          if (seqRef.current !== seq || controller?.signal?.aborted) return;
        }
      }

      if (seqRef.current !== seq || controller?.signal?.aborted) return;
      loadedSourceKeyRef.current = "";
      replaceOwnedUrl("");
      setState({ url: "", ready: false, failed: true, sourceKey: "", photoKey });
    })();

    return () => {
      controller?.abort();
    };
  }, [enabled, trimmedThumb, trimmedPath, trimmedFallback, photoKey]);

  const markBroken = () => {
    seqRef.current += 1;
    loadedSourceKeyRef.current = "";
    replaceOwnedUrl("");
    setState((prev) => (prev.ready || prev.url ? { url: "", ready: false, failed: true, sourceKey: "", photoKey: prev.photoKey } : prev));
  };

  return {
    url: state.url,
    ready: state.ready,
    failed: state.failed,
    photoKey: state.photoKey || photoKey,
    markBroken,
  };
}

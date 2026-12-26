import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, fetchPreviewText, fetchTwinBundle } from "../../api/client.js";
import { decodeTwinBundle } from "../../twin/twinBundle.js";
import { parseGcodeAsync } from "../../twin/gcodeWorkerClient.js";
import { hasToolpathGeometry, parseGcodeToolpath } from "../../twinState.js";

/** 文本回退解析体积上限：避免极大 G-code 在浏览器里撑爆内存。 */
export const MAX_TWIN_GCODE_TEXT_BYTES = 32 * 1024 * 1024;

/** 无法折叠为光栅的纯矢量段数上限：超出后提示路线过大，避免卡死 WebGL 与屏幕急停。 */
export const MAX_TWIN_VECTOR_SEGMENTS = 1_500_000;

export const TWIN_TOOLPATH_ERRORS = Object.freeze({
  empty: "还没有可显示的雕刻路线",
  tooLarge: "雕刻路线太大，暂不支持在浏览器里立体查看，不影响正常雕刻。",
  loadFailed: "暂时读不到这份作品的雕刻路线",
});

function isTooLargeError(err) {
  const msg = String(err?.message || err || "");
  return /超过(?:单边)?上限|超过上限|too\s*large|413|payload/i.test(msg);
}

function isToolpathTooLarge(toolpath) {
  if (!toolpath) return false;
  if (toolpath.raster) return false;
  const packedCount = toolpath.packed?.count || 0;
  const segCount = Array.isArray(toolpath.segments) ? toolpath.segments.length : 0;
  return Math.max(packedCount, segCount) > MAX_TWIN_VECTOR_SEGMENTS;
}

function resolveGcodeFile(source) {
  return source?.artifacts?.gcode_file || source?.gcode_file || source?.gcodeFile || "";
}

function resolvePowerScale(source) {
  return Number(source?.artifacts?.actual_params?.power_scale ?? source?.powerScale) || 1000;
}

function resolveLayers(source) {
  return source?.artifacts?.layers ?? source?.layers;
}

/**
 * 纯异步刀路加载器：优先拉取二进制 MTPB 包，失败或外部 `.gcode` 缺少注释图层元数据时平滑回退文本预览 + Worker 解析。
 * 支持直接传入已解析 `toolpath` 或内联 `gcodeText`（供样张与测试复用，零额外请求）。
 */
export async function loadTwinToolpathSource(source, deps = {}) {
  const {
    signal,
    fetchBundle = fetchTwinBundle,
    fetchText = fetchPreviewText,
    decodeBundle = decodeTwinBundle,
    parseAsync = parseGcodeAsync,
    maxTextBytes = MAX_TWIN_GCODE_TEXT_BYTES,
  } = deps;

  if (!source || typeof source !== "object") {
    return { ok: false, kind: "empty", error: TWIN_TOOLPATH_ERRORS.empty };
  }

  if (source.tooLarge === true) {
    return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
  }

  if (source.toolpath) {
    if (isToolpathTooLarge(source.toolpath)) {
      return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
    }
    if (!hasToolpathGeometry(source.toolpath)) {
      return { ok: false, kind: "empty", error: TWIN_TOOLPATH_ERRORS.empty };
    }
    return {
      ok: true,
      loaded: {
        workflow: source.workflow ?? source,
        gcodeText: typeof source.gcodeText === "string" ? source.gcodeText : "",
        prebuiltToolpath: source.toolpath,
      },
    };
  }

  if (typeof source.gcodeText === "string") {
    if (source.gcodeText.length > maxTextBytes) {
      return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
    }
    if (!source.gcodeText.trim()) {
      return { ok: false, kind: "empty", error: TWIN_TOOLPATH_ERRORS.empty };
    }
    const parsed = await parseAsync(source.gcodeText, {
      powerScale: resolvePowerScale(source),
      layers: resolveLayers(source),
    });
    if (isToolpathTooLarge(parsed)) {
      return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
    }
    if (!hasToolpathGeometry(parsed)) {
      return { ok: false, kind: "empty", error: TWIN_TOOLPATH_ERRORS.empty };
    }
    return {
      ok: true,
      loaded: {
        workflow: source.workflow ?? source,
        gcodeText: source.gcodeText,
        prebuiltToolpath: parsed,
      },
    };
  }

  const workflowId = String(source.workflow_id || "").trim();
  const gcodeFile = resolveGcodeFile(source);
  if (!workflowId && !gcodeFile) {
    return { ok: false, kind: "empty", error: TWIN_TOOLPATH_ERRORS.empty };
  }

  // 1. 优先拉取后端 MTPB v1 二进制刀路包（免数十 MB 文本下载与解析）
  let bundleFailedTooLarge = false;
  if (workflowId) {
    const bundleRes = await fetchBundle(workflowId, { timeoutMs: DEFAULT_READ_TIMEOUT_MS, signal });
    if (signal?.aborted) return { ok: false, aborted: true, kind: "aborted", error: "" };
    if (bundleRes.status === 413) {
      return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
    }
    if (bundleRes.ok && bundleRes.buffer) {
      try {
        const decoded = decodeBundle(bundleRes.buffer, { layers: resolveLayers(source) });
        // 外部上传的 `.gcode` 绝不把不可信注释写入后端 `artifacts.layers`（防审批卡欺骗），
        // 若二进制段标记含 `; LAYER` 图层号（`!== 15`），则透明回退后台 Worker 仅在孪生视图恢复图层徽章
        const missingCommentLayerMeta =
          gcodeFile &&
          (!Array.isArray(resolveLayers(source)) || resolveLayers(source).length === 0) &&
          decoded.packed?.count > 0 &&
          decoded.packed.flagsU8.some((fl) => (fl >>> 4) !== 15);
        if (!missingCommentLayerMeta) {
          if (isToolpathTooLarge(decoded)) {
            return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
          }
          if (hasToolpathGeometry(decoded)) {
            return {
              ok: true,
              loaded: {
                workflow: source,
                gcodeText: "",
                prebuiltToolpath: decoded,
              },
            };
          }
        }
      } catch (err) {
        if (isTooLargeError(err)) {
          bundleFailedTooLarge = true;
        }
      }
    }
  }

  if (bundleFailedTooLarge && !gcodeFile) {
    return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
  }
  if (!gcodeFile) {
    return { ok: false, kind: "load_failed", error: TWIN_TOOLPATH_ERRORS.loadFailed };
  }

  // 2. 回退文本预览 + 后台 Web Worker 紧缩解析
  const res = await fetchText(gcodeFile, { signal });
  if (signal?.aborted) return { ok: false, aborted: true, kind: "aborted", error: "" };
  if (res.status === 413) {
    return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
  }
  if (!res.ok) {
    return {
      ok: false,
      kind: bundleFailedTooLarge ? "too_large" : "load_failed",
      error: bundleFailedTooLarge ? TWIN_TOOLPATH_ERRORS.tooLarge : (res.error || TWIN_TOOLPATH_ERRORS.loadFailed),
    };
  }
  const text = typeof res.text === "string" ? res.text : "";
  if (text.length > maxTextBytes) {
    return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
  }
  if (!text.trim()) {
    return { ok: false, kind: "empty", error: TWIN_TOOLPATH_ERRORS.empty };
  }
  const parsed = await parseAsync(text, {
    powerScale: resolvePowerScale(source),
    layers: resolveLayers(source),
  });
  if (signal?.aborted) return { ok: false, aborted: true, kind: "aborted", error: "" };
  if (isToolpathTooLarge(parsed)) {
    return { ok: false, kind: "too_large", error: TWIN_TOOLPATH_ERRORS.tooLarge };
  }
  if (!hasToolpathGeometry(parsed)) {
    return { ok: false, kind: "empty", error: TWIN_TOOLPATH_ERRORS.empty };
  }
  return {
    ok: true,
    loaded: {
      workflow: source,
      gcodeText: text,
      prebuiltToolpath: parsed,
    },
  };
}

/**
 * 立体查看刀路加载 hook：
 * - 自动模式：传入 `source` 与 `enabled: true` 时自动加载并在关闭或切换源时作废旧请求，绝不自动猜测最近任务或退回演示刀路；
 * - 命令式模式：旧 TwinPage 传 `source = null, initialSource` 并调用 `loadWorkflow` / `setManualSource` 保持原交互。
 */
export function useTwinToolpath(
  source = null,
  {
    enabled = true,
    initialSource = null,
    preserveOnError = false,
  } = {},
) {
  const [loadedSource, setLoadedSource] = useState(() => (
    initialSource || {
      workflow: null,
      gcodeText: "",
      prebuiltToolpath: null,
    }
  ));
  const [status, setStatus] = useState(() => (initialSource ? "ready" : "idle"));
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [errorKind, setErrorKind] = useState("");
  const [reloadTick, setReloadTick] = useState(0);

  const loadSeqRef = useRef(0);
  const abortRef = useRef(null);

  const invalidatePendingLoads = useCallback(() => {
    loadSeqRef.current += 1;
    abortRef.current?.abort();
    abortRef.current = null;
    setLoading(false);
    return loadSeqRef.current;
  }, []);

  const setManualSource = useCallback((nextSource) => {
    loadSeqRef.current += 1;
    abortRef.current?.abort();
    abortRef.current = null;
    setLoading(false);
    setError("");
    setErrorKind("");
    setStatus("ready");
    setLoadedSource(nextSource);
  }, []);

  const loadWorkflow = useCallback(async (wf, { onCommitted = null } = {}) => {
    if (!wf) return false;
    const seq = ++loadSeqRef.current;
    abortRef.current?.abort();
    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    abortRef.current = controller;

    const gcodeFile = resolveGcodeFile(wf);
    if (!gcodeFile && !wf.workflow_id && typeof wf.gcodeText !== "string" && !wf.toolpath && !wf.tooLarge) {
      if (seq === loadSeqRef.current) {
        setLoading(false);
        if (!preserveOnError) {
          setLoadedSource({ workflow: null, gcodeText: "", prebuiltToolpath: null });
          setStatus("empty");
          setError(TWIN_TOOLPATH_ERRORS.empty);
          setErrorKind("empty");
        }
      }
      return false;
    }

    setLoading(true);
    setStatus("loading");
    setError("");
    setErrorKind("");
    try {
      const outcome = await loadTwinToolpathSource(wf, { signal: controller?.signal });
      if (seq !== loadSeqRef.current || outcome.aborted) return false;
      if (outcome.ok) {
        setLoadedSource(outcome.loaded);
        setStatus("ready");
        setError("");
        setErrorKind("");
        onCommitted?.(wf, outcome.loaded);
        return true;
      }
      if (!preserveOnError) {
        setLoadedSource({ workflow: null, gcodeText: "", prebuiltToolpath: null });
        setStatus(outcome.kind === "empty" ? "empty" : outcome.kind === "too_large" ? "too_large" : "error");
        setError(outcome.error || TWIN_TOOLPATH_ERRORS.loadFailed);
        setErrorKind(outcome.kind || "load_failed");
      }
      return false;
    } catch (err) {
      if (seq !== loadSeqRef.current) return false;
      if (!preserveOnError) {
        const kind = isTooLargeError(err) ? "too_large" : "load_failed";
        setLoadedSource({ workflow: null, gcodeText: "", prebuiltToolpath: null });
        setStatus(kind === "too_large" ? "too_large" : "error");
        setError(kind === "too_large" ? TWIN_TOOLPATH_ERRORS.tooLarge : (err?.message || TWIN_TOOLPATH_ERRORS.loadFailed));
        setErrorKind(kind);
      }
      return false;
    } finally {
      if (seq === loadSeqRef.current) {
        if (abortRef.current === controller) abortRef.current = null;
        setLoading(false);
      }
    }
  }, [preserveOnError]);

  const workflowIdKey = source?.workflow_id || "";
  const gcodeFileKey = resolveGcodeFile(source);
  const inlineGcodeKey = typeof source?.gcodeText === "string" ? source.gcodeText : null;
  const directToolpath = source?.toolpath || null;
  const explicitTooLarge = Boolean(source?.tooLarge);
  const sourceRef = useRef(source);
  sourceRef.current = source;

  // 自动监听 source 变化：仅在传了 source 或非命令式使用时生效
  useEffect(() => {
    if (preserveOnError) return undefined;
    if (!enabled) {
      invalidatePendingLoads();
      return undefined;
    }
    const current = sourceRef.current;
    if (!current) {
      invalidatePendingLoads();
      setLoadedSource({ workflow: null, gcodeText: "", prebuiltToolpath: null });
      setStatus("empty");
      setError(TWIN_TOOLPATH_ERRORS.empty);
      setErrorKind("empty");
      return undefined;
    }
    void loadWorkflow(current);
    return () => {
      abortRef.current?.abort();
    };
  }, [
    enabled,
    preserveOnError,
    workflowIdKey,
    gcodeFileKey,
    inlineGcodeKey,
    directToolpath,
    explicitTooLarge,
    reloadTick,
    invalidatePendingLoads,
    loadWorkflow,
  ]);

  useEffect(() => () => {
    loadSeqRef.current += 1;
    abortRef.current?.abort();
    abortRef.current = null;
  }, []);

  const retry = useCallback(() => {
    setReloadTick((n) => n + 1);
  }, []);

  const toolpath = useMemo(() => {
    if (loadedSource.prebuiltToolpath) return loadedSource.prebuiltToolpath;
    if (!loadedSource.gcodeText) return null;
    const scale = resolvePowerScale(loadedSource.workflow);
    return parseGcodeToolpath(loadedSource.gcodeText, {
      powerScale: scale,
      layers: resolveLayers(loadedSource.workflow),
    });
  }, [loadedSource]);

  return {
    loadedSource,
    workflow: loadedSource.workflow,
    gcodeText: loadedSource.gcodeText,
    toolpath,
    status,
    loading,
    error,
    errorKind,
    loadWorkflow,
    setManualSource,
    invalidatePendingLoads,
    retry,
  };
}

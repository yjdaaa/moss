import { useEffect, useRef, useState } from "react";
import { burnPaletteFor, encodeRgbaToBlobUrl, loadSourceRgba, processBurnPixels } from "./burnArt.js";

/**
 * 共用烧灼图 React Hook（创作弹层与首页封面共用）：
 * - 所有后端预览路径一律经 `apiFetch` 鉴权取图，绝不绕过会话/Bearer 令牌；
 * - 同源换材料时直接复用内存像素缓存重新上色，零网络请求、零闪烁；
 * - 每次依赖变化或卸载时中止在途请求并释放旧 ObjectURL。
 */
export function useBurnArt({ source = "", material = "", maxSize = 1024 } = {}) {
  const palette = burnPaletteFor(material);
  const [state, setState] = useState({
    url: "",
    source: "",
    loading: Boolean(source),
    failed: false,
    isTransparent: undefined,
    width: 0,
    height: 0,
    blend: palette.blend,
    kind: palette.kind,
  });

  const ownedUrlRef = useRef("");
  const sourcePixelsRef = useRef(null);
  const seqRef = useRef(0);

  const replaceOwnedUrl = (nextUrl) => {
    const prev = ownedUrlRef.current;
    if (prev && prev !== nextUrl && prev.startsWith("blob:")) {
      URL.revokeObjectURL(prev);
    }
    ownedUrlRef.current = nextUrl && nextUrl.startsWith("blob:") ? nextUrl : "";
  };

  useEffect(() => () => {
    seqRef.current += 1;
    replaceOwnedUrl("");
    sourcePixelsRef.current = null;
  }, []);

  useEffect(() => {
    const trimmed = String(source || "").trim();
    const nextPalette = burnPaletteFor(material);
    const seq = ++seqRef.current;

    if (!trimmed) {
      replaceOwnedUrl("");
      sourcePixelsRef.current = null;
      setState({
        url: "",
        source: "",
        loading: false,
        failed: false,
        isTransparent: undefined,
        width: 0,
        height: 0,
        blend: nextPalette.blend,
        kind: nextPalette.kind,
      });
      return undefined;
    }

    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    const sameSource =
      sourcePixelsRef.current
      && sourcePixelsRef.current.source === trimmed
      && sourcePixelsRef.current.maxSize === maxSize;

    setState((prev) => ({
      ...prev,
      loading: true,
      failed: false,
      blend: nextPalette.blend,
      kind: nextPalette.kind,
      ...(prev.source !== trimmed ? { url: "", source: trimmed, isTransparent: undefined } : {}),
    }));

    (async () => {
      try {
        let pixels = sameSource ? sourcePixelsRef.current : null;
        if (!pixels) {
          const loaded = await loadSourceRgba(trimmed, { signal: controller?.signal, maxSize });
          if (seqRef.current !== seq || controller?.signal?.aborted) return;
          if (!loaded) {
            replaceOwnedUrl("");
            sourcePixelsRef.current = null;
            setState({
              url: "",
              source: trimmed,
              loading: false,
              failed: true,
              isTransparent: undefined,
              width: 0,
              height: 0,
              blend: nextPalette.blend,
              kind: nextPalette.kind,
            });
            return;
          }
          pixels = { source: trimmed, maxSize, ...loaded };
          sourcePixelsRef.current = pixels;
        }

        const processed = processBurnPixels(pixels.rgba, pixels.width, pixels.height, {
          kind: nextPalette.kind,
          cropTransparent: true,
        });
        if (seqRef.current !== seq || controller?.signal?.aborted) return;

        if (processed.empty) {
          replaceOwnedUrl("");
          setState({
            url: "",
            source: trimmed,
            loading: false,
            failed: true,
            isTransparent: processed.isTransparent,
            width: 0,
            height: 0,
            blend: processed.blend,
            kind: processed.kind,
          });
          return;
        }

        const nextUrl = await encodeRgbaToBlobUrl(processed, controller?.signal);
        if (seqRef.current !== seq || controller?.signal?.aborted) {
          if (nextUrl && nextUrl.startsWith("blob:")) URL.revokeObjectURL(nextUrl);
          return;
        }

        if (!nextUrl) {
          replaceOwnedUrl("");
          setState({
            url: "",
            source: trimmed,
            loading: false,
            failed: true,
            isTransparent: processed.isTransparent,
            width: 0,
            height: 0,
            blend: processed.blend,
            kind: processed.kind,
          });
          return;
        }

        replaceOwnedUrl(nextUrl);
        setState({
          url: nextUrl,
          source: trimmed,
          loading: false,
          failed: false,
          isTransparent: processed.isTransparent,
          width: processed.width,
          height: processed.height,
          blend: processed.blend,
          kind: processed.kind,
        });
      } catch (_err) {
        if (seqRef.current !== seq || controller?.signal?.aborted) return;
        replaceOwnedUrl("");
        setState({
          url: "",
          source: trimmed,
          loading: false,
          failed: true,
          isTransparent: undefined,
          width: 0,
          height: 0,
          blend: nextPalette.blend,
          kind: nextPalette.kind,
        });
      }
    })();

    return () => {
      controller?.abort();
    };
  }, [source, material, maxSize]);

  return state;
}

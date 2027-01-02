import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { safeBrowserStorage } from "../../shared/engrave/drawConnection.js";
import { usePhoneLayout, useTabletLayout } from "../../shared/lib/phoneLayout.js";
import {
  BOARD_OVERFLOW_MESSAGE,
  boardSceneRect,
  computeInitialBoardCenter,
  isPatternOutsideBoard,
  nudgeBoardPosition,
  nudgeBoardSize,
  readDrawBoard,
  resolveDrawBoardScale,
  validateBoardDimensionMm,
  writeDrawBoard,
} from "./drawBoard.js";
import { fitDrawContent } from "./fitDrawContent.js";

/** 触屏端画布已挂载但 /api/draw/state 迟迟未返回时，超过此上限先按当前画布暂对齐并显示材料板（不锁死恢复后的正式重居中）。 */
const PROVISIONAL_BOARD_FALLBACK_MS = 600;

/**
 * 画板材料板状态与真实毫米比例换算 Hook：
 * - 板子不是 Excalidraw 元素，位置、尺寸、锁定状态只存本机 localStorage（不发请求、不改 sceneRev、不让预览过期）；
 * - 未保存过位置时：已有图案对齐图案中心，空画布对齐画布视口中心；
 * - 换材料只换样图和名字，不改尺寸和位置。
 */
export function useDrawBoard({
  active = true,
  canvasReady = false,
  sceneHydrated = false,
  stageRef = null,
  userViewportTouchedRef = null,
  excalidrawAPI,
  canvasElements,
  hasAssignedLayers,
  assignedElements,
  form,
  maxWidthMm,
  maxHeightMm,
  workflowId,
  previewStale,
  jobSummary,
  result,
  sceneDirtyRef,
}) {
  const phoneLayout = usePhoneLayout();
  const tabletLayout = useTabletLayout();
  const touchAutoFit = phoneLayout || tabletLayout;
  const initialRecord = useMemo(() => readDrawBoard(safeBrowserStorage()), []);
  const userTouchedRef = useRef(initialRecord.saved);
  const localViewportTouchedRef = useRef(false);
  const viewportTouchedRef = userViewportTouchedRef || localViewportTouchedRef;
  const programmaticFitCountRef = useRef(0);
  const alignedProvisionalRef = useRef(
    !initialRecord.saved && Boolean(computeInitialBoardCenter({ patternBounds: null })),
  );
  const provisionalFitDoneRef = useRef(false);
  const hydratedFitDoneRef = useRef(false);
  const [provisionalReady, setProvisionalReady] = useState(() => !touchAutoFit);
  const [provisionalFitSettled, setProvisionalFitSettled] = useState(false);
  const [hydratedFitSettled, setHydratedFitSettled] = useState(() => !touchAutoFit);

  const previewReady = Boolean(workflowId && !previewStale);
  const rawPreviewW = previewReady
    ? Number(jobSummary?.actual_width_mm ?? result?.result?.artifacts?.width_mm)
    : NaN;
  const rawPreviewH = previewReady
    ? Number(jobSummary?.actual_height_mm ?? result?.result?.artifacts?.height_mm)
    : NaN;
  const rawCanvasMmPerUnit = previewReady
    ? Number(result?.result?.artifacts?.canvas_mm_per_unit)
    : NaN;
  const previewAutoFitted = Boolean(previewReady && result?.result?.artifacts?.auto_fitted);
  const hasPreviewDims = Number.isFinite(rawPreviewW) && rawPreviewW > 0 && Number.isFinite(rawPreviewH) && rawPreviewH > 0;
  const previewW = hasPreviewDims ? rawPreviewW : null;
  const previewH = hasPreviewDims ? rawPreviewH : null;
  const previewCanvasMmPerUnit = Number.isFinite(rawCanvasMmPerUnit) && rawCanvasMmPerUnit > 0
    ? rawCanvasMmPerUnit
    : null;

  const scale = useMemo(
    () =>
      resolveDrawBoardScale({
        elements: canvasElements,
        hasAssignedLayers,
        assignedElements,
        form,
        maxWidthMm,
        maxHeightMm,
        previewSize: (previewW && previewH) || previewCanvasMmPerUnit
          ? {
              widthMm: previewW,
              heightMm: previewH,
              canvasMmPerUnit: previewCanvasMmPerUnit,
              autoFitted: previewAutoFitted,
            }
          : null,
      }),
    [
      canvasElements,
      hasAssignedLayers,
      assignedElements,
      form,
      maxWidthMm,
      maxHeightMm,
      previewW,
      previewH,
      previewCanvasMmPerUnit,
      previewAutoFitted,
    ],
  );

  const [board, setBoard] = useState(() => {
    if (initialRecord.cx !== null && initialRecord.cy !== null) {
      alignedProvisionalRef.current = false;
      return {
        widthMm: initialRecord.widthMm,
        heightMm: initialRecord.heightMm,
        cx: initialRecord.cx,
        cy: initialRecord.cy,
        locked: initialRecord.locked,
      };
    }
    const center = computeInitialBoardCenter({ patternBounds: scale.patternBounds });
    alignedProvisionalRef.current = Boolean(center);
    return {
      widthMm: initialRecord.widthMm,
      heightMm: initialRecord.heightMm,
      cx: center ? center.cx : null,
      cy: center ? center.cy : null,
      locked: initialRecord.locked,
    };
  });

  const boardRef = useRef(board);
  boardRef.current = board;
  const scaleRef = useRef(scale);
  scaleRef.current = scale;

  const autoFitInitial = touchAutoFit || Boolean(scale.patternBounds);

  // 触屏端画布已出现但后端 /api/draw/state 超过封顶时间仍未返回时，允许先按当前画布暂对齐并显示材料板。
  useEffect(() => {
    if (!touchAutoFit || sceneHydrated || provisionalReady) return undefined;
    if (!active || !canvasReady || !excalidrawAPI) return undefined;
    const timer = window.setTimeout(() => {
      setProvisionalReady(true);
    }, PROVISIONAL_BOARD_FALLBACK_MS);
    return () => window.clearTimeout(timer);
  }, [touchAutoFit, active, canvasReady, sceneHydrated, provisionalReady, excalidrawAPI]);

  const needsPosition = !Number.isFinite(board.cx) || !Number.isFinite(board.cy);
  const restoredTargetCenter =
    !userTouchedRef.current
    && alignedProvisionalRef.current
    && !sceneDirtyRef?.current
    && scale.patternBounds
      ? computeInitialBoardCenter({ patternBounds: scale.patternBounds })
      : null;
  const shouldAlignRestored = Boolean(
    restoredTargetCenter
    && (board.cx !== restoredTargetCenter.cx || board.cy !== restoredTargetCenter.cy),
  );
  const boardAligned = !needsPosition && !shouldAlignRestored;

  // 没有保存过位置时：
  // - 电脑端立即可按当前画布（已有图案或空画布中心）暂对齐并显示，不等 /api/draw/state；
  // - 触屏端在 /api/draw/state 正常快速返回时直接对齐恢复后的场景，若后端迟迟不回则在封顶时间后先按当前画布暂对齐；
  // - 远端场景随后真正恢复完成时，只要用户未拖改过板子或画过新图，均重新对齐到恢复后的图案中心并结束暂对齐态。
  useEffect(() => {
    if (sceneHydrated && !shouldAlignRestored && !needsPosition) {
      alignedProvisionalRef.current = false;
      return undefined;
    }
    if (!needsPosition && !shouldAlignRestored) return undefined;

    const tryAlign = (appState) => {
      const center = computeInitialBoardCenter({
        patternBounds: scaleRef.current.patternBounds,
        appState,
      });
      if (!center) return false;
      alignedProvisionalRef.current = !sceneHydrated;
      setBoard((prev) => {
        if (prev.cx === center.cx && prev.cy === center.cy) return prev;
        return { ...prev, cx: center.cx, cy: center.cy };
      });
      return true;
    };

    if (scale.patternBounds) {
      tryAlign(null);
      return undefined;
    }
    const canAlignEmpty = !touchAutoFit || sceneHydrated || provisionalReady;
    if (!active || !canAlignEmpty || !excalidrawAPI) return undefined;
    if (tryAlign(excalidrawAPI.getAppState?.())) return undefined;
    return excalidrawAPI.onChange?.((_elements, appState) => {
      if (Number.isFinite(boardRef.current.cx) && Number.isFinite(boardRef.current.cy)) return;
      tryAlign(appState);
    });
  }, [active, touchAutoFit, sceneHydrated, provisionalReady, needsPosition, shouldAlignRestored, excalidrawAPI, scale.patternBounds, sceneDirtyRef]);

  const persistBoard = useCallback((next) => {
    userTouchedRef.current = true;
    alignedProvisionalRef.current = false;
    writeDrawBoard(safeBrowserStorage(), next);
  }, []);

  const updateBoard = useCallback(
    (updater, { persist = true } = {}) => {
      setBoard((prev) => {
        const next = typeof updater === "function" ? updater(prev) : { ...prev, ...updater };
        if (!next || next === prev) return prev;
        boardRef.current = next;
        if (persist) persistBoard(next);
        return next;
      });
    },
    [persistBoard],
  );

  const setBoardDimensions = useCallback(
    (patch) => {
      updateBoard((prev) => {
        let widthMm = prev.widthMm;
        let heightMm = prev.heightMm;
        if ("widthMm" in patch) {
          const check = validateBoardDimensionMm(patch.widthMm);
          if (!check.valid) return prev;
          widthMm = check.value;
        }
        if ("heightMm" in patch) {
          const check = validateBoardDimensionMm(patch.heightMm);
          if (!check.valid) return prev;
          heightMm = check.value;
        }
        if (widthMm === prev.widthMm && heightMm === prev.heightMm) return prev;
        return { ...prev, widthMm, heightMm };
      });
    },
    [updateBoard],
  );

  const setBoardLocked = useCallback(
    (locked) => {
      updateBoard((prev) => (prev.locked === Boolean(locked) ? prev : { ...prev, locked: Boolean(locked) }));
    },
    [updateBoard],
  );

  const toggleBoardLock = useCallback(() => {
    updateBoard((prev) => ({ ...prev, locked: !prev.locked }));
  }, [updateBoard]);

  const nudgePosition = useCallback(
    (dxMm, dyMm) => {
      updateBoard((prev) => nudgeBoardPosition(prev, dxMm, dyMm, scaleRef.current.pxPerMm));
    },
    [updateBoard],
  );

  const nudgeSize = useCallback(
    (dWidthMm, dHeightMm) => {
      updateBoard((prev) => nudgeBoardSize(prev, dWidthMm, dHeightMm, scaleRef.current.pxPerMm));
    },
    [updateBoard],
  );

  const boardRect = useMemo(() => boardSceneRect(board, scale.pxPerMm), [board, scale.pxPerMm]);
  const boardRectRef = useRef(boardRect);
  boardRectRef.current = boardRect;

  const overflowing = useMemo(
    () => isPatternOutsideBoard(scale.patternBounds, boardRect, scale.pxPerMm),
    [scale.patternBounds, boardRect, scale.pxPerMm],
  );

  const markUserViewportTouched = useCallback(() => {
    viewportTouchedRef.current = true;
    provisionalFitDoneRef.current = true;
    hydratedFitDoneRef.current = true;
    setProvisionalFitSettled(true);
    setHydratedFitSettled(true);
  }, [viewportTouchedRef]);

  const runProgrammaticFit = useCallback(
    (elements = null) => {
      if (!excalidrawAPI) return false;
      programmaticFitCountRef.current += 1;
      let ok = false;
      try {
        ok = fitDrawContent(excalidrawAPI, elements, boardRectRef.current);
      } finally {
        window.setTimeout(() => {
          programmaticFitCountRef.current = Math.max(0, programmaticFitCountRef.current - 1);
        }, 0);
      }
      return ok;
    },
    [excalidrawAPI],
  );

  const fitView = useCallback(
    (elements = null) => {
      if (!excalidrawAPI) return false;
      markUserViewportTouched();
      return runProgrammaticFit(elements);
    },
    [excalidrawAPI, markUserViewportTouched, runProgrammaticFit],
  );

  // 用户主动在画布上滚轮或触摸平移/缩放后立即记为已接管视口：暂显后及远端迟到恢复完成时均不再强拉视口。
  useEffect(() => {
    if (!excalidrawAPI) return undefined;
    const stageEl = stageRef?.current;
    if (!stageEl) return undefined;
    let activePointers = 0;
    let wheelArmedUntil = -Infinity;
    const onWheel = () => {
      wheelArmedUntil = performance.now() + 150;
    };
    const onDown = (event) => {
      if (event.target?.closest?.(".excalidraw")) {
        activePointers += 1;
      }
    };
    const onUp = () => {
      if (activePointers > 0) activePointers -= 1;
    };
    stageEl.addEventListener("wheel", onWheel, { passive: true });
    stageEl.addEventListener("touchstart", onDown, { passive: true });
    stageEl.addEventListener("touchend", onUp, { passive: true });
    stageEl.addEventListener("touchcancel", onUp, { passive: true });
    stageEl.addEventListener("pointerdown", onDown, { passive: true });
    window.addEventListener("pointerup", onUp, { passive: true });
    window.addEventListener("pointercancel", onUp, { passive: true });
    const offScroll = excalidrawAPI.onScrollChange?.(() => {
      if (programmaticFitCountRef.current > 0) return;
      if (activePointers > 0 || performance.now() <= wheelArmedUntil) {
        markUserViewportTouched();
      }
    });
    return () => {
      stageEl.removeEventListener("wheel", onWheel);
      stageEl.removeEventListener("touchstart", onDown);
      stageEl.removeEventListener("touchend", onUp);
      stageEl.removeEventListener("touchcancel", onUp);
      stageEl.removeEventListener("pointerdown", onDown);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      offScroll?.();
    };
  }, [excalidrawAPI, stageRef, markUserViewportTouched]);

  // 首次居中：
  // - 触屏端（手机与平板）：若 /api/draw/state 超时未回先暂居中一次，远端恢复后再正式居中一次；
  // - 电脑端：首次进入含图形的画板时，若视口停在默认原点且用户未动过视口/板子/画布，自动把内容与材料板放进可视区中间；
  // - 用户只要主动平移/缩放、拖过板子或画过图，就不再干预视口。
  useEffect(() => {
    if (!autoFitInitial) {
      if (!touchAutoFit && sceneHydrated) {
        provisionalFitDoneRef.current = true;
        hydratedFitDoneRef.current = true;
      }
      setHydratedFitSettled(true);
      return undefined;
    }
    const stage = sceneHydrated ? "hydrated" : provisionalReady ? "provisional" : "";
    if (!stage) return undefined;
    const doneRef = stage === "hydrated" ? hydratedFitDoneRef : provisionalFitDoneRef;
    const setSettled = stage === "hydrated" ? setHydratedFitSettled : setProvisionalFitSettled;
    if (doneRef.current) {
      setSettled(true);
      return undefined;
    }
    if (viewportTouchedRef.current || userTouchedRef.current || sceneDirtyRef?.current) {
      provisionalFitDoneRef.current = true;
      hydratedFitDoneRef.current = true;
      setProvisionalFitSettled(true);
      setHydratedFitSettled(true);
      return undefined;
    }
    if (!active || !excalidrawAPI || !boardAligned || !boardRect) {
      return undefined;
    }
    // 电脑端若已保存非默认视口偏移/缩放，说明用户上次已主动摆放视口，不得再自动移动
    if (!touchAutoFit && !provisionalFitDoneRef.current) {
      const app = excalidrawAPI.getAppState?.();
      const hasSavedViewport = Boolean(
        app
        && (Math.abs(Number(app.scrollX) || 0) > 1
          || Math.abs(Number(app.scrollY) || 0) > 1
          || Math.abs((Number(app.zoom?.value) || 1) - 1) > 0.01),
      );
      if (hasSavedViewport) {
        viewportTouchedRef.current = true;
        provisionalFitDoneRef.current = true;
        hydratedFitDoneRef.current = true;
        setProvisionalFitSettled(true);
        setHydratedFitSettled(true);
        return undefined;
      }
    }

    let cancelled = false;
    let fitIssued = false;
    let settleRaf = 0;
    let offFitScroll = null;
    let offFitChange = null;
    let offResizeChange = null;

    const markSettled = () => {
      if (cancelled) return;
      offFitScroll?.();
      offFitChange?.();
      offFitScroll = null;
      offFitChange = null;
      if (settleRaf) {
        window.cancelAnimationFrame(settleRaf);
        settleRaf = 0;
      }
      setSettled(true);
    };

    const tryRunFit = () => {
      if (cancelled || fitIssued || doneRef.current) return true;
      const appState = excalidrawAPI.getAppState?.();
      if (!(appState?.width > 0 && appState?.height > 0)) return false;
      offFitScroll = excalidrawAPI.onScrollChange?.(() => {
        if (fitIssued) markSettled();
      }) || null;
      offFitChange = excalidrawAPI.onChange?.(() => {
        if (fitIssued) markSettled();
      }) || null;
      fitIssued = true;
      if (!runProgrammaticFit(null)) {
        fitIssued = false;
        offFitScroll?.();
        offFitChange?.();
        offFitScroll = null;
        offFitChange = null;
        return false;
      }
      doneRef.current = true;
      offResizeChange?.();
      offResizeChange = null;
      settleRaf = window.requestAnimationFrame(() => {
        settleRaf = window.requestAnimationFrame(markSettled);
      });
      return true;
    };

    if (!tryRunFit()) {
      offResizeChange = excalidrawAPI.onChange?.(() => {
        tryRunFit();
      }) || null;
    }

    return () => {
      cancelled = true;
      offFitScroll?.();
      offFitChange?.();
      offResizeChange?.();
      if (settleRaf) window.cancelAnimationFrame(settleRaf);
    };
  }, [autoFitInitial, touchAutoFit, active, excalidrawAPI, sceneHydrated, provisionalReady, boardAligned, boardRect, runProgrammaticFit, viewportTouchedRef, sceneDirtyRef]);

  const touchFitSettled = sceneHydrated
    ? hydratedFitSettled || provisionalFitSettled
    : provisionalFitSettled;

  return {
    board,
    scale,
    boardRect,
    viewReady: Boolean(boardRect) && (!touchAutoFit || touchFitSettled),
    overflowing,
    overflowMessage: overflowing ? BOARD_OVERFLOW_MESSAGE : "",
    updateBoard,
    persistBoard,
    setBoardDimensions,
    setBoardLocked,
    toggleBoardLock,
    nudgePosition,
    nudgeSize,
    fitView,
  };
}

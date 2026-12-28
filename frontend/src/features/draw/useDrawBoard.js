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

/**
 * 画板材料板状态与真实毫米比例换算 Hook：
 * - 板子不是 Excalidraw 元素，位置、尺寸、锁定状态只存本机 localStorage（不发请求、不改 sceneRev、不让预览过期）；
 * - 未保存过位置时：已有图案对齐图案中心，空画布对齐画布视口中心；
 * - 换材料只换样图和名字，不改尺寸和位置。
 */
export function useDrawBoard({
  active = true,
  lastPreviewHydrated = false,
  sceneHydrated = false,
  stageRef = null,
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
  const autoFitInitial = phoneLayout || tabletLayout;
  const initialRecord = useMemo(() => readDrawBoard(safeBrowserStorage()), []);
  const userTouchedRef = useRef(initialRecord.saved);
  const alignedToEmptyRef = useRef(false);
  const phoneInitialFitDoneRef = useRef(false);
  const [initialFitSettled, setInitialFitSettled] = useState(() => !autoFitInitial);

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
      return {
        widthMm: initialRecord.widthMm,
        heightMm: initialRecord.heightMm,
        cx: initialRecord.cx,
        cy: initialRecord.cy,
        locked: initialRecord.locked,
      };
    }
    const center = computeInitialBoardCenter({ patternBounds: scale.patternBounds });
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

  const needsPosition = !Number.isFinite(board.cx) || !Number.isFinite(board.cy);
  const shouldAlignRestored =
    !userTouchedRef.current
    && alignedToEmptyRef.current
    && !sceneDirtyRef?.current
    && Boolean(scale.patternBounds);
  const boardAligned = !needsPosition && !shouldAlignRestored;

  // 没有保存过位置时：等画布就绪或远端场景恢复后对齐一次（用户自己画新图或移动过板子后不再自动跳位）。
  // 空画布必须等 sceneHydrated（首次 onChange 与 /api/draw/state 均已落定）后再按视口中心对齐，
  // 避免远端有图形但尚未注入画布前先按空白画布中心暂对齐、引发慢设备首次居中取到旧板子框。
  useEffect(() => {
    const cur = boardRef.current;
    const curNeedsPosition = !Number.isFinite(cur.cx) || !Number.isFinite(cur.cy);
    const curShouldAlignRestored =
      !userTouchedRef.current
      && alignedToEmptyRef.current
      && !sceneDirtyRef?.current
      && Boolean(scale.patternBounds);

    if (!curNeedsPosition && !curShouldAlignRestored) return undefined;

    const tryAlign = (appState) => {
      const center = computeInitialBoardCenter({
        patternBounds: scaleRef.current.patternBounds,
        appState,
      });
      if (!center) return false;
      alignedToEmptyRef.current = !scaleRef.current.patternBounds;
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
    if (!active || !sceneHydrated || !excalidrawAPI) return undefined;
    if (tryAlign(excalidrawAPI.getAppState?.())) return undefined;
    return excalidrawAPI.onChange?.((_elements, appState) => {
      if (Number.isFinite(boardRef.current.cx) && Number.isFinite(boardRef.current.cy)) return;
      tryAlign(appState);
    });
  }, [active, sceneHydrated, excalidrawAPI, scale.patternBounds, sceneDirtyRef]);

  const persistBoard = useCallback((next) => {
    userTouchedRef.current = true;
    alignedToEmptyRef.current = false;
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

  const fitView = useCallback(
    (elements = null) => {
      if (!excalidrawAPI) return false;
      return fitDrawContent(excalidrawAPI, elements, boardRectRef.current);
    },
    [excalidrawAPI],
  );

  // 用户在首次自动居中完成前已主动平移或缩放画布时，立即视为已接管视口，恢复完成后绝不再抢回中心。
  useEffect(() => {
    if (!autoFitInitial || !excalidrawAPI || phoneInitialFitDoneRef.current) return undefined;
    const stageEl = stageRef?.current;
    if (!stageEl) return undefined;
    let userGestureArmed = false;
    const arm = (event) => {
      if (event.type === "wheel" || event.target?.closest?.(".excalidraw")) {
        userGestureArmed = true;
      }
    };
    stageEl.addEventListener("wheel", arm, { passive: true });
    stageEl.addEventListener("touchstart", arm, { passive: true });
    stageEl.addEventListener("pointerdown", arm, { passive: true });
    const offScroll = excalidrawAPI.onScrollChange?.(() => {
      if (!userGestureArmed || phoneInitialFitDoneRef.current) return;
      phoneInitialFitDoneRef.current = true;
      setInitialFitSettled(true);
    });
    return () => {
      stageEl.removeEventListener("wheel", arm);
      stageEl.removeEventListener("touchstart", arm);
      stageEl.removeEventListener("pointerdown", arm);
      offScroll?.();
    };
  }, [autoFitInitial, excalidrawAPI, stageRef]);

  // 手机与平板首次进入画板且画布初始化、远端场景恢复及材料板对齐全部完成后，自动将图案与材料板一起放进画面一次；
  // 等 Excalidraw 实际提交新的 scroll / zoom 后再放行 viewReady（data-ready="true"），之后用户自行缩放平移不再干预，电脑鼠标端行为不变。
  useEffect(() => {
    if (!autoFitInitial) {
      setInitialFitSettled(true);
      return undefined;
    }
    if (phoneInitialFitDoneRef.current) {
      setInitialFitSettled(true);
      return undefined;
    }
    if (
      !active
      || !excalidrawAPI
      || !lastPreviewHydrated
      || !sceneHydrated
      || !boardAligned
      || !boardRect
    ) {
      return undefined;
    }
    if (sceneDirtyRef?.current) {
      phoneInitialFitDoneRef.current = true;
      setInitialFitSettled(true);
      return undefined;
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
      setInitialFitSettled(true);
    };

    const tryRunInitialFit = () => {
      if (cancelled || fitIssued || phoneInitialFitDoneRef.current) return true;
      const appState = excalidrawAPI.getAppState?.();
      if (!(appState?.width > 0 && appState?.height > 0)) return false;
      offFitScroll = excalidrawAPI.onScrollChange?.(() => {
        if (fitIssued) markSettled();
      }) || null;
      offFitChange = excalidrawAPI.onChange?.(() => {
        if (fitIssued) markSettled();
      }) || null;
      fitIssued = true;
      if (!fitDrawContent(excalidrawAPI, null, boardRectRef.current)) {
        fitIssued = false;
        offFitScroll?.();
        offFitChange?.();
        offFitScroll = null;
        offFitChange = null;
        return false;
      }
      phoneInitialFitDoneRef.current = true;
      offResizeChange?.();
      offResizeChange = null;
      settleRaf = window.requestAnimationFrame(() => {
        settleRaf = window.requestAnimationFrame(markSettled);
      });
      return true;
    };

    if (!tryRunInitialFit()) {
      offResizeChange = excalidrawAPI.onChange?.(() => {
        tryRunInitialFit();
      }) || null;
    }

    return () => {
      cancelled = true;
      offFitScroll?.();
      offFitChange?.();
      offResizeChange?.();
      if (settleRaf) window.cancelAnimationFrame(settleRaf);
    };
  }, [autoFitInitial, active, excalidrawAPI, lastPreviewHydrated, sceneHydrated, boardAligned, boardRect, sceneDirtyRef]);

  return {
    board,
    scale,
    boardRect,
    viewReady: Boolean(boardRect) && (!autoFitInitial || initialFitSettled),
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

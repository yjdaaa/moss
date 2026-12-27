import React, { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { GripVertical, Lock, Unlock } from "lucide-react";
import { materialLook } from "../../materials/materialLook.js";
import {
  boardSceneRect,
  boardScreenRect,
  formatBoardMm,
  resizeBoardFromCorner,
} from "./drawBoard.js";

const DRAG_THRESHOLD_PX = 4;

/**
 * 画板材料板视图与把手层：
 * - 底板层（z-index: 0，pointer-events: none）位于透明 Excalidraw 画布之后，不抢占画布上的点选、框选、画笔与平移；
 * - 把手层（z-index: 3，容器 pointer-events: none）仅外沿小标签与右下角把手响应交互，且低于顶栏/底栏/状态条与 Excalidraw 弹层；
 * - 监听 Excalidraw 的 onScrollChange / onChange 直接更新 DOM transform，缩放平移跟手且不触发 DrawPage 重渲染。
 */
export function DrawMaterialBoard({ api, material, boardState, onOpenMaterial }) {
  const {
    board,
    scale,
    boardRect,
    overflowing,
    updateBoard,
    persistBoard,
    toggleBoardLock,
    nudgePosition,
    nudgeSize,
  } = boardState;

  const surfaceRef = useRef(null);
  const chromeRef = useRef(null);
  const viewRef = useRef({ scrollX: 0, scrollY: 0, zoom: 1 });
  const sceneRectRef = useRef(boardRect);
  const dragRef = useRef(null);
  const suppressClickRef = useRef(false);
  const cleanupDragRef = useRef(null);

  const applyDomTransform = useCallback((rect = sceneRectRef.current) => {
    const surface = surfaceRef.current;
    const chrome = chromeRef.current;
    if (!surface || !chrome) return;
    const screen = boardScreenRect(rect, viewRef.current);
    if (!screen) return;
    const transform = `translate3d(${screen.left}px, ${screen.top}px, 0)`;
    const w = `${screen.width}px`;
    const h = `${screen.height}px`;
    surface.style.transform = transform;
    surface.style.width = w;
    surface.style.height = h;
    chrome.style.transform = transform;
    chrome.style.width = w;
    chrome.style.height = h;
  }, []);

  useLayoutEffect(() => {
    if (!dragRef.current) {
      sceneRectRef.current = boardRect;
    }
    applyDomTransform(sceneRectRef.current);
  }, [boardRect, applyDomTransform]);

  useEffect(() => {
    if (!api) return undefined;
    const syncFromAppState = (appState) => {
      if (!appState) return;
      const zoom = Number(appState.zoom?.value);
      const scrollX = Number(appState.scrollX);
      const scrollY = Number(appState.scrollY);
      if (!Number.isFinite(zoom) || zoom <= 0 || !Number.isFinite(scrollX) || !Number.isFinite(scrollY)) return;
      const cur = viewRef.current;
      if (cur.scrollX === scrollX && cur.scrollY === scrollY && cur.zoom === zoom) return;
      viewRef.current = { scrollX, scrollY, zoom };
      applyDomTransform();
    };
    syncFromAppState(api.getAppState?.());
    const offScroll = api.onScrollChange?.((scrollX, scrollY, zoom) => {
      const z = Number(zoom?.value ?? zoom);
      if (!Number.isFinite(z) || z <= 0) return;
      viewRef.current = { scrollX, scrollY, zoom: z };
      applyDomTransform();
    });
    const offChange = api.onChange?.((_elements, appState) => {
      syncFromAppState(appState);
    });
    return () => {
      offScroll?.();
      offChange?.();
    };
  }, [api, applyDomTransform]);

  useEffect(() => () => {
    cleanupDragRef.current?.();
  }, []);

  const beginDrag = (mode, event) => {
    if (board.locked || !boardRect) return;
    if (event.pointerType === "mouse" && event.button !== 0) return;
    event.stopPropagation();

    const target = event.currentTarget;
    const pointerId = event.pointerId;
    const pxPerMm = scale.pxPerMm;
    const session = {
      mode,
      pointerId,
      startClientX: event.clientX,
      startClientY: event.clientY,
      startCx: board.cx,
      startCy: board.cy,
      startWidthMm: board.widthMm,
      startHeightMm: board.heightMm,
      startLeft: boardRect.x,
      startTop: boardRect.y,
      pxPerMm,
      moved: false,
      lastBoard: board,
    };
    dragRef.current = session;
    try {
      target.setPointerCapture?.(pointerId);
    } catch {
      // 合成事件无活跃指针捕获时退回 window 监听
    }

    const onMove = (moveEvent) => {
      if (moveEvent.pointerId !== pointerId || !dragRef.current) return;
      const dxPx = moveEvent.clientX - session.startClientX;
      const dyPx = moveEvent.clientY - session.startClientY;
      if (!session.moved && Math.hypot(dxPx, dyPx) < DRAG_THRESHOLD_PX) return;
      session.moved = true;
      const zoom = viewRef.current.zoom || 1;
      const dxScene = dxPx / zoom;
      const dyScene = dyPx / zoom;

      let nextBoard;
      if (mode === "move") {
        nextBoard = {
          ...session.lastBoard,
          cx: session.startCx + dxScene,
          cy: session.startCy + dyScene,
        };
      } else {
        const resized = resizeBoardFromCorner({
          startWidthMm: session.startWidthMm,
          startHeightMm: session.startHeightMm,
          startLeftScene: session.startLeft,
          startTopScene: session.startTop,
          dxScene,
          dyScene,
          pxPerMm: session.pxPerMm,
        });
        nextBoard = { ...session.lastBoard, ...resized };
      }
      session.lastBoard = nextBoard;
      const nextRect = boardSceneRect(nextBoard, session.pxPerMm);
      sceneRectRef.current = nextRect;
      applyDomTransform(nextRect);
      updateBoard(nextBoard, { persist: false });
    };

    const finish = (endEvent) => {
      if (endEvent && endEvent.pointerId !== pointerId) return;
      cleanup();
      if (session.moved) {
        suppressClickRef.current = true;
        persistBoard(session.lastBoard);
      }
    };

    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", finish);
      try {
        target.releasePointerCapture?.(pointerId);
      } catch {
        // 忽略已释放状态
      }
      dragRef.current = null;
      cleanupDragRef.current = null;
    };

    cleanupDragRef.current?.();
    cleanupDragRef.current = cleanup;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", finish);
  };

  const handleLabelKeyDown = (event) => {
    if (event.key === "ArrowLeft" || event.key === "ArrowRight" || event.key === "ArrowUp" || event.key === "ArrowDown") {
      event.preventDefault();
      event.stopPropagation();
      if (board.locked) return;
      const step = event.shiftKey ? 10 : 1;
      const dx = event.key === "ArrowRight" ? step : event.key === "ArrowLeft" ? -step : 0;
      const dy = event.key === "ArrowDown" ? step : event.key === "ArrowUp" ? -step : 0;
      nudgePosition(dx, dy);
    }
  };

  const handleResizeKeyDown = (event) => {
    if (event.key === "ArrowLeft" || event.key === "ArrowRight" || event.key === "ArrowUp" || event.key === "ArrowDown") {
      event.preventDefault();
      event.stopPropagation();
      if (board.locked) return;
      const step = event.shiftKey ? 10 : 1;
      const dw = event.key === "ArrowRight" ? step : event.key === "ArrowLeft" ? -step : 0;
      const dh = event.key === "ArrowDown" ? step : event.key === "ArrowUp" ? -step : 0;
      nudgeSize(dw, dh);
    }
  };

  const look = materialLook(material);
  const materialLabel = String(material || "材料").trim() || "材料";
  const sizeLabel = `${formatBoardMm(board.widthMm)} × ${formatBoardMm(board.heightMm)} mm`;
  const ready = Boolean(boardRect);

  return (
    <>
      <div
        ref={surfaceRef}
        id="draw-material-board"
        data-testid="draw-board"
        data-ready={ready ? "true" : "false"}
        data-width-mm={formatBoardMm(board.widthMm)}
        data-height-mm={formatBoardMm(board.heightMm)}
        data-locked={board.locked ? "true" : "false"}
        data-overflow={overflowing ? "true" : "false"}
        data-uncertain={scale.uncertain ? "true" : "false"}
        className={`m-draw-board-surface${overflowing ? " is-overflow" : ""}${board.locked ? " is-locked" : ""}`}
        style={{ backgroundImage: `url(${look.texture})` }}
        aria-hidden="true"
      />
      <div
        ref={chromeRef}
        className="m-draw-board-chrome"
        data-ready={ready ? "true" : "false"}
      >
        <div className="m-draw-board-bar">
          <button
            id="draw-board-handle"
            type="button"
            className={`m-draw-board-handle${board.locked ? " is-locked" : ""}`}
            data-locked={board.locked ? "true" : "false"}
            aria-label={
              board.locked
                ? `材料板 ${materialLabel} ${sizeLabel}，已锁定，点击改材料和尺寸`
                : `材料板 ${materialLabel} ${sizeLabel}，拖动移动位置，方向键微调，点击改材料和尺寸`
            }
            title={board.locked ? "已锁定，点击修改材料与尺寸" : "拖动移动材料板，方向键微调，点击修改材料与尺寸"}
            onPointerDown={(e) => {
              e.stopPropagation();
              if (!board.locked) beginDrag("move", e);
            }}
            onClick={(e) => {
              e.stopPropagation();
              if (suppressClickRef.current) {
                suppressClickRef.current = false;
                return;
              }
              onOpenMaterial?.();
            }}
            onKeyDown={handleLabelKeyDown}
          >
            {board.locked ? <Lock size={13} aria-hidden="true" /> : <GripVertical size={13} aria-hidden="true" />}
            <span className="m-draw-board-label">{materialLabel} {sizeLabel}</span>
            {board.locked ? <span className="m-draw-board-lock-tag">已锁</span> : null}
            {scale.uncertain ? <span id="draw-board-scale-note" className="m-draw-board-note">{scale.note}</span> : null}
          </button>
          <button
            id="draw-board-lock-btn"
            type="button"
            className={`m-draw-board-lock${board.locked ? " is-locked" : ""}`}
            aria-pressed={board.locked}
            aria-label={board.locked ? "解锁材料板" : "锁住材料板"}
            title={board.locked ? "解锁材料板" : "锁住材料板位置和大小"}
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              toggleBoardLock();
            }}
          >
            {board.locked ? <Lock size={13} aria-hidden="true" /> : <Unlock size={13} aria-hidden="true" />}
          </button>
        </div>
        {!board.locked ? (
          <button
            id="draw-board-resize-handle"
            type="button"
            className="m-draw-board-resize"
            aria-label={`调整材料板大小，当前 ${sizeLabel}，拖动或按方向键修改`}
            title="拖动右下角改大小，或聚焦后按方向键微调"
            onPointerDown={(e) => beginDrag("resize", e)}
            onClick={(e) => e.stopPropagation()}
            onKeyDown={handleResizeKeyDown}
          />
        ) : null}
      </div>
    </>
  );
}

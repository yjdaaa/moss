import React, { useEffect } from "react";
import { Excalidraw } from "@excalidraw/excalidraw";
import { isSvgFile } from "../../shared/engrave/svgImport.js";

// 导入、保存、清空由 MOSS 管理，避免绕过分层、临时底图与撤销清空。
const UI_OPTIONS = {
  canvasActions: {
    loadScene: false, saveToActiveFile: false, export: false, saveAsImage: false,
    clearCanvas: false, changeViewBackgroundColor: false, toggleTheme: false,
  },
};

// Excalidraw 0.18 的 onTouchStart 在双指平移/缩放时也会置位 300ms 的 didTapTwice，
// 导致双指手势刚结束就单指点选图形时被误判为双击进入文字编辑（.excalidraw-wysiwyg）。
const MULTI_TOUCH_DOUBLE_TAP_GUARD_MS = 350;

// 只让材料底图透出来。始终同一个浅色实例，激光导出在 useDrawBoardIO 独立强制白底。
export function DrawBoardCanvas({ stageRef = null, setExcalidrawAPI, initialScene, onChange, onImportSvgFile = null }) {
  useEffect(() => {
    const stageEl = stageRef?.current;
    if (!stageEl) return undefined;
    let lastMultiTouchAt = -Infinity;
    const onTouchStartCapture = (event) => {
      if (!event.target?.closest?.(".excalidraw")) return;
      if (event.touches.length >= 2) {
        lastMultiTouchAt = performance.now();
        return;
      }
      if (event.touches.length === 1 && performance.now() - lastMultiTouchAt < MULTI_TOUCH_DOUBLE_TAP_GUARD_MS) {
        lastMultiTouchAt = -Infinity;
        event.stopPropagation();
      }
    };
    const onTouchMoveCapture = (event) => {
      if (event.touches.length >= 2 && event.target?.closest?.(".excalidraw")) {
        lastMultiTouchAt = performance.now();
      }
    };
    const interceptSvgFiles = (fileList, event) => {
      if (!onImportSvgFile || !fileList?.length) return;
      const svgFiles = Array.from(fileList).filter((f) => isSvgFile(f));
      if (svgFiles.length === 0) return;
      event.preventDefault();
      event.stopPropagation();
      for (const file of svgFiles) {
        void onImportSvgFile(file);
      }
    };
    const onDropCapture = (event) => {
      if (!event.target?.closest?.(".excalidraw")) return;
      interceptSvgFiles(event.dataTransfer?.files, event);
    };
    const onPasteCapture = (event) => {
      if (!event.target?.closest?.(".excalidraw")) return;
      interceptSvgFiles(event.clipboardData?.files, event);
    };
    stageEl.addEventListener("touchstart", onTouchStartCapture, { capture: true, passive: true });
    stageEl.addEventListener("touchmove", onTouchMoveCapture, { capture: true, passive: true });
    stageEl.addEventListener("drop", onDropCapture, { capture: true });
    stageEl.addEventListener("paste", onPasteCapture, { capture: true });
    return () => {
      stageEl.removeEventListener("touchstart", onTouchStartCapture, { capture: true });
      stageEl.removeEventListener("touchmove", onTouchMoveCapture, { capture: true });
      stageEl.removeEventListener("drop", onDropCapture, { capture: true });
      stageEl.removeEventListener("paste", onPasteCapture, { capture: true });
    };
  }, [stageRef, onImportSvgFile]);

  return (
    <Excalidraw
      excalidrawAPI={setExcalidrawAPI}
      theme="light"
      langCode="zh-CN"
      UIOptions={UI_OPTIONS}
      initialData={{
        elements: initialScene?.elements || [],
        appState: { currentItemRoughness: 0, ...initialScene?.appState, viewBackgroundColor: "transparent" },
        files: initialScene?.files || {},
      }}
      onChange={onChange}
    />
  );
}

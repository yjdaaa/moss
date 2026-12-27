import { useRef, useState } from "react";
import { newElementWith } from "@excalidraw/excalidraw";
import { showConfirm } from "../../ui/appDialog.js";
import { hasSceneImageElements } from "../../shared/engrave/drawConnection.js";

/**
 * 画板一键清空与撤销清空 Hook：
 * - 先确认，空画布不弹确认；
 * - 清空走 `updateScene` 不进 Excalidraw 原生撤销栈，靠自存快照 `clearedSceneRef` / `clearedLayersRef` 恢复；
 * - 之后在画布上画了新东西，`useDrawScenePersistence` 会清掉快照令撤销失效。
 */
export function useDrawClear({
  excalidrawAPI,
  layersStateRef,
  setLayersState,
  sceneDirtyRef,
  setCanvasElements,
  setHasSceneImages,
  setStatus,
  showConfirmFn = showConfirm,
}) {
  const clearedSceneRef = useRef(null);
  const clearedLayersRef = useRef(null);
  const [canUndoClear, setCanUndoClear] = useState(false);

  async function clearCanvas() {
    if (!excalidrawAPI) return;
    const live = (excalidrawAPI.getSceneElements?.() || []).filter((el) => !el.isDeleted);
    if (live.length === 0) {
      setStatus("画布已经是空的");
      return;
    }
    const confirmed = await showConfirmFn(
      `清空画布上的全部 ${live.length} 个图形？清空后可以点工具栏的「撤销清空」找回。`,
      { title: "清空画布", tone: "warning", danger: true, confirmText: "清空", cancelText: "取消" },
    );
    if (!confirmed) return;
    clearedSceneRef.current = live;
    clearedLayersRef.current = layersStateRef.current;
    sceneDirtyRef.current = true;
    excalidrawAPI.updateScene({ elements: live.map((el) => newElementWith(el, { isDeleted: true })) });
    setHasSceneImages(false);
    setCanUndoClear(true);
    setStatus("画布已清空，点工具栏「撤销清空」可找回");
  }

  function undoClearCanvas() {
    const cleared = clearedSceneRef.current;
    if (!excalidrawAPI || !cleared) return;
    const savedLayers = clearedLayersRef.current;
    clearedSceneRef.current = null;
    clearedLayersRef.current = null;
    sceneDirtyRef.current = true;
    setCanUndoClear(false);
    const restored = cleared.map((el) => newElementWith(el, { isDeleted: false }));
    if (savedLayers) {
      layersStateRef.current = savedLayers;
      setLayersState(savedLayers);
    }
    excalidrawAPI.updateScene({ elements: restored });
    setCanvasElements(restored);
    setHasSceneImages(hasSceneImageElements(restored));
    setStatus(`已恢复清空前的 ${cleared.length} 个图形`);
  }

  return {
    clearedSceneRef,
    clearedLayersRef,
    canUndoClear,
    setCanUndoClear,
    clearCanvas,
    undoClearCanvas,
  };
}

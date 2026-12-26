import React from "react";
import { Excalidraw } from "@excalidraw/excalidraw";

// 导入、保存、清空由 MOSS 管理，避免绕过分层、临时底图与撤销清空。
const UI_OPTIONS = {
  canvasActions: {
    loadScene: false, saveToActiveFile: false, export: false, saveAsImage: false,
    clearCanvas: false, changeViewBackgroundColor: false, toggleTheme: false,
  },
};

// 只让材料底图透出来。始终同一个浅色实例，激光导出在 useDrawBoardIO 独立强制白底。
export function DrawBoardCanvas({ setExcalidrawAPI, initialScene, onChange }) {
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

// 创作画板 Excalidraw 画布与原生主菜单（顶层组件，避免渲染期间重挂载丢失画布与撤销栈）。
import React from "react";
import { Excalidraw, MainMenu } from "@excalidraw/excalidraw";
import { Download, FileJson, ImageOff, Trash2, Undo2, Upload } from "lucide-react";

const EXCALIDRAW_LANG_CODE = "zh-CN";
// 由 MOSS 主菜单接管打开 / 保存 / 导出 / 清空，避免 Excalidraw 原生菜单绕过图层保存与撤销清空保护
const DRAW_EXCALIDRAW_UI_OPTIONS = {
  canvasActions: {
    loadScene: false,
    saveToActiveFile: false,
    export: false,
    saveAsImage: false,
    clearCanvas: false,
  },
};

export function DrawBoardCanvas({
  setExcalidrawAPI,
  excalidrawAPI,
  busy,
  initialScene,
  renderTopRightUI,
  onChange,
  importInputRef,
  importSvgInputRef,
  downloadScene,
  downloadPng,
  hasReferenceBackdrop,
  clearReferenceElements,
  canUndoClear,
  undoClearCanvas,
  clearCanvas,
}) {
  return (
    <Excalidraw
      excalidrawAPI={setExcalidrawAPI}
      theme="dark"
      langCode={EXCALIDRAW_LANG_CODE}
      UIOptions={DRAW_EXCALIDRAW_UI_OPTIONS}
      renderTopRightUI={renderTopRightUI}
      initialData={initialScene ? {
        elements: initialScene.elements,
        appState: initialScene.appState,
        files: initialScene.files,
      } : undefined}
      onChange={onChange}
    >
      <MainMenu>
        <MainMenu.Group title="导入到画布">
          <MainMenu.Item
            id="draw-import-svg"
            icon={<Upload size={14} aria-hidden="true" />}
            disabled={busy || !excalidrawAPI}
            onSelect={() => importSvgInputRef.current?.click()}
          >
            导入 SVG / DXF
          </MainMenu.Item>
          <MainMenu.Item
            id="draw-import-scene"
            icon={<Upload size={14} aria-hidden="true" />}
            disabled={busy || !excalidrawAPI}
            onSelect={() => importInputRef.current?.click()}
          >
            导入场景 (.excalidraw)
          </MainMenu.Item>
        </MainMenu.Group>
        <MainMenu.Separator />
        <MainMenu.Group title="保存与导出">
          <MainMenu.Item
            id="draw-save-scene"
            icon={<FileJson size={14} aria-hidden="true" />}
            disabled={busy || !excalidrawAPI}
            onSelect={downloadScene}
          >
            保存场景（含图层）
          </MainMenu.Item>
          <MainMenu.Item
            id="draw-export-png"
            icon={<Download size={14} aria-hidden="true" />}
            disabled={busy || !excalidrawAPI}
            onSelect={downloadPng}
          >
            导出 PNG 图片
          </MainMenu.Item>
        </MainMenu.Group>
        <MainMenu.Separator />
        <MainMenu.Group title="画布清理">
          {hasReferenceBackdrop ? (
            <MainMenu.Item
              id="draw-clear-reference"
              icon={<ImageOff size={14} aria-hidden="true" />}
              disabled={busy || !excalidrawAPI}
              onSelect={clearReferenceElements}
            >
              移除参考底图
            </MainMenu.Item>
          ) : null}
          {canUndoClear ? (
            <MainMenu.Item
              id="draw-undo-clear"
              icon={<Undo2 size={14} aria-hidden="true" />}
              disabled={busy || !excalidrawAPI}
              onSelect={undoClearCanvas}
            >
              撤销清空
            </MainMenu.Item>
          ) : (
            <MainMenu.Item
              id="draw-clear-canvas"
              icon={<Trash2 size={14} aria-hidden="true" />}
              disabled={busy || !excalidrawAPI}
              onSelect={clearCanvas}
            >
              清空画布
            </MainMenu.Item>
          )}
        </MainMenu.Group>
        <MainMenu.Separator />
        <MainMenu.DefaultItems.SearchMenu />
        <MainMenu.DefaultItems.ChangeCanvasBackground />
        <MainMenu.DefaultItems.Help />
      </MainMenu>
    </Excalidraw>
  );
}

// 创作画板左上悬浮快捷入口（AI 生图 / 撤销清空 / 移除参考底图）与画布上方单行状态条。
import React, { useEffect, useState } from "react";
import { ImageOff, Sparkles, Undo2 } from "lucide-react";
import { drawToolHint } from "../../drawToolHints.js";
import { useTouchPointer } from "../../phoneLayout.js";

export function DrawFloatingToolbar({
  busy,
  excalidrawAPI,
  onOpenAiGenerate,
  canUndoClear,
  undoClearCanvas,
  hasReferenceBackdrop,
  clearReferenceElements,
  status,
  drawSyncWarning,
}) {
  return (
    <>
      {/* 左上紧邻 Excalidraw ☰ 菜单：只留「AI 生图」；清空或垫参考底图后临时浮出快捷恢复/移除 */}
      <div className="draw-floating-top-left" role="toolbar" aria-label="创作画板快捷入口">
        <button
          type="button"
          id="draw-ai-generate-btn"
          className="btn draw-ai-entry-btn"
          onClick={onOpenAiGenerate}
          disabled={busy || !excalidrawAPI}
          title="用 AI 按描述生成线稿、剪影、印章等图案，按工艺放进对应图层"
        >
          <Sparkles size={14} aria-hidden="true" />
          <span>AI 生图</span>
        </button>
        {canUndoClear ? (
          <button
            type="button"
            id="draw-undo-clear-chip"
            className="btn btn-ghost draw-clear-btn draw-floating-chip"
            onClick={undoClearCanvas}
            disabled={busy || !excalidrawAPI}
            title="恢复刚才清空的全部图形与图层"
          >
            <Undo2 size={13} aria-hidden="true" />
            <span>撤销清空</span>
          </button>
        ) : null}
        {hasReferenceBackdrop ? (
          <button
            type="button"
            id="draw-clear-reference-chip"
            className="btn btn-ghost draw-floating-chip"
            onClick={clearReferenceElements}
            disabled={busy || !excalidrawAPI}
            title="移除从摄像头垫入的摆位参考底图"
          >
            <ImageOff size={13} aria-hidden="true" />
            <span>移除底图</span>
          </button>
        ) : null}
      </div>

      <DrawStatusBar excalidrawAPI={excalidrawAPI} status={status} drawSyncWarning={drawSyncWarning} />
    </>
  );
}

/**
 * 画布上方单行状态条：状态 │ 操作提示 │ 同步告警。
 * 空间不够时先收起操作提示；状态与告警可悬停看全文，操作提示不拦截画布操作。
 */
function DrawStatusBar({ excalidrawAPI, status, drawSyncWarning }) {
  const touch = useTouchPointer();
  const [hint, setHint] = useState(() => drawToolHint(null, [], { touch }));

  useEffect(() => {
    if (!excalidrawAPI) return undefined;
    setHint(drawToolHint(excalidrawAPI.getAppState(), excalidrawAPI.getSceneElements(), { touch }));
    return excalidrawAPI.onChange((elements, appState) => setHint(drawToolHint(appState, elements, { touch })));
  }, [excalidrawAPI, touch]);

  return (
    <div className="draw-status-stack">
      <div className="draw-status-bar" id="draw-status-bar">
        {status ? (
          <span className="draw-status-text" title={status} role="status">{status}</span>
        ) : null}
        <span className="draw-status-hint">{hint}</span>
        {drawSyncWarning ? (
          <span className="draw-status-warn" title={drawSyncWarning} role="alert">⚠ 暂未同步到本机服务</span>
        ) : null}
      </div>
    </div>
  );
}

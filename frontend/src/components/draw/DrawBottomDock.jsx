// 创作画板底部唯一悬浮药丸：平时极简操作，选中图形原地变形为微调与归层，避开 Excalidraw 左下缩放/撤销。
import React from "react";
import { Eye, Layers, Send, Undo2, UploadCloud } from "lucide-react";
import { OriginBadge } from "../OriginBadge.jsx";
import { DrawSelectionAiBar } from "./DrawSelectionAiBar.jsx";
import { drawOriginNote } from "../../registrationState.js";
import { drawTargetMissingText } from "../../drawConnection.js";

/** `sendDrawerOpen`：「刀路与发送」抽屉脚栏已有生成 / 发送按钮，打开期间底部不再重复（r136）。 */
export function DrawBottomDock({
  hasSelection,
  selectionAi,
  layerAssignButtons,
  selectedLayerKind,
  handleAssignLayer,
  handleUnassignSelected,
  handleClearSelection,
  generatePreview,
  busy,
  excalidrawAPI,
  workflowId,
  openDrawer,
  dockMaterialText,
  onOpenConnection,
  dockConn,
  result,
  canActOnWorkflow,
  previewStale,
  dockSummaryText,
  jobSummary,
  hostReady,
  runFraming,
  externalBusy,
  externalReason,
  form,
  dockNeedsConn,
  openSendConfirmation,
  canConfirmSend,
  summaryAllowsSend,
  drawerEntries = null,
  sendDrawerOpen,
}) {
  return (
    <div className="draw-bottom-dock-wrap">
      {drawerEntries}
      <div
        className={`draw-board-action-bar${hasSelection ? " is-selection" : ""}`}
        id="draw-board-action-bar"
        role="toolbar"
        aria-label="画布底部快捷操作"
      >
        {hasSelection ? (
          <DrawSelectionAiBar
            selection={selectionAi.selection}
            working={selectionAi.working}
            canUndo={selectionAi.canUndo}
            undoLabel={selectionAi.undoLabel}
            onAction={(action) => void selectionAi.runAction(action)}
            onInstruction={(text) => void selectionAi.runInstruction(text)}
            onCancel={selectionAi.cancelActive}
            onUndo={selectionAi.undoLast}
            layerAssignButtons={layerAssignButtons}
            selectedLayerKind={selectedLayerKind}
            onAssignLayer={handleAssignLayer}
            onUnassignSelected={handleUnassignSelected}
            onPreview={sendDrawerOpen ? null : generatePreview}
            previewDisabled={busy || !excalidrawAPI}
            previewBusy={busy}
            hasWorkflow={Boolean(workflowId)}
            onClearSelection={handleClearSelection}
          />
        ) : (
          <>
            <button
              type="button"
              id="draw-dock-material"
              className="btn btn-ghost draw-dock-chip"
              onClick={() => openDrawer("craft")}
              title="滑出「工艺与图层」抽屉调整材料、尺寸与图层"
            >
              <Layers size={14} aria-hidden="true" />
              <span>{dockMaterialText}</span>
            </button>
            <button
              type="button"
              id="draw-dock-connection"
              className="btn btn-ghost draw-dock-chip"
              onClick={onOpenConnection}
              title="点击打开统一设备连接面板"
            >
              <span className={`conn-summary-dot is-${dockConn.statusTone}`} aria-hidden="true" />
              <span>{dockConn.modeLabel} · {dockConn.targetText} · {dockConn.statusText}</span>
            </button>
            <span
              className="draw-dock-origin"
              id="draw-dock-origin"
              title={drawOriginNote(result?.result)}
            >
              <OriginBadge origin={result?.result?.registration ? "point2" : "lower_left"} />
              <span>{result?.result?.registration ? "第 2 标记起点" : "左下角起点"}</span>
            </span>
            {canActOnWorkflow ? (
              <button
                type="button"
                id="draw-dock-preview-summary"
                className={`btn btn-ghost draw-dock-chip draw-dock-summary${previewStale ? " is-stale" : ""}`}
                onClick={() => openDrawer("send")}
                title={`${drawOriginNote(result?.result)}；点击滑出「刀路与发送」抽屉`}
              >
                <span>{dockSummaryText}</span>
              </button>
            ) : null}
            {selectionAi.canUndo ? (
              <button
                type="button"
                id="draw-ai-bar-undo"
                className="btn btn-ghost draw-dock-chip"
                disabled={Boolean(selectionAi.working)}
                onClick={selectionAi.undoLast}
                title="撤回刚才这一次修改；之后又改了画布就不能用这个按钮撤回了"
              >
                <Undo2 size={13} aria-hidden="true" />
                <span>撤回本次修改{selectionAi.undoLabel ? `（${selectionAi.undoLabel}）` : ""}</span>
              </button>
            ) : null}
            {sendDrawerOpen ? null : (
              <>
                <span className="draw-dock-sep" aria-hidden="true" />
                <button
                  type="button"
                  id="draw-dock-preview-btn"
                  className="primary-button draw-dock-btn"
                  onClick={generatePreview}
                  disabled={busy || !excalidrawAPI}
                >
                  <UploadCloud size={15} aria-hidden="true" />
                  <span>{busy ? "正在解算..." : workflowId ? "重新生成预览" : "生成预览"}</span>
                </button>
              </>
            )}
            {canActOnWorkflow && !previewStale && Boolean(jobSummary?.actual_width_mm) ? (
              <button
                type="button"
                id="draw-dock-framing-btn"
                className="btn btn-ghost draw-dock-btn"
                onClick={() => {
                  if (!hostReady && onOpenConnection) {
                    onOpenConnection();
                  } else {
                    void runFraming();
                  }
                }}
                disabled={busy || externalBusy || (!hostReady && !onOpenConnection)}
                title={
                  externalBusy
                    ? externalReason
                    : hostReady
                      ? "激光头沿作品外框绕一圈核对位置（不出光）"
                      : `${drawTargetMissingText(form)}（点击配置连接）`
                }
              >
                <Eye size={14} aria-hidden="true" />
                <span>先走边框</span>
              </button>
            ) : null}
            {sendDrawerOpen ? null : (
              <button
                type="button"
                id="draw-dock-send-btn"
                className={dockNeedsConn ? "btn btn-ghost draw-dock-btn" : "btn btn-hud-fire draw-dock-btn"}
                onClick={() => {
                  if (dockNeedsConn) {
                    if (onOpenConnection) onOpenConnection();
                    else openSendConfirmation();
                  } else {
                    openSendConfirmation();
                  }
                }}
                disabled={busy || externalBusy || (!canConfirmSend && !dockNeedsConn)}
                title={
                  externalBusy
                    ? externalReason
                    : !canActOnWorkflow
                      ? "请先点击「生成预览」"
                      : previewStale
                        ? "画布或参数已修改，请先重新生成预览"
                        : dockNeedsConn
                          ? `${drawTargetMissingText(form)}（点击打开设备连接面板）`
                          : !summaryAllowsSend
                            ? "当前不可发送：请检查材料厚度参数与确认权限"
                            : undefined
                }
              >
                <Send size={15} aria-hidden="true" />
                <span>
                  {externalBusy
                    ? "激光机运行中"
                    : previewStale
                      ? "参数已改 · 请先重算"
                      : dockNeedsConn
                        ? "请先配置连接"
                        : "确认发送"}
                </span>
              </button>
            )}
          </>
        )}
      </div>
    </div>
  );
}

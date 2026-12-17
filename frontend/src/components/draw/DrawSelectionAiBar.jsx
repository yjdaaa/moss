import React, { useState } from "react";
import { Sparkles, Undo2, UploadCloud, X } from "lucide-react";

/**
 * 画布底部选中图形微调与就地归层条（DA-05b / DA-12，原地融入底部悬浮药丸，零画布跳动）：
 * - 未选中且无撤回时不渲染；多选只提示单选微调但支持就地批量归层；
 * - 单选亮起加粗 / 去杂点 / 切割框 + 就地归层下拉 + 一句话改图 + 撤回；
 * - 按钮不可用时仍显示，鼠标悬停说明原因。
 */
export function DrawSelectionAiBar({
  selection,
  working,
  canUndo,
  undoLabel,
  onAction,
  onInstruction,
  onCancel = null,
  onUndo,
  layerAssignButtons = null,
  selectedLayerKind = "",
  onAssignLayer = null,
  onUnassignSelected = null,
  onPreview = null,
  previewDisabled = false,
  previewBusy = false,
  hasWorkflow = false,
  onClearSelection = null,
}) {
  const [text, setText] = useState("");
  const mode = selection?.mode || "none";
  if (mode === "none" && !canUndo) return null;
  const actions = selection?.actions || {};
  const progress = { parse: "解析中…", local: "微调中…", ai_edit: "云端重绘中…" };
  const button = (action, label) => (
    <button
      key={action}
      type="button"
      id={`draw-ai-bar-${action.replace("_", "-")}`}
      className="btn btn-ghost draw-dock-chip"
      disabled={Boolean(working) || Boolean(actions[action])}
      title={actions[action] || ""}
      onClick={() => onAction(action)}
    >
      {working === action ? `${label}中...` : label}
    </button>
  );
  const layerPicker = layerAssignButtons && onAssignLayer && mode !== "none" ? (
    <select
      id="draw-ai-bar-layer"
      className="select-input draw-ai-bar-layer-select"
      value={selectedLayerKind}
      disabled={Boolean(working)}
      aria-label="将选中图形归入图层"
      title={layerAssignButtons.disableNotice || "直接将选中图形归入对应加工图层"}
      onChange={(event) => {
        const nextKind = event.target.value;
        if (!nextKind || nextKind === "__unassign__") {
          onUnassignSelected?.();
        } else {
          onAssignLayer(nextKind);
        }
      }}
    >
      <option value="">{selectedLayerKind ? "移出图层" : "归层…"}</option>
      <option value="image" disabled={Boolean(layerAssignButtons.image?.disabled)}>
        图片雕刻层
      </option>
      <option value="engrave" disabled={Boolean(layerAssignButtons.engrave?.disabled)}>
        矢量雕刻层
      </option>
      <option value="cut" disabled={Boolean(layerAssignButtons.cut?.disabled)}>
        切割层
      </option>
      {layerAssignButtons.hasAssignedInSelection && !selectedLayerKind ? (
        <option value="__unassign__">移出图层</option>
      ) : null}
    </select>
  ) : null;
  return (
    <div className="draw-ai-bar" id="draw-ai-bar" role="toolbar" aria-label="选中图形快捷修改">
      {mode === "multi" ? (
        <>
          <span className="draw-ai-bar-hint" id="draw-ai-bar-hint">请单选 1 个图形再微调</span>
          {layerPicker}
        </>
      ) : null}
      {mode === "single" ? (
        <>
          {button("thicken", "加粗线条")}
          {button("denoise", "去杂点")}
          {button("cut_frame", "加切割外框")}
          {layerPicker}
          <form
            className="draw-ai-bar-form"
            onSubmit={(e) => {
              e.preventDefault();
              if (!text.trim() || working) return;
              onInstruction?.(text);
              setText("");
            }}
          >
            <input
              type="text"
              id="draw-ai-bar-input"
              className="draw-ai-bar-input"
              value={text}
              maxLength={200}
              placeholder={selection?.kind === "bitmap" ? "加粗一点 / 给它戴顶帽子" : "缩到 80 mm 宽 / 挪到切割层"}
              title="短指令优先本地处理，复杂指令可由文本模型解析。只有位图可用云端重绘。"
              onChange={(e) => setText(e.target.value)}
              disabled={Boolean(working)}
              aria-label="一句话修改选中图形"
            />
            <button type="submit" id="draw-ai-bar-run" className="btn btn-ghost draw-dock-chip" disabled={Boolean(working) || !text.trim()}>
              <Sparkles size={13} aria-hidden="true" />
              <span>{progress[working] || "执行"}</span>
            </button>
            {onCancel && (working === "parse" || working === "ai_edit") ? (
              <button
                type="button"
                id="draw-ai-bar-cancel"
                className="btn btn-ghost draw-dock-chip"
                onClick={onCancel}
                title="取消正在进行的 AI 请求"
              >
                取消
              </button>
            ) : null}
          </form>
        </>
      ) : null}
      {canUndo ? (
        <button
          type="button"
          id="draw-ai-bar-undo"
          className="btn btn-ghost draw-dock-chip"
          disabled={Boolean(working)}
          onClick={onUndo}
          title="撤回刚才这一次修改；之后又改了画布就不能用这个按钮撤回了"
        >
          <Undo2 size={13} aria-hidden="true" />
          <span>撤回本次修改{undoLabel ? `（${undoLabel}）` : ""}</span>
        </button>
      ) : null}
      {onPreview ? (
        <>
          <span className="draw-dock-sep" aria-hidden="true" />
          <button
            type="button"
            id="draw-dock-preview-btn"
            className="primary-button draw-dock-btn draw-dock-btn--compact"
            onClick={onPreview}
            disabled={previewDisabled}
          >
            <UploadCloud size={14} aria-hidden="true" />
            <span>{previewBusy ? "解算中..." : hasWorkflow ? "重算预览" : "生成预览"}</span>
          </button>
        </>
      ) : null}
      {mode !== "none" && onClearSelection ? (
        <button
          type="button"
          id="draw-ai-bar-clear-sel"
          className="btn btn-ghost draw-dock-close-sel"
          onClick={onClearSelection}
          title="取消选中并返回默认画布操作栏"
          aria-label="取消选中"
        >
          <X size={14} aria-hidden="true" />
        </button>
      ) : null}
    </div>
  );
}

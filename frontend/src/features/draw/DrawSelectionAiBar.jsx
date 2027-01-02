import { Button, Field, PickerSelect, Sheet } from "../../ui/index.js";
import React, { useState } from "react";
import { Pencil, Undo2, X } from "lucide-react";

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
  onStyle,
  active,
  onClearSelection = null,
}) {
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState("");
  const mode = selection?.mode || "none";
  if (mode === "none" && !canUndo) return null;
  const actions = selection?.actions || {};
  const progress = { parse: "正在理解…", local: "正在改…", ai_edit: "AI 正在重画…" };
  const button = (action, label) => (
    <button
      key={action}
      type="button"
      id={`draw-ai-bar-${action.replace("_", "-")}`}
      className="m-draw-option"
      disabled={Boolean(working) || Boolean(actions[action])}
      title={actions[action] || ""}
      onClick={() => onAction(action)}
    >
      {working === action ? `${label}中...` : label}
    </button>
  );
  const layerOptions = layerAssignButtons
    ? [
        { value: "image", label: "图片雕刻", disabled: Boolean(layerAssignButtons.image?.disabled) },
        { value: "engrave", label: "线条雕刻", disabled: Boolean(layerAssignButtons.engrave?.disabled) },
        { value: "cut", label: "切割", disabled: Boolean(layerAssignButtons.cut?.disabled) },
        ...(selectedLayerKind || layerAssignButtons.hasAssignedInSelection
          ? [{ value: "__unassign__", label: "移出图层" }]
          : []),
      ]
    : [];
  const layerPicker = layerAssignButtons && onAssignLayer && mode !== "none" ? (
    <PickerSelect
      id="draw-ai-bar-layer"
      className="m-draw-layer-select"
      title="放进哪层"
      ariaLabel="将选中图形归入图层"
      placeholder="放进哪层…"
      value={selectedLayerKind}
      disabled={Boolean(working)}
      matchAnchorWidth={false}
      options={layerOptions}
      onSelect={(nextKind) => {
        if (!nextKind || nextKind === "__unassign__") {
          onUnassignSelected?.();
        } else {
          onAssignLayer(nextKind);
        }
      }}
    />
  ) : null;
  return (
    <div className="m-draw-float m-draw-selection" id="draw-ai-bar" role="toolbar" aria-label="选中图形快捷修改">
      {mode === "multi" ? (
        <>
          <span className="m-draw-bar-hint" id="draw-ai-bar-hint">请单选 1 个图形再微调</span>
          {layerPicker}
        </>
      ) : null}
      {mode === "single" ? (
        <>
          <button id="draw-edit" onClick={() => setEditing(true)}><Pencil size={15} />说一句话改它</button>
          {button("thicken", "加粗线条")}
          {selection?.kind === "bitmap" ? button("denoise", "去杂点") : null}
          {button("cut_frame", "加切割外框")}
          {layerPicker}
          {selection?.kind !== "bitmap" && <button onClick={onStyle}>线条和遮盖</button>}
          <Sheet open={active && editing} onClose={() => setEditing(false)} title="说一句话改它"
            size="sm" canClose={!working} className="m-draw-sheet">
          <form
            className="m-draw-bar-form"
            onSubmit={(e) => {
              e.preventDefault();
              if (!text.trim() || working) return;
              Promise.resolve(onInstruction?.(text)).finally(() => setEditing(false));
              setText("");
            }}
          >
            <Field
              id="draw-ai-bar-input"
              value={text}
              maxLength={200}
              placeholder={selection?.kind === "bitmap" ? "加粗一点 / 给它戴顶帽子" : "缩到 80 mm 宽 / 挪到切割层"}
              onChange={setText}
              disabled={Boolean(working)}
              aria-label="一句话修改选中图形"
            />
            <Button type="submit" id="draw-ai-bar-run" variant="pri" disabled={Boolean(working) || !text.trim()}>{progress[working] || "改"}</Button>
            {onCancel && (working === "parse" || working === "ai_edit") ? (
              <Button id="draw-ai-bar-cancel" onClick={onCancel}>取消</Button>
            ) : null}
          </form>
          </Sheet>
        </>
      ) : null}
      {canUndo ? (
        <button
          type="button"
          id="draw-ai-bar-undo"
          className="m-draw-option"
          disabled={Boolean(working)}
          onClick={onUndo}
          title="撤回刚才这一次修改；之后又改了画布就不能用这个按钮撤回了"
        >
          <Undo2 size={13} aria-hidden="true" />
          <span>撤回本次修改{undoLabel ? `（${undoLabel}）` : ""}</span>
        </button>
      ) : null}
      {mode !== "none" && onClearSelection ? (
        <button
          type="button"
          id="draw-ai-bar-clear-sel"
          className="m-draw-option"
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

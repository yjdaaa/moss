import React, { useState } from "react";

/**
 * 画布底部选中浮条（DA-05b）：未选中且没有可撤回的改动时隐藏；多选只提示；单选亮起三个快捷按钮。
 * 按钮不可用时仍显示，鼠标悬停说明原因。单选时另有一句话输入框（DA-12）：
 * “加粗一点 / 去杂点 / 加个外框”等本地规则直接做，其余句子对位图走 AI 改图。
 */
export function DrawSelectionAiBar({ selection, working, canUndo, undoLabel, onAction, onInstruction, onUndo }) {
  const [text, setText] = useState("");
  const mode = selection?.mode || "none";
  if (mode === "none" && !canUndo) return null;
  const actions = selection?.actions || {};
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
  return (
    <div className="draw-ai-bar" id="draw-ai-bar" role="toolbar" aria-label="选中图形快捷修改">
      {mode === "multi" ? (
        <span className="draw-ai-bar-hint" id="draw-ai-bar-hint">请单选 1 个图形再微调</span>
      ) : null}
      {mode === "single" ? (
        <>
          {button("thicken", "加粗线条")}
          {button("denoise", "去杂点")}
          {button("cut_frame", "加切割外框")}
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
              placeholder={selection?.kind === "bitmap" ? "说一句怎么改，如：加粗一点 / 给它戴顶帽子" : "说一句怎么改，如：加粗一点 / 加个外框"}
              onChange={(e) => setText(e.target.value)}
              disabled={Boolean(working)}
              aria-label="一句话修改选中图形"
            />
            <button type="submit" id="draw-ai-bar-run" className="btn btn-ghost draw-dock-chip" disabled={Boolean(working) || !text.trim()}>
              {working === "ai_edit" ? "AI 改图中..." : "执行"}
            </button>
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
          撤回本次修改{undoLabel ? `（${undoLabel}）` : ""}
        </button>
      ) : null}
    </div>
  );
}

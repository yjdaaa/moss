// 画布窄、放不下右上抽屉开关时，改由底栏上方这一行打开同两个抽屉（显隐由样式按画布宽度决定）。
import React from "react";
import { Route, SlidersHorizontal } from "lucide-react";

export function DrawDrawerEntries({ onOpen, materialText, sendText }) {
  return (
    <div className="draw-drawer-entries" role="toolbar" aria-label="画板抽屉入口">
      <button type="button" id="draw-entry-craft" className="draw-drawer-entry" onClick={() => onOpen("craft")}>
        <SlidersHorizontal size={15} aria-hidden="true" />
        <span>工艺与图层</span>
        <small>{materialText}</small>
      </button>
      <button type="button" id="draw-entry-send" className="draw-drawer-entry" onClick={() => onOpen("send")}>
        <Route size={15} aria-hidden="true" />
        <span>刀路与发送</span>
        {sendText ? <small>{sendText}</small> : null}
      </button>
    </div>
  );
}

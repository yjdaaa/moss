import React from "react";
import { DrawCraftPanel } from "../../features/draw/DrawCraftPanel.jsx";
import { DrawMaterialPanel } from "../../features/draw/DrawMaterialPanel.jsx";
import { DrawSizePanel } from "../../features/draw/DrawSizePanel.jsx";

const PANELS = { material: DrawMaterialPanel, size: DrawSizePanel, craft: DrawCraftPanel };

/** 画板底栏三个入口（刻在什么上 / 大小和起点 / 怎么刻）打开的内容，共用一份表单属性。 */
export function DrawMaterialCard({ panel = "craft", ...props }) {
  const Panel = PANELS[panel];
  return <div id="draw-material-pane"><Panel {...props} /></div>;
}

/**
 * 创作画板顶部状态条的操作提示（2026-12-23）：代替 Excalidraw 自带的提示行，按当前工具与编辑状态给一句中文。
 * 纯函数，不依赖 React；`appState` / `elements` 为 Excalidraw onChange 给出的原始对象。
 */
export const DRAW_PAN_HINT = "移动画布：按住滚轮或空格拖动";
export const DRAW_PAN_HINT_TOUCH = "移动画布：双指拖动；双指捏合缩放";

const TOOL_HINTS = {
  hand: "拖动平移画布；Ctrl / ⌘ + 滚轮缩放",
  rectangle: "拖动画矩形；按住 Shift 画正方形",
  diamond: "拖动画菱形；按住 Shift 保持等宽高",
  ellipse: "拖动画椭圆；按住 Shift 画正圆",
  line: "拖动画直线；逐点单击画折线",
  arrow: "拖动画箭头；逐点单击画折线箭头",
  freedraw: "按住拖动自由绘制，松开完成",
  text: "单击画布输入文字",
  image: "单击放置图片，或拖动设定大小",
  eraser: "拖过图形即可擦除；按住 Alt 取消擦除",
  frame: "拖动画出画框",
  embeddable: "拖动框选区域以嵌入网页内容",
  laser: "按住拖动演示指示，不会留在画布上",
};

/** 触屏没有滚轮、空格和修饰键，换成手指说法；没列出的与电脑相同。 */
const TOUCH_TOOL_HINTS = {
  hand: "拖动平移画布；双指捏合缩放",
  rectangle: "拖动画矩形",
  diamond: "拖动画菱形",
  ellipse: "拖动画椭圆",
  line: "拖动画直线；逐点轻点画折线",
  arrow: "拖动画箭头；逐点轻点画折线箭头",
  text: "轻点画布输入文字",
  image: "轻点放置图片，或拖动设定大小",
  eraser: "拖过图形即可擦除",
};

function singleSelected(elements, appState) {
  const ids = Object.keys(appState.selectedElementIds || {}).filter((id) => appState.selectedElementIds[id]);
  return ids.length === 1 ? (elements || []).find((el) => el.id === ids[0] && !el.isDeleted) || null : null;
}

function touchToolHint(appState, elements) {
  if (!appState) return DRAW_PAN_HINT_TOUCH;
  if (appState.multiElement) return "轻点继续加点；点左下角的对勾完成";
  if (appState.editingTextElement) return "点画布空白处完成文字";
  if (appState.croppingElementId) return "拖动边框裁剪；点画布空白处完成";
  if (appState.isRotating) return "拖动旋转";
  const tool = appState.activeTool?.type;
  if (TOUCH_TOOL_HINTS[tool] || TOOL_HINTS[tool]) return TOUCH_TOOL_HINTS[tool] || TOOL_HINTS[tool];
  const selected = singleSelected(elements, appState);
  if (appState.isResizing && selected) return "拖动调整大小";
  if (selected?.type === "text") return "双击编辑文字";
  if (selected?.type === "image") return "双击图片可裁剪";
  return DRAW_PAN_HINT_TOUCH;
}

export function drawToolHint(appState, elements = [], { touch = false } = {}) {
  if (touch) return touchToolHint(appState, elements);
  if (!appState) return DRAW_PAN_HINT;
  if (appState.multiElement) return "单击继续加点；按 Esc 或回车完成";
  if (appState.editingTextElement) return "按 Esc 或 Ctrl / ⌘ + 回车完成文字";
  if (appState.croppingElementId) return "拖动边框裁剪；按回车完成";
  if (appState.isRotating) return "旋转中：按住 Shift 按固定角度转";
  const tool = appState.activeTool?.type;
  if (TOOL_HINTS[tool]) return TOOL_HINTS[tool];
  const selected = singleSelected(elements, appState);
  if (appState.isResizing && selected) {
    if (selected.type === "image") return "缩放中：按住 Shift 可自由拉伸";
    if (selected.type === "line" || selected.type === "arrow") return "按住 Shift 约束角度";
    return "缩放中：按住 Shift 保持比例";
  }
  if (selected?.type === "text") return "双击或按回车编辑文字";
  if (selected?.type === "image") return "双击图片可裁剪";
  return DRAW_PAN_HINT;
}

import { fitDrawContent } from "./fitDrawContent.js";
import { DrawStatus } from "./DrawStatus.jsx";
import React, { useEffect, useState } from "react";
import { CaptureUpdateAction, convertToExcalidrawElements, newElementWith } from "@excalidraw/excalidraw";
import {
  ArrowRight, Circle, Diamond, Ellipsis, Eraser, Image, Minus, MousePointer2, Pencil, Plus,
  Redo2, Sparkles, Square, Star, Triangle, Type, Undo2,
} from "lucide-react";
import { Button, Group, IconButton, Row } from "../../ui/index.js";
import { drawToolHint } from "./drawToolHints.js";
import { useTouchPointer } from "../../shared/lib/phoneLayout.js";

const shapes = [
  ["rectangle", "方形", Square], ["ellipse", "圆形", Circle], ["line", "直线", Minus],
  ["arrow", "箭头", ArrowRight], ["triangle", "三角形", Triangle], ["star", "星形", Star],
  ["diamond", "菱形", Diamond],
];
const tools = [
  ["selection", "选择", MousePointer2], ["shape", "形状", Square], ["freedraw", "画笔", Pencil],
  ["text", "文字", Type], ["image", "图片", Image], ["eraser", "橡皮", Eraser],
];

function addPolygon(api, star) {
  const { width, height, zoom, scrollX, scrollY, currentItemStrokeColor } = api.getAppState();
  const radius = Math.min(88, width / 5, height / 5) / zoom.value;
  const count = star ? 10 : 3;
  const points = Array.from({ length: count }, (_, i) => {
    const angle = i * 2 * Math.PI / count;
    const r = star && i % 2 ? radius * 0.43 : radius;
    return [r * Math.sin(angle), radius - r * Math.cos(angle)];
  });
  points.push([0, 0]);
  const [element] = convertToExcalidrawElements([{
    type: "line", points, x: width / (2 * zoom.value) - scrollX,
    y: height / (2 * zoom.value) - scrollY - radius,
    strokeColor: currentItemStrokeColor, roughness: 0, roundness: null,
  }]);
  api.setActiveTool({ type: "selection" });
  api.updateScene({
    elements: [...api.getSceneElements(), element],
    appState: { selectedElementIds: { [element.id]: true } },
    captureUpdate: CaptureUpdateAction.IMMEDIATELY,
  });
}

export function ShapeChoices({ api, close }) {
  return <Group>{shapes.map(([type, title, Icon]) => (
    <Row key={type} id={`draw-tool-${type}`} leading={<Icon size={18} />} title={title} onClick={() => {
      close();
      if (type === "star" || type === "triangle") addPolygon(api, type === "star");
      else api.setActiveTool({ type });
    }} />
  ))}</Group>;
}

const StyleDot = ({ color = "transparent" }) => <span className="m-draw-dot" aria-hidden="true" style={{ background: color }} />;

export function DrawStyle({ api, close }) {
  const change = (patch) => {
    const ids = api.getAppState().selectedElementIds;
    api.updateScene({
      appState: {
        ...(patch.strokeColor && { currentItemStrokeColor: patch.strokeColor }),
        ...(patch.backgroundColor && { currentItemBackgroundColor: patch.backgroundColor, currentItemFillStyle: "solid" }),
      },
      elements: api.getSceneElements().map((el) => ids[el.id] && !el.locked && el.type !== "image"
        ? newElementWith(el, patch) : el),
      captureUpdate: CaptureUpdateAction.IMMEDIATELY,
    });
    close();
  };
  return <>
    <Group label="线条">
      <Row leading={<StyleDot color="#1e1e1e" />} title="黑色线条" subtitle="会刻" onClick={() => change({ strokeColor: "#1e1e1e" })} />
      <Row leading={<StyleDot color="#ffffff" />} title="白色线条" subtitle="不刻" onClick={() => change({ strokeColor: "#ffffff" })} />
    </Group>
    <Group label="里面" note="只对方形、圆形这类封口的图形有用。">
      <Row leading={<StyleDot color="#ffffff" />} title="白色遮盖" subtitle="盖住的部分留白，不刻" onClick={() => change({ backgroundColor: "#ffffff", fillStyle: "solid" })} />
      <Row leading={<StyleDot />} title="取消遮盖" onClick={() => change({ backgroundColor: "transparent" })} />
    </Group>
  </>;
}

export function DrawTools({ api, stage, open, onAi, empty, status, statusSticky, onDismissStatus, warning, alert, boardNotice, undoClear, onFitView, children }) {
  const touch = useTouchPointer();
  const [tool, setTool] = useState("selection");
  const [outside, setOutside] = useState(false);
  const [zoom, setZoom] = useState(100);
  const [hint, setHint] = useState("");
  const [history, setHistory] = useState({});
  useEffect(() => {
    if (!api) return undefined;
    const sync = (elements, state) => {
      const type = state.activeTool.type;
      if (["frame", "magicframe", "embeddable", "laser"].includes(type)) {
        api.setActiveTool({ type: "selection" });
        return;
      }
      setOutside(state.scrolledOutside);
      setTool(type);
      setZoom(Math.round(state.zoom.value * 100));
      setHint(drawToolHint(state, elements, { touch }));
    };
    sync(api.getSceneElements(), api.getAppState());
    return api.onChange(sync);
  }, [api, touch]);

  // Excalidraw 0.18 的 history 仅公开 clear。由同一画布的原生按钮维护可用性和撤销栈。
  useEffect(() => {
    const root = stage.current?.querySelector(".excalidraw");
    if (!root) return undefined;
    const sync = () => {
      const next = {};
      for (const key of ["undo", "redo"]) {
        const button = root.querySelector(`[data-testid="button-${key}"]`);
        next[key] = Boolean(button && !button.disabled);
      }
      setHistory((old) => old.undo === next.undo && old.redo === next.redo ? old : next);
    };
    const observer = new MutationObserver(sync);
    observer.observe(root, { subtree: true, childList: true, attributeFilter: ["disabled"] });
    sync();
    return () => observer.disconnect();
  }, [api, stage]);
  const click = (selector) => stage.current?.querySelector(selector)?.click();
  const pick = (type) => type === "shape" ? open("shape") : api.setActiveTool({ type, insertOnCanvasDirectly: touch });
  return <>
    <div className="m-draw-tools m-draw-float" role="toolbar" aria-label="画板工具">
      {tools.map(([type, label, Icon]) => (
        <IconButton key={type} id={`draw-tool-${type}`} label={label} shape="square" disabled={!api}
          active={type === "shape" ? shapes.some(([key]) => key === tool) : type === tool}
          onClick={() => pick(type)}><Icon /></IconButton>
      ))}
      <span className="m-draw-tools-sep" aria-hidden="true" />
      <IconButton shape="square" label="让 AI 画" id="draw-ai-generate-btn" disabled={!api} onClick={onAi}><Sparkles /></IconButton>
      <IconButton shape="square" label="更多" id="draw-more" disabled={!api} onClick={() => open("more")}><Ellipsis /></IconButton>
    </div>
    {empty && tool === "selection" && api ? <div className="m-draw-empty">
      <b>想画什么？</b>
      <div>
        <Button size="sm" onClick={() => pick("image")}>放张图片</Button>
        <Button size="sm" onClick={() => open("import")}>导入图案</Button>
      </div>
    </div> : null}
    {outside && <Button id="draw-return" onClick={() => (onFitView ? onFitView() : fitDrawContent(api))}>滚动回到内容</Button>}
    <DrawStatus {...{ status, hint, warning, alert, boardNotice, undoClear }} sticky={statusSticky} onDismiss={onDismissStatus} />
    <div className="m-draw-bottom">
      <div className="m-draw-float">
        <IconButton shape="square" id="draw-undo" label="撤销" disabled={!history.undo} onClick={() => click('[data-testid="button-undo"]')}><Undo2 /></IconButton>
        <IconButton shape="square" id="draw-redo" label="重做" disabled={!history.redo} onClick={() => click('[data-testid="button-redo"]')}><Redo2 /></IconButton>
      </div>
      {children}
      <div className="m-draw-float m-draw-zoom">
        <IconButton shape="square" label="缩小" onClick={() => click(".zoom-out-button")}><Minus /></IconButton>
        <button type="button" id="draw-fit-view" title="让图案回到画面中间" onClick={() => (onFitView ? onFitView() : api && fitDrawContent(api))}>{zoom}%</button>
        <IconButton shape="square" label="放大" onClick={() => click(".zoom-in-button")}><Plus /></IconButton>
      </div>
    </div>
  </>;
}

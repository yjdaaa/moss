import { fitDrawContent } from "./fitDrawContent.js";
import React from "react";
import { Button, Group, LinkButton, Row, Sheet } from "../../ui/index.js";
import { materialLook } from "../../materials/materialLook.js";
import { DrawMaterialCard } from "../../components/draw/DrawMaterialCard.jsx";
import { DrawSendCard } from "../../components/draw/DrawSendCard.jsx";
import { OriginBadge } from "../../components/OriginBadge.jsx";
import { DrawStyle, ShapeChoices } from "./DrawTools.jsx";

const titles = {
  more: "更多", shape: "形状", style: "线条和遮盖", import: "导入图案",
  material: "刻在什么上", size: "大小和起点", craft: "怎么刻", send: "预览与任务",
};

export function DrawPanels({
  panel, open, drawSyncWarning, materialCardProps, sendCardProps, files, onOpenTwin, onOpenTwinHistory, status, previewNote, previewError,
}) {
  const close = () => open("");
  const { excalidrawAPI: api, busy, result, workflowId, previewStale, jobStatusUnknown } = sendCardProps;
  const { importInputRef, importSvgInputRef, downloadPng, downloadScene, clearCanvas, undoClearCanvas,
    canUndoClear, hasReferenceBackdrop, clearReferenceElements } = files;
  const run = (action) => () => { close(); action(); };
  const canPreview = Boolean(workflowId && !previewStale && !busy);
  return (
    <Sheet key={panel} open={Boolean(panel)} title={titles[panel]} size={panel === "send" ? "md" : "sm"}
      id="draw-panel" data-panel={panel} className="m-draw-sheet" onClose={close}
      headerLeft={null} headerRight={<LinkButton id="draw-panel-close" onClick={close}>完成</LinkButton>}>
      {drawSyncWarning && <div id="draw-panel-sync" title={drawSyncWarning} role="alert">暂未同步到本机服务</div>}
      {jobStatusUnknown && <div role="alert">任务状态未知，请到设备旁确认，不要重复发送。</div>}
      {previewError && panel !== "shape" && <div role="alert">{previewError}</div>}
      {panel === "shape" && <ShapeChoices api={api} close={close} />}
      {panel === "style" && <DrawStyle api={api} close={close} />}
      {panel === "more" && <>
        <Group>
          <Row id="draw-tab-send-btn" title="预览与任务" subtitle="移动激光头、两点对位、续雕、刻完反馈和下载 G 码"
            chevron onClick={() => open("send")} />
          <Row id="draw-twin" title="立体看看" disabled={!canPreview} disabledReason="需要当前图案的预览"
            onClick={run(() => onOpenTwin(result.result))} />
          <Row id="draw-twin-history" title="推演最近的任务" subtitle="选择历史刀路，逐行、循环或分层查看" chevron
            onClick={run(onOpenTwinHistory)} />
          <Row title="大小和起点" chevron onClick={() => open("size")} />
          <Row title="怎么刻" subtitle="分层、功率和速度" chevron onClick={() => open("craft")} />
          <Row id="draw-dock-connection" title="连接雕刻机" subtitle={sendCardProps.connectionView.targetText} value={sendCardProps.connectionView.statusText}
            onClick={run(sendCardProps.onOpenConnection)} />
        </Group>
      </>}
      {["import", "more"].includes(panel) && <Group>
        <Row id="draw-import-svg" title="导入图案" subtitle="SVG 或 DXF" onClick={run(() => importSvgInputRef.current.click())} />
        <Row id="draw-import-scene" title="打开以前画的" subtitle="选择本地场景文件（.excalidraw 或 .json）" onClick={run(() => importInputRef.current.click())} />
      </Group>}
      {panel === "more" && <>
        <Group>
          <Row id="draw-save-scene" title="存一份" subtitle="保存场景和图层" onClick={run(downloadScene)} />
          <Row id="draw-export-png" title="存成 PNG 图片" onClick={run(downloadPng)} />
          {hasReferenceBackdrop && <Row id="draw-clear-reference" title="移除底图" onClick={run(clearReferenceElements)} />}
          {canUndoClear ? <Row id="draw-undo-clear" title="撤销清空" onClick={run(undoClearCanvas)} />
            : <Row id="draw-clear-canvas" title="清空画板" danger disabled={busy} onClick={run(clearCanvas)} />}
        </Group>
        <Group label="画布">
          <Row title="线条和遮盖" id="draw-style" onClick={() => open("style")} />
          <Row title="让图案回到画面中间" onClick={run(() => fitDrawContent(api))} />
          <Row title="搜索文字" onClick={run(() => api.toggleSidebar({ name: "default", tab: "search", force: true }))} />
          <Row title="快捷键和帮助" onClick={run(() => api.updateScene({ appState: { openDialog: { name: "help" } } }))} />
        </Group>
      </>}
      {["material", "size", "craft"].includes(panel) && <DrawMaterialCard {...materialCardProps} panel={panel} />}
      {panel === "send" && previewNote && <p className="m-gnote">{previewNote}</p>}
      {panel === "send" && <DrawSendCard {...sendCardProps} />}
      {["send", "craft", "more"].includes(panel) && <p className="m-gnote" role="status">{status}</p>}
    </Sheet>
  );
}

function dimensions(record, summary) {
  const width = Number(summary?.actual_width_mm ?? record?.artifacts?.width_mm);
  const height = Number(summary?.actual_height_mm ?? record?.artifacts?.height_mm);
  return [width, height].every((v) => Number.isFinite(v) && v > 0)
    ? `${+width.toFixed(2)} × ${+height.toFixed(2)} mm` : "大小未知";
}

export function DrawBar({
  form, open, empty, onAi, method, busy, workflowId, previewStale, previewError,
  result, jobSummary, jobActive, hostReady, canConfirmSend, externalBusy, externalReason,
  openSendConfirmation, runFraming, onOpenConnection, generatePreview,
}) {
  const ready = workflowId && !previewStale;
  const record = result?.result;
  const origin = ready && record?.registration ? "point2" : form.origin;
  const seconds = Number(jobSummary?.estimated_seconds ?? record?.artifacts?.time_estimate?.estimated_seconds);
  const time = jobSummary?.estimated_display || (Number.isFinite(seconds) && seconds > 0 ? `${Math.ceil(seconds)} 秒` : "");
  const thickness = form.thickness_mm === "surface" ? "表面通用" : form.thickness_mm ? `${form.thickness_mm} mm` : "";
  const blocked = busy || !ready || !hostReady || jobActive || externalBusy;
  return (
    <div className="m-draw-bar" data-testid="draw-bottom">
      <button id="draw-dock-material" className="m-draw-chip" onClick={() => open("material")}>
        <img src={materialLook(form.material).swatch} alt="" />
        <span>{form.material || "选材料"} {thickness}</span>
      </button>
      <button id="draw-tab-craft-btn" className="m-draw-chip" title="怎么刻" onClick={() => open("craft")}>{method}</button>
      <button id="draw-size" className="m-draw-size" aria-label="改大小和起点" onClick={() => open("size")}>
        <b>{empty ? "还没画东西" : ready ? dimensions(record, jobSummary) : previewError ? "预览失败" : "正在更新…"}</b>
        {!empty && ready && <span>{time ? `约 ${time}` : "时间未知"}</span>}
      </button>
      <div className="m-draw-tip" id="draw-dock-origin">
        {!empty && <>
          <OriginBadge origin={origin} />
          <button onClick={() => open("size")}>开刻前，对准{origin === "point2" ? "第 2 个标记" : origin === "center" ? "图案正中间" : "图案左下角"}</button>
          <LinkButton id="draw-dock-preview-summary" onClick={() => open("send")}>看预览 / 移头</LinkButton>
        </>}
      </div>
      <div className="m-draw-actions">
        {jobActive ? <Button variant="pri" onClick={() => open("send")}>查看任务</Button>
          : empty ? <Button variant="pri" onClick={onAi}>让 AI 画</Button>
          : previewError && !ready ? <Button variant="pri" disabled={busy} onClick={() => generatePreview()}>重试预览</Button>
          : <>
            <Button id="draw-frame" disabled={blocked || !jobSummary?.actual_width_mm} onClick={runFraming}>走边框</Button>
            {ready && !hostReady ? <Button id="draw-dock-send-btn" variant="pri" onClick={onOpenConnection}>连接雕刻机</Button> :
              <Button variant="pri" id="draw-dock-send-btn" disabled={busy || !canConfirmSend}
                title={externalReason || undefined} onClick={openSendConfirmation}>开始雕刻</Button>}
          </>}
      </div>
    </div>
  );
}

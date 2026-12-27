import { fitDrawContent } from "./fitDrawContent.js";
import React from "react";
import { Button, Group, LinkButton, Row, Sheet, Warn } from "../../ui/index.js";
import { materialLook } from "../../materials/materialLook.js";
import { DrawMaterialCard } from "./DrawMaterialCard.jsx";
import { DrawSendCard, DrawSendFooter } from "./DrawSendCard.jsx";
import { OriginBadge } from "../../ui/OriginBadge.jsx";
import { ORIGIN_LABELS, drawOriginKind, drawSizeText, drawTimeText } from "./drawFormat.js";
import { DrawStyle, ShapeChoices } from "./DrawTools.jsx";

const titles = {
  more: "更多", shape: "形状", style: "线条和遮盖", import: "导入图案",
  material: "刻在什么上", size: "大小和起点", craft: "怎么刻", send: "预览与任务",
};

export function DrawPanels({
  panel, open, drawSyncWarning, materialCardProps, sendCardProps, files, onOpenTwin, onOpenTwinHistory, status, previewError, onFitView,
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
      headerLeft={null} headerRight={<LinkButton id="draw-panel-close" onClick={close}>完成</LinkButton>}
      footer={panel === "send" ? <DrawSendFooter {...sendCardProps} /> : null}>
      {drawSyncWarning && <div id="draw-panel-sync" title={drawSyncWarning} role="alert">暂未同步到本机服务</div>}
      {jobStatusUnknown && <Warn tone="error">任务状态未知，请到设备旁确认，不要重复发送。</Warn>}
      {previewError && panel !== "shape" && <Warn tone="error">{previewError}</Warn>}
      {panel === "shape" && <ShapeChoices api={api} close={close} />}
      {panel === "style" && <DrawStyle api={api} close={close} />}
      {panel === "more" && <Group>
        <Row id="draw-tab-send-btn" title="预览与任务" subtitle="看效果、移动激光头、对位" chevron onClick={() => open("send")} />
        <Row id="draw-twin" title="立体看看" disabled={!canPreview} disabledReason="画好并出了预览才能看"
          chevron onClick={run(() => onOpenTwin(result.result))} />
        <Row id="draw-twin-history" title="回看以前刻过的" chevron onClick={run(onOpenTwinHistory)} />
        <Row id="draw-dock-connection" title="雕刻机" subtitle={sendCardProps.connectionView.targetText} value={sendCardProps.connectionView.statusText}
          chevron onClick={run(sendCardProps.onOpenConnection)} />
      </Group>}
      {["import", "more"].includes(panel) && <Group label={panel === "more" ? "文件" : null}>
        <Row id="draw-import-svg" title="导入图案" subtitle="SVG 或 DXF 文件" onClick={run(() => importSvgInputRef.current.click())} />
        <Row id="draw-import-scene" title="打开以前画的" subtitle="用“存一份”存下来的文件" onClick={run(() => importInputRef.current.click())} />
        {panel === "more" && <>
          <Row id="draw-save-scene" title="存一份" subtitle="以后能打开接着画" onClick={run(downloadScene)} />
          <Row id="draw-export-png" title="存成图片" onClick={run(downloadPng)} />
        </>}
      </Group>}
      {panel === "more" && <Group label="画布">
        <Row title="线条和遮盖" id="draw-style" chevron onClick={() => open("style")} />
        <Row id="draw-fit-view-menu" title="让图案回到画面中间" onClick={run(() => (onFitView ? onFitView() : fitDrawContent(api)))} />
        <Row title="搜索文字" onClick={run(() => api.toggleSidebar({ name: "default", tab: "search", force: true }))} />
        <Row title="快捷键和帮助" onClick={run(() => api.updateScene({ appState: { openDialog: { name: "help" } } }))} />
        {hasReferenceBackdrop && <Row id="draw-clear-reference" title="移除底图" subtitle="照片只能比着摆位置，不会刻；开刻前先走一圈边框"
          onClick={run(clearReferenceElements)} />}
        {canUndoClear ? <Row id="draw-undo-clear" title="撤销清空" onClick={run(undoClearCanvas)} />
          : <Row id="draw-clear-canvas" title="清空画板" danger disabled={busy} onClick={run(clearCanvas)} />}
      </Group>}
      {["material", "size", "craft"].includes(panel) && <DrawMaterialCard {...materialCardProps} panel={panel} onDone={close} />}
      {panel === "send" && <DrawSendCard {...sendCardProps} />}
      {["send", "craft"].includes(panel) && status && <p className="m-gnote" role="status">{status}</p>}
    </Sheet>
  );
}

export function DrawBar({
  form, open, empty, onAi, method, busy, workflowId, previewStale, previewError,
  result, jobSummary, jobActive, hostReady, canConfirmSend, externalBusy, externalReason,
  openSendConfirmation, runFraming, onOpenConnection, generatePreview,
}) {
  const ready = workflowId && !previewStale;
  const record = result?.result;
  const origin = drawOriginKind(ready ? record : null, form.origin);
  const thickness = form.thickness_mm === "surface" ? "表面" : form.thickness_mm ? `${form.thickness_mm} mm` : "";
  const blocked = busy || !ready || !hostReady || jobActive || externalBusy;
  return (
    <div className="m-draw-bar" data-testid="draw-bottom">
      <button id="draw-dock-material" className="m-draw-chip" onClick={() => open("material")}>
        <img src={materialLook(form.material).swatch} alt="" />
        <span>{form.material || "选材料"} {thickness}</span>
      </button>
      <button id="draw-tab-craft-btn" className="m-draw-chip" title="怎么刻" onClick={() => open("craft")}>{method}</button>
      <button id="draw-size" className="m-draw-size" aria-label="改大小和起点" onClick={() => open("size")}>
        <b>{empty ? "还没画东西" : ready ? drawSizeText(record, jobSummary) || "大小未知" : previewError ? "预览失败" : "正在更新…"}</b>
        {!empty && ready && <span>{drawTimeText(record, jobSummary) || "时间未知"}</span>}
      </button>
      <div className="m-draw-tip" id="draw-dock-origin">
        {!empty && <>
          <OriginBadge origin={origin} />
          <button onClick={() => open("size")}>开刻前，对准{ORIGIN_LABELS[origin]}</button>
          <LinkButton id="draw-dock-preview-summary" onClick={() => open("send")}>看预览 / 移动激光头</LinkButton>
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

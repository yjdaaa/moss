import React, { useEffect, useState } from "react";
import { Button, CardBlock, Group, Row, Sheet } from "../../ui/index.js";
import { useRecentWorks } from "../../engrave/useRecentWorks.js";
import { useLiveOverride } from "../../engrave/useLiveOverride.js";
import {
  clearBufferedDeviceLogs, DEVICE_LOG_EVENT, emitDeviceLog, readBufferedDeviceLogs,
} from "../../shared/device/deviceConnection.js";
import { ConsoleDrawer } from "../../shared/workbench/ConsoleDrawer.jsx";
import { FeedbackPanel } from "../../shared/workbench/FeedbackPanel.jsx";
import {
  recentTaskLabel, actualParamsText, formatControllerOverrideText, workflowMidtoneNote, workflowParamSourceInfo,
  workbenchPreviewWarnings, workbenchSendWarnings,
} from "../../shared/engrave/workbenchParams.js";
import { timeEstimateNote } from "../../shared/materials/fillOptions.js";

export function LaserProgress({ send, activeJobs, workflow, connectionForm }) {
  const { sendProgress, overlayStatus, pollSafetyNotice } = send;
  const { canOverride, liveOverrideState, overrideModified, busyAction, sendOverride, error } = useLiveOverride({
    sendProgress, activeJobs, currentWorkflow: workflow, connectionTarget: connectionForm, overlayStatus, onLog: emitDeviceLog,
  });
  const warnings = workbenchSendWarnings(sendProgress, workflow);
  if (!canOverride && !pollSafetyNotice && !warnings.length && !liveOverrideState) return null;
  return (
    <Group>
      {pollSafetyNotice && <CardBlock role="alert">{pollSafetyNotice}</CardBlock>}
      {warnings.length > 0 && <CardBlock role="alert" id="laser-send-warnings">{warnings.join("；")}</CardBlock>}
      {canOverride && (
        <div id="laser-live-override-bar" role="group" aria-label="加工中实时功率与速度微调">
          {[["power", "功率"], ["feed", "速度"]].map(([kind, label]) => (
            <Row key={kind} title={label} trailing={
              [["minus_10", "−10%"], ["reset", "100%"], ["plus_10", "+10%"]].map(([action, text]) => (
                <Button key={action} size="sm" aria-label={`${label} ${text}`} disabled={Boolean(busyAction)}
                  onClick={() => void sendOverride(`${kind}_override_${action}`)}>{text}</Button>
              ))
            } />
          ))}
          {error && <CardBlock role="alert">{error}</CardBlock>}
        </div>
      )}
      {liveOverrideState && <Row id="laser-live-override-status" title={overrideModified ? "最近报告的倍率（非 100%）" : "最近报告的倍率"} subtitle={formatControllerOverrideText(liveOverrideState)} />}
    </Group>
  );
}

export function LaserSummary({ workflow, assets, stale, gcodeExport }) {
  const source = workflowParamSourceInfo(workflow);
  const warnings = workbenchPreviewWarnings(workflow);
  const notes = [assets.dimensions?.originNote, assets.fitNote, assets.routeNote, assets.fillNote, timeEstimateNote(assets.timeEstimate)];
  return (
    <Group label="当前作品">
      {stale && <CardBlock role="alert">预览已过期，请先回到作品更新。</CardBlock>}
      {warnings.length > 0 && <CardBlock role="status" id="laser-preview-warnings">{warnings.join("；")}</CardBlock>}
      <Row title={actualParamsText(workflow, { includeSource: !source }) || "按文件内参数"}
        subtitle={[source?.label, source?.machineName, workflowMidtoneNote(workflow)].filter(Boolean).join(" · ")} />
      {notes.filter(Boolean).map((note, index) => <CardBlock key={index}>{note}</CardBlock>)}
      <Row id="laser-export" title="导出 G 码文件" chevron
        disabled={gcodeExport.exporting || !(assets.gcodeText || workflow.artifacts?.gcode_file)}
        onClick={() => void gcodeExport.exportGcode()} />
    </Group>
  );
}

export function LaserRecords({ engrave, onClose, onOpenMake, ...gateway }) {
  const recent = useRecentWorks({ limit: 20, recallableOnly: true });
  const [logs, setLogs] = useState(readBufferedDeviceLogs);
  useEffect(() => {
    const append = (event) => setLogs((prev) => [...prev.slice(-99), event.detail]);
    window.addEventListener(DEVICE_LOG_EVENT, append);
    return () => window.removeEventListener(DEVICE_LOG_EVENT, append);
  }, []);
  const { draft, preview, send, framing, gcodeExport } = engrave;
  const { assets, activeTool } = draft;
  const { workflow } = preview;
  const matching = send.activeWorkflowId === workflow?.workflow_id;
  const progress = matching ? send.sendProgress : null;
  return (
    <Sheet open title="发送记录和 G 码" className="m-laser-sheet" size="md" onClose={onClose} closeLabel="完成" headerRight={null}>
      <ConsoleDrawer logs={logs} onClear={() => { clearBufferedDeviceLogs(); setLogs([]); }}
        gcodeText={assets.gcodeText} gcodeLineCount={assets.gcodeLineCount} gcodeLoading={assets.gcodeLoading}
        gcodeFileKey={workflow?.artifacts?.gcode_file ? `${workflow.workflow_id}:${workflow.artifacts.gcode_file}` : ""}
        onRequestGcode={assets.ensureGcodeText} currentLine={progress?.sent || 0} totalLines={progress?.total || 0}
        {...gateway} />
      {workflow && <LaserSummary workflow={workflow} assets={assets} stale={preview.previewStale} gcodeExport={gcodeExport} />}
      {activeTool !== "gcode" && workflow?.workflow_id && (
        <Group label="加工反馈">
          <CardBlock>
            <FeedbackPanel workflowId={workflow.workflow_id} origin={workflow.feedback_origin} showHeading={false}
              disabled={!preview.canActOnPreview || framing.framingBusy || send.isJobActive}
              onAdopt={async (next) => {
                if (await preview.adoptDerivedWorkflow(next, "调参预览")) {
                  onClose();
                  onOpenMake(activeTool);
                }
              }} />
          </CardBlock>
        </Group>
      )}
      {(draft.uploadedImagePath || draft.uploadedGcodePath) && (
        <Group label="已选文件" note="只从当前草稿里移除，原文件还在。">
          {draft.uploadedImagePath && <Row title="移除照片" subtitle={draft.uploadedImageName} disabled={preview.busy}
            onClick={() => {
              draft.imageUploadSeqRef.current += 1;
              draft.setUploadedImagePath("");
              draft.setUploadedImageName("");
              draft.setUploadedImageThumb("");
              draft.setUploadedImageMeta(null);
            }} />}
          {draft.uploadedGcodePath && <Row title="移除刀路文件" subtitle={draft.uploadedGcodeName} disabled={preview.busy}
            onClick={() => {
              draft.gcodeUploadSeqRef.current += 1;
              draft.setUploadedGcodePath("");
              draft.setUploadedGcodeName("");
            }} />}
        </Group>
      )}
      <Group label="最近任务" note="只填回参数并重新预览，不会直接发送。">
        <Row title={recent.loading ? "读取中…" : recent.status === "idle" ? "查看可回填的任务" : "刷新任务"}
          disabled={recent.loading} onClick={() => void recent.reload()} />
        {recent.error && <CardBlock role="alert">{recent.error}</CardBlock>}
        {recent.status === "ready" && !recent.items.length && <Row title="还没有可回填的任务" />}
        {recent.items.map((item) => <Row key={item.workflow_id} title={recentTaskLabel(item)}
          disabled={preview.busy} chevron onClick={() => { onClose(); onOpenMake(item.source_type, item); }} />)}
      </Group>
    </Sheet>
  );
}

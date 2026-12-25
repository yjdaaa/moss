import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useInFlightEstop } from "../../app/inFlightTargets.js";
import { useEngraveDraft } from "../../engrave/useEngraveDraft.js";
import { useEngraveFraming } from "../../engrave/useEngraveFraming.js";
import { useEngravePreview } from "../../engrave/useEngravePreview.js";
import { useEngraveSend } from "../../engrave/useEngraveSend.js";
import { useGcodeExport } from "../../engrave/useGcodeExport.js";
import { useLiveOverride } from "../../engrave/useLiveOverride.js";
import { MakeSheet } from "./MakeSheet.jsx";
import { installMakeDemoFetch } from "./makeDemoFixture.js";

/**
 * 样张页外壳级创作弹层宿主（接假后端夹具）：
 * 把 `useEngraveDraft`、`useEngraveSend` 与 `useInFlightEstop` 挂在外壳层，
 * 验证“开刻后弹层收起卸载，在途发送跟踪与急停目标仍留着，按急停仍停到那台机器”。
 */
export function MakeDemoHost({
  open,
  tool,
  onClose,
  connected = true,
  previewDelayMs = 60,
  previewFail = false,
  forceRepeatSha = false,
  onOutcome = null,
}) {
  const cfgRef = useRef({ connected, previewDelayMs, previewFail, forceRepeatSha });
  cfgRef.current = { connected, previewDelayMs, previewFail, forceRepeatSha };

  const [fixtureReady, setFixtureReady] = useState(false);
  const demoLogRef = useRef(null);

  useEffect(() => {
    const installed = installMakeDemoFetch(cfgRef);
    demoLogRef.current = installed.log;
    setFixtureReady(true);
    return () => {
      installed.restore();
    };
  }, []);

  if (!fixtureReady) return null;

  return (
    <MakeDemoShell
      open={open}
      tool={tool}
      onClose={onClose}
      connected={connected}
      forceRepeatSha={forceRepeatSha}
      onOutcome={onOutcome}
    />
  );
}

function MakeDemoShell({
  open,
  tool,
  onClose,
  connected,
  forceRepeatSha,
  onOutcome,
}) {
  const connectionForm = useMemo(
    () => ({
      connection_mode: "network",
      port: "",
      baudrate: "115200",
      network_host: "192.0.2.10",
      network_telnet_port: "23",
    }),
    [],
  );
  const deviceConnection = useMemo(
    () => ({
      connectionMode: "network",
      serialPort: "",
      baudrate: 115200,
      networkHost: "192.0.2.10",
      telnetPort: 23,
    }),
    [],
  );
  const connectionStatus = useMemo(
    () =>
      connected
        ? {
            connected: true,
            isFluidnc: true,
            targetKey: "network:192.0.2.10:23",
            summary: "FluidNC 雕刻机（假后端）",
          }
        : {
            connected: false,
            isFluidnc: false,
            targetKey: "",
            summary: "未连接",
          },
    [connected],
  );

  const connectionFormRef = useRef(connectionForm);
  const deviceConnectionRef = useRef(deviceConnection);
  const connectionStatusRef = useRef(connectionStatus);
  connectionFormRef.current = connectionForm;
  deviceConnectionRef.current = deviceConnection;
  connectionStatusRef.current = connectionStatus;

  const addLog = useCallback(
    (tag, msg) => {
      onOutcome?.(`[${tag}] ${msg}`);
    },
    [onOutcome],
  );

  const draft = useEngraveDraft({
    connectionTarget: connectionForm,
    connectionStatus,
    networkHost: "192.0.2.10",
    addLog,
    persist: false,
  });

  // 打开照片演示时预置一张演示照片（雪山.jpg），方便直接看到真实木板照片效果
  useEffect(() => {
    if (open && tool === "image" && !draft.uploadedImagePath) {
      draft.setUploadedImagePath("uploads/demo-snow.jpg");
      draft.setUploadedImageName("雪山.jpg");
      draft.setImageWidthMm("60");
    }
  }, [open, tool, draft]);

  const resetRunStateRef = useRef(null);
  const handleResetRunState = useCallback(() => resetRunStateRef.current?.(), []);

  const preview = useEngravePreview({
    draft,
    deviceConnection,
    onResetRunState: handleResetRunState,
    onLog: addLog,
    autoPreview: { enabled: open, debounceMs: 180, useDraft: true },
  });

  const liveOverride = useLiveOverride({
    currentWorkflow: preview.workflow,
    connectionTarget: connectionForm,
    onLog: addLog,
  });

  const framing = useEngraveFraming({
    workflowRef: preview.workflowRef,
    previewStaleRef: preview.previewStaleRef,
    previewBusyRef: preview.busyRef,
    currentWorkflowId: preview.workflow?.workflow_id || "",
    currentSignature: draft.currentSignature,
    previewStale: preview.previewStale || preview.isUpdatingPreview,
    dimensions: draft.assets.dimensions,
    connectionFormRef,
    connectionStatusRef,
    framingShape: draft.calibration.framingShape,
    busy: preview.isUpdatingPreview,
    confirmStyle: "sheet",
    onLog: addLog,
  });

  const send = useEngraveSend({
    workflowRef: preview.workflowRef,
    setWorkflow: preview.setWorkflow,
    previewStaleRef: preview.previewStaleRef,
    previewBusyRef: preview.busyRef,
    currentWorkflowId: preview.workflow?.workflow_id || "",
    currentSignature: draft.currentSignature,
    previewStale: preview.previewStale || preview.isUpdatingPreview,
    dimensions: draft.assets.dimensions,
    timeEstimate: draft.assets.timeEstimate,
    material: draft.selectedMaterial,
    thickness: draft.selectedThickness,
    surfaceOnlyMaterial: draft.assets.surfaceOnlyMaterial,
    gcodeLineCount: draft.assets.gcodeLineCount,
    connectionFormRef,
    deviceConnectionRef,
    connectionStatusRef,
    controllerOverride: liveOverride.controllerOverride,
    onControllerOverrideChange: liveOverride.setControllerOverride,
    offlineSd: draft.offlineSd,
    confirmStyle: "sheet",
    onSendAccepted: () => {
      preview.clearDraftId();
      onOutcome?.("已提交开刻并收起弹层，外壳层继续跟踪在途任务与急停目标");
      onClose?.("started");
    },
    onLog: addLog,
  });
  resetRunStateRef.current = send.resetRunState;

  // 若勾选“模拟重复刻”，预先写入上次发送的同 SHA
  useEffect(() => {
    if (forceRepeatSha) {
      send.setLastSentSha256("b".repeat(64));
    }
  }, [forceRepeatSha, send]);

  const gcodeExport = useGcodeExport({
    workflow: preview.workflow,
    gcodeText: draft.assets.gcodeText,
    ensureGcodeText: draft.assets.ensureGcodeText,
    onLog: addLog,
  });

  // 挂在外壳层的在途急停兜底：MakeSheet 卸载后按急停仍会停到 192.0.2.10:23
  useInFlightEstop();

  const engrave = useMemo(
    () => ({ draft, preview, framing, send, gcodeExport, liveOverride }),
    [draft, preview, framing, send, gcodeExport, liveOverride],
  );

  return (
    <MakeSheet
      open={open}
      tool={tool}
      draft={draft}
      engrave={engrave}
      onClose={onClose}
      connectionForm={connectionForm}
      connectionStatus={connectionStatus}
      onNavigate={(path) => onOutcome?.(`已清洗矢量并交接给画板（${path}）`)}
      onOpenConnect={() => onOutcome?.("点击了连接雕刻机")}
      onOpenJog={() => onOutcome?.("点击了移动激光头")}
      onLog={addLog}
    />
  );
}

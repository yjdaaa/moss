import { useCallback, useMemo, useRef } from "react";
import { useEngraveDraft } from "./useEngraveDraft.js";
import { useEngraveFraming } from "./useEngraveFraming.js";
import { useEngravePreview } from "./useEngravePreview.js";
import { useEngraveSend } from "./useEngraveSend.js";
import { useGcodeExport } from "./useGcodeExport.js";
import { useLiveOverride } from "./useLiveOverride.js";

/**
 * 外壳级雕刻会话总装配 Hook（单一接线入口，外壳与样张页共用）：
 * 一次挂载草稿、自动草稿预览、走边框、发送跟踪、实时倍率与 G-code 导出，
 * 创作弹层收起卸载后，草稿内容、在途发送轮询与急停登记都保留在外壳层不丢失。
 */
export function useEngraveSession({
  connectionForm,
  deviceConnection,
  connectionStatus = null,
  activeJobs = [],
  dryRunStatus = null,
  networkHost = "",
  setNetworkHost = null,
  externalMcpStatus = null,
  initialTool = "text",
  autoPreviewEnabled = false,
  debounceMs = 500,
  persist = true,
  storagePrefix = "laser-forge",
  defaultImageOrigin = "center",
  explicitImageOrigin = true,
  confirmStyle = "sheet",
  verifyConnectionBeforeSend = null,
  onSendAccepted = null,
  onLog = null,
} = {}) {
  const connMode = connectionForm?.connection_mode || deviceConnection?.connectionMode || "network";
  const connPort = connectionForm?.port ?? deviceConnection?.serialPort ?? "";
  const connBaudrate = String(connectionForm?.baudrate ?? deviceConnection?.baudrate ?? "115200");
  const connHost = connectionForm?.network_host ?? deviceConnection?.networkHost ?? networkHost ?? "";
  const connTelnetPort = String(connectionForm?.network_telnet_port ?? deviceConnection?.telnetPort ?? "23");

  const stableConnectionForm = useMemo(
    () => ({
      connection_mode: connMode,
      port: connPort,
      baudrate: connBaudrate,
      network_host: connHost,
      network_telnet_port: connTelnetPort,
    }),
    [connMode, connPort, connBaudrate, connHost, connTelnetPort],
  );
  const stableDeviceConnection = useMemo(
    () => ({
      connectionMode: connMode,
      serialPort: connPort,
      baudrate: Number(connBaudrate) || 115200,
      networkHost: connHost,
      telnetPort: Number(connTelnetPort) || 23,
    }),
    [connMode, connPort, connBaudrate, connHost, connTelnetPort],
  );

  const connectionFormRef = useRef(stableConnectionForm);
  const deviceConnectionRef = useRef(stableDeviceConnection);
  const connectionStatusRef = useRef(connectionStatus);
  const onSendAcceptedRef = useRef(onSendAccepted);
  connectionFormRef.current = stableConnectionForm;
  deviceConnectionRef.current = stableDeviceConnection;
  connectionStatusRef.current = connectionStatus;
  onSendAcceptedRef.current = onSendAccepted;

  const draft = useEngraveDraft({
    connectionTarget: stableConnectionForm,
    connectionStatus,
    networkHost: connHost,
    setNetworkHost,
    externalMcpStatus,
    addLog: onLog,
    initialTool,
    persist,
    storagePrefix,
    defaultImageOrigin,
    explicitImageOrigin,
  });

  const resetRunStateRef = useRef(null);
  const handleResetRunState = useCallback(() => resetRunStateRef.current?.(), []);

  const preview = useEngravePreview({
    draft,
    deviceConnection: stableDeviceConnection,
    onResetRunState: handleResetRunState,
    onLog,
    autoPreview: { enabled: Boolean(autoPreviewEnabled), debounceMs, useDraft: true },
  });

  const liveOverride = useLiveOverride({
    activeJobs,
    currentWorkflow: preview.workflow,
    connectionTarget: stableConnectionForm,
    onLog,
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
    confirmStyle,
    onLog,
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
    activeJobs,
    dryRunStatus,
    offlineSd: draft.offlineSd,
    verifyConnectionBeforeSend,
    confirmStyle,
    onSendAccepted: (res) => {
      preview.clearDraftId();
      onSendAcceptedRef.current?.(res);
    },
    onLog,
  });
  resetRunStateRef.current = send.resetRunState;

  const gcodeExport = useGcodeExport({
    workflow: preview.workflow,
    gcodeText: draft.assets.gcodeText,
    ensureGcodeText: draft.assets.ensureGcodeText,
    onLog,
  });

  return useMemo(
    () => ({
      draft,
      preview,
      framing,
      send,
      gcodeExport,
      liveOverride,
      activeJobs,
      connectionForm: stableConnectionForm,
      connectionStatusRef,
    }),
    [draft, preview, framing, send, gcodeExport, liveOverride, activeJobs, stableConnectionForm],
  );
}

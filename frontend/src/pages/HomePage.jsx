import React, { useState, useEffect, useRef, useCallback, useMemo } from "react";
import {
  Type,
  FileCode,
  Image as ImageIcon,
  PenTool,
  ArrowUpRight,
} from "lucide-react";
import { postJson } from "../api/client.js";
import { MaterialModal } from "../components/MaterialModal.jsx";
import { ConsoleDrawer } from "../components/ConsoleDrawer.jsx";
import { FeedbackPanel } from "../components/FeedbackPanel.jsx";
import { showAlert, showEstopResult } from "../appDialog.js";
import { estopTargetArgs, visibleEstopContext, withConnectedEstopTarget } from "../globalEstop.js";
import { usePageEmergencyStop } from "../usePageEstop.js";
import { FoldHeader } from "../components/FoldHeader.jsx";
import { writeMachineMotion } from "../fillOptions.js";
import { WbCard, WorkbenchCanvas } from "../components/WorkbenchCanvas.jsx";
import { WorkbenchLinkCard } from "../components/workbench/WorkbenchLinkCard.jsx";
import { WorkbenchTextTool } from "../components/workbench/WorkbenchTextTool.jsx";
import { WorkbenchRecentTasks } from "../components/workbench/WorkbenchRecentTasks.jsx";
import { WorkbenchImageTool } from "../components/workbench/WorkbenchImageTool.jsx";
import { WorkbenchGcodeTool } from "../components/workbench/WorkbenchGcodeTool.jsx";
import { WorkbenchMaterialCard } from "../components/workbench/WorkbenchMaterialCard.jsx";
import { WorkbenchMonitorCard } from "../components/workbench/WorkbenchMonitorCard.jsx";
import { loadWorkbenchPreviewUrl } from "../components/workbench/useWorkbenchAssets.js";
import { drawTargetLabel, drawTargetReady } from "../drawConnection.js";
import {
  DEVICE_LOG_EVENT,
  disconnectControllerConnection,
  formatNetworkTargetHost,
  normalizeSerialPort,
  probeControllerConnection,
  readBufferedDeviceLogs,
  syncHardwareMachineFeatures,
  syncHardwareWorkspaceLimits,
} from "../deviceConnection.js";
import {
  applyAuthoritativeMachineProfilesSnapshot,
  clearTargetMachineProfile,
} from "../machineProfileSync.js";
import { useDeviceConnection } from "../useDeviceConnection.js";
import { useEngraveDraft } from "../engrave/useEngraveDraft.js";
import { useEngravePreview } from "../engrave/useEngravePreview.js";
import { useEngraveFraming } from "../engrave/useEngraveFraming.js";
import { useEngraveSend } from "../engrave/useEngraveSend.js";
import { useLiveOverride } from "../engrave/useLiveOverride.js";
import { useGcodeExport } from "../engrave/useGcodeExport.js";

export { loadWorkbenchPreviewUrl };

export function HomePage({
  onNavigate,
  connectionStatus,
  setConnectionStatus,
  onOpenConnection = null,
  mcpStatus: externalMcpStatus = null,
  voiceStatus = null,
  onOpenVoice = null,
  activeJobs = [],
  dryRunStatus = null,
}) {
  // Connection state（连接参数读写收口在 useDeviceConnection，全站共用同一份存储）
  const {
    connectionMode,
    serialPort,
    baudrate,
    networkHost,
    setNetworkHost,
    telnetPort,
  } = useDeviceConnection({ numeric: true });
  const deviceConnection = useMemo(
    () => ({ connectionMode, serialPort, baudrate, networkHost, telnetPort }),
    [connectionMode, serialPort, baudrate, networkHost, telnetPort],
  );
  const connectionForm = useMemo(
    () => ({
      connection_mode: connectionMode,
      port: serialPort,
      baudrate: String(baudrate),
      network_host: networkHost,
      network_telnet_port: String(telnetPort),
    }),
    [connectionMode, serialPort, baudrate, networkHost, telnetPort],
  );
  const connectionFormRef = useRef(connectionForm);
  const deviceConnectionRef = useRef(deviceConnection);
  const connectionStatusRef = useRef(connectionStatus);
  connectionFormRef.current = connectionForm;
  deviceConnectionRef.current = deviceConnection;
  connectionStatusRef.current = connectionStatus;

  // Logs & Telemetry（正序追加：从上往下滚动，最新日志位于最底部；同步接收全局设备连接弹窗与启动握手日志）
  const [logs, setLogs] = useState(() => readBufferedDeviceLogs());
  useEffect(() => {
    const onDeviceLog = (e) => {
      const entry = e?.detail;
      if (!entry) return;
      setLogs((prev) => [...prev.slice(-99), entry]);
    };
    window.addEventListener(DEVICE_LOG_EVENT, onDeviceLog);
    return () => window.removeEventListener(DEVICE_LOG_EVENT, onDeviceLog);
  }, []);
  const addLog = useCallback((tag, message, level = "info") => {
    const time = new Date().toLocaleTimeString();
    setLogs((prev) => [...prev.slice(-99), { time, tag, message, level }]);
  }, []);

  // 1. 草稿、表单输入、材料推荐与校准联动
  const draft = useEngraveDraft({
    connectionTarget: connectionForm,
    connectionStatus,
    networkHost,
    setNetworkHost,
    externalMcpStatus,
    addLog,
  });
  const {
    activeTool,
    setActiveTool,
    textContent,
    setTextContent,
    textBorder,
    setTextBorder,
    fontSizeMm,
    setFontSizeMm,
    textStyleEffective,
    setTextStyle,
    textUsesFill,
    textIsCut,
    textOrigin,
    setTextOrigin,
    textOriginReadOnly,
    engraveRoute,
    setEngraveRoute,
    engraveRouteSaving,
    engraveRouteReadOnly,
    uploadedImagePath,
    setUploadedImagePath,
    uploadedImageName,
    setUploadedImageName,
    uploadedImageThumb,
    setUploadedImageThumb,
    imageWidthMm,
    setImageWidthMm,
    imageHeightMm,
    setImageHeightMm,
    imageEngravingMode,
    setImageEngravingMode,
    imageMode,
    setImageMode,
    imageExtras,
    setImageExtra,
    midtoneTouched,
    handleChangeMidtone,
    handleResetMidtone,
    imageFields,
    applyImageQualityPreset,
    uploadedGcodePath,
    setUploadedGcodePath,
    uploadedGcodeName,
    setUploadedGcodeName,
    imageUploadSeqRef,
    gcodeUploadSeqRef,
    ownerMountedRef,
    selectedMaterial,
    setSelectedMaterial,
    selectedThickness,
    setSelectedThickness,
    customParams,
    setCustomParams,
    customPower,
    setCustomPower,
    customFeed,
    setCustomFeed,
    customPasses,
    setCustomPasses,
    calibration,
    handleFillSettingsChange,
    assets,
    recallFromWorkflow,
  } = draft;

  const {
    fillSettings,
    materialLayer,
    materialApplied,
    saveLayerOptionsToMaterial,
    maxWidthMm,
    maxHeightMm,
    canEditProfiles,
    motionPayload,
    framingShape,
    handleFramingShapeChange,
  } = calibration;

  const {
    materials,
    availableThicknesses,
    surfaceOnlyMaterial,
    powerPercent,
    recommendedFeedRate,
    recommendedPasses,
    hasRecommendation,
    paramSource,
    recommendedMidtoneGamma,
    connectedMachine,
    bumpRecRefresh,
    loadMaterials,
    mcpStatus,
    previewUrl,
    gcodeText,
    gcodeLineCount,
    gcodeLoading,
    ensureGcodeText,
    timeEstimate,
    dimensions,
    fitNote,
    fillNote,
    routeNote,
  } = assets;

  // 切换连接方式、串口、波特率或网络控制器地址时作废进行中的握手探测（旧目标的结果不再回写）。
  const currentConnectionKey =
    connectionMode === "serial"
      ? `serial:${normalizeSerialPort(serialPort)}:${baudrate}`
      : `network:${formatNetworkTargetHost(networkHost)}:${telnetPort}`;
  const prevConnectionKeyRef = useRef(currentConnectionKey);
  const probeEpochRef = useRef(0);
  useEffect(() => {
    if (prevConnectionKeyRef.current !== currentConnectionKey) {
      prevConnectionKeyRef.current = currentConnectionKey;
      probeEpochRef.current += 1;
    }
  }, [currentConnectionKey]);

  const [linkActionBusy, setLinkActionBusy] = useState(false);

  // 开刻/续雕前的快速连通性核验（复用全局共享 probeControllerConnection，始终读取最新 connectionFormRef）
  const verifyConnectionBeforeSend = useCallback(async () => {
    const liveForm = connectionFormRef.current;
    const epoch = ++probeEpochRef.current;
    const outcome = await probeControllerConnection(postJson, liveForm);
    if (probeEpochRef.current !== epoch) return false;
    connectionStatusRef.current = outcome.status;
    setConnectionStatus(outcome.status);
    if (outcome.connected) {
      if (!outcome.deferredHandshake) {
        if (outcome.machineProfiles) {
          applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
        }
        const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, liveForm, undefined, outcome.handshakeMeta);
        if (!outcome.profileClearedByBackend && synced?.identity_changed_notice) {
          void clearTargetMachineProfile(liveForm);
        }
        syncHardwareMachineFeatures(outcome.status?.features ?? null, liveForm);
        writeMachineMotion(outcome.machineLimits, liveForm);
      }
      addLog("DEVICE", outcome.text, outcome.logLevel || "ok");
    }
    return outcome.connected;
  }, [addLog, setConnectionStatus]);

  // 2. 预览与派生预览采用
  const resetRunStateRef = useRef(null);
  const handleResetRunState = useCallback(() => {
    resetRunStateRef.current?.();
  }, []);

  const preview = useEngravePreview({
    draft,
    deviceConnection,
    onResetRunState: handleResetRunState,
    onLog: addLog,
  });
  const {
    workflow: currentWorkflow,
    setWorkflow: setCurrentWorkflow,
    workflowRef: currentWorkflowRef,
    previewStale,
    previewStaleRef,
    busy,
    busyRef,
    generatePreview,
    adoptDerivedWorkflow,
  } = preview;

  // 3. 实时倍率缓存与通道解析
  const liveOverride = useLiveOverride({
    activeJobs,
    currentWorkflow,
    connectionTarget: connectionForm,
    onLog: addLog,
  });

  // 4. 走边框
  const framing = useEngraveFraming({
    workflowRef: currentWorkflowRef,
    previewStaleRef,
    previewBusyRef: busyRef,
    currentWorkflowId: currentWorkflow?.workflow_id || "",
    currentSignature: draft.currentSignature,
    previewStale,
    dimensions,
    connectionFormRef,
    connectionStatusRef,
    framingShape,
    busy,
    confirmStyle: "legacy",
    onLog: addLog,
  });
  const { runFraming: handleFraming, framingBusy } = framing;

  // 5. 开刻发送、断点续雕、取消与轮询
  const send = useEngraveSend({
    workflowRef: currentWorkflowRef,
    setWorkflow: setCurrentWorkflow,
    previewStaleRef,
    previewBusyRef: busyRef,
    currentWorkflowId: currentWorkflow?.workflow_id || "",
    currentSignature: draft.currentSignature,
    previewStale,
    dimensions,
    timeEstimate,
    material: selectedMaterial,
    thickness: selectedThickness,
    surfaceOnlyMaterial,
    gcodeLineCount,
    connectionFormRef,
    deviceConnectionRef,
    connectionStatusRef,
    controllerOverride: liveOverride.controllerOverride,
    onControllerOverrideChange: liveOverride.setControllerOverride,
    activeJobs,
    dryRunStatus,
    verifyConnectionBeforeSend,
    confirmStyle: "legacy",
    onLog: addLog,
  });
  resetRunStateRef.current = send.resetRunState;
  const {
    overlayStatus,
    sendProgress,
    pollSafetyNotice,
    setPollSafetyNotice,
    startSend: handleConfirmSend,
    resumeSend: handleResumeSend,
    cancelJob: handleCancelJob,
  } = send;

  // 6. 导出 G-code
  const { exportGcode: handleExportGcode } = useGcodeExport({
    workflow: currentWorkflow,
    gcodeText,
    ensureGcodeText,
    onLog: addLog,
  });

  const handleGeneratePreview = useCallback(
    () => generatePreview({ framingBusy }),
    [generatePreview, framingBusy],
  );

  // r40：把当前填充 / 切割设置存进材料库条目
  const saveFillToMaterial = () =>
    saveLayerOptionsToMaterial({
      withFill: textUsesFill && !textIsCut,
      withCut: textIsCut,
      errorTitle: "设置不对",
      onMissing: () =>
        showAlert("还没读到当前材料与厚度的材料库条目，请先在材料实验室保存参数", {
          title: "无法保存",
          tone: "warning",
        }),
      onSaved: (msg) => {
        addLog("MATERIAL", msg, "ok");
        bumpRecRefresh();
      },
    });

  const handleQuickConnect = async () => {
    if (linkActionBusy || busy || framingBusy || !drawTargetReady(connectionForm)) return;
    setLinkActionBusy(true);
    addLog("DEVICE", `正在连接 ${drawTargetLabel(connectionForm)}…`, "info");
    try {
      const epoch = ++probeEpochRef.current;
      const outcome = await probeControllerConnection(postJson, connectionForm);
      if (probeEpochRef.current !== epoch) return;
      connectionStatusRef.current = outcome.status;
      setConnectionStatus(outcome.status);
      if (outcome.connected) {
        if (!outcome.deferredHandshake) {
          if (outcome.machineProfiles) {
            applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
          }
          const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, connectionForm, undefined, outcome.handshakeMeta);
          if (!outcome.profileClearedByBackend && synced?.identity_changed_notice) {
            void clearTargetMachineProfile(connectionForm);
          }
          syncHardwareMachineFeatures(outcome.status?.features ?? null, connectionForm);
          writeMachineMotion(outcome.machineLimits, connectionForm);
        }
        addLog("DEVICE", outcome.text, outcome.logLevel || "ok");
      } else {
        addLog("DEVICE", outcome.text, outcome.logLevel || "warn");
        void showAlert(outcome.text, { title: "连接设备未成功", tone: "warning" });
      }
    } finally {
      setLinkActionBusy(false);
    }
  };

  const handleQuickDisconnect = async () => {
    if (linkActionBusy || busy || framingBusy) return;
    setLinkActionBusy(true);
    try {
      const res = await disconnectControllerConnection(postJson);
      if (!res.ok) {
        addLog("DEVICE", res.message, res.busy ? "warn" : "error");
        void showAlert(res.message, { title: "无法断开连接", tone: "warning" });
        return;
      }
      connectionStatusRef.current = res.status;
      setConnectionStatus(res.status);
      addLog("DEVICE", res.text, "info");
    } finally {
      setLinkActionBusy(false);
    }
  };

  const [showMaterialModal, setShowMaterialModal] = useState(false);
  const [materialModalData, setMaterialModalData] = useState(null);
  const effectiveMcpStatus = externalMcpStatus || mcpStatus;

  const estopTarget = () => estopTargetArgs({
    connection_mode: connectionMode,
    port: serialPort,
    baudrate,
    network_host: networkHost,
    network_telnet_port: telnetPort,
  });
  const handleEStop = usePageEmergencyStop(
    () => withConnectedEstopTarget(
      visibleEstopContext(currentWorkflow?.workflow_id, estopTarget(), sendProgress?.target),
      connectionStatusRef.current,
    ),
    (outcome, run) => {
      const sent = outcome.kind === "sent";
      const message = sent
        ? `${outcome.message || "急停 0x18 已发送"}。停止请求已发送，但尚未确认设备已停止。请到设备旁确认，软件复位不能代替实体急停。`
        : `${outcome.message || "停止请求发送失败"}。请立即使用实体急停。`;
      setPollSafetyNotice(message);
      addLog("ESTOP", message, sent ? "warn" : "error");
      void showEstopResult(message, { run, title: sent ? "停止请求已发送" : "停止未确认", tone: sent ? "warning" : "error" });
    },
  );

  return (
    <div className="home-page ob-page">
      <WorkbenchCanvas>
        <WorkbenchLinkCard
          connectionForm={connectionForm}
          connectionStatus={connectionStatus}
          onOpenConnection={onOpenConnection}
          onConnect={handleQuickConnect}
          onDisconnect={handleQuickDisconnect}
          busy={linkActionBusy || busy || framingBusy}
          hasActiveJob={Array.isArray(activeJobs) && activeJobs.length > 0}
        />

        <WbCard id="source" className="hud-card ob-card" label="加工内容">
          <FoldHeader id="wb-source" title="加工内容" />
            <div className="wb-grid">
              {[
                { id: "text", label: "矢量文字", icon: Type },
                { id: "image", label: "图片处理", icon: ImageIcon },
                { id: "gcode", label: "已有G码", icon: FileCode },
                { id: "draw", label: "创作画板", icon: PenTool, jump: "/draw" },
              ].map((t) => {
                const Icon = t.icon;
                const active = !t.jump && activeTool === t.id;
                return (
                  <button
                    type="button"
                    key={t.id}
                    onClick={() => (t.jump ? onNavigate(t.jump) : setActiveTool(t.id))}
                    className={`hud-tool-card ${active ? "active" : ""}`}
                    aria-pressed={t.jump ? undefined : active}
                    title={t.jump ? "跳转到创作画板" : undefined}
                  >
                    <Icon size={18} className="tool-icon" aria-hidden="true" />
                    <span className="hud-tool-label">
                      {t.label}
                      {t.jump ? <ArrowUpRight size={12} className="hud-tool-jump-icon" aria-hidden="true" /> : null}
                    </span>
                  </button>
                );
              })}
            </div>

            <WorkbenchRecentTasks onRecall={recallFromWorkflow} disabled={busy} />

            {activeTool === "text" && (
              <WorkbenchTextTool
                textContent={textContent}
                setTextContent={setTextContent}
                textBorder={textBorder}
                setTextBorder={setTextBorder}
                fontSizeMm={fontSizeMm}
                setFontSizeMm={setFontSizeMm}
                textStyle={textStyleEffective}
                setTextStyle={setTextStyle}
                engraveRoute={engraveRoute}
                setEngraveRoute={setEngraveRoute}
                engraveRouteSaving={engraveRouteSaving}
                engraveRouteReadOnly={engraveRouteReadOnly}
                textOrigin={textOrigin}
                setTextOrigin={setTextOrigin}
                textOriginReadOnly={textOriginReadOnly}
                fillSettings={fillSettings}
                updateFillSettings={handleFillSettingsChange}
                textUsesFill={textUsesFill}
                textIsCut={textIsCut}
                surfaceOnly={surfaceOnlyMaterial}
                materialApplied={materialApplied}
                materialLayer={materialLayer}
                saveFillToMaterial={saveFillToMaterial}
              />
            )}

            {activeTool === "image" && (
              <WorkbenchImageTool
                addLog={addLog}
                onNavigate={onNavigate}
                uploadedImagePath={uploadedImagePath}
                setUploadedImagePath={setUploadedImagePath}
                uploadedImageName={uploadedImageName}
                setUploadedImageName={setUploadedImageName}
                uploadedImageThumb={uploadedImageThumb}
                setUploadedImageThumb={setUploadedImageThumb}
                imageEngravingMode={imageEngravingMode}
                setImageEngravingMode={setImageEngravingMode}
                imageMode={imageMode}
                setImageMode={setImageMode}
                imageExtras={imageExtras}
                setImageExtra={setImageExtra}
                midtoneTouched={midtoneTouched}
                machineMidtoneGamma={recommendedMidtoneGamma}
                onChangeMidtone={handleChangeMidtone}
                onResetMidtone={handleResetMidtone}
                imageFields={imageFields}
                applyImageQualityPreset={applyImageQualityPreset}
                imageWidthMm={imageWidthMm}
                setImageWidthMm={setImageWidthMm}
                imageHeightMm={imageHeightMm}
                setImageHeightMm={setImageHeightMm}
                fillSettings={fillSettings}
                updateFillSettings={handleFillSettingsChange}
                maxWidthMm={maxWidthMm}
                maxHeightMm={maxHeightMm}
                uploadSeqRef={imageUploadSeqRef}
                ownerMountedRef={ownerMountedRef}
              />
            )}

            {activeTool === "gcode" && (
              <WorkbenchGcodeTool
                addLog={addLog}
                uploadedGcodePath={uploadedGcodePath}
                setUploadedGcodePath={setUploadedGcodePath}
                uploadedGcodeName={uploadedGcodeName}
                setUploadedGcodeName={setUploadedGcodeName}
                uploadSeqRef={gcodeUploadSeqRef}
                ownerMountedRef={ownerMountedRef}
              />
            )}
        </WbCard>

        <WorkbenchMaterialCard
          activeTool={activeTool}
          textStyle={textStyleEffective}
          imageEngravingMode={imageEngravingMode}
          materials={materials}
          selectedMaterial={selectedMaterial}
          setSelectedMaterial={setSelectedMaterial}
          selectedThickness={selectedThickness}
          setSelectedThickness={setSelectedThickness}
          availableThicknesses={availableThicknesses}
          powerPercent={powerPercent}
          recommendedFeedRate={recommendedFeedRate}
          recommendedPasses={recommendedPasses}
          hasRecommendation={hasRecommendation}
          paramSource={paramSource}
          recommendedMidtoneGamma={recommendedMidtoneGamma}
          setMaterialModalData={setMaterialModalData}
          setShowMaterialModal={setShowMaterialModal}
          customParams={customParams}
          setCustomParams={setCustomParams}
          customPower={customPower}
          setCustomPower={setCustomPower}
          customFeed={customFeed}
          setCustomFeed={setCustomFeed}
          customPasses={customPasses}
          setCustomPasses={setCustomPasses}
        />

        <WorkbenchMonitorCard
          onNavigate={onNavigate}
          previewUrl={previewUrl}
          previewStale={previewStale}
          currentWorkflow={currentWorkflow}
          dimensions={dimensions}
          sendProgress={sendProgress}
          gcodeText={gcodeText}
          canExportGcode={Boolean(gcodeText || currentWorkflow?.artifacts?.gcode_file)}
          gcodeLoading={gcodeLoading}
          timeEstimate={timeEstimate}
          fitNote={fitNote}
          routeNote={routeNote}
          fillNote={fillNote}
          busy={busy}
          framingBusy={framingBusy}
          canGenerate={activeTool !== "text" || Boolean(textContent.trim())}
          overlayStatus={overlayStatus}
          framingShape={framingShape}
          setFramingShape={handleFramingShapeChange}
          framingShapeReadOnly={!canEditProfiles}
          connectionForm={connectionForm}
          connectionStatus={connectionStatus}
          dryRunEnabled={dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined}
          activeJobs={activeJobs}
          controllerOverride={liveOverride.controllerOverride}
          motionPayload={motionPayload}
          workArea={{ width_mm: maxWidthMm, height_mm: maxHeightMm }}
          addLog={addLog}
          adoptDerivedWorkflow={adoptDerivedWorkflow}
          handleGeneratePreview={handleGeneratePreview}
          handleConfirmSend={handleConfirmSend}
          handleResumeSend={handleResumeSend}
          handleFraming={handleFraming}
          handleExportGcode={handleExportGcode}
          handleCancelJob={handleCancelJob}
          handleEStop={handleEStop}
          pollSafetyNotice={pollSafetyNotice}
        />

        {activeTool !== "gcode" && (
          <WbCard id="feedback" className="hud-card ob-card" label="加工反馈">
            <FoldHeader
              id="wb-feedback"
              title="加工反馈"
              defaultOpen={Boolean(currentWorkflow?.workflow_id || currentWorkflow?.feedback_origin)}
              persist={false}
              autoExpandKey={
                currentWorkflow?.workflow_id
                  ? `${currentWorkflow.workflow_id}:${overlayStatus === "completed" ? "completed" : "ready"}`
                  : ""
              }
            />
            {!currentWorkflow?.workflow_id && (
              <p className="ob-sub wb-note">生成加工轨迹后，可在这里记录加工效果并获取调参建议。</p>
            )}
              <FeedbackPanel
                workflowId={currentWorkflow?.workflow_id}
                origin={currentWorkflow?.feedback_origin}
                showHeading={false}
                disabled={busy || framingBusy || previewStale || ["running", "sending", "preparing", "awaiting_completion"].includes(overlayStatus)}
                onAdopt={(workflow) => adoptDerivedWorkflow(workflow, "调参预览")}
              />
          </WbCard>
        )}

      </WorkbenchCanvas>

      <ConsoleDrawer
        logs={logs}
        onClear={() => setLogs([])}
        gcodeText={gcodeText}
        gcodeLineCount={gcodeLineCount}
        gcodeLoading={gcodeLoading}
        gcodeFileKey={
          currentWorkflow?.artifacts?.gcode_file
            ? `${currentWorkflow.workflow_id || ""}:${currentWorkflow.artifacts.gcode_file}`
            : ""
        }
        onRequestGcode={ensureGcodeText}
        currentLine={sendProgress?.sent || 0}
        totalLines={sendProgress?.total || 0}
        mcpStatus={effectiveMcpStatus}
        voiceStatus={voiceStatus}
        onOpenVoice={onOpenVoice}
      />

      <MaterialModal
        visible={showMaterialModal}
        initialData={materialModalData}
        connectedMachine={connectedMachine}
        onClose={() => setShowMaterialModal(false)}
        onSaved={loadMaterials}
        onDeleted={loadMaterials}
      />
    </div>
  );
}

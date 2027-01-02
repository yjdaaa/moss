import React, { useState, useCallback, useMemo, useRef, useEffect } from "react";
import { AlertTriangle, Maximize2, Minimize2 } from "lucide-react";
import { normalizeWorkflowStatus } from "../../state/statusNormalize.js";
import { workflowDetails } from "../../shared/job/approvalState.js";
import { useTwinToolpath } from "./useTwinToolpath.js";
import { prefersReducedMotion, useTwinPlayback } from "./useTwinPlayback.js";
import { saveTwinMaterialConfig, resolveMachineWorkspace, resolvePoseAtProgress, resolvePoseAtLine, resolveTwinHeadPose, resolveTwinLayerStatus, hasToolpathGeometry, canResetTwinToDemo, parseGrblStatusReport, resolveTwinHasZAxis, resolveTwinSafetySwitchStatus, describeMachinePeripherals } from "./twinState.js";
import { recordControllerOverride } from "../../shared/engrave/workbenchParams.js";
import { readUnifiedConnection, formatWorkspaceLimitsLabel, workspaceLimitsExceedsHardwareWarning } from "../../shared/device/deviceConnection.js";
import { postJson } from "../../api/client.js";
import { showAlert } from "../../ui/appDialog.js";
import { parseGcodeAsync } from "../../twin/gcodeWorkerClient.js";
import { readFoldOpen, writeFoldOpen } from "../../shared/lib/foldState.js";
import { TwinStage3D } from "./TwinStage3D.jsx";
import { Button, Empty, LinkButton, Sheet, Segmented, SplitPaneHeader, Switch, Row, useTheme } from "../../ui/index.js";
import { onEstopPressed } from "../../shared/job/estopBus.js";
import { formatTwinClock, resolveTwinLiveProgress } from "./twinSheetState.js";
import { useTwinMachine } from "./useTwinMachine.js";
import { TwinControls } from "./TwinControls.jsx";
import { TwinSources } from "./TwinSources.jsx";
import { TwinLimits } from "./TwinLimits.jsx";
import { TwinMonitor } from "./TwinMonitor.jsx";
import { TwinPlaybackDetails } from "./TwinPlaybackDetails.jsx";

const TWIN_STATUS_LABELS = {
  collecting: "准备中",
  preview_ready: "预览就绪",
  pending: "等待下发",
  preparing: "准备发送",
  sending: "下发中",
  running: "加工中",
  completed: "已完成",
  failed: "未完成",
  cancelled: "已取消",
  feedback_recorded: "已记录反馈",
};

function twinStatusLabel(status) {
  const normalized = normalizeWorkflowStatus(status);
  return TWIN_STATUS_LABELS[normalized] || String(status || "预览就绪");
}

export function formatTwinWorkflowLabel(wf, { includeStatus = false } = {}) {
  if (!wf || typeof wf !== "object") return "内置演示刀路 (60×60mm)";
  const details = workflowDetails(wf);
  const mat = wf.artifacts?.material || wf.material || wf.input?.material || wf.confirmation_snapshot?.material || "";
  const thick = wf.artifacts?.thickness_mm ?? wf.thickness_mm ?? wf.input?.thickness_mm ?? wf.confirmation_snapshot?.thickness_mm ?? "";
  const matText = mat ? `${mat}${thick !== "" && thick != null ? ` ${thick}mm` : ""}` : "";
  const contentText = details.content || (wf.source_type === "gcode" ? "导入刀路" : "");
  const parts = [contentText, matText || (!contentText ? "激光任务" : "")].filter(Boolean);
  if (includeStatus) {
    parts.push(twinStatusLabel(wf.status));
  }
  return parts.join(" · ") || "激光任务";
}

const EMPTY_TOOLPATH = Object.freeze({
  totalLines: 0,
  segments: [],
  bounds: Object.freeze({ minX: 0, maxX: 0, minY: 0, maxY: 0, minZ: 0, maxZ: 0, widthMm: 0, heightMm: 0 }),
  totalLengthMm: 0,
  rapidLengthMm: 0,
  cutLengthMm: 0,
  estimatedSeconds: 0,
  cutSeconds: 0,
  rapidSeconds: 0,
});

// 面向大鱼 DIY 翼宿 V1.0 (100×100mm 行程) 的内置演示刀路（60×60mm 标准铭牌 + 内框几何，起点对齐 (0,0)）
const DEMO_GCODE = [
  "; MOSS Yisu V1.0 (100x100mm) Demo Toolpath (60x60mm)",
  "G21 G90",
  "M5 S0",
  "G0 X0 Y0",
  "M3 S850",
  "G1 X60 Y0 F1500",
  "G1 X60 Y60 S850",
  "G1 X0 Y60 S850",
  "G1 X0 Y0 S850",
  "M5",
  "G0 X10 Y10",
  "M3 S650",
  "G1 X50 Y10 F1800",
  "G1 X50 Y50 S650",
  "G1 X10 Y50 S650",
  "G1 X10 Y10 S650",
  "M5",
  "G0 X20 Y18",
  "M3 S950",
  "G1 X30 Y44 F1200",
  "G1 X40 Y18 S950",
  "G1 X20 Y18 S950",
  "M5 S0",
  "G0 X0 Y0",
].join("\n");

export default function DeviceTwin({
  source,
  onClose,
  connectionStatus,
  setConnectionStatus,
  onOpenConnection,
  embedded = false,
  fullWidth = false,
  onToggleFullWidth = null,
}) {
  // 驱动模式：sim (离线刀路推演) | job (加工下发同步) | telemetry (实机坐标映射)
  const [driveMode, setDriveMode] = useState("sim");

  // 工作流与刀路数据（由 useTwinToolpath 统一管理二进制优先、文本回退、序号守卫与原子提交）
  const [recentWorkflows, setRecentWorkflows] = useState([]);
  const [selectedWorkflowId, setSelectedWorkflowId] = useState("");
  const [gcodeSourceLabel, setGcodeSourceLabel] = useState("内置演示刀路 (60×60mm)");
  const {
    workflow: activeWorkflow,
    toolpath: rawToolpath,
    loading: loadingWorkflow,
    error: loadError,
    loadWorkflow: loadToolpathWorkflow,
    setManualSource,
    invalidatePendingLoads,
  } = useTwinToolpath(null, {
    initialSource: {
      workflow: null,
      gcodeText: DEMO_GCODE,
      prebuiltToolpath: null,
    },
    // 设备入口手动选择任务。自动加载会把没有最近任务时的演示刀路清空。
    enabled: false,
  });
  const toolpath = rawToolpath || EMPTY_TOOLPATH;

  // 仿真播放器状态（由 useTwinPlayback 封装 60fps Ref 驱动与 5Hz UI 同步）
  const {
    playing: simPlaying,
    setPlaying: setSimPlaying,
    loop: simLoop,
    toggleLoop: handleToggleSimLoop,
    progress: simProgress,
    setProgressImmediate: setSimProgressImmediate,
    pause: pauseSim,
    toggle: toggleSimPlay,
    seek: seekSim,
    step: stepSim,
    playback: stagePlayback,
  } = useTwinPlayback({
    toolpath,
    enabled: driveMode === "sim",
    initialPlaying: true,
    initialProgress: 0,
    loop: false,
    respectReducedMotion: true,
  });
  const [showRapid, setShowRapid] = useState(true);
  const [followHead, setFollowHead] = useState(false);
  const {
    machineLimits,
    jobSendResult,
    effectiveTelemetry,
    isJobRunning,
    jobStatus,
    setJobStatus,
    setJobSendResult,
    setTelemetry,
    setLastTelemetryAt,
    machineFeatures,
    channelSync,
    sampleControllerStatus,
    connectionView,
    lastTelemetryAt,
    pollingTelemetry,
    setPollingTelemetry,
    updateManualWorkspaceLimits,
    canEditProfiles,
    handleRestoreHardwareLimits,
    handleSyncMachineCapabilities,
    probingDevice,
    travelDraft,
    handleManualTravelInput,
    flushPendingTravelSave,
    travelInputError,
    setTravelDraft,
  } = useTwinMachine({ connectionStatus, selectedWorkflowId, driveMode, setConnectionStatus });

  // 材料外框尺寸与台面摆放起点 (offsetX, offsetY)；材料内偏移恒为 0，与真实刀路一致（N6）
  const [materialConfig, setMaterialConfig] = useState(() => ({ autoSize: true, offsetX: 0, offsetY: 0 }));
  const [widthDraft, setWidthDraft] = useState(null);
  const [heightDraft, setHeightDraft] = useState(null);
  const updateMaterialConfig = useCallback((patch) => {
    setMaterialConfig((prev) => saveTwinMaterialConfig(prev, patch));
  }, []);
  // 计算三维机台工作区包络、板材外框尺寸与工作原点偏置
  const workspace = useMemo(
    () => resolveMachineWorkspace(machineLimits, toolpath.bounds, activeWorkflow?.artifacts, materialConfig),
    [machineLimits, toolpath.bounds, activeWorkflow, materialConfig],
  );
  // 离线仿真位姿
  const simPose = useMemo(
    () => resolvePoseAtProgress(toolpath, simProgress),
    [toolpath, simProgress],
  );

  // 任务下发同步位姿
  const jobPose = useMemo(() => {
    const sentLines = jobSendResult?.lines_sent ?? 0;
    return resolvePoseAtLine(toolpath, sentLines);
  }, [toolpath, jobSendResult]);

  // 融合最终三维激光头位姿
  const activePose = useMemo(
    () =>
      resolveTwinHeadPose({
        driveMode,
        simPose,
        jobPose,
        telemetry: effectiveTelemetry,
        jobRunning: isJobRunning,
      }),
    [driveMode, simPose, jobPose, effectiveTelemetry, isJobRunning],
  );

  // 当前所处图层、刻法与气泵状态（多图层任务在离线仿真与实时下发同步中均实时显示）
  const activeLayerStatus = useMemo(
    () =>
      resolveTwinLayerStatus({
        toolpath,
        pose: activePose,
        driveMode,
        jobSendResult,
        workflow: activeWorkflow,
      }),
    [toolpath, activePose, driveMode, jobSendResult, activeWorkflow],
  );

  // 刀路与材料包络越界检查（包含板材台面起点 offsetX/Y 与缩放比例）
  const boundsWarning = useMemo(() => {
    if (!hasToolpathGeometry(toolpath)) return "";
    const { minX, maxX, minY, maxY } = toolpath.bounds;
    const sx = workspace.toolpathScaleX ?? 1;
    const sy = workspace.toolpathScaleY ?? 1;
    const effMinX = minX * sx;
    const effMaxX = maxX * sx;
    const effMinY = minY * sy;
    const effMaxY = maxY * sy;
    const ox = workspace.offsetX || 0;
    const oy = workspace.offsetY || 0;
    const tx = workspace.toolpathOffsetX ?? ox;
    const ty = workspace.toolpathOffsetY ?? oy;
    if (effMinX + tx < 0 || effMinY + ty < 0) {
      return `刀路含负向坐标 (${(effMinX + tx).toFixed(1)}, ${(effMinY + ty).toFixed(1)} mm)，请调整起点坐标`;
    }
    if (effMaxX + tx > workspace.xTravelMm || effMaxY + ty > workspace.yTravelMm) {
      return `当前坐标 (${tx}, ${ty} mm) 下刀路外沿 (${(effMaxX + tx).toFixed(1)}×${(effMaxY + ty).toFixed(1)} mm) 超出机台行程 (${workspace.xTravelMm}×${workspace.yTravelMm} mm)`;
    }
    if (
      workspace.material.widthMm + ox > workspace.xTravelMm ||
      workspace.material.heightMm + oy > workspace.yTravelMm
    ) {
      return `材料外框 (${(workspace.material.widthMm + ox).toFixed(1)}×${(workspace.material.heightMm + oy).toFixed(1)} mm) 超出机台有效行程 (${workspace.xTravelMm}×${workspace.yTravelMm} mm)`;
    }
    return "";
  }, [toolpath, workspace]);

  const localImportSeqRef = useRef(0);
  const lastAttemptedWorkflowRef = useRef(null);
  const resetToDemoToolpath = useCallback(() => {
    if (!canResetTwinToDemo({ jobStatus, jobSendResult })) return false;
    localImportSeqRef.current += 1;
    setSelectedWorkflowId("");
    setJobStatus("preview_ready");
    setJobSendResult(null);
    setManualSource({ workflow: null, gcodeText: DEMO_GCODE, prebuiltToolpath: null });
    setGcodeSourceLabel("内置演示刀路 (60×60mm)");
    setSimProgressImmediate(0);
    setSimPlaying(!prefersReducedMotion());
    setDriveMode("sim");
    return true;
  }, [jobStatus, jobSendResult, setJobStatus, setJobSendResult, setManualSource, setSimProgressImmediate, setSimPlaying]);

  // 加载指定 workflow 的刀路（委托给 useTwinToolpath，提交时同步选中任务与状态快照）
  const loadWorkflowToolpath = useCallback(async (wf) => {
    if (!wf) return false;
    lastAttemptedWorkflowRef.current = wf;
    localImportSeqRef.current += 1;
    return loadToolpathWorkflow(wf, {
      onCommitted: (committedWf) => {
        setSelectedWorkflowId(committedWf.workflow_id || "");
        setJobStatus(committedWf.status || "preview_ready");
        setMaterialConfig((prev) => ({
          ...prev,
          thicknessMm: Number(committedWf.artifacts?.thickness_mm || committedWf.thickness_mm) || prev.thicknessMm || 3,
        }));
        if (committedWf.send_result) {
          setJobSendResult(committedWf.send_result);
          if (committedWf.send_result.last_status_report) {
            const parsed = parseGrblStatusReport(committedWf.send_result.last_status_report);
            recordControllerOverride(committedWf.send_result.target || readUnifiedConnection(), parsed);
            if (parsed.online) {
              setTelemetry(parsed);
              setLastTelemetryAt(new Date().toLocaleTimeString());
            }
          }
        } else {
          setJobSendResult(null);
        }
        setGcodeSourceLabel(formatTwinWorkflowLabel(committedWf));
        setSimProgressImmediate(0);
        setSimPlaying(!prefersReducedMotion());
      },
    });
  }, [loadToolpathWorkflow, setLastTelemetryAt, setTelemetry, setJobStatus, setJobSendResult, setSimProgressImmediate, setSimPlaying]);

  // 拉取最近的工作流列表
  const fetchRecentWorkflows = useCallback(async () => {
    const selection = localImportSeqRef.current;
    try {
      const res = await postJson("/api/workflow", { action: "recent" });
      if (res.ok && res.data?.success) {
        const raw = res.data.result;
        const list = Array.isArray(raw?.workflows)
          ? raw.workflows
          : Array.isArray(raw)
          ? raw
          : raw?.workflow_id
          ? [raw]
          : [];
        setRecentWorkflows(list);
        if (selection === 0 && selection === localImportSeqRef.current && list.length > 0 && !selectedWorkflowId && !source) {
          const firstWithGcode = list.find((item) => item.artifacts?.gcode_file || item.gcode_file) || list[0];
          const committed = await loadWorkflowToolpath(firstWithGcode);
          if (committed && (firstWithGcode.status === "sending" || firstWithGcode.send_result?.running)) {
            setDriveMode("job");
          }
        }
      }
    } catch (_e) {
      // 静默回退内置演示刀路
    }
  }, [selectedWorkflowId, loadWorkflowToolpath, source]);

  // 只在打开页面时拉一次最近任务（之后由用户操作刷新）；经 ref 调用最新的函数
  const fetchRecentRef = useRef(fetchRecentWorkflows);
  useEffect(() => {
    fetchRecentRef.current = fetchRecentWorkflows;
  });
  useEffect(() => {
    if (source) {
      void loadWorkflowToolpath(source).then((committed) => {
        if (committed && (source.status === "sending" || source.status === "running" || source.send_result?.running)) setDriveMode("job");
      });
    }
    void fetchRecentRef.current();
  }, [source, loadWorkflowToolpath]);

  // 导入本地 G-code 文件用于三维仿真推演（大文件自动交由 Web Worker 后台解析，主线程零卡顿）
  const handleLocalGcodeImport = (e) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const reader = new FileReader();
    reader.onload = async () => {
      const content = String(reader.result || "");
      if (!content.trim()) {
        void showAlert(`文件「${file.name}」内容为空，无法用于三维刀路推演。`, {
          title: "刀路文件为空",
          tone: "warning",
        });
        return;
      }
      // 作废仍在途的任务刀路请求，避免其晚到后覆盖本地文件
      const localSeq = ++localImportSeqRef.current;
      invalidatePendingLoads();
      const parsed = await parseGcodeAsync(content, { powerScale: 1000 });
      if (localSeq !== localImportSeqRef.current) return;
      setSelectedWorkflowId("");
      setJobStatus("preview_ready");
      setJobSendResult(null);
      setManualSource({ workflow: null, gcodeText: content, prebuiltToolpath: parsed });
      setGcodeSourceLabel(`本地文件 · ${file.name}`);
      updateMaterialConfig({ autoSize: true });
      setSimProgressImmediate(0);
      setSimPlaying(!prefersReducedMotion());
      setDriveMode("sim");
    };
    reader.onerror = () => {
      void showAlert("读取本地 G-code 文件失败", { title: "导入失败", tone: "error" });
    };
    reader.readAsText(file);
    e.target.value = "";
  };

  // 单步前/后移动一段或一行（由 useTwinPlayback 统一计算目标进度，兼容光栅、紧缩矢量与小文件）
  const stepByLine = (delta) => {
    setDriveMode("sim");
    stepSim(delta);
  };

  const hasZAxis = resolveTwinHasZAxis({ workspace, machineLimits, machineFeatures, telemetry: effectiveTelemetry });
  const safetySwitchStatus = resolveTwinSafetySwitchStatus({ telemetry: effectiveTelemetry, machineFeatures });
  const peripherals = channelSync.showPeripherals ? describeMachinePeripherals(machineFeatures) : null;
  const limitsSourceLabel = formatWorkspaceLimitsLabel(machineLimits);
  const limitsExceedWarning = workspaceLimitsExceedsHardwareWarning(machineLimits);
  const hasBufferTelemetry =
    effectiveTelemetry.bf?.plannerFree != null || effectiveTelemetry.bf?.rxBufferFree != null;


  const [view, setView] = useState("machine");
  const [inspect, setInspect] = useState(false);
  const [more, setMore] = useState(() => readFoldOpen("twin-timeline", false));
  const { theme } = useTheme();
  useEffect(() => onEstopPressed(pauseSim), [pauseSim]);
  const toggleDetails = () => {
    writeFoldOpen("twin-timeline", !more);
    setMore(!more);
  };
  const handleRetryLoad = useCallback(() => {
    const target = lastAttemptedWorkflowRef.current || source;
    if (target) {
      void loadWorkflowToolpath(target);
      return;
    }
    void fetchRecentWorkflows();
  }, [source, loadWorkflowToolpath, fetchRecentWorkflows]);

  const live = driveMode !== "sim";
  const progress = driveMode === "job"
    ? resolveTwinLiveProgress({ toolpath, sendResult: jobSendResult, telemetry: effectiveTelemetry })
    : { known: effectiveTelemetry.online, label: effectiveTelemetry.online ? activePose.sourceLabel : "未读到坐标" };
  const stageError = Boolean(loadError);
  const content = (
    <>
      <div className={inspect ? "m-twin-inspect" : "m-twin-stage"} data-testid="twin-stage-box">
        {stageError ? (
          <div className="m-twin-state" data-testid="twin-state-error">
            <Empty
              icon={<AlertTriangle aria-hidden="true" />}
              title="暂时读不到雕刻路线"
              detail={loadError}
              actions={
                <Button size="sm" variant="sec" onClick={handleRetryLoad} data-testid="twin-retry-btn">
                  重试
                </Button>
              }
            />
          </div>
        ) : (
          <TwinStage3D
            key={inspect ? "inspect" : "simple"}
            minimal={!inspect}
            view={view}
            theme={theme}
            workspace={workspace}
            toolpath={toolpath}
            pose={activePose}
            playback={stagePlayback}
            showZAxis={hasZAxis}
            showRapid={showRapid}
            followHead={followHead}
            onToggleRapid={() => setShowRapid((v) => !v)}
            onToggleFollow={() => setFollowHead((v) => !v)}
          />
        )}
      </div>
      <TwinControls
        view={view}
        setView={setView}
        hideViewToggle={inspect}
        stageDisabled={stageError}
        liveActive={live}
        liveProgress={progress}
        playbackPlaying={simPlaying}
        canControlPlayback={!stageError && !live && hasToolpathGeometry(toolpath)}
        togglePlayback={toggleSimPlay}
        progressValue={Math.round(simProgress * 1000)}
        seekPlayback={seekSim}
        elapsedText={formatTwinClock(activePose.elapsedSeconds)}
        totalText={formatTwinClock(toolpath.estimatedSeconds)}
      />
      {!stageError ? (
        <div className="m-twin-caption" role="status">
          {loadingWorkflow ? "正在读取雕刻路线…" : gcodeSourceLabel}
          {!more && activeLayerStatus ? <span> · {activeLayerStatus.progressText}</span> : null}
        </div>
      ) : null}
      {!stageError && !more && boundsWarning && <p role="alert" className="m-twin-warning">{boundsWarning}</p>}
      <div hidden={!more} className="m-twin-tools" data-testid="twin-tools">
        <Segmented label="信号来源" value={driveMode}
          options={[{ value: "sim", label: "推演" }, { value: "job", label: "跟随任务" }, { value: "telemetry", label: "实机坐标" }]}
          onChange={(mode) => {
            if (mode !== "sim") pauseSim();
            setDriveMode(mode);
            if (mode === "telemetry") void sampleControllerStatus(false);
          }} />
        {driveMode === "job" && <p id="twin-pose-source" className="m-twin-pose-source">{activePose.sourceLabel}</p>}
        <div className="m-card">
          <Row title="更多视角和读数" subtitle="护罩、跟随、空移、提亮与视口高度"
            trailing={<Switch label="更多视角和读数" checked={inspect} onChange={setInspect} />} />
        </div>
        <TwinPlaybackDetails
          setSimPlaying={setSimPlaying}
          setSimProgressImmediate={setSimProgressImmediate}
          stepByLine={stepByLine}
          simLoop={simLoop}
          handleToggleSimLoop={handleToggleSimLoop}
          activePose={activePose}
          toolpath={toolpath}
          activeLayerStatus={activeLayerStatus}
        />
        <TwinSources
          selectedWorkflowId={selectedWorkflowId}
          gcodeSourceLabel={gcodeSourceLabel}
          resetToDemoToolpath={resetToDemoToolpath}
          recentWorkflows={recentWorkflows}
          loadWorkflowToolpath={loadWorkflowToolpath}
          isJobRunning={isJobRunning}
          formatTwinWorkflowLabel={formatTwinWorkflowLabel}
          fetchRecentWorkflows={fetchRecentWorkflows}
          loadingWorkflow={loadingWorkflow}
          handleLocalGcodeImport={handleLocalGcodeImport}
          toolpath={toolpath}
          workspace={workspace}
          updateMaterialConfig={updateMaterialConfig}
          widthDraft={widthDraft}
          setWidthDraft={setWidthDraft}
          heightDraft={heightDraft}
          setHeightDraft={setHeightDraft}
          driveMode={driveMode}
          twinStatusLabel={twinStatusLabel}
          jobStatus={jobStatus}
          jobSendResult={jobSendResult}
        />
        <TwinMonitor
          connectionView={connectionView}
          onOpenConnection={onOpenConnection}
          effectiveTelemetry={effectiveTelemetry}
          channelSync={channelSync}
          lastTelemetryAt={lastTelemetryAt}
          sampleControllerStatus={sampleControllerStatus}
          pollingTelemetry={pollingTelemetry}
          setPollingTelemetry={setPollingTelemetry}
          hasZAxis={hasZAxis}
          hasBufferTelemetry={hasBufferTelemetry}
          safetySwitchStatus={safetySwitchStatus}
          peripherals={peripherals}
        />
        <TwinLimits
          workspace={workspace}
          updateManualWorkspaceLimits={updateManualWorkspaceLimits}
          canEditProfiles={canEditProfiles}
          machineLimits={machineLimits}
          handleRestoreHardwareLimits={handleRestoreHardwareLimits}
          handleSyncMachineCapabilities={handleSyncMachineCapabilities}
          probingDevice={probingDevice}
          travelDraft={travelDraft}
          handleManualTravelInput={handleManualTravelInput}
          flushPendingTravelSave={flushPendingTravelSave}
          travelInputError={travelInputError}
          setTravelDraft={setTravelDraft}
          limitsSourceLabel={limitsSourceLabel}
          limitsExceedWarning={limitsExceedWarning}
          boundsWarning={boundsWarning}
          toolpath={toolpath}
        />
      </div>
    </>
  );

  if (embedded) {
    return (
      <div
        className={`m-twin-embedded m-twin-device${fullWidth ? " is-full" : ""}`}
        data-testid="twin-sheet"
        data-twin-live={driveMode === "job" ? "true" : "false"}
      >
        <SplitPaneHeader
          title="立体看看"
          subtitle={loadingWorkflow ? "正在读取雕刻路线…" : stageError ? "暂时读不到雕刻路线" : null}
          actions={
            <>
              <Button size="sm" variant="sec" aria-expanded={more} onClick={toggleDetails}>
                {more ? "收起" : "更多"}
              </Button>
              {onToggleFullWidth ? (
                <Button
                  size="sm"
                  variant="sec"
                  icon={fullWidth ? <Minimize2 aria-hidden="true" /> : <Maximize2 aria-hidden="true" />}
                  onClick={onToggleFullWidth}
                >
                  {fullWidth ? "显示设备栏" : "打开完整画面"}
                </Button>
              ) : null}
            </>
          }
        />
        {content}
      </div>
    );
  }

  return (
    <Sheet open title="立体看看" onClose={onClose} closeLabel="完成"
      headerRight={<LinkButton aria-expanded={more} onClick={toggleDetails}>{more ? "收起" : "更多"}</LinkButton>}
      className="m-twin-sheet" bodyClassName="m-twin-device" data-testid="twin-sheet"
      data-twin-live={driveMode === "job" ? "true" : "false"}>
      {content}
    </Sheet>
  );
}

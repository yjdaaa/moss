import React, { useEffect, useRef, useState } from "react";
import { Link2 } from "lucide-react";
import { emitDeviceLog } from "../deviceConnection.js";
import {
  backendTargetMatchesLocal,
  connectionTargetKey,
  isHostSerialAvailable,
} from "../deviceConnection.js";
import { linkCheckTarget, linkMachineName } from "../linkCheck.js";
import { useDeviceConnection } from "../useDeviceConnection.js";
import { voiceApi } from "../voiceApi.js";
import { requestVoiceGoto } from "../voiceFocus.js";
import { aiBenchSummaryView } from "../voiceState.js";
import {
  VOICE_GOTO_EVENT,
  VoiceDirtyProvider,
  VoiceGroup,
  setVoiceGroupOpen,
  useVoiceSurfaceVisible,
} from "../components/VoiceLayout.jsx";
import { AiBenchAssistantCard, useBuiltinStatus } from "../components/VoiceBuiltinCard.jsx";
import { MachineCheckupCard } from "../components/ai/MachineCheckupCard.jsx";
import { TestCardCard } from "../components/ai/TestCardCard.jsx";
import { CardReadCard } from "../components/ai/CardReadCard.jsx";
import { HardwareAcceptanceCard } from "../components/ai/HardwareAcceptanceCard.jsx";
import { AiTaskRecordsCard } from "../components/ai/AiTaskRecordsCard.jsx";

const NOOP_DIRTY_REPORT = () => {};

/** 桌面端（内置或官方小智模式）挂载并轮询宿主调试与内置语音状态，随页面与分组可见性启停。 */
function BuiltinAiTestingPanel({
  mode = "builtin",
  onStatusChange,
  connectionStatus,
  dryRunStatus,
  onDryRunChange,
  onOpenConnection,
}) {
  const surfaceVisible = useVoiceSurfaceVisible();
  const builtin = useBuiltinStatus({ pollEnabled: surfaceVisible });
  const hasBenchWindow = Boolean(
    mode === "builtin"
    && Array.isArray(builtin.status?.sessions)
    && builtin.status.sessions.some((s) => s?.bench_window?.active === true),
  );

  useEffect(() => {
    if (hasBenchWindow) {
      setVoiceGroupOpen("ai-testing", true, { persist: false });
    }
  }, [hasBenchWindow]);

  useEffect(() => {
    onStatusChange(builtin.status);
  }, [onStatusChange, builtin.status]);

  return (
    <AiBenchAssistantCard
      embedded
      mode={mode}
      builtin={builtin}
      active={surfaceVisible}
      connectionStatus={connectionStatus}
      dryRunStatus={dryRunStatus}
      onDryRunChange={onDryRunChange}
      onOpenConnection={onOpenConnection}
    />
  );
}

/** 「AI 测试与验收」分组：联调内容直接平铺在组内，状态摘要与警告色显示在组头。 */
function AiTestingGroup({
  voiceEnabled,
  isDesktopBuiltin,
  connectionStatus,
  dryRunStatus,
  onDryRunChange,
  onOpenConnection,
}) {
  const [builtinStatus, setBuiltinStatus] = useState(null);
  const { summary, tone } = aiBenchSummaryView({
    mode: isDesktopBuiltin ? "builtin" : "official",
    status: builtinStatus,
    connectionStatus,
    dryRunStatus,
  });

  return (
    <VoiceGroup id="ai-testing" title="AI 测试与验收" summary={summary} tone={tone} defaultOpen>
      {voiceEnabled ? (
        <BuiltinAiTestingPanel
          mode={isDesktopBuiltin ? "builtin" : "official"}
          onStatusChange={setBuiltinStatus}
          connectionStatus={connectionStatus}
          dryRunStatus={dryRunStatus}
          onDryRunChange={onDryRunChange}
          onOpenConnection={onOpenConnection}
        />
      ) : (
        <AiBenchAssistantCard
          embedded
          mode="official"
          connectionStatus={connectionStatus}
          dryRunStatus={dryRunStatus}
          onDryRunChange={onDryRunChange}
          onOpenConnection={onOpenConnection}
        />
      )}
      <HardwareAcceptanceCard />
    </VoiceGroup>
  );
}

/**
 * AI 中心（/ai）：所有环境都显示，集中放 AI 调机、测试验收与任务记录（激光与语音都在这里，r109）。
 * - 「AI 调机」：机器体检 · 通信速度、综合测试卡、拍照读卡；
 * - 「AI 测试与验收」：原语音中心「AI 联调与测试」（桌面内置语音显示语音与激光两块；非桌面或官方链路仅显示激光雕刻机测试）+「待实机验收」清单与提示语复制；
 * - 「AI 任务记录」：按 AI 来源查看最近生成的任务与桌面审批记录（只读，审批与开刻仍在操作发生处）。
 */
export function AiCenterPage({
  onNavigate = null,
  voiceEnabled = false,
  voiceMode = null,
  connectionStatus = null,
  hasActiveJob = false,
  dryRunStatus = null,
  onDryRunChange = null,
  onOpenConnection = null,
  onLog = emitDeviceLog,
}) {
  const [resolvedVoiceMode, setResolvedVoiceMode] = useState(() => (voiceEnabled ? voiceMode : null));
  const forwardingGotoRef = useRef(false);

  useEffect(() => {
    if (!voiceEnabled) {
      setResolvedVoiceMode(null);
      return;
    }
    if (voiceMode) setResolvedVoiceMode(voiceMode);
  }, [voiceEnabled, voiceMode]);

  useEffect(() => {
    if (!voiceEnabled) return undefined;
    let alive = true;
    voiceApi
      .status()
      .then((res) => {
        if (alive && res?.mode) setResolvedVoiceMode(res.mode);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [voiceEnabled]);

  useEffect(() => {
    if (dryRunStatus?.enabled) {
      setVoiceGroupOpen("ai-testing", true, { persist: false });
    }
  }, [dryRunStatus?.enabled]);

  // 卡片里的“去连接 / 去标记”按钮仍调用 gotoVoiceGroup，在这里转发到语音中心对应位置
  useEffect(() => {
    if (!voiceEnabled || typeof onNavigate !== "function") return undefined;
    const onVoiceGoto = (event) => {
      if (forwardingGotoRef.current) return;
      const detail = event?.detail;
      if (!detail || typeof detail.tab !== "string") return;
      forwardingGotoRef.current = true;
      try {
        requestVoiceGoto({
          tab: detail.tab,
          group: detail.group || "",
          target: detail.target || "",
        });
        onNavigate("/voice");
      } finally {
        forwardingGotoRef.current = false;
      }
    };
    window.addEventListener(VOICE_GOTO_EVENT, onVoiceGoto);
    return () => window.removeEventListener(VOICE_GOTO_EVENT, onVoiceGoto);
  }, [voiceEnabled, onNavigate]);

  const {
    connectionMode,
    serialPort,
    baudrate,
    networkHost,
    telnetPort,
  } = useDeviceConnection({ numeric: true });
  const serialAvailable = isHostSerialAvailable();
  const effectiveMode = serialAvailable ? connectionMode : "network";
  const targetForm = {
    connection_mode: effectiveMode,
    port: serialPort,
    baudrate,
    network_host: networkHost,
    network_telnet_port: Number(telnetPort) || 23,
  };
  const currentTargetKey = connectionTargetKey(targetForm);
  const linkTarget = linkCheckTarget(targetForm);
  const isCurrentTargetConnected = Boolean(
    connectionStatus?.connected
    && Boolean(linkTarget)
    && (
      !connectionStatus.targetKey
      || (Boolean(currentTargetKey) && backendTargetMatchesLocal(connectionStatus.targetKey, currentTargetKey))
    ),
  );
  const machineLabel = isCurrentTargetConnected
    ? linkMachineName(null, linkTarget, connectionStatus?.machine)
    : "";

  const isDesktopBuiltin = Boolean(voiceEnabled && resolvedVoiceMode === "builtin");

  return (
    <VoiceDirtyProvider report={NOOP_DIRTY_REPORT}>
      <div className="ob-page ai-center-page" id="ai-center-page">
        <section className="ob-card ai-center-shell">
          <div className="voice-stack">
            <VoiceGroup
              id="ai-tuning"
              title="AI 调机"
              summary="机器体检 · 综合测试卡 · 拍照读卡"
              defaultOpen
            >
              <div className="ai-tuning-conn-bar" id="ai-tuning-connection-bar">
                <div className="ai-tuning-conn-info">
                  <span className="ai-tuning-conn-label">当前雕刻机</span>
                  <span
                    id="ai-tuning-machine"
                    className={`ob-pill ${isCurrentTargetConnected ? "ob-pill--ok" : "ob-pill--off"}${isCurrentTargetConnected && machineLabel === linkTarget ? " mono" : ""}`}
                    title={isCurrentTargetConnected && machineLabel !== linkTarget ? linkTarget : undefined}
                  >
                    {isCurrentTargetConnected ? machineLabel : "未连接"}
                  </span>
                </div>
                {!isCurrentTargetConnected ? (
                  <button
                    type="button"
                    id="ai-tuning-connect"
                    className="btn btn-ghost"
                    onClick={() => onOpenConnection?.()}
                  >
                    <Link2 size={13} className="wb-icon" aria-hidden="true" />
                    <span>连接设备</span>
                  </button>
                ) : null}
              </div>
              <MachineCheckupCard
                connectionStatus={connectionStatus}
                hasActiveJob={hasActiveJob}
                onLog={onLog}
              />
              <TestCardCard
                connectionStatus={connectionStatus}
                onNavigate={onNavigate}
              />
              <CardReadCard
                connectionStatus={connectionStatus}
                onOpenConnection={onOpenConnection}
                onLog={onLog}
              />
            </VoiceGroup>
            <AiTestingGroup
              voiceEnabled={voiceEnabled}
              isDesktopBuiltin={isDesktopBuiltin}
              connectionStatus={connectionStatus}
              dryRunStatus={dryRunStatus}
              onDryRunChange={onDryRunChange}
              onOpenConnection={onOpenConnection}
            />
            <VoiceGroup
              id="ai-records"
              title="AI 任务记录"
              summary="按 AI 来源查看最近生成的任务与审批记录（只读）"
              defaultOpen={false}
            >
              <AiTaskRecordsCard />
            </VoiceGroup>
          </div>
        </section>
      </div>
    </VoiceDirtyProvider>
  );
}

export default AiCenterPage;

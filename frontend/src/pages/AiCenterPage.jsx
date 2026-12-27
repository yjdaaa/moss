import React, { useEffect, useState } from "react";
import { Activity, ClipboardCheck, History, ScanLine, SquareDashed } from "lucide-react";
import { Button, Group, Row, Tile } from "../ui/index.js";
import "../features/settings/advanced.css";
import { emitDeviceLog } from "../shared/device/deviceConnection.js";
import {
  backendTargetMatchesLocal,
  connectionTargetKey,
  isHostSerialAvailable,
} from "../shared/device/deviceConnection.js";
import { linkCheckTarget, linkMachineName } from "../shared/device/linkCheck.js";
import { useDeviceConnection } from "../shared/device/useDeviceConnection.js";
import { useVoiceRuntime, useVoiceBuiltin } from "../features/voice/VoiceRuntimeProvider.jsx";
import { aiBenchSummaryView } from "../shared/voice/voiceState.js";
import {
  VoiceDirtyProvider,
  useVoiceSurfaceVisible,
} from "../ui/VoiceLayout.jsx";
import { AiBenchAssistantCard } from "../features/voice/VoiceBuiltinCard.jsx";
import { MachineCheckupCard } from "../shared/ai/components/MachineCheckupCard.jsx";
import { TestCardCard } from "../features/materials/TestCardCard.jsx";
import { CardReadCard } from "../features/materials/CardReadCard.jsx";
import { HardwareAcceptanceCard } from "../shared/ai/components/HardwareAcceptanceCard.jsx";
import { AiTaskRecordsCard } from "../shared/ai/components/AiTaskRecordsCard.jsx";

const NOOP_DIRTY_REPORT = () => {};

/** 桌面端（内置或官方小智模式）挂载并轮询宿主调试与内置语音状态，随页面可见性启停。 */
function BuiltinAiTestingPanel({
  mode = "builtin",
  onStatusChange,
  connectionStatus,
  dryRunStatus,
  onDryRunChange,
  onOpenConnection,
}) {
  const surfaceVisible = useVoiceSurfaceVisible();
  const builtin = useVoiceBuiltin();

  useEffect(() => {
    onStatusChange?.(builtin.status);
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

/** 「AI 测试与验收」平铺分组：空跑、复制测试说明、小智语音联调（桌面端）与实机验收清单。 */
function AiTestingGroup({
  voiceEnabled,
  isDesktopBuiltin,
  connectionStatus,
  dryRunStatus,
  onDryRunChange,
  onOpenConnection,
}) {
  const [, setBuiltinStatus] = useState(null);

  return (
    <div className="m-advanced-stack" id="voice-group-ai-testing">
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
    </div>
  );
}

const tools = [
  ["checkup", "机器体检", "测通信速度", Activity, "blue"],
  ["card", "综合测试卡", "试刻不同深浅，找出合适的参数", SquareDashed, "orange"],
  ["read", "拍照读卡", "选一张测试卡照片，分析每格深浅", ScanLine, "teal"],
  ["testing", "AI 测试与验收", "空跑、测试说明和实机验收清单", ClipboardCheck, "indigo"],
  ["records", "AI 任务记录", "按来源查看任务和审批记录", History, "gray"],
];

export function AiCenterPage({
  tool = "",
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
  const runtime = useVoiceRuntime();
  const resolvedVoiceMode = voiceEnabled ? runtime?.mode ?? voiceMode : null;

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

  const status = useVoiceBuiltin((builtin) => builtin.status);
  const bench = aiBenchSummaryView({
    mode: isDesktopBuiltin ? "builtin" : "official",
    status,
    connectionStatus,
    dryRunStatus,
  });
  const openTool = (name) => onNavigate?.("/settings/advanced/" + name);

  if (!tool) {
    return (
      <Group label="调机与测试" id="ai-center-page">
        {tools.map(([name, title, hint, Icon, tone]) => (
          <Row
            key={name}
            data-testid={`advanced-${name}`}
            tile={<Tile tone={tone} icon={<Icon />} />}
            title={title}
            subtitle={name === "testing" && bench.benchOrDryRunActive ? (
              <span className="m-advanced-alert">{bench.summary}</span>
            ) : hint}
            chevron
            onClick={() => openTool(name)}
          />
        ))}
      </Group>
    );
  }

  const connectionRow = (
    <Row
      id="ai-tuning-connection-bar"
      title="当前雕刻机"
      value={isCurrentTargetConnected ? (
        <span
          id="ai-tuning-machine"
          title={machineLabel !== linkTarget ? linkTarget : undefined}
        >
          {machineLabel}
        </span>
      ) : null}
      subtitle={!isCurrentTargetConnected ? <span id="ai-tuning-machine">未连接</span> : null}
      trailing={!isCurrentTargetConnected ? (
        <Button size="sm" variant="sec" id="ai-tuning-connect" onClick={onOpenConnection}>
          连接设备
        </Button>
      ) : null}
    />
  );

  return (
    <VoiceDirtyProvider report={NOOP_DIRTY_REPORT}>
      <div className="m-advanced-detail" id="ai-center-page">
        {tool !== "records" && tool !== "checkup" ? (
          <Group id="ai-tuning">{connectionRow}</Group>
        ) : null}
        {tool === "checkup" ? (
          <MachineCheckupCard
            leadingRow={connectionRow}
            connectionStatus={connectionStatus}
            hasActiveJob={hasActiveJob}
            onLog={onLog}
          />
        ) : null}
        {tool === "card" ? (
          <TestCardCard connectionStatus={connectionStatus} onNavigate={onNavigate} />
        ) : null}
        {tool === "read" ? (
          <CardReadCard
            connectionStatus={connectionStatus}
            onOpenConnection={onOpenConnection}
            onOpenTestCard={() => openTool("card")}
            onLog={onLog}
          />
        ) : null}
        {tool === "testing" ? (
          <AiTestingGroup
            voiceEnabled={voiceEnabled}
            isDesktopBuiltin={isDesktopBuiltin}
            connectionStatus={connectionStatus}
            dryRunStatus={dryRunStatus}
            onDryRunChange={onDryRunChange}
            onOpenConnection={onOpenConnection}
          />
        ) : null}
        {tool === "records" ? <AiTaskRecordsCard /> : null}
      </div>
    </VoiceDirtyProvider>
  );
}

export default AiCenterPage;

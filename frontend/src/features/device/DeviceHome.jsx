import React, { useCallback, useState } from "react";
import {
  AlertTriangle,
  AudioLines,
  Box,
  Camera,
  Cpu,
  OctagonAlert,
  SlidersHorizontal,
  Wind,
} from "lucide-react";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { disconnectControllerConnection, emitDeviceLog } from "../../shared/device/deviceConnection.js";
import { usePhoneLayout } from "../../shared/lib/phoneLayout.js";
import { mcpPillState } from "../../state/mcpStatus.js";
import { Button, Group, Row, SplitNavItem, SplitNavList, Tile } from "../../ui/index.js";

export function voiceSubtitle(voiceStatus, mcpStatus) {
  const pill = mcpPillState(mcpStatus, voiceStatus);
  if (voiceStatus?.mode === "builtin") {
    const sessions = Number(voiceStatus.device_sessions);
    if (Number.isFinite(sessions) && sessions > 0) {
      return `已连接 ${sessions} 台`;
    }
    if (voiceStatus.device_sessions === 0) return "等待小智连接";
    return "内置服务未启动";
  }
  if (pill.key === "connected") return "官方链路已连接";
  if (pill.key === "disconnected") return "官方链路未连接";
  return "语音助手、模型、硬件与诊断";
}

function voiceConnectedStatus(voiceStatus, mcpStatus) {
  if (voiceStatus?.mode === "builtin") {
    const sessions = Number(voiceStatus.device_sessions);
    return Number.isFinite(sessions) && sessions > 0 ? "on" : "off";
  }
  const pill = mcpPillState(mcpStatus, voiceStatus);
  return pill.key === "connected" ? "on" : "off";
}

export function connectionChannelText(connectionStatus, activeJobs) {
  const running = Array.isArray(activeJobs) && activeJobs.find((j) => j && !j.stateUnknown);
  const unknown = Array.isArray(activeJobs) && activeJobs.some((j) => j?.stateUnknown);
  const mode = connectionStatus?.mode === "serial"
    ? "USB 串口"
    : connectionStatus?.mode === "network"
      ? "Wi-Fi"
      : "";
  let stateText = "已连接";
  if (unknown) stateText = "等你确认停稳";
  else if (running) {
    stateText = running.framing
      ? "正在走边框"
      : running.percent != null
        ? `正在雕刻 ${running.percent}%`
        : "正在雕刻";
  } else if (connectionStatus?.liveStatus?.state === "Alarm") {
    stateText = "报警中";
  }
  return [stateText, mode].filter(Boolean).join(" · ");
}

function laserNavSummary({ connectionStatus, activeJobs, airAlerts }) {
  const connected = connectionStatus?.connected === true;
  const hasAirAlert = Array.isArray(airAlerts) && airAlerts.length > 0;
  const hasUnknown = Array.isArray(activeJobs) && activeJobs.some((j) => j?.stateUnknown);
  const isAlarm = connected && connectionStatus?.liveStatus?.state === "Alarm";
  if (hasUnknown) return { status: "bad", subtitle: "等你确认停稳" };
  if (isAlarm) return { status: "bad", subtitle: "报警中" };
  if (hasAirAlert) return { status: "bad", subtitle: "请关闭气泵" };
  if (connected) return { status: "on", subtitle: connectionChannelText(connectionStatus, activeJobs) };
  if (connectionStatus?.connected === null) return { status: "off", subtitle: "连接状态未知" };
  return { status: "off", subtitle: "未连接" };
}

/** 复用现有断开逻辑、安全拦截与二次确认弹窗。 */
export function useLaserDisconnect({ hasInflightJob = false, setConnectionStatus = null }) {
  const [disconnecting, setDisconnecting] = useState(false);

  const handleDisconnect = useCallback(async () => {
    if (disconnecting) return;
    if (hasInflightJob) {
      await showAlert("当前有进行中或待确认停机的任务，完工或确认停稳前不能断开连接。", {
        title: "暂时不能断开",
        tone: "warning",
      });
      return;
    }
    const ok = await showConfirm("确定要断开当前雕刻机的连接吗？", {
      title: "断开雕刻机？",
      tone: "warning",
      confirmText: "断开",
      cancelText: "取消",
    });
    if (!ok) return;
    setDisconnecting(true);
    try {
      const res = await disconnectControllerConnection(postJson);
      if (res?.ok) {
        setConnectionStatus?.({ connected: false, summary: "已手动断开连接" });
        emitDeviceLog("DEVICE", "已手动断开雕刻机连接", "info");
      } else {
        await showAlert(res?.message || "断开连接失败，请重试", {
          title: "断开失败",
          tone: "error",
        });
      }
    } finally {
      setDisconnecting(false);
    }
  }, [disconnecting, hasInflightJob, setConnectionStatus]);

  return { disconnecting, handleDisconnect };
}

/** 气泵未关、停机未确认、雕刻机报警三类首屏红色告警卡。 */
export function LaserAlerts({ connectionStatus, activeJobs, airAlerts, homeData }) {
  const connected = connectionStatus?.connected === true;
  const isAlarm = connected && connectionStatus?.liveStatus?.state === "Alarm";
  const unknownJob = Array.isArray(activeJobs) ? activeJobs.find((j) => j?.stateUnknown) : null;
  const firstAirAlert = Array.isArray(airAlerts) && airAlerts.length > 0 ? airAlerts[0] : null;

  return (
    <>
      {firstAirAlert ? (
        <Group>
          <div className="m-alarm-card" role="alert" data-testid="device-alert-air">
            <Wind className="m-alarm-card-ic" aria-hidden="true" />
            <div className="m-alarm-card-body">
              <b>请手动关闭气泵</b>
              <small>{firstAirAlert.hint}</small>
            </div>
            {firstAirAlert.canAcknowledge ? (
              <Button
                size="sm"
                variant="danger"
                busy={homeData?.busyAction === "air-off"}
                onClick={() => void homeData?.acknowledgeAirOff?.(firstAirAlert)}
              >
                我已关闭气泵
              </Button>
            ) : null}
          </div>
        </Group>
      ) : null}

      {unknownJob ? (
        <Group>
          <div className="m-alarm-card" role="alert" data-testid="device-alert-halt">
            <OctagonAlert className="m-alarm-card-ic" aria-hidden="true" />
            <div className="m-alarm-card-body">
              <b>设备停机结果未确认</b>
              <small>到机器旁看看，激光灭了、激光头停稳了，再点「已确认停稳」。</small>
            </div>
            {unknownJob.canAcknowledgeStop ? (
              <Button
                size="sm"
                variant="pri"
                busy={homeData?.busyAction === "halt"}
                onClick={() => void homeData?.acknowledgeHalt?.(unknownJob)}
              >
                已确认停稳
              </Button>
            ) : null}
          </div>
        </Group>
      ) : null}

      {isAlarm ? (
        <Group>
          <div className="m-alarm-card" role="alert" data-testid="device-alert-alarm">
            <AlertTriangle className="m-alarm-card-ic" aria-hidden="true" />
            <div className="m-alarm-card-body">
              <b>雕刻机报警了</b>
              <small>先看看激光头有没有卡住东西，再解除。解除后位置会丢，要重新对准。</small>
            </div>
            <Button
              size="sm"
              variant="pri"
              disabled={homeData?.unlockDisabled}
              busy={homeData?.busyAction === "unlock"}
              onClick={() => void homeData?.unlockAlarm?.()}
            >
              解除报警
            </Button>
          </div>
        </Group>
      ) : null}
    </>
  );
}

/** 电脑两栏 · 设备左栏导航（雕刻机、小智、摄像头、立体看看）。 */
export function DeviceSplitNav({
  activeSection = "laser",
  connectionStatus = null,
  voiceEnabled = false,
  cameraEnabled = false,
  voiceStatus = null,
  mcpStatus = null,
  activeJobs = [],
  airAlerts = [],
  cameraLive = false,
  onNavigate = null,
}) {
  const laser = laserNavSummary({ connectionStatus, activeJobs, airAlerts });
  const voiceState = voiceConnectedStatus(voiceStatus, mcpStatus);

  return (
    <SplitNavList label="设备导航" data-testid="device-split-nav">
      <SplitNavItem
        icon={<Cpu />}
        title="雕刻机"
        subtitle={laser.subtitle}
        status={laser.status}
        active={activeSection === "laser"}
        data-testid="device-entry-laser"
        onClick={() => onNavigate?.("/device/laser")}
      />
      {voiceEnabled ? (
        <SplitNavItem
          icon={<AudioLines />}
          title="小智"
          subtitle={voiceSubtitle(voiceStatus, mcpStatus)}
          status={voiceState}
          active={activeSection === "voice"}
          data-testid="device-entry-voice"
          onClick={() => onNavigate?.("/device/voice")}
        />
      ) : null}
      {cameraEnabled ? (
        <SplitNavItem
          icon={<Camera />}
          title="摄像头"
          subtitle={cameraLive ? "实时预览中" : "还没有画面"}
          status={cameraLive ? "on" : "off"}
          active={activeSection === "camera"}
          data-testid="device-entry-camera"
          onClick={() => onNavigate?.("/device/camera")}
        />
      ) : null}
      <SplitNavItem
        icon={<Box />}
        title="立体看看"
        subtitle="看机器和刀路"
        status="off"
        active={activeSection === "twin"}
        data-testid="device-entry-twin"
        onClick={() => onNavigate?.("/device/twin")}
      />
    </SplitNavList>
  );
}

/**
 * 单列「设备」首页（手机端及窄窗口 `/device`）：
 * 激光雕刻机连接与状态、雕刻机设置（移头 / 对位 / 记录）、小智（桌面端）、摄像头（可用环境）、立体看看。
 */
export function DeviceHome({
  connectionStatus,
  setConnectionStatus,
  voiceEnabled = false,
  cameraEnabled = false,
  voiceStatus = null,
  mcpStatus = null,
  activeJobs = [],
  airAlerts = [],
  hasInflightJob = false,
  homeData = null,
  onNavigate,
  onOpenConnection,
}) {
  const phone = usePhoneLayout();
  return (
    <div className="m-page" data-page="device">
      <div className="m-page-in">
        {!phone ? <h1 className="m-page-h1">设备</h1> : null}

        <LaserConnectionCard {...{ connectionStatus, setConnectionStatus, activeJobs, airAlerts, hasInflightJob, homeData, onOpenConnection }} />

        <Group>
          <Row
            tile={<Tile tone="gray" icon={<SlidersHorizontal />} />}
            title="雕刻机"
            subtitle="移动激光头、对位、走边框、发送记录和 G 码"
            chevron
            data-testid="device-entry-laser"
            onClick={() => onNavigate?.("/device/laser")}
          />
          {voiceEnabled ? (
            <Row
              tile={<Tile tone="gray" icon={<AudioLines />} />}
              title="小智"
              subtitle={voiceSubtitle(voiceStatus, mcpStatus)}
              chevron
              data-testid="device-entry-voice"
              onClick={() => onNavigate?.("/device/voice")}
            />
          ) : null}
          {cameraEnabled ? (
            <Row
              tile={<Tile tone="gray" icon={<Camera />} />}
              title="摄像头"
              subtitle="USB 摄像头、网络画面与小智看图"
              chevron
              data-testid="device-entry-camera"
              onClick={() => onNavigate?.("/device/camera")}
            />
          ) : null}
          <Row
            tile={<Tile tone="gray" icon={<Box />} />}
            title="立体看看"
            subtitle="在三维画面里看机器、刀路和实时位置"
            chevron
            data-testid="device-entry-twin"
            onClick={() => onNavigate?.("/device/twin")}
          />
        </Group>
      </div>
    </div>
  );
}

export function LaserConnectionCard({
  connectionStatus, setConnectionStatus, activeJobs, airAlerts, hasInflightJob, homeData, onOpenConnection,
}) {
  const { disconnecting, handleDisconnect } = useLaserDisconnect({ hasInflightJob, setConnectionStatus });
  const connected = connectionStatus?.connected === true;
  const hasBad = (Array.isArray(airAlerts) && airAlerts.length > 0)
    || (Array.isArray(activeJobs) && activeJobs.some((j) => j?.stateUnknown))
    || (connected && connectionStatus?.liveStatus?.state === "Alarm");

  const rawSummary = String(connectionStatus?.summary || "").trim();
  const disconnectedSubtitle = rawSummary && rawSummary !== "未连接" && rawSummary !== "还没连接雕刻机"
    ? rawSummary
    : "给机器通电，和电脑连同一个 Wi-Fi，或者插 USB 线";

  return (
    <>
      <LaserAlerts {...{ connectionStatus, activeJobs, airAlerts, homeData }} />

      <Group>
        {connected ? (
          <Row
            tile={<Tile tone={hasBad ? "red" : "blue"} status icon={<Cpu />} />}
            title="雕刻机"
            subtitle={connectionChannelText(connectionStatus, activeJobs)}
            trailing={
              <>
                <Button size="sm" variant="sec" onClick={onOpenConnection}>
                  连接设置
                </Button>
                <Button
                  size="sm"
                  variant="sec"
                  busy={disconnecting}
                  disabled={hasInflightJob}
                  onClick={() => void handleDisconnect()}
                >
                  断开
                </Button>
              </>
            }
          />
        ) : (
          <Row
            tile={<Tile tone="gray" icon={<Cpu />} />}
            title={connectionStatus?.connected === null ? "连接状态未知" : "还没连接雕刻机"}
            subtitle={disconnectedSubtitle}
            trailing={
              <Button size="sm" variant="pri" onClick={onOpenConnection}>
                自动找机器
              </Button>
            }
          />
        )}
      </Group>
    </>
  );
}

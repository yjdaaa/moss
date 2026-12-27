import React, { useState } from "react";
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
import { Button, Group, Row, Tile } from "../../ui/index.js";

function voiceSubtitle(voiceStatus, mcpStatus) {
  const pill = mcpPillState(mcpStatus, voiceStatus);
  if (voiceStatus?.mode === "builtin") {
    const sessions = Number(voiceStatus.device_sessions);
    if (Number.isFinite(sessions) && sessions > 0) {
      return `在线 · ${sessions} 台设备已连`;
    }
    if (voiceStatus.device_sessions === 0) return "内置服务运行中 · 等待小智连接";
    return "内置服务未启动";
  }
  if (pill.key === "connected") return "官方链路已连接";
  if (pill.key === "disconnected") return "官方链路未连接";
  return "语音助手、模型、硬件与诊断";
}

function connectionChannelText(connectionStatus, activeJobs) {
  const running = Array.isArray(activeJobs) && activeJobs.some((j) => j && !j.stateUnknown);
  const unknown = Array.isArray(activeJobs) && activeJobs.some((j) => j?.stateUnknown);
  const mode = connectionStatus?.mode === "serial"
    ? "USB 串口"
    : connectionStatus?.mode === "network"
      ? "Wi-Fi"
      : "";
  let stateText = "已连接";
  if (unknown) stateText = "等你确认停稳";
  else if (running) stateText = "正在雕刻";
  else if (connectionStatus?.liveStatus?.state === "Alarm") stateText = "报警中";
  return [stateText, mode].filter(Boolean).join(" · ");
}

/**
 * 新「设备」首页（`/device`）：
 * 激光雕刻机连接与状态、雕刻机设置（移头 / 对位 / 记录）、小智（桌面端）、摄像头（可用环境）、立体看看（数字孪生）。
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
  onOpenTwinSheet = null,
}) {
  const phone = usePhoneLayout();
  return (
    <div className="m-page" data-page="device">
      <div className="m-page-in">
        {!phone ? <h1 className="m-page-h1">设备</h1> : null}

        <LaserConnectionCard {...{ connectionStatus, setConnectionStatus, activeJobs, airAlerts, hasInflightJob, homeData, onOpenConnection }} />

        <Group>
          <Row
            tile={<Tile tone="indigo" icon={<SlidersHorizontal />} />}
            title="雕刻机设置"
            subtitle="移动激光头、对位、走边框、发送记录和 G 码"
            chevron
            data-testid="device-entry-laser"
            onClick={() => onNavigate?.("/device/laser")}
          />
          {voiceEnabled ? (
            <Row
              tile={<Tile tone="green" icon={<AudioLines />} />}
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
            tile={<Tile tone="teal" icon={<Box />} />}
            title="数字孪生"
            subtitle="在三维画面里查看机器、刀路与实时遥测"
            chevron
            data-testid="device-entry-twin"
            onClick={() => onNavigate?.("/device/twin")}
          />
          {typeof onOpenTwinSheet === "function" ? (
            <Row
              tile={<Tile tone="blue" icon={<Box />} />}
              title="立体看看（最近作品）"
              subtitle="快速打开三维弹层预览最近刀路"
              chevron
              data-testid="device-entry-twin-sheet"
              onClick={onOpenTwinSheet}
            />
          ) : null}
        </Group>
      </div>
    </div>
  );
}


export function LaserConnectionCard({
  connectionStatus, setConnectionStatus, activeJobs, airAlerts, hasInflightJob, homeData, onOpenConnection,
}) {
  const [disconnecting, setDisconnecting] = useState(false);

  const connected = connectionStatus?.connected === true;
  const isAlarm = connected && connectionStatus?.liveStatus?.state === "Alarm";
  const unknownJob = Array.isArray(activeJobs) ? activeJobs.find((j) => j?.stateUnknown) : null;
  const firstAirAlert = Array.isArray(airAlerts) && airAlerts.length > 0 ? airAlerts[0] : null;

  const handleDisconnect = async () => {
    if (disconnecting) return;
    if (hasInflightJob) {
      await showAlert("当前有进行中或待确认停机的任务，完工或确认停稳前不能断开连接。", {
        title: "暂时不能断开",
        tone: "warning",
      });
      return;
    }
    const ok = await showConfirm("确定要断开当前激光雕刻机的连接吗？", {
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
  };

  return (
    <>
      {firstAirAlert ? (
        <Group>
          <div className="m-alarm-card" role="alert">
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
          <div className="m-alarm-card" role="alert">
            <OctagonAlert className="m-alarm-card-ic" aria-hidden="true" />
            <div className="m-alarm-card-body">
              <b>设备停机结果未确认</b>
              <small>到机器旁看看，激光灭了、激光头停稳了，再点「已经停稳」。</small>
            </div>
            {unknownJob.canAcknowledgeStop ? (
              <Button
                size="sm"
                variant="pri"
                busy={homeData?.busyAction === "halt"}
                onClick={() => void homeData?.acknowledgeHalt?.(unknownJob)}
              >
                已经停稳
              </Button>
            ) : null}
          </div>
        </Group>
      ) : null}

      {isAlarm ? (
        <Group>
          <div className="m-alarm-card" role="alert">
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

      <Group>
        {connected ? (
          <Row
            tile={<Tile tone="blue" icon={<Cpu />} />}
            title="激光雕刻机"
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
            tile={<Tile tone="blue" icon={<Cpu />} />}
            title={connectionStatus?.connected === null ? "连接状态未知" : "还没连接雕刻机"}
            subtitle={connectionStatus?.summary || "给机器通电，和电脑连同一个 Wi-Fi，或者插 USB 线"}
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

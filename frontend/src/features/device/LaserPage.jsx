import React, { useEffect, useState } from "react";
import { Activity, ChevronRight, Move, Scan, ScrollText, Target } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, getJson } from "../../api/client.js";
import { otherActiveJobBusyReason } from "../../engrave/useEngraveSend.js";
import { connectedTargetMismatch, resolveAirAssistCapability } from "../../shared/device/deviceConnection.js";
import { findLinkCapacity, linkCapacityText, linkCheckTarget } from "../../shared/device/linkCheck.js";
import { drawTargetLabel, drawTargetReady } from "../../shared/engrave/drawConnection.js";
import { usePhoneLayout } from "../../shared/lib/phoneLayout.js";
import { isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { Button, Group, LinkButton, Row, Sheet, SplitPaneHeader, Tile } from "../../ui/index.js";
import {
  LaserAlerts,
  LaserConnectionCard,
  connectionChannelText,
  useLaserDisconnect,
} from "./DeviceHome.jsx";
import { JogSheet, positionText } from "./JogSheet.jsx";
import { LaserBedMap } from "./LaserBedMap.jsx";
import { LaserTaskLink, LaserRecords } from "./LaserRecords.jsx";
import "./laser.css";

function useLinkResult(target) {
  const [result, setResult] = useState(null);
  useEffect(() => {
    if (!target) return;
    let alive = true;
    setResult(null);
    getJson("/api/device/link-check", { timeoutMs: DEFAULT_READ_TIMEOUT_MS }).then((res) => {
      if (alive && res.ok && res.data?.success) setResult({ target, data: res.data.result });
    });
    return () => { alive = false; };
  }, [target]);
  if (!target || result?.target !== target) return "未知";
  return linkCapacityText(findLinkCapacity(result.data, target)) || "还没测过";
}

const enabledLabel = (value) => typeof value === "boolean" ? (value ? "已开启" : "已关闭") : "未知";
const mm = (value) => Number.isFinite(value) ? `${value} mm` : "未知";

export function LaserPage({
  embedded = false,
  engrave,
  laserProbe,
  onOpenTask,
  onBack,
  onNavigate,
  onOpenMake,
  onReplace,
  initialPanel,
  mcpStatus,
  voiceStatus,
  onOpenVoice,
  ...connection
}) {
  const [panel, setPanel] = useState(initialPanel);
  const close = () => {
    setPanel("");
    if (initialPanel) onReplace("/device/laser");
  };
  const phone = usePhoneLayout();
  const { activeJobs, airAlerts, connectionStatus, setConnectionStatus, hasInflightJob, homeData, onOpenConnection } = connection;
  const { disconnecting, handleDisconnect } = useLaserDisconnect({ hasInflightJob, setConnectionStatus });
  const { draft, preview, send, framing, connectionForm } = engrave;
  const { workflow } = preview;
  const connected = connectionStatus?.connected === true;
  const current = connected && !connectedTargetMismatch(connectionStatus, connectionForm)
    ? connectionStatus : null;
  const verified = current && !current.deferredHandshake;
  const live = current?.liveStatus;
  const hardware = verified ? draft.calibration.effectiveWorkspaceLimits?.hardware : null;
  const homingEnabled = verified
    ? current.homingEnabled ?? draft.calibration.effectiveWorkspaceLimits?.safety?.homing_enabled ?? null : null;
  const size = hardware?.x && hardware.y ? `${hardware.x} × ${hardware.y} mm` : "未知";
  const air = verified ? resolveAirAssistCapability(connectionForm, current) : null;
  const pump = air?.state === "present" ? `支持 ${air.command}` : air?.state === "absent" ? "不支持" : "未知";
  const link = useLinkResult(current ? linkCheckTarget(connectionForm) : "");
  const frameAvailable = draft.hasDraftContent && workflow?.artifacts?.frame_mm && preview.canActOnPreview;
  const frameBusy = send.isJobActive || framing.framingBusy || preview.isUpdatingPreview
    || Boolean(otherActiveJobBusyReason(activeJobs, send)) || isExternalMachineBusy(connectionStatus, send.isJobActive || framing.framingBusy);
  const frameSubtitle = !current
    ? "先连接雕刻机"
    : frameAvailable
      ? "激光不亮，看看会刻在哪"
      : draft.activeTool === "gcode" && workflow
        ? "文件没有边框范围，返回作品查看"
        : "先打开作品，生成预览后再走边框";
  const frameCompactHint = frameBusy
    ? "等待当前任务结束"
    : !current
      ? "先连接雕刻机"
      : frameAvailable
        ? "激光不亮"
        : draft.activeTool === "gcode" && workflow
          ? "文件无边框范围"
          : "先打开作品预览";
  const frameAction = () => {
    if (!current) onOpenConnection();
    else if (frameAvailable) void framing.runFraming();
    else if (draft.hasDraftContent) onOpenMake(draft.activeTool);
    else onNavigate("/");
  };

  const headSubtitle = connected
    ? connectionChannelText(connectionStatus, activeJobs)
    : connectionStatus?.connected === null
      ? "连接状态未知"
      : (connectionStatus?.summary || "还没连接雕刻机");

  const linkDim = link === "未知" || link === "还没测过";
  const sizeDim = size === "未知";
  const pumpDim = pump === "未知" || pump === "不支持";

  return (
    <div className={`m-page m-laser-page${embedded ? " is-embedded" : ""}`} data-page="laser">
      <div className="m-page-in">
        {embedded ? (
          <>
            <SplitPaneHeader
              title="激光雕刻机"
              subtitle={headSubtitle}
              actions={
                connected ? (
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
                ) : (
                  <Button size="sm" variant="pri" onClick={onOpenConnection}>
                    自动找机器
                  </Button>
                )
              }
            />

            <LaserAlerts {...{ connectionStatus, activeJobs, airAlerts, homeData }} />

            {!current && drawTargetReady(connectionForm) ? (
              <Group>
                <Row
                  id="laser-quick-connect"
                  title={laserProbe.connecting ? "连接中…" : "连接已保存的雕刻机"}
                  subtitle={drawTargetLabel(connectionForm)}
                  chevron
                  disabled={laserProbe.connecting || frameBusy || Boolean(activeJobs?.length)}
                  onClick={() => void laserProbe.quickConnect(engrave)}
                />
              </Group>
            ) : null}

            <LaserTaskLink {...{ send, workflow, onOpenTask }} />

            <div className="m-laser-split-grid">
              <section className="m-card m-laser-bed-card" aria-label="激光头位置">
                <h3 className="m-laser-card-ttl">激光头在哪</h3>
                <p className="m-laser-card-sub">点一次走一步，激光不亮</p>
                <LaserBedMap
                  connectionStatus={connectionStatus}
                  connectionForm={connectionForm}
                  hardware={hardware}
                  homingEnabled={homingEnabled}
                />
                <div className="m-laser-bed-acts">
                  <Button
                    id="laser-open-jog"
                    variant="pri"
                    size="big"
                    icon={<Move aria-hidden="true" />}
                    onClick={() => setPanel("jog")}
                  >
                    移动激光头
                  </Button>
                  <Button
                    id="laser-frame"
                    variant="sec"
                    size="big"
                    icon={<Scan aria-hidden="true" />}
                    disabled={frameBusy}
                    title={frameBusy ? "请等当前任务或预览结束" : frameSubtitle}
                    onClick={frameAction}
                  >
                    <span className="m-laser-frame-tx">
                      <span>先走一圈边框</span>
                      <span className="m-laser-frame-hint">{frameCompactHint}</span>
                    </span>
                  </Button>
                </div>
              </section>

              <div className="m-card m-laser-info-card">
                <button
                  type="button"
                  className="m-laser-info-row"
                  onClick={() => setPanel("size")}
                >
                  <span className="m-laser-info-tx">
                    <b>能刻多大</b>
                    <small>从机器里读到的</small>
                  </span>
                  <span className={`m-laser-info-val m-num${sizeDim ? " is-dim" : ""}`}>{size}</span>
                  <ChevronRight className="m-chev" aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className="m-laser-info-row"
                  onClick={() => setPanel("air")}
                >
                  <span className="m-laser-info-tx">
                    <b>吹气泵</b>
                    <small>吹走烟，边缘更干净</small>
                  </span>
                  <span className={`m-laser-info-val${pumpDim ? " is-dim" : ""}`}>{pump}</span>
                  <ChevronRight className="m-chev" aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className="m-laser-info-row"
                  onClick={() => onNavigate("/settings/advanced")}
                >
                  <span className="m-laser-info-tx">
                    <b>通信速度</b>
                    <small>{linkDim ? "刻照片会不会卡，测一下就知道" : "已测通信速度"}</small>
                  </span>
                  <span className={`m-laser-info-val m-num${linkDim ? " is-dim" : ""}`}>{link}</span>
                  <ChevronRight className="m-chev" aria-hidden="true" />
                </button>
              </div>
            </div>

            <div className="m-split-cards">
              <button
                type="button"
                className="m-split-card-btn"
                onClick={() => onNavigate("/device/laser/fix")}
              >
                <span className="m-split-card-ic" aria-hidden="true"><Target /></span>
                <b className="m-split-card-title">让它刻得更准</b>
                <span className="m-split-card-sub">发毛、黑点、偏小、时间不准</span>
              </button>
              <button
                type="button"
                className="m-split-card-btn"
                onClick={() => setPanel("live")}
              >
                <span className="m-split-card-ic" aria-hidden="true"><Activity /></span>
                <b className="m-split-card-title">机器实时状态</b>
                <span className="m-split-card-sub">坐标、限位、安全开关</span>
              </button>
              <button
                type="button"
                className="m-split-card-btn"
                onClick={() => setPanel("log")}
              >
                <span className="m-split-card-ic" aria-hidden="true"><ScrollText /></span>
                <b className="m-split-card-title">发送记录和 G 码</b>
                <span className="m-split-card-sub">终端、小智网关、加工反馈</span>
              </button>
            </div>

            <Group className="m-laser-works-group">
              <Row
                title="打开当前作品"
                subtitle="更多设置里可以两点对位、低功率点射和导出 G 码"
                onClick={() => onOpenMake(draft.activeTool)}
                chevron
              />
              <Row
                title="全部作品"
                onClick={() => onNavigate("/?p=works")}
                chevron
              />
            </Group>
          </>
        ) : (
          <>
            {!phone && <>
              <div className="m-page-back">
                <LinkButton back onClick={onBack}>设备</LinkButton>
              </div>
              <h1 className="m-page-h1">雕刻机</h1>
            </>}
            <LaserConnectionCard {...connection} />
            {!current && drawTargetReady(connectionForm) && <Group>
              <Row id="laser-quick-connect" title={laserProbe.connecting ? "连接中…" : "连接已保存的雕刻机"}
                subtitle={drawTargetLabel(connectionForm)} chevron
                disabled={laserProbe.connecting || frameBusy || Boolean(activeJobs?.length)}
                onClick={() => void laserProbe.quickConnect(engrave)} />
            </Group>}
            <LaserTaskLink {...{ send, workflow, onOpenTask }} />
            <Group>
              <Row id="laser-open-jog" tile={<Tile tone="gray" icon={<Move />} />} title="移动激光头"
                subtitle="对准开始的位置" onClick={() => setPanel("jog")} chevron />
              <Row id="laser-frame" tile={<Tile tone="gray" icon={<Scan />} />} title="先走一圈边框"
                subtitle={frameSubtitle}
                disabled={frameBusy} disabledReason={frameBusy ? "请等当前任务或预览结束" : ""} onClick={frameAction} chevron />
            </Group>
            <Group label="机器">
              <Row title="能刻多大" subtitle="从机器里读到的" value={size} onClick={() => setPanel("size")} chevron />
              <Row title="吹气泵" subtitle="吹走烟，边缘更干净" value={pump} onClick={() => setPanel("air")} chevron />
              <Row title="通信速度" subtitle={linkDim ? "刻照片会不会卡，测一下就知道" : link}
                value={linkDim ? link : null} onClick={() => onNavigate("/settings/advanced")} chevron />
            </Group>
            <Group label="刻得不满意？" note="不做也能正常刻，想更精细时再来。">
              <Row tile={<Tile tone="gray" icon={<Target />} />} title="让它刻得更准"
                subtitle="发毛、黑点、偏小、时间不准，都在这里调" onClick={() => onNavigate("/device/laser/fix")} chevron />
            </Group>
            <Group label="查问题">
              <Row title="机器实时状态" subtitle="坐标、限位、安全开关" onClick={() => setPanel("live")} chevron />
              <Row title="发送记录和 G 码" subtitle="终端、小智网关、加工反馈" onClick={() => setPanel("log")} chevron />
            </Group>
            <Group>
              <Row title="打开当前作品" subtitle="更多设置里可以两点对位、低功率点射和导出 G 码"
                onClick={() => onOpenMake(draft.activeTool)} chevron />
              <Row title="全部作品" onClick={() => onNavigate("/?p=works")} chevron />
            </Group>
          </>
        )}
      </div>
      <JogSheet open={panel === "jog"} onClose={close} onOpenConnection={onOpenConnection}
        connectionForm={connectionForm} connectionStatus={connectionStatus} busy={preview.isUpdatingPreview}
        framingBusy={framing.framingBusy} overlayStatus={send.overlayStatus} activeJobs={activeJobs} />
      {panel === "log" && <LaserRecords {...{ engrave, mcpStatus, voiceStatus, onOpenVoice, onOpenMake }} onClose={close} />}
      <Sheet open={["live", "air", "size"].includes(panel)} size="sm" className="m-laser-sheet" onClose={close}
        title={{ live: "机器实时状态", size: "能刻多大", air: "吹气泵" }[panel]} headerRight={null} closeLabel="完成">
        {panel === "live" && <Group note="没有读到的数据会显示为未知。">
          <Row title="状态" subtitle={live?.label_zh || "未知"} />
          <Row title="机器坐标" subtitle={positionText(live?.mpos)} />
          <Row title="工作坐标" subtitle={positionText(live?.wpos)} />
          <Row title="软限位" value={enabledLabel(verified ? current.softLimitsEnabled : null)} />
          <Row title="机械回零" value={enabledLabel(homingEnabled)} />
          <Row title="限位与安全开关信号" value={live?.pins || "未知"} />
          <Row title="控制器报告" subtitle={live?.raw || "未知"} />
          <Row title="立体看看" onClick={() => onNavigate("/device/twin")} chevron />
        </Group>}
        {panel === "size" && <Group note="这里只列固件报告的行程。发送前还会再核对一次。">
          {["x", "y", "z"].map((axis) => <Row key={axis} title={axis.toUpperCase() + " 轴"} value={mm(hardware?.[axis])} />)}
        </Group>}
        {panel === "air" && <Group note="在画板里按图层设置吹气。走边框和点射时不会开泵。">
          <Row title="固件支持" value={pump} />
          <Row title="打开画板" onClick={() => onNavigate("/draw")} chevron />
        </Group>}
        <Group><Row title="连接设置" onClick={onOpenConnection} chevron /></Group>
      </Sheet>
    </div>
  );
}

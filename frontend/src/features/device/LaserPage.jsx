import React, { useEffect, useState } from "react";
import { Move, Scan, Target } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, getJson } from "../../api/client.js";
import { otherActiveJobBusyReason } from "../../engrave/useEngraveSend.js";
import { connectedTargetMismatch, resolveAirAssistCapability } from "../../shared/device/deviceConnection.js";
import { findLinkCapacity, linkCapacityText, linkCheckTarget } from "../../shared/device/linkCheck.js";
import { drawTargetLabel, drawTargetReady } from "../../shared/engrave/drawConnection.js";
import { usePhoneLayout } from "../../shared/lib/phoneLayout.js";
import { isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { Group, LinkButton, Row, Sheet, Tile } from "../../ui/index.js";
import { LaserConnectionCard } from "./DeviceHome.jsx";
import { JogSheet, positionText } from "./JogSheet.jsx";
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
function liveStateText(live) {
  const raw = String(live?.state || "").trim();
  const zh = String(live?.label_zh || "").trim();
  if (zh && zh !== raw && !/^[A-Za-z0-9:_ -]+$/.test(zh)) return zh;
  if (raw === "Alarm") return "报警";
  if (raw === "Idle") return "空闲";
  if (raw === "Run" || raw === "Starting") return "加工中";
  if (raw === "Jog") return "移头中";
  if (raw === "Home") return "回零中";
  if (raw.startsWith("Hold")) return "暂停中";
  if (raw.startsWith("Door")) return "安全门已开";
  return zh || raw || "未知";
}

export function LaserPage({ engrave, laserProbe, onOpenTask, onBack, onNavigate, onOpenMake, onReplace, initialPanel, mcpStatus, voiceStatus, onOpenVoice, ...connection }) {
  const [panel, setPanel] = useState(initialPanel);
  const close = () => {
    setPanel("");
    if (initialPanel) onReplace("/device/laser");
  };
  const phone = usePhoneLayout();
  const { activeJobs, connectionStatus, onOpenConnection } = connection;
  const { draft, preview, send, framing, connectionForm } = engrave;
  const { workflow } = preview;
  const current = connectionStatus?.connected && !connectedTargetMismatch(connectionStatus, connectionForm)
    ? connectionStatus : null;
  const verified = current && !current.deferredHandshake;
  const live = current?.liveStatus;
  const hardware = verified ? draft.calibration.effectiveWorkspaceLimits?.hardware : null;
  const size = hardware?.x && hardware.y ? `${hardware.x} × ${hardware.y} mm` : "未知";
  const air = verified ? resolveAirAssistCapability(connectionForm, current) : null;
  const pump = air?.state === "present" ? `支持 ${air.command}` : air?.state === "absent" ? "不支持" : "未知";
  const link = useLinkResult(current ? linkCheckTarget(connectionForm) : "");
  const frameAvailable = draft.hasDraftContent && workflow?.artifacts?.frame_mm && preview.canActOnPreview;
  const frameBusy = send.isJobActive || framing.framingBusy || preview.isUpdatingPreview
    || Boolean(otherActiveJobBusyReason(activeJobs, send)) || isExternalMachineBusy(connectionStatus, send.isJobActive || framing.framingBusy);
  const frameAction = () => {
    if (!current) onOpenConnection();
    else if (frameAvailable) void framing.runFraming();
    else if (draft.hasDraftContent) onOpenMake(draft.activeTool);
    else onNavigate("/");
  };
  return (
    <div className="m-page m-laser-page" data-page="laser">
      <div className="m-page-in">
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
          <Row id="laser-open-jog" tile={<Tile tone="indigo" icon={<Move />} />} title="移动激光头"
            subtitle="对准开始的位置" onClick={() => setPanel("jog")} chevron />
          <Row id="laser-frame" tile={<Tile tone="orange" icon={<Scan />} />} title="先走一圈边框"
            subtitle={!current ? "先连接雕刻机" : frameAvailable ? "激光不亮，看看会刻在哪"
              : draft.activeTool === "gcode" && workflow ? "文件没有边框范围，返回作品查看" : "先打开作品，生成预览后再走边框"}
            disabled={frameBusy} disabledReason={frameBusy ? "请等当前任务或预览结束" : ""} onClick={frameAction} chevron />
        </Group>
        <Group label="机器">
          <Row title="能刻多大" subtitle="从机器里读到的" value={size} onClick={() => setPanel("size")} chevron />
          <Row title="吹气泵" subtitle="吹走烟，边缘更干净" value={pump} onClick={() => setPanel("air")} chevron />
          <Row title="通信速度" subtitle={link === "未知" || link === "还没测过" ? "刻照片会不会卡，测一下就知道" : link}
            value={link === "未知" || link === "还没测过" ? link : null} onClick={() => onNavigate("/settings/advanced")} chevron />
        </Group>
        <Group label="刻得不满意？" note="不做也能正常刻，想更精细时再来。">
          <Row tile={<Tile tone="green" icon={<Target />} />} title="让它刻得更准"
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
      </div>
      <JogSheet open={panel === "jog"} onClose={close} onOpenConnection={onOpenConnection}
        connectionForm={connectionForm} connectionStatus={connectionStatus} busy={preview.isUpdatingPreview}
        framingBusy={framing.framingBusy} overlayStatus={send.overlayStatus} activeJobs={activeJobs} />
      {panel === "log" && <LaserRecords {...{ engrave, mcpStatus, voiceStatus, onOpenVoice, onOpenMake }} onClose={close} />}
      <Sheet open={["live", "air", "size"].includes(panel)} size="sm" className="m-laser-sheet" onClose={close}
        title={{ live: "机器实时状态", size: "能刻多大", air: "吹气泵" }[panel]} headerRight={null} closeLabel="完成">
        {panel === "live" && <Group note="没有读到的数据会显示为未知。">
          <Row title="状态" subtitle={liveStateText(live)} />
          <Row title="机器坐标" subtitle={positionText(live?.mpos)} />
          <Row title="工作坐标" subtitle={positionText(live?.wpos)} />
          <Row title="软限位" value={enabledLabel(verified ? current.softLimitsEnabled : null)} />
          <Row title="机械回零" value={enabledLabel(verified ? current.homingEnabled : null)} />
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

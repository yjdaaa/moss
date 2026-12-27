import React from "react";
import { Check, Play, Square, Copy, Usb } from "lucide-react";
import { Button, Pill, Warn } from "../../../ui/index.js";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { VoiceGroup, gotoVoiceGroup } from "../../../ui/VoiceLayout.jsx";
import {
  builtinModeView,
  builtinSetupChecklist,
  managedCloneLoadNotice,
  voiceDeviceHint,
  voiceLatencySummaryView,
} from "../../../shared/voice/voiceState.js";
import "./builtin.css";

const pillTone = (tone) => (tone === "ok" || tone === "warn" || tone === "bad" ? tone : "neutral");

/** 没配通时的三步引导；点一步跳到对应设置。 */
function SetupChecklist({ steps }) {
  return (
    <div className="m-vb-checklist" id="voice-builtin-checklist" role="group" aria-label="内置语音配通步骤">
      {steps.map((step, idx) => (
        <React.Fragment key={step.key}>
          {idx > 0 && <span className="m-vb-muted" aria-hidden="true">→</span>}
          <button
            type="button"
            className={`m-vb-step${step.done ? " is-done" : ""}`}
            id={`voice-setup-step-${step.key}`}
            data-done={step.done ? "true" : "false"}
            onClick={() => gotoVoiceGroup(step.tab, step.group, step.target)}
          >
            <span className="m-vb-step-badge" aria-hidden="true">
              {step.done ? <Check size={12} /> : step.num}
            </span>
            <span>{step.label}</span>
          </button>
        </React.Fragment>
      ))}
    </div>
  );
}

/** 服务：配通步骤、运行状态、启停、设备要填的连接地址。 */
export function BuiltinServicePanel({ builtin }) {
  const { status, busy, act } = builtin;
  if (!status) return <p className="m-vb-muted">正在读取内置服务状态…</p>;
  if (status.error) return <Warn tone="error">{status.error}</Warn>;

  const running = Boolean(status.running);
  const modeView = builtinModeView(status);
  const checklist = builtinSetupChecklist("builtin", status);
  const deviceHint = voiceDeviceHint({ mode: "builtin", checklist });
  const cloneNotice = managedCloneLoadNotice(status);
  const latencySummary = voiceLatencySummaryView(status);
  const { sessions, copyOta, stopService } = serviceActions(builtin);
  return (
    <VoiceGroup
      id="builtin-service"
      title="内置语音服务"
      summary={
        latencySummary ? (
          <>
            {`${running ? "运行中" : "未运行"} · ${modeView.text}模式 · ${sessions.length} 台在线 · `}
            <span title={latencySummary.hintText}>{latencySummary.shortText}</span>
          </>
        ) : (
          `${running ? "运行中" : "未运行"} · ${modeView.text}模式 · ${sessions.length} 台在线`
        )
      }
      tone={running ? "ok" : undefined}
      defaultOpen
    >
      {checklist?.visible && <SetupChecklist steps={checklist.steps} />}
      {deviceHint && <Warn tone="info" id="voice-ota-hint">{deviceHint.text}</Warn>}
      {cloneNotice && (
        <Warn tone={cloneNotice.state === "failed" ? "error" : "warn"} id="voice-clone-load-status" role="status">
          {cloneNotice.text}
        </Warn>
      )}
      <div className="m-vb-block" id="voice-builtin-card">
        <div className="m-vb-block-head">
          <h3>运行状态</h3>
          <Pill tone={pillTone(modeView.tone)} className="m-vb-pill-sm" id="voice-builtin-mode" title={modeView.hint}>
            {modeView.text}
          </Pill>
          <Pill tone={running ? "ok" : "neutral"} className="m-vb-pill-sm" id="voice-builtin-state">
            {running ? "运行中" : "未运行"}
          </Pill>
          <span className="m-vb-row m-vb-push">
            {running ? (
              <Button variant="danger" size="sm" disabled={Boolean(busy)} onClick={stopService} id="voice-builtin-stop" icon={<Square size={13} />}>
                停止
              </Button>
            ) : (
              <Button variant="pri" size="sm" disabled={Boolean(busy)} onClick={() => act("启动内置服务", () => voiceApi.builtinStart())} id="voice-builtin-start" icon={<Play size={13} />}>
                启动
              </Button>
            )}
          </span>
        </div>
        <p className="m-vb-muted">
          {modeView.text === "对话" ? "识别、大模型、合成已配齐。" : "模型没配齐，先以回声测试运行；在“模型”标签配齐后自动切换为对话。"}
          {modeView.autostart}
        </p>
        {status.poll_error && <Warn>状态刷新失败（显示的是上次读取的结果）：{status.poll_error}</Warn>}
        {status.last_error && !running && (
          <Warn tone="error" id="voice-builtin-error">
            自动启动失败：{status.last_error}
          </Warn>
        )}
        <div className="m-vb-stack">
          <div className="m-vb-ota-list" data-ota-list="true">
            <div className="m-vb-ota-row" data-ota-row="primary">
              <span>设备 OTA 地址（固定不变）：</span>
              <b className="m-mono m-vb-ota-url" id="voice-builtin-ota">{status.ota_url || "未能获取本机局域网地址"}</b>
              {status.ota_url && (
                <Button size="sm" variant="sec" onClick={() => copyOta(status.ota_url, "设备 OTA 地址")} id="voice-builtin-ota-copy" icon={<Copy size={13} />} title="复制设备 OTA 地址">
                  复制
                </Button>
              )}
              <Button
                size="sm"
                variant="sec"
                onClick={() => gotoVoiceGroup("devices", "device-usb-provision", "xiaozhi-usb-port-select")}
                id="voice-builtin-usb-provision"
                icon={<Usb size={13} />}
                title="跳转到“设备 › USB 一键配网写地址”面板（插 USB 线直写小智 Wi-Fi、OTA 地址与设备密钥）"
              >
                USB 一键配网写地址
              </Button>
            </div>
            {status.ota_ip_url && status.ota_ip_url !== status.ota_url && (
              <div className="m-vb-ota-row" data-ota-row="fallback">
                <span className="m-vb-muted">本机局域网 IP（备用）：</span>
                <span className="m-mono m-vb-ota-url" id="voice-builtin-ota-ip">{status.ota_ip_url}</span>
                <Button size="sm" variant="sec" onClick={() => copyOta(status.ota_ip_url, "本机局域网 OTA 地址")} id="voice-builtin-ota-ip-copy" icon={<Copy size={13} />} title="复制本机局域网 IP 地址">
                  复制 IP
                </Button>
              </div>
            )}
          </div>
          <span className="m-vb-muted">
            在设备配网页面填入上方 <code className="m-mono">moss.local</code> 地址后，换网无需重改；若局域网广播解析不稳定，可改用本机局域网 IP 地址。端口 {status.ws_port} / {status.http_port}，在“高级：端口与常连模式”里修改。
          </span>
        </div>
      </div>
    </VoiceGroup>
  );
}

export function serviceActions({ status, act }) {
  const sessions = Array.isArray(status.sessions) ? status.sessions : [];
  const copyOta = async (url = status.ota_url, label = "设备 OTA 地址") => {
    if (!url) return;
    try {
      await navigator.clipboard.writeText(url);
      await showAlert(`${label}已复制，粘贴到设备配网页面即可`, { title: "已复制", tone: "success" });
    } catch {
      await showAlert("无法访问剪贴板，请手动选中地址复制", { title: "复制失败", tone: "error" });
    }
  };
  const stopService = async () => {
    const online = sessions.length;
    const effect = online > 0 ? `当前 ${online} 台在线设备会被断开，对话立即中断` : "当前没有设备在线";
    const ok = await showConfirm(`${effect}；设备要等服务重新启动后才会自动重连。停止不会删除任何设置。`, {
      title: "停止内置语音服务？",
      tone: "warning",
      danger: true,
      defaultFocus: "cancel",
      confirmText: online > 0 ? `停止并断开 ${online} 台` : "停止服务",
    });
    if (ok) await act("停止内置服务", () => voiceApi.builtinStop());
  };
  return { sessions, copyOta, stopService };
}

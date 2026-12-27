import React from "react";
import { Play } from "lucide-react";
import { Button, Warn } from "../../../ui/index.js";
import { useVoiceLeaveGuard } from "../../../shared/voice/voiceLeave.js";
import { UsbStepBoard } from "./UsbStepBoard.jsx";
import { UsbStepWifi } from "./UsbStepWifi.jsx";
import { UsbStepDone, UsbStepWrite } from "./UsbStepWrite.jsx";
import { useUsbProvision, clearLastWrittenWifiSession } from "./useUsbProvision.js";
import "./usb.css";

export { useUsbProvision, clearLastWrittenWifiSession };

const STEP_LABELS = ["插线读板", "选 Wi-Fi", "填密码写入", "配好报到"];
const STEP_INTROS = [
  "插上 USB 线并读取板子配置（无法自动进下载模式时，按住板子 BOOT 键再点读取）。",
  "选一个 2.4 GHz Wi-Fi，或调整板子里已保存的网络顺序。",
  "填写 Wi-Fi 密码并核对本机语音地址；已存密码不回显，新密码只写入板子。",
  "配置已写入，等待小智重启连网并向 MOSS 报到。",
];

/** 小智 USB 一键配网向导：插线 → 选 Wi-Fi → 填密码 → 配好，一步一屏。 */
export function XiaozhiUsbProvisionCard({ serviceStatus, onSetStatus }) {
  const usb = useUsbProvision({ serviceStatus, onSetStatus });
  const {
    step, setStep, busy, errText, noticeText, inspectData, recognizedXiaozhi,
    startingService, startBuiltinService, checkinView, checkinPolling, cardRef,
  } = usb;

  useVoiceLeaveGuard(busy === "write" ? "小智正在写入，请等写入和校验完成。"
    : checkinPolling ? "正在等这台小智报到，最长需要 20 秒。" : "", true);

  const serviceStopped = serviceStatus?.running === false;
  const stepLocked = busy === "inspect" || busy === "write";
  const canOpenStep = (idx) => {
    if (stepLocked) return false;
    if (idx === 0) return true;
    if (idx === 1 || idx === 2) return Boolean(inspectData && recognizedXiaozhi);
    return Boolean(checkinView || step === 3);
  };

  return (
    <div className="m-usb" id="xiaozhi-usb-card" ref={cardRef} tabIndex={-1} data-usb-step={step}>
      <div className="m-usb-header">
        <div className="m-usb-step-nav" role="tablist" aria-label="配网步骤">
          {STEP_LABELS.map((label, idx) => (
            <button
              key={label}
              type="button"
              role="tab"
              id={`xiaozhi-usb-step-${idx}`}
              aria-selected={step === idx}
              disabled={!canOpenStep(idx)}
              className={`m-usb-step-pill${step === idx ? " is-active" : idx < step ? " is-done" : ""}`}
              onClick={() => setStep(idx)}
            >
              <span className="m-usb-step-num m-num" aria-hidden="true">{idx + 1}</span>
              <span>{label}</span>
            </button>
          ))}
        </div>
        <p className="m-usb-intro">{STEP_INTROS[step] || STEP_INTROS[0]}</p>
      </div>

      {serviceStopped && (
        <Warn
          id="xiaozhi-usb-service-stopped"
          role="status"
          action={
            <Button
              size="sm"
              variant="pri"
              id="xiaozhi-usb-start-service"
              busy={startingService}
              icon={<Play size={13} aria-hidden="true" />}
              onClick={startBuiltinService}
            >
              {startingService ? "启动中…" : "启动内置服务"}
            </Button>
          }
        >
          MOSS 内置语音服务还没启动，现在写入后小智开机连不上 MOSS。
        </Warn>
      )}

      {errText && <Warn tone="error" role="alert">{errText}</Warn>}
      {noticeText && step !== 3 && <Warn tone="info" role="status">{noticeText}</Warn>}

      {step === 0 && <UsbStepBoard usb={usb} />}
      {step === 1 && <UsbStepWifi usb={usb} />}
      {step === 2 && <UsbStepWrite usb={usb} serviceStatus={serviceStatus} />}
      {step === 3 && <UsbStepDone usb={usb} />}
    </div>
  );
}

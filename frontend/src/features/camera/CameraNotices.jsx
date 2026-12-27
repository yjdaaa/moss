import React from "react";
import { AlertTriangle, Sparkles, X } from "lucide-react";
import { requestVoiceGoto } from "../../shared/lib/voiceRoutePaths.js";

export function CameraNotices({
  isXiaozhiSource,
  xiaozhi,
  onNavigate,
  setActionError,
  isUsbSource,
  usb,
  displayError,
  isMjpegSource,
  mjpeg,
  mjpegCaps,
  mjpegCorrupted,
  mjpegDirty,
  disabledHint,
  handleDismissError,
}) {
  return (
    <>
      {isXiaozhiSource && xiaozhi.isOfficialMode && (
    <section className="camera-banner" role="status" id="camera-official-banner">
      <div className="camera-banner-text">
        <AlertTriangle size={16} aria-hidden="true" />
        <span>当前运行方式是「官方小智」，无法查看小智抓拍画面；切到「MOSS 内置服务」后可用，本机 USB 摄像头不受影响。</span>
      </div>
      {onNavigate && (
        <button
          type="button"
          className="btn btn-hud-primary"
          id="camera-switch-builtin-btn"
          onClick={() => {
            requestVoiceGoto({ tab: "service" });
          }}
        >
          前往语音中心切换
        </button>
      )}
    </section>
      )}

      {isXiaozhiSource && !xiaozhi.isOfficialMode && !xiaozhi.view.running && xiaozhi.builtinStatus && (
    <section className="camera-banner" role="status" id="camera-stopped-banner">
      <div className="camera-banner-text">
        <AlertTriangle size={16} aria-hidden="true" />
        <span>内置语音服务没有运行，小智设备连不上本机，所以看不到画面。</span>
      </div>
      <button
        type="button"
        className="btn btn-hud-primary"
        id="camera-start-builtin-btn"
        disabled={xiaozhi.startingServer}
        onClick={() => {
          setActionError("");
          void xiaozhi.startBuiltin();
        }}
      >
        {xiaozhi.startingServer ? "正在启动…" : "启动内置语音服务"}
      </button>
    </section>
      )}

      {isXiaozhiSource && !xiaozhi.isOfficialMode && xiaozhi.view.pendingCount > 0 && (
    <section className="camera-banner camera-banner--info" role="status">
      <div className="camera-banner-text">
        <Sparkles size={16} aria-hidden="true" />
        <span>有 {xiaozhi.view.pendingCount} 台新的小智设备在等你允许，允许后才能看它的摄像头。</span>
      </div>
      {onNavigate && (
        <button
          type="button"
          className="m-btn m-btn-sec"
          onClick={() => {
            requestVoiceGoto({ tab: "devices", group: "builtin-devices" });
          }}
        >
          去允许设备
        </button>
      )}
    </section>
      )}
      {isUsbSource && usb.notice && !displayError && (
        <p className="camera-hint camera-hint--info" id="camera-usb-notice">
          {usb.notice}
        </p>
      )}
      {isMjpegSource && mjpeg.notice && !displayError && (
        <p className="camera-hint camera-hint--info" id="camera-mjpeg-notice">
          {mjpeg.notice}
        </p>
      )}
      {isMjpegSource && mjpegCaps.canConfigure && mjpegCorrupted && !displayError && (
        <p className="camera-hint camera-hint--warn" id="camera-mjpeg-corrupt-hint">
          {mjpeg.settings?.warning || "已保存的局域网摄像头配置或凭据已损坏，请重新保存或点击「清除配置」。"}
        </p>
      )}
      {isMjpegSource && mjpegCaps.canConfigure && mjpegDirty && !displayError && (
        <p className="camera-hint camera-hint--warn" id="camera-mjpeg-dirty-hint">
          局域网视频设置已修改，请先点击左侧「保存摄像头设置」后再连接。
        </p>
      )}
      {isXiaozhiSource && disabledHint && Boolean(xiaozhi.frame?.data_url) && !xiaozhi.isOfficialMode && xiaozhi.view.running && (
        <p className="camera-hint camera-hint--warn" id="camera-disabled-reason">
          {disabledHint}
        </p>
      )}
      {isXiaozhiSource && xiaozhi.autoRefresh && xiaozhi.autoGate.pausedReason && (
        <p className="camera-hint camera-hint--info" id="camera-auto-paused-reason">
          {xiaozhi.autoGate.pausedReason}
        </p>
      )}
      {displayError && (
        <div className="camera-error" role="alert" id="camera-error-box">
          <div className="camera-error-body">
            <AlertTriangle size={15} aria-hidden="true" />
            <span>{displayError}</span>
          </div>
          <button
            type="button"
            className="camera-error-dismiss"
            id="camera-error-dismiss"
            aria-label="关闭错误提示"
            title="关闭错误提示"
            onClick={handleDismissError}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      )}
      {isXiaozhiSource && xiaozhi.frame?.source === "voice" && (xiaozhi.frame.question || xiaozhi.frame.summary) && (
        <div className="camera-voice-qa" id="camera-voice-qa">
          {xiaozhi.frame.question && (
            <div className="camera-qa-row">
              <span className="camera-qa-label">语音提问</span>
              <p>{xiaozhi.frame.question}</p>
            </div>
          )}
          {xiaozhi.frame.summary && (
            <div className="camera-qa-row">
              <span className="camera-qa-label">视觉回答</span>
              <p>{xiaozhi.frame.summary}</p>
            </div>
          )}
        </div>
      )}
    </>
  );
}

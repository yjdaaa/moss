import React from "react";
import { X } from "lucide-react";
import { Button, CardBlock, Group, IconButton, Warn } from "../../ui/index.js";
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
  const hasXiaozhiFrame = Boolean(xiaozhi.frame?.data_url);
  // 空画面时官方小智模式 / 内置未启动提示已直接合并进空画面，仅在仍有画面时兜底显示
  const showOfficial = isXiaozhiSource && hasXiaozhiFrame && xiaozhi.isOfficialMode;
  const showStopped = isXiaozhiSource && hasXiaozhiFrame && !xiaozhi.isOfficialMode && !xiaozhi.view.running && xiaozhi.builtinStatus;
  const showPending = isXiaozhiSource && !xiaozhi.isOfficialMode && xiaozhi.view.pendingCount > 0;
  const showUsbNotice = isUsbSource && usb.notice && !displayError;
  const showMjpegNotice = isMjpegSource && mjpeg.notice && !displayError;
  const showMjpegCorrupt = isMjpegSource && mjpegCaps.canConfigure && mjpegCorrupted && !displayError;
  const showMjpegDirty = isMjpegSource && mjpegCaps.canConfigure && mjpegDirty && !displayError;
  const showDisabledHint = isXiaozhiSource && disabledHint && Boolean(xiaozhi.frame?.data_url) && !xiaozhi.isOfficialMode && xiaozhi.view.running;
  const showAutoPaused = isXiaozhiSource && xiaozhi.autoRefresh && xiaozhi.autoGate.pausedReason;
  const showVoiceQa = isXiaozhiSource && xiaozhi.frame?.source === "voice" && (xiaozhi.frame.question || xiaozhi.frame.summary);

  if (
    !showOfficial && !showStopped && !showPending && !showUsbNotice && !showMjpegNotice
    && !showMjpegCorrupt && !showMjpegDirty && !showDisabledHint && !showAutoPaused
    && !displayError && !showVoiceQa
  ) {
    return null;
  }

  return (
    <div className="m-camera-notices">
      {showOfficial ? (
        <Warn
          tone="warn"
          id="camera-official-banner"
          action={onNavigate ? (
            <Button
              size="sm"
              variant="pri"
              id="camera-switch-builtin-btn"
              onClick={() => requestVoiceGoto({ tab: "service" })}
            >
              前往切换
            </Button>
          ) : null}
        >
          当前运行方式是「官方小智」，无法查看小智抓拍画面；切到「MOSS 内置服务」后可用，本机 USB 摄像头不受影响。
        </Warn>
      ) : null}

      {showStopped ? (
        <Warn
          tone="warn"
          id="camera-stopped-banner"
          action={(
            <Button
              size="sm"
              variant="pri"
              id="camera-start-builtin-btn"
              busy={xiaozhi.startingServer}
              onClick={() => {
                setActionError("");
                void xiaozhi.startBuiltin();
              }}
            >
              启动内置语音服务
            </Button>
          )}
        >
          内置语音服务没有运行，小智设备连不上本机，所以看不到画面。
        </Warn>
      ) : null}

      {showPending ? (
        <Warn
          tone="info"
          action={onNavigate ? (
            <Button
              size="sm"
              variant="sec"
              onClick={() => requestVoiceGoto({ tab: "devices", group: "builtin-devices" })}
            >
              去允许设备
            </Button>
          ) : null}
        >
          有 {xiaozhi.view.pendingCount} 台新的小智设备在等你允许，允许后才能看它的摄像头。
        </Warn>
      ) : null}

      {showUsbNotice ? (
        <Warn tone="info" id="camera-usb-notice">{usb.notice}</Warn>
      ) : null}

      {showMjpegNotice ? (
        <Warn tone="info" id="camera-mjpeg-notice">{mjpeg.notice}</Warn>
      ) : null}

      {showMjpegCorrupt ? (
        <Warn tone="warn" id="camera-mjpeg-corrupt-hint">
          {mjpeg.settings?.warning || "已保存的网络摄像头配置或凭据已损坏，请重新保存或点击「清除配置」。"}
        </Warn>
      ) : null}

      {showMjpegDirty ? (
        <Warn tone="warn" id="camera-mjpeg-dirty-hint">
          网络摄像头设置已修改，请先点击「保存摄像头设置」后再连接。
        </Warn>
      ) : null}

      {showDisabledHint ? (
        <Warn tone="warn" id="camera-disabled-reason">{disabledHint}</Warn>
      ) : null}

      {showAutoPaused ? (
        <Warn tone="info" id="camera-auto-paused-reason">{xiaozhi.autoGate.pausedReason}</Warn>
      ) : null}

      {displayError ? (
        <Warn
          tone="error"
          id="camera-error-box"
          action={(
            <IconButton
              size="sm"
              id="camera-error-dismiss"
              label="关闭错误提示"
              onClick={handleDismissError}
            >
              <X aria-hidden="true" />
            </IconButton>
          )}
        >
          {displayError}
        </Warn>
      ) : null}

      {showVoiceQa ? (
        <Group id="camera-voice-qa">
          <CardBlock className="m-camera-qa">
            {xiaozhi.frame.question ? (
              <div className="m-camera-qa-row">
                <span className="m-camera-qa-label">语音提问</span>
                <p>{xiaozhi.frame.question}</p>
              </div>
            ) : null}
            {xiaozhi.frame.summary ? (
              <div className="m-camera-qa-row">
                <span className="m-camera-qa-label">视觉回答</span>
                <p>{xiaozhi.frame.summary}</p>
              </div>
            ) : null}
          </CardBlock>
        </Group>
      ) : null}
    </div>
  );
}

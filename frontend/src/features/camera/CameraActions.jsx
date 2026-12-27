import React from "react";
import { RefreshCw, Square, Play, X, Camera, Pause, Crosshair, ZoomOut, ZoomIn, Download, ImagePlus, Trash2 } from "lucide-react";

export function CameraActions({
  isUsbSource,
  usb,
  isMjpegSource,
  mjpegBusy,
  mjpegCanConnect,
  mjpeg,
  mjpegCaps,
  mjpegDirty,
  xiaozhi,
  effectiveCanCapture,
  setActionError,
  disabledHint,
  overlayMode,
  cycleOverlayMode,
  OVERLAY_LABELS,
  hasExportableFrame,
  zoomState,
  ZOOM_MIN,
  adjustZoom,
  ZOOM_STEP,
  resetZoom,
  ZOOM_MAX,
  savingFrame,
  handleDownloadFrame,
  isXiaozhiSource,
  onNavigate,
  handleOfferDrawReference,
}) {
  return (
      <div className="m-camera-toolbar" role="toolbar" aria-label="画面控制">
        <div className="m-camera-toolbar-main">
          {isUsbSource ? (
            <button
              type="button"
              className={`m-btn ${usb.isLive || usb.isStarting ? "m-btn-sec" : "m-btn-pri"} camera-capture-btn`}
              id="camera-usb-toggle-btn"
              aria-pressed={usb.isLive || usb.isStarting}
              disabled={!usb.support.supported}
              onClick={() => {
                if (usb.isLive || usb.isStarting) usb.stop();
                else void usb.start();
              }}
              title={
                !usb.support.supported
                  ? usb.support.reason
                  : usb.isStarting
                    ? "取消正在打开的摄像头预览"
                    : usb.isLive
                      ? "停止本机摄像头预览并释放设备"
                      : "打开本机 USB 摄像头实时预览"
              }
            >
              {usb.isStarting ? (
                <>
                  <RefreshCw size={15} className="spin" aria-hidden="true" />
                  <span>取消打开</span>
                </>
              ) : usb.isLive ? (
                <>
                  <Square size={14} aria-hidden="true" />
                  <span>停止预览</span>
                </>
              ) : (
                <>
                  <Play size={15} aria-hidden="true" />
                  <span>开始预览</span>
                </>
              )}
            </button>
          ) : isMjpegSource ? (
            <button
              type="button"
              className={`m-btn ${mjpegBusy ? "m-btn-sec" : "m-btn-pri"} camera-capture-btn`}
              id="camera-mjpeg-toggle-btn"
              aria-pressed={mjpegBusy}
              disabled={!mjpegBusy && !mjpegCanConnect}
              onClick={() => {
                if (mjpegBusy) mjpeg.stop();
                else void mjpeg.connect();
              }}
              title={
                mjpeg.isConnecting
                  ? "取消正在建立的局域网视频连接"
                  : mjpeg.isStreaming
                    ? (mjpegCaps.canWatchShare ? "断开观看电脑分享画面" : "断开局域网视频并释放摄像头连接")
                    : !mjpegCanConnect
                      ? (mjpegDirty ? "地址或凭据有未保存改动，请先点击左侧「保存摄像头设置」" : "请先在左侧填写并保存局域网视频地址")
                      : mjpegCaps.canWatchShare
                        ? "观看电脑端当前分享的局域网视频流"
                        : "连接已保存的局域网 MJPEG 视频流"
              }
            >
              {mjpeg.isConnecting ? (
                <>
                  <RefreshCw size={15} className="spin" aria-hidden="true" />
                  <span>取消连接</span>
                </>
              ) : mjpeg.isReconnecting ? (
                <>
                  <Square size={14} aria-hidden="true" />
                  <span>取消重连</span>
                </>
              ) : mjpeg.isStreaming ? (
                <>
                  <Square size={14} aria-hidden="true" />
                  <span>{mjpegCaps.canWatchShare ? "断开观看" : "断开"}</span>
                </>
              ) : (
                <>
                  <Play size={15} aria-hidden="true" />
                  <span>
                    {mjpegCaps.canWatchShare
                      ? (mjpeg.isInterrupted ? "重新观看" : "观看分享")
                      : (mjpeg.isInterrupted ? "重新连接" : "连接")}
                  </span>
                </>
              )}
            </button>
          ) : (
            <>
              <button
                type="button"
                className={`m-btn ${xiaozhi.isWaitingFrame ? "m-btn-sec" : "m-btn-pri"} camera-capture-btn`}
                id="camera-capture-btn"
                disabled={!xiaozhi.isWaitingFrame && !effectiveCanCapture}
                onClick={() => {
                  setActionError("");
                  if (xiaozhi.isWaitingFrame) void xiaozhi.clearFrame();
                  else void xiaozhi.triggerCapture({ silent: false });
                }}
                title={
                  xiaozhi.isWaitingFrame
                    ? "取消当前等待中的抓拍请求并清除未完成票据"
                    : !effectiveCanCapture
                      ? disabledHint || "请先选择在线且支持拍照的小智设备"
                      : xiaozhi.captureState.hasCameraTool === null
                        ? "正在同步设备能力清单；点击抓拍会自动触发同步并拍照"
                        : "让小智拍一张当前画面"
                }
              >
                {xiaozhi.isWaitingFrame ? (
                  <>
                    <X size={15} aria-hidden="true" />
                    <span>取消等待</span>
                  </>
                ) : (
                  <>
                    <Camera size={15} aria-hidden="true" />
                    <span>抓拍</span>
                  </>
                )}
              </button>
              <button
                type="button"
                className={`m-btn ${xiaozhi.autoRefresh ? "m-btn-pri" : "m-btn-sec"} camera-auto-btn`}
                id="camera-auto-toggle"
                aria-pressed={xiaozhi.autoRefresh}
                disabled={!effectiveCanCapture && !xiaozhi.autoRefresh}
                onClick={() => {
                  if (!xiaozhi.autoRefresh) setActionError("");
                  xiaozhi.toggleAuto();
                }}
                title={
                  !effectiveCanCapture && !xiaozhi.autoRefresh
                    ? disabledHint || "请先选择在线且支持拍照的小智设备"
                    : "上一张传回后自动续拍；你和小智说话时会自动暂停"
                }
              >
                {xiaozhi.autoRefresh ? <Pause size={14} aria-hidden="true" /> : <Play size={14} aria-hidden="true" />}
                <span>{xiaozhi.autoRefresh ? "停止连续刷新" : "连续刷新"}</span>
              </button>
            </>
          )}
        </div>
        <div className="m-camera-toolbar-tools">
          <button
            type="button"
            className={`m-btn m-btn-sec camera-tool-chip${overlayMode !== "off" ? " is-on" : ""}`}
            id="camera-overlay-btn"
            aria-pressed={overlayMode !== "off"}
            aria-label="切换辅助线"
            title="切换预览框辅助线（关 / 十字线 / 九宫格；基于预览框叠加，不影响保存与垫图）"
            onClick={cycleOverlayMode}
          >
            <Crosshair size={14} aria-hidden="true" />
            <span>{OVERLAY_LABELS[overlayMode]}</span>
          </button>
          <button
            type="button"
            className="m-btn m-btn-sec"
            id="camera-zoom-out"
            aria-label="缩小预览"
            title="缩小预览（滚轮也可缩放）"
            disabled={!hasExportableFrame || zoomState.scale <= ZOOM_MIN}
            onClick={() => adjustZoom(-ZOOM_STEP)}
          >
            <ZoomOut size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="m-btn m-btn-sec camera-tool-chip camera-zoom-chip"
            id="camera-zoom-reset"
            aria-label="重置预览缩放"
            title="双击画面或点击此处重置为 100%"
            disabled={!hasExportableFrame || zoomState.scale === ZOOM_MIN}
            onClick={resetZoom}
          >
            <span>{Math.round(zoomState.scale * 100)}%</span>
          </button>
          <button
            type="button"
            className="m-btn m-btn-sec"
            id="camera-zoom-in"
            aria-label="放大预览"
            title="放大预览（最高 400%，放大后可拖动画面；不影响保存与垫图）"
            disabled={!hasExportableFrame || zoomState.scale >= ZOOM_MAX}
            onClick={() => adjustZoom(ZOOM_STEP)}
          >
            <ZoomIn size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="m-btn m-btn-sec camera-tool-chip"
            id="camera-download-btn"
            aria-label="保存图片"
            title={
              !hasExportableFrame
                ? (isUsbSource ? "请先开始预览" : isMjpegSource ? "请先连接视频流" : "请先抓拍一张画面")
                : "保存当前画面为 PNG（含当前镜像与旋转方向）"
            }
            disabled={!hasExportableFrame || savingFrame}
            onClick={() => void handleDownloadFrame()}
          >
            <Download size={14} aria-hidden="true" />
            <span>{isXiaozhiSource ? "保存图片" : "拍照保存"}</span>
          </button>
          {onNavigate && (
            <button
              type="button"
              className="m-btn m-btn-sec camera-tool-chip"
              id="camera-to-draw-btn"
              aria-label="设为画板参考底图"
              title={
                !hasExportableFrame
                  ? (isUsbSource ? "请先开始预览，再垫入创作画板作摆位参考" : isMjpegSource ? "请先连接视频流，再垫入创作画板作摆位参考" : "请先抓拍一张画面，再垫入创作画板作摆位参考")
                  : (isUsbSource || isMjpegSource)
                    ? "设为创作画板的临时参考底图（不参与雕刻、不自动存盘；开刻前用“走边框”核对）"
                    : "设为创作画板的参考底图（只作摆位参考、不参与雕刻；照片未与激光平台标定，开刻前用“走边框”核对）"
              }
              disabled={!hasExportableFrame || savingFrame}
              onClick={() => void handleOfferDrawReference()}
            >
              <ImagePlus size={14} aria-hidden="true" />
              <span>放进画板</span>
            </button>
          )}
          {isXiaozhiSource && (
            <button
              type="button"
              className="m-btn m-btn-sec"
              id="camera-clear-btn"
              aria-label="清空画面"
              title={!xiaozhi.frame ? "当前没有画面需要清空" : "清空画面"}
              disabled={!xiaozhi.frame}
              onClick={() => {
                setActionError("");
                void xiaozhi.clearFrame();
              }}
            >
              <Trash2 size={14} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>
  );
}

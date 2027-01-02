import React from "react";
import {
  Camera,
  Crosshair,
  Download,
  ImagePlus,
  Pause,
  Play,
  Square,
  Trash2,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { Button, IconButton } from "../../ui/index.js";

/** 有实时画面或抓拍画面时才显示的底部操作栏；无画面时不渲染用不了的放大、拍照等按钮。 */
export function CameraActions({
  isUsbSource,
  usb,
  isMjpegSource,
  mjpeg,
  mjpegCaps,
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
  if (!hasExportableFrame) return null;

  return (
    <div className="m-camera-toolbar" role="toolbar" aria-label="画面控制">
      <div className="m-camera-toolbar-group">
        {isUsbSource ? (
          <Button
            size="sm"
            variant="sec"
            id="camera-usb-toggle-btn"
            aria-pressed="true"
            icon={<Square aria-hidden="true" />}
            onClick={() => usb.stop()}
            title="停止本机摄像头预览并释放设备"
          >
            停止预览
          </Button>
        ) : isMjpegSource ? (
          <Button
            size="sm"
            variant="sec"
            id="camera-mjpeg-toggle-btn"
            aria-pressed="true"
            icon={<Square aria-hidden="true" />}
            onClick={() => mjpeg.stop()}
            title={mjpegCaps.canWatchShare ? "断开观看电脑分享画面" : "断开网络摄像头并释放连接"}
          >
            {mjpegCaps.canWatchShare ? "断开观看" : "断开"}
          </Button>
        ) : (
          <>
            <Button
              size="sm"
              variant={xiaozhi.isWaitingFrame ? "sec" : "pri"}
              id="camera-capture-btn"
              disabled={!xiaozhi.isWaitingFrame && !effectiveCanCapture}
              icon={xiaozhi.isWaitingFrame ? <X aria-hidden="true" /> : <Camera aria-hidden="true" />}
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
                    : "让小智拍一张当前画面"
              }
            >
              {xiaozhi.isWaitingFrame ? "取消等待" : "抓拍"}
            </Button>
            <Button
              size="sm"
              variant={xiaozhi.autoRefresh ? "pri" : "sec"}
              id="camera-auto-toggle"
              aria-pressed={xiaozhi.autoRefresh}
              disabled={!effectiveCanCapture && !xiaozhi.autoRefresh}
              icon={xiaozhi.autoRefresh ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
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
              {xiaozhi.autoRefresh ? "停止连续刷新" : "连续刷新"}
            </Button>
          </>
        )}
      </div>

      <div className="m-camera-toolbar-group">
        <Button
          size="sm"
          variant={overlayMode !== "off" ? "pri" : "sec"}
          id="camera-overlay-btn"
          aria-pressed={overlayMode !== "off"}
          aria-label="切换辅助线"
          icon={<Crosshair aria-hidden="true" />}
          title="切换预览框辅助线（关 / 十字线 / 九宫格；不影响保存与垫图）"
          onClick={cycleOverlayMode}
        >
          {OVERLAY_LABELS[overlayMode]}
        </Button>

        <span className="m-camera-zoom-group">
          <IconButton
            size="sm"
            id="camera-zoom-out"
            label="缩小预览"
            title="缩小预览（滚轮也可缩放）"
            disabled={zoomState.scale <= ZOOM_MIN}
            onClick={() => adjustZoom(-ZOOM_STEP)}
          >
            <ZoomOut aria-hidden="true" />
          </IconButton>

          <Button
            size="sm"
            variant="sec"
            id="camera-zoom-reset"
            aria-label="重置预览缩放"
            title="双击画面或点击此处重置为 100%"
            disabled={zoomState.scale === ZOOM_MIN}
            onClick={resetZoom}
          >
            <span className="m-num">{Math.round(zoomState.scale * 100)}%</span>
          </Button>

          <IconButton
            size="sm"
            id="camera-zoom-in"
            label="放大预览"
            title="放大预览（最高 400%，放大后可拖动画面；不影响保存与垫图）"
            disabled={zoomState.scale >= ZOOM_MAX}
            onClick={() => adjustZoom(ZOOM_STEP)}
          >
            <ZoomIn aria-hidden="true" />
          </IconButton>
        </span>

        <Button
          size="sm"
          variant="sec"
          id="camera-download-btn"
          aria-label="保存图片"
          icon={<Download aria-hidden="true" />}
          title="保存当前画面为 PNG（含当前镜像与旋转方向）"
          disabled={savingFrame}
          onClick={() => void handleDownloadFrame()}
        >
          保存图片
        </Button>

        {onNavigate ? (
          <Button
            size="sm"
            variant="sec"
            id="camera-to-draw-btn"
            aria-label="设为画板参考底图"
            icon={<ImagePlus aria-hidden="true" />}
            title={
              isUsbSource || isMjpegSource
                ? "设为创作画板的临时参考底图（不参与雕刻、不自动存盘；开刻前用“走边框”核对）"
                : "设为创作画板的参考底图（只作摆位参考、不参与雕刻；开刻前用“走边框”核对）"
            }
            disabled={savingFrame}
            onClick={() => void handleOfferDrawReference()}
          >
            放进画板
          </Button>
        ) : null}

        {isXiaozhiSource ? (
          <IconButton
            size="sm"
            id="camera-clear-btn"
            label="清空画面"
            title="清空画面"
            disabled={!xiaozhi.frame}
            onClick={() => {
              setActionError("");
              void xiaozhi.clearFrame();
            }}
          >
            <Trash2 aria-hidden="true" />
          </IconButton>
        ) : null}
      </div>
    </div>
  );
}

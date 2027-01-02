import React, { useState, useRef, useEffect } from "react";
import { Camera, Pause, Play, RefreshCw, Square, Wifi, X } from "lucide-react";
import { Button, Empty, Pill } from "../../ui/index.js";
import { requestVoiceGoto } from "../../shared/lib/voiceRoutePaths.js";

function formatCaptureTime(seconds) {
  if (!seconds) return "—";
  return new Date(seconds * 1000).toLocaleTimeString("zh-CN", {
    hour12: false,
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

/**
 * 画面淡入切换（2026-11-09）：新图先在后台解码好再叠在旧图上淡入，换帧不闪不跳。
 * 最上面一层带 `#camera-frame-img`；淡入结束后只留这一层。
 */
function CameraFrame({ src, alt, transform }) {
  const [layers, setLayers] = useState(() => (src ? [{ src, key: 0 }] : []));
  const keyRef = useRef(0);
  useEffect(() => {
    if (!src) {
      setLayers([]);
      return undefined;
    }
    let cancelled = false;
    const show = () => {
      if (cancelled) return;
      const reducedMotion = Boolean(globalThis.window?.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches);
      setLayers((prev) => {
        if (prev.length && prev[prev.length - 1].src === src) return prev;
        keyRef.current += 1;
        return reducedMotion ? [{ src, key: keyRef.current }] : [...prev.slice(-1), { src, key: keyRef.current }];
      });
    };
    const img = new Image();
    img.src = src;
    if (typeof img.decode === "function") img.decode().then(show, show);
    else show();
    return () => {
      cancelled = true;
    };
  }, [src]);
  if (!layers.length) return null;
  const front = layers[layers.length - 1];
  return (
    <div className="m-camera-frame-stack">
      {layers.map((layer) => {
        const isFront = layer.key === front.key;
        return (
          <img
            key={layer.key}
            id={isFront ? "camera-frame-img" : undefined}
            src={layer.src}
            alt={isFront ? alt : ""}
            aria-hidden={isFront ? undefined : "true"}
            className={`m-camera-frame-img${isFront && layers.length > 1 ? " is-entering" : ""}`}
            style={transform ? { transform } : undefined}
            onAnimationEnd={isFront ? () => setLayers((prev) => prev.slice(-1)) : undefined}
          />
        );
      })}
    </div>
  );
}

export function CameraViewport({
  viewportRef,
  zoomState,
  ZOOM_MIN,
  hasExportableFrame,
  compactEmpty = false,
  isPanning,
  handleViewportPointerDown,
  handleViewportPointerMove,
  handleViewportPointerEnd,
  resetZoom,
  isUsbSource,
  usb,
  imgTransform,
  isMjpegSource,
  isXiaozhiSource,
  mjpeg,
  mjpegBusy,
  mjpegCanConnect,
  mjpegCaps,
  xiaozhi,
  effectiveCanCapture,
  disabledHint,
  onNavigate,
  setActionError,
  TONE_MAP,
  sourceBadge,
  overlayMode,
}) {
  const mjpegActionLabel = mjpeg.isConnecting
    ? "取消连接"
    : mjpeg.isReconnecting
      ? "取消重连"
      : mjpegCaps.canWatchShare
        ? (mjpeg.isInterrupted ? "重新观看" : "观看分享")
        : (mjpeg.isInterrupted ? "重新连接" : "连接");
  const showMjpegEmptyAction = Boolean(mjpegBusy || mjpegCanConnect);
  const showXiaozhiOfficialEmpty = Boolean(isXiaozhiSource && xiaozhi.isOfficialMode);
  const showXiaozhiStoppedEmpty = Boolean(
    isXiaozhiSource && !xiaozhi.isOfficialMode && !xiaozhi.view.running && xiaozhi.builtinStatus,
  );

  return (
    <div
      ref={viewportRef}
      className={`m-camera-viewport${!hasExportableFrame ? " is-empty" : ""}${compactEmpty ? " is-compact" : ""}${zoomState.scale > ZOOM_MIN && hasExportableFrame ? " is-zoomed" : ""}${isPanning ? " is-panning" : ""}`}
      id="camera-viewport"
      onPointerDown={handleViewportPointerDown}
      onPointerMove={handleViewportPointerMove}
      onPointerUp={handleViewportPointerEnd}
      onPointerCancel={handleViewportPointerEnd}
      onLostPointerCapture={handleViewportPointerEnd}
      onDoubleClick={resetZoom}
    >
      {isUsbSource ? (
        <>
          <div
            className="m-camera-pan"
            style={
              zoomState.scale > ZOOM_MIN
                ? { transform: `translate(${zoomState.x}px, ${zoomState.y}px) scale(${zoomState.scale})` }
                : undefined
            }
          >
            <video
              ref={usb.videoRef}
              id="camera-usb-video"
              className="m-camera-frame-img"
              autoPlay
              muted
              playsInline
              hidden={!usb.isLive}
              style={imgTransform ? { transform: imgTransform } : undefined}
              onLoadedMetadata={usb.syncVideoMetadata}
              onResize={usb.syncVideoMetadata}
            />
          </div>
          {!usb.isLive ? (
            <Empty
              id="camera-placeholder"
              icon={<Camera />}
              title={
                usb.isStarting
                  ? "正在打开本机摄像头…"
                  : usb.support.supported
                    ? "还没有画面"
                    : "当前环境不支持本机摄像头"
              }
              detail={
                usb.support.supported
                  ? "插上 USB 摄像头，或用闲置手机当摄像头"
                  : usb.support.reason
              }
              actions={usb.support.supported ? (
                <Button
                  size="sm"
                  variant={usb.isStarting ? "sec" : "pri"}
                  id="camera-usb-toggle-btn"
                  aria-pressed={usb.isStarting}
                  icon={usb.isStarting ? <RefreshCw className="m-spinner-ic" aria-hidden="true" /> : null}
                  onClick={() => {
                    if (usb.isStarting) usb.stop();
                    else void usb.start();
                  }}
                  title={
                    usb.isStarting
                      ? "取消正在打开的摄像头预览"
                      : "打开本机 USB 摄像头实时预览"
                  }
                >
                  {usb.isStarting ? "取消打开" : "打开摄像头"}
                </Button>
              ) : null}
            />
          ) : null}
          {usb.isLive ? (
            <div className="m-camera-overlay m-camera-overlay-top">
              <Pill tone="ok" id="camera-source-pill">本机摄像头</Pill>
              <Pill tone="ok" id="camera-live-pill">
                实时预览中{usb.fps ? ` · ${usb.fps} 帧/秒` : ""}
              </Pill>
            </div>
          ) : null}
          {usb.isLive && (usb.resolution || usb.activeDeviceLabel) ? (
            <div className="m-camera-overlay m-camera-overlay-bottom">
              {usb.resolution ? (
                <span className="m-camera-meta-chip m-num" id="camera-resolution">
                  {usb.resolution.width} × {usb.resolution.height}
                </span>
              ) : null}
              {usb.activeDeviceLabel ? (
                <span className="m-camera-meta-chip" id="camera-usb-device-chip">
                  {usb.activeDeviceLabel}
                </span>
              ) : null}
            </div>
          ) : null}
        </>
      ) : isMjpegSource ? (
        <>
          <div
            className="m-camera-pan"
            style={
              zoomState.scale > ZOOM_MIN
                ? { transform: `translate(${zoomState.x}px, ${zoomState.y}px) scale(${zoomState.scale})` }
                : undefined
            }
          >
            <canvas
              ref={mjpeg.canvasRef}
              id="camera-mjpeg-canvas"
              className="m-camera-frame-img"
              hidden={!(mjpeg.isStreaming && mjpeg.hasFrame)}
              style={imgTransform ? { transform: imgTransform } : undefined}
            />
          </div>
          {!(mjpeg.isStreaming && mjpeg.hasFrame) ? (
            <Empty
              id="camera-placeholder"
              icon={<Wifi />}
              title={
                mjpeg.isConnecting
                  ? "正在连接网络摄像头…"
                  : mjpegCaps.canWatchShare
                    ? "还没有画面"
                    : mjpeg.settings?.configured
                      ? "还没有画面"
                      : "请先在下方保存网络摄像头地址"
              }
              detail={
                mjpegCaps.canWatchShare
                  ? "需电脑端主动开启分享且正在播放，离开页面立即断开。"
                  : "全部流量由 MOSS 本机代理并校验帧格式，切页或收进托盘后自动断开。"
              }
              actions={showMjpegEmptyAction ? (
                <Button
                  size="sm"
                  variant={mjpegBusy ? "sec" : "pri"}
                  id="camera-mjpeg-toggle-btn"
                  aria-pressed={mjpegBusy}
                  icon={
                    mjpeg.isConnecting
                      ? <RefreshCw className="m-spinner-ic" aria-hidden="true" />
                      : mjpeg.isReconnecting
                        ? <Square aria-hidden="true" />
                        : null
                  }
                  onClick={() => {
                    if (mjpegBusy) mjpeg.stop();
                    else void mjpeg.connect();
                  }}
                  title={
                    mjpeg.isConnecting
                      ? "取消正在建立的网络摄像头连接"
                      : mjpegCaps.canWatchShare
                        ? "观看电脑端当前分享的网络摄像头画面"
                        : "连接已保存的网络摄像头"
                  }
                >
                  {mjpegActionLabel}
                </Button>
              ) : null}
            />
          ) : null}
          {mjpeg.isStreaming && mjpeg.hasFrame ? (
            <div className="m-camera-overlay m-camera-overlay-top">
              <Pill tone="ok" id="camera-source-pill">
                {mjpegCaps.canWatchShare ? "电脑分享画面" : "网络摄像头"}
              </Pill>
              <Pill tone="ok" id="camera-live-pill">
                {mjpegCaps.canWatchShare ? "旁观中" : mjpeg.activeShareLan ? "实时流中 · 已分享给手机" : "实时流中"}
                {mjpeg.fps ? ` · ${mjpeg.fps} 帧/秒` : ""}
              </Pill>
            </div>
          ) : null}
          {mjpeg.isStreaming && mjpeg.resolution ? (
            <div className="m-camera-overlay m-camera-overlay-bottom">
              <span className="m-camera-meta-chip m-num" id="camera-resolution">
                {mjpeg.resolution.width} × {mjpeg.resolution.height}
              </span>
            </div>
          ) : null}
        </>
      ) : (
        <>
          {xiaozhi.frame?.data_url ? (
            <div
              className="m-camera-pan"
              style={
                zoomState.scale > ZOOM_MIN
                  ? { transform: `translate(${zoomState.x}px, ${zoomState.y}px) scale(${zoomState.scale})` }
                  : undefined
              }
            >
              <CameraFrame
                src={xiaozhi.frame.data_url}
                alt={`${xiaozhi.activeDevice?.title || "小智设备"} 摄像头画面`}
                transform={imgTransform}
              />
            </div>
          ) : showXiaozhiOfficialEmpty ? (
            <div id="camera-official-banner">
              <Empty
                id="camera-placeholder"
                icon={<Camera />}
                title="当前是官方小智模式"
                detail="当前运行方式是「官方小智」，无法查看小智抓拍画面；切到「MOSS 内置服务」后可用，本机 USB 摄像头不受影响。"
                actions={onNavigate ? (
                  <Button
                    size="sm"
                    variant="pri"
                    id="camera-switch-builtin-btn"
                    onClick={() => requestVoiceGoto({ tab: "service" })}
                  >
                    前往切换
                  </Button>
                ) : null}
              />
            </div>
          ) : showXiaozhiStoppedEmpty ? (
            <div id="camera-stopped-banner">
              <Empty
                id="camera-placeholder"
                icon={<Camera />}
                title="内置语音服务未启动"
                detail="内置语音服务没有运行，小智设备连不上本机，所以看不到画面。"
                actions={(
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
              />
            </div>
          ) : (
            <Empty
              id="camera-placeholder"
              icon={<Camera />}
              title={
                xiaozhi.isWaitingFrame
                  ? "正在等小智拍照并传回画面…"
                  : effectiveCanCapture
                    ? "还没有画面"
                    : "暂无摄像头画面"
              }
              detail={
                effectiveCanCapture
                  ? "画面只在局域网传回本机，不耗模型额度。对小智说「拍一下看看」时照片也会显示在这里。"
                  : disabledHint || "请先连接带摄像头的小智设备（如立创实战派 ESP32-S3）。"
              }
              actions={xiaozhi.isWaitingFrame || effectiveCanCapture ? (
                <>
                  <Button
                    size="sm"
                    variant={xiaozhi.isWaitingFrame ? "sec" : "pri"}
                    id="camera-capture-btn"
                    icon={xiaozhi.isWaitingFrame ? <X aria-hidden="true" /> : <Camera aria-hidden="true" />}
                    onClick={() => {
                      setActionError("");
                      if (xiaozhi.isWaitingFrame) void xiaozhi.clearFrame();
                      else void xiaozhi.triggerCapture({ silent: false });
                    }}
                    title={
                      xiaozhi.isWaitingFrame
                        ? "取消当前等待中的抓拍请求并清除未完成票据"
                        : "让小智拍一张当前画面"
                    }
                  >
                    {xiaozhi.isWaitingFrame ? "取消等待" : "抓拍"}
                  </Button>
                  {effectiveCanCapture || xiaozhi.autoRefresh ? (
                    <Button
                      size="sm"
                      variant={xiaozhi.autoRefresh ? "pri" : "sec"}
                      id="camera-auto-toggle"
                      aria-pressed={xiaozhi.autoRefresh}
                      icon={xiaozhi.autoRefresh ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
                      onClick={() => {
                        if (!xiaozhi.autoRefresh) setActionError("");
                        xiaozhi.toggleAuto();
                      }}
                      title="上一张传回后自动续拍；你和小智说话时会自动暂停"
                    >
                      {xiaozhi.autoRefresh ? "停止连续刷新" : "连续刷新"}
                    </Button>
                  ) : null}
                </>
              ) : null}
            />
          )}
          {(xiaozhi.frame || xiaozhi.autoRefresh) ? (
            <div className="m-camera-overlay m-camera-overlay-top">
              {xiaozhi.frame ? (
                <Pill tone={TONE_MAP[sourceBadge.tone] || "neutral"} id="camera-source-pill">
                  {sourceBadge.label}
                </Pill>
              ) : <span />}
              {xiaozhi.autoRefresh ? (
                <Pill
                  tone="ok"
                  id="camera-live-pill"
                  title="小智固件只有拍照没有视频流：连续刷新是一张接一张抓拍，帧率取决于小智拍照和上传的速度"
                >
                  连续刷新中{xiaozhi.fpsView ? ` · ${xiaozhi.fpsView.text}` : ""}
                </Pill>
              ) : null}
            </div>
          ) : null}
          {xiaozhi.frame ? (
            <div className="m-camera-overlay m-camera-overlay-bottom">
              <span className="m-camera-meta-chip m-num" id="camera-resolution">
                {xiaozhi.frame.width} × {xiaozhi.frame.height}
              </span>
              <span className="m-camera-meta-chip">抓拍于 {formatCaptureTime(xiaozhi.frame.captured_at)}</span>
            </div>
          ) : null}
        </>
      )}
      {overlayMode !== "off" && hasExportableFrame ? (
        <svg
          className="m-camera-guide"
          id="camera-guide-overlay"
          data-mode={overlayMode}
          viewBox="0 0 100 100"
          preserveAspectRatio="none"
          aria-hidden="true"
        >
          {overlayMode === "crosshair" ? (
            <>
              <line x1="50" y1="0" x2="50" y2="100" />
              <line x1="0" y1="50" x2="100" y2="50" />
            </>
          ) : (
            <>
              <line x1="33.33" y1="0" x2="33.33" y2="100" />
              <line x1="66.67" y1="0" x2="66.67" y2="100" />
              <line x1="0" y1="33.33" x2="100" y2="33.33" />
              <line x1="0" y1="66.67" x2="100" y2="66.67" />
            </>
          )}
        </svg>
      ) : null}
    </div>
  );
}

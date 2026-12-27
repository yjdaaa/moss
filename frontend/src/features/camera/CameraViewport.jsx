import React, { useState, useRef, useEffect } from "react";
import { Video, Wifi, Camera } from "lucide-react";
import { formatBytes } from "../../shared/voice/voiceState.js";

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
    <div className="camera-frame-stack">
      {layers.map((layer) => {
        const isFront = layer.key === front.key;
        return (
          <img
            key={layer.key}
            id={isFront ? "camera-frame-img" : undefined}
            src={layer.src}
            alt={isFront ? alt : ""}
            aria-hidden={isFront ? undefined : "true"}
            className={`camera-frame-img${isFront && layers.length > 1 ? " is-entering" : ""}`}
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
  isPanning,
  handleViewportPointerDown,
  handleViewportPointerMove,
  handleViewportPointerEnd,
  resetZoom,
  isUsbSource,
  usb,
  imgTransform,
  isMjpegSource,
  mjpeg,
  mjpegCaps,
  xiaozhi,
  effectiveCanCapture,
  disabledHint,
  TONE_CLASS,
  sourceBadge,
  overlayMode,
}) {
  return (
      <div
        ref={viewportRef}
        className={`camera-viewport${zoomState.scale > ZOOM_MIN && hasExportableFrame ? " is-zoomed" : ""}${isPanning ? " is-panning" : ""}`}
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
              className="camera-stage-pan"
              style={
                zoomState.scale > ZOOM_MIN
                  ? { transform: `translate(${zoomState.x}px, ${zoomState.y}px) scale(${zoomState.scale})` }
                  : undefined
              }
            >
              <video
                ref={usb.videoRef}
                id="camera-usb-video"
                className="camera-frame-img camera-usb-video"
                autoPlay
                muted
                playsInline
                hidden={!usb.isLive}
                style={imgTransform ? { transform: imgTransform } : undefined}
                onLoadedMetadata={usb.syncVideoMetadata}
                onResize={usb.syncVideoMetadata}
              />
            </div>
            {!usb.isLive && (
              <div className="camera-placeholder" id="camera-placeholder">
                <Video size={36} aria-hidden="true" />
                <strong>
                  {usb.isStarting
                    ? "正在打开本机摄像头…"
                    : usb.support.supported
                      ? "还没有画面"
                      : "当前环境不支持本机摄像头"}
                </strong>
                <span>
                  {usb.support.supported
                    ? "插上 USB 摄像头，或用闲置手机提供局域网视频。"
                    : usb.support.reason}
                </span>
              </div>
            )}
            {usb.isLive && (
              <div className="camera-overlay camera-overlay--top">
                <span className="ob-pill ob-pill--ok" id="camera-source-pill">
                  本机摄像头
                </span>
                <span className="ob-pill ob-pill--ok" id="camera-live-pill">
                  实时预览中{usb.fps ? ` · ${usb.fps} 帧/秒` : ""}
                </span>
              </div>
            )}
            {usb.isLive && (usb.resolution || usb.activeDeviceLabel) && (
              <div className="camera-overlay camera-overlay--bottom">
                {usb.resolution && (
                  <span className="camera-meta-chip" id="camera-resolution">
                    {usb.resolution.width} × {usb.resolution.height}
                  </span>
                )}
                {usb.activeDeviceLabel && (
                  <span className="camera-meta-chip" id="camera-usb-device-chip">
                    {usb.activeDeviceLabel}
                  </span>
                )}
              </div>
            )}
          </>
        ) : isMjpegSource ? (
          <>
            <div
              className="camera-stage-pan"
              style={
                zoomState.scale > ZOOM_MIN
                  ? { transform: `translate(${zoomState.x}px, ${zoomState.y}px) scale(${zoomState.scale})` }
                  : undefined
              }
            >
              <canvas
                ref={mjpeg.canvasRef}
                id="camera-mjpeg-canvas"
                className="camera-frame-img camera-usb-video"
                hidden={!(mjpeg.isStreaming && mjpeg.hasFrame)}
                style={imgTransform ? { transform: imgTransform } : undefined}
              />
            </div>
            {!(mjpeg.isStreaming && mjpeg.hasFrame) && (
              <div className="camera-placeholder" id="camera-placeholder">
                <Wifi size={36} aria-hidden="true" />
                <strong>
                  {mjpeg.isConnecting
                    ? "正在连接局域网视频并等待首帧…"
                    : mjpegCaps.canWatchShare
                      ? "点下方「观看分享」查看电脑分享画面"
                      : mjpeg.settings?.configured
                        ? "点下方「连接」查看局域网视频"
                        : "请先在下方保存局域网视频地址"}
                </strong>
                <span>
                  {mjpegCaps.canWatchShare
                    ? "需电脑桌面端主动开启分享且正在播放；打开本页不会自动拉流，离开页面立即断开。"
                    : "全部流量由 MOSS 本机代理并校验帧格式，不放宽浏览器外链权限；切页或收进托盘后自动断流释放摄像头。"}
                </span>
              </div>
            )}
            {mjpeg.isStreaming && mjpeg.hasFrame && (
              <div className="camera-overlay camera-overlay--top">
                <span className="ob-pill ob-pill--ok" id="camera-source-pill">
                  {mjpegCaps.canWatchShare ? "电脑分享画面" : "局域网视频"}
                </span>
                <span className="ob-pill ob-pill--ok" id="camera-live-pill">
                  {mjpegCaps.canWatchShare ? "旁观中" : mjpeg.activeShareLan ? "实时流中 · 已分享给手机" : "实时流中"}
                  {mjpeg.fps ? ` · ${mjpeg.fps} 帧/秒` : ""}
                </span>
              </div>
            )}
            {mjpeg.isStreaming && mjpeg.resolution && (
              <div className="camera-overlay camera-overlay--bottom">
                <span className="camera-meta-chip" id="camera-resolution">
                  {mjpeg.resolution.width} × {mjpeg.resolution.height}
                </span>
              </div>
            )}
          </>
        ) : (
          <>
            {xiaozhi.frame?.data_url ? (
              <div
                className="camera-stage-pan"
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
            ) : (
              <div className="camera-placeholder" id="camera-placeholder">
                <Camera size={36} aria-hidden="true" />
                <strong>
                  {xiaozhi.isWaitingFrame
                    ? "正在等小智拍照并传回画面…"
                    : effectiveCanCapture
                      ? "点下方「抓拍」看当前画面"
                      : "暂无摄像头画面"}
                </strong>
                <span>
                  {effectiveCanCapture
                    ? "画面只在局域网内传回本机，不用模型额度；进入本页不会自动开摄像头。对小智说「拍一下看看」时，照片和回答也会显示在这里。"
                    : disabledHint || "请先连接带摄像头的小智设备（如立创实战派 ESP32-S3）。"}
                </span>
              </div>
            )}
            {(xiaozhi.frame || xiaozhi.autoRefresh) && (
              <div className="camera-overlay camera-overlay--top">
                {xiaozhi.frame ? (
                  <span className={`ob-pill ${TONE_CLASS[sourceBadge.tone] || TONE_CLASS.off}`} id="camera-source-pill">
                    {sourceBadge.label}
                  </span>
                ) : <span />}
                {xiaozhi.autoRefresh && (
                  <span
                    className="ob-pill ob-pill--ok"
                    id="camera-live-pill"
                    title="小智固件只有拍照没有视频流：连续刷新是一张接一张抓拍，帧率取决于小智拍照和上传的速度"
                  >
                    连续刷新中{xiaozhi.fpsView ? ` · ${xiaozhi.fpsView.text}` : ""}
                  </span>
                )}
              </div>
            )}
            {xiaozhi.frame && (
              <div className="camera-overlay camera-overlay--bottom">
                <span className="camera-meta-chip" id="camera-resolution">
                  {xiaozhi.frame.width} × {xiaozhi.frame.height}
                </span>
                <span className="camera-meta-chip">{formatBytes(xiaozhi.frame.size_bytes || 0)}</span>
                <span className="camera-meta-chip">抓拍于 {formatCaptureTime(xiaozhi.frame.captured_at)}</span>
              </div>
            )}
          </>
        )}
        {overlayMode !== "off" && (
          <svg
            className="camera-guide-overlay"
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
        )}
      </div>
  );
}

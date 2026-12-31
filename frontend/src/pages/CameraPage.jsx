import { useNetworkCameraForm } from "../features/camera/useNetworkCameraForm.js";
import React, { useMemo, useState, useRef, useEffect, useCallback } from "react";
import { CAMERA_VIEW_PREFS_V2_KEY, normalizeSourceViewPrefs, CAMERA_SOURCE_USB, CAMERA_SOURCE_MJPEG, CAMERA_SOURCE_XIAOZHI, mjpegCapabilitiesView, availableCameraSources, resolveInitialCameraSource, cameraDownloadFilename, cameraFrameSourceView, cameraTransformValue } from "../features/camera/cameraState.js";
import { Video, Wifi, Camera } from "lucide-react";
import { useUsbCamera } from "../features/camera/useUsbCamera.js";
import { useMjpegCamera } from "../features/camera/useMjpegCamera.js";
import { useXiaozhiCapture } from "../features/camera/useXiaozhiCapture.js";
import { useVoiceCameraAccess } from "../features/camera/useVoiceCameraAccess.js";
import { useVoiceUsbWatch } from "../features/camera/useVoiceUsbWatch.js";
import { exportVideoFramePng, exportBlobFramePng, exportImageFramePng, captureVideoReferenceDataUrl, captureBlobReferenceDataUrl } from "../features/camera/cameraFrame.js";
import { exportFile } from "../shared/lib/saveFile.js";
import { voiceErrorText, voiceUsbBound } from "../shared/voice/voiceState.js";
import { offerDrawReference } from "../shared/engrave/drawReference.js";
import { VoiceCameraSwitch, VoiceCameraPreferences } from "../features/camera/VoiceCameraAccess.jsx";
import { Group, LinkButton, Row, SplitPaneHeader, Switch } from "../ui/index.js";
import { CameraViewport } from "../features/camera/CameraViewport.jsx";
import { CameraActions } from "../features/camera/CameraActions.jsx";
import { CameraNotices } from "../features/camera/CameraNotices.jsx";
import { CameraSources } from "../features/camera/CameraSources.jsx";
import "../features/camera/camera.css";

const LEGACY_VIEW_PREFS_KEY = "moss_camera_view_prefs";
const SOURCE_PREF_KEY = "moss_camera_source_v1";
const DEFAULT_VIEW_PREFS = Object.freeze({ mirror: false, flip180: false });
const OVERLAY_MODES = ["off", "crosshair", "grid"];
const OVERLAY_LABELS = { off: "辅助线", crosshair: "十字线", grid: "九宫格" };
const ZOOM_MIN = 1;
const ZOOM_MAX = 4;
const ZOOM_STEP = 0.25;
const DEFAULT_ZOOM_STATE = Object.freeze({ scale: 1, x: 0, y: 0 });
const TONE_MAP = {
  ok: "ok",
  info: "neutral",
  warn: "warn",
  bad: "bad",
  off: "neutral",
};

function readAllViewPrefs() {
  try {
    const rawV2 = globalThis.localStorage?.getItem(CAMERA_VIEW_PREFS_V2_KEY);
    const rawLegacy = globalThis.localStorage?.getItem(LEGACY_VIEW_PREFS_KEY);
    return normalizeSourceViewPrefs(
      rawV2 ? JSON.parse(rawV2) : null,
      rawLegacy ? JSON.parse(rawLegacy) : null,
    );
  } catch {
    return normalizeSourceViewPrefs(null, null);
  }
}

function writeAllViewPrefs(next) {
  try {
    globalThis.localStorage?.setItem(CAMERA_VIEW_PREFS_V2_KEY, JSON.stringify(next));
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

function readSavedSource() {
  try {
    const raw = globalThis.localStorage?.getItem(SOURCE_PREF_KEY);
    return raw === CAMERA_SOURCE_USB || raw === CAMERA_SOURCE_MJPEG || raw === CAMERA_SOURCE_XIAOZHI
      ? raw
      : "";
  } catch {
    return "";
  }
}

function writeSavedSource(next) {
  try {
    globalThis.localStorage?.setItem(SOURCE_PREF_KEY, next);
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

const SOURCE_TAB_META = {
  [CAMERA_SOURCE_USB]: {
    id: "camera-source-usb",
    panelId: "camera-source-panel-usb",
    label: "本机摄像头",
    Icon: Video,
  },
  [CAMERA_SOURCE_MJPEG]: {
    id: "camera-source-mjpeg",
    panelId: "camera-source-panel-mjpeg",
    label: "手机 / 网络",
    Icon: Wifi,
  },
  [CAMERA_SOURCE_XIAOZHI]: {
    id: "camera-source-xiaozhi",
    panelId: "camera-source-panel-xiaozhi",
    label: "小智抓拍",
    Icon: Camera,
  },
};

export function CameraPage({
  onNavigate,
  onBack,
  phone = false,
  embedded = false,
  onLiveChange = null,
  voiceMode = null,
  isDesktop = undefined,
  hasXiaozhi = true,
  isRemote = false,
  isAndroid = false,
}) {
  const effectiveDesktop = isDesktop === undefined ? Boolean(hasXiaozhi && !isRemote) : Boolean(isDesktop && !isRemote);
  const effectiveHasXiaozhi = Boolean(hasXiaozhi && !isRemote);
  const usbTabAvailable = effectiveDesktop || (!isRemote && !isAndroid);
  const mjpegCaps = useMemo(
    () => mjpegCapabilitiesView({ desktop: effectiveDesktop, remote: isRemote }),
    [effectiveDesktop, isRemote],
  );
  const availableSources = useMemo(
    () =>
      availableCameraSources({
        usbSupported: usbTabAvailable,
        mjpegAvailable: mjpegCaps.available,
        hasXiaozhi: effectiveHasXiaozhi,
      }),
    [usbTabAvailable, mjpegCaps.available, effectiveHasXiaozhi],
  );
  const showSourceTabs = availableSources.length > 1;

  const [source, setSource] = useState(() =>
    resolveInitialCameraSource({
      savedSource: readSavedSource(),
      hasXiaozhi: effectiveHasXiaozhi,
      usbSupported: usbTabAvailable,
      mjpegAvailable: mjpegCaps.available,
    }),
  );
  const effectiveSource = availableSources.includes(source)
    ? source
    : (availableSources[0] || CAMERA_SOURCE_USB);
  const isUsbSource = effectiveSource === CAMERA_SOURCE_USB;
  const isMjpegSource = effectiveSource === CAMERA_SOURCE_MJPEG;
  const isXiaozhiSource = effectiveSource === CAMERA_SOURCE_XIAOZHI;

  const [actionError, setActionError] = useState("");
  const [savingFrame, setSavingFrame] = useState(false);
  const [allViewPrefs, setAllViewPrefs] = useState(() => readAllViewPrefs());
  const viewPrefs = allViewPrefs[effectiveSource] || DEFAULT_VIEW_PREFS;
  const [overlayMode, setOverlayMode] = useState("off");
  const [zoomState, setZoomState] = useState(DEFAULT_ZOOM_STATE);
  const [isPanning, setIsPanning] = useState(false);
  const viewportRef = useRef(null);
  const dragPanRef = useRef(null);
  const mountedRef = useRef(true);

  const usb = useUsbCamera({
    active: isUsbSource,
    isRemote,
    isAndroid,
  });

  const mjpeg = useMjpegCamera({
    active: isMjpegSource,
    isDesktop: effectiveDesktop,
    isRemote,
  });

  const xiaozhi = useXiaozhiCapture({
    active: isXiaozhiSource,
    hasXiaozhi: effectiveHasXiaozhi,
    voiceMode,
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const voiceAccess = useVoiceCameraAccess({ enabled: effectiveDesktop, lanRevision: mjpeg.settings?.revision });
  // 放在页面这一层：切到别的摄像头标签时插上 USB 也会问
  const voiceUsb = useVoiceUsbWatch(voiceAccess);
  // 系统还没给出真名时（占位名「本机摄像头 1」）不拿来比对
  const usbCurrentLabel = usb.activeDeviceLabel
    || usb.devices.find((dev) => dev.deviceId === usb.selectedDeviceId)?.label
    || "";
  const usbVoiceLabel = /^本机摄像头 \d+$/.test(usbCurrentLabel) ? "" : usbCurrentLabel;

  useEffect(() => {
    if (isXiaozhiSource && xiaozhi.isOfficialMode) {
      setActionError("");
    }
  }, [isXiaozhiSource, xiaozhi.isOfficialMode]);

  const handleSelectSource = useCallback((nextSource) => {
    if (!availableSources.includes(nextSource)) return;
    if (nextSource === effectiveSource) return;
    setActionError("");
    if (effectiveSource === CAMERA_SOURCE_XIAOZHI) {
      xiaozhi.stop();
    }
    if (effectiveSource === CAMERA_SOURCE_USB) {
      usb.stop();
    }
    if (effectiveSource === CAMERA_SOURCE_MJPEG) {
      mjpeg.stop();
    }
    setSource(nextSource);
    writeSavedSource(nextSource);
  }, [availableSources, effectiveSource, xiaozhi, usb, mjpeg]);

  const handleSourceTabKeyDown = useCallback((event, currentTab) => {
    if (availableSources.length <= 1) return;
    const index = availableSources.indexOf(currentTab);
    if (index < 0) return;
    let nextIndex = -1;
    if (event.key === "ArrowRight") {
      nextIndex = (index + 1) % availableSources.length;
    } else if (event.key === "ArrowLeft") {
      nextIndex = (index - 1 + availableSources.length) % availableSources.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = availableSources.length - 1;
    }
    if (nextIndex < 0) return;
    event.preventDefault();
    const targetId = SOURCE_TAB_META[availableSources[nextIndex]]?.id;
    if (targetId) document.getElementById(targetId)?.focus();
  }, [availableSources]);

  const selectedUsbInList = Boolean(
    usb.selectedDeviceId && usb.devices.some((dev) => dev.deviceId === usb.selectedDeviceId),
  );
  const selectedUsbDeviceMissing = Boolean(
    usb.selectedDeviceId
    && usb.devicesEnumerated
    && !usb.devicesRedacted
    && !selectedUsbInList,
  );
  const selectedUsbDevicePending = Boolean(
    usb.selectedDeviceId
    && (!usb.devicesEnumerated || usb.devicesRedacted)
    && !selectedUsbInList,
  );

  const handleDismissError = useCallback(() => {
    if (isUsbSource) {
      setActionError("");
      usb.dismissError();
      return;
    }
    if (isMjpegSource) {
      setActionError("");
      mjpeg.dismissError();
      return;
    }
    setActionError("");
    xiaozhi.dismissError();
  }, [isUsbSource, isMjpegSource, usb, mjpeg, xiaozhi]);

  const { clearActionError: clearXiaozhiActionError } = xiaozhi;

  const hasExportableFrame = isUsbSource
    ? usb.isLive
    : isMjpegSource
      ? (mjpeg.isStreaming && mjpeg.hasFrame)
      : Boolean(xiaozhi.frame?.data_url);

  useEffect(() => {
    onLiveChange?.(hasExportableFrame);
    return () => {
      onLiveChange?.(false);
    };
  }, [hasExportableFrame, onLiveChange]);

  const handleDownloadFrame = useCallback(async () => {
    if (!hasExportableFrame || savingFrame) return;
    setSavingFrame(true);
    setActionError("");
    if (isXiaozhiSource) clearXiaozhiActionError();
    try {
      if (isUsbSource) {
        const { blob } = await exportVideoFramePng(usb.videoRef.current, viewPrefs);
        const filename = cameraDownloadFilename(null, usb.activeDeviceLabel || "本机摄像头", "image/png");
        await exportFile(blob, filename, "摄像头照片");
      } else if (isMjpegSource) {
        const { blob } = await exportBlobFramePng(mjpeg.latestBlobRef.current, viewPrefs);
        const filename = cameraDownloadFilename(null, "网络摄像头", "image/png");
        await exportFile(blob, filename, "摄像头照片");
      } else {
        const blob = await exportImageFramePng(xiaozhi.frame, viewPrefs);
        if (!blob) return;
        const filename = cameraDownloadFilename(xiaozhi.frame, xiaozhi.activeDevice?.title || "", "image/png");
        await exportFile(blob, filename, "摄像头照片");
      }
    } catch (err) {
      if (mountedRef.current) {
        setActionError(voiceErrorText(err));
      }
    } finally {
      if (mountedRef.current) {
        setSavingFrame(false);
      }
    }
  }, [
    hasExportableFrame,
    savingFrame,
    isUsbSource,
    isMjpegSource,
    isXiaozhiSource,
    clearXiaozhiActionError,
    usb.videoRef,
    usb.activeDeviceLabel,
    mjpeg.latestBlobRef,
    viewPrefs,
    xiaozhi.frame,
    xiaozhi.activeDevice?.title,
  ]);

  const handleOfferDrawReference = useCallback(async () => {
    if (!onNavigate || !hasExportableFrame || savingFrame) return;
    setSavingFrame(true);
    setActionError("");
    if (isXiaozhiSource) clearXiaozhiActionError();
    try {
      if (isUsbSource) {
        const captured = await captureVideoReferenceDataUrl(usb.videoRef.current);
        if (!mountedRef.current) return;
        offerDrawReference({
          dataUrl: captured.dataUrl,
          width: captured.width,
          height: captured.height,
          mirror: Boolean(viewPrefs.mirror),
          flip180: Boolean(viewPrefs.flip180),
          device: usb.activeDeviceLabel || "本机摄像头",
          temporary: true,
        });
      } else if (isMjpegSource) {
        const captured = await captureBlobReferenceDataUrl(
          mjpeg.latestBlobRef.current,
          mjpeg.resolution,
        );
        if (!mountedRef.current) return;
        offerDrawReference({
          dataUrl: captured.dataUrl,
          width: captured.width,
          height: captured.height,
          mirror: Boolean(viewPrefs.mirror),
          flip180: Boolean(viewPrefs.flip180),
          device: "网络摄像头",
          temporary: true,
        });
      } else {
        offerDrawReference({
          dataUrl: xiaozhi.frame.data_url,
          width: Number(xiaozhi.frame.width) || 0,
          height: Number(xiaozhi.frame.height) || 0,
          mirror: Boolean(viewPrefs.mirror),
          flip180: Boolean(viewPrefs.flip180),
          device: xiaozhi.activeDevice?.title || "",
        });
      }
      onNavigate("/draw");
    } catch (err) {
      if (mountedRef.current) {
        setActionError(voiceErrorText(err));
      }
    } finally {
      if (mountedRef.current) {
        setSavingFrame(false);
      }
    }
  }, [
    onNavigate,
    hasExportableFrame,
    savingFrame,
    isUsbSource,
    isMjpegSource,
    isXiaozhiSource,
    clearXiaozhiActionError,
    usb.videoRef,
    usb.activeDeviceLabel,
    mjpeg.latestBlobRef,
    mjpeg.resolution,
    viewPrefs.mirror,
    viewPrefs.flip180,
    xiaozhi.frame,
    xiaozhi.activeDevice?.title,
  ]);

  const clampZoomPan = useCallback((x, y, scale) => {
    if (scale <= ZOOM_MIN) return { x: 0, y: 0 };
    const rect = viewportRef.current?.getBoundingClientRect();
    const maxX = rect ? ((scale - 1) * rect.width) / 2 : 0;
    const maxY = rect ? ((scale - 1) * rect.height) / 2 : 0;
    return {
      x: Math.max(-maxX, Math.min(maxX, x)),
      y: Math.max(-maxY, Math.min(maxY, y)),
    };
  }, []);

  const adjustZoom = useCallback((delta) => {
    setZoomState((prev) => {
      const nextScale = Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, Math.round((prev.scale + delta) * 100) / 100));
      if (nextScale === prev.scale) return prev;
      const ratio = prev.scale > 0 ? nextScale / prev.scale : 1;
      const nextPan = clampZoomPan(prev.x * ratio, prev.y * ratio, nextScale);
      return { scale: nextScale, ...nextPan };
    });
  }, [clampZoomPan]);

  const resetZoom = useCallback(() => {
    dragPanRef.current = null;
    setIsPanning(false);
    setZoomState(DEFAULT_ZOOM_STATE);
  }, []);

  useEffect(() => {
    resetZoom();
  }, [effectiveSource, resetZoom]);

  useEffect(() => {
    if (!hasExportableFrame) {
      resetZoom();
    }
  }, [hasExportableFrame, resetZoom]);

  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return undefined;
    const onWheel = (event) => {
      if (!hasExportableFrame) return;
      event.preventDefault();
      adjustZoom(event.deltaY < 0 ? ZOOM_STEP : -ZOOM_STEP);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [adjustZoom, hasExportableFrame]);

  const handleViewportPointerDown = useCallback((event) => {
    if (!hasExportableFrame || zoomState.scale <= ZOOM_MIN || event.button !== 0) return;
    dragPanRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      originX: zoomState.x,
      originY: zoomState.y,
    };
    setIsPanning(true);
    event.currentTarget.setPointerCapture?.(event.pointerId);
  }, [hasExportableFrame, zoomState.scale, zoomState.x, zoomState.y]);

  const handleViewportPointerMove = useCallback((event) => {
    const drag = dragPanRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    if (event.buttons === 0) {
      dragPanRef.current = null;
      setIsPanning(false);
      return;
    }
    setZoomState((prev) => ({
      scale: prev.scale,
      ...clampZoomPan(
        drag.originX + (event.clientX - drag.startX),
        drag.originY + (event.clientY - drag.startY),
        prev.scale,
      ),
    }));
  }, [clampZoomPan]);

  const handleViewportPointerEnd = useCallback((event) => {
    if (dragPanRef.current?.pointerId !== event.pointerId) return;
    dragPanRef.current = null;
    setIsPanning(false);
  }, []);

  const cycleOverlayMode = useCallback(() => {
    setOverlayMode((prev) => OVERLAY_MODES[(OVERLAY_MODES.indexOf(prev) + 1) % OVERLAY_MODES.length]);
  }, []);

  const updateViewPref = useCallback((key) => {
    setAllViewPrefs((prev) => {
      const current = prev[effectiveSource] || { mirror: false, flip180: false };
      const next = {
        ...prev,
        [effectiveSource]: { ...current, [key]: !current[key] },
      };
      writeAllViewPrefs(next);
      return next;
    });
  }, [effectiveSource]);

  const sourceBadge = cameraFrameSourceView(xiaozhi.frame);
  const imgTransform = cameraTransformValue(viewPrefs);
  const displayError = isUsbSource
    ? (actionError || usb.error)
    : isMjpegSource
      ? (actionError || mjpeg.error)
      : (actionError || xiaozhi.error);
  const effectiveCanCapture = xiaozhi.captureState.canCapture;
  const disabledHint = xiaozhi.captureState.disabledReason;

  const networkForm = useNetworkCameraForm(mjpeg, mjpegCaps, setActionError, mountedRef);
  const { mjpegBusy, mjpegCanConnect, mjpegDirty, mjpegCorrupted } = networkForm;
  const usbStatusPill = !usb.support.supported
    ? { label: "不支持", tone: TONE_MAP.off }
    : usb.isLive
      ? { label: "实时预览中", tone: TONE_MAP.ok }
      : usb.isStarting
        ? { label: "正在打开…", tone: TONE_MAP.info }
        : usb.status === "error"
          ? { label: "连接异常", tone: TONE_MAP.bad }
          : { label: "未启动", tone: TONE_MAP.off };

  const mjpegStatusPill = mjpeg.isStreaming
    ? { label: mjpegCaps.canWatchShare ? "观看分享中" : "实时流中", tone: TONE_MAP.ok }
    : mjpeg.isConnecting
      ? { label: "正在连接…", tone: TONE_MAP.info }
      : mjpeg.isReconnecting
        ? { label: `等待重连 (${mjpeg.reconnectAttempt}/${mjpeg.maxReconnectAttempts})`, tone: TONE_MAP.warn }
        : mjpeg.isInterrupted
          ? { label: "连接已中断", tone: TONE_MAP.warn }
          : mjpeg.status === "error"
            ? { label: "连接异常", tone: TONE_MAP.bad }
            : { label: "未连接", tone: TONE_MAP.off };

  const mjpegNeedsSetup = Boolean(
    isMjpegSource
    && !hasExportableFrame
    && !mjpegCaps.canWatchShare
    && !mjpeg.settings?.configured
    && !mjpegBusy,
  );
  const showVoiceCameraGroup = Boolean(
    voiceAccess
    && (isUsbSource || isMjpegSource || voiceUsbBound(voiceAccess.cameras) || voiceAccess.cameras.lan_enabled),
  );

  const sourceTabsProps = {
    embedded,
    showSourceTabs,
    availableSources,
    SOURCE_TAB_META,
    effectiveSource,
    handleSelectSource,
    handleSourceTabKeyDown,
    isUsbSource,
    usbStatusPill,
    usb,
    selectedUsbDeviceMissing,
    selectedUsbDevicePending,
    isMjpegSource,
    mjpegCaps,
    mjpegStatusPill,
    networkForm,
    mjpeg,
    onNavigate,
    xiaozhi,
    setActionError,
    TONE_MAP,
  };

  return (
    <div className={`m-page m-camera${embedded ? " is-embedded" : ""}`} id="camera-page">
      <div className="m-page-in">
        {embedded ? (
          <SplitPaneHeader title="摄像头" subtitle="本机、手机或网络画面" />
        ) : !phone ? (
          <>
            <div className="m-page-back"><LinkButton back onClick={onBack}>设备</LinkButton></div>
            <h1 className="m-page-h1">摄像头</h1>
          </>
        ) : null}
        <section
          className={`m-camera-stage${hasExportableFrame ? " is-live" : " is-empty"}${mjpegNeedsSetup ? " is-compact-empty" : ""}`}
          aria-label="摄像头画面"
        >
          <CameraViewport
            viewportRef={viewportRef}
            zoomState={zoomState}
            ZOOM_MIN={ZOOM_MIN}
            hasExportableFrame={hasExportableFrame}
            compactEmpty={mjpegNeedsSetup}
            isPanning={isPanning}
            handleViewportPointerDown={handleViewportPointerDown}
            handleViewportPointerMove={handleViewportPointerMove}
            handleViewportPointerEnd={handleViewportPointerEnd}
            resetZoom={resetZoom}
            isUsbSource={isUsbSource}
            usb={usb}
            imgTransform={imgTransform}
            isMjpegSource={isMjpegSource}
            isXiaozhiSource={isXiaozhiSource}
            mjpeg={mjpeg}
            mjpegBusy={mjpegBusy}
            mjpegCanConnect={mjpegCanConnect}
            mjpegCaps={mjpegCaps}
            xiaozhi={xiaozhi}
            effectiveCanCapture={effectiveCanCapture}
            disabledHint={disabledHint}
            onNavigate={onNavigate}
            setActionError={setActionError}
            TONE_MAP={TONE_MAP}
            sourceBadge={sourceBadge}
            overlayMode={overlayMode}
          />
          <CameraActions
            isUsbSource={isUsbSource}
            usb={usb}
            isMjpegSource={isMjpegSource}
            mjpeg={mjpeg}
            mjpegCaps={mjpegCaps}
            xiaozhi={xiaozhi}
            effectiveCanCapture={effectiveCanCapture}
            setActionError={setActionError}
            disabledHint={disabledHint}
            overlayMode={overlayMode}
            cycleOverlayMode={cycleOverlayMode}
            OVERLAY_LABELS={OVERLAY_LABELS}
            hasExportableFrame={hasExportableFrame}
            zoomState={zoomState}
            ZOOM_MIN={ZOOM_MIN}
            adjustZoom={adjustZoom}
            ZOOM_STEP={ZOOM_STEP}
            resetZoom={resetZoom}
            ZOOM_MAX={ZOOM_MAX}
            savingFrame={savingFrame}
            handleDownloadFrame={handleDownloadFrame}
            isXiaozhiSource={isXiaozhiSource}
            onNavigate={onNavigate}
            handleOfferDrawReference={handleOfferDrawReference}
          />
        </section>
        <CameraNotices
          isXiaozhiSource={isXiaozhiSource}
          xiaozhi={xiaozhi}
          onNavigate={onNavigate}
          setActionError={setActionError}
          isUsbSource={isUsbSource}
          usb={usb}
          displayError={displayError}
          isMjpegSource={isMjpegSource}
          mjpeg={mjpeg}
          mjpegCaps={mjpegCaps}
          mjpegCorrupted={mjpegCorrupted}
          mjpegDirty={mjpegDirty}
          disabledHint={disabledHint}
          handleDismissError={handleDismissError}
        />
        {showSourceTabs ? (
          <CameraSources {...sourceTabsProps} part="tabs" />
        ) : null}
        <Group
          className={embedded ? "m-camera-settings-group" : ""}
          note={isUsbSource
            ? (usb.support.supported ? "记住上次选择，清晰度以镜头支持为准。切页或收进托盘就停。" : usb.support.reason)
            : null}
        >
          <CameraSources {...sourceTabsProps} part="panel" />
        </Group>
        <Group label="画面方向">
          <Row title="左右翻过来" trailing={<Switch id="camera-mirror-btn" label="水平镜像" checked={viewPrefs.mirror} onChange={() => updateViewPref("mirror")} />} />
          <Row title="上下颠倒" subtitle="摄像头倒着装时，旋转 180°" trailing={<Switch id="camera-flip-btn" label="旋转 180°" checked={viewPrefs.flip180} onChange={() => updateViewPref("flip180")} />} />
        </Group>
        {showVoiceCameraGroup ? (
          <Group label="让小智看" note={isUsbSource ? "电脑内置摄像头不会给小智用。" : null}>
            {isUsbSource ? (
              <VoiceCameraSwitch
                source="usb"
                access={voiceAccess}
                usbWatch={voiceUsb}
                usbLabel={usbVoiceLabel}
                onNavigate={onNavigate}
              />
            ) : null}
            {isMjpegSource ? (
              <VoiceCameraSwitch
                source="lan"
                access={voiceAccess}
                lanConfigured={Boolean(mjpeg.settings?.configured)}
                onNavigate={onNavigate}
              />
            ) : null}
            <VoiceCameraPreferences access={voiceAccess} />
          </Group>
        ) : null}
      </div>
    </div>
  );
}

export default CameraPage;

import React, { Suspense, lazy, useState, useEffect, useLayoutEffect, useCallback, useRef } from "react";
import { createRoot } from "react-dom/client";
import { Navbar } from "./components/Navbar.jsx";
import { SideNav } from "./components/SideNav.jsx";
import { announceEstopPressed, beginEstopRun, requestEmergencyStop } from "./estopBus.js";
import {
  ESTOP_LOOKUP_TIMEOUT_MS,
  resolveConnectedFallbackEstopTarget,
  triggerTopbarEmergencyStop,
} from "./globalEstop.js";
import { sendEstopRequest, trackEstop, warnIfEstopUnanswered } from "./usePageEstop.js";
import { createPollRunner } from "./pollGuard.js";
import { normalizeLiveMachineStatus } from "./state/hardwareStatus.js";
import { installCardSpotlight } from "./spotlight.js";
import { AuthModal } from "./components/AuthModal.jsx";
import { CloseConfirmModal } from "./components/CloseConfirmModal.jsx";
import { DeviceConnectionModal } from "./components/DeviceConnectionModal.jsx";
import { SettingsModal } from "./components/SettingsModal.jsx";
import {
  backendTargetMatchesLocal,
  channelTargetKeys,
  connectedChannelTargetChanged,
  disconnectControllerConnection,
  emitDeviceLog,
  formatNetworkTargetHost,
  normalizeSerialPort,
  probeControllerConnection,
  readUnifiedConnection,
  shouldAutoDisconnectOnFormChange,
  syncHardwareMachineFeatures,
  syncHardwareWorkspaceLimits,
  syncVerifiedCapabilitiesFromSystemInfo,
} from "./deviceConnection.js";
import { drawTargetReady } from "./drawConnection.js";
import { writeMachineMotion } from "./fillOptions.js";
import {
  applyAuthoritativeMachineProfilesSnapshot,
  clearTargetMachineProfile,
  hydrateMachineProfilesFromSystemInfo,
} from "./machineProfileSync.js";
import { advanceMaterialWriteGeneration, notifyMaterialsUpdated } from "./materialSelectState.js";
import { syncEngraveRouteFromSystemInfo } from "./useEngraveRoute.js";
import { syncTextOriginFromSystemInfo } from "./useTextOrigin.js";
import { useDeviceConnection } from "./useDeviceConnection.js";
import { CyberBackground } from "./components/CyberBackground.jsx";
import { AppDialogHost } from "./components/AppDialog.jsx";
import { DialogEstop } from "./components/DialogEstop.jsx";
import { closeTopLayer } from "./backNavigation.js";
import { installPhoneLayout, usePhoneLayout } from "./phoneLayout.js";
import { ObsidianSelectHost } from "./components/ObsidianSelectHost.jsx";
import { showAlert, showConfirm, showEstopResult } from "./appDialog.js";
import { DEFAULT_READ_TIMEOUT_MS, JOB_WAKEUP_EVENT, getJson, postJson } from "./api/client.js";
import { backendStartupErrorText, hasDesktopSession, initializeBackendOrigin, isReadOnlyReferenceClient, isRemoteMode, refreshDesktopSession } from "./authSession.js";
import { ApprovalCenter } from "./components/ApprovalCenter.jsx";
import { AiPreviewCenter } from "./components/AiPreviewCenter.jsx";
import { VoiceDeviceAllowModal } from "./components/VoiceDeviceAllowModal.jsx";
import { JobProgressDock } from "./components/JobProgressDock.jsx";
import { VoiceActivityDock } from "./components/VoiceActivityDock.jsx";
import { clearRemoteOrigin } from "./remoteHost.js";
import { HomePage } from "./pages/HomePage.jsx";
import { VoiceErrorBoundary } from "./components/VoiceErrorBoundary.jsx";
import { installErrorReporter } from "./errorReport.js";
import { isVoiceCenterAvailable } from "./voiceApi.js";
import { cameraPageAvailable } from "./cameraState.js";
import { requestVoiceGoto } from "./voiceFocus.js";
import { KeyManagerDrawer } from "./components/ai/KeyManagerDrawer.jsx";
import { HostPageContext } from "./hostPage.js";
import { AlertStack } from "./components/AlertStack.jsx";
import { dismissOnAction, visibleAlerts } from "./alertsState.js";
import { useAlerts } from "./useAlerts.js";
import {
  readSideCollapsed,
  readTopCompact,
  writeFoldOpen,
  writeSideCollapsed,
  writeTopCompact,
} from "./foldState.js";
import { appUpdateAvailable } from "./appUpdate.js";
import "./styles.css";
import "./ui/index.css";

const routePromiseCache = new Map();
function loadRouteModule(path, factory) {
  if (!routePromiseCache.has(path)) {
    routePromiseCache.set(
      path,
      factory().catch((err) => {
        routePromiseCache.delete(path);
        throw err;
      }),
    );
  }
  return routePromiseCache.get(path);
}

const ROUTE_LOADERS = {
  "/material-lab": () =>
    loadRouteModule("/material-lab", () => import("./pages/MaterialLabPage.jsx").then((m) => ({ default: m.MaterialLabPage }))),
  "/draw": () =>
    loadRouteModule("/draw", () => import("./pages/DrawPage.jsx").then((m) => ({ default: m.DrawPage }))),
  "/twin": () =>
    loadRouteModule("/twin", () => import("./pages/TwinPage.jsx").then((m) => ({ default: m.TwinPage }))),
  "/ai": () =>
    loadRouteModule("/ai", () => import("./pages/AiCenterPage.jsx").then((m) => ({ default: m.AiCenterPage }))),
  "/camera": () =>
    loadRouteModule("/camera", () => import("./pages/CameraPage.jsx").then((m) => ({ default: m.CameraPage }))),
  "/voice": () =>
    loadRouteModule("/voice", () => import("./pages/VoicePage.jsx").then((m) => ({ default: m.VoicePage }))),
};

const MaterialLabPage = lazy(ROUTE_LOADERS["/material-lab"]);
const DrawPage = lazy(ROUTE_LOADERS["/draw"]);
const TwinPage = lazy(ROUTE_LOADERS["/twin"]);
const AiCenterPage = lazy(ROUTE_LOADERS["/ai"]);
const CameraPage = lazy(ROUTE_LOADERS["/camera"]);
const VoicePage = lazy(ROUTE_LOADERS["/voice"]);

function preloadRoute(path) {
  const loader = ROUTE_LOADERS[path];
  if (loader) {
    return loader().catch(() => {});
  }
  return Promise.resolve();
}

function isAndroidClient() {
  return typeof navigator !== "undefined" && /Android/i.test(navigator.userAgent || "");
}

function detectCameraEnabled(voiceEnabled) {
  return cameraPageAvailable({
    desktop: voiceEnabled,
    remote: isReadOnlyReferenceClient(),
    isAndroid: isAndroidClient(),
    isSecureContext: typeof window !== "undefined" && Boolean(window.isSecureContext),
    hasMediaDevices: Boolean(
      typeof navigator !== "undefined"
      && navigator.mediaDevices
      && typeof navigator.mediaDevices.getUserMedia === "function",
    ),
  });
}

function pathToRoute(pathname, voiceEnabled, cameraEnabled = voiceEnabled) {
  if (pathname.startsWith("/material-lab")) return "/material-lab";
  if (pathname.startsWith("/draw")) return "/draw";
  if (pathname.startsWith("/twin")) return "/twin";
  if (pathname.startsWith("/ai")) return "/ai";
  // 摄像头支持桌面端全链路与本机安全浏览器 USB 实时预览；语音中心只在桌面端可用
  if (pathname.startsWith("/camera") && cameraEnabled) return "/camera";
  if (pathname.startsWith("/voice") && voiceEnabled) return "/voice";
  return "/";
}

/** 桌面宽度滚动主区，窄屏滚动整页。 */
function pageScroller(main) {
  return getComputedStyle(main).overflowY === "auto" ? main : document.scrollingElement;
}

function App() {
  // 桌面会话在首次渲染前已取得（见文件末尾），这里只需判断一次
  const voiceEnabled = isVoiceCenterAvailable();
  const cameraEnabled = detectCameraEnabled(voiceEnabled);
  const [route, setRoute] = useState(() => ({
    path: pathToRoute(window.location.pathname, voiceEnabled, cameraEnabled),
    index: window.history.state?.obIndex ?? 0,
  }));
  const currentPath = route.path;
  const mainRef = useRef(null);
  const phone = usePhoneLayout();
  const scrollTops = useRef(new Map());

  const [connectionStatus, setConnectionStatus] = useState({
    connected: false,
    summary: "未连接",
  });
  const [mcpStatus, setMcpStatus] = useState(null);
  const [voiceStatus, setVoiceStatus] = useState(null);
  const [dryRunStatus, setDryRunStatus] = useState(null);
  const [uiPollHints, setUiPollHints] = useState({
    activeJobCount: null,
    pendingApprovalSig: null,
    aiPreviewSig: null,
    processTraceLowDisk: null,
  });
  const [activeJobs, setActiveJobs] = useState([]);
  const [manualAirOffAlerts, setManualAirOffAlerts] = useState([]);
  const [showAuthModal, setShowAuthModal] = useState(false);
  const [showConnectionModal, setShowConnectionModal] = useState(false);
  const [showSettingsModal, setShowSettingsModal] = useState(false);
  const [showCloseModal, setShowCloseModal] = useState(false);
  const [drawAiSlotJump, setDrawAiSlotJump] = useState(null);
  const clearDrawAiSlotJump = useCallback(() => setDrawAiSlotJump(null), []);
  const voiceStatusRef = useRef(voiceStatus);
  voiceStatusRef.current = voiceStatus;
  const startupProbeRef = useRef({ done: false, cancelled: false, timer: null });
  const lastVerifiedCapsSigRef = useRef("");
  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;

  const openConnectionModal = useCallback(() => {
    startupProbeRef.current.cancelled = true;
    if (startupProbeRef.current.timer !== null) {
      clearTimeout(startupProbeRef.current.timer);
      startupProbeRef.current.timer = null;
    }
    setShowConnectionModal(true);
  }, []);

  // 应用启动后单次静默握手（恢复原有便利功能）：
  // 仅在首次启动、尚未探测过、未打开连接面板且已存在保存好的有效连接目标时，600ms 后静默握手一次；切页不重复。
  useEffect(() => {
    const probeState = startupProbeRef.current;
    if (probeState.done || probeState.cancelled) return undefined;
    let disposed = false;
    probeState.timer = setTimeout(async () => {
      probeState.timer = null;
      if (disposed || probeState.done || probeState.cancelled) return;
      probeState.done = true;
      if (connectionStatusRef.current?.checkedAt) return;
      const saved = readUnifiedConnection();
      if (!drawTargetReady(saved)) return;
      const outcome = await probeControllerConnection(postJson, saved);
      if (disposed || probeState.cancelled || connectionStatusRef.current?.checkedAt) return;
      const current = readUnifiedConnection();
      const sameTarget = saved.connection_mode === current.connection_mode
        && (saved.connection_mode === "serial"
          ? saved.port === current.port && String(saved.baudrate) === String(current.baudrate)
          : saved.network_host.trim() === current.network_host.trim()
            && String(saved.network_telnet_port) === String(current.network_telnet_port));
      if (!sameTarget) return;
      setConnectionStatus(outcome.status);
      if (outcome.connected) {
        if (!outcome.deferredHandshake) {
          if (outcome.machineProfiles) {
            applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
          }
          const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, saved, undefined, outcome.handshakeMeta);
          if (!outcome.profileClearedByBackend && synced?.identity_changed_notice) {
            void clearTargetMachineProfile(saved);
          }
          syncHardwareMachineFeatures(outcome.status?.features ?? null, saved);
          writeMachineMotion(outcome.machineLimits, saved);
        }
        emitDeviceLog("DEVICE", outcome.text, outcome.logLevel || "ok");
      }
    }, 600);
    return () => {
      disposed = true;
      if (probeState.timer !== null) {
        clearTimeout(probeState.timer);
        probeState.timer = null;
      }
    };
  }, []);

  // 全局监听统一连接目标变化：在任意页面或连接弹窗改了连接方式/地址/串口后，立即复位握手状态，不自动探测
  const {
    connectionMode: globalConnMode,
    serialPort: globalSerialPort,
    baudrate: globalBaudrate,
    networkHost: globalNetworkHost,
    telnetPort: globalTelnetPort,
  } = useDeviceConnection({ numeric: true });
  const globalTargetKey =
    globalConnMode === "serial"
      ? `serial:${normalizeSerialPort(globalSerialPort)}:${globalBaudrate}`
      : `network:${formatNetworkTargetHost(globalNetworkHost)}:${globalTelnetPort}`;
  const globalTargetKeyRef = useRef(globalTargetKey);
  globalTargetKeyRef.current = globalTargetKey;
  const prevGlobalChannelKeysRef = useRef(null);
  if (prevGlobalChannelKeysRef.current === null) {
    prevGlobalChannelKeysRef.current = channelTargetKeys({
      mode: globalConnMode,
      serialPort: globalSerialPort,
      baudrate: globalBaudrate,
      networkHost: globalNetworkHost,
      telnetPort: globalTelnetPort,
    });
  }
  const canEditOperatorSettingsRef = useRef(true);
  useEffect(() => {
    const prev = prevGlobalChannelKeysRef.current;
    const next = channelTargetKeys({
      mode: globalConnMode,
      serialPort: globalSerialPort,
      baudrate: globalBaudrate,
      networkHost: globalNetworkHost,
      telnetPort: globalTelnetPort,
    });
    if (
      prev.mode === next.mode
      && prev.serialKey === next.serialKey
      && prev.networkKey === next.networkKey
    ) {
      return;
    }
    prevGlobalChannelKeysRef.current = next;
    const curStatus = connectionStatusRef.current;
    const wasConnected = Boolean(curStatus?.connected);
    // 已连接时，仅切换通道卡（纯查看）或改了另一通道的地址，不动连接状态也不断开后端
    if (wasConnected && !connectedChannelTargetChanged({ prev, next, statusTargetKey: curStatus?.targetKey })) {
      return;
    }
    const sessionOwnedConnection = Boolean(
      curStatus?.ownedBySession && canEditOperatorSettingsRef.current,
    );
    const resetStatus = {
      connected: false,
      summary: "连接参数已更改，请点击「连接设备」生效",
    };
    setConnectionStatus(resetStatus);
    if (shouldAutoDisconnectOnFormChange({ wasConnected, sessionOwnedConnection })) {
      void disconnectControllerConnection(postJson).then((result) => {
        if (result?.ok) return;
        // 后端忙碌或断开失败：设备实际仍连着，恢复原连接状态，避免界面显示未连接而后端仍占用
        setConnectionStatus((cur) => (cur === resetStatus ? curStatus : cur));
        emitDeviceLog(
          "DEVICE",
          result?.busy
            ? "连接参数已更改，但设备有运行中或待确认的任务，未断开当前连接"
            : `连接参数已更改，但断开当前连接失败：${result?.message || "未知错误"}`,
          "warn",
        );
      });
    }
  }, [globalConnMode, globalSerialPort, globalBaudrate, globalNetworkHost, globalTelnetPort]);
  const [startupUpdate, setStartupUpdate] = useState(null);
  const [dismissedUpdateVersion, setDismissedUpdateVersion] = useState("");
  const [focusUpdateSection, setFocusUpdateSection] = useState(false);
  // 2026-11-09：左侧导航可收起为图标栏、顶栏可精简（急停始终完整显示），记在本机
  const [sideCollapsed, setSideCollapsed] = useState(() => readSideCollapsed());
  const [topCompact, setTopCompact] = useState(() => readTopCompact());
  const toggleSideCollapsed = useCallback(() => {
    setSideCollapsed((prev) => {
      writeSideCollapsed(!prev);
      return !prev;
    });
  }, []);
  const toggleTopCompact = useCallback(() => {
    setTopCompact((prev) => {
      writeTopCompact(!prev);
      return !prev;
    });
  }, []);
  // 全局审批卡（技术书 §9.5.2）：只在桌面端（有桌面会话）显示
  const [approvalOpen, setApprovalOpen] = useState(false);
  const [approvalCount, setApprovalCount] = useState(0);
  const [pendingApprovalTargets, setPendingApprovalTargets] = useState(null);
  const approvalsEnabled = hasDesktopSession();
  // 全局“小智 · 雕刻同步”小窗（2026-11-16）：被“稍后再看”收起的 AI 预览数，与重新弹出预览的信号
  const [aiPreviewWaiting, setAiPreviewWaiting] = useState(0);
  const [aiPreviewReopen, setAiPreviewReopen] = useState(0);
  const reopenAiPreview = useCallback(() => setAiPreviewReopen((n) => n + 1), []);
  const openApprovals = useCallback(() => {
    if (approvalCount > 0) {
      setApprovalOpen(true);
    } else {
      void showAlert("当前没有待批准的请求。小智或局域网设备请求开始加工时，审批卡会自动弹出。", { title: "审批", tone: "info" });
    }
  }, [approvalCount]);

  const executeDesktopAction = useCallback(async (action) => {
    const invoke = window.__TAURI__?.core?.invoke;
    const command = action === "tray"
      ? "minimize_to_tray"
      : action === "exit"
        ? "exit_application"
        : null;

    if (!invoke || !command) {
      if (action === "exit") {
        if (await showConfirm("确定要退出 MOSS 激光控制系统吗？", { title: "退出程序", tone: "warning", danger: true, confirmText: "退出" })) {
          window.close();
          document.body.innerHTML = "<div style='display:grid;place-items:center;height:100vh;background:#09090b;color:#ff3b5c;font-family:sans-serif;'><h2>MOSS 会话已安全终止，请关闭本页面</h2></div>";
        }
        return true;
      }
      return false;
    }

    try {
      await invoke(command);
      return true;
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      console.error(`执行桌面关闭命令 ${command} 失败`, error);
      await showAlert(detail, { title: "关闭操作失败", tone: "error" });
      return false;
    }
  }, []);

  const triggerCloseHandling = useCallback(async () => {
    let pref = "ask";
    try {
      pref = globalThis.localStorage?.getItem("moss_close_action") || "ask";
    } catch (_error) {
      // 存储被禁用时按“每次询问”处理
    }
    if (pref === "tray") {
      void executeDesktopAction("tray");
    } else if (pref === "exit") {
      void executeDesktopAction("exit");
    } else {
      setShowCloseModal(true);
    }
  }, [executeDesktopAction]);

  const handleCloseConfirm = useCallback(async (action, remember) => {
    if (remember) {
      try {
        globalThis.localStorage?.setItem("moss_close_action", action);
      } catch (_error) {
        // 存储被禁用：本次照常执行，只是不记住选择
      }
    }
    const succeeded = await executeDesktopAction(action);
    if (succeeded) {
      setShowCloseModal(false);
    }
  }, [executeDesktopAction]);

  const changeRoute = useCallback((path, action) => {
    void preloadRoute(path);
    const positions = scrollTops.current;
    positions.set(route.index, pageScroller(mainRef.current).scrollTop);
    const savedIndex = action === "pop" ? window.history.state?.obIndex : null;
    const index = savedIndex ?? route.index + 1;
    if (action === "push") window.history.pushState({ obIndex: index }, "", path);
    if (savedIndex == null) {
      // 新导航覆盖前进分支，浏览器也可能淘汰最早的历史项。
      const oldest = index - window.history.length + 1;
      for (const key of positions.keys()) {
        if (key < oldest || key >= index) positions.delete(key);
      }
    }
    setRoute({ path, index });
  }, [route.index]);

  useLayoutEffect(() => {
    // 首次打开和审批卡等自行 pushState 后派发的 popstate 没有序号。
    if (window.history.state?.obIndex == null) {
      window.history.replaceState({ ...window.history.state, obIndex: route.index }, "");
    }
    const main = mainRef.current;
    const scroller = pageScroller(main);
    if (
      scroller === main &&
      !document.querySelector('[role="dialog"], [data-testid="app-dialog"], [data-testid="key-manager-drawer-root"]') &&
      !document.activeElement?.closest("input, textarea, select, [contenteditable]")
    ) {
      main.focus({ preventScroll: true });
    }
    const top = scrollTops.current.get(route.index) ?? 0;
    if (!top) {
      scroller.scrollTop = 0;
      return;
    }
    const frame = requestAnimationFrame(() => { scroller.scrollTop = top; });
    return () => cancelAnimationFrame(frame);
  }, [route]);

  useEffect(() => {
    const handlePopState = () => {
      const nextPath = pathToRoute(window.location.pathname, voiceEnabled, cameraEnabled);
      changeRoute(nextPath, "pop");
    };
    window.addEventListener("popstate", handlePopState);
    return () => window.removeEventListener("popstate", handlePopState);
  }, [changeRoute, voiceEnabled, cameraEnabled]);

  useEffect(() => {
    const handleAuthRequired = () => {
      setShowAuthModal(true);
    };

    window.addEventListener("laser-auth-required", handleAuthRequired);
    window.addEventListener("moss:close-requested", triggerCloseHandling);

    let disposed = false;
    let unlistenTauri = null;
    if (window.__TAURI__?.event?.listen) {
      window.__TAURI__.event.listen("moss:close-requested", triggerCloseHandling)
        .then((unlisten) => {
          if (disposed) {
            unlisten();
          } else {
            unlistenTauri = unlisten;
          }
        })
        .catch((error) => {
          console.error("注册桌面关闭事件失败", error);
        });
    }

    return () => {
      disposed = true;
      window.removeEventListener("laser-auth-required", handleAuthRequired);
      window.removeEventListener("moss:close-requested", triggerCloseHandling);
      if (unlistenTauri) unlistenTauri();
    };
  }, [triggerCloseHandling]);

  // 定期同步小智 MCP、语音遥测与激光机多设备实时状态（活跃语音 240ms，激光机非空闲 600ms，已连接空闲 1500ms，未连接 3000ms）
  const activeVoicePhase = voiceStatus?.phase === "listening" || voiceStatus?.phase === "thinking" || voiceStatus?.phase === "speaking";
  const activeLaserLive = Boolean(connectionStatus?.connected && connectionStatus?.liveStatus?.non_idle);
  const connectedIdle = Boolean(connectionStatus?.connected);
  const autoUpdateCheckedRef = useRef(false);
  const initialSystemSyncRef = useRef(false);
  const lastDisconnectAtRef = useRef(0);
  const materialWriteGenRef = useRef(null);
  // 2026-11-05：上一次请求未返回时跳过本节拍（240ms 高频时不叠加请求），切换间隔或卸载后丢弃旧响应
  useEffect(() => {
    let cancelled = false;
    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    const syncMcp = createPollRunner(async (isCurrent) => {
      const reqStartedAt = Date.now();
      const res = await getJson("/api/system/info", {
        signal: controller?.signal,
        timeoutMs: DEFAULT_READ_TIMEOUT_MS,
      });
      if (!cancelled && isCurrent() && res.ok && res.data?.success && res.data?.result?.mcp) {
        const result = res.data.result;
        const verifiedCaps = result.verified_connection_capabilities;
        if (verifiedCaps && typeof verifiedCaps === "object" && verifiedCaps.target_key) {
          const capsSig = JSON.stringify({
            target_key: verifiedCaps.target_key,
            verified_at: verifiedCaps.verified_at || 0,
            air_assist: verifiedCaps.air_assist || null,
            machine_limits: verifiedCaps.machine_limits || null,
          });
          if (capsSig !== lastVerifiedCapsSigRef.current) {
            lastVerifiedCapsSigRef.current = capsSig;
            const syncedVerified = syncVerifiedCapabilitiesFromSystemInfo(verifiedCaps);
            if (syncedVerified.machineLimits && syncedVerified.targetKey) {
              writeMachineMotion(syncedVerified.machineLimits, syncedVerified.targetKey);
            }
          }
        }
        const verifiedAirForTarget = (targetKey) => {
          if (!verifiedCaps?.target_key || !verifiedCaps?.air_assist || !targetKey) return undefined;
          if (
            !backendTargetMatchesLocal(verifiedCaps.target_key, targetKey, {
              allowEmptyLocalTarget: false,
            })
          ) {
            return undefined;
          }
          return verifiedCaps.air_assist;
        };
        if (result.laser_connected === false) {
          const cur = connectionStatusRef.current;
          const newerThanLocalCheck = !cur?.checkedAt || reqStartedAt > Number(cur.checkedAt);
          const disconnectAtMs = Number(result.laser_disconnect_at_ms) || 0;
          const disconnectTargetKey = typeof result.laser_disconnect_target_key === "string"
            ? result.laser_disconnect_target_key.trim()
            : "";
          const wasSessionOnline = Boolean(cur?.connected || cur?.syncedOffline);
          const targetMatches =
            !disconnectTargetKey
            || (cur?.targetKey
              ? backendTargetMatchesLocal(disconnectTargetKey, cur.targetKey, { allowEmptyLocalTarget: true })
              : backendTargetMatchesLocal(disconnectTargetKey, globalTargetKeyRef.current, {
                  allowEmptyLocalTarget: true,
                }));
          if (disconnectAtMs > 0 && disconnectAtMs > lastDisconnectAtRef.current) {
            if (!wasSessionOnline) {
              // 页面首次挂载或刷新前早已发生的历史掉线：仅消化时间戳，不误亮本次故障红灯、不阻断 600ms 启动自动握手
              lastDisconnectAtRef.current = disconnectAtMs;
            } else if (newerThanLocalCheck && targetMatches) {
              lastDisconnectAtRef.current = disconnectAtMs;
              const reason = result.laser_disconnect_reason || "设备连接已断开";
              setConnectionStatus({
                connected: false,
                checkedAt: Date.now(),
                targetKey: disconnectTargetKey || cur?.targetKey || globalTargetKeyRef.current,
                summary: reason,
              });
              emitDeviceLog("DEVICE", reason, "warn");
            } else if (cur?.connected && newerThanLocalCheck) {
              setConnectionStatus({
                connected: false,
                summary: "未连接",
                syncedOffline: true,
              });
            }
          } else if (cur?.connected && newerThanLocalCheck) {
            setConnectionStatus({
              connected: false,
              summary: "未连接",
              syncedOffline: true,
            });
          }
        } else if (result.laser_connected === true) {
          const cur = connectionStatusRef.current;
          const newerThanLocalCheck = !cur?.checkedAt || reqStartedAt > Number(cur.checkedAt);
          const connectedTargetKey = typeof result.laser_connected_target_key === "string"
            ? result.laser_connected_target_key.trim()
            : "";
          const nextLive = normalizeLiveMachineStatus(result.laser_live_status);
          const sameLiveStatus = (a, b) => {
            if (!a && !b) return true;
            if (!a || !b) return false;
            return (
              a.raw === b.raw
              && a.state === b.state
              && a.local_active === b.local_active
              && a.deferred_handshake === b.deferred_handshake
            );
          };
          const matchedVerifiedAir = !nextLive?.deferred_handshake
            ? verifiedAirForTarget(connectedTargetKey)
            : undefined;
          if (
            !cur?.connected
            && newerThanLocalCheck
            && connectedTargetKey
            && backendTargetMatchesLocal(connectedTargetKey, globalTargetKeyRef.current, {
              allowEmptyLocalTarget: false,
            })
          ) {
            setConnectionStatus((prev) => ({
              ...(prev || {}),
              connected: true,
              checkedAt: Date.now(),
              mode: connectedTargetKey.startsWith("serial:") ? "serial" : "network",
              targetKey: connectedTargetKey,
              summary: "已连接",
              syncedOffline: false,
              liveStatus: nextLive,
              ...(matchedVerifiedAir ? { airAssist: matchedVerifiedAir } : {}),
            }));
          } else if (
            cur?.connected
            && (!connectedTargetKey
              || backendTargetMatchesLocal(connectedTargetKey, cur.targetKey || globalTargetKeyRef.current, {
                allowEmptyLocalTarget: true,
              }))
          ) {
            setConnectionStatus((prev) => {
              if (!prev?.connected) return prev;
              const liveUnchanged = sameLiveStatus(prev.liveStatus || null, nextLive);
              const airChanged = Boolean(
                matchedVerifiedAir
                && (prev.airAssist?.state !== matchedVerifiedAir.state
                  || prev.airAssist?.command !== matchedVerifiedAir.command),
              );
              const clearedDeferred = Boolean(prev.deferredHandshake && nextLive && !nextLive.deferred_handshake);
              if (liveUnchanged && !airChanged && !clearedDeferred) return prev;
              return {
                ...prev,
                liveStatus: nextLive,
                ...(clearedDeferred ? { deferredHandshake: false } : {}),
                ...(airChanged ? { airAssist: matchedVerifiedAir } : {}),
              };
            });
          }
        }
        if (typeof result.can_edit_operator_settings === "boolean") {
          canEditOperatorSettingsRef.current = result.can_edit_operator_settings;
        }
        const nextMcp = result.mcp;
        const nextVoice = result.voice ?? null;
        const nextDryRun = {
          enabled: Boolean(result.laser_dry_run_enabled),
          max_feed_mm_min: Number(result.dry_run_max_feed_mm_min) || 2000,
          effective_max_feed_mm_min: Number(result.laser_dry_run_effective_max_feed_mm_min) || 1000,
          remaining_seconds: Number(result.laser_dry_run_remaining_seconds) || 0,
          expires_at: result.laser_dry_run_expires_at ?? null,
          ...(typeof result.can_edit_operator_settings === "boolean"
            ? { can_edit_operator_settings: result.can_edit_operator_settings }
            : {}),
        };
        const nextHints = {
          activeJobCount: typeof result.active_job_count === "number" ? result.active_job_count : null,
          pendingApprovalSig: typeof result.pending_approval_sig === "string" ? result.pending_approval_sig : null,
          aiPreviewSig: typeof result.ai_preview_sig === "string" ? result.ai_preview_sig : null,
          processTraceLowDisk: typeof result.process_trace_low_disk === "boolean" ? result.process_trace_low_disk : null,
        };
        setMcpStatus((prev) => (JSON.stringify(prev) === JSON.stringify(nextMcp) ? prev : nextMcp));
        setVoiceStatus((prev) => (JSON.stringify(prev) === JSON.stringify(nextVoice) ? prev : nextVoice));
        setDryRunStatus((prev) => (JSON.stringify(prev) === JSON.stringify(nextDryRun) ? prev : nextDryRun));
        setUiPollHints((prev) =>
          prev.activeJobCount === nextHints.activeJobCount &&
          prev.pendingApprovalSig === nextHints.pendingApprovalSig &&
          prev.aiPreviewSig === nextHints.aiPreviewSig &&
          prev.processTraceLowDisk === nextHints.processTraceLowDisk
            ? prev
            : nextHints,
        );
        void hydrateMachineProfilesFromSystemInfo(result, { post: postJson });
        syncEngraveRouteFromSystemInfo(result.laser_engrave_route);
        syncTextOriginFromSystemInfo(result.laser_text_origin);
        const matGen = advanceMaterialWriteGeneration(
          materialWriteGenRef.current,
          result.material_write_generation,
        );
        materialWriteGenRef.current = matGen.next;
        if (matGen.changed) {
          notifyMaterialsUpdated();
        }
        if (!autoUpdateCheckedRef.current) {
          autoUpdateCheckedRef.current = true;
          if (result.auto_check_update && !isRemoteMode()) {
            void postJson("/api/system/check-update", {
              include_prerelease: Boolean(result.check_prerelease),
            }).then((up) => {
              if (!cancelled && up.ok && up.data?.success && up.data?.result?.has_update) {
                setStartupUpdate(up.data.result);
              }
            });
          }
        }
      }
    });
    if (!initialSystemSyncRef.current) {
      initialSystemSyncRef.current = true;
      void syncMcp();
    }
    const intervalMs = activeVoicePhase ? 240 : activeLaserLive ? 600 : connectedIdle ? 1500 : 3000;
    const timer = setInterval(() => {
      if (!document.hidden) void syncMcp();
    }, intervalMs);
    const handleVisibility = () => {
      if (!document.hidden) void syncMcp();
    };
    const handleDryRunChanged = (event) => {
      if (event?.detail && typeof event.detail === "object") {
        setDryRunStatus(event.detail);
      }
    };
    const handleJobWakeup = () => {
      if (!document.hidden) void syncMcp();
    };
    document.addEventListener("visibilitychange", handleVisibility);
    window.addEventListener("moss:dry-run-changed", handleDryRunChanged);
    window.addEventListener(JOB_WAKEUP_EVENT, handleJobWakeup);
    return () => {
      cancelled = true;
      controller?.abort();
      syncMcp.invalidate();
      clearInterval(timer);
      document.removeEventListener("visibilitychange", handleVisibility);
      window.removeEventListener("moss:dry-run-changed", handleDryRunChanged);
      window.removeEventListener(JOB_WAKEUP_EVENT, handleJobWakeup);
    };
  }, [activeVoicePhase, activeLaserLive, connectedIdle]);

  useEffect(() => installCardSpotlight(), []);

  // 设备空闲掉线巡检由后端独立守护线程 `moss-bg-guardian` 在后台周期执行并通过 `/api/system/info` 同步，前端不再另起网页轮询定时器；
  // 任务进行中或存在待确认停止任务时，顶栏硬件胶囊显式展示“状态未知”而非假装仍在线（A3）
  const hasInflightJob = Boolean(uiPollHints.activeJobCount) || activeJobs.length > 0;
  const topbarConnectionStatus =
    connectionStatus?.connected === true && hasInflightJob
      ? {
          ...connectionStatus,
          connected: null,
          summary: "任务进行中或待确认停机，暂停空闲在线检测",
        }
      : connectionStatus;

  useEffect(() => {
    // 仅在空闲时预热轻量页面；重型三维引擎（/twin）与 Excalidraw 画板（/draw）改为侧栏悬停或实际切换时按需加载
    const timer = setTimeout(() => {
      if (voiceEnabled) {
        void preloadRoute("/voice");
      }
      if (cameraEnabled) {
        void preloadRoute("/camera");
      }
      void preloadRoute("/material-lab");
      void preloadRoute("/ai");
    }, 800);
    return () => {
      clearTimeout(timer);
    };
  }, [voiceEnabled, cameraEnabled]);

  // 顶栏急停先读后端全局任务（含执行结果未知的作业），跨页面也可停止原目标；
  // 若后端仅有 unknown 待确认旧记录、停止失败、多任务无法确定或停的是其他设备，同时向当前页面的设备发送 0x18。
  // 2026-11-05：查询与写出都带短时限；后端任务通道 800ms 内没有结果就先让页面按本页目标补发，不再无限等待。
  // 2026-12-11：实际已连接设备（后端 target_key）只要没被页面认领、也不是后端刚停下的 running 任务设备，顶栏就直接补发 0x18；
  // 页面表单选中的通道可能不是实际连接的通道，查询失败、停止失败时也同样补发，不只弹提示。
  const estopBusy = useRef(false);
  const estopPressedAgain = useRef(false);
  const runTopbarEstop = useCallback(async () => {
    estopBusy.current = true;
    const run = beginEstopRun();
    let outcome;
    try {
      outcome = await trackEstop(() => triggerTopbarEmergencyStop(
        (path) => getJson(path, { timeoutMs: ESTOP_LOOKUP_TIMEOUT_MS }),
        sendEstopRequest,
        (opts) => requestEmergencyStop(opts),
        {
          connectedTarget: resolveConnectedFallbackEstopTarget(
            connectionStatusRef.current,
            readUnifiedConnection(),
          ),
        },
      ));
    } finally {
      // 请求结束即释放，提示框打开期间再次按急停也能立即重发
      estopBusy.current = false;
      // 等返回期间又按过：替用户再发一轮，不能只提示“还没有返回”就没了下文
      if (estopPressedAgain.current) {
        estopPressedAgain.current = false;
        void runTopbarEstop();
      }
    }
    if (outcome.untargeted) {
      // 一台都没停到：先提示用实体急停，补发的结果回来再顶替
      const several = outcome.kind === "ambiguous";
      const notice = several
        ? `检测到 ${outcome.jobs.length} 个可能仍在运行的任务。无法安全地猜测要停止哪台设备，请在对应任务中按急停；紧急情况使用实体急停。`
        : outcome.kind === "none"
          ? "没有找到正在下发的任务。如设备仍在运动或出光，请立即使用实体急停。"
          : "无法查询后端当前任务，不能确认软件急停能否发送。请立即使用实体急停。";
      const title = several ? "多个停止目标" : "停止状态未知";
      void showEstopResult(notice, { run, interim: true, title, tone: "warning" });
      const late = await trackEstop(() => outcome.untargeted);
      if (late.kind === "sent") {
        await showEstopResult(`${late.message || "急停 0x18 已写出"}。停止尚未确认，请现场检查机床状态；必要时按实体急停。${several ? notice : ""}`, { run, title: "已发送急停", tone: "warning" });
      } else {
        await showEstopResult(`${notice}\n补发急停没有成功：${late.message || "后端没有说明原因"}`, { run, title, tone: "error" });
      }
      return;
    }
    const fallback = outcome.connectedFallback;
    const fallbackSent = fallback?.kind === "sent";
    const fallbackMessage = fallback?.message || (fallbackSent ? "急停 0x18 已写出" : "急停发送失败");
    if (fallback && !fallbackSent) {
      await showEstopResult(`当前已连接设备：${fallbackMessage}。请立即使用实体急停，并检查设备连接。`, { run, title: "急停未确认", tone: "error" });
    }
    if (outcome.kind === "ambiguous") {
      // 本页即便已按自己的设备目标补发，其他任务仍未停止，必须提示
      await showEstopResult(
        outcome.pageHandled || fallbackSent
          ? `已按当前页面 / 已连接设备补发急停 0x18；另检测到 ${outcome.jobs.length} 个可能仍在运行的任务，无法安全地猜测其设备，请在对应任务中按急停；紧急情况使用实体急停。`
          : `检测到 ${outcome.jobs.length} 个可能仍在运行的任务。无法安全地猜测要停止哪台设备，请在对应任务中按急停；紧急情况使用实体急停。`,
        { run, title: "多个停止目标", tone: "warning" },
      );
      return;
    }
    if (outcome.pageHandled) {
      // 页面自己报告结果；已连接设备补发失败已在上面提示
      return;
    }
    const alsoConnected = fallbackSent ? `；另已向当前已连接设备补发：${fallbackMessage}` : "";
    if (outcome.kind === "sent") {
      await showEstopResult(`${outcome.message || "急停 0x18 已写出"}${alsoConnected}。停止尚未确认，请现场检查机床状态；必要时按实体急停。`, { run, title: "已发送急停", tone: "warning" });
    } else if (outcome.kind === "failed") {
      await showEstopResult(`${outcome.message || "急停发送失败"}${alsoConnected}。请立即使用实体急停，并检查设备连接。`, { run, title: "急停未确认", tone: "error" });
    } else if (fallbackSent) {
      const prefix = outcome.kind === "none" ? "" : "无法查询后端当前任务，已按当前已连接设备补发：";
      await showEstopResult(`${prefix}${fallbackMessage}。停止尚未确认，请现场检查机床状态；必要时按实体急停。`, { run, title: "已发送急停", tone: "warning" });
    }
  }, []);
  const handleGlobalEmergencyStop = useCallback(() => {
    // 先让所有等待确认的操作作废，再走停机；上一次急停请求还没返回时也照样作废
    announceEstopPressed();
    warnIfEstopUnanswered();
    if (estopBusy.current) estopPressedAgain.current = true;
    else void runTopbarEstop();
  }, [runTopbarEstop]);

  // 创作画板常驻（2026-11-17 r49 用户要求“切到主工作台再回去不要刷新掉”）：第一次打开后一直挂着，
  // 切页只隐藏画板并保留界面状态。隐藏时只为在途作业认领急停目标，当前可见页面仍可处理自己的设备。
  const [drawMounted, setDrawMounted] = useState(currentPath === "/draw");
  useEffect(() => {
    if (currentPath === "/draw") setDrawMounted(true);
  }, [currentPath]);
  const drawActive = currentPath === "/draw";

  const navigateTo = (path) => {
    if (window.location.pathname !== path) changeRoute(path, "push");
  };

  // 安卓返回键（MainActivity.kt 调用）：先关最上层弹窗，再回上一页。返回 false 时由外壳把 App 退到后台，不结束进程
  useEffect(() => {
    window.__mossHandleBack = () => {
      const layer = closeTopLayer();
      if (layer !== "none") return layer === "closed";
      if (currentPath === "/") return false;
      if (route.index > 0) window.history.back();
      else changeRoute("/", "push");
      return true;
    };
    return () => {
      delete window.__mossHandleBack;
    };
  }, [currentPath, route.index, changeRoute]);

  // 全局醒目提示（融合技术书 r89）：只展示与导航，按钮 / 系统通知只把用户带到现有界面，不替用户做任何决定
  const openApprovalsRef = useRef(openApprovals);
  openApprovalsRef.current = openApprovals;
  const navigateToRef = useRef(navigateTo);
  navigateToRef.current = navigateTo;
  const goToAlertTarget = useCallback((target) => {
    if (!target) return;
    if (target.kind === "ack-air-off" && Array.isArray(target.jobIds)) {
      void Promise.all(
        target.jobIds
          .filter((id) => typeof id === "string" && id.trim())
          .map((id) => postJson("/api/jobs/acknowledge-stop", { job_id: id.trim(), confirmed: true })),
      );
      return;
    }
    if (target.kind === "approvals") {
      openApprovalsRef.current();
    } else if (target.kind === "path" && typeof target.path === "string") {
      navigateToRef.current(target.path);
    } else if (target.kind === "voice") {
      requestVoiceGoto({ tab: target.tab, group: target.group, target: target.target });
      navigateToRef.current("/voice");
    }
  }, []);
  const handleJumpToSlot = useCallback((slotId) => {
    if (!slotId) return;
    setShowSettingsModal(false);
    if (slotId === "draw_image" || slotId === "draw_text") {
      setDrawAiSlotJump({ slotId, nonce: Date.now() });
      navigateToRef.current("/draw");
      return;
    }
    if (slotId === "laser_feedback") {
      if (voiceEnabled) {
        const isOfficial = voiceStatusRef.current?.mode === "official";
        requestVoiceGoto(
          isOfficial
            ? { tab: "service", group: "official-jev" }
            : { tab: "models", group: "builtin-model-jev" },
        );
        navigateToRef.current("/voice");
      } else {
        writeFoldOpen("settings-jev", true);
        setShowSettingsModal(true);
        requestAnimationFrame(() => {
          document.getElementById("settings-jev")?.scrollIntoView({ behavior: "smooth", block: "nearest" });
        });
      }
      return;
    }
    if (voiceEnabled) {
      const voiceSlotGroupMap = {
        voice_asr: "builtin-model-asr",
        voice_llm: "builtin-model-llm",
        voice_tts: "builtin-model-tts",
        voice_vision: "vision",
        voice_jev: "builtin-model-jev",
      };
      const group = voiceSlotGroupMap[slotId];
      if (group) {
        requestVoiceGoto({ tab: "models", group });
        navigateToRef.current("/voice");
      }
    }
  }, [voiceEnabled]);
  const isDesktopWritable =
    hasDesktopSession()
    && !isReadOnlyReferenceClient()
    && dryRunStatus?.can_edit_operator_settings !== false;
  const { stack: alertStack, dismiss: dismissAlertItem } = useAlerts({
    voiceEnabled,
    approvalSig: uiPollHints.pendingApprovalSig,
    jobViews: activeJobs,
    manualAirOff: manualAirOffAlerts,
    systemVoice: voiceStatus,
    systemLowDisk: uiPollHints.processTraceLowDisk,
    onNavigate: goToAlertTarget,
  });
  // 审批卡已经打开时，“有请求等待批准”的提示就是多余的，先收起；关掉审批卡后若仍有待批准会重新显示
  const { shown: shownAlerts, more: moreAlerts } = visibleAlerts(alertStack, {
    hideKeys: approvalOpen ? ["approvals"] : [],
  });
  const handleAlertAction = useCallback(
    (item) => {
      const target = item?.target;
      const alreadyAtPath =
        target?.kind === "path" &&
        typeof target.path === "string" &&
        (currentPath === target.path || window.location.pathname === target.path);
      goToAlertTarget(target);
      if (alreadyAtPath) {
        mainRef.current?.scrollTo({ top: 0, behavior: "smooth" });
        window.scrollTo?.({ top: 0, behavior: "smooth" });
      }
      if (item?.key && dismissOnAction(item)) {
        dismissAlertItem(item.key);
      }
    },
    [currentPath, dismissAlertItem, goToAlertTarget],
  );

  return (
    <HostPageContext.Provider value={currentPath}>
    <div className={`laser-app-root ob-shell boot-box${sideCollapsed && !phone ? " ob-shell--side-collapsed" : ""}`}>
      <CyberBackground />
      <SideNav
        currentPath={currentPath}
        phone={phone}
        onNavigate={navigateTo}
        onPreload={preloadRoute}
        onAuthClick={() => setShowAuthModal(true)}
        onSettingsClick={() => setShowSettingsModal(true)}
        showVoice={voiceEnabled}
        showCamera={cameraEnabled}
        mcpStatus={mcpStatus}
        voiceStatus={voiceStatus}
        approvalCount={approvalCount}
        connectionStatus={connectionStatus}
        activeJobs={activeJobs}
        collapsed={sideCollapsed}
        onToggleCollapsed={toggleSideCollapsed}
      />
      <div className="ob-main" ref={mainRef} tabIndex={-1}>
        <Navbar
          currentPath={currentPath}
          onNavigate={navigateTo}
          onHardwareClick={openConnectionModal}
          onMcpClick={() => (voiceEnabled ? navigateTo("/voice") : setShowSettingsModal(true))}
          mcpClickHint={voiceEnabled ? "点击打开语音中心" : "点击打开偏好设置"}
          connectionStatus={topbarConnectionStatus}
          mcpStatus={mcpStatus}
          voiceStatus={voiceStatus}
          onEmergencyStop={handleGlobalEmergencyStop}
          showApprovals={approvalsEnabled}
          approvalCount={approvalCount}
          onApprovalsClick={openApprovals}
          dryRunStatus={dryRunStatus}
          onDryRunClick={() => {
            navigateTo("/ai");
          }}
          compact={topCompact && !phone}
          phoneActions={
            phone
              ? {
                  onSettingsClick: () => setShowSettingsModal(true),
                  onAuthClick: voiceEnabled ? null : () => setShowAuthModal(true),
                }
              : null
          }
          onToggleCompact={phone ? null : toggleTopCompact}
          updateNotice={
            startupUpdate?.has_update && !isRemoteMode() && dismissedUpdateVersion !== startupUpdate.latest_version ? (
              // 新版本提示收进顶栏一个小胶囊（2026-11-07 布局优化），不再单独占一整行
              <div className="app-update-banner" id="app-update-banner" role="status"
                title={startupUpdate.current_version ? `当前 v${startupUpdate.current_version}` : undefined}>
                <span className="app-update-banner-text">
                  新版本 <strong className="mono">MOSS v{startupUpdate.latest_version}</strong>
                  {startupUpdate.prerelease ? " · 预览版" : ""}
                </span>
                <button
                  type="button"
                  className="app-update-banner-btn"
                  id="app-update-banner-open"
                  onClick={() => {
                    writeFoldOpen("settings-update", true);
                    setFocusUpdateSection(true);
                    setShowSettingsModal(true);
                  }}
                >
                  {appUpdateAvailable() ? "立即更新" : "查看"}
                </button>
                <button
                  type="button"
                  className="app-update-banner-dismiss"
                  id="app-update-banner-dismiss"
                  aria-label="稍后提醒"
                  title="稍后提醒"
                  onClick={() => setDismissedUpdateVersion(startupUpdate.latest_version)}
                >
                  ×
                </button>
              </div>
            ) : null
          }
        />

        <AlertStack shown={shownAlerts} more={moreAlerts} onAction={handleAlertAction} onDismiss={dismissAlertItem} />

        {drawMounted ? (
          <div
            className="main-content-viewport"
            id="draw-keepalive"
            role={drawActive ? "main" : undefined}
            aria-hidden={drawActive ? undefined : true}
            style={drawActive ? undefined : { display: "none" }}
          >
            <Suspense
              fallback={
                <div className="ob-page ob-route-loading" aria-busy="true">
                  <div className="ob-card ob-route-loading-card">
                    <span className="ob-route-spinner" aria-hidden="true" />
                    <span>正在载入工作区…</span>
                  </div>
                </div>
              }
            >
              <DrawPage
                onNavigate={navigateTo}
                active={drawActive}
                connectionStatus={connectionStatus}
                setConnectionStatus={setConnectionStatus}
                onOpenConnection={openConnectionModal}
                activeJobs={activeJobs}
                dryRunStatus={dryRunStatus}
                aiSlotJump={drawAiSlotJump}
                onAiSlotJumpHandled={clearDrawAiSlotJump}
              />
            </Suspense>
          </div>
        ) : null}

        {drawActive ? null : (
        <main className="main-content-viewport" key={currentPath}>
          <Suspense
            fallback={
              <div className="ob-page ob-route-loading" aria-busy="true">
                <div className="ob-card ob-route-loading-card">
                  <span className="ob-route-spinner" aria-hidden="true" />
                  <span>正在载入工作区…</span>
                </div>
              </div>
            }
          >
            {currentPath === "/material-lab" && (
              <MaterialLabPage
                onNavigate={navigateTo}
                connectionStatus={connectionStatus}
                setConnectionStatus={setConnectionStatus}
                onOpenConnection={openConnectionModal}
                dryRunStatus={dryRunStatus}
              />
            )}
            {currentPath === "/twin" && (
              <TwinPage
                onNavigate={navigateTo}
                connectionStatus={connectionStatus}
                setConnectionStatus={setConnectionStatus}
                onOpenConnection={openConnectionModal}
              />
            )}
            {currentPath === "/ai" && (
              <VoiceErrorBoundary onBack={navigateTo}>
                <AiCenterPage
                  onNavigate={navigateTo}
                  voiceEnabled={voiceEnabled}
                  voiceMode={voiceStatus?.mode ?? null}
                  connectionStatus={connectionStatus}
                  hasActiveJob={hasInflightJob}
                  dryRunStatus={dryRunStatus}
                  onDryRunChange={setDryRunStatus}
                  onOpenConnection={openConnectionModal}
                  onLog={emitDeviceLog}
                />
              </VoiceErrorBoundary>
            )}
            {currentPath === "/camera" && cameraEnabled && (
              <VoiceErrorBoundary onBack={navigateTo}>
                <CameraPage
                  onNavigate={navigateTo}
                  voiceMode={voiceStatus?.mode ?? null}
                  isDesktop={voiceEnabled}
                  hasXiaozhi={voiceEnabled}
                  isRemote={isReadOnlyReferenceClient()}
                  isAndroid={isAndroidClient()}
                />
              </VoiceErrorBoundary>
            )}
            {currentPath === "/voice" && voiceEnabled && (
              <VoiceErrorBoundary onBack={navigateTo}>
                <VoicePage
                  mcpStatus={mcpStatus}
                  approvalCount={approvalCount}
                  onNavigate={navigateTo}
                />
              </VoiceErrorBoundary>
            )}
            {currentPath === "/" && (
              <HomePage
                onNavigate={navigateTo}
                connectionStatus={connectionStatus}
                setConnectionStatus={setConnectionStatus}
                dryRunStatus={dryRunStatus}
                onOpenConnection={openConnectionModal}
                mcpStatus={mcpStatus}
                voiceStatus={voiceStatus}
                onOpenVoice={voiceEnabled ? () => navigateTo("/voice") : null}
                activeJobs={activeJobs}
              />
            )}
          </Suspense>
        </main>
        )}
      </div>

      <AuthModal
        visible={showAuthModal}
        onClose={() => setShowAuthModal(false)}
        onAuthenticated={() => setShowAuthModal(false)}
      />

      <DeviceConnectionModal
        visible={showConnectionModal}
        onClose={() => setShowConnectionModal(false)}
        onNavigate={navigateTo}
        connectionStatus={connectionStatus}
        setConnectionStatus={setConnectionStatus}
        onLog={emitDeviceLog}
        hasActiveJob={hasInflightJob}
      />

      <SettingsModal
        visible={showSettingsModal}
        onClose={() => {
          setShowSettingsModal(false);
          setFocusUpdateSection(false);
        }}
        initialUpdateReport={startupUpdate}
        focusUpdateSection={focusUpdateSection}
        onUpdateReport={setStartupUpdate}
        onOpenVoice={
          voiceEnabled
            ? () => {
                setShowSettingsModal(false);
                navigateTo("/voice");
              }
            : null
        }
      />

      <KeyManagerDrawer
        disabled={!isDesktopWritable}
        onJumpToSlot={handleJumpToSlot}
      />

      <CloseConfirmModal
        visible={showCloseModal}
        onClose={() => setShowCloseModal(false)}
        onConfirm={handleCloseConfirm}
      />

      <ApprovalCenter
        open={approvalOpen}
        onOpenChange={setApprovalOpen}
        onPendingCountChange={setApprovalCount}
        onPendingTargetsChange={setPendingApprovalTargets}
        pendingApprovalSig={uiPollHints.pendingApprovalSig}
        dryRunStatus={dryRunStatus}
      />

      <AiPreviewCenter
        pendingApprovalTargets={pendingApprovalTargets}
        onWaitingChange={setAiPreviewWaiting}
        reopenNonce={aiPreviewReopen}
        onOpenConnection={openConnectionModal}
        aiPreviewSig={uiPollHints.aiPreviewSig}
        connectionStatus={connectionStatus}
        dryRunStatus={dryRunStatus}
      />

      <VoiceDeviceAllowModal
        voiceEnabled={voiceEnabled}
        voiceStatus={voiceStatus}
        currentPath={currentPath}
      />

      <DialogEstop />

      {/* 右下角浮层堆叠：小智雕刻同步小窗在上，雕刻任务浮层在下，互不遮挡 */}
      <div className="float-dock-stack">
        <VoiceActivityDock
          voiceEnabled={voiceEnabled}
          voiceStatus={voiceStatus}
          currentPath={currentPath}
          jobs={activeJobs}
          previewWaiting={aiPreviewWaiting}
          onOpenPreview={reopenAiPreview}
          approvalWaiting={approvalOpen ? 0 : approvalCount}
          onOpenApprovals={openApprovals}
        />
        <JobProgressDock
          activeJobCount={uiPollHints.activeJobCount}
          liveMachineStatus={connectionStatus?.connected ? connectionStatus?.liveStatus || null : null}
          connectionForm={{
            connection_mode: globalConnMode,
            port: globalSerialPort,
            baudrate: globalBaudrate,
            network_host: globalNetworkHost,
            network_telnet_port: globalTelnetPort,
          }}
          onJobsChange={setActiveJobs}
          onAirAlertsChange={setManualAirOffAlerts}
        />
      </div>

      <ObsidianSelectHost />

      <AppDialogHost />
    </div>
    </HostPageContext.Provider>
  );
}

installErrorReporter();
installPhoneLayout();
const root = createRoot(document.getElementById("root"));
initializeBackendOrigin()
  // 桌面会话取不到（浏览器、Android、后端未开启会话）不影响启动
  .then(() => refreshDesktopSession())
  .then(() => {
    const ve = isVoiceCenterAvailable();
    return preloadRoute(pathToRoute(window.location.pathname, ve, detectCameraEnabled(ve)));
  })
  .then(() => root.render(<App />))
  .catch((error) => {
    console.error("后端启动失败", error);
    const remote = isRemoteMode();
    const tauriInvoke = !remote && typeof window.__TAURI__?.core?.invoke === "function"
      ? window.__TAURI__.core.invoke
      : null;
    function BootErrorView() {
      const [logNotice, setLogNotice] = useState("");
      const openAppLogs = async () => {
        if (!tauriInvoke) return;
        setLogNotice("");
        try {
          await tauriInvoke("open_app_log_dir");
        } catch (openErr) {
          setLogNotice(String(openErr?.message ?? openErr));
        }
      };
      return (
        <main role="alert" className="boot-grid">
          <h1 className="boot-heading">{remote ? "无法连接电脑 MOSS" : "MOSS 后端无法启动"}</h1>
          <p>{remote ? "手机当前设置为连接电脑上的 MOSS。" : "无法连接本机服务，请检查是否已有 MOSS 实例运行。"}</p>
          {backendStartupErrorText(error) && (
            <pre className="boot-code">
              {backendStartupErrorText(error)}
            </pre>
          )}
          <div className="voice-actions">
            <button type="button" onClick={() => window.location.reload()}>重试</button>
            {tauriInvoke && (
              <button type="button" id="boot-open-app-log" className="boot-btn" onClick={() => void openAppLogs()}>
                打开日志文件夹
              </button>
            )}
            {remote && (
              <button
                type="button"
                className="boot-btn"
                onClick={() => {
                  clearRemoteOrigin();
                  window.location.reload();
                }}
              >
                改用手机本机模式
              </button>
            )}
          </div>
          {logNotice && <p role="status">{logNotice}</p>}
        </main>
      );
    }
    root.render(<BootErrorView />);
  });

import { useMemo, useState, useEffect, useRef, useCallback } from "react";
import { useDeviceConnection } from "../../shared/device/useDeviceConnection.js";
import { connectionSummaryView, readWorkspaceLimitsStore, WORKSPACE_LIMITS_EVENT, resolveWorkspaceLimitsForTarget, readMachineFeaturesStore, MACHINE_FEATURES_EVENT, resolveMachineFeaturesForTarget, connectionTargetKey, readUnifiedConnection, probeControllerConnection, syncHardwareWorkspaceLimits, syncHardwareMachineFeatures, emitDeviceLog } from "../../shared/device/deviceConnection.js";
import { canEditMachineProfiles, MACHINE_PROFILE_EVENT, saveManualWorkspaceLimits, resetManualWorkspaceLimits, applyAuthoritativeMachineProfilesSnapshot, clearTargetMachineProfile } from "../../shared/device/machineProfileSync.js";
import { resolveTwinChannelSyncState, validateManualTravelInput, MAX_XY_TRAVEL_MM, removePendingTravelField, mergePendingTravelPatch, parseGrblStatusReport, buildTwinConnectionPayload } from "./twinState.js";
import { showAlert } from "../../ui/appDialog.js";
import { useTwinJobStream } from "./useTwinJobStream.js";
import { postJson, DEFAULT_READ_TIMEOUT_MS } from "../../api/client.js";
import { writeMachineMotion } from "../../shared/materials/fillOptions.js";
import { recordControllerOverride } from "../../shared/engrave/workbenchParams.js";

export function useTwinMachine({ connectionStatus, selectedWorkflowId, driveMode, setConnectionStatus }) {
  const {
    connectionMode,
    serialPort,
    baudrate,
    networkHost,
    telnetPort,
  } = useDeviceConnection();
  const connectionView = connectionSummaryView(
    {
      connection_mode: connectionMode,
      port: serialPort,
      baudrate,
      network_host: networkHost,
      network_telnet_port: telnetPort,
    },
    connectionStatus,
  );
  // 控制器硬件行程与固件能力（同一连接目标按“手填 → 固件 → 默认 100×100mm”取值）
  const currentConnForm = useMemo(
    () => ({
      connection_mode: connectionMode,
      port: serialPort,
      baudrate: String(baudrate),
      network_host: networkHost,
      network_telnet_port: String(telnetPort),
    }),
    [connectionMode, serialPort, baudrate, networkHost, telnetPort],
  );
  const [workspaceLimitsStore, setWorkspaceLimitsStore] = useState(() => readWorkspaceLimitsStore());
  const [canEditProfiles, setCanEditProfiles] = useState(() => canEditMachineProfiles());
  useEffect(() => {
    const onLimits = (e) => {
      if (e?.detail) setWorkspaceLimitsStore(e.detail);
      setCanEditProfiles(canEditMachineProfiles());
    };
    const onProfile = () => {
      setWorkspaceLimitsStore(readWorkspaceLimitsStore());
      setCanEditProfiles(canEditMachineProfiles());
    };
    window.addEventListener(WORKSPACE_LIMITS_EVENT, onLimits);
    window.addEventListener(MACHINE_PROFILE_EVENT, onProfile);
    return () => {
      window.removeEventListener(WORKSPACE_LIMITS_EVENT, onLimits);
      window.removeEventListener(MACHINE_PROFILE_EVENT, onProfile);
    };
  }, []);
  const machineLimits = useMemo(
    () => resolveWorkspaceLimitsForTarget(workspaceLimitsStore, currentConnForm),
    [workspaceLimitsStore, currentConnForm],
  );

  const [featuresStore, setFeaturesStore] = useState(() => readMachineFeaturesStore());
  useEffect(() => {
    const onFeatures = (e) => {
      if (e?.detail) setFeaturesStore(e.detail);
    };
    window.addEventListener(MACHINE_FEATURES_EVENT, onFeatures);
    return () => window.removeEventListener(MACHINE_FEATURES_EVENT, onFeatures);
  }, []);
  const storedFeatures = useMemo(
    () => resolveMachineFeaturesForTarget(featuresStore, currentConnForm),
    [featuresStore, currentConnForm],
  );
  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;
  const channelSync = useMemo(
    () => resolveTwinChannelSyncState(connectionStatus, currentConnForm),
    [connectionStatus, currentConnForm],
  );
  const [liveFeatures, setLiveFeatures] = useState(() => channelSync.liveFeatures);
  const connTargetKey = connectionTargetKey(currentConnForm);
  const prevConnTargetRef = useRef(connTargetKey);
  const [telemetry, setTelemetry] = useState(() => parseGrblStatusReport(""));
  const [pollingTelemetry, setPollingTelemetry] = useState(false);
  const [probingDevice, setProbingDevice] = useState(false);
  const [lastTelemetryAt, setLastTelemetryAt] = useState(null);

  useEffect(() => {
    if (prevConnTargetRef.current !== connTargetKey) {
      prevConnTargetRef.current = connTargetKey;
      setLiveFeatures(null);
      setTelemetry(parseGrblStatusReport(""));
      setLastTelemetryAt(null);
    }
  }, [connTargetKey]);
  useEffect(() => {
    if (!channelSync.channelConnected) {
      setLiveFeatures(null);
      return;
    }
    if (connectionStatus && "features" in connectionStatus) {
      setLiveFeatures(connectionStatus.features || null);
    }
  }, [channelSync.channelConnected, connectionStatus]);
  const machineFeatures = channelSync.channelConnected ? (liveFeatures || storedFeatures) : null;

  const [travelDraft, setTravelDraft] = useState({ x: null, y: null });
  const travelSaveTimerRef = useRef(null);
  const pendingTravelSaveRef = useRef(null);

  const commitManualWorkspaceLimits = useCallback(async (patch, targetOverride = undefined) => {
    const target = targetOverride ?? readUnifiedConnection();
    const res = await saveManualWorkspaceLimits(patch, target);
    setWorkspaceLimitsStore(readWorkspaceLimitsStore());
    if (!res.ok && !res.skipped) {
      void showAlert(res.error || "保存手填行程失败", { title: "行程未保存", tone: "warning" });
    }
  }, []);

  const flushPendingTravelSave = useCallback(() => {
    if (travelSaveTimerRef.current !== null) {
      clearTimeout(travelSaveTimerRef.current);
      travelSaveTimerRef.current = null;
    }
    const pending = pendingTravelSaveRef.current;
    pendingTravelSaveRef.current = null;
    if (pending) {
      void commitManualWorkspaceLimits(pending.patch, pending.target);
    }
  }, [commitManualWorkspaceLimits]);

  const [travelInputError, setTravelInputError] = useState({ x: "", y: "" });

  useEffect(() => {
    flushPendingTravelSave();
    setTravelDraft({ x: null, y: null });
    setTravelInputError({ x: "", y: "" });
  }, [connTargetKey, flushPendingTravelSave]);

  useEffect(() => () => flushPendingTravelSave(), [flushPendingTravelSave]);

  const updateManualWorkspaceLimits = useCallback((patch) => {
    if (!canEditMachineProfiles()) return;
    if (travelSaveTimerRef.current !== null) {
      clearTimeout(travelSaveTimerRef.current);
      travelSaveTimerRef.current = null;
    }
    pendingTravelSaveRef.current = null;
    setTravelDraft({ x: null, y: null });
    setTravelInputError({ x: "", y: "" });
    void commitManualWorkspaceLimits(patch, readUnifiedConnection());
  }, [commitManualWorkspaceLimits]);
  const handleManualTravelInput = useCallback((axis, raw) => {
    if (!canEditMachineProfiles()) return;
    setTravelDraft((prev) => ({ ...prev, [axis]: raw }));
    const field = axis === "x" ? "x_travel_mm" : "y_travel_mm";
    const check = validateManualTravelInput(raw, { minMm: 20, maxMm: MAX_XY_TRAVEL_MM });
    if (!check.ok) {
      setTravelInputError((prev) => ({ ...prev, [axis]: check.error }));
      pendingTravelSaveRef.current = removePendingTravelField(pendingTravelSaveRef.current, field);
      if (!pendingTravelSaveRef.current && travelSaveTimerRef.current !== null) {
        clearTimeout(travelSaveTimerRef.current);
        travelSaveTimerRef.current = null;
      }
      return;
    }
    setTravelInputError((prev) => (prev[axis] ? { ...prev, [axis]: "" } : prev));
    pendingTravelSaveRef.current = mergePendingTravelPatch(
      pendingTravelSaveRef.current,
      readUnifiedConnection(),
      field,
      check.value,
    );
    if (travelSaveTimerRef.current !== null) clearTimeout(travelSaveTimerRef.current);
    travelSaveTimerRef.current = setTimeout(() => {
      flushPendingTravelSave();
    }, 300);
  }, [flushPendingTravelSave]);
  const handleRestoreHardwareLimits = useCallback(async () => {
    if (!canEditMachineProfiles()) return;
    if (travelSaveTimerRef.current !== null) {
      clearTimeout(travelSaveTimerRef.current);
      travelSaveTimerRef.current = null;
    }
    pendingTravelSaveRef.current = null;
    setTravelDraft({ x: null, y: null });
    setTravelInputError({ x: "", y: "" });
    const res = await resetManualWorkspaceLimits(readUnifiedConnection());
    setWorkspaceLimitsStore(readWorkspaceLimitsStore());
    if (!res.ok && !res.skipped) {
      void showAlert(res.error || "恢复固件行程失败", { title: "未恢复行程", tone: "warning" });
    }
  }, []);
  // 任务实时下发同步状态（由 useTwinJobStream 统一管理 SSE 订阅与 1s 轮询降级）
  const {
    status: jobStatus,
    setStatus: setJobStatus,
    sendResult: jobSendResult,
    setSendResult: setJobSendResult,
    isRunning: isJobRunning,
  } = useTwinJobStream({
    workflowId: selectedWorkflowId,
    enabled: driveMode === "job",
    enabledWhenRunning: driveMode === "telemetry",
    initialStatus: "preview_ready",
    initialSendResult: null,
    getConnectionStatus: () => connectionStatusRef.current,
    onTelemetry: (parsed) => {
      setTelemetry((prev) => (prev?.raw === parsed.raw ? prev : parsed));
      if (parsed?.online) setLastTelemetryAt(new Date().toLocaleTimeString());
    },
  });

  // 多设备同连单台激光机时，仅在所选通道与已连接目标一致时同步后台单字节 `?` 的实时 `<...>` 报文；
  // 切到未连接通道或断开连接时清空实时坐标与外设并停掉自动刷新（同目标断连保留最后采样时间），避免跨通道串台。
  useEffect(() => {
    if (!channelSync.channelConnected) {
      setPollingTelemetry(false);
      telemetryAbortRef.current?.abort();
      telemetryAbortRef.current = null;
      setTelemetry((prev) => (prev?.online || prev?.raw ? parseGrblStatusReport("") : prev));
      return;
    }
    const raw = channelSync.liveStatusRaw;
    if (!raw) return;
    const parsed = parseGrblStatusReport(raw);
    if (!parsed?.valid) return;
    setTelemetry((prev) => (prev?.raw === parsed.raw ? prev : parsed));
    setLastTelemetryAt(new Date().toLocaleTimeString());
  }, [channelSync.channelConnected, channelSync.liveStatusRaw]);

  // 读取工作台保存的连接参数
  // 存储被禁用时读取会抛错；急停路径也会调用这里，必须退回空目标而不是中断（2026-11-05）
  const getConnectionPayload = useCallback(() => {
    const saved = readUnifiedConnection();
    return buildTwinConnectionPayload({
      mode: saved.connection_mode,
      port: saved.port,
      baudrate: Number(saved.baudrate) || 115200,
      networkHost: saved.network_host,
      telnetPort: Number(saved.network_telnet_port) || 23,
    });
  }, []);

  const effectiveTelemetry = useMemo(
    () => (channelSync.channelConnected ? telemetry : parseGrblStatusReport("")),
    [channelSync.channelConnected, telemetry],
  );

  const mountedRef = useRef(true);
  const telemetrySeqRef = useRef(0);
  const telemetryAbortRef = useRef(null);
  const telemetryInFlightRef = useRef(false);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      telemetrySeqRef.current += 1;
      telemetryInFlightRef.current = false;
      telemetryAbortRef.current?.abort();
      telemetryAbortRef.current = null;
    };
  }, []);

  // 同步机台物理行程与外设能力 (/api/connection/check)
  const handleSyncMachineCapabilities = async () => {
    if (probingDevice) return;
    setProbingDevice(true);
    try {
      const conn = readUnifiedConnection();
      const payloadSnap = JSON.stringify(getConnectionPayload());
      const outcome = await probeControllerConnection(postJson, conn);
      if (!mountedRef.current || payloadSnap !== JSON.stringify(getConnectionPayload())) return;
      if (outcome.connected) {
        let syncedSwapNotice = "";
        if (!outcome.deferredHandshake) {
          if (outcome.machineProfiles) {
            applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
          }
          const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, conn, undefined, outcome.handshakeMeta);
          syncedSwapNotice = synced?.identity_changed_notice || "";
          syncHardwareMachineFeatures(outcome.status?.features ?? null, conn);
          writeMachineMotion(outcome.machineLimits, conn);
          setWorkspaceLimitsStore(readWorkspaceLimitsStore());
          setFeaturesStore(readMachineFeaturesStore());
          if (syncedSwapNotice) {
            if (!outcome.profileClearedByBackend) {
              void clearTargetMachineProfile(conn);
            }
            emitDeviceLog("DEVICE", syncedSwapNotice, "warn");
          }
          setLiveFeatures(outcome.status?.features || null);
        }
        setConnectionStatus?.({
          ...outcome.status,
          summary: syncedSwapNotice ? `${outcome.status.summary}；${syncedSwapNotice}` : outcome.status.summary,
        });
      } else {
        setConnectionStatus?.(outcome.status);
        setLiveFeatures(null);
        setTelemetry(parseGrblStatusReport("", outcome.text));
      }
    } catch (err) {
      if (!mountedRef.current) return;
      const msg = err?.message || "读取实机行程异常";
      setConnectionStatus?.({
        connected: false,
        summary: msg,
        checkedAt: Date.now(),
        isFluidnc: false,
        features: null,
      });
      setLiveFeatures(null);
      setTelemetry(parseGrblStatusReport("", msg));
    } finally {
      if (mountedRef.current) setProbingDevice(false);
    }
  };

  // 单次采样控制器 GRBL 实时状态 (/api/safe-action { action: "status" })
  // safety.md：仅在所选通道已连接且与全局已连接目标一致时才请求，禁止向未握手串口发 status 触发 DTR 复位；
  // 带 AbortController、超时上限、单调序号与卸载守卫，防止慢回包卸载或切通道后污染全局 connectionStatus。
  const sampleControllerStatus = useCallback(async (silent = false) => {
    const liveForm = readUnifiedConnection();
    const sync = resolveTwinChannelSyncState(connectionStatusRef.current, liveForm);
    if (!sync.canSampleTelemetry) {
      setPollingTelemetry(false);
      if (!silent) {
        setTelemetry(parseGrblStatusReport("", sync.reason));
      }
      return null;
    }
    const queriedTargetKey = connectionTargetKey(liveForm);
    const seq = ++telemetrySeqRef.current;
    telemetryAbortRef.current?.abort();
    const controller = new AbortController();
    telemetryAbortRef.current = controller;
    telemetryInFlightRef.current = true;
    try {
      const payload = {
        ...getConnectionPayload(),
        action: "status",
      };
      const res = await postJson("/api/safe-action", payload, {
        signal: controller.signal,
        timeoutMs: DEFAULT_READ_TIMEOUT_MS,
      });
      const postForm = readUnifiedConnection();
      const postSync = resolveTwinChannelSyncState(connectionStatusRef.current, postForm);
      if (
        !mountedRef.current
        || telemetrySeqRef.current !== seq
        || !postSync.canSampleTelemetry
        || connectionTargetKey(postForm) !== queriedTargetKey
      ) {
        return null;
      }
      if (res.ok && res.data?.success) {
        const detail = res.data.detail ?? res.data.result;
        const parsed = parseGrblStatusReport(detail, String(res.data.result || ""));
        recordControllerOverride(postForm, parsed);
        setTelemetry(parsed);
        if (parsed.online) {
          setLastTelemetryAt(new Date().toLocaleTimeString());
          setConnectionStatus?.((prev) =>
            resolveTwinChannelSyncState(prev, postForm).channelConnected
              ? {
                  ...prev,
                  summary: `状态 ${parsed.state}`,
                  checkedAt: Date.now(),
                }
              : prev,
          );
        }
        return parsed;
      }
      const msg = res.data?.result || "控制器未返回实时状态报告";
      setTelemetry(parseGrblStatusReport("", msg));
    } catch (err) {
      if (!mountedRef.current || telemetrySeqRef.current !== seq) return null;
      setTelemetry(parseGrblStatusReport("", err?.message || "状态查询异常"));
    } finally {
      if (telemetryAbortRef.current === controller) {
        telemetryAbortRef.current = null;
      }
      if (telemetrySeqRef.current === seq) {
        telemetryInFlightRef.current = false;
      }
    }
    return null;
  }, [getConnectionPayload, setConnectionStatus]);

  // 周期只读遥测采样 (每 2 秒一次，仅当所选通道已连接时运行)
  useEffect(() => {
    if (!pollingTelemetry || !channelSync.canSampleTelemetry) return undefined;
    let cancelled = false;
    let timer = null;
    let pollGen = 0;

    const loop = async () => {
      if (telemetryInFlightRef.current) {
        if (!cancelled && !document.hidden) {
          clearTimeout(timer);
          timer = setTimeout(loop, 2000);
        }
        return;
      }
      const myGen = ++pollGen;
      clearTimeout(timer);
      await sampleControllerStatus(true);
      if (!cancelled && myGen === pollGen && !document.hidden) {
        clearTimeout(timer);
        timer = setTimeout(loop, 2000);
      }
    };
    const onVisibility = () => {
      if (!cancelled && !document.hidden) {
        void loop();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    void loop();
    return () => {
      cancelled = true;
      pollGen += 1;
      telemetrySeqRef.current += 1;
      telemetryInFlightRef.current = false;
      telemetryAbortRef.current?.abort();
      telemetryAbortRef.current = null;
      if (timer) clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [pollingTelemetry, channelSync.canSampleTelemetry, sampleControllerStatus]);

  return {
    machineLimits,
    jobSendResult,
    effectiveTelemetry,
    isJobRunning,
    jobStatus,
    setJobStatus,
    setJobSendResult,
    setTelemetry,
    setLastTelemetryAt,
    machineFeatures,
    channelSync,
    sampleControllerStatus,
    connectionView,
    lastTelemetryAt,
    pollingTelemetry,
    setPollingTelemetry,
    updateManualWorkspaceLimits,
    canEditProfiles,
    handleRestoreHardwareLimits,
    handleSyncMachineCapabilities,
    probingDevice,
    travelDraft,
    handleManualTravelInput,
    flushPendingTravelSave,
    travelInputError,
    setTravelDraft,
  };
}

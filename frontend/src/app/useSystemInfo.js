import { useEffect, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, JOB_WAKEUP_EVENT, getJson, postJson } from "../api/client.js";
import { syncLaunchGeneration } from "../shared/job/approvalJobMonitor.js";
import { isRemoteMode } from "../shared/api/authSession.js";
import { emitDeviceLog, syncVerifiedCapabilitiesFromSystemInfo } from "../shared/device/deviceConnection.js";
import { writeMachineMotion } from "../shared/materials/fillOptions.js";
import { hydrateMachineProfilesFromSystemInfo } from "../shared/device/machineProfileSync.js";
import { advanceMaterialWriteGeneration, notifyMaterialsUpdated } from "../shared/materials/materialSelectState.js";
import { createPollRunner } from "../shared/lib/pollGuard.js";
import { syncEngraveRouteFromSystemInfo } from "../shared/engrave/useEngraveRoute.js";
import { syncTextOriginFromSystemInfo } from "../shared/engrave/useTextOrigin.js";
import { derivePillStatus, reduceConnection } from "./connectionReducer.js";

/**
 * 定期同步小智 MCP、语音遥测、空跑、轮询签名与激光机多设备实时状态（shell.md 3.2）。
 * 节拍：活跃语音 240ms，激光机非空闲 600ms，已连接空闲 1500ms，未连接 3000ms。
 */
export function useSystemInfo({
  targetKeyRef = null,
  activeJobsCount = 0,
  getJsonFn = getJson,
  postJsonFn = postJson,
} = {}) {
  const [connectionStatus, setConnectionStatus] = useState({
    connected: false,
    summary: "未连接",
  });
  const [mcpStatus, setMcpStatus] = useState(null);
  const [voiceStatus, setVoiceStatus] = useState(null);
  const [dryRunStatus, setDryRunStatus] = useState(null);
  const [hints, setHints] = useState({
    activeJobCount: null,
    agentActivity: null,
    pendingApprovalSig: null,
    aiPreviewSig: null,
    processTraceLowDisk: null,
  });
  const [startupUpdate, setStartupUpdate] = useState(null);
  const [canEditOperatorSettings, setCanEditOperatorSettings] = useState(true);

  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;
  const voiceStatusRef = useRef(voiceStatus);
  voiceStatusRef.current = voiceStatus;
  const canEditOperatorSettingsRef = useRef(true);
  const lastVerifiedCapsSigRef = useRef("");
  const autoUpdateCheckedRef = useRef(false);
  const initialSystemSyncRef = useRef(false);
  const lastDisconnectAtRef = useRef(0);
  const materialWriteGenRef = useRef(null);

  const targetKeyRefHolder = useRef(targetKeyRef);
  targetKeyRefHolder.current = targetKeyRef;
  const getJsonRef = useRef(getJsonFn);
  getJsonRef.current = getJsonFn;
  const postJsonRef = useRef(postJsonFn);
  postJsonRef.current = postJsonFn;

  const activeVoicePhase = voiceStatus?.phase === "listening" || voiceStatus?.phase === "thinking" || voiceStatus?.phase === "speaking";
  const activeLaserLive = Boolean(connectionStatus?.connected && connectionStatus?.liveStatus?.non_idle);
  const connectedIdle = Boolean(connectionStatus?.connected);

  // 2026-11-05：上一次请求未返回时跳过本节拍（240ms 高频时不叠加请求），切换间隔或卸载后丢弃旧响应
  useEffect(() => {
    let cancelled = false;
    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    const syncMcp = createPollRunner(async (isCurrent) => {
      const reqStartedAt = Date.now();
      const res = await getJsonRef.current("/api/system/info", {
        signal: controller?.signal,
        timeoutMs: DEFAULT_READ_TIMEOUT_MS,
      });
      if (!cancelled && isCurrent() && res.ok && res.data?.success && res.data?.result?.mcp) {
        const result = res.data.result;
        syncLaunchGeneration(result.launch_generation);
        // 1. 核实过的机器能力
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
        // 2 & 3. 掉线 / 上线与实时状态
        const localTargetKey = targetKeyRefHolder.current?.current || "";
        const prevDisconnectAt = lastDisconnectAtRef.current;
        const now = Date.now();
        const reduced = reduceConnection(connectionStatusRef.current, result, {
          reqStartedAt,
          localTargetKey,
          lastDisconnectAt: prevDisconnectAt,
          now,
        });
        lastDisconnectAtRef.current = reduced.lastDisconnectAt;
        if (reduced.next !== connectionStatusRef.current) {
          setConnectionStatus((prev) =>
            reduceConnection(prev, result, {
              reqStartedAt,
              localTargetKey,
              lastDisconnectAt: prevDisconnectAt,
              now,
            }).next,
          );
        }
        if (reduced.log) {
          emitDeviceLog(reduced.log.tag, reduced.log.message, reduced.log.level);
        }
        // 4. 能否改操作者设置
        if (typeof result.can_edit_operator_settings === "boolean") {
          canEditOperatorSettingsRef.current = result.can_edit_operator_settings;
          setCanEditOperatorSettings((prev) =>
            prev === result.can_edit_operator_settings ? prev : result.can_edit_operator_settings,
          );
        }
        // 5. 小智与语音、6. 空跑状态、7. 轮询签名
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
          agentActivity: result.agent_activity || null,
          pendingApprovalSig: typeof result.pending_approval_sig === "string" ? result.pending_approval_sig : null,
          aiPreviewSig: typeof result.ai_preview_sig === "string" ? result.ai_preview_sig : null,
          processTraceLowDisk: typeof result.process_trace_low_disk === "boolean" ? result.process_trace_low_disk : null,
        };
        setMcpStatus((prev) => (JSON.stringify(prev) === JSON.stringify(nextMcp) ? prev : nextMcp));
        setVoiceStatus((prev) => (JSON.stringify(prev) === JSON.stringify(nextVoice) ? prev : nextVoice));
        setDryRunStatus((prev) => (JSON.stringify(prev) === JSON.stringify(nextDryRun) ? prev : nextDryRun));
        setHints((prev) =>
          prev.activeJobCount === nextHints.activeJobCount &&
          prev.agentActivity === nextHints.agentActivity &&
          prev.pendingApprovalSig === nextHints.pendingApprovalSig &&
          prev.aiPreviewSig === nextHints.aiPreviewSig &&
          prev.processTraceLowDisk === nextHints.processTraceLowDisk
            ? prev
            : nextHints,
        );
        // 8. 机器参数名册
        void hydrateMachineProfilesFromSystemInfo(result, { post: postJsonRef.current });
        // 9. 雕刻路线
        syncEngraveRouteFromSystemInfo(result.laser_engrave_route);
        // 10. 文字起点
        syncTextOriginFromSystemInfo(result.laser_text_origin);
        // 11. 材料库版本
        const matGen = advanceMaterialWriteGeneration(
          materialWriteGenRef.current,
          result.material_write_generation,
        );
        materialWriteGenRef.current = matGen.next;
        if (matGen.changed) {
          notifyMaterialsUpdated();
        }
        // 12. 首次更新检查
        if (!autoUpdateCheckedRef.current) {
          autoUpdateCheckedRef.current = true;
          if (result.auto_check_update && !isRemoteMode()) {
            void postJsonRef.current("/api/system/check-update", {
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
      if (!document.hidden) void syncMcp.request();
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

  const { hasInflightJob, pillStatus } = derivePillStatus(connectionStatus, {
    activeJobCount: hints.activeJobCount,
    activeJobsCount,
  });

  return {
    connectionStatus,
    setConnectionStatus,
    connectionStatusRef,
    pillStatus,
    hasInflightJob,
    mcpStatus,
    voiceStatus,
    voiceStatusRef,
    dryRunStatus,
    setDryRunStatus,
    hints,
    startupUpdate,
    setStartupUpdate,
    canEditOperatorSettings,
    canEditOperatorSettingsRef,
  };
}

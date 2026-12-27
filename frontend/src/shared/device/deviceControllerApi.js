import { normalizeLiveMachineStatus } from "../../state/hardwareStatus.js";
import {
  DEFAULT_BAUDRATE,
  DEFAULT_TELNET_PORT,
  connectionTargetKey,
  formatDeviceIdentity,
  formatTargetAddressFromKey,
  isSameDeviceIdentity,
  normalizeDeviceIdentity,
} from "./deviceTargetKey.js";
import { readRawLocalWorkspaceLimitsStore } from "./deviceWorkspaceLimits.js";
import { normalizeAirAssistCapability } from "./deviceCapabilities.js";

/** 构造 `/api/connection/check` 握手请求载荷。 */
function buildConnectionCheckPayload(form) {
  const mode = form?.connection_mode === "serial" ? "serial" : "network";
  if (mode === "serial") {
    return {
      connection_mode: "serial",
      port: String(form?.port ?? "").trim(),
      baudrate: Number(form?.baudrate) || Number(DEFAULT_BAUDRATE),
    };
  }
  return {
    connection_mode: "network",
    network_host: String(form?.network_host ?? "").trim(),
    network_telnet_port: Number(form?.network_telnet_port) || Number(DEFAULT_TELNET_PORT),
  };
}

/**
 * 统一执行一次硬件只读握手探测（`/api/connection/check`），供启动静默握手、统一连接弹窗与工作台开刻门禁共用。
 */
export async function probeControllerConnection(postJsonFn, form, now) {
  const mode = form?.connection_mode === "serial" ? "serial" : "network";
  const payload = buildConnectionCheckPayload(form);
  try {
    const res = await postJsonFn("/api/connection/check", payload);
    const checkedAt = now ?? Date.now();
    if (res?.ok && res?.data?.success) {
      const result = res.data.result || {};
      const connected = mode === "serial" ? Boolean(result.serial_connected) : Boolean(result.network_connected);
      const summary = result.summary || (connected ? "控制器已连接 ($32=1 就绪)" : "未检测到控制器连接");
      const identity = normalizeDeviceIdentity(result.identity);
      const softLimitsEnabled = typeof result.soft_limits_enabled === "boolean" ? result.soft_limits_enabled : null;
      const homingEnabled = typeof result.homing_enabled === "boolean" ? result.homing_enabled : null;
      const backendMachineSwapped = Boolean(result.machine_swapped);
      const profileClearedByBackend = Boolean(result.profile_cleared);
      const backendSwapNotice = typeof result.machine_swap_notice === "string" ? result.machine_swap_notice.trim() : "";
      const machineProfiles = result.machine_profiles && typeof result.machine_profiles === "object"
        ? result.machine_profiles
        : null;
      const handshakeMeta = {
        probed: connected,
        identity,
        softLimitsEnabled,
        homingEnabled,
        machineSwapped: backendMachineSwapped,
        machineSwapNotice: backendSwapNotice,
      };
      const rawLimits = result.machine_limits || null;
      const targetKey = connectionTargetKey(form);
      let swapPreviewNotice = "";
      if (connected && backendMachineSwapped) {
        swapPreviewNotice = backendSwapNotice || "检测到同地址换了机器，已清旧档案";
      } else if (connected && identity) {
        const prevIdentity = readRawLocalWorkspaceLimitsStore()?.targets?.[targetKey]?.identity;
        if (prevIdentity && !isSameDeviceIdentity(prevIdentity, identity)) {
          const addr = formatTargetAddressFromKey(targetKey);
          swapPreviewNotice = `检测到 ${addr} 上的机器已更换（原 ${formatDeviceIdentity(prevIdentity)} → 新 ${formatDeviceIdentity(identity)}），已重置行程与运动参数`;
        }
      }
      const airAssist = normalizeAirAssistCapability(
        result.capabilities?.air_assist ?? result.features?.air_assist,
      );
      const featuresWithAir = result.features && typeof result.features === "object"
        ? { ...result.features, air_assist: airAssist }
        : null;
      const deferredHandshake = Boolean(result.deferred_handshake);
      const liveStatus = normalizeLiveMachineStatus(result.live_status);
      const errorCode = typeof result.error_code === "string" ? result.error_code : "";
      const machine = result.machine && typeof result.machine === "object" && typeof result.machine.id === "string"
        ? {
            id: result.machine.id,
            display_name: String(result.machine.display_name || ""),
            kind: String(result.machine.kind || mode),
          }
        : null;
      const baseConnectText = connected
        ? deferredHandshake
          ? `已接入：${summary}`
          : `已连接（硬件握手通过）：${summary}；语音和 AI 发送时没指定串口或 IP 就用这个连接`
        : summary;
      const finalText = swapPreviewNotice ? `${baseConnectText}；${swapPreviewNotice}` : baseConnectText;
      return {
        connected,
        deferredHandshake,
        errorCode,
        status: {
          connected,
          ownedBySession: connected,
          mode,
          targetKey,
          summary: result.summary,
          checkedAt,
          isFluidnc: Boolean(result.features),
          features: featuresWithAir,
          capabilities: result.capabilities || null,
          airAssist,
          identity,
          machine,
          softLimitsEnabled,
          homingEnabled,
          deferredHandshake,
          liveStatus,
          errorCode,
        },
        bannerTone: connected ? (swapPreviewNotice ? "warn" : "ok") : "bad",
        logLevel: connected ? (swapPreviewNotice ? "warn" : "ok") : "warn",
        text: finalText,
        machineLimits: rawLimits,
        identity,
        softLimitsEnabled,
        homingEnabled,
        handshakeMeta,
        identityChangedNotice: swapPreviewNotice,
        machineSwapped: backendMachineSwapped || Boolean(swapPreviewNotice),
        profileClearedByBackend,
        machineProfiles,
      };
    }
    const errMsg = res?.data?.result || "探测失败：未检测到控制器连接";
    return {
      connected: false,
      status: { connected: false, summary: errMsg, checkedAt, isFluidnc: false, features: null },
      bannerTone: "bad",
      logLevel: "error",
      text: errMsg,
      machineLimits: null,
    };
  } catch (error) {
    const checkedAt = now ?? Date.now();
    const message = error instanceof Error ? error.message : String(error);
    return {
      connected: false,
      status: { connected: false, summary: "连接探测网络异常", checkedAt, isFluidnc: false, features: null },
      bannerTone: "bad",
      logLevel: "error",
      text: `连接探测网络异常：${message}`,
      machineLimits: null,
    };
  }
}

/** 主动断开当前激光机连接（同步清除后端本进程连通态；存在运行中或待确认任务时返回 busy）。 */
export async function disconnectControllerConnection(postJsonFn) {
  try {
    const res = await postJsonFn("/api/connection/disconnect", {});
    if (res?.ok && res?.data?.success) {
      return {
        ok: true,
        busy: false,
        status: { connected: false, summary: "未连接" },
        text: "已断开激光雕刻机连接",
      };
    }
    const errCode = res?.data?.detail?.error_code || "";
    const msg = res?.data?.result || res?.error || "断开连接失败";
    return {
      ok: false,
      busy: res?.status === 409 || errCode === "device_busy",
      message: msg,
    };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return {
      ok: false,
      busy: false,
      message: `断开连接网络异常：${message}`,
    };
  }
}

/** 空闲期轻量巡检当前已连接设备是否仍然在线（串口零打开查拔线，网络短超时只读查状态）。 */
export async function checkControllerPresence(postJsonFn) {
  try {
    const res = await postJsonFn("/api/connection/presence", {});
    if (res?.ok && res?.data?.success) {
      const r = res.data.result || {};
      return {
        ok: true,
        connected: r.connected === null ? null : Boolean(r.connected),
        lost: Boolean(r.lost),
        busy: Boolean(r.busy),
        targetKey: r.target_key || "",
        summary: r.summary || "",
      };
    }
    return { ok: false, connected: true, lost: false, busy: false, summary: "" };
  } catch {
    return { ok: false, connected: true, lost: false, busy: false, summary: "" };
  }
}

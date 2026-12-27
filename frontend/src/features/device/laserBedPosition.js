import {
  backendTargetMatchesLocal,
  connectedTargetMismatch,
  connectionTargetKey,
} from "../../shared/device/deviceConnection.js";

function toFinitePair(coords) {
  if (!Array.isArray(coords) || coords.length < 2) return null;
  const x = Number(coords[0]);
  const y = Number(coords[1]);
  if (!Number.isFinite(x) || !Number.isFinite(y)) return null;
  return [x, y];
}

function formatAxis(val) {
  const rounded = Math.round(val * 100) / 100;
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(2).replace(/\.?0+$/, "");
}

export function formatCoordPair(pair) {
  if (!pair) return "未知";
  return `X ${formatAxis(pair[0])}  Y ${formatAxis(pair[1])} mm`;
}

/**
 * 解析雕刻机位置图所需的真实工作区与激光头落点状态（安全诚实原则）：
 * - 断开、切换目标未同步、延迟握手（deferredHandshake）或实时状态带异通道 target_key 时，绝不展示旧行程与旧坐标；
 * - 仅当固件真实报告了 X/Y 行程，且读到了真实机器坐标（mpos，或 wpos + wco 精确还原的 mpos），
 *   并且该机器坐标落在 [0, xTravel] × [0, yTravel] 物理行程内时，才按数字孪生同款左下角原点映射画出十字落点；
 * - 机械回零没开（或读不到）、正在报警时，机器坐标不代表真实位置，只写坐标不画落点；
 * - “起点”是当前工作原点（机器坐标减工作坐标），不是工作区的角，算不出或在工作区外就不画；
 * - 其余情况（仅读到 wpos、负坐标系 mpos、缺固件行程或未报坐标）绝不猜测落点，只画工作区轮廓与文字说明。
 */
export function resolveLaserBedView({ connectionStatus, connectionForm, hardware, homingEnabled = null } = {}) {
  const connected = connectionStatus?.connected === true;
  if (!connected) {
    return {
      status: connectionStatus?.connected === null ? "unknown" : "disconnected",
      hasTravel: false,
      xTravel: null,
      yTravel: null,
      showMarker: false,
      marker: null,
      mpos: null,
      wpos: null,
      coordText: "",
      note: connectionStatus?.connected === null ? "连接状态未知" : "位置未知",
    };
  }

  if (connectedTargetMismatch(connectionStatus, connectionForm)) {
    return {
      status: "mismatch",
      hasTravel: false,
      xTravel: null,
      yTravel: null,
      showMarker: false,
      marker: null,
      mpos: null,
      wpos: null,
      coordText: "",
      note: "位置未知",
    };
  }

  const live = connectionStatus.liveStatus || null;
  if (connectionStatus.deferredHandshake || live?.deferred_handshake) {
    return {
      status: "deferred",
      hasTravel: false,
      xTravel: null,
      yTravel: null,
      showMarker: false,
      marker: null,
      mpos: null,
      wpos: null,
      coordText: "",
      note: "等待握手确认后显示位置",
    };
  }

  const expectedKey = connectionStatus.targetKey || connectionTargetKey(connectionForm);
  if (live?.target_key && expectedKey && !backendTargetMatchesLocal(live.target_key, expectedKey)) {
    return {
      status: "stale",
      hasTravel: false,
      xTravel: null,
      yTravel: null,
      showMarker: false,
      marker: null,
      mpos: null,
      wpos: null,
      coordText: "",
      note: "位置未知",
    };
  }

  const xTravel = Number(hardware?.x) > 0 && Number.isFinite(Number(hardware.x)) ? Number(hardware.x) : null;
  const yTravel = Number(hardware?.y) > 0 && Number.isFinite(Number(hardware.y)) ? Number(hardware.y) : null;
  const hasTravel = xTravel !== null && yTravel !== null;

  const rawMpos = toFinitePair(live?.mpos);
  const rawWpos = toFinitePair(live?.wpos);
  const rawWco = toFinitePair(live?.wco);
  const machinePos = rawMpos
    || (rawWpos && rawWco ? [rawWpos[0] + rawWco[0], rawWpos[1] + rawWco[1]] : null);

  const withinBed = Boolean(
    hasTravel
    && machinePos
    && machinePos[0] >= -1e-4
    && machinePos[0] <= xTravel + 1e-4
    && machinePos[1] >= -1e-4
    && machinePos[1] <= yTravel + 1e-4,
  );

  const untrustedReason = live?.state === "Alarm"
    ? "机器正在报警，坐标可能不准，不标位置"
    : homingEnabled === false
      ? "机器没开自动回零，不标位置"
      : homingEnabled !== true
        ? "没读到机器能不能自动回零，不标位置"
        : "";

  if (withinBed && !untrustedReason) {
    const mx = Math.min(xTravel, Math.max(0, machinePos[0]));
    const my = Math.min(yTravel, Math.max(0, machinePos[1]));
    const wposDiffers = Boolean(
      rawWpos && (Math.abs(rawWpos[0] - mx) > 0.05 || Math.abs(rawWpos[1] - my) > 0.05),
    );
    const originX = rawWpos ? machinePos[0] - rawWpos[0] : null;
    const originY = rawWpos ? machinePos[1] - rawWpos[1] : null;
    const origin = rawWpos
      && originX >= -1e-4 && originX <= xTravel + 1e-4
      && originY >= -1e-4 && originY <= yTravel + 1e-4
      ? { normX: Math.max(0, originX) / xTravel, normY: Math.max(0, originY) / yTravel }
      : null;
    return {
      status: "ready",
      origin,
      hasTravel: true,
      xTravel,
      yTravel,
      showMarker: true,
      marker: {
        x: mx,
        y: my,
        normX: mx / xTravel,
        normY: my / yTravel,
        label: `激光头  X ${formatAxis(mx)}  Y ${formatAxis(my)}`,
      },
      mpos: machinePos,
      wpos: rawWpos,
      coordText: wposDiffers ? `工作坐标 ${formatCoordPair(rawWpos)}` : "",
      note: "",
    };
  }

  if (machinePos) {
    return {
      status: "text_only",
      hasTravel,
      xTravel,
      yTravel,
      showMarker: false,
      marker: null,
      mpos: machinePos,
      wpos: rawWpos,
      coordText: `机器坐标 ${formatCoordPair(machinePos)}`,
      note: !hasTravel
        ? "固件未报行程，仅显示文字坐标"
        : withinBed ? untrustedReason : "坐标超出当前行程范围，不标落点",
    };
  }

  if (rawWpos) {
    return {
      status: "text_only",
      hasTravel,
      xTravel,
      yTravel,
      showMarker: false,
      marker: null,
      mpos: null,
      wpos: rawWpos,
      coordText: `工作坐标 ${formatCoordPair(rawWpos)}`,
      note: "未读到机器坐标，不标落点",
    };
  }

  return {
    status: "unknown_pos",
    hasTravel,
    xTravel,
    yTravel,
    showMarker: false,
    marker: null,
    mpos: null,
    wpos: null,
    coordText: "",
    note: "位置未知",
  };
}

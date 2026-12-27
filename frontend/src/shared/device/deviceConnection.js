// 设备连接参数的本机存储与能力解析统一入口（2026-11-21 第三批重构 3B；2026-12-27 瘦身 3.5 按职责分片）：
// - 工作台一组（`laser-forge-*`）：雕刻工作台与材料实验室共用，数字孪生只读；
// - 创作画板一组（`laserLab.*`）：画板自己的记忆，没填时回退工作台那一组（见 drawConnection.js）。
// 存储被禁用或读写抛错时逐项退回默认值 / 静默跳过，页面照常工作，急停路径也不会因此中断。

export {
  DEVICE_CONNECTION_EVENT,
  DEVICE_LOG_EVENT,
  DRAW_CONNECTION_KEYS,
  MACHINE_FEATURES_EVENT,
  MACHINE_MOTION_EVENT,
  MACHINE_MOTION_KEY,
  MAX_SAVED_TARGETS,
  MAX_XY_TRAVEL_MM,
  MAX_Z_TRAVEL_MM,
  SERIAL_BAUDRATES,
  WORKBENCH_CONNECTION_KEYS,
  WORKSPACE_LIMITS_EVENT,
  WORKSPACE_LIMITS_KEY,
  backendTargetMatchesLocal,
  channelTargetKeys,
  connectedChannelTargetChanged,
  connectedTargetMismatch,
  connectionSummaryView,
  connectionTargetKey,
  describeConnectedTargetKey,
  dualChannelCardsView,
  formatDeviceIdentity,
  formatNetworkTargetHost,
  isHostSerialAvailable,
  normalizeNetworkHost,
  normalizeSerialPort,
  normalizeTargetKey,
  shouldAutoDisconnectOnFormChange,
} from "./deviceTargetKey.js";

export {
  clearBufferedDeviceLogs,
  emitDeviceLog,
  readBufferedDeviceLogs,
  readConnectionForm,
  readRawConnection,
  readUnifiedConnection,
  readWorkbenchConnection,
  writeUnifiedConnection,
  writeWorkbenchConnection,
} from "./deviceConnectionStorage.js";

export {
  formatWorkspaceLimitsLabel,
  overlayBackendManualMotion,
  overlayBackendManualTravel,
  readRawLocalWorkspaceLimitsStore,
  readWorkspaceLimitsStore,
  registerBackendWorkspaceManualReader,
  resolveSoftLimitSendWarning,
  resolveWorkspaceLimitsForTarget,
  syncHardwareWorkspaceLimits,
  workspaceLimitsExceedsHardwareWarning,
} from "./deviceWorkspaceLimits.js";

export {
  normalizeAirAssistCapability,
  readMachineFeaturesStore,
  resolveAirAssistCapability,
  resolveMachineFeaturesForTarget,
  syncHardwareMachineFeatures,
  syncVerifiedCapabilitiesFromSystemInfo,
} from "./deviceCapabilities.js";

export {
  checkControllerPresence,
  disconnectControllerConnection,
  probeControllerConnection,
} from "./deviceControllerApi.js";

import React from "react";
import { emitDeviceLog } from "../shared/device/deviceConnection.js";
import { KeyManagerDrawer } from "../shared/ai/components/KeyManagerDrawer.jsx";
import { AppDialogHost } from "../ui/AppDialog.jsx";
import { AuthModal } from "./AuthModal.jsx";
import { CloseConfirmModal } from "./CloseConfirmModal.jsx";
import { DeviceConnectionModal } from "./DeviceConnectionModal.jsx";
import { JobProgressDock } from "./JobProgressDock.jsx";
import { ObsidianSelectHost } from "./ObsidianSelectHost.jsx";
import { VoiceActivityDock } from "./VoiceActivityDock.jsx";
import { VoiceDeviceAllowModal } from "./VoiceDeviceAllowModal.jsx";

/**
 * 外壳附属弹层、停靠栏与全局宿主（认证、设备连接、密钥抽屉、关闭确认、小智授权、任务/语音停靠栏与全局弹窗宿主）。
 * 保持与原 AppShell 渲染顺序和 props 完全一致，仅按职责拆出以控制单文件体积。
 */
export function ShellAuxiliaryOverlays({
  showAuthModal,
  onCloseAuth,
  showConnectionModal,
  onCloseConnection,
  onNavigate,
  connectionStatus,
  setConnectionStatus,
  hasInflightJob,
  isDesktopWritable,
  onJumpToSlot,
  showCloseModal,
  onCloseWindowModal,
  onConfirmWindowClose,
  voiceEnabled,
  voiceStatus,
  run,
  activeJobs,
  aiPreviewWaiting,
  onOpenAiPreview,
  approvalOpen,
  approvalCount,
  onOpenApprovals,
  cameraEnabled,
  dryRunStatus,
  onOpenTwin,
  onOpenConnection,
}) {
  return (
    <>
      <AuthModal
        visible={showAuthModal}
        onClose={onCloseAuth}
        onAuthenticated={onCloseAuth}
      />
      <DeviceConnectionModal
        visible={showConnectionModal}
        onClose={onCloseConnection}
        onNavigate={(path) => onNavigate(path === "/settings/advanced" ? "/settings/advanced/checkup" : path)}
        connectionStatus={connectionStatus}
        setConnectionStatus={setConnectionStatus}
        onLog={emitDeviceLog}
        hasActiveJob={hasInflightJob}
      />
      <KeyManagerDrawer disabled={!isDesktopWritable} onJumpToSlot={onJumpToSlot} />
      <CloseConfirmModal
        visible={showCloseModal}
        onClose={onCloseWindowModal}
        onConfirm={onConfirmWindowClose}
      />
      <VoiceDeviceAllowModal voiceEnabled={voiceEnabled} voiceStatus={voiceStatus} />
      <VoiceActivityDock
        run={run}
        voiceEnabled={voiceEnabled}
        voiceStatus={voiceStatus}
        jobs={activeJobs}
        previewWaiting={aiPreviewWaiting}
        onOpenPreview={onOpenAiPreview}
        approvalWaiting={approvalOpen ? 0 : approvalCount}
        onOpenApprovals={onOpenApprovals}
      />
      <JobProgressDock
        run={run}
        cameraEnabled={cameraEnabled}
        dryRunStatus={dryRunStatus}
        onNavigate={onNavigate}
        onOpenTwin={onOpenTwin}
        onOpenConnection={onOpenConnection}
      />
      <ObsidianSelectHost />
      <AppDialogHost />
    </>
  );
}

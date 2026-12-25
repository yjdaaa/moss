import React, { Suspense, useCallback, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { Navbar } from "./components/Navbar.jsx";
import { SideNav } from "./components/SideNav.jsx";
import { installCardSpotlight } from "./spotlight.js";
import { AuthModal } from "./components/AuthModal.jsx";
import { CloseConfirmModal } from "./components/CloseConfirmModal.jsx";
import { DeviceConnectionModal } from "./components/DeviceConnectionModal.jsx";
import { SettingsModal } from "./components/SettingsModal.jsx";
import { emitDeviceLog } from "./deviceConnection.js";
import { CyberBackground } from "./components/CyberBackground.jsx";
import { AppDialogHost } from "./components/AppDialog.jsx";
import { DialogEstop } from "./components/DialogEstop.jsx";
import { installPhoneLayout, usePhoneLayout } from "./phoneLayout.js";
import { ObsidianSelectHost } from "./components/ObsidianSelectHost.jsx";
import { showAlert } from "./appDialog.js";
import {
  hasDesktopSession,
  initializeBackendOrigin,
  isReadOnlyReferenceClient,
  refreshDesktopSession,
} from "./authSession.js";
import { ApprovalCenter } from "./components/ApprovalCenter.jsx";
import { AiPreviewCenter } from "./components/AiPreviewCenter.jsx";
import { VoiceDeviceAllowModal } from "./components/VoiceDeviceAllowModal.jsx";
import { JobProgressDock } from "./components/JobProgressDock.jsx";
import { VoiceActivityDock } from "./components/VoiceActivityDock.jsx";
import { HomePage } from "./pages/HomePage.jsx";
import { VoiceErrorBoundary } from "./components/VoiceErrorBoundary.jsx";
import { installErrorReporter } from "./errorReport.js";
import { isVoiceCenterAvailable } from "./voiceApi.js";
import { KeyManagerDrawer } from "./components/ai/KeyManagerDrawer.jsx";
import { HostPageContext } from "./hostPage.js";
import { AlertStack } from "./components/AlertStack.jsx";
import {
  readSideCollapsed,
  readTopCompact,
  writeFoldOpen,
  writeSideCollapsed,
  writeTopCompact,
} from "./foldState.js";
import { detectCameraEnabled, isAndroidClient, legacyPathToRoute } from "./app/routes.js";
import {
  AiCenterPage,
  CameraPage,
  DrawPage,
  MaterialLabPage,
  TwinPage,
  VoicePage,
  preloadRoute,
  useAppRouter,
} from "./app/useAppRouter.js";
import { derivePillStatus } from "./app/connectionReducer.js";
import { useSystemInfo } from "./app/useSystemInfo.js";
import { useConnectionLifecycle } from "./app/useConnectionLifecycle.js";
import { useGlobalEstop } from "./app/useGlobalEstop.js";
import { useInFlightEstop } from "./app/inFlightTargets.js";
import { useAlertNavigation } from "./app/useAlertNavigation.js";
import { useWindowClose } from "./app/useWindowClose.js";
import { useActiveJobs } from "./jobs/useActiveJobs.js";
import { BootErrorView, RouteLoadingCard } from "./app/BootErrorView.jsx";
import { UpdateNoticeBanner } from "./app/UpdateNoticeBanner.jsx";
import "./styles.css";
import "./ui/index.css";

function App() {
  // 桌面会话在首次渲染前已取得（见文件末尾），这里只需判断一次
  const voiceEnabled = isVoiceCenterAvailable();
  const cameraEnabled = detectCameraEnabled(voiceEnabled);
  const mainRef = useRef(null);
  const phone = usePhoneLayout();
  const { path: currentPath, navigate: navigateTo, preload } = useAppRouter({ voiceEnabled, cameraEnabled, mainRef });

  const [showAuthModal, setShowAuthModal] = useState(false);
  const [showConnectionModal, setShowConnectionModal] = useState(false);
  const [showSettingsModal, setShowSettingsModal] = useState(false);
  const [drawAiSlotJump, setDrawAiSlotJump] = useState(null);
  const clearDrawAiSlotJump = useCallback(() => setDrawAiSlotJump(null), []);
  const [dismissedUpdateVersion, setDismissedUpdateVersion] = useState("");
  const [focusUpdateSection, setFocusUpdateSection] = useState(false);

  const connTargetKeyRef = useRef("");
  const sys = useSystemInfo({ targetKeyRef: connTargetKeyRef });
  const { connectionStatus, setConnectionStatus, connectionStatusRef, dryRunStatus, mcpStatus, voiceStatus } = sys;
  const activeJobsState = useActiveJobs({ activeJobCount: sys.hints.activeJobCount });
  const activeJobs = activeJobsState.jobs;
  const { hasInflightJob, pillStatus } = derivePillStatus(connectionStatus, {
    activeJobCount: sys.hints.activeJobCount,
    activeJobsCount: activeJobs.length,
  });
  const { connectionForm, cancelStartupProbe } = useConnectionLifecycle({
    connectionStatusRef,
    setConnectionStatus,
    canEditOperatorSettingsRef: sys.canEditOperatorSettingsRef,
    targetKeyRef: connTargetKeyRef,
  });

  const openConnectionModal = useCallback(() => {
    cancelStartupProbe();
    setShowConnectionModal(true);
  }, [cancelStartupProbe]);

  const { press: handleGlobalEmergencyStop } = useGlobalEstop({ connectionStatusRef });
  useInFlightEstop();
  const { open: showCloseModal, close: closeWindowModal, confirm: handleCloseConfirm } = useWindowClose();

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

  const [approvalOpen, setApprovalOpen] = useState(false);
  const [approvalCount, setApprovalCount] = useState(0);
  const [pendingApprovalTargets, setPendingApprovalTargets] = useState(null);
  const approvalsEnabled = hasDesktopSession();
  const [aiPreviewWaiting, setAiPreviewWaiting] = useState(0);
  const [aiPreviewReopen, setAiPreviewReopen] = useState(0);
  const reopenAiPreview = useCallback(() => setAiPreviewReopen((n) => n + 1), []);
  const openApprovals = useCallback(() => {
    if (approvalCount > 0) setApprovalOpen(true);
    else void showAlert("当前没有待批准的请求。小智或局域网设备请求开始加工时，审批卡会自动弹出。", { title: "审批", tone: "info" });
  }, [approvalCount]);

  useEffect(() => {
    const handleAuthRequired = () => setShowAuthModal(true);
    window.addEventListener("laser-auth-required", handleAuthRequired);
    return () => window.removeEventListener("laser-auth-required", handleAuthRequired);
  }, []);
  useEffect(() => installCardSpotlight(), []);

  const [drawMounted, setDrawMounted] = useState(currentPath === "/draw");
  useEffect(() => {
    if (currentPath === "/draw") setDrawMounted(true);
  }, [currentPath]);
  const drawActive = currentPath === "/draw";

  const isDesktopWritable =
    hasDesktopSession() && !isReadOnlyReferenceClient() && dryRunStatus?.can_edit_operator_settings !== false;

  const alerts = useAlertNavigation({
    currentPath,
    mainRef,
    voiceEnabled,
    voiceStatusRef: sys.voiceStatusRef,
    navigate: navigateTo,
    openApprovals,
    setShowSettingsModal,
    setDrawAiSlotJump,
    approvalOpen,
    approvalSig: sys.hints.pendingApprovalSig,
    activeJobs,
    manualAirOffAlerts: activeJobsState.airAlerts,
    voiceStatus,
    lowDisk: sys.hints.processTraceLowDisk,
  });

  return (
    <HostPageContext.Provider value={currentPath}>
      <div className={`laser-app-root ob-shell boot-box${sideCollapsed && !phone ? " ob-shell--side-collapsed" : ""}`}>
        <CyberBackground />
        <SideNav
          currentPath={currentPath}
          phone={phone}
          onNavigate={navigateTo}
          onPreload={preload}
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
            connectionStatus={pillStatus}
            mcpStatus={mcpStatus}
            voiceStatus={voiceStatus}
            onEmergencyStop={handleGlobalEmergencyStop}
            showApprovals={approvalsEnabled}
            approvalCount={approvalCount}
            onApprovalsClick={openApprovals}
            dryRunStatus={dryRunStatus}
            onDryRunClick={() => navigateTo("/ai")}
            compact={topCompact && !phone}
            phoneActions={phone ? { onSettingsClick: () => setShowSettingsModal(true), onAuthClick: voiceEnabled ? null : () => setShowAuthModal(true) } : null}
            onToggleCompact={phone ? null : toggleTopCompact}
            updateNotice={
              sys.startupUpdate?.has_update && dismissedUpdateVersion !== sys.startupUpdate.latest_version ? (
                <UpdateNoticeBanner
                  startupUpdate={sys.startupUpdate}
                  dismissedVersion={dismissedUpdateVersion}
                  onOpen={() => {
                    writeFoldOpen("settings-update", true);
                    setFocusUpdateSection(true);
                    setShowSettingsModal(true);
                  }}
                  onDismiss={setDismissedUpdateVersion}
                />
              ) : null
            }
          />

          <AlertStack shown={alerts.shownAlerts} more={alerts.moreAlerts} onAction={alerts.onAction} onDismiss={alerts.dismissAlert} />

          {drawMounted ? (
            <div
              className="main-content-viewport"
              id="draw-keepalive"
              role={drawActive ? "main" : undefined}
              aria-hidden={drawActive ? undefined : true}
              style={drawActive ? undefined : { display: "none" }}
            >
              <Suspense fallback={<RouteLoadingCard />}>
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
              <Suspense fallback={<RouteLoadingCard />}>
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
                      onDryRunChange={sys.setDryRunStatus}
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
                    <VoicePage mcpStatus={mcpStatus} approvalCount={approvalCount} onNavigate={navigateTo} />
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

        <AuthModal visible={showAuthModal} onClose={() => setShowAuthModal(false)} onAuthenticated={() => setShowAuthModal(false)} />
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
          onClose={() => { setShowSettingsModal(false); setFocusUpdateSection(false); }}
          initialUpdateReport={sys.startupUpdate}
          focusUpdateSection={focusUpdateSection}
          onUpdateReport={sys.setStartupUpdate}
          onOpenVoice={voiceEnabled ? () => { setShowSettingsModal(false); navigateTo("/voice"); } : null}
        />
        <KeyManagerDrawer disabled={!isDesktopWritable} onJumpToSlot={alerts.jumpToSlot} />
        <CloseConfirmModal visible={showCloseModal} onClose={closeWindowModal} onConfirm={handleCloseConfirm} />
        <ApprovalCenter
          open={approvalOpen}
          onOpenChange={setApprovalOpen}
          onPendingCountChange={setApprovalCount}
          onPendingTargetsChange={setPendingApprovalTargets}
          pendingApprovalSig={sys.hints.pendingApprovalSig}
          dryRunStatus={dryRunStatus}
        />
        <AiPreviewCenter
          pendingApprovalTargets={pendingApprovalTargets}
          onWaitingChange={setAiPreviewWaiting}
          reopenNonce={aiPreviewReopen}
          onOpenConnection={openConnectionModal}
          aiPreviewSig={sys.hints.aiPreviewSig}
          connectionStatus={connectionStatus}
          dryRunStatus={dryRunStatus}
        />
        <VoiceDeviceAllowModal voiceEnabled={voiceEnabled} voiceStatus={voiceStatus} currentPath={currentPath} />
        <DialogEstop />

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
            activeJobsState={activeJobsState}
            liveMachineStatus={connectionStatus?.connected ? connectionStatus?.liveStatus || null : null}
            connectionForm={connectionForm}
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
    return preloadRoute(legacyPathToRoute(window.location.pathname, ve, detectCameraEnabled(ve)));
  })
  .then(() => root.render(<App />))
  .catch((error) => {
    console.error("后端启动失败", error);
    root.render(<BootErrorView error={error} />);
  });

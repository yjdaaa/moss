import React, { Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { hasDesktopSession, isReadOnlyReferenceClient } from "../authSession.js";
import { showAlert } from "../appDialog.js";
import { emitDeviceLog } from "../deviceConnection.js";
import { HostPageContext } from "../hostPage.js";
import { usePhoneLayout } from "../phoneLayout.js";
import { isVoiceCenterAvailable } from "../voiceApi.js";
import { AiPreviewCenter } from "../components/AiPreviewCenter.jsx";
import { AlertStack } from "../components/AlertStack.jsx";
import { AppDialogHost } from "../components/AppDialog.jsx";
import { ApprovalCenter } from "../components/ApprovalCenter.jsx";
import { AuthModal } from "../components/AuthModal.jsx";
import { CloseConfirmModal } from "../components/CloseConfirmModal.jsx";
import { DeviceConnectionModal } from "../components/DeviceConnectionModal.jsx";
import { DialogEstop } from "../components/DialogEstop.jsx";
import { JobProgressDock } from "../components/JobProgressDock.jsx";
import { ObsidianSelectHost } from "../components/ObsidianSelectHost.jsx";
import { VoiceActivityDock } from "../components/VoiceActivityDock.jsx";
import { VoiceDeviceAllowModal } from "../components/VoiceDeviceAllowModal.jsx";
import { VoiceErrorBoundary } from "../components/VoiceErrorBoundary.jsx";
import { KeyManagerDrawer } from "../components/ai/KeyManagerDrawer.jsx";
import { DeviceHome } from "../features/device/DeviceHome.jsx";
import { HomePageV3 } from "../features/home/HomePageV3.jsx";
import { LegacyWorkbenchView } from "../features/home/LegacyWorkbenchView.jsx";
import { WorksPage } from "../features/home/WorksPage.jsx";
import {
  applyDraftToLegacyWorkbenchStorage,
  makeToolTitle,
  normalizeMakeTool,
} from "../features/home/makeBridge.js";
import { useHomeData } from "../features/home/useHomeData.js";
import { SettingsHome } from "../features/settings/SettingsHome.jsx";
import { TwinSheet } from "../features/twin/TwinSheet.jsx";
import { useActiveJobs } from "../jobs/useActiveJobs.js";
import { LinkButton, useTheme } from "../ui/index.js";
import { RouteLoadingCard } from "./BootErrorView.jsx";
import { PhoneTabBar, ShellTopBar } from "./ShellChrome.jsx";
import { derivePillStatus } from "./connectionReducer.js";
import { useInFlightEstop } from "./inFlightTargets.js";
import { detectCameraEnabled, isAndroidClient, routeLabel } from "./routes.js";
import { useAlertNavigation } from "./useAlertNavigation.js";
import {
  AiCenterPage,
  CameraPage,
  DrawPage,
  MaterialLabPage,
  TwinPage,
  VoicePage,
  useAppRouter,
} from "./useAppRouter.js";
import { useConnectionLifecycle } from "./useConnectionLifecycle.js";
import { useGlobalEstop } from "./useGlobalEstop.js";
import { useSystemInfo } from "./useSystemInfo.js";
import { useWindowClose } from "./useWindowClose.js";

function LegacySubpageFrame({ backLabel, title, onBack, phone, children }) {
  return (
    <div className="m-legacy-frame">
      {!phone ? (
        <div className="m-legacy-bar">
          <LinkButton back onClick={onBack}>
            {backLabel}
          </LinkButton>
          <span className="m-legacy-bar-title">{title}</span>
        </div>
      ) : null}
      <div className="m-legacy m-legacy-body">{children}</div>
    </div>
  );
}

/**
 * MOSS 新外壳（版本三，直接替换旧侧栏与旧顶栏）。
 * - 桌面端：标志、五页签、状态胶囊、急停；
 * - 手机端：标题/返回 + 急停、状态行、底部五格（软键盘弹出自动收起）；
 * - 【安全】外壳只挂一次 useGlobalEstop 与 useInFlightEstop，顶栏绝不建立层叠上下文，DialogEstop 保留兜底。
 */
export function AppShell() {
  useTheme();
  const voiceEnabled = isVoiceCenterAvailable();
  const cameraEnabled = detectCameraEnabled(voiceEnabled);
  const mainRef = useRef(null);
  const phone = usePhoneLayout();

  const [showAuthModal, setShowAuthModal] = useState(false);
  const [showConnectionModal, setShowConnectionModal] = useState(false);
  const [drawAiSlotJump, setDrawAiSlotJump] = useState(null);
  const clearDrawAiSlotJump = useCallback(() => setDrawAiSlotJump(null), []);
  const [pendingMake, setPendingMake] = useState({
    tool: "text",
    draft: null,
    needsDomRecall: false,
    nonce: 0,
  });
  const [twinSheetOpen, setTwinSheetOpen] = useState(false);
  const [twinSheetSource, setTwinSheetSource] = useState(null);
  const openTwinWithLatestRef = useRef(null);

  const handleLegacyRedirect = useCallback((params) => {
    if (params?.open3d) {
      openTwinWithLatestRef.current?.();
    }
  }, []);

  const {
    path: currentPath,
    route: resolvedRoute,
    parentPath,
    navigate: navigateTo,
    goUp,
    preload,
  } = useAppRouter({
    voiceEnabled,
    cameraEnabled,
    mainRef,
    onLegacyRedirect: handleLegacyRedirect,
  });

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

  // 【安全】全局急停与在途目标兜底在外壳层各挂一次；已连接设备由 useGlobalEstop 按下即直发
  const { press: handleGlobalEmergencyStop } = useGlobalEstop({ connectionStatusRef });
  useInFlightEstop();
  const { open: showCloseModal, close: closeWindowModal, confirm: handleCloseConfirm } = useWindowClose();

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

  // 画板常驻不卸载
  const drawActive = resolvedRoute.tab === "draw";
  const [drawMounted, setDrawMounted] = useState(drawActive);
  useEffect(() => {
    if (drawActive) setDrawMounted(true);
  }, [drawActive]);

  const homeData = useHomeData({
    connectionStatus,
    connectionForm,
    dryRunStatus,
    activeJobsState,
    enabled: true,
  });

  /**
   * 首页与「全部作品」统一的创作入口契约：
   * 下一步由创作弹层会话直接替换为新弹层，当前过渡期进旧工作台对应工具并按需回填表单（不直接重发）。
   */
  const openMake = useCallback(
    (tool, draft = null) => {
      const normalized = normalizeMakeTool(tool || draft?.source_type);
      if (normalized === "draw") {
        navigateTo("/draw");
        return;
      }
      const applied = draft
        ? applyDraftToLegacyWorkbenchStorage(draft)
        : { tool: normalized, needsDomRecall: false };
      const finalTool = applied.tool || normalized;
      setPendingMake({
        tool: finalTool,
        draft: draft || null,
        needsDomRecall: Boolean(applied.needsDomRecall),
        nonce: Date.now(),
      });
      navigateTo(`/?p=workbench&tool=${finalTool}`);
    },
    [navigateTo],
  );

  const openTwinWithLatest = useCallback(() => {
    const running = activeJobs.find((j) => j && !j.stateUnknown && j.workflowId);
    const recent = homeData.recentWorks?.[0] || null;
    if (running) {
      setTwinSheetSource({ workflow_id: running.workflowId, status: "sending" });
    } else if (recent) {
      setTwinSheetSource(recent);
    } else {
      setTwinSheetSource(null);
    }
    setTwinSheetOpen(true);
  }, [activeJobs, homeData.recentWorks]);
  openTwinWithLatestRef.current = openTwinWithLatest;

  const isDesktopWritable =
    hasDesktopSession() && !isReadOnlyReferenceClient() && dryRunStatus?.can_edit_operator_settings !== false;

  const alerts = useAlertNavigation({
    currentPath,
    mainRef,
    voiceEnabled,
    voiceStatusRef: sys.voiceStatusRef,
    navigate: navigateTo,
    openApprovals,
    setShowSettingsModal: null,
    setDrawAiSlotJump,
    approvalOpen,
    approvalSig: sys.hints.pendingApprovalSig,
    activeJobs,
    manualAirOffAlerts: activeJobsState.airAlerts,
    voiceStatus,
    lowDisk: sys.hints.processTraceLowDisk,
  });

  const hasRunningJob = useMemo(
    () => activeJobs.some((j) => j && !j.stateUnknown),
    [activeJobs],
  );

  const activeWorkbenchTool =
    resolvedRoute.page === "workbench"
      ? normalizeMakeTool(resolvedRoute.params?.tool || pendingMake.tool)
      : pendingMake.tool;

  const renderMainPage = () => {
    const { page, params } = resolvedRoute;

    if (page === "home") {
      return (
        <HomePageV3
          homeData={homeData}
          hasRunningJob={hasRunningJob}
          onOpenMake={openMake}
          onNavigate={navigateTo}
          onOpenConnection={openConnectionModal}
        />
      );
    }

    if (page === "works") {
      return (
        <WorksPage
          homeData={homeData}
          onOpenMake={openMake}
          onNavigate={navigateTo}
          onBack={goUp}
        />
      );
    }

    if (page === "workbench") {
      return (
        <LegacySubpageFrame
          backLabel="首页"
          title={makeToolTitle(activeWorkbenchTool)}
          onBack={goUp}
          phone={phone}
        >
          <LegacyWorkbenchView
            key={pendingMake.nonce}
            tool={activeWorkbenchTool}
            draft={pendingMake.draft}
            needsDomRecall={pendingMake.needsDomRecall}
            onNavigate={navigateTo}
            connectionStatus={connectionStatus}
            setConnectionStatus={setConnectionStatus}
            dryRunStatus={dryRunStatus}
            onOpenConnection={openConnectionModal}
            mcpStatus={mcpStatus}
            voiceStatus={voiceStatus}
            onOpenVoice={voiceEnabled ? () => navigateTo("/device/voice") : null}
            activeJobs={activeJobs}
          />
        </LegacySubpageFrame>
      );
    }

    if (page === "material-lab") {
      return (
        <div className="m-legacy m-legacy-body">
          <MaterialLabPage
            onNavigate={navigateTo}
            connectionStatus={connectionStatus}
            setConnectionStatus={setConnectionStatus}
            onOpenConnection={openConnectionModal}
            dryRunStatus={dryRunStatus}
          />
        </div>
      );
    }

    if (page === "device") {
      return (
        <DeviceHome
          connectionStatus={connectionStatus}
          setConnectionStatus={setConnectionStatus}
          voiceEnabled={voiceEnabled}
          cameraEnabled={cameraEnabled}
          voiceStatus={voiceStatus}
          mcpStatus={mcpStatus}
          activeJobs={activeJobs}
          airAlerts={activeJobsState.airAlerts}
          hasInflightJob={hasInflightJob}
          homeData={homeData}
          onNavigate={navigateTo}
          onOpenConnection={openConnectionModal}
          onOpenTwinSheet={openTwinWithLatest}
        />
      );
    }

    if (page === "device-laser" || page.startsWith("device-laser-")) {
      return (
        <LegacySubpageFrame
          backLabel={routeLabel(parentPath || "/device")}
          title="雕刻机设置"
          onBack={goUp}
          phone={phone}
        >
          <LegacyWorkbenchView
            tool="text"
            onNavigate={navigateTo}
            connectionStatus={connectionStatus}
            setConnectionStatus={setConnectionStatus}
            dryRunStatus={dryRunStatus}
            onOpenConnection={openConnectionModal}
            mcpStatus={mcpStatus}
            voiceStatus={voiceStatus}
            onOpenVoice={voiceEnabled ? () => navigateTo("/device/voice") : null}
            activeJobs={activeJobs}
          />
        </LegacySubpageFrame>
      );
    }

    if ((page === "device-voice" || page.startsWith("device-voice-")) && voiceEnabled) {
      return (
        <LegacySubpageFrame
          backLabel={routeLabel(parentPath || "/device")}
          title="小智"
          onBack={goUp}
          phone={phone}
        >
          <VoiceErrorBoundary onBack={navigateTo}>
            <VoicePage mcpStatus={mcpStatus} approvalCount={approvalCount} onNavigate={navigateTo} />
          </VoiceErrorBoundary>
        </LegacySubpageFrame>
      );
    }

    if ((page === "device-camera" || page.startsWith("device-camera-")) && cameraEnabled) {
      return (
        <LegacySubpageFrame
          backLabel={routeLabel(parentPath || "/device")}
          title="摄像头"
          onBack={goUp}
          phone={phone}
        >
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
        </LegacySubpageFrame>
      );
    }

    if (page === "device-twin" || page.startsWith("device-twin-")) {
      return (
        <LegacySubpageFrame
          backLabel={routeLabel(parentPath || "/device")}
          title="数字孪生"
          onBack={goUp}
          phone={phone}
        >
          <TwinPage
            onNavigate={navigateTo}
            connectionStatus={connectionStatus}
            setConnectionStatus={setConnectionStatus}
            onOpenConnection={openConnectionModal}
          />
        </LegacySubpageFrame>
      );
    }

    if (resolvedRoute.tab === "settings") {
      const section = params?.section || "";
      const advancedLegacyNode = section === "advanced" ? (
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
      ) : null;
      return (
        <SettingsHome
          section={section}
          voiceEnabled={voiceEnabled}
          canEditOperatorSettings={sys.canEditOperatorSettings}
          startupUpdate={sys.startupUpdate}
          onUpdateReport={sys.setStartupUpdate}
          onNavigate={navigateTo}
          onBack={goUp}
          onOpenAuth={() => setShowAuthModal(true)}
          advancedLegacyNode={advancedLegacyNode}
        />
      );
    }

    return null;
  };

  return (
    <HostPageContext.Provider value={currentPath}>
      <div className={`m-ui m-shell${drawActive ? " is-draw-active" : ""}`}>
        <ShellTopBar
          activeTab={resolvedRoute.tab}
          parentPath={parentPath}
          phone={phone}
          onNavigate={navigateTo}
          onGoUp={goUp}
          onPreload={preload}
          onHardwareClick={openConnectionModal}
          onEmergencyStop={handleGlobalEmergencyStop}
          connectionStatus={connectionStatus}
          pillStatus={pillStatus}
          mcpStatus={mcpStatus}
          voiceStatus={voiceStatus}
          activeJobs={activeJobs}
          dryRunStatus={dryRunStatus}
          onDryRunClick={() => navigateTo("/settings/advanced")}
          approvalsEnabled={approvalsEnabled}
          approvalCount={approvalCount}
          onApprovalsClick={openApprovals}
          aiPreviewWaiting={aiPreviewWaiting}
          onOpenAiPreview={reopenAiPreview}
          hasUpdate={Boolean(sys.startupUpdate?.has_update)}
        />

        <AlertStack
          shown={alerts.shownAlerts}
          more={alerts.moreAlerts}
          onAction={alerts.onAction}
          onDismiss={alerts.dismissAlert}
        />

        <div className="m-main" ref={mainRef} tabIndex={-1}>
          {drawMounted ? (
            <div
              className="main-content-viewport m-draw-keepalive m-legacy"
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
            <main key={currentPath}>
              <Suspense fallback={<RouteLoadingCard />}>{renderMainPage()}</Suspense>
            </main>
          )}
        </div>

        {phone ? (
          <PhoneTabBar
            activeTab={resolvedRoute.tab}
            onNavigate={navigateTo}
            onPreload={preload}
            hasUpdate={Boolean(sys.startupUpdate?.has_update)}
          />
        ) : null}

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
        <TwinSheet
          open={twinSheetOpen}
          onClose={() => setTwinSheetOpen(false)}
          source={twinSheetSource}
          connectionStatus={connectionStatus}
        />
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

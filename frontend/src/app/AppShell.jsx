import { isModelPage } from "../features/voice/voiceRoutes.js";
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
import { VoiceRuntimeProvider } from "../features/voice/VoiceRuntimeProvider.jsx";
import { VoiceActivityDock } from "../components/VoiceActivityDock.jsx";
import { VoiceDeviceAllowModal } from "../components/VoiceDeviceAllowModal.jsx";
import { VoiceErrorBoundary } from "../components/VoiceErrorBoundary.jsx";
import { KeyManagerDrawer } from "../components/ai/KeyManagerDrawer.jsx";
import { DeviceHome } from "../features/device/DeviceHome.jsx";
import { HomePageV3 } from "../features/home/HomePageV3.jsx";
import { LegacyWorkbenchView } from "../features/home/LegacyWorkbenchView.jsx";
import { WorksPage } from "../features/home/WorksPage.jsx";
import {
  makeToolTitle,
  normalizeMakeTool,
} from "../features/home/makeBridge.js";
import { useHomeData } from "../features/home/useHomeData.js";
import { MakeSheet } from "../features/make/MakeSheet.jsx";
import {
  ACTIVE_TEST_BURN_STORAGE_KEY,
  FineCalibrationPage,
  MaterialDetailPage,
  MaterialsPage,
  TestBurnSheet,
  useCurrentMachine,
  useMaterialLibrary,
  useTestBurn,
} from "../features/materials/index.js";
import { SettingsHome } from "../features/settings/SettingsHome.jsx";
import { TwinSheet } from "../features/twin/TwinSheet.jsx";
import { useEngraveSession } from "../engrave/useEngraveSession.js";
import { useActiveJobs } from "../jobs/useActiveJobs.js";
import { LinkButton, useTheme } from "../ui/index.js";
import { recentTaskRecall } from "../workbenchParams.js";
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
  TwinPage,
  VoicePage,
  useAppRouter,
} from "./useAppRouter.js";
import { useConnectionLifecycle } from "./useConnectionLifecycle.js";
import { useGlobalEstop } from "./useGlobalEstop.js";
import { useSystemInfo } from "./useSystemInfo.js";
import { useWindowClose } from "./useWindowClose.js";

function safeDecodeSegment(raw) {
  if (!raw) return "";
  try {
    return decodeURIComponent(raw);
  } catch {
    return String(raw);
  }
}

function hasStoredActiveTestBurn() {
  try {
    return Boolean(globalThis.sessionStorage?.getItem?.(ACTIVE_TEST_BURN_STORAGE_KEY));
  } catch {
    return false;
  }
}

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
  const [makeSheet, setMakeSheet] = useState({ open: false, tool: "text" });
  const [testBurnSheet, setTestBurnSheet] = useState({
    open: false,
    material: "椴木",
    thickness: "3",
    purpose: "raster",
  });
  const [twinSheetOpen, setTwinSheetOpen] = useState(false);
  const [twinSheetSource, setTwinSheetSource] = useState(null);
  const openTwinWithLatestRef = useRef(null);
  const homeDataReloadRef = useRef(null);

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

  // 材料库与试刻外壳级常驻：首次进材料页、打开试刻或检测到在途试刻后保持挂载，收起弹层或切页仍继续跟踪与响应急停
  const [materialsActivated, setMaterialsActivated] = useState(
    () => resolvedRoute.tab === "materials" || resolvedRoute.page === "device-laser-fix" || hasStoredActiveTestBurn(),
  );
  useEffect(() => {
    if (resolvedRoute.tab === "materials" || resolvedRoute.page === "device-laser-fix") {
      setMaterialsActivated(true);
    }
  }, [resolvedRoute.tab, resolvedRoute.page]);

  const materialsMachine = useCurrentMachine(connectionStatus, { autoFetchMachines: materialsActivated });
  const materialsLibrary = useMaterialLibrary({
    autoLoad: materialsActivated,
    onExternalUpdate: () => {
      void materialsMachine.refreshMachines();
    },
  });
  const shellTestBurn = useTestBurn({
    machine: materialsMachine,
    connectionStatus,
    dryRunStatus,
    materials: materialsLibrary.materials,
    material: testBurnSheet.material || "椴木",
    thickness: testBurnSheet.thickness || "3",
    readOnly: materialsLibrary.readOnly,
    defaultTestType: "card",
    restoreActive: materialsActivated,
    active: testBurnSheet.open || resolvedRoute.tab === "materials" || resolvedRoute.page === "device-laser-fix",
    onReloadLibrary: materialsLibrary.reload,
  });

  // 创作会话外壳级常驻：与旧工作台隔离本地草稿键（moss-make-v3-*），收起弹层后在途轮询与急停登记完整保留
  const engrave = useEngraveSession({
    connectionForm,
    connectionStatus,
    activeJobs,
    dryRunStatus,
    networkHost: connectionForm.network_host,
    externalMcpStatus: mcpStatus,
    autoPreviewEnabled: makeSheet.open,
    debounceMs: 500,
    persist: true,
    storagePrefix: "moss-make-v3",
    defaultImageOrigin: "center",
    explicitImageOrigin: true,
    confirmStyle: "sheet",
    onSendAccepted: () => {
      setMakeSheet((prev) => ({ ...prev, open: false }));
      void homeDataReloadRef.current?.({ silent: true });
    },
    onLog: emitDeviceLog,
  });

  const homeData = useHomeData({
    connectionStatus,
    connectionForm,
    dryRunStatus,
    activeJobsState,
    enabled: true,
  });
  homeDataReloadRef.current = homeData.reload;

  /**
   * 全站统一创作入口：直接打开 MakeSheet；传入作品/草稿时走回填再打开，只出预览绝不重发；画板作品转 /draw。
   */
  const openMake = useCallback(
    (tool, draft = null) => {
      const normalized = normalizeMakeTool(tool || draft?.source_type);
      if (normalized === "draw") {
        navigateTo("/draw");
        return;
      }
      let finalNorm = normalized;
      if (draft) {
        const recall = recentTaskRecall(draft);
        if (recall) {
          engrave.draft.recallFromWorkflow(recall, draft);
          if (recall.tool) finalNorm = normalizeMakeTool(recall.tool);
        }
      }
      const sheetTool = finalNorm === "gcode" ? "file" : finalNorm;
      setMakeSheet({ open: true, tool: sheetTool });
    },
    [engrave.draft, navigateTo],
  );

  // 首页“接着刻”与创作弹层共用同一套 useEngraveSend 续刻门禁、确认框与在途跟踪
  const handleResumeWork = useCallback(
    (work, progress = null) => {
      const wf = work?.workflow;
      if (!wf?.workflow_id) return;
      void engrave.send.resumeSend({
        workflow: wf,
        progress: progress || undefined,
        status: wf.status,
      });
    },
    [engrave.send],
  );

  const openTestBurn = useCallback(({ material = "椴木", thickness = "3", purpose = "raster" } = {}) => {
    setMaterialsActivated(true);
    setTestBurnSheet({
      open: true,
      material: material || "椴木",
      thickness: String(thickness || "3"),
      purpose: purpose || "raster",
    });
  }, []);

  const handleUseMaterial = useCallback(
    ({ material, thickness } = {}) => {
      if (material) engrave.draft.setSelectedMaterial(material);
      if (thickness && thickness !== "surface") {
        engrave.draft.setSelectedThickness(String(thickness));
      }
      const curTool = engrave.draft.activeTool === "image" ? "image" : "text";
      setMakeSheet({ open: true, tool: curTool });
    },
    [engrave.draft],
  );

  const openTwinFromMake = useCallback(
    (workflow) => {
      setTwinSheetSource(workflow || engrave.preview.workflow || null);
      setTwinSheetOpen(true);
    },
    [engrave.preview.workflow],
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
      ? normalizeMakeTool(resolvedRoute.params?.tool || "text")
      : "text";

  const renderMainPage = () => {
    const { page, params } = resolvedRoute;

    if (page === "home") {
      return (
        <HomePageV3
          homeData={homeData}
          hasRunningJob={hasRunningJob}
          resumeBusy={engrave.send.isPreparing}
          onResumeWork={handleResumeWork}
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
            tool={activeWorkbenchTool}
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

    if (resolvedRoute.tab === "materials") {
      const sub = params?.subpath || "";
      if (page === "material-lab-fix" || sub === "fix") {
        return (
          <FineCalibrationPage
            connectionStatus={connectionStatus}
            dryRunStatus={dryRunStatus}
            initialMaterial={params?.mat || ""}
            library={materialsLibrary}
            machine={materialsMachine}
            testBurn={shellTestBurn}
            hideInlineBack={phone}
            backLabel="材料"
            onBack={goUp}
            onStartTestBurn={openTestBurn}
            onOpenJog={() => navigateTo("/device/laser")}
            onOpenConnection={openConnectionModal}
          />
        );
      }
      const detailName = page === "material-lab-detail" ? params?.mat : safeDecodeSegment(sub);
      if (detailName) {
        return (
          <MaterialDetailPage
            name={detailName}
            connectionStatus={connectionStatus}
            library={materialsLibrary}
            machine={materialsMachine}
            hideInlineBack={phone}
            onBack={goUp}
            onDeleted={() => navigateTo("/material-lab")}
            onStartTestBurn={openTestBurn}
            onUseMaterial={handleUseMaterial}
          />
        );
      }
      return (
        <MaterialsPage
          connectionStatus={connectionStatus}
          hidePageTitle={phone}
          library={materialsLibrary}
          machine={materialsMachine}
          onSelectMaterial={(name) => navigateTo(`/material-lab?mat=${encodeURIComponent(name)}`)}
          onStartTestBurn={openTestBurn}
          onOpenFineCalibration={() => navigateTo("/material-lab?view=fix")}
        />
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

    if (page === "device-laser-fix") {
      return (
        <FineCalibrationPage
          connectionStatus={connectionStatus}
          dryRunStatus={dryRunStatus}
          library={materialsLibrary}
          machine={materialsMachine}
          testBurn={shellTestBurn}
          hideInlineBack={phone}
          backLabel="雕刻机"
          onBack={goUp}
          onStartTestBurn={openTestBurn}
          onOpenJog={() => navigateTo("/device/laser")}
          onOpenConnection={openConnectionModal}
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
        <VoiceErrorBoundary onBack={goUp} backLabel="返回上一级">
          <VoicePage path={currentPath} onBack={goUp} mcpStatus={mcpStatus} approvalCount={approvalCount} onNavigate={navigateTo} />
        </VoiceErrorBoundary>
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
      <VoiceRuntimeProvider enabled={voiceEnabled} path={currentPath} navigate={navigateTo}>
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
              className="main-content-viewport m-draw-keepalive"
              id="draw-keepalive"
              role={drawActive ? "main" : undefined}
              aria-hidden={drawActive ? undefined : true}
              style={drawActive ? undefined : { display: "none" }}
            >
              <Suspense fallback={<RouteLoadingCard />}>
                <DrawPage
                  active={drawActive}
                  onOpenTwin={openTwinFromMake}
                  onOpenTwinHistory={() => navigateTo("/device/twin")}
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
            <main key={isModelPage(currentPath) ? "voice-models" : currentPath.startsWith("/device/voice/home") ? "voice-home" : currentPath}>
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
        <VoiceDeviceAllowModal voiceEnabled={voiceEnabled} voiceStatus={voiceStatus} />
        <MakeSheet
          open={makeSheet.open}
          tool={makeSheet.tool}
          engrave={engrave}
          onClose={() => setMakeSheet((prev) => ({ ...prev, open: false }))}
          connectionForm={connectionForm}
          connectionStatus={connectionStatus}
          activeJobs={activeJobs}
          dryRunStatus={dryRunStatus}
          onNavigate={navigateTo}
          onOpenConnect={openConnectionModal}
          onOpenJog={() => {
            setMakeSheet((prev) => ({ ...prev, open: false }));
            navigateTo("/device/laser");
          }}
          onOpenTwin={openTwinFromMake}
          onOpenAddMaterial={() => {
            setMakeSheet((prev) => ({ ...prev, open: false }));
            navigateTo("/material-lab");
          }}
          onLog={emitDeviceLog}
        />
        <TestBurnSheet
          open={testBurnSheet.open}
          onClose={() => setTestBurnSheet((prev) => ({ ...prev, open: false }))}
          material={testBurnSheet.material}
          thickness={testBurnSheet.thickness}
          purpose={testBurnSheet.purpose}
          connectionStatus={connectionStatus}
          dryRunStatus={dryRunStatus}
          library={materialsLibrary}
          machine={materialsMachine}
          testBurn={shellTestBurn}
          onSelectionChange={({ material, thickness }) =>
            setTestBurnSheet((prev) => ({
              ...prev,
              material: material || prev.material,
              thickness: thickness != null ? String(thickness) : prev.thickness,
            }))
          }
          onOpenJog={() => {
            setTestBurnSheet((prev) => ({ ...prev, open: false }));
            navigateTo("/device/laser");
          }}
          onOpenConnection={openConnectionModal}
          onUseMaterial={handleUseMaterial}
        />
        <TwinSheet
          open={twinSheetOpen}
          onClose={() => setTwinSheetOpen(false)}
          source={twinSheetSource}
          connectionStatus={connectionStatus}
          layer={makeSheet.open ? "sheet-2" : "sheet"}
        />
        <DialogEstop />

        <div className="float-dock-stack">
          <VoiceActivityDock
            voiceEnabled={voiceEnabled}
            voiceStatus={voiceStatus}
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
      </VoiceRuntimeProvider>
    </HostPageContext.Provider>
  );
}

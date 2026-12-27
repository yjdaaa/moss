import { isModelPage } from "../features/voice/voiceRoutes.js";
import React, { Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { hasDesktopSession, isReadOnlyReferenceClient } from "../shared/api/authSession.js";
import { showAlert } from "../ui/appDialog.js";
import { emitDeviceLog } from "../shared/device/deviceConnection.js";
import { HostPageContext } from "../shared/lib/hostPage.js";
import { useDesktopSplitLayout, usePhoneLayout } from "../shared/lib/phoneLayout.js";
import { isVoiceCenterAvailable } from "../shared/voice/voiceApi.js";
import { AiPreviewCenter } from "./AiPreviewCenter.jsx";
import { AlertStack } from "./AlertStack.jsx";
import { AppDialogHost } from "../ui/AppDialog.jsx";
import { ApprovalCenter } from "./ApprovalCenter.jsx";
import { AuthModal } from "./AuthModal.jsx";
import { CloseConfirmModal } from "./CloseConfirmModal.jsx";
import { DeviceConnectionModal } from "./DeviceConnectionModal.jsx";
import { DialogEstop } from "./DialogEstop.jsx";
import { JobProgressDock, useRunPanel } from "./JobProgressDock.jsx";
import { ObsidianSelectHost } from "./ObsidianSelectHost.jsx";
import { VoiceRuntimeProvider } from "../features/voice/VoiceRuntimeProvider.jsx";
import { VoiceActivityDock } from "./VoiceActivityDock.jsx";
import { VoiceDeviceAllowModal } from "./VoiceDeviceAllowModal.jsx";
import { VoiceErrorBoundary } from "./VoiceErrorBoundary.jsx";
import { KeyManagerDrawer } from "../shared/ai/components/KeyManagerDrawer.jsx";
import { DeviceHome } from "../features/device/DeviceHome.jsx";
import { HomePageV3 } from "../features/home/HomePageV3.jsx";
import { useLaserProbe } from "../features/device/useLaserProbe.js";
import { LaserPage } from "../features/device/LaserPage.jsx";
import { WorksPage } from "../features/home/WorksPage.jsx";
import { normalizeMakeTool } from "../features/home/makeBridge.js";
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
import { useTheme } from "../ui/index.js";
import { recentTaskRecall } from "../shared/engrave/workbenchParams.js";
import { pressEstop } from "../shared/job/usePageEstop.js";
import { RouteLoadingCard } from "./BootErrorView.jsx";
import { PhoneTabBar, ShellTopBar } from "./ShellChrome.jsx";
import { SplitTabView } from "./SplitTabView.jsx";
import { derivePillStatus } from "./connectionReducer.js";
import { detectCameraEnabled, isAndroidClient, routeLabel } from "./routes.js";
import { useAlertNavigation } from "./useAlertNavigation.js";
import {
  AiCenterPage,
  CameraPage,
  DrawPage,
  VoicePage,
  useAppRouter,
} from "./useAppRouter.js";
import { useConnectionLifecycle } from "./useConnectionLifecycle.js";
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

/**
 * MOSS 新外壳（版本三，直接替换旧侧栏与旧顶栏）。
 * - 桌面端：标志、五页签、状态胶囊、急停；
 * - 手机端：标题/返回 + 急停、状态行、底部五格（软键盘弹出自动收起）；
 * - 【安全】顶栏急停直接调 `pressEstop`，停哪几台由后端决定；顶栏绝不建立层叠上下文，DialogEstop 保留兜底。
 */
export function AppShell() {
  useTheme();
  const voiceEnabled = isVoiceCenterAvailable();
  const cameraEnabled = detectCameraEnabled(voiceEnabled);
  const mainRef = useRef(null);
  const phone = usePhoneLayout();
  const split = useDesktopSplitLayout();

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
  const [deviceTools, setDeviceTools] = useState(false);
  const [twinSheetSource, setTwinSheetSource] = useState(null);
  const openTwinWithLatestRef = useRef(null);
  const homeDataReloadRef = useRef(null);

  const handleLegacyRedirect = useCallback((params) => {
    if (params?.makeTool) {
      setMakeSheet({ open: true, tool: params.makeTool === "gcode" ? "file" : params.makeTool });
    }
    if (params?.open3d) {
      openTwinWithLatestRef.current?.();
    }
  }, []);

  const {
    path: currentPath,
    route: resolvedRoute,
    parentPath,
    navigate: navigateTo,
    replace: replacePath,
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
  const laserProbe = useLaserProbe(connectionForm, setConnectionStatus);
  const engrave = useEngraveSession({
    verifyConnectionBeforeSend: () => laserProbe.probe(engrave.connectionStatusRef),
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
      run.open();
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
  const run = useRunPanel(activeJobsState, connectionStatus, homeData, engrave.send, sys.hints.activeJobCount);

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

  const twinRoute = resolvedRoute.page.startsWith("device-twin");
  const openTwinFromMake = useCallback(
    (workflow) => {
      setDeviceTools(false);
      setTwinSheetSource(workflow || engrave.preview.workflow || null);
      setTwinSheetOpen(true);
    },
    [engrave.preview.workflow],
  );

  const openTwinWithLatest = useCallback(() => {
    setDeviceTools(true);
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

  // 只收起首页停稳横幅正在展示的那一条；另一台也没停稳时，它的红色提醒照常显示
  const homeHaltSuppressKeys = useMemo(() => {
    const primary = homeData.banners?.primary;
    if (resolvedRoute.page !== "home" || run.expanded || primary?.kind !== "halt") return [];
    return [primary.job.workflowId, primary.job.jobId].filter(Boolean).map((id) => `job-abnormal:${id}`);
  }, [resolvedRoute.page, run.expanded, homeData.banners?.primary]);

  const alerts = useAlertNavigation({
    currentPath,
    mainRef,
    voiceEnabled,
    voiceStatusRef: sys.voiceStatusRef,
    navigate: navigateTo,
    openApprovals,
    setDrawAiSlotJump,
    approvalOpen,
    suppressKeys: homeHaltSuppressKeys,
    approvalSig: sys.hints.pendingApprovalSig,
    activeJobs,
    manualAirOffAlerts: activeJobsState.airAlerts,
    voiceStatus,
    lowDisk: sys.hints.processTraceLowDisk,
  });

  const hasRunningJob = useMemo(() => activeJobs.some((j) => j && !j.stateUnknown), [activeJobs]);
  const splitTab = split && ["device", "settings", "materials"].includes(resolvedRoute.tab)
    ? resolvedRoute.tab
    : "";
  const singlePaneKey = isModelPage(currentPath)
    ? "voice-models"
    : currentPath.startsWith("/device/voice/home")
      ? "voice-home"
      : currentPath;

  const renderMainPage = () => {
    const { page, params } = resolvedRoute;

    if (page === "home") {
      return (
        <HomePageV3
          homeData={{ ...homeData, banners: { ...homeData.banners, run: run.banner } }}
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
            onOpenJog={() => navigateTo("/device/laser/jog")}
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

    if (page === "device" || twinRoute) {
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
          onOpenJog={() => navigateTo("/device/laser/jog")}
          onOpenConnection={openConnectionModal}
        />
      );
    }

    if (page === "device-laser" || page.startsWith("device-laser-")) {
      return (
        <LaserPage key={page} initialPanel={params?.subpath} onReplace={replacePath} onBack={goUp} onNavigate={navigateTo}
          engrave={engrave} onOpenMake={openMake} laserProbe={laserProbe}
          onOpenTask={activeJobs.length || run.lostSend ? () => { run.setShowSend(false); run.open(); } : null}
          connectionStatus={connectionStatus} setConnectionStatus={setConnectionStatus}
          activeJobs={activeJobs} airAlerts={activeJobsState.airAlerts} hasInflightJob={hasInflightJob}
          homeData={homeData} onOpenConnection={openConnectionModal}
          mcpStatus={mcpStatus} voiceStatus={voiceStatus}
          onOpenVoice={voiceEnabled ? () => navigateTo("/device/voice") : null} />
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
        <VoiceErrorBoundary onBack={navigateTo}>
          <CameraPage
            onBack={goUp}
            phone={phone}
            onNavigate={navigateTo}
            voiceMode={voiceStatus?.mode ?? null}
            isDesktop={voiceEnabled}
            hasXiaozhi={voiceEnabled}
            isRemote={isReadOnlyReferenceClient()}
            isAndroid={isAndroidClient()}
          />
        </VoiceErrorBoundary>
      );
    }

    if (resolvedRoute.tab === "settings") {
      const section = params?.section || "";
      const tool = params?.subpath && routeLabel(currentPath) !== "高级" ? params.subpath : "";
      const advancedTools = section === "advanced" ? (
        <VoiceErrorBoundary onBack={navigateTo}>
          <AiCenterPage
            tool={tool}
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
          advancedTitle={tool && routeLabel(currentPath)}
          advancedTools={advancedTools}
        />
      );
    }

    return null;
  };

  return (
    <HostPageContext.Provider value={currentPath}>
      {/* 语音联调的旧锚点都在高级页，保留同页聚焦和展开。 */}
      <VoiceRuntimeProvider enabled={voiceEnabled} path={currentPath === "/settings/advanced/testing" ? "/settings/advanced" : currentPath} navigate={navigateTo}>
      <div className={`m-ui m-shell${drawActive ? " is-draw-active" : ""}`}>
        <ShellTopBar run={run}
          activeTab={resolvedRoute.tab}
          parentPath={parentPath}
          phone={phone}
          onNavigate={navigateTo}
          onGoUp={goUp}
          onPreload={preload}
          onHardwareClick={openConnectionModal}
          onEmergencyStop={() => void pressEstop()}
          connectionStatus={connectionStatus}
          pillStatus={pillStatus}
          mcpStatus={mcpStatus}
          voiceStatus={voiceStatus}
          activeJobs={activeJobs}
          dryRunStatus={dryRunStatus}
          onDryRunClick={() => navigateTo("/settings/advanced/testing")}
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
            <main key={splitTab ? `split-${splitTab}` : singlePaneKey}>
              {splitTab ? (
                <SplitTabView
                  tab={splitTab}
                  currentPath={currentPath}
                  resolvedRoute={resolvedRoute}
                  phone={phone}
                  voiceEnabled={voiceEnabled}
                  cameraEnabled={cameraEnabled}
                  sys={sys}
                  connectionStatus={connectionStatus}
                  setConnectionStatus={setConnectionStatus}
                  dryRunStatus={dryRunStatus}
                  mcpStatus={mcpStatus}
                  voiceStatus={voiceStatus}
                  activeJobs={activeJobs}
                  airAlerts={activeJobsState.airAlerts}
                  hasInflightJob={hasInflightJob}
                  homeData={homeData}
                  engrave={engrave}
                  laserProbe={laserProbe}
                  run={run}
                  approvalCount={approvalCount}
                  materialsLibrary={materialsLibrary}
                  materialsMachine={materialsMachine}
                  shellTestBurn={shellTestBurn}
                  navigateTo={navigateTo}
                  replacePath={replacePath}
                  goUp={goUp}
                  openMake={openMake}
                  openTestBurn={openTestBurn}
                  handleUseMaterial={handleUseMaterial}
                  openConnectionModal={openConnectionModal}
                  onOpenAuth={() => setShowAuthModal(true)}
                />
              ) : (
                <Suspense fallback={<RouteLoadingCard />}>{renderMainPage()}</Suspense>
              )}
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
          onNavigate={(path) => navigateTo(path === "/settings/advanced" ? "/settings/advanced/checkup" : path)}
          connectionStatus={connectionStatus}
          setConnectionStatus={setConnectionStatus}
          onLog={emitDeviceLog}
          hasActiveJob={hasInflightJob}
        />
        <KeyManagerDrawer disabled={!isDesktopWritable} onJumpToSlot={alerts.jumpToSlot} />
        <CloseConfirmModal visible={showCloseModal} onClose={closeWindowModal} onConfirm={handleCloseConfirm} />
        <ApprovalCenter run={run}
          open={approvalOpen}
          onOpenChange={setApprovalOpen}
          onPendingCountChange={setApprovalCount}
          onPendingTargetsChange={setPendingApprovalTargets}
          pendingApprovalSig={sys.hints.pendingApprovalSig}
          dryRunStatus={dryRunStatus}
        />
        <AiPreviewCenter run={run}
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
            navigateTo("/device/laser/jog");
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
            navigateTo("/device/laser/jog");
          }}
          onOpenConnection={openConnectionModal}
          onUseMaterial={handleUseMaterial}
        />
        <TwinSheet
          open={(!split && twinRoute) || twinSheetOpen}
          deviceTools={(!split && twinRoute) || deviceTools}
          onClose={() => {
            setTwinSheetOpen(false);
            if (!split && twinRoute) goUp();
          }}
          source={!split && twinRoute ? null : twinSheetSource}
          setConnectionStatus={setConnectionStatus}
          onOpenConnection={openConnectionModal}
          connectionStatus={connectionStatus}
          layer={makeSheet.open ? "sheet-2" : "sheet"}
        />
        <DialogEstop />

        <VoiceActivityDock run={run}
          voiceEnabled={voiceEnabled}
          voiceStatus={voiceStatus}
          jobs={activeJobs}
          previewWaiting={aiPreviewWaiting}
          onOpenPreview={reopenAiPreview}
          approvalWaiting={approvalOpen ? 0 : approvalCount}
          onOpenApprovals={openApprovals}
        />
        <JobProgressDock run={run} cameraEnabled={cameraEnabled} dryRunStatus={dryRunStatus}
          onNavigate={navigateTo} onOpenTwin={openTwinFromMake} onOpenConnection={openConnectionModal} />

        <ObsidianSelectHost />
        <AppDialogHost />
      </div>
      </VoiceRuntimeProvider>
    </HostPageContext.Provider>
  );
}

import { isModelPage, requestVoiceGoto } from "../features/voice/voiceRoutes.js";
import React, { Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { hasDesktopSession, isReadOnlyReferenceClient } from "../shared/api/authSession.js";
import { emitDeviceLog } from "../shared/device/deviceConnection.js";
import { HostPageContext } from "../shared/lib/hostPage.js";
import { useDesktopSplitLayout, usePhoneLayout } from "../shared/lib/phoneLayout.js";
import { isVoiceCenterAvailable } from "../shared/voice/voiceApi.js";
import { AiPreviewCenter } from "./AiPreviewCenter.jsx";
import { AlertStack } from "./AlertStack.jsx";
import { ApprovalCenter } from "./ApprovalCenter.jsx";
import { DialogEstop } from "./DialogEstop.jsx";
import { EmergencyAlertBar } from "./EmergencyAlertBar.jsx";
import { useRunPanel } from "./JobProgressDock.jsx";
import { VoiceRuntimeProvider } from "../features/voice/VoiceRuntimeProvider.jsx";
import { VoiceErrorBoundary } from "./VoiceErrorBoundary.jsx";
import { DeviceHome } from "../features/device/DeviceHome.jsx";
import { HomePageV3 } from "../features/home/HomePageV3.jsx";
import { buildHomeRunItems, resolveHomeRunHeading } from "../features/home/homeState.js";
import { useLaserProbe } from "../features/device/useLaserProbe.js";
import { LaserPage } from "../features/device/LaserPage.jsx";
import { WorksPage } from "../features/home/WorksPage.jsx";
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
import { useTheme, ToastStack } from "../ui/index.js";
import { pressEstop } from "../shared/job/usePageEstop.js";
import { RouteLoadingCard } from "./BootErrorView.jsx";
import { GlobalSearchModal } from "./GlobalSearchModal.jsx";
import { HomeDropOverlay } from "./HomeDropOverlay.jsx";
import { ShellAuxiliaryOverlays } from "./ShellAuxiliaryOverlays.jsx";
import { PhoneTabBar, ShellTopBar } from "./ShellChrome.jsx";
import { SplitTabView } from "./SplitTabView.jsx";
import { derivePillStatus } from "./connectionReducer.js";
import { buildLaserFixPath, detectCameraEnabled, isAndroidClient, routeLabel } from "./routes.js";
import { useAlertNavigation } from "./useAlertNavigation.js";
import { useEmergencyAlerts } from "./useEmergencyAlerts.js";
import {
  AiCenterPage,
  CameraPage,
  DrawPage,
  VoicePage,
  useAppRouter,
} from "./useAppRouter.js";
import { useConnectionLifecycle } from "./useConnectionLifecycle.js";
import { useGlobalSearch } from "./useGlobalSearch.js";
import { useHomeFileDrop } from "./useHomeFileDrop.js";
import { useShellSheets } from "./useShellSheets.js";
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

  const homeDataReloadRef = useRef(null);
  const engraveRef = useRef(null);
  const activeJobsRef = useRef([]);
  const recentWorksRef = useRef([]);
  const navigateRef = useRef(null);
  const cancelStartupProbeRef = useRef(null);
  const legacyRedirectRef = useRef(null);

  const handleLegacyRedirect = useCallback((params) => {
    legacyRedirectRef.current?.(params);
  }, []);

  const connTargetKeyRef = useRef("");
  const sys = useSystemInfo({ targetKeyRef: connTargetKeyRef });
  const { connectionStatus, setConnectionStatus, connectionStatusRef, dryRunStatus, mcpStatus, voiceStatus } = sys;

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
    voiceMode: voiceStatus?.mode || "",
    mainRef,
    onLegacyRedirect: handleLegacyRedirect,
  });
  navigateRef.current = navigateTo;

  const activeJobsState = useActiveJobs({ activeJobCount: sys.hints.activeJobCount });
  const activeJobs = activeJobsState.jobs;
  activeJobsRef.current = activeJobs;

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
  cancelStartupProbeRef.current = cancelStartupProbe;

  const { open: showCloseModal, close: closeWindowModal, confirm: handleCloseConfirm } = useWindowClose();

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
  const activateMaterials = useCallback(() => setMaterialsActivated(true), []);
  useEffect(() => {
    if (resolvedRoute.tab === "materials" || resolvedRoute.page === "device-laser-fix") {
      setMaterialsActivated(true);
    }
  }, [resolvedRoute.tab, resolvedRoute.page]);

  const [matAddOpen, setMatAddOpen] = useState(false);
  const testBurnOpenSeqRef = useRef(0);
  const sheets = useShellSheets({
    engraveRef,
    activeJobsRef,
    recentWorksRef,
    navigateRef,
    cancelStartupProbeRef,
    activateMaterials,
  });
  legacyRedirectRef.current = (params) => {
    sheets.handleLegacyRedirect(params);
    if (params?.openTestBurn === "card" || params?.openTestBurn === "read") {
      activateMaterials();
      const nonce = ++testBurnOpenSeqRef.current;
      sheets.setTestBurnSheet((prev) => ({
        ...prev,
        open: true,
        purpose: "raster",
        initialMode: params.openTestBurn,
        openNonce: nonce,
      }));
    }
  };

  const approvalsEnabled = hasDesktopSession();
  const { openConnectionModal, openMake, closeMakeSheet, openTestBurn, openTwinFromMake } = sheets;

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
    material: sheets.testBurnSheet.material || "椴木",
    thickness: sheets.testBurnSheet.thickness || "3",
    readOnly: materialsLibrary.readOnly,
    defaultTestType: "card",
    restoreActive: materialsActivated,
    active: sheets.testBurnSheet.open || resolvedRoute.tab === "materials" || resolvedRoute.page === "device-laser-fix",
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
    autoPreviewEnabled: sheets.makeSheet.open,
    debounceMs: 500,
    persist: true,
    storagePrefix: "moss-make-v3",
    defaultImageOrigin: "center",
    explicitImageOrigin: true,
    confirmStyle: "sheet",
    onSendAccepted: () => {
      sheets.markMakeDraftSent();
      run.open();
      closeMakeSheet();
      void homeDataReloadRef.current?.({ silent: true });
    },
    onLog: emitDeviceLog,
  });
  engraveRef.current = engrave;
  const hasImageDraft = Boolean(
    engrave.draft.uploadedImagePath && engrave.draft.uploadedImagePath !== sheets.sentDraftPaths.image,
  );
  const hasFileDraft = Boolean(
    engrave.draft.uploadedGcodePath && engrave.draft.uploadedGcodePath !== sheets.sentDraftPaths.gcode,
  );

  const homeData = useHomeData({
    connectionStatus,
    connectionForm,
    dryRunStatus,
    activeJobsState,
    enabled: true,
  });
  homeDataReloadRef.current = homeData.reload;
  recentWorksRef.current = homeData.recentWorks;
  const run = useRunPanel(activeJobsState, connectionStatus, homeData, engrave.send, sys.hints.activeJobCount);

  const twinRoute = resolvedRoute.page.startsWith("device-twin");
  const isDesktopWritable =
    hasDesktopSession() && !isReadOnlyReferenceClient() && dryRunStatus?.can_edit_operator_settings !== false;

  const emergency = useEmergencyAlerts({
    activeJobs,
    airAlerts: activeJobsState.airAlerts,
    connectionStatus,
    homeData,
    resolveMachineNameFromRun: run.resolveMachineName,
  });

  const alerts = useAlertNavigation({
    currentPath,
    mainRef,
    voiceEnabled,
    voiceStatusRef: sys.voiceStatusRef,
    navigate: navigateTo,
    openApprovals: sheets.openApprovals,
    setDrawAiSlotJump: sheets.setDrawAiSlotJump,
    approvalOpen: sheets.approvalOpen,
    approvalSig: sys.hints.pendingApprovalSig,
    activeJobs,
    voiceStatus,
    lowDisk: sys.hints.processTraceLowDisk,
  });

  const hasRunningJob = useMemo(() => activeJobs.some((j) => j && !j.stateUnknown), [activeJobs]);

  const [dropNotice, setDropNotice] = useState(null);
  const dropNoticeSeqRef = useRef(0);
  const showDropNotice = useCallback((message) => {
    if (!message) return;
    const id = `drop-${++dropNoticeSeqRef.current}`;
    setDropNotice({ id, tone: "warn", title: message, durationMs: 4500 });
  }, []);
  const clearDropNotice = useCallback(() => setDropNotice(null), []);

  const modalBlocking =
    sheets.makeSheet.open
    || sheets.testBurnSheet.open
    || sheets.twinSheetOpen
    || (!split && twinRoute)
    || sheets.showConnectionModal
    || sheets.showAuthModal
    || sheets.approvalOpen
    || showCloseModal;

  const globalSearch = useGlobalSearch({
    voiceEnabled,
    cameraEnabled,
    canEditOperatorSettings: sys.canEditOperatorSettings,
    recentWorks: homeData.recentWorks,
    blocked: modalBlocking,
    activateMaterials,
  });

  const homeDrop = useHomeFileDrop({
    phone,
    onHome: resolvedRoute.page === "home",
    drawActive,
    blocked: modalBlocking || globalSearch.open,
    onOpenMakeWithFile: sheets.openMakeWithFile,
    onNavigate: navigateTo,
    onLog: emitDeviceLog,
    onNotice: showDropNotice,
  });

  const splitTab = split && ["device", "settings", "materials"].includes(resolvedRoute.tab)
    ? resolvedRoute.tab
    : "";
  const homeRunItems = useMemo(
    () => (run?.banner ? buildHomeRunItems({ ...run.banner, recentWorks: homeData.recentWorks }) : []),
    [run?.banner, homeData.recentWorks],
  );
  const homeHeading = useMemo(() => resolveHomeRunHeading(homeRunItems), [homeRunItems]);

  const singlePaneKey = isModelPage(currentPath)
    ? "voice-models"
    : currentPath.startsWith("/device/voice/home")
      ? "voice-home"
      : resolvedRoute.page === "works"
        ? "works"
        : currentPath;

  const renderMainPage = () => {
    const { page, params } = resolvedRoute;

    if (page === "home") {
      return (
        <HomePageV3
          homeData={{ ...homeData, banners: { ...homeData.banners, run: run.banner } }}
          runItems={homeRunItems}
          hasRunningJob={hasRunningJob}
          resumeBusy={engrave.send.isPreparing}
          hasImageDraft={hasImageDraft}
          hasFileDraft={hasFileDraft}
          onResumeWork={sheets.handleResumeWork}
          onOpenMake={openMake}
          onPickMakeFile={sheets.pickMakeFileFromHome}
          onNavigate={navigateTo}
          onOpenConnection={openConnectionModal}
        />
      );
    }

    if (page === "works") {
      return (
        <WorksPage
          homeData={homeData}
          initialTab={params?.tab || "all"}
          initialQuery={params?.q || ""}
          onOpenMake={openMake}
          onNavigate={navigateTo}
          onBack={goUp}
        />
      );
    }

    if (resolvedRoute.tab === "materials") {
      const sub = params?.subpath || "";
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
            onUseMaterial={sheets.handleUseMaterial}
          />
        );
      }
      return (
        <MaterialsPage
          connectionStatus={connectionStatus}
          hidePageTitle={phone}
          addSheetOpen={matAddOpen}
          onAddSheetOpenChange={setMatAddOpen}
          library={materialsLibrary}
          machine={materialsMachine}
          onSelectMaterial={(name) => navigateTo(`/material-lab?mat=${encodeURIComponent(name)}`)}
          onStartTestBurn={openTestBurn}
          onOpenFineCalibration={({ material, thickness } = {}) =>
            navigateTo(buildLaserFixPath({ mat: material || "", thick: thickness || "", from: "materials" }))
          }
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
          initialMaterial={params?.mat || ""}
          initialThickness={params?.thick || ""}
          library={materialsLibrary}
          machine={materialsMachine}
          testBurn={shellTestBurn}
          hideInlineBack={phone}
          backLabel={params?.from === "materials" ? "材料" : "雕刻机"}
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
          onOpenConnection={openConnectionModal}
          mcpStatus={mcpStatus} voiceStatus={voiceStatus}
          onOpenVoice={voiceEnabled ? () => navigateTo("/device/voice") : null} />
      );
    }

    if ((page === "device-voice" || page.startsWith("device-voice-")) && voiceEnabled) {
      return (
        <VoiceErrorBoundary onBack={goUp} backLabel="返回上一级">
          <VoicePage path={currentPath} onBack={goUp} mcpStatus={mcpStatus} approvalCount={sheets.approvalCount} onNavigate={navigateTo} />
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
          onOpenAuth={() => sheets.setShowAuthModal(true)}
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
          <ShellTopBar
            run={run}
            activeTab={resolvedRoute.tab}
            homeTitle={homeHeading}
            parentPath={splitTab ? null : parentPath}
            phone={phone}
            onNavigate={navigateTo}
            onGoUp={goUp}
            onPreload={preload}
            onHardwareClick={openConnectionModal}
            onOpenSearch={globalSearch.openSearch}
            onEmergencyStop={() => void pressEstop()}
            connectionStatus={connectionStatus}
            pillStatus={pillStatus}
            mcpStatus={mcpStatus}
            voiceStatus={voiceStatus}
            activeJobs={activeJobs}
            dryRunStatus={dryRunStatus}
            onDryRunClick={() => navigateTo("/settings/advanced/testing")}
            approvalsEnabled={approvalsEnabled}
            approvalCount={sheets.approvalCount}
            onApprovalsClick={sheets.openApprovals}
            aiPreviewWaiting={sheets.aiPreviewWaiting}
            onOpenAiPreview={sheets.reopenAiPreview}
            hasUpdate={Boolean(sys.startupUpdate?.has_update)}
            hasEmergency={emergency.items.length > 0}
          />

          <div
            className="m-emergency-spacer"
            style={{ height: "var(--m-emergency-bar-h, 0px)" }}
            aria-hidden="true"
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
                    aiSlotJump={sheets.drawAiSlotJump}
                    onAiSlotJumpHandled={sheets.clearDrawAiSlotJump}
                  />
                </Suspense>
              </div>
            ) : null}

            {drawActive ? null : splitTab ? (
              <SplitTabView
                key={`split-${splitTab}`}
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
                engrave={engrave}
                laserProbe={laserProbe}
                run={run}
                approvalCount={sheets.approvalCount}
                materialsLibrary={materialsLibrary}
                materialsMachine={materialsMachine}
                shellTestBurn={shellTestBurn}
                matAddOpen={matAddOpen}
                onMatAddOpenChange={setMatAddOpen}
                navigateTo={navigateTo}
                replacePath={replacePath}
                goUp={goUp}
                openMake={openMake}
                openTestBurn={openTestBurn}
                handleUseMaterial={sheets.handleUseMaterial}
                openConnectionModal={openConnectionModal}
                onOpenAuth={() => sheets.setShowAuthModal(true)}
              />
            ) : (
              <main key={singlePaneKey}>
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

          {sys.hints.agentActivity && (
            <button type="button" className="m-agent-notice" onClick={() => requestVoiceGoto({ group: "agent" })}>
              {sys.hints.agentActivity === "running" ? "本机 Agent 运行中 · 查看或停止" : "本机 Agent 已结束 · 查看记录"}
            </button>
          )}
          <ApprovalCenter
            run={run}
            open={sheets.approvalOpen}
            onOpenChange={sheets.setApprovalOpen}
            onPendingCountChange={sheets.setApprovalCount}
            onPendingTargetsChange={sheets.setPendingApprovalTargets}
            pendingApprovalSig={sys.hints.pendingApprovalSig}
            dryRunStatus={dryRunStatus}
          />
          <AiPreviewCenter
            run={run}
            pendingApprovalTargets={sheets.pendingApprovalTargets}
            onWaitingChange={sheets.setAiPreviewWaiting}
            reopenNonce={sheets.aiPreviewReopen}
            onOpenConnection={openConnectionModal}
            aiPreviewSig={sys.hints.aiPreviewSig}
            connectionStatus={connectionStatus}
            dryRunStatus={dryRunStatus}
          />
          <MakeSheet
            open={sheets.makeSheet.open}
            tool={sheets.makeSheet.tool}
            incomingFile={sheets.incomingFile}
            engrave={engrave}
            onClose={closeMakeSheet}
            connectionForm={connectionForm}
            connectionStatus={connectionStatus}
            activeJobs={activeJobs}
            dryRunStatus={dryRunStatus}
            onNavigate={navigateTo}
            onOpenConnect={openConnectionModal}
            onOpenJog={() => {
              closeMakeSheet();
              navigateTo("/device/laser/jog");
            }}
            onOpenTwin={openTwinFromMake}
            onOpenAddMaterial={() => {
              closeMakeSheet();
              navigateTo("/material-lab");
            }}
            onLog={emitDeviceLog}
          />
          <TestBurnSheet
            open={sheets.testBurnSheet.open}
            onClose={() => sheets.setTestBurnSheet((prev) => ({ ...prev, open: false }))}
            material={sheets.testBurnSheet.material}
            thickness={sheets.testBurnSheet.thickness}
            purpose={sheets.testBurnSheet.purpose}
            initialMode={sheets.testBurnSheet.initialMode || ""}
            openNonce={sheets.testBurnSheet.openNonce || 0}
            connectionStatus={connectionStatus}
            dryRunStatus={dryRunStatus}
            library={materialsLibrary}
            machine={materialsMachine}
            testBurn={shellTestBurn}
            onRequestAddMaterial={() => {
              navigateTo("/material-lab");
              setMatAddOpen(true);
            }}
            onSelectionChange={({ material, thickness }) =>
              sheets.setTestBurnSheet((prev) => ({
                ...prev,
                material: material || prev.material,
                thickness: thickness != null ? String(thickness) : prev.thickness,
              }))
            }
            onOpenJog={() => {
              sheets.setTestBurnSheet((prev) => ({ ...prev, open: false }));
              navigateTo("/device/laser/jog");
            }}
            onOpenConnection={openConnectionModal}
            onUseMaterial={sheets.handleUseMaterial}
          />
          <TwinSheet
            open={(!split && twinRoute) || sheets.twinSheetOpen}
            deviceTools={(!split && twinRoute) || sheets.deviceTools}
            onClose={() => {
              sheets.setTwinSheetOpen(false);
              if (!split && twinRoute) goUp();
            }}
            source={!split && twinRoute ? null : sheets.twinSheetSource}
            setConnectionStatus={setConnectionStatus}
            onOpenConnection={openConnectionModal}
            connectionStatus={connectionStatus}
            layer={sheets.makeSheet.open ? "sheet-2" : "sheet"}
          />
          <GlobalSearchModal
            open={globalSearch.open}
            works={globalSearch.works}
            materials={materialsLibrary.materials}
            pageEntries={globalSearch.pageEntries}
            phone={phone}
            onClose={globalSearch.closeSearch}
            onSelectWork={(card) => {
              if (card.sourceType === "draw") navigateTo("/draw");
              else openMake(card.sourceType, card.workflow);
            }}
            onSelectMaterial={(name) => navigateTo(`/material-lab?mat=${encodeURIComponent(name)}`)}
            onSelectPage={(entry) => {
              if (entry.action === "connection") openConnectionModal();
              else if (entry.path) navigateTo(entry.path);
            }}
          />
          <HomeDropOverlay active={homeDrop.active} kind={homeDrop.kind} />
          {dropNotice ? (
            <ToastStack
              items={[dropNotice]}
              onDismiss={clearDropNotice}
              data-testid="home-drop-toast"
            />
          ) : null}
          <DialogEstop />
          <EmergencyAlertBar {...emergency} />
          <ShellAuxiliaryOverlays
            showAuthModal={sheets.showAuthModal}
            onCloseAuth={() => sheets.setShowAuthModal(false)}
            showConnectionModal={sheets.showConnectionModal}
            onCloseConnection={() => sheets.setShowConnectionModal(false)}
            onNavigate={navigateTo}
            connectionStatus={connectionStatus}
            setConnectionStatus={setConnectionStatus}
            hasInflightJob={hasInflightJob}
            isDesktopWritable={isDesktopWritable}
            onJumpToSlot={alerts.jumpToSlot}
            showCloseModal={showCloseModal}
            onCloseWindowModal={closeWindowModal}
            onConfirmWindowClose={handleCloseConfirm}
            voiceEnabled={voiceEnabled}
            voiceStatus={voiceStatus}
            run={run}
            activeJobs={activeJobs}
            aiPreviewWaiting={sheets.aiPreviewWaiting}
            onOpenAiPreview={sheets.reopenAiPreview}
            approvalOpen={sheets.approvalOpen}
            approvalCount={sheets.approvalCount}
            onOpenApprovals={sheets.openApprovals}
            cameraEnabled={cameraEnabled}
            dryRunStatus={dryRunStatus}
            onOpenTwin={openTwinFromMake}
            onOpenConnection={openConnectionModal}
          />
        </div>
      </VoiceRuntimeProvider>
    </HostPageContext.Provider>
  );
}

import React, { Suspense, useEffect, useState } from "react";
import { Layers } from "lucide-react";
import { isReadOnlyReferenceClient } from "../shared/api/authSession.js";
import { emitDeviceLog } from "../shared/device/deviceConnection.js";
import { DeviceSplitNav } from "../features/device/DeviceHome.jsx";
import { LaserPage } from "../features/device/LaserPage.jsx";
import { FineCalibrationPage, MaterialDetailPage, MaterialsPage } from "../features/materials/index.js";
import { SettingsHome } from "../features/settings/SettingsHome.jsx";
import { SettingsSplitNav } from "../features/settings/SettingsSplitNav.jsx";
import { isModelPage } from "../features/voice/voiceRoutes.js";
import { Button, CardBlock, Empty, Group, Spinner, SplitLayout } from "../ui/index.js";
import { RouteLoadingCard } from "./BootErrorView.jsx";
import { VoiceErrorBoundary } from "./VoiceErrorBoundary.jsx";
import { isAndroidClient, routeLabel } from "./routes.js";
import { AiCenterPage, CameraPage, DeviceTwinPage, VoicePage } from "./useAppRouter.js";

function safeDecodeSegment(raw) {
  if (!raw) return "";
  try {
    return decodeURIComponent(raw);
  } catch {
    return String(raw);
  }
}

function deviceSectionOf(page) {
  if (page === "device-voice" || page.startsWith("device-voice-")) return "voice";
  if (page === "device-camera" || page.startsWith("device-camera-")) return "camera";
  if (page.startsWith("device-twin")) return "twin";
  return "laser";
}

function resolveDevicePaneKey(currentPath, page, section) {
  if (section === "twin") return "device-twin";
  if (section === "laser") return page === "device" ? "device-laser" : page;
  if (isModelPage(currentPath)) return "voice-models";
  if (currentPath.startsWith("/device/voice/home")) return "voice-home";
  return currentPath;
}

/**
 * 电脑宽屏（≥ 900 px）下的设备、设置、材料两栏容器。
 * 左栏位于带 key 的右栏之外，切换条目时不重建，保留搜索词、焦点与滚动位置。
 */
export function SplitTabView({
  tab,
  currentPath,
  resolvedRoute,
  phone,
  voiceEnabled,
  cameraEnabled,
  sys,
  connectionStatus,
  setConnectionStatus,
  dryRunStatus,
  mcpStatus,
  voiceStatus,
  activeJobs,
  airAlerts,
  hasInflightJob,
  homeData,
  engrave,
  laserProbe,
  run,
  approvalCount,
  materialsLibrary,
  materialsMachine,
  shellTestBurn,
  navigateTo,
  replacePath,
  goUp,
  openMake,
  openTestBurn,
  handleUseMaterial,
  openConnectionModal,
  onOpenAuth,
}) {
  const [cameraLive, setCameraLive] = useState(false);
  const [twinFullWidth, setTwinFullWidth] = useState(false);
  const [matAddOpen, setMatAddOpen] = useState(false);

  const { page, params } = resolvedRoute;
  const deviceSection = tab === "device" ? deviceSectionOf(page) : "";

  useEffect(() => {
    if (deviceSection !== "twin" && twinFullWidth) {
      setTwinFullWidth(false);
    }
  }, [deviceSection, twinFullWidth]);

  useEffect(() => {
    if (deviceSection !== "camera" && cameraLive) {
      setCameraLive(false);
    }
  }, [deviceSection, cameraLive]);

  if (tab === "device") {
    const paneKey = resolveDevicePaneKey(currentPath, page, deviceSection);
    let rightPane = null;

    if (page === "device-laser-fix") {
      rightPane = (
        <FineCalibrationPage
          embedded
          connectionStatus={connectionStatus}
          dryRunStatus={dryRunStatus}
          library={materialsLibrary}
          machine={materialsMachine}
          testBurn={shellTestBurn}
          hideInlineBack={false}
          backLabel="雕刻机"
          onBack={() => navigateTo("/device/laser")}
          onStartTestBurn={openTestBurn}
          onOpenJog={() => navigateTo("/device/laser/jog")}
          onOpenConnection={openConnectionModal}
        />
      );
    } else if (deviceSection === "laser") {
      rightPane = (
        <LaserPage
          embedded
          initialPanel={params?.subpath}
          onReplace={replacePath}
          onBack={goUp}
          onNavigate={navigateTo}
          engrave={engrave}
          onOpenMake={openMake}
          laserProbe={laserProbe}
          onOpenTask={activeJobs.length || run.lostSend ? () => { run.setShowSend(false); run.open(); } : null}
          connectionStatus={connectionStatus}
          setConnectionStatus={setConnectionStatus}
          activeJobs={activeJobs}
          airAlerts={airAlerts}
          hasInflightJob={hasInflightJob}
          homeData={homeData}
          onOpenConnection={openConnectionModal}
          mcpStatus={mcpStatus}
          voiceStatus={voiceStatus}
          onOpenVoice={voiceEnabled ? () => navigateTo("/device/voice") : null}
        />
      );
    } else if (deviceSection === "voice" && voiceEnabled) {
      rightPane = (
        <VoiceErrorBoundary onBack={goUp} backLabel="返回上一级">
          <VoicePage
            embedded
            path={currentPath}
            onBack={goUp}
            mcpStatus={mcpStatus}
            approvalCount={approvalCount}
            onNavigate={navigateTo}
          />
        </VoiceErrorBoundary>
      );
    } else if (deviceSection === "camera" && cameraEnabled) {
      rightPane = (
        <VoiceErrorBoundary onBack={navigateTo}>
          <CameraPage
            embedded
            onLiveChange={setCameraLive}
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
    } else if (deviceSection === "twin") {
      rightPane = (
        <DeviceTwinPage
          embedded
          fullWidth={twinFullWidth}
          onToggleFullWidth={() => setTwinFullWidth((v) => !v)}
          onClose={() => navigateTo("/device/laser")}
          source={null}
          connectionStatus={connectionStatus}
          setConnectionStatus={setConnectionStatus}
          onOpenConnection={openConnectionModal}
        />
      );
    }

    return (
      <SplitLayout
        title={phone ? "" : "设备"}
        navLabel="设备导航"
        fullWidth={deviceSection === "twin" && twinFullWidth}
        nav={
          <DeviceSplitNav
            activeSection={deviceSection}
            connectionStatus={connectionStatus}
            voiceEnabled={voiceEnabled}
            cameraEnabled={cameraEnabled}
            voiceStatus={voiceStatus}
            mcpStatus={mcpStatus}
            activeJobs={activeJobs}
            airAlerts={airAlerts}
            cameraLive={cameraLive}
            onNavigate={navigateTo}
          />
        }
      >
        <div className="m-split-pane" key={paneKey}>
          <Suspense fallback={<RouteLoadingCard />}>{rightPane}</Suspense>
        </div>
      </SplitLayout>
    );
  }

  if (tab === "settings") {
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
      <SplitLayout
        title={phone ? "" : "设置"}
        navLabel="设置导航"
        nav={
          <SettingsSplitNav
            activeSection={section}
            canEditOperatorSettings={sys.canEditOperatorSettings}
            startupUpdate={sys.startupUpdate}
            onNavigate={navigateTo}
          />
        }
      >
        <div className="m-split-pane" key={currentPath}>
          <Suspense fallback={<RouteLoadingCard />}>
            <SettingsHome
              embedded
              section={section}
              voiceEnabled={voiceEnabled}
              canEditOperatorSettings={sys.canEditOperatorSettings}
              startupUpdate={sys.startupUpdate}
              onUpdateReport={sys.setStartupUpdate}
              onNavigate={navigateTo}
              onBack={goUp}
              onOpenAuth={onOpenAuth}
              advancedTitle={tool && routeLabel(currentPath)}
              advancedTools={advancedTools}
            />
          </Suspense>
        </div>
      </SplitLayout>
    );
  }

  // tab === "materials"
  const sub = params?.subpath || "";
  const isFix = page === "material-lab-fix" || sub === "fix";
  const explicitName = page === "material-lab-detail"
    ? params?.mat
    : (sub && sub !== "fix" ? safeDecodeSegment(sub) : "");
  const allNames = Object.keys(materialsLibrary.materials || {});
  const defaultName = materialsLibrary.filteredMaterials?.[0] || allNames[0] || "";
  const activeName = isFix ? "" : (explicitName || defaultName);
  const paneKey = isFix ? "mat-fix" : activeName ? `mat:${activeName}` : "mat-empty";

  let matPane = null;
  if (isFix) {
    matPane = (
      <FineCalibrationPage
        embedded
        connectionStatus={connectionStatus}
        dryRunStatus={dryRunStatus}
        initialMaterial={params?.mat || ""}
        library={materialsLibrary}
        machine={materialsMachine}
        testBurn={shellTestBurn}
        hideInlineBack
        backLabel="材料"
        onBack={goUp}
        onStartTestBurn={openTestBurn}
        onOpenJog={() => navigateTo("/device/laser/jog")}
        onOpenConnection={openConnectionModal}
      />
    );
  } else if (explicitName) {
    matPane = (
      <MaterialDetailPage
        embedded
        name={explicitName}
        connectionStatus={connectionStatus}
        library={materialsLibrary}
        machine={materialsMachine}
        hideInlineBack
        onBack={null}
        onDeleted={() => navigateTo("/material-lab")}
        onStartTestBurn={openTestBurn}
        onUseMaterial={handleUseMaterial}
      />
    );
  } else if (materialsLibrary.error) {
    matPane = (
      <Group>
        <CardBlock>
          <Empty
            icon={<Layers />}
            title="暂时读不到材料库"
            detail={materialsLibrary.error}
            actions={
              <Button
                variant="pri"
                size="sm"
                busy={Boolean(materialsLibrary.retrying)}
                onClick={() => void materialsLibrary.retry?.()}
              >
                重试
              </Button>
            }
          />
        </CardBlock>
      </Group>
    );
  } else if (!materialsLibrary.ready && !materialsLibrary.loaded) {
    matPane = (
      <Group>
        <CardBlock>
          <Spinner label="正在读取材料库…" />
        </CardBlock>
      </Group>
    );
  } else if (defaultName) {
    matPane = (
      <MaterialDetailPage
        embedded
        name={defaultName}
        connectionStatus={connectionStatus}
        library={materialsLibrary}
        machine={materialsMachine}
        hideInlineBack
        onBack={null}
        onDeleted={() => navigateTo("/material-lab")}
        onStartTestBurn={openTestBurn}
        onUseMaterial={handleUseMaterial}
      />
    );
  } else {
    matPane = (
      <Group>
        <CardBlock>
          <Empty
            icon={<Layers />}
            title="还没有材料"
            detail="添加第一种材料后，这里会显示每种刻法的功率和速度。"
            actions={
              !materialsLibrary.readOnly ? (
                <Button variant="pri" size="sm" onClick={() => setMatAddOpen(true)}>
                  添加一种材料
                </Button>
              ) : null
            }
          />
        </CardBlock>
      </Group>
    );
  }

  return (
    <SplitLayout
      title={phone ? "" : "材料"}
      navLabel="材料列表"
      nav={
        <MaterialsPage
          splitSidebar
          activeMaterial={activeName}
          activeFix={isFix}
          addSheetOpen={matAddOpen}
          onAddSheetOpenChange={setMatAddOpen}
          connectionStatus={connectionStatus}
          library={materialsLibrary}
          machine={materialsMachine}
          onSelectMaterial={(name) => navigateTo(`/material-lab?mat=${encodeURIComponent(name)}`)}
          onStartTestBurn={openTestBurn}
          onOpenFineCalibration={() => navigateTo("/material-lab?view=fix")}
        />
      }
    >
      <div className="m-split-pane" key={paneKey}>
        <Suspense fallback={<RouteLoadingCard />}>{matPane}</Suspense>
      </div>
    </SplitLayout>
  );
}

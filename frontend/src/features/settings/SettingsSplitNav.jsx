import React, { useEffect, useState } from "react";
import { RefreshCw, SlidersHorizontal, Smartphone, KeyRound, Wrench } from "lucide-react";
import { getJson } from "../../api/client.js";
import { useAiRegistry } from "../../shared/ai/aiRegistryStore.js";
import { hasDesktopSession, isReadOnlyReferenceClient, isRemoteMode } from "../../shared/api/authSession.js";
import { shouldShowExportSettings } from "../../shared/lib/exportSettings.js";
import { SplitNavItem, SplitNavList } from "../../ui/index.js";
import { version as packageVersion } from "../../../package.json";

const FALLBACK_APP_VERSION =
  typeof __MOSS_FRONTEND_VERSION__ === "string" && __MOSS_FRONTEND_VERSION__
    ? __MOSS_FRONTEND_VERSION__
    : packageVersion;

/**
 * 电脑两栏 · 设置左栏导航：常用、用手机控制、AI 账号、软件更新、高级。
 * 放在带 key 的右栏内容之外，切换设置分区时不重建。
 */
export function SettingsSplitNav({
  activeSection = "",
  canEditOperatorSettings = true,
  startupUpdate = null,
  onNavigate = null,
}) {
  const canEdit = !isReadOnlyReferenceClient() && canEditOperatorSettings !== false;
  const canManageAiModels = hasDesktopSession() && canEdit;
  const remote = isRemoteMode();
  const showExport = shouldShowExportSettings();

  const { snapshot: aiSnapshot, error: aiError } = useAiRegistry({
    enabled: canManageAiModels,
    autoLoad: canManageAiModels,
  });

  const [version, setVersion] = useState(FALLBACK_APP_VERSION);
  useEffect(() => {
    let alive = true;
    void getJson("/api/system/info").then((res) => {
      if (alive && res?.ok && res?.data?.success && res?.data?.result?.version) {
        setVersion(res.data.result.version);
      }
    });
    return () => {
      alive = false;
    };
  }, []);

  const providers = Array.isArray(aiSnapshot?.providers) ? aiSnapshot.providers : [];
  const keyedProviders = providers.filter((p) => p.has_key).length;
  const aiSub = !canManageAiModels
    ? "仅电脑可改"
    : aiError ? "读取失败" : !aiSnapshot ? "读取中…" : keyedProviders > 0
      ? `已连 ${keyedProviders} 家`
      : "未添加";

  const generalParts = ["外观"];
  if (!remote) generalParts.push("通知");
  if (showExport) generalParts.push("保存位置");

  const updateSub = startupUpdate?.has_update
    ? `现在是 v${version} · 可更新 v${startupUpdate.latest_version}`
    : `现在是 v${version}`;

  const isGeneral = !activeSection || activeSection === "out";

  return (
    <SplitNavList label="设置导航" data-testid="settings-split-nav">
      <SplitNavItem
        icon={<SlidersHorizontal />}
        title="常用"
        subtitle={generalParts.join("、")}
        active={isGeneral}
        data-testid="settings-entry-general"
        onClick={() => onNavigate?.("/settings")}
      />
      <SplitNavItem
        icon={<Smartphone />}
        title={remote ? "连接电脑 MOSS" : "用手机控制"}
        subtitle={remote ? "已连接电脑端" : "连上这台电脑"}
        active={activeSection === "phone"}
        data-testid="settings-entry-phone"
        onClick={() => onNavigate?.("/settings/phone")}
      />
      <SplitNavItem
        icon={<KeyRound />}
        title="AI 账号"
        subtitle={aiSub}
        active={activeSection === "ai"}
        data-testid="settings-entry-ai"
        onClick={() => onNavigate?.("/settings/ai")}
      />
      {canEdit ? (
        <SplitNavItem
          icon={<RefreshCw />}
          title="软件更新"
          subtitle={updateSub}
          active={activeSection === "update"}
          data-testid="settings-entry-update"
          onClick={() => onNavigate?.("/settings/update")}
        />
      ) : null}
      <SplitNavItem
        icon={<Wrench />}
        title="高级"
        subtitle="端口、记录、测试"
        active={activeSection === "advanced"}
        data-testid="settings-entry-advanced"
        onClick={() => onNavigate?.("/settings/advanced")}
      />
    </SplitNavList>
  );
}

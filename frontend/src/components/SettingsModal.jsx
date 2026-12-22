import React, { useState, useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { Settings, X, ShieldAlert, Monitor, Network, Link2, CheckCircle2, AlertCircle, EyeOff, RefreshCw, Bell, KeyRound, ChevronRight } from "lucide-react";
import { getJson, postJson } from "../api/client.js";
import { showAlert, showConfirm } from "../appDialog.js";
import { isTopmostModalBackdrop } from "./AppDialog.jsx";
import { useModalFocusTrap } from "./useModalFocusTrap.js";

import { FoldHeader } from "./FoldHeader.jsx";
import { ExportSettingsSection } from "./ExportSettingsSection.jsx";
import { ProcessTraceSection } from "./ProcessTraceSection.jsx";
import { PhoneLinkSection } from "./PhoneLinkSection.jsx";
import { hasDesktopSession, isReadOnlyReferenceClient, isRemoteMode } from "../authSession.js";
import { shouldShowExportSettings } from "../exportSettings.js";
import { preferencesShowJev } from "../voiceState.js";
import { JevSettingsSection } from "./JevSettingsSection.jsx";
import { openKeyManagerDrawer, useAiRegistry } from "../aiRegistryStore.js";
import { readHideTopPills, writeHideTopPills } from "../foldState.js";
import { readDesktopNotify, writeDesktopNotify } from "../alertsState.js";
import { trayActionCopy } from "../platform.js";
import { appUpdateActionLabel, appUpdateAvailable, appUpdateBusy, appUpdateInstall, appUpdateProgressView, appUpdateScopeProgress, appUpdateStatus } from "../appUpdate.js";
import { version as packageVersion } from "../../package.json";

const FALLBACK_APP_VERSION =
  typeof __MOSS_FRONTEND_VERSION__ === "string" && __MOSS_FRONTEND_VERSION__
    ? __MOSS_FRONTEND_VERSION__
    : packageVersion;

/** 端口草稿改动判定：合法十进制整数按数值与已保存端口比较（如 `09666` 与 `9666` 视为相同），空白或非纯数字按改动处理。 */
export function isPortDraftDirty(portInput, savedPort) {
  const trimmed = String(portInput ?? "").trim();
  if (!/^\d+$/.test(trimmed)) return trimmed !== String(savedPort);
  return Number(trimmed) !== Number(savedPort);
}

export function SettingsModal(props) {
  // 关闭即卸载内层状态，确保上次点开的明文 API 密钥与未保存草稿不会在下次打开时残留裸露
  if (!props.visible) return null;
  return <SettingsModalBody {...props} />;
}

function SettingsModalBody({
  onClose,
  onOpenVoice = null,
  hideTopPills: hideTopPillsProp,
  onHideTopPillsChange = null,
  initialUpdateReport = null,
  focusUpdateSection = false,
  onUpdateReport = null,
}) {
  const [closeAction, setCloseAction] = useState("ask");
  // 「桌面通知」开关（融合技术书 r89）：只管窗口不在前台时是否发系统通知，应用内提示不受影响
  const [desktopNotify, setDesktopNotify] = useState(() => readDesktopNotify());
  const [hideTopPills, setHideTopPills] = useState(() =>
    typeof hideTopPillsProp === "boolean" ? hideTopPillsProp : readHideTopPills()
  );
  const [portInput, setPortInput] = useState("9666");
  const [savedPort, setSavedPort] = useState(9666);
  const [systemInfo, setSystemInfo] = useState(null);
  const [saveStatus, setSaveStatus] = useState("");
  const [savingPort, setSavingPort] = useState(false);
  const [mcpEndpointInput, setMcpEndpointInput] = useState("");
  const [savingMcpEndpoint, setSavingMcpEndpoint] = useState(false);
  const [mcpSaveStatus, setMcpSaveStatus] = useState("");
  const [phonePinDirty, setPhonePinDirty] = useState(false);
  const [jevDirty, setJevDirty] = useState(false);
  const [jevBusy, setJevBusy] = useState(false);
  const [autoCheckUpdate, setAutoCheckUpdate] = useState(true);
  const [checkPrerelease, setCheckPrerelease] = useState(false);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateReport, setUpdateReport] = useState(() => initialUpdateReport);
  const [updateError, setUpdateError] = useState("");
  // 应用内更新（2026-11-07）：supported/unsupported_reason/platform 来自客户端主窗口，progress 为下载安装进度
  const [installInfo, setInstallInfo] = useState(null);
  const [installProgress, setInstallProgress] = useState(null);

  useEffect(() => {
    if (
      initialUpdateReport &&
      (!updateReport ||
        (initialUpdateReport.has_update && initialUpdateReport.latest_version !== updateReport.latest_version))
    ) {
      setUpdateReport(initialUpdateReport);
    }
    if (focusUpdateSection) {
      requestAnimationFrame(() => {
        document.getElementById("settings-update-section")?.scrollIntoView({ behavior: "smooth", block: "nearest" });
      });
    }
  }, [initialUpdateReport, focusUpdateSection, updateReport]);

  useEffect(() => {
    let alive = true;
    let saved = "ask";
    try {
      saved = globalThis.localStorage?.getItem("moss_close_action") || "ask";
    } catch {
      // 存储不可用时退回默认“每次询问”
    }
    setCloseAction(saved);
    setHideTopPills(typeof hideTopPillsProp === "boolean" ? hideTopPillsProp : readHideTopPills());

    // 查询系统实际运行端口、首选端口与更新设置
    getJson("/api/system/info").then((res) => {
      if (!alive) return;
      if (res.ok && res.data?.success) {
        const info = res.data.result || {};
        const nextPort = Number(info.preferred_port || 9666);
        setSystemInfo(info);
        setSavedPort(nextPort);
        setPortInput(String(nextPort));
        setAutoCheckUpdate(Boolean(info.auto_check_update ?? true));
        setCheckPrerelease(Boolean(info.check_prerelease));
      }
    });
    return () => { alive = false; };
  }, [hideTopPillsProp]);

  useEffect(() => {
    if (!updateReport?.has_update || !appUpdateAvailable()) return;
    let alive = true;
    appUpdateStatus()
      .then((info) => {
        if (alive) {
          setInstallInfo(info);
          setInstallProgress(appUpdateScopeProgress(info, updateReport.latest_version));
        }
      })
      .catch((e) => { if (alive) setInstallInfo({ supported: false, unsupported_reason: e.message }); });
    return () => { alive = false; };
  }, [updateReport]);

  // 安装进行中时每 0.5 秒刷新进度；单飞保护 + 卸载停止
  const installBusy = appUpdateBusy(installProgress);
  useEffect(() => {
    if (!installBusy) return undefined;
    let alive = true;
    let inFlight = false;
    const timer = setInterval(() => {
      if (inFlight) return;
      inFlight = true;
      appUpdateStatus()
        .then((next) => { if (alive) setInstallProgress(next); })
        .catch(() => {})
        .finally(() => { inFlight = false; });
    }, 500);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [installBusy]);

  const canEditOperatorSettings =
    !isReadOnlyReferenceClient() && systemInfo?.can_edit_operator_settings !== false;
  const canManageAiModels = hasDesktopSession() && canEditOperatorSettings;
  const { snapshot: aiSnapshot, loading: aiRegistryLoading } = useAiRegistry({
    enabled: canManageAiModels,
    autoLoad: canManageAiModels,
  });

  const showJevSettings = preferencesShowJev({ hasVoiceCenter: Boolean(onOpenVoice) });
  const activeUpdateProgress = appUpdateScopeProgress(installProgress, updateReport?.latest_version);
  const modalBusy =
    savingPort ||
    savingMcpEndpoint ||
    jevBusy ||
    checkingUpdate ||
    appUpdateBusy(activeUpdateProgress);
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const backdropPressRef = useRef(false);

  const portDirty = isPortDraftDirty(portInput, savedPort);
  const hasUnsavedDraft =
    portDirty || Boolean(mcpEndpointInput.trim()) || phonePinDirty || jevDirty;

  const handleRequestClose = async () => {
    if (modalBusy) return;
    if (hasUnsavedDraft) {
      const ok = await showConfirm("有尚未点击保存的端口、配对码、网关地址或模型选择草稿，关闭后将丢弃，确定关闭吗？", {
        title: "丢弃未保存的设置？",
        tone: "warning",
        confirmText: "丢弃并关闭",
      });
      if (!ok) return;
    }
    onClose?.();
  };
  const requestCloseRef = useRef(handleRequestClose);
  requestCloseRef.current = handleRequestClose;
  const onRequestClose = () => {
    void handleRequestClose();
  };

  useModalFocusTrap({ backdropRef, dialogRef });

  useEffect(() => {
    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        if (!isTopmostModalBackdrop(backdropRef.current)) return;
        if (document.querySelector('[data-testid="key-manager-drawer-root"]')) return;
        e.preventDefault();
        if (modalBusy) return;
        void requestCloseRef.current?.();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [modalBusy]);

  const handleActionChange = (action) => {
    setCloseAction(action);
    try {
      globalThis.localStorage?.setItem("moss_close_action", action);
    } catch {
      // 存储不可用时仅当次会话生效
    }
  };

  const handleHideTopPillsChange = (checked) => {
    const next = Boolean(checked);
    setHideTopPills(next);
    writeHideTopPills(next);
    if (onHideTopPillsChange) {
      onHideTopPillsChange(next);
    }
  };

  const handleToggleUpdatePref = async (key, checked) => {
    const next = Boolean(checked);
    if (key === "auto_check_update") setAutoCheckUpdate(next);
    if (key === "check_prerelease") setCheckPrerelease(next);
    try {
      const res = await postJson("/api/settings", { [key]: next });
      if (!(res.ok && res.data?.success)) {
        if (key === "auto_check_update") setAutoCheckUpdate(!next);
        if (key === "check_prerelease") setCheckPrerelease(!next);
        await showAlert(res.data?.result || "保存失败", { title: "更新设置保存失败", tone: "error" });
      }
    } catch (e) {
      if (key === "auto_check_update") setAutoCheckUpdate(!next);
      if (key === "check_prerelease") setCheckPrerelease(!next);
      await showAlert(`保存网络异常: ${e.message}`, { title: "更新设置保存失败", tone: "error" });
    }
  };

  const handleInstallUpdate = async () => {
    if (!updateReport?.has_update || appUpdateBusy(activeUpdateProgress)) return;
    const version = updateReport.latest_version;
    const isAndroid = installInfo?.platform === "android";
    if (!(isAndroid && activeUpdateProgress?.phase === "installer_launched")) {
      const ok = await showConfirm(
        isAndroid
          ? `下载 MOSS v${version} 安装包并校验签名，完成后打开系统安装界面由您确认升级。\n\n设备正在加工或等待确认停机时不能更新。`
          : `下载 MOSS v${version}，校验签名后安装并自动重启。\n\n` +
            "重启前会像“完全退出”一样先停止激光任务通道和语音服务；设备正在加工或等待确认停机时不能更新。",
        {
          title: isAndroid ? "下载并安装更新？" : "下载并重启更新？",
          confirmText: isAndroid ? "下载并安装" : "下载并更新",
        },
      );
      if (!ok) return;
    }
    try {
      setInstallProgress(await appUpdateInstall(`v${version}`));
    } catch (e) {
      setInstallProgress({ phase: "error", version, error: e.message });
    }
  };

  const handleCheckUpdateNow = async () => {
    if (checkingUpdate) return;
    setCheckingUpdate(true);
    setUpdateError("");
    try {
      const res = await postJson("/api/system/check-update", { include_prerelease: checkPrerelease });
      if (res.ok && res.data?.success && res.data?.result) {
        setUpdateReport(res.data.result);
        onUpdateReport?.(res.data.result);
      } else {
        setUpdateError(res.data?.result || "检查更新失败，请稍后重试");
      }
    } catch (e) {
      setUpdateError(`检查更新网络异常: ${e.message}`);
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleSaveMcpEndpoint = async () => {
    const endpoint = mcpEndpointInput.trim();
    if (endpoint && !/^wss?:\/\//i.test(endpoint)) {
      showAlert("请输入 ws:// 或 wss:// 开头的小智 MCP 地址；留空可关闭桥接", {
        title: "MCP 端点无效",
        tone: "warning",
      });
      return;
    }
    if (endpoint.includes("<")) {
      showAlert("请替换地址中的模板占位符后再保存", { title: "MCP 端点无效", tone: "warning" });
      return;
    }
    setSavingMcpEndpoint(true);
    setMcpSaveStatus("");
    try {
      const res = await postJson("/api/settings", { mcp_endpoint: endpoint });
      setSavingMcpEndpoint(false);
      if (res.ok && res.data?.success) {
        setMcpSaveStatus(endpoint ? "已保存，重启后连接" : "已关闭桥接");
        setMcpEndpointInput("");
        setTimeout(() => setMcpSaveStatus(""), 5000);
      } else {
        showAlert(res.data?.result || "保存失败", { title: "MCP 端点保存失败", tone: "error" });
      }
    } catch (e) {
      setSavingMcpEndpoint(false);
      showAlert(`保存端点网络异常: ${e.message}`, { title: "MCP 端点保存失败", tone: "error" });
    }
  };

  const handleSavePort = async () => {
    const trimmed = portInput.trim();
    const p = /^\d+$/.test(trimmed) ? Number(trimmed) : NaN;
    if (!Number.isInteger(p) || p < 1024 || p > 65535) {
      showAlert("请输入合法的端口号 (1024 ~ 65535)", { title: "端口无效", tone: "warning" });
      return;
    }
    setSavingPort(true);
    setSaveStatus("");
    try {
      const res = await postJson("/api/settings", { web_port: p });
      setSavingPort(false);
      if (res.ok && res.data?.success) {
        setSystemInfo((prev) => (prev ? { ...prev, preferred_port: p } : prev));
        setSavedPort(p);
        setPortInput(String(p));
        setSaveStatus("✓ 端口已保存，下次启动时生效");
        setTimeout(() => setSaveStatus(""), 4000);
      } else {
        showAlert(res.data?.result || "保存失败", { title: "端口保存失败", tone: "error" });
      }
    } catch (e) {
      setSavingPort(false);
      showAlert(`保存端口网络异常: ${e.message}`, { title: "端口保存失败", tone: "error" });
    }
  };

  const showDesktopTraySettings = shouldShowExportSettings() && !isRemoteMode();
  const aiProviders = Array.isArray(aiSnapshot?.providers) ? aiSnapshot.providers : [];
  const aiProviderCount = aiProviders.length;
  const aiKeyedCount = aiProviders.filter((p) => p.has_key).length;
  const aiDisabledCount = aiProviders.filter((p) => !p.enabled).length;
  const aiUsedProviderIds = new Set();
  let aiBoundSlotCount = 0;
  for (const binding of Object.values(aiSnapshot?.slots || {})) {
    if (binding?.mode === "registry_ref" && binding.provider_id) {
      aiBoundSlotCount += 1;
      aiUsedProviderIds.add(binding.provider_id);
      if (binding.fallback?.provider_id) aiUsedProviderIds.add(binding.fallback.provider_id);
    }
  }
  const aiIdleKeyedCount = aiProviders.filter((p) => p.has_key && !aiUsedProviderIds.has(p.id)).length;
  const aiModelsSummary = !canManageAiModels
    ? "仅支持在电脑端主窗口修改模型与密钥"
    : aiRegistryLoading && !aiSnapshot
      ? "正在读取已接入服务商…"
      : aiProviderCount === 0
        ? "尚未接入服务商 · 添加密钥后全站共用"
        : [
            `已接入 ${aiProviderCount} 家服务商`,
            `${aiKeyedCount} 家已存密钥`,
            `${aiBoundSlotCount} 项功能在用`,
            aiDisabledCount > 0 ? `${aiDisabledCount} 家已停用` : "",
          ].filter(Boolean).join(" · ");
  const aiModelsHint = !canManageAiModels
    ? ""
    : aiIdleKeyedCount > 0
      ? `有 ${aiIdleKeyedCount} 家已存密钥暂未绑定功能，可在抽屉里管理或清理旧版本残留密钥`
      : aiSnapshot?.lifecycle === "registry_active"
        ? "统一管理密钥、模型能力，并可按需清理旧版本残留密钥"
        : "语音中心、创作画板与加工反馈共用这里的服务商与密钥";

  const portSummary = systemInfo
    ? systemInfo.is_fallback
      ? `${systemInfo.actual_port}（首选 ${systemInfo.preferred_port} 占用）`
      : `端口 ${systemInfo.actual_port}`
    : `端口 ${portInput || 9666}`;
  const mcpSummary = systemInfo?.mcp?.configured
    ? systemInfo.mcp.connected
      ? "已连接"
      : "已配置 · 未连接"
    : "未配置";
  const updateSummary = updateReport?.has_update
    ? `可更新 v${updateReport.latest_version}`
    : `v${systemInfo?.version || FALLBACK_APP_VERSION} · ${autoCheckUpdate ? "自动检查" : "手动检查"}`;
  const closeSummary =
    closeAction === "exit"
      ? "直接退出程序"
      : closeAction === "tray"
        ? trayActionCopy().title
        : "每次询问";
  const topPillsSummary = hideTopPills ? "已隐藏状态胶囊" : "显示状态胶囊";
  const desktopNotifySummary = desktopNotify ? "已开启" : "已关闭";

  const content = (
    <div
      ref={backdropRef}
      className="mat-modal-backdrop settings-box"
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        if (e.target !== e.currentTarget) backdropPressRef.current = false;
      }}
      onClick={(e) => {
        if (backdropPressRef.current && e.target === e.currentTarget && !modalBusy) {
          void handleRequestClose();
        }
        backdropPressRef.current = false;
      }}
    >
      <div
        ref={dialogRef}
        className="mat-modal settings-modal settings-box-2"
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-modal-title"
      >
        <div className="mat-modal-head">
          <h3 id="settings-modal-title" className="settings-heading">
            <Settings size={18} className="settings-icon" />
            <span>系统偏好设置</span>
          </h3>
          <button type="button" className="mat-modal-close" onClick={onRequestClose} title="关闭" aria-label="关闭" disabled={modalBusy}>
            <X size={16} />
          </button>
        </div>

        <div className="mat-modal-body">
          {/* 手机连接（电脑端：允许连接 / 配对码；手机端：连接电脑） */}
          <PhoneLinkSection canEdit={canEditOperatorSettings} onDraftChange={setPhonePinDirty} />

          {/* 模型与密钥总管入口（滑出抽屉，不撑爆偏好设置弹窗） */}
          <div className="settings-box-3" id="settings-ai-models-section">
            <div className="settings-row" style={{ justifyContent: "space-between", alignItems: "center", marginBottom: aiModelsHint ? "6px" : 0 }}>
              <div style={{ display: "flex", alignItems: "center", gap: "10px", minWidth: 0, flex: 1 }}>
                <KeyRound size={16} className="settings-icon" aria-hidden="true" style={{ flex: "none" }} />
                <div style={{ minWidth: 0, flex: 1 }}>
                  <div className="settings-box-9">模型与密钥</div>
                  <div className="settings-box-10" id="settings-ai-models-summary">{aiModelsSummary}</div>
                </div>
              </div>
              <button
                type="button"
                id="settings-open-key-manager-btn"
                className="btn btn-ghost settings-btn"
                style={{ display: "inline-flex", alignItems: "center", gap: "4px", flex: "none" }}
                onClick={() => openKeyManagerDrawer()}
              >
                <span>{canManageAiModels ? "管理" : "查看"}</span>
                <ChevronRight size={14} aria-hidden="true" />
              </button>
            </div>
            {aiModelsHint ? (
              <div className="settings-box-4" id="settings-ai-models-hint" style={{ marginBottom: 0 }}>
                {aiModelsHint}
              </div>
            ) : null}
          </div>

          {/* 连接电脑或只读浏览器身份下系统级设置不可修改（后端同样 403 拒绝），直接隐藏 */}
          {canEditOperatorSettings && (<>
          {/* 网络与服务端口设置 */}
          <div className="ob-fold settings-box-3">
            <FoldHeader variant="section" id="settings-port" icon={Network} title="服务端口" summary={portSummary} defaultOpen={false} />

            <div className="settings-box-4">
              本机服务与手机连接使用的端口（默认 9666，修改后重启生效）：
            </div>

            <div className="settings-row">
              <input
                type="number"
                min={1024}
                max={65535}
                value={portInput}
                onChange={(e) => setPortInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.isComposing || e.keyCode === 229) return;
                  if (e.key === "Enter" && !savingPort && portDirty) {
                    e.preventDefault();
                    void handleSavePort();
                  }
                }}
                className="text-input settings-field"
                placeholder="9666"
              />
              <button
                type="button"
                className="btn btn-hud-primary settings-btn"
                onClick={handleSavePort}
                disabled={savingPort || !portDirty}
              >
                <span>{savingPort ? "保存中..." : "保存端口设置"}</span>
              </button>
              {saveStatus && (
                <span className="settings-text">
                  {saveStatus}
                </span>
              )}
            </div>

            {/* 动态端口与降级状态指示 */}
            {systemInfo && (
              <div className={`settings-port-banner${systemInfo.is_fallback ? " is-fallback" : ""}`}>
                {systemInfo.is_fallback ? <AlertCircle size={13} /> : <CheckCircle2 size={13} />}
                <span>
                  {systemInfo.is_fallback
                    ? `首选端口 ${systemInfo.preferred_port} 被占用，当前已改用端口 ${systemInfo.actual_port}`
                    : `当前运行端口：${systemInfo.actual_port}`}
                </span>
              </div>
            )}
          </div>

          {/* 小智 MCP 桥接设置：桌面端已统一收归「语音中心」管理，偏好设置中不再重复展示；
              仅在无语音中心的独立 moss-host 等环境保留兼容配置 */}
          {!onOpenVoice && (
            <div className="ob-fold settings-box-3">
              <FoldHeader variant="section" id="settings-mcp" icon={Link2} title="小智 MCP 网关端点" summary={mcpSummary} defaultOpen={false} />
              <div className="settings-box-4">
                输入小智控制台生成的完整 WebSocket 地址；保存后重启 MOSS 生效。留空并保存可关闭桥接。
              </div>
              <div className="settings-row-3">
                <input
                  type="text"
                  value={mcpEndpointInput}
                  onChange={(e) => setMcpEndpointInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.isComposing || e.keyCode === 229) return;
                    if (e.key === "Enter" && !savingMcpEndpoint) {
                      e.preventDefault();
                      void handleSaveMcpEndpoint();
                    }
                  }}
                  className="text-input settings-field-2"
                  placeholder="wss://example.com/mcp/?token=..."
                  spellCheck="false"
                  autoComplete="off"
                />
                <button
                  type="button"
                  className="btn btn-hud-primary settings-btn-2"
                  onClick={handleSaveMcpEndpoint}
                  disabled={savingMcpEndpoint}
                >
                  {savingMcpEndpoint ? "保存中..." : "保存端点"}
                </button>
              </div>
              {mcpSaveStatus && (
                <div className="settings-box-6">
                  {mcpSaveStatus}
                </div>
              )}
              {systemInfo?.mcp && (
                <div className="settings-box-7">
                  当前状态：{systemInfo.mcp.configured ? (systemInfo.mcp.connected ? "已连接" : "已配置，未连接") : "未配置"}
                  {systemInfo.mcp.endpoint ? `；${systemInfo.mcp.endpoint}` : ""}
                </div>
              )}
            </div>
          )}

          {/* Jev 判断服务（加工反馈判断）：桌面端统一在「语音中心」配置（内置链路“模型 → Jev”，官方链路“服务”标签），
              这里只给没有语音中心的网页 / 手机环境保留入口（2026-11-26） */}
          {showJevSettings && <JevSettingsSection frame="settings" onBusyChange={setJevBusy} onDraftChange={setJevDirty} />}
          </>)}

          {/* 导出目录（仅桌面版） */}
          <ExportSettingsSection />

          {/* 完整过程记录（n105，默认关；只在有操作者设置权限的本机显示） */}
          <ProcessTraceSection canEdit={canEditOperatorSettings} hasVoice={Boolean(onOpenVoice)} />

          {/* 软件更新（Magpie 风格：当前版本 + 启动时自动检查更新 + 包含预览版 + 立即检查更新） */}
          {canEditOperatorSettings && (
            <div className="ob-fold settings-box-3" id="settings-update-section">
              <FoldHeader variant="section" id="settings-update" icon={RefreshCw} title="软件更新" summary={updateSummary} defaultOpen={false} />
              <div className="settings-box-4">
                当前版本：<strong className="mono">MOSS v{systemInfo?.version || FALLBACK_APP_VERSION}</strong>
              </div>
              <label className="settings-label">
                <input
                  type="checkbox"
                  id="settings-auto-check-update"
                  checked={autoCheckUpdate}
                  onChange={(e) => void handleToggleUpdatePref("auto_check_update", e.target.checked)}
                />
                <span>启动时自动检查更新</span>
              </label>
              <label className="settings-label" style={{ marginTop: "6px" }}>
                <input
                  type="checkbox"
                  id="settings-check-prerelease"
                  checked={checkPrerelease}
                  onChange={(e) => void handleToggleUpdatePref("check_prerelease", e.target.checked)}
                />
                <span>检查更新时包含预览版</span>
              </label>
              <div className="settings-row" style={{ marginTop: "10px", flexWrap: "wrap", gap: "10px" }}>
                <button
                  type="button"
                  className="btn btn-hud-primary settings-btn"
                  onClick={() => void handleCheckUpdateNow()}
                  disabled={checkingUpdate}
                  id="settings-check-update-btn"
                >
                  <RefreshCw size={13} />
                  <span>{checkingUpdate ? "正在检查更新…" : "立即检查更新"}</span>
                </button>
                {updateReport && !updateError && (
                  <span
                    className="settings-text"
                    style={{ color: updateReport.has_update ? "var(--gold)" : "var(--green)" }}
                  >
                    {updateReport.has_update
                      ? `发现新版本 v${updateReport.latest_version}${updateReport.prerelease ? " (预览版)" : ""}`
                      : `✓ 已是最新版本 (v${updateReport.current_version || systemInfo?.version || FALLBACK_APP_VERSION})`}
                  </span>
                )}
                {updateError && (
                  <span className="settings-text" style={{ color: "var(--danger)" }}>
                    {updateError}
                  </span>
                )}
              </div>
              {updateReport?.has_update && (
                <div className="settings-update-card">
                  <div>
                    最新版本：<strong className="mono">v{updateReport.latest_version}</strong>
                    {updateReport.published_at ? ` · 发布于 ${updateReport.published_at.slice(0, 10)}` : ""}
                  </div>
                  {updateReport.notes && (
                    <div className="settings-update-notes">
                      {updateReport.notes}
                    </div>
                  )}
                  {installInfo?.supported && (() => {
                    const busy = appUpdateBusy(activeUpdateProgress);
                    const view = appUpdateProgressView(activeUpdateProgress);
                    return (
                      <div className="app-update-install" id="settings-app-update">
                        <button
                          type="button"
                          className="btn btn-hud-primary settings-btn"
                          id="settings-install-update-btn"
                          disabled={busy}
                          onClick={() => void handleInstallUpdate()}
                        >
                          <RefreshCw size={13} className={busy ? "spin" : undefined} />
                          <span>{appUpdateActionLabel(installInfo, activeUpdateProgress)}</span>
                        </button>
                        {view.text && (
                          <div className="app-update-progress" role="status" data-phase={activeUpdateProgress?.phase}>
                            {busy && (
                              <div className="app-update-bar" data-indeterminate={view.percent === null ? "true" : "false"}>
                                <span style={{ width: view.percent === null ? undefined : `${view.percent}%` }} />
                              </div>
                            )}
                            <span>{view.text}</span>
                          </div>
                        )}
                      </div>
                    );
                  })()}
                  {installInfo && !installInfo.supported && installInfo.unsupported_reason && (
                    <div style={{ marginTop: "6px", color: "var(--ink-dim)" }}>{installInfo.unsupported_reason}</div>
                  )}
                  {updateReport.release_url && (
                    <div style={{ marginTop: "6px" }}>
                      <a href={updateReport.release_url} target="_blank" rel="noreferrer">
                        {installInfo?.supported ? "查看更新说明 / 手动下载 →" : "前往 GitHub Releases 下载更新 →"}
                      </a>
                    </div>
                  )}
                </div>
              )}
            </div>
          )}

          {/* 桌面客户端关闭行为（仅桌面端有托盘 / 菜单栏图标与主窗口关闭拦截） */}
          {showDesktopTraySettings && (
            <>
              <div className="ob-fold settings-spacer">
                <FoldHeader variant="section" id="settings-close" icon={Monitor} title="窗口关闭行为" summary={closeSummary} defaultOpen={false} />

                <div className="settings-box-4">
                  关闭主窗口时的默认行为：
                </div>

                <div className="settings-row-6">
                  <label className={`close-confirm-option${closeAction === "ask" ? " is-active" : ""}`}>
                    <input
                      type="radio"
                      name="settingCloseAction"
                      value="ask"
                      checked={closeAction === "ask"}
                      onChange={() => handleActionChange("ask")}
                      className="settings-field-3"
                    />
                    <div>
                      <div className="settings-box-9">
                        每次询问（推荐）
                      </div>
                      <div className="settings-box-10">
                        关闭时弹窗询问隐藏还是完全退出
                      </div>
                    </div>
                  </label>

                  <label className={`close-confirm-option${closeAction === "tray" ? " is-active" : ""}`}>
                    <input
                      type="radio"
                      name="settingCloseAction"
                      value="tray"
                      checked={closeAction === "tray"}
                      onChange={() => handleActionChange("tray")}
                      className="settings-field-3"
                    />
                    <div>
                      <div className="settings-box-9">
                        {trayActionCopy().title}
                      </div>
                      <div className="settings-box-10">
                        {trayActionCopy().settingsDetail}
                      </div>
                    </div>
                  </label>

                  <label className={`close-confirm-option is-danger${closeAction === "exit" ? " is-active" : ""}`}>
                    <input
                      type="radio"
                      name="settingCloseAction"
                      value="exit"
                      checked={closeAction === "exit"}
                      onChange={() => handleActionChange("exit")}
                      className="settings-field-3"
                    />
                    <div>
                      <div className="settings-box-9">
                        完全退出程序
                      </div>
                      <div className="settings-box-10">
                        停止激光任务与语音服务并直接退出程序
                      </div>
                    </div>
                  </label>
                </div>
              </div>

              <div className="settings-row-7 settings-spacer" id="settings-close-safety-note">
                <ShieldAlert size={16} className="settings-icon-2" />
                <div className="settings-box-11">
                  <strong>安全提示</strong>：完全退出会停止正在下发的任务，并向加工中的设备发送软件停止请求。软件停止不代表激光已熄灭或断电，请以设备实际状态为准，紧急情况立即使用硬件急停。
                </div>
              </div>
            </>
          )}

            {/* 顶栏右上角状态显示 */}
            {!isRemoteMode() && (
              <div className="ob-fold settings-spacer" id="settings-top-pills-section">
                <FoldHeader variant="section" id="settings-top-pills" icon={EyeOff} title="顶栏右上角状态显示" summary={topPillsSummary} defaultOpen={false} />
                <label className="settings-label">
                  <input
                    type="checkbox"
                    id="settings-hide-top-pills"
                    checked={hideTopPills}
                    onChange={(e) => handleHideTopPillsChange(e.target.checked)}
                  />
                  <span>{hasDesktopSession() ? "隐藏右上角状态胶囊（雕刻机 / 内置服务 / 小智 / 审批）" : "隐藏右上角状态胶囊（雕刻机 / 小智）"}</span>
                </label>
                <div className="settings-box-4" style={{ marginTop: "6px", marginBottom: 0 }}>
                  {hasDesktopSession() ? "不影响常驻急停按钮与新审批弹窗。" : "不影响常驻急停按钮。"}
                </div>
              </div>
            )}

            {/* 桌面通知：窗口不在前台时的系统通知开关，默认开启 */}
            {!isRemoteMode() && (
              <div className="ob-fold settings-spacer" id="settings-desktop-notify-section">
                <FoldHeader variant="section" id="settings-desktop-notify-fold" icon={Bell} title="桌面通知" summary={desktopNotifySummary} defaultOpen={false} />
                <label className="settings-label">
                  <input
                    type="checkbox"
                    id="settings-desktop-notify"
                    checked={desktopNotify}
                    onChange={(e) => {
                      const next = e.target.checked;
                      setDesktopNotify(next);
                      writeDesktopNotify(next);
                    }}
                  />
                  <span>MOSS 窗口不在前台时，用系统通知提醒我</span>
                </label>
                <div className="settings-box-4" style={{ marginTop: "6px", marginBottom: 0 }}>
                  只在有请求等待批准、雕刻异常停止或完成、语音服务停止等情况下通知，内容只有类别和数量。通知只用来提醒你回来看，不会替你批准或启停任何东西。
                </div>
              </div>
            )}
          </div>

        <div className="mat-modal-foot">
          <button type="button" className="btn btn-ghost settings-btn-6" onClick={onRequestClose} disabled={modalBusy}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}

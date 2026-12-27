import React, { useEffect, useRef, useState } from "react";
import {
  Bell,
  Folder,
  KeyRound,
  Monitor,
  RefreshCw,
  ShieldCheck,
  Smartphone,
  Sparkles,
  Sun,
  Wrench,
} from "lucide-react";
import { openKeyManagerDrawer, useAiRegistry } from "../../shared/ai/aiRegistryStore.js";
import { readDesktopNotify, writeDesktopNotify } from "../../shared/alerts/alertsState.js";
import { getJson, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import {
  appUpdateActionLabel,
  appUpdateAvailable,
  appUpdateBusy,
  appUpdateInstall,
  appUpdateProgressView,
  appUpdateScopeProgress,
  appUpdateStatus,
} from "../../shared/lib/appUpdate.js";
import { hasDesktopSession, isReadOnlyReferenceClient, isRemoteMode } from "../../shared/api/authSession.js";
import { ExportSettingsSection } from "../../components/ExportSettingsSection.jsx";
import { JevSettingsSection } from "../../components/JevSettingsSection.jsx";
import { PhoneLinkSection } from "../../components/PhoneLinkSection.jsx";
import { ProcessTraceSection } from "../../components/ProcessTraceSection.jsx";
import { shouldShowExportSettings } from "../../shared/lib/exportSettings.js";
import { usePhoneLayout } from "../../shared/lib/phoneLayout.js";
import { trayActionCopy } from "../../shared/lib/platform.js";
import { useHasAuthToken } from "./useHasAuthToken.js";
import { preferencesShowJev } from "../../shared/voice/voiceState.js";
import { useVoiceLeaveGuard } from "../voice/voiceLeave.js";
import {
  Button,
  CardBlock,
  Field,
  Group,
  LinkButton,
  Picker,
  ProgressBar,
  Row,
  Segmented,
  Switch,
  Tile,
  Warn,
  useTheme,
} from "../../ui/index.js";
import { version as packageVersion } from "../../../package.json";

const FALLBACK_APP_VERSION =
  typeof __MOSS_FRONTEND_VERSION__ === "string" && __MOSS_FRONTEND_VERSION__
    ? __MOSS_FRONTEND_VERSION__
    : packageVersion;

const THEME_OPTIONS = Object.freeze([
  { value: "auto", label: "自动" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
]);

function readCloseAction() {
  try {
    return globalThis.localStorage?.getItem("moss_close_action") || "ask";
  } catch {
    return "ask";
  }
}

function writeCloseAction(value) {
  try {
    globalThis.localStorage?.setItem("moss_close_action", value);
  } catch {
    // 存储不可用时仅本次有效
  }
}

function closeActionLabel(action) {
  if (action === "exit") return "完全退出";
  if (action === "tray") return trayActionCopy().title;
  return "每次问我";
}

function SubPageShell({ title, parentLabel = "设置", subtitle = "", onBack, phone, children }) {
  return (
    <div className="m-page" data-page="settings-sub">
      <div className="m-page-in">
        {!phone ? (
          <div className="m-page-back">
            <LinkButton back onClick={onBack}>
              {parentLabel}
            </LinkButton>
          </div>
        ) : null}
        <h1 className="m-page-h1">{title}</h1>
        {subtitle ? <p className="m-page-sub">{subtitle}</p> : null}
        {children}
      </div>
    </div>
  );
}

function SettingsUpdateSection({
  systemInfo,
  startupUpdate,
  onUpdateReport,
  onBack,
  phone,
}) {
  const [autoCheck, setAutoCheck] = useState(() => Boolean(systemInfo?.auto_check_update ?? true));
  const [prerelease, setPrerelease] = useState(() => Boolean(systemInfo?.check_prerelease));
  const [checking, setChecking] = useState(false);
  const [report, setReport] = useState(() => startupUpdate);
  const [errorText, setErrorText] = useState("");
  const [installInfo, setInstallInfo] = useState(null);
  const [installProgress, setInstallProgress] = useState(null);

  useEffect(() => {
    if (systemInfo) {
      setAutoCheck(Boolean(systemInfo.auto_check_update ?? true));
      setPrerelease(Boolean(systemInfo.check_prerelease));
    }
  }, [systemInfo]);

  useEffect(() => {
    if (startupUpdate && (!report || startupUpdate.latest_version !== report.latest_version)) {
      setReport(startupUpdate);
    }
  }, [startupUpdate, report]);

  useEffect(() => {
    if (!report?.has_update || !appUpdateAvailable()) return undefined;
    let alive = true;
    appUpdateStatus()
      .then((info) => {
        if (!alive) return;
        setInstallInfo(info);
        setInstallProgress(appUpdateScopeProgress(info, report.latest_version));
      })
      .catch((err) => {
        if (alive) setInstallInfo({ supported: false, unsupported_reason: err.message });
      });
    return () => {
      alive = false;
    };
  }, [report]);

  const activeProgress = appUpdateScopeProgress(installProgress, report?.latest_version);
  const installBusy = appUpdateBusy(activeProgress);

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

  const togglePref = async (key, next) => {
    if (key === "auto_check_update") setAutoCheck(next);
    if (key === "check_prerelease") setPrerelease(next);
    const res = await postJson("/api/settings", { [key]: next });
    if (!(res?.ok && res?.data?.success)) {
      if (key === "auto_check_update") setAutoCheck(!next);
      if (key === "check_prerelease") setPrerelease(!next);
      await showAlert(res?.data?.result || "保存失败", { title: "更新设置保存失败", tone: "error" });
    }
  };

  const checkNow = async () => {
    if (checking) return;
    setChecking(true);
    setErrorText("");
    try {
      const res = await postJson("/api/system/check-update", { include_prerelease: prerelease });
      if (res?.ok && res?.data?.success && res?.data?.result) {
        setReport(res.data.result);
        onUpdateReport?.(res.data.result);
      } else {
        setErrorText(res?.data?.result || "检查更新失败，请稍后重试");
      }
    } finally {
      setChecking(false);
    }
  };

  const installNow = async () => {
    if (!report?.has_update || installBusy) return;
    const ver = report.latest_version;
    const isAndroid = installInfo?.platform === "android";
    if (!(isAndroid && activeProgress?.phase === "installer_launched")) {
      const ok = await showConfirm(
        isAndroid
          ? `下载 MOSS v${ver} 安装包并校验签名，完成后打开系统安装界面由你确认升级。\n\n设备正在加工或等待确认停机时不能更新。`
          : `下载 MOSS v${ver}，校验签名后安装并自动重启。\n\n重启前会先停止激光任务通道和语音服务；设备正在加工或等待确认停机时不能更新。`,
        {
          title: isAndroid ? "下载并安装更新？" : "下载并重启更新？",
          confirmText: isAndroid ? "下载并安装" : "下载并更新",
        },
      );
      if (!ok) return;
    }
    try {
      setInstallProgress(await appUpdateInstall(`v${ver}`));
    } catch (err) {
      setInstallProgress({ phase: "error", version: ver, error: err.message });
    }
  };

  const currentVersion = systemInfo?.version || FALLBACK_APP_VERSION;
  const progressView = appUpdateProgressView(activeProgress);

  return (
    <SubPageShell title="软件更新" onBack={onBack} phone={phone}>
      <Group>
        <Row
          title={`现在是 v${currentVersion}`}
          subtitle={
            report
              ? report.has_update
                ? `发现新版本 v${report.latest_version}${report.prerelease ? "（预览版）" : ""}`
                : "已经是最新的"
              : "点击右侧立即检查"
          }
          trailing={
            <Button
              size="sm"
              variant="pri"
              id="settings-check-update-btn"
              busy={checking}
              onClick={() => void checkNow()}
            >
              检查
            </Button>
          }
        />
        <Row
          title="打开时自动检查"
          trailing={
            <Switch
              id="settings-auto-check-update"
              label="打开时自动检查更新"
              checked={autoCheck}
              onChange={(v) => void togglePref("auto_check_update", v)}
            />
          }
        />
        <Row
          title="也要试用版"
          subtitle="更早用上新功能，可能不太稳"
          trailing={
            <Switch
              id="settings-check-prerelease"
              label="检查更新时包含预览版"
              checked={prerelease}
              onChange={(v) => void togglePref("check_prerelease", v)}
            />
          }
        />
      </Group>

      {errorText ? (
        <div className="m-sub-actions">
          <Warn tone="error">{errorText}</Warn>
        </div>
      ) : null}

      {report?.has_update ? (
        <Group label={`新版本 v${report.latest_version}`}>
          <CardBlock>
            {report.notes ? <p className="m-muted">{report.notes}</p> : null}
            <div className="m-sub-actions">
              {installInfo?.supported ? (
                <Button
                  variant="pri"
                  id="settings-install-update-btn"
                  busy={installBusy}
                  onClick={() => void installNow()}
                >
                  {appUpdateActionLabel(installInfo, activeProgress)}
                </Button>
              ) : null}
              {report.release_url ? (
                <a href={report.release_url} target="_blank" rel="noreferrer" className="m-link">
                  查看更新说明 / 手动下载
                </a>
              ) : null}
            </div>
            {installInfo && !installInfo.supported && installInfo.unsupported_reason ? (
              <p className="m-muted">{installInfo.unsupported_reason}</p>
            ) : null}
            {progressView.text ? (
              <div className="m-sub-actions app-update-progress" role="status" data-phase={activeProgress?.phase}>
                {installBusy ? (
                  <ProgressBar
                    value={progressView.percent ?? 0}
                    indeterminate={progressView.percent === null}
                  />
                ) : null}
                <span className="m-muted">{progressView.text}</span>
              </div>
            ) : null}
          </CardBlock>
        </Group>
      ) : null}
    </SubPageShell>
  );
}

function SettingsAdvancedExtras({ systemInfo, voiceEnabled, canEdit }) {
  const [portDraft, setPortDraft] = useState(null);
  const [lastSavedPort, setLastSavedPort] = useState(null);
  const [savingPort, setSavingPort] = useState(false);
  const [portNote, setPortNote] = useState("");
  const [mcpInput, setMcpInput] = useState("");
  const [savingMcp, setSavingMcp] = useState(false);
  const [mcpNote, setMcpNote] = useState("");

  // 系统信息可能晚于首次输入或保存返回，只给尚未编辑的端口提供初值。
  const savedPort = lastSavedPort ?? Number(systemInfo?.preferred_port || 9666);
  const portInput = portDraft ?? String(savedPort);
  const portDirty = Number(portInput.trim()) !== savedPort;
  useVoiceLeaveGuard(canEdit && portDirty && "端口还没保存。");
  useVoiceLeaveGuard(canEdit && !voiceEnabled && mcpInput.trim() && "小智网关地址还没保存。");

  if (!canEdit) return null;

  const savePort = async () => {
    const num = /^\d+$/.test(portInput.trim()) ? Number(portInput.trim()) : NaN;
    if (!Number.isInteger(num) || num < 1024 || num > 65535) {
      await showAlert("请输入合法的端口号 (1024 ~ 65535)", { title: "端口无效", tone: "warning" });
      return;
    }
    setSavingPort(true);
    setPortNote("");
    try {
      const res = await postJson("/api/settings", { web_port: num });
      if (res?.ok && res?.data?.success) {
        setLastSavedPort(num);
        setPortNote("端口已保存，下次启动时生效");
      } else {
        await showAlert(res?.data?.result || "保存失败", { title: "端口保存失败", tone: "error" });
      }
    } finally {
      setSavingPort(false);
    }
  };

  const saveMcp = async () => {
    const endpoint = mcpInput.trim();
    if (endpoint && !/^wss?:\/\//i.test(endpoint)) {
      await showAlert("请输入 ws:// 或 wss:// 开头的小智 MCP 地址；留空可关闭桥接", {
        title: "MCP 端点无效",
        tone: "warning",
      });
      return;
    }
    setSavingMcp(true);
    setMcpNote("");
    try {
      const res = await postJson("/api/settings", { mcp_endpoint: endpoint });
      if (res?.ok && res?.data?.success) {
        setMcpInput("");
        setMcpNote(endpoint ? "已保存，重启后连接" : "已关闭桥接");
      } else {
        await showAlert(res?.data?.result || "保存失败", { title: "MCP 端点保存失败", tone: "error" });
      }
    } finally {
      setSavingMcp(false);
    }
  };

  return (
    <>
      <Group
        label="服务与过程记录"
        note={
          systemInfo?.is_fallback
            ? `首选端口 ${systemInfo.preferred_port} 被占用，当前运行在 ${systemInfo.actual_port}`
            : `当前运行端口：${systemInfo?.actual_port || savedPort}`
        }
      >
        <CardBlock>
          <Field
            type="number"
            label="服务端口（重启后生效）"
            value={portInput}
            onChange={setPortDraft}
            placeholder="9666"
          />
          <div className="m-sub-actions">
            <Button size="sm" variant="pri" busy={savingPort} disabled={!portDirty} onClick={() => void savePort()}>
              保存端口
            </Button>
            {portNote ? <span className="m-muted">{portNote}</span> : null}
          </div>
        </CardBlock>

        {!voiceEnabled ? (
          <CardBlock>
            <Field
              label="小智 MCP 网关端点（留空关闭桥接）"
              value={mcpInput}
              onChange={setMcpInput}
              placeholder="wss://example.com/mcp/?token=..."
            />
            <div className="m-sub-actions">
              <Button size="sm" variant="sec" busy={savingMcp} onClick={() => void saveMcp()}>
                保存端点
              </Button>
              {mcpNote ? <span className="m-muted">{mcpNote}</span> : null}
            </div>
          </CardBlock>
        ) : null}
      </Group>

      <div className="m-legacy m-legacy-embed">
        <ProcessTraceSection canEdit={canEdit} hasVoice={voiceEnabled} />
      </div>
    </>
  );
}

/**
 * 新「设置」首页（`/settings`）及其各子页（`/settings/{phone,ai,out,update,advanced}`）：
 * 完整承接旧版偏好设置弹窗与 AI 中心的全部能力，保证每一项都找得到、真能用。
 */
export function SettingsHome({
  section = "",
  voiceEnabled = false,
  canEditOperatorSettings = true,
  startupUpdate = null,
  onUpdateReport = null,
  onNavigate,
  onBack,
  onOpenAuth,
  advancedLegacyNode = null,
}) {
  const phone = usePhoneLayout();
  const { pref, setPref } = useTheme();
  const hasAuthToken = useHasAuthToken();
  const [desktopNotify, setDesktopNotify] = useState(() => readDesktopNotify());
  const [closeAction, setCloseAction] = useState(() => readCloseAction());
  const [closePickerOpen, setClosePickerOpen] = useState(false);
  const closeRowRef = useRef(null);
  const [systemInfo, setSystemInfo] = useState(null);
  const [phonePinDirty, setPhonePinDirty] = useState(false);

  const canEdit = !isReadOnlyReferenceClient() && canEditOperatorSettings !== false;
  useVoiceLeaveGuard(canEdit && section === "phone" && phonePinDirty && "固定配对码还没保存。");
  const canManageAiModels = hasDesktopSession() && canEdit;
  const showDesktopTray = shouldShowExportSettings() && !isRemoteMode();
  const showExport = shouldShowExportSettings();
  const showJev = preferencesShowJev({ hasVoiceCenter: voiceEnabled });

  const { snapshot: aiSnapshot } = useAiRegistry({
    enabled: canManageAiModels,
    autoLoad: canManageAiModels,
  });

  useEffect(() => {
    let alive = true;
    void getJson("/api/system/info").then((res) => {
      if (alive && res?.ok && res?.data?.success) {
        setSystemInfo(res.data.result || null);
      }
    });
    return () => {
      alive = false;
    };
  }, [section]);

  const providers = Array.isArray(aiSnapshot?.providers) ? aiSnapshot.providers : [];
  const keyedProviders = providers.filter((p) => p.has_key).length;
  const aiValue = !canManageAiModels
    ? "仅电脑可改"
    : keyedProviders > 0
      ? `${keyedProviders} 家`
      : "未添加";
  const currentVersion = systemInfo?.version || FALLBACK_APP_VERSION;
  const updateValue = startupUpdate?.has_update ? `可更新 v${startupUpdate.latest_version}` : "";

  if (section === "phone") {
    return (
      <SubPageShell
        title={isRemoteMode() ? "连接电脑 MOSS" : "用手机控制"}
        subtitle="和电脑连在同一个 Wi-Fi，用配对码安全连接。"
        onBack={onBack}
        phone={phone}
      >
        <div className="m-legacy m-legacy-embed">
          <PhoneLinkSection canEdit={canEdit} onDraftChange={setPhonePinDirty} />
        </div>
        {!voiceEnabled ? (
          <Group>
            <Row
              tile={<Tile tone="blue" icon={hasAuthToken ? <ShieldCheck /> : <KeyRound />} />}
              title={hasAuthToken ? "局域网授权已通" : "输入配对码"}
              subtitle="打开配对窗口填写或更换配对码"
              chevron
              id="nav-auth"
              onClick={onOpenAuth}
            />
          </Group>
        ) : null}
      </SubPageShell>
    );
  }

  if (section === "ai") {
    return (
      <SubPageShell
        title="AI 账号"
        subtitle="密钥只存在这台电脑，填一次画图、对话和反馈都能用。"
        onBack={onBack}
        phone={phone}
      >
        <Group>
          <Row
            tile={<Tile tone="orange" icon={<KeyRound />} />}
            title="管理服务商与密钥"
            subtitle={
              canManageAiModels
                ? `已接入 ${providers.length} 家服务商，${keyedProviders} 家已存密钥`
                : "仅支持在电脑端主窗口修改模型与密钥"
            }
            trailing={
              <Button
                size="sm"
                variant="pri"
                id="settings-open-key-manager-btn"
                onClick={() => openKeyManagerDrawer()}
              >
                {canManageAiModels ? "管理" : "查看"}
              </Button>
            }
          />
        </Group>
        {showJev && canEdit ? (
          <div className="m-legacy m-legacy-embed">
            <JevSettingsSection frame="settings" />
          </div>
        ) : null}
      </SubPageShell>
    );
  }

  if (section === "out") {
    return (
      <SubPageShell
        title="导出到哪里"
        subtitle="画板导图、G 码和材料库导出都会存到这里。"
        onBack={onBack}
        phone={phone}
      >
        <div className="m-legacy m-legacy-embed">
          <ExportSettingsSection />
        </div>
      </SubPageShell>
    );
  }

  if (section === "update") {
    return (
      <SettingsUpdateSection
        systemInfo={systemInfo}
        startupUpdate={startupUpdate}
        onUpdateReport={onUpdateReport}
        onBack={onBack}
        phone={phone}
      />
    );
  }

  if (section === "advanced") {
    return (
      <SubPageShell
        title="高级"
        subtitle="端口、过程记录、空跑测试、通信体检与 AI 联调工具。"
        onBack={onBack}
        phone={phone}
      >
        <SettingsAdvancedExtras
          systemInfo={systemInfo}
          voiceEnabled={voiceEnabled}
          canEdit={canEdit}
        />
        {advancedLegacyNode ? (
          <div className="m-legacy m-legacy-embed">{advancedLegacyNode}</div>
        ) : null}
      </SubPageShell>
    );
  }

  return (
    <div className="m-page" data-page="settings">
      <div className="m-page-in">
        {!phone ? <h1 className="m-page-h1">设置</h1> : null}

        <Group>
          <Row
            tile={<Tile tone="indigo" icon={<Sun />} />}
            title="外观"
            trailing={
              <Segmented
                size="sm"
                label="选择外观主题"
                value={pref}
                onChange={setPref}
                options={THEME_OPTIONS}
                data-testid="settings-theme-segmented"
              />
            }
          />
        </Group>

        <Group>
          <Row
            tile={<Tile tone="blue" icon={<Smartphone />} />}
            title={isRemoteMode() ? "连接电脑 MOSS" : "用手机控制"}
            subtitle={isRemoteMode() ? "已连接电脑端，点此切换或断开" : "局域网配对连上这台电脑"}
            chevron
            data-testid="settings-entry-phone"
            onClick={() => onNavigate?.("/settings/phone")}
          />
          {!voiceEnabled ? (
            <Row
              tile={<Tile tone="blue" icon={hasAuthToken ? <ShieldCheck /> : <KeyRound />} />}
              title={hasAuthToken ? "配对认证（已授权）" : "配对认证"}
              subtitle="输入 6 位配对码授权当前设备"
              chevron
              id="nav-auth"
              onClick={onOpenAuth}
            />
          ) : null}
          <Row
            tile={<Tile tone="orange" icon={<Sparkles />} />}
            title="AI 账号"
            subtitle="画图、对话和反馈用哪家的"
            value={aiValue}
            chevron
            data-testid="settings-entry-ai"
            onClick={() => onNavigate?.("/settings/ai")}
          />
          {!isRemoteMode() ? (
            <Row
              tile={<Tile tone="teal" icon={<Bell />} />}
              title="通知"
              subtitle="刻完、出错、要你同意时提醒"
              trailing={
                <Switch
                  id="settings-desktop-notify"
                  label="MOSS 窗口不在前台时发送系统通知"
                  checked={desktopNotify}
                  onChange={(next) => {
                    setDesktopNotify(next);
                    writeDesktopNotify(next);
                  }}
                />
              }
            />
          ) : null}
        </Group>

        {showExport || showDesktopTray || canEdit ? (
          <Group>
            {showExport ? (
              <Row
                tile={<Tile tone="gray" icon={<Folder />} />}
                title="导出到哪里"
                subtitle="图片、G 码和材料库保存位置"
                chevron
                data-testid="settings-entry-out"
                onClick={() => onNavigate?.("/settings/out")}
              />
            ) : null}
            {showDesktopTray ? (
              <Row
                ref={closeRowRef}
                tile={<Tile tone="gray" icon={<Monitor />} />}
                title="关窗口时"
                value={closeActionLabel(closeAction)}
                chevron
                data-testid="settings-entry-close-action"
                onClick={() => setClosePickerOpen(true)}
              />
            ) : null}
            {canEdit ? (
              <Row
                tile={<Tile tone="green" icon={<RefreshCw />} />}
                title="软件更新"
                subtitle={`现在是 ${currentVersion}`}
                value={updateValue}
                chevron
                data-testid="settings-entry-update"
                onClick={() => onNavigate?.("/settings/update")}
              />
            ) : null}
          </Group>
        ) : null}

        <Group>
          <Row
            tile={<Tile tone="gray" icon={<Wrench />} />}
            title="高级"
            subtitle="端口、过程记录、开发和测试"
            chevron
            data-testid="settings-entry-advanced"
            onClick={() => onNavigate?.("/settings/advanced")}
          />
        </Group>

        <Picker
          open={closePickerOpen}
          anchorRef={closeRowRef}
          title="关窗口时"
          onClose={() => setClosePickerOpen(false)}
          footer={
            <div className="m-block">
              <small className="m-muted">
                完全退出会停止正在下发的任务，并向加工中设备发送软件停止请求；紧急情况请用实体急停。
              </small>
            </div>
          }
        >
          <Row
            title="每次问我"
            subtitle="关闭时询问隐藏还是完全退出"
            selected={closeAction === "ask"}
            onClick={() => {
              setCloseAction("ask");
              writeCloseAction("ask");
              setClosePickerOpen(false);
            }}
          />
          <Row
            title={trayActionCopy().title}
            subtitle={trayActionCopy().settingsDetail}
            selected={closeAction === "tray"}
            onClick={() => {
              setCloseAction("tray");
              writeCloseAction("tray");
              setClosePickerOpen(false);
            }}
          />
          <Row
            title="完全退出"
            subtitle="停止激光任务与语音服务并退出程序"
            danger
            selected={closeAction === "exit"}
            onClick={() => {
              setCloseAction("exit");
              writeCloseAction("exit");
              setClosePickerOpen(false);
            }}
          />
        </Picker>
      </div>
    </div>
  );
}

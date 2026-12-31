import React, { useEffect, useRef, useState } from "react";
import {
  Bell,
  Folder,
  KeyRound,
  Monitor,
  RefreshCw,
  ShieldCheck,
  Smartphone,
  Sun,
  Wrench,
} from "lucide-react";
import { openKeyManagerDrawer, useAiRegistry } from "../../shared/ai/aiRegistryStore.js";
import { readDesktopNotify, writeDesktopNotify } from "../../shared/alerts/alertsState.js";
import { getJson, postJson } from "../../api/client.js";
import { showAlert } from "../../ui/appDialog.js";
import { hasDesktopSession, isReadOnlyReferenceClient, isRemoteMode } from "../../shared/api/authSession.js";
import { ExportSettingsSection } from "./ExportSettingsSection.jsx";
import { JevSettingsSection } from "../../shared/ai/components/JevSettingsSection.jsx";
import { PhoneLinkSection } from "./PhoneLinkSection.jsx";
import { ProcessTraceSection } from "./ProcessTraceSection.jsx";
import { SettingsUpdateSection } from "./SettingsUpdateSection.jsx";
import { shouldShowExportSettings } from "../../shared/lib/exportSettings.js";
import { usePhoneLayout } from "../../shared/lib/phoneLayout.js";
import { trayActionCopy } from "../../shared/lib/platform.js";
import { useHasAuthToken } from "./useHasAuthToken.js";
import { preferencesShowJev } from "../../shared/voice/voiceState.js";
import { useVoiceLeaveGuard } from "../../shared/voice/voiceLeave.js";
import {
  Button,
  CardBlock,
  Field,
  Group,
  LinkButton,
  Picker,
  Row,
  Segmented,
  SplitPaneHeader,
  Switch,
  Tile,
  useTheme,
} from "../../ui/index.js";
import "./advanced.css";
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

function SubPageShell({
  title,
  parentLabel = "设置",
  subtitle = "",
  onBack,
  phone,
  embedded = false,
  showEmbeddedBack = false,
  actions = null,
  children,
}) {
  return (
    <div className="m-page" data-page="settings-sub">
      <div className={`m-page-in${embedded ? " m-split-readable" : ""}`}>
        {embedded ? (
          <SplitPaneHeader
            title={title}
            subtitle={subtitle}
            backLabel={showEmbeddedBack ? parentLabel : ""}
            onBack={showEmbeddedBack ? onBack : null}
            actions={actions}
          />
        ) : (
          <>
            {!phone ? (
              <div className="m-page-back">
                <LinkButton back onClick={onBack}>
                  {parentLabel}
                </LinkButton>
              </div>
            ) : null}
            <h1 className="m-page-h1">{title}</h1>
            {subtitle ? <p className="m-page-sub">{subtitle}</p> : null}
          </>
        )}
        {children}
      </div>
    </div>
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
  useVoiceLeaveGuard(canEdit && !voiceEnabled && mcpInput.trim() && "小智接入地址还没保存。");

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
      await showAlert("请输入 ws:// 或 wss:// 开头的小智接入地址；留空可关闭桥接", {
        title: "小智接入地址无效",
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
        await showAlert(res?.data?.result || "保存失败", { title: "小智接入地址保存失败", tone: "error" });
      }
    } finally {
      setSavingMcp(false);
    }
  };

  return (
    <Group
      label="服务与过程记录"
      note={
        systemInfo?.is_fallback
          ? `首选端口 ${systemInfo.preferred_port} 被占用，当前运行在 ${systemInfo.actual_port}`
          : `当前运行端口：${systemInfo?.actual_port || savedPort}`
      }
    >
      <CardBlock className="m-settings-port">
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
            label="小智接入地址（留空关闭桥接）"
            value={mcpInput}
            onChange={setMcpInput}
            placeholder="wss://example.com/mcp/?token=..."
          />
          <div className="m-sub-actions">
            <Button size="sm" variant="sec" busy={savingMcp} onClick={() => void saveMcp()}>
              保存接入地址
            </Button>
            {mcpNote ? <span className="m-muted">{mcpNote}</span> : null}
          </div>
        </CardBlock>
      ) : null}

      <ProcessTraceSection canEdit={canEdit} hasVoice={voiceEnabled} />
    </Group>
  );
}

/**
 * 新「设置」首页（`/settings`）及其各子页（`/settings/{phone,ai,out,update,advanced}`）：
 * - 电脑两栏（`embedded`）：`/settings` 直接在右栏展示「常用」（外观、通知、导出到哪里、关窗口时），
 *   各第二层分区无返回链接，第三层（导出到哪里、高级工具子页）保留返回链接；
 * - 手机端与窄窗口单列：保持一层层列表与原有返回导航。
 */
export function SettingsHome({
  section = "",
  embedded = false,
  voiceEnabled = false,
  canEditOperatorSettings = true,
  startupUpdate = null,
  onUpdateReport = null,
  onNavigate,
  onBack,
  onOpenAuth,
  advancedTools = null,
  advancedTitle = "",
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

  const { snapshot: aiSnapshot, error: aiError } = useAiRegistry({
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
    : aiError ? "读取失败" : !aiSnapshot ? "读取中…" : keyedProviders > 0
      ? `${keyedProviders} 家`
      : "未添加";
  const currentVersion = systemInfo?.version || FALLBACK_APP_VERSION;
  const updateValue = startupUpdate?.has_update ? `可更新 v${startupUpdate.latest_version}` : "";

  if (section === "phone") {
    return (
      <SubPageShell
        title={isRemoteMode() ? "连接电脑 MOSS" : "用手机控制"}
        onBack={onBack}
        phone={phone}
        embedded={embedded}
      >
        <PhoneLinkSection canEdit={canEdit} onDraftChange={setPhonePinDirty} />
        {!voiceEnabled ? (
          <Group>
            <Row
              tile={<Tile tone="gray" icon={hasAuthToken ? <ShieldCheck /> : <KeyRound />} />}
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
        embedded={embedded}
      >
        <Group>
          <Row
            tile={<Tile tone="gray" icon={<KeyRound />} />}
            title="管理服务商与密钥"
            subtitle={
              canManageAiModels
                ? aiError ? "读取失败，请打开管理重试" : !aiSnapshot ? "读取中…" : `已接入 ${providers.length} 家服务商，${keyedProviders} 家已存密钥`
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
          <div className="m-settings-sub-gap">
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
        parentLabel={embedded ? "常用" : "设置"}
        onBack={onBack}
        phone={phone}
        embedded={embedded}
        showEmbeddedBack={embedded}
      >
        <ExportSettingsSection />
      </SubPageShell>
    );
  }

  if (section === "update") {
    return (
      <SettingsUpdateSection
        systemInfo={systemInfo}
        fallbackVersion={FALLBACK_APP_VERSION}
        startupUpdate={startupUpdate}
        onUpdateReport={onUpdateReport}
        onBack={onBack}
        phone={phone}
        embedded={embedded}
      />
    );
  }

  if (section === "advanced") {
    return (
      <SubPageShell
        title={advancedTitle || "高级"}
        parentLabel={advancedTitle ? "高级" : "设置"}
        subtitle={advancedTitle ? "" : "调机、测试与运行设置"}
        onBack={onBack}
        phone={phone}
        embedded={embedded}
        showEmbeddedBack={Boolean(advancedTitle)}
      >
        {advancedTools}
        {!advancedTitle && <SettingsAdvancedExtras
          systemInfo={systemInfo}
          voiceEnabled={voiceEnabled}
          canEdit={canEdit}
        />}
      </SubPageShell>
    );
  }

  const closePicker = (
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
  );

  if (embedded) {
    return (
      <div className="m-page" data-page="settings">
        <div className="m-page-in m-split-readable">
          <SplitPaneHeader title="常用" />

          <Group>
            <Row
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
            {!isRemoteMode() ? (
              <Row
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
            {showExport ? (
              <Row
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
                title="关窗口时"
                value={closeActionLabel(closeAction)}
                chevron
                data-testid="settings-entry-close-action"
                onClick={() => setClosePickerOpen(true)}
              />
            ) : null}
          </Group>

          {!voiceEnabled ? (
            <Group>
              <Row
                tile={<Tile tone="gray" icon={hasAuthToken ? <ShieldCheck /> : <KeyRound />} />}
                title={hasAuthToken ? "配对认证（已授权）" : "配对认证"}
                subtitle="输入 6 位配对码授权当前设备"
                chevron
                id="nav-auth"
                onClick={onOpenAuth}
              />
            </Group>
          ) : null}

          {closePicker}
        </div>
      </div>
    );
  }

  return (
    <div className="m-page" data-page="settings">
      <div className="m-page-in">
        {!phone ? <h1 className="m-page-h1">设置</h1> : null}

        <Group>
          <Row
            tile={<Tile tone="gray" icon={<Sun />} />}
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
            tile={<Tile tone="gray" icon={<Smartphone />} />}
            title={isRemoteMode() ? "连接电脑 MOSS" : "用手机控制"}
            subtitle={isRemoteMode() ? "已连接电脑端，点此切换或断开" : "局域网配对连上这台电脑"}
            chevron
            data-testid="settings-entry-phone"
            onClick={() => onNavigate?.("/settings/phone")}
          />
          {!voiceEnabled ? (
            <Row
              tile={<Tile tone="gray" icon={hasAuthToken ? <ShieldCheck /> : <KeyRound />} />}
              title={hasAuthToken ? "配对认证（已授权）" : "配对认证"}
              subtitle="输入 6 位配对码授权当前设备"
              chevron
              id="nav-auth"
              onClick={onOpenAuth}
            />
          ) : null}
          <Row
            tile={<Tile tone="gray" icon={<KeyRound />} />}
            title="AI 账号"
            subtitle="画图、对话和反馈用哪家的"
            value={aiValue}
            chevron
            data-testid="settings-entry-ai"
            onClick={() => onNavigate?.("/settings/ai")}
          />
          {!isRemoteMode() ? (
            <Row
              tile={<Tile tone="gray" icon={<Bell />} />}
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
                tile={<Tile tone="gray" icon={<RefreshCw />} />}
                title="软件更新"
                subtitle={`现在是 v${currentVersion}`}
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

        {closePicker}
      </div>
    </div>
  );
}

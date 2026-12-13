import React, { useCallback, useEffect, useRef, useState } from "react";
import { Check, Cloud, Cpu, Radio, X } from "lucide-react";
import { getJson } from "../api/client.js";
import { showAlert, showConfirm } from "../appDialog.js";
import { kindLabel, sourceLabel } from "../approvalState.js";
import { voiceApi } from "../voiceApi.js";
import {
  BuiltinDevicesPanel,
  BuiltinEvents,
  BuiltinJevModelGroup,
  BuiltinModelGroups,
  BuiltinScreenPreview,
  BuiltinServicePanel,
  ExperienceGroup,
  LiveDebugTraces,
  LocalModelsGroup,
  ManagedCloneGroup,
  PrivateSettingsEntry,
  XiaozhiUsbProvisionCard,
  useBuiltinStatus,
} from "../components/VoiceBuiltinCard.jsx";
import VoiceMusicCard from "../components/VoiceMusicCard.jsx";
import VoiceFirmwareCard from "../components/VoiceFirmwareCard.jsx";
import VoiceAgentCard from "../components/VoiceAgentCard.jsx";
import VoiceVisionCard from "../components/VoiceVisionCard.jsx";
import VoiceKnowledgeCard from "../components/VoiceKnowledgeCard.jsx";
import { VoiceMcpCard } from "../components/VoiceMcpCard.jsx";
import { VoiceEndpointsCard, VoiceToolsCard } from "../components/VoiceEndpointsCard.jsx";
import { JevSettingsSection } from "../components/JevSettingsSection.jsx";
import VoiceWakeWordSection from "../components/VoiceWakeWordSection.jsx";
import { USB_PROVISION_GROUP_ID, useUsbProvisionPlacement } from "../components/voice-builtin/useUsbProvisionPlacement.js";
import { SaveBar, VOICE_GOTO_EVENT, VoiceDirtyProvider, VoiceGroup, VoiceTabPanel, focusVoiceGroup, gotoVoiceGroup, setVoiceGroupOpen } from "../components/VoiceLayout.jsx";
import { HOME_APPROVALS, VOICE_FOCUS_EVENT, peekVoiceFocus, takeVoiceGoto } from "../voiceFocus.js";
import { MossVoiceTwin } from "../components/MossVoiceTwin.jsx";
import { hardwarePillView } from "../state/hardwareStatus.js";
import { voiceServicePillView } from "../state/mcpStatus.js";
import {
  SETTINGS_GROUPS,
  VOICE_MODE_LABEL,
  VOICE_POLL_MS,
  VOICE_TABS,
  normalizeVoiceTab,
  voiceTabsFor,
  approvalHistoryStatus,
  approvalListSummary,
  approvalOutcomeReason,
  builtinSetupChecklist,
  deviceView,
  dirtyTabs,
  dismissVoiceHint,
  isVoiceLinkReady,
  managedCloneLoadNotice,
  modeConfirmText,
  readDismissedVoiceHints,
  restoreVoiceHint,
  savedNoteText,
  settingsGroupDirty,
  settingsGroupPayload,
  settingsSaveEffect,
  visibleVoiceHints,
  voiceErrorText,
} from "../voiceState.js";

// 语音中心（技术书 §9.5.1，实施清单 P4-08；r15 起按标签与链路分组，UI-3）。只在 MOSS 桌面端显示（A-69）。
// 所有操作经 Tauri 命令执行；模型密钥只在本页内存中，提交后清空，不回显已保存的密钥（A-67）。
// 顶部选链路，下面按任务分标签；当前链路用不到的分组不渲染（2026-10-18）。
// n69（2026-11-07“完整整理”）：内置链路 6 个标签——服务（启停与连接地址）/ 设备（设备列表与快捷控制、唤醒词、副屏预览、固件）/
// 模型（混搭栏、云端、本地、对话体验）/ 扩展（含 MOSS 内置工具）/ 隐私与家居 / 记录与诊断；同一个设置只在一处可改。
// 标签和分组都只隐藏、不卸载，切换标签、收起分组或切换链路都不会丢失未保存的填写。
// 2026-11-17（用户决定）：删除自建服务端链路，链路只剩“MOSS 内置服务”与“官方小智”。

const TONE_CLASS = { ok: "ob-pill--ok", info: "ob-pill--info", warn: "ob-pill--warn", bad: "ob-pill--bad", off: "ob-pill--off" };
const TAB_KEY = "moss_voice_tab";

function Pill({ tone = "off", children, id, title }) {
  return (
    <span className={`ob-pill ${TONE_CLASS[tone] || TONE_CLASS.off}`} id={id} title={title}>
      {children}
    </span>
  );
}

function formatTime(seconds) {
  if (!seconds) return "—";
  const date = new Date(seconds * 1000);
  return date.toLocaleString("zh-CN", { hour12: false, month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

function readTab() {
  try {
    // 记住的旧标签（如已并入“设备”的 "wake"）换到新位置
    const value = normalizeVoiceTab(globalThis.localStorage?.getItem(TAB_KEY));
    if (value) return value;
  } catch (_error) {
    // 存储不可用时打开第一个标签
  }
  return VOICE_TABS[0].key;
}

function writeTab(value) {
  try {
    globalThis.localStorage?.setItem(TAB_KEY, value);
  } catch (_error) {
    // 只影响下次打开时的默认标签
  }
}

function settingsForm(status) {
  const settings = status?.settings || {};
  return {
    builtin_ws_port: String(settings.builtin_ws_port || 8000),
    builtin_http_port: String(settings.builtin_http_port || 8003),
    builtin_mqtt_enabled: String(settings.builtin_mqtt_enabled === true),
    builtin_mqtt_port: String(settings.builtin_mqtt_port || 1883),
    builtin_udp_port: String(settings.builtin_udp_port || 8888),
    // 带令牌的地址不回填，只显示脱敏后的当前值；留空表示不改
    official_mcp_endpoint: "",
  };
}

/**
 * 按链路摆放的一组内容：当前链路用得到的在前；其他链路的排在后面，默认折叠。
 * 所有部分始终在同一父元素下按固定顺序渲染（只用 CSS order 调整位置），切换链路不会重建组件、不丢填写。
 */
/** 只渲染当前链路用得到的那部分：没选中的链路卡片直接不出现（2026-10-18 用户决定）。 */
function ModeSplit({ id, mode, parts }) {
  const visible = parts.filter((part) => part.modes.includes(mode));
  return (
    <div className="voice-modesplit" id={`voice-split-${id}`}>
      {visible.map((part) => (
        <div key={part.key} className="voice-part" data-part={part.key}>
          {part.node}
        </div>
      ))}
    </div>
  );
}

const FIELD = {
  official_mcp_endpoint: { label: "官方接入点（小智控制台生成的 wss:// 地址）", wide: true, mono: true, secret: true, placeholder: "wss://…/mcp/?token=…", id: "voice-official-endpoint" },
  builtin_ws_port: { label: "设备连接端口（默认 8000）", numeric: true, id: "voice-builtin-ws-port" },
  builtin_http_port: { label: "OTA 端口（默认 8003）", numeric: true, id: "voice-builtin-http-port" },
  builtin_mqtt_enabled: { label: "开启常连模式：小智开机就在线，不唤醒也能调音量、推屏；说话时语音走加密 UDP", toggle: true, wide: true, id: "voice-builtin-mqtt-enabled" },
  builtin_mqtt_port: { label: "常连 MQTT 端口（默认 1883，不能用 8883）", numeric: true, id: "voice-builtin-mqtt-port" },
  builtin_udp_port: { label: "常连语音 UDP 端口（默认 8888）", numeric: true, id: "voice-builtin-udp-port" },
};

/** 链路设置的一个分组：只提交本组字段，按钮写明保存对象。 */
function SettingsGroup({ group, status, form, baseline, onChange, onSaved, busy, setBusy, children, bare = false }) {
  const spec = SETTINGS_GROUPS[group];
  const settings = status.settings || {};
  const [result, setResult] = useState(null);
  const dirty = settingsGroupDirty(group, form, baseline);
  const label = `saving-${group}`;

  const summary = {
    official: settings.official_mcp_endpoint ? `已设置 · ${settings.official_mcp_endpoint}` : "未设置",
    builtinPorts: `设备连接 ${settings.builtin_ws_port || 8000} · OTA ${settings.builtin_http_port || 8003}`,
    builtinMqtt: settings.builtin_mqtt_enabled
      ? `已开启 · MQTT ${settings.builtin_mqtt_port || 1883} · 语音 UDP ${settings.builtin_udp_port || 8888}`
      : "未开启（小智唤醒后才连接）",
  }[group];

  const save = async () => {
    setBusy(label);
    try {
      const next = await voiceApi.saveSettings(settingsGroupPayload(group, form));
      onSaved(group, next);
      setResult({ ok: true, text: savedNoteText(spec.title, settingsSaveEffect(group, Boolean(next?.reconnected))) });
    } catch (error) {
      setResult({ ok: false, text: `保存失败：${voiceErrorText(error)}` });
    } finally {
      setBusy("");
    }
  };

  const renderField = (key) => {
    const field = FIELD[key];
    const current = settings[key];
    if (field.toggle) {
      return (
        <label key={key} className="voice-wide voice-check">
          <input
            type="checkbox"
            id={field.id}
            checked={form[key] === "true"}
            onChange={(e) => {
              onChange(key, e.target.checked ? "true" : "false");
              setResult(null);
            }}
          />
          <span>{field.label}</span>
        </label>
      );
    }
    const input = (
      <input
        className={`text-input${field.mono ? " mono" : ""}`}
        inputMode={field.numeric ? "numeric" : undefined}
        value={form[key]}
        onChange={(e) => {
          onChange(key, e.target.value);
          setResult(null);
        }}
        placeholder={field.secret ? (settings[`${key}_set`] ? "留空表示不改" : field.placeholder) : undefined}
        spellCheck="false"
        autoComplete="off"
        id={field.id}
      />
    );
    return (
      <label key={key} className={field.wide ? "voice-wide" : undefined}>
        <span>
          {field.label}
          {field.secret && current ? `；当前：${current}` : ""}
        </span>
        {input}
      </label>
    );
  };

  const body = (
    <>
      {children}
      <div className="voice-form-grid">{spec.keys.map(renderField)}</div>
      <SaveBar id={`voice-settings-save-${group}`} target={spec.title} dirty={dirty} busy={Boolean(busy)} saving={busy === label} result={result} onSave={save} />
    </>
  );
  // bare：嵌在别的分组里（如“高级：端口与常连模式”），不再自带折叠分组，只留小标题；各自仍有自己的保存按钮
  if (bare) {
    return (
      <div className="voice-block" id={`voice-settings-${group}`}>
        <div className="voice-block-h">
          <h3>{spec.title}</h3>
          <span className="voice-muted">{summary}</span>
          {dirty && <span className="ob-pill ob-pill--warn voice-dirty">未保存</span>}
        </div>
        {body}
      </div>
    );
  }
  return (
    <VoiceGroup id={`settings-${group}`} title={spec.title} summary={summary} dirty={dirty}>
      {body}
    </VoiceGroup>
  );
}

/** 服务标签里默认收起的一组（n213 ⑤）：内置服务端口与常连模式合并，平时用不到；两块各自保存。 */
function BuiltinAdvancedSettings(props) {
  const { status, form, baseline } = props;
  const settings = status.settings || {};
  const dirty = settingsGroupDirty("builtinPorts", form, baseline) || settingsGroupDirty("builtinMqtt", form, baseline);
  return (
    <VoiceGroup
      id="settings-builtinAdvanced"
      title="高级：端口与常连模式"
      summary={`设备连接 ${settings.builtin_ws_port || 8000} · OTA ${settings.builtin_http_port || 8003} · 常连${settings.builtin_mqtt_enabled ? "已开启" : "未开启"}`}
      dirty={dirty}
    >
      <div className="voice-stack">
        <SettingsGroup group="builtinPorts" bare {...props} />
        <SettingsGroup group="builtinMqtt" bare {...props}>
          <p className="voice-muted" id="voice-builtin-mqtt-note">
            实验功能，默认关。打开后小智开机自动连上 MOSS，语音中心直接显示在线；麦克风声音只在唤醒后才发。
            保存后重启内置服务，再把小智重启一次它才会换连接方式；关掉开关、小智重启一次就回到原来的方式。
            第一次用时电脑防火墙要放行这两个端口。
            小智固件 2.5.0 以上时，待机中到点的计时提醒和加工结果会直接说出来（旧固件只在屏幕上提示）。
          </p>
        </SettingsGroup>
      </div>
    </VoiceGroup>
  );
}

/**
 * 设备标签内容（2026-12-06 上下顺序优化）：
 * - 零设备首次进入：USB 一键配网（置顶自动展开）→ 已连接设备 → 副屏预览 → 唤醒词（默认收起）→ 固件升级（进阶）
 * - 已有设备历史：已连接设备 → 副屏预览 → 唤醒词（默认收起）→ USB 一键配网（配第 2 台）→ 固件升级（进阶，永远垫底）
 * 配网卡片只挂载一份，用带 key 的数组换位置，React 复用同一个分组，不重新挂载。
 */
function DevicesTabContent({ mode, builtin, active }) {
  const builtinMode = mode === "builtin";
  const usbFirst = useUsbProvisionPlacement({ active, enabled: builtinMode, status: builtin.status });
  const items = [];
  const usbGroup = builtinMode ? (
    <VoiceGroup
      key="usb"
      id={USB_PROVISION_GROUP_ID}
      title="USB 一键配网写地址"
      summary="插线直写小智 Wi-Fi、本机地址与设备密钥（免手机热点）"
      lazy
    >
      <XiaozhiUsbProvisionCard serviceStatus={builtin.status} onSetStatus={builtin.setStatus} />
    </VoiceGroup>
  ) : null;
  if (usbFirst && usbGroup) items.push(usbGroup);
  if (builtinMode) items.push(<BuiltinDevicesPanel key="devices" builtin={builtin} />);
  if (builtinMode) items.push(<BuiltinScreenPreview key="screen" builtin={builtin} />);
  items.push(<VoiceWakeWordSection key="wake" mode={mode} active={active} />);
  if (!usbFirst && usbGroup) items.push(usbGroup);
  // n67（2026-11-07）：独立安全窗口取消，固件升级直接在这里；进阶低频操作永远垫底，每台推送前仍逐台确认
  const firmwareSummary = builtinMode
    ? "导入自己编译的固件；推送在“已连接设备”每台的操作里逐台确认"
    : "先导入自己编译的固件；切换到“MOSS 内置服务”后可按台确认推送";
  items.push(
    <VoiceGroup key="firmware" id="device-firmware" title="固件升级（进阶）" summary={firmwareSummary} lazy>
      <VoiceFirmwareCard active={active} mode={mode} />
    </VoiceGroup>,
  );
  return (
    <div className="voice-stack" id="voice-devices-panel">
      {items}
    </div>
  );
}

export function VoicePage({
  onNavigate = null,
  mcpStatus = null,
  approvalCount = 0,
  connectionStatus = null,
  laserPillStatus = null,
  onOpenConnection = null,
}) {
  const [status, setStatus] = useState(null);
  const [loadError, setLoadError] = useState("");
  const [busy, setBusy] = useState("");
  const [form, setForm] = useState(null);
  const [baseline, setBaseline] = useState(null);
  // 全局提示“去语音中心”：页面还没打开时由 voiceFocus.requestVoiceGoto 先存目标，这里挂载时读出并清掉（融合技术书 r89）
  const [pendingGoto] = useState(() => takeVoiceGoto());
  const [tab, setTab] = useState(
    () =>
      normalizeVoiceTab(pendingGoto?.tab) ||
      (peekVoiceFocus() === HOME_APPROVALS ? "privacy" : readTab()),
  );
  // n69 页面内“去设置”跳转：先切标签，等标签面板显示后再展开并滚动到目标分组
  const [gotoTarget, setGotoTarget] = useState(() =>
    pendingGoto && normalizeVoiceTab(pendingGoto.tab)
      ? { group: pendingGoto.group, target: pendingGoto.target }
      : null,
  );
  // 全局审批卡“去家居审批”跳到隐私与家居
  useEffect(() => {
    const onFocus = (event) => {
      if (event.detail === HOME_APPROVALS) setTab("privacy");
    };
    window.addEventListener(VOICE_FOCUS_EVENT, onFocus);
    return () => window.removeEventListener(VOICE_FOCUS_EVENT, onFocus);
  }, []);
  useEffect(() => {
    const onGoto = (event) => {
      takeVoiceGoto(); // 页面已打开，事件已送达，清掉可能存着的待处理目标
      const key = normalizeVoiceTab(event.detail?.tab);
      if (!key) return;
      setTab(key);
      writeTab(key);
      setGotoTarget({ group: event.detail?.group || "", target: event.detail?.target || "" });
    };
    window.addEventListener(VOICE_GOTO_EVENT, onGoto);
    return () => window.removeEventListener(VOICE_GOTO_EVENT, onGoto);
  }, []);
  useEffect(() => {
    if (!gotoTarget || !status) return;
    focusVoiceGroup(gotoTarget.group, gotoTarget.target);
    setGotoTarget(null);
  }, [gotoTarget, status]);
  const [dirty, setDirty] = useState({});
  const [modePickerOpen, setModePickerOpen] = useState(false);
  const [dismissedHints, setDismissedHints] = useState(() => readDismissedVoiceHints());
  const strictEnabledFlag = Boolean(status?.strict?.enabled);
  useEffect(() => {
    if (strictEnabledFlag) {
      setDismissedHints((prev) => (prev.includes("strict_off") ? restoreVoiceHint(prev, "strict_off") : prev));
    }
  }, [strictEnabledFlag]);
  const [approvals, setApprovals] = useState([]);
  // n68：列表上限与读取失败原因（失败时保留上次列表并明确提示，不悄悄显示旧数据）
  const [approvalsMeta, setApprovalsMeta] = useState({ limit: 0, error: "" });
  const mounted = useRef(true);
  const statusSeqRef = useRef(0);
  const statusInFlightRef = useRef(false);
  const approvalsSeqRef = useRef(0);
  const approvalsInFlightRef = useRef(false);
  const builtin = useBuiltinStatus({ pollEnabled: !status || status.mode === "builtin" });

  const hasUnsavedVoiceDraft = Object.values(dirty).some(Boolean);
  useEffect(() => {
    if (!hasUnsavedVoiceDraft) return undefined;
    const onBeforeUnload = (event) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, [hasUnsavedVoiceDraft]);

  const reportDirty = useCallback((id, where) => {
    setDirty((current) => ((current[id] || "") === where ? current : { ...current, [id]: where }));
  }, []);

  const refresh = useCallback(async ({ fromPoll = false } = {}) => {
    if (fromPoll && statusInFlightRef.current) return;
    const seq = ++statusSeqRef.current;
    statusInFlightRef.current = true;
    try {
      const next = await voiceApi.status();
      if (!mounted.current || seq !== statusSeqRef.current) return;
      setStatus(next);
      setLoadError("");
      setForm((current) => current || settingsForm(next));
      setBaseline((current) => current || settingsForm(next));
    } catch (error) {
      if (mounted.current && seq === statusSeqRef.current) setLoadError(voiceErrorText(error));
    } finally {
      if (seq === statusSeqRef.current) statusInFlightRef.current = false;
    }
  }, []);

  /// 严格模式开关（技术书 §6.2）：写运行目录 `.env`；开启立即生效，关闭需重启 MOSS。
  const toggleStrict = async () => {
    if (!status?.strict) return;
    const enabled = !status.strict.enabled;
    const ok = await showConfirm(
      enabled
        ? "开启后，小智、局域网与网关要求运动或出光时只生成待批准请求，必须在电脑上批准才执行；急停、取消与降低倍率不受影响。确定开启？"
        : "关闭后立即生效：语音与局域网在模型带上确认参数时就能直接让机器运动、出光，没有桌面批准。确定关闭？",
      {
        title: enabled ? "开启严格模式？" : "关闭严格模式？",
        tone: enabled ? "warning" : "error",
        danger: !enabled,
        confirmText: enabled ? "开启" : "关闭",
      },
    );
    if (!ok) return;
    try {
      const result = await voiceApi.strictSet(enabled, true);
      const text = result?.needs_restart
        ? `已写入 ${result.env_file}。这次运行仍保持原状态，重启 MOSS 后生效。`
        : enabled
          ? "严格模式已开启，立即生效。"
          : "严格模式已关闭，立即生效。";
      await showAlert(text, { title: "严格模式", tone: result?.needs_restart ? "warning" : "success" });
      await refresh();
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "设置失败", tone: "error" });
    }
  };

  const refreshApprovals = useCallback(async ({ fromPoll = false } = {}) => {
    if (fromPoll && approvalsInFlightRef.current) return;
    const seq = ++approvalsSeqRef.current;
    approvalsInFlightRef.current = true;
    let res;
    try {
      res = await getJson("/v1/approvals?status=all");
    } catch (error) {
      if (mounted.current && seq === approvalsSeqRef.current) {
        setApprovalsMeta((meta) => ({ ...meta, error: voiceErrorText(error) }));
      }
      return;
    } finally {
      if (seq === approvalsSeqRef.current) approvalsInFlightRef.current = false;
    }
    if (!mounted.current || seq !== approvalsSeqRef.current) return;
    if (res?.ok && res.data?.success) {
      setApprovals(Array.isArray(res.data.result?.approvals) ? res.data.result.approvals : []);
      setApprovalsMeta({ limit: Number(res.data.result?.limit) || 0, error: "" });
    } else {
      const result = res?.data?.result;
      const code = res?.data?.detail?.error_code;
      const reason = typeof result === "string" && result
        ? result
        : code
          ? `错误码 ${code}`
          : res?.status
            ? `后端返回 HTTP ${res.status}`
            : "没有收到具体原因";
      setApprovalsMeta((meta) => ({ ...meta, error: reason }));
    }
  }, []);

  const mode = status?.mode || "official";
  // 当前链路要显示的标签：官方链路没有“模型”标签；记住的标签若当前链路没有，回退到第一个
  const tabs = voiceTabsFor(mode);
  const activeTab = tabs.some((item) => item.key === tab) ? tab : tabs[0].key;
  const device = deviceView(mode);

  const activeTabRef = useRef(activeTab);
  activeTabRef.current = activeTab;

  const hasPendingApproval = Boolean(approvalCount > 0 || approvals.some((item) => item?.status === "pending"));
  useEffect(() => {
    if (activeTab === "records") {
      void refreshApprovals();
    }
  }, [activeTab, approvalCount, refreshApprovals]);

  useEffect(() => {
    if (activeTab === "records" && hasPendingApproval) {
      setVoiceGroupOpen("approvals", true, { persist: false });
    }
  }, [activeTab, hasPendingApproval]);

  useEffect(() => {
    mounted.current = true;
    refresh();
    const timer = setInterval(() => {
      if (!document.hidden) {
        refresh({ fromPoll: true });
        if (activeTabRef.current === "records") {
          refreshApprovals({ fromPoll: true });
        }
      }
    }, VOICE_POLL_MS);
    const onVisibility = () => {
      if (!document.hidden) {
        refresh({ fromPoll: true });
        if (activeTabRef.current === "records") {
          refreshApprovals({ fromPoll: true });
        }
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      mounted.current = false;
      statusSeqRef.current += 1;
      statusInFlightRef.current = false;
      approvalsSeqRef.current += 1;
      approvalsInFlightRef.current = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [refresh, refreshApprovals]);

  const run = useCallback(
    async (label, action, { quiet = false } = {}) => {
      setBusy(label);
      try {
        const result = await action();
        if (result && result.mode && result.settings) setStatus(result);
        else if (result?.status?.mode) setStatus(result.status);
        return result;
      } catch (error) {
        if (!quiet) await showAlert(voiceErrorText(error), { title: `${label}失败`, tone: "error" });
        return null;
      } finally {
        if (mounted.current) setBusy("");
      }
    },
    [],
  );

  const selectTab = (key) => {
    setTab(key);
    writeTab(key);
  };

  const switchMode = async (target) => {
    if (busy) return;
    if (target === mode) {
      setModePickerOpen(false);
      return;
    }
    let changes;
    try {
      changes = (await voiceApi.modeChanges(target))?.changes || [];
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "无法切换", tone: "warning" });
      return;
    }
    const { title, message } = modeConfirmText(target, changes);
    if (!(await showConfirm(message, { title, tone: "warning", confirmText: "确认切换" }))) return;
    const switched = await run("切换链路", () => voiceApi.setMode(target));
    if (switched) setModePickerOpen(false);
  };

  const changeSetting = (key, value) => setForm((current) => ({ ...current, [key]: value }));

  // 保存一组后只重置这组字段，其他组未保存的填写保留
  const settingsSaved = (group, next) => {
    setStatus(next);
    const fresh = settingsForm(next);
    const keys = SETTINGS_GROUPS[group].keys;
    setBaseline(fresh);
    setForm((current) => {
      const merged = { ...current };
      for (const key of keys) merged[key] = fresh[key];
      return merged;
    });
  };

  if (!status || !form) {
    return (
      <div className="ob-page voice-page">
        <section className="ob-card">
          <div className="ob-card-h">
            <h2>
              <Radio size={16} aria-hidden="true" /> 语音中心
            </h2>
          </div>
          <p className="voice-muted">{loadError || "正在读取语音中心状态…"}</p>
        </section>
      </div>
    );
  }

  const builtinStatus = builtin.status && !builtin.status.error ? builtin.status : null;
  const builtinSessions = Array.isArray(builtinStatus?.sessions) ? builtinStatus.sessions.length : 0;
  const unsaved = dirtyTabs(dirty);
  const pendingApprovals =
    activeTab === "records"
      ? approvalCount || approvals.filter((item) => item?.status === "pending").length
      : approvalCount || 0;
  const officialConfigured = Boolean(status.mcp_endpoint || status.settings?.official_mcp_endpoint_set);
  const serviceView = voiceServicePillView({
    mode,
    builtinStatus,
    builtinError: Boolean(builtin.status?.error),
    bridgeConnected: Boolean(status.bridge?.connected),
    officialConfigured,
  });
  const deviceLine =
    mode === "builtin"
      ? !builtinStatus?.running
        ? { text: "小智 · 未连接", tone: "off", title: "内置语音服务未启动，小智无法连接" }
        : builtinSessions > 0
          ? {
              text: builtinSessions > 1 ? `小智 · 已连接 (${builtinSessions}台)` : "小智 · 已连接",
              tone: "ok",
              title: `已连接 ${builtinSessions} 台小智设备`,
            }
          : { text: "小智 · 未连接", tone: "warn", title: "内置语音服务已启动，等待小智连接" }
      : { text: `小智硬件 · ${device.text}`, tone: device.tone, title: device.hint };
  // 与顶栏同一份状态：有在途或待确认停机任务时显示“状态未知”，不能一处“已连接”一处“未知”
  const laserView = hardwarePillView(laserPillStatus ?? connectionStatus);

  const groupProps = { status, form, baseline, onChange: changeSetting, onSaved: settingsSaved, busy, setBusy };

  const linkReady = isVoiceLinkReady(mode, status, builtinStatus);
  const modeCompact = linkReady && !modePickerOpen;
  const cloneLoadNotice = mode === "builtin" ? managedCloneLoadNotice(builtinStatus) : null;
  const ActiveModeIcon = mode === "builtin" ? Cpu : Cloud;
  const statusPills = (
    <div className="voice-statusline" id="voice-statusline">
      <Pill id="voice-status-service" tone={serviceView.tone}>{serviceView.text}</Pill>
      <Pill id="voice-status-xiaozhi" tone={deviceLine.tone} title={deviceLine.title}>{deviceLine.text}</Pill>
      {onOpenConnection ? (
        <button
          type="button"
          className={`ob-pill voice-strict-toggle ${TONE_CLASS[laserView.tone] || TONE_CLASS.off}`}
          id="voice-status-laser"
          onClick={onOpenConnection}
          title={laserView.title}
        >
          {laserView.text}
        </button>
      ) : (
        <Pill id="voice-status-laser" tone={laserView.tone} title={laserView.title}>{laserView.text}</Pill>
      )}
      <button
        type="button"
        className={`ob-pill voice-strict-toggle ${TONE_CLASS[status.strict?.enabled ? "ok" : "warn"] || TONE_CLASS.off}`}
        id="voice-strict-state"
        onClick={toggleStrict}
        disabled={!status.strict}
        title={status.strict?.from_env ? "当前由 .env 开启；点这里可以切换" : "点这里切换（会自动写入运行目录的 .env）"}
      >
        严格模式{status.strict?.enabled ? "已开启" : "未开启"} · 点此切换
      </button>
    </div>
  );

  return (
    <VoiceDirtyProvider report={reportDirty}>
      <div className="ob-page voice-page">
        <section
          className={`ob-card${modeCompact ? " voice-mode-card--compact" : ""}`}
          id="voice-mode-card"
          data-compact={modeCompact ? "true" : "false"}
        >
          {modeCompact ? (
            <div className="voice-mode-compact-bar">
              <span className="voice-mode-compact-label">
                <ActiveModeIcon size={15} aria-hidden="true" />
                <b>{VOICE_MODE_LABEL[mode]}</b>
              </span>
              {statusPills}
              <button
                type="button"
                className="btn btn-ghost voice-inline-btn voice-mode-toggle"
                id="voice-mode-toggle"
                aria-expanded="false"
                onClick={() => setModePickerOpen(true)}
              >
                切换链路
              </button>
            </div>
          ) : (
            <>
              <div className="ob-card-h">
                <h2>
                  <Radio size={16} aria-hidden="true" /> 语音链路
                </h2>
                {linkReady && (
                  <button
                    type="button"
                    className="btn btn-ghost voice-inline-btn voice-mode-toggle"
                    id="voice-mode-toggle"
                    aria-expanded="true"
                    onClick={() => setModePickerOpen(false)}
                  >
                    收起
                  </button>
                )}
              </div>
              <div className="voice-mode-row" role="radiogroup" aria-label="语音链路">
                {/* 两条链路平分一行（2026-11-17 删除自建后由三列改两列）；卡片写清各自怎么连、有什么特点 */}
                {[
                  {
                    key: "builtin",
                    Icon: Cpu,
                    desc: "设备直连这台电脑，语音识别、对话、合成都由 MOSS 处理",
                    traits: ["设备 OTA 指向这台电脑", "可用本地模型", "支持副屏画面与唤醒词推送"],
                  },
                  {
                    key: "official",
                    Icon: Cloud,
                    desc: "设备连小智官方服务器对话，MOSS 通过接入点提供激光工具",
                    traits: ["设备不用改 OTA", "官方云端对话", "需要官方接入点地址"],
                  },
                ].map(({ key, Icon, desc, traits }) => {
                  const on = mode === key;
                  return (
                    <button
                      key={key}
                      type="button"
                      role="radio"
                      aria-checked={on}
                      className={`voice-mode-option${on ? " on" : ""}`}
                      onClick={() => switchMode(key)}
                      disabled={Boolean(busy)}
                      id={`voice-mode-${key}`}
                    >
                      <span className="voice-mode-icon" aria-hidden="true">
                        <Icon size={20} />
                      </span>
                      <span className="voice-mode-body">
                        <span className="voice-mode-title">
                          <b>{VOICE_MODE_LABEL[key]}</b>
                          {on ? <span className="voice-mode-current">当前使用</span> : null}
                        </span>
                        <small>{desc}</small>
                        <span className="voice-mode-traits">
                          {traits.map((trait) => (
                            <span key={trait} className="voice-mode-trait">{trait}</span>
                          ))}
                        </span>
                      </span>
                      <span className="voice-radio" aria-hidden="true" />
                    </button>
                  );
                })}
              </div>
              {statusPills}
            </>
          )}
          {cloneLoadNotice && (
            <div
              className={`voice-hint voice-hint--${cloneLoadNotice.state === "failed" ? "bad" : "warn"}`}
              id="voice-clone-load-status"
              role="status"
            >
              {cloneLoadNotice.text}
            </div>
          )}
          {(() => {
            const checklist = builtinSetupChecklist(mode, builtinStatus);
            if (!checklist?.visible) return null;
            return (
              <div className="voice-setup-checklist" id="voice-builtin-checklist" role="group" aria-label="内置语音配通步骤">
                {checklist.steps.map((step, idx) => (
                  <React.Fragment key={step.key}>
                    {idx > 0 && <span className="voice-setup-arrow" aria-hidden="true">→</span>}
                    <button
                      type="button"
                      className={`voice-setup-step${step.done ? " is-done" : ""}`}
                      id={`voice-setup-step-${step.key}`}
                      data-done={step.done ? "true" : "false"}
                      onClick={() => gotoVoiceGroup(step.tab, step.group, step.target)}
                    >
                      <span className="voice-setup-badge" aria-hidden="true">
                        {step.done ? <Check size={12} /> : step.num}
                      </span>
                      <span>{step.label}</span>
                    </button>
                  </React.Fragment>
                ))}
              </div>
            );
          })()}
          <MossVoiceTwin
            mode={mode}
            status={status}
            builtinStatus={builtinStatus}
            mcpStatus={mcpStatus}
            approvalCount={pendingApprovals}
          />
          {(() => {
            const hints = visibleVoiceHints({
              mode,
              strictEnabled: Boolean(status.strict?.enabled),
              dismissed: dismissedHints,
            });
            if (hints.length === 0) return null;
            return (
              <div className="voice-hints-stack">
                {hints.map((hint) => (
                  <div
                    key={hint.key}
                    className={`voice-hint voice-hint--${hint.tone} voice-hint--dismissible`}
                    id={hint.id}
                  >
                    <span className="voice-hint-text">{hint.text}</span>
                    {hint.actionLabel ? (
                      <button
                        type="button"
                        className="btn btn-ghost voice-hint-action"
                        id={`${hint.id}-action`}
                        onClick={toggleStrict}
                        disabled={!status.strict}
                      >
                        {hint.actionLabel}
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="voice-hint-close"
                      id={`${hint.id}-close`}
                      aria-label="关闭这条提示"
                      title="关闭这条提示"
                      onClick={() => setDismissedHints((prev) => dismissVoiceHint(prev, hint.key))}
                    >
                      <X size={13} aria-hidden="true" />
                    </button>
                  </div>
                ))}
              </div>
            );
          })()}
        </section>

        <div className="voice-pagetabs" role="tablist" aria-label="语音中心">
          {tabs.map((item) => (
            <button
              key={item.key}
              type="button"
              role="tab"
              aria-selected={tab === item.key}
              aria-controls={`voice-panel-${item.key}`}
              className={`voice-pagetab${tab === item.key ? " on" : ""}`}
              onClick={() => selectTab(item.key)}
              id={`voice-page-tab-${item.key}`}
            >
              {item.label}
              {unsaved.has(item.key) && (
                <span className="voice-tab-dot" title="有未保存的修改" aria-label="有未保存的修改">
                  ●
                </span>
              )}
            </button>
          ))}
        </div>

        <section className="ob-card voice-panels">
          <VoiceTabPanel tab="service" active={activeTab === "service"} freezeKey={mode}>
            <ModeSplit
              id="service"
              mode={mode}
              parts={[
                {
                  key: "official",
                  modes: ["official"],
                  node: (
                    <div className="voice-stack">
                      <SettingsGroup group="official" {...groupProps} />
                      {/* n213 ④：附加接入点的增删与各接入点状态并到主接入点旁边（原在“设备”标签），只此一处 */}
                      <VoiceEndpointsCard mode={mode} overview={status.mcp} busy={busy} run={run} />
                      {/* 官方链路没有“模型”标签，加工反馈判断（Jev）在这里配（2026-11-26，取代 r32 的偏好设置入口） */}
                      <JevSettingsSection frame="voice" builtin={builtin} />
                    </div>
                  ),
                },
                {
                  key: "builtin",
                  modes: ["builtin"],
                  node: (
                    <div className="voice-stack">
                      <BuiltinServicePanel builtin={builtin} />
                      <BuiltinAdvancedSettings {...groupProps} />
                    </div>
                  ),
                },
              ]}
            />
          </VoiceTabPanel>

          <VoiceTabPanel tab="models" active={activeTab === "models"} freezeKey={mode}>
            <ModeSplit
              id="models"
              mode={mode}
              parts={[
                {
                  key: "builtin",
                  modes: ["builtin"],
                  node: (
                    <div className="voice-stack" id="voice-builtin-models-panel">
                      {/* 1 个总控台 + 3 个分区：云端与自建服务 → 本地模型与声音克隆 → 对话体验 */}
                      <BuiltinModelGroups builtin={builtin} />
                      <VoiceVisionCard status={builtinStatus} />
                      <BuiltinJevModelGroup builtin={builtin} />
                      {builtinStatus && (
                        <>
                          <h3 className="voice-section-h">本地模型与声音克隆（断网 / 本机推理）</h3>
                          <LocalModelsGroup builtin={builtin} />
                          <ManagedCloneGroup builtin={builtin} />
                          <h3 className="voice-section-h">对话体验</h3>
                          <ExperienceGroup builtin={builtin} />
                        </>
                      )}
                    </div>
                  ),
                },
              ]}
            />
          </VoiceTabPanel>

          <VoiceTabPanel tab="devices" active={activeTab === "devices"} freezeKey={mode}>
            <DevicesTabContent mode={mode} builtin={builtin} active={activeTab === "devices"} />
          </VoiceTabPanel>

          <VoiceTabPanel tab="features" active={activeTab === "features"} freezeKey={mode}>
            <div className="voice-stack">
              {mode === "builtin" && (
                <>
                  <h3 className="voice-section-h">内置服务能力（只在“MOSS 内置服务”链路生效）</h3>
                  <VoiceMusicCard />
                  <VoiceKnowledgeCard />
                </>
              )}
              <VoiceToolsCard
                overview={status.mcp}
                mode={mode}
                strictEnabled={Boolean(status.strict?.enabled)}
                busy={busy}
                run={run}
              />
              <VoiceGroup id="developer" title="开发者" summary="第三方 MCP 工具、Claude Code / Codex" label="开发者">
                <div className="voice-stack">
                  <p className="voice-muted">第三方扩展与本机代理（内置服务链路调用）：给会写配置、懂命令行的人用，接入第三方 MCP 工具，或让小智调用本机 Claude Code / Codex。默认折叠，不碰也不影响日常使用。</p>
                  {mode !== "builtin" && (
                    <div className="voice-hint voice-hint--warn">
                      {`当前为“${VOICE_MODE_LABEL[mode]}”链路：第三方 MCP 工具与本机 Agent 仅在“MOSS 内置服务”链路下对语音开放；此处可预先配置，切换至内置服务后生效。`}
                    </div>
                  )}
                  <VoiceMcpCard defaultOpen={false} active={activeTab === "features"} />
                  <VoiceAgentCard
                    active={activeTab === "features"}
                    strictEnabled={typeof status.strict?.enabled === "boolean" ? status.strict.enabled : undefined}
                  />
                </div>
              </VoiceGroup>
            </div>
          </VoiceTabPanel>

          <VoiceTabPanel tab="privacy" active={activeTab === "privacy"} freezeKey={mode}>
            {mode === "builtin" && <PrivateSettingsEntry status={builtinStatus} active={activeTab === "privacy"} />}
          </VoiceTabPanel>

          <VoiceTabPanel tab="records" active={activeTab === "records"} freezeKey={mode}>
            <ModeSplit
              id="records"
              mode={mode}
              parts={[
                // 内置链路日常最高频是回看与搜索语音对话记录，置顶默认展开；AI 联调、审批与服务事件按需展开
                { key: "debug-traces", modes: ["builtin"], node: <LiveDebugTraces builtin={builtin} active={activeTab === "records"} /> },
                // AI 联调与测试已迁至左侧「AI 中心」，原位置保留直达提示
                {
                  key: "ai-bench-moved",
                  modes: ["official", "builtin"],
                  node: (
                    <div className="voice-hint ai-bench-moved-bar" id="voice-ai-bench-moved">
                      <span>AI 联调与测试已移到左侧「AI 中心」</span>
                      <button
                        type="button"
                        className="btn btn-ghost voice-inline-btn"
                        id="voice-ai-bench-moved-open"
                        onClick={() => {
                          if (typeof onNavigate === "function") {
                            onNavigate("/ai");
                          } else if (typeof window !== "undefined") {
                            window.history.pushState({}, "", "/ai");
                            window.dispatchEvent(new PopStateEvent("popstate"));
                          }
                        }}
                      >
                        打开 AI 中心
                      </button>
                    </div>
                  ),
                },
                {
                  key: "approvals",
                  modes: ["official", "builtin"],
                  node: (
                    <VoiceGroup
                      id="approvals"
                      title="审批记录"
                      summary={approvalListSummary(approvals.length, approvalsMeta.limit, approvalsMeta.error)}
                      defaultOpen={pendingApprovals > 0}
                    >
                      {approvalsMeta.error && (
                        <div className="voice-hint voice-hint--bad" id="voice-approvals-error">
                          审批记录读取失败：{approvalsMeta.error}{approvals.length ? "（下面是上次读到的记录）" : ""}
                        </div>
                      )}
                      <div className="ob-tbl voice-tbl" id="voice-approvals-card">
                        <table>
                          <thead>
                            <tr>
                              <th>时间</th>
                              <th>内容</th>
                              <th>来源</th>
                              <th>状态</th>
                            </tr>
                          </thead>
                          <tbody>
                            {approvals.length === 0 ? (
                              <tr>
                                <td colSpan={4} className="voice-muted">暂无审批记录</td>
                              </tr>
                            ) : (
                              approvals.map((record) => {
                                const view = approvalHistoryStatus(record);
                                const reason = approvalOutcomeReason(record);
                                return (
                                  <tr key={record.approval_id}>
                                    <td className="mono">{formatTime(record.created_at)}</td>
                                    <td>
                                      {kindLabel(record.kind)} · {record.summary || "—"}
                                    </td>
                                    <td>{sourceLabel(record.source, record.session_id)}</td>
                                    <td>
                                      <Pill tone={view.tone}>{view.text}</Pill>
                                      {reason && <div className="voice-muted voice-approval-reason">原因：{reason}</div>}
                                    </td>
                                  </tr>
                                );
                              })
                            )}
                          </tbody>
                        </table>
                      </div>
                    </VoiceGroup>
                  ),
                },
                // 2026-11-09：激光雕刻机与 MOSS 软件的事件和语音链路无关，两种链路都显示
                { key: "builtin-events", modes: ["official", "builtin"], node: <BuiltinEvents builtin={builtin} active={activeTab === "records"} /> },
              ]}
            />
          </VoiceTabPanel>
        </section>
      </div>
    </VoiceDirtyProvider>
  );
}

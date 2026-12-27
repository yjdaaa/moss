import { listenWindowHidden } from "../../shared/lib/windowHidden.js";
import React, { useEffect, useMemo, useRef, useState } from "react";
import { JOB_WAKEUP_EVENT } from "../../api/client.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import { homeBaseUrlError, homeSavePermissionState, pickHomeAlias } from "../../shared/engrave/homeSettingsRules.js";
import { Group, Row, Switch, Warn } from "../../ui/index.js";
import VoiceHomeApprovalCard from "./VoiceHomeApprovalCard.jsx";
import { useVoiceLeaveGuard } from "../../shared/voice/voiceLeave.js";
import { useVoiceDirty } from "../../ui/VoiceLayout.jsx";

function notifyHomeStateChanged(action) {
  if (typeof window === "undefined" || typeof window.dispatchEvent !== "function") return;
  try {
    window.dispatchEvent(
      new CustomEvent(JOB_WAKEUP_EVENT, {
        detail: { reason: "home_settings", action, source: "voice-home-card" },
      }),
    );
  } catch {
    // 非浏览器环境忽略
  }
}

// NV15 stores inert settings and a separate local token, never connecting to
// HA or issuing control requests before the dedicated production gate.
const EMPTY = { enabled: false, base_url: "", entities: [] };
const parseMediaLines = (raw) => String(raw ?? "")
  .split(/\r?\n/)
  .filter((s) => s.trim())
  .map((s) => {
    const [id, media_type] = s.split("|");
    return { id: id?.trim() || "", media_type: media_type?.trim() || "" };
  });

const asForm = (settings) => ({
  ...EMPTY,
  ...(settings || {}),
  enabled: false,
  entities: Array.isArray(settings?.entities) ? settings.entities.map((entry) => {
    const media = Array.isArray(entry.media) ? entry.media : [];
    return {
      entity_id: String(entry.entity_id || ""),
      alias: String(entry.alias || ""),
      enabled: !!entry.enabled,
      policy: "ask",
      media,
      media_text: media.map((m) => `${m.id}|${m.media_type}`).join("\n"),
    };
  }) : [],
});

const DOMAIN_LABEL = {
  light: "灯",
  switch: "开关",
  climate: "空调 / 温控",
  lock: "门锁",
  alarm_control_panel: "报警器",
  cover: "窗帘 / 卷帘",
  media_player: "播放器",
};
const RISKY_DOMAINS = new Set(["lock", "alarm_control_panel"]);
const MAX_ENTITIES = 128;
const PICKER_PAGE = 100;
const settingsOf = (form, baseUrl) => ({
  enabled: false,
  base_url: baseUrl,
  entities: form.entities.map((entity) => ({
    entity_id: String(entity.entity_id || "").trim(),
    alias: String(entity.alias || "").trim(),
    enabled: !!entity.enabled,
    policy: "ask",
    media: entity.media || [],
  })),
});

// 勾选清单：数据来自用户点“连接并读取设备”那一次只读读取；勾选只改本页草稿，点“保存所选设备”才落盘。
function EntityPicker({ choices, selectedIds, disabled, full, onToggle }) {
  const [query, setQuery] = useState("");
  const [domain, setDomain] = useState("");
  const domains = useMemo(() => [...new Set(choices.map((item) => item.domain))], [choices]);
  const needle = query.trim().toLowerCase();
  const matched = useMemo(() => choices.filter((item) => (!domain || item.domain === domain)
    && (!needle || item.entity_id.toLowerCase().includes(needle) || item.name.toLowerCase().includes(needle))), [choices, domain, needle]);
  const shown = matched.slice(0, PICKER_PAGE);
  if (choices.length === 0) {
    return <p className="voice-muted" id="voice-home-picker-empty">Home Assistant 里没有读到可交给小智的设备（灯、开关、空调、门锁、窗帘、播放器等）。</p>;
  }
  return <div id="voice-home-picker">
    <div className="voice-form-actions">
      <input className="text-input" type="search" value={query} placeholder="搜索设备名称" aria-label="搜索设备"
        onChange={(event) => setQuery(event.target.value)} />
      <select className="select-input text-input" value={domain} aria-label="按类型筛选" onChange={(event) => setDomain(event.target.value)}>
        <option value="">全部类型</option>
        {domains.map((item) => <option key={item} value={item}>{DOMAIN_LABEL[item] || item}</option>)}
      </select>
    </div>
    <ul className="voice-home-picker-list" style={{ listStyle: "none", margin: "8px 0", padding: 0, maxHeight: 280, overflowY: "auto" }}>
      {shown.map((item) => {
        const checked = selectedIds.has(item.entity_id);
        return <li key={item.entity_id}>
          <label className="voice-check">
            <input type="checkbox" checked={checked} disabled={disabled || (!checked && full)}
              onChange={() => onToggle(item, !checked)} />
            <span>{item.name || item.entity_id}
              <small className="voice-muted"> · {DOMAIN_LABEL[item.domain] || item.domain} · {item.entity_id}{RISKY_DOMAINS.has(item.domain) ? " · 高风险，每次都要你批准" : ""}</small>
            </span>
          </label>
        </li>;
      })}
    </ul>
    <p className="voice-muted" role="status">
      共读到 {choices.length} 台{matched.length !== choices.length ? `，符合筛选 ${matched.length} 台` : ""}
      {matched.length > shown.length ? `；只显示前 ${shown.length} 台，请用搜索缩小范围` : ""}
      {full ? `；最多选 ${MAX_ENTITIES} 台` : ""}
    </p>
  </div>;
}

export function useHomeAssistant({ active = true }) {
  const [form, setForm] = useState(EMPTY);
  const [baselineForm, setBaselineForm] = useState(null);
  const [choices, setChoices] = useState(null);
  const [manualId, setManualId] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [revision, setRevision] = useState(null);
  const [credentialRevision, setCredentialRevision] = useState(null);
  const [recoveryOnly, setRecoveryOnly] = useState(false);
  const [credentialConfigured, setCredentialConfigured] = useState(false);
  const [voiceReadEnabled, setVoiceReadEnabled] = useState(false);
  const [voiceControlEnabled, setVoiceControlEnabled] = useState(false);
  const [portableBackup, setPortableBackup] = useState("");
  const [backupAudit, setBackupAudit] = useState(null);
  const [token, setToken] = useState("");
  const [discovery, setDiscovery] = useState(null);
  const [syncEnabled, setSyncEnabled] = useState(false);
  const [syncedAt, setSyncedAt] = useState(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    const clear = () => setToken("");
    const tray = listenWindowHidden(clear);
    const hide = () => { if (document.hidden) clear(); };
    document.addEventListener("visibilitychange", hide);
    return () => {
      tray.stop();
      document.removeEventListener("visibilitychange", hide);
    };
  }, []);
  const snapForm = (f) => JSON.stringify({
    base_url: String(f?.base_url || "").trim(),
    entities: (f?.entities || []).map((e) => ({
      entity_id: String(e.entity_id || "").trim(),
      alias: String(e.alias || "").trim(),
      enabled: Boolean(e.enabled),
      media: e.media || [],
    })),
  });
  const baselineSnap = useMemo(() => (baselineForm ? snapForm(baselineForm) : ""), [baselineForm]);
  const isDirty = loaded && ((Boolean(baselineSnap) && snapForm(form) !== baselineSnap) || Boolean(token.trim()));
  useVoiceDirty(isDirty);

  useEffect(() => {
    let alive = true;
    voiceApi.homeStatus().then((data) => {
      if (!alive) return;
      if (!Number.isSafeInteger(data.revision) || !data.settings) {
        setError(data.reason || "Home Assistant 配置无法安全读取");
        return;
      }
      const initial = asForm(data.settings);
      setForm(initial);
      setBaselineForm(initial);
      setRevision(data.revision);
      setCredentialRevision(data.credential_revision);
      setCredentialConfigured(!!data.key_configured);
      setRecoveryOnly(!!data.recovery_only);
      setVoiceReadEnabled(!!data.voice_read_enabled);
      setVoiceControlEnabled(!!data.voice_control_enabled);
      setDiscovery(null);
      setChoices(null);
      setSyncEnabled(false);
      setLoaded(true);
    }).catch((e) => {
      if (alive) setError(e?.message || "Home Assistant 离线配置状态读取失败");
    });
    return () => { alive = false; };
  }, []);

  const reload = async () => {
    setError("");
    setMessage("");
    try {
      const data = await voiceApi.homeStatus();
      if (!Number.isSafeInteger(data.revision) || !data.settings) throw new Error(data.reason || "配置不可读取");
      const next = asForm(data.settings);
      setForm(next);
      setBaselineForm(next);
      setRevision(data.revision);
      setCredentialRevision(data.credential_revision);
      setCredentialConfigured(!!data.key_configured);
      setRecoveryOnly(!!data.recovery_only);
      setVoiceReadEnabled(!!data.voice_read_enabled);
      setVoiceControlEnabled(!!data.voice_control_enabled);
      setDiscovery(null);
      setChoices(null);
      setSyncEnabled(false);
      setLoaded(true);
      setMessage("已重新加载最新白名单；请检查内容后再保存。");
    } catch (e) {
      setError(e?.message || "重新加载白名单失败");
    }
  };


  const exportPortable = async () => {
    setBusy(true); setError(""); setMessage("");
    try {
      const result = await voiceApi.homeBackupExport();
      if (result.credentials_included !== false || result.reenter_token_required !== true
        || typeof result.profile !== "string") throw new Error("安全备份响应不符合预期");
      setPortableBackup(result.profile);
      setMessage("已生成只包含已保存白名单的配置备份。令牌、设备授权和审批不会导出；请手动复制并妥善保管。");
    } catch (e) { setError(e?.message || "生成安全备份失败"); }
    finally { setBusy(false); }
  };
  const auditHistoricalBackup = async () => {
    setBusy(true); setError(""); setMessage(""); setBackupAudit(null);
    try {
      const result = await voiceApi.homeBackupAudit();
      if (result === null) return;
      if (!Number.isSafeInteger(result?.inspected_bytes) || result.inspected_bytes <= 0
        || !["suspected_legacy_credential", "encrypted_credential_material", "unknown_treat_as_sensitive"].includes(result.risk)
        || result.safe_to_share !== false) throw new Error("审计响应不符合安全要求");
      setBackupAudit(result);
    } catch (_e) { setError("审计失败：无法安全读取该文件，未修改历史备份"); }
    finally { setBusy(false); }
  };
  const restorePortable = async () => {
    if (!(await showConfirm("恢复会清除本机 Home Assistant 令牌、全部语音家居授权和待审批动作；白名单实体需重新勾选，恢复后必须重新输入令牌。确定继续？", { title: "恢复家居配置？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "恢复并撤销令牌" }))) return;
    setBusy(true);setError("");setMessage("");setSyncEnabled(false);setDiscovery(null);setChoices(null);
    try {
      if (!Number.isSafeInteger(revision) || !Number.isSafeInteger(credentialRevision))
        throw new Error("请重新加载白名单与令牌版本");
      const status=await voiceApi.homeBackupRestore({
        profile:portableBackup,expected_revision:revision,
        expected_credential_revision:credentialRevision,confirmed:true,
      });
      if (!Number.isSafeInteger(status.revision) || !Number.isSafeInteger(status.credential_revision))
        throw new Error("恢复已提交但状态读取失败，请重新加载");
      setRevision(status.revision);
      setCredentialRevision(status.credential_revision);
      setRecoveryOnly(false);
      setCredentialConfigured(false);
      setVoiceReadEnabled(false);
      setVoiceControlEnabled(false);
      setToken("");
      const restored = asForm(status.settings);
      setForm(restored);
      setBaselineForm(restored);
      setMessage("白名单配置已恢复为全部停用；旧令牌和全部家居授权已撤销。请重新输入令牌并逐项核对设备。");
      notifyHomeStateChanged("restore_backup");
    } catch (e) {
      setCredentialConfigured(false);
      setToken("");
      setError(e?.message || "恢复失败；凭据可能已经撤销，请重新加载");
    } finally { setBusy(false); }
  };
  const revokeToken = async () => {
    if (!(await showConfirm("将删除本机保存的 Home Assistant 令牌，已发出的家居审批失效，语音查询与控制权限一并关闭。不能恢复，需要重新填写令牌才能再用。", { title: "撤销令牌？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "撤销令牌" }))) return;
    await saveToken("clear");
  };
  // 写入或撤销令牌；成功返回新的凭据版本，失败抛错。令牌变化会撤销旧授权，所以同时清掉本页的授权显示。
  const writeToken = async (action, expectedRevision) => {
    if (!Number.isSafeInteger(expectedRevision)) throw new Error("请重新加载凭据状态");
    const input = { action, expected_revision: expectedRevision };
    if (action === "set") input.value = token.trim();
    const result = await voiceApi.homeTokenSave(input);
    if (!Number.isSafeInteger(result.credential_revision)) throw new Error("凭据保存回执无效");
    setRecoveryOnly(false);
    setCredentialRevision(result.credential_revision);
    setCredentialConfigured(!!result.key_configured);
    setVoiceReadEnabled(false);
    setVoiceControlEnabled(false);
    setChoices(null);
    setDiscovery(null);
    setToken("");
    notifyHomeStateChanged(action === "clear" ? "revoke_token" : "save_token");
    return result.credential_revision;
  };
  const saveToken = async (action) => {
    setBusy(true);
    setSyncEnabled(false);
    setError("");
    setMessage("");
    try {
      await writeToken(action, credentialRevision);
      setMessage(action === "clear" ? "Home Assistant 令牌已撤销，旧审批失效；查询与控制权限已一并关闭。" : "令牌已保存到独立凭据表（不会回显或写入普通配置）；需在下方开启查询或控制权限后才会生效。");
    } catch (e) {
      setToken("");
      setError(e?.code === "home_conflict" ? "凭据版本发生变化，请重新加载。" : e?.message || "令牌操作失败");
    } finally { setBusy(false); }
  };

  // 单一“连接”流程：令牌 → 地址 → 只读读取设备列表。只在用户点击时运行，令牌只经后端使用，页面拿不到。
  // 令牌或地址变了才会保存（保存会撤销旧授权，与原来分开保存时一致）；白名单只用上次已保存的内容，不夹带未保存的勾选。
  const connect = async () => {
    const url = form.base_url.trim();
    // 先在本地校验地址，再动令牌：写令牌会撤销旧授权，地址写错不能让用户白白丢授权
    const urlError = homeBaseUrlError(url);
    if (urlError) { setError(urlError); return; }
    if (!credentialConfigured && token.trim().length < 20) { setError("请先填写长期访问令牌（在 Home Assistant 个人资料页底部创建）。"); return; }
    if (token.trim() && token.trim().length < 20) { setError("令牌太短，请重新复制完整的长期访问令牌。"); return; }
    setBusy(true);
    setSyncEnabled(false);
    setError("");
    setMessage("");
    setChoices(null);
    setDiscovery(null);
    let nextPolicy = revision;
    let nextCredential = credentialRevision;
    try {
      if (!Number.isSafeInteger(nextPolicy)) throw new Error("缺少有效配置版本，请重新加载");
      if (token.trim()) nextCredential = await writeToken("set", nextCredential);
      if (url !== (baselineForm?.base_url || "")) {
        const saved = await voiceApi.homeSave({ settings: settingsOf(baselineForm || EMPTY, url), expected_revision: nextPolicy });
        if (!Number.isSafeInteger(saved.revision)) throw new Error("保存回执缺少有效版本");
        nextPolicy = saved.revision;
        setRevision(saved.revision);
        const savedForm = asForm(saved.settings);
        setBaselineForm(savedForm);
        const perms = homeSavePermissionState(saved);
        setVoiceReadEnabled(perms.voiceReadEnabled);
        setVoiceControlEnabled(perms.voiceControlEnabled);
        notifyHomeStateChanged("save_whitelist");
      }
      const listed = await voiceApi.homeListEntities();
      if (!Array.isArray(listed?.entities)) throw new Error("设备列表格式无效");
      if (listed.policy_revision !== nextPolicy || listed.credential_revision !== nextCredential) {
        throw new Error("读取期间配置已发生改变，请重新点击连接");
      }
      setChoices(listed.entities);
      setMessage(`已连接，读到 ${listed.entities.length} 台设备。勾选要交给小智的设备后，点“保存所选设备”。`);
    } catch (e) {
      setError(e?.code === "home_conflict" ? "配置已在其他窗口更新，请点“重新加载”后再连接。" : e?.message || "连接 Home Assistant 失败");
    } finally { setBusy(false); }
  };

  const toggleChoice = (item, checked) => setForm((current) => {
    const exists = current.entities.some((entity) => entity.entity_id === item.entity_id);
    if (!checked) {
      return { ...current, entities: current.entities.filter((entity) => entity.entity_id !== item.entity_id) };
    }
    if (exists || current.entities.length >= MAX_ENTITIES) return current;
    const taken = new Set(current.entities.map((entity) => entity.alias.trim().toLowerCase()));
    const alias = pickHomeAlias(item, taken);
    return {
      ...current,
      entities: [...current.entities, { entity_id: item.entity_id, alias, enabled: true, policy: "ask", media: [] }],
    };
  });

  const revokeReadAccess = async () => {
    if (!(await showConfirm("撤销后，小智不能再查询白名单里的设备状态。可以随时重新允许，不影响已保存的令牌和白名单。", { title: "撤销查询权限？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "撤销查询权限" }))) return;
    await consent(false);
  };
  const consent = async (enabled) => {
    setBusy(true);
    setError("");
    try {
      const state = await voiceApi.homeVoiceConsent({
        enabled, policy_revision: revision, credential_revision: credentialRevision,
      });
      setVoiceReadEnabled(!!state.voice_read_enabled);
      setMessage(enabled ? "已允许小智查询白名单里的设备状态；控制设备需另外开启“家居语音控制”。" : "已撤销小智的只读查询权限。");
      return true;
    } catch (e) {
      setVoiceReadEnabled(false);
      setError(e?.message || "Home Assistant 语音只读授权操作失败，请重新加载。");
      return false;
    } finally { setBusy(false); }
  };
  /// 允许查询的同时顺手做一次只读同步，省掉用户再点一次「同步」。
  const allowReadOnlyQuery = async () => {
    if (!(await consent(true))) return;
    if (credentialConfigured && form.base_url.trim()) await discover();
  };
  const controlConsent = async (enabled) => {
    if (enabled && !(await showConfirm("允许语音创建白名单家居控制审批？每次仍须在电脑批准。批准后会实际操作对应设备，包括门锁和报警器。", { title: "开启家居语音控制？", tone: "warning", confirmText: "开启" }))) return;
    setBusy(true);setError("");setMessage("");
    try {
      const result=await voiceApi.homeControlConsent({enabled,confirmed:true,policy_revision:revision,credential_revision:credentialRevision});
      setVoiceControlEnabled(!!result.voice_control_enabled);
      setMessage(enabled ? "已允许语音申请家居控制；每次都需独立桌面审批。" : "家居控制授权已撤销，旧审批无法执行。");
      notifyHomeStateChanged(enabled ? "enable_control" : "disable_control");
    } catch (e) {setError(e?.message || "控制授权操作失败，请重新加载。");}
    finally {setBusy(false);}
  };

  const discover = async () => {
    setBusy(true);
    setError("");
    setMessage("");
    setDiscovery(null);
    try {
      const result = await voiceApi.homeDiscover();
      if (!Array.isArray(result.entities)) throw new Error("发现响应格式无效");
      if (result.policy_revision !== revision || result.credential_revision !== credentialRevision) {
        throw new Error("查询期间配置已发生改变，请先重新加载");
      }
      setDiscovery(result.entities);
      setMessage("已完成只读同步。未修改白名单，也没有执行任何设备动作。");
    } catch (e) {
      setError(e?.message || "Home Assistant 只读查询失败");
    } finally {setBusy(false);}
  };

  // Opt-in, bounded read-only polling. No home control or auto-authorization.
  useEffect(() => {
    if (!active || !syncEnabled || !loaded || !credentialConfigured) return;
    let live = true;
    let inFlight = false;
    const refresh = async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const result = await voiceApi.homeDiscover();
        if (!live) return;
        if (!Array.isArray(result.entities) || result.policy_revision !== revision
          || result.credential_revision !== credentialRevision) {
          setSyncEnabled(false);
          setDiscovery(null);
          setError("配置或令牌已经改变，自动同步已停止；请重新加载白名单。");
          return;
        }
        setDiscovery(result.entities);
        setSyncedAt(new Date().toLocaleTimeString("zh-CN"));
        setError("");
      } catch (e) {
        if (!live) return;
        setDiscovery((old) => old?.map((entry) => ({
          ...entry, state: "unavailable", actions_available: [], attributes: {}, last_updated: "",
        })) ?? null);
        setError(e?.message || "Home Assistant 只读同步断线，当前状态已标记不可用。");
        if (e?.code === "home_unauthorized" || e?.code === "home_conflict") {
          setSyncEnabled(false);
        }
      } finally { inFlight = false; }
    };
    void refresh();
    const timer = setInterval(() => {
      if (!document.hidden) void refresh();
    }, 15_000);
    return () => { live = false; clearInterval(timer); };
  }, [active, syncEnabled, loaded, credentialConfigured, revision, credentialRevision]);

  const update = (index, patch) => setForm((current) => ({
    ...current,
    entities: current.entities.map((entity, i) => i === index ? { ...entity, ...patch } : entity),
  }));

  // 高级：读取不到时手动补一个设备 ID，走与勾选相同的路径；是否合规仍由后端保存时校验
  const addManual = () => {
    const id = manualId.trim();
    if (!/^[a-z_]+\.[A-Za-z0-9_-]+$/.test(id)) { setError("设备 ID 形如 light.desk（小写类型、点、名称）。"); return; }
    setError("");
    toggleChoice({ entity_id: id, name: "" }, true);
    setManualId("");
  };

  const remove = (index) => setForm((current) => ({
    ...current, entities: current.entities.filter((_, i) => i !== index),
  }));

  const save = async () => {
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const settings = settingsOf(form, form.base_url.trim());
      if (!Number.isSafeInteger(revision)) throw new Error("缺少有效配置版本，请重新加载");
      const result = await voiceApi.homeSave({ settings, expected_revision: revision });
      if (!Number.isSafeInteger(result.revision)) throw new Error("保存回执缺少有效版本");
      setRevision(result.revision);
      const savedForm = asForm(result.settings);
      setForm(savedForm);
      setBaselineForm(savedForm);
      const perms = homeSavePermissionState(result);
      setVoiceReadEnabled(perms.voiceReadEnabled);
      setVoiceControlEnabled(perms.voiceControlEnabled);
      setDiscovery(null);
      setSyncEnabled(false);
      setMessage("白名单已保存。白名单或令牌变化会撤销旧授权；继续使用前请重新确认。");
      notifyHomeStateChanged("save_whitelist");
    } catch (e) {
      setError(e?.code === "home_conflict" ? "白名单已在其他窗口更新。请点击重新加载，核对后再次保存。" : e?.message || "Home Assistant 白名单保存失败");
    } finally {
      setBusy(false);
    }
  };

  return {
    form, setForm, baselineForm, choices, manualId, setManualId, loaded, revision, recoveryOnly,
    credentialConfigured, voiceReadEnabled, voiceControlEnabled, portableBackup,
    setPortableBackup, backupAudit, token, setToken, discovery, syncEnabled, setSyncEnabled,
    syncedAt, busy, message, error, reload, exportPortable, auditHistoricalBackup,
    restorePortable, revokeToken, connect, toggleChoice, revokeReadAccess, allowReadOnlyQuery,
    controlConsent, discover, update, addManual, remove, save,
  };
}

export default function VoiceHomeCard({ active = true, section, go }) {
  const {
    form, setForm, baselineForm, choices, manualId, setManualId, loaded, revision, recoveryOnly,
    credentialConfigured, voiceReadEnabled, voiceControlEnabled, portableBackup,
    setPortableBackup, backupAudit, token, setToken, discovery, syncEnabled, setSyncEnabled,
    syncedAt, busy, message, error, reload, exportPortable, auditHistoricalBackup,
    restorePortable, revokeToken, connect, toggleChoice, revokeReadAccess, allowReadOnlyQuery,
    controlConsent, discover, update, addManual, remove, save,
  } = useHomeAssistant({ active});
  const previous = useRef(section);
  useVoiceLeaveGuard(busy && "正在处理家居设置，请稍等。", true);
  useEffect(() => {
    if (previous.current === section) return;
    previous.current = section;
    setToken("");
    setManualId("");
    setSyncEnabled(false);
    setPortableBackup("");
    if (baselineForm) setForm(baselineForm);
  }, [section, baselineForm, setToken, setManualId, setSyncEnabled, setPortableBackup, setForm]);
  const selectedIds = new Set(form.entities.map((entity) => entity.entity_id));
  const connected = credentialConfigured && Boolean(baselineForm?.base_url);
  if (section === "home") return <>
    <Group>
      <Row title="连接 Home Assistant" value={connected ? "已连接" : "未连接"} chevron onClick={() => go("home/connect")} />
      <Row title="交给小智的设备" value={form.entities.length + " 台"} chevron onClick={() => go("home/devices")} />
      <Row title="备份和恢复" chevron onClick={() => go("home/backup")} />
    </Group>
    {recoveryOnly && <Warn>旧令牌无法解密。请重新连接或恢复配置。查询和控制已禁用。</Warn>}
    <Group note="小智只能访问你选的设备。每次操作都要在这台电脑上批准，结果不明时不会自动重发。">
      <Row title="允许查询设备状态" trailing={<Switch label="允许查询设备状态" checked={voiceReadEnabled}
        disabled={!loaded || busy || recoveryOnly || !connected} onChange={(on) => on ? allowReadOnlyQuery() : revokeReadAccess()} />} />
      <Row title="允许语音控制" trailing={<Switch label="允许语音控制" checked={voiceControlEnabled}
        disabled={!loaded || busy || recoveryOnly || !connected} onChange={controlConsent} />} />
    </Group>
    {message && <p role="status">{message}</p>}
    {error && <Warn tone="error">{error}</Warn>}
    <Group id="home-approvals" label="等我同意的"><VoiceHomeApprovalCard active={active} /></Group>
  </>;
  return (
    <section className="voice-card" aria-label="Home Assistant 离线白名单">
      {(!section || section === "home/connect") && <>
      <h3>连接 Home Assistant</h3>
      <p>填好令牌和地址，点“连接并读取设备”，再勾选要交给小智的设备。语音控制需要你明确开启，每次动作仍须在本机批准。</p>
      {recoveryOnly && <p role="alert">检测到旧 HA 令牌密文无法由当前系统账户解密。设备查询和控制均已禁用。请先使用下方安全配置备份恢复（会撤销旧密文与授权），或重新设置长期访问令牌；不能继续使用旧审批。</p>}
      <div className="voice-form-group">
        <p role="status" id="voice-home-connection-state">{connected ? "已设置令牌和地址" : credentialConfigured ? "令牌已设置，还没填地址" : "还没连接"}</p>
        <label><span>长期访问令牌{credentialConfigured ? "（已设置；留空表示不更换）" : ""}</span>
          <input className="text-input" type="password" value={token} disabled={!loaded || busy} autoComplete="new-password"
            onChange={(event) => setToken(event.target.value)} placeholder={credentialConfigured ? "不更换就留空" : "粘贴长期访问令牌"} />
        </label>
        <label>
          <span>Home Assistant HTTPS 地址</span>
          <input className="text-input" value={form.base_url} disabled={!loaded || busy} autoComplete="off"
            placeholder="https://ha.example.test:8123/"
            onChange={(event) => setForm((current) => ({
              ...current, base_url: event.target.value,
            }))} />
        </label>
        <div className="voice-form-actions">
          <button type="button" className="btn btn-primary" id="voice-home-connect" disabled={!loaded || busy}
            onClick={connect}>{busy ? "正在连接…" : "连接并读取设备"}</button>
          {credentialConfigured && <button type="button" className="btn btn-ghost" disabled={!loaded || busy} onClick={revokeToken}>撤销令牌</button>}
        </div>
        <p className="voice-muted">令牌只保存在本机，不会回显。点连接才会读取一次设备列表（只读，不控制任何设备）；更换令牌或地址会撤销现有授权。</p>
      </div>
      {section && choices && <Row title="选择交给小智的设备" chevron onClick={() => go("home/devices")} />}
      </>}
      {message && <p role="status">{message}</p>}
      {error && <p role="alert">{error}</p>}
      {(!section || section === "home/devices") && <details className="voice-private-more" open={Boolean(section) || Boolean(choices) || form.entities.length > 0 || voiceControlEnabled}>
        <summary>选择设备并开启控制{form.entities.length ? `（已选 ${form.entities.length} 台）` : ""}</summary>
        <p>只允许所选设备；每次操作仍须在本机批准。请先用无害设备试用。</p>
        {choices
          ? <EntityPicker choices={choices} selectedIds={selectedIds} disabled={!loaded || busy}
            full={form.entities.length >= MAX_ENTITIES} onToggle={toggleChoice} />
          : <p className="voice-muted" id="voice-home-picker-hint">连接成功后，这里会列出 Home Assistant 里的设备供你勾选。</p>}
        {form.entities.length > 0 && <h4>已选设备</h4>}
        {form.entities.map((entity, index) => (
          <div className="voice-form-group" key={entity.entity_id}>
            <p><strong>{entity.entity_id}</strong></p>
            <label>
              <span>语音别名（对小智说这个名字）</span>
              <input className="text-input" value={entity.alias} disabled={!loaded || busy}
                placeholder="例如 书桌灯"
                onChange={(event) => update(index, { alias: event.target.value })} />
            </label>
            <label className="voice-check">
              <input type="checkbox" checked={entity.enabled} disabled={!loaded || busy}
                onChange={(event) => update(index, { enabled: event.target.checked })} />
              <span>允许小智使用这台设备（动作仍需逐次审批）</span>
            </label>
            {entity.entity_id.startsWith("media_player.") && <label>
              <span>本地音乐白名单，每行 library_ID|music 或 library_ID|playlist</span>
              <textarea
                className="text-input"
                value={entity.media_text ?? (entity.media || []).map((m) => `${m.id}|${m.media_type}`).join("\n")}
                disabled={!loaded || busy}
                onChange={(event) => {
                  const raw = event.target.value;
                  update(index, { media_text: raw, media: parseMediaLines(raw) });
                }}
              />
            </label>}
            <button type="button" className="btn btn-ghost" disabled={!loaded || busy}
              onClick={() => remove(index)}>移除该项</button>
          </div>
        ))}
        <div className="voice-form-actions">
          <button type="button" className="btn btn-primary" id="voice-home-save-entities" disabled={!loaded || busy}
            onClick={save}>{busy ? "正在保存…" : "保存所选设备"}</button>
          <button type="button" className="btn btn-ghost" disabled={busy} onClick={reload}>重新加载设备设置</button>
        </div>
        <details className="voice-private-more" id="voice-home-manual">
          <summary>高级：手动输入设备 ID</summary>
          <p className="voice-muted">读取不到想要的设备时，可以手动补一个，形如 light.desk。</p>
          <div className="voice-form-actions">
            <input className="text-input" value={manualId} disabled={!loaded || busy} placeholder="例如 light.desk"
              aria-label="设备 ID" onChange={(event) => setManualId(event.target.value)} />
            <button type="button" className="btn btn-ghost" disabled={!loaded || busy || !manualId.trim() || form.entities.length >= MAX_ENTITIES}
              onClick={addManual}>添加到已选设备</button>
          </div>
        </details>
        <p>更改设备或令牌会撤销旧审批；结果未知时不会自动重发。</p>
        <button type="button" className="btn btn-primary" disabled={!loaded || busy} onClick={() => controlConsent(!voiceControlEnabled)} id="voice-home-control-consent">
          {voiceControlEnabled ? "关闭家居语音控制" : "开启家居语音控制"}
        </button>
      </details>}
      {(!section || section === "home/backup") && <details className="voice-private-more" open={recoveryOnly || Boolean(section)}>
        <summary>备份与迁移</summary>
        <p>这里只导出已保存的 HTTPS 地址和白名单，不导出令牌、本机加密凭据、审批或设备授权；不要直接复制数据库文件当作凭据备份。</p>
        <div className="voice-form-actions">
          <button type="button" className="btn btn-ghost" disabled={!loaded || busy} onClick={exportPortable}>生成脱敏配置备份</button>
          <button type="button" className="btn btn-ghost" disabled={busy} onClick={auditHistoricalBackup}>选择历史备份文件并审计（只读）</button>
          <button type="button" className="btn btn-ghost" disabled={!loaded || busy || !portableBackup.trim() || portableBackup.length > 65536}
            onClick={restorePortable}>从粘贴的备份恢复（撤销旧令牌）</button>
        </div>
        {backupAudit && <p role="status">历史文件只读审计：{backupAudit.risk === "suspected_legacy_credential" ? "疑似包含旧访问令牌" : backupAudit.risk === "encrypted_credential_material" ? "包含凭据加密材料标记" : "无法确认安全，按敏感文件处理"}；读取 {backupAudit.inspected_bytes} 字节。请勿公开分享；若疑似泄漏应在 HA 服务端撤销并更换令牌。未读取或显示令牌内容。</p>}
        <label><span>配置备份 JSON（手动复制或粘贴，最多 64 KiB）</span>
          <textarea className="text-input" value={portableBackup} disabled={busy} rows={5} spellCheck={false}
            onChange={(event) => setPortableBackup(event.target.value)} />
        </label>
        <p>恢复后所有实体处于未选中状态，控制权限不自动启用，必须重新输入令牌并重新审批。</p>
      </details>}
      {(!section || section === "home/devices") && <details className="voice-private-more">
        <summary>只读查询与同步</summary>
        <p>只发送 GET 读取白名单设备的当前状态，不自动添加设备、不执行任何动作。</p>
        <p>小智查询家里状态：{voiceReadEnabled ? "已允许" : "未允许"}。该授权绑定当前白名单与令牌版本，任何变更都会使旧授权失效。</p>
        {voiceReadEnabled ? (
          <div className="voice-form-actions">
            <button type="button" className="btn btn-ghost" disabled={!loaded || busy || !credentialConfigured || !form.base_url.trim()}
              onClick={discover} id="voice-home-read-sync">重新同步设备状态</button>
            <button type="button" className="btn btn-ghost" disabled={!loaded || busy}
              onClick={revokeReadAccess} id="voice-home-read-revoke">撤销查询权限</button>
          </div>
        ) : (
          <button type="button" className="btn btn-ghost" disabled={!loaded || busy || !credentialConfigured || !form.base_url.trim()}
            onClick={allowReadOnlyQuery} id="voice-home-read-allow" title="允许后立即做一次只读同步">
            允许小智查询家里的状态（只读）
          </button>
        )}
        <label className="voice-check"><input type="checkbox" checked={syncEnabled} disabled={!loaded || busy || !credentialConfigured || !revision}
          onChange={(event) => setSyncEnabled(event.target.checked)} />
          <span>开启每 15 秒只读刷新（关闭窗口或改变授权后停止）</span>
        </label>
        {syncedAt && <p role="status">上次只读同步时间：{syncedAt}</p>}
        {Array.isArray(discovery) && <ul aria-label="Home Assistant 已选设备的同步状态">
          {discovery.map((entity) => <li key={entity.entity_id}>
            <strong>{entity.entity_id}</strong>：{entity.state}
            {entity.actions_available?.length ? " · 可用服务：" + entity.actions_available.join("、") : " · 无可用控制服务"}
          </li>)}
        </ul>}
      </details>}
    </section>
  );
}

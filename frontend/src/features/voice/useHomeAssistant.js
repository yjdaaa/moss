import { deviceName, needsConfirmation } from "./homePolicy.js";
import { useEffect, useMemo, useState } from "react";
import { listenWindowHidden } from "../../shared/lib/windowHidden.js";
import { JOB_WAKEUP_EVENT } from "../../api/client.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import { aliasLooksLikeEntityId, homeBaseUrlError, homeSavePermissionState, pickHomeAlias } from "../../shared/engrave/homeSettingsRules.js";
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

export const EMPTY_HOME = { enabled: false, base_url: "", entities: [] };
export const MAX_HOME_ENTITIES = 128;

export const parseMediaLines = (raw) => String(raw ?? "")
  .split(/\r?\n/)
  .filter((s) => s.trim())
  .map((s) => {
    const [id, media_type] = s.split("|");
    return { id: id?.trim() || "", media_type: media_type?.trim() || "" };
  });

const asForm = (settings) => ({
  ...EMPTY_HOME,
  ...(settings || {}),
  enabled: false,
  entities: Array.isArray(settings?.entities) ? settings.entities.map((entry) => {
    const media = Array.isArray(entry.media) ? entry.media : [];
    return {
      entity_id: String(entry.entity_id || ""),
      alias: String(entry.alias || ""),
      enabled: !!entry.enabled,
      policy: entry.direct_confirmed && entry.policy === "allow" ? "allow" : "ask",
      direct_confirmed: !!entry.direct_confirmed,
      media,
      media_text: media.map((m) => `${m.id}|${m.media_type}`).join("\n"),
    };
  }) : [],
});

const settingsOf = (form, baseUrl, baseline) => ({
  enabled: false,
  base_url: baseUrl,
  entities: form.entities.map((entity) => ({
    entity_id: String(entity.entity_id || "").trim(),
    alias: String(entity.alias || "").trim(),
    enabled: !!entity.enabled,
    // A device draft cannot restore a policy from another HA endpoint.
    policy: baseUrl === baseline?.base_url
      ? baseline.entities.find((saved) => saved.entity_id === entity.entity_id)?.policy ?? "ask"
      : "ask",
    media: entity.media || [],
  })),
});

export function useHomeAssistant({ active = true }) {
  const [form, setForm] = useState(EMPTY_HOME);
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
      if (result.credentials_included !== false || result.reenter_token_required !== true || typeof result.profile !== "string") {
        throw new Error("安全备份响应不符合预期");
      }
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
    } catch { setError("审计失败：无法安全读取该文件，未修改历史备份"); }
    finally { setBusy(false); }
  };

  const restorePortable = async () => {
    if (!(await showConfirm("恢复会清除本机 Home Assistant 令牌、全部语音家居授权和待审批动作；白名单实体需重新勾选，恢复后必须重新输入令牌。确定继续？", { title: "恢复家居配置？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "恢复并撤销令牌" }))) return;
    setBusy(true); setError(""); setMessage(""); setSyncEnabled(false); setDiscovery(null); setChoices(null);
    try {
      if (!Number.isSafeInteger(revision) || !Number.isSafeInteger(credentialRevision)) throw new Error("请重新加载白名单与令牌版本");
      const status = await voiceApi.homeBackupRestore({
        profile: portableBackup, expected_revision: revision, expected_credential_revision: credentialRevision, confirmed: true,
      });
      if (!Number.isSafeInteger(status.revision) || !Number.isSafeInteger(status.credential_revision)) throw new Error("恢复已提交但状态读取失败，请重新加载");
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
    setBusy(true); setSyncEnabled(false); setError(""); setMessage("");
    try {
      await writeToken(action, credentialRevision);
      setMessage(action === "clear" ? "Home Assistant 令牌已撤销，旧审批失效；查询与控制权限已一并关闭。" : "令牌已保存到独立凭据表（不会回显或写入普通配置）；需在下方开启查询或控制权限后才会生效。");
    } catch (e) {
      setToken("");
      setError(e?.code === "home_conflict" ? "凭据版本发生变化，请重新加载。" : e?.message || "令牌操作失败");
    } finally { setBusy(false); }
  };

  const revokeToken = async () => {
    if (!(await showConfirm("将删除本机保存的 Home Assistant 令牌，已发出的家居审批失效，语音查询与控制权限一并关闭。不能恢复，需要重新填写令牌才能再用。", { title: "撤销令牌？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "撤销令牌" }))) return;
    await saveToken("clear");
  };

  const connect = async () => {
    const url = form.base_url.trim();
    const urlError = homeBaseUrlError(url);
    if (urlError) { setError(urlError); return; }
    if (!credentialConfigured && token.trim().length < 20) { setError("请先填写长期访问令牌（在 Home Assistant 个人资料页底部创建）。"); return; }
    if (token.trim() && token.trim().length < 20) { setError("令牌太短，请重新复制完整的长期访问令牌。"); return; }
    setBusy(true); setSyncEnabled(false); setError(""); setMessage(""); setChoices(null); setDiscovery(null);
    let nextPolicy = revision;
    let nextCredential = credentialRevision;
    try {
      if (!Number.isSafeInteger(nextPolicy)) throw new Error("缺少有效配置版本，请重新加载");
      if (token.trim()) nextCredential = await writeToken("set", nextCredential);
      if (url !== (baselineForm?.base_url || "")) {
        const saved = await voiceApi.homeSave({ settings: settingsOf(baselineForm || EMPTY_HOME, url), expected_revision: nextPolicy });
        if (!Number.isSafeInteger(saved.revision)) throw new Error("保存回执缺少有效版本");
        nextPolicy = saved.revision;
        setRevision(saved.revision);
        setBaselineForm(asForm(saved.settings));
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

  const listDevices = async () => {
    if (choices || !credentialConfigured) return;
    setBusy(true); setError(""); setMessage("");
    try {
      const listed = await voiceApi.homeListEntities();
      if (!Array.isArray(listed.entities) || listed.policy_revision !== revision
        || listed.credential_revision !== credentialRevision) throw new Error("设备配置已改变，请重新加载");
      setChoices(listed.entities);
    } catch (e) { setError(e?.message || "读取设备列表失败"); }
    finally { setBusy(false); }
  };

  const setPolicy = async (devices, policy) => {
    const targets = devices.filter((item) => item.policy !== policy);
    if (busy || !targets.length) return;
    const confirmed = needsConfirmation(targets, policy);
    if (confirmed && !(await showConfirm(
      `小智听到就会执行，不再问你。涉及设备：${targets.map(deviceName).join("、")}。`,
      { title: "改为直接执行？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "改为直接执行" },
    ))) return;
    setBusy(true); setError(""); setMessage("");
    try {
      const result = await voiceApi.homeSave({
        entity_ids: targets.map((item) => item.entity_id), policy, confirmed,
        expected_revision: revision, expected_credential_revision: credentialRevision,
      });
      if (!Number.isSafeInteger(result.revision) || !result.settings
        || result.credential_revision !== credentialRevision) throw new Error("设备配置已改变，请重新加载");
      const saved = asForm(result.settings);
      setBaselineForm(saved);
      setRevision(result.revision);
      setForm((draft) => ({ ...draft, entities: draft.entities.map((item) => {
        const latest = saved.entities.find((entry) => entry.entity_id === item.entity_id);
        return latest ? { ...item, policy: latest.policy, direct_confirmed: latest.direct_confirmed } : item;
      }) }));
      setVoiceReadEnabled(!!result.voice_read_enabled);
      setVoiceControlEnabled(!!result.voice_control_enabled);
      setMessage("已更新执行方式，旧的待批准请求已失效。");
      notifyHomeStateChanged("policy");
    } catch (e) { setError(e?.message || "执行方式保存失败，请重新加载"); }
    finally { setBusy(false); }
  };

  const toggleChoice = (item, checked) => setForm((current) => {
    const exists = current.entities.some((entity) => entity.entity_id === item.entity_id);
    if (!checked) return { ...current, entities: current.entities.filter((entity) => entity.entity_id !== item.entity_id) };
    if (exists || current.entities.length >= MAX_HOME_ENTITIES) return current;
    const taken = new Set(current.entities.map((entity) => entity.alias.trim().toLowerCase()));
    const alias = pickHomeAlias(item, taken);
    return { ...current, entities: [...current.entities, { entity_id: item.entity_id, alias, enabled: true, policy: "ask", media: [] }] };
  });

  const consent = async (enabled) => {
    setBusy(true); setError("");
    try {
      const state = await voiceApi.homeVoiceConsent({ enabled, policy_revision: revision, credential_revision: credentialRevision });
      setVoiceReadEnabled(!!state.voice_read_enabled);
      setMessage(enabled ? "已允许小智查询白名单里的设备状态；控制设备需另外开启“家居语音控制”。" : "已撤销小智的只读查询权限。");
      return true;
    } catch (e) {
      setVoiceReadEnabled(false);
      setError(e?.message || "Home Assistant 语音只读授权操作失败，请重新加载。");
      return false;
    } finally { setBusy(false); }
  };

  const revokeReadAccess = async () => {
    if (!(await showConfirm("撤销后，小智不能再查询白名单里的设备状态。可以随时重新允许，不影响已保存的令牌和白名单。", { title: "撤销查询权限？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "撤销查询权限" }))) return;
    await consent(false);
  };

  const discover = async () => {
    setBusy(true); setError(""); setMessage(""); setDiscovery(null);
    try {
      const result = await voiceApi.homeDiscover();
      if (!Array.isArray(result.entities)) throw new Error("发现响应格式无效");
      if (result.policy_revision !== revision || result.credential_revision !== credentialRevision) {
        throw new Error("查询期间配置已发生改变，请先重新加载");
      }
      setDiscovery(result.entities);
      setMessage("已完成只读同步。未修改白名单，也没有执行任何设备动作。");
    } catch (e) { setError(e?.message || "Home Assistant 只读查询失败"); }
    finally { setBusy(false); }
  };

  const allowReadOnlyQuery = async () => {
    if (!(await consent(true))) return;
    if (credentialConfigured && form.base_url.trim()) await discover();
  };

  const controlConsent = async (enabled) => {
    if (enabled && !(await showConfirm("小智会按每台设备的设置实际操作设备。选了“直接执行”的设备不再问你，门锁、报警器和窗帘每次都要批准。", { title: "开启家居语音控制？", tone: "warning", confirmText: "开启" }))) return;
    setBusy(true); setError(""); setMessage("");
    try {
      const result = await voiceApi.homeControlConsent({ enabled, confirmed: true, policy_revision: revision, credential_revision: credentialRevision });
      setVoiceControlEnabled(!!result.voice_control_enabled);
      setMessage(enabled ? "已开启语音控制，按每台设备的设置执行。" : "家居控制授权已撤销，旧审批无法执行。");
      notifyHomeStateChanged(enabled ? "enable_control" : "disable_control");
    } catch (e) { setError(e?.message || "控制授权操作失败，请重新加载。"); }
    finally { setBusy(false); }
  };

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
        if (!Array.isArray(result.entities) || result.policy_revision !== revision || result.credential_revision !== credentialRevision) {
          setSyncEnabled(false); setDiscovery(null);
          setError("配置或令牌已经改变，自动同步已停止；请重新加载白名单。");
          return;
        }
        setDiscovery(result.entities);
        setSyncedAt(new Date().toLocaleTimeString("zh-CN"));
        setError("");
      } catch (e) {
        if (!live) return;
        setDiscovery((old) => old?.map((entry) => ({ ...entry, state: "unavailable", actions_available: [], attributes: {}, last_updated: "" })) ?? null);
        setError(e?.message || "Home Assistant 只读同步断线，当前状态已标记不可用。");
        if (e?.code === "home_unauthorized" || e?.code === "home_conflict") setSyncEnabled(false);
      } finally { inFlight = false; }
    };
    void refresh();
    const timer = setInterval(() => { if (!document.hidden) void refresh(); }, 15_000);
    return () => { live = false; clearInterval(timer); };
  }, [active, syncEnabled, loaded, credentialConfigured, revision, credentialRevision]);

  const update = (index, patch) => setForm((current) => ({
    ...current,
    entities: current.entities.map((entity, i) => (i === index ? { ...entity, ...patch } : entity)),
  }));

  const addManual = () => {
    const id = manualId.trim();
    if (id.length > 128 || !/^[a-z_]+\.[A-Za-z0-9_-]+$/.test(id)) { setError("设备 ID 形如 light.desk（小写类型、点、名称），最多 128 个字符。"); return; }
    if (!aliasLooksLikeEntityId(id)) { setError("暂不支持这种设备类型。请添加灯、开关和插座、空调、播放器、门锁、报警器或窗帘。"); return; }
    setError("");
    toggleChoice({ entity_id: id, name: "" }, true);
    setManualId("");
  };

  const remove = (index) => setForm((current) => ({
    ...current, entities: current.entities.filter((_, i) => i !== index),
  }));

  const save = async () => {
    setBusy(true); setError(""); setMessage("");
    try {
      const settings = settingsOf(form, form.base_url.trim(), baselineForm);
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
    } finally { setBusy(false); }
  };

  return {
    form, setForm, baselineForm, choices, manualId, setManualId, loaded, revision, recoveryOnly,
    credentialConfigured, voiceReadEnabled, voiceControlEnabled, portableBackup,
    setPortableBackup, backupAudit, token, setToken, discovery, syncEnabled, setSyncEnabled,
    syncedAt, busy, message, error, reload, exportPortable, auditHistoricalBackup,
    restorePortable, revokeToken, connect, toggleChoice, revokeReadAccess, allowReadOnlyQuery,
    controlConsent, discover, update, addManual, remove, save, setPolicy, listDevices, isDirty,
  };
}

import React, { useCallback, useEffect, useRef, useState } from "react";
import { Link2, Eye, EyeOff, Trash2 } from "lucide-react";
import { getJson, postJson } from "../api/client.js";
import { showAlert, showConfirm } from "../appDialog.js";
import { FoldHeader } from "./FoldHeader.jsx";
import { VoiceGroup, useVoiceSurfaceVisible } from "./VoiceLayout.jsx";
import {
  DEFAULT_JEV_DECISIONS_URL,
  DEFAULT_JEV_MODEL,
  canonicalLocalJevModel,
  formatCloudProfileLabel,
  isOpenRouterHttpsUrl,
  jevCloudProfiles,
  jevSettingsSummary,
} from "../voiceState.js";
import { voiceApi } from "../voiceApi.js";

/** 子内容卸载时回调一次（用来在卡片收起时清掉明文密钥）。 */
function ClearOnUnmount({ onUnmount, children }) {
  const ref = useRef(onUnmount);
  ref.current = onUnmount;
  useEffect(() => () => ref.current?.(), []);
  return children;
}

/**
 * OpenRouter · Jev 判断服务（加工反馈判断，`/api/jev`）的独立配置块。
 *
 * 入口规则（2026-11-26 用户决定，取代 r32 的“官方链路放偏好设置”）：
 * - 桌面端一律在「语音中心」配置：内置链路在“模型 → Jev”，官方链路在“服务”标签（`frame="voice"`）；
 * - 只有没有语音中心的网页 / 手机环境，才在右上角偏好设置里显示（`frame="settings"`）。
 *
 * `onBusyChange` 把保存 / 测试中的状态交给外层（偏好设置用它阻止保存中关闭弹窗）。
 */
export function JevSettingsSection({ frame = "settings", onBusyChange = null, onDraftChange = null, builtin = null }) {
  const [jevEnabled, setJevEnabled] = useState(false);
  const [savedJevEnabled, setSavedJevEnabled] = useState(false);
  const [jevModel, setJevModel] = useState(DEFAULT_JEV_MODEL);
  const [jevSource, setJevSource] = useState("");
  const [jevKeyOwner, setJevKeyOwner] = useState("");
  const [jevReason, setJevReason] = useState("");
  const [jevApiKeyInput, setJevApiKeyInput] = useState("");
  const [jevMaskedKey, setJevMaskedKey] = useState("");
  const [jevRevealedKey, setJevRevealedKey] = useState("");
  const [jevKeyVisible, setJevKeyVisible] = useState(false);
  const [savingJev, setSavingJev] = useState(false);
  const [testingJev, setTestingJev] = useState(false);
  const [jevSaveStatus, setJevSaveStatus] = useState("");
  const settingsFoldRef = useRef(null);
  const surfaceVisible = useVoiceSurfaceVisible();

  const applyJevStatus = useCallback((jev) => {
    setJevMaskedKey(jev.masked_key || "");
    if (typeof jev.model === "string" && jev.model.trim()) {
      setJevModel(jev.model.trim());
    }
    setJevSource(typeof jev.source === "string" ? jev.source : "");
    setJevKeyOwner(typeof jev.key_owner === "string" ? jev.key_owner : "");
    setJevReason(typeof jev.reason === "string" ? jev.reason : "");
  }, []);

  const busy = savingJev || testingJev;
  const jevDirty = jevEnabled !== savedJevEnabled || Boolean(jevApiKeyInput.trim());
  const mountedRef = useRef(true);
  const loadedRef = useRef(false);
  const dirtyRef = useRef(jevDirty);
  dirtyRef.current = jevDirty;
  const busyRef = useRef(busy);
  busyRef.current = busy;
  const wasVisibleRef = useRef(surfaceVisible);
  const refreshInFlightRef = useRef(false);
  const builtinJevSig = frame === "voice" && builtin?.status?.jev
    ? JSON.stringify([
        builtin.status.jev.active_id || "",
        Boolean(builtin.status.jev.key_set),
        Boolean(builtin.status.jev.feedback_ready),
        builtin.status.jev.feedback_model || "",
        builtin.status.jev.feedback_source || "",
        builtin.status.jev.feedback_reason || "",
        Boolean(builtin.status.jev.openrouter_llm_key_set),
      ])
    : "";
  const builtinJevSigRef = useRef(builtinJevSig);
  builtinJevSigRef.current = builtinJevSig;
  const lastSyncedJevSigRef = useRef(builtinJevSig);

  const refreshJevStatus = useCallback(async ({ initial = false } = {}) => {
    if (!initial && (refreshInFlightRef.current || busyRef.current)) return;
    refreshInFlightRef.current = true;
    try {
      const res = await getJson("/api/jev/status");
      if (!mountedRef.current) return;
      if (res.ok && res.data?.success) {
        const jev = res.data.result || {};
        const enabled = Boolean(jev.enabled);
        if (initial || !dirtyRef.current) {
          setJevEnabled(enabled);
          setSavedJevEnabled(enabled);
        }
        applyJevStatus(jev);
        loadedRef.current = true;
        lastSyncedJevSigRef.current = builtinJevSigRef.current;
      }
    } finally {
      refreshInFlightRef.current = false;
    }
  }, [applyJevStatus]);
  const refreshJevStatusRef = useRef(refreshJevStatus);
  refreshJevStatusRef.current = refreshJevStatus;

  useEffect(() => {
    mountedRef.current = true;
    void refreshJevStatus({ initial: true });
    return () => { mountedRef.current = false; };
  }, [refreshJevStatus]);

  // 语音中心常驻切回可见、builtin Jev 签名变化或窗口恢复可见时重拉 /api/jev/status（有未保存草稿时只刷新只读字段）
  useEffect(() => {
    if (!surfaceVisible) {
      wasVisibleRef.current = false;
      return undefined;
    }
    const justBecameVisible = !wasVisibleRef.current;
    wasVisibleRef.current = true;
    const sigChanged = Boolean(builtinJevSig) && builtinJevSig !== lastSyncedJevSigRef.current;
    if (loadedRef.current && (justBecameVisible || sigChanged)) {
      lastSyncedJevSigRef.current = builtinJevSig;
      void refreshJevStatusRef.current();
    }
    const onVisibility = () => {
      if (!document.hidden && loadedRef.current) {
        void refreshJevStatusRef.current();
      }
    };
    const canListenDoc = typeof document !== "undefined" && typeof document.addEventListener === "function";
    if (canListenDoc) document.addEventListener("visibilitychange", onVisibility);
    return () => {
      if (canListenDoc) document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [surfaceVisible, builtinJevSig]);

  useEffect(() => {
    onBusyChange?.(busy);
  }, [busy, onBusyChange]);

  const handleRevealJevKey = async () => {
    if (jevKeyVisible) {
      setJevKeyVisible(false);
      setJevRevealedKey("");
      return;
    }
    const res = await postJson("/api/jev/reveal");
    if (res.ok && res.data?.success) {
      setJevRevealedKey(res.data.result?.api_key || "");
      setJevKeyVisible(true);
    } else {
      showAlert(res.data?.result || "Jev API Key 尚未配置", { title: "无法查看 Jev API Key", tone: "warning" });
    }
  };

  const savedProfiles =
    frame === "voice"
      ? jevCloudProfiles(builtin?.status).filter((p) =>
          isOpenRouterHttpsUrl(p.url || DEFAULT_JEV_DECISIONS_URL),
        )
      : [];
  const activeJevId = builtin?.status?.jev?.active_id || savedProfiles[0]?.id || "";

  const saveJevSettings = async ({ silentSuccess = false } = {}) => {
    setSavingJev(true);
    setJevSaveStatus("");
    const trimmedKey = jevApiKeyInput.trim();
    const body = {
      jev_enabled: jevEnabled,
    };
    if (trimmedKey) body.jev_api_key = trimmedKey;
    try {
      const res = await postJson("/api/settings", body);
      if (res.ok && res.data?.success) {
        // n190：后端 /api/settings 已同事务同步当前生效 OpenRouter Jev 供应商密钥，前端只刷新内置状态，不覆写 model/本地 Jev
        if (frame === "voice" && builtin && trimmedKey) {
          try {
            const next = await voiceApi.builtinStatus();
            builtin.setStatus?.(next);
          } catch {
            // /api/settings 已落盘，内置状态下次拉取时同步
          }
        }
        setSavedJevEnabled(jevEnabled);
        setJevApiKeyInput("");
        setJevKeyVisible(false);
        setJevRevealedKey("");
        const status = await getJson("/api/jev/status");
        if (status.ok && status.data?.success) applyJevStatus(status.data.result || {});
        if (!silentSuccess) {
          setJevSaveStatus("已保存");
          setTimeout(() => setJevSaveStatus(""), 4000);
        }
        return true;
      }
      await showAlert(res.data?.result || "保存失败", { title: "Jev 设置保存失败", tone: "error" });
      return false;
    } catch (e) {
      await showAlert(`保存 Jev 设置网络异常: ${e.message}`, { title: "Jev 设置保存失败", tone: "error" });
      return false;
    } finally {
      setSavingJev(false);
    }
  };

  const handleSaveJev = async () => {
    await saveJevSettings({ silentSuccess: false });
  };

  const handleDeleteJevKey = async () => {
    if (savingJev || testingJev) return;
    setSavingJev(true);
    try {
      const confirmed = await showConfirm(
        "只删除 Jev 密钥，不会清空其他 Jev 设置、也不会删除供应商条目；删除后需重新输入密钥才能使用判断服务。",
        {
          title: "只删除 Jev 密钥",
          tone: "warning",
          danger: true,
          confirmText: "删除密钥",
        },
      );
      if (!confirmed) return;
      const res = await postJson("/api/settings", { jev_delete_api_key: true });
      if (res.ok && res.data?.success) {
        if (frame === "voice" && builtin) {
          try {
            const next = await voiceApi.builtinStatus();
            builtin.setStatus?.(next);
          } catch {
            // /api/settings 已删除密钥
          }
        }
        setJevApiKeyInput("");
        setJevMaskedKey("");
        setJevKeyVisible(false);
        setJevRevealedKey("");
        const status = await getJson("/api/jev/status");
        if (status.ok && status.data?.success) applyJevStatus(status.data.result || {});
        setJevSaveStatus("密钥已删除");
      } else {
        showAlert(res.data?.result || "删除失败", { title: "Jev API Key 删除失败", tone: "error" });
      }
    } finally {
      setSavingJev(false);
    }
  };

  const handleTestJev = async () => {
    // 存在尚未保存的 Jev 输入或开关改动时先走保存，保存失败如实提示并中止，不得静默测旧密钥
    const hasUnsavedJev = Boolean(jevApiKeyInput.trim()) || jevEnabled !== savedJevEnabled;
    if (hasUnsavedJev) {
      const savedOk = await saveJevSettings({ silentSuccess: true });
      if (!savedOk) return;
    }
    setTestingJev(true);
    setJevSaveStatus("");
    try {
      const res = await postJson("/api/jev/test");
      if (res.ok && res.data?.success) {
        setJevSaveStatus(hasUnsavedJev ? "已保存并连接正常" : "连接正常");
      } else {
        await showAlert(res.data?.result || "Jev 连接失败", { title: "Jev 连接测试失败", tone: "error" });
      }
    } catch (e) {
      await showAlert(`测试 Jev 网络异常: ${e.message}`, { title: "Jev 连接测试失败", tone: "error" });
    } finally {
      setTestingJev(false);
    }
  };

  const savedJevEnabledRef = useRef(false);
  savedJevEnabledRef.current = savedJevEnabled;
  const forgetPlaintext = useCallback(() => {
    setJevKeyVisible(false);
    setJevRevealedKey("");
    setJevApiKeyInput("");
    setJevEnabled(savedJevEnabledRef.current);
  }, []);

  useEffect(() => {
    onDraftChange?.(jevDirty);
    return () => onDraftChange?.(false);
  }, [jevDirty, onDraftChange]);

  useEffect(() => {
    if (frame !== "settings" || typeof MutationObserver === "undefined") return undefined;
    const header = settingsFoldRef.current?.querySelector(".ob-fold-toggle");
    if (!header) return undefined;
    const observer = new MutationObserver(() => {
      const state = header.getAttribute("data-open");
      if (state === "false") {
        setJevKeyVisible(false);
        setJevRevealedKey("");
      } else if (state === "true" && loadedRef.current) {
        void refreshJevStatusRef.current();
      }
    });
    observer.observe(header, { attributes: true, attributeFilter: ["data-open"] });
    return () => observer.disconnect();
  }, [frame]);

  const isLlmReuseKey =
    jevKeyOwner === "llm_reuse" || (!jevKeyOwner && jevSource === "openrouter_llm_reuse");
  const summary = jevSettingsSummary({
    enabled: jevEnabled,
    maskedKey: jevMaskedKey || (jevSource === "local_jev" ? "本地模型" : ""),
  });
  const prefix = frame === "voice" ? "voice-official-jev" : "settings-jev";

  const handleSwitchSavedJevProfile = async (profileId) => {
    if (!builtin || busy) return;
    setSavingJev(true);
    setJevSaveStatus("");
    try {
      const rawLocalModel = builtin?.status?.local?.settings?.jev_model || builtin?.status?.jev?.model || "";
      const activeLocal = canonicalLocalJevModel(rawLocalModel);
      const patch = activeLocal
        ? { jev_active_profile: profileId, jev_model: activeLocal }
        : { jev_active_profile: profileId };
      const next = await voiceApi.localSave(patch);
      builtin.setStatus?.(next);
      const status = await getJson("/api/jev/status");
      if (status.ok && status.data?.success) {
        applyJevStatus(status.data.result || {});
      }
      setJevKeyVisible(false);
      setJevRevealedKey("");
      setJevApiKeyInput("");
      setJevSaveStatus("已切换当前密钥");
    } catch (e) {
      await showAlert(e?.message || "切换失败", { title: "切换 Jev 供应商失败", tone: "error" });
    } finally {
      setSavingJev(false);
    }
  };

  const body = (
    <>
      <div className="settings-box-4">
        Jev 只帮助判断“太焦、太浅、切不透”等加工反馈，不直接控制激光机。
      </div>
      {savedProfiles.length > 1 && (
        <div className="voice-profile-bar" id={`${prefix}-profile-bar`} role="tablist" aria-label="已保存的 Jev 供应商">
          {savedProfiles.map((prof) => {
            const isCurrent = prof.id === activeJevId;
            return (
              <button
                type="button"
                role="tab"
                aria-selected={isCurrent}
                key={prof.id}
                className={`voice-profile-pill${isCurrent ? " is-selected is-current" : ""}`}
                disabled={busy}
                onClick={() => void handleSwitchSavedJevProfile(prof.id)}
              >
                <span>{formatCloudProfileLabel(prof, "jev")}</span>
                {isCurrent && <small className="voice-profile-badge">使用中</small>}
              </button>
            );
          })}
        </div>
      )}
      <label className="settings-label">
        <input type="checkbox" checked={jevEnabled} onChange={(e) => setJevEnabled(e.target.checked)} />
        <span>启用 Jev 判断</span>
      </label>
      <div className="settings-box-8">
        模型：{jevModel}
        {jevSource === "local_jev"
          ? "（本地 Jev）"
          : isLlmReuseKey
            ? "（来自对话大模型配置）"
            : ""}
      </div>
      {jevEnabled && jevReason && <div className="voice-hint voice-hint--warn">{jevReason}</div>}
      {isLlmReuseKey && (
        <div className="wb-hint" id={`${prefix}-llm-reuse-note`}>
          当前密钥来自对话大模型配置；如需单独覆盖，可在下方输入独立 OpenRouter API Key。
        </div>
      )}
      <div className="settings-row-4">
        <input
          type={jevKeyVisible ? "text" : "password"}
          value={jevKeyVisible ? jevRevealedKey : jevApiKeyInput}
          onChange={(e) => {
            if (jevKeyVisible) {
              setJevRevealedKey(e.target.value);
              setJevApiKeyInput(e.target.value);
            } else {
              setJevApiKeyInput(e.target.value);
            }
          }}
          className="text-input settings-field-2"
          placeholder={
            isLlmReuseKey
              ? "来自对话大模型配置（留空沿用，或输入独立 Key）"
              : (jevMaskedKey || "输入 OpenRouter API Key")
          }
          spellCheck="false"
          autoComplete="new-password"
          aria-label="Jev API Key"
        />
        {!isLlmReuseKey && (
          <>
            <button
              type="button"
              className="btn btn-ghost settings-btn-3"
              onClick={handleRevealJevKey}
              title={jevKeyVisible ? "隐藏 Jev API Key" : "查看 Jev API Key"}
              aria-label={jevKeyVisible ? "隐藏 Jev API Key" : "查看 Jev API Key"}
            >
              {jevKeyVisible ? <EyeOff size={15} /> : <Eye size={15} />}
            </button>
            <button
              type="button"
              className="btn btn-ghost settings-btn-4"
              onClick={handleDeleteJevKey}
              disabled={busy}
              title="删除 Jev API Key"
              aria-label="删除 Jev API Key"
            >
              <Trash2 size={15} />
            </button>
          </>
        )}
      </div>
      <div className="settings-row-5">
        <button
          type="button"
          className="btn btn-hud-primary settings-btn"
          onClick={handleSaveJev}
          disabled={savingJev || !jevDirty}
        >
          {savingJev ? "保存中..." : "保存 Jev 设置"}
        </button>
        <button
          type="button"
          id={`${prefix}-test`}
          className="btn btn-ghost settings-btn-5"
          onClick={handleTestJev}
          disabled={busy}
        >
          {savingJev ? "保存中..." : testingJev ? "测试中..." : "保存并测试"}
        </button>
        {jevSaveStatus && <span className="settings-text">{jevSaveStatus}</span>}
      </div>
    </>
  );

  if (frame === "voice") {
    return (
      // lazy：收起即卸载内容，卸载时隐藏查看过的明文密钥并清掉未保存的密钥输入（同偏好设置“关闭即重置”）
      <VoiceGroup id="official-jev" title="OpenRouter · Jev 判断服务" summary={summary} dirty={jevDirty} lazy unmountOnClose>
        <ClearOnUnmount onUnmount={forgetPlaintext}>{body}</ClearOnUnmount>
      </VoiceGroup>
    );
  }
  return (
    <div ref={settingsFoldRef} className="ob-fold settings-box-3" id="settings-jev">
      <FoldHeader variant="section" id="settings-jev" icon={Link2} title="OpenRouter · Jev 判断服务" summary={summary} defaultOpen={false} />
      {body}
    </div>
  );
}

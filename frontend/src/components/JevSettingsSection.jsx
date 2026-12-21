import React, { useCallback, useEffect, useRef, useState } from "react";
import { Link2, Trash2 } from "lucide-react";
import { getJson, postJson } from "../api/client.js";
import { showAlert, showConfirm } from "../appDialog.js";
import { FoldHeader } from "./FoldHeader.jsx";
import { VoiceGroup, useVoiceSurfaceVisible } from "./VoiceLayout.jsx";
import {
  DEFAULT_JEV_DECISIONS_URL,
  DEFAULT_JEV_MODEL,
  canonicalLocalJevModel,
  formatCloudProfileLabel,
  isOfficialCloudJevUrl,
  jevCloudProfiles,
  jevSettingsSummary,
} from "../voiceState.js";
import { voiceApi } from "../voiceApi.js";

function normalizeJevKeyTarget(raw) {
  return raw === "typesafe" ? "typesafe" : "openrouter";
}

function isJevKeyTargetConflict(res) {
  if (res?.status === 409) return true;
  const detail = res?.data?.detail;
  const code = detail?.error_code || detail?.code || res?.data?.error_code || res?.data?.code || "";
  return code === "jev_key_target_changed";
}

/** 子内容卸载时回调一次（用来在卡片收起时清掉未保存的草稿与密钥输入）。 */
function ClearOnUnmount({ onUnmount, children }) {
  const ref = useRef(onUnmount);
  ref.current = onUnmount;
  useEffect(() => () => ref.current?.(), []);
  return children;
}

/**
 * OpenRouter / TypeSafe · Jev 判断服务（加工反馈判断，`/api/jev`）的独立配置块。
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
  const [jevKeyTarget, setJevKeyTarget] = useState("openrouter");
  const [jevReason, setJevReason] = useState("");
  const [jevApiKeyInput, setJevApiKeyInput] = useState("");
  const [jevMaskedKey, setJevMaskedKey] = useState("");
  const [savingJev, setSavingJev] = useState(false);
  const [testingJev, setTestingJev] = useState(false);
  const [jevSaveStatus, setJevSaveStatus] = useState("");
  const settingsFoldRef = useRef(null);
  const lastKeyTargetRef = useRef("");
  const surfaceVisible = useVoiceSurfaceVisible();

  const applyJevStatus = useCallback((jev) => {
    const nextKeyTarget = normalizeJevKeyTarget(jev?.key_target);
    if (lastKeyTargetRef.current && lastKeyTargetRef.current !== nextKeyTarget) {
      setJevApiKeyInput("");
    }
    lastKeyTargetRef.current = nextKeyTarget;
    setJevKeyTarget(nextKeyTarget);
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

  const savedProfiles =
    frame === "voice"
      ? jevCloudProfiles(builtin?.status).filter((p) =>
          isOfficialCloudJevUrl(p.url || DEFAULT_JEV_DECISIONS_URL),
        )
      : [];
  const activeJevId = builtin?.status?.jev?.active_id || savedProfiles[0]?.id || "";
  const prevActiveJevIdRef = useRef(activeJevId);
  useEffect(() => {
    if (
      prevActiveJevIdRef.current &&
      activeJevId &&
      prevActiveJevIdRef.current !== activeJevId
    ) {
      setJevApiKeyInput("");
    }
    prevActiveJevIdRef.current = activeJevId;
  }, [activeJevId]);

  const isTypeSafeTarget = jevKeyTarget === "typesafe";
  const keyTargetValue = isTypeSafeTarget ? "typesafe" : "openrouter";
  const keyTargetLabel = isTypeSafeTarget ? "TypeSafe" : "OpenRouter";

  const saveJevSettings = async ({ silentSuccess = false } = {}) => {
    setSavingJev(true);
    setJevSaveStatus("");
    const trimmedKey = jevApiKeyInput.trim();
    const body = {
      jev_enabled: jevEnabled,
    };
    if (trimmedKey) {
      body.jev_api_key = trimmedKey;
      body.jev_api_key_target = keyTargetValue;
    }
    try {
      const res = await postJson("/api/settings", body);
      if (res.ok && res.data?.success) {
        // n190：后端 /api/settings 已同事务同步当前目标 Jev 供应商密钥，前端只刷新内置状态，不覆写 model/本地 Jev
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
        const status = await getJson("/api/jev/status");
        if (status.ok && status.data?.success) applyJevStatus(status.data.result || {});
        if (!silentSuccess) {
          setJevSaveStatus("已保存");
          setTimeout(() => setJevSaveStatus(""), 4000);
        }
        return true;
      }
      if (isJevKeyTargetConflict(res)) {
        setJevApiKeyInput("");
        const status = await getJson("/api/jev/status");
        if (status.ok && status.data?.success) applyJevStatus(status.data.result || {});
        await showAlert(
          res.data?.result || "密钥目标已变化，请刷新后再保存或删除",
          { title: "Jev 密钥目标已变化", tone: "warning" },
        );
        return false;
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
        `只删除 Jev 密钥（当前目标：${keyTargetLabel}），不会清空其他 Jev 设置、也不会删除供应商条目；删除后需重新输入密钥才能使用判断服务。`,
        {
          title: `只删除 ${keyTargetLabel} Jev 密钥`,
          tone: "warning",
          danger: true,
          confirmText: "删除密钥",
        },
      );
      if (!confirmed) return;
      const res = await postJson("/api/settings", {
        jev_delete_api_key: true,
        jev_api_key_target: keyTargetValue,
      });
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
        const status = await getJson("/api/jev/status");
        if (status.ok && status.data?.success) applyJevStatus(status.data.result || {});
        setJevSaveStatus("密钥已删除");
      } else if (isJevKeyTargetConflict(res)) {
        setJevApiKeyInput("");
        const status = await getJson("/api/jev/status");
        if (status.ok && status.data?.success) applyJevStatus(status.data.result || {});
        await showAlert(
          res.data?.result || "密钥目标已变化，请刷新后再保存或删除",
          { title: "Jev 密钥目标已变化", tone: "warning" },
        );
      } else {
        await showAlert(res.data?.result || "删除失败", { title: "Jev API Key 删除失败", tone: "error" });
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
  const resetDraft = useCallback(() => {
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
      if (header.getAttribute("data-open") === "true" && loadedRef.current) {
        void refreshJevStatusRef.current();
      }
    });
    observer.observe(header, { attributes: true, attributeFilter: ["data-open"] });
    return () => observer.disconnect();
  }, [frame]);

  const isLlmReuseKey =
    !isTypeSafeTarget &&
    (jevKeyOwner === "llm_reuse" || (!jevKeyOwner && jevSource === "openrouter_llm_reuse"));
  const summary = jevSettingsSummary({
    enabled: jevEnabled,
    maskedKey:
      jevMaskedKey ||
      (jevSource === "local_jev" || jevSource === "registry_local_gateway"
        ? "本地模型"
        : jevKeyOwner === "registry"
          ? "统一账号"
          : ""),
  });
  const sectionTitle = isTypeSafeTarget ? "TypeSafe · Jev 判断服务" : "OpenRouter · Jev 判断服务";
  const prefix = frame === "voice" ? "voice-official-jev" : "settings-jev";

  const handleSwitchSavedJevProfile = async (profileId) => {
    if (!builtin || busy) return;
    if (profileId !== activeJevId) {
      setJevApiKeyInput("");
    }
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
        {jevSource === "local_jev" || jevSource === "registry_local_gateway"
          ? "（本地 Jev）"
          : isTypeSafeTarget
            ? "（TypeSafe 官方直连）"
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
          type="password"
          value={jevApiKeyInput}
          onChange={(e) => setJevApiKeyInput(e.target.value)}
          className="text-input settings-field-2"
          placeholder={
            isLlmReuseKey
              ? "来自对话大模型配置（留空沿用，或输入独立 Key）"
              : jevMaskedKey || (isTypeSafeTarget ? "输入 TypeSafe API Key" : "输入 OpenRouter API Key")
          }
          spellCheck="false"
          autoComplete="new-password"
          aria-label="Jev API Key"
        />
        {!isLlmReuseKey && (
          <button
            type="button"
            className="btn btn-ghost settings-btn-4"
            onClick={handleDeleteJevKey}
            disabled={busy}
            title={`删除 ${keyTargetLabel} Jev API Key`}
            aria-label="删除 Jev API Key"
          >
            <Trash2 size={15} />
          </button>
        )}
      </div>
      <div className="settings-row-5">
        <button
          type="button"
          className="btn btn-hud-primary settings-btn"
          onClick={handleSaveJev}
          disabled={savingJev || !jevDirty}
          title={`保存开关与 ${keyTargetLabel} Jev 密钥`}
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
      // lazy：收起即卸载内容，卸载时清掉未保存的密钥输入与草稿（同偏好设置“关闭即重置”）
      <VoiceGroup id="official-jev" title={sectionTitle} summary={summary} dirty={jevDirty} lazy unmountOnClose>
        <ClearOnUnmount onUnmount={resetDraft}>{body}</ClearOnUnmount>
      </VoiceGroup>
    );
  }
  return (
    <div ref={settingsFoldRef} className="ob-fold settings-box-3" id="settings-jev">
      <FoldHeader variant="section" id="settings-jev" icon={Link2} title={sectionTitle} summary={summary} defaultOpen={false} />
      {body}
    </div>
  );
}

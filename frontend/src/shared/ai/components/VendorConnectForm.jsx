import React, { useEffect, useRef, useState } from "react";
import { ArrowLeft } from "lucide-react";
import { Button, Field, Warn } from "../../../ui/index.js";
import {
  AI_PROVIDER_PROTOCOLS,
  LOCAL_GATEWAY_PRESETS,
  aiProtocolInfo,
  aiProviderErrorMessage,
  createAiProvider,
  isRegistryConflict,
  localGatewayPresetInfo,
  protocolIsKeyless,
  protocolUsesStaticModelPresets,
  providerModelRefreshSummary,
  providerScopeMayHaveChanged,
  refreshAiProviderModels,
  validateCustomHttpsProviderUrl,
} from "../aiProviders.js";
import { analyzePastedProviderUrl, pickVendorDefaultBaseUrl } from "../aiCatalog.js";
import { refreshAiRegistry } from "../aiRegistryStore.js";
import { isTypeSafeHttpsUrl } from "../../voice/voiceState.js";
import { validateRawApiKey } from "./InlineKeyReplaceRow.jsx";
import { VendorMark } from "./VendorMark.jsx";
import { findCatalogVendor, resolveKeyInputPlaceholder } from "./slotConfigHelpers.js";
import "./aiModels.css";

const EMPTY_KEY_DRAFT = { value: "", target: null, dropped: false };

/** 选定厂商后的首次接入表单：填一次密钥，自动拉取模型列表或载入预设。 */
export function VendorConnectForm({
  selectedVendorId,
  slotId,
  isChatSlot,
  effectiveCatalog,
  revision,
  disabled,
  busy,
  initialDraft,
  onDirtyChange,
  onDiscard,
  onOpenVendorForm,
  onBack,
  onCreatedProvider,
}) {
  const [draftName, setDraftName] = useState(initialDraft.name);
  const [draftNameAuto, setDraftNameAuto] = useState(true);
  const [draftRegionId, setDraftRegionId] = useState(initialDraft.regionId);
  const [draftBaseUrl, setDraftBaseUrl] = useState(initialDraft.baseUrl);
  const [keyDraft, setKeyDraft] = useState(initialDraft.keyDraft);
  const [draftGatewayPreset, setDraftGatewayPreset] = useState(initialDraft.gatewayPreset);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState("");
  const keyInputRef = useRef(null);

  useEffect(() => {
    keyInputRef.current?.focus();
  }, [selectedVendorId]);

  const draftKey = keyDraft.value;
  const dirty = Boolean(draftKey) || draftName !== initialDraft.name || draftBaseUrl !== initialDraft.baseUrl
    || draftRegionId !== initialDraft.regionId || draftGatewayPreset !== initialDraft.gatewayPreset;
  useEffect(() => {
    onDirtyChange?.(dirty);
    return () => onDirtyChange?.(false);
  }, [dirty, onDirtyChange]);
  const vendor = findCatalogVendor(effectiveCatalog, selectedVendorId);
  const isCustomHttps = selectedVendorId === "custom_openai_compat";
  const protocol = vendor?.legacy_protocol || "openai_compat";
  const protoInfo = aiProtocolInfo(protocol) || AI_PROVIDER_PROTOCOLS[0];
  const isKeyless = protocolIsKeyless(protocol);
  const isLocal = Boolean(vendor?.is_local || protocol === "local_gateway" || protocol === "gpt_sovits");
  const allowsOptionalKey = Boolean(isKeyless || protoInfo.allowsOptionalKey);
  const regions = Array.isArray(vendor?.regions) ? vendor.regions : [];
  const visibleRegions = isChatSlot ? regions : regions.filter((r) => r.id !== "token_plan");

  const customUrlCheck = isCustomHttps ? validateCustomHttpsProviderUrl(draftBaseUrl, effectiveCatalog) : null;
  const localUrlCheck = isLocal && !isCustomHttps ? analyzePastedProviderUrl(effectiveCatalog, draftBaseUrl) : null;
  const urlValid = isCustomHttps
    ? Boolean(customUrlCheck?.ok)
    : isLocal
      ? Boolean(localUrlCheck?.ok)
      : Boolean(draftBaseUrl.trim());
  const urlError = isCustomHttps
    ? (customUrlCheck?.empty ? "" : customUrlCheck?.error || "")
    : isLocal
      ? (localUrlCheck?.empty ? "" : (!localUrlCheck?.ok ? localUrlCheck?.error || "" : ""))
      : "";

  const keyCheck = isKeyless
    ? { ok: true, empty: true, level: "", message: "" }
    : validateRawApiKey(draftKey, {
      vendorId: selectedVendorId,
      catalog: effectiveCatalog,
      affectedSlots: slotId ? [slotId] : [],
      optional: allowsOptionalKey && (protocol !== "local_gateway" || draftGatewayPreset !== "one_api"),
    });

  const usableBaseUrl = (rawUrl) => {
    if (isCustomHttps) return validateCustomHttpsProviderUrl(rawUrl, effectiveCatalog).baseUrl;
    if (!isLocal) return rawUrl.trim();
    const check = analyzePastedProviderUrl(effectiveCatalog, rawUrl);
    return check.ok ? check.base_url : "";
  };

  const settleKeyTarget = (rawUrl) => {
    const base_url = usableBaseUrl(rawUrl);
    if (!draftKey || !base_url) return true;
    const target = { protocol, base_url };
    if (keyDraft.target && providerScopeMayHaveChanged(keyDraft.target, target)) {
      setKeyDraft({ ...EMPTY_KEY_DRAFT, dropped: true });
      return false;
    }
    setKeyDraft({ ...keyDraft, target });
    return true;
  };

  const editKey = (value) => {
    const base_url = usableBaseUrl(draftBaseUrl);
    setKeyDraft({ value, target: value && base_url ? { protocol, base_url } : null, dropped: false });
  };

  const resolvedName = draftName.trim() || (() => {
    if (isCustomHttps && customUrlCheck?.ok) {
      try {
        return new URL(customUrlCheck.baseUrl).hostname;
      } catch {
        return "自定义中转";
      }
    }
    return vendor?.name || protoInfo.shortLabel || "新服务商";
  })();

  const canSubmit = !disabled && !busy && !submitting && urlValid && keyCheck.ok;
  const isStaticPresets = protocolUsesStaticModelPresets(protocol);

  const handleSaveAndFetch = async () => {
    if (!canSubmit || !settleKeyTarget(draftBaseUrl)) return;
    const finalBaseUrl = usableBaseUrl(draftBaseUrl);

    if (protocol === "typesafe" && !isTypeSafeHttpsUrl(finalBaseUrl)) {
      const expectedTypesafeUrl = pickVendorDefaultBaseUrl(vendor, "default") || aiProtocolInfo("typesafe")?.defaultBaseUrl || "";
      setSubmitError(`TypeSafe 官方直连地址须为 ${expectedTypesafeUrl}`);
      return;
    }

    const trimmedKey = isKeyless ? "" : draftKey.trim();
    const keyReq = isKeyless
      ? "optional"
      : allowsOptionalKey
        ? (trimmedKey ? (draftGatewayPreset === "one_api" ? "required" : "optional") : "optional")
        : "required";
    if (keyReq === "required" && !trimmedKey) {
      setSubmitError("请先填写 API Key");
      return;
    }

    setSubmitting(true);
    setSubmitError("");
    try {
      const res = await createAiProvider({
        name: resolvedName,
        protocol,
        gateway_preset: protocol === "local_gateway" ? (draftGatewayPreset || "custom_loopback") : null,
        enabled: true,
        base_url: finalBaseUrl,
        key_requirement: keyReq,
        api_key: trimmedKey || null,
        vendor_id: selectedVendorId,
        ...(draftRegionId ? { region_id: draftRegionId } : {}),
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        if (isRegistryConflict(res)) {
          await refreshAiRegistry({ silent: true });
          setSubmitError("配置已在其他位置更新，已自动刷新最新状态，请再点一次保存。");
          return;
        }
        setSubmitError(aiProviderErrorMessage(res));
        return;
      }
      setKeyDraft(EMPTY_KEY_DRAFT);
      const created = res.data?.result?.data || null;
      let refreshRes = null;
      let note = `已接入「${resolvedName}」`;
      if (created?.id) {
        refreshRes = await refreshAiProviderModels(created.id);
        if (refreshRes?.ok && refreshRes?.data?.success) {
          note = `已接入「${resolvedName}」，${providerModelRefreshSummary(protocol, refreshRes.data.result)}`;
        } else {
          note = `已接入「${resolvedName}」，但拉取模型列表失败（${aiProviderErrorMessage(refreshRes)}），可稍后点刷新或手填模型 ID`;
        }
      }
      await onCreatedProvider?.(created, res, refreshRes, note);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="m-ai-connect-form" data-connect-vendor={selectedVendorId}>
      <div className="m-ai-connect-head">
        <VendorMark vendorId={selectedVendorId} size="lg" />
        <div className="m-ai-connect-title">
          <strong>接入 {isCustomHttps ? "自定义 HTTPS 兼容地址" : (vendor?.name || selectedVendorId)}</strong>
          <span>填一次密钥，语音中心、画板和加工反馈都能直接选</span>
        </div>
        <Button
          variant="ghost"
          size="sm"
          icon={<ArrowLeft size={13} aria-hidden="true" />}
          disabled={submitting}
          onClick={() => onDiscard ? onDiscard(onBack) : onBack()}
        >
          返回
        </Button>
      </div>

      <div className="m-ai-connect-fields">
        {visibleRegions.length > 1 ? (
          <label className="m-ai-field-label">
            <span>接入区域</span>
            <select
              className="m-ai-select"
              value={draftRegionId}
              disabled={disabled || submitting}
              onChange={(e) => {
                const nextRegion = e.target.value;
                setDraftRegionId(nextRegion);
                const nextUrl = pickVendorDefaultBaseUrl(vendor, nextRegion);
                if (nextUrl) {
                  setDraftBaseUrl(nextUrl);
                  settleKeyTarget(nextUrl);
                }
              }}
            >
              {visibleRegions.map((r) => (
                <option key={r.id} value={r.id}>{r.label}</option>
              ))}
            </select>
          </label>
        ) : null}

        {isCustomHttps || isLocal ? (
          <Field
            type="text"
            label={isCustomHttps ? "接口地址（公网 HTTPS）" : "本机服务地址"}
            inputClassName="m-mono"
            value={draftBaseUrl}
            disabled={disabled || submitting}
            placeholder={isCustomHttps ? "https://api.example.com/v1" : protoInfo.defaultBaseUrl}
            error={urlError || null}
            onBlur={() => settleKeyTarget(draftBaseUrl)}
            onChange={(val) => {
              setDraftBaseUrl(val);
              if (isCustomHttps && draftNameAuto) {
                try {
                  const host = new URL(val.trim()).hostname;
                  if (host) setDraftName(host);
                } catch {
                  // 输入未完整时不改名
                }
              }
            }}
          />
        ) : null}

        {isCustomHttps && customUrlCheck?.dashscopeSuggestion ? (
          <Warn
            tone="warn"
            action={(
              <Button
                variant="sec"
                size="sm"
                disabled={submitting}
                onClick={() => onOpenVendorForm("dashscope", {
                  prefillKey: draftKey,
                  prefillUrl: customUrlCheck.dashscopeSuggestion.suggestedBaseUrl,
                })}
              >
                切换为阿里云百炼
              </Button>
            )}
          >
            {customUrlCheck.dashscopeSuggestion.message}
          </Warn>
        ) : null}

        {protocol === "local_gateway" ? (
          <label className="m-ai-field-label">
            <span>网关类型</span>
            <select
              className="m-ai-select"
              value={draftGatewayPreset}
              disabled={disabled || submitting}
              onChange={(e) => {
                const nextPreset = e.target.value;
                setDraftGatewayPreset(nextPreset);
                const info = localGatewayPresetInfo(nextPreset);
                if (info?.defaultBaseUrl) {
                  setDraftBaseUrl(info.defaultBaseUrl);
                  settleKeyTarget(info.defaultBaseUrl);
                }
              }}
            >
              {LOCAL_GATEWAY_PRESETS.map((g) => (
                <option key={g.id} value={g.id}>{g.label}</option>
              ))}
            </select>
          </label>
        ) : null}

        <Field
          type="text"
          label="显示名称"
          value={draftName}
          disabled={disabled || submitting}
          placeholder={vendor?.name || "给这个服务商起个名字"}
          onChange={(val) => {
            setDraftName(val);
            setDraftNameAuto(false);
          }}
        />

        {!isKeyless ? (
          <div className="m-ai-field-label">
            <span>{allowsOptionalKey ? "API Key / 令牌（本机免密可留空）" : "API Key"}</span>
            <div className="m-ai-key-submit-row">
              <Field
                ref={keyInputRef}
                type="password"
                data-key-input="true"
                autoComplete="new-password"
                spellCheck={false}
                value={draftKey}
                disabled={disabled || submitting}
                placeholder={resolveKeyInputPlaceholder(vendor, protoInfo, draftRegionId)}
                onChange={editKey}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && canSubmit) {
                    e.preventDefault();
                    void handleSaveAndFetch();
                  }
                }}
              />
              <Button
                variant="pri"
                size="sm"
                busy={submitting}
                disabled={!canSubmit}
                onClick={() => void handleSaveAndFetch()}
              >
                {submitting
                  ? (isStaticPresets ? "正在载入…" : "保存并拉取中…")
                  : (isStaticPresets ? "保存并载入预设" : "保存并拉取列表")}
              </Button>
            </div>
          </div>
        ) : (
          <div className="m-ai-inline-row">
            <Button
              variant="pri"
              size="sm"
              busy={submitting}
              disabled={!canSubmit}
              onClick={() => void handleSaveAndFetch()}
            >
              保存并载入预设
            </Button>
          </div>
        )}

        {keyDraft.dropped ? (
          <p className="m-ai-note is-warn" role="alert">服务地址换了，刚才填的密钥不会带过去，请重新填写。</p>
        ) : null}
        {keyCheck.message ? (
          <p className={`m-ai-note${keyCheck.level === "warn" ? " is-warn" : keyCheck.level === "ok" ? " is-ok" : ""}`} role="status">
            {keyCheck.message}
          </p>
        ) : (
          <p className="m-ai-note">
            {isStaticPresets
              ? "保存后读取内置预设模型，不自动发网络请求。"
              : "仅加密保存在本机；保存后发 1 次免费只读请求获取模型列表。"}
          </p>
        )}
        {submitError ? <p className="m-ai-note is-warn" role="alert">{submitError}</p> : null}
      </div>
    </div>
  );
}

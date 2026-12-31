import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import { Field, LinkButton } from "../../../ui/index.js";
import {
  aiProtocolInfo,
  aiProviderErrorMessage,
  allowedProtocolsForSlot,
  createAiProvider,
  dashscopeTokenPlanKeyError,
  isDashscopeTokenPlanKey,
  isProviderAllowedForSlot,
  isRegistryConflict,
  providerUsedSlots,
  refreshAiProviderModels,
  resolveProviderVendorId,
  slotDisplayName,
  slotRequiredCapability,
} from "../aiProviders.js";
import {
  FALLBACK_AI_CATALOG,
  analyzePastedProviderUrl,
  pickVendorDefaultBaseUrl,
  suggestVendorsByKeyPrefix,
  vendorsForSlot,
} from "../aiCatalog.js";
import { openKeyManagerDrawer, refreshAiRegistry } from "../aiRegistryStore.js";
import { VendorMark } from "./VendorMark.jsx";
import { VendorConnectForm } from "./VendorConnectForm.jsx";
import {
  VENDOR_SEARCH_ALIASES,
  capabilityActionLabel,
  findCatalogVendor,
} from "./slotConfigHelpers.js";
import "./aiModels.css";

const cardNames = {
  magpie: "Magpie 本机",
  ollama: "Ollama 本机",
  one_api: "One API / New API",
  gemini: "Google Gemini",
  edge_tts: "微软 Edge 朗读",
  doubao: "豆包流式语音",
  gpt_sovits: "GPT-SoVITS / IndexTTS",
};

/** 选厂商分组搜索 + 首次接入一行表单（供 InlineSlotConfigurator 与 KeyManagerDrawer 共享）。 */
export function VendorConnectFlow({
  slotId = "",
  catalog,
  snapshot,
  providers = [],
  disabled = false,
  busy = false,
  onSelectExisting,
  onCreatedProvider,
  onOpenKeyManager,
  onDirtyChange,
  onDiscard,
  onFormActiveChange,
  showFooterLink = false,
}) {
  const [query, setQuery] = useState("");
  const [formState, setFormState] = useState(null);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState("");
  const searchInputRef = useRef(null);

  const effectiveCatalog = catalog || FALLBACK_AI_CATALOG;
  const revision = Number.isSafeInteger(snapshot?.registry_revision) ? snapshot.registry_revision : 0;
  const isChatSlot = !slotId || slotId === "voice_llm" || slotId === "draw_text";

  useEffect(() => {
    if (!formState) searchInputRef.current?.focus();
  }, [formState]);
  useEffect(() => {
    onFormActiveChange?.(Boolean(formState));
    return () => onFormActiveChange?.(false);
  }, [formState, onFormActiveChange]);

  const slotAllowedProtocols = useMemo(
    () => (slotId ? new Set(allowedProtocolsForSlot(slotId, effectiveCatalog)) : null),
    [slotId, effectiveCatalog],
  );
  const allCatalogManagedVendors = useMemo(
    () => (Array.isArray(effectiveCatalog.vendors) ? effectiveCatalog.vendors.filter((v) => v && v.legacy_protocol != null) : []),
    [effectiveCatalog],
  );
  const slotEligibleVendors = useMemo(
    () => (slotId ? vendorsForSlot(effectiveCatalog, slotId).filter((v) => v && v.legacy_protocol != null) : allCatalogManagedVendors),
    [slotId, effectiveCatalog, allCatalogManagedVendors],
  );
  const excludedCloudVendors = useMemo(() => {
    if (!slotId) return [];
    const allowedIds = new Set(slotEligibleVendors.map((v) => v.id));
    return allCatalogManagedVendors.filter((v) => !allowedIds.has(v.id) && !v.is_local && v.id !== "custom_openai_compat");
  }, [slotId, slotEligibleVendors, allCatalogManagedVendors]);

  const trimmedQuery = query.trim();
  const keyGuessVendors = useMemo(
    () => (trimmedQuery ? suggestVendorsByKeyPrefix(effectiveCatalog, trimmedQuery).filter((v) => v?.legacy_protocol != null) : []),
    [effectiveCatalog, trimmedQuery],
  );
  const urlAnalysis = useMemo(
    () => (trimmedQuery && /^(https?|wss?):\/\//i.test(trimmedQuery) ? analyzePastedProviderUrl(effectiveCatalog, trimmedQuery) : null),
    [effectiveCatalog, trimmedQuery],
  );

  const isKeyPasteQuery = keyGuessVendors.length === 1;
  useEffect(() => {
    if (formState || !onDirtyChange) return;
    onDirtyChange(isKeyPasteQuery);
    return () => onDirtyChange(false);
  }, [isKeyPasteQuery, formState, onDirtyChange]);
  const keyPasteVendor = isKeyPasteQuery ? keyGuessVendors[0] : null;
  const keyPasteUnsupportedForSlot = Boolean(keyPasteVendor && slotId && !slotEligibleVendors.some((v) => v.id === keyPasteVendor.id));
  const keyPasteTokenPlanErr = slotId ? dashscopeTokenPlanKeyError(trimmedQuery, slotId) : "";

  const matchesSearch = useCallback((vendor, extraText = "") => {
    if (!trimmedQuery) return true;
    if (urlAnalysis?.ok && urlAnalysis.vendor_id) return vendor.id === urlAnalysis.vendor_id;
    if (isKeyPasteQuery && keyPasteVendor) return vendor.id === keyPasteVendor.id;
    const q = trimmedQuery.toLowerCase();
    return `${vendor.id} ${vendor.name} ${VENDOR_SEARCH_ALIASES[vendor.id] || ""} ${extraText}`.toLowerCase().includes(q);
  }, [trimmedQuery, urlAnalysis, isKeyPasteQuery, keyPasteVendor]);

  const existingReadyProviders = useMemo(() => {
    if (!slotId) return [];
    return providers.filter((p) => {
      if (!p || !isProviderAllowedForSlot(slotId, p, effectiveCatalog)) return false;
      if (!p.has_key && p.key_requirement !== "optional") return false;
      const vid = resolveProviderVendorId(p, effectiveCatalog);
      return matchesSearch(findCatalogVendor(effectiveCatalog, vid) || { id: vid, name: p.name }, p.name);
    });
  }, [slotId, providers, effectiveCatalog, matchesSearch]);

  const existingVendorIds = useMemo(
    () => new Set(existingReadyProviders.map((p) => resolveProviderVendorId(p, effectiveCatalog))),
    [existingReadyProviders, effectiveCatalog],
  );
  const localOrKeylessVendors = useMemo(
    () => slotEligibleVendors.filter((v) => (v.is_local || v.key_shape === "none") && v.id !== "custom_openai_compat" && matchesSearch(v)),
    [slotEligibleVendors, matchesSearch],
  );
  const otherCloudVendors = useMemo(
    () => slotEligibleVendors.filter(
      (v) => !v.is_local && v.key_shape !== "none" && v.id !== "custom_openai_compat"
        && (!slotId || !existingVendorIds.has(v.id) || isKeyPasteQuery) && matchesSearch(v),
    ),
    [slotEligibleVendors, slotId, existingVendorIds, isKeyPasteQuery, matchesSearch],
  );
  const allowCustomHttps = !slotAllowedProtocols || slotAllowedProtocols.has("openai_compat");

  const openVendorForm = (vendorId, { prefillKey = "", prefillUrl = "", prefillRegion = "" } = {}) => {
    const v = findCatalogVendor(effectiveCatalog, vendorId);
    const regions = Array.isArray(v?.regions) ? v.regions : [];
    const usableRegions = isChatSlot ? regions : regions.filter((r) => r.id !== "token_plan");
    const preferredRegion = prefillRegion
      || (vendorId === "dashscope" && isChatSlot && isDashscopeTokenPlanKey(prefillKey) ? "token_plan" : "")
      || usableRegions[0]?.id
      || regions[0]?.id
      || "";
    const defaultUrl = prefillUrl || (v ? pickVendorDefaultBaseUrl(v, preferredRegion) : "");
    setSubmitError("");
    setQuery("");
    setFormState({
      vendorId,
      nonce: Date.now(),
      draft: {
        name: vendorId === "custom_openai_compat" ? "" : (v?.name || ""),
        regionId: preferredRegion,
        baseUrl: defaultUrl,
        keyDraft: {
          value: prefillKey,
          target: prefillKey && prefillUrl ? { protocol: v.legacy_protocol, base_url: defaultUrl } : null,
          dropped: false,
        },
        gatewayPreset: v?.gateway_preset || "custom_loopback",
      },
    });
  };

  const handleQuickVendorClick = async (vendor) => {
    if (disabled || busy || submitting) return;
    if (vendor.id === "edge_tts" && !slotId) { openVendorForm(vendor.id); return; }
    if (vendor.id === "edge_tts" && slotId) {
      const existing = providers.find((p) => p.protocol === "edge_tts");
      if (existing) { onSelectExisting?.(existing); return; }
      setSubmitting(true);
      setSubmitError("");
      try {
        const res = await createAiProvider({
          name: vendor.name || "微软 Edge 在线朗读",
          protocol: "edge_tts",
          vendor_id: "edge_tts",
          region_id: "default",
          gateway_preset: null,
          enabled: true,
          base_url: pickVendorDefaultBaseUrl(vendor, "default") || aiProtocolInfo("edge_tts").defaultBaseUrl,
          key_requirement: "optional",
          api_key: null,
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
        const created = res.data?.result?.data || null;
        if (created?.id) {
          const refRes = await refreshAiProviderModels(created.id);
          await onCreatedProvider?.(created, res, refRes, "已接入微软 Edge 在线朗读（免密钥，读取内置预设）");
        }
      } finally {
        setSubmitting(false);
      }
      return;
    }

    openVendorForm(vendor.id, {
      prefillKey: isKeyPasteQuery && keyPasteVendor?.id === vendor.id ? trimmedQuery : "",
      prefillUrl: urlAnalysis?.ok && urlAnalysis.vendor_id === vendor.id ? urlAnalysis.base_url : "",
      prefillRegion: urlAnalysis?.ok && urlAnalysis.vendor_id === vendor.id ? (urlAnalysis.region_id || "") : "",
    });
  };

  if (formState) {
    return (
      <VendorConnectForm
        key={`${formState.vendorId}-${formState.nonce}`}
        selectedVendorId={formState.vendorId}
        slotId={slotId}
        isChatSlot={isChatSlot}
        effectiveCatalog={effectiveCatalog}
        revision={revision}
        disabled={disabled}
        busy={busy}
        initialDraft={formState.draft}
        onDirtyChange={onDirtyChange}
        onDiscard={onDiscard}
        onOpenVendorForm={openVendorForm}
        onBack={() => { setFormState(null); setSubmitError(""); }}
        onCreatedProvider={async (created, createRes, refreshRes, note) => {
          setFormState(null);
          setQuery("");
          await onCreatedProvider?.(created, createRes, refreshRes, note);
        }}
      />
    );
  }

  const needCapName = capabilityActionLabel(slotId ? slotRequiredCapability(slotId) : "");

  return (
    <div className="m-ai-vendor-picker" data-vendor-picker="true">
      <Field
        ref={searchInputRef}
        type="search"
        autoComplete="off"
        spellCheck={false}
        aria-label="搜索服务商或粘贴密钥识别"
        placeholder="搜索服务商，或直接粘贴 API Key 自动识别（离线不发网）"
        value={query}
        disabled={disabled}
        onChange={setQuery}
      />

      {keyPasteTokenPlanErr ? <p className="m-ai-note is-warn" role="alert">{keyPasteTokenPlanErr}</p> : null}
      {keyPasteUnsupportedForSlot && keyPasteVendor ? (
        <p className="m-ai-note is-warn" role="alert">
          已离线识别为 {keyPasteVendor.name} 的密钥，但该服务商不支持「{slotDisplayName(slotId)}」。
        </p>
      ) : null}
      {urlAnalysis && !urlAnalysis.ok && !urlAnalysis.empty ? (
        <p className="m-ai-note is-warn" role="alert">{urlAnalysis.error}</p>
      ) : null}
      {urlAnalysis?.ok ? <p className="m-ai-note is-ok" role="status">{urlAnalysis.summary}</p> : null}

      {existingReadyProviders.length > 0 ? (
        <div className="m-ai-vgroup">
          <div className="m-ai-vgroup-title">已填过密钥 · 直接选用</div>
          <div className="m-ai-vgrid">
            {existingReadyProviders.map((prov) => {
              const vid = resolveProviderVendorId(prov, effectiveCatalog);
              const shared = providerUsedSlots(snapshot, prov.id).filter((u) => u.slotId !== slotId).map((u) => u.label);
              const subText = prov.has_key
                ? (shared.length ? `已存密钥 · 和「${[...new Set(shared)].join(" / ")}」共用` : "已存密钥，免重新输入")
                : "已接入，免密钥";
              return (
                <button
                  key={prov.id}
                  type="button"
                  data-vcard="saved"
                  className="m-ai-vcard is-saved"
                  disabled={disabled || busy}
                  onClick={() => onSelectExisting?.(prov)}
                >
                  <VendorMark vendorId={vid} size="lg" />
                  <span className="m-ai-vcard-tx">
                    <strong>{prov.name}</strong>
                    <small>{subText}</small>
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      ) : null}

      {localOrKeylessVendors.length > 0 ? (
        <div className="m-ai-vgroup">
          <div className="m-ai-vgroup-title">本机或免密钥</div>
          <div className="m-ai-vgrid">
            {localOrKeylessVendors.map((v) => {
              const defaultUrl = pickVendorDefaultBaseUrl(v);
              const sub = v.key_shape === "none" ? "免费在线，免密钥" : (defaultUrl ? `本机 ${defaultUrl.replace(/^https?:\/\//, "")}` : "本机运行");
              return (
                <button
                  key={v.id}
                  type="button"
                  data-vcard={v.id}
                  className="m-ai-vcard"
                  disabled={disabled || busy || submitting}
                  onClick={() => void handleQuickVendorClick(v)}
                >
                  <VendorMark vendorId={v.id} size="lg" />
                  <span className="m-ai-vcard-tx">
                    <strong title={v.name}>{cardNames[v.id] || v.name}</strong>
                    <small>{sub}</small>
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      ) : null}

      {otherCloudVendors.length > 0 ? (
        <div className="m-ai-vgroup">
          <div className="m-ai-vgroup-title">
            {slotId ? `其他支持「${needCapName}」的服务商` : "常用云端服务商"}
          </div>
          <div className="m-ai-vgrid">
            {otherCloudVendors.map((v) => (
              <button
                key={v.id}
                type="button"
                data-vcard={v.id}
                className="m-ai-vcard"
                disabled={disabled || busy || submitting || Boolean(keyPasteTokenPlanErr && v.id === "dashscope")}
                onClick={() => void handleQuickVendorClick(v)}
              >
                <VendorMark vendorId={v.id} size="lg" />
                <span className="m-ai-vcard-tx">
                  <strong title={v.name}>{cardNames[v.id] || v.name}</strong>
                  {isKeyPasteQuery && keyPasteVendor?.id === v.id && <small>已识别密钥，点此填入</small>}
                </span>
              </button>
            ))}
          </div>
        </div>
      ) : null}

      {allowCustomHttps ? (
        <div className="m-ai-vgroup">
          <div className="m-ai-vgroup-title">自定义接口</div>
          <div className="m-ai-vgrid">
            <button
              type="button"
              data-vcard="custom_openai_compat"
              className="m-ai-vcard"
              disabled={disabled || busy}
              onClick={() => openVendorForm("custom_openai_compat", {
                prefillUrl: urlAnalysis?.ok && urlAnalysis.protocol === "openai_compat" ? urlAnalysis.base_url : "",
              })}
            >
              <VendorMark vendorId="custom_openai_compat" size="lg" />
              <span className="m-ai-vcard-tx">
                <strong>自定义 OpenAI 兼容</strong>
                <small>仅限公网 HTTPS 地址</small>
              </span>
            </button>
          </div>
        </div>
      ) : null}

      {excludedCloudVendors.length > 0 ? (
        <p className="m-ai-note">
          不支持当前功能，未列出：{excludedCloudVendors.map((v) => v.name).join("、")}
        </p>
      ) : null}

      {submitError ? <p className="m-ai-note is-warn" role="alert">{submitError}</p> : null}

      {showFooterLink ? (
        <div className="m-ai-vendor-footer">
          <span />
          <LinkButton onClick={() => (onOpenKeyManager ? onOpenKeyManager() : openKeyManagerDrawer())}>
            管理全部密钥与服务商
            <ChevronRight size={14} aria-hidden="true" />
          </LinkButton>
        </div>
      ) : null}
    </div>
  );
}

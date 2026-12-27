import React, { useEffect, useState } from "react";
import { Globe } from "lucide-react";
import {
  aiProviderErrorCode,
  aiProviderErrorMessage,
  validateCustomHttpsProviderUrl,
} from "../../shared/ai/aiProviders.js";
import { analyzePastedProviderUrl } from "../../shared/ai/aiCatalog.js";
import { providerKeyTarget } from "../../shared/ai/slotSourceState.js";
import { validateRawApiKey } from "./InlineKeyReplaceRow.jsx";

/** 自建中转、本机网关和自建声音克隆的地址由用户填写，可以改；官方服务商地址固定。 */
export function providerAddressEditable(provider, vendorId) {
  if (provider.protocol === "local_gateway" || provider.protocol === "gpt_sovits") return true;
  return provider.protocol === "openai_compat" && vendorId === "custom_openai_compat";
}

/**
 * 供应商地址。换了源站时后端拒绝沿用旧密钥，这里就地要求重填，旧密钥不会发到新地址。
 * `onSave({ baseUrl, apiKey, clearKey })` 返回接口响应。
 */
export function ProviderAddressRow({ provider, vendorId, catalog, disabled = false, busy = false, onSave }) {
  // 整份草稿（新地址与它的密钥）都从当前已存的地址和密钥版本改起；起点在别处变了就作废
  const [draft, setDraft] = useState(null);
  const target = providerKeyTarget(provider);
  const editable = !disabled && providerAddressEditable(provider, vendorId);
  useEffect(() => {
    setDraft((current) => (current && current.target !== target ? null : current));
  }, [target]);

  const start = (url) => setDraft({ target, url, needsKey: false, nextKey: "", error: "" });
  const change = (patch) => setDraft((current) => current && { ...current, ...patch });
  const close = () => setDraft(null);

  if (draft === null || draft.target !== target) {
    return (
      <div className="ai-inline-keybar" data-provider-address={provider.id}>
        <div className="ai-inline-keybar-row">
          <Globe size={14} className="ai-inline-ico-muted" aria-hidden="true" />
          <span className="mono ai-inline-key-text" data-address-value="true">{provider.base_url}</span>
          <span className="ai-inline-keybar-grow" />
          {editable ? (
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              disabled={busy}
              data-edit-address-btn="true"
              onClick={() => start(provider.base_url)}
            >
              修改地址
            </button>
          ) : !disabled ? (
            <span className="ai-inline-note">官方地址</span>
          ) : null}
        </div>
      </div>
    );
  }

  const { url, needsKey, nextKey, error } = draft;
  const isCustomHttps = provider.protocol === "openai_compat";
  const check = isCustomHttps
    ? validateCustomHttpsProviderUrl(url, catalog)
    : analyzePastedProviderUrl(catalog, url);
  const baseUrl = check.ok ? (isCustomHttps ? check.baseUrl : check.base_url) : "";
  const keyOptional = !isCustomHttps && provider.key_requirement === "optional";
  const keyCheck = validateRawApiKey(nextKey, { vendorId, catalog, optional: keyOptional });
  const canSave = !busy && check.ok && baseUrl !== provider.base_url && (!needsKey || keyCheck.ok);

  const save = async () => {
    if (!canSave) return;
    change({ error: "" });
    const apiKey = nextKey.trim();
    const res = await onSave({ baseUrl, apiKey, clearKey: needsKey && !apiKey });
    if (!res) return; // 另一个操作还没完成，这次点击没有执行
    if (res.ok && res.data?.success) close();
    else if (aiProviderErrorCode(res) === "binding_scope_changed_requires_key_reset") change({ needsKey: true });
    else change({ error: aiProviderErrorMessage(res) });
  };
  const onKeyDown = (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      void save();
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
    }
  };

  return (
    <div className="ai-inline-keybar is-open" data-provider-address={provider.id}>
      <div className="ai-inline-keybar-row">
        <input
          type="text"
          className="text-input mono ai-inline-key-input"
          aria-label={`${provider.name} 的接口地址`}
          spellCheck={false}
          autoFocus
          value={url}
          disabled={busy}
          onChange={(event) => start(event.target.value)}
          onKeyDown={onKeyDown}
        />
        <button type="button" className="btn btn-primary btn-sm" disabled={!canSave} onClick={() => void save()}>
          保存地址
        </button>
        <button type="button" className="btn btn-ghost btn-sm" disabled={busy} onClick={close}>
          取消
        </button>
      </div>
      {needsKey ? (
        <div className="ai-inline-keybar-row">
          <input
            type="password"
            className="text-input ai-inline-key-input"
            autoComplete="new-password"
            spellCheck={false}
            autoFocus
            aria-label="新地址的密钥"
            placeholder={keyOptional ? "新地址的密钥，免密可留空" : "新地址的密钥"}
            value={nextKey}
            disabled={busy}
            onChange={(event) => change({ nextKey: event.target.value })}
            onKeyDown={onKeyDown}
          />
        </div>
      ) : null}
      <div
        className={`ai-inline-key-hint${error || (!check.ok && !check.empty) || needsKey ? " is-warn" : ""}`}
        role={error ? "alert" : "status"}
      >
        {error
          || (!check.ok && !check.empty ? check.error : "")
          || (needsKey ? keyCheck.message || "换了服务地址，旧密钥不会带过去，请重新填写后再保存。" : "")
          || "地址改动后，正在用它的功能要重新点一次「使用这个模型」。"}
      </div>
    </div>
  );
}

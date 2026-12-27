import React, { useEffect, useRef, useState } from "react";
import { AlertTriangle, KeyRound, Wifi } from "lucide-react";
import {
  aiProtocolInfo,
  dashscopeTokenPlanKeyError,
  detectKeyVendorMismatch,
  protocolIsKeyless,
  resolveProviderVendorId,
} from "../../shared/ai/aiProviders.js";
import { providerKeyTarget } from "../../shared/ai/slotSourceState.js";
import { RevealableKey } from "./RevealableKey.jsx";

/** 保存前的本地密钥格式检查（不发请求）。 */
export function validateRawApiKey(rawKey, { vendorId, catalog, affectedSlots = [], optional = false }) {
  const trimmed = String(rawKey || "").trim();
  if (!trimmed) {
    return optional
      ? { ok: true, empty: true, level: "", message: "" }
      : { ok: false, empty: true, level: "", message: "" };
  }
  if (/[\s\u0000-\u001f\u007f]/.test(trimmed)) {
    return {
      ok: false,
      empty: false,
      level: "warn",
      message: "密钥中包含空格、换行或控制字符，请检查是否多复制了内容。",
    };
  }
  const vendorMismatch = detectKeyVendorMismatch(trimmed, vendorId, catalog);
  if (vendorMismatch) {
    return {
      ok: false,
      empty: false,
      level: "warn",
      message: `这是 ${vendorMismatch.suggestedVendorName} 的密钥前缀，与当前所选厂商不匹配，已拦截。`,
    };
  }
  const tokenPlanErr = dashscopeTokenPlanKeyError(trimmed, affectedSlots);
  if (tokenPlanErr) {
    return {
      ok: false,
      empty: false,
      level: "warn",
      message: tokenPlanErr,
    };
  }
  if (trimmed.length > 8192) {
    return { ok: false, empty: false, level: "warn", message: "密钥长度超出上限，请核对后重试。" };
  }
  return { ok: true, empty: false, level: "ok", message: "格式校验通过，保存后才会加密写入本机。" };
}

/** 一行密钥：头尾 + 眼睛 + 替换（供 InlineSlotConfigurator 与 KeyManagerDrawer 共用，绝不跳抽屉）。 */
export function InlineKeyReplaceRow({
  provider,
  usedSlots = [],
  currentSlotId = "",
  catalog,
  disabled = false,
  busy = false,
  flashDone = false,
  onReplaceKey,
  onEnableProvider,
  onClearKey,
}) {
  // 草稿只属于开始编辑时的那个源站和密钥版本；目标一变就作废，不会保存到新地址
  const [draft, setDraft] = useState(null);
  const target = provider ? providerKeyTarget(provider) : "";
  const editing = draft !== null && draft.target === target;
  const nextKey = editing ? draft.value : "";
  const inputRef = useRef(null);

  useEffect(() => {
    setDraft((current) => (current && current.target !== target ? null : current));
  }, [target]);

  useEffect(() => {
    if (editing) {
      inputRef.current?.focus();
    }
  }, [editing]);

  if (!provider) return null;

  const protoInfo = aiProtocolInfo(provider.protocol);
  const vendorId = resolveProviderVendorId(provider, catalog);
  const isKeyless = protocolIsKeyless(provider.protocol);
  const isOptionalNoKey = !provider.has_key && provider.key_requirement === "optional";
  const otherSlots = usedSlots.filter((u) => u.slotId !== currentSlotId);
  const allAffectedSlotIds = [
    ...(currentSlotId ? [currentSlotId] : []),
    ...usedSlots.map((u) => u.slotId),
  ];

  if (!provider.enabled) {
    return (
      <div className="ai-inline-keybar is-warn" data-keybar-provider={provider.id}>
        <div className="ai-inline-keybar-row">
          <AlertTriangle size={14} className="ai-inline-ico-warn" aria-hidden="true" />
          <span className="ai-inline-keybar-grow">{provider.name} 已停用</span>
          {!disabled ? (
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={busy}
              onClick={() => onEnableProvider?.(provider)}
            >
              重新启用
            </button>
          ) : null}
        </div>
      </div>
    );
  }

  if (isKeyless) {
    return (
      <div className="ai-inline-keybar is-quiet" data-keybar-provider={provider.id}>
        <div className="ai-inline-keybar-row">
          <Wifi size={14} className="ai-inline-ico-ok" aria-hidden="true" />
          <span className="ai-inline-keybar-grow">微软 Edge 在线朗读免密钥，无需填写。</span>
        </div>
      </div>
    );
  }

  const keyValidation = validateRawApiKey(nextKey, {
    vendorId,
    catalog,
    affectedSlots: allAffectedSlotIds,
    optional: false,
  });

  const submitReplace = async () => {
    if (disabled || busy || !keyValidation.ok || keyValidation.empty) return;
    const raw = nextKey.trim();
    const ok = await onReplaceKey?.(provider, raw);
    if (ok) setDraft(null);
  };

  const cancelReplace = () => setDraft(null);

  if (editing && !disabled) {
    const shareText = usedSlots.length > 0
      ? `替换后「${[...new Set(usedSlots.map((u) => u.label))].join(" / ")}」会一起生效`
      : "";
    return (
      <div className="ai-inline-keybar is-open" data-keybar-provider={provider.id}>
        <div className="ai-inline-keybar-row">
          <input
            ref={inputRef}
            type="password"
            className="text-input ai-inline-key-input"
            autoComplete="new-password"
            spellCheck={false}
            aria-label={`${provider.name} 的新密钥`}
            placeholder="粘贴新密钥，回车保存…"
            value={nextKey}
            disabled={busy}
            onChange={(e) => setDraft({ target, value: e.target.value })}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void submitReplace();
              } else if (e.key === "Escape") {
                e.preventDefault();
                cancelReplace();
              }
            }}
          />
          <button
            type="button"
            className="btn btn-primary btn-sm"
            disabled={busy || !keyValidation.ok || keyValidation.empty}
            onClick={() => void submitReplace()}
          >
            {busy ? <span className="ai-inline-spin" aria-hidden="true" /> : null}
            保存新密钥
          </button>
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={busy}
            onClick={cancelReplace}
          >
            取消
          </button>
        </div>
        <div
          className={`ai-inline-key-hint${keyValidation.level === "warn" ? " is-warn" : keyValidation.level === "ok" ? " is-ok" : ""}`}
          role="status"
        >
          {keyValidation.level === "warn" ? <AlertTriangle size={13} aria-hidden="true" /> : null}
          <span>
            {keyValidation.message
              || (provider.has_key
                ? `当前密钥：${provider.key_hint || "已存密钥"}`
                : "输入后回车保存，仅加密存在本机。")}
            {shareText && keyValidation.level !== "warn" ? ` · ${shareText}` : ""}
          </span>
        </div>
      </div>
    );
  }

  const shareDisplay = flashDone
    ? "已替换，马上生效"
    : !currentSlotId
      ? (provider.base_url || "")
      : otherSlots.length > 0
        ? `和「${[...new Set(otherSlots.map((u) => u.label))].join(" / ")}」共用`
        : usedSlots.length > 0
          ? "仅这里在用"
          : (isOptionalNoKey ? (provider.base_url || "本机免密") : "暂未绑定功能");

  return (
    <div
      className={`ai-inline-keybar${flashDone ? " is-done" : ""}${!provider.has_key && !isOptionalNoKey ? " is-warn" : ""}`}
      data-keybar-provider={provider.id}
    >
      <div className="ai-inline-keybar-row">
        <KeyRound size={14} className={provider.has_key ? "ai-inline-ico-ok" : "ai-inline-ico-muted"} aria-hidden="true" />
        {provider.has_key ? (
          <RevealableKey key={target} provider={provider} disabled={disabled} />
        ) : (
          <span>{isOptionalNoKey ? "免密钥运行" : "未填密钥"}</span>
        )}
        <span className={`ai-inline-keybar-share${flashDone ? " is-ok" : ""}`} title={shareDisplay}>
          {shareDisplay}
        </span>
        {!disabled && protoInfo?.allowsOptionalKey && provider.has_key && onClearKey ? (
          <button
            type="button"
            className="ai-inline-link-subtle"
            disabled={busy}
            onClick={() => void onClearKey(provider)}
          >
            清空密钥
          </button>
        ) : null}
        {!disabled ? (
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={busy}
            onClick={() => setDraft({ target, value: "" })}
          >
            {provider.has_key ? "替换密钥" : (isOptionalNoKey ? "补充密钥" : "填写密钥")}
          </button>
        ) : null}
      </div>
    </div>
  );
}

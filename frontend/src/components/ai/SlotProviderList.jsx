import React from "react";
import { ChevronRight, KeyRound, Plus } from "lucide-react";
import { VendorMark } from "./VendorMark.jsx";

/**
 * 第一层：每个来源一行。点整行进详情，右侧开关单选“实际使用哪一家”。
 * `rows`：`{ key, vendorId, Icon, name, tag, sub, keyHint, warn, checked, stateText, boundState?, useDisabled, useTitle }`
 */
export function SlotProviderList({ label, rows, disabled = false, onUse, onOpen, onAdd, onManageKeys }) {
  return (
    <div className="ai-src-list-wrap">
      <div className="ai-src-list" role="radiogroup" aria-label={`${label}实际使用的来源`} data-provider-list="true">
        {rows.map((row) => (
          <div
            key={row.key}
            className={`ai-src-row${row.checked ? " is-checked" : ""}`}
            data-source-row={row.key}
          >
            <button
              type="button"
              className="ai-src-open"
              data-open-source={row.key}
              onClick={() => onOpen(row.key)}
            >
              <VendorMark vendorId={row.vendorId} Icon={row.Icon} size="lg" />
              <span className="ai-src-tx">
                <span className="ai-src-name">
                  <strong>{row.name}</strong>
                  {row.tag ? <span className="ai-km-proto-tag">{row.tag}</span> : null}
                </span>
                <small className={row.warn ? "is-warn" : undefined}>{row.sub}</small>
              </span>
              {row.keyHint ? (
                <span className="ai-src-key">
                  <span className="ai-km-status-dot is-on" aria-hidden="true" />
                  <span className="mono">{row.keyHint}</span>
                </span>
              ) : null}
            </button>
            {row.stateText ? <span className="ai-src-state" data-source-state={row.key} data-bound-state={row.boundState}>{row.stateText}</span> : null}
            <button
              type="button"
              role="radio"
              aria-checked={row.checked}
              aria-label={`使用 ${row.name}`}
              title={row.useTitle}
              className={`ai-inline-switch${row.checked ? " is-on" : ""}`}
              data-use-source={row.key}
              disabled={disabled || row.useDisabled}
              onClick={() => {
                if (!row.checked) onUse(row.key);
              }}
            />
            <ChevronRight size={15} className="ai-src-chev" aria-hidden="true" />
          </div>
        ))}
      </div>
      {onAdd || onManageKeys ? (
        <div className="ai-src-foot">
          {onAdd ? (
            <button type="button" className="btn btn-ghost btn-sm" data-add-provider-btn="true" onClick={onAdd}>
              <Plus size={14} aria-hidden="true" />
              添加供应商
            </button>
          ) : <span />}
          {onManageKeys ? (
            <button type="button" className="ai-inline-link-subtle" data-manage-keys-btn="true" onClick={onManageKeys}>
              <KeyRound size={12} aria-hidden="true" />
              管理全部密钥
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

import React from "react";
import { ChevronRight, KeyRound, Plus } from "lucide-react";
import { Button, Dot, LinkButton } from "../../../ui/index.js";
import { VendorMark } from "./VendorMark.jsx";
import "./aiModels.css";

/**
 * 第一层：每个来源一行。点整行进详情，右侧圆点单选“实际使用哪一家”。
 * `rows`：`{ key, vendorId, Icon, name, tag, sub, keyHint, warn, checked, stateText, boundState?, useDisabled, useTitle }`
 */
export function SlotProviderList({ label, rows, disabled = false, onUse, onOpen, onAdd, onManageKeys }) {
  return (
    <div className="m-ai-src-wrap">
      <div className="m-ai-src-list" role="radiogroup" aria-label={`${label}实际使用的来源`} data-provider-list="true">
        {rows.map((row) => (
          <div
            key={row.key}
            className={`m-ai-src-row${row.checked ? " is-checked" : ""}`}
            data-source-row={row.key}
          >
            <button
              type="button"
              className="m-ai-src-open"
              data-open-source={row.key}
              onClick={() => onOpen(row.key)}
            >
              <VendorMark vendorId={row.vendorId} Icon={row.Icon} size="lg" />
              <span className="m-ai-src-tx">
                <span className="m-ai-src-name">
                  <strong>{row.name}</strong>
                  {row.tag && row.tag !== row.name ? <span className="m-ai-tag">{row.tag}</span> : null}
                </span>
                <small className={row.warn ? "is-warn" : undefined}>{row.sub}</small>
              </span>
              {row.keyHint ? (
                <span className="m-ai-src-key">
                  <Dot tone="ok" />
                  <span className="m-mono">{row.keyHint}</span>
                </span>
              ) : null}
            </button>
            {row.stateText ? (
              <span
                className={row.stateText === "正在用" ? "m-sr-only" : `m-ai-src-state${row.warn ? " is-warn" : ""}`}
                data-source-state={row.key}
                data-bound-state={row.boundState}
              >
                {row.stateText}
              </span>
            ) : null}
            <button
              type="button"
              role="radio"
              aria-checked={row.checked}
              aria-label={`使用 ${row.name}`}
              title={row.useTitle}
              className={`m-ai-src-radio${row.checked ? " is-on" : ""}`}
              data-use-source={row.key}
              disabled={disabled || row.useDisabled}
              onClick={() => {
                if (!row.checked) onUse(row.key);
              }}
            />
            <ChevronRight size={15} className="m-ai-src-chev" aria-hidden="true" />
          </div>
        ))}
      </div>
      {onAdd || onManageKeys ? (
        <div className="m-ai-src-foot">
          {onAdd ? (
            <Button variant="ghost" size="sm" icon={<Plus size={14} aria-hidden="true" />} data-add-provider-btn="true" onClick={onAdd}>
              添加服务商
            </Button>
          ) : <span />}
          {onManageKeys ? (
            <LinkButton data-manage-keys-btn="true" onClick={onManageKeys}>
              <KeyRound size={12} aria-hidden="true" />
              {" "}管理全部密钥
            </LinkButton>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

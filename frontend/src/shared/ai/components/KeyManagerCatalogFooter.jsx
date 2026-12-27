import React from "react";
import { AlertTriangle, Layers, RefreshCw } from "lucide-react";
import { Button, Switch } from "../../../ui/index.js";
import "./aiModels.css";

/** 密钥总管底部栏：模型能力目录元数据、自动更新开关、立即更新与清理旧密钥。 */
export function KeyManagerCatalogFooter({
  effectiveCatalogStatus,
  catalogSummaryText,
  lastCheckedLabel,
  autoSyncEnabled,
  isCatalogSyncing,
  catalogControlsDisabled,
  catalogFeedback,
  isReadonly,
  busyTag,
  registryActive,
  onToggleCatalogAutoSync,
  onSyncCatalogNow,
  onCleanupLegacy,
}) {
  return (
    <section
      id="ai-km-model-catalog"
      className="m-ai-km-foot"
      aria-label="模型能力目录"
    >
      <div className="m-ai-km-catalog-head">
        <div className="m-ai-km-catalog-meta-wrap">
          <Layers size={13} className="m-ai-ico-muted" aria-hidden="true" />
          <span
            data-testid="ai-km-catalog-meta"
            title={catalogSummaryText}
          >
            {catalogSummaryText}
          </span>
          {effectiveCatalogStatus ? (
            <span
              className={`m-ai-tag${effectiveCatalogStatus.is_synced ? " is-ok" : ""}`}
              data-testid="ai-km-catalog-badge"
            >
              {effectiveCatalogStatus.is_synced ? "已在线同步" : "内置快照"}
            </span>
          ) : null}
        </div>
        {lastCheckedLabel ? (
          <span className="m-ai-km-catalog-checked" data-testid="ai-km-catalog-checked">
            上次检查 {lastCheckedLabel}
          </span>
        ) : null}
      </div>

      <div className="m-ai-km-catalog-controls">
        <div className="m-ai-km-catalog-toggle">
          <Switch
            id="ai-km-catalog-auto-sync"
            label="自动更新（每 24 小时）"
            checked={autoSyncEnabled}
            disabled={catalogControlsDisabled}
            onChange={(next) => void onToggleCatalogAutoSync(next)}
          />
          <span>自动更新（每 24 小时）</span>
        </div>

        <Button
          id="ai-km-catalog-sync-btn"
          variant="ghost"
          size="sm"
          busy={isCatalogSyncing}
          icon={<RefreshCw size={13} aria-hidden="true" />}
          disabled={catalogControlsDisabled}
          onClick={() => void onSyncCatalogNow()}
        >
          {isCatalogSyncing ? "更新中…" : "立即更新"}
        </Button>
      </div>

      <div className="m-ai-km-catalog-foot-row">
        <p className="m-ai-note">仅匿名拉取公开目录，不发密钥或模型名</p>
        {!isReadonly ? (
          <Button
            variant="ghost"
            size="sm"
            icon={<AlertTriangle size={12} aria-hidden="true" />}
            disabled={Boolean(busyTag) || !registryActive}
            title="删除历史版本残留的独立旧密钥，不影响当前已存服务商密钥"
            onClick={() => void onCleanupLegacy()}
          >
            清理旧密钥
          </Button>
        ) : null}
      </div>

      {catalogFeedback ? (
        <p
          className={`m-ai-note${catalogFeedback.tone === "warn" ? " is-warn" : " is-ok"}`}
          data-testid="ai-km-catalog-feedback"
          role={catalogFeedback.tone === "warn" ? "alert" : "status"}
        >
          {catalogFeedback.text}
        </p>
      ) : null}
    </section>
  );
}

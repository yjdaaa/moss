// 全局「模型与密钥」总管弹层（版本三 Sheet）：
// 供「设置 › AI 账号」与各页原地配置器底部「管理全部密钥」统一唤起；
// 任意操作后通过 aiRegistryStore 立即同步全站已挂载页面。
import React, { useEffect, useRef } from "react";
import { CheckCircle2, Plus, X } from "lucide-react";
import {
  Button,
  Empty,
  IconButton,
  LinkButton,
  Sheet,
  Spinner,
  Warn,
} from "../../../ui/index.js";
import {
  closeKeyManagerDrawer,
  useKeyManagerDrawerState,
} from "../aiRegistryStore.js";
import { usePhoneLayout } from "../../lib/phoneLayout.js";
import { VendorConnectFlow } from "./VendorConnectFlow.jsx";
import { KeyManagerProviderCard } from "./KeyManagerProviderCard.jsx";
import { KeyManagerCatalogFooter } from "./KeyManagerCatalogFooter.jsx";
import { useKeyManager } from "./useKeyManager.js";
import "./aiModels.css";

function KeyManagerDrawerBody({
  disabled = false,
  focusProviderId = "",
  openAdd = false,
  onClose,
  onJumpToSlot,
  onChanged,
}) {
  const phone = usePhoneLayout();
  const km = useKeyManager({ disabled, openAdd, onChanged });
  const closeBtnRef = useRef(null);

  useEffect(() => {
    if (!focusProviderId || typeof document === "undefined") return undefined;
    const timer = window.setTimeout(() => {
      const card = document.querySelector(`[data-testid="key-manager-drawer-root"] [data-km-provider-id="${focusProviderId}"]`);
      card?.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
    }, 30);
    return () => window.clearTimeout(timer);
  }, [focusProviderId]);

  const keyedCount = km.providers.filter((p) => p.has_key).length;

  const providerCount = km.providers.length > 0
    ? `共 ${km.providers.length} 家 · ${keyedCount} 家已存密钥`
    : km.storeError || km.forbidden ? "" : km.loading || !km.snapshot ? "读取中…" : "暂未接入";

  const headerLeft = km.effectiveAddMode ? (
    <LinkButton
      back
      aria-label="返回列表"
      onClick={() => {
        km.setAddMode(false);
        km.setErrorMsg("");
      }}
    >
      返回
    </LinkButton>
  ) : phone ? null : (
    <span className="m-ai-note m-ai-km-count">
      {providerCount}
    </span>
  );

  const openAddProvider = () => {
    km.setAddMode(true);
    km.setErrorMsg("");
    km.setStatusMsg("");
  };

  const headerRight = (
    <>
      {!phone && !km.effectiveAddMode && !km.isReadonly ? (
        <Button
          variant="pri"
          size="sm"
          icon={<Plus size={14} aria-hidden="true" />}
          data-km-add-btn="true"
          disabled={Boolean(km.busyTag)}
          onClick={openAddProvider}
        >
          添加服务商
        </Button>
      ) : null}
      <IconButton
        ref={closeBtnRef}
        shape="square"
        size="sm"
        label="关闭抽屉"
        onClick={onClose}
      >
        <X aria-hidden="true" />
      </IconButton>
    </>
  );

  const footerNode = !km.effectiveAddMode ? (
    <KeyManagerCatalogFooter
      effectiveCatalogStatus={km.effectiveCatalogStatus}
      catalogSummaryText={km.catalogSummaryText}
      lastCheckedLabel={km.lastCheckedLabel}
      autoSyncEnabled={km.autoSyncEnabled}
      isCatalogSyncing={km.isCatalogSyncing}
      catalogControlsDisabled={km.catalogControlsDisabled}
      catalogFeedback={km.catalogFeedback}
      isReadonly={km.isReadonly}
      busyTag={km.busyTag}
      registryActive={km.snapshot?.lifecycle === "registry_active"}
      onToggleCatalogAutoSync={km.handleToggleCatalogAutoSync}
      onSyncCatalogNow={km.handleSyncCatalogNow}
      onCleanupLegacy={km.handleCleanupLegacy}
    />
  ) : null;

  return (
    <Sheet
      open
      sensitive
      onClose={() => onClose?.()}
      title={km.effectiveAddMode ? "添加服务商" : "模型与密钥"}
      size="lg"
      layer="sheet"
      initialFocusRef={closeBtnRef}
      headerLeft={headerLeft}
      headerRight={headerRight}
      footer={footerNode}
      bodyClassName="m-ai-km-body"
      data-testid="key-manager-drawer-root"
      aria-label={km.effectiveAddMode ? "添加服务商" : "模型与密钥"}
    >
      {km.isReadonly ? (
        <Warn tone="info" role="note">模型与密钥仅支持在电脑端主窗口修改。</Warn>
      ) : null}

      {km.storeError && !km.forbidden ? (
        <Warn tone="error" action={<Button size="sm" disabled={km.loading} onClick={() => void km.refresh()}>重试</Button>}>
          {km.storeError}
        </Warn>
      ) : null}
      {km.errorMsg ? (
        <Warn tone="error">{km.errorMsg}</Warn>
      ) : null}
      {km.statusMsg ? (
        <div className="m-ai-anchor-msg is-ok" role="status">
          <CheckCircle2 size={14} className="m-ai-ico-ok" aria-hidden="true" />
          <span>{km.statusMsg}</span>
        </div>
      ) : null}

      {km.effectiveAddMode ? (
        <VendorConnectFlow
          slotId=""
          catalog={km.effectiveCatalog}
          snapshot={km.snapshot}
          providers={km.providers}
          disabled={km.isReadonly}
          busy={Boolean(km.busyTag)}
          showFooterLink={false}
          onCreatedProvider={async (created, createRes, refreshRes, note) => {
            await km.syncMutation(refreshRes?.ok ? refreshRes : createRes);
            km.setAddMode(false);
            if (created?.id) km.setExpandedModelsProviderId(created.id);
            km.setStatusMsg(note || "已添加新服务商");
          }}
        />
      ) : (
        <>
          {phone ? (
            <div className="m-ai-km-phone-top">
              <span className="m-ai-note m-ai-km-count-phone">
                {providerCount}
              </span>
              {!km.isReadonly ? (
                <Button
                  variant="pri"
                  size="sm"
                  icon={<Plus size={14} aria-hidden="true" />}
                  data-km-add-btn="true"
                  disabled={Boolean(km.busyTag)}
                  onClick={openAddProvider}
                >
                  添加服务商
                </Button>
              ) : null}
            </div>
          ) : null}
          <p className="m-ai-note">
            在这里统一维护全部密钥与模型能力；改动后语音中心、创作画板和加工反馈立即同步。
          </p>

          {km.loading && !km.snapshot ? (
            <Spinner size="sm" label="正在加载服务商列表…" />
          ) : null}

          {km.snapshot && !km.loading && !km.storeError && !km.forbidden && km.providers.length === 0 ? (
            <Empty
              title="还没有接入任何服务商"
              detail={
                km.isReadonly
                  ? "请在电脑端主窗口接入服务商。"
                  : "点击右上角「添加服务商」，填一次密钥即可全站共用。"
              }
            />
          ) : null}

          <div className="m-ai-km-cards">
            {km.providers.map((provider) => {
              const isModelsOpen = km.expandedModelsProviderId === provider.id;
              return (
                <KeyManagerProviderCard
                  key={provider.id}
                  provider={provider}
                  snapshot={km.snapshot}
                  effectiveCatalog={km.effectiveCatalog}
                  isReadonly={km.isReadonly}
                  isFocused={Boolean(focusProviderId && focusProviderId === provider.id)}
                  isModelsOpen={isModelsOpen}
                  modelSearch={km.modelSearch}
                  setModelSearch={km.setModelSearch}
                  modelCapFilter={km.modelCapFilter}
                  setModelCapFilter={km.setModelCapFilter}
                  makerManualByProvider={km.makerManualByProvider}
                  setMakerManualByProvider={km.setMakerManualByProvider}
                  editingCapKey={km.editingCapKey}
                  setEditingCapKey={km.setEditingCapKey}
                  manualModelValue={km.manualModelInputs[provider.id] || ""}
                  onManualModelChange={(val) => km.setManualModelInputs((prev) => ({ ...prev, [provider.id]: val }))}
                  busyTag={km.busyTag}
                  flashKeyProviderId={km.flashKeyProviderId}
                  testRes={km.testResults[provider.id] || null}
                  testingProviderId={km.testingProviderId}
                  onToggleModels={() => {
                    km.setExpandedModelsProviderId(isModelsOpen ? "" : provider.id);
                    km.setModelSearch("");
                    km.setModelCapFilter("all");
                    km.setEditingCapKey("");
                  }}
                  onClose={onClose}
                  onJumpToSlot={onJumpToSlot}
                  onReplaceKey={km.handleReplaceKey}
                  onEnableProvider={km.handleEnableProvider}
                  onClearKey={km.handleClearKey}
                  onRefreshModels={km.handleRefreshModels}
                  onTestProvider={km.handleTestProvider}
                  onDeleteProvider={km.handleDeleteProvider}
                  onAddManualModel={km.handleAddManualModel}
                  onUpdateModelCaps={km.handleUpdateModelCaps}
                  onDeleteModel={km.handleDeleteModel}
                />
              );
            })}
          </div>
        </>
      )}
    </Sheet>
  );
}

/**
 * 全局「模型与密钥」总管弹层（外层判断可见性，内层挂载 Hooks，遵守 standards.md）。
 * 支持受控（传 `open`/`onClose`）与非受控（由 `openKeyManagerDrawer()` 全局触发）两种用法。
 */
export function KeyManagerDrawer({
  open,
  onClose,
  disabled = false,
  focusProviderId,
  openAdd,
  onJumpToSlot,
  onChanged,
}) {
  const drawerState = useKeyManagerDrawerState();
  const isOpen = typeof open === "boolean" ? open : drawerState.open;
  if (!isOpen) return null;

  const effectiveFocusId = focusProviderId !== undefined ? focusProviderId : drawerState.focusProviderId;
  const effectiveOpenAdd = openAdd !== undefined ? openAdd : drawerState.openAdd;
  const handleClose = () => {
    closeKeyManagerDrawer();
    onClose?.();
  };

  return (
    <KeyManagerDrawerBody
      key={`${drawerState.nonce}-${effectiveOpenAdd ? "add" : "list"}-${effectiveFocusId}`}
      disabled={disabled}
      focusProviderId={effectiveFocusId}
      openAdd={effectiveOpenAdd}
      onClose={handleClose}
      onJumpToSlot={onJumpToSlot}
      onChanged={onChanged}
    />
  );
}

import React, { useEffect, useRef, useState } from "react";
import { CheckCircle2, ChevronRight, Plus, X } from "lucide-react";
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
import { showConfirm } from "../../../ui/appDialog.js";
import { useVoiceLeaveGuard } from "../../voice/voiceLeave.js";
import { usePhoneLayout } from "../../lib/phoneLayout.js";
import { VendorConnectFlow } from "./VendorConnectFlow.jsx";
import { KeyManagerProviderCard } from "./KeyManagerProviderCard.jsx";
import { KeyManagerCatalogFooter } from "./KeyManagerCatalogFooter.jsx";
import { useKeyManager } from "./useKeyManager.js";
import "./aiModels.css";

export function KeyManagerContent({
  renderPage,
  disabled = false,
  focusProviderId = "",
  openAdd = false,
  onClose,
  onJumpToSlot,
  onChanged,
}) {
  const phoneLayout = usePhoneLayout();
  const phone = phoneLayout && !renderPage;
  const [connectFormOpen, setConnectFormOpen] = useState(false);
  const km = useKeyManager({ disabled, openAdd, onChanged });
  const closeBtnRef = useRef(null);
  const [expanded, setExpanded] = useState(focusProviderId);
  const [editing, setEditing] = useState(false);
  const dirty = editing || Boolean(km.manualModelInputs[expanded]?.trim());
  const message = "服务商设置还没保存，离开后会丢失。";
  useVoiceLeaveGuard(dirty && message);
  const leave = async (next) => {
    if (dirty && !(await showConfirm(message, { title: "放弃没保存的修改？", confirmText: "放弃并离开", danger: true, defaultFocus: "cancel" }))) return;
    setEditing(false);
    if (expanded) km.setManualModelInputs((prev) => ({ ...prev, [expanded]: "" }));
    next();
  };
  const toggle = (id) => leave(() => {
    setExpanded(id === expanded ? "" : id);
    km.setExpandedModelsProviderId("");
    km.setModelSearch("");
    km.setModelCapFilter("all");
    km.setEditingCapKey("");
  });
  const close = () => leave(onClose);
  const jump = (slotId) => leave(() => {
    onClose?.();
    if (onJumpToSlot) onJumpToSlot(slotId);
    else window.dispatchEvent(new CustomEvent("moss:key-manager-slot", { detail: slotId }));
  });
  const hasFocus = km.providers.some((p) => p.id === focusProviderId);

  useEffect(() => {
    if (!hasFocus) return undefined;
    const timer = window.setTimeout(() => {
      const card = document.querySelector(`[data-testid="key-manager-drawer-root"] [data-km-provider-id="${focusProviderId}"]`);
      card?.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
    }, 30);
    return () => window.clearTimeout(timer);
  }, [hasFocus, focusProviderId]);

  const keyedCount = km.providers.filter((p) => p.has_key).length;

  const providerCount = km.providers.length > 0
    ? `共 ${km.providers.length} 家 · ${keyedCount} 家已存密钥`
    : km.storeError || km.forbidden ? "" : km.loading || !km.snapshot ? "读取中…" : "暂未接入";

  const headerLeft = km.effectiveAddMode && !(phoneLayout && connectFormOpen) ? (
    <LinkButton
      back
      aria-label="返回列表"
      onClick={() => leave(() => {
        km.setAddMode(false);
        km.setErrorMsg("");
      })}
    >
      返回
    </LinkButton>
  ) : km.effectiveAddMode || phone ? null : (
    <span className="m-ai-note m-ai-km-count">
      {providerCount}
    </span>
  );

  const openAddProvider = () => leave(() => {
    setExpanded("");
    km.setAddMode(true);
    km.setErrorMsg("");
    km.setStatusMsg("");
  });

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
      {!renderPage && <IconButton
        ref={closeBtnRef}
        shape="square"
        size="sm"
        label="关闭抽屉"
        onClick={close}
      >
        <X aria-hidden="true" />
      </IconButton>}
    </>
  );

  const footerNode = !km.effectiveAddMode ? (
    <details className="m-ai-maintenance">
      <summary>模型目录<span>{km.isReadonly ? "查看" : "更新、清理旧密钥"}</span><ChevronRight size={16} aria-hidden="true" /></summary>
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
    </details>
  ) : null;

  const content = (
    <>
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
          onDirtyChange={setEditing}
          onFormActiveChange={setConnectFormOpen}
          onDiscard={leave}
          catalog={km.effectiveCatalog}
          snapshot={km.snapshot}
          providers={km.providers}
          disabled={km.isReadonly}
          busy={Boolean(km.busyTag)}
          showFooterLink={false}
          onCreatedProvider={async (created, createRes, refreshRes, note) => {
            await km.syncMutation(refreshRes?.ok ? refreshRes : createRes);
            km.setAddMode(false);
            setExpanded(created?.id || "");
            km.setExpandedModelsProviderId(created?.id || "");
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
                  expanded={expanded === provider.id}
                  onToggle={() => toggle(provider.id)}
                  onDirtyChange={setEditing}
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
                  onJumpToSlot={jump}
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
      {renderPage && footerNode}
      <p className="m-ai-note">密钥只存在这台电脑。</p>
    </>
  );
  if (renderPage) return renderPage({
    actions: km.effectiveAddMode ? headerLeft : headerRight,
    content: <div className="m-ai-km-body" data-testid="key-manager-page">{content}</div>,
  });
  return (
    <Sheet
      open
      sensitive
      onClose={close}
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
      {content}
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
  // 设置页与抽屉沿用宿主同一条功能跳转路径。
  useEffect(() => {
    if (!onJumpToSlot || open !== undefined) return;
    const jump = (event) => onJumpToSlot(event.detail);
    window.addEventListener("moss:key-manager-slot", jump);
    return () => window.removeEventListener("moss:key-manager-slot", jump);
  }, [onJumpToSlot, open]);
  const isOpen = typeof open === "boolean" ? open : drawerState.open;
  if (!isOpen) return null;

  const effectiveFocusId = focusProviderId !== undefined ? focusProviderId : drawerState.focusProviderId;
  const effectiveOpenAdd = openAdd !== undefined ? openAdd : drawerState.openAdd;
  const handleClose = () => {
    closeKeyManagerDrawer();
    onClose?.();
  };

  return (
    <KeyManagerContent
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

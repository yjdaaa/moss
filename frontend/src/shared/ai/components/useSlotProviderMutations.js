// InlineSlotConfigurator 服务商与槽位附带设置变更钩子（换密钥、改地址、删服务商、刷新、改能力、改图/音色/备用）。
import { showConfirm } from "../../../ui/appDialog.js";
import {
  deleteAiProvider,
  isFallbackCloudEgress,
  isRegistryConflict,
  providerModelRefreshSummary,
  providerUpdateBody,
  providerUsedSlots,
  refreshAiProviderModels,
  sameBindingScope,
  selectProviderById,
  slotDisplayName,
  updateAiProvider,
  upsertAiProviderModel,
} from "../aiProviders.js";
import { isDashscopeMultimodalTtsModel } from "../../voice/voiceState.js";
import { confirmDeleteProvider } from "./confirmDeleteProvider.js";
import { LIST_VIEW } from "./slotConfigHelpers.js";

export function createSlotProviderMutations({
  slotId,
  isReadonly,
  snapshot,
  providers,
  revision,
  activeUsedSlots,
  isBound,
  boundProvider,
  currentBinding,
  scopeStale,
  requiredCap,
  requiredCapLabel,
  lastUndoBinding,
  ttsVoiceDraft,
  ttsSpeedDraft,
  ttsPromptDraft,
  setTtsExtrasDirty,
  setView,
  setPendingSelection,
  setLastUndoBinding,
  setTestResult,
  setSwitchResult,
  setStatusMsg,
  setErrorMsg,
  setFlashKeyProviderId,
  flashTimerRef,
  refresh,
  notifyAfterMutation,
  handleMutationError,
  runAction,
  commitSlotBinding,
}) {
  const handleReplaceKey = async (provider, rawKey) => {
    if (isReadonly) return false;
    return runAction(`key-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, providerUpdateBody(provider, revision, {
        key_action: { action: "set", value: rawKey },
      }));
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "替换密钥失败");
        return false;
      }
      await notifyAfterMutation(res);
      setFlashKeyProviderId(provider.id);
      if (flashTimerRef.current) clearTimeout(flashTimerRef.current);
      flashTimerRef.current = setTimeout(() => setFlashKeyProviderId(""), 2200);
      const sharedCount = activeUsedSlots.length;
      setStatusMsg(
        sharedCount > 1
          ? `「${provider.name}」密钥已替换，共 ${sharedCount} 处配置即时生效`
          : `「${provider.name}」密钥已替换并生效`,
      );
      return true;
    });
  };

  const handleEnableProvider = async (provider) => {
    if (isReadonly) return;
    await runAction(`enable-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, providerUpdateBody(provider, revision, { enabled: true }));
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "重新启用失败");
        return;
      }
      await notifyAfterMutation(res);
      setStatusMsg(`已重新启用「${provider.name}」`);
    });
  };

  const handleSaveAddress = (provider, { baseUrl, apiKey, clearKey }) => runAction(`address-${provider.id}`, async () => {
    const res = await updateAiProvider(provider.id, providerUpdateBody(provider, revision, {
      base_url: baseUrl,
      region_id: undefined,
      ...(apiKey ? { key_action: { action: "set", value: apiKey } } : {}),
      ...(clearKey ? { key_action: { action: "clear" } } : {}),
    }));
    if (!res.ok || !res.data?.success) {
      if (isRegistryConflict(res)) await refresh({ silent: true });
      return res;
    }
    await notifyAfterMutation(res);
    const used = [...new Set(activeUsedSlots.map((u) => u.label))].join(" / ");
    const scopeChanged = !sameBindingScope(res.data.result.data.binding_scope, provider.binding_scope);
    setStatusMsg(used && scopeChanged
      ? `地址已保存；「${used}」要各自重新点一次「使用这个模型」才会用新地址`
      : "地址已保存");
    return res;
  });

  const handleClearKey = async (provider) => {
    if (isReadonly) return;
    const ok = await showConfirm(
      `确认清空「${provider.name}」已保存的密钥并改为免密运行吗？`,
      { title: "清空密钥", tone: "warning", confirmText: "清空", cancelText: "取消", defaultFocus: "cancel" },
    );
    if (!ok) return;
    await runAction(`clear-key-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, providerUpdateBody(provider, revision, {
        key_requirement: "optional",
        key_action: { action: "clear" },
      }));
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "清空密钥失败");
        return;
      }
      await notifyAfterMutation(res);
      setStatusMsg(`已清空「${provider.name}」密钥，改为免密运行`);
    });
  };

  const handleDeleteProvider = async (provider) => {
    const used = providerUsedSlots(snapshot, provider.id);
    if (!(await confirmDeleteProvider(provider, used))) return;
    await runAction(`delete-${provider.id}`, async () => {
      const res = await deleteAiProvider(provider.id, revision, { unbindInUse: used.length > 0 });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "删除服务商失败");
        return;
      }
      setView(LIST_VIEW);
      setPendingSelection(null);
      setLastUndoBinding(null);
      setTestResult(null);
      setSwitchResult(null);
      await notifyAfterMutation(res);
      setStatusMsg(`已删除「${provider.name}」`);
    });
  };

  const handleRefreshModels = async (provider) => {
    if (isReadonly || !provider) return;
    await runAction(`refresh-${provider.id}`, async () => {
      const res = await refreshAiProviderModels(provider.id);
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "刷新模型列表失败");
        return;
      }
      await notifyAfterMutation(res);
      setStatusMsg(`「${provider.name}」${providerModelRefreshSummary(provider.protocol, res.data.result)}`);
    });
  };

  const handleUpdateModelCaps = async (provider, model, nextOverrides, successText) => {
    if (isReadonly || !provider || !model) return;
    await runAction(`cap-${model.id}`, async () => {
      const res = await upsertAiProviderModel(provider.id, model.id, {
        display_name: model.display_name ?? null,
        capability_overrides: nextOverrides,
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "更新能力标签失败");
        return;
      }
      await notifyAfterMutation(res);
      if (successText) setStatusMsg(successText);
    });
  };

  const handleQuickMarkCapable = (provider, model) => {
    if (!requiredCap || requiredCap === "jev") return;
    const nextCaps = [...new Set([...(model.capability_overrides ?? model.detected_capabilities ?? []), requiredCap])];
    void handleUpdateModelCaps(
      provider,
      model,
      nextCaps,
      `已将 ${model.id} 标为能做「${requiredCapLabel}」，现在可直接选用`,
    );
  };

  const updateBoundSettings = async (changes, successText) => {
    if (scopeStale) {
      setErrorMsg("服务商地址改过，请先点「使用这个模型」确认新地址，再改这里的设置");
      return false;
    }
    return commitSlotBinding(
      {
        mode: "registry_ref",
        provider_id: boundProvider.id,
        model_id: currentBinding.model_id,
        expected_binding_scope: currentBinding.expected_binding_scope,
        extras: currentBinding.extras || {},
        ...changes,
      },
      successText,
    );
  };

  const handleUndoLastSwitch = async () => {
    if (!lastUndoBinding || isReadonly) return;
    if (await commitSlotBinding(lastUndoBinding, "已撤销上一次切换", { recordUndo: false })) setPendingSelection(null);
  };

  const handleUnbindSlot = async () => {
    if (isReadonly || !isBound) return;
    if (await commitSlotBinding({ mode: "unbound" }, `已清空「${slotDisplayName(slotId)}」模型绑定`)) setPendingSelection(null);
  };

  const handleSaveDrawEditModel = async (nextEditModelId) => {
    if (isReadonly || !boundProvider || !isBound) return;
    const trimmed = String(nextEditModelId || "").trim();
    const nextExtras = { ...(currentBinding.extras || {}) };
    if (!trimmed || trimmed === currentBinding.model_id) delete nextExtras.edit_model_id;
    else nextExtras.edit_model_id = trimmed;
    await updateBoundSettings({ extras: nextExtras }, trimmed ? `改图模型已设为 ${trimmed}` : "改图已恢复跟随生图模型");
  };

  const handleSaveDrawImageDialect = async (nextDialect) => {
    if (isReadonly || !boundProvider || !isBound) return;
    const nextExtras = { ...(currentBinding.extras || {}) };
    if (!nextDialect || nextDialect === "auto") delete nextExtras.image_dialect;
    else nextExtras.image_dialect = nextDialect;
    await updateBoundSettings({ extras: nextExtras }, "已更新出图方式");
  };

  const handleSaveVoiceTtsExtras = async () => {
    if (isReadonly || !boundProvider || !isBound) return;
    const nextExtras = { ...(currentBinding.extras || {}) };
    const voiceVal = ttsVoiceDraft.trim();
    if (voiceVal) nextExtras.voice = voiceVal;
    else delete nextExtras.voice;

    const speedFixed = boundProvider.protocol === "dashscope" && isDashscopeMultimodalTtsModel(currentBinding.model_id);
    if (speedFixed) {
      delete nextExtras.speed;
    } else if (ttsSpeedDraft.trim()) {
      const parsed = Number(ttsSpeedDraft.trim());
      if (!Number.isFinite(parsed) || parsed < 0.5 || parsed > 2.0) {
        setErrorMsg("语速须在 0.5 ～ 2.0 之间");
        return;
      }
      nextExtras.speed = parsed;
    } else {
      delete nextExtras.speed;
    }

    if (boundProvider.protocol === "gpt_sovits") {
      if (/[\u0000-\u001f\u007f-\u009f]/.test(ttsPromptDraft)) {
        setErrorMsg("参考原话不能包含控制字符");
        return;
      }
      const promptTrimmed = ttsPromptDraft.trim();
      if ([...promptTrimmed].length > 500) {
        setErrorMsg("参考原话不能超过 500 个字符");
        return;
      }
      if (promptTrimmed) nextExtras.prompt_text = promptTrimmed;
      else delete nextExtras.prompt_text;
    } else {
      delete nextExtras.prompt_text;
    }

    const ok = await updateBoundSettings({ extras: nextExtras }, "声音设置已保存");
    if (ok) setTtsExtrasDirty(false);
  };

  const handleSelectFallback = async (encodedValue) => {
    if (isReadonly || !boundProvider || !isBound) return;
    if (!encodedValue) {
      await updateBoundSettings({}, "已取消备用大模型");
      return;
    }
    const sepIdx = encodedValue.indexOf("|");
    if (sepIdx <= 0) return;
    const fbProvId = encodedValue.slice(0, sepIdx);
    const fbModelId = encodedValue.slice(sepIdx + 1);
    const fbProv = selectProviderById(providers, fbProvId);
    if (!fbProv || !fbModelId) return;

    const needsCloudEgress = isFallbackCloudEgress(boundProvider, fbProv);
    if (needsCloudEgress) {
      const ok = await showConfirm(
        `当前主模型运行在本机（${boundProvider.name}）。启用云端备用模型（${fbProv.name} · ${fbModelId}）后，主模型出错时本次对话内容会发往该云端服务商。确定启用吗？`,
        {
          title: "确认启用云端备用模型",
          tone: "warning",
          confirmText: "同意并启用",
          cancelText: "取消",
          defaultFocus: "cancel",
        },
      );
      if (!ok) return;
    }

    await updateBoundSettings(
      {
        fallback: {
          provider_id: fbProv.id,
          model_id: fbModelId,
          expected_binding_scope: fbProv.binding_scope,
          cloud_egress_confirmed: needsCloudEgress,
        },
      },
      `已设备用模型：${fbProv.name} · ${fbModelId}`,
    );
  };

  return {
    handleReplaceKey,
    handleEnableProvider,
    handleSaveAddress,
    handleClearKey,
    handleDeleteProvider,
    handleRefreshModels,
    handleUpdateModelCaps,
    handleQuickMarkCapable,
    handleUndoLastSwitch,
    handleUnbindSlot,
    handleSaveDrawEditModel,
    handleSaveDrawImageDialect,
    handleSaveVoiceTtsExtras,
    handleSelectFallback,
  };
}

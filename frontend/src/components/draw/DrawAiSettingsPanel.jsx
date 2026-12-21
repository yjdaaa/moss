import React, { useEffect, useState } from "react";
import { postJson } from "../../api/client.js";
import {
  DRAW_AI_PROVIDERS,
  drawAiErrorMessage,
  drawAiProvider,
  drawAiServiceChanged,
  switchDrawAiProvider,
} from "../../drawAiGenerate.js";
import { DrawAiRegistryChannelBanner } from "./AiProviderRegistryPanel.jsx";

/** 只有桌面主窗口可改设置、测试连接和读取模型，其他端只显示配置状态。 */
export function DrawAiSettingsPanel({ status, onSaved, onOpenRegistry }) {
  const settings = status?.settings || {};
  const canEdit = Boolean(status?.can_edit);
  const [draft, setDraft] = useState(settings);
  const [apiKey, setApiKey] = useState("");
  const [busy, setBusy] = useState("");
  const [message, setMessage] = useState("");
  const [models, setModels] = useState([]);

  useEffect(() => {
    setDraft(status?.settings || {});
    setApiKey("");
  }, [status]);

  if (!status) return <p className="draw-ai-muted">正在读取模型设置…</p>;

  if (!canEdit) {
    return (
      <div className="draw-ai-settings" id="draw-ai-settings-readonly">
        <p className="draw-ai-muted">模型设置只能在电脑端的创作画板里修改，这里只显示是否已配置。</p>
        <DrawAiRegistryChannelBanner status={status} />
        <ul className="draw-ai-settings-summary">
          <li>AI 生图：{settings.enabled ? "已开启" : "未开启"}</li>
          <li>{drawAiProvider(settings.provider).label} 密钥：{status.has_key ? "已填写" : "未填写"}</li>
          <li>生图模型：{settings.image_model || "未选择"}</li>
          <li>改图模型：{settings.edit_model || "同生图模型"}</li>
          <li>SVG 文本模型：{settings.svg_model || "未选择"}</li>
        </ul>
      </div>
    );
  }

  const provider = drawAiProvider(draft.provider);
  const serviceChanged = drawAiServiceChanged(settings, draft);
  const needsNewKey = status.has_key && serviceChanged && !apiKey.trim();
  const keyPlaceholder = provider.id === "openrouter" ? "sk-or-..." : "填写服务商提供的密钥";
  const hasUnsavedConnChanges =
    serviceChanged ||
    Boolean(apiKey.trim()) ||
    String(draft.base_url || "").trim() !== String(settings.base_url || "").trim();
  const testDisabledReason = hasUnsavedConnChanges ? "请先保存修改再测试" : undefined;

  const update = (key, value) => setDraft((prev) => ({ ...prev, [key]: value }));
  const changeConnection = (next) => {
    if (drawAiServiceChanged(draft, next)) setApiKey("");
    setDraft(next);
    setModels([]);
    setMessage("");
  };
  const run = async (label, fn) => {
    setBusy(label);
    setMessage("");
    try {
      await fn();
    } finally {
      setBusy("");
    }
  };
  const save = () =>
    run("save", async () => {
      const payload = { settings: { ...settings, ...draft } };
      if (apiKey.trim()) payload.api_key = apiKey.trim();
      const res = await postJson("/api/draw/ai-settings", payload);
      if (!res.ok || !res.data?.success) {
        setMessage(`保存失败：${drawAiErrorMessage(res)}`);
        return;
      }
      if (apiKey.trim()) setModels([]);
      setApiKey("");
      setMessage("已保存");
      onSaved?.(res.data.result);
    });
  const enableMasterNow = () =>
    run("save", async () => {
      const nextSettings = { ...settings, ...draft, enabled: true };
      const payload = { settings: nextSettings };
      if (apiKey.trim()) payload.api_key = apiKey.trim();
      const res = await postJson("/api/draw/ai-settings", payload);
      if (!res.ok || !res.data?.success) {
        setMessage(`开启失败：${drawAiErrorMessage(res)}`);
        return;
      }
      if (apiKey.trim()) setModels([]);
      setApiKey("");
      setDraft((prev) => ({ ...prev, enabled: true }));
      setMessage("已开启 AI 生图");
      onSaved?.(res.data.result);
    });
  const deleteKey = () =>
    run("delete", async () => {
      const payload = { delete_api_key: true };
      if (serviceChanged) payload.settings = draft;
      const res = await postJson("/api/draw/ai-settings", payload);
      if (!res.ok || !res.data?.success) {
        setMessage(`删除失败：${drawAiErrorMessage(res)}`);
        return;
      }
      setModels([]);
      setMessage(serviceChanged ? "已删除旧密钥并保存新设置" : "已删除密钥");
      onSaved?.(res.data.result);
    });
  const test = () => {
    if (hasUnsavedConnChanges) {
      setMessage("请先保存修改再测试");
      return;
    }
    return run("test", async () => {
      const res = await postJson("/api/draw/ai-test", { action: "test" }, { timeoutMs: 30_000 });
      setMessage(res.ok && res.data?.success ? res.data.result.message : `连接失败：${drawAiErrorMessage(res)}`);
    });
  };
  const loadModels = () => {
    if (hasUnsavedConnChanges) {
      setMessage("请先保存修改再测试");
      return;
    }
    return run("models", async () => {
      const res = await postJson("/api/draw/ai-test", { action: "models" }, { timeoutMs: 30_000 });
      if (!res.ok || !res.data?.success) {
        setMessage(`读取模型失败：${drawAiErrorMessage(res)}`);
        return;
      }
      const list = Array.isArray(res.data.result?.models) ? res.data.result.models : [];
      setModels(list);
      setMessage(provider.id === "openrouter"
        ? `读到 ${list.length} 个图片模型，可在“生图模型”里下拉选择`
        : `读到 ${list.length} 个模型，请按用途选择图片或文本模型`);
    });
  };

  const canOpenRegistry = typeof onOpenRegistry === "function";
  const hasLegacyKey = Boolean(status.has_key);
  const imageBoundToRegistry = status?.draw_image?.binding_mode === "registry_ref";
  const editBoundToRegistry = status?.draw_edit
    ? status.draw_edit.binding_mode === "registry_ref"
    : imageBoundToRegistry;
  const textBoundToRegistry = status?.draw_text?.binding_mode === "registry_ref";
  const imageSlotBoundToRegistry = imageBoundToRegistry && editBoundToRegistry;
  const allBoundToRegistry = imageSlotBoundToRegistry && textBoundToRegistry;
  const legacyRemainingLabel = imageSlotBoundToRegistry && !textBoundToRegistry
    ? "文本与微调"
    : !imageSlotBoundToRegistry && textBoundToRegistry
      ? "生图与改图"
      : "";

  const showRegistryPrimaryGuide = canOpenRegistry && !hasLegacyKey && !allBoundToRegistry;
  const showLegacyMigrationNotice = canOpenRegistry && hasLegacyKey && !allBoundToRegistry;
  const foldLegacyForm = allBoundToRegistry || showRegistryPrimaryGuide;

  const masterToggleRow = (
    <div className="ai-registry-toolbar">
      <label className="checkbox-row draw-label">
        <input
          type="checkbox"
          id="draw-ai-enabled"
          checked={Boolean(draft.enabled)}
          onChange={(e) => update("enabled", e.target.checked)}
        />
        开启 AI 生图（提示词会发给所选服务，按模型计费）
      </label>
      {foldLegacyForm ? (
        <button
          type="button"
          id="draw-ai-settings-save"
          className={showRegistryPrimaryGuide ? "btn btn-ghost" : "primary-button"}
          disabled={Boolean(busy) || needsNewKey}
          title={needsNewKey ? "旧独立配置已切换服务或地址，请展开下方重新填写或删除旧密钥后再保存" : undefined}
          onClick={save}
        >
          {busy === "save" ? "保存中…" : "保存"}
        </button>
      ) : null}
    </div>
  );

  const legacyFormBody = (
    <>
      {legacyRemainingLabel ? (
        <p className="draw-ai-muted" role="note">
          {hasLegacyKey
            ? `当前「${legacyRemainingLabel}」仍在使用下方旧独立配置，可在上方「管理账号与模型」中切换为统一账号。`
            : `当前「${legacyRemainingLabel}」尚未绑定统一账号，推荐在上方「管理账号与模型」中配置。`}
        </p>
      ) : null}
      <label className="draw-ai-field">
        <span>接口协议</span>
        <select
          className="select-input"
          id="draw-ai-provider"
          value={provider.id}
          disabled={Boolean(busy)}
          onChange={(e) => changeConnection(switchDrawAiProvider(draft, e.target.value))}
        >
          {DRAW_AI_PROVIDERS.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}
        </select>
      </label>
      <details className="draw-ai-advanced" open={provider.id !== "openrouter" || draft.base_url !== provider.baseUrl}>
        <summary>高级</summary>
        <label className="draw-ai-field">
          <span>接口地址</span>
          <input
            type="text"
            id="draw-ai-base-url"
            value={draft.base_url ?? provider.baseUrl}
            placeholder={provider.baseUrl}
            disabled={Boolean(busy)}
            onChange={(e) => changeConnection({ ...draft, base_url: e.target.value })}
          />
        </label>
      </details>
      <label className="draw-ai-field">
        <span>{provider.label} 密钥</span>
        <input
          type="password"
          id="draw-ai-api-key"
          autoComplete="new-password"
          value={apiKey}
          disabled={Boolean(busy)}
          placeholder={status.has_key && !serviceChanged ? "已填写（不显示；要更换再填）" : keyPlaceholder}
          onChange={(e) => setApiKey(e.target.value)}
        />
      </label>
      {needsNewKey ? (
        <p className="wb-stale-notice" role="note">已切换服务，请重新填写密钥，或删除旧密钥后保存。</p>
      ) : null}
      <label className="draw-ai-field">
        <span>{imageBoundToRegistry ? `生图模型（已由统一账号接管：${status?.draw_image?.model || "—"}）` : "生图模型"}</span>
        <input
          type="text"
          id="draw-ai-image-model"
          list="draw-ai-image-models"
          value={draft.image_model || ""}
          disabled={Boolean(busy) || imageBoundToRegistry}
          title={imageBoundToRegistry ? "生图通道已由统一账号接管，请在「账号与模型」中修改" : undefined}
          placeholder={`例如 ${provider.imageModel}`}
          onChange={(e) => update("image_model", e.target.value)}
        />
        <datalist id="draw-ai-image-models">
          {models.map((m) => (
            <option key={m.id} value={m.id}>{`${m.name}${m.supports_edit ? "（可改图）" : ""}`}</option>
          ))}
        </datalist>
      </label>
      <label className="draw-ai-field">
        <span>{editBoundToRegistry ? `改图模型（已由统一账号接管：${status?.draw_edit?.model || status?.draw_image?.model || "—"}）` : "改图模型（留空用生图模型）"}</span>
        <input
          type="text"
          id="draw-ai-edit-model"
          list="draw-ai-image-models"
          value={draft.edit_model || ""}
          disabled={Boolean(busy) || editBoundToRegistry}
          title={editBoundToRegistry ? "改图通道已由统一账号接管，请在「账号与模型」中修改" : undefined}
          placeholder={`例如 ${provider.editModel}`}
          onChange={(e) => update("edit_model", e.target.value)}
        />
      </label>
      <label className="draw-ai-field">
        <span>{textBoundToRegistry ? `SVG 文本模型（已由统一账号接管：${status?.draw_text?.model || "—"}）` : "SVG 文本模型（几何标牌与一句话微调）"}</span>
        <input
          type="text"
          id="draw-ai-svg-model"
          value={draft.svg_model || ""}
          disabled={Boolean(busy) || textBoundToRegistry}
          title={textBoundToRegistry ? "文本与微调通道已由统一账号接管，请在「账号与模型」中修改" : undefined}
          list={provider.id === "openrouter" ? undefined : "draw-ai-image-models"}
          placeholder={`例如 ${provider.textModel}`}
          onChange={(e) => update("svg_model", e.target.value)}
        />
      </label>
      <p className="draw-ai-muted">本地规则没识别的微调指令会发给已配置的文本模型解析。首次发送图片重绘前会请你确认。</p>
      <div className="draw-ai-actions">
        {!foldLegacyForm ? (
          <button type="button" id="draw-ai-settings-save" className="primary-button" disabled={Boolean(busy) || needsNewKey} onClick={save}>
            {busy === "save" ? "保存中…" : "保存"}
          </button>
        ) : null}
        <button
          type="button"
          id="draw-ai-settings-test"
          className="btn btn-ghost"
          disabled={Boolean(busy) || !status.has_key || hasUnsavedConnChanges}
          title={testDisabledReason}
          onClick={test}
        >
          {busy === "test" ? "测试中…" : "测试连接"}
        </button>
        <button
          type="button"
          id="draw-ai-settings-models"
          className="btn btn-ghost"
          disabled={Boolean(busy) || !status.has_key || hasUnsavedConnChanges}
          title={testDisabledReason}
          onClick={loadModels}
        >
          {busy === "models" ? "读取中…" : "读取可用模型"}
        </button>
        {status.has_key ? (
          <button type="button" id="draw-ai-settings-delete-key" className="btn btn-ghost" disabled={Boolean(busy)} onClick={deleteKey}>
            {serviceChanged ? "删除旧密钥并保存" : "删除密钥"}
          </button>
        ) : null}
      </div>
      {hasUnsavedConnChanges ? (
        <p className="wb-stale-notice" id="draw-ai-settings-unsaved-hint" role="note">
          请先保存修改再测试
        </p>
      ) : null}
      {!foldLegacyForm && message ? <p className="draw-ai-message" id="draw-ai-settings-message" role="status">{message}</p> : null}
      <p className="draw-ai-muted">测试连接和读取模型只查询账户或模型列表。</p>
    </>
  );

  return (
    <div className="draw-ai-settings" id="draw-ai-settings">
      <DrawAiRegistryChannelBanner
        status={status}
        onOpenRegistry={canOpenRegistry && !showRegistryPrimaryGuide && !showLegacyMigrationNotice ? onOpenRegistry : undefined}
        onEnableDrawAi={!settings.enabled && !needsNewKey && !busy ? enableMasterNow : undefined}
      />
      {showRegistryPrimaryGuide ? (
        <div className="ai-registry-banner" id="draw-ai-registry-guide" role="region" aria-label="账号与模型入口">
          <div className="ai-registry-banner-rows">
            <strong>{legacyRemainingLabel ? `在「账号与模型」中补全${legacyRemainingLabel}配置` : "在「账号与模型」中统一配置模型"}</strong>
            <span className="draw-ai-muted">
              {legacyRemainingLabel
                ? `「${legacyRemainingLabel}」尚未绑定统一账号；填一次密钥即可与画板、激光调参、语音共用。`
                : "填一次 API Key 或连接本机模型，画板生图、改图与文本微调可直接使用。"}
            </span>
          </div>
          <button
            type="button"
            id="draw-ai-registry-guide-btn"
            className="primary-button"
            onClick={onOpenRegistry}
          >
            管理账号与模型
          </button>
        </div>
      ) : null}
      {showLegacyMigrationNotice ? (
        <div className="ai-registry-banner" id="draw-ai-legacy-migrate-notice" role="status">
          <div className="ai-registry-banner-rows">
            <strong>
              {legacyRemainingLabel
                ? `「${legacyRemainingLabel}」仍在使用旧独立密钥`
                : "当前仍在使用旧独立密钥配置"}
            </strong>
            <span className="draw-ai-muted">
              可前往「账号与模型」的「维护 ▾ → 从旧配置导入」导入旧密钥并绑定画板，导入前不影响当前使用。
            </span>
          </div>
          <button
            type="button"
            id="draw-ai-legacy-migrate-btn"
            className="primary-button"
            onClick={onOpenRegistry}
          >
            前往导入并迁移
          </button>
        </div>
      ) : null}
      {masterToggleRow}
      {foldLegacyForm ? (
        <>
          {message ? <p className="draw-ai-message" id="draw-ai-settings-message" role="status">{message}</p> : null}
          <details className="ai-registry-legacy-fold" id="draw-ai-legacy-fold">
            <summary>
              {allBoundToRegistry
                ? "旧独立配置（生图与文本均已由上方统一账号接管，一般无需修改）"
                : "旧独立配置（仅兼容或排障时展开）"}
            </summary>
            <div className="ai-registry-legacy-body">{legacyFormBody}</div>
          </details>
        </>
      ) : (
        legacyFormBody
      )}
    </div>
  );
}

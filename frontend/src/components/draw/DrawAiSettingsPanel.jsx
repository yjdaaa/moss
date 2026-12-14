import React, { useEffect, useState } from "react";
import { postJson } from "../../api/client.js";
import { drawAiErrorMessage } from "../../drawAiGenerate.js";

/**
 * 「AI 生图」弹窗里的「模型设置」页（DA-09a，设计 §2.1）。只接 OpenRouter：开关、密钥（只显示是否已填）、
 * 生图模型与 SVG 文本模型（可从 OpenRouter 读取图片模型列表）、测试连接；接口地址收在“高级”里。
 * 不是桌面主窗口时只读显示是否已配置。
 */
export function DrawAiSettingsPanel({ status, onSaved }) {
  const settings = status?.settings || {};
  const canEdit = Boolean(status?.can_edit);
  const [draft, setDraft] = useState(settings);
  const [apiKey, setApiKey] = useState("");
  const [busy, setBusy] = useState("");
  const [message, setMessage] = useState("");
  const [models, setModels] = useState([]);

  useEffect(() => {
    setDraft(status?.settings || {});
  }, [status]);

  if (!status) return <p className="draw-ai-muted">正在读取模型设置…</p>;

  if (!canEdit) {
    return (
      <div className="draw-ai-settings" id="draw-ai-settings-readonly">
        <p className="draw-ai-muted">模型设置只能在电脑端的创作画板里修改，这里只显示是否已配置。</p>
        <ul className="draw-ai-settings-summary">
          <li>AI 生图：{settings.enabled ? "已开启" : "未开启"}</li>
          <li>OpenRouter 密钥：{status.has_key ? "已填写" : "未填写"}</li>
          <li>生图模型：{settings.image_model || "未选择"}</li>
          <li>改图模型：{settings.edit_model || "同生图模型"}</li>
          <li>SVG 文本模型：{settings.svg_model || "未选择"}</li>
        </ul>
      </div>
    );
  }

  const hasUnsavedConnChanges =
    Boolean(apiKey.trim()) ||
    String(draft.base_url || "").trim() !== String(settings.base_url || "").trim();
  const testDisabledReason = hasUnsavedConnChanges ? "请先保存修改再测试" : undefined;

  const update = (key, value) => setDraft((prev) => ({ ...prev, [key]: value }));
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
      setApiKey("");
      setMessage("已保存");
      onSaved?.(res.data.result);
    });
  const deleteKey = () =>
    run("delete", async () => {
      const res = await postJson("/api/draw/ai-settings", { delete_api_key: true });
      if (!res.ok || !res.data?.success) {
        setMessage(`删除失败：${drawAiErrorMessage(res)}`);
        return;
      }
      setMessage("已删除密钥");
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
      setMessage(`读到 ${list.length} 个图片模型，可在“生图模型”里下拉选择`);
    });
  };

  return (
    <div className="draw-ai-settings" id="draw-ai-settings">
      <label className="checkbox-row draw-label">
        <input
          type="checkbox"
          id="draw-ai-enabled"
          checked={Boolean(draft.enabled)}
          onChange={(e) => update("enabled", e.target.checked)}
        />
        开启 AI 生图（提示词会发给 OpenRouter，按模型计费）
      </label>
      <label className="draw-ai-field">
        <span>OpenRouter 密钥</span>
        <input
          type="password"
          id="draw-ai-api-key"
          autoComplete="new-password"
          value={apiKey}
          placeholder={status.has_key ? "已填写（不显示；要更换再填）" : "sk-or-..."}
          onChange={(e) => setApiKey(e.target.value)}
        />
      </label>
      <label className="draw-ai-field">
        <span>生图模型</span>
        <input
          type="text"
          id="draw-ai-image-model"
          list="draw-ai-image-models"
          value={draft.image_model || ""}
          placeholder="点「读取可用模型」后下拉选择"
          onChange={(e) => update("image_model", e.target.value)}
        />
        <datalist id="draw-ai-image-models">
          {models.map((m) => (
            <option key={m.id} value={m.id}>{`${m.name}${m.supports_edit ? "（可改图）" : ""}`}</option>
          ))}
        </datalist>
      </label>
      <label className="draw-ai-field">
        <span>改图模型（可选，空着就用生图模型；要选列表里标“可改图”的）</span>
        <input
          type="text"
          id="draw-ai-edit-model"
          list="draw-ai-image-models"
          value={draft.edit_model || ""}
          placeholder="空着用生图模型"
          onChange={(e) => update("edit_model", e.target.value)}
        />
      </label>
      <label className="draw-ai-field">
        <span>SVG 文本模型（几何标牌用）</span>
        <input
          type="text"
          id="draw-ai-svg-model"
          value={draft.svg_model || ""}
          placeholder="填 OpenRouter 上的文本模型名"
          onChange={(e) => update("svg_model", e.target.value)}
        />
      </label>
      <details className="draw-ai-advanced">
        <summary>高级</summary>
        <label className="draw-ai-field">
          <span>接口地址</span>
          <input
            type="text"
            id="draw-ai-base-url"
            value={draft.base_url || ""}
            onChange={(e) => update("base_url", e.target.value)}
          />
        </label>
      </details>
      <div className="draw-ai-actions">
        <button type="button" id="draw-ai-settings-save" className="primary-button" disabled={Boolean(busy)} onClick={save}>
          {busy === "save" ? "保存中…" : "保存"}
        </button>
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
            删除密钥
          </button>
        ) : null}
      </div>
      {hasUnsavedConnChanges ? (
        <p className="wb-stale-notice" id="draw-ai-settings-unsaved-hint" role="note">
          请先保存修改再测试
        </p>
      ) : null}
      {message ? <p className="draw-ai-message" id="draw-ai-settings-message" role="status">{message}</p> : null}
      <p className="draw-ai-muted">测试连接与读取模型只查询账户和模型列表，不产生费用；生成图片按所选模型计费。</p>
    </div>
  );
}

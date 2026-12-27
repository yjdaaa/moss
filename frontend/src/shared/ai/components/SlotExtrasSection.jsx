import React from "react";
import { ChevronRight } from "lucide-react";
import { Button, Field } from "../../../ui/index.js";
import {
  allowedImageDialectsForProtocol,
  bindingScopeStale,
  isFallbackCloudEgress,
  isProviderAllowedForSlot,
  partitionSlotModels,
  selectProviderById,
  slotAllowsFallback,
  slotModelMatch,
} from "../aiProviders.js";
import { isDashscopeMultimodalTtsModel } from "../../voice/voiceState.js";
import { ElevenLabsVoiceField } from "./ElevenLabsVoiceField.jsx";
import "./aiModels.css";

/** 槽位专属设置区：画板改图与方言、TTS 声音参数、对话备用大模型。 */
export function SlotExtrasSection({
  slotId,
  screen,
  effectiveForEdit,
  isBound,
  boundProvider,
  activeProvider,
  currentBinding,
  providers,
  effectiveCatalog,
  pendingSelection,
  pendingProvider,
  isReadonly,
  busyTag,
  controlsBusy,
  editModelInput,
  setEditModelInput,
  onSaveDrawEditModel,
  onSaveDrawImageDialect,
  ttsVoiceDraft,
  setTtsVoiceDraft,
  ttsSpeedDraft,
  setTtsSpeedDraft,
  ttsPromptDraft,
  setTtsPromptDraft,
  ttsExtrasDirty,
  setTtsExtrasDirty,
  onSaveVoiceTtsExtras,
  onSelectFallback,
}) {
  if (!isBound || !boundProvider || effectiveForEdit) return null;
  if (slotAllowsFallback(slotId, effectiveCatalog) ? screen !== "list" : activeProvider?.id !== boundProvider.id) return null;

  if (slotId === "draw_image") {
    const editPart = partitionSlotModels("draw_image", boundProvider, { forEdit: true });
    const currentGenModelObj = [...partitionSlotModels("draw_image", boundProvider).matched, ...(boundProvider.models || [])]
      .find((m) => m.id === currentBinding.model_id);
    const genSupportsEdit = Boolean(
      currentGenModelObj && slotModelMatch("draw_image", currentGenModelObj, { forEdit: true }) === "match",
    );
    const savedEditModel = currentBinding.extras?.edit_model_id || "";
    const allowedDialects = allowedImageDialectsForProtocol(boundProvider.protocol);
    const savedDialect = currentBinding.extras?.image_dialect || "auto";

    return (
      <div className="m-ai-extras">
        <div className="m-ai-extra-card">
          <div className="m-ai-extra-head">
            <strong>参考改图模型</strong>
            <span className="m-ai-note">留空则默认与生图用同一个模型</span>
          </div>
          {!genSupportsEdit && !savedEditModel ? (
            <p className="m-ai-note is-warn" role="status">
              当前生图模型 {currentBinding.model_id} 未标注改图能力，建议在下方单独选一个可改图模型。
            </p>
          ) : null}
          <div className="m-ai-extra-row">
            <select
              className="m-ai-select"
              aria-label="参考改图模型"
              value={savedEditModel}
              disabled={isReadonly || Boolean(busyTag)}
              onChange={(e) => void onSaveDrawEditModel(e.target.value)}
            >
              <option value="">跟随生图模型（{currentBinding.model_id}）</option>
              {savedEditModel && !editPart.matched.some((m) => m.id === savedEditModel) ? (
                <option value={savedEditModel}>{savedEditModel}（当前已设）</option>
              ) : null}
              {editPart.matched.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.display_name && m.display_name !== m.id ? `${m.id} · ${m.display_name}` : m.id}
                </option>
              ))}
            </select>
            {!isReadonly ? (
              <div className="m-ai-inline-row">
                <div className="m-ai-grow">
                  <Field
                    type="text"
                    inputClassName="m-mono"
                    placeholder="或手填改图模型 ID"
                    value={editModelInput}
                    disabled={Boolean(busyTag)}
                    onChange={setEditModelInput}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        void onSaveDrawEditModel(editModelInput);
                      }
                    }}
                  />
                </div>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={Boolean(busyTag) || editModelInput.trim() === savedEditModel}
                  onClick={() => void onSaveDrawEditModel(editModelInput)}
                >
                  使用这个改图模型
                </Button>
              </div>
            ) : null}
          </div>
          {allowedDialects.length > 1 ? (
            <details className="m-ai-advanced" data-image-dialect-details="true">
              <summary>
                <ChevronRight size={14} className="m-ai-fold-chev" aria-hidden="true" />
                <span>高级：出图方式</span>
              </summary>
              <label className="m-ai-field-label">
                <span>接口方言</span>
                <select
                  className="m-ai-select"
                  aria-label="出图方式"
                  value={savedDialect}
                  disabled={isReadonly || Boolean(busyTag)}
                  onChange={(e) => void onSaveDrawImageDialect(e.target.value)}
                >
                  {allowedDialects.map((opt) => (
                    <option key={opt.id} value={opt.id}>{opt.label}</option>
                  ))}
                </select>
              </label>
            </details>
          ) : null}
        </div>
      </div>
    );
  }

  if (slotId === "voice_tts") {
    if (pendingSelection && pendingProvider) {
      return (
        <div className="m-ai-extras">
          <div className="m-ai-extra-card" data-tts-extras-locked="true">
            <div className="m-ai-extra-head">
              <strong>声音参数</strong>
              <span className="m-ai-note" data-pending-lock-hint="true">确认模型后可设置音色与语速</span>
            </div>
          </div>
        </div>
      );
    }
    const speedFixed = boundProvider.protocol === "dashscope" && isDashscopeMultimodalTtsModel(currentBinding.model_id);
    const voicePlaceholder = boundProvider.protocol === "dashscope"
      ? "默认 Cherry"
      : boundProvider.protocol === "doubao_ws"
        ? "如 zh_female_vv_uranus_bigtts"
        : boundProvider.protocol === "edge_tts"
          ? "如 zh-CN-XiaoxiaoNeural"
          : boundProvider.protocol === "gpt_sovits"
            ? "服务端参考音频路径（IndexTTS 可填 default）"
            : boundProvider.protocol === "fish_audio"
              ? "Fish 音色 ID，留空用默认音色"
              : "默认 alloy";
    return (
      <div className="m-ai-extras">
        <div className="m-ai-extra-card">
          <div className="m-ai-extra-head">
            <strong>声音参数</strong>
            {!isReadonly ? (
              <Button
                variant="pri"
                size="sm"
                disabled={Boolean(busyTag) || !ttsExtrasDirty}
                onClick={() => void onSaveVoiceTtsExtras()}
              >
                保存声音设置
              </Button>
            ) : null}
          </div>
          <div className="m-ai-extra-grid">
            {boundProvider.protocol === "elevenlabs" ? (
              <ElevenLabsVoiceField
                key={boundProvider.id}
                providerId={boundProvider.id}
                value={ttsVoiceDraft}
                disabled={isReadonly || Boolean(busyTag)}
                onChange={(voice) => {
                  setTtsVoiceDraft(voice);
                  setTtsExtrasDirty(true);
                }}
              />
            ) : boundProvider.protocol === "deepgram" ? null : (
              <Field
                type="text"
                label="音色"
                value={ttsVoiceDraft}
                placeholder={voicePlaceholder}
                disabled={isReadonly || Boolean(busyTag)}
                onChange={(val) => {
                  setTtsVoiceDraft(val);
                  setTtsExtrasDirty(true);
                }}
              />
            )}
            <Field
              type="number"
              label="语速（0.5 ～ 2.0）"
              min="0.5"
              max="2.0"
              step="0.05"
              value={speedFixed ? "" : ttsSpeedDraft}
              placeholder={speedFixed ? "当前模型固定语速" : "1.0"}
              disabled={isReadonly || Boolean(busyTag) || speedFixed}
              onChange={(val) => {
                setTtsSpeedDraft(val);
                setTtsExtrasDirty(true);
              }}
            />
          </div>
          {boundProvider.protocol === "gpt_sovits" ? (
            <Field
              type="text"
              label="参考原话（可选，最多 500 字）"
              value={ttsPromptDraft}
              placeholder="填参考音频里说的那句话（IndexTTS 可留空）"
              disabled={isReadonly || Boolean(busyTag)}
              onChange={(val) => {
                setTtsPromptDraft(val);
                setTtsExtrasDirty(true);
              }}
            />
          ) : null}
          {boundProvider.protocol === "deepgram" ? (
            <p className="m-ai-note is-warn">Deepgram 只有英文朗读，念不了中文；换音色请在上方换模型。</p>
          ) : null}
          {boundProvider.protocol === "elevenlabs" ? (
            <p className="m-ai-note">语速实际范围 0.7 ～ 1.2；免费账号用不了音色库里的音色，提示用不了时请刷新后另选。</p>
          ) : null}
          {speedFixed ? (
            <p className="m-ai-note">该模型仅支持系统音色，语速调节不生效。</p>
          ) : null}
        </div>
      </div>
    );
  }

  if (slotAllowsFallback(slotId, effectiveCatalog)) {
    const fb = currentBinding.fallback || null;
    const fbValue = fb?.provider_id && fb?.model_id ? `${fb.provider_id}|${fb.model_id}` : "";
    const fbProv = fb?.provider_id ? selectProviderById(providers, fb.provider_id) : null;
    const eligibleGroups = providers
      .filter((p) => (
        p.enabled
        && isProviderAllowedForSlot(slotId, p, effectiveCatalog)
        && (p.has_key || p.key_requirement === "optional")
      ))
      .map((p) => {
        const models = partitionSlotModels(slotId, p).matched.filter(
          (m) => !(p.id === boundProvider.id && m.id === currentBinding.model_id),
        );
        return { provider: p, models };
      })
      .filter((g) => g.models.length > 0);
    const hasSavedOptionInGroups = !fbValue || eligibleGroups.some(
      (g) => g.provider.id === fb.provider_id && g.models.some((m) => m.id === fb.model_id),
    );
    const fallbackStale = bindingScopeStale(fb, fbProv);
    const isCloudEgressActive = Boolean(fbProv && !fallbackStale && isFallbackCloudEgress(boundProvider, fbProv));

    return (
      <div className="m-ai-extras">
        <div className="m-ai-extra-card">
          <div className="m-ai-extra-head">
            <strong>备用大模型</strong>
            <span className="m-ai-note">主模型出错时换它顶上；已经开始回答或动过工具就不换</span>
          </div>
          <label className="m-ai-field-label">
            <select
              className="m-ai-select"
              aria-label="备用大模型"
              value={fbValue}
              disabled={isReadonly || Boolean(busyTag)}
              onChange={(e) => void onSelectFallback(e.target.value)}
            >
              <option value="">不设备用</option>
              {!hasSavedOptionInGroups && fbValue ? (
                <option value={fbValue}>
                  {fbProv?.name || fb.provider_id} · {fb.model_id}（当前已设）
                </option>
              ) : null}
              {eligibleGroups.map(({ provider: p, models }) => (
                <optgroup key={p.id} label={p.name}>
                  {models.map((m) => (
                    <option key={`${p.id}|${m.id}`} value={`${p.id}|${m.id}`}>
                      {m.id}
                    </option>
                  ))}
                </optgroup>
              ))}
            </select>
          </label>
          {fallbackStale ? (
            <div className="m-ai-keybar-row" data-fallback-stale="true">
              <p className="m-ai-note is-warn m-ai-grow" role="status">
                备用服务商「{fbProv.name}」的地址改过，重新确认前不会切到它。
              </p>
              {!isReadonly ? (
                <Button
                  variant="ghost"
                  size="sm"
                  data-reconfirm-fallback="true"
                  disabled={controlsBusy}
                  onClick={() => void onSelectFallback(fbValue)}
                >
                  重新确认备用
                </Button>
              ) : null}
            </div>
          ) : null}
          {isCloudEgressActive ? (
            <p className="m-ai-note is-warn">
              已确认：本机主模型出错时，本次请求会切换到云端「{fbProv.name}」。
            </p>
          ) : null}
        </div>
      </div>
    );
  }

  return null;
}

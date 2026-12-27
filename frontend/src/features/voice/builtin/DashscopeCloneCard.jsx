import React, { useRef, useState } from "react";
import { Upload, RefreshCw } from "lucide-react";
import { aiProviderErrorMessage, bindingScopeStale, fetchAiProviders, selectProviderById, setAiSlotBinding } from "../../../shared/ai/aiProviders.js";
import { applyAiRegistryMutationResult } from "../../../shared/ai/aiRegistryStore.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { inferDashscopeVoiceTargetModel, isDashscopeMultimodalTtsModel, voiceErrorText } from "../../../shared/voice/voiceState.js";

async function bindVoice(binding, voice) {
  const res = await fetchAiProviders();
  if (!res.ok || !res.data?.success) throw new Error(aiProviderErrorMessage(res));
  const { registry_revision, slots, providers } = res.data.result;
  const slot = slots?.voice_tts;
  const provider = selectProviderById(providers, binding.provider_id);
  // 复刻可能持续数十秒，期间即使只改了语速，也不能拿旧快照覆盖新绑定。
  if (
    registry_revision !== binding.registry_revision ||
    slot?.mode !== "registry_ref" ||
    slot.provider_id !== binding.provider_id ||
    slot.model_id !== binding.model_id ||
    provider?.protocol !== "dashscope" ||
    !provider.binding_scope
  ) {
    throw new Error("模型配置已变化，请刷新后重新选择音色");
  }
  // 换音色不能顺带认下供应商的新地址
  if (bindingScopeStale(slot, provider)) throw new Error("供应商地址改过，请先点「使用这个模型」确认新地址，再选音色");
  const saved = await setAiSlotBinding(
    "voice_tts",
    {
      mode: "registry_ref",
      provider_id: slot.provider_id,
      model_id: slot.model_id,
      expected_binding_scope: slot.expected_binding_scope,
      extras: { ...slot.extras, voice },
    },
    registry_revision,
  );
  if (!saved.ok || !saved.data?.success) throw new Error(aiProviderErrorMessage(saved));
  return saved;
}

export function DashscopeCloneCard({ binding, builtin }) {
  const fileRef = useRef(null);
  const [pending, setPending] = useState("");
  const [voices, setVoices] = useState(null);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [preview, setPreview] = useState("");
  const target = { provider_id: binding.provider_id, model: binding.model_id };
  const disabled = Boolean(pending || builtin.busy || !binding.enabled || !binding.has_key);

  if (isDashscopeMultimodalTtsModel(binding.model_id)) {
    return (
      <div className="voice-dashscope-clone-card" id="voice-dashscope-clone">
        <p className="voice-muted">
          当前千问模型仅支持系统音色。要复刻声音，请在上方改选支持复刻的模型（如 qwen-audio-3.1-tts-flash）。
        </p>
      </div>
    );
  }

  const run = async (action, file, selectedVoice) => {
    setPending(action);
    setMessage("");
    setError("");
    setPreview("");
    try {
      if (action === "list") {
        const result = await voiceApi.ttsClonedVoices(target);
        if (!result.ok) throw new Error(result.detail);
        const matches = result.voices.filter(
          (v) =>
            (v.target_model || inferDashscopeVoiceTargetModel(v.voice_id)).toLowerCase() ===
            target.model.toLowerCase(),
        );
        setVoices(matches);
        if (!matches.length) setMessage("当前模型还没有复刻音色");
        return;
      }
      let voice = selectedVoice;
      if (file) {
        if (file.size > 7 * 1024 * 1024) throw new Error("参考录音不能超过 7 MB");
        const audio_base64 = await new Promise((resolve, reject) => {
          const reader = new FileReader();
          reader.onload = () => resolve(reader.result);
          reader.onerror = () => reject(reader.error);
          reader.readAsDataURL(file);
        });
        const result = await voiceApi.ttsVoiceClone({
          ...target,
          audio_base64,
          file_name: file.name,
          ...(binding.speed != null ? { speed: binding.speed } : {}),
        });
        if (!result.ok || !result.voice_id) throw new Error(result.detail || "复刻失败");
        voice = result.voice_id;
        setVoices(null);
        setMessage(`已复刻 ${voice}`);
        setPreview(result.audio_data_url || "");
        if (result.preview_ok === false) {
          setError(result.detail);
          return;
        }
      }
      const saved = await bindVoice(binding, voice);
      await applyAiRegistryMutationResult(saved, { sync: false, slot: "voice_tts" });
      setMessage(`已将复刻音色 ${voice} 保存并绑定`);
      await builtin.refresh?.();
    } catch (err) {
      setError(voiceErrorText(err));
    } finally {
      setPending("");
    }
  };

  return (
    <div className="voice-stack voice-dashscope-clone-card" id="voice-dashscope-clone">
      <div className="voice-dashscope-clone-head">
        <b>千问声音复刻</b>
        {binding.voice ? <span className="voice-inuse-pill">当前音色 {binding.voice}</span> : null}
      </div>
      <small className="voice-muted">
        录音会上传到当前百炼账号。请选择自有或已获授权的单人录音（WAV、MP3 或 M4A，最多 7 MB）。复刻并试听成功后自动绑定，原有语速设置会保留。
      </small>
      <div className="voice-inline voice-actions">
        <input
          ref={fileRef}
          hidden
          type="file"
          accept=".wav,.mp3,.m4a"
          disabled={disabled}
          id="voice-builtin-voice-clone-input-tts"
          onChange={(event) => {
            const file = event.target.files?.[0];
            event.target.value = "";
            if (file) void run("clone", file);
          }}
        />
        <button
          type="button"
          className="btn btn-primary btn-sm"
          disabled={disabled}
          onClick={() => fileRef.current?.click()}
        >
          <Upload size={13} aria-hidden="true" />
          {pending === "clone" ? "正在复刻…" : "上传录音复刻并绑定"}
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          disabled={disabled}
          onClick={() => void run("list")}
        >
          <RefreshCw size={13} className={pending === "list" ? "voice-spin" : undefined} aria-hidden="true" />
          {pending === "list" ? "读取中…" : "读取复刻音色"}
        </button>
        {voices?.length > 0 && (
          <select
            aria-label="绑定复刻音色"
            className="text-input"
            disabled={disabled}
            value=""
            onChange={(event) => void run("bind", null, event.target.value)}
          >
            <option disabled value="">
              选择音色并绑定
            </option>
            {voices.map((v) => {
              const ready = /^(OK|PUBLISHED|SUCCESS|SUCCEEDED)$/i.test(v.status);
              return (
                <option key={v.voice_id} value={v.voice_id} disabled={!ready}>
                  {v.voice_id}
                  {!ready && "（处理中）"}
                </option>
              );
            })}
          </select>
        )}
      </div>
      {preview && <audio controls src={preview} />}
      {message && (
        <span className="voice-ok" role="status">
          {message}
        </span>
      )}
      {error && (
        <span className="voice-bad" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

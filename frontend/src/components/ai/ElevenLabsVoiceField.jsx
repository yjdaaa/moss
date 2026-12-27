import React, { useState } from "react";
import { voiceApi } from "../../shared/voice/voiceApi.js";

/** ElevenLabs 音色：点「刷新音色」才拉取账号里的音色列表（免费，不合成），没拉取前可直接填音色 ID。 */
export function ElevenLabsVoiceField({ providerId, value, disabled, onChange }) {
  const [voices, setVoices] = useState(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const refresh = async () => {
    setBusy(true);
    setError("");
    try {
      const result = await voiceApi.ttsClonedVoices({ provider_id: providerId });
      if (result?.ok) setVoices(result.voices);
      else setError(result?.detail || "没能读取音色列表，请稍后重试");
    } catch (err) {
      setError(err.message || "没能读取音色列表，请稍后重试");
    } finally {
      setBusy(false);
    }
  };

  const unlisted = value && voices && !voices.some((voice) => voice.voice_id === value);
  return (
    <div className="ai-inline-field">
      <span>音色</span>
      {voices ? (
        <select
          className="select-input"
          aria-label="音色"
          value={value}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
        >
          <option value="">默认音色</option>
          {unlisted ? <option value={value}>{value}（不在账号音色里）</option> : null}
          {voices.map((voice) => (
            <option key={voice.voice_id} value={voice.voice_id}>{voice.name}</option>
          ))}
        </select>
      ) : (
        <input
          type="text"
          className="text-input"
          aria-label="音色"
          value={value}
          placeholder="音色 ID，留空用默认音色"
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
        />
      )}
      <button type="button" className="btn btn-ghost btn-sm" disabled={disabled || busy} onClick={() => void refresh()}>
        {busy ? "正在读取…" : "刷新音色"}
      </button>
      {error ? <p className="ai-inline-note is-warn" role="alert">{error}</p> : null}
    </div>
  );
}

import React, { useState } from "react";
import { Button, Field } from "../../../ui/index.js";
import { voiceApi } from "../../voice/voiceApi.js";
import "./aiModels.css";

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
    <div className="m-ai-field-label">
      <span>音色</span>
      <div className="m-ai-inline-row">
        {voices ? (
          <select
            className="m-ai-select m-ai-grow"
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
          <div className="m-ai-grow">
            <Field
              type="text"
              aria-label="音色"
              value={value}
              placeholder="音色 ID，留空用默认音色"
              disabled={disabled}
              onChange={(val) => onChange(val)}
            />
          </div>
        )}
        <Button variant="ghost" size="sm" busy={busy} disabled={disabled || busy} onClick={() => void refresh()}>
          {busy ? "正在读取…" : "刷新音色"}
        </Button>
      </div>
      {error ? <p className="m-ai-note is-warn" role="alert">{error}</p> : null}
    </div>
  );
}

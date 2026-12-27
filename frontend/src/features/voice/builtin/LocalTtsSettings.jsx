import React, { useCallback, useEffect, useRef, useState } from "react";
import { Play, Square } from "lucide-react";
import { Button, LinkButton } from "../../../ui/index.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { focusVoiceGroup, useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";
import {
  QWEN3_TTS_1_7B_SPEED_OPTIONS,
  isAudioCppTtsModel,
  localModelSettingsError,
  localTtsSpeedFixed,
  localTtsSpeakerGroups,
  normalizeQwen3Tts17bSpeed,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import "./builtinModels.css";

/**
 * 语音合成模型包下方的本地合成音色、离线克隆参考录音与语速（版本三）：
 * - 多音色模型按名称下拉选择（读不到时退回编号框）；单音色模型隐藏音色栏；
 * - 离线声音克隆模型只读显示参考录音并跳到「本机声音克隆」更换；
 * - 音色下拉改了立即保存；语速随组底“保存”；不支持调语速的模型不显示语速框。
 */
export function LocalTtsSettings({
  form,
  update,
  models,
  voices,
  local = null,
  onBrowse,
  onPickSpeaker = null,
  speakerSaving = false,
  onSpeakerNameChange = null,
  onTrialErrorChange = null,
}) {
  const model = models.find((item) => item.kind === "tts" && item.id === form.tts_model) || null;
  const isCloneModel = isAudioCppTtsModel(model);
  const speedFixed = localTtsSpeedFixed(model);
  const cloneRef = local?.tts_clone_ref || null;
  const cloneConfigured = Boolean(cloneRef?.configured);
  const cloneTranscript = String(cloneRef?.transcript || "");

  const [catalog, setCatalog] = useState({ modelId: "", speakers: null });
  const [trial, setTrial] = useState({ state: "idle", text: "" });
  const audioRef = useRef(null);
  const trialSeqRef = useRef(0);

  const stopAudio = useCallback(() => {
    if (audioRef.current) {
      try {
        audioRef.current.pause();
        audioRef.current.src = "";
      } catch {
        // 忽略释放异常
      }
      audioRef.current = null;
    }
  }, []);
  useEffect(() => () => stopAudio(), [stopAudio]);

  const modelId = voices ? form.tts_model : "";
  useEffect(() => {
    if (!modelId) return undefined;
    let alive = true;
    voiceApi
      .localTtsVoices(modelId)
      .then((res) => {
        if (alive) setCatalog({ modelId, speakers: Array.isArray(res?.speakers) ? res.speakers : null });
      })
      .catch(() => {
        if (alive) setCatalog({ modelId, speakers: null });
      });
    return () => { alive = false; };
  }, [modelId]);

  const cancelPendingTrial = useCallback(() => {
    trialSeqRef.current += 1;
    stopAudio();
    setTrial({ state: "idle", text: "" });
  }, [stopAudio]);

  const surfaceVisible = useVoiceSurfaceVisible();
  useEffect(() => {
    if (!surfaceVisible) cancelPendingTrial();
  }, [surfaceVisible, cancelPendingTrial]);

  useEffect(() => {
    cancelPendingTrial();
  }, [form.tts_model, form.tts_speaker, form.tts_speed, cancelPendingTrial]);

  const speakers = catalog.modelId === modelId ? catalog.speakers : null;
  const groups = speakers ? localTtsSpeakerGroups(speakers, form.tts_speaker) : null;
  const currentSpeakerName = speakers?.find((sp) => String(sp.id) === String(form.tts_speaker))?.name || "";
  useEffect(() => {
    onSpeakerNameChange?.(currentSpeakerName);
  }, [currentSpeakerName, onSpeakerNameChange]);
  useEffect(() => {
    onTrialErrorChange?.(trial.state === "error" ? trial.text : "");
  }, [trial.state, trial.text, onTrialErrorChange]);
  const pickSpeaker = (value) => {
    if (!onPickSpeaker) { update("tts_speaker", value); return; }
    onPickSpeaker(value);
  };

  const tryVoice = async () => {
    if (trial.state === "playing") {
      trialSeqRef.current += 1;
      stopAudio();
      setTrial({ state: "idle", text: "" });
      return;
    }
    const seq = ++trialSeqRef.current;
    stopAudio();
    setTrial({
      state: "loading",
      text: isCloneModel ? "正在按参考录音合成试听（首次加载模型约需数秒）…" : speedFixed ? "正在按当前音色合成…" : "正在按当前音色和语速合成…",
    });
    try {
      const speed = speedFixed
        ? 1
        : Number(form.tts_model === "qwen3_tts_1_7b" ? normalizeQwen3Tts17bSpeed(form.tts_speed) : form.tts_speed);
      const res = await voiceApi.localTtsPreview(
        form.tts_model,
        voices ? Number(form.tts_speaker) : 0,
        speed,
        isCloneModel ? cloneTranscript : undefined,
      );
      if (seq !== trialSeqRef.current) return;
      const url = res?.audio_data_url || "";
      if (!url) throw new Error("没有拿到试听音频");
      const audio = new Audio(url);
      audioRef.current = audio;
      const done = () => {
        if (audioRef.current === audio && seq === trialSeqRef.current) setTrial({ state: "idle", text: "" });
      };
      audio.onended = done;
      audio.onerror = done;
      const rate = speedFixed ? "" : `（${Number(res.speed ?? speed).toFixed(2).replace(/0$/, "")}x）`;
      setTrial({ state: "playing", text: `正在播放：“${res.sample_text || ""}”${rate}` });
      await audio.play();
    } catch (err) {
      if (seq !== trialSeqRef.current) return;
      stopAudio();
      setTrial({ state: "error", text: `试听失败：${voiceErrorText(err)}` });
    }
  };

  const trialBlocked = !model
    ? "先在上面选一个本地合成模型"
    : !model.installed
      ? "所选合成模型还没下载"
      : isCloneModel && !cloneConfigured
        ? "先在「本机声音克隆」上传一段 3 ~ 30 秒参考 WAV 录音"
        : localModelSettingsError({ ...form, mirror: "" }, models)
          ? "先改正音色或语速"
          : "";

  const tryButtonLabel =
    trial.state === "playing"
      ? "停止"
      : trial.state === "loading"
        ? "合成中…"
        : isCloneModel
          ? "按当前参考音色试一句"
          : speedFixed
            ? "按当前音色试一句"
            : "按当前音色和语速试一句";

  return (
    <div className="m-vm-form-grid" id="voice-local-tts-settings">
      {isCloneModel && (
        <div className="m-vm-wide" id="voice-local-clone-box">
          <div className="m-vm-field-head">
            <small className="m-vm-muted" id="voice-local-clone-summary">
              {cloneConfigured
                ? `参考录音：${cloneRef.file_name || "reference.wav"}（在「本机声音克隆」里更换）`
                : "参考录音：还没上传，请到「本机声音克隆」上传"}
            </small>
            <LinkButton
              onClick={() => focusVoiceGroup("managed-clone", "voice-group-managed-clone")}
              id="voice-local-clone-goto"
            >
              去本机声音克隆
            </LinkButton>
          </div>
        </div>
      )}
      {voices && (
        <label className="m-vm-field">
          <span className="m-vm-field-head">
            <span>本地合成音色</span>
            <LinkButton onClick={onBrowse} id="voice-local-speaker-browse">
              试听选音色
            </LinkButton>
          </span>
          {groups ? (
            <select className="m-vm-select" value={String(form.tts_speaker)} disabled={speakerSaving} onChange={(e) => pickSpeaker(e.target.value)} id="voice-local-speaker">
              {groups.map((group) => (
                <optgroup key={group.label} label={group.label}>
                  {group.options.map((option) => (
                    <option key={option.value} value={option.value}>
                      {option.label}
                    </option>
                  ))}
                </optgroup>
              ))}
            </select>
          ) : (
            <>
              <div className="m-field-box">
                <input
                  className="m-field-input m-mono"
                  inputMode="numeric"
                  value={form.tts_speaker}
                  disabled={speakerSaving}
                  onChange={(e) => update("tts_speaker", e.target.value)}
                  onBlur={(e) => pickSpeaker(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                      e.preventDefault();
                      pickSpeaker(e.currentTarget.value);
                    }
                  }}
                  id="voice-local-speaker"
                />
              </div>
              <small className="m-vm-muted">音色编号 0 ~ {voices.max}（默认 {voices.default}），填好回车或点别处即保存</small>
            </>
          )}
        </label>
      )}
      {!speedFixed && (
        <label className="m-vm-field">
          <span>{form.tts_model === "qwen3_tts_1_7b" ? "本地合成语速（说话指令档位）" : "本地合成语速（0.5 ~ 2.0）"}</span>
          {form.tts_model === "qwen3_tts_1_7b" ? (
            <select
              className="m-vm-select"
              value={normalizeQwen3Tts17bSpeed(form.tts_speed)}
              onChange={(e) => update("tts_speed", e.target.value)}
              id="voice-local-speed"
            >
              {QWEN3_TTS_1_7B_SPEED_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>
          ) : (
            <div className="m-field-box">
              <input className="m-field-input" inputMode="decimal" value={form.tts_speed} onChange={(e) => update("tts_speed", e.target.value)} id="voice-local-speed" />
            </div>
          )}
        </label>
      )}
      <div className="m-vm-wide m-vm-inline">
        <Button
          variant="sec"
          size="sm"
          icon={trial.state === "playing" ? <Square size={13} aria-hidden="true" /> : <Play size={13} aria-hidden="true" />}
          disabled={Boolean(trialBlocked) || trial.state === "loading"}
          title={trialBlocked || (isCloneModel ? "用当前参考录音和原话合成一句试听" : speedFixed ? "用当前（未保存的）音色合成一句试听" : "用当前（未保存的）音色和语速合成一句试听")}
          onClick={() => void tryVoice()}
          id="voice-local-tts-try"
        >
          {tryButtonLabel}
        </Button>
        {!voices && !isCloneModel && (
          <LinkButton onClick={onBrowse} id="voice-local-speaker-browse">
            查看语言包与试听
          </LinkButton>
        )}
        <small className={trial.state === "error" ? "m-vm-bad" : "m-vm-muted"} id="voice-local-tts-try-note" role="status">
          {trial.text
            || trialBlocked
            || (isCloneModel ? "参考录音已自动保存" : "试听不用先保存")}
        </small>
      </div>
    </div>
  );
}

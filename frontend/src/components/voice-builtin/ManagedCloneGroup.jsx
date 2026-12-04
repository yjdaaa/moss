import React, { useEffect, useState } from "react";
import { voiceApi } from "../../voiceApi.js";
import { voiceErrorText } from "../../voiceState.js";
import { uploadLocalCloneReference } from "./cloneReference.js";
import { VoiceGroup, useVoiceSurfaceVisible } from "../VoiceLayout.jsx";

const ENGINES = { index_tts: "IndexTTS 2.5", qwen: "Qwen3-TTS 1.7B 声音克隆" };
const BACKENDS = { cuda: "CUDA", vulkan: "Vulkan", metal: "Metal", cpu: "CPU" };

function ManagedCloneSetup({ builtin }) {
  const { status, setStatus, busy } = builtin;
  const visible = useVoiceSurfaceVisible();
  const [hardware, setHardware] = useState(null);
  const [engine, setEngine] = useState("");
  const [scan, setScan] = useState(0);
  const [working, setWorking] = useState("");
  const [stage, setStage] = useState("");
  const [preview, setPreview] = useState(null);
  const [note, setNote] = useState(null);

  useEffect(() => {
    if (!visible) return undefined;
    let disposed = false;
    voiceApi.managedClone({ action: "detect" }).then((result) => {
      if (disposed) return;
      setHardware(result);
      setEngine((previous) => result.candidates.some((item) => item.engine === previous)
        ? previous
        : result.candidates[0]?.engine || "");
    }, (error) => {
      if (!disposed) {
        setHardware({ candidates: [] });
        setNote({ error: true, text: voiceErrorText(error) });
      }
    });
    return () => { disposed = true; };
  }, [visible, scan]);

  useEffect(() => {
    if (working !== "prepare" && working !== "cancel") return undefined;
    let disposed = false;
    const timer = setInterval(async () => {
      try {
        const progress = await voiceApi.managedClone({ action: "progress" });
        if (!disposed && progress.running) setStage(progress.stage);
      } catch {
        // 最终结果由准备请求返回。
      }
    }, 800);
    return () => { disposed = true; clearInterval(timer); };
  }, [working]);

  const prepare = async () => {
    setWorking("prepare");
    setPreview(null);
    setNote(null);
    setStage("检查本机运行条件");
    try {
      setPreview(await voiceApi.managedClone({ action: "prepare", engine }));
    } catch (error) {
      setNote({ error: true, text: voiceErrorText(error) });
    } finally {
      setWorking("");
    }
  };
  const cancel = async () => {
    setWorking("cancel");
    try {
      await voiceApi.managedClone({ action: "cancel" });
    } catch (error) {
      setWorking("prepare");
      setNote({ error: true, text: voiceErrorText(error) });
    }
  };
  const enable = async () => {
    setWorking("enable");
    setNote(null);
    try {
      const next = await voiceApi.managedClone({ action: "enable", receipt: preview.receipt });
      setStatus(next);
      setPreview(null);
      setNote({ text: `已启用 ${ENGINES[engine]}` });
    } catch (error) {
      setNote({ error: true, text: voiceErrorText(error) });
    } finally {
      setWorking("");
    }
  };

  const upload = async (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    setPreview(null);
    setWorking("upload");
    setNote(null);
    try {
      const result = await uploadLocalCloneReference(file);
      setStatus(result.status);
      setNote({ text: result.detail });
    } catch (error) {
      setNote({ error: true, text: voiceErrorText(error) });
    } finally {
      setWorking("");
    }
  };

  const selected = hardware?.candidates.find((item) => item.engine === engine);
  const colabActive = Boolean(status.local?.colab?.active);
  return (
    <div className="voice-form">
      {!hardware && <p className="voice-muted" role="status">正在检测本机硬件和可用空间…</p>}
      {hardware && hardware.candidates.length === 0 && !note?.error && (
        <p className="voice-hint voice-hint--warn">{hardware.qwen_note}。{hardware.index_note}。</p>
      )}
      {hardware?.candidates.length > 0 && (
        <>
          <label className="voice-field">
            <span>本机引擎</span>
            <select value={engine} disabled={Boolean(working)} onChange={(event) => {
              setEngine(event.target.value);
              setPreview(null);
              setNote(null);
            }}>
              {hardware.candidates.map((item, index) => (
                <option value={item.engine} key={item.engine}>
                  {ENGINES[item.engine]} · {BACKENDS[item.backend] || item.backend}{index === 0 ? "（推荐）" : ""}
                </option>
              ))}
            </select>
          </label>
          <label className="voice-field">
            <span>参考录音（3 ~ 30 秒，使用自有或获授权的 WAV）</span>
            <input type="file" accept=".wav,audio/wav,audio/x-wav" disabled={Boolean(working || busy)} onChange={(event) => void upload(event)} />
            <small className="voice-muted">{status.local?.tts_clone_ref?.configured
              ? `当前录音：${status.local.tts_clone_ref.file_name}`
              : "留空使用内置的晓晓参考音。"}</small>
          </label>
          <p className="voice-muted">
            {selected?.reason}。{engine === "index_tts" ? "首次准备会下载约 10 GB 的程序、依赖和权重。" : "首次准备会下载约 2.7 GB 的模型和推理组件。"}
            {engine === "index_tts" && <> <a href="https://huggingface.co/IndexTeam/IndexTTS-2.5/blob/c39ce5ba981572cb187443877ff559dfb246ce63/LICENSE" target="_blank" rel="noreferrer">模型许可</a></>}
          </p>
        </>
      )}
      {colabActive && <p className="voice-muted">关闭 Colab 联动后即可启用本机声音克隆。</p>}
      <div className="voice-card-toolbar">
        {selected && <button type="button" disabled={Boolean(working || busy)} onClick={() => void prepare()}>准备并试听</button>}
        {hardware && !working && <button type="button" disabled={Boolean(busy)} onClick={() => {
          setHardware(null);
          setPreview(null);
          setNote(null);
          setScan((value) => value + 1);
        }}>重新检测</button>}
        {working === "prepare" && <button type="button" onClick={() => void cancel()}>取消准备</button>}
      </div>
      {(working === "prepare" || working === "cancel") && <p className="voice-muted" role="status">{working === "cancel" ? "正在取消…" : stage}</p>}
      {preview?.audio_data_url && (
        <div className="voice-card-toolbar">
          <audio controls src={preview.audio_data_url} aria-label="本机合成试听" />
          <button type="button" disabled={Boolean(working || busy || colabActive)} onClick={() => void enable()}>
            {working === "enable" ? "正在启用…" : "启用这个引擎"}
          </button>
        </div>
      )}
      {note && <p className={`voice-hint voice-hint--${note.error ? "warn" : "ok"}`} role="status">{note.text}</p>}
    </div>
  );
}

export function ManagedCloneGroup({ builtin }) {
  const active = builtin.status.local?.settings?.managed_indextts ? ENGINES.index_tts : "";
  return (
    <VoiceGroup id="managed-clone" title="本机声音克隆" summary={active}>
      <ManagedCloneSetup builtin={builtin} />
    </VoiceGroup>
  );
}

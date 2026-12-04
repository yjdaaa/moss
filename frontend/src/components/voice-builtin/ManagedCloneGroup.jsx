import React, { useEffect, useRef, useState } from "react";
import { voiceApi } from "../../voiceApi.js";
import { voiceErrorText } from "../../voiceState.js";
import { confirmRemoveCloneReference, confirmReplaceCloneReference, uploadLocalCloneReference } from "./cloneReference.js";
import { VoiceGroup, useVoiceSurfaceVisible } from "../VoiceLayout.jsx";

const ENGINES = { index_tts: "IndexTTS 2.5", qwen: "Qwen3-TTS 1.7B 声音克隆" };
const ENGINE_SHORT = { index_tts: "IndexTTS", qwen: "Qwen3-TTS" };
const BACKENDS = { cuda: "CUDA", vulkan: "Vulkan", metal: "Metal", cpu: "CPU" };
const ENGINE_EVENT = "moss-managed-clone-engine";
const NVIDIA_DRIVER_URL = "https://www.nvidia.cn/drivers/lookup/";
// 显存被占用时每隔这么久悄悄重新检测一次（测试可在页面里改 window.__MOSS_MANAGED_CLONE_RESCAN_MS）。
const RESCAN_MS = 10_000;

// 其他卡片“跳到本机声音克隆”前先说想用哪个引擎；本组是懒挂载的，所以既存模块变量也发事件。
// 请求只在不久之内有效：分组展开前显示的可能还是旧检测结果，展开后会重新检测再兑现。
const REQUEST_TTL_MS = 30_000;
let pendingEngine = "";
let pendingAt = 0;

export function requestManagedCloneEngine(engine) {
  pendingEngine = String(engine || "");
  pendingAt = Date.now();
  if (pendingEngine && typeof window !== "undefined") window.dispatchEvent(new CustomEvent(ENGINE_EVENT));
}

function rescanDelay() {
  const override = typeof window !== "undefined" ? Number(window.__MOSS_MANAGED_CLONE_RESCAN_MS) : 0;
  return override > 0 ? override : RESCAN_MS;
}

/** 检测结果里该选哪个引擎：优先满足一次待办的引擎请求（不在候选里就保持现状，原因见“未列出”），其次保持当前选择，最后取第一个候选。 */
function pickEngine(previous, candidates) {
  if (pendingEngine && Date.now() - pendingAt > REQUEST_TTL_MS) pendingEngine = "";
  if (pendingEngine && candidates.some((item) => item.engine === pendingEngine)) {
    const wanted = pendingEngine;
    pendingEngine = "";
    return wanted;
  }
  return candidates.some((item) => item.engine === previous) ? previous : candidates[0]?.engine || "";
}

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
  const cloneRef = status.local?.tts_clone_ref || null;
  const refConfigured = Boolean(cloneRef?.configured);
  const savedTranscript = String(cloneRef?.transcript || "");
  const [transcript, setTranscript] = useState(savedTranscript);
  const latest = useRef({});
  latest.current = { engine, hardware, working };
  const indexFix = hardware?.index_fix || null;

  useEffect(() => {
    if (!visible) return undefined;
    let disposed = false;
    voiceApi.managedClone({ action: "detect" }).then((result) => {
      if (disposed) return;
      setHardware(result);
      setEngine(pickEngine(latest.current.engine, result.candidates));
    }, (error) => {
      if (!disposed) {
        setHardware({ candidates: [] });
        setNote({ error: true, text: voiceErrorText(error) });
      }
    });
    return () => { disposed = true; };
  }, [visible, scan]);

  // 已经在页面上时，其他卡片发来“想用哪个引擎”的请求。
  useEffect(() => {
    const onRequest = () => {
      const { engine: current, hardware: loaded, working: busyNow } = latest.current;
      if (!loaded || busyNow) return;
      const next = pickEngine(current, loaded.candidates);
      if (next === current) return;
      setEngine(next);
      setPreview(null);
      setNote(null);
    };
    window.addEventListener(ENGINE_EVENT, onRequest);
    return () => window.removeEventListener(ENGINE_EVENT, onRequest);
  }, []);

  // 显卡空闲显存不够时，用户关掉占用程序后自动重新检测；静默进行，不动试听与提示。
  useEffect(() => {
    if (!visible || indexFix !== "free_vram" || working || busy) return undefined;
    let disposed = false;
    const timer = setInterval(() => {
      voiceApi.managedClone({ action: "detect" }).then((result) => {
        if (disposed) return;
        setHardware(result);
        setEngine(pickEngine(latest.current.engine, result.candidates));
      }, () => {
        // 静默重检失败就保持原样，等下一轮。
      });
    }, rescanDelay());
    return () => { disposed = true; clearInterval(timer); };
  }, [visible, indexFix, working, busy]);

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
      setNote({ text: `已启用 ${ENGINES[engine]}，顶部「语音合成」已改为本机声音克隆` });
    } catch (error) {
      setNote({ error: true, text: voiceErrorText(error) });
    } finally {
      setWorking("");
    }
  };

  // 后端参考录音代次或原话变化时同步输入框（含同名文件重传）
  useEffect(() => {
    setTranscript(savedTranscript);
  }, [refConfigured, cloneRef?.generation, savedTranscript]);

  const upload = async (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    const current = status.local?.tts_clone_ref;
    if (current?.configured && !(await confirmReplaceCloneReference(current.file_name, file.name))) return;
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

  // 参考录音的移除与原话修改只在这里（n213：一个设置一个可编辑位置），本机合成模型包那边只读显示
  const transcriptDirty = refConfigured && transcript.trim() !== savedTranscript.trim();
  const manageReference = async (input, fallbackNote, failText) => {
    setPreview(null);
    setWorking("reference");
    setNote(null);
    try {
      const result = await voiceApi.localTtsCloneManage(input);
      if (result?.status) setStatus(result.status);
      setTranscript(String(result?.tts_clone_ref?.transcript || ""));
      setNote({ text: result?.detail || fallbackNote });
    } catch (error) {
      setNote({ error: true, text: `${failText}：${voiceErrorText(error)}` });
    } finally {
      setWorking("");
    }
  };
  const removeReference = async () => {
    if (!(await confirmRemoveCloneReference(cloneRef.file_name))) return;
    await manageReference({ action: "clear" }, "已移除参考录音", "移除失败");
  };
  const saveTranscript = () => manageReference({ action: "update_transcript", transcript }, "已更新参考原话", "保存失败");

  const selected = hardware?.candidates.find((item) => item.engine === engine);
  const colabActive = Boolean(status.local?.colab?.active);
  const listed = (name) => Boolean(hardware?.candidates.some((item) => item.engine === name));
  const noCandidates = Boolean(hardware) && hardware.candidates.length === 0;
  // 没被列出的引擎都说明原因；macOS 上 IndexTTS 不支持只是噪音，Qwen 可用时不提。
  const unlisted = !hardware || (noCandidates && note?.error) ? [] : [
    { engine: "index_tts", note: hardware.index_note, skip: indexFix === "platform" && listed("qwen") },
    { engine: "qwen", note: hardware.qwen_note, skip: false },
  ].filter((item) => !listed(item.engine) && item.note && !item.skip);
  return (
    <div className="voice-form">
      {!hardware && <p className="voice-muted" role="status">正在检测本机硬件和可用空间…</p>}
      {unlisted.map((item) => (
        <p className={noCandidates ? "voice-hint voice-hint--warn" : "voice-muted"} key={item.engine}>
          {ENGINE_SHORT[item.engine]} 未列出：{item.note}
        </p>
      ))}
      {!listed("index_tts") && (indexFix === "install_driver" || indexFix === "update_driver") && (
        <p className="voice-muted">
          <a href={NVIDIA_DRIVER_URL} target="_blank" rel="noreferrer">打开 NVIDIA 驱动下载页</a>
          {" "}装好后点「重新检测」
        </p>
      )}
      {!listed("index_tts") && indexFix === "free_vram" && (
        <p className="voice-muted">关掉占用显卡的程序后会自动重新检测</p>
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
            <small className="voice-muted">{refConfigured
              ? `当前录音：${cloneRef.file_name}`
              : "留空使用内置的晓晓参考音。"}</small>
          </label>
          <p className="voice-muted">
            {selected?.reason}。{engine === "index_tts" ? "首次准备会下载约 10 GB 的程序、依赖和权重。" : "首次准备会下载约 2.7 GB 的模型和推理组件。"}
            {engine === "index_tts" && <> <a href="https://huggingface.co/IndexTeam/IndexTTS-2.5/blob/c39ce5ba981572cb187443877ff559dfb246ce63/LICENSE" target="_blank" rel="noreferrer">模型许可</a></>}
          </p>
        </>
      )}
      {refConfigured && (
        <div className="voice-field" id="voice-managed-clone-reference">
          <label>
            <span>参考原话（填准原话克隆最像；留空只提取声纹）</span>
            <input
              className="text-input"
              value={transcript}
              disabled={Boolean(working || busy)}
              onChange={(event) => setTranscript(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing && transcriptDirty) {
                  event.preventDefault();
                  void saveTranscript();
                }
              }}
              id="voice-managed-clone-transcript"
            />
          </label>
          <div className="voice-card-toolbar">
            {transcriptDirty && (
              <button type="button" disabled={Boolean(working || busy)} onClick={() => void saveTranscript()} id="voice-managed-clone-save-transcript">保存原话</button>
            )}
            <button type="button" disabled={Boolean(working || busy)} onClick={() => void removeReference()} id="voice-managed-clone-remove-reference">移除参考录音</button>
          </div>
        </div>
      )}
      <p className="voice-muted" id="voice-managed-clone-ref-note">
        这份录音只用于本机声音克隆；云端「阿里百炼」克隆的音色和 Colab 的参考音频是各自独立的另一份。
      </p>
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
  const settings = builtin.status.local?.settings;
  const active = settings?.managed_indextts
    ? ENGINES.index_tts
    : settings?.tts && settings?.tts_model === "qwen3_tts_1_7b_clone"
      ? ENGINES.qwen
      : "";
  return (
    <VoiceGroup id="managed-clone" title="本机声音克隆" summary={active}>
      <ManagedCloneSetup builtin={builtin} />
    </VoiceGroup>
  );
}

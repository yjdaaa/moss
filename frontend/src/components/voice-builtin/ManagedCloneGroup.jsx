import React, { useEffect, useRef, useState } from "react";
import { Check, FlaskConical, RefreshCw, Trash2, Upload, X } from "lucide-react";
import { voiceApi } from "../../voiceApi.js";
import { showConfirm } from "../../appDialog.js";
import {
  activeManagedCloneEngine,
  gptSovitsV5ReferenceHint,
  managedCloneActive,
  managedCloneLoadNotice,
  managedClonePreviewMetaText,
  managedCloneTranscriptHint,
  managedCloneVariant,
  managedCloneVariantText,
  pickManagedCloneEngine,
  voiceErrorText,
} from "../../voiceState.js";
import { confirmRemoveCloneReference, confirmReplaceCloneReference, uploadLocalCloneReference } from "./cloneReference.js";
import { VoiceGroup, useVoiceDirty, useVoiceSurfaceVisible } from "../VoiceLayout.jsx";

const ENGINES = {
  index_tts: "IndexTTS 2.5",
  qwen: "Qwen3-TTS 1.7B 声音克隆",
  gpt_sovits: "GPT-SoVITS v2ProPlus",
  gpt_sovits_v5: "GPT-SoVITS v5",
};
// 下拉里的写法；提示和“已启用”用上面的短名
const ENGINE_OPTION = {
  gpt_sovits: "GPT-SoVITS v2ProPlus（默认）",
  gpt_sovits_v5: "GPT-SoVITS v5（音色更像，需原话）",
};
const ENGINE_SHORT = { index_tts: "IndexTTS", qwen: "Qwen3-TTS", gpt_sovits: "GPT-SoVITS v2ProPlus", gpt_sovits_v5: "GPT-SoVITS v5" };
const GPT_ENGINES = ["gpt_sovits", "gpt_sovits_v5"];
const isGptEngine = (engine) => GPT_ENGINES.includes(engine);
const BACKENDS = { cuda: "CUDA", vulkan: "Vulkan", metal: "Metal", cpu: "CPU" };
const GPT_BACKENDS = { cuda: "显卡加速", cpu: "CPU" };
// 只有“驱动已装但太旧”才引导去下载驱动；没有 nvidia-smi（多半是没有 NVIDIA 显卡的电脑，no_nvidia）
// 和读不到显卡列表（gpu_unreadable）都不给驱动链接，只显示说明
const DRIVER_FIXES = ["update_driver"];
// 检测结果里 GPT-SoVITS 各字段的名字：v2ProPlus 没有后缀，v5 带 _v5
const gptKey = (engine, field) => (engine === "gpt_sovits_v5" ? `gpt_sovits_v5_${field}` : `gpt_sovits_${field}`);
const ENGINE_EVENT = "moss-managed-clone-engine";
const NVIDIA_DRIVER_URL = "https://www.nvidia.cn/drivers/lookup/";
// 显存被占用时每隔这么久悄悄重新检测一次（测试可在页面里改 window.__MOSS_MANAGED_CLONE_RESCAN_MS）。
const RESCAN_MS = 10_000;

// 其他卡片“跳到本机声音克隆”前先说想用哪个引擎；本组是懒挂载的，所以既存模块变量也发事件。
// 请求只在不久之内有效：分组展开前显示的可能还是旧检测结果，展开后会重新检测再兑现。
const REQUEST_TTL_MS = 30_000;
let pendingEngine = "";
let pendingAt = 0;
// 最近一次试听成功待启用的预览（不含运行态状态，离开 /voice 再回来且后端 detect.tested 仍匹配时恢复启用条）。
let cachedPreview = null;

export function requestManagedCloneEngine(engine) {
  pendingEngine = String(engine || "");
  pendingAt = Date.now();
  if (pendingEngine && typeof window !== "undefined") window.dispatchEvent(new CustomEvent(ENGINE_EVENT));
}

function rescanDelay() {
  const override = typeof window !== "undefined" ? Number(window.__MOSS_MANAGED_CLONE_RESCAN_MS) : 0;
  return override > 0 ? override : RESCAN_MS;
}

function reloadEstimateSeconds(backend) {
  return backend === "cpu" ? 40 : 20;
}

/** 检测结果里该选哪个引擎：待处理请求 → 已挂载保持当前选择 → 重新挂载恢复试听或当前已启用引擎 → candidates[0]。 */
function pickEngine(previous, candidates, activeEngine = "", restoredEngine = "") {
  if (pendingEngine && Date.now() - pendingAt > REQUEST_TTL_MS) pendingEngine = "";
  const list = Array.isArray(candidates) ? candidates : [];
  const wanted = pendingEngine && list.some((item) => item.engine === pendingEngine) ? pendingEngine : "";
  if (wanted) pendingEngine = "";
  return pickManagedCloneEngine({
    previous,
    pending: wanted,
    activeEngine,
    restoredEngine,
    candidates: list,
  });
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
  useVoiceDirty(refConfigured && transcript.trim() !== savedTranscript.trim());
  const latest = useRef({});
  latest.current = { engine, hardware, working, status };
  const activeEngine = activeManagedCloneEngine(status, hardware);
  const loadNotice = managedCloneLoadNotice(status);
  const indexFix = hardware?.index_fix || null;
  const gpuFixOf = (engine) => hardware?.[gptKey(engine, "gpu_fix")] || null;
  // 显卡被别的程序占着：IndexTTS 因此没列出，或 GPT-SoVITS 因此只能用 CPU；关掉占用程序后自动重检
  const vramBusy = indexFix === "free_vram" || GPT_ENGINES.some((name) => gpuFixOf(name) === "free_vram");

  useEffect(() => {
    if (!visible) return undefined;
    let disposed = false;
    voiceApi.managedClone({ action: "detect" }).then((result) => {
      if (disposed) return;
      const detectedActive = activeManagedCloneEngine(latest.current.status, result);
      const tested = result?.tested;
      const restored = cachedPreview
        && tested
        && tested.engine === cachedPreview.engine
        && tested.generation_ok !== false
        ? cachedPreview
        : null;
      if (!restored) cachedPreview = null;
      const nextEngine = pickEngine(
        latest.current.engine,
        result.candidates,
        detectedActive,
        restored ? restored.engine : "",
      );
      setHardware(result);
      setEngine(nextEngine);
      if (restored && nextEngine === restored.engine) {
        setPreview({ ...restored, warm: Boolean(tested.warm) });
      } else {
        setPreview(null);
      }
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
      const { engine: current, hardware: loaded, working: busyNow, status: curStatus } = latest.current;
      if (!loaded || busyNow) return;
      const next = pickEngine(current, loaded.candidates, activeManagedCloneEngine(curStatus, loaded));
      if (next === current) return;
      cachedPreview = null;
      setEngine(next);
      setPreview(null);
      setNote(null);
    };
    window.addEventListener(ENGINE_EVENT, onRequest);
    return () => window.removeEventListener(ENGINE_EVENT, onRequest);
  }, []);

  // 显卡空闲显存不够时，用户关掉占用程序后自动重新检测；静默进行，不动试听与提示。
  useEffect(() => {
    if (!visible || !vramBusy || working || busy) return undefined;
    let disposed = false;
    const timer = setInterval(() => {
      voiceApi.managedClone({ action: "detect" }).then((result) => {
        if (disposed) return;
        const detectedActive = activeManagedCloneEngine(latest.current.status, result);
        setHardware(result);
        setEngine(pickEngine(latest.current.engine, result.candidates, detectedActive));
      }, () => {
        // 静默重检失败就保持原样，等下一轮。
      });
    }, rescanDelay());
    return () => { disposed = true; clearInterval(timer); };
  }, [visible, vramBusy, working, busy]);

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

  // extra 只用于改用显卡：{ switch_backend: "cuda" }，后端会按当前检测结果再校验
  const prepare = async (extra = {}) => {
    setWorking("prepare");
    cachedPreview = null;
    setPreview(null);
    setNote(null);
    setStage("检查本机运行条件");
    try {
      const result = await voiceApi.managedClone({ action: "prepare", engine, ...extra });
      cachedPreview = result?.receipt && result?.audio_data_url
        ? {
            engine,
            receipt: result.receipt,
            audio_data_url: result.audio_data_url,
            device: result.device || null,
            preview_text: result.preview_text || "",
            voice_source: result.voice_source || "",
          }
        : null;
      setPreview({ ...result, engine, warm: true });
    } catch (error) {
      setNote({ error: true, text: voiceErrorText(error) });
    } finally {
      if (extra.switch_backend) {
        // 无论切换成败都静默重新检测，让后端标签与「改用显卡」入口反映当前真实状态
        voiceApi.managedClone({ action: "detect" }).then((result) => {
          const detectedActive = activeManagedCloneEngine(latest.current.status, result);
          setHardware(result);
          setEngine(pickEngine(latest.current.engine, result.candidates, detectedActive));
        }, () => {});
      }
      setWorking("");
    }
  };
  const previewActive = async () => {
    setWorking("preview_active");
    setPreview(null);
    setNote(null);
    try {
      const result = await voiceApi.managedClone({ action: "preview_active" });
      setPreview({
        engine,
        receipt: "",
        audio_data_url: result?.audio_data_url || "",
        device: result?.device || null,
        preview_text: result?.preview_text || "",
        voice_source: result?.voice_source || "",
        warm: true,
      });
    } catch (error) {
      setNote({ error: true, text: voiceErrorText(error) });
    } finally {
      setWorking("");
    }
  };
  const switchToCuda = async () => {
    const confirmed = await showConfirm(
      "将重新下载约 10 GB 的显卡版运行环境，网络慢时要很久。准备期间会先停掉正在使用的本机声音克隆（对话里的克隆音色暂时不能用），两个 GPT-SoVITS 版本都会改用显卡，之后需要重新试听并启用。",
      { title: "改用显卡重新准备？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "改用显卡重新准备" },
    );
    if (confirmed) await prepare({ switch_backend: "cuda" });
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
      cachedPreview = null;
      setStatus(next);
      setHardware((prev) => (prev ? { ...prev, active_engine: engine === "qwen" ? null : engine, tested: null } : prev));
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
    cachedPreview = null;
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
    cachedPreview = null;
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
  const gptFix = (engine) => hardware?.[gptKey(engine, "fix")] || null;
  const unlisted = !hardware || (noCandidates && note?.error) ? [] : [
    { engine: "index_tts", note: hardware.index_note, skip: indexFix === "platform" && (listed("qwen") || listed("gpt_sovits")) },
    { engine: "qwen", note: hardware.qwen_note, skip: false },
    { engine: "gpt_sovits", note: hardware.gpt_sovits_note, skip: false },
    // 内存或磁盘不够时两个版本是同一个原因，只说一次
    { engine: "gpt_sovits_v5", note: hardware.gpt_sovits_v5_note, skip: !listed("gpt_sovits") && gptFix("gpt_sovits_v5") === gptFix("gpt_sovits") },
  ].filter((item) => !listed(item.engine) && item.note && !item.skip);
  const selectedGpuFix = isGptEngine(engine) && selected ? gpuFixOf(engine) : null;
  const selectedVariant = isGptEngine(engine) && selected ? managedCloneVariant(hardware, engine, selected.backend) : null;
  const referenceHint = (selectedVariant?.needs_prompt_text || engine === "gpt_sovits_v5") ? gptSovitsV5ReferenceHint(cloneRef) : "";
  const cudaSwitch = Boolean(selectedVariant?.cuda_switch_available);
  const hasCandidates = Boolean(hardware?.candidates.length > 0);
  // 检测失败（candidates 为空）时参考录音仍要能管理：已经配置过录音，或本机克隆模型正被选用
  const cloneSelected = Boolean(managedCloneActive(status)) || Boolean(status.local?.settings?.tts && status.local?.settings?.tts_model === "qwen3_tts_1_7b_clone");
  const showReference = hasCandidates || refConfigured || cloneSelected;
  const isCurrentActive = Boolean(engine && engine === activeEngine);
  const needDriver = (!listed("index_tts") && DRIVER_FIXES.includes(indexFix)) || DRIVER_FIXES.includes(selectedGpuFix);
  const showFreeVram = (!listed("index_tts") && indexFix === "free_vram") || selectedGpuFix === "free_vram";
  return (
    <div className="voice-stack voice-managed-clone">
      {loadNotice && (
        <p
          className={`voice-hint voice-hint--${loadNotice.state === "failed" ? "bad" : "warn"}`}
          id="voice-managed-clone-load-status"
          role="status"
        >
          {loadNotice.text}
        </p>
      )}
      {!hardware && <p className="voice-muted" role="status">正在检测本机硬件和可用空间…</p>}
      {unlisted.map((item) => (
        <p className={noCandidates ? "voice-hint voice-hint--warn" : "voice-muted"} key={item.engine}>
          {ENGINE_SHORT[item.engine]} 未列出：{item.note}
        </p>
      ))}
      {needDriver && (
        <p className="voice-muted">
          <a href={NVIDIA_DRIVER_URL} target="_blank" rel="noreferrer">打开 NVIDIA 驱动下载页</a>
          {" "}装好后点「重新检测」
        </p>
      )}
      {showFreeVram && (
        <p className="voice-muted">关掉占用显卡的程序后会自动重新检测</p>
      )}
      {(hasCandidates || showReference) && (
        <div className="voice-form-grid">
          {hasCandidates && (
            <label className="voice-field">
              <span>本机引擎</span>
              <select
                className="text-input"
                value={engine}
                disabled={Boolean(working)}
                onChange={(event) => {
                  cachedPreview = null;
                  setEngine(event.target.value);
                  setPreview(null);
                  setNote(null);
                }}
              >
                {hardware.candidates.map((item, index) => (
                  <option value={item.engine} key={item.engine}>
                    {ENGINE_OPTION[item.engine] || ENGINES[item.engine]} · {(isGptEngine(item.engine) ? GPT_BACKENDS : BACKENDS)[item.backend] || item.backend}{index === 0 ? "（推荐）" : ""}
                  </option>
                ))}
              </select>
            </label>
          )}
          {showReference && (
            <div className={`voice-field${hasCandidates ? "" : " voice-wide"}`} id="voice-managed-clone-upload">
              <span>参考录音（3 ~ 30 秒，自有或获授权 WAV）</span>
              <label className={`voice-clone-upload-box${working || busy ? " is-disabled" : ""}`}>
                <input
                  type="file"
                  className="voice-clone-file-input"
                  accept=".wav,audio/wav,audio/x-wav"
                  disabled={Boolean(working || busy)}
                  onChange={(event) => void upload(event)}
                />
                <span className="voice-clone-upload-btn">
                  <Upload size={13} aria-hidden="true" />
                  {refConfigured ? "更换录音" : "选择 WAV 录音"}
                </span>
                <span className="voice-clone-upload-name">
                  {refConfigured ? `当前：${cloneRef.file_name}` : "未上传录音"}
                </span>
              </label>
              {!refConfigured && (
                <span className="voice-muted" id="voice-managed-clone-sample-hint">
                  当前试听与使用的是内置示例声音（晓晓）
                </span>
              )}
            </div>
          )}
        </div>
      )}
      {hasCandidates && (isGptEngine(engine) ? (
        <>
          <p className="voice-muted" id="voice-managed-clone-variant">
            {[selected?.reason, managedCloneVariantText(selectedVariant)].filter(Boolean).join("。")}
          </p>
          {selectedGpuFix && hardware?.[gptKey(engine, "note")] && (
            <p className="voice-muted" id="voice-managed-clone-gpu-note">未用显卡加速：{hardware[gptKey(engine, "note")]}</p>
          )}
          {cudaSwitch && (
            <p className="voice-muted" id="voice-managed-clone-cuda-switch">
              现在是 CPU 版运行环境，这台电脑的显卡现在可用，改用显卡合成会快很多。{" "}
              <button type="button" className="voice-link-btn" id="voice-managed-clone-switch-cuda" disabled={Boolean(working || busy)} onClick={() => void switchToCuda()}>改用显卡重新准备</button>
            </p>
          )}
          {referenceHint && (
            <p className="voice-hint voice-hint--warn" id="voice-managed-clone-reference-hint">
              {referenceHint}。录音在上面更换，原话在下面「参考原话」里填写。
              {!String(cloneRef?.transcript || "").trim() && (
                <> <button type="button" className="voice-link-btn" onClick={() => document.getElementById("voice-managed-clone-transcript")?.focus()}>去填写原话</button></>
              )}
            </p>
          )}
        </>
      ) : (
        <p className="voice-muted">
          {selected?.reason}。{engine === "index_tts" ? "首次准备会下载约 10 GB 的程序、依赖和权重。" : "首次准备会下载约 2.7 GB 的模型和推理组件。"}
          {engine === "index_tts" && <> <a href="https://huggingface.co/IndexTeam/IndexTTS-2.5/blob/c39ce5ba981572cb187443877ff559dfb246ce63/LICENSE" target="_blank" rel="noreferrer">模型许可</a></>}
        </p>
      ))}
      {refConfigured && (
        <div className="voice-clone-ref-box" id="voice-managed-clone-reference">
          <label className="voice-field">
            <span id="voice-managed-clone-transcript-label">
              参考原话（{managedCloneTranscriptHint(engine || activeEngine)}）
            </span>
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
          <div className="voice-actions">
            {transcriptDirty && (
              <button type="button" className="btn btn-primary" disabled={Boolean(working || busy)} onClick={() => void saveTranscript()} id="voice-managed-clone-save-transcript">
                <Check size={13} /> 保存原话
              </button>
            )}
            <button type="button" className="btn btn-ghost" disabled={Boolean(working || busy)} onClick={() => void removeReference()} id="voice-managed-clone-remove-reference">
              <Trash2 size={13} /> 移除参考录音
            </button>
          </div>
        </div>
      )}
      <p className="voice-muted" id="voice-managed-clone-ref-note">
        这份录音只用于本机声音克隆；云端「阿里百炼」克隆的音色和 Colab 的参考音频是各自独立的另一份。
      </p>
      {colabActive && <p className="voice-muted">关闭 Colab 联动后即可启用本机声音克隆。</p>}
      <div className="voice-savebar" data-dirty="false">
        {isCurrentActive && (
          <>
            <span className="ob-pill ob-pill--ok" id="voice-managed-clone-active-state">
              已启用 · 正在使用
            </span>
            <button
              type="button"
              className="btn btn-primary"
              id="voice-managed-clone-preview-active"
              disabled={Boolean(working || busy)}
              onClick={() => void previewActive()}
            >
              <FlaskConical size={13} /> {working === "preview_active" ? "合成中…" : "试听当前"}
            </button>
          </>
        )}
        {selected && (
          <button
            type="button"
            className={`btn ${isCurrentActive ? "btn-ghost" : "btn-primary"}`}
            disabled={Boolean(working || busy)}
            onClick={() => void prepare()}
          >
            <FlaskConical size={13} /> {working === "prepare" ? "准备中…" : isCurrentActive ? "重新准备" : "准备并试听"}
          </button>
        )}
        {hardware && !working && (
          <button
            type="button"
            className="btn btn-ghost"
            disabled={Boolean(busy)}
            onClick={() => {
              setHardware(null);
              setPreview(null);
              setNote(null);
              setScan((value) => value + 1);
            }}
          >
            <RefreshCw size={13} /> 重新检测
          </button>
        )}
        {working === "prepare" && (
          <button type="button" className="btn btn-ghost" onClick={() => void cancel()}>
            <X size={13} /> 取消准备
          </button>
        )}
        {(working === "prepare" || working === "cancel") && (
          <span className="voice-muted" role="status">
            <RefreshCw size={12} className="voice-spin" aria-hidden="true" style={{ marginRight: 5, verticalAlign: "-1px" }} />
            {working === "cancel" ? "正在取消…" : stage}
          </span>
        )}
      </div>
      {preview?.audio_data_url && (
        <>
          <div className="voice-clone-preview-bar">
            <audio controls src={preview.audio_data_url} aria-label="本机合成试听" />
            {preview.device && <span className="ob-pill ob-pill--info">这次用{preview.device === "cuda" ? "显卡" : "CPU"}合成</span>}
            {preview.receipt && (
              <>
                {engine !== "qwen" && preview.warm === false && (
                  <span className="voice-muted" id="voice-managed-clone-cold-hint">
                    启用时需重新加载约 {reloadEstimateSeconds(preview.device || selected?.backend)} 秒
                  </span>
                )}
                <button type="button" className="btn btn-primary" disabled={Boolean(working || busy || colabActive)} onClick={() => void enable()}>
                  <Check size={13} /> {working === "enable" ? "正在启用…" : "启用这个引擎"}
                </button>
              </>
            )}
          </div>
          {managedClonePreviewMetaText(preview) && (
            <p className="voice-muted" id="voice-managed-clone-preview-meta">
              {managedClonePreviewMetaText(preview)}
            </p>
          )}
        </>
      )}
      {note && <p className={`voice-hint voice-hint--${note.error ? "warn" : "ok"}`} role="status">{note.text}</p>}
    </div>
  );
}

export function ManagedCloneGroup({ builtin }) {
  const settings = builtin.status.local?.settings;
  const managed = managedCloneActive(builtin.status);
  const loadNotice = managedCloneLoadNotice(builtin.status);
  const active = managed
    ? managed.name
    : settings?.tts && settings?.tts_model === "qwen3_tts_1_7b_clone"
      ? ENGINES.qwen
      : "";
  const summary = loadNotice?.state === "loading" && active
    ? `已启用：${active} · 加载中`
    : loadNotice?.state === "failed" && active
      ? `已启用：${active} · 加载失败`
      : active
        ? `已启用：${active}`
        : "一键准备本机克隆引擎并试听";
  const tone = loadNotice?.state === "failed"
    ? "bad"
    : loadNotice?.state === "loading"
      ? "warn"
      : active
        ? "ok"
        : undefined;
  return (
    <VoiceGroup
      id="managed-clone"
      title="本机声音克隆"
      summary={summary}
      tone={tone}
    >
      <ManagedCloneSetup builtin={builtin} />
    </VoiceGroup>
  );
}

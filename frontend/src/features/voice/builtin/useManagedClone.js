// 本机声音克隆业务逻辑钩子（硬件检测、显存空闲静默重检、准备进度、试听缓存恢复、参考录音与原话管理）。
import { useEffect, useRef, useState } from "react";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { showConfirm } from "../../../ui/appDialog.js";
import {
  activeManagedCloneEngine,
  gptSovitsV5ReferenceHint,
  managedCloneActive,
  managedCloneLoadNotice,
  managedCloneVariant,
  pickManagedCloneEngine,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import { confirmRemoveCloneReference, confirmReplaceCloneReference, uploadLocalCloneReference } from "./cloneReference.js";
import { useVoiceDirty, useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";

export const CLONE_ENGINES = {
  index_tts: "IndexTTS 2.5",
  qwen: "Qwen3-TTS 1.7B 声音克隆",
  gpt_sovits: "GPT-SoVITS v2ProPlus",
  gpt_sovits_v5: "GPT-SoVITS v5",
};

export const CLONE_ENGINE_OPTION = {
  gpt_sovits: "GPT-SoVITS v2ProPlus（默认）",
  gpt_sovits_v5: "GPT-SoVITS v5（音色更像，需原话）",
};

export const CLONE_ENGINE_SHORT = {
  index_tts: "IndexTTS",
  qwen: "Qwen3-TTS",
  gpt_sovits: "GPT-SoVITS v2ProPlus",
  gpt_sovits_v5: "GPT-SoVITS v5",
};

export const GPT_ENGINES = ["gpt_sovits", "gpt_sovits_v5"];
export const isGptEngine = (engine) => GPT_ENGINES.includes(engine);
export const BACKENDS = { cuda: "CUDA", vulkan: "Vulkan", metal: "Metal", cpu: "CPU" };
export const GPT_BACKENDS = { cuda: "显卡加速", cpu: "CPU" };
const DRIVER_FIXES = ["update_driver"];
export const gptKey = (engine, field) => (engine === "gpt_sovits_v5" ? `gpt_sovits_v5_${field}` : `gpt_sovits_${field}`);
export const NVIDIA_DRIVER_URL = "https://www.nvidia.cn/drivers/lookup/";
const RESCAN_MS = 10_000;

let cachedPreview = null;

function rescanDelay() {
  const override = typeof window !== "undefined" ? Number(window.__MOSS_MANAGED_CLONE_RESCAN_MS) : 0;
  return override > 0 ? override : RESCAN_MS;
}

export function reloadEstimateSeconds(backend) {
  return backend === "cpu" ? 40 : 20;
}

export function useManagedClone(builtin) {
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
  latest.current = { engine, status };
  const activeEngine = activeManagedCloneEngine(status, hardware);
  const loadNotice = managedCloneLoadNotice(status);
  const indexFix = hardware?.index_fix || null;
  const gpuFixOf = (name) => hardware?.[gptKey(name, "gpu_fix")] || null;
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
      const nextEngine = pickManagedCloneEngine({
        previous: latest.current.engine,
        candidates: result.candidates,
        activeEngine: detectedActive,
        restoredEngine: restored?.engine,
      });
      setHardware(result);
      setEngine(nextEngine);
      setPreview(restored && nextEngine === restored.engine ? { ...restored, warm: Boolean(tested.warm) } : null);
    }, (error) => {
      if (!disposed) {
        setHardware({ candidates: [] });
        setNote({ error: true, text: voiceErrorText(error) });
      }
    });
    return () => { disposed = true; };
  }, [visible, scan]);

  useEffect(() => {
    if (!visible || !vramBusy || working || busy) return undefined;
    let disposed = false;
    const timer = setInterval(() => {
      voiceApi.managedClone({ action: "detect" }).then((result) => {
        if (disposed) return;
        const detectedActive = activeManagedCloneEngine(latest.current.status, result);
        setHardware(result);
        setEngine(pickManagedCloneEngine({ previous: latest.current.engine, candidates: result.candidates, activeEngine: detectedActive }));
      }, () => {});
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

  useEffect(() => {
    setTranscript(savedTranscript);
  }, [refConfigured, cloneRef?.generation, savedTranscript]);

  const selectEngine = (nextEngine) => {
    cachedPreview = null;
    setEngine(nextEngine);
    setPreview(null);
    setNote(null);
  };

  const rescanHardware = () => {
    setHardware(null);
    setPreview(null);
    setNote(null);
    setScan((value) => value + 1);
  };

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
        voiceApi.managedClone({ action: "detect" }).then((result) => {
          const detectedActive = activeManagedCloneEngine(latest.current.status, result);
          setHardware(result);
          setEngine(pickManagedCloneEngine({ previous: latest.current.engine, candidates: result.candidates, activeEngine: detectedActive }));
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
      setNote({ text: `已启用 ${CLONE_ENGINES[engine]}，顶部「语音合成」已改为本机声音克隆` });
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
  const gptFix = (name) => hardware?.[gptKey(name, "fix")] || null;
  const unlisted = !hardware || (noCandidates && note?.error) ? [] : [
    { engine: "index_tts", note: hardware.index_note, skip: indexFix === "platform" && (listed("qwen") || listed("gpt_sovits")) },
    { engine: "qwen", note: hardware.qwen_note, skip: false },
    { engine: "gpt_sovits", note: hardware.gpt_sovits_note, skip: false },
    { engine: "gpt_sovits_v5", note: hardware.gpt_sovits_v5_note, skip: !listed("gpt_sovits") && gptFix("gpt_sovits_v5") === gptFix("gpt_sovits") },
  ].filter((item) => !listed(item.engine) && item.note && !item.skip);
  const selectedGpuFix = isGptEngine(engine) && selected ? gpuFixOf(engine) : null;
  const selectedVariant = isGptEngine(engine) && selected ? managedCloneVariant(hardware, engine, selected.backend) : null;
  const referenceHint = (selectedVariant?.needs_prompt_text || engine === "gpt_sovits_v5") ? gptSovitsV5ReferenceHint(cloneRef) : "";
  const cudaSwitch = Boolean(selectedVariant?.cuda_switch_available);
  const hasCandidates = Boolean(hardware?.candidates.length > 0);
  const cloneSelected = Boolean(managedCloneActive(status)) || Boolean(status.local?.settings?.tts && status.local?.settings?.tts_model === "qwen3_tts_1_7b_clone");
  const showReference = hasCandidates || refConfigured || cloneSelected;
  const isCurrentActive = Boolean(engine && engine === activeEngine);
  const needDriver = (!listed("index_tts") && DRIVER_FIXES.includes(indexFix)) || DRIVER_FIXES.includes(selectedGpuFix);
  const showFreeVram = (!listed("index_tts") && indexFix === "free_vram") || selectedGpuFix === "free_vram";

  return {
    hardware,
    engine,
    selectEngine,
    rescanHardware,
    working,
    stage,
    preview,
    note,
    cloneRef,
    refConfigured,
    transcript,
    setTranscript,
    transcriptDirty,
    activeEngine,
    loadNotice,
    selected,
    colabActive,
    noCandidates,
    unlisted,
    selectedGpuFix,
    selectedVariant,
    referenceHint,
    cudaSwitch,
    hasCandidates,
    showReference,
    isCurrentActive,
    needDriver,
    showFreeVram,
    prepare,
    previewActive,
    switchToCuda,
    cancel,
    enable,
    upload,
    removeReference,
    saveTranscript,
  };
}

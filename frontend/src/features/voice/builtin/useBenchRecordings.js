import { useCallback, useEffect, useRef, useState } from "react";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import {
  BENCH_REC_MAX_DURATION_MS,
  BENCH_REC_TARGET_RATE,
  BENCH_RECORDINGS_CLEAR_ALL_CONFIRM_OPTIONS,
  BENCH_RECORDINGS_CLEAR_ALL_CONFIRM_TEXT,
  BENCH_RECORDINGS_DELETE_ITEM_CONFIRM_OPTIONS,
  BENCH_RECORDINGS_DELETE_ITEM_CONFIRM_TEXT,
  DEFAULT_SPEAKER_PRESETS,
  analyzeRecordingQuality,
  benchRecordingGuideState,
  encodeMonoWavDataUrl,
  findNextUnrecordedIndex,
  isBenchRecordingStale,
  micPermissionErrorHint,
  resampleFloatTo16k,
  validateSpeakerLabel,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";

/** VD2 App 内“录制测试语料”状态与麦克风采集钩子（16 kHz 单声道 WAV，仅存本机主窗口管理）。 */
export function useBenchRecordings({ builtin, active = true }) {
  const [data, setData] = useState({
    recordings_dir_rel: "voice-bench/recordings",
    corpus_name: "",
    corpus_count: 0,
    corpus_items: [],
    total_recordings: 0,
    speakers: [],
    recordings: [],
  });
  const [speaker, setSpeaker] = useState(DEFAULT_SPEAKER_PRESETS[0]);
  const [newSpeakerInput, setNewSpeakerInput] = useState("");
  const [currentIndex, setCurrentIndex] = useState(0);
  const [recording, setRecording] = useState(false);
  const [openingMic, setOpeningMic] = useState(false);
  const [elapsedMs, setElapsedMs] = useState(0);
  const [livePeak, setLivePeak] = useState(0);
  const [saving, setSaving] = useState(false);
  const [loading, setLoading] = useState(false);
  const [draft, setDraft] = useState(null);
  const [savedAudioUrl, setSavedAudioUrl] = useState("");
  const [feedback, setFeedback] = useState(null);

  const mountedRef = useRef(true);
  const micSessionRef = useRef(null);
  const micEpochRef = useRef(0);
  const previewEpochRef = useRef(0);
  const audioElRef = useRef(null);

  const stopPreviewAudio = useCallback(() => {
    previewEpochRef.current += 1;
    try {
      audioElRef.current?.pause?.();
    } catch {
      // 忽略暂停异常
    }
  }, []);

  const stopMicHardware = useCallback(() => {
    const sess = micSessionRef.current;
    micSessionRef.current = null;
    if (!sess) return null;
    if (sess.tickTimer) clearInterval(sess.tickTimer);
    if (sess.maxTimer) clearTimeout(sess.maxTimer);
    try {
      sess.processor?.disconnect?.();
      sess.source?.disconnect?.();
    } catch {
      // 忽略断开异常
    }
    sess.stream?.getTracks?.().forEach((t) => t.stop());
    try {
      void sess.ctx?.close?.();
    } catch {
      // 忽略关闭异常
    }
    setRecording(false);
    setLivePeak(0);
    return sess;
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      micEpochRef.current += 1;
      stopPreviewAudio();
      const sess = stopMicHardware();
      if (sess) sess.aborted = true;
    };
  }, [stopMicHardware, stopPreviewAudio]);

  const surfaceVisible = useVoiceSurfaceVisible();
  const visible = Boolean(active && surfaceVisible);

  useEffect(() => {
    if (!visible) {
      micEpochRef.current += 1;
      stopPreviewAudio();
      const sess = stopMicHardware();
      if (sess) sess.aborted = true;
      setOpeningMic(false);
    }
  }, [visible, stopMicHardware, stopPreviewAudio]);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const res = await voiceApi.benchRecordingsManage({ action: "list" });
      if (!mountedRef.current || !res || typeof res !== "object") return;
      setData(res);
      if (Array.isArray(res.speakers) && res.speakers.length > 0) {
        setSpeaker((prev) => prev || res.speakers[0].speaker);
      }
    } catch (error) {
      if (mountedRef.current) {
        setFeedback({ tone: "bad", text: `读取测试录音列表失败：${voiceErrorText(error)}` });
      }
    } finally {
      if (mountedRef.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (active) void refresh();
  }, [active, refresh]);

  const guide = benchRecordingGuideState({
    corpusItems: data.corpus_items,
    recordings: data.recordings,
    speaker,
    currentIndex,
    recording,
    openingMic,
    saving,
    draft,
  });

  const allSpeakerOptions = Array.from(
    new Set([
      ...DEFAULT_SPEAKER_PRESETS,
      ...(Array.isArray(data.speakers) ? data.speakers.map((s) => s.speaker) : []),
      ...(speaker ? [speaker] : []),
    ]),
  );

  const selectSentence = (nextIdx) => {
    if (recording || openingMic || saving) return;
    stopPreviewAudio();
    setCurrentIndex(nextIdx);
    setDraft(null);
    setSavedAudioUrl("");
    setFeedback(null);
  };

  const selectSpeaker = (label) => {
    if (recording || openingMic || saving) return;
    stopPreviewAudio();
    setSpeaker(label);
    setDraft(null);
    setSavedAudioUrl("");
    setFeedback(null);
  };

  const addSpeaker = () => {
    const check = validateSpeakerLabel(newSpeakerInput);
    if (!check.ok) {
      setFeedback({ tone: "warn", text: check.error });
      return;
    }
    stopPreviewAudio();
    setSpeaker(check.speaker);
    setNewSpeakerInput("");
    setDraft(null);
    setSavedAudioUrl("");
    setFeedback({ tone: "info", text: `已切换到说话人标签「${check.speaker}」（仅作测试分组标签，不用于声纹识别）` });
  };

  const startRecording = async () => {
    if (!visible || !guide.canStart) return;
    if (!globalThis.navigator?.mediaDevices?.getUserMedia) {
      setFeedback({ tone: "bad", text: "当前运行环境不支持浏览器麦克风采集，请在 MOSS 桌面主窗口中录制。" });
      return;
    }
    stopPreviewAudio();
    setDraft(null);
    setSavedAudioUrl("");
    setFeedback(null);
    setElapsedMs(0);
    setLivePeak(0);

    const epoch = ++micEpochRef.current;
    setOpeningMic(true);
    let session = null;

    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        audio: { channelCount: 1, echoCancellation: false, noiseSuppression: false, autoGainControl: false },
      });
      if (!mountedRef.current || micEpochRef.current !== epoch) {
        stream.getTracks().forEach((t) => t.stop());
        return;
      }
      session = { stream, ctx: null, source: null, processor: null, tickTimer: null, maxTimer: null, aborted: false, finish: null };
      micSessionRef.current = session;
      const AudioCtx = globalThis.AudioContext || globalThis.webkitAudioContext;
      const ctx = new AudioCtx();
      session.ctx = ctx;
      if (ctx.state === "suspended" && typeof ctx.resume === "function") await ctx.resume();
      if (micSessionRef.current !== session) return;

      const inputRate = ctx.sampleRate || 48000;
      const source = ctx.createMediaStreamSource(stream);
      const processor = ctx.createScriptProcessor(4096, 1, 1);
      const chunks = [];
      let finished = false;
      let latestChunkPeak = 0;
      const startedAt = Date.now();

      processor.onaudioprocess = (event) => {
        if (finished) return;
        const ch = event.inputBuffer.getChannelData(0);
        chunks.push(new Float32Array(ch));
        let peak = 0;
        for (let i = 0; i < ch.length; i += 4) {
          const a = Math.abs(ch[i]);
          if (a > peak) peak = a;
        }
        latestChunkPeak = Math.min(100, Math.round(peak * 100));
      };
      source.connect(processor);
      processor.connect(ctx.destination);
      session.source = source;
      session.processor = processor;

      const finish = () => {
        if (finished || session.aborted) return;
        finished = true;
        stopMicHardware();
        const totalSamples = chunks.reduce((sum, a) => sum + a.length, 0);
        const merged = new Float32Array(totalSamples);
        let offset = 0;
        for (const arr of chunks) {
          merged.set(arr, offset);
          offset += arr.length;
        }
        const pcm16k = resampleFloatTo16k(merged, inputRate, BENCH_REC_TARGET_RATE);
        const quality = analyzeRecordingQuality(pcm16k, BENCH_REC_TARGET_RATE);
        const wavDataUrl = encodeMonoWavDataUrl(pcm16k, BENCH_REC_TARGET_RATE);
        if (!mountedRef.current) return;
        setDraft({ wavDataUrl, quality });
        if (!quality.ok) {
          setFeedback({ tone: "warn", text: quality.error });
        } else {
          setFeedback({
            tone: "ok",
            text: `录制完成（${(quality.durationMs / 1000).toFixed(1)} 秒 · 峰值电平 ${quality.peakLevel}%），点“保存”（或按回车）即可保存并跳到下一句。`,
          });
        }
      };

      session.finish = finish;
      session.tickTimer = setInterval(() => {
        if (mountedRef.current) {
          setElapsedMs(Date.now() - startedAt);
          setLivePeak(latestChunkPeak);
        }
      }, 100);
      session.maxTimer = setTimeout(() => { finish(); }, BENCH_REC_MAX_DURATION_MS + 100);
      setRecording(true);
    } catch (error) {
      if (session && micSessionRef.current === session) stopMicHardware();
      if (mountedRef.current && micEpochRef.current === epoch) {
        setFeedback({ tone: "bad", text: micPermissionErrorHint(error) });
      }
    } finally {
      if (mountedRef.current && micEpochRef.current === epoch) setOpeningMic(false);
    }
  };

  const stopRecording = () => {
    const sess = micSessionRef.current;
    if (sess && typeof sess.finish === "function") sess.finish();
  };

  const retryRecording = () => {
    setDraft(null);
    setSavedAudioUrl("");
    setFeedback(null);
    void startRecording();
  };

  const previewAudio = async () => {
    if (draft?.wavDataUrl) {
      previewEpochRef.current += 1;
      if (audioElRef.current) {
        audioElRef.current.src = draft.wavDataUrl;
        void audioElRef.current.play?.().catch(() => {});
      }
      return;
    }
    if (!guide.currentRecording || !guide.currentItem) return;
    const reqEpoch = ++previewEpochRef.current;
    try {
      const res = await voiceApi.benchRecordingsManage({ action: "audio", speaker: guide.speaker, corpus_id: guide.currentItem.id });
      if (!mountedRef.current || previewEpochRef.current !== reqEpoch) return;
      if (res?.audio_data_url) {
        setSavedAudioUrl(res.audio_data_url);
        setTimeout(() => {
          if (!mountedRef.current || previewEpochRef.current !== reqEpoch) return;
          if (audioElRef.current) void audioElRef.current.play?.().catch(() => {});
        }, 30);
      }
    } catch (error) {
      if (!mountedRef.current || previewEpochRef.current !== reqEpoch) return;
      await showAlert(voiceErrorText(error), { title: "读取测试录音失败", tone: "error" });
    }
  };

  const saveRecording = async () => {
    if (!guide.canSave || !guide.currentItem || !draft?.wavDataUrl) return;
    stopPreviewAudio();
    const savedIndex = guide.currentIndex;
    const savedCorpusId = guide.currentItem.id;
    setSaving(true);
    setFeedback(null);
    try {
      const res = await voiceApi.benchRecordingsManage({
        action: "save",
        speaker: guide.speaker,
        corpus_id: savedCorpusId,
        text: guide.currentItem.text,
        audio_wav_base64: draft.wavDataUrl,
      });
      if (!mountedRef.current) return;
      setData(res);
      setDraft(null);
      setSavedAudioUrl("");

      const nextItems = Array.isArray(res?.corpus_items) ? res.corpus_items : data.corpus_items;
      const nextRecs = Array.isArray(res?.recordings) ? res.recordings : data.recordings;
      const nextItemById = new Map(nextItems.filter((it) => it?.id).map((it) => [it.id, it]));
      const recMap = new Map();
      for (const r of nextRecs) {
        if (r && r.speaker === guide.speaker && r.corpus_id) {
          const item = nextItemById.get(r.corpus_id);
          if (item && isBenchRecordingStale(r, item)) continue;
          recMap.set(r.corpus_id, r);
        }
      }
      recMap.set(savedCorpusId, true);
      const allDone = nextItems.length > 0 && nextItems.every((item) => recMap.has(item.id));
      const nextIdx = findNextUnrecordedIndex(nextItems, recMap, savedIndex);
      const durSec = ((res?.saved?.duration_ms || 0) / 1000).toFixed(1);
      const savedIsWake = guide.isCurrentWakeWord;
      const savedPosLabel = savedIsWake ? "唤醒词" : `第 ${guide.currentStandardPosition || savedIndex + 1} 句`;
      const nextItem = nextItems[nextIdx];
      const nextIsWake = nextItem && (nextItem.purpose === "wake" || nextItem.id === "wake_word");
      const nextStdPos = nextItem && !nextIsWake
        ? nextItems.filter((it) => it.purpose !== "wake" && it.id !== "wake_word").findIndex((it) => it.id === nextItem.id) + 1
        : 0;
      const nextPosLabel = nextIsWake ? "唤醒词" : `第 ${nextStdPos || nextIdx + 1} 句`;

      if (!allDone && nextIdx !== savedIndex) {
        setCurrentIndex(nextIdx);
        setFeedback({ tone: "ok", text: `已保存「${guide.speaker}」${savedPosLabel}（${durSec} 秒），已自动跳到${nextPosLabel}。` });
      } else {
        setFeedback({
          tone: "ok",
          text: allDone
            ? `已保存「${guide.speaker}」${savedPosLabel}（${durSec} 秒）· 该说话人全部语料已录齐！`
            : `已保存「${guide.speaker}」${savedPosLabel}录音（16 kHz 单声道 WAV，${durSec} 秒）。`,
        });
      }
      await builtin?.refresh?.();
    } catch (error) {
      if (mountedRef.current) setFeedback({ tone: "bad", text: voiceErrorText(error) });
    } finally {
      if (mountedRef.current) setSaving(false);
    }
  };

  const deleteCurrentRecording = async () => {
    if (!guide.currentRecording || !guide.currentItem) return;
    if (!(await showConfirm(BENCH_RECORDINGS_DELETE_ITEM_CONFIRM_TEXT, BENCH_RECORDINGS_DELETE_ITEM_CONFIRM_OPTIONS))) return;
    stopPreviewAudio();
    setSaving(true);
    try {
      const res = await voiceApi.benchRecordingsManage({ action: "delete", speaker: guide.speaker, corpus_id: guide.currentItem.id });
      if (!mountedRef.current) return;
      setData(res);
      setSavedAudioUrl("");
      setFeedback({ tone: "info", text: `已删除「${guide.speaker}」的${guide.isCurrentWakeWord ? "唤醒词" : "当前句"}测试录音` });
      await builtin?.refresh?.();
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "删除测试录音失败", tone: "error" });
    } finally {
      if (mountedRef.current) setSaving(false);
    }
  };

  const clearAllRecordings = async () => {
    if (!(await showConfirm(BENCH_RECORDINGS_CLEAR_ALL_CONFIRM_TEXT, BENCH_RECORDINGS_CLEAR_ALL_CONFIRM_OPTIONS))) return;
    stopPreviewAudio();
    setSaving(true);
    try {
      const res = await voiceApi.benchRecordingsManage({ action: "clear", confirmed: true });
      if (!mountedRef.current) return;
      setData(res);
      setDraft(null);
      setSavedAudioUrl("");
      setFeedback({ tone: "info", text: `已删除全部 ${res?.deleted_count ?? 0} 条测试录音` });
      await builtin?.refresh?.();
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "删除全部测试录音失败", tone: "error" });
    } finally {
      if (mountedRef.current) setSaving(false);
    }
  };

  const handleRecorderKeyDown = (e) => {
    const tag = String(e.target?.tagName || "").toUpperCase();
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || tag === "AUDIO") return;
    if (e.code === "Space") {
      e.preventDefault();
      if (guide.canStop) stopRecording();
      else if (guide.canStart) void startRecording();
    } else if (e.key === "Enter" && guide.canSave) {
      e.preventDefault();
      void saveRecording();
    }
  };

  return {
    data, speaker, newSpeakerInput, setNewSpeakerInput, recording, openingMic, elapsedMs,
    livePeak, saving, loading, draft, savedAudioUrl, feedback, audioElRef, guide,
    allSpeakerOptions, selectSentence, selectSpeaker, addSpeaker, startRecording, stopRecording,
    retryRecording, previewAudio, saveRecording, deleteCurrentRecording, clearAllRecordings,
    handleRecorderKeyDown,
  };
}

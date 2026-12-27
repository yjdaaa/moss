// LocalTtsVoicesModal 业务逻辑钩子：读取音色与语言包、轮询本机缓存进度、播放试听与一键选用。
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { voiceErrorText } from "../../shared/voice/voiceState.js";

export function useLocalTtsVoices({ modelId, model, onApplyVoice }) {
  const [data, setData] = useState(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [actionNotice, setActionNotice] = useState(null);
  const [langFilter, setLangFilter] = useState("all");
  const [genderFilter, setGenderFilter] = useState("all");
  const [query, setQuery] = useState("");
  const [loadingSpeaker, setLoadingSpeaker] = useState(null);
  const [playingSpeaker, setPlayingSpeaker] = useState(null);
  const [applyingSpeaker, setApplyingSpeaker] = useState(null);

  const mountedRef = useRef(true);
  const audioRef = useRef(null);
  const audioCacheRef = useRef(new Map());
  const pollInFlightRef = useRef(false);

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
    if (mountedRef.current) setPlayingSpeaker(null);
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      stopAudio();
    };
  }, [stopAudio]);

  const fetchCatalog = useCallback(async (silent = false) => {
    if (!modelId) return;
    if (silent) {
      if (pollInFlightRef.current) return;
      pollInFlightRef.current = true;
    } else {
      setLoading(true);
      setLoadError("");
    }
    try {
      const res = await voiceApi.localTtsVoices(modelId);
      if (!mountedRef.current) return;
      setData(res);
    } catch (err) {
      if (!mountedRef.current) return;
      if (!silent) setLoadError(voiceErrorText(err));
    } finally {
      if (silent) pollInFlightRef.current = false;
      else if (mountedRef.current) setLoading(false);
    }
  }, [modelId]);

  useEffect(() => {
    stopAudio();
    setLangFilter("all");
    setGenderFilter("all");
    setQuery("");
    setActionNotice(null);
    void fetchCatalog(false);
  }, [modelId, fetchCatalog, stopAudio]);

  const modelInstalled = Boolean(model?.installed && !model.runtime_missing);
  const catalogInstalled = data?.installed;
  useEffect(() => {
    if (modelInstalled && catalogInstalled === false) void fetchCatalog(true);
  }, [modelInstalled, catalogInstalled, fetchCatalog]);

  useEffect(() => {
    if (!data?.installed) return undefined;
    if ((data.cached_count ?? 0) >= (data.total_count ?? 0)) return undefined;
    const timer = setInterval(() => {
      if (typeof document !== "undefined" && document.hidden) return;
      void fetchCatalog(true);
    }, 1500);
    return () => clearInterval(timer);
  }, [data?.installed, data?.cached_count, data?.total_count, fetchCatalog]);

  const handlePlay = async (speakerItem) => {
    const sid = speakerItem.id;
    if (playingSpeaker === sid) { stopAudio(); return; }
    stopAudio();
    setActionNotice(null);
    const cacheKey = `${modelId}:${sid}`;
    let dataUrl = audioCacheRef.current.get(cacheKey) || "";
    if (!dataUrl) {
      setLoadingSpeaker(sid);
      try {
        const res = await voiceApi.localTtsPreview(modelId, sid);
        if (!mountedRef.current) return;
        dataUrl = res?.audio_data_url || "";
        if (dataUrl) {
          audioCacheRef.current.set(cacheKey, dataUrl);
          setData((prev) => {
            if (!prev || !Array.isArray(prev.speakers)) return prev;
            let added = 0;
            const nextSpeakers = prev.speakers.map((s) => {
              if (s.id === sid && !s.cached) { added = 1; return { ...s, cached: true }; }
              return s;
            });
            return added
              ? { ...prev, cached_count: Math.min(prev.total_count, (prev.cached_count || 0) + added), speakers: nextSpeakers }
              : prev;
          });
        }
      } catch (err) {
        if (!mountedRef.current) return;
        setActionNotice({ ok: false, text: `试听失败：${voiceErrorText(err)}` });
        setLoadingSpeaker(null);
        return;
      } finally {
        if (mountedRef.current) setLoadingSpeaker(null);
      }
    }
    if (!dataUrl || !mountedRef.current) return;
    try {
      const audio = new Audio(dataUrl);
      audioRef.current = audio;
      setPlayingSpeaker(sid);
      audio.onended = () => { if (mountedRef.current && audioRef.current === audio) setPlayingSpeaker(null); };
      audio.onerror = () => { if (mountedRef.current && audioRef.current === audio) setPlayingSpeaker(null); };
      await audio.play();
    } catch (err) {
      if (mountedRef.current) {
        setPlayingSpeaker(null);
        setActionNotice({ ok: false, text: `无法播放试听音频：${err?.message || "浏览器阻止了播放"}` });
      }
    }
  };

  const handleApply = async (speakerItem) => {
    if (!onApplyVoice || applyingSpeaker !== null) return;
    setApplyingSpeaker(speakerItem.id);
    setActionNotice(null);
    try {
      const note = await onApplyVoice(modelId, speakerItem.id, speakerItem);
      if (!mountedRef.current) return;
      setActionNotice({
        ok: true,
        text: note || `已切换为 #${speakerItem.id} ${speakerItem.name}（${speakerItem.gender_label}）`,
      });
    } catch (err) {
      if (!mountedRef.current) return;
      setActionNotice({ ok: false, text: `选用音色失败：${voiceErrorText(err)}` });
    } finally {
      if (mountedRef.current) setApplyingSpeaker(null);
    }
  };

  const languages = useMemo(() => (Array.isArray(data?.languages) ? data.languages : []), [data]);
  const speakers = useMemo(() => (Array.isArray(data?.speakers) ? data.speakers : []), [data]);
  const langSampleByCode = useMemo(
    () => Object.fromEntries(languages.map((lang) => [lang.code, lang.sample_text || ""])),
    [languages],
  );

  const filteredSpeakers = useMemo(() => {
    const q = query.trim().toLowerCase();
    return speakers.filter((s) => {
      if (langFilter !== "all" && s.lang !== langFilter) return false;
      if (genderFilter !== "all" && s.gender !== genderFilter) return false;
      if (!q) return true;
      return (
        String(s.id).includes(q)
        || String(s.name || "").toLowerCase().includes(q)
        || String(s.code || "").toLowerCase().includes(q)
        || String(s.lang_label || "").toLowerCase().includes(q)
      );
    });
  }, [speakers, langFilter, genderFilter, query]);

  return {
    data,
    loading,
    loadError,
    actionNotice,
    langFilter,
    setLangFilter,
    genderFilter,
    setGenderFilter,
    query,
    setQuery,
    loadingSpeaker,
    playingSpeaker,
    applyingSpeaker,
    modalBusy: applyingSpeaker !== null,
    languages,
    speakers,
    langSampleByCode,
    filteredSpeakers,
    handlePlay,
    handleApply,
  };
}

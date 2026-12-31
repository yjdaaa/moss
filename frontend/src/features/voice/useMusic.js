import { useEffect, useState } from "react";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { formDirty, savedNoteText } from "../../shared/voice/voiceState.js";

const EMPTY = { enabled: false, directory: "" };
const formOf = (settings) => (settings?.enabled ? { ...EMPTY, ...settings } : EMPTY);

export function useMusic() {
  const [saved, setSaved] = useState(EMPTY);
  const [config, setConfig] = useState(EMPTY);
  const [warning, setWarning] = useState("");
  const [picking, setPicking] = useState(false);
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [result, setResult] = useState(null);
  const [loaded, setLoaded] = useState(false);
  const busy = picking || saving;
  const dirty = loaded && formDirty(saved, config);

  useEffect(() => {
    let alive = true;
    voiceApi.musicStatus().then((state) => {
      if (!alive) return;
      const next = formOf(state.settings);
      setSaved(next);
      setConfig(next);
      setWarning(typeof state?.warning === "string" ? state.warning : "");
      setLoaded(true);
    }).catch((e) => { if (alive) setLoadError(e?.message || "本地音乐状态读取失败"); });
    return () => { alive = false; };
  }, []);

  const changeDirectory = (directory) => {
    setConfig({ enabled: Boolean(directory.trim()), directory });
    setResult(null);
  };

  const pick = async () => {
    setPicking(true);
    try {
      const selected = await voiceApi.musicPickDirectory();
      if (selected?.directory) {
        await save({ enabled: true, directory: selected.directory });
      }
    } catch (e) {
      setResult({ ok: false, text: e?.message || "选择音乐目录失败" });
    } finally {
      setPicking(false);
    }
  };

  const save = async (nextConfig = config) => {
    setSaving(true);
    try {
      const response = await voiceApi.musicSave({ settings: nextConfig });
      const next = formOf(response.settings);
      setSaved(next);
      setConfig(next);
      setWarning(typeof response?.warning === "string" ? response.warning : "");
      const effect = nextConfig.enabled
        ? `索引 ${response.track_count || 0} 首 · ${response.restarted ? "内置服务已重启" : "启动内置服务后生效"}`
        : `音乐已关闭${response.restarted ? " · 内置服务已重启" : ""}`;
      setResult({ ok: true, text: savedNoteText("音乐设置", effect) });
    } catch (e) {
      setResult({ ok: false, text: `保存失败：${e?.message || "保存音乐配置失败"}` });
    } finally {
      setSaving(false);
    }
  };

  return { saved, config, warning, picking, saving, loadError, result, loaded, busy, dirty, changeDirectory, pick, save };
}

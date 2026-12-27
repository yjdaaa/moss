import React, { useEffect, useState } from "react";
import { FolderOpen } from "lucide-react";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { formDirty, savedNoteText } from "../../shared/voice/voiceState.js";
import { SaveBar, VoiceGroup } from "../../components/VoiceLayout.jsx";
import { musicDirPlaceholder } from "../../shared/lib/platform.js";

const EMPTY = { enabled: false, directory: "" };
// 选了目录就是启用、清空就是停用（n253）；以前停用却留着的目录按没选处理，不会自己变成启用
const formOf = (settings) => (settings?.enabled ? { ...EMPTY, ...settings } : EMPTY);

export function useMusic(immediate = false) {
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
        if (immediate) await save({ enabled: true, directory: selected.directory });
        else changeDirectory(selected.directory);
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

export default function VoiceMusicCard() {
  const { saved, config, warning, saving, loadError, result, loaded, busy, dirty, changeDirectory, pick, save } = useMusic();
  const summary = loadError
    ? "读取失败"
    : !loaded
      ? "读取中…"
      : saved.enabled
        ? (warning ? "目录不可用" : `已开启 · ${saved.directory}`)
        : "未开启";
  return (
    <VoiceGroup id="music" title="本地音乐" label="本地音乐" summary={summary} tone={saved.enabled && !warning ? "ok" : undefined} dirty={dirty}>
      <p className="voice-muted">选好目录并保存就能让小智放歌，清空目录即停用。只扫描你指定的本机目录，歌曲不上传给模型。歌名重复时先询问，不随机猜。</p>
      {loadError && <div className="voice-hint voice-hint--bad" role="alert">{loadError}</div>}
      {warning && <div className="voice-hint voice-hint--warn" role="status">{warning}</div>}
      <div className="voice-form-grid">
        <label className="voice-wide">
          <span>音乐目录（本机文件夹的完整路径，保存时才验证并建立索引）</span>
          <span className="voice-inline">
            <input className="text-input mono" value={config.directory} disabled={!loaded || busy} placeholder={musicDirPlaceholder()} autoComplete="off" onChange={(event) => changeDirectory(event.target.value)} id="voice-music-dir" />
            <button type="button" className="btn btn-ghost" disabled={!loaded || busy} onClick={pick}>
              <FolderOpen size={13} /> 选择…
            </button>
          </span>
        </label>
      </div>
      <SaveBar
        id="voice-music-save"
        target="音乐设置"
        dirty={dirty}
        busy={busy}
        saving={saving}
        result={result}
        onSave={() => save()}
      />
    </VoiceGroup>
  );
}

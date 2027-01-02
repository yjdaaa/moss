import { listenWindowHidden } from "../../shared/lib/windowHidden.js";
import React, { useEffect, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import { Button, CardBlock, Check, Field, PickerSelect, Warn } from "../../ui/index.js";
import { showConfirm } from "../../ui/appDialog.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { useVoiceDirty } from "../../ui/VoiceLayout.jsx";
import "./voice-cards.css";

const browserUtcOffsetMinutes = () => {
  const offset = -new Date().getTimezoneOffset();
  return Number.isFinite(offset) ? Math.max(-720, Math.min(840, Math.trunc(offset))) : 480;
};

const formatUtcOffset = (rawMinutes) => {
  if (rawMinutes === null || rawMinutes === undefined) return "未填写";
  const trimmed = String(rawMinutes).trim();
  if (!trimmed) return "未填写";
  if (!/^[+-]?\d+$/.test(trimmed)) return "待修正";
  const total = Number(trimmed);
  if (!Number.isSafeInteger(total) || total < -720 || total > 840) return "待修正";
  const sign = total >= 0 ? "+" : "-";
  const abs = Math.abs(total);
  const hours = Math.trunc(abs / 60);
  const mins = abs % 60;
  return mins === 0 ? `UTC${sign}${hours}` : `UTC${sign}${hours}:${String(mins).padStart(2, "0")}`;
};

const INITIAL = {
  llm_web_search: false,
  weather_enabled: false, weather_host: "", weather_latitude: null, weather_longitude: null, weather_auth: "api_key",
  lunar_enabled: false, lunar_timezone_custom: false, lunar_utc_offset_minutes: 480,
  news_enabled: false, news_sources: [],
  search_enabled: false, search_provider: "tavily", search_host: "https://api.tavily.com", metaso_host: "https://metaso.cn",
  rag_enabled: false, rag_host: "", rag_dataset_ids: [],
};
const KEY_KINDS = ["weather", "search", "metaso", "exa", "keenable", "rag"];
const KEY_LABEL = { metaso: "秘塔", search: "Tavily", exa: "Exa", keenable: "Keenable", weather: "天气", rag: "RAGFlow" };
const emptyKeys = () => Object.fromEntries(KEY_KINDS.map((kind) => [kind, { action: "keep", value: "" }]));
const parseLines = (text) => text.split(/\r?\n/).map((line) => line.trim()).filter(Boolean).map((line) => {
  const index = line.indexOf("|");
  if (index < 0) return { id: "", url: "", kind: "rss", source_id: "" };
  const pieces = line.split("|").map((value) => value.trim());
  if (pieces.length === 2) return { id: pieces[0], url: pieces[1], kind: "rss", source_id: "" };
  if (pieces.length === 4 && pieces[1] === "newsnow") return { id: pieces[0], kind: "newsnow", url: pieces[2], source_id: pieces[3] };
  return { id: "", url: "", kind: "rss", source_id: "" };
});

const parseOptionalNumber = (raw, label) => {
  if (raw === null || raw === undefined) return null;
  const trimmed = String(raw).trim();
  if (!trimmed) return null;
  const num = Number(trimmed);
  if (!Number.isFinite(num)) throw new Error(`${label}必须是有效数字`);
  return num;
};

const describeLlmNativeSearch = (info) => {
  if (info?.supported) {
    const modelNote = info.model ? ` · ${info.model}` : "";
    return `当前大模型（${info.vendor}${modelNote}）自带联网，开启后可直接问各地天气、今日新闻与实时信息，免填额外密钥。`;
  }
  if (info?.fallback_search?.vendor) {
    const fb = info.fallback_search;
    return `当前由 ${info.model} 回答，不带原生联网；它 8 秒没回应时会切到备用云端大模型（${fb.vendor}${fb.model ? ` · ${fb.model}` : ""}），只有那一轮会联网查。要稳定查实时信息，请展开下方「第三方联网搜索补充」。`;
  }
  if (info?.unsupported_observed) {
    return `当前大模型（${info.model || "当前模型"}）实测不支持服务端原生联网（已自动跳过）；如需查实时信息，请展开下方「第三方联网搜索补充」。`;
  }
  if (info?.configured) {
    return `当前大模型（${info.model || "当前模型"}）不带原生联网；如需查天气或时事，请展开下方「第三方联网搜索补充」，或改用百炼千问 / 智谱 GLM / OpenRouter。`;
  }
  return "支持阿里云百炼 / 千问、智谱 GLM、OpenRouter 等自带联网的大模型，复用现有模型密钥直查天气、新闻与实时信息。";
};

export function useVoicePlugins({ active = true, status = null }) {
  const [config, setConfig] = useState(INITIAL);
  const [llmNativeSearch, setLlmNativeSearch] = useState(null);
  const [systemOffset, setSystemOffset] = useState(browserUtcOffsetMinutes);
  const [baselineSnap, setBaselineSnap] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [legacyOpen, setLegacyOpen] = useState(false);
  const [savedLegacy, setSavedLegacy] = useState({ weather: false, news: false, rag: false });
  const [keyStatus, setKeyStatus] = useState({});
  const [keyChanges, setKeyChanges] = useState(emptyKeys);
  const [sources, setSources] = useState("");
  const [datasets, setDatasets] = useState("");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");

  const buildSnap = (cfg, src, ds) => {
    const customTz = Boolean(cfg.lunar_timezone_custom);
    let normOffset = null;
    if (customTz) {
      const trimmed = String(cfg.lunar_utc_offset_minutes ?? "").trim();
      normOffset = /^[+-]?\d+$/.test(trimmed) ? Number(trimmed) : trimmed;
    }
    return JSON.stringify({
      cfg: { ...cfg, llm_web_search: Boolean(cfg.llm_web_search), lunar_timezone_custom: customTz, lunar_utc_offset_minutes: normOffset },
      src: String(src || "").trim(),
      ds: String(ds || "").trim(),
    });
  };
  const hasKeyEdit = Object.values(keyChanges).some((k) => k.action !== "keep" && (k.action === "clear" || Boolean(k.value)));
  const isDirty = !loading && Boolean(baselineSnap) && (buildSnap(config, sources, datasets) !== baselineSnap || hasKeyEdit);
  useVoiceDirty(isDirty);
  const isDirtyRef = useRef(isDirty);
  isDirtyRef.current = isDirty;
  const savingRef = useRef(saving);
  savingRef.current = saving;

  const statusSignal = status
    ? JSON.stringify([
        status.local?.colab?.active, status.local?.colab?.enabled, status.local?.colab?.llm_model,
        status.registry_bindings?.voice_llm?.binding_mode, status.registry_bindings?.voice_llm?.provider_id,
        status.registry_bindings?.voice_llm?.model_id, status.registry_bindings?.voice_llm?.protocol,
        Boolean(status.registry_bindings?.voice_llm?.enabled), Boolean(status.registry_bindings?.voice_llm?.has_key),
        Boolean(status.registry_bindings?.voice_llm?.valid), status.timings?.[0]?.at_ms, status.timings?.[0]?.turn,
      ])
    : "";

  const applyLoaded = (data, isInitial = false) => {
    const sysOff = typeof data?.system_utc_offset_minutes === "number" && Number.isFinite(data.system_utc_offset_minutes)
      ? Math.max(-720, Math.min(840, Math.trunc(data.system_utc_offset_minutes)))
      : browserUtcOffsetMinutes();
    const rawSettings = data?.settings || {};
    const inferredCustom = typeof rawSettings.lunar_timezone_custom === "boolean"
      ? rawSettings.lunar_timezone_custom
      : (typeof rawSettings.lunar_utc_offset_minutes === "number" && rawSettings.lunar_utc_offset_minutes !== 480);
    const next = {
      ...INITIAL,
      ...rawSettings,
      llm_web_search: Boolean(rawSettings.llm_web_search),
      lunar_timezone_custom: inferredCustom,
      lunar_utc_offset_minutes: inferredCustom ? (rawSettings.lunar_utc_offset_minutes ?? sysOff) : sysOff,
    };
    const nextSources = (next.news_sources || []).map((s) => (s.kind === "newsnow" ? [s.id, "newsnow", s.url, s.source_id].join("|") : [s.id, s.url].join("|"))).join("\n");
    const nextDatasets = (next.rag_dataset_ids || []).join("\n");
    const rawKeys = data?.keys || {};
    const nextSavedLegacy = {
      weather: Boolean(next.weather_enabled || String(next.weather_host || "").trim() || next.weather_latitude !== null || next.weather_longitude !== null || rawKeys.weather),
      news: Boolean(next.news_enabled || String(nextSources || "").trim()),
      rag: Boolean(next.rag_enabled || String(next.rag_host || "").trim() || String(nextDatasets || "").trim() || rawKeys.rag),
    };
    setSystemOffset(sysOff);
    setLlmNativeSearch(data?.llm_native_search || null);
    setConfig(next);
    setKeyStatus(rawKeys);
    setSavedLegacy(nextSavedLegacy);
    setSources(nextSources);
    setDatasets(nextDatasets);
    setKeyChanges(emptyKeys());
    setBaselineSnap(buildSnap(next, nextSources, nextDatasets));
    if (!nextSavedLegacy.weather && !nextSavedLegacy.news && !nextSavedLegacy.rag) setLegacyOpen(false);
    if (isInitial && next.search_enabled) setSearchOpen(true);
  };

  const load = async () => {
    const data = await voiceApi.pluginsStatus();
    applyLoaded(data, false);
  };

  useEffect(() => {
    let mounted = true;
    voiceApi.pluginsStatus().then((data) => {
      if (!mounted) return;
      applyLoaded(data, true);
    }).catch((e) => { if (mounted) setError(e.message); }).finally(() => { if (mounted) setLoading(false); });
    return () => { mounted = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const prevRefreshRef = useRef({ active, statusSignal });
  useEffect(() => {
    if (loading) return;
    const prev = prevRefreshRef.current;
    prevRefreshRef.current = { active, statusSignal };
    if (!active) return;
    if (prev.active === active && prev.statusSignal === statusSignal) return;
    let cancelled = false;
    voiceApi.pluginsStatus().then((data) => {
      if (cancelled) return;
      if (!isDirtyRef.current && !savingRef.current) {
        applyLoaded(data, false);
      } else {
        setLlmNativeSearch(data?.llm_native_search || null);
        if (typeof data?.system_utc_offset_minutes === "number" && Number.isFinite(data.system_utc_offset_minutes)) {
          setSystemOffset(Math.max(-720, Math.min(840, Math.trunc(data.system_utc_offset_minutes))));
        }
      }
    }).catch(() => {});
    return () => { cancelled = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, statusSignal, loading]);

  useEffect(() => {
    const clear = () => setKeyChanges(emptyKeys());
    const tray = listenWindowHidden(clear);
    const hide = () => { if (document.hidden) clear(); };
    document.addEventListener("visibilitychange", hide);
    return () => {
      tray.stop();
      document.removeEventListener("visibilitychange", hide);
    };
  }, []);

  const set = (name, value) => setConfig((old) => ({ ...old, [name]: value }));
  const keyUpdate = (kind, patch) => setKeyChanges((old) => ({ ...old, [kind]: { ...old[kind], ...patch } }));

  const save = async () => {
    const clearing = Object.keys(keyChanges).filter((kind) => keyChanges[kind].action === "clear" && keyStatus[kind]);
    if (clearing.length > 0) {
      const names = clearing.map((kind) => `${KEY_LABEL[kind] || kind} API 密钥`).join("、");
      if (!(await showConfirm(
        `保存后将删除本机已保存的${names}，不能恢复；对应的联网查询会失效，要用时需重新填写。`,
        { title: "清除密钥？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: clearing.length > 1 ? `清除 ${clearing.length} 个密钥并保存` : "清除密钥并保存" },
      ))) return;
    }
    setError(""); setMessage(""); setSaving(true);
    try {
      const nextSources = parseLines(sources);
      if (sources.trim() && nextSources.some((row) => !row.id || !row.url || (row.kind === "newsnow" && !row.source_id))) {
        throw new Error("RSS：编号|HTTPS地址；NewsNow：编号|newsnow|服务地址|来源ID，每行一个");
      }
      let lunarOffset = systemOffset;
      if (config.lunar_timezone_custom) {
        const rawText = String(config.lunar_utc_offset_minutes ?? "").trim();
        if (!rawText) throw new Error("手动指定时区时请填写 UTC 偏移分钟数，或切换回跟随电脑系统时区");
        if (!/^[+-]?\d+$/.test(rawText)) throw new Error("时区 UTC 偏移须为 -720 到 840 之间的整数分钟");
        lunarOffset = Number(rawText);
        if (!Number.isSafeInteger(lunarOffset) || lunarOffset < -720 || lunarOffset > 840) {
          throw new Error("时区 UTC 偏移须为 -720 到 840 之间的整数分钟");
        }
      }
      const next = {
        ...config,
        llm_web_search: Boolean(config.llm_web_search),
        lunar_timezone_custom: Boolean(config.lunar_timezone_custom),
        lunar_utc_offset_minutes: lunarOffset,
        weather_latitude: parseOptionalNumber(config.weather_latitude, "默认纬度"),
        weather_longitude: parseOptionalNumber(config.weather_longitude, "默认经度"),
        news_sources: nextSources,
        rag_dataset_ids: datasets.split(/[\n,]/).map((id) => id.trim()).filter(Boolean),
      };
      await voiceApi.pluginsSave({ settings: next, keys: keyChanges });
      await load();
      setMessage("插件设置已保存。下轮语音对话会重新读取开关与权限。");
    } catch (e) {
      setError(e.message || "保存失败");
    } finally {
      setSaving(false);
    }
  };

  return {
    config, setConfig, llmNativeSearch, systemOffset, searchOpen, setSearchOpen, legacyOpen,
    setLegacyOpen, savedLegacy, keyStatus, keyChanges, sources, setSources, datasets, setDatasets,
    loading, saving, isDirty, error, message, set, keyUpdate, save,
  };
}

export default function VoicePluginsCard({ active = true, status = null }) {
  const {
    config, setConfig, llmNativeSearch, systemOffset, searchOpen, setSearchOpen, legacyOpen,
    setLegacyOpen, savedLegacy, keyStatus, keyChanges, sources, setSources, datasets, setDatasets,
    loading, saving, isDirty, error, message, set, keyUpdate, save,
  } = useVoicePlugins({ active, status });

  const field = (name, label, placeholder = "", type = "text") => (
    <Field
      key={name}
      label={label}
      type={type === "number" ? "text" : type}
      inputMode={type === "number" ? "decimal" : undefined}
      placeholder={placeholder}
      disabled={saving}
      value={config[name] ?? ""}
      onChange={(val) => set(name, val)}
    />
  );

  const toggle = (name, label) => (
    <Check
      disabled={saving}
      checked={Boolean(config[name])}
      onChange={(checked) => set(name, checked)}
      label={label}
    />
  );

  const keyField = (kind, label) => (
    <div className="m-vc-field-group">
      <label className="m-vc-field-label">{label}：{keyStatus[kind] ? "已保存密钥" : "未设置密钥"}</label>
      <PickerSelect
        ariaLabel={`${label} 密钥操作`}
        title={`${label} 密钥操作`}
        value={keyChanges[kind].action}
        disabled={saving}
        options={[
          { value: "keep", label: "保留原密钥" },
          { value: "set", label: "设置新密钥" },
          { value: "clear", label: "清除密钥" },
        ]}
        onSelect={(next) => keyUpdate(kind, { action: next, value: "" })}
      />
      {keyChanges[kind].action === "set" && (
        <Field
          type="password"
          aria-label={`${label} 新密钥`}
          autoComplete="new-password"
          value={keyChanges[kind].value}
          disabled={saving}
          onChange={(val) => keyUpdate(kind, { value: val })}
        />
      )}
    </div>
  );

  const showLegacyWeather = Boolean(savedLegacy.weather || config.weather_enabled || String(config.weather_host || "").trim() || config.weather_latitude !== null || config.weather_longitude !== null || keyStatus.weather);
  const showLegacyNews = Boolean(savedLegacy.news || config.news_enabled || String(sources || "").trim());
  const showLegacyRag = Boolean(savedLegacy.rag || config.rag_enabled || String(config.rag_host || "").trim() || String(datasets || "").trim() || keyStatus.rag);
  const hasLegacyConfigured = showLegacyWeather || showLegacyNews || showLegacyRag;

  return (
    <CardBlock className="m-vc-stack" aria-label="语音信息插件">
      {loading ? <p className="m-vc-muted">正在读取服务设置…</p> : (
        <>
          <div className="m-vc-section">
            {toggle("llm_web_search", "启用大模型原生联网搜索（推荐 · 免额外密钥）")}
            <p className="m-vc-muted">{describeLlmNativeSearch(llmNativeSearch)}</p>
          </div>

          <div className="m-vc-section">
            {toggle("lunar_enabled", "启用本机农历")}
            <details className="m-vc-fold">
              <summary>
                <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
                <span>
                  时区（当前：{config.lunar_timezone_custom
                    ? `手动固定 ${formatUtcOffset(config.lunar_utc_offset_minutes)}`
                    : `跟随电脑系统 ${formatUtcOffset(systemOffset)}`}）
                </span>
              </summary>
              <div className="m-vc-fold-body">
                <div className="m-vc-field-group">
                  <label className="m-vc-field-label">农历计算时区</label>
                  <PickerSelect
                    ariaLabel="农历计算时区"
                    title="农历计算时区"
                    value={config.lunar_timezone_custom ? "custom" : "system"}
                    disabled={saving}
                    options={[
                      { value: "system", label: `跟随电脑系统时区（当前 ${formatUtcOffset(systemOffset)}）` },
                      { value: "custom", label: "手动指定时区" },
                    ]}
                    onSelect={(next) => {
                      const isCustom = next === "custom";
                      setConfig((old) => ({
                        ...old,
                        lunar_timezone_custom: isCustom,
                        lunar_utc_offset_minutes: isCustom && String(old.lunar_utc_offset_minutes ?? "").trim() === ""
                          ? systemOffset
                          : old.lunar_utc_offset_minutes,
                      }));
                    }}
                  />
                </div>
                {config.lunar_timezone_custom && field("lunar_utc_offset_minutes", "时区 UTC 偏移（分钟，如北京 480、纽约 -300）", String(systemOffset), "number")}
              </div>
            </details>
          </div>

          <details className="m-vc-fold" open={searchOpen} onToggle={(e) => setSearchOpen(Boolean(e.currentTarget.open))}>
            <summary>
              <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
              <span>
                第三方联网搜索补充（Tavily / 秘塔 / Exa / Keenable · 供无原生联网的大模型使用{config.search_enabled ? " · 已启用" : ""}）
              </span>
            </summary>
            {searchOpen && (
              <div className="m-vc-fold-body">
                {toggle("search_enabled", "启用联网搜索")}
                <div className="m-vc-field-group">
                  <label className="m-vc-field-label">搜索服务</label>
                  <PickerSelect
                    ariaLabel="搜索服务"
                    title="搜索服务"
                    value={config.search_provider}
                    disabled={saving}
                    options={[
                      { value: "tavily", label: "Tavily" },
                      { value: "metaso", label: "秘塔 Metaso" },
                      { value: "exa", label: "Exa" },
                      { value: "keenable", label: "Keenable" },
                    ]}
                    onSelect={(next) => set("search_provider", next)}
                  />
                </div>
                {config.search_provider === "metaso" ? (
                  <>
                    {field("metaso_host", "秘塔 API 地址", "https://metaso.cn")}
                    {keyField("metaso", "秘塔 API 密钥")}
                  </>
                ) : config.search_provider === "exa" ? (
                  keyField("exa", "Exa API 密钥")
                ) : config.search_provider === "keenable" ? (
                  keyField("keenable", "Keenable API 密钥")
                ) : (
                  <>
                    {field("search_host", "Tavily API 地址", "https://api.tavily.com")}
                    {keyField("search", "Tavily API 密钥")}
                  </>
                )}
              </div>
            )}
          </details>

          {hasLegacyConfigured && (
            <details className="m-vc-fold" open={legacyOpen} onToggle={(e) => setLegacyOpen(Boolean(e.currentTarget.open))}>
              <summary>
                <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
                <span>已配置的旧版接口（天气 / 新闻 RSS / 外部 RAGFlow）</span>
              </summary>
              {legacyOpen && (
                <div className="m-vc-fold-body">
                  {showLegacyWeather && (
                    <div className="m-vc-section">
                      {toggle("weather_enabled", "启用实时天气")}
                      {field("weather_host", "和风天气专属 API 地址", "https://你的专属host")}
                      <div className="m-vc-grid2">
                        {field("weather_latitude", "默认纬度", "39.9", "number")}
                        {field("weather_longitude", "默认经度", "116.4", "number")}
                      </div>
                      <div className="m-vc-field-group">
                        <label className="m-vc-field-label">鉴权方式</label>
                        <PickerSelect
                          title="鉴权方式"
                          value={config.weather_auth}
                          disabled={saving}
                          options={[
                            { value: "api_key", label: "X-QW-Api-Key" },
                            { value: "bearer", label: "Bearer JWT" },
                          ]}
                          onSelect={(next) => set("weather_auth", next)}
                        />
                      </div>
                      {keyField("weather", "天气 API 密钥")}
                    </div>
                  )}
                  {showLegacyNews && (
                    <div className="m-vc-section">
                      {toggle("news_enabled", "启用新闻 RSS")}
                      <Field
                        type="textarea"
                        rows={3}
                        label="新闻来源，每行一个：RSS「编号|HTTPS地址」或 NewsNow「编号|newsnow|服务地址|来源ID」"
                        disabled={saving}
                        value={sources}
                        onChange={setSources}
                        placeholder="tech|https://example.com/feed.xml"
                      />
                    </div>
                  )}
                  {showLegacyRag && (
                    <div className="m-vc-section">
                      <p className="m-vc-muted">连接外部部署的 RAGFlow 知识库服务器。若只需读取本机电脑文件夹，请前往「我的资料」。</p>
                      {toggle("rag_enabled", "启用外部 RAGFlow 知识库检索")}
                      {field("rag_host", "RAGFlow 服务地址", "https://rag.example.com")}
                      <Field
                        type="textarea"
                        rows={3}
                        label="数据集白名单，每行一个 Dataset ID"
                        disabled={saving}
                        value={datasets}
                        onChange={setDatasets}
                      />
                      {keyField("rag", "RAGFlow API 密钥")}
                    </div>
                  )}
                </div>
              )}
            </details>
          )}

          {error && <Warn tone="error" role="alert">{error}</Warn>}
          {message && <p className="m-vc-ok" role="status">{message}</p>}
          <div>
            <p className="m-vc-muted">联网服务默认关闭。开启后查询内容会发给对应服务商，可能产生 API 费用。</p>
            <Button variant="pri" busy={saving} disabled={saving || !isDirty} onClick={save}>
              {saving ? "正在保存…" : "保存联网查询插件"}
            </Button>
          </div>
        </>
      )}
    </CardBlock>
  );
}

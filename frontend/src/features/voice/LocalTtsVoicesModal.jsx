import React from "react";
import { Check, Download, Play, Sparkles, Square, X } from "lucide-react";
import {
  Button,
  Chip,
  Empty,
  Field,
  IconButton,
  ProgressBar,
  Sheet,
  Spinner,
  Warn,
} from "../../ui/index.js";
import { localModelView } from "../../shared/voice/voiceState.js";
import { DownloadProgress, EnableStoppedNote, waitingEnable } from "./builtin/enableAfterDownload.jsx";
import { useLocalTtsVoices } from "./useLocalTtsVoices.js";
import "./builtin/builtinModels.css";

export function LocalTtsVoicesModal({ visible, ...props }) {
  return visible ? <LocalTtsVoicesModalDialog {...props} /> : null;
}

function LocalTtsVoicesModalDialog({
  modelId,
  modelLabel = "",
  currentTtsOn = false,
  currentModelId = "",
  currentSpeaker = null,
  onApplyVoice = null,
  onDownloadModel = null,
  model = null,
  status = null,
  onDownloadAndEnable = null,
  setStatus,
  onClose,
}) {
  const v = useLocalTtsVoices({ modelId, model, onApplyVoice });
  const { data, languages, speakers, filteredSpeakers, langSampleByCode } = v;

  const canFilterLang = languages.length > 1;
  const canFilterGender = new Set(speakers.map((s) => s.gender)).size > 1;
  const showFilterBar = speakers.length > 1;
  const installed = Boolean(data?.installed);
  const totalCount = data?.total_count ?? speakers.length;
  const cachedCount = data?.cached_count ?? 0;
  const allCached = installed && totalCount > 0 && cachedCount >= totalCount;
  const cachePercent = totalCount > 0 ? Math.round((cachedCount / totalCount) * 100) : 0;
  const downloading = !installed && localModelView(model).canCancel;
  const waiting = installed ? null : waitingEnable(status, "tts");
  const titleText = data?.label || modelLabel || "语音合成模型音色与语言包";

  const headerRight = (
    <IconButton
      shape="square"
      size="sm"
      label="关闭"
      disabled={v.modalBusy}
      id="voice-local-tts-modal-close"
      onClick={() => onClose?.()}
    >
      <X aria-hidden="true" />
    </IconButton>
  );

  return (
    <Sheet
      open
      onClose={() => onClose?.()}
      title={titleText}
      size="lg"
      layer="sheet"
      canClose={!v.modalBusy}
      headerLeft={null}
      headerRight={headerRight}
      bodyClassName="m-vm-voices-body"
      id="voice-local-tts-modal"
    >
      {v.loading ? (
        <Spinner size="md" label="正在读取模型语言包与本机试听缓存…" />
      ) : v.loadError ? (
        <Warn tone="error">{v.loadError}</Warn>
      ) : (
        <>
          {data?.note ? <p className="m-vm-muted">{data.note}</p> : null}

          <Warn tone={installed ? (allCached ? "info" : "info") : "warn"} id="voice-local-tts-cache-banner">
            {installed ? (
              allCached ? (
                <div className="m-vm-inline">
                  <Sparkles size={13} aria-hidden="true" />
                  <span>
                    本机试听已全部自动缓存（<b>{cachedCount} / {totalCount}</b>）· 断网秒播
                  </span>
                </div>
              ) : (
                <div className="m-vm-stack">
                  <div className="m-vm-field-head">
                    <span>
                      正在后台缓存试听（<b>{cachedCount} / {totalCount}</b>，优先中文；点任意项可立即试听）
                    </span>
                    <span className="m-mono">{cachePercent}%</span>
                  </div>
                  <ProgressBar value={cachePercent} label="试听缓存进度" />
                </div>
              )
            ) : (
              <div className="m-vm-field-head">
                <span>{downloading ? "正在下载，下完会自动缓存全部试听语音。" : "该模型尚未下载，下载后会自动缓存全部试听语音。"}</span>
                {downloading ? (
                  <DownloadProgress status={status} model={model} setStatus={setStatus} />
                ) : onDownloadModel ? (
                  <Button
                    variant="sec"
                    size="sm"
                    icon={<Download size={13} aria-hidden="true" />}
                    onClick={() => {
                      onDownloadModel(modelId);
                      onClose?.();
                    }}
                    id="voice-local-tts-modal-download"
                  >
                    缺此模型 · 一键下载
                  </Button>
                ) : null}
              </div>
            )}
          </Warn>

          <div className="m-vm-stack">
            <div className="m-vm-section-h">{canFilterLang ? "支持的语言包（点选筛选）" : "支持的语言包"}</div>
            <div className="m-vm-lang-grid" id="voice-local-tts-languages">
              {languages.map((lang) => {
                const active = canFilterLang && v.langFilter === lang.code;
                return (
                  <button
                    key={lang.code}
                    type="button"
                    className={`m-vm-lang-card${active ? " is-active" : ""}`}
                    onClick={() => v.setLangFilter(active ? "all" : lang.code)}
                    disabled={!canFilterLang}
                    aria-pressed={canFilterLang ? active : undefined}
                    id={`voice-local-tts-lang-${lang.code}`}
                  >
                    <div className="m-vm-lang-card-head">
                      <b>{lang.label}</b>
                      <span className={`m-vm-tag ${lang.recommended ? "is-ok" : "is-info"}`}>
                        {lang.count} 个音色{lang.recommended ? " · 推荐" : ""}
                      </span>
                    </div>
                    {lang.note ? <div className="m-vm-muted">{lang.note}</div> : null}
                    <div className="m-vm-muted m-mono">试听语：“{lang.sample_text}”</div>
                  </button>
                );
              })}
            </div>
          </div>

          {installed && onApplyVoice && !currentTtsOn ? (
            <p className="m-vm-muted" id="voice-local-tts-not-active-note">
              顶部「语音合成」现在没用本机模型：这里选的音色会先存下，改用本机合成后生效（在上方「对话流程（5 步）」第 5 步选用）。
            </p>
          ) : null}

          {!installed ? <EnableStoppedNote status={status} kind="tts" /> : null}
          {v.actionNotice ? (
            <Warn tone={v.actionNotice.ok ? "info" : "error"} id="voice-local-tts-action-notice">
              {v.actionNotice.text}
            </Warn>
          ) : null}

          {showFilterBar && (
            <div className="m-vm-filter-bar">
              {(canFilterLang || canFilterGender) ? (
                <div className="m-vm-chip-row" role="group" aria-label="语言与性别筛选">
                  {canFilterLang ? (
                    <Chip active={v.langFilter === "all"} onClick={() => v.setLangFilter("all")}>
                      全部语种 ({speakers.length})
                    </Chip>
                  ) : null}
                  {canFilterGender ? (
                    <>
                      <Chip active={v.genderFilter === "all"} onClick={() => v.setGenderFilter("all")}>全部性别</Chip>
                      <Chip active={v.genderFilter === "female"} onClick={() => v.setGenderFilter(v.genderFilter === "female" ? "all" : "female")}>女声</Chip>
                      <Chip active={v.genderFilter === "male"} onClick={() => v.setGenderFilter(v.genderFilter === "male" ? "all" : "male")}>男声</Chip>
                    </>
                  ) : null}
                </div>
              ) : null}
              <Field
                type="search"
                aria-label="搜索音色"
                placeholder="搜索音色编号、名称或代号（如 45 / 晓北 / zf_）"
                value={v.query}
                onChange={v.setQuery}
                id="voice-local-tts-search"
              />
            </div>
          )}

          <div className="m-vm-speaker-list" id="voice-local-tts-speakers">
            {filteredSpeakers.length === 0 ? (
              <Empty title="没有匹配的音色" detail="请调整筛选条件或清空搜索词。" />
            ) : (
              filteredSpeakers.map((sp) => {
                const isCurrent = currentModelId === modelId && currentSpeaker !== null && Number(currentSpeaker) === sp.id;
                const isActiveInMix = isCurrent && currentTtsOn;
                const isPlaying = v.playingSpeaker === sp.id;
                const isLoadingThis = v.loadingSpeaker === sp.id;
                const isApplyingThis = v.applyingSpeaker === sp.id;
                const isWaitingThis = waiting?.model_id === modelId && waiting.speaker === sp.id;
                return (
                  <div
                    key={sp.id}
                    data-speaker-row={sp.id}
                    className={`m-vm-speaker-row${isActiveInMix ? " is-current" : ""}`}
                    id={`voice-local-tts-row-${sp.id}`}
                  >
                    <div className="m-vm-speaker-main">
                      <div className="m-vm-speaker-title">
                        <span className="m-mono m-vm-muted">#{sp.id}</span>
                        <b title={sp.code ? `音色代号：${sp.code}` : undefined}>{sp.name}</b>
                        <span className={`m-vm-tag ${sp.gender === "female" ? "is-info" : ""}`}>
                          {sp.gender_label}
                        </span>
                        {canFilterLang ? (
                          <span className={`m-vm-tag ${sp.recommended_for_zh ? "is-ok" : ""}`}>
                            {sp.lang_label}
                          </span>
                        ) : null}
                        {!allCached && sp.cached ? (
                          <span className="m-vm-tag is-ok" title="试听语音已缓存在本机磁盘，点击秒播">
                            本机已缓存
                          </span>
                        ) : null}
                        {isActiveInMix ? (
                          <span className="m-vm-tag is-ok">当前启用</span>
                        ) : isCurrent ? (
                          <span className="m-vm-tag is-info">当前本地默认</span>
                        ) : null}
                      </div>
                      {sp.sample_text && sp.sample_text !== langSampleByCode[sp.lang] ? (
                        <div className="m-vm-muted" data-speaker-sample="true">试听语：“{sp.sample_text}”</div>
                      ) : null}
                    </div>

                    <div className="m-vm-speaker-actions">
                      <Button
                        variant="ghost"
                        size="sm"
                        icon={isPlaying ? <Square size={13} aria-hidden="true" /> : <Play size={13} aria-hidden="true" />}
                        busy={isLoadingThis}
                        disabled={!installed || (v.loadingSpeaker !== null && !isLoadingThis)}
                        onClick={() => void v.handlePlay(sp)}
                        title={installed ? (sp.cached ? "直接播放本机缓存试听" : "合成试听并缓存到本机") : "请先下载该合成模型"}
                        id={`voice-local-tts-play-${sp.id}`}
                      >
                        {isPlaying ? "停止" : isLoadingThis ? "合成缓存中…" : "试听"}
                      </Button>

                      {!installed && onDownloadAndEnable ? (
                        <Button
                          variant="pri"
                          size="sm"
                          disabled={isWaitingThis}
                          onClick={() => onDownloadAndEnable(sp)}
                          id={`voice-local-tts-enable-${sp.id}`}
                        >
                          {isWaitingThis ? "下载完自动启用" : "下载并启用"}
                        </Button>
                      ) : onApplyVoice ? (
                        <Button
                          variant={isActiveInMix ? "ghost" : "pri"}
                          size="sm"
                          icon={isCurrent ? <Check size={13} aria-hidden="true" /> : null}
                          busy={isApplyingThis}
                          disabled={!installed || v.modalBusy || isCurrent}
                          onClick={() => void v.handleApply(sp)}
                          title={installed ? "把这个音色存为本机合成的音色（顶部用哪个合成，在上方「对话流程（5 步）」里选）" : "请先下载该合成模型"}
                          id={`voice-local-tts-apply-${sp.id}`}
                        >
                          {isApplyingThis ? "保存中…" : isCurrent ? (isActiveInMix ? "使用中" : "已选此音色") : "选用此音色"}
                        </Button>
                      ) : null}
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </>
      )}
    </Sheet>
  );
}

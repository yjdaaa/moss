import React from "react";
import { Check, Mic, Play, RotateCcw, Save, SkipForward, Square, Trash2 } from "lucide-react";
import { Button, Chip, Field, Pill, ProgressBar, Warn } from "../../../ui/index.js";
import {
  BENCH_RECORDING_STALE_TEXT,
  formatCorpusPromptSegments,
  liveMicLevelView,
  regressionSummaryView,
} from "../../../shared/voice/voiceState.js";
import { useBenchRecordings } from "./useBenchRecordings.js";
import "./builtin.css";
import "./chat-log.css";

const pillTone = (tone) => (tone === "ok" || tone === "warn" || tone === "bad" ? tone : "neutral");

/** VD2 App 内“录制测试语料”引导子块（使用电脑麦克风录制 16 kHz 单声道 WAV，仅存本机主窗口管理）。 */
export function BenchRecordingsSection({ builtin, active = true }) {
  const {
    data, speaker, newSpeakerInput, setNewSpeakerInput, recording, openingMic, elapsedMs,
    livePeak, saving, loading, draft, savedAudioUrl, feedback, audioElRef, guide,
    allSpeakerOptions, selectSentence, selectSpeaker, addSpeaker, startRecording, stopRecording,
    retryRecording, previewAudio, saveRecording, deleteCurrentRecording, clearAllRecordings,
    handleRecorderKeyDown,
  } = useBenchRecordings({ builtin, active });

  const promptParts = formatCorpusPromptSegments(guide.currentItem);
  const previewSrc = draft?.wavDataUrl || savedAudioUrl;
  const vu = liveMicLevelView(livePeak);
  const regView = regressionSummaryView(builtin?.status);
  const locked = recording || openingMic || saving;
  let standardSeq = 0;

  return (
    <div className="m-vb-block" id="voice-bench-recordings-box">
      <div className="m-vb-block-head">
        <h3>录制测试语料（电脑麦克风 · 真人录音）</h3>
        <Pill tone={guide.complete ? "ok" : "neutral"} className="m-vb-pill-sm" id="voice-bench-recordings-progress">
          {guide.progressText}
        </Pill>
        <Pill
          tone={regView.warn ? "warn" : regView.totalCases > 0 ? "ok" : "neutral"}
          className="m-vb-pill-sm"
          id="voice-bench-regression-pill"
          title="在「对话记录与排障」标为“这轮有问题”的轮次自动进入本机回归集"
        >
          回归集：{regView.statusText}
        </Pill>
        {guide.staleCount > 0 && (
          <Pill tone="warn" className="m-vb-pill-sm" id="voice-bench-recordings-stale-count">
            {guide.staleCount} 句已更新，请重录
          </Pill>
        )}
        {guide.hasWakeItem && (
          <Pill
            tone={guide.wakeRecorded ? "ok" : guide.wakeStale ? "warn" : "neutral"}
            className="m-vb-pill-sm"
            id="voice-bench-wake-progress"
          >
            {guide.wakeRecorded ? "唤醒词已录" : guide.wakeStale ? `唤醒词：${BENCH_RECORDING_STALE_TEXT}` : "唤醒词未录"}
          </Pill>
        )}
        {data.total_recordings > 0 && (
          <Button
            size="sm"
            variant="sec"
            className="m-vb-push"
            id="voice-bench-recordings-clear-all"
            icon={<Trash2 size={13} />}
            disabled={locked}
            onClick={() => void clearAllRecordings()}
          >
            删除全部测试录音（{data.total_recordings}）
          </Button>
        )}
      </div>

      <p className="m-vb-muted">
        包含 13 句标准语料 + 1 条唤醒词（给测试自动唤醒用，不计入 13 句覆盖率）。网上能找到就不用你录；唤醒词找不到时请录一次，长期复用。句子更新后旧录音会标“请重录”，不计入已录。录音为 16 kHz 单声道 WAV，仅存本机{" "}
        <code className="m-mono">{`<运行目录>/${data.recordings_dir_rel || "voice-bench/recordings"}/`}</code>
        （不进诊断包与过程记录，不用于声纹）。
      </p>

      <div className="m-bench-speaker-bar">
        <div className="m-vb-row">
          <span className="m-vb-muted">说话人：</span>
          {allSpeakerOptions.map((label) => {
            const spInfo = (data.speakers || []).find((s) => s.speaker === label);
            return (
              <Chip key={label} active={label === speaker} disabled={locked} onClick={() => selectSpeaker(label)}>
                {label}
                {spInfo ? ` (${spInfo.recorded_count}/${spInfo.corpus_count}${spInfo.stale_count > 0 ? ` · 需重录 ${spInfo.stale_count}` : ""})` : ""}
              </Chip>
            );
          })}
        </div>
        <div className="m-bench-speaker-add">
          <Field
            id="voice-bench-new-speaker"
            placeholder="新建标签如 家人 B"
            value={newSpeakerInput}
            disabled={locked}
            onChange={setNewSpeakerInput}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                addSpeaker();
              }
            }}
          />
          <Button size="sm" variant="sec" id="voice-bench-add-speaker" disabled={locked || !newSpeakerInput.trim()} onClick={addSpeaker}>
            添加说话人
          </Button>
        </div>
      </div>

      {loading && guide.itemCount === 0 ? (
        <p className="m-vb-muted">正在加载测试语料列表…</p>
      ) : !guide.currentItem ? (
        <p className="m-vb-muted">未读到测试语料列表。</p>
      ) : (
        <div className="m-bench-recorder" id="voice-bench-recorder-card" tabIndex={0} onKeyDown={handleRecorderKeyDown}>
          <div className="m-bench-nav" role="navigation" aria-label="测试语料句号导航">
            {data.corpus_items.map((item, idx) => {
              const recorded = guide.recordedMap.has(item.id);
              const stale = guide.staleMap.has(item.id);
              const isCur = idx === guide.currentIndex;
              const isWake = item.purpose === "wake" || item.id === "wake_word";
              const pillText = isWake ? "唤醒" : String(++standardSeq);
              const statusSuffix = recorded ? "（已录）" : stale ? `（${BENCH_RECORDING_STALE_TEXT}）` : "（未录）";
              return (
                <button
                  key={item.id}
                  type="button"
                  className={`m-bench-step${isCur ? " is-cur" : ""} ${recorded ? "is-recorded" : stale ? "is-unrecorded is-stale" : "is-unrecorded"}`}
                  disabled={locked}
                  onClick={() => selectSentence(idx)}
                  title={`${isWake ? "唤醒词" : `第 ${pillText} 句`}. ${item.label}${statusSuffix}`}
                >
                  {recorded ? <Check size={11} /> : null}
                  <span>{pillText}</span>
                </button>
              );
            })}
          </div>

          <div className="m-vb-between">
            <div className="m-vb-row">
              <b>
                {guide.isCurrentWakeWord
                  ? `唤醒词 · ${guide.currentItem.label}`
                  : `第 ${guide.currentStandardPosition} / ${guide.totalCount} 句 · ${guide.currentItem.label}`}
              </b>
              {guide.currentSaved ? (
                <Pill tone="ok" className="m-vb-pill-sm">
                  已录（{((guide.currentSaved.duration_ms || 0) / 1000).toFixed(1)}s · 电平 {guide.currentSaved.peak_level}%）
                </Pill>
              ) : guide.currentStale ? (
                <Pill tone="warn" className="m-vb-pill-sm" id="voice-bench-rec-stale-badge">
                  {guide.currentStale.stale_reason || BENCH_RECORDING_STALE_TEXT}
                </Pill>
              ) : (
                <Pill className="m-vb-pill-sm">未录</Pill>
              )}
            </div>
            {guide.currentRecording && (
              <Button size="sm" variant="sec" id="voice-bench-rec-delete-one" disabled={locked} onClick={() => void deleteCurrentRecording()}>
                {guide.currentStale ? "删除旧录音" : guide.isCurrentWakeWord ? "删除唤醒词录音" : "删除此句录音"}
              </Button>
            )}
          </div>

          {guide.currentStale && (
            <Warn id="voice-bench-rec-stale-hint">
              {guide.currentStale.stale_reason || BENCH_RECORDING_STALE_TEXT}：原录音为「
              {guide.currentStale.text || "无原文"}」，与当前{guide.isCurrentWakeWord ? "唤醒词" : "语料"}不一致，
              {guide.isCurrentWakeWord ? "自动唤醒" : "整体测试"}不会使用该条旧录音，请按下方
              {guide.isCurrentWakeWord ? "当前唤醒词" : "新句子"}重新录制。
            </Warn>
          )}

          <div className="m-bench-prompt" id="voice-bench-rec-prompt">
            {promptParts.map((part, idx) =>
              part.type === "pause" ? (
                <Pill key={`p-${idx}`} tone="warn" className="m-vb-pill-sm">{part.label}</Pill>
              ) : (
                <span key={`t-${idx}`}>{part.text}</span>
              ),
            )}
          </div>

          {(guide.currentItem.pause_hint || guide.expectBadges.length > 0) && (
            <div className="m-vb-row" id="voice-bench-rec-expects">
              {guide.expectBadges.map((b) => (
                <Pill key={b.key} tone={pillTone(b.tone)} className="m-vb-pill-sm">{b.text}</Pill>
              ))}
              {guide.currentItem.pause_hint && (
                <span className="m-vb-muted">停顿说明：{guide.currentItem.pause_hint}</span>
              )}
            </div>
          )}

          {recording && (
            <div className="m-vb-stack" id="voice-bench-rec-meter" role="status">
              <ProgressBar
                value={Math.max(3, vu.percent)}
                status={vu.tone === "bad" ? "error" : vu.tone === "warn" ? "paused" : "active"}
                label="麦克风实时音量"
              />
              <span className="m-vb-muted m-mono">实时电平 {vu.percent}% · {vu.hint}</span>
            </div>
          )}

          <div className="m-vb-row">
            <Button
              size="sm"
              variant={guide.canStart && !guide.canSave ? "pri" : "sec"}
              id="voice-bench-rec-start"
              icon={<Mic size={14} />}
              disabled={!guide.canStart}
              onClick={() => void startRecording()}
            >
              {openingMic ? "正在打开麦克风…" : "开始录"}
            </Button>
            <Button
              size="sm"
              variant={guide.canStop ? "danger" : "sec"}
              id="voice-bench-rec-stop"
              icon={<Square size={14} />}
              disabled={!guide.canStop}
              onClick={stopRecording}
            >
              停止{recording ? `（${(elapsedMs / 1000).toFixed(1)}s）` : ""}
            </Button>
            <Button size="sm" variant="sec" id="voice-bench-rec-retry" icon={<RotateCcw size={14} />} disabled={!guide.canRetry} onClick={retryRecording}>
              重录
            </Button>
            <Button size="sm" variant="sec" id="voice-bench-rec-preview" icon={<Play size={14} />} disabled={!guide.canPreview} onClick={() => void previewAudio()}>
              试听
            </Button>
            <Button size="sm" variant={guide.canSave ? "pri" : "sec"} id="voice-bench-rec-save" icon={<Save size={14} />} disabled={!guide.canSave} onClick={() => void saveRecording()}>
              {saving ? "保存中…" : "保存录音"}
            </Button>
            <Button size="sm" variant="sec" id="voice-bench-rec-next" icon={<SkipForward size={14} />} disabled={!guide.canNext} onClick={() => selectSentence(guide.nextIndex)}>
              下一句
            </Button>
            <span className="m-vb-muted">快捷键：空格 录/停 · 回车 保存并跳下一句</span>
          </div>

          {previewSrc && <audio ref={audioElRef} controls src={previewSrc} className="m-chat-audio" />}

          {feedback && (
            <Warn
              id="voice-bench-rec-feedback"
              tone={feedback.tone === "bad" ? "error" : feedback.tone === "warn" ? "warn" : "info"}
            >
              {feedback.text}
            </Warn>
          )}
        </div>
      )}
    </div>
  );
}

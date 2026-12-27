import React from "react";
import { ChevronRight } from "lucide-react";
import { Button, Pill } from "../../../ui/index.js";
import {
  VOICE_TURN_LATENCY_HINT,
  isVoiceTurnUnspoken,
  traceIssueDisplayLabel,
  voiceInputSourceView,
  voiceOutcomeLabel,
  voicePromptCacheHitText,
  voiceTurnLatencyText,
} from "../../../shared/voice/voiceState.js";
import { formatTime } from "./shared.js";
import { ChatTraceIssueForm } from "./ChatTraceIssueForm.jsx";

const pillTone = (tone) => (tone === "ok" || tone === "warn" || tone === "bad" ? tone : "neutral");

/** 单轮对话卡片：先展示对话气泡，音源/工具调用/原识别/缓存等技术细节折叠在底部。 */
export function ChatTraceItem({
  trace,
  traceKey: key,
  chat,
  selectionBar,
}) {
  const {
    audioUrls, localLabels, localIssues, issueDraftKey, setIssueDraftKey, issueTools,
    issueForm, setIssueForm, saving, audioElsRef, deviceLabel, timingByTurnKey,
    deleteTrace, openSelectionForTrace, captureSelection, saveTraceGroundTruth,
    toggleTraceAudio, openIssueEditor, saveTraceIssue, unmarkTraceIssue,
  } = chat;

  const correctedChanged = Boolean(trace.corrected_asr && trace.corrected_asr !== trace.raw_asr);
  const spokenDiffers = Boolean(trace.spoken && trace.reply && trace.spoken !== trace.reply);
  const srcView = voiceInputSourceView(trace);
  const unspokenReply = isVoiceTurnUnspoken(trace);
  const refText = localLabels[key] || trace.reference_text || "";
  const issue = Object.hasOwn(localIssues, key) ? localIssues[key] : trace.issue;
  const audioSrc = audioUrls[key];
  const editingIssue = issueDraftKey === key;
  const outcomeView = voiceOutcomeLabel(trace.outcome);
  const timingItem = timingByTurnKey.get(`${trace.session_id || ""}:${trace.turn}`);
  const v2vMs = typeof trace.voice_to_voice_ms === "number" && Number.isFinite(trace.voice_to_voice_ms)
    ? trace.voice_to_voice_ms
    : timingItem?.voice_to_voice_ms ?? null;
  const v2vText = voiceTurnLatencyText(v2vMs);
  const promptTokens = typeof trace.prompt_tokens === "number" && Number.isFinite(trace.prompt_tokens)
    ? trace.prompt_tokens
    : timingItem?.prompt_tokens ?? null;
  const cachedTokens = typeof trace.cached_prompt_tokens === "number" && Number.isFinite(trace.cached_prompt_tokens)
    ? trace.cached_prompt_tokens
    : timingItem?.cached_prompt_tokens ?? null;
  const cacheHitText = voicePromptCacheHitText(promptTokens, cachedTokens);
  const tools = Array.isArray(trace.tools) ? trace.tools : [];

  return (
    <article className="m-chat-card" data-chat-trace-card="true">
      <div className="m-chat-card-head">
        <b>第 {trace.turn} 轮</b>
        <span className="m-vb-muted m-mono">{formatTime(trace.at)}</span>
        {trace.device_id && <span className="m-vb-muted">{deviceLabel(trace.device_id)}</span>}
        {v2vText && (
          <span className="m-vb-muted" data-voice-to-voice-ms={v2vMs} title={VOICE_TURN_LATENCY_HINT}>
            · {v2vText}
          </span>
        )}
        <Pill tone={pillTone(outcomeView.tone)} className="m-chat-tag">{outcomeView.text}</Pill>
        {(trace.bench_window || trace.simulated) && (
          <Pill
            tone={trace.bench_window ? "warn" : "neutral"}
            className="m-chat-tag"
            title={
              trace.bench_window
                ? "本轮在整体测试时间窗内执行，已锁定物理动作且不写入长期记忆"
                : "本轮来自文字直通模拟联调，已禁止物理动作且不写入长期记忆"
            }
          >
            {trace.bench_window ? "模拟（整体测试）" : "模拟"}
          </Pill>
        )}
        {issue && (
          <Pill
            tone="warn"
            className="m-chat-tag"
            data-issue-type={issue.type}
            title={[
              issue.note ? `期望说明：${issue.note}` : "",
              issue.expected_tool ? `期望工具：${issue.expected_tool}` : "",
              issue.case_id ? `回归用例：${issue.case_id}` : "",
            ].filter(Boolean).join(" · ") || "已标记问题并收入回归集"}
          >
            问题：{traceIssueDisplayLabel(issue)} · 已入回归集
          </Pill>
        )}
        {refText && (
          <span className="m-vb-ok" title="已写入过程记录真值标注，可直接用于离线识别测评">
            测评真值：{refText}
          </span>
        )}
        {trace.truncated && (
          <span className="m-vb-warn" title="超长文本或过多工具调用已按上限裁剪">
            已截断{trace.tools_dropped ? `（另有 ${trace.tools_dropped} 个工具调用未保留）` : ""}
          </span>
        )}
      </div>

      {/* 对话内容优先呈现 */}
      <div className="m-chat-bubbles">
        <div className="m-chat-bubble m-chat-bubble-user" onMouseUp={() => captureSelection(trace, key)}>
          <span className="m-chat-bubble-label">你说（划选错词可纠偏）</span>
          <span className="m-chat-bubble-text">{trace.corrected_asr || trace.raw_asr || "—"}</span>
        </div>
        {trace.reply && (
          <div className="m-chat-bubble m-chat-bubble-bot">
            <span className="m-chat-bubble-label">小智</span>
            <span className="m-chat-bubble-text">{trace.reply}</span>
            {spokenDiffers && (
              <small className="m-vb-muted">屏幕已播：{trace.spoken}</small>
            )}
            {unspokenReply && (
              <small className="m-vb-warn" data-unspoken-warning>实际播报：未播出声音</small>
            )}
          </div>
        )}
        {!trace.reply && unspokenReply && (
          <div className="m-vb-warn" data-unspoken-warning>实际播报：未播出声音</div>
        )}
      </div>

      {selectionBar}

      {audioSrc && (
        <audio
          controls
          src={audioSrc}
          className="m-chat-audio"
          ref={(el) => {
            if (el) audioElsRef.current.set(key, el);
            else audioElsRef.current.delete(key);
          }}
          onPlay={() => {
            audioElsRef.current.forEach((other, otherKey) => {
              if (otherKey !== key && other && !other.paused) {
                try {
                  other.pause();
                } catch {
                  // 忽略释放异常
                }
              }
            });
          }}
        />
      )}

      {editingIssue && issueTools && (
        <ChatTraceIssueForm
          trace={trace}
          traceKey={key}
          issueForm={issueForm}
          setIssueForm={setIssueForm}
          saving={saving}
          onSave={saveTraceIssue}
          onCancel={() => setIssueDraftKey("")}
        />
      )}

      <div className="m-chat-card-actions">
        {trace.has_audio && (
          <Button size="sm" variant="sec" disabled={saving} onClick={() => void toggleTraceAudio(trace, key)}>
            {audioSrc ? "收起录音" : "▶ 听录音"}
          </Button>
        )}
        {trace.raw_asr && (
          <Button size="sm" variant="sec" onClick={() => openSelectionForTrace(trace, trace.raw_asr, key)}>
            纠偏此句
          </Button>
        )}
        {trace.raw_asr && trace.date && srcView.key !== "text_inject" && (
          <Button
            size="sm"
            variant="sec"
            disabled={saving}
            onClick={() => void saveTraceGroundTruth(trace, trace.corrected_asr || trace.raw_asr, true)}
          >
            ✓ 识别正确
          </Button>
        )}
        {trace.has_audio && issueTools && (
          <>
            <Button
              size="sm"
              variant="sec"
              data-action="mark-issue"
              disabled={saving}
              onClick={() => (editingIssue ? setIssueDraftKey("") : openIssueEditor(trace, key, issue, refText))}
            >
              {issue ? "编辑问题" : "这轮有问题"}
            </Button>
            {issue && (
              <Button size="sm" variant="sec" data-action="unmark-issue" disabled={saving} onClick={() => void unmarkTraceIssue(trace, key, issue)}>
                取消标记
              </Button>
            )}
          </>
        )}
        <Button
          size="sm"
          variant="ghost"
          data-action="delete-trace"
          title="先隐藏，5 秒内可撤销；录音与过程记录不受影响"
          disabled={saving}
          onClick={() => deleteTrace(trace)}
        >
          删除
        </Button>
      </div>

      {/* 技术细节默认折叠，点开再看 */}
      <details className="m-chat-tech">
        <summary>
          <ChevronRight size={14} className="m-vb-fold-chev" aria-hidden="true" />
          <span>
            技术细节 · 音源：{srcView.text}
            {tools.length > 0 ? ` · ${tools.length} 个工具调用` : ""}
            {cacheHitText ? ` · ${cacheHitText}` : ""}
          </span>
        </summary>
        <div className="m-chat-tech-body">
          <div className="m-chat-card-head">
            <Pill tone={pillTone(srcView.tone)} className="m-chat-tag" data-input-source={srcView.key}>
              音源：{srcView.text}
            </Pill>
            {cacheHitText && <span className="m-vb-muted" data-prompt-cache-hit>{cacheHitText}</span>}
          </div>
          {correctedChanged && trace.raw_asr && <div className="m-vb-muted">原始识别：{trace.raw_asr}</div>}
          {tools.length > 0 && (
            <div className="m-chat-stack">
              {tools.map((t, ti) => (
                <details key={ti} className="m-vb-fold">
                  <summary className="m-mono">
                    <ChevronRight size={14} className="m-vb-fold-chev" aria-hidden="true" />
                    <span>工具调用：{t.name}</span>
                    {t.blocked && <Pill tone="warn" className="m-chat-tag">模拟门禁已拒绝</Pill>}
                  </summary>
                  <div className="m-vb-fold-body">
                    <div className="m-vb-muted m-mono">参数：{t.arguments || "{}"}</div>
                    {t.block_reason && <div className="m-vb-muted">拦截原因：{t.block_reason}</div>}
                    <div className="m-vb-muted m-mono">结果：{t.result || "—"}</div>
                  </div>
                </details>
              ))}
            </div>
          )}
        </div>
      </details>
    </article>
  );
}

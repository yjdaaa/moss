import React from "react";
import { ChevronRight, Download } from "lucide-react";
import { Button, Check, Field, Warn } from "../../../ui/index.js";
import { VoiceGroup } from "../../../ui/VoiceLayout.jsx";
import {
  CHAT_LOG_RETENTION_OPTIONS,
  chatLogStatsDetail,
  chatLogStatsText,
  retentionLabel,
} from "../../../voiceState/chatLogHistory.js";
import {
  VOICE_TIMING_STAGES,
  VOICE_TURN_LATENCY_HINT,
  voiceOutcomeLabel,
  voiceTurnLatencyText,
} from "../../../shared/voice/voiceState.js";
import { ChatTraceItem } from "./ChatTraceItem.jsx";
import { TRACES_PAGE_STEP, useChatLog } from "./useChatLog.js";
import "./builtin.css";
import "./chat-log.css";

export { useChatLog };

function LiveDebugTracesInner({ builtin }) {
  const chat = useChatLog({ builtin });
  const {
    enabled, processTraceEnabled, hotwordsSupported, timingItems, query, setQuery, appliedQuery,
    items, hasMore, listState, stats, exporting, selectedWord, setSelectedWord, rightWord,
    setRightWord, activeTrace, activeSelectionKey, issueTools, setIssueTools, feedback, saving,
    rightWordInputRef, traceKey, loadFirstPage, loadMorePage, undoable, shownTraces, retentionDays,
    lowDisk, copyTimings, summaryParts, toggleDebug, toggleProcessTrace, clearDebug,
    clearProcessTrace, exportHistory, changeRetention, cancelSelection, addCorrection, addHotword,
  } = chat;

  const wrongTrimmed = selectedWord.trim();
  const rightTrimmed = rightWord.trim();
  const wrongChars = [...wrongTrimmed].length;
  const rightChars = [...rightTrimmed].length;
  const canSubmitCorrection =
    !saving &&
    wrongChars > 0 &&
    rightChars > 0 &&
    wrongChars <= 24 &&
    rightChars <= 24 &&
    wrongTrimmed !== rightTrimmed &&
    !wrongTrimmed.includes("=") &&
    !rightTrimmed.includes("=");
  const canSubmitHotword = !saving && wrongChars > 0 && wrongChars <= 32;
  const selectionOpen = Boolean(activeTrace || activeSelectionKey || selectedWord);
  const inlineSelectionMatched = Boolean(
    selectionOpen &&
      activeSelectionKey &&
      shownTraces.some((t, i) => traceKey(t, i) === activeSelectionKey),
  );

  const renderSelectionBar = () => (
    <div className="m-chat-sel-bar" id="voice-debug-selection-bar">
      <span>待纠偏：</span>
      <Field
        maxLength={120}
        aria-label="待纠偏的原词或原句"
        inputClassName="m-mono"
        value={selectedWord}
        onChange={setSelectedWord}
        onKeyDown={(e) => {
          if (e.isComposing || e.keyCode === 229) return;
          if (e.key === "Escape") {
            e.preventDefault();
            cancelSelection();
          }
        }}
      />
      <span>→</span>
      <Field
        ref={rightWordInputRef}
        id="voice-debug-right-word"
        maxLength={24}
        placeholder="输入正确词（最多 24 字）"
        value={rightWord}
        onChange={setRightWord}
        onKeyDown={(e) => {
          if (e.isComposing || e.keyCode === 229) return;
          if (e.key === "Enter" && canSubmitCorrection) {
            e.preventDefault();
            void addCorrection();
          } else if (e.key === "Escape") {
            e.preventDefault();
            cancelSelection();
          }
        }}
      />
      <Button size="sm" variant="pri" disabled={!canSubmitCorrection} onClick={addCorrection} id="voice-debug-add-correction">
        加入同音纠偏
      </Button>
      {hotwordsSupported && (
        <Button size="sm" variant="sec" disabled={!canSubmitHotword} onClick={() => addHotword(selectedWord)} id="voice-debug-add-hotword">
          直接加为热词
        </Button>
      )}
      <Button size="sm" variant="ghost" onClick={cancelSelection}>取消</Button>
      <span className="m-vb-muted">
        {wrongChars > 24
          ? `同音纠偏单侧最多 24 字（当前 ${wrongChars} 字），请把左侧删留为听错的词段后再保存。`
          : `顺手加一条纠偏并同步记为本轮识别测评真值；${hotwordsSupported ? "纠偏表和热词的完整列表" : "同音纠偏表"}在“模型 › 对话体验”里管理。`}
      </span>
    </div>
  );

  const manageSummary = [
    enabled ? "记录已开" : "记录已停",
    retentionLabel(retentionDays),
    stats?.count ? `${stats.count} 条` : "",
  ].filter(Boolean).join(" · ");

  return (
    <VoiceGroup id="live-debug-traces" title="对话记录与排障" summary={summaryParts.join(" · ")} defaultOpen>
      <div className="m-chat-stack" id="voice-live-debug">
        {(items.length > 0 || appliedQuery || query) && (
          <div className="m-chat-search-row">
            <Field
              id="voice-chat-log-search"
              type="search"
              placeholder="搜索原话、回复内容、工具名或设备…"
              value={query}
              onChange={setQuery}
            />
            {appliedQuery && !listState.loading && (
              <span className="m-vb-muted">
                找到 {items.length}
                {hasMore ? "+" : ""} 条
              </span>
            )}
          </div>
        )}

        <details className="m-vb-fold m-chat-manage" id="voice-chat-log-manage">
          <summary>
            <ChevronRight size={15} className="m-vb-fold-chev" aria-hidden="true" />
            <span>记录设置与导出</span>
            <span className="m-vb-muted m-vb-push">{manageSummary}</span>
          </summary>
          <div className="m-vb-fold-body">
            <div className="m-chat-toolbar">
              <Check
                id="voice-debug-trace-switch"
                checked={enabled}
                disabled={saving}
                onChange={toggleDebug}
                label="保存语音对话记录（保存在本机，重启不丢失）"
              />
              <Check
                id="voice-process-trace-switch"
                checked={processTraceEnabled}
                disabled={saving}
                onChange={toggleProcessTrace}
                label="同时保存完整过程记录与原始录音（按音源打标，供离线识别测评复用）"
              />
              <label className="m-chat-inline-field">
                <span>保留时长</span>
                <select
                  className="m-chat-select"
                  id="voice-chat-log-retention"
                  value={retentionDays}
                  disabled={saving}
                  onChange={(e) => void changeRetention(e.target.value)}
                  aria-label="对话记录与录音保留时长"
                >
                  {CHAT_LOG_RETENTION_OPTIONS.map((option) => (
                    <option key={option.days} value={option.days}>{option.label}</option>
                  ))}
                </select>
              </label>
            </div>

            {stats && (
              <p className="m-vb-muted" id="voice-chat-log-stats" title={chatLogStatsDetail(stats)}>
                {chatLogStatsText(stats)}
                {stats.count > 0 && `（${chatLogStatsDetail(stats)}）`}
              </p>
            )}

            <div className="m-chat-toolbar">
              <Button
                size="sm"
                variant="sec"
                icon={<Download size={13} />}
                disabled={exporting || saving || (stats?.count ?? items.length) === 0}
                onClick={() => void exportHistory("json")}
                id="voice-chat-log-export-json"
              >
                导出 JSON{appliedQuery ? "（当前搜索）" : ""}
              </Button>
              <Button
                size="sm"
                variant="sec"
                icon={<Download size={13} />}
                disabled={exporting || saving || (stats?.count ?? items.length) === 0}
                onClick={() => void exportHistory("markdown")}
                id="voice-chat-log-export-md"
              >
                导出 Markdown{appliedQuery ? "（当前搜索）" : ""}
              </Button>
              {(stats?.count ?? items.length) > 0 && (
                <Button size="sm" variant="sec" disabled={saving} onClick={clearDebug} id="voice-debug-trace-clear">
                  清空对话记录
                </Button>
              )}
              {(stats?.trace?.bytes ?? 0) > 0 && (
                <Button size="sm" variant="sec" disabled={saving} onClick={clearProcessTrace} id="voice-trace-clear">
                  清空过程记录与录音
                </Button>
              )}
              {timingItems.length > 0 && (
                <Button size="sm" variant="sec" onClick={copyTimings} id="voice-timings-copy">
                  复制耗时数据（{timingItems.length} 轮）
                </Button>
              )}
            </div>

            {items.length > 0 && (
              <details
                className="m-vb-fold"
                id="voice-trace-advanced"
                open={issueTools}
                onToggle={(event) => {
                  setIssueTools(Boolean(event.currentTarget.open));
                }}
              >
                <summary>
                  <ChevronRight size={15} className="m-vb-fold-chev" aria-hidden="true" />
                  <span>高级：标记问题</span>
                </summary>
                <div className="m-vb-fold-body">
                  <p className="m-vb-muted">
                    展开后，有录音的每一轮会多出“这轮有问题”按钮：写下哪里不对，保存后自动加入回归集，供以后复测。平时用不到，收起即可。
                  </p>
                </div>
              </details>
            )}
          </div>
        </details>

        {lowDisk && (
          <Warn id="voice-trace-low-disk" role="status">
            磁盘剩余不足 5 GB，已暂停保存录音（文字记录照常保存，不会自动删除已有记录）
          </Warn>
        )}

        {!enabled && (shownTraces.length > 0 || appliedQuery) && (
          <p className="m-vb-muted">当前已暂停记录新的语音对话；下方仍可查看之前已保存的历史记录。</p>
        )}
        {feedback && <div className="m-vb-ok" role="status">{feedback}</div>}

        {listState.error && items.length === 0 ? (
          <>
            {selectionOpen ? renderSelectionBar() : null}
            <Warn tone="error" id="voice-chat-log-error" action={<Button size="sm" variant="sec" onClick={() => void loadFirstPage(appliedQuery)}>重试</Button>}>
              读取对话记录失败：{listState.error}
            </Warn>
          </>
        ) : listState.loading && items.length === 0 ? (
          <p className="m-vb-muted">正在读取对话记录…</p>
        ) : shownTraces.length === 0 && undoable.pending.length === 0 ? (
          <>
            {selectionOpen ? renderSelectionBar() : null}
            <p className="m-vb-muted">
              {appliedQuery
                ? `没有找到包含“${appliedQuery}”的对话记录。`
                : enabled ? "唤醒小智说话后，对话会自动保存在这里。"
                : "对话记录已暂停，当前没有已保存的历史记录。如需保存，请在上方记录设置中开启。"}
            </p>
          </>
        ) : (
          <>
            {selectionOpen && !inlineSelectionMatched ? renderSelectionBar() : null}
            {undoable.pending.map(({ id, item }) => (
              <div key={`undo-${id}`} role="status" className="m-vb-row" data-undo-for={id}>
                <span className="m-vb-muted">已删除第 {item.turn} 轮“{String(item.raw_asr || "").slice(0, 16)}”</span>
                <Button size="sm" variant="sec" onClick={() => undoable.undo(id)}>撤销</Button>
              </div>
            ))}
            <div className="m-chat-list">
              {shownTraces.map((trace, idx) => {
                const key = traceKey(trace, idx);
                const showInlineSelection = Boolean(selectionOpen && key === activeSelectionKey);
                return (
                  <ChatTraceItem
                    key={key}
                    trace={trace}
                    traceKey={key}
                    chat={chat}
                    selectionBar={showInlineSelection ? renderSelectionBar() : null}
                  />
                );
              })}
            </div>
            {(hasMore || listState.error) && (
              <div className="m-vb-row" id="voice-traces-more-bar">
                <Button
                  size="sm"
                  variant="sec"
                  id="voice-traces-show-more"
                  disabled={listState.loading}
                  onClick={() => void loadMorePage()}
                >
                  {listState.loading
                    ? "正在读取…"
                    : !appliedQuery && stats?.count > items.length
                      ? `再显示 ${Math.min(TRACES_PAGE_STEP, stats.count - items.length)} 条（还剩 ${stats.count - items.length} 条）`
                      : `再显示 ${TRACES_PAGE_STEP} 条`}
                </Button>
                {listState.error && <span className="m-vb-bad">读取失败：{listState.error}</span>}
              </div>
            )}
          </>
        )}

        {timingItems.length > 0 && (
          <div id="voice-turn-timings" className="m-chat-stack">
            <span className="m-vb-muted">最近对话各阶段耗时（最近 {timingItems.length} 轮，最多保留 50 轮，服务重启不清空；从本轮开始拾音算起）：</span>
            {timingItems.map((item, index) => (
              <details key={index} className="m-vb-fold" open={index === 0}>
                <summary>
                  <ChevronRight size={15} className="m-vb-fold-chev" aria-hidden="true" />
                  <span>
                    第 {item.turn} 轮 · {voiceOutcomeLabel(item.outcome).text} · {item.models.join(" / ")}{item.device_id ? ` · 设备 ${item.device_id}` : ""}
                    {voiceTurnLatencyText(item.voice_to_voice_ms) ? (
                      <>
                        {" · "}
                        <span title={VOICE_TURN_LATENCY_HINT}>{voiceTurnLatencyText(item.voice_to_voice_ms)}</span>
                      </>
                    ) : null}
                  </span>
                </summary>
                <div className="m-vb-fold-body">
                  <div className="m-vb-table-wrap">
                    <table className="m-vb-table">
                      <thead>
                        <tr>
                          <th>阶段</th>
                          <th>毫秒</th>
                        </tr>
                      </thead>
                      <tbody>
                        {Object.entries(item.stages).map(([stage, ms]) => (
                          <tr key={stage}>
                            <td>{VOICE_TIMING_STAGES[stage] || stage}</td>
                            <td className="m-num">{ms}</td>
                          </tr>
                        ))}
                        {item.tools.map((tool, i) => (
                          <tr key={`tool-${i}`}>
                            <td>工具 {tool.name}</td>
                            <td className="m-num">{tool.ms}（调用耗时）</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                </div>
              </details>
            ))}
          </div>
        )}
      </div>
    </VoiceGroup>
  );
}

export const LiveDebugTraces = React.memo(
  LiveDebugTracesInner,
  (prev, next) => prev.active === false && next.active === false,
);

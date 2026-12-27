import React, { useEffect, useRef, useState } from "react";
import { Check, Copy, OctagonX, X } from "lucide-react";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { VoiceGroup, gotoVoiceGroup, setVoiceGroupOpen } from "../../../components/VoiceLayout.jsx";
import { LaserBenchSection } from "../LaserBenchSection.jsx";
import {
  DEBUG_CAMERA_VIEW_GRANT_CONFIRM_OPTIONS,
  DEBUG_CAMERA_VIEW_GRANT_CONFIRM_TEXT,
  DEBUG_TEXT_INJECT_CONFIRM_OPTIONS,
  DEBUG_TEXT_INJECT_CONFIRM_TEXT,
  aiBenchChecklistView,
  aiBenchSummaryView,
  benchWindowsUnconfirmed,
  buildAiBenchPrompt,
  debugInjectStateView,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import { BenchRecordingsSection } from "./BenchRecordingsSection.jsx";
import { formatTime } from "./shared.js";

/**
 * VD6 / LD / n151「AI 联调与测试」（挂在左侧「AI 中心 › AI 测试与验收」）：
 * - 内置语音（builtin）主区聚焦必要状态（联调开关、小智在线、问题回归集）与核心复制按钮；
 *   外放全链路提示词、网上真人语音、13 句标准语料录音台与合成横评收进默认折叠的“高级”分组；
 * - 非内置模式下只显示「激光雕刻机测试」子块；
 * - `embedded`：外层已有分组时只输出内容，不再套一层分组框与标题，摘要与警告色由外层用 `aiBenchSummaryView` 显示。
 */
export function AiBenchAssistantCard({
  mode = "builtin",
  builtin = null,
  active = true,
  connectionStatus = null,
  dryRunStatus = null,
  onDryRunChange = null,
  onOpenConnection = null,
  embedded = false,
}) {
  const status = builtin?.status;
  const busy = builtin?.busy;
  const act = builtin?.act;
  const [copiedKind, setCopiedKind] = useState("");
  const [issueNote, setIssueNote] = useState("");
  const [stoppingId, setStoppingId] = useState("");
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const copyTimerRef = useRef(null);

  useEffect(() => () => {
    if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
  }, []);

  const isBuiltin = mode === "builtin";
  const voiceStatusError = isBuiltin && status?.error ? String(status.error) : "";
  const voiceStatusLoading = isBuiltin && !status;
  const showVoice = isBuiltin && Boolean(status && !status.error);
  const showOfficialDebugSwitch = !isBuiltin && Boolean(status && !status.error);
  const checklist = showVoice || showOfficialDebugSwitch ? aiBenchChecklistView(status) : null;
  const debugInject = showVoice || showOfficialDebugSwitch ? debugInjectStateView(status) : null;
  const hasBenchWindow = Boolean(showVoice && checklist?.activeBenchWindows?.length);
  const benchUnconfirmed = benchWindowsUnconfirmed(status);
  const { summary, tone, benchOrDryRunActive } = aiBenchSummaryView({ mode, status, connectionStatus, dryRunStatus });
  useEffect(() => {
    if (!embedded && benchOrDryRunActive) {
      setVoiceGroupOpen("ai-bench-hub", true, { persist: false });
    }
  }, [embedded, benchOrDryRunActive]);

  const copyPrompt = async (kind = "analyze_issues") => {
    const options = { issueNote };
    if (kind === "asr") {
      // 状态里只有最近 30 条对话，已标注真值的总数要向后端取（只在复制识别测评提示词时才遍历标注文件）
      try {
        const stats = await voiceApi.chatLogStats(undefined, { labels: true });
        if (Number.isFinite(Number(stats?.labels?.labeled))) options.labeledCount = Number(stats.labels.labeled);
      } catch {
        // 取不到就只按最近一小段数，提示词里会注明
      }
    }
    const prompt = buildAiBenchPrompt(status, kind, options);
    try {
      await navigator.clipboard.writeText(prompt);
      setCopiedKind(kind);
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopiedKind(""), 2500);
    } catch {
      await showAlert("无法写入剪贴板，请检查系统剪贴板权限", { title: "复制失败", tone: "error" });
    }
  };

  const handleGotoItem = (goto) => {
    if (!goto) return;
    gotoVoiceGroup(goto.tab, goto.group, goto.target);
    if (goto.target && typeof document !== "undefined") {
      const el = document.getElementById(goto.target);
      if (el) {
        const fold = el.closest("details");
        if (fold) fold.open = true;
        if (typeof el.scrollIntoView === "function") {
          el.scrollIntoView({ behavior: "smooth", block: "center" });
        }
        const box = el.closest(".voice-block, .voice-debug-card") || el;
        box.classList.add("ai-bench-flash");
        setTimeout(() => box.classList.remove("ai-bench-flash"), 1400);
      }
    }
  };

  const stopBenchWindow = async (deviceId) => {
    setStoppingId(deviceId);
    try {
      await voiceApi.deviceRequest(deviceId, "close_bench_window");
      builtin.benchWindowEnded(deviceId);
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "结束测试时间窗失败", tone: "error" });
    } finally {
      setStoppingId("");
    }
  };

  const toggleDebugInject = async (on) => {
    if (on) {
      const ok = await showConfirm(
        DEBUG_TEXT_INJECT_CONFIRM_TEXT,
        DEBUG_TEXT_INJECT_CONFIRM_OPTIONS,
      );
      if (!ok) return;
    }
    await act?.(on ? "开启本机 AI 调试注入" : "关闭本机 AI 调试注入", () =>
      voiceApi.localSave({ debug_text_inject_enabled: on }),
    );
  };

  const grantCameraViewOnce = async () => {
    const ok = await showConfirm(
      DEBUG_CAMERA_VIEW_GRANT_CONFIRM_TEXT,
      DEBUG_CAMERA_VIEW_GRANT_CONFIRM_OPTIONS,
    );
    if (!ok) return;
    await act?.("允许 AI 看下一张照片", () => voiceApi.debugCameraViewGrant());
  };

  const renderCameraViewGrantRow = () => {
    if (!debugInject?.enabled) return null;
    const grant = debugInject.cameraViewGrant;
    return (
      <div
        className="voice-muted ai-bench-check-meta-line"
        id="voice-debug-camera-view-grant-row"
        style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8, marginTop: 6 }}
      >
        <button
          type="button"
          id="voice-debug-camera-view-grant-btn"
          className="btn btn-ghost voice-inline-btn"
          disabled={Boolean(busy)}
          onClick={() => void grantCameraViewOnce()}
        >
          允许 AI 看下一张照片
        </button>
        <span id="voice-debug-camera-view-grant-status">
          {grant?.granted
            ? `已允许看下一张 · 到期 ${formatTime(grant.expiresAt)}（单次有效，用完或关开关即作废）`
            : "默认不回传照片也不送识图；点击后 5 分钟内单次有效，关开关即作废"}
        </span>
      </div>
    );
  };

  const content = (
    <div className="voice-stack" id="voice-ai-bench-card">
      {voiceStatusLoading && (
        <div className="voice-hint" id="voice-ai-bench-voice-loading" role="status">
          正在读取内置语音联调状态…
        </div>
      )}
      {voiceStatusError && (
        <div className="voice-hint voice-hint--bad ai-bench-status-row" id="voice-ai-bench-voice-error" role="alert">
          <span>读取内置语音联调状态失败：{voiceStatusError}</span>
          {typeof builtin?.refresh === "function" && (
            <button
              type="button"
              id="voice-ai-bench-retry"
              className="btn btn-ghost voice-inline-btn"
              disabled={Boolean(busy)}
              onClick={() => void builtin.refresh()}
            >
              重试
            </button>
          )}
        </div>
      )}
      {showVoice && (
        <div className="voice-stack" id="voice-ai-bench-voice-section">
          <div className="ai-bench-section-head">小智语音联调</div>
          {hasBenchWindow && (
            <div className="voice-hint voice-hint--warn" id="voice-ai-bench-active-banner">
              <div className="ai-bench-banner-row">
                {benchUnconfirmed ? (
                  <span>
                    <b>测试状态待确认</b>：
                    {status.poll_error ? `状态刷新失败（${status.poll_error}）` : "测试时间窗已到期"}
                    ，{checklist.activeBenchWindows.map((w) => w.device_id).join("、")}
                    可能已恢复物理动作，请勿按已锁定处理。
                  </span>
                ) : (
                  <span>
                    <b>整体测试中（物理动作已锁定）</b>：
                    {checklist.activeBenchWindows.map((w) => w.device_id).join("、")}
                    的所有轮次均按模拟处理，不触发物理动作、不写长期记忆。
                  </span>
                )}
                <span className="voice-actions">
                  {checklist.activeBenchWindows.map((w) => (
                    <button
                      key={w.device_id}
                      type="button"
                      className="btn btn-primary"
                      id={`voice-ai-bench-stop-${w.device_id}`}
                      disabled={Boolean(stoppingId)}
                      onClick={() => void stopBenchWindow(w.device_id)}
                    >
                      <OctagonX size={13} /> 立即结束测试
                    </button>
                  ))}
                </span>
              </div>
            </div>
          )}

          {/* 1. 必要状态清单（联调开关、小智在线、问题回归集条数与最近通过数） */}
          <div
            className="ai-bench-checklist-grid is-three-up"
            id="voice-ai-bench-checklist"
            role="list"
            aria-label="AI 联调前状态清单"
          >
            {checklist.items.map((item) => {
              const isRegression = item.key === "regression";
              const visualOk = item.ok;
              const compact = visualOk && !item.active && !item.warn;
              const pillClass = item.active || item.warn
                ? "ob-pill--warn"
                : visualOk
                  ? "ob-pill--ok"
                  : "ob-pill--off";
              return (
                <div
                  key={item.key}
                  role="listitem"
                  className={`voice-debug-card ai-bench-check-card${compact ? " is-compact" : " is-actionable"}`}
                  id={`voice-ai-bench-item-${item.key}`}
                  data-ready={item.ok ? "true" : "false"}
                  title={item.fixHint}
                >
                  <div className="ai-bench-check-head">
                    <span className="ai-bench-check-title">
                      <b>{item.label}</b>
                    </span>
                    <span className="ai-bench-check-meta">
                      <span
                        className={`ob-pill ${pillClass}`}
                        aria-label={item.warn ? "需处理" : visualOk ? "已就绪" : "待处理"}
                      >
                        {visualOk ? <Check size={12} /> : <X size={12} />}
                        <span>{item.statusText}</span>
                      </span>
                      {item.key === "debug_inject" ? (
                        <>
                          {debugInject.enabled && (
                            <span className="voice-muted mono" id="voice-debug-inject-quota">
                              {debugInject.quotaText}
                            </span>
                          )}
                          <input
                            type="checkbox"
                            id="voice-debug-inject-switch"
                            className="ai-bench-toggle"
                            checked={debugInject.enabled}
                            disabled={Boolean(busy)}
                            aria-label="允许本机 AI 联调开关"
                            onChange={(e) => void toggleDebugInject(e.target.checked)}
                          />
                        </>
                      ) : !visualOk && item.goto ? (
                        <button
                          type="button"
                          className="btn btn-ghost voice-inline-btn"
                          onClick={() => handleGotoItem(item.goto)}
                        >
                          {isRegression ? "去标记" : "去连接"}
                        </button>
                      ) : null}
                    </span>
                  </div>
                  <div className="voice-muted ai-bench-check-hint">{item.fixHint}</div>
                  {item.key === "debug_inject" && debugInject.enabled && (
                    <>
                      <div className="voice-muted ai-bench-check-meta-line" id="voice-debug-inject-meta">
                        令牌：<code className="mono">{`<运行目录>/${debugInject.tokenFileRel}`}</code>
                        {debugInject.active && debugInject.port
                          ? ` · 入口 127.0.0.1:${debugInject.port}${debugInject.voiceRunning ? "" : " · 模型测试可用，真小智测试要先启动语音"}`
                          : " · 入口未就绪"}
                        {debugInject.expiresAt ? ` · 到期 ${formatTime(debugInject.expiresAt)}` : ""}
                      </div>
                      {renderCameraViewGrantRow()}
                    </>
                  )}
                </div>
              );
            })}
          </div>

          {/* 2. 主区核心操作：手动问题输入框 + 分析我标记的真实对话（推荐） + 检查最近语音（只读） + 回放回归集 */}
          <div className="ai-bench-prompt-box" id="voice-ai-bench-prompt-actions">
            <div className="ai-bench-issue-row">
              <input
                type="text"
                className="text-input ai-bench-issue-input"
                id="voice-ai-bench-issue-input"
                maxLength={240}
                value={issueNote}
                onChange={(e) => setIssueNote(e.target.value)}
                aria-label="补充遇到的问题说明（可选）"
                placeholder="遇到什么问题？写在这（可选，不标轮次也能直接点“检查最近语音”）"
              />
            </div>
            <div className="ai-bench-prompt-main">
              <div className="ai-bench-prompt-btn-row">
                <button
                  type="button"
                  className="btn btn-primary ai-bench-copy-hero"
                  id="voice-ai-bench-copy-analyze"
                  onClick={() => void copyPrompt("analyze_issues")}
                >
                  {copiedKind === "analyze_issues" ? <Check size={14} /> : <Copy size={14} />}
                  <span>
                    {copiedKind === "analyze_issues"
                      ? "已复制，直接发给 AI 即可"
                      : "分析我标记的真实对话（推荐）"}
                  </span>
                </button>
                <button
                  type="button"
                  className="btn btn-ghost"
                  id="voice-ai-bench-copy-audit"
                  onClick={() => void copyPrompt("audit_recent")}
                >
                  {copiedKind === "audit_recent" ? <Check size={14} /> : <Copy size={14} />}
                  <span>{copiedKind === "audit_recent" ? "已复制只读排查提示词" : "检查最近语音（只读）"}</span>
                </button>
                <button
                  type="button"
                  className="btn btn-ghost"
                  id="voice-ai-bench-copy-replay"
                  onClick={() => void copyPrompt("replay_regression")}
                >
                  {copiedKind === "replay_regression" ? <Check size={14} /> : <Copy size={14} />}
                  <span>{copiedKind === "replay_regression" ? "已复制回放提示词" : "回放回归集"}</span>
                </button>
              </div>
              <div className="voice-muted ai-bench-prompt-desc">
                平时和小智说话发现不对，可在「语音中心 → 记录与诊断 › 对话记录与排障」点“这轮有问题”收入回归集，或在上方写明症状点“检查最近语音（只读）”；提示词发给 AI 即可排查或回放（自动锁死激光动作，不含密钥或本机路径）。
              </div>
            </div>
          </div>

          {/* 3. 默认折叠的“高级”分组：外放全链路提示词、网上真人语音、13 句标准语料录音台、合成横评 */}
          <details
            className="voice-fold ai-bench-optional-fold"
            id="voice-ai-bench-advanced-fold"
            onToggle={(e) => setAdvancedOpen(Boolean(e.currentTarget.open))}
          >
            <summary>
              <span className="ai-bench-optional-fold-title">
                高级：外放全链路联调、网上真人语音、13 句标准语料录音台与合成横评
              </span>
              <span
                className={`ob-pill ai-bench-optional-fold-pill ${
                  checklist.staleRecordingsCount > 0
                    ? "ob-pill--warn"
                    : checklist.totalRecordings > 0
                      ? "ob-pill--ok"
                      : "ob-pill--off"
                }`}
              >
                {checklist.staleRecordingsCount > 0
                  ? `${checklist.staleRecordingsCount} 句需重录`
                  : checklist.totalRecordings > 0
                    ? `已缓存 ${checklist.totalRecordings} 条 · ${checklist.wakeWordReady ? "唤醒词已就绪" : "唤醒词未录"}`
                    : checklist.wakeWordReady
                      ? "唤醒词已就绪"
                      : "按需展开"}
              </span>
            </summary>
            <div className="ai-bench-optional-fold-body">
              <div className="voice-debug-card ai-bench-advanced-row" id="voice-ai-bench-e2e-advanced">
                <div className="ai-bench-advanced-copy">
                  <div>
                    <b>外放全链路联调 · 网上真人语音 · 合成横评</b>
                    <span className="ob-pill ob-pill--off voice-tag" style={{ marginLeft: 8 }}>
                      {checklist.recordingsSummaryItem.statusText}
                    </span>
                  </div>
                  <div className="voice-muted ai-bench-check-hint">
                    {checklist.recordingsSummaryItem.fixHint}
                    外放全链路提示词同时覆盖网上真人语音补充、文字直通、离线识别与合成横评（<code className="mono">tts-bench.mjs</code>）。
                  </div>
                </div>
                <button
                  type="button"
                  className="btn btn-ghost"
                  id="voice-ai-bench-copy-e2e"
                  onClick={() => void copyPrompt("e2e")}
                >
                  {copiedKind === "e2e" ? <Check size={14} /> : <Copy size={14} />}
                  <span>{copiedKind === "e2e" ? "已复制外放提示词" : "一键复制 AI 全自动调试提示词"}</span>
                </button>
              </div>
              <div id="voice-bench-recordings-fold">
                <BenchRecordingsSection builtin={builtin} active={Boolean(active && advancedOpen)} />
              </div>
            </div>
          </details>
        </div>
      )}

      {showOfficialDebugSwitch && checklist && (() => {
        const item = checklist.items.find((entry) => entry.key === "debug_inject");
        if (!item) return null;
        return (
          <div className="voice-stack" id="voice-ai-bench-official-debug">
            <div
              className={`voice-debug-card ai-bench-check-card${item.ok ? " is-compact" : " is-actionable"}`}
              id="voice-ai-bench-item-debug_inject"
              data-ready={item.ok ? "true" : "false"}
              title={item.fixHint}
            >
              <div className="ai-bench-check-head">
                <span className="ai-bench-check-title">
                  <b>{item.label}</b>
                </span>
                <span className="ai-bench-check-meta">
                  <span
                    className={`ob-pill ${item.ok ? "ob-pill--ok" : "ob-pill--off"}`}
                    aria-label={item.ok ? "已就绪" : "待处理"}
                  >
                    {item.ok ? <Check size={12} /> : <X size={12} />}
                    <span>{item.statusText}</span>
                  </span>
                  {debugInject.enabled && (
                    <span className="voice-muted mono" id="voice-debug-inject-quota">
                      {debugInject.quotaText}
                    </span>
                  )}
                  <input
                    type="checkbox"
                    id="voice-debug-inject-switch"
                    className="ai-bench-toggle"
                    checked={debugInject.enabled}
                    disabled={Boolean(busy)}
                    aria-label="允许本机 AI 联调开关"
                    onChange={(e) => void toggleDebugInject(e.target.checked)}
                  />
                </span>
              </div>
              <div className="voice-muted ai-bench-check-hint">{item.fixHint}</div>
              {debugInject.enabled && (
                <>
                  <div className="voice-muted ai-bench-check-meta-line" id="voice-debug-inject-meta">
                    令牌：<code className="mono">{`<运行目录>/${debugInject.tokenFileRel}`}</code>
                    {debugInject.active && debugInject.port
                      ? ` · 入口 127.0.0.1:${debugInject.port}${debugInject.voiceRunning ? "" : " · 模型测试可用，真小智测试要先启动语音"}`
                      : " · 入口未就绪"}
                    {debugInject.expiresAt ? ` · 到期 ${formatTime(debugInject.expiresAt)}` : ""}
                  </div>
                  {renderCameraViewGrantRow()}
                </>
              )}
            </div>
          </div>
        );
      })()}

      {/* 5. LD（2026-11-28 用户决定）：激光雕刻机测试子块，所有语音链路下始终显示 */}
      <div className={showVoice || showOfficialDebugSwitch || voiceStatusLoading || voiceStatusError ? "ai-bench-laser-divider" : undefined}>
        <LaserBenchSection
          embedded
          connectionStatus={connectionStatus}
          initialDryRun={dryRunStatus}
          onDryRunChange={onDryRunChange}
          onOpenConnection={onOpenConnection}
        />
      </div>
    </div>
  );

  if (embedded) return content;
  return (
    <VoiceGroup
      id="ai-bench-hub"
      title="AI 联调与测试"
      summary={summary}
      tone={tone}
      persistFold={false}
      defaultOpen={benchOrDryRunActive}
    >
      {content}
    </VoiceGroup>
  );
}

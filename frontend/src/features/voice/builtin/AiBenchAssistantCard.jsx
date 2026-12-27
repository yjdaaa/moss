import React, { useEffect, useRef, useState } from "react";
import { Check, Copy, OctagonX } from "lucide-react";
import {
  Button,
  CardBlock,
  Disclosure,
  Field,
  Group,
  Pill,
  Row,
  Spinner,
  Switch,
  Warn,
} from "../../../ui/index.js";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { gotoVoiceGroup } from "../../../ui/VoiceLayout.jsx";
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
 * VD6 / LD / n151「AI 联调与测试」（挂在「设置 → 高级 › AI 测试与验收」）：
 * - 内置语音（builtin）主区平铺状态清单（联调开关、小智在线、问题回归集）、语音排查提示词复制与折叠录音台；
 * - 激光雕刻机空跑与复制测试说明在所有模式下均平铺展示；
 * - `embedded`：外层已经是二级页时直接输出平铺分组，不再套外层折叠框与重复标题。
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
  const { summary, benchOrDryRunActive } = aiBenchSummaryView({ mode, status, connectionStatus, dryRunStatus });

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

  const renderDebugInjectMeta = () => {
    if (!debugInject?.enabled) return null;
    const grant = debugInject.cameraViewGrant;
    return (
      <CardBlock className="m-advanced-stack">
        <div className="m-advanced-meta-line" id="voice-debug-inject-meta">
          <span>
            令牌：<code className="m-advanced-mono">{`<运行目录>/${debugInject.tokenFileRel}`}</code>
            {debugInject.active && debugInject.port
              ? ` · 入口 127.0.0.1:${debugInject.port}${debugInject.voiceRunning ? "" : " · 模型测试可用，真小智测试要先启动语音"}`
              : " · 入口未就绪"}
            {debugInject.expiresAt ? ` · 到期 ${formatTime(debugInject.expiresAt)}` : ""}
          </span>
        </div>
        <div className="m-advanced-meta-line" id="voice-debug-camera-view-grant-row">
          <Button
            size="sm"
            variant="sec"
            id="voice-debug-camera-view-grant-btn"
            disabled={Boolean(busy)}
            onClick={() => void grantCameraViewOnce()}
          >
            允许 AI 看下一张照片
          </Button>
          <span id="voice-debug-camera-view-grant-status">
            {grant?.granted
              ? `已允许看下一张 · 到期 ${formatTime(grant.expiresAt)}（单次有效，用完或关开关即作废）`
              : "默认不回传照片也不送识图；点击后 5 分钟内单次有效，关开关即作废"}
          </span>
        </div>
      </CardBlock>
    );
  };

  const content = (
    <div className="m-advanced-stack" id="voice-ai-bench-card">
      {voiceStatusLoading ? (
        <Group label="小智语音联调">
          <CardBlock id="voice-ai-bench-voice-loading">
            <Spinner inline label="正在读取内置语音联调状态…" />
          </CardBlock>
        </Group>
      ) : null}

      {voiceStatusError ? (
        <Warn
          tone="error"
          id="voice-ai-bench-voice-error"
          action={typeof builtin?.refresh === "function" ? (
            <Button
              size="sm"
              variant="sec"
              id="voice-ai-bench-retry"
              disabled={Boolean(busy)}
              onClick={() => void builtin.refresh()}
            >
              重试
            </Button>
          ) : null}
        >
          读取内置语音联调状态失败：{voiceStatusError}
        </Warn>
      ) : null}

      {showVoice ? (
        <div className="m-advanced-stack" id="voice-ai-bench-voice-section">
          {hasBenchWindow ? (
            <Warn
              tone="warn"
              id="voice-ai-bench-active-banner"
              action={(
                <div className="m-advanced-actions">
                  {checklist.activeBenchWindows.map((w) => (
                    <Button
                      key={w.device_id}
                      size="sm"
                      variant="pri"
                      id={`voice-ai-bench-stop-${w.device_id}`}
                      icon={<OctagonX aria-hidden="true" />}
                      disabled={Boolean(stoppingId)}
                      onClick={() => void stopBenchWindow(w.device_id)}
                    >
                      立即结束测试
                    </Button>
                  ))}
                </div>
              )}
            >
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
            </Warn>
          ) : null}

          {/* 1. 必要状态清单（联调开关、小智在线、问题回归集条数与最近通过数） */}
          <Group label="小智语音联调" id="voice-ai-bench-checklist" role="list" aria-label="AI 联调前状态清单">
            {checklist.items.map((item) => {
              const isRegression = item.key === "regression";
              const visualOk = item.ok;
              const pillTone = item.active || item.warn ? "warn" : visualOk ? "ok" : "neutral";
              const isDebug = item.key === "debug_inject";
              const rowNode = (
                <Row
                  role={isDebug ? undefined : "listitem"}
                  id={isDebug ? undefined : `voice-ai-bench-item-${item.key}`}
                  data-ready={isDebug ? undefined : (item.ok ? "true" : "false")}
                  title={item.label}
                  subtitle={item.fixHint}
                  trailing={(
                    <div className="m-advanced-actions">
                      <Pill tone={pillTone} aria-label={item.warn ? "需处理" : visualOk ? "已就绪" : "待处理"}>
                        {item.statusText}
                      </Pill>
                      {isDebug ? (
                        <>
                          {debugInject.enabled ? (
                            <span className="m-advanced-note m-advanced-mono" id="voice-debug-inject-quota">
                              {debugInject.quotaText}
                            </span>
                          ) : null}
                          <Switch
                            id="voice-debug-inject-switch"
                            checked={debugInject.enabled}
                            disabled={Boolean(busy)}
                            label="允许本机 AI 联调开关"
                            onChange={(next) => void toggleDebugInject(next)}
                          />
                        </>
                      ) : !visualOk && item.goto ? (
                        <Button
                          size="sm"
                          variant="sec"
                          onClick={() => handleGotoItem(item.goto)}
                        >
                          {isRegression ? "去标记" : "去连接"}
                        </Button>
                      ) : null}
                    </div>
                  )}
                />
              );
              if (!isDebug) return <React.Fragment key={item.key}>{rowNode}</React.Fragment>;
              return (
                <div
                  key={item.key}
                  role="listitem"
                  id="voice-ai-bench-item-debug_inject"
                  data-ready={item.ok ? "true" : "false"}
                  className="m-advanced-item-wrap"
                >
                  {rowNode}
                  {renderDebugInjectMeta()}
                </div>
              );
            })}
          </Group>

          {/* 2. 主区核心操作：手动问题输入框 + 分析我标记的真实对话（推荐） + 检查最近语音（只读） + 回放回归集 */}
          <Group
            label="复制语音排查说明"
            id="voice-ai-bench-prompt-actions"
            note="平时和小智说话发现不对，可在「设备 → 小智」的对话记录里点“这轮有问题”收入回归集，或在上方写明症状点“检查最近语音（只读）”；提示词发给 AI 即可排查或回放（自动锁死激光动作，不含密钥或本机路径）。"
          >
            <CardBlock className="m-advanced-stack">
              <Field
                id="voice-ai-bench-issue-input"
                maxLength={240}
                value={issueNote}
                onChange={setIssueNote}
                aria-label="补充遇到的问题说明（可选）"
                placeholder="遇到什么问题？写在这（可选，不标轮次也能直接点“检查最近语音”）"
              />
              <div className="m-advanced-actions">
                <Button
                  variant="pri"
                  id="voice-ai-bench-copy-analyze"
                  icon={copiedKind === "analyze_issues" ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
                  onClick={() => void copyPrompt("analyze_issues")}
                >
                  {copiedKind === "analyze_issues"
                    ? "已复制，直接发给 AI 即可"
                    : "分析我标记的真实对话（推荐）"}
                </Button>
                <Button
                  variant="sec"
                  id="voice-ai-bench-copy-audit"
                  icon={copiedKind === "audit_recent" ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
                  onClick={() => void copyPrompt("audit_recent")}
                >
                  {copiedKind === "audit_recent" ? "已复制只读排查提示词" : "检查最近语音（只读）"}
                </Button>
                <Button
                  variant="sec"
                  id="voice-ai-bench-copy-replay"
                  icon={copiedKind === "replay_regression" ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
                  onClick={() => void copyPrompt("replay_regression")}
                >
                  {copiedKind === "replay_regression" ? "已复制回放提示词" : "回放回归集"}
                </Button>
              </div>
            </CardBlock>
          </Group>

          {/* 3. 默认折叠的“高级”分组：外放全链路提示词、网上真人语音、13 句标准语料录音台、合成横评 */}
          <Group>
            <Disclosure
              id="voice-ai-bench-advanced-fold"
              keepMounted
              title="高级：外放全链路联调、网上真人语音、13 句标准语料录音台与合成横评"
              summary={
                checklist.staleRecordingsCount > 0
                  ? `${checklist.staleRecordingsCount} 句需重录`
                  : checklist.totalRecordings > 0
                    ? `已缓存 ${checklist.totalRecordings} 条 · ${checklist.wakeWordReady ? "唤醒词已就绪" : "唤醒词未录"}`
                    : checklist.wakeWordReady
                      ? "唤醒词已就绪"
                      : "按需展开"
              }
              open={advancedOpen}
              onOpenChange={setAdvancedOpen}
            >
              <div className="m-advanced-stack">
                <Group id="voice-ai-bench-e2e-advanced">
                  <Row
                    title="外放全链路联调 · 网上真人语音 · 合成横评"
                    subtitle={`${checklist.recordingsSummaryItem.statusText} · ${checklist.recordingsSummaryItem.fixHint} 外放全链路提示词同时覆盖网上真人语音补充、文字直通、离线识别与合成横评（tts-bench.mjs）。`}
                    trailing={(
                      <Button
                        size="sm"
                        variant="sec"
                        id="voice-ai-bench-copy-e2e"
                        icon={copiedKind === "e2e" ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
                        onClick={() => void copyPrompt("e2e")}
                      >
                        {copiedKind === "e2e" ? "已复制外放提示词" : "一键复制 AI 全自动调试提示词"}
                      </Button>
                    )}
                  />
                </Group>
                <div id="voice-bench-recordings-fold">
                  <BenchRecordingsSection builtin={builtin} active={Boolean(active && advancedOpen)} />
                </div>
              </div>
            </Disclosure>
          </Group>
        </div>
      ) : null}

      {showOfficialDebugSwitch && checklist ? (() => {
        const item = checklist.items.find((entry) => entry.key === "debug_inject");
        if (!item) return null;
        return (
          <Group label="本机 AI 联调" id="voice-ai-bench-official-debug">
            <div
              id="voice-ai-bench-item-debug_inject"
              data-ready={item.ok ? "true" : "false"}
              className="m-advanced-item-wrap"
            >
              <Row
                title={item.label}
                subtitle={item.fixHint}
                trailing={(
                  <div className="m-advanced-actions">
                    <Pill tone={item.ok ? "ok" : "neutral"} aria-label={item.ok ? "已就绪" : "待处理"}>
                      {item.statusText}
                    </Pill>
                    {debugInject.enabled ? (
                      <span className="m-advanced-note m-advanced-mono" id="voice-debug-inject-quota">
                        {debugInject.quotaText}
                      </span>
                    ) : null}
                    <Switch
                      id="voice-debug-inject-switch"
                      checked={debugInject.enabled}
                      disabled={Boolean(busy)}
                      label="允许本机 AI 联调开关"
                      onChange={(next) => void toggleDebugInject(next)}
                    />
                  </div>
                )}
              />
              {renderDebugInjectMeta()}
            </div>
          </Group>
        );
      })() : null}

      {/* 5. LD（2026-11-28 用户决定）：激光雕刻机空跑与测试说明，所有语音链路下始终显示 */}
      <LaserBenchSection
        embedded
        connectionStatus={connectionStatus}
        initialDryRun={dryRunStatus}
        onDryRunChange={onDryRunChange}
        onOpenConnection={onOpenConnection}
      />
    </div>
  );

  if (embedded) return content;
  return (
    <Group id="voice-group-ai-bench-hub">
      <Disclosure
        id="ai-bench-hub"
        keepMounted
        title="AI 联调与测试"
        summary={summary}
        defaultOpen={benchOrDryRunActive}
      >
        {content}
      </Disclosure>
    </Group>
  );
}

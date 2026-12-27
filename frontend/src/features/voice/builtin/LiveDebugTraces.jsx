import React, { useCallback, useEffect, useRef, useState } from "react";
import { Download } from "lucide-react";
import { showAlert, showChoice, showConfirm } from "../../../ui/appDialog.js";
import { PROCESS_TRACE_CHANGED_EVENT, dispatchProcessTraceChanged } from "../../../shared/lib/processTrace.js";
import { exportFile, tauriInvoke } from "../../../shared/lib/saveFile.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { VoiceGroup, useVoiceSurfaceVisible } from "../../../components/VoiceLayout.jsx";
import { useUndoableDelete } from "../useUndoableDelete.js";
import {
  CHAT_LOG_RETENTION_OPTIONS,
  appendChatLogPage,
  buildChatLogJson,
  buildChatLogMarkdown,
  chatLogExportFilename,
  chatLogStatsDetail,
  chatLogStatsText,
  clearAllMessage,
  clearProcessTraceMessage,
  filterDeletedChatLogPage,
  normalizeRetentionDays,
  planChatLogHeadRefresh,
  rememberDeletedChatLogId,
  retentionAfterExportMessage,
  retentionCanExportFirst,
  retentionConfirmText,
  retentionDeleteMessage,
  retentionLabel,
  retentionWouldDelete,
  statsRefreshDelay,
  traceListSignature,
} from "../../../voiceState/chatLogHistory.js";
import {
  TRACE_ISSUE_TYPES,
  isAsrHotwordsSupported,
  isVoiceTurnUnspoken,
  localSettingsForm,
  inferIssueTypeFromNote,
  traceIssueDisplayLabel,
  traceIssueTypeLabel,
  voiceErrorText,
  voiceInputSourceView,
  voiceOutcomeLabel,
  voicePromptCacheHitText,
  VOICE_TURN_LATENCY_HINT,
  voiceTurnLatencyText,
  VOICE_TIMING_STAGES,
  voiceTimingReport,
} from "../../../shared/voice/voiceState.js";
import { formatTime } from "./shared.js";

/**
 * 默认开启并落盘保存的语音对话记录与排障面板（2026-12-04 n213：文字默认永久保存在本机 SQLite，不按条数删，
 * 只按“保留时长”到期；搜索与翻页由后端完成，状态里只带最近一小段给实时视图），联动完整过程记录区分 4 种音源并支持试听与顺手打标测评真值。
 */
/**
 * 切换问题类型（n152 / n153）：先撤回上一个类型自动填的期望，再按新类型补默认值——
 * 没出声要求应答、不该回要求不应答、反应太慢填时延上限 3000 ms；用户手填过的值不覆盖。
 * `auto` 表示类型是按原话自动归类的（用户手点类型后不再随原话变化）。
 */
function applyIssueType(prev, type, auto) {
  const next = { ...prev, issueType: type, typeAuto: auto };
  if (prev.autoShouldReply) next.shouldReply = "";
  if (prev.autoLatency) next.maxLatencyMs = "";
  next.autoShouldReply = false;
  next.autoLatency = false;
  if ((type === "no_reply" || type === "false_trigger") && !next.shouldReply) {
    next.shouldReply = type === "no_reply" ? "true" : "false";
    next.autoShouldReply = true;
  }
  if (type === "too_slow" && !next.maxLatencyMs) {
    next.maxLatencyMs = "3000";
    next.autoLatency = true;
  }
  return next;
}

const TRACES_INITIAL_LIMIT = 30;
const TRACES_PAGE_STEP = 50;
const SEARCH_DEBOUNCE_MS = 250;

export function useChatLog({ builtin }) {
  const status = builtin?.status;
  // 保存期间先显示目标状态，避免受控复选框在后端返回前弹回；保存结束（成功或失败）后回到后端真实值。
  const [pendingEnabled, setPendingEnabled] = useState(null);
  const [pendingTraceEnabled, setPendingTraceEnabled] = useState(null);
  const enabled = pendingEnabled ?? Boolean(status?.debug_enabled ?? status?.local?.settings?.chat_log_enabled ?? true);
  const processTraceEnabled = pendingTraceEnabled ?? Boolean(status?.process_trace_enabled);
  // 状态里只带最近一小段（实时视图）；历史翻页与搜索走后端 chat_log_list
  const statusTraces = Array.isArray(status?.debug_traces) ? status.debug_traces : [];
  const devices = Array.isArray(status?.devices) ? status.devices : [];
  const hotwordsSupported = isAsrHotwordsSupported(localSettingsForm(status?.local?.settings), status);
  const timingItems = voiceTimingReport(status?.timings);
  const [query, setQuery] = useState("");
  const [appliedQuery, setAppliedQuery] = useState("");
  // 首屏先用状态里的最近切片，不闪空；随后由后端第一页接管
  const [items, setItems] = useState(statusTraces);
  const [hasMore, setHasMore] = useState(false);
  const [cursor, setCursor] = useState(null);
  const [listState, setListState] = useState({ loading: true, error: "" });
  const [stats, setStats] = useState(null);
  const [pendingRetention, setPendingRetention] = useState(null);
  const [exporting, setExporting] = useState(false);
  const [selectedWord, setSelectedWord] = useState("");
  const [rightWord, setRightWord] = useState("");
  const [activeTrace, setActiveTrace] = useState(null);
  const [activeSelectionKey, setActiveSelectionKey] = useState("");
  const [audioUrls, setAudioUrls] = useState({});
  const [localLabels, setLocalLabels] = useState({});
  const [localIssues, setLocalIssues] = useState({});
  const [issueDraftKey, setIssueDraftKey] = useState("");
  // “高级：标记问题”折叠项是否展开；收起时每条记录上不显示标记按钮，也不开标记表单
  const [issueTools, setIssueTools] = useState(false);
  // 问题类型不预选（n152）：此前默认“识别错了”，用户只写备注不改类型时会被错记成识别问题；
  // n153 起不选类型也能只写一句原话，按原话自动归类，都不像就记“其他”并在标签上显示原话摘要
  const [issueForm, setIssueForm] = useState({
    issueType: "",
    typeAuto: false,
    autoShouldReply: false,
    autoLatency: false,
    note: "",
    expectedText: "",
    expectedTool: "",
    shouldReply: "",
    maxLatencyMs: "",
  });
  const [feedback, setFeedback] = useState("");
  const [saving, setSaving] = useState(false);
  const rightWordInputRef = useRef(null);
  const selectionFocusNonceRef = useRef(0);
  const [selectionFocusNonce, setSelectionFocusNonce] = useState(0);
  const audioElsRef = useRef(new Map());
  const pendingAutoPlayKeyRef = useRef("");

  const surfaceVisible = useVoiceSurfaceVisible();

  useEffect(() => {
    if (!surfaceVisible) {
      pendingAutoPlayKeyRef.current = "";
      audioElsRef.current.forEach((el) => {
        try {
          if (el && !el.paused) el.pause();
        } catch {
          // 忽略释放异常
        }
      });
    }
  }, [surfaceVisible]);

  useEffect(() => {
    if (!selectionFocusNonce) return;
    rightWordInputRef.current?.focus?.({ preventScroll: true });
  }, [selectionFocusNonce]);

  useEffect(() => {
    const key = pendingAutoPlayKeyRef.current;
    if (!key || !audioUrls[key]) return;
    if (!surfaceVisible) {
      pendingAutoPlayKeyRef.current = "";
      return;
    }
    const el = audioElsRef.current.get(key);
    if (!el) return;
    pendingAutoPlayKeyRef.current = "";
    try {
      const p = el.play?.();
      if (p && typeof p.catch === "function") p.catch(() => {});
    } catch {
      // 浏览器自动播放受限时保留手动控件
    }
  }, [audioUrls, surfaceVisible]);

  const deviceLabel = (deviceId) => {
    if (!deviceId) return "";
    const found = devices.find((d) => d.device_id === deviceId);
    const name = String(found?.name || "").trim();
    return name ? `${name} (${deviceId})` : deviceId;
  };

  const traceKey = (trace, idx = 0) =>
    trace?.id ? `log-${trace.id}` : `${trace?.session_id || "s"}-${trace?.turn || idx}`;

  const devicesRef = useRef(devices);
  devicesRef.current = devices;
  // 列表代号：搜索、重读第一页、清空、翻页、头部整体替换都会让它前进，在途响应据此丢弃过期结果
  const listSeq = useRef(0);
  const deletedIdsRef = useRef(new Set());
  const [headRetry, setHeadRetry] = useState(0);
  const appliedQueryRef = useRef("");
  const itemsRef = useRef(items);
  itemsRef.current = items;

  // 搜索词同时按设备名匹配：把名字对得上的设备号一并交给后端
  const deviceIdsFor = (q) => {
    const needle = q.trim().toLowerCase();
    if (!needle) return [];
    return devicesRef.current
      .filter((d) => `${d.name || ""} ${d.device_id || ""}`.toLowerCase().includes(needle))
      .map((d) => d.device_id)
      .filter(Boolean);
  };

  // 统计要扫全表并遍历过程记录目录，不是每来一轮对话都值得做：实时来新对话时最多每 30 秒读一次（`loadStatsThrottled`），
  // 用户自己点了开关、删除、清空、改保留时长这类操作后立即读（`loadStats`）
  const lastStatsAtRef = useRef(0);
  const statsTimerRef = useRef(null);
  const loadStats = useCallback(async () => {
    lastStatsAtRef.current = Date.now();
    if (statsTimerRef.current) {
      clearTimeout(statsTimerRef.current);
      statsTimerRef.current = null;
    }
    try {
      setStats(await voiceApi.chatLogStats());
    } catch {
      // 统计读不到不影响列表
    }
  }, []);
  const loadStatsThrottled = useCallback(() => {
    const wait = statsRefreshDelay(lastStatsAtRef.current, Date.now());
    if (wait <= 0) {
      void loadStats();
      return;
    }
    if (statsTimerRef.current) return; // 已排好一次，到点会读最新的
    statsTimerRef.current = setTimeout(() => {
      statsTimerRef.current = null;
      void loadStats();
    }, wait);
  }, [loadStats]);
  useEffect(
    () => () => {
      if (statsTimerRef.current) clearTimeout(statsTimerRef.current);
    },
    [],
  );

  const loadFirstPage = useCallback(async (q) => {
    const seq = ++listSeq.current;
    setListState({ loading: true, error: "" });
    try {
      const rawPage = await voiceApi.chatLogList({
        query: q,
        device_ids: deviceIdsFor(q),
        limit: TRACES_INITIAL_LIMIT,
      });
      if (seq !== listSeq.current) return;
      const page = filterDeletedChatLogPage(rawPage, deletedIdsRef.current);
      setItems(Array.isArray(page?.items) ? page.items : []);
      setHasMore(Boolean(page?.has_more));
      setCursor(page?.next_cursor ?? null);
      setListState({ loading: false, error: "" });
    } catch (error) {
      if (seq !== listSeq.current) return;
      setListState({ loading: false, error: voiceErrorText(error) });
    }
  }, []);

  const loadMorePage = async () => {
    if (!hasMore || !cursor || listState.loading) return;
    const seq = ++listSeq.current;
    setListState({ loading: true, error: "" });
    try {
      const rawPage = await voiceApi.chatLogList({
        query: appliedQuery,
        device_ids: deviceIdsFor(appliedQuery),
        before: cursor,
        limit: TRACES_PAGE_STEP,
      });
      if (seq !== listSeq.current) return;
      const page = filterDeletedChatLogPage(rawPage, deletedIdsRef.current);
      setItems((prev) => appendChatLogPage(prev, page?.items, deletedIdsRef.current));
      setHasMore(Boolean(page?.has_more));
      setCursor(page?.next_cursor ?? null);
      setListState({ loading: false, error: "" });
    } catch (error) {
      if (seq !== listSeq.current) return;
      setListState({ loading: false, error: voiceErrorText(error) });
    }
  };

  // 有新对话或某轮标注变化时只重读头部并并入已翻出的列表；搜索结果是一次快照，不随实时对话跳动
  const refreshHead = useCallback(async () => {
    const seq = listSeq.current;
    try {
      const rawPage = await voiceApi.chatLogList({ limit: TRACES_INITIAL_LIMIT });
      // 响应回来时列表已被别的操作接管（搜索、清空、清理、翻页、重读第一页），或正在看搜索结果：丢弃，
      // 免得把没过滤的行混进搜索结果，或把刚清掉 / 删掉的行又加回来；被并发翻页等顶掉时重置已见签名让它再跑一次
      if (seq !== listSeq.current || appliedQueryRef.current) {
        if (!appliedQueryRef.current) {
          seenSignatureRef.current = null;
          setHeadRetry((n) => n + 1);
        }
        return;
      }
      const page = filterDeletedChatLogPage(rawPage, deletedIdsRef.current);
      const plan = planChatLogHeadRefresh(itemsRef.current, page);
      if (plan.replace) {
        // 头部与已翻出的列表接不上（或头部就是全部）：整个换成新的第一页并重置游标；在途的翻页接的是旧游标，一并作废
        listSeq.current += 1;
        setItems(plan.items);
        setHasMore(plan.hasMore);
        setCursor(plan.cursor);
        setListState({ loading: false, error: "" });
      } else {
        setItems(plan.items);
      }
    } catch {
      // 读不到就保持现状
    }
  }, []);

  useEffect(() => {
    const timer = setTimeout(() => setAppliedQuery(query.trim()), SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [query]);

  useEffect(() => {
    appliedQueryRef.current = appliedQuery;
    void loadFirstPage(appliedQuery);
  }, [appliedQuery, loadFirstPage]);

  const liveSignature = traceListSignature(statusTraces);
  const seenSignatureRef = useRef(liveSignature);
  useEffect(() => {
    if (!surfaceVisible || liveSignature === seenSignatureRef.current) return;
    seenSignatureRef.current = liveSignature;
    if (!appliedQuery) void refreshHead();
    loadStatsThrottled();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveSignature, surfaceVisible, headRetry]);

  const builtinRef = useRef(builtin);
  builtinRef.current = builtin;

  const clearLoadedAudio = useCallback(() => {
    pendingAutoPlayKeyRef.current = "";
    audioElsRef.current.forEach((el) => {
      try {
        if (el && !el.paused) el.pause();
      } catch {
        // 忽略释放异常
      }
    });
    setAudioUrls({});
  }, []);

  useEffect(() => {
    void loadStats();
  }, [loadStats]);

  // 偏好设置里切换过程记录开关、改目录或清空后，立即刷新统计、列表与录音可用状态
  useEffect(() => {
    const onProcessTraceChanged = (event) => {
      if (event?.detail?.source === "live-debug-traces") return;
      clearLoadedAudio();
      void builtinRef.current?.refresh?.();
      void loadStats();
      void loadFirstPage(appliedQueryRef.current);
    };
    window.addEventListener(PROCESS_TRACE_CHANGED_EVENT, onProcessTraceChanged);
    return () => window.removeEventListener(PROCESS_TRACE_CHANGED_EVENT, onProcessTraceChanged);
  }, [clearLoadedAudio, loadFirstPage, loadStats]);

  const undoable = useUndoableDelete({
    idOf: (trace) => trace.id,
    onError: (error) => {
      void showAlert(voiceErrorText(error), { title: "删除对话记录失败", tone: "error" });
    },
  });
  const shownTraces = items.filter((trace) => !undoable.isPending(trace.id));
  const retentionDays = normalizeRetentionDays(pendingRetention ?? status?.chat_log_retention_days ?? stats?.retention_days);
  const lowDisk = Boolean(status?.process_trace_low_disk || stats?.trace?.low_disk);
  const timingByTurnKey = new Map(
    timingItems.map((item) => [`${item.session_id || ""}:${item.turn}`, item]),
  );

  const copyTimings = async () => {
    try {
      await navigator.clipboard.writeText(JSON.stringify(timingItems, null, 2));
      await showAlert("耗时数据已复制", { title: "已复制", tone: "success" });
    } catch {
      await showAlert("无法访问剪贴板，请检查浏览器权限", { title: "复制失败", tone: "error" });
    }
  };

  const totalCount = stats?.count ?? items.length;
  const summaryParts = [
    enabled ? `记录已开 (${totalCount} 条)` : `已暂停记录 (${totalCount} 条历史)`,
    processTraceEnabled ? "完整过程记录与录音已开" : "",
    timingItems.length ? `耗时 ${timingItems.length} 轮` : "",
  ].filter(Boolean);

  const toggleDebug = async (checked) => {
    setSaving(true);
    setPendingEnabled(checked);
    setFeedback("");
    try {
      const next = await voiceApi.localSave({ chat_log_enabled: checked, debug_trace_enabled: checked });
      if (next && builtin?.setStatus) builtin.setStatus(next);
      if (!checked) {
        setSelectedWord("");
        setRightWord("");
        setActiveTrace(null);
        setActiveSelectionKey("");
      }
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "切换对话记录开关失败", tone: "error" });
    } finally {
      setPendingEnabled(null);
      setSaving(false);
    }
  };

  const toggleProcessTrace = async (checked) => {
    setSaving(true);
    setPendingTraceEnabled(checked);
    setFeedback("");
    try {
      await voiceApi.asrCorpusManage({ action: "set_process_trace", enabled: checked });
      await builtin?.refresh?.();
      void loadStats();
      setFeedback(
        checked
          ? "已开启完整过程记录与原始录音（按音源打标存入 logs/process-trace/，供离线识别测评与排障复用）"
          : "已关闭完整过程记录（已有历史录音与真值标注仍保留在本机）",
      );
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "切换完整过程记录失败", tone: "error" });
    } finally {
      setPendingTraceEnabled(null);
      setSaving(false);
    }
  };

  const clearDebug = async () => {
    const count = stats?.count ?? items.length;
    const ok = await showConfirm(clearAllMessage(count), {
      title: "清空对话记录",
      confirmText: `清空 ${count} 条记录`,
      tone: "warning",
      danger: true,
      defaultFocus: "cancel",
    });
    if (!ok) return;
    setSaving(true);
    try {
      const next = await voiceApi.localSave({ clear_debug_traces: true });
      if (next && builtin?.setStatus) builtin.setStatus(next);
      setSelectedWord("");
      setRightWord("");
      setActiveTrace(null);
      setActiveSelectionKey("");
      // 作废在途的头部重读 / 翻页，免得它们回来把刚清掉的行又加回来
      listSeq.current += 1;
      setItems([]);
      setHasMore(false);
      setCursor(null);
      setListState({ loading: false, error: "" });
      void loadStats();
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "清空失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const clearProcessTrace = async () => {
    const ok = await showConfirm(clearProcessTraceMessage(stats?.trace), {
      title: "清空过程记录与录音",
      confirmText: "清空过程记录与录音",
      tone: "warning",
      danger: true,
      defaultFocus: "cancel",
    });
    if (!ok) return;
    setSaving(true);
    try {
      await voiceApi.chatLogClearProcessTrace();
      clearLoadedAudio();
      await builtin?.refresh?.();
      await loadStats();
      await loadFirstPage(appliedQuery);
      dispatchProcessTraceChanged({ action: "clear", source: "live-debug-traces" });
      setFeedback("已清空过程记录与录音（对话文字记录保留）");
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "清空过程记录失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  // 导出当前搜索结果（没搜索就是全部）。
  // 桌面端交给后端：后端弹系统“另存为”框、分页读库并边读边写文件，页面传不进路径，记录再多也不会在窗口里拼出整份内容；
  // 浏览器模式没有后端写文件的通道，仍分页取文字内容在页面里拼成文件下载。
  const exportHistory = async (format, { all = false } = {}) => {
    const q = all ? "" : appliedQuery;
    setExporting(true);
    setFeedback("");
    try {
      if (tauriInvoke()) {
        const result = await voiceApi.chatLogExport({ format, query: q, device_ids: deviceIdsFor(q) });
        if (!result?.count) {
          await showAlert("没有可导出的对话记录。", { title: "导出对话记录", tone: "info" });
          return false;
        }
        if (!result.saved) return false; // 在“另存为”框里取消了
        setFeedback(
          `已导出 ${result.count} 条对话记录${q ? "（当前搜索结果）" : ""}${result.file_name ? `，文件名 ${result.file_name}` : ""}`,
        );
        return true;
      }
      const records = [];
      let before = null;
      for (;;) {
        const page = await voiceApi.chatLogList({
          query: q,
          device_ids: deviceIdsFor(q),
          before,
          limit: 200,
          plain: true,
        });
        records.push(...(Array.isArray(page?.items) ? page.items : []));
        if (!page?.has_more || !page?.next_cursor) break;
        before = page.next_cursor;
      }
      if (!records.length) {
        await showAlert("没有可导出的对话记录。", { title: "导出对话记录", tone: "info" });
        return false;
      }
      const now = new Date();
      const markdown = format === "markdown";
      const content = markdown
        ? buildChatLogMarkdown(records, { query: q, exportedAt: now, deviceLabel })
        : buildChatLogJson(records, { query: q, exportedAt: now });
      const blob = new Blob([content], { type: markdown ? "text/markdown;charset=utf-8" : "application/json;charset=utf-8" });
      const saved = await exportFile(blob, chatLogExportFilename(markdown ? "md" : "json", now), "对话记录");
      if (saved?.cancelled) return false;
      setFeedback(`已导出 ${records.length} 条对话记录${q ? "（当前搜索结果）" : ""}`);
      return true;
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "导出对话记录失败", tone: "error" });
      return false;
    } finally {
      setExporting(false);
    }
  };

  // 改短保留时长会删旧记录：先写明条数与大小，可先导出；确认后才保存并立即清理
  const confirmRetentionDelete = async (wouldDelete, days) => {
    if (!retentionCanExportFirst(wouldDelete)) {
      // 只有录音与过程记录要删：导出里没有它们，不给“先导出”，免得误以为已经留底
      return showConfirm(retentionDeleteMessage(wouldDelete, days), {
        title: "缩短保留时长",
        confirmText: retentionConfirmText(wouldDelete),
        cancelText: "取消",
        tone: "warning",
        danger: true,
        defaultFocus: "cancel",
      });
    }
    const choice = await showChoice(retentionDeleteMessage(wouldDelete, days), {
      title: "缩短保留时长",
      confirmText: retentionConfirmText(wouldDelete),
      cancelText: "先导出",
      tone: "warning",
      danger: true,
      defaultFocus: "cancel",
    });
    if (choice === "confirm") return true;
    if (choice !== "cancel") return false;
    if (!(await exportHistory("json", { all: true }))) return false;
    return showConfirm(retentionAfterExportMessage(wouldDelete, days), {
      title: "缩短保留时长",
      confirmText: retentionConfirmText(wouldDelete),
      tone: "warning",
      danger: true,
      defaultFocus: "cancel",
    });
  };

  const changeRetention = async (nextRaw) => {
    const next = normalizeRetentionDays(nextRaw);
    if (next === normalizeRetentionDays(status?.chat_log_retention_days ?? stats?.retention_days)) return;
    setSaving(true);
    setPendingRetention(next);
    setFeedback("");
    try {
      const preview = await voiceApi.chatLogStats(next);
      const wouldDelete = preview?.would_delete;
      const deleting = retentionWouldDelete(wouldDelete);
      if (deleting && !(await confirmRetentionDelete(wouldDelete, next))) return;
      const saved = await voiceApi.localSave({
        chat_log_retention_days: next,
        chat_log_retention_confirmed: deleting,
      });
      if (saved && builtin?.setStatus) builtin.setStatus(saved);
      await loadStats();
      await loadFirstPage(appliedQuery);
      setFeedback(
        next === 0
          ? "已改为永久保存，不会自动删除记录"
          : `已改为只保留最近 ${retentionLabel(next)}${deleting ? "，旧记录已删除" : ""}`,
      );
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "保存保留时长失败", tone: "error" });
    } finally {
      setPendingRetention(null);
      setSaving(false);
    }
  };

  // 单条删除不弹窗：先隐藏并提示“已删除 · 撤销”，5 秒后才真正调用删除接口；提交后记下编号过滤在途刷新响应
  const deleteTrace = (trace) => {
    return undoable.schedule(trace, async (item) => {
      await voiceApi.chatLogDelete(item.id);
      rememberDeletedChatLogId(deletedIdsRef.current, item.id);
      itemsRef.current = itemsRef.current.filter((row) => row.id !== item.id);
      setItems((prev) => prev.filter((row) => row.id !== item.id));
      void loadStats();
    });
  };

  const openSelectionForTrace = (trace, word, keyOverride = "") => {
    setSelectedWord(word);
    setActiveTrace(trace || null);
    setActiveSelectionKey(keyOverride || (trace ? traceKey(trace) : ""));
    setFeedback("");
    selectionFocusNonceRef.current += 1;
    setSelectionFocusNonce(selectionFocusNonceRef.current);
  };

  const cancelSelection = () => {
    setSelectedWord("");
    setRightWord("");
    setActiveTrace(null);
    setActiveSelectionKey("");
  };

  const captureSelection = (trace, keyOverride = "") => {
    const raw = String(globalThis.getSelection?.()?.toString?.() || "").trim();
    if (raw && [...raw].length <= 24 && !raw.includes("\n")) {
      openSelectionForTrace(trace, raw, keyOverride);
    }
  };

  const saveTraceGroundTruth = async (trace, referenceText, verifiedCorrect = false, silent = false) => {
    if (!trace || !trace.date || !referenceText) return;
    const srcView = voiceInputSourceView(trace);
    const key = traceKey(trace);
    try {
      await voiceApi.asrCorpusManage({
        action: "trace_label",
        date: trace.date,
        device_id: trace.device_id || "",
        session_id: trace.session_id || "",
        turn: trace.turn || 0,
        at_ms: trace.at_ms || 0,
        trace_audio_file: trace.trace_audio_file || "",
        raw_text: trace.raw_asr || "",
        corrected_text: trace.corrected_asr || trace.raw_asr || "",
        reference_text: referenceText,
        input_source: srcView.key,
        verified_correct: verifiedCorrect,
      });
      setLocalLabels((prev) => ({ ...prev, [key]: referenceText }));
      if (!silent) {
        setFeedback(`已将第 ${trace.turn} 轮标记为识别测评真值：「${referenceText}」（音源：${srcView.text}）`);
      }
    } catch (error) {
      if (!silent) {
        await showAlert(voiceErrorText(error), { title: "标记测评真值失败", tone: "error" });
      }
    }
  };

  const toggleTraceAudio = async (trace, keyOverride = "") => {
    if (!trace?.date) return;
    const key = keyOverride || traceKey(trace);
    if (audioUrls[key]) {
      const el = audioElsRef.current.get(key);
      try {
        if (el && !el.paused) el.pause();
      } catch {
        // 忽略释放异常
      }
      setAudioUrls((prev) => {
        const next = { ...prev };
        delete next[key];
        return next;
      });
      return;
    }
    setSaving(true);
    try {
      const res = await voiceApi.asrCorpusManage({
        action: "trace_audio",
        date: trace.date,
        device_id: trace.device_id || "",
        session_id: trace.session_id || "",
        turn: trace.turn || 0,
        at_ms: trace.at_ms || 0,
        trace_audio_file: trace.trace_audio_file || "",
      });
      if (res?.audio_data_url) {
        pendingAutoPlayKeyRef.current = key;
        setAudioUrls((prev) => ({ ...prev, [key]: res.audio_data_url }));
      }
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "读取本轮录音失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const addCorrection = async () => {
    const wrong = selectedWord.trim();
    const right = rightWord.trim();
    if (!wrong || !right) return;
    setSaving(true);
    setFeedback("");
    try {
      const current = Array.isArray(status?.local?.settings?.custom_asr_corrections)
        ? status.local.settings.custom_asr_corrections
        : [];
      const nextRules = [...current.filter((item) => !String(item).startsWith(`${wrong}=`)), `${wrong}=${right}`];
      const next = await voiceApi.localSave({ custom_asr_corrections: nextRules });
      if (next && builtin?.setStatus) builtin.setStatus(next);

      if (activeTrace?.date && activeTrace?.raw_asr) {
        const fullRef =
          activeTrace.raw_asr === wrong
            ? right
            : activeTrace.raw_asr.includes(wrong)
              ? activeTrace.raw_asr.replaceAll(wrong, right)
              : right;
        await saveTraceGroundTruth(activeTrace, fullRef, false, true);
      }
      setFeedback(`已添加同音纠偏：${wrong} → ${right}（若开启了完整过程记录，已同步写入该轮测评真值）`);
      setSelectedWord("");
      setRightWord("");
      setActiveTrace(null);
      setActiveSelectionKey("");
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "添加同音纠偏失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const addHotword = async (wordRaw) => {
    const word = String(wordRaw || selectedWord).trim();
    if (!word) return;
    setSaving(true);
    setFeedback("");
    try {
      const current = Array.isArray(status?.local?.settings?.custom_hotwords)
        ? status.local.settings.custom_hotwords
        : [];
      const nextWords = current.includes(word) ? current : [...current, word];
      const next = await voiceApi.localSave({ custom_hotwords: nextWords });
      if (next && builtin?.setStatus) builtin.setStatus(next);
      setFeedback(`已加入自定义热词：${word}（列表在“模型 › 对话体验”里管理）`);
      setSelectedWord("");
      setRightWord("");
      setActiveTrace(null);
      setActiveSelectionKey("");
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "添加热词失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const openIssueEditor = (trace, key, currentIssue, currentRefText) => {
    setIssueDraftKey(key);
    setIssueForm({
      issueType: currentIssue?.type || "",
      typeAuto: false,
      autoShouldReply: false,
      autoLatency: false,
      note: currentIssue?.note || "",
      expectedText: currentIssue?.expected_text || currentRefText || "",
      expectedTool: currentIssue?.expected_tool || "",
      shouldReply:
        currentIssue?.should_reply === true
          ? "true"
          : currentIssue?.should_reply === false
            ? "false"
            : "",
      maxLatencyMs:
        currentIssue?.max_latency_ms != null ? String(currentIssue.max_latency_ms) : "",
    });
    setFeedback("");
  };

  const saveTraceIssue = async (trace, key) => {
    if (!trace?.date) return;
    const note = issueForm.note.trim();
    // 没选类型时按原话归类；原话也对不上预设就记“其他”，标签显示原话摘要
    const issueType = issueForm.issueType || (note ? inferIssueTypeFromNote(note) || "other" : "");
    if (!issueType) {
      await showAlert("请选一个问题类型，或用一句话写下这轮哪里不对。", { title: "还没说明问题", tone: "warning" });
      return;
    }
    const rawLatency = issueForm.maxLatencyMs.trim();
    let maxLatencyMs = null;
    if (rawLatency) {
      const parsed = Number(rawLatency);
      if (!Number.isInteger(parsed) || parsed < 100 || parsed > 120_000) {
        await showAlert("时延上限须为 100～120000 之间的整数毫秒，或留空。", {
          title: "参数不正确",
          tone: "warning",
        });
        return;
      }
      maxLatencyMs = parsed;
    }
    const srcView = voiceInputSourceView(trace);
    setSaving(true);
    setFeedback("");
    try {
      const res = await voiceApi.asrCorpusManage({
        action: "trace_mark_issue",
        date: trace.date,
        device_id: trace.device_id || "",
        session_id: trace.session_id || "",
        turn: trace.turn || 0,
        at_ms: trace.at_ms || 0,
        trace_audio_file: trace.trace_audio_file || "",
        raw_text: trace.raw_asr || "",
        corrected_text: trace.corrected_asr || trace.raw_asr || "",
        reply: trace.reply || "",
        spoken: trace.spoken || "",
        outcome: trace.outcome || "",
        tools: Array.isArray(trace.tools) ? trace.tools : [],
        input_source: srcView.key,
        issue_type: issueType,
        note,
        expected_text: issueForm.expectedText.trim() || null,
        expected_tool: issueForm.expectedTool.trim() || null,
        should_reply:
          issueForm.shouldReply === "true"
            ? true
            : issueForm.shouldReply === "false"
              ? false
              : null,
        max_latency_ms: maxLatencyMs,
      });
      const savedIssue = res?.label?.issue || {
        type: issueType,
        note,
        expected_text: issueForm.expectedText.trim() || null,
        expected_tool: issueForm.expectedTool.trim() || null,
        should_reply:
          issueForm.shouldReply === "true"
            ? true
            : issueForm.shouldReply === "false"
              ? false
              : null,
        max_latency_ms: maxLatencyMs,
        case_id: res?.case_id || "",
      };
      setLocalIssues((prev) => ({ ...prev, [key]: savedIssue }));
      if (issueForm.expectedText.trim()) {
        setLocalLabels((prev) => ({ ...prev, [key]: issueForm.expectedText.trim() }));
      }
      setIssueDraftKey("");
      await builtin?.refresh?.();
      setFeedback(
        `已标记第 ${trace.turn} 轮问题（${traceIssueDisplayLabel(savedIssue)}）并自动加入回归集${res?.case_id ? `（${res.case_id}）` : ""}`,
      );
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "标记问题失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const unmarkTraceIssue = async (trace, key, currentIssue) => {
    if (!trace?.date) return;
    const choice = await showChoice(
      "取消该轮问题标记后，是否同时从回归集移出这条用例？\n点“保留在回归集”将仅取消本轮标记，回归集继续保留（可独立管理）；按 Esc 或关闭按钮则放弃本次操作。",
      {
        title: "取消问题标记",
        confirmText: "同时移出回归集",
        cancelText: "保留在回归集",
        tone: "warning",
      },
    );
    if (choice === "dismiss") return;
    const removeReg = choice === "confirm";
    setSaving(true);
    setFeedback("");
    try {
      await voiceApi.asrCorpusManage({
        action: "trace_unmark_issue",
        date: trace.date,
        device_id: trace.device_id || "",
        session_id: trace.session_id || "",
        turn: trace.turn || 0,
        at_ms: trace.at_ms || 0,
        trace_audio_file: trace.trace_audio_file || "",
        case_id: currentIssue?.case_id || "",
        remove_regression: Boolean(removeReg),
      });
      setLocalIssues((prev) => ({ ...prev, [key]: null }));
      if (issueDraftKey === key) setIssueDraftKey("");
      await builtin?.refresh?.();
      setFeedback(
        removeReg
          ? `已取消第 ${trace.turn} 轮问题标记并移出回归集`
          : `已取消第 ${trace.turn} 轮问题标记（回归集用例已保留）`,
      );
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "取消问题标记失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  return {
    enabled, processTraceEnabled, hotwordsSupported, timingItems, query, setQuery, appliedQuery,
    items, hasMore, listState, stats, exporting, selectedWord, setSelectedWord, rightWord,
    setRightWord, activeTrace, activeSelectionKey, audioUrls, localLabels, localIssues,
    issueDraftKey, setIssueDraftKey, issueTools, setIssueTools, issueForm, setIssueForm, feedback,
    saving, rightWordInputRef, audioElsRef, deviceLabel, traceKey, loadFirstPage, loadMorePage,
    undoable, shownTraces, retentionDays, lowDisk, timingByTurnKey, copyTimings, summaryParts,
    toggleDebug, toggleProcessTrace, clearDebug, clearProcessTrace, exportHistory,
    changeRetention, deleteTrace, openSelectionForTrace, cancelSelection, captureSelection,
    saveTraceGroundTruth, toggleTraceAudio, addCorrection, addHotword, openIssueEditor,
    saveTraceIssue, unmarkTraceIssue,
  };
}

function LiveDebugTracesInner({ builtin }) {
  const {
    enabled, processTraceEnabled, hotwordsSupported, timingItems, query, setQuery, appliedQuery,
    items, hasMore, listState, stats, exporting, selectedWord, setSelectedWord, rightWord,
    setRightWord, activeTrace, activeSelectionKey, audioUrls, localLabels, localIssues,
    issueDraftKey, setIssueDraftKey, issueTools, setIssueTools, issueForm, setIssueForm, feedback,
    saving, rightWordInputRef, audioElsRef, deviceLabel, traceKey, loadFirstPage, loadMorePage,
    undoable, shownTraces, retentionDays, lowDisk, timingByTurnKey, copyTimings, summaryParts,
    toggleDebug, toggleProcessTrace, clearDebug, clearProcessTrace, exportHistory,
    changeRetention, deleteTrace, openSelectionForTrace, cancelSelection, captureSelection,
    saveTraceGroundTruth, toggleTraceAudio, addCorrection, addHotword, openIssueEditor,
    saveTraceIssue, unmarkTraceIssue,
  } = useChatLog({ builtin });
  return (
    <VoiceGroup
      id="live-debug-traces"
      title="对话记录与排障"
      summary={summaryParts.join(" · ")}
      defaultOpen
    >
      <div className="voice-stack" id="voice-live-debug">
        <div className="voice-actions" style={{ flexWrap: "wrap", gap: "8px 14px" }}>
          <label className="voice-check">
            <input
              type="checkbox"
              checked={enabled}
              disabled={saving}
              onChange={(e) => toggleDebug(e.target.checked)}
              id="voice-debug-trace-switch"
            />
            <span>保存语音对话记录（保存在本机，重启不丢失）</span>
          </label>
          <label className="voice-check">
            <input
              type="checkbox"
              checked={processTraceEnabled}
              disabled={saving}
              onChange={(e) => toggleProcessTrace(e.target.checked)}
              id="voice-process-trace-switch"
            />
            <span>同时保存完整过程记录与原始录音（按音源打标，供离线识别测评复用）</span>
          </label>
          <label className="voice-inline-field">
            <span>保留时长</span>
            <select
              className="text-input"
              id="voice-chat-log-retention"
              value={retentionDays}
              disabled={saving}
              onChange={(e) => void changeRetention(e.target.value)}
              aria-label="对话记录与录音保留时长"
            >
              {CHAT_LOG_RETENTION_OPTIONS.map((option) => (
                <option key={option.days} value={option.days}>
                  {option.label}
                </option>
              ))}
            </select>
          </label>
        </div>
        {stats && (
          <p className="voice-muted" id="voice-chat-log-stats" title={chatLogStatsDetail(stats)}>
            {chatLogStatsText(stats)}
            {stats.count > 0 && <span className="voice-muted">（{chatLogStatsDetail(stats)}）</span>}
          </p>
        )}
        {lowDisk && (
          <p className="voice-warn" id="voice-trace-low-disk" role="status">
            磁盘剩余不足 5 GB，已暂停保存录音（文字记录照常保存，不会自动删除已有记录）
          </p>
        )}
        <div className="voice-actions" style={{ flexWrap: "wrap", gap: "8px 14px" }}>
          <button
            type="button"
            className="btn btn-ghost"
            disabled={exporting || saving || (stats?.count ?? items.length) === 0}
            onClick={() => void exportHistory("json")}
            id="voice-chat-log-export-json"
          >
            <Download size={13} /> 导出 JSON{appliedQuery ? "（当前搜索）" : ""}
          </button>
          <button
            type="button"
            className="btn btn-ghost"
            disabled={exporting || saving || (stats?.count ?? items.length) === 0}
            onClick={() => void exportHistory("markdown")}
            id="voice-chat-log-export-md"
          >
            <Download size={13} /> 导出 Markdown{appliedQuery ? "（当前搜索）" : ""}
          </button>
          {(stats?.count ?? items.length) > 0 && (
            <button
              type="button"
              className="btn btn-ghost"
              disabled={saving}
              onClick={clearDebug}
              id="voice-debug-trace-clear"
            >
              清空对话记录
            </button>
          )}
          {(stats?.trace?.bytes ?? 0) > 0 && (
            <button
              type="button"
              className="btn btn-ghost"
              disabled={saving}
              onClick={clearProcessTrace}
              id="voice-trace-clear"
            >
              清空过程记录与录音
            </button>
          )}
          {timingItems.length > 0 && (
            <button
              type="button"
              className="btn btn-ghost"
              onClick={copyTimings}
              id="voice-timings-copy"
            >
              复制耗时数据（{timingItems.length} 轮）
            </button>
          )}
        </div>
        {(items.length > 0 || appliedQuery || query) && (
          <div className="voice-actions">
            <input
              className="text-input"
              type="search"
              placeholder="搜索原话、回复内容、工具名或设备…"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              id="voice-chat-log-search"
              style={{ maxWidth: 360 }}
            />
            {appliedQuery && !listState.loading && (
              <span className="voice-muted">
                找到 {items.length}
                {hasMore ? "+" : ""} 条
              </span>
            )}
          </div>
        )}
        {items.length > 0 && (
          <details
            className="voice-private-more"
            id="voice-trace-advanced"
            open={issueTools}
            onToggle={(event) => {
              // 收起只是藏起来：正在写的问题草稿（issueDraftKey 与 issueForm）保留，再展开还在
              setIssueTools(Boolean(event.currentTarget.open));
            }}
          >
            <summary>高级：标记问题</summary>
            <p className="voice-muted">
              展开后，有录音的每一轮会多出“这轮有问题”按钮：写下哪里不对，保存后自动加入回归集，供以后复测。平时用不到，收起即可。
            </p>
          </details>
        )}
        {!enabled && (
          <p className="voice-muted">当前已暂停记录新的语音对话；下方仍可查看之前已保存的历史记录。</p>
        )}
        {feedback && <div className="voice-ok">{feedback}</div>}
        {(() => {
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
            <div className="voice-debug-selection-bar" id="voice-debug-selection-bar">
              <span>待纠偏：</span>
              <input
                className="text-input mono"
                type="text"
                maxLength={120}
                aria-label="待纠偏的原词或原句"
                value={selectedWord}
                onChange={(e) => setSelectedWord(e.target.value)}
                onKeyDown={(e) => {
                  if (e.isComposing || e.keyCode === 229) return;
                  if (e.key === "Escape") {
                    e.preventDefault();
                    cancelSelection();
                  }
                }}
              />
              <span>→</span>
              <input
                ref={rightWordInputRef}
                className="text-input"
                type="text"
                maxLength={24}
                placeholder="输入正确词（最多 24 字）"
                value={rightWord}
                onChange={(e) => setRightWord(e.target.value)}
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
                id="voice-debug-right-word"
              />
              <button
                type="button"
                className="btn btn-primary"
                disabled={!canSubmitCorrection}
                onClick={addCorrection}
                id="voice-debug-add-correction"
              >
                加入同音纠偏
              </button>
              {hotwordsSupported && (
                <button
                  type="button"
                  className="btn btn-ghost"
                  disabled={!canSubmitHotword}
                  onClick={() => addHotword(selectedWord)}
                  id="voice-debug-add-hotword"
                >
                  直接加为热词
                </button>
              )}
              <button
                type="button"
                className="btn btn-ghost"
                onClick={cancelSelection}
              >
                取消
              </button>
              <span className="voice-muted voice-debug-note">
                {wrongChars > 24
                  ? `同音纠偏单侧最多 24 字（当前 ${wrongChars} 字），请把左侧删留为听错的词段后再保存。`
                  : `顺手加一条纠偏并同步记为本轮识别测评真值；${hotwordsSupported ? "纠偏表和热词的完整列表" : "同音纠偏表"}在“模型 › 对话体验”里管理。`}
              </span>
            </div>
          );
          if (listState.error && items.length === 0) {
            return (
              <>
                {selectionOpen ? renderSelectionBar() : null}
                <p className="voice-err" id="voice-chat-log-error">
                  读取对话记录失败：{listState.error}{" "}
                  <button type="button" className="btn btn-ghost voice-inline-btn" onClick={() => void loadFirstPage(appliedQuery)}>
                    重试
                  </button>
                </p>
              </>
            );
          }
          if (listState.loading && items.length === 0) {
            return <p className="voice-muted">正在读取对话记录…</p>;
          }
          if (shownTraces.length === 0 && !appliedQuery && undoable.pending.length === 0) {
            return (
              <>
                {selectionOpen ? renderSelectionBar() : null}
                <p className="voice-muted">暂无语音对话记录——唤醒小智说一句话后，你说的话、音源类型、工具调用与 MOSS 的回复会自动保存在这里（鼠标划选听错的词可一键加入纠偏表并记为测评真值）。</p>
              </>
            );
          }
          if (shownTraces.length === 0 && appliedQuery && undoable.pending.length === 0) {
            return (
              <>
                {selectionOpen ? renderSelectionBar() : null}
                <p className="voice-muted">没有找到包含“{appliedQuery}”的对话记录。</p>
              </>
            );
          }
          return (
            <>
              {selectionOpen && !inlineSelectionMatched ? renderSelectionBar() : null}
              {undoable.pending.map(({ id, item }) => (
                <p key={`undo-${id}`} role="status" className="voice-muted" data-undo-for={id}>
                  已删除第 {item.turn} 轮“{String(item.raw_asr || "").slice(0, 16)}” ·{" "}
                  <button type="button" className="btn btn-ghost voice-inline-btn" onClick={() => undoable.undo(id)}>
                    撤销
                  </button>
                </p>
              ))}
              {shownTraces.map((trace, idx) => {
              const key = traceKey(trace, idx);
              const showInlineSelection = Boolean(selectionOpen && key === activeSelectionKey);
              const correctedChanged = trace.corrected_asr && trace.corrected_asr !== trace.raw_asr;
              const spokenDiffers = Boolean(trace.spoken && trace.reply && trace.spoken !== trace.reply);
              const srcView = voiceInputSourceView(trace);
              const unspokenReply = isVoiceTurnUnspoken(trace);
              const refText = localLabels[key] || trace.reference_text || "";
              const issue = Object.hasOwn(localIssues, key) ? localIssues[key] : trace.issue;
              const audioSrc = audioUrls[key];
              const editingIssue = issueDraftKey === key;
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
              return (
                <div className="voice-debug-card" key={key}>
                <div className="voice-debug-head" style={{ flexWrap: "wrap" }}>
                  <b>第 {trace.turn} 轮</b>
                  <span
                    className={`ob-pill ob-pill--${srcView.tone} voice-tag`}
                    data-input-source={srcView.key}
                    title="过程记录与离线识别测评按此音源分类统计"
                  >
                    音源：{srcView.text}
                  </span>
                  {(trace.bench_window || trace.simulated) && (
                    <span
                      className={`ob-pill ${trace.bench_window ? "ob-pill--warn" : "ob-pill--info"} voice-tag`}
                      title={
                        trace.bench_window
                          ? "本轮在整体测试时间窗内执行，已锁定物理动作且不写入长期记忆"
                          : "本轮来自文字直通模拟联调，已禁止物理动作且不写入长期记忆"
                      }
                    >
                      {trace.bench_window ? "模拟（整体测试）" : "模拟"}
                    </span>
                  )}
                  <span className="voice-muted mono">{formatTime(trace.at)}</span>
                  {trace.device_id && <span className="voice-muted">{deviceLabel(trace.device_id)}</span>}
                  <span className={`ob-pill ob-pill--${voiceOutcomeLabel(trace.outcome).tone} voice-tag`}>{voiceOutcomeLabel(trace.outcome).text}</span>
                  {v2vText && (
                    <span
                      className="ob-pill ob-pill--info voice-tag"
                      data-voice-to-voice-ms={v2vMs}
                      title={VOICE_TURN_LATENCY_HINT}
                    >
                      {v2vText}
                    </span>
                  )}
                  {cacheHitText && (
                    <span
                      className="voice-muted"
                      data-prompt-cache-hit
                    >
                      {cacheHitText}
                    </span>
                  )}
                  {refText && (
                    <span className="ob-pill ob-pill--ok voice-tag" title="已写入过程记录真值标注，可直接用于离线识别测评">
                      测评真值：{refText}
                    </span>
                  )}
                  {issue && (
                    <span
                      className="ob-pill ob-pill--warn voice-tag"
                      data-issue-type={issue.type}
                      title={[
                        issue.note ? `期望说明：${issue.note}` : "",
                        issue.expected_tool ? `期望工具：${issue.expected_tool}` : "",
                        issue.case_id ? `回归用例：${issue.case_id}` : "",
                      ]
                        .filter(Boolean)
                        .join(" · ") || "已标记问题并收入回归集"}
                    >
                      问题：{traceIssueDisplayLabel(issue)} · 已入回归集
                    </span>
                  )}
                  {trace.truncated && (
                    <span className="ob-pill ob-pill--warn voice-tag" title="超长文本或过多工具调用已按上限裁剪">
                      已截断{trace.tools_dropped ? `（另有 ${trace.tools_dropped} 个工具调用未保留）` : ""}
                    </span>
                  )}
                  {trace.has_audio && (
                    <>
                      <button
                        type="button"
                        className="btn btn-ghost voice-inline-btn"
                        disabled={saving}
                        onClick={() => void toggleTraceAudio(trace, key)}
                      >
                        {audioSrc ? "收起录音" : "▶ 听录音"}
                      </button>
                      {issueTools && (
                        <>
                          <button
                            type="button"
                            className="btn btn-ghost voice-inline-btn"
                            data-action="mark-issue"
                            disabled={saving}
                            onClick={() =>
                              editingIssue
                                ? setIssueDraftKey("")
                                : openIssueEditor(trace, key, issue, refText)
                            }
                          >
                            {issue ? "编辑问题" : "这轮有问题"}
                          </button>
                          {issue && (
                            <button
                              type="button"
                              className="btn btn-ghost voice-inline-btn"
                              data-action="unmark-issue"
                              disabled={saving}
                              onClick={() => void unmarkTraceIssue(trace, key, issue)}
                            >
                              取消标记
                            </button>
                          )}
                        </>
                      )}
                    </>
                  )}
                  <button
                    type="button"
                    className="btn btn-ghost voice-inline-btn"
                    data-action="delete-trace"
                    title="先隐藏，5 秒内可撤销；录音与过程记录不受影响"
                    disabled={saving}
                    onClick={() => deleteTrace(trace)}
                  >
                    删除
                  </button>
                </div>
                {editingIssue && issueTools && (
                  <div className="voice-issue-editor" data-issue-editor={key}>
                    <div className="voice-issue-types" role="radiogroup" aria-label="问题类型">
                      {TRACE_ISSUE_TYPES.map((t) => (
                        <button
                          key={t.key}
                          type="button"
                          className={`btn btn-ghost voice-inline-btn${issueForm.issueType === t.key ? " is-selected" : ""}`}
                          aria-pressed={issueForm.issueType === t.key}
                          title={t.hint}
                          onClick={() => setIssueForm((prev) => applyIssueType(prev, t.key, false))}
                        >
                          {t.label}
                        </button>
                      ))}
                    </div>
                    <input
                      type="text"
                      className="text-input"
                      maxLength={500}
                      placeholder="用一句话说哪里不对（不选类型也行，会按这句话自动归类，例如：小智不出声）"
                      value={issueForm.note}
                      onChange={(e) => {
                        const value = e.target.value;
                        setIssueForm((prev) => {
                          // 手点过类型就不再自动改；否则随原话实时归类
                          if (prev.issueType && !prev.typeAuto) return { ...prev, note: value };
                          return applyIssueType({ ...prev, note: value }, inferIssueTypeFromNote(value), true);
                        });
                      }}
                      aria-label="期望说明"
                    />
                    <p className="voice-muted" data-issue-type-hint>
                      {issueForm.issueType
                        ? issueForm.typeAuto
                          ? `已按你的描述自动选了「${traceIssueTypeLabel(issueForm.issueType)}」，不对可以点上面别的类型。`
                          : `类型：${traceIssueTypeLabel(issueForm.issueType)}`
                        : issueForm.note.trim()
                          ? "没对上预设类型，将记为「其他」，标签直接显示你写的这句话。"
                          : "选一个问题类型，或直接用一句话写下哪里不对。"}
                    </p>
                    <div className="voice-issue-grid">
                      <input
                        type="text"
                        className="text-input"
                        maxLength={500}
                        placeholder="正确文字（可选，复用真值）"
                        value={issueForm.expectedText}
                        onChange={(e) =>
                          setIssueForm((prev) => ({ ...prev, expectedText: e.target.value }))
                        }
                        aria-label="期望正确文字"
                      />
                      <input
                        type="text"
                        className="text-input"
                        maxLength={100}
                        placeholder="应调用的工具名（可选，如 laser_workflow_tool）"
                        value={issueForm.expectedTool}
                        onChange={(e) =>
                          setIssueForm((prev) => ({ ...prev, expectedTool: e.target.value }))
                        }
                        aria-label="应调用的工具名"
                      />
                      <select
                        className="text-input"
                        value={issueForm.shouldReply}
                        onChange={(e) =>
                          setIssueForm((prev) => ({ ...prev, shouldReply: e.target.value, autoShouldReply: false }))
                        }
                        aria-label="这句是否应该回答"
                      >
                        <option value="">是否应答：不限制</option>
                        <option value="true">应该回答</option>
                        <option value="false">不应回答（忽略）</option>
                      </select>
                      <input
                        type="number"
                        className="text-input"
                        min={100}
                        max={120000}
                        step={100}
                        placeholder="时延上限 ms（可选，如 3000）"
                        value={issueForm.maxLatencyMs}
                        onChange={(e) =>
                          setIssueForm((prev) => ({ ...prev, maxLatencyMs: e.target.value, autoLatency: false }))
                        }
                        aria-label="时延上限毫秒"
                      />
                    </div>
                    <div className="voice-actions">
                      <button
                        type="button"
                        className="btn btn-primary voice-inline-btn"
                        data-action="save-issue"
                        disabled={saving || (!issueForm.issueType && !issueForm.note.trim())}
                        onClick={() => void saveTraceIssue(trace, key)}
                      >
                        保存并加入回归集
                      </button>
                      <button
                        type="button"
                        className="btn btn-ghost voice-inline-btn"
                        disabled={saving}
                        onClick={() => setIssueDraftKey("")}
                      >
                        取消
                      </button>
                    </div>
                  </div>
                )}
                {audioSrc && (
                  <audio
                    controls
                    src={audioSrc}
                    className="ai-bench-audio-player"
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
                <div className="voice-debug-line" onMouseUp={() => captureSelection(trace, key)}>
                  <span className="voice-muted">听到原话（划选错词可纠偏）：</span>
                  <span className="voice-debug-asr">{trace.raw_asr || "—"}</span>
                  {trace.raw_asr && (
                    <>
                      <button
                        type="button"
                        className="btn btn-ghost voice-inline-btn"
                        onClick={() => openSelectionForTrace(trace, trace.raw_asr, key)}
                      >
                        纠偏此句
                      </button>
                      {trace.date && srcView.key !== "text_inject" && (
                        <button
                          type="button"
                          className="btn btn-ghost voice-inline-btn"
                          disabled={saving}
                          onClick={() =>
                            void saveTraceGroundTruth(trace, trace.corrected_asr || trace.raw_asr, true)
                          }
                        >
                          ✓ 识别正确
                        </button>
                      )}
                    </>
                  )}
                </div>
                {showInlineSelection ? renderSelectionBar() : null}
                {correctedChanged && (
                  <div className="voice-debug-line">
                    <span className="voice-ok">纠偏后：</span>
                    <b>{trace.corrected_asr}</b>
                  </div>
                )}
                {Array.isArray(trace.tools) && trace.tools.length > 0 && (
                  <div className="voice-debug-tools">
                    {trace.tools.map((t, ti) => (
                      <details key={ti}>
                        <summary className="mono">
                          工具调用：{t.name}
                          {t.blocked && (
                            <span className="ob-pill ob-pill--warn voice-tag" style={{ marginLeft: 6 }}>
                              模拟门禁已拒绝
                            </span>
                          )}
                        </summary>
                        <div className="voice-muted mono">参数：{t.arguments || "{}"}</div>
                        {t.block_reason && <div className="voice-muted">拦截原因：{t.block_reason}</div>}
                        <div className="voice-muted mono">结果：{t.result || "—"}</div>
                      </details>
                    ))}
                  </div>
                )}
                {trace.reply && (
                  <div className="voice-debug-line">
                    <span className="voice-muted">MOSS 回复：</span>
                    <span className="voice-debug-text">{trace.reply}</span>
                  </div>
                )}
                {spokenDiffers && (
                  <div className="voice-debug-line">
                    <span className="voice-muted">屏幕已播：</span>
                    <span className="voice-debug-text">{trace.spoken}</span>
                  </div>
                )}
                {unspokenReply && (
                  <div className="voice-debug-line" data-unspoken-warning>
                    <span className="voice-warn">实际播报：</span>
                    <span className="voice-warn">未播出声音</span>
                  </div>
                )}
              </div>
              );
            })}
            {(hasMore || listState.error) && (
              <div className="voice-actions voice-list-more" id="voice-traces-more-bar">
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  id="voice-traces-show-more"
                  disabled={listState.loading}
                  onClick={() => void loadMorePage()}
                >
                  {listState.loading
                    ? "正在读取…"
                    : !appliedQuery && stats?.count > items.length
                      ? `再显示 ${Math.min(TRACES_PAGE_STEP, stats.count - items.length)} 条（还剩 ${stats.count - items.length} 条）`
                      : `再显示 ${TRACES_PAGE_STEP} 条`}
                </button>
                {listState.error && <span className="voice-err">读取失败：{listState.error}</span>}
              </div>
            )}
          </>
          );
        })()}
        {timingItems.length > 0 && (
          <div id="voice-turn-timings" className="voice-stack">
            <span className="voice-muted">最近对话各阶段耗时（最近 {timingItems.length} 轮，最多保留 50 轮，服务重启不清空；从本轮开始拾音算起）：</span>
            {timingItems.map((item, index) => (
              <details key={index} open={index === 0}>
                <summary>
                  第 {item.turn} 轮 · {voiceOutcomeLabel(item.outcome).text} · {item.models.join(" / ")}{item.device_id ? ` · 设备 ${item.device_id}` : ""}{voiceTurnLatencyText(item.voice_to_voice_ms) ? (
                    <>
                      {" · "}
                      <span title={VOICE_TURN_LATENCY_HINT}>{voiceTurnLatencyText(item.voice_to_voice_ms)}</span>
                    </>
                  ) : null}
                </summary>
                <div className="voice-table-wrap">
                  <table className="voice-table">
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
                          <td>{ms}</td>
                        </tr>
                      ))}
                      {item.tools.map((tool, i) => (
                        <tr key={`tool-${i}`}>
                          <td>工具 {tool.name}</td>
                          <td>{tool.ms}（调用耗时）</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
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

import { useCallback, useEffect, useRef, useState } from "react";
import { showAlert, showChoice, showConfirm } from "../../../ui/appDialog.js";
import { PROCESS_TRACE_CHANGED_EVENT, dispatchProcessTraceChanged } from "../../../shared/lib/processTrace.js";
import { exportFile, tauriInvoke } from "../../../shared/lib/saveFile.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";
import { useUndoableDelete } from "../useUndoableDelete.js";
import {
  appendChatLogPage,
  buildChatLogJson,
  buildChatLogMarkdown,
  chatLogExportFilename,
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
  isAsrHotwordsSupported,
  localSettingsForm,
  voiceErrorText,
  voiceTimingReport,
} from "../../../shared/voice/voiceState.js";
import { applyIssueType, useTraceTools } from "./useTraceTools.js";

export { applyIssueType };

export const TRACES_INITIAL_LIMIT = 30;
export const TRACES_PAGE_STEP = 50;
const SEARCH_DEBOUNCE_MS = 250;

export function useChatLog({ builtin }) {
  const status = builtin?.status;
  const [pendingEnabled, setPendingEnabled] = useState(null);
  const [pendingTraceEnabled, setPendingTraceEnabled] = useState(null);
  const enabled = pendingEnabled ?? Boolean(status?.debug_enabled ?? status?.local?.settings?.chat_log_enabled ?? true);
  const processTraceEnabled = pendingTraceEnabled ?? Boolean(status?.process_trace_enabled);
  const statusTraces = Array.isArray(status?.debug_traces) ? status.debug_traces : [];
  const devices = Array.isArray(status?.devices) ? status.devices : [];
  const hotwordsSupported = isAsrHotwordsSupported(localSettingsForm(status?.local?.settings), status);
  const timingItems = voiceTimingReport(status?.timings);
  const [query, setQuery] = useState("");
  const [appliedQuery, setAppliedQuery] = useState("");
  const [items, setItems] = useState(statusTraces);
  const [hasMore, setHasMore] = useState(false);
  const [cursor, setCursor] = useState(null);
  const [listState, setListState] = useState({ loading: true, error: "" });
  const [stats, setStats] = useState(null);
  const [pendingRetention, setPendingRetention] = useState(null);
  const [exporting, setExporting] = useState(false);
  const [feedback, setFeedback] = useState("");
  const [saving, setSaving] = useState(false);

  const surfaceVisible = useVoiceSurfaceVisible();

  const deviceLabel = (deviceId) => {
    if (!deviceId) return "";
    const found = devices.find((d) => d.device_id === deviceId);
    const name = String(found?.name || "").trim();
    return name ? `${name} (${deviceId})` : deviceId;
  };

  const traceKey = useCallback(
    (trace, idx = 0) => (trace?.id ? `log-${trace.id}` : `${trace?.session_id || "s"}-${trace?.turn || idx}`),
    [],
  );

  const tools = useTraceTools({ builtin, surfaceVisible, traceKey, setFeedback, setSaving });
  const { clearLoadedAudio, cancelSelection } = tools;

  const devicesRef = useRef(devices);
  devicesRef.current = devices;
  const listSeq = useRef(0);
  const deletedIdsRef = useRef(new Set());
  const [headRetry, setHeadRetry] = useState(0);
  const appliedQueryRef = useRef("");
  const itemsRef = useRef(items);
  itemsRef.current = items;

  const deviceIdsFor = (q) => {
    const needle = q.trim().toLowerCase();
    if (!needle) return [];
    return devicesRef.current
      .filter((d) => `${d.name || ""} ${d.device_id || ""}`.toLowerCase().includes(needle))
      .map((d) => d.device_id)
      .filter(Boolean);
  };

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
    if (statsTimerRef.current) return;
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

  const refreshHead = useCallback(async () => {
    const seq = listSeq.current;
    try {
      const rawPage = await voiceApi.chatLogList({ limit: TRACES_INITIAL_LIMIT });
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

  useEffect(() => {
    void loadStats();
  }, [loadStats]);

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
  const timingByTurnKey = new Map(timingItems.map((item) => [`${item.session_id || ""}:${item.turn}`, item]));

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
      if (!checked) cancelSelection();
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
      cancelSelection();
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

  const exportHistory = async (format, { all = false, filter = appliedQuery } = {}) => {
    const q = all ? "" : filter;
    setExporting(true);
    setFeedback("");
    try {
      if (tauriInvoke()) {
        const result = await voiceApi.chatLogExport({ format, query: q, device_ids: deviceIdsFor(q) });
        if (!result?.count) {
          await showAlert("没有可导出的对话记录。", { title: "导出对话记录", tone: "info" });
          return false;
        }
        if (!result.saved) return false;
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

  const confirmRetentionDelete = async (wouldDelete, days) => {
    if (!retentionCanExportFirst(wouldDelete)) {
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

  const deleteTrace = (trace) => {
    return undoable.schedule(trace, async (item) => {
      await voiceApi.chatLogDelete(item.id);
      rememberDeletedChatLogId(deletedIdsRef.current, item.id);
      itemsRef.current = itemsRef.current.filter((row) => row.id !== item.id);
      setItems((prev) => prev.filter((row) => row.id !== item.id));
      void loadStats();
    });
  };

  return {
    enabled, processTraceEnabled, hotwordsSupported, timingItems, query, setQuery, appliedQuery,
    items, hasMore, listState, stats, exporting, feedback, saving, deviceLabel, traceKey,
    loadFirstPage, loadMorePage, undoable, shownTraces, retentionDays, lowDisk, timingByTurnKey,
    copyTimings, summaryParts, toggleDebug, toggleProcessTrace, clearDebug, clearProcessTrace,
    exportHistory, changeRetention, deleteTrace, ...tools,
  };
}

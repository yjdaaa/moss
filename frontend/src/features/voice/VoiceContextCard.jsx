import React, { useCallback, useEffect, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import { Button, CardBlock, Check, Field, Group, Warn } from "../../ui/index.js";
import { VOICE_BUILTIN_STATUS_EVENT, voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import { SOURCE_LABEL, VOICE_MEMORY_CHANGED_EVENT, scopeLabel, scopeOptions } from "./voiceContextState.js";
import { useVoiceDirty, useVoiceSurfaceVisible } from "../../ui/VoiceLayout.jsx";
import { useUndoableDelete } from "./useUndoableDelete.js";
import "./voice-cards.css";

const call = (action, extra = {}) => voiceApi.contextManage({ action, ...extra });
const ask = (message, opts = {}) => showConfirm(message, { title: "请确认", tone: "warning", ...opts });
const key = (scope) => (scope ? `${scope.kind}:${scope.id}` : "");
const parseKey = (value) => {
  const at = value.indexOf(":");
  return at > 0 ? { kind: value.slice(0, at), id: value.slice(at + 1) } : null;
};

function formatShortTime(seconds) {
  if (!seconds) return "";
  return new Date(seconds * 1000).toLocaleString("zh-CN", {
    hour12: false,
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

const snippet = (text, max = 20) => {
  const flat = String(text || "").replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max)}…` : flat;
};

function MemoryItemRow({ row, multiScope, busy, onEdit, onDelete, onDraftDirtyChange }) {
  const [draft, setDraft] = useState(null);
  const rowDirty = draft !== null && draft.trim() !== String(row.content || "").trim();
  useEffect(() => {
    onDraftDirtyChange?.(row.id, rowDirty);
  }, [row.id, rowDirty, onDraftDirtyChange]);
  useEffect(() => () => onDraftDirtyChange?.(row.id, false), [row.id, onDraftDirtyChange]);
  return (
    <article className="m-vc-item" data-memory-row="true" data-id={row.id}>
      {draft === null ? (
        <p className="m-vc-item-text">{row.content}</p>
      ) : (
        <Field
          type="textarea"
          rows={2}
          maxLength={1000}
          value={draft}
          onChange={setDraft}
          aria-label="编辑记忆内容"
        />
      )}
      <div className="m-vc-between">
        <small className="m-vc-muted">
          {multiScope && row.scope_label ? `${row.scope_label} · ` : ""}
          {SOURCE_LABEL[row.source_kind] || "已记录"}
          {row.updated_at ? ` · ${formatShortTime(row.updated_at)}` : ""}
        </small>
        <div className="m-vc-row">
          {draft === null ? (
            <Button size="sm" variant="sec" disabled={busy} onClick={() => setDraft(row.content)}>
              编辑
            </Button>
          ) : (
            <>
              <Button
                size="sm"
                variant="pri"
                disabled={busy || !draft.trim()}
                onClick={() => onEdit(row, draft).then((ok) => ok && setDraft(null))}
              >
                保存这条记忆
              </Button>
              <Button size="sm" variant="sec" disabled={busy} onClick={() => setDraft(null)}>
                取消
              </Button>
            </>
          )}
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => onDelete(row)}>
            删除
          </Button>
        </div>
      </div>
    </article>
  );
}

/** 提取会影响长期记忆范围、开关与提取状态的内置语音签名。 */
export function contextBuiltinSignal(builtinStatus) {
  if (!builtinStatus || typeof builtinStatus !== "object") return "";
  const devices = Array.isArray(builtinStatus.devices)
    ? builtinStatus.devices.map((d) => `${d?.device_id || d?.id || ""}:${d?.name || ""}:${d?.status || ""}`).join("|")
    : "";
  const llm = builtinStatus.models?.llm || {};
  const colab = builtinStatus.local?.colab || {};
  const latestTrace = Array.isArray(builtinStatus.debug_traces) ? builtinStatus.debug_traces[0]?.id || "" : "";
  return JSON.stringify({
    devices,
    memoryEnabled: Boolean(builtinStatus.memory_enabled),
    llm: [llm.active_id || "", llm.model || "", Boolean(llm.configured), Boolean(llm.key_set)],
    colab: [Boolean(colab.active), colab.llm_model || ""],
    latestTrace,
  });
}

export function useVoiceContext({ active = true, status: builtinStatus = null } = {}) {
  const surfaceVisible = useVoiceSurfaceVisible();
  const visible = Boolean(active && surfaceVisible);
  const [eventBuiltinStatus, setEventBuiltinStatus] = useState(null);
  useEffect(() => {
    if (builtinStatus) return undefined;
    const onStatus = (event) => {
      if (event?.detail?.status) setEventBuiltinStatus(event.detail.status);
    };
    window.addEventListener(VOICE_BUILTIN_STATUS_EVENT, onStatus);
    return () => window.removeEventListener(VOICE_BUILTIN_STATUS_EVENT, onStatus);
  }, [builtinStatus]);
  const effectiveBuiltinStatus = builtinStatus || eventBuiltinStatus;
  const statusSignal = contextBuiltinSignal(effectiveBuiltinStatus);

  const [status, setStatus] = useState(null);
  const [rows, setRows] = useState([]);
  const [scopeKey, setScopeKey] = useState("");
  const [newContent, setNewContent] = useState("");
  const [query, setQuery] = useState("");
  const [appliedQuery, setAppliedQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [result, setResult] = useState(null);
  const [editingDirtyMap, setEditingDirtyMap] = useState({});
  const handleRowDirtyChange = useCallback((rowId, isDirty) => {
    setEditingDirtyMap((prev) => {
      if (isDirty) return prev[rowId] ? prev : { ...prev, [rowId]: true };
      if (!prev[rowId]) return prev;
      const next = { ...prev };
      delete next[rowId];
      return next;
    });
  }, []);
  const formDirty = Boolean(newContent.trim()) || Object.keys(editingDirtyMap).length > 0;
  useVoiceDirty(formDirty);

  const mountedRef = useRef(true);
  const loadedRef = useRef(false);
  const busyRef = useRef(busy);
  busyRef.current = busy;
  const formDirtyRef = useRef(formDirty);
  formDirtyRef.current = formDirty;
  const appliedQueryRef = useRef(appliedQuery);
  appliedQueryRef.current = appliedQuery;
  const statusSignalRef = useRef(statusSignal);
  statusSignalRef.current = statusSignal;
  const lastSyncedSignalRef = useRef(statusSignal);
  const wasVisibleRef = useRef(visible);
  const refreshInFlightRef = useRef(false);

  const loadAll = useCallback(async (searchText = "") => {
    const [nextStatus, listed] = await Promise.all([
      call("status"),
      call("list_all", searchText ? { query: searchText } : {}),
    ]);
    if (!mountedRef.current) return;
    setStatus(nextStatus);
    setRows(Array.isArray(listed?.rows) ? listed.rows : []);
    setError("");
    loadedRef.current = true;
  }, []);

  const refreshSilent = useCallback(async () => {
    if (refreshInFlightRef.current || busyRef.current) return;
    refreshInFlightRef.current = true;
    try {
      if (formDirtyRef.current) {
        const nextStatus = await call("status");
        if (!mountedRef.current) return;
        setStatus(nextStatus);
        setError("");
      } else {
        await loadAll(appliedQueryRef.current);
      }
    } catch {
      // 静默刷新失败保留现有界面状态
    } finally {
      refreshInFlightRef.current = false;
    }
  }, [loadAll]);
  const refreshSilentRef = useRef(refreshSilent);
  refreshSilentRef.current = refreshSilent;

  useEffect(() => {
    mountedRef.current = true;
    loadAll("").then(() => {
      if (mountedRef.current) lastSyncedSignalRef.current = statusSignalRef.current;
    }).catch((e) => {
      if (mountedRef.current) setError(e?.message || "无法读取记忆状态");
    });
    return () => { mountedRef.current = false; };
  }, [loadAll]);

  useEffect(() => {
    if (!visible) {
      wasVisibleRef.current = false;
      return undefined;
    }
    const justBecameVisible = !wasVisibleRef.current;
    wasVisibleRef.current = true;
    const signalChanged = Boolean(statusSignal) && statusSignal !== lastSyncedSignalRef.current;
    if (loadedRef.current && (justBecameVisible || signalChanged)) {
      lastSyncedSignalRef.current = statusSignal;
      void refreshSilentRef.current();
    }
    const onVisibility = () => {
      if (!document.hidden && loadedRef.current) void refreshSilentRef.current();
    };
    const canListenDoc = typeof document !== "undefined" && typeof document.addEventListener === "function";
    if (canListenDoc) document.addEventListener("visibilitychange", onVisibility);
    return () => {
      if (canListenDoc) document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [visible, statusSignal]);

  const act = async (work, doneText, { reloadQuery = appliedQuery } = {}) => {
    setBusy(true);
    setResult(null);
    setError("");
    try {
      await work();
      await loadAll(reloadQuery);
      if (doneText) setResult({ ok: true, text: doneText });
      return true;
    } catch (e) {
      setResult({ ok: false, text: e?.message || "操作失败" });
      return false;
    } finally {
      setBusy(false);
    }
  };

  const memoryEnabled = Boolean(status?.retrieval && status?.extraction);
  const retrievalOnly = Boolean(status?.retrieval && !status?.extraction);
  const extractionOnly = Boolean(status?.extraction && !status?.retrieval);
  const writableOptions = scopeOptions(status).filter((o) => o.kind === "device" || o.kind === "person");
  const selectedScope = parseKey(scopeKey) || writableOptions[0] || null;
  const multiScope = writableOptions.length > 1;

  const toggleMaster = async (next) => {
    if (
      next &&
      !(await ask(
        "开启后，小智会在本机自动记住你的偏好与常用习惯；使用云端大模型时，过滤后的对话文字会发给该模型服务商（不上传录音，自动拦截密码、密钥、网址与 G-code）。确定开启？",
      ))
    ) {
      return;
    }
    await act(
      () => call("set_options", { retrieval: next, extraction: next, confirmed: next, sync_legacy_memory: true }),
      next ? "已开启自动记忆" : "已关闭自动记忆",
    );
    globalThis.dispatchEvent?.(new Event(VOICE_MEMORY_CHANGED_EVENT));
  };

  const handleAdd = async () => {
    if (!newContent.trim()) return;
    const ok = await act(
      () => call("quick_create", { content: newContent, ...(selectedScope ? { scope: selectedScope } : {}) }),
      "已记住",
    );
    if (ok) setNewContent("");
  };

  const handleEdit = (row, text) =>
    act(() => call("edit", { id: row.id, revision: row.revision, content: text }), "已保存这条记忆");

  const undoable = useUndoableDelete({ onError: (e) => setResult({ ok: false, text: e?.message || "删除失败" }) });
  const handleDelete = (row) =>
    undoable.schedule(row, (item) => act(() => call("delete", { id: item.id, revision: item.revision }), "已删除"));
  const visibleRows = rows.filter((row) => !undoable.isPending(row.id));

  const handleClearAll = async () => {
    const scopeTotal = (status?.scopes || []).reduce((sum, s) => sum + (Number(s.total) || 0), 0);
    const count = Math.max(scopeTotal, visibleRows.length);
    const message = `将删除本机全部 ${count} 条记忆${appliedQuery ? "（包含当前筛选之外的）" : ""}，不能恢复。`;
    if (!(await ask(message, { danger: true, defaultFocus: "cancel", confirmText: `清空 ${count} 条记忆` }))) return;
    await act(() => call("clear_all", { confirmed: true }), "已清空全部记忆", { reloadQuery: "" });
    setQuery("");
    setAppliedQuery("");
  };

  return {
    status, rows, setScopeKey, newContent, setNewContent, query, setQuery, appliedQuery,
    setAppliedQuery, busy, error, setError, result, handleRowDirtyChange, loadAll, memoryEnabled,
    retrievalOnly, extractionOnly, writableOptions, selectedScope, multiScope, toggleMaster,
    handleAdd, handleEdit, undoable, handleDelete, visibleRows, handleClearAll,
  };
}

export default function VoiceContextCard({ active = true, status: builtinStatus = null } = {}) {
  const {
    status, rows, setScopeKey, newContent, setNewContent, query, setQuery, appliedQuery,
    setAppliedQuery, busy, error, setError, result, handleRowDirtyChange, loadAll, memoryEnabled,
    retrievalOnly, extractionOnly, writableOptions, selectedScope, multiScope, toggleMaster,
    handleAdd, handleEdit, undoable, handleDelete, visibleRows, handleClearAll,
  } = useVoiceContext({ active, status: builtinStatus });

  return (
    <div className="m-vc-card" aria-label="对话记忆">
      <Group>
        <CardBlock className="m-vc-stack">
          <div className="m-vc-head">
            <h3 className="m-vc-subhead">对话记忆</h3>
            <p className="m-vc-muted">
              内容只保存在本机，自动拦截密码、密钥与 G-code，不能授权任何设备操作。
            </p>
          </div>
          <details className="m-vc-fold m-vc-fold-flat">
            <summary>
              <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
              <span>了解更多</span>
            </summary>
            <div className="m-vc-fold-body">
              <p className="m-vc-muted">
                对小智说“记住我常切 3mm 椴木板”“以后回答简短点”即可实时记住，改口时会自动替换旧习惯；网址与审批记录也会被自动拦截。
              </p>
            </div>
          </details>
          {error && <Warn tone="error" role="alert">{error}</Warn>}
          {status && (
            <>
              <Check
                id="context-memory-switch"
                checked={memoryEnabled}
                disabled={busy}
                onChange={toggleMaster}
                label="让小智记住我的习惯（默认关闭）"
              />
              {!memoryEnabled && (retrievalOnly || extractionOnly || rows.length > 0) && (
                <Warn
                  id="context-memory-inactive-hint"
                  tone="info"
                  action={extractionOnly ? (
                    <Button size="sm" variant="sec" id="context-memory-stop-extraction" disabled={busy} onClick={() => void toggleMaster(false)}>
                      关闭后台提取
                    </Button>
                  ) : null}
                >
                  {retrievalOnly
                    ? "当前仅读取下方已保存内容，尚未开启对话自动记忆；勾选上方开关后，小智会在聊天中自动记住你的习惯。"
                    : extractionOnly
                      ? "当前已开启后台对话提取，但尚未开启对话时读取；可勾选上方开关补齐读取，或直接关闭后台提取。"
                      : "上方开关未开启，小智对话时暂不参考下方已保存的内容。"}
                </Warn>
              )}

              {writableOptions.length === 0 ? (
                <p className="m-vc-muted">暂无已允许的小智设备；在“小智硬件”里允许设备接入后，对话习惯会自动按设备记录，也可在此手动补充。</p>
              ) : (
                <div className="m-vc-inline-form">
                  {multiScope && (
                    <select
                      className="m-vc-select"
                      style={{ width: "auto" }}
                      value={key(selectedScope)}
                      onChange={(e) => setScopeKey(e.target.value)}
                      disabled={busy}
                      aria-label="记忆范围"
                    >
                      {writableOptions.map((o) => (
                        <option key={key(o)} value={key(o)}>{scopeLabel(o, status)}</option>
                      ))}
                    </select>
                  )}
                  <Field
                    value={newContent}
                    maxLength={1000}
                    disabled={busy}
                    placeholder="随手补一条习惯，例如：我常切 3mm 椴木板 / 回答尽量简短"
                    onChange={setNewContent}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && newContent.trim() && !busy) {
                        e.preventDefault();
                        void handleAdd();
                      }
                    }}
                    aria-label="新记忆内容"
                  />
                  <Button variant="pri" disabled={busy || !newContent.trim()} onClick={handleAdd}>
                    保存新记忆
                  </Button>
                </div>
              )}

              {result && (
                <p className={result.ok ? "m-vc-ok" : "m-vc-bad"} role={result.ok ? "status" : "alert"}>
                  {result.ok ? "✓ " : ""}
                  {result.text}
                </p>
              )}
            </>
          )}
        </CardBlock>
      </Group>

      {status && (
        <Group id="context-memories" label={`已记住的内容（${visibleRows.length}）`}>
          <CardBlock className="m-vc-stack">
            <div className="m-vc-between">
              {(visibleRows.length > 3 || Boolean(appliedQuery)) ? (
                <div className="m-vc-inline-form" style={{ flex: 1 }}>
                  <Field
                    type="search"
                    value={query}
                    placeholder="按词筛选"
                    disabled={busy}
                    onChange={setQuery}
                    aria-label="查找记忆"
                  />
                  <Button
                    size="sm"
                    variant="sec"
                    disabled={busy}
                    onClick={() => {
                      setAppliedQuery(query);
                      void loadAll(query).catch((e) => setError(e?.message || "读取记忆失败"));
                    }}
                  >
                    查找
                  </Button>
                  {(query || appliedQuery) && (
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => {
                        setQuery("");
                        setAppliedQuery("");
                        void loadAll("").catch((e) => setError(e?.message || "读取记忆失败"));
                      }}
                    >
                      重置
                    </Button>
                  )}
                </div>
              ) : <span />}
              {visibleRows.length > 0 && (
                <Button size="sm" variant="sec" disabled={busy} onClick={handleClearAll}>
                  清空全部
                </Button>
              )}
            </div>

            {undoable.pending.map(({ id, item }) => (
              <div key={`undo-${id}`} role="status" className="m-vc-row" data-undo-for={id}>
                <span className="m-vc-muted">已删除“{snippet(item.content)}” · </span>
                <Button size="sm" variant="sec" onClick={() => undoable.undo(id)}>撤销</Button>
              </div>
            ))}

            {visibleRows.length === 0 ? (
              undoable.pending.length > 0 ? null : <p className="m-vc-muted">{appliedQuery ? "没有匹配的记忆条目。" : "暂未记录任何习惯。"}</p>
            ) : (
              visibleRows.map((row) => (
                <MemoryItemRow
                  key={row.id}
                  row={row}
                  multiScope={multiScope}
                  busy={busy}
                  onEdit={handleEdit}
                  onDelete={handleDelete}
                  onDraftDirtyChange={handleRowDirtyChange}
                />
              ))
            )}
          </CardBlock>
        </Group>
      )}
    </div>
  );
}

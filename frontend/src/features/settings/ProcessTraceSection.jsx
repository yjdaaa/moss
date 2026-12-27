import React, { useCallback, useEffect, useRef, useState } from "react";
import { FolderOpen, FolderSearch, RotateCcw, Trash2 } from "lucide-react";
import { Button, Check, Disclosure } from "../../ui/index.js";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import { shouldShowExportSettings } from "../../shared/lib/exportSettings.js";
import { tauriInvoke } from "../../shared/lib/saveFile.js";
import {
  PROCESS_TRACE_CHANGED_EVENT,
  PROCESS_TRACE_CONFIRM,
  dispatchProcessTraceChanged,
  processTraceSummary,
} from "../../shared/lib/processTrace.js";

/**
 * 设置 → 高级 → “完整过程记录”（2026-11-22 用户决定，技术书 n105 / 融合技术书 r55）。2026-12-04（n213）起默认开启；关着时 MOSS
 * 行为与从前一致。只在具备操作者设置权限的本机环境显示（手机连电脑、局域网只读或未带桌面会话的旁路浏览器不显示）。
 */
export function ProcessTraceSection({ canEdit = true, hasVoice = true } = {}) {
  if (isReadOnlyReferenceClient() || canEdit === false) return null;
  return <ProcessTracePanel hasVoice={hasVoice} />;
}

function ProcessTracePanel({ hasVoice = true }) {
  const [status, setStatus] = useState(null);
  const [forbidden, setForbidden] = useState(false);
  const [busy, setBusy] = useState(false);
  const requestSeq = useRef(0);
  const canChooseDirectory = shouldShowExportSettings();

  const call = useCallback(async (body) => {
    const seq = ++requestSeq.current;
    const res = await postJson("/api/process-trace", { action: "status", ...body });
    if (res.status === 403) {
      if (seq === requestSeq.current) setForbidden(true);
      return null;
    }
    if (res.ok && res.data?.success) {
      if (seq === requestSeq.current) {
        setForbidden(false);
        setStatus(res.data.result);
      }
      return res.data.result;
    }
    throw new Error(res.data?.result || res.error || "读取失败");
  }, []);

  useEffect(() => {
    call({}).catch(() => setStatus(null));
  }, [call]);

  useEffect(() => {
    if (busy) return undefined;
    const refresh = () => { void call({}).catch(() => setStatus(null)); };
    const onTraceChanged = (event) => {
      if (event?.detail?.source === "process-trace-section") return;
      refresh();
    };
    window.addEventListener("focus", refresh);
    window.addEventListener(PROCESS_TRACE_CHANGED_EVENT, onTraceChanged);
    return () => {
      window.removeEventListener("focus", refresh);
      window.removeEventListener(PROCESS_TRACE_CHANGED_EVENT, onTraceChanged);
    };
  }, [busy, call]);

  const directoryCommand = async (command) => {
    setBusy(true);
    // 选择框打开前的状态请求不能在选完后把位置覆盖回去。
    requestSeq.current += 1;
    try {
      const result = await tauriInvoke()(command);
      if (command === "open_app_log_dir") {
        return;
      }
      if (command !== "pick_process_trace_dir" || result !== null) {
        const next = await call({});
        if (command !== "open_process_trace_dir") {
          dispatchProcessTraceChanged({
            action: command === "reset_process_trace_dir" ? "reset_dir" : "pick_dir",
            status: next,
            source: "process-trace-section",
          });
        }
      }
    } catch (error) {
      const title = command === "open_app_log_dir" ? "打开运行日志文件夹失败" : "保存位置设置失败";
      await showAlert(String(error?.message ?? error), { title, tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const toggle = async (checked) => {
    if (checked) {
      const ok = await showConfirm(PROCESS_TRACE_CONFIRM, {
        title: "打开完整过程记录",
        confirmText: "打开记录",
        cancelText: "取消",
        tone: "warning",
      });
      if (!ok) return;
    }
    setBusy(true);
    try {
      const res = await postJson("/api/settings", { process_trace_enabled: Boolean(checked) });
      if (!(res.ok && res.data?.success)) {
        throw new Error(res.data?.result || res.error || "保存失败");
      }
      const next = await call({});
      dispatchProcessTraceChanged({
        action: "toggle",
        enabled: Boolean(next?.enabled ?? checked),
        status: next,
        source: "process-trace-section",
      });
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "完整过程记录设置失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const clear = async () => {
    const ok = await showConfirm("删除当前保存文件夹中的全部 MOSS 过程记录（录音、看图照片、合成语音、对话与激光操作记录）？其他位置的旧记录不受影响，删除后无法恢复。", {
      title: "清空过程记录",
      confirmText: "清空",
      cancelText: "取消",
      tone: "warning",
      danger: true,
    });
    if (!ok) return;
    setBusy(true);
    try {
      const next = await call({ action: "clear" });
      dispatchProcessTraceChanged({
        action: "clear",
        status: next,
        source: "process-trace-section",
      });
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "清空过程记录失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  if (forbidden) return null;

  const traceSummary = !status ? "读取中…" : status.enabled
    ? status.available === false ? "记录已暂停 · 保存位置不可用" : status.retention_days > 0 ? `已开启 · 保留 ${status.retention_days} 天` : "已开启 · 永久保留"
    : "已关闭";

  return (
    <Disclosure
      id="settings-process-trace-section"
      title="完整过程记录"
      summary={traceSummary}
      defaultOpen={false}
    >
      <div className="m-advanced-stack">
        <p className="m-advanced-note">
          {hasVoice
            ? "按先后记录语音对话、模型调用与激光操作，方便事后排障；默认开启，不保存密钥，明细见开启前确认提示。"
            : "按先后记录激光生成、连接与加工操作，方便事后排障；默认开启，不保存密钥，明细见开启前确认提示。"}
        </p>

        <Check
          id="settings-process-trace"
          checked={Boolean(status?.enabled)}
          disabled={busy || !status}
          onChange={(checked) => void toggle(checked)}
          label="开启完整过程记录"
        />

        <div className="m-advanced-note" id="settings-process-trace-status">
          {processTraceSummary(status)}
          {status?.dir ? (
            <>
              <br />
              保存位置：<span className="m-advanced-mono">{status.dir}</span>
            </>
          ) : null}
          {status?.available === false && status.error ? (
            <>
              <br />
              {status.error}
            </>
          ) : null}
        </div>

        {canChooseDirectory ? (
          <>
            <div className="m-advanced-actions">
              <Button
                size="sm"
                variant="sec"
                id="settings-process-trace-pick"
                icon={<FolderSearch aria-hidden="true" />}
                disabled={busy || !status}
                onClick={() => void directoryCommand("pick_process_trace_dir")}
              >
                选择文件夹…
              </Button>
              <Button
                size="sm"
                variant="sec"
                id="settings-process-trace-reset"
                icon={<RotateCcw aria-hidden="true" />}
                disabled={busy || !status?.custom_dir}
                onClick={() => void directoryCommand("reset_process_trace_dir")}
              >
                恢复默认
              </Button>
              <Button
                size="sm"
                variant="sec"
                id="settings-process-trace-open"
                icon={<FolderOpen aria-hidden="true" />}
                disabled={busy || !status || status.available === false}
                onClick={() => void directoryCommand("open_process_trace_dir")}
              >
                打开文件夹
              </Button>
              <Button
                size="sm"
                variant="sec"
                id="settings-app-log-open"
                icon={<FolderOpen aria-hidden="true" />}
                disabled={busy}
                onClick={() => void directoryCommand("open_app_log_dir")}
              >
                打开运行日志
              </Button>
            </div>
            <p className="m-advanced-note">
              自选位置会使用其中的 moss-process-trace 文件夹；更换后旧记录留在原处，需自行清理。
            </p>
          </>
        ) : null}

        <div className="m-advanced-actions">
          <Button
            size="sm"
            variant="sec"
            id="settings-process-trace-clear"
            icon={<Trash2 aria-hidden="true" />}
            disabled={busy || !status?.bytes || status.available === false}
            onClick={() => void clear()}
          >
            清空过程记录
          </Button>
        </div>
      </div>
    </Disclosure>
  );
}

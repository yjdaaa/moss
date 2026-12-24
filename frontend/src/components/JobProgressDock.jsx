import React, { useCallback, useEffect, useRef, useState } from "react";
import { ChevronDown, Download, OctagonX, Pause, Play, Square } from "lucide-react";
import { apiFetch, DEFAULT_READ_TIMEOUT_MS, getJson, JOB_WAKEUP_EVENT, postJson } from "../api/client.js";
import { getCurrentDialog, showAlert, showConfirm, showEstopResult } from "../appDialog.js";
import { announceEstopPressed, beginEstopRun } from "../estopBus.js";
import { usePhoneLandscape } from "../phoneLayout.js";
import { resolveLiveFirstEstopTarget } from "../globalEstop.js";
import { sendEstopRequest, trackEstop } from "../usePageEstop.js";
import { exportFile, savedMessage } from "../saveFile.js";
import { formatLiveMachineMetrics } from "../state/hardwareStatus.js";
import { runExclusive } from "../workbenchParams.js";
import {
  JOB_LINGER_MS,
  JOB_POLL_MS,
  acknowledgeAirOffPayload,
  acknowledgeStopPayload,
  cancelPayload,
  dockPillText,
  estopPayload,
  framingControlNote,
  framingControlPayload,
  jobGcodeUrl,
  jobsView,
  manualAirOffAlertsView,
} from "../jobProgressState.js";

function gcodeFilenameFromUrl(url, fallback) {
  try {
    const parsed = new URL(url, "http://localhost");
    const raw = parsed.searchParams.get("path") || parsed.pathname;
    const name = raw.split(/[\\/]/).pop();
    return name && name.includes(".") ? name : fallback;
  } catch {
    return fallback;
  }
}

function shortTaskId(id) {
  const raw = String(id || "");
  if (raw.length <= 22) return raw;
  return `${raw.slice(0, 10)}…${raw.slice(-8)}`;
}

// 激光任务进度浮层（2026-11-02 用户决定）：挂在 App 级，任何页面都能看见正在雕刻的进度；
// 数据只读 `/api/jobs/stop-targets`，停止只走既有的 workflow cancel 与 safe-action 急停通道。
// 不点按钮不发任何写请求；浮层不遮挡顶栏急停。

const MINIMIZED_KEY = "moss_job_dock_minimized";
const JOB_WAKE_GRACE_MS = 3500;

function readMinimized() {
  try {
    return globalThis.localStorage?.getItem(MINIMIZED_KEY) === "1";
  } catch {
    return false;
  }
}

function writeMinimized(value) {
  try {
    globalThis.localStorage?.setItem(MINIMIZED_KEY, value ? "1" : "0");
  } catch {
    /* 存储不可用时只是不记忆折叠状态 */
  }
}

export function JobProgressDock({
  activeJobCount = null,
  liveMachineStatus = null,
  connectionForm = null,
  onJobsChange = null,
  onAirAlertsChange = null,
} = {}) {
  const [views, setViews] = useState([]);
  const [airAlerts, setAirAlerts] = useState([]);
  const [error, setError] = useState("");
  const [savedMinimized, setSavedMinimized] = useState(readMinimized);
  // 手机横放时展开的浮层会盖住大半个页面：默认收成胶囊，展开只管这一次，不改记住的偏好
  const short = usePhoneLandscape();
  const [shortExpanded, setShortExpanded] = useState(false);
  const minimized = short ? !shortExpanded : savedMinimized;
  const [note, setNote] = useState("");
  const [lingering, setLingering] = useState(false);
  const [busy, setBusy] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const alive = useRef(true);
  const lingerTimer = useRef(null);
  const activeJobCountRef = useRef(activeJobCount);
  activeJobCountRef.current = activeJobCount;
  const wakePollRef = useRef(null);
  const wakeUntilRef = useRef(0);
  const lastPayloadRef = useRef(null);
  const layersByWfRef = useRef(new Map());
  const fetchingLayersRef = useRef(new Set());
  const resumeFramingFlowRef = useRef(false);
  const busyRef = useRef(busy);
  busyRef.current = busy;

  const ensureWorkflowLayers = useCallback((jobViews) => {
    for (const view of jobViews) {
      const wfId = view.workflowId;
      if (!wfId || view.framing || view.stateUnknown) continue;
      if (layersByWfRef.current.has(wfId) || fetchingLayersRef.current.has(wfId)) continue;
      fetchingLayersRef.current.add(wfId);
      postJson("/api/workflow", { action: "status", workflow_id: wfId }, { timeoutMs: DEFAULT_READ_TIMEOUT_MS })
        .then((res) => {
          fetchingLayersRef.current.delete(wfId);
          if (!alive.current || !(res?.ok && res?.data?.success)) return;
          const layers = Array.isArray(res.data.result?.artifacts?.layers)
            ? res.data.result.artifacts.layers
            : [];
          layersByWfRef.current.set(wfId, layers);
          if (layers.length > 0 && lastPayloadRef.current) {
            const refreshed = jobsView(lastPayloadRef.current, { workflowLayers: layersByWfRef.current });
            setViews((prev) => (JSON.stringify(prev) === JSON.stringify(refreshed) ? prev : refreshed));
          }
        })
        .catch(() => {
          fetchingLayersRef.current.delete(wfId);
        });
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    let cancelled = false;
    let timer;
    let pollGen = 0;
    let activeController = null;
    const poll = async () => {
      const myGen = ++pollGen;
      clearTimeout(timer);
      activeController?.abort();
      activeController = typeof AbortController !== "undefined" ? new AbortController() : null;
      const res = await getJson("/api/jobs/stop-targets", {
        signal: activeController?.signal,
        timeoutMs: DEFAULT_READ_TIMEOUT_MS,
      });
      if (cancelled || !alive.current || myGen !== pollGen) return;
      const jobs = res?.data?.result?.jobs;
      let hasJobs = false;
      let hasAirAlerts = false;
      let hadError = false;
      if (res?.ok && res?.data?.success && Array.isArray(jobs)) {
        lastPayloadRef.current = res.data.result;
        const next = jobsView(res.data.result, { workflowLayers: layersByWfRef.current });
        const nextAirAlerts = manualAirOffAlertsView(res.data.result);
        hasJobs = next.length > 0;
        hasAirAlerts = nextAirAlerts.length > 0;
        setError("");
        setAirAlerts((prev) => (JSON.stringify(prev) === JSON.stringify(nextAirAlerts) ? prev : nextAirAlerts));
        setViews((previous) => {
          if (next.length === 0 && previous.length === 0) {
            return previous;
          }
          if (next.length === 0 && previous.length > 0) {
            if (!hasAirAlerts) {
              // 任务从运行列表消失：只说“已结束”，不冒充“雕刻成功”
              setLingering(true);
              clearTimeout(lingerTimer.current);
              lingerTimer.current = setTimeout(() => alive.current && setLingering(false), JOB_LINGER_MS);
            }
            return next;
          }
          if (
            next.length === previous.length &&
            JSON.stringify(next) === JSON.stringify(previous)
          ) {
            return previous;
          }
          return next;
        });
        ensureWorkflowLayers(next);
      } else {
        // 读取失败时明确说数据可能过期，不把上一次的百分比当成还在跑
        hadError = true;
        setError("读取任务进度失败，下面的进度可能已过期");
      }
      const hint = activeJobCountRef.current;
      const keepPolling =
        hint === null || hint > 0 || hasJobs || hasAirAlerts || hadError || Date.now() < wakeUntilRef.current;
      if (!cancelled && !document.hidden && keepPolling) {
        timer = setTimeout(poll, JOB_POLL_MS);
      }
    };
    const wake = () => {
      if (!document.hidden && !cancelled) {
        clearTimeout(timer);
        void poll();
      }
    };
    const onJobWakeup = () => {
      wakeUntilRef.current = Date.now() + JOB_WAKE_GRACE_MS;
      wake();
    };
    wakePollRef.current = wake;
    void poll();
    document.addEventListener("visibilitychange", wake);
    if (typeof window !== "undefined") {
      window.addEventListener(JOB_WAKEUP_EVENT, onJobWakeup);
    }
    return () => {
      cancelled = true;
      alive.current = false;
      wakePollRef.current = null;
      activeController?.abort();
      clearTimeout(timer);
      clearTimeout(lingerTimer.current);
      document.removeEventListener("visibilitychange", wake);
      if (typeof window !== "undefined") {
        window.removeEventListener(JOB_WAKEUP_EVENT, onJobWakeup);
      }
    };
  }, [ensureWorkflowLayers]);

  useEffect(() => {
    if (typeof activeJobCount === "number" && activeJobCount > 0) {
      wakePollRef.current?.();
    }
  }, [activeJobCount]);

  useEffect(() => {
    if (typeof onJobsChange === "function") {
      onJobsChange(views);
    }
  }, [views, onJobsChange]);

  useEffect(() => {
    if (typeof onAirAlertsChange === "function") {
      onAirAlertsChange(airAlerts);
    }
  }, [airAlerts, onAirAlertsChange]);

  const toggleMinimized = useCallback(() => {
    if (short) {
      setShortExpanded((value) => !value);
      return;
    }
    setSavedMinimized((value) => {
      writeMinimized(!value);
      return !value;
    });
  }, [short]);

  const cancel = useCallback(async (view) => {
    if (!view.canCancel) {
      await showAlert(view.cancelHint, { title: "无法温和取消", tone: "warning" });
      return;
    }
    const ok = await showConfirm(
      "取消后不再下发后续 G-code，已发位置会被记成断点，可在工作台从断点续雕。",
      { title: "取消这次加工？", tone: "warning", confirmText: "取消加工" },
    );
    if (!ok) return;
    setBusy(true);
    setNote("");
    const res = await postJson("/api/workflow", cancelPayload(view));
    setBusy(false);
    setNote(res?.ok && res?.data?.success ? "已请求取消，正在停止下发" : `取消失败：${res?.data?.result || "请重试"}`);
  }, []);

  // 走边框（2026-11-18）：暂停 / 停止不用确认（只会让机器停下，不走互斥锁）；继续会让机器再动，先确认并防连点重入
  const controlFraming = useCallback(async (view, action) => {
    if (action === "resume") {
      if (busyRef.current) return undefined;
      return runExclusive(resumeFramingFlowRef, async () => {
        if (busyRef.current) return;
        const ok = await showConfirm("激光头会从停下的地方接着沿边框走，走完回到起点（不出光）。请确认机器周围没有障碍。", {
          title: "继续走边框？",
          tone: "warning",
          confirmText: "继续",
        });
        if (!ok || busyRef.current) return;
        setBusy(true);
        setNote("");
        try {
          const res = await postJson("/api/safe-action", framingControlPayload(view, action));
          setNote(framingControlNote(action, res));
        } finally {
          setBusy(false);
        }
      });
    }
    setBusy(true);
    setNote("");
    try {
      const res = await postJson("/api/safe-action", framingControlPayload(view, action));
      setNote(framingControlNote(action, res));
    } finally {
      setBusy(false);
    }
  }, []);

  // 浮层的小字会随任务消失或收成胶囊，没停住必须弹出来
  const reportEstop = useCallback((res, run) => {
    const sent = Boolean(res?.ok && res?.data?.success);
    const reason = res?.data?.result || "请用实体急停";
    setNote(sent ? "已发出急停指令，请到设备旁确认已停" : `急停失败：${reason}`);
    // 已发送只留小字，不多一步关闭；但若上一次的失败提示还开着，要用新结果顶替它
    if (sent && !getCurrentDialog()?.estop) return;
    void showEstopResult(
      sent
        ? "急停 0x18 已发出，停止尚未确认。请到设备旁确认机器已停；必要时按实体急停。"
        : `${reason}。请立即使用实体急停，并检查设备连接。`,
      { run, title: sent ? "已发送急停" : "急停未确认", tone: sent ? "warning" : "error" },
    );
  }, []);

  const estop = useCallback(async (view) => {
    if (!view.canEstop) {
      await showEstopResult("这条任务缺少任务编号，请直接用机器上的实体急停。", { run: beginEstopRun(), title: "无法急停", tone: "error" });
      return;
    }
    const ok = await showConfirm(
      "急停会立刻向设备发实时软复位（0x18）：立即停止，但可能丢步，之后需要重新回零再加工。",
      { title: "急停？", danger: true, confirmsEstop: true, confirmText: "急停" },
    );
    if (!ok) return;
    // 急停不进入 busy：取消 / 确认停稳等请求挂起时也必须能立即再发 0x18
    setNote("");
    announceEstopPressed();
    const run = beginEstopRun();
    const res = await trackEstop(() => sendEstopRequest("/api/safe-action", estopPayload(view)));
    // 请求成功只证明实时指令已写出，不证明物理停机
    reportEstop(res, run);
  }, [reportEstop]);

  const acknowledgeStop = useCallback(async (view) => {
    if (!view.jobId) return;
    setBusy(true);
    setNote("");
    const res = await postJson("/api/jobs/acknowledge-stop", acknowledgeStopPayload(view));
    setBusy(false);
    if (res?.ok && res?.data?.success) {
      setViews((prev) => prev.filter((item) => item.jobId !== view.jobId));
      setAirAlerts((prev) =>
        prev.filter((item) => item.jobId !== view.jobId && (!view.target || item.target !== view.target)),
      );
      setNote("已确认设备停稳并移除未知状态卡片");
    } else {
      setNote(`确认失败：${res?.data?.result || "请重试"}`);
    }
  }, []);

  const acknowledgeAirOff = useCallback(async (alert) => {
    if (!alert?.jobId) return;
    setBusy(true);
    setNote("");
    const res = await postJson("/api/jobs/acknowledge-stop", acknowledgeAirOffPayload(alert));
    setBusy(false);
    if (res?.ok && res?.data?.success) {
      setAirAlerts((prev) =>
        prev.filter((item) => item.jobId !== alert.jobId && (!alert.target || item.target !== alert.target)),
      );
      setViews((prev) => prev.filter((item) => !(item.stateUnknown && item.jobId === alert.jobId)));
      setNote("已确认手动关闭气泵");
    } else {
      setNote(`确认失败：${res?.data?.result || "请重试"}`);
    }
  }, []);

  const download = useCallback(async (view) => {
    if (!view.workflowId) {
      await showAlert("这条任务没有关联的刀路记录，无法下载 G-code。", { title: "无法下载", tone: "warning" });
      return;
    }
    setDownloading(true);
    setNote("");
    try {
      const res = await postJson("/api/workflow", { action: "status", workflow_id: view.workflowId });
      const url = jobGcodeUrl(res?.data?.result);
      if (!url) {
        await showAlert("这个任务没有可下载的 G-code 文件（例如直接执行的单条指令）。", { title: "没有文件", tone: "info" });
        return;
      }
      const response = await apiFetch(url);
      if (!response.ok) {
        throw new Error(`读取文件失败（HTTP ${response.status}）`);
      }
      const blob = await response.blob();
      const filename = gcodeFilenameFromUrl(url, `${view.workflowId}.gcode`);
      const saved = await exportFile(blob, filename, "G-code ");
      if (alive.current) setNote(savedMessage("G-code ", saved));
    } catch (err) {
      const message = `下载 G-code 失败：${err?.message || err}`;
      if (alive.current) setNote(message);
      await showAlert(message, { title: "下载失败", tone: "error" });
    } finally {
      if (alive.current) setDownloading(false);
    }
  }, []);

  const estopExternal = useCallback(async () => {
    // 实时连接目标优先：表单选中的通道可能与当前真实连接的通道不同
    const targetArgs = resolveLiveFirstEstopTarget(liveMachineStatus?.target_key, connectionForm);
    if (!targetArgs) {
      await showEstopResult("当前未获取到设备连接地址，请立即使用机器上的实体急停。", { run: beginEstopRun(), title: "无法急停", tone: "error" });
      return;
    }
    const ok = await showConfirm(
      "急停会立刻向当前连接的激光机发送实时软复位（0x18）：立即停止，但可能丢步，之后需要重新回零再加工。",
      { title: "急停？", danger: true, confirmsEstop: true, confirmText: "急停" },
    );
    if (!ok) return;
    setNote("");
    announceEstopPressed();
    const run = beginEstopRun();
    const res = await trackEstop(() => sendEstopRequest("/api/safe-action", { action: "emergency_stop", confirmed: true, ...targetArgs }));
    reportEstop(res, run);
  }, [connectionForm, liveMachineStatus?.target_key, reportEstop]);

  const hasAirAlerts = airAlerts.length > 0;
  const hasViews = views.length > 0;
  const hasExternalLive = !hasViews && Boolean(liveMachineStatus?.non_idle && !liveMachineStatus?.local_active);
  const visible = hasViews || hasAirAlerts || hasExternalLive;
  if (!visible && !lingering) return null;

  const externalPillText = hasExternalLive
    ? `激光机 · ${liveMachineStatus.label_zh || liveMachineStatus.state}`
    : "";
  const pillText = hasViews || hasAirAlerts
    ? dockPillText(views, airAlerts)
    : hasExternalLive
      ? externalPillText
      : "已结束";
  const single = views.length === 1 ? views[0] : null;

  if (minimized && !hasAirAlerts) {
    return (
      <div className="job-dock job-dock--pill" id="job-progress-pill">
        <button type="button" className="job-dock-pill-main" onClick={toggleMinimized} id="job-progress-pill-open" title="展开雕刻任务面板">
          <span className="job-dock-pill-dot" aria-hidden="true" />
          <span className="job-dock-pill-text" id="job-progress-pill-text">{pillText}</span>
        </button>
        {short && single && (single.framing ? single.canControlFraming : single.canCancel) ? (
          <button
            type="button"
            className="job-dock-pill-cancel"
            disabled={busy}
            onClick={() => (single.framing ? controlFraming(single, "stop_framing") : cancel(single))}
            id="job-progress-pill-cancel"
          >
            {single.framing ? "停止" : "取消"}
          </button>
        ) : null}
        {single && single.canEstop ? (
          <button
            type="button"
            className="job-dock-pill-estop"
            onClick={() => estop(single)}
            id="job-progress-pill-estop"
            title="急停（0x18 实时软复位）"
          >
            <OctagonX size={14} />
          </button>
        ) : hasExternalLive ? (
          <button
            type="button"
            className="job-dock-pill-estop"
            onClick={() => void estopExternal()}
            id="job-progress-pill-estop"
            title="急停（0x18 实时软复位）"
          >
            <OctagonX size={14} />
          </button>
        ) : null}
      </div>
    );
  }

  const externalMetrics = hasExternalLive ? formatLiveMachineMetrics(liveMachineStatus) : "";
  const externalSdPercent = hasExternalLive && Number.isFinite(liveMachineStatus?.sd_percent)
    ? Math.max(0, Math.min(100, Number(liveMachineStatus.sd_percent)))
    : null;

  return (
    <div className="job-dock" id="job-progress-dock" role="region" aria-label="激光雕刻任务">
      <div className="job-dock-h">
        <span className="job-dock-title">
          {hasExternalLive ? "激光机实时动态" : `激光任务${hasViews ? `（${views.length}）` : ""}`}
        </span>
        {!hasAirAlerts ? (
          <button type="button" className="job-dock-icon" onClick={toggleMinimized} id="job-progress-minimize" title="收成小胶囊">
            <ChevronDown size={14} />
          </button>
        ) : null}
      </div>

      <div className="job-dock-scroll" id="job-progress-scroll">
        {!hasViews && !hasAirAlerts && !hasExternalLive && (
          <p className="job-dock-note">任务已从运行列表消失：可能已完成、已取消或已失败，请到工作台或记录里查看结果。</p>
        )}
        {error && <p className="job-dock-warn">{error}</p>}

        {hasExternalLive ? (
          <div className="job-dock-item" id="job-external-live-card">
            <div className="job-dock-item-h">
              <span className="job-dock-percent" id="job-external-live-state">
                {externalSdPercent !== null ? `${Math.round(externalSdPercent)}%` : (liveMachineStatus.label_zh || liveMachineStatus.state)}
              </span>
              <span className="job-dock-phase">
                {externalSdPercent !== null ? (liveMachineStatus.label_zh || "SD 脱机加工中") : `控制器 ${liveMachineStatus.state}`}
              </span>
            </div>
            {externalSdPercent !== null ? (
              <div className="job-dock-bar" aria-hidden="true">
                <div className="job-dock-bar-fill" style={{ width: `${externalSdPercent}%` }} />
              </div>
            ) : null}
            {externalMetrics ? (
              <div className="job-dock-meta mono" id="job-external-live-metrics">
                <span>{externalMetrics}</span>
              </div>
            ) : null}
            {liveMachineStatus.target_key ? (
              <div className="job-dock-meta">
                <span className="mono">{liveMachineStatus.target_key}</span>
                {liveMachineStatus.sd_path ? <span className="mono">{liveMachineStatus.sd_path}</span> : null}
              </div>
            ) : null}
            {liveMachineStatus.busy && externalSdPercent === null ? (
              <p className="job-dock-note">
                其他设备正在控制此激光机，仅同步实时坐标、速度与出光功率。
              </p>
            ) : null}
          </div>
        ) : null}

        {airAlerts.map((alert, index) => (
          <div className="job-dock-air-alert" key={`air-${alert.jobId}-${index}`} id={`job-air-off-alert-${index}`} role="alert">
            <div className="job-dock-air-head">
              <strong>请手动关闭气泵</strong>
              {alert.target ? <span className="mono">{alert.target}</span> : null}
            </div>
            <p className="job-dock-air-text">{alert.hint}</p>
            {alert.canAcknowledge ? (
              <button
                type="button"
                className="btn btn-primary job-dock-air-btn"
                id={`job-air-off-ack-${index}`}
                disabled={busy}
                onClick={() => acknowledgeAirOff(alert)}
              >
                我已关闭气泵
              </button>
            ) : null}
          </div>
        ))}

        {views.map((view, index) => (
          <div className="job-dock-item" key={`${view.jobId || view.workflowId}-${index}`} id={`job-progress-item-${index}`}>
            <div className="job-dock-item-h">
              <span className="job-dock-percent" id={`job-progress-percent-${index}`}>{view.percentText}</span>
              <span className="job-dock-phase">{view.phaseText}</span>
            </div>
            <div className="job-dock-bar" aria-hidden="true">
              <div className="job-dock-bar-fill" style={{ width: `${view.unknown ? 0 : view.percent}%` }} />
            </div>
            {view.layerText ? (
              <div className="job-dock-layer" id={`job-progress-layer-${index}`}>
                {view.layerText}
              </div>
            ) : null}
            <div className="job-dock-meta">
              <span>{view.linesText}</span>
              <span>{view.elapsedText}</span>
              {view.remainingText && <span>{view.remainingText}</span>}
            </div>
            <div className="job-dock-meta">
              {view.target && <span className="mono">{view.target}</span>}
              {view.mode && <span>{view.mode}</span>}
              <span className="mono" title={`任务标识：${view.workflowId || view.jobId}`}>
                {shortTaskId(view.workflowId || view.jobId)}
              </span>
            </div>
            <div className="job-dock-actions">
              {view.framing ? (
                view.canControlFraming && (
                  <>
                    {view.paused ? (
                      <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => controlFraming(view, "resume")} id={`job-progress-resume-${index}`}>
                        <Play size={13} /> 继续
                      </button>
                    ) : (
                      <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => controlFraming(view, "pause")} id={`job-progress-pause-${index}`}>
                        <Pause size={13} /> 暂停
                      </button>
                    )}
                    <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => controlFraming(view, "stop_framing")} id={`job-progress-stop-framing-${index}`}>
                      <Square size={13} /> 停止走边框
                    </button>
                  </>
                )
              ) : (
                <>
                  {view.workflowId ? (
                    <button type="button" className="btn btn-ghost" disabled={busy || downloading} onClick={() => download(view)} id={`job-progress-gcode-${index}`}>
                      <Download size={13} /> G-code
                    </button>
                  ) : null}
                  <button
                    type="button"
                    className="btn btn-ghost"
                    disabled={busy || !view.canCancel}
                    title={!view.canCancel && view.cancelHint ? view.cancelHint : undefined}
                    onClick={() => cancel(view)}
                    id={`job-progress-cancel-${index}`}
                  >
                    <Square size={13} /> 取消（记断点）
                  </button>
                </>
              )}
              {(view.canAcknowledgeStop ?? (view.unknown && Boolean(view.jobId))) && (
                <button
                  type="button"
                  className="btn btn-ghost"
                  disabled={busy}
                  onClick={() => acknowledgeStop(view)}
                  id={`job-progress-ack-${index}`}
                >
                  已确认停稳
                </button>
              )}
            </div>
            {view.cancelHint && <p className="job-dock-note">{view.cancelHint}</p>}
          </div>
        ))}

        {note && <p className="job-dock-note" role="status" id="job-progress-note">{note}</p>}
      </div>

      {views.some((view) => view.canEstop !== false) ? (
        <div className="job-dock-estop-bar" id="job-progress-estop-bar">
          {views.map((view, index) => (
            view.canEstop === false ? null : (
              <button
                key={`estop-${view.jobId || view.workflowId}-${index}`}
                type="button"
                className="btn btn-danger"
                onClick={() => estop(view)}
                id={`job-progress-estop-${index}`}
              >
                <OctagonX size={13} />
                {views.length > 1
                  ? `急停（${view.target || shortTaskId(view.workflowId || view.jobId)}）`
                  : "急停"}
              </button>
            )
          ))}
        </div>
      ) : hasExternalLive ? (
        <div className="job-dock-estop-bar" id="job-progress-estop-bar">
          <button
            type="button"
            className="btn btn-danger"
            onClick={() => void estopExternal()}
            id="job-external-estop"
          >
            <OctagonX size={13} />
            急停
          </button>
        </div>
      ) : null}
    </div>
  );
}

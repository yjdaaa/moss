import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { OctagonX, Wind } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, getJson } from "../api/client.js";
import { Button, LinkButton, ProgressBar, Sheet } from "../ui/index.js";
import { RunJob } from "../features/run/RunJob.jsx";
import { formatWorkCard } from "../features/home/homeState.js";
import "../features/run/run.css";
import { getCurrentDialog, showConfirm, showEstopResult } from "../ui/appDialog.js";
import { announceEstopPressed, beginEstopRun } from "../shared/job/estopBus.js";
import { usePhoneLandscape } from "../shared/lib/phoneLayout.js";
import { estopTargetFromDescription, estopTargetKey } from "../shared/job/globalEstop.js";
import { sendEstopRequest, trackEstop } from "../shared/job/usePageEstop.js";
import { formatLiveMachineMetrics } from "../state/hardwareStatus.js";
import { estopPayload } from "../shared/job/jobProgressState.js";
import { isVoiceCenterAvailable } from "../shared/voice/voiceApi.js";
import { detectCameraEnabled } from "./routes.js";

function shortTaskId(id) {
  const raw = String(id || "");
  if (raw.length <= 22) return raw;
  return `${raw.slice(0, 10)}…${raw.slice(-8)}`;
}

function normalizeMachineKey(raw) {
  return String(raw || "")
    .trim()
    .toLowerCase()
    .replace(/^(?:network|serial):/, "");
}

function buildMachineNameMap(machines) {
  const map = new Map();
  if (!Array.isArray(machines)) return map;
  for (const m of machines) {
    const name = typeof m?.display_name === "string" ? m.display_name.trim() : "";
    if (!name) continue;
    const candidates = [
      m.target,
      ...(Array.isArray(m.addresses) ? m.addresses.map((a) => a?.target || a) : []),
    ];
    for (const c of candidates) {
      const k = normalizeMachineKey(c);
      if (k) map.set(k, name);
    }
  }
  return map;
}

const MINIMIZED_KEY = "moss_job_dock_minimized";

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

// 只协调面板显示。任务身份、按钮权限、轮询和所有操作仍由外壳唯一的 useActiveJobs 提供。
export function useRunPanel(state, connectionStatus, homeData, send, activeJobCount) {
  const { jobs, airAlerts, error, setNote } = state;
  const liveMachineStatus = connectionStatus?.connected ? connectionStatus.liveStatus : null;
  const external = !jobs.length && liveMachineStatus?.non_idle && !liveMachineStatus.local_active
    ? liveMachineStatus : null;
  const short = usePhoneLandscape();
  const [collapsed, setCollapsed] = useState(readMinimized);
  const [landscapeOpen, setLandscapeOpen] = useState(false);
  const [showSend, setShowSend] = useState(true);
  const [tracking, setTracking] = useState([]);
  const register = useCallback((id) => {
    setTracking(prev => [...prev, id]);
    setShowSend(true);
    setCollapsed(false);
    setLandscapeOpen(true);
    return () => setTracking(prev => prev.filter(item => item !== id));
  }, []);
  const cycleSend = () => setTracking(prev => prev.length > 1 ? [...prev.slice(1), prev[0]] : prev);
  const [alarmOpen, setAlarmOpen] = useState(false);
  const [tuneRequest, setTuneRequest] = useState({ key: "", nonce: 0 });
  const [machines, setMachines] = useState([]);
  const lostSend = Boolean(send.isJobActive && send.pollSafetyNotice && send.activeWorkflowId
    && !jobs.some(job => job.workflowId === send.activeWorkflowId));
  const alarmOnly = external?.state === "Alarm" && !airAlerts.length && !tracking.length && !lostSend;
  const needNames = jobs.length > 0 || Boolean(external);
  useEffect(() => {
    if (!needNames) return undefined;
    let alive = true;
    void getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS }).then((res) => {
      if (alive && res.ok && res.data?.success) setMachines(res.data.result?.machines || []);
    });
    return () => { alive = false; };
  }, [needNames]);

  const machineNames = useMemo(() => buildMachineNameMap(machines), [machines]);
  const resolveMachineName = useCallback((target) => {
    const k = normalizeMachineKey(target);
    return (k && machineNames.get(k)) || "";
  }, [machineNames]);

  const lastIds = useRef(null);
  useEffect(() => {
    const ids = jobs.filter(j => !j.stateUnknown && (j.workflowId || j.framing)).map(j => j.jobId || j.workflowId);
    if (lastIds.current && ids.some(id => !lastIds.current.includes(id))) setCollapsed(false);
    if (!jobs.length && !tracking.length) setLandscapeOpen(false);
    if (ids.length || lastIds.current || activeJobCount === 0) lastIds.current = ids;
    if (!alarmOnly) setAlarmOpen(false);
  }, [jobs, tracking, activeJobCount, alarmOnly]);

  const selectOpen = useCallback((openNext) => {
    if (alarmOnly) setAlarmOpen(openNext);
    if (short) setLandscapeOpen(openNext);
    else {
      setCollapsed(!openNext);
      writeMinimized(!openNext);
    }
  }, [alarmOnly, short]);
  const open = useCallback(() => selectOpen(true), [selectOpen]);
  const hide = useCallback(() => {
    setTuneRequest((prev) => (prev.key ? { key: "", nonce: prev.nonce } : prev));
    selectOpen(false);
  }, [selectOpen]);
  const openTask = useCallback(() => {
    setShowSend(false);
    selectOpen(true);
  }, [selectOpen]);
  const openSend = useCallback(() => {
    setShowSend(true);
    selectOpen(true);
  }, [selectOpen]);
  const openTune = useCallback((view) => {
    const key = view?.jobId || view?.workflowId || "";
    if (key) {
      setTuneRequest((prev) => ({ key, nonce: prev.nonce + 1 }));
    }
    setShowSend(false);
    selectOpen(true);
  }, [selectOpen]);

  // 面板收起后看不到提示，没停住必须弹出来
  const reportEstop = useCallback((res, run, target) => {
    const sent = Boolean(res?.ok && res?.data?.success);
    const reason = res?.data?.result || "请用实体急停";
    setNote(sent ? "已发出急停指令，请到设备旁确认已停" : `急停失败：${reason}`);
    // 已发送只留小字，不多一步关闭；但若上一次的失败提示还开着，要用新结果顶替它
    if (sent && !getCurrentDialog()?.estop) return;
    void showEstopResult(
      sent
        ? "急停 0x18 已发出，停止尚未确认。请到设备旁确认机器已停；必要时按实体急停。"
        : `${reason}。请立即使用实体急停，并检查设备连接。`,
      {
        run,
        title: sent ? "已发送急停" : "急停未确认",
        tone: sent ? "warning" : "error",
        target: estopTargetKey(target),
      },
    );
  }, [setNote]);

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
    reportEstop(res, run, view.target);
  }, [reportEstop, setNote]);

  const estopExternal = useCallback(async () => {
    // 只认后端报告的正在运行的那台，绝不按表单里填的地址发
    const targetArgs = estopTargetFromDescription(liveMachineStatus?.target_key);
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
    reportEstop(res, run, targetArgs);
  }, [liveMachineStatus?.target_key, reportEstop, setNote]);

  const single = jobs.length === 1 ? jobs[0] : null;
  const hasDetail = Boolean(jobs.length || external || airAlerts.length || lostSend);
  const available = hasDetail || state.lingering || tracking.length > 0;
  const mustShowAir = airAlerts.some(item => item.canAcknowledge);
  const expanded = available && (!alarmOnly || alarmOpen) && (mustShowAir || (short ? landscapeOpen : !collapsed));
  const stale = Boolean((error && jobs.length) || lostSend);
  const workFor = (job) => {
    const record = homeData.recentWorks.find(w => w.workflow_id === job.workflowId && w.status === "sending");
    return record ? formatWorkCard(record) : null;
  };
  const text = stale ? "状态未知"
    : jobs.length > 1 ? `${jobs.length} 个任务`
      : single?.stateUnknown ? "等你确认停稳"
        : single?.framing ? (single.paused ? "走边框已暂停" : "正在走边框")
          : single ? (single.workflowId ? `正在雕刻 ${single.percentText}` : "设备操作中")
            : airAlerts.length ? "请手动关气泵"
              : external ? external.label_zh
                : tracking.length ? "查看发送进度" : "已结束";
  const ongoing = jobs.some(job => !job.stateUnknown);
  const work = single && ongoing ? workFor(single) : null;
  const externalRunning = Boolean(external && external.state !== "Alarm");
  const cameraEnabled = detectCameraEnabled(isVoiceCenterAvailable());
  const banner = ongoing || stale || tracking.length || externalRunning ? {
    title: work ? `${text} · ${work.name}` : text,
    detail: stale ? "机器可能仍在运行，请到现场确认" : single?.remainingText || "查看进度和停止操作",
    work,
    open,
    openTask,
    openSend,
    openTune,
    jobs,
    external: externalRunning ? external : null,
    stale,
    error,
    lostSend,
    send,
    tracking,
    busy: state.busy,
    note: state.note,
    dryRun: Boolean(homeData?.dryRunEnabled),
    cameraEnabled,
    mustShowAir,
    workFor,
    resolveMachineName,
    cancel: state.cancel,
    controlFraming: state.controlFraming,
  } : null;
  return {
    state, available, expanded, open, hide, banner, single, workFor, external, text,
    estop, estopExternal, mustShowAir, stale, lostSend, send, tracking, register, cycleSend,
    showSend: showSend && !mustShowAir, setShowSend, hasDetail,
    resolveMachineName, tuneRequest, openTask, openSend, openTune,
  };
}

export function JobProgressDock({ run, cameraEnabled, onNavigate, onOpenTwin, onOpenConnection, dryRunStatus }) {
  const { state, external, single, mustShowAir, lostSend, send, resolveMachineName, tuneRequest } = run;
  const { jobs, busy, note, airAlerts, error, acknowledgeAirOff, acknowledgeStop } = state;
  const visible = Boolean(run.expanded && !(run.tracking.length && run.showSend));

  if (!visible) return null;
  const sd = Number.isFinite(external?.sd_percent) ? Math.max(0, Math.min(100, external.sd_percent)) : null;
  const title = run.stale ? "状态未知" : mustShowAir ? "请手动关闭气泵"
    : single?.stateUnknown ? "请确认停稳"
      : single?.framing ? (single.paused ? "走边框已暂停" : "正在走边框")
        : single?.workflowId ? "正在雕刻"
          : external ? "激光机实时动态" : jobs.length ? "激光任务" : "任务进度";
  const hasMultiCancelNote = !single && jobs.some((j) => j.canCancel && !j.framing);
  const footer = (
    <div className="m-run-footer">
      {note && <div role="status" id="job-progress-note">{note}</div>}
      {jobs.some(j => j.canEstop) || external ? (
        <div className="m-run-estops" id="job-progress-estop-bar">
          {jobs.map((job, i) => {
            if (!job.canEstop) return null;
            // 名字可能重复或登记过旧地址，按钮上必须同时写地址才能认准是哪台
            const which = [resolveMachineName(job.target), job.target].filter(Boolean).join(" · ") || shortTaskId(job.jobId);
            const label = single ? "只急停这台" : `急停（${which}）`;
            return (
              <Button key={job.jobId} id={`job-progress-estop-${i}`} data-estop="true"
                title={job.target ? `目标设备：${job.target}` : undefined}
                icon={<OctagonX />} onClick={() => run.estop(job)}>
                {label}
              </Button>
            );
          })}
          {external && <Button id="job-external-estop" data-estop="true" onClick={run.estopExternal}>急停这台</Button>}
        </div>
      ) : null}
    </div>
  );
  return (
    <Sheet open id="job-progress-dock" originSelector="#nav-hardware-status" className="m-run" size={single?.workflowId && !single.framing && !single.stateUnknown ? "np" : "md"}
      layer={single?.framing ? "preview" : "sheet-2"} preserveInputFocus title={title} onClose={run.hide} canClose={!mustShowAir}
      headerLeft={mustShowAir ? null : <LinkButton id="job-progress-minimize" onClick={run.hide}>收起</LinkButton>}
      headerRight={null}
      footer={note || jobs.some(j => j.canEstop) || external ? footer : null}>
      <div className="m-run-list" id="job-progress-scroll">
        {airAlerts.map((item, i) => (
          <div className="m-run-warning" key={item.jobId} id={`job-air-off-alert-${i}`} role="alert">
            <strong><Wind /> 请手动关闭气泵 · {resolveMachineName(item.target) || item.target || "设备未知"}</strong>
            <div>{item.hint}</div>
            {item.canAcknowledge ? (
              <Button variant="pri" id={`job-air-off-ack-${i}`} disabled={busy}
                onClick={() => acknowledgeAirOff(item)}>我已关闭气泵</Button>
            ) : <span>请在电脑端确认</span>}
          </div>
        ))}
        {error && <div className="m-run-warning" role="alert">状态未知，机器可能仍在运行。{error}</div>}
        {send.pollSafetyNotice && send.isJobActive && <div className="m-run-warning" role="alert">
          {send.pollSafetyNotice}
          {lostSend && <Button onClick={() => send.cancelJob(send.activeWorkflowId)}>停下来 · {shortTaskId(send.activeWorkflowId)}</Button>}
        </div>}
        {dryRunStatus?.enabled && <strong className="m-run-dry">空跑，不出光</strong>}
        {external && (
          <section id="job-external-live-card" className="m-run-card">
            <b id="job-external-live-state">{sd !== null ? `${Math.round(sd)}% · ` : ""}{external.label_zh}</b>
            {sd !== null && <ProgressBar value={sd} />}
            <div id="job-external-live-metrics">{formatLiveMachineMetrics(external)}</div>
            <div>{resolveMachineName(external.target_key) || external.target_key} {external.sd_path}</div>
            {external.busy && sd === null && <p>其他设备正在控制此激光机，仅同步实时坐标、速度与出光功率。</p>}
          </section>
        )}
        {jobs.map((job, i) => (
          <RunJob key={job.jobId || job.workflowId} view={job} index={i} work={run.workFor(job)}
            machineName={resolveMachineName(job.target)}
            autoTuneNonce={tuneRequest?.key && tuneRequest.key === (job.jobId || job.workflowId) ? tuneRequest.nonce : 0}
            state={state} compact={!single} shortId={shortTaskId(job.workflowId || job.jobId)}
            dryRun={dryRunStatus?.enabled} send={send}
            onOpenConnection={mustShowAir ? null : onOpenConnection}
            onCamera={cameraEnabled && !mustShowAir ? () => { run.hide(); onNavigate("/device/camera"); } : null}
            onTwin={mustShowAir ? null : (record) => { run.hide(); onOpenTwin(record); }}>
            {job.canAcknowledgeStop && (
              <Button id={`job-progress-ack-${i}`} disabled={busy} variant="pri" onClick={() => acknowledgeStop(job)}>
                已确认停稳
              </Button>
            )}
          </RunJob>
        ))}
        {hasMultiCancelNote && (
          <p className="m-run-shared-note">「停下来」只停对应任务，停稳后会尝试记住刻到哪，材料别挪动。</p>
        )}
        {!run.hasDetail && <p id="job-progress-ended">已结束</p>}
        {run.tracking.length > 0 && !mustShowAir && <Button onClick={() => run.setShowSend(true)}>查看发送详情</Button>}
      </div>
    </Sheet>
  );
}

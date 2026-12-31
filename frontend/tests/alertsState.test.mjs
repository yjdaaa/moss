import test from "node:test";
import assert from "node:assert/strict";
import {
  DONE_FADE_MS,
  LOOKUP_MAX_ATTEMPTS,
  MAX_VISIBLE_ALERTS,
  PUSH_WATCH_MAX_MS,
  RESTART_GRACE_MS,
  SEVERITY,
  STATUS_RETRY_BASE_MS,
  STATUS_RETRY_MAX_MS,
  TARGETS,
  UNEXPECTED_STOP_GRACE_MS,
  alertJobsFromViews,
  applyEvents,
  approvalCountFromSig,
  approvalIdsFromSig,
  armFadeTimers,
  builtinStatusNextDelay,
  classifyWorkflowOutcome,
  createAlertPollLoop,
  detectAlerts,
  detectLowDisk,
  detectVoiceCameraCapture,
  dismissAlert,
  dismissOnAction,
  emptyBuiltinStatusPoll,
  emptyMemory,
  emptyStack,
  expireAlerts,
  firmwarePushState,
  hasBusyPreparation,
  hasOpenPushes,
  isTargetGroupVisibleInFront,
  isUsableBuiltinStatus,
  nextExpiry,
  pauseFadeTimers,
  notifyBody,
  pendingDeviceIds,
  pendingJobLookups,
  planNotifications,
  readDesktopNotify,
  recordBuiltinStatusAttempt,
  recordBuiltinStatusOutcome,
  shouldFetchBuiltinStatus,
  shouldPollWhileHidden,
  syncBuiltinStatusLifecycle,
  visibleAlerts,
  voiceRunFromSystemInfo,
  windowInFront,
  writeDesktopNotify,
} from "../src/shared/alerts/alertsState.js";
import { createNotifier } from "../src/shared/alerts/alertNotifier.js";
import { jobView } from "../src/shared/job/jobProgressState.js";

const T0 = 1_000_000;

/** 把一串快照依次喂给检测器并累计到提示栈，返回最终状态，方便按“时间线”写用例。 */
function runner() {
  let memory = emptyMemory();
  let stack = emptyStack();
  const notifications = [];
  return {
    feed(snapshot, now) {
      const result = detectAlerts(memory, snapshot, now);
      memory = result.memory;
      stack = applyEvents(stack, result.events, now);
      notifications.push(...planNotifications(result.events, { enabled: true, focused: false }));
      return result.events;
    },
    get stack() {
      return stack;
    },
    get memory() {
      return memory;
    },
    dismiss(key) {
      stack = dismissAlert(stack, key);
    },
    expire(now) {
      stack = expireAlerts(stack, now);
    },
    notifications,
    keys: () => stack.items.map((item) => item.key),
  };
}

function memoryStorage(initial = {}) {
  const data = { ...initial };
  return {
    getItem: (key) => (key in data ? data[key] : null),
    setItem: (key, value) => {
      data[key] = String(value);
    },
    data,
  };
}

// ---------------------------------------------------------------------------
// a. 请求等待批准
// ---------------------------------------------------------------------------

test("approvalCountFromSig counts ids and treats non-strings as unknown", () => {
  assert.equal(approvalCountFromSig("a1,a2, a3"), 3);
  assert.equal(approvalCountFromSig(""), 0);
  assert.equal(approvalCountFromSig(null), null);
  assert.equal(approvalCountFromSig(undefined), null);
});

test("approvals: yellow sticky alert with 去批准, notifies once per new request, clears at zero", () => {
  const r = runner();
  r.feed({ approvals: 1 }, T0);
  const [item] = r.stack.items;
  assert.equal(item.key, "approvals");
  assert.equal(item.severity, SEVERITY.ACTION);
  assert.equal(item.sticky, true);
  assert.equal(item.actionLabel, "去批准");
  assert.deepEqual(item.target, TARGETS.approvals);
  assert.deepEqual(r.notifications.map((n) => [n.category, n.count]), [["approvals", 1]]);

  // 同一数量再喂：不重复通知，不重复弹
  r.feed({ approvals: 1 }, T0 + 3000);
  assert.equal(r.stack.items.length, 1);
  assert.equal(r.notifications.length, 1);

  // 来了第二个请求：数量涨了才再通知，条目仍是一条
  r.feed({ approvals: 2 }, T0 + 6000);
  assert.equal(r.stack.items.length, 1);
  assert.equal(r.stack.items[0].count, 2);
  assert.match(r.stack.items[0].title, /2 个请求/);
  assert.deepEqual(r.notifications.map((n) => n.count), [1, 2]);

  // 数量下降（批准了一个）不通知，条件解除后移除
  r.feed({ approvals: 1 }, T0 + 9000);
  assert.equal(r.notifications.length, 2);
  r.feed({ approvals: 0 }, T0 + 12_000);
  assert.deepEqual(r.keys(), []);
});

test("approvals: dismissed alert stays dismissed until resolved, but a new request re-pops it", () => {
  const r = runner();
  r.feed({ approvals: 1 }, T0);
  r.dismiss("approvals");
  assert.deepEqual(r.keys(), []);
  // 同一批请求继续存在：不再弹
  r.feed({ approvals: 1 }, T0 + 3000);
  assert.deepEqual(r.keys(), []);
  // 又来了一个新请求：重新弹出
  r.feed({ approvals: 2 }, T0 + 6000);
  assert.deepEqual(r.keys(), ["approvals"]);
  // 条件解除后再出现也要弹
  r.dismiss("approvals");
  r.feed({ approvals: 0 }, T0 + 9000);
  r.feed({ approvals: 1 }, T0 + 12_000);
  assert.deepEqual(r.keys(), ["approvals"]);
});

test("approvals: unknown count (query failed) changes nothing", () => {
  const r = runner();
  r.feed({ approvals: 1 }, T0);
  r.feed({ approvals: approvalCountFromSig(null) ?? undefined }, T0 + 3000);
  assert.deepEqual(r.keys(), ["approvals"]);
  const direct = detectAlerts(emptyMemory(), { approvals: Number.NaN }, T0);
  assert.deepEqual(direct.events, []);
});

// ---------------------------------------------------------------------------
// b / c. 雕刻异常停止与完成
// ---------------------------------------------------------------------------

test("classifyWorkflowOutcome maps only real backend terminal states", () => {
  assert.deepEqual(classifyWorkflowOutcome({ status: "completed" }), { outcome: "completed" });
  assert.deepEqual(classifyWorkflowOutcome({ status: "failed" }), { outcome: "stopped", kind: "failed" });
  assert.deepEqual(classifyWorkflowOutcome({ status: "cancelled" }), { outcome: "stopped", kind: "cancelled" });
  assert.deepEqual(classifyWorkflowOutcome({ status: "sending" }), { outcome: "running" });
  assert.deepEqual(classifyWorkflowOutcome({ status: "weird" }), { outcome: "missing" });
  assert.deepEqual(classifyWorkflowOutcome(null), { outcome: "missing" });
});

const runningJob = { jobId: "job-1", workflowId: "wf-1", framing: false, unknown: false };

test("jobs: a job leaving the list is looked up, then completed raises a green fading alert once", () => {
  const r = runner();
  r.feed({ jobs: [runningJob] }, T0);
  assert.deepEqual(r.keys(), []);
  assert.deepEqual(pendingJobLookups(r.memory), []);

  r.feed({ jobs: [] }, T0 + 3000);
  assert.deepEqual(pendingJobLookups(r.memory), ["wf-1"]);

  r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "completed" }] }, T0 + 4000);
  const [item] = r.stack.items;
  assert.equal(item.key, "job-done:wf-1");
  assert.equal(item.severity, SEVERITY.DONE);
  assert.equal(item.sticky, false);
  assert.equal(item.expiresAt, T0 + 4000 + DONE_FADE_MS);
  assert.deepEqual(pendingJobLookups(r.memory), []);
  assert.deepEqual(r.notifications.map((n) => n.category), ["job-done"]);

  // 淡出后同一任务不会再弹
  r.expire(T0 + 4000 + DONE_FADE_MS);
  assert.deepEqual(r.keys(), []);
  r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "completed" }] }, T0 + 20_000);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.notifications.length, 1);
});

test("jobs: failed and cancelled are red sticky alerts; the user can dismiss them and they do not come back", () => {
  for (const kind of ["failed", "cancelled"]) {
    const r = runner();
    r.feed({ jobs: [runningJob] }, T0);
    r.feed({ jobs: [] }, T0 + 1000);
    r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "stopped", kind }] }, T0 + 2000);
    const [item] = r.stack.items;
    assert.equal(item.key, "job-abnormal:wf-1");
    assert.equal(item.severity, SEVERITY.SAFETY, kind);
    assert.equal(item.sticky, true);
    assert.equal(item.actionLabel, "去查看");
    assert.deepEqual(r.notifications.map((n) => n.category), ["job-abnormal"]);

    r.dismiss(item.key);
    r.feed({ jobs: [] }, T0 + 5000);
    assert.deepEqual(r.keys(), []);
    assert.equal(r.notifications.length, 1);
  }
});

test("jobs: stateUnknown raises a red alert once and resolves when the job disappears without a workflow", () => {
  const r = runner();
  const unknown = { jobId: "job-2", workflowId: "", framing: true, unknown: true };
  r.feed({ jobs: [unknown] }, T0);
  assert.deepEqual(r.keys(), ["job-abnormal:job-2"]);
  r.feed({ jobs: [unknown] }, T0 + 3000);
  assert.equal(r.notifications.length, 1);
  // 走边框没有 workflow：从列表消失后不查最终状态，提示随之解除
  r.feed({ jobs: [] }, T0 + 6000);
  assert.deepEqual(r.keys(), []);
  assert.deepEqual(pendingJobLookups(r.memory), []);
});

test("jobs: framing jobs and unresolved lookups never raise alerts", () => {
  const r = runner();
  r.feed({ jobs: [{ jobId: "f-1", workflowId: "", framing: true, unknown: false }] }, T0);
  r.feed({ jobs: [] }, T0 + 1000);
  assert.deepEqual(r.keys(), []);
  assert.deepEqual(pendingJobLookups(r.memory), []);

  // 查不到最终状态就不猜：到次数上限后放弃，什么也不弹
  r.feed({ jobs: [runningJob] }, T0 + 2000);
  r.feed({ jobs: [] }, T0 + 3000);
  for (let i = 0; i < LOOKUP_MAX_ATTEMPTS; i += 1) {
    r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "missing" }] }, T0 + 4000 + i);
  }
  assert.deepEqual(pendingJobLookups(r.memory), []);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.notifications.length, 0);
});

test("jobs: a still-running lookup keeps being retried and a later completion still alerts", () => {
  const r = runner();
  r.feed({ jobs: [runningJob] }, T0);
  r.feed({ jobs: [] }, T0 + 1000);
  r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "running" }] }, T0 + 2000);
  assert.deepEqual(pendingJobLookups(r.memory), ["wf-1"]);
  r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "completed" }] }, T0 + 3000);
  assert.deepEqual(r.keys(), ["job-done:wf-1"]);
});

test("jobs: a job coming back to the list cancels the pending lookup", () => {
  const r = runner();
  r.feed({ jobs: [runningJob] }, T0);
  r.feed({ jobs: [] }, T0 + 1000);
  r.feed({ jobs: [runningJob] }, T0 + 2000);
  assert.deepEqual(pendingJobLookups(r.memory), []);
});

test("alertJobsFromViews only trusts the backend's explicit unknown state, not missing totals", () => {
  const unknownView = jobView({ job_id: "j", workflow_id: "w", state: "unknown", lines_sent: 1, total_lines: 10 });
  const noTotalView = jobView({ job_id: "k", workflow_id: "x", state: "running", lines_sent: 1 });
  const [a, b] = alertJobsFromViews([unknownView, noTotalView]);
  assert.equal(a.unknown, true);
  assert.equal(b.unknown, false);
  assert.deepEqual(alertJobsFromViews(null), []);
});

// ---------------------------------------------------------------------------
// d. 内置语音服务
// ---------------------------------------------------------------------------

test("voiceRunFromSystemInfo reads builtin running state from device_sessions", () => {
  assert.equal(voiceRunFromSystemInfo(null), null);
  assert.deepEqual(voiceRunFromSystemInfo({ mode: "builtin", device_sessions: 0 }), { mode: "builtin", running: true });
  assert.deepEqual(voiceRunFromSystemInfo({ mode: "builtin", device_sessions: null }), { mode: "builtin", running: false });
  assert.deepEqual(voiceRunFromSystemInfo({ mode: "official" }), { mode: "official", running: null });
});

const RUN = { mode: "builtin", running: true };
const STOPPED = { mode: "builtin", running: false };

function voiceSnap(run, extra = {}) {
  return { voiceRun: run, voiceSignals: { userStopSeq: 0, lifecycleAt: 0, ...(extra.signals || {}) }, ...(extra.rest || {}) };
}

test("voice: unexpected stop alerts only after the grace period, then resolves when the service is back", () => {
  const r = runner();
  r.feed(voiceSnap(RUN), T0);
  r.feed(voiceSnap(STOPPED), T0 + 3000);
  assert.deepEqual(r.keys(), []);
  r.feed(voiceSnap(STOPPED), T0 + 3000 + UNEXPECTED_STOP_GRACE_MS);
  const [item] = r.stack.items;
  assert.equal(item.key, "voice-service");
  assert.equal(item.severity, SEVERITY.ACTION);
  assert.equal(item.actionLabel, "打开小智");
  assert.deepEqual(item.target, TARGETS.voiceService);
  assert.deepEqual(r.notifications.map((n) => n.category), ["voice-stopped"]);

  // 持续停着不重复通知
  r.feed(voiceSnap(STOPPED), T0 + 60_000);
  assert.equal(r.notifications.length, 1);

  r.feed(voiceSnap(RUN), T0 + 70_000);
  assert.deepEqual(r.keys(), []);
});

test("voice: a user-initiated stop never alerts", () => {
  const r = runner();
  r.feed(voiceSnap(RUN), T0);
  // 用户点了停止（信号序号 +1），随后系统信息才显示服务不在运行
  r.feed(voiceSnap(STOPPED, { signals: { userStopSeq: 1, lifecycleAt: T0 + 1000 } }), T0 + 3000);
  r.feed(voiceSnap(STOPPED, { signals: { userStopSeq: 1, lifecycleAt: T0 + 1000 } }), T0 + 10 * 60_000);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.notifications.length, 0);
});

test("voice: stop signal arriving before the stopped snapshot still counts as user stop", () => {
  const r = runner();
  r.feed(voiceSnap(RUN), T0);
  // 先还看到“在运行”（旧快照），信号已经 +1；之后才看到停止
  r.feed(voiceSnap(RUN, { signals: { userStopSeq: 1 } }), T0 + 1000);
  r.feed(voiceSnap(STOPPED, { signals: { userStopSeq: 1 } }), T0 + 4000);
  r.feed(voiceSnap(STOPPED, { signals: { userStopSeq: 1 } }), T0 + 5 * 60_000);
  assert.deepEqual(r.keys(), []);
});

test("voice: after the user restarts, a slow restart inside the restart grace does not alert", () => {
  const r = runner();
  r.feed(voiceSnap(RUN), T0);
  const lifecycleAt = T0 + 1000;
  r.feed(voiceSnap(STOPPED, { signals: { lifecycleAt } }), T0 + 2000);
  r.feed(voiceSnap(STOPPED, { signals: { lifecycleAt } }), lifecycleAt + RESTART_GRACE_MS - 1000);
  assert.deepEqual(r.keys(), []);
  // 宽限过去仍没起来才算意外
  r.feed(voiceSnap(STOPPED, { signals: { lifecycleAt } }), lifecycleAt + RESTART_GRACE_MS + 1);
  assert.deepEqual(r.keys(), ["voice-service"]);
});

test("voice: a second unexpected stop after a user stop and restart alerts again", () => {
  const r = runner();
  r.feed(voiceSnap(RUN), T0);
  r.feed(voiceSnap(STOPPED, { signals: { userStopSeq: 1, lifecycleAt: T0 } }), T0 + 2000);
  r.feed(voiceSnap(RUN, { signals: { userStopSeq: 1, lifecycleAt: T0 } }), T0 + 100_000);
  r.feed(voiceSnap(STOPPED, { signals: { userStopSeq: 1, lifecycleAt: T0 } }), T0 + 200_000);
  r.feed(voiceSnap(STOPPED, { signals: { userStopSeq: 1, lifecycleAt: T0 } }), T0 + 200_000 + UNEXPECTED_STOP_GRACE_MS);
  assert.deepEqual(r.keys(), ["voice-service"]);
});

test("voice: never ran this session and last_error recorded means start failed", () => {
  const r = runner();
  // 还不知道有没有错误：需要去读一次内置语音状态
  r.feed(voiceSnap(STOPPED), T0);
  r.feed(voiceSnap(STOPPED), T0 + UNEXPECTED_STOP_GRACE_MS + 1);
  assert.equal(r.memory.voice.needStatus, true);
  assert.deepEqual(r.keys(), []);

  // 读到了状态，没有错误：继续等，不弹
  r.feed({ ...voiceSnap(STOPPED), builtin: { last_error: "" } }, T0 + UNEXPECTED_STOP_GRACE_MS + 2000);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.memory.voice.needStatus, false);

  // 有错误：启动失败，只弹一次
  const withError = { ...voiceSnap(STOPPED), builtin: { last_error: "端口被占用" } };
  r.feed(withError, T0 + 40_000);
  const [item] = r.stack.items;
  assert.equal(item.key, "voice-service");
  assert.equal(item.title, "内置语音服务启动失败");
  assert.equal(item.actionLabel, "打开小智");
  assert.equal(item.detail, "请打开小智查看原因。");
  assert.deepEqual(item.target, TARGETS.voiceService);
  assert.deepEqual(r.notifications.map((n) => n.category), ["voice-start-failed"]);
  r.feed(withError, T0 + 50_000);
  assert.equal(r.notifications.length, 1);
});

test("voice: non-builtin modes are ignored and clear an old alert", () => {
  const r = runner();
  r.feed(voiceSnap(RUN), T0);
  r.feed(voiceSnap(STOPPED), T0 + 1000);
  r.feed(voiceSnap(STOPPED), T0 + 1000 + UNEXPECTED_STOP_GRACE_MS);
  assert.deepEqual(r.keys(), ["voice-service"]);
  r.feed(voiceSnap({ mode: "official", running: null }), T0 + 100_000);
  assert.deepEqual(r.keys(), []);
});

// ---------------------------------------------------------------------------
// e. 长时间准备
// ---------------------------------------------------------------------------

test("preparations: clone done is green, clone failed is yellow, both go to the managed-clone group", () => {
  const r = runner();
  r.feed({ cloneEvents: [{ outcome: "done" }] }, T0);
  r.feed({ cloneEvents: [{ outcome: "failed" }] }, T0 + 1000);
  const [failed, done] = r.stack.items; // 黄色排在绿色前面
  assert.equal(failed.severity, SEVERITY.ACTION);
  assert.equal(failed.sticky, true);
  assert.equal(done.severity, SEVERITY.DONE);
  assert.equal(done.sticky, false);
  assert.deepEqual(done.target, TARGETS.voiceClone);
  assert.deepEqual(r.notifications.map((n) => n.category), ["prep-done", "prep-failed"]);
  // 取消不会走到这里（voiceApi 不发信号）；没有 outcome 的事件被忽略
  const none = detectAlerts(emptyMemory(), { cloneEvents: [{ outcome: "cancelled" }] }, T0);
  assert.deepEqual(none.events, []);
});

function modelStatus(models, laya) {
  return { local: { models, laya_setup: laya ? { state: laya } : undefined } };
}

test("preparations: model download alerts only on the busy to finished edge, never for cancel or pre-existing models", () => {
  const r = runner();
  // 一开始就装好的模型不提示
  r.feed({ builtin: modelStatus([{ id: "m1", label: "模型一", installed: true, progress: { state: "idle" } }]) }, T0);
  assert.deepEqual(r.keys(), []);

  r.feed({ builtin: modelStatus([{ id: "m2", label: "模型二", installed: false, progress: { state: "downloading" } }]) }, T0 + 1000);
  assert.equal(hasBusyPreparation(modelStatus([{ id: "m2", progress: { state: "downloading" } }])), true);
  assert.deepEqual(r.keys(), []);

  r.feed({ builtin: modelStatus([{ id: "m2", label: "模型二", installed: true, progress: { state: "idle" } }]) }, T0 + 2000);
  const [done] = r.stack.items;
  assert.equal(done.severity, SEVERITY.DONE);
  assert.equal(done.title, "本地模型已下载完成");
  assert.deepEqual(done.target, TARGETS.voiceModels);

  // 同一状态再喂：不重复
  r.feed({ builtin: modelStatus([{ id: "m2", label: "模型二", installed: true, progress: { state: "idle" } }]) }, T0 + 3000);
  assert.equal(r.notifications.length, 1);

  // 取消不提示
  const c = runner();
  c.feed({ builtin: modelStatus([{ id: "m3", installed: false, progress: { state: "downloading" } }]) }, T0);
  c.feed({ builtin: modelStatus([{ id: "m3", installed: false, progress: { state: "cancelled" } }]) }, T0 + 1000);
  assert.deepEqual(c.keys(), []);
  assert.equal(c.notifications.length, 0);

  // 失败：黄色粘住
  const f = runner();
  f.feed({ builtin: modelStatus([{ id: "m4", installed: false, progress: { state: "verifying" } }]) }, T0);
  f.feed({ builtin: modelStatus([{ id: "m4", installed: false, progress: { state: "failed" } }]) }, T0 + 1000);
  assert.equal(f.stack.items[0].severity, SEVERITY.ACTION);
  assert.deepEqual(f.notifications.map((n) => n.category), ["prep-failed"]);
});

test("preparations: Laya runtime setup alerts when running ends in done or failed", () => {
  const done = runner();
  done.feed({ builtin: modelStatus([], "running") }, T0);
  assert.equal(hasBusyPreparation(modelStatus([], "running")), true);
  done.feed({ builtin: modelStatus([], "done") }, T0 + 1000);
  assert.equal(done.stack.items[0].severity, SEVERITY.DONE);
  done.feed({ builtin: modelStatus([], "done") }, T0 + 2000);
  assert.equal(done.notifications.length, 1);

  const failed = runner();
  failed.feed({ builtin: modelStatus([], "running") }, T0);
  failed.feed({ builtin: modelStatus([], "failed") }, T0 + 1000);
  assert.equal(failed.stack.items[0].severity, SEVERITY.ACTION);

  // 本来就是 done（不是这次会话里看到它在跑）不提示
  const old = runner();
  old.feed({ builtin: modelStatus([], "done") }, T0);
  assert.deepEqual(old.keys(), []);
});

// ---------------------------------------------------------------------------
// f. 新设备请求接入：只发系统通知，不弹应用内提示
// ---------------------------------------------------------------------------

test("device access: notification only, once per new pending device, no in-app alert", () => {
  const status = (ids) => ({ devices: ids.map((id) => ({ device_id: id, status: "pending" })) });
  assert.deepEqual(pendingDeviceIds({ devices: [{ device_id: "a" }, { device_id: "b", status: "allowed" }] }), ["a"]);
  assert.equal(pendingDeviceIds({}), null);

  const r = runner();
  r.feed({ builtin: status(["d1"]) }, T0);
  assert.deepEqual(r.keys(), []);
  assert.deepEqual(r.notifications.map((n) => [n.category, n.count]), [["device-access", 1]]);

  r.feed({ builtin: status(["d1"]) }, T0 + 3000);
  assert.equal(r.notifications.length, 1);

  r.feed({ builtin: status(["d1", "d2", "d3"]) }, T0 + 6000);
  assert.deepEqual(r.notifications.map((n) => n.count), [1, 2]);

  // 允许或拒绝后又来一台新的，还会再通知
  r.feed({ builtin: status([]) }, T0 + 9000);
  r.feed({ builtin: status(["d1"]) }, T0 + 12_000);
  assert.equal(r.notifications.length, 3);
});

// ---------------------------------------------------------------------------
// g. 磁盘不足
// ---------------------------------------------------------------------------

test("low disk: yellow alert once per occurrence with 去清理, resolves and re-alerts on a new occurrence", () => {
  const r = runner();
  r.feed({ builtin: { process_trace_low_disk: false } }, T0);
  assert.deepEqual(r.keys(), []);
  r.feed({ builtin: { process_trace_low_disk: true } }, T0 + 1000);
  const [item] = r.stack.items;
  assert.equal(item.key, "low-disk");
  assert.equal(item.actionLabel, "去清理");
  assert.deepEqual(item.target, TARGETS.voiceRecords);
  assert.equal(item.target.target, "voice-live-debug");

  r.feed({ builtin: { process_trace_low_disk: true } }, T0 + 4000);
  assert.equal(r.notifications.length, 1);

  r.feed({ builtin: { process_trace_low_disk: false } }, T0 + 7000);
  assert.deepEqual(r.keys(), []);
  r.feed({ builtin: { process_trace_low_disk: true } }, T0 + 10_000);
  assert.deepEqual(r.keys(), ["low-disk"]);
  assert.equal(r.notifications.length, 2);

  // 字段缺失（旧后端）不当成“空间恢复”也不当成“不足”
  assert.deepEqual(detectLowDisk(emptyMemory(), undefined, T0), []);

  // 未进入语音中心时由 /api/system/info 的 lowDisk 驱动顶栏预警；一旦传入 builtin 则以 builtin.process_trace_low_disk 为准
  const wb = runner();
  wb.feed({ lowDisk: true }, T0 + 20_000);
  assert.deepEqual(wb.keys(), ["low-disk"]);
  wb.feed({ lowDisk: false, builtin: { process_trace_low_disk: true } }, T0 + 21_000);
  assert.deepEqual(wb.keys(), ["low-disk"]);
  wb.feed({ builtin: { process_trace_low_disk: false } }, T0 + 22_000);
  assert.deepEqual(wb.keys(), []);
});

// ---------------------------------------------------------------------------
// h. 固件 / 唤醒词推送
// ---------------------------------------------------------------------------

const NOW_SEC = 10_000;

test("firmwarePushState separates reported, still-open, lapsed and ignored offers", () => {
  assert.equal(firmwarePushState({ device_report_status: "reported", expires_at: 0 }, NOW_SEC), "reported");
  assert.equal(firmwarePushState({ expires_at: NOW_SEC + 60 }, NOW_SEC), "open");
  assert.equal(firmwarePushState({ expires_at: NOW_SEC - 1, download_status: "downloading" }, NOW_SEC), "lapsed");
  assert.equal(firmwarePushState({ expires_at: NOW_SEC - 1, download_status: "never" }, NOW_SEC), "ignored");
});

test("firmware push: reports a result only for offers seen waiting this session", () => {
  const r = runner();
  // 旧账：一开始就已经上报 / 已过期的记录不提示
  r.feed({ firmware: [{ delivery_id: "old", device_report_status: "reported", expires_at: 0 }], nowSec: NOW_SEC }, T0);
  assert.deepEqual(r.keys(), []);
  assert.equal(hasOpenPushes(r.memory), false);

  r.feed({ firmware: [{ delivery_id: "f1", expires_at: NOW_SEC + 600 }], nowSec: NOW_SEC }, T0 + 1000);
  assert.equal(hasOpenPushes(r.memory), true);
  assert.deepEqual(r.keys(), []);

  r.feed({ firmware: [{ delivery_id: "f1", device_report_status: "reported", expires_at: NOW_SEC + 600 }], nowSec: NOW_SEC + 5 }, T0 + 2000);
  assert.equal(r.stack.items[0].severity, SEVERITY.DONE);
  assert.deepEqual(r.notifications.map((n) => n.category), ["push-done"]);
  assert.equal(hasOpenPushes(r.memory), false);

  r.feed({ firmware: [{ delivery_id: "f1", device_report_status: "reported", expires_at: NOW_SEC + 600 }], nowSec: NOW_SEC + 10 }, T0 + 3000);
  assert.equal(r.notifications.length, 1);
});

test("firmware push: an offer that was downloading but never reported becomes a yellow alert; never-started is ignored", () => {
  const lapsed = runner();
  lapsed.feed({ firmware: [{ delivery_id: "f2", expires_at: NOW_SEC + 10, download_status: "downloading" }], nowSec: NOW_SEC }, T0);
  lapsed.feed({ firmware: [{ delivery_id: "f2", expires_at: NOW_SEC + 10, download_status: "downloading" }], nowSec: NOW_SEC + 20 }, T0 + 1000);
  assert.equal(lapsed.stack.items[0].severity, SEVERITY.ACTION);
  assert.deepEqual(lapsed.notifications.map((n) => n.category), ["push-failed"]);

  const ignored = runner();
  ignored.feed({ firmware: [{ delivery_id: "f3", expires_at: NOW_SEC + 10 }], nowSec: NOW_SEC }, T0);
  ignored.feed({ firmware: [{ delivery_id: "f3", expires_at: NOW_SEC + 10, download_status: "never" }], nowSec: NOW_SEC + 20 }, T0 + 1000);
  assert.deepEqual(ignored.keys(), []);
  assert.equal(ignored.notifications.length, 0);
});

test("wake-word push: results come from screen_pack_state only for devices pushed this session", () => {
  const r = runner();
  // 没推过的设备，状态变化不提示
  r.feed({ wake: [{ device_id: "d9", screen_pack_state: "ready" }] }, T0);
  assert.deepEqual(r.keys(), []);

  r.feed({ wakePushed: ["d1", "d2"] }, T0 + 1000);
  assert.equal(hasOpenPushes(r.memory), true);
  r.feed({ wake: [{ device_id: "d1", screen_pack_state: "pending_download" }, { device_id: "d2", screen_pack_state: "pending_download" }] }, T0 + 2000);
  assert.deepEqual(r.keys(), []);

  r.feed({ wake: [{ device_id: "d1", screen_pack_state: "ready" }, { device_id: "d2", screen_pack_state: "download_expired" }] }, T0 + 3000);
  assert.deepEqual(r.notifications.map((n) => n.category).sort(), ["push-done", "push-failed"]);
  assert.equal(hasOpenPushes(r.memory), false);

  r.feed({ wake: [{ device_id: "d1", screen_pack_state: "ready" }] }, T0 + 4000);
  assert.equal(r.notifications.length, 2);
});

test("wake-word push: a pushed device that never shows up is dropped after the watch window", () => {
  const r = runner();
  r.feed({ wakePushed: ["ghost"] }, T0);
  r.feed({ wake: [] }, T0 + 1000);
  assert.equal(hasOpenPushes(r.memory), true);
  r.feed({ wake: [] }, T0 + PUSH_WATCH_MAX_MS + 1000);
  assert.equal(hasOpenPushes(r.memory), false);
  assert.deepEqual(r.keys(), []);
});

// ---------------------------------------------------------------------------
// 提示栈
// ---------------------------------------------------------------------------

test("stack: severity ordering, red first, then yellow, then green", () => {
  const r = runner();
  r.feed({ approvals: 1 }, T0);
  r.feed({ cloneEvents: [{ outcome: "done" }] }, T0 + 1);
  r.feed({ jobs: [{ jobId: "j", workflowId: "", framing: true, unknown: true }] }, T0 + 2);
  assert.deepEqual(r.stack.items.map((item) => item.severity), [SEVERITY.SAFETY, SEVERITY.ACTION, SEVERITY.DONE]);
});

test("stack: done alerts fade at their expiry and nextExpiry points at the earliest one", () => {
  const r = runner();
  r.feed({ cloneEvents: [{ outcome: "done" }] }, T0);
  r.feed({ cloneEvents: [{ outcome: "done" }] }, T0 + 2000);
  assert.equal(nextExpiry(r.stack), T0 + DONE_FADE_MS);
  r.expire(T0 + DONE_FADE_MS);
  assert.equal(r.stack.items.length, 1);
  r.expire(T0 + 2000 + DONE_FADE_MS);
  assert.equal(r.stack.items.length, 0);
  assert.equal(nextExpiry(r.stack), null);
});

test("stack: sticky alerts never fade by themselves", () => {
  const r = runner();
  r.feed({ approvals: 1 }, T0);
  r.expire(T0 + 24 * 3600 * 1000);
  assert.deepEqual(r.keys(), ["approvals"]);
  assert.equal(nextExpiry(r.stack), null);
});

test("visibleAlerts hides keys owned by another open UI and folds the overflow", () => {
  let stack = emptyStack();
  const events = [];
  for (let i = 0; i < MAX_VISIBLE_ALERTS + 2; i += 1) {
    events.push({
      type: "raise",
      alert: { key: `k${i}`, category: "x", severity: SEVERITY.ACTION, sticky: true, title: `t${i}`, raisedAt: T0 + i },
      notify: null,
      reopen: false,
    });
  }
  stack = applyEvents(stack, events, T0);
  const view = visibleAlerts(stack);
  assert.equal(view.shown.length, MAX_VISIBLE_ALERTS);
  assert.equal(view.more, 2);

  const hidden = visibleAlerts(stack, { hideKeys: ["k0", "k1"] });
  assert.equal(hidden.more, 0);
  assert.equal(hidden.shown.length, MAX_VISIBLE_ALERTS);
});

test("detectAlerts does not mutate the memory it is given", () => {
  const memory = emptyMemory();
  const frozen = JSON.stringify(memory);
  detectAlerts(memory, { approvals: 3, jobs: [runningJob] }, T0);
  assert.equal(JSON.stringify(memory), frozen);
});

// ---------------------------------------------------------------------------
// 系统通知计划与偏好
// ---------------------------------------------------------------------------

test("planNotifications: nothing when the toggle is off or the window is in front", () => {
  const { events } = detectAlerts(emptyMemory(), { approvals: 2 }, T0);
  assert.equal(planNotifications(events, { enabled: false, focused: false }).length, 0);
  assert.equal(planNotifications(events, { enabled: true, focused: true }).length, 0);
  assert.deepEqual(
    planNotifications(events, { enabled: true, focused: false }).map((n) => [n.category, n.count]),
    [["approvals", 2]],
  );
});

test("planNotifications: merges the same category in one batch and carries only category, count and target", () => {
  const events = [
    { type: "raise", notify: { category: "device-access", count: 1, target: TARGETS.voiceDevices } },
    { type: "raise", notify: { category: "device-access", count: 3, target: TARGETS.voiceDevices } },
    { type: "resolve", key: "x" },
  ];
  const plan = planNotifications(events);
  assert.equal(plan.length, 1);
  assert.deepEqual(Object.keys(plan[0]).sort(), ["category", "count", "target"]);
  assert.equal(plan[0].count, 3);
});

test("notification text carries only the category and a count, never content", () => {
  assert.equal(notifyBody("approvals", 3), "有 3 个请求等待批准");
  assert.equal(notifyBody("device-access", 0), "有 1 台新设备请求接入");
  assert.equal(notifyBody("approvals", 5000), "有 99 个请求等待批准");
  assert.equal(notifyBody("not-a-category"), "");
  // 每一类通知文字都是短而固定的
  for (const category of ["job-abnormal", "job-done", "voice-stopped", "voice-start-failed", "prep-done", "prep-failed", "low-disk", "push-done", "push-failed"]) {
    const body = notifyBody(category);
    assert.ok(body.length > 0 && body.length <= 24, `${category}: ${body}`);
  }
});

test("desktop notification preference defaults on and persists", () => {
  assert.equal(readDesktopNotify(memoryStorage()), true);
  const storage = memoryStorage();
  writeDesktopNotify(false, storage);
  assert.equal(storage.data.moss_desktop_notify, "0");
  assert.equal(readDesktopNotify(storage), false);
  writeDesktopNotify(true, storage);
  assert.equal(readDesktopNotify(storage), true);
  // 存储读不出来时按默认开启
  const broken = {
    getItem() {
      throw new Error("denied");
    },
    setItem() {
      throw new Error("denied");
    },
  };
  assert.equal(readDesktopNotify(broken), true);
  assert.doesNotThrow(() => writeDesktopNotify(false, broken));
});

test("windowInFront needs both visibility and focus, and defaults to in front when unknown", () => {
  assert.equal(windowInFront({ visibilityState: "visible", hasFocus: () => true }), true);
  assert.equal(windowInFront({ visibilityState: "hidden", hasFocus: () => true }), false);
  assert.equal(windowInFront({ visibilityState: "visible", hasFocus: () => false }), false);
  assert.equal(windowInFront(null), true);
});

// ---------------------------------------------------------------------------
// 复审修复（2026-12-05）
// ---------------------------------------------------------------------------

// 后端 finish_active_send_job 把每次取消 / 失败都以同一个编号转进“状态未知”列表，且不带 workflow_id
const uncertainJob = { jobId: "wf-1", workflowId: "", framing: false, unknown: true };

test("jobs: an ordinary cancel moves the job to the unknown list; a read-only status lookup picks the cancelled wording without a second notification", () => {
  for (const [kind, title] of [
    ["cancelled", "雕刻被急停或取消"],
    ["failed", "雕刻异常停止"],
  ]) {
    const r = runner();
    r.feed({ jobs: [runningJob] }, T0);
    r.feed({ jobs: [uncertainJob] }, T0 + 1000);
    // 马上就弹红卡（先用“状态未知”口径），并排上一次只读状态查询；workflowId 没有被清空
    assert.equal(r.stack.items[0].key, "job-abnormal:wf-1");
    assert.equal(r.stack.items[0].title, "雕刻任务状态未知");
    assert.deepEqual(pendingJobLookups(r.memory), ["wf-1"]);
    assert.equal(r.memory.jobs.seen["wf-1"].workflowId, "wf-1");
    assert.equal(r.notifications.length, 1);

    r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "stopped", kind }] }, T0 + 2000);
    assert.equal(r.stack.items.length, 1, kind);
    assert.equal(r.stack.items[0].title, title, kind);
    assert.equal(r.stack.items[0].severity, SEVERITY.SAFETY);
    assert.match(r.stack.items[0].detail, /到设备旁/);
    assert.deepEqual(pendingJobLookups(r.memory), []);
    assert.equal(r.notifications.length, 1, "同一次停止只发一条系统通知");

    // 任务还留在未知列表里：不会再弹、不会再查、不会再通知
    r.feed({ jobs: [uncertainJob] }, T0 + 4000);
    assert.equal(r.stack.items[0].title, title);
    assert.deepEqual(pendingJobLookups(r.memory), []);
    assert.equal(r.notifications.length, 1);
  }
});

test("jobs: an unknown job stays 状态未知 unless the lookup says cancelled or failed (running, completed, missing prove nothing)", () => {
  for (const outcome of ["running", "completed", "missing"]) {
    const r = runner();
    r.feed({ jobs: [uncertainJob] }, T0);
    r.feed({ outcomes: [{ workflowId: "wf-1", outcome }] }, T0 + 1000);
    assert.equal(r.stack.items.length, 1, outcome);
    assert.equal(r.stack.items[0].title, "雕刻任务状态未知", outcome);
    assert.deepEqual(r.keys(), ["job-abnormal:wf-1"], outcome);
    assert.equal(r.notifications.length, 1, outcome);
  }
  // 一直查不到：到次数上限后放弃，红卡保持“状态未知”
  const r = runner();
  r.feed({ jobs: [uncertainJob] }, T0);
  for (let i = 0; i < LOOKUP_MAX_ATTEMPTS; i += 1) {
    r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "missing" }] }, T0 + 1000 + i);
  }
  assert.deepEqual(pendingJobLookups(r.memory), []);
  assert.equal(r.stack.items[0].title, "雕刻任务状态未知");
  r.feed({ jobs: [uncertainJob] }, T0 + 20_000);
  assert.deepEqual(pendingJobLookups(r.memory), [], "不会因为任务还在未知列表里又重新开始查");
});

test("jobs: a dismissed unknown card is not reopened when the lookup later reports the cancelled wording", () => {
  const r = runner();
  r.feed({ jobs: [uncertainJob] }, T0);
  r.dismiss("job-abnormal:wf-1");
  r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "stopped", kind: "cancelled" }] }, T0 + 1000);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.notifications.length, 1);
});

test("jobs: an unknown framing job has no workflow record and is never looked up", () => {
  const r = runner();
  r.feed({ jobs: [{ jobId: "framing-1", workflowId: "", framing: true, unknown: true }] }, T0);
  assert.deepEqual(pendingJobLookups(r.memory), []);
  assert.equal(r.stack.items[0].title, "雕刻任务状态未知");
});

test("jobs: once the user confirms the stop and the unknown entry leaves the list, the card is resolved without chasing the workflow", () => {
  const r = runner();
  r.feed({ jobs: [runningJob] }, T0);
  r.feed({ jobs: [uncertainJob] }, T0 + 1000);
  r.feed({ jobs: [] }, T0 + 5000);
  assert.deepEqual(r.keys(), []);
  assert.deepEqual(pendingJobLookups(r.memory), []);
  assert.equal(r.notifications.length, 1);
});

test("jobs: after a resume (same id back to running) the stale red card is cleared and the next stop alerts again", () => {
  for (const upgrade of [false, true]) {
    const r = runner();
    r.feed({ jobs: [runningJob] }, T0);
    r.feed({ jobs: [uncertainJob] }, T0 + 1000);
    if (upgrade) r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "stopped", kind: "cancelled" }] }, T0 + 1500);
    assert.deepEqual(r.keys(), ["job-abnormal:wf-1"]);

    // 继续沿用同一个 workflow_id：列表从未知直接回到运行中
    r.feed({ jobs: [runningJob] }, T0 + 3000);
    assert.deepEqual(r.keys(), [], `upgrade=${upgrade}`);
    assert.deepEqual(pendingJobLookups(r.memory), []);

    // 第二次停止要重新提示和通知
    r.feed({ jobs: [uncertainJob] }, T0 + 6000);
    assert.deepEqual(r.keys(), ["job-abnormal:wf-1"], `upgrade=${upgrade}`);
    assert.equal(r.notifications.length, 2, `upgrade=${upgrade}`);
  }
});

test("jobs: a dismissed stop does not suppress the stop after a resume", () => {
  const r = runner();
  r.feed({ jobs: [uncertainJob] }, T0);
  r.dismiss("job-abnormal:wf-1");
  r.feed({ jobs: [runningJob] }, T0 + 1000);
  r.feed({ jobs: [uncertainJob] }, T0 + 2000);
  assert.deepEqual(r.keys(), ["job-abnormal:wf-1"]);
  assert.equal(r.notifications.length, 2);
});

test("approvalIdsFromSig dedupes ids and treats non-strings as unknown", () => {
  assert.deepEqual(approvalIdsFromSig("a1, a2,a1,,"), ["a1", "a2"]);
  assert.deepEqual(approvalIdsFromSig(""), []);
  assert.equal(approvalIdsFromSig(null), null);
});

test("approvals by id: one request leaving while another arrives within a poll still reopens and notifies", () => {
  const r = runner();
  r.feed({ approvalIds: ["a1"] }, T0);
  assert.equal(r.notifications.length, 1);
  r.dismiss("approvals");
  r.feed({ approvalIds: ["a1"] }, T0 + 3000);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.notifications.length, 1);

  // 数量没变（1 → 1），但编号换了
  r.feed({ approvalIds: ["a2"] }, T0 + 6000);
  assert.deepEqual(r.keys(), ["approvals"]);
  assert.equal(r.stack.items[0].count, 1);
  assert.equal(r.notifications.length, 2);
});

test("approvals by id: shrinking or repeating the same ids never notifies; unknown (null) changes nothing", () => {
  const r = runner();
  r.feed({ approvalIds: ["a1", "a2"] }, T0);
  r.feed({ approvalIds: ["a1", "a2"] }, T0 + 3000);
  r.feed({ approvalIds: ["a2"] }, T0 + 6000);
  assert.equal(r.notifications.length, 1);
  assert.equal(r.stack.items[0].count, 1);
  r.feed({ approvalIds: null }, T0 + 9000);
  assert.deepEqual(r.keys(), ["approvals"]);
  r.feed({ approvalIds: [] }, T0 + 12_000);
  assert.deepEqual(r.keys(), []);
  // 解除后同一个编号再出现，算新的一次
  r.feed({ approvalIds: ["a2"] }, T0 + 15_000);
  assert.deepEqual(r.keys(), ["approvals"]);
  assert.equal(r.notifications.length, 2);
});

test("voice: once last_error was read in this stop, needStatus stays false until a running/stopped transition or a lifecycle signal", () => {
  const r = runner();
  const late = T0 + UNEXPECTED_STOP_GRACE_MS + 1;
  r.feed(voiceSnap(STOPPED), T0);
  r.feed(voiceSnap(STOPPED), late);
  assert.equal(r.memory.voice.needStatus, true);
  r.feed({ ...voiceSnap(STOPPED), builtin: { last_error: "" } }, late + 1000);
  assert.equal(r.memory.voice.needStatus, false);

  // 之后每轮系统信息都不带内置状态：不能再翻回 true（否则每 3 秒请求一次）
  for (let i = 1; i <= 5; i += 1) {
    r.feed(voiceSnap(STOPPED), late + 1000 + i * 3000);
    assert.equal(r.memory.voice.needStatus, false, `poll ${i}`);
  }
});

test("voice: a lifecycle signal (start / restart / save settings) allows one more status read", () => {
  const r = runner();
  const late = T0 + UNEXPECTED_STOP_GRACE_MS + 1;
  r.feed(voiceSnap(STOPPED), T0);
  r.feed({ ...voiceSnap(STOPPED), builtin: { last_error: "" } }, late);
  assert.equal(r.memory.voice.needStatus, false);
  r.feed(voiceSnap(STOPPED), late + 3000);
  assert.equal(r.memory.voice.needStatus, false);

  const lifecycleAt = late + 5000;
  const after = lifecycleAt + RESTART_GRACE_MS + 1;
  r.feed(voiceSnap(STOPPED, { signals: { lifecycleAt } }), after);
  assert.equal(r.memory.voice.needStatus, true);
  r.feed({ ...voiceSnap(STOPPED, { signals: { lifecycleAt } }), builtin: { last_error: "" } }, after + 1000);
  r.feed(voiceSnap(STOPPED, { signals: { lifecycleAt } }), after + 4000);
  assert.equal(r.memory.voice.needStatus, false);
});

test("voice: a stop that was never running re-reads status after running then stopping again", () => {
  const r = runner();
  const late = T0 + UNEXPECTED_STOP_GRACE_MS + 1;
  r.feed(voiceSnap(STOPPED), T0);
  r.feed({ ...voiceSnap(STOPPED), builtin: { last_error: "" } }, late);
  assert.equal(r.memory.voice.statusRead, true);
  r.feed(voiceSnap(RUN), late + 1000);
  assert.equal(r.memory.voice.statusRead, false);
});

test("firmware push: a user cancel stops watching that delivery and the resulting expiry is not a failure", () => {
  const r = runner();
  const row = { delivery_id: "f9", expires_at: NOW_SEC + 600, download_status: "downloading" };
  r.feed({ firmware: [row], nowSec: NOW_SEC }, T0);
  assert.equal(hasOpenPushes(r.memory), true);

  r.feed({ firmwareCancelled: ["f9"] }, T0 + 500);
  assert.equal(hasOpenPushes(r.memory), false);

  // 后端取消把 expires_at 设为当下，下载状态还停在 downloading
  r.feed({ firmware: [{ ...row, expires_at: NOW_SEC + 5 }], nowSec: NOW_SEC + 5 }, T0 + 1000);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.notifications.length, 0);
  assert.equal(hasOpenPushes(r.memory), false);

  // 其他没取消的推送照旧会提示
  r.feed({ firmware: [{ delivery_id: "f10", expires_at: NOW_SEC + 10, download_status: "downloading" }], nowSec: NOW_SEC }, T0 + 2000);
  r.feed({ firmware: [{ delivery_id: "f10", expires_at: NOW_SEC + 10, download_status: "downloading" }], nowSec: NOW_SEC + 30 }, T0 + 3000);
  assert.deepEqual(r.notifications.map((n) => n.category), ["push-failed"]);
});

test("firmware push: a cancel signal that arrives before the row was ever seen still suppresses the false failure", () => {
  const r = runner();
  r.feed({ firmwareCancelled: ["f11"] }, T0);
  r.feed({ firmware: [{ delivery_id: "f11", expires_at: NOW_SEC - 1, download_status: "downloading" }], nowSec: NOW_SEC }, T0 + 1000);
  assert.deepEqual(r.keys(), []);
});

test("stack: a done alert that arrives while the window is hidden gets its full fade time only after the user returns", () => {
  let stack = emptyStack();
  const { events } = detectAlerts(emptyMemory(), { cloneEvents: [{ outcome: "done" }] }, T0);
  stack = applyEvents(stack, events, T0, { visible: false });
  assert.equal(stack.items.length, 1);
  assert.equal(nextExpiry(stack), null);
  // 隐藏很久也不会淡出
  assert.equal(expireAlerts(stack, T0 + 10 * 60_000).items.length, 1);

  const back = T0 + 10 * 60_000;
  stack = armFadeTimers(stack, back);
  assert.equal(nextExpiry(stack), back + DONE_FADE_MS);
  assert.equal(expireAlerts(stack, back + DONE_FADE_MS - 1).items.length, 1);
  assert.equal(expireAlerts(stack, back + DONE_FADE_MS).items.length, 0);
});

test("stack: hiding the window pauses a running fade timer and keeps the remaining time; sticky alerts are untouched", () => {
  let stack = emptyStack();
  const { events: doneEvents } = detectAlerts(emptyMemory(), { cloneEvents: [{ outcome: "done" }] }, T0);
  const { events: stickyEvents } = detectAlerts(emptyMemory(), { approvals: 1 }, T0);
  stack = applyEvents(stack, [...doneEvents, ...stickyEvents], T0);
  assert.equal(nextExpiry(stack), T0 + DONE_FADE_MS);

  stack = pauseFadeTimers(stack, T0 + 3000);
  assert.equal(nextExpiry(stack), null);
  assert.equal(expireAlerts(stack, T0 + 60_000).items.length, 2);
  stack = armFadeTimers(stack, T0 + 60_000);
  assert.equal(nextExpiry(stack), T0 + 60_000 + (DONE_FADE_MS - 3000));
  const sticky = stack.items.find((item) => item.sticky);
  assert.equal(sticky.expiresAt, undefined);
  // 没有可暂停 / 可重新计时的就原样返回
  assert.equal(pauseFadeTimers(emptyStack(), T0).items.length, 0);
});

test("shouldPollWhileHidden needs a hidden window, the desktop-notify toggle on, and a notifier that is not noop", () => {
  assert.equal(shouldPollWhileHidden({ hidden: true, notifyEnabled: true, notifierKind: "tauri" }), true);
  assert.equal(shouldPollWhileHidden({ hidden: true, notifyEnabled: true, notifierKind: "web" }), true);
  assert.equal(shouldPollWhileHidden({ hidden: true, notifyEnabled: false, notifierKind: "tauri" }), false);
  assert.equal(shouldPollWhileHidden({ hidden: true, notifyEnabled: true, notifierKind: "noop" }), false);
  assert.equal(shouldPollWhileHidden({ hidden: true, notifyEnabled: true }), false);
  assert.equal(shouldPollWhileHidden({ hidden: false, notifyEnabled: true, notifierKind: "tauri" }), false);
});

// ---------------------------------------------------------------------------
// 第二轮审查修复：轮询调度、通知降级、固件取消回滚与语音状态退避
// ---------------------------------------------------------------------------

test("pollLoop: visibility change while running sets rerun instead of spawning a parallel loop, and clears prior timers", async () => {
  const scheduled = [];
  const cleared = [];
  let nextId = 1;
  const activeTimers = new Map();
  let delayValue = 20_000;
  let releaseTick = null;
  let inFlight = 0;
  let maxInFlight = 0;
  let ticks = 0;

  const loop = createAlertPollLoop({
    tick: async () => {
      ticks += 1;
      inFlight += 1;
      maxInFlight = Math.max(maxInFlight, inFlight);
      await new Promise((resolve) => {
        releaseTick = resolve;
      });
      inFlight -= 1;
    },
    nextDelay: () => delayValue,
    setTimer: (fn, delay) => {
      const id = nextId++;
      activeTimers.set(id, { fn, delay });
      scheduled.push({ id, delay });
      return id;
    },
    clearTimer: (id) => {
      activeTimers.delete(id);
      cleared.push(id);
    },
  });

  loop.wake();
  assert.equal(activeTimers.size, 1);
  const firstTimer = [...activeTimers.values()][0];
  const firstRun = firstTimer.fn();
  assert.equal(loop.state.running, true);
  assert.equal(activeTimers.size, 0, "进入 run 时已清掉旧定时器");

  // tick 尚未完成时连续触发可见性切换和 wake：不得新开定时器，只记 rerun
  loop.rescheduleNow();
  loop.rescheduleNow();
  loop.wake();
  assert.equal(activeTimers.size, 0, "运行中不得并发排第二个定时器");
  assert.equal(loop.state.rerun, true);

  releaseTick();
  await firstRun;
  assert.equal(maxInFlight, 1);
  assert.equal(ticks, 1);
  assert.equal(activeTimers.size, 1, "finally 只排一个重跑定时器");
  assert.equal([...activeTimers.values()][0].delay, 0, "因为运行中收到 rescheduleNow，立即以 0ms 重跑");

  // 正常完成一轮（期间只有 wake，没有 rescheduleNow）：按 nextDelay 排期，不会死循环 0ms
  const secondRun = [...activeTimers.values()][0].fn();
  loop.wake();
  releaseTick();
  await secondRun;
  assert.equal(activeTimers.size, 1);
  assert.equal([...activeTimers.values()][0].delay, 20_000);

  // 空闲等待期间 rescheduleNow 会先 clearTimeout 再重排；卸载 stop 会清掉挂起定时器
  const pendingId = [...activeTimers.keys()][0];
  loop.rescheduleNow();
  assert.ok(cleared.includes(pendingId), "重排前先 clearTimeout");
  assert.equal(activeTimers.size, 1);
  loop.stop();
  assert.equal(activeTimers.size, 0, "stop 清空所有定时器");
});

test("createNotifier: Android unsupported and browser denied permissions downgrade kind to noop", async () => {
  let invokeCalls = 0;
  const android = createNotifier({
    win: {
      __TAURI__: {
        core: {
          invoke: async () => {
            invokeCalls += 1;
            return { shown: false, reason: "unsupported" };
          },
        },
      },
    },
  });
  assert.equal(android.kind, "tauri");
  assert.equal(await android.notify({ category: "approvals", count: 1 }), false);
  assert.equal(android.kind, "noop", "收到 unsupported 后记住并视为 noop");
  assert.equal(shouldPollWhileHidden({ hidden: true, notifyEnabled: true, notifierKind: android.kind }), false);
  assert.equal(await android.notify({ category: "approvals", count: 2 }), false);
  assert.equal(invokeCalls, 1, "已确认为 unsupported 后不再发 IPC");

  const desktopFocused = createNotifier({
    win: { __TAURI__: { core: { invoke: async () => ({ shown: false, reason: "focused" }) } } },
  });
  await desktopFocused.notify({ category: "approvals", count: 1 });
  assert.equal(desktopFocused.kind, "tauri", "桌面端仅因窗口在前台未显示时不降级");

  function DeniedNotification() {}
  DeniedNotification.permission = "denied";
  const deniedWeb = createNotifier({ win: {}, WebNotification: DeniedNotification });
  assert.equal(deniedWeb.kind, "noop", "浏览器权限已 denied 时直接视为 noop");
  assert.equal(shouldPollWhileHidden({ hidden: true, notifyEnabled: true, notifierKind: deniedWeb.kind }), false);

  function PromptDeniedNotification() {}
  PromptDeniedNotification.permission = "default";
  PromptDeniedNotification.requestPermission = async () => "denied";
  const promptDenied = createNotifier({ win: {}, WebNotification: PromptDeniedNotification });
  assert.equal(promptDenied.kind, "web");
  assert.equal(await promptDenied.notify({ category: "job-done", count: 1 }), false);
  assert.equal(promptDenied.kind, "noop", "询问后被拒绝也降为 noop");
});

test("firmware push: failed cancel (firmwareUncancelled) restores tracking so completion and timeout still alert", () => {
  // 场景 1：取消返回 409（设备刚好升级完成），撤回取消后下一轮上报仍弹“推送已完成”
  const doneCase = runner();
  doneCase.feed({ firmware: [{ delivery_id: "f20", expires_at: NOW_SEC + 600 }], nowSec: NOW_SEC }, T0);
  assert.equal(hasOpenPushes(doneCase.memory), true);
  doneCase.feed({ firmwareCancelled: ["f20"] }, T0 + 100);
  assert.equal(hasOpenPushes(doneCase.memory), false);
  doneCase.feed({ firmwareUncancelled: ["f20"] }, T0 + 200);
  assert.equal(hasOpenPushes(doneCase.memory), true);
  doneCase.feed({ firmware: [{ delivery_id: "f20", device_report_status: "reported", expires_at: NOW_SEC + 600 }], nowSec: NOW_SEC + 1 }, T0 + 1000);
  assert.deepEqual(doneCase.notifications.map((n) => n.category), ["push-done"]);

  // 场景 2：取消失败后推送仍在下载并最终超时未上报，仍弹“没有确认结果”
  const lapsedCase = runner();
  lapsedCase.feed({ firmware: [{ delivery_id: "f21", expires_at: NOW_SEC + 10, download_status: "downloading" }], nowSec: NOW_SEC }, T0);
  lapsedCase.feed({ firmwareCancelled: ["f21"] }, T0 + 100);
  lapsedCase.feed({ firmwareUncancelled: ["f21"] }, T0 + 200);
  lapsedCase.feed({ firmware: [{ delivery_id: "f21", expires_at: NOW_SEC + 10, download_status: "downloading" }], nowSec: NOW_SEC + 20 }, T0 + 2000);
  assert.deepEqual(lapsedCase.notifications.map((n) => n.category), ["push-failed"]);
});

test("builtinStatusPoll: throws, error payloads, or missing devices/sessions back off from 30s up to 5m and reset on lifecycle/success", () => {
  assert.equal(isUsableBuiltinStatus(null), false);
  assert.equal(isUsableBuiltinStatus({ error: "stopped" }), false);
  assert.equal(isUsableBuiltinStatus({ running: false }), false, "无 devices 和 sessions 时不会触发广播置位 statusRead");
  assert.equal(isUsableBuiltinStatus({ running: false, devices: [] }), true);

  const poll = emptyBuiltinStatusPoll();
  assert.equal(shouldFetchBuiltinStatus(poll, T0, 2500), true);

  recordBuiltinStatusAttempt(poll, T0);
  assert.equal(poll.attemptedAt, T0);
  recordBuiltinStatusOutcome(poll, false, T0 + 50);
  assert.equal(poll.failures, 1);
  assert.equal(poll.retryAt, T0 + 50 + STATUS_RETRY_BASE_MS);
  assert.equal(shouldFetchBuiltinStatus(poll, T0 + 3000, 2500), false, "退避期内不再每 3 秒请求");
  assert.equal(builtinStatusNextDelay(poll, T0 + 3050, 3000), STATUS_RETRY_BASE_MS - 3000);

  // 连续失败指数退避并封顶 STATUS_RETRY_MAX_MS
  recordBuiltinStatusOutcome(poll, false, T0 + 40_000);
  assert.equal(poll.retryAt, T0 + 40_000 + STATUS_RETRY_BASE_MS * 2);
  for (let i = 0; i < 6; i += 1) recordBuiltinStatusOutcome(poll, false, T0 + 100_000);
  assert.equal(poll.retryAt, T0 + 100_000 + STATUS_RETRY_MAX_MS);

  // 用户启动 / 重启 / 保存设置触发的生命周期信号立即解除退避
  syncBuiltinStatusLifecycle(poll, T0 + 120_000);
  assert.equal(poll.failures, 0);
  assert.equal(poll.retryAt, 0);
  assert.equal(shouldFetchBuiltinStatus(poll, T0 + 120_000, 2500), true);

  // 成功后记住新鲜时间，短时间内复用广播不重拉
  recordBuiltinStatusOutcome(poll, true, T0 + 121_000);
  assert.equal(shouldFetchBuiltinStatus(poll, T0 + 122_000, 2500), false);
  assert.equal(shouldFetchBuiltinStatus(poll, T0 + 124_000, 2500), true);
});

test("F5: state.seen remembers job source target so unknown cards and notifications use /draw or /material-lab from the start", () => {
  // 1. 创作画板任务（包含经过对位/反馈派生的 wf-* 编号，通过 drawWorkflowId 或 job.target 识别）
  const views = [
    jobView({ job_id: "draw-wf-1", workflow_id: "draw-wf-1", state: "running", lines_sent: 5, total_lines: 20 }),
    jobView({ job_id: "wf-reg-9", workflow_id: "wf-reg-9", state: "running", lines_sent: 3, total_lines: 10 }),
    jobView({ job_id: "cal-101", workflow_id: "cal-101", state: "running", lines_sent: 2, total_lines: 8 }),
  ];
  const mapped = alertJobsFromViews(views, { drawWorkflowId: "wf-reg-9" });
  assert.deepEqual(mapped.map((item) => item.target), [TARGETS.draw, TARGETS.draw, TARGETS.materialLab]);

  // 2. 运行中记入 state.seen 后，转入“状态未知”（不带 workflow_id、不带 target）时立即使用原来源目标，通知也是同一目标
  for (const [running, uncertain, expectedTarget] of [
    [mapped[0], { jobId: "draw-wf-1", workflowId: "", framing: false, unknown: true }, TARGETS.draw],
    [mapped[1], { jobId: "wf-reg-9", workflowId: "", framing: false, unknown: true }, TARGETS.draw],
    [mapped[2], { jobId: "cal-101", workflowId: "", framing: false, unknown: true }, TARGETS.materialLab],
  ]) {
    const r = runner();
    r.feed({ jobs: [running] }, T0);
    assert.deepEqual(r.memory.jobs.seen[running.jobId].target, expectedTarget);

    r.feed({ jobs: [uncertain] }, T0 + 1000);
    assert.equal(r.stack.items[0].title, "雕刻任务状态未知");
    assert.deepEqual(r.stack.items[0].target, expectedTarget, `${running.jobId} 未知卡首发即指向正确页面`);
    assert.equal(r.notifications.length, 1);
    assert.deepEqual(r.notifications[0].target, expectedTarget, `${running.jobId} 系统通知首发即指向正确页面`);

    // 即使只读查询返回 running / missing（真断线未知，不改口径），目标仍保持原页面，不会退回工作台
    r.feed({ outcomes: [{ workflowId: running.jobId, outcome: "running" }] }, T0 + 2000);
    assert.deepEqual(r.stack.items[0].target, expectedTarget);

    // 查到 cancelled 时原地改文案，目标仍保持原页面
    r.feed({ outcomes: [{ workflowId: running.jobId, outcome: "stopped", kind: "cancelled" }] }, T0 + 3000);
    assert.equal(r.stack.items[0].title, "雕刻被急停或取消");
    assert.deepEqual(r.stack.items[0].target, expectedTarget);
  }
});

test("one-shot prep/push failures dedupe by slot, reopen on a fresh failure, and auto-resolve on retry or success", () => {
  // 1. 本机声音克隆：连续失败不叠罗汉；手动关掉后再次失败仍会提示；开始重试或成功后自动清掉旧黄卡
  const clone = runner();
  clone.feed({ cloneEvents: [{ outcome: "failed" }] }, T0);
  clone.feed({ cloneEvents: [{ outcome: "failed" }] }, T0 + 1000);
  assert.deepEqual(clone.keys(), ["prep-failed:clone"]);
  clone.dismiss("prep-failed:clone");
  assert.deepEqual(clone.keys(), []);
  clone.feed({ cloneEvents: [{ outcome: "failed" }] }, T0 + 2000);
  assert.deepEqual(clone.keys(), ["prep-failed:clone"]);
  clone.feed({ cloneEvents: [{ outcome: "started" }] }, T0 + 3000);
  assert.deepEqual(clone.keys(), [], "点击重新准备时立即收起上一次失败横幅");
  clone.feed({ cloneEvents: [{ outcome: "failed" }] }, T0 + 4000);
  assert.deepEqual(clone.keys(), ["prep-failed:clone"]);
  clone.feed({ cloneEvents: [{ outcome: "done" }] }, T0 + 5000);
  assert.deepEqual(clone.stack.items.map((item) => item.category), ["prep-done"], "准备成功时清掉旧失败横幅");

  // 2. 本地模型下载：并发另一个模型完成不会误消仍处于 failed 的模型提示，重试该失败模型或装好后立即自动解除
  const models = runner();
  models.feed(
    {
      builtin: modelStatus([
        { id: "m1", label: "模型一", installed: false, progress: { state: "downloading" } },
        { id: "m2", label: "模型二", installed: false, progress: { state: "downloading" } },
      ]),
    },
    T0,
  );
  models.feed(
    {
      builtin: modelStatus([
        { id: "m1", label: "模型一", installed: false, progress: { state: "failed" } },
        { id: "m2", label: "模型二", installed: false, progress: { state: "downloading" } },
      ]),
    },
    T0 + 1000,
  );
  assert.deepEqual(models.keys(), ["prep-failed:models"]);
  models.feed(
    {
      builtin: modelStatus([
        { id: "m1", label: "模型一", installed: false, progress: { state: "failed" } },
        { id: "m2", label: "模型二", installed: true, progress: { state: "idle" } },
      ]),
    },
    T0 + 2000,
  );
  assert.ok(models.keys().includes("prep-failed:models"), "m1 仍处于 failed 时不因 m2 完成误消");
  models.feed(
    {
      builtin: modelStatus([
        { id: "m1", label: "模型一", installed: false, progress: { state: "downloading" } },
        { id: "m2", label: "模型二", installed: true, progress: { state: "idle" } },
      ]),
    },
    T0 + 3000,
  );
  assert.ok(!models.keys().includes("prep-failed:models"), "重新下载失败模型时立即清掉旧失败提示");

  // 3. Laya 环境与设备推送：重试、删除（cancelled）或环境已就绪自动解除旧失败提示；多设备/跨类型推送混跑不互相误消
  const laya = runner();
  laya.feed({ builtin: modelStatus([], "running") }, T0);
  laya.feed({ builtin: modelStatus([], "failed") }, T0 + 1000);
  assert.deepEqual(laya.keys(), ["prep-failed:laya"]);
  laya.feed({ builtin: modelStatus([], "cancelled") }, T0 + 1500);
  assert.deepEqual(laya.keys(), [], "删除模型把 Laya 置为 cancelled 时自动解除旧失败提示");
  laya.feed({ builtin: modelStatus([], "running") }, T0 + 2000);
  laya.feed({ builtin: modelStatus([], "failed") }, T0 + 2500);
  assert.deepEqual(laya.keys(), ["prep-failed:laya"]);
  laya.feed({ builtin: { local: { models: [], laya_setup: { state: "failed" }, laya_env: { ready: true } } } }, T0 + 3000);
  assert.deepEqual(laya.keys(), [], "Laya 环境变为就绪时自动解除旧失败提示");

  const push = runner();
  push.feed(
    {
      wakePushed: ["d1", "d2"],
      firmware: [{ delivery_id: "fw-1", device_id: "d1", expires_at: NOW_SEC + 600 }],
      nowSec: NOW_SEC,
    },
    T0,
  );
  push.feed({ wake: [{ device_id: "d1", screen_pack_state: "download_expired" }, { device_id: "d2", screen_pack_state: "pending_download" }] }, T0 + 1000);
  assert.deepEqual(push.keys(), ["push-failed"]);
  // d2 唤醒词完成、d3 新推唤醒词、甚至同台 d1 的固件推送完成，都不得误消 d1 尚未重推的唤醒词失败提示
  push.feed(
    {
      wake: [{ device_id: "d2", screen_pack_state: "ready" }],
      wakePushed: ["d3"],
      firmware: [{ delivery_id: "fw-1", device_id: "d1", device_report_status: "reported", expires_at: NOW_SEC + 600 }],
      nowSec: NOW_SEC + 5,
    },
    T0 + 2000,
  );
  assert.ok(push.keys().includes("push-failed"), "异设备或跨类型推送完成不得误消 d1 唤醒词未确认提示");
  push.feed({ wakePushed: ["d1"] }, T0 + 3000);
  assert.ok(!push.keys().includes("push-failed"), "对同一台 d1 重新发起唤醒词推送时立即清掉未确认提示");

  // 固件推送同样按设备隔离，firmwareOffered 立即解除对应设备的固件未确认提示
  const fwPush = runner();
  fwPush.feed({ firmware: [{ delivery_id: "fw-a", device_id: "d1", expires_at: NOW_SEC + 10, download_status: "downloading" }], nowSec: NOW_SEC }, T0);
  fwPush.feed({ firmware: [{ delivery_id: "fw-a", device_id: "d1", expires_at: NOW_SEC + 10, download_status: "downloading" }], nowSec: NOW_SEC + 20 }, T0 + 1000);
  assert.deepEqual(fwPush.keys(), ["push-failed"]);
  fwPush.feed({ firmwareOffered: ["d2"] }, T0 + 1500);
  assert.deepEqual(fwPush.keys(), ["push-failed"], "给另一台 d2 推固件不消 d1 的固件未确认提示");
  fwPush.feed({ firmwareOffered: ["d1"] }, T0 + 2000);
  assert.deepEqual(fwPush.keys(), [], "给同一台 d1 重新发起固件推送立即解除");
});

test("jobs: starting a new engraving job clears historical cancelled/failed banners, but never clears unknown safety alerts", () => {
  const r = runner();
  r.feed({ jobs: [runningJob] }, T0);
  r.feed({ jobs: [] }, T0 + 1000);
  r.feed({ outcomes: [{ workflowId: "wf-1", outcome: "stopped", kind: "cancelled" }] }, T0 + 2000);
  assert.deepEqual(r.keys(), ["job-abnormal:wf-1"]);

  // 走边框不算正式开刻新任务：旧红卡保留
  r.feed({ jobs: [{ jobId: "f-1", workflowId: "", framing: true, unknown: false }] }, T0 + 3000);
  assert.deepEqual(r.keys(), ["job-abnormal:wf-1"]);

  // 同时存在一个真未知任务 u-1，且新雕刻任务 wf-2 已正式启动：wf-1 历史取消卡自动退场，u-1 未知安全红卡严格保留
  r.feed(
    {
      jobs: [
        { jobId: "u-1", workflowId: "", framing: false, unknown: true },
        { jobId: "job-2", workflowId: "wf-2", framing: false, unknown: false },
      ],
    },
    T0 + 4000,
  );
  assert.deepEqual(r.keys(), ["job-abnormal:u-1"]);
});

test("dismissOnAction and isTargetGroupVisibleInFront distinguish one-shot jump notices from live sticky hazards", () => {
  assert.equal(dismissOnAction({ severity: SEVERITY.DONE, category: "job-done" }), true);
  assert.equal(dismissOnAction({ severity: SEVERITY.ACTION, category: "prep-failed" }), true);
  assert.equal(dismissOnAction({ severity: SEVERITY.ACTION, category: "push-failed" }), true);
  assert.equal(dismissOnAction({ severity: SEVERITY.SAFETY, category: "job-abnormal" }), false);
  assert.equal(dismissOnAction({ severity: SEVERITY.ACTION, category: "approvals" }), false);
  assert.equal(dismissOnAction({ severity: SEVERITY.ACTION, category: "voice-service" }), false);
  assert.equal(dismissOnAction({ severity: SEVERITY.ACTION, category: "low-disk" }), false);

  const makeEnv = ({ pathname = "/device/voice/clone", visible = true, focused = true, open = true, top = 160, bottom = 520 } = {}) => ({
    win: { location: { pathname }, innerHeight: 900 },
    doc: {
      visibilityState: visible ? "visible" : "hidden",
      hasFocus: () => focused,
      getElementById: (id) =>
        id === "voice-group-managed-clone"
          ? {
              querySelector: (sel) => sel === "[aria-expanded]" && { getAttribute: () => String(open) },
              getBoundingClientRect: () => ({ top, bottom, height: Math.max(0, bottom - top) }),
            }
          : null,
    },
  });

  assert.equal(isTargetGroupVisibleInFront(TARGETS.voiceClone, makeEnv()), true);
  assert.equal(isTargetGroupVisibleInFront(TARGETS.voiceClone, makeEnv({ pathname: "/device/voice" })), false);
  assert.equal(isTargetGroupVisibleInFront(TARGETS.voiceClone, makeEnv({ pathname: "/device/voice/model" })), false);
  assert.equal(TARGETS.camera.path, "/device/camera");
  assert.equal(isTargetGroupVisibleInFront(TARGETS.voiceClone, makeEnv({ pathname: "/" })), false);
  assert.equal(isTargetGroupVisibleInFront(TARGETS.voiceClone, makeEnv({ focused: false })), false);
  assert.equal(isTargetGroupVisibleInFront(TARGETS.voiceClone, makeEnv({ open: false })), false);
  assert.equal(isTargetGroupVisibleInFront(TARGETS.voiceClone, makeEnv({ top: -500, bottom: 20 })), false);
});

test("n235 voice-camera: baseline first read, notifies with TARGETS.camera on increment, resets baseline on restart", () => {
  const r = runner();
  // 1) 首次读到非负计数只建基线，不翻旧账、不弹历史通知也不堆应用内横幅
  r.feed({ builtin: { host_capture_count: 5 } }, T0);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.notifications.length, 0);
  assert.equal(r.memory.voiceCamera.count, 5);

  // 2) 未变化不通知
  r.feed({ builtin: { host_capture_count: 5 } }, T0 + 2000);
  assert.deepEqual(r.keys(), []);
  assert.equal(r.notifications.length, 0);

  // 3) 计数递增发出纯系统通知 voice-camera，点击目标指向 TARGETS.camera
  r.feed({ builtin: { host_capture_count: 6 } }, T0 + 4000);
  assert.deepEqual(r.keys(), [], "voice-camera 只发系统通知，不堆应用内粘性横幅");
  assert.deepEqual(r.notifications, [{ category: "voice-camera", count: 1, target: TARGETS.camera }]);

  // 4) 再次递增（即使一次跳多张）再发一条通知
  r.feed({ builtin: { host_capture_count: 8 } }, T0 + 6000);
  assert.equal(r.notifications.length, 2);
  assert.deepEqual(r.notifications[1], { category: "voice-camera", count: 1, target: TARGETS.camera });

  // 5) 服务重启归零（数值变小）：重设基线不误报，归零后新拍才重新通知
  r.feed({ builtin: { host_capture_count: 0 } }, T0 + 8000);
  assert.equal(r.memory.voiceCamera.count, 0);
  assert.equal(r.notifications.length, 2);
  r.feed({ builtin: { host_capture_count: 1 } }, T0 + 10_000);
  assert.equal(r.notifications.length, 3);
  assert.deepEqual(r.notifications[2], { category: "voice-camera", count: 1, target: TARGETS.camera });

  // 6) 非法/缺省字段忽略不破坏基线
  assert.deepEqual(detectVoiceCameraCapture(emptyMemory(), -1), []);
  assert.deepEqual(detectVoiceCameraCapture(emptyMemory(), Number.NaN), []);
  assert.deepEqual(detectVoiceCameraCapture(emptyMemory(), 1.5), []);
  assert.deepEqual(detectVoiceCameraCapture(emptyMemory(), "2"), []);
  assert.equal(notifyBody("voice-camera", 1), "已按语音指令用摄像头拍了一张");
});

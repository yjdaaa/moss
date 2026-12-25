// 全局醒目提示与系统通知的纯逻辑（融合技术书 r89，2026-12-05）。
//
// 只做展示和导航：这里没有任何网络请求、设备写入或“批准 / 开始 / 停止”的动作。
// 检测函数按“上一次的记忆 + 这一次的快照 → 事件”设计，重复喂同一份快照不会重复弹；
// 提示栈的归约函数负责去重、粘性、淡出与“同一件事不弹两次”。
//
// 颜色分级：红 = 安全（safety），黄 = 需要处理（action），绿 = 完成（done）。
// 需要处理的提示粘住，直到条件消失或用户点关闭；完成类几秒后淡出。
// 通知文字只写类别和数量，不含对话原文、密钥、文件名、审批细节（桌面端正文由 Rust 的 notify.rs 按类别拼，下面的文字是浏览器回退，两边由测试对齐）。

export const SEVERITY = Object.freeze({ SAFETY: "safety", ACTION: "action", DONE: "done" });

/** 完成类提示的停留时间。 */
export const DONE_FADE_MS = 8000;
/** 屏幕上同时最多展开的条数，其余折叠成一行“另有 N 条”。 */
export const MAX_VISIBLE_ALERTS = 4;
/** 记住已经弹过的完成类提示键，防止同一件事再弹。 */
export const SEEN_LIMIT = 200;
/** 内置语音服务连续不在运行多久才算“意外停止”。 */
export const UNEXPECTED_STOP_GRACE_MS = 12_000;
/** 用户启动 / 重启 / 保存语音设置后，多久内服务暂时不在运行不提示（重启要加载模型）。 */
export const RESTART_GRACE_MS = 45_000;
/** 已从运行列表消失的任务，最多查几次它的最终状态。 */
export const LOOKUP_MAX_ATTEMPTS = 8;
/** 设备推送等了多久还没结果就不再等（唤醒词 / 画风包链接 30 分钟失效，固件 24 小时）。 */
export const PUSH_WATCH_MAX_MS = 40 * 60 * 1000;
/** 内置语音状态读取失败后的初始退避与最大退避时长，避免服务停止或报错期间每 3 秒反复请求。 */
export const STATUS_RETRY_BASE_MS = 30_000;
export const STATUS_RETRY_MAX_MS = 5 * 60_000;

const DESKTOP_NOTIFY_KEY = "moss_desktop_notify";
export const ALERT_PREFS_EVENT = "moss:alert-prefs";

/** 导航目标：只是“去哪个界面”，不带数据。 */
export const TARGETS = Object.freeze({
  approvals: Object.freeze({ kind: "approvals" }),
  workbench: Object.freeze({ kind: "path", path: "/" }),
  draw: Object.freeze({ kind: "path", path: "/draw" }),
  materialLab: Object.freeze({ kind: "path", path: "/material-lab" }),
  camera: Object.freeze({ kind: "path", path: "/device/camera" }),
  voiceService: Object.freeze({ kind: "voice", tab: "service", group: "builtin-service" }),
  voiceClone: Object.freeze({ kind: "voice", tab: "models", group: "managed-clone" }),
  voiceModels: Object.freeze({ kind: "voice", tab: "models", group: "local-models" }),
  voiceDevices: Object.freeze({ kind: "voice", tab: "devices", group: "builtin-devices" }),
  voiceRecords: Object.freeze({ kind: "voice", tab: "records", group: "live-debug-traces", target: "voice-live-debug" }),
});

/** 系统通知类别的默认点击跳转目标（事件自带 `notify.target` 时优先使用事件目标）。 */
export const NOTIFY_TARGETS = Object.freeze({
  "approvals": TARGETS.approvals,
  "job-abnormal": TARGETS.workbench,
  "job-done": TARGETS.workbench,
  "voice-stopped": TARGETS.voiceService,
  "voice-start-failed": TARGETS.voiceService,
  "prep-done": TARGETS.voiceModels,
  "prep-failed": TARGETS.voiceModels,
  "device-access": TARGETS.voiceDevices,
  "low-disk": TARGETS.voiceRecords,
  "push-done": TARGETS.voiceDevices,
  "push-failed": TARGETS.voiceDevices,
  "voice-camera": TARGETS.camera,
});

export function notifyTarget(category) {
  return NOTIFY_TARGETS[category] ?? null;
}

/**
 * 系统通知的类别与正文（浏览器回退用；桌面端同一份文字在 `apps/desktop/src-tauri/src/notify.rs`）。
 * 只写类别和数量。
 */
export const NOTIFY_TEXT = Object.freeze({
  "approvals": (count) => `有 ${count} 个请求等待批准`,
  "job-abnormal": () => "雕刻异常停止，请到设备旁检查",
  "job-done": () => "雕刻已完成",
  "voice-stopped": () => "内置语音服务已停止",
  "voice-start-failed": () => "内置语音服务启动失败",
  "prep-done": () => "后台准备已完成",
  "prep-failed": () => "后台准备失败",
  "device-access": (count) => `有 ${count} 台新设备请求接入`,
  "low-disk": () => "磁盘空间不足，已暂停保存录音",
  "push-done": () => "设备推送已完成",
  "push-failed": () => "设备推送没有确认结果",
  "voice-camera": () => "已按语音指令用摄像头拍了一张",
});

export function notifyBody(category, count = 1) {
  const make = NOTIFY_TEXT[category];
  if (typeof make !== "function") return "";
  const n = Math.min(99, Math.max(1, Math.floor(Number(count)) || 1));
  return make(n);
}

// ---------------------------------------------------------------------------
// 偏好：「桌面通知」总开关，默认开启。
// 只存在本机浏览器存储里：它只决定“前端要不要请求系统通知”，后端不读它，
// 与“窗口关闭行为”“隐藏顶栏胶囊”等界面偏好同一类（foldState.js），所以不进后端 settings.json。
// ---------------------------------------------------------------------------

export function readDesktopNotify(storage = globalThis.localStorage) {
  try {
    const value = storage?.getItem(DESKTOP_NOTIFY_KEY);
    return !(value === "0" || value === "false");
  } catch {
    return true;
  }
}

export function writeDesktopNotify(on, storage = globalThis.localStorage) {
  try {
    storage?.setItem(DESKTOP_NOTIFY_KEY, on ? "1" : "0");
  } catch {
    // 存储不可用时只影响下次打开的默认值（默认开启）
  }
  globalThis.dispatchEvent?.(new CustomEvent(ALERT_PREFS_EVENT));
}

/** 窗口此刻是否在用户眼前：可见且有焦点才算。拿不到文档信息时按“在前台”处理，宁可少发。 */
export function windowInFront(doc = globalThis.document) {
  if (!doc) return true;
  const visible = doc.visibilityState ? doc.visibilityState === "visible" : !doc.hidden;
  const focused = typeof doc.hasFocus === "function" ? doc.hasFocus() : true;
  return Boolean(visible && focused);
}

/**
 * 点击提示上的跳转按钮后是否自动收起该条提示：
 * - 完成类（绿色）一律收起；
 * - 一次性后台结果失败类（`prep-failed` / `push-failed`）以把人带去目标分组查看原因为目的，跳过去即收起；
 * - 持续性安全与待办状态（`job-abnormal`、`approvals`、`voice-service`、`low-disk`）只导航不收起，须等条件真正解除或手动关闭（r93）。
 */
export function dismissOnAction(item) {
  if (!item || typeof item !== "object") return false;
  return (
    item.severity === SEVERITY.DONE ||
    item.category === "prep-failed" ||
    item.category === "push-failed"
  );
}

/**
 * 用户此刻是否正停留在目标语音中心分组且该分组处于展开可见状态：
 * 用于抑制“人正盯着本机声音克隆 / 本地模型卡片看就地红字报错，头顶又重复砸一条去语音中心横幅”。
 */
export function isTargetGroupVisibleInFront(target, { doc = globalThis.document, win = globalThis.window } = {}) {
  if (!target || target.kind !== "voice" || !target.group) return false;
  if (!doc || !win || !windowInFront(doc)) return false;
  const pathname = win.location?.pathname || "";
  if (pathname !== "/voice" && pathname !== "/device/voice" && !pathname.startsWith("/device/voice/")) return false;
  const groupEl = doc.getElementById?.(`voice-group-${target.group}`);
  if (!groupEl || !groupEl.classList?.contains?.("open")) return false;
  const rect = groupEl.getBoundingClientRect?.();
  if (!rect || rect.height <= 0) return false;
  const vh = Number(win.innerHeight) || 0;
  return vh > 0 ? rect.bottom > 72 && rect.top < vh - 40 : true;
}

// ---------------------------------------------------------------------------
// 记忆与事件
// ---------------------------------------------------------------------------

/** 检测记忆：纯 JSON，可克隆、可序列化。 */
export function emptyMemory() {
  return {
    seq: 0,
    approvals: { notified: 0, ids: [] },
    // abnormal[key]：红色提示当前的口径（"unknown" | "cancelled" | "failed"）；
    // listUnknown[key]：这条红色提示是任务列表里的 state:"unknown" 引起的（任务还在列表里，没有“消失”过）
    jobs: { seen: {}, lookups: {}, abnormal: {}, listUnknown: {} },
    voice: {
      wasRunning: false,
      userStopSeq: 0,
      userStopped: false,
      stoppedSince: null,
      alerted: false,
      failedMessage: "",
      needStatus: false,
      // 这一段“没在运行”里已经读到过内置语音状态（last_error）；读过就不再反复请求，直到运行 / 停止切换或有生命周期信号
      statusRead: false,
      statusLifecycleAt: 0,
    },
    models: { busy: {}, failed: {}, laya: "" },
    devices: { pending: [] },
    voiceCamera: { count: null },
    lowDisk: false,
    airOff: { ids: [] },
    push: { firmware: {}, wake: {}, cancelled: {}, failed: {} },
  };
}

function cloneMemory(memory) {
  return JSON.parse(JSON.stringify(memory));
}

function makeAlert({ key, category, severity, title, detail = "", count = null, actionLabel, target, now }) {
  return {
    key,
    category,
    severity,
    title,
    detail,
    count,
    sticky: severity !== SEVERITY.DONE,
    actionLabel,
    target,
    raisedAt: now,
  };
}

function nextSeq(memory) {
  memory.seq += 1;
  return memory.seq;
}

function raise(alert, { notify = null, reopen = false } = {}) {
  return { type: "raise", alert, notify, reopen };
}

function resolve(key) {
  return { type: "resolve", key };
}

// ---------------------------------------------------------------------------
// a. 有请求等待批准（雕刻发送、家居动作、严格模式本机 Agent）
// 数据：`/api/system/info` 的 `pending_approval_sig`（待批准编号逗号串）；按编号判断有没有新请求，数量 = 编号个数。
// ---------------------------------------------------------------------------

/** `pending_approval_sig` → 数量；null / 非字符串表示未知（后端查询出错或非桌面主窗口），返回 null。 */
export function approvalCountFromSig(sig) {
  if (typeof sig !== "string") return null;
  const ids = sig.split(",").map((item) => item.trim()).filter(Boolean);
  return ids.length;
}

/** `pending_approval_sig` → 去重后的待批准编号；null / 非字符串表示未知，返回 null。 */
export function approvalIdsFromSig(sig) {
  if (typeof sig !== "string") return null;
  return [...new Set(sig.split(",").map((item) => item.trim()).filter(Boolean))];
}

/**
 * @param {object} memory
 * @param {number | string[] | null} input 待批准编号数组（按编号判断是否有新的一个）；只有数量时退回按数量判断
 */
export function detectApprovals(memory, input, now) {
  const ids = Array.isArray(input) ? [...new Set(input.filter((id) => typeof id === "string" && id))] : null;
  const count = ids ? ids.length : input;
  if (!Number.isFinite(count) || count < 0) return [];
  const state = memory.approvals;
  if (count === 0) {
    state.notified = 0;
    state.ids = [];
    return [resolve("approvals")];
  }
  let rose;
  if (ids) {
    // 一轮里走了一个又来了一个，数量不变但编号变了：照样是新请求
    const known = new Set(state.ids || []);
    rose = ids.some((id) => !known.has(id));
    state.ids = ids;
  } else {
    rose = count > state.notified;
    state.ids = [];
  }
  state.notified = count;
  const alert = makeAlert({
    key: "approvals",
    category: "approvals",
    severity: SEVERITY.ACTION,
    title: `有 ${count} 个请求等待批准`,
    detail: "批准前请核对内容；这里不会代你批准。",
    count,
    actionLabel: "去批准",
    target: TARGETS.approvals,
    now,
  });
  // 有新请求到来才再次弹出并通知；没有新的只更新数字
  return [raise(alert, { reopen: rose, notify: rose ? { category: "approvals", count, target: TARGETS.approvals } : null })];
}

// ---------------------------------------------------------------------------
// b / c. 雕刻异常停止 / 雕刻完成
// 数据：`/api/jobs/stop-targets` 的运行中任务（经 `jobsView`）；任务从列表消失后查一次它的 workflow 状态。
// 后端真实终态只有 `completed` / `failed` / `cancelled`；运行中任务另有 `state: "unknown"`（连接异常，结果未知）。
// ---------------------------------------------------------------------------

/** workflow（或标定矩阵）状态载荷 → 最终结果。仍在发送返回 running，读不到返回 missing。 */
export function classifyWorkflowOutcome(result) {
  const raw = result && typeof result === "object" ? result.status : "";
  const status = typeof raw === "string" ? raw.trim().toLowerCase() : "";
  if (status === "completed") return { outcome: "completed" };
  if (status === "failed") return { outcome: "stopped", kind: "failed" };
  if (status === "cancelled" || status === "canceled") return { outcome: "stopped", kind: "cancelled" };
  if (["sending", "running", "pending", "queued", "preparing"].includes(status)) return { outcome: "running" };
  return { outcome: "missing" };
}

function isAlertTarget(value) {
  return Boolean(value && typeof value === "object" && typeof value.kind === "string");
}

/** 按任务编号前缀推断默认来源页面：标定矩阵回材料实验室，画板预览回创作画板，其余回工作台。 */
export function jobTargetFromId(id) {
  const text = typeof id === "string" ? id.trim() : "";
  if (text.startsWith("cal-")) return TARGETS.materialLab;
  if (text.startsWith("draw-")) return TARGETS.draw;
  return TARGETS.workbench;
}

function abnormalAlert(key, kind, now, target = TARGETS.workbench) {
  const unknown = kind === "unknown";
  return makeAlert({
    key: `job-abnormal:${key}`,
    category: "job-abnormal",
    severity: SEVERITY.SAFETY,
    title: unknown ? "雕刻任务状态未知" : kind === "cancelled" ? "雕刻被急停或取消" : "雕刻异常停止",
    detail: unknown
      ? "连接可能中断，机器可能仍在运行。请到设备旁确认，必要时按实体急停。"
      : "报警、断线、急停都会这样。请到设备旁检查，确认安全后再继续。",
    actionLabel: "去查看",
    target: isAlertTarget(target) ? target : TARGETS.workbench,
    now,
  });
}

/** 任务浮层的视图（`jobsView`）→ 检测输入；只认后端明确报告的“状态未知”，没有百分比不算异常。 */
export function alertJobsFromViews(views, { drawWorkflowId = "" } = {}) {
  const drawId = typeof drawWorkflowId === "string" ? drawWorkflowId.trim() : "";
  return (Array.isArray(views) ? views : []).map((view) => {
    const jobId = view?.jobId || "";
    const workflowId = view?.workflowId || "";
    const target = isAlertTarget(view?.target)
      ? view.target
      : drawId && (jobId === drawId || workflowId === drawId)
        ? TARGETS.draw
        : jobTargetFromId(workflowId || jobId);
    return {
      jobId,
      workflowId,
      framing: Boolean(view?.framing),
      unknown: view?.stateUnknown === true,
      target,
    };
  });
}

function resolveFinishedAbnormals(state, events, keepKeys) {
  for (const [oldKey, oldKind] of Object.entries(state.abnormal)) {
    if (keepKeys.has(oldKey) || state.listUnknown[oldKey] || oldKind === "unknown") continue;
    delete state.abnormal[oldKey];
    events.push(resolve(`job-abnormal:${oldKey}`));
  }
}

export function detectJobs(memory, { jobs = null, outcomes = [] } = {}, now) {
  const events = [];
  const state = memory.jobs;
  if (!state.listUnknown) state.listUnknown = {};

  for (const item of Array.isArray(outcomes) ? outcomes : []) {
    const lookup = state.lookups[item?.workflowId];
    if (!lookup) continue;
    const key = item.workflowId;
    const outcomeTarget = isAlertTarget(item?.target) ? item.target : null;
    if (outcomeTarget && state.seen[key]) {
      state.seen[key].target = outcomeTarget;
    }
    const jobTarget =
      outcomeTarget
      || (isAlertTarget(state.seen[key]?.target) ? state.seen[key].target : null)
      || (isAlertTarget(lookup.target) ? lookup.target : null)
      || jobTargetFromId(key);
    if (lookup.forUnknown) {
      // 列表里的“状态未知”：后端把每次取消 / 失败都先记成“无法证明已停”。查到明确的 cancelled / failed 就改口径
      // （同一张卡原地改字，不再发第二条系统通知）；其余结果都不能证明什么，保持“状态未知”，不猜
      if (item.outcome === "stopped" && state.abnormal[key]) {
        delete state.lookups[key];
        const kind = item.kind === "cancelled" ? "cancelled" : "failed";
        state.abnormal[key] = kind;
        events.push(raise(abnormalAlert(key, kind, now, jobTarget)));
      } else {
        if (outcomeTarget && state.abnormal[key] === "unknown") {
          events.push(raise(abnormalAlert(key, "unknown", now, jobTarget)));
        }
        lookup.attempts += 1;
        if (lookup.attempts >= LOOKUP_MAX_ATTEMPTS) delete state.lookups[key];
      }
      continue;
    }
    if (item.outcome === "completed") {
      delete state.lookups[key];
      if (state.abnormal[key]) {
        delete state.abnormal[key];
        delete state.listUnknown[key];
        events.push(resolve(`job-abnormal:${key}`));
      }
      resolveFinishedAbnormals(state, events, new Set(Object.keys(state.seen)));
      events.push(
        raise(
          makeAlert({
            key: `job-done:${key}`,
            category: "job-done",
            severity: SEVERITY.DONE,
            title: "雕刻已完成",
            actionLabel: "去查看",
            target: jobTarget,
            now,
          }),
          { notify: { category: "job-done", count: 1, target: jobTarget } },
        ),
      );
    } else if (item.outcome === "stopped") {
      delete state.lookups[key];
      const first = !state.abnormal[key];
      const kind = item.kind === "cancelled" ? "cancelled" : "failed";
      state.abnormal[key] = kind;
      events.push(
        raise(abnormalAlert(key, kind, now, jobTarget), {
          notify: first ? { category: "job-abnormal", count: 1, target: jobTarget } : null,
        }),
      );
    } else {
      lookup.attempts += 1;
      if (lookup.attempts >= LOOKUP_MAX_ATTEMPTS) delete state.lookups[key];
    }
  }

  if (!Array.isArray(jobs)) return events;
  const present = new Set();
  let hasActiveEngravingJob = false;
  for (const job of jobs) {
    const key = job?.workflowId || job?.jobId;
    if (!key) continue;
    present.add(key);
    if (!job.unknown && !job.framing) hasActiveEngravingJob = true;
    const previous = state.seen[key];
    const workflowId = job.workflowId || previous?.workflowId || "";
    const jobTarget =
      (isAlertTarget(job.target) ? job.target : null)
      || (isAlertTarget(previous?.target) ? previous.target : null)
      || jobTargetFromId(workflowId || key);
    // 取消 / 失败的任务会以同一个编号转进“状态未知”列表且不带 workflow_id：保留之前见过的 workflowId 与来源目标
    state.seen[key] = { workflowId, framing: Boolean(job.framing), target: jobTarget };
    const pending = state.lookups[key];
    if (pending && !(job.unknown && pending.forUnknown)) delete state.lookups[key];
    if (job.unknown) {
      if (!state.abnormal[key]) {
        state.abnormal[key] = "unknown";
        state.listUnknown[key] = true;
        // 只读查一次它的 workflow 状态，用来判断这次是取消、失败还是真的不知道；走边框没有 workflow 记录，不查
        if (!job.framing) {
          state.lookups[key] = { workflowId: workflowId || key, attempts: 0, forUnknown: true, target: jobTarget };
        }
        events.push(
          raise(abnormalAlert(key, "unknown", now, jobTarget), {
            notify: { category: "job-abnormal", count: 1, target: jobTarget },
          }),
        );
      }
    } else if (state.abnormal[key]) {
      // 任务又在运行了（继续沿用同一个 workflow_id）：旧的红色提示作废，之后再停要重新提示
      delete state.abnormal[key];
      delete state.listUnknown[key];
      events.push(resolve(`job-abnormal:${key}`));
    }
  }
  if (hasActiveEngravingJob) {
    // 新的正常雕刻任务已启动：已明确完结（cancelled / failed 且早已离开列表）的历史任务红卡自动退场；状态未知卡绝不自动消
    resolveFinishedAbnormals(state, events, present);
  }
  for (const [key, info] of Object.entries(state.seen)) {
    if (present.has(key)) continue;
    delete state.seen[key];
    if (state.listUnknown[key]) {
      // 状态未知的任务被用户确认后从列表清掉：提示随之解除，不再追查
      delete state.listUnknown[key];
      delete state.lookups[key];
      delete state.abnormal[key];
      events.push(resolve(`job-abnormal:${key}`));
    } else if (info.workflowId && !info.framing) {
      state.lookups[key] = {
        workflowId: info.workflowId,
        attempts: 0,
        target: isAlertTarget(info.target) ? info.target : jobTargetFromId(info.workflowId),
      };
    } else if (state.abnormal[key]) {
      // 走边框 / 点射这类没有 workflow 记录的任务：不再在列表里，状态未知的提示随之解除
      delete state.abnormal[key];
      events.push(resolve(`job-abnormal:${key}`));
    }
  }
  return events;
}

/** 还需要查最终状态的 workflow 编号。 */
export function pendingJobLookups(memory) {
  return Object.values(memory.jobs.lookups).map((item) => item.workflowId);
}

// ---------------------------------------------------------------------------
// d. 内置语音服务意外停止或启动失败
// 数据：`/api/system/info` 的 `voice`（builtin 模式下 `device_sessions` 为数字 = 服务在运行，null = 没运行），
// 内置语音状态里的 `last_error`（自动启动失败时后端记下）。
// 用户自己点了停止（alertSignals.markVoiceUserStop）不提示；刚启动 / 重启 / 保存设置后留出重启时间。
// ---------------------------------------------------------------------------

/** 系统信息里的 `voice` → `{ mode, running }`；还没读到返回 null。 */
export function voiceRunFromSystemInfo(voice) {
  if (!voice || typeof voice !== "object") return null;
  const mode = voice.mode === "builtin" ? "builtin" : "official";
  return { mode, running: mode === "builtin" ? voice.device_sessions != null : null };
}

export function detectVoiceService(memory, input, now) {
  const state = memory.voice;
  const { mode, running, lastError, userStopSeq = 0, lifecycleAt = 0 } = input || {};
  const events = [];
  if (mode !== "builtin" || running === null || running === undefined) {
    // 不是内置链路（或还不知道）：不关心服务是否在运行
    const hadAlert = state.alerted;
    state.wasRunning = false;
    state.stoppedSince = null;
    state.alerted = false;
    state.needStatus = false;
    state.statusRead = false;
    state.userStopped = false;
    state.userStopSeq = userStopSeq;
    if (hadAlert) events.push(resolve("voice-service"));
    return events;
  }
  if (running) {
    state.wasRunning = true;
    state.userStopped = false;
    state.stoppedSince = null;
    // 不在这里更新 userStopSeq：用户点停止与系统信息里“服务不在运行了”到达的先后不定
    state.failedMessage = "";
    state.needStatus = false;
    state.statusRead = false;
    if (state.alerted) {
      state.alerted = false;
      events.push(resolve("voice-service"));
    }
    return events;
  }
  if (userStopSeq !== state.userStopSeq) {
    state.userStopSeq = userStopSeq;
    state.userStopped = true;
  }
  if (state.userStopped) {
    state.stoppedSince = null;
    state.needStatus = false;
    return events;
  }
  if (state.stoppedSince === null) state.stoppedSince = now;
  const alertAt = Math.max(state.stoppedSince + UNEXPECTED_STOP_GRACE_MS, (lifecycleAt || 0) + RESTART_GRACE_MS);
  if (now < alertAt) return events;
  if (state.wasRunning) {
    if (!state.alerted) {
      state.alerted = true;
      events.push(
        raise(
          makeAlert({
            key: "voice-service",
            category: "voice-service",
            severity: SEVERITY.ACTION,
            title: "内置语音服务已停止",
            detail: "不是你点的停止。小智暂时不能对话，请到语音中心查看原因并重新启动。",
            actionLabel: "去语音中心",
            target: TARGETS.voiceService,
            now,
          }),
          { notify: { category: "voice-stopped", count: 1, target: TARGETS.voiceService } },
        ),
      );
    }
    return events;
  }
  // 这次运行里从没跑起来：自动启动失败时后端记了 last_error，没有就是还在启动，继续等
  if (state.statusRead && state.statusLifecycleAt !== (lifecycleAt || 0)) state.statusRead = false;
  if (lastError === undefined) {
    // 这一段停止里读过一次就不再反复请求；运行 / 停止切换或生命周期信号（启动、重启、保存设置）后才再读
    state.needStatus = !state.statusRead;
    return events;
  }
  state.statusRead = true;
  state.statusLifecycleAt = lifecycleAt || 0;
  state.needStatus = false;
  const message = typeof lastError === "string" ? lastError.trim() : "";
  if (message && message !== state.failedMessage) {
    state.failedMessage = message;
    state.alerted = true;
    events.push(
      raise(
        makeAlert({
          key: "voice-service",
          category: "voice-service",
          severity: SEVERITY.ACTION,
          title: "内置语音服务启动失败",
          detail: "请到语音中心查看原因。",
          actionLabel: "去语音中心",
          target: TARGETS.voiceService,
          now,
        }),
        { notify: { category: "voice-start-failed", count: 1, target: TARGETS.voiceService } },
      ),
    );
  }
  return events;
}

// ---------------------------------------------------------------------------
// e. 长时间准备完成或失败：本机声音克隆（IndexTTS / GPT-SoVITS / Qwen）、本地模型下载、Laya 运行环境
// 数据：克隆“准备并试听”的最终结果由 voiceApi 包装层发信号（用户取消不发）；
// 模型下载与 Laya 环境读内置语音状态 `local.models[].progress` / `local.laya_setup.state`。
// ---------------------------------------------------------------------------

const MODEL_BUSY_STATES = new Set(["downloading", "preparing_runtime", "waiting_runtime", "verifying", "installing"]);

/** 内置语音状态里是否还有进行中的下载 / 环境准备（决定要不要继续盯）。 */
export function hasBusyPreparation(status) {
  const local = status && typeof status === "object" ? status.local : null;
  if (!local) return false;
  const models = Array.isArray(local.models) ? local.models : [];
  return models.some((model) => MODEL_BUSY_STATES.has(model?.progress?.state)) || local.laya_setup?.state === "running";
}

function prepDoneAlert(memory, { title, detail, target, now }) {
  const key = `prep:${nextSeq(memory)}`;
  return raise(
    makeAlert({
      key,
      category: "prep-done",
      severity: SEVERITY.DONE,
      title,
      detail,
      actionLabel: "去语音中心",
      target,
      now,
    }),
    { notify: { category: "prep-done", count: 1, target } },
  );
}

function prepFailedAlert({ slot, title, detail, target, now }) {
  return raise(
    makeAlert({
      key: `prep-failed:${slot}`,
      category: "prep-failed",
      severity: SEVERITY.ACTION,
      title,
      detail,
      actionLabel: "去语音中心",
      target,
      now,
    }),
    { reopen: true, notify: { category: "prep-failed", count: 1, target } },
  );
}

export function detectPreparations(memory, { cloneEvents = [], status = null } = {}, now) {
  const events = [];
  if (!memory.models.failed) memory.models.failed = {};
  for (const item of Array.isArray(cloneEvents) ? cloneEvents : []) {
    if (item?.outcome === "started") {
      events.push(resolve("prep-failed:clone"));
    } else if (item?.outcome === "done") {
      events.push(resolve("prep-failed:clone"));
      events.push(
        prepDoneAlert(memory, {
          title: "本机声音克隆已准备好",
          detail: "请到语音中心试听，满意再启用。",
          target: TARGETS.voiceClone,
          now,
        }),
      );
    } else if (item?.outcome === "failed") {
      events.push(
        prepFailedAlert({
          slot: "clone",
          title: "本机声音克隆准备失败",
          detail: "原因在语音中心里。",
          target: TARGETS.voiceClone,
          now,
        }),
      );
    }
  }
  const local = status && typeof status === "object" ? status.local : null;
  if (!local) return events;

  const hadFailedModels = Object.keys(memory.models.failed).length > 0;
  const seenIds = new Set();
  const done = [];
  let failed = 0;
  const models = Array.isArray(local.models) ? local.models : [];
  for (const model of models) {
    const id = typeof model?.id === "string" ? model.id : "";
    if (!id) continue;
    seenIds.add(id);
    const progress = model.progress?.state || "";
    if (MODEL_BUSY_STATES.has(progress)) {
      memory.models.busy[id] = true;
      delete memory.models.failed[id];
    } else if (memory.models.busy[id]) {
      delete memory.models.busy[id];
      if (progress === "failed") {
        failed += 1;
        memory.models.failed[id] = true;
      } else {
        delete memory.models.failed[id];
        if (progress !== "cancelled" && model.installed) done.push(typeof model.label === "string" ? model.label : "");
      }
    } else if (memory.models.failed[id] && (model.installed || progress !== "failed")) {
      delete memory.models.failed[id];
    }
  }
  for (const id of Object.keys(memory.models.failed)) {
    if (!seenIds.has(id)) delete memory.models.failed[id];
  }
  if (hadFailedModels && Object.keys(memory.models.failed).length === 0 && failed === 0) {
    events.push(resolve("prep-failed:models"));
  }
  if (done.length > 0) {
    const names = done.filter(Boolean).slice(0, 3).join("、");
    events.push(
      prepDoneAlert(memory, {
        title: done.length > 1 ? `${done.length} 个本地模型已下载完成` : "本地模型已下载完成",
        detail: names,
        target: TARGETS.voiceModels,
        now,
      }),
    );
  }
  if (failed > 0) {
    events.push(
      prepFailedAlert({
        slot: "models",
        title: failed > 1 ? `${failed} 个本地模型下载失败` : "本地模型下载失败",
        detail: "原因在语音中心里。",
        target: TARGETS.voiceModels,
        now,
      }),
    );
  }

  const laya = typeof local.laya_setup?.state === "string" ? local.laya_setup.state : "";
  if (laya === "running") {
    if (memory.models.laya !== "running") events.push(resolve("prep-failed:laya"));
    memory.models.laya = "running";
  } else if (memory.models.laya === "running") {
    if (laya === "done") {
      memory.models.laya = "";
      events.push(resolve("prep-failed:laya"));
      events.push(prepDoneAlert(memory, { title: "Laya 运行环境已准备好", detail: "", target: TARGETS.voiceModels, now }));
    } else if (laya === "failed") {
      memory.models.laya = "failed";
      events.push(
        prepFailedAlert({ slot: "laya", title: "Laya 运行环境准备失败", detail: "原因在语音中心里。", target: TARGETS.voiceModels, now }),
      );
    } else {
      memory.models.laya = "";
    }
  } else if (memory.models.laya === "failed" && (laya !== "failed" || local.laya_env?.ready === true)) {
    memory.models.laya = "";
    events.push(resolve("prep-failed:laya"));
  }
  return events;
}

// ---------------------------------------------------------------------------
// f. 新设备请求接入：弹窗（VoiceDeviceAllowModal）已在应用里提示，这里只发系统通知，不再弹一条提示。
// ---------------------------------------------------------------------------

/** 内置语音状态里等待允许的设备编号。 */
export function pendingDeviceIds(status) {
  const devices = status && typeof status === "object" && Array.isArray(status.devices) ? status.devices : null;
  if (!devices) return null;
  return devices
    .filter((device) => device?.device_id && (device.status || "pending") === "pending")
    .map((device) => String(device.device_id));
}

export function detectDeviceAccess(memory, ids) {
  if (!Array.isArray(ids)) return [];
  const known = new Set(memory.devices.pending);
  const fresh = ids.filter((id) => !known.has(id));
  memory.devices.pending = [...ids];
  if (fresh.length === 0) return [];
  return [{ type: "notify", notify: { category: "device-access", count: fresh.length, target: TARGETS.voiceDevices } }];
}

// ---------------------------------------------------------------------------
// f2. 主机摄像头按语音指令抓拍（n235）：仅发系统通知（不堆应用内粘性横幅），点击回到摄像头页。
// 首次读到非负整数只建基线不翻旧账；计数递增触发一次通知；服务重启归零时重设基线不误报。
// ---------------------------------------------------------------------------

export function detectVoiceCameraCapture(memory, count) {
  if (typeof count !== "number" || !Number.isFinite(count) || count < 0 || !Number.isInteger(count)) {
    return [];
  }
  if (!memory.voiceCamera || typeof memory.voiceCamera !== "object") {
    memory.voiceCamera = { count: null };
  }
  const prev = memory.voiceCamera.count;
  memory.voiceCamera.count = count;
  if (prev === null || prev === undefined) return [];
  if (count <= prev) return [];
  return [{ type: "notify", notify: { category: "voice-camera", count: 1, target: TARGETS.camera } }];
}

// ---------------------------------------------------------------------------
// g. 磁盘不足已暂停保存录音（状态里的 `process_trace_low_disk`）：每次出现提示一次，空间恢复后解除。
// ---------------------------------------------------------------------------

export function detectLowDisk(memory, low, now) {
  if (typeof low !== "boolean") return [];
  if (low && !memory.lowDisk) {
    memory.lowDisk = true;
    return [
      raise(
        makeAlert({
          key: "low-disk",
          category: "low-disk",
          severity: SEVERITY.ACTION,
          title: "磁盘空间不足，已暂停保存录音",
          detail: "文字记录还在保存。清理空间后会自动恢复。",
          actionLabel: "去清理",
          target: TARGETS.voiceRecords,
          now,
        }),
        { notify: { category: "low-disk", count: 1, target: TARGETS.voiceRecords } },
      ),
    ];
  }
  if (!low && memory.lowDisk) {
    memory.lowDisk = false;
    return [resolve("low-disk")];
  }
  return [];
}

// ---------------------------------------------------------------------------
// h. 固件 / 唤醒词推送的最终结果
// 固件：`voice_firmware_status().records[]`——设备上报了新版本才算完成；到期前已开始下载却始终没上报，算“没有确认结果”。
// 唤醒词 / 画风包：`voice_wakeword_status().devices[].screen_pack_state`——离开 `pending_download` 且不是 `download_expired` 算完成。
// 只对“这次会话里亲眼看到还在等”的推送出结果，不翻旧账。
// ---------------------------------------------------------------------------

export function firmwarePushState(row, nowSec) {
  if (row?.device_report_status === "reported") return "reported";
  if (!(Number(row?.expires_at) > Number(nowSec))) {
    const started = row?.download_status === "downloading" || row?.download_status === "unknown";
    return started ? "lapsed" : "ignored";
  }
  return "open";
}

function fwFailureKey(deviceId) {
  const clean = typeof deviceId === "string" ? deviceId.trim() : "";
  return `fw:${clean || "*"}`;
}

/** 记下“刚给某台设备推了唤醒词 / 画风包”，之后看到它离开等待下载就出结果。 */
export function markWakePushOpen(memory, deviceId, now) {
  if (typeof deviceId !== "string" || !deviceId) return false;
  memory.push.wake[deviceId] = { since: now };
  if (memory.push.failed) delete memory.push.failed[`wake:${deviceId}`];
  return true;
}

function markFirmwareOffered(memory, deviceId) {
  if (!memory.push.failed) return false;
  const key = fwFailureKey(deviceId);
  const had = Boolean(memory.push.failed[key]);
  delete memory.push.failed[key];
  return had;
}

/** 用户自己取消了固件推送：不再盯这条，也不把随后的“到期”当成没有确认结果（取消会把到期时间设为当下）。 */
export function markFirmwareCancelled(memory, deliveryId) {
  if (typeof deliveryId !== "string" || !deliveryId) return;
  const prior = memory.push.firmware[deliveryId];
  delete memory.push.firmware[deliveryId];
  if (!memory.push.cancelled) memory.push.cancelled = {};
  memory.push.cancelled[deliveryId] = prior ? { since: prior.since } : true;
}

/** 取消推送调用失败（如后端返回 409 已完成）：撤回提前记下的取消标记，恢复跟踪该推送的完成或超时。 */
export function unmarkFirmwareCancelled(memory, deliveryId, now) {
  if (typeof deliveryId !== "string" || !deliveryId) return;
  const entry = memory.push.cancelled?.[deliveryId];
  if (memory.push.cancelled) delete memory.push.cancelled[deliveryId];
  const since = entry && typeof entry === "object" && Number.isFinite(entry.since) ? entry.since : now;
  memory.push.firmware[deliveryId] = { since };
}

/** 是否还有在等结果的推送（决定要不要继续查）。 */
export function hasOpenPushes(memory) {
  return Object.keys(memory.push.firmware).length > 0 || Object.keys(memory.push.wake).length > 0;
}

export function detectPushes(memory, { firmware = null, wake = null, nowSec = 0, hadFailedBefore = false } = {}, now) {
  if (!memory.push.failed) memory.push.failed = {};
  const hadFailedPushes = Boolean(hadFailedBefore) || Object.keys(memory.push.failed).length > 0;
  let done = 0;
  let failed = 0;
  if (Array.isArray(firmware)) {
    const seen = new Set();
    const cancelled = memory.push.cancelled || {};
    for (const row of firmware) {
      const id = typeof row?.delivery_id === "string" ? row.delivery_id : "";
      if (!id) continue;
      seen.add(id);
      if (cancelled[id]) continue;
      const fwKey = fwFailureKey(row?.device_id);
      const current = firmwarePushState(row, nowSec);
      const waiting = Boolean(memory.push.firmware[id]);
      if (current === "open") {
        if (!waiting) delete memory.push.failed[fwKey];
        memory.push.firmware[id] = { since: memory.push.firmware[id]?.since ?? now };
      } else {
        delete memory.push.firmware[id];
        if (waiting && current === "reported") {
          done += 1;
          delete memory.push.failed[fwKey];
        } else if (waiting && current === "lapsed") {
          failed += 1;
          memory.push.failed[fwKey] = true;
        }
      }
    }
    for (const id of Object.keys(memory.push.firmware)) if (!seen.has(id)) delete memory.push.firmware[id];
    // 列表里已经没有的取消记录不必再留
    for (const id of Object.keys(cancelled)) if (!seen.has(id)) delete cancelled[id];
  }
  if (Array.isArray(wake)) {
    const byId = new Map(wake.filter((device) => device?.device_id).map((device) => [String(device.device_id), device]));
    for (const [id, entry] of Object.entries(memory.push.wake)) {
      const device = byId.get(id);
      if (!device) {
        if (now - (entry?.since ?? now) > PUSH_WATCH_MAX_MS) delete memory.push.wake[id];
        continue;
      }
      if (device.screen_pack_state === "pending_download") continue;
      delete memory.push.wake[id];
      const wakeKey = `wake:${id}`;
      if (device.screen_pack_state === "download_expired") {
        failed += 1;
        memory.push.failed[wakeKey] = true;
      } else {
        done += 1;
        delete memory.push.failed[wakeKey];
      }
    }
  }
  const events = [];
  if (hadFailedPushes && Object.keys(memory.push.failed).length === 0 && failed === 0) {
    events.push(resolve("push-failed"));
  }
  if (done > 0) {
    events.push(
      raise(
        makeAlert({
          key: `push-done:${nextSeq(memory)}`,
          category: "push-done",
          severity: SEVERITY.DONE,
          title: done > 1 ? `${done} 台设备推送已完成` : "设备推送已完成",
          actionLabel: "去设备页",
          target: TARGETS.voiceDevices,
          now,
        }),
        { notify: { category: "push-done", count: done, target: TARGETS.voiceDevices } },
      ),
    );
  }
  if (failed > 0) {
    events.push(
      raise(
        makeAlert({
          key: "push-failed",
          category: "push-failed",
          severity: SEVERITY.ACTION,
          title: failed > 1 ? `${failed} 台设备推送没有确认结果` : "设备推送没有确认结果",
          detail: "请核对设备当前的版本或画风。",
          actionLabel: "去设备页",
          target: TARGETS.voiceDevices,
          now,
        }),
        { reopen: true, notify: { category: "push-failed", count: failed, target: TARGETS.voiceDevices } },
      ),
    );
  }
  return events;
}

/**
 * S2 / r96 断线、结果未知或急停兜底失败后的手动关气泵提醒：
 * 作为需处理（黄色粘性）提示显示，不自动消失、不允许未经确认关闭，直到操作者点「我已关闭气泵」经后端确认清除。
 */
export function detectManualAirOff(memory, airAlerts, now) {
  if (!Array.isArray(airAlerts)) return [];
  if (!memory.airOff) memory.airOff = { ids: [] };
  const list = airAlerts.filter((item) => item && typeof item.jobId === "string" && item.jobId.trim());
  if (list.length === 0) {
    memory.airOff.ids = [];
    return [resolve("manual-air-off")];
  }
  const ids = [...new Set(list.map((item) => item.jobId.trim()))];
  const known = new Set(memory.airOff.ids || []);
  const rose = ids.some((id) => !known.has(id));
  memory.airOff.ids = ids;
  const first = list[0];
  const canAck = list.some((item) => item.canAcknowledge !== false);
  const title = list.length > 1 ? `请手动关闭气泵（${list.length} 台设备）` : "请手动关闭气泵";
  const detail = first.hint
    || "连接中断或停机未确认，软件无法确保已发送 M9 关闭气泵，请立即到机器旁检查并手动关闭气泵";
  const alert = {
    ...makeAlert({
      key: "manual-air-off",
      category: "manual-air-off",
      severity: SEVERITY.ACTION,
      title,
      detail: first.target ? `${first.target} · ${detail}` : detail,
      count: list.length,
      actionLabel: canAck ? "我已关闭气泵" : "",
      target: canAck ? { kind: "ack-air-off", jobIds: ids } : null,
      now,
    }),
    requireAck: true,
  };
  return [raise(alert, { reopen: rose, notify: null })];
}

// ---------------------------------------------------------------------------
// 总入口：快照 → 事件。快照里缺的部分表示“这次没更新”，对应类别不动。
// ---------------------------------------------------------------------------

/**
 * @param {object} memory 上一次的记忆（不会被修改）
 * @param {object} snapshot `{ approvalIds | approvals, jobs, outcomes, voiceRun, voiceSignals, builtin, cloneEvents, firmware, wake, nowSec, wakePushed, firmwareCancelled }`
 * @param {number} now 毫秒时间戳
 * @returns {{ memory: object, events: object[] }}
 */
export function detectAlerts(memory, snapshot, now) {
  const next = cloneMemory(memory);
  const snap = snapshot && typeof snapshot === "object" ? snapshot : {};
  const events = [];
  const approvalInput = snap.approvalIds !== undefined ? snap.approvalIds : snap.approvals;
  if (approvalInput !== undefined) events.push(...detectApprovals(next, approvalInput, now));
  if (snap.jobs !== undefined || snap.outcomes !== undefined) {
    events.push(...detectJobs(next, { jobs: snap.jobs, outcomes: snap.outcomes }, now));
  }
  if (snap.manualAirOff !== undefined) {
    events.push(...detectManualAirOff(next, snap.manualAirOff, now));
  }
  const builtin = snap.builtin && typeof snap.builtin === "object" ? snap.builtin : null;
  if (snap.voiceRun) {
    const signals = snap.voiceSignals || {};
    const lastError = builtin ? (typeof builtin.last_error === "string" ? builtin.last_error : "") : undefined;
    events.push(
      ...detectVoiceService(
        next,
        { ...snap.voiceRun, lastError, userStopSeq: signals.userStopSeq, lifecycleAt: signals.lifecycleAt },
        now,
      ),
    );
  }
  if (snap.cloneEvents || builtin) {
    events.push(...detectPreparations(next, { cloneEvents: snap.cloneEvents, status: builtin }, now));
  }
  if (builtin) {
    events.push(...detectDeviceAccess(next, pendingDeviceIds(builtin)));
    if (builtin.host_capture_count !== undefined) {
      events.push(...detectVoiceCameraCapture(next, builtin.host_capture_count));
    }
    if (typeof builtin.process_trace_low_disk === "boolean") events.push(...detectLowDisk(next, builtin.process_trace_low_disk, now));
  } else if (typeof snap.lowDisk === "boolean") {
    events.push(...detectLowDisk(next, snap.lowDisk, now));
  }
  if (!next.push.failed) next.push.failed = {};
  const hadFailedBefore = Object.keys(next.push.failed).length > 0;
  let pushSignalChanged = false;
  if (Array.isArray(snap.wakePushed)) {
    for (const id of snap.wakePushed) {
      if (markWakePushOpen(next, id, now)) pushSignalChanged = true;
    }
  }
  if (Array.isArray(snap.firmwareOffered)) {
    for (const id of snap.firmwareOffered) {
      if (markFirmwareOffered(next, id)) pushSignalChanged = true;
    }
  }
  if (Array.isArray(snap.firmwareCancelled)) for (const id of snap.firmwareCancelled) markFirmwareCancelled(next, id);
  if (Array.isArray(snap.firmwareUncancelled)) for (const id of snap.firmwareUncancelled) unmarkFirmwareCancelled(next, id, now);
  if (snap.firmware !== undefined || snap.wake !== undefined || pushSignalChanged) {
    events.push(...detectPushes(next, { firmware: snap.firmware, wake: snap.wake, nowSec: snap.nowSec, hadFailedBefore }, now));
  }
  return { memory: next, events };
}

// ---------------------------------------------------------------------------
// 提示栈：去重、粘性、淡出
// ---------------------------------------------------------------------------

export function emptyStack() {
  return { items: [], suppressed: {}, seen: [] };
}

const SEVERITY_ORDER = { [SEVERITY.SAFETY]: 0, [SEVERITY.ACTION]: 1, [SEVERITY.DONE]: 2 };

function sortItems(items) {
  return [...items].sort(
    (a, b) => SEVERITY_ORDER[a.severity] - SEVERITY_ORDER[b.severity] || b.raisedAt - a.raisedAt,
  );
}

/**
 * 应用一批事件。规则：
 * - 同键已在屏幕上：只更新文字和数量，不重新弹；
 * - 需处理的提示被用户关掉后，同一件事不再弹，直到条件解除（resolve）后再次出现，或事件带 `reopen`（出现了新的一次）；
 * - 完成类提示每个键只弹一次，淡出后也不会再弹。
 */
export function applyEvents(stack, events, now, { visible = true } = {}) {
  let items = stack.items;
  const suppressed = { ...stack.suppressed };
  let seen = stack.seen;
  for (const event of Array.isArray(events) ? events : []) {
    if (event.type === "resolve") {
      items = items.filter((item) => item.key !== event.key);
      delete suppressed[event.key];
    } else if (event.type === "raise") {
      const alert = event.alert;
      const existing = items.find((item) => item.key === alert.key);
      if (existing) {
        items = items.map((item) => (item.key === alert.key ? { ...alert, raisedAt: item.raisedAt, expiresAt: item.expiresAt, ...(item.fadeMs ? { fadeMs: item.fadeMs } : {}) } : item));
        continue;
      }
      if (alert.sticky) {
        if (suppressed[alert.key] && !event.reopen) continue;
        delete suppressed[alert.key];
        items = [...items, { ...alert }];
      } else {
        if (seen.includes(alert.key)) continue;
        seen = [...seen, alert.key].slice(-SEEN_LIMIT);
        // 窗口不可见时先不计时：用户回来后才开始走完整的停留时间（armFadeTimers）
        items = [...items, { ...alert, fadeMs: DONE_FADE_MS, expiresAt: visible ? now + DONE_FADE_MS : null }];
      }
    }
  }
  return { items: sortItems(items), suppressed, seen };
}

/** 用户点了关闭：需处理的提示记入“已关闭”，条件没解除前不再弹；要求现场确认的（`requireAck`）不能直接关闭。 */
export function dismissAlert(stack, key) {
  const target = stack.items.find((item) => item.key === key);
  if (!target || target.requireAck) return stack;
  return {
    items: stack.items.filter((item) => item.key !== key),
    suppressed: target.sticky ? { ...stack.suppressed, [key]: true } : stack.suppressed,
    seen: stack.seen,
  };
}

/** 完成类提示到点淡出。 */
export function expireAlerts(stack, now) {
  const items = stack.items.filter((item) => !(item.expiresAt && item.expiresAt <= now));
  return items.length === stack.items.length ? stack : { ...stack, items };
}

/** 窗口被遮住 / 最小化：把还在计时的完成类提示暂停，记下剩余时间。 */
export function pauseFadeTimers(stack, now) {
  if (!stack.items.some((item) => item.expiresAt)) return stack;
  return {
    ...stack,
    items: stack.items.map((item) =>
      item.expiresAt ? { ...item, fadeMs: Math.max(0, item.expiresAt - now), expiresAt: null } : item,
    ),
  };
}

/** 窗口回到可见：给没在计时的完成类提示重新计时（时长为暂停时剩下的，从未计过时是完整停留时间）。 */
export function armFadeTimers(stack, now) {
  if (!stack.items.some((item) => !item.sticky && !item.expiresAt)) return stack;
  return {
    ...stack,
    items: stack.items.map((item) =>
      !item.sticky && !item.expiresAt ? { ...item, expiresAt: now + (Number(item.fadeMs) > 0 ? item.fadeMs : DONE_FADE_MS) } : item,
    ),
  };
}

/**
 * 窗口不可见时是否还要为系统通知按慢节奏补一轮请求：
 * 需要「桌面通知」开着且发送方真能发（Android、没有 Notification 的浏览器是 noop），否则只会白白请求。
 */
export function shouldPollWhileHidden({ hidden, notifyEnabled, notifierKind }) {
  return Boolean(hidden && notifyEnabled && notifierKind && notifierKind !== "noop");
}

/** 内置语音状态响应是否可用（无 error 且含 devices 或 sessions，才会进入检测并置位 statusRead）。 */
export function isUsableBuiltinStatus(status) {
  return Boolean(
    status &&
      typeof status === "object" &&
      !status.error &&
      (Array.isArray(status.devices) || Array.isArray(status.sessions)),
  );
}

/** 内置语音状态请求的尝试与退避记录。 */
export function emptyBuiltinStatusPoll() {
  return { attemptedAt: 0, okAt: 0, failures: 0, retryAt: 0, lifecycleAt: 0 };
}

/** 发生启动 / 重启 / 保存设置等生命周期变化时清空退避，允许立即重读一次状态。 */
export function syncBuiltinStatusLifecycle(poll, lifecycleAt = 0) {
  const nextAt = Number(lifecycleAt) || 0;
  if (poll.lifecycleAt !== nextAt) {
    poll.lifecycleAt = nextAt;
    poll.failures = 0;
    poll.retryAt = 0;
  }
}

export function shouldFetchBuiltinStatus(poll, now, freshMs) {
  if (now < poll.retryAt) return false;
  if (poll.okAt > 0 && now - poll.okAt <= freshMs) return false;
  return true;
}

export function recordBuiltinStatusAttempt(poll, now) {
  poll.attemptedAt = now;
}

export function recordBuiltinStatusOutcome(poll, ok, now) {
  if (ok) {
    poll.okAt = now;
    poll.failures = 0;
    poll.retryAt = 0;
    return;
  }
  poll.failures += 1;
  const backoff = Math.min(STATUS_RETRY_MAX_MS, STATUS_RETRY_BASE_MS * 2 ** (poll.failures - 1));
  poll.retryAt = now + backoff;
}

export function builtinStatusNextDelay(poll, now, baseMs) {
  return poll.retryAt > now ? Math.max(baseMs, poll.retryAt - now) : baseMs;
}

/**
 * 后台盯守轮询的单例调度器：保证任意时刻最多一条在途 tick、最多一个挂起定时器。
 * 运行中收到可见性切换等立即重跑请求时只置 `rerun` 标记，由当前 `run` 的 `finally` 统一重新排期。
 */
export function createAlertPollLoop({
  tick,
  nextDelay,
  setTimer = globalThis.setTimeout,
  clearTimer = globalThis.clearTimeout,
}) {
  const state = { timer: null, running: false, rerun: false, alive: true };
  const clear = () => {
    if (state.timer !== null) {
      clearTimer(state.timer);
      state.timer = null;
    }
  };
  const schedule = (delay) => {
    clear();
    state.timer = setTimer(run, delay);
  };
  async function run() {
    clear();
    if (!state.alive) return;
    state.running = true;
    state.rerun = false;
    try {
      await tick();
    } catch {
      // 一轮失败不影响下一轮；提示只是辅助，不能因此影响主界面
    } finally {
      state.running = false;
      clear();
      if (state.alive) {
        const immediate = state.rerun;
        state.rerun = false;
        const delay = nextDelay();
        if (delay !== null) schedule(immediate ? 0 : delay);
      }
    }
  }
  return {
    state,
    wake() {
      if (!state.alive || state.running || state.timer !== null) return;
      if (nextDelay() === null) return;
      schedule(0);
    },
    rescheduleNow() {
      if (!state.alive) return;
      clear();
      if (state.running) {
        state.rerun = true;
        return;
      }
      if (nextDelay() !== null) schedule(0);
    },
    stop() {
      state.alive = false;
      state.rerun = false;
      clear();
    },
  };
}

/** 下一个要淡出的时刻（没有则 null），供定时器使用。 */
export function nextExpiry(stack) {
  let next = null;
  for (const item of stack.items) if (item.expiresAt && (next === null || item.expiresAt < next)) next = item.expiresAt;
  return next;
}

/** 屏幕上展示的条目：隐藏被其他界面已占着的提示（如审批卡已打开时的“有请求等待批准”），超出上限的折叠。 */
export function visibleAlerts(stack, { hideKeys = [], max = MAX_VISIBLE_ALERTS } = {}) {
  const hidden = new Set(hideKeys);
  const items = stack.items.filter((item) => !hidden.has(item.key));
  return { shown: items.slice(0, max), more: Math.max(0, items.length - max) };
}

// ---------------------------------------------------------------------------
// 系统通知计划
// ---------------------------------------------------------------------------

/**
 * 从事件里挑出要发的系统通知：总开关开着、窗口不在前台才发；同一批里同类别合并成一条。
 * 返回 `{ category, count, target }`，正文由发送方按类别生成（只含类别和数量）。
 */
export function planNotifications(events, { enabled = true, focused = false } = {}) {
  if (!enabled || focused) return [];
  const byCategory = new Map();
  for (const event of Array.isArray(events) ? events : []) {
    const notify = event?.notify;
    if (!notify?.category) continue;
    const previous = byCategory.get(notify.category);
    byCategory.set(notify.category, {
      category: notify.category,
      count: Math.max(previous?.count ?? 0, Number(notify.count) || 1),
      target: notify.target ?? notifyTarget(notify.category),
    });
  }
  return [...byCategory.values()];
}

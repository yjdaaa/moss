import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

const {
  deriveEmergencyAlerts,
  emergencyAnnouncementKey,
  recoveredStopNote,
  formatEmergencyMachineLabel,
  resolveEmergencyConfirmSpec,
  sanitizeAirOffHint,
} = await ssrLoadModule("/src/shared/alerts/emergencyAlerts.js");
const { EmergencyAlertBar } = await ssrLoadModule("/src/app/EmergencyAlertBar.jsx");
const {
  getCurrentDialog,
  resetDialogs,
  resolveDialog,
  showConfirm,
  showEstopResult,
  showPrompt,
  subscribe,
} = await ssrLoadModule("/src/ui/appDialog.js");
const { computeCapsuleDockLayout } = await ssrLoadModule("/src/ui/capsuleMorph.js");
const { useActiveJobs } = await ssrLoadModule("/src/jobs/useActiveJobs.js");
const { useHomeData } = await ssrLoadModule("/src/features/home/useHomeData.js");
const { useEmergencyAlerts } = await ssrLoadModule("/src/app/useEmergencyAlerts.js");
const { JOB_WAKEUP_EVENT } = await ssrLoadModule("/src/api/client.js");

test("排序与去重：停机未确认(1) > 手动关气泵(2) > 机器报警(3)，同类按先来后到稳定不跳动", () => {
  const order = new Map();
  const round1 = deriveEmergencyAlerts({
    activeJobs: [],
    airAlerts: [{ jobId: "air-b", target: "192.0.2.11:23", hint: "连接中断，软件无法确保已发送 M9 关闭气泵", canAcknowledge: true }],
    connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23", liveStatus: { state: "Alarm", pins: "E" } },
    orderTracker: order,
    resolveMachineName: (t) => (t.includes(".10") ? "客厅机" : t.includes(".11") ? "书房机" : ""),
  });
  assert.deepEqual(round1.map((x) => x.id), ["air-off:air-b", "alarm:192.0.2.10:23"]);
  assert.equal(round1[0].machineLabel, "书房机（192.0.2.11:23）");
  assert.equal(round1[1].machineLabel, "客厅机（192.0.2.10:23）");
  assert.match(round1[1].title, /检测到急停信号/);
  assert.doesNotMatch(round1[0].detail, /\bM9\b/, "界面提示不得裸露 G-code 指令 M9");

  // 真实后端未知任务只有 jobId / target / stateUnknown（无 workflow_id）
  const round2 = deriveEmergencyAlerts({
    activeJobs: [{ jobId: "halt-a", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true }],
    airAlerts: [
      { jobId: "air-a", target: "192.0.2.10:23", hint: "请关闭气泵", canAcknowledge: true },
      { jobId: "air-b", target: "192.0.2.11:23", hint: "请关闭气泵", canAcknowledge: true },
    ],
    connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23", liveStatus: { state: "Alarm" } },
    orderTracker: order,
    resolveMachineName: (t) => (t.includes(".10") ? "客厅机" : t.includes(".11") ? "书房机" : ""),
  });
  assert.deepEqual(round2.map((x) => x.id), [
    "halt:halt-a",
    "air-off:air-b",
    "air-off:air-a",
    "alarm:192.0.2.10:23",
  ]);
});

test("减法验证：凡后端 stateUnknown 一律显示停稳确认（不靠假想 workflow_id 排除），多台机器全部保留不吞条", () => {
  const res = deriveEmergencyAlerts({
    activeJobs: [
      { jobId: "wf-cancelled", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true },
      { jobId: "halt-2", stateUnknown: true, target: "192.0.2.11:23", canAcknowledgeStop: true },
    ],
    airAlerts: [],
    estopCount: 0,
    orderTracker: new Map(),
  });
  assert.deepEqual(res.map((x) => x.id), ["halt:wf-cancelled", "halt:halt-2"]);
  assert.equal(res[0].target, "192.0.2.10:23");
  assert.equal(res[1].target, "192.0.2.11:23");
});

test("清单 #6/#15：不可确认态与报警禁用条件准确透出，无假按钮", () => {
  const items = deriveEmergencyAlerts({
    activeJobs: [{ jobId: "halt-ro", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: false }],
    airAlerts: [{ jobId: "air-ro", target: "192.0.2.10:23", hint: "请手动关闭气泵", canAcknowledge: false }],
    connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23", liveStatus: { state: "Alarm" } },
  });
  assert.equal(items[0].canConfirm, false);
  assert.equal(items[1].canConfirm, false);
  assert.equal(items[2].kind, "alarm");

  const html = renderToStaticMarkup(
    React.createElement(EmergencyAlertBar, {
      items,
      unlockDisabled: true,
      unlockDisabledReason: "当前有任务在运行，暂时不能解除报警",
    }),
  );
  assert.match(html, /id="emergency-alert-bar"/);
  assert.match(html, /请在电脑端确认/);
  assert.match(html, /还有 2 条/);
  assert.doesNotMatch(html, /aria-label="关闭"/, "红条绝不提供跳过关闭叉号");
  assert.doesNotMatch(html, /已确认停稳<\/span><\/button>/, "不可确认时不渲染假按钮");
});

test("同一编号的两台机器各自保留，恢复记录在原说明后写上次关闭前未确认", () => {
  const started = new Date(2027, 0, 2, 8, 5, 0);
  const startedAt = Math.floor(started.getTime() / 1000);
  const items = deriveEmergencyAlerts({
    activeJobs: [
      { jobId: "same", stateUnknown: true, target: "192.0.2.1:23", confirmToken: "tok-a", recovered: true, startedAt, canAcknowledgeStop: true },
      { jobId: "same", stateUnknown: true, target: "192.0.2.2:23", confirmToken: "tok-b", canAcknowledgeStop: true },
    ],
    airAlerts: [
      { jobId: "same", target: "192.0.2.1:23", confirmToken: "tok-a", hint: "请手动关闭气泵", canAcknowledge: true },
      { jobId: "same", target: "192.0.2.2:23", confirmToken: "tok-b", hint: "请手动关闭气泵", canAcknowledge: true },
    ],
  });
  assert.deepEqual(items.map((item) => item.id), ["halt:tok-a", "halt:tok-b"]);
  assert.match(items[0].detail, /上次关闭前未确认，开始于 2027-01-02 08:05。/);
  assert.equal(recoveredStopNote(0), "上次关闭前未确认。");
  const html = renderToStaticMarkup(React.createElement(EmergencyAlertBar, { items: [items[0]] }));
  assert.match(html, /上次关闭前未确认，开始于 2027-01-02 08:05。/);
});

test("同 jobId 停机未确认 + 气泵未关合为一条（第 1 档），确认框带目标机器清单且默认焦点在取消", () => {
  const activeJobs = [
    { jobId: "job-same", clearsAir: true, stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true },
  ];
  const airAlerts = [
    { jobId: "job-same", target: "NETWORK:192.0.2.10:23", hint: "连接中断，请手动关闭气泵", canAcknowledge: true },
  ];
  const items = deriveEmergencyAlerts({
    activeJobs,
    airAlerts,
    estopCount: 0,
    resolveMachineName: () => "客厅雕刻机",
  });
  assert.equal(items.length, 1);
  assert.equal(items[0].id, "halt:job-same");
  assert.equal(items[0].priority, 1);
  assert.equal(items[0].includesAirOff, true);
  assert.equal(items[0].actionLabel, "已确认停稳并关气泵");

  const spec = resolveEmergencyConfirmSpec(items[0], { activeJobs, airAlerts });
  assert.match(spec.message, /激光已熄灭/);
  assert.match(spec.message, /激光头已完全停稳/);
  assert.match(spec.message, /气泵已手动关闭/);
  assert.equal(spec.confirmText, "已确认停稳并关气泵");
  assert.equal(spec.defaultFocus, "cancel", "安全确认默认焦点必须在取消");
  assert.deepEqual(spec.items, [{ label: "目标机器", value: "客厅雕刻机（192.0.2.10:23）" }]);

  // 拿不到机器名时只写地址
  const noNameItems = deriveEmergencyAlerts({ activeJobs, airAlerts: [] });
  const noNameSpec = resolveEmergencyConfirmSpec(noNameItems[0], { activeJobs, airAlerts: [] });
  assert.equal(noNameSpec.defaultFocus, "cancel");
  assert.deepEqual(noNameSpec.items, [{ label: "目标机器", value: "192.0.2.10:23" }]);
});

test("清除范围按后端字段显示，同机提醒单独确认气泵", () => {
  const activeJobs = [
    { jobId: "halt-1", clearsAir: true, stateUnknown: true, target: "NETWORK:192.0.2.10", canAcknowledgeStop: true },
  ];
  const airAlerts = [
    { jobId: "air-2", target: "192.0.2.10:23", hint: "请手动关闭气泵", canAcknowledge: true },
    { jobId: "air-b", target: "192.0.2.11:23", hint: "书房机请关气泵", canAcknowledge: true },
  ];
  const items = deriveEmergencyAlerts({ activeJobs, airAlerts });
  assert.deepEqual(items.map((x) => x.id), ["halt:halt-1", "air-off:air-2", "air-off:air-b"]);

  const haltSpec = resolveEmergencyConfirmSpec(items[0], { activeJobs, airAlerts });
  assert.match(haltSpec.message, /激光已熄灭/);
  assert.match(haltSpec.message, /气泵已手动关闭/);

  const airSpec = resolveEmergencyConfirmSpec(items[1], { activeJobs, airAlerts });
  assert.match(airSpec.message, /气泵/);
  assert.doesNotMatch(airSpec.message, /激光已熄灭/);
  assert.equal(airSpec.defaultFocus, "cancel");

  const otherSpec = resolveEmergencyConfirmSpec(
    deriveEmergencyAlerts({
      activeJobs: [{ jobId: "halt-a", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true }],
      airAlerts: [{ jobId: "air-b", target: "192.0.2.11:23", hint: "请关气泵", canAcknowledge: true }],
    })[0],
    {
      activeJobs: [{ jobId: "halt-a", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true }],
      airAlerts: [{ jobId: "air-b", target: "192.0.2.11:23", hint: "请关气泵", canAcknowledge: true }],
    },
  );
  assert.doesNotMatch(otherSpec.message, /气泵/);
});

test("审查 #3：紧急确认插队到普通弹窗之前、急停结果之后，处理完后原弹窗回到队首", async () => {
  resetDialogs();
  const unsub = subscribe(() => {});
  try {
    const pOrdinary = showConfirm("确认开刻", {
      title: "开始雕刻?",
      requireCheck: "我已在机器旁",
    });
    const ordinaryId = getCurrentDialog().id;

    const pEmergency = showConfirm("请确认停稳", {
      title: "确认设备已停稳？",
      priority: "emergency",
      defaultFocus: "cancel",
    });
    assert.equal(getCurrentDialog().title, "确认设备已停稳？", "紧急确认必须立刻插队到普通确认框之前");
    const emergencyId = getCurrentDialog().id;

    const pEstop = showEstopResult("急停 0x18 已写出", { run: 1, target: "tcp:192.0.2.10:23" });
    const estopId = getCurrentDialog().id;
    assert.equal(getCurrentDialog().id, estopId, "急停结果仍必须排在紧急确认之前");

    resolveDialog(estopId, true);
    await pEstop;
    assert.equal(getCurrentDialog().id, emergencyId, "急停结果关掉后回到紧急确认");

    resolveDialog(emergencyId, false);
    assert.equal(await pEmergency, false);
    assert.equal(getCurrentDialog().id, ordinaryId, "紧急确认结束后恢复原普通确认框");

    resolveDialog(ordinaryId, false);
    assert.equal(await pOrdinary, false);
  } finally {
    resetDialogs();
    unsub();
  }
});

test("审查 #2 & #4：useActiveJobs 严格以 acknowledged===true 与重读后端为准，不误删运行任务，真实不返回请求按超时中断", async () => {
  await withMockBrowser({}, async () => {
    let serverJobs = [{ job_id: "job-1", state: "unknown", confirm_token: "token", target: "192.0.2.10:23" }];
    let serverAir = [];
    let getFail = false;
    let getCalls = 0;
    let ackMode = "running-after"; // "running-after" | "ack-false" | "reread-fail" | "hang"

    const host = createHookHost(() =>
      useActiveJobs({
        activeJobCount: 0,
        pollMs: 60_000,
        ackTimeoutMs: 40,
        getJsonFn: async () => {
          getCalls += 1;
          if (getFail) return { ok: false, status: 500, data: { success: false, result: "read fail" } };
          return {
            ok: true,
            data: {
              success: true,
              result: {
                can_acknowledge_stop: true,
                jobs: serverJobs,
                manual_air_off_alerts: serverAir,
              },
            },
          };
        },
        postJsonFn: async (_url, _body, options = {}) => {
          if (ackMode === "hang") {
            return new Promise((resolve) => {
              const ms = Number(options.timeoutMs);
              assert.ok(ms > 0 && ms <= 200, `必须传入明确 timeoutMs，实际 ${ms}`);
              setTimeout(() => resolve({ ok: false, timedOut: true, status: 0, data: { success: false, result: "timeout" } }), ms);
            });
          }
          if (ackMode === "ack-false") {
            return { ok: true, data: { success: true, result: { acknowledged: false } } };
          }
          if (ackMode === "running-after") {
            serverJobs = [{ job_id: "job-1", workflow_id: "wf-1", state: "running", phase: "streaming", mode: "network", target: "192.0.2.10:23", lines_sent: 5, total_lines: 100 }];
            return { ok: true, data: { success: true, result: { acknowledged: true, air_off_acknowledged: false } } };
          }
          if (ackMode === "reread-fail") {
            getFail = true;
            return { ok: true, data: { success: true, result: { acknowledged: true } } };
          }
          return { ok: false, data: { success: false } };
        },
      }),
    );

    try {
      host.render({});
      await flushTick(20);
      assert.equal(host.current().jobs.length, 1);

      // (2a) 同编号已恢复运行：不得本地误删，重读后保留运行态任务
      const r1 = await host.current().acknowledgeStop(host.current().jobs[0]);
      assert.equal(r1.ok, true);
      assert.equal(host.current().jobs.length, 1, "已恢复运行的同编号任务不得被本地过滤误删");
      assert.equal(host.current().jobs[0].stateUnknown, false);
      assert.equal(host.current().jobs[0].canCancel, true);

      // (2b) 后端返回 acknowledged:false 不算成功，并重读后端
      serverJobs = [{ job_id: "job-2", state: "unknown", confirm_token: "token", target: "192.0.2.10:23" }];
      await host.current().refreshNow();
      ackMode = "ack-false";
      const getsBeforeFalse = getCalls;
      const r2 = await host.current().acknowledgeStop(host.current().jobs[0]);
      assert.equal(r2.ok, false);
      assert.match(r2.error, /状态已变化/);
      assert.ok(getCalls > getsBeforeFalse, "acknowledged:false 后必须重读最新状态");

      // (2c) acknowledged:true 但重读失败：保留红条且提示“已提交，正在重新读取”
      ackMode = "reread-fail";
      const r3 = await host.current().acknowledgeStop(host.current().jobs[0]);
      assert.equal(r3.ok, false);
      assert.match(r3.error, /已提交，正在重新读取/);
      assert.equal(host.current().jobs.length, 1, "重读失败时不得提前删掉红条");

      // (4) 真的不返回请求：走真实超时并提示“不知道有没有处理成功”，同时触发重读
      getFail = false;
      ackMode = "hang";
      const getsBeforeHang = getCalls;
      const r4 = await host.current().acknowledgeStop(host.current().jobs[0]);
      assert.equal(r4.ok, false);
      assert.equal(r4.timedOut, true);
      assert.match(r4.error, /不知道有没有处理成功/);
      await flushTick(20);
      assert.ok(getCalls > getsBeforeHang, "超时后必须立刻重读一次后端状态");
    } finally {
      host.unmount();
    }
  });
});

test("审查 #6：computeCapsuleDockLayout 电脑与手机均避让红条底边且电脑端不压急停", () => {
  const desktop = computeCapsuleDockLayout({
    originRect: { left: 1120, right: 1290, top: 10, bottom: 48, width: 170, height: 38 },
    estopRect: { left: 1304, right: 1424, top: 8, bottom: 50, width: 120, height: 42 },
    emergencyRect: { left: 140, right: 1300, top: 58, bottom: 130, width: 1160, height: 72 },
    viewport: { width: 1440, height: 900 },
    isPhone: false,
  });
  assert.ok(desktop.top >= 138, `电脑端面板 top 须低于红条底边 + 8px（实际 ${desktop.top}）`);
  assert.ok(desktop.top + desktop.maxHeight <= 900 - 14);

  const phone = computeCapsuleDockLayout({
    originRect: { left: 14, right: 200, top: 62, bottom: 96, width: 186, height: 34 },
    estopRect: { left: 290, right: 376, top: 8, bottom: 52, width: 86, height: 44 },
    emergencyRect: { left: 8, right: 382, top: 100, bottom: 252, width: 374, height: 152 },
    viewport: { width: 390, height: 844 },
    isPhone: true,
  });
  assert.ok(phone.top >= 260, `手机端面板 top 须低于红条底边 + 8px（实际 ${phone.top}）`);
  assert.ok(phone.top + phone.maxHeight <= 844 - 14);
});

test("审查 #7：emergencyAnnouncementKey 在同任务新增气泵危险时变化，但仅补齐机器名或改计数不变", () => {
  const plain = deriveEmergencyAlerts({
    activeJobs: [{ jobId: "job-1", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true }],
    airAlerts: [],
  })[0];
  const withName = deriveEmergencyAlerts({
    activeJobs: [{ jobId: "job-1", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true }],
    airAlerts: [],
    resolveMachineName: () => "客厅雕刻机",
  })[0];
  const withAir = deriveEmergencyAlerts({
    activeJobs: [{ jobId: "job-1", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true }],
    airAlerts: [{ jobId: "job-1", target: "192.0.2.10:23", hint: "请关气泵", canAcknowledge: true }],
  })[0];

  assert.equal(emergencyAnnouncementKey(plain), emergencyAnnouncementKey(withName), "仅补齐机器名不得重播");
  assert.notEqual(emergencyAnnouncementKey(plain), emergencyAnnouncementKey(withAir), "同任务新增气泵危险必须重新播报并防连点");
});

test("审查 #8：useHomeData.unlockAlarm 允许解除时确认后恰好发一次请求（不被自己忙碌态拦截），有运行任务时 0 次", async () => {
  resetDialogs();
  const unexpectedAlerts = [];
  const unsub = subscribe((cur) => {
    if (cur && cur.kind === "alert") {
      unexpectedAlerts.push(cur.title);
      queueMicrotask(() => resolveDialog(cur.id, true));
    }
  });
  await withMockBrowser({}, async () => {
    const safePosts = [];
    let currentJobs = [];
    const connStatus = {
      connected: true,
      checkedAt: 1766500000,
      deferredHandshake: false,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Alarm", raw: "<Alarm>", target_key: "network:192.0.2.10:23" },
    };
    const connForm = { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" };

    const host = createHookHost((props) =>
      useHomeData({
        connectionStatus: connStatus,
        connectionForm: connForm,
        dryRunStatus: null,
        activeJobsState: { jobs: props.jobs, airAlerts: [] },
        enabled: false,
        postJsonFn: async (path, body) => {
          if (path === "/api/safe-action") safePosts.push(body);
          return { ok: true, data: { success: true, result: "已解锁" } };
        },
      }),
    );

    try {
      // 1. 允许解除：确认框展示目标机器、默认焦点取消，确认后恰好发出 1 次 unlock 请求
      host.render({ jobs: currentJobs });
      assert.equal(host.current().unlockDisabled, false);
      const unlockPromise = host.current().unlockAlarm({ unlockToken: "alarm",
        machineLabel: "客厅雕刻机（192.0.2.10:23）",
      });
      await flushTick(10);
      const dlg = getCurrentDialog();
      assert.ok(dlg, "解除报警必须先弹出确认框");
      assert.equal(dlg.defaultFocus, "cancel");
      assert.equal(dlg.priority, "emergency");
      assert.deepEqual(dlg.items, [{ label: "目标机器", value: "客厅雕刻机（192.0.2.10:23）", mono: false }]);

      // 模拟 React 因 onWorkingChange("unlock") 触发重渲染（正是旧代码自拦截的根因）
      host.render({ jobs: currentJobs });
      resolveDialog(dlg.id, true);
      const res = await unlockPromise;
      assert.deepEqual(unexpectedAlerts, [], "不应弹出任何自拦截提示");
      assert.equal(res.ok, true, `允许解除时确认后必须成功发出请求，实际：${JSON.stringify(res)}`);
      assert.equal(safePosts.length, 1, "允许解除时必须恰好发一次 unlock 请求");
      assert.equal(safePosts[0].action, "unlock");
      assert.equal(safePosts[0].confirmed, true);
      assert.equal(safePosts[0].unlock_token, "alarm");

      // 2. 有运行任务在跑：按钮禁用且发出 0 次请求
      currentJobs = [{ jobId: "run-1", workflowId: "wf-1", stateUnknown: false, target: "192.0.2.10:23" }];
      host.render({ jobs: currentJobs });
      assert.equal(host.current().unlockDisabled, true);
      const blockedRes = await host.current().unlockAlarm({ unlockToken: "alarm", machineLabel: "客厅雕刻机（192.0.2.10:23）" });
      assert.equal(blockedRes.ok, false);
      assert.equal(safePosts.length, 1, "有任务在跑时不得发出 unlock 请求");
    } finally {
      host.unmount();
    }
  });
  resetDialogs();
  unsub();
});

test("清单 #5/#11/#16：失败原因就地显示、忙碌锁按钮、含读屏播报区与机器名格式化", () => {
  assert.equal(formatEmergencyMachineLabel("客厅机", "192.0.2.10:23"), "客厅机（192.0.2.10:23）");
  assert.equal(formatEmergencyMachineLabel("192.0.2.10:23", "192.0.2.10:23"), "192.0.2.10:23");
  assert.equal(formatEmergencyMachineLabel("", "network:192.0.2.10:23"), "192.0.2.10:23");
  assert.doesNotMatch(sanitizeAirOffHint("连接中断，软件无法确保已发送 M9 关闭气泵"), /\bM9\b/);

  const items = deriveEmergencyAlerts({
    airAlerts: [{ jobId: "air-1", target: "192.0.2.10:23", hint: "请手动关闭气泵", canAcknowledge: true }],
    resolveMachineName: () => "客厅机",
  });
  const html = renderToStaticMarkup(
    React.createElement(EmergencyAlertBar, {
      items,
      busyId: "air-off:air-1",
      errorsById: { "air-off:air-1": "请求超时，请重试" },
    }),
  );
  assert.match(html, /data-testid="emergency-alert-live"/);
  assert.match(html, /请求超时，请重试/);
  assert.match(html, /客厅机（192\.0\.2\.10:23）/);
  assert.match(html, /disabled=""/);
});

test("第 2 轮 #4 & #5：确认不占用任务控制 busy；refreshNow 被新轮询接替时等待最新结果不误报失败", async () => {
  await withMockBrowser({}, async ({ win }) => {
    let serverJobs = [{ job_id: "job-r2-5", state: "unknown", confirm_token: "token", target: "192.0.2.10:23" }];
    let getSeq = 0;
    let holdSecondGet = null;
    let releaseAck = null;

    const host = createHookHost(() =>
      useActiveJobs({
        activeJobCount: 0,
        pollMs: 60_000,
        getJsonFn: async (_url, options = {}) => {
          const seq = ++getSeq;
          if (seq === 2) {
            return new Promise((resolve) => {
              holdSecondGet = () => resolve({ ok: true, data: { success: true, result: { can_acknowledge_stop: true, jobs: serverJobs, manual_air_off_alerts: [] } } });
              options.signal?.addEventListener("abort", () => {
                resolve({ ok: false, status: 0, data: { success: false, result: "aborted" } });
              }, { once: true });
            });
          }
          return {
            ok: true,
            data: {
              success: true,
              result: {
                can_acknowledge_stop: true,
                jobs: serverJobs,
                manual_air_off_alerts: [],
              },
            },
          };
        },
        postJsonFn: async () => {
          await new Promise((resolve) => { releaseAck = resolve; });
          serverJobs = [];
          return { ok: true, data: { success: true, result: { acknowledged: true, air_off_acknowledged: false } } };
        },
      }),
    );

    try {
      host.render({});
      await flushTick(20);
      assert.equal(host.current().jobs.length, 1);

      // (#4) 确认请求与重读挂起期间，任务控制 busy 必须保持 false，独立 ackBusy 为 true
      const ackPromise = host.current().acknowledgeStop(host.current().jobs[0]);
      await flushTick(10);
      assert.equal(host.current().busy, false, "红条确认不得占用任务控制的 busy");
      assert.equal(host.current().ackBusy, true, "红条确认应使用独立的 ackBusy");

      // 放行 POST，进入重读 GET #2（挂起），期间触发一次 JOB_WAKEUP_EVENT 启动 GET #3 接替 GET #2
      releaseAck();
      await flushTick(10);
      assert.equal(typeof holdSecondGet, "function", "应进入重读 GET #2");
      assert.equal(host.current().busy, false, "重读期间任务控制 busy 仍须保持 false");

      win.dispatchEvent(new Event(JOB_WAKEUP_EVENT));
      const ackRes = await ackPromise;
      assert.equal(ackRes.ok, true, `重读被新轮询接替时必须等待最新结果并判成功，实际：${JSON.stringify(ackRes)}`);
      assert.equal(host.current().jobs.length, 0);
      assert.equal(host.current().ackBusy, false);

      assert.equal(await host.current().refreshNow(), true);
    } finally {
      host.unmount();
    }
  });
});

test("第 2 轮顺手：单机急停确认框排在红条确认前；输入框被插队后保留草稿值", async () => {
  resetDialogs();
  const unsub = subscribe(() => {});
  try {
    // 1. 单机急停确认框（confirmsEstop:true）打开时，红条确认入队后急停确认仍在队首
    const pEstopConfirm = showConfirm("急停会立刻发 0x18", {
      title: "急停？",
      danger: true,
      confirmsEstop: true,
      confirmText: "急停",
    });
    const estopConfirmId = getCurrentDialog().id;

    const pEmergency = showConfirm("请确认停稳", {
      title: "确认设备已停稳？",
      priority: "emergency",
      defaultFocus: "cancel",
    });
    assert.equal(
      getCurrentDialog().id,
      estopConfirmId,
      "单机急停确认框打开时点红条，急停确认必须仍在最前",
    );
    resolveDialog(estopConfirmId, false);
    assert.equal(await pEstopConfirm, false);
    const emgDlg = getCurrentDialog();
    assert.equal(emgDlg.title, "确认设备已停稳？");
    resolveDialog(emgDlg.id, false);
    assert.equal(await pEmergency, false);

    // 2. 反过来：红条确认开着时，单机急停确认也能插到红条确认之前
    const pEmg2 = showConfirm("请确认停稳", { title: "红条确认", priority: "emergency" });
    const pEstop2 = showConfirm("急停？", { title: "单机急停", confirmsEstop: true, danger: true });
    assert.equal(getCurrentDialog().title, "单机急停", "单机急停确认优先级必须高于红条确认");
    resolveDialog(getCurrentDialog().id, false);
    await pEstop2;
    resolveDialog(getCurrentDialog().id, false);
    await pEmg2;

    // 3. 输入框弹窗记录草稿后被红条确认插队，结束后回到原输入框且已输入内容保留
    const pPrompt = showPrompt("输入串口号", { title: "手动输入串口号", defaultValue: "COM3" });
    const promptDlg = getCurrentDialog();
    const { setDialogDraftValue } = await ssrLoadModule("/src/ui/appDialog.js");
    assert.equal(typeof setDialogDraftValue, "function");
    setDialogDraftValue(promptDlg.id, "COM9");
    const pEmg3 = showConfirm("请确认关气泵", { title: "确认已关闭气泵？", priority: "emergency" });
    assert.equal(getCurrentDialog().title, "确认已关闭气泵？");
    resolveDialog(getCurrentDialog().id, false);
    await pEmg3;
    const restored = getCurrentDialog();
    assert.equal(restored.id, promptDlg.id);
    assert.equal(restored.draftValue, "COM9", "输入框被红条确认插队后，已输入内容必须保留");
    resolveDialog(restored.id, restored.draftValue);
    assert.equal(await pPrompt, "COM9");
  } finally {
    resetDialogs();
    unsub();
  }
});

const { announceEstopPressed, onEstopPressed } = await ssrLoadModule("/src/shared/job/estopBus.js");
const { abandonDialogs } = await ssrLoadModule("/src/ui/appDialog.js");
const { refreshDesktopSession, clearDesktopSession } = await ssrLoadModule("/src/shared/api/authSession.js");

for (const kind of ["halt", "alarm"]) {
  test(`红条 ${kind} 直交原凭证，急停作废、会话刷新超时不补发，409 就地重读`, { timeout: 10000 }, async () => {
    await withMockBrowser({}, async ({ win }) => {
      const calls = [];
      const reads = [];
      const oldFetch = globalThis.fetch;
      const unsub = subscribe(() => {});
      const off = onEstopPressed(abandonDialogs);
      const target = "192.0.2.10:23";
      let token = "first";
      let rejected = false;
      let hung = false;
      let release;
      const session = "a".repeat(64);
      win.__TAURI__ = { core: { invoke: async () => session } };
      globalThis.fetch = async (path, init) => {
        if (path === "/api/jobs/stop-targets") {
          reads.push(token);
          const jobs = kind === "halt" ? [{ job_id: "one", target, state: "unknown", confirm_token: token, clears_stop: true, clears_air: token === "changed" }] : [];
          return Response.json({ success: true, result: { jobs, manual_air_off_alerts: [], can_acknowledge_stop: true } });
        }
        if (path === "/api/machines") return Response.json({ success: true, result: { machines: [] } });
        calls.push({ body: JSON.parse(init.body), reads: reads.length });
        if (hung) return new Promise(() => {});
        return Response.json({ success: false, result: "机器没有回应，请检查连接", detail: { error_code: rejected ? "desktop_session_invalid" : "state_changed" } }, { status: rejected ? 403 : 409 });
      };
      const connectionStatus = {
        connected: true, checkedAt: 1, targetKey: "network:" + target,
        liveStatus: { state: "Alarm", target_key: "network:" + target, unlock_token: "alarm" },
      };
      const host = createHookHost(() => {
        const jobs = useActiveJobs({ activeJobCount: 0, pollMs: 60000, ackTimeoutMs: 180 });
        const homeData = useHomeData({
          connectionStatus, connectionForm: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" },
          activeJobsState: jobs, enabled: false, unlockTimeoutMs: 180,
        });
        const alerts = useEmergencyAlerts({ activeJobs: jobs.jobs, airAlerts: jobs.airAlerts, connectionStatus, homeData });
        return { jobs, alerts, homeData };
      });
      const open = () => {
        const { alerts } = host.current();
        const entry = alerts.items.find((item) => item.kind === kind);
        assert.ok(entry);
        return alerts.onAction(entry);
      };
      try {
        host.render({});
        await flushTick(20);
        const first = open();
        assert.equal(getCurrentDialog().defaultFocus, "cancel");
        announceEstopPressed();
        await first;
        assert.equal(getCurrentDialog(), null);
        const second = open();
        resolveDialog(getCurrentDialog().id, true);
        announceEstopPressed();
        await second;
        assert.equal(calls.length, 0);

        const third = open();
        token = "changed";
        const before = reads.length;
        resolveDialog(getCurrentDialog().id, true);
        await third;
        await flushTick();
        assert.equal(calls.length, 1);
        assert.equal(calls[0].reads, before, "提交前不得预读");
        assert.equal(kind === "halt" ? calls[0].body.confirm_token : calls[0].body.unlock_token, kind === "halt" ? "first" : "alarm");
        assert.ok(reads.length > before);
        if (kind === "alarm") {
          assert.equal(host.current().alerts.unlockNotice?.title, "刚才的解锁没有执行：机器没有回应，请检查连接");
          assert.deepEqual(host.current().alerts.errorsById, {});
        } else {
          assert.ok(Object.values(host.current().alerts.errorsById).includes("状态刚变了，请重新核对"));
        }
        assert.equal(getCurrentDialog(), null);

        rejected = true;
        await refreshDesktopSession();
        win.__TAURI__.core.invoke = () => new Promise((resolve) => { release = () => resolve(session); });
        const fourth = open();
        if (kind === "halt") assert.match(getCurrentDialog().message, /气泵已手动关闭/);
        resolveDialog(getCurrentDialog().id, true);
        await flushTick(20);
        assert.equal(typeof release, "function");
        announceEstopPressed();
        release();
        await fourth;
        assert.equal(calls.length, 2, "急停后不可补发被拒绝的请求");

        const fifth = open();
        resolveDialog(getCurrentDialog().id, true);
        await fifth;
        await flushTick();
        assert.equal(host.current().jobs.ackBusy, false);
        assert.equal(host.current().alerts.busyId, "");
        assert.equal(host.current().homeData.busyAction, "");
        if (kind === "alarm") {
          assert.equal(host.current().alerts.unlockNotice?.title, "刚才的解锁不知道有没有执行，请到机器旁确认");
          assert.deepEqual(host.current().alerts.errorsById, {});
        } else {
          assert.match(Object.values(host.current().alerts.errorsById).join(), /不知道有没有处理成功/);
        }
        release();
        await flushTick(20);
        assert.equal(calls.length, 3, "超时后会话恢复不可再发");

        hung = true;
        const beforeHang = reads.length;
        const sixth = open();
        resolveDialog(getCurrentDialog().id, true);
        await sixth;
        await flushTick();
        assert.equal(calls.length, 4, "请求一直无响应也只发一次");
        assert.ok(reads.length > beforeHang);
        assert.equal(host.current().jobs.ackBusy, false);
        assert.equal(host.current().alerts.busyId, "");
        assert.equal(host.current().homeData.busyAction, "");
        if (kind === "alarm") {
          assert.equal(host.current().alerts.unlockNotice?.title, "刚才的解锁不知道有没有执行，请到机器旁确认");
          assert.deepEqual(host.current().alerts.errorsById, {});
        } else {
          assert.match(Object.values(host.current().alerts.errorsById).join(), /不知道有没有处理成功/);
        }
      } finally {
        release?.();
        off();
        unsub();
        resetDialogs();
        clearDesktopSession();
        host.unmount();
        globalThis.fetch = oldFetch;
      }
    });
  });
}

for (const reason of ["机器当前没有报警", "机器刚刚又报了警，请重新核对", "握手失败", "请求异常", "超时"]) {
  test(`解锁失败只显示短提示，Run 和再次报警不影响提示：${reason}`, async () => {
    await withMockBrowser({}, async () => {
      const oldFetch = globalThis.fetch;
      globalThis.fetch = async () => Response.json({ success: true, result: { machines: [] } });
      const pending = {};
      pending.promise = new Promise((resolve, reject) => Object.assign(pending, { resolve, reject }));
      const homeData = { unlockAlarm: () => pending.promise };
      const activeJobs = [];
      const airAlerts = [];
      const host = createHookHost((connectionStatus) => useEmergencyAlerts({
        homeData, activeJobs, airAlerts, connectionStatus,
      }));
      const render = (state) => host.render({ connected: true, liveStatus: { state, target_key: "network:192.0.2.10:23" } });
      try {
        render("Alarm");
        await flushTick();
        const item = host.current().items[0];
        const done = host.current().onAction(item);
        if (reason !== "机器当前没有报警") render("Run");
        if (reason === "请求异常") pending.reject(new Error(reason));
        else pending.resolve({ ok: false, error: reason, timedOut: reason === "超时", stateChanged: reason.startsWith("机器") });
        await done;
        await flushTick();
        const notice = host.current().unlockNotice;
        assert.ok(notice?.title.startsWith("刚才的解锁"));
        assert.ok(notice.title.includes(reason === "超时" ? "不知道有没有执行" : reason));
        assert.equal(notice.detail, item.machineLabel);
        for (const state of ["Idle", "Alarm", "Run", "Alarm"]) {
          render(state);
          assert.deepEqual(host.current().errorsById, {});
          assert.equal(host.current().unlockNotice, notice);
        }
        homeData.unlockAlarm = async () => ({ cancelled: true });
        await host.current().onAction(item);
        await flushTick();
        assert.equal(host.current().unlockNotice, null);
      } finally {
        host.unmount();
        globalThis.fetch = oldFetch;
      }
    });
  });
}

test("解锁提示固定 6 秒，确认关气泵只更新该条错误", async (t) => {
  await withMockBrowser({}, async () => {
    const oldFetch = globalThis.fetch;
    globalThis.fetch = async () => Response.json({ success: true, result: { machines: [] } });
    const target = "network:192.0.2.10:23";
    const host = createHookHost(() => useEmergencyAlerts({
      connectionStatus: { connected: true, liveStatus: { state: "Alarm", target_key: target } },
      airAlerts: [{ jobId: "air", target }],
      homeData: {
        unlockAlarm: async () => ({ ok: false, error: "握手失败" }),
        confirmEmergency: async () => ({ ok: false, error: "请重新核对" }),
      },
    }));
    try {
      host.render({});
      await flushTick();
      t.mock.timers.enable({ apis: ["setTimeout"] });
      const [air, alarm] = host.current().items;
      await host.current().onAction(alarm);
      t.mock.timers.tick(3000);
      await host.current().onAction(air);
      t.mock.timers.tick(2999);
      await Promise.resolve();
      assert.match(host.current().unlockNotice.title, /握手失败/);
      assert.deepEqual(host.current().errorsById, { [air.id]: "请重新核对" });
      t.mock.timers.tick(1);
      await Promise.resolve();
      assert.equal(host.current().unlockNotice, null);
    } finally {
      t.mock.timers.reset();
      host.unmount();
      globalThis.fetch = oldFetch;
    }
  });
});

test("两边都有凭证时只按凭证配对，没有凭证时按原来的规则合并", () => {
  const startedAt = Math.floor(new Date(2027, 0, 2, 8, 5, 0).getTime() / 1000);
  const split = deriveEmergencyAlerts({
    activeJobs: [
      { jobId: "same", stateUnknown: true, target: "192.0.2.2:23", confirmToken: "tok-b", recovered: false },
    ],
    airAlerts: [
      { jobId: "same", target: "192.0.2.1:23", confirmToken: "tok-a", hint: "甲机气泵" },
      { jobId: "same", target: "192.0.2.2:23", confirmToken: "tok-b", hint: "乙机气泵" },
    ],
  });
  assert.equal(split.length, 2);
  const halt = split.find((item) => item.kind === "halt");
  const air = split.find((item) => item.kind === "air-off");
  assert.equal(halt.includesAirOff, true);
  assert.equal(halt.target, "192.0.2.2:23");
  assert.equal(air.target, "192.0.2.1:23");

  const fromAir = deriveEmergencyAlerts({
    activeJobs: [
      { jobId: "same", stateUnknown: true, target: "192.0.2.1:23", confirmToken: "same-tok", recovered: false },
    ],
    airAlerts: [
      { jobId: "same", target: "192.0.2.1:23", confirmToken: "same-tok", recovered: true, startedAt, hint: "气泵" },
    ],
  });
  assert.equal(fromAir.length, 1);
  assert.match(fromAir[0].detail, /上次关闭前未确认/);

  const prefer = deriveEmergencyAlerts({
    activeJobs: [
      { jobId: "same", stateUnknown: true, target: "192.0.2.1:23", confirmToken: "keep" },
    ],
    airAlerts: [
      { jobId: "same", target: "192.0.2.1:23", confirmToken: "keep", hint: "对上的" },
      { jobId: "same", target: "192.0.2.1:23", confirmToken: "other", hint: "没对上" },
    ],
  });
  assert.equal(prefer.length, 2);
  assert.equal(prefer.find((item) => item.kind === "halt").airAlert.confirmToken, "keep");
  assert.equal(prefer.find((item) => item.kind === "air-off").alert.confirmToken, "other");

  const oneSided = deriveEmergencyAlerts({
    activeJobs: [{ jobId: "same", stateUnknown: true }],
    airAlerts: [{ jobId: "same", target: "192.0.2.1:23", hint: "有地址" }],
  });
  assert.equal(oneSided.length, 1);
  assert.equal(oneSided[0].includesAirOff, true);
  assert.equal(oneSided[0].airAlert.hint, "有地址");

  const legacy = deriveEmergencyAlerts({
    activeJobs: [{ jobId: "same", stateUnknown: true }],
    airAlerts: [
      { jobId: "same", hint: "先" },
      { jobId: "same", hint: "后" },
    ],
  });
  assert.equal(legacy.length, 1);
  assert.equal(legacy[0].includesAirOff, true);
  assert.equal(legacy[0].airAlert.hint, "后");
});

test("乙机停机与甲机同编号气泵凭证不同时两条都在，甲机地址仍可见", () => {
  const items = deriveEmergencyAlerts({
    activeJobs: [
      { jobId: "same", stateUnknown: true, target: "192.0.2.2:23", confirmToken: "y" },
    ],
    airAlerts: [
      { jobId: "same", target: "192.0.2.1:23", confirmToken: "x", hint: "甲机气泵" },
    ],
  });
  assert.equal(items.length, 2);
  const halt = items.find((item) => item.kind === "halt");
  const air = items.find((item) => item.kind === "air-off");
  assert.equal(halt.includesAirOff, false);
  assert.equal(halt.target, "192.0.2.2:23");
  assert.equal(air.target, "192.0.2.1:23");
  assert.match(air.detail, /甲机气泵/);
});

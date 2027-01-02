import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

const {
  deriveEmergencyAlerts,
  emergencyAnnouncementKey,
  formatEmergencyMachineLabel,
  resolveEmergencyConfirmSpec,
  sanitizeAirOffHint,
  targetsMatchCanonical,
  validateEmergencyConfirmStillValid,
} = await ssrLoadModule("/src/shared/alerts/emergencyAlerts.js");
const { EmergencyAlertBar } = await ssrLoadModule("/src/app/EmergencyAlertBar.jsx");
const {
  getCurrentDialog,
  resetDialogs,
  resolveDialog,
  showConfirm,
  showEstopResult,
  subscribe,
} = await ssrLoadModule("/src/ui/appDialog.js");
const { computeCapsuleDockLayout } = await ssrLoadModule("/src/ui/capsuleMorph.js");
const { useActiveJobs } = await ssrLoadModule("/src/jobs/useActiveJobs.js");
const { useHomeData } = await ssrLoadModule("/src/features/home/useHomeData.js");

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

test("同 jobId 停机未确认 + 气泵未关合为一条（第 1 档），确认框带目标机器清单且默认焦点在取消", () => {
  const activeJobs = [
    { jobId: "job-same", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true },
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

test("异 jobId 同机器规范匹配与异机隔离：停稳写明含气泵，只确认气泵不涉及停稳", () => {
  assert.equal(targetsMatchCanonical("network:192.0.2.10:23", "192.0.2.10:23"), true);
  assert.equal(targetsMatchCanonical("NETWORK:192.0.2.10", "tcp://192.0.2.10:23/"), true);
  assert.equal(targetsMatchCanonical("network:MyHost.Local:23", "myhost.local"), true);
  assert.equal(targetsMatchCanonical("network:[FE80::1]:23", "[fe80::1]"), true);
  assert.equal(targetsMatchCanonical("serial:com3:115200", "COM3@115200"), true);
  assert.equal(targetsMatchCanonical("serial://\\\\.\\com3@115200", "serial:COM3:115200"), true);
  assert.equal(targetsMatchCanonical("serial:com3", "\\\\.\\COM3"), true);
  assert.equal(targetsMatchCanonical("192.0.2.10:23", "192.0.2.11:23"), false);

  const activeJobs = [
    { jobId: "halt-1", stateUnknown: true, target: "NETWORK:192.0.2.10", canAcknowledgeStop: true },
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

test("审查 #1：确认框打开期间状态变化（新增同任务/同机气泵、任务恢复、不可确认、换目标）必须拦截提交", () => {
  const initialJobs = [{ jobId: "halt-1", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true }];
  const [haltItem] = deriveEmergencyAlerts({ activeJobs: initialJobs, airAlerts: [] });
  const initialSpec = resolveEmergencyConfirmSpec(haltItem, { activeJobs: initialJobs, airAlerts: [] });

  // 1. 状态未变 → 允许提交
  assert.equal(
    validateEmergencyConfirmStillValid(haltItem, initialSpec, { activeJobs: initialJobs, airAlerts: [] }).valid,
    true,
  );
  // 2. 弹窗期间同一任务新增气泵未关 → 规格改变，拦截
  const withSameJobAir = validateEmergencyConfirmStillValid(haltItem, initialSpec, {
    activeJobs: initialJobs,
    airAlerts: [{ jobId: "halt-1", target: "192.0.2.10:23", hint: "请关气泵", canAcknowledge: true }],
  });
  assert.equal(withSameJobAir.valid, false);
  assert.match(withSameJobAir.error, /状态刚变了/);

  // 3. 弹窗期间同一台机器新增异编号气泵未关 → 确认范围改变，拦截
  const withSameMachineAir = validateEmergencyConfirmStillValid(haltItem, initialSpec, {
    activeJobs: initialJobs,
    airAlerts: [{ jobId: "air-2", target: "NETWORK:192.0.2.10", hint: "请关气泵", canAcknowledge: true }],
  });
  assert.equal(withSameMachineAir.valid, false);

  // 4. 弹窗期间任务已不在未知态（例如恢复运行） → 拦截
  const resumed = validateEmergencyConfirmStillValid(haltItem, initialSpec, {
    activeJobs: [{ jobId: "halt-1", stateUnknown: false, target: "192.0.2.10:23", canAcknowledgeStop: false }],
    airAlerts: [],
  });
  assert.equal(resumed.valid, false);

  // 5. 弹窗期间变为不可确认 → 拦截
  const becameReadOnly = validateEmergencyConfirmStillValid(haltItem, initialSpec, {
    activeJobs: [{ jobId: "halt-1", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: false }],
    airAlerts: [],
  });
  assert.equal(becameReadOnly.valid, false);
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
    let serverJobs = [{ job_id: "job-1", state: "unknown", target: "192.0.2.10:23" }];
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
      serverJobs = [{ job_id: "job-2", state: "unknown", target: "192.0.2.10:23" }];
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
      const unlockPromise = host.current().unlockAlarm({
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

      // 2. 有运行任务在跑：按钮禁用且发出 0 次请求
      currentJobs = [{ jobId: "run-1", workflowId: "wf-1", stateUnknown: false, target: "192.0.2.10:23" }];
      host.render({ jobs: currentJobs });
      assert.equal(host.current().unlockDisabled, true);
      const blockedRes = await host.current().unlockAlarm({ machineLabel: "客厅雕刻机（192.0.2.10:23）" });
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

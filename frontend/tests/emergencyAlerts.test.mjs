import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";

const {
  deriveEmergencyAlerts,
  formatEmergencyMachineLabel,
  resolveEmergencyConfirmSpec,
  sanitizeAirOffHint,
  targetsMatchCanonical,
} = await ssrLoadModule("/src/shared/alerts/emergencyAlerts.js");
const { EmergencyAlertBar } = await ssrLoadModule("/src/app/EmergencyAlertBar.jsx");

test("排序与去重：停机未确认(1) > 手动关气泵(2) > 机器报警(3)，同类按先来后到稳定不跳动", () => {
  const order = new Map();
  // 第一轮先来 机器 B 的气泵未关 和 机器 A 的报警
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

  // 第二轮：新增 机器 A 的停机未确认（最急）和 机器 A 的气泵未关（晚于机器 B）
  const round2 = deriveEmergencyAlerts({
    activeJobs: [{ jobId: "halt-a", workflowId: "wf-a", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true }],
    airAlerts: [
      { jobId: "air-a", target: "192.0.2.10:23", hint: "请关闭气泵", canAcknowledge: true },
      { jobId: "air-b", target: "192.0.2.11:23", hint: "请关闭气泵", canAcknowledge: true },
    ],
    connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23", liveStatus: { state: "Alarm" } },
    orderTracker: order,
    resolveMachineName: (t) => (t.includes(".10") ? "客厅机" : t.includes(".11") ? "书房机" : ""),
  });
  // halt(1) 最前；air-off(2) 中 air-b 先出现故排在 air-a 前面，即使输入数组把 air-a 放前面也不跳动；alarm(3) 最后
  assert.deepEqual(round2.map((x) => x.id), [
    "halt:halt-a",
    "air-off:air-b",
    "air-off:air-a",
    "alarm:192.0.2.10:23",
  ]);
});

test("清单 #1/#2/#3：可续雕的温和取消不进停机未确认红条；多台机器全部保留不吞条", () => {
  const res = deriveEmergencyAlerts({
    activeJobs: [
      { jobId: "wf-gentle", workflowId: "wf-gentle", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true },
      { jobId: "halt-1", workflowId: "wf-1", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true },
      { jobId: "halt-2", workflowId: "wf-2", stateUnknown: true, target: "192.0.2.11:23", canAcknowledgeStop: true },
    ],
    recentWorks: [
      {
        workflow_id: "wf-gentle",
        status: "cancelled",
        send_result: {
          can_resume: true,
          resume_boundary_source: "device_hold_ln",
          resumable_from_line: 30,
          lines_completed: 30,
          lines_sent: 30,
          total_lines: 100,
        },
      },
    ],
    dryRunEnabled: false,
    estopCount: 0,
  });
  assert.deepEqual(res.map((x) => x.id), ["halt:halt-1", "halt:halt-2"]);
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

test("返工 1：同 jobId 同时有停机未确认与气泵未关时合为一条（第 1 档），标题说明与确认框均写全两件事", () => {
  const activeJobs = [
    { jobId: "job-same", workflowId: "wf-same", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true },
  ];
  const airAlerts = [
    { jobId: "job-same", target: "NETWORK:192.0.2.10:23", hint: "连接中断，请手动关闭气泵", canAcknowledge: true },
  ];
  const items = deriveEmergencyAlerts({ activeJobs, airAlerts, estopCount: 0 });
  assert.equal(items.length, 1, "同 jobId 两类提醒必须合为 1 条，避免点气泵顺手清掉停稳");
  assert.equal(items[0].id, "halt:job-same");
  assert.equal(items[0].priority, 1);
  assert.equal(items[0].includesAirOff, true);
  assert.match(items[0].title, /停机结果未确认.*气泵/);
  assert.match(items[0].detail, /激光已熄灭.*激光头.*停稳.*气泵已手动关闭/);
  assert.equal(items[0].actionLabel, "已确认停稳并关气泵");

  const spec = resolveEmergencyConfirmSpec(items[0], { activeJobs, airAlerts });
  assert.match(spec.message, /激光已熄灭/);
  assert.match(spec.message, /激光头已完全停稳/);
  assert.match(spec.message, /气泵已手动关闭/);
  assert.equal(spec.confirmText, "已确认停稳并关气泵");

  // 纯停稳（无同任务/同机气泵）按钮统一为「已确认停稳」
  const plain = deriveEmergencyAlerts({ activeJobs, airAlerts: [] });
  assert.equal(plain[0].actionLabel, "已确认停稳");
  assert.equal(resolveEmergencyConfirmSpec(plain[0], { activeJobs, airAlerts: [] }).confirmText, "已确认停稳");
});

test("返工 2：可续雕温和取消未进停稳红条，但同 jobId 气泵提醒对应任务仍为 stateUnknown 时确认框写全停稳与气泵", () => {
  const activeJobs = [
    { jobId: "wf-gentle", workflowId: "wf-gentle", stateUnknown: true, target: "192.0.2.10:23", canAcknowledgeStop: true },
  ];
  const recentWorks = [
    {
      workflow_id: "wf-gentle",
      status: "cancelled",
      send_result: {
        can_resume: true,
        resume_boundary_source: "device_hold_ln",
        resumable_from_line: 30,
        lines_completed: 30,
        lines_sent: 30,
        total_lines: 100,
      },
    },
  ];
  const airAlerts = [
    { jobId: "wf-gentle", target: "192.0.2.10:23", hint: "请手动关闭气泵", canAcknowledge: true },
  ];
  const items = deriveEmergencyAlerts({ activeJobs, airAlerts, recentWorks });
  assert.equal(items.length, 1);
  assert.equal(items[0].kind, "air-off");
  assert.equal(items[0].alsoClearsStopOnConfirm, true);

  const spec = resolveEmergencyConfirmSpec(items[0], { activeJobs, airAlerts });
  assert.match(spec.message, /激光已熄灭/);
  assert.match(spec.message, /激光头已完全停稳/);
  assert.match(spec.message, /气泵已手动关闭/);
});

test("返工 3：不同 jobId 同机器（含前缀/大小写/缺省端口/串口）——确认停稳写明含气泵，只确认气泵不涉及停稳", () => {
  assert.equal(targetsMatchCanonical("network:192.0.2.10:23", "192.0.2.10:23"), true);
  assert.equal(targetsMatchCanonical("NETWORK:192.0.2.10", "tcp://192.0.2.10:23/"), true);
  assert.equal(targetsMatchCanonical("network:MyHost.Local:23", "myhost.local"), true);
  assert.equal(targetsMatchCanonical("network:[FE80::1]:23", "[fe80::1]"), true);
  assert.equal(targetsMatchCanonical("serial:com3:115200", "COM3@115200"), true);
  assert.equal(targetsMatchCanonical("serial://\\\\.\\com3@115200", "serial:COM3:115200"), true);
  assert.equal(targetsMatchCanonical("serial:com3", "\\\\.\\COM3"), true);
  assert.equal(targetsMatchCanonical("192.0.2.10:23", "192.0.2.11:23"), false);

  const activeJobs = [
    { jobId: "halt-1", workflowId: "wf-h1", stateUnknown: true, target: "NETWORK:192.0.2.10", canAcknowledgeStop: true },
  ];
  const airAlerts = [
    { jobId: "air-2", target: "192.0.2.10:23", hint: "请手动关闭气泵", canAcknowledge: true },
  ];
  const items = deriveEmergencyAlerts({ activeJobs, airAlerts });
  assert.deepEqual(items.map((x) => x.id), ["halt:halt-1", "air-off:air-2"]);
  assert.equal(items[0].alsoClearsAirOnConfirm, true);
  assert.equal(items[1].alsoClearsStopOnConfirm, false);

  const haltSpec = resolveEmergencyConfirmSpec(items[0], { activeJobs, airAlerts });
  assert.match(haltSpec.message, /激光已熄灭/);
  assert.match(haltSpec.message, /气泵已手动关闭/);

  const airSpec = resolveEmergencyConfirmSpec(items[1], { activeJobs, airAlerts });
  assert.match(airSpec.message, /气泵/);
  assert.doesNotMatch(airSpec.message, /激光已熄灭/, "只确认异编号气泵时不应宣称会清掉停稳任务");
});

test("返工 4：不同机器的停机未确认与气泵未关互不影响，各自仅问本项", () => {
  const activeJobs = [
    { jobId: "halt-a", workflowId: "wf-ha", stateUnknown: true, target: "network:192.0.2.10:23", canAcknowledgeStop: true },
  ];
  const airAlerts = [
    { jobId: "air-b", target: "network:192.0.2.11:23", hint: "请手动关闭气泵", canAcknowledge: true },
  ];
  const items = deriveEmergencyAlerts({ activeJobs, airAlerts });
  assert.deepEqual(items.map((x) => x.id), ["halt:halt-a", "air-off:air-b"]);
  assert.equal(items[0].alsoClearsAirOnConfirm, false);
  assert.equal(items[1].alsoClearsStopOnConfirm, false);

  const haltSpec = resolveEmergencyConfirmSpec(items[0], { activeJobs, airAlerts });
  assert.doesNotMatch(haltSpec.message, /气泵/);
  assert.equal(haltSpec.confirmText, "已确认停稳");

  const airSpec = resolveEmergencyConfirmSpec(items[1], { activeJobs, airAlerts });
  assert.doesNotMatch(airSpec.message, /激光已熄灭/);
  assert.equal(airSpec.confirmText, "我已关闭气泵");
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

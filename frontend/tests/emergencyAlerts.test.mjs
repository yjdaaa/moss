import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";

const {
  deriveEmergencyAlerts,
  formatEmergencyMachineLabel,
  sanitizeAirOffHint,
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
  assert.doesNotMatch(html, /已经停稳<\/span><\/button>/, "不可确认时不渲染假按钮");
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

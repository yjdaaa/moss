import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";

import {
  extractUploadedAirAssistNotice,
  formatLayerAirLabel,
  formatLayerCraftLabel,
  formatLayerSummaryRows,
  resolveActiveLayerAtPreparedLine,
  summaryDisplayWarnings,
} from "../src/shared/engrave/jobSummaryView.js";
import { resolveApprovalWarnings, workflowDetails } from "../src/shared/job/approvalState.js";
import { aiPreviewNotes } from "../src/shared/job/aiPreviewState.js";
import {
  acknowledgeAirOffPayload,
  dockPillText,
  jobsView,
  manualAirOffAlertsView,
} from "../src/shared/job/jobProgressState.js";
import {
  SEVERITY,
  applyEvents,
  detectAlerts,
  dismissAlert,
  dismissOnAction,
  emptyMemory,
  emptyStack,
  expireAlerts,
} from "../src/shared/alerts/alertsState.js";
import {
  describeMachinePeripherals,
  parseGcodeToolpath,
  resolvePoseAtLine,
  resolveTwinLayerStatus,
} from "../src/features/twin/twinState.js";
import {
  workbenchConfirmSendPrompt,
  workbenchPreviewWarnings,
  workbenchSendWarnings,
} from "../src/shared/engrave/workbenchParams.js";

const SAMPLE_LAYERS = [
  {
    index: 1,
    kind: "image",
    label: "图片雕刻",
    mode: "raster",
    power: 300,
    power_scale: 1000,
    power_percent: 30,
    feed_rate: 2400,
    passes: 1,
    air: false,
    air_command: null,
    lines: [8, 48],
  },
  {
    index: 2,
    kind: "engrave",
    label: "矢量雕刻",
    mode: "vector",
    vector_style: "fill",
    power: 450,
    power_scale: 1000,
    power_percent: 45,
    feed_rate: 1600,
    passes: 1,
    air: true,
    air_command: "M7",
    lines: [48, 72],
  },
  {
    index: 3,
    kind: "cut",
    label: "切割",
    mode: "cut",
    power: 850,
    power_scale: 1000,
    power_percent: 85,
    feed_rate: 360,
    passes: 2,
    air: true,
    air_command: "M8",
    lines: [72, 96],
  },
];

test("逐层摘要与气泵文案：刻法、功率 %、速度 mm/min、遍数、气泵 开(M8)/开(M7)/关 与切割层标记", () => {
  assert.equal(formatLayerAirLabel({ air: false, air_command: "M8" }), "关");
  assert.equal(formatLayerAirLabel({ air: true, air_command: "M8" }), "开(M8)");
  assert.equal(formatLayerAirLabel({ air: true, air_command: "m7" }), "开(M7)");
  assert.equal(formatLayerCraftLabel({ kind: "image", mode: "raster" }), "光栅扫描");
  assert.equal(formatLayerCraftLabel({ kind: "engrave", vector_style: "outline" }), "矢量轮廓");
  assert.equal(formatLayerCraftLabel({ kind: "engrave", vector_style: "fill" }), "矢量填充");
  assert.equal(formatLayerCraftLabel({ kind: "cut", mode: "cut" }), "轮廓切割");

  const rows = formatLayerSummaryRows(SAMPLE_LAYERS);
  assert.equal(rows.length, 3);

  assert.equal(rows[0].label, "图片雕刻");
  assert.equal(rows[0].craftLabel, "光栅扫描");
  assert.equal(rows[0].paramsText, "功率 30% · 2400 mm/min · 1 遍 · 气泵 关");
  assert.equal(rows[0].isCut, false);

  assert.equal(rows[1].label, "矢量雕刻");
  assert.equal(rows[1].craftLabel, "矢量填充");
  assert.equal(rows[1].paramsText, "功率 45% · 1600 mm/min · 1 遍 · 气泵 开(M7)");
  assert.equal(rows[1].isCut, false);

  assert.equal(rows[2].label, "切割");
  assert.equal(rows[2].craftLabel, "轮廓切割");
  assert.equal(rows[2].paramsText, "功率 85% · 360 mm/min · 2 遍 · 气泵 开(M8)");
  assert.equal(rows[2].isCut, true);
});

test("上传 G-code air_assist_notice 与多图层预览图反色规则（只对位图类反色，合成预览不反色）", () => {
  const uploadedNotice = "文件含气泵指令 M8，固件未报告气泵";
  const uploadedWf = {
    workflow_id: "wf-gc-1",
    source_type: "gcode",
    air_assist_notice: uploadedNotice,
    artifacts: {
      image_file: "gc-1.png",
      gcode_file: "user.gcode",
      gcode_sha256: "f".repeat(64),
      width_mm: 50,
      height_mm: 30,
      air_assist_notice: uploadedNotice,
    },
    confirmation_snapshot: {
      gcode_sha256: "f".repeat(64),
      air_assist_notice: uploadedNotice,
    },
  };

  assert.equal(extractUploadedAirAssistNotice(uploadedWf), uploadedNotice);
  assert.deepEqual(workbenchPreviewWarnings(uploadedWf), [uploadedNotice]);
  assert.deepEqual(workbenchSendWarnings({ air_assist_notice: uploadedNotice }, uploadedWf), [uploadedNotice]);
  assert.deepEqual(summaryDisplayWarnings({ warnings: [], air_assist_notice: uploadedNotice }), [uploadedNotice]);

  const confirmPrompt = workbenchConfirmSendPrompt({
    workflow: uploadedWf,
    material: "椴木",
    thickness: "3",
    targetLabel: "192.0.2.10:23",
    dimensions: { width: 50, height: 30 },
  });
  assert.match(confirmPrompt.message, /文件含气泵指令 M8，固件未报告气泵/);

  const uploadedDetails = workflowDetails(uploadedWf);
  assert.equal(uploadedDetails.airAssistNotice, uploadedNotice);
  assert.deepEqual(uploadedDetails.warnings, [uploadedNotice]);
  assert.deepEqual(
    resolveApprovalWarnings({ kind: "workflow_confirm_send", target: {} }, uploadedDetails, null),
    [uploadedNotice],
  );
  assert.deepEqual(aiPreviewNotes(uploadedWf), [uploadedNotice]);

  // 多图层合成预览（即使含光栅图片层）不得反色
  const layeredDetails = workflowDetails({
    source_type: "draw",
    artifacts: {
      mode: "layers",
      path_preview_file: "draw-layered.path.png",
      image_file: "draw-layered.png",
      raster: true,
      engraving_mode: "raster",
      width_mm: 80,
      height_mm: 60,
      time_estimate: { estimated_seconds: 95 },
      layers: SAMPLE_LAYERS,
    },
  });
  assert.equal(layeredDetails.isLayered, true);
  assert.equal(layeredDetails.previewInvert, false, "合成预览图不得反色");
  assert.equal(layeredDetails.layers.length, 3);
  assert.equal(layeredDetails.layers[2].isCut, true);

  // 单一刻法光栅位图仍保持反色
  const singleRasterDetails = workflowDetails({
    source_type: "draw",
    artifacts: {
      mode: "raster",
      path_preview_file: "draw-raster.path.png",
    },
  });
  assert.equal(singleRasterDetails.isLayered, false);
  assert.equal(singleRasterDetails.previewInvert, true);
});

test("手动关气泵提示：出现为黄色粘性需处理提示、超时与关闭操作均不消除、确认清除后同步解除", () => {
  const hint = "连接中断或停机未确认，软件无法确保已发送 M9 关闭气泵，请立即到机器旁检查并手动关闭气泵";
  const stopTargetsPayload = {
    jobs: [
      {
        job_id: "wf-air-1",
        target: "192.0.2.10:23",
        state: "unknown",
        air_assist_used: true,
        air_assist_manual_off_required: true,
        manual_air_off_hint: hint,
      },
    ],
    air_assist_manual_off_required: true,
    manual_air_off_alerts: [
      {
        job_id: "wf-air-1",
        target: "192.0.2.10:23",
        manual_air_off_hint: hint,
        created_at: 1700000000,
      },
    ],
    can_acknowledge_stop: true,
  };

  const alerts = manualAirOffAlertsView(stopTargetsPayload);
  assert.deepEqual(alerts, [
    {
      jobId: "wf-air-1",
      target: "192.0.2.10:23",
      hint,
      canAcknowledge: true,
    },
  ]);
  assert.deepEqual(acknowledgeAirOffPayload(alerts[0]), { job_id: "wf-air-1", confirmed: true });

  // 后续走边框覆盖了 uncertain_jobs（jobs 变空），manual_air_off_alerts 仍保留且胶囊文案提示关气泵
  const afterFraming = manualAirOffAlertsView({
    jobs: [],
    air_assist_manual_off_required: true,
    manual_air_off_alerts: stopTargetsPayload.manual_air_off_alerts,
    can_acknowledge_stop: true,
  });
  assert.equal(afterFraming.length, 1);
  assert.equal(dockPillText([], afterFraming), "请手动关气泵");

  // 全局醒目提示栈：黄色粘性（ACTION）、requireAck=true、超时与 dismissAlert 都不消失
  let memory = emptyMemory();
  let stack = emptyStack();
  const T0 = 1_000_000;
  const r1 = detectAlerts(memory, { manualAirOff: afterFraming }, T0);
  memory = r1.memory;
  stack = applyEvents(stack, r1.events, T0);

  const card = stack.items.find((it) => it.key === "manual-air-off");
  assert.ok(card, "应生成 manual-air-off 醒目提示");
  assert.equal(card.severity, SEVERITY.ACTION);
  assert.equal(card.sticky, true);
  assert.equal(card.requireAck, true);
  assert.equal(card.actionLabel, "我已关闭气泵");
  assert.equal(dismissOnAction(card), false);

  stack = expireAlerts(stack, T0 + 120_000);
  assert.ok(stack.items.some((it) => it.key === "manual-air-off"), "未确认前超时不得自动消失");

  stack = dismissAlert(stack, "manual-air-off");
  assert.ok(stack.items.some((it) => it.key === "manual-air-off"), "requireAck 提示不得未经确认直接关掉");

  // 用户点「我已关闭气泵」经后端 acknowledge-stop 清除后，提醒解除
  const r2 = detectAlerts(memory, { manualAirOff: [] }, T0 + 5_000);
  memory = r2.memory;
  stack = applyEvents(stack, r2.events, T0 + 5_000);
  assert.equal(stack.items.some((it) => it.key === "manual-air-off"), false);
});

test("作业坞与数字孪生逐层进度：跟踪当前第几层、刻法与气泵状态", () => {
  // 1. 准备行区间 [8, 48), [48, 72), [72, 96)
  assert.equal(
    resolveActiveLayerAtPreparedLine(SAMPLE_LAYERS, 0).progressText,
    "第 1 / 3 层 · 图片雕刻（光栅扫描）· 气泵 关",
  );
  assert.equal(
    resolveActiveLayerAtPreparedLine(SAMPLE_LAYERS, 48).progressText,
    "第 1 / 3 层 · 图片雕刻（光栅扫描）· 气泵 关",
  );
  assert.equal(
    resolveActiveLayerAtPreparedLine(SAMPLE_LAYERS, 49).progressText,
    "第 2 / 3 层 · 矢量雕刻（矢量填充）· 气泵 开(M7)",
  );
  assert.equal(
    resolveActiveLayerAtPreparedLine(SAMPLE_LAYERS, 73).progressText,
    "第 3 / 3 层 · 切割（轮廓切割）· 气泵 开(M8)",
  );
  assert.equal(
    resolveActiveLayerAtPreparedLine(SAMPLE_LAYERS, 100).progressText,
    "第 3 / 3 层 · 切割（轮廓切割）· 气泵 开(M8)",
  );

  const views = jobsView(
    {
      jobs: [
        {
          job_id: "wf-lay-1",
          workflow_id: "wf-lay-1",
          state: "running",
          phase: "streaming",
          lines_sent: 75,
          total_lines: 99,
          elapsed_ms: 12_000,
        },
        {
          job_id: "wf-lay-unk",
          workflow_id: "wf-lay-1",
          state: "unknown",
        },
      ],
    },
    { workflowLayers: new Map([["wf-lay-1", SAMPLE_LAYERS]]) },
  );
  const runningView = views.find((v) => v.jobId === "wf-lay-1");
  const unknownView = views.find((v) => v.jobId === "wf-lay-unk");
  assert.equal(runningView.layerText, "第 3 / 3 层 · 切割（轮廓切割）· 气泵 开(M8)");
  assert.equal(unknownView.layerText, "", "未知态不猜测当前执行到哪一层");

  // 2. 数字孪生 G-code 解析：追踪 ; LAYER 注释与 M7/M8/M9 实时模态
  const layeredGcode = [
    "; Generated by laser-core (layered job)",
    "; MOSS layers: 2 (engrave > cut)",
    "G21",
    "G90",
    "G92 X0 Y0 Z0",
    "M9",
    "M4 S0",
    "G0 F3000",
    "; LAYER 1/2 engrave power=400/1000 feed=1500 passes=1 air=off",
    "G0 X0 Y0",
    "G1 X20 Y0 S400 F1500",
    "S0",
    "; LAYER 2/2 cut power=850/1000 feed=360 passes=2 air=M8",
    "M8",
    "G0 X0 Y0",
    "G1 X20 Y20 S850 F360",
    "S0",
    "M9",
    "M5 S0",
    "M9",
    "M2",
  ].join("\n");

  const toolpath = parseGcodeToolpath(layeredGcode);
  assert.equal(toolpath.layers.length, 2);
  assert.equal(toolpath.usesAirAssist, true);

  const poseLayer1 = resolvePoseAtLine(toolpath, 11);
  const status1 = resolveTwinLayerStatus({ toolpath, pose: poseLayer1, driveMode: "sim" });
  assert.equal(status1.progressText, "第 1 / 2 层 · 矢量雕刻（矢量轮廓）· 气泵 关");
  assert.equal(status1.isCut, false);

  const poseLayer2 = resolvePoseAtLine(toolpath, 16);
  const status2 = resolveTwinLayerStatus({ toolpath, pose: poseLayer2, driveMode: "sim" });
  assert.equal(status2.progressText, "第 2 / 2 层 · 切割（轮廓切割）· 气泵 开(M8)");
  assert.equal(status2.isCut, true);

  // 固件外设三态兼容
  assert.equal(
    describeMachinePeripherals({ air_assist: { state: "present", command: "M8" } }).airAssistLabel,
    "已接线 (M8)",
  );
  assert.equal(
    describeMachinePeripherals({ air_assist: { state: "absent", command: null } }).airAssistLabel,
    "未接线",
  );
});

test("SSR 组件核验：PreviewImage 图例开关、SendConfirmDialog 逐层及切割醒目渲染", async () => {
  const vite = await getViteSsrServer();
  const { PreviewImage } = await vite.ssrLoadModule("/src/components/draw/PreviewImage.jsx");
    const { SendConfirmDialog } = await vite.ssrLoadModule("/src/components/draw/SendConfirmDialog.jsx");

    const singleHtml = renderToStaticMarkup(
      React.createElement(PreviewImage, {
        url: "/preview?path=single.png",
        tone: "dark",
        invert: false,
        layered: false,
      }),
    );
    assert.doesNotMatch(singleHtml, /draw-preview-legend/, "单一刻法不显示多图层图例");

    const layeredPreviewHtml = renderToStaticMarkup(
      React.createElement(PreviewImage, {
        url: "/preview?path=layered.path.png",
        tone: "dark",
        invert: false,
        layered: true,
      }),
    );
    assert.match(layeredPreviewHtml, /id="draw-preview-legend"/);
    assert.match(layeredPreviewHtml, /灰色：图片雕刻/);
    assert.match(layeredPreviewHtml, /蓝色：线条雕刻/);
    assert.match(layeredPreviewHtml, /红色：切割/);
    assert.doesNotMatch(layeredPreviewHtml, /is-invert/);

    const confirmHtml = renderToStaticMarkup(
      React.createElement(SendConfirmDialog, {
        summary: {
          can_send: true,
          material: "椴木",
          thickness_mm: 3,
          mode: "layers",
          actual_width_mm: 60,
          actual_height_mm: 40,
          estimated_seconds: 35,
          estimated_display: "35.0 秒",
          layers: SAMPLE_LAYERS,
        },
        target: "192.0.2.10:23",
        sdAvailable: false,
        busy: false,
        sendAllowed: true,
        safetyWarning: "",
        controllerOverride: null,
        airAssistNotice: "文件含气泵指令 M8，固件未报告气泵",
      }),
    );
    assert.match(confirmHtml, /id="job-summary-layers"/);
    assert.equal((confirmHtml.match(/data-layer-kind=/g) || []).length, 3, "三层逐层列出");
    assert.ok(confirmHtml.indexOf("1. 图片雕刻") < confirmHtml.indexOf("2. 线条雕刻") && confirmHtml.indexOf("2. 线条雕刻") < confirmHtml.indexOf("3. 切割"), "按先刻后切的顺序");
    assert.match(confirmHtml, /data-layer-kind="cut"[^>]*class="[^"]*is-cut|class="[^"]*is-cut[^"]*"[^>]*data-layer-kind="cut"/);
    assert.match(confirmHtml, /会切穿/);
    assert.match(confirmHtml, /吹气 开\(M8\)/);
    assert.match(confirmHtml, /吹气 开\(M7\)/);
    assert.match(confirmHtml, /吹气 关/);
    assert.match(confirmHtml, /文件含气泵指令 M8，固件未报告气泵/);
    assert.doesNotMatch(confirmHtml, /功率和速度<|undefined|未知/, "分层时不显示单层的功率和速度，也不出现空值");
});

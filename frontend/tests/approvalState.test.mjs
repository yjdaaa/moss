import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  approvalErrorText,
  approvalPendingMessage,
  canApprove,
  clockOffsetSeconds,
  isApprovalRequiredResponse,
  newPendingIds,
  orderPending,
  resolveApprovalWarnings,
  secondsLeft,
  shortDigest,
  sourceLabel,
  targetText,
  workflowDetails,
} from "../src/shared/job/approvalState.js";

test("approve button needs the on-site check, time left, and no failure (A-71)", () => {
  assert.equal(canApprove({ checked: false, busy: false, failed: false, remaining: 100 }), false);
  assert.equal(canApprove({ checked: true, busy: false, failed: false, remaining: 100 }), true);
  assert.equal(canApprove({ checked: true, busy: true, failed: false, remaining: 100 }), false);
  assert.equal(canApprove({ checked: true, busy: false, failed: true, remaining: 100 }), false);
  assert.equal(canApprove({ checked: true, busy: false, failed: false, remaining: 0 }), false);
});

test("countdown follows the server clock", () => {
  const nowMs = 1_000_000;
  const offset = clockOffsetSeconds(2000, nowMs); // 服务端比本机快 1000 秒
  assert.equal(offset, 1000);
  assert.equal(secondsLeft(2120, offset, nowMs), 120);
  assert.equal(secondsLeft(2000.2, offset, nowMs), 1);
  assert.equal(secondsLeft(1990, offset, nowMs), 0);
  assert.equal(secondsLeft(undefined, offset, nowMs), 0);
  assert.equal(clockOffsetSeconds(undefined, nowMs), 0);
});

test("mismatch and expiry show fixed reasons; unknown codes keep the backend text", () => {
  assert.match(approvalErrorText("approval_mismatch"), /摘要不一致/);
  assert.match(approvalErrorText("approval_mismatch"), /没有向设备发送任何指令/);
  assert.match(approvalErrorText("approval_expired"), /过期/);
  assert.equal(approvalErrorText("device_unreachable", "设备连接失败"), "设备连接失败");
  assert.equal(approvalErrorText(null, ""), "批准未完成。");
});

test("target never shows an address and digest is shortened", () => {
  assert.equal(targetText({ mode: "network", label: "网络设备" }), "网络 · 网络设备");
  assert.equal(targetText({ mode: "serial", label: "COMX" }), "串口 · COMX");
  assert.equal(targetText(null), "未知设备");
  assert.equal(shortDigest("a3f9" + "0".repeat(56) + "c41e"), "a3f9…c41e");
  assert.equal(sourceLabel("mcp_bridge"), "小智语音（MCP 接入点）");
  assert.equal(sourceLabel("lan", "pair_abcdef"), "局域网配对设备 · 会话 …cdef");
  assert.equal(sourceLabel("voice", "aa:bb:cc:dd:ee:ff"), "小智语音（MOSS 内置） · 设备 …e:ff");
});

test("pending list is ordered oldest first and new arrivals are detected", () => {
  const list = [
    { approval_id: "apr_b", status: "pending", created_at: 20 },
    { approval_id: "apr_a", status: "pending", created_at: 10 },
    { approval_id: "apr_c", status: "expired", created_at: 5 },
  ];
  assert.deepEqual(orderPending(list).map((item) => item.approval_id), ["apr_a", "apr_b"]);
  assert.deepEqual(newPendingIds(new Set(["apr_a"]), list), ["apr_b"]);
  assert.deepEqual(newPendingIds(new Set(), null), []);
});

test("workflow details are read from the record without inventing values", () => {
  const details = workflowDetails({
    source_type: "text",
    input: { text: "你好", material: "椴木板", thickness_mm: 3 },
    artifacts: {
      actual_params: { laser_max_power: 300, power_scale: 1000, feed_rate: 1500, passes: 1 },
      width_mm: 40, height_mm: 20, time_estimate: { estimated_seconds: 240 },
      image_file: "generated/a.png",
    },
  });
  assert.equal(details.content, "文字“你好”");
  assert.equal(details.material, "椴木板 · 3 mm");
  assert.equal(details.power, "30%");
  assert.equal(details.powerRaw, "300/1000");
  assert.equal(details.powerPercent, 30);
  assert.equal(details.feed, "1500 mm/min");
  assert.equal(details.passes, "1 遍");
  assert.equal(details.size, "40 × 20 mm");
  assert.equal(details.duration, "约 4 分钟");
  assert.equal(details.previewPath, "generated/a.png");
  const empty = workflowDetails({});
  assert.equal(empty.power, null);
  assert.equal(empty.material, null);
  assert.equal(empty.duration, null);
});

test("家居控制要在小智的家居审批里批准，全局审批卡只提醒并跳到那里（2026-10-14，n67 起不再开独立窗口）", async () => {
  const { approvedInPrivateWindow, kindLabel } = await import("../src/shared/job/approvalState.js");
  assert.equal(approvedInPrivateWindow("home_control"), true);
  for (const kind of ["workflow_confirm_send", "calibration_send", "safe_action", "framing", "external_tool"]) {
    assert.equal(approvedInPrivateWindow(kind), false, kind);
  }
  assert.equal(kindLabel("home_control"), "控制家居设备");
});

test("Agent 审批卡用任务确认文案，不用加工现场确认文案（2026-10-15）", async () => {
  const { approvalCheckText, approvalErrorText, approvedInPrivateWindow, kindLabel, SITE_CHECK_TEXT } = await import("../src/shared/job/approvalState.js");
  assert.match(approvalCheckText("agent_run"), /同意在本机工作目录里运行 Agent/);
  assert.notEqual(approvalCheckText("agent_run"), SITE_CHECK_TEXT, "Agent 不是激光机现场作业");
  assert.match(approvalCheckText("workflow_confirm_send"), /材料已放好/);
  assert.equal(kindLabel("agent_run"), "运行本机 Agent（Claude Code / Codex）");
  assert.equal(approvedInPrivateWindow("agent_run"), false);
  assert.match(approvalErrorText("agent_strict_mode_required", "后端原话"), /严格模式/);
  assert.match(approvalErrorText("agent_strict_mode_required", "后端原话"), /小智 → 刻东西、查材料、看图/);
  assert.match(approvalErrorText("agent_result_unknown", "后端原话"), /不会自动重跑/);
  assert.match(approvalErrorText("agent_result_unknown", "后端原话"), /小智 → 高级 → 外部工具和本机代理/);
  assert.doesNotMatch(approvalErrorText("agent_strict_mode_required", "后端原话"), /语音中心/);
  assert.doesNotMatch(approvalErrorText("agent_result_unknown", "后端原话"), /语音中心/);
  assert.equal(approvalErrorText("something_new", "后端原话"), "后端原话");
});

test("Agent 审批徽标与任务预览字段及家居审批拒绝优先撤销协调器挂起态", async () => {
  const { approvalTagText, agentApprovalPreview, rejectApprovalRequest } = await import("../src/shared/job/approvalState.js");
  assert.equal(approvalTagText("agent_run"), "本机 Agent · 本次批准");
  assert.equal(approvalTagText("external_tool"), "第三方工具 · 本次批准");
  assert.equal(approvalTagText("home_control"), "家居控制 · 在家居审批里批准");
  assert.equal(approvalTagText("workflow_confirm_send"), "R3 · 运动与出光");

  const preview = agentApprovalPreview({
    provider: "codex",
    workspace_label: "demo-project",
    task: "修复 README 拼写错误",
  });
  assert.match(preview.providerLabel, /codex/);
  assert.equal(preview.workspaceLabel, "demo-project");
  assert.equal(preview.task, "修复 README 拼写错误");
  assert.match(preview.warning, /修改/);
  assert.match(preview.warning, /额度/);

  const cancelledCalls = [];
  let postCalled = false;
  const homeOutcome = await rejectApprovalRequest(
    { approval_id: "apr-home-1", kind: "home_control", digest: "deadbeef" },
    {
      cancelHomeApproval: async (input) => {
        cancelledCalls.push(input);
        return { status: "rejected" };
      },
      postReject: async () => {
        postCalled = true;
        return { ok: true, data: { success: true } };
      },
    },
  );
  assert.equal(homeOutcome.ok, true);
  assert.equal(postCalled, false, "桌面端 Tauri 可用时直接走 homeApprovalCancel 立即作废内存挂起与 send_fence");
  assert.deepEqual(cancelledCalls, [{ approval_id: "apr-home-1", digest: "deadbeef", confirmed: true }]);

  let fallbackUrl = "";
  const fallbackOutcome = await rejectApprovalRequest(
    { approval_id: "apr-home-2", kind: "home_control", digest: "beadfeed" },
    {
      cancelHomeApproval: async () => {
        const err = new Error("小智页面仅在 MOSS 桌面端可用");
        err.code = "voice_desktop_only";
        throw err;
      },
      postReject: async (url) => {
        fallbackUrl = url;
        return { ok: true, data: { success: true } };
      },
    },
  );
  assert.equal(fallbackOutcome.ok, true);
  assert.equal(fallbackUrl, "/v1/approvals/apr-home-2/reject");
});

test("#17 严格模式 HTTP 202 approval_required：即使 success=true 也必须识别为待审批", () => {
  const res202 = {
    status: 202,
    ok: true,
    data: {
      success: true,
      result: {
        status: "approval_required",
        approval_id: "apr-strict-1",
        speech: "已提交桌面严格模式审批",
      },
    },
  };
  assert.equal(isApprovalRequiredResponse(res202), true);
  assert.equal(approvalPendingMessage(res202, "走边框"), "已提交桌面严格模式审批");

  const statusOnly = {
    status: 200,
    ok: true,
    data: { success: true, result: { status: "approval_required", approval_id: "apr-strict-2" } },
  };
  assert.equal(isApprovalRequiredResponse(statusOnly), true);
  assert.match(approvalPendingMessage(statusOnly, "走边框"), /审批/);

  assert.equal(
    isApprovalRequiredResponse({ status: 200, ok: true, data: { success: true, result: { status: "sending" } } }),
    false,
  );
  assert.equal(isApprovalRequiredResponse(null), false);
});

test("N5：审批记录缺少 target.fields 时不退回读取当前界面连接预判软限位，但保留后端 warnings", async () => {
  let calledWith = null;
  const softLimitStub = (fields) => {
    calledWith = fields;
    return "固件未报告行程且软限位未开启";
  };

  // 缺少 target.fields：不调用软限位预判，保留后端返回的 warnings
  const noFields = resolveApprovalWarnings(
    { kind: "workflow_confirm_send", target: { mode: "network", label: "网络设备" } },
    { warnings: ["雕刻速度 4000 mm/min 超过固件最大速度 3000 mm/min"] },
    softLimitStub,
  );
  assert.equal(calledWith, null, "审批记录无 target.fields 时不得调用基于界面连接的软限位预判");
  assert.deepEqual(noFields, ["雕刻速度 4000 mm/min 超过固件最大速度 3000 mm/min"]);

  // 带 target.fields：使用审批记录自己的目标预判并与后端 warnings 合并去重
  const fields = { connection_mode: "serial", port: "COM5", baudrate: "115200" };
  const withFields = resolveApprovalWarnings(
    { kind: "calibration_send", target: { mode: "serial", label: "COM5", fields } },
    { warnings: ["后端警告 A"] },
    softLimitStub,
  );
  assert.deepEqual(calledWith, fields);
  assert.deepEqual(withFields, ["后端警告 A", "固件未报告行程且软限位未开启"]);

  // 非发送类审批不返回发送警告
  assert.deepEqual(
    resolveApprovalWarnings({ kind: "safe_action", target: { fields } }, { warnings: ["x"] }, softLimitStub),
    [],
  );

  // 行为校验 + 源码守卫：useApprovalQueue 与 ApprovalCenter 均不得回退读取当前界面连接
  const centerSrc = readFileSync(new URL("../src/app/ApprovalCenter.jsx", import.meta.url), "utf8");
  const queueSrc = readFileSync(new URL("../src/approvals/useApprovalQueue.js", import.meta.url), "utf8");
  assert.doesNotMatch(centerSrc, /readUnifiedConnection/, "ApprovalCenter 不得退回读取当前界面连接");
  assert.doesNotMatch(queueSrc, /readUnifiedConnection/, "useApprovalQueue 不得退回读取当前界面连接");

  const [{ ssrLoadModule }, { createHookHost, flushTick, withMockBrowser }] = await Promise.all([
    import("./_viteSsr.mjs"),
    import("./_hookHost.mjs"),
  ]);
  const { useApprovalQueue } = await ssrLoadModule("/src/approvals/useApprovalQueue.js");
  await withMockBrowser({}, async ({ storage }) => {
    // 浏览器里存着一个未开启软限位的串口连接，审批记录无 target.fields 时绝不能拿它来拼软限位警告
    storage.setItem("laser-forge-conn-mode", "serial");
    storage.setItem("laser-forge-serial-port", "COM9");
    const nowSec = Math.floor(Date.now() / 1000);
    const host = createHookHost(() =>
      useApprovalQueue({
        open: true,
        enabledOverride: true,
        getJsonFn: async () => ({
          ok: true,
          data: {
            success: true,
            result: {
              server_time: nowSec,
              ttl_seconds: 120,
              approvals: [
                {
                  approval_id: "apr-n5",
                  kind: "workflow_confirm_send",
                  target_record: "wf-n5",
                  status: "pending",
                  expires_at: nowSec + 90,
                  digest: "a".repeat(64),
                  target: { mode: "network", label: "网络设备" },
                },
              ],
            },
          },
        }),
        postJsonFn: async () => ({
          ok: true,
          data: {
            success: true,
            result: {
              workflow_id: "wf-n5",
              artifacts: { warnings: ["后端警告 X"] },
            },
          },
        }),
        fetchPreviewFn: async () => "",
      }),
    );
    try {
      host.render({});
      await flushTick(30);
      assert.deepEqual(
        host.current().warnings,
        ["后端警告 X"],
        "缺少 target.fields 时只保留后端 warnings，不得退回读当前界面连接",
      );
    } finally {
      host.unmount();
    }
  });
});

test("F2：workflowDetails 刀路预览优先取 path_preview_file，且仅在光栅位图时反色（draw outline 不反色）", () => {
  // 画板转图片轮廓模式：engrave_route 为 image，但 mode 为 outline，path_preview_file 是透明底发光线条，不能反色
  const drawOutline = workflowDetails({
    source_type: "draw",
    artifacts: {
      path_preview_file: "generated/draw_path.png",
      preview_file: "generated/draw_prev.png",
      image_file: "generated/draw_scene.png",
      mode: "outline",
      engrave_route: "image",
    },
  });
  assert.equal(drawOutline.previewPath, "generated/draw_path.png");
  assert.equal(drawOutline.previewInvert, false);

  // 画板转图片填充模式（raster）：白底黑点需要反色，且 path_preview_file 优先于 preview_file / image_file
  const drawRaster = workflowDetails({
    source_type: "draw",
    artifacts: {
      path_preview_file: "generated/draw_raster_path.png",
      preview_file: "generated/draw_prev.png",
      image_file: "generated/draw_scene.png",
      mode: "raster",
      engrave_route: "image",
    },
  });
  assert.equal(drawRaster.previewPath, "generated/draw_raster_path.png");
  assert.equal(drawRaster.previewInvert, true);

  // 画板矢量模式：不反色
  const drawVector = workflowDetails({
    source_type: "draw",
    artifacts: {
      path_preview_file: "generated/draw_vec_path.png",
      image_file: "generated/draw_scene.png",
      mode: "vector",
      engrave_route: "vector",
    },
  });
  assert.equal(drawVector.previewPath, "generated/draw_vec_path.png");
  assert.equal(drawVector.previewInvert, false);

  // 文字任务：带 raster 元数据时反色；矢量文字 raster=null 时不反色
  const textRaster = workflowDetails({
    source_type: "text",
    input: { text: "测试" },
    artifacts: {
      image_file: "generated/text_raster.png",
      engrave_route: "image",
      raster: { grid_width: 120, grid_height: 40, pixel_size_mm: 0.1 },
    },
  });
  assert.equal(textRaster.previewPath, "generated/text_raster.png");
  assert.equal(textRaster.previewInvert, true);

  const textVector = workflowDetails({
    source_type: "text",
    input: { text: "测试" },
    artifacts: {
      image_file: "generated/text_vec.png",
      engrave_route: "vector",
      raster: null,
    },
  });
  assert.equal(textVector.previewPath, "generated/text_vec.png");
  assert.equal(textVector.previewInvert, false);

  // 上传图片：engraving_mode 为 raster 反色，outline / cut 不反色；已有 preview_file 时优先用 preview_file 且不反色
  assert.equal(
    workflowDetails({ source_type: "image", artifacts: { image_file: "a.png", engraving_mode: "raster" } }).previewInvert,
    true,
  );
  assert.equal(
    workflowDetails({ source_type: "image", artifacts: { image_file: "a.png", engraving_mode: "outline" } }).previewInvert,
    false,
  );
  assert.equal(
    workflowDetails({ source_type: "image", artifacts: { image_file: "a.png", engraving_mode: "cut" } }).previewInvert,
    false,
  );
  const withPreviewFile = workflowDetails({
    source_type: "image",
    artifacts: { preview_file: "styled.png", image_file: "raw.png", engraving_mode: "raster" },
  });
  assert.equal(withPreviewFile.previewPath, "styled.png");
  assert.equal(withPreviewFile.previewInvert, false);
});

test("重复批准采用后端核实的执行结论", () => {
  assert.equal(approvalErrorText("approval_consumed", "已经执行过"), "已经执行过");
});

import test from "node:test";
import assert from "node:assert/strict";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  HARDWARE_ACCEPTANCE_ITEMS,
  HARDWARE_ACCEPTANCE_STORAGE_KEY,
  buildAiRecordsView,
  buildHardwareAcceptancePrompt,
  formatAiRecordTime,
  normalizeAiApprovalRecords,
  normalizeAiWorkflowRecords,
  readHardwareAcceptanceChecks,
  sanitizeAcceptanceText,
  summarizeHardwareAcceptance,
  workflowRecordStatus,
  writeHardwareAcceptanceChecks,
} from "../src/shared/ai/aiCenterState.js";

function memoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: (k) => map.delete(k),
  };
}

test("待实机验收清单：读写容错、忽略未知条目并正确汇总进度", () => {
  const broken = memoryStorage({ [HARDWARE_ACCEPTANCE_STORAGE_KEY]: "{bad json" });
  assert.deepEqual(readHardwareAcceptanceChecks(broken), {});

  const store = memoryStorage();
  const saved = writeHardwareAcceptanceChecks(
    {
      "hw-link-check": true,
      "hw-dryrun-estop": false,
      "unknown-item": true,
    },
    store,
  );
  assert.deepEqual(saved, { "hw-link-check": true });
  assert.deepEqual(readHardwareAcceptanceChecks(store), { "hw-link-check": true });

  const partial = summarizeHardwareAcceptance(saved);
  assert.equal(partial.total, HARDWARE_ACCEPTANCE_ITEMS.length);
  assert.equal(partial.done, 1);
  assert.equal(partial.remaining, HARDWARE_ACCEPTANCE_ITEMS.length - 1);
  assert.equal(partial.allDone, false);

  const allChecked = Object.fromEntries(HARDWARE_ACCEPTANCE_ITEMS.map((i) => [i.id, true]));
  const doneSummary = summarizeHardwareAcceptance(allChecked);
  assert.equal(doneSummary.allDone, true);
  assert.equal(doneSummary.remaining, 0);
});

test("待实机验收提示语：区分仅未勾选项与全部项，含硬性安全前提且强制脱敏", () => {
  const checks = { "hw-link-check": true, "hw-dryrun-estop": true };
  const pendingPrompt = buildHardwareAcceptancePrompt(checks, {
    scope: "pending",
    note: "使用 Bearer secretToken123456、sk-or-v1-abcdefgh12345678、/Users/demo/secret.txt、/dev/cu.usbserial-1410、COM7、192.168.1.55 与本机 127.0.0.1",
  });
  assert.match(pendingPrompt, /未勾选的 4 项/);
  assert.doesNotMatch(pendingPrompt, /激光机握手与通信速度体检/);
  assert.match(pendingPrompt, /综合测试卡烧制与拍照读卡/);
  assert.match(pendingPrompt, /每次执行前必须停下来先取得我的当次明确同意/);
  assert.doesNotMatch(pendingPrompt, /secretToken123456|abcdefgh12345678|\/Users\/demo|usbserial-1410|COM7|192\.168\.1\.55/);
  assert.match(pendingPrompt, /127\.0\.0\.1/);

  const allPrompt = buildHardwareAcceptancePrompt(checks, { scope: "all" });
  assert.match(allPrompt, new RegExp(`全部 ${HARDWARE_ACCEPTANCE_ITEMS.length} 项`));
  assert.match(allPrompt, /激光机握手与通信速度体检/);

  // 全部勾选后选 pending 自动退回全部项，避免生成空清单
  const allChecked = Object.fromEntries(HARDWARE_ACCEPTANCE_ITEMS.map((i) => [i.id, true]));
  const fallbackAll = buildHardwareAcceptancePrompt(allChecked, { scope: "pending" });
  assert.match(fallbackAll, new RegExp(`全部 ${HARDWARE_ACCEPTANCE_ITEMS.length} 项`));

  assert.equal(sanitizeAcceptanceText("C:\\Users\\alice\\a.gcode"), "<path>");
  assert.equal(sanitizeAcceptanceText("C:/Users/alice/a.gcode"), "<path>");
  assert.equal(sanitizeAcceptanceText("D:\\moss\\data\\job.gcode"), "<path>");
  assert.equal(sanitizeAcceptanceText("24:6F:28:AA:BB:CC"), "<device-id>");
  assert.equal(sanitizeAcceptanceText("/Volumes/USB/a.nc /opt/moss/k.pem /root/x.txt"), "<path> <path> <path>");
  assert.equal(sanitizeAcceptanceText("/dev/serial/by-id/usb-1a86_USB_Serial-if00"), "<serial-port>");
  assert.equal(sanitizeAcceptanceText("token=abcdef1234567890xyz"), "token=[REDACTED]");
  assert.equal(sanitizeAcceptanceText("api_key: supersecret123456"), "api_key: [REDACTED]");
  assert.equal(sanitizeAcceptanceText("OPENROUTER_API_KEY=sk_live_1234567890abcdef"), "OPENROUTER_API_KEY=[REDACTED]");
  assert.equal(sanitizeAcceptanceText("AIzaSyA1234567890abcdefXYZ"), "[REDACTED]");
  assert.equal(sanitizeAcceptanceText("fe80::1 [2001:db8::1]:8080 2001:0db8:85a3:0000:0000:8a2e:0370:7334"), "<device-ip> <device-ip> <device-ip>");
  assert.equal(sanitizeAcceptanceText("时间 10:45:00 回环 ::1 127.0.0.1:9666"), "时间 10:45:00 回环 ::1 127.0.0.1:9666");
});

test("AI 任务记录：仅保留 AI 来源任务，识别未知态并支持按来源与类型筛选", () => {
  const workflows = [
    {
      workflow_id: "wf-manual-1",
      origin: "desktop",
      status: "completed",
      created_at: 1_790_000_900,
      input: { text: "手工工作台", material: "椴木", thickness_mm: 3 },
    },
    {
      workflow_id: "wf-voice-1",
      origin: "voice",
      status: "completed",
      created_at: 1_790_000_500,
      input: { text: "生日快乐", material: "椴木", thickness_mm: 3 },
    },
    {
      workflow_id: "wf-mcp-unk",
      origin: "mcp_bridge",
      status: "failed",
      created_at: 1_790_000_800,
      input: { text: "名牌", material: "亚克力", thickness_mm: 3 },
      send_result: { phase: "result_unknown", message: "连接 192.168.1.99 中断" },
    },
    {
      workflow_id: "wf-voice-fail",
      origin: "voice",
      status: "failed",
      created_at: 1_790_000_300,
      input: { text: "失败对照", material: "椴木", thickness_mm: 3 },
      send_result: { phase: "failed", message: "控制器报限位错误" },
    },
  ];
  const approvals = [
    {
      approval_id: "apr-1",
      status: "pending",
      kind: "workflow_confirm_send",
      target_record: "wf-mcp-unk",
      summary: "雕刻名牌",
      source: "mcp_bridge",
      session_id: "sess-9988",
      target: { mode: "network", label: "网络设备" },
      created_at: 1_790_000_850,
    },
    {
      approval_id: "apr-2",
      status: "failed",
      kind: "safe_action",
      target_record: "job-2",
      summary: "走边框",
      source: "lan",
      target: { mode: "serial", label: "USB" },
      created_at: 1_790_000_400,
      outcome: { success: false, message: "控制器忙", error_code: "controller_busy" },
    },
    {
      approval_id: "apr-3",
      status: "failed",
      kind: "workflow_confirm_send",
      target_record: "wf-mcp-unk",
      summary: "中断未知审批",
      source: "voice",
      target: { mode: "network", label: "网络设备" },
      created_at: 1_790_000_350,
      outcome: { success: false, phase: "unknown", message: "结果未知", error_code: "result_unknown" },
    },
  ];

  const wfRows = normalizeAiWorkflowRecords(workflows);
  assert.deepEqual(wfRows.map((r) => r.rawId), ["wf-mcp-unk", "wf-voice-1", "wf-voice-fail"]);
  assert.equal(wfRows[0].status.key, "unknown");
  assert.equal(wfRows[0].status.label, "状态未知");
  assert.equal(wfRows[0].status.tone, "warn");
  assert.equal(wfRows[2].status.key, "failed");
  assert.equal(wfRows[2].status.label, "失败");
  assert.equal(wfRows[2].status.tone, "bad");
  assert.doesNotMatch(wfRows[0].detailNote, /192\.168\.1\.99/);
  assert.match(wfRows[0].detailNote, /<device-ip>/);

  const rawHome = "家居动作 /api/services/light/turn_on → light.desk，等待电脑批准";
  const [home] = normalizeAiApprovalRecords([{ approval_id: "desk", kind: "home_control", summary: rawHome }]);
  assert.equal(home.title, "控制家居设备");
  assert.equal(home.fullSummary, rawHome);
  const aprRows = normalizeAiApprovalRecords(approvals);
  assert.deepEqual(aprRows.map((r) => r.rawId), ["apr-1", "apr-2", "apr-3"]);
  assert.equal(aprRows[0].status.label, "待批准");
  assert.equal(aprRows[1].detailNote, "控制器忙");
  assert.equal(aprRows[1].errorCode, "controller_busy");
  assert.equal(aprRows[2].status.label, "结果未知");
  assert.equal(aprRows[2].status.tone, "warn");

  const desktopAll = buildAiRecordsView({
    workflows,
    approvals,
    approvalsLimit: 50,
    approvalsAvailable: true,
    tab: "all",
    source: "all",
  });
  assert.equal(desktopAll.counts.workflows, 3);
  assert.equal(desktopAll.counts.approvals, 3);
  assert.equal(desktopAll.counts.pendingApprovals, 1);
  assert.deepEqual(desktopAll.items.map((i) => i.rawId), ["apr-1", "wf-mcp-unk", "wf-voice-1", "apr-2", "apr-3", "wf-voice-fail"]);

  const mcpOnly = buildAiRecordsView({
    workflows,
    approvals,
    approvalsAvailable: true,
    tab: "all",
    source: "mcp_bridge",
  });
  assert.deepEqual(mcpOnly.items.map((i) => i.rawId), ["apr-1", "wf-mcp-unk"]);

  const webView = buildAiRecordsView({
    workflows,
    approvals,
    approvalsAvailable: false,
    tab: "all",
    source: "all",
  });
  assert.equal(webView.counts.approvals, 0);
  assert.match(webView.approvalNote, /仅在电脑端桌面窗口可见/);
  assert.deepEqual(webView.items.map((i) => i.rawId), ["wf-mcp-unk", "wf-voice-1", "wf-voice-fail"]);

  assert.equal(workflowRecordStatus({ status: "preview_ready" }).label, "待确认预览");
  assert.equal(formatAiRecordTime(0), "—");
});

test("AiCenterPage SSR：渲染待实机验收清单与 AI 任务记录分组，且记录区保持纯只读", async () => {
  const [server, { default: React }, { renderToStaticMarkup }] = await Promise.all([
    getViteSsrServer(),
    import("react"),
    import("react-dom/server"),
  ]);
  const { AiCenterPage } = await server.ssrLoadModule("/src/pages/AiCenterPage.jsx");
  const { HardwareAcceptanceCard } = await server.ssrLoadModule("/src/shared/ai/components/HardwareAcceptanceCard.jsx");
    const renderTool = (tool) => renderToStaticMarkup(
      React.createElement(AiCenterPage, { tool,
        voiceEnabled: false,
        voiceMode: null,
        connectionStatus: { connected: false },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
      }),
    );
    const html = renderTool("testing") + renderTool("records");
    const hwOpenHtml = renderToStaticMarkup(React.createElement(HardwareAcceptanceCard, { defaultOpen: true }));
    assert.match(html, /id="ai-hardware-acceptance"/, "AI 测试与验收分组内挂载实机验收清单入口行");
    assert.match(hwOpenHtml, /id="ai-hw-copy-pending"/, "点开实机验收清单提供复制待验收提示语按钮");
    assert.match(renderTool(""), /data-testid="advanced-records"/, "高级页包含 AI 任务记录入口");
    assert.match(html, /id="ai-task-records"/, "AI 任务记录卡片已挂载");
    assert.match(html, /id="ai-records-source"/, "提供按 AI 来源筛选入口");
    assert.match(html, /role="radio"[^>]*aria-checked="true"[^>]*>[\s\S]*?id="ai-records-tab-all"/, "默认选中的全部筛选标签使用 Segmented 选中态");
    const recordsHtml = html.slice(html.indexOf('id="ai-task-records"'));
    assert.doesNotMatch(recordsHtml, /同意开刻|立即批准|确认发送|开始加工/, "AI 任务记录区严格只读，不放审批或下发按钮");
});

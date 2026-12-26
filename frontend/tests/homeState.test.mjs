import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";

const RESUMABLE_CANCEL = {
  workflow_id: "wf-stop",
  status: "cancelled",
  source_type: "text",
  display_name: "木牌",
  updated_at: 1766500000,
  input: { text: "木牌", material: "椴木", thickness_mm: 3 },
  send_result: {
    can_resume: true,
    resume_boundary_source: "device_hold_ln",
    resumable_from_line: 43,
    lines_completed: 43,
    lines_sent: 43,
    total_lines: 100,
    mode: "network",
    target: "192.0.2.10:23",
  },
};

test("filterEngravedWorks 严格遵守总则第 18 条：排除草稿与未发取消，保留实际刻过记录", async () => {
  const { filterEngravedWorks, findLatestDraft, RECENT_WORKS_REQUEST } = await ssrLoadModule(
    "/src/features/home/homeState.js",
  );

  assert.deepEqual(RECENT_WORKS_REQUEST.status_filter, ["sending", "completed", "cancelled", "failed"]);
  assert.equal(RECENT_WORKS_REQUEST.include_drafts, false);

  const list = [
    { workflow_id: "w-done", status: "completed" },
    { workflow_id: "w-send", status: "sending" },
    { workflow_id: "w-fail", status: "failed" },
    { workflow_id: "w-cancel-sent", status: "cancelled", send_result: { lines_sent: 10 } },
    { workflow_id: "w-cancel-approval", status: "cancelled" },
    { workflow_id: "w-preview", status: "preview_ready" },
    { workflow_id: "w-draft", status: "completed", draft: true },
  ];
  assert.deepEqual(
    filterEngravedWorks(list).map((w) => w.workflow_id),
    ["w-done", "w-send", "w-fail", "w-cancel-sent"],
  );

  const draft = findLatestDraft([
    { workflow_id: "ai-draft", status: "preview_ready", origin: "voice", draft: true },
    { workflow_id: "user-draft", status: "preview_ready", origin: "desktop", draft: true },
  ]);
  assert.equal(draft?.workflow_id, "user-draft");
});

test("resolveHomeBanners 严格按 7 级优先级排序，并且结合记录状态与 can_resume 区分温和取消与按过急停", async () => {
  const { resolveHomeBanners } = await ssrLoadModule("/src/features/home/homeState.js");
  const nowMs = 1766500000 * 1000 + 60_000;

  // 1. 温和取消同时出现在 stop-targets unknown 与 recent(cancelled+can_resume=true)：显示“停在 43%”而非“按过急停”
  const gentle = resolveHomeBanners({
    activeJobs: [{ jobId: "wf-stop", workflowId: "wf-stop", stateUnknown: true, canAcknowledgeStop: true }],
    connectionStatus: { connected: true, liveStatus: { state: "Idle" } },
    recentWorks: [RESUMABLE_CANCEL],
    nowMs,
  });
  assert.equal(gentle.primary?.kind, "stopped");
  assert.equal(gentle.primary?.title, "「木牌」停在 43%");
  assert.equal(gentle.rest.length, 0);

  // 2. 急停/失败（failed 且 can_resume=false）出现在 stop-targets unknown：必须显示 halt（确认停稳），绝不给接着刻
  const halted = resolveHomeBanners({
    activeJobs: [{ jobId: "job-estop", workflowId: "wf-fail", stateUnknown: true, canAcknowledgeStop: true }],
    connectionStatus: { connected: true, liveStatus: { state: "Idle" } },
    recentWorks: [
      {
        workflow_id: "wf-fail",
        status: "failed",
        send_result: { can_resume: false, resume_boundary_source: "failed" },
      },
    ],
    estopCount: 1,
    nowMs,
  });
  assert.equal(halted.primary?.kind, "halt");
  assert.equal(halted.primary?.title, "已经按了急停");
  assert.equal(halted.all.some((b) => b.kind === "stopped"), false);

  // 3. 非急停引起的未知停机且无原因：如实写“停机结果未确认”，不编造
  const uncertain = resolveHomeBanners({
    activeJobs: [{ jobId: "job-lost", workflowId: "", stateUnknown: true, canAcknowledgeStop: true }],
    connectionStatus: { connected: true },
    recentWorks: [],
    estopCount: 0,
    nowMs,
  });
  assert.equal(uncertain.primary?.kind, "halt");
  assert.equal(uncertain.primary?.title, "停机结果未确认");

  // 4. 报警无引脚信息时不编造“碰到限位开关”
  const plainAlarm = resolveHomeBanners({
    connectionStatus: { connected: true, liveStatus: { state: "Alarm", raw: "<Alarm>" } },
    nowMs,
  });
  assert.equal(plainAlarm.primary?.kind, "alarm");
  assert.equal(plainAlarm.primary?.title, "雕刻机报警了");

  // 5. 多条横条同时满足：严格按 气泵 > 停稳 > 报警 > 停在N% > 没连 > 刻好了 > 草稿 排序，首条外折叠
  const stacked = resolveHomeBanners({
    airAlerts: [{ jobId: "job-air", hint: "请关气泵", canAcknowledge: true }],
    activeJobs: [{ jobId: "job-x", workflowId: "", stateUnknown: true, canAcknowledgeStop: true }],
    connectionStatus: { connected: false },
    recentWorks: [RESUMABLE_CANCEL],
    latestDraft: { workflow_id: "wf-draft", status: "preview_ready", source_type: "text", input: { text: "草稿" } },
    estopCount: 1,
    nowMs,
  });
  assert.deepEqual(
    stacked.all.map((b) => b.kind),
    ["air-off", "halt", "stopped", "disconnected", "draft"],
  );
  assert.equal(stacked.primary?.kind, "air-off");
  assert.equal(stacked.rest.length, 4);
});

test("makeBridge.applyDraftToLegacyWorkbenchStorage 只回填表单参数且识别需要 DOM 回填的图片/G码任务", async () => {
  const { applyDraftToLegacyWorkbenchStorage, normalizeMakeTool } = await ssrLoadModule(
    "/src/features/home/makeBridge.js",
  );

  assert.equal(normalizeMakeTool("file"), "gcode");
  assert.equal(normalizeMakeTool("photo"), "image");
  assert.equal(normalizeMakeTool("draw"), "draw");

  const mem = new Map();
  const fakeStorage = {
    getItem: (k) => (mem.has(k) ? mem.get(k) : null),
    setItem: (k, v) => { mem.set(k, String(v)); },
  };
  const textRes = applyDraftToLegacyWorkbenchStorage(
    {
      workflow_id: "wf-t1",
      source_type: "text",
      input: { text: "你好", font_size_mm: 18, material: "椴木", thickness_mm: 3 },
    },
    fakeStorage,
  );
  assert.equal(textRes.tool, "text");
  assert.equal(textRes.needsDomRecall, false);
  assert.equal(mem.get("laser-forge-text"), "你好");
  assert.equal(mem.get("laser-forge-mat"), "椴木");

  const imgRes = applyDraftToLegacyWorkbenchStorage(
    {
      workflow_id: "wf-i1",
      source_type: "image",
      input: { image_file: "uploads/snow.jpg", material: "椴木", thickness_mm: 3 },
    },
    fakeStorage,
  );
  assert.equal(imgRes.tool, "image");
  assert.equal(imgRes.needsDomRecall, true);
});

test("extractWorkThumbPath：画板作品优先取 path_preview_file，文字/照片回落 image_file", async () => {
  const { extractWorkThumbPath } = await ssrLoadModule("/src/features/home/homeState.js");
  assert.equal(
    extractWorkThumbPath({
      source_type: "draw",
      artifacts: { image_file: "draw-src-1.png", path_preview_file: "draw-1.path.png" },
    }),
    "draw-1.path.png",
  );
  assert.equal(
    extractWorkThumbPath({
      source_type: "text",
      artifacts: { image_file: "text-1.png" },
    }),
    "text-1.png",
  );
});

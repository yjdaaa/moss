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

test("首页打开创作工具时规整文件与图片别名", async () => {
  const { normalizeMakeTool } = await ssrLoadModule(
    "/src/features/home/makeBridge.js",
  );

  assert.equal(normalizeMakeTool("file"), "gcode");
  assert.equal(normalizeMakeTool("photo"), "image");
  assert.equal(normalizeMakeTool("draw"), "draw");
  assert.equal(normalizeMakeTool("text"), "text");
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

test("resolveHomeJobTint：木头偏暖、金属/亚克力偏冷、材料未知用中性色", async () => {
  const { resolveHomeJobTint } = await ssrLoadModule("/src/features/home/homeState.js");
  assert.equal(resolveHomeJobTint("椴木"), "wood");
  assert.equal(resolveHomeJobTint("竹片"), "wood");
  assert.equal(resolveHomeJobTint("胡桃木"), "wood-deep");
  assert.equal(resolveHomeJobTint("植鞣皮革"), "wood-deep");
  assert.equal(resolveHomeJobTint("透明亚克力"), "acrylic");
  assert.equal(resolveHomeJobTint("阳极氧化铝"), "metal");
  assert.equal(resolveHomeJobTint("不锈钢"), "metal");
  assert.equal(resolveHomeJobTint(""), "neutral");
  assert.equal(resolveHomeJobTint(null), "neutral");
  assert.equal(resolveHomeJobTint("自定义未知材料"), "neutral");
});

test("canTuneHomeJob：与任务面板一致，仅流式进行中且非未知/非走边框/非 SD 脱机可用", async () => {
  const { canTuneHomeJob } = await ssrLoadModule("/src/features/home/homeState.js");
  const base = {
    jobId: "job-1",
    workflowId: "wf-1",
    framing: false,
    stateUnknown: false,
    canCancel: true,
    mode: "网络",
    target: "192.0.2.10:23",
  };
  assert.equal(canTuneHomeJob(base, { mode: "network" }, false), true);
  assert.equal(canTuneHomeJob(base, { mode: "sd_offline" }, false), false);
  assert.equal(canTuneHomeJob(base, { mode: "network" }, true), false);
  assert.equal(canTuneHomeJob({ ...base, framing: true }, null, false), false);
  assert.equal(canTuneHomeJob({ ...base, canCancel: false }, null, false), false);
  assert.equal(canTuneHomeJob({ ...base, mode: "" }, null, false), false);
  assert.equal(canTuneHomeJob({ ...base, stateUnknown: true }, null, false), false);
});

test("buildHomeRunItems 与 resolveHomeRunHeading：严格区分单台、多台、待停稳+在刻、走边框、外部占用、发送中与断线", async () => {
  const { buildHomeRunItems, resolveHomeRunHeading } = await ssrLoadModule("/src/features/home/homeState.js");

  // 空闲态
  assert.deepEqual(buildHomeRunItems({}), []);
  assert.equal(resolveHomeRunHeading([]), "想刻点什么？");

  // 仅待确认停稳（stateUnknown）：由红色 halt 横幅负责，不出大卡片
  const haltOnly = buildHomeRunItems({
    jobs: [{ jobId: "job-h", workflowId: "wf-h", stateUnknown: true }],
  });
  assert.deepEqual(haltOnly, []);

  // 待确认停稳 + 另一台在刻：只把在刻那台放进大卡片
  const mixed = buildHomeRunItems({
    jobs: [
      { jobId: "job-h", workflowId: "wf-h", stateUnknown: true },
      { jobId: "job-r", workflowId: "wf-r", stateUnknown: false, target: "192.0.2.11:23", canCancel: true },
    ],
    resolveMachineName: (t) => (t === "192.0.2.11:23" ? "二号机" : ""),
  });
  assert.equal(mixed.length, 1);
  assert.equal(mixed[0].kind, "job");
  assert.equal(mixed[0].view.jobId, "job-r");
  assert.equal(mixed[0].machineName, "二号机");
  assert.equal(resolveHomeRunHeading(mixed), "正在雕刻");

  // 走边框
  const framing = buildHomeRunItems({
    jobs: [{ jobId: "framing-1", workflowId: "framing-1", framing: true, stateUnknown: false }],
  });
  assert.equal(resolveHomeRunHeading(framing), "正在走边框");

  // 单步动作和断线都不能写成“正在雕刻”
  assert.equal(resolveHomeRunHeading(buildHomeRunItems({ jobs: [{ jobId: "job-jog", stateUnknown: false }] })), "机器正在动");
  assert.equal(resolveHomeRunHeading(buildHomeRunItems({ jobs: [{ jobId: "job-r", workflowId: "wf-r" }], stale: true })), "机器状态未知");

  // 外部程序占用（Alarm 不出外部大卡片，Run 出外部大卡片且不编造百分比）
  assert.deepEqual(buildHomeRunItems({ external: { state: "Alarm", label_zh: "报警" } }), []);
  const extNoSd = buildHomeRunItems({
    external: { state: "Run", label_zh: "正在运行", target_key: "network:192.0.2.10:23" },
  });
  assert.equal(extNoSd.length, 1);
  assert.equal(extNoSd[0].kind, "external");
  assert.equal(extNoSd[0].sdPercent, null);
  assert.equal(resolveHomeRunHeading(extNoSd), "激光机忙碌中");

  const extSd = buildHomeRunItems({
    external: { state: "Run", label_zh: "SD 脱机雕刻", sd_percent: 48.6, target_key: "network:192.0.2.10:23" },
  });
  assert.equal(extSd[0].sdPercent, 49);

  // 发送中（刚开始还没编号，无 total_lines 时 percent 为 null，绝不编假数字）
  const sendingNoTotal = buildHomeRunItems({
    tracking: ["track-1"],
    send: { isJobActive: true, activeWorkflowId: "", sendProgress: { lines_sent: 0, total_lines: 0 } },
  });
  assert.equal(sendingNoTotal.length, 1);
  assert.equal(sendingNoTotal[0].kind, "sending");
  assert.equal(sendingNoTotal[0].percent, null);
  assert.equal(resolveHomeRunHeading(sendingNoTotal), "正在发送");

  // 断线失联（lostSend）：标记 stale=true
  const lost = buildHomeRunItems({
    lostSend: true,
    stale: true,
    send: { activeWorkflowId: "wf-lost", pollSafetyNotice: "连接断开" },
  });
  assert.equal(lost.length, 1);
  assert.equal(lost[0].kind, "lost-send");
  assert.equal(lost[0].stale, true);
});

test("searchHighlight 与 filterWorks：按名字与材料搜索、分类叠加及高亮切分", async () => {
  const { splitHighlightParts, matchesSearchQuery } = await ssrLoadModule("/src/shared/lib/searchHighlight.js");
  const { filterWorks, formatWorkCard } = await ssrLoadModule("/src/features/home/homeState.js");

  assert.deepEqual(splitHighlightParts("小猫杯垫", "杯垫"), [
    { text: "小猫", match: false },
    { text: "杯垫", match: true },
  ]);
  assert.deepEqual(splitHighlightParts("COFFEE 招牌", "coffee"), [
    { text: "COFFEE", match: true },
    { text: " 招牌", match: false },
  ]);
  assert.deepEqual(splitHighlightParts("胡桃木门牌", "胡桃 牌"), [
    { text: "胡桃", match: true },
    { text: "木门", match: false },
    { text: "牌", match: true },
  ]);
  assert.equal(matchesSearchQuery(["小猫杯垫", "竹板"], "杯垫 竹"), true);
  assert.equal(matchesSearchQuery(["小猫杯垫", "竹板"], "杯垫 皮革"), false);

  const cards = [
    formatWorkCard({ workflow_id: "w1", status: "completed", display_name: "小猫杯垫", input: { material: "竹板" } }),
    formatWorkCard({ workflow_id: "w2", status: "completed", origin: "voice", display_name: "小狗杯垫", input: { material: "椴木" } }),
    formatWorkCard({ workflow_id: "w3", status: "cancelled", display_name: "客厅门牌", input: { material: "胡桃木" } }),
    formatWorkCard({ workflow_id: "w4", status: "failed", display_name: "皮革钥匙扣", input: { material: "皮革" } }),
  ];

  assert.equal(cards[2].badge, "没刻完");
  assert.equal(cards[3].badge, "没刻完");
  assert.deepEqual(filterWorks(cards, { tab: "all", query: "杯垫" }).map((c) => c.id), ["w1", "w2"]);
  assert.deepEqual(filterWorks(cards, { tab: "ai", query: "杯垫" }).map((c) => c.id), ["w2"]);
  assert.deepEqual(filterWorks(cards, { tab: "incomplete", query: "胡桃木" }).map((c) => c.id), ["w3"]);
  assert.deepEqual(filterWorks(cards, { tab: "incomplete" }).map((c) => c.id), ["w3", "w4"]);
  assert.deepEqual(filterWorks(cards, { tab: "completed", query: "胡桃木" }), []);
});

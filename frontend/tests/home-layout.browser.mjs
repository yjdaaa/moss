// 首页新布局（v7-home）浏览器验收测试：
// - 单台/双台/三台正在雕刻大卡片、走边框、外部占用、状态未知、进度未知、待停稳+另一台在刻、气泵提醒、报警；
// - “停下来”复用面板同一确认与取消接口（点取消不发请求、点确认只发一次、双台只停所选那台）；
// - “微调”直达任务面板并展开微调区、“看画面”与面板条件一致、点卡片其他地方打开任务面板、无嵌套按钮；
// - 进度与任务面板一致；红色提醒排在大卡片上面；首页不新增急停且顶栏急停始终可按；
// - 电脑 1440/1920/960、手机 390/360/844×390 不横向溢出，手机正在雕刻首屏仍可见入口。
// Run: node scripts/test-frontend-browser.mjs tests/home-layout.browser.mjs
import assert from "node:assert/strict";
import { openApp, openAppEnv, PHONES } from "./_appFixture.mjs";

const JOB_A = {
  job_id: "job-home-a",
  workflow_id: "wf-home-a",
  mode: "network",
  target: "192.0.2.10:23",
  state: "running",
  phase: "streaming",
  lines_sent: 37,
  total_lines: 100,
  elapsed_ms: 62_000,
};
const JOB_B = {
  job_id: "job-home-b",
  workflow_id: "wf-home-b",
  mode: "network",
  target: "192.0.2.11:23",
  state: "running",
  phase: "streaming",
  lines_sent: 62,
  total_lines: 100,
  elapsed_ms: 48_000,
};
const JOB_C = {
  job_id: "job-home-c",
  workflow_id: "wf-home-c",
  mode: "serial",
  target: "COM4",
  state: "running",
  phase: "streaming",
  lines_sent: 18,
  total_lines: 100,
  elapsed_ms: 21_000,
};

const MACHINES = [
  { display_name: "客厅 Wi-Fi 雕刻机", target: "192.0.2.10:23" },
  { display_name: "工坊二号机", target: "192.0.2.11:23" },
  { display_name: "桌面 USB 机", target: "COM4" },
];

const wake = (page) => page.evaluate(() => window.dispatchEvent(new Event("moss:job-wakeup")));

async function assertEstopReachableAndNoOverflow(page, label) {
  const res = await page.evaluate(() => {
    const estop = document.getElementById("nav-estop");
    const home = document.querySelector('[data-page="home"]');
    const nestedButtons = document.querySelectorAll("button button").length;
    const homeEstops = home ? home.querySelectorAll("[data-estop]").length : 0;
    const er = estop?.getBoundingClientRect();
    const inset = 6;
    const pts = er
      ? [
          [er.left + er.width / 2, er.top + er.height / 2],
          [er.left + inset, er.top + inset],
          [er.right - inset, er.top + inset],
          [er.left + inset, er.bottom - inset],
          [er.right - inset, er.bottom - inset],
        ]
      : [];
    const hits = pts.map(([x, y]) => {
      const top = document.elementFromPoint(x, y);
      return Boolean(top && (estop.contains(top) || top.closest("#app-dialog-estop")));
    });
    return {
      overflowX: document.documentElement.scrollWidth - window.innerWidth,
      nestedButtons,
      homeEstops,
      allHits: hits.length === 5 && hits.every(Boolean),
    };
  });
  assert.ok(res.overflowX <= 1, `${label}：不横向溢出（overflowX=${res.overflowX}）`);
  assert.equal(res.nestedButtons, 0, `${label}：按钮不能嵌套按钮`);
  assert.equal(res.homeEstops, 0, `${label}：首页不新增急停按钮`);
  assert.equal(res.allHits, true, `${label}：顶栏急停中心与四角全部直接可按`);
}

function makeRecentList(st, count = 8) {
  const names = [
    ["wf-home-a", "山野木牌", "椴木", "sending"],
    ["wf-home-b", "工具箱铭牌", "阳极氧化铝", "completed"],
    ["wf-home-c", "透明亚克力挂牌", "亚克力", "completed"],
    ["wf-r4", "小猫杯垫", "胡桃木", "completed"],
    ["wf-r5", "生日祝福牌", "椴木", "completed"],
    ["wf-r6", "皮革钥匙扣", "皮革", "completed"],
    ["wf-r7", "竹制书签", "竹片", "completed"],
    ["wf-r8", "不锈钢名片", "不锈钢", "completed"],
    ["wf-r9", "第九件作品", "椴木", "completed"],
  ];
  return names.slice(0, count).map(([id, name, material, status], idx) =>
    st.workflow(id, {
      status,
      display_name: name,
      updated_at: 1766500000 - idx * 3600,
      input: { text: name, material, thickness_mm: material === "阳极氧化铝" ? null : 3, origin: "center" },
    }),
  );
}

const env = await openAppEnv();
try {
  // ------------------------------------------------------------------------
  // 1. 电脑端单台大卡片：内容、材料色、取消确认与取消不发请求、进度与面板一致、
  //    “微调”直达展开、“看画面”跳转、点击卡片空白打开面板、入口细条与 8 个四列作品
  // ------------------------------------------------------------------------
  {
    let offline = false;
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [JOB_A],
      handler(reqPath, body, state) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        if (reqPath === "/api/jobs/stop-targets" && offline) {
          return { httpStatus: 503, body: { success: false } };
        }
        if (reqPath === "/api/workflow" && body.action === "cancel") {
          state.jobs = state.jobs.filter((j) => j.workflow_id !== body.workflow_id);
          return { workflow_id: body.workflow_id, status: "cancelled" };
        }
        return null;
      },
    });
    try {
      st.recent = makeRecentList(st, 9);
      await open("/");
      // 先收起自动展开的任务面板，观察首页大卡片
      await page.locator("#job-progress-minimize").click();
      await page.locator("#job-progress-dock").waitFor({ state: "detached" });

      const card = page.getByTestId("home-run");
      await card.waitFor();
      assert.equal(await card.getAttribute("data-material-tint"), "wood", "椴木使用暖木材料色");
      assert.match(await page.locator("h1.m-page-h1").innerText(), /^正在雕刻$/);
      assert.match(await card.innerText(), /山野木牌/);
      // 机器名由 /api/machines 单独读取，会比卡片晚到
      await card.filter({ hasText: "椴木 · 3 mm · 40 × 15 mm · 客厅 Wi-Fi 雕刻机" }).waitFor();
      assert.equal((await card.getByTestId("home-run-percent").innerText()).trim(), "37%");
      assert.match(await card.innerText(), /剩余约/);

      // 四个入口收成细条并出现“接着准备下一件”；最近刻过四列显示 8 个，且已在顶部大卡片展示的山野木牌不重复上榜
      await page.getByRole("heading", { name: "接着准备下一件" }).waitFor();
      assert.equal(await page.getByTestId("home-make-grid").evaluate((el) => el.classList.contains("is-slim")), true);
      assert.equal(await page.locator('[data-testid="home-make-grid"] .m-make-art').count(), 0, "正在雕刻时入口收成细条不带大图");
      assert.equal(await page.locator('[data-testid="home-recents"] [data-testid="work-item"]').count(), 8, "电脑端最近刻过显示 8 个");
      assert.equal(
        await page.locator('[data-testid="home-recents"] [data-work-id="wf-home-a"]').count(),
        0,
        "顶部大卡片已在展示正在雕刻的山野木牌，下方最近刻过不重复显示",
      );
      await assertEstopReachableAndNoOverflow(page, "1440 单台大卡片");

      // 大卡片与任务面板进度一致
      const cardPct = (await card.getByTestId("home-run-percent").innerText()).replace(/\s+/g, "");
      await card.click();
      await page.locator("#job-progress-dock").waitFor();
      assert.equal((await page.locator("#job-progress-percent-0").innerText()).trim(), cardPct, "大卡片与面板百分比一致");
      await page.locator("#job-progress-minimize").click();
      await page.locator("#job-progress-dock").waitFor({ state: "detached" });

      // 点“微调”打开任务面板并直接展开微调区
      await card.getByTestId("home-run-tune").click();
      await page.locator("#job-progress-dock").waitFor();
      await page.locator("#job-progress-dock").getByRole("group", { name: "实时功率与速度" }).waitFor();
      await page.locator("#job-progress-minimize").click();
      await page.locator("#job-progress-dock").waitFor({ state: "detached" });

      // 桌面端显示“看画面”按钮并可打开摄像头页
      await card.getByTestId("home-run-camera").click();
      assert.equal(new URL(page.url()).pathname, "/device/camera");
      await open("/");
      await page.locator("#job-progress-minimize").click().catch(() => {});
      await card.waitFor();

      // 点“停下来”先弹确认，点取消不发请求
      const cancelPosts = () => st.posts.filter((p) => p.path === "/api/workflow" && p.body?.action === "cancel");
      await card.getByTestId("home-run-cancel").click();
      const dialog = page.getByTestId("app-dialog");
      await dialog.waitFor();
      assert.match(await dialog.innerText(), /取消这次加工/);
      await dialog.locator('[data-dialog-action="cancel"]').click();
      await dialog.waitFor({ state: "detached" });
      assert.equal(cancelPosts().length, 0, "确认框点取消后不发取消请求");

      // 大卡片在时直接按顶栏急停，可按且发一次 emergency_stop
      await page.locator("#nav-estop").click();
      await page.getByTestId("app-dialog").filter({ hasText: "已发送急停" }).waitFor();
      assert.equal(
        st.posts.filter((p) => p.path === "/api/safe-action" && p.body?.action === "emergency_stop").length,
        1,
      );
      await page.keyboard.press("Escape");

      // 轮询断线：大卡片显示“状态未知”，不出现旧百分比 37%
      offline = true;
      await wake(page);
      await card.getByTestId("home-run-percent").filter({ hasText: "状态未知" }).waitFor();
      assert.doesNotMatch(await card.innerText(), /37%/, "断线状态未知绝不显示旧百分比");
      assert.ok(await card.getByTestId("home-run-cancel").isEnabled(), "断线仍保留停下来按钮");
      offline = false;
      await wake(page);
      await card.getByTestId("home-run-percent").filter({ hasText: "37%" }).waitFor();

      // 再次点“停下来”并确认，只发一次正确的取消请求
      await card.getByTestId("home-run-cancel").click();
      await dialog.waitFor();
      // 确认框卸载早于异步取消请求，等夹具实际回复后再核对请求数量与目标。
      await Promise.all([
        page.waitForResponse((res) => res.url().endsWith("/api/workflow") &&
          res.request().method() === "POST" && res.request().postDataJSON()?.action === "cancel"),
        dialog.locator('[data-dialog-action="confirm"]').click(),
      ]);
      await dialog.waitFor({ state: "detached" });
      assert.deepEqual(
        cancelPosts().map((p) => p.body),
        [{ action: "cancel", workflow_id: "wf-home-a" }],
        "确认停下来后只发一次正确的 workflow cancel",
      );

      // 确认任务结束后首页回到平时状态：4 列入口带 172px 大图，4 列作品高 206px
      await wake(page);
      await page.locator("h1.m-page-h1").filter({ hasText: "想刻点什么？" }).waitFor();
      const artHeight = await page.locator('[data-testid="home-make-text"] .m-make-art').evaluate((el) => Math.round(el.getBoundingClientRect().height));
      const coverHeight = await page.locator('[data-testid="home-recents"] .m-cover').first().evaluate((el) => Math.round(el.getBoundingClientRect().height));
      assert.ok(artHeight >= 165 && artHeight <= 180, `平时入口图片高约 172，实际 ${artHeight}`);
      assert.ok(coverHeight >= 200 && coverHeight <= 214, `平时作品图高约 206，实际 ${coverHeight}`);

      // 1920 与 960 宽度不溢出
      for (const vp of [{ width: 1920, height: 1080 }, { width: 960, height: 640 }]) {
        await page.setViewportSize(vp);
        await assertEstopReachableAndNoOverflow(page, `平时 ${vp.width}×${vp.height}`);
      }
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ------------------------------------------------------------------------
  // 2. 双台 / 三台并排与换行：双台点“停下来”只停点的那台；进度未知不显示假数字
  // ------------------------------------------------------------------------
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "dark",
      jobs: [JOB_A, JOB_B, JOB_C],
      handler(reqPath, body, state) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        if (reqPath === "/api/workflow" && body.action === "cancel") {
          state.jobs = state.jobs.filter((j) => j.workflow_id !== body.workflow_id);
          return { workflow_id: body.workflow_id, status: "cancelled" };
        }
        return null;
      },
    });
    try {
      st.recent = makeRecentList(st, 8).map((wf) =>
        ["wf-home-a", "wf-home-b", "wf-home-c"].includes(wf.workflow_id) ? { ...wf, status: "sending" } : wf,
      );
      await open("/");
      await page.locator("#job-progress-minimize").click();
      await page.locator("#job-progress-dock").waitFor({ state: "detached" });

      const cards = page.getByTestId("home-run-card");
      await cards.nth(2).waitFor();
      assert.equal(await cards.count(), 3, "三台同时刻渲染三张小卡片");
      // 前两台并排同一行，第三台自动换行
      const boxes = await cards.evaluateAll((els) => els.map((el) => {
        const r = el.getBoundingClientRect();
        return { top: Math.round(r.top), left: Math.round(r.left) };
      }));
      assert.ok(Math.abs(boxes[0].top - boxes[1].top) <= 4, `前两台并排 ${JSON.stringify(boxes)}`);
      assert.ok(boxes[2].top > boxes[0].top + 40, `第三台换行 ${JSON.stringify(boxes)}`);
      assert.equal(await cards.nth(0).getAttribute("data-material-tint"), "wood");
      assert.equal(await cards.nth(1).getAttribute("data-material-tint"), "metal");
      assert.equal(await cards.nth(2).getAttribute("data-material-tint"), "acrylic");
      await assertEstopReachableAndNoOverflow(page, "1440 深色三台");

      // 切到双台并停掉第二台（wf-home-b），第一台（wf-home-a）必须不受影响
      st.jobs = [JOB_A, JOB_B];
      await wake(page);
      await page.waitForFunction(() => document.querySelectorAll('[data-testid="home-run-card"]').length === 2);
      const secondCard = page.locator('[data-testid="home-run-card"][data-workflow-id="wf-home-b"]');
      await secondCard.getByTestId("home-run-cancel").click();
      await page.locator('[data-dialog-action="confirm"]').click();
      await secondCard.waitFor({ state: "detached" });
      assert.deepEqual(
        st.posts.filter((p) => p.path === "/api/workflow" && p.body?.action === "cancel").map((p) => p.body),
        [{ action: "cancel", workflow_id: "wf-home-b" }],
        "双台时只停点的那台",
      );
      assert.deepEqual(st.jobs.map((j) => j.workflow_id), ["wf-home-a"], "另一台仍在正常运行");

      // 进度未知（total_lines=0）与无材料：不显示假百分比，材料色为中性
      st.jobs = [{ ...JOB_A, workflow_id: "wf-unknown-mat", total_lines: 0, lines_sent: 0 }];
      await wake(page);
      const single = page.getByTestId("home-run");
      await single.getByTestId("home-run-percent").filter({ hasText: "进度未知" }).waitFor();
      assert.doesNotMatch(await single.innerText(), /\b0%/, "进度未知不显示 0% 假数字");
      assert.equal(await single.getAttribute("data-material-tint"), "neutral", "未知材料用中性背景色");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ------------------------------------------------------------------------
  // 3. 红色提醒（气泵未关、待确认停稳 + 另一台在刻）排在大卡片上面；
  //    mustShowAir 时首页不显示“看画面”；走边框与外部占用行为与面板一致
  // ------------------------------------------------------------------------
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [{ ...JOB_A, state: "unknown" }, JOB_B],
      handler(reqPath) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        return null;
      },
    });
    try {
      st.recent = makeRecentList(st, 4).map((wf) =>
        wf.workflow_id === "wf-home-b" ? { ...wf, status: "sending" } : wf,
      );
      await open("/");
      await page.locator("#job-progress-minimize").click();
      await page.locator("#job-progress-dock").waitFor({ state: "detached" });

      const halt = page.locator("#emergency-alert-bar");
      const runCard = page.getByTestId("home-run");
      await halt.waitFor();
      await runCard.waitFor();
      const [haltBox, cardBox] = await Promise.all([halt.boundingBox(), runCard.boundingBox()]);
      assert.ok(haltBox.y + haltBox.height <= cardBox.y + 1, "待确认停稳顶部红条必须排在大卡片上面");
      assert.equal(await page.locator('[data-banner-kind="halt"]').count(), 0, "首页不再重复渲染 halt 横幅");
      assert.match(await runCard.innerText(), /工具箱铭牌.*62%/s, "只把正在运行的那台放进大卡片");

      // 气泵未关提醒：收进全站唯一顶部红条且排在大卡片上面，不再压掉大卡片“看画面”
      st.airOff = [{ job_id: "job-air-1", target: "192.0.2.10:23", manual_air_off_hint: "请手动关闭气泵" }];
      st.jobs = [JOB_B];
      await wake(page);
      await halt.filter({ hasText: "请手动关闭气泵" }).waitFor();
      const [airBox, cardBox2] = await Promise.all([halt.boundingBox(), runCard.boundingBox()]);
      assert.ok(airBox.y + airBox.height <= cardBox2.y + 1, "气泵未关顶部红条必须排在大卡片上面");
      assert.equal(await page.locator('[data-banner-kind="air-off"]').count(), 0, "首页不再重复渲染 air-off 横幅");
      st.airOff = [];

      // 走边框：显示暂停与停止走边框，不显示记断点取消“停下来”与“微调”
      st.jobs = [{ ...JOB_A, job_id: "framing-1", workflow_id: "framing-1", lines_sent: 3, total_lines: 8 }];
      await wake(page);
      await page.locator("#job-progress-minimize").click().catch(() => {});
      await runCard.getByTestId("home-run-pause").waitFor();
      await runCard.getByTestId("home-run-stop-framing").waitFor();
      assert.equal(await runCard.getByTestId("home-run-cancel").count(), 0);
      assert.equal(await runCard.getByTestId("home-run-tune").count(), 0);

      // 外部程序占用（无 SD 百分比）：不显示停下来、不编造假百分比
      st.jobs = [];
      st.live = { state: "Run", label_zh: "正在运行", non_idle: true, local_active: false, busy: true, target_key: "network:192.0.2.10:23", mpos: [12, 34, 0], feed: 1500, spindle: 350 };
      await open("/");
      await page.locator("#job-progress-minimize").click().catch(() => {});
      await runCard.waitFor();
      assert.equal(await runCard.getAttribute("data-run-kind"), "external");
      assert.equal(await runCard.getByTestId("home-run-cancel").count(), 0);
      assert.doesNotMatch(await runCard.getByTestId("home-run-percent").innerText(), /%/, "无 SD 百分比时不显示假百分数");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ------------------------------------------------------------------------
  // 4. 手机端（390 / 360 / 横屏 844×390）：竖排大卡片，首屏仍可见入口；
  //    独立 Android 不显示“看画面”；所有按钮触摸目标 ≥ 44px；无横向溢出
  // ------------------------------------------------------------------------
  for (const vpName of ["portrait", "small", "landscape"]) {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: PHONES[vpName],
      touch: true,
      theme: vpName === "small" ? "dark" : "light",
      jobs: [JOB_A],
      handler(reqPath) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        return null;
      },
    });
    try {
      st.recent = makeRecentList(st, 6);
      await open("/");
      if (vpName !== "landscape") {
        await page.locator("#job-progress-minimize").click().catch(() => {});
        await page.locator("#job-progress-dock").waitFor({ state: "detached" }).catch(() => {});
      }
      const card = page.getByTestId("home-run");
      await card.waitFor();
      assert.equal(await card.getByTestId("home-run-camera").count(), 0, "独立 Android 面板无摄像头入口，首页同样不显示看画面");
      await assertEstopReachableAndNoOverflow(page, `手机 ${vpName}`);

      // 检查所有按钮触摸目标 ≥ 44×44
      const smallBtns = await card.locator("button:visible").evaluateAll((els) =>
        els.filter((el) => {
          const r = el.getBoundingClientRect();
          return r.width < 44 || r.height < 44;
        }).map((el) => el.textContent?.trim()),
      );
      assert.deepEqual(smallBtns, [], `手机 ${vpName} 卡片内按钮触摸目标 ≥ 44px`);

      // 竖屏首屏必须能看到入口（在底部导航条上方露出）
      if (vpName !== "landscape") {
        const makeBox = await page.getByTestId("home-make-text").boundingBox();
        const tabBox = await page.getByTestId("phone-tabbar").boundingBox();
        assert.ok(
          makeBox && tabBox && makeBox.y < tabBox.y - 20,
          `手机 ${vpName} 正在雕刻首屏仍须看到入口 (make.y=${makeBox?.y}, tab.y=${tabBox?.y})`,
        );
      }
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  console.log("HOME_LAYOUT_BROWSER_TEST=PASS");
} finally {
  await env.close();
}

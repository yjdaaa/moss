// 2026-11-23（r58）易用性改版浏览器测试：
// 1) 1280×760 首屏可见「计算加工轨迹」与急停（顶栏 + 卡内），空态预览占位紧凑，滚动时操作卡 sticky 常驻，对刀起点不截断；
// 2) 点击顶栏硬件胶囊打开统一「设备连接」面板，切换连接方式与输入 IP 不自动发探测/扫描请求，Esc 关闭并还原焦点，跨页共享同一份连接摘要；
// 3) 创作画板 1280×760 首屏可见吸底操作条（材料·厚度、连接状态、生成预览、确认发送），点击「确认发送」仍弹出 SendConfirmDialog 确认框；
// 4) 材料实验室标定向导点「稍后」收成单行（带「继续」）并跨刷新保持；语音中心两条独立提示可单独关闭并记住。
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

const { local, context, page, close } = await openTestPage({ viewport: { width: 1280, height: 760 } });
try {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));

  const apiCalls = {
    connectionCheck: 0,
    discover: 0,
    confirmSend: 0,
    stopTargets: 0,
    drawPreview: 0,
    lastDrawPreviewBody: null,
    lastTextBody: null,
    serveRecent: false,
    savedExports: [],
  };
  // 第 7 节用：模拟内置语音四胶囊、空跑与新版本提示的顶栏
  const topbarMock = { info: null };
  const mockVoice = {
    mode: "official",
    strict: false,
    writes: [], // 会改设置的语音命令，急停测试用来确认被放弃的对话框没有写入
  };
  await page.exposeFunction("__usabilityInvoke", async (command, args = {}) => {
    if (command === "get_backend_origin") return "http://127.0.0.1:9666";
    if (command === "get_desktop_session") return "a".repeat(64);
    const buildVoiceStatus = () => ({
      mode: mockVoice.mode,
      settings: { builtin_ws_port: 8000, builtin_http_port: 8003, official_mcp_endpoint: "wss://example.test/mcp/?token=***", official_mcp_endpoint_set: true },
      bridge: { connected: true },
      strict: { enabled: mockVoice.strict, from_env: false },
      gateway: { enabled: false },
      mcp_endpoint: "wss://example.test/mcp/?token=***",
      mcp: { endpoints: [], tools: [], max_extra_endpoints: 4 },
    });
    if (command === "voice_status") return buildVoiceStatus();
    if (["voice_strict_set", "voice_set_mode", "voice_local_save"].includes(command)) mockVoice.writes.push(command);
    if (command === "voice_strict_set") {
      mockVoice.strict = Boolean(args.enabled);
      return { enabled: mockVoice.strict, applied: true, needs_restart: false, env_file: ".env" };
    }
    if (command === "voice_mode_changes") {
      return { changes: [`切换到 ${args.target || args.mode || "目标链路"}`] };
    }
    if (command === "voice_set_mode") {
      mockVoice.mode = args.mode || args.target || "builtin";
      return buildVoiceStatus();
    }
    if (command === "voice_builtin_status") {
      return {
        running: false,
        mode: "echo",
        link_mode: mockVoice.mode,
        ws_port: 8000,
        http_port: 8003,
        models: {},
        jev: { key_set: false, voice_enabled: false, feedback_enabled: false },
        local: {
          settings: {},
          models: [
            { id: "silero_vad_v6", kind: "vad", label: "Silero v6.2", installed: true },
            { id: "qwen3_asr_0_6b", kind: "asr", label: "Qwen3-ASR", installed: true },
            { id: "qwen3_tts_1_7b", kind: "tts", label: "Qwen3-TTS 1.7B", installed: true },
          ],
          helper_found: false,
        },
        sessions: [],
        events: [],
        devices: [],
      };
    }
    if (command === "save_export_file") {
      apiCalls.savedExports.push({
        filename: args.filename,
        size: Array.isArray(args.bytes) ? args.bytes.length : 0,
        text: Array.isArray(args.bytes) ? Buffer.from(args.bytes).toString("utf8") : "",
      });
      return `<path>/${args.filename || "export.json"}`;
    }
    return {};
  });

  await context.addInitScript(() => {
    window.__TAURI__ = {
      core: {
        invoke: (command, args) => window.__usabilityInvoke(command, args),
      },
      event: { listen: async () => () => {} },
    };
    // 上次发送过同一图案：画板发送确认必须再勾「已移动材料或原点」
    localStorage.setItem("laserLab.repeatSend.v1.lastAcceptedFingerprint", "b".repeat(64));
  });

  await context.route("**/*", async (route) => {
    const target = new URL(route.request().url());
    if (target.origin === new URL(local).origin && !target.pathname.startsWith("/api/") && !target.pathname.startsWith("/v1/")) {
      return route.continue();
    }
    if (target.pathname === "/api/system/info" && topbarMock.info) {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: topbarMock.info }),
      });
    }
    if (target.pathname === "/api/system/check-update" && topbarMock.info) {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: { has_update: true, current_version: "0.6.0", latest_version: "0.6.1" } }),
      });
    }
    if (target.pathname === "/api/jobs/stop-targets") apiCalls.stopTargets += 1;
    if (target.pathname === "/api/ai/providers" && route.request().method() === "GET") {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: {
            registry_revision: 1,
            providers: [{
              id: "ali", name: "百炼", protocol: "dashscope", enabled: true, has_key: true, key_hint: "sk-ab••••9f2c",
              models: [{ id: "qwen-plus", display_name: "Qwen Plus", detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "heuristic_rule" }],
              binding_scope: { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" },
            }],
            slots: {},
          },
        }),
      });
    }
    if (target.pathname === "/api/connection/check") {
      apiCalls.connectionCheck += 1;
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: { network_connected: true, serial_connected: true, summary: "Idle ($32=1)" } }),
      });
    }
    if (target.pathname === "/api/connection/disconnect") {
      apiCalls.connectionDisconnect = (apiCalls.connectionDisconnect || 0) + 1;
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: { connected: false } }),
      });
    }
    if (target.pathname === "/api/ui/serial-ports") {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: { ports: ["/dev/cu.Bluetooth-Incoming-Port"] } }),
      });
    }
    if (target.pathname === "/api/ui/discover-controllers") {
      apiCalls.discover += 1;
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: { controllers: [], busy: [], checked: 0, not_controllers: 0, hint: "" } }),
      });
    }
    if (target.pathname === "/api/ui/material-options") {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: {
            materials: [
              { name: "椴木", thicknesses: [3, 5] },
              { name: "亚克力", thicknesses: [3] },
            ],
          },
        }),
      });
    }
    if (target.pathname === "/api/text-task/generate") {
      try {
        apiCalls.lastTextBody = JSON.parse(route.request().postData() || "null");
      } catch {
        apiCalls.lastTextBody = null;
      }
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: {
            workflow_id: "wf-wb-reg-1",
            status: "preview_ready",
            artifacts: {
              width_mm: 40,
              height_mm: 15,
              origin: "center",
              origin_note: "开刻前把激光头移到木牌中心",
              frame_mm: { min_x: -20, max_x: 20, min_y: -7.5, max_y: 7.5 },
              actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
              time_estimate: { estimated_seconds: 18, estimated_minutes: 0.3 },
            },
          },
        }),
      });
    }
    if (target.pathname.endsWith("/material-lab/bootstrap")) {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: {
            materials: {
              power_scale: 1000,
              materials: {
                椴木: {
                  aliases: [],
                  thicknesses: {
                    "3": {
                      engrave: { raster: { laser_min_power: 0, laser_max_power: 500, feed_rate: 1800, travel_rate: 3000, threshold: 128, passes: 1, pixel_size_mm: 0.1 } },
                    },
                  },
                },
                亚克力: {
                  aliases: [],
                  thicknesses: {
                    "3": {
                      engrave: { raster: { laser_min_power: 0, laser_max_power: 600, feed_rate: 1200, travel_rate: 3000, threshold: 128, passes: 1, pixel_size_mm: 0.1 } },
                    },
                  },
                },
              },
            },
          },
        }),
      });
    }
    if (target.pathname === "/api/draw/preview") {
      apiCalls.drawPreview += 1;
      try {
        apiCalls.lastDrawPreviewBody = JSON.parse(route.request().postData() || "null");
      } catch {
        apiCalls.lastDrawPreviewBody = null;
      }
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: {
            workflow_id: "wf-draw-dock-1",
            status: "preview_ready",
            speech: "预览已生成",
            next_actions: ["confirm_send"],
            artifacts: {
              origin: apiCalls.lastDrawPreviewBody.origin,
              mode: "vector",
              width_mm: 50,
              height_mm: 35,
            },
            web: {
              gcode_preview_url: "",
              image_preview_url: "",
            },
            draw_lab: {
              content_fingerprint: "b".repeat(64),
              job_summary: {
                material: "椴木",
                thickness_mm: 3,
                mode: "vector",
                actual_width_mm: 50,
                actual_height_mm: 35,
                line_count: 48,
                estimated_seconds: 12,
                can_send: true,
                parameter_source: "library",
              },
            },
          },
        }),
      });
    }
    if (target.pathname === "/api/workflow") {
      const body = JSON.parse(route.request().postData() || "{}");
      if (body.action === "confirm_send") {
        apiCalls.confirmSend += 1;
      }
      if (body.action === "recent" && apiCalls.serveRecent) {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: {
              workflows: [{
                workflow_id: "wf-recent-1",
                source_type: "text",
                status: "completed",
                updated_at: 1764100000,
                input: { text: "李四\n2026", font_size_mm: 9, text_fill: "hatch", origin: "center", material: "椴木", thickness_mm: 3 },
                artifacts: { actual_params: { laser_max_power: 300, power_scale: 1000, feed_rate: 1500, passes: 1 } },
              }],
            },
          }),
        });
      }
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: { workflows: [] } }),
      });
    }
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ success: true, result: { workflows: [], jobs: [], ports: [], mcp: {}, approvals: [] } }),
    });
  });

  // ========== 1. 雕刻工作台：1280×760 首屏主按钮与急停常驻可见 ==========
  await page.goto(new URL("index.html", local).href, { waitUntil: "domcontentloaded" });
  await page.locator(".ob-canvas").waitFor({ timeout: 20_000 });

  const genBtn = page.getByRole("button", { name: "计算加工轨迹", exact: true });
  const cardEstop = page.locator("#btn-estop-trigger");
  const navEstop = page.locator("#nav-estop");
  await genBtn.waitFor({ timeout: 10_000 });

  // B4 / B7 / B8（2026-11-23 r59）：侧栏与卡片头无重复英文徽标、卡内急停与终端改人话、无刀路时反馈默认收起成标题行、对刀起点带小图示
  assert.equal(await page.locator(".ob-nav-tag").count(), 0, "侧栏不再显示 HOST/CAD/LAB 等英文徽标");
  assert.equal(await page.locator(".ob-k").count(), 0, "卡片头不再重复显示英文小标");
  assert.equal((await cardEstop.innerText()).trim(), "紧急停止（软件复位）");
  assert.equal(await cardEstop.getAttribute("title"), "发送 0x18 软件复位；紧急情况请按机器实体急停");
  assert.match(await page.locator("#consoleFeed").innerText(), /开始雕刻或探测设备后，这里显示与雕刻机的实时通信记录/);
  assert.equal(await page.locator('[data-wb-card="feedback"]').getAttribute("data-wb-collapsed"), "true", "无刀路且无反馈历史时加工反馈默认收起成标题行");
  assert.equal(await page.locator('label:has(#wb-text-origin) svg.origin-badge[data-origin="center"]').count(), 1, "矢量文字起点选择旁显示木牌中心红点图示");

  const genBox = await genBtn.boundingBox();
  const cardEstopBox = await cardEstop.boundingBox();
  const navEstopBox = await navEstop.boundingBox();
  assert.ok(genBox && genBox.y >= 0 && genBox.y + genBox.height <= 760, `1280×760 首屏必须完整看到「计算加工轨迹」，实际 bottom=${genBox && genBox.y + genBox.height}`);
  assert.ok(cardEstopBox && cardEstopBox.y >= 0 && cardEstopBox.y + cardEstopBox.height <= 760, `1280×760 首屏必须完整看到卡内急停条，实际 bottom=${cardEstopBox && cardEstopBox.y + cardEstopBox.height}`);
  assert.ok(navEstopBox && navEstopBox.y >= 0 && navEstopBox.y + navEstopBox.height <= 760, "顶栏急停必须在首屏可见");

  const assertEstopHitSelf = async (label) => {
    const box = await navEstop.boundingBox();
    assert.ok(box && box.width > 40 && box.height > 20, `${label}：#nav-estop 必须可见`);
    const cx = box.x + box.width / 2;
    const cy = box.y + box.height / 2;
    const hit = await page.evaluate(([x, y]) => {
      const el = document.elementFromPoint(x, y);
      return {
        matched: Boolean(el && el.closest("#nav-estop")),
        desc: el ? `${el.tagName}#${el.id || ""}.${String(el.className || "")}` : "null",
      };
    }, [cx, cy]);
    assert.equal(hit.matched, true, `${label}：#nav-estop 中心点 elementFromPoint 必须命中急停本身，实际命中 ${hit.desc}`);
  };

  // 第 7 条：未探测时顶栏硬件胶囊使用中性灰 ob-pill--off，不误用故障红 ob-pill--bad
  const initialHwClass = await page.locator("#nav-hardware-status").getAttribute("class");
  assert.match(initialHwClass, /\bob-pill--off\b/, "尚未探测时硬件胶囊应为中性灰色 ob-pill--off");
  assert.doesNotMatch(initialHwClass, /\bob-pill--bad\b/, "尚未探测时不得误显红色故障态");
  await assertEstopHitSelf("1280×760 默认顶栏");

  // 第 3 条：空态预览区弹性填满监视舱消除中部空洞，左栏折叠时又能自动压回紧凑最小高度
  const emptyBox = await page.locator(".chamber-viewport.is-empty").boundingBox();
  const initialDispatchBox = await page.locator('[data-wb-card="monitor"] .job-dispatch-card').boundingBox();
  assert.ok(emptyBox && emptyBox.height >= 90, `空态预览占位至少保持 96px 最小高度，实际 height=${emptyBox?.height}`);
  assert.ok(
    emptyBox && initialDispatchBox && initialDispatchBox.y - (emptyBox.y + emptyBox.height) <= 24,
    `空态预览区与底部操作卡之间不得裂出中部空白洞，实际间距=${initialDispatchBox && emptyBox && (initialDispatchBox.y - (emptyBox.y + emptyBox.height))}`,
  );

  // B3（2026-11-23 r60）：「现场移头与对刀原点」默认收起；展开后记住 foldState，未连接时全部按钮禁用并说明原因，
  // 且 1280×760 首屏的计算/开始/急停操作区不被挤出首屏、也不被 sticky 遮挡，顶栏与卡内急停中心点均命中自身
  const headJog = page.locator("#wb-head-jog");
  assert.equal(await headJog.evaluate((el) => el.open), false, "现场移头与对刀原点面板默认必须收起");
  await page.locator("#wb-head-jog-toggle").click();
  assert.equal(await headJog.evaluate((el) => el.open), true, "点击标题展开现场移头面板");
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_ui_fold_wb-head-jog")), "open", "展开状态记入 foldState");
  assert.equal(await page.locator("#wb-jog-step").isDisabled(), true, "未连接时步长下拉禁用");
  for (const sel of ["#wb-jog-x-minus", "#wb-jog-x-plus", "#wb-jog-y-plus", "#wb-jog-y-minus", "#wb-jog-set-origin", "#wb-jog-unlock"]) {
    assert.equal(await page.locator(sel).isDisabled(), true, `未连接时 ${sel} 必须禁用`);
  }
  assert.match(await page.locator("#wb-jog-reason").innerText(), /尚未配置设备地址|握手探测/);
  await assertEstopHitSelf("1280×760 展开现场移头面板时顶栏急停");
  const cardEstopWhenJogOpen = await cardEstop.boundingBox();
  const genWhenJogOpen = await genBtn.boundingBox();
  const jogBox = await headJog.boundingBox();
  const dispatchWhenJogOpen = await page.locator('[data-wb-card="monitor"] .job-dispatch-card').boundingBox();
  assert.ok(
    genWhenJogOpen && genWhenJogOpen.y >= 0 && genWhenJogOpen.y + genWhenJogOpen.height <= 760,
    `展开现场移头面板后 1280×760 首屏仍须完整显示「计算加工轨迹」，实际 bottom=${genWhenJogOpen && genWhenJogOpen.y + genWhenJogOpen.height}`,
  );
  assert.ok(
    cardEstopWhenJogOpen && cardEstopWhenJogOpen.y >= 0 && cardEstopWhenJogOpen.y + cardEstopWhenJogOpen.height <= 760,
    `展开现场移头面板后 1280×760 首屏仍须完整显示卡内急停，实际 bottom=${cardEstopWhenJogOpen && cardEstopWhenJogOpen.y + cardEstopWhenJogOpen.height}`,
  );
  assert.ok(
    jogBox && dispatchWhenJogOpen && jogBox.y + jogBox.height <= dispatchWhenJogOpen.y,
    `展开现场移头面板不得被吸底操作卡遮挡（jogBottom=${jogBox && jogBox.y + jogBox.height}, dispatchTop=${dispatchWhenJogOpen?.y}）`,
  );
  const cardEstopHit = await page.evaluate(([x, y]) => Boolean(document.elementFromPoint(x, y)?.closest("#btn-estop-trigger")), [
    cardEstopWhenJogOpen.x + cardEstopWhenJogOpen.width / 2,
    cardEstopWhenJogOpen.y + cardEstopWhenJogOpen.height / 2,
  ]);
  assert.equal(cardEstopHit, true, "展开现场移头面板后卡内急停中心点必须命中自身");
  await page.locator("#wb-head-jog-toggle").click();
  assert.equal(await headJog.evaluate((el) => el.open), false);
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_ui_fold_wb-head-jog")), "closed", "收起状态记入 foldState");

  // 展开左侧填充高级设置拉长页面后，主操作与卡内急停在首屏及滚动中均因 sticky 保持在可视区内
  const waitFrames = () =>
    page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const waitTransitionsDone = (selector) =>
    page.evaluate((sel) => new Promise((resolve) => {
      const el = document.querySelector(sel);
      const running = el ? el.getAnimations().filter((a) => a instanceof CSSTransition && a.playState === "running") : [];
      if (running.length === 0) {
        requestAnimationFrame(() => requestAnimationFrame(resolve));
        return;
      }
      Promise.allSettled(running.map((a) => a.finished)).then(() => {
        requestAnimationFrame(() => requestAnimationFrame(resolve));
      });
    }), selector);
  await page.locator("#wb-text-style").selectOption("fill");
  await page.locator("#wb-fill-options > summary").click();
  await waitFrames();
  const stickyGenBox = await genBtn.boundingBox();
  const stickyEstopBox = await cardEstop.boundingBox();
  assert.ok(stickyGenBox && stickyGenBox.y + stickyGenBox.height <= 760, `左侧展开拉高后首屏仍须看到生成按钮，实际 bottom=${stickyGenBox && stickyGenBox.y + stickyGenBox.height}`);
  assert.ok(stickyEstopBox && stickyEstopBox.y + stickyEstopBox.height <= 760, `左侧展开拉高后首屏仍须看到卡内急停，实际 bottom=${stickyEstopBox && stickyEstopBox.y + stickyEstopBox.height}`);
  await page.locator("#wb-fill-options > summary").click();
  await page.locator("#wb-text-style").selectOption("outline");

  // 收起左栏两张卡片时，空态预览区自动压缩，且加工监视舱按自身真实内容高度下限撑住，绝不向下溢出遮挡「加工反馈」卡
  await page.locator('[data-wb-card="source"] .ob-card-h button').click();
  await page.locator('[data-wb-card="material"] .ob-card-h button').click();
  await page.waitForFunction(() => {
    const empty = document.querySelector(".chamber-viewport.is-empty")?.getBoundingClientRect();
    return Boolean(empty && empty.height >= 90 && empty.height <= 180);
  }, null, { timeout: 3_000 });
  const compactEmptyBox = await page.locator(".chamber-viewport.is-empty").boundingBox();
  assert.ok(compactEmptyBox && compactEmptyBox.height >= 90 && compactEmptyBox.height <= 180, `左栏收起时空态视口应压缩到紧凑高度，实际=${compactEmptyBox?.height}`);
  const dispatchAfterFold = await page.locator('[data-wb-card="monitor"] .job-dispatch-card').boundingBox();
  const feedbackAfterFold = await page.locator('[data-wb-card="feedback"]').boundingBox();
  assert.ok(
    dispatchAfterFold && feedbackAfterFold && dispatchAfterFold.y + dispatchAfterFold.height <= feedbackAfterFold.y + 2,
    `左栏收起后监视舱内容不得盖住加工反馈卡（dispatchBottom=${dispatchAfterFold && dispatchAfterFold.y + dispatchAfterFold.height}, feedbackTop=${feedbackAfterFold?.y}）`,
  );
  await page.locator('[data-wb-card="material"] .ob-card-h button').click();
  await page.locator('[data-wb-card="source"] .ob-card-h button').click();
  await waitFrames();

  // 第 3 条：生成加工轨迹并展开「两点对位」面板时，暂停操作卡 sticky 叠压，对位控件不被盖住且真实可点
  await page.getByPlaceholder("输入要雕刻的字符...").fill("MOSS");
  await genBtn.click();
  await page.locator("#wb-registration").waitFor({ timeout: 10_000 });
  // FoldHeader 的 autoExpandKey 经 useEffect 更新，WbCard 再经 MutationObserver 同步 data-wb-collapsed
  await page.waitForFunction(
    () => document.querySelector('[data-wb-card="feedback"]')?.getAttribute("data-wb-collapsed") === "false",
    null,
    { timeout: 5_000 },
  ).catch(async () => {
    const actual = await page.locator('[data-wb-card="feedback"]').getAttribute("data-wb-collapsed");
    assert.equal(actual, "false", "生成加工轨迹后加工反馈自动展开");
  });
  await page.locator(".feedback-chip", { hasText: "刻太浅" }).click();
  assert.equal(await page.getByLabel("加工效果反馈").inputValue(), "刻太浅", "点击症状快捷胶囊填入反馈输入框");
  await page.locator("#wb-registration > summary").click();
  // 2026-11-26 合并点动：工作台对位不再自带方向键，引导到「现场移头」面板
  await page.locator("#wb-reg-jog-external").waitFor({ timeout: 5_000 });
  assert.equal(await page.locator("#wb-reg-arm-jog").count(), 0, "工作台只保留一套点动方向键");
  assert.equal(await page.locator("#wb-head-jog").count(), 1, "移头面板在监视舱里");
  const regPreviewBtn = page.locator("#wb-reg-preview");
  await regPreviewBtn.scrollIntoViewIfNeeded();
  const regBtnBox = await regPreviewBtn.boundingBox();
  const dispatchWhenRegOpen = await page.locator('[data-wb-card="monitor"] .job-dispatch-card').boundingBox();
  assert.ok(
    regBtnBox && dispatchWhenRegOpen && regBtnBox.y + regBtnBox.height <= dispatchWhenRegOpen.y,
    `展开两点对位时操作卡不得吸底叠盖对位按钮（regBottom=${regBtnBox && regBtnBox.y + regBtnBox.height}, dispatchTop=${dispatchWhenRegOpen?.y}）`,
  );
  const regHit = await page.evaluate(([x, y]) => Boolean(document.elementFromPoint(x, y)?.closest("#wb-reg-preview")), [
    regBtnBox.x + regBtnBox.width / 2,
    regBtnBox.y + regBtnBox.height / 2,
  ]);
  assert.equal(regHit, true, "展开两点对位后生成对位预览按钮中心点必须命中自身而非被操作卡遮挡");
  await page.locator("#wb-registration > summary").click();
  await page.locator(".ob-main").evaluate((el) => el.scrollTo(0, 0));

  // 2026-11-26 多行文字 + 外框 / 铭牌：回车分行与外框参数随生成请求发出
  await page.locator("#wb-text-content").fill("张三\n2026.11.26");
  assert.match(await page.locator("#wb-text-count").innerText(), /12 \/ 72 字 · 2 \/ 3 行/);
  await page.locator("#wb-text-border").selectOption("rounded");
  await page.locator("#wb-text-board-width").fill("80");
  await page.locator("#wb-text-board-height").fill("40");
  apiCalls.lastTextBody = null;
  await page.locator("#wb-btn-generate").click();
  for (let i = 0; i < 200 && !apiCalls.lastTextBody; i += 1) await page.waitForTimeout(25);
  assert.equal(apiCalls.lastTextBody?.text, "张三\n2026.11.26", "多行文字原样带换行发送");
  assert.deepEqual(apiCalls.lastTextBody?.border, { shape: "rounded", style: "single" });
  assert.equal(apiCalls.lastTextBody?.width_mm, 80);
  assert.equal(apiCalls.lastTextBody?.height_mm, 40);
  await page.locator("#wb-text-border").selectOption("none");

  // 最近任务：展开读取一次，回填文字、刻法与实际参数（不重发旧刀路）
  apiCalls.serveRecent = true;
  await page.locator("#wb-recent-tasks > summary").click();
  await page.locator("#wb-recent-select").waitFor({ timeout: 5_000 });
  await page.locator("#wb-recent-recall").click();
  assert.equal(await page.locator("#wb-text-content").inputValue(), "李四\n2026", "回填历史任务文字");
  assert.equal(await page.locator("#wb-text-style").inputValue(), "hatch", "回填历史刻法");
  apiCalls.serveRecent = false;
  await page.locator("#wb-recent-tasks > summary").click();

  // 1280 宽下对刀起点下拉「木牌中心」不截断
  const originSelect = page.locator("#wb-text-origin");
  assert.equal(await originSelect.locator("option:checked").innerText(), "木牌中心");
  const originTruncated = await originSelect.evaluate((el) => el.scrollWidth > el.clientWidth + 2);
  assert.equal(originTruncated, false, "1280px 下对刀起点下拉不得横向截断文字");

  // 布局锁定开关直接放在顶栏（不再藏进菜单）：默认锁定，解锁后变提示态并给出「还原默认布局」；解锁前后急停不挪位
  assert.equal(await page.locator(".home-page .ob-canvas-tools").count(), 0, "工作台不再占用整行布局工具条");
  assert.equal(await page.locator("#wb-layout-menu-btn, #wb-layout-menu").count(), 0, "原「布局」菜单已移除");
  const layoutLock = page.locator("#wb-layout-lock");
  const layoutReset = page.locator("#wb-layout-reset");
  const assertLockToggleKeepsEstop = async (label, { iconOnly }) => {
    // 统一在页顶量位置，排除前面用例残留的滚动
    const estopAtTop = async () => {
      await page.evaluate(() => {
        window.scrollTo(0, 0);
        document.querySelector(".ob-main").scrollTo(0, 0);
      });
      await waitTransitionsDone("header.ob-top");
      return navEstop.boundingBox();
    };
    assert.equal(await layoutLock.getAttribute("aria-pressed"), "true", `${label}：默认锁定`);
    assert.equal(await layoutLock.getAttribute("aria-label"), "布局已锁定");
    assert.match(await layoutLock.getAttribute("title"), /点击解锁/);
    assert.equal(await layoutLock.locator("span").isVisible(), !iconOnly, `${label}：按钮文字${iconOnly ? "应收成图标" : "应可见"}`);
    await assertEstopHitSelf(`${label} 锁定`);
    const before = await estopAtTop();
    await layoutLock.click();
    assert.equal(await layoutLock.getAttribute("aria-pressed"), "false");
    assert.equal(await layoutLock.getAttribute("aria-label"), "调整布局中 · 完成锁定");
    assert.ok(await layoutReset.isVisible(), `${label}：解锁后显示还原默认布局`);
    await assertEstopHitSelf(`${label} 解锁`);
    const after = await estopAtTop();
    assert.ok(
      Math.abs(before.x - after.x) <= 1 && Math.abs(before.y - after.y) <= 1 && Math.abs(before.width - after.width) <= 1,
      `${label}：解锁前后急停不得挪位或被挤压（${JSON.stringify(before)} → ${JSON.stringify(after)}）`,
    );
    const title = await layoutLock.getAttribute("title");
    await layoutLock.click();
    assert.equal(await layoutReset.count(), 0, `${label}：完成锁定后收起还原默认布局`);
    return title;
  };
  assert.match(await assertLockToggleKeepsEstop("1280×760", { iconOnly: false }), /拖标题移动/);

  // 第 1 条 & 第 10 条：820×1000 精简顶栏与 375×844 切换布局锁定时，#nav-estop 中心点 elementFromPoint 均命中急停本身
  await page.locator("#top-compact-toggle").click();
  await page.waitForFunction(() => {
    const top = document.querySelector("header.ob-top");
    const mon = document.querySelector('[data-wb-card="monitor"] .ob-card-h');
    if (!top || !mon || top.getAttribute("data-compact") !== "true") return false;
    const tb = top.getBoundingClientRect();
    const mb = mon.getBoundingClientRect();
    return tb.width < 420 && mb.y >= tb.y + tb.height - 4;
  }, null, { timeout: 5_000 });
  await waitTransitionsDone("header.ob-top");
  await assertEstopHitSelf("1280×760 精简顶栏");
  const compactTopBox = await page.locator("header.ob-top").boundingBox();
  const monHeadBox = await page.locator('[data-wb-card="monitor"] .ob-card-h').boundingBox();
  assert.ok(monHeadBox && compactTopBox && monHeadBox.y >= compactTopBox.y + compactTopBox.height - 4, "精简顶栏悬浮胶囊不得遮挡监视舱卡片标题栏");

  // 缩窄至 820×1000（保持 compact 状态）：顶栏自动退回常规顶栏，不被侧栏遮挡，#nav-estop 中心点命中自身
  await page.setViewportSize({ width: 820, height: 1000 });
  await page.waitForFunction(() => window.innerWidth === 820, null, { timeout: 5_000 });
  await waitFrames();
  assert.equal(await page.locator("header.ob-top").getAttribute("data-compact"), "true");
  assert.equal(await page.locator("#top-compact-toggle").isVisible(), false, "820px 窄屏隐藏精简顶栏切换按钮");
  await assertEstopHitSelf("820×1000 精简顶栏");
  await assertLockToggleKeepsEstop("820×1000", { iconOnly: true });

  // 缩窄至 375×844：锁定按钮收成图标，提示如实说明单列、不谎称可拖拽，急停始终可点
  await page.setViewportSize({ width: 375, height: 844 });
  await page.waitForFunction(() => window.innerWidth === 375, null, { timeout: 5_000 });
  await waitFrames();
  const narrowTitle = await assertLockToggleKeepsEstop("375×844", { iconOnly: true });
  assert.match(narrowTitle, /单列/, "375px 单列下须如实说明单列状态");
  assert.doesNotMatch(narrowTitle, /拖标题移动/, "375px 单列下不得提示无效拖拽");
  await layoutLock.click();

  // 375×844 单列下拖动卡片头不得产生 transform 空飘
  const linkHeadBox = await page.locator('[data-wb-card="link"]').boundingBox();
  await page.mouse.move(linkHeadBox.x + 40, linkHeadBox.y + 18);
  await page.mouse.down();
  await page.mouse.move(linkHeadBox.x + 40, linkHeadBox.y + 120, { steps: 5 });
  const dragTransform = await page.locator('[data-wb-card="link"]').evaluate((el) => el.style.transform);
  assert.equal(dragTransform, "", "单列模式下拖动卡片头不得空飘");
  await page.mouse.up();
  await layoutLock.click();

  // 恢复 1280×760 常规展开顶栏
  await page.setViewportSize({ width: 1280, height: 760 });
  await page.waitForFunction(() => window.innerWidth === 1280, null, { timeout: 5_000 });
  await waitFrames();
  await page.locator("#top-compact-toggle").click();
  await page.waitForFunction(() => document.querySelector("header.ob-top")?.getAttribute("data-compact") === "false", null, { timeout: 5_000 });
  await waitFrames();

  // ========== 2. 统一连接面板：零自动探测 + 创作画板首屏不挡 Excalidraw 缩放/撤销 + 未配连接引导 ==========
  assert.equal(apiCalls.connectionCheck, 0, "未保存连接目标时进入工作台首屏不得自动发起握手探测");
  apiCalls.discover = 0;

  // 先在尚未配置设备 IP 的状态下切到创作画板，验证第 2 条（不挡画布底部控件）与第 6 条（未配连接提示 + 摘要胶囊）
  await page.getByRole("button", { name: "画板", exact: true }).first().click();
  await page.locator("[data-testid=draw-bottom]").waitFor({ timeout: 20_000 });
  await waitFrames();
  assert.equal(await page.locator("[aria-label=画板工具] button", { hasText: "工作台" }).count(), 0, "画板工具栏去掉与侧栏重复的工作台按钮");

  const stageBox = await page.locator("[data-testid=draw-stage]").boundingBox();
  const dockBarBox = await page.locator("[data-testid=draw-bottom]").boundingBox();
  assert.ok(stageBox && stageBox.height + dockBarBox.height >= 640, `创作画板 1280×760 首屏画布应铺满剩余视口高度，实际 height=${stageBox?.height}`);
  assert.ok(dockBarBox && dockBarBox.y >= 0 && dockBarBox.y + dockBarBox.height <= 760, `创作画板 1280×760 首屏必须看到底栏，实际 bottom=${dockBarBox && dockBarBox.y + dockBarBox.height}`);
  assert.equal(
    await page.evaluate(() => document.scrollingElement.scrollHeight <= document.documentElement.clientHeight),
    true,
    "全屏极简画板不应出现外层页面纵向滚动",
  );
  assert.equal(await page.locator("#draw-keepalive").locator("..").evaluate((el) => getComputedStyle(el).overflowY), "hidden", "画板锁定主区滚动");

  // 验证 Excalidraw 左下全部缩放/撤销/重做按钮及右下帮助钮在 1280×760 首屏均不被 [data-testid=draw-bottom] 遮挡或拦截，且底栏本身无横向裁切
  const dockClipCheck = await page.locator("[data-testid=draw-bottom]").evaluate((el) => ({
    sw: el.scrollWidth,
    cw: el.clientWidth,
  }));
  assert.ok(dockClipCheck.sw <= dockClipCheck.cw + 1, `底栏不得静默横向裁切按钮（scrollWidth=${dockClipCheck.sw} > clientWidth=${dockClipCheck.cw}）`);
  const exFooterBtns = page.locator("#draw-undo, #draw-redo, button[aria-label=缩小]:visible, button[aria-label=放大]:visible, [title=让图案回到画面中间], #draw-more");
  const footerCount = await exFooterBtns.count();
  assert.ok(footerCount >= 6, `应检测到 Excalidraw 左下缩放/撤销与右下帮助按钮，实际 ${footerCount}`);
  for (let i = 0; i < footerCount; i += 1) {
    const zBox = await exFooterBtns.nth(i).boundingBox();
    assert.ok(zBox);
    const overlap = !(
      zBox.x + zBox.width <= dockBarBox.x + 1
      || zBox.x >= dockBarBox.x + dockBarBox.width - 1
      || zBox.y + zBox.height <= dockBarBox.y + 1
      || zBox.y >= dockBarBox.y + dockBarBox.height - 1
    );
    assert.equal(overlap, false, `Excalidraw 底部按钮 #${i} 不得与 [data-testid=draw-bottom] 重叠`);
    const zHit = await exFooterBtns.nth(i).evaluate((button, [x, y]) => {
      const el = document.elementFromPoint(x, y);
      return Boolean(el && !el.closest("[data-testid=draw-bottom]") && button.contains(el));
    }, [zBox.x + zBox.width / 2, zBox.y + zBox.height / 2]);
    assert.equal(zHit, true, `Excalidraw 底部按钮 #${i} 中心点不得被操作条拦截`);
  }

  // 验证 Excalidraw 原生左上 ☰ 菜单已被 MOSS 文件项接管（导入 SVG/DXF、导入/保存场景、导出 PNG、清空画布）
  const exMenuBtn = page.locator("#draw-more").first();
  await exMenuBtn.click();
  for (const menuId of ["#draw-import-svg", "#draw-import-scene", "#draw-save-scene", "#draw-export-png", "#draw-clear-canvas"]) {
    await page.locator(menuId).waitFor({ state: "visible", timeout: 5_000 });
  }
  await page.click("#draw-panel-close");

  // 导入图形 -> 未配连接时自动生成预览：出现尺寸耗时摘要胶囊，且右侧按钮显示「连接雕刻机」可点打开连接面板
  const scenePayload = JSON.stringify({
    type: "excalidraw",
    version: 2,
    elements: [
      {
        id: "dock-rect-1",
        type: "rectangle",
        x: 20,
        y: 20,
        width: 100,
        height: 60,
        angle: 0,
        strokeColor: "#1e1e1e",
        backgroundColor: "#1e1e1e",
        fillStyle: "solid",
        strokeWidth: 2,
        strokeStyle: "solid",
        roughness: 0,
        opacity: 100,
        groupIds: [],
        frameId: null,
        roundness: null,
        seed: 1,
        version: 1,
        versionNonce: 1,
        isDeleted: false,
        boundElements: null,
        updated: 1,
        link: null,
        locked: false,
      },
    ],
    appState: { viewBackgroundColor: "#ffffff" },
  });
  await page.locator("#draw-import-scene-input").setInputFiles({
    name: "dock-test.excalidraw.json",
    mimeType: "application/json",
    buffer: Buffer.from(scenePayload, "utf8"),
  });
  await page.getByText(/已导入场景：dock-test\.excalidraw\.json/).waitFor({ timeout: 10_000 });

  assert.equal(await page.locator('#draw-dock-origin svg.origin-badge[data-origin="center"]').count(), 1, "画板吸底条显示中心起点图示");
  // 实点「更多」「保存场景（含图层）」验证导出确实触发且含画布图形；再验浮动弹层与 Excalidraw 原生右侧搜索栏双向互斥防叠压
  await exMenuBtn.click();
  await page.locator("#draw-save-scene").click();
  await page.getByRole("button", { name: "关闭" }).waitFor({ state: "visible", timeout: 5_000 });
  assert.equal(apiCalls.savedExports.length, 1, "点击主菜单「保存场景」应触发一次导出调用");
  assert.equal(apiCalls.savedExports[0].filename, "excalidraw-laser-lab.excalidraw.json", "导出文件名应为 .excalidraw.json");
  assert.ok(JSON.parse(apiCalls.savedExports[0].text).elements.some((el) => el.id === "dock-rect-1"), "导出的场景 JSON 应包含当前画布图形");
  await page.getByRole("button", { name: "关闭" }).click();
  await page.click("#draw-tab-craft-btn");
  await page.locator("#draw-panel[data-panel=craft]").waitFor();
  await page.click("#draw-panel-close");
  await exMenuBtn.click();
  await page.getByText("搜索文字", { exact: true }).click();
  await page.locator("#draw-panel").waitFor({ state: "detached" });
  await page.locator("[data-testid=draw-stage] .excalidraw .sidebar").waitFor({ state: "visible", timeout: 5_000 });
  await page.click("#draw-dock-material");
  await page.locator("#draw-panel[data-panel=material]").waitFor();
  await page.locator("[data-testid=draw-stage] .excalidraw .sidebar").waitFor({ state: "detached", timeout: 5_000 });
  await page.click("#draw-panel-close");

  // 2026-11-26 导入 SVG：真实画板里清洗、测量后作为带矢量轮廓的图片元素加入场景，生成预览时随 scene_json 发给后端
  await page.locator("#draw-import-svg-input").waitFor({ state: "attached" });
  await page.getByLabel("导入 SVG / DXF 文件").setInputFiles({
    name: "ring.svg",
    mimeType: "image/svg+xml",
    buffer: Buffer.from(
      '<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><script>window.__svgPwned=1</script>' +
        '<path fill-rule="evenodd" d="M0 0H20V20H0Z M6 6H14V14H6Z"/></svg>',
      "utf8",
    ),
  });
  await page.getByText(/已导入 SVG：ring\.svg（原始尺寸 20\.0 × 20\.0 mm/).waitFor({ timeout: 10_000 });
  assert.equal(await page.evaluate(() => window.__svgPwned), undefined, "SVG 里的脚本不执行");
  const beforeDxf = apiCalls.drawPreview;
  // DXF：CAD 零件图（外框 + 圆孔），同一个导入按钮
  await page.getByLabel("导入 SVG / DXF 文件").setInputFiles({
    name: "plate.dxf",
    mimeType: "application/dxf",
    buffer: Buffer.from(
      ["0", "SECTION", "2", "HEADER", "9", "$INSUNITS", "70", "4", "0", "ENDSEC",
        "0", "SECTION", "2", "ENTITIES",
        "0", "LWPOLYLINE", "8", "0", "90", "4", "70", "1", "10", "0", "20", "0", "10", "30", "20", "0", "10", "30", "20", "15", "10", "0", "20", "15",
        "0", "CIRCLE", "8", "0", "10", "15", "20", "7.5", "40", "4",
        "0", "ENDSEC", "0", "EOF"].join("\n"),
      "utf8",
    ),
  });
  await page.getByText(/已导入 DXF：plate\.dxf（原始尺寸 30\.0 × 15\.0 mm/).waitFor({ timeout: 10_000 });

  await page.locator("#draw-dock-send-btn:enabled").waitFor({ timeout: 10_000 });
  assert.equal(apiCalls.drawPreview, beforeDxf + 1, "导入完成后自动解算一次");
  assert.equal(apiCalls.lastDrawPreviewBody.origin, "center");
  assert.equal(apiCalls.lastDrawPreviewBody.draft, true);
  const svgElement = (apiCalls.lastDrawPreviewBody?.scene_json?.elements || []).find((el) => el.type === "image");
  assert.ok(svgElement?.customData?.moss_vector, "导入的 SVG 以带 moss_vector 的图片元素随场景发送");
  assert.equal(svgElement.customData.moss_vector.paths[0].rings.length, 2, "外框与孔两个环");
  assert.deepEqual(svgElement.customData.moss_vector.size, [20, 20]);
  const dxfElement = (apiCalls.lastDrawPreviewBody?.scene_json?.elements || []).find((el) => el.customData?.source_name === "plate.dxf");
  assert.deepEqual(dxfElement?.customData?.moss_vector?.size, [30, 15], "DXF 也以矢量图片元素随场景发送");
  assert.equal(dxfElement.customData.moss_vector.paths[0].rings.length, 2, "外框与圆孔两个环");
  assert.equal(await page.locator("#draw-panel").count(), 0, "自动预览不打断画图");
  await page.click("#draw-dock-preview-summary");
  await page.locator("#draw-panel[data-panel=send]").waitFor();
  assert.equal(await page.locator("#draw-confirm-send-btn").isVisible(), true);
  assert.equal(await page.locator("#draw-dock-send-btn").evaluate((el) => {
    const r = el.getBoundingClientRect();
    return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  }), false, "预览弹层打开时底栏不能穿透点击");
  await page.click("#draw-panel-close");
  assert.match(await page.locator("#draw-size").innerText(), /50 × 35 mm\s*约 12 秒/, "首屏展示预览尺寸和预估耗时");
  assert.match(await page.locator("#draw-dock-send-btn").innerText(), /连接雕刻机/, "未配连接时吸底条发送按钮应明确提示连接雕刻机");
  assert.equal(await page.locator("#draw-dock-send-btn").isDisabled(), false, "未配连接时点击吸底条按钮应可唤起连接弹窗");

  // 点击吸底条「连接雕刻机」直接打开统一连接面板；切换方式与输入 IP 零自动探测；Esc 关闭焦点回到触发按钮
  await page.locator("#draw-dock-send-btn").focus();
  await page.locator("#draw-dock-send-btn").click();
  const connModal = page.locator("#device-connection-modal");
  await connModal.waitFor({ timeout: 5_000 });
  assert.match(await connModal.locator("#conn-channel-serial").innerText(), /优先推荐/, "USB 串口通道卡排第一并标明优先推荐");
  await connModal.locator("#conn-channel-serial").click();
  await connModal.locator("#conn-channel-network").click();
  await connModal.locator("#conn-network-host").fill("192.0.2.88");
  await connModal.locator("#conn-telnet-port").fill("2323");
  await waitFrames();
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(apiCalls.connectionCheck, 0, "打开面板、切换连接方式或填写 IP 不得自动发起连接探测");
  assert.equal(apiCalls.discover, 0, "打开面板或编辑输入不得自动发起局域网扫描");

  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached", timeout: 5_000 });
  assert.equal(await page.evaluate(() => document.activeElement?.id || ""), "draw-dock-send-btn", "按 Escape 关闭连接面板后焦点应回到触发按钮");
  await exMenuBtn.click();
  assert.match(await page.locator("#draw-dock-connection").innerText(), /192\.0\.2\.88:2323/, "画板更多应看到同一份连接设置");
  await page.click("#draw-panel-close");
  assert.match(await page.locator("#draw-dock-send-btn").innerText(), /开始雕刻/, "配好连接后吸底条按钮立即变为确认发送");

  // 点击材料胶囊滑出「刻在什么上」弹层（无外层页面滚动），再收起弹层测确认发送弹窗
  await page.locator("#draw-dock-material").click();
  await page.locator("#draw-panel").waitFor({ state: "visible", timeout: 5_000 });
  assert.equal(await page.locator("#draw-panel").getAttribute("data-panel"), "material", "点击底部材料胶囊应打开刻在什么上弹层");
  assert.equal(await page.evaluate(() => window.scrollY), 0, "全屏画板打开弹层不产生页面滚动");
  assert.equal(await page.locator("#draw-keepalive").locator("..").evaluate((el) => el.scrollTop), 0, "打开画板弹层不滚动主区");
  await page.locator("#draw-panel-close").click();

  await page.locator("#draw-dock-send-btn").click();
  const sendDialog = page.getByRole("dialog", { name: "确认开始雕刻" });
  await sendDialog.waitFor({ timeout: 5_000 });
  assert.equal(await page.locator("body > [data-modal-layer] > #draw-confirm").count(), 1, "画板发送确认框须经 Portal 挂到 body 顶层");
  assert.equal(await sendDialog.locator('#draw-confirm-origin svg.origin-badge[data-origin="center"]').count(), 1, "画板发送确认框显示中心起点图示");
  assert.equal(apiCalls.confirmSend, 0, "点击吸底条确认发送只能弹出确认框，绝不得绕过确认直接发送");
  await page.keyboard.press("Escape");
  await sendDialog.waitFor({ state: "detached", timeout: 5_000 });
  await page.locator("#draw-dock-send-btn").click();
  await sendDialog.waitFor({ timeout: 5_000 });
  // 勾选后离开画板：期间机器可能动过，确认框直接关掉、勾选作废，回来要重新确认
  const movedAck = sendDialog.getByRole("checkbox", { name: /已移动材料或原点/ });
  await movedAck.check();
  for (const path of ["/", "/draw"]) {
    await page.evaluate((to) => {
      history.pushState({}, "", to);
      dispatchEvent(new PopStateEvent("popstate"));
    }, path);
    await page.locator("#draw-keepalive").waitFor({ state: path === "/draw" ? "visible" : "hidden" });
    await sendDialog.waitFor({ state: "detached", timeout: 5_000 });
  }
  await page.locator("#draw-dock-send-btn").click();
  await sendDialog.waitFor({ timeout: 5_000 });
  assert.equal(await movedAck.isChecked(), false, "离开画板后，之前勾的「已移动材料或原点」不能继续有效");
  assert.equal(await page.locator("#send-confirm-submit-btn").isDisabled(), true, "没重新勾选不能发送");
  assert.equal(apiCalls.confirmSend, 0);
  await sendDialog.getByRole("button", { name: "取消" }).click();
  await sendDialog.waitFor({ state: "detached", timeout: 5_000 });

  // 从外页切回雕刻工作台后等待 700ms，验证仍不会偷偷向刚填的 IP 发起自动探测
  await page.locator("nav.ob-nav button", { hasText: "雕刻工作台" }).click();
  await page.waitForTimeout(700);
  assert.equal(apiCalls.connectionCheck, 0, "外页改完连接切回工作台也不得自动发起握手探测");
  assert.match(await page.locator("#wb-link-summary").innerText(), /192\.0\.2\.88:2323/, "工作台紧凑连接摘要应立即同步");
  assert.equal(await page.locator("#wb-quick-connect").isVisible(), true, "工作台通信链路卡在填好地址且未连接时直接提供一键「连接」按钮");

  // 第 7 条：点击「连接设备」成功后，弹窗显示已连接与断开按钮、提示包含“语音和 AI 发送时没指定串口或 IP 就用这个连接”，且日志写入工作台底部终端
  const hwPill = page.locator("#nav-hardware-status");
  await hwPill.focus();
  await hwPill.click();
  await connModal.waitFor({ timeout: 5_000 });
  await connModal.locator("#conn-probe-btn").click();
  await connModal.locator("#conn-probe-status").filter({ hasText: "语音和 AI 发送时没指定串口或 IP 就用这个连接" }).waitFor({ timeout: 5_000 });
  assert.equal(apiCalls.connectionCheck, 1);
  assert.equal(await connModal.locator("#conn-disconnect-btn").isVisible(), true, "连接成功后面板应显示断开连接按钮");
  assert.match(await connModal.locator("#conn-channel-network").innerText(), /已连接/, "当前连上的通道卡显式标记已连接");
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached", timeout: 5_000 });
  assert.equal(await page.evaluate(() => document.activeElement?.id || ""), "nav-hardware-status");
  assert.equal(await page.locator("#wb-quick-disconnect").isVisible(), true, "连接成功后工作台通信链路卡显示快捷「断开」按钮");
  assert.match(await page.locator(".bottom-drawer").innerText(), /语音和 AI 发送时没指定串口或 IP 就用这个连接/, "连接弹窗握手日志须同步写入工作台终端");

  // ========== 4. 材料实验室：不覆盖已存非空串口 + 统一连接摘要弹窗 + 标定向导 6/6 回看收起不封死新材料 ==========
  await page.evaluate(() => {
    localStorage.setItem("laser-forge-conn-mode", "serial");
    localStorage.setItem("laser-forge-serial-port", "/dev/ttyUSB-SAVED-LASER");
    localStorage.setItem("laser-forge-baud", "38400");
    window.dispatchEvent(new Event("storage"));
  });
  await page.locator("nav.ob-nav button", { hasText: "材料实验室" }).click();
  const wizard = page.locator("#lab-wizard");
  await wizard.waitFor({ timeout: 15_000 });

  // 验证进入材料实验室不会把已存串口篡改为系统枚举第 1 项 /dev/cu.Bluetooth-Incoming-Port，且连接条与弹窗显示 38400
  await page.locator("#lab-conn-summary").filter({ hasText: "/dev/ttyUSB-SAVED-LASER · 38400" }).waitFor({ timeout: 5_000 });
  await waitFrames();
  assert.equal(await page.evaluate(() => localStorage.getItem("laser-forge-serial-port")), "/dev/ttyUSB-SAVED-LASER", "进入材料实验室不得篡改已存非空串口");
  assert.match(await page.locator("#lab-max-power-s").innerText(), /对应 S500 \/ 1000/, "实验室功率以百分比显示并标注对应 S 值");
  assert.equal(await page.locator(".lab-test-axes label select").count(), 0, "校准矩阵测试类型与轴参数下拉已改为标签的兄弟节点防截断");
  assert.match(await page.locator("#lab-conn-summary").innerText(), /\/dev\/ttyUSB-SAVED-LASER · 38400/, "材料实验室连接摘要条应准确显示串口与 38400 波特率");
  await page.locator("#lab-open-connection").click();
  await connModal.waitFor({ timeout: 5_000 });
  assert.equal(await connModal.locator("#conn-baudrate").inputValue(), "38400", "统一连接面板须支持并准确选中 38400 波特率");
  await connModal.locator("#conn-refresh-ports").click();
  await connModal.locator("#conn-probe-status").waitFor({ timeout: 5_000 });
  assert.equal(await connModal.locator("#conn-serial-port").inputValue(), "/dev/ttyUSB-SAVED-LASER", "刷新串口列表不得覆盖已存的非空串口号");
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached", timeout: 5_000 });

  // 验证向导无 <summary><button> 违规嵌套，点「稍后」收成单行（带「继续」）并跨刷新保持
  assert.equal(await wizard.locator("summary button").count(), 0, "禁止 <summary> 内部嵌套 <button>");
  assert.equal(await wizard.getAttribute("data-open"), "true", "初始未完成向导默认展开");
  await page.locator("#lab-wizard-defer").click();
  assert.equal(await wizard.getAttribute("data-open"), "false", "点击稍后将向导整体收成一行");
  assert.match(await wizard.locator(".lab-wizard-head").innerText(), /继续/, "收起摘要行应提示继续");

  await page.reload({ waitUntil: "domcontentloaded" });
  await wizard.waitFor({ timeout: 15_000 });
  assert.equal(await wizard.getAttribute("data-open"), "false", "刷新页面后向导仍保持收起状态");

  // 第 9 条：6/6 已完成材料展开回看显示「收起」，点击「收起」不写全局 closed，切换到未标定的新材料「亚克力」仍自动展开
  await page.evaluate(() => {
    localStorage.removeItem("moss_ui_fold_lab-wizard");
    localStorage.setItem(
      "moss.calibrationWizard.v1",
      JSON.stringify({
        machine: {
          scan_offset: { status: "done", at: 1, note: "" },
          time: { status: "done", at: 1, note: "" },
        },
        materials: {
          "椴木|3": {
            interval: { status: "done", at: 1, note: "" },
            matrix: { status: "done", at: 1, note: "" },
            overscan: { status: "done", at: 1, note: "" },
            kerf: { status: "done", at: 1, note: "" },
          },
        },
        open: true,
      }),
    );
  });
  await page.reload({ waitUntil: "domcontentloaded" });
  await wizard.filter({ hasText: "已完成 6 / 6" }).waitFor({ timeout: 15_000 });
  assert.equal(await wizard.getAttribute("data-open"), "false", "6/6 已完成时初始默认收起");
  await page.locator("#lab-wizard-toggle").click();
  assert.equal(await wizard.getAttribute("data-open"), "true", "点击标题可展开回看已完成步骤");
  assert.equal((await page.locator("#lab-wizard-defer").innerText()).trim(), "收起", "6/6 已完成展开时按钮文案应为收起而非稍后");
  await page.locator("#lab-wizard-defer").click();
  assert.equal(await wizard.getAttribute("data-open"), "false");
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_ui_fold_lab-wizard")), null, "6/6 已完成回看后再收起不得写入全局 closed");
  await page.getByRole("cell", { name: /亚克力/ }).click();
  const afterSwitchProgress = await wizard.locator(".lab-wizard-progress").innerText();
  assert.equal(await wizard.getAttribute("data-open"), "true", `切换到未标定的新材料亚克力时向导仍应自动展开（progress=${afterSwitchProgress}）`);

  // ========== 5. 语音中心：官方提示关闭记忆 + 严格模式按钮标黄与二次确认 + 单行顶栏与急停可点 ==========
  await page.locator("nav.ob-nav button", { hasText: "语音中心" }).click();
  await page.locator("#voice-ota-hint").waitFor({ timeout: 15_000 });
  // n247：严格模式只有右侧一个按钮；未开启时按钮自己标黄，不再有整行黄条
  const strictBtn = page.locator("#voice-strict-state");
  const assertStrictOff = async (label) => {
    assert.equal((await strictBtn.innerText()).trim(), "严格模式：未开启", label);
    assert.match(await strictBtn.getAttribute("class"), /ob-pill--warn/, `${label}：未开启时按钮标黄`);
    assert.match(await strictBtn.getAttribute("title"), /AI 可自行确认加工/, `${label}：悬停说明后果`);
    assert.equal(await page.locator("#voice-strict-hint").count(), 0, `${label}：没有整行黄条`);
  };
  await assertStrictOff("官方小智");

  await page.locator("#voice-ota-hint-close").click();
  assert.equal(await page.locator("#voice-ota-hint").count(), 0, "设备连接提示可单独关闭");
  await assertStrictOff("关掉设备提示后");

  // 开启与关闭都要二次确认；取消不改变状态
  await strictBtn.click();
  await page.getByTestId("app-dialog").locator('[data-dialog-action="cancel"]').click();
  await page.getByTestId("app-dialog").waitFor({ state: "detached" });
  await assertStrictOff("取消开启后");
  await strictBtn.click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "开启", exact: true }).click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "确定", exact: true }).click();
  await strictBtn.filter({ hasText: "已开启" }).waitFor({ timeout: 5_000 });
  assert.doesNotMatch(await strictBtn.getAttribute("class"), /ob-pill--warn/, "开启后按钮不再标黄");

  await strictBtn.click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "关闭", exact: true }).click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "确定", exact: true }).click();
  await strictBtn.filter({ hasText: "未开启" }).waitFor({ timeout: 5_000 });
  await assertStrictOff("重新关闭后");
  assert.equal(await page.locator("#voice-ota-hint").count(), 0, "已关闭的官方 OTA 提示仍保持关闭");

  await page.locator("#voice-mode-toggle").click();
  await page.locator("#voice-mode-picker").waitFor();
  // 三档视口下运行方式选项打开时，急停仍在最上层、点得到
  const vpBeforePicker = page.viewportSize();
  for (const size of [{ width: 1280, height: 760 }, { width: 820, height: 1000 }, { width: 375, height: 844 }]) {
    await page.setViewportSize(size);
    await page.waitForFunction(() => {
      const r = document.querySelector("#nav-estop")?.getBoundingClientRect();
      return Boolean(r && r.width > 40 && document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.closest("#nav-estop"));
    }, null, { timeout: 3_000 }).catch(() => {
      throw new Error(`${size.width} 宽：运行方式选项打开时急停被挡住`);
    });
    assert.equal(await page.locator("#voice-mode-picker").count(), 1);
  }
  await page.setViewportSize(vpBeforePicker);
  await page.locator("#voice-mode-builtin").click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "确认切换", exact: true }).click();
  await page.locator("#voice-ota-hint").waitFor({ timeout: 5_000 });
  await assertStrictOff("MOSS 内置服务");
  await page.locator("#voice-builtin-checklist").waitFor({ timeout: 5_000 });
  assert.equal(await page.locator("#voice-moss-twin").getAttribute("data-expanded"), "false", "非对话时语音孪生压成单行状态条");
  await page.locator("#voice-setup-step-models").click();
  assert.equal(await page.locator("#voice-page-tab-models").getAttribute("aria-selected"), "true", "点击清单第 2 步跳转到模型标签");

  // ---------- 5b. 375 宽状态舱仍是真单行：各子项同一水平线，标题省略但能看全文 ----------
  const modelsVp = page.viewportSize();
  for (const width of [375, 600]) {
    await page.setViewportSize({ width, height: 844 });
    await waitFrames();
    const row = await page.locator("#voice-moss-twin-toggle").evaluate((btn) => {
      const shown = [...btn.children].filter((el) => el.getClientRects().length);
      const headline = btn.querySelector("#voice-moss-twin-headline");
      return {
        height: btn.getBoundingClientRect().height,
        centers: shown.map((el) => { const r = el.getBoundingClientRect(); return r.top + r.height / 2; }),
        right: Math.max(...shown.map((el) => el.getBoundingClientRect().right)) - btn.getBoundingClientRect().right,
        headline: { w: headline.clientWidth, h: headline.clientHeight, line: Number.parseFloat(getComputedStyle(headline).fontSize), title: headline.title, text: headline.textContent },
      };
    });
    assert.ok(row.height <= 48, `${width} 宽：状态舱必须是单行高度，实际 ${row.height}`);
    assert.ok(row.centers.length >= 4 && Math.max(...row.centers) - Math.min(...row.centers) <= 2, `${width} 宽：各子项必须同一行（${row.centers}）`);
    assert.ok(row.right <= 0, `${width} 宽：子项不得溢出`);
    assert.ok(row.headline.w >= 60 && row.headline.h < row.headline.line * 2, `${width} 宽：标题单行可见（${JSON.stringify(row.headline)}）`);
    assert.equal(row.headline.title, row.headline.text.trim(), "被省略的标题悬停可看全文");
  }
  await page.setViewportSize(modelsVp);

  // ---------- 5c. 有待确认模型草稿时，Esc 先关打开的菜单，不清草稿 ----------
  const llmCfg = page.locator('#voice-group-builtin-model-llm [data-slot-configurator="voice_llm"]');
  await llmCfg.locator('[data-open-source="ali"]').click();
  await llmCfg.locator('[data-model-id="qwen-plus"] .ai-inline-model-pick').click();
  const llmPending = llmCfg.locator('[data-anchor-state="pending"]');
  await llmPending.waitFor();
  const moreSummary = page.locator("#voice-builtin-more-tests > summary");
  const menus = [
    ["切换运行方式", page.locator("#voice-mode-toggle"), page.locator("#voice-mode-picker")],
    ["更多", moreSummary, page.locator(".voice-mix-more-pop")],
  ];
  for (const [name, trigger, menu] of menus) {
    for (const blurFirst of [false, true]) {
      await trigger.click();
      await menu.waitFor();
      if (blurFirst) await page.evaluate(() => document.activeElement?.blur());
      await page.keyboard.press("Escape");
      await menu.waitFor({ state: "hidden", timeout: 3_000 });
      assert.equal(await llmPending.count(), 1, `${name}：Esc 只关菜单，待确认草稿保留`);
      assert.ok(await trigger.evaluate((el) => document.activeElement === el), `${name}：焦点回到触发按钮`);
    }
  }
  await page.keyboard.press("Escape");
  await llmPending.waitFor({ state: "detached", timeout: 3_000 });

  // ---------- 5d. 两个菜单与各确认框打开时，三档视口下急停都能直接点到并触发，其余控件仍被隔离 ----------
  const dialog = page.getByTestId("app-dialog");
  const hitAt = (selector) => page.evaluate((sel) => {
    const r = document.querySelector("#nav-estop").getBoundingClientRect();
    const other = document.querySelector("#nav-hardware-status").getBoundingClientRect();
    return {
      estop: [[0.5, 0.5], [0.05, 0.5], [0.95, 0.5], [0.5, 0.15], [0.5, 0.85]].every(([fx, fy]) =>
        document.elementFromPoint(r.x + r.width * fx, r.y + r.height * fy)?.closest(sel)),
      center: [r.x + r.width / 2, r.y + r.height / 2],
      moved: sel === "#nav-estop" ? 0 : Math.max(...["x", "y", "width", "height"].map((k) => Math.abs(document.querySelector(sel)?.getBoundingClientRect()[k] - r[k]))),
      otherIsolated: !document.elementFromPoint(other.x + other.width / 2, other.y + other.height / 2)?.closest(".ob-top"),
    };
  }, selector);
  const scenarios = [
    { name: "切换运行方式", trigger: page.locator("#voice-mode-toggle"), menu: page.locator("#voice-mode-picker"), confirm: page.locator("#voice-mode-official"), title: /切换/ },
    { name: "更多 → 换成推荐模型", trigger: moreSummary, menu: page.locator(".voice-mix-more-pop"), confirm: page.locator("#voice-builtin-use-recommended"), title: /换成推荐模型？/ },
    { name: "严格模式", confirm: strictBtn, title: /严格模式/ },
  ];
  mockVoice.writes.length = 0;
  for (const size of [{ width: 1280, height: 760 }, { width: 820, height: 1000 }, { width: 375, height: 844 }]) {
    await page.setViewportSize(size);
    await waitFrames();
    for (const { name, trigger, menu, confirm, title } of scenarios) {
      const label = `${size.width} 宽 ${name}`;
      if (trigger) {
        await trigger.click();
        await menu.waitFor();
        assert.ok((await hitAt("#nav-estop")).estop, `${label}：菜单打开时急停整块可点`);
      }
      await confirm.click();
      await dialog.filter({ hasText: title }).waitFor();
      await waitFrames();
      const hit = await hitAt("#app-dialog-estop");
      assert.ok(hit.estop, `${label}：确认框打开时急停整块可点`);
      assert.ok(hit.moved <= 1, `${label}：急停不挪位（偏差 ${hit.moved}）`);
      assert.ok(hit.otherIsolated, `${label}：顶栏其他控件仍被遮罩隔离`);
      const before = apiCalls.stopTargets;
      await page.mouse.click(...hit.center);
      const result = dialog.filter({ hasText: /急停|停止/ });
      await result.waitFor({ timeout: 5_000 });
      assert.ok(apiCalls.stopTargets > before, `${label}：一次点击就触发急停`);
      assert.doesNotMatch(await result.innerText(), title, `${label}：原确认框已放弃，急停结果直接可见`);
      while (await dialog.count()) await page.keyboard.press("Escape");
      if (trigger && (await menu.isVisible())) await page.keyboard.press("Escape");
    }
  }
  assert.deepEqual(mockVoice.writes, [], "按急停放弃的确认框不得写入任何设置");
  // 打开着对话框改窗口大小，急停跟着顶栏走
  await strictBtn.click();
  await dialog.waitFor();
  await page.setViewportSize({ width: 820, height: 1000 });
  await waitFrames();
  const resized = await hitAt("#app-dialog-estop");
  assert.ok(resized.estop && resized.moved <= 1, `改窗口大小后急停仍在原位可点（偏差 ${resized.moved}）`);
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
  await page.setViewportSize(modelsVp);

  // ========== 6. 第 12 条：恢复启动时的单次静默握手（已有保存目标时启动 600ms 后静默握手一次，切页不重复） ==========
  await page.evaluate(() => {
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "192.0.2.88");
    localStorage.setItem("laser-forge-telnet-port", "2323");
  });
  apiCalls.connectionCheck = 0;
  await page.goto(new URL("index.html", local).href, { waitUntil: "domcontentloaded" });
  await page.locator("#nav-hardware-status").filter({ hasText: "雕刻机 · 已连接" }).waitFor({ timeout: 5_000 });
  assert.equal(apiCalls.connectionCheck, 1, "已有已保存目标时，应用启动 600ms 后自动静默握手且只握手一次");
  await page.getByRole("button", { name: "画板", exact: true }).first().click();
  await page.locator("[data-testid=draw-bottom]").waitFor({ timeout: 10_000 });
  await page.locator("nav.ob-nav button", { hasText: "雕刻工作台" }).click();
  await page.waitForTimeout(750);
  assert.equal(apiCalls.connectionCheck, 1, "从其他页面切回工作台不得重复自动握手");

  // ========== 7. 顶栏最挤的组合：内置语音四胶囊 × 空跑 × 新版本 × 侧栏展开/收起，急停始终钉在首行同一位置且整块可点 ==========
  const measureTopbar = () => page.evaluate(() => {
    window.scrollTo(0, 0);
    document.querySelector(".ob-main").scrollTo(0, 0);
    const rect = (el) => {
      const r = el.getBoundingClientRect();
      return { x: r.x, y: r.y, w: r.width, h: r.height, right: r.right, bottom: r.bottom };
    };
    const header = document.querySelector("header.ob-top");
    const estopEl = document.querySelector("#nav-estop");
    const estop = rect(estopEl);
    const shown = [...header.querySelectorAll("button, .ob-pill, .app-update-banner, .ob-title")].filter((el) => el.offsetParent);
    const boxes = shown.map((el) => ({ name: el.id || el.className, el, ...rect(el) }));
    const top = rect(header);
    return {
      estop,
      header: top,
      titleY: rect(header.querySelector(".ob-title")).y,
      titleBottom: rect(header.querySelector(".ob-title")).bottom,
      estopText: estopEl.scrollWidth <= estopEl.clientWidth + 1 && estopEl.getClientRects().length === 1,
      hits: [[0.5, 0.5], [0.05, 0.5], [0.95, 0.5], [0.5, 0.15], [0.5, 0.85]].every(([fx, fy]) =>
        document.elementFromPoint(estop.x + estop.w * fx, estop.y + estop.h * fy)?.closest("#nav-estop")),
      outside: boxes.filter((b) => b.x < top.x - 1 || b.right > top.right + 1 || b.bottom > top.bottom + 1).map((b) => b.name),
      overEstop: boxes.filter((b) => b.el !== estopEl
        && b.x < estop.right - 1 && b.right > estop.x + 1 && b.y < estop.bottom - 1 && b.bottom > estop.y + 1).map((b) => b.name),
      lockText: Boolean(document.querySelector("#wb-layout-lock > span").offsetParent),
      resetText: Boolean(document.querySelector("#wb-layout-reset > span")?.offsetParent),
      pills: header.querySelectorAll(".ob-top-status-cluster .ob-pill").length,
    };
  });
  const estopHome = {}; // 每种宽度与侧栏状态下急停的位置，与提示组合无关
  for (const [dryRun, update] of [[false, false], [true, false], [false, true], [true, true]]) {
    topbarMock.info = {
      mcp: {},
      voice: { mode: "builtin", device_sessions: 1 },
      laser_dry_run_enabled: dryRun,
      dry_run_max_feed_mm_min: 2000,
      laser_dry_run_effective_max_feed_mm_min: 1000,
      laser_dry_run_remaining_seconds: dryRun ? 3600 : 0,
      auto_check_update: update,
    };
    await page.setViewportSize({ width: 1600, height: 900 });
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.locator("#wb-layout-lock").waitFor();
    await page.locator("#nav-builtin-service-status").waitFor();
    if (dryRun) await page.locator("#nav-dry-run-badge").waitFor();
    if (update) await page.locator("#app-update-banner").waitFor();
    for (const width of [1100, 1200, 1280, 1600, 820, 375]) {
      await page.setViewportSize({ width, height: 900 });
      for (const side of width > 900 ? ["expanded", "collapsed"] : ["top"]) {
        if (side !== "top") {
          const isCollapsed = await page.locator(".ob-side").evaluate((el) => el.classList.contains("is-collapsed"));
          if (isCollapsed !== (side === "collapsed")) await page.locator(".ob-side-toggle").click();
        }
        await waitFrames();
        await waitTransitionsDone(".ob-shell");
        await waitTransitionsDone("header.ob-top");
        const label = `${width}px 侧栏 ${side}${dryRun ? " + 空跑" : ""}${update ? " + 新版本" : ""}`;
        const lockedState = await measureTopbar();
        await layoutLock.click();
        await waitFrames();
        const unlockedState = await measureTopbar();
        await layoutLock.click();
        assert.equal(lockedState.pills, 4, `${label}：雕刻机、内置服务、小智、审批四颗胶囊齐全`);
        const home = (estopHome[`${width}-${side}`] ??= lockedState.estop);
        for (const [state, r] of [["锁定", lockedState], ["解锁", unlockedState]]) {
          assert.ok(r.hits, `${label} ${state}：急停整块必须可点`);
          assert.ok(r.estopText, `${label} ${state}：急停文字不得折行或被裁`);
          assert.ok(r.estop.y < r.titleBottom && r.estop.bottom > r.titleY, `${label} ${state}：急停必须与标题同在首行`);
          for (const key of ["x", "y", "w", "h"]) {
            assert.ok(Math.abs(r.estop[key] - home[key]) <= 1, `${label} ${state}：急停不得挪位（${JSON.stringify(home)} → ${JSON.stringify(r.estop)}）`);
          }
          assert.deepEqual(r.overEstop, [], `${label} ${state}：不得有控件压住急停`);
          assert.deepEqual(r.outside, [], `${label} ${state}：顶栏控件不得溢出`);
          assert.equal(r.lockText, width > 900, `${label} ${state}：常规桌面保留锁按钮文字，窄屏只留图标`);
        }
        assert.ok(Math.abs(lockedState.header.h - unlockedState.header.h) <= 1, `${label}：解锁前后顶栏高度不变（${lockedState.header.h} → ${unlockedState.header.h}）`);
        if (width <= 1280) assert.equal(unlockedState.resetText, false, `${label}：空间紧张时先把还原默认布局收成图标`);
      }
    }

    // 精简顶栏（右上悬浮胶囊）：急停与展开按钮钉在首行最右，提示再多也只在左侧那一段换行
    await page.setViewportSize({ width: 1024, height: 900 });
    await page.locator("#top-compact-toggle").click();
    for (const width of [901, 920, 950, 1024]) {
      await page.setViewportSize({ width, height: 900 });
      for (const side of ["expanded", "collapsed"]) {
        const isCollapsed = await page.locator(".ob-side").evaluate((el) => el.classList.contains("is-collapsed"));
        if (isCollapsed !== (side === "collapsed")) await page.locator(".ob-side-toggle").click();
        await waitFrames();
        await waitTransitionsDone(".ob-shell");
        await waitTransitionsDone("header.ob-top");
        const label = `精简顶栏 ${width}px 侧栏 ${side}${dryRun ? " + 空跑" : ""}${update ? " + 新版本" : ""}`;
        const lockedState = await measureTopbar();
        await layoutLock.click();
        await waitFrames();
        assert.ok(await layoutReset.isVisible(), `${label}：解锁后显示还原默认布局`);
        const unlockedState = await measureTopbar();
        await layoutLock.click();
        assert.equal(lockedState.pills, 4, `${label}：四颗状态胶囊齐全`);
        const home = (estopHome[`compact-${width}`] ??= lockedState.estop);
        for (const [state, r] of [["锁定", lockedState], ["解锁", unlockedState]]) {
          assert.ok(r.hits, `${label} ${state}：急停整块必须可点`);
          assert.ok(r.estopText, `${label} ${state}：急停文字不得折行或被裁`);
          assert.ok(r.estop.y - r.header.y <= 8, `${label} ${state}：急停必须在首行（${r.estop.y} vs ${r.header.y}）`);
          assert.ok(r.header.x >= 0 && r.header.right <= width, `${label} ${state}：顶栏不得超出窗口`);
          for (const key of ["x", "y", "w", "h"]) {
            assert.ok(Math.abs(r.estop[key] - home[key]) <= 1, `${label} ${state}：急停不得挪位（${JSON.stringify(home)} → ${JSON.stringify(r.estop)}）`);
          }
          assert.deepEqual(r.overEstop, [], `${label} ${state}：不得有控件压住急停`);
          assert.deepEqual(r.outside, [], `${label} ${state}：顶栏控件不得溢出`);
        }
        for (const key of ["x", "w", "h"]) {
          assert.ok(Math.abs(lockedState.header[key] - unlockedState.header[key]) <= 1, `${label}：解锁前后顶栏 ${key} 不变（${lockedState.header[key]} → ${unlockedState.header[key]}）`);
        }
      }
    }
    await page.locator("#top-compact-toggle").click();
  }

  assert.deepEqual(errors, [], `页面不应有未捕获脚本错误: ${errors.join("; ")}`);
  console.log("USABILITY_LAYOUT_BROWSER_TEST=PASS");
  await context.close();
} finally {
  await close();
}

// 版本三：创作、连接、画板导入与重复刻、材料和小智设置中的急停。
// 总则 §6 与测试地图 §6.4：不再测试侧栏、卡片锁定、吸附与顶栏小智胶囊。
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
    estops: 0,
    drawPreview: 0,
    lastDrawPreviewBody: null,
    lastTextBody: null,
    serveRecent: false,
    savedExports: [],
  };
  // 第 7 节用：模拟空跑与新版本提示的顶栏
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
    if (target.pathname === "/preview") {
      return route.fulfill({ contentType: "image/svg+xml", body: '<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><path d="M0 0H80V40H0Z"/></svg>' });
    }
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
    if (target.pathname === "/api/safe-action" && route.request().postDataJSON()?.action === "emergency_stop") apiCalls.estops += 1;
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
            web: { image_preview_url: "/preview?path=text.svg", gcode_preview_url: "/preview?path=text.svg" },
            status: "preview_ready",
            artifacts: {
              image_file: "text.svg",
              gcode_file: "text.gcode",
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
                updated_at: Math.floor(Date.now() / 1000),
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

  const nav = (name) => page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name, exact: true }).click();
  const navEstop = page.locator("#nav-estop");
  const hwPill = page.locator("#nav-hardware-status");
  await page.goto(local, { waitUntil: "domcontentloaded" });
  await page.getByTestId("home-make-text").waitFor();
  assert.equal((await hwPill.innerText()).trim(), "未连接雕刻机");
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

  const waitFrames = () =>
    page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));

  await assertEstopHitSelf("1280×760 首屏");
  const make = page.getByTestId("home-make-text");
  assert.ok(await make.evaluate((el) => {
    const r = el.getBoundingClientRect();
    return r.top >= 0 && r.bottom <= innerHeight && el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  }), "首屏写字入口完整可点");
  await make.click();
  const origin = page.getByTestId("make-row-origin");
  assert.match(await origin.innerText(), /正中间|中心/);
  assert.ok(await origin.evaluate((el) => el.scrollWidth <= el.clientWidth + 2), "起点不可截断");
  const input = page.getByTestId("make-text-input");
  await input.fill("字".repeat(60) + "\n第二行");
  await page.getByText(/63 \/ 72 字 · 2 \/ 3 行/).waitFor();
  const borderPreviewReq = page.waitForRequest((req) => {
    if (req.method() !== "POST" || new URL(req.url()).pathname !== "/api/text-task/generate") return false;
    try {
      const body = req.postDataJSON();
      return (
        body?.text === "张三\n2026.11.26"
        && body?.border?.shape === "rounded"
        && body?.border?.style === "single"
        && body?.width_mm === 80
        && body?.height_mm === 40
      );
    } catch {
      return false;
    }
  });
  await input.fill("张三\n2026.11.26");
  await page.getByTestId("make-row-border").click();
  await page.getByRole("option", { name: "圆角矩形" }).click();
  await page.getByLabel("木牌宽").fill("80");
  await page.getByLabel("木牌高").fill("40");
  await page.keyboard.press("Escape");
  await (await borderPreviewReq).response();
  await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
  assert.equal(apiCalls.lastTextBody?.text, "张三\n2026.11.26", "多行文字原样带换行发送");
  assert.deepEqual(apiCalls.lastTextBody?.border, { shape: "rounded", style: "single" });
  assert.equal(apiCalls.lastTextBody?.width_mm, 80);
  assert.equal(apiCalls.lastTextBody?.height_mm, 40);

  // 对位移到「更多设置」里，方向键只在开启点动后显示，记录两点前不可生成对位预览。
  await page.getByTestId("make-row-more").click();
  await page.getByRole("button", { name: /^对准两个标记点/ }).click();
  await page.locator("#wb-registration > summary").click();
  await page.locator("#wb-reg-arm-jog").waitFor();
  assert.equal(await page.getByRole("group", { name: "十字点动方向" }).count(), 0);
  const registration = page.locator("#wb-reg-preview");
  assert.equal(await registration.isDisabled(), true);
  await registration.scrollIntoViewIfNeeded();
  await waitFrames();
  assert.ok(await registration.evaluate((el) => {
    const r = el.getBoundingClientRect();
    return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  }), "对位预览按钮中心不能被底栏或其他面板遮住");

  apiCalls.serveRecent = true;
  await page.reload({ waitUntil: "domcontentloaded" });
  // 快捷反馈现在针对刚完成的作品，随未连接提示折叠在首页。
  await page.getByRole("button", { name: /还有 \d+ 条/ }).click();
  const feedback = page.waitForRequest((r) => r.url().endsWith("/api/feedback") && r.method() === "POST");
  await page.getByRole("button", { name: "太浅了", exact: true }).click();
  assert.deepEqual((await feedback).postDataJSON(), { workflow_id: "wf-recent-1", feedback_text: "刻得太浅了" });
  assert.equal(apiCalls.confirmSend, 0, "提交反馈不得发起雕刻");
  const recentPreviewReq = page.waitForRequest((req) => {
    if (req.method() !== "POST" || new URL(req.url()).pathname !== "/api/text-task/generate") return false;
    try {
      return req.postDataJSON()?.text === "李四\n2026";
    } catch {
      return false;
    }
  });
  await page.locator('[data-work-id="wf-recent-1"]').click();
  assert.equal(await input.inputValue(), "李四\n2026");
  await page.getByTestId("make-sheet").getByText(/当前：排线填充/).waitFor();
  await (await recentPreviewReq).response();
  await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
  assert.equal(apiCalls.confirmSend, 0, "回填历史任务绝不重发");
  apiCalls.serveRecent = false;
  await page.keyboard.press("Escape");
  await page.getByTestId("make-sheet").waitFor({ state: "detached" });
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
  const waitDrawPreviewReq = (predicate) =>
    page.waitForRequest((req) => {
      if (req.method() !== "POST" || new URL(req.url()).pathname !== "/api/draw/preview") return false;
      try {
        return Boolean(predicate(req.postDataJSON()));
      } catch {
        return false;
      }
    });
  const scenePreviewReq = waitDrawPreviewReq((body) =>
    (body?.scene_json?.elements || []).some((el) => el.id === "dock-rect-1"),
  );
  await page.locator("#draw-import-scene-input").setInputFiles({
    name: "dock-test.excalidraw.json",
    mimeType: "application/json",
    buffer: Buffer.from(scenePayload, "utf8"),
  });
  await page.getByText(/已导入场景：dock-test\.excalidraw\.json/).waitFor({ timeout: 10_000 });
  await (await scenePreviewReq).response();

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
  const svgPreviewReq = waitDrawPreviewReq((body) =>
    (body?.scene_json?.elements || []).some((el) => el.type === "image" && el.customData?.moss_vector),
  );
  await page.getByLabel("导入 SVG / DXF 文件").setInputFiles({
    name: "ring.svg",
    mimeType: "image/svg+xml",
    buffer: Buffer.from(
      '<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><script>window.__svgPwned=1</script>' +
        '<path fill-rule="evenodd" d="M0 0H20V20H0Z M6 6H14V14H6Z"/></svg>',
      "utf8",
    ),
  });
  await page.getByText("已导入 ring.svg", { exact: true }).waitFor({ timeout: 10_000 });
  assert.equal(await page.evaluate(() => window.__svgPwned), undefined, "SVG 里的脚本不执行");
  const ignored = page.getByTestId("app-dialog").filter({ hasText: "有内容没导入" });
  await ignored.getByText(/脚本 1 个/).waitFor();
  await ignored.locator('[data-dialog-action="confirm"]').click();
  await (await svgPreviewReq).response();
  await page.locator("#draw-dock-send-btn:enabled").waitFor();
  const beforeDxf = apiCalls.drawPreview;
  // DXF：CAD 零件图（外框 + 圆孔），同一个导入按钮
  const dxfPreviewReq = waitDrawPreviewReq((body) =>
    (body?.scene_json?.elements || []).some((el) => el.customData?.source_name === "plate.dxf"),
  );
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
  await page.getByText("已导入 plate.dxf", { exact: true }).waitFor({ timeout: 10_000 });
  await (await dxfPreviewReq).response();

  await page.locator("#draw-dock-send-btn:enabled").waitFor({ timeout: 10_000 });
  assert.equal(apiCalls.drawPreview, beforeDxf + 1, "导入完成后自动解算一次");
  assert.equal(apiCalls.lastDrawPreviewBody.origin, "center");
  assert.equal(apiCalls.lastDrawPreviewBody.draft, true);
  const svgElement = (apiCalls.lastDrawPreviewBody?.scene_json?.elements || []).find((el) => el.type === "image");
  assert.ok(svgElement?.customData?.moss_vector, "导入的 SVG 以带 moss_vector 的图片元素随场景发送");
  assert.equal(svgElement.customData.moss_vector.paths[0].rings.length, 2, "外框与孔两个环");
  assert.deepEqual(svgElement.customData.moss_vector.size, [20, 20]);
  assert.deepEqual(svgElement.customData.moss_vector.content_mm, [20, 20]);
  const dxfElement = (apiCalls.lastDrawPreviewBody?.scene_json?.elements || []).find((el) => el.customData?.source_name === "plate.dxf");
  // dxfImport 的显示画框两边各留半个线宽，零件尺寸与含描边的画框分别精确核对。
  assert.deepEqual(dxfElement?.customData?.moss_vector?.size, [30.075, 15.075]);
  assert.deepEqual(dxfElement.customData.moss_vector.content_mm, [30, 15], "DXF 也以矢量图片元素随场景发送");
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
  const sendDialog = page.getByRole("dialog", { name: "相同内容再次雕刻？" });
  await sendDialog.waitFor({ timeout: 5_000 });
  assert.equal(await page.locator("body > [data-modal-layer] > #draw-confirm").count(), 1, "画板发送确认框须经 Portal 挂到 body 顶层");
  assert.equal(await sendDialog.locator('#draw-confirm-origin svg.origin-badge[data-origin="center"]').count(), 1, "画板发送确认框显示中心起点图示");
  assert.equal(apiCalls.confirmSend, 0, "点击吸底条确认发送只能弹出确认框，绝不得绕过确认直接发送");
  await page.keyboard.press("Escape");
  await sendDialog.waitFor({ state: "detached", timeout: 5_000 });
  await page.locator("#draw-dock-send-btn").click();
  await sendDialog.waitFor({ timeout: 5_000 });
  // 勾选后离开画板：期间机器可能动过，确认框直接关掉、勾选作废，回来要重新确认
  const movedAck = sendDialog.getByRole("checkbox", { name: /我已经换了料，或挪了位置/ });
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

  await nav("设备");
  await page.getByRole("button", { name: "自动找机器" }).waitFor();
  await page.waitForTimeout(700);
  assert.equal(apiCalls.connectionCheck, 0, "切页不自动探测");
  await hwPill.focus();
  await hwPill.click();
  await connModal.waitFor();
  assert.equal(await page.locator("#conn-network-host").inputValue(), "192.0.2.88");
  assert.equal(await page.locator("#conn-telnet-port").inputValue(), "2323");
  await connModal.locator("#conn-probe-btn").click();
  await connModal.locator("#conn-probe-status").filter({ hasText: "语音和 AI 发送时没指定串口或 IP 就用这个连接" }).waitFor({ timeout: 5_000 });
  assert.equal(apiCalls.connectionCheck, 1);
  assert.equal(await connModal.locator("#conn-disconnect-btn").isVisible(), true, "连接成功后面板应显示断开连接按钮");
  assert.match(await connModal.locator("#conn-channel-network").innerText(), /已连接/, "当前连上的通道卡显式标记已连接");
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached", timeout: 5_000 });
  assert.equal(await page.evaluate(() => document.activeElement?.id || ""), "nav-hardware-status");

  await hwPill.filter({ hasText: "雕刻机已连接" }).waitFor();
  await page.getByRole("button", { name: "断开", exact: true }).click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "断开", exact: true }).click();
  await hwPill.filter({ hasText: "未连接雕刻机" }).waitFor();
  assert.equal(apiCalls.connectionDisconnect, 1);
  // 终端随「雕刻机」进入设备子页，先前在连接面板发生的握手也要能回看。
  await page.getByTestId("device-entry-laser").click();
  await page.getByRole("button", { name: /发送记录和 G 码/ }).click();
  assert.equal(await page.getByRole("radio", { name: "终端" }).getAttribute("aria-checked"), "true");
  await page.locator("#consoleFeed").filter({ hasText: "语音和 AI 发送时没指定串口或 IP 就用这个连接" }).waitFor({ timeout: 5000 });
  await page.keyboard.press("Escape");
  await page.locator("#consoleFeed").waitFor({ state: "detached" });
  await page.evaluate(() => {
    localStorage.setItem("laser-forge-conn-mode", "serial");
    localStorage.setItem("laser-forge-serial-port", "/dev/ttyUSB-SAVED-LASER");
    localStorage.setItem("laser-forge-baud", "38400");
    window.dispatchEvent(new Event("storage"));
  });

  await nav("材料");
  await page.getByTestId("materials-page").waitFor();
  await waitFrames();
  assert.equal(await page.evaluate(() => localStorage.getItem("laser-forge-serial-port")), "/dev/ttyUSB-SAVED-LASER", "进入材料实验室不得篡改已存非空串口");
  await hwPill.click();
  assert.equal(await connModal.locator("#conn-baudrate").inputValue(), "38400", "统一连接面板须支持并准确选中 38400 波特率");
  await connModal.locator("#conn-refresh-ports").click();
  await connModal.locator("#conn-probe-status").waitFor({ timeout: 5_000 });
  assert.equal(await connModal.locator("#conn-serial-port").inputValue(), "/dev/ttyUSB-SAVED-LASER", "刷新串口列表不得覆盖已存的非空串口号");
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached", timeout: 5_000 });

  // 严格模式的警告常驻在工具页，选择运行方式已拆成独立页面。
  const voice = async (section) => {
    await nav("设备");
    await page.getByTestId("device-entry-voice").click();
    await page.locator("#voice-mode-card").waitFor();
    if (section === "strict") {
      await page.getByRole("button", { name: /^刻东西、查材料、看图/ }).click();
      await page.locator("#voice-strict-state").waitFor();
    }
    if (section === "mode") await page.locator("#voice-mode-toggle").click();
    if (section === "model") await page.getByRole("button", { name: /^用什么模型/ }).click();
  };
  await voice();
  await page.locator("#voice-ota-hint-close").click();
  await voice("strict");
  const strictBtn = page.locator("#voice-strict-state");
  const assertStrictOff = async (label) => {
    await page.getByText(/运动和出光可能无需桌面批准/).waitFor();
    assert.equal(await strictBtn.getAttribute("aria-checked"), "false", label);
  };
  await assertStrictOff("官方小智");
  // 开启与关闭都要二次确认；取消不改变状态
  await strictBtn.click();
  await page.getByTestId("app-dialog").locator('[data-dialog-action="cancel"]').click();
  await page.getByTestId("app-dialog").waitFor({ state: "detached" });
  await assertStrictOff("取消开启后");
  await strictBtn.click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "开启", exact: true }).click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "确定", exact: true }).click();

  await page.getByText(/每次在电脑上批准/).waitFor();
  assert.equal(await strictBtn.getAttribute("aria-checked"), "true");

  await strictBtn.click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "关闭", exact: true }).click();

  await page.getByTestId("app-dialog").getByRole("button", { name: "确定", exact: true }).click();
  await assertStrictOff("重新关闭后");
  await voice();
  assert.equal(await page.locator("#voice-ota-hint").count(), 0, "已关闭的官方 OTA 提示仍保持关闭");
  await page.locator("#voice-mode-toggle").click();
  await page.locator("#voice-mode-builtin").click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "确认切换", exact: true }).click();
  await page.getByTestId("app-dialog").waitFor({ state: "detached" });
  await voice("strict");
  await assertStrictOff("MOSS 内置服务");
  await voice();
  const modelsVp = page.viewportSize();
  for (const width of [375, 600]) {
    await page.setViewportSize({ width, height: 844 });
    await waitFrames();
    assert.ok(await page.locator("#voice-live-summary").evaluate((el) => el.scrollWidth <= el.clientWidth));
    await assertEstopHitSelf("语音状态 " + width);
  }
  await page.setViewportSize(modelsVp);
  await page.locator("#voice-topbar-todo").click();
  await page.locator("#voice-builtin-checklist").waitFor();
  await page.locator("#voice-ota-hint").waitFor();
  await page.locator("#voice-setup-step-models").click();
  await page.locator('[data-voice-page="model"]').waitFor();
  // ---------- 5c. 有待确认模型草稿时，Esc 先关打开的菜单，不清草稿 ----------
  const llmHeader = page.locator("#voice-group-builtin-model-llm > [data-voice-group-header]");
  if (await llmHeader.getAttribute("aria-expanded") !== "true") await llmHeader.click();
  const llmCfg = page.locator('#voice-group-builtin-model-llm [data-slot-configurator="voice_llm"]');
  await llmCfg.locator('[data-open-source="ali"]').click();
  await llmCfg.locator('[data-model-id="qwen-plus"] [data-model-pick]').click();
  const llmPending = llmCfg.locator('[data-anchor-state="pending"]');
  await llmPending.waitFor();
  const moreSummary = page.locator("#voice-builtin-more-tests > summary");
  const menus = [
    ["更多", moreSummary, page.locator(".m-vm-more-pop")],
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
  const hitAt = () => page.evaluate(() => {
    const r = document.querySelector("#nav-estop").getBoundingClientRect();
    const other = document.querySelector("#nav-hardware-status").getBoundingClientRect();
    const visibleStops = [...document.querySelectorAll("#nav-estop, #app-dialog-estop")].filter((el) => {
      const box = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
    });
    const stop = visibleStops[0];
    const actual = stop?.getBoundingClientRect();
    return {
      estop: visibleStops.length === 1 && !stop.disabled && stop.hasAttribute("data-estop") && [[0.5, 0.5], [0.05, 0.5], [0.95, 0.5], [0.5, 0.15], [0.5, 0.85]].every(([fx, fy]) =>
        stop.contains(document.elementFromPoint(r.x + r.width * fx, r.y + r.height * fy))),
      center: [r.x + r.width / 2, r.y + r.height / 2],
      moved: Math.max(...["x", "y", "width", "height"].map((k) => Math.abs(actual?.[k] - r[k]))),
      otherIsolated: !document.elementFromPoint(other.x + other.width / 2, other.y + other.height / 2)?.closest("header[data-estop-anchor]"),
    };
  });

  const scenarios = [
    { name: "切换运行方式", section: "mode", trigger: page.locator("#voice-mode-official"), menu: page.locator('[data-voice-page="mode/off"]'), confirm: page.locator("#voice-settings-save-official"), title: /切换/ },
    { name: "更多 → 换成推荐模型", section: "model", trigger: moreSummary, menu: page.locator("#voice-builtin-use-recommended"), confirm: page.locator("#voice-builtin-use-recommended"), title: /换成推荐模型？/ },
    { name: "严格模式", section: "strict", confirm: strictBtn, title: /严格模式/ },
  ];
  mockVoice.writes.length = 0;
  for (const size of [{ width: 1280, height: 760 }, { width: 820, height: 1000 }, { width: 375, height: 844 }]) {
    await page.setViewportSize(size);
    await waitFrames();
    for (const { name, section, trigger, menu, confirm, title } of scenarios) {
      await voice(section);
      const label = `${size.width} 宽 ${name}`;
      if (trigger) {
        await trigger.click();
        await menu.waitFor();
        assert.ok((await hitAt()).estop, `${label}：菜单打开时急停整块可点`);
      }
      await confirm.click();
      await dialog.filter({ hasText: title }).waitFor();
      await waitFrames();
      const hit = await hitAt();
      assert.ok(hit.estop, `${label}：确认框打开时急停整块可点`);
      assert.ok(hit.moved <= 1, `${label}：急停不挪位（偏差 ${hit.moved}）`);
      assert.ok(hit.otherIsolated, `${label}：顶栏其他控件仍被遮罩隔离`);
      const before = apiCalls.estops;
      await page.mouse.click(...hit.center);
      const result = dialog.filter({ hasText: /急停|停止/ });
      await result.waitFor({ timeout: 5_000 });
      assert.equal(apiCalls.estops, before + 1, `${label}：点一次只发一次急停`);
      assert.doesNotMatch(await result.innerText(), title, `${label}：原确认框已放弃，急停结果直接可见`);
      while (await dialog.count()) await page.keyboard.press("Escape");

    }
  }
  assert.deepEqual(mockVoice.writes, [], "按急停放弃的确认框不得写入任何设置");
  // 打开着对话框改窗口大小，急停跟着顶栏走
  await strictBtn.click();
  await dialog.waitFor();
  await page.setViewportSize({ width: 820, height: 1000 });
  await waitFrames();
  const resized = await hitAt();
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
  await page.locator("#nav-hardware-status").filter({ hasText: "雕刻机已连接" }).waitFor({ timeout: 5_000 });
  assert.equal(apiCalls.connectionCheck, 1, "已有已保存目标时，应用启动 600ms 后自动静默握手且只握手一次");
  await page.getByRole("button", { name: "画板", exact: true }).first().click();
  await page.locator("[data-testid=draw-bottom]").waitFor({ timeout: 10_000 });
  await nav("首页");
  await page.waitForTimeout(750);
  assert.equal(apiCalls.connectionCheck, 1, "从其他页面切回工作台不得重复自动握手");

  const positions = new Map();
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

    await navEstop.waitFor();
    if (dryRun) await page.locator("#nav-dry-run-badge").waitFor();
    if (update) await page.locator('[aria-label="有可用更新"]').waitFor();
    for (const width of [1100, 1200, 1280, 1600, 820, 375]) {
      await page.setViewportSize({ width, height: 900 });
      await waitFrames();
      assert.ok((await hitAt()).estop, width + "px 急停整块可点");
      const box = await navEstop.boundingBox();
      assert.ok(box.x >= 0 && box.x + box.width <= width && box.y >= 0 && box.y < 60);
      assert.ok(await navEstop.evaluate((el) => el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight));
      if (!positions.has(width)) positions.set(width, box);
      assert.deepEqual(box, positions.get(width), "空跑或更新提示不能挤动急停");
    }
  }
  assert.deepEqual(errors, [], `页面不应有未捕获脚本错误: ${errors.join("; ")}`);
  console.log("USABILITY_LAYOUT_BROWSER_TEST=PASS");
  await context.close();
} finally {
  await close();
}

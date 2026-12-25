// 新版创作弹层（MakeSheet）浏览器行为测试：
// 覆盖：写字到确认框、照片默认正中间+过扫描滑行提示到确认框、打开文件按 X0 Y0 且无范围不画红十字
// 与 .svg/.dxf 本地清洗零上传、改字时按钮禁用、旧响应晚到不覆盖、重复刻强制勾选、
// 正在刻 A 时准备 B 不丢 A 跟踪且 B 禁发、结果未知时可收起弹层且急停仍停到原机器、
// 打开时焦点在面板本身（无蓝色焦点圈）且 Tab 后进入内部控件、手机端布局与逐层 Esc；
// 设置 MOSS_MAKE_SHOT_DIR 时同步输出对照截图。
// Run: node tests/make-sheet.browser.mjs  (from frontend/)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { openTestEnv, registerFixtureMount } from "./_harness.mjs";

const ANDROID_UA =
  "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

const shotDir = process.env.MOSS_MAKE_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

const TEXT_SVG = (text, opts = {}) => {
  const safe = String(text || "MOSS").replace(/[<>&"]/g, "");
  const isFill = opts.fill === "fill" || opts.fill === "hatch";
  const attrs = isFill ? 'fill="#2c1608" stroke="none"' : 'fill="none" stroke="#2c1608" stroke-width="1.25" stroke-linejoin="round"';
  const border = opts.border
    ? '<rect x="-46" y="-15" width="92" height="30" rx="4" fill="none" stroke="#2c1608" stroke-width="0.9"/>'
    : "";
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-48 -17 96 34" width="600" height="212"><rect x="-48" y="-17" width="96" height="34" fill="#ffffff"/>${border}<text x="0" y="1" text-anchor="middle" dominant-baseline="central" font-size="26" font-weight="600" letter-spacing="0.06em" font-family="-apple-system,PingFang SC,sans-serif" ${attrs}>${safe}</text></svg>`;
};

const PHOTO_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 180" width="600" height="450"><rect width="240" height="180" fill="#ffffff"/><rect x="3" y="3" width="234" height="174" rx="4" fill="none" stroke="#2c1608" stroke-width="1" opacity="0.35"/><path d="M12 132 L64 62 L96 98 L138 38 L184 96 L206 72 L228 132 Z" fill="#2c1608" opacity="0.88"/><path d="M138 38 L152 68 L136 60 L122 72 Z" fill="#ffffff" opacity="0.72"/><path d="M16 144 Q72 136 120 144 T224 142" fill="none" stroke="#6c4221" stroke-width="2.2" opacity="0.6"/></svg>`;

const GCODE_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-55 -35 110 70" width="600" height="380"><rect x="-55" y="-35" width="110" height="70" fill="#ffffff"/><polygon points="0,-24 21,-12 21,12 0,24 -21,12 -21,-12" fill="none" stroke="#2c1608" stroke-width="1.4"/><circle cx="0" cy="0" r="6" fill="none" stroke="#2c1608" stroke-width="1.1"/></svg>`;

const SIMPLE_DXF = [
  "0", "SECTION", "2", "HEADER", "9", "$INSUNITS", "70", "4", "0", "ENDSEC",
  "0", "SECTION", "2", "ENTITIES",
  "0", "LINE", "10", "0", "20", "0", "11", "40", "21", "0",
  "0", "LINE", "10", "40", "20", "0", "11", "40", "21", "20",
  "0", "LINE", "10", "40", "20", "20", "11", "0", "21", "20",
  "0", "LINE", "10", "0", "20", "20", "11", "0", "21", "0",
  "0", "ENDSEC", "0", "EOF",
].join("\n");

const SIMPLE_SVG = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 20" width="40mm" height="20mm"><rect x="2" y="2" width="36" height="16" fill="none" stroke="#000"/></svg>';

/** 挂载使用统一 `useEngraveSession` 的外壳测试容器。 */
async function mountMakeShell(env, {
  theme = "light",
  phone = false,
  viewport = phone ? { width: 390, height: 844 } : { width: 1440, height: 900 },
  initialTool = "text",
  initialOpen = true,
  connected = true,
  preloadPhoto = false,
  preloadGcode = false,
  debounceMs = 120,
  routeHandler = null,
} = {}) {
  const context = await env.newContext({
    viewport,
    locale: "zh-CN",
    colorScheme: theme,
    reducedMotion: "reduce",
    ...(phone ? { userAgent: ANDROID_UA, isMobile: true, hasTouch: true } : {}),
  });

  const st = {
    connected,
    posts: [],
    uploads: [],
    estops: [],
    errors: [],
    seq: 0,
    svgs: new Map(),
    previewDelayMs: 10,
    previewFail: false,
    fixedSha: "",
    sendStatusCode: 200,
    pollJobStatus: "sending",
  };

  const page = await context.newPage();
  page.setDefaultTimeout(12_000);
  page.on("pageerror", (e) => {
    st.errors.push(e.message);
    console.error("[make-sheet pageerror]", e.message);
  });

  await registerFixtureMount(
    page,
    async ({ React, createRoot, rootEl }, cfg) => {
      await import("/src/ui/index.css");
      const { useEffect, useMemo, useState } = React;
      const { installPhoneLayout } = await import("/src/phoneLayout.js");
      const { applyTheme } = await import("/src/ui/theme.js");
      const { EstopButton, Button } = await import("/src/ui/index.js");
      const { AppDialogHost } = await import("/src/components/AppDialog.jsx");
      const { DialogEstop } = await import("/src/components/DialogEstop.jsx");
      const { announceEstopPressed, beginEstopRun, requestEmergencyStop } = await import("/src/estopBus.js");
      const { useInFlightEstop } = await import("/src/app/inFlightTargets.js");
      const { useEngraveSession } = await import("/src/engrave/index.js");
      const { MakeSheet } = await import("/src/features/make/MakeSheet.jsx");

      installPhoneLayout();
      applyTheme(cfg.theme);
      window.__MAKE_NAV__ = [];

      function ShellHost() {
        const [open, setOpen] = useState(cfg.initialOpen);
        const [tool, setTool] = useState(cfg.initialTool);
        const [isConn, setIsConn] = useState(cfg.connected);

        const connectionForm = useMemo(
          () => ({
            connection_mode: "network",
            port: "",
            baudrate: "115200",
            network_host: "192.0.2.10",
            network_telnet_port: "23",
          }),
          [],
        );
        const connectionStatus = useMemo(
          () =>
            isConn
              ? { connected: true, isFluidnc: true, targetKey: "network:192.0.2.10:23", summary: "FluidNC" }
              : { connected: false, isFluidnc: false, targetKey: "", summary: "未连接" },
          [isConn],
        );

        const engrave = useEngraveSession({
          connectionForm,
          connectionStatus,
          networkHost: "192.0.2.10",
          initialTool: cfg.initialTool === "file" ? "gcode" : cfg.initialTool,
          autoPreviewEnabled: open,
          debounceMs: cfg.debounceMs,
          persist: false,
          defaultImageOrigin: "center",
          explicitImageOrigin: true,
          confirmStyle: "sheet",
          onSendAccepted: () => {
            setOpen(false);
          },
        });

        useEffect(() => {
          if (cfg.preloadPhoto) {
            engrave.draft.setUploadedImagePath("uploads/snow.jpg");
            engrave.draft.setUploadedImageName("雪山.jpg");
            engrave.draft.setImageWidthMm("60");
          }
          if (cfg.preloadGcode) {
            engrave.draft.setUploadedGcodePath("uploads/gear.gcode");
            engrave.draft.setUploadedGcodeName("gear.gcode");
          }
          // eslint-disable-next-line react-hooks/exhaustive-deps
        }, []);

        useInFlightEstop({ connectionStatusRef: engrave.connectionStatusRef });

        useEffect(() => {
          window.__MAKE_CTRL__ = {
            openTool: (t) => {
              setTool(t);
              setOpen(true);
            },
            close: () => setOpen(false),
            setConnected: (v) => setIsConn(Boolean(v)),
            setLastSentSha: (s) => engrave.send.setLastSentSha256(s),
            cancelActiveJob: () => engrave.send.cancelJob(),
            getActiveWorkflowId: () => engrave.send.activeWorkflowId,
          };
        }, [engrave.send]);

        const triggerEstop = () => {
          announceEstopPressed();
          beginEstopRun();
          requestEmergencyStop();
        };

        return React.createElement(
          "div",
          { className: "m-ui", style: { minHeight: "100dvh", background: "var(--m-bg)", color: "var(--m-ink)" } },
          React.createElement(
            "header",
            {
              className: "m-top",
              "data-estop-anchor": "true",
              style: {
                position: "sticky",
                top: 0,
                zIndex: 10,
                height: "var(--m-h-top)",
                padding: "0 20px",
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                background: "var(--m-top)",
                borderBottom: "1px solid var(--m-line)",
              },
            },
            React.createElement("b", null, "MOSS"),
            React.createElement(
              "div",
              { style: { display: "flex", gap: "10px", alignItems: "center" } },
              React.createElement(
                Button,
                { size: "sm", variant: "sec", "data-testid": "reopen-make", onClick: () => setOpen(true) },
                "打开创作",
              ),
              React.createElement(EstopButton, { id: "nav-estop", onClick: triggerEstop }),
            ),
          ),
          React.createElement(MakeSheet, {
            open,
            tool,
            engrave,
            onClose: () => setOpen(false),
            connectionStatus,
            onNavigate: (p) => window.__MAKE_NAV__.push(p),
            onOpenTwin: () => {},
          }),
          React.createElement(AppDialogHost),
          React.createElement(DialogEstop),
        );
      }

      createRoot(rootEl).render(React.createElement(ShellHost));
    },
    { theme, initialTool, initialOpen, connected, preloadPhoto, preloadGcode, debounceMs },
  );

  await context.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const p = url.pathname;
    if (url.origin === env.base && !/^\/(api|v1|preview)(\/|$|\?)/.test(p)) return route.continue();
    if (url.protocol === "data:" || url.protocol === "blob:") return route.continue();
    if (url.origin !== env.base && url.origin !== "http://127.0.0.1:9666") return route.abort("blockedbyclient");

    const corsHeaders = {
      "access-control-allow-origin": "*",
      "access-control-allow-headers": "*",
      "access-control-allow-methods": "*",
    };
    if (req.method() === "OPTIONS") return route.fulfill({ status: 204, headers: corsHeaders });

    let body = {};
    try {
      body = JSON.parse(req.postData() || "{}");
    } catch {}
    if (req.method() !== "GET") {
      st.posts.push({ path: p, body });
      if (p.startsWith("/api/upload")) st.uploads.push({ path: p, headers: req.headers() });
    }

    const json = (result, status = 200, extra = {}) =>
      route.fulfill({
        status,
        headers: corsHeaders,
        contentType: "application/json",
        body: JSON.stringify({ success: status < 400, result, ...extra }),
      });

    if (routeHandler) {
      const handled = await routeHandler({ path: p, body, url, route, st, json });
      if (handled) return;
    }

    if (p === "/api/ui/material-options") {
      return json({
        power_scale: 1000,
        materials: [
          { name: "椴木", thicknesses: [3, 5], surface: false },
          { name: "胡桃木", thicknesses: [3, 5], surface: false },
          { name: "皮革", thicknesses: [1.5], surface: false },
          { name: "亚克力", thicknesses: [3], surface: false },
          { name: "阳极氧化铝", thicknesses: [], surface: true },
        ],
      });
    }
    if (p === "/api/ui/material-recommendation") {
      const mat = url.searchParams.get("material") || "椴木";
      const map = {
        椴木: { p: 420, f: 1800, src: { kind: "machine", machine_name: "FluidNC 雕刻机" } },
        胡桃木: { p: 520, f: 1500, src: { kind: "library" } },
        皮革: { p: 350, f: 2000, src: { kind: "library" } },
        亚克力: { p: 600, f: 1200, src: { kind: "library" } },
        阳极氧化铝: { p: 800, f: 900, src: { kind: "library" } },
      };
      const hit = map[mat] || map["椴木"];
      return json({ laser_max_power: hit.p, feed_rate: hit.f, passes: 1, pixel_size_mm: 0.1, param_source: hit.src });
    }
    if (p === "/api/ui/runtime-config") return json({ connection: { network: { default_host: "192.0.2.10" } } });
    if (p === "/api/system/info") return json({ version: "0.6.0", can_edit_operator_settings: true, laser_engrave_route: "vector", laser_text_origin: "center", laser_framing_shape: "box" });
    if (p === "/api/machines") return json({ machines: [{ machine_id: "m1", display_name: "FluidNC", target: "192.0.2.10:23" }] });
    if (p === "/api/text-origin") return json({ origin: body.origin || "center" });
    if (p === "/api/engrave-route") return json({ route: body.route || "vector" });
    if (p === "/api/upload/raw" || p === "/api/upload") {
      const name = decodeURIComponent(req.headers()["x-upload-filename"] || body.filename || "uploaded.bin");
      return json({ file_path: `uploads/${name}`, preview_url: "" });
    }
    if (p === "/api/text-task/generate" || (p === "/api/workflow" && body.action === "preview")) {
      if (st.previewDelayMs > 0) await new Promise((r) => setTimeout(r, st.previewDelayMs));
      if (st.previewFail) return json("字体太大，放不进木牌范围，请减小字高后重试", 400);
      const isImage = body.source_type === "image";
      const isGcode = body.source_type === "gcode";
      if (isGcode && body.origin === "center") {
        return json("上传的 G-code 刀路起点由文件本身决定，不支持改为中心起刻", 400);
      }
      st.seq += 1;
      const wfId = `wf-${st.seq}`;
      const imgFile = `${wfId}.svg`;
      st.svgs.set(
        imgFile,
        isGcode ? GCODE_SVG : isImage ? PHOTO_SVG : TEXT_SVG(body.text || "MOSS", { fill: body.text_fill, border: Boolean(body.border) }),
      );
      const sha = st.fixedSha || `${st.seq}`.padStart(64, "a");
      const textLen = Array.from(String(body.text || "MOSS")).length;
      const w = isImage ? Number(body.width_mm) || 60 : isGcode ? 54 : Math.max(24, textLen * 9);
      const h = isImage ? Math.round(w * 0.75) : isGcode ? 36 : 12;
      const isOutlineImg = isImage && body.engraving_mode === "outline";
      const overscanMm = isImage && !isOutlineImg ? 2.5 : 0;
      const origin = isGcode
        ? null
        : isImage
          ? body.origin === "center"
            ? "center"
            : "lower_left"
          : body.origin === "lower_left"
            ? "lower_left"
            : "center";
      return json({
        workflow_id: wfId,
        status: "preview_ready",
        draft: Boolean(body.draft),
        source_type: isGcode ? "gcode" : isImage ? "image" : "text",
        input: body,
        confirmation_snapshot: { gcode_sha256: sha, material: body.material || "椴木", thickness_mm: Number(body.thickness_mm) || 3 },
        artifacts: {
          gcode_file: `${wfId}.gcode`,
          gcode_sha256: sha,
          gcode_lines: 180,
          image_file: imgFile,
          material: body.material || "椴木",
          thickness_mm: Number(body.thickness_mm) || 3,
          width_mm: w,
          height_mm: h,
          ...(isImage ? { engraving_mode: isOutlineImg ? "outline" : "raster" } : {}),
          ...(isImage && !isOutlineImg ? { scan_options: { overscan_mm: overscanMm, overscan_auto: true, bidirectional: true } } : {}),
          ...(origin ? { origin, origin_note: origin === "center" ? "开刻前把激光头移到木牌中心" : "开刻前把激光头移到左下角" } : {}),
          frame_mm: isGcode
            ? null
            : origin === "center"
              ? { min_x: -w / 2, max_x: w / 2, min_y: -h / 2, max_y: h / 2 }
              : { min_x: 0, max_x: w + 2 * overscanMm, min_y: 0, max_y: h },
          ...(isGcode
            ? {}
            : {
                actual_params: {
                  laser_max_power: body.manual_params?.power_percent ? body.manual_params.power_percent * 10 : 420,
                  power_scale: 1000,
                  feed_rate: body.manual_params?.feed_rate || 1800,
                  passes: body.manual_params?.passes || 1,
                },
                param_source: body.manual_params ? null : { kind: "machine", machine_name: "FluidNC 雕刻机" },
              }),
          time_estimate: { estimated_seconds: isImage ? 1511 : 164, estimated_minutes: isImage ? 25.2 : 2.7 },
        },
      });
    }
    if (p === "/api/workflow" && body.action === "confirm_send") {
      if (st.sendStatusCode === 0) {
        return route.abort("failed");
      }
      return json({
        workflow_id: body.workflow_id,
        status: "sending",
        send_result: { success: true, running: true, target: "192.0.2.10:23", lines_sent: 10, total_lines: 180, phase: "streaming" },
      });
    }
    if (p === "/api/workflow" && body.action === "status") {
      const done = st.pollJobStatus === "completed";
      return json({
        workflow_id: body.workflow_id,
        status: st.pollJobStatus,
        send_result: { running: !done, target: "192.0.2.10:23", lines_sent: done ? 180 : 50, total_lines: 180, phase: done ? "completed" : "streaming" },
      });
    }
    if (p === "/api/workflow" && body.action === "cancel") {
      return json({ workflow_id: body.workflow_id, status: "cancelled" });
    }
    if (p === "/api/safe-action" && body.action === "emergency_stop") {
      st.estops.push(body);
      return json({ ok: true, message: "急停 0x18 已写出" });
    }
    if (p === "/api/device/framing") return json({ ok: true, dry_run: false });
    if (p === "/preview") {
      const key = url.searchParams.get("path") || "";
      if (key.endsWith(".gcode")) return route.fulfill({ status: 200, headers: corsHeaders, contentType: "text/plain", body: "G21\nG90\nM5 S0\n" });
      return route.fulfill({ status: 200, headers: corsHeaders, contentType: "image/svg+xml", body: st.svgs.get(key) || TEXT_SVG("MOSS") });
    }
    return json({ ok: true });
  });

  await page.goto(env.fixtureUrl, { waitUntil: "domcontentloaded" });
  await page.locator("#nav-estop").waitFor({ timeout: 15_000 });
  return { context, page, st };
}

/** 验证最上层有且只有一个中心与四角全可点的急停，且不与指定弹层重叠。 */
async function assertEstopReachable(page, overlaySelector, label) {
  const res = await page.evaluate(({ selector }) => {
    const INSET = 5;
    const hitAll = (el) => {
      const r = el.getBoundingClientRect();
      if (!r.width || !r.height) return { ok: false, rect: null };
      const pts = [
        [r.left + r.width / 2, r.top + r.height / 2],
        [r.left + INSET, r.top + INSET],
        [r.right - INSET, r.top + INSET],
        [r.left + INSET, r.bottom - INSET],
        [r.right - INSET, r.bottom - INSET],
      ];
      const ok = pts.every(([x, y]) => {
        if (x <= 0 || y <= 0 || x >= innerWidth || y >= innerHeight) return false;
        const top = document.elementFromPoint(x, y);
        return Boolean(top && el.contains(top));
      });
      return { ok, rect: { left: r.left, top: r.top, right: r.right, bottom: r.bottom } };
    };
    const estops = [...document.querySelectorAll("#nav-estop, #app-dialog-estop")]
      .map((el) => ({ id: el.id, ...hitAll(el) }))
      .filter((x) => x.ok);
    const boxEl = document.querySelector(selector);
    const b = boxEl ? boxEl.getBoundingClientRect() : null;
    const e = estops[0]?.rect || null;
    const overlap = Boolean(b && e && b.left < e.right && b.right > e.left && b.top < e.bottom && b.bottom > e.top);
    return {
      ids: estops.map((x) => x.id),
      overlap,
      overflowX: document.documentElement.scrollWidth - innerWidth,
    };
  }, { selector: overlaySelector });
  assert.equal(res.ids.length, 1, `${label}：最上层应有且只有一个中心+四角可点的急停，实际 ${JSON.stringify(res.ids)}`);
  assert.equal(res.overlap, false, `${label}：弹层不得压着急停`);
  assert.ok(res.overflowX <= 1, `${label}：不得横向溢出 (overflowX=${res.overflowX})`);
}

const env = await openTestEnv({
  launchOptions: { args: ["--disable-3d-apis"] },
});

try {
  // === 1. 写字→确认框（正中间文案）+ 焦点在面板无蓝圈 + 改字禁发 + 重复刻强勾选 + 正在刻 A 时准备 B 不丢 A + 收起急停 ===
  {
    const { context, page, st } = await mountMakeShell(env, { initialTool: "text", debounceMs: 160 });
    try {
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.waitForTimeout(100);
      await assertEstopReachable(page, '[data-testid="make-sheet"]', "写字弹层（电脑）");

      // 7) 一打开焦点落在面板本身（tabIndex=-1，无“收起”或面板蓝色焦点圈），按 Tab 进入内部控件
      const initialFocusInfo = await page.evaluate(() => {
        const ae = document.activeElement;
        const style = ae ? window.getComputedStyle(ae) : null;
        return {
          testid: ae?.getAttribute?.("data-testid") || "",
          tabIndex: ae?.tabIndex,
          outlineStyle: style?.outlineStyle || "",
        };
      });
      assert.equal(initialFocusInfo.testid, "make-sheet", "打开弹层时焦点应落在面板容器本身，不给“收起”画蓝圈");
      assert.equal(initialFocusInfo.outlineStyle, "none", "面板容器聚焦时不画外框蓝圈");
      await page.keyboard.press("Tab");
      const afterTab = await page.evaluate(() => ({
        text: document.activeElement?.textContent?.trim() || "",
        outlineStyle: document.activeElement ? window.getComputedStyle(document.activeElement).outlineStyle : "",
      }));
      assert.equal(afterTab.text, "收起", "按 Tab 后焦点应进入弹层内第一个控件");
      assert.notEqual(afterTab.outlineStyle, "none", "键盘 Tab 聚焦内部控件后仍应有焦点圈");

      // 5) 统一用“正中间”（即使后端 origin_note 仍写“木牌中心”）
      assert.doesNotMatch(await page.locator('[data-testid="make-sheet"]').innerText(), /木牌中心/);
      assert.match(await page.locator('[data-testid="make-hint"]').innerText(), /正中间/);

      // 改字期间按钮立即禁用
      st.previewDelayMs = 240;
      await page.locator('[data-testid="make-text-input"]').fill("张三的名牌");
      assert.equal(await page.locator('[data-testid="make-primary-btn"]').isDisabled(), true, "改字后主按钮须立即禁用");
      assert.equal(await page.locator('[data-testid="make-framing-btn"]').isDisabled(), true, "改字后走边框须立即禁用");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-primary-btn"]').isDisabled(), false);
      st.previewDelayMs = 10;

      // 点「开始雕刻」弹出确认框：核对全部字段 + 急停作废确认
      await page.locator('[data-testid="make-primary-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      await page.waitForTimeout(150);
      await assertEstopReachable(page, '[data-testid="app-dialog"]', "开刻确认框（电脑）");
      const itemsText = await page.locator('[data-testid="app-dialog-items"]').innerText();
      for (const field of ["材料", "大小", "预计时间", "功率和速度", "激光头位置", "目标设备"]) {
        assert.ok(itemsText.includes(field), `确认框必须展示「${field}」`);
      }
      assert.match(itemsText, /正中间/);
      assert.doesNotMatch(itemsText, /木牌中心/);

      const sendsBeforeEstop = st.posts.filter((p) => p.body?.action === "confirm_send").length;
      await page.locator("#app-dialog-estop").click();
      await page.waitForFunction(
        () => !document.querySelector('[data-testid="app-dialog"]')?.innerText.includes("确认开刻"),
        null,
        { timeout: 5_000 },
      );
      await page.waitForTimeout(120);
      assert.equal(st.posts.filter((p) => p.body?.action === "confirm_send").length, sendsBeforeEstop);
      if (await page.locator('[data-testid="app-dialog"]').count()) {
        await page.locator('[data-testid="app-dialog"] [data-dialog-action="confirm"]').click();
        await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });
      }

      // 重复刻同一份：强制勾选
      st.fixedSha = "e".repeat(64);
      await page.evaluate((sha) => window.__MAKE_CTRL__.setLastSentSha(sha), "e".repeat(64));
      await page.locator('[data-testid="make-text-input"]').fill("重复测试");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.locator('[data-testid="make-primary-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      const confirmBtn = page.locator('[data-dialog-action="confirm"]');
      assert.equal(await confirmBtn.isDisabled(), true);
      await page.keyboard.press("Enter");
      assert.equal(await page.locator('[data-testid="app-dialog"]').count(), 1);
      await page.locator('[data-testid="app-dialog-check"]').check();
      assert.equal(await confirmBtn.isDisabled(), false);

      // 确认开刻（A 启动）-> 弹层收起 -> 重开弹层准备下一件 B：A 跟踪不丢、B 禁发、取消发 A、收起后急停停到原机器
      await confirmBtn.click();
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });
      const jobAId = await page.evaluate(() => window.__MAKE_CTRL__.getActiveWorkflowId());
      assert.ok(jobAId, "外壳层应记住正在跑的任务编号 A");

      await page.locator('[data-testid="reopen-make"]').click();
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "visible" });
      st.fixedSha = "";
      await page.locator('[data-testid="make-text-input"]').fill("准备下一件B");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-primary-btn"]').isDisabled(), true, "A 正在刻时新草稿 B 不能开刻");
      assert.equal(await page.evaluate(() => window.__MAKE_CTRL__.getActiveWorkflowId()), jobAId, "生成 B 预览不得覆盖 A 的任务跟踪");

      // 在 A 仍在运行期间，收起弹层并按急停 -> 仍停到 192.0.2.10:23
      await page.getByRole("button", { name: "收起" }).click();
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });
      const estopsBefore = st.estops.length;
      await page.locator("#nav-estop").click();
      await page.waitForTimeout(250);
      assert.ok(st.estops.length > estopsBefore, "弹层收起后急停仍必须发出 emergency_stop");
      const lastEstop = st.estops.at(-1);
      assert.equal(lastEstop.host, "192.0.2.10");
      assert.equal(lastEstop.telnet_port, 23);

      assert.deepEqual(st.errors, []);
      console.log("PASS 1/5: 写字→确认框、无初始蓝圈、改字禁发、重复刻勾选、在刻备下一件不丢跟踪、收起急停");
    } finally {
      await context.close();
    }
  }

  // === 2. 旧响应晚到不覆盖新预览 ===
  {
    let releaseFirst = null;
    let callIdx = 0;
    const { context, page, st } = await mountMakeShell(env, {
      initialTool: "text",
      debounceMs: 80,
      routeHandler: async ({ path: p, json }) => {
        if (p !== "/api/text-task/generate") return false;
        callIdx += 1;
        if (callIdx === 2) {
          await new Promise((resolve) => {
            releaseFirst = resolve;
          });
          await json({
            workflow_id: "wf-stale-old",
            status: "preview_ready",
            draft: true,
            source_type: "text",
            confirmation_snapshot: { gcode_sha256: "1".repeat(64) },
            artifacts: {
              gcode_file: "old.gcode",
              gcode_sha256: "1".repeat(64),
              gcode_lines: 100,
              image_file: "old.svg",
              width_mm: 99,
              height_mm: 88,
              origin: "center",
              frame_mm: { min_x: -49.5, max_x: 49.5, min_y: -44, max_y: 44 },
              actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
              time_estimate: { estimated_seconds: 999 },
            },
          });
          return true;
        }
        if (callIdx === 3) {
          await json({
            workflow_id: "wf-fresh-new",
            status: "preview_ready",
            draft: true,
            source_type: "text",
            confirmation_snapshot: { gcode_sha256: "2".repeat(64) },
            artifacts: {
              gcode_file: "new.gcode",
              gcode_sha256: "2".repeat(64),
              gcode_lines: 120,
              image_file: "new.svg",
              width_mm: 42,
              height_mm: 14,
              origin: "center",
              frame_mm: { min_x: -21, max_x: 21, min_y: -7, max_y: 7 },
              actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
              time_estimate: { estimated_seconds: 120 },
            },
          });
          return true;
        }
        return false;
      },
    });
    try {
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.locator('[data-testid="make-text-input"]').fill("旧响应");
      await page.waitForTimeout(140);
      await page.locator('[data-testid="make-text-input"]').fill("最新");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-size"]').innerText(), "42 × 14 mm");
      releaseFirst?.();
      await page.waitForTimeout(180);
      assert.equal(await page.locator('[data-testid="make-size"]').innerText(), "42 × 14 mm");
      assert.deepEqual(st.errors, []);
      console.log("PASS 2/5: 旧预览响应晚到不覆盖最新预览");
    } finally {
      await context.close();
    }
  }

  // === 3. 照片默认正中间（带过扫描滑行提示）+ 打开文件 X0 Y0 无红十字与后缀分流 ===
  {
    const { context, page, st } = await mountMakeShell(env, { initialTool: "image", preloadPhoto: true, debounceMs: 80 });
    try {
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();

      // 照片请求必须显式传 origin: "center"
      const imgReq = st.posts.find((p) => p.path === "/api/workflow" && p.body?.source_type === "image");
      assert.equal(imgReq?.body?.origin, "center", "照片默认必须显式传 origin: center");
      assert.equal(
        await page.locator('[data-testid="make-origin-crosshair"]').getAttribute("data-origin"),
        "center",
        "照片默认红十字在正中间",
      );
      assert.match(await page.locator('[data-testid="make-row-origin"]').innerText(), /正中间/);

      // 走边框确认框与开刻确认框均写明多滑行 2.5 mm
      await page.locator('[data-testid="make-framing-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      const frameWarn = await page.locator('[data-testid="app-dialog-warning"]').innerText();
      assert.match(frameWarn, /2\.5 mm/, "照片正中间走边框确认框须写明左右多滑行 2.5 mm");
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });

      await page.locator('[data-testid="make-primary-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      assert.match(await page.locator('[data-testid="app-dialog-items"]').innerText(), /正中间/);
      assert.match(await page.locator('[data-testid="app-dialog-warning"]').innerText(), /2\.5 mm/, "照片正中间开刻确认框须写明左右多滑行 2.5 mm");
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });

      // 切照片起点到左下角：发新请求 origin: "lower_left"，红十字移到左下角
      await page.locator('[data-testid="make-row-origin"]').click();
      await page.locator('[data-testid="make-picker-origin"]').waitFor({ state: "visible" });
      await page.locator('[data-testid="make-picker-origin"]').getByRole("option", { name: /左下角/ }).click();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(
        await page.locator('[data-testid="make-origin-crosshair"]').getAttribute("data-origin"),
        "lower_left",
      );

      // 打开文件：.svg/.dxf 绝不上传；.gcode 按 X0 Y0、不可选起点、不画红十字、无走边框
      await page.evaluate(() => window.__MAKE_CTRL__.openTool("file"));
      await page.locator('[data-make-tool="file"]').waitFor();
      await page.locator('[data-testid="make-open-file-input"]').setInputFiles({
        name: "logo.svg",
        mimeType: "image/svg+xml",
        buffer: Buffer.from(SIMPLE_SVG, "utf8"),
      });
      await page.waitForTimeout(150);
      assert.equal(st.uploads.length, 0);
      assert.deepEqual(await page.evaluate(() => window.__MAKE_NAV__), ["/draw"]);

      await page.evaluate(() => window.__MAKE_CTRL__.openTool("file"));
      await page.locator('[data-testid="make-open-file-input"]').setInputFiles({
        name: "bracket.dxf",
        mimeType: "application/dxf",
        buffer: Buffer.from(SIMPLE_DXF, "utf8"),
      });
      await page.waitForTimeout(150);
      assert.equal(st.uploads.length, 0);

      await page.evaluate(() => window.__MAKE_CTRL__.openTool("file"));
      await page.locator('[data-testid="make-open-file-input"]').setInputFiles({
        name: "part.gcode",
        mimeType: "text/plain",
        buffer: Buffer.from("G21\nG90\nG1 X20 Y10 S300 F1500\nM5 S0\n", "utf8"),
      });
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(st.uploads.length, 1);
      assert.equal(await page.locator('[data-testid="make-framing-btn"]').count(), 0);
      assert.equal(await page.locator('[data-testid="make-origin-crosshair"]').count(), 0, "上传 G-code 算不出 X0 Y0 时不得画红十字");
      const fileOriginText = await page.locator('[data-testid="make-row-origin"]').innerText();
      assert.match(fileOriginText, /X0 Y0/);
      assert.doesNotMatch(fileOriginText, /左下角|开发中/);

      await page.locator('[data-testid="make-primary-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      const gcodeDlg = await page.locator('[data-testid="app-dialog-items"]').innerText();
      assert.match(gcodeDlg, /按文件内参数/);
      assert.match(gcodeDlg, /X0 Y0/);
      await page.keyboard.press("Escape");

      assert.deepEqual(st.errors, []);
      console.log("PASS 3/5: 照片正中间+滑行提示、切换左下角、文件 X0 Y0 无红十字与后缀分流");
    } finally {
      await context.close();
    }
  }

  // === 4. 结果未知（status === 0）时弹层可收起，且收起后急停仍有效 ===
  {
    const { context, page, st } = await mountMakeShell(env, { initialTool: "text", debounceMs: 80 });
    try {
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      st.sendStatusCode = 0; // 模拟 confirm_send 断连/无回音
      await page.locator('[data-testid="make-primary-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      await page.locator('[data-dialog-action="confirm"]').click();

      // 弹出“发送结果未知”提示框 -> 点知道了关掉提示框 -> 此时弹层必须可以收起！
      await page.waitForFunction(
        () => document.querySelector('[data-testid="app-dialog"]')?.innerText.includes("结果未知"),
        null,
        { timeout: 5_000 },
      );
      await page.locator('[data-testid="app-dialog"] [data-dialog-action="confirm"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });

      assert.equal(await page.getByRole("button", { name: "收起" }).isDisabled(), false, "结果未知时收起按钮必须可点");
      await page.getByRole("button", { name: "收起" }).click();
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });

      // 收起后按急停仍停到 192.0.2.10:23
      await page.locator("#nav-estop").click();
      await page.waitForTimeout(250);
      assert.ok(st.estops.some((e) => e.host === "192.0.2.10" && e.telnet_port === 23), "结果未知收起后急停仍须停到原设备");
      assert.deepEqual(st.errors, []);
      console.log("PASS 4/5: 结果未知时弹层可收起且收起后急停仍有效");
    } finally {
      await context.close();
    }
  }

  // === 5. 手机端（390×844）无初始蓝圈 + 急停可达 + 未连机器态 + 预览失败重试 ===
  {
    const { context, page, st } = await mountMakeShell(env, {
      phone: true,
      initialTool: "text",
      connected: false,
      debounceMs: 80,
    });
    try {
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.waitForTimeout(120);
      await assertEstopReachable(page, '[data-testid="make-sheet"]', "手机端创作弹层");
      const phoneFocus = await page.evaluate(() => document.activeElement?.getAttribute?.("data-testid") || "");
      assert.equal(phoneFocus, "make-sheet", "手机端打开弹层时焦点应在面板本身，不给“收起”画蓝圈");
      assert.equal(await page.locator('[data-testid="make-primary-btn"]').innerText(), "先连接雕刻机");

      const btnBox = await page.locator('[data-testid="make-primary-btn"]').boundingBox();
      assert.ok(btnBox.height >= 44, `手机端主按钮高度应 ≥ 44px，实际 ${btnBox.height}`);

      await page.locator('[data-testid="make-row-material"]').click();
      await page.locator('[data-testid="make-picker-material"]').waitFor({ state: "visible" });
      await assertEstopReachable(page, '[data-testid="make-picker-material"]', "手机端材料小窗");
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="make-picker-material"]').waitFor({ state: "detached" });

      await page.locator('[data-testid="make-row-more"]').click();
      await page.locator('[data-testid="make-more-sheet"]').waitFor({ state: "visible" });
      await assertEstopReachable(page, '[data-testid="make-more-sheet"]', "手机端更多设置");
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="make-more-sheet"]').waitFor({ state: "detached" });

      st.previewFail = true;
      await page.locator('[data-testid="make-text-input"]').fill("失败测试");
      await page.locator('[data-testid="make-preview-error"]').waitFor({ state: "visible" });

      assert.deepEqual(st.errors, []);
      console.log("PASS 5/5: 手机端无初始蓝圈、急停可达、未连机器与失败态");
    } finally {
      await context.close();
    }
  }

  // === 6. 重出截图（photo-*、file-*、confirm-*、text-* + confirm-photo-center.png） ===
  if (shotDir) {
    const snap = async (page, name) => {
      await page.waitForTimeout(120);
      await page.screenshot({ path: path.join(shotDir, `${name}.png`), animations: "disabled" });
    };

    for (const tool of ["text", "image", "file"]) {
      const toolKey = tool === "image" ? "photo" : tool;
      for (const theme of ["light", "dark"]) {
        for (const phone of [false, true]) {
          const devKey = phone ? "phone" : "desk";
          const { context, page } = await mountMakeShell(env, {
            theme,
            phone,
            initialTool: tool,
            preloadPhoto: tool === "image",
            preloadGcode: tool === "file",
            debounceMs: 60,
          });
          try {
            await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
            await snap(page, `${toolKey}-${devKey}-${theme}`);
          } finally {
            await context.close();
          }
        }
      }
    }

    // 确认框：文字浅色、深色、重复刻、手机 + 新增照片正中间确认框（confirm-photo-center.png）
    {
      const { context, page, st } = await mountMakeShell(env, { theme: "light", phone: false, initialTool: "text", debounceMs: 60 });
      try {
        await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
        await page.locator('[data-testid="make-primary-btn"]').click();
        await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
        await snap(page, "confirm-desk-light");
        await page.keyboard.press("Escape");

        st.fixedSha = "f".repeat(64);
        await page.evaluate((sha) => window.__MAKE_CTRL__.setLastSentSha(sha), "f".repeat(64));
        await page.locator('[data-testid="make-text-input"]').fill("张三");
        await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
        await page.locator('[data-testid="make-primary-btn"]').click();
        await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
        await snap(page, "confirm-repeat");
      } finally {
        await context.close();
      }
    }

    for (const [theme, phone, name] of [
      ["dark", false, "confirm-desk-dark"],
      ["light", true, "confirm-phone-light"],
    ]) {
      const { context, page } = await mountMakeShell(env, { theme, phone, initialTool: "text", debounceMs: 60 });
      try {
        await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
        await page.locator('[data-testid="make-primary-btn"]').click();
        await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
        await snap(page, name);
      } finally {
        await context.close();
      }
    }

    // 照片从正中间开始的确认框（展示“正中间”与过扫描左右滑行 2.5 mm 提醒）
    {
      const { context, page } = await mountMakeShell(env, {
        theme: "light",
        phone: false,
        initialTool: "image",
        preloadPhoto: true,
        debounceMs: 60,
      });
      try {
        await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
        await page.locator('[data-testid="make-primary-btn"]').click();
        await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
        await snap(page, "confirm-photo-center");
      } finally {
        await context.close();
      }
    }

    console.log(`SHOTS SAVED TO: ${shotDir}`);
  }

  console.log("MAKE_SHEET_BROWSER_TEST=PASS");
} finally {
  await env.close();
}

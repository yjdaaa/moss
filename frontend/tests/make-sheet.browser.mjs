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
import { deflateSync } from "node:zlib";
import { openTestEnv, registerFixtureMount } from "./_harness.mjs";

const ANDROID_UA =
  "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

const shotDir = process.env.MOSS_MAKE_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

// 最小无依赖 RGBA PNG 编码器：生成与真后端一致的“800×600 透明底、青色发光、带留白”预览图
const CRC_TABLE = (() => {
  const tbl = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    tbl[n] = c >>> 0;
  }
  return tbl;
})();

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const tag = Buffer.from(type, "ascii");
  const crcBuf = Buffer.alloc(4);
  let c = 0xffffffff;
  for (const b of tag) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  for (const b of data) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  crcBuf.writeUInt32BE((c ^ 0xffffffff) >>> 0, 0);
  return Buffer.concat([len, tag, data, crcBuf]);
}

function encodeRgbaPng(width, height, rgba) {
  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const rowStart = y * (stride + 1);
    raw[rowStart] = 0;
    rgba.copy(raw, rowStart + 1, y * stride, (y + 1) * stride);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6; // RGBA
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw, { level: 1 })),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

/** 生成与真后端 `preview_outline_rgba_with_options` 同规格的透明底青色发光留白 PNG。 */
function makeCyanGlowPng({ width = 800, height = 600, box = [118, 248, 683, 353], filled = false } = {}) {
  const mask = new Uint8Array(width * height);
  const [x0, y0, x1, y1] = box;
  const mark = (x, y) => {
    if (x >= 0 && x < width && y >= 0 && y < height) mask[y * width + x] = 1;
  };
  // 画四条外框边 + 内部字块横竖笔画（关于 box 中心完全对称）
  for (let x = x0; x <= x1; x += 1) {
    mark(x, y0);
    mark(x, y1);
    if (filled) {
      for (let y = y0; y <= y1; y += 4) mark(x, y);
    }
  }
  for (let y = y0; y <= y1; y += 1) {
    mark(x0, y);
    mark(x1, y);
    const midX = Math.round((x0 + x1) / 2);
    mark(midX, y);
  }
  const midY = Math.round((y0 + y1) / 2);
  for (let x = x0; x <= x1; x += 1) mark(x, midY);

  const rgba = Buffer.alloc(width * height * 4);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const idx = y * width + x;
      let px = null;
      if (mask[idx]) {
        px = [240, 252, 255, 255]; // 白炽线芯
      } else {
        let near1 = false;
        for (let dy = -1; dy <= 1 && !near1; dy += 1) {
          for (let dx = -1; dx <= 1; dx += 1) {
            const nx = x + dx;
            const ny = y + dy;
            if (nx >= 0 && nx < width && ny >= 0 && ny < height && mask[ny * width + nx]) {
              near1 = true;
              break;
            }
          }
        }
        if (near1) {
          px = [0, 229, 255, 220]; // 青色主光束
        } else {
          const near2 =
            (x >= 2 && mask[idx - 2])
            || (x + 2 < width && mask[idx + 2])
            || (y >= 2 && mask[idx - 2 * width])
            || (y + 2 < height && mask[idx + 2 * width]);
          if (near2) px = [0, 229, 255, 90]; // 外围光晕
        }
      }
      if (px) {
        const off = idx * 4;
        rgba[off] = px[0];
        rgba[off + 1] = px[1];
        rgba[off + 2] = px[2];
        rgba[off + 3] = px[3];
      }
    }
  }
  return encodeRgbaPng(width, height, rgba);
}

/** 生成与真后端照片涂满同规格的不透明黑白灰度 PNG（600×400，无留白）。 */
function makeOpaquePhotoPng(width = 600, height = 400) {
  const rgba = Buffer.alloc(width * height * 4);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const dx = (x - width / 2) / (width * 0.35);
      const dy = (y - height / 2) / (height * 0.35);
      const dist = Math.hypot(dx, dy);
      const luma = dist < 0.8 ? Math.round(40 + dist * 160) : 255;
      const off = (y * width + x) * 4;
      rgba[off] = luma;
      rgba[off + 1] = luma;
      rgba[off + 2] = luma;
      rgba[off + 3] = 255;
    }
  }
  return encodeRgbaPng(width, height, rgba);
}

const TEXT_OUTLINE_PNG = makeCyanGlowPng({ width: 800, height: 600, box: [118, 248, 683, 353], filled: false });
const TEXT_FILL_PNG = makeCyanGlowPng({ width: 800, height: 600, box: [118, 248, 683, 353], filled: true });
const PHOTO_RASTER_PNG = makeOpaquePhotoPng(600, 400);
const PHOTO_OUTLINE_PNG = makeCyanGlowPng({ width: 800, height: 533, box: [180, 120, 620, 413], filled: false });
const GCODE_PNG = makeCyanGlowPng({ width: 800, height: 600, box: [220, 160, 580, 440], filled: false });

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
      const { installPhoneLayout } = await import("/src/shared/lib/phoneLayout.js");
      const { applyTheme } = await import("/src/ui/theme.js");
      const { EstopButton, Button } = await import("/src/ui/index.js");
      const { AppDialogHost } = await import("/src/ui/AppDialog.jsx");
      const { DialogEstop } = await import("/src/app/DialogEstop.jsx");
      const { pressEstop } = await import("/src/shared/job/usePageEstop.js");
      const { useEngraveSession } = await import("/src/engrave/useEngraveSession.js");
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
              React.createElement(EstopButton, { id: "nav-estop", onClick: () => void pressEstop() }),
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
    if (p === "/api/system/info") return json({ launch_generation: "a".repeat(32), version: "0.6.0", can_edit_operator_settings: true, laser_engrave_route: "vector", laser_text_origin: "center", laser_framing_shape: "box" });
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
      const isOutlineImg = isImage && body.engraving_mode === "outline";
      const imgFile = `${wfId}.png`;
      st.svgs.set(
        imgFile,
        isGcode
          ? GCODE_PNG
          : isImage
            ? (isOutlineImg ? PHOTO_OUTLINE_PNG : PHOTO_RASTER_PNG)
            : (body.text_fill === "fill" || body.text_fill === "hatch" ? TEXT_FILL_PNG : TEXT_OUTLINE_PNG),
      );
      const sha = st.fixedSha || `${st.seq}`.padStart(64, "a");
      const textLen = Array.from(String(body.text || "MOSS")).length;
      const w = isImage ? Number(body.width_mm) || 60 : isGcode ? 54 : Math.max(61, textLen * 12);
      const h = isImage ? Math.round((w * 2) / 3) : isGcode ? 36 : 11;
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
      const frameMm = isGcode
        ? null
        : origin === "center"
          ? { min_x: -w / 2, max_x: w / 2, min_y: -h / 2, max_y: h / 2 }
          : { min_x: 0, max_x: w + 2 * overscanMm, min_y: 0, max_y: h };
      const hullMinX = isGcode ? 0 : origin === "center" ? -w / 2 : overscanMm;
      const hullMaxX = isGcode ? 0 : origin === "center" ? w / 2 : overscanMm + w;
      const hullMinY = isGcode ? 0 : origin === "center" ? -h / 2 : 0;
      const hullMaxY = isGcode ? 0 : origin === "center" ? h / 2 : h;
      const frameHullMm = isGcode
        ? null
        : [
            [hullMinX, hullMinY],
            [hullMaxX, hullMinY],
            [hullMaxX, hullMaxY],
            [hullMinX, hullMaxY],
          ];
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
          frame_mm: frameMm,
          frame_hull_mm: frameHullMm,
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
      await st.estopReply;
      return json("急停 0x18 已写出");
    }
    if (p === "/api/device/framing") return json({ ok: true, dry_run: false });
    if (p === "/preview") {
      const key = url.searchParams.get("path") || "";
      if (key.endsWith(".gcode")) return route.fulfill({ status: 200, headers: corsHeaders, contentType: "text/plain", body: "G21\nG90\nM5 S0\n" });
      return route.fulfill({ status: 200, headers: corsHeaders, contentType: "image/png", body: st.svgs.get(key) || TEXT_OUTLINE_PNG });
    }
    return json({ ok: true });
  });

  await page.goto(env.fixtureUrl, { waitUntil: "domcontentloaded" });
  await page.locator("#nav-estop").waitFor({ timeout: 15_000 });
  const firstPreview = () => page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
  return { context, page, st, firstPreview };
}

/** 等待符合条件的预览生成请求发出，避免读取旧的 data-preview-state="fresh"。 */
function waitPreviewRequest(page, matcher) {
  return page.waitForRequest((req) => {
    if (req.method() !== "POST") return false;
    const pathname = new URL(req.url()).pathname;
    if (pathname !== "/api/text-task/generate" && pathname !== "/api/workflow") return false;
    try {
      const body = req.postDataJSON();
      if (pathname === "/api/workflow" && body?.action !== "preview") return false;
      return Boolean(matcher(body, pathname));
    } catch {
      return false;
    }
  });
}

/** 等待应用内确认框中的指定元素成为当前焦点。 */
async function waitDialogFocus(page, selector) {
  await page.waitForFunction((sel) => {
    const el = document.querySelector(`[data-testid="app-dialog"] ${sel}`);
    return Boolean(el && document.activeElement === el);
  }, selector);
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
    const { context, page, st, firstPreview } = await mountMakeShell(env, { initialTool: "text", debounceMs: 160 });
    try {
      await firstPreview();
      await page.waitForTimeout(150);
      await assertEstopReachable(page, '[data-testid="make-sheet"]', "写字弹层（电脑）");

      // 核验：真实透明底青色留白 PNG 经烧灼图处理后，墨迹中心与红十字偏差 < 板宽 1%，且呈暖焦褐色而非青绿
      await page.waitForFunction(() => {
        const img = document.querySelector(".m-make-burn-img");
        return Boolean(img && img.complete && img.naturalWidth > 0 && img.naturalHeight > 0);
      });
      const alignment = await page.evaluate(async () => {
        const img = document.querySelector(".m-make-burn-img");
        const slab = document.querySelector(".m-make-slab");
        const cross = document.querySelector('[data-testid="make-origin-crosshair"]');
        if (!img || !slab || !cross) return { ok: false, reason: "missing-elements" };
        const imgRect = img.getBoundingClientRect();
        const slabRect = slab.getBoundingClientRect();
        const crossRect = cross.getBoundingClientRect();
        const nw = img.naturalWidth;
        const nh = img.naturalHeight;
        let canvas = document.createElement("canvas");
        canvas.width = nw;
        canvas.height = nh;
        let ctx = canvas.getContext("2d");
        try {
          ctx.drawImage(img, 0, 0);
          ctx.getImageData(0, 0, 1, 1);
        } catch {
          const blob = await fetch(img.src).then((r) => r.blob());
          const bmp = await createImageBitmap(blob);
          canvas = document.createElement("canvas");
          canvas.width = nw;
          canvas.height = nh;
          ctx = canvas.getContext("2d");
          ctx.drawImage(bmp, 0, 0);
          bmp.close();
        }
        const { data } = ctx.getImageData(0, 0, nw, nh);
        let minX = nw;
        let minY = nh;
        let maxX = -1;
        let maxY = -1;
        let sumR = 0;
        let sumG = 0;
        let sumB = 0;
        let count = 0;
        for (let y = 0; y < nh; y += 1) {
          for (let x = 0; x < nw; x += 1) {
            const off = (y * nw + x) * 4;
            const a = data[off + 3];
            if (a > 30) {
              if (x < minX) minX = x;
              if (x > maxX) maxX = x;
              if (y < minY) minY = y;
              if (y > maxY) maxY = y;
              sumR += data[off];
              sumG += data[off + 1];
              sumB += data[off + 2];
              count += 1;
            }
          }
        }
        // 计算 object-fit: contain 下的实际绘制矩形
        const scale = Math.min(imgRect.width / nw, imgRect.height / nh);
        const drawW = nw * scale;
        const drawH = nh * scale;
        const drawLeft = imgRect.left + (imgRect.width - drawW) / 2;
        const drawTop = imgRect.top + (imgRect.height - drawH) / 2;
        const inkCx = drawLeft + (((minX + maxX + 1) / 2) / nw) * drawW;
        const inkCy = drawTop + (((minY + maxY + 1) / 2) / nh) * drawH;
        const crossCx = crossRect.left + crossRect.width / 2;
        const crossCy = crossRect.top + crossRect.height / 2;
        return {
          ok: count > 0,
          nw,
          nh,
          dxRatio: Math.abs(inkCx - crossCx) / slabRect.width,
          dyRatio: Math.abs(inkCy - crossCy) / slabRect.width,
          avgR: count > 0 ? sumR / count : 0,
          avgG: count > 0 ? sumG / count : 0,
          avgB: count > 0 ? sumB / count : 0,
        };
      });
      assert.equal(alignment.ok, true, "预览图应存在可见墨迹像素");
      assert.ok(
        alignment.dxRatio < 0.01 && alignment.dyRatio < 0.01,
        `墨迹中心与红十字偏差必须小于板宽 1%，实际 dx=${(alignment.dxRatio * 100).toFixed(2)}% dy=${(alignment.dyRatio * 100).toFixed(2)}% (img ${alignment.nw}x${alignment.nh})`,
      );
      assert.ok(
        alignment.avgR > alignment.avgB + 15 && alignment.avgR >= alignment.avgG,
        `椴木烧灼图应呈焦褐色而非青绿色，实际平均 RGB=(${alignment.avgR.toFixed(0)},${alignment.avgG.toFixed(0)},${alignment.avgB.toFixed(0)})`,
      );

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
      await page.locator('[data-testid="make-hint"]').filter({ hasText: "正中间" }).waitFor();
      assert.doesNotMatch(await page.locator('[data-testid="make-sheet"]').innerText(), /木牌中心/);

      // 改字期间按钮立即禁用
      st.previewDelayMs = 240;
      const renameReq = waitPreviewRequest(page, (body) => body?.text === "张三的名牌");
      await page.locator('[data-testid="make-text-input"]').fill("张三的名牌");
      assert.equal(await page.locator('[data-testid="make-primary-btn"]').isDisabled(), true, "改字后主按钮须立即禁用");
      assert.equal(await page.locator('[data-testid="make-framing-btn"]').isDisabled(), true, "改字后走边框须立即禁用");
      await (await renameReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-primary-btn"]').isDisabled(), false);
      st.previewDelayMs = 10;

      // 点「开始雕刻」弹出确认框：核对全部字段 + 急停作废确认
      await page.locator('[data-testid="make-primary-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      await page.waitForTimeout(150);
      await assertEstopReachable(page, '[data-testid="app-dialog"]', "开刻确认框（电脑）");
      const itemsText = await page.locator('[data-testid="app-dialog-items"]').innerText();
      for (const field of ["刻什么", "材料", "大小", "时间", "功率和速度", "激光头位置", "目标设备"]) {
        assert.ok(itemsText.includes(field), `确认框必须展示「${field}」`);
      }
      assert.equal(await page.locator('[data-testid="app-dialog-items"] svg.origin-badge').count(), 1, "开刻确认框应在激光头位置行显示原点图示");
      assert.match(itemsText, /正中间/);
      assert.doesNotMatch(itemsText, /木牌中心/);

      const sendsBeforeEstop = st.posts.filter((p) => p.body?.action === "confirm_send").length;
      // 先验证按下即作废，再放行回执，避免把两张弹窗之间的空档当成处理完毕。
      let releaseReply;
      st.estopReply = new Promise((resolve) => { releaseReply = resolve; });
      const dialog = page.locator('[data-testid="app-dialog"]');
      try {
        await page.locator("#app-dialog-estop").click();
        await dialog.filter({ hasText: "确认开刻" }).waitFor({ state: "detached", timeout: 5_000 });
        assert.equal(st.posts.filter((p) => p.body?.action === "confirm_send").length, sendsBeforeEstop);
      } finally {
        releaseReply();
      }
      const resultDialog = dialog.filter({ hasText: "已发送急停" });
      await resultDialog.locator('[data-dialog-action="confirm"]').click();
      await dialog.waitFor({ state: "detached" });
      assert.deepEqual(st.estops, [{ action: "emergency_stop", confirmed: true }]);
      assert.equal(st.posts.filter((p) => p.body?.action === "confirm_send").length, sendsBeforeEstop);

      // 重复刻同一份：强制勾选（拆成两个确定的焦点回车场景）
      st.fixedSha = "e".repeat(64);
      await page.evaluate((sha) => window.__MAKE_CTRL__.setLastSentSha(sha), "e".repeat(64));
      const repeatReq = waitPreviewRequest(page, (body) => body?.text === "重复测试");
      await page.locator('[data-testid="make-text-input"]').fill("重复测试");
      await (await repeatReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();

      const sendsBeforeRepeat = st.posts.filter((p) => p.body?.action === "confirm_send").length;
      const confirmBtn = page.locator('[data-dialog-action="confirm"]');

      // 场景 1：等“取消”获得焦点后按回车，弹窗关闭且没有触发 confirm_send
      await page.locator('[data-testid="make-primary-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      await waitDialogFocus(page, '[data-dialog-action="cancel"]');
      assert.equal(await confirmBtn.isDisabled(), true);
      await page.keyboard.press("Enter");
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });
      assert.equal(
        st.posts.filter((p) => p.body?.action === "confirm_send").length,
        sendsBeforeRepeat,
        "焦点在取消键时按回车应关闭弹窗且不得触发 confirm_send",
      );

      // 场景 2：重新打开，等“取消”获得焦点后再把焦点移到勾选框按回车，弹窗仍在、确认按钮仍禁用、没有确认
      await page.locator('[data-testid="make-primary-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      await waitDialogFocus(page, '[data-dialog-action="cancel"]');
      await page.locator('[data-testid="app-dialog-check"]').focus();
      await waitDialogFocus(page, '[data-testid="app-dialog-check"]');
      await page.keyboard.press("Enter");
      assert.equal(await page.locator('[data-testid="app-dialog"]').count(), 1, "未勾选时在勾选框上按回车不得关闭弹窗");
      assert.equal(await confirmBtn.isDisabled(), true, "未勾选时在勾选框上按回车确认按钮仍须禁用");
      assert.equal(
        st.posts.filter((p) => p.body?.action === "confirm_send").length,
        sendsBeforeRepeat,
        "未勾选时在勾选框上按回车不得触发 confirm_send",
      );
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
      const nextJobReq = waitPreviewRequest(page, (body) => body?.text === "准备下一件B");
      await page.locator('[data-testid="make-text-input"]').fill("准备下一件B");
      await (await nextJobReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-primary-btn"]').isDisabled(), true, "A 正在刻时新草稿 B 不能开刻");
      assert.equal(await page.evaluate(() => window.__MAKE_CTRL__.getActiveWorkflowId()), jobAId, "生成 B 预览不得覆盖 A 的任务跟踪");

      // 在 A 仍在运行期间，收起弹层并按急停 -> 照样发出
      await page.getByRole("button", { name: "收起" }).click();
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });
      const estopsBefore = st.estops.length;
      const estopReq = page.waitForRequest((req) => req.method() === "POST" && new URL(req.url()).pathname === "/api/safe-action");
      await page.locator("#nav-estop").click();
      await (await estopReq).response();
      assert.ok(st.estops.length > estopsBefore, "弹层收起后急停仍必须发出 emergency_stop");
      assert.deepEqual(st.estops.at(-1), { action: "emergency_stop", confirmed: true }, "停哪台由后端决定");

      assert.deepEqual(st.errors, []);
      console.log("PASS 1/5: 写字→确认框、无初始蓝圈、改字禁发、重复刻勾选、在刻备下一件不丢跟踪、收起急停");
    } finally {
      await context.close();
    }
  }

  // === 2. 旧响应晚到不覆盖新预览 ===
  {
    let releaseFirst = null;
    let firstArrivedResolve = null;
    const firstArrived = new Promise((resolve) => {
      firstArrivedResolve = resolve;
    });
    const { context, page, st, firstPreview } = await mountMakeShell(env, {
      initialTool: "text",
      debounceMs: 80,
      routeHandler: async ({ path: p, body, json }) => {
        if (p !== "/api/text-task/generate") return false;
        // 初始化也可能重算预览，只拦截本场景输入的两段文字。
        if (body.text === "旧响应") {
          firstArrivedResolve?.();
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
        if (body.text === "最新") {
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
      await firstPreview();
      await page.locator('[data-testid="make-text-input"]').fill("旧响应");
      await firstArrived;
      const freshReq = waitPreviewRequest(page, (body) => body?.text === "最新");
      await page.locator('[data-testid="make-text-input"]').fill("最新");
      await (await freshReq).response();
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
    const { context, page, st, firstPreview } = await mountMakeShell(env, { initialTool: "image", preloadPhoto: true, debounceMs: 80 });
    try {
      await firstPreview();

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
      const lowerLeftReq = waitPreviewRequest(
        page,
        (body) => body?.source_type === "image" && body?.origin === "lower_left",
      );
      await page.locator('[data-testid="make-picker-origin"]').getByRole("option", { name: /左下角/ }).click();
      await (await lowerLeftReq).response();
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
      await page.waitForFunction(() => window.__MAKE_NAV__.length === 1);
      assert.equal(st.uploads.length, 0);
      assert.deepEqual(await page.evaluate(() => window.__MAKE_NAV__), ["/draw"]);

      await page.evaluate(() => window.__MAKE_CTRL__.openTool("file"));
      await page.locator('[data-testid="make-open-file-input"]').setInputFiles({
        name: "bracket.dxf",
        mimeType: "application/dxf",
        buffer: Buffer.from(SIMPLE_DXF, "utf8"),
      });
      await page.waitForFunction(() => window.__MAKE_NAV__.length === 2);
      assert.equal(st.uploads.length, 0);
      assert.deepEqual(await page.evaluate(() => window.__MAKE_NAV__), ["/draw", "/draw"]);

      await page.evaluate(() => window.__MAKE_CTRL__.openTool("file"));
      const gcodeReq = waitPreviewRequest(page, (body) => body?.source_type === "gcode");
      await page.locator('[data-testid="make-open-file-input"]').setInputFiles({
        name: "part.gcode",
        mimeType: "text/plain",
        buffer: Buffer.from("G21\nG90\nG1 X20 Y10 S300 F1500\nM5 S0\n", "utf8"),
      });
      await (await gcodeReq).response();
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
    const { context, page, st, firstPreview } = await mountMakeShell(env, { initialTool: "text", debounceMs: 80 });
    try {
      await firstPreview();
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

      // 收起后按急停照样发出
      const estopReq = page.waitForRequest((req) => req.method() === "POST" && new URL(req.url()).pathname === "/api/safe-action");
      await page.locator("#nav-estop").click();
      await (await estopReq).response();
      assert.equal(st.estops.length, 1, "结果未知收起后急停照样发出");
      assert.deepEqual(st.errors, []);
      console.log("PASS 4/5: 结果未知时弹层可收起且收起后急停仍有效");
    } finally {
      await context.close();
    }
  }

  // === 5. 手机端（390×844）无初始蓝圈 + 急停可达 + 未连机器态 + 预览失败重试 ===
  {
    const { context, page, st, firstPreview } = await mountMakeShell(env, {
      phone: true,
      initialTool: "text",
      connected: false,
      debounceMs: 80,
    });
    try {
      await firstPreview();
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

      // 刚打开、淡入还停在全透明那一帧就按 Esc：只关“更多设置”，不得连创作弹层一起关掉
      const frozen = await page.addStyleTag({ content: '.m-scrim:has([data-testid="make-more-sheet"]) { opacity: 0 !important; }' });
      await page.locator('[data-testid="make-row-more"]').click();
      const more = page.locator(".m-scrim", { has: page.locator('[data-testid="make-more-sheet"]') });
      await more.waitFor({ state: "attached" });
      await page.keyboard.press("Escape");
      await more.waitFor({ state: "detached" });
      assert.equal(await page.locator('[data-testid="make-sheet"]').count(), 1, "一次 Esc 只关最上面一层");
      await frozen.evaluate((el) => el.remove());

      st.previewFail = true;
      await page.locator('[data-testid="make-text-input"]').fill("失败测试");
      await page.locator('[data-testid="make-preview-error"]').waitFor({ state: "visible" });

      assert.deepEqual(st.errors, []);
      console.log("PASS 5/5: 手机端无初始蓝圈、急停可达、未连机器与失败态");
    } finally {
      await context.close();
    }
  }

  // === 6. 推荐参数比预览防抖晚到：只算一次预览、确认框不自己关；确认框开着时参数真变了则作废并提示 ===
  {
    const recReplies = [];
    let feed = 1500;
    let hold = true;
    const { context, page, st, firstPreview } = await mountMakeShell(env, {
      initialTool: "text",
      debounceMs: 60,
      routeHandler: async ({ path: p, json }) => {
        if (p !== "/api/ui/material-recommendation") return false;
        if (hold) await new Promise((resolve) => recReplies.push(resolve));
        await json({ laser_max_power: 420, feed_rate: feed, passes: 1, pixel_size_mm: 0.1 });
        return true;
      },
    });
    try {
      const previews = () => st.posts.filter((p) => p.path === "/api/text-task/generate").length;
      const primary = page.locator('[data-testid="make-primary-btn"]');
      const dialog = page.locator('[data-testid="app-dialog"]');
      await primary.waitFor();
      await page.waitForTimeout(400); // 远超 60 ms 防抖
      assert.equal(previews(), 0, "推荐参数没读到前不得先算预览");
      assert.equal(await primary.isDisabled(), true, "推荐参数没读到前主按钮不可点");

      hold = false;
      recReplies.forEach((release) => release());
      await firstPreview();
      await primary.click();
      await dialog.waitFor({ state: "visible" });
      await page.waitForTimeout(400);
      assert.equal(previews(), 1, "只发一次自动预览");
      assert.equal(await dialog.count(), 1, "确认框不得自己关掉");

      // 参数真变了：确认框作废、不发送，并说明没有开刻
      feed = 1200;
      await page.evaluate(() => window.dispatchEvent(new Event("moss:time-calibration-changed")));
      await dialog.getByText("这次没有开刻", { exact: true }).waitFor();
      await firstPreview();
      assert.equal(previews(), 2);
      assert.equal(st.posts.some((p) => p.body?.action === "confirm_send"), false, "作废后绝不发送");
      await dialog.locator('[data-dialog-action="confirm"]').click();
      await dialog.waitFor({ state: "detached" });

      // 用户自己取消：不弹提示
      await primary.click();
      await dialog.waitFor({ state: "visible" });
      await page.keyboard.press("Escape");
      await dialog.waitFor({ state: "detached" });
      await page.waitForTimeout(100);
      assert.equal(await dialog.count(), 0, "用户自己取消不弹作废提示");
      assert.deepEqual(st.errors, []);
      console.log("PASS 推荐参数晚到：只算一次预览、确认框不自己关、真变化时作废并提示");
    } finally {
      await context.close();
    }
  }

  // === 7. 重出截图（photo-*、file-*、confirm-*、text-* + confirm-photo-center.png） ===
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
          const { context, page, firstPreview } = await mountMakeShell(env, {
            theme,
            phone,
            initialTool: tool,
            preloadPhoto: tool === "image",
            preloadGcode: tool === "file",
            debounceMs: 60,
          });
          try {
            await firstPreview();
            await snap(page, `${toolKey}-${devKey}-${theme}`);
          } finally {
            await context.close();
          }
        }
      }
    }

    // 确认框：文字浅色、深色、重复刻、手机 + 新增照片正中间确认框（confirm-photo-center.png）
    {
      const { context, page, st, firstPreview } = await mountMakeShell(env, { theme: "light", phone: false, initialTool: "text", debounceMs: 60 });
      try {
        await firstPreview();
        await page.locator('[data-testid="make-primary-btn"]').click();
        await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
        await snap(page, "confirm-desk-light");
        await page.keyboard.press("Escape");

        st.fixedSha = "f".repeat(64);
        await page.evaluate((sha) => window.__MAKE_CTRL__.setLastSentSha(sha), "f".repeat(64));
        const repeatShotReq = waitPreviewRequest(page, (body) => body?.text === "张三");
        await page.locator('[data-testid="make-text-input"]').fill("张三");
        await (await repeatShotReq).response();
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
      const { context, page, firstPreview } = await mountMakeShell(env, { theme, phone, initialTool: "text", debounceMs: 60 });
      try {
        await firstPreview();
        await page.locator('[data-testid="make-primary-btn"]').click();
        await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
        await snap(page, name);
      } finally {
        await context.close();
      }
    }

    // 照片从正中间开始的确认框（展示“正中间”与过扫描左右滑行 2.5 mm 提醒）
    {
      const { context, page, firstPreview } = await mountMakeShell(env, {
        theme: "light",
        phone: false,
        initialTool: "image",
        preloadPhoto: true,
        debounceMs: 60,
      });
      try {
        await firstPreview();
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

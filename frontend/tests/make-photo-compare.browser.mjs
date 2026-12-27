// 创作窗口照片“原图 / 刻出来”拖线对比 + 大窗口布局 + incomingFile 浏览器测试：
// 覆盖：
//   1) 拖线改变分界、拖完方向键立即有效、靠边隐藏对应侧标签、三档切换、改参数刻后图更新且分界不变、换照片重新滑入、仅照片出现；
//   2) 减少动态效果直接 50% + 竖图不压住左上切换按钮与右上“立体看看”；
//   3) 历史作品回填：无原图（404）时不显示对比且无破图；有原图时经 /preview 正常显示对比；
//   4) 大窗口几何：1440×900 下三种工具右栏无需滚动、顶栏急停不被盖住；960×640 右栏可滚且底栏可见无横向溢出；
//   5) 手机 390×844：保持单列不放大、拖线不滚页、图面保留上下滑页、竖图不压按钮；
//   6) incomingFile：同一 seq（含重渲染与关闭重开）只载入一次、新 seq 正常载入、绝不自动开刻或走边框；
// 设置 MOSS_V8_SHOT_DIR 时同步输出电脑 1440×900 / 960×640 与手机 390×844 的浅色与深色截图。
// Run: node tests/make-photo-compare.browser.mjs  (from frontend/)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { deflateSync } from "node:zlib";
import { openTestEnv, registerFixtureMount } from "./_harness.mjs";

const ANDROID_UA =
  "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

const shotDir = process.env.MOSS_V8_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

const CRC_TABLE = (() => {
  const tbl = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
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
  ihdr[9] = 6;
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw, { level: 1 })),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

/** 生成山湖日落彩色原图 PNG（支持横图与竖图）。 */
function makeScenicPhotoPng(width = 360, height = 240, variant = 0) {
  const rgba = Buffer.alloc(width * height * 4);
  const horizon = Math.round(height * 0.66);
  const sunX = width * (variant === 0 ? 0.76 : 0.28);
  const sunY = height * 0.24;
  const sunR = Math.min(width, height) * 0.095;
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      let r;
      let g;
      let b;
      const nx = x / width;
      const peak1 = horizon - height * 0.34 * Math.max(0, 1 - Math.abs(nx - 0.36) * 3.1);
      const peak2 = horizon - height * 0.42 * Math.max(0, 1 - Math.abs(nx - 0.64) * 3.4);
      const ridge = Math.min(peak1, peak2);

      if (y < horizon) {
        const t = y / horizon;
        r = variant === 0 ? Math.round(62 + t * 182) : Math.round(44 + t * 120);
        g = variant === 0 ? Math.round(108 + t * 88) : Math.round(128 + t * 84);
        b = variant === 0 ? Math.round(176 - t * 66) : Math.round(192 - t * 44);
        if (Math.hypot(x - sunX, y - sunY) < sunR) {
          r = 255;
          g = 236;
          b = 178;
        }
        if (y >= ridge) {
          const snow = y - ridge < height * 0.09;
          r = snow ? 236 : 58;
          g = snow ? 242 : 76;
          b = snow ? 250 : 104;
        }
      } else {
        const t = (y - horizon) / Math.max(1, height - horizon);
        const ripple = Math.sin(y * 0.45 + x * 0.04) * 14;
        r = Math.min(255, Math.max(0, Math.round(88 - t * 38 + ripple)));
        g = Math.min(255, Math.max(0, Math.round(128 - t * 50 + ripple)));
        b = Math.min(255, Math.max(0, Math.round(172 - t * 64 + ripple)));
      }
      const off = (y * width + x) * 4;
      rgba[off] = r;
      rgba[off + 1] = g;
      rgba[off + 2] = b;
      rgba[off + 3] = 255;
    }
  }
  return encodeRgbaPng(width, height, rgba);
}

/** 生成与参数真实联动的模拟 MOSS 刻后灰度预览 PNG（反色、精细度、线稿均产出不同像素）。 */
function makeBurnPreviewPng({ width = 360, height = 240, negative = false, fine = false, outline = false } = {}) {
  const rgba = Buffer.alloc(width * height * 4);
  const horizon = Math.round(height * 0.66);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const nx = x / width;
      const peak1 = horizon - height * 0.34 * Math.max(0, 1 - Math.abs(nx - 0.36) * 3.1);
      const peak2 = horizon - height * 0.42 * Math.max(0, 1 - Math.abs(nx - 0.64) * 3.4);
      const ridge = Math.min(peak1, peak2);
      const off = (y * width + x) * 4;

      if (outline) {
        const onRidge = Math.abs(y - ridge) <= 2 && y <= horizon;
        const onHorizon = Math.abs(y - horizon) <= 2;
        const onFrame = x <= 4 || x >= width - 5 || y <= 4 || y >= height - 5;
        if (onRidge || onHorizon || onFrame) {
          rgba[off] = 0;
          rgba[off + 1] = 229;
          rgba[off + 2] = 255;
          rgba[off + 3] = 255;
        }
        continue;
      }

      let shade;
      if (y < ridge) {
        shade = 232 - Math.round((y / horizon) * (fine ? 54 : 36));
      } else if (y < horizon) {
        shade = y - ridge < height * 0.09 ? 210 : fine ? 34 : 62;
      } else {
        const wave = ((x + y) % (fine ? 3 : 6)) === 0 ? 18 : 0;
        shade = 104 + wave;
      }
      const luma = negative ? 255 - shade : shade;
      rgba[off] = luma;
      rgba[off + 1] = luma;
      rgba[off + 2] = luma;
      rgba[off + 3] = 255;
    }
  }
  return encodeRgbaPng(width, height, rgba);
}

const LANDSCAPE_ORIG_PNG = makeScenicPhotoPng(360, 240, 0);
const LANDSCAPE_ORIG_DATA_URL = `data:image/png;base64,${LANDSCAPE_ORIG_PNG.toString("base64")}`;
const LANDSCAPE_ALT_PNG = makeScenicPhotoPng(360, 240, 1);
const PORTRAIT_ORIG_PNG = makeScenicPhotoPng(220, 440, 0);
const PORTRAIT_ORIG_DATA_URL = `data:image/png;base64,${PORTRAIT_ORIG_PNG.toString("base64")}`;
const SIMPLE_TEXT_PNG = makeBurnPreviewPng({ width: 320, height: 120, outline: true });

async function mountCompareShell(env, {
  theme = "light",
  phone = false,
  viewport = phone ? { width: 390, height: 844 } : { width: 1440, height: 900 },
  reducedMotion = "reduce",
  initialTool = "image",
  initialOpen = true,
  connected = true,
  preload = null, // { path, name, thumbDataUrl, widthMm }
  missingOriginalPaths = [],
  portraitPaths = [],
} = {}) {
  const context = await env.newContext({
    viewport,
    locale: "zh-CN",
    colorScheme: theme,
    reducedMotion,
    ...(phone ? { userAgent: ANDROID_UA, isMobile: true, hasTouch: true } : {}),
  });

  const missingSet = new Set(missingOriginalPaths);
  const portraitSet = new Set(portraitPaths);
  const st = {
    posts: [],
    uploads: [],
    previewFetches: [],
    errors: [],
    seq: 0,
    burnPngs: new Map(),
    uploadedOriginals: new Map(),
  };
  st.uploadedOriginals.set("history-lake.png", LANDSCAPE_ORIG_PNG);
  st.uploadedOriginals.set("portrait-lake.png", PORTRAIT_ORIG_PNG);

  const page = await context.newPage();
  page.setDefaultTimeout(12_000);
  page.on("pageerror", (e) => {
    st.errors.push(e.message);
    console.error("[make-photo-compare pageerror]", e.message);
  });

  await registerFixtureMount(
    page,
    async ({ React, createRoot, rootEl }, cfg) => {
      await import("/src/ui/index.css");
      const { useEffect, useMemo, useState } = React;
      const { installPhoneLayout } = await import("/src/shared/lib/phoneLayout.js");
      const { applyTheme } = await import("/src/ui/theme.js");
      const { EstopButton } = await import("/src/ui/index.js");
      const { AppDialogHost } = await import("/src/ui/AppDialog.jsx");
      const { DialogEstop } = await import("/src/app/DialogEstop.jsx");
      const { pressEstop } = await import("/src/shared/job/usePageEstop.js");
      const { useEngraveSession } = await import("/src/engrave/index.js");
      const { MakeSheet } = await import("/src/features/make/MakeSheet.jsx");

      installPhoneLayout();
      applyTheme(cfg.theme);

      function ShellHost() {
        const [open, setOpen] = useState(cfg.initialOpen);
        const [tool, setTool] = useState(cfg.initialTool);
        const [incomingFile, setIncomingFile] = useState(null);
        const [, setRenderTick] = useState(0);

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
            cfg.connected
              ? { connected: true, isFluidnc: true, targetKey: "network:192.0.2.10:23", summary: "FluidNC" }
              : { connected: false, isFluidnc: false, targetKey: "", summary: "未连接" },
          [],
        );

        const engrave = useEngraveSession({
          connectionForm,
          connectionStatus,
          networkHost: "192.0.2.10",
          initialTool: cfg.initialTool === "file" ? "gcode" : cfg.initialTool,
          autoPreviewEnabled: open,
          debounceMs: 40,
          persist: false,
          defaultImageOrigin: "center",
          explicitImageOrigin: true,
          confirmStyle: "sheet",
        });

        useEffect(() => {
          if (cfg.preload?.path) {
            engrave.draft.setUploadedImagePath(cfg.preload.path);
            engrave.draft.setUploadedImageName(cfg.preload.name || cfg.preload.path);
            engrave.draft.setUploadedImageThumb(cfg.preload.thumbDataUrl || "");
            engrave.draft.setImageWidthMm(String(cfg.preload.widthMm || 60));
          }
          if (cfg.preload?.gcodePath) {
            engrave.draft.setUploadedGcodePath(cfg.preload.gcodePath);
            engrave.draft.setUploadedGcodeName(cfg.preload.gcodeName || cfg.preload.gcodePath);
          }
          // eslint-disable-next-line react-hooks/exhaustive-deps
        }, []);

        useEffect(() => {
          window.__CMP_CTRL__ = {
            openTool: (t) => {
              setTool(t);
              setOpen(true);
            },
            setOpen: (v) => setOpen(Boolean(v)),
            forceRerender: () => setRenderTick((n) => n + 1),
            recallPhoto: ({ path: imgPath, name, thumb = "", widthMm = 60 }) => {
              engrave.draft.setUploadedImagePath(imgPath);
              engrave.draft.setUploadedImageName(name || imgPath);
              engrave.draft.setUploadedImageThumb(thumb);
              engrave.draft.setImageWidthMm(String(widthMm));
            },
            loadGcode: (gcodePath, gcodeName) => {
              engrave.draft.setUploadedGcodePath(gcodePath);
              engrave.draft.setUploadedGcodeName(gcodeName || gcodePath);
            },
            sendIncoming: ({ seq, name, mode, bytes }) => {
              const file = new File([new Uint8Array(bytes)], name, {
                type: mode === "image" ? "image/png" : "text/plain",
              });
              setIncomingFile({ seq, file, mode });
            },
          };
        }, [engrave.draft]);

        return React.createElement(
          "div",
          { className: "m-ui m-shell" },
          React.createElement(
            "header",
            { className: "m-top", "data-estop-anchor": "true" },
            React.createElement("div", { className: "m-top-l" }, React.createElement("b", null, "MOSS")),
            React.createElement("div"),
            React.createElement(
              "div",
              { className: "m-top-r" },
              React.createElement(EstopButton, { id: "nav-estop", onClick: () => void pressEstop() }),
            ),
          ),
          React.createElement(MakeSheet, {
            open,
            tool,
            engrave,
            incomingFile,
            onClose: () => setOpen(false),
            connectionStatus,
            onNavigate: () => {},
            onOpenTwin: () => {},
          }),
          React.createElement(AppDialogHost),
          React.createElement(DialogEstop),
        );
      }

      createRoot(rootEl).render(React.createElement(ShellHost));
    },
    { theme, initialTool, initialOpen, connected, preload },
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
    }

    const json = (result, status = 200, extra = {}) =>
      route.fulfill({
        status,
        headers: corsHeaders,
        contentType: "application/json",
        body: JSON.stringify({ success: status < 400, result, ...extra }),
      });

    if (p === "/api/ui/material-options") {
      return json({
        power_scale: 1000,
        materials: [
          { name: "椴木", thicknesses: [3, 5], surface: false },
          { name: "胡桃木", thicknesses: [3, 5], surface: false },
          { name: "亚克力", thicknesses: [3], surface: false },
        ],
      });
    }
    if (p === "/api/ui/material-recommendation") {
      const mat = url.searchParams.get("material") || "椴木";
      return json({
        laser_max_power: mat === "胡桃木" ? 520 : 420,
        feed_rate: mat === "胡桃木" ? 1500 : 1800,
        passes: 1,
        pixel_size_mm: 0.1,
        param_source: { kind: "library" },
      });
    }
    if (p === "/api/ui/runtime-config") return json({ connection: { network: { default_host: "192.0.2.10" } } });
    if (p === "/api/system/info") {
      return json({
        launch_generation: "a".repeat(32),
        version: "0.6.0",
        can_edit_operator_settings: true,
        laser_engrave_route: "vector",
        laser_text_origin: "center",
        laser_framing_shape: "box",
      });
    }
    if (p === "/api/machines") return json({ machines: [{ machine_id: "m1", display_name: "FluidNC", target: "192.0.2.10:23" }] });
    if (p === "/api/text-origin") return json({ origin: body.origin || "center" });
    if (p === "/api/engrave-route") return json({ route: body.route || "vector" });

    if (p === "/api/upload/raw" || p === "/api/upload") {
      const name = decodeURIComponent(req.headers()["x-upload-filename"] || body.filename || "uploaded.png");
      const rawBuf = req.postDataBuffer();
      const savedName = `u${st.uploads.length + 1}_${name}`;
      st.uploads.push({ name, savedName, size: rawBuf?.length || 0 });
      if (rawBuf && /\.(png|jpe?g|webp)$/i.test(name)) {
        st.uploadedOriginals.set(savedName, rawBuf);
      }
      return json({ file_path: savedName, preview_url: `/preview?path=${savedName}` });
    }

    if (p === "/api/text-task/generate" || (p === "/api/workflow" && body.action === "preview")) {
      const isImage = body.source_type === "image";
      const isGcode = body.source_type === "gcode";
      st.seq += 1;
      const wfId = `wf-cmp-${st.seq}`;
      const imgFile = `${wfId}.png`;
      const isPortrait = isImage && (portraitSet.has(body.image_file) || /portrait|tall|竖/i.test(String(body.image_file || "")));
      const isOutline = isImage && body.engraving_mode === "outline";
      const isFine = Number(body.line_interval_scale) < 1 || body.image_mode === "jarvis";
      const isNegative = Boolean(body.negative);

      if (isImage) {
        st.burnPngs.set(
          imgFile,
          makeBurnPreviewPng({
            width: isPortrait ? 220 : 360,
            height: isPortrait ? 440 : 240,
            negative: isNegative,
            fine: isFine,
            outline: isOutline,
          }),
        );
      } else {
        st.burnPngs.set(imgFile, SIMPLE_TEXT_PNG);
      }

      const w = isImage ? Number(body.width_mm) || 60 : isGcode ? 54 : 48;
      const h = isImage ? Math.round(isPortrait ? w * 2 : (w * 2) / 3) : isGcode ? 36 : 14;
      const origin = isGcode ? null : body.origin === "lower_left" ? "lower_left" : "center";
      const frameMm = isGcode
        ? null
        : origin === "center"
          ? { min_x: -w / 2, max_x: w / 2, min_y: -h / 2, max_y: h / 2 }
          : { min_x: 0, max_x: w, min_y: 0, max_y: h };
      const frameHullMm = frameMm
        ? [
            [frameMm.min_x, frameMm.min_y],
            [frameMm.max_x, frameMm.min_y],
            [frameMm.max_x, frameMm.max_y],
            [frameMm.min_x, frameMm.max_y],
          ]
        : null;

      return json({
        workflow_id: wfId,
        status: "preview_ready",
        draft: Boolean(body.draft),
        source_type: isGcode ? "gcode" : isImage ? "image" : "text",
        input: body,
        confirmation_snapshot: { gcode_sha256: `${st.seq}`.padStart(64, "b"), material: body.material || "椴木", thickness_mm: 3 },
        artifacts: {
          gcode_file: `${wfId}.gcode`,
          gcode_sha256: `${st.seq}`.padStart(64, "b"),
          gcode_lines: 180,
          image_file: imgFile,
          material: body.material || "椴木",
          thickness_mm: 3,
          width_mm: w,
          height_mm: h,
          ...(isImage ? { engraving_mode: isOutline ? "outline" : "raster" } : {}),
          ...(origin ? { origin, origin_note: origin === "center" ? "开刻前把激光头移到正中间" : "开刻前把激光头移到左下角" } : {}),
          frame_mm: frameMm,
          frame_hull_mm: frameHullMm,
          actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
          time_estimate: { estimated_seconds: isImage ? 318 : 120 },
        },
      });
    }

    if (p === "/preview") {
      const key = url.searchParams.get("path") || "";
      st.previewFetches.push(key);
      if (key.endsWith(".gcode")) {
        return route.fulfill({ status: 200, headers: corsHeaders, contentType: "text/plain", body: "G21\nG90\nM5 S0\n" });
      }
      if (st.burnPngs.has(key)) {
        return route.fulfill({ status: 200, headers: corsHeaders, contentType: "image/png", body: st.burnPngs.get(key) });
      }
      if (missingSet.has(key) || !st.uploadedOriginals.has(key)) {
        return json("文件不存在", 404);
      }
      return route.fulfill({ status: 200, headers: corsHeaders, contentType: "image/png", body: st.uploadedOriginals.get(key) });
    }

    return json({ ok: true });
  });

  await page.goto(env.fixtureUrl, { waitUntil: "domcontentloaded" });
  await page.locator("#nav-estop").waitFor({ timeout: 15_000 });
  return { context, page, st };
}

/** 采样刻后图当前像素摘要，用于证实换参数后真实刻后预览发生了变化。 */
async function readBurnDigest(page) {
  await page.waitForFunction(() => {
    const img = document.querySelector(".m-make-burn-img");
    return Boolean(img && img.complete && img.naturalWidth > 0);
  });
  return page.evaluate(async () => {
    const img = document.querySelector(".m-make-burn-img");
    const blob = await fetch(img.src).then((r) => r.blob());
    const bmp = await createImageBitmap(blob);
    const canvas = document.createElement("canvas");
    canvas.width = bmp.width;
    canvas.height = bmp.height;
    const ctx = canvas.getContext("2d");
    ctx.drawImage(bmp, 0, 0);
    bmp.close();
    const { data } = ctx.getImageData(0, 0, canvas.width, canvas.height);
    let sumR = 0;
    let sumG = 0;
    let sumB = 0;
    let sumA = 0;
    for (let i = 0; i < data.length; i += 16) {
      sumR += data[i];
      sumG += data[i + 1];
      sumB += data[i + 2];
      sumA += data[i + 3];
    }
    return `${canvas.width}x${canvas.height}:${sumR}:${sumG}:${sumB}:${sumA}`;
  });
}

/** 核对顶栏急停（或唯一补位急停）中心与四角全可点、且不被弹层遮挡。 */
async function assertEstopUncovered(page, label) {
  const res = await page.evaluate(() => {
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
    const sheet = document.querySelector('[data-testid="make-sheet"]')?.getBoundingClientRect() || null;
    const e = estops[0]?.rect || null;
    const overlap = Boolean(sheet && e && sheet.left < e.right && sheet.right > e.left && sheet.top < e.bottom && sheet.bottom > e.top);
    return {
      ids: estops.map((x) => x.id),
      overlap,
      overflowX: document.documentElement.scrollWidth - innerWidth,
      sheetRect: sheet ? { left: sheet.left, top: sheet.top, right: sheet.right, bottom: sheet.bottom, width: sheet.width, height: sheet.height } : null,
    };
  });
  assert.equal(res.ids.length, 1, `${label}：应有且只有一个中心与四角均可点的急停，实际 ${JSON.stringify(res.ids)}`);
  assert.equal(res.overlap, false, `${label}：创作窗口不得盖住顶栏急停`);
  assert.ok(res.overflowX <= 1, `${label}：页面不得横向溢出 (overflowX=${res.overflowX})`);
  return res;
}

function rectsOverlap(a, b) {
  return Boolean(a && b && a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top);
}

const env = await openTestEnv({
  launchOptions: { args: ["--disable-3d-apis"] },
});

try {
  // === 1. 照片拖线对比全套交互（含滑入、拖后方向键、靠边隐标、三档切换、改参数保分界、换图重滑入、仅照片出现） ===
  {
    const { context, page, st } = await mountCompareShell(env, {
      initialTool: "image",
      reducedMotion: "no-preference",
    });
    try {
      // 上传第一张照片
      await page.locator('[data-testid="make-image-file-input"]').setInputFiles({
        name: "sunset.png",
        mimeType: "image/png",
        buffer: LANDSCAPE_ORIG_PNG,
      });
      await page.locator('[data-testid="make-photo-compare"]').waitFor({ state: "visible" });
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();

      // 首次载入应从 94% 滑入并稳定到 50%
      await page.waitForFunction(
        () => document.querySelector('[data-testid="make-photo-compare"]')?.getAttribute("data-compare-x") === "50",
        null,
        { timeout: 4_000 },
      );

      // 原图与刻后预览叠在同一 .m-make-art-box 上且四边对齐
      const align = await page.evaluate(() => {
        const box = document.querySelector('[data-testid="make-photo-compare"]');
        const orig = box?.querySelector(".m-make-orig-img");
        const burn = box?.querySelector(".m-make-burn-img");
        if (!box || !orig || !burn) return null;
        const br = box.getBoundingClientRect();
        const or = orig.getBoundingClientRect();
        const ur = burn.getBoundingClientRect();
        return {
          origDelta: Math.max(Math.abs(or.left - br.left), Math.abs(or.top - br.top), Math.abs(or.right - br.right), Math.abs(or.bottom - br.bottom)),
          burnDelta: Math.max(Math.abs(ur.left - br.left), Math.abs(ur.top - br.top), Math.abs(ur.right - br.right), Math.abs(ur.bottom - br.bottom)),
        };
      });
      assert.ok(align && align.origDelta <= 0.6 && align.burnDelta <= 0.6, `原图与刻后图边缘应对齐，实际 ${JSON.stringify(align)}`);

      // 1) 拖线改变分界到约 25%
      const cmpBox = await page.locator('[data-testid="make-photo-compare"]').boundingBox();
      assert.ok(cmpBox && cmpBox.width > 120, "对比预览区域宽度应充足");
      await page.mouse.move(cmpBox.x + cmpBox.width * 0.5, cmpBox.y + cmpBox.height * 0.5);
      await page.mouse.down();
      await page.mouse.move(cmpBox.x + cmpBox.width * 0.25, cmpBox.y + cmpBox.height * 0.52, { steps: 8 });
      await page.mouse.up();

      const afterDrag = Number(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"));
      assert.ok(afterDrag >= 22 && afterDrag <= 28, `拖到 25% 附近，实际 ${afterDrag}%`);

      // 2) 拖完后焦点仍在滑块上，直接按方向键即可调分界
      const activeTestId = await page.evaluate(() => document.activeElement?.getAttribute?.("data-testid") || "");
      assert.equal(activeTestId, "make-compare-slider", "拖完后焦点不得被抢走");
      const sliderA11y = await page.evaluate(() => {
        const el = document.querySelector('[data-testid="make-compare-slider"]');
        return {
          role: el?.type,
          ariaLabel: el?.getAttribute("aria-label"),
          ariaValueText: el?.getAttribute("aria-valuetext"),
        };
      });
      assert.equal(sliderA11y.role, "range");
      assert.ok(sliderA11y.ariaLabel && sliderA11y.ariaLabel.includes("分界"));
      assert.match(sliderA11y.ariaValueText || "", /原图占 \d+%，刻出来占 \d+%/);

      await page.keyboard.press("ArrowRight");
      await page.keyboard.press("ArrowRight");
      const afterArrow = Number(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"));
      assert.equal(afterArrow, afterDrag + 2, `拖后连按两次右方向键应 +2%，实际 ${afterDrag} -> ${afterArrow}`);

      // 靠左边隐藏“原图”标签，靠右边隐藏“刻出来”标签
      await page.mouse.move(cmpBox.x + cmpBox.width * 0.27, cmpBox.y + cmpBox.height * 0.5);
      await page.mouse.down();
      await page.mouse.move(cmpBox.x + cmpBox.width * 0.08, cmpBox.y + cmpBox.height * 0.5, { steps: 4 });
      await page.mouse.up();
      assert.equal(await page.locator('[data-testid="make-compare-tag-orig"]').evaluate((e) => e.classList.contains("is-hidden")), true);
      assert.equal(await page.locator('[data-testid="make-compare-tag-burn"]').evaluate((e) => e.classList.contains("is-hidden")), false);

      await page.mouse.move(cmpBox.x + cmpBox.width * 0.08, cmpBox.y + cmpBox.height * 0.5);
      await page.mouse.down();
      await page.mouse.move(cmpBox.x + cmpBox.width * 0.92, cmpBox.y + cmpBox.height * 0.5, { steps: 4 });
      await page.mouse.up();
      assert.equal(await page.locator('[data-testid="make-compare-tag-orig"]').evaluate((e) => e.classList.contains("is-hidden")), false);
      assert.equal(await page.locator('[data-testid="make-compare-tag-burn"]').evaluate((e) => e.classList.contains("is-hidden")), true);

      // 3) 三档切换（原图 / 刻出来 / 左右对比）
      const modes = page.locator('[data-testid="make-compare-modes"]');
      await modes.getByRole("radio", { name: "刻出来" }).click();
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), "0");
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-mode"), "burn");

      await modes.getByRole("radio", { name: "原图" }).click();
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), "100");
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-mode"), "photo");

      await modes.getByRole("radio", { name: "左右对比" }).click();
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), "50");
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-mode"), "both");

      // 4) 先拖到 ~36%，再逐项修改参数：刻后预览真实更新，分界保持不变且不重来滑入
      await page.mouse.move(cmpBox.x + cmpBox.width * 0.5, cmpBox.y + cmpBox.height * 0.5);
      await page.mouse.down();
      await page.mouse.move(cmpBox.x + cmpBox.width * 0.36, cmpBox.y + cmpBox.height * 0.5, { steps: 6 });
      await page.mouse.up();
      const lockedSplit = await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x");
      const baseBurn = await readBurnDigest(page);

      // 4a. 精细程度 -> 精细
      const fineReq = page.waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/workflow" && r.postDataJSON()?.action === "preview");
      await page.getByRole("radiogroup", { name: "照片精细程度" }).getByRole("radio", { name: "精细" }).click();
      await (await fineReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      const fineBurn = await readBurnDigest(page);
      assert.notEqual(fineBurn, baseBurn, "切换精细程度后刻后图应真实更新");
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), lockedSplit, "改精细程度不得重置分界");

      // 4b. 黑白反过来
      const negReq = page.waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/workflow" && r.postDataJSON()?.negative === true);
      await page.getByRole("switch", { name: "黑白反过来" }).click();
      await (await negReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      const negBurn = await readBurnDigest(page);
      assert.notEqual(negBurn, fineBurn, "切换黑白反过来后刻后图应真实更新");
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), lockedSplit, "改黑白反过来不得重置分界");

      // 4c. 照片 -> 线稿图标 -> 照片
      const outReq = page.waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/workflow" && r.postDataJSON()?.engraving_mode === "outline");
      await page.getByRole("radiogroup", { name: "图片类型" }).getByRole("radio", { name: "线稿图标" }).click();
      await (await outReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      const outBurn = await readBurnDigest(page);
      assert.notEqual(outBurn, negBurn, "切换线稿图标后刻后图应真实更新");
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), lockedSplit, "改照片/线稿不得重置分界");

      const rasterReq = page.waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/workflow" && r.postDataJSON()?.engraving_mode === "raster");
      await page.getByRole("radiogroup", { name: "图片类型" }).getByRole("radio", { name: "照片" }).click();
      await (await rasterReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();

      // 4d. 换材料（椴木 -> 胡桃木）
      await page.locator('[data-testid="make-row-material"]').click();
      await page.locator('[data-testid="make-picker-material"]').waitFor({ state: "visible" });
      const matReq = page.waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/workflow" && r.postDataJSON()?.material === "胡桃木");
      await page.locator('[data-testid="make-picker-material"]').getByRole("option", { name: /胡桃木/ }).first().click();
      await (await matReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), lockedSplit, "换材料不得重置分界");

      // 4e. 改宽度
      const widthReq = page.waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/api/workflow" && Number(r.postDataJSON()?.width_mm) === 65);
      await page.getByRole("button", { name: "成品宽度：增加" }).click();
      await (await widthReq).response();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), lockedSplit, "改宽度不得重置分界");
      assert.equal(await page.locator('[data-testid="make-origin-crosshair"]').count(), 1, "红十字应保持可见");
      assert.equal(await page.locator('[data-testid="make-open-twin"]').count(), 1, "立体看看应保持可见");

      // 5) 换一张新照片：分界重新滑入并回到 50%
      await page.locator('[data-testid="make-image-file-input"]').setInputFiles({
        name: "sunrise-2.png",
        mimeType: "image/png",
        buffer: LANDSCAPE_ALT_PNG,
      });
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.waitForFunction(
        () => document.querySelector('[data-testid="make-photo-compare"]')?.getAttribute("data-compare-x") === "50",
        null,
        { timeout: 4_000 },
      );

      // 6) 只有刻照片时出现对比；切到写字与打开文件均不显示对比
      await page.evaluate(() => window.__CMP_CTRL__.openTool("text"));
      await page.locator('[data-make-tool="text"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').count(), 0);
      assert.equal(await page.locator('[data-testid="make-compare-modes"]').count(), 0);

      await page.evaluate(() => window.__CMP_CTRL__.openTool("file"));
      await page.locator('[data-make-tool="file"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').count(), 0);
      assert.equal(await page.locator('[data-testid="make-compare-modes"]').count(), 0);

      assert.deepEqual(st.errors, []);
      console.log("PASS 1/6: 拖线、拖后方向键、靠边隐标、三档切换、改参数更新且分界不变、换图重滑入、仅照片显示");
    } finally {
      await context.close();
    }
  }

  // === 2. 减少动态效果直接 50% + 竖图不压住左上切换按钮与右上立体看看 ===
  {
    const { context, page, st } = await mountCompareShell(env, {
      initialTool: "image",
      reducedMotion: "reduce",
      preload: { path: "portrait-lake.png", name: "竖图山湖.png", thumbDataUrl: PORTRAIT_ORIG_DATA_URL, widthMm: 40 },
      portraitPaths: ["portrait-lake.png"],
    });
    try {
      await page.locator('[data-testid="make-photo-compare"]').waitFor({ state: "visible" });
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').getAttribute("data-compare-x"), "50");

      const overlapCheck = await page.evaluate(() => {
        const modes = document.querySelector('[data-testid="make-compare-modes"]')?.getBoundingClientRect();
        const twin = document.querySelector('[data-testid="make-open-twin"]')?.getBoundingClientRect();
        const slab = document.querySelector(".m-make-slab-wrap")?.getBoundingClientRect();
        const cmp = document.querySelector('[data-testid="make-photo-compare"]')?.getBoundingClientRect();
        return { modes, twin, slab, cmp };
      });
      assert.equal(rectsOverlap(overlapCheck.modes, overlapCheck.slab), false, `竖图木板不得压住左上切换按钮: ${JSON.stringify(overlapCheck)}`);
      assert.equal(rectsOverlap(overlapCheck.modes, overlapCheck.cmp), false, "竖图原图不得压住左上切换按钮");
      assert.equal(rectsOverlap(overlapCheck.twin, overlapCheck.slab), false, "竖图木板不得压住右上立体看看按钮");

      if (shotDir) {
        await page.waitForTimeout(100);
        await page.screenshot({ path: path.join(shotDir, "1440x900-portrait-light.png"), animations: "disabled" });
      }
      assert.deepEqual(st.errors, []);
      console.log("PASS 2/6: 减少动态效果直接 50% 且竖图不压住切换按钮与立体看看");
    } finally {
      await context.close();
    }
  }

  // === 3. 历史作品回填：无原图（404）不显示对比且无破图；有原图正常显示对比 ===
  {
    const { context, page, st } = await mountCompareShell(env, {
      initialTool: "image",
      preload: { path: "deleted-old.jpg", name: "已删除旧照片.jpg", widthMm: 60 },
      missingOriginalPaths: ["deleted-old.jpg"],
    });
    try {
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.waitForTimeout(200);
      assert.equal(await page.locator('[data-testid="make-photo-compare"]').count(), 0, "取不到原图时不得显示对比");
      assert.equal(await page.locator('[data-testid="make-compare-modes"]').count(), 0, "取不到原图时不得显示切换条");
      const imgHealth = await page.evaluate(() =>
        [...document.querySelectorAll('[data-testid="make-preview"] img')].map((img) => ({
          alt: img.alt,
          complete: img.complete,
          w: img.naturalWidth,
          h: img.naturalHeight,
        })),
      );
      assert.equal(imgHealth.length, 1, "无原图时只应显示刻后预览图");
      assert.ok(imgHealth[0].complete && imgHealth[0].w > 0 && imgHealth[0].h > 0, "刻后预览图应完整显示无破图");

      // 再回填一条后端能经 /preview 取到原图的历史作品：对比应自动出现
      await page.evaluate(() => window.__CMP_CTRL__.recallPhoto({ path: "history-lake.png", name: "历史山湖.png", widthMm: 60 }));
      await page.locator('[data-testid="make-photo-compare"]').waitFor({ state: "visible" });
      assert.equal(await page.locator('[data-testid="make-compare-modes"]').count(), 1, "历史作品能取到原图时应显示对比");
      assert.ok(st.previewFetches.includes("history-lake.png"), "无本地缩略图时应经 /preview 读取原图");
      assert.deepEqual(st.errors, []);
      console.log("PASS 3/6: 历史回填缺原图只显刻后预览无破图，有原图自动显示对比");
    } finally {
      await context.close();
    }
  }

  // === 4. 大窗口尺寸、1440×900 三种工具右栏免滚、顶栏急停不被盖住 + 960×640 矮窗自滚且底栏可见 ===
  for (const theme of ["light", "dark"]) {
    const { context, page, st } = await mountCompareShell(env, {
      theme,
      viewport: { width: 1440, height: 900 },
      initialTool: "image",
      preload: { path: "history-lake.png", name: "山湖日落.png", thumbDataUrl: LANDSCAPE_ORIG_DATA_URL, widthMm: 60 },
    });
    try {
      await page.locator('[data-testid="make-photo-compare"]').waitFor({ state: "visible" });
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.waitForTimeout(120);

      const estopCheck = await assertEstopUncovered(page, `1440×900 ${theme} 照片窗口`);
      const s = estopCheck.sheetRect;
      assert.ok(Math.abs(s.left - 36) <= 2, `1440×900 左边距应约 36px，实际 ${s.left}`);
      assert.ok(Math.abs(1440 - s.right - 36) <= 2, `1440×900 右边距应约 36px，实际 ${1440 - s.right}`);
      assert.ok(s.top >= 72, `1440×900 上边距应约 74px 不盖急停，实际 ${s.top}`);
      assert.ok(Math.abs(900 - s.bottom - 22) <= 2, `1440×900 下边距应约 22px，实际 ${900 - s.bottom}`);

      // 检查 3 种工具（照片 / 写字描边+填实 / 文件）在 1440×900 下右栏都不需要滚、底栏操作可见
      const checkDesktopFit = async (label) => {
        const metrics = await page.evaluate(() => {
          const pv = document.querySelector(".m-make-pv")?.getBoundingClientRect();
          const form = document.querySelector(".m-make-form");
          const formRect = form?.getBoundingClientRect();
          const frameBtn = document.querySelector('[data-testid="make-framing-btn"]')?.getBoundingClientRect();
          const priBtn = document.querySelector('[data-testid="make-primary-btn"]')?.getBoundingClientRect();
          return {
            pvW: pv?.width || 0,
            formW: formRect?.width || 0,
            scrollDelta: form ? form.scrollHeight - form.clientHeight : 999,
            priInView: Boolean(priBtn && priBtn.bottom <= innerHeight && priBtn.top >= 0),
            frameInView: !frameBtn || (frameBtn.bottom <= innerHeight && frameBtn.top >= 0),
          };
        });
        assert.ok(metrics.pvW > 800, `${label} 左预览应铺满剩余宽度，实际 ${metrics.pvW}`);
        assert.ok(Math.abs(metrics.formW - 412) <= 4, `${label} 右栏宽度应约 412px，实际 ${metrics.formW}`);
        assert.ok(metrics.scrollDelta <= 1, `${label} 1440×900 下右栏不应需要滚动，超出 ${metrics.scrollDelta}px`);
        assert.equal(metrics.priInView, true, `${label} 底部主按钮应可见`);
        assert.equal(metrics.frameInView, true, `${label} 底部走边框按钮应可见`);
      };

      await checkDesktopFit(`1440×900 ${theme} 刻照片`);
      if (shotDir) {
        await page.screenshot({ path: path.join(shotDir, `1440x900-photo-${theme}.png`), animations: "disabled" });
      }

      // 切到写字（描边 + 填实展开精细程度行）
      await page.evaluate(() => window.__CMP_CTRL__.openTool("text"));
      await page.locator('[data-make-tool="text"]').waitFor();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await checkDesktopFit(`1440×900 ${theme} 写字-描边`);
      if (shotDir) {
        await page.screenshot({ path: path.join(shotDir, `1440x900-text-${theme}.png`), animations: "disabled" });
      }
      await page.getByRole("radiogroup", { name: "文字样式" }).getByRole("radio", { name: "填实" }).click();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await checkDesktopFit(`1440×900 ${theme} 写字-填实`);

      // 切到打开文件（载入 G-code 显示完整设置组）
      await page.evaluate(() => {
        window.__CMP_CTRL__.loadGcode("part.gcode", "木牌.gcode");
        window.__CMP_CTRL__.openTool("file");
      });
      await page.locator('[data-make-tool="file"]').waitFor();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await checkDesktopFit(`1440×900 ${theme} 打开文件`);
      if (shotDir && theme === "light") {
        await page.screenshot({ path: path.join(shotDir, "1440x900-file-light.png"), animations: "disabled" });
      }
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }

    // 960×640 矮宽桌面窗：允许右栏自己滚，底部走边框与开刻按钮始终可见，急停不被盖
    const shortRun = await mountCompareShell(env, {
      theme,
      viewport: { width: 960, height: 640 },
      initialTool: "image",
      preload: { path: "history-lake.png", name: "山湖日落.png", thumbDataUrl: LANDSCAPE_ORIG_DATA_URL, widthMm: 60 },
    });
    try {
      await shortRun.page.locator('[data-testid="make-photo-compare"]').waitFor({ state: "visible" });
      await shortRun.page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await shortRun.page.waitForTimeout(120);
      await assertEstopUncovered(shortRun.page, `960×640 ${theme} 照片窗口`);
      const shortMetrics = await shortRun.page.evaluate(() => {
        const form = document.querySelector(".m-make-form");
        const pri = document.querySelector('[data-testid="make-primary-btn"]')?.getBoundingClientRect();
        const frame = document.querySelector('[data-testid="make-framing-btn"]')?.getBoundingClientRect();
        return {
          overflowY: form ? window.getComputedStyle(form).overflowY : "",
          canScroll: Boolean(form && form.scrollHeight > form.clientHeight),
          priVisible: Boolean(pri && pri.bottom <= innerHeight && pri.top >= 0),
          frameVisible: Boolean(frame && frame.bottom <= innerHeight && frame.top >= 0),
        };
      });
      assert.equal(shortMetrics.overflowY, "auto", "矮窗右栏应支持内部滚动");
      assert.equal(shortMetrics.canScroll, true, "960×640 下照片右栏应允许内部滚动");
      assert.equal(shortMetrics.priVisible, true, "960×640 底部开始雕刻按钮必须始终可见");
      assert.equal(shortMetrics.frameVisible, true, "960×640 底部走边框按钮必须始终可见");
      if (shotDir) {
        await shortRun.page.screenshot({ path: path.join(shotDir, `960x640-photo-${theme}.png`), animations: "disabled" });
      }
      assert.deepEqual(shortRun.st.errors, []);
    } finally {
      await shortRun.context.close();
    }
  }
  console.log("PASS 4/6: 1440×900 大窗口三工具免滚、顶栏急停不遮挡、960×640 矮窗自滚且底栏可见");

  // === 5. 手机 390×844（浅色 & 深色）：单列不放大、对比可拖不滚页、图面保留滚页、竖图不压按钮 ===
  for (const theme of ["light", "dark"]) {
    const { context, page, st } = await mountCompareShell(env, {
      theme,
      phone: true,
      viewport: { width: 390, height: 844 },
      initialTool: "image",
      preload: { path: "history-lake.png", name: "山湖日落.png", thumbDataUrl: LANDSCAPE_ORIG_DATA_URL, widthMm: 60 },
    });
    try {
      await page.locator('[data-testid="make-photo-compare"]').waitFor({ state: "visible" });
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      await page.waitForTimeout(120);
      await assertEstopUncovered(page, `390×844 手机 ${theme}`);

      const phoneCheck = await page.evaluate(() => {
        const cols = document.querySelector(".m-make-cols");
        const cmp = document.querySelector('[data-testid="make-photo-compare"]');
        const handle = document.querySelector('[data-testid="make-compare-handle"]');
        const modes = document.querySelector('[data-testid="make-compare-modes"]')?.getBoundingClientRect();
        const twin = document.querySelector('[data-testid="make-open-twin"]')?.getBoundingClientRect();
        const slab = document.querySelector(".m-make-slab-wrap")?.getBoundingClientRect();
        return {
          colsDisplay: cols ? window.getComputedStyle(cols).display : "",
          colsDir: cols ? window.getComputedStyle(cols).flexDirection : "",
          cmpTouchAction: cmp ? window.getComputedStyle(cmp).touchAction : "",
          handleTouchAction: handle ? window.getComputedStyle(handle).touchAction : "",
          modes,
          twin,
          slab,
        };
      });
      assert.equal(phoneCheck.colsDisplay, "flex", "手机端应保持单列布局");
      assert.equal(phoneCheck.colsDir, "column", "手机端应保持纵向单列");
      assert.equal(phoneCheck.cmpTouchAction, "pan-y", "手机端图面应允许上下滑页（touch-action: pan-y）");
      assert.equal(phoneCheck.handleTouchAction, "none", "手机端圆钮/分界线应设 touch-action: none 防拖线时页面跟着滚");
      assert.equal(rectsOverlap(phoneCheck.modes, phoneCheck.slab), false, "手机端木板不得压住切换按钮");
      assert.equal(rectsOverlap(phoneCheck.modes, phoneCheck.twin), false, "手机端切换按钮不得压住立体看看");

      // 在圆钮上模拟触屏横向拖拽 -> 分界更新且滚页位置不变
      const dragResult = await page.evaluate(async () => {
        const nextFrame = () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        const cols = document.querySelector(".m-make-cols");
        const cmp = document.querySelector('[data-testid="make-photo-compare"]');
        const handle = document.querySelector('[data-testid="make-compare-handle"]');
        const r = cmp.getBoundingClientRect();
        const startScroll = cols.scrollTop;
        handle.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 11, pointerType: "touch", clientX: r.left + r.width * 0.5, clientY: r.top + r.height * 0.5 }));
        await nextFrame();
        cmp.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, cancelable: true, pointerId: 11, pointerType: "touch", clientX: r.left + r.width * 0.28, clientY: r.top + r.height * 0.5 }));
        await nextFrame();
        cmp.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, pointerId: 11, pointerType: "touch", clientX: r.left + r.width * 0.28, clientY: r.top + r.height * 0.5 }));
        await nextFrame();
        const afterHandle = Number(cmp.getAttribute("data-compare-x"));

        // 在图面非圆钮区触发触屏滑动 -> 不劫持分界
        cmp.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 12, pointerType: "touch", clientX: r.left + r.width * 0.85, clientY: r.top + r.height * 0.2 }));
        await nextFrame();
        cmp.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, cancelable: true, pointerId: 12, pointerType: "touch", clientX: r.left + r.width * 0.85, clientY: r.top + r.height * 0.8 }));
        await nextFrame();
        cmp.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, pointerId: 12, pointerType: "touch", clientX: r.left + r.width * 0.85, clientY: r.top + r.height * 0.8 }));
        await nextFrame();
        const afterBodyTouch = Number(cmp.getAttribute("data-compare-x"));

        return { afterHandle, afterBodyTouch, scrollMoved: cols.scrollTop !== startScroll };
      });
      assert.ok(dragResult.afterHandle >= 24 && dragResult.afterHandle <= 32, `手机拖圆钮应改分界至 ~28%，实际 ${dragResult.afterHandle}%`);
      assert.equal(dragResult.afterBodyTouch, dragResult.afterHandle, "手机在图面空白处触屏滑动不得误改分界");
      assert.equal(dragResult.scrollMoved, false, "手机拖线期间页面不跟着滚");

      if (shotDir) {
        await page.locator('[data-testid="make-compare-modes"]').getByRole("radio", { name: "刻出来" }).click();
        await page.locator('[data-testid="make-compare-modes"]').getByRole("radio", { name: "左右对比" }).click();
        await page.waitForTimeout(80);
        await page.screenshot({ path: path.join(shotDir, `390x844-photo-${theme}.png`), animations: "disabled" });
      }
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }
  console.log("PASS 5/6: 手机 390×844 单列布局、触屏拖线与图面滚页隔离、浅色深色正常");

  // === 6. incomingFile 约定接口：同一 seq 只载入一次（含重渲染与关闭重开），绝不自动开刻或走边框 ===
  {
    const { context, page, st } = await mountCompareShell(env, {
      initialTool: "image",
      initialOpen: true,
    });
    try {
      await page.evaluate(
        (bytes) => window.__CMP_CTRL__.sendIncoming({ seq: 1, name: "dropped-1.png", mode: "image", bytes }),
        [...LANDSCAPE_ORIG_PNG],
      );
      await page.locator('[data-testid="make-photo-compare"]').waitFor({ state: "visible" });
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(st.uploads.length, 1, "首次传入 seq=1 应载入一次");
      assert.equal(st.uploads[0].name, "dropped-1.png");

      // 强制重渲染：同一 seq 不重复处理
      await page.evaluate(() => window.__CMP_CTRL__.forceRerender());
      await page.waitForTimeout(120);
      assert.equal(st.uploads.length, 1, "重渲染后同一 seq=1 不得重复载入");

      // 关闭弹层再重新打开（incomingFile 仍为 seq=1）：绝不重复载入
      await page.evaluate(() => window.__CMP_CTRL__.setOpen(false));
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });
      await page.evaluate(() => window.__CMP_CTRL__.setOpen(true));
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "visible" });
      await page.waitForTimeout(150);
      assert.equal(st.uploads.length, 1, "弹层关闭重开后同一 seq=1 不得重复载入");

      // 传入新 seq=2：正常载入新文件
      await page.evaluate(
        (bytes) => window.__CMP_CTRL__.sendIncoming({ seq: 2, name: "dropped-2.png", mode: "image", bytes }),
        [...LANDSCAPE_ALT_PNG],
      );
      await page.waitForFunction(() => document.body.innerText.includes("dropped-2.png"), null, { timeout: 5_000 });
      assert.equal(st.uploads.length, 2, "新 seq=2 应正常载入");
      assert.equal(st.uploads[1].name, "dropped-2.png");

      // 绝不自动开刻或走边框
      const unsafePosts = st.posts.filter((x) => x.path === "/api/device/framing" || x.body?.action === "confirm_send");
      assert.equal(unsafePosts.length, 0, "incomingFile 载入文件绝不得触发开刻或走边框");
      assert.deepEqual(st.errors, []);
      console.log("PASS 6/6: incomingFile 同一 seq 仅处理一次（含重开）、新 seq 正常载入、零自动运动");
    } finally {
      await context.close();
    }
  }

  if (shotDir) {
    console.log(`V8_MAKE_SHOTS_SAVED_TO=${shotDir}`);
  }
  console.log("MAKE_PHOTO_COMPARE_BROWSER_TEST=PASS");
} finally {
  await env.close();
}

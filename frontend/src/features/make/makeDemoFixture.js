/**
 * 开发样张页专用假后端夹具（仅 dev 样张页挂载，绝不触碰真实 127.0.0.1:9666 后端或真实设备）。
 * 拦截 `/api/*` 与 `/preview*` 请求，按真实协议返回材料库、推荐参数、草稿预览、走边框、开刻发送与急停响应。
 */

const MATERIALS = [
  { name: "椴木", thicknesses: [3, 5], surface: false },
  { name: "胡桃木", thicknesses: [3, 5], surface: false },
  { name: "皮革", thicknesses: [1.5, 2], surface: false },
  { name: "亚克力", thicknesses: [3], surface: false },
  { name: "阳极氧化铝", thicknesses: [], surface: true },
];

const RECS = {
  椴木: { power: 420, feed: 1800, passes: 1, pixel: 0.1, source: { kind: "machine", machine_name: "FluidNC 雕刻机" } },
  胡桃木: { power: 520, feed: 1500, passes: 1, pixel: 0.1, source: { kind: "library" } },
  皮革: { power: 350, feed: 2000, passes: 1, pixel: 0.1, source: { kind: "library" } },
  亚克力: { power: 600, feed: 1200, passes: 1, pixel: 0.1, source: { kind: "library" } },
  阳极氧化铝: { power: 800, feed: 900, passes: 1, pixel: 0.08, source: { kind: "library" } },
};

const DEMO_GCODE = [
  "G21",
  "G90",
  "G92 X0 Y0 Z0",
  "M4 S0",
  "G0 X-18 Y-6",
  "G1 X18 Y-6 S420 F1800",
  "G1 X18 Y6",
  "G1 X-18 Y6",
  "G1 X-18 Y-6",
  "M5 S0",
  "G0 X0 Y0",
  "M2",
].join("\n");

function escapeXml(text) {
  return String(text ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function buildTextPreviewSvg(body) {
  const lines = String(body.text || "MOSS")
    .split("\n")
    .filter((l) => l.trim())
    .slice(0, 3);
  const size = Number(body.font_size_mm) || 12;
  const fillMode = body.text_fill || "outline";
  const isFill = fillMode === "fill" || fillMode === "hatch";
  const maxChars = Math.max(1, ...lines.map((l) => Array.from(l).length));
  const w = Math.max(24, Math.round(maxChars * size * 0.92));
  const h = Math.max(14, Math.round(lines.length * size * 1.35));
  const bw = Number(body.width_mm) > 0 ? Number(body.width_mm) : w + 16;
  const bh = Number(body.height_mm) > 0 ? Number(body.height_mm) : h + 14;
  const viewW = Math.max(bw, w + 16);
  const viewH = Math.max(bh, h + 14);
  const borderShape = body.border?.shape;
  const borderDouble = body.border?.style === "double";

  const borderSvg = (() => {
    if (!borderShape) return "";
    const rw = viewW - 6;
    const rh = viewH - 6;
    const drawShape = (inset) => {
      const sw = Math.max(4, rw - inset * 2);
      const sh = Math.max(4, rh - inset * 2);
      if (borderShape === "circle") {
        const r = Math.min(sw, sh) / 2;
        return `<circle cx="0" cy="0" r="${r}" fill="none" stroke="#2c1608" stroke-width="0.7" />`;
      }
      if (borderShape === "ellipse") {
        return `<ellipse cx="0" cy="0" rx="${sw / 2}" ry="${sh / 2}" fill="none" stroke="#2c1608" stroke-width="0.7" />`;
      }
      const rx = borderShape === "rounded" ? Math.min(sw, sh) * 0.14 : 0;
      return `<rect x="${-sw / 2}" y="${-sh / 2}" width="${sw}" height="${sh}" rx="${rx}" fill="none" stroke="#2c1608" stroke-width="0.7" />`;
    };
    return drawShape(0) + (borderDouble ? drawShape(2.2) : "");
  })();

  const lh = size * 1.28;
  const y0 = -((lines.length - 1) * lh) / 2;
  const textEls = lines
    .map((line, i) => {
      const attrs = isFill
        ? `fill="#2c1608" stroke="none"`
        : `fill="none" stroke="#2c1608" stroke-width="${Math.max(0.55, size * 0.055).toFixed(2)}" stroke-linejoin="round"`;
      return `<text x="0" y="${(y0 + i * lh).toFixed(2)}" text-anchor="middle" dominant-baseline="central" font-size="${(size * 1.05).toFixed(2)}" font-weight="600" letter-spacing="0.06em" font-family="-apple-system,'PingFang SC','Microsoft YaHei',sans-serif" ${attrs}>${escapeXml(line)}</text>`;
    })
    .join("");

  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${(-viewW / 2).toFixed(1)} ${(-viewH / 2).toFixed(1)} ${viewW.toFixed(1)} ${viewH.toFixed(1)}" width="640" height="${Math.round((640 * viewH) / viewW)}"><rect x="${(-viewW / 2).toFixed(1)}" y="${(-viewH / 2).toFixed(1)}" width="${viewW.toFixed(1)}" height="${viewH.toFixed(1)}" fill="#ffffff"/>${borderSvg}${textEls}</svg>`;
}

function buildDemoOriginalPhotoSvg() {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 180" width="600" height="450">
    <defs>
      <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">
        <stop offset="0%" stop-color="#3c6ea8"/>
        <stop offset="68%" stop-color="#f2b279"/>
        <stop offset="100%" stop-color="#f8d8a8"/>
      </linearGradient>
      <linearGradient id="lake" x1="0" y1="0" x2="0" y2="1">
        <stop offset="0%" stop-color="#5d86b2"/>
        <stop offset="100%" stop-color="#2c496b"/>
      </linearGradient>
    </defs>
    <rect width="240" height="132" fill="url(#sky)"/>
    <rect y="132" width="240" height="48" fill="url(#lake)"/>
    <circle cx="192" cy="40" r="12" fill="#ffe9b0"/>
    <path d="M12 132 L64 62 L96 98 L138 38 L184 96 L206 72 L228 132 Z" fill="#415268"/>
    <path d="M138 38 L152 68 L136 60 L122 72 Z" fill="#f4f6fa"/>
    <path d="M64 62 L76 84 L62 78 L50 86 Z" fill="#eef2f8"/>
    <path d="M16 144 Q72 136 120 144 T224 142" fill="none" stroke="#f3d2a4" stroke-width="2" opacity="0.72"/>
    <path d="M24 156 Q88 148 140 156 T218 154" fill="none" stroke="#c7d8ea" stroke-width="1.5" opacity="0.55"/>
  </svg>`;
}

function buildPhotoPreviewSvg(body) {
  const neg = Boolean(body.negative);
  const outline = body.engraving_mode === "outline";
  const bg = neg ? "#221208" : "#ffffff";
  const fg = neg ? "#ffffff" : "#2c1608";
  const mid = neg ? "#cbb89f" : "#6c4221";
  const strokeOnly = outline
    ? `fill="none" stroke="${fg}" stroke-width="1.6"`
    : `fill="${fg}" opacity="0.88"`;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 180" width="600" height="450">
    <rect width="240" height="180" fill="${bg}"/>
    <rect x="3" y="3" width="234" height="174" rx="4" fill="none" stroke="${fg}" stroke-width="1" opacity="0.35"/>
    <path d="M12 132 L64 62 L96 98 L138 38 L184 96 L206 72 L228 132 Z" ${strokeOnly}/>
    ${outline ? "" : `<path d="M138 38 L152 68 L136 60 L122 72 Z" fill="${bg}" opacity="0.72"/><path d="M64 62 L76 84 L62 78 L50 86 Z" fill="${bg}" opacity="0.65"/>`}
    <path d="M16 144 Q72 136 120 144 T224 142" fill="none" stroke="${mid}" stroke-width="2.2" opacity="0.6"/>
    <path d="M24 156 Q88 148 140 156 T218 154" fill="none" stroke="${mid}" stroke-width="1.6" opacity="0.45"/>
    <circle cx="192" cy="40" r="11" fill="none" stroke="${mid}" stroke-width="2" opacity="0.7"/>
  </svg>`;
}

function buildGcodePreviewSvg() {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-55 -35 110 70" width="600" height="380">
    <rect x="-55" y="-35" width="110" height="70" fill="#ffffff"/>
    <polygon points="0,-24 21,-12 21,12 0,24 -21,12 -21,-12" fill="none" stroke="#2c1608" stroke-width="1.4"/>
    <polygon points="0,-16 14,-8 14,8 0,16 -14,8 -14,-8" fill="none" stroke="#2c1608" stroke-width="1.0" opacity="0.7"/>
    <circle cx="0" cy="0" r="6" fill="none" stroke="#2c1608" stroke-width="1.1"/>
    <path d="M-38 14 L-21 12 M21 -12 L38 -14" fill="none" stroke="#167934" stroke-width="0.9" stroke-dasharray="2.5 2"/>
  </svg>`;
}

function makeSha(seed) {
  let h = 0;
  const s = String(seed || "");
  for (let i = 0; i < s.length; i += 1) {
    h = (Math.imul(31, h) + s.charCodeAt(i)) >>> 0;
  }
  return h.toString(16).padStart(8, "0").repeat(8);
}

function waitWithSignal(ms, signal) {
  if (!(ms > 0)) return Promise.resolve();
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      const err = new Error("Aborted");
      err.name = "AbortError";
      reject(err);
      return;
    }
    const timer = setTimeout(() => {
      signal?.removeEventListener?.("abort", onAbort);
      resolve();
    }, ms);
    const onAbort = () => {
      clearTimeout(timer);
      const err = new Error("Aborted");
      err.name = "AbortError";
      reject(err);
    };
    signal?.addEventListener?.("abort", onAbort, { once: true });
  });
}

function jsonResponse(result, status = 200, extra = {}) {
  return new Response(JSON.stringify({ success: status < 400, result, ...extra }), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

/**
 * 安装样张页隔离的假后端 fetch 拦截器，返回还原函数与记录器。
 */
export function installMakeDemoFetch(configRef) {
  const origFetch = globalThis.fetch;
  const previewSvgs = new Map();
  let seq = 0;
  const log = { posts: [], estops: [] };

  const wrapped = async (input, init = {}) => {
    const rawUrl = typeof input === "string" ? input : input?.url || "";
    let parsed;
    try {
      parsed = new URL(rawUrl, globalThis.location?.origin || "http://127.0.0.1");
    } catch {
      return origFetch(input, init);
    }
    const p = parsed.pathname;
    if (!/^\/(api|v1|preview)(\/|$)/.test(p)) {
      return origFetch(input, init);
    }

    const cfg = configRef.current || {};
    const method = String(init.method || "GET").toUpperCase();
    let body = {};
    if (typeof init.body === "string") {
      try {
        body = JSON.parse(init.body);
      } catch {
        body = {};
      }
    }
    if (method !== "GET") {
      log.posts.push({ path: p, body });
    }

    if (p === "/api/ui/material-options") {
      return jsonResponse({ power_scale: 1000, materials: MATERIALS });
    }
    if (p === "/api/ui/runtime-config") {
      return jsonResponse({ connection: { network: { default_host: "192.0.2.10" } } });
    }
    if (p === "/api/system/info") {
      return jsonResponse({
        version: "0.6.0-demo",
        can_edit_operator_settings: true,
        can_write_reference_data: true,
        laser_engrave_route: "vector",
        laser_text_origin: "center",
        laser_framing_shape: "box",
        laser_connected: Boolean(cfg.connected),
        laser_connected_target_key: cfg.connected ? "network:192.0.2.10:23" : null,
      });
    }
    if (p === "/api/machines") {
      return jsonResponse({
        machines: [{ machine_id: "m-demo", display_name: "FluidNC 雕刻机", target: "192.0.2.10:23" }],
      });
    }
    if (p === "/api/text-origin") {
      return jsonResponse({ origin: body.origin || "center" });
    }
    if (p === "/api/engrave-route") {
      return jsonResponse({ route: body.route || "vector" });
    }
    if (p === "/api/ui/material-recommendation") {
      const mat = parsed.searchParams.get("material") || "椴木";
      const rec = RECS[mat] || RECS["椴木"];
      return jsonResponse({
        laser_max_power: rec.power,
        feed_rate: rec.feed,
        passes: rec.passes,
        pixel_size_mm: rec.pixel,
        param_source: rec.source,
        midtone_gamma: mat === "椴木" ? 1.15 : null,
      });
    }
    if (p === "/api/upload/raw" || p === "/api/upload") {
      const name = decodeURIComponent(init.headers?.["X-Upload-Filename"] || body.filename || "demo.bin");
      return jsonResponse({ file_path: `uploads/${name}`, preview_url: "" });
    }

    // 预览生成（文字 / 图片 / G-code）
    if (p === "/api/text-task/generate" || (p === "/api/workflow" && body.action === "preview")) {
      const delay = Number(cfg.previewDelayMs) >= 0 ? Number(cfg.previewDelayMs) : 60;
      await waitWithSignal(delay, init.signal);
      if (cfg.previewFail) {
        return jsonResponse("字体排版超出木牌范围，请调小字高后重试", 400);
      }
      seq += 1;
      const isImage = body.source_type === "image";
      const isGcode = body.source_type === "gcode";
      if (isGcode && body.origin === "center") {
        return jsonResponse("上传的 G-code 刀路起点由文件本身决定，不支持改为中心起刻", 400);
      }
      const wfId = `wf-demo-${seq}`;
      const imgKey = `${wfId}.svg`;
      const svg = isGcode
        ? buildGcodePreviewSvg()
        : isImage
          ? buildPhotoPreviewSvg(body)
          : buildTextPreviewSvg(body);
      previewSvgs.set(imgKey, svg);

      const mat = body.material || "椴木";
      const rec = RECS[mat] || RECS["椴木"];
      const powerScale = 1000;
      const power = body.manual_params?.power_percent ? body.manual_params.power_percent * 10 : rec.power;
      const feed = body.manual_params?.feed_rate || rec.feed;
      const passes = body.manual_params?.passes || rec.passes;
      const sha = cfg.forceRepeatSha
        ? "b".repeat(64)
        : makeSha(`${wfId}:${body.text || body.image_file || body.gcode_file}:${mat}`);

      let widthMm = 36;
      let heightMm = 12;
      if (isImage) {
        widthMm = Number(body.width_mm) || 60;
        heightMm = Number(body.height_mm) || Math.round(widthMm * 0.75);
      } else if (isGcode) {
        widthMm = 54;
        heightMm = 36;
      } else {
        const lines = String(body.text || "MOSS").split("\n").filter((l) => l.trim());
        const fontSize = Number(body.font_size_mm) || 12;
        const maxLen = Math.max(1, ...lines.map((l) => Array.from(l).length));
        widthMm = Math.round(maxLen * fontSize * 0.85);
        heightMm = Math.round(lines.length * fontSize * 1.15);
      }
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
      const originNote = isGcode
        ? ""
        : isImage
          ? origin === "center"
            ? "开刻前把激光头移到图片中心"
            : "开刻前把激光头移到图片左下角"
          : origin === "lower_left"
            ? "开刻前把激光头移到左下角"
            : "开刻前把激光头移到木牌中心";

      return jsonResponse({
        workflow_id: wfId,
        status: "preview_ready",
        draft: Boolean(body.draft),
        source_type: isGcode ? "gcode" : isImage ? "image" : "text",
        input: body,
        confirmation_snapshot: { gcode_sha256: sha, material: mat, thickness_mm: Number(body.thickness_mm) || 3 },
        artifacts: {
          gcode_file: `${wfId}.gcode`,
          gcode_sha256: sha,
          gcode_lines: 180,
          image_file: imgKey,
          material: mat,
          thickness_mm: Number(body.thickness_mm) || 3,
          width_mm: widthMm,
          height_mm: heightMm,
          ...(body.width_mm && body.border ? { board_width_mm: Number(body.width_mm), board_height_mm: Number(body.height_mm) || Number(body.width_mm) } : {}),
          ...(isImage ? { engraving_mode: isOutlineImg ? "outline" : "raster" } : {}),
          ...(isImage && !isOutlineImg
            ? {
                scan_options: {
                  overscan_mm: overscanMm,
                  overscan_auto: true,
                  bidirectional: true,
                  scan_offset_mm: 0,
                  from_material: false,
                },
              }
            : {}),
          ...(origin ? { origin, origin_note: originNote } : {}),
          frame_mm: isGcode
            ? null
            : origin === "center"
              ? { min_x: -widthMm / 2, max_x: widthMm / 2, min_y: -heightMm / 2, max_y: heightMm / 2 }
              : { min_x: 0, max_x: widthMm + 2 * overscanMm, min_y: 0, max_y: heightMm },
          frame_hull_mm: isGcode
            ? null
            : origin === "center"
              ? [
                  [-widthMm / 2, -heightMm / 2],
                  [widthMm / 2, -heightMm / 2],
                  [widthMm / 2, heightMm / 2],
                  [-widthMm / 2, heightMm / 2],
                ]
              : [
                  [overscanMm, 0],
                  [overscanMm + widthMm, 0],
                  [overscanMm + widthMm, heightMm],
                  [overscanMm, heightMm],
                ],
          ...(isGcode
            ? {}
            : {
                actual_params: { laser_max_power: power, power_scale: powerScale, feed_rate: feed, passes },
                param_source: body.manual_params ? null : rec.source,
                ...(body.border_cut
                  ? { border_cut_params: { laser_max_power: 850, power_scale: 1000, feed_rate: 360, passes: 2 } }
                  : {}),
              }),
          time_estimate: {
            estimated_seconds: isImage ? 1511 : 164,
            estimated_minutes: isImage ? 25.2 : 2.7,
          },
        },
      });
    }

    if (p === "/api/workflow" && body.action === "confirm_send") {
      return jsonResponse({
        workflow_id: body.workflow_id,
        status: "sending",
        send_result: {
          success: true,
          running: true,
          target: "192.0.2.10:23",
          lines_sent: 12,
          total_lines: 180,
          phase: "streaming",
        },
      });
    }

    if (p === "/api/workflow" && body.action === "status") {
      return jsonResponse({
        workflow_id: body.workflow_id,
        status: "sending",
        send_result: {
          running: true,
          target: "192.0.2.10:23",
          lines_sent: 48,
          total_lines: 180,
          phase: "streaming",
        },
      });
    }

    if (p === "/api/device/framing") {
      await waitWithSignal(120, init.signal);
      return jsonResponse({ ok: true, dry_run: false });
    }

    if (p === "/api/safe-action" && body.action === "emergency_stop") {
      log.estops.push(body);
      const message = "急停 0x18 已写出到 192.0.2.10:23";
      return jsonResponse(message, 200, { targets: [{ target: "192.0.2.10:23", sent: true, message }] });
    }

    if (p === "/preview") {
      const key = parsed.searchParams.get("path") || "";
      if (key.endsWith(".gcode")) {
        return new Response(DEMO_GCODE, { status: 200, headers: { "Content-Type": "text/plain;charset=utf-8" } });
      }
      if (key === "uploads/demo-snow.jpg") {
        return new Response(buildDemoOriginalPhotoSvg(), { status: 200, headers: { "Content-Type": "image/svg+xml" } });
      }
      const svg = previewSvgs.get(key);
      if (!svg) {
        return jsonResponse("文件不存在", 404);
      }
      return new Response(svg, { status: 200, headers: { "Content-Type": "image/svg+xml" } });
    }

    return jsonResponse({ ok: true });
  };

  globalThis.fetch = wrapped;
  return {
    log,
    restore: () => {
      if (globalThis.fetch === wrapped) {
        globalThis.fetch = origFetch;
      }
    },
  };
}

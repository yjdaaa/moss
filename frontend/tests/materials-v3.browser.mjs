// 新版材料、试刻与让它刻得更准（MaterialsPage / MaterialDetailPage / TestBurnSheet / FineCalibrationPage）浏览器端到端回归：
// 1. 读库失败停用新建、导入、保存并给重试；重试后展示真实小样图、厚度与三种真实来源；
// 2. 搜索、借用相近材料（过安全校验且标明“没试过”）、导入差异确认后再写；
// 3. 材料详情四行、改参数连机器时「存给谁用」不预选、不选禁用保存、无改名、删除先确认；
// 4. 试刻四步：先生成真尺寸/真时间弹完整确认框（目标设备/尺寸/功率速度/预计时间/风险/空跑/护目镜）、
//    确认期按急停拦截、关弹层重开接上正在刻的任务、急停不退回第一步、格子方向与实物一致且编号不变、
//    拍照读卡上传带 purpose=card、诚实只列实际更新项、“更多”高级能力与历史卡；
// 5. 让它刻得更准：按毛病找、来回对齐量数填偏移表、两头黑点过扫描、切缝补偿写明“会切穿材料”并量边长、手工填偏移与加速度；
// 6. 全弹层急停中心与四角全可点、电脑/手机无横向溢出；设 MOSS_MAT_SHOT_DIR 时输出全套深浅×电脑/手机截图。
// Run: node tests/materials-v3.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { openTestEnv, trackApiRequests } from "./_harness.mjs";

const ANDROID_UA =
  "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

const shotDir = process.env.MOSS_MAT_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

// 1x1 有效 PNG，用于假摆正图与上传读卡照片
const TINY_PNG_BYTES = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
  "base64",
);

function buildInitialMaterials() {
  return {
    椴木: {
      aliases: ["木牌", "basswood"],
      thicknesses: {
        3: {
          engrave: {
            raster: {
              laser_min_power: 10,
              laser_max_power: 500,
              feed_rate: 1800,
              travel_rate: 3600,
              passes: 1,
              pixel_size_mm: 0.1,
              threshold: -1,
              title: "木牌常用",
              notes: "浅色木纹",
            },
            outline: {
              laser_min_power: 0,
              laser_max_power: 420,
              feed_rate: 1800,
              travel_rate: 3000,
              passes: 1,
              pixel_size_mm: 0.1,
              threshold: -1,
              notes: "",
            },
          },
          cut: {
            laser_min_power: 0,
            laser_max_power: 850,
            feed_rate: 300,
            travel_rate: 3000,
            passes: 2,
            pixel_size_mm: 0.1,
            threshold: 128,
            notes: "",
          },
        },
        5: {
          engrave: {
            raster: { laser_max_power: 560, feed_rate: 1600, passes: 1, pixel_size_mm: 0.1, notes: "" },
          },
          cut: { laser_max_power: 920, feed_rate: 220, passes: 3, pixel_size_mm: 0.1, notes: "" },
        },
      },
    },
    亚克力: {
      aliases: ["有机玻璃"],
      thicknesses: {
        3: {
          engrave: {
            raster: { laser_max_power: 550, feed_rate: 1500, passes: 1, pixel_size_mm: 0.1, notes: "" },
            outline: { laser_max_power: 600, feed_rate: 1200, passes: 1, pixel_size_mm: 0.1, notes: "" },
          },
        },
      },
    },
    皮革: {
      aliases: ["牛皮"],
      thicknesses: {
        1.5: {
          engrave: {
            raster: { laser_max_power: 380, feed_rate: 2200, passes: 1, pixel_size_mm: 0.1, notes: "" },
            outline: { laser_max_power: 350, feed_rate: 2000, passes: 1, pixel_size_mm: 0.1, notes: "" },
          },
        },
      },
    },
    阳极氧化铝: {
      aliases: ["氧化铝"],
      thicknesses: {
        surface: {
          engrave: {
            raster: { laser_max_power: 800, feed_rate: 1200, passes: 1, pixel_size_mm: 0.08, notes: "" },
            outline: { laser_max_power: 800, feed_rate: 900, passes: 1, pixel_size_mm: 0.08, notes: "" },
          },
        },
      },
    },
    樱桃木边料: {
      aliases: [],
      thicknesses: {
        3: {
          engrave: {
            raster: {
              laser_max_power: 450,
              feed_rate: 1800,
              passes: 1,
              pixel_size_mm: 0.1,
              notes: "借用「椴木」参考参数，还没试过",
            },
          },
        },
      },
    },
  };
}

function buildTestCells(rows = 5, cols = 5) {
  const cells = [];
  let num = 1;
  for (let r = 1; r <= rows; r += 1) {
    for (let c = 1; c <= cols; c += 1) {
      cells.push({
        cell_number: num,
        id: `R${r}C${c}`,
        row: r,
        column: c,
        power: Math.round(150 + ((c - 1) / Math.max(1, cols - 1)) * 550),
        speed: Math.round(600 + ((r - 1) / Math.max(1, rows - 1)) * 1800),
        passes: 1,
        line_interval_mm: 0.1,
      });
      num += 1;
    }
  }
  return cells;
}

function createFakeBackend({ failBootstrapOnce = false } = {}) {
  const state = {
    failBootstrap: failBootstrapOnce,
    materials: buildInitialMaterials(),
    machines: [
      {
        id: "m-demo",
        display_name: "工坊 10W",
        addresses: [{ target: "192.0.2.10:23" }],
        laser_class: "diode_low",
        materials: {
          "椴木|3|outline": { laser_max_power: 420, feed_rate: 1800, passes: 1, updated_at: 1735000000 },
        },
      },
    ],
    calibrations: new Map(),
    calSeq: 0,
    statusPollCount: 0,
    sendStatusMode: "running", // "running" | "completed"
    posts: [],
    uploads: [],
    timeStatus: {
      min_samples: 2,
      targets: [{ target: "192.0.2.10:23", samples: 3, active: true, factor: 1.18 }],
    },
  };

  async function install(context, localOrigin) {
    await context.route("**/*", async (route) => {
      const req = route.request();
      const url = new URL(req.url());
      const json = (body, status = 200) =>
        route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });

      if (url.pathname === "/api/system/info") return json({ success: true, result: { launch_generation: "a".repeat(32) } });
      if (url.pathname === "/preview") {
        return route.fulfill({ status: 200, contentType: "image/png", body: TINY_PNG_BYTES });
      }
      if (url.pathname === "/v1/material-lab/bootstrap") {
        if (state.failBootstrap) {
          return json({ success: false, result: "材料库文件被占用" }, 500);
        }
        return json({
          success: true,
          result: {
            source_path: "<path>/materials.json",
            materials: { version: 1, power_scale: 1000, materials: state.materials },
          },
        });
      }
      if (url.pathname === "/api/machines" && req.method() === "GET") {
        return json({ success: true, result: { machines: state.machines } });
      }
      if (url.pathname === "/api/machines" && req.method() === "POST") {
        const body = JSON.parse(req.postData() || "{}");
        state.posts.push({ path: url.pathname, body });
        if (body.action === "set_material_params") {
          const thickKey = body.surface ? "surface" : String(body.thickness_mm);
          state.machines[0].materials[`${body.material}|${thickKey}|${body.mode}`] = {
            ...body.params,
            updated_at: Math.floor(Date.now() / 1000),
          };
        } else if (body.action === "clear_material_params") {
          const thickKey = body.surface ? "surface" : String(body.thickness_mm);
          delete state.machines[0].materials[`${body.material}|${thickKey}|${body.mode}`];
        } else if (body.action === "set_laser_class") {
          state.machines[0].laser_class = body.laser_class;
        }
        return json({ success: true, result: { machines: state.machines } });
      }
      if (url.pathname === "/api/material-lab/export") {
        return json({ success: true, result: { library: { version: 1, materials: state.materials } } });
      }
      if (url.pathname === "/api/material-lab/manage") {
        const body = JSON.parse(req.postData() || "{}");
        state.posts.push({ path: url.pathname, body });
        if (body.action === "save" && /pvc/i.test(String(body.material || ""))) {
          return json({ success: false, result: "禁止雕刻 PVC 等含氯材料（会产生有毒氯气）" }, 400);
        }
        if (body.action === "save") {
          const matName = body.material;
          const prev = state.materials[matName] || { aliases: [], thicknesses: {} };
          if (body.thicknesses) {
            state.materials[matName] = {
              aliases: Array.isArray(body.aliases) ? body.aliases : prev.aliases,
              thicknesses: { ...prev.thicknesses, ...body.thicknesses },
            };
          } else {
            const thKey = body.surface ? "surface" : String(body.thickness_mm);
            const curTh = prev.thicknesses[thKey] || { engrave: {} };
            const cell = {
              laser_min_power: body.laser_min_power ?? 0,
              laser_max_power: body.laser_max_power,
              feed_rate: body.feed_rate,
              travel_rate: body.travel_rate ?? 3000,
              passes: body.passes ?? 1,
              pixel_size_mm: body.pixel_size_mm ?? 0.1,
              threshold: body.threshold ?? -1,
              title: body.title || "",
              notes: body.notes || "",
            };
            if (body.laser_mode === "cut") curTh.cut = cell;
            else curTh.engrave = { ...(curTh.engrave || {}), [body.engraving_mode || "raster"]: cell };
            state.materials[matName] = {
              aliases: Array.isArray(body.aliases) ? body.aliases : prev.aliases,
              thicknesses: { ...prev.thicknesses, [thKey]: curTh },
            };
          }
          return json({ success: true, result: { name: matName } });
        }
        if (body.action === "import") {
          const incoming = body.library_json?.materials || {};
          state.materials = body.import_mode === "replace"
            ? { ...incoming }
            : { ...state.materials, ...incoming };
          return json({ success: true, result: {} });
        }
        if (body.action === "delete") {
          if (body.thickness_mm === 0) delete state.materials[body.material];
          else if (state.materials[body.material]?.thicknesses) {
            delete state.materials[body.material].thicknesses[body.surface ? "surface" : String(body.thickness_mm)];
          }
          return json({ success: true, result: {} });
        }
        return json({ success: true, result: {} });
      }
      if (url.pathname === "/api/material-lab/preview") {
        const body = JSON.parse(req.postData() || "{}");
        state.posts.push({ path: url.pathname, body });
        state.calSeq += 1;
        const calId = `cal-${state.calSeq}`;
        const testType = body.test_type || "matrix";
        const isWizard = ["scan_offset", "overscan", "kerf"].includes(testType);
        const rows = testType === "interval" ? 1 : Number(body.rows) || 5;
        const cols = Number(body.columns) || (testType === "interval" ? 9 : 5);
        const cells = isWizard
          ? testType === "scan_offset"
            ? [
                { cell_number: 1, speed: 1000, power: 400, passes: 1 },
                { cell_number: 2, speed: 2000, power: 400, passes: 1 },
                { cell_number: 3, speed: 3000, power: 400, passes: 1 },
              ]
            : testType === "overscan"
              ? [
                  { cell_number: 1, overscan_mm: 0, power: 400, speed: 1800, passes: 1 },
                  { cell_number: 2, overscan_mm: 2.0, power: 400, speed: 1800, passes: 1 },
                ]
              : [{ cell_number: 1, power: 850, speed: 300, passes: 2 }]
          : buildTestCells(rows, cols);
        const rec = {
          calibration_id: calId,
          material: body.material,
          thickness_mm: body.thickness_mm,
          surface_entry: body.surface === true,
          test_type: testType,
          wizard_pattern: isWizard,
          square_mm: testType === "kerf" ? 20 : undefined,
          pattern: testType === "overscan" ? { overscan_mm: 2, overscan_auto: true } : undefined,
          laser_mode: testType === "kerf" ? "cut" : (body.laser_mode || "engrave"),
          engraving_mode: testType === "kerf" ? "" : (body.engraving_mode || "raster"),
          laser_class: body.laser_class || "diode_low",
          rows,
          columns: cols,
          width_mm: isWizard ? (testType === "kerf" ? 20 : 62) : (testType === "card" ? 82 : 76),
          height_mm: isWizard ? (testType === "kerf" ? 20 : 28) : (testType === "card" ? 86 : 72),
          cell_count: cells.length,
          power_min: testType === "kerf" ? 850 : 150,
          power_max: testType === "kerf" ? 850 : 700,
          speed_min: testType === "kerf" ? 300 : 600,
          speed_max: testType === "kerf" ? 300 : 2400,
          x_axis: body.x_axis || "power",
          y_axis: body.y_axis || "speed",
          time_estimate: { estimated_seconds: isWizard ? 45 : 150, estimated_minutes: isWizard ? 0.75 : 2.5 },
          warnings: testType === "card" ? ["高功率格可能出现边缘焦化"] : [],
          gcode_file: `${calId}.gcode`,
          card_layout: testType === "card"
            ? {
                width_mm: 82,
                height_mm: 86,
                gray_strip: { steps: Array.from({ length: 10 }, (_, i) => i) },
                cells: cells.map((c) => ({
                  cell_number: c.cell_number,
                  x_mm: 10 + (c.column - 1) * 12,
                  y_mm: 16 + (c.row - 1) * 12,
                  size_mm: 8,
                })),
              }
            : null,
          cells,
          status: "prepared",
        };
        state.calibrations.set(calId, rec);
        return json({ success: true, result: rec });
      }
      if (url.pathname === "/api/material-lab/send") {
        const body = JSON.parse(req.postData() || "{}");
        state.posts.push({ path: url.pathname, body });
        state.statusPollCount = 0;
        const rec = state.calibrations.get(body.calibration_id);
        if (rec) {
          rec.status = "sending";
          rec.send_result = {
            status: "sending",
            running: true,
            lines_sent: 18,
            total_lines: 100,
            target: "192.0.2.10:23",
          };
        }
        return json({
          success: true,
          result: {
            send_result: { running: true, lines_sent: 0, total_lines: 100, target: "192.0.2.10:23" },
          },
        });
      }
      if (url.pathname === "/api/material-lab/status") {
        const body = JSON.parse(req.postData() || "{}");
        const rec = state.calibrations.get(body.calibration_id);
        if (!rec) return json({ success: false, result: "找不到标定记录" }, 404);
        state.statusPollCount += 1;
        const done = state.sendStatusMode === "completed";
        rec.status = done ? "completed" : "sending";
        rec.send_result = {
          status: done ? "completed" : "sending",
          running: !done,
          lines_sent: done ? 100 : 42,
          total_lines: 100,
          target: "192.0.2.10:23",
        };
        return json({ success: true, result: rec });
      }
      if (url.pathname === "/api/material-lab/calibrations") {
        const list = [...state.calibrations.values()]
          .filter((c) => c.test_type === "card")
          .map((c) => ({
            calibration_id: c.calibration_id,
            material: c.material,
            thickness_mm: c.thickness_mm,
            surface_entry: c.surface_entry,
            test_type: c.test_type,
            created_at: Math.floor(Date.now() / 1000) - 60,
            status: c.status,
            has_card_reading: Boolean(c.card_reading),
            machine_id: "m-demo",
            machine_name: "工坊 10W",
          }));
        return json({ success: true, result: { calibrations: list } });
      }
      if (url.pathname === "/api/upload/raw") {
        state.uploads.push(url.search);
        return json({ success: true, result: { file_path: "uploads/test_card_photo.png" } });
      }
      if (url.pathname === "/api/material-lab/read-card") {
        const body = JSON.parse(req.postData() || "{}");
        state.posts.push({ path: url.pathname, body });
        const rec = state.calibrations.get(body.calibration_id);
        const cells = (rec?.cells || buildTestCells(5, 5)).map((c) => ({
          cell_number: c.cell_number,
          power: c.power,
          speed: c.speed,
          darkness: Number((0.15 + ((c.cell_number % 5) / 5) * 0.72).toFixed(2)),
          uneven: false,
        }));
        const reading = {
          calibration_id: body.calibration_id,
          material: rec?.material || "椴木",
          thickness_mm: rec?.thickness_mm || 3,
          rectified_image_url: "/preview?path=rectified.png",
          cells,
          recommendations: {
            raster: {
              cell_number: 13,
              laser_max_power: 425,
              feed_rate: 1500,
              passes: 1,
              darkness: 0.68,
              met_target: true,
            },
            photo: {
              cell_number: 18,
              laser_max_power: 425,
              feed_rate: 1950,
              passes: 1,
              darkness: 0.56,
              midtone_gamma: 1.12,
              met_target: true,
            },
          },
          quality: {
            confidence: "high",
            summary: "定位标记清晰，光照均匀。",
            midtone_note: "灰阶条 10 级单调递增",
          },
          warnings: [],
        };
        if (rec) rec.card_reading = reading;
        return json({ success: true, result: reading });
      }
      if (url.pathname === "/api/material-lab/select-cell") {
        const body = JSON.parse(req.postData() || "{}");
        state.posts.push({ path: url.pathname, body });
        return json({ success: true, result: { selected_cell: { surface: Boolean(body.surface) }, machines: state.machines } });
      }
      if (url.pathname === "/api/safe-action") {
        const body = JSON.parse(req.postData() || "{}");
        state.posts.push({ path: url.pathname, body });
        return json({ success: true, result: { stopped: true } });
      }
      if (url.pathname === "/api/time-calibration") {
        if (req.method() === "POST") {
          const body = JSON.parse(req.postData() || "{}");
          state.posts.push({ path: url.pathname, body });
          state.timeStatus = { min_samples: 2, targets: [] };
        }
        return json({ success: true, result: state.timeStatus });
      }
      if (url.pathname === "/api/settings") {
        const body = JSON.parse(req.postData() || "{}");
        state.posts.push({ path: url.pathname, body });
        return json({ success: true, result: {} });
      }
      if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/v1/")) {
        return json({ success: true, result: {} });
      }
      if (url.origin === localOrigin) return route.continue();
      return route.abort("blockedbyclient");
    });
  }

  return { state, install };
}

async function assertEstopReachableAndNoOverflow(page, label) {
  const check = await page.evaluate(() => {
    const INSET = 5;
    const hitAll = (el) => {
      const r = el.getBoundingClientRect();
      if (!r.width || !r.height) return false;
      const pts = [
        [r.left + r.width / 2, r.top + r.height / 2],
        [r.left + INSET, r.top + INSET],
        [r.right - INSET, r.top + INSET],
        [r.left + INSET, r.bottom - INSET],
        [r.right - INSET, r.bottom - INSET],
      ];
      return pts.every(([x, y]) => {
        if (x <= 0 || y <= 0 || x >= innerWidth || y >= innerHeight) return false;
        const top = document.elementFromPoint(x, y);
        return Boolean(top && el.contains(top));
      });
    };
    const estops = [...document.querySelectorAll("#nav-estop, #app-dialog-estop")].filter(hitAll);
    const overflow = document.documentElement.scrollWidth > window.innerWidth + 1;
    return { estopCount: estops.length, overflow };
  });
  assert.equal(check.estopCount, 1, `${label}：有且仅有 1 个中心与四角全可点的急停按钮`);
  assert.equal(check.overflow, false, `${label}：页面不得横向溢出`);
}

async function openMaterialsGallery(env, backend, {
  view = "materials",
  mat = "椴木",
  theme = "light",
  phone = false,
  connected = true,
  dryRun = false,
  testOpen = false,
} = {}) {
  const context = await env.newContext({
    viewport: phone ? { width: 390, height: 844 } : { width: 1440, height: 900 },
    locale: "zh-CN",
    colorScheme: theme,
    ...(phone ? { userAgent: ANDROID_UA, isMobile: true, hasTouch: true } : {}),
  });
  await context.addInitScript(({ initialTheme }) => {
    localStorage.setItem("moss_theme", initialTheme);
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "192.0.2.10");
    localStorage.setItem("laser-forge-telnet-port", "23");
  }, { initialTheme: theme });
  const localOrigin = new URL(env.local).origin;
  await backend.install(context, localOrigin);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  const qs = new URLSearchParams({
    view,
    mat,
    connected: connected ? "1" : "0",
    dryRun: dryRun ? "1" : "0",
    testOpen: testOpen ? "1" : "0",
  });
  await page.goto(new URL(`src/ui/gallery/index.html?${qs.toString()}`, env.local).href, {
    waitUntil: "domcontentloaded",
  });
  await page.locator("#nav-estop").waitFor({ timeout: 15_000 });
  await page.waitForTimeout(180);
  return { context, page, errors };
}

async function snap(page, filename) {
  if (!shotDir) return;
  await page.waitForTimeout(160);
  await page.screenshot({ path: path.join(shotDir, filename), animations: "disabled" });
}

const env = await openTestEnv();
try {
  // ========== 场景 A：完整行为回归（电脑浅色） ==========
  {
    const backend = createFakeBackend({ failBootstrapOnce: true });
    const { context, page, errors } = await openMaterialsGallery(env, backend, {
      view: "materials",
      theme: "light",
      phone: false,
      connected: true,
      dryRun: true,
    });
    const settled = trackApiRequests(page);
    try {
      // 1. 读库失败护栏：停用新建、导入，不冒充为空，重试恢复
      await page.locator('[data-testid="materials-load-error"]').waitFor({ timeout: 10_000 });
      assert.equal(await page.locator('[data-testid="materials-add-btn"]').isDisabled(), true, "读库失败必须停用新建");
      assert.doesNotMatch(await page.locator('[data-testid="materials-page"]').innerText(), /还没有材料/);
      backend.state.failBootstrap = false;
      await page.locator('[data-testid="materials-load-retry"]').click();
      await page.locator('[data-testid="material-item"]').first().waitFor({ timeout: 10_000 });

      // 2. 验证真实小样图、厚度与三种真实来源（这台机器试过 / 通用推荐 / 没试过）
      const woodItem = page.locator('[data-testid="material-item"][data-material-name="椴木"]');
      assert.equal(await woodItem.getAttribute("data-material-source"), "machine");
      assert.match(await woodItem.innerText(), /这台机器试过/);
      const swatchBg = await woodItem.locator(".m-sw").evaluate((el) => getComputedStyle(el).backgroundImage);
      assert.match(swatchBg, /url\(/, "材料列表必须展示真实小样图");
      const acrylicItem = page.locator('[data-testid="material-item"][data-material-name="亚克力"]');
      assert.equal(await acrylicItem.getAttribute("data-material-source"), "library");
      const untestedItem = page.locator('[data-testid="material-item"][data-material-name="樱桃木边料"]');
      assert.equal(await untestedItem.getAttribute("data-material-source"), "untested");
      assert.match(await untestedItem.innerText(), /没试过/);
      await assertEstopReachableAndNoOverflow(page, "材料列表");
      await snap(page, "mat-desk-light.png");

      // 3. 搜索（含别名）
      await page.locator('[data-testid="materials-search-input"]').fill("有机玻璃");
      assert.equal(await page.locator('[data-testid="material-item"]').count(), 1);
      assert.equal(await page.locator('[data-testid="material-item"]').first().getAttribute("data-material-name"), "亚克力");
      await page.locator('[data-testid="materials-search-input"]').fill("");

      // 4. 添加材料：借用相近参数（先测 PVC 被安全校验拦截，再测合法松木成功并标没试过）
      await page.locator('[data-testid="materials-add-btn"]').click();
      await page.locator('[data-testid="add-material-sheet"]').waitFor();
      await assertEstopReachableAndNoOverflow(page, "添加材料弹层");
      await page.locator('[data-testid="add-material-name"]').fill("PVC板");
      await page.locator('[data-testid="add-material-borrow-toggle"]').click();
      await page.locator('[data-testid="add-material-borrow-confirm"]').click();
      await page.locator('[data-testid="add-material-error"]').waitFor();
      assert.match(await page.locator('[data-testid="add-material-error"]').innerText(), /PVC/);

      await page.locator('[data-testid="add-material-name"]').fill("松木");
      await page.locator('[data-testid="add-material-borrow-confirm"]').click();
      await page.locator('[data-testid="material-detail-page"]').waitFor({ timeout: 10_000 });
      await page.locator('[data-testid="material-detail-back"]').click();
      await page.locator('[data-testid="materials-page"]').waitFor();
      const pineItem = page.locator('[data-testid="material-item"][data-material-name="松木"]');
      assert.equal(await pineItem.getAttribute("data-material-source"), "untested", "借用参数的新材料必须标明没试过");

      // 5. 导入材料库：先显示新增和覆盖清单，确认后再写
      await page.locator('[data-testid="materials-io-btn"]').click();
      await page.locator('[data-testid="material-io-sheet"]').waitFor();
      const importBefore = backend.state.posts.filter((p) => p.body.action === "import").length;
      const sampleImport = JSON.stringify({
        version: 1,
        materials: {
          椴木: buildInitialMaterials().椴木,
          胡桃木: {
            aliases: [],
            thicknesses: { 3: { engrave: { raster: { laser_max_power: 480, feed_rate: 1600, passes: 1, pixel_size_mm: 0.1 } } } },
          },
        },
      });
      await page.locator('[data-testid="material-import-file-input"]').setInputFiles({
        name: "backup.json",
        mimeType: "application/json",
        buffer: Buffer.from(sampleImport, "utf8"),
      });
      await page.locator('[data-testid="material-import-preview"]').waitFor();
      assert.match(await page.locator('[data-testid="material-import-added"]').innerText(), /胡桃木/);
      assert.match(await page.locator('[data-testid="material-import-updated"]').innerText(), /椴木/);
      assert.equal(backend.state.posts.filter((p) => p.body.action === "import").length, importBefore, "未点确认前不得写入导入");
      await page.locator('[data-testid="material-import-confirm-btn"]').click();
      await page.locator('[data-testid="material-io-feedback"]').waitFor();
      assert.equal(backend.state.posts.filter((p) => p.body.action === "import").length, importBefore + 1);
      await page.keyboard.press("Escape");

      // 6. 材料详情：四行用途 + 改参数（存给谁用不预选！）+ 备注删除（无改名）
      await page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
      await page.locator('[data-testid="material-detail-page"]').waitFor();
      for (const mode of ["outline", "raster", "photo", "cut"]) {
        assert.equal(await page.locator(`[data-testid="material-purpose-${mode}"]`).count(), 1, `详情必须展示 ${mode}`);
      }
      await snap(page, "matd-desk-light.png");

      await page.locator('[data-testid="material-purpose-raster"]').click();
      await page.locator('[data-testid="material-recipe-sheet"]').waitFor();
      await assertEstopReachableAndNoOverflow(page, "改参数弹层");
      assert.equal(await page.locator('[data-testid="recipe-save-btn"]').isDisabled(), true, "连着已登记机器未选保存位置时必须禁用保存");
      await snap(page, "recipe-desk-light.png");

      await page.locator('[data-testid="recipe-target-machine"]').click();
      assert.equal(await page.locator('[data-testid="recipe-save-btn"]').isEnabled(), true);
      await page.locator('[data-testid="recipe-save-btn"]').click();
      await page.locator('[data-testid="material-recipe-sheet"]').waitFor({ state: "detached" });
      assert.ok(
        backend.state.posts.some((p) => p.path === "/api/machines" && p.body.action === "set_material_params" && p.body.mode === "raster"),
        "选只给这台机器应提交 set_material_params",
      );

      // 7. 试刻弹层 4 步：真尺寸/真时间确认框 → 取消 → 正常发进第 2 步 → 关弹层重开接续 → 急停 → 第 3 步方向与拍照读卡 → 第 4 步诚实汇总
      await page.locator('[data-testid="material-detail-test-btn"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="0"]').waitFor();
      await assertEstopReachableAndNoOverflow(page, "试刻第 1 步");
      await snap(page, "test-1-desk-light.png");

      // 点「开始试刻」：先生成，再用后端真尺寸/真时间弹完整确认框
      await page.locator('[data-testid="test-burn-start-btn"]').click();
      const dlg = page.locator('[data-testid="app-dialog"]');
      await dlg.waitFor();
      const dlgText = await dlg.innerText();
      assert.match(dlgText, /192\.0\.2\.10:23/, "确认框必列目标设备");
      assert.match(dlgText, /82 × 86 mm/, "确认框必列后端真实尺寸");
      assert.match(dlgText, /15% ~ 70%/, "确认框必列功率范围");
      assert.match(dlgText, /600 ~ 2400/, "确认框必列速度范围");
      assert.match(dlgText, /约 2 分 30 秒/, "确认框必列后端真实预计时间");
      assert.match(dlgText, /空跑中/, "确认框必列空跑状态");
      assert.match(dlgText, /护目镜/, "确认框必含护目镜安全提示");
      assert.match(dlgText, /高功率格可能出现边缘焦化/, "确认框必含风险提示");
      assert.doesNotMatch(dlgText, /G92 X0 Y0/, "试刻确认框不含行话 G92 X0 Y0");
      await assertEstopReachableAndNoOverflow(page, "试刻确认框");

      // 默认焦点在取消，按回车不得直接出光
      await page.waitForTimeout(80);
      await page.keyboard.press("Enter");
      await dlg.waitFor({ state: "detached" });
      await settled();
      assert.equal(backend.state.posts.filter((p) => p.path === "/api/material-lab/send").length, 0, "试刻确认框默认焦点必须在取消，按回车不得出光");

      // 再次点击确认发送 → 第 2 步正在试刻
      await page.locator('[data-testid="test-burn-start-btn"]').click();
      await dlg.waitFor();
      await dlg.locator('[data-dialog-action="confirm"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="1"]').waitFor({ timeout: 10_000 });
      assert.doesNotMatch(await page.locator('[data-testid="test-burn-sheet"]').innerText(), /正在逐行下发/, "运行中提示不得含行话");
      await assertEstopReachableAndNoOverflow(page, "试刻第 2 步");
      await snap(page, "test-2-desk-light.png");

      // 收起弹层再重新打开：必须接上正在刻的那块
      await page.locator('[data-testid="test-burn-minimize-btn"]').click();
      await page.locator('[data-testid="test-burn-sheet"]').waitFor({ state: "detached" });
      await page.locator('[data-testid="material-detail-test-btn"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="1"]').waitFor();

      // 点急停停止测试：直发 0x18，绝不直接退回第一步
      await page.locator('[data-testid="test-burn-stop-btn"]').click();
      await page.waitForTimeout(150);
      assert.ok(
        backend.state.posts.some((p) => p.path === "/api/safe-action" && p.body.action === "emergency_stop"),
        "停止按钮必须立即下发 emergency_stop",
      );
      // 关掉急停结果弹窗，验证仍在第 2 步等待后端终态
      if (await dlg.count()) {
        await dlg.locator('[data-dialog-action="confirm"]').click();
      }
      assert.equal(await page.locator('[data-testid="test-burn-sheet"]').getAttribute("data-test-step"), "1", "按停止不得立刻退回第 1 步");

      // 后端落定完成 → 自动进入第 3 步挑格 & 拍照读卡，状态为大白话
      backend.state.sendStatusMode = "completed";
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="2"]').waitFor({ timeout: 10_000 });
      assert.equal(await page.locator('[data-testid="test-burn-status"]').innerText(), "刻好了，挑一格最好看的");
      // 验证格子显示方向：第一行是 row 5（板子顶部），编号不变（21..25）
      const firstRowCells = await page.locator('[data-testid="test-burn-cell"]').evaluateAll((els) =>
        els.slice(0, 5).map((el) => ({ row: Number(el.dataset.cellRow), num: Number(el.dataset.cellNumber) })),
      );
      assert.deepEqual(firstRowCells.map((c) => c.row), [5, 5, 5, 5, 5], "第 1 行必须显示板子顶部 row 5");
      assert.deepEqual(firstRowCells.map((c) => c.num), [21, 22, 23, 24, 25], "格子编号必须保持不变");
      await page.locator('[data-testid="test-burn-cell"][data-cell-number="13"]').click();
      await snap(page, "test-3-desk-light.png");

      // 上传拍照自动读卡
      await page.locator('[data-testid="test-burn-photo-input"]').setInputFiles({
        name: "card.png",
        mimeType: "image/png",
        buffer: TINY_PNG_BYTES,
      });
      await page.locator('[data-testid="card-read-panel"]').waitFor({ timeout: 10_000 });
      // 面板在上传前就能显示，读卡结果返回后才有保存按钮。
      const saveReading = page.locator('[data-testid="card-read-save-btn"]');
      await saveReading.waitFor({ timeout: 10_000 });
      assert.ok(backend.state.uploads.some((q) => q.includes("purpose=card")), "读卡照片上传必须带 purpose=card");
      await saveReading.click();

      // 第 4 步存好了：只列实际更新项（涂满、照片），不说描边/切断
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="3"]').waitFor({ timeout: 10_000 });
      const doneText = await page.locator('[data-testid="test-burn-done"]').innerText();
      assert.match(doneText, /涂满、照片/);
      assert.doesNotMatch(doneText, /描边|切断/);
      await snap(page, "test-4-desk-light.png");
      await page.locator('[data-testid="test-burn-done-close"]').click();

      // 8. 让它刻得更准：切到校准页，测切缝（确认框写明会切穿材料）与来回对齐（量尺寸填数）
      await page.goto(new URL("src/ui/gallery/index.html?view=fine-cal&mat=椴木&connected=1", env.local).href, {
        waitUntil: "domcontentloaded",
      });
      await page.locator('[data-testid="fine-cal-page"]').waitFor();
      assert.match(await page.locator('[data-testid="fine-cal-item-time"]').innerText(), /满 2 次/, "预计时间必须写满 2 次");
      await snap(page, "cal-list-desk-light.png");

      // 点进「切下来尺寸偏小（切缝补偿）」
      await page.locator('[data-testid="fine-cal-item-kerf"]').click();
      await page.locator('[data-testid="fine-cal-sheet"][data-cal-kind="kerf"]').waitFor();
      await page.locator('[data-testid="fine-cal-generate-btn"]').click();
      await page.locator('[data-testid="fine-cal-kerf-measure"]').waitFor();
      await snap(page, "cal-sheet-desk-light.png");
      await page.locator('[data-testid="fine-cal-send-btn"]').click();
      await dlg.waitFor();
      assert.match(await dlg.innerText(), /会切穿材料/, "切缝确认框必须明确写明会切穿材料");
      await dlg.locator('[data-dialog-action="cancel"]').click();
      await page.locator('[data-testid="fine-cal-kerf-input"]').fill("19.72");
      assert.match(await page.locator('[data-testid="fine-cal-kerf-calc"]').innerText(), /切缝宽 0\.28 mm → 切缝补偿 0\.14 mm/);
      await page.locator('[data-testid="fine-cal-save-kerf-btn"]').click();
      await page.locator('[data-testid="fine-cal-sheet"]').waitFor({ state: "detached" });

      // 点进「边缘发毛（来回对齐）」：刻 → 用尺量 → 填数
      await page.locator('[data-testid="fine-cal-item-scan-offset"]').click();
      await page.locator('[data-testid="fine-cal-sheet"][data-cal-kind="scan_offset"]').waitFor();
      await page.locator('[data-testid="fine-cal-generate-btn"]').click();
      await page.locator('[data-testid="fine-cal-scan-measure"]').waitFor();
      await page.locator('[data-testid="fine-cal-offset-1000"]').fill("0.12");
      await page.locator('[data-testid="fine-cal-save-scan-btn"]').click();
      await page.locator('[data-testid="fine-cal-sheet"]').waitFor({ state: "detached" });

      assert.deepEqual(errors, [], "电脑浅色全链路运行无 pageerror");
    } finally {
      await context.close();
    }
  }

  // ========== 场景 B：深浅 × 电脑 / 手机 视觉截图 + 布局与急停可达校验 ==========
  const matrixCombos = [
    { theme: "dark", phone: false, tag: "desk-dark" },
    { theme: "light", phone: true, tag: "phone-light" },
    { theme: "dark", phone: true, tag: "phone-dark" },
  ];

  for (const combo of matrixCombos) {
    const backend = createFakeBackend();
    const { context, page, errors } = await openMaterialsGallery(env, backend, {
      view: "materials",
      theme: combo.theme,
      phone: combo.phone,
      connected: true,
    });
    try {
      await page.locator('[data-testid="material-item"]').first().waitFor({ timeout: 10_000 });
      await assertEstopReachableAndNoOverflow(page, `${combo.tag} 材料列表`);
      await snap(page, `mat-${combo.tag}.png`);

      await page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
      await page.locator('[data-testid="material-detail-page"]').waitFor();
      await assertEstopReachableAndNoOverflow(page, `${combo.tag} 材料详情`);
      await snap(page, `matd-${combo.tag}.png`);

      await page.locator('[data-testid="material-purpose-raster"]').click();
      await page.locator('[data-testid="material-recipe-sheet"]').waitFor();
      await assertEstopReachableAndNoOverflow(page, `${combo.tag} 改参数`);
      await snap(page, `recipe-${combo.tag}.png`);
      await page.keyboard.press("Escape");

      // 试刻 4 步截图
      await page.locator('[data-testid="material-detail-test-btn"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="0"]').waitFor();
      await assertEstopReachableAndNoOverflow(page, `${combo.tag} 试刻1`);
      await snap(page, `test-1-${combo.tag}.png`);

      await page.locator('[data-testid="test-burn-start-btn"]').click();
      const dlg = page.locator('[data-testid="app-dialog"]');
      await dlg.waitFor();
      await dlg.locator('[data-dialog-action="confirm"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="1"]').waitFor();
      if (combo.phone) {
        const vpW = page.viewportSize().width;
        const stopBox = await page.locator('[data-testid="test-burn-stop-btn"]').boundingBox();
        const minBox = await page.locator('[data-testid="test-burn-minimize-btn"]').boundingBox();
        assert.ok(stopBox.x >= 0 && stopBox.x + stopBox.width <= vpW + 1, `${combo.tag} 停止按钮完整在屏内 ${JSON.stringify(stopBox)}`);
        assert.ok(minBox.x >= 0 && minBox.x + minBox.width <= vpW + 1, `${combo.tag} 收起按钮完整在屏内 ${JSON.stringify(minBox)}`);
      }
      await snap(page, `test-2-${combo.tag}.png`);

      backend.state.sendStatusMode = "completed";
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="2"]').waitFor({ timeout: 10_000 });
      await page.locator('[data-testid="test-burn-cell"][data-cell-number="13"]').click();
      await snap(page, `test-3-${combo.tag}.png`);

      await page.locator('[data-testid="test-burn-save-cell-btn"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="3"]').waitFor({ timeout: 10_000 });
      await snap(page, `test-4-${combo.tag}.png`);
      await page.locator('[data-testid="test-burn-done-close"]').click();

      // 校准页 & 校准弹层
      await page.goto(new URL("src/ui/gallery/index.html?view=fine-cal&mat=椴木&connected=1", env.local).href, {
        waitUntil: "domcontentloaded",
      });
      await page.locator('[data-testid="fine-cal-page"]').waitFor();
      await assertEstopReachableAndNoOverflow(page, `${combo.tag} 校准列表`);
      await snap(page, `cal-list-${combo.tag}.png`);

      await page.locator('[data-testid="fine-cal-item-scan-offset"]').click();
      await page.locator('[data-testid="fine-cal-sheet"]').waitFor();
      await page.locator('[data-testid="fine-cal-generate-btn"]').click();
      await page.locator('[data-testid="fine-cal-scan-measure"]').waitFor();
      await assertEstopReachableAndNoOverflow(page, `${combo.tag} 校准弹层`);
      await snap(page, `cal-sheet-${combo.tag}.png`);

      assert.deepEqual(errors, [], `${combo.tag} 无 pageerror`);
    } finally {
      await context.close();
    }
  }

  console.log("MATERIALS_V3_BROWSER_TEST=PASS");
} finally {
  await env.close();
}

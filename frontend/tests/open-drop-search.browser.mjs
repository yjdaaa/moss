// 首页文件拖放 + 全部作品搜索 + 全局搜索（v8-open）浏览器端到端验收测试：
// 1. 首页拖入照片 / SVG / DXF / G 码 / 不支持文件 / 多文件，非文件拖放忽略，子元素不闪，拖出与 Esc 清遮罩；
// 2. 有弹窗或非首页时不接收且阻止浏览器跳页，画板 Excalidraw 自带拖放不受阻；手机端不显示拖放遮罩；
// 3. 作品页按需拉 200 条（不拖慢首页 50 条）、名字/材料搜索与 4 分类叠加、高亮、清空、200 件上限提示、无双焦点圈；
// 4. 全局搜索 Ctrl/⌘K 开关与顶栏入口、焦点还原、三组每组 ≤4 条、同义词、键盘选择、中文组词回车不触发、输入/弹窗/审批守门、急停可达；
// 5. 每一条“页面和设置”条目真实打开到对应页面/弹层；全程零开刻/运动/发送请求。
// Run: node scripts/test-frontend-browser.mjs open-drop-search
import assert from "node:assert/strict";
import { openApp, openAppEnv, PHONES } from "./_appFixture.mjs";
import { trackApiRequests, waitUntil } from "./_harness.mjs";

const SIMPLE_SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20"><rect x="2" y="2" width="36" height="16" fill="none" stroke="#000" stroke-width="1"/></svg>`;
const SIMPLE_DXF = [
  "0", "SECTION", "2", "HEADER", "9", "$INSUNITS", "70", "4", "0", "ENDSEC",
  "0", "SECTION", "2", "ENTITIES",
  "0", "LINE", "10", "0", "20", "0", "11", "40", "21", "0",
  "0", "LINE", "10", "40", "20", "0", "11", "40", "21", "20",
  "0", "LINE", "10", "40", "20", "20", "11", "0", "21", "20",
  "0", "LINE", "10", "0", "20", "20", "11", "0", "21", "0",
  "0", "ENDSEC", "0", "EOF",
].join("\n");
const SAMPLE_GCODE = "G21\nG90\nM4 S0\nG0 X0 Y0\nG1 X20 Y0 S300 F1800\nM5 S0\nM2\n";

const SAMPLE_MATERIALS = {
  椴木: { aliases: ["木板"], thicknesses: { 3: { engrave: { raster: { laser_max_power: 450, feed_rate: 1800, passes: 1 } } }, 5: { engrave: { raster: { laser_max_power: 550, feed_rate: 1500, passes: 1 } } } } },
  竹板: { aliases: [], thicknesses: { 3: { engrave: { raster: { laser_max_power: 500, feed_rate: 1600, passes: 1 } } } } },
  胡桃木: { aliases: [], thicknesses: { 4: { engrave: { raster: { laser_max_power: 480, feed_rate: 1700, passes: 1 } } } } },
  樱桃木: { aliases: [], thicknesses: { 3: { engrave: { raster: { laser_max_power: 470, feed_rate: 1750, passes: 1 } } } } },
  松木: { aliases: [], thicknesses: { 5: { engrave: { raster: { laser_max_power: 460, feed_rate: 1800, passes: 1 } } } } },
  皮革: { aliases: [], thicknesses: { 1.5: { engrave: { raster: { laser_max_power: 320, feed_rate: 2200, passes: 1 } } } } },
  亚克力: { aliases: [], thicknesses: { 3: { engrave: { raster: { laser_max_power: 600, feed_rate: 1200, passes: 1 } } } } },
  阳极氧化铝: { aliases: [], thicknesses: { surface: { engrave: { raster: { laser_max_power: 800, feed_rate: 900, passes: 1 } } } } },
};

function makeWorks(st) {
  const specs = [
    ["wf-1", "小猫杯垫", "竹板", "completed", "desktop", "text"],
    ["wf-2", "小狗杯垫", "椴木", "completed", "voice", "text"],
    ["wf-3", "咖啡店招牌", "胡桃木", "completed", "desktop", "text"],
    ["wf-4", "客厅门牌 301", "胡桃木", "cancelled", "desktop", "text"],
    ["wf-5", "山野木牌", "椴木", "completed", "desktop", "image"],
    ["wf-6", "春日书签", "竹板", "completed", "desktop", "text"],
    ["wf-7", "工具箱铭牌", "阳极氧化铝", "completed", "desktop", "text"],
    ["wf-8", "张三钥匙扣", "皮革", "completed", "voice", "text"],
  ];
  return specs.map(([id, name, material, status, origin, sourceType], idx) =>
    st.workflow(id, {
      status,
      origin,
      source_type: sourceType,
      display_name: name,
      updated_at: 1766500000 - idx * 1200,
      input: { text: name, material, thickness_mm: material === "阳极氧化铝" ? null : 3, origin: "center" },
      ...(status === "cancelled"
        ? { send_result: { can_resume: true, lines_completed: 20, total_lines: 100, mode: "network" } }
        : {}),
    }),
  );
}

async function dispatchFileDrag(page, eventType, filesSpec, { selector = null, clientX = 400, clientY = 300 } = {}) {
  return page.evaluate(({ type, specs, sel, x, y }) => {
    const dt = new DataTransfer();
    for (const spec of specs) {
      dt.items.add(new File([spec.content || "data"], spec.name, { type: spec.type || "" }));
    }
    const target = sel ? document.querySelector(sel) : document.body;
    const ev = new DragEvent(type, {
      bubbles: true,
      cancelable: true,
      dataTransfer: dt,
      clientX: x,
      clientY: y,
    });
    target.dispatchEvent(ev);
    return { defaultPrevented: ev.defaultPrevented, dropEffect: dt.dropEffect };
  }, { type: eventType, specs: filesSpec, sel: selector, x: clientX, y: clientY });
}

async function assertEstopHitTestable(page, label) {
  const ok = await page.evaluate(() => {
    const estop = document.getElementById("nav-estop");
    if (!estop) return false;
    const r = estop.getBoundingClientRect();
    const inset = 6;
    const pts = [
      [r.left + r.width / 2, r.top + r.height / 2],
      [r.left + inset, r.top + inset],
      [r.right - inset, r.top + inset],
      [r.left + inset, r.bottom - inset],
      [r.right - inset, r.bottom - inset],
    ];
    return pts.every(([x, y]) => {
      const top = document.elementFromPoint(x, y);
      return Boolean(top && (estop.contains(top) || top.closest("#app-dialog-estop")));
    });
  });
  assert.equal(ok, true, `${label}：顶栏急停中心与四角必须直接可按`);
}

function assertNoMotionOrSendPosts(posts, label) {
  const forbidden = posts.filter((p) => {
    if (p.path === "/api/device/framing" || p.path === "/api/device/pointer-fire") return true;
    if (p.path === "/api/workflow" && ["confirm_send", "send", "resume"].includes(p.body?.action)) return true;
    if (p.path === "/api/safe-action" && p.body?.action !== "emergency_stop" && p.body?.action !== "status") return true;
    return false;
  });
  assert.deepEqual(forbidden, [], `${label}：全程不得发出任何开刻、走边框或运动请求`);
}

const env = await openAppEnv();
try {
  // ========================================================================
  // 1. 桌面端：首页拖放 + 作品搜索 + 全局搜索 + 全部“页面和设置”条目实测
  // ========================================================================
  {
    const recentRequests = [];
    let recentOverride = null;
    let uploads = 0;
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      handler(reqPath, body, state) {
        if (reqPath.endsWith("/material-lab/bootstrap")) {
          return { materials: { power_scale: 1000, materials: SAMPLE_MATERIALS } };
        }
        if (reqPath === "/api/workflow" && body.action === "recent") {
          recentRequests.push({ limit: body.limit, include_drafts: body.include_drafts });
          if (recentOverride) return { workflows: recentOverride };
          return { workflows: state.recent || [] };
        }
        if (reqPath === "/api/upload/raw") {
          uploads += 1;
          return { file_path: `uploads/dropped-${uploads}` };
        }
        if (reqPath === "/api/machines") {
          return { machines: [] };
        }
        if (reqPath === "/api/device/link-check") {
          return { targets: {} };
        }
        if (reqPath === "/api/voice/status") {
          return { mode: "official", phase: "idle" };
        }
        return null;
      },
    });
    try {
      st.recent = makeWorks(st);
      const settled = trackApiRequests(page);
      await open("/");
      await page.locator('[data-testid="home-make-text"]').waitFor();

      // 首页只按 50 条拉近期作品，不因作品页搜索变慢
      await waitUntil(
        () => recentRequests.some((r) => r.limit === 50 && r.include_drafts === false),
        () => `首页按 50 条拉近期作品，实际: ${JSON.stringify(recentRequests)}`,
      );
      await settled();
      assert.equal(
        recentRequests.some((r) => r.limit === 200),
        false,
        "停在首页时不应提前拉 200 条作品",
      );

      // 1a. 拖普通文字不触发拖放遮罩
      await page.evaluate(() => {
        const dt = new DataTransfer();
        dt.setData("text/plain", "只是选中文字");
        document.body.dispatchEvent(new DragEvent("dragenter", { bubbles: true, cancelable: true, dataTransfer: dt }));
      });
      assert.equal(await page.getByTestId("home-drop-overlay").count(), 0, "拖文字不应弹出文件拖放遮罩");

      // 1b. 拖照片悬停：显示具体提示、经过子元素不闪、拖出消失、按 Esc 消失
      await dispatchFileDrag(page, "dragenter", [{ name: "sunset.jpg", type: "image/jpeg" }]);
      const overlay = page.getByTestId("home-drop-overlay");
      await overlay.waitFor();
      assert.match(await overlay.innerText(), /松手，刻这张照片/);
      await assertEstopHitTestable(page, "首页拖放遮罩显示期间");

      // 经过子元素再离开父节点不闪烁
      await dispatchFileDrag(page, "dragenter", [{ name: "sunset.jpg", type: "image/jpeg" }], {
        selector: '[data-testid="home-make-text"]',
      });
      await dispatchFileDrag(page, "dragleave", [{ name: "sunset.jpg", type: "image/jpeg" }]);
      assert.equal(await overlay.count(), 1, "经过子元素时遮罩不应闪烁消失");

      // 拖出窗口后遮罩消失
      await dispatchFileDrag(page, "dragleave", [{ name: "sunset.jpg", type: "image/jpeg" }], {
        clientX: 0,
        clientY: 0,
      });
      assert.equal(await overlay.count(), 0, "拖出窗口后遮罩必须消失");

      // 按 Esc 后遮罩消失
      await dispatchFileDrag(page, "dragenter", [{ name: "sunset.jpg", type: "image/jpeg" }]);
      await overlay.waitFor();
      await page.keyboard.press("Escape");
      assert.equal(await overlay.count(), 0, "按 Esc 后遮罩必须消失");

      // 1c. 松手拖入照片 → 打开「刻张照片」弹层
      await dispatchFileDrag(page, "dragenter", [{ name: "sunset.jpg", type: "image/jpeg" }]);
      await dispatchFileDrag(page, "dragover", [{ name: "sunset.jpg", type: "image/jpeg" }]);
      await dispatchFileDrag(page, "drop", [{ name: "sunset.jpg", type: "image/jpeg" }]);
      assert.equal(await overlay.count(), 0, "松手后遮罩消失");
      await page.getByTestId("make-sheet").waitFor();
      assert.match(await page.locator('[data-testid="make-sheet"] .m-sb-title').innerText(), /刻张照片/);
      await page.getByTestId("make-sheet").getByText("sunset.jpg").waitFor();
      assert.equal(uploads, 1, "拖入的照片应载入创作弹层，且只上传一次");

      // 1d. 有弹窗（MakeSheet）开着时：不接收文件且阻止浏览器跳页
      const blockedOver = await dispatchFileDrag(page, "dragover", [{ name: "blocked.png", type: "image/png" }]);
      const blockedDrop = await dispatchFileDrag(page, "drop", [{ name: "blocked.png", type: "image/png" }]);
      assert.equal(await overlay.count(), 0, "有弹窗开着时不显示拖放遮罩");
      assert.equal(blockedOver.defaultPrevented, true, "有弹窗时 dragover 须阻止默认行为");
      assert.equal(blockedDrop.defaultPrevented, true, "有弹窗时 drop 须阻止浏览器跳页");
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      // 1e. 松手拖入 G 码 → 打开「打开文件」弹层
      await dispatchFileDrag(page, "dragenter", [{ name: "wood.gcode", type: "", content: SAMPLE_GCODE }]);
      assert.match(await overlay.innerText(), /松手，打开这个 G 码/);
      await dispatchFileDrag(page, "drop", [{ name: "wood.gcode", type: "", content: SAMPLE_GCODE }]);
      await page.getByTestId("make-sheet").waitFor();
      assert.match(await page.locator('[data-testid="make-sheet"] .m-sb-title').innerText(), /打开文件/);
      await page.getByTestId("make-sheet").getByText("wood.gcode").first().waitFor();
      assert.equal(uploads, 2, "弹窗开着时拖入的文件不上传，拖入的 G 码只上传一次");
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      // 1f. 松手拖入不支持的文件 → 明确提示支持哪些格式，不打开弹层
      await dispatchFileDrag(page, "drop", [{ name: "说明书.docx", type: "" }]);
      const toast = page.getByTestId("home-drop-toast");
      await toast.waitFor();
      assert.match(await toast.innerText(), /说明书\.docx/);
      assert.match(await toast.innerText(), /SVG.*DXF.*G 码/);
      assert.equal(await page.getByTestId("make-sheet").count(), 0);

      // 1g. 松手拖入多个文件 → 提示一次放一个，不擅自挑一个
      await dispatchFileDrag(page, "drop", [
        { name: "a.png", type: "image/png" },
        { name: "b.jpg", type: "image/jpeg" },
      ]);
      await toast.filter({ hasText: "一次请只放一个文件" }).waitFor();
      assert.equal(await page.getByTestId("make-sheet").count(), 0);

      // 1h. 松手拖入 SVG → 转进画板且 0 次调用上传接口
      const uploadsBefore = st.posts.filter((p) => p.path.startsWith("/api/upload")).length;
      await dispatchFileDrag(page, "dragenter", [{ name: "flower.svg", type: "image/svg+xml", content: SIMPLE_SVG }]);
      assert.match(await overlay.innerText(), /松手，放到画板里/);
      await dispatchFileDrag(page, "drop", [{ name: "flower.svg", type: "image/svg+xml", content: SIMPLE_SVG }]);
      await page.waitForFunction(() => location.pathname === "/draw");
      await page.locator("#draw-keepalive:not([aria-hidden='true'])").waitFor();
      assert.equal(
        st.posts.filter((p) => p.path.startsWith("/api/upload")).length,
        uploadsBefore,
        "SVG 只在本机内存处理，绝不调用上传接口",
      );

      // 1i. 画板内 Excalidraw 自带拖放照旧能收到并自行处理；画板外顶栏仍阻止浏览器跳页
      const excalidrawBox = page.locator("#draw-keepalive .excalidraw");
      await excalidrawBox.waitFor({ timeout: 15_000 });
      const drawDropRes = await page.evaluate(() => {
        const el = document.querySelector("#draw-keepalive .excalidraw");
        let receivedOver = false;
        let receivedDrop = false;
        el.addEventListener("dragover", () => { receivedOver = true; }, { once: true });
        el.addEventListener("drop", () => { receivedDrop = true; }, { once: true });
        const dt = new DataTransfer();
        dt.items.add(new File(["img"], "canvas.png", { type: "image/png" }));
        const overEv = new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: dt });
        el.dispatchEvent(overEv);
        const dropEv = new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt });
        el.dispatchEvent(dropEv);
        return {
          receivedOver,
          receivedDrop,
          overPrevented: overEv.defaultPrevented,
          dropPrevented: dropEv.defaultPrevented,
        };
      });
      const drawOutsideRes = await dispatchFileDrag(
        page,
        "dragover",
        [{ name: "canvas.png", type: "image/png" }],
        { selector: "header.m-top" },
      );
      assert.equal(await overlay.count(), 0, "在画板页不显示首页拖放遮罩");
      assert.equal(await page.getByTestId("make-sheet").count(), 0, "画板内拖放不触发首页刻张照片弹层");
      assert.equal(drawDropRes.receivedOver, true, "画板内 Excalidraw 能收到 dragover");
      assert.equal(drawDropRes.receivedDrop, true, "画板内 Excalidraw 能收到 drop");
      assert.equal(drawDropRes.overPrevented, true, "Excalidraw 自身 dragover 正常生效");
      assert.equal(drawOutsideRes.defaultPrevented, true, "画板外区域仍须阻止浏览器整页跳转");

      // 1j. 松手拖入 DXF → 转进画板且 0 次上传
      await open("/");
      await dispatchFileDrag(page, "drop", [{ name: "part.dxf", type: "", content: SIMPLE_DXF }]);
      await page.waitForFunction(() => location.pathname === "/draw");
      assert.equal(
        st.posts.filter((p) => p.path.startsWith("/api/upload")).length,
        uploadsBefore,
        "DXF 只在本机内存处理，绝不调用上传接口",
      );

      // 1k. 在设置页拖入文件：不显示首页遮罩且阻止浏览器跳页
      await open("/settings");
      const settingsDrop = await dispatchFileDrag(page, "drop", [{ name: "away.jpg", type: "image/jpeg" }]);
      assert.equal(await overlay.count(), 0);
      assert.equal(settingsDrop.defaultPrevented, true, "其他页面拖放也必须阻止浏览器跳页");
      assert.equal(new URL(page.url()).pathname, "/settings");

      // ====================================================================
      // 2. 作品页搜索（200 条上限、名字/材料搜索、分类叠加、高亮、无双焦点圈）
      // ====================================================================
      await open("/?p=works");
      await page.locator('[data-page="works"]').waitFor();
      await page.waitForFunction(() => document.querySelectorAll('[data-testid="work-item"]').length === 8);
      assert.ok(
        recentRequests.some((r) => r.limit === 200),
        "打开全部作品页时应请求上限 200 条",
      );
      assert.equal((await page.getByTestId("works-count").innerText()).trim(), "8 件");

      const worksInput = page.getByTestId("works-search-input");
      await worksInput.focus();
      const worksOutline = await worksInput.evaluate((el) => getComputedStyle(el).outlineStyle);
      assert.equal(worksOutline, "none", "作品搜索框内部 input 不得再叠一层浏览器蓝框");

      // 搜名字并高亮
      await worksInput.fill("杯垫");
      assert.equal(await page.getByTestId("work-item").count(), 2);
      assert.equal((await page.getByTestId("works-count").innerText()).trim(), "2 件");
      assert.equal(await page.locator('[data-testid="works-grid"] mark').first().innerText(), "杯垫");

      // 与“小智刻的”分类叠加，且筛选和搜索同步进 URL（replaceState，刷新可恢复）
      await page.locator('[role="radiogroup"][aria-label="筛选作品"]').getByRole("radio", { name: "小智刻的" }).click();
      assert.equal(await page.getByTestId("work-item").count(), 1);
      assert.match(await page.getByTestId("work-item").first().innerText(), /小狗杯垫/);
      await page.waitForFunction(() => new URLSearchParams(location.search).get("tab") === "ai" && new URLSearchParams(location.search).get("q") === "杯垫");
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.locator('[data-page="works"]').waitFor();
      assert.equal(await page.getByTestId("works-search-input").inputValue(), "杯垫", "刷新作品页后搜索词自动恢复");
      assert.equal(await page.getByTestId("work-item").count(), 1, "刷新作品页后分类与搜索结果保持一致");

      // 搜材料（胡桃木）+ 没刻完分类
      const reloadedWorksInput = page.getByTestId("works-search-input");
      await reloadedWorksInput.fill("胡桃木");
      await page.locator('[role="radiogroup"][aria-label="筛选作品"]').getByRole("radio", { name: "没刻完" }).click();
      assert.equal(await page.getByTestId("work-item").count(), 1);
      assert.match(await page.getByTestId("work-item").first().innerText(), /客厅门牌 301/);
      assert.equal(await page.locator('[data-testid="works-grid"] mark').first().innerText(), "胡桃木");

      // 没找到时的提示与“清空搜索”
      await reloadedWorksInput.fill("根本不存在");
      await page.getByText("没有找到“根本不存在”").waitFor();
      await page.getByTestId("works-empty-clear-search").click();
      assert.equal(await reloadedWorksInput.inputValue(), "");
      await page.locator('[role="radiogroup"][aria-label="筛选作品"]').getByRole("radio", { name: "全部" }).click();
      assert.equal(await page.getByTestId("work-item").count(), 8);

      // 达到 200 条上限时显示“只搜最近 200 件”
      recentOverride = Array.from({ length: 200 }, (_, i) =>
        st.workflow(`wf-bulk-${i + 1}`, {
          status: "completed",
          display_name: `批量作品 ${i + 1}`,
          input: { text: `批量作品 ${i + 1}`, material: "椴木", thickness_mm: 3 },
        }),
      );
      await open("/?p=works");
      await page.getByTestId("works-limit-note").filter({ hasText: "只搜最近 200 件" }).waitFor();
      recentOverride = null;

      // ====================================================================
      // 3. 全局搜索：Ctrl/⌘K、顶栏按钮、焦点还原、守门、三组 ≤4、同义词、IME、急停
      // ====================================================================
      await open("/?p=works");
      // 在输入框中按 Ctrl+K 不得打开全局搜索
      await page.getByTestId("works-search-input").focus();
      await page.keyboard.press("Control+k");
      assert.equal(await page.getByTestId("global-search-modal").count(), 0, "焦点在输入框时 Ctrl+K 不得弹出全局搜索");

      // 在首页按 Ctrl+K 开关、焦点还原
      await open("/");
      await page.getByTestId("top-search-btn").focus();
      await page.keyboard.press("Control+k");
      const gModal = page.getByTestId("global-search-modal");
      const gInput = page.getByTestId("global-search-input");
      await gModal.waitFor();
      assert.equal(await gInput.evaluate((el) => document.activeElement === el), true, "打开后自动聚焦搜索框");
      assert.equal(await gInput.evaluate((el) => getComputedStyle(el).outlineStyle), "none", "全局搜索框无双焦点圈");
      await assertEstopHitTestable(page, "全局搜索打开期间");

      // 再按 Ctrl+K 关闭并还原焦点
      await page.keyboard.press("Control+k");
      await gModal.waitFor({ state: "detached" });
      assert.equal(await page.evaluate(() => document.activeElement?.id), "nav-search", "关闭后焦点回到原处");

      // Meta+K 打开 + Esc 关闭还原焦点
      await page.keyboard.press("Meta+k");
      await gModal.waitFor();
      await page.keyboard.press("Escape");
      await gModal.waitFor({ state: "detached" });
      assert.equal(await page.evaluate(() => document.activeElement?.id), "nav-search", "Esc 关闭后焦点回到原处");

      // 有弹窗或审批窗时，Ctrl+K 不得盖住它们
      await page.locator("#nav-hardware-status").click();
      await page.locator("#conn-channel-serial").waitFor();
      await page.keyboard.press("Control+k");
      assert.equal(await gModal.count(), 0, "设备连接弹窗开着时 Ctrl+K 不得盖住它");
      await page.keyboard.press("Escape");

      // 审批窗开着时，Ctrl+K 不得盖住它（新待批请求到达后审批窗会自动弹出）
      st.approvals = [{
        approval_id: "appr-1",
        status: "pending",
        tool_name: "laser_workflow_tool",
        summary: "测试审批",
        expires_at: Math.floor(Date.now() / 1000) + 120,
      }];
      await page.evaluate(() => window.dispatchEvent(new Event("moss:job-wakeup")));
      await page.locator('[data-modal-layer="sheet"][style*="--m-z-approval"], [role="dialog"]').first().waitFor({ timeout: 10_000 });
      await page.keyboard.press("Control+k");
      assert.equal(await gModal.count(), 0, "审批窗开着时 Ctrl+K 不得盖住它");
      st.approvals = [];
      await page.keyboard.press("Escape");
      await page.locator('[data-modal-layer="sheet"]').waitFor({ state: "detached", timeout: 5_000 });

      // 同义词与每组 ≤ 4 条验证
      await page.getByTestId("top-search-btn").click();
      await gModal.waitFor();
      await gInput.fill("木头");
      await page.locator('[data-testid="global-search-group-materials"]').waitFor();
      const matItems = page.locator('[data-testid="global-search-item"][data-group="materials"]');
      const workItems = page.locator('[data-testid="global-search-item"][data-group="works"]');
      await workItems.first().waitFor(); // 作品晚到会改变默认选中的是哪一条
      assert.equal(await matItems.count(), 4, "搜木头命中 5 种木质材料时每组严格限 4 条");
      assert.ok((await workItems.count()) <= 4, "作品组同样严格限 4 条");
      assert.match(await matItems.first().innerText(), /椴木|竹板|胡桃木/);

      // 键盘 ↑↓ 移动高亮 + 中文输入法组词按回车不触发打开
      assert.equal(await page.getByTestId("global-search-item").nth(0).getAttribute("aria-selected"), "true");
      await page.keyboard.press("ArrowDown");
      assert.equal(await page.getByTestId("global-search-item").nth(1).getAttribute("aria-selected"), "true");
      await page.keyboard.press("ArrowUp");
      assert.equal(await page.getByTestId("global-search-item").nth(0).getAttribute("aria-selected"), "true");

      // 模拟中文输入法组词态：compositionstart 后按 Enter 不触发打开
      await gInput.evaluate((el) => {
        el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "m" }));
        el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", isComposing: true, keyCode: 229, bubbles: true, cancelable: true }));
      });
      assert.equal(await gModal.count(), 1, "中文输入法组词按回车绝不触发打开或关闭浮层");

      // 结束组词后按回车打开当前选中的作品（只回填出预览）
      await gInput.evaluate((el) => {
        el.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "木头" }));
      });
      await page.keyboard.press("Enter");
      await gModal.waitFor({ state: "detached" });
      await page.getByTestId("make-sheet").waitFor();
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      // 选中材料 → 打开材料页对应材料
      await page.getByTestId("top-search-btn").click();
      await gInput.fill("胡桃木");
      await page.locator('[data-testid="global-search-item"][data-group="materials"]').first().click();
      await page.locator('[data-testid="material-detail-page"][data-material-name="胡桃木"]').waitFor();

      // ====================================================================
      // 4. 逐条验证“页面和设置”的每一条结果都能真打开到对应位置
      // ====================================================================
      const pageCases = [
        {
          query: "连不上",
          entryId: "connect-laser",
          verify: async () => {
            await page.locator("#conn-channel-serial").waitFor();
            await page.keyboard.press("Escape");
            await page.locator("#conn-channel-serial").waitFor({ state: "detached" });
          },
        },
        {
          query: "移动激光头",
          entryId: "laser-jog",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/device/laser/jog");
            await page.getByRole("dialog", { name: "移动激光头" }).waitFor();
            await page.keyboard.press("Escape");
          },
        },
        {
          query: "密钥",
          entryId: "settings-ai",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/settings/ai");
            await page.getByTestId("key-manager-page").waitFor();
          },
        },
        {
          query: "夜间",
          entryId: "settings-general",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/settings");
            await page.getByTestId("settings-theme-segmented").waitFor();
          },
        },
        {
          query: "让它刻得更准",
          entryId: "laser-fix",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/device/laser/fix");
            await page.getByTestId("fine-cal-page").waitFor();
          },
        },
        {
          query: "机器实时状态",
          entryId: "laser-live",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/device/laser/live");
            await page.getByRole("dialog", { name: "机器实时状态" }).waitFor();
            await page.keyboard.press("Escape");
          },
        },
        {
          query: "发送记录和 G 码",
          entryId: "laser-log",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/device/laser/log");
            await page.getByRole("dialog").first().waitFor();
            await page.keyboard.press("Escape");
          },
        },
        {
          query: "立体看看",
          entryId: "device-twin",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/device/twin");
          },
        },
        {
          query: "画板",
          entryId: "draw-board",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/draw");
            await page.locator("#draw-keepalive:not([aria-hidden='true'])").waitFor();
          },
        },
        {
          query: "全部作品",
          entryId: "all-works",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/" && location.search === "?p=works");
            await page.locator('[data-page="works"]').waitFor();
          },
        },
        {
          query: "用手机控制",
          entryId: "settings-phone",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/settings/phone");
          },
        },
        {
          query: "导出到哪里",
          entryId: "settings-out",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/settings/out");
            await page.getByTestId("settings-export-location").waitFor();
          },
        },
        {
          query: "软件更新",
          entryId: "settings-update",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/settings/update");
          },
        },
        {
          query: "高级设置",
          entryId: "settings-advanced",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/settings/advanced");
          },
        },
        {
          query: "小智",
          entryId: "device-voice",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/device/voice");
          },
        },
        {
          query: "小智用什么模型",
          entryId: "device-voice-model",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/device/voice/model");
          },
        },
        {
          query: "摄像头",
          entryId: "device-camera",
          verify: async () => {
            await page.waitForFunction(() => location.pathname === "/device/camera");
          },
        },
      ];

      for (const tc of pageCases) {
        await page.getByTestId("top-search-btn").click();
        await gModal.waitFor();
        await gInput.fill(tc.query);
        const item = page.locator(`[data-testid="global-search-item"][data-entry-id="${tc.entryId}"]`);
        await item.waitFor({ timeout: 5_000 });
        await item.click();
        await gModal.waitFor({ state: "detached" });
        await tc.verify();
      }

      // 全程安全断言：所有拖放、作品搜索、全局搜索与打开页面过程 0 次发送或运动请求
      assertNoMotionOrSendPosts(st.posts, "桌面端全流程");

      // 最后验证打开全局搜索时直接按顶栏急停，立即收起搜索并发一次 emergency_stop
      await open("/");
      await page.getByTestId("top-search-btn").click();
      await gModal.waitFor();
      await page.locator("#nav-estop").click();
      await gModal.waitFor({ state: "detached" });
      await page.getByTestId("app-dialog").filter({ hasText: "已发送急停" }).waitFor();
      await page.keyboard.press("Escape");

      assert.deepEqual(st.errors, [], "桌面端全程无未捕获异常");
    } finally {
      await context.close();
    }
  }

  // ========================================================================
  // 2. 手机端（竖放、小屏、横放）：无拖放遮罩、顶栏图标按钮放得下且 ≥44px、作品搜索无溢出
  // ========================================================================
  for (const size of ["portrait", "small", "landscape"]) {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: PHONES[size],
      touch: true,
      theme: "light",
      handler(reqPath) {
        if (reqPath.endsWith("/material-lab/bootstrap")) {
          return { materials: { power_scale: 1000, materials: SAMPLE_MATERIALS } };
        }
        return null;
      },
    });
    try {
      st.recent = makeWorks(st);
      await open("/");
      await dispatchFileDrag(page, "dragenter", [{ name: "phone.jpg", type: "image/jpeg" }]);
      assert.equal(await page.getByTestId("home-drop-overlay").count(), 0, "手机端不显示拖放遮罩");

      const searchBtn = page.getByTestId("top-search-btn");
      await searchBtn.waitFor();
      const box = await searchBtn.boundingBox();
      assert.ok(box && box.width >= 44 && box.height >= 44, `手机顶栏搜索按钮触摸区域 ≥ 44px (${JSON.stringify(box)})`);
      const overflowHome = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      assert.ok(overflowHome <= 1, `手机首页无横向溢出 (${overflowHome})`);
      await assertEstopHitTestable(page, "手机首页");

      await searchBtn.click();
      await page.getByTestId("global-search-modal").waitFor();
      await assertEstopHitTestable(page, "手机全局搜索");
      await page.getByTestId("global-search-input").fill("密钥");
      await page.locator('[data-testid="global-search-item"][data-entry-id="settings-ai"]').click();
      await page.waitForFunction(() => location.pathname === "/settings/ai");

      await open("/?p=works");
      await page.getByTestId("works-search-input").fill("杯垫");
      await waitUntil(async () => await page.getByTestId("work-item").count() === 2, "手机作品页搜「杯垫」得到 2 件");
      const overflowWorks = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      assert.ok(overflowWorks <= 1, `手机作品页无横向溢出 (${overflowWorks})`);

      assertNoMotionOrSendPosts(st.posts, "手机端全流程");
      assert.deepEqual(st.errors, [], "手机端全程无未捕获异常");
    } finally {
      await context.close();
    }
  }

  // ========================================================================
  // 3. 首页「刻张照片 / 打开文件」直选文件（A-09，结构-2）：
  //    三种文件分流、取消留首页、重选同一文件、不支持格式提示、未刻草稿续编与弹层内换文件、旧地址兜底、手机可用、零自动开刻
  // ========================================================================
  {
    const TINY_PNG = Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
      "base64",
    );
    let uploadCalls = 0;
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      handler(reqPath, body) {
        if (reqPath.endsWith("/material-lab/bootstrap")) {
          return { materials: { power_scale: 1000, materials: SAMPLE_MATERIALS } };
        }
        if (reqPath === "/api/upload/raw") {
          uploadCalls += 1;
          return { file_path: `uploads/picked-${uploadCalls}` };
        }
        if (reqPath === "/api/workflow" && body.action === "recent") {
          return { workflows: [] };
        }
        return null;
      },
    });
    try {
      await open("/");
      await page.getByTestId("home-make-image").waitFor();

      // (a) 取消选择（filechooser 不设文件）：留在首页，弹层不打开，无残留状态
      const [cancelChooser] = await Promise.all([
        page.waitForEvent("filechooser"),
        page.getByTestId("home-make-image").click(),
      ]);
      await cancelChooser.setFiles([]);
      await page.waitForTimeout(150);
      assert.equal(await page.getByTestId("make-sheet").count(), 0, "取消选照片应留在首页，不打开空弹层");
      assert.equal(uploadCalls, 0);

      // (b) 选不支持格式：沿用现有提示弹窗，留在首页不弹空 MakeSheet
      const [badChooser] = await Promise.all([
        page.waitForEvent("filechooser"),
        page.getByTestId("home-make-gcode").click(),
      ]);
      await badChooser.setFiles({ name: "notes.docx", mimeType: "application/octet-stream", buffer: Buffer.from("x") });
      const badDlg = page.getByTestId("app-dialog").filter({ hasText: "不支持的文件格式" });
      await badDlg.waitFor({ timeout: 5_000 });
      await page.keyboard.press("Escape");
      await badDlg.waitFor({ state: "detached" });
      assert.equal(await page.getByTestId("make-sheet").count(), 0, "不支持格式不得打开空弹层");
      assert.equal(uploadCalls, 0);

      // (c) 打开文件选 SVG / DXF：直接本地清洗转画板，零上传且绝不闪一下空弹层
      for (const vec of [
        { name: "badge.svg", mimeType: "image/svg+xml", buffer: Buffer.from(SIMPLE_SVG, "utf8") },
        { name: "bracket.dxf", mimeType: "", buffer: Buffer.from(SIMPLE_DXF, "utf8") },
      ]) {
        await open("/");
        await page.getByTestId("home-make-gcode").waitFor();
        await page.evaluate(() => {
          window.__flashed = false;
          window.__obs = new MutationObserver(() => {
            if (document.querySelector('[data-testid="make-sheet"]')) window.__flashed = true;
          });
          window.__obs.observe(document.body, { subtree: true, childList: true });
        });
        const [vecChooser] = await Promise.all([
          page.waitForEvent("filechooser"),
          page.getByTestId("home-make-gcode").click(),
        ]);
        await vecChooser.setFiles(vec);
        await page.waitForFunction(() => location.pathname === "/draw", null, { timeout: 8_000 });
        const flashed = await page.evaluate(() => {
          window.__obs?.disconnect();
          return Boolean(window.__flashed);
        });
        assert.equal(flashed, false, `首页选 ${vec.name} 直达画板期间不得闪现空弹层`);
        assert.equal(uploadCalls, 0, `${vec.name} 绝不上传后端`);
      }

      // (d) 刻张照片选图 → 带图打开弹层 → 收起草稿 → 再点卡片直接续编（不弹 filechooser）→ 弹层内可重选同一文件换图
      await open("/");
      await page.getByTestId("home-make-image").waitFor();
      const [imgChooser] = await Promise.all([
        page.waitForEvent("filechooser"),
        page.getByTestId("home-make-image").click(),
      ]);
      await imgChooser.setFiles({ name: "cat.png", mimeType: "image/png", buffer: TINY_PNG });
      await page.locator('[data-testid="make-sheet"][data-make-tool="image"]').waitFor();
      await page.waitForFunction(() => document.querySelector('[data-testid="make-sheet"]')?.innerText.includes("cat.png"));
      assert.equal(uploadCalls, 1);

      // 收起弹层，此时有未刻完的照片草稿
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      let unexpectedChooser = false;
      const onUnexpectedChooser = () => { unexpectedChooser = true; };
      page.on("filechooser", onUnexpectedChooser);
      await page.getByTestId("home-make-image").click();
      await page.locator('[data-testid="make-sheet"][data-make-tool="image"]').waitFor();
      await page.waitForTimeout(150);
      page.off("filechooser", onUnexpectedChooser);
      assert.equal(unexpectedChooser, false, "已有未刻照片草稿时再点卡片应直接续编，不得重复弹选文件");

      // 在弹层内点「换一张」重选同一个文件 cat.png 仍可触发上传
      const [reImgChooser] = await Promise.all([
        page.waitForEvent("filechooser"),
        page.getByTestId("make-sheet").getByText("换一张").click(),
      ]);
      await reImgChooser.setFiles({ name: "cat.png", mimeType: "image/png", buffer: TINY_PNG });
      await page.waitForFunction((n) => n >= 2, null).catch(() => {});
      await page.waitForTimeout(250);
      assert.equal(uploadCalls, 2, "弹层内重选同一文件 cat.png 必须再次触发载入");
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      // (e) 打开文件选 G 码 → 带文件打开弹层 → 收起草稿 → 再点卡片直接续编
      const [gcChooser] = await Promise.all([
        page.waitForEvent("filechooser"),
        page.getByTestId("home-make-gcode").click(),
      ]);
      await gcChooser.setFiles({ name: "plate.gcode", mimeType: "text/plain", buffer: Buffer.from(SAMPLE_GCODE, "utf8") });
      await page.locator('[data-testid="make-sheet"][data-make-tool="file"]').waitFor();
      await page.waitForFunction(() => document.querySelector('[data-testid="make-sheet"]')?.innerText.includes("plate.gcode"));
      assert.equal(uploadCalls, 3);
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      let unexpectedFileChooser = false;
      const onUnexpectedFileChooser = () => { unexpectedFileChooser = true; };
      page.on("filechooser", onUnexpectedFileChooser);
      await page.getByTestId("home-make-gcode").click();
      await page.locator('[data-testid="make-sheet"][data-make-tool="file"]').waitFor();
      await page.waitForTimeout(150);
      page.off("filechooser", onUnexpectedFileChooser);
      assert.equal(unexpectedFileChooser, false, "已有未刻 G 码草稿时再点卡片应直接续编");
      await page.keyboard.press("Escape");

      // (f) 旧地址 /?p=workbench&tool=image 与 tool=gcode 无点击手势，仍直接打开弹层
      await open("/?p=workbench&tool=image");
      await page.locator('[data-testid="make-sheet"][data-make-tool="image"]').waitFor();
      await open("/?p=workbench&tool=gcode");
      await page.locator('[data-testid="make-sheet"][data-make-tool="file"]').waitFor();

      assertNoMotionOrSendPosts(st.posts, "首页直选文件全流程");
      assert.deepEqual(st.errors, [], "首页直选文件全程无异常");
    } finally {
      await context.close();
    }
  }

  // 触屏手机端同样能在同一次点击内直接唤起系统文件选择器
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: PHONES.portrait,
      touch: true,
      theme: "light",
      handler(reqPath) {
        if (reqPath === "/api/upload/raw") return { file_path: "uploads/mobile-1.gcode" };
        return null;
      },
    });
    try {
      await open("/");
      await page.getByTestId("home-make-gcode").waitFor();
      const [mobChooser] = await Promise.all([
        page.waitForEvent("filechooser"),
        page.getByTestId("home-make-gcode").click(),
      ]);
      await mobChooser.setFiles({ name: "mobile.gcode", mimeType: "text/plain", buffer: Buffer.from(SAMPLE_GCODE, "utf8") });
      await page.locator('[data-testid="make-sheet"][data-make-tool="file"]').waitFor();
      await page.waitForFunction(() => document.querySelector('[data-testid="make-sheet"]')?.innerText.includes("mobile.gcode"));
      assertNoMotionOrSendPosts(st.posts, "手机直选文件");
      assert.deepEqual(st.errors, [], "手机直选文件无异常");
    } finally {
      await context.close();
    }
  }

  console.log("OPEN_DROP_SEARCH_BROWSER_TEST=PASS");
} finally {
  await env.close();
}

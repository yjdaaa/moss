// 慢速平板与迟到远端场景的画板首次居中浏览器回归（从 tablet-layout.browser.mjs 拆分）：
// - 保留 1 / 4 / 8 / 14 倍四档 CPU 限速覆盖，避免单项测试在慢机器上触发 300 秒总时限；
// - 验证首次进画板居中、用户平移后切页/旋转不拉回、迟到 /api/draw/state 2 秒内暂显材料板；
// - 电脑端默认视口上的迟到场景恢复后自动居中一次；场景返回前用户已平移则不再移动视口。
// Run: node scripts/test-frontend-browser.mjs tests/tablet-draw-slow.browser.mjs
import assert from "node:assert/strict";
import { openApp, openAppEnv } from "./_appFixture.mjs";
import { formatDrawGeometry, readDrawBoardGeometry, waitForDrawBoardInStageAndStable } from "./_tabletDrawHelpers.mjs";

const isCi = Boolean(process.env.CI || process.env.GITHUB_ACTIONS);
// CI 2-vCPU 机器上每档限速各跑 1 次（完整覆盖 1x/4x/8x/14x 四档），本地跑 2 次。
const ATTEMPTS_PER_RATE = isCi ? 1 : 2;
const CPU_RATES = [1, 4, 8, 14];

const env = await openAppEnv();
try {
  // ========== 1. 慢速平板（1/4/8/14 倍 CPU 限速）首次进画板居中与用户平移后不拉回 ==========
  for (const rate of CPU_RATES) {
    for (let attempt = 1; attempt <= ATTEMPTS_PER_RATE; attempt += 1) {
      const { context, page, st, open } = await openApp(env, {
        kind: "local",
        viewport: { width: 1024, height: 768 },
        touch: true,
        theme: "light",
      });
      try {
        page.setDefaultTimeout(20_000);
        await open("/settings");
        const cdp = await context.newCDPSession(page);
        if (rate > 1) {
          await cdp.send("Emulation.setCPUThrottlingRate", { rate });
        }
        await open("/draw");
        await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 20_000 });
        const label = `慢平板 ${rate}x #${attempt}`;
        const firstReady = await readDrawBoardGeometry(page);
        const firstDiag = formatDrawGeometry(firstReady);
        assert.equal(firstReady.inStage, true, `${label}：data-ready=true 首帧整块材料板须已在画面内（${firstDiag}）`);
        assert.ok(
          firstReady.centerDx <= firstReady.stageW * 0.12,
          `${label}：data-ready=true 首帧材料板须居中而非偏左（dx=${firstReady.centerDx.toFixed(1)}，${firstDiag}）`,
        );
        const settled = await waitForDrawBoardInStageAndStable(page, label, { timeoutMs: 12_000 });
        const settledDiag = formatDrawGeometry(settled);
        assert.ok(
          settled.centerDx <= settled.stageW * 0.12,
          `${label}：稳定后材料板仍须保持居中（dx=${settled.centerDx.toFixed(1)}，${settledDiag}）`,
        );

        // 在 8x 最后一轮顺带验证：用户主动平移画布后，后续预览落定、切走再回来、旋转屏幕均绝不再把视图抢回中心
        if (rate === 8 && attempt === ATTEMPTS_PER_RATE) {
          const stBox = settled.stage;
          await page.mouse.move(stBox.left + stBox.width / 2, stBox.top + stBox.height / 2);
          await page.mouse.wheel(320, 140);
          await page.waitForTimeout(200);
          const panned = await readDrawBoardGeometry(page);
          assert.ok(
            panned.centerDx > panned.stageW * 0.22,
            `用户主动平移后材料板应离开画面中心（实测 dx=${panned.centerDx.toFixed(1)}）`,
          );
          const pannedCenterX = (panned.board.left + panned.board.right) / 2;
          await page.evaluate(() => {
            history.pushState({}, "", "/settings");
            dispatchEvent(new PopStateEvent("popstate"));
          });
          await page.locator("#draw-keepalive").waitFor({ state: "hidden" });
          await page.evaluate(() => {
            history.pushState({}, "", "/draw");
            dispatchEvent(new PopStateEvent("popstate"));
          });
          await page.locator("#draw-keepalive").waitFor({ state: "visible" });
          await page.waitForTimeout(200);
          const afterSwitch = await readDrawBoardGeometry(page);
          const afterSwitchCenterX = (afterSwitch.board.left + afterSwitch.board.right) / 2;
          assert.ok(
            Math.abs(afterSwitchCenterX - pannedCenterX) <= 4,
            `切页再回画板不得把用户平移过的画布拉回中心（beforeCenterX=${pannedCenterX.toFixed(1)}, afterCenterX=${afterSwitchCenterX.toFixed(1)}）`,
          );
          await page.setViewportSize({ width: 820, height: 1180 });
          await page.waitForFunction(() => document.documentElement.classList.contains("is-tablet-portrait"));
          await page.setViewportSize({ width: 1024, height: 768 });
          await page.waitForFunction(() => document.documentElement.classList.contains("is-tablet-landscape"));
          await page.waitForTimeout(200);
          const afterRotate = await readDrawBoardGeometry(page);
          assert.ok(
            afterRotate.centerDx > afterRotate.stageW * 0.2,
            `旋转屏幕后仍保留用户平移后的视图，不得重跑首次居中（dx=${afterRotate.centerDx.toFixed(1)}）`,
          );
        }

        if (rate > 1) {
          await cdp.send("Emulation.setCPUThrottlingRate", { rate: 1 });
        }
        assert.deepEqual(st.errors, [], `${label} 无页面异常`);
      } finally {
        await context.close();
      }
    }
  }

  // ========== 2. 远端场景尚在恢复途中用户已主动平移画布时，恢复完成后绝不再抢回中心 ==========
  {
    let releaseState = null;
    const stateGate = new Promise((resolve) => {
      releaseState = resolve;
    });
    const delayedScene = JSON.stringify({
      version: 1,
      elements: [{
        id: "rect-delayed",
        type: "rectangle",
        x: 100,
        y: 200,
        width: 140,
        height: 90,
        angle: 0,
        strokeColor: "#1971c2",
        backgroundColor: "#1971c2",
        fillStyle: "solid",
        strokeWidth: 2,
        strokeStyle: "solid",
        roughness: 0,
        opacity: 100,
        groupIds: [],
        frameId: null,
        roundness: null,
        seed: 11,
        version: 1,
        versionNonce: 1,
        isDeleted: false,
        boundElements: null,
        updated: 1,
        link: null,
        locked: false,
      }],
      appState: { viewBackgroundColor: "transparent" },
      files: {},
      filesDropped: false,
    });
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: { width: 1024, height: 768 },
      touch: true,
      theme: "light",
      handler: async (p) => {
        if (p === "/api/draw/state") {
          await stateGate;
          return { exists: true, scene: delayedScene, last_preview: null, form: { material: "椴木", thickness_mm: "3" } };
        }
        return null;
      },
    });
    try {
      await open("/draw");
      await page.locator(".excalidraw canvas.interactive").waitFor({ timeout: 15_000 });
      const stageRect = await page.getByTestId("draw-stage").boundingBox();
      await page.mouse.move(stageRect.x + stageRect.width / 2, stageRect.y + stageRect.height / 2);
      await page.mouse.wheel(220, 120);
      await page.waitForTimeout(120);
      releaseState();
      await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 15_000 });
      await page.waitForTimeout(250);
      const afterHydrate = await readDrawBoardGeometry(page);
      assert.ok(
        afterHydrate.centerDx > afterHydrate.stageW * 0.25,
        `恢复途中用户已平移画布后，远端恢复完成不得再把视图抢回中心（实测 dx=${afterHydrate.centerDx.toFixed(1)}）`,
      );
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 3. 电脑鼠标端保持原有视图位置，不执行触屏首次自动居中 ==========
  {
    const offCenterDesktopScene = JSON.stringify({
      version: 1,
      elements: [{
        id: "rect-desk",
        type: "rectangle",
        x: 100,
        y: 200,
        width: 140,
        height: 90,
        angle: 0,
        strokeColor: "#1971c2",
        backgroundColor: "#1971c2",
        fillStyle: "solid",
        strokeWidth: 2,
        strokeStyle: "solid",
        roughness: 0,
        opacity: 100,
        groupIds: [],
        frameId: null,
        roundness: null,
        seed: 11,
        version: 1,
        versionNonce: 1,
        isDeleted: false,
        boundElements: null,
        updated: 1,
        link: null,
        locked: false,
      }],
      appState: { viewBackgroundColor: "transparent", scrollX: -260, scrollY: -120, zoom: { value: 1 } },
      files: {},
      filesDropped: false,
    });
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1280, height: 800 },
      touch: false,
      theme: "light",
      handler: (p) => {
        if (p === "/api/draw/state") {
          return { exists: true, scene: offCenterDesktopScene, last_preview: null, form: { material: "椴木", thickness_mm: "3" } };
        }
        return null;
      },
    });
    try {
      await open("/draw");
      await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 15_000 });
      await page.waitForTimeout(300);
      const deskGeom = await readDrawBoardGeometry(page);
      assert.ok(
        deskGeom.centerDx > 400,
        `电脑鼠标端首次进入画板应保留存档视口，不得自动居中（实测 dx=${deskGeom.centerDx.toFixed(1)}）`,
      );
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 4. /api/draw/state 迟迟不响应时，电脑端与触屏端均在 2 秒内暂对齐显示材料板 ==========
  {
    const makeLateOffCenterScene = (id) =>
      JSON.stringify({
        version: 1,
        elements: [{
          id,
          type: "rectangle",
          x: 1400,
          y: 950,
          width: 160,
          height: 100,
          angle: 0,
          strokeColor: "#1971c2",
          backgroundColor: "#1971c2",
          fillStyle: "solid",
          strokeWidth: 2,
          strokeStyle: "solid",
          roughness: 0,
          opacity: 100,
          groupIds: [],
          frameId: null,
          roundness: null,
          seed: 19,
          version: 1,
          versionNonce: 1,
          isDeleted: false,
          boundElements: null,
          updated: 1,
          link: null,
          locked: false,
        }],
        appState: { viewBackgroundColor: "transparent", scrollX: 0, scrollY: 0, zoom: { value: 1 } },
        files: {},
        filesDropped: false,
      });

    let releaseDeskState = null;
    const deskStateGate = new Promise((resolve) => {
      releaseDeskState = resolve;
    });
    const deskApp = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1280, height: 800 },
      touch: false,
      theme: "light",
      handler: async (p) => {
        if (p === "/api/draw/state") {
          await deskStateGate;
          return {
            exists: true,
            scene: makeLateOffCenterScene("rect-late-desk"),
            last_preview: null,
            form: { material: "椴木", thickness_mm: "3" },
          };
        }
        return null;
      },
    });
    try {
      await deskApp.open("/draw");
      await deskApp.page.locator(".excalidraw canvas.interactive").waitFor({ timeout: 15_000 });
      const t0Desk = Date.now();
      await deskApp.page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 2000 });
      const deskAppearMs = Date.now() - t0Desk;
      const deskProv = await readDrawBoardGeometry(deskApp.page);
      assert.equal(deskProv.inStage, true, `电脑端 /api/draw/state 挂起时暂显板子须在画面内（${formatDrawGeometry(deskProv)}）`);
      assert.ok(deskAppearMs <= 2000, `电脑端材料板须在 2s 内出现（实际 ${deskAppearMs}ms）`);

      releaseDeskState();
      await deskApp.page.waitForFunction(
        () => (localStorage.getItem("moss.draw.scene.v1") || "").includes("rect-late-desk"),
        null,
        { timeout: 5000 },
      );
      await deskApp.page.waitForFunction(() => {
        const stage = document.querySelector('[data-testid="draw-stage"]')?.getBoundingClientRect();
        const board = document.querySelector('[data-testid="draw-board"]')?.getBoundingClientRect();
        if (!stage || !board || stage.width <= 0 || board.width <= 0) return false;
        const centerDx = Math.abs((board.left + board.right) / 2 - (stage.left + stage.right) / 2);
        return centerDx <= stage.width * 0.12;
      }, null, { timeout: 5000 });
      const deskAfter = await readDrawBoardGeometry(deskApp.page);
      assert.ok(
        deskAfter.centerDx <= deskAfter.stageW * 0.12,
        `电脑端迟到场景恢复后自动居中一次（实测 dx=${deskAfter.centerDx.toFixed(1)}）`,
      );
      assert.deepEqual(deskApp.st.errors, []);
    } finally {
      releaseDeskState?.();
      await deskApp.context.close();
    }

    let releaseTouchState = null;
    const touchStateGate = new Promise((resolve) => {
      releaseTouchState = resolve;
    });
    let releaseHangWorkflow = null;
    const hangWorkflowGate = new Promise((resolve) => {
      releaseHangWorkflow = resolve;
    });
    const touchApp = await openApp(env, {
      kind: "local",
      viewport: { width: 1024, height: 768 },
      touch: true,
      theme: "light",
      handler: async (p, body) => {
        if (p === "/api/draw/state") {
          await touchStateGate;
          return {
            exists: true,
            scene: makeLateOffCenterScene("rect-late-touch"),
            last_preview: JSON.stringify({ workflowId: "wf-hang-1", sceneRev: "rect-late-touch:1:1", formSig: "{}" }),
            form: { material: "椴木", thickness_mm: "3" },
          };
        }
        if (p === "/api/workflow" && body?.action === "status" && body?.workflow_id === "wf-hang-1") {
          await hangWorkflowGate;
          return null;
        }
        return null;
      },
    });
    try {
      await touchApp.open("/draw");
      await touchApp.page.locator(".excalidraw canvas.interactive").waitFor({ timeout: 15_000 });
      const t0Touch = Date.now();
      await touchApp.page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 2000 });
      const touchAppearMs = Date.now() - t0Touch;
      const touchProv = await readDrawBoardGeometry(touchApp.page);
      assert.equal(touchProv.inStage, true, `触屏端 /api/draw/state 挂起时暂显板子须在画面内（${formatDrawGeometry(touchProv)}）`);
      assert.ok(touchAppearMs <= 2000, `触屏端材料板须在 2s 内出现（实际 ${touchAppearMs}ms）`);

      releaseTouchState();
      await touchApp.page.waitForFunction(
        () => (localStorage.getItem("moss.draw.scene.v1") || "").includes("rect-late-touch"),
        null,
        { timeout: 5000 },
      );
      const touchRestored = await waitForDrawBoardInStageAndStable(touchApp.page, "触屏迟到场景重居中", { timeoutMs: 5000 });
      assert.ok(
        touchRestored.centerDx <= touchRestored.stageW * 0.12,
        `触屏端迟到偏心图形恢复后须重新居中（dx=${touchRestored.centerDx.toFixed(1)}，${formatDrawGeometry(touchRestored)}）`,
      );
      await touchApp.page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
      const alignDiff = await touchApp.page.evaluate(() => {
        const stage = document.querySelector('[data-testid="draw-stage"]').getBoundingClientRect();
        const board = document.querySelector('[data-testid="draw-board"]').getBoundingClientRect();
        const scene = JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}");
        const el = (scene.elements || []).find((item) => item.id === "rect-late-touch");
        const z = scene.appState.zoom.value;
        const rectCx = stage.left + (el.x + el.width / 2 + scene.appState.scrollX) * z;
        const rectCy = stage.top + (el.y + el.height / 2 + scene.appState.scrollY) * z;
        const boardCx = (board.left + board.right) / 2;
        const boardCy = (board.top + board.bottom) / 2;
        return Math.hypot(rectCx - boardCx, rectCy - boardCy);
      });
      assert.ok(alignDiff <= 2, `触屏端迟到图形恢复后图案中心须与材料板中心对齐（误差 ${alignDiff.toFixed(2)}px）`);
      assert.deepEqual(touchApp.st.errors, []);
    } finally {
      releaseTouchState?.();
      releaseHangWorkflow?.();
      await touchApp.context.close();
    }
  }

  // ========== 5. 电脑端：场景返回前用户已平移画布，恢复后不再移动视口 ==========
  // 触屏端的等价保护在第 2 节（kind=local, touch=true），不覆盖电脑端这条路径。
  {
    let releaseState = null;
    const stateGate = new Promise((resolve) => {
      releaseState = resolve;
    });
    const delayedScene = JSON.stringify({
      version: 1,
      elements: [{
        id: "rect-desk-user-pan",
        type: "rectangle",
        x: 1400,
        y: 950,
        width: 160,
        height: 100,
        angle: 0,
        strokeColor: "#1971c2",
        backgroundColor: "#1971c2",
        fillStyle: "solid",
        strokeWidth: 2,
        strokeStyle: "solid",
        roughness: 0,
        opacity: 100,
        groupIds: [],
        frameId: null,
        roundness: null,
        seed: 23,
        version: 1,
        versionNonce: 1,
        isDeleted: false,
        boundElements: null,
        updated: 1,
        link: null,
        locked: false,
      }],
      appState: { viewBackgroundColor: "transparent", scrollX: 0, scrollY: 0, zoom: { value: 1 } },
      files: {},
      filesDropped: false,
    });
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1280, height: 800 },
      touch: false,
      theme: "light",
      handler: async (p) => {
        if (p === "/api/draw/state") {
          await stateGate;
          return { exists: true, scene: delayedScene, last_preview: null, form: { material: "椴木", thickness_mm: "3" } };
        }
        return null;
      },
    });
    try {
      await open("/draw");
      await page.locator(".excalidraw canvas.interactive").waitFor({ timeout: 15_000 });
      await page.locator('[data-testid="draw-board"][data-ready="true"]').waitFor({ timeout: 15_000 });
      const settled = await waitForDrawBoardInStageAndStable(page, "电脑端平移前暂显板", { timeoutMs: 5000 });
      const originCx = (settled.board.left + settled.board.right) / 2;
      const originCy = (settled.board.top + settled.board.bottom) / 2;
      const stageRect = await page.getByTestId("draw-stage").boundingBox();
      await page.mouse.move(stageRect.x + stageRect.width / 2, stageRect.y + stageRect.height / 2);
      await page.mouse.wheel(420, 0);
      await page.waitForFunction((startCx) => {
        const board = document.querySelector('[data-testid="draw-board"]')?.getBoundingClientRect();
        if (!board || board.width <= 0) return false;
        return Math.abs((board.left + board.right) / 2 - startCx) > 80;
      }, originCx, { timeout: 5000 });
      // 场景回来前画布没有图形，滚动停在默认 0；材料板屏幕位移就是这次平移的滚动增量。
      // 图形回来后材料板会改落到图案中心，本地存档也会先写下场景自带的滚动，两者都不能直接当视口。
      const panned = await readDrawBoardGeometry(page);
      const widthMm = Number(await page.locator('[data-testid="draw-board"]').getAttribute("data-width-mm"));
      const zoom = panned.board.width / (widthMm * 4);
      const expectScrollX = ((panned.board.left + panned.board.right) / 2 - originCx) / zoom;
      const expectScrollY = ((panned.board.top + panned.board.bottom) / 2 - originCy) / zoom;
      const patternCx = 1400 + 160 / 2;
      const patternCy = 950 + 100 / 2;
      releaseState();
      await page.waitForFunction(({ expectScrollX, expectScrollY, zoom, widthMm, patternCx, patternCy }) => {
        const stage = document.querySelector('[data-testid="draw-stage"]')?.getBoundingClientRect();
        const board = document.querySelector('[data-testid="draw-board"]')?.getBoundingClientRect();
        const stored = localStorage.getItem("moss.draw.scene.v1") || "";
        if (!stage || !board || board.width <= 0 || !stored.includes("rect-desk-user-pan")) return false;
        const afterZoom = board.width / (widthMm * 4);
        const liveScrollX = ((board.left + board.right) / 2 - stage.left) / afterZoom - patternCx;
        const liveScrollY = ((board.top + board.bottom) / 2 - stage.top) / afterZoom - patternCy;
        return Math.abs(liveScrollX - expectScrollX) <= 4
          && Math.abs(liveScrollY - expectScrollY) <= 4
          && Math.abs(afterZoom - zoom) <= 0.01;
      }, { expectScrollX, expectScrollY, zoom, widthMm, patternCx, patternCy }, { timeout: 5000 });
      const after = await readDrawBoardGeometry(page);
      const afterZoom = after.board.width / (widthMm * 4);
      const liveScrollX = ((after.board.left + after.board.right) / 2 - after.stage.left) / afterZoom - patternCx;
      const liveScrollY = ((after.board.top + after.board.bottom) / 2 - after.stage.top) / afterZoom - patternCy;
      assert.ok(
        Math.abs(liveScrollX - expectScrollX) <= 4
          && Math.abs(liveScrollY - expectScrollY) <= 4
          && Math.abs(afterZoom - zoom) <= 0.01,
        `电脑端场景返回前用户已平移过画布，恢复后不得再移动视口（期望 scroll ${expectScrollX.toFixed(1)},${expectScrollY.toFixed(1)} zoom ${zoom.toFixed(3)}，实际 ${liveScrollX.toFixed(1)},${liveScrollY.toFixed(1)} zoom ${afterZoom.toFixed(3)}）`,
      );
      assert.deepEqual(st.errors, []);
    } finally {
      releaseState?.();
      await context.close();
    }
  }

  console.log(`TABLET_DRAW_SLOW_BROWSER_TEST=PASS rates=${CPU_RATES.join(",")} attempts=${ATTEMPTS_PER_RATE}`);
} finally {
  await env.close();
}

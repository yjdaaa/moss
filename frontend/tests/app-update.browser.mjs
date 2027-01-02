// 应用内更新与启动顶栏提示条浏览器实测（2026-11-07 用户决定：默认启动自动检查更新、主界面顶栏一键跳转、桌面端与 Android 应用内更新）。
// 全部为回环假数据：不连真实设备、不请求公网 GitHub。
// Run: PLAYWRIGHT_CHANNEL=chrome node tests/app-update.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { openTestEnv } from "./_harness.mjs";

// 本机浏览器能同时编辑端口、网关与固定码。地址和配对码只作为合成输入，不能进入确认框。
async function checkSettingsDrafts(page) {
  const settingsTab = page.locator("nav.m-ftabs button", { hasText: "设置" });
  const homeTab = page.locator("nav.m-ftabs button", { hasText: "首页" });
  const back = page.getByTestId("settings-entry-general");
  const settings = page.locator('[data-page="settings"]');
  const dialog = page.getByTestId("app-dialog");
  const discard = page.getByRole("alertdialog", { name: "放弃没保存的修改？" });
  const port = page.getByPlaceholder("9666", { exact: true });
  const gateway = page.getByPlaceholder("wss://example.com/mcp/?token=...");
  const pin = page.locator("#settings-lan-static-pin");
  const drafts = [
    { name: "端口", field: port, value: "9765", original: "9666", reset: "09666", save: "保存端口", saved: "端口已保存" },
    { name: "小智网关地址", field: gateway, value: "wss://gateway.invalid/?token=mock-secret", save: "保存端点", saved: "已保存，重启后连接" },
    { name: "固定配对码", field: pin, value: "580321", save: "保存固定码", saved: "固定配对码已保存" },
  ];
  const checkPrompt = async (...names) => {
    await discard.waitFor();
    const text = await discard.innerText();
    assert.doesNotMatch(text, /gateway\.invalid|mock-secret|580321/);
    for (const { name } of drafts) {
      assert.equal(text.includes(name), names.includes(name), text);
    }
  };

  await settingsTab.click();
  for (const { name, field, value, original = "", reset = "", save, saved } of drafts) {
    const entry = page.getByTestId(field === pin ? "settings-entry-phone" : "settings-entry-advanced");
    await entry.click();
    if (field === pin) {
      await page.getByRole("button", { name: /手机连接/ }).click();
      await page.getByText(/输错次数过多，固定码暂停至/).waitFor();
      const expiry = await page.evaluate(() => new Date(2208988800000).toLocaleDateString());
      await page.getByText(expiry + " 到期", { exact: true }).waitFor();
    }
    await field.fill(value);
    await back.click();
    await discard.or(settings).waitFor();
    assert.ok(await discard.isVisible(), name + "未保存时返回必须先确认");
    await checkPrompt(name);
    if (field === port) {
      await page.locator("#nav-estop, #app-dialog-estop").last().click();
      await dialog.getByText("已发送急停").waitFor();
      await dialog.locator('[data-dialog-action="confirm"]').click();
      await dialog.waitFor({ state: "detached" });
      assert.equal(await field.inputValue(), value);
      await back.click();
      await checkPrompt(name);
    }
    await discard.locator('[data-dialog-action="cancel"]').click();
    await discard.waitFor({ state: "detached" });
    assert.equal(await field.inputValue(), value);
    if (field === gateway) {
      await port.fill("9876");
      await page.goBack();
      await checkPrompt("端口", name);
      await discard.locator('[data-dialog-action="cancel"]').click();
      await page.waitForURL("**/settings/advanced");
      assert.equal(await gateway.inputValue(), value);
      await port.fill("9765");
    }
    await homeTab.click();
    await checkPrompt(name);
    await discard.getByText("放弃并离开").click();
    await page.locator('[data-page="home"]').waitFor();
    await settingsTab.click();
    await entry.click();
    await field.waitFor();
    assert.equal(await field.inputValue(), original);
    await field.fill(value);
    await field.fill(reset);
    await back.click();
    await settings.waitFor();
    // 先输入再收到原端口，迟到的系统信息不能清掉草稿。
    let releaseInfo;
    if (field === port) {
      const ready = new Promise((resolve) => { releaseInfo = resolve; });
      await page.route("**/api/system/info", async (route) => {
        await ready;
        await route.fallback();
      });
    }
    await entry.click();
    await field.fill(value);
    if (field === port) {
      releaseInfo();
      await page.getByText("当前运行端口：9777").waitFor();
      assert.equal(await port.inputValue(), value, "系统信息返回后要保留已经输入的端口");
    }
    const saveButton = page.getByRole("button", { name: save, exact: true });
    await saveButton.click();
    await dialog.getByText("模拟保存失败").waitFor();
    await dialog.locator('[data-dialog-action="confirm"]').click();
    await back.click();
    await checkPrompt(name);
    await discard.locator('[data-dialog-action="cancel"]').click();
    assert.equal(await field.inputValue(), value);
    await saveButton.click();
    await page.getByText(saved).waitFor();
    await back.click();
    await settings.waitFor();
    await entry.click();
    await field.waitFor();
    if (field === port) await page.getByText("当前运行端口：9777").waitFor();
    assert.equal(await field.inputValue(), field === port ? value : "");
    await back.click();
    await settings.waitFor();
  }
}

const { local, newContext, close } = await openTestEnv();
try {
  async function runScenario(platform) {
    const context = await newContext({
      viewport: { width: 1360, height: 900 },
      ...(platform === "android" ? { userAgent: "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 Chrome/130.0.0.0 Mobile Safari/537.36" } : {}),
    });
    const page = await context.newPage();
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));

    const installCalls = [];
    let progressState = {
      supported: true,
      unsupported_reason: "",
      platform,
      phase: "idle",
      version: "",
      downloaded: 0,
      total: null,
      error: "",
    };

    await page.addInitScript(({ initialProgress, loopbackOrigin }) => {
      if (initialProgress.platform === "web") return;
      window.__MOCK_PROGRESS__ = { ...initialProgress };
      window.__MOCK_INSTALL_CALLS__ = [];
      window.__TAURI__ = {
        core: {
          invoke: async (cmd, args) => {
            if (cmd === "get_backend_origin") return loopbackOrigin;
            if (cmd === "get_desktop_session") {
              if (initialProgress.platform === "android") throw new Error("移动端没有桌面会话");
              return "a".repeat(64);
            }
            if (cmd === "app_update_status") {
              return { ...window.__MOCK_PROGRESS__ };
            }
            if (cmd === "app_update_install") {
              window.__MOCK_INSTALL_CALLS__.push(args);
              const ver = String(args?.tag || "v0.4.0").replace(/^[vV]/, "");
              window.__MOCK_PROGRESS__ = {
                ...window.__MOCK_PROGRESS__,
                phase: "downloading",
                version: ver,
                downloaded: 5 * 1048576,
                total: 20 * 1048576,
                error: "",
              };
              return { ...window.__MOCK_PROGRESS__ };
            }
            if (cmd === "get_export_settings") {
              return { directory: "", default_directory: "/tmp/moss-exports", ask_each_time: false, supported: initialProgress.platform !== "android" };
            }
            if (["pick_process_trace_dir", "reset_process_trace_dir", "open_process_trace_dir"].includes(cmd)) {
              return window.__MOCK_TRACE_DIRECTORY__(cmd);
            }
            throw new Error(`Unexpected Tauri command: ${cmd}`);
          },
        },
      };
    }, { initialProgress: progressState, loopbackOrigin: local.replace(/\/$/, "") });

    // n105 完整过程记录：设置页开关、确认框、占用显示与清空
    const defaultTraceDir = "/tmp/moss-runtime/logs/process-trace";
    const traceState = {
      enabled: false, bytes: 0, days: 0, settings: [], cleared: 0,
      dir: defaultTraceDir, custom_dir: null, available: true, error: null,
      picked: null, directoryError: null, directoryCalls: [], statusCalls: 0,
    };
    const traceResult = () => ({
      enabled: traceState.enabled,
      dir: traceState.dir,
      custom_dir: traceState.custom_dir,
      available: traceState.available,
      error: traceState.error,
      bytes: traceState.bytes,
      days: traceState.days,
      retention_days: 30,
    });
    await page.exposeFunction("__MOCK_TRACE_DIRECTORY__", (command) => {
      traceState.directoryCalls.push(command);
      if (traceState.directoryError) throw new Error(traceState.directoryError);
      if (command === "open_process_trace_dir") return;
      if (command === "pick_process_trace_dir" && !traceState.picked) return null;
      traceState.custom_dir = command === "reset_process_trace_dir" ? null : traceState.picked;
      traceState.dir = traceState.custom_dir || defaultTraceDir;
      traceState.available = true;
      traceState.error = null;
      return traceResult();
    });
    let preferredPort = 9666;
    const failedSaves = new Set();
    const stops = [];
    await page.route("**/*", async (route) => {
      const req = route.request();
      const url = new URL(req.url());
      if (url.pathname === "/api/system/info") {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: {
              version: "0.3.7",
              auto_check_update: true,
              check_prerelease: false,
              actual_port: platform === "web" ? 9777 : 9666,
              preferred_port: preferredPort,
              is_fallback: false,
              web_host: "127.0.0.1",
              mcp: { configured: false, connected: false, endpoint: "", endpoints: [], recent_events: [] },
              voice: null,
            },
          }),
        });
      }
      if (url.pathname === "/api/process-trace") {
        traceState.statusCalls += 1;
        const body = JSON.parse(req.postData() || "{}");
        if (body.action === "clear") {
          traceState.cleared += 1;
          traceState.bytes = 0;
          traceState.days = 0;
        }
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ success: true, result: traceResult() }),
        });
      }
      if (url.pathname === "/api/system/lan-info") {
        return route.fulfill({ json: { success: true, result: { lan_access_active: true, lan_access_saved: true, port: 9666, static_pin_set: true, static_pin_expires_at: 2208988800, static_pin_paused_until: 2100000000 } } });
      }
      if (url.pathname === "/api/safe-action") {
        stops.push(req.postDataJSON());
        return route.fulfill({ json: { success: true, result: "模拟急停已写出" } });
      }
      if (url.pathname === "/api/settings") {
        const body = JSON.parse(req.postData() || "{}");
        const key = ["web_port", "mcp_endpoint", "lan_static_pin"].find((field) => field in body);
        if (key && !failedSaves.has(key)) {
          failedSaves.add(key);
          return route.fulfill({ json: { success: false, result: "模拟保存失败" } });
        }
        if (key === "web_port") preferredPort = body.web_port;
        if ("process_trace_enabled" in body) {
          traceState.settings.push(body.process_trace_enabled);
          traceState.enabled = body.process_trace_enabled;
          if (traceState.enabled) {
            traceState.bytes = 5 * 1024 * 1024;
            traceState.days = 1;
          }
        }
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ success: true, result: "ok" }),
        });
      }
      if (url.pathname === "/api/system/check-update") {
        let bodyJson = {};
        try {
          bodyJson = JSON.parse(req.postData() || "{}");
        } catch {}
        const includePre = Boolean(bodyJson.include_prerelease);
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: {
              current_version: "0.3.7",
              latest_version: includePre ? "0.4.1-beta.1" : "0.4.0",
              has_update: true,
              prerelease: includePre,
              published_at: "2026-11-07T06:00:00Z",
              release_url: includePre
                ? "https://github.com/yjdaaa/moss/releases/tag/v0.4.1-beta.1"
                : "https://github.com/yjdaaa/moss/releases/tag/v0.4.0",
              notes: "支持桌面与 Android 软件内直接更新",
              checked_at: Math.floor(Date.now() / 1000),
            },
          }),
        });
      }
      if (url.pathname === "/api/ui/runtime-config") {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: {
              connection: {
                default_mode: "network",
                preferred_modes: ["network", "serial"],
                serial: { default_port: "", baudrate: 115200 },
                network: { default_host: "", transport: "telnet", http_port: 80, telnet_port: 23, timeout: 5 },
              },
              upload: { gcode_suffixes: [".gcode", ".nc"] },
            },
          }),
        });
      }
      if (url.pathname === "/api/ui/material-options") {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ success: true, result: { materials: [] } }),
        });
      }
      if (url.pathname === "/api/ui/serial-ports") {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ success: true, result: { ports: [], default_port: "", baudrate: 115200 } }),
        });
      }
      if (url.pathname === "/api/jobs/stop-targets") {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ success: true, result: { targets: [] } }),
        });
      }
      if (url.pathname === "/api/material-lab/recent") {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ success: true, result: { items: [] } }),
        });
      }
      if (url.pathname.startsWith("/v1/approvals")) {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ success: true, result: { approvals: [], server_time: 0, ttl_seconds: 300 } }),
        });
      }
      if (url.pathname === "/api/system/lan-access" || url.pathname === "/api/jev/status") {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ success: true, result: {} }),
        });
      }
      return route.continue();
    });

    await page.goto(local, { waitUntil: "domcontentloaded" });
    if (platform === "web") {
      await checkSettingsDrafts(page);
      assert.deepEqual(stops.map(({ action, confirmed }) => [action, confirmed]), [["emergency_stop", true]]);
      assert.deepEqual(errors, []);
      await context.close();
      return;
    }
    // 新外壳在“设置”页签上以红点提示有可用更新；点进「设置 › 软件更新」查看与安装
    await page.locator("nav.m-ftabs .m-tab-dot").waitFor({ state: "visible" });
    await page.locator("nav.m-ftabs button", { hasText: "设置" }).click();
    await page.locator('[data-testid="settings-entry-update"]').filter({ hasText: /0\.4\.0/ }).waitFor({ state: "visible" });
    await page.locator('[data-testid="settings-entry-update"]').click();
    const installBtn = page.locator("#settings-install-update-btn");
    await installBtn.waitFor({ state: "visible" });
    assert.equal(await page.locator("#settings-auto-check-update").getAttribute("aria-checked"), "true", "默认开启启动自动检查更新");

    if (platform === "macos") {
      assert.match(await installBtn.textContent(), /下载并重启更新/);
      await installBtn.click();
      await page.getByRole("button", { name: "下载并更新", exact: true }).click();
      await page.locator(".app-update-progress").waitFor({ state: "visible" });
      assert.match(await page.locator(".app-update-progress").textContent(), /正在下载 5\.0 \/ 20\.0 MB/);
    } else {
      assert.match(await installBtn.textContent(), /下载并安装更新/);
      await installBtn.click();
      await page.getByRole("button", { name: "下载并安装", exact: true }).click();
      await page.locator(".app-update-progress").waitFor({ state: "visible" });
      assert.match(await page.locator(".app-update-progress").textContent(), /正在下载 5\.0 \/ 20\.0 MB/);

      // 模拟下载验签完成并拉起 Android 系统安装器
      await page.evaluate(() => {
        window.__MOCK_PROGRESS__ = {
          ...window.__MOCK_PROGRESS__,
          phase: "installer_launched",
          downloaded: 20 * 1048576,
          total: 20 * 1048576,
        };
      });
      await page.waitForFunction(
        () => document.querySelector("#settings-install-update-btn")?.textContent?.includes("重新打开安装界面"),
      );
      assert.match(await page.locator(".app-update-progress").textContent(), /已打开系统安装界面/);

      // 再次点击无需重复弹确认框即可直接调用 app_update_install
      await installBtn.click();
      assert.equal(
        (await page.evaluate(() => window.__MOCK_INSTALL_CALLS__)).length,
        2,
        "Android 授予安装权限后再次点击应直接调用安装，无需二次确认弹窗",
      );

      // 切回已打开安装器状态后，开启预览版并检查出更新号 v0.4.1-beta.1：必须清空旧版状态并重新要求确认
      await page.evaluate(() => {
        window.__MOCK_PROGRESS__ = {
          ...window.__MOCK_PROGRESS__,
          phase: "installer_launched",
          version: "0.4.0",
        };
      });
      await page.locator("#settings-check-prerelease").click();
      await page.locator("#settings-check-update-btn").click();
      await page.waitForFunction(
        () => document.querySelector("#settings-install-update-btn")?.textContent?.includes("下载并安装更新"),
      );
      assert.equal(await page.locator(".app-update-progress").count(), 0, "切换到新版本后清除旧版安装器提示");
      await installBtn.click();
      await page.getByRole("button", { name: "下载并安装", exact: true }).click();
      installCalls.push(...(await page.evaluate(() => window.__MOCK_INSTALL_CALLS__)));
      assert.equal(installCalls.length, 3);
      assert.equal(installCalls[2]?.tag, "v0.4.1-beta.1");
    }

    if (platform === "macos") {
      // 完整过程记录移至「设置 › 高级」；打开前先弹确认框说明会保存哪些内容，取消则不保存
      await page.getByTestId("settings-entry-general").click();
      await page.getByTestId("settings-entry-close-action").click();
      await page.getByText(/完全退出会停止正在下发的任务.*紧急情况请用实体急停/).waitFor();
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="settings-entry-advanced"]').click();
      const port = page.getByPlaceholder("9666", { exact: true });
      const savePort = page.getByRole("button", { name: "保存端口" });
      await port.waitFor();
      for (const value of ["9666", "09666", "9667", "", "9666.5", "9666"]) {
        await port.fill(value);
        assert.equal(await savePort.isDisabled(), Number(value) === 9666, value);
      }
      await page.getByRole("button", { name: "完整过程记录" }).click();
      const traceBox = page.locator("#settings-process-trace");
      await traceBox.waitFor({ state: "visible" });
      assert.equal(await traceBox.isChecked(), false, "完整过程记录默认关闭");
      await page.locator("#settings-process-trace-status").getByText(/目前没有记录。只保留最近 30 天，不限大小/).waitFor();
      assert.equal(await page.locator("#settings-process-trace-clear").isDisabled(), true, "没有记录时不能清空");
      await traceBox.click();
      const traceDialog = page.locator('[data-testid="app-dialog"]');
      await traceDialog.getByText(/你对小智说话的录音/).waitFor();
      await traceDialog.getByText(/不保存任何密钥或令牌/).waitFor();
      await traceDialog.locator('[data-dialog-action="cancel"]').click();
      assert.deepEqual(traceState.settings, [], "取消确认不写设置");
      assert.equal(await traceBox.isChecked(), false);
      await traceBox.click();
      assert.equal(await traceDialog.locator('[data-dialog-action="confirm"]').innerText(), "打开记录");
      await traceDialog.locator('[data-dialog-action="confirm"]').click();
      await page.waitForFunction(() => document.querySelector("#settings-process-trace")?.checked === true);
      assert.deepEqual(traceState.settings, [true]);
      await page.locator("#settings-process-trace-status").getByText(/已记录 1 天，共 5\.0 MB/).waitFor();
      // n110 审查：折叠头摘要跟随后端保留天数，不再写死 7 天
      await page.locator("#settings-process-trace-section").getByText("已开启 · 保留 30 天").waitFor();
      await page.locator("#settings-process-trace-status").getByText("/tmp/moss-runtime/logs/process-trace").waitFor();
      // 清空要再确认；关闭开关不弹确认
      await page.locator("#settings-process-trace-clear").click();
      assert.equal(await traceDialog.locator('[data-dialog-action="confirm"]').innerText(), "清空");
      await traceDialog.locator('[data-dialog-action="confirm"]').click();
      await page.locator("#settings-process-trace-status").getByText(/目前没有记录/).waitFor();
      assert.equal(traceState.cleared, 1);

      const pickDir = page.locator("#settings-process-trace-pick");
      const resetDir = page.locator("#settings-process-trace-reset");
      const openDir = page.locator("#settings-process-trace-open");
      assert.equal(await resetDir.isDisabled(), true, "默认位置不能重复恢复默认");
      const callsBeforeCancel = traceState.statusCalls;
      await pickDir.click();
      await page.waitForFunction(() => !document.querySelector("#settings-process-trace-pick")?.disabled);
      assert.equal(traceState.statusCalls, callsBeforeCancel, "取消文件夹选择不刷新或修改位置");
      assert.equal(traceState.dir, defaultTraceDir);

      traceState.picked = "/tmp/moss-custom/moss-process-trace";
      await pickDir.click();
      await page.locator("#settings-process-trace-status").getByText(traceState.picked).waitFor();
      assert.equal(await resetDir.isDisabled(), false);
      await page.locator("#settings-process-trace-section").getByText(/旧记录留在原处，需自行清理/).waitFor();
      await openDir.click();
      await page.waitForFunction(() => !document.querySelector("#settings-process-trace-open")?.disabled);
      assert.deepEqual(traceState.directoryCalls, ["pick_process_trace_dir", "pick_process_trace_dir", "open_process_trace_dir"]);

      traceState.available = false;
      traceState.error = "所选硬盘已断开";
      await page.evaluate(() => window.dispatchEvent(new Event("focus")));
      await page.locator("#settings-process-trace-status").getByText(/所选目录当前不可用，记录已暂停/).waitFor();
      assert.equal(await openDir.isDisabled(), true);
      assert.equal(await resetDir.isDisabled(), false, "目录失联仍能恢复默认");
      assert.equal(await page.locator("#settings-process-trace-clear").isDisabled(), true);
      traceState.available = true;
      traceState.error = null;
      await page.evaluate(() => window.dispatchEvent(new Event("focus")));
      await page.waitForFunction(() => !document.querySelector("#settings-process-trace-open")?.disabled);
      assert.doesNotMatch(await page.locator("#settings-process-trace-status").textContent(), /记录已暂停/);

      traceState.directoryError = "所选目录不可写";
      await pickDir.click();
      await traceDialog.getByText("所选目录不可写").waitFor();
      await traceDialog.locator('[data-dialog-action="confirm"]').click();
      assert.equal(traceState.dir, traceState.picked, "失败保留原保存位置");
      traceState.directoryError = null;
      await resetDir.click();
      await page.locator("#settings-process-trace-status").getByText(defaultTraceDir).waitFor();
      assert.equal(await resetDir.isDisabled(), true);

      await traceBox.click();
      await page.waitForFunction(() => document.querySelector("#settings-process-trace")?.checked === false);
      assert.deepEqual(traceState.settings, [true, false]);

      // 普通浏览器没有原生目录按钮，原有开关与状态仍可使用。
      await page.evaluate(() => {
        window.__SAVED_TAURI__ = window.__TAURI__;
        delete window.__TAURI__;
        window.dispatchEvent(new Event("focus"));
      });
      await pickDir.waitFor({ state: "detached" });
      assert.equal(await traceBox.isVisible(), true);
      await page.evaluate(() => { window.__TAURI__ = window.__SAVED_TAURI__; });

      // 手机连电脑时整个分区不挂载，也不会发起记录目录请求。
      await page.evaluate(async () => {
        const { initializeBackendOrigin } = await import("/src/shared/api/authSession.js");
        await initializeBackendOrigin({ readRemote: () => "http://moss-test.invalid:9666", probe: async () => {} });
        const [{ default: { createRoot } }, { default: React }, { ProcessTraceSection }] = await Promise.all([
          import("/@id/react-dom/client"),
          import("/@id/react"),
          import("/src/features/settings/ProcessTraceSection.jsx"),
        ]);
        const mount = document.createElement("div");
        mount.id = "remote-process-trace-test";
        document.body.appendChild(mount);
        createRoot(mount).render(React.createElement(ProcessTraceSection));
        await new Promise((resolve) => requestAnimationFrame(resolve));
      });
      assert.equal(await page.locator("#remote-process-trace-test #settings-process-trace-section").count(), 0);
    } else {
      assert.equal(await page.locator("#settings-process-trace-pick").count(), 0, "Android 不提供桌面目录命令");
    }

    if (installCalls.length === 0) {
      installCalls.push(...(await page.evaluate(() => window.__MOCK_INSTALL_CALLS__)));
    }
    assert.equal(installCalls[0]?.tag, "v0.4.0");
    assert.deepEqual(errors, []);
    await context.close();
  }

  await runScenario("web");
  await runScenario("macos");
  await runScenario("android");
  console.log("APP_UPDATE_BROWSER_TEST=PASS");
} finally {
  await close();
}

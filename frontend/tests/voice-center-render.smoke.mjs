// Manual, isolated browser repro for the Voice Center route.
// Uses only a Vite loopback server and synthetic Tauri/HTTP fixtures.
// Run: node tests/voice-center-render.smoke.mjs (from frontend/; Windows Edge by default,
// or PLAYWRIGHT_CHANNEL=chrome on other systems).
import assert from "node:assert/strict";
import { openTestEnv } from "./_harness.mjs";

const production = process.argv.includes("--preview");
const { local, newContext, close } = await openTestEnv({ viteMode: production ? "preview" : "dev" });
try {
  const fixture = {
    voice_status: {
      // 内置链路：音乐卡等内置子卡片与 n69 的设备 / 副屏预览分组都会渲染（官方链路下音乐卡本来就不出现，旧断言永远不成立）
      mode: "builtin", settings: { builtin_ws_port: 8000, builtin_http_port: 8003 },
      bridge: { connected: false },
      strict: { enabled: true, from_env: false }, gateway: { enabled: false },
      mcp: { endpoints: [], tools: [], max_extra_endpoints: 4 },
    },
    voice_builtin_status: {
      running: false, mode: "echo", link_mode: "builtin", ws_port: 8000,
      http_port: 8003, models: {}, local: { settings: {}, models: [], ready: {} },
      sessions: [], events: [], timings: [], devices: [], memory_enabled: false,
    },
    voice_mcp_status: { servers: [], connections: [], audit: [], revision: "mock", max_servers: 8 },
    voice_home_status: { revision: 1, settings: { enabled: false, entities: [], base_url: "" } },
    voice_music_status: { settings: { enabled: false, directory: "" }, track_count: 0 },
    voice_agent_status: { configured: false, strict_mode: true, providers: [], runs: [], settings: {} },
    voice_vision_status: { settings: {} },
    voice_plugins_status: { settings: { news_sources: [], rag_dataset_ids: [] }, keys: {} },
    voice_context_manage: { roots: [], rows: [], retrieval: false, extraction: false, devices: [] },
  };
  const scenarios = [
    {name: "open-from-sidebar", navigateFromHome: true, overrides: {}},
    {name: "healthy", overrides: {}},
    {name: "missing-optional-mcp", overrides: {voice_mcp_status: {revision: "mock"}}},
    {name: "missing-optional-music", overrides: {voice_music_status: {}}},
    {name: "missing-optional-builtin", overrides: {voice_builtin_status: {running: false}}},
    {name: "render-error-fallback", expectFallback: true, overrides: {
      voice_mcp_status: { revision: "mock", max_servers: 8, audit: [],
        servers: [{config: {name: "synthetic-broken", enabled: true, transport: {type: "stdio"}}}],
        connections: [{name: "synthetic-broken", tools: [{name: "synthetic-tool", permission: "ask"}]}] },
    }},
  ];
  for (const scenario of scenarios) {
    const context = await newContext();
    await context.addInitScript(({ commands }) => {
      window.__TAURI__ = {
        core: {
          invoke: async (command) => {
            if (command === "get_backend_origin") return "http://127.0.0.1:9666";
            if (command === "get_desktop_session") return "a".repeat(64);
            if (Object.prototype.hasOwnProperty.call(commands, command)) return commands[command];
            throw new Error(`Synthetic Tauri command unavailable: ${command}`);
          },
        },
        event: { listen: async () => () => {} },
      };
    }, { commands: {...fixture, ...scenario.overrides} });
    await context.route("**/*", async (route) => {
      const target = new URL(route.request().url());
      if (target.pathname === "/api/system/info" || target.pathname === "/v1/approvals") {
        return route.fulfill({ status: 200, contentType: "application/json",
          body: JSON.stringify({success: true, result: {mcp: {}, approvals: []}}) });
      }
      if (target.origin === new URL(local).origin) return route.continue();
      if (target.hostname === "127.0.0.1" && target.port === "9666") {
        return route.fulfill({ status: 200, contentType: "application/json",
          body: JSON.stringify({success: true, result: {mcp: {}, approvals: []}}) });
      }
      return route.abort("blockedbyclient");
    });
    const page = await context.newPage();
    const errors = [];
    const resources = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("response", (response) => {
      if (response.status() >= 400) resources.push(`${response.status()} ${new URL(response.url()).pathname}`);
    });
    page.on("console", (msg) => {
      // Vite preview has no Tauri/API server: auxiliary 404s are recorded
      // separately. They cannot be mistaken for React runtime exceptions.
      if (msg.type() === "error" && !msg.text().startsWith("Failed to load resource:")) {
        errors.push("console: " + msg.text());
      }
    });
    await page.goto(new URL(scenario.navigateFromHome ? "" : "voice", local).href, {waitUntil: "domcontentloaded"});
    if (scenario.navigateFromHome) {
      await page.getByRole("navigation").getByRole("button", { name: "设备" }).click();
      await page.locator('[data-testid="device-entry-voice"]').click();
      assert.equal(new URL(page.url()).pathname, "/device/voice", "从设备页应切换到小智语音中心");
    }
    await page.locator("#voice-mode-card").waitFor();
    const lazyBeforeVisit = await page.locator('section[aria-label="本地音乐"]').count();
    assert.equal(lazyBeforeVisit, 0, "未访问的扩展页面首次进入前不应提前挂载子卡片");
    assert.equal(await page.locator("#voice-live-summary").count(), 1, "首页状态卡应立即显示");
    const visit = async (title) => page.locator("[data-voice-page]").getByRole("button", { name: new RegExp("^" + title) }).first().click({timeout:3000});
    await visit(scenario.expectFallback ? "高级" : "音乐、资料、联网、家居");
    await visit(scenario.expectFallback ? "外部工具和本机代理" : "本机音乐");
    if (scenario.expectFallback) {
      await page.locator("#voice-render-error").waitFor({ state: "visible", timeout: 10_000 });
    } else {
      await page.locator('section[aria-label="本地音乐"]').waitFor({ state: "visible", timeout: 10_000 });
    }
    const result = { scenario: scenario.name, page: await page.locator('[data-voice-page="music"]').count(),
      music: await page.locator('section[aria-label="本地音乐"]').count(),
      fallback: await page.locator("#voice-render-error").count(),
      root: (await page.locator("#root").innerText()).slice(0, 120),
      errors: errors.slice(0, 2).map((text) => text.slice(0, 180)),
      resources: resources.slice(0, 5) };
    console.log("VOICE_RENDER_TEST=" + JSON.stringify(result));
    assert.ok(result.root.length > 0, "整个 React 根节点不应被卸载成黑屏");
    if (scenario.expectFallback) {
      assert.equal(result.fallback, 1, "异常组件应触发可见的语音页隔离提示");
      assert.equal(await page.locator(".m-main").count(), 1, "主外壳框架应保留");
      await page.getByRole("button", { name: "返回上一级" }).click();
      assert.equal(new URL(page.url()).pathname, "/device/voice/adv", "用户应能离开故障语音页");
    } else {
      assert.equal(result.page, 1, "语音中心应正常显示");
      assert.equal(result.music, 1, "内置语音子卡片应正常显示");
      assert.equal(result.fallback, 0, "有效配置不应触发错误页面");
      assert.deepEqual(errors, [], "不应有前端未处理异常");
    }
    await context.close();
  }
} finally {
  await close();
}

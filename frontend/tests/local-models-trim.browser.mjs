// 本地模型与磁盘收口回归测试：
// 1. 展开后 5 个折叠行按约定顺序且默认全收起，有异常/缺前提/未保存草稿时收起态直接橙/红字提醒；
// 2. 折叠收起只隐藏不卸载，语速与下载地址草稿不丢；
// 3. 别处跳转（拾音判停、声音、Colab 联动、声纹模型）自动展开对应折叠并滚到位；
// 4. VoiceVisionCard 隐私上传提示首眼可见，不收进“了解更多”。
// Run: node scripts/test-frontend-browser.mjs tests/local-models-trim.browser.mjs (from repo root)
import assert from "node:assert/strict";
import { openTestEnv } from "./_harness.mjs";

const NOW = Math.floor(Date.now() / 1000);

function makeBuiltinStatus({ layaUnreadyOnly = false } = {}) {
  return {
    running: true,
    mode: "chat",
    ota_url: "http://192.0.2.20:8003/xiaozhi/ota/",
    ota_ip_url: "http://192.0.2.20:8003/xiaozhi/ota/",
    devices: [],
    sessions: [],
    events: [],
    timings: [],
    registry_bindings: {
      voice_llm: {
        binding_mode: "registry_ref",
        provider_id: "p_ali",
        provider_name: "阿里云百炼",
        protocol: "dashscope",
        model_id: "qwen-plus",
        enabled: true,
        has_key: true,
        valid: true,
      },
      voice_asr: { binding_mode: "unbound" },
      voice_tts: { binding_mode: "unbound" },
      voice_vision: { binding_mode: "unbound" },
      voice_jev: { binding_mode: "unbound" },
    },
    jev: { filter_enabled: false, feedback_enabled: true, model: "jev-latest", configured: true },
    local: {
      helper_found: false,
      hw_accel: "Apple Metal GPU 加速",
      models_dir: "<path>/moss-models",
      onejev_env: { summary: "Apple Metal GPU 加速已就绪", accelerator_label: "Apple Metal GPU 加速" },
      laya_env: { ready: false, python_found: false, laya_serve_found: false, accelerator: "cpu", managed: false, summary: "尚未准备 Laya 运行环境" },
      laya_setup: { state: "idle" },
      jev_runtime: layaUnreadyOnly
        ? { state: "ready", accelerator: "Metal" }
        : { state: "failed", error: "OneJev 模型加载超时" },
      settings: {
        vad: false,
        vad_model: "silero_vad_v6",
        kws: true,
        kws_model: "kws_zipformer_zh",
        asr: true,
        asr_model: "qwen3_asr_0_6b",
        tts: true,
        tts_model: "kokoro",
        tts_speaker: 45,
        tts_speed: "1",
        mirror: "",
        barge_in_mode: "auto",
        barge_in_ms: 400,
        persona_style: "workshop",
      },
      models: [
        { id: "silero_vad_v6", kind: "vad", label: "Silero VAD v6.2", size: 2327524, installed: true },
        { id: "qwen3_asr_0_6b", kind: "asr", label: "Qwen3-ASR 0.6B", size: 1240000000, installed: true, streaming: true },
        { id: "sense_voice", kind: "asr", label: "SenseVoice Small", size: 245000000, installed: false },
        { id: "kokoro", kind: "tts", label: "Kokoro v1.0", size: 365000000, installed: true, voices: { default: 45, max: 53 } },
        { id: "onejev_1_6_0_8b", kind: "jev", label: "OneJev 1.6 0.8B", size: 1369000000, installed: true },
        { id: "onejev_1_6_9b", kind: "jev", label: "OneJev 1.6 9B", size: 5900000000, installed: false, progress: { state: "failed", message: "校验未通过" } },
        { id: "kws_zipformer_zh", kind: "kws", label: "命令词抗噪", size: 4200000, installed: true },
        { id: "campplus_zh", kind: "speaker", label: "CampPlus 声纹", size: 28000000, installed: false },
      ],
      colab: { active: false, enabled: false, cli: { installed: false, logged_in: false } },
    },
    scheme_latencies: {},
  };
}

async function openMockPage(env, { layaUnreadyOnly = false } = {}) {
  const context = await env.newContext({ viewport: { width: 1280, height: 860 }, locale: "zh-CN" });
  const builtinStatus = makeBuiltinStatus({ layaUnreadyOnly });

  await context.addInitScript(({ bStatus }) => {
    window.__TAURI__ = {
      core: {
        invoke: async (cmd) => {
          switch (cmd) {
            case "get_backend_origin": return "http://127.0.0.1:9666";
            case "get_desktop_session": return "a".repeat(64);
            case "voice_status":
              return { mode: "builtin", strict: { enabled: true }, settings: {}, mcp: { endpoints: [], tools: [] } };
            case "voice_builtin_status": return bStatus;
            case "voice_vision_status":
              return {
                settings: { source: "auto", local_model: "qwen2_5_vl_3b", keep_in_history: false },
                ready: true,
                dialog: { configured: true, model: "qwen-plus", url: "https://dashscope.aliyuncs.com", vision_support: "supports" },
                resolved_target: { kind: "dialog_llm", model: "qwen-plus", vision_support: "supports" },
                registry_binding: { binding_mode: "unbound" },
                colab_override: { active: false },
                local_models: [{ id: "qwen2_5_vl_3b", label: "Qwen2.5-VL 3B", size: 2200000000, installed: false }],
                cameras: { lan_enabled: false, usb_enabled: false, default_source: "xiaozhi", allowed_devices: [], priority_order: [] },
              };
            case "voice_builtin_models_list":
            case "voice_local_tts_voices":
              return {
                model_id: "kokoro",
                label: "Kokoro v1.0",
                installed: true,
                speakers: [
                  { id: 45, name: "晓北", gender_label: "女声", lang: "zh", lang_label: "中文" },
                ],
              };
            default:
              return {};
          }
        },
      },
      event: { listen: async () => () => {} },
    };
  }, { bStatus: builtinStatus });

  const base = env.base;
  await context.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const p = url.pathname;
    if (url.origin === base && !/^\/(api|v1|preview)(\/|$|\?)/.test(p)) return route.continue();
    if (url.protocol === "data:" || url.protocol === "blob:") return route.continue();
    const headers = { "access-control-allow-origin": "*", "access-control-allow-headers": "*", "access-control-allow-methods": "*" };
    if (req.method() === "OPTIONS") return route.fulfill({ status: 204, headers });
    const json = (result, status = 200) =>
      route.fulfill({ status, headers, contentType: "application/json", body: JSON.stringify({ success: status < 400, result }) });
    switch (p) {
      case "/api/health": return json({ ok: true });
      case "/api/system/info":
        return json({
          launch_generation: "a".repeat(32),
          version: "0.6.0",
          can_edit_operator_settings: true,
          can_write_reference_data: true,
          can_acknowledge_stop: true,
          voice: { mode: "builtin", phase: "idle", level: 0 },
          mcp: { connected: false },
          active_job_count: 0,
        });
      case "/api/jobs/stop-targets": return json({ jobs: [], manual_air_off_alerts: [], can_acknowledge_stop: true });
      case "/v1/approvals": return json({ approvals: [], limit: 50, server_time: NOW, ttl_seconds: 120 });
      case "/api/ai/providers":
        return json({ initialized: true, lifecycle: "registry_active", registry_revision: 1, providers: [], slots: {}, model_catalog: {} });
      case "/api/ai/providers/catalog": return json({ vendors: [], protocols: [] });
      default: return json({});
    }
  });

  const page = await context.newPage();
  return { context, page };
}

const env = await openTestEnv();
try {
  // 场景 1：默认收起态可见全部异常/缺前提/未保存草稿提示，折叠切换不丢草稿
  const { context, page } = await openMockPage(env);
  await page.goto(new URL("/device/voice/model", env.base).href, { waitUntil: "domcontentloaded" });
  await page.locator("#voice-builtin-mix-bar").waitFor();

  // 视觉理解隐私上传提示必须首眼可见
  await page.locator('#voice-group-vision [data-voice-group-header="true"]').click();
  const visionTopText = await page.locator("#voice-group-vision .m-vgroup-body > p.m-vc-muted").first().innerText();
  assert.match(visionTopText, /选云端或对话模型会上传照片，选本地模型只在本机处理/, "视觉隐私提示必须首眼可见");

  // 展开「本地模型与磁盘」
  await page.locator('#voice-group-local-models [data-voice-group-header="true"]').click();
  await page.locator("#voice-group-schemes > button").click();
  await page.locator("#voice-scheme-cards").waitFor();

  // 缺 moss-voice-local 提醒与下载失败模型在首屏常显
  assert.equal(await page.locator("#voice-local-helper-missing").isVisible(), true, "缺 moss-voice-local 提醒常显");
  assert.equal(await page.locator("#voice-local-installed-table #voice-local-row-onejev_1_6_9b").isVisible(), true, "下载失败模型常显在主表");
  await page.locator("#voice-local-chip-tts").click();
  assert.equal(await page.locator("#voice-local-hidden-error").isVisible(), true, "按用途筛选隐藏了下载失败模型时仍直接提示");
  await page.locator("#voice-local-chip-all").click();

  // 5 个折叠行按顺序渲染且默认全部收起
  const foldOrder = await page.locator("#voice-group-local-models .m-vm-folds > details").evaluateAll((els) =>
    els.map((el) => ({ id: el.id, open: el.open })),
  );
  assert.deepEqual(
    foldOrder,
    [
      { id: "voice-local-avail-fold", open: false },
      { id: "voice-local-group-tts", open: false },
      { id: "voice-local-group-jev", open: false },
      { id: "voice-local-colab-bridge", open: false },
      { id: "voice-local-disk-fold", open: false },
    ],
    "5 个次要块按约定顺序展示且默认全收起",
  );

  // 收起状态直接用红/橙字展示异常与缺前提，同时正常值展示“晓北 · 1.0 倍”“已装 4 个，占 ...”
  await page.locator("#voice-local-tts-summary").filter({ hasText: "晓北 · 1.0 倍" }).waitFor();
  await page.locator("[data-mix-node=vad]").click();
  assert.match(await page.locator("#voice-local-addons-summary").getAttribute("class"), /is-warn/, "判停插件缺前提收起态标橙");
  assert.match(await page.locator("#voice-local-addons-summary").innerText(), /缺前提/);
  await page.locator("[data-mix-node=vad]").click();
  assert.match(await page.locator("#voice-local-jev-summary").getAttribute("class"), /is-bad/, "Jev 启动失败收起态标红");
  assert.match(await page.locator("#voice-local-jev-summary").innerText(), /OneJev 模型加载超时/);
  assert.match(await page.locator("#voice-local-disk-summary").innerText(), /已装 5 个，占/);

  // 改语速与下载地址后收起：收起态橙/红字提醒，再展开草稿不丢
  await page.locator("#voice-local-group-tts > summary").click();
  await page.locator("#voice-local-speed").fill("1.5");
  await page.locator("#voice-local-group-tts > summary").click();
  assert.equal(await page.locator("#voice-local-group-tts").evaluate((el) => el.open), false);
  assert.match(await page.locator("#voice-local-tts-summary").getAttribute("class"), /is-warn/);
  assert.match(await page.locator("#voice-local-tts-summary").innerText(), /未保存的语速/);
  await page.locator("#voice-local-group-tts > summary").click();
  assert.equal(await page.locator("#voice-local-speed").inputValue(), "1.5", "收起再展开语速草稿不丢");
  await page.locator("#voice-local-speed").fill("1");
  await page.locator("#voice-local-group-tts > summary").click();

  await page.locator("#voice-local-disk-fold > summary").click();
  await page.locator("#voice-local-footer-toggle").click();
  await page.locator("#voice-local-mirror-input").fill("https://mirror.example.test/models");
  await page.locator("#voice-local-disk-fold > summary").click();
  assert.match(await page.locator("#voice-local-disk-summary").getAttribute("class"), /is-warn/);
  assert.match(await page.locator("#voice-local-disk-summary").innerText(), /未保存的下载地址/);
  await page.locator("#voice-local-disk-fold > summary").click();
  assert.equal(await page.locator("#voice-local-mirror-input").inputValue(), "https://mirror.example.test/models", "收起再展开下载地址草稿不丢");
  await page.locator("#voice-local-mirror-input").fill("bad-url");
  await page.locator("#voice-local-disk-fold > summary").click();
  assert.match(await page.locator("#voice-local-disk-summary").getAttribute("class"), /is-bad/, "非法下载地址收起态标红");
  await page.locator("#voice-local-disk-fold > summary").click();
  await page.locator("#voice-local-mirror-input").fill("");
  await page.locator("#voice-local-disk-fold > summary").click();

  // 场景 2：从折叠状态跳转时自动展开目标折叠（拾音判停、Colab、声纹模型、声音）
  await page.locator('#voice-group-local-models [data-voice-group-header="true"]').click();
  assert.equal(await page.locator('#voice-group-local-models [data-voice-group-header="true"]').getAttribute("aria-expanded"), "false");

  // 2a. 点顶部「拾音判停」→ 自动展开本地模型分组与判停附加插件折叠
  await page.locator("#voice-builtin-mix-vad [data-mix-node]").click();
  await page.locator("#voice-local-kws-toggle").waitFor();
  assert.equal(await page.locator("#voice-local-vad-addons").evaluate((el) => el.open), true, "点拾音判停自动展开判停附加插件");

  // 2b. 点大模型卡片里的「打开 Colab T4 联动」→ 自动展开 Colab 折叠
  await page.locator('#voice-group-local-models [data-voice-group-header="true"]').click();
  await page.locator('#voice-group-builtin-model-llm [data-voice-group-header="true"]').click();
  await page.locator("#voice-llm-companion button").click();
  await page.locator("#voice-colab-enabled").waitFor();
  assert.equal(await page.locator("#voice-local-colab-bridge").evaluate((el) => el.open), true, "跳到 Colab 联动自动展开");

  // 2c. 派发声纹页跳转 voice-local-group-speaker → 自动展开「还可以下载的模型」并显示 CampPlus 行
  await page.evaluate(() => {
    window.dispatchEvent(new CustomEvent("moss:voice-goto", {
      detail: { tab: "models", group: "local-models", target: "voice-local-group-speaker" },
    }));
  });
  await page.locator('#voice-local-avail-fold [data-model-kind="speaker"]').waitFor();
  assert.equal(await page.locator("#voice-local-avail-fold").evaluate((el) => el.open), true, "跳到声纹模型自动展开可下载折叠");

  // 2d. 从小智首页点「声音」→ 跳到 /device/voice/dl 并自动展开「音色与语速」
  await page.goto(new URL("/device/voice", env.base).href, { waitUntil: "domcontentloaded" });
  await page.locator("#voice-mode-card").waitFor();
  await page.locator(".m-row", { hasText: "声音" }).first().click();
  await page.locator("#voice-local-tts-settings").waitFor();
  assert.equal(await page.locator("#voice-local-group-tts").evaluate((el) => el.open), true, "从首页点声音自动展开音色与语速");
  await context.close();

  // 场景 3：Jev 正常但 Laya 环境未准备好时，收起态橙字直接提醒
  const layaCase = await openMockPage(env, { layaUnreadyOnly: true });
  await layaCase.page.goto(new URL("/device/voice/model", env.base).href, { waitUntil: "domcontentloaded" });
  await layaCase.page.locator('#voice-group-local-models [data-voice-group-header="true"]').click();
  await layaCase.page.locator("#voice-local-jev-summary").waitFor();
  assert.equal(await layaCase.page.locator("#voice-local-group-jev").evaluate((el) => el.open), false);
  assert.match(await layaCase.page.locator("#voice-local-jev-summary").getAttribute("class"), /is-warn/, "Laya 未准备好时收起态标橙");
  assert.match(await layaCase.page.locator("#voice-local-jev-summary").innerText(), /Laya/);
  await layaCase.context.close();
} finally {
  await env.close();
}

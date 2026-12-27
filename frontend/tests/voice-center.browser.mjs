// P4-08 / UI-3 voice center browser test: real React app, isolated Vite loopback server,
// synthetic stateful Tauri bridge (no real xiaozhi-server, device, model or network).
// Covers link switching with confirmation, server start/stop, grouped saves that submit
// only their own fields, unsaved changes guarded on leave, and narrow layout.
// Run: node tests/voice-center.browser.mjs [--baseline]   (from frontend/; needs Playwright + Edge)
import assert from "node:assert/strict";
import path from "node:path";
import { FRONTEND_ROOT as root, openTestEnv } from "./_harness.mjs";

const baselineDir = path.join(root, "tests", "visual-baseline");
const writeBaseline = process.argv.includes("--baseline");
// n70：全屏画风 12 个场景（与 voiceState.js 的 GOGGLE_BOT_POSES 同序）
const SCREEN_SCENES = ["idle", "listen", "think", "talk", "happy", "sad", "surprised", "engrave", "approval", "music", "celebrate", "halted"];

const { local, newContext, close } = await openTestEnv();
try {
  const context = await newContext({ viewport: { width: 1440, height: 1000 } });
  await context.clock.install();
  const page = await context.newPage();
  page.setDefaultTimeout(9000);
  const errors = [];
  const calls = [];
  const exportedFiles = [];
  let systemInfoGets = 0;
  // 对话记录导出（桌面端走后端命令 voice_chat_log_export，后端弹“另存为”框并流式写文件；内容一致性由后端黄金样本测试保证）
  const chatLogExportRequests = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const flushUi = () =>
    page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 0))));
  const waitUntil = async (predicate, timeoutMs = 10_000) => {
    const deadline = performance.now() + timeoutMs;
    while (!predicate()) {
      if (performance.now() > deadline) throw new Error(`waitUntil timed out after ${timeoutMs}ms`);
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
  };

  // ---------- 有状态的假桌面端 ----------
  const masked = "wss://api.example.test/mcp/?token=***";
  const state = {
    firmware: null,
    wakeword: {
      running: true,
      word: { text: "你好小智", command: "ni hao xiao zhi", threshold: 0.2 },
      base: null,
      devices: [
        { device_id: "aa:bb:cc:11:22:33", name: "工坊小智", supported: true, camera: true, screen_pack_size: [320, 240], screen_pack: false, screen_pack_state: "none", wake_target: null },
        { device_id: "aa:bb:cc:44:55:66", name: "书房小智", supported: true, screen_pack_size: [320, 240], screen_pack: true, screen_pack_state: "installed", wake_target: "default" },
        { device_id: "aa:bb:cc:77:88:99", name: "客厅小智", supported: true, screen_pack_size: [320, 240], screen_pack: true, screen_pack_state: "style_outdated", screen_pack_style: "goggle_bot", wake_target: "default" },
        { device_id: "aa:bb:cc:aa:bb:cc", name: "工作台小智", supported: true, screen_pack_size: [320, 240], screen_pack: true, screen_pack_state: "assets_outdated", screen_pack_style: "moss_hud", wake_target: "default" },
        { device_id: "aa:bb:cc:dd:ee:ff", name: "刚连上小智", supported: false, tools_loading: true, screen_pack_size: null, screen_pack: false, screen_pack_state: "none", wake_target: null },
      ],
    },
    mode: "official",
    settings: { builtin_ws_port: 8000, builtin_http_port: 8003, official_mcp_endpoint: masked, official_mcp_endpoint_set: true },
    builtin: {
      running: false, mode: "echo", link_mode: "official", ws_port: 8000, http_port: 8003,
      ota_url: "http://192.0.2.10:8003/xiaozhi/ota/",
      ota_ip_url: "http://192.0.2.10:8003/xiaozhi/ota/",
      ota_ip_urls: ["http://192.0.2.10:8003/xiaozhi/ota/", "http://192.0.2.20:8003/xiaozhi/ota/"],
      registry_bindings: {
        voice_llm: { binding_mode: "unbound" },
        voice_asr: { binding_mode: "unbound" },
        voice_vision: { binding_mode: "unbound" },
        voice_jev: { binding_mode: "registry_ref", protocol: "typesafe", provider_id: "ts", model_id: "jev-latest", valid: true, expected_binding_scope: { protocol: "typesafe", canonical_origin: "https://api.typesafe.ai:443", approved_service_path_prefix: "" } },
        voice_tts: { binding_mode: "registry_ref", protocol: "dashscope", provider_id: "ali", provider_name: "百炼", model_id: "qwen-audio-3.1-tts-flash", enabled: true, has_key: true, speed: 1.25, valid: true, registry_revision: 7, expected_binding_scope: { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" } },
      },
      jev: { binding_mode: "registry_ref", model: "typesafe/jev-1.14", voice_enabled: false, feedback_enabled: false, feedback_model: "typesafe/jev-1.13", feedback_ready: true, feedback_source: "registry_openrouter" },
      local: { settings: {}, onejev_env: { ready: true, installed: true, binary_found: true, accelerator: "metal", accelerator_label: "Apple Metal GPU 加速", summary: "OneJev 原生推理引擎已就绪（Apple Metal GPU 加速 · 免装 Python）" }, audiocpp_env: { ready: true, installed: true, binary_found: true, backend: "metal", accelerator_label: "Apple Metal 硬件加速", summary: "audio.cpp 原生克隆引擎已就绪（Apple Metal 硬件加速 · 免装 Python）" }, tts_clone_ref: { configured: false, file_name: "", sample_rate: 0, duration_secs: 0, transcript: "", mode: "none" }, jev_runtime: { model: "onejev_1_6_4b", state: "failed", accelerator: null, error: "OneJev 模型加载超时", notice: null }, laya_env: { ready: true, python_found: true, laya_serve_found: true, accelerator: "mps", cuda_found: false, mps_found: true, summary: "运行环境检测通过（Python + laya[serve] + Apple Metal MPS 加速已就绪），可直接下载并启用。" }, models: [{ id: "silero_vad", kind: "vad", label: "Silero VAD", installed: true }, { id: "ten_vad", kind: "vad", label: "TEN-VAD", installed: false }, { id: "kws_zipformer_zh", kind: "kws", label: "命令词抗噪", installed: false }, { id: "kokoro", kind: "tts", label: "Kokoro v1.0", installed: true, voices: { default: 50, max: 53, hint: "45-48" } }, { id: "qwen3_tts_1_7b_clone", kind: "tts", engine: "audio_cpp_tts", label: "Qwen3-TTS 1.7B 声音克隆（离线复刻）", size: 2695186240, note: "上传 5～20 秒清晰干声即可断网克隆任意人声。", speed_adjustable: false, installed: true }, { id: "onejev_1_6_0_8b", kind: "jev", label: "OneJev 1.6 0.8B（轻量极速，推荐）", size: 1369128576, note: "Qwen3.5-0.8B 全参微调", installed: true }, { id: "onejev_1_6_4b", kind: "jev", label: "OneJev 1.6 4B（均衡主力）", size: 3328881152, note: "Qwen3.5-4B 全参微调", installed: true }, { id: "onejev_1_6_9b", kind: "jev", label: "OneJev 1.6 9B（高阶旗舰）", size: 6599787584, note: "Qwen3.5-9B 全参微调", installed: false }, { id: "laya_multilingual", kind: "jev", label: "Laya 决策模型（322M 多语种）", size: 1291563689, note: "mDeBERTa + RL", installed: true }, { id: "xiaozhi_noto_v1_full", kind: "font", label: "小智屏幕全量补字库（noto-v1-full · 48,662 字）", size: 17411352, note: "官方三层字库第 3 层（简/繁/日/韩/泰/阿 7 分片 × 4 档字号）。", installed: true }], helper_found: true },
      debug_enabled: true,
      debug_inject: { enabled: false, active: false, host: "127.0.0.1", port: null, ttl_hours: 24, token_file_rel: "debug/voice-debug.token", quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 }, bench_windows: [] },
      bench_recordings: { recordings_dir_rel: "voice-bench/recordings", corpus_count: 2, total_recordings: 0, speaker_count: 0, complete_speaker_count: 0, speakers: [] },
      regression: { dir_rel: "voice-bench/regression", total_cases: 0, passed_count: 0, failed_count: 0, untested_count: 0, last_run_at_ms: null },
      debug_traces: [
        {
          id: 1,
          at_ms: 1_790_000_100_000,
          date: "2026-11-29",
          has_audio: true,
          device_id: "aa:bb:cc:11:22:33",
          session_id: "s-dev1",
          turn: 1,
          at: 1_790_000_100,
          raw_asr: "帮我切段木书签",
          corrected_asr: "帮我切椴木书签",
          tools: [{ name: "laser_workflow_tool", arguments: "{\"action\":\"preview\",\"material\":\"椴木\"}", result: "预览已生成" }],
          reply: "已准备 3 毫米椴木预览，确认开始吗？",
          spoken: "已准备 3 毫米椴木预览，",
          outcome: "interrupted",
          audio_expected: true,
          issue: null,
        },
      ],
      device_prefs: {},
      goggle_bot_gifs: ["idle", "engrave", "approval", "music", "celebrate"].map((id) => ({ id, label: id, data_url: `data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7#${id}-bot` })),
      screen_style_gifs: {
        moss_hud: Object.fromEntries(SCREEN_SCENES.map((id) => [id, `data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7#${id}-moss`])),
        goggle_bot: Object.fromEntries(SCREEN_SCENES.map((id) => [id, `data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7#${id}-bot`])),
      },
      sessions: [{ session_id: "s-dev1", device_id: "aa:bb:cc:11:22:33", ip: "192.0.2.55", protocol_version: 1, connected_at: 1_790_000_000, state: "idle", level: 0, screen_monochrome: false, screen_width: 320, screen_height: 240, device_tools: ["self.get_device_status", "self.audio_speaker.set_volume", "self.screen.set_brightness", "self.screen.set_theme", "self.screen.preview_image", "self.set_press_to_talk"] }],
      // n68：结构化事件（级别 / 分类 / 下一步 / 技术细节）、覆盖计数与降级提示
      events: [
        // 2026-11-09：激光雕刻机与 MOSS 软件的事件也在这里，带来源
        { seq: 5, at: 1_790_000_004, at_ms: 1_790_000_004_000, level: "error", category: "device", source: "laser", text: "加工失败：wf-9，停在第 88/400 行：ALARM:2 (软限位超程)", hint: "图形超出了机器行程：检查图形尺寸、工作原点和板材起点，必要时缩小图形" },
        { seq: 4, at: 1_790_000_003, at_ms: 1_790_000_003_500, level: "warn", category: "model", source: "moss", text: "本地视觉模型（qwen3_vl_2b）启动失败" },
        { seq: 3, at: 1_790_000_002, at_ms: 1_790_000_002_345, level: "info", category: "general", source: "xiaozhi", text: "识别完成：7 字" },
        { seq: 2, at: 1_790_000_001, at_ms: 1_790_000_001_120, level: "error", category: "auth", text: "对话出错：大模型返回 HTTP 401，密钥无效或没有权限", hint: "密钥填错、过期或被停用了：到服务方控制台复制新密钥重新填写", detail: "服务方原话：Incorrect API key provided" },
        { seq: 1, at: 1_790_000_000, at_ms: 1_790_000_000_010, level: "warn", category: "device", text: "设备 aa:bb:cc:11:22:33 已断开：连接突然中断（最可能是 Wi-Fi 掉线、设备重启或断电）" },
      ],
      events_dropped: { info: 12, problems: 0, timings: 0, max_info: 300, max_problems: 200, max_timings: 50 },
      warnings: ["本地音乐目录当前不可用（换电脑或移动盘拔出时请重新选择音乐文件夹），本次启动已跳过本地音乐"],
      timings: [{ session_id: "s-dev1", device_id: "aa:bb:cc:11:22:33", at_ms: 1_790_000_003_000, turn: 2, outcome: "ignored", models: ["fake-asr"], stages: { recording_start: 0, final_asr: 320 }, tools: [] }],
      devices: [{ device_id: "aa:bb:cc:11:22:33", name: "立创实战派小智", model: "lichuang-dev", firmware_version: "2.2.0", status: "allowed", last_seen: 1_790_000_000, status_json: JSON.stringify({ audio_speaker: { volume: 65 }, screen: { brightness: 80, theme: "dark" } }) }],
    },
    // n103：先模拟没给定位权限，用户去系统设置打开后变为已授权
    wifiPermission: "denied",
    wifiSettingsOpened: [],
    // 第一次读板子时模拟板子里还存着电脑换 IP 前的旧 OTA 地址
    usbInspectCount: 0,
    usbPorts: [
      { port_name: "/dev/cu.usbserial-LASER", description: "FluidNC", vid: 0x1a86, pid: 0x7523, serial_number: "L1", is_usb: true, is_laser_port: true, is_likely_esp: true },
      { port_name: "/dev/cu.usbmodem14201", description: "ESP32-S3 USB JTAG", vid: 0x303a, pid: 0x1001, serial_number: "XZ01", is_usb: true, is_laser_port: false, is_likely_esp: true },
      { port_name: "/dev/cu.usbserial-ALT2", description: "USB-SERIAL CH340", vid: 0x1a86, pid: 0x7523, serial_number: "ALT2", is_usb: true, is_laser_port: false, is_likely_esp: false },
    ],
    agent: {
      settings: { enabled: false, workspace: "", codex_executable: "", claude_executable: "" },
      strict_mode: false, providers: [], runs: [],
    },
    kbRoots: [],
    memoryState: { enabled: false, rows: [] },
    // n74：本地视觉模型（2B 未下载、4B 已下载）
    vision: {
      settings: { source: "auto", local_model: "", use_dialog_llm: false, keep_in_history: false },
      registry_binding: { binding_mode: "unbound" },
      ready: true,
      dialog_llm: { configured: false, url: "", model: "" },
      local_models: [
        { id: "qwen3_vl_2b", label: "Qwen3-VL · 2B 本地视觉（推荐）", size: 1552463168, installed: false },
        { id: "qwen3_vl_4b", label: "Qwen3-VL · 4B 本地视觉（更准）", size: 2951255968, installed: true },
      ],
      local_runtime: { state: "idle", model: null, accelerator: null, error: null },
    },
  };
  const voiceStatus = (extra = {}) => ({
    // 与 center.rs status() 一致（2026-11-17 删除自建链路后没有 server / endpoint / device / models / strict.locked）
    mode: state.mode, settings: structuredClone(state.settings),
    bridge: { connected: true }, strict: { enabled: Boolean(state.strict), from_env: false }, gateway: { enabled: false },
    mcp_endpoint: masked,
    mcp: { endpoints: [{ id: "primary", endpoint: masked, connected: true }], tools: [{ name: "laser_safe_action_tool", enabled: true, can_disable: false }, { name: "get_status", description: "状态", enabled: true }, { name: "laser_workflow_tool", description: "workflow", enabled: true }], max_extra_endpoints: 4 },
    ...extra,
  });
  const handlers = {
    voice_speaker_manage: ({ input }) => {
      assert.equal(input.action, "status");
      return { sessions: [], speakers: [], recognition_enabled: false, personal_memory_enabled: false };
    },
    voice_home_approvals: () => ({ approvals: [], can_control: false }),
    voice_plugins_status: () => ({
      settings: { search_host: "https://search.example.test", search_enabled: false },
      keys: { weather: false, search: false, metaso: false, exa: false, keenable: false, rag: false },
      system_utc_offset_minutes: 0, llm_native_search: { configured: false, supported: false },
    }),
    voice_home_status: () => ({ revision: 1, credential_revision: 1, settings: {enabled: false, base_url:"", entities:[]}, key_configured:false, voice_read_enabled:false, voice_control_enabled:false, recovery_only:false }), get_backend_origin: () => "http://127.0.0.1:9666",
    get_desktop_session: () => "a".repeat(64),
    voice_status: () => voiceStatus(),
    // 真实后端的状态只带最近 30 条对话（实时视图），完整历史走 chat_log_list
    voice_builtin_status: () => {
      const status = structuredClone(state.builtin);
      status.debug_traces = [...status.debug_traces].sort((a, b) => (b.at_ms - a.at_ms) || (b.id - a.id)).slice(0, 30);
      return status;
    },
    voice_builtin_start: () => {
      state.builtin.running = true;
      return structuredClone(state.builtin);
    },
    voice_diagnostics_export: () => ({ saved: true, file_name: "moss-voice-diagnostics-1790000000.json", bytes: 4096, events: state.builtin.events.length }),
    voice_mcp_status: () => ({ servers: [], connections: [], audit: [], revision: "r1", max_servers: 8 }),
    voice_context_pick_folder: () => {
      const added = { id: "kr-1", label: "椴木工艺笔记", enabled: true, revision: 1, indexed_at: 1_790_000_000, directories: 1, files: 3 };
      state.kbRoots = [added];
      return added;
    },
    voice_context_manage: ({ input }) => {
      switch (input?.action) {
        case "knowledge_list": return { roots: structuredClone(state.kbRoots) };
        case "knowledge_toggle": {
          const r = state.kbRoots.find((x) => x.id === input.id);
          if (r) { r.enabled = Boolean(input.enabled); r.revision += 1; }
          return structuredClone(r || {});
        }
        case "knowledge_reindex": return { directories: 1, files: 3, skipped: {} };
        case "knowledge_remove": state.kbRoots = state.kbRoots.filter((x) => x.id !== input.id); return { removed: true };
        case "status": return { retrieval: state.memoryState.enabled, extraction: state.memoryState.enabled, project: null, devices: [{ id: "dev-1", name: "测试小智", model: "MOSS", firmware: "1.0" }], persons: [], scopes: [], legacy_summaries: [] };
        case "list_all": return { rows: structuredClone(state.memoryState.rows) };
        case "set_options": state.memoryState.enabled = Boolean(input.retrieval); return { retrieval: state.memoryState.enabled, extraction: state.memoryState.enabled };
        case "quick_create": {
          const row = { id: "ctx-1", scope: { kind: "device", id: "dev-1" }, scope_label: "测试小智", category: "preference", content: input.content, verification: "confirmed", source_kind: "user_edit", revision: 1, updated_at: 1_790_000_000, state: "active" };
          state.memoryState.rows.unshift(row);
          return row;
        }
        default: return {};
      }
    },
    voice_strict_set: ({ enabled }) => {
      state.strict = enabled;
      return { enabled, applied: true, needs_restart: false, env_file: "mock.env" };
    },
    voice_music_status: () => ({
      settings: { enabled: true, directory: "D:\\unplugged-music" },
      track_count: 0,
      warning: "本地音乐目录当前不可用（换电脑或移动盘拔出时请重新选择音乐文件夹），本次启动已跳过本地音乐",
    }),
    voice_vision_status: () => structuredClone(state.vision),
    voice_vision_test: (args = {}) => {
      assert.deepEqual(args, {});
      return { ok: true, elapsed_ms: 120, preview: "一张程序生成的测试小图" };
    },
    voice_vision_save: ({ input }) => {
      assert.deepEqual(Object.keys(input), ["settings"]);
      assert.deepEqual(Object.keys(input.settings).sort(), ["keep_in_history", "local_model", "source", "use_dialog_llm"], "摄像头只在摄像头页设置，语音中心保存时不能带上");
      state.vision.settings = { ...state.vision.settings, ...structuredClone(input.settings) };
      state.vision.source = input.settings.source;
      return structuredClone(state.vision);
    },
    voice_agent_status: () => ({ configured: state.agent.settings.enabled, strict_mode: state.agent.strict_mode, providers: state.agent.providers, runs: structuredClone(state.agent.runs), settings: structuredClone(state.agent.settings) }),
    // n67：唤醒词与固件卡挂在主窗口语音中心（回环假数据，不连设备）
    // 2026-11-09：画风包状态以设备下载完为准；没刷的彩屏小智显示“一键刷入全屏画风”
    voice_wakeword_status: () => structuredClone(state.wakeword),
    voice_wakeword_manage: ({ input }) => {
      if (input.action === "save") {
        state.wakeword.word = { text: input.text, command: input.command, threshold: input.threshold };
        return structuredClone(state.wakeword);
      }
      const device = state.wakeword.devices.find((d) => d.device_id === input.device_id);
      if (input.action === "push" && device) {
        device.screen_pack_state = "pending_download";
        device.screen_pack_pending_with_pack = Boolean(input.screen_pack);
      }
      return { ...structuredClone(state.wakeword), pushed: { device_id: input.device_id, size: 2_097_152, target: input.target, screen_pack: input.screen_pack } };
    },
    voice_firmware_status: () => ({ artifacts: [], devices: [], records: [], offer_hours: 24, now: 0, ...structuredClone(state.firmware || {}) }),
    voice_firmware_manage: ({ input }) => ({ artifacts: [], devices: [], records: [], offer_hours: 24, now: 0, ...structuredClone(state.firmware || {}), offered: input }),
    save_export_file: ({ filename, bytes }) => {
      exportedFiles.push({ filename, text: new TextDecoder().decode(new Uint8Array(bytes)) });
      return `/exports/${filename}`;
    },
    voice_chat_log_export: ({ input }) => {
      chatLogExportRequests.push(structuredClone(input));
      const needle = String(input?.query || "").trim().toLowerCase();
      const deviceIds = input?.device_ids || [];
      const rows = state.builtin.debug_traces.filter(
        (t) => !(needle || deviceIds.length) || deviceIds.includes(t.device_id) || [t.raw_asr, t.corrected_asr, t.reply, t.spoken, t.device_id].join(" ").toLowerCase().includes(needle),
      );
      if (rows.length === 0) return { saved: false, count: 0 };
      if (state.mockExportCancel) return { saved: false, cancelled: true, count: rows.length };
      return { saved: true, count: rows.length, file_name: input.format === "markdown" ? "moss-chat-log-20261205-090000.md" : "moss-chat-log-20261205-090000.json", bytes: 1024 };
    },
    voice_asr_corpus_manage: ({ input }) => {
      if (input?.action === "set_process_trace") {
        state.builtin.process_trace_enabled = Boolean(input.enabled);
        return { process_trace_enabled: state.builtin.process_trace_enabled };
      }
      if (input?.action === "trace_label") {
        return { ok: true, label: { reference_text: input.reference_text, input_source: input.input_source || "live_mic" } };
      }
      if (input?.action === "trace_audio") {
        return { date: input.date, turn: input.turn, audio_data_url: "data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAQB8AAEAfAAABAAgAZGF0YQAAAAA=" };
      }
      if (input?.action === "trace_mark_issue") {
        const caseId = `2026-11-29_mock-t${input.turn || 1}`;
        const issueObj = {
          type: input.issue_type,
          note: input.note || "",
          expected_text: input.expected_text || null,
          expected_tool: input.expected_tool || null,
          should_reply: input.should_reply ?? null,
          max_latency_ms: input.max_latency_ms ?? null,
          case_id: caseId,
          marked_at_ms: 1_790_000_200_000,
        };
        if (state.builtin.debug_traces[0]) {
          state.builtin.debug_traces[0].issue = issueObj;
          if (input.expected_text) state.builtin.debug_traces[0].reference_text = input.expected_text;
        }
        state.builtin.regression = {
          dir_rel: "voice-bench/regression",
          total_cases: 1,
          passed_count: 0,
          failed_count: 0,
          untested_count: 1,
          last_run_at_ms: null,
        };
        return { ok: true, case_id: caseId, label: { issue: issueObj }, regression: structuredClone(state.builtin.regression) };
      }
      if (input?.action === "trace_unmark_issue") {
        if (state.builtin.debug_traces[0]) {
          state.builtin.debug_traces[0].issue = null;
        }
        if (input.remove_regression) {
          state.builtin.regression = {
            dir_rel: "voice-bench/regression",
            total_cases: 0,
            passed_count: 0,
            failed_count: 0,
            untested_count: 0,
            last_run_at_ms: null,
          };
        }
        return { ok: true, removed_regression: Boolean(input.remove_regression), regression: structuredClone(state.builtin.regression) };
      }
      // n213：对话记录由后端搜索与翻页；这里按真实后端的口径模拟（倒序、(at_ms,id) 游标、limit 之外多一页的 has_more）
      if (input?.action === "chat_log_list") {
        const needle = String(input.query || "").trim().toLowerCase();
        const deviceIds = input.device_ids || [];
        let rows = [...state.builtin.debug_traces].sort((a, b) => (b.at_ms - a.at_ms) || (b.id - a.id));
        if (needle || deviceIds.length) {
          rows = rows.filter((t) => deviceIds.includes(t.device_id) || [t.raw_asr, t.corrected_asr, t.reply, t.spoken, t.device_id, ...(t.tools || []).map((x) => `${x.name} ${x.arguments} ${x.result}`)].join(" ").toLowerCase().includes(needle));
        }
        if (input.before) rows = rows.filter((t) => t.at_ms < input.before.at_ms || (t.at_ms === input.before.at_ms && t.id < input.before.id));
        const limit = input.limit || 30;
        const page = rows.slice(0, limit);
        const hasMore = rows.length > limit;
        return structuredClone({ items: page, has_more: hasMore, next_cursor: hasMore ? { at_ms: page.at(-1).at_ms, id: page.at(-1).id } : null });
      }
      if (input?.action === "chat_log_stats") {
        const rows = state.builtin.debug_traces;
        const wouldDelete = input.retention_days === undefined ? null : (state.mockWouldDelete?.[input.retention_days] ?? { retention_days: input.retention_days, count: 0, approx_bytes: 0, trace_days: 0, trace_bytes: 0 });
        return {
          count: rows.length,
          approx_bytes: rows.length * 2048,
          oldest_at_ms: rows.length ? Math.min(...rows.map((t) => t.at_ms)) : null,
          newest_at_ms: rows.length ? Math.max(...rows.map((t) => t.at_ms)) : null,
          retention_days: state.builtin.chat_log_retention_days ?? 0,
          trace: { enabled: Boolean(state.builtin.process_trace_enabled), bytes: state.mockTraceBytes ?? 3 * 1024 * 1024, days: 2, low_disk: Boolean(state.builtin.process_trace_low_disk), free_bytes: 3 * 1024 ** 3 },
          would_delete: wouldDelete,
        };
      }
      if (input?.action === "chat_log_delete") {
        const before = state.builtin.debug_traces.length;
        state.builtin.debug_traces = state.builtin.debug_traces.filter((t) => t.id !== input.id);
        return { deleted: state.builtin.debug_traces.length < before };
      }
      if (input?.action === "chat_log_clear_process_trace") {
        state.mockTraceBytes = 0;
        return { ok: true };
      }
      throw new Error(`unsupported action: ${input?.action}`);
    },
    voice_bench_recordings_manage: () => ({
      recordings_dir_rel: "voice-bench/recordings",
      corpus_name: "xiaozhi-e2e-default-v1",
      corpus_count: 2,
      corpus_items: [
        { id: "status_fast_read", label: "状态快查", text: "激光机现在什么状态", segments: [], pause_hint: null, tags: [] },
        {
          id: "pause_700ms_nameplate_preview",
          label: "700ms 停顿长句",
          text: "帮我生成一个铭牌预览，尺寸八十乘四十毫米",
          segments: [
            { text: "帮我生成一个铭牌预览", pause_ms_after: 700 },
            { text: "尺寸八十乘四十毫米", pause_ms_after: 0 },
          ],
          pause_hint: "在「帮我生成一个铭牌预览」后停顿约 0.7 秒，再继续说后半句",
          tags: ["数字"],
        },
      ],
      total_recordings: 0,
      speaker_count: 0,
      complete_speaker_count: 0,
      complete_speakers: [],
      speakers: [],
      recordings: [],
    }),
    get_export_settings: () => ({ dir: "", effective_dir: "C:\\moss\\exports", available: true, ask_each_time: false }),
    voice_agent_save: ({ input }) => {
      state.agent.settings = structuredClone(input);
      state.agent.providers = input.codex_executable
        ? [{ provider: "codex", ready: true, version: "codex-cli 0.157.1" }, { provider: "claude_code", ready: false, error_code: "agent_capability_missing" }]
        : [];
      return handlers.voice_agent_status();
    },
    voice_agent_stop: ({ runId }) => {
      const run = state.agent.runs.find((item) => item.id === runId);
      const stopped = Boolean(run && run.status === "running");
      if (stopped) Object.assign(run, { status: "cancelled", stoppable: false, error_code: "agent_stopped" });
      return { ...handlers.voice_agent_status(), stopped };
    },
    voice_save_settings: ({ settings }) => {
      // 与 center.rs 一致：官方接入点变了才重连，并在返回里报告 reconnected
      let reconnected = false;
      for (const [key, value] of Object.entries(settings)) {
        if (key === "official_mcp_endpoint") {
          reconnected = state.officialRaw !== value;
          state.officialRaw = value;
          state.settings[key] = masked;
        } else state.settings[key] = value;
      }
      return voiceStatus({ reconnected });
    },
    voice_mode_changes: ({ mode }) => ({ changes: [`运行方式：${state.mode} → ${mode}`] }),
    voice_set_mode: ({ mode }) => {
      state.mode = mode;
      state.builtin.link_mode = mode;
      return voiceStatus();
    },
    voice_managed_clone: async ({ input }) => {
      if (input.action === "detect") {
        state.cloneDetectCalls = (state.cloneDetectCalls || 0) + 1;
        if (state.cloneDetectError) throw new Error(state.cloneDetectError);
        return state.cloneDetect || { candidates: [{ engine: "qwen", backend: "metal", reason: "可尝试 Metal 加速" }] };
      }
      if (input.action === "preview_active") {
        state.clonePreviewActiveCalls = (state.clonePreviewActiveCalls || 0) + 1;
        const voiceSource = state.builtin.local?.tts_clone_ref?.configured ? "reference" : "sample";
        return {
          ok: true,
          device: "cpu",
          preview_text: "你好，我是 MOSS。这段语音是在你的电脑上合成的。",
          voice_source: voiceSource,
          audio_data_url: "data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=",
        };
      }
      if (input.action === "prepare") {
        assert.ok(["qwen", "gpt_sovits", "gpt_sovits_v5"].includes(input.engine), `未预期的引擎 ${input.engine}`);
        state.clonePrepared = input.engine;
        if (state.clonePrepareError) throw new Error(state.clonePrepareError);
        const voiceSource = state.builtin.local?.tts_clone_ref?.configured ? "reference" : "sample";
        const previewText = "你好，我是 MOSS。这段语音是在你的电脑上合成的。";
        if (input.engine !== "qwen") {
          state.cloneProgress = "下载模型权重（0.4 GB / 2.0 GB，20%）";
          if (state.holdClonePrepare) {
            state.holdClonePrepare = false;
            await new Promise((resolve) => {
              state.releaseClonePrepare = resolve;
            });
            state.releaseClonePrepare = null;
          }
          state.cloneProgress = "";
          return {
            ok: true,
            receipt: "gpt-preview-receipt",
            device: "cpu",
            preview_text: previewText,
            voice_source: voiceSource,
            audio_data_url: "data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=",
          };
        }
        state.cloneAttempts = (state.cloneAttempts || 0) + 1;
        if (state.cloneAttempts === 1) throw new Error("测试用合成失败");
        return {
          ok: true,
          receipt: "clone-preview-receipt",
          preview_text: previewText,
          voice_source: voiceSource,
          audio_data_url: "data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=",
        };
      }
      if (input.action === "enable") {
        if (input.receipt === "gpt-preview-receipt") {
          const local = state.builtin.local;
          Object.assign(local.settings, { tts: true, tts_model: state.clonePrepared, managed_gpt_sovits: state.clonePrepared });
          Object.assign(local, { managed_clone_engine: state.clonePrepared, managed_gpt_sovits_ready: { gpt_sovits: state.clonePrepared === "gpt_sovits", gpt_sovits_v5: state.clonePrepared === "gpt_sovits_v5" } });
          return { ...structuredClone(state.builtin), restarted: false };
        }
        assert.equal(input.receipt, "clone-preview-receipt");
        Object.assign(state.builtin.local.settings, { tts: true, tts_model: "qwen3_tts_1_7b_clone", tts_speaker: 0 });
        return { ...structuredClone(state.builtin), restarted: false };
      }
      return state.cloneProgress ? { running: true, stage: state.cloneProgress } : { running: false };
    },
    voice_builtin_models_test: ({ section, input }) => {
      assert.ok(["colab", "chain", "local_tts", "tts_clone", "local_tts_clone"].includes(section));
      if (section === "local_tts_clone") {
        if (input?.action === "upload") {
          const transcript = input?.transcript?.trim() || "让人类永远保持理智，确实是一种奢求。";
          const nextGen = Number(state.builtin.local.tts_clone_ref?.generation || 0) + 1;
          state.builtin.local.tts_clone_ref = {
            configured: true,
            generation: nextGen,
            file_name: input?.file_name || "moss550w.wav",
            sample_rate: 24000,
            duration_secs: 4.3,
            transcript,
            mode: transcript ? "icl" : "x_vector_only",
          };
          return {
            section: "local_tts_clone",
            ok: true,
            action: "upload",
            auto_transcribed: !input?.transcript?.trim(),
            tts_clone_ref: structuredClone(state.builtin.local.tts_clone_ref),
            detail: `已保存参考录音 ${state.builtin.local.tts_clone_ref.file_name}（4.3 秒），并自动识别填入参考台词`,
            status: structuredClone(state.builtin),
          };
        }
        if (input?.action === "update_transcript") {
          const transcript = String(input?.transcript || "").trim();
          const nextGen = Number(state.builtin.local.tts_clone_ref?.generation || 0) + 1;
          state.builtin.local.tts_clone_ref = {
            ...state.builtin.local.tts_clone_ref,
            generation: nextGen,
            transcript,
            mode: transcript ? "icl" : "x_vector_only",
          };
          return {
            section: "local_tts_clone",
            ok: true,
            action: "update_transcript",
            tts_clone_ref: structuredClone(state.builtin.local.tts_clone_ref),
            detail: "已更新参考录音台词，下一句合成起立即生效",
            status: structuredClone(state.builtin),
          };
        }
        if (input?.action === "clear") {
          state.builtin.local.tts_clone_ref = { configured: false, generation: 0, file_name: "", sample_rate: 0, duration_secs: 0, transcript: "", mode: "none" };
          return {
            section: "local_tts_clone",
            ok: true,
            action: "clear",
            tts_clone_ref: structuredClone(state.builtin.local.tts_clone_ref),
            detail: "已移除本地克隆参考录音",
            status: structuredClone(state.builtin),
          };
        }
      }
      if (section === "chain") {
        return {
          section: "chain",
          ok: true,
          total_ms: 1120,
          first_audio_ms: 860,
          first_audio_breakdown: { asr_ms: 140, first_sentence_ms: 490, tts_first_chunk_ms: 230 },
          steps: {
            vad: { ok: true, skipped: false, elapsed_ms: 12, detail: "通过" },
            asr: { ok: true, skipped: false, elapsed_ms: 140, detail: "通过" },
            jev: { ok: true, skipped: true, elapsed_ms: 0, detail: "已关闭" },
            llm: { ok: true, skipped: false, elapsed_ms: 560, detail: "通过" },
            tts: { ok: true, skipped: false, elapsed_ms: 310, detail: "通过" },
          },
          detail: "五步流程全部试跑通过",
        };
      }
      return section === "local_tts"
        ? {
            section: "local_tts",
            ok: true,
            from_cache: true,
            elapsed_ms: 1,
            model_id: input?.model_id || "kokoro",
            speaker: input?.speaker ?? 45,
            speed: input?.speed ?? 1,
            sample_text: "你好，我是 MOSS 语音助手，激光雕刻工作台已就绪。",
            audio_data_url: "data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=",
          }
        : section === "tts_clone"
          ? {
              ok: true,
              preview_ok: true,
              model: input.model,
              elapsed_ms: 420,
              voice_id: "qwen-tts-vc-mossclone-voice-001",
              detail: "音色克隆成功（qwen-tts-vc-mossclone-voice-001）",
              audio_data_url: "data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=",
            }
          : {
              ok: true,
              elapsed_ms: 180,
              detail: "合成测试响应",
            };
    },
    voice_builtin_models_list: async ({ section, input }) => {
      assert.ok(["local_tts", "tts_voices"].includes(section));
      if (section === "tts_voices") {
        return {
          ok: true,
          elapsed_ms: 40,
          voices: [
            { voice_id: "qwen-tts-vc-mossclone-voice-001", target_model: input?.model || "qwen-audio-3.1-tts-flash", status: "OK" },
            { voice_id: "qwen-audio-3.1-tts-flash-pending", target_model: "", status: "TRAINING" },
            { voice_id: "qwen-audio-3.1-tts-plus-moss-pro1", target_model: "qwen-audio-3.1-tts-plus", status: "OK" },
          ],
        };
      }
      return {
            model_id: input?.model_id || "kokoro",
            label: "Kokoro 合成 v1.0（中英，多音色）",
            note: "音质自然，8 个中文音色；体积大。",
            installed: true,
            caching: false,
            cached_count: 2,
            total_count: 2,
            default_speaker: 50,
            languages: [
              { code: "zh", label: "中文普通话（中英混读）", count: 1, sample_text: "你好，我是 MOSS 语音助手。", recommended: true },
              { code: "en-US", label: "美式英语 (en-US)", count: 1, sample_text: "Hello, I am MOSS.", recommended: false },
            ],
            speakers: [
              { id: 45, code: "zf_xiaobei", name: "晓北", gender: "female", gender_label: "女声", lang: "zh", lang_label: "中文普通话（中英混读）", sample_text: "你好，我是 MOSS 语音助手。", recommended_for_zh: true, cached: true },
              { id: 3, code: "af_heart", name: "Heart", gender: "female", gender_label: "女声", lang: "en-US", lang_label: "美式英语 (en-US)", sample_text: "Hello, I am MOSS.", recommended_for_zh: false, cached: true },
            ],
          };
    },
    voice_local_save: ({ settings }) => {
      if (settings?.colab_cli) return { ...structuredClone(state.builtin), restarted: false, hot_applied: true };
      const stored = { ...settings };
      delete stored.expected_slot_bindings;
      state.builtin.local.settings = { ...state.builtin.local.settings, ...structuredClone(stored) };
      assert.equal(Object.keys(settings).some((key) => key.endsWith("_active_profile")), false);
      if (Object.hasOwn(settings, "jev_feedback_enabled")) state.builtin.jev.feedback_enabled = settings.jev_feedback_enabled;
      if (state.builtin.jev) {
        if (Object.prototype.hasOwnProperty.call(settings, "jev_filter_enabled")) {
          state.builtin.jev.voice_enabled = Boolean(settings.jev_filter_enabled);
        }
        if (settings.jev_model) {
          state.builtin.jev.model = settings.jev_model;
        }
      }
      if (
        Object.prototype.hasOwnProperty.call(settings, "chat_log_enabled") ||
        Object.prototype.hasOwnProperty.call(settings, "debug_trace_enabled")
      ) {
        const nextFlag = Object.prototype.hasOwnProperty.call(settings, "chat_log_enabled")
          ? settings.chat_log_enabled
          : settings.debug_trace_enabled;
        state.builtin.debug_enabled = Boolean(nextFlag);
      }
      if (Object.prototype.hasOwnProperty.call(settings, "chat_log_retention_days")) {
        // 与真实后端一致：会删记录而没带确认时拒绝；确认后保存并立即删掉过期记录
        const wouldDelete = state.mockWouldDelete?.[settings.chat_log_retention_days];
        if (wouldDelete && wouldDelete.count > 0 && !settings.chat_log_retention_confirmed) {
          const error = new Error(`按这个保留时长会删除 ${wouldDelete.count} 条对话记录，请先确认`);
          error.code = "history_delete_unconfirmed";
          throw error;
        }
        state.builtin.chat_log_retention_days = settings.chat_log_retention_days;
        if (wouldDelete) {
          const drop = new Set([...state.builtin.debug_traces].sort((a, b) => a.at_ms - b.at_ms).slice(0, wouldDelete.count).map((t) => t.id));
          state.builtin.debug_traces = state.builtin.debug_traces.filter((t) => !drop.has(t.id));
          state.mockTraceBytes = 0;
        }
      }
      if (settings.clear_debug_traces) state.builtin.debug_traces = [];
      if (Object.prototype.hasOwnProperty.call(settings, "debug_text_inject_enabled")) {
        state.builtin.debug_inject = {
          ...(state.builtin.debug_inject || {}),
          enabled: Boolean(settings.debug_text_inject_enabled),
          active: Boolean(settings.debug_text_inject_enabled),
          port: settings.debug_text_inject_enabled ? 18009 : null,
          token_file_rel: "debug/voice-debug.token",
          quota: { unit: "upstream_requests", limit: 100, reserved: 0, remaining: 100 },
          camera_view_grant: { granted: false, granted_at: null, expires_at: null, ttl_secs: 300 },
        };
      }
      const keys = Object.keys(settings || {});
      const hotOnly = keys.length > 0 && keys.every((k) => [
        "screen_card_style",
        "debug_trace_enabled",
        "chat_log_enabled",
        "clear_debug_traces",
        "chat_log_retention_days",
        "chat_log_retention_confirmed",
        "persona_style",
        "persona_prompt",
        "custom_personas",
        "persona_risk_notes",
        "screen_pack_auto_keep",
        "auto_allow_devices",
        "debug_text_inject_enabled",
      ].includes(k));
      return { ...structuredClone(state.builtin), restarted: false, hot_applied: hotOnly };
    },
    voice_debug_camera_view_grant: async () => {
      if (!state.builtin.debug_inject?.enabled) {
        const err = new Error("请先开启本机 AI 调试注入");
        err.code = "debug_inject_disabled";
        throw err;
      }
      const nowSec = Math.floor(Date.now() / 1000);
      state.builtin.debug_inject = {
        ...state.builtin.debug_inject,
        camera_view_grant: { granted: true, granted_at: nowSec, expires_at: nowSec + 300, ttl_secs: 300 },
      };
      return structuredClone(state.builtin);
    },
    // 2026-11-07：下载请求故意慢一点，验证等待期间其他模型的按钮不被锁住
    voice_local_model_download: async ({ id }) => {
      if (state.holdModelDownload) {
        state.holdModelDownload = false;
        await new Promise((resolve) => {
          state.releaseModelDownload = resolve;
        });
        state.releaseModelDownload = null;
      }
      const model = state.builtin.local.models.find((item) => item.id === id.replace(/:force$/, ""));
      if (model?.id === "laya_multilingual") {
        model.progress = { state: "downloading", done: 0, total: model.size };
        state.builtin.local.laya_setup = { state: "running", stage: "安装 PyTorch（CUDA 12.4 · cu124，约 2.5 GB）", step: 4, steps: 6, detail: "Downloading torch-2.5.1+cu124", elapsed_secs: 65 };
      } else if (model?.id === "sense_voice") {
        model.progress = { state: "downloading", done: 37, total: 100 };
      } else if (model) {
        model.progress = { state: "waiting_runtime" };
      }
      return structuredClone(state.builtin);
    },
    voice_local_laya_setup: ({ action }) => {
      if (action === "cancel") state.builtin.local.laya_setup = { state: "cancelled" };
      return structuredClone(state.builtin);
    },
    voice_device_set_status: ({ deviceId, status }) => {
      const target = state.builtin.devices.find((item) => item.device_id === deviceId);
      if (!target) {
        const err = new Error("找不到该设备");
        err.code = "voice_device_not_found";
        throw err;
      }
      target.status = status;
      if (status === "revoked") {
        state.builtin.sessions = state.builtin.sessions.filter((item) => item.device_id !== deviceId);
      }
      return structuredClone(state.builtin);
    },
    voice_device_rename: ({ deviceId, name }) => {
      const target = state.builtin.devices.find((item) => item.device_id === deviceId);
      if (!target) {
        const err = new Error("找不到该设备");
        err.code = "voice_device_not_found";
        throw err;
      }
      target.name = String(name || "").trim().slice(0, 32);
      return structuredClone(state.builtin);
    },
    voice_device_remove: ({ deviceId }) => {
      const target = state.builtin.devices.find((item) => item.device_id === deviceId);
      if (!target) {
        const err = new Error("找不到该设备");
        err.code = "voice_device_not_found";
        throw err;
      }
      if (target.status === "revoked") {
        const err = new Error("已撤销的设备不能移除，以免绕过撤销限制；如需恢复连接请点“允许”");
        err.code = "voice_device_revoked";
        throw err;
      }
      state.builtin.devices = state.builtin.devices.filter((item) => item.device_id !== deviceId);
      state.builtin.sessions = state.builtin.sessions.filter((item) => item.device_id !== deviceId);
      delete state.builtin.device_prefs[deviceId];
      return structuredClone(state.builtin);
    },
    voice_device_request: ({ deviceId, request, value }) => {
      if (request === "set_volume" && value && typeof value.volume === "number") {
        state.builtin.device_prefs[deviceId] = { ...(state.builtin.device_prefs[deviceId] || {}), volume: value.volume };
      }
      if (request === "set_talk_mode" && value && typeof value.mode === "string") {
        state.builtin.device_prefs[deviceId] = { ...(state.builtin.device_prefs[deviceId] || {}), talk_mode: value.mode };
      }
      return { requested: request };
    },
    voice_usb_provision: ({ input }) => {
      switch (input?.action) {
        case "ports":
          return { ports: structuredClone(state.usbPorts), laser_busy: false };
        case "open_wifi_settings":
          assert.deepEqual(Object.keys(input).sort(), ["action", "target"], "打开设置只带固定的页面类别");
          state.wifiSettingsOpened.push(input.target);
          state.wifiPermission = "granted";
          return { opened: true };
        case "wifi_current":
          assert.deepEqual(Object.keys(input), ["action"], "读本机 Wi-Fi 不带串口等其他字段");
          if (state.wifiPermission !== "granted") {
            return {
              platform: "macos",
              permission: state.wifiPermission,
              current: null,
              networks: [],
              hint: "MOSS 没有“定位服务”权限，macOS 因此不给出 Wi-Fi 名称（MOSS 不读取、不保存位置）。",
            };
          }
          return {
            platform: "macos",
            permission: "granted",
            current: { ssid: "OfficeNet", signal: 80, bands: ["5g"], band_signals: { "5g": 80 }, secure: true, current: true },
            networks: [],
            hint: null,
          };
        case "wifi_scan":
          return {
            platform: "macos",
            permission: "granted",
            current: { ssid: "OfficeNet", signal: 80, bands: ["5g"], band_signals: { "5g": 80 }, secure: true, current: true },
            networks: [
              { ssid: "OfficeNet", signal: 80, bands: ["5g"], band_signals: { "5g": 80 }, secure: true, current: true },
              { ssid: "StudioNet", signal: 72, bands: ["2.4g", "5g"], band_signals: { "2.4g": 35, "5g": 72 }, secure: true, wpa3_only: false, current: false },
              { ssid: "CafeFree", signal: 40, bands: ["2.4g"], band_signals: { "2.4g": 40 }, secure: false, wpa3_only: false, current: false },
              { ssid: "StrictWpa3", signal: 30, bands: ["2.4g"], band_signals: { "2.4g": 30 }, secure: true, wpa3_only: true, current: false },
            ],
            hint: null,
          };
        case "inspect":
          assert.equal(input.port, "/dev/cu.usbmodem14201");
          state.usbInspectCount += 1;
          return {
            device: { chip: "esp32s3", mac_address: "dc:da:0c:11:22:33", flash_size: "16MB" },
            partition: { label: "nvs", offset: "0x9000", size: 20480, all_labels: ["nvs", "otadata", "phy_init", "ota_0", "ota_1", "assets"], has_xiaozhi_markers: true },
            known_device: null,
            nvs: {
              wifi_slots: [{ slot: 0, ssid: "HomeNet", has_password: true, channel: 6 }],
              ota_url: state.usbInspectCount === 1 ? "http://192.0.2.99:8003/xiaozhi/ota/" : state.builtin.ota_url,
              max_tx_power: 0,
              remember_bssid: false,
              sleep_mode: false,
              sleep_dim_min: 0,
              sleep_off_min: 0,
            },
          };
        case "write":
          assert.equal(input.confirmed, true, "写入板子前必须完成内联确认");
          assert.equal(input.expected_mac, "dc:da:0c:11:22:33");
          return {
            device: { chip: "esp32s3", mac_address: "dc:da:0c:11:22:33", flash_size: "16MB" },
            partition: { label: "nvs", offset: "0x9000", size: 20480, all_labels: ["nvs", "otadata", "phy_init", "ota_0", "ota_1", "assets"], has_xiaozhi_markers: true },
            known_device: { device_id: "dc:da:0c:11:22:33", name: "ESP32-S3", status: "allowed", model: "esp32s3", firmware_version: "usb" },
            nvs: {
              wifi_slots: [
                ...(input.patch?.new_wifi?.ssid ? [{ slot: 1, ssid: input.patch.new_wifi.ssid, has_password: Boolean(input.patch.new_wifi.password), channel: null }] : []),
                { slot: 0, ssid: "HomeNet", has_password: true, channel: 6 },
              ],
              ota_url: input.patch?.ota_url ?? state.builtin.ota_url,
              max_tx_power: input.patch?.max_tx_power ?? 0,
              remember_bssid: Boolean(input.patch?.remember_bssid),
              sleep_mode: Boolean(input.patch?.sleep_mode),
              sleep_dim_min: input.patch?.sleep_dim_min ?? 0,
              sleep_off_min: input.patch?.sleep_off_min ?? 0,
            },
          };
        default:
          throw new Error(`Unexpected voice_usb_provision action: ${input?.action}`);
      }
    },
  };
  await page.exposeFunction("__fakeInvoke", async (command, args = {}) => {
    calls.push({ command, args: structuredClone(args) });
    if (!handlers[command]) throw new Error(`Synthetic Tauri command unavailable: ${command}`);
    return handlers[command](args);
  });
  await context.addInitScript(() => {
    window.__TAURI__ = { core: { invoke: (command, args) => window.__fakeInvoke(command, args) }, event: { listen: async (name, handler) => {
      window.addEventListener(name, handler);
      return () => window.removeEventListener(name, handler);
    } } };
  });
  const dryRunState = { enabled: false, max_feed_mm_min: 2000, laserConnected: false };
  const dryRunPayload = () => ({
    laser_dry_run_enabled: dryRunState.enabled,
    dry_run_max_feed_mm_min: dryRunState.max_feed_mm_min,
    laser_dry_run_effective_max_feed_mm_min: Math.floor(dryRunState.max_feed_mm_min / 2),
    laser_dry_run_remaining_seconds: dryRunState.enabled ? 3600 : 0,
    laser_dry_run_expires_at: dryRunState.enabled ? 1_790_003_600 : null,
    laser_dry_run_ttl_seconds: 3600,
  });
  await context.route("**/*", async (route) => {
    const target = new URL(route.request().url());
    if (target.origin === new URL(local).origin && !target.pathname.startsWith("/api/") && !target.pathname.startsWith("/v1/")) {
      return route.continue();
    }
    if (target.hostname === "127.0.0.1" && target.port === "9666" && target.pathname === "/v1/approvals" && target.searchParams.get("status") === "all") {
      // n68：失败的审批显示原因与错误码；标题按后端 limit 写“最近 N 条”
      const approvals = [{ approval_id: "apr_fail", status: "failed", kind: "laser_job", summary: "椴木书签", source: "voice", created_at: 1_790_000_000, outcome: { success: false, message: "控制器忙，未开始加工", error_code: "controller_busy" } }];
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { approvals, limit: 50, server_time: 1_790_000_100, ttl_seconds: 120 } }) });
    }
    if (target.hostname === "127.0.0.1" && target.port === "9666" && target.pathname === "/api/workflow" && route.request().method() === "POST") {
      const body = route.request().postDataJSON?.() || {};
      if (body.action === "recent") {
        const workflows = [
          {
            workflow_id: "wf_ai_voice_1",
            origin: "voice",
            status: "completed",
            created_at: 1_790_000_200,
            input: { text: "小智刻字", material: "椴木", thickness_mm: 3 },
          },
          {
            workflow_id: "wf_ai_mcp_2",
            origin: "mcp_bridge",
            status: "preview_ready",
            created_at: 1_790_000_300,
            input: { text: "接入点标牌", material: "亚克力", thickness_mm: 3 },
          },
          {
            workflow_id: "wf_manual_skip",
            origin: "desktop",
            status: "completed",
            created_at: 1_790_000_400,
            input: { text: "手工任务不应出现在AI记录", material: "椴木", thickness_mm: 3 },
          },
        ];
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { workflows } }) });
      }
    }
    if (target.hostname === "127.0.0.1" && target.port === "9666" && target.pathname === "/api/connection/check" && route.request().method() === "POST") {
      dryRunState.laserConnected = true;
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: { connected: true, network_connected: true, serial_connected: true, summary: "Idle ($32=1)" } }),
      });
    }
    if (target.pathname === "/api/ai/providers" && route.request().method() === "GET") {
      const tts = state.builtin.registry_bindings.voice_tts;
      const aliScope = { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" };
      return route.fulfill({ json: { success: true, result: {
        registry_revision: tts.registry_revision + (state.staleRegistry ? 1 : 0),
        providers: [{
          id: "ali",
          name: "百炼",
          protocol: "dashscope",
          enabled: true,
          has_key: true,
          key_hint: "sk-ab••••9f2c",
          models: [
            { id: tts.model_id, detected_capabilities: ["tts"], capability_overrides: null },
            { id: "qwen-vl-max", detected_capabilities: ["chat", "vision"], capability_overrides: null },
          ],
          binding_scope: state.aliMoved ? { ...aliScope, canonical_origin: "https://moved.example:443" } : aliScope,
        }, {
          id: "ts",
          name: "TypeSafe",
          protocol: "typesafe",
          enabled: true,
          has_key: true,
          key_hint: "ts-ab••••9f2c",
          models: [{ id: "jev-latest", detected_capabilities: ["chat"], capability_overrides: null }],
          binding_scope: { protocol: "typesafe", canonical_origin: "https://api.typesafe.ai:443", approved_service_path_prefix: "" },
        }],
        slots: {
          voice_tts: { mode: "registry_ref", provider_id: tts.provider_id, model_id: tts.model_id, expected_binding_scope: aliScope, extras: { speed: tts.speed, voice: tts.voice } },
          voice_vision: { mode: "registry_ref", provider_id: "ali", model_id: "qwen-vl-max", expected_binding_scope: aliScope, extras: {} },
          voice_jev: {
            mode: "registry_ref",
            provider_id: "ts",
            model_id: "jev-latest",
            expected_binding_scope: { protocol: "typesafe", canonical_origin: "https://api.typesafe.ai:443", approved_service_path_prefix: "" },
          },
        },
      } } });
    }
    if (target.pathname === "/api/ai/slots/voice_tts" && route.request().method() === "PUT") {
      state.ttsWrites ??= [];
      const body = route.request().postDataJSON();
      state.ttsWrites.push(body);
      const tts = state.builtin.registry_bindings.voice_tts;
      tts.voice = body.binding.extras.voice;
      tts.registry_revision++;
      return route.fulfill({ json: { success: true, result: { registry_revision: tts.registry_revision, data: body.binding } } });
    }
    if (target.hostname === "127.0.0.1" && target.port === "9666" && target.pathname === "/api/jev/status" && route.request().method() === "GET") {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: {
            enabled: Boolean(state.builtin.jev?.feedback_enabled),
            endpoint: "https://openrouter.ai/api/alpha/decisions",
            model: "typesafe/jev-1.13",
            provider: "OpenRouter",
            configured: true, source: "registry_openrouter", reason: "",
          },
        }),
      });
    }
    if (target.hostname === "127.0.0.1" && target.port === "9666" && target.pathname === "/api/settings" && route.request().method() === "POST") {
      const body = route.request().postDataJSON?.() || {};
      state.httpSettingsCalls = state.httpSettingsCalls || [];
      state.httpSettingsCalls.push(body);
      if (body.laser_dry_run_enabled === true && !dryRunState.laserConnected) {
        return route.fulfill({
          status: 409,
          contentType: "application/json",
          body: JSON.stringify({ success: false, result: "请先连接激光雕刻机后再开启空跑模式", detail: { error_code: "laser_not_connected" } }),
        });
      }
      if (typeof body.jev_enabled === "boolean" && state.builtin.jev) {
        state.builtin.jev.feedback_enabled = body.jev_enabled;
      }
      if (typeof body.dry_run_max_feed_mm_min === "number") dryRunState.max_feed_mm_min = body.dry_run_max_feed_mm_min;
      if (typeof body.laser_dry_run_enabled === "boolean") dryRunState.enabled = body.laser_dry_run_enabled;
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { ...dryRunPayload(), message: "已保存" } }) });
    }
    if (target.hostname === "127.0.0.1" && target.port === "9666" && target.pathname === "/api/device/link-check") {
      if (route.request().method() === "POST") {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: {
              target: "192.0.2.88:23",
              lines_per_sec: 800,
              measured_lines_per_sec: 800,
              photo_feed_hint_mm_per_min: 4000,
            },
          }),
        });
      }
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: { targets: [] } }),
      });
    }
    if (target.hostname === "127.0.0.1" && target.port === "9666") {
      if (target.pathname === "/api/system/info" && route.request().method() === "GET") {
        systemInfoGets += 1;
      }
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: { mcp: {}, voice: { mode: state.mode }, approvals: [], can_edit_operator_settings: true, ...dryRunPayload() },
        }),
      });
    }
    return route.abort("blockedbyclient");
  });

  const last = (command) => [...calls].reverse().find((call) => call.command === command);
  const confirmDialog = async (button) => {
    const dialog = page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: button, exact: true }) });
    await dialog.waitFor();
    const id = await dialog.getAttribute("aria-labelledby");
    await dialog.getByRole("button", { name: button, exact: true }).click();
    await page.locator(`[aria-labelledby="${id}"]`).waitFor({ state: "detached" });
  };
  const nav = (name) => page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name, exact: true }).click();
  const openVoice = async () => {
    await nav("设备");
    await page.getByTestId("device-entry-voice").click();
    await page.locator("#voice-mode-card").waitFor();
  };
  const openAdvanced = async () => {
    await nav("设置");
    await page.getByTestId("settings-entry-advanced").click();
  };
  const openGroup = async (id) => {
    const header = page.locator(`#voice-group-${id} > [data-voice-group-header]`);
    if ((await header.getAttribute("aria-expanded")) !== "true") await header.click();
  };
  const surface = page.locator("[data-voice-page]");
  const row = (title) => surface.getByRole("button", { name: new RegExp("^" + title) }).first();
  const onPage = async (name) => {
    await page.locator('[data-voice-page="' + name + '"]').waitFor();
    assert.equal(new URL(page.url()).pathname, "/device/voice" + (name === "start" ? "" : "/" + name));
    assert.equal(await page.locator("#voice-render-error").count(), 0);
    assert.ok(await page.locator("header[data-estop-anchor]").isVisible());
  };
  const home = async () => {
    if (await page.locator("#voice-mode-card").count()) return;
    await openVoice();
  };
  const visit = async (name, ...titles) => {
    await home();
    for (const title of titles) await row(title).click();
    await onPage(name);
  };
  const openModel = async () => {
    if (!await page.locator("#voice-builtin-models-panel").count()) await visit("model", "用什么模型");
    await page.locator("#voice-builtin-mix-bar").waitFor();
  };
  const back = async () => surface.locator(".m-page-back button").click();
  const cancel = async () => {
    const dialog = page.getByRole("alertdialog");
    await dialog.locator('[data-dialog-action="cancel"]').click();
    await dialog.waitFor({ state: "detached" });
  };
  const checkStickyBar = async (selector, bottom) => {
    const offsets = await page.locator(`.m-main ${selector}`).evaluate((bar) => {
      const main = bar.closest(".m-main");
      const previous = main.scrollTop;
      // 页签吸附要在滚过页签原位后才成立，与表单排在第几张卡无关，所以滚到底单独量。
      const tabGap = document.querySelector("header[data-estop-anchor]").getBoundingClientRect().top;
      // 让表单只露出开头一段，确认底栏能从下方滚出屏幕的表单中浮上来。
      main.scrollTop += bar.parentElement.getBoundingClientRect().top + bar.offsetHeight + 32 - innerHeight;
      const bottomGap = innerHeight - bar.getBoundingClientRect().bottom;
      main.scrollTop = previous;
      return { tabGap, bottomGap };
    });
    assert.ok(Math.abs(offsets.tabGap) <= 1, `急停顶栏始终固定，间距 ${offsets.tabGap}px`);
    assert.ok(Math.abs(offsets.bottomGap - bottom) <= 1, `${selector} 贴底间距 ${offsets.bottomGap}px`);
  };
  // n213 ⑤：次要字段收在“高级”折叠里（云端供应商 / 本地模型 / 对话体验 / Jev 共用 AdvancedFold）；测试里需要时先展开
  const openFold = async (id) => {
    const fold = page.locator(`#${id}`);
    if (!(await fold.evaluate((el) => el.open))) await fold.locator("> summary").click();
  };
  const shot = async (name, options = {}) => {
    if (writeBaseline) await page.screenshot({ path: path.join(baselineDir, `${name}.png`), ...options });
  };

  await page.goto(new URL("voice", local).href, { waitUntil: "domcontentloaded" });
  await page.locator("#voice-mode-card").waitFor();
  await onPage("start");
  assert.equal(await surface.getByRole("tab").count(), 0);
  assert.equal(await surface.locator("#voice-live-debug, #xiaozhi-usb-card, #voice-builtin-devices").count(), 0);
  for (const title of ["用什么模型", "记忆和隐私", "小智硬件", "唤醒词"]) assert.equal(await row(title).count(), 0);
  await page.locator("#voice-ota-hint-close").click();
  assert.equal(await page.locator("#voice-ota-hint").count(), 0);
  await visit("model/more", "加工反馈模型");
  await page.locator("#voice-group-official-jev").waitFor();
  await nav("设置");
  await page.getByTestId("settings-entry-ai").click();
  await page.locator("#settings-open-key-manager-btn").waitFor();
  assert.equal(await page.locator("#settings-jev").count(), 0, "桌面端偏好设置不再显示 Jev");
  assert.equal(
    await page.locator("#settings-laser-bench-section, #settings-laser-dry-run-toggle, #voice-laser-dry-run-toggle").count(),
    0,
    "LD：偏好设置中不再出现激光测试卡片与空跑开关",
  );
  await openVoice();
  // LD / AI 中心：语音中心记录与诊断不再挂载 AI 联调与测试、也不显示搬迁提示，经左侧「AI 中心」进入；官方链路下仅渲染激光雕刻机测试子块，开启空跑须二次确认并点亮顶栏标记
  await visit("events", "最近发生了什么");
  assert.equal(await page.locator("#voice-ai-bench-moved").count(), 0, "不再显示“已移到 AI 中心”的提示条");
  assert.equal(await page.locator("#voice-group-ai-bench-hub").count(), 0, "语音中心记录与诊断不再直接挂载 AI 联调与测试");
  await openAdvanced();
  await page.locator("#ai-center-page").waitFor();
  assert.ok(await page.locator("#voice-group-ai-tuning").isVisible(), "AI 中心显示 AI 调机分组");
  assert.ok(await page.locator("#voice-group-ai-testing").isVisible(), "AI 中心显示 AI 测试与验收分组");
  assert.ok(await page.locator("#voice-group-ai-records").isVisible(), "AI 中心显示 AI 任务记录分组");
  // r109 二期：待实机验收清单勾选备忘、脱敏复制提示语与重置
  await page.locator("#ai-hardware-acceptance > summary").click();
  await page.locator("#ai-hw-list").waitFor({ state: "visible" });
  await page.locator("#ai-hw-check-hw-link-check").check();
  assert.match(await page.locator("#ai-hw-progress-pill").innerText(), /剩余 5 \/ 6/);
  await page.evaluate(() => {
    window.__copiedText = "";
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (txt) => { window.__copiedText = String(txt); } },
    });
  });
  await page.locator("#ai-hw-note").fill("测试机 192.168.1.77");
  await page.locator("#ai-hw-copy-pending").click();
  await page.locator("#ai-hw-copy-pending").filter({ hasText: /已复制提示语/ }).waitFor();
  const hwCopied = await page.evaluate(() => window.__copiedText || "");
  assert.match(hwCopied, /未勾选的 5 项/);
  assert.doesNotMatch(hwCopied, /192\.168\.1\.77/);
  await page.locator("#ai-hw-reset").click();
  assert.match(await page.locator("#ai-hw-progress-pill").innerText(), /剩余 6 \/ 6/);
  await page.locator("#ai-hardware-acceptance > summary").click();
  // r109 二期：AI 任务记录分组默认折叠，展开后按来源显示 AI 任务与审批记录（过滤手工任务，纯只读）
  assert.equal(
    await page.locator("#voice-group-ai-records > [data-voice-group-header]").getAttribute("aria-expanded"),
    "false",
    "AI 任务记录分组默认收起",
  );
  await openGroup("ai-records");
  await page.locator("#ai-records-list").waitFor({ state: "visible" });
  const allRecordsText = await page.locator("#ai-records-list").innerText();
  assert.match(allRecordsText, /小智刻字/);
  assert.match(allRecordsText, /接入点标牌/);
  assert.match(allRecordsText, /椴木书签/);
  assert.match(allRecordsText, /控制器忙，未开始加工（错误码 controller_busy）/);
  assert.doesNotMatch(allRecordsText, /手工任务不应出现在AI记录/, "手工任务不得混入 AI 任务记录");
  assert.equal(await page.locator("#ai-records-list button").count(), 0, "AI 任务记录列表内不得渲染任何批准、拒绝或发送按钮");
  await page.locator("#ai-records-source").selectOption("mcp_bridge");
  const mcpOnlyText = await page.locator("#ai-records-list").innerText();
  assert.match(mcpOnlyText, /接入点标牌/);
  assert.doesNotMatch(mcpOnlyText, /小智刻字/);
  await page.locator("#ai-records-source").selectOption("all");
  await page.locator("#ai-records-tab-approvals").click();
  const aprOnlyText = await page.locator("#ai-records-list").innerText();
  assert.match(aprOnlyText, /椴木书签/);
  assert.doesNotMatch(aprOnlyText, /接入点标牌/);
  await page.locator("#ai-records-tab-all").click();
  assert.ok(await page.locator("#ai-tuning-connect").isVisible(), "未连接激光机时 AI 调机顶部统一栏显示连接设备入口");
  assert.equal(await page.locator("#voice-group-ai-bench-hub").count(), 0, "联调内容直接平铺在「AI 测试与验收」内，不再套第二层分组框");
  assert.match(await page.locator("#voice-group-ai-testing > [data-voice-group-header]").innerText(), /激光雕刻机测试 ·/, "LD：非 builtin 模式摘要调整为激光状态");
  assert.ok(await page.locator("#voice-group-ai-testing #voice-laser-bench-box").isVisible(), "LD：非 builtin 模式显示激光雕刻机测试子块");
  assert.equal(
    await page.locator("#voice-group-ai-testing #voice-ai-bench-checklist, #voice-group-ai-testing #voice-ai-bench-prompt-actions, #voice-group-ai-testing #voice-bench-recordings-fold").count(),
    0,
    "LD：非 builtin 模式下不显示小智语音联调提示词与录音台",
  );
  // n259：桌面端官方小智模式下也显示宿主调试开关、已用次数与语音未运行诚实提示
  const officialDebugSwitch = page.locator("#voice-group-ai-testing #voice-debug-inject-switch");
  await officialDebugSwitch.waitFor({ state: "visible" });
  assert.equal(await officialDebugSwitch.isChecked(), false, "官方模式下调试开关默认关闭");
  await officialDebugSwitch.click();
  await confirmDialog("开启调试注入");
  await page.waitForFunction(() => document.querySelector("#voice-debug-inject-switch")?.checked === true);
  assert.match(await page.locator("#voice-debug-inject-quota").innerText(), /已用 0\/100/);
  assert.match(await page.locator("#voice-ai-bench-item-debug_inject").innerText(), /模型测试可用，真小智测试要先启动语音/);
  await officialDebugSwitch.click();
  await page.waitForFunction(() => document.querySelector("#voice-debug-inject-switch")?.checked === false);
  const officialDryRunToggle = page.locator("#voice-group-ai-testing #voice-laser-dry-run-toggle");
  assert.equal(await officialDryRunToggle.isChecked(), false, "空跑开关默认关闭");
  assert.equal(await officialDryRunToggle.isDisabled(), true, "r79：未连接激光机时必须禁用空跑开关");
  assert.equal(await page.locator("#ai-center-page").getByRole("button", { name: "连接设备" }).count(), 1, "未连接时整页只留顶部一个「连接设备」");
  assert.equal(await page.locator("#ai-center-page").getByText("未连接", { exact: true }).count(), 1, "未连接状态只显示一处");
  assert.doesNotMatch(await page.locator("#voice-laser-bench-status").innerText(), /未连接/);
  assert.match(await page.locator("#voice-laser-bench-hint").innerText(), /请先连接激光雕刻机后再开启真机空跑/);
  // 未连接时用真实鼠标坐标直接点击被禁用的「允许 AI 真机空跑测试」复选框（含 input 小方块位置），验证穿透触发提示且点「去连接设备」直达统一连接弹窗
  const dryRunLabelBox = await page.locator('#voice-group-ai-testing label[for="voice-laser-dry-run-toggle"]').boundingBox();
  assert.ok(dryRunLabelBox, "空跑开关标签须可见");
  await page.mouse.click(dryRunLabelBox.x + 8, dryRunLabelBox.y + dryRunLabelBox.height / 2);
  await confirmDialog("去连接设备");
  const connModal = page.locator("#device-connection-modal");
  await connModal.waitFor();
  await connModal.locator("#conn-network-host").fill("192.0.2.88");
  await connModal.locator("#conn-probe-btn").click();
  await connModal.locator("#conn-probe-status").filter({ hasText: /Idle/ }).waitFor();
  assert.ok(await connModal.locator("#conn-link-check-goto").isVisible(), "设备连接面板已连接时只保留「去 AI 中心体检」入口");
  assert.equal(await connModal.locator("#conn-link-check-btn").count(), 0, "设备连接面板不再直接提供测通信速度按钮");
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached" });
  assert.ok(await page.locator("#ai-link-check-btn").isVisible(), "连接后 AI 中心机器体检卡片显示测通信速度按钮");
  assert.equal(await officialDryRunToggle.isDisabled(), false, "r79：激光机握手连通后空跑开关解锁");
  await officialDryRunToggle.click();
  await confirmDialog("开启空跑");
  await page.waitForFunction(() => document.querySelector("#voice-laser-dry-run-toggle")?.checked === true);
  await page.locator("#nav-dry-run-badge").getByText("空跑，不出光").or(page.getByText("空跑，不出光", {exact:true})).waitFor();
  assert.match(await page.locator("#nav-dry-run-badge").getAttribute("title"), /空跑模式（不出光 · 最快 1000 mm\/min/);
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-official-on.png"),
    });
  }
  await officialDryRunToggle.click();
  await page.waitForFunction(() => document.querySelector("#voice-laser-dry-run-toggle")?.checked === false);
  await page.locator("#nav-dry-run-badge").waitFor({ state: "detached" });
  await openVoice();
  await page.locator("#voice-mode-card").waitFor();
  await onPage("start");
  assert.match(await page.locator("#voice-live-summary").innerText(), /小智官方/);
  assert.equal(await surface.locator("[data-metric]:visible").count(), 0);
  assert.ok(await surface.locator("#voice-live-summary .moss-eye").evaluate(el => el.getBoundingClientRect().width >= 40 && el.getBoundingClientRect().height >= 40));
  await row("连接详情").click();
  assert.equal(await surface.locator("[data-metric]").count(), 4);
  assert.equal(await page.locator("#voice-ota-hint").count(), 0);
  await visit("mode/off", "官方接入点");
  assert.match(await surface.innerText(), /主接入点[\s\S]*已连接/);
  await page.locator("#voice-extra-endpoint").waitFor();
  assert.ok(await page.locator("#voice-extra-endpoint-add").isDisabled());
  for (const id of ["#voice-official-endpoint", "#voice-extra-endpoint"]) await page.locator(id).fill("synthetic-secret");
  await page.evaluate(() => window.dispatchEvent(new Event("moss:window-hidden")));
  await page.waitForFunction(() => ["#voice-official-endpoint", "#voice-extra-endpoint"].every(id => document.querySelector(id)?.value === ""));
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  assert.equal(await page.locator("#voice-endpoint-primary").count(), 1);
  assert.equal(await page.locator("#voice-builtin-card").count(), 0);
  await shot("voice-official");
  await visit("tools", "刻东西、查材料、看图");
  await page.locator('[data-tool="laser_workflow_tool"]').getByText(/刻字与图片/).waitFor();
  assert.ok(await page.locator("#voice-tool-laser_safe_action_tool").isDisabled());
  assert.equal(await page.locator("#voice-tools-full-switch").count(), 0, "不再显示完整工具（高级）开关");
  assert.equal(await page.locator("#voice-tools-group-advanced").count(), 0, "不再显示高级重复工具分组");
  assert.equal(await page.locator("#voice-tool-prompts").count(), 0, "不再显示面向开发者的施工提示词折叠块");
  assert.equal(await page.locator("#voice-group-mcp, #voice-group-agent").count(), 0);
  await visit("adv/developer", "高级", "外部工具和本机代理");
  assert.match(await page.locator("#voice-group-mcp > [data-voice-group-header]").innerText(), /第三方 MCP 工具/, "外部工具仍叫第三方 MCP 工具，和内置工具区分开");
  await openGroup("mcp");
  assert.ok(await page.locator("#voice-mcp-card").getByText(/MOSS 内置工具/).isVisible(), "MCP 卡说明与内置工具的区别");
  await visit("mode/off", "官方接入点");
  assert.equal(await page.locator("#voice-group-settings-builtinAdvanced").count(), 0, "内置端口与常连模式不属于官方链路");
  const save = page.locator("#voice-settings-save-official");
  assert.ok(await save.isDisabled(), "没改动不能保存");
  await page.locator("#voice-official-endpoint").fill("wss://api.example.test/mcp/?token=fake-ui-token");
  assert.equal(await page.locator("#voice-official-endpoint").getAttribute("type"), "password");
  await back();
  await cancel();
  await onPage("mode/off");
  assert.equal(await page.locator("#voice-official-endpoint").inputValue(), "wss://api.example.test/mcp/?token=fake-ui-token", "切换标签不丢填写");
  await save.click();
  await page.locator("[role=status]").filter({ hasText: "已保存官方接入点" }).filter({ hasText: "正在重新连接小智" }).waitFor();
  assert.deepEqual(last("voice_save_settings").args.settings, { official_mcp_endpoint: "wss://api.example.test/mcp/?token=fake-ui-token" }, "只提交本组字段");
  assert.equal(await page.locator("#voice-official-endpoint").inputValue(), "");
  assert.ok(await save.isDisabled());
  assert.ok(!(await page.locator("body").innerText()).includes("fake-ui-token"), "令牌不回显");
  await visit("mode", "由谁来回答");
  assert.equal(await surface.locator(".m-row-btn").count(), 2);
  await back();
  await onPage("start");
  await page.locator("#voice-mode-toggle").click();
  assert.equal(await page.locator("#voice-mode-self_hosted").count(), 0, "没有自建服务端选项");

  // 4. 切到内置：确认框 → 切换；内置尚未启动且未配齐模型时顶栏显示「还差 N 步」
  await page.locator("#voice-mode-builtin").click();
  // 等确认框真正弹出来再截图（基线要的是切换前的确认框）
  await page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: "确认切换", exact: true }) }).waitFor();
  // 确认框有入场动画：截图时让动画直接到结束状态
  await shot("voice-mode-confirm", { animations: "disabled" });
  const modeDialog = page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: "确认切换", exact: true }) });
  assert.match(await modeDialog.innerText(), /official → builtin/);
  assert.equal(last("voice_mode_changes").args.mode, "builtin");
  await modeDialog.locator('[data-dialog-action="cancel"]').click();
  await modeDialog.waitFor({ state: "detached" });
  assert.equal(calls.filter((call) => call.command === "voice_set_mode").length, 0, "取消确认不切换");
  await page.locator("#voice-mode-builtin").click();
  await confirmDialog("确认切换");
  await waitUntil(() => state.mode === "builtin");
  await back();
  await onPage("start");
  await row("小智硬件").waitFor();
  assert.equal(last("voice_set_mode").args.mode, "builtin");
  await page.locator("#voice-topbar-todo").filter({ hasText: /还差 \d 步/ }).click();
  await onPage("help");
  await page.locator("#voice-builtin-checklist").waitFor();
  for (const key of ["service", "models"]) assert.ok(await page.locator("#voice-setup-step-" + key).isVisible());
  assert.equal(await page.locator("#voice-setup-step-device").count(), 0, "已允许设备，无需重复设置");
  await page.locator("#voice-ota-hint").waitFor();
  await page.locator("#voice-setup-step-models").click();
  await onPage("model");
  console.log("voice mode, official diagnostics and safety passed");
  // 5. 语音中心原地配置模型状态（零“账本”黑话、不跳画板），录音只交给绑定的百炼账号。
  await openModel();
  assert.equal(await page.locator("#voice-group-builtin-model-llm > [data-voice-group-header]").getAttribute("aria-expanded"), "true", "未配置大模型时云端大模型卡默认展开");
  assert.equal(await page.locator("#voice-group-builtin-model-asr > [data-voice-group-header]").getAttribute("aria-expanded"), "false", "闲置云端识别卡默认收起");
  assert.equal(await page.locator("#voice-group-builtin-model-tts > [data-voice-group-header]").getAttribute("aria-expanded"), "false", "闲置云端合成卡默认收起");
  await openGroup("builtin-model-llm");
  const llmHeader = page.locator("#voice-group-builtin-model-llm > [data-voice-group-header]");
  assert.match(await llmHeader.innerText(), /未绑定/);
  assert.doesNotMatch(await page.locator("#voice-group-builtin-model-llm").innerText(), /账本/, "零“账本”黑话");
  assert.equal(await page.locator("#voice-registry-goto-llm").count(), 0, "不再跨页跳转去账本绑定");
  assert.equal(await page.locator('#voice-group-builtin-model-llm [data-slot-configurator="voice_llm"]').count(), 1, "大模型卡原地嵌入 InlineSlotConfigurator");
  state.builtin.registry_bindings.voice_llm = {
    binding_mode: "registry_ref", provider_name: "本机", provider_id: "gw", protocol: "local_gateway", model_id: "fake-model", valid: true,
  };
  await page.clock.fastForward(4100);
  await llmHeader.filter({ hasText: "fake-model" }).waitFor();
  await openGroup("builtin-model-tts");
  await page.locator('#voice-group-builtin-model-tts [data-open-source="ali"]').click();
  await checkStickyBar('[data-anchor-bar="voice_tts"]', 0);
  const clone = page.locator("#voice-dashscope-clone");
  await clone.getByText("读取复刻音色").click();
  const voices = clone.getByLabel("绑定复刻音色");
  await voices.waitFor();
  const target = { provider_id: "ali", model: "qwen-audio-3.1-tts-flash" };
  assert.deepEqual(last("voice_builtin_models_list").args, { section: "tts_voices", input: target });
  assert.equal(await voices.locator("option").count(), 3, "只列出与当前模型匹配的音色");
  assert.equal(await voices.locator("option").nth(2).isDisabled(), true, "训练中音色不能绑定");
  state.staleRegistry = true;
  await voices.selectOption({ index: 1 });
  await clone.getByRole("alert").filter({ hasText: "模型配置已变化" }).waitFor();
  assert.equal(state.ttsWrites, undefined);
  state.staleRegistry = false;
  // 供应商地址改过、还没重新确认：换音色不能顺带认下新地址
  state.aliMoved = true;
  await voices.selectOption({ index: 1 });
  await clone.getByRole("alert").filter({ hasText: "供应商地址改过" }).waitFor();
  assert.equal(state.ttsWrites, undefined);
  state.aliMoved = false;
  await page.locator("#voice-builtin-voice-clone-input-tts").setInputFiles({
    name: "moss-sample.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from("UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=", "base64"),
  });
  await clone.getByRole("status").filter({ hasText: "保存并绑定" }).waitFor();
  const upload = last("voice_builtin_models_test").args;
  assert.equal(upload.section, "tts_clone");
  assert.match(upload.input.audio_base64, /^data:audio\/wav;base64,/);
  assert.deepEqual(upload.input, { ...target, file_name: "moss-sample.wav", audio_base64: upload.input.audio_base64, speed: 1.25 });
  assert.deepEqual(state.ttsWrites, [{
    expected_registry_revision: 7,
    binding: {
      mode: "registry_ref", provider_id: "ali", model_id: target.model,
      expected_binding_scope: { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" },
      extras: { voice: "qwen-tts-vc-mossclone-voice-001", speed: 1.25 },
    },
  }]);
  await clone.locator(".voice-inuse-pill").filter({ hasText: "mossclone" }).waitFor();
  // 5c. 顶部四栏自由混搭下拉框（大模型 + 语音识别 + 语音合成 + 拾音判停）：直接在顶部下拉框选本地合成与本地判停，下方卡片原地配置模型或下载
  await page.locator("#voice-builtin-mix-select-tts").selectOption("local:kokoro");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为本地语音合成" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.tts, true, "语音合成切换为本地模型");
  assert.equal(last("voice_local_save").args.settings.tts_model, "kokoro");
  assert.equal("asr" in last("voice_local_save").args.settings, false, "单分区切换补丁不跨区携带语音识别开关");
  assert.equal(Boolean(state.builtin.local.settings.asr), false, "语音识别保持云端不变");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("local:silero_vad");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为本地拾音判停（Silero VAD）" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.vad, true, "拾音判停切换为本地 Silero VAD");
  assert.equal(last("voice_local_save").args.settings.vad_model, "silero_vad");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("energy");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为内置能量判停" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.vad, false, "可随时切回内置能量判停");
  await page.locator("#voice-builtin-mix-select-tts").selectOption("cloud");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为云端模型" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.tts, false, "可随时在顶部下拉框切回云端语音合成");
  // 5d. 顶部五栏按真实语音执行链路排序（拾音判停 -> 语音识别 -> Jev 前置粗筛 -> 大模型 -> 语音合成），且右上角偏好设置不再重复渲染 Jev
  const mixOrder = await page.locator("#voice-builtin-mix-bar .voice-mix-field").evaluateAll((els) => els.map((el) => el.id));
  // 「对话流程（5 步）」五栏的下拉框必须在同一水平线上（推荐行只加在下拉框下方，不能把它顶歪）
  const mixSelectTops = await page
    .locator("#voice-builtin-mix-bar .voice-mix-field select")
    .evaluateAll((els) => els.map((el) => Math.round(el.getBoundingClientRect().top)));
  assert.equal(new Set(mixSelectTops).size, 1, `对话流程下拉框上下不齐：${mixSelectTops.join(",")}`);
  assert.match(await page.locator("#voice-builtin-mix-bar .voice-mix-title-wrap").innerText(), /对话流程（5 步）/);
  // n255：栏头只留「试跑整个流程」和「更多」；逐项检查、麦克风试跑、换推荐模型、管理密钥都在「更多」里
  assert.equal(await page.locator("#voice-builtin-mix-bar .voice-mix-recommend").count(), 0, "各栏不再各带一个推荐行");
  assert.equal(await page.locator("#voice-builtin-mix-bar .voice-mix-field button[id^=voice-builtin-recommend-]").count(), 0, "各栏没有单独的推荐按钮");
  assert.equal(await page.locator("#voice-builtin-use-recommended").count(), 1, "「更多」里有「换成推荐模型」");
  assert.deepEqual(
    await page.locator("#voice-builtin-mix-bar .voice-mix-head .btn-primary").evaluateAll((els) => els.map((el) => [el.id, el.innerText.trim()])),
    [["voice-builtin-test-chain", "试跑整个流程"]],
    "栏头只有一个主按钮",
  );
  assert.equal((await page.locator("#voice-builtin-more-tests > summary").innerText()).trim(), "更多");
  assert.deepEqual(
    await page.locator("#voice-builtin-mix-bar [id^=voice-builtin-mix-config-]").evaluateAll((els) => els.map((el) => [el.id, el.innerText.trim()])),
    [["voice-builtin-mix-config-asr", "去配置"]],
    "只有没配好的那一栏显示「去配置」",
  );
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), false, "「逐项检查」默认收在「更多」里");
  assert.equal(await page.locator("#voice-builtin-record-chain").isVisible(), false, "「用麦克风试跑」默认收在「更多」里");
  if (process.env.VOICE_QA_DIR) await page.locator("#voice-builtin-mix-bar").screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-mix-bar.png") });
  // 「更多」浮层：支持 Escape 关闭并归还焦点、点击外部关闭，选了一项就收起，不遮挡第 4/5 栏的结果
  await page.locator("#voice-builtin-more-tests > summary").click();
  assert.deepEqual(
    (await page.locator("#voice-builtin-more-tests .voice-mix-more-pop button").allInnerTexts()).map((text) => text.trim()),
    ["逐项检查", "用麦克风试跑", "下载推荐模型", "管理全部密钥"],
  );
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), true, "点「更多」展开浮层");
  if (process.env.VOICE_QA_DIR) await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-mix-more.png") });
  await page.locator("#voice-builtin-test-all").focus();
  await page.keyboard.press("Escape");
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), false, "Escape 收起「更多」浮层");
  assert.equal(await page.evaluate(() => document.activeElement?.parentElement?.id), "voice-builtin-more-tests", "Escape 关闭后焦点回到 summary");
  await page.locator("#voice-builtin-more-tests > summary").click();
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), true);
  await page.locator("#voice-builtin-mix-bar b").first().click();
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), false, "点击浮层外部自动收起");
  await page.locator("#voice-builtin-test-chain").click();
  await page.locator("#voice-builtin-test-summary").waitFor();
  assert.equal(await page.locator("#voice-builtin-more-tests").evaluate((el) => el.open), false, "试跑整个流程不会弹出「更多」遮挡结果");
  assert.deepEqual(mixOrder, ["voice-builtin-mix-vad", "voice-builtin-mix-asr", "voice-builtin-mix-jev", "voice-builtin-mix-llm", "voice-builtin-mix-tts"]);
  // 5d-1. 栏头「更多 › 逐项检查」：按当前选用逐个测，不通的环节在对应下拉框下方报错。
  assert.equal(last("voice_builtin_models_test").args.section, "chain");
  const testsBefore = calls.filter((call) => call.command === "voice_builtin_models_test").length;
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-test-all").click();
  await page.locator("#voice-builtin-test-summary").filter({ hasText: "1 个环节未就绪：语音识别" }).waitFor();
  assert.equal(await page.locator("#voice-builtin-more-tests").evaluate((el) => el.open), false, "点「逐项检查」后浮层自动收起");
  assert.match(await page.locator("#voice-builtin-test-vad").innerText(), /✓ 内置能量判停，无需测试/);
  const asrTestText = await page.locator("#voice-builtin-test-asr").innerText();
  assert.match(asrTestText, /✗ 语音识别.*未绑定.*请在对应模型设置中检查/);
  assert.doesNotMatch(asrTestText, /账本|账号与模型/, "逐项检查提示不再出现已删的「账号与模型」或“账本”黑话");
  assert.match(await page.locator("#voice-builtin-test-jev").innerText(), /已关闭，跳过/);
  assert.match(await page.locator("#voice-builtin-test-llm").innerText(), /✓ .*fake-model.*云端服务已就绪，未试跑/);
  assert.match(await page.locator("#voice-builtin-test-tts").innerText(), /✓ .*百炼.*云端服务已就绪，未试跑/);
  assert.equal(await page.locator("#voice-builtin-test-asr").getAttribute("role"), "alert", "不通的环节作为警示播报");
  assert.equal(calls.filter((call) => call.command === "voice_builtin_models_test").length, testsBefore);
  // 「换成推荐模型」：先列出要换的环节与模型，取消一律不写；确认后只发一次、只改列出的环节
  const localBeforeRecommend = structuredClone(state.builtin.local.settings);
  const localSaves = () => calls.filter((call) => call.command === "voice_local_save").length;
  const savesBeforeRecommend = localSaves();
  // 推荐的三个模型都在本机且可用时才会真正写入
  const modelsBeforeRecommend = state.builtin.local.models;
  state.builtin.local.models = [
    ...modelsBeforeRecommend,
    { id: "silero_vad_v6", kind: "vad", label: "Silero v6.2", installed: true },
    { id: "qwen3_asr_0_6b", kind: "asr", label: "Qwen3-ASR", installed: true },
    { id: "qwen3_tts_1_7b", kind: "tts", label: "Qwen3-TTS 1.7B", installed: true },
  ];
  await page.clock.fastForward(4_100);
  await page.locator("#voice-builtin-use-recommended").filter({ hasText: "换成推荐模型" }).waitFor({ state: "attached" });
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-use-recommended").click();
  const recommendDialog = page.getByRole("alertdialog").filter({ hasText: "换成推荐模型？" });
  await recommendDialog.waitFor();
  const recommendText = await recommendDialog.innerText();
  assert.deepEqual(
    recommendText.split("\n").map((line) => line.trim()).filter((line) => line.startsWith("•")),
    [
      "• 拾音判停：内置能量判停（免下载） → Silero v6.2",
      "• 语音识别：云端 · 未绑定 → Qwen3-ASR",
      "• 语音合成：云端 · 百炼 · qwen-audio-3.1-tts-flash · qwen-tts-vc-mossclone-voice-001 → Qwen3-TTS 1.7B",
    ],
    "确认框逐条列出要换的环节、现用模型与新模型",
  );
  assert.match(recommendText, /下面 3 个环节会立即换掉，其他环节不动/);
  await recommendDialog.locator('[data-dialog-action="cancel"]').click();
  await recommendDialog.waitFor({ state: "detached" });
  assert.equal(localSaves(), savesBeforeRecommend, "取消时不写任何设置");
  // 确认框开着时后台换了别的（如方案下载完自动套用）：旧清单作废不写入，按最新状态重新列出
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-use-recommended").click();
  await recommendDialog.waitFor();
  state.builtin.local.settings = { ...localBeforeRecommend, vad: true, vad_model: "silero_vad_v6" };
  await page.clock.fastForward(4_100);
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-vad")?.value === "local:silero_vad_v6");
  await recommendDialog.getByRole("button", { name: "换掉这 3 个环节", exact: true }).click();
  await recommendDialog.filter({ hasText: "设置刚刚有变化" }).waitFor();
  assert.doesNotMatch(await recommendDialog.innerText(), /拾音判停：/, "已经换好的环节不再列出");
  assert.equal(localSaves(), savesBeforeRecommend, "旧清单不得写入");
  await recommendDialog.locator('[data-dialog-action="cancel"]').click();
  await recommendDialog.waitFor({ state: "detached" });
  state.builtin.local.settings = localBeforeRecommend;
  await page.clock.fastForward(4_100);
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-vad")?.value === "energy");
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-use-recommended").click();
  await confirmDialog("换掉这 3 个环节");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已换成推荐模型" }).waitFor();
  assert.equal(localSaves(), savesBeforeRecommend + 1, "确认后只保存一次");
  const recommendPatch = last("voice_local_save").args.settings;
  assert.deepEqual([recommendPatch.vad, recommendPatch.asr, recommendPatch.tts], [true, true, true]);
  assert.equal(Object.keys(recommendPatch).some((key) => /^(jev|llm)/.test(key)), false, "没列出的环节不改");
  state.builtin.local.settings = localBeforeRecommend;
  state.builtin.local.models = modelsBeforeRecommend;
  await page.clock.fastForward(4_100);
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-tts")?.value === "cloud");
  if (process.env.VOICE_QA_DIR) await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-models.png") });
  const infoGetsBeforeModal = systemInfoGets;
  await nav("设置");
  await page.getByTestId("settings-entry-ai").click();
  await page.locator("#settings-open-key-manager-btn").waitFor();
  await page.clock.fastForward(4100);
  await waitUntil(() => systemInfoGets > infoGetsBeforeModal);
  await flushUi(); // 等偏好设置读完当前系统信息与链路再断言，避免只测到“未读到前不显示”
  assert.equal(await page.locator("#settings-jev").count(), 0, "内置链路下 Jev 由“模型 → Jev”统一管理，右上角偏好设置不重复显示");
  await openVoice();
  await openModel();
  await openGroup("builtin-model-jev");
  await page.locator("#voice-builtin-jev-feedback-enabled").check();
  await page.locator("#voice-jev-save-result").waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { jev_feedback_enabled: true });
  assert.equal(await page.locator('#voice-group-builtin-model-jev input[type="checkbox"]').count(), 1, "Jev 组只剩「加工反馈判断」一个开关");
  assert.equal(await page.locator("#voice-builtin-jev-filter-off").count(), 0, "没开启时不显示关闭按钮");
  await page.locator('#voice-group-builtin-model-jev [data-slot-configurator="voice_jev"] [data-use-source="ts"]').click();
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-jev")?.value === "cloud");
  assert.deepEqual(last("voice_local_save").args.settings, {
    jev_filter_enabled: true,
    jev_model: "jev-latest",
    expected_slot_bindings: {
      voice_jev: {
        provider_id: "ts",
        model_id: "jev-latest",
        expected_binding_scope: { protocol: "typesafe", canonical_origin: "https://api.typesafe.ai:443", approved_service_path_prefix: "" },
      },
    },
  });
  // 5d-2. 本地 OneJev 1.6 (0.8B / 4B / 9B) 与 Laya 自由混搭：未下载项自动展开「还可以下载的模型」并聚焦下载按钮
  await page.locator("#voice-builtin-mix-select-jev").focus();
  await page.locator("#voice-builtin-mix-select-jev").selectOption("local:onejev_1_6_9b");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "尚未下载" }).waitFor();
  await page.waitForFunction(() => document.querySelector("#voice-local-avail-fold")?.open === true);
  await page.waitForFunction(() => document.activeElement?.id === "voice-local-download-onejev_1_6_9b");
  assert.match(await page.locator("#voice-local-row-onejev_1_6_9b").getAttribute("class"), /voice-local-row--flash/, "跳转后高亮目标行");
  // Neon 版「本地模型与磁盘」：5px 统一冷紫/靛蓝容量条 + 单行硬件加速 + 高对比分类胶囊 + 平铺模型表
  const diskBarHeight = await page.locator("#voice-local-disk-bar .voice-disk-bar").evaluate((el) => el.getBoundingClientRect().height);
  assert.ok(diskBarHeight > 0 && diskBarHeight <= 7, `容量条应为 5px 细轨，实际 ${diskBarHeight}px`);
  assert.match(await page.locator("#voice-local-hw-note").innerText(), /Apple Metal/);
  assert.match(await page.locator("#voice-local-group-tts .voice-field-head b").first().innerText(), /本地合成音色与语速/);
  assert.match(await page.locator("#voice-local-onejev-env-hint").innerText(), /Apple Metal GPU 加速/);
  assert.match(await page.locator("#voice-local-jev-runtime").innerText(), /本地 Jev 启动失败：OneJev 模型加载超时/);
  await page.locator("#voice-local-jev-goto").click();
  await page.locator('#voice-group-builtin-model-jev [data-slot-configurator="voice_jev"]').waitFor();
  assert.equal(await page.locator('#voice-group-builtin-model-jev [data-slot-configurator="voice_jev"]').count(), 1, "Jev 卡云端模式原地嵌入 voice_jev 配置器");
  await page.locator("#voice-builtin-mix-select-jev").selectOption("local:onejev_1_6_0_8b");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "OneJev 1.6 0.8B" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.jev_model, "onejev_1_6_0_8b");
  assert.equal(await page.locator("#voice-builtin-mix-select-jev").inputValue(), "local:onejev_1_6_0_8b");
  assert.equal(await page.locator("#voice-group-builtin-model-jev > [data-voice-group-header]").getAttribute("aria-expanded"), "false", "切到本地 Jev 后自动收起无未保存改动的云端 Jev 卡");
  await openGroup("builtin-model-jev");
  assert.equal(await page.locator("#voice-builtin-jev-filter-off").isVisible(), true);
  await page.locator("#voice-builtin-mix-select-jev").selectOption("local:onejev_1_6_4b");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "OneJev 1.6 4B" }).filter({ hasText: "Apple Metal GPU 加速" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.jev_model, "onejev_1_6_4b");
  await page.locator("#voice-builtin-mix-select-jev").selectOption("local:laya_multilingual");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "Laya 决策模型" }).filter({ hasText: "Apple Metal MPS" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.jev_model, "laya_multilingual");
  await openGroup("builtin-model-jev"); // 切到本地后卡片会自动收起
  await page.locator("#voice-builtin-jev-filter-off").click();
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-jev")?.value === "off");
  assert.equal(last("voice_local_save").args.settings.jev_filter_enabled, false);
  // 5d-3. 2026-11-07：多个模型可同时下载（点一个不锁其他行）；OneJev 排队显示“等待推理引擎”；Laya 运行环境自动准备、可取消
  const layaModel = state.builtin.local.models.find((item) => item.id === "laya_multilingual");
  const savedLayaEnv = structuredClone(state.builtin.local.laya_env);
  layaModel.installed = false;
  state.builtin.local.laya_env = { ready: false, python_found: false, laya_serve_found: false, accelerator: "cpu", managed: false, summary: "尚未准备 Laya 运行环境：点“下载”或“准备运行环境”后自动创建虚拟环境" };
  state.builtin.local.laya_setup = { state: "idle" };
  state.holdModelDownload = true;
  await page.locator("#voice-local-download-onejev_1_6_9b").click();
  await waitUntil(() => Boolean(state.releaseModelDownload));
  assert.equal(await page.locator("#voice-local-download-onejev_1_6_9b").isDisabled(), true, "正在请求的模型按钮加锁");
  assert.equal(await page.locator("#voice-local-delete-onejev_1_6_4b").isDisabled(), false, "其他模型不受影响");
  state.releaseModelDownload?.();
  await page.locator("#voice-local-row-onejev_1_6_9b").filter({ hasText: "等待推理引擎" }).waitFor();
  await page.locator("#voice-local-laya-setup").filter({ hasText: "尚未准备 Laya 运行环境" }).waitFor();
  await page.locator("#voice-local-download-laya_multilingual").click();
  await page.locator("#voice-local-laya-setup").filter({ hasText: "第 4/6 步" }).filter({ hasText: "已用时 1:05" }).waitFor();
  assert.match(await page.locator("#voice-local-laya-setup").innerText(), /Downloading torch/);
  await page.locator("#voice-local-laya-setup-cancel").click();
  await page.locator("#voice-local-laya-setup").filter({ hasText: "已取消准备" }).waitFor();
  await page.locator("#voice-local-laya-setup-start").filter({ hasText: "准备运行环境" }).waitFor();
  assert.equal(last("voice_local_laya_setup").args.action, "cancel");
  layaModel.installed = true;
  delete layaModel.progress;
  delete state.builtin.local.models.find((item) => item.id === "onejev_1_6_9b").progress;
  state.builtin.local.laya_env = savedLayaEnv;
  state.builtin.local.laya_setup = { state: "idle" };
  // 5e. 2026-12-06 模型标签分区整理：总控台 → 云端与自建服务（识别 → 大模型 → 合成 → 视觉理解 → Jev）→ 本地模型与声音克隆（本地模型与磁盘 → 本机声音克隆）→ 对话体验
  const modelOrder = await page.locator("#voice-builtin-models-panel > [data-voice-group]").evaluateAll((els) => els.map((el) => el.id));
  assert.deepEqual(modelOrder, [
    "voice-group-builtin-model-asr", "voice-group-builtin-model-llm", "voice-group-builtin-model-tts", "voice-group-vision",
    "voice-group-builtin-model-jev", "voice-group-local-models", "voice-group-managed-clone", "voice-group-experience",
  ]);
  const modelHeadings = await page.locator("#voice-builtin-models-panel > h3").allInnerTexts();
  assert.deepEqual(
    modelHeadings,
    ["云端与自建服务", "本地模型与声音克隆（断网 / 本机推理）"],
    "两段小节标题齐全；对话体验卡片自带标题，外层不再重复",
  );
  assert.equal(await page.locator("#voice-panel-features #voice-group-vision").count(), 0, "视觉理解从扩展移到模型标签");
  // 6. 本地模型与对话体验分开保存：Neon 平铺展示容量条、紧凑方案条、分类胶囊、平铺模型表与单行底栏
  await openGroup("local-models");
  assert.equal(await page.locator("#voice-local-recommended-status").isVisible(), true, "本地模型首屏有推荐方案状态");
  assert.equal(await page.locator("#voice-scheme-cards").isVisible(), true, "本地模型首屏直接显示紧凑一键套用方案");
  assert.equal(await page.locator("#voice-local-summary").count(), 0, "不再重复渲染与顶部链路栏重叠的 5 行文字摘要");
  // 高对比分段分类胶囊可按用途筛选并切回全部
  await page.locator("#voice-local-chip-tts").click();
  assert.equal(await page.locator("#voice-local-chip-tts").getAttribute("aria-pressed"), "true");
  await page.locator("#voice-local-chip-all").click();
  assert.equal(await page.locator("#voice-local-chip-all").getAttribute("aria-pressed"), "true");
  // Colab T4 专属联动默认收起，标题栏保留状态胶囊；点击展开 / 收起，接管中点顶部“去配置”会自动展开
  assert.equal(await page.locator("#voice-local-colab-bridge").evaluate((el) => el.open), false, "Colab T4 专属联动默认收起");
  assert.match(await page.locator("#voice-colab-state-pill").innerText(), /未开启/);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), false, "收起时不展示 Colab 表单");
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#voice-local-colab-bridge").screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-local-colab-collapsed.png") });
  }
  await page.locator("#voice-local-colab-bridge > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-colab-bridge")?.open === true);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), true, "展开后显示 Colab 开关与配置");
  assert.equal(await page.locator("#voice-colab-export-ipynb").isVisible(), true, "展开后显示导出笔记本按钮");
  assert.equal(await page.locator("#voice-colab-advanced").count(), 0, "Colab 固定模型与音色，不再显示无效高级覆盖框");
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#voice-local-colab-bridge").screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-local-colab-expanded.png") });
  }
  state.builtin.local.colab = { enabled: true, active: true, url: "https://demo-t4.trycloudflare.com/v1", llm_model: "qwen3-vl-8b", tts_model: "qwen3-tts", tts_voice: "moss", key_configured: true };
  await page.locator("#voice-colab-cli-refresh").click();
  await page.locator("#voice-colab-state-pill").filter({ hasText: "已开启 · 接管中" }).waitFor();
  await page.locator("#voice-local-colab-bridge > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-colab-bridge")?.open === false);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), false, "手动收起后隐藏 Colab 表单");
  await page.locator("#voice-builtin-mix-llm .voice-mix-node-btn").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-colab-bridge")?.open === true);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), true, "接管中点顶部“去配置”时自动展开 Colab 折叠栏");
  delete state.builtin.local.colab;
  await page.locator("#voice-colab-cli-refresh").click();
  await page.locator("#voice-colab-state-pill").filter({ hasText: "未开启" }).waitFor();
  await page.locator("#voice-local-colab-bridge > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-colab-bridge")?.open === false);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), false, "再次点击收起 Colab 联动");
  // n111：补字库自动下载、下好即生效，不是可选模型——界面不列出
  assert.equal(await page.locator("#voice-local-row-xiaozhi_noto_v1_full").count(), 0, "补字库不在本地模型区显示");
  // n185：判停附加插件框（#voice-local-vad-addons 仅保留命令词抗噪直接显示），支持勾选即存
  await page.locator("#voice-local-vad-addons #voice-local-group-kws #voice-local-kws-toggle").waitFor();
  assert.equal(await page.locator("#voice-local-vad-more").count(), 0, "更多附加插件折叠框已删除");
  assert.equal(await page.locator("#voice-local-turn-toggle").count(), 0, "语义判停开关已删除");
  const addonsText = await page.locator("#voice-local-vad-addons").innerText();
  assert.match(addonsText, /命令词抗噪/, "附加插件区直接显示命令词抗噪");
  assert.doesNotMatch(addonsText, /前端降噪|语义判停/, "附加插件区只剩命令词抗噪，无前端降噪与语义判停");
  // 收起「还可以下载的模型」后在顶部选未下载的 TEN-VAD：自动展开 #voice-local-avail-fold、聚焦下载按钮
  await page.locator("#voice-local-avail-fold > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-avail-fold")?.open === false);
  await page.locator("#voice-builtin-mix-select-vad").selectOption("local:ten_vad");
  await page.waitForFunction(() => document.querySelector("#voice-local-avail-fold")?.open === true);
  await page.waitForFunction(() => document.activeElement?.id === "voice-local-download-ten_vad");
  // 展开单行底栏「下载源 · 存放目录 [更改]」填写镜像草稿，验证局部判停/插件切换既不误提交也不冲掉草稿
  await page.locator("#voice-local-footer-toggle").click();
  const mirrorInput = page.locator("#voice-local-mirror-input");
  await mirrorInput.fill("https://mirror.example.test/models");
  assert.equal(await page.locator("#voice-group-local-models [data-voice-dirty]").isVisible(), true, "填写镜像草稿后分组标未保存");
  // n213：判停行内「去顶部选用」聚焦顶部链路栏第 1 栏，顶部切换局部保存不附带未保存镜像草稿
  assert.equal(await page.locator("#voice-local-use-vad-silero_vad").innerText(), "去顶部选用");
  await page.locator("#voice-local-use-vad-silero_vad").click();
  await page.waitForFunction(() => document.activeElement?.id === "voice-builtin-mix-select-vad");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("local:silero_vad");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为本地拾音判停（Silero VAD）" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { vad: true, vad_model: "silero_vad" }, "顶部切换主判停立即局部保存，不附带未保存的 mirror 草稿");
  assert.equal(await mirrorInput.inputValue(), "https://mirror.example.test/models", "未保存的镜像草稿原样保留");
  assert.equal(await page.locator("#voice-group-local-models [data-voice-dirty]").isVisible(), true, "镜像草稿未保存标记保持不变");
  assert.equal(await page.locator("#voice-builtin-mix-select-vad").inputValue(), "local:silero_vad");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("energy");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "内置能量判停" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.vad, false, "顶部切回内置能量判停");
  assert.equal(await page.locator("#voice-builtin-mix-select-vad").inputValue(), "energy");
  // 勾选「命令词抗噪」开关当场保存生效，未下载或缺本地判停前提时统一显示黄色告警条
  assert.match(await page.locator("#voice-local-kws-note").innerText(), /要先启用本地主判停/);
  await page.locator("#voice-local-kws-toggle").check();
  await page.locator("#voice-local-vad-action-note").filter({ hasText: "已开启“命令词抗噪”开关" }).waitFor();
  assert.match(await page.locator("#voice-local-vad-action-note").getAttribute("class"), /voice-hint--warn/);
  await page.locator("#voice-local-kws-prereq").filter({ hasText: "拾音判停" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { kws: true }, "勾选附加插件立即局部保存");
  await page.locator("#voice-local-kws-toggle").uncheck();
  await page.locator("#voice-local-vad-action-note").filter({ hasText: "已关闭“命令词抗噪”" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { kws: false });
  await mirrorInput.fill("");
  assert.equal(await page.locator("#voice-group-local-models [data-voice-dirty]").isVisible(), false, "清空测试镜像草稿后恢复干净态");
  // n174：旧版重复的“按场景推荐的整套模型”折叠条已清退，统一由顶部“一键套用方案”承载
  assert.equal(await page.locator("#voice-model-pairing-guide").count(), 0, "不再重复显示按场景选模型折叠条");
  assert.equal(await page.locator("#voice-scheme-cards").count(), 1, "顶部保留唯一的一键套用方案入口");
  await openGroup("experience");
  assert.equal(await page.locator("#voice-screen-card-style").count(), 0, "n69：对话体验里不再有画风下拉（只在设备 › 副屏预览切换）");
  assert.equal(await page.locator("#voice-jev-filter-enabled").count(), 0, "n69：对话体验里不再有 Jev 开关勾选框");
  // n73：画风 / Jev 状态行已删除；n213 ⑤：首屏只留说话角色和插话，其余收进“更多设置”
  assert.equal(await page.locator("#voice-screen-card-style-state").count(), 0, "n73：画风只在设备 › 副屏预览显示");
  assert.equal(await page.locator("#voice-jev-filter-state").count(), 0, "n73：Jev 状态只在顶部链路栏显示");
  assert.equal(await page.locator("#voice-experience-more").evaluate((el) => el.open), false, "对话体验的“更多设置”默认收起");
  assert.equal(await page.locator("#voice-persona-style").isVisible(), true, "首屏有说话角色");
  assert.equal(await page.locator("#voice-barge-in-mode").isVisible(), true, "首屏有插话模式下拉");
  assert.equal(await page.locator("#voice-barge-in-mode").inputValue(), "auto", "自然插话默认自动（跟随实时模式）");
  assert.equal(await page.locator("#voice-barge-in-ms").isVisible(), true, "默认自动时首屏显示插话时长");
  assert.match(await page.locator("#voice-group-experience [data-voice-group-summary]").innerText(), /自动（跟随实时）/);
  for (const hidden of ["#voice-persona-prompt", "#voice-wait-cue", "#voice-persona-risk-notes", "#voice-custom-persona-add"]) {
    assert.equal(await page.locator(hidden).isVisible(), false, `${hidden} 收在“更多设置”里，首屏不出现`);
  }
  assert.equal(await page.locator("#voice-experience-accuracy").getAttribute("open"), null, "识别准确度默认收起");
  await openFold("voice-experience-more");
  assert.equal(await page.locator('#voice-group-experience input[type="checkbox"]').count(), 1, "对话体验只留风险提示一个勾选，其余固定开启");
  assert.equal(await page.locator("#voice-barge-in-ms").count(), 1, "默认自动时显示插话时长");
  await page.locator("#voice-experience-accuracy > summary").click();
  await page.locator("#voice-hotwords").waitFor();
  await page.locator("#voice-persona-prompt").fill("还没保存的草稿");
  // r99 ②：对话体验“等待提示”选了立即生效（不等点“保存对话体验设置”），且不顺带提交未保存的背景说明草稿
  assert.match(await page.locator("#voice-experience-save-hint").innerText(), /等待提示选了就生效/, "显示等待提示即时生效说明");
  await page.locator("#voice-wait-cue").selectOption("voice");
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存等待提示设置" }).waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { wait_cue_style: "voice" } }, "等待提示切换立即局部保存且不夹带同组未保存草稿");
  assert.equal(state.builtin.local.settings.persona_prompt || "", "", "未点保存的背景说明草稿尚未落盘");
  await page.locator("#voice-wait-cue").selectOption("tone");
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存等待提示设置" }).waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { wait_cue_style: "tone" } });
  // 2026-11-25：音色与语速在“5. 语音合成模型包”里，紧跟合成模型表
  assert.equal(await page.locator("#voice-local-group-tts #voice-local-tts-settings").getByLabel("本地合成语速（0.5 ~ 2.0）").count(), 1, "语速框在语音合成模型包里");
  assert.equal(await page.locator("#voice-local-group-tts #voice-local-speaker-browse").count(), 1, "音色在语音合成模型包里");
  await page.getByLabel("本地合成语速（0.5 ~ 2.0）").fill("1.5");
  // 2026-11-25：音色按名称下拉（按语种分组，不在音色表里的当前值单独列出）；“按当前音色和语速试一句”带上未保存的语速
  const speakerSelect = page.locator("#voice-local-tts-settings select#voice-local-speaker");
  await speakerSelect.locator("option", { hasText: "45 · 晓北（女声）" }).waitFor({ state: "attached" });
  assert.equal(await speakerSelect.inputValue(), "50", "下拉不悄悄换掉当前音色");
  assert.equal(await speakerSelect.locator("optgroup").count(), 3, "按语种分组，外加当前值");
  assert.equal(await page.locator("#voice-local-speed").count(), 1, "Kokoro 支持调语速，显示语速框");
  await speakerSelect.selectOption("45");
  // n213：音色下拉与弹窗「选用」一致，改了立即保存（只写模型与音色，不带未保存的语速草稿，也不打开本地合成）
  await page.locator("#voice-group-local-models").getByText(/已选用音色 #45/).first().waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { tts_model: "kokoro", tts_speaker: 45 } }, "音色下拉改动立即局部保存");
  await page.locator("#voice-local-tts-try").click();
  await page.waitForFunction(() => !/合成中/.test(document.querySelector("#voice-local-tts-try")?.textContent || ""));
  assert.deepEqual(last("voice_builtin_models_test").args, { section: "local_tts", input: { model_id: "kokoro", speaker: 45, speed: 1.5 } }, "试一句用未保存的音色和语速");
  await page.locator("#voice-barge-in-mode").selectOption("off");
  assert.equal(await page.locator("#voice-barge-in-ms").count(), 0, "插话关闭时不显示插话时长");
  await checkStickyBar('#voice-group-experience [data-voice-savebar][data-dirty="true"]', 12);
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存对话体验设置" }).waitFor();
  const localPayload = last("voice_local_save").args.settings;
  assert.equal(localPayload.barge_in_mode, "off");
  assert.equal("barge_in" in localPayload, false, "只提交 barge_in_mode，不传冲突旧布尔");
  assert.equal(localPayload.persona_prompt, "还没保存的草稿", "背景说明随对话体验一起保存");
  assert.match(await page.locator("#voice-group-experience [data-voice-group-summary]").innerText(), /插话关/);
  assert.equal("tts_speed" in localPayload, false, "局部补丁不携带本地模型分组字段");
  assert.equal(state.builtin.local.settings.tts_speed ?? 1, 1, "本地模型的未保存改动没有被一起提交");
  assert.ok(await page.locator("#voice-group-local-models [data-voice-dirty]").isVisible(), "本地模型仍显示未保存");
  // 6b. 顶部切换开启 Jev 后再修改并保存语音体验其他字段，绝不把 Jev 开关覆盖回旧值 false
  await page.locator("#voice-builtin-mix-select-jev").selectOption("cloud");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为云端模型（jev-latest）" }).waitFor();
  await page.locator("#voice-barge-in-mode").selectOption("auto");
  await page.locator("#voice-barge-in-ms").waitFor();
  await page.locator("#voice-barge-in-ms").fill("460");
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存对话体验设置" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { barge_in_mode: "auto", barge_in_ms: 460 });
  assert.equal(state.builtin.local.settings.jev_filter_enabled, true, "保存语音体验插话时长后 Jev 仍保持开启");
  // 6c. n51：切换《流浪地球》MOSS 领航空间站风格 + 工坊补充说明 + 自定义同音纠偏
  await page.locator("#voice-persona-style").selectOption("moss_station");
  await page.locator("#voice-persona-prompt").fill("工坊主力机为翼宿 5W 蓝光机");
  await page.locator("#voice-asr-corrections").fill("红松木=樟子松");
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存对话体验设置" }).waitFor();
  assert.equal(state.builtin.local.settings.persona_style, "moss_station");
  assert.equal(state.builtin.local.settings.persona_prompt, "工坊主力机为翼宿 5W 蓝光机");
  assert.deepEqual(state.builtin.local.settings.custom_asr_corrections, ["红松木=樟子松"]);
  // 6d. n59：新增自建角色并选中，保存后立即生效、不重启
  await page.locator("#voice-custom-persona-add").click();
  await page.getByLabel("自建角色 1 名字").fill("老师傅");
  await page.getByLabel("自建角色 1 人设").fill("话少，先说结论");
  // n75：选项只显示角色名，说明在下拉框下方 #voice-persona-hint
  await page.locator("#voice-persona-style").selectOption({ label: "老师傅（自建）" });
  assert.match(await page.locator("#voice-persona-hint").innerText(), /话少，先说结论/);
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已立即生效" }).waitFor();
  const rolePatch = last("voice_local_save").args.settings;
  assert.deepEqual(Object.keys(rolePatch).sort(), ["custom_personas", "persona_style"], "只提交角色字段");
  assert.equal(rolePatch.custom_personas[0].name, "老师傅");
  assert.equal(rolePatch.persona_style, rolePatch.custom_personas[0].id);
  // 6e. 删除正在使用的自建角色：选中项回到默认角色，可以直接保存
  await page.locator("#voice-custom-personas").getByRole("button", { name: "删除" }).click();
  assert.equal(await page.locator("#voice-persona-style").inputValue(), "workshop");
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已立即生效" }).waitFor();
  const deletePatch = last("voice_local_save").args.settings;
  assert.deepEqual(deletePatch.custom_personas, []);
  assert.equal(deletePatch.persona_style, "workshop");
  // 6e-2. 单独改人设风险提示（hot_applied=true），提示“已立即生效，无需重启”
  await page.locator("#voice-persona-risk-notes").check();
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已立即生效，无需重启" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { persona_risk_notes: true });
  await page.locator("#voice-persona-risk-notes").uncheck();
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已立即生效，无需重启" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { persona_risk_notes: false });
  // 视觉只保存本地设置，测试只针对已生效目标。
  await openGroup("vision");
  const visionCfg = page.locator('#voice-group-vision [data-slot-configurator="voice_vision"]');
  const visionRow = (key) => visionCfg.locator(`[data-use-source="${key}"]`);
  const pickVision = async (key) => {
    await visionRow(key).click();
    await visionCfg.locator(`[data-use-source="${key}"][aria-checked="true"]`).waitFor();
  };
  const backToSources = () => visionCfg.locator("[data-source-back]").click();
  const visionStatus = (text) => page.locator("#voice-group-vision [role=status]").filter({ hasText: text }).waitFor();
  assert.equal(await visionRow("local:auto").getAttribute("aria-checked"), "true", "未配置视觉时默认是自动选择");
  await visionCfg.locator('[data-open-source="local:auto"]').click();
  await page.locator("#voice-vision-auto-resolved").filter({ hasText: /优先使用已下载的本地视觉模型.*Qwen3-VL · 4B/ }).waitFor();
  await backToSources();
  assert.equal(await page.locator("#voice-vision-key-input, #voice-vision-url, #voice-registry-goto-vision").count(), 0);
  // 本地视觉：没下载的点了先确认下载，点选用时取已下载的那个；切换来源只写来源，不动摄像头
  await visionCfg.locator('[data-open-source="local:local"]').click();
  assert.equal(await visionCfg.locator('[data-local-vision="qwen3_vl_2b"] button[role="radio"]').isDisabled(), false);
  assert.equal(await visionCfg.locator('[data-local-vision-enable="qwen3_vl_2b"]').count(), 1);
  await backToSources();
  await pickVision("local:local");
  assert.deepEqual(last("voice_vision_save").args.input, {
    settings: { source: "dedicated", use_dialog_llm: false, keep_in_history: false, local_model: "qwen3_vl_4b" },
  });
  assert.equal(await page.locator("#voice-vision-enabled").count(), 0, "视觉总开关已取消");
  await page.locator("#voice-vision-keep-image").check();
  const beforeVision = calls.length;
  await page.locator("#voice-vision-save").click();
  await visionStatus("已保存视觉设置");
  await page.locator("#voice-vision-test").click();
  await visionStatus("测试通过");
  assert.deepEqual(calls.slice(beforeVision).filter((c) => ["voice_vision_test", "voice_vision_save"].includes(c.command)).map((c) => c.command),
    ["voice_vision_save", "voice_vision_test"]);
  assert.deepEqual(last("voice_vision_test").args, {});
  const visionSaved = last("voice_vision_save").args.input;
  assert.equal(visionSaved.settings.local_model, "qwen3_vl_4b");
  assert.equal(visionSaved.settings.use_dialog_llm, false);
  assert.deepEqual(Object.keys(visionSaved), ["settings"]);
  assert.match(await page.locator("#voice-group-vision > [data-voice-group-header]").innerText(), /本地 Qwen3-VL · 4B/);
  // 云端供应商与本地来源在同一张列表里，详情里有自己的测试按钮
  await visionCfg.locator('[data-open-source="ali"]').click();
  const cloudVisionProbe = visionCfg.locator('[data-slot-test-btn="true"]');
  await cloudVisionProbe.waitFor();
  assert.match((await cloudVisionProbe.innerText()) || "", /测试这个模型/);
  assert.equal(await cloudVisionProbe.getAttribute("title"), "手动发 1 张 32×32 小图验证当前视觉模型，只测这一个，不保存");
  await backToSources();
  await pickVision("local:auto");
  assert.equal(await page.locator("#voice-vision-test").count(), 1, "自动选择时保留卡片测试按钮");
  // 对话模型还没配置：不能选用，进去能看到原因
  assert.equal(await visionRow("local:dialog").isDisabled(), true);
  await visionCfg.locator('[data-open-source="local:dialog"]').click();
  await page.locator("#voice-vision-dialog-status").filter({ hasText: "还没有可用的对话模型" }).waitFor();
  await backToSources();
  // n229 P1：曾勾过留图入上下文后，对话模型探针标为 text_only 时，测试后即时刷新提示不支持看图、禁用留图入上下文，
  // 且保存其他改动时强制提交 keep_in_history: false，绝不会把用户死锁在 400
  await pickVision("local:local");
  assert.equal(last("voice_vision_save").args.input.settings.keep_in_history, true, "前置状态应真实保存过 keep_in_history=true");
  const prevDialogLlm = structuredClone(state.vision.dialog_llm);
  const prevResolvedTarget = structuredClone(state.vision.resolved_target);
  state.vision.dialog_llm = { configured: true, url: "https://api.deepseek.com/v1", model: "deepseek-chat", vision_support: "text_only" };
  state.vision.resolved_target = { kind: "dialog_text_only", model: "deepseek-chat", label: "deepseek-chat", vision_support: "text_only", reason: "dialog_text_only" };
  await page.locator("#voice-vision-test").click();
  await visionCfg.locator('[data-source-row="local:dialog"]').filter({ hasText: /deepseek-chat · 不支持看图/ }).waitFor();
  assert.equal(await visionRow("local:dialog").isDisabled(), true, "纯文本对话模型不能选来看图");
  await visionCfg.locator('[data-open-source="local:dialog"]').click();
  await page.locator("#voice-vision-dialog-status").filter({ hasText: /deepseek-chat.*不支持看图/ }).waitFor();
  await backToSources();
  assert.equal(await page.locator("#voice-vision-keep-image").isDisabled(), true, "纯文本对话模型必须禁用把照片留在对话上下文");
  assert.equal(await page.locator("#voice-vision-keep-image").isChecked(), false, "纯文本对话模型下留图勾选框必须显示为未勾选");
  // 切回自动：即使历史设置里曾存过 keep_in_history: true，提交负载仍必须覆盖为 false；
  // 且后端返回 resolved_target 时，自动模式提示优先以后端 resolved_target 为准
  state.vision.resolved_target = { kind: "cloud", model: "qwen3-vl-plus", label: "百炼专用视觉", reason: null };
  await pickVision("local:auto");
  assert.equal(
    last("voice_vision_save").args.input.settings.keep_in_history,
    false,
    "dialog_llm 为 text_only 时保存请求必须将 keep_in_history 强制清为 false，防止 400 死锁",
  );
  await visionCfg.locator('[data-open-source="local:auto"]').click();
  await page.locator("#voice-vision-auto-resolved").filter({ hasText: /优先使用已配置的专用云端视觉模型（百炼专用视觉）/ }).waitFor();
  await backToSources();
  state.vision.dialog_llm = prevDialogLlm;
  state.vision.resolved_target = prevResolvedTarget;
  await pickVision("local:local");

  // 6g. 点击合成模型包名称弹出语言包与本机缓存音色试听弹窗，支持筛选、播放缓存试听、一键选用音色且不误带未保存的 tts_speed 草稿，按 Escape 关闭
  await page.locator("#voice-local-tts-open-kokoro").click();
  const ttsModal = page.locator("#voice-local-tts-modal");
  await ttsModal.waitFor();
  await ttsModal.getByText(/本机试听已全部自动缓存/).waitFor();
  await ttsModal.locator("#voice-local-tts-lang-zh").waitFor();
  assert.equal(await ttsModal.locator(".tts-speaker-sample").count(), 0, "与语言包一致的试听语不在音色行里逐行重复");
  assert.equal(await ttsModal.locator(".tts-speaker-row").getByText("本机已缓存").count(), 0, "全部缓存完成后不在每行重复贴“本机已缓存”标签");
  await ttsModal.locator("#voice-local-tts-play-45").click();
  assert.deepEqual(last("voice_builtin_models_test").args, { section: "local_tts", input: { model_id: "kokoro", speaker: 45 } });
  // n213：已在下拉里选定的 #45 在弹窗里显示“已选此音色”且不可再点；改选 #3 则即时保存，不顺带打开本地合成
  assert.equal(await ttsModal.locator("#voice-local-tts-apply-45").isDisabled(), true, "当前已选音色不再给选用按钮");
  assert.match(await ttsModal.locator("#voice-local-tts-apply-45").innerText(), /已选此音色/);
  await ttsModal.locator("#voice-local-tts-not-active-note").waitFor();
  await ttsModal.locator("#voice-local-tts-apply-3").click();
  await ttsModal.locator("#voice-local-tts-action-notice").filter({ hasText: "已选用音色 #3 Heart" }).waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { tts_model: "kokoro", tts_speaker: 3 } }, "弹窗选用音色即时保存，不附带未保存的 tts_speed 草稿，也不改顶部来源");
  assert.equal(state.builtin.local.settings.tts_speed ?? 1, 1, "未保存的语速草稿仍未被误提交");
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector("#voice-local-tts-modal"));

  // 6h. n131：切到本地离线声音克隆模型——不显示预设语言包按钮、音色下拉与语速框，支持上传 WAV 自动填台词、改原话与当场试听
  assert.equal(await page.locator("#voice-local-tts-open-qwen3_tts_1_7b_clone").count(), 0, "离线克隆行不显示预设语言包弹窗按钮");
  await page.locator("#voice-builtin-mix-select-tts").selectOption("local:qwen3_tts_1_7b_clone");
  const cloneSetup = page.locator("#voice-group-managed-clone");
  const prepareClone = cloneSetup.getByRole("button", { name: "准备并试听" });
  const enableClone = cloneSetup.getByRole("button", { name: "使用这个引擎" });
  await prepareClone.click();
  await cloneSetup.getByText("测试用合成失败").waitFor();
  assert.equal(await enableClone.count(), 0, "试听失败时不允许启用");
  assert.equal(state.builtin.local.settings.tts_model, "kokoro", "试听失败后保留现有来源");
  await prepareClone.click();
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  assert.equal(state.builtin.local.settings.tts_model, "kokoro", "试听成功仍需明确启用");
  await enableClone.click();
  await cloneSetup.getByText("已启用 Qwen3-TTS 1.7B 声音克隆").waitFor();
  assert.match(await page.locator("#voice-builtin-mix-select-tts option:checked").innerText(), /Qwen3-TTS 1\.7B 声音克隆/, "启用后顶部语音合成显示本机声音克隆");

  // n213：参考录音只在「本机声音克隆」上传 / 移除 / 改原话；合成模型包里只读显示并给跳转
  await page.locator("#voice-local-clone-box").waitFor();
  assert.equal(await page.locator("#voice-local-clone-file").count(), 0, "合成模型包里没有参考录音上传框");
  assert.equal(await page.locator("#voice-local-clone-upload-btn, #voice-local-clone-clear-btn, #voice-local-clone-transcript").count(), 0, "合成模型包里没有上传、移除、原话编辑");
  assert.match(await page.locator("#voice-local-clone-summary").innerText(), /还没上传/);
  assert.equal(await page.locator("#voice-local-speaker").count(), 0, "克隆模型无内置音色下拉");
  assert.equal(await page.locator("#voice-local-speed").count(), 0, "克隆模型不支持调语速，不显示语速框");
  assert.equal(await page.locator("#voice-local-speaker-browse").count(), 0, "克隆模型不显示查看语言包按钮");
  assert.equal(await page.locator("#voice-local-tts-try").isDisabled(), true, "未上传参考 WAV 前禁用试听按钮");
  assert.match(await cloneSetup.locator("#voice-managed-clone-ref-note").innerText(), /阿里百炼.*Colab.*各自独立/, "说明三份录音互相独立");
  await cloneSetup.locator("input[type=file]").setInputFiles({
    name: "moss550w.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from("UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=", "base64"),
  });
  await cloneSetup.getByText("已保存参考录音 moss550w.wav").waitFor();
  await page.locator("#voice-local-clone-summary").filter({ hasText: "参考录音：moss550w.wav（在「本机声音克隆」里更换）" }).waitFor();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-transcript").inputValue(), "让人类永远保持理智，确实是一种奢求。", "上传后自动回填识别台词");
  assert.equal(await page.locator("#voice-local-tts-try").isDisabled(), false, "上传参考 WAV 后解锁试听按钮");
  await cloneSetup.locator("#voice-managed-clone-transcript").fill("延续人类文明是唯一目标。");
  await cloneSetup.locator("#voice-managed-clone-save-transcript").click();
  await cloneSetup.getByText("已更新参考录音台词").waitFor();
  await page.locator("#voice-local-tts-try").click();
  await page.waitForFunction(() => !/合成中/.test(document.querySelector("#voice-local-tts-try")?.textContent || ""));
  assert.deepEqual(last("voice_builtin_models_test").args, {
    section: "local_tts",
    input: { model_id: "qwen3_tts_1_7b_clone", speaker: 0, speed: 1, transcript: "延续人类文明是唯一目标。" },
  });
  await cloneSetup.locator("#voice-managed-clone-remove-reference").click();
  await confirmDialog("移除录音");
  await cloneSetup.getByText("已移除本地克隆参考录音").waitFor();
  await page.locator("#voice-local-clone-summary").filter({ hasText: "还没上传" }).waitFor();
  await page.locator("#voice-builtin-mix-select-tts").selectOption("local:kokoro");

  // 本机声音克隆引擎的检测、重检与选用。
  const qwenOnly = { engine: "qwen", backend: "cuda", reason: "显存足够，可尝试 CUDA 加速" };
  const indexCandidate = { engine: "index_tts", backend: "cuda", reason: "显存足够，可尝试 CUDA 加速" };
  await page.evaluate(() => {
    window.__MOSS_MANAGED_CLONE_RESCAN_MS = 200;
  });
  state.cloneDetect = { candidates: [qwenOnly, indexCandidate], index_fix: null, index_note: "", qwen_note: "" };
  if ((await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded")) === "true") {
    await page.locator("#voice-group-managed-clone > [data-voice-group-header]").click();
  }
  assert.equal(await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded"), "false");
  await openGroup("managed-clone");
  await cloneSetup.getByLabel("本机引擎").selectOption("index_tts");
  assert.equal(await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded"), "true", "点按钮后展开本机声音克隆");
  await cloneSetup.getByLabel("本机引擎").waitFor();
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone select")?.value === "index_tts");
  assert.equal(await cloneSetup.getByText(/未列出/).count(), 0, "两个引擎都在候选里时不提示未列出");
  // 只剩 Qwen 且显卡空闲显存不足：说明原因、自动重检，条件好转后 IndexTTS 自己出现，已选引擎不被打断
  state.cloneDetect = {
    candidates: [qwenOnly],
    index_fix: "free_vram",
    index_note: "显卡空闲显存只有 3.1 GB，IndexTTS 需要约 5.3 GB，可能被游戏或其他 AI 程序占用",
    qwen_note: "",
  };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("IndexTTS 未列出：显卡空闲显存只有 3.1 GB").waitFor();
  await cloneSetup.getByText("关掉占用显卡的程序后会自动重新检测").waitFor();
  const detectsBeforeRescan = state.cloneDetectCalls;
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone select")?.value === "qwen");
  state.cloneDetect = { candidates: [qwenOnly, indexCandidate], index_fix: null, index_note: "", qwen_note: "" };
  await page.clock.fastForward(250);
  await cloneSetup.getByRole("option", { name: /IndexTTS 2\.5/ }).waitFor({ state: "attached" });
  assert.ok(state.cloneDetectCalls > detectsBeforeRescan, "显存好转后由定时重检发现");
  assert.equal(await cloneSetup.getByText("关掉占用显卡的程序后会自动重新检测").count(), 0, "IndexTTS 可用后提示消失");
  assert.equal(await cloneSetup.getByLabel("本机引擎").inputValue(), "qwen", "静默重检不改变用户已选引擎");
  // 缺驱动：给出 NVIDIA 驱动下载入口
  state.cloneDetect = {
    candidates: [qwenOnly],
    index_fix: "update_driver",
    index_note: "NVIDIA 驱动版本偏旧，IndexTTS 需要 CUDA 12 以上",
    qwen_note: "",
  };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  const driverLink = cloneSetup.getByRole("link", { name: "打开 NVIDIA 驱动下载页" });
  await driverLink.waitFor();
  assert.equal(await driverLink.getAttribute("href"), "https://www.nvidia.cn/drivers/lookup/");
  assert.equal(await driverLink.getAttribute("target"), "_blank");
  await cloneSetup.getByText("IndexTTS 未列出：NVIDIA 驱动版本偏旧").waitFor();
  await cloneSetup.getByText("装好后点「重新检测」").waitFor();
  // 苹果电脑上 IndexTTS 不可用只是噪音：Qwen 可用时不提；没有任何候选时两个引擎都说明
  state.cloneDetect = { candidates: [qwenOnly], index_fix: "platform", index_note: "IndexTTS 只支持 Windows", qwen_note: "" };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByLabel("本机引擎").waitFor();
  assert.equal(await cloneSetup.getByText(/IndexTTS 未列出/).count(), 0, "平台不支持且 Qwen 可用时不提 IndexTTS");
  state.cloneDetect = { candidates: [], index_fix: "platform", index_note: "IndexTTS 只支持 Windows", qwen_note: "空闲内存不足" };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("IndexTTS 未列出：IndexTTS 只支持 Windows").waitFor();
  await cloneSetup.getByText("Qwen3-TTS 未列出：空闲内存不足").waitFor();
  state.cloneDetect = null;
  const gptV2 = { engine: "gpt_sovits", backend: "cpu", reason: "没有可用显卡，用 CPU 合成" };
  const gptV5 = { engine: "gpt_sovits_v5", backend: "cpu", reason: "没有可用显卡，用 CPU 合成" };
  state.cloneDetect = {
    candidates: [qwenOnly, gptV2, gptV5],
    index_fix: "platform", index_note: "IndexTTS 只支持 Windows", qwen_note: "",
    gpt_sovits_note: "NVIDIA 驱动偏旧（支持 CUDA 11.8），这次用 CPU", gpt_sovits_fix: null, gpt_sovits_gpu_fix: "update_driver",
    gpt_sovits_v5_note: "NVIDIA 驱动偏旧（支持 CUDA 11.8），这次用 CPU", gpt_sovits_v5_fix: null, gpt_sovits_v5_gpu_fix: "update_driver",
    gpt_sovits_variants: [
      { engine: "gpt_sovits", label: "GPT-SoVITS v2ProPlus", backend: "cpu", download_mb: 3481, install_gb: 7.5, prepared: false, needs_prompt_text: false },
      { engine: "gpt_sovits_v5", label: "GPT-SoVITS v5", backend: "cpu", download_mb: 5120, install_gb: 9, prepared: true, needs_prompt_text: true },
    ],
  };
  await page.locator("#voice-group-managed-clone > [data-voice-group-header]").click();
  assert.equal(await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded"), "false");
  await openGroup("managed-clone");
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits");
  assert.equal(await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded"), "true");
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone select")?.value === "gpt_sovits");
  const engineOptions = await cloneSetup.locator("select option").allInnerTexts();
  assert.ok(engineOptions.some((text) => text.includes("GPT-SoVITS v2ProPlus（默认） · CPU")), "下拉里有 v2ProPlus 默认项");
  assert.ok(engineOptions.some((text) => text.includes("GPT-SoVITS v5（音色更像，需原话） · CPU")), "下拉里有 v5 项");
  assert.match(await cloneSetup.locator("#voice-managed-clone-variant").innerText(), /首次需下载约 3\.4 GB，占用磁盘约 7\.5 GB/);
  await cloneSetup.getByText("未用显卡加速：NVIDIA 驱动偏旧（支持 CUDA 11.8），这次用 CPU").waitFor();
  const gptDriverLink = cloneSetup.getByRole("link", { name: "打开 NVIDIA 驱动下载页" });
  assert.equal(await gptDriverLink.getAttribute("href"), "https://www.nvidia.cn/drivers/lookup/");
  assert.equal(await cloneSetup.getByText(/GPT-SoVITS .* 未列出/).count(), 0, "两个版本都列出时不提示未列出");
  assert.equal(await cloneSetup.getByText(/IndexTTS 未列出/).count(), 0, "平台不支持且有其他引擎时不提 IndexTTS");
  // v5：已下载，直接试听；没保存过录音时用内置示例，不提示原话
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits_v5");
  await cloneSetup.getByText("已下载，直接试听").waitFor();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-reference-hint").count(), 0, "用内置示例时不提示原话");
  // v5 要 3～10 秒录音并带原话：上传后原话被清空时提示，并能直接跳到原话输入框；填好后提示消失
  await cloneSetup.locator("input[type=file]").setInputFiles({
    name: "moss550w.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from("UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=", "base64"),
  });
  await cloneSetup.getByText("已保存参考录音 moss550w.wav").waitFor();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-reference-hint").count(), 0, "录音 4.3 秒且有原话时 v5 不提示");
  await cloneSetup.locator("#voice-managed-clone-transcript").fill("");
  await cloneSetup.locator("#voice-managed-clone-save-transcript").click();
  await cloneSetup.getByText("v5 需要 3～10 秒录音并填写原话").waitFor();
  await cloneSetup.getByRole("button", { name: "去填写原话" }).click();
  assert.equal(await page.evaluate(() => document.activeElement?.id), "voice-managed-clone-transcript", "点「去填写原话」聚焦到原话输入框");
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits");
  assert.equal(await cloneSetup.locator("#voice-managed-clone-reference-hint").count(), 0, "v2ProPlus 不要求原话");
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits_v5");
  await cloneSetup.locator("#voice-managed-clone-transcript").fill("延续人类文明是唯一目标。");
  await cloneSetup.locator("#voice-managed-clone-save-transcript").click();
  await page.waitForFunction(() => !document.querySelector("#voice-managed-clone-reference-hint"));
  await cloneSetup.locator("#voice-managed-clone-remove-reference").click();
  await confirmDialog("移除录音");
  await cloneSetup.getByText("已移除本地克隆参考录音").waitFor();
  // 回到 v2ProPlus 走完整流程：准备（进度）→ 试听 → 启用 → 顶部显示
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits");
  state.holdClonePrepare = true;
  await cloneSetup.getByRole("button", { name: "准备并试听" }).click();
  await waitUntil(() => Boolean(state.releaseClonePrepare));
  await page.clock.fastForward(850);
  await cloneSetup.getByText("下载模型权重（0.4 GB / 2.0 GB，20%）").waitFor();
  state.releaseClonePrepare?.();
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  await cloneSetup.getByText("这次用CPU合成").waitFor();
  assert.equal(state.builtin.local.settings.managed_gpt_sovits, undefined, "试听成功仍需明确启用");
  await cloneSetup.getByRole("button", { name: "使用这个引擎" }).click();
  await cloneSetup.getByText("已启用 GPT-SoVITS v2ProPlus").waitFor();
  assert.match(await page.locator("#voice-builtin-mix-select-tts option:checked").innerText(), /本机声音克隆（GPT-SoVITS v2ProPlus）/, "启用后顶部语音合成显示 GPT-SoVITS");
  // 没有 NVIDIA 显卡的电脑：只写说明，不给 NVIDIA 驱动下载页；驱动在但读不到显卡列表同样不给链接
  const gpuFixNote = (code, text) => ({
    ...state.cloneDetect,
    gpt_sovits_note: text, gpt_sovits_gpu_fix: code, gpt_sovits_v5_note: text, gpt_sovits_v5_gpu_fix: code,
  });
  state.cloneDetect = gpuFixNote("no_nvidia", "没有检测到 NVIDIA 显卡或驱动（找不到 nvidia-smi），使用 CPU 合成");
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("未用显卡加速：没有检测到 NVIDIA 显卡或驱动").waitFor();
  assert.equal(await cloneSetup.getByRole("link", { name: "打开 NVIDIA 驱动下载页" }).count(), 0, "没有 NVIDIA 显卡时不引导去下载驱动");
  state.cloneDetect = gpuFixNote("gpu_unreadable", "NVIDIA 驱动已安装，但没能读到显卡信息，先使用 CPU 合成");
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("未用显卡加速：NVIDIA 驱动已安装，但没能读到显卡信息").waitFor();
  assert.equal(await cloneSetup.getByRole("link", { name: "打开 NVIDIA 驱动下载页" }).count(), 0, "读不到显卡列表时不引导去下载驱动");
  // 已按 CPU 准备、显卡现在达标：「改用显卡重新准备」先确认（默认焦点在取消），确认后带 switch_backend 重新准备
  state.cloneDetect = {
    ...state.cloneDetect,
    gpt_sovits_note: "使用 CPU 合成，速度较慢", gpt_sovits_gpu_fix: null, gpt_sovits_v5_note: "使用 CPU 合成，速度较慢", gpt_sovits_v5_gpu_fix: null,
    gpt_sovits_variants: state.cloneDetect.gpt_sovits_variants.map((item) => ({ ...item, prepared: true, cuda_switch_available: true })),
  };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  const switchButton = cloneSetup.locator("#voice-managed-clone-switch-cuda");
  await switchButton.waitFor();
  const cloneCalls = () => calls.filter((call) => call.command === "voice_managed_clone").map((call) => call.args.input);
  const preparesBefore = cloneCalls().filter((input) => input.action === "prepare").length;
  await switchButton.click();
  const switchDialog = page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: "改用显卡重新准备", exact: true }) });
  await switchDialog.waitFor();
  assert.match(await switchDialog.innerText(), /约 10 GB[\s\S]*停掉正在使用的本机声音克隆/);
  await page.waitForFunction(() => document.activeElement?.getAttribute("data-dialog-action") === "cancel", null, { timeout: 3000 }).catch(() => {
    throw new Error("改用显卡的确认弹窗默认焦点应在取消");
  });
  await switchDialog.locator('[data-dialog-action="cancel"]').click();
  await switchDialog.waitFor({ state: "detached" });
  assert.equal(cloneCalls().filter((input) => input.action === "prepare").length, preparesBefore, "取消确认不开始准备");
  await switchButton.click();
  await confirmDialog("改用显卡重新准备");
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  const switched = cloneCalls().filter((input) => input.action === "prepare").at(-1);
  assert.deepEqual(switched, { action: "prepare", engine: "gpt_sovits", switch_backend: "cuda" });
  assert.equal(cloneCalls().filter((input) => input.action === "prepare").length, preparesBefore + 1);
  // 切换失败后也自动重新检测，更新后端标签并收起「改用显卡重新准备」入口
  state.clonePrepareError = "试听生成失败";
  await switchButton.click();
  state.cloneDetect = {
    ...state.cloneDetect,
    candidates: state.cloneDetect.candidates.map((item) => (item.engine.startsWith("gpt_sovits") ? { ...item, backend: "cuda", reason: "已检测到可用的 NVIDIA 显卡，使用 CUDA 加速" } : item)),
    gpt_sovits_variants: state.cloneDetect.gpt_sovits_variants.map((item) => ({ ...item, backend: "cuda", prepared: true, cuda_switch_available: false })),
  };
  const detectsBeforeFailedSwitch = state.cloneDetectCalls;
  await confirmDialog("改用显卡重新准备");
  await cloneSetup.getByText("试听生成失败").waitFor();
  await page.waitForFunction(() => !document.querySelector("#voice-managed-clone-switch-cuda"));
  assert.ok(state.cloneDetectCalls > detectsBeforeFailedSwitch, "切换失败后也重新检测硬件与后端状态");
  const cudaOptions = await cloneSetup.locator("select option").allInnerTexts();
  assert.ok(cudaOptions.some((text) => text.includes("GPT-SoVITS v2ProPlus（默认） · 显卡加速")), "重新检测后下拉标签更新为显卡加速");
  state.clonePrepareError = null;
  // 已启用引擎：显示“已启用 · 正在使用”，普通「重新准备」不带 switch_backend
  await cloneSetup.locator("#voice-managed-clone-active-state").filter({ hasText: "已启用 · 正在使用" }).waitFor();
  await cloneSetup.getByRole("button", { name: "重新准备" }).click();
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  assert.deepEqual(cloneCalls().filter((input) => input.action === "prepare").at(-1), { action: "prepare", engine: "gpt_sovits" });
  // 硬件检测失败时，已经启用本机克隆（或配置过参考录音）的用户仍能管理参考录音
  state.cloneDetectError = "检测失败：nvidia-smi 超时";
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("检测失败：nvidia-smi 超时").waitFor();
  assert.equal(await cloneSetup.getByLabel("本机引擎").count(), 0, "检测失败时没有引擎下拉");
  assert.equal(await cloneSetup.locator("#voice-managed-clone-upload input[type=file]").count(), 1, "检测失败时仍显示参考录音上传");
  state.cloneDetectError = null;
  state.cloneDetect = null;

  // 6j. 跨路由状态恢复与后台加载提示：离开 /voice 再回来保留试听启用条、默认选已启用引擎，加载中提示在就绪后消失
  const leaveAndReturnToVoiceClone = async () => {
    await nav("首页");
    if (await page.getByRole("alertdialog").count()) await confirmDialog("放弃并离开");
    await surface.waitFor({ state: "detached" });
    await openVoice();
    await page.locator("#voice-mode-card").waitFor();
    await openModel();
    await openGroup("managed-clone");
  };
  state.cloneDetect = {
    candidates: [indexCandidate, gptV2, gptV5, qwenOnly],
    active_engine: "gpt_sovits",
    tested: null,
    index_fix: null, index_note: "", qwen_note: "",
    gpt_sovits_note: "", gpt_sovits_fix: null, gpt_sovits_gpu_fix: null,
    gpt_sovits_v5_note: "", gpt_sovits_v5_fix: null, gpt_sovits_v5_gpu_fix: null,
    gpt_sovits_variants: [
      { engine: "gpt_sovits", label: "GPT-SoVITS v2ProPlus", backend: "cpu", download_mb: 3481, install_gb: 7.5, prepared: true, needs_prompt_text: false },
      { engine: "gpt_sovits_v5", label: "GPT-SoVITS v5", backend: "cpu", download_mb: 5120, install_gb: 9, prepared: true, needs_prompt_text: true },
    ],
  };
  await leaveAndReturnToVoiceClone();
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone select")?.value === "gpt_sovits");
  await cloneSetup.locator("#voice-managed-clone-sample-hint").filter({ hasText: "当前试听与使用的是内置示例声音（晓晓）" }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-active-state").filter({ hasText: "已启用 · 正在使用" }).waitFor();
  assert.equal(await cloneSetup.getByRole("button", { name: "重新准备" }).count(), 1, "已启用引擎把准备降为重新准备");
  await cloneSetup.getByRole("button", { name: "试听当前" }).click();
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  await cloneSetup.locator("#voice-managed-clone-preview-meta").filter({
    hasText: "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：内置示例声音（晓晓）——上传你的录音后改用你的声音",
  }).waitFor();
  assert.equal(await cloneSetup.getByRole("button", { name: "使用这个引擎" }).count(), 0, "试听当前不弹启用按钮");
  assert.deepEqual(cloneCalls().at(-1), { action: "preview_active" });

  // 切到 v5 准备并试听 → 离开 /voice 再回来：detect.tested 匹配时恢复启用条、重载秒数与试听来源说明；tested 为空时清除
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits_v5");
  assert.equal(await cloneSetup.locator("#voice-managed-clone-active-state").count(), 0, "切到未启用引擎时不显示已启用标记");
  await cloneSetup.getByRole("button", { name: "准备并试听" }).click();
  await cloneSetup.getByRole("button", { name: "使用这个引擎" }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-preview-meta").filter({
    hasText: "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：内置示例声音（晓晓）——上传你的录音后改用你的声音",
  }).waitFor();
  state.cloneDetect = {
    ...state.cloneDetect,
    tested: { engine: "gpt_sovits_v5", generation_ok: true, warm: false },
  };
  await leaveAndReturnToVoiceClone();
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone select")?.value === "gpt_sovits_v5");
  await cloneSetup.getByRole("button", { name: "使用这个引擎" }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-cold-hint").filter({ hasText: /启用时需重新加载约 \d+ 秒/ }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-preview-meta").filter({
    hasText: "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：内置示例声音（晓晓）——上传你的录音后改用你的声音",
  }).waitFor();

  state.cloneDetect = { ...state.cloneDetect, tested: null };
  await leaveAndReturnToVoiceClone();
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone select")?.value === "gpt_sovits");
  assert.equal(await cloneSetup.getByRole("button", { name: "使用这个引擎" }).count(), 0, "detect.tested 为空时不再提供启用");

  // 上传用户参考录音后：示例音色提示消失；参考原话说明随引擎切换；试听显示“音色来自：你的参考录音”
  await cloneSetup.locator("input[type=file]").setInputFiles({
    name: "moss550w.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from("UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=", "base64"),
  });
  await cloneSetup.getByText("已保存参考录音 moss550w.wav").waitFor();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-sample-hint").count(), 0, "上传录音后不再提示使用内置示例声音");
  assert.equal(
    await cloneSetup.locator("#voice-managed-clone-transcript-label").innerText(),
    "参考原话（填录音里实际说的话，填准克隆更像）",
    "GPT-SoVITS v2ProPlus 显示按实话填写说明",
  );
  await cloneSetup.getByRole("button", { name: "试听当前" }).click();
  await cloneSetup.locator("#voice-managed-clone-preview-meta").filter({
    hasText: "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：你的参考录音",
  }).waitFor();
  await cloneSetup.getByLabel("本机引擎").selectOption("index_tts");
  assert.equal(
    await cloneSetup.locator("#voice-managed-clone-transcript-label").innerText(),
    "参考原话（IndexTTS 只用录音音色，不用原话，可不填）",
    "IndexTTS 写明不用原话可不填",
  );
  await cloneSetup.getByLabel("本机引擎").selectOption("qwen");
  assert.equal(
    await cloneSetup.locator("#voice-managed-clone-transcript-label").innerText(),
    "参考原话（填准原话克隆最像；留空只提取声纹）",
    "Qwen 保持原有参考原话说明",
  );
  await cloneSetup.locator("#voice-managed-clone-transcript").fill("");
  await cloneSetup.locator("#voice-managed-clone-save-transcript").click();
  await cloneSetup.getByText("已更新参考录音台词").waitFor();
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits_v5");
  assert.equal(
    await cloneSetup.locator("#voice-managed-clone-transcript-label").innerText(),
    "参考原话（填录音里实际说的话，填准克隆更像）",
    "GPT-SoVITS v5 同样显示填实话说明",
  );
  await cloneSetup.locator("#voice-managed-clone-reference-hint").filter({ hasText: "v5 需要 3～10 秒录音并填写原话" }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-remove-reference").click();
  await confirmDialog("移除录音");
  await cloneSetup.getByText("已移除本地克隆参考录音").waitFor();
  await cloneSetup.locator("#voice-managed-clone-sample-hint").filter({ hasText: "当前试听与使用的是内置示例声音（晓晓）" }).waitFor();

  // 后台加载状态提示：loading 出现提示，ready 后消失
  const prevRunning = state.builtin.running;
  state.builtin.running = true;
  state.builtin.local.managed_clone_state = "loading";
  state.builtin.local.managed_clone_elapsed_secs = 9;
  state.builtin.local.managed_clone_error = null;
  await page.clock.fastForward(4_100);
  await cloneSetup.locator("#voice-managed-clone-load-status").filter({ hasText: "本机声音克隆加载中（已 9 秒），加载好后才会出声" }).waitFor();
  await visit("help", "没反应");
  await page.locator("#voice-clone-load-status").filter({ hasText: "本机声音克隆加载中（已 9 秒），加载好后才会出声" }).waitFor();
  // 加载失败：顶栏在任何标签都给出错误入口，点了回到「服务」页的失败说明
  state.builtin.local.managed_clone_state = "failed";
  state.builtin.local.managed_clone_error = "显存不足";
  await page.clock.fastForward(4_100);
  await page.locator("#voice-clone-load-status").filter({ hasText: "显存不足" }).waitFor();
  await home();
  await page.locator("#voice-topbar-todo").filter({ hasText: "显存不足" }).click();
  await onPage("help");
  state.builtin.local.managed_clone_state = "ready";
  state.builtin.local.managed_clone_error = null;
  await page.clock.fastForward(4_100);
  await page.locator("#voice-clone-load-status").waitFor({ state: "detached" });
  await openModel();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-load-status").count(), 0, "就绪后克隆卡加载中提示消失");
  state.builtin.running = prevRunning;
  state.builtin.local.managed_clone_state = null;
  state.builtin.local.managed_clone_elapsed_secs = null;
  state.cloneDetect = null;

  await page.locator("#voice-group-experience").scrollIntoViewIfNeeded();
  await shot("voice-builtin");

  // 7. Agent（Claude Code / Codex）：默认关闭；开启要有工作目录与 CLI；严格模式没开时说清楚；运行中可以停止
  await visit("adv/developer", "高级", "外部工具和本机代理");
  await openGroup("agent");
  const agentGroup = page.locator("#voice-group-agent");
  assert.ok(/未开启|读取中/.test(await agentGroup.locator("[data-voice-group-summary]").innerText()), "默认未开启");
  assert.ok(await page.locator("#voice-agent-save").isDisabled(), "没改动不能保存");
  await page.locator("#voice-agent-enabled").check();
  assert.ok(await agentGroup.getByText("开启前必须填写工作目录").isVisible(), "缺工作目录时说明原因");
  assert.ok(await page.locator("#voice-agent-save").isDisabled(), "缺工作目录不能保存");
  await agentGroup.locator("input.m-field-input").nth(0).fill("C:\\agent-workspace");
  await agentGroup.locator("input.m-field-input").nth(1).fill("C:\\tools\\codex.exe");
  assert.equal(await page.locator("#voice-agent-save").isDisabled(), false, "填好工作目录与 CLI 后可以保存");
  await page.locator("#voice-agent-save").click();
  await agentGroup.locator("[role=status]").filter({ hasText: "已保存Agent 设置" }).waitFor();
  assert.deepEqual(last("voice_agent_save").args.input, { enabled: true, workspace: "C:\\agent-workspace", codex_executable: "C:\\tools\\codex.exe", claude_executable: "" }, "开启状态与路径一起提交");
  assert.ok(await agentGroup.getByText("严格模式当前未开启，Agent 不会运行").isVisible(), "严格模式没开时给出原因");
  assert.match(await agentGroup.locator("[data-voice-group-summary]").innerText(), /需要严格模式/);
  await shot("voice-agent");
  // 旁边的按钮走顶部同一套流程：先确认，取消就什么都不改
  const strictCalls = () => calls.filter((c) => c.command === "voice_strict_set");
  const strictBefore = strictCalls().length;
  await page.locator("#voice-agent-enable-strict").click();
  const strictDialog = page.getByRole("alertdialog").filter({ hasText: "开启严格模式？" });
  await strictDialog.locator('[data-dialog-action="cancel"]').click();
  await strictDialog.waitFor({ state: "detached" });
  assert.equal(strictCalls().length, strictBefore, "没确认不能开启");
  await page.locator("#voice-agent-enable-strict").click();
  await confirmDialog("开启");
  await page.locator('[data-testid="app-dialog"]').filter({ hasText: "严格模式已开启" }).locator(".app-dialog-foot button").click();
  assert.deepEqual(strictCalls().slice(strictBefore).map((c) => c.args.enabled), [true]);
  // 小智发起并经桌面批准后：桌面能停止运行中的任务，停止后记为已停止
  state.agent.strict_mode = true;
  state.agent.runs = [{ id: "agentrun-1", approval_id: "a1", provider: "codex", workspace_name: "agent-workspace", status: "running", stoppable: true, output: "正在读 README", error_code: null }];
  await page.clock.fastForward(5_100);
  const stopButton = agentGroup.getByRole("button", { name: /停止/ });
  await stopButton.waitFor({ timeout: 15_000 });
  await stopButton.click();
  await confirmDialog("停止任务");
  await agentGroup.locator("[role=status]").filter({ hasText: "已请求停止" }).waitFor();
  assert.deepEqual(last("voice_agent_stop").args, { runId: "agentrun-1" }, "停止的是这条运行记录");
  await agentGroup.getByText("已停止").first().waitFor();
  assert.equal(await agentGroup.getByRole("button", { name: /停止/ }).count(), 0, "已结束的任务不再提供停止");
  await page.locator("#voice-agent-enabled").uncheck();
  await page.locator("#voice-agent-save").click();
  await agentGroup.locator("[role=status]").filter({ hasText: "已保存Agent 设置" }).waitFor();
  assert.equal(last("voice_agent_save").args.input.enabled, false, "可以再关掉");
  await visit("tools/strict", "刻东西、查材料、看图", "严格模式");
  const strictToggle = surface.getByRole("switch", { name: "严格模式" });
  assert.equal(await strictToggle.isChecked(), true);
  await strictToggle.click();
  await page.getByRole("alertdialog").getByText(/没有桌面批准/).waitFor();
  await cancel();
  assert.equal(strictCalls().length, strictBefore + 1);
  for (const verb of ["关闭", "开启"]) {
    await strictToggle.click();
    await confirmDialog(verb);
    await page.getByTestId("app-dialog").getByRole("button", { name: "确定", exact: true }).click();
    await surface.locator('[aria-checked="' + (verb === "开启") + '"]').waitFor();
  }
  assert.deepEqual(strictCalls().slice(strictBefore).map(c => c.args.enabled), [true, false, true]);
  await visit("music", "音乐、资料、联网、家居", "本机音乐");
  await surface.getByText(/本次启动已跳过本地音乐/).waitFor();
  await visit("docs", "音乐、资料、联网、家居", "我的资料");
  await page.locator("#voice-knowledge-add").click();
  const kb = page.getByRole("switch", { name: "对话时启用 椴木工艺笔记" });
  for (const value of [true, false, true]) {
    await surface.locator('[role="switch"][aria-checked="' + value + '"]').waitFor();
    assert.equal(await kb.isChecked(), value);
    if (!value || !calls.some(c => c.args?.input?.action === "toggle_root")) await kb.click();
  }
  await visit("priv", "记忆和隐私");
  assert.equal(await surface.locator("#voice-live-debug, [aria-label=对话记忆]").count(), 0);
  assert.equal(await surface.locator("#context-memory-switch").isChecked(), false);
  await row("记住了什么").click();
  await onPage("priv/memory");
  await surface.getByRole("heading", { name: "对话记忆" }).waitFor();
  await back();
  await onPage("priv");
  assert.equal(await surface.locator("[aria-label=对话记忆]").count(), 0);
  await row("分清是谁在说话").click();
  await onPage("who");
  await surface.getByText(/不能授权加工或家居/).first().waitFor();
  await visit("home/connect", "音乐、资料、联网、家居", "控制家里的设备", "连接 Home Assistant");
  await surface.locator('input[type="password"]').fill("synthetic-token");
  await back();
  const discard = page.getByRole("alertdialog");
  await discard.getByText("放弃没保存的修改？").waitFor();
  assert.doesNotMatch(await discard.innerText(), /synthetic-token/);
  await discard.locator('[data-dialog-action="cancel"]').click();
  await discard.waitFor({ state: "detached" });
  await onPage("home/connect");
  assert.equal(await surface.locator('input[type="password"]').inputValue(), "synthetic-token");
  await back();
  await confirmDialog("放弃并离开");
  await onPage("home");
  await row("连接 Home Assistant").click();
  assert.equal(await surface.locator('input[type="password"]').inputValue(), "");
  assert.equal(calls.filter(c => c.command === "voice_firmware_status" || c.command === "voice_usb_provision").length, 0);
  await visit("fw", "小智硬件", "导入固件");
  await waitUntil(() => calls.some(c => c.command === "voice_firmware_status"));
  await row("选择固件文件").waitFor();
  await visit("events", "最近发生了什么");
  assert.equal(await surface.locator("#voice-ai-bench-moved, #voice-group-ai-bench-hub, #voice-live-debug").count(), 0);
  console.log("voice models, agent, privacy passed");
  await openAdvanced();
  await page.locator("#ai-center-page").waitFor();
  await page.locator("#voice-group-ai-testing > [data-voice-group-header]").filter({ hasText: /小智语音联调/ }).waitFor();
  await page.locator("#voice-ai-bench-checklist").waitFor();
  // UI 布局与防穿模回归断言：3 列状态卡零溢出/零重叠、提示不单行截断、可选录音折叠栏带卡片边框与内边距
  const benchLayout = await page.evaluate(() => {
    const hub = document.getElementById("voice-group-ai-testing");
    const cards = Array.from(document.querySelectorAll("#voice-ai-bench-checklist .ai-bench-check-card"));
    const cardRects = cards.map((card) => {
      const r = card.getBoundingClientRect();
      const pill = card.querySelector(".ob-pill");
      const pr = pill ? pill.getBoundingClientRect() : null;
      const btn = card.querySelector("button, input");
      const br = btn ? btn.getBoundingClientRect() : null;
      const hint = card.querySelector(".ai-bench-check-hint");
      const hs = hint ? getComputedStyle(hint) : null;
      return {
        id: card.id,
        left: r.left,
        right: r.right,
        top: r.top,
        bottom: r.bottom,
        pillOverflow: pr ? pr.right > r.right + 1 || pr.left < r.left - 1 : false,
        btnOverflow: br ? br.right > r.right + 1 || br.left < r.left - 1 : false,
        hintNowrap: hs ? hs.whiteSpace === "nowrap" : false,
        hintClipped: hint ? hint.scrollWidth > hint.clientWidth + 1 : false,
      };
    });
    let overlapCount = 0;
    for (let i = 0; i < cardRects.length; i += 1) {
      for (let j = i + 1; j < cardRects.length; j += 1) {
        const a = cardRects[i];
        const b = cardRects[j];
        if (a.left < b.right - 1 && a.right > b.left + 1 && a.top < b.bottom - 1 && a.bottom > b.top + 1) {
          overlapCount += 1;
        }
      }
    }
    const distinctCols = new Set(cardRects.map((c) => Math.round(c.left / 20))).size;
    const distinctRows = new Set(cardRects.map((c) => Math.round(c.top / 20))).size;
    const fold = document.getElementById("voice-ai-bench-advanced-fold");
    const foldStyle = fold ? getComputedStyle(fold) : null;
    return {
      hubOverflow: hub ? hub.scrollWidth > hub.clientWidth + 1 : true,
      cardCount: cardRects.length,
      distinctCols,
      distinctRows,
      overlapCount,
      anyPillOverflow: cardRects.some((c) => c.pillOverflow),
      anyBtnOverflow: cardRects.some((c) => c.btnOverflow),
      anyHintNowrap: cardRects.some((c) => c.hintNowrap || c.hintClipped),
      foldClosedByDefault: Boolean(fold && !fold.open),
      foldStyled: Boolean(
        fold &&
          fold.classList.contains("voice-fold") &&
          parseFloat(foldStyle.borderTopWidth) > 0 &&
          parseFloat(foldStyle.paddingLeft) >= 10,
      ),
    };
  });
  assert.equal(benchLayout.hubOverflow, false, "AI 联调与测试分组不得横向溢出");
  assert.equal(benchLayout.cardCount, 3, "n151 主区联调清单固定 3 张必要状态卡（联调开关、小智在线、问题回归集）");
  assert.equal(benchLayout.distinctCols, 3, "桌面宽度下主区 3 张状态卡须并排 3 列");
  assert.equal(benchLayout.distinctRows, 1, "桌面宽度下主区 3 张状态卡须为 1 行");
  assert.equal(benchLayout.overlapCount, 0, "3 张状态卡彼此不得重叠");
  assert.equal(benchLayout.anyPillOverflow, false, "状态胶囊不得穿出卡片边框");
  assert.equal(benchLayout.anyBtnOverflow, false, "卡片操作按钮不得穿出卡片边框");
  assert.equal(benchLayout.anyHintNowrap, false, "状态卡提示说明不得单行强制截断");
  assert.equal(benchLayout.foldClosedByDefault, true, "n151 高级分组默认折叠");
  assert.equal(benchLayout.foldStyled, true, "高级折叠栏须应用 .voice-fold 边框与内边距");
  assert.ok(await page.locator("#voice-ai-bench-issue-input").isVisible(), "主区显示手动问题说明输入框");
  assert.ok(await page.locator("#voice-ai-bench-copy-analyze").isVisible(), "主区显示“分析我标记的真实对话（推荐）”按钮");
  assert.ok(await page.locator("#voice-ai-bench-copy-audit").isVisible(), "主区显示“检查最近语音（只读）”按钮");
  assert.ok(await page.locator("#voice-ai-bench-copy-replay").isVisible(), "主区显示“回放回归集”按钮");
  if (process.env.VOICE_QA_DIR) {
    await page.locator(".m-main").evaluate((el) => el.scrollTo(0, 0));
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub.png"),
    });
    const foldSummary = page.locator("#voice-ai-bench-advanced-fold > summary");
    await foldSummary.click();
    await page.locator("#voice-bench-recordings-box").waitFor({ state: "visible" });
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-recorder-open.png"),
    });
    await foldSummary.click();
  }
  const origVpForBench = page.viewportSize();
  await page.setViewportSize({ width: 720, height: 1000 });
  const narrowBench = await page.evaluate(() => {
    const hub = document.getElementById("voice-group-ai-testing");
    const cards = Array.from(document.querySelectorAll("#voice-ai-bench-checklist .ai-bench-check-card"));
    const cols = new Set(cards.map((c) => Math.round(c.getBoundingClientRect().left / 20))).size;
    return {
      overflow: hub ? hub.scrollWidth > hub.clientWidth + 1 : true,
      cols,
    };
  });
  assert.equal(narrowBench.overflow, false, "窄屏 720px 下 AI 联调与测试不得横向溢出");
  assert.equal(narrowBench.cols, 1, "窄屏 720px 下联调清单须自动折为单列");
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-narrow.png"),
    });
  }
  if (origVpForBench) await page.setViewportSize(origVpForBench);
  assert.equal(
    await page.locator("#voice-group-ai-testing > [data-voice-group-header]").getAttribute("aria-expanded"),
    "true",
    "展开后缩放视口保持展开态",
  );
  const hubOrderOk = await page.evaluate(() => {
    const ids = [
      "voice-ai-bench-checklist",
      "voice-ai-bench-prompt-actions",
      "voice-ai-bench-advanced-fold",
      "voice-bench-recordings-box",
      "voice-laser-bench-box",
    ];
    const nodes = ids.map((id) => document.getElementById(id));
    if (nodes.some((n) => !n)) return false;
    for (let i = 0; i < nodes.length - 1; i += 1) {
      if (!(nodes[i].compareDocumentPosition(nodes[i + 1]) & Node.DOCUMENT_POSITION_FOLLOWING)) return false;
    }
    return true;
  });
  assert.equal(hubOrderOk, true, "VD6/LD/n151：AI 联调与测试内部顺序（状态清单 → 双主按钮 → 默认折叠高级分组［含外放与录音台］→ 激光雕刻机测试）必须严格一致");
  assert.equal(await page.locator("#voice-debug-inject-box").count(), 0, "不再在底部重复渲染第二份调试注入开关卡片");
  assert.equal(await page.locator("#voice-asr-corpus-section").count(), 0, "识别语料已并入完整过程记录与对话记录与排障");
  // 验证合并进清单首卡的调试注入开关仍保留确认弹窗、原 id 与开启后令牌元信息
  const debugSwitch = page.locator("#voice-ai-bench-item-debug_inject #voice-debug-inject-switch");
  assert.equal(await debugSwitch.isChecked(), false, "调试注入开关默认关闭");
  await debugSwitch.click();
  await confirmDialog("开启调试注入");
  await page.waitForFunction(() => document.querySelector("#voice-debug-inject-switch")?.checked === true);
  await page.locator("#voice-ai-bench-item-debug_inject #voice-debug-inject-meta").waitFor({ state: "visible" });
  // 桌面主窗口「允许 AI 看下一张照片」一次性许可按钮：先确认再调 voice_debug_camera_view_grant，关开关后隐藏
  const grantBtn = page.locator("#voice-ai-bench-item-debug_inject #voice-debug-camera-view-grant-btn");
  await grantBtn.waitFor({ state: "visible" });
  await grantBtn.click();
  await confirmDialog("允许看下一张");
  await page.locator("#voice-ai-bench-item-debug_inject #voice-debug-camera-view-grant-status").filter({ hasText: "已允许看下一张" }).waitFor({ state: "visible" });
  assert.ok(calls.some((c) => c.command === "voice_debug_camera_view_grant"), "确认后必须调用主窗口命令 voice_debug_camera_view_grant");
  if (process.env.VOICE_QA_DIR) {
    await page.locator(".m-main").evaluate((el) => el.scrollTo(0, 0));
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-switch-on.png"),
    });
  }
  await debugSwitch.click();
  await page.waitForFunction(() => document.querySelector("#voice-debug-inject-switch")?.checked === false);
  assert.equal(await grantBtn.count(), 0, "关闭调试开关后必须隐藏看图许可按钮");
  // 测试时间窗：分组收起后组头仍跟随刷新；刷新失败或到期立刻停止宣称「已锁定」，警告色与窄屏可见
  const testingHead = page.locator("#voice-group-ai-testing > [data-voice-group-header]");
  const testingSummary = testingHead.locator("[data-voice-group-summary]");
  const statusCalls = () => calls.filter((c) => c.command === "voice_builtin_status").length;
  const pollOnce = async () => {
    const before = statusCalls();
    await page.clock.fastForward(4_100);
    await waitUntil(() => statusCalls() > before);
  };
  // 「立即结束测试」前发出的旧轮询最后才返回时，不得把“已锁定”写回来，并在它结束后立即补拉一次
  const assertStopDropsStalePoll = async ({ deviceId, stopButton, locked }) => {
    const sessions = state.builtin.sessions;
    const read = handlers.voice_builtin_status;
    const expiresAt = Math.floor((await page.evaluate(() => Date.now())) / 1000) + 600;
    state.builtin.sessions = sessions.map((s) => (s.device_id === deviceId ? { ...s, bench_window: { active: true, max_minutes: 30, expires_at: expiresAt } } : s));
    await pollOnce();
    await locked.filter({ hasText: "物理动作已锁定" }).waitFor();
    const stale = read();
    const held = [];
    handlers.voice_builtin_status = () => new Promise((resolve) => held.push(resolve));
    await pollOnce();
    state.builtin.sessions = sessions;
    await stopButton.click();
    await locked.waitFor({ state: "detached" });
    assert.equal(last("voice_device_request").args.request, "close_bench_window");
    handlers.voice_builtin_status = read;
    const before = statusCalls();
    for (const resolve of held) resolve(stale);
    await waitUntil(() => statusCalls() > before); // 时钟没动，这次请求只能是补拉
    await flushUi();
    assert.equal(await locked.count(), 0, "旧响应不得把锁定标记写回");
  };
  const summaryColors = () => testingSummary.evaluate((el) => {
    const probe = document.createElement("i");
    el.parentElement.append(probe);
    const resolve = (name) => {
      probe.style.color = `var(${name})`;
      return getComputedStyle(probe).color;
    };
    const colors = { actual: getComputedStyle(el).color, amber: resolve("--m-amber-ink"), gray: resolve("--m-muted") };
    probe.remove();
    return colors;
  });
  const assertAmber = async (label) => {
    const { actual, amber, gray } = await summaryColors();
    assert.equal(actual, amber, `${label}：组头摘要必须是琥珀警告色`);
    assert.notEqual(actual, gray, `${label}：不得被普通摘要的灰色盖掉`);
  };
  const LOCKED = "整体测试中（物理动作已锁定）";
  const UNCONFIRMED = "测试状态待确认（请展开检查）";
  const idleSession = state.builtin.sessions[0];
  const readStatus = handlers.voice_builtin_status;
  const windowEnd = Math.floor((await page.evaluate(() => Date.now())) / 1000) + 120;
  state.builtin.sessions = [{ ...idleSession, bench_window: { active: true, max_minutes: 30, expires_at: windowEnd } }];
  await pollOnce();
  await testingSummary.filter({ hasText: LOCKED }).waitFor();
  await assertAmber("测试进行中");
  await testingHead.click();
  assert.equal(await testingHead.getAttribute("aria-expanded"), "false");
  handlers.voice_builtin_status = () => { throw new Error("模拟刷新失败"); };
  await pollOnce();
  await testingSummary.filter({ hasText: UNCONFIRMED }).waitFor();
  await assertAmber("收起后刷新失败");
  await page.setViewportSize({ width: 375, height: 844 });
  assert.ok(await testingSummary.isVisible(), "窄屏必须保留警告摘要");
  await assertAmber("窄屏");
  const narrowSummary = await testingSummary.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const h = el.parentElement.getBoundingClientRect();
    return { clipped: el.scrollWidth > el.clientWidth, inside: r.left >= h.left && r.right <= h.right && r.bottom <= h.bottom };
  });
  assert.deepEqual(narrowSummary, { clipped: false, inside: true }, "窄屏警告文字完整显示");
  assert.equal(await page.locator("#voice-group-ai-tuning > [data-voice-group-header] [data-voice-group-summary]").isVisible(), false, "窄屏普通摘要仍收起");
  await page.setViewportSize(origVpForBench);
  await testingHead.click();
  assert.match(await page.locator("#voice-ai-bench-active-banner").innerText(), /测试状态待确认：状态刷新失败（.*模拟刷新失败.*）/);
  assert.ok(await page.locator("#voice-ai-bench-active-banner button").filter({ hasText: "立即结束测试" }).isVisible());
  await testingHead.click();
  handlers.voice_builtin_status = readStatus;
  await pollOnce();
  await testingSummary.filter({ hasText: LOCKED }).waitFor();
  // 下一次刷新迟迟不返回时，到期当刻也要自行改口
  const pendingStatus = []; // 全局提示等后台也会读同一状态，全部挂起、稍后一并放行
  handlers.voice_builtin_status = () => new Promise((resolve) => pendingStatus.push(resolve));
  await pollOnce();
  await page.clock.fastForward(120_000);
  await testingSummary.filter({ hasText: UNCONFIRMED }).waitFor();
  await assertAmber("收起后到期");
  state.builtin.sessions = [idleSession];
  handlers.voice_builtin_status = readStatus;
  for (const resolve of pendingStatus) resolve(readStatus());
  await testingSummary.filter({ hasText: /小智语音联调/ }).waitFor();
  await testingHead.click();
  await assertStopDropsStalePoll({
    deviceId: idleSession.device_id,
    stopButton: page.locator(`[id="voice-ai-bench-stop-${idleSession.device_id}"]`),
    locked: page.locator("#voice-ai-bench-active-banner"),
  });

  // 麦克风初始化（AudioContext.resume 未返回）时收起分组：立即停掉媒体流，resume 迟到也不得开始录音
  await page.evaluate(() => {
    const mic = { stops: 0, closes: 0, sources: 0, resume: null };
    window.__benchMic = mic;
    window.__realAudioContext = window.AudioContext;
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getUserMedia: async () => ({ getTracks: () => [{ stop: () => { mic.stops += 1; } }] }) },
    });
    window.AudioContext = class {
      state = "suspended";
      resume() { return new Promise((resolve) => { mic.resume = resolve; }); }
      async close() { mic.closes += 1; }
      createMediaStreamSource() { mic.sources += 1; throw new Error("收起后不得继续建立录音"); }
    };
  });
  await page.locator("#voice-ai-bench-advanced-fold > summary").click();
  await page.locator("#voice-bench-rec-start").click();
  await page.waitForFunction(() => typeof window.__benchMic.resume === "function");
  await testingHead.click();
  await page.waitForFunction(() => window.__benchMic.stops > 0, null, { timeout: 3_000 });
  await page.evaluate(() => window.__benchMic.resume());
  await flushUi();
  assert.deepEqual(
    await page.evaluate(() => ({ stops: window.__benchMic.stops, closes: window.__benchMic.closes, sources: window.__benchMic.sources })),
    { stops: 1, closes: 1, sources: 0 },
    "收起时媒体流与音频上下文各释放一次，迟到的 resume 不再继续",
  );
  await testingHead.click();
  assert.ok(await page.locator("#voice-bench-rec-start").isEnabled(), "重新展开后可再次开始录音");
  assert.equal(await page.locator("#voice-bench-rec-feedback").count(), 0, "收起取消不算录音失败");
  await page.locator("#voice-ai-bench-advanced-fold > summary").click();
  await page.evaluate(() => {
    delete navigator.mediaDevices;
    window.AudioContext = window.__realAudioContext;
  });
  // 返回语音中心「记录与诊断」继续检查审批记录、事件记录与对话记录
  await openVoice();
  await page.locator("#voice-mode-card").waitFor();
  await visit("events", "最近发生了什么");
  await page.locator("#voice-approvals-card").getByText("控制器忙，未开始加工（错误码 controller_busy）").waitFor();
  assert.match(await page.locator("#voice-approvals-card").innerText(), /最近 1 条/);
  const eventsCard = surface;
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 5, "全部保留的事件都显示，不再只截 20 条");
  // 每条前面标明来源；旧记录没有 source 时按小智显示
  assert.deepEqual(
    await eventsCard.locator(".m-voice-event-source").allInnerTexts(),
    ["激光雕刻", "MOSS 软件", "小智", "小智", "小智"],
  );
  assert.match(await page.locator("#voice-events-source-laser").innerText(), /激光雕刻 1 · 问题 1/);
  await page.locator("#voice-events-source-laser").click();
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 1, "只看激光雕刻");
  assert.match(await eventsCard.locator(".m-voice-event").innerText(), /激光雕刻[\s\S]*加工失败：wf-9，停在第 88\/400 行[\s\S]*怎么办：图形超出了机器行程/);
  await page.locator("#voice-events-source-moss").click();
  assert.match(await eventsCard.locator(".m-voice-event").innerText(), /MOSS 软件[\s\S]*本地视觉模型/);
  await page.locator("#voice-events-source-all").click();
  await eventsCard.getByText("有 12 条较早的日常记录已被覆盖（最多保留 300 条）").waitFor();
  await eventsCard.getByText(/本地音乐目录当前不可用/).waitFor();
  const errorEvent = eventsCard.locator('.m-voice-event[data-level="error"][data-source="xiaozhi"]');
  assert.match(await errorEvent.innerText(), /错误[\s\S]*密钥\/权限[\s\S]*怎么办：密钥填错/);
  await errorEvent.getByText("技术细节").click();
  await errorEvent.getByText("服务方原话：Incorrect API key provided").waitFor();
  assert.match(await eventsCard.locator('.m-voice-event[data-level="warn"][data-source="xiaozhi"]').innerText(), /怎么办：检查设备供电和 Wi-Fi/, "没有自带建议时用分类的大白话建议");
  await page.locator("#voice-events-only-problems").click();
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 4, "只看错误和警告（三类来源都算）");
  await page.locator("#voice-events-only-problems").click();
  await page.locator("#voice-diagnostics-export").click();
  await page.locator("#voice-diagnostics-export-result").getByText(/诊断包已保存：moss-voice-diagnostics-1790000000\.json（5 条事件/).waitFor();
  assert.ok(last("voice_diagnostics_export"), "导出走后端命令");
  await visit("chat", "记忆和隐私", "查看对话记录");
  assert.match(await page.locator("#voice-turn-timings").innerText(), /第 2 轮 · 没识别出文字，已忽略 · fake-asr · 设备 aa:bb:cc:11:22:33/);
  assert.equal(await page.locator("#voice-live-debug").getByText(/0ms|100% 生效/).count(), 0, "不再出现未测量的 0ms / 100% 说法");
  // 8b. n51 / n81：记录与诊断 -> 持久化对话记录与排障（默认开启、重启保留，支持关键词筛选、划词追加纠偏与确认清空）
  await surface.locator("#voice-live-debug").waitFor();
  assert.equal(await page.locator("#voice-debug-trace-switch").isChecked(), true, "语音对话记录默认开启");
  await page.locator("#voice-live-debug").getByText("帮我切椴木书签").waitFor();
  await page.locator("#voice-live-debug").getByText("屏幕已播：").waitFor();
  await page.locator("#voice-chat-log-search").fill("不存在的关键词");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByText(/没有找到包含/).waitFor();
  await page.locator("#voice-chat-log-search").fill("");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByRole("button", { name: "纠偏此句" }).click();
  await page.locator("#voice-debug-right-word").fill("帮我切东北椴木书签");
  await page.locator("#voice-debug-add-correction").click();
  await page.locator("#voice-live-debug").getByText(/已添加同音纠偏/).waitFor();
  assert.ok(state.builtin.local.settings.custom_asr_corrections.includes("帮我切段木书签=帮我切东北椴木书签"));
  // 8b-2. n151：对话记录标记“这轮有问题”自动进回归集、状态卡联动更新、取消标记默认保留回归集
  // n213：标记表单收在“高级：标记问题”里，默认不出现在每条记录上
  assert.equal(await page.locator('#voice-live-debug button[data-action="mark-issue"]').count(), 0, "默认不显示“这轮有问题”按钮");
  await page.locator("#voice-live-debug #voice-trace-advanced > summary").click();
  await page.locator('#voice-live-debug button[data-action="mark-issue"]').first().click();
  // n152：问题类型不预选，未选类型时不能保存（此前默认“识别错了”，只写备注会被错记）
  assert.equal(await page.locator('#voice-live-debug [data-issue-types] button[aria-pressed="true"]').count(), 0, "问题类型不预选");
  assert.ok(await page.locator('#voice-live-debug button[data-action="save-issue"]').isDisabled(), "未选类型时保存置灰");
  await page.locator("#voice-live-debug [data-issue-type-hint]").waitFor();
  await page.locator("#voice-live-debug [data-issue-editor]").getByRole("button", { name: "回答或动作不对" }).click();
  await page.locator('#voice-live-debug [data-issue-editor] input[aria-label="期望说明"]').fill("应先询问材料厚度");
  await page.locator('#voice-live-debug [data-issue-editor] input[aria-label="应调用的工具名"]').fill("laser_workflow_tool");
  await page.locator('#voice-live-debug button[data-action="save-issue"]').click();
  await page.locator("#voice-live-debug").getByText(/问题：回答或动作不对 · 已入回归集/).waitFor();
  assert.equal(state.builtin.regression.total_cases, 1, "标记后自动收入本机回归集");
  await page.locator('#voice-live-debug button[data-action="unmark-issue"]').first().click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "保留在回归集" }).click();
  await page.locator("#voice-live-debug").getByText(/回归集用例已保留/).waitFor();
  assert.equal(state.builtin.regression.total_cases, 1, "选择保留在回归集时计数不变");
  // n152 / n153：不选类型只写原话也能保存——“小智不出声”自动归到「没出声 / 没回应」并要求应答
  const editor = page.locator("#voice-live-debug [data-issue-editor]");
  const shouldReplySel = page.locator('#voice-live-debug [data-issue-editor] select[aria-label="这句是否应该回答"]');
  const latencyInput = page.locator('#voice-live-debug [data-issue-editor] input[aria-label="时延上限毫秒"]');
  await page.locator('#voice-live-debug button[data-action="mark-issue"]').first().click();
  await editor.locator('input[aria-label="期望说明"]').fill("小智不出声");
  assert.equal(await editor.getByRole("button", { name: "没出声 / 没回应" }).getAttribute("aria-pressed"), "true", "按原话自动归类");
  assert.equal(await shouldReplySel.inputValue(), "true", "没出声自动要求应答");
  assert.match(await page.locator("#voice-live-debug [data-issue-type-hint]").innerText(), /已按你的描述自动选了「没出声 \/ 没回应」/);
  // 手动换类型：撤回上一类型自动填的期望，再按新类型补默认
  await editor.getByRole("button", { name: "反应太慢" }).click();
  assert.equal(await shouldReplySel.inputValue(), "", "换类型撤回自动应答");
  assert.equal(await latencyInput.inputValue(), "3000", "反应太慢自动填时延上限");
  await editor.getByRole("button", { name: "没出声 / 没回应" }).click();
  assert.equal(await latencyInput.inputValue(), "", "换回没出声撤回自动时延");
  assert.equal(await shouldReplySel.inputValue(), "true");
  await page.locator('#voice-live-debug button[data-action="save-issue"]').click();
  await page.locator("#voice-live-debug").getByText(/问题：没出声 \/ 没回应 · 已入回归集/).waitFor();
  const markCalls = () => calls.filter((c) => c.command === "voice_asr_corpus_manage" && c.args?.input?.action === "trace_mark_issue");
  const noReplyCall = markCalls().at(-1);
  assert.equal(noReplyCall.args.input.issue_type, "no_reply");
  assert.equal(noReplyCall.args.input.should_reply, true);
  assert.equal(noReplyCall.args.input.note, "小智不出声");
  // 对不上预设的原话记为“其他”，标签直接显示原话摘要
  await page.locator('#voice-live-debug button[data-action="unmark-issue"]').first().click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "保留在回归集" }).click();
  await page.locator("#voice-live-debug").getByText(/回归集用例已保留/).waitFor();
  await page.locator('#voice-live-debug button[data-action="mark-issue"]').first().click();
  await editor.locator('input[aria-label="期望说明"]').fill("材料库名字显示乱码");
  assert.equal(await editor.locator('[data-issue-types] button[aria-pressed="true"]').count(), 0);
  assert.match(await page.locator("#voice-live-debug [data-issue-type-hint]").innerText(), /将记为「其他」/);
  await page.locator('#voice-live-debug button[data-action="save-issue"]').click();
  await page.locator("#voice-live-debug").getByText(/问题：其他 · 材料库名字显示乱码 · 已入回归集/).waitFor();
  assert.equal(markCalls().at(-1).args.input.issue_type, "other");
  // 收起“高级：标记问题”只是藏起来：正在写的草稿保留，再展开还在（此前收起会悄悄丢掉）
  await page.locator('#voice-live-debug button[data-action="unmark-issue"]').first().click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "保留在回归集" }).click();
  await page.locator("#voice-live-debug").getByText(/回归集用例已保留/).waitFor();
  await page.locator('#voice-live-debug button[data-action="mark-issue"]').first().click();
  await editor.locator('input[aria-label="期望说明"]').fill("草稿：收起再展开不能丢");
  await page.locator("#voice-live-debug #voice-trace-advanced > summary").click();
  await editor.waitFor({ state: "detached" });
  assert.equal(await page.locator('#voice-live-debug button[data-action="mark-issue"]').count(), 0, "收起后不显示标记按钮");
  await page.locator("#voice-live-debug #voice-trace-advanced > summary").click();
  await editor.waitFor();
  assert.equal(await editor.locator('input[aria-label="期望说明"]').inputValue(), "草稿：收起再展开不能丢", "草稿内容还在");
  await editor.getByRole("button", { name: /^取消$/ }).click();
  await editor.waitFor({ state: "detached" });
  // 跳到 AI 中心核对问题回归集状态卡同步显示已保留的回归用例数，再返回语音中心继续
  await openAdvanced();
  await page.locator("#ai-center-page").waitFor();
  await page.locator("#voice-group-ai-testing > [data-voice-group-header]").filter({ hasText: /小智语音联调/ }).waitFor();
  await page.locator("#voice-ai-bench-item-regression").waitFor();
  assert.match(await page.locator("#voice-ai-bench-item-regression").innerText(), /共 1 条 · 尚未回放/);
  await openVoice();
  await page.locator("#voice-mode-card").waitFor();
  await visit("chat", "记忆和隐私", "查看对话记录");
  await surface.locator("#voice-live-debug").waitFor();
  // 8b-3. n213：对话记录永久保存、保留时长、统计行、单条删除可撤销、缩短保留前确认并可先导出、导出 JSON / Markdown、清空二次确认
  const chatLogOldRow = (id, at_ms, text) => ({ id, at_ms, date: "2026-11-10", has_audio: false, device_id: "aa:bb:cc:11:22:33", session_id: `s-old-${id}`, turn: 1, at: Math.floor(at_ms / 1000), raw_asr: text, corrected_asr: text, tools: [], reply: "旧回复。", spoken: "旧回复。", outcome: "done" });
  state.builtin.debug_traces.push(chatLogOldRow(11, 1_789_000_000_000, "很久以前的一句"), chatLogOldRow(12, 1_788_000_000_000, "更早的一句"));
  await page.locator("#voice-debug-trace-switch").uncheck();
  await page.locator("#voice-debug-trace-switch").check();
  await page.locator("#voice-live-debug").getByText("很久以前的一句").waitFor();
  await page.clock.fastForward(30_100);
  await page.locator("#voice-chat-log-stats").getByText(/共 3 条 · 占 .+ · 最早 20\d\d-\d\d-\d\d/).waitFor();
  assert.equal(await page.locator("#voice-chat-log-retention").inputValue(), "0", "保留时长默认永久");
  assert.deepEqual(await page.locator("#voice-chat-log-retention option").allInnerTexts(), ["永久", "1 年", "90 天", "30 天"]);
  assert.equal(await page.locator("#voice-live-debug").getByText(/本机最多保留最近 500 条/).count(), 0, "不再有 500 条上限的说法");
  assert.ok(calls.some((c) => c.command === "voice_asr_corpus_manage" && c.args?.input?.action === "chat_log_list"), "列表由后端分页读取");
  // 单条删除：先隐藏并显示“已删除 · 撤销”，5 秒后才调用删除接口；撤销的不调用
  const deleteCalls = () => calls.filter((c) => c.args?.input?.action === "chat_log_delete");
  await page.locator('#voice-live-debug [data-chat-trace-card] button[data-action="delete-trace"]').nth(0).click();
  await page.locator("#voice-live-debug [data-undo-for]").getByRole("button", { name: "撤销" }).click();
  assert.equal(await page.locator("#voice-live-debug [data-chat-trace-card]").count(), 3, "撤销后这条回到列表");
  await page.locator('#voice-live-debug [data-chat-trace-card] button[data-action="delete-trace"]').nth(1).click();
  await page.locator("#voice-live-debug [data-undo-for]").getByText(/已删除第 1 轮“很久以前的一句”/).waitFor();
  assert.equal(await page.locator("#voice-live-debug [data-chat-trace-card]").count(), 2, "删除先隐藏");
  assert.equal(deleteCalls().length, 0, "5 秒内还没有调用删除接口");
  await page.clock.fastForward(4_500);
  await flushUi();
  assert.equal(deleteCalls().length, 0, "未满 5 秒撤销窗口前仍不调用删除接口");
  await page.clock.fastForward(600);
  await waitUntil(() => deleteCalls().length > 0);
  assert.deepEqual(deleteCalls().map((c) => c.args.input.id), [11], "只提交没撤销的那一条");
  assert.equal(state.builtin.debug_traces.length, 2);
  // 缩短保留时长：先写明条数与大小，可先导出；取消不保存
  state.mockWouldDelete = { 30: { retention_days: 30, count: 1, approx_bytes: 2048, trace_days: 1, trace_bytes: 2 * 1024 * 1024 } };
  const retention = page.locator("#voice-chat-log-retention");
  await retention.selectOption("30");
  const appDialog = page.getByTestId("app-dialog");
  await appDialog.getByText(/只保留 30 天，将立即删除 1 条对话记录（约 2\.0 KB）和\s?1 天的过程记录与录音（约 2\.0 MB），删除后不能恢复/).waitFor();
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "先导出", null, { timeout: 3000 });
  await appDialog.getByText(/导出只含对话文字，录音与过程记录不在导出文件里/).waitFor();
  await appDialog.getByRole("button", { name: "先导出" }).click();
  // 桌面端导出交给后端：页面只传格式与搜索条件，不传路径与内容，也不再弹“导出完成”框
  await appDialog.getByText(/已导出对话文字。现在按“30 天”删除旧记录并保存吗/).waitFor();
  assert.deepEqual(chatLogExportRequests.at(-1), { format: "json", query: "", device_ids: [] }, "先导出的是全部记录");
  assert.equal(exportedFiles.length, 0, "不再经 save_export_file 把整份内容搬过 IPC");
  await appDialog.getByText(/这 1 天的录音删除后不能恢复/).waitFor();
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "取消", null, { timeout: 3000 });
  await appDialog.locator('[data-dialog-action="cancel"]').click();
  assert.equal(calls.some((c) => c.command === "voice_local_save" && "chat_log_retention_days" in (c.args?.settings || {})), false, "取消不保存");
  await page.waitForFunction(() => document.querySelector("#voice-chat-log-retention")?.value === "0");
  // 确认删除：带确认标记保存，旧记录立即消失
  await retention.selectOption("30");
  await appDialog.getByRole("button", { name: "删除 1 条并保存" }).click();
  await page.locator("#voice-live-debug").getByText(/已改为只保留最近 30 天，旧记录已删除/).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { chat_log_retention_days: 30, chat_log_retention_confirmed: true });
  assert.equal(await page.locator("#voice-live-debug").getByText("更早的一句").count(), 0);
  assert.equal(await retention.inputValue(), "30");
  // 放宽（改回永久）不删东西，不弹确认
  await retention.selectOption("0");
  await page.locator("#voice-live-debug").getByText(/已改为永久保存/).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { chat_log_retention_days: 0, chat_log_retention_confirmed: false });
  // 只有录音与过程记录要删（没有对话文字）：导出里没有它们，不给“先导出”，文案也不暗示导出能留底
  state.mockWouldDelete = { 90: { retention_days: 90, count: 0, approx_bytes: 0, trace_days: 2, trace_bytes: 4 * 1024 * 1024 } };
  await retention.selectOption("90");
  await appDialog.getByText(/将立即删除 2 天的过程记录与录音（约 4\.0 MB）/).waitFor();
  await appDialog.getByText(/没有对话文字可导出/).waitFor();
  assert.equal(await appDialog.getByRole("button", { name: "先导出" }).count(), 0, "只删录音时不提供先导出");
  assert.equal(await appDialog.getByRole("button", { name: "删除旧录音并保存" }).count(), 1);
  // 回车：点一下说明文字（焦点掉出按钮）再按回车，不能确认删除
  await appDialog.getByText(/没有对话文字可导出/).click();
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "取消", null, { timeout: 3000 });
  assert.equal(await appDialog.count(), 1, "危险确认框里点了文字再按回车，弹窗还在");
  assert.equal(calls.some((c) => c.command === "voice_local_save" && c.args?.settings?.chat_log_retention_days === 90), false, "没有被回车确认");
  await appDialog.locator('[data-dialog-action="cancel"]').click();
  await page.waitForFunction(() => document.querySelector("#voice-chat-log-retention")?.value === "0");
  state.mockWouldDelete = {};
  // 导出 Markdown 与按搜索导出 JSON
  chatLogExportRequests.length = 0;
  await page.locator("#voice-chat-log-export-md").click();
  await page.locator("#voice-live-debug").getByText(/已导出 1 条对话记录，文件名 moss-chat-log-20261205-090000\.md/).waitFor();
  assert.deepEqual(chatLogExportRequests[0], { format: "markdown", query: "", device_ids: [] });
  await page.locator("#voice-chat-log-search").fill("椴木");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByText(/找到 1 条/).waitFor();
  await page.locator("#voice-chat-log-export-json").click();
  await page.locator("#voice-live-debug").getByText(/已导出 1 条对话记录（当前搜索结果），文件名 moss-chat-log-20261205-090000\.json/).waitFor();
  assert.equal(chatLogExportRequests[1].format, "json");
  assert.equal(chatLogExportRequests[1].query, "椴木", "导出的是当前搜索结果");
  assert.equal(exportedFiles.length, 0);
  // 在“另存为”框里取消：不提示已导出
  state.mockExportCancel = true;
  await page.locator("#voice-chat-log-export-json").click();
  await page.waitForFunction(() => !document.querySelector("#voice-chat-log-export-json")?.disabled);
  assert.equal(chatLogExportRequests.length, 3);
  assert.equal(await page.locator("#voice-live-debug").getByText(/已导出 1 条对话记录（当前搜索结果），文件名/).count(), 0, "取消后不再显示已导出");
  state.mockExportCancel = false;
  await page.locator("#voice-chat-log-search").fill("");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug [data-chat-trace-card]").first().waitFor();
  // 清空：二次确认写明条数与“不删过程记录与录音”，默认焦点在取消
  await page.locator("#voice-debug-trace-clear").click();
  await appDialog.getByText(/将删除本机全部 1 条对话记录，不能恢复/).waitFor();
  await appDialog.getByText(/不会删除过程记录与录音/).waitFor();
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "取消", null, { timeout: 3000 });
  assert.equal(await appDialog.getByRole("button", { name: "清空 1 条记录" }).count(), 1, "按钮写明具体动作与数量");
  await appDialog.locator('[data-dialog-action="cancel"]').click();
  assert.equal(calls.some((c) => c.command === "voice_local_save" && c.args?.settings?.clear_debug_traces), false, "取消不清空");
  // 低磁盘提示与单独清空过程记录与录音
  state.builtin.process_trace_low_disk = true;
  state.mockTraceBytes = 3 * 1024 * 1024;
  await page.locator("#voice-process-trace-switch").uncheck();
  await page.locator("#voice-process-trace-switch").check();
  await page.locator("#voice-trace-low-disk").getByText("磁盘剩余不足 5 GB，已暂停保存录音").waitFor();
  await page.locator("#voice-trace-clear").click();
  await appDialog.getByText(/将删除 2 天的过程记录与录音（约 3\.0 MB）.*对话文字记录不受影响/s).waitFor();
  await appDialog.getByRole("button", { name: "清空过程记录与录音" }).click();
  await page.locator("#voice-live-debug").getByText(/已清空过程记录与录音/).waitFor();
  assert.ok(calls.some((c) => c.args?.input?.action === "chat_log_clear_process_trace"));
  assert.equal(await page.locator("#voice-trace-clear").count(), 0, "清空后按钮消失");
  state.builtin.process_trace_low_disk = false;
  await page.locator("#voice-debug-trace-switch").uncheck();
  assert.equal(state.builtin.debug_enabled, false, "关闭开关暂停记录新对话");
  assert.equal(state.builtin.debug_traces.length, 1, "关闭开关不误删已落盘历史记录");
  // n158 / n173：本应出声（audio_expected === true）但 0 帧播出（spoken 为空）时标出「实际播报：未播出声音」；
  // 静音待机（audio_expected: false）与缺该字段的旧记录不误标
  state.builtin.debug_traces = [
    {
      ...state.builtin.debug_traces[0],
      spoken: "",
      outcome: "tts_failed",
      audio_expected: true,
    },
    {
      id: 2,
      at_ms: 1_790_000_090_000,
      date: "2026-11-29",
      has_audio: false,
      device_id: "aa:bb:cc:11:22:33",
      session_id: "s-silent",
      turn: 1,
      at: 1_790_000_090,
      raw_asr: "待机文字测试",
      corrected_asr: "待机文字测试",
      tools: [],
      reply: "好的，已记录。",
      spoken: "",
      outcome: "done",
      simulated: true,
      audio_expected: false,
    },
    {
      id: 3,
      at_ms: 1_788_000_000_000,
      date: "2026-11-10",
      has_audio: false,
      device_id: "aa:bb:cc:11:22:33",
      session_id: "s-legacy",
      turn: 1,
      at: 1_788_000_000,
      raw_asr: "旧问题",
      corrected_asr: "旧问题",
      tools: [],
      reply: "旧记录未存 spoken",
      spoken: "",
      outcome: "done",
    },
  ];
  await page.locator("#voice-debug-trace-switch").check();
  await page.locator("#voice-live-debug").getByText("合成失败未出声").waitFor();
  await page.locator("#voice-live-debug [data-unspoken-warning]").getByText("未播出声音").waitFor();
  assert.equal(await page.locator("#voice-live-debug [data-unspoken-warning]").count(), 1, "仅本应出声轮次标出未播出声音，静音待机与旧记录不误标");
  // n174：事件记录与对话记录超过 30 条时默认先渲染 30 条，按需展开 50 条或全部
  const savedEvents = structuredClone(state.builtin.events);
  const savedTraces = structuredClone(state.builtin.debug_traces);
  state.builtin.events = Array.from({ length: 95 }, (_, idx) => ({
    at: 1_790_001_000 - idx,
    level: "info",
    source: "xiaozhi",
    category: "session",
    message: `分页测试事件 #${idx + 1}`,
  }));
  state.builtin.debug_traces = Array.from({ length: 95 }, (_, idx) => ({
    id: 1000 + idx,
    at_ms: (1_790_001_000 - idx) * 1000,
    date: "2026-11-30",
    has_audio: false,
    device_id: "aa:bb:cc:11:22:33",
    session_id: `s-page-${idx + 1}`,
    turn: 1,
    at: 1_790_001_000 - idx,
    raw_asr: `分页测试对话 #${idx + 1}`,
    corrected_asr: `分页测试对话 #${idx + 1}`,
    tools: [],
    reply: "收到。",
    spoken: "收到。",
    outcome: "done",
    audio_expected: true,
  }));
  await page.locator("#voice-debug-trace-switch").uncheck();
  await page.locator("#voice-debug-trace-switch").check();
  await visit("events", "最近发生了什么");
  await page.locator("#voice-events-show-more").waitFor();
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 30, "事件超过 30 条时首屏先渲染 30 条");
  await page.locator("#voice-events-show-more").click();
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 80, "点再显示每次多展开 50 条事件");
  await page.locator("#voice-events-show-more").click();
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 95, "继续展开可查看全部事件");
  assert.equal(await page.locator("#voice-events-show-more").count(), 0, "全部展开后隐藏加载更多栏");
  await visit("chat", "记忆和隐私", "查看对话记录");
  // 整批换数据（测试专用）：用一次搜索与清空让列表从后端第一页重新读取
  await page.locator("#voice-chat-log-search").fill("分页测试");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByText("找到 30+ 条").waitFor();
  await page.locator("#voice-chat-log-search").fill("");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByText(/找到 \d+\+? 条/).waitFor({ state: "detached" });
  await page.waitForFunction(() => document.querySelectorAll("#voice-live-debug [data-chat-trace-card]").length === 30, null, { timeout: 5000 });
  assert.equal(await page.locator("#voice-live-debug [data-chat-trace-card]").count(), 30, "对话记录超过 30 条时首屏先渲染 30 条");
  await page.locator("#voice-traces-show-more").click();
  await page.waitForFunction((n) => document.querySelectorAll("#voice-live-debug [data-chat-trace-card]").length === n, 80, { timeout: 5000 });
  await page.locator("#voice-traces-show-more").click();
  await page.waitForFunction((n) => document.querySelectorAll("#voice-live-debug [data-chat-trace-card]").length === n, 95, { timeout: 5000 });
  state.builtin.events = savedEvents;
  state.builtin.debug_traces = savedTraces;
  await page.locator("#voice-debug-trace-switch").uncheck();
  await page.locator("#voice-debug-trace-switch").check();

  await visit("help", "没反应");
  assert.ok(await page.locator("#voice-builtin-card").isVisible());
  assert.equal(await surface.locator("#voice-debug-inject-switch, #voice-builtin-devices, #voice-live-debug").count(), 0);
  await visit("adv", "高级");
  const mqttGroup = surface;
  assert.equal(await mqttGroup.locator("#voice-builtin-ws-port").count(), 1, "展开后可见设备连接端口");
  const mqttSwitch = page.locator("#voice-builtin-mqtt-enabled");
  await mqttSwitch.waitFor();
  assert.equal(await mqttSwitch.isChecked(), false, "常连模式默认关");
  await mqttSwitch.click();
  await page.locator("#voice-settings-save-builtinMqtt").click();
  await mqttGroup.getByText(/小智要再重启一次/).waitFor();
  assert.deepEqual(last("voice_save_settings").args.settings, { builtin_mqtt_enabled: true, builtin_mqtt_port: 1883, builtin_udp_port: 8888 });
  await visit("help", "没反应");
  // 服务页“USB 一键配网写地址”无弹窗跳转：自动切到“设备”标签、展开 USB 折叠栏、完成读取与内联两步确认写入
  assert.equal(await page.locator("#voice-devices-usb-provision").count(), 0, "已连接设备内不再重复放 USB 配网按钮");
  await page.locator("#voice-builtin-usb-provision").click();
  await page.locator("#xiaozhi-usb-card").waitFor();
  assert.equal(await page.locator('[role="dialog"], [role="alertdialog"], .modal-backdrop').count(), 0, "USB 配网卡片无模态弹窗");
  const usbTheme = await page.evaluate(() => {
    const card = document.querySelector("#xiaozhi-usb-card");
    const step1 = card?.querySelector('[data-usb-step-panel="board"]');
    const body = card?.parentElement;
    const bs = body ? getComputedStyle(body) : null;
    const innerW = body && bs ? body.clientWidth - parseFloat(bs.paddingLeft) - parseFloat(bs.paddingRight) : 0;
    return { step1Bg: step1 ? getComputedStyle(step1).backgroundColor : "", cardW: card ? Math.round(card.getBoundingClientRect().width) : 0, innerW: Math.round(innerW) };
  });
  assert.ok(usbTheme.step1Bg);
  assert.equal(await page.locator("#xiaozhi-usb-card").evaluate(el => el.scrollWidth <= el.clientWidth + 1), true);
  assert.ok(Math.abs(usbTheme.cardW - usbTheme.innerW) <= 4, `USB 配网卡片铺满分组宽度与上方卡片对齐 (${usbTheme.cardW} vs ${usbTheme.innerW})`);
  const waitUsbStep = (n) => page.locator(`#xiaozhi-usb-card[data-usb-step="${n}"]`).waitFor();
  await page.waitForFunction(() => document.querySelector("#xiaozhi-usb-port-select")?.value === "/dev/cu.usbmodem14201");
  await page.locator("#xiaozhi-usb-inspect").click();
  await waitUsbStep(1);
  await page.locator('#xiaozhi-usb-card [data-usb-board-chip]').getByText("esp32s3").waitFor();
  await page.locator("#xiaozhi-usb-card").getByText("HomeNet").waitFor();
  await page.locator("#xiaozhi-usb-next-write").click();
  await waitUsbStep(2);
  const staleOta = page.locator("#xiaozhi-ota-stale");
  await staleOta.getByText("http://192.0.2.99:8003/xiaozhi/ota/").waitFor();
  assert.equal(await page.locator('#xiaozhi-usb-card [data-usb-ota-preview] code').innerText(), "http://192.0.2.99:8003/xiaozhi/ota/", "默认保留板子原来的地址");
  await staleOta.getByRole("button", { name: "换成 MOSS 当前地址" }).click();
  await staleOta.waitFor({ state: "detached" });
  assert.equal(await page.locator('#xiaozhi-usb-card [data-usb-ota-preview] code').innerText(), state.builtin.ota_url);
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#xiaozhi-usb-card").scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-usb-inline-inspected.png") });
  }
  await page.locator("#xiaozhi-usb-step-1").click();
  await waitUsbStep(1);
  await page.getByRole("button", { name: "删除 HomeNet" }).click();
  await page.locator("#xiaozhi-usb-card").getByRole("button", { name: "恢复读取前顺序" }).waitFor();
  await page.locator("#xiaozhi-usb-port-select").selectOption("/dev/cu.usbserial-ALT2");
  await waitUsbStep(0);
  assert.equal(await page.locator('#xiaozhi-usb-card [data-usb-board-chip]').count(), 0, "切换串口后清空旧板子芯片信息");
  assert.equal(await page.locator('#xiaozhi-usb-card [data-usb-saved-item]').count(), 0, "切换串口后清空旧板子已存 Wi-Fi 列表");
  assert.equal(await page.locator("#xiaozhi-usb-card").getByRole("button", { name: "恢复读取前顺序" }).count(), 0, "切换串口后不再显示“恢复读取前顺序”死按钮");
  await page.locator("#xiaozhi-usb-port-select").selectOption("/dev/cu.usbmodem14201");
  await page.locator("#xiaozhi-usb-inspect").click();
  await waitUsbStep(1);
  await page.locator('#xiaozhi-usb-card [data-usb-board-chip]').getByText("esp32s3").waitFor();
  await page.locator("#xiaozhi-usb-next-write").click();
  await waitUsbStep(2);
  assert.equal(await page.locator("#xiaozhi-ota-stale").count(), 0, "板子里存的就是 MOSS 当前地址时不提醒");
  await page.locator("#xiaozhi-wifi-pass").fill("old-pass");
  await page.locator("#xiaozhi-usb-step-1").click();
  await waitUsbStep(1);
  const clientOs = await page.evaluate(() => (/Mac/i.test(navigator.userAgentData?.platform || navigator.platform || "") ? "macos" : /Win/i.test(navigator.userAgentData?.platform || navigator.platform || "") ? "windows" : "other"));
  await page.locator("#xiaozhi-wifi-use-current").click();
  if (clientOs === "macos" || clientOs === "windows") {
    const permDialog = page.locator('[data-testid="app-dialog"]');
    await permDialog.getByText("需要定位权限才能读取 Wi-Fi 名称").waitFor();
    await permDialog.getByText(/MOSS 不读取、不保存位置/).waitFor();
    await permDialog.getByRole("button", { name: "手动输入" }).click();
    await permDialog.waitFor({ state: "detached" });
    await page.waitForFunction(() => document.activeElement?.id === "xiaozhi-wifi-ssid");
    await page.locator("#xiaozhi-wifi-notice").getByText(/已改为手动输入/).waitFor();
    assert.deepEqual(state.wifiSettingsOpened, [], "选手动输入不打开系统设置");
    await page.locator("#xiaozhi-wifi-open-settings").click();
    await page.locator("#xiaozhi-wifi-notice").getByText(/已打开系统设置.*切回 MOSS，会自动重新检查/).waitFor();
    assert.deepEqual(state.wifiSettingsOpened, ["location"], "后来改主意可以从提示里去系统设置打开定位权限页");
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  } else {
    await page.waitForFunction(() => document.activeElement?.id === "xiaozhi-wifi-ssid");
    state.wifiPermission = "granted";
    await page.locator("#xiaozhi-wifi-recheck").click();
  }
  await page.locator("#xiaozhi-wifi-notice").getByText(/已填入电脑当前连接的“OfficeNet”.*这块板子（esp32s3）只支持 2\.4 GHz/).waitFor();
  assert.equal(await page.locator("#xiaozhi-wifi-ssid").inputValue(), "OfficeNet");
  await page.locator("#xiaozhi-wifi-scan").click();
  const scanList = page.locator("#xiaozhi-wifi-scan-list");
  await scanList.waitFor();
  assert.deepEqual(await scanList.locator("[data-usb-scan-ssid]").allInnerTexts(), ["CafeFree", "StudioNet", "StrictWpa3"], "只列板子能连的网络，按 2.4G 信号排序");
  await scanList.locator("#xiaozhi-wifi-scan-filter").getByText("按板子 esp32s3 只显示 2.4 GHz，已隐藏 1 个板子连不上的网络").waitFor();
  const wpa3Row = scanList.getByRole("button", { name: /StrictWpa3/ });
  await wpa3Row.getByText("仅 WPA3").waitFor();
  await wpa3Row.click();
  await page.locator("#xiaozhi-wifi-notice").getByText(/仅 WPA3.*WPA2/).waitFor();
  const studio = scanList.getByRole("button", { name: /StudioNet/ });
  assert.equal(await studio.getByText("5 GHz").count(), 0, "2.4G 芯片不显示 5 GHz 标签");
  await studio.getByText("信号 35%").waitFor();
  await studio.click();
  assert.equal(await page.locator("#xiaozhi-wifi-ssid").inputValue(), "StudioNet");
  await page.locator("#xiaozhi-wifi-notice").getByText(/已选“StudioNet”，请填写它的密码/).waitFor();
  await scanList.locator("#xiaozhi-wifi-rescan").click();
  await page.waitForFunction(() => document.querySelector("#xiaozhi-wifi-rescan")?.textContent.includes("重新扫描"));
  assert.equal(await scanList.locator("[data-usb-scan-item]").count(), 3);
  assert.equal(calls.filter((c) => c.command === "voice_usb_provision" && c.args?.input?.action === "wifi_scan").length, 2, "重新扫描再查询一次");
  assert.equal(calls.filter((c) => c.command === "voice_usb_provision" && String(c.args?.input?.action).startsWith("wifi_")).length, 4, "每次点击 / 切回重查各只查询一次本机 Wi-Fi");
  await page.locator("#xiaozhi-usb-next-write").click();
  await waitUsbStep(2);
  assert.equal(await page.locator("#xiaozhi-wifi-pass").inputValue(), "", "换了网络名就清掉之前填的密码");
  await page.locator("#xiaozhi-tab-advanced-toggle").click();
  await page.locator("#xiaozhi-ota-quick-fills").getByRole("button", { name: "填入 192.0.2.10（首选）" }).waitFor();
  await page.locator("#xiaozhi-ota-quick-fills").getByRole("button", { name: "填入 192.0.2.20" }).click();
  assert.equal(await page.locator("#xiaozhi-ota-url").inputValue(), "http://192.0.2.20:8003/xiaozhi/ota/");
  await page.locator("#xiaozhi-ota-quick-fills").getByRole("button", { name: "填入 192.0.2.10（首选）" }).click();
  await page.locator("#xiaozhi-wifi-pass").fill("pass-1234");
  const writeCountBefore = calls.filter((c) => c.command === "voice_usb_provision" && c.args?.input?.action === "write").length;
  await page.locator("#xiaozhi-usb-write-wifi").click();
  await page.locator("#xiaozhi-usb-confirm-box").waitFor();
  assert.equal(await page.locator('[role="dialog"], [role="alertdialog"], .modal-backdrop').count(), 0, "写入确认走卡片内联确认条，不弹框");
  assert.equal(calls.filter((c) => c.command === "voice_usb_provision" && c.args?.input?.action === "write").length, writeCountBefore, "展开内联确认前未直接写 Flash");
  await page.locator("#xiaozhi-usb-cancel-write").click();
  assert.equal(await page.locator("#xiaozhi-usb-confirm-box").count(), 0, "点击内联取消按钮可撤回待确认状态");
  await page.locator("#xiaozhi-usb-write-wifi").click();
  await page.locator("#xiaozhi-usb-confirm-box").waitFor();
  await page.locator("#xiaozhi-wifi-pass").fill("pass-12345");
  assert.equal(await page.locator("#xiaozhi-usb-confirm-box").count(), 0, "修改表单字段自动撤销待确认状态");
  await page.locator("#xiaozhi-usb-step-1").click();
  await page.locator("#xiaozhi-wifi-ssid").fill("StudioNet5G");
  await page.locator("#xiaozhi-usb-next-write").click();
  await page.locator("#xiaozhi-wifi-pass").fill("pass-1234");
  await page.locator("#xiaozhi-usb-write-wifi").click();
  await page.locator("#xiaozhi-usb-confirm-write").click();
  await waitUsbStep(3);
  await page.locator('#xiaozhi-usb-card [role="status"]').getByText(/已写入 NVS 并回读校验无误，小智板子正在重启/).waitFor();
  await page.locator("#xiaozhi-usb-service-stopped").waitFor();
  await page.locator("#xiaozhi-usb-checkin[data-phase=service_stopped]").waitFor();
  await page.locator("#xiaozhi-usb-start-service").click();
  await page.locator("#xiaozhi-usb-service-stopped").waitFor({ state: "detached" });
  await page.locator("#xiaozhi-usb-checkin[data-phase=waiting]").waitFor();
  await back();
  await page.getByTestId("app-dialog").getByText(/正在等这台小智报到/).waitFor();
  await page.getByTestId("app-dialog").locator('[data-dialog-action="confirm"]').click();
  await onPage("usb");
  state.builtin.sessions.push({ session_id: "s-usb-new", device_id: "dc:da:0c:11:22:33", ip: "192.0.2.88", protocol_version: 1, connected_at: 1_790_000_200, state: "idle" });
  await page.clock.fastForward(4_100);
  await page.locator("#xiaozhi-usb-checkin[data-phase=online]").waitFor({ timeout: 6000 });
  state.builtin.sessions = state.builtin.sessions.filter((s) => s.session_id !== "s-usb-new");
  state.builtin.running = false;
  const writeArgs = last("voice_usb_provision").args.input;
  assert.deepEqual([writeArgs.action, writeArgs.confirmed, writeArgs.expected_mac, writeArgs.patch.new_wifi.ssid], ["write", true, "dc:da:0c:11:22:33", "StudioNet5G"]);
  assert.equal(await page.locator('[role="dialog"], [role="alertdialog"], .modal-backdrop').count(), 0, "整个 USB 配网写入过程零弹窗");
  await page.locator("#xiaozhi-usb-step-1").click();
  await waitUsbStep(1);
  await page.locator("#xiaozhi-wifi-use-last").click();
  assert.equal(await page.locator("#xiaozhi-wifi-ssid").inputValue(), "StudioNet5G");
  await page.locator("#xiaozhi-usb-next-write").click();
  assert.equal(await page.locator("#xiaozhi-wifi-pass").inputValue(), "pass-1234", "复用上次成功写入的 Wi-Fi 与密码");
  await page.locator("#xiaozhi-usb-step-1").click();
  await page.locator("#xiaozhi-wifi-ssid").fill("");
  await page.locator("#xiaozhi-wifi-clear-last").click();
  assert.equal(await page.locator("#xiaozhi-wifi-use-last").count(), 0, "清除记忆后不再显示复用按钮");

  await back();
  await confirmDialog("放弃并离开");
  await onPage("start");
  state.builtin.local.settings.auto_allow_devices = false;
  await pollOnce();
  await visit("hw", "小智硬件");
  const askFirst = page.locator("#voice-ask-before-allow");
  assert.equal(await askFirst.isChecked(), true);
  const writesBefore = calls.filter(c => c.command === "voice_local_save").length;
  await askFirst.click();
  await cancel();
  assert.equal(calls.filter(c => c.command === "voice_local_save").length, writesBefore);
  await askFirst.click();
  await confirmDialog("开启自动允许");
  await page.locator('#voice-ask-before-allow[aria-checked=false]').waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { auto_allow_devices: true });
  await askFirst.click();
  await page.locator('#voice-ask-before-allow[aria-checked=true]').waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { auto_allow_devices: false });
  const openDevice = () => visit("hw/one", "小智硬件", "立创实战派小智");
  await openDevice();
  await row("撤销允许").click();
  await cancel();
  await row("移除设备").click();
  await cancel();
  assert.equal(calls.filter(c => ["voice_device_set_status", "voice_device_remove"].includes(c.command)).length, 0);
  const ctrlBox = surface;
  await row("硬件与协议详情").click();
  await ctrlBox.getByText("320×240 彩屏").waitFor();
  await ctrlBox.getByRole("button", { name: "静音" }).click();
  await ctrlBox.getByText(/已静音/).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "set_volume", value: { volume: 0 } });
  await ctrlBox.getByLabel("设备音量").focus();
  await page.keyboard.press("ArrowRight");
  await ctrlBox.getByText("设备音量已设为 5%", { exact: true }).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "set_volume", value: { volume: 5 } }, "扬声器音量在快捷控制里调，仍走 set_volume");
  assert.equal(await page.locator('[id^="voice-volume-"]').count(), 0, "n69：不再另有一份“MOSS 说话音量”滑块");
  await ctrlBox.getByRole("switch", { name: "长按说话" }).click();
  await ctrlBox.getByText(/长按说话/).first().waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "set_talk_mode", value: { mode: "press_to_talk" } });
  await ctrlBox.getByRole("button", { name: /把雕刻预览推到小智/ }).click();
  await ctrlBox.getByText(/已将.*预览.*推送到小智/).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "push_preview" });
  // n247：整体测试标记到期或刷新失败后，设备行立刻改说待确认，绝不再说「已锁定」；结束按钮仍在
  {
    const deviceId = "aa:bb:cc:11:22:33";
    const badge = page.locator(`[id="voice-device-bench-badge-${deviceId}"]`);
    const plainSessions = state.builtin.sessions;
    const readBuiltin = handlers.voice_builtin_status;
    const benchEnd = Math.floor((await page.evaluate(() => Date.now())) / 1000) + 60;
    state.builtin.sessions = plainSessions.map((s) => (s.device_id === deviceId ? { ...s, bench_window: { active: true, max_minutes: 30, expires_at: benchEnd } } : s));
    await pollOnce();
    await badge.filter({ hasText: LOCKED }).waitFor();
    handlers.voice_builtin_status = () => { throw new Error("模拟刷新失败"); };
    await pollOnce();
    await badge.filter({ hasText: "测试状态待确认（物理动作可能已恢复）" }).waitFor();
    assert.doesNotMatch(await badge.innerText(), /已锁定/, "刷新失败时不再宣称锁定");
    assert.ok(await page.locator(`[id="voice-device-bench-stop-${deviceId}"]`).isVisible(), "待确认时仍可手动结束测试");
    handlers.voice_builtin_status = readBuiltin;
    await pollOnce();
    await badge.filter({ hasText: LOCKED }).waitFor();
    const held = [];
    handlers.voice_builtin_status = () => new Promise((resolve) => held.push(resolve));
    await pollOnce();
    await page.clock.fastForward(60_000);
    await badge.filter({ hasText: "测试状态待确认（物理动作可能已恢复）" }).waitFor();
    assert.doesNotMatch(await badge.innerText(), /已锁定/, "到期后不再宣称锁定");
    state.builtin.sessions = plainSessions;
    handlers.voice_builtin_status = readBuiltin;
    for (const resolve of held) resolve(readBuiltin());
    await badge.waitFor({ state: "detached" });
    await assertStopDropsStalePoll({
      deviceId,
      stopButton: page.locator(`[id="voice-device-bench-stop-${deviceId}"]`),
      locked: badge,
    });
  }

  await visit("face", "小智硬件", "屏幕画风");
  const botCard = surface;
  await botCard.locator("[data-pose] img").first().waitFor();
  assert.equal(await botCard.locator("img").count(), 12, "展示 12 个全屏场景的缩小动图");
  await botCard.getByText("太空舱雕刻表盘").waitFor();
  assert.match(await botCard.locator('[data-pose="engrave"] img').getAttribute("src"), /#engrave-moss$/);
  await page.locator("#voice-card-style-goggle_bot").click();
  await botCard.getByText("戴护目镜雕刻").waitFor();
  assert.match(await botCard.locator('[data-pose="engrave"] img').getAttribute("src"), /#engrave-bot$/);
  await page.locator("#voice-bot-showcase-notice").getByText(/可爱像素小机器人/).waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { screen_card_style: "goggle_bot" } });
  await page.locator("#voice-push-bot-engrave").click();
  await page.locator("#voice-bot-showcase-notice").getByText(/戴护目镜雕刻/).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "push_bot_pose", value: { pose: "engrave", style: "goggle_bot" } });
  await page.locator("#voice-card-style-moss_hud").click();
  await botCard.getByText("太空舱雕刻表盘").waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "push_bot_pose", value: { pose: "engrave", style: "moss_hud" } });
  // 2026-11-09 自动保持全屏画风：默认关，开启时确认一次；没开常连模式时提示一起打开
  const autoKeep = botCard.locator("#voice-screen-pack-auto-keep");
  assert.equal(await autoKeep.isChecked(), false, "默认关");
  await autoKeep.click();
  await confirmDialog("开启并允许自动推送");
  await page.waitForFunction(() => document.querySelector("#voice-screen-pack-auto-keep")?.getAttribute("aria-checked") === "true");
  assert.deepEqual(last("voice_local_save").args, { settings: { screen_pack_auto_keep: true } });
  await botCard.getByText(/常连模式/).waitFor();
  await autoKeep.click();
  await page.waitForFunction(() => document.querySelector("#voice-screen-pack-auto-keep")?.getAttribute("aria-checked") === "false");
  assert.deepEqual(last("voice_local_save").args, { settings: { screen_pack_auto_keep: false } }, "关闭不用确认");
  assert.equal(await botCard.locator("#voice-screen-full-font-tip").count(), 0, "n111：补字库自动加载，副屏预览也不再提示");
  assert.equal(await page.locator("#voice-screen-preview-sync").count(), 0, "雕刻同步固定开启，不再给开关");
  // 全屏画风：开关与逐台一键刷入都在副屏预览（原在唤醒词卡）；没刷的彩屏小智可一键刷入（仍逐台确认），已刷的不显示按钮
  const packBox = surface;
  assert.equal(await packBox.locator("#voice-screen-pack-with-wake").isChecked(), true, "推唤醒词时同时刷入全屏画风默认开");
  const packRows = packBox.locator("[data-pack-device]");
  assert.equal(await packRows.count(), 4, "列出报了彩屏分辨率的在线设备");
  await packRows.nth(0).getByText(/还没刷全屏画风/).waitFor();
  await packRows.nth(1).getByText(/已刷全屏画风，上电就是全屏画面/).waitFor();
  assert.equal(await packBox.locator('[data-quick-pack="aa:bb:cc:44:55:66"]').count(), 0, "已刷的不再显示一键刷入");
  await packRows.nth(2).getByText(/重刷后开机待命画面才会换/).waitFor();
  assert.equal((await packBox.locator('[data-quick-pack="aa:bb:cc:77:88:99"]').innerText()).trim(), "一键重刷全屏画风", "换了画风要重刷");
  await packRows.nth(3).getByText(/底包或字库与设备当前不一致/).waitFor();
  assert.equal((await packBox.locator('[data-quick-pack="aa:bb:cc:aa:bb:cc"]').innerText()).trim(), "一键更新画风字库", "底包或字库指纹变化可一键更新");
  await packBox.locator('[data-quick-pack="aa:bb:cc:11:22:33"]').click();
  await confirmDialog("确认推送这一台");
  assert.deepEqual(last("voice_wakeword_manage").args.input, { action: "push", device_id: "aa:bb:cc:11:22:33", target: "default", confirmed: true, screen_pack: true }, "没推过自定义唤醒词时沿用“你好小智”");
  await packRows.nth(0).getByText(/已推送，等设备下载全屏画风/).waitFor();
  assert.equal(await packBox.locator('[data-quick-pack="aa:bb:cc:11:22:33"]').count(), 0, "等下载时不重复推送");
  await shot("voice-devices");

  await visit("wake", "唤醒词");
  const wakeGroup = surface;
  await wakeGroup.locator("#voice-wakeword-advanced").waitFor();
  assert.equal(await row("自己写一个").getAttribute("aria-expanded"), "false");
  await row("屏幕画风").getByText("同时刷入").waitFor();
  await row("自己写一个").click();
  assert.equal(await wakeGroup.locator("#voice-wakeword-text").inputValue(), "你好小智", "唤醒词卡在主窗口就地读取当前唤醒词");
  // 2026-11-23 改显示文字拼音自动跟随；手动改过不覆盖，可按文字重新生成
  const wakeText = wakeGroup.locator("#voice-wakeword-text");
  const wakeCommand = wakeGroup.locator("#voice-wakeword-command");
  await wakeText.fill("你好小乐");
  await page.waitForFunction(() => document.querySelector("#voice-wakeword-command")?.value === "ni hao xiao le");
  assert.equal(await wakeGroup.locator("#voice-wakeword-regenerate").count(), 0, "自动生成时不显示重新生成");
  await wakeCommand.fill("ni hao xiao yue");
  await wakeText.fill("你好小乐乐");
  assert.equal(await wakeCommand.inputValue(), "ni hao xiao yue", "手动改过的拼音不被覆盖");
  await wakeGroup.locator("#voice-wakeword-regenerate").click();
  assert.equal(await wakeCommand.inputValue(), "ni hao xiao le le");
  assert.equal((await wakeGroup.locator("#voice-wakeword-apply").innerText()).trim(), "保存并推送到小智");
  // n213 ⑤：「推送到小智」先保存，再对每台在线设备逐台确认；每台各问一次，取消只跳过这一台。
  // n161：带摄像头的设备推自定义唤醒词，确认框先说清内存代价
  const wakeCallsBefore = calls.filter((c) => c.command === "voice_wakeword_manage").length;
  await wakeGroup.locator("#voice-wakeword-apply").click();
  const camDialog = page.getByRole("alertdialog").filter({ hasText: "这台带摄像头" });
  await camDialog.getByText(/多占约 2\.5 MB 内存，可能拍不了照/).waitFor();
  assert.deepEqual(calls.filter((c) => c.command === "voice_wakeword_manage").slice(wakeCallsBefore).map((c) => c.args.input.action), ["save"], "先保存，确认前不推送");
  assert.deepEqual(last("voice_wakeword_manage").args.input, { action: "save", text: "你好小乐乐", command: "ni hao xiao le le", threshold: 0.2 });
  await camDialog.locator('[data-dialog-action="cancel"]').click();
  await camDialog.waitFor({ state: "detached" });
  // 第 2 台（书房小智）确认，第 3、4 台取消；每台一个独立确认框
  const answerPush = async (deviceName, confirm) => {
    const dialog = page.getByRole("alertdialog").filter({ hasText: deviceName }).filter({ has: page.getByRole("button", { name: "确认推送这一台", exact: true }) });
    await dialog.waitFor();
    const id = await dialog.getAttribute("aria-labelledby");
    await dialog.locator(confirm ? '[data-dialog-action="confirm"]' : '[data-dialog-action="cancel"]').click();
    await page.locator(`[aria-labelledby="${id}"]`).waitFor({ state: "detached" });
  };
  await answerPush("书房小智", true);
  await answerPush("客厅小智", false);
  await answerPush("工作台小智", false);
  await wakeGroup.getByText(/没确认，已跳过/).waitFor();
  const wakePushes = calls.filter((c) => c.command === "voice_wakeword_manage").slice(wakeCallsBefore).map((c) => c.args.input).filter((i) => i.action === "push");
  assert.deepEqual(wakePushes, [{ action: "push", device_id: "aa:bb:cc:44:55:66", target: "custom", confirmed: true, screen_pack: true }], "只有逐台确认过的那一台被推送，取消的不推");

  await row("屏幕画风").click();
  await page.locator("#voice-screen-pack-with-wake").click();
  await visit("wake", "唤醒词");
  await row("屏幕画风").getByText("不刷入").waitFor();
  await row("屏幕画风").click();
  await page.locator("#voice-screen-pack-with-wake").click();
  await openDevice();
  await row("唤醒词").click();
  await onPage("wake");
  const rowWakeBtn = page.locator("#voice-wakeword-apply");
  assert.equal(await row("自己写一个").getAttribute("aria-expanded"), "true");
  await wakeText.fill("你好小乐乐乐");
  await back();
  await cancel();
  assert.equal(await wakeText.inputValue(), "你好小乐乐乐");
  await wakeText.fill("你好小乐乐");
  await wakeCommand.fill("ni hao xiao le le");
  const rowPushCount = calls.filter((c) => c.command === "voice_wakeword_manage").length;
  assert.equal(await rowWakeBtn.isDisabled(), false, "改回已保存的内容后恢复");
  await rowWakeBtn.click();
  const rowCamDialog = page.getByRole("alertdialog").filter({ hasText: "这台带摄像头" });
  await rowCamDialog.getByText(/多占约 2\.5 MB 内存，可能拍不了照/).waitFor();
  await rowCamDialog.locator('[data-dialog-action="cancel"]').click();
  await rowCamDialog.waitFor({ state: "detached" });
  assert.equal(calls.filter((c) => c.command === "voice_wakeword_manage").length, rowPushCount, "取消后不推送");
  await surface.getByRole("button", { name: "恢复“你好小智”" }).click();
  await confirmDialog("确认推送这一台");
  assert.deepEqual(last("voice_wakeword_manage").args.input, { action: "push", device_id: "aa:bb:cc:11:22:33", target: "default", confirmed: true, screen_pack: true });
  // 固件：导入后每台设备的「推送固件」逐台确认；固件卡不再另列设备
  state.firmware = {
    artifacts: [{ sha256: "a".repeat(64), version: "2.5.1", project: "xiaozhi", size: 1_048_576 }],
    devices: [{ device_id: "aa:bb:cc:11:22:33", name: "工坊小智", model: "lichuang-dev", firmware_version: "2.5.0" }],
  };

  await openDevice();
  await row("更新固件").click();
  const fwBtn = surface.getByRole("button", { name: "推送固件" });
  await fwBtn.waitFor();
  await fwBtn.click();
  const fwDialog = page.getByRole("alertdialog").filter({ hasText: "推送固件" });
  await fwDialog.getByText(/当前 2\.5\.0/).waitFor();
  await fwDialog.locator('[data-dialog-action="cancel"]:focus').waitFor();
  assert.ok(await fwDialog.locator('[data-dialog-action="cancel"]').evaluate(el => el === document.activeElement));
  await fwDialog.locator('[data-dialog-action="cancel"]').click();
  await fwDialog.waitFor({ state: "detached" });
  assert.equal(calls.filter((c) => c.command === "voice_firmware_manage").length, 0, "取消后不推送固件");
  await fwBtn.click();
  await confirmDialog("确认推送这一台");
  assert.deepEqual(last("voice_firmware_manage").args.input, { action: "offer", device_id: "aa:bb:cc:11:22:33", sha256: "a".repeat(64), confirmed: true });
  await surface.getByText(/已推送/).waitFor();
  state.firmware = null;
  state.builtin.local.models.push(
    { id: "silero_vad_v6", kind: "vad", label: "Silero v6.2 判停", size: 2327524, installed: true },
    { id: "sense_voice", kind: "asr", label: "SenseVoice 2024", size: 163002883, installed: false },
  );
  await page.evaluate(() => localStorage.setItem("moss_voice_tab", "wake"));
  await home();
  await page.reload({ waitUntil: "domcontentloaded" });
  await onPage("start");
    const wakePollBeforeHiddenTab = calls.filter((c) => c.command === "voice_wakeword_status").length;
    const fwPollBeforeHiddenTab = calls.filter((c) => c.command === "voice_firmware_status").length;
    await page.clock.fastForward(5_600);
    await flushUi();
    assert.equal(calls.filter((c) => c.command === "voice_wakeword_status").length, wakePollBeforeHiddenTab, "切到其他标签后 DevicePushPanel 不再轮询唤醒词状态");
    assert.equal(calls.filter((c) => c.command === "voice_firmware_status").length, fwPollBeforeHiddenTab, "切到其他标签后 DevicePushPanel 不再轮询固件状态");
  await openModel();
  await page.locator("#voice-scheme-cards").waitFor();
  assert.doesNotMatch(
    await page.locator("#voice-builtin-models-panel").innerText(),
    /账本|去账本/,
    "语音中心模型页渲染文本零“账本”黑话",
  );
  // 命令词抗噪只有本地模型那一处：点「拾音判停」节点直接跳过去，不再另开一个重复的面板
  await page.locator("#voice-builtin-mix-vad .voice-mix-node-btn").click();
  await page.locator("#voice-local-kws-toggle").waitFor();
  assert.equal(await page.locator("#voice-builtin-mix-vad").locator("..").locator('input[type="checkbox"]').count(), 0);
  // 点击「更多 › 管理全部密钥」原地打开全局抽屉，不离开 /voice
  const beforeDrawer = page.url();
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-open-keys").click();
  await page.locator('[data-testid="key-manager-drawer-root"]').waitFor();
  assert.equal(page.url(), beforeDrawer);
  await page.keyboard.press("Escape");
  assert.equal(await page.locator('[data-testid="key-manager-drawer-root"]').count(), 0, "按 Escape 关闭密钥总管抽屉");
  assert.equal(await page.locator("#voice-scheme-quick-strips .voice-scheme-strip").count(), 3, "展示 3 条紧凑快捷方案条");
  const quickStripHeights = await page.locator("#voice-scheme-quick-strips .voice-scheme-strip").evaluateAll((els) =>
    els.map((el) => Math.round(el.getBoundingClientRect().height)),
  );
  const schemeSectionHeight = await page.locator("#voice-scheme-cards").evaluate((el) => Math.round(el.getBoundingClientRect().height));
  assert.ok(
    quickStripHeights.every((h) => h > 0 && h <= 110),
    `快捷方案条必须保持低高度紧凑（<=110px），实际：${quickStripHeights.join(",")}px`,
  );
  assert.ok(
    schemeSectionHeight > 0 && schemeSectionHeight <= 210,
    `整块「一键套用方案」默认收起态须紧凑（<=210px，远小于旧版 280px 单卡），实际：${schemeSectionHeight}px`,
  );
  // 展开「只换本机的判停、识别和合成（4 套）」验证 4 套紧凑本地组合
  assert.equal(await page.locator("#voice-scheme-local-fold").evaluate((el) => el.open), false, "4 套本地方案默认收起保持首屏紧凑");
  await page.locator("#voice-scheme-local-fold > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-scheme-local-fold")?.open === true);
  assert.equal(await page.locator("#voice-scheme-cards .voice-scheme-card").count(), 4, "展开后展示 4 条本地组合方案");
  if (process.env.VOICE_QA_DIR) await page.locator("#voice-scheme-cards").screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-scheme-cards.png") });
  const segWrapStyles = await page.locator("#voice-scheme-card-pipecat .voice-scheme-seg").evaluateAll((els) =>
    els.map((el) => getComputedStyle(el).whiteSpace),
  );
  // n185 删除语义判停后，Pipecat 卡为 4 段（听 / 识别 / 说 / 大模型）
  assert.ok(segWrapStyles.length === 4 && segWrapStyles.every((ws) => ws === "nowrap"), "每段模型键值整体 nowrap 不断开");
  assert.doesNotMatch(await page.locator("#voice-scheme-cards").innerText(), /｜/, "方案卡片不出现竖线分隔符");
  assert.doesNotMatch(await page.locator("#voice-scheme-cards").innerText(), /开源参考延迟|全本地省钱/, "不展示误导的外部参考延迟或假全本地标题");
  assert.match(await page.locator("#voice-scheme-desc-moss_recommended").innerText(), /2\.3 GB/, "MOSS 推荐说明模型体积与适用硬件");
  assert.match(await page.locator("#voice-scheme-desc-echokit").innerText(), /510 MB/, "轻量方案说明真实体积与核显友好");
  // n213：排查提示词只在「记录与诊断」，方案卡片里不再重复一份
  assert.equal(await page.locator("#voice-scheme-cards #voice-scheme-issue-input, #voice-scheme-cards #voice-scheme-copy-diagnose").count(), 0, "方案卡片不再有排查提示词输入与复制按钮");
  assert.equal((await page.locator("#voice-scheme-measured-echokit").innerText()).trim(), "本机耗时：还没测");
  await page.locator("#voice-scheme-test-echokit").click();
  await page.locator("#voice-scheme-note-echokit").filter({ hasText: "请先点「一键下载并使用」下载" }).waitFor();
  assert.equal((await page.locator("#voice-scheme-apply-echokit").innerText()).trim(), "缺 1 个模型 · 一键下载并使用", "缺模型时按钮直接写明缺几个");
  await page.locator("#voice-scheme-apply-echokit").click();
  await page.locator("#voice-scheme-apply-echokit").filter({ hasText: "下载中 37%" }).waitFor();
  assert.equal(last("voice_local_model_download").args.id, "sense_voice", "自动下载缺失模型");
  const senseVoiceItem = state.builtin.local.models.find((m) => m.id === "sense_voice");
  senseVoiceItem.installed = true;
  delete senseVoiceItem.progress;
  await page.clock.fastForward(4_100);
  await page.locator("#voice-scheme-apply-echokit").filter({ hasText: "使用中" }).waitFor();
  assert.equal(await page.locator("#voice-scheme-apply-echokit").isDisabled(), true, "使用中的方案按钮置灰");
  assert.deepEqual(last("voice_local_save").args.settings, {
    vad: true,
    vad_model: "silero_vad_v6",
    kws: false,
    asr: true,
    asr_model: "sense_voice",
    tts: true,
    tts_model: "kokoro",
  });
  await page.locator("#voice-scheme-test-echokit").click();
  await page.locator("#voice-scheme-measured-echokit").filter({ hasText: "本机试跑：约 0.9 秒（估算，不含小智收发音）" }).waitFor();
  assert.equal(last("voice_builtin_models_test").args.section, "chain");
  assert.equal(last("voice_builtin_models_test").args.input.local_override.asr_model, "sense_voice");
  // n231：真机对话轮次到达后自动顶掉试跑估算，取最近轮次中位数作主显示（悬停看最慢与估算）；再点测一下也不冲掉真机实测
  const activeLlmModel = state.builtin.registry_bindings.voice_llm.model_id;
  const echokitComboKey = `silero_vad_v6|-|sense_voice|kokoro@${activeLlmModel}`;
  state.builtin.current_combo_key = echokitComboKey;
  state.builtin.scheme_latencies = {
    [echokitComboKey]: { estimate_ms: 900, estimate_updated_at_ms: 1764668000000 },
  };
  await page.clock.fastForward(4_100);
  await page.locator("#voice-builtin-combo-latency").filter({ hasText: "本机试跑约 0.9 秒（估算）" }).waitFor();
  state.builtin.timings = [
    {
      session_id: "sess-real-1",
      device_id: "aa:bb:cc:dd:ee:01",
      at_ms: 1764668002000,
      turn: 2,
      models: ["VAD:silero_vad_v6", `LLM:${activeLlmModel}`, "ASR:sense_voice", "TTS:kokoro"],
      stages: {},
      tools: [],
      outcome: "done",
      voice_to_voice_ms: 2140,
    },
    {
      session_id: "sess-real-1",
      device_id: "aa:bb:cc:dd:ee:01",
      at_ms: 1764668001000,
      turn: 1,
      models: ["VAD:silero_vad_v6", `LLM:${activeLlmModel}`, "ASR:sense_voice", "TTS:kokoro"],
      stages: {},
      tools: [],
      outcome: "done",
      voice_to_voice_ms: 1580,
    },
  ];
  state.builtin.scheme_latencies = {
    [echokitComboKey]: {
      estimate_ms: 900,
      estimate_updated_at_ms: 1764668000000,
      real_samples_ms: [1580, 2140],
      real_updated_at_ms: 1764668002000,
    },
  };
  await page.clock.fastForward(4_100);
  await page.locator("#voice-scheme-measured-echokit").filter({ hasText: "真机实测：约 1.9 秒开口（最近 2 轮中位数）" }).waitFor();
  await page.locator("#voice-builtin-combo-latency").filter({ hasText: "这套组合真机约 1.9 秒（最近 2 轮）" }).waitFor();
  await page.locator("#voice-scheme-test-echokit").click();
  await page.locator("#voice-scheme-measured-echokit").filter({ hasText: "真机实测：约 1.9 秒开口（最近 2 轮中位数）" }).waitFor();
  assert.equal(await page.locator("#voice-builtin-mix-select-asr").inputValue(), "local:sense_voice", "套用方案后顶部链路栏同步显示所选识别模型");

  // 官方链路只保存加工反馈开关，保留语音端的本地模型。
  state.builtin.local.settings.jev_model = "onejev_1_6_0_8b";
  state.builtin.jev.model = "onejev_1_6_0_8b";

  await visit("mode/off", "由谁来回答", "小智官方");
  await page.locator("#voice-settings-save-official").click();
  await confirmDialog("确认切换");
  await waitUntil(() => state.mode === "official");
  await visit("model/more", "加工反馈模型");
  await openGroup("official-jev");
  const feedbackSwitch = page.locator("#voice-official-jev-enabled");
  await feedbackSwitch.uncheck();
  await waitUntil(() => state.httpSettingsCalls?.at(-1)?.jev_enabled === false);
  assert.deepEqual(state.httpSettingsCalls.at(-1), { jev_enabled: false });
  assert.equal(state.builtin.local.settings.jev_model, "onejev_1_6_0_8b");
  assert.equal(await page.locator("#voice-group-official-jev input[type=password]").count(), 0);
  await visit("mode", "由谁来回答");
  await page.locator("#voice-mode-builtin").click();
  await confirmDialog("确认切换");
  await waitUntil(() => state.mode === "builtin");
  await home();
  // n191 / n247：内置服务已配齐并运行中时，顶栏没有待办、服务页没有步骤与提示；已存云端卡片忽略历史展开记忆全部默认收起，点“修改”才展开
  const prevAsr = structuredClone(state.builtin.registry_bindings.voice_asr);
  const prevTts = structuredClone(state.builtin.registry_bindings.voice_tts);
  const prevLocalAsr = state.builtin.local.settings.asr;
  const prevLocalTts = state.builtin.local.settings.tts;
  state.builtin.running = true;
  state.builtin.local.settings.asr = false;
  state.builtin.local.settings.tts = false;
  state.builtin.registry_bindings.voice_asr = { binding_mode: "registry_ref", protocol: "openai_compat", model_id: "FunAudioLLM/SenseVoiceSmall", valid: true };
  state.builtin.registry_bindings.voice_tts = { binding_mode: "registry_ref", protocol: "edge_tts", model_id: "edge-tts", voice: "zh-CN-XiaoxiaoNeural", valid: true };
  await page.evaluate(() => localStorage.setItem("moss_ui_fold_voice-builtin-model-llm", "open"));
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator("#voice-mode-card").waitFor();
  await visit("help", "没反应");
  await page.locator("#voice-builtin-card").waitFor();
  assert.equal(await page.locator("#voice-topbar-todo").count(), 0, "都配好后顶栏没有「还差 N 步」");
  assert.equal(await page.locator("#voice-builtin-checklist, #voice-ota-hint, #voice-clone-load-status").count(), 0, "都配好后服务页不再有步骤与提示");
  await openModel();
  for (const gid of ["builtin-model-llm", "builtin-model-asr", "builtin-model-tts", "vision", "builtin-model-jev"]) {
    assert.equal(
      await page.locator(`#voice-group-${gid} > [data-voice-group-header]`).getAttribute("aria-expanded"),
      "false",
      `已存云端卡 ${gid} 进入模型页默认收成单行摘要`,
    );
  }
  assert.match(await page.locator("#voice-group-builtin-model-llm > [data-voice-group-header]").innerText(), /fake-model/);
  assert.equal(await page.locator("#voice-builtin-mix-bar [id^=voice-builtin-mix-config-]").count(), 0, "都配好后各栏不显示「去配置」");
  await page.locator("#voice-builtin-mix-asr .voice-mix-node-btn").click();
  assert.equal(await page.locator("#voice-group-builtin-model-asr > [data-voice-group-header]").getAttribute("aria-expanded"), "true", "点顶部识别栏标题展开对应云端配置卡");
  state.builtin.running = false;
  state.builtin.registry_bindings.voice_asr = prevAsr;
  state.builtin.registry_bindings.voice_tts = prevTts;
  state.builtin.local.settings.asr = prevLocalAsr;
  state.builtin.local.settings.tts = prevLocalTts;
  await page.evaluate(() => localStorage.removeItem("moss_ui_fold_voice-builtin-model-llm"));


  await home();
  for (const width of [820, 375]) {
    await page.setViewportSize({ width, height: 844 });
    await pollOnce();
    for (const [sub, title] of [["start", ""], ["mode", "由谁来回答"], ["hw", "小智硬件"]]) {
      await visit(sub, ...title ? [title] : []);
      assert.ok(await surface.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
      if (sub === "hw") assert.ok(await page.locator("#voice-builtin-devices").isVisible());
      if (sub === "mode") assert.ok(await row("小智官方").evaluate(el => el.getBoundingClientRect().right <= innerWidth));
    }
  }
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  assert.ok(overflow <= 1, `窄屏横向溢出 ${overflow}px`);
  await shot("voice-narrow");

  // 10. 关闭主窗口时的退出选择（n102 起没有“同时停止语音服务端”）
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.evaluate(() => {
    localStorage.removeItem("moss_close_action");
    window.dispatchEvent(new Event("moss:close-requested"));
  });
  const closeDialog = page.getByRole("dialog", { name: "关闭主窗口" });
  await closeDialog.waitFor();
  assert.doesNotMatch(await closeDialog.innerText(), /语音服务端/, "退出选择里不再有停止语音服务端");
  await shot("voice-close-exit");

  assert.deepEqual(errors, [], "不应有前端未处理异常");

  // 11. r109 二期非桌面环境（无桌面会话）：展开 AI 任务记录时不请求 /v1/approvals，仅展示 AI 任务与桌面限定提示
  const webCtx = await newContext({ viewport: { width: 1280, height: 800 } });
  let webApprovalsHits = 0;
  await webCtx.route("**/*", async (route) => {
    const target = new URL(route.request().url());
    if (target.origin === new URL(local).origin && !target.pathname.startsWith("/api/") && !target.pathname.startsWith("/v1/")) {
      return route.continue();
    }
    if (target.pathname.startsWith("/v1/approvals")) {
      webApprovalsHits += 1;
      return route.fulfill({ status: 403, contentType: "application/json", body: JSON.stringify({ success: false, result: "desktop_session_required" }) });
    }
    if (target.pathname === "/api/workflow" && route.request().method() === "POST") {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: {
            workflows: [{ workflow_id: "wf_web_voice", origin: "voice", status: "completed", created_at: 1_790_000_500, input: { text: "网页只读验证", material: "椴木", thickness_mm: 3 } }],
          },
        }),
      });
    }
    if (target.pathname === "/api/system/info") {
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { version: "0.4.0" } }) });
    }
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: {} }) });
  });
  const webPage = await webCtx.newPage();
  const webErrors = [];
  webPage.on("pageerror", (error) => webErrors.push(error.message));
  await webPage.goto(new URL("ai", local).href, { waitUntil: "domcontentloaded" });
  await webPage.locator("#ai-center-page").waitFor();
  await webPage.locator("#voice-group-ai-records > [data-voice-group-header]").click();
  await webPage.locator("#ai-records-list").waitFor({ state: "visible" });
  assert.equal(webApprovalsHits, 0, "非桌面环境展开 AI 任务记录不得请求 /v1/approvals");
  assert.equal(await webPage.locator("#ai-records-tab-approvals").count(), 0, "非桌面环境隐藏审批记录页签");
  assert.match(await webPage.locator("#ai-records-meta").innerText(), /审批记录仅在电脑端桌面窗口可见/);
  assert.match(await webPage.locator("#ai-records-list").innerText(), /网页只读验证/);
  assert.equal(await webPage.locator("#ai-records-list button").count(), 0, "非桌面环境列表同样严格只读");
  assert.deepEqual(webErrors, [], "非桌面环境不应有未处理前端异常");
  await webCtx.close();

  console.log(`VOICE_CENTER_BROWSER_TEST=PASS calls=${calls.length}`);
  await context.close();
} finally {
  await close();
}

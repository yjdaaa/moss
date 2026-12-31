// 每个文件创建自己的假桌面和时钟，不跨测试共享状态或命令记录。
import assert from "node:assert/strict";
import path from "node:path";
import { FRONTEND_ROOT as root } from "./_harness.mjs";

const baselineDir = path.join(root, "tests", "visual-baseline");
const writeBaseline = process.argv.includes("--baseline");
// n70：全屏画风 12 个场景（与 voiceState.js 的 GOGGLE_BOT_POSES 同序）
const SCREEN_SCENES = ["idle", "listen", "think", "talk", "happy", "sad", "surprised", "engrave", "approval", "music", "celebrate", "halted"];

export function bindLocalLlm(state) {
  state.builtin.registry_bindings.voice_llm = {
    binding_mode: "registry_ref", provider_name: "本机", provider_id: "gw", protocol: "local_gateway", model_id: "fake-model", valid: true,
  };
}

export async function openVoiceCenter({ local, newContext }, hasTouch = false) {
  const context = await newContext({ hasTouch, viewport: { width: 1440, height: 1000 } });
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
      debug_inject: { enabled: false, active: false, host: "127.0.0.1", port: null, token_file_rel: "debug/voice-debug.token", bench_windows: [] },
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
    agentActivity: null,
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
      if (input.permission_mode) {
        if (state.agent.failSave) throw new Error("写入失败");
        state.agent.settings.permission_mode = input.permission_mode;
        return handlers.voice_agent_status();
      }
      Object.assign(state.agent.settings, structuredClone(input));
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
          input_audio_data_url: "data:audio/wav;base64,AA==",
          reply_audio_data_url: "data:audio/wav;base64,BB==",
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
        const enabled = Boolean(settings.debug_text_inject_enabled);
        state.builtin.local.settings.debug_text_inject_enabled = enabled;
        if (!enabled) state.builtin.local.settings.debug_camera_view_enabled = false;
        state.builtin.debug_inject = {
          ...(state.builtin.debug_inject || {}),
          enabled,
          active: enabled,
          port: enabled ? 18009 : null,
          token_file_rel: "debug/voice-debug.token",
          camera_view_enabled: enabled ? Boolean(state.builtin.local.settings.debug_camera_view_enabled) : false,
        };
      }
      if (Object.prototype.hasOwnProperty.call(settings, "debug_camera_view_enabled")) {
        const camOn = Boolean(settings.debug_camera_view_enabled);
        if (camOn && !state.builtin.debug_inject?.enabled) {
          const err = new Error("请先开启本机 AI 调试注入");
          err.code = "debug_inject_disabled";
          throw err;
        }
        state.builtin.local.settings.debug_camera_view_enabled = camOn;
        state.builtin.debug_inject = {
          ...(state.builtin.debug_inject || {}),
          camera_view_enabled: camOn && Boolean(state.builtin.debug_inject?.enabled),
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
        "debug_camera_view_enabled",
      ].includes(k));
      return { ...structuredClone(state.builtin), restarted: false, hot_applied: hotOnly };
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
          result: { mcp: {}, voice: { mode: state.mode }, approvals: [], can_edit_operator_settings: true, agent_activity: state.agentActivity, ...dryRunPayload() },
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
  const openAdvanced = async (tool) => {
    await nav("设置");
    await page.getByTestId("settings-entry-advanced").click();
    if (tool) await page.getByTestId("advanced-" + tool).click();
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

  return {
    context, page, calls, errors, state, handlers, exportedFiles, chatLogExportRequests,
    getSystemInfoCount: () => systemInfoGets,
    flushUi, waitUntil, last, confirmDialog, nav, openVoice, openAdvanced, openGroup,
    surface, row, onPage, home, visit, openModel, back, cancel, checkStickyBar, openFold, shot,
  };
}

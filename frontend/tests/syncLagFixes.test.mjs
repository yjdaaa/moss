import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { getViteSsrServer } from "./_viteSsr.mjs";

/**
 * 轻量 React Hook 宿主（复刻 voicePrivacyAcl.test.mjs 的真实组件执行模式）：
 * 在 Node 下驱动真实函数组件执行 hooks、effects 与事件回调，验证页面常驻后的刷新与保脏行为。
 */
function createHookHost(Component, { getSurfaceVisible = () => true } = {}) {
  const RenderFn = typeof Component === "function" ? Component : Component?.type;
  const internals = React.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED;
  const slots = [];
  const effects = [];
  let cursor = 0;
  let lastProps = {};
  let lastTree = null;
  let rerenderScheduled = false;
  let unmounted = false;

  const depsSame = (a, b) =>
    Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((v, i) => Object.is(v, b[i]));

  const runRender = (props) => {
    if (unmounted) return lastTree;
    lastProps = props;
    const prevDisp = internals.ReactCurrentDispatcher.current;
    internals.ReactCurrentDispatcher.current = dispatcher;
    try {
      cursor = 0;
      lastTree = RenderFn(props);
    } finally {
      internals.ReactCurrentDispatcher.current = prevDisp;
    }
    for (const eff of effects) {
      if (eff && eff.pending) {
        eff.pending = false;
        if (typeof eff.cleanup === "function") eff.cleanup();
        eff.cleanup = eff.create();
      }
    }
    return lastTree;
  };

  const scheduleRerender = () => {
    if (unmounted || rerenderScheduled) return;
    rerenderScheduled = true;
    queueMicrotask(() => {
      rerenderScheduled = false;
      if (!unmounted) runRender(lastProps);
    });
  };

  const dispatcher = {
    useState(init) {
      const idx = cursor++;
      if (!(idx in slots)) {
        slots[idx] = typeof init === "function" ? init() : init;
      }
      const setState = (next) => {
        const prev = slots[idx];
        const value = typeof next === "function" ? next(prev) : next;
        if (!Object.is(prev, value)) {
          slots[idx] = value;
          scheduleRerender();
        }
      };
      return [slots[idx], setState];
    },
    useReducer(reducer, initArg, init) {
      const idx = cursor++;
      if (!(idx in slots)) {
        slots[idx] = typeof init === "function" ? init(initArg) : initArg;
      }
      const dispatch = (action) => {
        const next = reducer(slots[idx], action);
        if (!Object.is(slots[idx], next)) {
          slots[idx] = next;
          scheduleRerender();
        }
      };
      return [slots[idx], dispatch];
    },
    useRef(init) {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = { current: init };
      return slots[idx];
    },
    useCallback(fn, deps) {
      const idx = cursor++;
      const prev = slots[idx];
      if (prev && depsSame(prev.deps, deps)) return prev.fn;
      slots[idx] = { fn, deps };
      return fn;
    },
    useMemo(factory, deps) {
      const idx = cursor++;
      const prev = slots[idx];
      if (prev && depsSame(prev.deps, deps)) return prev.val;
      const val = factory();
      slots[idx] = { val, deps };
      return val;
    },
    useId() {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = `:r${idx}:`;
      return slots[idx];
    },
    useContext(ctx) {
      if (typeof ctx?._currentValue === "boolean") return getSurfaceVisible();
      return ctx?._currentValue;
    },
    useEffect(create, deps) {
      const idx = cursor++;
      const prev = effects[idx];
      if (!prev || !depsSame(prev.deps, deps)) {
        effects[idx] = { create, deps, cleanup: prev?.cleanup, pending: true };
      }
    },
    useLayoutEffect(create, deps) {
      this.useEffect(create, deps);
    },
  };

  return {
    render: runRender,
    tree: () => lastTree,
    unmount() {
      unmounted = true;
      for (const eff of effects) {
        if (typeof eff?.cleanup === "function") eff.cleanup();
      }
    },
  };
}

function findElement(node, predicate) {
  if (!node || typeof node !== "object") return null;
  if (Array.isArray(node)) {
    for (const child of node) {
      const found = findElement(child, predicate);
      if (found) return found;
    }
    return null;
  }
  if (predicate(node)) return node;
  if (node.children !== undefined) {
    const foundPortal = findElement(node.children, predicate);
    if (foundPortal) return foundPortal;
  }
  if (node.props?.extra !== undefined) {
    const foundExtra = findElement(node.props.extra, predicate);
    if (foundExtra) return foundExtra;
  }
  return findElement(node.props?.children, predicate);
}

function createViteSsr() {
  return getViteSsrServer();
}

function createMockWindow({ invoke }) {
  const target = new EventTarget();
  target.__TAURI__ = { core: { invoke } };
  target.localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  target.sessionStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  target.location = { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/voice", pathname: "/voice", search: "" };
  target.setTimeout = (...args) => globalThis.setTimeout(...args);
  target.clearTimeout = (...args) => globalThis.clearTimeout(...args);
  target.setInterval = (...args) => globalThis.setInterval(...args);
  target.clearInterval = (...args) => globalThis.clearInterval(...args);
  target.requestAnimationFrame = (fn) => globalThis.setTimeout(fn, 0);
  target.cancelAnimationFrame = (id) => globalThis.clearTimeout(id);
  return target;
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms));

test("D-1: VoiceVisionCard 重新显示与 builtin 关键状态变化时静默刷新，有未保存草稿时只刷新只读状态", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;

  let visionCalls = 0;
  let serverVision = {
    settings: { enabled: true, url: "https://api.example.com/v1", model: "vision-v1", use_dialog_llm: false, keep_in_history: false, local_model: "", active_profile: "p1" },
    profiles: [{ id: "p1", name: "主力视觉", url: "https://api.example.com/v1", model: "vision-v1", key_set: true }],
    active_id: "p1",
    ready: false,
    key_configured: true,
    dialog_llm: { configured: false, url: "", model: "" },
    colab_override: { active: false, url: "", model: "" },
    local_models: [{ id: "qwen2-vl", name: "Qwen2-VL", installed: false, size_bytes: 1024 }],
    local_runtime: null,
  };

  const mockWindow = createMockWindow({
    invoke: async (cmd) => {
      if (cmd === "voice_vision_status") {
        visionCalls += 1;
        return structuredClone(serverVision);
      }
      return {};
    },
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;

  try {
    const { default: VoiceVisionCard } = await server.ssrLoadModule("/src/components/VoiceVisionCard.jsx");
    let visible = true;
    const host = createHookHost(VoiceVisionCard, { getSurfaceVisible: () => visible });

    const baseStatus = {
      models: { llm: { active_id: "l1", url: "https://llm.example/v1", model: "gpt-a", configured: true, key_set: true } },
      local: {
        colab: { active: false, enabled: false, url: "", llm_model: "" },
        models: [{ id: "qwen2-vl", kind: "vision", installed: false, state: "idle" }],
      },
      devices: [],
    };

    host.render({ status: baseStatus });
    await tick();
    assert.equal(visionCalls, 1, "首次挂载应拉一次视觉状态");

    // 1. 隐藏再切回可见 -> 静默重拉
    visible = false;
    host.render({ status: baseStatus });
    await tick();
    assert.equal(visionCalls, 1, "隐藏期间不刷新");

    serverVision = {
      ...serverVision,
      ready: true,
      dialog_llm: { configured: true, url: "https://llm.example/v1", model: "gpt-a" },
    };
    visible = true;
    host.render({ status: baseStatus });
    await tick();
    assert.equal(visionCalls, 2, "重新显示时应立即静默刷新一次视觉状态");

    // 2. builtin 状态里的 LLM / Colab / 本地视觉模型安装态变化 -> 自动刷新
    const llmChanged = {
      ...baseStatus,
      models: { llm: { active_id: "l2", url: "https://llm2.example/v1", model: "gpt-b", configured: true, key_set: true } },
    };
    host.render({ status: llmChanged });
    await tick();
    assert.equal(visionCalls, 3, "builtin 大模型签名变化后应刷新视觉状态");

    const colabChanged = {
      ...llmChanged,
      local: { ...llmChanged.local, colab: { active: true, enabled: true, url: "https://colab.example", llm_model: "colab-vl" } },
    };
    host.render({ status: colabChanged });
    await tick();
    assert.equal(visionCalls, 4, "builtin Colab 状态变化后应刷新视觉状态");

    const localModelInstalled = {
      ...colabChanged,
      local: {
        ...colabChanged.local,
        models: [{ id: "qwen2-vl", kind: "vision", installed: true, state: "ready" }],
      },
    };
    host.render({ status: localModelInstalled });
    await tick();
    assert.equal(visionCalls, 5, "本地视觉模型安装态变化后应刷新视觉状态");

    // 3. 用户有未保存改动时：刷新只能更新只读状态（ready / dialog_llm / colab_override / local_models），不能冲掉用户输入
    const modelInput = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.value === "vision-v1" && typeof el.props?.onChange === "function",
    );
    assert.ok(modelInput, "应能定位到视觉模型名输入框");
    modelInput.props.onChange({ target: { value: "my-unsaved-vision-model" } });
    await tick();

    serverVision = {
      ...serverVision,
      settings: { ...serverVision.settings, model: "server-overwritten-model" },
      profiles: [{ id: "p1", name: "主力视觉", url: "https://api.example.com/v1", model: "server-overwritten-model", key_set: true }],
      colab_override: { active: true, url: "https://colab.example", model: "colab-vl" },
      local_models: [{ id: "qwen2-vl", name: "Qwen2-VL", installed: true, size_bytes: 1024 }],
    };
    visible = false;
    host.render({ status: localModelInstalled });
    await tick();
    visible = true;
    host.render({ status: localModelInstalled });
    await tick();
    assert.equal(visionCalls, 6, "有未保存草稿时重新显示仍应拉取只读状态");

    const draftInputAfter = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.value === "my-unsaved-vision-model",
    );
    assert.ok(draftInputAfter, "有未保存改动时刷新不能冲掉用户正在填写的模型名");
    const colabNotice = findElement(
      host.tree(),
      (el) => el.props?.id === "voice-vision-colab-override",
    );
    assert.ok(colabNotice, "有未保存改动时只读状态（如 colab_override）仍应刷新显示");
    const colabText = JSON.stringify(colabNotice.props.children);
    assert.match(colabText, /colab-vl/, "colab_override 应显示更新后的模型名");

    host.unmount();
  } finally {
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
  }
});

test("D-1: VoiceContextCard 重新显示与设备列表签名变化时静默刷新，有未保存输入时只刷 status 不冲掉草稿", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;

  const actions = [];
  let serverStatus = {
    retrieval: true,
    extraction: true,
    devices: [{ id: "dev-1", name: "客厅小智" }],
    scopes: [{ kind: "device", id: "dev-1", total: 1, active: 1, candidates: 0, chars: 12 }],
    legacy_summaries: [],
  };
  let serverRows = [
    { id: "m1", scope: { kind: "device", id: "dev-1" }, category: "preference", content: "默认用椴木", revision: 1, state: "active" },
  ];

  const mockWindow = createMockWindow({
    invoke: async (cmd, args) => {
      if (cmd === "voice_context_manage") {
        const action = args?.input?.action;
        actions.push(action);
        if (action === "status") return structuredClone(serverStatus);
        if (action === "list_all") return { rows: structuredClone(serverRows) };
      }
      return {};
    },
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;

  try {
    const { default: VoiceContextCard } = await server.ssrLoadModule("/src/components/VoiceContextCard.jsx");
    let surfaceVisible = true;
    const host = createHookHost(VoiceContextCard, { getSurfaceVisible: () => surfaceVisible });

    const statusV1 = {
      devices: [{ device_id: "dev-1", name: "客厅小智", status: "allowed" }],
      models: { llm: { configured: true, key_set: true, model: "gpt-a" } },
      local: { colab: { active: false } },
    };

    host.render({ active: true, status: statusV1 });
    await tick();
    assert.deepEqual(actions, ["status", "list_all"], "首次挂载拉 status + list_all");

    // 1. 收起再重新显示 -> 静默刷新
    actions.length = 0;
    host.render({ active: false, status: statusV1 });
    await tick();
    assert.deepEqual(actions, [], "隐藏时不刷新");

    serverRows = [
      ...serverRows,
      { id: "m2", scope: { kind: "device", id: "dev-1" }, category: "preference", content: "新记住的习惯", revision: 1, state: "active" },
    ];
    host.render({ active: true, status: statusV1 });
    await tick();
    assert.deepEqual(actions, ["status", "list_all"], "重新显示时应静默刷新状态与列表");

    // 2. builtin 设备列表变化 -> 静默刷新
    actions.length = 0;
    const statusV2 = {
      ...statusV1,
      devices: [
        { device_id: "dev-1", name: "工作间小智", status: "allowed" },
        { device_id: "dev-2", name: "书房小智", status: "allowed" },
      ],
    };
    serverStatus = {
      ...serverStatus,
      devices: [
        { id: "dev-1", name: "工作间小智" },
        { id: "dev-2", name: "书房小智" },
      ],
      scopes: [
        { kind: "device", id: "dev-1", total: 2, active: 2, candidates: 0, chars: 20 },
        { kind: "device", id: "dev-2", total: 0, active: 0, candidates: 0, chars: 0 },
      ],
    };
    host.render({ active: true, status: statusV2 });
    await tick();
    assert.deepEqual(actions, ["status", "list_all"], "设备列表签名变化后应刷新记忆状态与列表");

    // 3. 有未保存输入（新记忆输入框有草稿）时：重新显示只刷新只读 status，不冲掉草稿、不重刷列表
    const newInput = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.["aria-label"] === "新记忆内容",
    );
    assert.ok(newInput, "应找到新记忆输入框");
    newInput.props.onChange({ target: { value: "还没保存的新偏好" } });
    await tick();

    actions.length = 0;
    surfaceVisible = false;
    host.render({ active: true, status: statusV2 });
    await tick();
    surfaceVisible = true;
    host.render({ active: true, status: statusV2 });
    await tick();
    assert.deepEqual(actions, ["status"], "表单有未保存改动时只刷新只读 status，不重拉列表");

    const draftAfter = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.["aria-label"] === "新记忆内容",
    );
    assert.equal(draftAfter?.props?.value, "还没保存的新偏好", "未保存的新记忆草稿不得被冲掉");

    host.unmount();
  } finally {
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
  }
});

test("D-2: ProcessTraceSection 改开关 / 目录 / 清空派发 moss:process-trace-changed，LiveDebugTraces 监听刷新且不再显示听录音", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevFetch = globalThis.fetch;

  let traceStatus = { enabled: true, available: true, bytes: 2048, days: 2, retention_days: 0, custom_dir: true, dir: "/mock/trace" };
  let statsBytes = 2048;
  let itemHasAudio = true;
  let builtinRefreshes = 0;
  let statsCalls = 0;
  let listCalls = 0;
  const dispatched = [];
  let pickReturn = { dir: "/mock/new-trace" };

  const mockWindow = createMockWindow({
    invoke: async (cmd, args) => {
      if (cmd === "pick_process_trace_dir") return pickReturn;
      if (cmd === "reset_process_trace_dir") return { dir: "/mock/default" };
      if (cmd === "open_process_trace_dir") return null;
      if (cmd === "voice_asr_corpus_manage") {
        const action = args?.input?.action;
        if (action === "chat_log_stats") {
          statsCalls += 1;
          return { total: 1, bytes: 120, trace: { bytes: statsBytes, days: statsBytes ? 1 : 0, enabled: traceStatus.enabled, available: true } };
        }
        if (action === "chat_log_list") {
          listCalls += 1;
          return {
            items: [{
              id: 101,
              at_ms: Date.now(),
              date: "2026-12-13",
              device_id: "dev-1",
              session_id: "s1",
              turn: 1,
              user_text: "测试录音",
              reply_text: "好的",
              has_audio: itemHasAudio,
            }],
            has_more: false,
            next_cursor: null,
          };
        }
      }
      return {};
    },
  });
  mockWindow.addEventListener("moss:process-trace-changed", (ev) => {
    dispatched.push(ev?.detail || {});
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;
  globalThis.fetch = async (url, init = {}) => {
    const u = String(url);
    const body = init.body ? JSON.parse(init.body) : {};
    if (u.endsWith("/api/settings")) {
      if ("process_trace_enabled" in body) traceStatus = { ...traceStatus, enabled: Boolean(body.process_trace_enabled) };
      return new Response(JSON.stringify({ success: true, result: { ok: true } }), { status: 200 });
    }
    if (u.endsWith("/api/process-trace")) {
      if (body.action === "clear") {
        traceStatus = { ...traceStatus, bytes: 0, days: 0 };
        statsBytes = 0;
        itemHasAudio = false;
      }
      return new Response(JSON.stringify({ success: true, result: traceStatus }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  try {
    const [{ ProcessTraceSection }, { LiveDebugTraces }, appDialog] = await Promise.all([
      server.ssrLoadModule("/src/components/ProcessTraceSection.jsx"),
      server.ssrLoadModule("/src/components/voice-builtin/LiveDebugTraces.jsx"),
      server.ssrLoadModule("/src/appDialog.js"),
    ]);
    // 自动确认弹窗，避免测试挂起
    const unsubDialog = appDialog.subscribe((req) => {
      if (req) appDialog.resolveDialog(req.id, true);
    });

    const traceHost = createHookHost(ProcessTraceSection);
    // ProcessTraceSection 内嵌 ProcessTracePanel，直接拿子组件并挂载以驱动真实 hooks
    const sectionEl = traceHost.render({ canEdit: true, hasVoice: true });
    const panelHost = createHookHost(sectionEl.type);
    panelHost.render(sectionEl.props);

    const tracesHost = createHookHost(LiveDebugTraces);
    const builtinProp = {
      status: { running: true, devices: [{ device_id: "dev-1", name: "客厅" }], debug_traces: [], process_trace_enabled: true },
      refresh: async () => { builtinRefreshes += 1; },
      setStatus: () => {},
    };
    tracesHost.render({ builtin: builtinProp, active: true });
    await tick(30);

    // 初始应显示“▶ 听录音”
    const hasListenBtn = (tree) => Boolean(
      findElement(tree, (el) => el.type === "button" && JSON.stringify(el.props?.children || "").includes("听录音")),
    );
    assert.equal(hasListenBtn(tracesHost.tree()), true, "清空前该轮有录音时应显示听录音按钮");

    const statsBefore = statsCalls;
    const listBefore = listCalls;
    const refreshBefore = builtinRefreshes;

    // 1. 关闭过程记录开关 -> 派发 moss:process-trace-changed
    const toggleInput = findElement(panelHost.tree(), (el) => el.type === "input" && el.props?.id === "settings-process-trace");
    assert.ok(toggleInput, "应找到完整过程记录开关");
    toggleInput.props.onChange({ target: { checked: false } });
    await tick(40);
    assert.ok(dispatched.length >= 1, "切换过程记录开关后应派发 moss:process-trace-changed");

    // 2. 换目录 -> 派发；打开目录不派发；取消选目录不派发
    const countAfterToggle = dispatched.length;
    const pickBtn = findElement(panelHost.tree(), (el) => el.props?.id === "settings-process-trace-pick");
    const openBtn = findElement(panelHost.tree(), (el) => el.props?.id === "settings-process-trace-open");
    assert.ok(pickBtn && openBtn);
    pickReturn = null;
    pickBtn.props.onClick();
    await tick(30);
    assert.equal(dispatched.length, countAfterToggle, "取消选择文件夹时不派发变更事件");

    openBtn.props.onClick();
    await tick(30);
    assert.equal(dispatched.length, countAfterToggle, "仅打开文件夹时不派发变更事件");

    pickReturn = { dir: "/mock/new-trace" };
    pickBtn.props.onClick();
    await tick(40);
    assert.equal(dispatched.length, countAfterToggle + 1, "更换保存目录后应派发 moss:process-trace-changed");

    // 3. 清空过程记录 -> 派发事件且 LiveDebugTraces 立即刷新统计、列表并隐藏“听录音”
    const clearBtn = findElement(panelHost.tree(), (el) => el.props?.id === "settings-process-trace-clear");
    assert.ok(clearBtn, "应找到清空过程记录按钮");
    clearBtn.props.onClick();
    await tick(50);

    assert.ok(dispatched.length >= countAfterToggle + 2, "清空过程记录后应派发 moss:process-trace-changed");
    assert.ok(builtinRefreshes > refreshBefore, "LiveDebugTraces 收到事件后应刷新 builtin 状态");
    assert.ok(statsCalls > statsBefore, "LiveDebugTraces 收到事件后应刷新统计");
    assert.ok(listCalls > listBefore, "LiveDebugTraces 收到事件后应刷新列表");
    assert.equal(hasListenBtn(tracesHost.tree()), false, "清空过程记录后，录音不可用不再显示「听录音」");

    unsubDialog();
    panelHost.unmount();
    tracesHost.unmount();
  } finally {
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.fetch = prevFetch;
  }
});

test("D-3a: VoiceHomeApprovalCard 批准 / 撤销派发 JOB_WAKEUP_EVENT，ApprovalCenter 操作后家居审批卡立即刷新", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevFetch = globalThis.fetch;

  let homeApprovalsCalls = 0;
  let wakeupCount = 0;
  const pendingHomeItem = {
    approval_id: "appr-home-1",
    digest: "abcd1234efgh5678",
    entity_id: "light.studio",
    service: "turn_on",
    parameters: {},
    summary: "打开工作室灯",
    device_suffix: "ee01",
    status: "pending",
    expires_at: Math.floor(Date.now() / 1000) + 300,
    can_approve: true,
    can_revoke: true,
    stale: false,
  };
  let items = [pendingHomeItem];

  const mockWindow = createMockWindow({
    invoke: async (cmd) => {
      if (cmd === "get_desktop_session") return "a".repeat(64);
      if (cmd === "voice_home_approvals") {
        homeApprovalsCalls += 1;
        return { approvals: structuredClone(items), can_control: true };
      }
      if (cmd === "voice_home_approval_cancel") {
        items = [];
        return { status: "rejected" };
      }
      if (cmd === "voice_home_approval_approve") {
        items = [];
        return { status: "executed", outcome: { phase: "completed", message: "已执行" } };
      }
      return {};
    },
  });
  mockWindow.addEventListener("moss:job-wakeup", () => {
    wakeupCount += 1;
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  docTarget.body = { nodeType: 1 };
  globalThis.window = mockWindow;
  globalThis.document = docTarget;
  globalThis.fetch = async (url) => {
    const u = String(url);
    if (u.includes("/v1/approvals") && u.includes("/reject")) {
      items = [];
      return new Response(JSON.stringify({ success: true, result: { status: "rejected" } }), { status: 200 });
    }
    if (u.includes("/v1/approvals")) {
      return new Response(
        JSON.stringify({
          success: true,
          result: {
            approvals: [{
              approval_id: "appr-home-1",
              digest: "abcd1234efgh5678",
              kind: "home_control",
              summary: "打开工作室灯",
              status: "pending",
              expires_at: Math.floor(Date.now() / 1000) + 300,
            }],
            server_time: Math.floor(Date.now() / 1000),
          },
        }),
        { status: 200 },
      );
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const cleanups = [];
  try {
    const [{ default: VoiceHomeApprovalCard }, { ApprovalCenter }, appDialog, authSession] = await Promise.all([
      server.ssrLoadModule("/src/components/VoiceHomeApprovalCard.jsx"),
      server.ssrLoadModule("/src/components/ApprovalCenter.jsx"),
      server.ssrLoadModule("/src/appDialog.js"),
      server.ssrLoadModule("/src/authSession.js"),
    ]);
    await authSession.refreshDesktopSession();
    cleanups.push(() => authSession.clearDesktopSession?.());
    cleanups.push(appDialog.subscribe((req) => {
      if (req) appDialog.resolveDialog(req.id, true);
    }));

    const homeHost = createHookHost(VoiceHomeApprovalCard);
    cleanups.push(() => homeHost.unmount());
    homeHost.render({ active: true });
    await tick(30);
    assert.equal(homeApprovalsCalls, 1, "首次挂载应读取家居审批");

    // 1. 家居审批卡批准 -> 派发 JOB_WAKEUP_EVENT
    const approveBtn = findElement(
      homeHost.tree(),
      (el) => el.type === "button" && el.props?.children === "批准执行一次",
    );
    assert.ok(approveBtn, "应找到批准执行一次按钮");
    approveBtn.props.onClick();
    await tick(40);
    assert.equal(wakeupCount, 1, "家居审批卡批准后应派发 JOB_WAKEUP_EVENT 刷新顶栏红标");

    // 2. 放回一条待批单并撤销 -> 派发 JOB_WAKEUP_EVENT
    items = [pendingHomeItem];
    homeHost.render({ active: false });
    await tick(10);
    homeHost.render({ active: true });
    await tick(30);
    const cancelBtn = findElement(
      homeHost.tree(),
      (el) => el.type === "button" && el.props?.children === "拒绝 / 撤销此请求",
    );
    assert.ok(cancelBtn, "应找到撤销按钮");
    cancelBtn.props.onClick();
    await tick(40);
    assert.equal(wakeupCount, 2, "家居审批卡撤销后应派发 JOB_WAKEUP_EVENT 刷新顶栏红标");

    // 3. 审批中心操作（拒绝）-> 派发 JOB_WAKEUP_EVENT 且常驻的 VoiceHomeApprovalCard 立即刷新
    items = [pendingHomeItem];
    const callsBeforeCenter = homeApprovalsCalls;
    const centerHost = createHookHost(ApprovalCenter);
    cleanups.push(() => centerHost.unmount());
    centerHost.render({ enabled: true, open: true, pendingApprovalSig: "sig-1", onOpenChange: () => {}, onPendingCountChange: () => {} });
    await tick(40);
    const rejectBtn = findElement(
      centerHost.tree(),
      (el) => el.type === "button" && JSON.stringify(el.props?.children || "").includes("拒绝"),
    );
    assert.ok(rejectBtn, "审批中心应显示拒绝按钮");
    rejectBtn.props.onClick();
    await tick(40);
    assert.ok(wakeupCount >= 3, "审批中心操作后应派发 JOB_WAKEUP_EVENT");
    assert.ok(homeApprovalsCalls > callsBeforeCenter, "审批中心操作后常驻家居审批卡应立即刷新");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.fetch = prevFetch;
  }
});

test("D-3b: 严格模式切换广播事件，AiPreviewCenter 与 VoiceAgentCard（含 strictEnabled prop）立即更新", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevFetch = globalThis.fetch;

  let strictState = false;
  const strictEvents = [];

  const mockWindow = createMockWindow({
    invoke: async (cmd, args) => {
      if (cmd === "get_desktop_session") return "b".repeat(64);
      if (cmd === "voice_strict_set") {
        strictState = Boolean(args?.enabled);
        return { enabled: strictState };
      }
      if (cmd === "voice_status") {
        return { strict: { enabled: strictState } };
      }
      if (cmd === "voice_agent_status") {
        return {
          strict_mode: strictState,
          settings: { enabled: true, workspace: "/tmp/ws", codex_executable: "/usr/bin/codex", claude_executable: "" },
          runs: [],
          detected: {},
        };
      }
      return {};
    },
  });
  mockWindow.addEventListener("moss:voice-strict-changed", (ev) => {
    strictEvents.push(ev?.detail);
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  docTarget.body = { nodeType: 1 };
  globalThis.window = mockWindow;
  globalThis.document = docTarget;
  globalThis.fetch = async (url) => {
    const u = String(url);
    if (u.includes("/api/workflow")) {
      return new Response(
        JSON.stringify({
          success: true,
          result: {
            workflows: [{
              workflow_id: "wf-ai-1",
              origin: "voice",
              status: "preview_ready",
              created_at: Math.floor(Date.now() / 1000),
              summary: "刻一个星形",
              artifacts: { width_mm: 20, height_mm: 20 },
            }],
          },
        }),
        { status: 200 },
      );
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const cleanups = [];
  try {
    const [{ voiceApi }, { default: VoiceAgentCard }, { AiPreviewCenter }, authSession] = await Promise.all([
      server.ssrLoadModule("/src/voiceApi.js"),
      server.ssrLoadModule("/src/components/VoiceAgentCard.jsx"),
      server.ssrLoadModule("/src/components/AiPreviewCenter.jsx"),
      server.ssrLoadModule("/src/authSession.js"),
    ]);
    await authSession.refreshDesktopSession();
    cleanups.push(() => authSession.clearDesktopSession?.());

    // 1. VoiceAgentCard 接收 strictEnabled=false 时显示严格模式警告，切到 strictEnabled=true 立即消失
    const agentHost = createHookHost(VoiceAgentCard);
    cleanups.push(() => agentHost.unmount());
    agentHost.render({ active: true, strictEnabled: false });
    await tick(30);
    const hasAgentStrictWarn = (tree) => Boolean(
      findElement(tree, (el) => typeof el.props?.children === "string" && el.props.children.includes("严格模式当前未开启")),
    );
    assert.equal(hasAgentStrictWarn(agentHost.tree()), true, "strictEnabled=false 时应显示严格模式未开启提示");

    agentHost.render({ active: true, strictEnabled: true });
    await tick(20);
    assert.equal(hasAgentStrictWarn(agentHost.tree()), false, "strictEnabled=true 后提示应立即消失，不等 5 秒轮询");

    // 2. AiPreviewCenter 展示预览时，调用 voiceApi.strictSet(true, true) 立即广播并更新严格模式提示
    const previewHost = createHookHost(AiPreviewCenter);
    cleanups.push(() => previewHost.unmount());
    previewHost.render({ enabled: true, open: true, aiPreviewSig: "ai-1", onOpenChange: () => {}, onPendingCountChange: () => {} });
    await tick(40);

    await voiceApi.strictSet(true, true);
    await tick(30);
    assert.equal(strictEvents.length, 1, "strictSet 应广播 moss:voice-strict-changed");
    assert.equal(strictEvents[0]?.enabled, true);

    const previewText = JSON.stringify(previewHost.tree());
    assert.match(previewText, /严格模式/, "AiPreviewCenter 收到严格模式开启事件后应立即显示严格模式提示");

    // 关闭严格模式 -> 广播 false，独立挂载的 VoiceAgentCard（不传 prop）也能收到事件并更新
    const standaloneAgent = createHookHost(VoiceAgentCard);
    cleanups.push(() => standaloneAgent.unmount());
    standaloneAgent.render({ active: true });
    await tick(30);
    assert.equal(hasAgentStrictWarn(standaloneAgent.tree()), false, "开启状态下不显示未开启警告");

    await voiceApi.strictSet(false, true);
    await tick(30);
    assert.equal(hasAgentStrictWarn(standaloneAgent.tree()), true, "strictSet(false) 后 VoiceAgentCard 应立即更新显示警告");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.fetch = prevFetch;
  }
});

test("D-3c: VoiceWakeWordCard 重新显示时立即拉一次；VoiceSpeakerCard 下拉显示设备备注名", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;

  let wakeCalls = 0;
  const mockWindow = createMockWindow({
    invoke: async (cmd) => {
      if (cmd === "voice_wakeword_status") {
        wakeCalls += 1;
        return {
          word: { text: "你好小智", command: "ni hao xiao zhi", threshold: 0.2 },
          devices: [],
          deliveries: [],
        };
      }
      if (cmd === "voice_speaker_manage") {
        return {
          enrollment: { active: false, collected: 0, message: "就绪" },
          speakers: [],
          sessions: [
            { device_id: "aa:bb:cc:dd:ee:01", name: "工作间小智", session_id: "sess-1" },
            { device_id: "aa:bb:cc:dd:ee:02", name: "", session_id: "sess-2" },
          ],
          recognition_enabled: false,
          personal_memory_enabled: false,
          calibration: { state: "none" },
          test_clips: {},
          warning: null,
        };
      }
      if (cmd === "voice_context_manage") {
        return { retrieval: true, extraction: true };
      }
      return {};
    },
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;

  const cleanups = [];
  try {
    const [{ default: VoiceWakeWordCard }, { default: VoiceSpeakerCard }] = await Promise.all([
      server.ssrLoadModule("/src/components/VoiceWakeWordCard.jsx"),
      server.ssrLoadModule("/src/components/VoiceSpeakerCard.jsx"),
    ]);

    // 1. VoiceWakeWordCard 隐藏后重新显示 -> 立即拉一次（不依赖 5 秒定时器）
    let surfaceVisible = true;
    const wakeHost = createHookHost(VoiceWakeWordCard, { getSurfaceVisible: () => surfaceVisible });
    cleanups.push(() => wakeHost.unmount());
    wakeHost.render({});
    await tick(30);
    assert.equal(wakeCalls, 1, "首次挂载拉一次");

    surfaceVisible = false;
    wakeHost.render({});
    await tick(20);
    assert.equal(wakeCalls, 1, "隐藏期间不拉");

    surfaceVisible = true;
    wakeHost.render({});
    await tick(30);
    assert.equal(wakeCalls, 2, "重新显示时应立即拉一次唤醒词状态");

    // 2. VoiceSpeakerCard 下拉显示设备备注名，无备注名时回退 device_id
    const speakerHost = createHookHost(VoiceSpeakerCard);
    cleanups.push(() => speakerHost.unmount());
    speakerHost.render({ active: true });
    await tick(30);
    const select = findElement(speakerHost.tree(), (el) => el.type === "select");
    assert.ok(select, "应找到采集设备下拉框");
    const selectText = JSON.stringify(select.props.children);
    assert.match(selectText, /工作间小智/, "已备注设备应显示备注名");
    assert.match(selectText, /aa:bb:cc:dd:ee:02/, "未备注设备应回退显示 device_id");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
  }
});

test("D-4a: REMOTE_MODELS_CACHE 在提交非空密钥或删除供应商时按 modelsUrl 清缓存（保留其他地址）", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;

  const baseStatus = {
    running: false,
    models: {
      llm: {
        active_id: "p1",
        configured: true,
        key_set: true,
        url: "https://api.example.com/v1",
        model: "old-model",
        profiles: [
          { id: "p1", name: "主力", kind: "openai", url: "https://api.example.com/v1", model: "old-model", key_set: true },
        ],
      },
    },
    local: { colab: { active: false }, settings: {} },
  };
  let currentStatus = structuredClone(baseStatus);
  const mockWindow = createMockWindow({
    invoke: async (cmd, args) => {
      if (cmd === "voice_builtin_models_save") {
        if (Array.isArray(args?.clear) && args.clear.includes("llm")) {
          currentStatus = {
            ...baseStatus,
            models: { llm: { active_id: "default", configured: false, key_set: false, url: "", model: "", profiles: [] } },
          };
        }
        return structuredClone(currentStatus);
      }
      if (cmd === "voice_builtin_models_list") {
        return { models: ["fresh-model-after-key"], detail: "ok" };
      }
      return {};
    },
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;

  const cleanups = [];
  try {
    const [cacheMod, { BuiltinModelGroup }, appDialog] = await Promise.all([
      server.ssrLoadModule("/src/components/voice-builtin/remoteModelsCache.js"),
      server.ssrLoadModule("/src/components/voice-builtin/BuiltinModelGroup.jsx"),
      server.ssrLoadModule("/src/appDialog.js"),
    ]);
    cleanups.push(appDialog.subscribe((req) => {
      if (req) appDialog.resolveDialog(req.id, true);
    }));
    const { REMOTE_MODELS_CACHE, remoteCacheKey } = cacheMod;
    REMOTE_MODELS_CACHE.clear();
    cleanups.push(() => REMOTE_MODELS_CACHE.clear());

    const sameUrlLlmKey = remoteCacheKey("llm", { profile_id: "p1", url: "https://api.example.com/v1", api_key: "" }, { key_set: true, url: "https://api.example.com/v1" }, false);
    const sameUrlAsrKey = remoteCacheKey("asr", { profile_id: "a1", url: "https://api.example.com/v1/audio/transcriptions", api_key: "" }, { key_set: false, url: "https://api.example.com/v1/audio/transcriptions" }, true);
    const otherUrlKey = remoteCacheKey("llm", { profile_id: "p2", url: "https://other.example.com/v1", api_key: "" }, { key_set: true, url: "https://other.example.com/v1" }, false);

    REMOTE_MODELS_CACHE.set(sameUrlLlmKey, { items: ["stale-key-a-model"] });
    REMOTE_MODELS_CACHE.set(sameUrlAsrKey, { items: ["stale-key-a-asr"] });
    REMOTE_MODELS_CACHE.set(otherUrlKey, { items: ["keep-other-vendor"] });

    // 1. 提交非空密钥保存 -> 按 modelsUrl 清掉同源全部缓存，保留其他供应商缓存
    const host = createHookHost(BuiltinModelGroup);
    cleanups.push(() => host.unmount());
    const builtinProp = { status: currentStatus, setStatus: (next) => { currentStatus = next; }, busy: "", setBusy: () => {} };
    host.render({ section: "llm", builtin: builtinProp });
    await tick(30);

    const keyInput = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.type === "password" && typeof el.props?.onChange === "function",
    );
    assert.ok(keyInput, "应找到 API Key 输入框");
    keyInput.props.onChange({ target: { value: "sk-new-key-b" } });
    await tick(20);

    const saveBar = findElement(host.tree(), (el) => typeof el.props?.onSave === "function");
    assert.ok(saveBar, "应找到 SaveBar");
    saveBar.props.onSave();
    await tick(40);

    assert.equal(REMOTE_MODELS_CACHE.has(sameUrlAsrKey), false, "提交非空密钥后同 modelsUrl 的跨分区缓存必须被清除");
    assert.equal(REMOTE_MODELS_CACHE.get(sameUrlLlmKey)?.items?.[0] === "stale-key-a-model", false, "提交非空密钥后不得残留旧密钥模型列表");
    assert.equal(REMOTE_MODELS_CACHE.has(otherUrlKey), true, "其他供应商 URL 的缓存不应被误清");

    // 2. 删除供应商 -> 同样按 modelsUrl 清掉同源缓存（含跨分区）
    REMOTE_MODELS_CACHE.set(sameUrlLlmKey, { items: ["stale-before-delete"] });
    REMOTE_MODELS_CACHE.set(sameUrlAsrKey, { items: ["stale-asr-before-delete"] });
    host.render({ section: "llm", builtin: { ...builtinProp, status: currentStatus } });
    await tick(20);
    const deleteBtn = findElement(
      host.tree(),
      (el) => el.type === "button" && String(el.props?.id || "").includes("model-clear"),
    );
    assert.ok(deleteBtn, "应找到删除供应商按钮");
    deleteBtn.props.onClick();
    await tick(40);

    assert.equal(REMOTE_MODELS_CACHE.has(sameUrlLlmKey), false, "删除供应商后应清除本分区缓存");
    assert.equal(REMOTE_MODELS_CACHE.has(sameUrlAsrKey), false, "删除供应商后应按 modelsUrl 清除同源跨分区缓存");
    assert.equal(REMOTE_MODELS_CACHE.has(otherUrlKey), true, "删除供应商不应误清其他 URL 缓存");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
  }
});

test("D-4b: JevSettingsSection 重新显示时重拉 /api/jev/status，有未保存草稿时不冲掉输入", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevFetch = globalThis.fetch;

  let statusCalls = 0;
  let serverJev = { enabled: true, configured: true, masked_key: "sk-or-...1111", model: "typesafe/jev-1.14", source: "jev_api_key", reason: "" };
  const mockWindow = createMockWindow({ invoke: async () => ({}) });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;
  globalThis.fetch = async (url) => {
    if (String(url).endsWith("/api/jev/status")) {
      statusCalls += 1;
      return new Response(JSON.stringify({ success: true, result: structuredClone(serverJev) }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const cleanups = [];
  try {
    const { JevSettingsSection } = await server.ssrLoadModule("/src/components/JevSettingsSection.jsx");
    let surfaceVisible = true;
    const host = createHookHost(JevSettingsSection, { getSurfaceVisible: () => surfaceVisible });
    cleanups.push(() => host.unmount());

    host.render({ frame: "voice", builtin: { status: { jev: { active_id: "p1", key_set: true, feedback_ready: true } } } });
    await tick(30);
    assert.equal(statusCalls, 1, "首次挂载拉一次 /api/jev/status");

    surfaceVisible = false;
    host.render({ frame: "voice", builtin: { status: { jev: { active_id: "p1", key_set: true, feedback_ready: true } } } });
    await tick(20);
    assert.equal(statusCalls, 1, "隐藏期间不重拉");

    serverJev = { ...serverJev, masked_key: "sk-or-...9999", model: "typesafe/jev-1.15" };
    surfaceVisible = true;
    host.render({ frame: "voice", builtin: { status: { jev: { active_id: "p1", key_set: true, feedback_ready: true } } } });
    await tick(30);
    assert.equal(statusCalls, 2, "重新显示时应立即重拉 /api/jev/status");
    assert.match(JSON.stringify(host.tree()), /sk-or-\.\.\.9999/, "重拉后界面应更新新密钥掩码");

    // 输入未保存的新密钥草稿，再次切换可见性 -> 刷新只读掩码但不清空用户刚输入的草稿
    const keyInput = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.type === "password" && typeof el.props?.onChange === "function",
    );
    assert.ok(keyInput, "应找到 Jev 密钥输入框");
    keyInput.props.onChange({ target: { value: "sk-draft-unsaved" } });
    await tick(20);

    serverJev = { ...serverJev, enabled: false, masked_key: "sk-or-...7777" };
    surfaceVisible = false;
    host.render({ frame: "voice", builtin: { status: { jev: { active_id: "p1", key_set: true, feedback_ready: true } } } });
    await tick(10);
    surfaceVisible = true;
    host.render({ frame: "voice", builtin: { status: { jev: { active_id: "p1", key_set: true, feedback_ready: true } } } });
    await tick(30);
    assert.equal(statusCalls, 3, "草稿存在时重新显示仍应拉取只读状态");
    const draftInputAfter = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.value === "sk-draft-unsaved",
    );
    assert.ok(draftInputAfter, "重新显示刷新不能冲掉用户正在输入的 Jev 密钥草稿");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.fetch = prevFetch;
  }
});

test("F9: JevSettingsSection 复用大模型密钥时隐藏删除并提示“来自对话大模型配置”，且永不渲染明文回看按钮", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevFetch = globalThis.fetch;

  let serverJev = {
    enabled: true,
    configured: true,
    masked_key: "sk-or-...llm1",
    model: "typesafe/jev-1.14",
    source: "openrouter_llm_reuse",
    key_owner: "llm_reuse",
    reason: "",
  };
  const mockWindow = createMockWindow({ invoke: async () => ({}) });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;
  const settingsPayloads = [];
  let nextSaveConflict = false;
  globalThis.fetch = async (url, init = {}) => {
    if (String(url).endsWith("/api/jev/status")) {
      return new Response(JSON.stringify({ success: true, result: structuredClone(serverJev) }), { status: 200 });
    }
    if (String(url).endsWith("/api/settings") && (init.method || "GET").toUpperCase() === "POST") {
      const body = JSON.parse(init.body || "{}");
      settingsPayloads.push(body);
      if (nextSaveConflict) {
        nextSaveConflict = false;
        return new Response(
          JSON.stringify({
            success: false,
            result: "密钥目标已变化，请刷新后再保存或删除",
            detail: { error_code: "jev_key_target_changed" },
          }),
          { status: 409 },
        );
      }
      return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const cleanups = [];
  try {
    const { JevSettingsSection } = await server.ssrLoadModule("/src/components/JevSettingsSection.jsx");
    const host = createHookHost(JevSettingsSection, { getSurfaceVisible: () => true });
    cleanups.push(() => host.unmount());

    host.render({ frame: "voice", builtin: { status: { jev: { active_id: "", key_set: false, feedback_ready: true } } } });
    await tick(30);

    const tree = host.tree();
    const treeJson = JSON.stringify(tree);
    assert.match(treeJson, /来自对话大模型配置/, "复用大模型密钥时应明示“来自对话大模型配置”");
    const revealBtn = findElement(
      tree,
      (el) => el.type === "button" && /查看 Jev API Key|隐藏 Jev API Key/.test(String(el.props?.["aria-label"] || "")),
    );
    const deleteBtn = findElement(
      tree,
      (el) => el.type === "button" && el.props?.["aria-label"] === "删除 Jev API Key",
    );
    assert.equal(revealBtn, null, "复用大模型密钥时不存在查看按钮");
    assert.equal(deleteBtn, null, "复用大模型密钥时必须隐藏删除按钮");

    // 切回 Jev 自身密钥（jev / voice_profile）时恢复显示删除按钮与掩码重填框，但因 /api/jev/reveal 已下线绝不渲染明文查看/隐藏按钮
    serverJev = {
      ...serverJev,
      source: "openrouter",
      key_owner: "jev",
      masked_key: "sk-or-...own9",
    };
    host.render({ frame: "voice", builtin: { status: { jev: { active_id: "default", key_set: true, feedback_ready: true } } } });
    await tick(30);
    const ownTree = host.tree();
    assert.equal(
      findElement(
        ownTree,
        (el) => el.type === "button" && /查看 Jev API Key|隐藏 Jev API Key/.test(String(el.props?.["aria-label"] || "")),
      ),
      null,
      "自有 Jev 密钥时也不得渲染明文查看或隐藏按钮（/api/jev/reveal 已下线）",
    );
    assert.ok(
      findElement(ownTree, (el) => el.type === "button" && el.props?.["aria-label"] === "删除 Jev API Key"),
      "自有 Jev 密钥时应显示删除按钮",
    );
    assert.ok(
      findElement(
        ownTree,
        (el) => el.type === "input" && el.props?.type === "password" && el.props?.placeholder === "sk-or-...own9",
      ),
      "自有 Jev 密钥时应保留掩码占位符与密码重填输入框",
    );

    // 先在 OpenRouter 态输入未保存密钥草稿，再切往 TypeSafe 官方直连：草稿密钥必须被清空，且绝不误标“来自对话大模型配置”
    const orDraftInput = findElement(
      ownTree,
      (el) => el.type === "input" && el.props?.type === "password" && typeof el.props?.onChange === "function",
    );
    orDraftInput.props.onChange({ target: { value: "fake-draft-before-switch" } });
    await tick(20);
    assert.ok(
      findElement(host.tree(), (el) => el.type === "input" && el.props?.value === "fake-draft-before-switch"),
    );

    serverJev = {
      enabled: true,
      configured: false,
      endpoint: "https://api.typesafe.ai/v1/systemone",
      masked_key: "",
      model: "jev-latest",
      source: "unconfigured",
      key_owner: "none",
      key_target: "typesafe",
      reason: "未配置 TypeSafe API Key",
    };
    host.render({
      frame: "voice",
      builtin: {
        status: {
          jev: {
            active_id: "ts-1",
            key_set: false,
            openrouter_llm_key_set: true,
            feedback_ready: false,
            profiles: [
              { id: "or-1", name: "OpenRouter 1.14", url: "https://openrouter.ai/api/alpha/decisions", model: "typesafe/jev-1.14", key_set: true },
              { id: "ts-1", name: "TypeSafe Jev", url: "https://api.typesafe.ai/v1/systemone", model: "jev-latest", key_set: false },
            ],
          },
        },
      },
    });
    await tick(30);
    const tsTree = host.tree();
    const tsJson = JSON.stringify(tsTree);
    assert.match(tsJson, /TypeSafe · Jev 判断服务/, "key_target=typesafe 时标题应切换为 TypeSafe");
    assert.match(tsJson, /TypeSafe 官方直连/, "key_target=typesafe 时说明应标识 TypeSafe 官方直连");
    assert.doesNotMatch(tsJson, /来自对话大模型配置/, "key_target=typesafe 时绝不误标复用大模型 OpenRouter 密钥");
    const tsKeyInput = findElement(
      tsTree,
      (el) => el.type === "input" && el.props?.type === "password" && el.props?.placeholder === "输入 TypeSafe API Key",
    );
    assert.ok(tsKeyInput, "key_target=typesafe 未填密钥时占位提示应为输入 TypeSafe API Key");
    assert.equal(tsKeyInput.props.value, "", "key_target 切到 typesafe 后必须清空之前未保存的 OpenRouter 密钥草稿");
    assert.match(tsJson, /TypeSafe Jev · jev-latest/, "已保存供应商切换栏应同时展示 TypeSafe 条目");

    // 复现 1：source === "typesafe_fallback" 但 key_target === "openrouter"（激活 relay + 回退 TypeSafe）
    // 必须严格按 key_target 渲染 OpenRouter 标签，保存时提交 jev_api_key_target: "openrouter"
    serverJev = {
      enabled: true,
      configured: true,
      endpoint: "https://api.typesafe.ai/v1/systemone",
      masked_key: "",
      model: "jev-latest",
      source: "typesafe_fallback",
      key_owner: "voice_profile",
      key_target: "openrouter",
      reason: "",
    };
    host.render({
      frame: "voice",
      builtin: { status: { jev: { active_id: "relay", key_set: true, feedback_ready: true } } },
    });
    await tick(30);
    const fbOrTree = host.tree();
    const fbOrJson = JSON.stringify(fbOrTree);
    assert.match(fbOrJson, /OpenRouter · Jev 判断服务/, "source=typesafe_fallback 但 key_target=openrouter 时必须渲染 OpenRouter 标题");
    assert.doesNotMatch(fbOrJson, /TypeSafe · Jev 判断服务/);
    const fbOrInput = findElement(
      fbOrTree,
      (el) => el.type === "input" && el.props?.type === "password" && el.props?.placeholder === "输入 OpenRouter API Key",
    );
    assert.ok(fbOrInput, "key_target=openrouter 时占位必须为输入 OpenRouter API Key");
    fbOrInput.props.onChange({ target: { value: "fake-openrouter-write-key" } });
    await tick(20);
    const saveBtnOr = findElement(
      host.tree(),
      (el) => el.type === "button" && String(el.props?.children || "").includes("保存 Jev 设置"),
    );
    assert.ok(saveBtnOr);
    await saveBtnOr.props.onClick();
    await tick(30);
    assert.equal(settingsPayloads.at(-1)?.jev_api_key, "fake-openrouter-write-key");
    assert.equal(settingsPayloads.at(-1)?.jev_api_key_target, "openrouter");

    // 复现 2：source === "local_jev" 但 key_target === "typesafe"（本地 OneJev + 激活 TypeSafe 云端条目）
    // 必须严格按 key_target 渲染 TypeSafe 标签，保存时提交 jev_api_key_target: "typesafe"
    serverJev = {
      enabled: true,
      configured: true,
      endpoint: "http://127.0.0.1:18090/v1/systemone",
      masked_key: "",
      model: "onejev_1_6_0_8b",
      source: "local_jev",
      key_owner: "none",
      key_target: "typesafe",
      reason: "",
    };
    host.render({
      frame: "voice",
      builtin: { status: { jev: { active_id: "ts-1", key_set: false, feedback_ready: true } } },
    });
    await tick(30);
    const localTsTree = host.tree();
    const localTsJson = JSON.stringify(localTsTree);
    assert.match(localTsJson, /TypeSafe · Jev 判断服务/, "source=local_jev 但 key_target=typesafe 时必须渲染 TypeSafe 标题");
    const localTsInput = findElement(
      localTsTree,
      (el) => el.type === "input" && el.props?.type === "password" && el.props?.placeholder === "输入 TypeSafe API Key",
    );
    assert.ok(localTsInput, "source=local_jev 但 key_target=typesafe 时占位必须为输入 TypeSafe API Key");
    localTsInput.props.onChange({ target: { value: "fake-typesafe-write-key" } });
    await tick(20);
    const saveBtnTs = findElement(
      host.tree(),
      (el) => el.type === "button" && String(el.props?.children || "").includes("保存 Jev 设置"),
    );
    await saveBtnTs.props.onClick();
    await tick(30);
    assert.equal(settingsPayloads.at(-1)?.jev_api_key, "fake-typesafe-write-key");
    assert.equal(settingsPayloads.at(-1)?.jev_api_key_target, "typesafe");

    // 409 jev_key_target_changed：后端拒绝写入时清空草稿密钥并重拉 /api/jev/status 刷新为新 key_target
    const localTsInput2 = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.type === "password",
    );
    localTsInput2.props.onChange({ target: { value: "fake-stale-ts-key" } });
    await tick(20);
    nextSaveConflict = true;
    serverJev = { ...serverJev, key_target: "openrouter" };
    const saveBtnConflict = findElement(
      host.tree(),
      (el) => el.type === "button" && String(el.props?.children || "").includes("保存 Jev 设置"),
    );
    // showAlert 在无 AppDialogHost 时挂起等待确认，不阻塞状态刷新检查
    void saveBtnConflict.props.onClick();
    await tick(40);
    assert.equal(settingsPayloads.at(-1)?.jev_api_key_target, "typesafe");
    const refreshedInput = findElement(
      host.tree(),
      (el) => el.type === "input" && el.props?.type === "password",
    );
    assert.equal(refreshedInput.props.value, "", "409 jev_key_target_changed 时必须清空草稿密钥");
    assert.equal(refreshedInput.props.placeholder, "输入 OpenRouter API Key", "409 后自动重拉状态切换为最新 key_target");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.fetch = prevFetch;
  }
});

test("F14: VoiceHomeCard 保存白名单 / 令牌 / 控制授权 / 恢复备份成功后派发 JOB_WAKEUP_EVENT", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;

  let revision = 1;
  let credRevision = 1;
  let keyConfigured = true;
  let voiceControlEnabled = false;
  const baseSettings = {
    enabled: false,
    base_url: "https://ha.example.test:8123/",
    entities: [{ entity_id: "light.desk", alias: "书桌灯", enabled: true, policy: "ask", media: [] }],
  };
  const wakeupDetails = [];
  const mockWindow = createMockWindow({
    invoke: async (cmd, args) => {
      if (cmd === "voice_home_status") {
        return {
          revision,
          credential_revision: credRevision,
          key_configured: keyConfigured,
          recovery_only: false,
          voice_read_enabled: false,
          voice_control_enabled: voiceControlEnabled,
          settings: structuredClone(baseSettings),
        };
      }
      if (cmd === "voice_home_save") {
        revision += 1;
        return {
          revision,
          settings: args?.input?.settings || structuredClone(baseSettings),
          voice_read_enabled: false,
          voice_control_enabled: false,
        };
      }
      if (cmd === "voice_home_token_save") {
        credRevision += 1;
        keyConfigured = args?.input?.action === "set";
        return {
          credential_revision: credRevision,
          key_configured: keyConfigured,
        };
      }
      if (cmd === "voice_home_control_consent") {
        voiceControlEnabled = Boolean(args?.input?.enabled);
        return { voice_control_enabled: voiceControlEnabled };
      }
      if (cmd === "voice_home_backup_restore") {
        revision += 1;
        credRevision += 1;
        keyConfigured = false;
        voiceControlEnabled = false;
        return {
          revision,
          credential_revision: credRevision,
          settings: { enabled: false, base_url: "https://ha.example.test:8123/", entities: [] },
        };
      }
      return {};
    },
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;

  const cleanups = [];
  try {
    const [{ default: VoiceHomeCard }, { JOB_WAKEUP_EVENT }, appDialog] = await Promise.all([
      server.ssrLoadModule("/src/components/VoiceHomeCard.jsx"),
      server.ssrLoadModule("/src/api/client.js"),
      server.ssrLoadModule("/src/appDialog.js"),
    ]);
    const onWakeup = (ev) => wakeupDetails.push(ev?.detail || {});
    mockWindow.addEventListener(JOB_WAKEUP_EVENT, onWakeup);
    cleanups.push(() => mockWindow.removeEventListener(JOB_WAKEUP_EVENT, onWakeup));
    cleanups.push(appDialog.subscribe((req) => {
      if (req) appDialog.resolveDialog(req.id, true);
    }));

    const host = createHookHost(VoiceHomeCard);
    cleanups.push(() => host.unmount());
    host.render({ active: true });
    await tick(30);

    // 1. 保存白名单
    const saveBtn = findElement(host.tree(), (el) => el.type === "button" && el.props?.id === "voice-home-save-entities");
    assert.ok(saveBtn, "应找到保存所选设备按钮");
    await saveBtn.props.onClick();
    await tick(30);
    assert.equal(wakeupDetails.length, 1, "保存白名单成功后应派发 JOB_WAKEUP_EVENT");

    // 2. 开启/关闭控制授权
    const consentBtn = findElement(host.tree(), (el) => el.type === "button" && el.props?.id === "voice-home-control-consent");
    assert.ok(consentBtn, "应找到控制授权按钮");
    await consentBtn.props.onClick();
    await tick(30);
    assert.equal(wakeupDetails.length, 2, "更改控制授权成功后应派发 JOB_WAKEUP_EVENT");

    // 3. 撤销令牌
    const revokeBtn = findElement(host.tree(), (el) => el.type === "button" && el.props?.children === "撤销令牌");
    assert.ok(revokeBtn, "应找到撤销令牌按钮");
    await revokeBtn.props.onClick();
    await tick(30);
    assert.equal(wakeupDetails.length, 3, "保存/撤销令牌成功后应派发 JOB_WAKEUP_EVENT");

    // 4. 恢复备份
    const backupArea = findElement(host.tree(), (el) => el.type === "textarea" && el.props?.rows === 5);
    assert.ok(backupArea, "应找到备份 JSON 输入框");
    backupArea.props.onChange({ target: { value: "{\"version\":1}" } });
    await tick(20);
    const restoreBtn = findElement(
      host.tree(),
      (el) => el.type === "button" && el.props?.children === "从粘贴的备份恢复（撤销旧令牌）",
    );
    assert.ok(restoreBtn, "应找到恢复备份按钮");
    await restoreBtn.props.onClick();
    await tick(30);
    assert.equal(wakeupDetails.length, 4, "恢复备份成功后应派发 JOB_WAKEUP_EVENT");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
  }
});

test("D-4c: VoicePluginsCard 状态签名纳入 llm.key_set 与 llm.configured，改密钥后立即重拉", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;

  let pluginStatusCalls = 0;
  const mockWindow = createMockWindow({
    invoke: async (cmd) => {
      if (cmd === "voice_plugins_status") {
        pluginStatusCalls += 1;
        return {
          settings: { llm_web_search: false, search_enabled: false },
          keys: {},
          llm_native_search: { supported: pluginStatusCalls > 1, reason: pluginStatusCalls > 1 ? "" : "缺少密钥" },
        };
      }
      return {};
    },
  });
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;

  const cleanups = [];
  try {
    const { default: VoicePluginsCard } = await server.ssrLoadModule("/src/components/VoicePluginsCard.jsx");
    const host = createHookHost(VoicePluginsCard);
    cleanups.push(() => host.unmount());

    const statusNoKey = {
      models: { llm: { active_id: "p1", url: "https://api.example.com/v1", model: "gpt-4o", configured: false, key_set: false } },
      local: { colab: { active: false, enabled: false, llm_model: "" } },
      timings: [],
    };
    host.render({ active: true, status: statusNoKey });
    await tick(30);
    assert.equal(pluginStatusCalls, 1, "首次挂载拉一次插件状态");

    // 只改 llm.key_set 和 llm.configured（URL / model / active_id 均不变）-> 必须触发重拉
    const statusWithKey = {
      ...statusNoKey,
      models: { llm: { ...statusNoKey.models.llm, configured: true, key_set: true } },
    };
    host.render({ active: true, status: statusWithKey });
    await tick(30);
    assert.equal(pluginStatusCalls, 2, "仅 llm.key_set / llm.configured 变化时 VoicePluginsCard 应重拉状态");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
  }
});

test("D-5a: system/info 同步雕刻路线与文字起点、只读端禁用沿外轮廓、只读端 useTextOrigin 不在 focus 静默冲回", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevFetch = globalThis.fetch;

  const routeEvents = [];
  const originEvents = [];
  const mockWindow = createMockWindow({ invoke: async () => ({}) });
  // 模拟局域网只读客户端
  mockWindow.location = {
    protocol: "http:",
    hostname: "192.0.2.50",
    origin: "http://192.0.2.50:8080",
    href: "http://192.0.2.50:8080/",
    pathname: "/",
    search: "",
  };
  mockWindow.addEventListener("moss:engrave-route", (ev) => routeEvents.push(ev?.detail?.route));
  mockWindow.addEventListener("moss:text-origin", (ev) => originEvents.push(ev?.detail?.origin));
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;
  globalThis.fetch = async (url) => {
    const u = String(url);
    if (u.endsWith("/api/text-origin")) {
      return new Response(JSON.stringify({ success: true, result: { origin: "center" } }), { status: 200 });
    }
    if (u.endsWith("/api/engrave-route")) {
      return new Response(JSON.stringify({ success: true, result: { route: "vector" } }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const cleanups = [];
  try {
    const [routeMod, originMod, { DrawSendCard }, { WorkbenchMonitorCard }, { WorkbenchTextTool }] = await Promise.all([
      server.ssrLoadModule("/src/useEngraveRoute.js"),
      server.ssrLoadModule("/src/useTextOrigin.js"),
      server.ssrLoadModule("/src/components/draw/DrawSendCard.jsx"),
      server.ssrLoadModule("/src/components/workbench/WorkbenchMonitorCard.jsx"),
      server.ssrLoadModule("/src/components/workbench/WorkbenchTextTool.jsx"),
    ]);

    // 1. /api/system/info 轮询同步函数存在并广播变更
    assert.equal(typeof routeMod.syncEngraveRouteFromSystemInfo, "function", "应导出 syncEngraveRouteFromSystemInfo");
    assert.equal(typeof originMod.syncTextOriginFromSystemInfo, "function", "应导出 syncTextOriginFromSystemInfo");
    routeMod.syncEngraveRouteFromSystemInfo("image");
    originMod.syncTextOriginFromSystemInfo("lower_left");
    assert.equal(routeEvents.at(-1), "image", "轮询到 laser_engrave_route 变化时应广播");
    assert.equal(originEvents.at(-1), "lower_left", "轮询到 laser_text_origin 变化时应广播");

    // 2. 只读端禁用“沿外轮廓”复选框（画板与工作台两处）
    const drawTree = DrawSendCard({
      form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" },
      busy: false,
      excalidrawAPI: {},
      workflowId: "wf-1",
      result: { result: { status: "preview_ready", artifacts: { frame_hull_mm: [[0, 0], [10, 0], [10, 10]] } } },
      web: {},
      jobSummary: { actual_width_mm: 10, actual_height_mm: 10 },
      previewStale: false,
      hostReady: true,
      canActOnWorkflow: true,
      canConfirmSend: true,
      summaryAllowsSend: true,
      framingShape: "hull",
      setFramingShape: () => {},
      framingShapeReadOnly: true,
      motionPayload: {},
    });
    const drawHull = findElement(drawTree, (el) => el.type === "input" && el.props?.id === "draw-framing-hull");
    assert.ok(drawHull, "应渲染画板沿外轮廓复选框");
    assert.equal(drawHull.props.disabled, true, "只读端必须禁用画板「沿外轮廓」复选框");

    const wbTree = WorkbenchMonitorCard({
      onNavigate: () => {},
      previewUrl: "",
      previewStale: false,
      currentWorkflow: {
        workflow_id: "wf-2",
        artifacts: {
          frame_mm: { min_x: 0, min_y: 0, max_x: 10, max_y: 10 },
          frame_hull_mm: [[0, 0], [10, 0], [10, 10]],
        },
      },
      dimensions: { width: 10, height: 10 },
      sendProgress: null,
      gcodeText: "",
      timeEstimate: null,
      busy: false,
      framingBusy: false,
      overlayStatus: "ready",
      framingShape: "hull",
      setFramingShape: () => {},
      framingShapeReadOnly: true,
      connectionForm: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" },
      motionPayload: {},
    });
    const wbHull = findElement(wbTree, (el) => el.type === "input" && el.props?.id === "wb-framing-hull");
    assert.ok(wbHull, "应渲染工作台沿外轮廓复选框");
    assert.equal(wbHull.props.disabled, true, "只读端必须禁用工作台「沿外轮廓」复选框");

    // 3. 只读端 useTextOrigin 临时改动后，focus / visibilitychange / system/info 不得静默冲回
    let latestOrigin = null;
    function OriginProbe() {
      latestOrigin = originMod.useTextOrigin();
      return null;
    }
    const originHost = createHookHost(OriginProbe);
    cleanups.push(() => originHost.unmount());
    originHost.render({});
    await tick(30);
    assert.equal(latestOrigin.readOnly, true);
    assert.equal(latestOrigin.origin, "center");

    await latestOrigin.setOrigin("lower_left");
    await tick(20);
    assert.equal(latestOrigin.origin, "lower_left", "只读端用户临时切换对刀起点应生效");

    mockWindow.dispatchEvent(new Event("focus"));
    originMod.syncTextOriginFromSystemInfo("center");
    await tick(30);
    assert.equal(latestOrigin.origin, "lower_left", "只读端 focus 与轮询不得静默冲回用户已选的临时对刀起点");

    // 4. 工作台文字工具在只读端明确标注“只读”
    const textToolTree = WorkbenchTextTool({
      textContent: "MOSS",
      setTextContent: () => {},
      fontSizeMm: 12,
      setFontSizeMm: () => {},
      textStyle: "outline",
      setTextStyle: () => {},
      textOrigin: "lower_left",
      setTextOrigin: () => {},
      textOriginReadOnly: true,
      fillSettings: {},
      updateFillSettings: () => {},
      textUsesFill: false,
      textIsCut: false,
    });
    const originSelectLabel = findElement(
      textToolTree,
      (el) => el.type === "label" && findElement(el, (c) => c.props?.id === "wb-text-origin"),
    );
    assert.ok(originSelectLabel, "应找到对刀起点控件容器");
    assert.match(JSON.stringify(originSelectLabel), /只读/, "只读端对刀起点应明确标示只读（仅本次生效）");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.fetch = prevFetch;
  }
});

test("D-5b: 画板持久化补存自定义功率/速度/遍数开关与数值和 selectedOnly，重启恢复后预览不误报过期", async () => {
  const {
    DRAW_BACKEND_CONFIG_KEYS,
    drawGenerationSignature,
    isDrawPreviewStale,
    readDrawDefaultForm,
  } = await import("../src/drawConnection.js");
  const { planDrawHydration } = await import("../src/drawScenePersist.js");

  assert.ok(Array.isArray(DRAW_BACKEND_CONFIG_KEYS), "应导出 DRAW_BACKEND_CONFIG_KEYS");
  for (const key of ["custom_params", "custom_power", "custom_feed", "custom_passes", "selected_only"]) {
    assert.ok(DRAW_BACKEND_CONFIG_KEYS.includes(key), `DRAW_BACKEND_CONFIG_KEYS 应包含 ${key}`);
  }

  // 1. 模拟生成预览时开启自定义参数与 selectedOnly
  const storageMap = new Map([
    ["laserLab.material", "椴木"],
    ["laserLab.thickness_mm", "3"],
    ["laserLab.custom_params", "true"],
    ["laserLab.custom_power", "65"],
    ["laserLab.custom_feed", "1100"],
    ["laserLab.custom_passes", "3"],
    ["laserLab.selected_only", "true"],
  ]);
  const fakeStorage = { getItem: (k) => storageMap.get(k) ?? null };
  const restored = readDrawDefaultForm(fakeStorage);
  assert.equal(restored.custom_params, "true");
  assert.equal(restored.custom_power, "65");
  assert.equal(restored.custom_feed, "1100");
  assert.equal(restored.custom_passes, "3");
  assert.equal(restored.selected_only, "true");

  // 2. 端口回退导致 localStorage 为空时，从 /api/draw/state 恢复自定义参数后，预览签名一致不误报过期
  const savedSnap = {
    sceneRev: "el1:1:1",
    formSig: drawGenerationSignature(
      { ...restored, vector_style: "outline" },
      { enabled: true, power: "65", feed: "1100", passes: "3", fill: "fill-a" },
      "vector",
    ),
  };
  const plan = planDrawHydration({
    remoteState: {
      form: {
        material: "椴木",
        thickness_mm: "3",
        custom_params: "true",
        custom_power: "65",
        custom_feed: "1100",
        custom_passes: "3",
        selected_only: "true",
      },
    },
    configKeys: DRAW_BACKEND_CONFIG_KEYS,
  });
  assert.equal(plan.formUpdates.custom_params, "true");
  assert.equal(plan.formUpdates.custom_power, "65");
  assert.equal(plan.formUpdates.custom_feed, "1100");
  assert.equal(plan.formUpdates.custom_passes, "3");
  assert.equal(plan.formUpdates.selected_only, "true");

  const hydratedForm = { ...readDrawDefaultForm(null), ...plan.formUpdates };
  const currentSig = drawGenerationSignature(
    { ...hydratedForm, vector_style: "outline" },
    {
      enabled: hydratedForm.custom_params === "true",
      power: hydratedForm.custom_power,
      feed: hydratedForm.custom_feed,
      passes: hydratedForm.custom_passes,
      fill: "fill-a",
    },
    "vector",
  );
  assert.equal(
    isDrawPreviewStale(savedSnap, { sceneRev: "el1:1:1", formSig: currentSig }),
    false,
    "重启恢复自定义参数后，上次预览不得误报过期",
  );
});

test("D-5c: TwinPage 手填行程 X/Y 连续输入合并防抖提交，小于 20 mm 给出明确提示而不静默回弹", async () => {
  const twinState = await import("../src/twinState.js");
  assert.equal(typeof twinState.validateManualTravelInput, "function", "应导出 validateManualTravelInput");
  assert.equal(typeof twinState.mergePendingTravelPatch, "function", "应导出 mergePendingTravelPatch");
  assert.equal(typeof twinState.removePendingTravelField, "function", "应导出 removePendingTravelField");

  const target = { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" };

  // 1. 连续输入 X 和 Y 必须合并进同一个 pending patch，不能后者覆盖前者
  const p1 = twinState.mergePendingTravelPatch(null, target, "x_travel_mm", 350);
  const p2 = twinState.mergePendingTravelPatch(p1, target, "y_travel_mm", 280);
  assert.deepEqual(p2.patch, { x_travel_mm: 350, y_travel_mm: 280 }, "连续输入 X/Y 必须合并防抖提交");

  // 2. 小于 20 mm 返回明确中文错误提示，超过上限也报错，空串允许恢复默认
  const tooSmall = twinState.validateManualTravelInput("10", { minMm: 20, maxMm: 2000 });
  assert.equal(tooSmall.ok, false);
  assert.match(tooSmall.error, /20\s*mm/, "小于 20 mm 应给出明确提示");

  const emptyReset = twinState.validateManualTravelInput("", { minMm: 20, maxMm: 2000 });
  assert.equal(emptyReset.ok, true);
  assert.equal(emptyReset.value, null);

  // 3. 单轴输入非法值时只撤销该轴待提交项，保留另一轴已合并的有效改动
  const afterRemoveX = twinState.removePendingTravelField(p2, "x_travel_mm");
  assert.deepEqual(afterRemoveX.patch, { y_travel_mm: 280 });
  assert.equal(twinState.removePendingTravelField(afterRemoveX, "y_travel_mm"), null);
});

test("D-5d: 标定向导第 6 步清除工时校准派发事件，工作台与画板同步清掉旧校准说明与系数", async () => {
  const server = await createViteSsr();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevFetch = globalThis.fetch;

  const calEvents = [];
  const mockWindow = createMockWindow({ invoke: async () => ({}) });
  mockWindow.addEventListener("moss:time-calibration-changed", (ev) => calEvents.push(ev?.detail || {}));
  const docTarget = new EventTarget();
  docTarget.hidden = false;
  docTarget.visibilityState = "visible";
  globalThis.window = mockWindow;
  globalThis.document = docTarget;
  globalThis.fetch = async (url, init = {}) => {
    const u = String(url);
    if (u.endsWith("/api/time-calibration")) {
      const body = init.body ? JSON.parse(init.body) : {};
      if (body.action === "reset") {
        return new Response(JSON.stringify({ success: true, result: { targets: [] } }), { status: 200 });
      }
      return new Response(
        JSON.stringify({ success: true, result: { targets: [{ target: "net:192.0.2.10:23", samples: 3, factor: 1.25 }] } }),
        { status: 200 },
      );
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const cleanups = [];
  try {
    const [fillOpts, { CalibrationWizard }, appDialog] = await Promise.all([
      server.ssrLoadModule("/src/fillOptions.js"),
      server.ssrLoadModule("/src/components/CalibrationWizard.jsx"),
      server.ssrLoadModule("/src/appDialog.js"),
    ]);
    cleanups.push(appDialog.subscribe((req) => {
      if (req) appDialog.resolveDialog(req.id, true);
    }));

    // 1. 纯逻辑剥离校准系数与状态文案
    assert.equal(fillOpts.TIME_CALIBRATION_CHANGED_EVENT, "moss:time-calibration-changed");
    assert.equal(typeof fillOpts.stripTimeCalibrationFromEstimate, "function");
    assert.equal(typeof fillOpts.stripTimeCalibrationFromStatus, "function");

    const calibratedEst = {
      model: "acceleration",
      acceleration_mm_s2: { x: 1000, y: 1000 },
      acceleration_source: "machine",
      estimated_seconds: 120,
      estimated_minutes: 2,
      raw_estimated_seconds: 96,
      calibration: { samples: 3, factor: 1.25 },
    };
    assert.match(fillOpts.timeEstimateNote(calibratedEst), /已按最近 3 次实际用时校准/);
    const stripped = fillOpts.stripTimeCalibrationFromEstimate(calibratedEst);
    assert.equal(stripped.calibration, undefined);
    assert.equal(stripped.estimated_seconds, 96);
    assert.equal(stripped.estimated_minutes, 1.6);
    assert.doesNotMatch(fillOpts.timeEstimateNote(stripped), /实际用时校准/);

    const strippedStatus = fillOpts.stripTimeCalibrationFromStatus(
      "预览已生成；按机器加速度 1000 mm/s² 估算加减速；已按最近 3 次实际用时校准（×1.25，原估 96 秒）",
    );
    assert.doesNotMatch(strippedStatus, /实际用时校准/);
    assert.match(strippedStatus, /按机器加速度 1000 mm\/s² 估算加减速/);

    // 2. 标定向导第 6 步点击清除校准记录 -> 派发 moss:time-calibration-changed，常驻工作台 hook 立即刷新工时说明
    const { useWorkbenchAssets } = await server.ssrLoadModule("/src/components/workbench/useWorkbenchAssets.js");
    let wbAssets = null;
    function WbAssetsProbe() {
      wbAssets = useWorkbenchAssets({
        activeTool: "text",
        selectedMaterial: "椴木",
        selectedThickness: "3",
        setSelectedMaterial: () => {},
        setSelectedThickness: () => {},
        textStyle: "outline",
        engraveRoute: "vector",
        imageEngravingMode: "raster",
        networkHost: "192.0.2.10",
        setNetworkHost: () => {},
        connectionForm: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" },
        connectionStatus: null,
        externalMcpStatus: {},
        applyRecommendationLayer: () => {},
        clearRecommendationLayer: () => {},
        addLog: () => {},
      });
      return null;
    }
    const wbHost = createHookHost(WbAssetsProbe);
    cleanups.push(() => wbHost.unmount());
    wbHost.render({});
    await tick(30);
    await wbAssets.hydrateGeneratedWorkflowAssets({
      workflow_id: "wf-cal-1",
      artifacts: { time_estimate: calibratedEst },
    });
    await tick(20);
    assert.match(fillOpts.timeEstimateNote(wbAssets.timeEstimate), /已按最近 3 次实际用时校准/, "清除前工作台显示已校准说明");

    const wizardHost = createHookHost(CalibrationWizard);
    cleanups.push(() => wizardHost.unmount());
    // 前 5 步全标 done，自动落在第 6 步 "time"
    const { markWizardStep, wizardMaterialKey } = await server.ssrLoadModule("/src/calibrationWizard.js");
    const matKey = wizardMaterialKey("椴木", "3");
    let wizard = {};
    for (const id of ["interval", "matrix", "scan_offset", "overscan", "kerf"]) {
      wizard = markWizardStep(wizard, id, "done", { materialKey: matKey });
    }
    wizardHost.render({
      wizard,
      onWizardChange: () => {},
      material: "椴木",
      thickness: "3",
      readOnly: false,
      onPrepareMatrix: () => {},
      onGeneratePattern: () => {},
      patternPreview: null,
      onSend: () => {},
    });
    await tick(30);
    const resetBtn = findElement(
      wizardHost.tree(),
      (el) => el.type === "button" && JSON.stringify(el.props?.children || "").includes("清除校准记录"),
    );
    assert.ok(resetBtn, "第 6 步有校准样本时应显示清除校准记录按钮");
    resetBtn.props.onClick();
    await tick(40);
    assert.equal(calEvents.length, 1, "清除工时校准后应派发 moss:time-calibration-changed");
    assert.doesNotMatch(
      fillOpts.timeEstimateNote(wbAssets.timeEstimate),
      /实际用时校准/,
      "清除校准后常驻工作台应立即移除旧校准说明",
    );
    assert.equal(wbAssets.timeEstimate?.estimated_seconds, 96, "工作台预估耗时应同步回退到原始估算值");
  } finally {
    for (const fn of cleanups.reverse()) fn();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.fetch = prevFetch;
  }
});

import test, { before } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  buildDrawFramingPayload,
  formatFramingStatus,
  framingConfirmText,
  readDrawDefaultForm,
  safeBrowserStorage,
} from "../src/drawConnection.js";
import {
  buildMatrixConfirmPrompt,
  buildMatrixSendRequest,
  matrixSendOutcome,
} from "../src/materialLabState.js";
import {
  beginOwnedUpload,
  runExclusive,
  sendProgressForUnknownResult,
  workbenchCanonicalTarget,
} from "../src/workbenchParams.js";
import {
  agentApprovalPreview,
  approvalCheckText,
  approvalTagText,
  canApprove,
  secondsLeft,
} from "../src/approvalState.js";
import {
  acknowledgeAirOffPayload,
  acknowledgeStopPayload,
  jobView,
  jobsView,
} from "../src/jobProgressState.js";
import {
  canStartAiPreview,
  connectionView,
  savedConnectionForm,
} from "../src/aiPreviewState.js";
import { readPageSource } from "./pageSource.mjs";

const testsDir = path.dirname(fileURLToPath(import.meta.url));
const srcRoot = path.resolve(testsDir, "../src");

let ssrServer;

before(async () => {
  ssrServer = await getViteSsrServer();
});

/** 在 React SSR 调度器内执行单个 Hook 并返回其返回值（不修改生产代码即可运行纯 Hook 回调）。 */
function captureHook(hookFn, ...args) {
  let result;
  function HookHarness() {
    result = hookFn(...args);
    return null;
  }
  renderToStaticMarkup(React.createElement(HookHarness));
  return result;
}

/** 在 React SSR 调度器内捕获组件首屏返回的 React 元素树，供直接触发事件回调。 */
function captureElementTree(renderFn, props) {
  let tree = null;
  function ElementHarness() {
    tree = renderFn(props);
    return null;
  }
  renderToStaticMarkup(React.createElement(ElementHarness));
  return tree;
}

function findElement(node, predicate) {
  if (!node || typeof node !== "object") return null;
  if (Array.isArray(node)) {
    for (const item of node) {
      const hit = findElement(item, predicate);
      if (hit) return hit;
    }
    return null;
  }
  if (predicate(node)) return node;
  return findElement(node.props?.children, predicate);
}

function elementText(node) {
  if (node == null || typeof node === "boolean") return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(elementText).join("");
  if (typeof node === "object" && node.props) return elementText(node.props.children);
  return "";
}

function createMemoryStorage(initial = {}) {
  const store = new Map(Object.entries(initial).map(([k, v]) => [k, String(v)]));
  return {
    getItem(key) {
      return store.has(key) ? store.get(key) : null;
    },
    setItem(key, value) {
      store.set(key, String(value));
    },
    removeItem(key) {
      store.delete(key);
    },
    clear() {
      store.clear();
    },
  };
}

function createDeferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function flushMicrotasks(rounds = 6) {
  for (let i = 0; i < rounds; i += 1) {
    await Promise.resolve();
  }
}

async function withMockGlobals(overrides, fn) {
  const saved = new Map();
  for (const [key, value] of Object.entries(overrides)) {
    const desc = Object.getOwnPropertyDescriptor(globalThis, key);
    saved.set(key, desc);
    if (value && typeof value === "object" && "descriptor" in value) {
      Object.defineProperty(globalThis, key, value.descriptor);
    } else {
      Object.defineProperty(globalThis, key, {
        value,
        configurable: true,
        writable: true,
        enumerable: true,
      });
    }
  }
  try {
    return await fn();
  } finally {
    for (const [key, desc] of saved.entries()) {
      if (desc) {
        Object.defineProperty(globalThis, key, desc);
      } else {
        delete globalThis[key];
      }
    }
  }
}

const MOCK_LOCAL_WINDOW = { location: { origin: "http://127.0.0.1:8766" }, dispatchEvent() {} };

function jsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function withLocalFetch(fetchFn, fn) {
  return withMockGlobals({ window: MOCK_LOCAL_WINDOW, fetch: fetchFn }, fn);
}

function captureWorkbenchAssets(useWorkbenchAssets, addLog, overrides = {}) {
  return captureHook(useWorkbenchAssets, {
    selectedMaterial: "椴木",
    setSelectedMaterial: () => {},
    selectedThickness: "3",
    setSelectedThickness: () => {},
    activeTool: "text",
    textStyle: "outline",
    engraveRoute: "vector",
    imageEngravingMode: "raster",
    networkHost: "",
    setNetworkHost: () => {},
    externalMcpStatus: null,
    applyRecommendationLayer: () => {},
    clearRecommendationLayer: () => {},
    addLog,
    ...overrides,
  });
}

/** 按括号平衡提取单个函数体（避免依赖相邻函数名做字符串切片）。 */
function extractFunctionBody(source, signaturePattern, label) {
  const match = signaturePattern.exec(source);
  assert.ok(match, `未找到函数签名：${label}`);
  const openBrace = source.indexOf("{", match.index + match[0].length);
  assert.ok(openBrace !== -1, `未找到函数体左花括号：${label}`);

  const stack = ["brace"];
  let i = openBrace + 1;
  while (i < source.length && stack.length > 0) {
    const top = stack[stack.length - 1];
    const ch = source[i];
    const next = source[i + 1];

    if (top === "template") {
      if (ch === "\\") {
        i += 2;
        continue;
      }
      if (ch === "`") {
        stack.pop();
        i += 1;
        continue;
      }
      if (ch === "$" && next === "{") {
        stack.push("brace");
        i += 2;
        continue;
      }
      i += 1;
      continue;
    }

    if (ch === "/" && next === "/") {
      const nl = source.indexOf("\n", i + 2);
      i = nl === -1 ? source.length : nl + 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      const end = source.indexOf("*/", i + 2);
      i = end === -1 ? source.length : end + 2;
      continue;
    }
    if (ch === "'" || ch === '"') {
      i += 1;
      while (i < source.length) {
        if (source[i] === "\\") {
          i += 2;
          continue;
        }
        if (source[i] === ch) {
          i += 1;
          break;
        }
        i += 1;
      }
      continue;
    }
    if (ch === "`") {
      stack.push("template");
      i += 1;
      continue;
    }
    if (ch === "{") {
      stack.push("brace");
    } else if (ch === "}") {
      stack.pop();
    }
    i += 1;
  }

  assert.equal(stack.length, 0, `函数体花括号未闭合：${label}`);
  return source.slice(openBrace, i);
}

test("画板同步失败或恢复时更新独立告警，保留撤销清空等操作提示", async () => {
  const [{ useDrawScenePersistence }, { DrawStatus }] = await Promise.all([
    ssrServer.ssrLoadModule("/src/components/draw/useDrawScenePersistence.js"),
    ssrServer.ssrLoadModule("/src/features/draw/DrawStatus.jsx"),
  ]);

  let currentWarning = "";
  const statusCalls = [];
  const warningCalls = [];
  const setStatus = (value) => {
    statusCalls.push(value);
  };
  const setDrawSyncWarning = (updater) => {
    currentWarning = typeof updater === "function" ? updater(currentWarning) : updater;
    warningCalls.push(currentWarning);
  };

  const persistence = captureHook(useDrawScenePersistence, {
    active: true,
    initialScene: null,
    form: { material: "椴木", thickness_mm: "3" },
    setForm: () => {},
    result: null,
    setResult: () => {},
    workflowId: "",
    setWorkflowId: () => {},
    setPreviewSnap: () => {},
    setLastAcceptedFingerprint: () => {},
    excalidrawAPI: null,
    setExcalidrawAPI: () => {},
    formRef: { current: {} },
    formSyncReadyRef: { current: true },
    sceneDirtyRef: { current: false },
    layersStateRef: { current: { version: 1, layers: {} } },
    setLayersState: () => {},
    clearUndoRef: { current: null },
    setCanUndoClear: () => {},
    setStatus,
    setDrawSyncWarning,
    refreshReferenceBackdropFlag: () => {},
    setHasCanvasContent: () => {},
    setHasSceneImages: () => {},
    setSceneRevision: () => {},
  });

  const prevWarn = console.warn;
  console.warn = () => {};
  try {
    // 1. HTTP 500：写入“同步到本机服务失败”独立告警，绝不覆盖 status
    await withLocalFetch(async () => new Response("server error", { status: 500 }), async () => {
      persistence.syncDrawStateToBackend({ form: { width_mm: "80" } });
      await flushMicrotasks();
    });
    assert.match(currentWarning, /同步到本机服务失败（HTTP 500）/);
    assert.equal(statusCalls.length, 0, "后端同步失败不得调用 setStatus 覆盖撤销清空等操作提示");

    // 2. HTTP 200 恢复：清空独立告警，仍不触碰 status
    await withLocalFetch(async () => jsonResponse({ success: true }), async () => {
      persistence.syncDrawStateToBackend({ form: { width_mm: "80" } });
      await flushMicrotasks();
    });
    assert.equal(currentWarning, "", "同步恢复后必须清空独立告警");
    assert.equal(statusCalls.length, 0, "同步恢复不得调用 setStatus");

    // 3. HTTP 403（局域网只读）：静默忽略，不弹告警也不触碰 status
    await withLocalFetch(async () => new Response("forbidden", { status: 403 }), async () => {
      persistence.syncDrawStateToBackend({ form: { width_mm: "80" } });
      await flushMicrotasks();
    });
    assert.equal(currentWarning, "", "403 局域网只读响应不触发同步告警");
    assert.equal(statusCalls.length, 0);

    // 4. 网络断连异常：写入“暂未同步到本机服务”独立告警，仍不触碰 status
    await withLocalFetch(
      async () => {
        throw new Error("ECONNREFUSED");
      },
      async () => {
        persistence.syncDrawStateToBackend({ form: { width_mm: "80" } });
        await flushMicrotasks();
      },
    );
    assert.match(currentWarning, /暂未同步到本机服务/);
    assert.equal(statusCalls.length, 0, "网络异常不得调用 setStatus");
    assert.ok(warningCalls.length >= 3);
  } finally {
    console.warn = prevWarn;
  }

  // 5. SSR 验证 DrawStatus 将操作提示 role="status" 与同步告警 role="alert" 分轨渲染，且保留撤销清空入口
  const bothHtml = renderToStaticMarkup(
    React.createElement(DrawStatus, {
      busy: false,
      excalidrawAPI: {},
      onOpenAiGenerate: () => {},
      canUndoClear: true,
      undoClearCanvas: () => {},
      hasReferenceBackdrop: false,
      clearReferenceElements: () => {},
      status: "画布已清空，点工具栏「撤销清空」可找回",
      warning: currentWarning,
      undoClear: () => {},
    }),
  );
  assert.match(bothHtml, /role="status">画布已清空，点工具栏「撤销清空」可找回<\/span>/);
  assert.match(bothHtml, /role="alert">[^<]*暂未同步到本机服务[^<]*<\/span>/);
  assert.ok(bothHtml.includes(`title="${currentWarning}" role="alert"`), "同步告警悬停须可见完整说明");
  assert.match(bothHtml, /role="status">[^<]*<\/span><span id="draw-tool-hint">[^<]*<\/span><span id="draw-sync-warning"/, "状态、操作提示、告警须在同一行内依次排列");
  assert.match(bothHtml, /id="draw-undo-clear-chip"[^>]*>.*撤销清空/);

  const statusOnlyHtml = renderToStaticMarkup(
    React.createElement(DrawStatus, {
      busy: false,
      excalidrawAPI: {},
      onOpenAiGenerate: () => {},
      canUndoClear: false,
      undoClearCanvas: () => {},
      hasReferenceBackdrop: false,
      clearReferenceElements: () => {},
      status: "画布已恢复",
      drawSyncWarning: "",
    }),
  );
  assert.match(statusOnlyHtml, /role="status">画布已恢复<\/span>/);
  assert.doesNotMatch(statusOnlyHtml, /role="alert"/);

  // 结构不变量：useDrawClear.clearCanvas 为绑定 Excalidraw 实例的画板清空回调，验证清空时写入“撤销清空”提示
  const drawClearSource = readFileSync(path.join(srcRoot, "features/draw/useDrawClear.js"), "utf8");
  assert.match(drawClearSource, /setStatus\([^\n]+撤销清空/);
});

test("DrawPage 统一复用 client.js postJson 契约，走边框成功不再误报未知错误", async () => {
  // 结构不变量：确保 DrawPage 及分片目录直接导入 client.js postJson，禁止重新定义本地重复解包版 postJson
  const drawSource = readPageSource("pages/DrawPage.jsx");
  assert.doesNotMatch(drawSource, /async\s+function\s+postJson\s*\(/, "不得再维护重复解包版 postJson");
  assert.match(drawSource, /import\s*\{[^}]*\bpostJson\b[^}]*\}\s*from\s*["'](?:\.\.\/)+api\/client\.js["']/);

  // 真实链路：client.js postJson 返回的 { status, ok, data } 契约直通 formatFramingStatus
  const { postJson } = await ssrServer.ssrLoadModule("/src/api/client.js");
  await withLocalFetch(
    async (_url, init) => {
      const body = JSON.parse(init.body);
      return body.max_x === 80
        ? jsonResponse({ success: true, result: { framed: true } })
        : jsonResponse({ success: false, result: "控制器忙" }, 400);
    },
    async () => {
      const okRes = await postJson("/api/device/framing", { max_x: 80 });
      assert.equal(formatFramingStatus(okRes, 80, 50), "走边框完成 (80.0 x 50.0 mm，未出光)");
      const busyRes = await postJson("/api/device/framing", { max_x: 40 });
      assert.equal(formatFramingStatus(busyRes, 80, 50), "走边框未完成：控制器忙");
    },
  );

  assert.equal(
    formatFramingStatus({ status: 200, ok: true, data: { success: true, result: { framed: true } } }, 80, 50),
    "走边框完成 (80.0 x 50.0 mm，未出光)",
  );
  assert.equal(
    formatFramingStatus({ status: 200, ok: true, data: { success: true } }, 45.25, 30),
    "走边框完成 (45.3 x 30.0 mm，未出光)",
  );
  assert.equal(
    formatFramingStatus({ status: 400, ok: false, data: { success: false, result: "控制器忙" } }, 80, 50),
    "走边框未完成：控制器忙",
  );
});

test("VoiceAgentCard 5 秒轮询保脏、VoicePage 运行方式提示、HomePage 预览不漏 Blob、MaterialModal 多厚度保存与整材删除", async () => {
  // 结构不变量：VoicePage 初始 status=null 需经挂载后 effect 拉取才展开标签面板，无纯 SSR 等价渲染
  const voicePageSource = readFileSync(path.join(srcRoot, "features/voice/ExtensionPages.jsx"), "utf8");
  assert.doesNotMatch(voicePageSource, /第三方工具（与链路无关）/);
  assert.match(voicePageSource, /第三方扩展与本机代理（由 MOSS 内置服务调用）/);
  assert.match(voicePageSource, /第三方 MCP 工具与本机 Agent 仅在“MOSS 内置服务”下对语音开放/);

  // 行为测试：Agent 审批预览与未知态确认停稳载荷的纯状态契约
  const agentPreview = agentApprovalPreview({
    provider: "codex",
    workspace_label: "moss-rust",
    task: "运行回归测试",
  });
  assert.equal(agentPreview.providerLabel, "Codex (codex)");
  assert.equal(agentPreview.workspaceLabel, "moss-rust");
  assert.equal(agentPreview.task, "运行回归测试");
  assert.match(approvalCheckText("agent_run"), /同意在本机工作目录里运行 Agent/);
  assert.equal(approvalTagText("agent_run"), "本机 Agent · 本次批准");

  const unknownJob = jobView({ job_id: "job-unk-1", state: "unknown", target: "192.168.1.50:23" });
  assert.equal(unknownJob.canAcknowledgeStop, true);
  assert.equal(unknownJob.canCancel, false);
  assert.equal(unknownJob.canEstop, true);
  assert.deepEqual(acknowledgeStopPayload(unknownJob), { job_id: "job-unk-1", confirmed: true });
  assert.deepEqual(acknowledgeAirOffPayload("job-air-1"), { job_id: "job-air-1", confirmed: true });
  const readonlyViews = jobsView({
    can_acknowledge_stop: false,
    jobs: [{ job_id: "job-unk-1", state: "unknown" }],
  });
  assert.equal(readonlyViews[0].canAcknowledgeStop, false);

  // 行为校验 + 结构不变量：ApprovalCenter 展示 Agent 预览；useActiveJobs.acknowledgeStop 真实走 /api/jobs/acknowledge-stop 并移除未知卡片
  const approvalSource = readFileSync(path.join(srcRoot, "components/ApprovalCenter.jsx"), "utf8");
  assert.match(approvalSource, /approval-agent-preview/);
  const dockSource = readFileSync(path.join(srcRoot, "components/JobProgressDock.jsx"), "utf8");
  assert.match(dockSource, /已确认停稳/);
  {
    const [{ useActiveJobs }, { createHookHost, flushTick, withMockBrowser }] = await Promise.all([
      ssrServer.ssrLoadModule("/src/jobs/useActiveJobs.js"),
      import("./_hookHost.mjs"),
    ]);
    await withMockBrowser({}, async () => {
      const ackPosts = [];
      const host = createHookHost(() =>
        useActiveJobs({
          activeJobCount: 0,
          pollMs: 60_000,
          getJsonFn: async () => ({
            ok: true,
            data: {
              success: true,
              result: {
                can_acknowledge_stop: true,
                jobs: [{ job_id: "job-unk-1", state: "unknown", target: "COM3" }],
              },
            },
          }),
          postJsonFn: async (url, body) => {
            ackPosts.push({ url, body });
            return { ok: true, data: { success: true, result: "ok" } };
          },
        }),
      );
      try {
        host.render({});
        await flushTick(20);
        assert.equal(host.current().jobs.length, 1);
        await host.current().acknowledgeStop(host.current().jobs[0]);
        await flushTick(10);
        assert.deepEqual(ackPosts, [{ url: "/api/jobs/acknowledge-stop", body: { job_id: "job-unk-1", confirmed: true } }]);
        assert.equal(host.current().jobs.length, 0);
      } finally {
        host.unmount();
      }
    });
  }

  const { shouldSyncAgentFormOnPoll } = await ssrServer.ssrLoadModule("/src/components/VoiceAgentCard.jsx");
  const { loadWorkbenchPreviewUrl } = await ssrServer.ssrLoadModule("/src/pages/HomePage.jsx");
  const {
    parseThicknessList,
    formatFeedRateHint,
    buildMaterialSavePayload,
    buildMaterialDeletePayload,
  } = await ssrServer.ssrLoadModule("/src/components/MaterialModal.jsx");

  const saved = { enabled: false, workspace: "", codex_executable: "", claude_executable: "" };
  assert.equal(
    shouldSyncAgentFormOnPoll({ loaded: false, saving: false, saved, config: saved }),
    true,
    "首次加载允许填入初始配置",
  );
  assert.equal(
    shouldSyncAgentFormOnPoll({ loaded: true, saving: false, saved, config: { ...saved } }),
    true,
    "未修改时轮询可同步配置",
  );
  assert.equal(
    shouldSyncAgentFormOnPoll({
      loaded: true,
      saving: false,
      saved,
      config: { ...saved, enabled: true, workspace: "C:\\work" },
    }),
    false,
    "存在未保存输入时 5 秒轮询不得覆盖表单",
  );
  assert.equal(
    shouldSyncAgentFormOnPoll({ loaded: true, saving: true, saved, config: { ...saved } }),
    false,
    "保存请求进行中时轮询不得覆盖表单",
  );

  // 乱序时序：轮询 A（pollEpoch=1）在保存 B（使 currentEpoch 升至 3）开始前发出，
  // 保存 B 完成后即使 saving=false 且 config===saved（表单已不脏），旧轮询 A 返回也必须被拒绝回滚
  const savedB = { ...saved, enabled: true, workspace: "C:\\project-b" };
  assert.equal(
    shouldSyncAgentFormOnPoll({
      pollEpoch: 1,
      currentEpoch: 3,
      loaded: true,
      saving: false,
      saved: savedB,
      config: { ...savedB },
    }),
    false,
    "保存前发起的过期轮询响应绝不能覆盖刚保存成功的新配置",
  );
  assert.equal(
    shouldSyncAgentFormOnPoll({
      pollEpoch: 3,
      currentEpoch: 3,
      loaded: true,
      saving: false,
      saved: savedB,
      config: { ...savedB },
    }),
    true,
    "保存完成后新发起的同世代轮询正常同步",
  );

  let blobFetches = 0;
  const localUrl = await loadWorkbenchPreviewUrl("out/preview 1.png", {
    remote: false,
    fetchBlobUrl: async () => {
      blobFetches += 1;
      return "blob:http://127.0.0.1/unused";
    },
    resolveUrl: (p) => `http://127.0.0.1:9666${p}`,
  });
  assert.equal(blobFetches, 0, "桌面/本机模式不创建未释放的 blob URL");
  assert.equal(localUrl, "http://127.0.0.1:9666/preview?path=out%2Fpreview%201.png");

  const remoteUrl = await loadWorkbenchPreviewUrl("out/preview 1.png", {
    remote: true,
    fetchBlobUrl: async (file) => {
      blobFetches += 1;
      assert.equal(file, "out/preview 1.png");
      return "blob:http://127.0.0.1/auth-preview";
    },
    resolveUrl: (p) => p,
  });
  assert.equal(blobFetches, 1);
  assert.equal(remoteUrl, "blob:http://127.0.0.1/auth-preview");

  const thickList = parseThicknessList("3, 5，8");
  assert.deepEqual(thickList, [3, 5, 8]);

  const outlineSave = buildMaterialSavePayload({
    material: "椴木",
    thickList,
    power: 60,
    speed: 25,
    laserMode: "engrave",
    engravingMode: "outline",
  });
  assert.equal(outlineSave.thickness_mm, 3);
  assert.equal(outlineSave.laser_max_power, 600);
  assert.equal(outlineSave.feed_rate, 1500);
  assert.deepEqual(Object.keys(outlineSave.thicknesses), ["3", "5", "8"]);
  assert.deepEqual(outlineSave.thicknesses["5"], {
    engrave: {
      outline: {
        laser_min_power: 0,
        laser_max_power: 600,
        feed_rate: 1500,
        travel_rate: 3000,
        threshold: -1,
        passes: 1,
        pixel_size_mm: 0.1,
      },
    },
  });

  const cutSave = buildMaterialSavePayload({
    material: "亚克力",
    thickList: [3, 5],
    power: 85,
    speed: 10,
    laserMode: "cut",
    engravingMode: "cut",
  });
  assert.deepEqual(cutSave.thicknesses["3"], {
    cut: {
      laser_min_power: 0,
      laser_max_power: 850,
      feed_rate: 600,
      travel_rate: 3000,
      threshold: -1,
      passes: 1,
      pixel_size_mm: 0.1,
    },
  });

  assert.deepEqual(buildMaterialDeletePayload("椴木"), {
    action: "delete",
    material: "椴木",
    thickness_mm: 0,
    confirmed: true,
  });

  // 编辑已有材料增删厚度时：保留原各厚度独立精细参数，并标记 prune_missing_thicknesses
  const preserved = buildMaterialSavePayload({
    material: "胡桃木",
    thickList: [2, 6],
    power: 50,
    speed: 20,
    laserMode: "cut",
    engravingMode: "cut",
    existingThicknesses: {
      "2": {
        cut: {
          laser_min_power: 15,
          laser_max_power: 720,
          feed_rate: 410,
          travel_rate: 2800,
          threshold: 128,
          passes: 3,
          pixel_size_mm: 0.08,
          notes: "精切三遍",
        },
      },
      "4": {
        cut: {
          laser_min_power: 0,
          laser_max_power: 850,
          feed_rate: 300,
          travel_rate: 3000,
          threshold: 128,
          passes: 2,
          pixel_size_mm: 0.1,
        },
      },
    },
    targetThickness: "2",
    paramsChanged: false,
    pruneMissingThicknesses: true,
  });
  assert.equal(preserved.prune_missing_thicknesses, true);
  assert.deepEqual(Object.keys(preserved.thicknesses), ["2", "6"]);
  assert.equal(preserved.thicknesses["2"].cut.laser_max_power, 720, "未改功率速度时保留 2mm 原有精细功率");
  assert.equal(preserved.thicknesses["2"].cut.passes, 3, "保留原有遍数");
  assert.equal(preserved.thicknesses["2"].cut.threshold, 128, "保留原有阈值");
  assert.equal(preserved.thicknesses["2"].cut.notes, "精切三遍", "保留原有备注");
  assert.equal(preserved.thicknesses["6"].cut.laser_max_power, 500, "新增 6mm 厚度使用弹窗参数");
  assert.equal(preserved.thicknesses["6"].cut.threshold, -1, "新增切割厚度默认 threshold 为 -1");

  // 调整单个厚度功率速度时：仅更新 targetThickness，其余既有厚度独立精细参数完整保留
  const singleThickEdited = buildMaterialSavePayload({
    material: "胡桃木",
    thickList: [2, 4],
    power: 60,
    speed: 15,
    laserMode: "cut",
    engravingMode: "cut",
    existingThicknesses: {
      "2": { cut: { laser_min_power: 15, laser_max_power: 720, feed_rate: 410, travel_rate: 2800, threshold: 128, passes: 3, pixel_size_mm: 0.08, notes: "精切三遍" } },
      "4": { cut: { laser_min_power: 0, laser_max_power: 850, feed_rate: 300, travel_rate: 3000, threshold: -1, passes: 2, pixel_size_mm: 0.1, notes: "厚板慢切" } },
    },
    targetThickness: "2",
    paramsChanged: true,
    pruneMissingThicknesses: true,
  });
  assert.equal(singleThickEdited.thicknesses["2"].cut.laser_max_power, 600, "目标厚度应用新功率");
  assert.equal(singleThickEdited.thicknesses["2"].cut.feed_rate, 900, "目标厚度应用新速度");
  assert.equal(singleThickEdited.thicknesses["2"].cut.passes, 3, "目标厚度保留遍数");
  assert.equal(singleThickEdited.thicknesses["4"].cut.laser_max_power, 850, "非目标厚度保留原功率");
  assert.equal(singleThickEdited.thicknesses["4"].cut.feed_rate, 300, "非目标厚度保留原速度");
  assert.equal(singleThickEdited.thicknesses["4"].cut.passes, 2, "非目标厚度保留原遍数");
  assert.equal(singleThickEdited.thicknesses["4"].cut.notes, "厚板慢切", "非目标厚度保留原备注");

  const partialModeAndCanonicalKey = buildMaterialSavePayload({
    material: "胡桃木",
    thickList: [2, 4, 6],
    power: 60,
    speed: 15,
    laserMode: "cut",
    passesOverride: 3,
    existingThicknesses: {
      "2": { cut: { laser_min_power: 0, laser_max_power: 700, feed_rate: 480, travel_rate: 3000, threshold: -1, passes: 2, pixel_size_mm: 0.1 } },
      "4.0": { engrave: { raster: { laser_min_power: 0, laser_max_power: 350, feed_rate: 1800, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 } } },
    },
    targetThickness: "2",
    paramsChanged: true,
    pruneMissingThicknesses: true,
  });
  assert.deepEqual(partialModeAndCanonicalKey.thicknesses["4.0"], {}, "仅存了光栅的非目标厚度 4.0 不得被捏造 cut 参数，且保留原键名防重复");
  assert.equal(partialModeAndCanonicalKey.thicknesses["4"], undefined, "不得额外生成数值重复的 '4' 键");
  assert.equal(partialModeAndCanonicalKey.thicknesses["6"].cut.laser_max_power, 600, "新增厚度 6 正常写入新参数");

  // 弹窗直接输入 mm/min (feedRate) 时，非 60 整倍数（如 1000 mm/min）往返零漂移
  const exactFeedSave = buildMaterialSavePayload({
    material: "椴木",
    thickList: [3],
    power: 45,
    feedRate: 1000,
    laserMode: "engrave",
    engravingMode: "raster",
  });
  assert.equal(exactFeedSave.feed_rate, 1000, "直接传入 mm/min 不经过 mm/s 取整漂移");
  assert.equal(exactFeedSave.thicknesses["3"].engrave.raster.feed_rate, 1000);
  assert.equal(formatFeedRateHint(1800), "约 30 mm/s");
  assert.equal(formatFeedRateHint(1000), "约 16.7 mm/s");
  assert.equal(formatFeedRateHint(""), "约 — mm/s");
});

test("工作台预览：不伪造 SHA-256、不跳过 HTTP 状态检查，统一走 fetchPreviewText", async () => {
  const [{ useWorkbenchAssets }, { fetchPreviewText, fetchTwinBundle }] = await Promise.all([
    ssrServer.ssrLoadModule("/src/components/workbench/useWorkbenchAssets.js"),
    ssrServer.ssrLoadModule("/src/api/client.js"),
  ]);

  const logs = [];
  const assets = captureWorkbenchAssets(useWorkbenchAssets, (tag, msg, level) => logs.push({ tag, msg, level }));

  // 1. 后端未返回物理 SHA-256 时，真实执行 hydrateGeneratedWorkflowAssets：明确报“摘要不可用”，绝不编造假摘要；有真实 SHA 时正常记录
  await assets.hydrateGeneratedWorkflowAssets({
    workflow_id: "wf-no-sha",
    artifacts: { gcode_file: "out/no_sha.gcode", gcode_lines: 42 },
  });
  const previewLogs = logs.filter((entry) => entry.tag === "PREVIEW");
  assert.ok(previewLogs.some((entry) => entry.msg.includes("摘要不可用") && entry.level === "warn"), "缺少 SHA-256 须明确告警摘要不可用");
  assert.ok(previewLogs.every((entry) => !entry.msg.includes("d8f2b1a9") && !entry.msg.includes("物理 SHA-256:")), "不得用假摘要兜底");
  await assets.hydrateGeneratedWorkflowAssets({
    workflow_id: "wf-real-sha",
    artifacts: { gcode_file: "out/real_sha.gcode", gcode_lines: 18, gcode_sha256: "abcdef1234567890" },
  });
  assert.ok(logs.some((entry) => entry.tag === "PREVIEW" && entry.msg.includes("物理 SHA-256: abcdef12...")));
  // 负面结构不变量：确保 HomePage 及工作台分片任何分支都不残留硬编码假摘要或绕过 fetchPreviewText 直拉 G-code
  const home = readPageSource("pages/HomePage.jsx");
  assert.doesNotMatch(home, /d8f2b1a9/, "不得用假摘要兜底");
  assert.doesNotMatch(home, /preview\?path=\$\{encodeURIComponent\([^)]*gcode/i, "G-code 预览统一走 fetchPreviewText");

  // 2. 按需拉取 G-code（ensureGcodeText）统一经 fetchPreviewText 检查 HTTP 状态：500 时拒绝并记错，200 时返回正文
  const requestedUrls = [];
  await withLocalFetch(
    async (url) => {
      requestedUrls.push(String(url));
      return new Response("<html>500 Internal Error</html>", { status: 500 });
    },
    async () => {
      const failedText = await assets.ensureGcodeText({ silent: true });
      assert.equal(failedText, "", "HTTP 500 绝不能把错误页当作 G-code 返回");
      const directFail = await fetchPreviewText("out/no_sha.gcode");
      assert.equal(directFail.ok, false);
      assert.equal(directFail.status, 500);
      assert.match(directFail.error, /HTTP 500/);
    },
  );
  assert.equal(requestedUrls[0], "/preview?path=out%2Freal_sha.gcode");

  await withLocalFetch(async () => new Response("G21\nG90\nG1 X10 F1200\n", { status: 200 }), async () => {
    const loadedText = await assets.ensureGcodeText({ silent: true });
    assert.equal(loadedText, "G21\nG90\nG1 X10 F1200\n", "HTTP 200 正常返回 G-code 文本");
  });

  // 3. fetchTwinBundle 行为测试：合法 MTPB v1 返回 ok:true，404/错误魔数/非二进制头均安全返回 ok:false 供回退 fetchPreviewText
  const validBuf = new Uint8Array(96);
  validBuf.set([0x4d, 0x54, 0x50, 0x42], 0); // "MTPB"
  await withLocalFetch(
    async (url) => {
      if (String(url).includes("wf-ok")) {
        return new Response(validBuf, { status: 200, headers: { "Content-Type": "application/octet-stream" } });
      }
      if (String(url).includes("wf-bad-magic")) {
        return new Response(new Uint8Array(96), { status: 200, headers: { "Content-Type": "application/octet-stream" } });
      }
      return new Response("not found", { status: 404 });
    },
    async () => {
      const okBundle = await fetchTwinBundle("wf-ok");
      assert.equal(okBundle.ok, true);
      assert.equal(okBundle.buffer?.byteLength, 96);
      const badMagic = await fetchTwinBundle("wf-bad-magic");
      assert.equal(badMagic.ok, false);
      const missing = await fetchTwinBundle("wf-404");
      assert.equal(missing.ok, false);
      assert.equal(missing.status, 404);
    },
  );

  // 行为与接线测试：useTwinToolpath（原 TwinPage.loadWorkflowToolpath）验证二进制优先、文本回退、序号守卫与原子提交
  const { loadTwinToolpathSource } = await ssrServer.ssrLoadModule("/src/features/twin/useTwinToolpath.js");
  const sampleGcode = "G21 G90\nG0 X0 Y0\nM3 S500\nG1 X20 Y0 F1200\nM5 S0\n";
  const fakeDecoded = {
    kind: "bundle",
    totalLines: 5,
    bounds: { minX: 0, maxX: 20, minY: 0, maxY: 0, widthMm: 20, heightMm: 0 },
    packed: { count: 1, flagsU8: new Uint8Array([0xf1]) },
    segments: [],
  };
  let textFetchCount = 0;
  const binRes = await loadTwinToolpathSource(
    { workflow_id: "wf-bin-1", artifacts: { gcode_file: "a.gcode" } },
    {
      fetchBundle: async () => ({ ok: true, status: 200, buffer: new ArrayBuffer(96) }),
      decodeBundle: () => fakeDecoded,
      fetchText: async () => { textFetchCount += 1; return { ok: true, status: 200, text: sampleGcode }; },
    },
  );
  assert.equal(binRes.ok, true, "二进制 MTPB 可用时应直接成功提交");
  assert.equal(textFetchCount, 0, "二进制优先路径不应再发文本预览请求");
  assert.equal(binRes.loaded.workflow.workflow_id, "wf-bin-1");
  assert.equal(binRes.loaded.gcodeText, "");
  assert.equal(binRes.loaded.prebuiltToolpath, fakeDecoded);

  const fallbackRes = await loadTwinToolpathSource(
    { workflow_id: "wf-fallback-1", artifacts: { gcode_file: "b.gcode" } },
    {
      fetchBundle: async () => ({ ok: false, status: 404, buffer: null }),
      fetchText: async () => ({ ok: true, status: 200, text: sampleGcode }),
    },
  );
  assert.equal(fallbackRes.ok, true, "二进制不可用时应平滑回退文本预览解析");
  assert.equal(fallbackRes.loaded.workflow.workflow_id, "wf-fallback-1");
  assert.equal(fallbackRes.loaded.gcodeText, sampleGcode);
  assert.ok(fallbackRes.loaded.prebuiltToolpath, "文本回退路径须与 workflow 原子产出已解析刀路");

  const twin = readFileSync(path.join(srcRoot, "pages/TwinPage.jsx"), "utf8");
  const hookSrc = readFileSync(path.join(srcRoot, "features/twin/useTwinToolpath.js"), "utf8");
  assert.match(twin, /useTwinToolpath\(/, "TwinPage 须通过 useTwinToolpath 加载刀路");
  assert.match(hookSrc, /seq !== loadSeqRef\.current/, "旧任务刀路响应不得覆盖新选中的任务");
});

test("四个页面共用 usePageEmergencyStop 两段式急停；走边框与标定矩阵发送先确认，急停路径不加确认", async () => {
  // 结构安全不变量：四个加工入口必须统一复用 usePageEmergencyStop，严禁自行重复注册 onEmergencyStop
  for (const file of ["pages/HomePage.jsx", "pages/DrawPage.jsx", "pages/TwinPage.jsx", "features/materials/useTestBurn.js"]) {
    const source = readPageSource(file);
    assert.match(source, /usePageEmergencyStop\(/, `${file} 必须复用共享页面急停`);
    assert.doesNotMatch(source, /onEmergencyStop\(/, `${file} 不得自行再注册一份急停监听`);
  }

  // 1. 行为测试 + 全文件不变量：直接运行 usePageEmergencyStop 触发器（零确认、立即下发），并保留全文件禁 showConfirm 静态护栏
  assert.doesNotMatch(
    readFileSync(path.join(srcRoot, "usePageEstop.js"), "utf8"),
    /showConfirm/,
    "急停路径不得增加确认框（覆盖多目标合并与全局事件监听等 SSR 不执行分支）",
  );
  const [{ usePageEmergencyStop }, appDialog] = await Promise.all([
    ssrServer.ssrLoadModule("/src/usePageEstop.js"),
    ssrServer.ssrLoadModule("/src/appDialog.js"),
  ]);
  const openedDialogs = [];
  const unsubscribeDialog = appDialog.subscribe((dlg) => {
    if (dlg) openedDialogs.push(dlg);
  });
  const reportedOutcomes = [];
  const estopRequests = [];
  try {
    const triggerEstop = captureHook(
      usePageEmergencyStop,
      () => ({ jobId: "job-estop-1", target: { connection_mode: "network", network_host: "192.168.1.50", network_telnet_port: 23 } }),
      (outcome) => reportedOutcomes.push(outcome),
    );
    await withLocalFetch(
      async (url, init) => {
        estopRequests.push({ url: String(url), body: JSON.parse(init.body) });
        return jsonResponse({ success: true, result: { stopped: true } });
      },
      async () => {
        const outcome = await triggerEstop();
        assert.equal(outcome.kind, "sent");
        assert.equal(outcome.via, "job");
      },
    );
    assert.equal(openedDialogs.length, 0, "急停路径绝不得弹出确认框");
    assert.equal(estopRequests.length, 1);
    assert.match(estopRequests[0].url, /\/api\/safe-action$/);
    assert.equal(estopRequests[0].body.action, "emergency_stop");
    assert.equal(estopRequests[0].body.confirmed, true);
    assert.equal(reportedOutcomes.length, 1);
  } finally {
    unsubscribeDialog();
    appDialog.resetDialogs();
  }

  // 2. 行为测试：画板走边框载荷与确认文案（附带 relative_to_head: true、power: 0）及标定矩阵确认载荷
  const drawForm = { connection_mode: "network", network_host: "192.168.1.50", network_telnet_port: "23" };
  const framingPayload = buildDrawFramingPayload(drawForm, 80, 50);
  assert.equal(framingPayload.relative_to_head, true, "画板走边框必须附带 relative_to_head: true");
  assert.equal(framingPayload.power, 0, "走边框不出光");
  assert.equal(framingPayload.min_x, 0);
  assert.equal(framingPayload.max_x, 80);
  assert.equal(framingPayload.max_y, 50);
  assert.match(framingConfirmText(drawForm, 80, 50), /192\.168\.1\.50:23/);

  const builtMatrix = buildMatrixSendRequest({
    calibrationId: "cal-1",
    connectionMode: "network",
    networkHost: "192.168.1.50",
    telnetPort: 23,
  });
  assert.equal(builtMatrix.payload.confirmed, true);
  const matrixPrompt = buildMatrixConfirmPrompt({
    preview: { cells: 9, power_min: 200, power_max: 600 },
    material: "椴木",
    thickness: "3",
    mode: "raster",
    targetLabel: builtMatrix.targetLabel,
  });
  assert.match(matrixPrompt.message, /192\.168\.1\.50:23/);

  // 3. 安全不变量（括号平衡提取单函数体，不耦合相邻函数名）：标定矩阵与画板/工作台走边框必须先 showConfirm 并判 !confirmed 才下发硬件动作
  const testBurnSrc = readPageSource("features/materials/useTestBurn.js");
  const sendMatrix = extractFunctionBody(testBurnSrc, /const handleSendMatrix = useCallback\(/, "useTestBurn.handleSendMatrix");
  assert.ok(
    sendMatrix.indexOf("showConfirm(") > 0 && sendMatrix.indexOf("showConfirm(") < sendMatrix.indexOf('postJson("/api/material-lab/send"'),
    "标定矩阵发送必须先确认再出光",
  );
  const draw = readPageSource("pages/DrawPage.jsx");
  const drawFramingHook = readPageSource("features/draw/useDrawFraming.js");
  assert.match(draw, /useDrawFraming\(/, "DrawPage 走边框委托给 useDrawFraming");
  assert.match(drawFramingHook, /showConfirmFn\s*=\s*showConfirm/, "useDrawFraming 默认确认框必须指向 showConfirm");
  assert.match(drawFramingHook, /postJsonFn\s*=\s*postJson/, "useDrawFraming 默认请求必须指向 client.js postJson");
  const framing = extractFunctionBody(drawFramingHook, /async function runFraming\s*\(\)/, "useDrawFraming.runFraming");
  assert.ok(
    framing.indexOf("showConfirmFn(") > 0 && framing.indexOf("showConfirmFn(") < framing.indexOf('postJsonFn("/api/device/framing"'),
    "画板走边框必须先确认再下发",
  );
  assert.match(framing, /if \(!confirmed \|\| press !== estopPressCount\(\)\)/);
  assert.match(framing, /buildDrawFramingPayload\(/, "画板走边框必须经 buildDrawFramingPayload 附带 relative_to_head");
  const home = readPageSource("pages/HomePage.jsx");
  const framingHook = readPageSource("engrave/useEngraveFraming.js");
  assert.match(home, /useEngraveFraming\(/, "HomePage 走边框委托给 useEngraveFraming");
  const wbFramingEntry = extractFunctionBody(framingHook, /const runFraming = useCallback\(async \(\) =>/, "useEngraveFraming.runFraming");
  assert.match(wbFramingEntry, /runExclusive\(framingFlowRef,\s*framingFlow\)/, "runFraming 须经 runExclusive 委托 framingFlow");
  const wbFraming = extractFunctionBody(framingHook, /const framingFlow = useCallback\(async \(\) =>/, "useEngraveFraming.framingFlow");
  assert.ok(
    wbFraming.indexOf("showConfirmFn(") > 0 && wbFraming.indexOf("showConfirmFn(") < wbFraming.indexOf('postJsonFn("/api/device/framing"'),
    "工作台走边框必须先确认再下发",
  );
  assert.match(wbFraming, /if \(!confirmed/);

  // 4. SSR 行为测试：PreviewImage 渲染期不拼接 Date.now() 缓存破坏参数，重复渲染 src 完全稳定
  const [{ PreviewImage }, { SendConfirmDialog }] = await Promise.all([
    ssrServer.ssrLoadModule("/src/components/draw/PreviewImage.jsx"),
    ssrServer.ssrLoadModule("/src/components/draw/SendConfirmDialog.jsx"),
  ]);
  const previewHtml1 = renderToStaticMarkup(
    React.createElement(PreviewImage, { title: "刀路", url: "/preview?path=draw_stable.png" }),
  );
  const previewHtml2 = renderToStaticMarkup(
    React.createElement(PreviewImage, { title: "刀路", url: "/preview?path=draw_stable.png" }),
  );
  assert.match(previewHtml1, /src="\/preview\?path=draw_stable\.png"/, "PreviewImage 渲染期不得拼 Date.now() 导致敲字时反复重拉大图");
  assert.doesNotMatch(previewHtml1, /[?&]t=\d+/);
  assert.equal(previewHtml1, previewHtml2);

  // 5. SSR 行为测试：画板确认弹窗默认走在线流式发送，不得默认勾选 SD 卡脱机
  const dialogHtml = renderToStaticMarkup(
    React.createElement(SendConfirmDialog, {
      summary: { material: "椴木", thickness_mm: 3 },
      target: "192.168.1.50:23",
      sdAvailable: true,
      busy: false,
      sendAllowed: true,
      onCancel: () => {},
      onConfirm: () => {},
      safetyWarning: "",
      controllerOverride: null,
    }),
  );
  assert.match(dialogHtml, /<button(?=[^>]*id="draw-confirm-sd")(?=[^>]*aria-checked="false")/, "SD 卡开关默认不得打开");
  assert.match(dialogHtml, /id="send-confirm-submit-btn"[^>]*>(?:<[^>]+>)*确认开刻/, "默认边传边刻，按钮写“确认开刻”");
  assert.doesNotMatch(dialogHtml, /存到 SD 卡里刻|下发方式/);

  // 6. 行为测试 + 顶层防回退：受限存储（localStorage 抛 SecurityError）下不崩且安全回退，且 DrawPage 模块顶层不得直读 localStorage
  const drawPageTop = readFileSync(path.join(srcRoot, "pages/DrawPage.jsx"), "utf8").split("export function DrawPage")[0];
  assert.doesNotMatch(drawPageTop, /localStorage\.getItem/, "DrawPage 模块顶层不得直接读取 localStorage");
  const throwingStorage = {
    getItem() {
      throw new Error("SecurityError: storage disabled");
    },
  };
  const fallbackForm = readDrawDefaultForm(throwingStorage);
  assert.equal(fallbackForm.material, "椴木");
  assert.equal(fallbackForm.thickness_mm, "3");
  await withMockGlobals(
    {
      localStorage: {
        descriptor: {
          configurable: true,
          enumerable: true,
          get() {
            throw new Error("SecurityError: localStorage blocked");
          },
        },
      },
    },
    async () => {
      assert.equal(safeBrowserStorage(), null, "访问 localStorage 抛错时须返回 null 而不崩溃");
      const formFromBlockedGlobal = readDrawDefaultForm();
      assert.equal(formFromBlockedGlobal.material, "椴木");
    },
  );
});

test("全局浮层、语音子卡、摄像头与 3D 视口边界回归（防轮询分裂、防旧设备误发、防输入吞字符与减弱动画残留）", async () => {
  // 行为测试：AI 预览目标变更拦截逻辑 + 审批倒计时过期禁用逻辑
  const storageA = createMemoryStorage({
    "laser-forge-conn-mode": "network",
    "laser-forge-host": "192.168.1.50",
    "laser-forge-telnet-port": "23",
  });
  const storageB = createMemoryStorage({
    "laser-forge-conn-mode": "network",
    "laser-forge-host": "192.168.1.99",
    "laser-forge-telnet-port": "23",
  });
  const connA = connectionView(savedConnectionForm(storageA));
  const connB = connectionView(savedConnectionForm(storageB));
  assert.notEqual(connA.targetKey, connB.targetKey);
  assert.equal(canStartAiPreview({ checked: true, busy: false, targetReady: true, targetChanged: true }), false, "目标设备变更时必须禁止开刻");
  assert.equal(canStartAiPreview({ checked: true, busy: false, targetReady: true, targetChanged: false }), true);

  assert.equal(secondsLeft(1000, 0, 1_005_000), 0);
  assert.equal(canApprove({ checked: true, busy: false, failed: false, remaining: 0 }), false);

  // 结构不变量：以下 9 项均为挂在内部 useEffect / 输入事件或浏览器媒体 API 上的状态守卫（无纯无挂载入口）
  const aiPreview = readFileSync(path.join(srcRoot, "components/AiPreviewCenter.jsx"), "utf8");
  assert.match(aiPreview, /const liveConn = connectionView\(savedConnectionForm\(\)\)/, "AI 预览窗提交前必须实时复核最新设备连接目标");
  assert.match(aiPreview, /目标设备已变更为/, "设备目标变更时须拦截并要求重新确认");

  // 行为校验：useActiveJobs 切窗口并发轮询时按世代号丢弃晚到的旧响应，防止进度回退与轮询分裂
  {
    const [{ useActiveJobs }, { createHookHost, flushTick, withMockBrowser }] = await Promise.all([
      ssrServer.ssrLoadModule("/src/jobs/useActiveJobs.js"),
      import("./_hookHost.mjs"),
    ]);
    await withMockBrowser({}, async ({ doc }) => {
      let resolveFirst;
      let pollCalls = 0;
      const host = createHookHost(() =>
        useActiveJobs({
          activeJobCount: 0,
          pollMs: 60_000,
          getJsonFn: () => {
            pollCalls += 1;
            if (pollCalls === 1) {
              return new Promise((resolve) => {
                resolveFirst = resolve;
              });
            }
            return Promise.resolve({
              ok: true,
              data: {
                success: true,
                result: { jobs: [{ job_id: "job-race", state: "running", lines_sent: 60, total_lines: 100 }] },
              },
            });
          },
        }),
      );
      try {
        host.render({});
        await flushTick(10);
        assert.equal(pollCalls, 1);
        // 切窗口触发新一轮轮询并先返回 60%
        doc.dispatchEvent(new Event("visibilitychange"));
        await flushTick(20);
        assert.equal(pollCalls, 2);
        assert.equal(host.current().jobs[0]?.percent, 60);
        // 第 1 轮旧响应晚到（10%）：必须按世代号丢弃，不能覆盖 60%
        resolveFirst({
          ok: true,
          data: {
            success: true,
            result: { jobs: [{ job_id: "job-race", state: "running", lines_sent: 10, total_lines: 100 }] },
          },
        });
        await flushTick(20);
        assert.equal(host.current().jobs[0]?.percent, 60, "晚到的旧轮询响应不得覆盖新进度");
      } finally {
        host.unmount();
      }
    });
  }

  // 行为校验：useApprovalQueue 倒计时归零自动经 removeShown 移除卡片并同步顶栏待审批计数
  {
    const [{ useApprovalQueue }, { createHookHost, flushTick, withMockBrowser }] = await Promise.all([
      ssrServer.ssrLoadModule("/src/approvals/useApprovalQueue.js"),
      import("./_hookHost.mjs"),
    ]);
    await withMockBrowser({}, async () => {
      const counts = [];
      const targetUpdates = [];
      const nowSec = Math.floor(Date.now() / 1000);
      const host = createHookHost(() =>
        useApprovalQueue({
          open: true,
          enabledOverride: true,
          onPendingCountChange: (n) => counts.push(n),
          onPendingTargetsChange: (t) => targetUpdates.push(t),
          getJsonFn: async () => ({
            ok: true,
            data: {
              success: true,
              result: {
                server_time: nowSec,
                ttl_seconds: 120,
                approvals: [
                  {
                    approval_id: "apr-expired",
                    kind: "safe_action",
                    target_record: "act-1",
                    status: "pending",
                    expires_at: nowSec - 1,
                    digest: "b".repeat(64),
                  },
                ],
              },
            },
          }),
        }),
      );
      try {
        host.render({});
        await flushTick(30);
        assert.equal(host.current().shown, null, "倒计时归零后必须自动移除当前卡片");
        assert.equal(host.current().pending.length, 0);
        assert.equal(counts.at(-1), 0, "移除过期卡片后必须同步顶栏待审批计数为 0");
        assert.deepEqual(targetUpdates.at(-1), [], "移除过期卡片后必须同步清空待批目标");
      } finally {
        host.unmount();
      }
    });
  }

  // 2026-11-26 Jev 一节抽成 JevSettingsSection（偏好设置与语音中心官方链路共用）
  const settings = readFileSync(path.join(srcRoot, "components/JevSettingsSection.jsx"), "utf8");
  assert.match(settings, /postJson\("\/api\/settings", \{ jev_enabled: enabled \}\)/);
  assert.match(settings, /slotId="laser_feedback"/);
  assert.doesNotMatch(settings, /jev_api_key|jev_delete_api_key|jev_endpoint|\/api\/jev\/test|requestAiRegistryGoto/);

  const homeCard = readFileSync(path.join(srcRoot, "components/VoiceHomeCard.jsx"), "utf8");
  assert.match(homeCard, /media_text:\s*raw/, "家居媒体白名单须保留原始换行草稿，避免回车被实时吃掉");

  const pluginsCard = readFileSync(path.join(srcRoot, "components/VoicePluginsCard.jsx"), "utf8");
  assert.match(pluginsCard, /parseOptionalNumber\(config\.weather_latitude/, "天气经纬度编辑期保留文本，保存时再转数字，不吃小数点与负号");

  const { default: VoiceSpeakerCard } = await ssrServer.ssrLoadModule("/src/components/VoiceSpeakerCard.jsx");
  const speakerHtml = renderToStaticMarkup(React.createElement(VoiceSpeakerCard, { active: false }));
  assert.match(speakerHtml, /<button[^>]*disabled=""[^>]*>开始三段登记<\/button>/, "无有效在线会话时声纹登记按钮默认禁用");
  const speakerCard = readFileSync(path.join(srcRoot, "components/VoiceSpeakerCard.jsx"), "utf8");
  assert.match(speakerCard, /disabled=\{busy\|\|!activeTarget/, "声纹采集按钮须校验有效在线会话，防设备重连后假亮静默");

  const cameraPage = readFileSync(path.join(srcRoot, "pages/CameraPage.jsx"), "utf8");
  assert.match(cameraPage, /prefers-reduced-motion:\s*reduce/, "系统开启减弱动画时须单层替换画面，避免旧帧残留 DOM");

  // 1. SSR 行为测试：TwinStage3D 实机遥测 MPos/WPos 坐标不得二次叠加虚拟木牌偏置与缩放，离线推演才叠加
  const { TwinStage3D } = await ssrServer.ssrLoadModule("/src/components/TwinStage3D.jsx");
  const offsetWorkspace = {
    xTravelMm: 100,
    yTravelMm: 100,
    zTravelMm: 20,
    toolpathOffsetX: 20,
    toolpathOffsetY: 15,
    toolpathScaleX: 2,
    toolpathScaleY: 2,
  };
  const liveTwinHtml = renderToStaticMarkup(
    React.createElement(TwinStage3D, {
      workspace: offsetWorkspace,
      toolpath: null,
      pose: { x: 12.5, y: 8.25, z: 0, isLiveHardware: true, sourceLabel: "实机 MPos 坐标", laserOn: false },
    }),
  );
  assert.match(liveTwinHtml, /aria-label="激光头实时坐标"/, "实机遥测坐标须按机台真实物理坐标显示");
  assert.match(liveTwinHtml, /<span class="twin-coord-axis">X<\/span><b>12\.50<\/b>/, "实机 X 坐标不得再叠加虚拟偏置与缩放");
  assert.match(liveTwinHtml, /<span class="twin-coord-axis">Y<\/span><b>8\.25<\/b>/, "实机 Y 坐标不得再叠加虚拟偏置与缩放");

  const simTwinHtml = renderToStaticMarkup(
    React.createElement(TwinStage3D, {
      workspace: offsetWorkspace,
      toolpath: null,
      pose: { x: 12.5, y: 8.25, z: 0, isLiveHardware: false, sourceLabel: "离线推演", laserOn: false },
    }),
  );
  assert.match(simTwinHtml, /aria-label="刀路推演坐标"/);
  assert.match(simTwinHtml, /<span class="twin-coord-axis">X<\/span><b>45\.00<\/b>/, "离线推演局部坐标应叠加虚拟缩放与偏置 (12.5*2+20)");
  assert.match(simTwinHtml, /<span class="twin-coord-axis">Y<\/span><b>31\.50<\/b>/, "离线推演局部坐标应叠加虚拟缩放与偏置 (8.25*2+15)");

  // 2. 行为测试：WorkbenchMaterialCard 点击「调整库内参数」真实拉取 /api/material-lab/export 并传入完整 existing_thicknesses
  const [{ WorkbenchMaterialCard }, appDialog] = await Promise.all([
    ssrServer.ssrLoadModule("/src/components/workbench/WorkbenchMaterialCard.jsx"),
    ssrServer.ssrLoadModule("/src/appDialog.js"),
  ]);
  const modalDataCalls = [];
  const modalOpenCalls = [];
  const matCardTree = WorkbenchMaterialCard({
    activeTool: "text",
    textStyle: "outline",
    imageEngravingMode: "raster",
    materials: [{ name: "椴木", thicknesses: [3, 5] }],
    selectedMaterial: "椴木",
    setSelectedMaterial: () => {},
    selectedThickness: "3",
    setSelectedThickness: () => {},
    availableThicknesses: [3, 5],
    powerPercent: 55,
    recommendedFeedRate: 1800,
    recommendedPasses: 1,
    hasRecommendation: true,
    setMaterialModalData: (data) => modalDataCalls.push(data),
    setShowMaterialModal: (open) => modalOpenCalls.push(open),
    customParams: false,
    setCustomParams: () => {},
    customPower: 50,
    setCustomPower: () => {},
    customFeed: 1500,
    setCustomFeed: () => {},
    customPasses: 1,
    setCustomPasses: () => {},
  });
  const editMatBtn = findElement(
    matCardTree,
    (el) => el.type === "button" && elementText(el).includes("调整库内参数"),
  );
  assert.ok(editMatBtn?.props?.onClick, "工作台材料卡须渲染「调整库内参数」按钮");

  const exportedThicknesses = {
    "3": { engrave: { outline: { laser_max_power: 550, feed_rate: 1800, passes: 1 } } },
    "5": { cut: { laser_max_power: 820, feed_rate: 420, passes: 2 } },
  };
  const exportRequests = [];
  await withLocalFetch(
    async (url) => {
      exportRequests.push(String(url));
      return jsonResponse({
        success: true,
        result: { library: { materials: { 椴木: { thicknesses: exportedThicknesses } } } },
      });
    },
    async () => {
      await editMatBtn.props.onClick();
    },
  );
  assert.equal(exportRequests.length, 1);
  assert.match(exportRequests[0], /\/api\/material-lab\/export$/);
  assert.deepEqual(modalDataCalls[0].existing_thicknesses, exportedThicknesses, "须把完整各厚度参数传给 MaterialModal");
  assert.deepEqual(modalDataCalls[0].thicknesses, ["3", "5"]);
  assert.deepEqual(modalOpenCalls, [true]);

  // export 失败时必须中止打开弹窗并提示，绝不拿空规格覆盖库内其他厚度
  const alertDialogs = [];
  const unsubMatAlert = appDialog.subscribe((dlg) => {
    if (dlg) {
      alertDialogs.push(dlg);
      appDialog.resolveDialog(dlg.id, true);
    }
  });
  try {
    await withLocalFetch(async () => jsonResponse({ success: false, result: "boom" }, 500), async () => {
      await editMatBtn.props.onClick();
    });
    assert.equal(modalOpenCalls.length, 1, "export 失败时不得打开材料编辑弹窗");
    assert.equal(alertDialogs.length, 1);
  } finally {
    unsubMatAlert();
    appDialog.resetDialogs();
  }

  // 3. 行为测试：MaterialModal 编辑缺省 existing_thicknesses 时自动兜底拉取 /api/material-lab/export；拉取失败时中止保存
  const { MaterialModal } = await ssrServer.ssrLoadModule("/src/components/MaterialModal.jsx");
  const editInnerEl = MaterialModal({
    visible: true,
    initialData: {
      name: "胡桃木",
      thicknesses: [2, 4],
      power_percent: 50,
      feed_rate: 1200,
      laser_mode: "cut",
      engraving_mode: "cut",
      target_thickness: "2",
      // 故意不传 existing_thicknesses，验证弹窗内兜底拉取
    },
    onClose: () => {},
    onSaved: () => {},
    onDeleted: () => {},
  });
  const editModalTree = captureElementTree(editInnerEl.type, editInnerEl.props);
  const saveEditBtn = findElement(
    editModalTree,
    (el) => el.type === "button" && elementText(el).includes("保存材料"),
  );
  assert.ok(saveEditBtn?.props?.onClick);

  const fallbackSaveCalls = [];
  await withLocalFetch(
    async (url, init) => {
      fallbackSaveCalls.push({ url: String(url), method: init?.method || "GET", body: init?.body ? JSON.parse(init.body) : null });
      if (String(url).endsWith("/api/material-lab/export")) {
        return jsonResponse({
          success: true,
          result: {
            library: {
              materials: {
                胡桃木: {
                  thicknesses: {
                    "2": { cut: { laser_min_power: 0, laser_max_power: 720, feed_rate: 410, travel_rate: 3000, threshold: -1, passes: 3, pixel_size_mm: 0.1 } },
                    "4": { cut: { laser_min_power: 0, laser_max_power: 850, feed_rate: 300, travel_rate: 3000, threshold: -1, passes: 2, pixel_size_mm: 0.1 } },
                  },
                },
              },
            },
          },
        });
      }
      return jsonResponse({ success: true, result: { name: "胡桃木" } });
    },
    async () => {
      await saveEditBtn.props.onClick();
    },
  );
  assert.equal(fallbackSaveCalls.length, 2, "缺省 existing_thicknesses 编辑保存前须先拉取 export 再提交 manage");
  assert.match(fallbackSaveCalls[0].url, /\/api\/material-lab\/export$/);
  assert.match(fallbackSaveCalls[1].url, /\/api\/material-lab\/manage$/);
  assert.equal(fallbackSaveCalls[1].body.prune_missing_thicknesses, true, "拿到完整既有厚度后才允许标记 prune_missing_thicknesses");
  assert.equal(fallbackSaveCalls[1].body.thicknesses["2"].cut.passes, 3, "兜底拉取应保留 2mm 原有精细遍数");
  assert.equal(fallbackSaveCalls[1].body.thicknesses["4"].cut.laser_max_power, 850, "兜底拉取应保留 4mm 原有功率");

  const abortedSaveCalls = [];
  await withLocalFetch(
    async (url) => {
      abortedSaveCalls.push(String(url));
      return new Response("export unavailable", { status: 503 });
    },
    async () => {
      await saveEditBtn.props.onClick();
    },
  );
  assert.equal(abortedSaveCalls.length, 1, "兜底拉取 export 失败时必须立即中止，绝不发起 /api/material-lab/manage");
  assert.match(abortedSaveCalls[0], /\/api\/material-lab\/export$/);

  // 4. SSR + 行为测试：DeviceConnectionModal 串口下拉含「✎ 手动输入串口…」，刷新串口列表不覆盖已有非空串口、为空时才自动填充
  const { DeviceConnectionModal } = await ssrServer.ssrLoadModule("/src/components/DeviceConnectionModal.jsx");
  const serialStorage = createMemoryStorage({
    "laser-forge-conn-mode": "serial",
    "laser-forge-serial-port": "COM9",
    "laser-forge-baud": "115200",
  });
  await withMockGlobals(
    {
      localStorage: serialStorage,
      window: { location: { origin: "http://127.0.0.1:8766" }, dispatchEvent() {} },
      fetch: async () =>
        new Response(JSON.stringify({ success: true, result: { ports: ["COM3", "COM4"] } }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }),
    },
    async () => {
      const connModalHtml = renderToStaticMarkup(
        React.createElement(DeviceConnectionModal, {
          visible: true,
          onClose: () => {},
          connectionStatus: null,
          setConnectionStatus: () => {},
        }),
      );
      assert.match(connModalHtml, /<option value="__custom__">✎ 手动输入串口…<\/option>/, "统一设备连接弹窗串口下拉须支持手动输入串口号");

      const bodyEl = DeviceConnectionModal({
        visible: true,
        onClose: () => {},
        connectionStatus: null,
        setConnectionStatus: () => {},
      });
      const bodyTree = captureElementTree(bodyEl.type, bodyEl.props);
      const refreshBtn = findElement(bodyTree, (el) => el.props?.id === "conn-refresh-ports");
      assert.ok(refreshBtn?.props?.onClick);
      await refreshBtn.props.onClick();
      assert.equal(serialStorage.getItem("laser-forge-serial-port"), "COM9", "刷新串口列表不得覆盖用户已存的非空串口号");

      // 用户尚未保存串口时，刷新串口列表自动填入首个可用串口
      serialStorage.setItem("laser-forge-serial-port", "");
      const emptyBodyEl = DeviceConnectionModal({
        visible: true,
        onClose: () => {},
        connectionStatus: null,
        setConnectionStatus: () => {},
      });
      const emptyTree = captureElementTree(emptyBodyEl.type, emptyBodyEl.props);
      const emptyRefreshBtn = findElement(emptyTree, (el) => el.props?.id === "conn-refresh-ports");
      await emptyRefreshBtn.props.onClick();
      assert.equal(serialStorage.getItem("laser-forge-serial-port"), "COM3", "串口为空时刷新可自动填入发现的首个串口");
    },
  );

  // 5. SSR 行为测试：MaterialLabPage 接入统一连接按钮 #lab-open-connection；并保留“绝不自行枚举 /api/ui/serial-ports”负面不变量
  const { MaterialLabPage } = await ssrServer.ssrLoadModule("/src/pages/MaterialLabPage.jsx");
  const labHtml = renderToStaticMarkup(
    React.createElement(MaterialLabPage, {
      onNavigate: () => {},
      connectionStatus: null,
      setConnectionStatus: () => {},
      onOpenConnection: () => {},
    }),
  );
  assert.match(labHtml, /id="lab-open-connection"/, "材料实验室连接条须接入统一设备连接弹窗");
  // 负面结构不变量：确保材料实验室及其分片绝不自行请求 /api/ui/serial-ports 覆写全局串口
  const matLab = readPageSource("pages/MaterialLabPage.jsx");
  assert.doesNotMatch(matLab, /\/api\/ui\/serial-ports/, "材料实验室挂载不得自行拉取串口列表覆写全局已存串口");

  // 6. SSR 行为测试 + 浏览器 Web Audio / 麦克风生命周期结构不变量：BuiltinModelGroups
  const { BuiltinModelGroups } = await ssrServer.ssrLoadModule("/src/components/voice-builtin/BuiltinModelGroups.jsx");
  const minimalBuiltinStatus = {
    running: true,
    registry_bindings: {
      voice_llm: { binding_mode: "registry_ref", model_id: "llm-1", valid: true },
      voice_asr: { binding_mode: "registry_ref", model_id: "asr-1", valid: true },
      voice_tts: { binding_mode: "registry_ref", model_id: "tts-1", valid: true },
    },
    local: { settings: { vad: false, asr: false, tts: false, jev_filter_enabled: false }, models: [] },
  };
  const busyMixHtml = renderToStaticMarkup(
    React.createElement(BuiltinModelGroups, {
      builtin: { status: minimalBuiltinStatus, busy: true, setStatus() {}, setBusy() {} },
    }),
  );
  const idleMixHtml = renderToStaticMarkup(
    React.createElement(BuiltinModelGroups, {
      builtin: { status: minimalBuiltinStatus, busy: false, setStatus() {}, setBusy() {} },
    }),
  );
  const busyLlmSelect = busyMixHtml.match(/<select[^>]*id="voice-builtin-mix-select-llm"[^>]*>/);
  const idleLlmSelect = idleMixHtml.match(/<select[^>]*id="voice-builtin-mix-select-llm"[^>]*>/);
  assert.ok(busyLlmSelect && /\bdisabled(?:="")?/.test(busyLlmSelect[0]), "busy 期间必须禁用整栏模型切换下拉框");
  assert.ok(idleLlmSelect && !/\bdisabled(?:="")?/.test(idleLlmSelect[0]), "空闲时模型切换下拉框应可操作");

  // 结构不变量：「用麦克风试跑」依赖浏览器 AudioContext / navigator.mediaDevices.getUserMedia 与内部录音态，无纯 Node 运行时等价
  const builtinCard = readFileSync(path.join(srcRoot, "components/voice-builtin/BuiltinModelGroups.jsx"), "utf8");
  assert.match(builtinCard, /if \(micOpeningRef\.current\)/, "「用麦克风试跑」在系统授权弹窗期间须防双击重入");
  assert.match(builtinCard, /ctx\.state === "suspended"[\s\S]{0,80}ctx\.resume\(\)/, "新建 AudioContext 处于挂起态时须调用 resume()");
  assert.match(builtinCard, /stopMicSession\(true\)/, "切换模型来源与卸载时须中止在途录音与麦克风授权");
  assert.match(builtinCard, /const testBlocked = Boolean\(busy \|\| mixBusy \|\| pipeline\?\.running \|\| recordingChain \|\| openingMic\);/);
  assert.match(builtinCard, /value=\{view\.selectValue\}\s+disabled=\{testBlocked\}/, "试跑与录音期间须禁用整栏模型切换下拉框");
  for (const id of ["voice-builtin-use-recommended", "voice-builtin-test-chain", "voice-builtin-test-all"]) {
    assert.match(builtinCard, new RegExp(`id="${id}"[\\s\\S]{0,120}?disabled=\\{testBlocked\\}`), `${id} 在试跑与录音期间须禁用`);
  }
});

test("前端安全与状态止血回归护栏（发送未知结果、拖拽不吞急停、局域网鉴权预览、弹窗层级与关闭重置）", async () => {
  // C-1 行为测试：workbenchCanonicalTarget、sendProgressForUnknownResult、runExclusive 与 matrixSendOutcome（status === 0）
  assert.equal(
    workbenchCanonicalTarget({ connectionMode: "serial", serialPort: "COM5", baudrate: 250000 }),
    "COM5@250000",
  );
  assert.equal(
    workbenchCanonicalTarget({ connectionMode: "serial", serialPort: "/dev/ttyUSB0", baudrate: 0 }),
    "/dev/ttyUSB0@115200",
    "串口波特率缺省时规范目标默认 115200",
  );
  assert.equal(
    workbenchCanonicalTarget({ connectionMode: "network", networkHost: "192.168.1.50", telnetPort: 23 }),
    "192.168.1.50:23",
  );
  assert.deepEqual(
    sendProgressForUnknownResult(null, 500, "COM5@115200"),
    { sent: 0, total: 500, target: "COM5@115200" },
  );
  assert.equal(
    sendProgressForUnknownResult({ sent: 12, total: 500, target: "192.168.1.50:23" }, 500, "COM5@115200").target,
    "192.168.1.50:23",
    "已有原任务目标时急停通道不得被新表单覆写",
  );

  const lockRef = { current: false };
  const gate = createDeferred();
  let runs = 0;
  const firstRun = runExclusive(lockRef, async () => {
    runs += 1;
    await gate.promise;
    return "first";
  });
  const secondRun = await runExclusive(lockRef, async () => {
    runs += 1;
    return "second";
  });
  assert.equal(secondRun, undefined, "runExclusive 在途期间须拦截并发重入");
  gate.resolve();
  assert.equal(await firstRun, "first");
  assert.equal(runs, 1);

  const serialBuilt = buildMatrixSendRequest({
    calibrationId: "cal-serial",
    connectionMode: "serial",
    serialPort: "COM6",
    baudrate: 250000,
  });
  const serialUnknown = matrixSendOutcome({ status: 0, ok: false, data: null }, serialBuilt);
  assert.equal(serialUnknown.kind, "unknown");
  assert.equal(serialUnknown.poll, true, "材料矩阵发送断连须继续轮询原任务");
  assert.equal(serialUnknown.sendState.connectionLost, true);
  assert.equal(serialUnknown.sendState.target, "COM6@250000", "串口未知结果急停目标须为 port@baudrate");
  const defaultBaudUnknown = matrixSendOutcome(
    { status: 0, ok: false, data: null },
    { payload: { connection_mode: "serial", port: "COM6", baudrate: 0 }, targetLabel: "COM6 @ 115200" },
  );
  assert.equal(defaultBaudUnknown.sendState.target, "COM6@115200");

  // 结构不变量：页面级发送/续雕断连分支与目标拼装调用点（useEngraveSend / MaterialLabPage / AiPreviewCenter 内部异步事件处理器）
  const engraveSendSrc = readFileSync(path.join(srcRoot, "engrave/useEngraveSend.js"), "utf8");
  const { isLaunchResultUnsure } = await ssrServer.ssrLoadModule("/src/approvalJobMonitor.js");
  assert.equal(isLaunchResultUnsure({ status: 0 }), true, "没有回音必须按结果未知处理");
  for (const code of ["launch_before_restart", "launch_already_settled", "launch_in_progress"]) {
    const res = { ok: false, status: 409, data: { success: false, result: "拒绝", detail: { error_code: code } } };
    assert.equal(isLaunchResultUnsure(res), true, code);
    assert.equal(matrixSendOutcome(res, { payload: {}, targetLabel: "x" }).kind, "unknown", code);
  }
  assert.equal(isLaunchResultUnsure({ status: 409, data: { detail: { error_code: "device_busy" } } }), false);
  assert.equal((engraveSendSrc.match(/isLaunchResultUnsure\(res\)/g) || []).length >= 2, true, "工作台发送与续雕均须处理没有回音与重复编号");
  assert.match(engraveSendSrc, /sendInFlightRef\.current/, "工作台确认开刻后自动握手期间须防重入双发");
  assert.equal((engraveSendSrc.match(/const canonicalTarget = workbenchCanonicalTarget\(deviceConnection\)/g) || []).length, 4, "工作台开刻与续雕的断连、异常四处都须补规范目标");

  const testBurnSrc = readFileSync(path.join(srcRoot, "features/materials/useTestBurn.js"), "utf8");
  assert.match(testBurnSrc, /matrixSendOutcome\(res, built\)[\s\S]{0,600}startMatrixPolling\(activeId/, "材料矩阵试刻须按发送结果的 poll 继续轮询原任务");

  const aiPreviewSrc = readFileSync(path.join(srcRoot, "components/AiPreviewCenter.jsx"), "utf8");
  assert.match(aiPreviewSrc, /isLaunchResultUnsure\(res\)[\s\S]{0,600}connectionLost:\s*true/, "AI 预览窗开刻断连须转入跟踪态");
  assert.match(aiPreviewSrc, /const canonicalTarget =[\s\S]{0,160}\$\{liveConn\.payload\.port\}@\$\{Number\(liveConn\.payload\.baudrate\) \|\| 115200\}/);

  // C-2 结构不变量：WorkbenchCanvas 拖拽依赖浏览器 PointerEvent 坐标与 capture 阶段 document.addEventListener，无纯 Node 运行时等价
  const canvasSrc = readFileSync(path.join(srcRoot, "components/WorkbenchCanvas.jsx"), "utf8");
  assert.match(canvasSrc, /document\.removeEventListener\("click",\s*swallowClick,\s*\{\s*capture:\s*true\s*\}\)/);
  assert.match(canvasSrc, /window\.setTimeout\(stopSwallowing,\s*0\)/);
  assert.match(canvasSrc, /pointercancel/);

  // C-3 行为测试：PreviewImage 与 WorkbenchMonitorCard 在局域网配对（有 authToken）时走鉴权，绝不直链无鉴权 /preview
  const [
    { PreviewImage },
    { WorkbenchMonitorCard },
    authSession,
  ] = await Promise.all([
    ssrServer.ssrLoadModule("/src/components/draw/PreviewImage.jsx"),
    ssrServer.ssrLoadModule("/src/components/workbench/WorkbenchMonitorCard.jsx"),
    ssrServer.ssrLoadModule("/src/authSession.js"),
  ]);
  const pairedSessionStorage = createMemoryStorage();
  await withMockGlobals(
    {
      sessionStorage: pairedSessionStorage,
      window: { location: { origin: "http://192.168.1.10:9666" }, dispatchEvent() {} },
    },
    async () => {
      // 无 token（本机回环）：PreviewImage 直接渲染 <img>，MonitorCard onError 允许重试直链
      authSession.clearAuthToken();
      const localPreviewHtml = renderToStaticMarkup(
        React.createElement(PreviewImage, { title: "预览", url: "/preview?path=cut.png", empty: "鉴权加载中" }),
      );
      assert.match(localPreviewHtml, /<img src="\/preview\?path=cut\.png"/);

      const monitorProps = {
        previewUrl: "blob:http://127.0.0.1/orig",
        previewStale: false,
        currentWorkflow: { artifacts: { image_file: "out/p1.png" } },
        dimensions: null,
        sendProgress: null,
        gcodeText: "",
        timeEstimate: null,
        busy: false,
        framingBusy: false,
        overlayStatus: "idle",
        framingShape: "box",
        setFramingShape: () => {},
        connectionForm: {},
        motionPayload: {},
        addLog: () => {},
        adoptDerivedWorkflow: () => {},
        handleGeneratePreview: () => {},
        handleConfirmSend: () => {},
        handleResumeSend: () => {},
        handleFraming: () => {},
        handleExportGcode: () => {},
        handleCancelJob: () => {},
        handleEStop: () => {},
      };
      const localMonitorTree = WorkbenchMonitorCard(monitorProps);
      const localImg = findElement(localMonitorTree, (el) => el.type === "img" && el.props?.src === "blob:http://127.0.0.1/orig");
      assert.ok(localImg?.props?.onError);
      const localTarget = { dataset: {}, src: "blob:http://127.0.0.1/orig" };
      localImg.props.onError({ currentTarget: localTarget });
      assert.equal(localTarget.dataset.retried, "true");
      assert.match(localTarget.src, /^\/preview\?path=out%2Fp1\.png&t=\d+$/);

      // 有配对 token（局域网浏览器）：PreviewImage 不得输出未鉴权 <img src="/preview...">；MonitorCard onError 必须直接 return
      authSession.storeAuthToken("lan-pair-token-xyz");
      const pairedPreviewHtml = renderToStaticMarkup(
        React.createElement(PreviewImage, { title: "预览", url: "/preview?path=cut.png", empty: "鉴权加载中" }),
      );
      assert.doesNotMatch(pairedPreviewHtml, /<img /, "局域网配对模式下 PreviewImage 不得直链未鉴权 /preview");
      assert.match(pairedPreviewHtml, /鉴权加载中/);

      const pairedMonitorTree = WorkbenchMonitorCard(monitorProps);
      const pairedImg = findElement(pairedMonitorTree, (el) => el.type === "img" && el.props?.src === "blob:http://127.0.0.1/orig");
      const pairedTarget = { dataset: {}, src: "blob:http://127.0.0.1/orig" };
      pairedImg.props.onError({ currentTarget: pairedTarget });
      assert.equal(pairedTarget.dataset.retried, undefined, "局域网鉴权模式下 onError 不得回写未鉴权直链");
      assert.equal(pairedTarget.src, "blob:http://127.0.0.1/orig");

      authSession.clearAuthToken();
    },
  );

  // C-4 结构不变量：ApprovalCenter 仅在桌面会话轮询到待审批项后渲染遮罩，验证其 z-index 专用类名压在 AiPreviewCenter 之上
  const approvalSrc = readFileSync(path.join(srcRoot, "components/ApprovalCenter.jsx"), "utf8");
  assert.match(approvalSrc, /approval-center-modal/);

  // C-5 行为测试：MaterialModal 过滤 surface 非数字键，仅编辑且拿到 existing_thicknesses 时才裁剪，新建材料不裁剪
  const { MaterialModal, buildMaterialSavePayload, isSurfaceOnlyModalData } = await ssrServer.ssrLoadModule("/src/components/MaterialModal.jsx");
  assert.equal(isSurfaceOnlyModalData({ name: "阳极氧化铝", thicknesses: ["surface"] }), true);
  assert.equal(isSurfaceOnlyModalData({ name: "椴木", thicknesses: ["surface", 3, 5] }), false);
  const mixedSurfaceHtml = renderToStaticMarkup(
    React.createElement(MaterialModal, {
      visible: true,
      initialData: {
        name: "椴木",
        thicknesses: ["surface", 3, 5],
        power_percent: 50,
        feed_rate: 1500,
      },
      onClose: () => {},
      onSaved: () => {},
    }),
  );
  assert.match(mixedSurfaceHtml, /value="3, 5"/, "MaterialModal 须过滤掉 'surface' 非数字键避免阻塞数字厚度校验");
  assert.doesNotMatch(mixedSurfaceHtml, /value="[^"]*surface[^"]*"/);

  const createInnerEl = MaterialModal({
    visible: true,
    initialData: null,
    onClose: () => {},
    onSaved: () => {},
  });
  const createTree = captureElementTree(createInnerEl.type, createInnerEl.props);
  assert.ok(findElement(createTree, (el) => el.type === "button" && elementText(el).includes("添加材料")));
  const createPayload = buildMaterialSavePayload({
    material: "新木板",
    thickList: [3],
    power: 50,
    feedRate: 1500,
    pruneMissingThicknesses: false,
  });
  assert.equal(createPayload.prune_missing_thicknesses, undefined, "新建材料不得带 prune_missing_thicknesses");

  // C-7 行为测试：SettingsModal 与 CloseConfirmModal 外层无 Hook、visible=false 直接返回 null，visible=true 挂载独立内层组件以在关闭时彻底卸载重置状态
  const [{ SettingsModal }, { CloseConfirmModal }] = await Promise.all([
    ssrServer.ssrLoadModule("/src/components/SettingsModal.jsx"),
    ssrServer.ssrLoadModule("/src/components/CloseConfirmModal.jsx"),
  ]);
  assert.equal(SettingsModal({ visible: false, onClose: () => {} }), null, "SettingsModal 关闭时必须卸载内层状态");
  assert.equal(renderToStaticMarkup(React.createElement(SettingsModal, { visible: false, onClose: () => {} })), "");
  const settingsOpenEl = SettingsModal({ visible: true, onClose: () => {} });
  assert.ok(settingsOpenEl && typeof settingsOpenEl.type === "function" && settingsOpenEl.type !== SettingsModal);
  const settingsHtml = renderToStaticMarkup(React.createElement(SettingsModal, { visible: true, onClose: () => {} }));
  assert.match(settingsHtml, /role="dialog"/);

  assert.equal(CloseConfirmModal({ visible: false, onClose: () => {}, onConfirm: () => {} }), null, "CloseConfirmModal 关闭时必须卸载内层状态");
  assert.equal(renderToStaticMarkup(React.createElement(CloseConfirmModal, { visible: false, onClose: () => {}, onConfirm: () => {} })), "");
  const closeOpenEl = CloseConfirmModal({ visible: true, onClose: () => {}, onConfirm: () => {} });
  assert.ok(closeOpenEl && typeof closeOpenEl.type === "function" && closeOpenEl.type !== CloseConfirmModal);
  const closeHtml = renderToStaticMarkup(React.createElement(CloseConfirmModal, { visible: true, onClose: () => {}, onConfirm: () => {} }));
  const trayRadio = closeHtml.match(/<input[^>]*value="tray"[^>]*>/);
  const exitRadio = closeHtml.match(/<input[^>]*value="exit"[^>]*>/);
  assert.ok(trayRadio && /\bchecked(?:="")?/.test(trayRadio[0]), "关闭确认弹窗重新打开时须默认回到托盘选项");
  assert.ok(exitRadio && !/\bchecked(?:="")?/.test(exitRadio[0]), "关闭确认弹窗重新打开时完全退出不得默认选中");
  assert.match(closeHtml, /<input type="checkbox"\/><span>记住我的选择/, "关闭确认弹窗重新打开时记住选择须重置为未勾选");

  // C-13 行为测试：LiveDebugTraces 点击「清空对话记录」实际弹出的确认框必须使用合法 warning + danger + defaultFocus=cancel
  const [{ LiveDebugTraces }, appDialog] = await Promise.all([
    ssrServer.ssrLoadModule("/src/components/voice-builtin/LiveDebugTraces.jsx"),
    ssrServer.ssrLoadModule("/src/appDialog.js"),
  ]);
  const traceStatus = {
    debug_traces: [
      {
        session_id: "s-1",
        device_id: "dev-1",
        turn: 1,
        at_ms: 1_790_000_001_000,
        heard: "你好",
        reply: "你好",
        spoken: "你好",
        audio_expected: true,
        outcome: "done",
      },
    ],
    registry_bindings: {},
    local: { settings: {}, models: [] },
  };
  const tracesTree = captureElementTree(LiveDebugTraces.type, { builtin: { status: traceStatus } });
  const clearTracesBtn = findElement(tracesTree, (el) => el.props?.id === "voice-debug-trace-clear");
  assert.ok(clearTracesBtn?.props?.onClick, "存在对话记录时须渲染清空按钮");
  const clearDialogs = [];
  const unsubClear = appDialog.subscribe((dlg) => {
    if (dlg) {
      clearDialogs.push(dlg);
      appDialog.resolveDialog(dlg.id, false);
    }
  });
  try {
    await clearTracesBtn.props.onClick();
    assert.equal(clearDialogs.length, 1);
    assert.equal(clearDialogs[0].kind, "confirm");
    assert.equal(clearDialogs[0].tone, "warning", "清空确认必须使用合法 warning tone");
    assert.equal(clearDialogs[0].danger, true, "清空确认必须标记 danger: true");
    assert.equal(clearDialogs[0].defaultFocus, "cancel", "危险清空确认默认焦点须在取消按钮");
  } finally {
    unsubClear();
    appDialog.resetDialogs();
  }

  // Round-1 行为测试：DrawMaterialCard 仅表面通用材料隐藏厚度选择框，常规材料显示厚度选择框
  const { DrawMaterialCard } = await ssrServer.ssrLoadModule("/src/components/draw/DrawMaterialCard.jsx");
  const drawMatBaseProps = {
    panel: "material",
    updateForm: () => {},
    drawMode: "vector",
    engraveRoute: "vector",
    setEngraveRoute: () => {},
    engraveRouteSaving: false,
    engraveRouteReadOnly: false,
    applyImageQualityPreset: () => {},
    materialLibrary: [
      { name: "阳极氧化铝", thicknesses: [], surface: true },
      { name: "椴木", thicknesses: [3, 5], surface: false },
    ],
    materialMode: "library",
    handleMaterialSelectChange: () => {},
    handleThicknessSelectChange: () => {},
    handleReturnToLibrary: () => {},
    materialRefreshBusy: false,
    refreshMaterialLibrary: () => {},
    selectedOnly: false,
    setSelectedOnly: () => {},
    selectionKey: "",
    fillSettings: {},
    updateFillSettings: () => {},
    materialApplied: true,
    materialLayer: null,
    saveFillToMaterial: () => {},
    hasRec: true,
    recPowerPct: 50,
    recFeedMpm: 1500,
    recPasses: 1,
    customParams: false,
    setCustomParams: () => {},
    customPower: 40,
    setCustomPower: () => {},
    customFeed: 1500,
    setCustomFeed: () => {},
    customPasses: 1,
  };
  const surfaceOnlyHtml = renderToStaticMarkup(
    React.createElement(DrawMaterialCard, {
      ...drawMatBaseProps,
      form: { material: "阳极氧化铝", thickness_mm: "", width_mm: "", height_mm: "", vector_style: "outline", image_mode: "dither" },
      materialSelectValue: "阳极氧化铝",
    }),
  );
  assert.match(surfaceOnlyHtml, /<button(?=[^>]*aria-pressed="true")[^>]*>(?:(?!<\/button>).)*阳极氧化铝(?:(?!<\/button>).)*只刻表面，不能切/, "仅表面通用条目的材料不给厚度可选");
  assert.doesNotMatch(surfaceOnlyHtml, /id="draw-thickness"/);

  const normalMatHtml = renderToStaticMarkup(
    React.createElement(DrawMaterialCard, {
      ...drawMatBaseProps,
      form: { material: "椴木", thickness_mm: "3", width_mm: "", height_mm: "", vector_style: "outline", image_mode: "dither" },
      materialSelectValue: "椴木",
    }),
  );
  const rowOf = (label) => (normalMatHtml.match(/<button[\s\S]*?<\/button>/g) || []).find((row) => row.includes(label));
  assert.match(rowOf("厚度 3 mm"), /aria-pressed="true"/, "有厚度档位的材料逐档列出，当前档打勾");
  assert.match(rowOf("厚度 5 mm"), /aria-pressed="false"/);

  // Round-1 行为测试：useWorkbenchAssets 过期序号到达时必须回收过期 blobUrl 并放弃提交（生成与派生两条路径均测）
  const { useWorkbenchAssets } = await ssrServer.ssrLoadModule("/src/components/workbench/useWorkbenchAssets.js");
  const raceLogs = [];
  const revokedUrls = [];
  let createdBlobSeq = 0;
  const origCreateObjectURL = URL.createObjectURL;
  const origRevokeObjectURL = URL.revokeObjectURL;
  const raceSessionStorage = createMemoryStorage();
  await withMockGlobals(
    {
      sessionStorage: raceSessionStorage,
      window: { location: { origin: "http://192.168.1.10:9666" }, dispatchEvent() {} },
    },
    async () => {
      authSession.storeAuthToken("race-token");
      URL.createObjectURL = () => `blob:http://127.0.0.1/preview-${++createdBlobSeq}`;
      URL.revokeObjectURL = (url) => {
        revokedUrls.push(url);
      };
      try {
        const assets = captureWorkbenchAssets(useWorkbenchAssets, (tag, msg, level) => raceLogs.push({ tag, msg, level }));

        const slowBlobFetch = createDeferred();
        await withMockGlobals(
          {
            fetch: async (url) => {
              if (String(url).includes("stale_1.png")) {
                await slowBlobFetch.promise;
              }
              return new Response(new Blob(["img"]), { status: 200 });
            },
          },
          async () => {
            const pStale = assets.hydrateGeneratedWorkflowAssets({
              workflow_id: "wf-stale",
              artifacts: { image_file: "stale_1.png", gcode_file: "stale_1.gcode", gcode_lines: 10 },
            });
            await assets.hydrateGeneratedWorkflowAssets({
              workflow_id: "wf-fresh",
              artifacts: { image_file: "fresh_2.png", gcode_file: "fresh_2.gcode", gcode_lines: 20, gcode_sha256: "12345678abcdef" },
            });
            slowBlobFetch.resolve();
            await pStale;
          },
        );
        assert.ok(revokedUrls.includes("blob:http://127.0.0.1/preview-2"), "过期序号的 blobUrl 必须立即 revoke 回收防泄漏");
        assert.ok(!revokedUrls.includes("blob:http://127.0.0.1/preview-1"), "当前生效的新预览 blobUrl 不得被误回收");
        assert.ok(raceLogs.every((entry) => !entry.msg.includes("wf-stale")), "过期序号的预览不得继续写回日志或状态");

        // 派生路径 hydrateDerivedWorkflowAssets 同样校验序号并回收过期 blobUrl
        const slowDerived = createDeferred();
        await withMockGlobals(
          {
            fetch: async (url) => {
              if (String(url).includes("derived_old.png")) {
                await slowDerived.promise;
              }
              return new Response(new Blob(["img"]), { status: 200 });
            },
          },
          async () => {
            const pOld = assets.hydrateDerivedWorkflowAssets(
              { workflow_id: "wf-der-old", artifacts: { image_file: "derived_old.png" } },
              "旧对位",
            );
            await assets.hydrateDerivedWorkflowAssets(
              { workflow_id: "wf-der-new", artifacts: { image_file: "derived_new.png" } },
              "新对位",
            );
            slowDerived.resolve();
            await pOld;
          },
        );
        assert.ok(raceLogs.every((entry) => !entry.msg.includes("wf-der-old")), "过期派生预览不得提交");
        assert.ok(revokedUrls.includes("blob:http://127.0.0.1/preview-4"), "过期派生预览的 blobUrl 必须回收");
        assert.ok(!revokedUrls.includes("blob:http://127.0.0.1/preview-3"), "最新派生预览的 blobUrl 不得被误回收");
      } finally {
        URL.createObjectURL = origCreateObjectURL;
        URL.revokeObjectURL = origRevokeObjectURL;
        authSession.clearAuthToken();
      }
    },
  );

  // 结构不变量：TwinPage 周期遥测轮询与 5 个语音卡的 useEffect 轮询防重入/防乱序守卫（依赖定时器与 visibilitychange 挂载周期）
  const twinSrc = readFileSync(path.join(srcRoot, "pages/TwinPage.jsx"), "utf8");
  assert.equal((twinSrc.match(/telemetryInFlightRef\.current = false;/g) || []).length >= 3, true);
  assert.match(twinSrc, /if \(telemetryInFlightRef\.current\)\s*\{\s*if \(!cancelled && !document\.hidden\)/);
  assert.match(
    twinSrc,
    /const committed = await loadWorkflowToolpath\(firstWithGcode\);\s*if \(committed && \(firstWithGcode\.status === "sending" \|\| firstWithGcode\.send_result\?\.running\)\) \{\s*setDriveMode\("job"\);\s*\}/,
    "TwinPage 仅在最近任务刀路通过序号守卫并成功提交时才切入 job 模式",
  );

  for (const rel of [
    "features/voice/useVoiceSettings.js",
    "features/voice/useApprovalHistory.js",
    "components/VoiceFirmwareCard.jsx",
    "components/VoiceWakeWordCard.jsx",
    "components/VoiceAgentCard.jsx",
    "components/VoiceHomeApprovalCard.jsx",
  ]) {
    const s = readFileSync(path.join(srcRoot, rel), "utf8");
    assert.match(s, /SeqRef\.current/, `${rel} 须有单调序号守卫防乱序覆盖`);
    assert.match(s, /InFlightRef\.current|inFlightRef\.current/, `${rel} 须有单飞守卫防慢轮询堆积`);
  }
});

test("P3：uploadRawFile 优先走 /api/upload/raw 二进制直传并仅在 404 时回退 /api/upload，工作台按需开启 defer_gcode", async () => {
  const { uploadRawFile } = await import("../src/api/client.js");
  await withMockGlobals(
    {
      window: { location: { origin: "http://127.0.0.1:8766" }, dispatchEvent() {} },
    },
    async () => {
      const calls = [];
      await withMockGlobals(
        {
          fetch: async (url, init) => {
            calls.push({ url: String(url), init });
            return new Response(
              JSON.stringify({ success: true, result: { file_path: "1_abc_photo.png", size: 4 } }),
              { status: 200, headers: { "Content-Type": "application/json" } },
            );
          },
        },
        async () => {
          const blob = new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])]);
          const okRes = await uploadRawFile(blob, "测试图.png");
          assert.equal(okRes.ok, true);
          assert.equal(calls.length, 1);
          assert.match(calls[0].url, /\/api\/upload\/raw$/);
          const sentHeaders = new Headers(calls[0].init.headers);
          assert.equal(sentHeaders.get("content-type"), "application/octet-stream");
          assert.equal(sentHeaders.get("x-upload-filename"), encodeURIComponent("测试图.png"));
        },
      );

      // 404 时平滑回退 /api/upload Base64
      const fallbackCalls = [];
      await withMockGlobals(
        {
          fetch: async (url, init) => {
            fallbackCalls.push({ url: String(url), init });
            if (String(url).endsWith("/api/upload/raw")) {
              return new Response(JSON.stringify({ success: false, result: "未找到路径" }), {
                status: 404,
                headers: { "Content-Type": "application/json" },
              });
            }
            return new Response(
              JSON.stringify({ success: true, result: { file_path: "fallback.png", size: 4 } }),
              { status: 200, headers: { "Content-Type": "application/json" } },
            );
          },
        },
        async () => {
          const blob = new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])]);
          const fbRes = await uploadRawFile(blob, "legacy.png");
          assert.equal(fbRes.ok, true);
          assert.equal(fallbackCalls.length, 2);
          assert.match(fallbackCalls[0].url, /\/api\/upload\/raw$/);
          assert.match(fallbackCalls[1].url, /\/api\/upload$/);
          const parsedFb = JSON.parse(fallbackCalls[1].init.body);
          assert.equal(parsedFb.filename, "legacy.png");
          assert.equal(typeof parsedFb.content_base64, "string");
        },
      );

      // purpose=draw 时附带 ?purpose=draw 且 404 时绝不回退到用户 /api/upload
      const drawCalls = [];
      await withMockGlobals(
        {
          fetch: async (url, init) => {
            drawCalls.push({ url: String(url), init });
            return new Response(JSON.stringify({ success: false, result: "未找到路径" }), {
              status: 404,
              headers: { "Content-Type": "application/json" },
            });
          },
        },
        async () => {
          const blob = new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])]);
          const drawRes = await uploadRawFile(blob, "draw-canvas.png", { purpose: "draw" });
          assert.equal(drawRes.status, 404);
          assert.equal(drawCalls.length, 1);
          assert.match(drawCalls[0].url, /\/api\/upload\/raw\?purpose=draw$/);
        },
      );
    },
  );

  // 1. 行为测试：useWorkbenchAssets 在 artifacts.gcode_materializing=true 时按后台落盘中提示，绝不误报“摘要不可用”
  const { useWorkbenchAssets } = await ssrServer.ssrLoadModule("/src/components/workbench/useWorkbenchAssets.js");
  const matLogs = [];
  const matAssets = captureWorkbenchAssets(
    useWorkbenchAssets,
    (tag, msg, level) => matLogs.push({ tag, msg, level }),
    { activeTool: "image" },
  );
  await matAssets.hydrateGeneratedWorkflowAssets({
    workflow_id: "wf-defer-1",
    artifacts: { gcode_file: "out/defer.gcode", gcode_lines: 1200, gcode_materializing: true },
  });
  assert.ok(matLogs.some((entry) => entry.tag === "PREVIEW" && entry.level === "ok" && entry.msg.includes("后台落盘中")));
  assert.ok(matLogs.every((entry) => !entry.msg.includes("摘要不可用")), "后台物化中分支不得误报摘要不可用");

  // 2. 行为测试：beginOwnedUpload 与 WorkbenchImageTool / WorkbenchGcodeTool 真实 onChange 上传（含切标签写回、新上传/移除作废、拥有者卸载拦截及异常分支）
  const seqUnit = { current: 0 };
  const mountedUnit = { current: true };
  const check1 = beginOwnedUpload(seqUnit, mountedUnit);
  assert.equal(check1(), true);
  const check2 = beginOwnedUpload(seqUnit, mountedUnit);
  assert.equal(check1(), false, "后续上传递增序号须作废旧上传");
  assert.equal(check2(), true);
  mountedUnit.current = false;
  assert.equal(check2(), false, "拥有者卸载后必须拒绝写回");

  const [
    { WorkbenchImageTool },
    { WorkbenchGcodeTool },
    appDialog,
  ] = await Promise.all([
    ssrServer.ssrLoadModule("/src/components/workbench/WorkbenchImageTool.jsx"),
    ssrServer.ssrLoadModule("/src/components/workbench/WorkbenchGcodeTool.jsx"),
    ssrServer.ssrLoadModule("/src/appDialog.js"),
  ]);

  const toolAlerts = [];
  const unsubToolAlerts = appDialog.subscribe((dlg) => {
    if (dlg) {
      toolAlerts.push(dlg);
      appDialog.resolveDialog(dlg.id, true);
    }
  });
  const origCreateObj = URL.createObjectURL;
  URL.createObjectURL = () => "blob:http://127.0.0.1/thumb-test";
  try {
    // 测试 WorkbenchImageTool 与 WorkbenchGcodeTool 的统一拥有者上传契约
    const toolSpecs = [
      {
        name: "WorkbenchImageTool",
        inputId: "wb-image-file-input",
        file: Object.assign(new Blob([new Uint8Array([1, 2, 3, 4])]), { name: "cat.png" }),
        buildTree: (ownerUploadSeqRef, ownerMountedRef, state) =>
          captureElementTree(WorkbenchImageTool, {
            addLog: (tag, msg, level) => state.logs.push({ tag, msg, level }),
            uploadedImagePath: "",
            setUploadedImagePath: (p) => state.paths.push(p),
            uploadedImageName: "",
            setUploadedImageName: (n) => state.names.push(n),
            uploadedImageThumb: "",
            setUploadedImageThumb: (t) => state.thumbs.push(t),
            imageEngravingMode: "raster",
            setImageEngravingMode: () => {},
            imageMode: "dither",
            setImageMode: () => {},
            imageExtras: {},
            setImageExtra: () => {},
            imageFields: [],
            applyImageQualityPreset: () => {},
            imageWidthMm: 50,
            setImageWidthMm: () => {},
            imageHeightMm: 50,
            setImageHeightMm: () => {},
            fillSettings: {},
            updateFillSettings: () => {},
            uploadSeqRef: ownerUploadSeqRef,
            ownerMountedRef,
          }),
      },
      {
        name: "WorkbenchGcodeTool",
        inputId: "wb-gcode-file-input",
        file: Object.assign(new Blob(["G21\nG0 X0 Y0\n"]), { name: "path.gcode" }),
        buildTree: (ownerUploadSeqRef, ownerMountedRef, state) =>
          captureElementTree(WorkbenchGcodeTool, {
            addLog: (tag, msg, level) => state.logs.push({ tag, msg, level }),
            uploadedGcodePath: "",
            setUploadedGcodePath: (p) => state.paths.push(p),
            uploadedGcodeName: "",
            setUploadedGcodeName: (n) => state.names.push(n),
            uploadSeqRef: ownerUploadSeqRef,
            ownerMountedRef,
          }),
      },
    ];

    for (const spec of toolSpecs) {
      // (a) 正常上传：使用拥有者序号与存活标志，即使工具子组件不再挂载仍正常写回拥有者状态
      const ownerSeq = { current: 10 };
      const ownerMounted = { current: true };
      const okState = { logs: [], paths: [], names: [], thumbs: [] };
      const tree = spec.buildTree(ownerSeq, ownerMounted, okState);
      const inputEl = findElement(tree, (el) => el.props?.id === spec.inputId);
      assert.ok(inputEl?.props?.onChange, `${spec.name} 须渲染文件输入 #${spec.inputId}`);

      const uploadGate = createDeferred();
      await withLocalFetch(
        async () => {
          await uploadGate.promise;
          return jsonResponse({ success: true, result: { file_path: `saved/${spec.file.name}` } });
        },
        async () => {
          const uploadPromise = inputEl.props.onChange({ target: { files: [spec.file], value: "x" } });
          assert.equal(ownerSeq.current, 11, `${spec.name} 须递增拥有者上传序号`);
          uploadGate.resolve();
          await uploadPromise;
        },
      );
      assert.deepEqual(okState.paths, [`saved/${spec.file.name}`], `${spec.name} 拥有者存活且序号匹配时写回路径`);

      // (b) 成功分支作废：在途期间序号被递增（例如点击移除或重选）时必须放弃写回
      const staleState = { logs: [], paths: [], names: [], thumbs: [] };
      const staleTree = spec.buildTree(ownerSeq, ownerMounted, staleState);
      const staleInput = findElement(staleTree, (el) => el.props?.id === spec.inputId);
      const staleGate = createDeferred();
      await withLocalFetch(
        async () => {
          await staleGate.promise;
          return jsonResponse({ success: true, result: { file_path: "stale/ignored" } });
        },
        async () => {
          const p = staleInput.props.onChange({ target: { files: [spec.file], value: "x" } });
          ownerSeq.current += 1;
          staleGate.resolve();
          await p;
        },
      );
      assert.deepEqual(staleState.paths, [], `${spec.name} 序号被作废后成功分支不得写回`);

      // (c) 真实 catch (err) 异常分支验证：先确认拥有者存活时正常弹错，再确认拥有者卸载后必须抑制弹窗与错误日志
      const liveErrGate = createDeferred();
      const unreadableFile = {
        name: spec.file.name,
        size: 16,
        arrayBuffer: async () => {
          await liveErrGate.promise;
          throw new Error("local read failed");
        },
      };
      const liveErrAlertsBefore = toolAlerts.length;
      const liveErrState = { logs: [], paths: [], names: [], thumbs: [] };
      const liveErrTree = spec.buildTree(ownerSeq, ownerMounted, liveErrState);
      const liveErrInput = findElement(liveErrTree, (el) => el.props?.id === spec.inputId);
      // 返回 404 促使 uploadRawFile 进入本地读文件回退路径，从而在 arrayBuffer() 抛错时命中组件真实 catch (err) 分支
      await withLocalFetch(async () => jsonResponse({ success: false, result: "not found" }, 404), async () => {
        const p = liveErrInput.props.onChange({ target: { files: [unreadableFile], value: "x" } });
        liveErrGate.resolve();
        await p;
      });
      assert.equal(toolAlerts.length, liveErrAlertsBefore + 1, `${spec.name} 拥有者存活且序号有效时 catch 分支须弹错`);
      assert.ok(liveErrState.logs.some((entry) => entry.level === "error"));

      const alertsBefore = toolAlerts.length;
      const errState = { logs: [], paths: [], names: [], thumbs: [] };
      const errTree = spec.buildTree(ownerSeq, ownerMounted, errState);
      const errInput = findElement(errTree, (el) => el.props?.id === spec.inputId);
      const errGate = createDeferred();
      const staleUnreadableFile = {
        name: spec.file.name,
        size: 16,
        arrayBuffer: async () => {
          await errGate.promise;
          throw new Error("local read failed after unmount");
        },
      };
      await withLocalFetch(async () => jsonResponse({ success: false, result: "not found" }, 404), async () => {
        const p = errInput.props.onChange({ target: { files: [staleUnreadableFile], value: "x" } });
        ownerMounted.current = false;
        errGate.resolve();
        await p;
      });
      assert.equal(toolAlerts.length, alertsBefore, `${spec.name} 拥有者卸载后 catch 异常分支不得弹窗`);
      assert.ok(errState.logs.every((entry) => entry.level !== "error"), `${spec.name} 拥有者卸载后 catch 异常分支不得记错误日志`);
    }
  } finally {
    URL.createObjectURL = origCreateObj;
    unsubToolAlerts();
    appDialog.resetDialogs();
  }

  // 结构不变量：useEngravePreview 的 defer_gcode 预览入参、useEngraveDraft thumb 回收 effect、useEngraveSend 发送前 ref 复核，WorkbenchImageTool 禁 revokeObjectURL，以及 DrawPage purpose:"draw" 调用点
  const previewSrc = readFileSync(path.join(srcRoot, "engrave/useEngravePreview.js"), "utf8");
  const draftSrc = readFileSync(path.join(srcRoot, "engrave/useEngraveDraft.js"), "utf8");
  const sendSrc = readFileSync(path.join(srcRoot, "engrave/useEngraveSend.js"), "utf8");
  assert.match(previewSrc, /defer_gcode:\s*true/, "工作台交互光栅预览可显式 opt-in 后台物化");
  assert.match(
    draftSrc,
    /URL\.revokeObjectURL\(url\);\s*\}\s*\};\s*\}, \[uploadedImageThumb\]\)/,
    "useEngraveDraft 应统一回收本地 blob: 缩略图，避免切换工具标签时被提前吊销",
  );
  assert.match(
    sendSrc,
    /previewStaleRef\?\.current[\s\S]{0,60}workflowRef\?\.current\?\.workflow_id !== expectedWorkflowId/,
    "useEngraveSend 等待后台物化期间必须用 ref 核对防过期覆盖与旧刀路发送",
  );
  const imgToolSrc = readFileSync(path.join(srcRoot, "components/workbench/WorkbenchImageTool.jsx"), "utf8");
  assert.doesNotMatch(imgToolSrc, /revokeObjectURL/, "WorkbenchImageTool 卸载时不得吊销由 HomePage 持有的缩略图 blob URL");
  const drawSrc = readPageSource("pages/DrawPage.jsx");
  const drawPreviewSrc = readFileSync(path.join(srcRoot, "features/draw/useDrawPreview.js"), "utf8");
  assert.match(drawSrc, /useDrawPreview\(/, "DrawPage 预览必须委托给 useDrawPreview");
  assert.match(drawPreviewSrc, /uploadRawFileFn\s*=\s*uploadRawFile/, "useDrawPreview 默认上传函数必须指向 uploadRawFile");
  assert.match(drawPreviewSrc, /uploadRawFileFn\(srcBlob,\s*filename,\s*\{\s*purpose:\s*"draw"\s*\}\)/, "画板大导图直传须携带 purpose: draw 避免顶替语音最近上传");
});

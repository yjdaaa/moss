import assert from "node:assert/strict";
import test from "node:test";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";
import { ssrLoadModule } from "./_viteSsr.mjs";

const [
  { useDrawForm },
  { useDrawPreview },
  { useDrawJob },
  { useDrawFraming },
  { useDrawAdoption },
  { useDrawAiGenerate },
] = await Promise.all([
  ssrLoadModule("/src/features/draw/useDrawForm.js"),
  ssrLoadModule("/src/features/draw/useDrawPreview.js"),
  ssrLoadModule("/src/features/draw/useDrawJob.js"),
  ssrLoadModule("/src/features/draw/useDrawFraming.js"),
  ssrLoadModule("/src/features/draw/useDrawAdoption.js"),
  ssrLoadModule("/src/features/draw/useDrawAiGenerate.js"),
]);

const {
  LAST_ACCEPTED_FINGERPRINT_KEY,
  setMovedMaterialAcknowledged,
} = await ssrLoadModule("/src/shared/job/repeatSendGuard.js");
const { TIME_CALIBRATION_CHANGED_EVENT } = await ssrLoadModule("/src/shared/materials/fillOptions.js");

const FP_A = "a".repeat(64);
const FP_B = "b".repeat(64);

function makeNetworkForm(overrides = {}) {
  return {
    material: "椴木",
    thickness_mm: "3",
    vector_style: "outline",
    width_mm: "",
    height_mm: "",
    image_strategy: "raster",
    image_mode: "auto",
    line_interval_scale: "1",
    connection_mode: "network",
    port: "",
    baudrate: "115200",
    network_host: "192.0.2.10",
    network_telnet_port: "23",
    ...overrides,
  };
}

function makePreviewResult(id = "draw-wf-1", overrides = {}) {
  return {
    success: true,
    result: {
      workflow_id: id,
      status: "preview_ready",
      next_actions: ["status", "cancel", "confirm_send"],
      speech: "预览已生成",
      draw_lab: {
        content_fingerprint: FP_A,
        job_summary: {
          can_send: true,
          material: "椴木",
          thickness_mm: 3,
          actual_width_mm: 60,
          actual_height_mm: 40,
        },
      },
      artifacts: {
        width_mm: 60,
        height_mm: 40,
        mode: "vector",
        actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
        time_estimate: {
          estimated_seconds: 95,
          raw_estimated_seconds: 80,
          calibration: { factor: 1.1875, samples: 3 },
        },
      },
      ...(overrides.result || {}),
    },
    ...overrides,
  };
}

function defaultFillSettings() {
  return {
    grouping: "all",
    angleDeg: 0,
    crossHatch: false,
    bidirectional: true,
    overscanAuto: true,
    overscanMm: 0,
    accelerationMmS2: "",
    scanOffsetMm: 0,
    scanOffsetTable: [],
    preferCorners: true,
    removeOverlaps: true,
    kerfMm: 0,
    tabMode: "off",
    tabCount: 2,
    tabSpacingMm: 50,
    tabWidthMm: 0.5,
    tabsSkipInner: true,
    leadInMm: 0,
    leadOutMm: 0,
    leadAngleDeg: 90,
    overcutMm: 0,
  };
}

function makeManualPollDriver() {
  const active = new Map();
  let seq = 0;
  const startJobPollingFn = (fetchFn, onResult) => {
    const id = ++seq;
    const entry = {
      id,
      stopped: false,
      async tick() {
        if (entry.stopped) return;
        const controller = new AbortController();
        const res = await fetchFn(controller.signal);
        if (!entry.stopped) onResult(res);
      },
      stop() {
        entry.stopped = true;
        active.delete(id);
      },
    };
    active.set(id, entry);
    return () => entry.stop();
  };
  return {
    startJobPollingFn,
    active,
    latest() {
      const vals = [...active.values()];
      return vals[vals.length - 1] || null;
    },
    byIndex(idx) {
      return [...active.values()][idx] || null;
    },
  };
}

test("useDrawPreview：过期判定、双序号分离（作废迟到响应仍复位 busy）、大图直传回退与校准时间清理", async () => {
  await withMockBrowser({}, async ({ win }) => {
    const statuses = [];
    const alerts = [];
    const previewSuccesses = [];
    const uploadCalls = [];
    const postCalls = [];
    let pendingResolve = null;
    let nextUploadResp = { ok: true, status: 200, data: { success: true, result: { file_path: "generated_assets/draw-up-1.png" } } };
    let nextBlobSize = 200 * 1024;
    let repeatState = { currentFingerprint: "", lastAcceptedFingerprint: "", movedMaterialAcknowledged: false };

    const baseProps = {
      form: makeNetworkForm(),
      drawMode: "vector",
      engraveRoute: "vector",
      effectiveVectorStyle: "outline",
      vectorRasterFallback: false,
      engraveLayerStyle: "outline",
      customParams: false,
      customPower: "40",
      customFeed: "1500",
      customPasses: "1",
      selectedOnly: false,
      selectionKey: "",
      sceneRev: "el-1:1:1",
      canvasElements: [{ id: "el-1", type: "rectangle", version: 1, versionNonce: 1 }],
      layersState: { image: { elementIds: [] }, engrave: { elementIds: [] }, cut: { elementIds: [] } },
      layersStateRef: { current: { image: { elementIds: [] }, engrave: { elementIds: [] }, cut: { elementIds: [] } } },
      layersMembership: { hasAssignedLayers: false, counts: { image: 0, engrave: 0, cut: 0 }, assignedElements: [], members: { image: [] } },
      hasAssignedLayers: false,
      layerRecs: {},
      airCapability: { supported: false },
      fillSettings: defaultFillSettings(),
      materialApplied: [],
      motionPayload: {},
      maxWidthMm: 200,
      maxHeightMm: 200,
      hasRec: true,
      recPowerPct: 42,
      recFeedMpm: 1800,
      recPasses: 1,
      recPixelSizeMm: 0.1,
      recParamSource: { kind: "machine", machine_name: "Bench-A" },
      materialLibrary: { power_scale: 1000 },
      excalidrawAPI: { getSceneElements: () => [{ id: "el-1", type: "rectangle", version: 1, versionNonce: 1 }] },
      exportScene: async () => ({
        blob: { size: nextBlobSize },
        scene: { elements: [{ id: "el-1", type: "rectangle", version: 1, versionNonce: 1 }] },
        activeElements: [{ id: "el-1", type: "rectangle", version: 1, versionNonce: 1 }],
        rasterBlob: null,
        rasterFrame: null,
      }),
      setStatus: (next) => {
        const prev = statuses[statuses.length - 1] || "";
        statuses.push(typeof next === "function" ? next(prev) : next);
      },
      setFramingNote: () => {},
      setJobStatusUnknown: () => {},
      setConfirmOpen: () => {},
      setRepeatSend: (updater) => {
        repeatState = typeof updater === "function" ? updater(repeatState) : updater;
      },
      onPreviewSuccess: (data) => previewSuccesses.push(data),
      uploadRawFileFn: async (blob, name, opts) => {
        uploadCalls.push({ size: blob.size, name, opts });
        return nextUploadResp;
      },
      blobToDataUrlFn: async () => "data:image/png;base64,FALLBACK",
      postJsonFn: (url, body) => {
        postCalls.push({ url, body });
        return new Promise((resolve) => {
          pendingResolve = resolve;
        });
      },
      showAlertFn: async (msg) => alerts.push(msg),
      showConfirmFn: async () => true,
    };

    const host = createHookHost((props) => useDrawPreview(props));
    try {
      // 1) 大于等于 128 KiB 走 raw 上传（purpose: "draw"）
      host.render(baseProps);
      const gen1 = host.current().generatePreview();
      await flushTick(15);
      assert.equal(host.current().busy, true);
      assert.equal(uploadCalls.length, 1);
      assert.deepEqual(uploadCalls[0].opts, { purpose: "draw" });
      assert.equal(postCalls.length, 1);
      assert.equal(postCalls[0].body.draft, true);
      assert.equal(postCalls[0].body.origin, "center");
      assert.equal(postCalls[0].body.image_file, "generated_assets/draw-up-1.png");
      assert.equal(postCalls[0].body.image_data_url, undefined);

      pendingResolve({ ok: true, status: 200, data: makePreviewResult("draw-wf-1") });
      await gen1;
      await flushTick(15);
      assert.equal(host.current().busy, false);
      assert.equal(host.current().workflowId, "draw-wf-1");
      assert.equal(host.current().previewStale, false);
      assert.equal(previewSuccesses.length, 1);
      assert.equal(repeatState.currentFingerprint, FP_A);

      // 2) 画布 / 材料 / 行程 / 实测来源任一变化立即判过期
      host.render({ ...baseProps, sceneRev: "el-1:2:9" });
      assert.equal(host.current().previewStale, true, "画布变动后预览必须立刻过期");
      host.render({ ...baseProps, form: { ...baseProps.form, origin: "lower_left" } });
      assert.equal(host.current().previewStale, true, "改起点立即过期");
      host.render({ ...baseProps, maxWidthMm: 300 });
      assert.equal(host.current().previewStale, true, "行程变动后预览必须立刻过期");
      host.render({ ...baseProps, recParamSource: { kind: "machine", machine_name: "Bench-B" } });
      assert.equal(host.current().previewStale, true, "机器实测参数来源变化后预览必须立刻过期");
      host.render(baseProps);
      assert.equal(host.current().previewStale, false);

      // 3) 直传失败时回退内联 Base64；在途期间外部递增 previewActionSeqRef（如采纳对位）时：
      //    迟到结果必须被丢弃不覆盖当前 workflowId，且 finally 仍按 previewBusySeqRef 把 busy 复位为 false
      nextUploadResp = { ok: false, status: 500, data: { success: false } };
      nextBlobSize = 150 * 1024;
      const gen2 = host.current().generatePreview();
      await flushTick(15);
      assert.equal(host.current().busy, true);
      assert.equal(postCalls.length, 2);
      assert.equal(postCalls[1].body.replace_draft_id, "draw-wf-1");
      assert.equal(postCalls[1].body.image_data_url, "data:image/png;base64,FALLBACK");
      // 模拟采纳对位/调参递增结果序号（绝不碰 previewBusySeqRef）
      host.current().previewActionSeqRef.current += 1;
      pendingResolve({ ok: true, status: 200, data: makePreviewResult("draw-wf-stale-late") });
      await gen2;
      await flushTick(15);
      assert.equal(host.current().workflowId, "draw-wf-1", "迟到的旧预览响应不得覆盖当前任务");
      assert.equal(host.current().busy, false, "结果序号被采纳动作递增后，busy 仍必须复位为 false");

      // 4) 时间校准变更事件清理结果里的校准时间标注
      win.dispatchEvent(new Event(TIME_CALIBRATION_CHANGED_EVENT));
      await flushTick(10);
      assert.equal(host.current().result?.result?.artifacts?.time_estimate?.calibration, undefined);
      assert.equal(alerts.length, 0);
    } finally {
      host.unmount();
    }
  });
});

test("useDrawJob：过期拦截、无回音转状态未知并带 record_id 作废、无法确认强制勾选、换新预览保活旧任务、空跑与确认期变设备拦截", async () => {
  await withMockBrowser({}, async ({ storage }) => {
    const statuses = [];
    const alerts = [];
    const confirms = [];
    const posts = [];
    let busyVal = false;
    let resultVal = makePreviewResult("wf-1");
    const pollDriver = makeManualPollDriver();
    const formRef = { current: makeNetworkForm() };
    const connectionStatusRef = {
      current: { connected: true, targetKey: "network:192.0.2.10:23" },
    };
    const workflowIdRef = { current: "wf-1" };
    const previewStaleRef = { current: false };
    const syncDrawStateToBackendRef = { current: () => {} };
    const localSessionAcceptedRef = { current: false };
    let nextConfirmResolve = null;
    let confirmAutoResult = true;
    let nextPostHandler = async () => ({ ok: true, status: 200, data: { success: true, result: { workflow_id: "wf-1", status: "sending" } } });

    const renderProps = (overrides = {}) => ({
      active: true,
      form: formRef.current,
      formRef,
      connectionStatus: connectionStatusRef.current,
      connectionStatusRef,
      activeJobs: [],
      dryRunStatus: { enabled: false },
      workflowId: workflowIdRef.current,
      workflowIdRef,
      result: resultVal,
      setResult: (next) => {
        resultVal = typeof next === "function" ? next(resultVal) : next;
      },
      previewStale: previewStaleRef.current,
      previewStaleRef,
      hostReady: true,
      summaryAllowsSend: true,
      setBusy: (v) => {
        busyVal = v;
      },
      setStatus: (v) => {
        statuses.push(typeof v === "function" ? v(statuses[statuses.length - 1] || "") : v);
      },
      setFramingNote: () => {},
      syncDrawStateToBackendRef,
      localSessionAcceptedRef,
      postJsonFn: async (url, body, opts) => {
        posts.push({ url, body });
        return nextPostHandler(url, body, opts);
      },
      showAlertFn: async (msg, opts) => {
        alerts.push({ msg, title: opts?.title });
      },
      showConfirmFn: (msg, opts) => {
        confirms.push({ msg, opts });
        if (confirmAutoResult === "pending") {
          return new Promise((resolve) => {
            nextConfirmResolve = resolve;
          });
        }
        return Promise.resolve(confirmAutoResult);
      },
      startJobPollingFn: pollDriver.startJobPollingFn,
      createLaunchIdFn: () => "launch-test-1",
      ...overrides,
    });

    const host = createHookHost((props) => useDrawJob(props));
    try {
      // 1) 过期预览：不能打开确认、不能 confirmSend、不能续刻
      previewStaleRef.current = true;
      host.render(renderProps({ previewStale: true }));
      host.current().openSendConfirmation();
      assert.equal(host.current().confirmOpen, false);
      await host.current().confirmSend(false);
      await host.current().resumeWorkflow();
      assert.equal(posts.length, 0, "过期预览严禁发出任何发送或续刻请求");
      assert.ok(alerts.some((a) => /过期/.test(a.title || "")));

      // 2) 空跑确认携带 require_dry_run: true；确认期间空跑关闭则拦截发送
      previewStaleRef.current = false;
      host.render(renderProps({ dryRunStatus: { enabled: true } }));
      host.current().openSendConfirmation();
      await flushTick(10);
      assert.equal(host.current().confirmOpen, true);
      // 模拟确认期间空跑关闭 -> 拦截发送
      host.render(renderProps({ dryRunStatus: { enabled: false } }));
      await host.current().confirmSend(false);
      await flushTick(10);
      assert.equal(posts.length, 0, "确认期间空跑关闭必须拦截发送");
      assert.equal(host.current().confirmOpen, false);
      assert.ok(alerts.some((a) => /空跑状态已变化/.test(a.title || "")));

      // 再次在空跑开启态打开确认并发送 -> 携带 require_dry_run: true 与 launch_id
      // 并且模拟 HTTP 0（发送没回音）：必须按状态未知保留在途、继续按启动编号查原任务并带 record_id 尝试作废
      host.render(renderProps({ dryRunStatus: { enabled: true } }));
      host.current().openSendConfirmation();
      await flushTick(10);
      nextPostHandler = async (url) => {
        if (url === "/api/workflow") {
          return { ok: false, status: 0, data: { success: false, result: "网络断开" } };
        }
        return { ok: true, status: 200, data: { success: true, result: {} } };
      };
      await host.current().confirmSend(false);
      await flushTick(15);
      assert.equal(posts.length, 1);
      assert.equal(posts[0].url, "/api/workflow");
      assert.equal(posts[0].body.action, "confirm_send");
      assert.equal(posts[0].body.require_dry_run, true, "空跑确认必须携带 require_dry_run: true");
      assert.equal(posts[0].body.launch_id, "launch-test-1");
      assert.equal(host.current().jobStatusUnknown, true, "HTTP 0 必须进入状态未知");
      assert.equal(host.current().inFlightJobsRef.current.has("wf-1"), true, "状态未知必须保留原任务在途跟踪");

      // 3) 轮询一次：状态查询查不到启动且作废接口返回 indeterminate（无法确认是否开始过）
      //    验证：void 请求携带 launch_id 与 record_id；收到 indeterminate 后必须停止轮询、记入 indeterminateWorkflowIds、
      //    并强制要求勾选“我已经换了料，或挪了位置”才能再次发送或续刻
      nextPostHandler = async (url, body) => {
        if (url === "/api/workflow" && body.action === "status") {
          return {
            ok: true,
            status: 200,
            data: {
              success: true,
              result: {
                workflow_id: "wf-1",
                status: "preview_ready",
                draw_lab: { content_fingerprint: FP_A },
                launch: { launch_id: "launch-test-1", state: "unknown" },
              },
            },
          };
        }
        if (url === "/api/launches/void") {
          return {
            ok: true,
            status: 200,
            data: {
              success: true,
              result: { launch_id: "launch-test-1", state: "indeterminate", reason: "设备记录无法确认是否已出光" },
            },
          };
        }
        return { ok: true, status: 200, data: { success: true, result: {} } };
      };
      const poll1 = pollDriver.latest();
      assert.ok(poll1, "HTTP 0 后必须启动轮询");
      await poll1.tick();
      await flushTick(15);

      const voidReq = posts.find((p) => p.url === "/api/launches/void");
      assert.ok(voidReq, "未确认启动时轮询必须尝试作废启动编号");
      assert.equal(voidReq.body.launch_id, "launch-test-1");
      assert.equal(voidReq.body.record_id, "wf-1", "作废请求必须带 record_id");
      assert.equal(poll1.stopped, true, "无法确认态收尾后必须停止轮询");
      assert.equal(host.current().inFlightJobsRef.current.has("wf-1"), false);
      assert.equal(host.current().indeterminateWorkflowIds.has("wf-1"), true, "必须记录进 indeterminateWorkflowIds");
      assert.equal(storage.getItem(LAST_ACCEPTED_FINGERPRINT_KEY), FP_A, "无法确认态应同步写入指纹防止绕过重刻检查");
      assert.ok(alerts.some((a) => /无法确认是否启动/.test(a.title || "")));

      // 未勾选“我已经换了料，或挪了位置”时直接 confirmSend 必须被拦截
      const postsBeforeBlocked = posts.length;
      await host.current().confirmSend(false);
      await flushTick(10);
      assert.equal(posts.length, postsBeforeBlocked, "无法确认态下未勾选移动材料必须拦截再次发送");
      assert.match(statuses[statuses.length - 1], /我已经换了料，或挪了位置/);

      // 无法确认态下触发 resumeWorkflow 时，必须向确认框传入 requireCheck（forceRepeat: true）
      const prevResultForIndet = resultVal;
      resultVal = {
        success: true,
        result: {
          workflow_id: "wf-1",
          status: "cancelled",
          send_result: {
            running: false,
            can_resume: true,
            resume_boundary_source: "device_hold_ln",
            resumable_from_line: 10,
            lines_sent: 12,
            total_lines: 100,
          },
        },
      };
      confirmAutoResult = false;
      const confirmsBeforeIndetResume = confirms.length;
      host.render(renderProps({ result: resultVal, dryRunStatus: { enabled: false } }));
      await host.current().resumeWorkflow();
      await flushTick(10);
      assert.equal(confirms.length, confirmsBeforeIndetResume + 1, "无法确认态续刻应弹出确认框");
      assert.match(String(confirms[confirms.length - 1].opts?.requireCheck || ""), /换了料|挪了位置/, "无法确认态续刻必须强制勾选移动材料");
      confirmAutoResult = true;
      resultVal = prevResultForIndet;
      host.render(renderProps({ result: resultVal, dryRunStatus: { enabled: false } }));

      // 勾选后再发，成功启动后应清除 indeterminateWorkflowIds，并进入在途跟踪
      host.current().setRepeatSend((cur) => setMovedMaterialAcknowledged(cur, true));
      await flushTick(10);
      host.render(renderProps({ dryRunStatus: { enabled: false } }));
      host.current().openSendConfirmation();
      await flushTick(10);
      nextPostHandler = async (url, body) => {
        if (url === "/api/workflow" && body.action === "confirm_send") {
          return {
            ok: true,
            status: 200,
            data: {
              success: true,
              result: {
                workflow_id: "wf-1",
                status: "sending",
                send_result: { running: true, lines_sent: 5, total_lines: 100, target: "192.0.2.10:23" },
              },
            },
          };
        }
        return {
          ok: true,
          status: 200,
          data: {
            success: true,
            result: {
              workflow_id: "wf-1",
              status: "completed",
              send_result: { running: false, lines_sent: 100, total_lines: 100 },
            },
          },
        };
      };
      await host.current().confirmSend(false);
      await flushTick(15);
      assert.equal(host.current().indeterminateWorkflowIds.has("wf-1"), false, "确认重发成功后应清除 indeterminateWorkflowIds");
      assert.equal(host.current().inFlightJobsRef.current.has("wf-1"), true);

      // 4) 换新预览 wf-2 后，旧在刻任务 wf-1 必须仍留在 inFlightJobsRef 中持续跟踪到终态，且不覆盖新预览的 result
      const oldPoll = pollDriver.latest();
      workflowIdRef.current = "wf-2";
      const newPreviewResult = makePreviewResult("wf-2", {
        result: { ...makePreviewResult("wf-2").result, draw_lab: { ...makePreviewResult("wf-2").result.draw_lab, content_fingerprint: FP_B } },
      });
      resultVal = newPreviewResult;
      host.render(renderProps({ workflowId: "wf-2", result: newPreviewResult }));
      await flushTick(10);
      assert.equal(host.current().inFlightJobsRef.current.has("wf-1"), true, "换新预览后旧任务仍须保留在途跟踪");
      assert.equal(oldPoll.stopped, false, "换新预览后旧任务轮询不得提前终止");
      // 推进旧任务到终态 completed
      await oldPoll.tick();
      await flushTick(15);
      assert.equal(oldPoll.stopped, true, "旧任务到达终态后应停止轮询");
      assert.equal(host.current().inFlightJobsRef.current.has("wf-1"), false, "旧任务终态后从在途表摘除");
      assert.equal(resultVal.result.workflow_id, "wf-2", "后台旧任务终态更新绝不能覆盖新预览展示");

      // 5) 断点续雕：确认等待期间换设备或画布过期就作废拦截，0 次 resume 请求
      workflowIdRef.current = "wf-resume";
      resultVal = {
        success: true,
        result: {
          workflow_id: "wf-resume",
          status: "cancelled",
          send_result: {
            running: false,
            can_resume: true,
            resume_boundary_source: "device_hold_ln",
            resumable_from_line: 20,
            lines_sent: 25,
            total_lines: 100,
            stopped_by_estop: false,
          },
        },
      };
      host.render(renderProps({ workflowId: "wf-resume", result: resultVal, dryRunStatus: { enabled: true } }));

      // 5a) 确认框挂起期间画布变动（previewStaleRef 变 true）-> 确认后必须作废
      confirmAutoResult = "pending";
      const postsBeforeResume = posts.length;
      const resumeRun1 = host.current().resumeWorkflow();
      await flushTick(10);
      previewStaleRef.current = true;
      nextConfirmResolve(true);
      await resumeRun1;
      await flushTick(10);
      assert.equal(posts.length, postsBeforeResume, "续刻确认等待期间画布/参数变动必须作废拦截");

      // 5b) 确认框挂起期间切换目标设备 -> 确认后必须作废
      previewStaleRef.current = false;
      host.render(renderProps({ workflowId: "wf-resume", result: resultVal, dryRunStatus: { enabled: true } }));
      const resumeRun2 = host.current().resumeWorkflow();
      await flushTick(10);
      formRef.current = makeNetworkForm({ network_host: "192.0.2.99" });
      connectionStatusRef.current = { connected: true, targetKey: "network:192.0.2.99:23" };
      nextConfirmResolve(true);
      await resumeRun2;
      await flushTick(10);
      assert.equal(posts.length, postsBeforeResume, "续刻确认等待期间更换目标设备必须作废拦截");
      assert.ok(alerts.some((a) => /目标设备已变更/.test(a.title || "")));

      // 5c) 正常空跑续刻携带 require_dry_run: true
      confirmAutoResult = true;
      nextPostHandler = async () => ({
        ok: true,
        status: 200,
        data: { success: true, result: { workflow_id: "wf-resume", status: "sending", send_result: { running: true, lines_sent: 21, total_lines: 100 } } },
      });
      host.render(renderProps({ workflowId: "wf-resume", result: resultVal, dryRunStatus: { enabled: true } }));
      await host.current().resumeWorkflow();
      await flushTick(10);
      const resumeReq = posts.find((p) => p.body?.action === "resume");
      assert.ok(resumeReq, "续刻确认通过后应发出 resume 请求");
      assert.equal(resumeReq.body.require_dry_run, true, "空跑续刻必须带 require_dry_run: true");

      // 6) 离开画板（active=false）作废发送确认框并清掉移动材料勾选
      host.current().setConfirmOpen(true);
      host.current().setRepeatSend((cur) => setMovedMaterialAcknowledged(cur, true));
      await flushTick(10);
      host.render(renderProps({ active: false }));
      await flushTick(10);
      assert.equal(host.current().confirmOpen, false, "离开画板必须收起发送确认框");
      assert.equal(host.current().repeatSend.movedMaterialAcknowledged, false, "离开画板必须作废重复刻勾选");

      // 7) 409 preview_machine_mismatch 保留原预览不覆盖 result 并弹警告
      workflowIdRef.current = "wf-mm";
      const originalMmResult = makePreviewResult("wf-mm");
      originalMmResult.result.draw_lab.content_fingerprint = FP_B;
      resultVal = originalMmResult;
      host.render(renderProps({ active: true, workflowId: "wf-mm", result: originalMmResult }));
      host.current().setRepeatSend({ currentFingerprint: FP_B, lastAcceptedFingerprint: FP_A, movedMaterialAcknowledged: false });
      await flushTick(10);
      nextPostHandler = async () => ({
        ok: false,
        status: 409,
        data: {
          success: false,
          detail: { error_code: "preview_machine_mismatch", message: "当前设备不是预览时的机器" },
        },
      });
      await host.current().confirmSend(false);
      await flushTick(10);
      assert.equal(resultVal, originalMmResult, "409 preview_machine_mismatch 必须保留原预览不覆盖 result");
      assert.ok(alerts.some((a) => /机器/.test(a.msg || "") || /机器/.test(a.title || "")));

      // 8) 取消任务先经确认，点取消不发请求，确认后才发 cancel
      confirmAutoResult = false;
      const postsBeforeCancel = posts.length;
      await host.current().cancelWorkflow();
      assert.equal(posts.length, postsBeforeCancel, "取消任务未确认不得发 cancel 请求");
      confirmAutoResult = true;
      nextPostHandler = async () => ({ ok: true, status: 200, data: { success: true, result: { workflow_id: "wf-mm", status: "cancelled" } } });
      await host.current().cancelWorkflow();
      assert.equal(posts[posts.length - 1].body.action, "cancel");

      // 9) 严格模式 202 待审批：先只跟踪不标已开始，状态切 sending 后自动接管进度；作废确认未启动时释放跟踪
      workflowIdRef.current = "wf-approval";
      const approvalRes = makePreviewResult("wf-approval", {
        result: { ...makePreviewResult("wf-approval").result, draw_lab: { ...makePreviewResult("wf-approval").result.draw_lab, content_fingerprint: "c".repeat(64) } },
      });
      resultVal = approvalRes;
      host.render(renderProps({ active: true, workflowId: "wf-approval", result: approvalRes }));
      host.current().setRepeatSend({ currentFingerprint: "c".repeat(64), lastAcceptedFingerprint: FP_A, movedMaterialAcknowledged: false });
      await flushTick(10);
      nextPostHandler = async (url, body) => {
        if (url === "/api/workflow" && body.action === "confirm_send") {
          return {
            ok: true,
            status: 202,
            data: { success: true, result: { approval_required: true, approval_id: "appr-1", expires_at: Math.floor(Date.now() / 1000) + 120 } },
          };
        }
        return {
          ok: true,
          status: 200,
          data: {
            success: true,
            result: {
              workflow_id: "wf-approval",
              launch: { state: "started", launch_id: "launch-test-1", send_result: { running: true, lines_sent: 30, total_lines: 100 } },
              status: "sending",
              send_result: { running: true, lines_sent: 30, total_lines: 100 },
            },
          },
        };
      };
      await host.current().confirmSend(false);
      await flushTick(15);
      assert.equal(host.current().inFlightJobsRef.current.has("wf-approval"), true, "202 待审批应登记在途等待");
      assert.match(statuses[statuses.length - 1], /审批/);
      const approvalPoll = pollDriver.latest();
      await approvalPoll.tick();
      await flushTick(15);
      assert.match(statuses[statuses.length - 1], /30 \/ 100/, "审批批准进入 sending 后应自动接管进度展示");

      // 10) 通道不一致时 openSendConfirmation 与 confirmSend 均拦截（0 请求）
      const postsBeforeMismatch = posts.length;
      connectionStatusRef.current = { connected: true, targetKey: "network:192.0.2.200:23", label: "192.0.2.200:23" };
      workflowIdRef.current = "wf-mismatch";
      resultVal = makePreviewResult("wf-mismatch", {
        result: { ...makePreviewResult("wf-mismatch").result, draw_lab: { ...makePreviewResult("wf-mismatch").result.draw_lab, content_fingerprint: "d".repeat(64) } },
      });
      host.render(renderProps({ active: true, workflowId: "wf-mismatch", result: resultVal, connectionStatus: connectionStatusRef.current }));
      host.current().setRepeatSend({ currentFingerprint: "d".repeat(64), lastAcceptedFingerprint: FP_A, movedMaterialAcknowledged: false });
      await flushTick(10);
      host.current().openSendConfirmation();
      assert.equal(host.current().confirmOpen, false, "通道不一致时禁止打开确认框");
      await host.current().confirmSend(false);
      assert.equal(posts.length, postsBeforeMismatch, "通道不一致时禁止发送");

      // 11) launchVoidConfirmed（明确未启动作废）：停止轮询、释放跟踪、不进 indeterminateWorkflowIds
      connectionStatusRef.current = { connected: true, targetKey: "network:192.0.2.99:23" };
      host.render(renderProps({ active: true, workflowId: "wf-mismatch", result: resultVal, connectionStatus: connectionStatusRef.current }));
      nextPostHandler = async (url, body) => {
        if (url === "/api/workflow" && body.action === "confirm_send") {
          return { ok: false, status: 0, data: { success: false, result: "超时" } };
        }
        if (url === "/api/workflow" && body.action === "status") {
          return {
            ok: true,
            status: 200,
            data: { success: true, result: { workflow_id: "wf-mismatch", status: "preview_ready", launch: { launch_id: "launch-test-1", state: "unknown" } } },
          };
        }
        if (url === "/api/launches/void") {
          return { ok: true, status: 200, data: { success: true, result: { launch_id: "launch-test-1", state: "voided" } } };
        }
        return { ok: true, status: 200, data: { success: true, result: {} } };
      };
      await host.current().confirmSend(false);
      await flushTick(10);
      const voidPoll = pollDriver.latest();
      await voidPoll.tick();
      await flushTick(15);
      assert.equal(voidPoll.stopped, true);
      assert.equal(host.current().inFlightJobsRef.current.has("wf-mismatch"), false);
      assert.equal(host.current().indeterminateWorkflowIds.has("wf-mismatch"), false, "明确作废未启动不得加入 indeterminateWorkflowIds");
      assert.ok(alerts.some((a) => /没有发出去/.test(a.title || "")));
      void busyVal;
    } finally {
      host.unmount();
    }
  });
});

test("useDrawJob：回包丢失、等审批、直接成功都登记点开刻时那份图案；用户在画下一件时也不登记成新图；终态与轮询同一份", async () => {
  const FP_NEXT = "9".repeat(64);
  for (const mode of ["lost", "restarted", "approval", "direct", "rejected"]) {
    await withMockBrowser({}, async ({ storage }) => {
      const pollDriver = makeManualPollDriver();
      const form = makeNetworkForm();
      const formRef = { current: form };
      const connectionStatusRef = { current: { connected: true, targetKey: "network:192.0.2.10:23" } };
      const workflowIdRef = { current: "wf-x" };
      const synced = [];
      let resultVal = { success: true, result: { workflow_id: "wf-x", status: "preview_ready", updated_at: 1, draw_lab: { content_fingerprint: FP_A } } };
      let statusRecord = null;
      const send = {
        lost: { ok: false, status: 0, data: null },
        // 重启前发出的同一请求又到了一次：后端拒绝，但第一次可能已经刻过，必须按启动编号核实
        restarted: { ok: false, status: 409, data: { success: false, result: "MOSS 重启过", detail: { error_code: "launch_before_restart" } } },
        approval: { ok: true, status: 202, data: { success: true, result: { status: "approval_required", approval_id: "apr-1", expires_at: Date.now() / 1000 + 60 } } },
        direct: { ok: true, status: 200, data: { success: true, result: { workflow_id: "wf-x", status: "sending", send_result: { success: true, running: true, target: "192.0.2.10:23" } } } },
      }[mode === "rejected" ? "approval" : mode];
      const host = createHookHost(() => useDrawJob({
        active: true,
        form,
        formRef,
        connectionStatus: connectionStatusRef.current,
        connectionStatusRef,
        dryRunStatus: { enabled: false },
        workflowId: workflowIdRef.current,
        workflowIdRef,
        result: resultVal,
        setResult: (next) => { resultVal = typeof next === "function" ? next(resultVal) : next; },
        previewStale: false,
        previewStaleRef: { current: false },
        hostReady: true,
        summaryAllowsSend: true,
        setBusy: () => {},
        setStatus: () => {},
        setFramingNote: () => {},
        syncDrawStateToBackendRef: { current: (patch) => synced.push(patch) },
        localSessionAcceptedRef: { current: false },
        postJsonFn: async (_url, body) => (body.action === "confirm_send" ? send : { ok: true, status: 200, data: { success: true, result: statusRecord } }),
        showAlertFn: async () => {},
        startJobPollingFn: pollDriver.startJobPollingFn,
        createLaunchIdFn: () => "launch-x",
      }));
      try {
        host.render({});
        host.current().setRepeatSend({ currentFingerprint: FP_A, lastAcceptedFingerprint: "", movedMaterialAcknowledged: false });
        host.current().openSendConfirmation();
        await flushTick(5);
        await host.current().confirmSend(false);
        await flushTick(5);
        assert.equal(storage.getItem(LAST_ACCEPTED_FINGERPRINT_KEY) || "", mode === "direct" ? FP_A : "", `${mode}：没确认开刻前不登记`);

        if (mode === "rejected") {
          statusRecord = { ...resultVal.result, status: "preview_ready", launch: { launch_id: "launch-x", state: "rejected" } };
          await pollDriver.latest().tick();
          assert.equal(host.current().inFlightJobsRef.current.has("wf-x"), false);
          assert.equal(storage.getItem(LAST_ACCEPTED_FINGERPRINT_KEY), null);
          return;
        }
        // 用户已经在画下一件
        workflowIdRef.current = "wf-next";
        resultVal = { success: true, result: { workflow_id: "wf-next", status: "preview_ready", draw_lab: { content_fingerprint: FP_NEXT } } };
        host.current().setRepeatSend((current) => ({ ...current, currentFingerprint: FP_NEXT }));
        host.render({});
        statusRecord = {
          workflow_id: "wf-x",
          status: "completed",
          updated_at: 9,
          launch: { launch_id: "launch-x", state: "finished", terminal_status: "completed", send_result: { success: true, lines_sent: 5, total_lines: 5 } },
        };
        await pollDriver.latest().tick();
        await flushTick(5);
        assert.equal(storage.getItem(LAST_ACCEPTED_FINGERPRINT_KEY), FP_A, `${mode}：登记原来那份`);
        assert.equal(host.current().repeatSend.lastAcceptedFingerprint, FP_A, mode);
        assert.equal(host.current().repeatSend.currentFingerprint, FP_NEXT, mode);
        assert.deepEqual(synced, [{ last_accepted_fingerprint: FP_A }], `${mode}：只登记一次并存回后端`);
        assert.equal(resultVal.result.workflow_id, "wf-next", `${mode}：不改下一件的显示`);
      } finally {
        host.unmount();
      }
    });
  }
});

test("【安全】useDrawJob：说不准的任务重新开刻成功后，接着刻不得要求换料或挪位置", async () => {
  for (const mode of ["direct", "lost", "approval"]) {
    await withMockBrowser({}, async () => {
      const id = `wf-reburn-${mode}`;
      const pollDriver = makeManualPollDriver();
      const form = makeNetworkForm();
      const connectionStatusRef = { current: { connected: true, targetKey: "network:192.0.2.10:23" } };
      const confirms = [];
      let resultVal = makePreviewResult(id);
      const ok = (result, status = 200) => ({ ok: true, status, data: { success: true, result } });
      let sendReply = { ok: false, status: 0, data: null };
      let launch = { state: "indeterminate" };
      const host = createHookHost(() => useDrawJob({
        active: true,
        form,
        formRef: { current: form },
        connectionStatus: connectionStatusRef.current,
        connectionStatusRef,
        dryRunStatus: { enabled: false },
        workflowId: id,
        workflowIdRef: { current: id },
        result: resultVal,
        setResult: (next) => { resultVal = typeof next === "function" ? next(resultVal) : next; },
        previewStale: false,
        previewStaleRef: { current: false },
        hostReady: true,
        summaryAllowsSend: true,
        setBusy: () => {},
        setStatus: () => {},
        setFramingNote: () => {},
        syncDrawStateToBackendRef: { current: () => {} },
        localSessionAcceptedRef: { current: false },
        postJsonFn: async (_url, body) => (body.action === "confirm_send" ? sendReply : ok({ workflow_id: id, status: "cancelled", launch })),
        showAlertFn: async () => {},
        showConfirmFn: async (_msg, opts) => { confirms.push(opts); return false; },
        startJobPollingFn: pollDriver.startJobPollingFn,
        createLaunchIdFn: () => `launch-${mode}-${sendReply.status}`,
      }));
      const send = async () => {
        host.current().openSendConfirmation();
        await flushTick(5);
        await host.current().confirmSend(false);
        await pollDriver.latest().tick();
        await flushTick(5);
        host.render({});
      };
      try {
        host.render({});
        await send();
        assert.equal(host.current().indeterminateWorkflowIds.has(id), true);
        host.current().setRepeatSend((cur) => setMovedMaterialAcknowledged(cur, true));
        host.render({});
        sendReply = {
          direct: ok({ workflow_id: id, status: "sending", send_result: { success: true, running: true, target: "192.0.2.10:23" } }),
          lost: { ok: false, status: 0, data: null },
          approval: ok({ status: "approval_required", approval_id: "apr-1", expires_at: Date.now() / 1000 + 60 }, 202),
        }[mode];
        launch = {
          state: "finished",
          terminal_status: "cancelled",
          send_result: {
            can_resume: true, resume_boundary_source: "device_hold_ln", resumable_from_line: 20,
            lines_sent: 25, lines_completed: 20, total_lines: 100,
          },
        };
        await send();
        assert.equal(host.current().indeterminateWorkflowIds.has(id), false, `${mode}：确认开刻后清掉说不准`);
        await host.current().resumeWorkflow();
        assert.equal(confirms.length, 1, `${mode}：应弹出接着刻确认框`);
        assert.equal(confirms[0].requireCheck || null, null, `${mode}：接着刻必须保持原位`);
      } finally {
        host.unmount();
      }
    });
  }
});

test("pollDisplayData：启动编号已确认结束时，展示状态与停止轮询用同一份，不再显示发送中", async () => {
  const { applyJobPoll, pollDisplayData } = await ssrLoadModule("/src/shared/job/approvalJobMonitor.js");
  const { isDrawJobActive } = await ssrLoadModule("/src/components/draw/DrawSendCard.jsx");
  const data = {
    success: true,
    result: {
      workflow_id: "wf-1",
      status: "sending",
      send_result: { running: true, lines_sent: 4, total_lines: 5 },
      launch: { launch_id: "L", state: "finished", terminal_status: "completed", send_result: { success: true, lines_sent: 5, total_lines: 5 } },
    },
  };
  const state = applyJobPoll({ id: "wf-1", kind: "workflow", status: "sending", launchConfirmedStarted: true }, "wf-1", "workflow", { ok: true, data });
  assert.equal(state.status, "completed");
  const shown = pollDisplayData(data, state);
  assert.equal(shown.result.status, "completed");
  assert.equal(shown.result.send_result.lines_sent, 5);
  assert.equal(isDrawJobActive({ result: shown, workflowId: "wf-1" }), false, "不能一边说刻完了一边挡住下一件");

  // 那次的终态拿不到：不借用后一次的“刻完了”，把原因说清楚
  const later = applyJobPoll(
    { id: "wf-1", kind: "workflow", status: "sending", awaitingLaunch: true },
    "wf-1",
    "workflow",
    { ok: true, data: { success: true, result: { status: "completed", send_result: { lines_sent: 5, total_lines: 5 }, launch: { state: "finished", terminal_status: null, send_result: null, error: "已经查不到了", error_code: "launch_terminal_unavailable" } } } },
  );
  assert.equal(later.status, "failed");
  assert.equal(later.launchError, "已经查不到了");
  assert.equal(later.launchConfirmedStarted, true);
});

test("useDrawFraming：过期拦截、固定不出光先确认、确认期换画布/任务/设备均作废、切换任务清空提示", async () => {
  await withMockBrowser({}, async () => {
    const statuses = [];
    const alerts = [];
    const posts = [];
    let busyVal = false;
    let confirmResolve = null;
    let confirmMode = "pending";

    const formRef = { current: makeNetworkForm() };
    const workflowIdRef = { current: "wf-f1" };
    const previewStaleRef = { current: false };
    let blockUnavailable = false;

    const makeProps = (overrides = {}) => ({
      form: formRef.current,
      formRef,
      busy: busyVal,
      setBusy: (v) => {
        busyVal = v;
      },
      workflowId: workflowIdRef.current,
      workflowIdRef,
      result: makePreviewResult(workflowIdRef.current),
      previewStale: previewStaleRef.current,
      previewStaleRef,
      hostReady: true,
      framingShape: "box",
      blockIfDrawDeviceUnavailable: () => blockUnavailable,
      setStatus: (s) => statuses.push(s),
      postJsonFn: async (url, body) => {
        posts.push({ url, body });
        return { ok: true, status: 200, data: { success: true, result: { framed: true } } };
      },
      showAlertFn: async (msg, opts) => alerts.push({ msg, title: opts?.title }),
      showConfirmFn: () => {
        if (confirmMode === "pending") {
          return new Promise((resolve) => {
            confirmResolve = resolve;
          });
        }
        return Promise.resolve(confirmMode);
      },
      ...overrides,
    });

    const host = createHookHost((props) => useDrawFraming(props));
    try {
      // 1) 过期预览禁止走边框
      previewStaleRef.current = true;
      host.render(makeProps({ previewStale: true }));
      await host.current().runFraming();
      assert.equal(posts.length, 0);
      assert.match(statuses[statuses.length - 1], /重新生成预览后再走边框/);

      // 2) 确认等待期间画布变过期 -> 作废拦截
      previewStaleRef.current = false;
      host.render(makeProps({ previewStale: false }));
      const run1 = host.current().runFraming();
      await flushTick(10);
      previewStaleRef.current = true;
      confirmResolve(true);
      await run1;
      assert.equal(posts.length, 0, "确认等待期间预览变过期必须拦截走边框");

      // 3) 确认等待期间换任务 workflowId -> 作废拦截
      previewStaleRef.current = false;
      host.render(makeProps({ previewStale: false }));
      const run2 = host.current().runFraming();
      await flushTick(10);
      workflowIdRef.current = "wf-f2";
      confirmResolve(true);
      await run2;
      assert.equal(posts.length, 0, "确认等待期间任务切换必须拦截走边框");

      // 4) 确认等待期间换目标设备 -> 作废拦截并告警
      workflowIdRef.current = "wf-f1";
      host.render(makeProps());
      const run3 = host.current().runFraming();
      await flushTick(10);
      formRef.current = makeNetworkForm({ network_host: "192.0.2.88" });
      confirmResolve(true);
      await run3;
      assert.equal(posts.length, 0, "确认等待期间换设备必须拦截走边框");
      assert.ok(alerts.some((a) => /目标设备已变更/.test(a.title || "")));

      // 5) 正常确认后下发，固定 power: 0 且 relative_to_head: true，切换 workflowId 后清空 framingNote
      confirmMode = true;
      host.render(makeProps());
      await host.current().runFraming();
      await flushTick(10);
      assert.equal(posts.length, 1);
      assert.equal(posts[0].url, "/api/device/framing");
      assert.equal(posts[0].body.power, 0, "走边框必须固定不出光");
      assert.equal(posts[0].body.relative_to_head, true, "画板走边框必须以当前激光头为起点");
      assert.match(host.current().framingNote, /已完成/);

      workflowIdRef.current = "wf-f-next";
      host.render(makeProps({ workflowId: "wf-f-next" }));
      await flushTick(10);
      assert.equal(host.current().framingNote, "", "切换任务后应清空上一次走边框提示");
      blockUnavailable = true;
      await host.current().runFraming();
      assert.equal(posts.length, 1, "设备不可用时拦截走边框");
    } finally {
      host.unmount();
    }
  });
});

test("useDrawForm / useDrawAdoption / useDrawAiGenerate 核心安全与状态契约", async () => {
  await withMockBrowser({}, async ({ storage }) => {
    // 0) useDrawForm：连接字段写回全局连接存储；普通表单项记录 dirtyFormKeysRef，自定义参数与 selectedOnly 正确切换
    const formHost = createHookHost(() => useDrawForm());
    try {
      formHost.render({});
      await flushTick(15);
      formHost.current().updateForm("network_host", "192.0.2.55");
      formHost.current().updateForm("material", "亚克力");
      formHost.current().setCustomParams(true);
      formHost.current().setCustomPower("66");
      formHost.current().setSelectedOnly(true);
      await flushTick(15);
      assert.equal(formHost.current().form.network_host, "192.0.2.55", "连接字段更新后应反映到 form");
      assert.equal(storage.getItem("laser-forge-host"), "192.0.2.55", "连接字段必须写回全局 useDeviceConnection 存储");
      assert.equal(formHost.current().form.material, "亚克力");
      assert.equal(formHost.current().dirtyFormKeysRef.current.has("material"), true, "手动修改材料必须标记 dirtyFormKeysRef");
      assert.equal(formHost.current().dirtyFormKeysRef.current.has("custom_params"), true);
      assert.equal(formHost.current().dirtyFormKeysRef.current.has("selected_only"), true);
      assert.equal(formHost.current().customParams, true);
      assert.equal(formHost.current().customPower, "66");
      assert.equal(formHost.current().selectedOnly, true);
    } finally {
      formHost.unmount();
    }

    // 1) useDrawAdoption：采纳反馈递增 previewActionSeqRef、回填自定义参数；过期时拒绝采纳
    const seqRef = { current: 2 };
    let adoptedWfId = "wf-1";
    let customPowerVal = "40";
    const adoptAlerts = [];
    const adoptHost = createHookHost((props) => useDrawAdoption(props));
    adoptHost.render({
      workflowId: "wf-1",
      result: makePreviewResult("wf-1"),
      previewSnap: { sceneRev: "r1", formSig: "sig-1" },
      previewStale: false,
      hasAssignedLayers: false,
      previewActionSeqRef: seqRef,
      buildDrawFormSig: (fb) => `sig:${fb.customPower}`,
      setJobStatusUnknown: () => {},
      setWorkflowId: (id) => {
        adoptedWfId = id;
      },
      setResult: () => {},
      setPreviewSnap: () => {},
      setConfirmOpen: () => {},
      setRepeatSend: () => {},
      setCustomParams: () => {},
      setCustomPower: (v) => {
        customPowerVal = v;
      },
      setCustomFeed: () => {},
      setCustomPasses: () => {},
      setStatus: () => {},
      showAlertFn: async (m) => adoptAlerts.push(m),
    });
    adoptHost.current().adoptFeedbackWorkflow({
      workflow_id: "wf-fb-2",
      regenerated_from: "wf-1",
      artifacts: { actual_params: { laser_max_power: 650, power_scale: 1000, feed_rate: 1200, passes: 2 } },
      draw_lab: { content_fingerprint: FP_B },
    });
    assert.equal(seqRef.current, 3, "采纳反馈必须递增 previewActionSeqRef 作废进行中预览");
    assert.equal(adoptedWfId, "wf-fb-2");
    assert.equal(customPowerVal, "65");
    // 过期预览拒绝采纳
    adoptHost.render({
      workflowId: "wf-1",
      result: makePreviewResult("wf-1"),
      previewSnap: { sceneRev: "r1", formSig: "sig-1" },
      previewStale: true,
      hasAssignedLayers: false,
      previewActionSeqRef: seqRef,
      buildDrawFormSig: (fb) => `sig:${fb.customPower}`,
      setJobStatusUnknown: () => {},
      setWorkflowId: (id) => {
        adoptedWfId = id;
      },
      setResult: () => {},
      setPreviewSnap: () => {},
      setConfirmOpen: () => {},
      setRepeatSend: () => {},
      setCustomParams: () => {},
      setCustomPower: () => {},
      setCustomFeed: () => {},
      setCustomPasses: () => {},
      setStatus: () => {},
      showAlertFn: async (m) => adoptAlerts.push(m),
    });
    adoptHost.current().adoptFeedbackWorkflow({
      workflow_id: "wf-fb-stale",
      regenerated_from: "wf-1",
    });
    assert.equal(adoptedWfId, "wf-fb-2", "预览过期时不得采纳反馈任务");
    assert.equal(adoptAlerts.length, 1);
    adoptHost.unmount();

    // 2) useDrawAiGenerate：未配置不发请求；卸载时取消进行中的云端生图请求
    const cancelledIds = [];
    let aborted = false;
    const genCalls = [];
    let aiSettings = {
      can_edit: true,
      draw_image: { binding_mode: "unbound", readiness: "unconfigured" },
      draw_edit: { binding_mode: "unbound", readiness: "unconfigured" },
      draw_text: { binding_mode: "unbound", readiness: "unconfigured" },
    };
    const aiHost = createHookHost((props) =>
      useDrawAiGenerate({
        open: props.open,
        workArea: { width_mm: 200, height_mm: 200 },
        rasterPxPerMm: 10,
        onPlace: async () => "ok",
        getJsonFn: async () => ({ ok: true, status: 200, data: { success: true, result: aiSettings } }),
        postJsonFn: (url, body, opts) => {
          genCalls.push({ url, body });
          opts?.signal?.addEventListener?.("abort", () => {
            aborted = true;
          });
          return new Promise(() => {});
        },
        cancelDrawAiRequestFn: async (reqId) => {
          cancelledIds.push(reqId);
        },
      }),
    );
    aiHost.render({ open: true });
    await flushTick(15);
    aiHost.current().setPrompt("一只猫");
    await flushTick(10);
    await aiHost.current().generate();
    assert.equal(genCalls.length, 0, "未配置模型时一次生图请求都不发");

    aiSettings = {
      can_edit: true,
      draw_image: { binding_mode: "registry_ref", readiness: "ready", provider_name: "百炼", model: "qwen-image" },
      draw_edit: { binding_mode: "registry_ref", readiness: "ready", provider_name: "百炼", model: "qwen-image" },
      draw_text: { binding_mode: "unbound", readiness: "unconfigured" },
    };
    await aiHost.current().loadStatus();
    await flushTick(10);
    void aiHost.current().generate();
    await flushTick(15);
    assert.equal(genCalls.length, 1);
    assert.equal(aiHost.current().running, true);
    aiHost.unmount();
    assert.equal(aborted, true, "卸载时必须中止本地生图请求");
    assert.equal(cancelledIds.length, 1, "卸载时必须通知后端取消进行中的云端生图请求");
  });
});

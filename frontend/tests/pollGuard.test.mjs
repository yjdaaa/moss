import test from "node:test";
import assert from "node:assert/strict";
import { getViteSsrServer } from "./_viteSsr.mjs";
import { createPollRunner } from "../src/shared/lib/pollGuard.js";

test("轮询守卫：请求未返回时跳过节拍，不叠加并发请求", async () => {
  let inFlight = 0;
  let maxInFlight = 0;
  let calls = 0;
  const releases = [];
  const tick = createPollRunner(async () => {
    calls += 1;
    inFlight += 1;
    maxInFlight = Math.max(maxInFlight, inFlight);
    await new Promise((resolve) => releases.push(resolve));
    inFlight -= 1;
  });
  const first = tick();
  assert.equal(await tick(), false);
  assert.equal(await tick(), false);
  assert.equal(calls, 1);
  releases.shift()();
  assert.equal(await first, true);
  const second = tick();
  releases.shift()();
  await second;
  assert.equal(calls, 2);
  assert.equal(maxInFlight, 1);
});

test("轮询守卫：invalidate 之后返回的旧响应被识别为过期；任务抛错也会释放占用", async () => {
  const applied = [];
  let release;
  const tick = createPollRunner(async (isCurrent) => {
    const value = await new Promise((resolve) => { release = resolve; });
    if (isCurrent()) applied.push(value);
  });
  const pending = tick();
  tick.invalidate();
  release("stale");
  await pending;
  assert.deepEqual(applied, []);
  const fresh = tick();
  release("fresh");
  await fresh;
  assert.deepEqual(applied, ["fresh"]);

  const failing = createPollRunner(async () => { throw new Error("boom"); });
  assert.equal(await failing(), true);
  assert.equal(failing.isPending(), false);
});

test("ApprovalCenter / AiPreviewCenter 签名门控轮询：sig 为 null 照常拉取、空闲且未变跳过、变化或退回 null 立即拉取", async () => {
  const server = await getViteSsrServer();

  const flushAsync = async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
    await new Promise((resolve) => setTimeout(resolve, 0));
  };

    const { startApprovalCenterPolling } = await server.ssrLoadModule(
      "/src/components/ApprovalCenter.jsx",
    );
    const { startAiPreviewCenterPolling } = await server.ssrLoadModule(
      "/src/components/AiPreviewCenter.jsx",
    );
    const { JOB_WAKEUP_EVENT, postJson } = await server.ssrLoadModule(
      "/src/api/client.js",
    );

    // ---------- 1. ApprovalCenter 轮询矩阵 ----------
    let approvalCalls = 0;
    let serverApprovals = [];
    let currentPending = [];
    let hasActiveJob = false;
    let approvalIntervalTick = null;

    const approvalHandle = startApprovalCenterPolling({
      initialSig: null,
      isIdle: () => currentPending.length === 0 && !hasActiveJob,
      applyResult: (result) => {
        currentPending = Array.isArray(result.approvals) ? result.approvals : [];
      },
      getJsonFn: async (url) => {
        assert.equal(url, "/v1/approvals?status=pending");
        approvalCalls += 1;
        return { ok: true, data: { success: true, result: { approvals: serverApprovals } } };
      },
      setIntervalFn: (fn) => {
        approvalIntervalTick = fn;
        return 1;
      },
      clearIntervalFn: () => {},
      doc: { hidden: false, addEventListener() {}, removeEventListener() {} },
    });
    await flushAsync();
    assert.equal(approvalCalls, 1, "首次挂载立即拉取 1 次");

    // 1a) sig 为 null（尚未拿到首包或后端查询出错）时，每个定时器节拍照常拉取
    approvalIntervalTick();
    await flushAsync();
    approvalIntervalTick();
    await flushAsync();
    assert.equal(approvalCalls, 3, "sig 为 null 时不跳过任何节拍");

    // 1b) 收到空闲空串签名 ""：首次从 null 变为 "" 同步一次，随后空闲节拍全部跳过
    await approvalHandle.poller.updateSig("");
    await flushAsync();
    assert.equal(approvalCalls, 4);
    approvalIntervalTick();
    await flushAsync();
    approvalIntervalTick();
    await flushAsync();
    assert.equal(approvalCalls, 4, "sig 未变且无待批/无活动任务时跳过轮询");

    // 1c) 新审批到达，sig 变为 "apr_1"：不等定时器立即拉取；非空闲期间即便 sig 未变也继续轮询刷新倒计时
    serverApprovals = [{ approval_id: "apr_1", status: "pending" }];
    await approvalHandle.poller.updateSig("apr_1");
    await flushAsync();
    assert.equal(approvalCalls, 5, "sig 变化立即触发拉取");
    assert.equal(currentPending.length, 1);
    approvalIntervalTick();
    await flushAsync();
    assert.equal(approvalCalls, 6, "存在待批准条目时非空闲，节拍继续拉取");

    // 清空回到空闲 "" 后再次跳过；随后模拟后端查询报错返回 null，立即唤醒并恢复每轮拉取
    serverApprovals = [];
    await approvalHandle.poller.updateSig("");
    await flushAsync();
    assert.equal(approvalCalls, 7);
    assert.equal(currentPending.length, 0);
    approvalIntervalTick();
    await flushAsync();
    assert.equal(approvalCalls, 7, "再次回到空闲且 sig 未变时跳过");

    await approvalHandle.poller.updateSig(null);
    await flushAsync();
    assert.equal(approvalCalls, 8, "后端查询报错退回 null 时立即唤醒拉取一次");
    approvalIntervalTick();
    await flushAsync();
    assert.equal(approvalCalls, 9, "退回 null 后后续节拍保持每轮照常拉取");
    approvalHandle.stop();

    // ---------- 2. AiPreviewCenter 轮询矩阵 ----------
    let previewCalls = 0;
    const nowSec = Math.floor(Date.now() / 1000);
    let serverWorkflows = [];
    let previewPending = [];
    const watched = new Map();
    let previewIntervalTick = null;

    const previewHandle = startAiPreviewCenterPolling({
      initialSig: null,
      since: nowSec - 60,
      dismissed: new Set(),
      watched,
      getExternalTargets: () => [],
      getHasActiveJob: () => false,
      getPendingLen: () => previewPending.length,
      onStartWatchedJob: () => {},
      onPendingList: (list) => {
        previewPending = list;
      },
      postJsonFn: async (url, body) => {
        assert.equal(url, "/api/workflow");
        assert.equal(body.action, "recent");
        previewCalls += 1;
        return { ok: true, data: { success: true, result: { workflows: serverWorkflows } } };
      },
      getJsonFn: async () => ({ ok: true, data: { success: true, result: { approvals: [] } } }),
      setIntervalFn: (fn) => {
        previewIntervalTick = fn;
        return 2;
      },
      clearIntervalFn: () => {},
      doc: { hidden: false, addEventListener() {}, removeEventListener() {} },
    });
    await flushAsync();
    assert.equal(previewCalls, 1, "AI 预览窗挂载立即拉取 1 次");

    // 2a) sig 为 null 时照常拉取
    previewIntervalTick();
    await flushAsync();
    assert.equal(previewCalls, 2, "aiPreviewSig 为 null 时每轮照常拉取");

    // 2b) 空闲且 sig 为 "" 未变时跳过
    await previewHandle.poller.updateSig("");
    await flushAsync();
    assert.equal(previewCalls, 3);
    previewIntervalTick();
    await flushAsync();
    previewIntervalTick();
    await flushAsync();
    assert.equal(previewCalls, 3, "aiPreviewSig 未变且空闲时跳过轮询");

    // 2c) 新 AI 预览到达，sig 变化立即拉取
    serverWorkflows = [
      {
        workflow_id: "wf-voice-1",
        status: "preview_ready",
        origin: "voice",
        created_at: nowSec,
      },
    ];
    await previewHandle.poller.updateSig("wf-voice-1:preview_ready");
    await flushAsync();
    assert.equal(previewCalls, 4, "aiPreviewSig 变化时立即拉取");
    assert.equal(previewPending.length, 1);
    assert.equal(watched.has("wf-voice-1"), true);

    // 预览取消清空后恢复跳过，再遇后端报错 null 恢复照常拉取
    serverWorkflows = [];
    watched.clear();
    await previewHandle.poller.updateSig("");
    await flushAsync();
    assert.equal(previewCalls, 5);
    assert.equal(previewPending.length, 0);
    previewIntervalTick();
    await flushAsync();
    assert.equal(previewCalls, 5);
    await previewHandle.poller.updateSig(null);
    await flushAsync();
    previewIntervalTick();
    await flushAsync();
    assert.equal(previewCalls, 7, "aiPreviewSig 退回 null 后立即唤醒并持续每轮拉取");
    previewHandle.stop();

    // ---------- 3. postJson 任务发起唤醒事件 moss:job-wakeup（发起瞬间 + 结束无论成功或报错均派发） ----------
    const prevFetch = globalThis.fetch;
    const prevWin = globalThis.window;
    let wakeEvents = 0;
    const target = new EventTarget();
    target.addEventListener(JOB_WAKEUP_EVENT, () => {
      wakeEvents += 1;
    });
    globalThis.window = {
      location: { origin: "http://127.0.0.1:9666" },
      dispatchEvent: (ev) => target.dispatchEvent(ev),
    };
    let gateResolve = null;
    let nextStatus = 200;
    globalThis.fetch = async () => {
      if (gateResolve) {
        await new Promise((resolve) => {
          gateResolve = resolve;
        });
      }
      return new Response(JSON.stringify({ success: nextStatus === 200, result: {} }), {
        status: nextStatus,
        headers: { "Content-Type": "application/json" },
      });
    };
    try {
      await postJson("/api/workflow", { action: "recent" });
      await postJson("/api/workflow", { action: "preview", workflow_id: "wf-1" });
      await postJson("/api/safe-action", { action: "status" });
      await postJson("/api/material-lab/preview", { material_name: "椴木" });
      assert.equal(wakeEvents, 0, "只读查询与预览不派发任务唤醒事件");

      // 阻塞式走边框：请求尚未返回时就必须先派发一次唤醒，返回后再派发一次
      gateResolve = () => {};
      const inflight = postJson("/api/device/framing", { confirmed: true });
      assert.equal(wakeEvents, 1, "阻塞式短作业在请求发出瞬间立即唤醒进度浮层");
      gateResolve();
      gateResolve = null;
      await inflight;
      assert.equal(wakeEvents, 2, "请求返回后再补一次唤醒同步终态");

      // 走边框/安全动作中途 502 失败转入待确认停稳（uncertain_jobs）时，结束同样必须唤醒
      nextStatus = 502;
      await postJson("/api/safe-action", { action: "home", confirmed: true });
      assert.equal(wakeEvents, 4, "请求失败返回非 2xx 时同样在开始与结束唤醒以捕获待确认停稳记录");
      nextStatus = 200;

      await postJson("/api/workflow", { action: "confirm_send", workflow_id: "wf-1", confirmed: true });
      await postJson("/api/material-lab/send", { calibration_id: "cal-1", confirmed: true });
      await postJson("/v1/approvals/apr-123/approve", { confirmed: true });
      await postJson("/api/jobs/acknowledge-stop", { job_id: "job-1" });
      assert.equal(wakeEvents, 12, "完整发送、材料矩阵发送、严格模式批准与确认停稳均派发开始与结束唤醒");
    } finally {
      globalThis.fetch = prevFetch;
      globalThis.window = prevWin;
    }
});

test("轮询守卫：request() 遇到在途请求不跳过，等它结束后只补拉一次；invalidate 取消补拉", async () => {
  const releases = [];
  const tick = createPollRunner(() => new Promise((resolve) => releases.push(resolve)));
  const first = tick();
  const a = tick.request();
  const b = tick.request();
  assert.equal(await tick(), false, "定时节拍仍然跳过");
  assert.equal(releases.length, 1, "旧请求没结束前不并发");
  releases[0]();
  await first;
  assert.equal(releases.length, 2, "旧请求一结束立即补拉");
  releases[1]();
  assert.deepEqual(await Promise.all([a, b]), [true, true]);
  assert.equal(releases.length, 2, "多次 request 合并成一次");

  const idle = tick.request();
  assert.equal(releases.length, 3, "空闲时立即请求");
  const cancelled = tick.request();
  tick.invalidate();
  releases[2]();
  await idle;
  assert.equal(await cancelled, false);
  assert.equal(releases.length, 3, "卸载后不再补拉");
});

import test from "node:test";
import assert from "node:assert/strict";
import { applyJobPoll, markStopRequested, jobSafetyNotice, startJobPolling } from "../src/approvalJobMonitor.js";
const job = () => ({ id:"wf1", kind:"workflow", status:"sending", progress:{sent:1,total:10,target:""} });
test("poll failures preserve job and progress; a later successful reply recovers", () => {
  let state=job();
  for(let i=0;i<7;i++) state=applyJobPoll(state,"wf1","workflow",{ok:false});
  assert.equal(state.status,"sending"); assert.equal(state.pollFailures,7);
  assert.deepEqual(state.progress,job().progress); assert.match(jobSafetyNotice(state),/状态未知/);
  state=applyJobPoll(state,"wf1","workflow",{ok:true,data:{success:true,result:{status:"sending",send_result:{lines_sent:4,total_lines:10,warnings:["固件未报告行程且软限位未开启，越界不会被拦截"]}}}});
  assert.equal(state.connectionLost,false); assert.equal(state.pollFailures,0); assert.equal(state.progress.sent,4);
  assert.match(jobSafetyNotice(state),/软限位未开启/);
});
test("successful HTTP without a real status remains unknown", () => {
  const state=applyJobPoll(job(),"wf1","workflow",{ok:true,data:{success:true,result:{}}});
  assert.equal(state.status,"sending"); assert.equal(state.connectionLost,true);
});
test("stop acknowledgement is not a terminal state and stale replies cannot replace a new job", () => {
  const state=markStopRequested(job(),"wf1");
  assert.equal(state.status,"sending"); assert.match(jobSafetyNotice(state),/尚未确认/);
  assert.equal(applyJobPoll(state,"old","workflow",{ok:false}),state);
  assert.equal(markStopRequested(state,"old"),state);
  const done=applyJobPoll(state,"wf1","workflow",{ok:true,data:{success:true,result:{status:"completed"}}});
  assert.equal(done.status,"completed");
});
test("poller bounds timeout, does not overlap requests, and ignores replies after cleanup", async () => {
  let resolve, calls=0, delivered=0, signal;
  const stop=startJobPolling((s)=>{calls++; signal=s; return new Promise(r=>{resolve=r;});},()=>delivered++,{intervalMs:5,timeoutMs:200});
  await new Promise(r=>setTimeout(r,35)); assert.equal(calls,1);
  stop(); assert.equal(signal.aborted,true); resolve({ok:true});
  await new Promise(r=>setTimeout(r,15)); assert.equal(delivered,0); assert.equal(calls,1);
  let timeoutDelivered; const got=new Promise(r=>timeoutDelivered=r);
  const cancel=startJobPolling(()=>new Promise(()=>{}),r=>timeoutDelivered(r),{intervalMs:100,timeoutMs:15});
  assert.equal((await got).ok,false); cancel();
});

test("后端连续明确回答未启动（preview_ready / prepared）满次数且过观察窗口才结清，查询失败归零仍按结果未知", async () => {
  const { NOT_STARTED_CONFIRM_COUNT, NOT_STARTED_MIN_ELAPSED_MS } = await import("../src/approvalJobMonitor.js");
  assert.ok(NOT_STARTED_CONFIRM_COUNT >= 3, "至少连续 3 次明确未启动才结清");
  assert.ok(NOT_STARTED_MIN_ELAPSED_MS >= 5000, "观察窗口必须覆盖请求在途与建连耗时");

  // 1. workflow preview_ready：未满 3 次或未过观察窗口绝不结清
  let wf = { id: "wf-ns", kind: "workflow", status: "sending", progress: null, startedAt: 1000 };
  const previewReady = { ok: true, data: { success: true, result: { status: "preview_ready" } } };
  wf = applyJobPoll(wf, "wf-ns", "workflow", previewReady, { now: 2000 });
  assert.equal(wf.notStartedCount, 1);
  assert.equal(wf.notStartedConfirmed, false);
  assert.equal(wf.status, "sending", "第 1 次未启动不得提前放行");

  wf = applyJobPoll(wf, "wf-ns", "workflow", previewReady, { now: 3000 });
  wf = applyJobPoll(wf, "wf-ns", "workflow", previewReady, { now: 4000 });
  assert.equal(wf.notStartedCount, 3);
  assert.equal(wf.notStartedConfirmed, false, "距发出不足最小观察窗口不得放行");
  assert.equal(wf.status, "sending");

  // 中间夹一次查不到/超时：必须回退为结果未知并清零连续计数
  wf = applyJobPoll(wf, "wf-ns", "workflow", { ok: false }, { now: 10000 });
  assert.equal(wf.connectionLost, true);
  assert.equal(wf.notStartedCount, 0, "查询失败必须清零未启动连续计数");
  assert.equal(wf.notStartedConfirmed, false);

  // 再次连续 3 次明确返回 preview_ready 且已过窗口 -> 确认未启动
  wf = applyJobPoll(wf, "wf-ns", "workflow", previewReady, { now: 11000 });
  wf = applyJobPoll(wf, "wf-ns", "workflow", previewReady, { now: 12000 });
  assert.equal(wf.notStartedConfirmed, false, "归零后必须重新满 3 次");
  wf = applyJobPoll(wf, "wf-ns", "workflow", previewReady, { now: 13000 });
  assert.equal(wf.notStartedConfirmed, true, "连续 3 次且超过观察窗口应确认未启动");
  assert.equal(wf.status, "preview_ready");

  // 2. calibration prepared 同理
  let cal = { id: "cal-ns", kind: "calibration", status: "sending", progress: null, startedAt: 1000 };
  const prepared = { ok: true, data: { success: true, result: { status: "prepared" } } };
  cal = applyJobPoll(cal, "cal-ns", "calibration", prepared, { now: 10000 });
  cal = applyJobPoll(cal, "cal-ns", "calibration", prepared, { now: 11000 });
  assert.equal(cal.notStartedConfirmed, false);
  cal = applyJobPoll(cal, "cal-ns", "calibration", prepared, { now: 12000 });
  assert.equal(cal.notStartedConfirmed, true);
  assert.equal(cal.status, "prepared");
});

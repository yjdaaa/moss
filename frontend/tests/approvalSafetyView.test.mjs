import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { applyJobPoll, jobSafetyNotice } from "../src/shared/job/approvalJobMonitor.js";

test("actual overlay keeps emergency control when polling fails or a backend terminal state is shown", async () => {
  const { SendOverlay } = await ssrLoadModule("/src/app/SendOverlay.jsx");
  let job = { id:"wf1", kind:"workflow", status:"sending", progress:null };
  for(let i=0;i<7;i++) job=applyJobPoll(job,"wf1","workflow",{ok:false});
  const view = (state) => renderToStaticMarkup(React.createElement(SendOverlay, {
    visible:true, status:state.status, unknown: Boolean(state.connectionLost), onCancel:()=>{}, onClose:()=>{}, onEmergencyStop:()=>{}, keepEmergencyStop:true, safetyNotice:jobSafetyNotice(state),
  }));
  const unknown = view(job);
  assert.match(unknown,/id="send-estop"/); assert.match(unknown,/状态未知/);
  assert.doesNotMatch(unknown,/发送失败/);
  assert.doesNotMatch(unknown,/role="progressbar"/, "状态未知时不得渲染进度条");
  assert.match(view({...job,status:"failed",connectionLost:false}),/id="send-estop"/);
  const recovered=applyJobPoll(job,"wf1","workflow",{ok:true,data:{success:true,result:{status:"sending"}}});
  const recoveredView = view(recovered);
  assert.match(recoveredView,/id="send-estop"/); assert.doesNotMatch(recoveredView,/状态未知/);
  assert.match(recoveredView,/role="progressbar"/, "恢复已知发送态后重新显示进度条");
});

import { useEffect, useRef } from "react";
import { postJson } from "../../api/client.js";
import { clearEstopPending, showEstopResult } from "../../ui/appDialog.js";
import { announceEstopPressed, beginEstopRun, currentEstopRun, onEstopPressed } from "./estopBus.js";
import { ESTOP_SEND_TIMEOUT_MS, estopTargetKey, startupEstopCandidate } from "./globalEstop.js";

/** 急停写出请求：只走 `/api/safe-action`，带时限，挂起时不会一直等。 */
export function sendEstopRequest(path, body) {
  return postJson(path, body, { timeoutMs: ESTOP_SEND_TIMEOUT_MS });
}

/** 急停发出后这么久还没有结果，就先提示用实体急停，不让人干等到请求超时。 */
const ESTOP_NOTICE_DELAY_MS = 500;

let unanswered = 0;
let noticeTimer = null;

/** 跑完一次急停；迟迟没有结果先提示，全部跑完就撤掉提示。 */
export async function trackEstop(flow) {
  unanswered += 1;
  if (unanswered === 1) {
    noticeTimer = setTimeout(() => {
      void showEstopResult("急停请求还没有收到回音，不能确认机器已停。如设备仍在运动或出光，请立即使用实体急停。", {
        run: currentEstopRun(),
        pending: true,
        title: "急停未确认",
        tone: "error",
      });
    }, ESTOP_NOTICE_DELAY_MS);
  }
  try {
    return await flow();
  } finally {
    unanswered -= 1;
    if (unanswered === 0) {
      clearTimeout(noticeTimer);
      clearEstopPending();
    }
  }
}

/** 再次按下急停时，上一次还没跑完：明说还不能确认已停。 */
export function warnIfEstopUnanswered() {
  if (unanswered === 0) return;
  void showEstopResult("上一次急停请求还没有返回，不能确认机器已停。如设备仍在运动或出光，请立即使用实体急停。", {
    run: currentEstopRun(),
    pending: true,
    title: "急停未确认",
    tone: "error",
  });
}

/** 急停按下时放弃本弹窗里还没发出去的操作；`handler` 只收起界面，不发任何请求。 */
export function useEstopAbandon(handler) {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => onEstopPressed(() => latest.current?.()), []);
}

/**
 * 按下急停：顶栏和各页面的急停按钮都调它。立刻发一次请求，停哪几台由后端决定，按一次发一次，不查任务也不等连接。
 * 逐台结果由这里弹出：没停住的各弹一条，已写出的合成一条。`job`（`{ id, target }`）只停这一个任务。
 * @returns {Promise<{ sent: boolean, message: string }>}
 */
export async function pressEstop({ job = null, sendStop = sendEstopRequest, show = showEstopResult } = {}) {
  announceEstopPressed();
  warnIfEstopUnanswered();
  const run = beginEstopRun();
  const candidate = job ? null : startupEstopCandidate();
  const response = await trackEstop(() => sendStop("/api/safe-action", {
    action: "emergency_stop",
    confirmed: true,
    ...(job ? { job_id: job.id } : {}),
    ...(candidate ? { startup_candidate: candidate } : {}),
  }));
  const sent = Boolean(response?.ok && response?.data?.success);
  const message = typeof response?.data?.result === "string" && response.data.result
    ? response.data.result
    : sent ? "急停 0x18 已写出" : "急停没有发出去";
  const machines = response?.data?.targets?.length
    ? response.data.targets
    : [{ target: job?.target || "", sent, message }];
  for (const machine of machines.filter((item) => !item.sent)) {
    void show(`${machine.message}。请立即使用实体急停，并检查设备连接。`, {
      run, title: "急停未确认", tone: "error", target: estopTargetKey(machine.target),
    });
  }
  const stopped = machines.filter((item) => item.sent);
  if (stopped.length > 0) {
    void show(
      `${stopped.map((item) => item.message).join("\n")}。停止尚未确认，请现场检查机床状态；必要时按实体急停。`,
      { run, title: "已发送急停", tone: "warning", target: stopped.map((item) => estopTargetKey(item.target)) },
    );
  }
  return { sent, message };
}

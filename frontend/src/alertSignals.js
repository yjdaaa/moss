// 全局提示的“只有前端知道”的信号（融合技术书 r89）：
// 用户自己点了停止 / 重启语音服务、后台准备（本机声音克隆、本地模型下载、推送）是这次会话里谁发起的。
// 由 voiceApi.js 在调用前后记下，提示逻辑据此区分“用户主动停”与“意外停”，并在后台准备开始时唤醒监视。
// 只存几个计数和时间，不存任何内容；没有 import，纯模块级状态，方便单测。

const state = { userStopSeq: 0, lifecycleAt: 0 };
const listeners = new Set();

function emit(event) {
  for (const listener of [...listeners]) {
    try {
      listener(event);
    } catch {
      // 监听者出错不影响其他监听者与语音调用本身
    }
  }
}

/** 用户点了“停止内置语音服务”：之后服务不在运行是预期内的，不提示。 */
export function markVoiceUserStop(now = Date.now()) {
  state.userStopSeq += 1;
  state.lifecycleAt = now;
  emit({ type: "voice" });
}

/** 用户启动、重启或保存了会让内置语音服务重启的设置：一小段时间内服务暂时不在运行不算意外。 */
export function markVoiceLifecycle(now = Date.now()) {
  state.lifecycleAt = now;
}

export function readVoiceSignals() {
  return { userStopSeq: state.userStopSeq, lifecycleAt: state.lifecycleAt };
}

/**
 * 后台准备相关事件：
 * - `{ type: "watch", what: "models" | "clone" | "firmware" | "wake" }`：开始了一件会在后台跑一阵的事，唤醒监视；
 * - `{ type: "clone", outcome: "started" | "done" | "failed" }`：本机声音克隆“准备并试听”开始重试或有了最终结果（用户取消不发）；
 * - `{ type: "push", kind: "wake", deviceId }`：给某台设备推了唤醒词 / 画风资源包（不带设备名与内容）；
 * - `{ type: "push", kind: "firmware-offer", deviceId }`：给某台设备新发起了固件推送（立即解除该台旧的固件未确认提示并唤醒轮询）；
 * - `{ type: "push", kind: "firmware-cancel", deliveryId }`：用户取消了一条固件推送（后端取消会把到期时间设为当下，不能当成“没有确认结果”）；
 * - `{ type: "push", kind: "firmware-uncancel", deliveryId }`：取消调用失败（如后端返回 409 已完成），撤回提前记下的取消标记并恢复跟踪。
 */
export function signalAlertEvent(event) {
  emit(event);
}

export function subscribeAlertSignals(listener) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** 仅测试用：还原模块状态。 */
export function resetAlertSignalsForTest() {
  state.userStopSeq = 0;
  state.lifecycleAt = 0;
  listeners.clear();
}

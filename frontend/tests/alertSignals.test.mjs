import test from "node:test";
import assert from "node:assert/strict";

// voiceApi 包装层发给提示逻辑的信号：只测发出的内容，不碰真实桌面命令（invoke 是假的）。
const calls = [];
let failNext = false;
let nextResult = { ok: true };
const dispatchedEvents = [];
globalThis.CustomEvent =
  globalThis.CustomEvent ||
  class CustomEvent {
    constructor(type, init = {}) {
      this.type = type;
      this.detail = init.detail;
    }
  };
globalThis.window = {
  dispatchEvent: (event) => {
    dispatchedEvents.push(event);
    return true;
  },
  __TAURI__: {
    core: {
      invoke: async (command, args) => {
        calls.push({ command, args });
        if (failNext) {
          failNext = false;
          throw new Error("boom");
        }
        return nextResult;
      },
    },
  },
};

const { VOICE_BUILTIN_STATUS_EVENT, voiceApi } = await import("../src/shared/voice/voiceApi.js");
const { resetAlertSignalsForTest, subscribeAlertSignals } = await import("../src/shared/alerts/alertSignals.js");

function collect() {
  const events = [];
  const off = subscribeAlertSignals((event) => events.push(event));
  return { events, off };
}

test("firmwareManage cancel signals firmware-cancel with the delivery id only", async () => {
  resetAlertSignalsForTest();
  calls.length = 0;
  const { events, off } = collect();
  await voiceApi.firmwareManage({ action: "cancel", delivery_id: "fw-1" });
  off();
  assert.deepEqual(events, [{ type: "push", kind: "firmware-cancel", deliveryId: "fw-1" }]);
  assert.equal(calls[0].command, "voice_firmware_manage");
});

test("firmwareManage offer signals firmware-offer + watch; cancel without a delivery id signals nothing", async () => {
  resetAlertSignalsForTest();
  const { events, off } = collect();
  await voiceApi.firmwareManage({ action: "offer", device_id: "d", sha256: "x", confirmed: true });
  await voiceApi.firmwareManage({ action: "cancel" });
  off();
  assert.deepEqual(events, [
    { type: "push", kind: "firmware-offer", deviceId: "d" },
    { type: "watch", what: "firmware" },
  ]);
});

test("local model download, cancel, delete and Laya setup broadcast returned builtin status immediately", async () => {
  resetAlertSignalsForTest();
  dispatchedEvents.length = 0;
  nextResult = { running: true, devices: [], local: { models: [] } };
  await voiceApi.localDownload("m1");
  await voiceApi.localCancel("m1");
  await voiceApi.localDelete("m1");
  await voiceApi.localLayaSetup("start");
  nextResult = { ok: true };
  assert.deepEqual(
    dispatchedEvents.filter((e) => e.type === VOICE_BUILTIN_STATUS_EVENT).map((e) => e.detail.command),
    ["voice_local_model_download", "voice_local_model_cancel", "voice_local_model_delete", "voice_local_laya_setup"],
  );
});

test("firmwareManage cancel failure emits firmware-uncancel to roll back optimistic cancel and rethrows", async () => {
  resetAlertSignalsForTest();
  calls.length = 0;
  failNext = true;
  const { events, off } = collect();
  await assert.rejects(() => voiceApi.firmwareManage({ action: "cancel", delivery_id: "fw-409" }), /boom/);
  off();
  assert.deepEqual(events, [
    { type: "push", kind: "firmware-cancel", deliveryId: "fw-409" },
    { type: "push", kind: "firmware-uncancel", deliveryId: "fw-409" },
  ]);
});

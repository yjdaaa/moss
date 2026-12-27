import test from "node:test";
import assert from "node:assert/strict";
import {
  LAST_ACCEPTED_FINGERPRINT_KEY,
  LAST_SENT_SHA_KEY,
  applyPreviewFingerprintSuccess,
  canSubmitConfirmSend,
  createRepeatSendState,
  freezeLaunchedDesign,
  isFullContentFingerprint,
  isNestedSenderAccepted,
  onLaunchedDesign,
  registerLaunchedDesign,
  requiresMovedMaterialAcknowledgement,
  setMovedMaterialAcknowledged,
} from "../src/shared/job/repeatSendGuard.js";

const FP_A = "a".repeat(64);
const FP_B = "b".repeat(64);

function memoryStorage(seed = {}) {
  const map = new Map(Object.entries(seed));
  return {
    getItem(key) {
      return map.has(key) ? map.get(key) : null;
    },
    setItem(key, value) {
      map.set(key, String(value));
    },
    _map: map,
  };
}

test("full fingerprint is exactly 64 lowercase hex; rejects truncated", () => {
  assert.equal(isFullContentFingerprint(FP_A), true);
  assert.equal(isFullContentFingerprint("a".repeat(12)), false);
  assert.equal(isFullContentFingerprint("a".repeat(10)), false);
  assert.equal(isFullContentFingerprint("a".repeat(16)), false);
  assert.equal(isFullContentFingerprint("A".repeat(64)), false);
});

test("new preview sets current fingerprint and clears acknowledgement only", () => {
  let state = createRepeatSendState(memoryStorage({ [LAST_ACCEPTED_FINGERPRINT_KEY]: FP_A }));
  assert.equal(state.lastAcceptedFingerprint, FP_A);
  state = applyPreviewFingerprintSuccess(state, FP_B);
  assert.equal(state.currentFingerprint, FP_B);
  assert.equal(state.lastAcceptedFingerprint, FP_A);
  assert.equal(state.movedMaterialAcknowledged, false);
  assert.equal(requiresMovedMaterialAcknowledgement(state), false);
  assert.equal(canSubmitConfirmSend(state), true);
});

test("same fingerprint requires moved-material acknowledgement before submit", () => {
  let state = createRepeatSendState(memoryStorage({ [LAST_ACCEPTED_FINGERPRINT_KEY]: FP_A }));
  state = applyPreviewFingerprintSuccess(state, FP_A);
  assert.equal(requiresMovedMaterialAcknowledgement(state), true);
  assert.equal(canSubmitConfirmSend(state), false);
  state = setMovedMaterialAcknowledged(state, true);
  assert.equal(canSubmitConfirmSend(state), true);
});

test("nested sender acceptance requires send_result.success and sending/completed", () => {
  assert.equal(
    isNestedSenderAccepted({
      success: true,
      result: { status: "failed", send_result: { success: false } },
    }),
    false,
  );
  assert.equal(
    isNestedSenderAccepted({
      success: true,
      result: { status: "failed", send_result: { success: true } },
    }),
    false,
  );
  assert.equal(
    isNestedSenderAccepted({
      success: true,
      result: { status: "sending", send_result: { success: true } },
    }),
    true,
  );
  assert.equal(
    isNestedSenderAccepted({
      success: true,
      result: { workflow: { status: "completed" }, send_result: { success: true } },
    }),
    true,
  );
  assert.equal(isNestedSenderAccepted({ success: true, result: { status: "sending" } }), false);
  assert.equal(
    isNestedSenderAccepted({
      success: true,
      result: { status: "approval_required", approval_id: "apr-1", send_result: { success: true } },
    }),
    false,
  );
});

test("开刻登记：只认点开刻时冻结的那份，同一份只登记一次，缺的 SHA 用同一任务的后端记录补", () => {
  const storage = memoryStorage({ [LAST_ACCEPTED_FINGERPRINT_KEY]: FP_A });
  const original = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true });
  const heard = [];
  const off = onLaunchedDesign((design) => heard.push(design.launchId));
  try {
    // 受理但没确认开刻：判断不通过就不登记
    assert.equal(isNestedSenderAccepted({ success: true, result: { status: "approval_required", approval_id: "apr-9" } }), false);
    assert.equal(isNestedSenderAccepted({ success: true, result: { status: "failed", send_result: { success: false } } }), false);
    assert.equal(createRepeatSendState(storage).lastAcceptedFingerprint, FP_A);

    const design = freezeLaunchedDesign({ launchId: "L1", workflowId: "wf-1", record: { draw_lab: { content_fingerprint: FP_B } } });
    registerLaunchedDesign(design, {
      draw_lab: { content_fingerprint: "c".repeat(64) },
      artifacts: { gcode_sha256: "d".repeat(64) },
    });
    registerLaunchedDesign(design);
    assert.deepEqual(heard, ["L1"]);
    assert.equal(storage.getItem(LAST_ACCEPTED_FINGERPRINT_KEY), FP_B);
    assert.equal(storage.getItem(LAST_SENT_SHA_KEY), "d".repeat(64));

    // 没有画板指纹的（写字、照片）按刀路 SHA 登记；什么都没有就先不登记，等后端记录里有了再补
    const photo = freezeLaunchedDesign({ launchId: "L2", workflowId: "wf-2" });
    registerLaunchedDesign(photo);
    assert.deepEqual(heard, ["L1"]);
    registerLaunchedDesign(photo, { confirmation_snapshot: { gcode_sha256: "e".repeat(64) } });
    assert.deepEqual(heard, ["L1", "L2"]);
    assert.equal(storage.getItem(LAST_ACCEPTED_FINGERPRINT_KEY), "e".repeat(64));
    registerLaunchedDesign(undefined);
  } finally {
    off();
    if (original) Object.defineProperty(globalThis, "localStorage", original);
    else delete globalThis.localStorage;
  }
});


test("换任务号后图案指纹和刀路分别独立命中，交错执行不丢第一份", async () => {
  const { isRepeatDesign } = await import("../src/shared/job/repeatSendGuard.js");
  const x = { workflowId: "x", fingerprint: FP_A, gcodeSha: FP_B };
  registerLaunchedDesign(x);
  registerLaunchedDesign({ workflowId: "y", fingerprint: "c".repeat(64), gcodeSha: "d".repeat(64) });
  assert.ok(isRepeatDesign({ workflowId: "x2", fingerprint: FP_A }));
  assert.ok(isRepeatDesign({ workflowId: "x3", gcodeSha: FP_B }));
});

test("明确开刻成功后清掉这个任务的“说不准”，别的任务和图案指纹不动", async () => {
  const { isRepeatDesign, isUncertainDesign } = await import("../src/shared/job/repeatSendGuard.js");
  const unsure = { launch: { state: "indeterminate" } };
  const sha = "f".repeat(64);
  registerLaunchedDesign({ workflowId: "unsure-1", gcodeSha: sha }, unsure);
  registerLaunchedDesign({ workflowId: "unsure-2" }, unsure);
  assert.ok(isUncertainDesign({ workflowId: "unsure-1" }));
  registerLaunchedDesign({ workflowId: "unsure-1", gcodeSha: sha }, { launch: { state: "started" } });
  assert.equal(isUncertainDesign({ workflowId: "unsure-1" }), false);
  assert.ok(isUncertainDesign({ workflowId: "unsure-2" }));
  assert.ok(isRepeatDesign({ workflowId: "other", gcodeSha: sha }), "同一刀路再从头刻仍要勾选");
});

test("更早一次开刻的成功回音晚到，不清掉后一次的“说不准”", async () => {
  const { isUncertainDesign } = await import("../src/shared/job/repeatSendGuard.js");
  const first = freezeLaunchedDesign({ launchId: "L1", workflowId: "wf-late" });
  const second = freezeLaunchedDesign({ launchId: "L2", workflowId: "wf-late" });
  registerLaunchedDesign(second, { launch: { state: "indeterminate" } });
  registerLaunchedDesign(first, { launch: { state: "started" } });
  assert.ok(isUncertainDesign({ workflowId: "wf-late" }));
  registerLaunchedDesign(second, { launch: { state: "started" } });
  assert.equal(isUncertainDesign({ workflowId: "wf-late" }), false);
});

// 设备推送共用逻辑（n213 ④）：确认框正文、画风包目标、本机偏好。逐台确认的流程由 voice-center.browser.mjs 覆盖。
import assert from "node:assert/strict";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  firmwareOfferText,
  quickPackTarget,
  readWakeWithScreen,
  wakePushPlan,
  writeWakeWithScreen,
} from "../src/components/voice-builtin/devicePush.js";

const word = { text: "你好 MOSS", command: "ni hao mo si" };
const colorDevice = { device_id: "aa:bb", name: "工坊小智", screen_pack_size: [320, 240], camera: true };

test("同时刷入全屏画风只对报了彩屏分辨率的设备生效", () => {
  const withPack = wakePushPlan({ device: colorDevice, target: "custom", withScreen: true, word });
  assert.equal(withPack.screen, true);
  assert.match(withPack.message, /唤醒词“你好 MOSS”（拼音 ni hao mo si）和 MOSS 全屏画风/);
  assert.match(withPack.message, /320×240/);
  const noPack = wakePushPlan({ device: colorDevice, target: "custom", withScreen: false, word });
  assert.equal(noPack.screen, false);
  const mono = wakePushPlan({ device: { device_id: "cc:dd" }, target: "custom", withScreen: true, word });
  assert.equal(mono.screen, false, "没报分辨率的设备只推唤醒词");
  const forced = wakePushPlan({ device: colorDevice, target: "default", withScreen: false, forceScreen: true, word });
  assert.equal(forced.screen, true, "一键刷入全屏画风不受“同时刷入”开关影响");
  assert.match(forced.message, /官方唤醒词“你好小智”和 MOSS 全屏画风/);
});

test("确认框写清这一台、摄像头内存代价与基础资源包", () => {
  const plan = wakePushPlan({ device: colorDevice, target: "custom", withScreen: true, word, base: null });
  assert.match(plan.message, /推送给设备 工坊小智/);
  assert.match(plan.message, /这台带摄像头/);
  assert.match(plan.message, /自动附带 MOSS 内置 6,845 常用中文字库/);
  const restore = wakePushPlan({ device: colorDevice, target: "default", withScreen: true, word, base: { files: 3 } });
  assert.doesNotMatch(restore.message, /这台带摄像头/, "恢复官方唤醒词没有额外内存代价");
  assert.match(restore.message, /保留基础资源包/);
});

test("一键刷入画风沿用上次推送的唤醒词，没推过自定义的按“你好小智”", () => {
  assert.equal(quickPackTarget({ wake_target: "custom" }, word), "custom");
  assert.equal(quickPackTarget({ wake_target: "default" }, word), "default");
  assert.equal(quickPackTarget({ wake_target: null }, word), "default");
  assert.equal(quickPackTarget({ wake_target: "custom" }, null), "default");
});

test("固件确认框写明版本、设备当前版本、SHA-256 与有效期", () => {
  const text = firmwareOfferText({ version: "2.5.1", project: "xiaozhi", sha256: "a".repeat(64) }, { device_id: "aa:bb", name: "工坊小智", model: "lichuang-dev", firmware_version: "2.5.0" }, 24);
  assert.match(text, /固件 2\.5\.1（xiaozhi）/);
  assert.match(text, /设备 工坊小智（型号 lichuang-dev，当前 2\.5\.0）/);
  assert.match(text, new RegExp("a{64}"));
  assert.match(text, /24 小时内有效/);
});

test("同时刷入全屏画风的本机偏好默认开，可关，读写失败按默认", () => {
  const store = new Map();
  const storage = { getItem: (k) => (store.has(k) ? store.get(k) : null), setItem: (k, v) => store.set(k, v) };
  assert.equal(readWakeWithScreen(storage), true);
  writeWakeWithScreen(false, storage);
  assert.equal(readWakeWithScreen(storage), false);
  writeWakeWithScreen(true, storage);
  assert.equal(readWakeWithScreen(storage), true);
  assert.equal(readWakeWithScreen({ getItem() { throw new Error("blocked"); } }), true);
  assert.doesNotThrow(() => writeWakeWithScreen(false, { setItem() { throw new Error("blocked"); } }));
});

test("唤醒词卡有未保存修改时广播草稿待保存，设备行据此禁用推送；重复设置不重复广播", async () => {
  const { isWakeDraftPending, setWakeDraftPending, WAKE_DRAFT_PENDING_HINT } = await import("../src/components/voice-builtin/devicePush.js");
  const events = [];
  const onEvent = () => events.push(isWakeDraftPending());
  globalThis.addEventListener = (_name, fn) => { globalThis.__wakeDraftListener = fn; };
  const realDispatch = globalThis.dispatchEvent;
  globalThis.dispatchEvent = () => globalThis.__wakeDraftListener?.();
  try {
    globalThis.addEventListener("moss:voice-wake-draft-pending", onEvent);
    assert.equal(isWakeDraftPending(), false);
    setWakeDraftPending(true);
    setWakeDraftPending(true);
    assert.equal(isWakeDraftPending(), true);
    setWakeDraftPending(false);
    assert.equal(isWakeDraftPending(), false);
    assert.deepEqual(events, [true, false], "状态没变时不广播");
  } finally {
    setWakeDraftPending(false);
    delete globalThis.addEventListener;
    delete globalThis.__wakeDraftListener;
    if (realDispatch) globalThis.dispatchEvent = realDispatch;
    else delete globalThis.dispatchEvent;
  }
  assert.match(WAKE_DRAFT_PENDING_HINT, /先保存唤醒词再推送/);
});

test("USB 配网排位只在进入标签时判定，且设备推送面板切离可见表面时停止轮询", async () => {
  const { createServer } = await import("vite");
  const server = await createServer({
    root: fileURLToPath(new URL("../", import.meta.url)),
    logLevel: "silent",
    server: { middlewareMode: true, hmr: false, watch: null },
  });
  try {
    const { createUsbPlacementState, nextUsbPlacementState } = await server.ssrLoadModule(
      "/src/components/voice-builtin/useUsbProvisionPlacement.js",
    );
    const { shouldPollDevicePush } = await server.ssrLoadModule(
      "/src/components/voice-builtin/DevicePushPanel.jsx",
    );

    let state = createUsbPlacementState();
    // 刚进入标签时状态尚未读回：先按不提升等待，读到空设备表后锁定在第二位
    state = nextUsbPlacementState(state, { active: true, enabled: true, status: null });
    assert.equal(state.promoted, false);
    assert.equal(state.decided, false);
    state = nextUsbPlacementState(state, { active: true, enabled: true, status: { devices: [] } });
    assert.equal(state.promoted, true);
    assert.equal(state.decided, true);

    // 配网途中设备连上：保持排位不变
    state = nextUsbPlacementState(state, { active: true, enabled: true, status: { devices: [{ device_id: "d1" }] } });
    assert.equal(state.promoted, true);

    // 切走再重新进入设备标签：按已有设备回到末尾
    state = nextUsbPlacementState(state, { active: false, enabled: true, status: { devices: [{ device_id: "d1" }] } });
    state = nextUsbPlacementState(state, { active: true, enabled: true, status: { devices: [{ device_id: "d1" }] } });
    assert.equal(state.promoted, false);

    // 在设备标签内把设备删到空：不中途把配网组提上来
    state = nextUsbPlacementState(state, { active: true, enabled: true, status: { devices: [] } });
    assert.equal(state.promoted, false, "标签内删空设备不中途重排");

    // 再次切标签重进才提到第二位
    state = nextUsbPlacementState(state, { active: false, enabled: true, status: { devices: [] } });
    state = nextUsbPlacementState(state, { active: true, enabled: true, status: { devices: [] } });
    assert.equal(state.promoted, true);

    // DevicePushPanel 轮询必须同时满足 surfaceVisible、文档可见、未在确认/请求中
    assert.equal(shouldPollDevicePush({ surfaceVisible: true, hidden: false, busy: false, inFlight: false }), true);
    assert.equal(shouldPollDevicePush({ surfaceVisible: false, hidden: false, busy: false, inFlight: false }), false);
    assert.equal(shouldPollDevicePush({ surfaceVisible: true, hidden: true, busy: false, inFlight: false }), false);
    assert.equal(shouldPollDevicePush({ surfaceVisible: true, hidden: false, busy: true, inFlight: false }), false);
    assert.equal(shouldPollDevicePush({ surfaceVisible: true, hidden: false, busy: false, inFlight: true }), false);
  } finally {
    await server.close();
  }
});

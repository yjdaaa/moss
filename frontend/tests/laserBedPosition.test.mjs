import assert from "node:assert/strict";
import test from "node:test";
import { resolveLaserBedView } from "../src/features/device/laserBedPosition.js";

const FORM = {
  connection_mode: "network",
  network_host: "192.0.2.10",
  network_telnet_port: "23",
};

test("位置图：固件行程与合法机器坐标均真实读到时，按左下角原点换算并画落点", () => {
  const view = resolveLaserBedView({
    connectionStatus: {
      connected: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Idle", mpos: [50, 100, 0], wpos: [12.5, 34, 0] },
    },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: 200, y: 200 },
  });
  assert.equal(view.status, "ready");
  assert.equal(view.showMarker, true);
  assert.equal(view.marker.normX, 0.25);
  assert.equal(view.marker.normY, 0.5);
  assert.match(view.marker.label, /X 50\s+Y 100/);
  assert.match(view.coordText, /工作坐标 X 12\.5/);
});

test("位置图：同时读到 wpos 与 wco 时可精确还原机器坐标并画落点", () => {
  const view = resolveLaserBedView({
    connectionStatus: {
      connected: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Idle", wpos: [20, 30, 0], wco: [10, 20, 0] },
    },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: 100, y: 100 },
  });
  assert.equal(view.showMarker, true);
  assert.equal(view.marker.x, 30);
  assert.equal(view.marker.y, 50);
});

test("位置图：只读到工作坐标 wpos（无 mpos/wco）绝不猜测落点，只给文字坐标", () => {
  const view = resolveLaserBedView({
    connectionStatus: {
      connected: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Idle", wpos: [12, 34, 0] },
    },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: 200, y: 200 },
  });
  assert.equal(view.showMarker, false);
  assert.equal(view.hasTravel, true);
  assert.match(view.coordText, /工作坐标 X 12\s+Y 34/);
  assert.match(view.note, /未读到机器坐标/);
});

test("位置图：负坐标机器坐标或超出固件行程范围时不画落点", () => {
  const view = resolveLaserBedView({
    connectionStatus: {
      connected: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Idle", mpos: [-12, -5, 0] },
    },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: 200, y: 200 },
  });
  assert.equal(view.showMarker, false);
  assert.match(view.coordText, /机器坐标 X -12\s+Y -5/);
});

test("位置图：缺少固件行程时不编默认 100mm 落点", () => {
  const view = resolveLaserBedView({
    connectionStatus: {
      connected: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Idle", mpos: [12, 34, 0] },
    },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: null, y: null },
  });
  assert.equal(view.showMarker, false);
  assert.equal(view.hasTravel, false);
  assert.match(view.coordText, /机器坐标 X 12\s+Y 34/);
});

test("位置图：断开、延迟握手、通道不匹配或旧目标数据时绝不显示旧位置", () => {
  const disconnected = resolveLaserBedView({
    connectionStatus: { connected: false, liveStatus: { state: "Idle", mpos: [10, 10, 0] } },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: 200, y: 200 },
  });
  assert.equal(disconnected.showMarker, false);
  assert.equal(disconnected.hasTravel, false);
  assert.equal(disconnected.coordText, "");

  const deferred = resolveLaserBedView({
    connectionStatus: {
      connected: true,
      deferredHandshake: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Idle", mpos: [10, 10, 0] },
    },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: 200, y: 200 },
  });
  assert.equal(deferred.showMarker, false);
  assert.equal(deferred.status, "deferred");

  const staleTarget = resolveLaserBedView({
    connectionStatus: {
      connected: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Idle", target_key: "network:192.0.2.99:23", mpos: [10, 10, 0] },
    },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: 200, y: 200 },
  });
  assert.equal(staleTarget.showMarker, false);
  assert.equal(staleTarget.coordText, "");
});

test("位置图：机械回零没开、读不到或正在报警时只写坐标，不画落点和起点", () => {
  const view = (homingEnabled, state = "Idle") => resolveLaserBedView({
    connectionStatus: {
      connected: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state, mpos: [50, 100, 0], wpos: [10, 20, 0] },
    },
    connectionForm: FORM,
    homingEnabled,
    hardware: { x: 200, y: 200 },
  });
  for (const [homing, state, note] of [[false, "Idle", /没开自动回零/], [null, "Idle", /没读到/], [true, "Alarm", /正在报警/]]) {
    const got = view(homing, state);
    assert.equal(got.showMarker, false);
    assert.equal(got.origin, undefined);
    assert.match(got.coordText, /机器坐标 X 50\s+Y 100/);
    assert.match(got.note, note);
  }
});

test("位置图：起点按机器坐标减工作坐标画，算不出或在工作区外就不画", () => {
  const origin = (wpos) => resolveLaserBedView({
    connectionStatus: {
      connected: true,
      targetKey: "network:192.0.2.10:23",
      liveStatus: { state: "Idle", mpos: [50, 100, 0], wpos },
    },
    connectionForm: FORM,
    homingEnabled: true,
    hardware: { x: 200, y: 200 },
  }).origin;
  assert.deepEqual(origin([10, 20, 0]), { normX: 0.2, normY: 0.4 });
  assert.equal(origin(undefined), null);
  assert.equal(origin([60, 20, 0]), null);
});

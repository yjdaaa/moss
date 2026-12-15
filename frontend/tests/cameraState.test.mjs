import test from "node:test";
import assert from "node:assert/strict";
import {
  cameraDevicesView,
  cameraDownloadFilename,
  cameraEffectiveCaptureState,
  cameraFrameSourceView,
  cameraTransformValue,
  dataUrlToBlob,
  shouldAutoCaptureNext,
} from "../src/cameraState.js";

test("cameraDevicesView 按在线与拍照能力排序，并跳过未允许设备", () => {
  const view = cameraDevicesView({
    running: true,
    mode: "chat",
    http_port: 8003,
    ws_port: 8000,
    devices: [
      { device_id: "pending-01", status: "pending", name: "新设备" },
      { device_id: "revoked-01", status: "revoked", name: "已撤销设备" },
      { device_id: "offline-01", status: "allowed", name: "卧室小智", last_seen_at: 100 },
      { device_id: "no-cam-01", status: "allowed", name: "纯语音小智", last_seen_at: 200 },
      { device_id: "cam-01", status: "allowed", name: "实战派S3", model: "lichuang-dev", last_seen_at: 150 },
    ],
    sessions: [
      {
        device_id: "no-cam-01",
        ip: "192.168.1.21",
        state: "idle",
        device_tools: ["self.get_device_status"],
      },
      {
        device_id: "cam-01",
        ip: "192.168.1.22",
        state: "idle",
        device_tools: ["self.get_device_status", "self.camera.take_photo"],
      },
    ],
  });

  assert.equal(view.running, true);
  assert.equal(view.pendingCount, 1);
  assert.deepEqual(
    view.devices.map((d) => d.deviceId),
    ["cam-01", "no-cam-01", "offline-01"],
  );
  assert.equal(view.defaultDeviceId, "cam-01");
  assert.equal(view.devices[0].canCapture, true);
  assert.equal(view.devices[1].canCapture, false);
  assert.match(view.devices[1].disabledReason, /self\.camera\.take_photo/);
  assert.equal(view.devices[2].canCapture, false);
  assert.match(view.devices[2].disabledReason, /离线/);
});

test("shouldAutoCaptureNext 在等待回传或小智说话期间自动暂缓，空闲时恢复", () => {
  const camDevice = {
    deviceId: "cam-01",
    canCapture: true,
    sessionState: "idle",
    disabledReason: "",
  };

  assert.deepEqual(
    shouldAutoCaptureNext({
      autoEnabled: false,
      device: camDevice,
      frameView: { online: true, pending: false, session_state: "idle" },
    }),
    { allow: false, pausedReason: "" },
  );

  assert.deepEqual(
    shouldAutoCaptureNext({
      autoEnabled: true,
      device: camDevice,
      frameView: { online: true, pending: false, session_state: "idle" },
    }),
    { allow: true, pausedReason: "" },
  );

  const pendingGate = shouldAutoCaptureNext({
    autoEnabled: true,
    device: camDevice,
    frameView: { online: true, pending: true, session_state: "idle" },
  });
  assert.equal(pendingGate.allow, false);
  assert.match(pendingGate.pausedReason, /上一帧/);

  for (const busyState of ["listening", "thinking", "speaking"]) {
    const busyGate = shouldAutoCaptureNext({
      autoEnabled: true,
      device: camDevice,
      frameView: { online: true, pending: false, session_state: busyState },
    });
    assert.equal(busyGate.allow, false, `${busyState} 期间必须让路`);
    assert.match(busyGate.pausedReason, /自动刷新已暂缓/);
  }

  const errGate = shouldAutoCaptureNext({
    autoEnabled: true,
    device: camDevice,
    frameView: { online: true, pending: false, last_error: "等待设备回传画面超时", session_state: "idle" },
  });
  assert.equal(errGate.allow, false, "最近抓拍报错时必须暂停自动刷新，禁止死循环重试");
  assert.match(errGate.pausedReason, /暂停/);
});

test("cameraTransformValue 与 cameraFrameSourceView 输出准确", () => {
  assert.equal(cameraTransformValue({ mirror: false, flip180: false }), "");
  assert.equal(cameraTransformValue({ mirror: true, flip180: false }), "scaleX(-1)");
  assert.equal(cameraTransformValue({ mirror: false, flip180: true }), "rotate(180deg)");
  assert.equal(cameraTransformValue({ mirror: true, flip180: true }), "scaleX(-1) rotate(180deg)");

  assert.deepEqual(cameraFrameSourceView(null), { label: "暂无画面", tone: "off" });
  assert.deepEqual(cameraFrameSourceView({ source: "preview" }), { label: "桌面抓拍", tone: "ok" });
  assert.deepEqual(cameraFrameSourceView({ source: "voice" }), { label: "语音拍照问答", tone: "info" });
});

test("连续刷新按到达时间估算帧率，不足两张不显示（2026-11-09）", async () => {
  const { cameraFpsView, CAMERA_AUTO_GAP_MS, CAMERA_AUTO_INTERVAL_MS, CAMERA_FRAME_POLL_MS } = await import("../src/cameraState.js");
  assert.equal(cameraFpsView([]), null);
  assert.equal(cameraFpsView([1000]), null);
  assert.equal(cameraFpsView([1000, 1000]), null);
  assert.equal(cameraFpsView([0, 500, 1000, 1500]).text, "约 2.0 帧/秒");
  assert.equal(cameraFpsView([0, 2500, 5000]).text, "约 2.5 秒一张");
  // 只看最近 6 张：早先慢的不拖低现在的帧率
  assert.equal(cameraFpsView([0, 10_000, 10_500, 11_000, 11_500, 12_000, 12_500]).text, "约 2.0 帧/秒");
  assert.ok(CAMERA_AUTO_INTERVAL_MS < 1600 && CAMERA_FRAME_POLL_MS < 320, "比原先 1.6 秒一张、0.32 秒取一次更勤");
  assert.ok(CAMERA_AUTO_GAP_MS >= 100, "上一张回来后仍留空档，不叠发");
});

test("能力同步自愈、空工具清单禁拍、frameMeta 实时状态同步与官方链路阻断（2026-12-15）", () => {
  // 1. device_tools_ready=false 时保留手动抓拍以触发后端重拉 tools/list 自愈，不永久锁死
  const syncing = cameraDevicesView({
    running: true,
    mode: "chat",
    link_mode: "builtin",
    devices: [{ device_id: "sync-01", status: "allowed", name: "同步中小智" }],
    sessions: [{ device_id: "sync-01", state: "idle", device_mcp_enabled: true, device_tools_ready: false, device_tools: [] }],
  });
  assert.equal(syncing.devices[0].hasCameraTool, null);
  assert.equal(syncing.devices[0].canCapture, true, "能力同步中允许手动抓拍以触发后端 tools/list 自愈");

  // 2. device_tools_ready=true 且设备工具清单为空时必须识别为不支持拍照并禁用
  const noTools = cameraDevicesView({
    running: true,
    mode: "chat",
    link_mode: "builtin",
    devices: [{ device_id: "empty-01", status: "allowed", name: "无工具小智" }],
    sessions: [{ device_id: "empty-01", state: "idle", device_mcp_enabled: true, device_tools_ready: true, device_tools: [] }],
  });
  assert.equal(noTools.devices[0].hasCameraTool, false);
  assert.equal(noTools.devices[0].canCapture, false);

  // 3. frameMeta 率先报离线立即禁用，不等 4 秒 builtinStatus 轮询
  const readyDev = {
    deviceId: "cam-01",
    online: true,
    canCapture: true,
    hasCameraTool: true,
    mcpSupported: true,
    sessionState: "idle",
    disabledReason: "",
  };
  const dropped = cameraEffectiveCaptureState({
    linkMode: "builtin",
    running: true,
    device: readyDev,
    frameView: { running: true, online: false, has_camera_tool: true, session_state: null },
  });
  assert.equal(dropped.online, false);
  assert.equal(dropped.canCapture, false, "frameMeta 发现离线后必须立即禁用抓拍，不等 4 秒状态轮询");
  assert.match(dropped.disabledReason, /离线/);

  // 4. 设备刚重连时 builtinStatus 仍滞后显示离线，frameMeta 率先报在线且按钮与自动刷新共用 captureState
  const staleOfflineDev = {
    deviceId: "cam-01",
    online: false,
    canCapture: false,
    hasCameraTool: false,
    mcpSupported: false,
    sessionState: null,
    disabledReason: "设备当前离线",
  };
  const reconnectedFrame = { running: true, online: true, has_camera_tool: null, pending: false, session_state: "idle" };
  const reconnected = cameraEffectiveCaptureState({
    linkMode: "builtin",
    running: true,
    device: staleOfflineDev,
    frameView: reconnectedFrame,
  });
  assert.equal(reconnected.online, true);
  assert.equal(reconnected.canCapture, true, "设备重连且工具同步中不应被旧离线快照里的 mcpSupported=false 误伤");
  assert.deepEqual(
    shouldAutoCaptureNext({
      autoEnabled: true,
      device: staleOfflineDev,
      frameView: reconnectedFrame,
      captureState: reconnected,
    }),
    { allow: true, pausedReason: "" },
  );

  // 5. 官方小智链路始终阻断抓拍
  const official = cameraEffectiveCaptureState({
    linkMode: "official",
    running: false,
    device: readyDev,
    frameView: null,
  });
  assert.equal(official.canCapture, false);
  assert.match(official.disabledReason, /官方小智/);

  // 6. 文件名清理含控制字符，且按实际导出 MIME 决定扩展名
  assert.match(
    cameraDownloadFilename({ mime: "image/webp", captured_at: 1790000123 }, "桌边/\u0007小智:S3\n", "image/png"),
    /^moss-camera-桌边-小智-S3-\d{8}-\d{6}\.png$/,
  );
  assert.match(
    cameraDownloadFilename({ mime: "image/jpeg", captured_at: 1790000123 }, ""),
    /^moss-camera-\d{8}-\d{6}\.jpg$/,
  );
});

test("dataUrlToBlob 纯本地解码 base64 与非 base64 data URL，不依赖 fetch（2026-12-15）", async () => {
  const b64Blob = dataUrlToBlob("data:image/png;base64,iVBORw0KGgo=");
  assert.equal(b64Blob.type, "image/png");
  assert.deepEqual(Array.from(new Uint8Array(await b64Blob.arrayBuffer())), [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

  const rawBlob = dataUrlToBlob("data:image/svg+xml;charset=utf-8,%3Csvg%2F%3E");
  assert.equal(rawBlob.type, "image/svg+xml");
  assert.equal(await rawBlob.text(), "<svg/>");

  assert.throws(() => dataUrlToBlob("https://example.com/a.jpg"), /无效的图片数据格式/);
});

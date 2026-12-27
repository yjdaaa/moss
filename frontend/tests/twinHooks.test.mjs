// 立体查看三个核心 hook（useTwinToolpath / useTwinPlayback / useTwinJobStream）与硬件坐标布尔判定测试。
import test from "node:test";
import assert from "node:assert/strict";
import { loadTwinToolpathSource, TWIN_TOOLPATH_ERRORS } from "../src/features/twin/useTwinToolpath.js";
import { prefersReducedMotion } from "../src/features/twin/useTwinPlayback.js";
import { startTwinJobStreamSubscription } from "../src/features/twin/useTwinJobStream.js";
import { isDirectHardwarePose, resolveTwinHeadPose } from "../src/features/twin/twinState.js";

const SIMPLE_GCODE = [
  "G21 G90",
  "G0 X0 Y0",
  "M3 S800",
  "G1 X30 Y0 F1500",
  "G1 X30 Y20 S800",
  "M5 S0",
].join("\n");

test("loadTwinToolpathSource：覆盖空源、内联文本、二进制优先、图层回退、413 太大与取消信号", async () => {
  // 1. 空源不发请求，不回退演示刀路
  const emptyRes = await loadTwinToolpathSource(null);
  assert.equal(emptyRes.ok, false);
  assert.equal(emptyRes.kind, "empty");
  assert.equal(emptyRes.error, TWIN_TOOLPATH_ERRORS.empty);

  const noFileRes = await loadTwinToolpathSource({ status: "preview_ready" });
  assert.equal(noFileRes.ok, false);
  assert.equal(noFileRes.kind, "empty");

  // 2. 明确超限与 413 响应返回 too_large
  const flagLarge = await loadTwinToolpathSource({ tooLarge: true });
  assert.equal(flagLarge.ok, false);
  assert.equal(flagLarge.kind, "too_large");

  const http413 = await loadTwinToolpathSource(
    { workflow_id: "wf-huge", artifacts: { gcode_file: "huge.gcode" } },
    {
      fetchBundle: async () => ({ ok: false, status: 413, buffer: null }),
    },
  );
  assert.equal(http413.ok, false);
  assert.equal(http413.kind, "too_large");

  const textTooLarge = await loadTwinToolpathSource(
    { gcodeText: SIMPLE_GCODE },
    { maxTextBytes: 10 },
  );
  assert.equal(textTooLarge.ok, false);
  assert.equal(textTooLarge.kind, "too_large");

  // 3. 内联 gcodeText 直接解析
  const inlineRes = await loadTwinToolpathSource({ gcodeText: SIMPLE_GCODE });
  assert.equal(inlineRes.ok, true);
  assert.equal(inlineRes.loaded.prebuiltToolpath.bounds.widthMm, 30);
  assert.equal(inlineRes.loaded.prebuiltToolpath.bounds.heightMm, 20);

  // 4. 外部上传的 .gcode 含图层位但 artifacts.layers 为空时，透明回退文本解析以恢复图层徽章
  let fallbackUsed = false;
  const layerFallback = await loadTwinToolpathSource(
    { workflow_id: "wf-layer", artifacts: { gcode_file: "ext.gcode" } },
    {
      fetchBundle: async () => ({ ok: true, status: 200, buffer: new ArrayBuffer(96) }),
      decodeBundle: () => ({
        kind: "bundle",
        totalLines: 6,
        bounds: { minX: 0, maxX: 30, minY: 0, maxY: 20, widthMm: 30, heightMm: 20 },
        // 高 4 位是 0（非 15），说明含 ; LAYER 标记
        packed: { count: 1, flagsU8: new Uint8Array([0x01]) },
        segments: [],
      }),
      fetchText: async () => {
        fallbackUsed = true;
        return { ok: true, status: 200, text: SIMPLE_GCODE };
      },
    },
  );
  assert.equal(fallbackUsed, true, "外部 .gcode 缺失图层元数据时必须回退文本解析");
  assert.equal(layerFallback.ok, true);

  // 5. AbortSignal 已中止时标记 aborted，不误报错误
  const ac = new AbortController();
  const aborted = await loadTwinToolpathSource(
    { workflow_id: "wf-abort", artifacts: { gcode_file: "a.gcode" } },
    {
      signal: ac.signal,
      fetchBundle: async () => {
        ac.abort();
        return { ok: false, status: 0, buffer: null };
      },
    },
  );
  assert.equal(aborted.ok, false);
  assert.equal(aborted.aborted, true);
});

test("startTwinJobStreamSubscription：保留 recordControllerOverride、通道隔离与轮询失败上报进度未知", async () => {
  let streamHandlers = null;
  const recordedOverrides = [];
  const telemetrySamples = [];
  const unknownFlags = [];
  const timers = [];
  let pollAttempt = 0;

  const stop = startTwinJobStreamSubscription({
    workflowId: "wf-stream-2",
    openStream: (_id, h) => {
      streamHandlers = h;
      return { close: () => {} };
    },
    fetchStatus: async () => {
      pollAttempt += 1;
      if (pollAttempt === 1) {
        return { ok: false, status: 503, data: null };
      }
      return {
        ok: true,
        data: {
          success: true,
          result: {
            status: "completed",
            send_result: { running: false, lines_sent: 50, total_lines: 50 },
          },
        },
      };
    },
    readConnection: () => ({ connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "23" }),
    // 模拟当前已连接的是串口，与当前表单网络通道不一致 → 不应把实时坐标传给 telemetry
    getConnectionStatus: () => ({ connected: true, targetKey: "serial:COM9:115200" }),
    recordOverride: (target, parsed) => recordedOverrides.push({ target, ov: parsed.ov }),
    onUpdate: () => {},
    onTelemetry: (parsed) => telemetrySamples.push(parsed),
    onProgressUnknown: (flag) => unknownFlags.push(flag),
    doc: { hidden: false, addEventListener() {}, removeEventListener() {} },
    setTimer: (fn) => { timers.push(fn); return timers.length; },
    clearTimer: () => {},
  });

  streamHandlers.onUpdate({
    status: "sending",
    send_result: {
      running: true,
      target: "network:127.0.0.1:23",
      last_status_report: "<Run|MPos:10.000,20.000,0.000|FS:1200,500|Ov:110,100,90>",
    },
  });
  assert.equal(recordedOverrides.length, 1, "必须保留 recordControllerOverride 副作用");
  assert.deepEqual(recordedOverrides[0].ov, { feed: 110, rapid: 100, spindle: 90 });
  assert.equal(telemetrySamples.length, 0, "通道不匹配时不得向遥测回调串台推送坐标");

  // 断流后首次轮询返回 503 → 必须上报 progressUnknown = true（绝不拿旧进度冒充实时）
  streamHandlers.onError(new Error("sse broken"));
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(unknownFlags.at(-1), true, "轮询失败时须明确标记进度未知");

  // 第二次轮询恢复并完成 → progressUnknown 复位为 false
  timers[0]();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(unknownFlags.at(-1), false);
  stop();
});

test("prefersReducedMotion 与 isDirectHardwarePose 显式布尔字段判定", () => {
  assert.equal(prefersReducedMotion(null), false);
  assert.equal(prefersReducedMotion({ matchMedia: () => ({ matches: true }) }), true);
  assert.equal(prefersReducedMotion({ matchMedia: () => ({ matches: false }) }), false);

  const livePose = resolveTwinHeadPose({
    driveMode: "telemetry",
    telemetry: { online: true, baseState: "Idle", wpos: { x: 15, y: 25, z: 0 } },
  });
  assert.equal(livePose.isDirectHardwareCoord, true);
  assert.equal(isDirectHardwarePose(livePose), true);

  const simPose = resolveTwinHeadPose({
    driveMode: "sim",
    simPose: { x: 10, y: 12, z: 0 },
  });
  assert.equal(simPose.isDirectHardwareCoord, false);
  assert.equal(isDirectHardwarePose(simPose), false);

  // 兼容旧测试未填 isDirectHardwareCoord 但带 sourceLabel 的情况
  assert.equal(isDirectHardwarePose({ isLiveHardware: true, sourceLabel: "实机 MPos 坐标" }), true);
  assert.equal(isDirectHardwarePose({ isLiveHardware: true, sourceLabel: "加工下发实时同步" }), false);
  // 显式布尔字段优先级高于 sourceLabel 文案
  assert.equal(isDirectHardwarePose({ isLiveHardware: true, sourceLabel: "坐标", isDirectHardwareCoord: false }), false);
  assert.equal(isDirectHardwarePose({ isLiveHardware: false, sourceLabel: "实时", isDirectHardwareCoord: true }), true);
});

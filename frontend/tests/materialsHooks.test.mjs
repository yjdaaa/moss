// 材料、试刻、拍照读卡与精细校准 hooks 及纯逻辑行为测试。
import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  arrangeCellsForBoard,
  buildBorrowedMaterialPayload,
  buildDetailPurposeRows,
  formatSavedTestBurnOutcome,
  resolveMaterialListSource,
} from "../src/features/materials/materialHelpers.js";
import { diffImportedMaterialLibrary } from "../src/features/materials/useMaterialLibrary.js";
import { buildTestBurnConfirmDialog, formatEstimatedDuration } from "../src/features/materials/useTestBurn.js";

function createHookHost(Component) {
  const internals = React.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED;
  const slots = [];
  const effects = [];
  let cursor = 0;
  let lastProps = {};
  let rerenderScheduled = false;
  let unmounted = false;

  const depsSame = (a, b) =>
    Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((v, i) => Object.is(v, b[i]));

  const runRender = (props) => {
    if (unmounted) return null;
    lastProps = props;
    const prevDisp = internals.ReactCurrentDispatcher.current;
    internals.ReactCurrentDispatcher.current = dispatcher;
    let out = null;
    try {
      cursor = 0;
      out = Component(props);
    } finally {
      internals.ReactCurrentDispatcher.current = prevDisp;
    }
    for (const eff of effects) {
      if (eff && eff.pending) {
        eff.pending = false;
        if (typeof eff.cleanup === "function") eff.cleanup();
        eff.cleanup = eff.create();
      }
    }
    return out;
  };

  const scheduleRerender = () => {
    if (unmounted || rerenderScheduled) return;
    rerenderScheduled = true;
    queueMicrotask(() => {
      rerenderScheduled = false;
      if (!unmounted) runRender(lastProps);
    });
  };

  const dispatcher = {
    useState(init) {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = typeof init === "function" ? init() : init;
      const setState = (next) => {
        const prev = slots[idx];
        const value = typeof next === "function" ? next(prev) : next;
        if (!Object.is(prev, value)) {
          slots[idx] = value;
          scheduleRerender();
        }
      };
      return [slots[idx], setState];
    },
    useReducer(reducer, initArg, init) {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = typeof init === "function" ? init(initArg) : initArg;
      const dispatch = (action) => {
        const next = reducer(slots[idx], action);
        if (!Object.is(slots[idx], next)) {
          slots[idx] = next;
          scheduleRerender();
        }
      };
      return [slots[idx], dispatch];
    },
    useRef(init) {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = { current: init };
      return slots[idx];
    },
    useMemo(factory, deps) {
      const idx = cursor++;
      if (!(idx in slots) || !depsSame(slots[idx].deps, deps)) {
        slots[idx] = { value: factory(), deps };
      }
      return slots[idx].value;
    },
    useCallback(fn, deps) {
      const idx = cursor++;
      if (!(idx in slots) || !depsSame(slots[idx].deps, deps)) {
        slots[idx] = { fn, deps };
      }
      return slots[idx].fn;
    },
    useEffect(create, deps) {
      const idx = cursor++;
      const prev = effects[idx];
      if (!prev || !depsSame(prev.deps, deps)) {
        effects[idx] = { create, deps, cleanup: prev?.cleanup, pending: true };
      }
    },
    useLayoutEffect(create, deps) {
      this.useEffect(create, deps);
    },
    useContext(ctx) {
      return ctx._currentValue;
    },
    useId() {
      return `:r${cursor++}:`;
    },
  };

  return {
    render: runRender,
    unmount() {
      unmounted = true;
      for (const eff of effects) {
        if (typeof eff?.cleanup === "function") eff.cleanup();
      }
    },
  };
}

function makeMemoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(String(k), String(v)),
    removeItem: (k) => map.delete(String(k)),
    clear: () => map.clear(),
  };
}

function makeWindow() {
  const target = new EventTarget();
  return {
    addEventListener: target.addEventListener.bind(target),
    removeEventListener: target.removeEventListener.bind(target),
    dispatchEvent: target.dispatchEvent.bind(target),
    location: { origin: "http://127.0.0.1:9666", hostname: "127.0.0.1", port: "9666", protocol: "http:" },
    localStorage: makeMemoryStorage(),
    sessionStorage: makeMemoryStorage(),
  };
}

const tick = (ms = 25) => new Promise((r) => setTimeout(r, ms));

const SAMPLE_MATERIALS = {
  椴木: {
    aliases: ["木牌", "basswood"],
    thicknesses: {
      3: {
        engrave: {
          raster: {
            laser_min_power: 15,
            laser_max_power: 450,
            feed_rate: 1800,
            travel_rate: 4200,
            passes: 1,
            pixel_size_mm: 0.1,
            threshold: 132,
            title: "精细木牌",
            notes: "常用浅色椴木",
          },
          outline: {
            laser_min_power: 0,
            laser_max_power: 420,
            feed_rate: 1800,
            travel_rate: 3000,
            passes: 1,
            pixel_size_mm: 0.1,
            threshold: -1,
            notes: "",
          },
        },
        cut: {
          laser_min_power: 0,
          laser_max_power: 850,
          feed_rate: 300,
          travel_rate: 3000,
          passes: 2,
          pixel_size_mm: 0.1,
          threshold: 128,
          notes: "",
        },
      },
    },
  },
  阳极氧化铝: {
    aliases: [],
    thicknesses: {
      surface: {
        engrave: {
          raster: { laser_max_power: 800, feed_rate: 1200, passes: 1, pixel_size_mm: 0.08, notes: "" },
        },
      },
    },
  },
  新松木: {
    aliases: [],
    thicknesses: {
      3: {
        engrave: {
          raster: { laser_max_power: 450, feed_rate: 1800, passes: 1, pixel_size_mm: 0.1, notes: "借用「椴木」参考参数，还没试过" },
        },
      },
    },
  },
};

const REGISTERED_MACHINE = {
  id: "m-1",
  display_name: "工坊 10W",
  target: "192.0.2.10:23",
  addresses: [{ target: "192.0.2.10:23" }],
  laser_class: "diode_low",
  materials: {
    "椴木|3|outline": { laser_max_power: 400, feed_rate: 1900, passes: 1, updated_at: 1735000000 },
  },
};

test("纯逻辑：材料来源三态、详情四行、借用相近参数、格子视觉方向与编号、导入差异与诚实完成汇总", () => {
  // 1. 来源三态按真实数据判断
  assert.deepEqual(resolveMaterialListSource("椴木", SAMPLE_MATERIALS.椴木, REGISTERED_MACHINE), {
    kind: "machine",
    label: "这台机器试过",
  });
  assert.deepEqual(resolveMaterialListSource("椴木", SAMPLE_MATERIALS.椴木, null), {
    kind: "library",
    label: "通用推荐",
  });
  assert.deepEqual(resolveMaterialListSource("新松木", SAMPLE_MATERIALS.新松木, REGISTERED_MACHINE), {
    kind: "untested",
    label: "没试过",
  });

  // 2. 材料详情四行（表面通用隐藏切断）
  const woodRows = buildDetailPurposeRows({
    materialsMap: SAMPLE_MATERIALS,
    materialName: "椴木",
    thicknessKey: "3",
    registeredMachine: REGISTERED_MACHINE,
  });
  assert.deepEqual(woodRows.rows.map((r) => r.mode), ["outline", "raster", "photo", "cut"]);
  assert.equal(woodRows.rows[0].sourceTag, "这台机器试过");
  assert.equal(woodRows.rows[0].valueText, "40% · 1900");
  assert.equal(woodRows.rows[1].sourceTag, "通用推荐");
  const aluRows = buildDetailPurposeRows({
    materialsMap: SAMPLE_MATERIALS,
    materialName: "阳极氧化铝",
    thicknessKey: "surface",
    registeredMachine: REGISTERED_MACHINE,
  });
  assert.deepEqual(aluRows.rows.map((r) => r.mode), ["outline", "raster", "photo"]);

  // 3. 借用相近材料参数带未试过标记
  const borrowed = buildBorrowedMaterialPayload({
    name: "松木",
    thicknessMm: 3,
    sourceMaterialName: "椴木",
    sourceMaterialObj: SAMPLE_MATERIALS.椴木,
  });
  assert.ok(borrowed.payload);
  assert.match(borrowed.payload.notes, /还没试过/);
  assert.equal(borrowed.payload.laser_max_power, 450);

  // 4. 格子方向与板子一致（最大 row 在最上面），编号 cellNumber 和 index 绝对不变
  const cells = [
    { cell_number: 1, row: 1, column: 1, power: 100, speed: 500 },
    { cell_number: 2, row: 1, column: 2, power: 200, speed: 500 },
    { cell_number: 3, row: 2, column: 1, power: 100, speed: 1500 },
    { cell_number: 4, row: 2, column: 2, power: 200, speed: 1500 },
  ];
  const arranged = arrangeCellsForBoard(cells, { rows: 2, columns: 2, testType: "card" });
  assert.deepEqual(arranged.map((r) => r.rowIndex), [2, 1], "第 1 行渲染应为板子上方（row 2）");
  assert.deepEqual(arranged[0].cells.map((c) => c.cellNumber), [3, 4], "编号不变");
  assert.deepEqual(arranged[1].cells.map((c) => c.cellNumber), [1, 2], "底部一行编号仍为 1, 2");
  assert.deepEqual(arranged[0].cells.map((c) => c.index), [2, 3], "原始数组下标不变");

  // 5. 导入差异比对
  const diffMerge = diffImportedMaterialLibrary(
    SAMPLE_MATERIALS,
    { version: 1, materials: { 椴木: {}, 樱桃木: {} } },
    "merge",
  );
  assert.deepEqual(diffMerge.added, ["樱桃木"]);
  assert.deepEqual(diffMerge.updated, ["椴木"]);
  assert.deepEqual(diffMerge.removed, []);

  const diffReplace = diffImportedMaterialLibrary(
    SAMPLE_MATERIALS,
    { version: 1, materials: { 椴木: {}, 樱桃木: {} } },
    "replace",
  );
  assert.deepEqual(diffReplace.removed, ["阳极氧化铝", "新松木"]);

  // 6. 诚实汇总：只写实际更新项
  const doneOne = formatSavedTestBurnOutcome({
    material: "椴木",
    thickness: "3",
    updatedModes: ["涂满"],
    saveTo: "machine",
    machineName: "工坊 10W",
    paramsLine: "48% · 1800",
  });
  assert.match(doneOne.detail, /这次更新了：涂满/);
  assert.doesNotMatch(doneOne.detail, /描边|照片/);

  // 7. 试刻确认框必列全部安全要素；切缝写明会切穿材料
  assert.equal(formatEstimatedDuration(null), "未知");
  const cardDlg = buildTestBurnConfirmDialog({
    preview: {
      test_type: "card",
      material: "椴木",
      thickness_mm: 3,
      width_mm: 82,
      height_mm: 86,
      cell_count: 25,
      power_min: 100,
      power_max: 700,
      speed_min: 600,
      speed_max: 2400,
      time_estimate: { estimated_seconds: 150 },
      warnings: ["高功率可能焦边"],
    },
    targetLabel: "192.0.2.10:23",
    dryRunStatus: { active: true },
  });
  const cardItemMap = Object.fromEntries(cardDlg.items.map((i) => [i.label, i.value]));
  assert.equal(cardItemMap["目标设备"], "192.0.2.10:23");
  assert.equal(cardItemMap["尺寸"], "82 × 86 mm");
  assert.match(cardItemMap["功率范围"], /10% ~ 70%/);
  assert.match(cardItemMap["速度范围"], /600 ~ 2400/);
  assert.equal(cardItemMap["预计时间"], "约 2 分 30 秒");
  assert.match(cardItemMap["空跑状态"], /空跑中/);
  assert.match(cardDlg.warning.text, /护目镜/);
  assert.match(cardDlg.warning.text, /高功率可能焦边/);

  const kerfDlg = buildTestBurnConfirmDialog({
    preview: {
      wizard_pattern: true,
      test_type: "kerf",
      material: "椴木",
      thickness_mm: 3,
      width_mm: 20,
      height_mm: 20,
      square_mm: 20,
      cells: [{ power: 850, speed: 300, passes: 2 }],
      power_min: 850,
      power_max: 850,
      speed_min: 300,
      speed_max: 300,
      time_estimate: { estimated_seconds: 40 },
    },
    targetLabel: "192.0.2.10:23",
  });
  assert.match(kerfDlg.title, /会切穿材料/);
  assert.match(kerfDlg.warning.text, /会切穿材料/);
});

test("行为测试：useMaterialLibrary 读库失败停用写入、重试恢复；useMaterialCell 通用保存保留所有原字段", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const prevFetch = globalThis.fetch;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  let failBootstrap = true;
  const savedPayloads = [];
  globalThis.fetch = async (url, init = {}) => {
    const u = String(url);
    const body = init.body ? JSON.parse(init.body) : {};
    if (u.includes("/v1/material-lab/bootstrap")) {
      if (failBootstrap) {
        return new Response(JSON.stringify({ success: false, result: "库锁占用" }), { status: 500 });
      }
      return new Response(
        JSON.stringify({ success: true, result: { materials: { materials: SAMPLE_MATERIALS } } }),
        { status: 200 },
      );
    }
    if (u.includes("/api/material-lab/manage")) {
      savedPayloads.push(body);
      return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const server = await getViteSsrServer();
  const [{ useMaterialLibrary }, { useMaterialCell }] = await Promise.all([
    server.ssrLoadModule("/src/features/materials/useMaterialLibrary.js"),
    server.ssrLoadModule("/src/features/materials/useMaterialCell.js"),
  ]);

  let lib = null;
  let cell = null;
  function Probe() {
    lib = useMaterialLibrary();
    cell = useMaterialCell({
      materials: lib.materials,
      materialName: "椴木",
      thicknessKey: "3",
      mode: "raster",
      libraryReady: lib.ready,
      reloadLibrary: lib.reload,
      autoSyncOnSelectionChange: true,
    });
    return null;
  }

  const host = createHookHost(Probe);
  try {
    host.render({});
    await tick(40);
    assert.equal(lib.ready, false, "读库失败时 ready 必须为 false");
    assert.match(lib.error, /库锁占用/);

    // 读库失败时禁止写入
    const blockedSave = await cell.saveTo("library");
    assert.equal(blockedSave.ok, false);
    assert.equal(savedPayloads.length, 0, "读库失败时绝不发保存请求");
    const blockedImport = await lib.commitImportLibrary({ library: { version: 1, materials: {} }, importMode: "merge" });
    assert.equal(blockedImport.ok, false);
    assert.equal(savedPayloads.length, 0, "读库失败时绝不发导入请求");

    // 重试成功恢复
    failBootstrap = false;
    await lib.retry();
    await tick(40);
    assert.equal(lib.ready, true);
    assert.equal(cell.travelRate, 4200, "应读取通用库原 travel_rate");
    assert.equal(cell.threshold, 132, "应读取通用库原 threshold");
    assert.equal(cell.minPower, 15, "应读取通用库原 laser_min_power");
    assert.equal(cell.entryTitle, "精细木牌", "应读取通用库原 title");
    assert.equal(cell.notes, "常用浅色椴木", "应读取通用库原 notes");

    // 只改功率后保存通用库：其余字段必须原样带回，绝不被默认值覆盖
    cell.setMaxPower(500);
    await tick(20);
    const okSave = await cell.saveTo("library");
    assert.equal(okSave.ok, true);
    assert.equal(savedPayloads.length, 1);
    assert.equal(savedPayloads[0].laser_max_power, 500);
    assert.equal(savedPayloads[0].laser_min_power, 15, "laser_min_power 必须原样带回");
    assert.equal(savedPayloads[0].travel_rate, 4200, "travel_rate 必须原样带回");
    assert.equal(savedPayloads[0].threshold, 132, "threshold 必须原样带回");
    assert.equal(savedPayloads[0].title, "精细木牌", "title 必须原样带回");
    assert.equal(savedPayloads[0].notes, "常用浅色椴木", "notes 必须原样带回");
    assert.deepEqual(savedPayloads[0].aliases, ["木牌", "basswood"], "aliases 必须原样带回");
  } finally {
    host.unmount();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
    globalThis.fetch = prevFetch;
  }
});

test("安全行为测试：useTestBurn 过期拦截、确认期改参/急停拦截、status 0 轮询、关弹层恢复、选格按记录写回", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const prevFetch = globalThis.fetch;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const calls = [];
  let sendBehavior = "ok";
  let statusBehavior = "running";
  let previewSeq = 0;

  globalThis.fetch = async (url, init = {}) => {
    const u = String(url);
    const body = init.body ? JSON.parse(init.body) : {};
    calls.push({ url: u, body });
    if (u.includes("/api/material-lab/preview")) {
      previewSeq += 1;
      return new Response(
        JSON.stringify({
          success: true,
          result: {
            calibration_id: `cal-${previewSeq}`,
            material: body.material,
            thickness_mm: body.thickness_mm,
            test_type: body.test_type || "card",
            laser_mode: body.laser_mode || "engrave",
            engraving_mode: body.engraving_mode || "raster",
            width_mm: 82,
            height_mm: 86,
            rows: 2,
            columns: 2,
            cell_count: 4,
            power_min: 100,
            power_max: 700,
            speed_min: 600,
            speed_max: 2400,
            time_estimate: { estimated_seconds: 145 },
            cells: [
              { cell_number: 1, row: 1, column: 1, power: 200, speed: 600, passes: 1 },
              { cell_number: 2, row: 1, column: 2, power: 500, speed: 600, passes: 1 },
              { cell_number: 3, row: 2, column: 1, power: 200, speed: 2400, passes: 1 },
              { cell_number: 4, row: 2, column: 2, power: 500, speed: 2400, passes: 1 },
            ],
          },
        }),
        { status: 200 },
      );
    }
    if (u.includes("/api/material-lab/send")) {
      if (sendBehavior === "timeout0") {
        throw new TypeError("network down");
      }
      return new Response(
        JSON.stringify({
          success: true,
          result: { send_result: { running: true, total_lines: 100, target: "192.0.2.10:23" } },
        }),
        { status: 200 },
      );
    }
    if (u.includes("/api/material-lab/status")) {
      if (statusBehavior === "completed") {
        return new Response(
          JSON.stringify({
            success: true,
            result: {
              calibration_id: body.calibration_id,
              material: "椴木",
              thickness_mm: 3,
              test_type: "card",
              laser_mode: "engrave",
              engraving_mode: "raster",
              status: "completed",
              cells: [
                { cell_number: 1, row: 1, column: 1, power: 200, speed: 600, passes: 1 },
                { cell_number: 2, row: 1, column: 2, power: 500, speed: 600, passes: 1 },
              ],
              send_result: { status: "completed", running: false, lines_sent: 100, total_lines: 100, target: "192.0.2.10:23" },
            },
          }),
          { status: 200 },
        );
      }
      return new Response(
        JSON.stringify({
          success: true,
          result: {
            calibration_id: body.calibration_id,
            material: "椴木",
            thickness_mm: 3,
            test_type: "card",
            laser_mode: "engrave",
            engraving_mode: "raster",
            status: "sending",
            cells: [{ cell_number: 1, row: 1, column: 1, power: 200, speed: 600, passes: 1 }],
            send_result: { status: "sending", running: true, lines_sent: 35, total_lines: 100, target: "192.0.2.10:23" },
          },
        }),
        { status: 200 },
      );
    }
    if (u.includes("/api/material-lab/select-cell")) {
      return new Response(JSON.stringify({ success: true, result: { selected_cell: { surface: false } } }), { status: 200 });
    }
    if (u.includes("/api/safe-action")) {
      return new Response(JSON.stringify({ success: true, result: { stopped: true } }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const server = await getViteSsrServer();
  const [{ useTestBurn }, appDialog, estopBus] = await Promise.all([
    server.ssrLoadModule("/src/features/materials/useTestBurn.js"),
    server.ssrLoadModule("/src/appDialog.js"),
    server.ssrLoadModule("/src/estopBus.js"),
  ]);

  let pendingDialog = null;
  const unsubDlg = appDialog.subscribe((dlg) => {
    pendingDialog = dlg;
  });

  const machine = {
    form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.10",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.10:23",
    targetKey: "network:192.0.2.10:23",
    connected: true,
    registeredMachine: REGISTERED_MACHINE,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };
  const connStatus = { connected: true, targetKey: "network:192.0.2.10:23" };

  let burn = null;
  function BurnProbe({ material = "椴木", thickness = "3", machineObj = machine }) {
    burn = useTestBurn({
      machine: machineObj,
      connectionStatus: connStatus,
      materials: SAMPLE_MATERIALS,
      material,
      thickness,
      defaultTestType: "card",
      restoreActive: true,
    });
    return null;
  }

  const host = createHookHost(BurnProbe);
  try {
    host.render({ material: "椴木", thickness: "3" });
    await tick(20);

    // 1. 生成预览
    const gen = await burn.generate();
    assert.equal(gen?.record?.calibration_id, "cal-1");
    await tick(20);
    assert.equal(burn.stale, false);

    // 2. 确认框打开期间用户改了材料 → 确认返回后必须拦截，绝不发送
    const sendPromise1 = burn.confirmAndSend();
    await tick(10);
    assert.ok(pendingDialog, "发送前必须先弹确认框");
    host.render({ material: "阳极氧化铝", thickness: "surface" });
    await tick(10);
    assert.equal(burn.stale, true, "切材料后旧测试图立即过期");
    appDialog.resolveDialog(pendingDialog.id, true);
    const res1 = await sendPromise1;
    assert.equal(res1.reason, "stale_during_confirm");
    assert.equal(calls.filter((c) => c.url.includes("/api/material-lab/send")).length, 0, "过期不得发送");
    appDialog.resetDialogs();

    // 3. 切回椴木、重新生成，确认框开着期间按下急停 → 即使确认也绝不发送
    host.render({ material: "椴木", thickness: "3" });
    await tick(10);
    await burn.generate();
    await tick(10);
    const sendPromise2 = burn.confirmAndSend();
    await tick(10);
    assert.ok(pendingDialog);
    const dlgId = pendingDialog.id;
    estopBus.announceEstopPressed();
    appDialog.resolveDialog(dlgId, true);
    const res2 = await sendPromise2;
    assert.equal(res2.reason, "estop");
    assert.equal(calls.filter((c) => c.url.includes("/api/material-lab/send")).length, 0, "急停后不得发送");

    // 4. 正常确认发送 → 写 sessionStorage 并开始轮询；急停不弹确认直发 0x18
    const sendPromise3 = burn.confirmAndSend();
    await tick(10);
    appDialog.resolveDialog(pendingDialog.id, true);
    const res3 = await sendPromise3;
    assert.equal(res3.ok, true);
    assert.equal(calls.filter((c) => c.url.includes("/api/material-lab/send")).length, 1);

    // 触发急停：零确认直接下发 0x18
    appDialog.resetDialogs();
    await burn.stop();
    const estopCalls = calls.filter((c) => c.url.includes("/api/safe-action") && c.body.action === "emergency_stop");
    assert.ok(estopCalls.length >= 1, "停止必须直接发 emergency_stop 0x18");
    assert.equal(estopCalls[0].body.confirmed, true);

    // 5. 模拟关掉弹层（卸载）再重开（重挂载）：能接上正在刻的那块 cal-2
    host.unmount();
    statusBehavior = "running";
    const host2 = createHookHost(BurnProbe);
    try {
      host2.render({ material: "阳极氧化铝", thickness: "surface" });
      await tick(60);
      assert.equal(burn.matrixId, "cal-2", "重开弹层必须接回正在刻的 calibration_id");
      assert.equal(burn.running, true, "正在刻的任务重开后保持 running 状态");

      // 6. 选格保存：当前页面选的是 阳极氧化铝/surface，但写回必须是测试记录里的 椴木 3 mm！
      const saveCellRes = await burn.saveBestCell(0, { saveTo: "machine" });
      assert.equal(saveCellRes.ok, true);
      const selectReq = calls.find((c) => c.url.includes("/api/material-lab/select-cell"));
      assert.ok(selectReq);
      assert.equal(selectReq.body.material, "椴木", "选格保存必须写回测试记录里的材料");
      assert.equal(selectReq.body.thickness_mm, 3, "选格保存必须写回测试记录里的厚度");
      assert.equal(selectReq.body.save_to, "machine");
    } finally {
      host2.unmount();
    }
  } finally {
    unsubDlg();
    appDialog.resetDialogs();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
    globalThis.fetch = prevFetch;
  }
});

test("安全行为测试：useCardReading 上传带 purpose=card、409 跨机确认重发；useFineCalibration 按来源条目写回与清除工时", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const prevFetch = globalThis.fetch;
  const win = makeWindow();
  win.localStorage.setItem("laser-forge-conn-mode", "network");
  win.localStorage.setItem("laser-forge-host", "192.0.2.10");
  win.localStorage.setItem("laser-forge-telnet-port", "23");
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const reqs = [];
  let mismatchOnce = true;
  globalThis.fetch = async (url, init = {}) => {
    const u = String(url);
    let body = {};
    if (typeof init.body === "string") {
      try {
        body = JSON.parse(init.body);
      } catch {
        body = {};
      }
    }
    reqs.push({ url: u, body });

    if (u.includes("/api/machines") && (!init.method || init.method === "GET")) {
      return new Response(JSON.stringify({ success: true, result: { machines: [REGISTERED_MACHINE] } }), { status: 200 });
    }
    if (u.includes("/api/material-lab/status")) {
      return new Response(
        JSON.stringify({
          success: true,
          result: {
            calibration_id: "card-99",
            material: "椴木",
            thickness_mm: 3,
            surface_entry: false,
            rows: 1,
            columns: 2,
            cells: [
              { cell_number: 1, row: 1, column: 1, power: 400, speed: 1800, passes: 1 },
              { cell_number: 2, row: 1, column: 2, power: 600, speed: 1800, passes: 1 },
            ],
          },
        }),
        { status: 200 },
      );
    }
    if (u.includes("/api/upload/raw")) {
      return new Response(JSON.stringify({ success: true, result: { file_path: "uploads/card_1.jpg" } }), { status: 200 });
    }
    if (u.includes("/api/material-lab/read-card")) {
      return new Response(
        JSON.stringify({
          success: true,
          result: {
            calibration_id: "card-99",
            material: "椴木",
            thickness_mm: 3,
            cells: [
              { cell_number: 1, power: 400, speed: 1800, darkness: 0.45 },
              { cell_number: 2, power: 600, speed: 1800, darkness: 0.72 },
            ],
            recommendations: {
              raster: { cell_number: 2, laser_max_power: 600, feed_rate: 1800, passes: 1, darkness: 0.72, met_target: true },
              photo: { cell_number: 1, laser_max_power: 400, feed_rate: 1800, passes: 1, darkness: 0.45, midtone_gamma: 1.15, met_target: true },
            },
            quality: { confidence: "high", summary: "良好" },
          },
        }),
        { status: 200 },
      );
    }
    if (u.includes("/api/material-lab/select-cell")) {
      if (mismatchOnce) {
        mismatchOnce = false;
        return new Response(
          JSON.stringify({
            success: false,
            result: "这张卡是在另一台机器上烧的，确定存到这台机器？",
            detail: { error_code: "card_machine_mismatch" },
          }),
          { status: 409 },
        );
      }
      return new Response(JSON.stringify({ success: true, result: { machines: [REGISTERED_MACHINE] } }), { status: 200 });
    }
    if (u.includes("/api/machines") && init.method === "POST") {
      return new Response(JSON.stringify({ success: true, result: { machines: [REGISTERED_MACHINE] } }), { status: 200 });
    }
    if (u.includes("/api/material-lab/manage")) {
      return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    }
    if (u.includes("/api/time-calibration")) {
      return new Response(JSON.stringify({ success: true, result: { targets: [] } }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const server = await getViteSsrServer();
  const [{ useCardReading }, { useFineCalibration }, appDialog, fillOpts] = await Promise.all([
    server.ssrLoadModule("/src/features/materials/useCardReading.js"),
    server.ssrLoadModule("/src/features/materials/useFineCalibration.js"),
    server.ssrLoadModule("/src/appDialog.js"),
    server.ssrLoadModule("/src/fillOptions.js"),
  ]);

  const unsubDlg = appDialog.subscribe((dlg) => {
    if (dlg) appDialog.resolveDialog(dlg.id, true);
  });

  let cardHook = null;
  let calHook = null;
  const kerfPattern = {
    wizard_pattern: true,
    test_type: "kerf",
    material: "椴木",
    thickness_mm: 5,
    matched_thickness_mm: 3,
    square_mm: 20,
    cells: [{ power: 850, speed: 300, passes: 2 }],
  };

  function CombinedProbe() {
    cardHook = useCardReading({
      connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23", machine: REGISTERED_MACHINE },
      calibrationId: "card-99",
      autoLoadList: false,
    });
    calHook = useFineCalibration({
      material: "胡桃木",
      thickness: "5",
      patternPreview: kerfPattern,
      activeStep: "kerf",
    });
    return null;
  }

  const host = createHookHost(CombinedProbe);
  try {
    host.render({});
    await tick(40);

    // 1. 拍照读卡上传必带 purpose=card
    const fakePhoto = new Blob(["jpg"], { type: "image/jpeg" });
    fakePhoto.name = "card.jpg";
    const readRes = await cardHook.readPhoto(fakePhoto);
    assert.ok(readRes);
    assert.ok(reqs.some((r) => r.url.includes("/api/upload/raw") && r.url.includes("purpose=card")), "上传必须带 purpose=card");
    await tick(20);

    // 2. 保存顺序：先 select-cell（遇 409 弹确认带 confirm_other_machine: true 重试），再 /api/machines 存照片
    const saveRes = await cardHook.save();
    assert.equal(saveRes.outcome.anySaved, true);
    const writeReqs = reqs.filter((r) => r.url.includes("/api/material-lab/select-cell") || (r.url.includes("/api/machines") && r.body.action === "set_material_params"));
    assert.equal(writeReqs.length, 3);
    assert.equal(writeReqs[0].body.confirm_other_machine, undefined);
    assert.equal(writeReqs[1].body.confirm_other_machine, true, "409 确认后必须带 confirm_other_machine: true 重发");
    assert.equal(writeReqs[2].body.mode, "photo", "照片必须在雕刻之后单独保存");

    // 3. 精细校准切缝保存写回图案来源条目（椴木 3 mm），而不是当前选中的胡桃木 5 mm
    const kerfOk = await calHook.saveKerf(kerfPattern, "19.70");
    assert.equal(kerfOk, true);
    const layerSave = reqs.find((r) => r.url.includes("/api/material-lab/manage") && r.body.action === "save_layer_options");
    assert.ok(layerSave);
    assert.equal(layerSave.body.material, "椴木", "切缝必须写回图案来源材料");
    assert.equal(layerSave.body.thickness_mm, 3, "切缝必须写回图案 matched_thickness_mm");
    assert.equal(layerSave.body.cut_options.kerf_mm, 0.15);

    // 4. 清除工时校准派发事件
    let timeEventFired = false;
    win.addEventListener(fillOpts.TIME_CALIBRATION_CHANGED_EVENT, () => {
      timeEventFired = true;
    });
    const resetOk = await calHook.resetTime();
    assert.equal(resetOk, true);
    assert.equal(timeEventFired, true, "清除工时校准必须派发 moss:time-calibration-changed");
  } finally {
    host.unmount();
    unsubDlg();
    appDialog.resetDialogs();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
    globalThis.fetch = prevFetch;
  }
});

test("【安全】第 4 条回归：试刻确认框默认焦点在取消、handleSendMatrix 异常按结果未知保急停并继续轮询、主界面大白话无行话", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const prevFetch = globalThis.fetch;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const server = await getViteSsrServer();
  const [{ useTestBurn, buildTestBurnConfirmDialog: buildDlg }, appDialog, inFlight] = await Promise.all([
    server.ssrLoadModule("/src/features/materials/useTestBurn.js"),
    server.ssrLoadModule("/src/appDialog.js"),
    server.ssrLoadModule("/src/app/inFlightTargets.js"),
  ]);
  inFlight.clearInFlightTargets();

  // 1) buildTestBurnConfirmDialog 必须设 defaultFocus: "cancel"，防止回车直接出光，且不含行话 G92 / S / F
  const cardDlg = buildDlg({
    preview: {
      test_type: "card",
      material: "椴木",
      thickness_mm: 3,
      width_mm: 82,
      height_mm: 86,
      cell_count: 25,
      power_min: 150,
      power_max: 700,
      speed_min: 600,
      speed_max: 2400,
      time_estimate: { estimated_seconds: 150 },
    },
    targetLabel: "192.0.2.10:23",
  });
  assert.equal(cardDlg.defaultFocus, "cancel", "试刻确认框默认焦点必须在取消");
  assert.equal(
    appDialog.enterKeyOutcome({ kind: "confirm", defaultFocus: cardDlg.defaultFocus }, ""),
    "focus-cancel",
    "焦点不在按钮上时按回车必须拉回取消而非直接出光",
  );
  const allItemText = cardDlg.items.map((i) => `${i.label}:${i.value}`).join("\n");
  assert.doesNotMatch(allItemText, /G92 X0 Y0/, "确认框起点不再显示行话 G92 X0 Y0");
  assert.doesNotMatch(allItemText, /S150~S700/, "确认框功率不再显示行话 S150~S700");

  const kerfDlg = buildDlg({
    preview: {
      wizard_pattern: true,
      test_type: "kerf",
      material: "椴木",
      thickness_mm: 3,
      width_mm: 20,
      height_mm: 20,
      square_mm: 20,
      cells: [{ power: 850, speed: 300, passes: 2 }],
      power_min: 850,
      power_max: 850,
      speed_min: 300,
      speed_max: 300,
      time_estimate: { estimated_seconds: 40 },
    },
    targetLabel: "192.0.2.10:23",
  });
  assert.equal(kerfDlg.defaultFocus, "cancel", "切缝确认框默认焦点必须在取消");
  assert.doesNotMatch(kerfDlg.items.map((i) => i.value).join("\n"), /\bS850\b|\bF300\b/, "切缝测试说明不显示行话 S/F");

  // 2) handleSendMatrix 发出请求后 catch 到异常：必须与 status 0 一样按结果未知继续跟踪，绝不结清急停目标、绝不报失败
  let statusMode = "sending";
  let pendingDialog = null;
  const unsubDlg = appDialog.subscribe((dlg) => {
    pendingDialog = dlg;
  });

  const postJsonStub = async (url, body) => {
    if (url === "/api/material-lab/preview") {
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: "cal-throw-1",
            material: body.material,
            thickness_mm: body.thickness_mm,
            test_type: body.test_type || "card",
            wizard_pattern: body.test_type === "kerf",
            laser_mode: body.test_type === "kerf" ? "cut" : "engrave",
            engraving_mode: body.test_type === "kerf" ? "" : "raster",
            width_mm: 82,
            height_mm: 86,
            rows: 2,
            columns: 2,
            cell_count: 4,
            power_min: 150,
            power_max: 700,
            speed_min: 600,
            speed_max: 2400,
            time_estimate: { estimated_seconds: 120 },
            cells: [{ cell_number: 1, row: 1, column: 1, power: 200, speed: 600, passes: 1 }],
          },
        },
      };
    }
    if (url === "/api/material-lab/send") {
      throw new TypeError("socket hang up after write");
    }
    if (url === "/api/material-lab/status") {
      const done = statusMode === "completed";
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: body.calibration_id,
            material: "椴木",
            thickness_mm: 3,
            test_type: "card",
            status: done ? "completed" : "sending",
            send_result: {
              status: done ? "completed" : "sending",
              running: !done,
              lines_sent: done ? 100 : 42,
              total_lines: 100,
              target: "192.0.2.10:23",
            },
          },
        },
      };
    }
    return { ok: true, status: 200, data: { success: true, result: {} } };
  };

  const machine = {
    form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.10",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.10:23",
    targetKey: "network:192.0.2.10:23",
    connected: true,
    registeredMachine: REGISTERED_MACHINE,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };

  let burn = null;
  function ThrowProbe() {
    burn = useTestBurn({
      machine,
      connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23" },
      materials: SAMPLE_MATERIALS,
      material: "椴木",
      thickness: "3",
      defaultTestType: "card",
      restoreActive: true,
      postJsonFn: postJsonStub,
    });
    return null;
  }

  const host = createHookHost(ThrowProbe);
  try {
    host.render({});
    await tick(20);

    // 验证向导生成文案不含行话“向导测试已生成”
    await burn.generateWizardPattern({ material: "椴木", thickness_mm: 3, test_type: "kerf" });
    await tick(20);
    assert.doesNotMatch(burn.matrixStatus, /向导测试已生成/, "向导生成文案不得含行话“向导测试已生成”");

    // 生成普通测试卡并触发发送异常
    await burn.generate();
    await tick(20);
    const sendPromise = burn.confirmAndSend();
    await tick(15);
    assert.ok(pendingDialog, "应弹出试刻确认框");
    assert.equal(pendingDialog.defaultFocus, "cancel", "实际弹出的试刻确认框默认焦点必须在取消");
    appDialog.resolveDialog(pendingDialog.id, true);
    const sendRes = await sendPromise;
    await tick(20);

    assert.equal(sendRes.ok, true, "发送异常按结果未知跟踪，不伪报失败");
    assert.equal(burn.running, true, "发送异常后必须保持 running 跟踪态");
    assert.equal(burn.matrixSendState?.connectionLost, true, "发送异常后必须标记结果未知");
    assert.deepEqual(
      inFlight.inFlightContexts().map((x) => x.jobId),
      ["cal-throw-1"],
      "发送异常绝不能结清急停目标",
    );

    // 轮询拿到进行中进度：大白话不含“正在逐行下发”
    await tick(900);
    assert.doesNotMatch(burn.matrixStatus, /正在逐行下发/, "进行中状态不得含行话“正在逐行下发”");

    // 轮询拿到完成终态：大白话提示“刻好了，挑一格最好看的”，并结清急停目标
    statusMode = "completed";
    await tick(1100);
    assert.equal(burn.matrixStatus, "刻好了，挑一格最好看的");
    assert.deepEqual(inFlight.inFlightContexts(), [], "试刻完成后必须结清急停目标");
  } finally {
    host.unmount();
    unsubDlg();
    appDialog.resetDialogs();
    inFlight.clearInFlightTargets();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
    globalThis.fetch = prevFetch;
  }
});

test("【安全】回归：外壳传入 testBurn 时 TestBurnSheet / FineCalibrationPage 不再建第二份急停实例，且恢复在途试刻使用 sr.target", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const prevFetch = globalThis.fetch;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const server = await getViteSsrServer();
  const estopMod = await server.ssrLoadModule("/src/estopBus.js");
  const inFlightMod = await server.ssrLoadModule("/src/app/inFlightTargets.js");
  const { useTestBurn, ACTIVE_TEST_BURN_STORAGE_KEY } = await server.ssrLoadModule("/src/features/materials/useTestBurn.js");
  const { TestBurnSheet } = await server.ssrLoadModule("/src/features/materials/TestBurnSheet.jsx");
  const { FineCalibrationPage } = await server.ssrLoadModule("/src/features/materials/FineCalibrationPage.jsx");

  const statusPosts = [];
  const estopPosts = [];
  globalThis.fetch = async (url, init = {}) => {
    const u = String(url);
    const body = init.body ? JSON.parse(init.body) : {};
    if (u.includes("/api/material-lab/status")) {
      statusPosts.push(body);
      return new Response(
        JSON.stringify({
          success: true,
          result: {
            calibration_id: body.calibration_id,
            material: "椴木",
            thickness_mm: 3,
            test_type: "card",
            status: "sending",
            send_result: {
              status: "sending",
              running: true,
              lines_sent: 15,
              total_lines: 100,
              target: "192.0.2.88:23",
            },
          },
        }),
        { status: 200 },
      );
    }
    if (u.includes("/api/safe-action")) {
      estopPosts.push(body);
      return new Response(JSON.stringify({ success: true, result: "0x18 已写出" }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: { targets: [] } }), { status: 200 });
  };

  // 本地表单存的是另一台旧设备 192.0.2.99:23，且当前未连接机器
  const formMachine = {
    form: { connection_mode: "network", network_host: "192.0.2.99", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.99",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.99:23",
    targetKey: "network:192.0.2.99:23",
    connected: false,
    registeredMachine: null,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };
  const sharedLibrary = {
    materials: SAMPLE_MATERIALS,
    readOnly: false,
    reload: async () => null,
  };

  let shellBurn = null;
  function ShellBurnProbe() {
    shellBurn = useTestBurn({
      machine: formMachine,
      connectionStatus: { connected: false, summary: "未连接" },
      materials: sharedLibrary.materials,
      material: "椴木",
      thickness: "3",
      defaultTestType: "card",
      restoreActive: false,
      active: false,
    });
    return null;
  }

  inFlightMod.clearInFlightTargets();
  const shellHost = createHookHost(ShellBurnProbe);
  let sheetHost = null;
  let sheetChildHost = null;
  let fineHost = null;
  let fineChildHost = null;
  try {
    win.sessionStorage.setItem(
      ACTIVE_TEST_BURN_STORAGE_KEY,
      JSON.stringify({ calibrationId: "cal-restore-1", material: "椴木", thickness: "3", mode: "raster", testType: "card", running: true }),
    );
    shellHost.render({});
    await tick(20);

    // 场景 A：外壳已传 testBurn(active=false) 且弹层未打开，挂载 TestBurnSheet 绝不能建第二份急停/恢复实例
    const sheetProps = {
      open: false,
      material: "椴木",
      thickness: "3",
      connectionStatus: { connected: false, summary: "未连接" },
      library: sharedLibrary,
      machine: formMachine,
      testBurn: shellBurn,
    };
    sheetHost = createHookHost(TestBurnSheet);
    const sheetEl = sheetHost.render(sheetProps);
    if (sheetEl && typeof sheetEl.type === "function") {
      sheetChildHost = createHookHost(sheetEl.type);
      sheetChildHost.render(sheetEl.props);
    }
    await tick(30);
    assert.equal(statusPosts.length, 0, "外壳已传 testBurn 时，关闭的 TestBurnSheet 绝不得私自建第二份去恢复任务");
    const claimedClosed = estopMod.requestEmergencyStop(win);
    await tick(30);
    assert.equal(claimedClosed, false, "未连接且弹层未开时，TestBurnSheet 绝不得抢着认领急停");
    assert.equal(estopPosts.length, 0, "未连接时绝不得按旧表单地址发 0x18");

    // 场景 B：挂载 FineCalibrationPage 并传入外壳 testBurn(active=false)，同样不得建第二份急停/恢复实例
    const fineProps = {
      connectionStatus: { connected: false, summary: "未连接" },
      library: sharedLibrary,
      machine: formMachine,
      testBurn: shellBurn,
    };
    fineHost = createHookHost(FineCalibrationPage);
    const fineEl = fineHost.render(fineProps);
    if (fineEl && typeof fineEl.type === "function") {
      fineChildHost = createHookHost(fineEl.type);
      fineChildHost.render(fineEl.props);
    }
    await tick(30);
    assert.equal(statusPosts.length, 0, "外壳已传 testBurn 时，FineCalibrationPage 绝不得私自建第二份去恢复任务");
    const claimedFineCal = estopMod.requestEmergencyStop(win);
    await tick(30);
    assert.equal(claimedFineCal, false, "FineCalibrationPage 传入外部 testBurn 时绝不得私自注册第二份急停");
    assert.equal(estopPosts.length, 0);

    // 场景 C（第 7 条）：显式恢复在途试刻时，急停目标必须取记录里的 sr.target（192.0.2.88:23），绝不用当前表单（192.0.2.99:23）
    await shellBurn.restoreFromStorage();
    await tick(30);
    const tracked = inFlightMod.inFlightContexts();
    assert.equal(tracked.length, 1);
    assert.equal(tracked[0].jobId, "cal-restore-1");
    assert.deepEqual(
      tracked[0].target,
      { connection_mode: "network", host: "192.0.2.88", telnet_port: 23 },
      "恢复在途试刻必须用 sr.target，绝不能用当前表单地址 192.0.2.99:23",
    );
  } finally {
    fineChildHost?.unmount();
    fineHost?.unmount();
    sheetChildHost?.unmount();
    sheetHost?.unmount();
    shellHost.unmount();
    inFlightMod.clearInFlightTargets();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
    globalThis.fetch = prevFetch;
  }
});

test("【安全】试刻空跑确认框防真出光：确认框开着期间空跑关闭必须拦截，保持空跑则带 require_dry_run: true", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const server = await getViteSsrServer();
  const appDialog = await server.ssrLoadModule("/src/appDialog.js");
  const inFlight = await server.ssrLoadModule("/src/app/inFlightTargets.js");
  const { useTestBurn } = await server.ssrLoadModule("/src/features/materials/useTestBurn.js");

  const sendPosts = [];
  const postJsonStub = async (url, body) => {
    if (url === "/api/material-lab/preview") {
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: "cal-dry-guard-1",
            material: "椴木",
            thickness_mm: 3,
            test_type: "card",
            laser_mode: "engrave",
            engraving_mode: "raster",
            width_mm: 82,
            height_mm: 86,
            rows: 2,
            columns: 2,
            cell_count: 4,
            power_min: 150,
            power_max: 700,
            speed_min: 600,
            speed_max: 2400,
            time_estimate: { estimated_seconds: 120 },
            cells: [{ cell_number: 1, row: 1, column: 1, power: 200, speed: 600, passes: 1 }],
          },
        },
      };
    }
    if (url === "/api/material-lab/send") {
      sendPosts.push(body);
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: body.calibration_id,
            status: "sending",
            send_result: { running: true, lines_sent: 0, total_lines: 100, target: "192.0.2.10:23", dry_run: true },
          },
        },
      };
    }
    if (url === "/api/material-lab/status") {
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: body.calibration_id,
            status: "completed",
            send_result: { running: false, lines_sent: 100, total_lines: 100, target: "192.0.2.10:23" },
          },
        },
      };
    }
    return { ok: true, status: 200, data: { success: true, result: {} } };
  };

  const machine = {
    form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.10",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.10:23",
    targetKey: "network:192.0.2.10:23",
    connected: true,
    registeredMachine: REGISTERED_MACHINE,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };

  let burn = null;
  function DryBurnProbe({ dryRunStatus }) {
    burn = useTestBurn({
      machine,
      connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23" },
      dryRunStatus,
      materials: SAMPLE_MATERIALS,
      material: "椴木",
      thickness: "3",
      defaultTestType: "card",
      restoreActive: false,
      postJsonFn: postJsonStub,
    });
    return null;
  }

  let currentDialog = null;
  const unsub = appDialog.subscribe((dlg) => {
    currentDialog = dlg;
  });
  const host = createHookHost(DryBurnProbe);
  inFlight.clearInFlightTargets();
  try {
    host.render({ dryRunStatus: { enabled: true, remaining_seconds: 12 } });
    await tick(20);
    await burn.generate();
    await tick(20);

    // 1) 空跑开着弹确认框，确认前空跑被关掉 -> 必须拦截不发 /api/material-lab/send
    const p1 = burn.confirmAndSend();
    await tick(15);
    assert.ok(currentDialog && currentDialog.kind === "confirm", "应弹出试刻空跑确认框");
    host.render({ dryRunStatus: { enabled: false, remaining_seconds: 0 } });
    appDialog.resolveDialog(currentDialog.id, true);
    const r1 = await p1;
    await tick(15);
    assert.equal(r1?.ok, false, "确认期间空跑关闭必须作废试刻发送");
    assert.equal(r1?.reason, "dry_run_changed");
    assert.equal(sendPosts.length, 0, "空跑关闭后绝不得发出 /api/material-lab/send");
    assert.match(burn.matrixStatus, /空跑/);
    // 关闭提示弹窗
    if (appDialog.getCurrentDialog()) appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);

    // 2) 空跑保持开启 -> 确认后发出 /api/material-lab/send 必须带 require_dry_run: true
    host.render({ dryRunStatus: { enabled: true, remaining_seconds: 600 } });
    const p2 = burn.confirmAndSend();
    await tick(15);
    assert.ok(currentDialog && currentDialog.kind === "confirm");
    appDialog.resolveDialog(currentDialog.id, true);
    const r2 = await p2;
    assert.equal(r2?.ok, true);
    assert.equal(sendPosts.length, 1);
    assert.equal(sendPosts[0].require_dry_run, true, "空跑确认试刻必须携带 require_dry_run: true");
  } finally {
    host.unmount();
    unsub();
    appDialog.resetDialogs();
    inFlight.clearInFlightTargets();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
  }
});

test("【安全】试刻请求无回音时按 launch_id 核实：排队/建连/unknown 均不解锁，后端原子作废后才结清并恢复重试", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const server = await getViteSsrServer();
  const appDialog = await server.ssrLoadModule("/src/appDialog.js");
  const inFlight = await server.ssrLoadModule("/src/app/inFlightTargets.js");
  const { useTestBurn } = await server.ssrLoadModule("/src/features/materials/useTestBurn.js");

  let pollFetch = null;
  let pollCallback = null;
  let pollStopped = false;
  let launchStatusPhase = "connecting";
  const sentRequests = [];
  const postJsonStub = async (url, body) => {
    sentRequests.push({ url, body });
    if (url === "/api/material-lab/preview") {
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: "cal-not-sent-1",
            material: "椴木",
            thickness_mm: 3,
            test_type: "card",
            laser_mode: "engrave",
            engraving_mode: "raster",
            width_mm: 82,
            height_mm: 86,
            rows: 2,
            columns: 2,
            cell_count: 4,
            power_min: 150,
            power_max: 700,
            speed_min: 600,
            speed_max: 2400,
            time_estimate: { estimated_seconds: 120 },
            cells: [{ cell_number: 1, row: 1, column: 1, power: 200, speed: 600, passes: 1 }],
          },
        },
      };
    }
    if (url === "/api/material-lab/send") {
      return { ok: false, status: 0, data: null };
    }
    if (url === "/api/launches/void") {
      return {
        ok: true,
        status: 200,
        data: { success: true, result: { launch_id: body?.launch_id, state: "voided", voided: true } },
      };
    }
    return {
      ok: true,
      status: 200,
      data: {
        success: true,
        result: {
          calibration_id: body?.calibration_id,
          status: "prepared",
          launch: { launch_id: body?.launch_id, state: launchStatusPhase, voided: false },
        },
      },
    };
  };

  const machine = {
    form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.10",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.10:23",
    targetKey: "network:192.0.2.10:23",
    connected: true,
    registeredMachine: REGISTERED_MACHINE,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };

  let burn = null;
  function NotStartedProbe() {
    burn = useTestBurn({
      machine,
      connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23" },
      materials: SAMPLE_MATERIALS,
      material: "椴木",
      thickness: "3",
      defaultTestType: "card",
      restoreActive: false,
      postJsonFn: postJsonStub,
      startJobPollingFn: (req, onRes) => {
        pollStopped = false;
        pollFetch = req;
        pollCallback = onRes;
        return () => {
          pollStopped = true;
        };
      },
    });
    return null;
  }

  const unsub = appDialog.subscribe(() => {});
  const host = createHookHost(NotStartedProbe);
  inFlight.clearInFlightTargets();
  try {
    host.render({});
    await tick(20);
    await burn.generate();
    await tick(20);

    const pSend = burn.confirmAndSend();
    await tick(15);
    appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
    await pSend;
    await tick(15);

    const sendCall = sentRequests.find((r) => r.url === "/api/material-lab/send");
    assert.match(sendCall?.body?.launch_id || "", /^lnch-\d+-[a-z0-9_-]+$/i, "试刻请求必须带 launch_id");
    const launchId = sendCall.body.launch_id;

    assert.equal(burn.running, true);
    assert.deepEqual(inFlight.inFlightContexts().map((x) => x.jobId), ["cal-not-sent-1"]);

    // 1. 后端处于 connecting / waiting_approval：即使状态仍是 prepared，也绝不解锁
    for (const phase of ["connecting", "waiting_approval"]) {
      launchStatusPhase = phase;
      const r = await pollFetch();
      pollCallback(r);
      await tick(15);
      assert.equal(burn.running, true, `${phase} 期间绝不能解除试刻锁定`);
      assert.equal(pollStopped, false);
      assert.match(burn.matrixStatus, /状态未知/);
    }

    // 2. 查不到/断连维持结果未知
    pollCallback({ ok: false, status: 0, data: null });
    await tick(15);
    assert.equal(burn.running, true);

    // 3. 后端答 unknown -> 自动调 /api/launches/void -> 确认 voided 后才结清急停并恢复可重试
    launchStatusPhase = "unknown";
    const rVoid = await pollFetch();
    pollCallback(rVoid);
    await tick(15);

    assert.ok(
      sentRequests.some((r) => r.url === "/api/launches/void" && r.body?.launch_id === launchId),
      "后端答 unknown 必须先请求原子作废",
    );
    assert.equal(pollStopped, true, "确认作废后必须停止轮询");
    assert.equal(burn.running, false, "确认作废后试刻必须恢复可重试");
    assert.deepEqual(inFlight.inFlightContexts(), [], "确认作废后必须结清急停登记");
    assert.match(burn.matrixStatus, /没有发出去.*可以重试/);
  } finally {
    host.unmount();
    unsub();
    appDialog.resetDialogs();
    inFlight.clearInFlightTargets();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
  }
});

test("A6 useTestBurn 急停：没在试刻时只发实际连着的设备（绝不发给旧表单地址），失败提示写明设备地址", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const prevFetch = globalThis.fetch;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const estopRequests = [];
  globalThis.fetch = async (url, init = {}) => {
    const u = String(url);
    const body = init.body ? JSON.parse(init.body) : {};
    if (u.includes("/api/safe-action")) {
      estopRequests.push(body);
      return new Response(JSON.stringify({ success: false, result: "串口被占用" }), { status: 400 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };

  const server = await getViteSsrServer();
  const appDialog = await server.ssrLoadModule("/src/appDialog.js");
  const { useTestBurn } = await server.ssrLoadModule("/src/features/materials/useTestBurn.js");

  const dialogs = [];
  const unsub = appDialog.subscribe((dlg) => {
    if (dlg) dialogs.push(dlg);
  });

  // 表单里残存旧网口地址 192.0.2.99:23，实际连着的是串口 COM7@115200
  const staleFormMachine = {
    form: { connection_mode: "network", network_host: "192.0.2.99", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.99",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.99:23",
    targetKey: "network:192.0.2.99:23",
    connected: false,
    registeredMachine: null,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };

  let burn = null;
  function IdleEstopProbe() {
    burn = useTestBurn({
      machine: staleFormMachine,
      connectionStatus: { connected: true, targetKey: "serial:COM7:115200" },
      materials: SAMPLE_MATERIALS,
      material: "椴木",
      thickness: "3",
      active: true,
      restoreActive: false,
    });
    return null;
  }

  const host = createHookHost(IdleEstopProbe);
  try {
    host.render({});
    await tick(20);
    assert.equal(burn.running, false);

    await burn.stop();
    await tick(20);

    assert.equal(
      estopRequests.length,
      1,
      `A6：没在试刻时只能发给实际连着的 COM7，不得再发给旧表单地址 192.0.2.99，实际=${JSON.stringify(estopRequests)}`,
    );
    assert.equal(estopRequests[0].connection_mode, "serial");
    assert.equal(estopRequests[0].port, "COM7");
    assert.ok(
      estopRequests.every((r) => r.host !== "192.0.2.99"),
      "A6：绝不能向没连着的旧地址发急停",
    );
    assert.match(burn.matrixStatus, /COM7@115200/, "A6：失败提示必须写明是哪台设备");
    assert.ok(
      dialogs.some((d) => /COM7@115200/.test(d.message)),
      `A6：失败弹窗必须写明设备地址: ${JSON.stringify(dialogs)}`,
    );
  } finally {
    host.unmount();
    unsub();
    appDialog.resetDialogs();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
    globalThis.fetch = prevFetch;
  }
});

test("A8 让它刻得更准换了材料也能发测试：外壳 shellTestBurn 停在椴木时，向导图案按自身记录材料判过期，机器上下文变动仍拦截", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const server = await getViteSsrServer();
  const appDialog = await server.ssrLoadModule("/src/appDialog.js");
  const { useTestBurn } = await server.ssrLoadModule("/src/features/materials/useTestBurn.js");

  const sentPayloads = [];
  const postJsonStub = async (url, body) => {
    if (url === "/api/material-lab/preview") {
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: "cal-wiz-acrylic-1",
            wizard_pattern: true,
            test_type: body.test_type || "scan_offset",
            material: body.material,
            thickness_mm: body.thickness_mm,
            laser_mode: "engrave",
            engraving_mode: "raster",
            width_mm: 40,
            height_mm: 20,
            cell_count: 3,
            time_estimate: { estimated_seconds: 30 },
            cells: [
              { cell_number: 1, speed: 1000, power: 400, passes: 1 },
              { cell_number: 2, speed: 2000, power: 400, passes: 1 },
            ],
          },
        },
      };
    }
    if (url === "/api/material-lab/send") {
      sentPayloads.push(body);
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: body.calibration_id,
            send_result: { running: true, total_lines: 60, target: "192.0.2.10:23" },
          },
        },
      };
    }
    return { ok: true, status: 200, data: { success: true, result: { status: "sending" } } };
  };

  let machineState = {
    form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.10",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.10:23",
    targetKey: "network:192.0.2.10:23",
    connected: true,
    registeredMachine: REGISTERED_MACHINE,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill-a",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };

  let burn = null;
  function ShellTestBurnProbe({ machine }) {
    // 复现 AppShell.jsx:222：外壳层的 shellTestBurn 的 material/thickness 仍停在默认“椴木 3”
    burn = useTestBurn({
      machine,
      connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23" },
      materials: SAMPLE_MATERIALS,
      material: "椴木",
      thickness: "3",
      defaultTestType: "card",
      restoreActive: false,
      postJsonFn: postJsonStub,
      startJobPollingFn: () => () => {},
    });
    return null;
  }

  const unsub = appDialog.subscribe(() => {});
  const host = createHookHost(ShellTestBurnProbe);
  try {
    host.render({ machine: machineState });
    await tick(20);

    // 1. 用户在“让它刻得更准”切到新材料（如“阳极氧化铝” 5 mm）并生成向导测试方块
    const rec = await burn.generateWizardPattern({
      test_type: "scan_offset",
      material: "阳极氧化铝",
      thickness_mm: 5,
    });
    await tick(20);
    assert.equal(rec?.calibration_id, "cal-wiz-acrylic-1");
    assert.equal(burn.stale, false, "A8：向导图案按自身记录的材料判断，不得因外壳仍停在椴木而误判过期");

    // 2. 点开始试刻并确认 -> 必须正常发出，不得报 stale_during_confirm！
    const sendP = burn.confirmAndSend({ overrideRecord: rec, structuredDialog: true });
    await tick(15);
    const dlg = appDialog.getCurrentDialog();
    assert.ok(dlg, "应弹出试刻确认框");
    appDialog.resolveDialog(dlg.id, true);
    const sendRes = await sendP;
    assert.equal(sendRes?.ok, true, `A8：换材料后的校准测试必须能正常发出，实际=${JSON.stringify(sendRes)}`);
    assert.equal(sentPayloads.length, 1);
    assert.equal(sentPayloads[0].calibration_id, "cal-wiz-acrylic-1");

    // 3. 机器上下文（如填充/幅面设置）变动时，向导图案仍必须标过期
    machineState = { ...machineState, fillSig: "fill-b" };
    host.render({ machine: machineState });
    await tick(15);
    assert.equal(burn.stale, true, "机器上下文变化时向导图案仍必须过期");
  } finally {
    host.unmount();
    unsub();
    appDialog.resetDialogs();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
  }
});

test("useTestBurn：试刻 50% 后 unknown 不作废不变 not_started；indeterminate 结清并强制勾选换料", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const server = await getViteSsrServer();
  const [{ useTestBurn: ssrUseTestBurn }, appDialog, inFlight] = await Promise.all([
    server.ssrLoadModule("/src/features/materials/useTestBurn.js"),
    server.ssrLoadModule("/src/appDialog.js"),
    server.ssrLoadModule("/src/app/inFlightTargets.js"),
  ]);
  inFlight.clearInFlightTargets();

  const posts = [];
  let pollFetch = null;
  let pollOnRes = null;
  let pollStopped = false;
  let nextStatusResp = null;

  const postJsonStub = async (url, body) => {
    posts.push({ url, body });
    if (url === "/api/material-lab/preview") {
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: "cal-indet-1",
            test_type: "card",
            material: "椴木",
            thickness_mm: 3,
            laser_mode: "engrave",
            engraving_mode: "raster",
            width_mm: 40,
            height_mm: 40,
            cell_count: 9,
            gcode_sha256: "d".repeat(64),
            time_estimate: { estimated_seconds: 30 },
            cells: [{ cell_number: 1, speed: 1000, power: 400, passes: 1 }],
          },
        },
      };
    }
    if (url === "/api/material-lab/send") {
      return { ok: false, status: 0, data: null };
    }
    if (url === "/api/launches/void") {
      return { ok: true, status: 200, data: { success: true, result: { launch_id: body.launch_id, state: "voided", voided: true } } };
    }
    return nextStatusResp;
  };

  const machineState = {
    form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.10",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.10:23",
    targetKey: "network:192.0.2.10:23",
    connected: true,
    registeredMachine: REGISTERED_MACHINE,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill-a",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };

  let burn = null;
  function Probe() {
    burn = ssrUseTestBurn({
      machine: machineState,
      connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23" },
      materials: SAMPLE_MATERIALS,
      material: "椴木",
      thickness: "3",
      defaultTestType: "card",
      restoreActive: false,
      postJsonFn: postJsonStub,
      startJobPollingFn: (fetchFn, onRes) => {
        pollStopped = false;
        pollFetch = fetchFn;
        pollOnRes = onRes;
        return () => {
          pollStopped = true;
        };
      },
    });
    return null;
  }

  const unsub = appDialog.subscribe(() => {});
  const host = createHookHost(Probe);
  try {
    host.render({});
    await tick(20);
    await burn.generate();
    await tick(20);

    // 1. 试刻 status 0 后收到 indeterminate -> 停轮询、结清跟踪、弹出核实提示
    const send1 = burn.confirmAndSend({ structuredDialog: true });
    await tick(15);
    appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
    await send1;
    await tick(15);
    const lid1 = posts.find((p) => p.url === "/api/material-lab/send")?.body?.launch_id;
    assert.ok(lid1);

    nextStatusResp = {
      ok: true,
      status: 200,
      data: {
        success: true,
        result: {
          calibration_id: "cal-indet-1",
          status: "prepared",
          launch: { launch_id: lid1, state: "indeterminate", voided: false },
        },
      },
    };
    pollOnRes(await pollFetch());
    await tick(15);
    assert.equal(pollStopped, true, "试刻 indeterminate 必须停止自动重试");
    assert.deepEqual(inFlight.inFlightContexts(), [], "试刻 indeterminate 必须结清在途跟踪");
    const alertDlg = appDialog.getCurrentDialog();
    assert.ok(alertDlg && alertDlg.message.includes("无法确认这次有没有开始过，请先到机器旁看看，再决定要不要重刻"));
    appDialog.resolveDialog(alertDlg.id, true);
    await tick(10);

    // 2. 再次试刻必须要求勾选“我已经换了料，或挪了位置”
    const send2 = burn.confirmAndSend({ structuredDialog: true });
    await tick(15);
    const confirm2 = appDialog.getCurrentDialog();
    assert.ok(confirm2);
    assert.match(confirm2.requireCheck?.label || "", /我已经换了料，或挪了位置/);
    appDialog.resolveDialog(confirm2.id, true);
    await send2;
    await tick(15);
    const lid2 = posts.filter((p) => p.url === "/api/material-lab/send").at(-1)?.body?.launch_id;

    // 3. 50% 进度后收到 unknown：不得调作废、按任务记录收尾为 completed
    nextStatusResp = {
      ok: true,
      status: 200,
      data: {
        success: true,
        result: {
          calibration_id: "cal-indet-1",
          status: "sending",
          send_result: { running: true, lines_sent: 50, total_lines: 100, target: "192.0.2.10:23" },
          launch: {
            launch_id: lid2,
            state: "started",
            voided: false,
            send_result: { running: true, lines_sent: 50, total_lines: 100, target: "192.0.2.10:23" },
          },
        },
      },
    };
    pollOnRes(await pollFetch());
    await tick(15);

    nextStatusResp = {
      ok: true,
      status: 200,
      data: {
        success: true,
        result: {
          calibration_id: "cal-indet-1",
          status: "completed",
          send_result: { running: false, lines_sent: 100, total_lines: 100, target: "192.0.2.10:23" },
          launch: { launch_id: lid2, state: "unknown", voided: false },
        },
      },
    };
    pollOnRes(await pollFetch());
    await tick(15);
    assert.equal(posts.some((p) => p.url === "/api/launches/void"), false, "试刻到 50% 后收到 unknown 不得作废");
    assert.equal(burn.matrixSendState?.status, "completed");
  } finally {
    host.unmount();
    unsub();
    appDialog.resetDialogs();
    inFlight.clearInFlightTargets();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
  }
});

test("时钟校准：偏差 10 分钟时试刻生成的 launch_id 已按服务器时间校准", async () => {
  const prevWin = globalThis.window;
  const prevLocal = globalThis.localStorage;
  const prevSession = globalThis.sessionStorage;
  const win = makeWindow();
  globalThis.window = win;
  globalThis.localStorage = win.localStorage;
  globalThis.sessionStorage = win.sessionStorage;

  const server = await getViteSsrServer();
  const [{ useTestBurn: ssrUseTestBurn }, appDialog, monitor, inFlight] = await Promise.all([
    server.ssrLoadModule("/src/features/materials/useTestBurn.js"),
    server.ssrLoadModule("/src/appDialog.js"),
    server.ssrLoadModule("/src/approvalJobMonitor.js"),
    server.ssrLoadModule("/src/app/inFlightTargets.js"),
  ]);
  inFlight.clearInFlightTargets();

  const TEN_MIN_MS = 10 * 60 * 1000;
  const sentPayloads = [];
  const postJsonStub = async (url, body) => {
    if (url === "/api/material-lab/preview") {
      return {
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            calibration_id: "cal-clock-1",
            test_type: "card",
            material: "椴木",
            thickness_mm: 3,
            laser_mode: "engrave",
            engraving_mode: "raster",
            width_mm: 40,
            height_mm: 40,
            cell_count: 9,
            time_estimate: { estimated_seconds: 30 },
            cells: [{ cell_number: 1, speed: 1000, power: 400, passes: 1 }],
          },
        },
      };
    }
    if (url === "/api/material-lab/send") {
      sentPayloads.push(body);
      return { ok: false, status: 400, data: { success: false, result: "stop" } };
    }
    return { ok: true, status: 200, data: { success: true, result: {} } };
  };

  const machineState = {
    form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23", port: "", baudrate: "115200" },
    connectionMode: "network",
    networkHost: "192.0.2.10",
    telnetPort: 23,
    serialPort: "",
    baudrate: 115200,
    target: "192.0.2.10:23",
    targetKey: "network:192.0.2.10:23",
    connected: true,
    registeredMachine: REGISTERED_MACHINE,
    limits: { x_travel_mm: 200, y_travel_mm: 200 },
    motionPayload: {},
    workAreaSig: "200x200",
    motionSig: "{}",
    fillSig: "fill-a",
    refreshMachines: async () => null,
    setMachines: () => {},
    setMachinesError: () => {},
  };

  let burn = null;
  function Probe() {
    burn = ssrUseTestBurn({
      machine: machineState,
      connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23" },
      materials: SAMPLE_MATERIALS,
      material: "椴木",
      thickness: "3",
      defaultTestType: "card",
      restoreActive: false,
      postJsonFn: postJsonStub,
      startJobPollingFn: () => () => {},
    });
    return null;
  }

  const unsub = appDialog.subscribe(() => {});
  const host = createHookHost(Probe);
  try {
    const localBase = Date.now();
    monitor.syncServerClockOffset(localBase + TEN_MIN_MS, localBase);
    host.render({});
    await tick(20);
    await burn.generate();
    await tick(20);

    const p = burn.confirmAndSend({ structuredDialog: true });
    await tick(15);
    appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
    await p;
    await tick(15);

    const lid = sentPayloads[0]?.launch_id;
    const ts = Number(String(lid || "").split("-")[1]);
    assert.ok(
      Math.abs(ts - (Date.now() + TEN_MIN_MS)) < 5000,
      `试刻 launch_id 必须按服务器时间校准（偏差 10 分钟），实际=${lid}, now=${Date.now()}`,
    );
  } finally {
    monitor.syncServerClockOffset(Date.now(), Date.now());
    host.unmount();
    unsub();
    appDialog.resetDialogs();
    inFlight.clearInFlightTargets();
    globalThis.window = prevWin;
    globalThis.localStorage = prevLocal;
    globalThis.sessionStorage = prevSession;
  }
});

// 两点对位的画板入口与低功率点射（2026-11-16）。
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  POINTER_DURATION_OPTIONS,
  POINTER_MAX_DURATION_MS,
  POINTER_MAX_POWER,
  POINTER_POWER_OPTIONS,
  REGISTRATION_DRAW_SESSION_KEY,
  REGISTRATION_SESSION_KEY,
  adoptRegisteredDrawRecord,
  drawFramingExtent,
  drawOriginNote,
  pointerFireConfirm,
  pointerFireRequest,
  readRegistrationSession,
  writeRegistrationSession,
} from "../src/shared/device/registrationState.js";
import {
  HULL_SCAN_OFFSET_SLACK_MM,
  buildDrawFramingPayload,
  drawFramingOutlineError,
  framingConfirmText,
} from "../src/shared/engrave/drawConnection.js";
import { readPageSource } from "./pageSource.mjs";

const srcRoot = path.join(path.dirname(fileURLToPath(import.meta.url)), "../src");
const form = { connection_mode: "network", network_host: "<device-ip>", network_telnet_port: "23" };
const fingerprint = "a".repeat(64);

function registeredRecord(overrides = {}) {
  return {
    workflow_id: "wf-reg-1",
    status: "preview_ready",
    registered_from: "draw-wf-1",
    registration: { rotation_deg: 2, scale: 1 },
    artifacts: {
      frame_mm: { min_x: -40.123456, max_x: 0.5, min_y: -3, max_y: 20 },
      origin_note: "开刻前激光头必须停在第 2 个对位标记上（记录第 2 点时的位置）",
    },
    draw_lab: {
      job_summary: { material: "椴木", can_send: true, actual_width_mm: 40.6, actual_height_mm: 23, registered: true },
      content_fingerprint: fingerprint,
      registered_from: "draw-wf-1",
    },
    next_actions: ["status", "cancel", "confirm_send"],
    ...overrides,
  };
}

test("画板采用对位结果：换成新任务、新指纹，状态写明对刀起点；缺画板视图或来源不符时拒绝", () => {
  const record = registeredRecord();
  const adopted = adoptRegisteredDrawRecord(record, "draw-wf-1");
  assert.equal(adopted.workflowId, "wf-reg-1");
  assert.deepEqual(adopted.result, { success: true, result: record });
  assert.equal(adopted.fingerprint, fingerprint);
  assert.match(adopted.status, /尚未发送/);
  assert.match(adopted.status, /第 2 个对位标记/);
  assert.match(adoptRegisteredDrawRecord(registeredRecord({ draw_lab: undefined })).error, /画板视图/);
  assert.match(adoptRegisteredDrawRecord(registeredRecord(), "draw-other").error, /不是当前画板任务/);
  assert.match(adoptRegisteredDrawRecord({ workflow_id: "x" }).error, /无效/);
  assert.match(adoptRegisteredDrawRecord(null).error, /无效/);
});

test("画板走边框：对位结果按 frame_mm（相对第 2 个标记点，可为负），普通任务以激光头为左下角", () => {
  const registered = drawFramingExtent(registeredRecord());
  assert.deepEqual(registered.frame, { min_x: -40.123, max_x: 0.5, min_y: -3, max_y: 20 });
  assert.ok(Math.abs(registered.width - 40.623) < 1e-9);
  assert.equal(registered.height, 23);
  const payload = buildDrawFramingPayload(form, registered.width, registered.height, null, registered.frame);
  assert.equal(payload.relative_to_head, true);
  assert.equal(payload.min_x, -40.123);
  assert.equal(payload.max_y, 20);
  assert.equal(payload.power, 0, "默认不出光");
  assert.match(framingConfirmText(form, registered.width, registered.height, 0, true), /第 2 个对位标记/);
  assert.match(framingConfirmText(form, 80, 50), /左下角起点/);

  const plain = drawFramingExtent({ draw_lab: { job_summary: { actual_width_mm: 80, actual_height_mm: 50 } } });
  assert.deepEqual(plain, { frame: null, width: 80, height: 50 });
  const plainPayload = buildDrawFramingPayload(form, plain.width, plain.height, null, plain.frame);
  assert.deepEqual([plainPayload.min_x, plainPayload.min_y, plainPayload.max_x, plainPayload.max_y], [0, 0, 80, 50]);
  assert.equal(drawFramingExtent(registeredRecord({ artifacts: {} })), null, "对位结果没有范围时不走边框");
  assert.equal(
    drawFramingExtent(registeredRecord({ artifacts: { frame_mm: { min_x: 1, max_x: 1, min_y: 0, max_y: 2 } } })),
    null,
  );
  // 普通画板任务带光栅越界余量（artifacts.frame_mm）时必须优先按 frame_mm 走边框，且缺宽高时返回 null 不兜底 100mm
  const overscanPlain = drawFramingExtent({
    artifacts: { frame_mm: { min_x: 0, max_x: 92, min_y: 0, max_y: 50 } },
    draw_lab: { job_summary: { actual_width_mm: 80, actual_height_mm: 50 } },
  });
  assert.deepEqual(overscanPlain, { frame: { min_x: 0, max_x: 92, min_y: 0, max_y: 50 }, width: 92, height: 50 });

  // 外轮廓超出基准包络 <= 2.1 mm（对齐服务端 HULL_SCAN_OFFSET_SLACK_MM）时扩包络，且确认文字展示扩后实际宽 × 高
  assert.equal(HULL_SCAN_OFFSET_SLACK_MM, 2.1);
  const hullWithinSlack = [[1.8, -0.5], [81.8, -0.5], [81.8, 51.2], [1.8, 51.2]];
  assert.equal(drawFramingOutlineError(80, 50, hullWithinSlack, null), null);
  const hullExpanded = buildDrawFramingPayload(form, 80, 50, hullWithinSlack, null);
  assert.equal(hullExpanded.min_x, 0);
  assert.equal(hullExpanded.max_x, 81.8);
  assert.equal(hullExpanded.min_y, -0.5);
  assert.equal(hullExpanded.max_y, 51.2);
  const expandedConfirm = framingConfirmText(
    form,
    hullExpanded.max_x - hullExpanded.min_x,
    hullExpanded.max_y - hullExpanded.min_y,
    hullWithinSlack.length,
    false,
  );
  assert.match(expandedConfirm, /81\.8 × 51\.7 mm/, "确认框必须显示放大后的实际包络尺寸");

  // 外轮廓超出基准包络 > 2.1 mm 时不扩包络，并给出明确拦截提示
  const hullOverSlack = [[6, 0], [86, 0], [86, 50], [6, 50]];
  assert.match(drawFramingOutlineError(80, 50, hullOverSlack, null) || "", /超过 2\.1 mm/);
  const hullUnexpanded = buildDrawFramingPayload(form, 80, 50, hullOverSlack, null);
  assert.deepEqual(
    [hullUnexpanded.min_x, hullUnexpanded.min_y, hullUnexpanded.max_x, hullUnexpanded.max_y],
    [0, 0, 80, 50],
    "超出 2.1 mm 上限时不得放大包络",
  );
  const drawPageSrc = readPageSource("pages/DrawPage.jsx");
  const drawFramingSrc = readPageSource("features/draw/useDrawFraming.js");
  assert.match(drawPageSrc, /useDrawFraming\(/, "DrawPage 必须接入 useDrawFraming");
  const runFramingSrc = drawFramingSrc.slice(
    drawFramingSrc.indexOf("async function runFraming()"),
    drawFramingSrc.indexOf("return {", drawFramingSrc.indexOf("async function runFraming()")),
  );
  assert.match(runFramingSrc, /drawFramingOutlineError\(width,\s*height,\s*outline,\s*frame\)/);
  assert.match(runFramingSrc, /framingConfirmText\(form,\s*effectiveWidth,\s*effectiveHeight/);
  assert.equal(drawFramingExtent({}), null);
});

test("对刀起点文字：对位结果用后端 origin_note，普通画板任务是作品左下角", () => {
  assert.match(drawOriginNote(registeredRecord()), /第 2 个对位标记/);
  assert.match(drawOriginNote(registeredRecord({ artifacts: {} })), /第 2 个对位标记/);
  assert.match(drawOriginNote({ workflow_id: "draw-1" }), /作品左下角/);
  assert.match(drawOriginNote(null), /作品左下角/);
});

test("画板与工作台的对位进度分开存，互不覆盖", () => {
  const store = new Map();
  const storage = {
    getItem: (key) => (store.has(key) ? store.get(key) : null),
    setItem: (key, value) => store.set(key, value),
    removeItem: (key) => store.delete(key),
  };
  assert.notEqual(REGISTRATION_DRAW_SESSION_KEY, REGISTRATION_SESSION_KEY);
  writeRegistrationSession({ source: { workflow_id: "wf-1" } }, storage);
  writeRegistrationSession({ source: { workflow_id: "draw-1" } }, storage, REGISTRATION_DRAW_SESSION_KEY);
  assert.equal(readRegistrationSession(storage).source.workflow_id, "wf-1");
  assert.equal(readRegistrationSession(storage, REGISTRATION_DRAW_SESSION_KEY).source.workflow_id, "draw-1");
  writeRegistrationSession(null, storage, REGISTRATION_DRAW_SESSION_KEY);
  assert.equal(store.has(REGISTRATION_DRAW_SESSION_KEY), false);
  assert.equal(readRegistrationSession(storage).source.workflow_id, "wf-1");
});

test("点射请求：功率不超过 S10、时长不超过 200 ms，越界返回 null 而不是截断", () => {
  const target = { connection_mode: "network", network_host: "<device-ip>", network_telnet_port: 23 };
  assert.deepEqual(pointerFireRequest(target, 10, 100), { ...target, confirmed: true, power: 10, duration_ms: 100 });
  assert.deepEqual(pointerFireRequest(target, 3, 50), { ...target, confirmed: true, power: 3, duration_ms: 50 });
  for (const [power, ms] of [[11, 100], [0, 100], [5.5, 100], [10, 201], [10, 5], [10, 100.5], ["x", 100]]) {
    assert.equal(pointerFireRequest(target, power, ms), null, `${power} / ${ms}`);
  }
  assert.equal(pointerFireRequest(null, 10, 100), null);
  assert.equal(POINTER_MAX_POWER, 10);
  assert.equal(POINTER_MAX_DURATION_MS, 200);
  assert.ok(POINTER_POWER_OPTIONS.every((opt) => opt.value >= 1 && opt.value <= POINTER_MAX_POWER));
  assert.ok(POINTER_DURATION_OPTIONS.every((ms) => ms <= POINTER_MAX_DURATION_MS));
});

test("点射确认：第一次附护目镜与反光等安全提醒，之后每次仍要确认", () => {
  const first = pointerFireConfirm({ targetLabel: "<device-ip>:23", power: 10, durationMs: 100, first: true });
  assert.match(first.message, /护目镜/);
  assert.match(first.message, /反光/);
  assert.match(first.message, /1\.0% 功率（S10）出光 100 ms/);
  assert.match(first.confirmText, /护目镜/);
  const later = pointerFireConfirm({ targetLabel: "<device-ip>:23", power: 3, durationMs: 50, first: false });
  assert.match(later.message, /0\.3% 功率（S3）出光 50 ms/);
  assert.match(later.message, /护目镜/);
});

test("点射默认关闭、先确认再请求；画板复用对位面板并单独存进度", () => {
  const panel = readFileSync(path.join(srcRoot, "shared/device/useRegistration.js"), "utf8");
  assert.match(panel, /const \[pointerEnabled, setPointerEnabled\] = useState\(false\)/, "点射默认关闭");
  const fire = panel.slice(panel.indexOf("const firePointer = async () =>"), panel.indexOf("const readPosition = async () =>"));
  assert.ok(
    fire.indexOf("showConfirm(") > 0 && fire.indexOf("showConfirm(") < fire.indexOf('postJson("/api/device/pointer-fire"'),
    "每次点射必须先确认再出光",
  );
  assert.match(fire, /if \(!confirmed\) return;/);
  assert.match(fire, /pointerFireRequest\(/, "请求体经 pointerFireRequest 卡上限");

  const draw = readPageSource("pages/DrawPage.jsx");
  const adoptionHook = readPageSource("features/draw/useDrawAdoption.js");
  const sharedReg = readFileSync(path.join(srcRoot, "shared/engrave/components/DrawRegistration.jsx"), "utf8");
  const makeMore = readFileSync(path.join(srcRoot, "features/make/MakeMoreSheet.jsx"), "utf8");
  assert.match(draw, /<DrawRegistration[\s\S]*?sessionKey: REGISTRATION_DRAW_SESSION_KEY/);
  assert.match(sharedReg, /id=\{`\$\{idPrefix\}-pointer-fire`\}/);
  assert.doesNotMatch(sharedReg, /<select\b/, "统一两点对位组件不再使用原生 select");
  assert.match(makeMore, /<DrawRegistration[\s\S]*?idPrefix="wb-reg"[\s\S]*?rootId="wb-registration"/, "开刻弹层直接复用共享 DrawRegistration，单次点击展开");
  assert.doesNotMatch(makeMore, /RegistrationPanel/, "不再引用已删除的旧 RegistrationPanel");
  assert.match(draw, /onRegistered: adoptRegistered/);
  assert.match(draw, /useDrawAdoption\(/);
  const adopt = adoptionHook.slice(
    adoptionHook.indexOf("function adoptRegistered(record)"),
    adoptionHook.indexOf("const adoptFeedbackWorkflow ="),
  );
  assert.match(
    adopt,
    /adoptRegisteredDrawRecord\(record, registrationSourceRef\.current\)/,
    "迟到的对位结果须核对是否来自当前画板任务",
  );
  assert.match(adoptionHook, /registrationSourceRef\.current = result\?\.result\?\.registered_from \|\| workflowId/);
  assert.match(adopt, /applyPreviewFingerprintSuccess/, "对位结果换指纹，重复发送防呆照常");
  assert.doesNotMatch(adopt, /confirm_send/, "采用对位结果不得顺带发送");
});

test("采纳对位 / 调参结果作废进行中的画板预览时，busy 仍由那次预览复位，按钮不会一直忙", () => {
  const draw = readPageSource("pages/DrawPage.jsx");
  const adoptBumps = draw.match(/previewActionSeqRef\.current \+= 1;/g) || [];
  assert.ok(adoptBumps.length >= 2, "对位与反馈调参采纳都会作废进行中的预览结果");
  assert.match(draw, /const actionSeq = \+\+previewActionSeqRef\.current;\s*previewBusySeqRef\.current = actionSeq;\s*setBusy\(true\);/);
  // busy 的复位按“谁占用谁复位”判，不能再用会被采纳动作递增的结果序号
  assert.match(
    draw,
    /finally \{[^}]*?if \(previewBusySeqRef\.current === actionSeq\) \{\s*previewBusySeqRef\.current = 0;\s*setBusy\(false\);/,
  );
  assert.doesNotMatch(draw, /if \(previewActionSeqRef\.current === actionSeq\) \{\s*setBusy\(false\);/);
  assert.doesNotMatch(draw, /previewBusySeqRef\.current \+= 1/, "采纳动作不得抢走预览的 busy 所有权");
});

test("统一 DrawRegistration 渲染核对：开刻模式含内置点动与无范围/跨通道/外部忙碌提示，画板模式含去移动且零原生 select", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { ssrLoadModule } = await import("./_viteSsr.mjs");
  const { DrawRegistration } = await ssrLoadModule("/src/shared/engrave/components/DrawRegistration.jsx");

  const makeHtml = renderToStaticMarkup(
    React.createElement(DrawRegistration, {
      idPrefix: "wb-reg",
      rootId: "wb-registration",
      workflow: { workflow_id: "wf-1", artifacts: {} },
      connectionForm: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" },
      connectionStatus: {
        connected: true,
        targetKey: "network:192.0.2.99:23",
        liveStatus: { busy: true, local_active: false, label_zh: "正在加工" },
      },
      disabled: false,
    }),
  );
  assert.match(makeHtml, /id="wb-registration"/);
  assert.match(makeHtml, /id="wb-registration-toggle"/);
  assert.match(makeHtml, /id="wb-reg-arm-jog"/);
  assert.match(makeHtml, /id="wb-reg-no-bounds"/);
  assert.match(makeHtml, /id="wb-reg-connected-elsewhere"/);
  assert.match(makeHtml, /id="wb-reg-external-busy"/);
  assert.match(makeHtml, /id="wb-reg-preview"/);
  assert.match(makeHtml, /id="wb-reg-reset"/);
  assert.doesNotMatch(makeHtml, /<select\b/);

  const drawHtml = renderToStaticMarkup(
    React.createElement(DrawRegistration, {
      workflow: registeredRecord(),
      connectionForm: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" },
      connectionStatus: { connected: true, target_key: "network:192.0.2.10:23" },
      onOpenJog: () => {},
      disabled: false,
    }),
  );
  assert.match(drawHtml, /id="draw-registration"/);
  assert.match(drawHtml, /id="draw-reg-open-head-jog"/);
  assert.doesNotMatch(drawHtml, /id="draw-reg-arm-jog"/);
  assert.match(drawHtml, /id="draw-reg-result"/);
  assert.doesNotMatch(drawHtml, /<select\b/);
});

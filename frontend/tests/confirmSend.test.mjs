import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { readPageSource } from "./pageSource.mjs";
import {
  PREVIEW_MACHINE_MISMATCH_CODE,
  PREVIEW_MACHINE_MISMATCH_TITLE,
  buildConfirmSendPayload,
  connectedChannelMismatchReason,
  dryRunChangedDuringConfirmReason,
  extractConfirmSendWarnings,
  isDryRunEnabled,
  parseConfirmSendError,
} from "../src/shared/job/confirmSend.js";

test("buildConfirmSendPayload 构造最小 confirm_send 载荷并锁定门禁字段不被覆盖", () => {
  assert.deepEqual(
    buildConfirmSendPayload("wf-ai-1", {
      connection_mode: "network",
      network_host: "192.0.2.10",
      network_telnet_port: 23,
    }),
    {
      action: "confirm_send",
      workflow_id: "wf-ai-1",
      confirmed: true,
      connection_mode: "network",
      network_host: "192.0.2.10",
      network_telnet_port: 23,
    },
  );

  // DrawPage 附加字段保持原样透传，但不能覆盖 action / workflow_id / confirmed
  assert.deepEqual(
    buildConfirmSendPayload(
      "  wf-draw-2  ",
      {
        connection_mode: "network",
        network_host: "192.0.2.20",
        network_telnet_port: 23,
        confirmed: false,
      },
      {
        offline_sd: true,
        run_in_background: true,
        wait_for_response: true,
        action: "preview",
        workflow_id: "wf-evil",
        confirmed: false,
      },
    ),
    {
      action: "confirm_send",
      workflow_id: "wf-draw-2",
      confirmed: true,
      connection_mode: "network",
      network_host: "192.0.2.20",
      network_telnet_port: 23,
      offline_sd: true,
      run_in_background: true,
      wait_for_response: true,
    },
  );

  // 非对象或数组不会污染载荷
  assert.deepEqual(buildConfirmSendPayload("wf-3", ["bad"], null), {
    action: "confirm_send",
    workflow_id: "wf-3",
    confirmed: true,
  });
});

test("connectedChannelMismatchReason 仅在已连接另一通道时返回明确拦截说明", () => {
  const serialStatus = { connected: true, targetKey: "serial:COM3:115200" };
  const serialForm = { connection_mode: "serial", port: "COM3", baudrate: "115200" };
  const networkForm = { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" };

  // 同一通道或未连接均不拦
  assert.equal(connectedChannelMismatchReason(serialStatus, serialForm), "");
  assert.equal(connectedChannelMismatchReason({ connected: false, targetKey: "serial:COM3:115200" }, networkForm), "");

  // 切换到未握手的网口通道：给出默认连接面板提示
  assert.equal(
    connectedChannelMismatchReason(serialStatus, networkForm),
    "当前连着的是串口 COM3 · 115200，但所选通道是 192.0.2.10:23。请在连接面板切回已连接的通道，或先连接所选通道后再试。",
  );

  // 目标未填写完整时明确提示“未填写完整的通道”
  assert.equal(
    connectedChannelMismatchReason(serialStatus, { connection_mode: "network", network_host: "" }),
    "当前连着的是串口 COM3 · 115200，但所选通道是 未填写完整的通道。请在连接面板切回已连接的通道，或先连接所选通道后再试。",
  );

  // AiPreviewCenter 自定义通道标签与工作台切换提示
  assert.equal(
    connectedChannelMismatchReason(serialStatus, networkForm, {
      selectedLabel: "192.0.2.10:23",
      hint: "；请在工作台切回已连接的通道，或先连接所选通道",
    }),
    "当前连着的是串口 COM3 · 115200，但所选通道是 192.0.2.10:23；请在工作台切回已连接的通道，或先连接所选通道",
  );
});

test("parseConfirmSendError 仅将 409 + preview_machine_mismatch 判为目标机器不一致，并安全兜底非字符串原因", () => {
  const mismatch = parseConfirmSendError(
    {
      ok: false,
      status: 409,
      data: {
        success: false,
        result: "  这份预览按「机器 A」生成，请重新生成预览  ",
        detail: { error_code: PREVIEW_MACHINE_MISMATCH_CODE },
      },
    },
    "发送失败",
  );
  assert.deepEqual(mismatch, {
    kind: PREVIEW_MACHINE_MISMATCH_CODE,
    status: 409,
    errorCode: PREVIEW_MACHINE_MISMATCH_CODE,
    message: "这份预览按「机器 A」生成，请重新生成预览",
    title: PREVIEW_MACHINE_MISMATCH_TITLE,
  });

  // 非 409 状态码即使带相同 error_code 也不得误判为 preview_machine_mismatch
  const wrongStatus = parseConfirmSendError(
    {
      ok: false,
      status: 400,
      data: {
        success: false,
        result: "参数非法",
        detail: { error_code: PREVIEW_MACHINE_MISMATCH_CODE },
      },
    },
    "默认兜底",
  );
  assert.equal(wrongStatus.kind, "rejected");
  assert.equal(wrongStatus.title, "发送失败");
  assert.equal(wrongStatus.message, "参数非法");

  // 非字符串或纯空白 result 回退到调用方默认文案，避免 [object Object] 泄露
  assert.equal(
    parseConfirmSendError({ status: 500, data: { success: false, result: { bad: true } } }, "发送门禁拦截或连接失败").message,
    "发送门禁拦截或连接失败",
  );
  assert.equal(
    parseConfirmSendError({ status: 502, data: { success: false, result: "   " } }, "发送被拒绝").message,
    "发送被拒绝",
  );
  assert.equal(
    parseConfirmSendError(null, "没有开始加工，请检查设备连接后重试").message,
    "没有开始加工，请检查设备连接后重试",
  );
});

test("extractConfirmSendWarnings 兼容响应外层与 data 对象并过滤非字符串/空白警告", () => {
  assert.deepEqual(
    extractConfirmSendWarnings({
      ok: true,
      status: 200,
      data: {
        success: true,
        result: {
          send_result: {
            warnings: [" 软限位未开启 ", "", "   ", null, 42, "倍率 120%"],
          },
        },
      },
    }),
    ["软限位未开启", "倍率 120%"],
  );
  assert.deepEqual(
    extractConfirmSendWarnings({
      success: true,
      result: { send_result: { warnings: ["超速已钳制"] } },
    }),
    ["超速已钳制"],
  );
  assert.deepEqual(extractConfirmSendWarnings({ result: {} }), []);
  assert.deepEqual(extractConfirmSendWarnings(null), []);
});

test("【安全】空跑状态辅助与各发送入口 require_dry_run 接线", () => {
  assert.equal(isDryRunEnabled(null), false);
  assert.equal(isDryRunEnabled({ enabled: false }), false);
  assert.equal(isDryRunEnabled({ enabled: true }), true);
  assert.equal(isDryRunEnabled({ active: true }), true);

  // 空跑状态一致时不拦截
  assert.equal(dryRunChangedDuringConfirmReason(true, { enabled: true }), "");
  assert.equal(dryRunChangedDuringConfirmReason(false, { enabled: false }), "");
  // 空跑从开变关：明确警告可能真出光
  assert.match(dryRunChangedDuringConfirmReason(true, { enabled: false }), /空跑.*关闭或到期/);
  // 空跑从关变开：同样要求重新确认
  assert.match(dryRunChangedDuringConfirmReason(false, { enabled: true }), /空跑.*开启/);

  // 画板与 AI 预览窗均复查空跑并在空跑时携带 require_dry_run: true
  const drawSrc = readPageSource("pages/DrawPage.jsx");
  const drawJobSrc = readFileSync(new URL("../src/features/draw/useDrawJob.js", import.meta.url), "utf8");
  const aiSrc = readFileSync(new URL("../src/components/AiPreviewCenter.jsx", import.meta.url), "utf8");
  assert.match(drawSrc, /useDrawJob\(/);
  assert.match(drawJobSrc, /require_dry_run:\s*true/);
  assert.match(drawJobSrc, /dryRunChangedDuringConfirmReason/);
  assert.match(aiSrc, /require_dry_run:\s*true/);
  assert.match(aiSrc, /dryRunChangedDuringConfirmReason/);
});

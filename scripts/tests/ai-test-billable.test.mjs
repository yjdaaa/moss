// AI 调试测试计费请求统计（billable_requests）回归测试：
// - 覆盖 ai-test.mjs / runners.mjs（ai.slot、ai.chain、camera.capture --describe、voice.memory --extract）；
// - 外发后仍可能返回的 4xx（409 test_cancelled、409 config_changed、403 debug_disabled、401 unauthorized）
//   必须按本次请求最多次数计入 upper_bound，绝不得报 actual 0；
// - 确定发生在外发前的拒绝码（cost_not_accepted、test_busy、laser_job_active 等）报 actual 0；
// - 全部成功（单次最多 1 次外发）报 actual 实际次数；含任一不确定项时整次运行标为 upper_bound。

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { executeAiTest } from "../ai-test.mjs";
import { PRE_OUTBOUND_DEBUG_REJECT_CODES, isPreOutboundDebugReject } from "../ai-test/stats.mjs";

test("isPreOutboundDebugReject：仅确定在外发前的 4xx 拒绝码返回 true，含外发后可能出现的码与 5xx/断连一律 false", () => {
  for (const ambiguous of ["test_cancelled", "config_changed", "camera_view_revoked", "debug_disabled", "unauthorized", "audio_too_large"]) {
    assert.equal(PRE_OUTBOUND_DEBUG_REJECT_CODES.has(ambiguous), false, `${ambiguous} 绝不得列入外发前拒绝码`);
    assert.equal(isPreOutboundDebugReject(409, ambiguous), false);
    assert.equal(isPreOutboundDebugReject(403, ambiguous), false);
    assert.equal(isPreOutboundDebugReject(401, ambiguous), false);
  }
  assert.equal(isPreOutboundDebugReject(500, "cost_not_accepted"), false, "5xx 一律不计 0");
  assert.equal(isPreOutboundDebugReject(502, "tts_synth_failed"), false);
  assert.equal(isPreOutboundDebugReject(0, "cost_not_accepted"), false, "断连/超时一律不计 0");
  assert.equal(isPreOutboundDebugReject(409, ""), false);
  assert.equal(isPreOutboundDebugReject(409, null), false);
  for (const pre of ["cost_not_accepted", "test_busy", "laser_job_active", "voice_turn_active", "quota_exhausted"]) {
    assert.equal(isPreOutboundDebugReject(409, pre), true);
  }
});

const FAKE_TOKEN = "fake-billable-debug-token-0123456789abcdef";

function buildManifest() {
  return {
    schema_version: 1,
    app_version: "0.9.0-test",
    voice_service_running: true,
    busy: { test_running: false, voice_turn_active: false, laser_job_active: false },
    slots: [
      {
        slot: "voice_asr",
        bound: true,
        provider_id: "p_asr",
        provider_name: "假识别供应商",
        model_id: "asr-v1",
        protocol: "openai_compat",
        may_bill: "yes",
        max_requests: 1,
        available: true,
        unavailable_reason: null,
        next_step: null,
      },
      {
        slot: "voice_jev",
        bound: false,
        provider_id: null,
        provider_name: null,
        model_id: null,
        protocol: null,
        may_bill: "unknown",
        max_requests: 1,
        available: false,
        unavailable_reason: "未绑定",
        next_step: null,
      },
    ],
    tests: [
      {
        id: "ai.chain",
        domain: "voice",
        method: "POST",
        path: "/debug/v1/voice/chain-test",
        risk: "safe",
        may_bill: "yes",
        max_requests: 10,
        available: true,
        unavailable_reason: null,
        next_step: null,
      },
    ],
    senses: {
      camera: {
        ready: true,
        camera_view_enabled: true,
        vision: { ready: true, may_bill: "yes", max_requests: 1 },
      },
      memory: {
        extract_llm: { ready: true, may_bill: "yes", max_requests: 1 },
      },
    },
  };
}

async function startFakeServer(onPost) {
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const raw = Buffer.concat(chunks).toString("utf8");
    const body = raw ? JSON.parse(raw) : null;
    const url = new URL(req.url || "/", "http://127.0.0.1");

    if (req.method === "GET" && url.pathname === "/debug/v1/manifest") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(buildManifest()));
      return;
    }

    if (req.method === "POST") {
      const reply = await onPost({ path: url.pathname, body, headers: req.headers });
      res.writeHead(reply.status, { "Content-Type": "application/json" });
      res.end(JSON.stringify(reply.body));
      return;
    }

    res.writeHead(404, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ error: "not_found" }));
  });

  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return {
    port: server.address().port,
    close: () => new Promise((r) => server.close(r)),
  };
}

function setupRuntime(port) {
  const rtDir = mkdtempSync(join(tmpdir(), "moss-ai-billable-"));
  mkdirSync(join(rtDir, "debug"), { recursive: true });
  writeFileSync(join(rtDir, "debug", "voice-debug.json"), JSON.stringify({ port }), "utf8");
  writeFileSync(join(rtDir, "debug", "voice-debug.token"), `${FAKE_TOKEN}\n`, "utf8");
  return rtDir;
}

test("ai-test.mjs：外发后仍可能出现的 4xx 均报 upper_bound 且次数 > 0，外发前拒绝报 actual 0，全成功报 actual", async () => {
  let postCount = 0;
  let respondPost = () => ({ status: 500, body: { error: "unconfigured" } });
  const srv = await startFakeServer(async (ctx) => {
    postCount += 1;
    return respondPost(ctx, postCount);
  });
  const rtDir = setupRuntime(srv.port);

  try {
    // 1. ai.slot 全部成功（2 次 × max_requests 1）-> actual 2
    postCount = 0;
    respondPost = () => ({
      status: 200,
      body: {
        ok: true,
        slot: "voice_asr",
        provider_id: "p_asr",
        provider_name: "假识别供应商",
        model_id: "asr-v1",
        protocol: "openai_compat",
        elapsed_ms: 85,
        http_status: 200,
        error: null,
      },
    });
    const okSlot = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_asr", "--count", "2", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(okSlot.exitCode, 0);
    assert.deepEqual(okSlot.payload.billable_requests, { kind: "actual", count: 2 });
    const okRunMeta = JSON.parse(readFileSync(join(okSlot.archiveDir, "run.json"), "utf8"));
    assert.deepEqual(okRunMeta.billable_requests, { kind: "actual", count: 2 });

    // 2. ai.slot 外发后可能返回的 4xx（test_cancelled / debug_disabled / unauthorized）-> upper_bound 1
    for (const [status, code] of [
      [409, "test_cancelled"],
      [403, "debug_disabled"],
      [401, "unauthorized"],
    ]) {
      postCount = 0;
      respondPost = () => ({ status, body: { error: code, message: `模拟外发后 ${code}` } });
      const res = await executeAiTest(
        ["run", "ai.slot", "--slot", "voice_asr", "--count", "2", "--accept-cost", "--runtime-dir", rtDir],
        { silent: true },
      );
      assert.equal(postCount, 1, `${status} ${code} 必须立即停止后续轮次`);
      assert.equal(res.exitCode, 3);
      assert.deepEqual(
        res.payload.billable_requests,
        { kind: "upper_bound", count: 1 },
        `ai.slot 遇 ${status} ${code} 不得少报为 0`,
      );
    }

    // 3. ai.slot 第 1 轮成功、第 2 轮返回 409 test_cancelled -> 整次含不确定项，总数必须为 upper_bound 2
    postCount = 0;
    respondPost = (_ctx, n) =>
      n === 1
        ? {
            status: 200,
            body: {
              ok: true,
              slot: "voice_asr",
              provider_id: "p_asr",
              provider_name: "假识别供应商",
              model_id: "asr-v1",
              protocol: "openai_compat",
              elapsed_ms: 80,
              http_status: 200,
              error: null,
            },
          }
        : { status: 409, body: { error: "test_cancelled", message: "中途取消" } };
    const partialCancel = await executeAiTest(
      ["run", "ai.slot", "--slot", "voice_asr", "--count", "3", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(postCount, 2);
    assert.deepEqual(partialCancel.payload.billable_requests, { kind: "upper_bound", count: 2 });

    // 4. ai.chain 外发后可能返回的 4xx（整链中途 409 config_changed / test_cancelled / debug_disabled / unauthorized）-> upper_bound 10
    for (const [status, code] of [
      [409, "config_changed"],
      [409, "test_cancelled"],
      [403, "debug_disabled"],
      [401, "unauthorized"],
    ]) {
      postCount = 0;
      respondPost = () => ({ status, body: { error: code, message: `整链中途 ${code}` } });
      const res = await executeAiTest(
        ["run", "ai.chain", "--count", "2", "--accept-cost", "--runtime-dir", rtDir],
        { silent: true },
      );
      assert.equal(postCount, 1);
      assert.equal(res.exitCode, 3);
      assert.deepEqual(
        res.payload.billable_requests,
        { kind: "upper_bound", count: 10 },
        `ai.chain 遇 ${status} ${code} 必须按单轮上限 10 计为 upper_bound`,
      );
    }

    // 5. camera.capture --describe 与 voice.memory --extract 外发后 4xx（含途中关看照片开关 camera_view_revoked）-> upper_bound 1；成功 -> actual 1
    for (const [status, code] of [
      [409, "test_cancelled"],
      [409, "config_changed"],
      [409, "camera_view_revoked"],
      [403, "debug_disabled"],
      [401, "unauthorized"],
    ]) {
      respondPost = () => ({ status, body: { error: code, message: `识图/提取中途 ${code}` } });
      const camRes = await executeAiTest(
        ["run", "camera.capture", "--describe", "--accept-cost", "--runtime-dir", rtDir],
        { silent: true },
      );
      assert.deepEqual(camRes.payload.billable_requests, { kind: "upper_bound", count: 1 });

      if (code === "camera_view_revoked") continue;
      const memRes = await executeAiTest(
        ["run", "voice.memory", "--extract", "--accept-cost", "--runtime-dir", rtDir],
        { silent: true },
      );
      assert.deepEqual(memRes.payload.billable_requests, { kind: "upper_bound", count: 1 });
    }

    respondPost = ({ path }) =>
      path === "/debug/v1/camera/capture"
        ? {
            status: 200,
            body: {
              ok: true,
              source: "usb",
              device_name: "USB Camera",
              width: 640,
              height: 480,
              bytes: 4096,
              capture_ms: 30,
              quality: { ok: true, status: "passed", mean_luma: 108, luma_stddev: 38, sharpness_laplacian_var: 95 },
              image: null,
              camera_view_allowed: true,
              vision: {
                attempted: true,
                ok: true,
                source_kind: "cloud",
                model_id: "vl-1",
                elapsed_ms: 150,
                description: "工作台上有一块椴木板",
                error: null,
              },
            },
          }
        : {
            status: 200,
            body: {
              ok: true,
              total_ms: 160,
              temp_db_cleaned: true,
              cleanup_note: "已清理",
              formal_store: { checked: true, readonly: true, db_exists: true },
              steps: ["migrate_and_init", "write", "recall", "isolation", "delete_and_forget", "extract"].map((key) => ({
                key,
                ok: true,
                elapsed_ms: 10,
                ...(key === "extract" ? { test_input_marked: true } : {}),
              })),
              extract: {
                attempted: true,
                ok: true,
                test_input_marked: true,
                provider_name: "假对话供应商",
                model_id: "llm-fast",
                extracted_count: 1,
                error: null,
              },
            },
          };
    const camOk = await executeAiTest(
      ["run", "camera.capture", "--describe", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(camOk.exitCode, 0);
    assert.deepEqual(camOk.payload.billable_requests, { kind: "actual", count: 1 });

    const memOk = await executeAiTest(
      ["run", "voice.memory", "--extract", "--accept-cost", "--runtime-dir", rtDir],
      { silent: true },
    );
    assert.equal(memOk.exitCode, 0);
    assert.deepEqual(memOk.payload.billable_requests, { kind: "actual", count: 1 });

    // 6. 确定发生在外发前的拒绝码 -> 一律报 actual 0
    for (const [status, code] of [
      [403, "cost_not_accepted"],
      [409, "test_busy"],
      [409, "laser_job_active"],
      [400, "invalid_request"],
      [400, "invalid_slot"],
      [404, "model_not_found"],
      [409, "slot_unbound"],
      [409, "slot_unavailable"],
      [429, "quota_exhausted"],
    ]) {
      postCount = 0;
      respondPost = () => ({ status, body: { error: code, message: `外发前拒绝 ${code}` } });
      const res = await executeAiTest(
        ["run", "ai.slot", "--slot", "voice_asr", "--count", "2", "--accept-cost", "--runtime-dir", rtDir],
        { silent: true },
      );
      assert.equal(postCount, code === "test_busy" ? 2 : 1);
      assert.equal(res.exitCode, 3);
      assert.deepEqual(
        res.payload.billable_requests,
        { kind: "actual", count: 0 },
        `外发前拒绝码 ${status} ${code} 应计 actual 0`,
      );
    }

    for (const [targetArgs, status, code] of [
      [["ai.chain", "--accept-cost"], 400, "invalid_audio"],
      [["camera.capture", "--describe", "--accept-cost"], 409, "vision_unconfigured"],
      [["camera.capture", "--describe", "--accept-cost"], 409, "camera_unavailable"],
      [["camera.capture", "--describe", "--accept-cost"], 403, "camera_view_consent_required"],
      [["voice.memory", "--extract", "--accept-cost"], 409, "colab_unavailable"],
    ]) {
      respondPost = () => ({ status, body: { error: code, message: `外发前拒绝 ${code}` } });
      const res = await executeAiTest(["run", ...targetArgs, "--runtime-dir", rtDir], { silent: true });
      assert.equal(res.exitCode, 3);
      assert.deepEqual(
        res.payload.billable_requests,
        { kind: "actual", count: 0 },
        `${targetArgs[0]} 外发前拒绝码 ${status} ${code} 应计 actual 0`,
      );
    }
  } finally {
    await srv.close();
    rmSync(rtDir, { recursive: true, force: true });
  }
});

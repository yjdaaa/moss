// 推荐参数晚到与确认框作废提示：自动预览要等推荐参数读完；确认框开着时内容真变了，作废、不发送并说明原因。
import assert from "node:assert/strict";
import test from "node:test";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";
import { ssrLoadModule } from "./_viteSsr.mjs";

const { useEngraveSend } = await ssrLoadModule("/src/engrave/useEngraveSend.js");
const { useEngraveSession } = await ssrLoadModule("/src/engrave/useEngraveSession.js");
const appDialog = await ssrLoadModule("/src/ui/appDialog.js");
const estopBus = await ssrLoadModule("/src/shared/job/estopBus.js");
const { clearControllerOverridesForTest } = await ssrLoadModule("/src/shared/engrave/workbenchParams.js");

function sampleWorkflow(id = "wf-1", extra = {}) {
  return {
    workflow_id: id,
    status: "preview_ready",
    source_type: "text",
    draft: true,
    confirmation_snapshot: { gcode_sha256: "a".repeat(64) },
    artifacts: {
      gcode_file: `${id}.gcode`,
      gcode_sha256: "a".repeat(64),
      gcode_lines: 120,
      image_file: `${id}.png`,
      width_mm: 36,
      height_mm: 12,
      origin: "center",
      origin_note: "开刻前把激光头移到木牌中心",
      frame_mm: { min_x: -18, max_x: 18, min_y: -6, max_y: 6 },
      actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
      time_estimate: { estimated_seconds: 164, estimated_minutes: 2.7 },
      ...(extra.artifacts || {}),
    },
    ...extra,
  };
}

/**
 * 真实会话 Hook + 受控假后端：推荐参数由测试逐条放行（故意不理会中止信号，用来模拟旧响应晚到），预览立即返回。
 */
async function withRecommendationSession(fn) {
  await withMockBrowser({}, async () => {
    const prevFetch = globalThis.fetch;
    const recs = [];
    const previews = [];
    const sends = [];
    const reply = (result, status = 200) =>
      new Response(JSON.stringify({ success: status < 400, result }), {
        status,
        headers: { "content-type": "application/json" },
      });
    globalThis.fetch = async (input, init = {}) => {
      const url = new URL(String(input?.url || input), "http://127.0.0.1:9666");
      if (url.pathname === "/api/ui/material-recommendation") {
        return new Promise((resolve, reject) => {
          recs.push({
            material: url.searchParams.get("material"),
            signal: init.signal,
            ok: (feed) => resolve(reply({ laser_max_power: 420, feed_rate: feed, passes: 1, pixel_size_mm: 0.1 })),
            fail: () => resolve(reply("读取失败", 500)),
            reject,
          });
        });
      }
      if (url.pathname === "/api/ui/material-options") {
        return reply({ materials: [{ name: "椴木", thicknesses: [3] }, { name: "胡桃木", thicknesses: [3] }] });
      }
      const body = JSON.parse(init.body || "{}");
      if (url.pathname === "/api/text-task/generate") {
        previews.push(body);
        return reply(sampleWorkflow(`wf-rec-${previews.length}`));
      }
      if (body.action === "confirm_send" || url.pathname === "/api/device/framing") sends.push(body);
      return reply({});
    };
    const unsub = appDialog.subscribe(() => {});
    const connectionForm = {
      connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23",
    };
    const connectionStatus = { connected: true, targetKey: "network:192.0.2.10:23" };
    const host = createHookHost(() =>
      useEngraveSession({ connectionForm, connectionStatus, autoPreviewEnabled: true, debounceMs: 20, persist: false }),
    );
    const until = async (check, label) => {
      for (let i = 0; i < 200; i += 1) {
        if (check()) return;
        await flushTick(5);
      }
      assert.fail(`等不到：${label}`);
    };
    try {
      host.render({});
      // 材料列表读到后会再读一次推荐，第一次的请求随之作废
      await until(() => recs.length === 2, "材料列表读到后的第二次推荐请求");
      await fn({ session: () => host.current(), recs, previews, sends, until });
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
      globalThis.fetch = prevFetch;
    }
  });
}

test("【安全】推荐参数晚于防抖返回：返回前不出预览且不可开刻，只算一次，随后打开的确认框不会自己关", async () => {
  await withRecommendationSession(async ({ session, recs, previews, sends, until }) => {
    await flushTick(80);
    assert.equal(previews.length, 0, "推荐参数没读到前不得按默认功率速度算预览");
    assert.equal(session().preview.previewStatus, "pending");
    assert.equal(session().preview.canActOnPreview, false, "推荐参数没读到前主按钮不可点");

    recs[0].ok(999);
    await flushTick(60);
    assert.equal(previews.length, 0, "已作废的旧推荐响应不得放行预览");

    recs[1].ok(1500);
    await until(() => session().preview.canActOnPreview, "首次预览落地");
    assert.equal(previews.length, 1, "只发一次自动预览");
    assert.equal(session().draft.assets.recommendedFeedRate, 1500);

    const sending = session().send.startSend();
    await flushTick(60);
    const dialog = appDialog.getCurrentDialog();
    assert.equal(dialog?.kind, "confirm", "确认框应一直开着");
    appDialog.resolveDialog(dialog.id, false);
    await sending;
    assert.equal(appDialog.getCurrentDialog(), null, "用户自己取消不弹作废提示");
    assert.equal(previews.length, 1);
    assert.equal(sends.length, 0);
  });
});

test("推荐参数读取失败、断网或超时后照常出预览", async () => {
  for (const how of ["fail", "reject"]) {
    await withRecommendationSession(async ({ session, recs, previews, until }) => {
      recs[1][how](new Error("断网"));
      await until(() => session().preview.canActOnPreview, `${how} 后预览落地`);
      assert.equal(previews.length, 1);
      assert.equal(session().draft.assets.hasRecommendation, false);
    });
  }

  // 把 15 秒读取超时缩短，走真实的超时中止路径
  const realSetTimeout = globalThis.setTimeout;
  globalThis.setTimeout = (cb, ms, ...args) => realSetTimeout(cb, ms === 15_000 ? 120 : ms, ...args);
  try {
    await withRecommendationSession(async ({ session, recs, previews, until }) => {
      recs[1].signal.addEventListener("abort", () => recs[1].reject(recs[1].signal.reason));
      await flushTick(50);
      assert.equal(previews.length, 0);
      await until(() => session().preview.canActOnPreview, "超时后预览落地");
      assert.equal(recs[1].signal.aborted, true, "应是超时中止");
      assert.equal(previews.length, 1);
    });
  } finally {
    globalThis.setTimeout = realSetTimeout;
  }
});

test("换材料时旧推荐晚到不得放行预览，已就绪时推荐刷新但结果不变不闪不重算", async () => {
  await withRecommendationSession(async ({ session, recs, previews, until }) => {
    session().draft.setSelectedMaterial("胡桃木");
    await until(() => recs.length === 3, "胡桃木的推荐请求");
    assert.equal(recs[2].material, "胡桃木");
    recs[1].ok(999);
    await flushTick(60);
    assert.equal(previews.length, 0, "椴木的旧推荐晚到不得放行胡桃木的预览");
    assert.equal(session().draft.assets.recommendationPending, true);
    recs[2].ok(1500);
    await until(() => session().preview.canActOnPreview, "胡桃木预览落地");
    assert.deepEqual(previews.map((body) => body.material), ["胡桃木"]);

    session().draft.assets.bumpRecRefresh();
    await until(() => recs.length === 4, "刷新推荐");
    assert.equal(session().draft.assets.recommendationPending, true);
    assert.equal(session().preview.canActOnPreview, true, "内容没变，刷新推荐期间按钮不得闪灭");
    recs[3].ok(1500);
    await until(() => !session().draft.assets.recommendationPending, "刷新完成");
    await flushTick(60);
    assert.equal(session().preview.canActOnPreview, true);
    assert.equal(previews.length, 1, "结果不变不得重算");
  });
});

test("【安全】开刻或走边框确认框开着时推荐参数真变了：作废、不发送、有提示；急停放弃时不弹这条提示", async () => {
  for (const [start, title] of [
    [(s) => s.send.startSend(), "这次没有开刻"],
    [(s) => s.framing.runFraming(), "这次没有走边框"],
  ]) {
    await withRecommendationSession(async ({ session, recs, previews, sends, until }) => {
      recs[1].ok(1500);
      await until(() => session().preview.canActOnPreview, "预览落地");

      // 急停放弃：不弹作废提示
      const abandoned = start(session());
      await until(() => appDialog.getCurrentDialog(), "确认框");
      estopBus.announceEstopPressed();
      appDialog.abandonDialogs();
      await abandoned;
      assert.equal(appDialog.getCurrentDialog(), null, "急停放弃时不弹作废提示");

      const run = start(session());
      await until(() => appDialog.getCurrentDialog()?.kind === "confirm", "确认框");
      session().draft.assets.bumpRecRefresh();
      await until(() => recs.length === 3, "刷新推荐");
      recs[2].ok(1200);
      await run;
      const notice = appDialog.getCurrentDialog();
      assert.equal(notice?.kind, "alert");
      assert.equal(notice.title, title);
      assert.match(notice.message, /刚更新.*新预览.*再点一次/);

      // 急停结果必须排在这条提示前面
      void appDialog.showEstopResult("急停未确认", { run: estopBus.beginEstopRun(), tone: "error" });
      assert.equal(appDialog.getCurrentDialog().message, "急停未确认");

      await until(() => session().preview.canActOnPreview, "新预览落地");
      assert.equal(previews.length, 2);
      assert.equal(sends.length, 0, "作废后绝不发送");
    });
  }
});

test("【安全】接着刻确认框作废时提示没有接着刻；同时按过急停则不弹", async () => {
  clearControllerOverridesForTest();
  await withMockBrowser({}, async () => {
    const workflow = sampleWorkflow("wf-resume-void", {
      status: "cancelled",
      send_result: {
        can_resume: true, resume_boundary_source: "device_hold_ln", resumable_from_line: 39,
        lines_completed: 39, lines_sent: 40, total_lines: 120, mode: "network", target: "192.0.2.10:23",
      },
    });
    const posts = [];
    const alerts = [];
    const form = { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" };
    const refs = {
      workflowRef: { current: null },
      previewStaleRef: { current: false },
      connectionFormRef: { current: form },
      deviceConnectionRef: { current: {} },
      connectionStatusRef: { current: { connected: true, targetKey: "network:192.0.2.10:23" } },
    };
    const unsub = appDialog.subscribe(() => {});
    const host = createHookHost(({ stale }) =>
      useEngraveSend({
        ...refs,
        previewStale: stale,
        confirmStyle: "sheet",
        postJsonFn: async (url, body) => { posts.push({ url, body }); return { ok: true, data: { success: true, result: {} } }; },
        showAlertFn: async (message, options) => { alerts.push({ message, title: options?.title }); },
      }),
    );
    try {
      for (const estop of [true, false]) {
        host.render({ stale: false });
        const run = host.current().resumeSend({ workflow, status: "cancelled" });
        await flushTick(10);
        assert.equal(appDialog.getCurrentDialog()?.title, "接着刻？");
        if (estop) estopBus.announceEstopPressed();
        host.render({ stale: true });
        assert.equal(await run, false);
        assert.equal(appDialog.getCurrentDialog(), null);
        assert.deepEqual(alerts.map((a) => a.title), estop ? [] : ["这次没有接着刻"]);
      }
      assert.match(alerts[0].message, /刚更新.*新预览.*再点一次/);
      assert.equal(posts.length, 0);
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

// NV19 / n50 unified zero-config memory card: real React, isolated Vite loopback server,
// stateful fake native bridge. Single master switch + quick-add + single editable/deletable list.
// Run: node tests/voice-context.browser.mjs   (from frontend/; needs Playwright + Edge)
import assert from "node:assert/strict";
import { openTestPage, registerFixtureMount } from "./_harness.mjs";

const { fixtureUrl, page, close } = await openTestPage({ viewport: { width: 1000, height: 1000 } });
try {
  await page.clock.install();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }) => {
    const { default: Card } = await import("/src/features/voice/VoiceContextCard.jsx");
    const root = createRoot(rootEl);
    window.__root = root;
    root.render(React.createElement(Card));
  });
  await page.addInitScript(() => {
    window.__calls = [];
    window.__confirms = [];
    window.__confirmSettled = 0;
    window.__confirmAnswer = true;
    window.confirm = async (message) => {
      window.__confirms.push(String(message));
      await new Promise((r) => setTimeout(r, 30));
      window.__confirmSettled += 1;
      return window.__confirmAnswer;
    };
    const device = "aa:bb:cc:dd:ee:ff";
    const initMode = window.localStorage.getItem("__nv19_init_mode") || "retrieval_only";
    const state = initMode === "extraction_only"
      ? { retrieval: false, extraction: true, rows: [], seq: 1 }
      : {
          retrieval: true,
          extraction: false,
          rows: [
            { id: "ctx-auto", scope: { kind: "device", id: device }, scope_label: "工作台小智", category: "preference", content: "以后回答尽量简短", verification: "candidate", source_kind: "conversation_extraction", revision: 1, updated_at: 1790000100, state: "active" },
          ],
          seq: 1,
        };
    const status = () => ({
      retrieval: state.retrieval,
      extraction: state.extraction,
      project: null,
      devices: [{ id: device, name: "工作台小智", model: "MOSS-550W", firmware: "1.2.0" }],
      persons: [],
      scopes: [{ kind: "device", id: device, total: state.rows.length, active: state.rows.length, candidates: 1, chars: 8 }],
      legacy_summaries: [],
    });
    const fail = (code, message) => { throw { code, message }; };
    window.__TAURI__ = { core: { invoke: async (command, args = {}) => {
      if (command !== "voice_context_manage") throw Error("Unexpected native command " + command);
      const input = args.input;
      window.__calls.push(structuredClone(input));
      switch (input.action) {
        case "status": return status();
        case "set_options":
          if (input.extraction && !state.extraction && input.confirmed !== true) fail("context_confirm_required", "需要确认");
          state.retrieval = Boolean(input.retrieval);
          state.extraction = Boolean(input.extraction);
          return { retrieval: state.retrieval, extraction: state.extraction };
        case "list_all":
          return {
            rows: input.query
              ? state.rows.filter((r) => r.content.includes(input.query))
              : state.rows,
          };
        case "quick_create": {
          if (/G1 X/.test(input.content)) fail("context_content_sensitive", "内容含密钥、网址、审批或机器指令，不能保存");
          const row = {
            id: "ctx-" + ++state.seq,
            scope: input.scope || { kind: "device", id: device },
            scope_label: "工作台小智",
            category: "preference",
            content: input.content,
            verification: "confirmed",
            source_kind: "user_edit",
            revision: 1,
            updated_at: 1790000200 + state.seq,
            state: "active",
          };
          state.rows.unshift(row);
          return row;
        }
        case "edit": {
          const row = state.rows.find((r) => r.id === input.id);
          row.content = input.content;
          row.revision += 1;
          return row;
        }
        case "delete":
          state.rows = state.rows.filter((r) => r.id !== input.id);
          return { deleted: input.id };
        case "clear_all":
          state.rows = [];
          return { cleared: 1 };
        default:
          fail("context_invalid", "unknown action: " + input.action);
      }
    } } };
  });

  await page.goto(fixtureUrl);
  await page.getByRole("heading", { name: "对话记忆" }).waitFor();
  const calls = () => page.evaluate(() => window.__calls);
  const last = async (action) => [...(await calls())].reverse().find((c) => c.action === action);
  const status = (text) => page.getByRole("status").filter({ hasText: text }).first().waitFor();

  // Zero-config assertions: only 1 master checkbox; half-open legacy state (retrieval=true, extraction=false)
  // must NOT pretend automatic memory is checked, and must guide the user to enable full habit memory.
  assert.equal(await page.locator('input[type="checkbox"]').count(), 1, "整个记忆面板只有一个总开关");
  assert.equal(await page.locator("#context-memory-switch").isChecked(), false, "半开旧配置不得假装已开启自动记忆");
  assert.ok((await page.locator("#context-memory-inactive-hint").innerText()).includes("尚未开启对话自动记忆"));
  assert.equal(await page.locator("#context-knowledge").count(), 0, "知识库已拆出到扩展标签，不再混在记忆面板");
  assert.equal(await page.getByRole("button", { name: "确认属实" }).count(), 0, "对话自动记录条目无需人工点确认属实");

  // Turning ON from half-open state asks once and syncs retrieval + extraction + legacy memory together.
  await page.locator("#context-memory-switch").click();
  await status("已开启自动记忆");
  assert.equal(await page.locator("#context-memory-switch").isChecked(), true);
  assert.equal(await page.locator("#context-memory-inactive-hint").count(), 0);
  assert.equal((await last("set_options")).retrieval, true);
  assert.equal((await last("set_options")).extraction, true);
  assert.equal((await last("set_options")).sync_legacy_memory, true);
  assert.equal((await last("set_options")).confirmed, true);

  // Turning OFF while rows exist shows inactive-reference hint; turning back ON clears it.
  await page.locator("#context-memory-switch").click();
  await status("已关闭自动记忆");
  assert.equal(await page.locator("#context-memory-switch").isChecked(), false);
  assert.ok((await page.locator("#context-memory-inactive-hint").innerText()).includes("暂不参考下方已保存的内容"));
  await page.locator("#context-memory-switch").click();
  await status("已开启自动记忆");

  // Quick add + G-code safety rejection keeping user draft.
  await page.getByLabel("新记忆内容").fill("发送 G1 X10 Y10 S1000");
  await page.getByRole("button", { name: "保存新记忆" }).click();
  await page.getByRole("alert").filter({ hasText: "机器指令" }).waitFor();
  assert.equal(await page.getByLabel("新记忆内容").inputValue(), "发送 G1 X10 Y10 S1000", "被安全拦截时保留输入便于修改");

  await page.getByLabel("新记忆内容").fill("我常切 3mm 椴木板");
  await page.getByRole("button", { name: "保存新记忆" }).click();
  await status("已记住");
  assert.equal(await page.locator(".voice-context-row").count(), 2);

  // Inline edit + cancelable delete + clear all.
  await page.locator(".voice-context-row").first().getByRole("button", { name: "编辑" }).click();
  await page.getByLabel("编辑记忆内容").fill("我常切 5mm 椴木板");
  await page.getByRole("button", { name: "保存这条记忆" }).click();
  await status("已保存这条记忆");
  assert.ok((await page.locator(".voice-context-row").first().innerText()).includes("5mm 椴木板"));

  // 单条删除不弹窗：立即隐藏并提示“已删除 · 撤销”，撤销不调接口，5 秒后才真正删除。
  const deleteCalls = () => page.evaluate(() => window.__calls.filter((c) => c.action === "delete").length);
  const confirmCount = () => page.evaluate(() => window.__confirms.length);
  const confirmsBefore = await confirmCount();
  await page.locator(".voice-context-row").first().getByRole("button", { name: "删除" }).click();
  await page.locator("[data-undo-for]").waitFor();
  assert.equal(await page.locator(".voice-context-row").count(), 1, "点删除后条目立即从列表隐藏");
  assert.match(await page.locator("[data-undo-for]").innerText(), /已删除“我常切 5mm 椴木板” · 撤销/, "提示里带被删内容");
  assert.equal(await deleteCalls(), 0, "撤销窗口内不调用删除接口");
  assert.equal(await confirmCount(), confirmsBefore, "单条删除不弹确认框");
  await page.locator("[data-undo-for]").getByRole("button", { name: "撤销" }).click();
  assert.equal(await page.locator(".voice-context-row").count(), 2, "撤销后条目恢复显示");
  assert.equal(await page.locator("[data-undo-for]").count(), 0);
  await page.clock.fastForward(5500);
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(r)));
  assert.equal(await deleteCalls(), 0, "撤销后到期也不调用删除接口");

  await page.locator(".voice-context-row").first().getByRole("button", { name: "删除" }).click();
  await page.locator("[data-undo-for]").waitFor();
  await page.clock.fastForward(1000);
  assert.equal(await deleteCalls(), 0, "未到 5 秒不删除");
  await page.clock.fastForward(4100);
  await page.waitForFunction(() => window.__calls.some((c) => c.action === "delete"), null, { timeout: 5000 });
  await status("已删除");
  assert.equal(await page.locator(".voice-context-row").count(), 1);
  assert.equal(await page.locator("[data-undo-for]").count(), 0, "真正删除后撤销提示消失");
  assert.equal(await deleteCalls(), 1);

  // 清空全部：弹窗写明条数，取消不清空。
  const settledBefore = await page.evaluate(() => window.__confirmSettled);
  await page.evaluate(() => { window.__confirmAnswer = false; });
  await page.getByRole("button", { name: "清空全部" }).click();
  await page.waitForFunction((n) => window.__confirmSettled > n, settledBefore);
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  assert.match(await page.evaluate(() => window.__confirms.at(-1)), /全部 1 条记忆.*不能恢复/, "清空确认写明条数与不可恢复");
  assert.equal(await page.locator(".voice-context-row").count(), 1, "取消清空时保留条目");
  assert.equal((await calls()).some((c) => c.action === "clear_all"), false);
  await page.evaluate(() => { window.__confirmAnswer = true; });
  await page.getByRole("button", { name: "清空全部" }).click();
  await status("已清空全部记忆");
  assert.equal(await page.locator(".voice-context-row").count(), 0);

  // Reverse half-open state (retrieval=false, extraction=true, rows=[]): must expose active background extraction and 1-click stop button.
  await page.evaluate(() => window.localStorage.setItem("__nv19_init_mode", "extraction_only"));
  await page.reload();
  await page.getByRole("heading", { name: "对话记忆" }).waitFor();
  assert.equal(await page.locator("#context-memory-switch").isChecked(), false);
  assert.ok((await page.locator("#context-memory-inactive-hint").innerText()).includes("已开启后台对话提取"));
  await page.locator("#context-memory-stop-extraction").click();
  await status("已关闭自动记忆");
  assert.equal((await last("set_options")).retrieval, false);
  assert.equal((await last("set_options")).extraction, false);
  assert.equal(await page.evaluate(() => window.__confirms.length), 0, "一键关闭后台提取无需开启确认弹窗");
  assert.equal(await page.locator("#context-memory-inactive-hint").count(), 0);

  // Narrow viewport check.
  await page.setViewportSize({ width: 420, height: 900 });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  assert.ok(overflow <= 1, `窄屏横向溢出 ${overflow}px`);
  // 卸载时立刻提交待删项：用户已看到“已删除”，不能悄悄丢掉。
  await page.evaluate(() => window.localStorage.setItem("__nv19_init_mode", "retrieval_only"));
  await page.reload();
  await page.getByRole("heading", { name: "对话记忆" }).waitFor();
  await page.locator(".voice-context-row").first().getByRole("button", { name: "删除" }).click();
  await page.locator("[data-undo-for]").waitFor();
  assert.equal(await deleteCalls(), 0);
  await page.evaluate(() => window.__root.unmount());
  await page.waitForFunction(() => window.__calls.some((c) => c.action === "delete"), null, { timeout: 2000 });

  assert.deepEqual(errors, []);
  console.log("NV19 unified zero-config memory card: single switch, quick add, G-code block, edit, delete, clear all, narrow PASS");
} finally {
  await close();
}

// 模型配置“说的和实际一致”：快捷方案中途失败、换地址后的旧密钥、旧响应覆盖新设置、没生效却写正在用。
// 与 ai-source-switch.browser.mjs 共用有状态的假账本 / 假语音服务；密钥全是假的，不发外部请求。
// Run: node tests/ai-config-honesty.browser.mjs   （在 frontend/ 下）
import assert from "node:assert/strict";
import { FAKE_KEYS, bind, createScenarios, model, moveProvider, openGroup, pickModel, provider } from "./_ai-registry-fixture.mjs";

const { scenario, finish } = createScenarios();
const cfgOf = (page, slot, root = "") => page.locator(`${root} [data-slot-configurator="${slot}"]`);
const settle = (page) => page.waitForTimeout(300);
const useCloudAsr = (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = false;
};
const gate = (state, name) => {
  let release;
  state.gates[name] = new Promise((resolve) => { release = resolve; });
  return () => { state.gates[name] = null; release(); };
};

// ── 快捷方案 ────────────────────────────────────────────────────

/** 还没有 Edge 朗读、合成也没绑定：「本机识别 + 云端对话 + 免费朗读」要从新建供应商做起。 */
const withoutEdge = (state) => {
  state.registry.providers = state.registry.providers.filter((p) => p.id !== "p_edge");
  state.registry.slots.voice_tts = { mode: "unbound" };
  Object.assign(state.local, { tts: true });
};
const quickApply = (page) => page.locator("#voice-scheme-quick-apply-balanced");
const quickFeedback = (page) => page.locator("#voice-scheme-quick-feedback");
const feedbackOk = (page) => quickFeedback(page).evaluate((el) => el.dataset.feedbackOk === "true");

await scenario("快捷方案：首次套用一次成功，新建的朗读真的绑上", withoutEdge, async ({ page, state }) => {
  await openGroup(page, "schemes");
  await quickApply(page).click();
  await quickFeedback(page).waitFor();
  assert.equal(state.registry.slots.voice_tts.provider_id, "p_new_1", "合成必须真的绑到新建的 Edge 朗读");
  assert.deepEqual([state.providerCreates.length, state.modelRefreshes.length, state.slotPuts.length], [1, 1, 1], "每一步只写一次，没有撞版本重来");
  assert.equal(state.localSaves.length, 1);
  assert.equal(state.localSaves[0].tts, false);
  assert.equal(await feedbackOk(page), true);
});

await scenario("快捷方案：中途撞版本就停，不切来源，说清保存了什么；再点一次接着做、不重复新建", (state) => {
  withoutEdge(state);
  // 绑定合成的那一刻，别的窗口刚好改了账本
  state.beforeSlotPut = (s) => { s.registry.registry_revision += 1; s.beforeSlotPut = null; };
}, async ({ page, state }) => {
  await openGroup(page, "schemes");
  await quickApply(page).click();
  await quickFeedback(page).waitFor();
  assert.deepEqual(state.localSaves, [], "绑定没成功就不能改运行来源");
  assert.equal(await feedbackOk(page), false, "不能报成功");
  assert.match(await quickFeedback(page).innerText(), /没有套用.*已保存.*Edge.*没做.*合成/s);
  await openGroup(page, "schemes");
  await quickApply(page).click();
  await page.locator('#voice-scheme-quick-feedback[data-feedback-ok="true"]').waitFor();
  assert.equal(state.providerCreates.length, 1, "重试不重复新建供应商");
  assert.equal(state.registry.slots.voice_tts.provider_id, "p_new_1");
  assert.equal(state.localSaves.length, 1);
});

await scenario("快捷方案：要绑的模型在保存后又被别处改掉，停下不切来源", (state) => {
  withoutEdge(state);
  state.afterSlotPut = (s) => {
    s.registry.slots.voice_tts = bind(s.registry, "p_deepgram", "aura-2-thalia-en");
    s.registry.registry_revision += 1;
  };
}, async ({ page, state }) => {
  await openGroup(page, "schemes");
  await quickApply(page).click();
  await quickFeedback(page).waitFor();
  assert.deepEqual(state.localSaves, []);
  assert.equal(await feedbackOk(page), false);
});

let releaseLedger;
await scenario("快捷方案：供应商账本还没读到时不能点，读到后一次套用成功", (state) => {
  withoutEdge(state);
  releaseLedger = gate(state, "registryGet");
}, async ({ page }) => {
  await openGroup(page, "schemes");
  assert.equal(await quickApply(page).isDisabled(), true, "还不知道有没有供应商，不能误报缺密钥");
  assert.equal(await quickApply(page).innerText(), "读取配置…");
  const summary = page.locator("#voice-group-schemes [data-voice-group-summary]");
  assert.equal(await summary.innerText(), "读取中…");
  releaseLedger();
  await summary.filter({ hasNotText: "读取中…" }).waitFor({ state: "attached" });
  await quickApply(page).click();
  await quickFeedback(page).waitFor();
  assert.equal(await feedbackOk(page), true);
  assert.equal(await page.locator("#voice-scheme-quick-guide").count(), 0);
});

// ── 新建供应商：密钥只属于填它时的地址 ──────────────────────────

const connect = async (scope, vendor) => {
  await scope.locator("[data-vcard]", { hasText: vendor }).first().click();
  return scope.locator("[data-connect-vendor]");
};
const NEW_KEY = "sk-" + "fakekey-new-provider-0123456789";
const keyOf = (form) => form.locator("[data-key-input]").inputValue();

for (const [where, open] of [
  ["供应商卡片", async (page) => {
    await openGroup(page, "fixture-draw");
    const cfg = cfgOf(page, "draw_image", "#voice-group-fixture-draw");
    await cfg.locator('[data-add-provider-btn="true"]').click();
    return cfg;
  }],
  ["密钥总管", async (page) => {
    await page.evaluate(async () => {
      const { openKeyManagerDrawer } = await import("/src/shared/ai/aiRegistryStore.js");
      openKeyManagerDrawer({ openAdd: true });
    });
    return page.locator('[data-testid="key-manager-drawer-root"]');
  }],
]) {
  await scenario(`新建供应商（${where}）：地址换到别的源站后清空密钥，同源站只差斜杠时保留`, null, async ({ page, state }) => {
    const form = await connect(await open(page), "自定义 OpenAI 兼容");
    const address = form.getByLabel("接口地址");
    // 先填密钥、后填地址：第一次填上的地址就是它的归属
    await form.locator("[data-key-input]").fill(NEW_KEY);
    await address.pressSequentially("https://a.example.com/v1");
    assert.equal(await keyOf(form), NEW_KEY, "边输入边解析的中间状态不能清");
    await address.blur();
    assert.equal(await keyOf(form), NEW_KEY);
    await address.fill("https://a.example.com/v1/");
    await address.blur();
    assert.equal(await keyOf(form), NEW_KEY, "只差结尾斜杠是同一个地址");
    await address.fill("https://b.example.net/v1");
    await form.getByRole("button", { name: /保存并拉取/ }).click({ force: true });
    await settle(page);
    assert.deepEqual(state.providerCreates, [], "旧密钥不能发往新地址");
    assert.equal(await keyOf(form), "");
    assert.match(await form.innerText(), /重新填写/);
    await form.locator("[data-key-input]").fill(NEW_KEY);
    await form.getByRole("button", { name: /保存并拉取/ }).click();
    await page.waitForFunction(() => !document.querySelector("[data-connect-vendor]"));
    assert.deepEqual([state.providerCreates[0].base_url, state.providerCreates[0].api_key], ["https://b.example.net/v1", NEW_KEY]);
  });
}

await scenario("新建供应商：粘贴密钥识别厂商后不误清；自己填过密钥再换网关类型要重填", null, async ({ page }) => {
  await openGroup(page, "builtin-model-llm");
  const cfg = cfgOf(page, "voice_llm");
  await cfg.locator('[data-add-provider-btn="true"]').click();
  const pasted = "sk-or-v1-" + "fakekey0123456789abcdef0123456789";
  await cfg.getByLabel("搜索服务商或粘贴密钥识别").fill(pasted);
  const recognized = await connect(cfg, "OpenRouter");
  assert.equal(await keyOf(recognized), pasted, "识别带来的密钥要跟着预填地址");
  await recognized.getByRole("button", { name: "返回" }).click();
  await cfg.getByLabel("搜索服务商或粘贴密钥识别").fill("");
  const gateway = await connect(cfg, "Ollama");
  await gateway.locator("[data-key-input]").fill(NEW_KEY);
  const before = await gateway.getByLabel("本机服务地址").inputValue();
  await gateway.getByLabel("网关类型").selectOption("one_api");
  assert.notEqual(await gateway.getByLabel("本机服务地址").inputValue(), before);
  assert.equal(await keyOf(gateway), "", "另一个网关端口是另一个服务");
  assert.match(await gateway.innerText(), /重新填写/);
});

// ── 托盘隐藏 ────────────────────────────────────────────────────

await scenario("收不到托盘通知时不显示完整密钥，也不向后端要", null, async ({ page, state }) => {
  await page.evaluate(() => { window.__TAURI_LISTEN_FAILS__ = true; });
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-open-source="p_deepgram"]').click();
  await cfg.locator("[data-key-reveal-btn]").click();
  await settle(page);
  assert.equal(await page.evaluate((k) => document.documentElement.outerHTML.includes(k), FAKE_KEYS.p_deepgram), false);
  assert.deepEqual(state.reveals, []);
  await cfg.locator("[role=alert]", { hasText: "完整密钥" }).waitFor();
});

await scenario("托盘监听还没注册完就离开：注册完成后立即注销", null, async ({ page }) => {
  const count = () => page.evaluate(() => window.__TAURI_LISTENER_COUNT__("moss:window-hidden"));
  // 改图卡片一直停在供应商详情，本来就占着一个监听
  await page.waitForFunction(() => window.__TAURI_LISTENER_COUNT__("moss:window-hidden") > 0);
  const baseline = await count();
  await page.evaluate(() => { window.__TAURI_LISTEN_GATE__ = new Promise((resolve) => { window.__openListenGate = resolve; }); });
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-open-source="p_deepgram"]').click();
  await cfg.locator("[data-source-back]").click();
  await page.evaluate(() => window.__openListenGate());
  await settle(page);
  assert.equal(await count(), baseline, "离开后不能留下监听");
  // 正常打开时要真的注册上
  await cfg.locator('[data-open-source="p_deepgram"]').click();
  await settle(page);
  assert.equal(await count(), baseline + 1);
});

// ── 视觉留图开关 ────────────────────────────────────────────────

await scenario("视觉：刷新的旧响应晚到，不能把刚关掉的留图改回开启", null, async ({ page, state }) => {
  await openGroup(page, "vision");
  await page.locator("#voice-vision-keep-image").check();
  await page.locator("#voice-vision-save").click();
  await page.locator("#voice-group-vision [role=status]").filter({ hasText: "已保存视觉设置" }).waitFor();
  const release = gate(state, "visionStatus");
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await settle(page);
  await page.locator("#voice-vision-keep-image").uncheck();
  await page.locator("#voice-vision-save").click();
  await page.locator("#voice-group-vision [role=status]").filter({ hasText: "已保存视觉设置" }).waitFor();
  release();
  await settle(page);
  assert.equal(await page.locator("#voice-vision-keep-image").isChecked(), false, "旧响应不能改回开启");
  assert.equal(state.vision.settings.keep_in_history, false);
});

// ── 切换核对 ────────────────────────────────────────────────────

await scenario("切换：最后一刻绑定被换成另一家，不能报换成功", (state) => {
  state.beforeLocalSave = (s) => {
    s.registry.slots.voice_asr = bind(s.registry, "p_assembly", "universal-streaming-multilingual");
    s.registry.registry_revision += 1;
  };
}, async ({ page }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await pickModel(cfg, "p_deepgram", "nova-3");
  await cfg.locator("[data-switch-result]").waitFor();
  assert.equal(await cfg.locator('[data-switch-result="ok"]').count(), 0, "实际用的是另一家");
  assert.match(await cfg.locator("[data-switch-result]").innerText(), /AssemblyAI/);
  assert.equal(await cfg.locator("[data-retry-switch-btn]").count(), 0, "前提变了，不给原样重试");
});

for (const [when, hook] of [["切换前", "afterSlotPut"], ["切换途中", "beforeLocalSave"]]) {
  await scenario(`切换：${when}同一个模型的服务地址被换掉，不能报换成功`, (state) => {
    state[hook] = (s) => {
      moveProvider(s, "p_deepgram", "https://elsewhere.example.com");
      s.registry.slots.voice_asr = bind(s.registry, "p_deepgram", "nova-3");
      s.registry.registry_revision += 1;
    };
  }, async ({ page, state }) => {
    await openGroup(page, "builtin-model-asr");
    const cfg = cfgOf(page, "voice_asr");
    await pickModel(cfg, "p_deepgram", "nova-3");
    await cfg.locator("[data-switch-result]").waitFor();
    assert.equal(await cfg.locator('[data-switch-result="ok"]').count(), 0);
    assert.match(await cfg.locator("[data-switch-result]").innerText(), /地址/);
    if (when === "切换前") assert.deepEqual(state.localSaves, [], "还没切就发现了，不该动来源");
  });
}

await scenario("切换：保存绑定期间，快捷方案和其他卡片一起禁用，结束后恢复", null, async ({ page, state }) => {
  await openGroup(page, "builtin-model-tts");
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  const release = gate(state, "slotPut");
  await pickModel(cfg, "p_deepgram", "nova-3");
  await settle(page);
  const others = [page.locator("#voice-scheme-quick-apply-offline"), cfgOf(page, "voice_tts").locator('[data-use-source="p_deepgram"]')];
  for (const other of others) assert.equal(await other.isDisabled(), true, "保存到切换全程其他入口都要等");
  release();
  await cfg.locator('[data-switch-result="ok"]').waitFor();
  for (const other of others) assert.equal(await other.isDisabled(), false);
});

// ── 正在用 ──────────────────────────────────────────────────────

const notInUse = async (cfg, label, why) => {
  await cfg.locator("[data-bound-state]").first().waitFor();
  assert.doesNotMatch(await cfg.innerText(), /正在用/, why);
  const states = await cfg.locator("[data-bound-state]").evaluateAll((els) => els.map((el) => el.dataset.boundState));
  assert.deepEqual([...new Set(states)], [label], why);
};

await scenario("状态：豆包合成缺音色时不写正在用，点它进详情并说原因", (state) => {
  state.registry.providers.push(provider("p_doubao", "豆包", "doubao_ws", "doubao", "wss://openspeech.bytedance.com/api/v3/tts/bidirection", [
    model("seed-tts-2.0", ["tts"], "豆包语音合成 2.0"),
  ], { has_key: true, key_hint: "fake••••tail" }));
  state.registry.slots.voice_tts = bind(state.registry, "p_doubao", "seed-tts-2.0");
}, async ({ page }) => {
  await openGroup(page, "builtin-model-tts");
  const cfg = cfgOf(page, "voice_tts");
  await notInUse(cfg, "暂不可用", "后端判定不可用");
  await cfg.locator('[data-use-source="p_doubao"]').click();
  await cfg.locator('[data-source-screen="provider"], [data-anchor-bar]').first().waitFor();
  assert.match(await cfg.innerText(), /豆包合成需要填写音色/);
});

await scenario("状态：内置语音服务停着，视觉模型只写已选用", (state) => {
  state.running = false;
  state.registry.slots.voice_vision = bind(state.registry, "p_custom", "fake-vision");
  Object.assign(state.vision.settings, { source: "dedicated", local_model: "" });
}, async ({ page }) => {
  await openGroup(page, "vision");
  await notInUse(cfgOf(page, "voice_vision"), "已选用", "没有服务在跑");
});

await scenario("状态：加工反馈关着，选好的模型只写已选用", (state) => {
  state.registry.providers.push(provider("p_typesafe", "TypeSafe", "typesafe", "typesafe", "https://api.typesafe.ai/v1", [
    model("jev-1.14", ["chat"], "Jev"),
  ], { has_key: true, key_hint: "fake••••tail" }));
  state.registry.slots.laser_feedback = bind(state.registry, "p_typesafe", "jev-1.14");
}, async ({ page }) => {
  await openGroup(page, "builtin-model-jev");
  await page.locator("#voice-jev-feedback-config-toggle").click();
  await notInUse(cfgOf(page, "laser_feedback"), "已选用", "开关关着");
});

for (const [name, voiceSync, label] of [
  ["语音服务重启失败", { applied_mode: "error", last_sync_error: "端口被占用", revoked_slots: [] }, "没有生效"],
  ["语音服务拒收这一路", { applied_mode: "hot_swapped_with_revoked", last_sync_error: "识别模型初始化失败", revoked_slots: ["voice_asr"] }, "没有生效"],
  ["语音服务还在同步", { applied_mode: "pending", revoked_slots: [] }, "已选用"],
]) {
  await scenario(`状态：${name}时不写正在用`, (state) => {
    useCloudAsr(state);
    state.registry.voice_sync = { saved_registry_revision: 7, applied_voice_registry_revision: 6, ...voiceSync };
  }, async ({ page }) => {
    await openGroup(page, "builtin-model-asr");
    const cfg = cfgOf(page, "voice_asr");
    await notInUse(cfg, label, name);
    await cfg.locator('[data-open-source="p_deepgram"]').click();
    await cfg.locator("[data-anchor-bar]").waitFor();
    await notInUse(cfg, label, `${name}（详情）`);
    if (voiceSync.last_sync_error) {
      assert.match(await cfg.innerText(), new RegExp(voiceSync.last_sync_error));
      assert.equal(await cfg.locator("[data-inuse-badge]").count(), 0, "没有生效不能显示成在用的绿色");
    }
  });
}

// ── 恢复上次的模型 ──────────────────────────────────────────────

for (const [name, last] of [
  ["主模型", { model_id: "mystery", extras: {} }],
  ["改图模型", { model_id: "fake-image", extras: { edit_model_id: "mystery" } }],
]) {
  await scenario(`恢复上次选择：${name}没标能力时进详情让用户确认，不自动绑定`, (state) => {
    state.registry.slots.draw_image = { mode: "unbound" };
    state.registry.providers.find((p) => p.id === "p_custom").models.push(model("mystery", []));
  }, async ({ page, state }) => {
    await page.evaluate((value) => localStorage.setItem("moss_slot_last_models", JSON.stringify({ "draw_image:p_custom": value })), last);
    await page.reload();
    await openGroup(page, "fixture-draw");
    const cfg = cfgOf(page, "draw_image", "#voice-group-fixture-draw");
    await cfg.locator('[data-use-source="p_custom"]').click();
    await settle(page);
    assert.deepEqual(state.slotPuts, [], "没核实能力就不能自动用");
    assert.equal(await cfg.getAttribute("data-source-screen"), "provider");
    assert.match(await cfg.innerText(), /mystery.*没有标/s);
  });
}

finish();

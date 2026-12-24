// 模型来源切换的边界场景：密钥与外发确认、真实状态、保存与切换的半成功、并发改动。
// 假账本按真实后端核对版本号与地址范围；密钥全是假的，不发外部请求。
// Run: node tests/ai-source-switch.browser.mjs   （在 frontend/ 下）
import assert from "node:assert/strict";
import { FAKE_KEYS, bind, createScenarios, moveProvider, openGroup, pickModel, refreshRegistry } from "./_ai-registry-fixture.mjs";

const { scenario, finish } = createScenarios();

const cfgOf = (page, slot, root = "") => page.locator(`${root} [data-slot-configurator="${slot}"]`);
const checked = (cfg, key) => cfg.locator(`[data-use-source="${key}"]`).getAttribute("aria-checked");
const settle = (page) => page.waitForTimeout(250);
const useCloudAsr = (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = false;
};
const providerOf = (state, id) => state.registry.providers.find((p) => p.id === id);
const cloudSwitchSave = (state, section, providerId, modelId) => ({
  [section]: false,
  expected_slot_bindings: {
    [`voice_${section}`]: {
      provider_id: providerId,
      model_id: modelId,
      expected_binding_scope: state.registry.slots[`voice_${section}`].expected_binding_scope,
    },
  },
});
const waitUntil = async (page, predicate, timeoutMs = 2000) => {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await page.waitForTimeout(20);
  }
  assert.equal(predicate(), true);
};
const plainVisible = (page, key) => page.evaluate((k) => document.documentElement.outerHTML.includes(k), key);

// ── 密钥与外发边界 ──────────────────────────────────────────────

await scenario("没保存的替换密钥不会跟到新地址", null, async ({ page, state }) => {
  await openGroup(page, "fixture-draw");
  const cfg = cfgOf(page, "draw_image", "#voice-group-fixture-draw");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.getByRole("button", { name: "替换密钥" }).click();
  await cfg.getByLabel("自建中转 的新密钥").fill("sk-" + "fakekey-for-origin-a-0123456789");
  // 同一家供应商的地址被改到另一个源站
  moveProvider(state, "p_custom", "https://relay-two.example.com/v1");
  providerOf(state, "p_custom").key_revision += 1;
  await refreshRegistry(page);
  await cfg.locator("[data-address-value]", { hasText: "relay-two" }).waitFor();
  assert.equal(await cfg.getByLabel("自建中转 的新密钥").count(), 0, "为旧地址填的密钥草稿必须清空");
  assert.deepEqual(state.providerPuts, []);
});

await scenario("地址编辑行里的新密钥草稿在地址被别处改掉后作废", null, async ({ page, state }) => {
  await openGroup(page, "fixture-draw");
  const cfg = cfgOf(page, "draw_image", "#voice-group-fixture-draw");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.locator("[data-edit-address-btn]").click();
  await cfg.getByLabel("自建中转 的接口地址").fill("https://relay-two.example.com/v1");
  await cfg.getByRole("button", { name: "保存地址" }).click();
  await cfg.getByLabel("新地址的密钥").fill("sk-" + "fakekey-for-origin-b-0123456789");
  const before = state.providerPuts.length;
  moveProvider(state, "p_custom", "https://relay-three.example.com/v1");
  await refreshRegistry(page);
  await settle(page);
  assert.equal(await cfg.getByLabel("新地址的密钥").count(), 0, "编辑起点变了，草稿必须清空");
  assert.equal(state.providerPuts.length, before);
});

await scenario("地址改过还没确认时，改出图方式或音色不会顺带认下新地址", (state) => {
  moveProvider(state, "p_custom", "https://relay-two.example.com/v1");
  state.registry.slots.voice_tts = bind(state.registry, "p_deepgram", "aura-2-thalia-en");
  moveProvider(state, "p_deepgram", "https://moved.example.com");
}, async ({ page, state }) => {
  await openGroup(page, "fixture-draw");
  const draw = cfgOf(page, "draw_image", "#voice-group-fixture-draw");
  await draw.locator('[data-open-source="p_custom"]').click();
  await draw.locator(".ai-inline-advanced summary").click();
  await draw.getByLabel("出图方式").selectOption("chat_multimodal");
  await settle(page);
  assert.deepEqual(state.slotPuts, [], "没点「使用这个模型」就不能改绑定的地址范围");
  await draw.getByText("请先点「使用这个模型」确认新地址").first().waitFor();
  await openGroup(page, "builtin-model-tts");
  const tts = cfgOf(page, "voice_tts");
  await tts.locator('[data-open-source="p_deepgram"]').click();
  await tts.locator('input[type="number"]').fill("1.2");
  await tts.getByRole("button", { name: "保存声音设置" }).click();
  await tts.getByText("请先点「使用这个模型」确认新地址").first().waitFor();
  assert.deepEqual(state.slotPuts, [], "没点「使用这个模型」就不能改绑定的地址范围");
  // 真正确认时才接受新地址
  await draw.locator('[data-confirm-model-btn="true"]').click();
  await draw.locator('[data-anchor-state="active"]').waitFor();
  assert.equal(state.registry.slots.draw_image.expected_binding_scope.canonical_origin, "https://relay-two.example.com:443");
});

await scenario("备用供应商地址改过：提示并要求单独重新确认，换主模型时不沿用", (state) => {
  const { registry } = state;
  registry.slots.voice_llm = {
    ...bind(registry, "p_custom", "fake-chat"),
    fallback: { provider_id: "p_nokey", model_id: "gpt-fake", expected_binding_scope: providerOf(state, "p_nokey").binding_scope, cloud_egress_confirmed: false },
  };
  Object.assign(providerOf(state, "p_nokey"), { has_key: true, key_hint: "fake••••tail" });
  moveProvider(state, "p_nokey", "https://moved.example.com/v1");
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-llm");
  const cfg = cfgOf(page, "voice_llm");
  assert.equal(await cfg.locator("[data-fallback-stale]").count(), 1, "要提示备用供应商的地址改过");
  // 单独重新确认：认下新地址
  await cfg.locator("[data-reconfirm-fallback]").click();
  await cfg.locator("[data-fallback-stale]").waitFor({ state: "detached" });
  assert.equal(state.registry.slots.voice_llm.fallback.expected_binding_scope.canonical_origin, "https://moved.example.com:443");
  // 又改了一次地址，这回直接换主模型
  moveProvider(state, "p_nokey", "https://moved-again.example.com/v1");
  await refreshRegistry(page);
  await cfg.locator("[data-fallback-stale]").waitFor();
  await pickModel(cfg, "p_custom", "fake-vision");
  await cfg.locator('[data-anchor-state="active"]').waitFor();
  assert.equal(state.registry.slots.voice_llm.fallback, undefined, "地址变过的备用不能带到新绑定里");
});

for (const [name, leave] of [
  ["收进托盘", () => window.__EMIT_TAURI_EVENT__("moss:window-hidden")],
  ["页面隐藏", () => {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
  }],
]) {
  await scenario(`${name}后完整密钥立即消失，没回来的请求作废`, null, async ({ page, state }) => {
    await openGroup(page, "builtin-model-asr");
    const cfg = cfgOf(page, "voice_asr");
    await cfg.locator('[data-open-source="p_deepgram"]').click();
    const eye = cfg.locator("[data-key-reveal-btn]");
    await eye.click();
    await cfg.locator('[data-key-value="plain"]').waitFor();
    await page.evaluate(leave);
    await settle(page);
    assert.equal(await plainVisible(page, FAKE_KEYS.p_deepgram), false, "已显示的明文");
    let release;
    state.gates.reveal = new Promise((resolve) => { release = resolve; });
    await eye.click();
    await page.evaluate(leave);
    release();
    await settle(page);
    assert.equal(await plainVisible(page, FAKE_KEYS.p_deepgram), false, "晚到的响应");
    // 密钥总管抽屉不在语音分组里，同样要清
    state.gates.reveal = null;
    await cfg.locator("[data-source-back]").click();
    await cfg.locator("[data-manage-keys-btn]").click();
    const card = page.locator('[data-km-provider-id="p_custom"]');
    await card.locator("[data-key-reveal-btn]").click();
    await card.locator('[data-key-value="plain"]').waitFor();
    await page.evaluate(leave);
    await settle(page);
    assert.equal(await plainVisible(page, FAKE_KEYS.p_custom), false, "密钥总管");
  });
}

// ── 真实状态 ────────────────────────────────────────────────────

/** 当前绑定在整个配置器里的所有状态标记必须一致，且都不写“正在用”。 */
async function assertNotInUse(cfg, label, layer) {
  assert.doesNotMatch(await cfg.innerText(), /正在用/, `${layer}：真实状态是「${label}」，任何位置都不能写正在用`);
  const states = await cfg.locator("[data-bound-state]").evaluateAll((els) => els.map((el) => el.dataset.boundState));
  assert.ok(states.length > 0, `${layer} 应有状态标记`);
  assert.deepEqual([...new Set(states)], [label], `${layer} 各处状态标记必须一致`);
}

for (const [label, breakIt, stillChecked] of [
  ["已选用", (state) => { state.running = false; }, true],
  ["已停用", (state) => { providerOf(state, "p_deepgram").enabled = false; }, false],
  ["缺少密钥", (state) => { Object.assign(providerOf(state, "p_deepgram"), { has_key: false, key_hint: null }); }, false],
  ["需重新确认", (state) => { moveProvider(state, "p_deepgram", "https://moved.example.com"); }, false],
]) {
  await scenario(`状态一致：${label}`, (state) => { useCloudAsr(state); breakIt(state); }, async ({ page }) => {
    await openGroup(page, "builtin-model-asr");
    const cfg = cfgOf(page, "voice_asr");
    await cfg.locator("[data-provider-list]").waitFor();
    await assertNotInUse(cfg, label, "列表");
    assert.equal(await checked(cfg, "p_deepgram"), String(stillChecked));
    await cfg.locator('[data-open-source="p_deepgram"]').click();
    await cfg.locator("[data-anchor-bar]").waitFor();
    await assertNotInUse(cfg, label, "详情");
  });
}

await scenario("状态一致：独立改图的「跟生图用同一个模型」也跟随真实状态", (state) => {
  providerOf(state, "p_custom").enabled = false;
}, async ({ page }) => {
  await openGroup(page, "fixture-draw-edit");
  const cfg = cfgOf(page, "draw_image", "#voice-group-fixture-draw-edit");
  await cfg.locator("[data-anchor-bar]").waitFor();
  await assertNotInUse(cfg, "已停用", "改图");
});

await scenario("状态一致：服务停着时本地模型详情也不写正在用", (state) => { state.running = false; }, async ({ page }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-open-source="local:local"]').click();
  const chosen = cfg.locator('[data-local-model="qwen3_asr_0_6b"]');
  await chosen.waitFor();
  assert.match(await chosen.innerText(), /已选用/);
  assert.doesNotMatch(await cfg.innerText(), /正在用/);
});

// ── 保存与切换 ──────────────────────────────────────────────────

await scenario("绑定保存成功但刷新失败：照样切换，不重复保存", (state) => {
  state.afterSlotPut = () => { state.refreshFails = true; };
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await pickModel(cfg, "p_deepgram", "nova-3");
  await page.waitForTimeout(600);
  assert.equal(state.slotPuts.length, 1);
  assert.deepEqual(state.localSaves, [cloudSwitchSave(state, "asr", "p_deepgram", "nova-3")], "保存成功就要接着切换");
  await cfg.locator('[data-switch-result="ok"]').waitFor();
  // 没有完整刷新也要按保存回执更新这个槽位
  await cfg.locator('[data-anchor-state="active"]', { hasText: "Deepgram · nova-3" }).waitFor();
});

for (const clone of [{ managed_indextts: true }, { managed_gpt_sovits: "gpt_sovits_v5" }]) {
  await scenario(`服务停着、选着本机克隆声（${Object.keys(clone)[0]}）时换云端：先清掉克隆标记`, (state) => {
    state.running = false;
    Object.assign(state.local, clone);
  }, async ({ page, state }) => {
    await openGroup(page, "builtin-model-tts");
    const cfg = cfgOf(page, "voice_tts");
    await cfg.locator('[data-use-source="p_edge"]').click();
    await cfg.locator("[data-switch-result]").waitFor();
    assert.deepEqual(state.localSaves, [cloudSwitchSave(state, "tts", "p_edge", "edge-tts")], "不能只启动服务，否则仍是克隆声");
    assert.equal(state.starts, 0);
    await cfg.locator('[data-use-source="p_edge"][aria-checked="true"]').waitFor();
  });
}

await scenario("保存后绑定被别处改掉：停止切换并说明，不给过期的重试", (state) => {
  state.afterSlotPut = () => {
    state.registry.slots.voice_asr = bind(state.registry, "p_assembly", "universal-streaming-multilingual");
    state.registry.registry_revision += 1;
  };
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await pickModel(cfg, "p_deepgram", "nova-3");
  await cfg.locator("[data-switch-result]").waitFor();
  assert.deepEqual(state.localSaves, [], "不能把另一家切上去");
  const failed = cfg.locator('[data-switch-result="failed"]');
  assert.match(await failed.innerText(), /已在别处换成/);
  assert.equal(await failed.locator("[data-retry-switch-btn]").count(), 0);
});

await scenario("重试前绑定被别处改掉：旧的重试不再切换", (state) => { state.localSaveMode = "restart_fails"; }, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await pickModel(cfg, "p_deepgram", "nova-3");
  const retry = cfg.locator("[data-retry-switch-btn]");
  await retry.waitFor();
  state.registry.slots.voice_asr = bind(state.registry, "p_assembly", "universal-streaming-multilingual");
  state.registry.registry_revision += 1;
  state.localSaveMode = "ok";
  const before = { saves: state.localSaves.length, starts: state.starts };
  await retry.click();
  await settle(page);
  assert.deepEqual({ saves: state.localSaves.length, starts: state.starts }, before);
  assert.equal(await cfg.locator('[data-switch-result="ok"]').count(), 0);
});

await scenario("同一帧连点两次只保存一次；保存途中点本地模型不会插队", null, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-open-source="p_deepgram"]').click();
  await cfg.locator('[data-model-id="nova-3"] .ai-inline-model-pick').click();
  let release;
  state.gates.slotPut = new Promise((resolve) => { release = resolve; });
  await cfg.locator('[data-confirm-model-btn="true"]').evaluate((el) => { el.click(); el.click(); });
  await settle(page);
  assert.equal(state.slotPuts.length, 1, "双击只发一次保存");
  await cfg.locator("[data-source-back]").click();
  await cfg.locator('[data-open-source="local:local"]').click();
  await cfg.locator('[data-local-model="sense_voice"] button[role="radio"]').evaluate((el) => el.click());
  await settle(page);
  assert.deepEqual(state.localSaves, [], "保存还没完成时本地切换不能插队");
  release();
  await cfg.locator("[data-switch-result]").waitFor();
  assert.deepEqual(state.localSaves, [cloudSwitchSave(state, "asr", "p_deepgram", "nova-3")]);
});

await scenario("云端换云端也拦住缺密钥的供应商，按钮与快捷键一致", null, async ({ page, state }) => {
  await openGroup(page, "builtin-model-llm");
  const cfg = cfgOf(page, "voice_llm");
  await cfg.locator('[data-open-source="p_nokey"]').click();
  await cfg.locator('[data-model-id="gpt-fake"] .ai-inline-model-pick').click();
  await page.keyboard.press("Control+Enter");
  await settle(page);
  assert.deepEqual(state.slotPuts, [], "快捷键不能绕过检查");
  assert.equal(await cfg.locator('[data-confirm-model-btn="true"]').isDisabled(), true);
  assert.match(await cfg.locator("[data-anchor-bar]").innerText(), /请先填写「OpenAI」的密钥/);
  assert.equal(state.registry.slots.voice_llm.provider_id, "p_custom");
});

await scenario("待确认的模型已被别处删除：不能再确认", null, async ({ page, state }) => {
  await openGroup(page, "builtin-model-llm");
  const cfg = cfgOf(page, "voice_llm");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.locator('[data-model-id="fake-vision"] .ai-inline-model-pick').click();
  const target = providerOf(state, "p_custom");
  target.models = target.models.filter((m) => m.id !== "fake-vision");
  state.registry.registry_revision += 1;
  await refreshRegistry(page);
  await cfg.locator('[data-model-id="fake-vision"]').waitFor({ state: "detached" });
  assert.equal(await cfg.locator('[data-confirm-model-btn="true"]').isDisabled(), true);
  await cfg.focus();
  await page.keyboard.press("Control+Enter");
  await settle(page);
  assert.deepEqual(state.slotPuts, []);
});

// ── 声音克隆与恢复上次模型 ──────────────────────────────────────

await scenario("Qwen 克隆模型归到「本机声音克隆」，普通本地行不会选中它", (state) => {
  Object.assign(state.local, { tts: true, tts_model: "qwen3_tts_1_7b_clone" });
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-tts");
  const cfg = cfgOf(page, "voice_tts");
  await cfg.locator("[data-provider-list]").waitFor();
  assert.equal(await checked(cfg, "local:clone"), "true");
  assert.equal(await checked(cfg, "local:local"), "false");
  await cfg.locator('[data-use-source="local:local"]').click();
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  assert.equal(state.localSaves.at(-1).tts_model, "kokoro", "普通本地行只从普通模型里选");
  assert.equal(await checked(cfg, "local:clone"), "false");
});

await scenario("上次用的独立改图模型已删除：进详情重选，不静默恢复", (state) => {
  state.registry.slots.draw_image = { mode: "unbound" };
}, async ({ page, state }) => {
  await page.evaluate(() => localStorage.setItem("moss_slot_last_models", JSON.stringify({
    "draw_image:p_custom": { model_id: "fake-image", extras: { edit_model_id: "deleted-edit-model" } },
  })));
  await page.reload();
  await openGroup(page, "fixture-draw");
  const cfg = cfgOf(page, "draw_image", "#voice-group-fixture-draw");
  await cfg.locator('[data-use-source="p_custom"]').click();
  await settle(page);
  assert.deepEqual(state.slotPuts, []);
  assert.equal(await cfg.getAttribute("data-source-screen"), "provider");
  assert.match(await cfg.innerText(), /没有自动用回上次的选择：模型 deleted-edit-model 已不在/);
});

// ── 视觉理解 ────────────────────────────────────────────────────

const useCloudVision = (state) => { state.registry.slots.voice_vision = bind(state.registry, "p_custom", "fake-vision"); };

await scenario("视觉：自动、本地、对话模型与供应商同在一张列表，一次点击就换，不动摄像头与开关", useCloudVision, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator("[data-provider-list]").waitFor();
  assert.equal(await page.locator("#voice-vision-source").count(), 0, "外层下拉框已被列表取代");
  assert.equal(await checked(cfg, "local:local"), "true");
  for (const [key, source, localModel] of [
    ["p_custom", "dedicated", ""],
    ["local:dialog", "dialog_llm", ""],
    ["local:auto", "auto", ""],
    ["local:local", "dedicated", "qwen3_vl_4b"],
  ]) {
    await cfg.locator(`[data-use-source="${key}"]`).click();
    await cfg.locator(`[data-use-source="${key}"][aria-checked="true"]`).waitFor();
    assert.equal(await cfg.locator('[data-use-source][aria-checked="true"]').count(), 1, "同一时刻只有一个来源在用");
    const saved = state.visionSaves.at(-1);
    assert.deepEqual([saved.enabled, saved.source, saved.local_model], [true, source, localModel]);
  }
  assert.deepEqual(state.vision.settings.voice_cameras, { lan_enabled: true });
  // 没下载的本地视觉模型给下载入口，不能选
  await cfg.locator('[data-open-source="local:local"]').click();
  const missing = cfg.locator('[data-local-vision="qwen3_vl_2b"]');
  assert.equal(await missing.locator('button[role="radio"]').isDisabled(), true);
  assert.equal(await missing.getByRole("button", { name: "去下载" }).count(), 1);
});

await scenario("视觉：切换失败后关掉视觉理解，旧重试作废，绝不重新开启", (state) => {
  useCloudVision(state);
  state.vision.saveFails = true;
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.locator('[data-confirm-model-btn="true"]').click();
  const retry = cfg.locator("[data-retry-switch-btn]");
  await retry.waitFor();
  // 别的窗口关掉了视觉、改了摄像头；这个页面还没刷新到
  state.vision.saveFails = false;
  state.vision.settings = { ...state.vision.settings, enabled: false, voice_cameras: { lan_enabled: false } };
  const before = state.visionSaves.length;
  await retry.click();
  await settle(page);
  assert.equal(state.vision.settings.enabled, false, "旧重试不能重新开启视觉理解");
  assert.deepEqual(state.vision.settings.voice_cameras, { lan_enabled: false }, "也不能用旧摄像头设置覆盖");
  assert.equal(state.visionSaves.length, before);
});

await scenario("视觉：在本页关掉视觉理解后，旧失败提示和重试一起消失", (state) => {
  useCloudVision(state);
  state.vision.saveFails = true;
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.locator('[data-confirm-model-btn="true"]').click();
  await cfg.locator("[data-retry-switch-btn]").waitFor();
  state.vision.saveFails = false;
  await page.locator("#voice-vision-enabled").uncheck();
  await page.locator("#voice-vision-save").click();
  await page.locator("#voice-group-vision [role=status]").filter({ hasText: "已保存视觉设置" }).waitFor();
  assert.equal(await cfg.locator("[data-retry-switch-btn]").count(), 0);
  assert.equal(state.vision.settings.enabled, false);
});

await scenario("视觉：在本页改了留图后，旧失败提示和重试一起消失", (state) => {
  useCloudVision(state);
  state.vision.saveFails = true;
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.locator('[data-confirm-model-btn="true"]').click();
  await cfg.locator("[data-retry-switch-btn]").waitFor();
  state.vision.saveFails = false;
  await page.locator("#voice-vision-keep-image").check();
  await page.locator("#voice-vision-save").click();
  await page.locator("#voice-group-vision [role=status]").filter({ hasText: "已保存视觉设置" }).waitFor();
  assert.equal(await cfg.locator("[data-retry-switch-btn]").count(), 0, "留图已变，旧重试不能再点");
  assert.equal(state.vision.settings.keep_in_history, true);
});

await scenario("视觉：没开启时也能先选好来源，但不会顺带开启", (state) => {
  useCloudVision(state);
  state.vision.settings.enabled = false;
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-use-source="p_custom"]').click();
  await cfg.locator('[data-use-source="p_custom"][aria-checked="true"]').waitFor();
  assert.deepEqual([state.vision.settings.enabled, state.vision.settings.source, state.vision.settings.local_model], [false, "dedicated", ""]);
  assert.doesNotMatch(await cfg.innerText(), /正在用/);
});

await scenario("账本一变就刷新语音来源，不等 4 秒；后到的旧状态不能盖住新的", null, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  const baseline = state.builtinStatusCalls;
  let release;
  state.gates.builtinStatus = new Promise((resolve) => { release = resolve; });
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await waitUntil(page, () => state.builtinStatusCalls === baseline + 1);
  state.local.asr = false;
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.registry.registry_revision += 1;
  // 账本快照由写入方直接更新；事件只负责让语音状态马上重读，不能靠 4 秒轮询。
  await refreshRegistry(page);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await waitUntil(page, () => state.builtinStatusCalls === baseline + 1, 400);
  release();
  await cfg.locator('[data-use-source="p_deepgram"][aria-checked="true"]').waitFor({ timeout: 2000 });
  await cfg.locator('[data-use-source="local:local"][aria-checked="false"]').waitFor({ timeout: 2000 });
  assert.equal(state.builtinStatusCalls, baseline + 2, "在途时再来的变更只补拉一次");
});

await scenario("页面藏着时，账本变更不额外读语音状态", null, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const before = { voice: state.builtinStatusCalls, vision: state.visionStatusCalls };
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
    window.dispatchEvent(new CustomEvent("moss:ai-registry-changed"));
  });
  const deadline = Date.now() + 500;
  while (Date.now() < deadline) {
    assert.deepEqual(
      { voice: state.builtinStatusCalls, vision: state.visionStatusCalls },
      before,
      "页面不可见时不能为账本变更再发请求",
    );
    await page.waitForTimeout(40);
  }
});

await scenario("视觉：绑定被别处改掉时不写入，并要重新选择", (state) => {
  useCloudVision(state);
  state.beforeVisionSave = (s) => {
    s.registry.slots.voice_vision = bind(s.registry, "p_deepgram", "nova-3");
    s.registry.registry_revision += 1;
    s.beforeVisionSave = null;
  };
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-use-source="p_custom"]').click();
  const failed = cfg.locator('[data-switch-result="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /已在别处换成/);
  assert.equal(await failed.locator("[data-retry-switch-btn]").count(), 0);
  assert.equal(state.visionSaves.length, 0, "绑定已经不是用户点的那一家，不能写入");
  assert.equal(state.vision.settings.local_model, "qwen3_vl_4b");
});

await scenario("槽位被清空后点原来那家：说明已被清空，不重试也不写入", (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  state.registry.slots.voice_asr = { mode: "unbound" };
  state.registry.registry_revision += 1;
  const before = state.localSaves.length;
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  const failed = cfg.locator('[data-switch-result="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /没有切换/);
  assert.match(await failed.innerText(), /已在别处被清空/);
  assert.equal(await failed.locator("[data-retry-switch-btn]").count(), 0);
  assert.equal(state.localSaves.length, before);
  assert.equal(state.local.asr, true);
});

await scenario("槽位换成已停用的另一家后点原来那家：说明换成了谁，不重试也不写入", (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  state.registry.slots.voice_asr = bind(state.registry, "p_assembly", "universal-streaming-multilingual");
  providerOf(state, "p_assembly").enabled = false;
  state.registry.registry_revision += 1;
  const before = state.localSaves.length;
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  const failed = cfg.locator('[data-switch-result="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /没有切换/);
  assert.match(await failed.innerText(), /已在别处换成/);
  assert.equal(await failed.locator("[data-retry-switch-btn]").count(), 0);
  assert.equal(state.localSaves.length, before);
  assert.equal(state.local.asr, true);
});

await scenario("同一家只是被停用、版本没变：仍说明不可用，并允许重试", (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  providerOf(state, "p_deepgram").enabled = false;
  const before = state.localSaves.length;
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  const failed = cfg.locator('[data-switch-result="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /停用|不可用/);
  assert.equal(await failed.locator("[data-retry-switch-btn]").count(), 1);
  assert.equal(state.localSaves.length, before);
});

await scenario("切云端却没带齐核对字段：直接说明，不写入", (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const before = state.localSaves.length;
  const result = await page.evaluate(async () => {
    const { applyBuiltinSources } = await import("/src/components/voice-builtin/sourceSwitch.js");
    return applyBuiltinSources(
      { setStatus() {} },
      [{ section: "asr", source: "cloud", target: { provider_id: "p_deepgram" } }],
    );
  });
  assert.equal(result.changed, true);
  assert.match(result.text, /没带上要核对的供应商、模型或地址范围/);
  assert.equal(state.localSaves.length, before);
  assert.equal(state.local.asr, true);
});

await scenario("视觉：新状态先到，409 的旧读取后到，不能把已关的开关打开", (state) => {
  useCloudVision(state);
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator("[data-provider-list]").waitFor();
  const baseline = state.visionStatusCalls;
  let release;
  state.beforeVisionSave = (s) => {
    s.registry.slots.voice_vision = bind(s.registry, "p_deepgram", "nova-3");
    s.registry.registry_revision += 1;
    s.beforeVisionSave = null;
    s.gates.visionStatus = new Promise((resolve) => { release = resolve; });
  };
  await cfg.locator('[data-use-source="p_custom"]').click();
  await waitUntil(page, () => state.visionStatusCalls >= baseline + 2 && release);
  state.vision.settings.enabled = false;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await page.waitForFunction(() => !document.querySelector("#voice-vision-enabled")?.checked);
  const callsBeforeLate = state.visionStatusCalls;
  release();
  await page.waitForTimeout(350);
  assert.equal(await page.locator("#voice-vision-enabled").isChecked(), false, "晚到的旧响应不能把视觉开关打开");
  assert.equal(state.visionSaves.length, 0);
  assert.ok(state.visionStatusCalls >= callsBeforeLate);
});

await scenario("语音：新状态先到，409 的旧读取后到，不能把来源盖回本地", (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  const baseline = state.builtinStatusCalls;
  let releaseSave;
  state.gates.localSave = new Promise((resolve) => { releaseSave = resolve; });
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  await waitUntil(page, () => state.localSaveEntered >= 1);
  state.registry.slots.voice_asr = bind(state.registry, "p_assembly", "universal-streaming-multilingual");
  state.registry.registry_revision += 1;
  let releaseStatus;
  state.gates.builtinStatus = new Promise((resolve) => { releaseStatus = resolve; });
  releaseSave();
  await waitUntil(page, () => state.builtinStatusCalls >= baseline + 2);
  state.local.asr = false;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  // 409 的读取和账本补拉走同一条队列：先放行旧读取，再等补拉把来源改过来。
  releaseStatus();
  await cfg.locator('[data-use-source="local:local"][aria-checked="false"]').waitFor();
  await page.waitForTimeout(350);
  assert.equal(await checked(cfg, "local:local"), "false", "晚到的旧读取不能把来源盖回本地");
});

await scenario("页面藏起之前已排队的语音补拉，藏起后不再发", null, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  await settle(page);
  const baseline = state.builtinStatusCalls;
  let release;
  state.gates.builtinStatus = new Promise((resolve) => { release = resolve; });
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await waitUntil(page, () => state.builtinStatusCalls === baseline + 1);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  release();
  const deadline = Date.now() + 450;
  while (Date.now() < deadline) {
    assert.equal(state.builtinStatusCalls, baseline + 1, "藏起后排队的账本补拉不能再发");
    await page.waitForTimeout(40);
  }
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await waitUntil(page, () => state.builtinStatusCalls > baseline + 1);
});

await scenario("页面藏起之前已排队的视觉补拉，藏起后不再发", null, async ({ page, state }) => {
  await openGroup(page, "vision");
  await settle(page);
  const baseline = state.visionStatusCalls;
  let release;
  state.gates.visionStatus = new Promise((resolve) => { release = resolve; });
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await waitUntil(page, () => state.visionStatusCalls === baseline + 1);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  release();
  const deadline = Date.now() + 450;
  while (Date.now() < deadline) {
    assert.equal(state.visionStatusCalls, baseline + 1, "藏起后排队的视觉补拉不能再发");
    await page.waitForTimeout(40);
  }
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await waitUntil(page, () => state.visionStatusCalls > baseline + 1);
});

await scenario("服务已停时保存成功仍停着，再启动才运行", (state) => {
  state.running = false;
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  await cfg.locator("[data-switch-result]").waitFor();
  assert.equal(state.local.asr, false);
  assert.equal(state.starts, 0);
  assert.equal(state.running, false, "保存成功不能把已停的服务标成运行中");
  await page.evaluate(async () => {
    const { voiceApi } = await import("/src/voiceApi.js");
    await voiceApi.builtinStart();
  });
  assert.equal(state.running, true);
  assert.equal(state.starts, 1);
});

// ── 混搭栏切云端必须带上点击时看见的绑定 ────────────────────────

const mixStatus = (page) => page.locator("#voice-builtin-mix-status");
const holdSave = (state) => {
  const entered = state.localSaveEntered;
  let release;
  state.gates.localSave = new Promise((resolve) => { release = resolve; });
  return { release, wait: (page) => waitUntil(page, () => state.localSaveEntered > entered) };
};
const waitShownScope = (page, slot) => page.waitForFunction(async (name) => {
  const { getAiRegistryState } = await import("/src/aiRegistryStore.js");
  const saved = getAiRegistryState().snapshot?.slots?.[name];
  return Boolean(saved?.provider_id && saved?.model_id && saved?.expected_binding_scope);
}, slot);
const rebindDuringSave = async (page, state, section, slot, providerId, modelId) => {
  const hold = holdSave(state);
  const saves = state.localSaves.length;
  await waitShownScope(page, slot);
  await page.locator(`#voice-builtin-mix-select-${section}`).selectOption("cloud");
  await hold.wait(page);
  state.registry.slots[slot] = bind(state.registry, providerId, modelId);
  state.registry.registry_revision += 1;
  hold.release();
  await mixStatus(page).waitFor();
  return saves;
};

await scenario("混搭栏识别：点击和保存之间改了绑定就不写", (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await page.locator("#voice-builtin-mix-select-asr").waitFor();
  const saves = await rebindDuringSave(page, state, "asr", "voice_asr", "p_assembly", "universal-streaming-multilingual");
  assert.equal(state.local.asr, true, "点击和保存之间绑定被改过，不能把识别切到云端");
  assert.equal(state.localSaves.length, saves, "对不上就不能写入");
  assert.match(await mixStatus(page).innerText(), /没有切换/);
});

await scenario("混搭栏合成：点击和保存之间改了绑定就不写", (state) => {
  state.local.tts = true;
  state.local.tts_model = "kokoro";
}, async ({ page, state }) => {
  await page.locator("#voice-builtin-mix-select-tts").waitFor();
  const saves = await rebindDuringSave(page, state, "tts", "voice_tts", "p_deepgram", "aura-2-thalia-en");
  assert.equal(state.local.tts, true, "点击和保存之间绑定被改过，不能把合成切到云端");
  assert.equal(state.localSaves.length, saves, "对不上就不能写入");
  assert.match(await mixStatus(page).innerText(), /没有切换/);
});

await scenario("混搭栏决策：点击和保存之间改了绑定就不写", (state) => {
  state.registry.slots.voice_jev = bind(state.registry, "p_custom", "jev-latest");
}, async ({ page, state }) => {
  await page.locator("#voice-builtin-mix-select-jev").waitFor();
  const saves = await rebindDuringSave(page, state, "jev", "voice_jev", "p_deepgram", "jev-latest");
  assert.equal(Boolean(state.local.jev_filter_enabled), false, "点击和保存之间绑定被改过，不能把决策切到云端");
  assert.equal(state.localSaves.length, saves, "对不上就不能写入");
  assert.match(await mixStatus(page).innerText(), /没有切换/);
});

await scenario("混搭栏识别：绑定没变时切云端带上核对", (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await waitShownScope(page, "voice_asr");
  await page.locator("#voice-builtin-mix-select-asr").selectOption("cloud");
  await mixStatus(page).filter({ hasText: "已切换为云端模型" }).waitFor();
  assert.deepEqual(
    state.localSaves.at(-1),
    cloudSwitchSave(state, "asr", "p_deepgram", "nova-3"),
    "绑定没变时，混搭栏切云端必须带上点击时的供应商、模型和地址范围",
  );
  assert.equal(state.local.asr, false);
});

await scenario("混搭栏合成：绑定没变时切云端带上核对", (state) => {
  state.local.tts = true;
  state.local.tts_model = "kokoro";
}, async ({ page, state }) => {
  await waitShownScope(page, "voice_tts");
  await page.locator("#voice-builtin-mix-select-tts").selectOption("cloud");
  await mixStatus(page).filter({ hasText: "已切换为云端模型" }).waitFor();
  assert.deepEqual(
    state.localSaves.at(-1),
    cloudSwitchSave(state, "tts", "p_edge", "edge-tts"),
    "绑定没变时，混搭栏切云端必须带上点击时的供应商、模型和地址范围",
  );
  assert.equal(state.local.tts, false);
});

await scenario("混搭栏决策：绑定没变时切云端带上核对", (state) => {
  state.registry.slots.voice_jev = bind(state.registry, "p_custom", "jev-latest");
}, async ({ page, state }) => {
  await waitShownScope(page, "voice_jev");
  await page.locator("#voice-builtin-mix-select-jev").selectOption("cloud");
  await mixStatus(page).filter({ hasText: "已切换为云端模型" }).waitFor();
  assert.deepEqual(state.localSaves.at(-1), {
    jev_filter_enabled: true,
    jev_model: "jev-latest",
    expected_slot_bindings: {
      voice_jev: {
        provider_id: "p_custom",
        model_id: "jev-latest",
        expected_binding_scope: state.registry.slots.voice_jev.expected_binding_scope,
      },
    },
  }, "绑定没变时，混搭栏切云端必须带上点击时的供应商、模型和地址范围");
  assert.equal(state.local.jev_filter_enabled, true);
  assert.equal(await page.locator("#voice-builtin-mix-select-jev").inputValue(), "cloud");
});

await scenario("视觉：开头那次读取被账本刷新追上，正常点一次仍只写一次", useCloudVision, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  const baseline = state.visionStatusCalls;
  let release;
  state.gates.visionStatus = new Promise((resolve) => { release = resolve; });
  await cfg.locator('[data-use-source="p_custom"]').click();
  await waitUntil(page, () => state.visionStatusCalls >= baseline + 1);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await waitUntil(page, () => state.visionStatusCalls >= baseline + 2);
  release();
  await page.waitForFunction(() => document.querySelector('[data-slot-configurator="voice_vision"] [data-switch-result]'));
  const failed = cfg.locator('[data-switch-result="failed"]');
  if (await failed.count()) assert.fail(`不应误报没切换：${await failed.innerText()}`);
  assert.equal(state.visionSaves.length, 1, "账本刷新追上开头那次读取时，正常点一次仍应写入且只写一次");
  assert.deepEqual(
    [state.visionSaves[0].enabled, state.visionSaves[0].source, state.visionSaves[0].local_model],
    [true, "dedicated", ""],
  );
  assert.equal(await checked(cfg, "p_custom"), "true");
});

await scenario("视觉：开头那次读取期间开关被关掉，不写且页面显示为关", useCloudVision, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  const baseline = state.visionStatusCalls;
  let release;
  state.gates.visionStatus = new Promise((resolve) => { release = resolve; });
  await cfg.locator('[data-use-source="p_custom"]').click();
  await waitUntil(page, () => state.visionStatusCalls >= baseline + 1);
  state.vision.settings.enabled = false;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await page.waitForFunction(() => document.querySelector("#voice-vision-enabled") && !document.querySelector("#voice-vision-enabled").checked);
  release();
  const failed = cfg.locator('[data-switch-result="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /视觉理解刚在别处关闭/);
  assert.equal(state.visionSaves.length, 0, "视觉理解已经关掉，不能再写入");
  await page.waitForTimeout(350);
  assert.equal(await page.locator("#voice-vision-enabled").isChecked(), false, "旧的读取不能把开关显示回开");
});

await scenario("不可用分支的旧读取不能盖住更新的来源", (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
}, async ({ page, state }) => {
  await openGroup(page, "builtin-model-asr");
  const cfg = cfgOf(page, "voice_asr");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  const saves = state.localSaves.length;
  let release;
  state.gates.builtinStatus = new Promise((resolve) => { release = resolve; });
  state.registry.slots.voice_asr = { mode: "unbound" };
  state.registry.registry_revision += 1;
  const baseline = state.builtinStatusCalls;
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  await waitUntil(page, () => state.builtinStatusCalls >= baseline + 1);
  state.registry.slots.voice_asr = bind(state.registry, "p_assembly", "universal-streaming-multilingual");
  state.registry.registry_revision += 1;
  state.local.asr = false;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await cfg.locator('[data-use-source="local:local"][aria-checked="false"]').waitFor();
  release();
  const failed = cfg.locator('[data-switch-result="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /没有切换/);
  assert.equal(await checked(cfg, "local:local"), "false", "较早的读取不能把来源盖回本地");
  assert.equal(state.localSaves.length, saves, "绑定已经对不上，不能写入");
});

// ── 供应商、模型和地址范围必须来自同一次语音状态 ────────────────

const jevNote = (page) => page.locator("#voice-jev-detail-result");
const ensureJevOpen = async (page) => {
  const header = page.locator("#voice-group-builtin-model-jev > .voice-group-h");
  if (await header.getAttribute("aria-expanded") !== "true") await header.click();
};
const cloudTarget = (state, section, providerId, modelId) => ({
  providerId,
  modelId,
  scope: state.registry.slots[`voice_${section}`].expected_binding_scope,
});
const readNote = async (locator) => (await locator.count() ? locator.innerText() : "");
const waitForOutcome = async (locator, beforeNote) => {
  const deadline = Date.now() + 4000;
  let note = beforeNote;
  while (Date.now() < deadline) {
    note = await readNote(locator);
    if (note !== beforeNote && /已切换为云端模型|已保存|没有切换|对不上|请在下方/.test(note)) return note;
    await locator.page().waitForTimeout(30);
  }
  return note;
};
const expectCloudSwitch = async (page, state, section, want) => {
  const beforeAttempts = state.localSaveAttempts.length;
  const beforeNote = await readNote(mixStatus(page));
  await page.locator(`#voice-builtin-mix-select-${section}`).selectOption("cloud");
  const note = await waitForOutcome(mixStatus(page), beforeNote);
  const sentNow = state.localSaveAttempts.length > beforeAttempts ? state.localSaveAttempts.at(-1) : null;
  const got = sentNow?.expected_slot_bindings?.[`voice_${section}`];
  const scopeOk = JSON.stringify(got?.expected_binding_scope) === JSON.stringify(want.scope);
  if (!note.includes("已切换为云端模型") || state.localSaveAttempts.length === beforeAttempts || got?.provider_id !== want.providerId || got?.model_id !== want.modelId || !scopeOk) {
    throw new Error(`没切到云端，提示是「${note}」，发出 ${JSON.stringify(got ?? null)}`);
  }
};
const expectJevCheck = async (page, state, want) => {
  await ensureJevOpen(page);
  const beforeAttempts = state.localSaveAttempts.length;
  const beforeNote = await readNote(jevNote(page));
  await page.locator("#voice-builtin-jev-filter-enabled").click();
  const note = await waitForOutcome(jevNote(page), beforeNote);
  const sentNow = state.localSaveAttempts.length > beforeAttempts ? state.localSaveAttempts.at(-1) : null;
  const got = sentNow?.expected_slot_bindings?.voice_jev;
  const scopeOk = JSON.stringify(got?.expected_binding_scope) === JSON.stringify(want.scope);
  const checked = await page.locator("#voice-builtin-jev-filter-enabled").isChecked();
  if (!(note.includes("已保存") || note.includes("已切换为云端模型")) || state.localSaveAttempts.length === beforeAttempts || got?.provider_id !== want.providerId || got?.model_id !== want.modelId || !scopeOk || !checked) {
    throw new Error(`勾选没切到云端，提示是「${note}」，发出 ${JSON.stringify(got ?? null)}`);
  }
};
const eachSurface = async (page, state, spec) => {
  const problems = [];
  const run = async (name, fn) => {
    try { await fn(); } catch (error) { problems.push(`${name}: ${String(error.message).split("\n").slice(0, 3).join(" | ")}`); }
  };
  await run("识别", () => expectCloudSwitch(page, state, "asr", spec.asr));
  await run("合成", () => expectCloudSwitch(page, state, "tts", spec.tts));
  await run("决策", () => expectCloudSwitch(page, state, "jev", spec.jev));
  if (state.local.jev_filter_enabled) {
    await page.locator("#voice-builtin-mix-select-jev").selectOption("off");
    await mixStatus(page).filter({ hasText: "已关闭" }).waitFor();
  }
  await run("勾选", () => expectJevCheck(page, state, spec.jev));
  if (problems.length) throw new Error(problems.join("\n"));
};
const readyLocal = (state) => {
  state.registry.slots.voice_asr = bind(state.registry, "p_deepgram", "nova-3");
  state.local.asr = true;
  state.local.tts = true;
  state.local.tts_model = "kokoro";
  state.registry.slots.voice_jev = bind(state.registry, "p_custom", "jev-latest");
};
const conflictThenReselect = async (page, state, section, next) => {
  const slot = `voice_${section}`;
  await waitShownScope(page, slot);
  const hold = holdSave(state);
  const saves = state.localSaves.length;
  try {
    await page.locator(`#voice-builtin-mix-select-${section}`).selectOption("cloud");
    await hold.wait(page);
    state.registry.slots[slot] = bind(state.registry, next.providerId, next.modelId);
    state.registry.registry_revision += 1;
    hold.release();
    await mixStatus(page).filter({ hasText: "没有切换" }).waitFor();
    assert.equal(state.localSaves.length, saves, `${section} 第一次被拦下不能写入`);
    await page.locator(`#voice-builtin-mix-select-${section} option[value="cloud"]`, { hasText: next.name }).waitFor({ state: "attached" });
    await expectCloudSwitch(page, state, section, cloudTarget(state, section, next.providerId, next.modelId));
  } finally {
    hold.release();
  }
};

await scenario("轮询更新到新绑定后，混搭栏和决策勾选仍能切云端", readyLocal, async ({ page, state }) => {
  await page.locator("#voice-builtin-mix-select-asr").waitFor();
  await waitShownScope(page, "voice_asr");
  await waitShownScope(page, "voice_tts");
  await waitShownScope(page, "voice_jev");
  state.registry.slots.voice_asr = bind(state.registry, "p_assembly", "universal-streaming-multilingual");
  state.registry.slots.voice_tts = bind(state.registry, "p_deepgram", "aura-2-thalia-en");
  state.registry.slots.voice_jev = bind(state.registry, "p_assembly", "jev-latest");
  state.registry.registry_revision += 1;
  await page.locator('#voice-builtin-mix-select-asr option[value="cloud"]', { hasText: "AssemblyAI" }).waitFor({ state: "attached", timeout: 8000 });
  await page.locator('#voice-builtin-mix-select-tts option[value="cloud"]', { hasText: "Deepgram" }).waitFor({ state: "attached", timeout: 8000 });
  const snap = await page.evaluate(async () => {
    const { getAiRegistryState } = await import("/src/aiRegistryStore.js");
    return getAiRegistryState().snapshot?.slots?.voice_asr?.provider_id ?? null;
  });
  assert.equal(snap, "p_deepgram", "轮询只刷新语音状态，账本快照仍是旧的一家");
  await eachSurface(page, state, {
    asr: cloudTarget(state, "asr", "p_assembly", "universal-streaming-multilingual"),
    tts: cloudTarget(state, "tts", "p_deepgram", "aura-2-thalia-en"),
    jev: cloudTarget(state, "jev", "p_assembly", "jev-latest"),
  });
});

await scenario("保存被拦下后按提示重选，混搭栏能切到新的一家", readyLocal, async ({ page, state }) => {
  const problems = [];
  const run = async (name, fn) => {
    try { await fn(); } catch (error) { problems.push(`${name}: ${String(error.message).split("\n").slice(0, 3).join(" | ")}`); }
  };
  await run("识别", () => conflictThenReselect(page, state, "asr", { providerId: "p_assembly", modelId: "universal-streaming-multilingual", name: "AssemblyAI" }));
  await run("合成", () => conflictThenReselect(page, state, "tts", { providerId: "p_deepgram", modelId: "aura-2-thalia-en", name: "Deepgram" }));
  await run("决策", () => conflictThenReselect(page, state, "jev", { providerId: "p_assembly", modelId: "jev-latest", name: "AssemblyAI" }));
  if (problems.length) throw new Error(problems.join("\n"));
});

await scenario("决策勾选被拦下后按提示重选，能切到新的一家", readyLocal, async ({ page, state }) => {
  await ensureJevOpen(page);
  await waitShownScope(page, "voice_jev");
  const hold = holdSave(state);
  const saves = state.localSaves.length;
  try {
    await page.locator("#voice-builtin-jev-filter-enabled").click();
    await hold.wait(page);
    state.registry.slots.voice_jev = bind(state.registry, "p_deepgram", "jev-latest");
    state.registry.registry_revision += 1;
    hold.release();
    await jevNote(page).filter({ hasText: "没有切换" }).waitFor();
    assert.equal(state.localSaves.length, saves, "第一次被拦下不能写入");
    assert.equal(await page.locator("#voice-builtin-jev-filter-enabled").isChecked(), false);
    await expectJevCheck(page, state, cloudTarget(state, "jev", "p_deepgram", "jev-latest"));
  } finally {
    hold.release();
  }
});

await scenario("首次读账本失败后，混搭栏和决策勾选仍能切云端", (state) => {
  state.refreshFails = true;
  readyLocal(state);
}, async ({ page, state }) => {
  await page.locator("#voice-builtin-mix-select-asr").waitFor();
  const snap = await page.evaluate(async () => {
    const { getAiRegistryState } = await import("/src/aiRegistryStore.js");
    return getAiRegistryState().snapshot?.slots?.voice_asr?.provider_id ?? null;
  });
  assert.equal(snap, null, "账本没读到，快照里没有识别供应商");
  await eachSurface(page, state, {
    asr: cloudTarget(state, "asr", "p_deepgram", "nova-3"),
    tts: cloudTarget(state, "tts", "p_edge", "edge-tts"),
    jev: cloudTarget(state, "jev", "p_custom", "jev-latest"),
  });
});

await scenario("别处改地址并重新确认后，混搭栏和决策勾选按新范围切云端", readyLocal, async ({ page, state }) => {
  await waitShownScope(page, "voice_asr");
  await waitShownScope(page, "voice_tts");
  await waitShownScope(page, "voice_jev");
  const old = {};
  const reconfirm = (id, baseUrl, slot) => {
    old[slot] = structuredClone(state.registry.slots[slot].expected_binding_scope);
    moveProvider(state, id, baseUrl);
    const provider = state.registry.providers.find((item) => item.id === id);
    state.registry.slots[slot].expected_binding_scope = structuredClone(provider.binding_scope);
  };
  reconfirm("p_deepgram", "https://asr-moved.example", "voice_asr");
  reconfirm("p_edge", "wss://tts-moved.example", "voice_tts");
  reconfirm("p_custom", "https://jev-moved.example", "voice_jev");
  const baseline = state.builtinStatusCalls;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await waitUntil(page, () => state.builtinStatusCalls > baseline, 4000);
  const snap = await page.evaluate(async () => {
    const { getAiRegistryState } = await import("/src/aiRegistryStore.js");
    const slots = getAiRegistryState().snapshot?.slots || {};
    return {
      voice_asr: slots.voice_asr?.expected_binding_scope ?? null,
      voice_tts: slots.voice_tts?.expected_binding_scope ?? null,
      voice_jev: slots.voice_jev?.expected_binding_scope ?? null,
    };
  });
  assert.deepEqual(snap.voice_asr, old.voice_asr, "重新确认后页面快照仍是识别的旧地址");
  assert.deepEqual(snap.voice_tts, old.voice_tts, "重新确认后页面快照仍是合成的旧地址");
  assert.deepEqual(snap.voice_jev, old.voice_jev, "重新确认后页面快照仍是决策的旧地址");
  await eachSurface(page, state, {
    asr: cloudTarget(state, "asr", "p_deepgram", "nova-3"),
    tts: cloudTarget(state, "tts", "p_edge", "edge-tts"),
    jev: cloudTarget(state, "jev", "p_custom", "jev-latest"),
  });
});

await scenario("决策槽没配置时，勾选提示去下面选，并且不写入", (state) => {
  state.registry.slots.voice_jev = { mode: "unbound" };
}, async ({ page, state }) => {
  await ensureJevOpen(page);
  const saves = state.localSaves.length;
  await page.locator("#voice-builtin-jev-filter-enabled").click();
  await jevNote(page).waitFor();
  assert.equal(await jevNote(page).innerText(), "请在下方直接选择云端服务商与模型。");
  assert.equal(state.localSaves.length, saves, "没配置就不能写入");
  assert.equal(await page.locator("#voice-builtin-jev-filter-enabled").isChecked(), false);
});

await scenario("视觉：开头读取期间别处关掉留图，不写，重选后仍是关", (state) => {
  useCloudVision(state);
  state.vision.settings.keep_in_history = true;
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await page.locator("#voice-vision-keep-image").waitFor();
  assert.equal(await page.locator("#voice-vision-keep-image").isChecked(), true);
  const baseline = state.visionStatusCalls;
  let release;
  state.gates.visionStatus = new Promise((resolve) => { release = resolve; });
  await cfg.locator('[data-use-source="p_custom"]').click();
  await waitUntil(page, () => state.visionStatusCalls >= baseline + 1);
  state.vision.settings.keep_in_history = false;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await page.waitForFunction(() => {
    const box = document.querySelector("#voice-vision-keep-image");
    return box && !box.checked;
  });
  release();
  const result = cfg.locator("[data-switch-result]");
  await result.waitFor();
  const text = await result.innerText();
  assert.match(text, /留图设置刚在别处改过/, text);
  assert.equal(state.visionSaves.length, 0, "留图已经关掉，不能再写入");
  await page.waitForTimeout(350);
  assert.equal(await page.locator("#voice-vision-keep-image").isChecked(), false, "旧的读取不能把留图重新打开");
  await cfg.locator('[data-use-source="p_custom"]').click();
  await page.waitForFunction(() => {
    const el = document.querySelector('[data-slot-configurator="voice_vision"] [data-switch-result]');
    return el && !el.textContent.includes("留图");
  });
  assert.equal(state.visionSaves.length, 1, "按提示重选后应写入一次");
  assert.equal(state.visionSaves[0].keep_in_history, false, "重选不能把留图打开");
  assert.equal(await page.locator("#voice-vision-keep-image").isChecked(), false);
});

finish();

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
  assert.deepEqual(state.localSaves, [{ asr: false }], "保存成功就要接着切换");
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
    assert.deepEqual(state.localSaves, [{ tts: false }], "不能只启动服务，否则仍是克隆声");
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
  assert.deepEqual(state.localSaves, [{ asr: false }]);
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

finish();

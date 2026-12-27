// 模型配置两层结构的浏览器测试：来源列表 → 供应商详情（地址、密钥、模型）。
// 真实卡片与状态钩子 + 有状态的假账本 / 假语音服务，密钥全是假的，不发外部请求。
// Run: node tests/ai-provider-list.browser.mjs   （在 frontend/ 下；设 MOSS_SHOT_DIR 时顺带存截图）
import assert from "node:assert/strict";
import path from "node:path";
import { FAKE_KEYS, openGroup, openRegistryFixture, pickModel } from "./_ai-registry-fixture.mjs";

const shotDir = process.env.MOSS_SHOT_DIR || "";

const screenOf = (cfg) => cfg.getAttribute("data-source-screen");
const isOn = (cfg, key) => cfg.locator(`[data-use-source="${key}"]`).getAttribute("aria-checked");
const top = async (locator) => (await locator.boundingBox()).y;

/** 整个配置器连同分组摘要，所有状态标记都不能写“正在用”。 */
async function assertNothingActive(group, why, atLeast = 2) {
  const marks = group.locator("[data-bound-state]");
  assert.ok(await marks.count() >= atLeast, `${why}：状态标记应该在`);
  for (const text of await marks.allInnerTexts()) assert.doesNotMatch(text, /正在用/, why);
  assert.doesNotMatch(await group.innerText(), /正在用/, why);
}

async function withFixture(name, options, run) {
  const env = await openRegistryFixture(options);
  try {
    await run(env);
    assert.deepEqual(env.pageErrors, [], `${name} 页面不能有未捕获异常`);
    console.log(`✓ ${name}`);
  } finally {
    await env.close();
  }
}

await withFixture("一次点击保存并切到云端，留在当前页；列表可来回切换", {}, async ({ page, state }) => {
  const group = await openGroup(page, "builtin-model-asr");
  const cfg = group.locator('[data-slot-configurator="voice_asr"]');
  // 第一层：本地与各家供应商都在，一眼看到域名、可用模型数与密钥头尾
  assert.equal(await screenOf(cfg), "list");
  assert.equal(await cfg.locator("[data-model-id]").count(), 0, "第一层不显示模型");
  assert.equal(await isOn(cfg, "local:local"), "true");
  const row = await cfg.locator('[data-source-row="p_deepgram"]').innerText();
  assert.match(row, /api\.deepgram\.com · 2 个可用模型/);
  assert.match(row, /fake••••tail/);

  // 没选过模型：点选用只进详情，不替用户猜
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  assert.equal(await screenOf(cfg), "provider");
  assert.equal(state.slotPuts.length, 0);

  // 第二层自上而下：地址、密钥、模型
  const address = cfg.locator('[data-provider-address="p_deepgram"]');
  const key = cfg.locator('[data-keybar-provider="p_deepgram"]');
  const models = cfg.locator('[data-model-id="nova-3"]');
  assert.match(await address.innerText(), /https:\/\/api\.deepgram\.com/);
  assert.equal(await address.locator('[data-edit-address-btn]').count(), 0, "官方地址只读");
  assert.ok(await top(address) < await top(key) && await top(key) < await top(models));

  // 一次点击：绑定与实际来源都变
  await models.locator("[data-model-pick]").click();
  await cfg.locator('[data-confirm-model-btn="true"]').click();
  await cfg.locator('[data-switch-result="ok"]').waitFor();
  assert.equal(state.registry.slots.voice_asr.model_id, "nova-3");
  assert.equal(state.local.asr, false);
  assert.equal(await screenOf(cfg), "provider", "确认后留在第二层");
  assert.ok(await models.isVisible(), "模型列表不收起");
  assert.match(await cfg.locator('[data-switch-result="ok"]').innerText(), /内置服务已重启/);
  assert.equal(await cfg.locator("[data-anchor-bar]").getAttribute("data-anchor-state"), "active");

  // 列表里切回本地，再切回 Deepgram（记得上次的模型）
  await cfg.locator("[data-source-back]").click();
  assert.equal(await isOn(cfg, "p_deepgram"), "true");
  await cfg.locator('[data-use-source="local:local"]').click();
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  assert.equal(state.local.asr, true);
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  await cfg.locator('[data-use-source="p_deepgram"][aria-checked="true"]').waitFor();
  assert.equal(state.local.asr, false);

  // 换成另一家再切回，恢复 nova-3，不用重选
  await pickModel(cfg, "p_assembly", "universal-streaming-multilingual");
  await page.waitForFunction(() => document.querySelector("[data-anchor-bar=voice_asr]")?.dataset.anchorState === "active");
  await cfg.locator("[data-source-back]").click();
  await cfg.locator('[data-use-source="p_deepgram"]').click();
  await cfg.locator('[data-use-source="p_deepgram"][aria-checked="true"]').waitFor();
  assert.equal(state.registry.slots.voice_asr.model_id, "nova-3");
  assert.equal(await screenOf(cfg), "list");
  // 缺密钥的供应商点选用进详情填密钥，不会被绑定
  await cfg.locator('[data-use-source="p_nokey"]').click();
  assert.equal(await screenOf(cfg), "provider");
  assert.equal(state.registry.slots.voice_asr.provider_id, "p_deepgram");
});

await withFixture("模型已保存但服务没起来：两件事分开说，重试能恢复", {}, async ({ page, state }) => {
  state.localSaveMode = "restart_fails";
  const group = await openGroup(page, "builtin-model-asr");
  const cfg = group.locator('[data-slot-configurator="voice_asr"]');
  await pickModel(cfg, "p_deepgram", "nova-3");
  const failed = cfg.locator('[data-switch-result="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /模型已保存，但没切换成功：内置语音服务没有启动起来（.*端口被占用/);
  const anchor = cfg.locator("[data-anchor-bar]");
  await assertNothingActive(group, "服务停着时，底栏、模型行和分组摘要都不能写正在用");
  await cfg.locator("[data-source-back]").click();
  await assertNothingActive(group, "服务停着时，来源列表也不能写正在用", 1);
  await cfg.locator('[data-open-source="p_deepgram"]').click();
  // 等过一次 4 秒轮询，失败提示仍在，也不会翻成“正在用”
  await page.waitForTimeout(4_500);
  assert.ok(await failed.isVisible());
  await assertNothingActive(group, "轮询后仍不能写正在用");
  await failed.locator("[data-retry-switch-btn]").click();
  await failed.waitFor(); // 点击时先清掉旧结果，再次出现说明重试又失败了
  assert.equal(state.starts, 1);
  state.localSaveMode = "ok";
  await failed.locator("[data-retry-switch-btn]").click();
  await cfg.locator('[data-switch-result="ok"]').waitFor();
  assert.equal(state.running, true);
  assert.equal(state.slotPuts.length, 1, "重试不重复保存模型");
  assert.match(await anchor.innerText(), /正在用/);
});

await withFixture("完整密钥只在点眼睛后出现，离开、替换、收起分组都清除", {}, async ({ page, state }) => {
  const group = await openGroup(page, "builtin-model-asr");
  const cfg = group.locator('[data-slot-configurator="voice_asr"]');
  const plain = FAKE_KEYS.p_deepgram;
  const eye = cfg.locator("[data-key-reveal-btn]");
  const leaked = () => page.evaluate((key) => document.documentElement.outerHTML.includes(key)
    || JSON.stringify({ ...localStorage }).includes(key) || JSON.stringify({ ...sessionStorage }).includes(key), plain);
  await cfg.locator('[data-open-source="p_deepgram"]').click();
  assert.deepEqual(state.reveals, [], "没点眼睛不能请求明文");
  assert.equal(await leaked(), false);
  await eye.click();
  await cfg.locator('[data-key-value="plain"]').waitFor();
  assert.equal(await cfg.locator("[data-key-value]").innerText(), plain);
  await eye.click();
  assert.equal(await leaked(), false, "再点隐藏");
  // 返回列表
  await eye.click();
  await cfg.locator('[data-key-value="plain"]').waitFor();
  await cfg.locator("[data-source-back]").click();
  assert.equal(await leaked(), false);
  await cfg.locator('[data-open-source="p_deepgram"]').click();
  assert.equal(await cfg.locator("[data-key-value]").getAttribute("data-key-value"), "masked");
  // 收起分组
  await eye.click();
  await cfg.locator('[data-key-value="plain"]').waitFor();
  await group.locator("> .voice-group-h, > [data-group-toggle]").first().click();
  await page.waitForFunction(() => !document.querySelector('[data-key-value="plain"]'));
  await group.locator("> .voice-group-h, > [data-group-toggle]").first().click();
  // 替换密钥
  await eye.click();
  await cfg.locator('[data-key-value="plain"]').waitFor();
  await cfg.getByRole("button", { name: "替换密钥" }).click();
  assert.equal(await leaked(), false);
  await cfg.getByLabel("Deepgram 的新密钥").fill("fakekey-deepgram-replaced-0123456789-done");
  await cfg.getByRole("button", { name: "保存新密钥" }).click();
  await cfg.locator('[data-key-value="masked"]').waitFor();
  assert.match(await cfg.locator("[data-key-value]").innerText(), /done$/);
  // 总管抽屉用同一个显示组件
  await cfg.locator("[data-source-back]").click();
  await cfg.locator("[data-manage-keys-btn]").click();
  const card = page.locator('[data-km-provider-id="p_custom"]');
  await card.locator("[data-key-reveal-btn]").click();
  await card.locator('[data-key-value="plain"]').waitFor();
  assert.equal(await card.locator("[data-key-value]").innerText(), FAKE_KEYS.p_custom);
});

await withFixture("改地址不带旧密钥，换源站后要重新确认才算在用", {}, async ({ page, state }) => {
  const group = await openGroup(page, "fixture-draw");
  const cfg = group.locator('[data-slot-configurator="draw_image"]');
  assert.equal(await cfg.locator('[data-source-row^="local:"]').count(), 0, "没有本地来源的槽位不显示本地行");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.locator("[data-edit-address-btn]").click();
  await cfg.getByLabel("自建中转 的接口地址").fill("https://relay-two.example.com/v1");
  await cfg.getByRole("button", { name: "保存地址" }).click();
  const newKey = cfg.getByLabel("新地址的密钥");
  await newKey.waitFor();
  assert.equal(state.registry.providers.find((p) => p.id === "p_custom").base_url, "https://relay.example.com/v1", "没填新密钥前不改");
  assert.equal(await cfg.getByRole("button", { name: "保存地址" }).isDisabled(), true);
  await newKey.fill("sk-" + "fakekey-second-0123456789-next");
  await cfg.getByRole("button", { name: "保存地址" }).click();
  await cfg.locator("[data-address-value]", { hasText: "relay-two" }).waitFor();
  assert.equal(state.providerPuts.at(-1).body.key_action.action, "set");
  assert.equal(await cfg.locator("[data-anchor-bar]").getAttribute("data-anchor-state"), "override");
  await cfg.locator('[data-confirm-model-btn="true"]').click();
  await page.waitForFunction(() => document.querySelector("#voice-group-fixture-draw [data-anchor-bar=draw_image]")?.dataset.anchorState === "active");
  assert.equal(state.registry.slots.draw_image.expected_binding_scope.canonical_origin, "https://relay-two.example.com:443");
});

await withFixture("供应商能在详情页直接删除；在用时先说清影响，取消不写入", {}, async ({ page, state }) => {
  const group = await openGroup(page, "fixture-draw");
  const cfg = group.locator('[data-slot-configurator="draw_image"]');
  const dialog = page.locator('[data-testid="app-dialog"]');
  assert.equal(state.registry.slots.draw_image.provider_id, "p_custom");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.locator('[data-delete-provider-btn="true"]').click();
  await dialog.waitFor();
  assert.match(await dialog.innerText(), /正在用它，删除后要重新选模型。删除后无法恢复/);
  await dialog.locator('[data-dialog-action="cancel"]').click();
  await dialog.waitFor({ state: "detached" });
  assert.deepEqual(state.providerDeletes, [], "取消不能发删除请求");
  const revision = state.registry.registry_revision;
  await cfg.locator('[data-delete-provider-btn="true"]').click();
  await dialog.getByRole("button", { name: "删除", exact: true }).click();
  await cfg.locator('[role="status"]', { hasText: "已删除「自建中转」" }).waitFor();
  assert.deepEqual(state.providerDeletes, [{ id: "p_custom", body: { expected_registry_revision: revision, unbind_in_use: true } }]);
  assert.equal(await screenOf(cfg), "list", "删完回到供应商列表");
  assert.equal(await cfg.locator('[data-source-row="p_custom"]').count(), 0);
  assert.equal(state.registry.slots.draw_image.mode, "unbound");

  // 没有功能在用的，不带解除标记，也不吓人
  const unused = state.registry.providers.find((p) => !Object.values(state.registry.slots).some((slot) => slot.provider_id === p.id || slot.fallback?.provider_id === p.id)
    && p.models.some((m) => m.capabilities?.image_gen));
  if (unused) {
    await cfg.locator(`[data-open-source="${unused.id}"]`).click();
    await cfg.locator('[data-delete-provider-btn="true"]').click();
    assert.doesNotMatch(await dialog.innerText(), /正在用它/);
    await dialog.getByRole("button", { name: "删除", exact: true }).click();
    await cfg.locator('[role="status"]', { hasText: "已删除" }).waitFor();
    assert.equal("unbind_in_use" in state.providerDeletes.at(-1).body, false);
  }
});

await withFixture("Colab 接管时只保存不切换，并讲清原因", {}, async ({ page, state }) => {
  state.colab = true;
  const group = await openGroup(page, "builtin-model-tts");
  const cfg = group.locator('[data-slot-configurator="voice_tts"]');
  await cfg.locator("[data-runtime-note]").waitFor();
  assert.match(await cfg.locator("[data-runtime-note]").innerText(), /Colab 临时接管.*关闭 Colab 接管后/);
  assert.equal(await cfg.locator('[data-use-source="p_edge"]').isDisabled(), true);
  assert.equal(await cfg.locator('[data-use-source="local:local"]').isDisabled(), true);
  await cfg.locator('[data-open-source="p_deepgram"]').click();
  await cfg.locator('[data-model-id="aura-2-thalia-en"] [data-model-pick]').click();
  const confirm = cfg.locator('[data-confirm-model-btn="true"]');
  assert.equal((await confirm.innerText()).trim(), "保存这个模型");
  await confirm.click();
  await page.waitForFunction(() => document.querySelector("[data-anchor-bar=voice_tts]")?.dataset.anchorState === "override");
  assert.equal(state.registry.slots.voice_tts.provider_id, "p_deepgram");
  assert.deepEqual(state.localSaves, []);
});

for (const [name, viewport] of [["宽窗口", { width: 1280, height: 900 }], ["窄窗口", { width: 480, height: 860 }]]) {
  await withFixture(`${name}两层界面不横向溢出`, { viewport }, async ({ page }) => {
    for (const [group, slot, provider] of [
      ["builtin-model-asr", "voice_asr", "p_deepgram"],
      ["builtin-model-llm", "voice_llm", "p_custom"],
      ["builtin-model-tts", "voice_tts", "p_edge"],
      ["vision", "voice_vision", "p_custom"],
      ["fixture-draw", "draw_image", "p_custom"],
    ]) {
      const el = await openGroup(page, group);
      const cfg = el.locator(`[data-slot-configurator="${slot}"]`);
      await cfg.locator("[data-provider-list]").waitFor();
      for (const layer of ["list", "provider"]) {
        if (layer === "provider") await cfg.locator(`[data-open-source="${provider}"]`).click();
        const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
        assert.ok(overflow <= 0, `${slot} ${layer} 横向溢出 ${overflow}px`);
        if (shotDir) await el.screenshot({ path: path.join(shotDir, `${slot}-${layer}-${viewport.width}.png`) });
      }
      await el.locator("> .voice-group-h, > [data-group-toggle]").first().click();
    }
  });
}

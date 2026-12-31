// 视觉来源切换、冲突后的状态刷新和页面隐藏时的请求取消。
// 假账本按真实后端核对版本号与地址范围；密钥全是假的，不发外部请求。
import assert from "node:assert/strict";
import { bind, createScenarios, openGroup, refreshRegistry } from "./_ai-registry-fixture.mjs";
import { cfgOf, checked, settle, providerOf, waitUntil, waitShownScope, useCloudVision } from "./_ai-source-switch.mjs";

const { scenario, finish } = createScenarios();

// ── 视觉理解 ────────────────────────────────────────────────────

await scenario("视觉：自动、本地、对话模型与供应商同在一张列表，一次点击就换，不动摄像头与留图", useCloudVision, async ({ page, state }) => {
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
    assert.deepEqual([saved.keep_in_history, saved.source, saved.local_model], [false, source, localModel]);
    assert.equal("enabled" in saved, false, "视觉总开关已取消，不再提交");
  }
  assert.deepEqual(state.vision.settings.voice_cameras, { lan_enabled: true });
  // 没下载的本地视觉模型可以直接下载并启用
  await cfg.locator('[data-open-source="local:local"]').click();
  const missing = cfg.locator('[data-local-vision="qwen3_vl_2b"]');
  assert.equal(await missing.locator('button[role="radio"]').isDisabled(), false);
  assert.equal(await missing.getByRole("button", { name: "下载并启用" }).count(), 1);
});

await scenario("视觉：切换失败后别处改了留图和摄像头，旧重试不写入，不覆盖别处的改动", (state) => {
  useCloudVision(state);
  state.vision.saveFails = true;
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-open-source="p_custom"]').click();
  await cfg.locator('[data-confirm-model-btn="true"]').click();
  const retry = cfg.locator("[data-retry-switch-btn]");
  await retry.waitFor();
  // 别的窗口改了留图和摄像头；这个页面还没刷新到
  state.vision.saveFails = false;
  state.vision.settings = { ...state.vision.settings, keep_in_history: true, voice_cameras: { lan_enabled: false } };
  const before = state.visionSaves.length;
  await retry.click();
  await settle(page);
  assert.equal(state.vision.settings.keep_in_history, true, "旧重试不能把留图改回去");
  assert.deepEqual(state.vision.settings.voice_cameras, { lan_enabled: false }, "也不能用旧摄像头设置覆盖");
  assert.equal(state.visionSaves.length, before);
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

await scenario("视觉：没有看图模型时说明原因；看图工具被关掉时不说正在用", (state) => {
  useCloudVision(state);
  state.vision.status = { ready: false, resolved_target: { kind: "unconfigured", reason: "no_vision_profile" }, unavailable_reason: "现在看不了图：还没有可用的看图模型" };
}, async ({ page, state }) => {
  await openGroup(page, "vision");
  const reason = page.locator("#voice-vision-unavailable");
  await reason.filter({ hasText: "还没有可用的看图模型" }).waitFor();
  assert.equal(await page.locator("#voice-vision-enabled").count(), 0, "不再有视觉总开关");
  state.vision.status = { ready: false, resolved_target: { kind: "disabled" }, unavailable_reason: "看摄像头的工具已关闭" };
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await reason.filter({ hasText: "看摄像头的工具已关闭" }).waitFor();
  assert.match(await page.locator("#voice-group-vision > [data-voice-group-header]").innerText(), /看图工具已关闭/);
  assert.doesNotMatch(await cfgOf(page, "voice_vision").innerText(), /正在用/);
  state.vision.status = null;
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await reason.waitFor({ state: "detached" });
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
  await waitShownScope(page, "voice_asr");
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
  await waitShownScope(page, "voice_asr");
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
  await waitShownScope(page, "voice_asr");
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
    const { applyBuiltinSources } = await import("/src/features/voice/builtin/sourceSwitch.js");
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

await scenario("视觉：新状态先到，409 的旧读取后到，不能把已改的留图盖回去", (state) => {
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
  state.vision.settings.keep_in_history = true;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await page.locator("#voice-vision-keep-image:checked").waitFor();
  const callsBeforeLate = state.visionStatusCalls;
  release();
  await page.waitForTimeout(350);
  assert.equal(await page.locator("#voice-vision-keep-image").isChecked(), true, "晚到的旧响应不能把留图盖回去");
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
    const { voiceApi } = await import("/src/shared/voice/voiceApi.js");
    await voiceApi.builtinStart();
  });
  assert.equal(state.running, true);
  assert.equal(state.starts, 1);
});

finish();

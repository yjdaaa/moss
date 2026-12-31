// 混搭栏绑定、并发改动与外发确认。
// 假账本按真实后端核对版本号与地址范围；密钥全是假的，不发外部请求。
import assert from "node:assert/strict";
import { bind, createScenarios, moveProvider, openGroup, provider } from "./_ai-registry-fixture.mjs";
import { cfgOf, checked, cloudSwitchSave, waitUntil, useCloudVision } from "./_ai-source-switch.mjs";

const { scenario, finish } = createScenarios();

// ── 混搭栏切云端必须带上点击时看见的绑定 ────────────────────────

const mixStatus = (page) => page.locator("#voice-builtin-mix-status");
const holdSave = (state) => {
  const entered = state.localSaveEntered;
  let release;
  state.gates.localSave = new Promise((resolve) => { release = resolve; });
  return { release, wait: (page) => waitUntil(page, () => state.localSaveEntered > entered) };
};
const waitShownScope = (page, slot) => page.waitForFunction(async (name) => {
  const { getAiRegistryState } = await import("/src/shared/ai/aiRegistryStore.js");
  const saved = getAiRegistryState().snapshot?.slots?.[name];
  return Boolean(saved?.provider_id && saved?.model_id && saved?.expected_binding_scope);
}, slot);
const rebindDuringSave = async (page, state, section, slot, providerId, modelId) => {
  const hold = holdSave(state);
  const saves = state.localSaves.length;
  await waitShownScope(page, slot);
  await openGroup(page, `builtin-model-${section}`);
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
  await openGroup(page, `builtin-model-asr`);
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
  await openGroup(page, `builtin-model-tts`);
  await page.locator("#voice-builtin-mix-select-tts").waitFor();
  const saves = await rebindDuringSave(page, state, "tts", "voice_tts", "p_deepgram", "aura-2-thalia-en");
  assert.equal(state.local.tts, true, "点击和保存之间绑定被改过，不能把合成切到云端");
  assert.equal(state.localSaves.length, saves, "对不上就不能写入");
  assert.match(await mixStatus(page).innerText(), /没有切换/);
});

await scenario("混搭栏决策：点击和保存之间改了绑定就不写", (state) => {
  state.registry.slots.voice_jev = bind(state.registry, "p_custom", "jev-latest");
}, async ({ page, state }) => {
  await openGroup(page, `builtin-model-jev`);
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
  await openGroup(page, `builtin-model-asr`);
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
  await openGroup(page, `builtin-model-tts`);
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
  await openGroup(page, `builtin-model-jev`);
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
    [state.visionSaves[0].source, state.visionSaves[0].local_model],
    ["dedicated", ""],
  );
  assert.equal(await checked(cfg, "p_custom"), "true");
});

await scenario("视觉：开头那次读取期间留图在别处被改，不写且页面显示新值", useCloudVision, async ({ page, state }) => {
  await openGroup(page, "vision");
  const cfg = cfgOf(page, "voice_vision");
  await cfg.locator('[data-use-source="local:local"][aria-checked="true"]').waitFor();
  const baseline = state.visionStatusCalls;
  let release;
  state.gates.visionStatus = new Promise((resolve) => { release = resolve; });
  await cfg.locator('[data-use-source="p_custom"]').click();
  await waitUntil(page, () => state.visionStatusCalls >= baseline + 1);
  state.vision.settings.keep_in_history = true;
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:ai-registry-changed")));
  await page.locator("#voice-vision-keep-image:checked").waitFor();
  release();
  const failed = cfg.locator('[data-switch-result="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /留图设置刚在别处改过/);
  assert.equal(state.visionSaves.length, 0, "留图刚在别处改过，不能再写入");
  await page.waitForTimeout(350);
  assert.equal(await page.locator("#voice-vision-keep-image").isChecked(), true, "旧的读取不能把留图显示回去");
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

const ensureJevOpen = async (page) => {
  const header = page.locator("#voice-group-builtin-model-jev > [data-voice-group-header]");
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
  await openGroup(page, `builtin-model-${section}`);
  await page.locator(`#voice-builtin-mix-select-${section}`).selectOption("cloud");
  const note = await waitForOutcome(mixStatus(page), beforeNote);
  const sentNow = state.localSaveAttempts.length > beforeAttempts ? state.localSaveAttempts.at(-1) : null;
  const got = sentNow?.expected_slot_bindings?.[`voice_${section}`];
  const scopeOk = JSON.stringify(got?.expected_binding_scope) === JSON.stringify(want.scope);
  if (!note.includes("已切换为云端模型") || state.localSaveAttempts.length === beforeAttempts || got?.provider_id !== want.providerId || got?.model_id !== want.modelId || !scopeOk) {
    throw new Error(`没切到云端，提示是「${note}」，发出 ${JSON.stringify(got ?? null)}`);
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
    await openGroup(page, `builtin-model-${section}`);
    await page.locator(`#voice-builtin-mix-select-${section}`).selectOption("cloud");
    await hold.wait(page);
    state.registry.slots[slot] = bind(state.registry, next.providerId, next.modelId);
    state.registry.registry_revision += 1;
    hold.release();
    await mixStatus(page).filter({ hasText: "没有切换" }).waitFor();
    assert.equal(state.localSaves.length, saves, `${section} 第一次被拦下不能写入`);
    await page.locator(`#voice-builtin-mix-select-${section}`).click();
    await page.locator('[data-modal-layer="picker"] [role="option"][data-option-value="cloud"]', { hasText: next.name }).waitFor();
    await page.keyboard.press("Escape");
    await expectCloudSwitch(page, state, section, cloudTarget(state, section, next.providerId, next.modelId));
  } finally {
    hold.release();
  }
};

await scenario("轮询更新到新绑定后，混搭栏仍能切云端", readyLocal, async ({ page, state }) => {
  await openGroup(page, `builtin-model-asr`);
  await page.locator("#voice-builtin-mix-select-asr").waitFor();
  await waitShownScope(page, "voice_asr");
  await waitShownScope(page, "voice_tts");
  await waitShownScope(page, "voice_jev");
  state.registry.slots.voice_asr = bind(state.registry, "p_assembly", "universal-streaming-multilingual");
  state.registry.slots.voice_tts = bind(state.registry, "p_deepgram", "aura-2-thalia-en");
  state.registry.slots.voice_jev = bind(state.registry, "p_assembly", "jev-latest");
  state.registry.registry_revision += 1;
  await page.locator("#voice-builtin-mix-select-asr").click();
  await page.locator('[data-modal-layer="picker"] [role="option"][data-option-value="cloud"]', { hasText: "AssemblyAI" }).waitFor({ timeout: 8000 });
  await page.keyboard.press("Escape");
  await openGroup(page, "builtin-model-tts");
  await page.locator("#voice-builtin-mix-select-tts").click();
  await page.locator('[data-modal-layer="picker"] [role="option"][data-option-value="cloud"]', { hasText: "Deepgram" }).waitFor({ timeout: 8000 });
  await page.keyboard.press("Escape");
  const snap = await page.evaluate(async () => {
    const { getAiRegistryState } = await import("/src/shared/ai/aiRegistryStore.js");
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

await scenario("首次读账本失败后，混搭栏仍能切云端", (state) => {
  state.refreshFails = true;
  readyLocal(state);
}, async ({ page, state }) => {
  await openGroup(page, `builtin-model-asr`);
  await page.locator("#voice-builtin-mix-select-asr").waitFor();
  const snap = await page.evaluate(async () => {
    const { getAiRegistryState } = await import("/src/shared/ai/aiRegistryStore.js");
    return getAiRegistryState().snapshot?.slots?.voice_asr?.provider_id ?? null;
  });
  assert.equal(snap, null, "账本没读到，快照里没有识别供应商");
  await eachSurface(page, state, {
    asr: cloudTarget(state, "asr", "p_deepgram", "nova-3"),
    tts: cloudTarget(state, "tts", "p_edge", "edge-tts"),
    jev: cloudTarget(state, "jev", "p_custom", "jev-latest"),
  });
});

await scenario("别处改地址并重新确认后，混搭栏按新范围切云端", readyLocal, async ({ page, state }) => {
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
    const { getAiRegistryState } = await import("/src/shared/ai/aiRegistryStore.js");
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

await scenario("Jev 没开启时提示选一家就开启；开启后一键关闭只写这一项", (state) => {
  readyLocal(state);
  // 语音 Jev 只接 OpenRouter / TypeSafe / 本机网关协议
  const model = structuredClone(state.registry.providers.find((item) => item.id === "p_custom").models[0]);
  state.registry.providers.push(provider("p_typesafe", "TypeSafe", "typesafe", "typesafe", "https://api.typesafe.ai", [{ ...model, id: "jev-latest" }], { has_key: true }));
  state.registry.slots.voice_jev = bind(state.registry, "p_typesafe", "jev-latest");
}, async ({ page, state }) => {
  await ensureJevOpen(page);
  await page.locator("#voice-builtin-jev-voice-block").getByText("没开启，选一家使用就会开启").waitFor();
  assert.equal(await page.locator("#voice-builtin-jev-filter-off").count(), 0);
  await waitShownScope(page, "voice_jev");
  await cfgOf(page, "voice_jev").locator('[data-use-source="p_typesafe"]').click();
  await page.locator("#voice-builtin-jev-filter-off").waitFor();
  assert.equal(state.local.jev_filter_enabled, true, "选用一家云端供应商就同时开启粗筛");
  await page.locator("#voice-builtin-jev-filter-off").click();
  await page.locator("#voice-jev-save-result").filter({ hasText: "已保存" }).waitFor();
  assert.deepEqual(state.localSaves.at(-1), { jev_filter_enabled: false });
  assert.equal(state.registry.slots.voice_jev.provider_id, "p_typesafe", "关闭粗筛不清掉已选的模型");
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

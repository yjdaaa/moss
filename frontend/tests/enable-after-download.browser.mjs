// 本地看图模型与本地音色「下载并启用」（n254）的浏览器实测：真实卡片 + 假后端，不下载任何模型。
// 验证：确认框写明模型名与大小；取消不下载；下载中显示进度并能取消；下完由后端换过去、页面跟上；
// 失败与改选说明原因；接管中不能点；只下载的入口原样。后端切换本身由 Rust 单测覆盖。
// Run: node tests/enable-after-download.browser.mjs (from frontend/)；MOSS_TEST_SHOTS=<目录> 另存截图。
import assert from "node:assert/strict";
import path from "node:path";
import { createScenarios, finishDownload, openGroup, stopEnable } from "./_ai-registry-fixture.mjs";

const { scenario, finish } = createScenarios();
const SHOTS = process.env.MOSS_TEST_SHOTS || "";
const shot = (page, name) => (SHOTS ? page.screenshot({ path: path.join(SHOTS, `${name}.png`) }) : undefined);
const dialogOf = (page) => page.getByRole("alertdialog");
const answer = async (page, button) => {
  const dialog = dialogOf(page);
  await dialog.waitFor();
  const text = await dialog.innerText();
  await dialog.locator(".app-dialog-foot button", { hasText: button }).click();
  await dialog.waitFor({ state: "detached" });
  return text;
};
const openVision = async (page) => {
  await openGroup(page, "vision");
  await page.locator('#voice-group-vision [data-open-source="local:local"]').click();
  return page.locator('[data-local-vision="qwen3_vl_2b"]');
};
const openTts = async (page) => {
  await openGroup(page, "builtin-model-tts");
  await page.locator('#voice-group-builtin-model-tts [data-open-source="local:local"]').click();
  return page.locator('[data-local-model="qwen3_tts_1_7b"]');
};

await scenario("看图：点没下载的模型，确认后下载，下完自动换过去", null, async ({ page, state }) => {
  const row = await openVision(page);
  await row.getByRole("radio").click();
  await shot(page, "vision-confirm");
  const text = await answer(page, "取消");
  assert.match(text, /下载并启用「Qwen3-VL · 2B」/);
  assert.match(text, /下载大小 1812\.0 MB/);
  assert.deepEqual(state.downloads, [], "取消就不下载");

  await row.getByRole("button", { name: "下载并启用" }).click();
  await answer(page, "下载并启用");
  await row.getByText("下载中 35% · 下载完自动启用").waitFor();
  assert.deepEqual(state.downloads, [{ id: "qwen3_vl_2b", enable: true }]);
  assert.equal(await row.getByRole("radio").isDisabled(), true);
  assert.equal(await page.locator('[data-local-vision="qwen3_vl_4b"] [role="radio"]').getAttribute("aria-checked"), "true", "下完之前用的还是原来那个");
  await page.locator('[data-enable-waiting="vision"]').filter({ hasText: "Qwen3-VL · 2B" }).waitFor();
  await row.scrollIntoViewIfNeeded();
  await shot(page, "vision-downloading");
  finishDownload(state, "qwen3_vl_2b");
  await page.locator('[data-local-vision="qwen3_vl_2b"] [role="radio"][aria-checked="true"]').waitFor();
  assert.equal(await page.locator("[data-enable-waiting]").count(), 0);
  assert.deepEqual(state.visionSaves, [], "切换由后端完成，页面不再提交一次");
});

await scenario("看图：取消与失败都保持原选择并说明原因", null, async ({ page, state }) => {
  const row = await openVision(page);
  await row.getByRole("radio").click();
  await answer(page, "下载并启用");
  await row.getByRole("button", { name: "取消" }).click();
  const stopped = page.locator('[data-enable-stopped="vision"]');
  await stopped.filter({ hasText: "没有自动启用「Qwen3-VL · 2B」：下载已取消" }).waitFor();
  await row.getByRole("button", { name: "下载并启用" }).click();
  await answer(page, "下载并启用");
  await stopped.waitFor({ state: "detached" });
  const model = state.localModels.find((m) => m.id === "qwen3_vl_2b");
  // 上一次的“已取消”留在进度里，假后端不会改写它
  model.progress = { state: "failed", message: "校验没通过" };
  stopEnable(state, "vision", "下载失败，校验没通过");
  await stopped.filter({ hasText: "校验没通过" }).waitFor();
  await shot(page, "vision-failed");
  assert.equal(state.vision.settings.local_model, "qwen3_vl_4b");

  state.downloadFails = "磁盘空间不足";
  await row.getByRole("button", { name: "下载并启用" }).click();
  await dialogOf(page).locator(".app-dialog-foot button", { hasText: "下载并启用" }).click();
  await page.locator("[data-testid=\"app-dialog\"]").filter({ hasText: "磁盘空间不足" }).waitFor();
});

await scenario("合成：没下载的本地模型点一下就能下载并启用，识别仍只下载", null, async ({ page, state }) => {
  const row = await openTts(page);
  await row.getByRole("radio").click();
  assert.match(await answer(page, "下载并启用"), /Qwen3-TTS 1\.7B/);
  await row.getByText("下载完自动启用").waitFor();
  assert.deepEqual(state.downloads, [{ id: "qwen3_tts_1_7b", enable: true }]);
  finishDownload(state, "qwen3_tts_1_7b");
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-tts")?.value === "local:qwen3_tts_1_7b");
  await openGroup(page, "builtin-model-asr");
  await page.locator('#voice-group-builtin-model-asr [data-open-source="local:local"]').click();
  const asr = page.locator('[data-local-model="paraformer_streaming"]');
  assert.equal(await asr.getByRole("radio").isDisabled(), true);
  await asr.getByRole("button", { name: "下载", exact: true }).click();
  await asr.getByText("下载中 35%", { exact: true }).waitFor();
  assert.deepEqual(state.downloads.at(-1), { id: "paraformer_streaming" });
});

await scenario("合成：顶部下拉选没下载的也走同一个确认，确认前后来源不变", null, async ({ page, state }) => {
  await openGroup(page, "builtin-model-tts");
  const select = page.locator("#voice-builtin-mix-select-tts");
  const before = await select.inputValue();
  await select.selectOption("local:qwen3_tts_1_7b");
  await answer(page, "下载并启用");
  await page.locator('[data-enable-waiting="tts"]').waitFor();
  assert.equal(await select.inputValue(), before);
  assert.deepEqual(state.localSaves, []);
});

await scenario("正在下载的可以补上「下完启用」", (state) => {
  state.localModels.find((m) => m.id === "qwen3_vl_2b").progress = { state: "downloading", done: 1, total: 100 };
}, async ({ page, state }) => {
  const row = await openVision(page);
  await row.getByText("下载中 1%", { exact: true }).waitFor();
  await row.getByRole("radio").click();
  assert.match(await answer(page, "下载并启用"), /正在下载/);
  await row.getByText("下载中 1% · 下载完自动启用").waitFor();
  assert.equal(state.downloads.length, 1);
});

await scenario("Colab 接管中不能点", (state) => { state.colab = true; state.mountLocalModels = true; }, async ({ page }) => {
  await openGroup(page, "vision");
  assert.equal(await page.locator('#voice-group-vision [data-use-source="local:local"]').isDisabled(), true);
  await page.locator('#voice-group-vision [data-open-source="local:local"]').click();
  const row = page.locator('[data-local-vision="qwen3_vl_2b"]');
  assert.equal(await row.getByRole("radio").isDisabled(), true);
  assert.equal(await row.getByRole("button", { name: "下载并启用" }).isDisabled(), true);
});

await scenario("音色弹窗：选音色即下载并启用，弹窗开着跟着更新；只下载的入口还在", (state) => { state.mountLocalModels = true; }, async ({ page, state }) => {
  await openGroup(page, "local-models");
  await page.locator("#voice-local-avail-fold > summary").click();
  await page.locator("#voice-local-tts-open-qwen3_tts_1_7b").click();
  const modal = page.locator("#voice-local-tts-modal");
  await modal.locator("#voice-local-tts-enable-1").waitFor();
  assert.equal(await modal.locator("#voice-local-tts-modal-download").innerText(), "缺此模型 · 一键下载");
  await shot(page, "voices-modal");
  await modal.locator("#voice-local-tts-enable-1").click();
  await shot(page, "voices-confirm");
  assert.match(await answer(page, "下载并启用"), /Qwen3-TTS 1\.7B · #1 云希/);
  await modal.getByText("下载中 35% · 下载完自动启用").waitFor();
  assert.deepEqual(state.downloads, [{ id: "qwen3_tts_1_7b", enable: true, speaker: 1 }]);
  assert.equal(await modal.locator("#voice-local-tts-enable-1").isDisabled(), true);
  await shot(page, "voices-downloading");
  finishDownload(state, "qwen3_tts_1_7b");
  await modal.locator("#voice-local-tts-apply-1").filter({ hasText: "使用中" }).waitFor();
});

finish();

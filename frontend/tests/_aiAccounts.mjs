import assert from "node:assert/strict";

export async function navigate(target, name) {
  await target.getByRole("navigation", { name: "主导航" }).getByRole("button", { name, exact: true }).click();
}
export async function openAccounts(target) {
  await navigate(target, "设置");
  await target.getByTestId("settings-entry-ai").click();
  await target.getByTestId("key-manager-page").waitFor();
  assert.equal(new URL(target.url()).pathname, "/settings/ai");
}

export async function checkKeyLifetime(page, p2Card) {
  await p2Card.locator(".m-ai-km-card-top").click();
  const plain = page.locator('[data-key-value="plain"]');
  await p2Card.locator("[data-key-reveal-btn]").click();
  await plain.waitFor();
  await p2Card.locator(".m-ai-km-card-top").click();
  assert.equal(await plain.count(), 0);
  await p2Card.locator(".m-ai-km-card-top").click();
  assert.equal(await plain.count(), 0);
  await p2Card.locator("[data-key-reveal-btn]").click();
  await plain.waitFor();
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  await plain.waitFor({ state: "detached" });
  await p2Card.locator("[data-key-reveal-btn]").click();
  await plain.waitFor();
  await navigate(page, "画板");

  await plain.waitFor({ state: "detached" });
  assert.ok(!(await page.content()).includes("synthetic-revealed-value"));
}

export async function checkDelete(page, root, registry) {
  const id = registry.providers.find((p) => p.protocol === "assemblyai").id;
  const row = root.locator(`[data-km-provider-id="${id}"]`);
  await row.locator(".m-ai-km-card-top").click();
  const remove = row.getByRole("button", { name: "删除", exact: true });
  const dialog = page.getByTestId("app-dialog");
  await remove.click();
  await dialog.locator('[data-dialog-action="cancel"]').click();
  assert.ok(registry.providers.some((p) => p.id === id));
  await remove.click();
  await dialog.getByRole("button", { name: "删除", exact: true }).click();
  await row.waitFor({ state: "detached" });
  assert.ok(!registry.providers.some((p) => p.id === id));
}

export async function checkDrawerEscape(page, drawer) {
  // 全局入口仍可在当前页打开，Esc 只关抽屉。
  await page.evaluate(async () => (await import("/src/shared/ai/aiRegistryStore.js")).openKeyManagerDrawer());
  const overlay = page.getByTestId("key-manager-drawer-root");
  await overlay.waitFor();
  await page.keyboard.press("Escape");
  await overlay.waitFor({ state: "detached" });
  assert.ok(await drawer.isVisible());
}

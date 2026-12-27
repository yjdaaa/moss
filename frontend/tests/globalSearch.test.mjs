import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";

const {
  MAX_GROUP_RESULTS,
  buildGlobalSearchResults,
  buildPageSearchEntries,
  canOpenGlobalSearchShortcut,
  isGlobalSearchShortcut,
  materialSearchKeywords,
} = await ssrLoadModule("/src/app/globalSearchIndex.js");
const { resolveRoute } = await ssrLoadModule("/src/app/routes.js");

const SAMPLE_MATERIALS = {
  椴木: { aliases: ["木板"], thicknesses: { 3: {}, 5: {} } },
  竹板: { aliases: [], thicknesses: { 3: {} } },
  胡桃木: { aliases: [], thicknesses: { 4: {} } },
  樱桃木: { aliases: [], thicknesses: { 3: {} } },
  松木: { aliases: [], thicknesses: { 5: {} } },
  皮革: { aliases: [], thicknesses: { 1.5: {} } },
  亚克力: { aliases: [], thicknesses: { 3: {} } },
  阳极氧化铝: { aliases: [], thicknesses: { surface: {} } },
  石板: { aliases: [], thicknesses: { surface: {} } },
};

const SAMPLE_WORKS = Array.from({ length: 8 }, (_, idx) => ({
  workflow_id: `wf-${idx + 1}`,
  status: "completed",
  source_type: idx % 2 === 0 ? "text" : "image",
  display_name: `木牌作品 ${idx + 1}`,
  input: { material: idx % 2 === 0 ? "椴木" : "胡桃木", thickness_mm: 3 },
  updated_at: 1766500000 - idx * 600,
}));

test("全局搜索同义词与每组上限 4 条：木头/密钥/连不上/夜间精准命中且每组绝不超 4 条", () => {
  const pages = buildPageSearchEntries({
    voiceEnabled: true,
    cameraEnabled: true,
    canEdit: true,
    showExport: true,
  });

  // 1. “木头”命中木质材料且不超过 4 条，且不会误命中“石板”
  const wood = buildGlobalSearchResults({
    query: "木头",
    works: SAMPLE_WORKS,
    materials: SAMPLE_MATERIALS,
    pageEntries: pages,
  });
  const matGroup = wood.groups.find((g) => g.id === "materials");
  const workGroup = wood.groups.find((g) => g.id === "works");
  assert.ok(matGroup, "搜木头应返回材料组");
  assert.equal(matGroup.items.length, MAX_GROUP_RESULTS, "命中 5 种木头时截断为最多 4 条");
  assert.ok(matGroup.items.every((m) => m.name !== "石板"), "自定义非木质材料石板不应被误标成木头");
  assert.ok(workGroup && workGroup.items.length <= MAX_GROUP_RESULTS, "作品组同样限 4 条");

  assert.doesNotMatch(materialSearchKeywords("石板"), /木头/);
  assert.match(materialSearchKeywords("胡桃木"), /木头/);

  // 2. “密钥”→ AI 账号
  const keyRes = buildGlobalSearchResults({ query: "密钥", pageEntries: pages });
  const keyPages = keyRes.groups.find((g) => g.id === "pages");
  assert.ok(keyPages?.items.some((i) => i.id === "settings-ai" && i.path === "/settings/ai"));

  // 3. “连不上”→ 连接雕刻机
  const connRes = buildGlobalSearchResults({ query: "连不上", pageEntries: pages });
  const connPages = connRes.groups.find((g) => g.id === "pages");
  assert.equal(connPages?.items[0]?.id, "connect-laser");
  assert.equal(connPages?.items[0]?.action, "connection");

  // 4. 空词默认三组各最多 3 条，保证第三组可见不被挤走
  const empty = buildGlobalSearchResults({
    query: "",
    works: SAMPLE_WORKS,
    materials: SAMPLE_MATERIALS,
    pageEntries: pages,
  });
  assert.deepEqual(empty.groups.map((g) => g.label), ["作品", "材料", "页面和设置"]);
  for (const g of empty.groups) {
    assert.ok(g.items.length <= 3, `空词分组 ${g.label} 不超 3 条`);
  }
});

test("页面和设置每一条都对应 routes.js 真实可进入路径，绝无重回首页死链或驱动机器动作", () => {
  const fullCaps = { voiceEnabled: true, cameraEnabled: true, canEdit: true, showExport: true };
  const entries = buildPageSearchEntries(fullCaps);
  assert.ok(entries.length >= 12, "应包含全部主要页面和设置入口");

  for (const entry of entries) {
    assert.doesNotMatch(
      `${entry.title} ${entry.subtitle}`,
      /开始雕刻|立即开刻|走边框|回零执行|点射|急停/,
      `搜索条目「${entry.title}」不得包含直接驱动机器的操作`,
    );
    if (entry.action === "connection") {
      assert.equal(entry.id, "connect-laser");
      continue;
    }
    assert.equal(entry.action, "navigate");
    assert.ok(entry.path, `${entry.id} 必须有目标路径`);
    const resolved = resolveRoute(entry.path, { voiceEnabled: true, cameraEnabled: true });
    assert.equal(resolved.redirect, undefined, `${entry.id} (${entry.path}) 不应触发无效跳转`);
  }

  // 非桌面端（无语音、无摄像头、只读、无导出）自动隐藏不可用入口
  const restricted = buildPageSearchEntries({
    voiceEnabled: false,
    cameraEnabled: false,
    canEdit: false,
    showExport: false,
    remoteMode: true,
  });
  const ids = new Set(restricted.map((e) => e.id));
  assert.equal(ids.has("device-voice"), false);
  assert.equal(ids.has("device-voice-model"), false);
  assert.equal(ids.has("device-camera"), false);
  assert.equal(ids.has("settings-update"), false);
  assert.equal(ids.has("settings-out"), false);
  assert.equal(restricted.find((e) => e.id === "settings-phone")?.title, "连接电脑 MOSS");
});

test("Ctrl/⌘K 快捷键识别与守门：输入框、组词态或有其他弹窗时不触发", () => {
  assert.equal(isGlobalSearchShortcut({ ctrlKey: true, key: "k" }), true);
  assert.equal(isGlobalSearchShortcut({ metaKey: true, key: "K" }), true);
  assert.equal(isGlobalSearchShortcut({ ctrlKey: true, shiftKey: true, key: "k" }), false);
  assert.equal(isGlobalSearchShortcut({ ctrlKey: true, altKey: true, key: "k" }), false);
  assert.equal(isGlobalSearchShortcut({ ctrlKey: false, metaKey: false, key: "k" }), false);

  assert.equal(canOpenGlobalSearchShortcut({ activeElement: { tagName: "BODY" } }), true);
  assert.equal(canOpenGlobalSearchShortcut({ activeElement: { tagName: "INPUT", type: "text" } }), false);
  assert.equal(canOpenGlobalSearchShortcut({ activeElement: { tagName: "TEXTAREA" } }), false);
  assert.equal(canOpenGlobalSearchShortcut({ activeElement: { isContentEditable: true } }), false);
  assert.equal(canOpenGlobalSearchShortcut({ isComposing: true }), false);
  assert.equal(canOpenGlobalSearchShortcut({ keyCode: 229 }), false);
  assert.equal(canOpenGlobalSearchShortcut({ hasBlockingOverlay: true }), false);
});

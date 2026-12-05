// Home Assistant 客户端预校验：规则对照 crates/moss-voice/src/settings.rs 的 BuiltinHomeAssistant 校验。
import assert from "node:assert/strict";
import test from "node:test";
import { HOME_ALIAS_MAX_CHARS, aliasLooksLikeEntityId, homeBaseUrlError, pickHomeAlias } from "../src/homeSettingsRules.js";

test("地址只接受无账号、参数、片段、子路径的 HTTPS", () => {
  for (const ok of ["https://ha.local:8123", "https://ha.local:8123/", "https://192.168.1.5:8123", "  https://ha.example.com  "]) {
    assert.equal(homeBaseUrlError(ok), "", ok);
  }
  for (const bad of [
    "http://ha.local:8123",
    "ha.local:8123",
    "https://ha.local:8123/api",
    "https://ha.local:8123/?a=1",
    "https://ha.local:8123?",
    "https://ha.local:8123/#top",
    "https://user@ha.local",
    "https://user:pw@ha.local",
    "ftp://ha.local",
    "https://",
  ]) {
    assert.notEqual(homeBaseUrlError(bad), "", bad);
  }
  assert.match(homeBaseUrlError(""), /请先填写/);
});

test("别名像实体 ID 的判断与后端一致", () => {
  assert.equal(aliasLooksLikeEntityId("light.kitchen"), true);
  assert.equal(aliasLooksLikeEntityId("Light.Kitchen-1"), true);
  assert.equal(aliasLooksLikeEntityId("sensor.kitchen"), false, "不在允许类型里的不算");
  assert.equal(aliasLooksLikeEntityId("light.厨房"), false, "名字部分含非 ASCII 不算");
  assert.equal(aliasLooksLikeEntityId("light."), false);
  assert.equal(aliasLooksLikeEntityId("客厅灯"), false);
});

test("别名：默认用显示名，重名加实体 ID 后缀", () => {
  const item = { entity_id: "light.kitchen", name: "厨房灯" };
  assert.equal(pickHomeAlias(item, new Set()), "厨房灯");
  assert.equal(pickHomeAlias(item, new Set(["厨房灯"])), "厨房灯（light.kitchen）");
  assert.equal(pickHomeAlias({ entity_id: "light.living_room", name: "" }, new Set()), "living room");
});

test("别名：后缀超过 64 个字符时退回裸实体 ID，不超限", () => {
  const long = "灯".repeat(60);
  const item = { entity_id: "light.kitchen", name: long };
  const alias = pickHomeAlias(item, new Set([long]));
  assert.equal(alias, "light.kitchen");
  assert.ok(Array.from(alias).length <= HOME_ALIAS_MAX_CHARS);
  // 裸实体 ID 也被占了：不再写超限的别名（交给后端报错）
  const second = pickHomeAlias(item, new Set([long, "light.kitchen"]));
  assert.ok(Array.from(second).length <= HOME_ALIAS_MAX_CHARS);
  assert.equal(aliasLooksLikeEntityId(second), false);
});

test("别名：超长显示名截到 64 个字符（按字符不按字节）", () => {
  const alias = pickHomeAlias({ entity_id: "switch.a", name: "灯".repeat(100) }, new Set());
  assert.equal(Array.from(alias).length, HOME_ALIAS_MAX_CHARS);
});

test("别名：长得像实体 ID 的显示名不当别名用，改用实体 ID 里的名字", () => {
  assert.equal(pickHomeAlias({ entity_id: "light.kitchen", name: "switch.other_thing" }, new Set()), "kitchen");
  assert.equal(pickHomeAlias({ entity_id: "light.kitchen", name: "light.bedroom" }, new Set()), "kitchen");
  // 与自己的实体 ID 相同是允许的
  assert.equal(pickHomeAlias({ entity_id: "light.kitchen", name: "light.kitchen" }, new Set()), "light.kitchen");
});

test("别名：控制字符被清掉，超长实体 ID 的兜底别名不像实体 ID", () => {
  assert.equal(pickHomeAlias({ entity_id: "light.a", name: "客厅\u0000灯" }, new Set()), "客厅 灯");
  const entityId = `light.${"a".repeat(70)}`;
  const alias = pickHomeAlias({ entity_id: entityId, name: "x".repeat(70) }, new Set(["x".repeat(64)]));
  assert.ok(Array.from(alias).length <= HOME_ALIAS_MAX_CHARS);
  assert.equal(aliasLooksLikeEntityId(alias), false);
});

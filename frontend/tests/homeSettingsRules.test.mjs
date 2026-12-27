// Home Assistant 客户端预校验：规则对照 crates/moss-voice/src/settings.rs 的 BuiltinHomeAssistant 校验。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  HOME_ALIAS_MAX_CHARS,
  HOME_BASE_URL_MAX_BYTES,
  aliasLooksLikeEntityId,
  homeBaseUrlError,
  pickHomeAlias,
} from "../src/shared/engrave/homeSettingsRules.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

test("地址只接受无账号、参数、片段、子路径、512 字节以内且无控制字符的 HTTPS", () => {
  // 恰好 512 字节（ASCII 单字节标签）可通过
  const exact512Host = `${`${"a".repeat(50)}.`.repeat(9)}${"b".repeat(41)}.com`;
  const exact512Url = `https://${exact512Host}`;
  assert.equal(new TextEncoder().encode(exact512Url).length, HOME_BASE_URL_MAX_BYTES);
  for (const ok of ["https://ha.local:8123", "https://ha.local:8123/", "https://192.168.1.5:8123", "  https://ha.example.com  ", exact512Url]) {
    assert.equal(homeBaseUrlError(ok), "", ok);
  }
  // 多字节域名：JS 字符数远小于 512，但 UTF-8 字节数超过 512，与后端 base_url.len() > 512 一致拒绝
  const multiByteOver512 = `https://${`${"家".repeat(15)}.`.repeat(12)}local`;
  assert.ok(multiByteOver512.length < HOME_BASE_URL_MAX_BYTES);
  assert.ok(new TextEncoder().encode(multiByteOver512).length > HOME_BASE_URL_MAX_BYTES);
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
    `${exact512Url}/`,
    multiByteOver512,
    "https://ha.\tlocal:8123",
    "https://ha.\nlocal:8123",
    "https://ha.\rlocal:8123",
    "https://ha.local\u0000:8123",
    "https://ha.local\u007f:8123",
    "https://ha.local\u0085:8123",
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

test("VoiceHomeCard 保存白名单后须按后端返回值同步只读与控制开关状态", async () => {
  const rules = await import("../src/shared/engrave/homeSettingsRules.js");
  assert.equal(typeof rules.homeSavePermissionState, "function", "须提供统一的保存回执开关状态解析函数");
  assert.deepEqual(
    rules.homeSavePermissionState({ voice_read_enabled: false, voice_control_enabled: false }),
    { voiceReadEnabled: false, voiceControlEnabled: false },
  );
  assert.deepEqual(
    rules.homeSavePermissionState({ voice_read_enabled: true, voice_control_enabled: true }),
    { voiceReadEnabled: true, voiceControlEnabled: true },
  );
  assert.deepEqual(
    rules.homeSavePermissionState({ revision: 2, settings: {} }),
    { voiceReadEnabled: false, voiceControlEnabled: false },
    "旧模拟回执未带开关字段时按未开启处理",
  );

  const src = readFileSync(path.join(__dirname, "../src/features/voice/useHomeAssistant.js"), "utf8");
  const saveStart = src.indexOf("const save = async () => {");
  assert.ok(saveStart >= 0, "未找到 VoiceHomeCard.save()");
  const saveBlock = src.slice(saveStart, saveStart + 1200);
  assert.match(saveBlock, /setVoiceReadEnabled\(/, "save() 必须同步更新 voiceReadEnabled");
  assert.match(saveBlock, /setVoiceControlEnabled\(/, "save() 必须同步更新 voiceControlEnabled");
});

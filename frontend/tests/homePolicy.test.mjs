import assert from "node:assert/strict";
import test from "node:test";
import { deviceName, homeGroups, needsConfirmation } from "../src/features/voice/homePolicy.js";

test("按设备类型排序，保留详情索引，三类敏感设备固定询问", () => {
  const devices = ["lock", "media_player", "climate", "cover", "switch", "light", "alarm_control_panel", "light"]
    .map((domain, index) => ({ entity_id: `${domain}.item${index}`, policy: "ask" }));
  const groups = homeGroups(devices);
  assert.deepEqual(groups.map((group) => group.label), ["灯", "开关和插座", "空调", "播放器", "门锁、报警器、窗帘"]);
  assert.deepEqual(groups.filter((group) => group.fixed).flatMap((group) => group.items.map((row) => row.index)), [0, 3, 6]);
  assert.equal(deviceName(devices[1]), "item1");
  assert.equal(groups[0].next, "allow");
  for (const { entity } of groups[0].items) entity.policy = "allow";
  assert.equal(homeGroups(devices)[0].next, "ask");
});

test("批量直接执行只要有一台未确认就要询问", () => {
  const prior = { direct_confirmed: true };
  assert.equal(needsConfirmation([prior, {}], "allow"), true);
  assert.equal(needsConfirmation([prior], "allow"), false);
  assert.equal(needsConfirmation([{}], "ask"), false);
});

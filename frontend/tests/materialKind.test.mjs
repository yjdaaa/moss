import assert from "node:assert/strict";
import test from "node:test";
import { materialKind } from "../src/materials/materialKind.js";

test("内置四种材料各有自己的底图", () => {
  assert.deepEqual(["椴木", "亚克力", "皮革", "纸板"].map(materialKind), ["basswood", "acrylic", "leather", "cardboard"]);
});

test("自己起的名字按关键词认，具体的优先于泛称", () => {
  assert.deepEqual(
    ["黑胡桃木 5mm", "进口樱桃木", "竹板", "软木杯垫", "黑色阳极氧化铝", "不锈钢名片", "Basswood", "有机玻璃"].map(materialKind),
    ["walnut", "cherry", "bamboo", "cork", "anodized", "steel", "basswood", "acrylic"],
  );
});

test("认不出或没名字时按椴木画", () => {
  assert.equal(materialKind("我的神秘板子"), "basswood");
  assert.equal(materialKind(undefined), "basswood");
});

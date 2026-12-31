import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";

test("材料详情视觉映射：已知材质命中贴图与深浅面，用户自加无图材料不冒充椴木", async () => {
  const server = await getViteSsrServer();
  const {
    hasKnownMaterialTexture,
    MATERIAL_DETAIL_THEMES,
    resolveMaterialDetailLook,
  } = await server.ssrLoadModule("/src/features/materials/materialSampleLook.js");

  assert.equal(hasKnownMaterialTexture("椴木"), true);
  assert.equal(hasKnownMaterialTexture("亚克力"), true);
  assert.equal(hasKnownMaterialTexture("阳极氧化铝"), true);
  assert.equal(hasKnownMaterialTexture("胡桃木"), true);
  assert.equal(hasKnownMaterialTexture("硅胶垫"), false);
  assert.equal(hasKnownMaterialTexture("自加神秘材料"), false);
  assert.equal(hasKnownMaterialTexture(""), false);

  assert.equal(MATERIAL_DETAIL_THEMES.anodized.darkSurface, true);
  assert.equal(MATERIAL_DETAIL_THEMES.basswood.darkSurface, false);
  assert.equal(MATERIAL_DETAIL_THEMES.acrylic.darkSurface, false);

  assert.equal(resolveMaterialDetailLook("阳极氧化铝").hasTexture, true);
  assert.equal(resolveMaterialDetailLook("阳极氧化铝").darkSurface, true);
  assert.equal(resolveMaterialDetailLook("硅胶垫").hasTexture, false);
  assert.equal(resolveMaterialDetailLook("硅胶垫").kind, "custom");
});

test("MaterialDetailPage SSR：embedded 隐藏返回与外层大标题、无材质图/无厚度/表面通用/只读态均准确渲染", async () => {
  const server = await getViteSsrServer();
  const { MaterialDetailPage } = await server.ssrLoadModule("/src/features/materials/MaterialDetailPage.jsx");

  const makeLibrary = (materials, extra = {}) => ({
    materials,
    ready: true,
    loaded: true,
    error: "",
    retrying: false,
    readOnly: false,
    retry: async () => {},
    reload: async () => {},
    deleteMaterial: async () => ({ ok: true }),
    ...extra,
  });

  const emptyMachine = {
    registeredMachine: null,
    target: "",
    machineLabel: "",
    refreshMachines: async () => {},
    setMachines: () => {},
  };

  const sampleMaterials = {
    椴木: {
      aliases: ["木板"],
      thicknesses: {
        3: {
          engrave: {
            outline: { laser_max_power: 420, feed_rate: 1800, passes: 1 },
            raster: { laser_max_power: 500, feed_rate: 1800, passes: 1 },
          },
          cut: { laser_max_power: 850, feed_rate: 300, passes: 2 },
        },
        5: {
          engrave: {
            raster: { laser_max_power: 550, feed_rate: 1600, passes: 1 },
          },
        },
      },
    },
    阳极氧化铝: {
      aliases: [],
      thicknesses: {
        surface: {
          engrave: {
            outline: { laser_max_power: 600, feed_rate: 1500, passes: 1 },
            raster: { laser_max_power: 650, feed_rate: 1500, passes: 1 },
          },
        },
      },
    },
    硅胶垫: {
      aliases: [],
      thicknesses: {},
    },
  };

  // 1. 独立页模式（不传 embedded）：显示返回按钮、h1、4 张刻法卡、多厚度分段与加厚度按钮
  const standalone = renderToStaticMarkup(
    React.createElement(MaterialDetailPage, {
      name: "椴木",
      onBack: () => {},
      library: makeLibrary(sampleMaterials),
      machine: emptyMachine,
    }),
  );
  assert.match(standalone, /data-testid="material-detail-back"/);
  assert.match(standalone, /<h1 class="m-matd-name">椴木<\/h1>/);
  assert.match(standalone, /data-testid="material-add-thickness-btn"/);
  assert.match(standalone, /data-testid="material-detail-use-btn"/);
  assert.match(standalone, /连上机器后显示这台机器的实测参数/);
  for (const mode of ["outline", "raster", "photo", "cut"]) {
    assert.match(standalone, new RegExp(`data-testid="material-purpose-${mode}"`));
  }
  assert.match(standalone, /42%/);
  assert.match(standalone, /1800/);
  assert.match(standalone, /2 遍/);

  // 2. embedded 模式：隐藏返回按钮、用 h2、带 is-embedded
  const embedded = renderToStaticMarkup(
    React.createElement(MaterialDetailPage, {
      name: "椴木",
      embedded: true,
      onBack: () => {},
      library: makeLibrary(sampleMaterials),
      machine: {
        ...emptyMachine,
        target: "192.0.2.10:23",
        registeredMachine: {
          id: "m-1",
          display_name: "客厅 10W",
          materials: {
            "椴木|3|outline": { laser_max_power: 420, feed_rate: 1800, passes: 1 },
          },
        },
      },
    }),
  );
  assert.doesNotMatch(embedded, /data-testid="material-detail-back"/);
  assert.match(embedded, /data-embedded="true"/);
  assert.match(embedded, /<h2 class="m-matd-name">椴木<\/h2>/);
  assert.match(embedded, /这台机器试过/);
  assert.match(embedded, /已记录「客厅 10W」实测参数/);
  assert.match(embedded, /速度 mm\/min/);

  // 3. 阳极氧化铝（表面通用、深底面）：不含切断卡片，样图标记 dark-surface
  const anodized = renderToStaticMarkup(
    React.createElement(MaterialDetailPage, {
      name: "阳极氧化铝",
      embedded: true,
      library: makeLibrary(sampleMaterials),
      machine: emptyMachine,
    }),
  );
  assert.match(anodized, /is-dark-surface/);
  assert.doesNotMatch(anodized, /data-testid="material-purpose-cut"/);
  assert.match(anodized, /表面/);

  // 4. 用户自加无材质图 + 没有厚度 + 没试过 + 只读
  const customEmpty = renderToStaticMarkup(
    React.createElement(MaterialDetailPage, {
      name: "硅胶垫",
      library: makeLibrary(sampleMaterials, { readOnly: true }),
      machine: emptyMachine,
    }),
  );
  assert.match(customEmpty, /data-material-swatch-kind="custom"/);
  assert.match(customEmpty, /data-sample-texture="none"/);
  assert.match(customEmpty, /未设厚度/);
  assert.match(customEmpty, /没试过/);
  assert.match(customEmpty, /当前为只读连接/);
  assert.doesNotMatch(customEmpty, /data-testid="material-add-thickness-btn"/, "只读态隐藏加厚度按钮");
});

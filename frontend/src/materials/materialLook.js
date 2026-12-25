import acrylic from "./textures/acrylic.webp";
import acrylicSwatch from "./textures/acrylic-s.webp";
import anodized from "./textures/anodized.webp";
import anodizedSwatch from "./textures/anodized-s.webp";
import bamboo from "./textures/bamboo.webp";
import bambooSwatch from "./textures/bamboo-s.webp";
import basswood from "./textures/basswood.webp";
import basswoodSwatch from "./textures/basswood-s.webp";
import cardboard from "./textures/cardboard.webp";
import cardboardSwatch from "./textures/cardboard-s.webp";
import cherry from "./textures/cherry.webp";
import cherrySwatch from "./textures/cherry-s.webp";
import cork from "./textures/cork.webp";
import corkSwatch from "./textures/cork-s.webp";
import leather from "./textures/leather.webp";
import leatherSwatch from "./textures/leather-s.webp";
import steel from "./textures/steel.webp";
import steelSwatch from "./textures/steel-s.webp";
import walnut from "./textures/walnut.webp";
import walnutSwatch from "./textures/walnut-s.webp";

import { materialKind } from "./materialKind.js";

// ink 是刻痕颜色；blend 决定刻痕怎么叠：烧焦的让木纹透出来，打白的盖在表面上
const LOOKS = {
  basswood: { texture: basswood, swatch: basswoodSwatch, ink: "#4a2a10", blend: "multiply" },
  walnut: { texture: walnut, swatch: walnutSwatch, ink: "#24130a", blend: "multiply" },
  bamboo: { texture: bamboo, swatch: bambooSwatch, ink: "#4a2a10", blend: "multiply" },
  cherry: { texture: cherry, swatch: cherrySwatch, ink: "#3f1d0c", blend: "multiply" },
  cork: { texture: cork, swatch: corkSwatch, ink: "#2f190c", blend: "multiply" },
  cardboard: { texture: cardboard, swatch: cardboardSwatch, ink: "#4a2f17", blend: "multiply" },
  leather: { texture: leather, swatch: leatherSwatch, ink: "#291206", blend: "multiply" },
  acrylic: { texture: acrylic, swatch: acrylicSwatch, ink: "#ffffff", blend: "normal" },
  anodized: { texture: anodized, swatch: anodizedSwatch, ink: "#e4e8ee", blend: "normal" },
  steel: { texture: steel, swatch: steelSwatch, ink: "#2b2e33", blend: "multiply" },
};

/** 材料名 → 预览用的底图、小样和刻痕画法。 */
export function materialLook(name) {
  const kind = materialKind(name);
  return { kind, ...LOOKS[kind] };
}

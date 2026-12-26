// 材料名是用户随手起的，按关键词归类；先判更具体的，“胡桃木”不能被“木”先截走
const RULES = [
  ["walnut", /胡桃|walnut|黑檀|紫檀|鸡翅|柚木|teak/i],
  ["cherry", /樱桃|cherry|红木|花梨|桃花心|mahogany/i],
  ["bamboo", /竹|bamboo/i],
  ["cork", /软木|cork/i],
  ["cardboard", /纸|卡片|cardboard|paper|kraft/i],
  ["leather", /皮|leather|suede/i],
  ["acrylic", /亚克力|有机玻璃|玻璃|acrylic|plexi|pmma|glass/i],
  ["anodized", /氧化|铝|anodi[sz]ed|alumini?um/i],
  ["steel", /钢|铁|金属|铜|钛|steel|metal|brass|titanium/i],
];

/** 认不出的按椴木画：它是默认材料，也是最常见的板材。 */
export function materialKind(name) {
  const text = String(name ?? "");
  return RULES.find(([, pattern]) => pattern.test(text))?.[0] ?? "basswood";
}

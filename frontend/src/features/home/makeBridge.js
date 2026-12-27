import { mergeWriteFillSettings } from "../../shared/materials/fillOptions.js";
import { recentTaskRecall } from "../../shared/engrave/workbenchParams.js";

export const TOOL_BUTTON_LABELS = Object.freeze({
  text: "矢量文字",
  image: "图片处理",
  gcode: "已有G码",
});

const TOOL_TITLES = Object.freeze({
  text: "写几个字",
  image: "刻张照片",
  gcode: "打开文件",
});

/** 将首页入口工具名规整为创作协议工具名（下一步替换成新弹层时直接沿用此契约）。 */
export function normalizeMakeTool(tool) {
  const raw = String(tool || "").toLowerCase().trim();
  if (raw === "file" || raw === "gcode") return "gcode";
  if (raw === "image" || raw === "photo") return "image";
  if (raw === "draw") return "draw";
  return "text";
}

export function makeToolTitle(tool) {
  return TOOL_TITLES[normalizeMakeTool(tool)] || "雕刻工作台";
}

/**
 * 在不修改 `HomePage.jsx` 的前提下，把选中的历史作品或草稿预写入工作台本地存储：
 * 只回填表单，绝不跳过预览与开刻确认门禁直接重发旧刀路。
 */
export function applyDraftToLegacyWorkbenchStorage(draft, storage = globalThis.localStorage) {
  const recall = draft ? recentTaskRecall(draft) : null;
  const tool = recall?.tool ? normalizeMakeTool(recall.tool) : normalizeMakeTool(draft?.source_type);
  if (!recall || !storage) {
    return { tool, recall, needsDomRecall: false };
  }
  const write = (key, value) => {
    try {
      storage.setItem(key, String(value));
    } catch {
      // 存储受限时忽略，后续仍走界面回填
    }
  };
  if (recall.material) write("laser-forge-mat", recall.material);
  if (recall.thickness) write("laser-forge-thick", recall.thickness);
  if (recall.text != null) write("laser-forge-text", recall.text);
  if (Number.isFinite(Number(recall.fontSizeMm)) && Number(recall.fontSizeMm) > 0) {
    write("laser-forge-font-size", String(recall.fontSizeMm));
  }
  if (recall.textStyle) write("laser-forge-text-style", recall.textStyle);
  if (recall.textBorder) write("laser-forge-text-border", JSON.stringify(recall.textBorder));
  if (recall.fillSettingsPatch && Object.keys(recall.fillSettingsPatch).length > 0) {
    mergeWriteFillSettings(recall.fillSettingsPatch);
  }
  // 图片路径、G-code 路径与自定义参数不走 localStorage 初始化，挂载后通过工作台自带的“最近任务回填”触发
  const needsDomRecall = Boolean(
    draft?.workflow_id
    && (recall.imagePath || recall.gcodePath || recall.custom || recall.imageExtras),
  );
  return { tool, recall, needsDomRecall };
}

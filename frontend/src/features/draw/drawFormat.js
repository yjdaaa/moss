import { formatEstimatedDuration } from "../../engrave/makeConfirmPrompt.js";

const oneDecimal = (value) => Number(Number(value).toFixed(1));

/** 预览算出来的成品大小与预计时间；读不到返回空串，由界面写“未知”。 */
export function drawSizeText(record, summary) {
  const width = summary?.actual_width_mm ?? record?.artifacts?.width_mm;
  const height = summary?.actual_height_mm ?? record?.artifacts?.height_mm;
  return Number(width) > 0 && Number(height) > 0 ? `${oneDecimal(width)} × ${oneDecimal(height)} mm` : "";
}

export function drawTimeText(record, summary) {
  return formatEstimatedDuration({ estimated_seconds: summary?.estimated_seconds ?? record?.artifacts?.time_estimate?.estimated_seconds });
}

/** 开刻前激光头要对准哪里。两点对位的任务从第 2 个标记开始，比表单里选的起点优先。 */
export function drawOriginKind(record, formOrigin) {
  if (record?.registration) return "point2";
  return record?.artifacts?.origin || formOrigin;
}

export const ORIGIN_LABELS = { center: "图案正中间", lower_left: "图案左下角", point2: "第 2 个标记" };

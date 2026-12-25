/**
 * 创作弹层起点策略开关位（【安全】，engrave.md §8.1）：
 * 后端图片与文件（非文字）中心起点补齐前必须保持 false，前端锁定左下角并明示；
 * 后端做好后仅需将此开关改为 true（或由外壳传 `allowNonTextCenterOrigin`）即可放开。
 */
export const ALLOW_NON_TEXT_CENTER_ORIGIN = false;

/**
 * 解析当前创作工具的起点策略、界面显示文案与底栏提示。
 */
export function resolveMakeOriginPolicy({
  tool = "text",
  textOrigin = "center",
  textOriginReadOnly = false,
  workflowOrigin = null,
  workflowOriginNote = "",
  hasRegistration = false,
  allowNonTextCenterOrigin = ALLOW_NON_TEXT_CENTER_ORIGIN,
} = {}) {
  const normalizedTool = tool === "image" ? "image" : tool === "file" || tool === "gcode" ? "file" : "text";
  const note = String(workflowOriginNote || "").trim();

  if (hasRegistration) {
    return {
      origin: "point2",
      canChoose: normalizedTool === "text" || Boolean(allowNonTextCenterOrigin),
      valueLabel: "第 2 个标记点",
      subtitle: "已按两点对位生成",
      footerHint: note || "开刻前，确认激光头仍停在第 2 个标记点",
      lockedReason: "",
    };
  }

  if (normalizedTool === "text") {
    const origin = textOrigin === "lower_left" ? "lower_left" : "center";
    return {
      origin,
      canChoose: true,
      valueLabel: origin === "lower_left" ? "左下角" : "木牌中心",
      subtitle: textOriginReadOnly ? "手机只读：仅本次生效" : "",
      footerHint:
        note
        || (origin === "lower_left" ? "开刻前，把激光头移到图案左下角" : "开刻前，把激光头移到木牌中心"),
      lockedReason: "",
    };
  }

  if (normalizedTool === "image") {
    if (allowNonTextCenterOrigin) {
      const origin = (workflowOrigin || textOrigin) === "center" ? "center" : "lower_left";
      return {
        origin,
        canChoose: true,
        valueLabel: origin === "center" ? "木牌中心" : "左下角",
        subtitle: textOriginReadOnly ? "手机只读：仅本次生效" : "",
        footerHint:
          note
          || (origin === "center" ? "开刻前，把激光头移到木牌中心" : "开刻前，把激光头移到图片左下角"),
        lockedReason: "",
      };
    }
    return {
      origin: "lower_left",
      canChoose: false,
      valueLabel: "左下角",
      subtitle: "照片暂锁左下角（正中间起点开发中）",
      footerHint: note || "开刻前，把激光头移到图片左下角",
      lockedReason: "照片正中间起点后端正在开发中，目前固定从图片左下角开始",
    };
  }

  if (allowNonTextCenterOrigin) {
    const origin = workflowOrigin === "center" ? "center" : "lower_left";
    return {
      origin,
      canChoose: true,
      valueLabel: origin === "center" ? "木牌中心" : "左下角",
      subtitle: "具体以 G 码文件内起点为准",
      footerHint: note || "开刻前，把激光头移到文件对应起点",
      lockedReason: "",
    };
  }

  return {
    origin: "lower_left",
    canChoose: false,
    valueLabel: "左下角",
    subtitle: "文件暂锁左下角（正中间起点开发中）",
    footerHint: note || "开刻前，把激光头移到文件左下角（以 G 码内起点为准）",
    lockedReason: "文件正中间起点后端正在开发中，目前固定按左下角 / 文件内起点开始",
  };
}

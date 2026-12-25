/**
 * 解析新版创作弹层当前工具的起点策略、界面显示文案与底栏提示：
 * - 文字与照片均支持“正中间” / “左下角”，默认正中间；统一使用界面文案“正中间”，不沿用后端“木牌中心”；
 * - 打开文件（上传 G-code / NC）起点完全由文件本身决定（X0 Y0），一律不可选起点。
 */
export function resolveMakeOriginPolicy({
  tool = "text",
  textOrigin = "center",
  imageOrigin = "center",
  textOriginReadOnly = false,
  hasRegistration = false,
} = {}) {
  const normalizedTool = tool === "image" ? "image" : tool === "file" || tool === "gcode" ? "file" : "text";

  if (hasRegistration) {
    return {
      origin: "point2",
      canChoose: normalizedTool !== "file",
      valueLabel: "第 2 个标记点",
      subtitle: "已按两点对位生成",
      footerHint: "开刻前，确认激光头仍停在第 2 个标记点",
    };
  }

  if (normalizedTool === "file") {
    return {
      origin: "file_defined",
      canChoose: false,
      valueLabel: "按文件起点",
      subtitle: "按文件里的起点（X0 Y0）开始",
      footerHint: "开刻前，按文件里的起点（X0 Y0）对准激光头",
    };
  }

  if (normalizedTool === "image") {
    const origin = imageOrigin === "lower_left" ? "lower_left" : "center";
    return {
      origin,
      canChoose: true,
      valueLabel: origin === "lower_left" ? "左下角" : "正中间",
      subtitle: "",
      footerHint:
        origin === "lower_left"
          ? "开刻前，把激光头移到左下角"
          : "开刻前，把激光头移到正中间",
    };
  }

  const origin = textOrigin === "lower_left" ? "lower_left" : "center";
  return {
    origin,
    canChoose: true,
    valueLabel: origin === "lower_left" ? "左下角" : "正中间",
    subtitle: textOriginReadOnly ? "手机只读：仅本次生效" : "",
    footerHint:
      origin === "lower_left"
        ? "开刻前，把激光头移到左下角"
        : "开刻前，把激光头移到正中间",
  };
}

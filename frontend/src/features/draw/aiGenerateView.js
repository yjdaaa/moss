/**
 * AI 生图弹窗的纯展示与状态汇总逻辑（零 React / 图片资源依赖，供弹窗与单测共用）。
 */

import { DRAW_AI_LAYER_LABELS, drawAiPreset } from "./drawAiGenerate.js";

export const DRAW_AI_CHANNEL_ITEMS = Object.freeze([
  { key: "draw_image", label: "生图", panelTitle: "配置生图模型" },
  { key: "draw_edit", label: "改图", panelTitle: "配置参考改图模型" },
  { key: "draw_text", label: "文字", panelTitle: "配置文字与矢量模型" },
]);

/** 选中风格卡下方的说明与目标图层文案。 */
export function formatSelectedPresetSummary(presetId, { centerline = false } = {}) {
  const preset = drawAiPreset(presetId);
  if (preset.id === "line_art" && centerline) {
    return `白底粗黑线，转成单线矢量，会放到${DRAW_AI_LAYER_LABELS.engrave}层`;
  }
  const layerLabel = `${DRAW_AI_LAYER_LABELS[preset.layer] || preset.layer}层`;
  const hintMap = {
    line_art: `白底粗黑线，会放到${layerLabel}`,
    cut_silhouette: `一整块实心剪影，描成轮廓后会放到${layerLabel}`,
    stamp_seal: `粗线条徽章，描成矢量后会放到${layerLabel}`,
    woodcut: `排线明暗的版画风格，会放到${layerLabel}`,
    photo_engrave: `灰度写实照片，会放到${layerLabel}`,
    simple_svg: `文本模型直接画 SVG，适合门牌、标牌，会放到${layerLabel}`,
  };
  return hintMap[preset.id] || `${preset.hint}，会放到${layerLabel}`;
}

/** 单个通道（生图 / 改图 / 文字）的状态胶囊文案。 */
export function formatChannelPill(channel) {
  if (!channel || channel.binding_mode === "unbound") {
    return { ready: false, text: "未设置", detail: "未设置", shortIssue: "未设置" };
  }
  if (channel.readiness === "ready") {
    const label = [channel.provider_name, channel.model].filter(Boolean).join(" · ") || "已就绪";
    return { ready: true, text: label, detail: `${label} · 已就绪`, shortIssue: "" };
  }
  const statusText = channel.readiness === "disabled"
    ? "已停用"
    : channel.readiness === "invalid"
      ? "配置失效"
      : "未设置";
  const text = channel.model ? `${channel.model} · ${statusText}` : statusText;
  const detail = channel.reason ? `${statusText}（${channel.reason}）` : statusText;
  return { ready: false, text, detail, shortIssue: statusText };
}

/**
 * 底部一行「用谁生图 + 其他通道状态异常提醒 + 费用/外发提示」：
 * - 只展示后端读到的真实供应商与模型名，不编造；
 * - 改图或文字通道未设置/停用/失效时在摘要中如实标出，确保三通道状态绝不隐身；
 * - 费用与外发提示恒定返回，不得隐藏。
 */
export function formatFooterModelSummary(status, presetId) {
  const costNote = "描述会发送给绑定的模型，可能产生费用";
  if (!status) {
    return {
      primaryText: "正在读取模型状态…",
      otherIssuesText: "",
      costNote,
      fullLine: `正在读取模型状态… · ${costNote}`,
    };
  }
  const svg = presetId === "simple_svg";
  const primaryKey = svg ? "draw_text" : "draw_image";
  const verb = svg ? "画 SVG" : "生图";
  const primary = status[primaryKey];
  const primaryView = formatChannelPill(primary);

  let primaryText;
  if (primaryView.ready) {
    const who = primary.provider_name && primary.model
      ? `${primary.provider_name}（${primary.model}）`
      : primary.provider_name || primary.model || "已绑定模型";
    primaryText = `用 ${who} ${verb}`;
  } else if (!primary || primary.binding_mode === "unbound") {
    primaryText = svg ? "未设置文字模型" : "未设置生图模型";
  } else {
    primaryText = `${svg ? "文字模型" : "生图模型"}${primaryView.shortIssue}`;
  }

  const otherIssues = [];
  for (const item of DRAW_AI_CHANNEL_ITEMS) {
    if (item.key === primaryKey) continue;
    const view = formatChannelPill(status[item.key]);
    if (!view.ready) {
      otherIssues.push(`${item.label}${view.shortIssue}`);
    }
  }
  const otherIssuesText = otherIssues.length > 0 ? otherIssues.join("、") : "";
  const head = otherIssuesText ? `${primaryText}（${otherIssuesText}）` : primaryText;

  return {
    primaryText,
    otherIssuesText,
    costNote,
    fullLine: `${head} · ${costNote}`,
  };
}

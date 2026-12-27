import { showConfirm } from "../../../ui/appDialog.js";

/** 删除供应商前确认；还有功能在用时写明哪些功能要重新选模型。 */
export function confirmDeleteProvider(provider, usedSlots) {
  const main = [...new Set(usedSlots.filter((slot) => !slot.isFallback).map((slot) => slot.label))];
  const impact = main.length > 0 ? `「${main.join(" / ")}」正在用它，删除后要重新选模型。` : "";
  return showConfirm(`删除「${provider.name}」和它的密钥吗？${impact}删除后无法恢复。`, {
    title: `删除 ${provider.name}`,
    tone: "warning",
    danger: true,
    confirmText: "删除",
    cancelText: "取消",
    defaultFocus: "cancel",
  });
}

// 加工反馈记录的分类来源文字（本机 Jev、OpenRouter Jev、TypeSafe Jev 与本地规则分开显示）。
export function feedbackSourceLabel(entry) {
  const source = entry?.source;
  if (
    source === "typesafe" ||
    source === "registry_typesafe" ||
    source === "typesafe_fallback"
  ) {
    return "TypeSafe Jev";
  }
  if (
    source === "openrouter" ||
    source === "registry_openrouter" ||
    source === "openrouter_fallback" ||
    source === "openrouter_llm_reuse"
  ) {
    return "OpenRouter Jev";
  }
  if (source === "local_jev" || source === "registry_local_gateway") {
    const model = typeof entry.decision?.model === "string" ? entry.decision.model.trim() : "";
    return model ? `本机 Jev · ${model}` : "本机 Jev";
  }
  return "本地规则";
}

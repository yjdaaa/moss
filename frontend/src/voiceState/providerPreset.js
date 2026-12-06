// 云端供应商卡片的“简单 / 高级”分界（n213 ⑤）：选了常用厂商预设后只露出密钥（与必须自己填的项），
// 其余字段收进“高级”；只要有字段偏离预设默认、出错或没选预设（自定义），高级就自动展开。
import { CLOUD_VENDOR_PRESETS } from "./sections.js";

function normUrl(value) {
  return String(value || "").trim().replace(/\/+$/, "").toLowerCase();
}

function presetKind(preset) {
  return preset?.kind || "openai";
}

/** 预设里的地址要用户自己改才有意义（自建服务、本机 Ollama）：这类预设把地址留在首屏。 */
export function presetNeedsAddress(preset) {
  if (!preset) return false;
  if (presetKind(preset) === "gpt_sovits") return true;
  return /^(?:https?:\/\/)?(?:127\.0\.0\.1|localhost)(?::|\/|$)/i.test(String(preset.url || "").trim());
}

/** 按接口类型、地址（自建克隆与 Jev 结合模型）把表单对回某个常用厂商预设；对不上（含自定义）返回 null。 */
export function matchVendorPreset(section, form) {
  const kind = form?.kind || "openai";
  const model = String(form?.model || "").trim().toLowerCase();
  for (const preset of CLOUD_VENDOR_PRESETS[section] || []) {
    if (preset.id === "custom" || presetKind(preset) !== kind) continue;
    if (kind === "edge") return preset;
    if (kind === "gpt_sovits") {
      if (model && model === String(preset.model || "").toLowerCase()) return preset;
      continue;
    }
    if (section === "jev") {
      if (
        normUrl(preset.url) &&
        normUrl(preset.url) === normUrl(form?.url) &&
        model === String(preset.model || "").trim().toLowerCase()
      ) {
        return preset;
      }
      continue;
    }
    if (normUrl(preset.url) && normUrl(preset.url) === normUrl(form?.url)) return preset;
  }
  return null;
}

/**
 * 计算常用厂商预设胶囊的当前高亮项（`.is-active`）：
 * - 用户刚点「自定义」（`chosenPresetId === "custom"`）且仍是空地址或自定义地址时，高亮 `"custom"`；
 * - 用户刚点某个厂商预设且接口类型 / 固定地址未偏离该厂商时，保持该预设高亮；
 * - 其余情况按地址与接口类型自动回退匹配（不锁死默认模型名），无匹配但已填地址时高亮 `"custom"`，全空表单不高亮任何项。
 */
export function activeVendorPresetId(section, form, chosenPresetId = "") {
  const list = CLOUD_VENDOR_PRESETS[section] || [];
  const kind = form?.kind || "openai";
  const model = String(form?.model || "").trim().toLowerCase();
  if (chosenPresetId === "custom") {
    if (kind === "openai" && !matchVendorPreset(section, form)) return "custom";
  } else if (chosenPresetId) {
    const chosen = list.find((item) => item.id === chosenPresetId && item.id !== "custom") || null;
    if (chosen && presetKind(chosen) === kind) {
      const chosenKind = presetKind(chosen);
      const valid =
        chosenKind === "edge"
          ? true
          : chosenKind === "gpt_sovits"
            ? model === String(chosen.model || "").trim().toLowerCase()
            : section === "jev"
              ? normUrl(form?.url) === normUrl(chosen.url) && model === String(chosen.model || "").trim().toLowerCase()
              : presetNeedsAddress(chosen) || normUrl(form?.url) === normUrl(chosen.url);
      if (valid) return chosen.id;
    }
  }
  const matched = matchVendorPreset(section, form);
  if (matched) return matched.id;
  if (normUrl(form?.url) && list.some((item) => item.id === "custom")) return "custom";
  return "";
}

/** 表单里哪些“高级项”偏离了预设默认：返回键名列表（空表示全是默认）。音色是用户关心的选择，不算偏离。 */
export function presetDivergence(section, form, preset) {
  if (!preset) return [];
  const out = [];
  const name = String(form?.name || "").trim();
  if (name && name !== String(preset.name || "").trim()) out.push("name");
  if ((form?.kind || "openai") !== presetKind(preset)) out.push("kind");
  const kind = presetKind(preset);
  if (kind !== "edge" && !presetNeedsAddress(preset) && normUrl(form?.url) !== normUrl(preset.url)) out.push("url");
  const presetModel = String(preset.model || "").trim().toLowerCase();
  if (presetModel && String(form?.model || "").trim().toLowerCase() !== presetModel) out.push("model");
  if (section === "tts") {
    const speed = String(form?.speed ?? "1").trim();
    if (speed && Number(speed) !== 1) out.push("speed");
    if (kind === "gpt_sovits" && preset.prompt_text !== undefined) {
      if (String(form?.prompt_text || "").trim() !== String(preset.prompt_text || "").trim()) out.push("prompt_text");
    }
  }
  return out;
}

/**
 * 卡片分区：`showUrl` / `showModel` 为真时地址、模型留在首屏（自定义供应商、自建服务、预设没给默认模型），
 * 否则收进“高级”；`advancedForced` 为真时高级自动展开。`chosenPresetId` 是用户刚点的预设（优先于按内容对号）。
 */
export function providerCardView(section, form, chosenPresetId = "") {
  const list = CLOUD_VENDOR_PRESETS[section] || [];
  const chosen = chosenPresetId ? list.find((item) => item.id === chosenPresetId) || null : null;
  const preset = chosen ? (chosen.id === "custom" ? null : chosen) : matchVendorPreset(section, form);
  const diverged = presetDivergence(section, form, preset);
  return {
    preset,
    diverged,
    showUrl: !preset || presetNeedsAddress(preset),
    showModel: !preset || !String(preset.model || "").trim(),
    advancedForced: !preset || diverged.length > 0,
  };
}

/**
 * 厂商卡“高级”折叠是否自动展开：偏离预设 / 没选预设、测试失败、有端点提示，
 * 或表单自己的输入校验出错（修正处可能就在高级里，如千问克隆专属音色没有系统音色时要去高级上传录音）。
 * `inputError` 只在表单有内容且改过时传入，空白表单不弹开。
 */
export function providerAdvancedAutoOpen(view, { testFailed = false, hints = false, inputError = "" } = {}) {
  return Boolean(view?.advancedForced || testFailed || hints || inputError);
}

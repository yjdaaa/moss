import { sameBindingScope } from "../../aiProviders.js";
import { refreshAiRegistry } from "../../aiRegistryStore.js";
import { voiceApi } from "../../voiceApi.js";
import {
  COLAB_TTS_LOCKED_TEXT,
  builtinSectionSourceView,
  builtinSourceSwitchPatch,
  voiceBindingReady,
  voiceBindingSummary,
  voiceErrorText,
} from "../../voiceState.js";
import { restartEffect } from "./shared.js";

/**
 * 保存与切换、失败与重试之间，绑定可能被别的入口改掉。`binding` 是语音服务刚报告的这个槽位，
 * `target` 是用户要的 `{ provider_id, model_id, expected_binding_scope, registry_revision }`；
 * 供应商、模型、服务地址任何一样对不上就返回说明，一致时返回空串。
 */
export async function bindingChangedText(slotId, binding, target) {
  if (binding?.provider_id !== target.provider_id || binding.model_id !== target.model_id) {
    return binding?.binding_mode === "registry_ref"
      ? `这里的模型已在别处换成 ${voiceBindingSummary(binding)}`
      : "这里的模型已在别处被清空";
  }
  // 版本没动过，地址就没动过；动过才需要再读一次账本核对
  if (binding.registry_revision === target.registry_revision) return "";
  const ledger = await refreshAiRegistry({ silent: true, force: true, includeCatalog: false });
  if (!ledger) return "模型配置刚在别处改过，现在读不到最新内容，没法确认服务地址";
  const saved = ledger.slots[slotId];
  return saved?.expected_binding_scope && sameBindingScope(saved.expected_binding_scope, target.expected_binding_scope)
    ? ""
    : "这个模型的服务地址刚在别处换过";
}

/** 语音服务的实际来源是不是已经是这次要的。 */
function sourceApplied(status, { section, source }, patch) {
  // 设置值相同不代表来源相同：受管克隆声在用时 tts 本来就是 false，要写一次才会清掉克隆标记
  const wanted = source !== "cloud" ? "local" : section === "jev" ? "jev" : "cloud";
  const settings = status.local?.settings || {};
  return builtinSectionSourceView(section, status).source === wanted
    && Object.entries(patch).every(([key, value]) => settings[key] === value);
}

/**
 * 切换内置语音一个或几个环节的实际来源，全部核对通过后只写一次，返回 `{ ok, text, changed?, status?, patch? }`。
 * `changes` 每项是 `{ section, source, target }`：`source` 为 `cloud` 或 `local:<模型 id>`，切云端要带 `target`（见 `bindingChangedText`）。
 * 是否成功只看写完之后服务报告的真实来源与绑定，`changed` 表示前提已变、不能原样重试。
 * 后端先写盘再重启服务：重启失败时来源已经改了、服务却停着，所以失败后重新读取真实状态；
 * 再次调用时如果实际来源已经是目标、只差服务没起来，就直接启动服务。
 * 占用状态由调用方管理：从保存绑定到切换完成是一个动作，中途不能放开别的入口。
 */
export async function applyBuiltinSources(builtin, changes) {
  const cloudChanges = changes.filter((change) => change.source === "cloud");
  const changedText = async (status) => {
    for (const { section, target } of cloudChanges) {
      const text = await bindingChangedText(`voice_${section}`, status.registry_bindings?.[`voice_${section}`], target);
      if (text) return text;
    }
    return "";
  };
  try {
    // 刚保存的绑定还没进页面状态，按后端最新状态计算要改的设置
    const fresh = await voiceApi.builtinStatus({ lite: true });
    const movedText = await changedText(fresh);
    if (movedText) {
      builtin.setStatus(fresh);
      return { ok: false, changed: true, text: `没有切换：${movedText}，请重新选择` };
    }
    const plans = [];
    for (const change of changes) {
      const { section, source } = change;
      const binding = fresh.registry_bindings?.[`voice_${section}`];
      // 后端判定云端绑定还不能用时不写设置，免得停掉本地后两头都用不了；大模型没有来源开关，只核对绑定
      const patch = source === "cloud" && !voiceBindingReady(binding)
        ? null
        : section === "llm" ? {} : builtinSourceSwitchPatch(fresh, section, source);
      if (!patch) {
        return {
          ok: false,
          text: section === "tts" && fresh.local?.colab?.active ? COLAB_TTS_LOCKED_TEXT : binding?.reason || "所选模型当前不可用",
        };
      }
      plans.push({ change, patch });
    }
    const patch = Object.assign({}, ...plans.map((plan) => plan.patch));
    const applied = (status) => plans.every((plan) => sourceApplied(status, plan.change, plan.patch));
    const startOnly = !fresh.running && applied(fresh);
    const next = startOnly ? await voiceApi.builtinStart() : await voiceApi.localSave(patch);
    builtin.setStatus(next);
    // 写入和返回之间别的入口也可能改过：以返回的真实状态为准
    const lateText = await changedText(next);
    if (lateText) return { ok: false, changed: true, text: `已切到云端，但${lateText}，请确认后重新选择` };
    if (!applied(next)) return { ok: false, changed: true, text: "没有换成：来源刚在别处改过，请按现在的状态重新选择" };
    return { ok: true, text: startOnly ? "内置语音服务已启动" : restartEffect(next), status: next, patch };
  } catch (error) {
    const text = voiceErrorText(error);
    const after = await voiceApi.builtinStatus({ lite: true }).catch(() => null);
    if (after) builtin.setStatus(after);
    return { ok: false, text: after && !after.running ? `内置语音服务没有启动起来（${text}）` : text };
  }
}

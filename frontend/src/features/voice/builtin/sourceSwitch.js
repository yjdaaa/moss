import { sameBindingScope } from "../../../shared/ai/aiProviders.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import {
  COLAB_TTS_LOCKED_TEXT,
  builtinSectionSourceView,
  builtinSourceSwitchPatch,
  voiceBindingReady,
  voiceBindingSummary,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import { restartEffect } from "./shared.js";

/**
 * 保存与切换、失败与重试之间，绑定可能被别的入口改掉。`binding` 是语音服务刚报告的这个槽位，
 * `target` 是用户要的 `{ provider_id, model_id, expected_binding_scope, registry_revision }`；
 * 供应商、模型、服务地址任何一样对不上就返回说明，一致时返回空串。
 * 地址范围直接比状态里的那一份，不再为核对另读账本。
 */
export function bindingChangedText(binding, target) {
  if (binding?.provider_id !== target.provider_id || binding.model_id !== target.model_id) {
    return binding?.binding_mode === "registry_ref"
      ? `这里的模型已在别处换成 ${voiceBindingSummary(binding)}`
      : "这里的模型已在别处被清空";
  }
  const scope = binding?.expected_binding_scope;
  if (!scope || typeof scope !== "object") {
    return "模型配置刚在别处改过，现在读不到最新内容，没法确认服务地址";
  }
  return sameBindingScope(scope, target.expected_binding_scope)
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
 * 云端切换必须带上供应商、模型和地址范围，交给保存命令在同一临界区核对；对不上就什么都不写。
 * 缺了其中任何一项就直接说明，不读状态也不写入。混搭栏切到云端也走这里，目标是点击时语音状态里的那一份绑定。
 * 后端先写盘再重启服务：重启失败时来源已经改了、服务却停着，所以失败后用状态钩子里的版本号重读；
 * 绑定已经换成别的或被清空时同样重读，不把这次较早的读取写回页面。
 * 再次调用时如果实际来源已经是目标、只差服务没起来，没有云端核对就直接启动；带了核对则先保存，成功且仍停着才启动。
 * 占用状态由调用方管理：从保存绑定到切换完成是一个动作，中途不能放开别的入口。
 */
export async function applyBuiltinSources(builtin, changes) {
  const cloudChanges = changes.filter((change) => change.source === "cloud");
  if (cloudChanges.some((change) => !change.target?.provider_id || !change.target?.model_id || !change.target?.expected_binding_scope)) {
    return { ok: false, changed: true, text: "没有切换：没带上要核对的供应商、模型或地址范围，请重新选择" };
  }
  const changedText = async (status) => {
    for (const { section, target } of cloudChanges) {
      const text = await bindingChangedText(status.registry_bindings?.[`voice_${section}`], target);
      if (text) return text;
    }
    return "";
  };
  try {
    // 刚保存的绑定还没进页面状态，按后端最新状态计算要改的设置。
    // 绑定是否仍是用户点的那一家，由保存命令在同一临界区核对，这里不再先读一次。
    const fresh = await voiceApi.builtinStatus({ lite: true });
    const plans = [];
    for (const change of changes) {
      const { section, source } = change;
      const binding = fresh.registry_bindings?.[`voice_${section}`];
      // 后端判定云端绑定还不能用时不写设置，免得停掉本地后两头都用不了；大模型没有来源开关，只核对绑定
      const patch = source === "cloud" && !voiceBindingReady(binding)
        ? null
        : section === "llm" ? {} : builtinSourceSwitchPatch(fresh, section, source);
      if (!patch) {
        // 只在这一支看槽位是不是已经换成别的或被清空。同一家只是停用时，仍说明不可用并允许重试。
        if (source === "cloud") {
          const moved = await changedText(fresh);
          if (moved) {
            await builtin.refreshStatus();
            return { ok: false, changed: true, text: `没有切换：${moved}，请重新选择` };
          }
        }
        return {
          ok: false,
          text: section === "tts" && fresh.local?.colab?.active ? COLAB_TTS_LOCKED_TEXT : binding?.reason || "所选模型当前不可用",
        };
      }
      plans.push({ change, patch });
    }
    const patch = Object.assign({}, ...plans.map((plan) => plan.patch));
    const expected = {};
    for (const { section, target } of cloudChanges) {
      expected[`voice_${section}`] = {
        provider_id: target.provider_id,
        model_id: target.model_id,
        expected_binding_scope: target.expected_binding_scope,
      };
    }
    if (Object.keys(expected).length > 0) patch.expected_slot_bindings = expected;
    const applied = (status) => plans.every((plan) => sourceApplied(status, plan.change, plan.patch));
    // 服务已停且设置已是目标、又没有云端核对：只启动。其余先保存；带了核对且保存后仍停着才启动。
    const stoppedOnTarget = !fresh.running && applied(fresh);
    const mustSave = !stoppedOnTarget || Object.keys(expected).length > 0;
    let next = mustSave ? await voiceApi.localSave(patch) : null;
    const startOnly = stoppedOnTarget && !next?.running;
    if (startOnly) next = await voiceApi.builtinStart();
    builtin.setStatus(next);
    // 写入和返回之间别的入口也可能改过：以返回的真实状态为准
    const lateText = await changedText(next);
    if (lateText) return { ok: false, changed: true, text: `已切到云端，但${lateText}，请确认后重新选择` };
    if (!applied(next)) return { ok: false, changed: true, text: "没有换成：来源刚在别处改过，请按现在的状态重新选择" };
    return { ok: true, text: startOnly ? "内置语音服务已启动" : restartEffect(next), status: next, patch };
  } catch (error) {
    // 走状态钩子已有的版本号：旧读取不会盖住后到的新状态，也不会把在途的新读取作废。
    const after = await builtin.refreshStatus();
    if (error?.code === "voice_binding_changed") {
      const text = (after && await changedText(after)) || error.message || "这里的模型刚在别处改过";
      return { ok: false, changed: true, text: `没有切换：${text}，请重新选择` };
    }
    const text = voiceErrorText(error);
    return { ok: false, text: after && !after.running ? `内置语音服务没有启动起来（${text}）` : text };
  }
}

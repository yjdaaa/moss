import React, { useEffect, useState } from "react";
import { voiceApi } from "../../voiceApi.js";
import { SaveBar, VoiceGroup, focusVoiceGroup } from "../VoiceLayout.jsx";
import { AdvancedFold } from "./AdvancedFold.jsx";
import {
  DEFAULT_JEV_MODEL,
  EXPERIENCE_KEYS,
  BUILTIN_ASR_CORRECTION_PREVIEW,
  MAX_CUSTOM_PERSONAS,
  WAIT_CUE_STYLE_OPTIONS,
  newCustomPersonaId,
  normalizeWaitCueStyle,
  parseCustomPersonas,
  personaOptions,
  canonicalLocalJevModel,
  experienceAccuracyError,
  experienceSettingsError,
  isAsrHotwordsSupported,
  isLlmFastReplySupported,
  savedNoteText,
  voiceErrorText,
  waitCueStylePatch,
} from "../../voiceState.js";
import { JEV_GROUP_TITLE, restartEffect } from "./shared.js";
import { useLocalGroup } from "./useLocalGroup.js";

/** n59 自建角色：名字 + 人设，最多 6 个；表单里存 JSON 文字。 */
function CustomPersonaEditor({ value, onChange, onRemove }) {
  const roles = parseCustomPersonas(value);
  const commit = (next) => onChange(JSON.stringify(next));
  const edit = (index, key, text) => commit(roles.map((role, i) => (i === index ? { ...role, [key]: text } : role)));
  return (
    <div className="voice-wide voice-persona-editor" id="voice-custom-personas" style={{ display: "grid", gap: 8 }}>
      <span>自建角色（可选，最多 {MAX_CUSTOM_PERSONAS} 个；名字最多 12 字，人设最多 300 字，写性格、说话方式和口头禅；不能写 G-code）</span>
      {roles.map((role, index) => (
        <div className="voice-persona-row" key={role.id} style={{ display: "flex", flexWrap: "wrap", gap: 8, alignItems: "flex-start" }}>
          <input
            className="text-input"
            type="text"
            maxLength={12}
            placeholder="角色名，如：老师傅"
            style={{ flex: "0 1 10em", minWidth: "7em" }}
            value={role.name}
            onChange={(e) => edit(index, "name", e.target.value)}
            aria-label={`自建角色 ${index + 1} 名字`}
          />
          <textarea
            className="text-input"
            rows={2}
            maxLength={300}
            placeholder="例如：说话像干了二十年的老师傅，话少，先说结论，偶尔提醒一句安全。"
            style={{ flex: "1 1 14em", minWidth: 0 }}
            value={role.prompt}
            onChange={(e) => edit(index, "prompt", e.target.value)}
            aria-label={`自建角色 ${index + 1} 人设`}
          />
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() => {
              commit(roles.filter((_, i) => i !== index));
              onRemove?.(role.id);
            }}
          >
            删除
          </button>
        </div>
      ))}
      {roles.length < MAX_CUSTOM_PERSONAS && (
        <button
          type="button"
          className="btn btn-ghost"
          id="voice-custom-persona-add"
          style={{ justifySelf: "start" }}
          onClick={() => commit([...roles, { id: newCustomPersonaId(roles), name: "", prompt: "" }])}
        >
          新增角色
        </button>
      )}
    </div>
  );
}

/**
 * 对话体验：首屏只有说话角色和插话，其余收进“更多设置”（n213 ⑤）。
 * n69：小智彩屏画风只在“设备 › 副屏预览”切换、Jev 开关只在顶部第 3 栏切换；
 * n213 ④：Jev 细项并进“模型”标签的 Jev 组，这里只留一行状态和跳转。
 */
export function ExperienceGroup({ builtin }) {
  const group = useLocalGroup(builtin, EXPERIENCE_KEYS, experienceSettingsError);
  const { baseline, draft: form, update, dirty, error, result } = group;
  const busy = builtin.busy;
  // “识别准确度”是嵌在“更多设置”里的第二层折叠：它自己的字段校验出错时也要展开，修正处才看得见
  const [accuracyOpen, setAccuracyOpen] = useState(false);
  const accuracyFailed = Boolean(dirty && experienceAccuracyError(form));
  useEffect(() => {
    if (accuracyFailed) setAccuracyOpen(true);
  }, [accuracyFailed]);
  const selectedJevModel = form.jev_model || baseline.jev_model || DEFAULT_JEV_MODEL;
  const activeLocalJevId = canonicalLocalJevModel(selectedJevModel);
  const isLocalJev = Boolean(activeLocalJevId);
  const jevOn = Boolean(baseline.jev_filter_enabled);
  const styleLabel = personaOptions(baseline.custom_personas).find((opt) => opt.id === (baseline.persona_style || "workshop"))?.label?.replace(/（.*）$/, "") || "简明工坊助手";
  const corrCount = String(baseline.custom_asr_corrections || "").split(/\r?\n/).filter((w) => w.trim()).length;
  // 热词：本地 SenseVoice 与 FireRedASR2-CTC 不支持；X-ASR 热词识别只对本地 X-ASR 有意义（2026-11-08 n73 只在用得上时显示）
  const localAsrModel = baseline.asr ? String(baseline.asr_model || "") : "";
  const hotwordsSupported = isAsrHotwordsSupported(form, builtin.status);
  const fastReplySupported = isLlmFastReplySupported(builtin.status);
  const xAsrInUse = localAsrModel.startsWith("x_asr");
  const changeWaitCueStyle = async (rawStyle) => {
    const patch = waitCueStylePatch(rawStyle);
    const nextStyle = patch.wait_cue_style;
    update("wait_cue_style", nextStyle);
    update("wait_cue", nextStyle !== "off");
    builtin.setBusy("local-save-wait-cue");
    try {
      const next = await voiceApi.localSave(patch);
      builtin.setStatus(next);
      group.setResult({ ok: true, text: savedNoteText("等待提示设置", restartEffect(next)) });
    } catch (e) {
      update("wait_cue_style", baseline.wait_cue_style);
      update("wait_cue", baseline.wait_cue);
      group.setResult({ ok: false, text: `保存失败：${voiceErrorText(e)}` });
    } finally {
      builtin.setBusy("");
    }
  };
  const waitCueSummary =
    baseline.wait_cue_style === "off"
      ? "等待提示关"
      : baseline.wait_cue_style === "voice"
        ? "等待提示：我想想"
        : "等待提示：轻提示音";
  const summary = [
    styleLabel,
    ...(fastReplySupported ? [baseline.llm_fast_reply !== false ? "快速回答开" : "快速回答关"] : []),
    waitCueSummary,
    baseline.barge_in_mode === "off" ? "插话关" : "自动（跟随实时）",
    baseline.asr_homophone_fix !== false ? `同音纠偏开${corrCount ? `(+${corrCount})` : ""}` : "同音纠偏关",
  ].join(" · ");
  return (
    <VoiceGroup id="experience" title="对话体验" summary={summary} dirty={dirty}>
      <p className="voice-muted">停止词整句命中时立即请求急停，不能关闭；设备是否停下仍需确认。</p>
      <div className="voice-form-grid">
        <label className="voice-wide">
          <span>说话角色</span>
          <select
            className="select-input"
            value={form.persona_style || "workshop"}
            onChange={(e) => update("persona_style", e.target.value)}
            id="voice-persona-style"
          >
            {personaOptions(form.custom_personas).map((opt) => (
              <option key={opt.id} value={opt.id}>
                {opt.label}
              </option>
            ))}
          </select>
          <small className="voice-muted" id="voice-persona-hint">
            {personaOptions(form.custom_personas).find((opt) => opt.id === (form.persona_style || "workshop"))?.hint || ""}
            {" "}只改语气，复述确认与急停对所有角色锁定；声音在“语音合成”里换；也可以对小智说“换成冷面幽默”。
          </small>
        </label>
        <label className="voice-wide">
          <span>自然插话</span>
          <select
            className="select-input"
            value={form.barge_in_mode === "off" ? "off" : "auto"}
            onChange={(e) => update("barge_in_mode", e.target.value)}
            id="voice-barge-in-mode"
          >
            <option value="auto">自动（跟随实时模式）</option>
            <option value="off">关闭</option>
          </select>
          <small className="voice-muted" id="voice-barge-in-hint">
            实时拾音模式下自动开启；如回声消除不佳会自打断，可改为关闭
          </small>
        </label>
        {form.barge_in_mode !== "off" && (
          <label>
            <span>连续插话时长（300 ~ 600 毫秒）</span>
            <input className="text-input" type="number" min="300" max="600" step="20" value={form.barge_in_ms} onChange={(e) => update("barge_in_ms", e.target.value)} id="voice-barge-in-ms" />
          </label>
        )}
      </div>

      {/* n213 ⑤：首屏只留说话角色和插话，其余次要项收进“更多设置”；校验出错时自动展开 */}
      <AdvancedFold
        id="voice-experience-more"
        label="更多设置"
        hint="背景说明、自建角色、快速回答、等待提示、播报、旁人说话、识别纠偏"
        autoOpen={Boolean(dirty && error) || accuracyFailed}
      >
        <div className="voice-form-grid">
          <label className="voice-check voice-wide">
            <input
              type="checkbox"
              checked={form.persona_risk_notes === true}
              onChange={(e) => update("persona_risk_notes", e.target.checked)}
              id="voice-persona-risk-notes"
            />
            <span title="所有角色都能用：建议时只说把握较大 / 一般 / 不大，不报百分比，点出最主要的风险；没把握建议先在边角料上试。">
              给加工建议时附上把握高低和主要风险
            </span>
          </label>
          <CustomPersonaEditor
            value={form.custom_personas}
            onChange={(next) => update("custom_personas", next)}
            onRemove={(id) => {
              // Deleting the selected role falls back to the default one, as the backend does.
              if ((form.persona_style || "workshop") === id) update("persona_style", "workshop");
            }}
          />
          <label className="voice-wide">
            <span>工坊背景说明（可选，最多 300 字）</span>
            <input
              className="text-input"
              type="text"
              maxLength={300}
              placeholder="例如：工坊主力机是翼宿 5W 蓝光雕刻机，平时主要做木质书签与亚克力铭牌"
              value={form.persona_prompt || ""}
              onChange={(e) => update("persona_prompt", e.target.value)}
              id="voice-persona-prompt"
            />
          </label>
          {fastReplySupported && (
            <label className="voice-check voice-wide">
              <input type="checkbox" checked={form.llm_fast_reply !== false} onChange={(e) => update("llm_fast_reply", e.target.checked)} id="voice-llm-fast-reply" />
              <span title="对阿里云百炼、硅基流动、火山方舟、智谱、OpenRouter、OpenAI GPT-5 等请求关闭大模型思考，每轮少等几秒；服务不支持时自动按原样调用。复述确认、电脑审批与急停由程序把关，不受影响。">
                快速回答（让大模型不先思考，回答更快；默认开）
              </span>
            </label>
          )}
          <label className="voice-wide">
            <span>等待提示</span>
            <select
              className="select-input"
              value={normalizeWaitCueStyle(form)}
              disabled={Boolean(busy)}
              onChange={(e) => void changeWaitCueStyle(e.target.value)}
              id="voice-wait-cue"
            >
              {WAIT_CUE_STYLE_OPTIONS.map((opt) => (
                <option key={opt.id} value={opt.id}>
                  {opt.label}
                </option>
              ))}
            </select>
            <small className="voice-muted" id="voice-wait-cue-hint">
              说完约 3 秒还没开口时提示一次
            </small>
          </label>
          <label className="voice-check voice-wide">
            <input type="checkbox" checked={form.job_done_announce} onChange={(e) => update("job_done_announce", e.target.checked)} id="voice-job-announce" />
            <span title="只在设备在线且当前不在说话时播报；播报中被打断按插话机制处理。">加工结束后主动播报结果</span>
          </label>
          <label className="voice-check voice-wide">
            <input
              type="checkbox"
              checked={form.ignore_bystanders !== false}
              onChange={(e) => update("ignore_bystanders", e.target.checked)}
              id="voice-ignore-bystanders"
            />
            <span title="自动 / 实时拾音时，大模型判断一句话明显不是对小智说的（跟旁人说话、打电话、电视声）就不回应；小智说着话被这种话打断时接着说完。按键说话不受影响。偶尔把对小智说的话当成旁人的，可以关掉。">
              旁人说话不接话（默认开）
            </span>
          </label>
        <label className="voice-check voice-wide">
          <input type="checkbox" checked={form.read_only_shortcuts} onChange={(e) => update("read_only_shortcuts", e.target.checked)} id="voice-read-shortcuts" />
          <span title="问状态、连接、进度、剩余时间与材料时直接回答，不经大模型。开启 Jev 后口语化的问法也能走这条快路。">快捷查询（状态、进度等直接回答，不经大模型）</span>
        </label>
          <div className="voice-wide voice-inline" id="voice-experience-jev-line">
            <span>
              Jev 粗筛：<b>{jevOn ? (isLocalJev ? "已开启（本地模型）" : "已开启（云端模型）") : "未开启"}</b>
              <span className="voice-muted">（开关在顶部第 3 栏，细项和模型配置在“{JEV_GROUP_TITLE}”）</span>
            </span>
            <button type="button" className="voice-link-btn" onClick={() => focusVoiceGroup("builtin-model-jev", "voice-group-builtin-model-jev")} id="voice-experience-jev-goto">
              去 Jev 设置
            </button>
          </div>
          </div>
        <details className="voice-more" id="voice-experience-accuracy" open={accuracyOpen} onToggle={(event) => setAccuracyOpen(event.currentTarget.open)}>
          <summary>识别准确度：热词与同音纠偏</summary>
          <div className="voice-form-grid">
            <label className="voice-check voice-wide">
              <input
                type="checkbox"
                checked={form.asr_homophone_fix !== false}
                onChange={(e) => update("asr_homophone_fix", e.target.checked)}
                id="voice-asr-homophone-fix"
              />
              <span title={`云端和本地识别出的文字都会先过一遍内置纠偏表：${BUILTIN_ASR_CORRECTION_PREVIEW}`}>激光行业同音错词自动纠偏</span>
            </label>
            <label className="voice-wide">
              <span title="不管识别模型是否支持热词都立即生效；急停等安全词受保护，不会被改写。">自己的同音纠偏（每行一条“错词=正词”，最多 64 条）</span>
              <textarea
                className="text-input"
                rows={3}
                placeholder={"例如：\n红松木=樟子松\n大鱼一宿=大鱼翼宿"}
                value={form.custom_asr_corrections || ""}
                onChange={(e) => update("custom_asr_corrections", e.target.value)}
                id="voice-asr-corrections"
              />
            </label>
            <label className="voice-wide">
              <span title="只改小智念出来的读法，屏幕字幕和对话记录仍显示原文；“急停”不能改。">念错的词改读法（每行一条“原文=读法”，最多 64 条）</span>
              <textarea
                className="text-input"
                rows={3}
                placeholder={"例如：\nG-code=G 代码\nMOSS=摩斯"}
                value={form.custom_tts_readings || ""}
                onChange={(e) => update("custom_tts_readings", e.target.value)}
                id="voice-tts-readings"
              />
            </label>
            {xAsrInUse && (
              <label className="voice-check voice-wide">
                <input type="checkbox" checked={form.asr_beam_search} onChange={(e) => update("asr_beam_search", e.target.checked)} id="voice-asr-beam" />
                <span>X-ASR 热词识别（识别较慢时可关闭）</span>
              </label>
            )}
            {hotwordsSupported && (
              <label className="voice-wide">
                <span title="自动合并材料名称和行业词。X-ASR 暂不支持英文热词。">自定义热词（每行一条，最多 64 条）</span>
                <textarea className="text-input" rows={3} value={form.custom_hotwords} onChange={(e) => update("custom_hotwords", e.target.value)} id="voice-hotwords" />
              </label>
            )}
          </div>
        </details>

      </AdvancedFold>
      {dirty && error && <div className="voice-hint voice-hint--bad">{error}</div>}
      {/* r99 ②：等待提示选了立即生效，其余改动要点保存 */}
      <p className="voice-muted" id="voice-experience-save-hint">等待提示选了就生效；其余改动点「保存对话体验设置」后生效。</p>
      <SaveBar id="voice-experience-save" target="对话体验设置" dirty={dirty} busy={Boolean(busy)} saving={busy === "local-save-对话体验设置"} blocked={error ? "请先改正上面的错误" : ""} result={result} onSave={() => group.save("对话体验设置")} />
    </VoiceGroup>
  );
}

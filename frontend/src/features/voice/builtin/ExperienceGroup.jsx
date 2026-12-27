import React, { useEffect, useState } from "react";
import { ChevronRight } from "lucide-react";
import { Button, Check, Field, Warn } from "../../../ui/index.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { SaveBar, VoiceGroup } from "../../../ui/VoiceLayout.jsx";
import { AdvancedFold } from "./AdvancedFold.jsx";
import {
  EXPERIENCE_KEYS,
  MAX_CUSTOM_PERSONAS,
  WAIT_CUE_STYLE_OPTIONS,
  newCustomPersonaId,
  normalizeWaitCueStyle,
  parseCustomPersonas,
  personaOptions,
  experienceAccuracyError,
  experienceSettingsError,
  isAsrHotwordsSupported,
  savedNoteText,
  voiceErrorText,
  waitCueStylePatch,
} from "../../../shared/voice/voiceState.js";
import { restartEffect } from "./shared.js";
import { useLocalGroup } from "./useLocalGroup.js";
import "./builtin.css";

/** n59 自建角色：名字 + 人设，最多 6 个；表单里存 JSON 文字。 */
function CustomPersonaEditor({ value, onChange, onRemove }) {
  const roles = parseCustomPersonas(value);
  const commit = (next) => onChange(JSON.stringify(next));
  const edit = (index, key, text) => commit(roles.map((role, i) => (i === index ? { ...role, [key]: text } : role)));
  return (
    <div className="m-vb-stack" id="voice-custom-personas">
      <span className="m-vb-field-label">
        自建角色（可选，最多 {MAX_CUSTOM_PERSONAS} 个；名字最多 12 字，人设最多 300 字；不能写 G-code）
      </span>
      {roles.map((role, index) => (
        <div className="m-vb-persona-row" key={role.id}>
          <Field
            maxLength={12}
            placeholder="角色名，如：老师傅"
            value={role.name}
            onChange={(val) => edit(index, "name", val)}
            aria-label={`自建角色 ${index + 1} 名字`}
          />
          <Field
            type="textarea"
            rows={2}
            maxLength={300}
            placeholder="例如：说话像干了二十年的老师傅，话少，先说结论，偶尔提醒一句安全。"
            value={role.prompt}
            onChange={(val) => edit(index, "prompt", val)}
            aria-label={`自建角色 ${index + 1} 人设`}
          />
          <Button
            size="sm"
            variant="sec"
            onClick={() => {
              commit(roles.filter((_, i) => i !== index));
              onRemove?.(role.id);
            }}
          >
            删除
          </Button>
        </div>
      ))}
      {roles.length < MAX_CUSTOM_PERSONAS && (
        <div>
          <Button
            size="sm"
            variant="sec"
            id="voice-custom-persona-add"
            onClick={() => commit([...roles, { id: newCustomPersonaId(roles), name: "", prompt: "" }])}
          >
            新增角色
          </Button>
        </div>
      )}
    </div>
  );
}

/** 对话体验：首屏只有说话角色和插话，其余收进“更多设置”。 */
export function ExperienceGroup({ builtin }) {
  const group = useLocalGroup(builtin, EXPERIENCE_KEYS, experienceSettingsError);
  const { baseline, draft: form, update, dirty, error, result } = group;
  const busy = builtin.busy;
  const [accuracyOpen, setAccuracyOpen] = useState(false);
  const accuracyFailed = Boolean(dirty && experienceAccuracyError(form));
  useEffect(() => {
    if (accuracyFailed) setAccuracyOpen(true);
  }, [accuracyFailed]);
  const styleLabel = personaOptions(baseline.custom_personas).find((opt) => opt.id === (baseline.persona_style || "workshop"))?.label?.replace(/（.*）$/, "") || "简明工坊助手";
  const corrCount = String(baseline.custom_asr_corrections || "").split(/\r?\n/).filter((w) => w.trim()).length;
  const hotwordsSupported = isAsrHotwordsSupported(form, builtin.status);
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
    waitCueSummary,
    baseline.barge_in_mode === "off" ? "插话关" : "自动（跟随实时）",
    corrCount ? `自定义纠偏 ${corrCount} 条` : "",
  ].filter(Boolean).join(" · ");

  return (
    <VoiceGroup id="experience" title="对话体验" summary={summary} dirty={dirty}>
      <p className="m-vb-muted">停止词整句命中时立即请求急停，不能关闭；设备是否停下仍需确认。</p>
      <div className="m-vb-grid">
        <div className="m-vb-field-group">
          <label htmlFor="voice-persona-style" className="m-vb-field-label">说话角色</label>
          <select
            className="m-vb-select"
            value={form.persona_style || "workshop"}
            onChange={(e) => update("persona_style", e.target.value)}
            id="voice-persona-style"
          >
            {personaOptions(form.custom_personas).map((opt) => (
              <option key={opt.id} value={opt.id}>{opt.label}</option>
            ))}
          </select>
          <small className="m-vb-muted" id="voice-persona-hint">
            {personaOptions(form.custom_personas).find((opt) => opt.id === (form.persona_style || "workshop"))?.hint || ""}
            {" "}只改语气，复述确认与急停对所有角色锁定；声音在“语音合成”里换；也可以对小智说“换成冷面幽默”。
          </small>
        </div>

        <div className="m-vb-field-group">
          <label htmlFor="voice-barge-in-mode" className="m-vb-field-label">自然插话</label>
          <select
            className="m-vb-select"
            value={form.barge_in_mode === "off" ? "off" : "auto"}
            onChange={(e) => update("barge_in_mode", e.target.value)}
            id="voice-barge-in-mode"
          >
            <option value="auto">自动（跟随实时模式）</option>
            <option value="off">关闭</option>
          </select>
          <small className="m-vb-muted" id="voice-barge-in-hint">
            实时拾音模式下自动开启；如回声消除不佳会自打断，可改为关闭
          </small>
        </div>

        {form.barge_in_mode !== "off" && (
          <Field
            id="voice-barge-in-ms"
            type="number"
            label="连续插话时长"
            unit="毫秒"
            hint="300 ~ 600 毫秒"
            min={300}
            max={600}
            step={20}
            value={form.barge_in_ms}
            onChange={(val) => update("barge_in_ms", val)}
          />
        )}
      </div>

      <AdvancedFold
        id="voice-experience-more"
        label="更多设置"
        hint="风险提示、自建角色、背景说明、等待提示、热词与纠偏"
        autoOpen={Boolean(dirty && error) || accuracyFailed}
      >
        <div className="m-vb-grid">
          <Check
            id="voice-persona-risk-notes"
            checked={form.persona_risk_notes === true}
            onChange={(checked) => update("persona_risk_notes", checked)}
            label="给加工建议时附上把握高低和主要风险"
            description="建议时只说把握较大 / 一般 / 不大，不报百分比，点出最主要的风险。"
          />
          <CustomPersonaEditor
            value={form.custom_personas}
            onChange={(next) => update("custom_personas", next)}
            onRemove={(id) => {
              if ((form.persona_style || "workshop") === id) update("persona_style", "workshop");
            }}
          />
          <Field
            id="voice-persona-prompt"
            label="工坊背景说明（可选，最多 300 字）"
            maxLength={300}
            placeholder="例如：工坊主力机是翼宿 5W 蓝光雕刻机，平时主要做木质书签与亚克力铭牌"
            value={form.persona_prompt || ""}
            onChange={(val) => update("persona_prompt", val)}
          />
          <div className="m-vb-field-group">
            <label htmlFor="voice-wait-cue" className="m-vb-field-label"><span>等待提示</span></label>
            <select
              className="m-vb-select"
              value={normalizeWaitCueStyle(form)}
              disabled={Boolean(busy)}
              onChange={(e) => void changeWaitCueStyle(e.target.value)}
              id="voice-wait-cue"
            >
              {WAIT_CUE_STYLE_OPTIONS.map((opt) => (
                <option key={opt.id} value={opt.id}>{opt.label}</option>
              ))}
            </select>
            <small className="m-vb-muted" id="voice-wait-cue-hint">说完约 3 秒还没开口时提示一次</small>
          </div>
        </div>
        <details className="m-vb-fold" id="voice-experience-accuracy" open={accuracyOpen} onToggle={(event) => setAccuracyOpen(event.currentTarget.open)}>
          <summary>
            <ChevronRight size={15} className="m-vb-fold-chev" aria-hidden="true" />
            <span>识别准确度：热词与同音纠偏</span>
          </summary>
          <div className="m-vb-fold-body">
            <Field
              id="voice-asr-corrections"
              type="textarea"
              rows={3}
              label="自己的同音纠偏（每行一条“错词=正词”，最多 64 条）"
              hint="不管识别模型是否支持热词都立即生效；急停等安全词受保护，不会被改写。"
              placeholder={"例如：\n红松木=樟子松\n大鱼一宿=大鱼翼宿"}
              value={form.custom_asr_corrections || ""}
              onChange={(val) => update("custom_asr_corrections", val)}
            />
            <Field
              id="voice-tts-readings"
              type="textarea"
              rows={3}
              label="念错的词改读法（每行一条“原文=读法”，最多 64 条）"
              hint="只改小智念出来的读法，屏幕字幕和对话记录仍显示原文；“急停”不能改。"
              placeholder={"例如：\nG-code=G 代码\nMOSS=摩斯"}
              value={form.custom_tts_readings || ""}
              onChange={(val) => update("custom_tts_readings", val)}
            />
            {hotwordsSupported && (
              <Field
                id="voice-hotwords"
                type="textarea"
                rows={3}
                label="自定义热词（每行一条，最多 64 条）"
                hint="自动合并材料名称和行业词。X-ASR 暂不支持英文热词。"
                value={form.custom_hotwords}
                onChange={(val) => update("custom_hotwords", val)}
              />
            )}
          </div>
        </details>
      </AdvancedFold>

      {dirty && error && <Warn tone="error">{error}</Warn>}
      <p className="m-vb-muted" id="voice-experience-save-hint">等待提示选了就生效；其余改动点「保存对话体验设置」后生效。</p>
      <SaveBar id="voice-experience-save" target="对话体验设置" dirty={dirty} busy={Boolean(busy)} saving={busy === "local-save-对话体验设置"} blocked={error ? "请先改正上面的错误" : ""} result={result} onSave={() => group.save("对话体验设置")} />
    </VoiceGroup>
  );
}

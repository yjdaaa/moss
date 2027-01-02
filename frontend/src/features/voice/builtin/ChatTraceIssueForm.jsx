import React from "react";
import { Button, Chip, Field, PickerSelect } from "../../../ui/index.js";
import {
  TRACE_ISSUE_TYPES,
  inferIssueTypeFromNote,
  traceIssueTypeLabel,
} from "../../../shared/voice/voiceState.js";
import { applyIssueType } from "./useChatLog.js";

/** 对话记录内联“标记问题”表单（写入回归集，类型不预选）。 */
export function ChatTraceIssueForm({ trace, traceKey, issueForm, setIssueForm, saving, onSave, onCancel }) {
  return (
    <div className="m-chat-issue-editor" data-issue-editor={traceKey}>
      <div className="m-chat-issue-types" data-issue-types="true" role="radiogroup" aria-label="问题类型">
        {TRACE_ISSUE_TYPES.map((t) => (
          <Chip
            key={t.key}
            active={issueForm.issueType === t.key}
            aria-pressed={issueForm.issueType === t.key}
            title={t.hint}
            onClick={() => setIssueForm((prev) => applyIssueType(prev, t.key, false))}
          >
            {t.label}
          </Chip>
        ))}
      </div>

      <Field
        maxLength={500}
        placeholder="用一句话说哪里不对（不选类型也行，会按这句话自动归类，例如：小智不出声）"
        value={issueForm.note}
        aria-label="期望说明"
        onChange={(value) => {
          setIssueForm((prev) => {
            if (prev.issueType && !prev.typeAuto) return { ...prev, note: value };
            return applyIssueType({ ...prev, note: value }, inferIssueTypeFromNote(value), true);
          });
        }}
      />

      <p className="m-vb-muted" data-issue-type-hint>
        {issueForm.issueType
          ? issueForm.typeAuto
            ? `已按你的描述自动选了「${traceIssueTypeLabel(issueForm.issueType)}」，不对可以点上面别的类型。`
            : `类型：${traceIssueTypeLabel(issueForm.issueType)}`
          : issueForm.note.trim()
            ? "没对上预设类型，将记为「其他」，标签直接显示你写的这句话。"
            : "选一个问题类型，或直接用一句话写下哪里不对。"}
      </p>

      <div className="m-chat-issue-grid">
        <Field
          maxLength={500}
          placeholder="正确文字（可选，复用真值）"
          value={issueForm.expectedText}
          aria-label="期望正确文字"
          onChange={(val) => setIssueForm((prev) => ({ ...prev, expectedText: val }))}
        />
        <Field
          maxLength={100}
          placeholder="应调用的工具名（可选，如 laser_workflow_tool）"
          value={issueForm.expectedTool}
          aria-label="应调用的工具名"
          onChange={(val) => setIssueForm((prev) => ({ ...prev, expectedTool: val }))}
        />
        <PickerSelect
          ariaLabel="这句是否应该回答"
          title="这句是否应该回答"
          value={issueForm.shouldReply}
          options={[
            { value: "", label: "是否应答：不限制" },
            { value: "true", label: "应该回答" },
            { value: "false", label: "不应回答（忽略）" },
          ]}
          onSelect={(next) => setIssueForm((prev) => ({ ...prev, shouldReply: next, autoShouldReply: false }))}
        />
        <Field
          type="number"
          min={100}
          max={120000}
          step={100}
          placeholder="时延上限 ms（可选，如 3000）"
          value={issueForm.maxLatencyMs}
          aria-label="时延上限毫秒"
          onChange={(val) => setIssueForm((prev) => ({ ...prev, maxLatencyMs: val, autoLatency: false }))}
        />
      </div>

      <div className="m-chat-card-actions">
        <Button
          size="sm"
          variant="pri"
          data-action="save-issue"
          disabled={saving || (!issueForm.issueType && !issueForm.note.trim())}
          onClick={() => void onSave(trace, traceKey)}
        >
          保存并加入回归集
        </Button>
        <Button size="sm" variant="sec" disabled={saving} onClick={onCancel}>
          取消
        </Button>
      </div>
    </div>
  );
}

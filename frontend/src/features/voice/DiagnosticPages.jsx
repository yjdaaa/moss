import React, { useState } from "react";
import { Button, CardBlock, Chip, Disclosure, Group, Row, Switch, Warn } from "../../ui/index.js";
import { useRecordFilters } from "../../shared/voice/useRecordFilters.js";
import { kindLabel, sourceLabel } from "../../shared/job/approvalState.js";
import { serviceActions } from "./builtin/serviceActions.js";
import { useDiagnosticsExport } from "./builtin/useDiagnosticsExport.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import {
  VOICE_EVENT_SOURCES, approvalHistoryStatus, approvalListSummary, approvalOutcomeReason, builtinModeView,
  builtinSetupChecklist, filterVoiceEvents, isBuiltinModelSectionReady, managedCloneLoadNotice,
  voiceDeviceHint, voiceEventDropNotices, voiceEventSourceCounts, voiceEventView, voiceLatencySummaryView,
} from "../../shared/voice/voiceState.js";
import { useVoiceRuntime, useVoiceBuiltin } from "./VoiceRuntimeProvider.jsx";
import { requestVoiceGoto } from "./voiceRoutes.js";
import { useApprovalHistory } from "./useApprovalHistory.js";

function ExportButton() {
  const { exporting, notice, exportBundle } = useDiagnosticsExport();
  return <Row title="诊断包" id="voice-diagnostics-export-result" subtitle={notice || "导出脱敏后的事件和运行状态"}
    trailing={<Button id="voice-diagnostics-export" busy={exporting} onClick={exportBundle}>导出</Button>} />;
}

export function HelpPage({ go }) {
  const builtin = useVoiceBuiltin();
  const { status, busy, act } = builtin;
  if (!status || status.error) return <Button onClick={builtin.refresh}>重新读取</Button>;
  const checklist = builtinSetupChecklist("builtin", status);
  const hint = voiceDeviceHint({ mode: "builtin", checklist });
  const clone = managedCloneLoadNotice(status);
  const latency = voiceLatencySummaryView(status);
  const mode = builtinModeView(status);
  const { stopService } = serviceActions(builtin);
  return <>
    <Group id="voice-builtin-card" note={mode.autostart}>
      <Row title={status.running ? `内置服务运行中 · ${mode.text}模式` : "内置服务未启动"}
        subtitle={status.last_error || mode.hint} trailing={status.running
          ? <Button id="voice-builtin-stop" disabled={Boolean(busy)} onClick={stopService}>停止</Button>
          : <Button id="voice-builtin-start" disabled={Boolean(busy)} onClick={() => act("启动内置服务", () => voiceApi.builtinStart())}>启动</Button>} />
      <Row title="小智连上电脑了吗" value={status.sessions ? `${status.sessions.length} 台在线` : "未知"}
        chevron onClick={() => go("hw")} />
      <Row title="在小智上填地址" chevron onClick={() => go("ota")} />
      <Row title="用 USB 配网" id="voice-builtin-usb-provision" chevron onClick={() => go("usb")} />
    </Group>
    {checklist.visible && <Group id="voice-builtin-checklist" label="接下来可以做">
      {checklist.steps.filter((step) => !step.done).map((step) => <Row key={step.key} id={`voice-setup-step-${step.key}`}
        title={step.label} chevron onClick={() => requestVoiceGoto(step)} />)}
    </Group>}
    {hint && <Warn id="voice-ota-hint">{hint.text}</Warn>}
    {clone && <Warn id="voice-clone-load-status">{clone.text}</Warn>}
    <Group label="模型配置" note="这里只读现有状态。手动试跑会调用模型，可能产生费用。">
      {Object.entries({ asr: "听懂你的话", llm: "想怎么回答", tts: "说出来" }).map(([key, title]) =>
        <Row key={key} title={title} value={isBuiltinModelSectionReady(key, status) ? "已配置" : "待检查"}
          chevron onClick={() => requestVoiceGoto({ group: "builtin-model-" + key })} />)}
      {latency && <Row title={latency.shortText} subtitle={latency.hintText} />}
      <Row title="跑一遍试试" chevron onClick={() => requestVoiceGoto({ tab: "models", target: "voice-builtin-test-chain" })} />
    </Group>
    <Group><Row title="最近发生了什么" chevron onClick={() => go("events")} /><ExportButton /></Group>
  </>;
}

export function OtaPage() {
  const builtin = useVoiceBuiltin();
  const { status } = builtin;
  if (!status || status.error) return <Button onClick={builtin.refresh}>重新读取</Button>;
  const { copyOta } = serviceActions(builtin);
  return <Group note="填在小智配网页面的 OTA 地址里。主地址连不上时，可以试试备用地址。">
    <Row title="地址" subtitle={status.ota_url || "未能获取本机局域网地址"}
      trailing={<Button id="voice-builtin-ota-copy" disabled={!status.ota_url} onClick={() => copyOta()}>复制</Button>} />
    {status.ota_ip_url && status.ota_ip_url !== status.ota_url &&
      <Row title="备用地址" subtitle={status.ota_ip_url}
        trailing={<Button id="voice-builtin-ota-ip-copy" onClick={() => copyOta(status.ota_ip_url, "备用地址")}>复制</Button>} />}
  </Group>;
}

function Events() {
  const status = useVoiceBuiltin((s) => s.status);
  const [params, change] = useRecordFilters();
  const onlyProblems = params.get("problems") === "1";
  const selected = params.get("source");
  const source = Object.hasOwn(VOICE_EVENT_SOURCES, selected) ? selected : "all";
  const [limit, setLimit] = useState(30);
  const events = status?.events || [];
  const counts = voiceEventSourceCounts(events);
  const filtered = filterVoiceEvents(events, onlyProblems, source);
  return <>
    <Group>
      <CardBlock>
        <div className="m-voice-actions" id="voice-events-source-filter">
          {Object.entries({ all: { label: "全部" }, ...VOICE_EVENT_SOURCES }).map(([key, entry]) => <Chip key={key}
            id={`voice-events-source-${key}`} active={key === source} onClick={() => { change("source", key); setLimit(30); }}>
            {entry.label} {counts[key]?.total ?? events.length}{counts[key]?.problems > 0 && " · 问题 " + counts[key].problems}
          </Chip>)}
        </div>
      </CardBlock>
      <Row title="只看错误和警告" trailing={<Switch label="只看错误和警告" id="voice-events-only-problems"
        checked={onlyProblems} onChange={(value) => { change("problems", value ? "1" : ""); setLimit(30); }} />} />
    </Group>
    {[...(status?.warnings || []), ...voiceEventDropNotices(status?.events_dropped)].map((text) => <Warn key={text}>{text}</Warn>)}
    <Group id="voice-builtin-events">
      {!filtered.length && <Row title={onlyProblems ? "没有错误或警告" : "暂无事件"} id="voice-events-empty" />}
      {filtered.slice(0, limit).map(voiceEventView).map((item) => <div key={item.key} className="m-voice-event" data-level={item.level} data-category={item.category} data-source={item.source}>
        <Row title={<><span className="m-voice-event-source">{item.sourceLabel}</span> · {item.text}</>}
          subtitle={[item.level !== "info" && item.levelText, item.category !== "general" && item.categoryLabel, item.cause, item.hint && "怎么办：" + item.hint].filter(Boolean).join(" · ")}
          value={item.time} />
        {item.detail && <Disclosure title="技术细节"><CardBlock><pre className="m-log">{item.detail}</pre></CardBlock></Disclosure>}
      </div>)}
      {filtered.length > limit && <Row className="m-voice-action-row" id="voice-events-show-more" title={`再看一些（还剩 ${filtered.length - limit} 条）`} onClick={() => setLimit(limit + 50)} />}
      <ExportButton />
    </Group>
  </>;
}

export function EventsPage({ approvalCount }) {
  const { mode } = useVoiceRuntime();
  const { approvals, approvalsMeta: meta } = useApprovalHistory(true, approvalCount);
  const approvalNote = approvals.length > 0 ? approvalListSummary(approvals.length, meta.limit, meta.error) : null;
  return <>
    <Group label="审批记录" id="voice-approvals-card" note={approvalNote}>
      {meta.error && <Warn id="voice-approvals-error">审批记录读取失败，{meta.error}{approvals.length ? "。下面是上次读到的记录。" : ""}</Warn>}
      {!meta.error && !approvals.length && <Row title="暂无审批记录" />}
      {approvals.map((record) => <Row key={record.approval_id} className="m-voice-approval-row" title={kindLabel(record.kind) + " · " + (record.summary || "—")}
        subtitle={[record.created_at && new Date(record.created_at * 1000).toLocaleString(), sourceLabel(record.source, record.session_id), approvalOutcomeReason(record) && "原因：" + approvalOutcomeReason(record)].filter(Boolean).join(" · ")}
        value={approvalHistoryStatus(record).text} />)}
    </Group>
    {mode === "builtin" && <Events />}
  </>;
}

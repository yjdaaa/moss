import React from "react";
import { Disclosure, Group, Row, Switch, Warn } from "../../ui/index.js";
import VoiceContextCard, { useVoiceContext } from "./VoiceContextCard.jsx";
import VoiceSpeakerCard from "./VoiceSpeakerCard.jsx";
import VoiceHomeCard from "./VoiceHomeCard.jsx";
import { LiveDebugTraces, useChatLog } from "./builtin/LiveDebugTraces.jsx";
import { CHAT_LOG_RETENTION_OPTIONS, chatLogStatsDetail, chatLogStatsText } from "../../voiceState/chatLogHistory.js";
import { useVoiceBuiltin, useVoiceRuntime } from "./VoiceRuntimeProvider.jsx";

export function HistorySettings({ builtin, go, exportFilter }) {
  const log = useChatLog({ builtin });
  const [filter, setFilter] = React.useState(exportFilter || "");
  const busy = log.saving || log.exporting || !builtin.status || Boolean(builtin.status.error || builtin.busy);
  const empty = (log.stats?.count ?? log.items.length) === 0;
  return <section id="voice-history-settings" className="m-group">
    <Group label="对话记录" note="文字与录音只存在这台电脑上。关闭保存不会删除已有记录。">
      <Row title="保存对话记录" trailing={<Switch id="voice-debug-trace-switch" label="保存对话记录" checked={log.enabled}
        disabled={busy} onChange={log.toggleDebug} />} />
      <Row title="保存完整过程和原始录音" subtitle="排查问题时用" trailing={<Switch id="voice-process-trace-switch" label="保存完整过程和原始录音"
        checked={log.processTraceEnabled} disabled={busy} onChange={log.toggleProcessTrace} />} />
      <Row title="保留多久" trailing={<select className="m-chat-select" id="voice-chat-log-retention"
        aria-label="对话记录与录音保留时长" value={log.retentionDays} disabled={busy}
        onChange={(e) => void log.changeRetention(e.target.value)}>
        {CHAT_LOG_RETENTION_OPTIONS.map(({ days, label }) => <option key={days} value={days}>{label}</option>)}
      </select>} />
      <Row title="查看对话记录" subtitle={log.stats && <span id="voice-chat-log-stats">{chatLogStatsText(log.stats)}{log.stats.count > 0 && `。${chatLogStatsDetail(log.stats)}`}</span>} chevron onClick={() => go("chat")} />
      <Disclosure title="导出和清空">
        {filter && <Row title="仅导出当前搜索结果" subtitle={filter} trailing={<button type="button" onClick={() => setFilter("")}>取消筛选</button>} />}
        <Row id="voice-chat-log-export-json" title="导出 JSON" disabled={busy || empty} onClick={() => log.exportHistory("json", { filter })} />
        <Row id="voice-chat-log-export-md" title="导出 Markdown" disabled={busy || empty} onClick={() => log.exportHistory("markdown", { filter })} />
        {(!log.stats || log.stats.trace?.bytes > 0) && <Row id="voice-trace-clear" title="清空完整过程和录音" disabled={busy} danger onClick={log.clearProcessTrace} />}
        <Row id="voice-debug-trace-clear" title="清空全部对话记录" disabled={busy} danger onClick={log.clearDebug} />
      </Disclosure>
    </Group>
    {log.lowDisk && <Warn id="voice-trace-low-disk">磁盘剩余不足 5 GB，已暂停保存录音。文字记录照常保存。</Warn>}
    {log.feedback && <p role="status">{log.feedback}</p>}
  </section>;
}

export function PrivacyPage({ go }) {
  const { exportFilter } = useVoiceRuntime();
  const builtin = useVoiceBuiltin();
  const memory = useVoiceContext({ status: builtin.status });
  return <>
    <Group note="记忆和声纹都不能用来授权设备操作。">
      <Row title="记住我的习惯" subtitle={memory.retrievalOnly ? "只读取已保存的记忆" : memory.extractionOnly ? "只提取，不读取" : null}
        trailing={<Switch id="context-memory-switch" label="记住我的习惯" checked={memory.memoryEnabled}
          disabled={memory.busy || !memory.status} onChange={memory.toggleMaster} />} />
      <Row title="记住了什么" value={memory.status && memory.rows.length + " 条"} chevron onClick={() => go("priv/memory")} />
      <Row title="分清是谁在说话" subtitle="管理声纹和按人记忆" chevron onClick={() => go("who")} />
    </Group>
    {memory.error && <Warn tone="error">{memory.error}</Warn>}
    <HistorySettings exportFilter={exportFilter} builtin={builtin} go={go} />
  </>;
}

export function ChatPage({ go }) {
  const { setExportFilter } = useVoiceRuntime();
  const onHistorySettings = (query) => {
    setExportFilter(query);
    go("priv");
  };
  const builtin = useVoiceBuiltin();
  return <div className="m-voice-embedded"><LiveDebugTraces onSettings={onHistorySettings} builtin={builtin} /></div>;
}

export function MemoryPage() {
  const status = useVoiceBuiltin((s) => s.status);
  return <div className="m-voice-embedded"><VoiceContextCard status={status} /></div>;
}

export function SpeakerPage() {
  return <div className="m-voice-embedded"><VoiceSpeakerCard /></div>;
}

export function HomeAssistantPage({ section, go }) {
  return <div className="m-voice-embedded"><VoiceHomeCard section={section} go={go} /></div>;
}

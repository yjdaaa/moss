import React from "react";
import { Disclosure, Group, Row, Switch, Warn } from "../../ui/index.js";
import VoiceContextCard, { useVoiceContext } from "../../components/VoiceContextCard.jsx";
import VoiceSpeakerCard from "../../components/VoiceSpeakerCard.jsx";
import VoiceHomeCard from "../../components/VoiceHomeCard.jsx";
import { LiveDebugTraces, useChatLog } from "../../components/voice-builtin/LiveDebugTraces.jsx";
import { CHAT_LOG_RETENTION_OPTIONS, retentionLabel, chatLogStatsText } from "../../voiceState/chatLogHistory.js";
import { useVoiceBuiltin } from "./VoiceRuntimeProvider.jsx";

function HistorySettings({ builtin, go }) {
  const log = useChatLog({ builtin });
  const busy = log.saving || log.exporting || !builtin.status || Boolean(builtin.status.error || builtin.busy);
  const empty = (log.stats?.count ?? log.items.length) === 0;
  return <>
    <Group label="对话记录" note="文字与录音只存在这台电脑上。关闭保存不会删除已有记录。">
      <Row title="保存对话记录" trailing={<Switch label="保存对话记录" checked={log.enabled}
        disabled={busy} onChange={log.toggleDebug} />} />
      <Row title="保存完整过程和原始录音" subtitle="排查问题时用" trailing={<Switch label="保存完整过程和原始录音"
        checked={log.processTraceEnabled} disabled={busy} onChange={log.toggleProcessTrace} />} />
      <Disclosure title="保留多久" summary={retentionLabel(log.retentionDays)}>
        {CHAT_LOG_RETENTION_OPTIONS.map(({ days, label }) => <Row key={days} title={label} disabled={busy}
          selected={days === log.retentionDays} onClick={() => log.changeRetention(String(days))} />)}
      </Disclosure>
      <Row title="查看对话记录" subtitle={log.stats && chatLogStatsText(log.stats)} chevron onClick={() => go("chat")} />
      <Disclosure title="导出和清空">
        <Row title="导出 JSON" disabled={busy || empty} onClick={() => log.exportHistory("json")} />
        <Row title="导出 Markdown" disabled={busy || empty} onClick={() => log.exportHistory("markdown")} />
        <Row title="清空完整过程和录音" disabled={busy} danger onClick={log.clearProcessTrace} />
        <Row title="清空全部对话记录" disabled={busy} danger onClick={log.clearDebug} />
      </Disclosure>
    </Group>
    {log.lowDisk && <Warn>磁盘剩余不足 5 GB，已暂停保存录音。文字记录照常保存。</Warn>}
    {log.feedback && <p role="status">{log.feedback}</p>}
  </>;
}

export function PrivacyPage({ go }) {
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
    <HistorySettings builtin={builtin} go={go} />
  </>;
}

export function ChatPage() {
  const builtin = useVoiceBuiltin();
  return <div className="m-voice-embedded"><LiveDebugTraces builtin={builtin} /></div>;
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

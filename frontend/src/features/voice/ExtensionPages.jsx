import React from "react";
import { RefreshCw } from "lucide-react";
import { Button, CardBlock, Field, Group, Row, Switch, Warn } from "../../ui/index.js";
import { useMusic } from "./VoiceMusicCard.jsx";
import { useKnowledge } from "./VoiceKnowledgeCard.jsx";
import VoicePluginsCard from "./VoicePluginsCard.jsx";
import VoiceAgentCard from "./VoiceAgentCard.jsx";
import { VoiceMcpCard } from "./VoiceMcpCard.jsx";
import { useVoiceRuntime, useVoiceBuiltin } from "./VoiceRuntimeProvider.jsx";
import { useVoiceLeaveGuard } from "../../shared/voice/voiceLeave.js";

export function MusicPage() {
  const { saved, config, warning, loadError, result, loaded, busy, dirty, changeDirectory, pick, save } = useMusic(true);
  useVoiceLeaveGuard(dirty && "手动填写的目录还没保存。");
  return <Group aria-label="本地音乐" note="选好文件夹就会保存，只索引这个目录。清空目录可以关闭本机音乐。">
    <Row title="音乐文件夹" subtitle={loaded ? saved.directory || "还没选" : "正在读取…"}
      trailing={<Button disabled={!loaded || busy} onClick={pick}>选文件夹</Button>} />
    {saved.enabled && <Row danger title="关闭本机音乐" disabled={busy} onClick={() => save({ directory: "", enabled: false })} />}
    <CardBlock className="m-voice-card-form">
      <Field label="手动填写目录" id="voice-music-dir" value={config.directory} onChange={changeDirectory} disabled={!loaded || busy} />
      <div><Button size="sm" variant="pri" disabled={!dirty || busy} onClick={() => save()}>保存目录</Button></div>
      {warning && <Warn>{warning}</Warn>}
      {loadError && <Warn tone="error">{loadError}</Warn>}
      {result && <p role={result.ok ? "status" : "alert"}>{result.text}</p>}
    </CardBlock>
  </Group>;
}

export function DocsPage() {
  const { roots, loaded, busyId, picking, loadError, result, pickFolder, toggleRoot, reindexRoot, removeRoot } = useKnowledge();
  const busy = picking || Boolean(busyId);
  return <>
    <Group note="只为你选的文件夹建立本机索引。使用云端模型时，检索到的相关文字可能随对话发给它。">
      <Row title="添加文件夹" subtitle="能读 txt、md、csv" trailing={<Button id="voice-knowledge-add" onClick={pickFolder}
        disabled={!loaded || busy}>选文件夹</Button>} />
    </Group>
    {loadError && <Warn tone="error">{loadError}</Warn>}
    {result && <p role={result.ok ? "status" : "alert"}>{result.text}</p>}
    {roots.map((root) => <Group key={root.id} id={`voice-kb-${root.id}`}>
      <Row title={root.label} subtitle={[`${root.files ?? 0} 个文件，${root.directories ?? 0} 个目录`,
        root.indexed_at && new Date(root.indexed_at * 1000).toLocaleString()].filter(Boolean).join(" · ")}
        trailing={<Switch label={`对话时启用 ${root.label}`} checked={root.enabled !== false} disabled={busy} onChange={(on) => toggleRoot(root, on)} />} />
      <Row className="m-voice-action-row" leading={<RefreshCw size={16} className="m-voice-action-ic" aria-hidden="true" />}
        title="更新索引" disabled={busy} onClick={() => reindexRoot(root)} />
      <Row title="移除" danger disabled={busy} onClick={() => removeRoot(root)} />
    </Group>)}
  </>;
}

export function WebPage() {
  const status = useVoiceBuiltin((s) => s.status);
  return <Group note="查询内容会发给对应的服务，可能产生费用。">
    <VoicePluginsCard status={status} />
  </Group>;
}

export function DeveloperPage() {
  const { status, toggleStrict, mode } = useVoiceRuntime();
  return <>
    <p className="m-page-sub">第三方扩展与本机代理（由 MOSS 内置服务调用）</p>
    {mode !== "builtin" && <Warn>第三方 MCP 工具与本机 Agent 仅在“MOSS 内置服务”下对语音开放。</Warn>}
    <div className="m-voice-embedded">
      <VoiceMcpCard defaultOpen={false} active />
      <VoiceAgentCard active strictEnabled={status.strict?.enabled} onEnableStrict={toggleStrict} />
    </div>
  </>;
}

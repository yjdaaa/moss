import React, { useState } from "react";
import { CircleHelp, FolderOpen, Globe, Hammer, House, Music, Play, Plus, ScrollText, Volume2, Wrench } from "lucide-react";
import { MossEye } from "../../ui/MossEye.jsx";
import { BuiltinModelGroups, BuiltinJevModelGroup, ExperienceGroup, LocalModelsGroup, ManagedCloneGroup } from "./VoiceBuiltinCard.jsx";
import VoiceVisionCard from "./VoiceVisionCard.jsx";
import { JevSettingsSection } from "../../shared/ai/components/JevSettingsSection.jsx";
import { Button, Disclosure, Group, Row, SplitPaneHeader, Switch, Tile } from "../../ui/index.js";
import { builtinDeviceView, builtinSetupChecklist, dismissVoiceHint, managedCloneLoadNotice, mossEyeTwinView, readDismissedVoiceHints, voiceDeviceHint, voiceTopbarTodo } from "../../shared/voice/voiceState.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { useVoiceBuiltin, useVoiceRuntime } from "./VoiceRuntimeProvider.jsx";
import { requestVoiceGoto } from "./voiceRoutes.js";
import { VolumeControl } from "./HardwarePages.jsx";

function useLiveSummaryData(mcpStatus, approvalCount) {
  const { mode, status } = useVoiceRuntime();
  const builtin = useVoiceBuiltin();
  const data = builtin.status;
  const eye = mossEyeTwinView({ mode, status, mcpStatus, approvalCount, builtinStatus: data, builtinError: data?.error || "" });
  const [dismissed, setDismissed] = useState(readDismissedVoiceHints);
  const hint = mode === "official" && voiceDeviceHint({ mode, dismissed });
  const todo = mode === "builtin" && data && !data.error && voiceTopbarTodo({
    checklist: builtinSetupChecklist(mode, data), cloneNotice: managedCloneLoadNotice(data),
  });
  const online = mode === "builtin" ? data?.sessions : null;
  const device = online?.length === 1 ? data?.devices?.find((d) => d.device_id === online[0].device_id) : null;
  const title = device ? builtinDeviceView(device).title : mode === "official" ? "小智官方" : "MOSS 小智";
  return { mode, status, builtin, eye, dismissed, setDismissed, hint, todo, online, device, title };
}

function LiveSummaryRows({ summary, go, showTestButton = true }) {
  const { mode, builtin, eye, dismissed, setDismissed, hint, todo, online, device, title } = summary;
  return <>
    <Row id="voice-live-summary" leading={<MossEye state={eye.visualState} level={eye.level} size="lg" />} leadSize="lg"
      title={title}
      subtitle={eye.headline}
      trailing={showTestButton && mode === "builtin" && <Button size="sm" onClick={() => requestVoiceGoto({ tab: "models", target: "voice-builtin-test-chain" })}>试一句</Button>} />
    <Disclosure title="连接详情" summary={eye.sourceBadge}>
      {eye.metrics.map(({ label, value }) => <Row key={label} data-metric={label} title={label} value={value} />)}
      {eye.subline && <Row title={eye.subline} />}
    </Disclosure>
    {hint && <Row id="voice-ota-hint" title="官方接入说明" subtitle={hint.text}
      trailing={<Button id="voice-ota-hint-close" onClick={() => setDismissed(dismissVoiceHint(dismissed, hint.dismissKey))}>知道了</Button>} />}
    {todo && <Row id="voice-topbar-todo" title={todo.text} subtitle={todo.title.replace("「服务」页", "查一查")} chevron onClick={() => go("help")} />}
    {device && <VolumeControl device={device} builtin={builtin} />}
    {online?.length > 1 && <Row title="音量" value="选择一台小智" chevron onClick={() => go("hw")} />}
  </>;
}

function InterruptSwitch() {
  const current = useVoiceBuiltin((state) => state.status?.local?.settings?.barge_in_mode);
  const busy = useVoiceBuiltin((state) => state.busy);
  const act = useVoiceBuiltin((state) => state.act);
  return <Row title="说话时可以打断它" value={!current ? "未知" : null}
    trailing={<Switch label="说话时可以打断它" checked={Boolean(current && current !== "off")}
      disabled={!current || Boolean(busy)} onChange={(on) => act("设置插话", () => voiceApi.localSave({ barge_in_mode: on ? "auto" : "off" }))} />} />;
}

export function VoiceHome({ go, embedded = false, mcpStatus, approvalCount }) {
  const summary = useLiveSummaryData(mcpStatus, approvalCount);
  const { mode, status, eye, title } = summary;
  const count = useVoiceBuiltin((state) => state.status?.devices?.length);
  const builtin = mode === "builtin";

  if (embedded) {
    return (
      <>
        <SplitPaneHeader
          title="小智"
          subtitle={[title, eye.headline].filter(Boolean).join(" · ")}
          actions={
            builtin ? (
              <Button
                size="sm"
                variant="sec"
                icon={<Play aria-hidden="true" />}
                onClick={() => requestVoiceGoto({ tab: "models", target: "voice-builtin-test-chain" })}
              >
                试一句
              </Button>
            ) : null
          }
        />

        <div className="m-split-cols2">
          {builtin ? (
            <Group label="说话">
              <Row title="声音" chevron onClick={() => requestVoiceGoto({ group: "local-models", target: "voice-local-group-tts" })} />
              <Row title="性格" chevron onClick={() => requestVoiceGoto({ group: "experience" })} />
              <Row title="唤醒词" chevron onClick={() => go("wake")} />
              <InterruptSwitch />
            </Group>
          ) : null}

          <Group label="这台小智" id="voice-mode-card">
            <LiveSummaryRows summary={summary} go={go} showTestButton={false} />
            <Row title="由谁来回答" subtitle="用自己电脑上的 MOSS，或小智官方" value={builtin ? "MOSS" : "小智官方"}
              id="voice-mode-toggle" chevron onClick={() => go("mode")} />
            {builtin ? (
              <Row title="用什么模型" subtitle="听、想、说各用哪个" chevron onClick={() => go("model")} />
            ) : null}
          </Group>

          {!builtin ? (
            <Group label="官方链路">
              <Row title="官方接入点" chevron onClick={() => go("mode/off")} />
              <Row title="加工反馈模型" chevron onClick={() => go("model/more")} />
            </Group>
          ) : null}
        </div>

        <div className="m-split-cards">
          <button type="button" className="m-split-card-btn" onClick={() => go("tools")}>
            <span className="m-split-card-ic" aria-hidden="true"><Hammer /></span>
            <b className="m-split-card-title">刻东西、查材料、看图</b>
            <span className="m-split-card-sub">
              {status.strict?.enabled ? "严格模式已开，开刻和移动都要你批准" : "工具开关与严格模式"}
            </span>
          </button>

          {builtin ? (
            <>
              <button type="button" className="m-split-card-btn" onClick={() => go("more")}>
                <span className="m-split-card-ic" aria-hidden="true"><Music /></span>
                <b className="m-split-card-title">音乐、资料、联网、家居</b>
                <span className="m-split-card-sub">按需打开</span>
              </button>
              <button type="button" className="m-split-card-btn" onClick={() => go("hw")}>
                <span className="m-split-card-ic" aria-hidden="true"><Plus /></span>
                <b className="m-split-card-title">小智硬件</b>
                <span className="m-split-card-sub">连接新的、屏幕、固件</span>
                {count != null ? <span className="m-split-card-val">{count} 台</span> : null}
              </button>
            </>
          ) : (
            <>
              <button type="button" className="m-split-card-btn" onClick={() => go("events")}>
                <span className="m-split-card-ic" aria-hidden="true"><ScrollText /></span>
                <b className="m-split-card-title">最近发生了什么</b>
                <span className="m-split-card-sub">审批记录</span>
              </button>
              <button type="button" className="m-split-card-btn" onClick={() => go("adv")}>
                <span className="m-split-card-ic" aria-hidden="true"><Wrench /></span>
                <b className="m-split-card-title">高级</b>
                <span className="m-split-card-sub">端口、外部工具与本机代理</span>
              </button>
            </>
          )}
        </div>

        {builtin ? (
          <Group className="m-voice-more-group">
            <Row title="记忆和隐私" chevron onClick={() => go("priv")} />
            <Row title="没反应？查一查" subtitle="一项项帮你看哪里断了" tile={<Tile icon={<CircleHelp />} tone="gray" />} chevron onClick={() => go("help")} />
            <Row title="最近发生了什么" subtitle="服务事件和审批记录" chevron onClick={() => go("events")} />
            <Row title="高级" chevron onClick={() => go("adv")} />
          </Group>
        ) : null}
      </>
    );
  }

  return <>
    <Group id="voice-mode-card">
      <LiveSummaryRows summary={summary} go={go} />
      <Row title="由谁来回答" subtitle="用自己电脑上的 MOSS，或小智官方" value={builtin ? "MOSS" : "小智官方"}
        id="voice-mode-toggle" chevron onClick={() => go("mode")} />
    </Group>
    {builtin && <Group label="说话">
      <Row title="声音" chevron onClick={() => requestVoiceGoto({ group: "local-models", target: "voice-local-group-tts" })} />
      <Row title="性格" chevron onClick={() => requestVoiceGoto({ group: "experience" })} />
      <Row title="唤醒词" chevron onClick={() => go("wake")} />
      <InterruptSwitch />
    </Group>}
    <Group label="能做的事">
      <Row title="刻东西、查材料、看图" subtitle={status.strict?.enabled ? "严格模式已开，开刻和移动都要你批准" : "工具开关与严格模式"}
        chevron onClick={() => go("tools")} />
      {builtin && <Row title="音乐、资料、联网、家居" chevron onClick={() => go("more")} />}
    </Group>
    <Group>
      {builtin ? <>
        <Row title="用什么模型" subtitle="听、想、说各用哪个" chevron onClick={() => go("model")} />
        <Row title="记忆和隐私" chevron onClick={() => go("priv")} />
        <Row title="小智硬件" subtitle="连接新的、屏幕、固件" value={count != null && `${count} 台`} chevron onClick={() => go("hw")} />
      </> : <>
        <Row title="官方接入点" chevron onClick={() => go("mode/off")} />
        <Row title="加工反馈模型" chevron onClick={() => go("model/more")} />
      </>}
    </Group>
    <Group>
      {builtin && <Row title="没反应？查一查" subtitle="一项项帮你看哪里断了" tile={<Tile icon={<CircleHelp />} tone="gray" />} chevron onClick={() => go("help")} />}
      <Row title="最近发生了什么" subtitle={builtin ? "服务事件和审批记录" : "审批记录"} chevron onClick={() => go("events")} />
      <Row title="高级" chevron onClick={() => go("adv")} />
    </Group>
  </>;
}

export function MorePage({ go }) {
  return <Group>
    <Row title="本机音乐" subtitle="选一个文件夹就能点歌" tile={<Tile icon={<Volume2 />} tone="gray" />} chevron onClick={() => go("music")} />
    <Row title="我的资料" subtitle="让它读你文件夹里的文字" tile={<Tile icon={<FolderOpen />} tone="gray" />} chevron onClick={() => go("docs")} />
    <Row title="联网查东西" tile={<Tile icon={<Globe />} tone="gray" />} chevron onClick={() => go("web")} />
    <Row title="控制家里的设备" tile={<Tile icon={<House />} tone="gray" />} chevron onClick={() => go("home")} />
  </Group>;
}

export function ModelPage({ onNavigate, embedded = false }) {
  const { mode } = useVoiceRuntime();
  const builtin = useVoiceBuiltin();
  const data = builtin.status;
  return <div className="m-voice-models">
    <div className={embedded ? "m-voice-models-inner is-embedded" : "m-voice-models-inner"}>
      {mode === "official" ? <JevSettingsSection frame="voice" builtin={builtin} /> :
        <div className="m-voice-stack" id="voice-builtin-models-panel">
          <BuiltinModelGroups builtin={builtin} />
          <VoiceVisionCard status={data} onStatus={builtin.setStatus} onNavigate={onNavigate} />
          <BuiltinJevModelGroup builtin={builtin} />
          {data && !data.error && <>
            <h3 className="m-glabel m-vm-group-h">本地模型与声音克隆（断网 / 本机推理）</h3>
            <LocalModelsGroup builtin={builtin} />
            <ManagedCloneGroup builtin={builtin} />
            <ExperienceGroup builtin={builtin} />
          </>}
        </div>}
    </div>
  </div>;
}

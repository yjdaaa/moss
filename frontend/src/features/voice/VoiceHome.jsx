import React, { useState } from "react";
import { CircleHelp, FolderOpen, Globe, House, Volume2 } from "lucide-react";
import { MossEye } from "../../components/MossEye.jsx";
import { BuiltinModelGroups, BuiltinJevModelGroup, ExperienceGroup, LocalModelsGroup, ManagedCloneGroup } from "../../components/VoiceBuiltinCard.jsx";
import VoiceVisionCard from "../../components/VoiceVisionCard.jsx";
import { JevSettingsSection } from "../../components/JevSettingsSection.jsx";
import { Button, Disclosure, Group, Row, Switch, Tile } from "../../ui/index.js";
import { builtinDeviceView, builtinSetupChecklist, dismissVoiceHint, managedCloneLoadNotice, mossEyeTwinView, readDismissedVoiceHints, voiceDeviceHint, voiceTopbarTodo } from "../../shared/voice/voiceState.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { useVoiceBuiltin, useVoiceRuntime } from "./VoiceRuntimeProvider.jsx";
import { requestVoiceGoto } from "./voiceRoutes.js";
import { VolumeControl } from "./HardwarePages.jsx";

function LiveSummary({ mcpStatus, approvalCount, go }) {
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
  return <>
    <Row id="voice-live-summary" leading={<MossEye state={eye.visualState} level={eye.level} size="lg" />} leadSize="lg"
      title={device ? builtinDeviceView(device).title : mode === "official" ? "小智官方" : "MOSS 小智"}
      subtitle={eye.headline}
      trailing={mode === "builtin" && <Button size="sm" onClick={() => requestVoiceGoto({ tab: "models", target: "voice-builtin-test-chain" })}>试一句</Button>} />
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

export function VoiceHome({ go, ...props }) {
  const { mode, status } = useVoiceRuntime();
  const count = useVoiceBuiltin((state) => state.status?.devices?.length);
  const builtin = mode === "builtin";
  return <>
    <Group id="voice-mode-card">
      <LiveSummary {...props} go={go} />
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
      {builtin && <Row title="没反应？查一查" subtitle="一项项帮你看哪里断了" tile={<Tile icon={<CircleHelp />} tone="orange" />} chevron onClick={() => go("help")} />}
      <Row title="最近发生了什么" subtitle={builtin ? "服务事件和审批记录" : "审批记录"} chevron onClick={() => go("events")} />
      <Row title="高级" chevron onClick={() => go("adv")} />
    </Group>
  </>;
}

export function MorePage({ go }) {
  return <Group>
    <Row title="本机音乐" subtitle="选一个文件夹就能点歌" tile={<Tile icon={<Volume2 />} tone="indigo" />} chevron onClick={() => go("music")} />
    <Row title="我的资料" subtitle="让它读你文件夹里的文字" tile={<Tile icon={<FolderOpen />} tone="orange" />} chevron onClick={() => go("docs")} />
    <Row title="联网查东西" tile={<Tile icon={<Globe />} tone="blue" />} chevron onClick={() => go("web")} />
    <Row title="控制家里的设备" tile={<Tile icon={<House />} tone="green" />} chevron onClick={() => go("home")} />
  </Group>;
}

export function ModelPage({ onNavigate }) {
  const { mode } = useVoiceRuntime();
  const builtin = useVoiceBuiltin();
  const data = builtin.status;
  return <div className="m-legacy">
    <div className="ob-page voice-page">
      {mode === "official" ? <JevSettingsSection frame="voice" builtin={builtin} /> :
        <div className="voice-stack" id="voice-builtin-models-panel">
          <BuiltinModelGroups builtin={builtin} />
          <VoiceVisionCard status={data} onStatus={builtin.setStatus} onNavigate={onNavigate} />
          <BuiltinJevModelGroup builtin={builtin} />
          {data && !data.error && <>
            <h3 className="voice-section-h">本地模型与声音克隆（断网 / 本机推理）</h3>
            <LocalModelsGroup builtin={builtin} />
            <ManagedCloneGroup builtin={builtin} />
            <ExperienceGroup builtin={builtin} />
          </>}
        </div>}
    </div>
  </div>;
}

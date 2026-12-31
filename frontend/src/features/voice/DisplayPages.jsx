import React from "react";
import { RefreshCw, RotateCcw, Send, Upload } from "lucide-react";
import { Button, CardBlock, Disclosure, Field, Group, Range, Row, Switch, Warn } from "../../ui/index.js";
import { useWakeWord } from "./VoiceWakeWordCard.jsx";
import { useScreenPackPush, useScreenStyle } from "./builtin/BuiltinScreenPreview.jsx";
import { FIRMWARE_OFFERED_TEXT, offerFirmwareToDevice } from "./builtin/devicePush.js";
import { useFirmware } from "./VoiceFirmwareCard.jsx";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import {
  applyWakeText, builtinDeviceView, firmwareDeliveryView, GOGGLE_BOT_POSES, normalizeWakeCommand,
  SCREEN_CARD_STYLE_OPTIONS, screenPackDeviceView, WAKE_WORD_PRESETS,
} from "../../shared/voice/voiceState.js";
import { useVoiceBuiltin } from "./VoiceRuntimeProvider.jsx";
import { useVoiceLeaveGuard } from "../../shared/voice/voiceLeave.js";

export function WakePage({ deviceId, go }) {
  const { draft, setDraft, saved, error, message, busy, withScreen, toPinyin, dirty, draftError,
    apply, restoreDefault, importBase, clearBase, devices, base, advOpen, setAdvOpen } = useWakeWord(deviceId);
  const targets = devices.filter((d) => !deviceId || d.device_id === deviceId);
  const pushable = targets.filter((d) => d.supported);
  const suggested = draft && toPinyin?.(draft.text);
  useVoiceLeaveGuard(busy && "正在处理唤醒词，请等操作结束。", true);
  return <>
    {error && <Warn tone="error">{error}</Warn>}
    {message && <p role="status">{message}</p>}
    <Group label={saved && "电脑上保存的唤醒词 · " + saved.text} note="保存会更新这台电脑上的预设。推送前会逐台询问，小智将重启，请勿断电。">
      {WAKE_WORD_PRESETS.map((preset) => <Row key={preset.command} title={preset.text} selected={normalizeWakeCommand(draft?.command) === preset.command}
        disabled={!draft || busy} onClick={() => setDraft({ ...draft, ...preset })} />)}
      {draft && <Disclosure id="voice-wakeword-advanced" title="自己写一个与灵敏度" open={advOpen} onOpenChange={setAdvOpen}>
        <CardBlock className="m-voice-card-form">
          <Field id="voice-wakeword-text" label="显示文字" value={draft.text} disabled={busy}
            onChange={(text) => setDraft(applyWakeText(draft, text, toPinyin))} />
          <Field id="voice-wakeword-command" label="拼音（建议 3 到 6 个音节）" value={draft.command} disabled={busy}
            onChange={(command) => setDraft({ ...draft, command })} />
          {suggested && suggested !== normalizeWakeCommand(draft.command) && <div><Button size="sm" variant="sec" id="voice-wakeword-regenerate" disabled={busy} onClick={() => setDraft({ ...draft, command: suggested })}>重新生成拼音</Button></div>}
        </CardBlock>
        <CardBlock><Range id="voice-wakeword-threshold" label="灵敏度阈值" min={0.05} max={0.95} step={0.01} disabled={busy}
        value={draft.threshold} valueText={Number(draft.threshold).toFixed(2)} onChange={(threshold) => setDraft({ ...draft, threshold })} />
        <p className="m-gnote">数值越小越容易叫醒。默认 0.20，误唤醒多就调高一点。</p></CardBlock>
      </Disclosure>}
    </Group>
    {draftError && <Warn>{draftError}</Warn>}
    <Group label={pushable.length ? "推送给 " + pushable.map((d) => d.name || d.device_id).join("、") : "没有可以推送的在线设备"}>
      {targets.map((d) => <Row key={d.device_id} title={d.name || d.device_id}
        subtitle={d.supported ? screenPackDeviceView(d).text : d.tools_loading ? "正在读取设备能力…" : "固件不支持在线更新资源包"} />)}
      <CardBlock>
        <Button variant="pri" icon={<Send aria-hidden="true" />} id="voice-wakeword-apply"
          disabled={busy || !draft || Boolean(draftError) || (!dirty && !pushable.length)} onClick={apply}>
          {pushable.length ? dirty ? "保存并推送到小智" : "推送到小智" : "只保存"}
        </Button>
      </CardBlock>
      <Row className="m-voice-action-row" leading={<RotateCcw size={16} className="m-voice-action-ic" aria-hidden="true" />}
        title="恢复“你好小智”" subtitle="只恢复设备上的官方唤醒词" id="voice-wakeword-restore" disabled={busy || !pushable.length} onClick={restoreDefault} />
      <Row title="屏幕画风" value={withScreen ? "同时刷入" : "不刷入"} chevron onClick={() => go("face", deviceId)} />
    </Group>
    <Group label="基础资源包">
      <Row className="m-voice-action-row" leading={<Upload size={16} className="m-voice-action-ic" aria-hidden="true" />}
        title={base ? "更换资源包" : "导入资源包"} disabled={busy} onClick={importBase}
        subtitle={base && [base.files + " 个文件", (base.size / 1048576).toFixed(1) + " MB", base.text_font, base.emoji_count && base.emoji_count + " 个表情", base.wake_word].filter(Boolean).join(" · ")} />
      {base && <Row danger title="移除基础资源包" disabled={busy} onClick={clearBase} />}
    </Group>
  </>;
}

export function FacePage({ deviceId, go }) {
  const builtin = useVoiceBuiltin();
  const style = useScreenStyle({ builtin, deviceId });
  const pack = useScreenPackPush();
  if (!style.status || style.status.error) return <Button onClick={builtin.refresh}>重新读取</Button>;
  if (!style.colorTarget) return <Warn tone="info" id="voice-screen-mono-note">单色屏自动滚动显示加工参数和进度。切换画风需要彩屏小智。</Warn>;
  const busy = Boolean(style.busy || style.asking || pack.pushing);
  const bot = style.currentCardStyle === "goggle_bot";
  return <>
    <Group note="换画风立即影响半屏卡片。全屏需要重新推送并重启小智。">
      {SCREEN_CARD_STYLE_OPTIONS.map((option) => <Row key={option.id} title={option.shortLabel}
        id={`voice-card-style-${option.id}`} selected={style.currentCardStyle === option.id} disabled={busy}
        onClick={() => style.switchCardStyle(option.id)} />)}
      <Row title="推送唤醒词时刷入全屏画风" subtitle="关掉再推送唤醒词，可恢复自带表情"
        trailing={<Switch id="voice-screen-pack-with-wake" label="同时刷入全屏画风" disabled={busy} checked={pack.withScreen} onChange={pack.setWithScreen} />} />
      <Row title="自动保持全屏画风" subtitle="对符合条件的彩屏小智自动推送，设备会重启"
        trailing={<Switch id="voice-screen-pack-auto-keep" label="自动保持全屏画风" disabled={busy} checked={style.autoKeep} onChange={style.toggleAutoKeep} />} />
      {!style.alwaysOnline && <Row title="设置一直在线" subtitle="打开常连模式，小智才能一直在线" chevron onClick={() => go("adv")} />}
    </Group>
    <Group label={style.onlineColorDevice ? "点一个画面，推给 " + builtinDeviceView(style.onlineColorDevice).title + " 试看" : "连上彩屏小智后可以推送试看"}>
      <div className="m-voice-scenes">
        {GOGGLE_BOT_POSES.map((pose) => {
          const src = style.activeSceneGifs[pose.id] || style.legacyBotGifs[pose.id];
          const title = (bot ? pose.botLabel : pose.mossLabel) || pose.label;
          return <Button key={pose.id} variant="ghost" disabled={busy || !style.onlineColorDevice}
            id={`voice-push-bot-${pose.id}`} data-pose={pose.id} title={(bot ? pose.botDesc : pose.mossDesc) || pose.desc}
            onClick={() => style.pushBotPose(pose)}>
            <span>{src && <img alt="" src={src} />}{title}</span>
          </Button>;
        })}
      </div>
    </Group>
    {style.botNotice && <p role="status" id="voice-bot-showcase-notice">{style.botNotice}</p>}
    {pack.devices.filter((d) => !deviceId || d.device_id === deviceId).map((device) => {
      const view = screenPackDeviceView(device);
      return <Group key={device.device_id}><Row data-pack-device={device.device_id} title={device.name || device.device_id} subtitle={view.text}
        trailing={view.canQuickPack && <Button disabled={busy} data-quick-pack={device.device_id} onClick={() => pack.quickPack(device)}>{view.quickLabel}</Button>} /></Group>;
    })}
    {pack.notice && <p role="status">{pack.notice}</p>}
  </>;
}

export function FirmwarePage({ deviceId, go }) {
  const devices = useVoiceBuiltin((s) => s.status?.devices);
  const device = devices?.find((item) => item.device_id === deviceId && item.status === "allowed");
  const { data, error, message, busy, refresh, run, importFirmware, artifacts, records, remove, setMessage } = useFirmware();
  const latest = data?.devices?.find((item) => item.device_id === deviceId);
  const push = (artifact) => run(async () => {
    const result = await offerFirmwareToDevice({ device: { ...device, ...latest }, artifact, offerHours: data.offer_hours ?? 24 });
    if (result) setMessage(FIRMWARE_OFFERED_TEXT);
    return result;
  });
  return <>
    <Group note="只选 ESP32 应用固件 .bin。一次推一台，别断电。设备下次开机检查更新，上报新版本后才算升级完成。">
      {device ? <Row title={builtinDeviceView(device).title} value={latest?.firmware_version || device.firmware_version || "未知"} />
        : <Row title="选择要更新的小智" chevron onClick={() => go("hw")} />}
      <Row className="m-voice-action-row" leading={<Upload size={16} className="m-voice-action-ic" aria-hidden="true" />}
        title="选择固件文件" disabled={busy} onClick={importFirmware} />
      <Row className="m-voice-action-row" leading={<RefreshCw size={16} className="m-voice-action-ic" aria-hidden="true" />}
        title="刷新" disabled={busy} onClick={() => refresh(false)} />
    </Group>
    {error && <Warn tone="error">{error}</Warn>}
    {message && <p role="status">{message}</p>}
    {artifacts.map((item) => <Group key={item.sha256}>
      <Row title={[item.project, item.version].filter(Boolean).join(" · ")} subtitle={`${(item.size / 1024).toFixed(0)} KB`}
        trailing={device && <Button disabled={busy} onClick={() => push(item)}>推送固件</Button>} />
      <Disclosure title="校验详情"><Row title="SHA-256" subtitle={item.sha256} /></Disclosure>
      <Row title="删除固件" disabled={busy} danger onClick={() => remove(item)} />
    </Group>)}
    <Group label="推送记录">
      {!records.length && <Row title="暂无推送记录" />}
      {records.map((row) => {
        const view = firmwareDeliveryView(row, data?.now);
        const target = devices?.find((item) => item.device_id === row.device_id) || data?.devices?.find((item) => item.device_id === row.device_id);
        return <React.Fragment key={row.delivery_id}>
          <Row title={(target?.name || "小智") + " · " + (row.firmware_version || "旧记录")}
          subtitle={view.text}
          trailing={view.cancellable && <Button disabled={busy} onClick={() => run(() => voiceApi.firmwareManage({ action: "cancel", delivery_id: row.delivery_id }), "已取消推送")}>取消推送</Button>} />
          <Disclosure title="推送详情">
            <Row title="设备标识" subtitle={row.device_id} />
            <Row title="SHA-256" subtitle={row.artifact_sha256} />
          </Disclosure>
        </React.Fragment>;
      })}
    </Group>
  </>;
}

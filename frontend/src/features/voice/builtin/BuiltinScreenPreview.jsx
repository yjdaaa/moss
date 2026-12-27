import React, { useState } from "react";
import { Bot, Satellite, Send } from "lucide-react";
import { Button, Check, IconButton, LinkButton, Pill, Segmented, Warn } from "../../../ui/index.js";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { VoiceGroup, gotoVoiceGroup, useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";
import {
  GOGGLE_BOT_POSES,
  SCREEN_CARD_STYLE_OPTIONS,
  builtinDeviceControlsView,
  builtinDeviceView,
  formatSceneDeliveryNotice,
  hasColorScreenPreviewTarget,
  screenPackDeviceView,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import { pushWakeWordToDevice, quickPackTarget, useWakeWithScreen, useWakewordStatus } from "./devicePush.js";
import "./builtin.css";

const pillTone = (tone) => (tone === "ok" || tone === "warn" || tone === "bad" ? tone : "neutral");

/** 全屏画风推送状态钩子。 */
export function useScreenPackPush() {
  const visible = useVoiceSurfaceVisible();
  const { data, refresh } = useWakewordStatus(visible);
  const [withScreen, setWithScreen] = useWakeWithScreen();
  const [pushing, setPushing] = useState("");
  const [notice, setNotice] = useState("");
  const devices = Array.isArray(data?.devices) ? data.devices.filter((device) => Array.isArray(device.screen_pack_size)) : [];

  const quickPack = async (device) => {
    setPushing(device.device_id);
    setNotice("");
    try {
      const result = await pushWakeWordToDevice({
        device,
        target: quickPackTarget(device, data?.word),
        withScreen,
        forceScreen: true,
        word: data?.word,
        base: data?.base,
      });
      if (result) setNotice(result.text);
      await refresh(false);
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "刷入全屏画风失败", tone: "error" });
    } finally {
      setPushing("");
    }
  };

  return {
    data, withScreen, setWithScreen, pushing, notice, devices, quickPack,
  };
}

function ScreenPackPush() {
  const {
    data, withScreen, setWithScreen, pushing, notice, devices, quickPack,
  } = useScreenPackPush();
  return (
    <div className="m-vb-stack" id="voice-screen-pack-push">
      <Check
        id="voice-screen-pack-with-wake"
        checked={withScreen}
        onChange={setWithScreen}
        label="推送唤醒词时同时刷入全屏画风"
        description="彩屏小智的对话、雕刻、审批、听歌画面铺满整屏、一直显示，按这里当前选的画风；单色屏自动只推唤醒词。"
      />
      {devices.length > 0 ? (
        <div className="m-vb-stack" id="voice-screen-pack-devices" aria-label="彩屏小智的全屏画风">
          {devices.map((device) => {
            const view = screenPackDeviceView(device);
            return (
              <div key={device.device_id} className="m-vb-row" data-pack-device={device.device_id}>
                <b>{device.name || device.device_id}</b>
                <Pill tone={pillTone(view.tone)} className="m-vb-pill-sm">{view.text}</Pill>
                {view.canQuickPack && (
                  <Button
                    size="sm"
                    variant="sec"
                    data-quick-pack={device.device_id}
                    disabled={Boolean(pushing)}
                    onClick={() => void quickPack(device)}
                  >
                    {view.quickLabel}
                  </Button>
                )}
              </div>
            );
          })}
        </div>
      ) : (
        <p className="m-vb-muted" id="voice-screen-pack-empty">
          {data && !data.running ? "内置语音服务未运行。" : "现在没有在线的彩屏小智。上线后可以在这里一键刷入全屏画风（写一次资源分区并重启，不刷主程序）。"}
        </p>
      )}
      {notice && <div className="m-vb-ok" id="voice-screen-pack-notice">{notice}</div>}
    </div>
  );
}

/** 副屏预览状态钩子。 */
export function useScreenStyle({ builtin, deviceId }) {
  const { status, busy, act } = builtin;
  const [asking, setAsking] = useState("");
  const [botNotice, setBotNotice] = useState("");
  const [optimisticStyle, setOptimisticStyle] = useState("");
  const [lastPushedPose, setLastPushedPose] = useState("");
  if (!status || status.error) return { status };
  const colorTarget = hasColorScreenPreviewTarget(status);

  const devices = Array.isArray(status.devices) ? status.devices : [];
  const sessions = Array.isArray(status.sessions) ? status.sessions : [];
  const savedCardStyle = status.local?.settings?.screen_card_style === "goggle_bot" ? "goggle_bot" : "moss_hud";
  const currentCardStyle = optimisticStyle || savedCardStyle;
  const legacyBotGifs = Array.isArray(status.goggle_bot_gifs)
    ? Object.fromEntries(status.goggle_bot_gifs.filter((item) => item?.id && item?.data_url).map((item) => [item.id, item.data_url]))
    : (status.goggle_bot_gifs && typeof status.goggle_bot_gifs === "object" ? status.goggle_bot_gifs : {});
  const styleGifCatalog = status.screen_style_gifs && typeof status.screen_style_gifs === "object"
    ? status.screen_style_gifs
    : {};
  const activeSceneGifs = currentCardStyle === "goggle_bot"
    ? { ...legacyBotGifs, ...(styleGifCatalog.goggle_bot || {}) }
    : (styleGifCatalog.moss_hud || {});
  const onlineColorDevice = devices.find((d) => {
    if (d.status !== "allowed" || (deviceId && d.device_id !== deviceId)) return false;
    const sess = sessions.find((s) => s.device_id === d.device_id);
    return Boolean(sess && sess.screen_monochrome !== true);
  }) || null;
  const styleLabel = SCREEN_CARD_STYLE_OPTIONS.find((item) => item.id === currentCardStyle)?.shortLabel || currentCardStyle;
  const onlinePackReady = Boolean(onlineColorDevice) && sessions.some((s) => s.device_id === onlineColorDevice.device_id && s.screen_pack === true);
  const autoKeep = status.local?.settings?.screen_pack_auto_keep === true;
  const alwaysOnline = status.mqtt_port != null;

  const toggleAutoKeep = async (on) => {
    if (on) {
      const ok = await showConfirm(
        "开启后，MOSS 每次打开、每台彩屏小智连上来时会按「版本前缀 + 内容指纹」自动检查：还没装全屏画风，或换了画风、基础底包、字库有更新的，就在它空闲时自动推送，不再逐次询问。\n" +
          "推送会让小智重启一次，开机后自己下载并写入资源分区（不刷主程序），沿用它原来的唤醒词；期间不要断电。\n" +
          "加工中、有待批准请求、小智正在对话时不推；同一台一天最多自动推一次（主动换画风或导入/移除底包会立即放行），结果记在“记录与诊断”。装好以后上电就是全屏画面，指纹一致不再推送。\n" +
          "只支持 ESP32-S3、16 MB 闪存、小智固件 2.0.2 以上的彩屏设备。随时可以关掉。",
        { title: "开启自动保持全屏画风？", tone: "warning", danger: true, confirmText: "开启并允许自动推送" },
      );
      if (!ok) return;
    }
    await act(on ? "开启自动保持全屏画风" : "关闭自动保持全屏画风", () => voiceApi.localSave({ screen_pack_auto_keep: on }));
  };

  const switchCardStyle = async (nextStyle) => {
    if (nextStyle === currentCardStyle) return;
    setOptimisticStyle(nextStyle);
    setBotNotice("");
    const opt = SCREEN_CARD_STYLE_OPTIONS.find((item) => item.id === nextStyle);
    const updated = await act("切换卡片画风", () => voiceApi.localSave({ screen_card_style: nextStyle }));
    if (updated) {
      setOptimisticStyle("");
      if (onlineColorDevice && lastPushedPose) {
        try {
          const onlineSession = sessions.find((s) => s.device_id === onlineColorDevice.device_id) || null;
          const onlineControls = builtinDeviceControlsView(onlineColorDevice, onlineSession, status.device_prefs);
          const res = await voiceApi.deviceRequest(onlineColorDevice.device_id, "push_bot_pose", {
            pose: lastPushedPose,
            style: nextStyle,
          });
          const syncLabel =
            res?.delivery === "queued"
              ? "小智正在对话，刷新指令已暂存待播完发送"
              : (res?.delivery ?? (onlineControls.mcpSupported ? "confirmed" : "sent")) === "confirmed"
                ? "并同步刷新在线小智屏幕（设备已确认）"
                : "并已向在线小智发送画面指令（已发送）";
          setBotNotice(`已切换为「${opt?.shortLabel || nextStyle}」画风，${syncLabel}${onlinePackReady ? (autoKeep ? "；画风包会自动按新画风重刷（小智重启一次），之后开机待命画面也换成新画风" : "；开机待命画面要重刷画风包才换：到下面“全屏画风”点“一键重刷全屏画风”") : ""}`);
          return;
        } catch {
          // 若设备刚好断开，不影响画风保存提示
        }
      }
      setBotNotice(`已换成「${opt?.shortLabel || nextStyle}」画风，在线小智不用重连，马上生效${onlinePackReady ? (autoKeep ? "；画风包会自动按新画风重刷（小智重启一次），之后开机待命画面也换成新画风" : "；开机待命画面要重刷画风包才换：到下面“全屏画风”点“一键重刷全屏画风”") : ""}`);
    } else {
      setOptimisticStyle("");
    }
  };

  const pushBotPose = async (pose) => {
    if (!onlineColorDevice) return;
    const sceneTitle = currentCardStyle === "goggle_bot" ? (pose.botLabel || pose.label) : (pose.mossLabel || pose.label);
    setAsking(onlineColorDevice.device_id);
    setBotNotice("");
    try {
      const onlineSession = sessions.find((s) => s.device_id === onlineColorDevice.device_id) || null;
      const onlineControls = builtinDeviceControlsView(onlineColorDevice, onlineSession, status.device_prefs);
      const res = await voiceApi.deviceRequest(onlineColorDevice.device_id, "push_bot_pose", {
        pose: pose.id,
        style: currentCardStyle,
      });
      setLastPushedPose(pose.id);
      setBotNotice(
        formatSceneDeliveryNotice(res?.delivery, {
          deviceTitle: builtinDeviceView(onlineColorDevice).title,
          sceneTitle,
          onlinePackReady,
          mcpSupported: onlineControls.mcpSupported,
        }),
      );
    } catch (error) {
      void builtin.refresh?.();
      await showAlert(voiceErrorText(error), { title: "投送屏幕预览失败", tone: "error" });
    } finally {
      setAsking("");
    }
  };

  return {
    busy, asking, botNotice, lastPushedPose, colorTarget, currentCardStyle, legacyBotGifs,
    activeSceneGifs, onlineColorDevice, styleLabel, onlinePackReady, autoKeep, alwaysOnline,
    toggleAutoKeep, switchCardStyle, pushBotPose, status,
  };
}

export function BuiltinScreenPreview({ builtin }) {
  const {
    busy, asking, botNotice, lastPushedPose, colorTarget, currentCardStyle, legacyBotGifs,
    activeSceneGifs, onlineColorDevice, styleLabel, onlinePackReady, autoKeep, alwaysOnline,
    toggleAutoKeep, switchCardStyle, pushBotPose, status,
  } = useScreenStyle({ builtin });
  if (!status || status.error) return null;
  if (!colorTarget) {
    return (
      <VoiceGroup id="screen-preview" title="副屏预览（小智屏幕）" summary="开始雕刻后自动显示进度">
        <p className="m-vb-muted" id="voice-screen-mono-note">开始雕刻后，单色屏会自动滚动显示加工参数和进度；换画风和全屏场景需要彩屏小智。</p>
      </VoiceGroup>
    );
  }

  return (
    <VoiceGroup
      id="screen-preview"
      title="副屏预览（小智屏幕）"
      summary={`当前画风：${styleLabel} · 12 个全屏场景${onlineColorDevice ? (onlinePackReady ? " · 小智已刷全屏画风" : " · 可推到小智试看") : ""}`}
    >
      <div className="m-vb-stack" id="voice-goggle-bot-card" data-card-style={currentCardStyle}>
        <div className="m-vb-between">
          <div>
            <b>小智副屏预览</b>
            <p className="m-vb-muted">12 个全屏场景 · 刷进小智后铺满整屏、一直显示</p>
          </div>
          <Segmented
            size="sm"
            label="小智彩屏卡片画风"
            value={currentCardStyle}
            disabled={Boolean(busy)}
            options={SCREEN_CARD_STYLE_OPTIONS.map((opt) => ({
              value: opt.id,
              label: opt.shortLabel,
              icon: opt.id === "goggle_bot" ? <Bot size={14} aria-hidden="true" /> : <Satellite size={14} aria-hidden="true" />,
            }))}
            onChange={switchCardStyle}
          />
        </div>
        {botNotice && <div className="m-vb-ok" id="voice-bot-showcase-notice" role="status">{botNotice}</div>}
        {!onlineColorDevice ? (
          <Warn tone="info" id="voice-bot-offline-tip">
            连上并允许一台彩屏小智（如立创·实战派 320×240）后，点画面右上角的小飞机就能推过去试看。
          </Warn>
        ) : (
          <Warn tone="info" id="voice-bot-pack-tip">
            {onlinePackReady
              ? `${builtinDeviceView(onlineColorDevice).title} 已刷全屏画风：对话、雕刻、审批、听歌都铺满整屏一直显示；点小飞机直接切到那个画面。`
              : `${builtinDeviceView(onlineColorDevice).title} 还没刷全屏画风，现在只能在屏幕中央半屏试看 5 秒。在下面点“一键刷入全屏画风”并确认一次即可。`}
          </Warn>
        )}
        <ScreenPackPush />
        <div className="m-vb-stack" id="voice-screen-pack-auto">
          <Check
            id="voice-screen-pack-auto-keep"
            checked={autoKeep}
            disabled={Boolean(busy)}
            onChange={toggleAutoKeep}
            label="自动保持全屏画风"
            description="按版本前缀 + 内容指纹自动检查：新接入、换画风、换底包或字库更新时，空闲自动同步到彩屏小智（开启时确认一次）"
          />
          {autoKeep && !alwaysOnline && (
            <div className="m-vb-row" id="voice-screen-pack-auto-mqtt-tip">
              <span className="m-vb-muted">建议同时打开常连模式，小智开机就能自动检查补刷。</span>
              <LinkButton onClick={() => gotoVoiceGroup("service", "settings-builtinAdvanced", "voice-builtin-mqtt-enabled")}>去打开</LinkButton>
            </div>
          )}
        </div>
        <div className="m-vb-scene-grid" id="voice-goggle-bot-gallery">
          {GOGGLE_BOT_POSES.map((pose) => {
            const gifSrc = activeSceneGifs[pose.id] || legacyBotGifs[pose.id];
            const sceneTitle = currentCardStyle === "goggle_bot" ? (pose.botLabel || pose.label) : (pose.mossLabel || pose.label);
            const sceneDesc = currentCardStyle === "goggle_bot" ? (pose.botDesc || pose.desc) : (pose.mossDesc || pose.desc);
            const pushed = Boolean(onlineColorDevice) && lastPushedPose === pose.id;
            return (
              <div className={`m-vb-scene-tile${pushed ? " is-pushed" : ""}`} key={pose.id} data-pose={pose.id}>
                <div className="m-vb-scene-frame">
                  {gifSrc ? (
                    <img key={`${currentCardStyle}-${pose.id}`} src={gifSrc} alt={sceneTitle} width={160} height={120} />
                  ) : (
                    <span className="m-vb-muted m-mono">160×120</span>
                  )}
                  {pushed && <Pill tone="ok" className="m-vb-pill-sm m-vb-scene-badge">刚推到小智</Pill>}
                  {onlineColorDevice && (
                    <IconButton
                      size="sm"
                      className="m-vb-scene-push"
                      disabled={Boolean(asking) || Boolean(busy)}
                      title={`把「${sceneTitle}」推到 ${builtinDeviceView(onlineColorDevice).title} 的屏幕上试看`}
                      label={`把${sceneTitle}推到小智屏`}
                      id={`voice-push-bot-${pose.id}`}
                      onClick={() => pushBotPose(pose)}
                    >
                      <Send size={13} aria-hidden="true" />
                    </IconButton>
                  )}
                </div>
                <div className="m-vb-scene-title">{sceneTitle}</div>
                <div className="m-vb-scene-desc" title={sceneDesc}>{sceneDesc}</div>
              </div>
            );
          })}
        </div>
        <details className="m-vb-fold">
          <summary>这些画面什么时候出现？</summary>
          <div className="m-vb-fold-body">
            <ul className="m-vb-muted">
              <li>待命：固件自己显示，跟随刷包时选的画风</li>
              <li>对话：聆听 → 思考 → 说话；回复里带表情时换成开心 / 难过 / 惊讶</li>
              <li>开始雕刻后：雕刻画面，中央叠这次的刀路和进度，字幕写百分比与剩余时间；生成预览时不推</li>
              <li>等电脑点批准：警戒画面，倒计时写在字幕里</li>
              <li>雕完或急停：完工 / 急停画面停约 10 秒后回到聆听</li>
              <li>放本地音乐：唱机 / 听歌小机器人，停播为止</li>
              <li>没刷全屏画风的小智：雕刻进度、审批、完工等仍在屏幕中央半屏显示，几秒后回到官方画面</li>
            </ul>
          </div>
        </details>
      </div>
    </VoiceGroup>
  );
}

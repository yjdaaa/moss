import React, { useState } from "react";
import { Bot, Satellite, Send, Sparkles } from "lucide-react";
import { showAlert, showConfirm } from "../../appDialog.js";
import { voiceApi } from "../../voiceApi.js";
import { VoiceGroup, gotoVoiceGroup, useVoiceSurfaceVisible } from "../VoiceLayout.jsx";
import {
  GOGGLE_BOT_POSES,
  SCREEN_CARD_STYLE_OPTIONS,
  builtinDeviceControlsView,
  builtinDeviceView,
  formatSceneDeliveryNotice,
  hasColorScreenPreviewTarget,
  screenPackDeviceView,
  voiceErrorText,
} from "../../voiceState.js";
import { TONE_CLASS } from "./shared.js";
import { pushWakeWordToDevice, quickPackTarget, useWakeWithScreen, useWakewordStatus } from "./devicePush.js";

/**
 * 全屏画风推送（n213 ④，2026-12-04 从唤醒词卡挪来）：“推送唤醒词时同时刷入全屏画风”开关（只存本机，唤醒词的「应用到设备」读它）
 * 与每台彩屏小智的“一键刷入 / 重刷全屏画风”。每台仍单独确认，沿用这台上次推送的唤醒词（没推过按“你好小智”）。
 * 放在分组内容里，分组收起或标签切走时不再轮询唤醒词状态。
 */
function ScreenPackPush() {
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

  return (
    <div className="voice-pack-auto" id="voice-screen-pack-push">
      <label className="voice-check">
        <input
          type="checkbox"
          id="voice-screen-pack-with-wake"
          checked={withScreen}
          onChange={(event) => setWithScreen(event.target.checked)}
        />
        <span>
          推送唤醒词时同时刷入全屏画风
          <small>彩屏小智的对话、雕刻、审批、听歌画面铺满整屏、一直显示，按这里当前选的画风；单色屏或没报分辨率的设备自动只推唤醒词。不勾就是官方表情。</small>
        </span>
      </label>
      {devices.length > 0 ? (
        <ul className="voice-screen-pack-devices" id="voice-screen-pack-devices" aria-label="彩屏小智的全屏画风">
          {devices.map((device) => {
            const view = screenPackDeviceView(device);
            return (
              <li key={device.device_id} className="voice-actions" data-pack-device={device.device_id}>
                <b>{device.name || device.device_id}</b>
                <span className={`ob-pill ${TONE_CLASS[view.tone] || TONE_CLASS.off}`}>{view.text}</span>
                {view.canQuickPack && (
                  <button
                    type="button"
                    className="btn btn-ghost"
                    data-quick-pack={device.device_id}
                    disabled={Boolean(pushing)}
                    onClick={() => void quickPack(device)}
                  >
                    {view.quickLabel}
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      ) : (
        <p className="voice-muted" id="voice-screen-pack-empty">
          {data && !data.running ? "内置语音服务未运行。" : "现在没有在线的彩屏小智。上线后可以在这里一键刷入全屏画风（写一次资源分区并重启，不刷主程序）。"}
        </p>
      )}
      {notice && <div className="voice-ok" id="voice-screen-pack-notice">{notice}</div>}
    </div>
  );
}

/**
 * 副屏预览：小智屏幕的一切都在这里（n213 ④）——开始雕刻后是否同步到屏幕、彩屏画风（点选即存，在线设备不用重连）、
 * 全屏画风的推送、12 个全屏场景试看。n69 起是 `screen_card_style` 唯一的编辑处。
 * n70（2026-11-08）：刷了全屏画风包的小智按场景铺满整屏、一直显示；没刷的只能中央半屏试看 5 秒。
 */
export function BuiltinScreenPreview({ builtin }) {
  const { status, busy, act } = builtin;
  const [asking, setAsking] = useState("");
  const [botNotice, setBotNotice] = useState("");
  const [optimisticStyle, setOptimisticStyle] = useState("");
  const [lastPushedPose, setLastPushedPose] = useState("");
  if (!status || status.error) return null;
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
    if (d.status !== "allowed") return false;
    const sess = sessions.find((s) => s.device_id === d.device_id);
    return Boolean(sess && sess.screen_monochrome !== true);
  }) || null;
  const styleLabel = SCREEN_CARD_STYLE_OPTIONS.find((item) => item.id === currentCardStyle)?.shortLabel || currentCardStyle;
  const onlinePackReady = Boolean(onlineColorDevice) && sessions.some((s) => s.device_id === onlineColorDevice.device_id && s.screen_pack === true);
  const autoKeep = status.local?.settings?.screen_pack_auto_keep === true;
  const alwaysOnline = status.mqtt_port != null;
  const syncOn = status.local?.settings?.screen_preview_sync !== false;

  // 开始雕刻后同步到小智屏幕：点一下就保存（n213 ⑤ 尽量改动即生效）。该项要重启内置服务才生效，有设备在线时先说清再切
  const toggleSync = async (on) => {
    const online = sessions.length;
    if (status.running && online > 0) {
      const ok = await showConfirm(
        `切换后内置语音服务会自动重启一次：在线的 ${online} 台小智会短暂断开、几秒后自动重连，正在进行的对话会中断；设置不会丢。`,
        { title: on ? "开启雕刻同步到小智屏幕？" : "关闭雕刻同步到小智屏幕？", tone: "warning", confirmText: "切换并重启服务" },
      );
      if (!ok) return;
    }
    await act(on ? "开启雕刻同步到小智屏幕" : "关闭雕刻同步到小智屏幕", () => voiceApi.localSave({ screen_preview_sync: on }));
  };
  const syncToggle = (
    <label className="voice-check voice-wide" id="voice-screen-sync">
      <input type="checkbox" id="voice-screen-preview-sync" checked={syncOn} disabled={Boolean(busy)} onChange={(e) => void toggleSync(e.target.checked)} />
      <span title="彩屏显示这次的刀路与实时进度，等电脑批准、完工、急停、听歌也有对应画面；单色 OLED 显示滚动参数卡；只生成预览时不推。">
        开始雕刻后同步到小智屏幕
        <small className="voice-muted">改动立即保存；内置语音服务会自动重启一次。画风在下面选。</small>
      </span>
    </label>
  );

  // 2026-11-09 用户决定：自动保持全屏画风（默认关）。开启时确认一次，之后 MOSS 自动给没装好的彩屏小智推送画风包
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

  if (!colorTarget) {
    // 已连的小智都是单色屏或没屏幕：没有画风和全屏场景可选，只留“雕刻同步”开关（单色 OLED 显示滚动参数卡）
    return (
      <VoiceGroup id="screen-preview" title="副屏预览（小智屏幕）" summary={`开始雕刻后同步到小智屏幕：${syncOn ? "开" : "关"}`}>
        {syncToggle}
      </VoiceGroup>
    );
  }

  return (
    <VoiceGroup
      id="screen-preview"
      title="副屏预览（小智屏幕）"
      summary={`当前画风：${styleLabel} · 12 个全屏场景 · 雕刻同步${syncOn ? "开" : "关"}${onlineColorDevice ? (onlinePackReady ? " · 小智已刷全屏画风" : " · 可推到小智试看") : ""}`}
    >
      {syncToggle}
      <div
        className={`voice-bot-showcase ${currentCardStyle === "goggle_bot" ? "voice-bot-showcase--bot" : "voice-bot-showcase--moss"}`}
        id="voice-goggle-bot-card"
        data-card-style={currentCardStyle}
      >
        <div className="voice-bot-showcase-head">
          <div className="voice-bot-showcase-title">
            <span className="voice-bot-showcase-mascot" aria-hidden="true">
              {currentCardStyle === "goggle_bot" ? <Bot size={18} /> : <Satellite size={18} />}
            </span>
            <span>
              <b>小智副屏预览</b>
              <small>12 个全屏场景 · 这里缩小一半预览；刷进小智后铺满整屏、一直显示，固件的状态字和字幕叠在画面上</small>
            </span>
          </div>
          <div className="voice-bot-style-switch" role="radiogroup" aria-label="小智彩屏卡片画风">
            {SCREEN_CARD_STYLE_OPTIONS.map((opt) => {
              const active = currentCardStyle === opt.id;
              const Icon = opt.id === "goggle_bot" ? Bot : Satellite;
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  className={`voice-bot-style-opt${active ? " is-active" : ""}`}
                  disabled={Boolean(busy)}
                  title={opt.hint}
                  id={`voice-card-style-${opt.id}`}
                  onClick={() => switchCardStyle(opt.id)}
                >
                  <Icon size={14} aria-hidden="true" />
                  {opt.shortLabel}
                </button>
              );
            })}
          </div>
        </div>
        {botNotice && <div className="voice-ok" id="voice-bot-showcase-notice" role="status">{botNotice}</div>}
        {!onlineColorDevice && (
          <div className="voice-bot-offline-tip" id="voice-bot-offline-tip">
            <Sparkles size={13} aria-hidden="true" />
            连上并允许一台彩屏小智（如立创·实战派 320×240）后，点画面右上角的小飞机就能推过去试看
          </div>
        )}
        {onlineColorDevice && (
          <div className={`voice-bot-pack-tip${onlinePackReady ? " is-ready" : ""}`} id="voice-bot-pack-tip">
            <Sparkles size={13} aria-hidden="true" />
            {onlinePackReady ? (
              <span>{builtinDeviceView(onlineColorDevice).title} 已刷全屏画风：对话、雕刻、审批、听歌都铺满整屏一直显示；点小飞机直接切到那个画面。</span>
            ) : (
              <span>
                {builtinDeviceView(onlineColorDevice).title} 还没刷全屏画风，现在只能在屏幕中央半屏试看 5 秒。
                刷入后上电就是全屏画面、不用等 MOSS：在下面“全屏画风”点“一键刷入全屏画风”并确认一次（写一次资源分区并重启，不刷主程序；下载完会自动标为已刷）。
              </span>
            )}
          </div>
        )}
        <ScreenPackPush />
        <div className="voice-pack-auto" id="voice-screen-pack-auto">
          <label className="voice-check">
            <input type="checkbox" id="voice-screen-pack-auto-keep" checked={autoKeep} disabled={busy} onChange={(e) => toggleAutoKeep(e.target.checked)} />
            <span>
              自动保持全屏画风
              <small>按版本前缀 + 内容指纹自动检查：新接入、换画风、换底包或字库更新时，空闲自动同步到彩屏小智（开启时确认一次）</small>
            </span>
          </label>
          {autoKeep && !alwaysOnline && (
            <p className="voice-muted" id="voice-screen-pack-auto-mqtt-tip">
              建议同时打开“服务 › 高级：端口与常连模式”里的常连模式：小智开机就连上 MOSS，不用先唤醒，打开 MOSS 后马上就能检查补刷。
              <button type="button" className="voice-link-btn" onClick={() => gotoVoiceGroup("service", "settings-builtinAdvanced", "voice-builtin-mqtt-enabled")}>去打开</button>
            </p>
          )}
        </div>
        <div className="voice-bot-gif-grid" id="voice-goggle-bot-gallery">
          {GOGGLE_BOT_POSES.map((pose) => {
            const gifSrc = activeSceneGifs[pose.id] || legacyBotGifs[pose.id];
            const sceneTitle = currentCardStyle === "goggle_bot" ? (pose.botLabel || pose.label) : (pose.mossLabel || pose.label);
            const sceneDesc = currentCardStyle === "goggle_bot" ? (pose.botDesc || pose.desc) : (pose.mossDesc || pose.desc);
            // 只标记本页刚推送过的那一屏：固件会按工作状态自动换卡，这里不冒充“设备当前画面”。
            const pushed = Boolean(onlineColorDevice) && lastPushedPose === pose.id;
            return (
              <div className={`voice-bot-gif-tile${pushed ? " is-pushed" : ""}`} key={pose.id} data-pose={pose.id}>
                <div className="voice-bot-gif-frame">
                  {gifSrc ? (
                    <img
                      key={`${currentCardStyle}-${pose.id}`}
                      src={gifSrc}
                      alt={`${sceneTitle}`}
                      className="voice-bot-gif-img"
                      width={160}
                      height={120}
                    />
                  ) : (
                    <span className="voice-muted mono">160×120</span>
                  )}
                  {pushed && <span className="voice-bot-gif-badge">刚推到小智</span>}
                  {onlineColorDevice && (
                    <button
                      type="button"
                      className="voice-bot-push"
                      disabled={Boolean(asking) || Boolean(busy)}
                      title={`把「${sceneTitle}」推到 ${builtinDeviceView(onlineColorDevice).title} 的屏幕上试看`}
                      aria-label={`把${sceneTitle}推到小智屏`}
                      id={`voice-push-bot-${pose.id}`}
                      onClick={() => pushBotPose(pose)}
                    >
                      <Send size={13} aria-hidden="true" />
                    </button>
                  )}
                </div>
                <div className="voice-bot-gif-title">{sceneTitle}</div>
                <div className="voice-bot-gif-desc" title={sceneDesc}>{sceneDesc}</div>
              </div>
            );
          })}
        </div>
        <details className="voice-bot-showcase-more">
          <summary>这些画面什么时候出现？</summary>
          <ul>
            <li>待命：固件自己显示，跟随刷包时选的画风</li>
            <li>对话：聆听 → 思考 → 说话；回复里带表情时换成开心 / 难过 / 惊讶</li>
            <li>开始雕刻后：雕刻画面，中央叠这次的刀路和进度，字幕写百分比与剩余时间；生成预览时不推</li>
            <li>等电脑点批准：警戒画面，倒计时写在字幕里</li>
            <li>雕完或急停：完工 / 急停画面停约 10 秒后回到聆听</li>
            <li>放本地音乐：唱机 / 听歌小机器人，停播为止</li>
            <li>没刷全屏画风的小智：雕刻进度、审批、完工等仍在屏幕中央半屏显示，几秒后回到官方画面</li>
          </ul>
        </details>
      </div>
    </VoiceGroup>
  );
}

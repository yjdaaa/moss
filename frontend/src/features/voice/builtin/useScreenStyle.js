import { useState } from "react";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";
import { SCREEN_CARD_STYLE_OPTIONS, builtinDeviceControlsView, builtinDeviceView, formatSceneDeliveryNotice, hasColorScreenPreviewTarget, voiceErrorText } from "../../../shared/voice/voiceState.js";
import { pushWakeWordToDevice, quickPackTarget, useWakeWithScreen, useWakewordStatus } from "./devicePush.js";
/** 全屏画风推送状态钩子。 */
export function useScreenPackPush() {
  const visible = useVoiceSurfaceVisible();
  const [withScreen, setWithScreen] = useWakeWithScreen();
  const [pushing, setPushing] = useState("");
  const { data, refresh } = useWakewordStatus(visible, Boolean(pushing));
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

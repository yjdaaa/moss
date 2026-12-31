import React, { useCallback, useEffect, useRef, useState } from "react";
import { listenWindowHidden } from "../shared/lib/windowHidden.js";
import { usePhoneLayout } from "../shared/lib/phoneLayout.js";
import { Button, LinkButton, Spinner, SplitPaneHeader, Warn } from "../ui/index.js";
import { VoiceDirtyProvider, VoiceSurfaceVisibleContext } from "../ui/VoiceLayout.jsx";
import { isModelPage } from "../features/voice/voiceRoutes.js";
import { useVoiceLeaveGuard } from "../shared/voice/voiceLeave.js";
import { useVoiceBuiltin, useVoiceRuntime } from "../features/voice/VoiceRuntimeProvider.jsx";
import { VoiceHome, MorePage, ModelPage } from "../features/voice/VoiceHome.jsx";
import { ModePage, OfficialPage, ToolsPage, AdvancedPage } from "../features/voice/SettingsPages.jsx";
import { HelpPage, OtaPage, EventsPage } from "../features/voice/DiagnosticPages.jsx";
import { MusicPage, DocsPage, WebPage, DeveloperPage } from "../features/voice/ExtensionPages.jsx";
import { DevicesPage, DevicePage, UsbPage } from "../features/voice/HardwarePages.jsx";
import { WakePage, FacePage, FirmwarePage } from "../features/voice/DisplayPages.jsx";
import { ChatPage, PrivacyPage, MemoryPage, SpeakerPage, HomeAssistantPage } from "../features/voice/PrivacyPages.jsx";
import "../features/voice/voice.css";

const pages = {
  "": ["小智", VoiceHome],
  mode: ["由谁来回答", ModePage],
  "mode/off": ["用小智官方", OfficialPage],
  tools: ["刻东西、查材料、看图", ToolsPage],
  "tools/strict": ["刻东西、查材料、看图", ToolsPage],
  more: ["音乐、资料、联网、家居", MorePage],
  music: ["本机音乐", MusicPage],
  docs: ["我的资料", DocsPage],
  web: ["联网查东西", WebPage],
  adv: ["高级", AdvancedPage],
  "adv/developer": ["外部工具和本机代理", DeveloperPage],
  help: ["没反应？查一查", HelpPage],
  events: ["最近发生了什么", EventsPage],
  ota: ["在小智上填地址", OtaPage],
  hw: ["小智硬件", DevicesPage],
  "hw/one": ["这台小智", DevicePage],
  wake: ["唤醒词", WakePage],
  face: ["屏幕画风", FacePage],
  fw: ["更新固件", FirmwarePage],
  usb: ["连接新的小智", UsbPage],
  priv: ["记忆和隐私", PrivacyPage],
  "priv/memory": ["记住了什么", MemoryPage],
  chat: ["对话记录", ChatPage],
  who: ["分清是谁在说话", SpeakerPage],
  home: ["控制家里的设备", HomeAssistantPage],
  "home/connect": ["连接 Home Assistant", HomeAssistantPage],
  "home/devices": ["交给小智的设备", HomeAssistantPage],
  "home/backup": ["备份和恢复", HomeAssistantPage],
};
const officialPages = new Set(["", "mode", "mode/off", "tools", "tools/strict", "events", "model/more", "adv", "adv/developer"]);

export function VoicePage({ path, onBack, onNavigate, embedded = false, ...props }) {
  const phone = usePhoneLayout();
  const { status, loadError, mode, refresh } = useVoiceRuntime();
  const pollError = useVoiceBuiltin((s) => s.status?.poll_error || s.status?.error);
  const { pathname, searchParams } = new URL(path, location.origin);
  const section = pathname.split("/").slice(3).join("/");
  const model = isModelPage(path);
  const [title, Page] = model ? [mode === "official" ? "加工反馈模型" : "用什么模型", ModelPage] : pages[section] || pages[""];
  const parentSection = mode === "official" && model ? ""
    : section === "tools/strict" ? ""
    : section === "who" ? "priv"
    : ["music", "docs", "web", "home"].includes(section) ? "more" : null;
  const parent = parentSection !== null ? pages[parentSection][0] : section.includes("/") ? pages[section.split("/")[0]]?.[0] || "用什么模型" : section ? "小智" : "设备";
  const [visible, setVisible] = useState(!document.hidden);
  const surface = useRef(null);
  const [dirty, setDirty] = useState({});
  const report = useCallback((id, value) => {
    setDirty((prev) => (Boolean(prev[id]) === Boolean(value) ? prev : { ...prev, [id]: Boolean(value) }));
  }, []);
  useVoiceLeaveGuard(Object.values(dirty).some(Boolean) && "离开后，这页没保存的内容会丢失。");
  useEffect(() => {
    const el = surface.current;
    const pause = () => el?.querySelectorAll("audio").forEach((audio) => audio.pause());
    const hide = () => {
      setVisible(false);
      pause();
    };
    const visibility = () => document.hidden ? hide() : setVisible(true);
    const tray = listenWindowHidden(hide);
    window.addEventListener("pagehide", hide);
    window.addEventListener("focus", visibility);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      tray.stop();
      window.removeEventListener("pagehide", hide);
      window.removeEventListener("focus", visibility);
      document.removeEventListener("visibilitychange", visibility);
      pause();
    };
  }, [path]);
  const go = (page, id) => onNavigate(`/device/voice${page ? "/" + page : ""}${id ? "?device=" + encodeURIComponent(id) : ""}`);
  const back = parentSection === null ? onBack : () => go(parentSection);
  const blocked = mode === "official" && !officialPages.has(section);
  const isRoot = !section && !model;
  const useEmbeddedHomeHeader = embedded && isRoot && Boolean(status) && !blocked;
  return (
    <div className={`m-page m-voice${embedded ? " is-embedded" : ""}`} ref={surface} data-page="voice" data-voice-page={section || "start"}>
      <div className={`m-page-in${embedded && !isRoot && !model ? " m-split-readable" : ""}`}>
        {embedded ? (
          !useEmbeddedHomeHeader ? (
            <SplitPaneHeader
              title={title}
              backLabel={isRoot ? "" : parent}
              onBack={isRoot ? null : back}
            />
          ) : null
        ) : (
          <>
            {!phone && <div className="m-page-back"><LinkButton back onClick={back}>{parent}</LinkButton></div>}
            <h1 className="m-page-h1">{title}</h1>
          </>
        )}
        {loadError && status && <Warn tone="error">{loadError}，显示的是上次结果。</Warn>}
        {mode === "builtin" && pollError && <Warn tone="error">{pollError}。暂时读不到最新状态，有数据时显示上次结果。</Warn>}
        <VoiceDirtyProvider report={report}>
          <VoiceSurfaceVisibleContext.Provider value={visible}>
            {!status && loadError ? (
              <Warn tone="error" title="暂时读不到小智状态"
                action={<Button size="sm" onClick={() => void refresh()}>重试</Button>}>
                {loadError}
              </Warn>
            ) : !status ? <Spinner label="正在读取小智设置…" /> : blocked
              ? <LinkButton onClick={() => go("mode")}>这项功能需要切换到 MOSS 内置服务</LinkButton>
              : <Page {...props} embedded={embedded} go={go} onNavigate={onNavigate} section={section} deviceId={searchParams.get("device")} />}
          </VoiceSurfaceVisibleContext.Provider>
        </VoiceDirtyProvider>
      </div>
    </div>
  );
}

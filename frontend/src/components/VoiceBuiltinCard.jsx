import React, { useCallback, useEffect, useRef, useState } from "react";
import { ChevronDown } from "lucide-react";
import VoiceContextCard from "./VoiceContextCard.jsx";
import VoicePluginsCard from "./VoicePluginsCard.jsx";
import VoiceSpeakerCard from "./VoiceSpeakerCard.jsx";
import VoiceHomeCard from "./VoiceHomeCard.jsx";
import VoiceHomeApprovalCard from "./VoiceHomeApprovalCard.jsx";
import { VoiceDirtyProvider, useVoiceDirty } from "./VoiceLayout.jsx";
import { HOME_APPROVALS, VOICE_FOCUS_EVENT, clearVoiceFocus, peekVoiceFocus } from "../voiceFocus.js";

// 内置语音服务（内置语音技术书 NV1 起）。设备连到 MOSS 本身，不需要外部服务端。
// 识别、大模型、合成三项配齐后为对话模式（NV5），否则为回声测试。
// 语音中心页按标签分开摆放本文件导出的各部分（UI-3；n69 起）：服务、设备、模型、隐私与家居、记录与诊断。
// 实现按组件拆在 ./voice-builtin/ 下（2026-11-13 纯搬移），本文件只保留入口、导出名单与“隐私与家居”入口组件。

export { useBuiltinStatus } from "./voice-builtin/useBuiltinStatus.js";
export { BuiltinServicePanel } from "./voice-builtin/BuiltinServicePanel.jsx";
export { BuiltinDevicesPanel } from "./voice-builtin/BuiltinDevicesPanel.jsx";
export { BuiltinScreenPreview } from "./voice-builtin/BuiltinScreenPreview.jsx";
export { XiaozhiUsbProvisionCard } from "./voice-builtin/XiaozhiUsbProvisionCard.jsx";
export { BuiltinModelGroups } from "./voice-builtin/BuiltinModelGroups.jsx";
export { BuiltinJevModelGroup } from "./voice-builtin/BuiltinModelGroups.jsx";
export { ManagedCloneGroup } from "./voice-builtin/ManagedCloneGroup.jsx";
export { LocalModelsGroup } from "./voice-builtin/LocalModelsGroup.jsx";
export { ExperienceGroup } from "./voice-builtin/ExperienceGroup.jsx";
export { LiveDebugTraces } from "./voice-builtin/LiveDebugTraces.jsx";
export { BuiltinEvents } from "./voice-builtin/BuiltinEvents.jsx";
export { AiBenchAssistantCard } from "./voice-builtin/AiBenchAssistantCard.jsx";

// 2026-11-26 语音中心瘦身：常用的记忆、家居在前；联网查询插件与声纹（实验）收在后面，仍默认全关、按需点开
const PRIVATE_TASKS = [
  { key: "memory", title: "记忆", description: "查看和管理小智记住的内容" },
  { key: "home", title: "家居", description: "连接设备；每次控制仍需批准" },
  { key: "plugins", title: "联网查询插件（可选）", description: "大模型自带联网、本机农历与搜索补充，默认全关" },
  { key: "speaker", title: "声纹识别（实验）", description: "只提示可能是谁在说话，不授权任何动作" },
];

function PrivateItemDirtyScope({ itemKey, onDirtyChange, children }) {
  const [subMap, setSubMap] = useState({});
  const report = useCallback((id, tab) => {
    setSubMap((prev) => {
      if (tab) return prev[id] === tab ? prev : { ...prev, [id]: tab };
      if (!(id in prev)) return prev;
      const next = { ...prev };
      delete next[id];
      return next;
    });
  }, []);
  const isDirty = Object.keys(subMap).length > 0;
  useVoiceDirty(isDirty);
  useEffect(() => {
    onDirtyChange?.(itemKey, isDirty);
  }, [itemKey, isDirty, onDirtyChange]);
  return <VoiceDirtyProvider report={report}>{children}</VoiceDirtyProvider>;
}

export function PrivateSettingsEntry({ status, active = true }) {
  const [opened, setOpened] = useState(() => new Set());
  const [openKeys, setOpenKeys] = useState(() => new Set());
  const [advanced, setAdvanced] = useState(() => new Set());
  const [dirtyMap, setDirtyMap] = useState({});
  const handleSubDirty = useCallback((key, isDirty) => {
    setDirtyMap((prev) => (Boolean(prev[key]) === Boolean(isDirty) ? prev : { ...prev, [key]: Boolean(isDirty) }));
  }, []);
  const [homeApprovalsOpen, setHomeApprovalsOpen] = useState(false);
  const expand = (key) => setOpened((old) => (old.has(key) ? old : new Set([...old, key])));
  const expandAdvanced = (key) => setAdvanced((old) => (old.has(key) ? old : new Set([...old, key])));
  const setOpenState = (key, isOpen) => {
    setOpenKeys((old) => {
      if (old.has(key) === isOpen) return old;
      const next = new Set(old);
      if (isOpen) next.add(key);
      else next.delete(key);
      return next;
    });
  };
  const homeRef = useRef(null);
  const homeApprovalsRef = useRef(null);
  const [focusApprovals, setFocusApprovals] = useState(false);
  // 全局审批卡“去家居审批”跳过来时，展开“家居 → 家居审批”并滚到那里
  useEffect(() => {
    const focusHomeApprovals = () => {
      expand("home");
      setOpenState("home", true);
      expandAdvanced("home");
      setHomeApprovalsOpen(true);
      if (homeRef.current) homeRef.current.open = true;
      setFocusApprovals(true);
      clearVoiceFocus(HOME_APPROVALS);
    };
    if (peekVoiceFocus() === HOME_APPROVALS) focusHomeApprovals();
    const onFocus = (event) => {
      if (event.detail === HOME_APPROVALS) setTimeout(focusHomeApprovals, 0);
    };
    window.addEventListener(VOICE_FOCUS_EVENT, onFocus);
    return () => window.removeEventListener(VOICE_FOCUS_EVENT, onFocus);
  }, []);
  // “家居”展开后家居审批才渲染，渲染出来再展开并滚动过去
  useEffect(() => {
    if (!focusApprovals || !homeApprovalsRef.current) return;
    homeApprovalsRef.current.open = true;
    homeApprovalsRef.current.scrollIntoView?.({ block: "start", behavior: "smooth" });
    setFocusApprovals(false);
  }, [focusApprovals, opened]);
  return (
    <section className="voice-private-entry" aria-label="隐私与家居">
      <div className="voice-private-tasks">
        {PRIVATE_TASKS.map(({ key, title, description }) => (
          <details key={key} className="voice-private-item" id={`voice-private-${key}-item`}
            ref={key === "home" ? homeRef : undefined}
            onToggle={(event) => {
              const isOpen = Boolean(event.currentTarget.open);
              if (isOpen) expand(key);
              setOpenState(key, isOpen);
            }}>
            <summary>
              <ChevronDown className="voice-private-item-arrow" size={15} aria-hidden="true" />
              <strong>{title}</strong>
              {dirtyMap[key] && <span className="ob-pill ob-pill--warn voice-dirty">未保存</span>}
              <small>{description}</small>
            </summary>
            <div className="voice-private-item-body">
              <PrivateItemDirtyScope itemKey={key} onDirtyChange={handleSubDirty}>
                {key === "memory" && opened.has("memory") && <VoiceContextCard active={active && openKeys.has("memory")} status={status} />}
                {key === "plugins" && opened.has("plugins") && <VoicePluginsCard active={active && openKeys.has("plugins")} status={status} />}
                {key === "speaker" && opened.has("speaker") && <VoiceSpeakerCard active={active && openKeys.has("speaker")} />}
                {key === "home" && opened.has("home") && (
                  <>
                    <VoiceHomeCard active={active && openKeys.has("home")} />
                    <details className="voice-private-more" id="voice-private-home-approvals"
                      ref={homeApprovalsRef}
                      onToggle={(event) => {
                        const isOpen = Boolean(event.currentTarget.open);
                        if (isOpen) expandAdvanced("home");
                        setHomeApprovalsOpen(isOpen);
                      }}>
                      <summary>家居审批</summary>
                      {advanced.has("home") && (
                        <VoiceHomeApprovalCard active={active && openKeys.has("home") && homeApprovalsOpen} />
                      )}
                    </details>
                  </>
                )}
              </PrivateItemDirtyScope>
            </div>
          </details>
        ))}
      </div>
      <p className="voice-muted">内容只保存在本机，不上传；家居每次动作仍需你在电脑上批准，语音报告只作参考。</p>
    </section>
  );
}


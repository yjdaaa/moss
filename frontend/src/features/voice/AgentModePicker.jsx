import React, { useRef, useState } from "react";
import { ChevronDown, ClipboardList, Pencil, ShieldAlert, ShieldQuestion, SlidersHorizontal } from "lucide-react";
import { Button, Picker, Warn } from "../../ui/index.js";
import { showConfirm } from "../../ui/appDialog.js";
import { agentMode, agentModes, selectAgentMode } from "../../shared/voice/voiceState.js";

const icons = { ask: ShieldQuestion, accept_edits: Pencil, plan: ClipboardList, auto: SlidersHorizontal, full_access: ShieldAlert };
const options = agentModes.map((mode) => ({
  ...mode, icon: React.createElement(icons[mode.value], { size: 19, "aria-hidden": true }),
}));
const risk = "小智听错话或旁人开口，也可能让它删文件、运行命令，不会再问你。它还可能读写 MOSS 设置和密钥文件。";

export function AgentModePicker({ mode, disabled, onSave }) {
  const anchor = useRef(null);
  const [open, setOpen] = useState(false);
  const current = agentMode(mode);
  const select = (value) => !disabled && selectAgentMode(current.value, value, () =>
    showConfirm(risk, { title: "开启完全访问？", danger: true, tone: "warning", confirmText: "开启完全访问" }), onSave);
  return <>
    <div className="m-vc-between m-agent-mode">
      <div>权限模式<div className="m-vc-muted">{current.subtitle}</div></div>
      <Button ref={anchor} id="voice-agent-mode" disabled={disabled} aria-haspopup="dialog"
        aria-expanded={open} onClick={() => setOpen(true)}>
        {current.label}<ChevronDown size={16} />
      </Button>
    </div>
    <Picker className="m-agent-options" open={open} anchorRef={anchor} title="权限模式"
      options={options} value={current.value} onSelect={select} onClose={() => setOpen(false)} />
    {current.value === "full_access" && <Warn tone="error" role="alert">完全访问已开启。{risk}</Warn>}
  </>;
}

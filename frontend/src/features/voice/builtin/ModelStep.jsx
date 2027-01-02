import React, { createContext, useContext, useEffect, useRef } from "react";
import { ChevronRight } from "lucide-react";
import { Pill } from "../../../ui/index.js";
import { VoiceGroup, VoiceSurfaceVisibleContext, useVoiceDirty } from "../../../ui/VoiceLayout.jsx";

export const StepContext = createContext(null);

// 独立配置器仍可作为普通分组使用。流程内由父级控制展开，折叠只暂停媒体，不卸载草稿。
export function ModelStep(props) {
  const step = useContext(StepContext);
  return step ? <StepBody {...props} step={step} /> : <VoiceGroup {...props} />;
}

function StepBody({ id, title, label, summary, dirty, tone, children, step }) {
  const { name, selected, select, picker, result, warning } = step;
  const open = selected === name;
  const visible = useContext(VoiceSurfaceVisibleContext) && open;
  const body = useRef(null);
  useVoiceDirty(dirty);
  useEffect(() => {
    if (!visible) body.current?.querySelectorAll("audio").forEach((audio) => audio.pause());
  }, [visible]);
  useEffect(() => {
    const change = ({ detail }) => {
      if (detail?.id !== id) return;
      if (detail.open) select(name);
      else if (!dirty) select((current) => current === name ? "" : current);
    };
    window.addEventListener("moss:voice-set-group-open", change);
    return () => window.removeEventListener("moss:voice-set-group-open", change);
  }, [id, name, dirty, select]);
  return <div id={`voice-builtin-mix-${name}`} data-mix-field={name}>
    <section id={`voice-group-${id}`} data-voice-group={id} className={`m-vgroup${open ? " is-open" : ""}`} aria-label={label || title}>
      <button type="button" className="m-vgroup-h" data-voice-group-header="true" data-mix-node={name}
        aria-expanded={open} onClick={() => select(open ? "" : name)}>
        <span className="m-vgroup-title">{title}</span>
        {dirty && <Pill tone="warn" data-voice-dirty="true">未保存</Pill>}
        <span className={`m-vgroup-sum${warning || tone === "warn" ? " is-warn" : ""}`} data-voice-group-summary="true">{summary}</span>
        <ChevronRight className="m-vgroup-chev" aria-hidden="true" />
      </button>
      {result}
      <div ref={body} className="m-vgroup-body" hidden={!open}>
        <VoiceSurfaceVisibleContext.Provider value={visible}>
          {picker}
          {children}
        </VoiceSurfaceVisibleContext.Provider>
      </div>
    </section>
  </div>;
}

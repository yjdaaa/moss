import React, { useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import "./builtin.css";

/**
 * “高级”折叠（n213 ⑤）：次要字段默认收起。`autoOpen`（有偏离默认的项、出错、没选预设）变为真时自动展开，
 * 变回假时（如重新点了预设）自动收起（光标正在里面输入时不收）；用户自己点开 / 收起过、或别处“跳到某一项”（`focusVoiceGroup` 会顺着
 * <details> 祖先展开）后，就不再替他收起，只在 `autoOpen` 再次变真时重新展开。内容始终挂载（只是收起），输入状态与引用不丢。
 */
export function AdvancedFold({ id, label = "高级", hint = "", autoOpen = false, children }) {
  const [open, setOpen] = useState(Boolean(autoOpen));
  const openRef = useRef(open);
  openRef.current = open;
  const manualRef = useRef(false);
  const detailsRef = useRef(null);
  // 在渲染里随 autoOpen 调整（同一次提交就生效，避免先画一帧旧状态）
  const [prevAutoOpen, setPrevAutoOpen] = useState(Boolean(autoOpen));
  if (prevAutoOpen !== Boolean(autoOpen)) {
    setPrevAutoOpen(Boolean(autoOpen));
    if (autoOpen) setOpen(true);
    else if (!manualRef.current && !detailsRef.current?.contains(globalThis.document?.activeElement)) setOpen(false);
  }
  return (
    <details
      ref={detailsRef}
      className="m-vb-fold"
      id={id}
      open={open}
      onToggle={(event) => {
        const next = event.currentTarget.open;
        // 与当前状态不一致：是用户点的或别处展开的，不是这里自己改的
        if (next !== openRef.current) manualRef.current = true;
        setOpen(next);
      }}
    >
      <summary>
        <ChevronRight size={15} className="m-vb-fold-chev" aria-hidden="true" />
        <span>{label}</span>
        {hint ? <span className="m-vb-muted">{hint}</span> : null}
      </summary>
      <div className="m-vb-fold-body">{children}</div>
    </details>
  );
}

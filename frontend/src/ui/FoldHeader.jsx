import React, { useEffect, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import { readFoldOpen, writeFoldOpen } from "../shared/lib/foldState.js";
import "./fold.css";

/**
 * 可折叠标题（卡片与设置分区共用）。点击标题收起 / 展开同一容器里标题以外的内容；
 * 内容只是隐藏、不卸载，所以收起不会丢失已填写的内容或中断进行中的任务。
 * 默认按 id 记住收起状态；传入 persist={false} 时仅在当次会话内生效。
 */
export function FoldHeader({
  id,
  title,
  icon: Icon,
  summary = "",
  defaultOpen = true,
  persist = true,
  autoExpandKey = "",
}) {
  const [open, setOpen] = useState(() => (persist ? readFoldOpen(id, defaultOpen) : Boolean(defaultOpen)));
  const prevAutoKeyRef = useRef(autoExpandKey);
  useEffect(() => {
    if (autoExpandKey && autoExpandKey !== prevAutoKeyRef.current) {
      setOpen(true);
    }
    prevAutoKeyRef.current = autoExpandKey;
  }, [autoExpandKey]);
  const toggle = () => {
    setOpen((current) => {
      if (persist) writeFoldOpen(id, !current);
      return !current;
    });
  };
  return (
    <div className="m-fold-h" data-open={open ? "true" : "false"}>
      <button
        type="button"
        className="m-fold-toggle"
        data-fold-toggle="true"
        onClick={toggle}
        aria-expanded={open}
        title={open ? "收起" : "展开"}
      >
        {Icon ? <Icon size={16} className="m-fold-icon" aria-hidden="true" /> : null}
        <span className="m-fold-title">{title}</span>
        <span className="m-fold-spacer" />
        {summary ? <span className="m-fold-summary" data-fold-summary="true">{summary}</span> : null}
        <ChevronRight size={16} className="m-fold-chev" aria-hidden="true" />
      </button>
    </div>
  );
}

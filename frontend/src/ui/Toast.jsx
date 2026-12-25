import React, { useEffect, useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, Info, ShieldAlert, X } from "lucide-react";
import { Button, IconButton } from "./controls/Button.jsx";

const cx = (...parts) => parts.filter(Boolean).join(" ");

const TONE_ICONS = {
  neutral: Info,
  ok: CheckCircle2,
  warn: AlertTriangle,
  bad: ShieldAlert,
};

/**
 * 提示条（支持普通胶囊、带操作按钮、可关闭、倒计时与悬停暂停）。
 * 层级由外层 `.m-toast-stack` 控制在 `--m-z-toast` (95)，永远低于急停。
 */
export function Toast({
  tone = "neutral",
  title,
  detail = null,
  actionLabel = null,
  onAction = null,
  onDismiss = null,
  dismissible = true,
  durationMs = 0,
  compact = false,
  className = "",
  ...rest
}) {
  const [paused, setPaused] = useState(false);
  const remainingRef = useRef(durationMs);
  const startedAtRef = useRef(0);
  const onDismissRef = useRef(onDismiss);

  useEffect(() => {
    onDismissRef.current = onDismiss;
  });

  useEffect(() => {
    remainingRef.current = durationMs;
  }, [durationMs]);

  useEffect(() => {
    if (!(durationMs > 0) || !onDismissRef.current || paused) return undefined;
    const wait = Math.max(0, remainingRef.current);
    startedAtRef.current = Date.now();
    const timer = window.setTimeout(() => {
      remainingRef.current = 0;
      onDismissRef.current?.();
    }, wait);
    return () => {
      window.clearTimeout(timer);
      const elapsed = Date.now() - startedAtRef.current;
      remainingRef.current = Math.max(0, remainingRef.current - elapsed);
    };
  }, [durationMs, paused]);

  const isBad = tone === "bad";
  const toneClass = tone === "ok" || tone === "warn" || tone === "bad" ? `m-toast-${tone}` : "";
  const Icon = TONE_ICONS[tone] || Info;
  const isCompact = compact || (!detail && !actionLabel && !dismissible && tone === "neutral");

  return (
    <div
      role={isBad ? "alert" : "status"}
      className={cx("m-toast", toneClass, isCompact && "m-toast-compact", className)}
      onMouseEnter={() => {
        if (durationMs > 0) setPaused(true);
      }}
      onMouseLeave={() => {
        if (durationMs > 0) setPaused(false);
      }}
      onFocus={() => {
        if (durationMs > 0) setPaused(true);
      }}
      onBlur={() => {
        if (durationMs > 0) setPaused(false);
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.defaultPrevented && dismissible && onDismiss) {
          e.preventDefault();
          e.stopPropagation();
          onDismiss();
        }
      }}
      {...rest}
    >
      {!isCompact ? <Icon className="m-toast-ic" aria-hidden="true" /> : null}
      <div className="m-toast-body">
        <div className="m-toast-title">{title}</div>
        {detail ? <div className="m-toast-detail">{detail}</div> : null}
      </div>
      {actionLabel || (dismissible && onDismiss) ? (
        <div className="m-toast-actions">
          {actionLabel && onAction ? (
            <Button variant="sec" size="sm" onClick={onAction}>
              {actionLabel}
            </Button>
          ) : null}
          {dismissible && onDismiss ? (
            <IconButton
              shape="square"
              size="sm"
              label={`关闭提示：${title}`}
              onClick={onDismiss}
            >
              <X aria-hidden="true" />
            </IconButton>
          ) : null}
        </div>
      ) : null}
      {durationMs > 0 ? (
        <span
          className="m-toast-bar"
          aria-hidden="true"
          style={{
            animationDuration: `${durationMs}ms`,
            animationPlayState: paused ? "paused" : "running",
          }}
        />
      ) : null}
    </div>
  );
}

/**
 * 常驻提示栈容器（空时保留 live region，不占位不拦截点击）。
 */
export function ToastStack({ items = [], onAction = null, onDismiss = null, className = "", ...rest }) {
  return (
    <div
      className={cx("m-ui", "m-toast-stack", className)}
      aria-label="提示"
      aria-live="polite"
      aria-relevant="additions text"
      {...rest}
    >
      {items.map((item) => (
        <Toast
          key={item.key ?? item.id}
          tone={item.tone}
          title={item.title}
          detail={item.detail}
          actionLabel={item.actionLabel}
          onAction={item.actionLabel && onAction ? () => onAction(item) : undefined}
          dismissible={item.dismissible !== false}
          onDismiss={item.dismissible !== false && onDismiss ? () => onDismiss(item.key ?? item.id) : undefined}
          durationMs={item.durationMs || 0}
          compact={item.compact}
        />
      ))}
    </div>
  );
}

import React, { useId, useState } from "react";
import { AlertTriangle, ChevronRight, Info, Loader2, OctagonAlert } from "lucide-react";

const cx = (...parts) => parts.filter(Boolean).join(" ");

export function Dot({ tone = "neutral", label = null, className = "", ...rest }) {
  const toneClass = tone === "ok" || tone === "warn" || tone === "bad" ? `m-dot-${tone}` : "";
  return (
    <span
      className={cx("m-dot", toneClass, className)}
      aria-hidden={label ? undefined : "true"}
      aria-label={label || undefined}
      role={label ? "img" : undefined}
      {...rest}
    />
  );
}

export function Pill({ tone = "neutral", dot = false, onClick = null, disabled = false, className = "", children, ...rest }) {
  const toneClass = tone === "ok" || tone === "warn" || tone === "bad" ? `m-pill-${tone}` : "";
  const classes = cx("m-pill", toneClass, className);
  const content = (
    <>
      {dot ? <Dot tone={tone} /> : null}
      <span>{children}</span>
    </>
  );
  if (typeof onClick === "function") {
    return (
      <button type="button" disabled={Boolean(disabled)} onClick={onClick} className={classes} {...rest}>
        {content}
      </button>
    );
  }
  return (
    <span className={classes} {...rest}>
      {content}
    </span>
  );
}

export function Chip({
  tone = "neutral",
  swatch = null,
  icon = null,
  active = false,
  onClick = null,
  disabled = false,
  className = "",
  children,
  ...rest
}) {
  const toneClass = tone === "ok" || tone === "warn" || tone === "bad" ? `m-chip-${tone}` : "";
  const classes = cx("m-chip", toneClass, active && "is-active", className);
  const content = (
    <>
      {swatch}
      {icon}
      <span>{children}</span>
    </>
  );
  if (typeof onClick === "function") {
    return (
      <button
        type="button"
        disabled={Boolean(disabled)}
        aria-pressed={active ? true : undefined}
        onClick={onClick}
        className={classes}
        {...rest}
      >
        {content}
      </button>
    );
  }
  return (
    <span className={classes} {...rest}>
      {content}
    </span>
  );
}

const TILE_TONES = new Set(["blue", "orange", "indigo", "green", "teal", "red", "gray"]);

export function Tile({ tone = "gray", size = "md", status = false, icon = null, className = "", children = null, ...rest }) {
  const resolvedTone = TILE_TONES.has(tone) ? tone : "gray";
  return (
    <span
      className={cx("m-tile", `m-tile-${resolvedTone}`, size === "lg" && "m-tile-lg", status && "m-tile-status", className)}
      aria-hidden="true"
      {...rest}
    >
      {icon ?? children}
    </span>
  );
}

export function Swatch({ color = null, image = null, size = "md", label = null, className = "", style = null, ...rest }) {
  const sizeClass = size === "sm" ? "m-sw-sm" : size === "lg" ? "m-sw-lg" : "";
  const mergedStyle = {
    ...(color ? { backgroundColor: color } : {}),
    ...(image ? { backgroundImage: `url("${image}")` } : {}),
    ...(style || {}),
  };
  return (
    <span
      className={cx("m-sw", sizeClass, className)}
      style={Object.keys(mergedStyle).length ? mergedStyle : undefined}
      aria-hidden={label ? undefined : "true"}
      aria-label={label || undefined}
      role={label ? "img" : undefined}
      {...rest}
    />
  );
}

export function ProgressBar({
  value = 0,
  max = 100,
  indeterminate = false,
  status = "active",
  label = "进度",
  className = "",
  ...rest
}) {
  const safeMax = max > 0 ? max : 100;
  const pct = Math.min(100, Math.max(0, (Number(value) / safeMax) * 100));
  const statusClass = status === "paused" ? "m-bar-paused" : status === "error" ? "m-bar-error" : "";
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={safeMax}
      aria-valuenow={indeterminate ? undefined : Math.round(pct)}
      className={cx("m-bar", statusClass, indeterminate && "m-bar-indet", className)}
      {...rest}
    >
      <span className="m-bar-fill" style={indeterminate ? undefined : { width: `${pct}%` }} />
    </div>
  );
}

export function Spinner({ size = "md", label = "正在加载", inline = false, className = "", ...rest }) {
  const sizeClass = size === "sm" ? "m-spinner-sm" : size === "lg" ? "m-spinner-lg" : "m-spinner-md";
  return (
    <span
      role="status"
      aria-live="polite"
      className={cx("m-spinner", sizeClass, !inline && "m-spinner-block", className)}
      {...rest}
    >
      <Loader2 className="m-spinner-ic" aria-hidden="true" />
      {label ? <span>{label}</span> : null}
    </span>
  );
}

export function Empty({ icon = null, title, detail = null, actions = null, className = "", ...rest }) {
  return (
    <div className={cx("m-empty", className)} {...rest}>
      {icon ? (
        <span className="m-empty-ic" aria-hidden="true">
          {icon}
        </span>
      ) : null}
      {title ? <b className="m-empty-title">{title}</b> : null}
      {detail ? <div>{detail}</div> : null}
      {actions ? <div className="m-empty-actions">{actions}</div> : null}
    </div>
  );
}

export function PreviewBox({
  status = "ready",
  variant = "default",
  emptyTitle = "暂无预览",
  emptyDetail = null,
  emptyIcon = null,
  loadingLabel = "正在生成预览",
  errorText = "预览生成失败",
  actions = null,
  className = "",
  children = null,
  ...rest
}) {
  const variantClass =
    variant === "big" ? "m-pv-big" : variant === "low" ? "m-pv-low" : variant === "cam" ? "m-pv-cam" : "";
  return (
    <div className={cx("m-pv", variantClass, className)} data-preview-state={status} {...rest}>
      {status === "loading" ? (
        <Spinner size="lg" label={loadingLabel} />
      ) : status === "error" ? (
        <Empty icon={<AlertTriangle />} title={errorText} actions={actions} />
      ) : status === "empty" ? (
        <Empty icon={emptyIcon} title={emptyTitle} detail={emptyDetail} actions={actions} />
      ) : (
        children
      )}
    </div>
  );
}

export function Disclosure({
  title,
  leading = null,
  summary = null,
  defaultOpen = false,
  open: controlledOpen,
  onOpenChange = null,
  // 收起时内容仍留在页面里（只隐藏），里面填到一半的字和展开状态不丢
  keepMounted = false,
  id,
  className = "",
  children,
  ...rest
}) {
  const [innerOpen, setInnerOpen] = useState(Boolean(defaultOpen));
  const isControlled = controlledOpen !== undefined;
  const open = isControlled ? Boolean(controlledOpen) : innerOpen;
  const panelId = useId();

  const toggle = () => {
    const next = !open;
    if (!isControlled) setInnerOpen(next);
    onOpenChange?.(next);
  };

  return (
    <div id={id} className={cx("m-disclosure", open && "is-open", className)} {...rest}>
      <button
        id={id ? `${id}-toggle` : undefined}
        type="button"
        className="m-disclosure-btn"
        aria-expanded={open}
        aria-controls={panelId}
        onClick={toggle}
      >
        {leading}
        <span className="m-disclosure-title">{title}</span>
        {summary ? <span className="m-disclosure-sum">{summary}</span> : null}
        <ChevronRight className="m-disclosure-chev" aria-hidden="true" />
      </button>
      {open || keepMounted ? (
        <div id={panelId} className="m-disclosure-body" hidden={!open}>
          {children}
        </div>
      ) : null}
    </div>
  );
}

export function Warn({ tone = "warn", title = null, action = null, className = "", children, ...rest }) {
  const isError = tone === "error";
  const isInfo = tone === "info";
  const Icon = isError ? OctagonAlert : isInfo ? Info : AlertTriangle;
  return (
    <div
      role={isError ? "alert" : "status"}
      className={cx("m-warn", isError && "m-warn-error", isInfo && "m-warn-info", className)}
      {...rest}
    >
      <Icon className="m-warn-ic" aria-hidden="true" />
      <div className="m-warn-body">
        {title ? <b className="m-warn-title">{title}</b> : null}
        <span>{children}</span>
      </div>
      {action ? <div className="m-warn-act">{action}</div> : null}
    </div>
  );
}

export function Steps({ total = 3, current = 0, label = "步骤进度", className = "", ...rest }) {
  const count = Math.max(1, Math.floor(total));
  return (
    <div className={cx("m-steps", className)} role="group" aria-label={label} {...rest}>
      {Array.from({ length: count }, (_, idx) => (
        <span
          key={idx}
          className={cx("m-steps-dot", idx <= current && "is-active")}
          aria-current={idx === current ? "step" : undefined}
        />
      ))}
    </div>
  );
}

export function LogBox({ className = "", children, ...rest }) {
  return (
    <pre className={cx("m-log", className)} {...rest}>
      {children}
    </pre>
  );
}

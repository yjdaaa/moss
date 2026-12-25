import React from "react";
import { ChevronLeft, Loader2, OctagonAlert } from "lucide-react";

const cx = (...parts) => parts.filter(Boolean).join(" ");

export const Button = React.forwardRef(function Button(
  {
    variant = "sec",
    size = "md",
    busy = false,
    disabled = false,
    icon = null,
    type = "button",
    className = "",
    children,
    ...rest
  },
  ref,
) {
  const variantClass =
    variant === "pri" || variant === "danger" || variant === "ghost" ? `m-btn-${variant}` : "m-btn-sec";
  const sizeClass = size === "sm" ? "m-btn-sm" : size === "big" ? "m-btn-big" : "";
  return (
    <button
      ref={ref}
      type={type}
      disabled={Boolean(disabled || busy)}
      aria-busy={busy || undefined}
      className={cx("m-btn", variantClass, sizeClass, busy && "is-busy", className)}
      {...rest}
    >
      <span className="m-btn-label">
        {icon}
        {children}
      </span>
      {busy ? (
        <span className="m-btn-spin" aria-hidden="true">
          <Loader2 className="m-spinner-ic" />
        </span>
      ) : null}
    </button>
  );
});

export const IconButton = React.forwardRef(function IconButton(
  {
    shape = "round",
    size = "md",
    active = false,
    label,
    title,
    disabled = false,
    type = "button",
    className = "",
    children,
    ...rest
  },
  ref,
) {
  const shapeClass = shape === "square" ? "m-iconbtn-square" : "m-iconbtn-round";
  const sizeClass = size === "sm" ? "m-iconbtn-sm" : "";
  return (
    <button
      ref={ref}
      type={type}
      disabled={Boolean(disabled)}
      aria-label={label}
      title={title ?? label}
      aria-pressed={active ? true : undefined}
      className={cx("m-iconbtn", shapeClass, sizeClass, active && "is-active", className)}
      {...rest}
    >
      {children}
    </button>
  );
});

export const LinkButton = React.forwardRef(function LinkButton(
  { back = false, type = "button", className = "", children, ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      className={cx("m-link", back && "m-link-back", className)}
      {...rest}
    >
      {back ? <ChevronLeft aria-hidden="true" /> : null}
      <span>{children}</span>
    </button>
  );
});

/**
 * 急停按钮（安全）：永无禁用态、永无忙碌态；固定带 data-estop 与禁选字 / 禁手势样式。
 */
export const EstopButton = React.forwardRef(function EstopButton(
  {
    id = "nav-estop",
    label = "急停",
    title = "立即发送急停（0x18）；不能替代设备实体急停开关",
    className = "",
    onClick,
    disabled: _ignoredDisabled,
    busy: _ignoredBusy,
    ...rest
  },
  ref,
) {
  return (
    <button
      ref={ref}
      type="button"
      id={id}
      data-estop="true"
      title={title}
      onClick={onClick}
      className={cx("m-estop", className)}
      {...rest}
    >
      <OctagonAlert aria-hidden="true" />
      <span>{label}</span>
    </button>
  );
});

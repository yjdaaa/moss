import React from "react";
import { Check, ChevronRight } from "lucide-react";

const cx = (...parts) => parts.filter(Boolean).join(" ");

export function Group({ label = null, note = null, className = "", cardClassName = "", children, ...rest }) {
  return (
    <section className={cx("m-group", className)} {...rest}>
      {label ? <div className="m-glabel">{label}</div> : null}
      <div className={cx("m-card", cardClassName)}>{children}</div>
      {note ? <p className="m-gnote">{note}</p> : null}
    </section>
  );
}

/**
 * 列表行。
 * - 传了 `onClick` 且未传 `trailing` 交互控件时，整行渲染为 `<button>`；
 * - 传了 `trailing`（如 Switch / Stepper / Button）时渲染为 `<div>`，避免 button 嵌套 button。
 */
export const Row = React.forwardRef(function Row(
  {
    leading = null,
    leadSize = "default",
    tile = null,
    swatch = null,
    title,
    subtitle = null,
    value = null,
    trailing = null,
    chevron = false,
    selected = false,
    danger = false,
    disabled = false,
    disabledReason = null,
    onClick = null,
    type = "button",
    className = "",
    ...rest
  },
  ref,
) {
  const isButton = typeof onClick === "function" && !trailing;
  const leadNode = tile || swatch || leading;
  const leadIndentClass = tile
    ? "m-row-has-tile"
    : swatch
      ? "m-row-has-sw"
      : leadSize === "lg"
        ? "m-row-has-lead-lg"
        : "";
  const classes = cx(
    "m-row",
    isButton && "m-row-btn",
    leadIndentClass,
    danger && "is-danger",
    disabled && "is-disabled",
    className,
  );

  const inner = (
    <>
      {leadNode}
      <span className="m-row-t">
        {title}
        {subtitle ? <small>{subtitle}</small> : null}
        {disabled && disabledReason ? <span className="m-row-reason">{disabledReason}</span> : null}
      </span>
      {value != null && value !== "" ? <span className="m-row-v m-num">{value}</span> : null}
      {trailing ? <span className="m-row-ctrl">{trailing}</span> : null}
      {selected ? <Check className="m-row-ck" aria-hidden="true" /> : null}
      {chevron ? <ChevronRight className="m-chev" aria-hidden="true" /> : null}
    </>
  );

  if (isButton) {
    return (
      <button
        ref={ref}
        type={type}
        disabled={Boolean(disabled)}
        onClick={onClick}
        className={classes}
        {...rest}
      >
        {inner}
      </button>
    );
  }

  return (
    <div ref={ref} aria-disabled={disabled || undefined} className={classes} {...rest}>
      {inner}
    </div>
  );
});

export function CardBlock({ flush = false, className = "", children, ...rest }) {
  return (
    <div className={cx("m-block", flush && "m-block-flush", className)} {...rest}>
      {children}
    </div>
  );
}

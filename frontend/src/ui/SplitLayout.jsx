import React, { useCallback, useRef } from "react";
import { LinkButton } from "./controls/Button.jsx";

const cx = (...parts) => parts.filter(Boolean).join(" ");

/**
 * 电脑宽屏（≥ 900 px）两栏布局骨架：
 * - 左栏放在带 key 的右栏之外，切换右栏内容时左栏不重建，搜索词与滚动位置自然保留；
 * - 左栏粘滞置顶并独立溢出滚动，绝不随右栏内容滚走；
 * - 支持 fullWidth（如立体看看占满整宽）。
 */
export function SplitLayout({
  title,
  navLabel = "",
  nav,
  fullWidth = false,
  className = "",
  children,
  ...rest
}) {
  return (
    <div
      className={cx("m-split", fullWidth && "is-full", className)}
      data-split="true"
      {...rest}
    >
      <div className="m-split-in">
        {!fullWidth ? (
          <aside className="m-split-side" aria-label={navLabel || title}>
            {title ? <h1 className="m-split-h1">{title}</h1> : null}
            {nav}
          </aside>
        ) : null}
        <main className="m-split-body">{children}</main>
      </div>
    </div>
  );
}

/**
 * 左栏导航容器：提供键盘上下方向键、Home / End 在可点导航项之间快速走焦点（输入框内不拦截）。
 */
export function SplitNavList({ label = "", className = "", children, ...rest }) {
  const ref = useRef(null);

  const handleKeyDown = useCallback((event) => {
    if (event.isComposing || event.keyCode === 229) return;
    const tag = event.target?.tagName?.toUpperCase?.() || "";
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const container = ref.current;
    if (!container) return;
    const items = [...container.querySelectorAll('button.m-split-item:not(:disabled)')];
    if (items.length === 0) return;
    const idx = items.indexOf(event.target);
    let nextIdx = 0;
    if (event.key === "ArrowDown") {
      nextIdx = idx < 0 ? 0 : (idx + 1) % items.length;
    } else if (event.key === "ArrowUp") {
      nextIdx = idx <= 0 ? items.length - 1 : idx - 1;
    } else if (event.key === "Home") {
      nextIdx = 0;
    } else if (event.key === "End") {
      nextIdx = items.length - 1;
    }
    event.preventDefault();
    items[nextIdx]?.focus();
  }, []);

  return (
    <nav
      ref={ref}
      aria-label={label || undefined}
      className={cx("m-split-nav", className)}
      onKeyDown={handleKeyDown}
      {...rest}
    >
      {children}
    </nav>
  );
}

/**
 * 左栏导航项：
 * - status: "off"（默认浅灰圆图标） | "on"（已连接蓝底白图标） | "bad"（报警/待确认停稳红底白图标）
 * - swatch: 46 px 真实材质小图 URL（传 swatch 时渲染圆角方图而非圆图标）
 * - plain: 底部纯文字动作项（添加、导入导出、校准）
 */
export const SplitNavItem = React.forwardRef(function SplitNavItem(
  {
    icon = null,
    swatch = null,
    title,
    subtitle = null,
    status = "off",
    active = false,
    plain = false,
    disabled = false,
    onClick = null,
    className = "",
    ...rest
  },
  ref,
) {
  const statusClass = status === "on" ? "is-on" : status === "bad" ? "is-bad" : "";
  return (
    <button
      ref={ref}
      type="button"
      disabled={Boolean(disabled)}
      aria-current={active ? "page" : undefined}
      onClick={onClick}
      className={cx(
        "m-split-item",
        statusClass,
        active && "is-active",
        plain && "is-plain",
        className,
      )}
      {...rest}
    >
      {swatch ? (
        <span
          className="m-split-swatch m-sw"
          style={{ backgroundImage: `url("${swatch}")` }}
          aria-hidden="true"
        />
      ) : icon ? (
        <span className={plain ? "m-split-plain-ic" : "m-split-ic"} aria-hidden="true">
          {icon}
        </span>
      ) : null}
      {plain ? (
        <span className="m-split-plain-tx">{title}</span>
      ) : (
        <span className="m-split-tx">
          <b className="m-split-title">{title}</b>
          {subtitle ? <span className="m-split-sub">{subtitle}</span> : null}
        </span>
      )}
    </button>
  );
});

/**
 * 右栏页头：第二层页面无返回链接，标题为 26 号右栏标题；更深页面传 backLabel 与 onBack 保留返回链接。
 */
export function SplitPaneHeader({
  title,
  subtitle = null,
  backLabel = "",
  onBack = null,
  backTestId = undefined,
  actions = null,
  leading = null,
  className = "",
}) {
  return (
    <header className={cx("m-split-head", className)}>
      {backLabel && onBack ? (
        <div className="m-page-back m-split-back">
          <LinkButton back onClick={onBack} data-testid={backTestId}>
            {backLabel}
          </LinkButton>
        </div>
      ) : null}
      <div className="m-split-head-row">
        {leading ? <div className="m-split-head-lead">{leading}</div> : null}
        <div className="m-split-head-grow">
          <h2 className="m-split-h2">{title}</h2>
          {subtitle ? <p className="m-split-head-sub">{subtitle}</p> : null}
        </div>
        {actions ? <div className="m-split-head-acts">{actions}</div> : null}
      </div>
    </header>
  );
}

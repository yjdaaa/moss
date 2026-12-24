import React, { useLayoutEffect, useRef } from "react";
import { Zap, Cpu, Radio, OctagonAlert, ShieldCheck, ChevronsUp, ChevronsDown, FlaskConical, KeyRound, Settings } from "lucide-react";
import { topVoicePills } from "../state/mcpStatus.js";
import { hardwarePillView } from "../state/hardwareStatus.js";
import { formatDryRunBannerText } from "../laserBenchPrompt.js";
import { useHasAuthToken } from "../useHasAuthToken.js";

// 顶栏（技术书 §9.5.5 B）：页面标题 + 硬件状态 + 小智四态 + 审批（仅桌面端）+ 常驻急停。

const PAGE_TITLES = {
  "/": "雕刻工作台",
  "/draw": "创作画板",
  "/material-lab": "材料实验室",
  "/twin": "数字孪生舱",
  "/ai": "AI 中心",
  "/camera": "摄像头",
  "/voice": "语音中心",
};

const PILL_TONE_CLASS = {
  ok: "ob-pill--ok",
  info: "ob-pill--info",
  warn: "ob-pill--warn",
  bad: "ob-pill--bad",
  off: "ob-pill--off",
};

/** 手机上底部导航只放页面，偏好设置与配对放到顶栏急停左边的小图标。 */
function PhoneTopActions({ onSettingsClick, onAuthClick }) {
  const hasToken = useHasAuthToken();
  return (
    <div className="ob-top-phone-actions">
      <button type="button" className="ob-top-icon" id="nav-settings" onClick={onSettingsClick} aria-label="偏好设置">
        <Settings size={18} aria-hidden="true" />
      </button>
      {onAuthClick ? (
        <button
          type="button"
          className={`ob-top-icon${hasToken ? " is-ok" : ""}`}
          id="nav-auth"
          onClick={onAuthClick}
          aria-label={hasToken ? "授权已通" : "配对认证"}
        >
          {hasToken ? <ShieldCheck size={18} aria-hidden="true" /> : <KeyRound size={18} aria-hidden="true" />}
        </button>
      ) : null}
    </div>
  );
}

export function Navbar({
  currentPath,
  onNavigate,
  onHardwareClick = null,
  onMcpClick = null,
  mcpClickHint = "点击打开语音中心",
  connectionStatus,
  mcpStatus,
  voiceStatus,
  onEmergencyStop,
  showApprovals = false,
  approvalCount = 0,
  onApprovalsClick,
  updateNotice = null,
  dryRunStatus = null,
  onDryRunClick = null,
  compact = false,
  onToggleCompact,
  phoneActions = null,
}) {
  const pageTitle = PAGE_TITLES[currentPath] || PAGE_TITLES["/"];
  const voicePills = topVoicePills(mcpStatus, voiceStatus);
  const hardware = hardwarePillView(connectionStatus);
  const dryRunBannerText = formatDryRunBannerText(dryRunStatus);
  const headerRef = useRef(null);

  // 顶栏实际高度写进 CSS 变量 --ob-top-h，页面里的吸顶元素（如语音中心标签栏）贴在它下面；
  // 头部实测视口下边缘写进 --ob-top-bottom（随尺寸变化与滚动同步），供固定定位的顶部醒目横幅避让顶栏、窄屏顶部导航条与急停按钮；
  // 宽屏收起为右上角悬浮胶囊（position: fixed）时不占整行高度（--ob-top-h 设为 0px），并将实测胶囊宽度写入 --ob-compact-top-w；
  // ≤ 900px 窄屏自动退回常规顶栏，照常记录真实高度以确保滚动避让与吸顶标签不重叠。
  useLayoutEffect(() => {
    const element = headerRef.current;
    if (!element) return undefined;
    let rafId = 0;
    let lastBottom = -1;
    const syncBottom = () => {
      rafId = 0;
      const bottom = Math.max(0, Math.ceil(element.getBoundingClientRect().bottom));
      if (bottom !== lastBottom) {
        lastBottom = bottom;
        document.documentElement.style.setProperty("--ob-top-bottom", `${bottom}px`);
      }
    };
    const apply = () => {
      const floating =
        compact
        && typeof window !== "undefined"
        && typeof window.getComputedStyle === "function"
        && window.getComputedStyle(element).position === "fixed";
      const h = floating ? 0 : element.offsetHeight;
      document.documentElement.style.setProperty("--ob-top-h", `${h}px`);
      if (floating) {
        const w = Math.max(248, Math.ceil(element.offsetWidth + 28));
        document.documentElement.style.setProperty("--ob-compact-top-w", `${w}px`);
      } else {
        document.documentElement.style.removeProperty("--ob-compact-top-w");
      }
      syncBottom();
    };
    const onScroll = () => {
      if (rafId) return;
      if (typeof window !== "undefined" && typeof window.requestAnimationFrame === "function") {
        rafId = window.requestAnimationFrame(syncBottom);
      } else {
        syncBottom();
      }
    };
    apply();
    if (typeof window !== "undefined") {
      window.addEventListener("resize", apply);
      window.addEventListener("scroll", onScroll, { capture: true, passive: true });
    }
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(apply) : null;
    observer?.observe(element);
    // 侧栏换行或在手机 / 电脑布局间切换都会挪动顶栏
    const sideNav = typeof document !== "undefined" ? document.querySelector(".ob-side") : null;
    if (sideNav) observer?.observe(sideNav);
    return () => {
      if (rafId && typeof window !== "undefined" && typeof window.cancelAnimationFrame === "function") {
        window.cancelAnimationFrame(rafId);
      }
      observer?.disconnect();
      if (typeof window !== "undefined") {
        window.removeEventListener("resize", apply);
        window.removeEventListener("scroll", onScroll, true);
      }
    };
  }, [compact]);

  const hardwareToneClass =
    hardware.tone === "ok"
      ? "ob-pill--ok online"
      : hardware.tone === "warn"
        ? "ob-pill--warn offline"
        : hardware.tone === "bad"
          ? "ob-pill--bad offline"
          : "ob-pill--off offline";

  return (
    <header className={`ob-top${compact ? " ob-top--compact" : ""}`} ref={headerRef} data-compact={compact ? "true" : "false"}>
      <h1 className="ob-title">{pageTitle}</h1>
      <div className="ob-top-spacer" />
      {/* 放不下时只在这一段内部换行，标题、急停与收起按钮始终钉在首行 */}
      <div className="ob-top-flow">
        {dryRunBannerText && (
          onDryRunClick ? (
            <button
              type="button"
              className="ob-pill ob-pill--warn"
              id="nav-dry-run-badge"
              role="status"
              onClick={onDryRunClick}
              title="当前处于真机空跑模式（后端强制不出光与限速），点击可前往「AI 中心」关闭"
            >
              <FlaskConical size={13} aria-hidden="true" />
              <span>{dryRunBannerText}</span>
            </button>
          ) : (
            <div className="ob-pill ob-pill--warn" id="nav-dry-run-badge" role="status">
              <FlaskConical size={13} aria-hidden="true" />
              <span>{dryRunBannerText}</span>
            </div>
          )
        )}
        {updateNotice}
        <div className="ob-top-page-actions" id="ob-top-page-actions" />

        <div className="ob-top-status-cluster" role="group" aria-label="雕刻机、内置服务与小智状态">
          <button
            type="button"
            onClick={() => (onHardwareClick ? onHardwareClick() : onNavigate("/"))}
            className={`ob-pill conn-pill ${hardwareToneClass}`}
            title={hardware.title}
            aria-haspopup={onHardwareClick ? "dialog" : undefined}
            id="nav-hardware-status"
          >
            <Zap size={13} aria-hidden="true" />
            <span>{hardware.text}</span>
          </button>

          {voicePills.map((pill) => {
            const Icon = pill.kind === "service" ? Cpu : Radio;
            const toneClass = PILL_TONE_CLASS[pill.tone] || "ob-pill--off";
            const pillTitle = onMcpClick
              ? pill.key === "unconfigured"
                ? "点击配置官方小智与 MCP 接入点"
                : `${pill.title}（${mcpClickHint}）`
              : pill.key === "unconfigured"
                ? "官方小智 MCP 接入点未配置（桌面端在语音中心填写，独立服务端在偏好设置填写）"
                : pill.title;
            return onMcpClick ? (
              <button
                key={pill.id}
                type="button"
                onClick={() => onMcpClick(pill.kind)}
                className={`ob-pill conn-pill mcp-pill--${pill.key} ${toneClass}`}
                title={pillTitle}
                id={pill.id}
                data-state={pill.key}
              >
                <Icon size={13} aria-hidden="true" />
                <span>{pill.text}</span>
              </button>
            ) : (
              <div
                key={pill.id}
                className={`ob-pill conn-pill mcp-pill--${pill.key} ${toneClass}`}
                title={pillTitle}
                id={pill.id}
                data-state={pill.key}
              >
                <Icon size={13} aria-hidden="true" />
                <span>{pill.text}</span>
              </div>
            );
          })}

          {showApprovals && (
            <button
              type="button"
              className={`ob-pill approval-pill ${approvalCount > 0 ? "ob-pill--bad" : "ob-pill--off"}`}
              onClick={onApprovalsClick}
              id="nav-approvals"
              title={approvalCount > 0 ? `${approvalCount} 个加工请求等待在本机批准` : "当前没有待批准的请求"}
            >
              <ShieldCheck size={13} aria-hidden="true" />
              <span>审批</span>
              {approvalCount > 0 && (
                <span className="approval-count" aria-label={`${approvalCount} 个待批准`}>{approvalCount}</span>
              )}
            </button>
          )}
        </div>
      </div>

      {phoneActions ? <PhoneTopActions {...phoneActions} /> : null}

      <button
        type="button"
        className="ob-estop"
        onClick={onEmergencyStop}
        id="nav-estop"
        title="向当前页面正在下发的任务请求 0x18 软件复位（与工作台急停为同一动作）；不能替代控制器硬件急停"
      >
        <OctagonAlert size={16} aria-hidden="true" />
        <span>急停 0x18</span>
      </button>

      {onToggleCompact && (
        <button
          type="button"
          className="ob-top-toggle"
          onClick={onToggleCompact}
          id="top-compact-toggle"
          aria-pressed={compact}
          title={compact ? "展开顶栏" : "收起顶栏为右上角悬浮胶囊（释放顶部空间，急停按钮不变）"}
          aria-label={compact ? "展开顶栏" : "精简顶栏"}
        >
          {compact ? <ChevronsDown size={15} aria-hidden="true" /> : <ChevronsUp size={15} aria-hidden="true" />}
        </button>
      )}
    </header>
  );
}

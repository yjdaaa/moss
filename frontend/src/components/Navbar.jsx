import React, { useLayoutEffect, useRef } from "react";
import { Zap, Radio, OctagonAlert, ShieldCheck, ChevronsUp, ChevronsDown, FlaskConical } from "lucide-react";
import { mcpPillState } from "../state/mcpStatus.js";
import { hardwarePillView } from "../state/hardwareStatus.js";
import { formatDryRunBannerText } from "../laserBenchPrompt.js";

// 顶栏（技术书 §9.5.5 B）：页面标题 + 硬件状态 + 小智四态 + 审批（仅桌面端）+ 常驻急停。

const PAGE_TITLES = {
  "/": "雕刻工作台",
  "/draw": "创作画板",
  "/material-lab": "材料实验室",
  "/twin": "数字孪生舱",
  "/camera": "摄像头",
  "/voice": "语音中心",
};

const MCP_PILL_CLASS = {
  unconfigured: "ob-pill--off",
  disconnected: "ob-pill--bad",
  waiting_device: "ob-pill--warn",
  connected: "ob-pill--info",
};

export function Navbar({
  currentPath,
  onNavigate,
  onHardwareClick = null,
  onMcpClick = null,
  connectionStatus,
  mcpStatus,
  voiceStatus,
  onEmergencyStop,
  showApprovals = false,
  approvalCount = 0,
  onApprovalsClick,
  hideStatusPills = false,
  updateNotice = null,
  dryRunStatus = null,
  onDryRunClick = null,
  compact = false,
  onToggleCompact,
}) {
  const pageTitle = PAGE_TITLES[currentPath] || PAGE_TITLES["/"];
  const mcpPill = mcpPillState(mcpStatus, voiceStatus);
  const pillClass = MCP_PILL_CLASS[mcpPill.key];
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
      {dryRunBannerText && (
        onDryRunClick ? (
          <button
            type="button"
            className="ob-pill ob-pill--warn"
            id="nav-dry-run-badge"
            role="status"
            onClick={onDryRunClick}
            title="当前处于真机空跑模式（后端强制不出光与限速），点击可前往语音中心「AI 联调与测试」关闭"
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

      {!hideStatusPills && (
        <div className="ob-top-status-cluster" role="group" aria-label="系统与硬件状态">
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

          {onMcpClick ? (
            <button
              type="button"
              onClick={onMcpClick}
              className={`ob-pill conn-pill mcp-pill--${mcpPill.key} ${pillClass}`}
              title={
                mcpPill.key === "unconfigured"
                  ? "点击配置小智语音与 MCP 接入点"
                  : `小智 MCP 网关：${mcpPill.label}${mcpStatus?.client_info ? ` · ${mcpStatus.client_info}` : ""}${mcpStatus?.endpoint ? ` · ${mcpStatus.endpoint}` : ""}（点击查看设置）`
              }
              id="nav-mcp-status"
              data-state={mcpPill.key}
            >
              <Radio size={13} aria-hidden="true" />
              <span>{mcpPill.text}</span>
            </button>
          ) : (
            <div
              className={`ob-pill conn-pill mcp-pill--${mcpPill.key} ${pillClass}`}
              title={
                mcpPill.key === "unconfigured"
                  ? "小智 MCP 网关未配置（桌面端在语音中心填写接入点，独立服务端在偏好设置填写）"
                  : `小智 MCP 网关：${mcpPill.label}${mcpStatus?.client_info ? ` · ${mcpStatus.client_info}` : ""}${mcpStatus?.endpoint ? ` · ${mcpStatus.endpoint}` : ""}`
              }
              id="nav-mcp-status"
              data-state={mcpPill.key}
            >
              <Radio size={13} aria-hidden="true" />
              <span>{mcpPill.text}</span>
            </div>
          )}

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
      )}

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

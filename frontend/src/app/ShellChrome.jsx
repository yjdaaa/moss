import React, { useLayoutEffect, useRef } from "react";
import { Cpu, Home, Layers, OctagonX, PenTool, Search, Settings } from "lucide-react";
import { usePhoneLandscape, useTabletLayout } from "../shared/lib/phoneLayout.js";
import { MossEye } from "../ui/MossEye.jsx";
import { formatDryRunBannerText } from "../shared/device/laserBenchPrompt.js";
import { externalMachineBusyReason, hardwarePillView, isExternalMachineBusy } from "../state/hardwareStatus.js";
import { globalEyeSensorView } from "../shared/voice/voiceState.js";
import { Button, Dot, EstopButton, IconButton, LinkButton, Pill } from "../ui/index.js";
import { useSlidingIndicator } from "../ui/useSlidingIndicator.js";
import { TABS, routeLabel } from "./routes.js";

const TAB_ICONS = Object.freeze({
  home: Home,
  draw: PenTool,
  materials: Layers,
  device: Cpu,
  settings: Settings,
});

const PHONE_TOP_TITLES = Object.freeze({
  home: "想刻点什么？",
  draw: "画板",
  materials: "材料",
  device: "设备",
  settings: "设置",
});

/**
 * 根据真实连接状态与在途任务列表推导顶栏状态胶囊文案与色阶。
 * 遵循安全诚实原则：状态未知绝不显示“已连接”，报警/待停稳/外部占用如实提示。
 */
function deriveShellHardwarePill({ connectionStatus, pillStatus, activeJobs = [] } = {}) {
  const base = hardwarePillView(pillStatus ?? connectionStatus);
  const jobs = Array.isArray(activeJobs) ? activeJobs : [];
  const unknownJob = jobs.find((j) => j?.stateUnknown);
  const runningJob = jobs.find((j) => j && !j.stateUnknown);

  if (unknownJob) {
    return {
      text: "等你确认停稳",
      dotTone: "bad",
      pillTone: "neutral",
      title: `${base.title}；存在停机结果未确认的任务`,
    };
  }
  if (runningJob) {
    const text = runningJob.framing
      ? "正在走边框"
      : runningJob.percent !== null && runningJob.percent !== undefined
        ? `正在雕刻 ${runningJob.percent}%`
        : "正在雕刻";
    return {
      text,
      dotTone: "warn",
      pillTone: "neutral",
      title: base.title,
    };
  }
  if (pillStatus?.connected === null) {
    return {
      text: "状态未知",
      dotTone: "warn",
      pillTone: "neutral",
      title: base.title,
    };
  }
  if (connectionStatus?.connected) {
    const live = connectionStatus.liveStatus;
    if (live?.state === "Alarm") {
      return { text: "雕刻机报警", dotTone: "bad", pillTone: "neutral", title: base.title };
    }
    if (isExternalMachineBusy(connectionStatus, false)) {
      return {
        text: "雕刻机忙碌中",
        dotTone: "warn",
        pillTone: "neutral",
        title: externalMachineBusyReason(connectionStatus),
      };
    }
    if (String(live?.state || "").startsWith("Hold")) {
      return { text: "雕刻机暂停中", dotTone: "warn", pillTone: "neutral", title: base.title };
    }
    if (String(live?.state || "").startsWith("Door")) {
      return { text: "安全门已开", dotTone: "warn", pillTone: "neutral", title: base.title };
    }
    return { text: "雕刻机已连接", dotTone: "ok", pillTone: "neutral", title: base.title };
  }
  return { text: "未连接雕刻机", dotTone: "neutral", pillTone: "neutral", title: base.title };
}

/**
 * 新外壳顶栏（电脑端：标志 + 五页签 + 按需提醒 + 状态胶囊 + 急停；手机端：标题/返回 + 急停，下方状态行）。
 * 【安全】顶栏不设 transform / filter / backdrop-filter / z-index，避免截断 #nav-estop 层级。
 */
export function ShellTopBar({
  activeTab = "home",
  homeTitle = "",
  parentPath = null,
  phone = false,
  onNavigate,
  onGoUp,
  onPreload,
  onHardwareClick,
  onOpenSearch = null,
  run = null,
  onEmergencyStop,
  connectionStatus,
  pillStatus,
  mcpStatus,
  voiceStatus,
  activeJobs = [],
  dryRunStatus = null,
  onDryRunClick = null,
  approvalsEnabled = false,
  approvalCount = 0,
  onApprovalsClick = null,
  aiPreviewWaiting = 0,
  onOpenAiPreview = null,
  hasUpdate = false,
  hasEmergency = false,
}) {
  const headerRef = useRef(null);
  const statusRowRef = useRef(null);
  const tabRefs = useRef({});
  const phoneLandscape = usePhoneLandscape();
  const tablet = useTabletLayout();
  const activeDesktopTab = !phone && TABS.some((tab) => tab.id === activeTab) ? activeTab : null;
  const { containerRef: tabsRef, indicatorRef: tabIndicatorRef } = useSlidingIndicator({
    activeKey: activeDesktopTab,
    getActiveElement: () => (activeDesktopTab ? tabRefs.current[activeDesktopTab] : null),
    layoutSignature: `${phone ? "phone" : tablet ? "tablet" : "desk"}:${hasUpdate ? 1 : 0}`,
  });

  // 实时同步 --ob-top-h / --ob-top-bottom，供提示栈 #alert-stack 与旧页面吸顶区精准避让顶栏与急停
  useLayoutEffect(() => {
    const headerEl = headerRef.current;
    if (!headerEl || typeof document === "undefined") return undefined;
    let rafId = 0;
    const sync = () => {
      rafId = 0;
      const headRect = headerEl.getBoundingClientRect();
      const statusRect = statusRowRef.current?.getBoundingClientRect?.();
      const totalHeight = Math.ceil(headRect.height + (statusRect ? statusRect.height : 0));
      const bottom = Math.max(
        Math.ceil(headRect.bottom),
        statusRect ? Math.ceil(statusRect.bottom) : 0,
      );
      document.documentElement.style.setProperty("--ob-top-h", `${Math.max(0, totalHeight)}px`);
      document.documentElement.style.setProperty("--ob-top-bottom", `${Math.max(0, bottom)}px`);
    };
    const schedule = () => {
      if (rafId) return;
      if (typeof window !== "undefined" && typeof window.requestAnimationFrame === "function") {
        rafId = window.requestAnimationFrame(sync);
      } else {
        sync();
      }
    };
    sync();
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(schedule) : null;
    observer?.observe(headerEl);
    if (statusRowRef.current) observer?.observe(statusRowRef.current);
    if (typeof window !== "undefined") {
      window.addEventListener("resize", schedule);
    }
    return () => {
      if (rafId && typeof window !== "undefined" && typeof window.cancelAnimationFrame === "function") {
        window.cancelAnimationFrame(rafId);
      }
      observer?.disconnect();
      if (typeof window !== "undefined") {
        window.removeEventListener("resize", schedule);
      }
    };
  }, [phone, phoneLandscape, tablet, parentPath]);

  const eye = globalEyeSensorView({
    mcpStatus,
    voiceStatus,
    approvalCount,
    connectionStatus,
    activeJobs,
  });
  const hardware = deriveShellHardwarePill({ connectionStatus, pillStatus, activeJobs });
  const hardwareClick = run?.available ? run.open : onHardwareClick;
  const hardwareText = run?.available ? run.text : hardware.text;
  const hardwareTitle = run?.available ? "查看任务和设备连接" : hardware.title;
  const dotTone = run?.stale || hasEmergency ? "bad" : hardware.dotTone;
  const dryRunText = formatDryRunBannerText(dryRunStatus);
  const searchShortcutLabel =
    typeof navigator !== "undefined" && /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent || "")
      ? "⌘ K"
      : "Ctrl K";

  const flags = (
    <>
      {dryRunText ? (
        <Pill
          tone="warn"
          id="nav-dry-run-badge"
          role="status"
          title={dryRunText}
          onClick={onDryRunClick}
        >
          空跑，不出光
        </Pill>
      ) : null}
      {approvalsEnabled && approvalCount > 0 ? (
        <Pill
          tone="bad"
          id="nav-approvals"
          onClick={onApprovalsClick}
          title={`${approvalCount} 个请求等待在本机批准`}
        >
          {approvalCount} 个请求等你同意
        </Pill>
      ) : null}
      {approvalsEnabled && aiPreviewWaiting > 0 && approvalCount === 0 ? (
        <Pill
          tone="warn"
          id="nav-ai-preview"
          onClick={onOpenAiPreview}
          title="有小智 / AI 生成的预览等待你查看确认"
        >
          有预览等你确认
        </Pill>
      ) : null}
    </>
  );

  if (phone) {
    const title = activeTab === "home" && homeTitle ? homeTitle : (PHONE_TOP_TITLES[activeTab] || "MOSS");
    const statusButton = (
      <button
        type="button"
        className="m-phone-status-btn"
        id="nav-hardware-status"
        title={hardwareTitle}
        aria-haspopup="dialog"
        onClick={hardwareClick}
      >
        <Dot tone={dotTone} />
        <span className="m-num">{hardwareText}</span>
      </button>
    );
    const phoneSearchButton = onOpenSearch ? (
      <IconButton id="nav-search" data-testid="top-search-btn" className="m-top-search-phone" label="搜索" onClick={onOpenSearch}>
        <Search aria-hidden="true" />
      </IconButton>
    ) : null;
    if (phoneLandscape) {
      const item = run?.single;
      const quickStop = item && (item.framing ? item.canControlFraming : item.canCancel);
      return (
        <header className="m-top" ref={headerRef} data-estop-anchor="true">
          {parentPath ? (
            <LinkButton back onClick={onGoUp} data-testid="phone-back-btn">
              {routeLabel(parentPath)}
            </LinkButton>
          ) : (
            <h1 className="m-top-phone-title">{title}</h1>
          )}
          {statusButton}
          {quickStop && <Button id="job-progress-pill-cancel" disabled={run.state.busy}
            onClick={() => item.framing ? run.state.controlFraming(item, "stop_framing") : run.state.cancel(item)}>停止</Button>}
          {(item?.canEstop || run?.external) && (
            <IconButton id="job-progress-pill-estop" data-estop="true" className="m-run-quick" label="只急停这台"
              onClick={() => item ? run.estop(item) : run.estopExternal()}><OctagonX /></IconButton>
          )}
          <span className="m-top-spacer" aria-hidden="true" />
          <div className="m-top-flags">{flags}</div>
          {/* 横放只有一行：有任务在跑时先让位给状态、停止和急停 */}
          {item || run?.external || activeJobs.length > 0 ? null : phoneSearchButton}
          <EstopButton id="nav-estop" onClick={onEmergencyStop} />
        </header>
      );
    }
    return (
      <>
        <header className="m-top" ref={headerRef} data-estop-anchor="true">
          {parentPath ? (
            <>
              <LinkButton back onClick={onGoUp} data-testid="phone-back-btn">
                {routeLabel(parentPath)}
              </LinkButton>
              <span className="m-top-spacer" aria-hidden="true" />
            </>
          ) : (
            <h1 className="m-top-phone-title">{title}</h1>
          )}
          {phoneSearchButton}
          <EstopButton id="nav-estop" onClick={onEmergencyStop} />
        </header>
        <div className="m-phone-status" ref={statusRowRef}>
          {statusButton}
          <span className="m-top-spacer" aria-hidden="true" />
          {flags}
        </div>
      </>
    );
  }

  return (
    <header className="m-top" ref={headerRef} data-estop-anchor="true">
      <div className="m-top-l">
        <button
          type="button"
          className="m-brand"
          onClick={() => onNavigate?.("/")}
          title={`返回首页 · ${eye.label}`}
        >
          <span
            className="m-brand-eye moss-eye-sensor"
            data-eye-state={eye.visualState}
            data-hardware-state={eye.hardwareState}
            aria-hidden="true"
          >
            <MossEye state={eye.visualState} level={eye.level} hardware={eye.hardwareState} size="sm" />
          </span>
          <span>MOSS</span>
        </button>
      </div>

      <nav ref={tabsRef} className="m-ftabs" aria-label="主导航">
        <span ref={tabIndicatorRef} className="m-slide-ind" aria-hidden="true" />
        {TABS.map((tab) => {
          const active = activeTab === tab.id;
          return (
            <button
              key={tab.id}
              ref={(el) => {
                tabRefs.current[tab.id] = el;
              }}
              type="button"
              className="m-ftab"
              aria-current={active ? "page" : undefined}
              onClick={() => onNavigate?.(tab.path)}
              onMouseEnter={() => onPreload?.(tab.path)}
              onFocus={() => onPreload?.(tab.path)}
              onPointerDown={() => onPreload?.(tab.path)}
            >
              <span>{tab.label}</span>
              {tab.id === "settings" && hasUpdate ? (
                <span className="m-tab-dot" aria-label="有可用更新" />
              ) : null}
            </button>
          );
        })}
      </nav>

      <div className="m-top-r">
        {dryRunText || (approvalsEnabled && (approvalCount > 0 || aiPreviewWaiting > 0)) ? (
          <div className="m-top-flags">{flags}</div>
        ) : null}
        {onOpenSearch ? (
          <button
            type="button"
            id="nav-search"
            data-testid="top-search-btn"
            className="m-top-search"
            onClick={onOpenSearch}
            title={tablet ? "搜索作品、材料与设置" : `搜索作品、材料与设置（${searchShortcutLabel}）`}
            aria-label={tablet ? "搜索" : `搜索（${searchShortcutLabel}）`}
          >
            <Search aria-hidden="true" />
            <span>搜索</span>
            {tablet ? null : <kbd>{searchShortcutLabel}</kbd>}
          </button>
        ) : null}
        <Pill
          id="nav-hardware-status"
          tone={hardware.pillTone}
          title={hardwareTitle}
          aria-haspopup="dialog"
          onClick={hardwareClick}
        >
          <span className="m-pill-inner">
            <Dot tone={dotTone} />
            <span className="m-num">{hardwareText}</span>
          </span>
        </Pill>
        <EstopButton id="nav-estop" onClick={onEmergencyStop} />
      </div>
    </header>
  );
}

/** 手机底部五格导航（软键盘弹出时由 html.is-keyboard-open 自动隐藏）。 */
export function PhoneTabBar({ activeTab = "home", onNavigate, onPreload, hasUpdate = false }) {
  return (
    <nav className="m-tabbar" aria-label="主导航" data-testid="phone-tabbar">
      {TABS.map((tab) => {
        const Icon = TAB_ICONS[tab.id] || Home;
        const active = activeTab === tab.id;
        return (
          <button
            key={tab.id}
            type="button"
            className="m-tabbar-item"
            aria-current={active ? "page" : undefined}
            onClick={() => onNavigate?.(tab.path)}
            onPointerDown={() => onPreload?.(tab.path)}
          >
            <Icon aria-hidden="true" />
            <span>{tab.label}</span>
            {tab.id === "settings" && hasUpdate ? (
              <span className="m-tabbar-badge" aria-label="有可用更新" />
            ) : null}
          </button>
        );
      })}
    </nav>
  );
}

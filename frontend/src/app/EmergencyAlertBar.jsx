import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AlertTriangle, ChevronDown, ChevronUp, OctagonAlert, Wind } from "lucide-react";
import { Button, Toast } from "../ui/index.js";
import { EMERGENCY_KINDS, emergencyAnnouncementKey } from "../shared/alerts/emergencyAlerts.js";
import "./emergencyAlertBar.css";

const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

/** 换条或危险升级后同位置主按钮的防误点保护时长（毫秒），避免连点误确认。 */
export const EMERGENCY_SWAP_GUARD_MS = 650;
/** 触发红条动作前通知临时下拉菜单（Picker）收起的窗口事件。 */
export const EMERGENCY_ACTION_EVENT = "moss:emergency-action";

const KIND_ICON = {
  [EMERGENCY_KINDS.HALT]: OctagonAlert,
  [EMERGENCY_KINDS.AIR_OFF]: Wind,
  [EMERGENCY_KINDS.ALARM]: AlertTriangle,
};

function renderItemAction({
  item,
  isPrimary,
  busyId,
  swapGuarded,
  unlockDisabled,
  unlockDisabledReason,
  onAction,
}) {
  const isAlarm = item.kind === EMERGENCY_KINDS.ALARM;
  const isBusy = busyId === item.id;
  const anyBusy = Boolean(busyId);
  if (!isAlarm && !item.canConfirm) {
    return (
      <span className="m-emg-readonly" data-testid={isPrimary ? "emergency-primary-readonly" : undefined}>
        {item.readonlyHint || "请在电脑端确认"}
      </span>
    );
  }
  const disabled = anyBusy || swapGuarded || (isAlarm && Boolean(unlockDisabled));
  return (
    <Button
      size="sm"
      variant="danger"
      busy={isBusy}
      disabled={disabled}
      title={isAlarm && unlockDisabled && unlockDisabledReason ? unlockDisabledReason : undefined}
      data-testid={isPrimary ? "emergency-primary-action" : "emergency-item-action"}
      data-alert-id={item.id}
      data-swap-guard={swapGuarded ? "true" : undefined}
      onClick={() => {
        if (disabled) return;
        onAction?.(item);
      }}
    >
      {item.actionLabel}
    </Button>
  );
}

/**
 * 全站唯一顶部紧急提醒红条（Portal 挂载于 body，位于常规弹层与遮罩之上、顶栏急停与补位急停之下）：
 * - 不提供关闭叉号、按 Esc 绝不消失；
 * - 出现/消失不抢输入焦点；处理完一条后焦点击留红条且触发 650ms 防连点保护，避免误触顶上来的下一条；
 * - 读屏 live 区域仅在最急条 id 变化时更新一次，计数变化不反复播报；
 * - 实时量测收起态条高写入 `--m-emergency-bar-h` 并通知 DialogEstop 更新 `--estop-safe-top`。
 */
export function EmergencyAlertBar({
  items = [],
  busyId = "",
  errorsById = {},
  unlockNotice = null,
  unlockDisabled = false,
  unlockDisabledReason = "",
  onAction = null,
}) {
  const list = useMemo(() => (Array.isArray(items) ? items : []), [items]);
  const primary = list[0] || null;
  const restCount = Math.max(0, list.length - 1);

  const [expanded, setExpanded] = useState(false);
  const [detailExpanded, setDetailExpanded] = useState(false);
  const [swapGuarded, setSwapGuarded] = useState(false);
  const [announcement, setAnnouncement] = useState("");

  const barRef = useRef(null);
  const headRef = useRef(null);
  const expandedRef = useRef(false);
  expandedRef.current = expanded;
  const prevPrimaryKeyRef = useRef("");
  const prevCountRef = useRef(0);
  const prevErrorsRef = useRef({});
  const swapTimerRef = useRef(0);

  // 多条收归 0/1 条时收起展开列表
  useEffect(() => {
    if (restCount === 0 && expanded) setExpanded(false);
  }, [restCount, expanded]);

  // 确认弹窗 / 提交进行中时收起展开列表，避免展开抽屉压住居中确认弹窗
  useEffect(() => {
    if (busyId && expanded) setExpanded(false);
  }, [busyId, expanded]);

  // 次条失败或超时时自动重新展开列表并滚动到该条，让用户直接看见哪台机器、什么原因
  useEffect(() => {
    const prev = prevErrorsRef.current || {};
    prevErrorsRef.current = errorsById || {};
    if (busyId || restCount === 0) return;
    const failedSecondary = list.slice(1).find(
      (item) => errorsById?.[item.id] && errorsById[item.id] !== prev[item.id],
    );
    if (!failedSecondary) return;
    setExpanded(true);
    if (typeof window !== "undefined") {
      window.requestAnimationFrame(() => {
        const el = barRef.current?.querySelector?.(
          `[data-testid="emergency-alert-item"][data-alert-id="${failedSecondary.id}"]`,
        );
        el?.scrollIntoView?.({ block: "nearest" });
      });
    }
  }, [errorsById, busyId, restCount, list]);

  // 焦点在展开的红条列表内按 Esc：捕获阶段最先截获，只收起展开列表，不关掉背后的弹层/下拉
  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const onCaptureKeyDown = (e) => {
      if (e.key !== "Escape" || e.isComposing || e.keyCode === 229) return;
      if (!expandedRef.current) return;
      const bar = barRef.current;
      const target = e.target;
      const active = typeof document !== "undefined" ? document.activeElement : null;
      if (!bar || (!bar.contains(target) && !bar.contains(active))) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      setExpanded(false);
      bar.querySelector('[data-testid="emergency-more-toggle"]')?.focus?.();
    };
    window.addEventListener("keydown", onCaptureKeyDown, true);
    return () => window.removeEventListener("keydown", onCaptureKeyDown, true);
  }, []);

  // 1. 读屏播报：按「条目 + 安全类别 + 是否含气泵 + 规范地址」语义去重；同任务新增气泵危险时重播并防连点，
  //    仅补齐机器名、计数增减或轮询重复时不重播。
  // 2. 换条 / 危险升级防连点保护与焦点保底：短时锁定同位置按钮，且焦点不丢回 body。
  const primaryId = primary?.id || "";
  const primaryKey = emergencyAnnouncementKey(primary);
  const primaryTitle = primary?.title || "";
  const primaryMachine = primary?.machineLabel || "";
  const primaryDetail = primary?.detail || "";

  useEffect(() => {
    const prevKey = prevPrimaryKeyRef.current;
    const prevCount = prevCountRef.current;
    prevPrimaryKeyRef.current = primaryKey;
    prevCountRef.current = list.length;

    if (!primaryKey) {
      setAnnouncement("");
      setSwapGuarded(false);
      setDetailExpanded(false);
      if (swapTimerRef.current) {
        window.clearTimeout(swapTimerRef.current);
        swapTimerRef.current = 0;
      }
      return undefined;
    }

    if (prevKey !== primaryKey) {
      const spoken = `${primaryTitle}${primaryMachine ? `，${primaryMachine}` : ""}。${primaryDetail}`;
      setAnnouncement(spoken);
      setDetailExpanded(false);
    }

    // 之前已有条目且最急条更换、危险事项升级（如新增气泵未关）或条目减少 → 启用 650ms 防连点并保底焦点
    if (prevKey && (prevKey !== primaryKey || list.length < prevCount)) {
      if (swapTimerRef.current) window.clearTimeout(swapTimerRef.current);
      setSwapGuarded(true);
      swapTimerRef.current = window.setTimeout(() => {
        swapTimerRef.current = 0;
        setSwapGuarded(false);
      }, EMERGENCY_SWAP_GUARD_MS);

      if (
        typeof document !== "undefined"
        && (document.activeElement === document.body || !document.activeElement)
      ) {
        barRef.current?.focus?.();
      }
    }
    return undefined;
  }, [primaryKey, primaryTitle, primaryMachine, primaryDetail, list.length]);

  useEffect(() => () => {
    if (swapTimerRef.current) {
      window.clearTimeout(swapTimerRef.current);
      swapTimerRef.current = 0;
    }
  }, []);

  // 实时量测红条主条高度写入 `--m-emergency-bar-h`，并通知 DialogEstop 同步 `--estop-safe-top`
  useIsomorphicLayoutEffect(() => {
    if (typeof document === "undefined" || typeof window === "undefined") return undefined;
    const root = document.documentElement;
    const publish = (px) => {
      const val = px > 0 ? `${Math.ceil(px)}px` : "0px";
      if (root.style.getPropertyValue("--m-emergency-bar-h") !== val) {
        root.style.setProperty("--m-emergency-bar-h", val);
      }
      window.dispatchEvent(new Event("moss:emergency-bar-layout"));
    };
    if (!primary) {
      publish(0);
      return undefined;
    }
    const measure = () => {
      const el = headRef.current;
      if (!el) return;
      const h = el.getBoundingClientRect().height;
      publish(h > 0 ? h + 10 : 0);
    };
    measure();
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(measure) : null;
    if (ro && headRef.current) ro.observe(headRef.current);
    window.addEventListener("resize", measure);
    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [Boolean(primary), primaryId, detailExpanded, Boolean(primary && errorsById?.[primary.id])]);

  useEffect(() => () => {
    if (typeof document !== "undefined") {
      document.documentElement.style.setProperty("--m-emergency-bar-h", "0px");
      window.dispatchEvent(new Event("moss:emergency-bar-layout"));
    }
  }, []);

  const PrimaryIcon = primary ? (KIND_ICON[primary.kind] || AlertTriangle) : null;
  const primaryError = primary ? errorsById?.[primary.id] || "" : "";
  const primaryDetailText =
    primary?.kind === EMERGENCY_KINDS.ALARM && unlockDisabled && unlockDisabledReason
      ? unlockDisabledReason
      : primary?.detail || "";

  const secondaryHasError = restCount > 0 && list.slice(1).some((item) => Boolean(errorsById?.[item.id]));

  const handleAction = (item) => {
    if (typeof window !== "undefined") {
      // 无论鼠标还是键盘触发红条确认，都先关闭临时下拉菜单（--m-z-pop），避免遮压确认框
      window.dispatchEvent(new Event(EMERGENCY_ACTION_EVENT));
    }
    if (expanded) setExpanded(false);
    onAction?.(item);
  };

  const node = (
    <div className="m-ui m-emg-wrap">
      {/* 读屏播报容器常驻挂载，仅在最急条 id 变更时更新文字一次，计数变化不反复播报 */}
      <div
        className="m-sr-only"
        role="alert"
        aria-live="assertive"
        aria-atomic="true"
        data-testid="emergency-alert-live"
      >
        {announcement}
      </div>

      {primary ? (
        <aside
          ref={barRef}
          id="emergency-alert-bar"
          className="m-emg-region"
          role="region"
          aria-label="紧急安全提醒"
          tabIndex={-1}
          data-testid="emergency-alert-bar"
          data-emergency-kind={primary.kind}
          data-emergency-count={list.length}
        >
          <div ref={headRef} id="emergency-alert-bar-head" className="m-emg-bar">
            <div className="m-emg-main">
              <span className="m-emg-ic" aria-hidden="true">
                <PrimaryIcon size={20} />
              </span>
              <div className="m-emg-body">
                <div className="m-emg-head-line">
                  <b className="m-emg-title">{primary.title}</b>
                  {primary.machineLabel ? (
                    <span className="m-emg-machine">{primary.machineLabel}</span>
                  ) : null}
                </div>
                <p className={`m-emg-detail${detailExpanded ? " is-expanded" : ""}`}>
                  {primaryDetailText}
                </p>
                <button
                  type="button"
                  className="m-emg-detail-more"
                  aria-expanded={detailExpanded}
                  onClick={() => setDetailExpanded((v) => !v)}
                >
                  {detailExpanded ? "收起说明" : "看完整说明"}
                </button>
                {primaryError ? (
                  <div className="m-emg-error" role="status" data-testid="emergency-alert-error">
                    {primaryError}
                  </div>
                ) : null}
              </div>
            </div>
            <div className="m-emg-acts">
              {restCount > 0 ? (
                <Button
                  size="sm"
                  variant="sec"
                  className="m-emg-more-btn"
                  aria-expanded={expanded}
                  aria-controls="emergency-alert-list"
                  data-testid="emergency-more-toggle"
                  onClick={() => setExpanded((v) => !v)}
                >
                  <span>{secondaryHasError && !expanded ? `还有 ${restCount} 条 · 有失败` : `还有 ${restCount} 条`}</span>
                  {expanded ? <ChevronUp size={15} aria-hidden="true" /> : <ChevronDown size={15} aria-hidden="true" />}
                </Button>
              ) : null}
              {renderItemAction({
                item: primary,
                isPrimary: true,
                busyId,
                swapGuarded,
                unlockDisabled,
                unlockDisabledReason,
                onAction: handleAction,
              })}
            </div>
          </div>

          {expanded && restCount > 0 ? (
            <div
              id="emergency-alert-list"
              className="m-emg-list"
              role="list"
              aria-label="其余紧急提醒"
              data-testid="emergency-alert-list"
            >
              {list.slice(1).map((item) => {
                const Icon = KIND_ICON[item.kind] || AlertTriangle;
                const itemErr = errorsById?.[item.id] || "";
                const itemDetail =
                  item.kind === EMERGENCY_KINDS.ALARM && unlockDisabled && unlockDisabledReason
                    ? unlockDisabledReason
                    : item.detail;
                return (
                  <div
                    key={item.id}
                    className="m-emg-item"
                    role="listitem"
                    data-testid="emergency-alert-item"
                    data-emergency-kind={item.kind}
                    data-alert-id={item.id}
                  >
                    <div className="m-emg-main">
                      <span className="m-emg-ic" aria-hidden="true">
                        <Icon size={18} />
                      </span>
                      <div className="m-emg-body">
                        <div className="m-emg-head-line">
                          <b className="m-emg-title">{item.title}</b>
                          {item.machineLabel ? (
                            <span className="m-emg-machine">{item.machineLabel}</span>
                          ) : null}
                        </div>
                        <p className="m-emg-detail is-expanded">{itemDetail}</p>
                        {itemErr ? (
                          <div className="m-emg-error" role="status" data-testid="emergency-alert-error">
                            {itemErr}
                          </div>
                        ) : null}
                      </div>
                    </div>
                    <div className="m-emg-acts">
                      {renderItemAction({
                        item,
                        isPrimary: false,
                        busyId,
                        swapGuarded,
                        unlockDisabled,
                        unlockDisabledReason,
                        onAction: handleAction,
                      })}
                    </div>
                  </div>
                );
              })}
            </div>
          ) : null}
        </aside>
      ) : null}
      <div className="m-emg-notice" role="status" aria-atomic="true">
        {unlockNotice && (
          <Toast {...unlockNotice} data-testid="unlock-notice" role="presentation" tone="warn" dismissible={false} />
        )}
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(node, document.body)
    : node;
}

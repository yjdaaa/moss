import { Button, IconButton } from "../ui/index.js";
import "../features/run/notices.css";
import React, { useState } from "react";
import { AlertTriangle, CheckCircle2, ShieldAlert, X } from "lucide-react";
import { DONE_FADE_MS, SEVERITY } from "../shared/alerts/alertsState.js";

// 全局醒目提示栈（融合技术书 r89，2026-12-06 升级为屏幕顶部居中醒目横幅）：红 = 安全、黄 = 需要处理、绿 = 完成。
// 只展示与导航：按钮只把用户带到现有界面，由用户自己在那里处理；这里没有批准、启停或任何设备命令。
// 无障碍：容器始终存在并带 aria-live；红色用 role="alert"，黄绿用 role="status"；不抢焦点（出现时不 focus 任何东西）；
// 卡片里的按钮在 Tab 顺序里（本组件紧跟顶栏），焦点在卡片内按 Esc 关闭当前一条。

const ICONS = {
  [SEVERITY.SAFETY]: ShieldAlert,
  [SEVERITY.ACTION]: AlertTriangle,
  [SEVERITY.DONE]: CheckCircle2,
};

/**
 * 按完成类提示的真实剩余停留时间计算进度条动画参数，使视觉进度与 expiresAt 消失时刻一致：
 * 已走过的时间以负 animationDelay 跳过（涵盖排在前 4 条之后延迟挂载，或窗口隐藏暂停后再恢复可见）。
 */
function alertProgressTiming(item, now = Date.now()) {
  const remainingMs =
    item?.expiresAt != null
      ? Math.max(0, item.expiresAt - now)
      : Math.max(0, Number.isFinite(item?.fadeMs) ? item.fadeMs : DONE_FADE_MS);
  const durationMs = Math.max(DONE_FADE_MS, remainingMs);
  const elapsedMs = durationMs - remainingMs;
  return {
    durationMs,
    delayMs: elapsedMs > 0 ? -elapsedMs : 0,
    playState: item?.expiresAt != null ? "running" : "paused",
  };
}

function DoneProgress({ item }) {
  const [timing] = useState(() => alertProgressTiming(item, Date.now()));
  return (
    <span
      className="m-notice-progress" data-testid="alert-progress"
      aria-hidden="true"
      style={{
        animationDuration: `${timing.durationMs}ms`,
        animationDelay: `${timing.delayMs}ms`,
        animationPlayState: timing.playState,
      }}
    />
  );
}

export function AlertStack({ shown = [], more = 0, onAction = null, onDismiss = null }) {
  // 空时也渲染容器：屏幕阅读器只会播报“已存在的 live 区域里新增的内容”，容器随第一条提示一起出现会被漏读。
  // 空容器没有内容、不占位、不拦截点击（样式 pointer-events: none）。
  return (
    <div className="m-notice-stack" id="alert-stack" aria-label="提示" aria-live="polite" aria-relevant="additions text">
      {shown.map((item) => {
        const Icon = ICONS[item.severity] || AlertTriangle;
        return (
          <div
            key={item.key}
            className="m-notice-card"
            data-severity={item.severity}
            data-category={item.category}
            role={item.severity === SEVERITY.SAFETY ? "alert" : "status"}
            onKeyDown={(event) => {
              if (event.key === "Escape" && !event.defaultPrevented && !item.requireAck) {
                event.preventDefault();
                event.stopPropagation();
                onDismiss?.(item.key);
              }
            }}
          >
            <span className="m-notice-icon-wrap" aria-hidden="true">
              <Icon className="m-notice-icon" size={20} />
            </span>
            <div className="m-notice-body">
              <div className="m-notice-title">{item.title}</div>
              {item.detail ? <div className="m-notice-detail">{item.detail}</div> : null}
            </div>
            <div className="m-notice-actions">
              {item.actionLabel && onAction ? (
                <Button
                  size="sm"
                  data-testid="alert-action"
                  id={item.category === "manual-air-off" ? "alert-manual-air-off-ack" : undefined}
                  onClick={() => onAction(item)}
                >
                  {item.actionLabel}
                </Button>
              ) : null}
              {!item.requireAck ? (
                <IconButton
                  shape="square"
                  size="sm"
                  data-testid="alert-close"
                  label={`关闭提示：${item.title}`}
                  title="关闭（焦点在这条提示里时按 Esc）"
                  onClick={() => onDismiss?.(item.key)}
                >
                  <X size={15} aria-hidden="true" />
                </IconButton>
              ) : null}
            </div>
            {item.severity === SEVERITY.DONE ? (
              <DoneProgress
                key={`${item.expiresAt ?? "paused"}:${item.fadeMs ?? DONE_FADE_MS}`}
                item={item}
              />
            ) : null}
          </div>
        );
      })}
      {more > 0 ? (
        <div className="m-notice-more" data-testid="alert-more" role="status">
          另有 {more} 条提示，处理上面的后会显示
        </div>
      ) : null}
    </div>
  );
}

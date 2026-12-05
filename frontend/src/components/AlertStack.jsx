import React from "react";
import { AlertTriangle, CheckCircle2, ShieldAlert, X } from "lucide-react";
import { SEVERITY } from "../alertsState.js";

// 全局醒目提示栈（融合技术书 r89）：右上角叠放，红 = 安全、黄 = 需要处理、绿 = 完成。
// 只展示与导航：按钮只把用户带到现有界面，由用户自己在那里处理；这里没有批准、启停或任何设备命令。
// 无障碍：容器始终存在并带 aria-live；红色用 role="alert"，黄绿用 role="status"；不抢焦点（出现时不 focus 任何东西）；
// 卡片里的按钮在 Tab 顺序里（本组件紧跟顶栏），焦点在卡片内按 Esc 关闭当前一条。

const ICONS = {
  [SEVERITY.SAFETY]: ShieldAlert,
  [SEVERITY.ACTION]: AlertTriangle,
  [SEVERITY.DONE]: CheckCircle2,
};

export function AlertStack({ shown = [], more = 0, onAction = null, onDismiss = null }) {
  // 空时也渲染容器：屏幕阅读器只会播报“已存在的 live 区域里新增的内容”，容器随第一条提示一起出现会被漏读。
  // 空容器没有内容、不占位、不拦截点击（样式 pointer-events: none）。
  return (
    <div className="alert-stack" id="alert-stack" aria-label="提示" aria-live="polite" aria-relevant="additions text">
      {shown.map((item) => {
        const Icon = ICONS[item.severity] || AlertTriangle;
        return (
          <div
            key={item.key}
            className="alert-card"
            data-severity={item.severity}
            data-category={item.category}
            role={item.severity === SEVERITY.SAFETY ? "alert" : "status"}
            onKeyDown={(event) => {
              if (event.key === "Escape" && !event.defaultPrevented) {
                event.preventDefault();
                event.stopPropagation();
                onDismiss?.(item.key);
              }
            }}
          >
            <Icon className="alert-icon" size={18} aria-hidden="true" />
            <div className="alert-body">
              <div className="alert-title">{item.title}</div>
              {item.detail ? <div className="alert-detail">{item.detail}</div> : null}
            </div>
            <div className="alert-actions">
              {item.actionLabel && onAction ? (
                <button type="button" className="alert-action" onClick={() => onAction(item)}>
                  {item.actionLabel}
                </button>
              ) : null}
              <button
                type="button"
                className="alert-close"
                aria-label={`关闭提示：${item.title}`}
                title="关闭（焦点在这条提示里时按 Esc）"
                onClick={() => onDismiss?.(item.key)}
              >
                <X size={14} aria-hidden="true" />
              </button>
            </div>
          </div>
        );
      })}
      {more > 0 ? (
        <div className="alert-more" role="status">
          另有 {more} 条提示，处理上面的后会显示
        </div>
      ) : null}
    </div>
  );
}

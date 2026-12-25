// 创作画板右侧按需滑出双抽屉（常驻挂载保持表单与折叠态，收起时不占画布宽度并置 inert 防焦点滞留）。
import React from "react";
import { Pin, PinOff, X } from "lucide-react";
import { DrawMaterialCard } from "./DrawMaterialCard.jsx";
import { DrawSendCard } from "./DrawSendCard.jsx";

export function DrawDrawer({
  drawerRef,
  drawerOpen,
  drawerPinned,
  drawerTab,
  setDrawerTab,
  toggleDrawerPinned,
  closeDrawer,
  drawSyncWarning,
  materialCardProps,
  sendCardProps,
}) {
  return (
    <aside
      ref={drawerRef}
      className={`draw-drawer${drawerOpen ? " is-open" : ""}${drawerPinned ? " is-pinned" : ""}`}
      id="draw-drawer"
      aria-label="创作画板配置与刀路抽屉"
      aria-hidden={!drawerOpen}
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        if (event.defaultPrevented || event.nativeEvent?.isComposing || event.keyCode === 229) return;
        if (document.querySelector(".ob-select-popover, .mat-modal-backdrop, .modal-backdrop, .send-overlay.show, [data-modal-layer]")) return;
        event.stopPropagation();
        closeDrawer({ restoreFocus: true });
      }}
    >
      <div className="draw-drawer-head">
        <div className="draw-drawer-tabs" role="tablist" aria-label="画板抽屉页签">
          <button
            type="button"
            role="tab"
            id="draw-drawer-tab-craft"
            aria-selected={drawerTab === "craft"}
            className={`draw-drawer-tab${drawerTab === "craft" ? " is-active" : ""}`}
            onClick={() => setDrawerTab("craft")}
          >
            工艺与图层
          </button>
          <button
            type="button"
            role="tab"
            id="draw-drawer-tab-send"
            aria-selected={drawerTab === "send"}
            className={`draw-drawer-tab${drawerTab === "send" ? " is-active" : ""}`}
            onClick={() => setDrawerTab("send")}
          >
            刀路与发送
          </button>
        </div>
        <button
          type="button"
          id="draw-drawer-pin"
          className={`btn btn-ghost draw-drawer-icon-btn${drawerPinned ? " is-active" : ""}`}
          aria-pressed={drawerPinned}
          onClick={toggleDrawerPinned}
          title={drawerPinned ? "取消固定并排，切回悬浮覆盖" : "固定并排显示，不遮挡画布右侧"}
          aria-label={drawerPinned ? "取消固定抽屉" : "固定抽屉并排"}
        >
          {drawerPinned ? <PinOff size={14} aria-hidden="true" /> : <Pin size={14} aria-hidden="true" />}
        </button>
        <button
          type="button"
          id="draw-drawer-close"
          className="btn btn-ghost draw-drawer-icon-btn"
          onClick={() => closeDrawer({ restoreFocus: true })}
          title="收起抽屉"
          aria-label="收起抽屉"
        >
          <X size={15} aria-hidden="true" />
        </button>
      </div>

      {/* 窄屏抽屉占满画板、会盖住画布上方状态条，同步告警改在抽屉里显示（宽屏由 CSS 隐藏） */}
      {drawSyncWarning ? (
        <div className="draw-drawer-sync-warn" title={drawSyncWarning} role="alert">⚠ 暂未同步到本机服务</div>
      ) : null}

      <div className="draw-drawer-pane-host" hidden={drawerTab !== "craft"}>
        <DrawMaterialCard {...materialCardProps} />
      </div>

      <div className="draw-drawer-pane-host" hidden={drawerTab !== "send"}>
        <DrawSendCard {...sendCardProps} />
      </div>
    </aside>
  );
}

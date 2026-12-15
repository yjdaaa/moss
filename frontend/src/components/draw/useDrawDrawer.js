// 创作画板右侧按需滑出（可固定并排）双抽屉的状态、焦点/inert 保护及与 Excalidraw 原生侧栏互斥（2026-12-14）。
import { useCallback, useEffect, useRef, useState } from "react";

export function useDrawDrawer({
  active,
  drawJobUnknown,
  excalidrawApiRef,
}) {
  const [drawer, setDrawer] = useState({ open: false, tab: "craft" });
  const drawerOpen = drawer.open;
  const drawerTab = drawer.tab;
  const [drawerPinned, setDrawerPinned] = useState(false);
  const drawerPinnedRef = useRef(false);
  drawerPinnedRef.current = drawerPinned;
  const prevExOverlayOpenRef = useRef(false);
  const drawerRef = useRef(null);
  const prevJobUnknownRef = useRef(false);

  const openDrawer = useCallback((tab) => {
    setDrawer({ open: true, tab });
  }, []);

  useEffect(() => {
    // 轮询失联或任务转入未知态时自动滑出「刀路与发送」，确保“状态未知，请到设备旁确认”告警不被收起抽屉的 inert 隐藏
    if (drawJobUnknown && !prevJobUnknownRef.current) {
      openDrawer("send");
    }
    prevJobUnknownRef.current = drawJobUnknown;
  }, [drawJobUnknown, openDrawer]);

  const setDrawerTab = useCallback((tab) => {
    setDrawer((prev) => (prev.tab === tab ? prev : { ...prev, tab }));
  }, []);

  const closeDrawer = useCallback(({ restoreFocus = false } = {}) => {
    const insideDrawer = Boolean(
      typeof document !== "undefined"
      && drawerRef.current
      && drawerRef.current.contains(document.activeElement),
    );
    setDrawer((prev) => {
      if (!prev.open) return prev;
      if (restoreFocus || insideDrawer) {
        const triggerId = prev.tab === "send" ? "draw-tab-send-btn" : "draw-tab-craft-btn";
        window.requestAnimationFrame(() => document.getElementById(triggerId)?.focus?.());
      }
      return { ...prev, open: false };
    });
  }, []);

  const toggleDrawer = useCallback((tab) => {
    setDrawer((prev) => {
      if (prev.open && prev.tab === tab) {
        return { ...prev, open: false };
      }
      return { open: true, tab };
    });
  }, []);

  const toggleDrawerPinned = useCallback(() => {
    setDrawerPinned((p) => !p);
  }, []);

  useEffect(() => {
    const el = drawerRef.current;
    if (!el) return;
    if (!drawerOpen && el.contains(document.activeElement)) {
      const triggerId = drawerTab === "send" ? "draw-tab-send-btn" : "draw-tab-craft-btn";
      document.getElementById(triggerId)?.focus?.();
    }
    el.inert = !drawerOpen;
  }, [drawerOpen, drawerTab]);

  useEffect(() => {
    // 打开浮动抽屉时若 Excalidraw 右侧原面板（搜索/素材库）仍开着，主动收起它避免双层叠压
    if (!drawerOpen) return;
    const isFloating = !drawerPinned || (typeof window !== "undefined" && window.innerWidth <= 1120);
    if (!isFloating) return;
    const api = excalidrawApiRef.current;
    if (api?.getAppState?.()?.openSidebar) {
      api.updateScene?.({ appState: { openSidebar: null } });
    }
  }, [drawerOpen, drawerPinned, excalidrawApiRef]);

  useEffect(() => {
    // 固定并排切换改变了画布宽度，下一帧通知 Excalidraw 重算交互坐标与视口
    if (!active || typeof window === "undefined") return undefined;
    const raf = window.requestAnimationFrame(() => window.dispatchEvent(new Event("resize")));
    return () => window.cancelAnimationFrame(raf);
  }, [active, drawerPinned, drawerOpen]);

  const handleExcalidrawOverlayChange = useCallback((appState) => {
    // Excalidraw 自带右侧栏（搜索/素材库）或帮助弹窗打开时自动收起浮动 MOSS 抽屉，避免被画布层叠上下文压住
    const exOverlayOpen = Boolean(appState?.openSidebar || appState?.openDialog);
    if (exOverlayOpen && !prevExOverlayOpenRef.current) {
      const isFloating = !drawerPinnedRef.current || (typeof window !== "undefined" && window.innerWidth <= 1120);
      if (isFloating) {
        setDrawer((prev) => (prev.open ? { ...prev, open: false } : prev));
      }
    }
    prevExOverlayOpenRef.current = exOverlayOpen;
  }, []);

  return {
    drawerOpen,
    drawerTab,
    drawerPinned,
    drawerRef,
    openDrawer,
    setDrawerTab,
    closeDrawer,
    toggleDrawer,
    toggleDrawerPinned,
    handleExcalidrawOverlayChange,
  };
}

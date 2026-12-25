import { lazy, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { closeTopLayer } from "../backNavigation.js";
import { legacyPathToRoute } from "./routes.js";

const routePromiseCache = new Map();

export function loadRouteModule(path, factory) {
  if (!routePromiseCache.has(path)) {
    routePromiseCache.set(
      path,
      factory().catch((err) => {
        routePromiseCache.delete(path);
        throw err;
      }),
    );
  }
  return routePromiseCache.get(path);
}

const ROUTE_LOADERS = {
  "/material-lab": () =>
    loadRouteModule("/material-lab", () =>
      import("../pages/MaterialLabPage.jsx").then((m) => ({ default: m.MaterialLabPage })),
    ),
  "/draw": () =>
    loadRouteModule("/draw", () =>
      import("../pages/DrawPage.jsx").then((m) => ({ default: m.DrawPage })),
    ),
  "/twin": () =>
    loadRouteModule("/twin", () =>
      import("../pages/TwinPage.jsx").then((m) => ({ default: m.TwinPage })),
    ),
  "/ai": () =>
    loadRouteModule("/ai", () =>
      import("../pages/AiCenterPage.jsx").then((m) => ({ default: m.AiCenterPage })),
    ),
  "/camera": () =>
    loadRouteModule("/camera", () =>
      import("../pages/CameraPage.jsx").then((m) => ({ default: m.CameraPage })),
    ),
  "/voice": () =>
    loadRouteModule("/voice", () =>
      import("../pages/VoicePage.jsx").then((m) => ({ default: m.VoicePage })),
    ),
};

export const MaterialLabPage = lazy(ROUTE_LOADERS["/material-lab"]);
export const DrawPage = lazy(ROUTE_LOADERS["/draw"]);
export const TwinPage = lazy(ROUTE_LOADERS["/twin"]);
export const AiCenterPage = lazy(ROUTE_LOADERS["/ai"]);
export const CameraPage = lazy(ROUTE_LOADERS["/camera"]);
export const VoicePage = lazy(ROUTE_LOADERS["/voice"]);

export function preloadRoute(path) {
  const loader = ROUTE_LOADERS[path];
  if (loader) {
    return loader().catch(() => {});
  }
  return Promise.resolve();
}

/** 桌面宽度滚动主区，窄屏滚动整页。 */
function pageScroller(main) {
  if (!main) return typeof document !== "undefined" ? document.scrollingElement : null;
  return typeof getComputedStyle === "function" && getComputedStyle(main).overflowY === "auto"
    ? main
    : document.scrollingElement;
}

export function useAppRouter({
  voiceEnabled,
  cameraEnabled,
  mainRef,
  preloadFn = preloadRoute,
  closeTopLayerFn = closeTopLayer,
} = {}) {
  const [route, setRoute] = useState(() => ({
    path: legacyPathToRoute(window.location.pathname, voiceEnabled, cameraEnabled),
    index: window.history.state?.obIndex ?? 0,
  }));
  const scrollTops = useRef(new Map());
  const preloadRef = useRef(preloadFn);
  preloadRef.current = preloadFn;
  const closeTopLayerRef = useRef(closeTopLayerFn);
  closeTopLayerRef.current = closeTopLayerFn;

  const preload = useCallback((path) => preloadRef.current(path), []);

  const changeRoute = useCallback(
    (path, action) => {
      void preloadRef.current(path);
      const positions = scrollTops.current;
      const scroller = pageScroller(mainRef?.current);
      if (scroller) {
        positions.set(route.index, scroller.scrollTop);
      }
      if (action === "replace") {
        window.history.replaceState({ ...window.history.state, obIndex: route.index }, "", path);
        setRoute({ path, index: route.index });
        return;
      }
      const savedIndex = action === "pop" ? window.history.state?.obIndex : null;
      const index = savedIndex ?? route.index + 1;
      if (action === "push") window.history.pushState({ obIndex: index }, "", path);
      if (savedIndex == null) {
        // 新导航覆盖前进分支，浏览器也可能淘汰最早的历史项。
        const oldest = index - window.history.length + 1;
        for (const key of positions.keys()) {
          if (key < oldest || key >= index) positions.delete(key);
        }
      }
      setRoute({ path, index });
    },
    [mainRef, route.index],
  );

  const navigate = useCallback(
    (path) => {
      const current = `${window.location.pathname}${window.location.search || ""}`;
      if (current !== path) changeRoute(path, "push");
    },
    [changeRoute],
  );

  const replace = useCallback(
    (path) => {
      changeRoute(path, "replace");
    },
    [changeRoute],
  );

  const back = useCallback(() => {
    if (route.index > 0) window.history.back();
    else changeRoute("/", "push");
  }, [route.index, changeRoute]);

  useLayoutEffect(() => {
    // 首次打开和审批卡等自行 pushState 后派发的 popstate 没有序号。
    if (window.history.state?.obIndex == null) {
      window.history.replaceState({ ...window.history.state, obIndex: route.index }, "");
    }
    const main = mainRef?.current;
    if (!main) return undefined;
    const scroller = pageScroller(main);
    if (
      scroller === main &&
      !document.querySelector('[role="dialog"], [data-testid="app-dialog"], [data-testid="key-manager-drawer-root"]') &&
      !document.activeElement?.closest?.("input, textarea, select, [contenteditable]")
    ) {
      main.focus?.({ preventScroll: true });
    }
    if (!scroller) return undefined;
    const top = scrollTops.current.get(route.index) ?? 0;
    if (!top) {
      scroller.scrollTop = 0;
      return undefined;
    }
    const frame = requestAnimationFrame(() => {
      scroller.scrollTop = top;
    });
    return () => cancelAnimationFrame(frame);
  }, [mainRef, route]);

  useEffect(() => {
    const handlePopState = () => {
      const nextPath = legacyPathToRoute(window.location.pathname, voiceEnabled, cameraEnabled);
      changeRoute(nextPath, "pop");
    };
    window.addEventListener("popstate", handlePopState);
    return () => window.removeEventListener("popstate", handlePopState);
  }, [changeRoute, voiceEnabled, cameraEnabled]);

  // 安卓返回键（MainActivity.kt 调用）：先关最上层弹窗，再回上一页。返回 false 时由外壳把 App 退到后台，不结束进程
  useEffect(() => {
    window.__mossHandleBack = () => {
      const layer = closeTopLayerRef.current();
      if (layer !== "none") return layer === "closed";
      if (route.path === "/") return false;
      if (route.index > 0) window.history.back();
      else changeRoute("/", "push");
      return true;
    };
    return () => {
      delete window.__mossHandleBack;
    };
  }, [route.path, route.index, changeRoute]);

  useEffect(() => {
    // 仅在空闲时预热轻量页面；重型三维引擎（/twin）与 Excalidraw 画板（/draw）改为侧栏悬停或实际切换时按需加载
    const timer = setTimeout(() => {
      if (voiceEnabled) {
        void preloadRef.current("/voice");
      }
      if (cameraEnabled) {
        void preloadRef.current("/camera");
      }
      void preloadRef.current("/material-lab");
      void preloadRef.current("/ai");
    }, 800);
    return () => {
      clearTimeout(timer);
    };
  }, [voiceEnabled, cameraEnabled]);

  return {
    path: route.path,
    index: route.index,
    navigate,
    replace,
    back,
    preload,
  };
}

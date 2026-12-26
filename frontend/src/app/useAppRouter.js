import { allowVoiceLeave, voiceLeavePending } from "../features/voice/voiceLeave.js";
import { isModelPage } from "../features/voice/voiceRoutes.js";
import { lazy, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { closeTopLayer } from "../backNavigation.js";
import { canonicalRoutePath, parentOf, resolveRoute } from "./routes.js";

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

function loaderKeyForPath(path) {
  if (!path || typeof path !== "string") return "";
  const pathname = path.split("?")[0];
  if (pathname === "/material-lab" || pathname.startsWith("/material-lab/")) return "/material-lab";
  if (pathname === "/draw" || pathname.startsWith("/draw/")) return "/draw";
  if (pathname === "/device/twin" || pathname.startsWith("/device/twin/") || pathname === "/twin") return "/twin";
  if (pathname === "/settings/advanced" || pathname.startsWith("/settings/advanced/") || pathname === "/ai") return "/ai";
  if (pathname === "/device/camera" || pathname.startsWith("/device/camera/") || pathname === "/camera") return "/camera";
  if (pathname === "/device/voice" || pathname.startsWith("/device/voice/") || pathname === "/voice") return "/voice";
  return "";
}

export function preloadRoute(path) {
  const key = loaderKeyForPath(path);
  const loader = ROUTE_LOADERS[key];
  if (loader) {
    return loader().catch(() => {});
  }
  return Promise.resolve();
}

function readBrowserLocation() {
  if (typeof window === "undefined") return "/";
  return `${window.location.pathname || "/"}${window.location.search || ""}`;
}

/** 桌面与新外壳滚主区，未设独立滚区时退回文档滚动口。 */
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
  onLegacyRedirect = null,
} = {}) {
  const capsRef = useRef({ voiceEnabled, cameraEnabled });
  capsRef.current = { voiceEnabled, cameraEnabled };

  const [route, setRoute] = useState(() => {
    const initialRaw = readBrowserLocation();
    const resolved = resolveRoute(initialRaw, { voiceEnabled, cameraEnabled });
    const path = resolved.redirect || canonicalRoutePath(initialRaw, { voiceEnabled, cameraEnabled });
    return {
      path,
      index: window.history.state?.obIndex ?? 0,
      redirectParams: resolved.redirect ? resolved.params : null,
      didRedirectOnBoot: Boolean(resolved.redirect),
    };
  });

  const scrollTops = useRef(new Map());
  const preloadRef = useRef(preloadFn);
  preloadRef.current = preloadFn;
  const closeTopLayerRef = useRef(closeTopLayerFn);
  closeTopLayerRef.current = closeTopLayerFn;
  const onLegacyRedirectRef = useRef(onLegacyRedirect);
  onLegacyRedirectRef.current = onLegacyRedirect;
  const bootRedirectNotifiedRef = useRef(false);

  const preload = useCallback((path) => preloadRef.current(path), []);

  // 首屏若命中旧地址跳转（如 /twin、/voice、/camera、/ai），立即静默替换地址栏并回调附加参数（如 open3d）
  useEffect(() => {
    if (!route.didRedirectOnBoot || bootRedirectNotifiedRef.current) return;
    bootRedirectNotifiedRef.current = true;
    const current = readBrowserLocation();
    if (current !== route.path) {
      window.history.replaceState({ ...window.history.state, obIndex: route.index }, "", route.path);
    }
    if (route.redirectParams && Object.keys(route.redirectParams).length > 0) {
      onLegacyRedirectRef.current?.(route.redirectParams, route.path);
    }
  }, [route.didRedirectOnBoot, route.index, route.path, route.redirectParams]);

  const commitRoute = useCallback(
    (rawPath, action) => {
      const caps = capsRef.current;
      const resolved = resolveRoute(rawPath, caps);
      const path = resolved.redirect || canonicalRoutePath(rawPath, caps);
      void preloadRef.current(path);
      const positions = scrollTops.current;
      const scroller = pageScroller(mainRef?.current);
      if (scroller) {
        positions.set(route.index, scroller.scrollTop);
      }
      if (action === "replace") {
        window.history.replaceState({ ...window.history.state, obIndex: route.index }, "", path);
        setRoute({ path, index: route.index, redirectParams: null, didRedirectOnBoot: false });
        if (resolved.redirect && resolved.params && Object.keys(resolved.params).length > 0) {
          onLegacyRedirectRef.current?.(resolved.params, path);
        }
        return;
      }
      const savedIndex = action === "pop" ? window.history.state?.obIndex : null;
      const index = savedIndex ?? route.index + 1;
      if (action === "push") {
        window.history.pushState({ obIndex: index }, "", path);
      } else if (action === "pop" && resolved.redirect && readBrowserLocation() !== path) {
        window.history.replaceState({ ...window.history.state, obIndex: index }, "", path);
      }
      if (savedIndex == null) {
        // 新导航覆盖前进分支，浏览器也可能淘汰最早的历史项。
        const oldest = index - window.history.length + 1;
        for (const key of positions.keys()) {
          if (key < oldest || key >= index) positions.delete(key);
        }
      }
      setRoute({ path, index, redirectParams: null, didRedirectOnBoot: false });
      if (resolved.redirect && resolved.params && Object.keys(resolved.params).length > 0) {
        onLegacyRedirectRef.current?.(resolved.params, path);
      }
    },
    [mainRef, route.index],
  );

  // 四种离开方式统一在此处理。浏览器后退触发 popstate 时地址已变，先退回原历史项。
  const skipGuard = useRef(false);
  const restoring = useRef(false);
  const changeRoute = useCallback((rawPath, action) => {
    if (action === "pop" && skipGuard.current) {
      skipGuard.current = false;
      commitRoute(rawPath, action);
      return;
    }
    if (action === "pop" && restoring.current && rawPath === route.path) {
      restoring.current = false;
      return;
    }
    if (!voiceLeavePending() || rawPath === route.path || (isModelPage(rawPath) && isModelPage(route.path))) {
      commitRoute(rawPath, action);
      return;
    }
    const delta = action === "pop" ? route.index - window.history.state?.obIndex : 0;
    if (delta) {
      restoring.current = true;
      window.history.go(delta);
    } else if (action === "pop") {
      window.history.replaceState({ obIndex: route.index }, "", route.path);
    }
    void allowVoiceLeave().then((ok) => {
      if (!ok) return;
      if (delta) {
        // 放行一次已确认的历史跳转。
        skipGuard.current = true;
        window.history.go(-delta);
      } else {
        commitRoute(rawPath, action === "pop" ? "push" : action);
      }
    });
  }, [commitRoute, route.index, route.path]);

  const navigate = useCallback(
    (rawPath) => {
      const caps = capsRef.current;
      const resolved = resolveRoute(rawPath, caps);
      const nextPath = resolved.redirect || canonicalRoutePath(rawPath, caps);
      const current = readBrowserLocation();
      if (current !== nextPath || route.path !== nextPath) {
        changeRoute(rawPath, "push");
      } else if (resolved.redirect && resolved.params && Object.keys(resolved.params).length > 0) {
        onLegacyRedirectRef.current?.(resolved.params, nextPath);
      }
    },
    [changeRoute, route.path],
  );

  const replace = useCallback(
    (path) => {
      changeRoute(path, "replace");
    },
    [changeRoute],
  );

  /** 按层级回到上一层；在顶层页且有历史记录时退回上一页，否则回首页。 */
  const goUp = useCallback(() => {
    const parent = parentOf(route.path);
    if (parent) {
      changeRoute(parent, "push");
      return true;
    }
    if (route.path !== "/") {
      changeRoute("/", "push");
      return true;
    }
    return false;
  }, [route.path, changeRoute]);

  const back = useCallback(() => {
    if (route.index > 0) {
      window.history.back();
      return;
    }
    const parent = parentOf(route.path);
    changeRoute(parent || "/", "push");
  }, [route.index, route.path, changeRoute]);

  useLayoutEffect(() => {
    // 首次打开和审批卡等自行 pushState 后派发的 popstate 没有序号。
    if (window.history.state?.obIndex == null) {
      window.history.replaceState({ ...window.history.state, obIndex: route.index }, "");
    }
    const main = mainRef?.current;
    if (!main) return undefined;
    const scroller = pageScroller(main);
    if (
      scroller === main
      && !document.querySelector('[role="dialog"], [data-testid="app-dialog"], [data-testid="key-manager-drawer-root"]')
      && !document.activeElement?.closest?.("input, textarea, select, [contenteditable]")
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
      changeRoute(readBrowserLocation(), "pop");
    };
    window.addEventListener("popstate", handlePopState);
    return () => window.removeEventListener("popstate", handlePopState);
  }, [changeRoute, voiceEnabled, cameraEnabled]);

  // 安卓返回键（MainActivity.kt 调用）：先关最上层弹窗，再回上一层/上一页。返回 false 时由外壳把 App 退到后台，不结束进程
  useEffect(() => {
    window.__mossHandleBack = () => {
      const layer = closeTopLayerRef.current();
      if (layer !== "none") return layer === "closed";
      if (route.path === "/") return false;
      if (route.index > 0) {
        window.history.back();
      } else {
        const parent = parentOf(route.path);
        changeRoute(parent || "/", "push");
      }
      return true;
    };
    return () => {
      delete window.__mossHandleBack;
    };
  }, [route.path, route.index, changeRoute]);

  useEffect(() => {
    // 仅在空闲时预热轻量页面；重型三维引擎（/device/twin）与 Excalidraw 画板（/draw）改为悬停或实际切换时按需加载
    const timer = setTimeout(() => {
      if (voiceEnabled) {
        void preloadRef.current("/device/voice");
      }
      if (cameraEnabled) {
        void preloadRef.current("/device/camera");
      }
      void preloadRef.current("/settings/advanced");
    }, 800);
    return () => {
      clearTimeout(timer);
    };
  }, [voiceEnabled, cameraEnabled]);

  const resolved = useMemo(
    () => resolveRoute(route.path, { voiceEnabled, cameraEnabled }),
    [route.path, voiceEnabled, cameraEnabled],
  );

  return {
    path: route.path,
    index: route.index,
    route: resolved,
    parentPath: parentOf(route.path),
    navigate,
    replace,
    back,
    goUp,
    preload,
  };
}

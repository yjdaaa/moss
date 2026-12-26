import React from "react";

/**
 * 轻量 React Hook 宿主：在 Node 下同步/微任务驱动真实函数组件与自定义 hook，
 * 执行 useState / useReducer / useRef / useCallback / useMemo / useEffect / useLayoutEffect。
 */
export function createHookHost(Component) {
  const RenderFn = typeof Component === "function" ? Component : Component?.type;
  const internals = React.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED;
  const slots = [];
  const effects = [];
  let cursor = 0;
  let lastProps = {};
  let lastResult = null;
  let rerenderScheduled = false;
  let unmounted = false;
  let totalRenders = 0;
  let consecutiveMicroRenders = 0;
  const MAX_CONSECUTIVE_RENDERS = 50;

  const depsSame = (a, b) =>
    Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((v, i) => Object.is(v, b[i]));

  const runRender = (props, fromMicrotask = false) => {
    if (unmounted) return lastResult;
    totalRenders += 1;
    if (fromMicrotask) {
      consecutiveMicroRenders += 1;
      if (consecutiveMicroRenders > MAX_CONSECUTIVE_RENDERS) {
        unmounted = true;
        throw new Error(`createHookHost: exceeded ${MAX_CONSECUTIVE_RENDERS} consecutive microtask renders (infinite rerender loop)`);
      }
    } else {
      consecutiveMicroRenders = 0;
    }
    lastProps = props;
    const prevDisp = internals.ReactCurrentDispatcher.current;
    internals.ReactCurrentDispatcher.current = dispatcher;
    try {
      cursor = 0;
      lastResult = RenderFn(props);
    } finally {
      internals.ReactCurrentDispatcher.current = prevDisp;
    }
    for (const eff of effects) {
      if (eff && eff.pending) {
        eff.pending = false;
        if (typeof eff.cleanup === "function") eff.cleanup();
        eff.cleanup = eff.create();
      }
    }
    return lastResult;
  };

  const scheduleRerender = () => {
    if (unmounted || rerenderScheduled) return;
    rerenderScheduled = true;
    queueMicrotask(() => {
      rerenderScheduled = false;
      if (!unmounted) runRender(lastProps, true);
    });
  };

  const dispatcher = {
    useState(init) {
      const idx = cursor++;
      if (!(idx in slots)) {
        slots[idx] = typeof init === "function" ? init() : init;
      }
      const setState = (next) => {
        const prev = slots[idx];
        const value = typeof next === "function" ? next(prev) : next;
        if (!Object.is(prev, value)) {
          slots[idx] = value;
          scheduleRerender();
        }
      };
      return [slots[idx], setState];
    },
    useReducer(reducer, initArg, init) {
      const idx = cursor++;
      if (!(idx in slots)) {
        slots[idx] = typeof init === "function" ? init(initArg) : initArg;
      }
      const dispatch = (action) => {
        const next = reducer(slots[idx], action);
        if (!Object.is(slots[idx], next)) {
          slots[idx] = next;
          scheduleRerender();
        }
      };
      return [slots[idx], dispatch];
    },
    useRef(init) {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = { current: init };
      return slots[idx];
    },
    useCallback(fn, deps) {
      const idx = cursor++;
      const prev = slots[idx];
      if (prev && depsSame(prev.deps, deps)) return prev.fn;
      slots[idx] = { fn, deps };
      return fn;
    },
    useMemo(factory, deps) {
      const idx = cursor++;
      const prev = slots[idx];
      if (prev && depsSame(prev.deps, deps)) return prev.val;
      const val = factory();
      slots[idx] = { val, deps };
      return val;
    },
    useId() {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = `:r${idx}:`;
      return slots[idx];
    },
    useContext(ctx) {
      return ctx?._currentValue;
    },
    useEffect(create, deps) {
      const idx = cursor++;
      const prev = effects[idx];
      if (!prev || !depsSame(prev.deps, deps)) {
        effects[idx] = { create, deps, cleanup: prev?.cleanup, pending: true };
      }
    },
    useLayoutEffect(create, deps) {
      this.useEffect(create, deps);
    },
  };

  return {
    render: (props) => runRender(props, false),
    current: () => lastResult,
    renderCount: () => totalRenders,
    rerender: () => runRender(lastProps, false),
    unmount() {
      unmounted = true;
      for (const eff of effects) {
        if (typeof eff?.cleanup === "function") eff.cleanup();
      }
    },
  };
}

export function createMemoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial).map(([k, v]) => [k, String(v)]));
  return {
    getItem(key) {
      return map.has(key) ? map.get(key) : null;
    },
    setItem(key, value) {
      map.set(key, String(value));
    },
    removeItem(key) {
      map.delete(key);
    },
    clear() {
      map.clear();
    },
  };
}

export function createMockBrowserGlobals({
  pathname = "/",
  search = "",
  storage = createMemoryStorage(),
  tauri = undefined,
} = {}) {
  const win = new EventTarget();
  let historyEntries = [{ state: null, url: `${pathname}${search}` }];
  let historyIndex = 0;

  const syncLocation = (rawUrl) => {
    const parsed = new URL(rawUrl || "/", "http://127.0.0.1:9666");
    win.location.pathname = parsed.pathname;
    win.location.search = parsed.search;
    win.location.href = parsed.href;
  };

  win.location = {
    origin: "http://127.0.0.1:9666",
    hostname: "127.0.0.1",
    pathname,
    search,
    href: `http://127.0.0.1:9666${pathname}${search}`,
    reload() {},
  };
  win.history = {
    get length() {
      return historyEntries.length;
    },
    get state() {
      return historyEntries[historyIndex]?.state ?? null;
    },
    pushState(state, _title, url) {
      historyEntries = historyEntries.slice(0, historyIndex + 1);
      const nextUrl = url ?? historyEntries[historyIndex].url;
      historyEntries.push({ state, url: nextUrl });
      historyIndex = historyEntries.length - 1;
      syncLocation(nextUrl);
    },
    replaceState(state, _title, url) {
      const nextUrl = url ?? historyEntries[historyIndex].url;
      historyEntries[historyIndex] = { state, url: nextUrl };
      syncLocation(nextUrl);
    },
    back() {
      if (historyIndex > 0) {
        historyIndex -= 1;
        syncLocation(historyEntries[historyIndex].url);
        win.dispatchEvent(new Event("popstate"));
      }
    },
  };
  win.scrollTo = () => {};
  win.close = () => {};
  win.isSecureContext = true;
  if (tauri !== undefined) win.__TAURI__ = tauri;

  const doc = new EventTarget();
  doc.hidden = false;
  doc.visibilityState = "visible";
  doc.hasFocus = () => true;
  doc.scrollingElement = { scrollTop: 0 };
  doc.activeElement = null;
  doc.body = { nodeType: 1, innerHTML: "" };
  doc.querySelector = () => null;
  doc.getElementById = () => null;

  return { win, doc, storage };
}

export async function withMockBrowser(opts, fn) {
  const { win, doc, storage } = createMockBrowserGlobals(opts);
  const sessionStorage = createMemoryStorage();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevStorage = globalThis.localStorage;
  const prevSessionStorage = globalThis.sessionStorage;
  const prevRAF = globalThis.requestAnimationFrame;
  const prevCAF = globalThis.cancelAnimationFrame;
  const prevGetComputedStyle = globalThis.getComputedStyle;
  globalThis.window = win;
  globalThis.document = doc;
  globalThis.localStorage = storage;
  globalThis.sessionStorage = sessionStorage;
  globalThis.requestAnimationFrame = (cb) => setTimeout(() => cb(Date.now()), 0);
  globalThis.cancelAnimationFrame = (id) => clearTimeout(id);
  globalThis.getComputedStyle = () => ({ overflowY: "visible" });
  try {
    return await fn({ win, doc, storage, sessionStorage });
  } finally {
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.localStorage = prevStorage;
    globalThis.sessionStorage = prevSessionStorage;
    globalThis.requestAnimationFrame = prevRAF;
    globalThis.cancelAnimationFrame = prevCAF;
    globalThis.getComputedStyle = prevGetComputedStyle;
  }
}

export const flushTick = (ms = 10) => new Promise((resolve) => setTimeout(resolve, ms));

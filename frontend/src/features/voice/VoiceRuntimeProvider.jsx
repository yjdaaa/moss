import { useVoiceNavigation } from "./useVoiceNavigation.js";
import React, { createContext, useContext, useLayoutEffect, useState, useSyncExternalStore } from "react";
import { useBuiltinStatus } from "./builtin/useBuiltinStatus.js";
import { useVoiceSettings } from "./useVoiceSettings.js";

const Settings = createContext(null);
export const VoiceBuiltinStore = createContext(createStore({ polling: false }));
const identity = (value) => value;

function createStore(initial) {
  let current = initial;
  const listeners = new Set();
  return {
    read: () => current,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    publish(next) {
      current = next;
      for (const listener of listeners) listener();
    },
  };
}

// 高频更新只通知订阅者。选择器返回原字段或基本类型，不在 getSnapshot 中创建对象。
export function useVoiceBuiltin(select = identity) {
  const store = useContext(VoiceBuiltinStore);
  const snapshot = () => select(store.read());
  return useSyncExternalStore(store.subscribe, snapshot, snapshot);
}

export function useVoiceRuntime() {
  return useContext(Settings);
}

function BuiltinProvider({ active, children }) {
  const builtin = useBuiltinStatus({ pollEnabled: active, initialRefresh: false });
  const [store] = useState(() => createStore(builtin));
  useLayoutEffect(() => store.publish(builtin), [store, builtin]);
  return <VoiceBuiltinStore.Provider value={store}>{children}</VoiceBuiltinStore.Provider>;
}

export function VoiceRuntimeProvider({ enabled, path, navigate, children }) {
  useVoiceNavigation(path, navigate);
  const onAdvanced = path === "/settings/advanced" || path.startsWith("/settings/advanced/");
  const active = enabled && (path === "/device/voice" || path.startsWith("/device/voice/") || onAdvanced);
  const settings = useVoiceSettings(active, path);
  // 两栏布局会按路径重建右页。仅在这次进入隐私页时传递搜索词，不进 URL 或浏览器存储。
  const [exportFilter, setExportFilter] = useState("");
  useLayoutEffect(() => {
    if (path !== "/device/voice/priv") setExportFilter("");
  }, [path]);
  return (
    <Settings.Provider value={{ ...settings, exportFilter, setExportFilter }}>
      {/* 本机 AI 调试入口由宿主提供，官方小智模式下高级页的 AI 测试卡片也要实时状态 */}
      <BuiltinProvider active={active && (settings.mode === "builtin" || onAdvanced)}>{children}</BuiltinProvider>
    </Settings.Provider>
  );
}

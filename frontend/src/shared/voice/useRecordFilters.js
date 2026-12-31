import { useState } from "react";

// 这两页的筛选只影响当前列表，保留外壳写入的历史序号和其他参数。
export function useRecordFilters() {
  const [params, setParams] = useState(() => new URLSearchParams(globalThis.location?.search));
  const change = (key, value) => {
    const url = new URL(window.location.href);
    if (value === "all" || !value) url.searchParams.delete(key);
    else url.searchParams.set(key, value);
    window.history.replaceState(window.history.state, "", url);
    setParams(url.searchParams);
  };
  return [params, change];
}

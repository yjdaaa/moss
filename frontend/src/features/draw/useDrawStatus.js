import { useCallback, useEffect, useState } from "react";

const readingMs = (text) => 3500 + 90 * text.length;

/**
 * 画布上的一句话提示：看完自己消失，字多就多留一会儿。
 * 没成功、要去设备旁看一眼的用 `{ sticky: true }`，留到用户关掉或有新的提示。
 */
export function useDrawStatus() {
  const [notice, setNotice] = useState({ text: "", sticky: false });
  const setStatus = useCallback((next, { sticky = false } = {}) => {
    setNotice((prev) => {
      if (typeof next !== "function") return { text: next, sticky };
      const text = next(prev.text);
      return text === prev.text ? prev : { ...prev, text };
    });
  }, []);
  useEffect(() => {
    if (!notice.text || notice.sticky) return undefined;
    const timer = setTimeout(() => setNotice({ text: "", sticky: false }), readingMs(notice.text));
    return () => clearTimeout(timer);
  }, [notice]);
  return { status: notice.text, statusSticky: notice.sticky, setStatus };
}

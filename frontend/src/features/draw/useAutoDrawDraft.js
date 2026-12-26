import { useEffect, useRef } from "react";

// 同一版输入只自动尝试一次。错误（包括 device_busy）等待手动重试或修改。
export function useAutoDrawDraft({ enabled, inputKey, needsDraft, generatePreview }) {
  const generate = useRef(generatePreview);
  generate.current = generatePreview;
  const attempted = useRef("");
  useEffect(() => {
    attempted.current = "";
  }, [inputKey]);
  useEffect(() => {
    if (!enabled || !needsDraft || attempted.current === inputKey) return undefined;
    const timer = setTimeout(() => {
      attempted.current = inputKey;
      void generate.current(true);
    }, 500);
    return () => clearTimeout(timer);
  }, [enabled, inputKey, needsDraft]);
}

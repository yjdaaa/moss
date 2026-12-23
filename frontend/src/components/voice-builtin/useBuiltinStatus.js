import { useCallback, useEffect, useRef, useState } from "react";
import { showAlert } from "../../appDialog.js";
import { VOICE_BUILTIN_STATUS_EVENT, voiceApi } from "../../voiceApi.js";
import { createPollRunner } from "../../pollGuard.js";
import {
  VOICE_POLL_MS,
  reportedBenchWindows,
  voiceErrorText,
  withBenchWindowEnded,
} from "../../voiceState.js";

/** 内置服务状态：每 4 秒刷新（官方小智链路下暂停后台周期轮询，切回内置时立即刷新）；`busy` 在本服务的各部分之间共享，避免并发操作。 */
export function useBuiltinStatus({ pollEnabled = true } = {}) {
  const [status, rawSetStatus] = useState(null);
  const [busy, setBusy] = useState("");
  const mounted = useRef(true);
  const versionRef = useRef(0);
  const staticGifsRef = useRef({ goggle_bot_gifs: null, screen_style_gifs: null });

  const mergeStaticGifs = useCallback((next) => {
    if (!next || typeof next !== "object") return next;
    if (next.goggle_bot_gifs) staticGifsRef.current.goggle_bot_gifs = next.goggle_bot_gifs;
    if (next.screen_style_gifs) staticGifsRef.current.screen_style_gifs = next.screen_style_gifs;
    const needBot = !next.goggle_bot_gifs && Boolean(staticGifsRef.current.goggle_bot_gifs);
    const needStyle = !next.screen_style_gifs && Boolean(staticGifsRef.current.screen_style_gifs);
    if (needBot || needStyle) {
      return {
        ...next,
        ...(needBot ? { goggle_bot_gifs: staticGifsRef.current.goggle_bot_gifs } : {}),
        ...(needStyle ? { screen_style_gifs: staticGifsRef.current.screen_style_gifs } : {}),
      };
    }
    return next;
  }, []);

  const setStatus = useCallback((next) => {
    versionRef.current += 1;
    rawSetStatus((prev) => {
      const resolved = typeof next === "function" ? next(prev) : next;
      return mergeStaticGifs(resolved);
    });
  }, [mergeStaticGifs]);

  // 2026-11-05：对话进行中按 140ms 轮询；上一次请求未返回时跳过本节拍，卸载后与动作改写状态后丢弃旧响应
  const pollRef = useRef(null);
  if (!pollRef.current) {
    pollRef.current = createPollRunner(async (isCurrent) => {
      const ver = versionRef.current;
      const fresh = () => mounted.current && isCurrent() && versionRef.current === ver;
      try {
        const useLite = Boolean(
          staticGifsRef.current.goggle_bot_gifs && staticGifsRef.current.screen_style_gifs,
        );
        const next = await voiceApi.builtinStatus(useLite ? { lite: true } : undefined);
        if (!useLite && next && !next.error) {
          if (next.goggle_bot_gifs) staticGifsRef.current.goggle_bot_gifs = next.goggle_bot_gifs;
          if (next.screen_style_gifs) staticGifsRef.current.screen_style_gifs = next.screen_style_gifs;
        }
        if (fresh()) rawSetStatus(mergeStaticGifs(next));
      } catch (error) {
        // 读过一次后保留上次状态，只标出刷新失败；不卸载各分组，避免丢失未保存的填写
        if (fresh()) {
          rawSetStatus((prev) => (prev && !prev.error ? { ...prev, poll_error: voiceErrorText(error) } : { error: voiceErrorText(error) }));
        }
      }
    });
  }
  // 定时节拍：有请求在途就跳过，不叠加
  const pollTick = useCallback(() => pollRef.current(), []);
  // 操作后主动刷新：有旧请求在途时等它结束再补拉一次，不静默跳过
  const refresh = useCallback(() => pollRef.current.request(), []);
  // 「立即结束测试」成功后两处入口都走这里：setStatus 递增版本号，点击前发出的旧轮询响应全部作废，不会再写回“已锁定”
  const benchWindowEnded = useCallback((deviceId) => {
    setStatus((prev) => withBenchWindowEnded(prev, deviceId));
    void refresh();
  }, [setStatus, refresh]);

  const activeTurn = Boolean(
    status?.running
    && Array.isArray(status?.sessions)
    && status.sessions.some((item) => item?.state === "listening" || item?.state === "thinking" || item?.state === "speaking"),
  );

  useEffect(() => {
    mounted.current = true;
    void refresh();
    const onExternalStatus = (event) => {
      const cmd = event?.detail?.command;
      const next = event?.detail?.status;
      if (
        mounted.current &&
        next &&
        (cmd === "voice_device_set_status" || cmd === "voice_device_rename" || cmd === "voice_device_remove" || cmd === "voice_local_save")
      ) {
        setStatus(next);
      }
    };
    if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
      window.addEventListener(VOICE_BUILTIN_STATUS_EVENT, onExternalStatus);
    }
    return () => {
      mounted.current = false;
      pollRef.current?.invalidate();
      if (typeof window !== "undefined" && typeof window.removeEventListener === "function") {
        window.removeEventListener(VOICE_BUILTIN_STATUS_EVENT, onExternalStatus);
      }
    };
  }, [refresh, setStatus]);

  // 测试时间窗进行中即使分组已收起也继续刷新：组头仍在显示“物理动作已锁定”，不能停在旧状态
  const benchWindows = reportedBenchWindows(status);
  const polling = pollEnabled || benchWindows.length > 0;
  const nextBenchExpiryMs = Math.min(
    ...benchWindows.map((w) => w.expires_at * 1000).filter((ms) => ms > Date.now()),
  );
  useEffect(() => {
    if (!Number.isFinite(nextBenchExpiryMs)) return undefined;
    // 到期当刻换一个状态引用让摘要按新时间重算，不等下一次刷新返回；提前触发时会按剩余时间重新定时
    const timer = setTimeout(() => {
      rawSetStatus((prev) => (prev ? { ...prev } : prev));
      void refresh();
    }, nextBenchExpiryMs - Date.now());
    return () => clearTimeout(timer);
  }, [nextBenchExpiryMs, status, refresh]);

  const prevPollEnabledRef = useRef(polling);
  useEffect(() => {
    if (!polling) {
      prevPollEnabledRef.current = false;
      return undefined;
    }
    if (!prevPollEnabledRef.current && !document.hidden) {
      void refresh();
    }
    prevPollEnabledRef.current = true;
    const intervalMs = activeTurn && pollEnabled ? 140 : VOICE_POLL_MS;
    const timer = setInterval(() => {
      if (!document.hidden) void pollTick();
    }, intervalMs);
    const onVisibility = () => {
      if (!document.hidden) void refresh();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [activeTurn, pollEnabled, polling, pollTick, refresh]);
  const act = useCallback(async (label, action) => {
    setBusy(label);
    try {
      const next = await action();
      if (mounted.current && next) setStatus(next);
      return next;
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: `${label}失败`, tone: "error" });
      return null;
    } finally {
      if (mounted.current) setBusy("");
    }
  }, [setStatus]);

  return { status, setStatus, busy, setBusy, act, refresh, benchWindowEnded };
}

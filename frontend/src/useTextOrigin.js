// 文字对刀起点全局设置的读写与页面同步（2026-11-17，技术书 r48；做法同 useEngraveRoute.js）：值只存在后端，
// 挂载、窗口重新获得焦点 / 切回可见时重读；改了先切换界面再保存，失败回到原值并提示。
// 局域网（手机连电脑）只读：改动只对本次生效，不保存、不弹窗。纯逻辑见 textOrigin.js。

import { useCallback, useEffect, useRef, useState } from "react";
import { getJson, postJson } from "./api/client.js";
import { showAlert } from "./appDialog.js";
import { isReadOnlyReferenceClient } from "./authSession.js";
import {
  DEFAULT_TEXT_ORIGIN,
  TEXT_ORIGINS,
  TEXT_ORIGIN_EVENT,
  normalizeTextOrigin,
  textOriginFromResponse,
  textOriginSaveOutcome,
} from "./textOrigin.js";

let lastKnownOrigin = null;
let pendingSaves = 0;

function broadcast(origin) {
  lastKnownOrigin = origin;
  try {
    window.dispatchEvent(new CustomEvent(TEXT_ORIGIN_EVENT, { detail: { origin } }));
  } catch (_error) {
    // 非浏览器环境：只记住值
  }
}

/** 从 `/api/system/info` 全局轮询响应同步文字对刀起点（多窗口联动；值变化且无在途保存时广播）。 */
export function syncTextOriginFromSystemInfo(rawOrigin) {
  if (!TEXT_ORIGINS.includes(rawOrigin)) return false;
  if (pendingSaves === 0 && rawOrigin !== lastKnownOrigin) {
    broadcast(rawOrigin);
    return true;
  }
  return false;
}

/** 从后端读一次；读到新值时广播。失败返回 null。 */
export async function fetchTextOrigin() {
  const res = await getJson("/api/text-origin");
  const origin = textOriginFromResponse(res);
  if (origin && pendingSaves === 0 && origin !== lastKnownOrigin) broadcast(origin);
  return pendingSaves === 0 ? origin : null;
}

/** `{ origin, setOrigin, readOnly }`。 */
export function useTextOrigin() {
  const readOnly = isReadOnlyReferenceClient();
  const [origin, setOriginState] = useState(() => lastKnownOrigin || DEFAULT_TEXT_ORIGIN);
  const originRef = useRef(origin);
  const readOnlyOverriddenRef = useRef(false);
  useEffect(() => {
    originRef.current = origin;
  });

  useEffect(() => {
    let alive = true;
    const onOrigin = (event) => {
      if (!alive || (readOnly && readOnlyOverriddenRef.current)) return;
      setOriginState(normalizeTextOrigin(event?.detail?.origin));
    };
    const refresh = () => {
      if (readOnly && readOnlyOverriddenRef.current) return;
      fetchTextOrigin().then((next) => {
        if (alive && next && !(readOnly && readOnlyOverriddenRef.current)) {
          setOriginState(next);
        }
      }).catch(() => {});
    };
    const onVisibility = () => {
      if (document.visibilityState === "visible") refresh();
    };
    window.addEventListener(TEXT_ORIGIN_EVENT, onOrigin);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", onVisibility);
    refresh();
    return () => {
      alive = false;
      window.removeEventListener(TEXT_ORIGIN_EVENT, onOrigin);
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [readOnly]);

  const setOrigin = useCallback(async (next) => {
    const target = normalizeTextOrigin(next);
    const previous = originRef.current;
    if (target === previous) return;
    if (readOnly) {
      // 手机 / 局域网只读：标记本地本次覆盖，防止 focus / 轮询把临时选择静默冲回电脑默认值
      readOnlyOverriddenRef.current = true;
      setOriginState(target);
      return;
    }
    pendingSaves += 1;
    broadcast(target);
    let outcome;
    try {
      outcome = textOriginSaveOutcome(await postJson("/api/text-origin", { origin: target }), previous);
    } catch (error) {
      outcome = textOriginSaveOutcome({ ok: false, error: error?.message || String(error) }, previous);
    } finally {
      pendingSaves -= 1;
    }
    broadcast(outcome.origin);
    if (outcome.error) void showAlert(outcome.error, { title: "对刀起点没有切换", tone: "warning" });
  }, [readOnly]);

  return { origin, setOrigin, readOnly };
}

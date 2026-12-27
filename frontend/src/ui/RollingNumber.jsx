import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ROLLING_NUMBER_DURATION_MS, prefersReducedMotion } from "./spring.js";

const cx = (...parts) => parts.filter(Boolean).join(" ");
const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;
const DIGIT_RE = /^\d$/;

/**
 * 纯函数：比较新旧文本，决定是否逐位滚动。
 * - 长度变化、含非数字字符变动、或无数字变动时返回 null（直接替换，不滚动）；
 * - 仅变化位为数字且总长度相同时返回逐字符槽位，未变位保持静止。
 */
export function diffRollingChars(prevText, nextText) {
  const prev = String(prevText ?? "");
  const next = String(nextText ?? "");
  if (!prev || !next || prev === next) return null;
  const prevChars = Array.from(prev);
  const nextChars = Array.from(next);
  if (prevChars.length !== nextChars.length) return null;

  let changedCount = 0;
  const slots = new Array(nextChars.length);
  for (let i = 0; i < nextChars.length; i += 1) {
    const a = prevChars[i];
    const b = nextChars[i];
    const changed = a !== b;
    if (changed) {
      // 只滚数字位；非数字文字（如“进度未知”/前缀变化）一律直接替换
      if (!DIGIT_RE.test(a) || !DIGIT_RE.test(b)) return null;
      changedCount += 1;
    }
    slots[i] = { prev: a, next: b, changed };
  }
  return changedCount > 0 ? slots : null;
}

/**
 * 逐位滚动数字（仅滚变化的那一位）：
 * - 真实文字照常保留在 `.m-roll-real` 供读屏软件与测试读取（元素 textContent / innerText 始终纯净）；
 * - 滚动中的新旧数字通过伪元素 `::before` / `::after` 渲染，不向 DOM 注入重复文本节点；
 * - 百分比设 `direction="up"`（往上滚），剩余时间设 `direction="down"`（往下滚）；
 * - `animate=false`（过期、未知状态）或“减少动态效果”时直接换字并清空旧基线，绝不滚出假进度。
 */
export function RollingNumber({
  text = "",
  direction = "up",
  animate = true,
  as: Tag = "span",
  className = "",
  ...rest
}) {
  const valueStr = String(text ?? "");
  const prevTextRef = useRef(animate ? valueStr : "");
  const genRef = useRef(0);
  const timerRef = useRef(0);
  const [rollState, setRollState] = useState(null);

  useIsomorphicLayoutEffect(() => {
    const clearTimer = () => {
      if (timerRef.current) {
        window.clearTimeout(timerRef.current);
        timerRef.current = 0;
      }
    };

    if (!animate) {
      clearTimer();
      prevTextRef.current = "";
      setRollState(null);
      return clearTimer;
    }

    const prev = prevTextRef.current;
    prevTextRef.current = valueStr;
    if (!prev || prev === valueStr || prefersReducedMotion()) {
      clearTimer();
      setRollState(null);
      return clearTimer;
    }

    const slots = diffRollingChars(prev, valueStr);
    if (!slots) {
      clearTimer();
      setRollState(null);
      return clearTimer;
    }

    clearTimer();
    genRef.current += 1;
    const gen = genRef.current;
    setRollState({ text: valueStr, slots, gen, direction: direction === "down" ? "down" : "up" });
    timerRef.current = window.setTimeout(() => {
      timerRef.current = 0;
      setRollState((cur) => (cur && cur.gen === gen ? null : cur));
    }, ROLLING_NUMBER_DURATION_MS + 20);

    return clearTimer;
  }, [valueStr, animate, direction]);

  const activeRoll = Boolean(animate && rollState && rollState.text === valueStr);

  return (
    <Tag className={cx("m-roll m-num", activeRoll && "is-rolling", className)} {...rest}>
      <span className="m-roll-real">{valueStr}</span>
      {activeRoll ? (
        <span className="m-roll-track" aria-hidden="true">
          {rollState.slots.map((slot, idx) => (
            <span
              key={slot.changed ? `${idx}-${rollState.gen}` : `s-${idx}`}
              className={cx(
                "m-roll-ch",
                slot.changed && (rollState.direction === "down" ? "is-down" : "is-up"),
              )}
              data-prev={slot.prev}
              data-next={slot.next}
            />
          ))}
        </span>
      ) : null}
    </Tag>
  );
}

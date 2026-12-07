import React, { useState } from "react";

/**
 * 受控数字输入框（编辑期字符串草稿）：
 * 避免父组件 `Number(e.target.value)` 在用户退格清空或输入小数点中途将 `""` 瞬间回弹为 `0`；
 * 外部切换数值（如切换材料、还原默认）时自动同步，失焦时清空草稿归一化显示。
 */
export function DraftNumberInput({
  value,
  onChangeValue,
  onBlur: externalOnBlur,
  ...rest
}) {
  const [draft, setDraft] = useState(null);
  const [prevValue, setPrevValue] = useState(value);
  const numVal = Number(value);
  const hasFinite = value !== "" && value !== null && value !== undefined && Number.isFinite(numVal);
  const externalText = hasFinite ? String(value) : "";

  if (!Object.is(prevValue, value)) {
    setPrevValue(value);
    if (draft !== null) {
      const parsedDraft = Number(draft);
      const sameNumeric =
        draft !== "" && draft !== "-" && Number.isFinite(parsedDraft) && hasFinite && Math.abs(parsedDraft - numVal) < 1e-9;
      const bothBlank = (draft === "" || draft === "-") && !hasFinite;
      if (!sameNumeric && !bothBlank) {
        setDraft(null);
      }
    }
  }

  const displayed = draft !== null ? draft : externalText;

  return (
    <input
      {...rest}
      type="number"
      value={displayed}
      onChange={(e) => {
        const raw = e.target.value;
        setDraft(raw);
        if (raw === "" || raw === "-") {
          onChangeValue(NaN);
          return;
        }
        onChangeValue(Number(raw));
      }}
      onBlur={(e) => {
        setDraft(null);
        externalOnBlur?.(e);
      }}
    />
  );
}

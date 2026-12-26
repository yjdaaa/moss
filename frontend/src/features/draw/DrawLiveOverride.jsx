import React from "react";
import { useLiveOverride } from "../../engrave/useLiveOverride.js";
import { Button, Row, Warn } from "../../ui/index.js";

/** 边刻边调功率和速度：只发给正在刻的那台机器。 */
export function DrawLiveOverride({ target, onLog }) {
  const { busyAction, error, sendOverride } = useLiveOverride({ explicitTarget: target, onLog });
  return <div id="draw-live-override-bar" role="group" aria-label="边刻边调功率和速度">
    {[["power", "功率"], ["feed", "速度"]].map(([kind, label]) => (
      <Row key={kind} title={label} subtitle="边刻边调" trailing={
        [["minus", "minus_10", "−10%"], ["reset", "reset", "100%"], ["plus", "plus_10", "+10%"]].map(([id, action, text]) => (
          <Button key={id} size="sm" id={`draw-override-${kind}-${id}`} aria-label={`${label} ${text}`} disabled={Boolean(busyAction)}
            onClick={() => void sendOverride(`${kind}_override_${action}`)}>{text}</Button>
        ))
      } />
    ))}
    {error && <Warn tone="error" id="draw-live-override-error">{error}</Warn>}
  </div>;
}

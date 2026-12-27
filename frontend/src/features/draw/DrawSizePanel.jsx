import React from "react";
import { formatWorkspaceLimitsLabel, workspaceLimitsExceedsHardwareWarning } from "../../shared/device/deviceConnection.js";
import { Button, CardBlock, Field, Group, Row, Segmented, Warn } from "../../ui/index.js";

/** 大小和起点。留空就按画板上实际大小刻；起点决定开刻前激光头对准哪里。 */
export function DrawSizePanel({ form, updateForm, maxWidthMm = 100, maxHeightMm = 100, workspaceLimits = null, onResetManualLimits = null }) {
  const limitW = Number(maxWidthMm) > 0 ? Number(maxWidthMm) : 100;
  const limitH = Number(maxHeightMm) > 0 ? Number(maxHeightMm) : 100;
  const limits = workspaceLimits ? formatWorkspaceLimitsLabel(workspaceLimits)
    : limitW === 100 && limitH === 100 ? "默认 100" : `固件 ${limitW}×${limitH}`;
  const exceeded = workspaceLimits ? workspaceLimitsExceedsHardwareWarning(workspaceLimits) : "";
  const field = (key, label, limit) => (
    <Field id={`draw-${key}-mm`} type="number" label={label} unit="mm" min={0} max={limit} step={0.1}
      placeholder={`自动 (≤${limit})`} value={form[`${key}_mm`]} onChange={(value) => updateForm(`${key}_mm`, value)} />
  );
  return <>
    <Group label="成品大小" note="留空就按画板上实际大小刻；只填一个，另一个按比例算。超出机器范围会自动缩小。">
      <div className="m-make-inline-grid" id="draw-size-fields">
        {field("width", "宽", limitW)}
        {field("height", "高", limitH)}
      </div>
      <Row id="draw-workspace-limits-meta" title="当前机器行程" value={`${limits} mm`}
        trailing={workspaceLimits?.has_manual && onResetManualLimits
          ? <Button size="sm" id="draw-restore-hardware-limits" onClick={onResetManualLimits}>恢复为固件值</Button> : null} />
      {exceeded ? <CardBlock><Warn id="draw-limits-exceed-warning">{exceeded}</Warn></CardBlock> : null}
    </Group>
    <Group label="开刻前，激光头对准" note="走边框和正式刻都从这里开始。">
      <CardBlock>
        <Segmented id="draw-origin" label="开刻前，激光头对准" value={form.origin} onChange={(value) => updateForm("origin", value)}
          options={[{ value: "center", label: "图案正中间" }, { value: "lower_left", label: "图案左下角" }]} />
      </CardBlock>
    </Group>
  </>;
}

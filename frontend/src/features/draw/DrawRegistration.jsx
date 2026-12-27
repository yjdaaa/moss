import React from "react";
import {
  POINTER_DURATION_OPTIONS,
  POINTER_POWER_OPTIONS,
  REGISTRATION_ANCHORS,
  registrationSummary,
} from "../../shared/device/registrationState.js";
import { Button, CardBlock, Disclosure, Field, Row, Segmented, Switch } from "../../ui/index.js";
import { useRegistration } from "../../shared/device/useRegistration.js";
import { PickRow } from "./PickRow.jsx";

const at = (point) => (point ? `已记下 ${point.x.toFixed(1)}, ${point.y.toFixed(1)}` : "还没记");

/** 对准两个标记点：往印好的东西上补刻。移动激光头用上面那一块，这里只记位置、点射和出对位预览。 */
export function DrawRegistration({ onOpenJog, workflow, ...options }) {
  const reg = useRegistration({ workflow, ...options });
  const { blocked, working } = reg;
  const replaceAt = (list, index, value) => list.map((item, i) => (i === index ? value : item));
  return (
    <Disclosure id="draw-registration" title="对准两个标记点" summary={reg.isRegistered ? "已对好" : "往印好的东西上补刻"} keepMounted>
      {reg.elsewhere && <p className="m-gnote is-warn" id="draw-reg-connected-elsewhere">
        现在连着的是{reg.elsewhere.modeLabel} {reg.elsewhere.targetText}，和选的机器不一样，请先连上要用的那台。
      </p>}
      {[0, 1].map((index) => <React.Fragment key={index}>
        <PickRow id={`draw-reg-anchor-${index + 1}`} title={`第 ${index + 1} 个标记，对应图案的`} value={reg.anchors[index]} disabled={blocked}
          options={REGISTRATION_ANCHORS} onSelect={(value) => reg.setAnchors(replaceAt(reg.anchors, index, value))} />
        {reg.anchors[index] === "custom" && <div className="m-make-inline-grid">
          {[["x", "离左边"], ["y", "离下边"]].map(([axis, label]) => (
            <Field key={axis} id={`draw-reg-custom-${index + 1}-${axis}`} type="number" step={0.1} unit="mm" label={label} value={reg.custom[index][axis]}
              onChange={(value) => reg.setCustom(replaceAt(reg.custom, index, { ...reg.custom[index], [axis]: value }))} />
          ))}
        </div>}
        <Row title={index ? "再移到第 2 个标记上" : "把激光头移到第 1 个标记上"} subtitle={at(reg.points[index])} trailing={<>
          {onOpenJog && index === 0 && <Button size="sm" id="draw-reg-open-head-jog" onClick={onOpenJog}>去移动</Button>}
          <Button size="sm" id={`draw-reg-record-${index + 1}`} disabled={blocked || (index === 1 && !reg.points[0])} onClick={() => reg.record(index)}>
            {working === `record-${index}` ? "正在读…" : "记下位置"}
          </Button>
        </>} />
      </React.Fragment>)}
      <Row title="用微弱激光照一下位置" subtitle="机器没有红光点时用。会真的出光，每次都要确认" trailing={
        <Switch id="draw-reg-pointer-enable" label="用微弱激光照一下位置" checked={reg.pointerEnabled} disabled={blocked} onChange={reg.setPointerEnabled} />
      } />
      {reg.pointerEnabled && <>
        <Row title="功率" trailing={<Segmented size="sm" id="draw-reg-pointer-power" label="点射功率" value={reg.pointerPower} disabled={blocked}
          onChange={reg.setPointerPower} options={POINTER_POWER_OPTIONS.map(({ value, label }) => ({ value, label: label.replace(/（.*/, "") }))} />} />
        <Row title="照多久" trailing={<Segmented size="sm" id="draw-reg-pointer-duration" label="点射时长" value={reg.pointerDuration} disabled={blocked}
          onChange={reg.setPointerDuration} options={POINTER_DURATION_OPTIONS.map((ms) => ({ value: ms, label: `${ms} 毫秒` }))} />} />
        <CardBlock><Button size="sm" id="draw-reg-pointer-fire" disabled={blocked} onClick={reg.firePointer}>{working === "fire" ? "正在照…" : "照一下"}</Button></CardBlock>
      </>}
      <Row title="允许跟着放大缩小" subtitle="印出来的大小和原图不一样时打开；不开时，差超过 5% 不会生成" trailing={
        <Switch id="draw-reg-allow-scale" label="允许跟着放大缩小" checked={reg.allowScale} disabled={blocked} onChange={reg.setAllowScale} />
      } />
      <CardBlock className="m-draw-actions-row">
        <Button size="sm" variant="pri" id="draw-reg-preview" disabled={blocked || !reg.points[0] || !reg.points[1] || !reg.source?.workflow_id}
          onClick={reg.createPreview}>{working === "preview" ? "正在生成…" : "生成对位预览"}</Button>
        <Button size="sm" id="draw-reg-reset" disabled={blocked} onClick={reg.reset}>重新来</Button>
      </CardBlock>
      <p className="m-gnote">记完第 2 个就别再动激光头，刻的时候从那里开始。生成后先走一圈边框再刻。</p>
      {reg.isRegistered && <ul className="m-gnote" id="draw-reg-result">
        {registrationSummary(workflow.registration).map((line) => <li key={line}>{line}</li>)}
      </ul>}
    </Disclosure>
  );
}

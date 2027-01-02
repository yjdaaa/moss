import React from "react";
import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp } from "lucide-react";
import {
  JOG_STEPS_MM,
  POINTER_DURATION_OPTIONS,
  POINTER_POWER_OPTIONS,
  REGISTRATION_ANCHORS,
  REGISTRATION_SESSION_KEY,
  registrationSummary,
} from "../../device/registrationState.js";
import { useRegistration } from "../../device/useRegistration.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../../state/hardwareStatus.js";
import { Button, CardBlock, Disclosure, Field, Row, Segmented, Switch, Warn } from "../../../ui/index.js";
import { PickRow } from "./PickRow.jsx";

const pointSubtitle = (point) =>
  point
    ? `已记下 ${point.x.toFixed(2)}, ${point.y.toFixed(2)}（${String(point.frame || "").toUpperCase()}）`
    : "还没记";

const designSubtitle = (point) =>
  point ? `设计坐标 ${point.x.toFixed(2)}, ${point.y.toFixed(2)} mm` : "未确定坐标";

const JOG_DIRS = [
  [ArrowUp, 0, 1, "y+", "up", "向上"],
  [ArrowLeft, -1, 0, "x-", "left", "向左"],
  [ArrowRight, 1, 0, "x+", "right", "向右"],
  [ArrowDown, 0, -1, "y-", "down", "向下"],
];

/**
 * 统一两点对位组件（画板「预览与任务」与开刻弹层「更多设置」共用）：
 * - 单层 Disclosure，点一次即展开；
 * - 传 `onOpenJog`（画板）时提供「去移动」跳到上方移头面板；不传时提供内置点动（经确认开启，步长 + 十字方向键）；
 * - 点射默认关闭、每次确认、功率 ≤1%（S10）/ 时长 ≤200 ms；生成前复核第 2 点位置，安全门禁与发送条件不变。
 */
export function DrawRegistration({
  onOpenJog = null,
  workflow,
  idPrefix = "draw-reg",
  rootId = "draw-registration",
  sessionKey = REGISTRATION_SESSION_KEY,
  leading = null,
  ...options
}) {
  const reg = useRegistration({ workflow, sessionKey, ...options });
  const { blocked, working } = reg;
  const externalBusy = isExternalMachineBusy(options.connectionStatus, false);
  const externalBusyReason = externalBusy ? externalMachineBusyReason(options.connectionStatus) : "";
  const replaceAt = (list, index, value) => list.map((item, i) => (i === index ? value : item));
  const summaryLines = reg.isRegistered ? registrationSummary(workflow?.registration) : [];
  const summaryText = reg.isRegistered
    ? summaryLines.length > 0
      ? `已对好 · ${summaryLines[0]}`
      : "已对好"
    : "往印好的东西上补刻";

  return (
    <Disclosure
      id={rootId}
      title="对准两个标记点"
      leading={leading}
      summary={summaryText}
      keepMounted
    >
      {reg.elsewhere ? (
        <CardBlock>
          <Warn id={`${idPrefix}-connected-elsewhere`}>
            现在连着的是{reg.elsewhere.modeLabel} {reg.elsewhere.targetText}，和选的机器不一样，请先连上要用的那台。
          </Warn>
        </CardBlock>
      ) : null}
      {externalBusy && externalBusyReason ? (
        <CardBlock>
          <Warn id={`${idPrefix}-external-busy`}>{externalBusyReason}</Warn>
        </CardBlock>
      ) : null}
      {!reg.bounds ? (
        <p className="m-gnote" id={`${idPrefix}-no-bounds`}>
          先生成加工轨迹；外部导入、没有相对起点范围的刀路不能选角点，可选「自定义」。
        </p>
      ) : null}

      {[0, 1].map((index) => (
        <React.Fragment key={index}>
          <PickRow
            id={`${idPrefix}-anchor-${index + 1}`}
            title={`第 ${index + 1} 个标记，对应图案的`}
            subtitle={designSubtitle(reg.design[index])}
            value={reg.anchors[index]}
            disabled={blocked}
            options={REGISTRATION_ANCHORS}
            onSelect={(value) => reg.setAnchors(replaceAt(reg.anchors, index, value))}
          />
          {reg.anchors[index] === "custom" ? (
            <div className="m-reg-grid">
              {[
                ["x", "离左边"],
                ["y", "离下边"],
              ].map(([axis, label]) => (
                <Field
                  key={axis}
                  id={`${idPrefix}-custom-${index + 1}-${axis}`}
                  type="number"
                  step={0.1}
                  unit="mm"
                  label={label}
                  disabled={blocked}
                  value={reg.custom[index][axis]}
                  onChange={(value) =>
                    reg.setCustom(replaceAt(reg.custom, index, { ...reg.custom[index], [axis]: value }))
                  }
                />
              ))}
            </div>
          ) : null}
        </React.Fragment>
      ))}

      {!onOpenJog ? (
        <>
          <Row
            title="移动激光头"
            subtitle={reg.jogArmed ? "激光关闭，每点一次立刻移动" : "激光关闭，开启前会先确认"}
            trailing={
              reg.jogArmed ? (
                <Button size="sm" onClick={() => reg.setJogArmed(false)}>
                  关闭点动
                </Button>
              ) : (
                <Button
                  size="sm"
                  id={`${idPrefix}-arm-jog`}
                  disabled={blocked || externalBusy}
                  onClick={reg.armJog}
                >
                  开启点动
                </Button>
              )
            }
          />
          {reg.jogArmed ? (
            <CardBlock className="m-reg-jog">
              <Segmented
                size="sm"
                id={`${idPrefix}-step`}
                label="点动步长"
                value={reg.step}
                disabled={blocked || externalBusy}
                onChange={reg.setStep}
                options={JOG_STEPS_MM.map((value) => ({ value, label: `${value} mm` }))}
              />
              <div className="m-reg-jog-pad" role="group" aria-label="十字点动方向">
                {JOG_DIRS.map(([Icon, dx, dy, key, area, dirLabel]) => (
                  <Button
                    key={key}
                    id={`${idPrefix}-jog-${key}`}
                    style={{ gridArea: area }}
                    disabled={blocked || externalBusy}
                    onClick={() => reg.jog(dx, dy)}
                    aria-label={`${dirLabel}移动 ${reg.step} mm`}
                    title={`${key.toUpperCase()} 方向移动 ${reg.step} mm`}
                  >
                    <Icon size={16} aria-hidden="true" />
                  </Button>
                ))}
              </div>
            </CardBlock>
          ) : null}
        </>
      ) : null}

      {[0, 1].map((index) => (
        <Row
          key={`rec-${index}`}
          title={index ? "再移到第 2 个标记上" : "把激光头移到第 1 个标记上"}
          subtitle={pointSubtitle(reg.points[index])}
          trailing={
            <>
              {onOpenJog && index === 0 ? (
                <Button size="sm" id={`${idPrefix}-open-head-jog`} onClick={onOpenJog}>
                  去移动
                </Button>
              ) : null}
              <Button
                size="sm"
                id={`${idPrefix}-record-${index + 1}`}
                disabled={blocked || (index === 1 && !reg.points[0])}
                busy={working === `record-${index}`}
                title="只读取激光头当前位置（状态查询），不移动机器"
                onClick={() => reg.record(index)}
              >
                {working === `record-${index}` ? "正在读…" : "记下位置"}
              </Button>
            </>
          }
        />
      ))}

      <Row
        title="用微弱激光照一下位置"
        subtitle="机器没有红光点时用。会真的出光，每次都要确认"
        trailing={
          <Switch
            id={`${idPrefix}-pointer-enable`}
            label="用微弱激光照一下位置"
            checked={reg.pointerEnabled}
            disabled={blocked}
            onChange={reg.setPointerEnabled}
          />
        }
      />
      {reg.pointerEnabled ? (
        <>
          <Row
            title="功率"
            trailing={
              <Segmented
                size="sm"
                id={`${idPrefix}-pointer-power`}
                label="点射功率"
                value={reg.pointerPower}
                disabled={blocked}
                onChange={reg.setPointerPower}
                options={POINTER_POWER_OPTIONS.map(({ value, label }) => ({
                  value,
                  label: label.replace(/（.*/, ""),
                }))}
              />
            }
          />
          <Row
            title="照多久"
            trailing={
              <Segmented
                size="sm"
                id={`${idPrefix}-pointer-duration`}
                label="点射时长"
                value={reg.pointerDuration}
                disabled={blocked}
                onChange={reg.setPointerDuration}
                options={POINTER_DURATION_OPTIONS.map((ms) => ({ value: ms, label: `${ms} 毫秒` }))}
              />
            }
          />
          <CardBlock>
            <Button
              size="sm"
              id={`${idPrefix}-pointer-fire`}
              disabled={blocked || externalBusy}
              busy={working === "fire"}
              title="激光头不动，原地以极低功率打一个点后自动关光；机器须空闲（Idle）"
              onClick={reg.firePointer}
            >
              {working === "fire" ? "正在照…" : "照一下"}
            </Button>
          </CardBlock>
        </>
      ) : null}

      <Row
        title="允许跟着放大缩小"
        subtitle="印出来的大小和原图不一样时打开；不开时，差超过 5% 不会生成"
        trailing={
          <Switch
            id={`${idPrefix}-allow-scale`}
            label="允许跟着放大缩小"
            checked={reg.allowScale}
            disabled={blocked}
            onChange={reg.setAllowScale}
          />
        }
      />
      <CardBlock className="m-reg-actions">
        <Button
          size="sm"
          variant="pri"
          id={`${idPrefix}-preview`}
          disabled={blocked || !reg.points[0] || !reg.points[1] || !reg.source?.workflow_id}
          busy={working === "preview"}
          onClick={reg.createPreview}
        >
          {working === "preview" ? "正在生成…" : "生成对位预览"}
        </Button>
        <Button size="sm" id={`${idPrefix}-reset`} disabled={blocked} onClick={reg.reset}>
          重新来
        </Button>
      </CardBlock>
      <p className="m-gnote">
        记完第 2 个就别再动激光头，刻的时候从那里开始；生成前会再读一次位置核对。生成后先走边框再刻。
      </p>
      {reg.isRegistered && summaryLines.length > 0 ? (
        <ul className="m-gnote" id={`${idPrefix}-result`}>
          {summaryLines.map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
      ) : null}
    </Disclosure>
  );
}

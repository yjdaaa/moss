import React from "react";
import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp } from "lucide-react";
import { Button, Check, Field, Warn } from "../../../ui/index.js";
import {
  JOG_STEPS_MM,
  POINTER_DURATION_OPTIONS,
  POINTER_POWER_OPTIONS,
  REGISTRATION_ANCHORS,
  REGISTRATION_SESSION_KEY,
  registrationSummary,
} from "../../device/registrationState.js";
import { useRegistration } from "../../device/useRegistration.js";
import "./registration.css";

/**
 * 两点对位（2026-11-16，对齐 LightBurn Print and Cut，无摄像头）：默认收起。
 * 点动激光头（红光点，没有红光点时可开启低功率点射）到材料上两个实物标记 → 逐个“记录”（只发状态查询读位置）
 * → 生成对位预览。对位预览是新的 workflow（新文件、新 SHA-256），开刻前激光头停在第 2 个标记点上，发送照常二次确认。
 * 工作台与画板共用：`idPrefix` 区分元素 id，`sessionKey` 区分本页会话里记住的进度。
 */
export default function RegistrationPanel({
  workflow,
  connectionForm,
  connectionStatus = null,
  disabled,
  machineMotion,
  workArea = null,
  onLog,
  onRegistered,
  idPrefix = "wb-reg",
  rootId = "wb-registration",
  sessionKey = REGISTRATION_SESSION_KEY,
  externalJog = null,
}) {
  const {
    isRegistered, source, bounds, design, anchors, setAnchors, custom, setCustom, points, allowScale, setAllowScale,
    jogArmed, setJogArmed, step, setStep, working, pointerEnabled, setPointerEnabled, pointerPower, setPointerPower,
    pointerDuration, setPointerDuration, elsewhere, blocked, armJog, jog, firePointer, record, createPreview, reset,
  } = useRegistration({
    workflow, connectionForm, connectionStatus, disabled, machineMotion, workArea, onLog, onRegistered, sessionKey,
  });

  const pointText = (p) => (p ? `${p.x.toFixed(3)}, ${p.y.toFixed(3)}（${p.frame.toUpperCase()}）` : "未记录");
  const designText = (p) => (p ? `${p.x.toFixed(2)}, ${p.y.toFixed(2)} mm` : "—");

  return (
    <details className="m-reg" id={rootId}>
      <summary className="m-reg-head">
        <span className="m-reg-title">两点对位</span>
        <span className="m-reg-summary">
          {isRegistered
            ? `当前是对位结果：${registrationSummary(workflow.registration).slice(0, 2).join("，")}`
            : "材料上已有两个标记点时，点动对准后自动旋转平移刀路"}
        </span>
      </summary>
      <div className="m-reg-body">
        {elsewhere ? (
          <Warn id={`${idPrefix}-connected-elsewhere`}>
            当前连着的是{elsewhere.modeLabel} {elsewhere.targetText}，所选通道还没连接；请切回已连接的通道，或先连接所选通道。
          </Warn>
        ) : null}
        {!bounds ? (
          <p className="m-reg-note">先生成加工轨迹；外部导入、没有相对起点范围的刀路不能选角点，可选“自定义”。</p>
        ) : null}
        <div className="m-reg-anchors">
          {[0, 1].map((index) => (
            <label key={`anchor-${index}`} className="m-reg-field">
              <span>设计参考点 {index + 1}（{designText(design[index])}）</span>
              <select
                id={`${idPrefix}-anchor-${index + 1}`}
                className="m-reg-select"
                value={anchors[index]}
                disabled={blocked}
                onChange={(e) => {
                  const next = [...anchors];
                  next[index] = e.target.value;
                  setAnchors(next);
                }}
              >
                {REGISTRATION_ANCHORS.map((opt) => (
                  <option key={opt.value} value={opt.value}>{opt.label}</option>
                ))}
              </select>
              {anchors[index] === "custom" ? (
                <div className="m-reg-custom">
                  {["x", "y"].map((axis) => (
                    <Field
                      key={axis}
                      id={`${idPrefix}-custom-${index + 1}-${axis}`}
                      type="number"
                      step={0.1}
                      placeholder={axis === "x" ? "距左边 mm" : "距下边 mm"}
                      value={custom[index][axis]}
                      onChange={(val) => {
                        const next = custom.map((c) => ({ ...c }));
                        next[index][axis] = val;
                        setCustom(next);
                      }}
                    />
                  ))}
                </div>
              ) : null}
            </label>
          ))}
        </div>

        {externalJog ? (
          <div className="m-reg-row" id={`${idPrefix}-jog-external`}>
            <span className="m-reg-note">{externalJog.hint}</span>
            {externalJog.onOpen ? (
              <Button id={`${idPrefix}-open-head-jog`} size="sm" onClick={externalJog.onOpen}>
                {externalJog.openLabel || "打开移头面板"}
              </Button>
            ) : null}
          </div>
        ) : (
          <div className="m-reg-row">
            <span className="m-reg-note">点动（激光关闭）：</span>
            {jogArmed ? (
              <>
                <select
                  id={`${idPrefix}-step`}
                  className="m-reg-select"
                  style={{ width: "auto" }}
                  value={step}
                  onChange={(e) => setStep(Number(e.target.value))}
                  disabled={blocked}
                >
                  {JOG_STEPS_MM.map((value) => (
                    <option key={value} value={value}>{value} mm</option>
                  ))}
                </select>
                <div className="m-reg-jog-pad" role="group" aria-label="十字点动方向">
                  {[
                    [ArrowUp, 0, 1, "y+", "up", "向上"],
                    [ArrowLeft, -1, 0, "x-", "left", "向左"],
                    [ArrowRight, 1, 0, "x+", "right", "向右"],
                    [ArrowDown, 0, -1, "y-", "down", "向下"],
                  ].map(([Icon, dx, dy, key, area, dirLabel]) => (
                    <Button
                      key={key}
                      id={`${idPrefix}-jog-${key}`}
                      className={`m-reg-jog-${area}`}
                      disabled={blocked}
                      onClick={() => jog(dx, dy)}
                      aria-label={`${dirLabel}移动 ${step} mm`}
                      title={`${key.toUpperCase()} 方向移动 ${step} mm`}
                    >
                      <Icon size={16} aria-hidden="true" />
                    </Button>
                  ))}
                </div>
                <Button size="sm" onClick={() => setJogArmed(false)}>
                  关闭点动
                </Button>
              </>
            ) : (
              <Button id={`${idPrefix}-arm-jog`} size="sm" disabled={blocked} onClick={armJog}>
                开启点动
              </Button>
            )}
          </div>
        )}

        {/* 低功率点射（对齐 LightBurn “Fire”）：没有红光点的机器用来看清激光头在哪；默认关闭 */}
        <div className="m-reg-row">
          <Check
            id={`${idPrefix}-pointer-enable`}
            checked={pointerEnabled}
            disabled={blocked}
            onChange={setPointerEnabled}
            label="机器没有红光点时：低功率点射（会真实出光，每次都要确认）"
          />
          {pointerEnabled ? (
            <>
              <select
                id={`${idPrefix}-pointer-power`}
                className="m-reg-select"
                style={{ width: "auto" }}
                value={pointerPower}
                disabled={blocked}
                onChange={(e) => setPointerPower(Number(e.target.value))}
                title="功率上限 1%（S10），下发时按机器 $30 换算"
              >
                {POINTER_POWER_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>{opt.label}</option>
                ))}
              </select>
              <select
                id={`${idPrefix}-pointer-duration`}
                className="m-reg-select"
                style={{ width: "auto" }}
                value={pointerDuration}
                disabled={blocked}
                onChange={(e) => setPointerDuration(Number(e.target.value))}
                title="出光时长上限 200 ms"
              >
                {POINTER_DURATION_OPTIONS.map((ms) => (
                  <option key={ms} value={ms}>{ms} ms</option>
                ))}
              </select>
              <Button
                id={`${idPrefix}-pointer-fire`}
                size="sm"
                disabled={blocked}
                busy={working === "fire"}
                onClick={firePointer}
                title="激光头不动，原地以极低功率打一个点后自动关光；机器须空闲（Idle）"
              >
                {working === "fire" ? "点射中…" : "点射"}
              </Button>
            </>
          ) : null}
        </div>

        <div className="m-reg-points">
          {[0, 1].map((index) => (
            <div key={`point-${index}`} className="m-reg-point">
              <Button
                id={`${idPrefix}-record-${index + 1}`}
                size="sm"
                disabled={blocked || (index === 1 && !points[0])}
                busy={working === `record-${index}`}
                onClick={() => record(index)}
                title="只读取激光头当前位置（状态查询），不移动机器"
              >
                {working === `record-${index}` ? "读取中…" : `记录第 ${index + 1} 点`}
              </Button>
              <span className="m-reg-note m-num">{pointText(points[index])}</span>
            </div>
          ))}
        </div>

        <Check
          id={`${idPrefix}-allow-scale`}
          checked={allowScale}
          disabled={blocked}
          onChange={setAllowScale}
          label="允许等比缩放（打印稿有缩放时勾选；默认只旋转平移，距离差超过 5% 会拒绝）"
        />

        <p className="m-reg-note">
          第 2 点记录后激光头就停在第 2 个标记上，对位后的任务从这里开刻；生成前会再读一次位置核对。生成后请先走边框，确认无误再开始雕刻。
        </p>
        <div className="m-reg-row">
          <Button
            id={`${idPrefix}-preview`}
            variant="pri"
            disabled={blocked || !points[0] || !points[1] || !source?.workflow_id}
            busy={working === "preview"}
            onClick={createPreview}
          >
            {working === "preview" ? "生成中…" : "生成对位预览"}
          </Button>
          <Button id={`${idPrefix}-reset`} disabled={blocked} onClick={reset}>
            清空记录
          </Button>
        </div>
        {isRegistered ? (
          <ul className="m-reg-result" id={`${idPrefix}-result`}>
            {registrationSummary(workflow.registration).map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
        ) : null}
      </div>
    </details>
  );
}

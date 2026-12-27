import React from "react";
import {
  JOG_STEPS_MM,
  POINTER_DURATION_OPTIONS,
  POINTER_POWER_OPTIONS,
  REGISTRATION_ANCHORS,
  REGISTRATION_SESSION_KEY,
  registrationSummary,
} from "../shared/device/registrationState.js";
import { useRegistration } from "../shared/device/useRegistration.js";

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
  // 2026-11-26 合并点动：页面已有统一移头面板（工作台「现场移头与对刀原点」）时传入说明文字，
  // 这里不再放第二套方向键，改为提示并提供“打开移头面板”；画板页没有移头面板，仍用自带点动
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
    <details className="fill-options registration-panel" id={rootId}>
      <summary>
        <span className="fill-options-title">两点对位</span>
        <span className="fill-options-summary">
          {isRegistered
            ? `当前是对位结果：${registrationSummary(workflow.registration).slice(0, 2).join("，")}`
            : "材料上已有两个标记点时，点动对准后自动旋转平移刀路（对齐 LightBurn Print and Cut）"}
        </span>
      </summary>
      <div className="fill-options-body">
        {elsewhere ? (
          <p className="ob-sub fill-options-wide" id={`${idPrefix}-connected-elsewhere`}>
            当前连着的是{elsewhere.modeLabel} {elsewhere.targetText}，所选通道还没连接；请切回已连接的通道，或先连接所选通道。
          </p>
        ) : null}
        {!bounds ? (
          <p className="ob-sub fill-options-wide">先生成加工轨迹；外部导入、没有相对起点范围的刀路不能选角点，可选“自定义”。</p>
        ) : null}
        {[0, 1].map((index) => (
          <label key={`anchor-${index}`}>
            <span>设计参考点 {index + 1}（{designText(design[index])}）</span>
            <select
              id={`${idPrefix}-anchor-${index + 1}`}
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
              <span className="registration-custom">
                {["x", "y"].map((axis) => (
                  <input
                    key={axis}
                    id={`${idPrefix}-custom-${index + 1}-${axis}`}
                    type="number"
                    step={0.1}
                    placeholder={axis === "x" ? "距左边 mm" : "距下边 mm"}
                    value={custom[index][axis]}
                    onChange={(e) => {
                      const next = custom.map((c) => ({ ...c }));
                      next[index][axis] = e.target.value;
                      setCustom(next);
                    }}
                  />
                ))}
              </span>
            ) : null}
          </label>
        ))}

        {externalJog ? (
          <div className="fill-options-wide registration-jog" id={`${idPrefix}-jog-external`}>
            <span className="ob-sub">{externalJog.hint}</span>
            {externalJog.onOpen ? (
              <button type="button" id={`${idPrefix}-open-head-jog`} className="btn btn-ghost wb-sec-btn" onClick={externalJog.onOpen}>
                {externalJog.openLabel || "打开移头面板"}
              </button>
            ) : null}
          </div>
        ) : (
        <div className="fill-options-wide registration-jog">
          <span className="ob-sub">点动（激光关闭）：</span>
          {jogArmed ? (
            <>
              <select id={`${idPrefix}-step`} value={step} onChange={(e) => setStep(Number(e.target.value))} disabled={blocked}>
                {JOG_STEPS_MM.map((value) => (
                  <option key={value} value={value}>{value} mm</option>
                ))}
              </select>
              <div className="wb-jog-pad registration-jog-pad" role="group" aria-label="十字点动方向">
                {[
                  ["↑", 0, 1, "y+", "up"],
                  ["←", -1, 0, "x-", "left"],
                  ["→", 1, 0, "x+", "right"],
                  ["↓", 0, -1, "y-", "down"],
                ].map(([label, dx, dy, key, area]) => (
                  <button
                    key={key}
                    type="button"
                    id={`${idPrefix}-jog-${key}`}
                    className={`btn btn-ghost wb-sec-btn wb-jog-pad--${area}`}
                    disabled={blocked}
                    onClick={() => jog(dx, dy)}
                    title={`${key.toUpperCase()} 方向移动 ${step} mm`}
                  >
                    {label}
                  </button>
                ))}
              </div>
              <button type="button" className="btn btn-ghost wb-sec-btn" onClick={() => setJogArmed(false)}>
                关闭点动
              </button>
            </>
          ) : (
            <button type="button" id={`${idPrefix}-arm-jog`} className="btn btn-ghost wb-sec-btn" disabled={blocked} onClick={armJog}>
              开启点动
            </button>
          )}
        </div>
        )}

        {/* 低功率点射（对齐 LightBurn “Fire”）：没有红光点的机器用来看清激光头在哪；默认关闭 */}
        <div className="fill-options-wide registration-jog registration-pointer">
          <label className="checkbox-row">
            <input
              id={`${idPrefix}-pointer-enable`}
              type="checkbox"
              checked={pointerEnabled}
              disabled={blocked}
              onChange={(e) => setPointerEnabled(e.target.checked)}
            />
            <span>机器没有红光点时：低功率点射（会真实出光，每次都要确认）</span>
          </label>
          {pointerEnabled ? (
            <>
              <select
                id={`${idPrefix}-pointer-power`}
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
                value={pointerDuration}
                disabled={blocked}
                onChange={(e) => setPointerDuration(Number(e.target.value))}
                title="出光时长上限 200 ms"
              >
                {POINTER_DURATION_OPTIONS.map((ms) => (
                  <option key={ms} value={ms}>{ms} ms</option>
                ))}
              </select>
              <button
                type="button"
                id={`${idPrefix}-pointer-fire`}
                className="btn btn-ghost wb-sec-btn"
                disabled={blocked}
                onClick={firePointer}
                title="激光头不动，原地以极低功率打一个点后自动关光；机器须空闲（Idle）"
              >
                {working === "fire" ? "点射中…" : "点射"}
              </button>
            </>
          ) : null}
        </div>

        {[0, 1].map((index) => (
          <div key={`point-${index}`} className="registration-point">
            <button
              type="button"
              id={`${idPrefix}-record-${index + 1}`}
              className="btn btn-ghost wb-sec-btn"
              disabled={blocked || (index === 1 && !points[0])}
              onClick={() => record(index)}
              title="只读取激光头当前位置（状态查询），不移动机器"
            >
              {working === `record-${index}` ? "读取中…" : `记录第 ${index + 1} 点`}
            </button>
            <span className="ob-sub">{pointText(points[index])}</span>
          </div>
        ))}

        <label className="checkbox-row">
          <input
            id={`${idPrefix}-allow-scale`}
            type="checkbox"
            checked={allowScale}
            disabled={blocked}
            onChange={(e) => setAllowScale(e.target.checked)}
          />
          <span>允许等比缩放（打印稿有缩放时勾选；默认只旋转平移，距离差超过 5% 会拒绝）</span>
        </label>

        <p className="ob-sub fill-options-wide">
          第 2 点记录后激光头就停在第 2 个标记上，对位后的任务从这里开刻；生成前会再读一次位置核对。生成后请先走边框，确认无误再开始雕刻。
        </p>
        <div className="fill-options-wide registration-actions">
          <button
            type="button"
            id={`${idPrefix}-preview`}
            className="btn btn-ghost wb-sec-btn"
            disabled={blocked || !points[0] || !points[1] || !source?.workflow_id}
            onClick={createPreview}
          >
            {working === "preview" ? "生成中…" : "生成对位预览"}
          </button>
          <button type="button" id={`${idPrefix}-reset`} className="btn btn-ghost wb-sec-btn" disabled={blocked} onClick={reset}>
            清空记录
          </button>
        </div>
        {isRegistered ? (
          <ul className="ob-sub fill-options-wide registration-result" id={`${idPrefix}-result`}>
            {registrationSummary(workflow.registration).map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
        ) : null}
      </div>
    </details>
  );
}

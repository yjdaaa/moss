import React from "react";
import { formatWorkspaceLimitsLabel } from "../../shared/device/deviceConnection.js";
import {
  DEFAULT_LASER_CLASS,
  LASER_CLASS_OPTIONS,
  axisOptionsForMode,
  modeOptionsForThickness,
  swapMatrixAxis,
  testTypeOptionsForMode,
  thicknessChipLabel,
} from "../../features/materials/materialLabState.js";
import { DraftNumberInput } from "../DraftNumberInput.jsx";
import { PowerPercentInput } from "./PowerPercentInput.jsx";

/** 材料实验室 ③ 校准矩阵 · 标定条件：标题与模式、状态行、功率 / 速度区间、行列、测试类型与轴参数。原样搬自 pages/MaterialLabPage.jsx（2026-11-16 按职责拆分） */
export function LabMatrixSettings({
  selectedMaterial,
  selectedThickness,
  matrixMode,
  matrixModeInfo,
  changeMatrixMode,
  matrixStatus,
  matrixPowerMin,
  setMatrixPowerMin,
  matrixPowerMax,
  setMatrixPowerMax,
  matrixSpeedMin,
  setMatrixSpeedMin,
  matrixSpeedMax,
  setMatrixSpeedMax,
  matrixRows,
  setMatrixRows,
  matrixCols,
  setMatrixCols,
  matrixTestType,
  setMatrixTestType,
  matrixIntervalMin,
  setMatrixIntervalMin,
  matrixIntervalMax,
  setMatrixIntervalMax,
  matrixIntervalCount,
  setMatrixIntervalCount,
  matrixXAxis,
  setMatrixXAxis,
  matrixYAxis,
  setMatrixYAxis,
  matrixPassesMin,
  setMatrixPassesMin,
  matrixPassesMax,
  setMatrixPassesMax,
  matrixLabels,
  setMatrixLabels,
  matrixLaserClass = DEFAULT_LASER_CLASS,
  onChangeLaserClass = null,
  workspaceLimits = null,
}) {
  return (
    <>
      <div className="lab-row-9">
        <h3 className="lab-heading-2">
          {selectedMaterial ? `${selectedMaterial} · ${thicknessChipLabel(selectedThickness)} · ${matrixModeInfo.label}` : "生成校准矩阵并实机测试"}
        </h3>
        <select
          value={matrixMode}
          onChange={(e) => changeMatrixMode(e.target.value)}
          className="select-input lab-matrix-mode-select"
          aria-label="标定矩阵加工模式"
        >
          {modeOptionsForThickness(selectedThickness).map((m) => (
            <option key={m.id} value={m.id}>{m.label}标定</option>
          ))}
        </select>
      </div>
      {matrixStatus && (
        <div className="lab-matrix-status-line">{matrixStatus}</div>
      )}

      {/* Matrix Parameters（仅在参数网格模式下按实际选用的坐标轴展示） */}
      {matrixTestType === "matrix" && (
        <div className="lab-grid-2">
          {(matrixXAxis === "power" || matrixYAxis === "power") && (
            <div>
              <label className="lab-label-3">功率区间 (0–100%)</label>
              <div className="lab-row-10">
                <PowerPercentInput
                  sValue={matrixPowerMin}
                  onChangeSValue={setMatrixPowerMin}
                  className="text-input lab-field-4"
                  ariaLabel="最小功率百分比"
                />
                <PowerPercentInput
                  sValue={matrixPowerMax}
                  onChangeSValue={setMatrixPowerMax}
                  className="text-input lab-field-4"
                  ariaLabel="最大功率百分比"
                />
              </div>
              <small className="lab-s-hint" id="lab-matrix-power-s">
                对应 S{Number.isFinite(Number(matrixPowerMin)) ? Math.round(Number(matrixPowerMin)) : "—"}~S
                {Number.isFinite(Number(matrixPowerMax)) ? Math.round(Number(matrixPowerMax)) : "—"}
              </small>
            </div>
          )}

          {(matrixXAxis === "speed" || matrixYAxis === "speed") && (
            <div>
              <label className="lab-label-3">速度区间 (mm/min)</label>
              <div className="lab-row-10">
                <DraftNumberInput
                  min={1}
                  value={matrixSpeedMin}
                  onChangeValue={setMatrixSpeedMin}
                  className="text-input lab-field-4"
                  aria-label="最小加工速度"
                />
                <DraftNumberInput
                  min={1}
                  value={matrixSpeedMax}
                  onChangeValue={setMatrixSpeedMax}
                  className="text-input lab-field-4"
                  aria-label="最大加工速度"
                />
              </div>
            </div>
          )}

          <div>
            <label className="lab-label-3">矩阵行列 ({Number.isFinite(matrixRows) ? matrixRows : "—"}x{Number.isFinite(matrixCols) ? matrixCols : "—"})</label>
            <div className="lab-row-10">
              <DraftNumberInput
                min={1}
                max={25}
                value={matrixRows}
                onChangeValue={setMatrixRows}
                className="text-input lab-field-4"
                aria-label="矩阵行数"
              />
              <DraftNumberInput
                min={1}
                max={25}
                value={matrixCols}
                onChangeValue={setMatrixCols}
                className="text-input lab-field-4"
                aria-label="矩阵列数"
              />
            </div>
          </div>
        </div>
      )}

      {/* 测试类型与轴参数（2026-11-16 对齐 LightBurn Material Test / Interval Test）。
          放在 .lab-grid-2 之外，保持上面区间与行列输入框的顺序不变 */}
      <div className="lab-test-axes">
        <div className="lab-axis-field">
          <label className="lab-label-3" htmlFor="lab-test-type">测试类型</label>
          <select
            id="lab-test-type"
            value={matrixTestType}
            onChange={(e) => setMatrixTestType(e.target.value)}
            className="select-input lab-axis-select"
            aria-label="测试类型"
          >
            {testTypeOptionsForMode(matrixMode).map((t) => (
              <option key={t.id} value={t.id}>{t.label}</option>
            ))}
          </select>
        </div>
        {matrixTestType === "interval" ? (
          <>
            <div className="lab-axis-field">
              <label className="lab-label-3">线距起止 (mm)</label>
              <div className="lab-row-10">
                <DraftNumberInput
                  step="0.01"
                  min="0.01"
                  value={matrixIntervalMin}
                  onChangeValue={setMatrixIntervalMin}
                  className="text-input lab-field-4"
                  aria-label="起始线距"
                />
                <DraftNumberInput
                  step="0.01"
                  min="0.01"
                  value={matrixIntervalMax}
                  onChangeValue={setMatrixIntervalMax}
                  className="text-input lab-field-4"
                  aria-label="结束线距"
                />
              </div>
            </div>
            <div className="lab-axis-field">
              <label className="lab-label-3" htmlFor="lab-interval-count">方块数</label>
              <DraftNumberInput
                id="lab-interval-count"
                min={2}
                max={20}
                value={matrixIntervalCount}
                onChangeValue={setMatrixIntervalCount}
                className="text-input lab-field-4"
                aria-label="线距测试方块数"
              />
            </div>
          </>
        ) : matrixTestType === "card" ? (
          <>
            <div className="lab-axis-field">
              <label className="lab-label-3" htmlFor="lab-laser-class">激光器类型</label>
              <select
                id="lab-laser-class"
                value={matrixLaserClass}
                onChange={(e) => onChangeLaserClass?.(e.target.value)}
                className="select-input lab-axis-select"
                aria-label="激光器类型"
              >
                {LASER_CLASS_OPTIONS.map((opt) => (
                  <option key={opt.id} value={opt.id}>{opt.label}</option>
                ))}
              </select>
            </div>
            <div className="lab-axis-field">
              <label className="lab-label-3">矩阵行列 ({Number.isFinite(matrixRows) ? matrixRows : "—"}x{Number.isFinite(matrixCols) ? matrixCols : "—"})</label>
              <div className="lab-row-10">
                <DraftNumberInput
                  min={1}
                  max={25}
                  value={matrixRows}
                  onChangeValue={setMatrixRows}
                  className="text-input lab-field-4"
                  aria-label="矩阵行数"
                />
                <DraftNumberInput
                  min={1}
                  max={25}
                  value={matrixCols}
                  onChangeValue={setMatrixCols}
                  className="text-input lab-field-4"
                  aria-label="矩阵列数"
                />
              </div>
            </div>
          </>
        ) : (
          <>
            <div className="lab-axis-field">
              <label className="lab-label-3" htmlFor="lab-x-axis">列参数</label>
              <select
                id="lab-x-axis"
                value={matrixXAxis}
                onChange={(e) => {
                  const next = swapMatrixAxis(matrixXAxis, matrixYAxis, "x", e.target.value);
                  setMatrixXAxis(next.xAxis);
                  if (next.yAxis !== matrixYAxis) setMatrixYAxis(next.yAxis);
                }}
                className="select-input lab-axis-select"
                aria-label="网格列参数"
              >
                {axisOptionsForMode(matrixMode).map((a) => (
                  <option key={a.id} value={a.id}>{a.label}</option>
                ))}
              </select>
            </div>
            <div className="lab-axis-field">
              <label className="lab-label-3" htmlFor="lab-y-axis">行参数</label>
              <select
                id="lab-y-axis"
                value={matrixYAxis}
                onChange={(e) => {
                  const next = swapMatrixAxis(matrixXAxis, matrixYAxis, "y", e.target.value);
                  setMatrixYAxis(next.yAxis);
                  if (next.xAxis !== matrixXAxis) setMatrixXAxis(next.xAxis);
                }}
                className="select-input lab-axis-select"
                aria-label="网格行参数"
              >
                {axisOptionsForMode(matrixMode).map((a) => (
                  <option key={a.id} value={a.id}>{a.label}</option>
                ))}
              </select>
            </div>
            {(matrixXAxis === "interval" || matrixYAxis === "interval") && (
              <div className="lab-axis-field">
                <label className="lab-label-3">线距区间 (mm)</label>
                <div className="lab-row-10">
                  <DraftNumberInput
                    step="0.01"
                    min="0.01"
                    value={matrixIntervalMin}
                    onChangeValue={setMatrixIntervalMin}
                    className="text-input lab-field-4"
                    aria-label="线距下限"
                  />
                  <DraftNumberInput
                    step="0.01"
                    min="0.01"
                    value={matrixIntervalMax}
                    onChangeValue={setMatrixIntervalMax}
                    className="text-input lab-field-4"
                    aria-label="线距上限"
                  />
                </div>
              </div>
            )}
            {(matrixXAxis === "passes" || matrixYAxis === "passes") && (
              <div className="lab-axis-field">
                <label className="lab-label-3">遍数区间</label>
                <div className="lab-row-10">
                  <DraftNumberInput
                    min={1}
                    max={10}
                    value={matrixPassesMin}
                    onChangeValue={setMatrixPassesMin}
                    className="text-input lab-field-4"
                    aria-label="遍数下限"
                  />
                  <DraftNumberInput
                    min={1}
                    max={10}
                    value={matrixPassesMax}
                    onChangeValue={setMatrixPassesMax}
                    className="text-input lab-field-4"
                    aria-label="遍数上限"
                  />
                </div>
              </div>
            )}
          </>
        )}
        <label className="lab-test-labels">
          <input
            type="checkbox"
            checked={matrixLabels}
            onChange={(e) => setMatrixLabels(e.target.checked)}
          />
          刻行列标注
        </label>
      </div>
      <div className="lab-test-hint" id="lab-matrix-work-area">
        当前生效幅面：{workspaceLimits ? formatWorkspaceLimitsLabel(workspaceLimits) : "默认 100"} mm
      </div>
      <div className="lab-test-hint">
        {matrixTestType === "interval"
          ? "线距测试：一排填充小方块，每块线距不同、旁边刻数值；选扫描线刚好相接、没有缝也不重叠的那块（建议从 0.08~0.16 mm 起）。"
          : matrixTestType === "card"
            ? "综合测试卡（只用于光栅雕刻）：一次烧出功率×速度格子、10 级抖动灰阶条和四角定位标记；功率与速度区间按所选激光器类型与当前材料推荐值自动计算，默认 5×5 可放进 100×100 mm 幅面。"
            : matrixMode !== "raster"
              ? "按烧蚀风险从低到高加工：高速、低功率、少遍数的格子先刻。线距测试与综合测试卡只用于光栅雕刻。"
              : "按烧蚀风险从低到高加工：高速、低功率、宽线距、少遍数的格子先刻。"}
      </div>
    </>
  );
}

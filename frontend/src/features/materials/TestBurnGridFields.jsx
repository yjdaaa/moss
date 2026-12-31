import React from "react";
import {
  axisOptionsForMode,
  modeOptionsForThickness,
  swapMatrixAxis,
} from "./materialLabState.js";
import { Row, Segmented, Stepper } from "../../ui/index.js";

/** 参数网格的用途、列/行参数（上下单列防溢出）与遍数/行列步进器行。 */
export function TestBurnMatrixAxes({ testBurn, activeThickness }) {
  return (
    <>
      <Segmented
        size="sm"
        label="标定用途"
        value={testBurn.matrixMode}
        onChange={testBurn.changeMatrixMode}
        options={modeOptionsForThickness(activeThickness).map((m) => ({
          value: m.id,
          label: m.id === "raster" ? "涂满" : m.id === "outline" ? "描边" : "切断",
        }))}
      />
      <div className="m-mat-axis-field">
        <span className="m-mat-axis-label">列参数</span>
        <Segmented
          size="sm"
          label="列参数"
          value={testBurn.matrixXAxis}
          onChange={(val) => {
            const next = swapMatrixAxis(testBurn.matrixXAxis, testBurn.matrixYAxis, "x", val);
            testBurn.setMatrixXAxis(next.xAxis);
            if (next.yAxis !== testBurn.matrixYAxis) testBurn.setMatrixYAxis(next.yAxis);
          }}
          options={axisOptionsForMode(testBurn.matrixMode).map((a) => ({
            value: a.id,
            label: a.label,
          }))}
        />
      </div>
      <div className="m-mat-axis-field">
        <span className="m-mat-axis-label">行参数</span>
        <Segmented
          size="sm"
          label="行参数"
          value={testBurn.matrixYAxis}
          onChange={(val) => {
            const next = swapMatrixAxis(testBurn.matrixXAxis, testBurn.matrixYAxis, "y", val);
            testBurn.setMatrixYAxis(next.yAxis);
            if (next.xAxis !== testBurn.matrixXAxis) testBurn.setMatrixXAxis(next.xAxis);
          }}
          options={axisOptionsForMode(testBurn.matrixMode).map((a) => ({
            value: a.id,
            label: a.label,
          }))}
        />
      </div>
    </>
  );
}

/** 参数网格/综合测试卡的行数与列数带标签步进器行。 */
export function TestBurnGridCountRows({ testBurn }) {
  return (
    <>
      <Row
        title="行数"
        trailing={
          <Stepper
            label="行数"
            value={testBurn.matrixRows}
            onChange={testBurn.setMatrixRows}
            min={1}
            max={25}
            unit="行"
          />
        }
      />
      <Row
        title="列数"
        trailing={
          <Stepper
            label="列数"
            value={testBurn.matrixCols}
            onChange={testBurn.setMatrixCols}
            min={1}
            max={25}
            unit="列"
          />
        }
      />
    </>
  );
}

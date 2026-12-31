import React from "react";
import { Check } from "lucide-react";
import {
  axisOptionsForMode,
  modeOptionsForThickness,
  swapMatrixAxis,
} from "./materialLabState.js";
import { CardBlock, ProgressBar, Row, Segmented, Stepper, Warn, Group } from "../../ui/index.js";
import { thicknessChipLabel } from "./materialLabState.js";
import { TestBurnBoard } from "./TestBurnBoard.jsx";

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

/** 试刻第 2 步（正在试刻）：实时进度板、百分比、进度条与断联提醒。 */
export function TestBurnRunView({ recordMaterial, testBurn, progressPct }) {
  const lost = Boolean(testBurn.matrixSendState?.connectionLost);
  return (
    <>
      <TestBurnBoard
        material={recordMaterial}
        preview={testBurn.matrixPreview}
        testType={testBurn.matrixPreview?.test_type || testBurn.matrixTestType}
        rows={testBurn.matrixPreview?.rows || testBurn.matrixRows}
        cols={testBurn.matrixPreview?.columns || testBurn.matrixCols}
        mode="run"
        progressPct={progressPct}
      />
      <div className="m-test-prg">
        <b className="m-test-prg-pct m-num" data-testid="test-burn-progress-pct">
          {lost ? "状态未知" : `${progressPct}%`}
        </b>
        <span className="m-test-prg-sub m-num">
          {testBurn.matrixSendState?.lines_sent || 0} / {testBurn.matrixSendState?.total_lines || 0} 行
        </span>
      </div>
      <ProgressBar
        value={progressPct}
        indeterminate={Boolean(lost || !(testBurn.matrixSendState?.total_lines > 0))}
        status={lost ? "paused" : "active"}
        label="试刻进度"
      />
      {lost ? (
        <Warn tone="warn" title="暂时查询不到机器状态">
          机器可能仍在雕刻，请到设备旁确认，不要重复发送；需要立刻停机请按右上角或下方急停。
        </Warn>
      ) : (
        <p className="m-mat-inline-note">
          收起后会在后台继续刻；点「立即停止」会马上停机，不需要再确认，软件停止不等于断电。
        </p>
      )}
    </>
  );
}

/** 试刻第 4 步（存好了）：诚实列出本次实际保存的项目。 */
export function TestBurnDoneView({ savedSummary }) {
  return (
    <div className="m-test-done" data-testid="test-burn-done">
      <span className="m-test-done-ic" aria-hidden="true">
        <Check />
      </span>
      <b className="m-test-done-title">{savedSummary.headline}</b>
      <p className="m-test-done-desc">{savedSummary.detail}</p>
    </div>
  );
}

/** 试刻第 3 步手动选格分组（只存选中的这一格）。 */
export function TestBurnManualPickGroup({
  recordMaterial,
  recordThickness,
  pickedCellIndex,
  machine,
  readOnly,
  effectiveManualSaveTo,
  setManualSaveTo,
}) {
  return (
    <Group
      label="我自己挑"
      note={`选格后会写回本次试刻记录里的「${recordMaterial} · ${thicknessChipLabel(recordThickness)}」，不会误改其他材料。`}
    >
      <Row
        title="点上面最好看的那一格"
        subtitle="格子方向和你手里的板子一致，编号不变"
        value={pickedCellIndex != null ? `第 #${pickedCellIndex + 1} 格` : "还没选"}
      />
      {machine.registeredMachine && machine.target && !readOnly ? (
        <CardBlock>
          <Segmented
            size="sm"
            label="选格存到哪里"
            value={effectiveManualSaveTo}
            onChange={setManualSaveTo}
            options={[
              { value: "machine", label: "只给这台机器" },
              { value: "library", label: "通用推荐" },
              { value: "both", label: "两边都存" },
            ]}
            data-testid="test-burn-manual-save-to"
          />
        </CardBlock>
      ) : null}
      {readOnly ? (
        <CardBlock>
          <Warn tone="info">当前为只读连接，请去电脑上保存选中的格子。</Warn>
        </CardBlock>
      ) : null}
    </Group>
  );
}

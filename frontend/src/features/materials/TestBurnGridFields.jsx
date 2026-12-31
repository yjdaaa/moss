import React from "react";
import { Check, History, Layers } from "lucide-react";
import {
  axisOptionsForMode,
  modeOptionsForThickness,
  percentToPowerScale,
  powerScaleToPercent,
  swapMatrixAxis,
  thicknessChipLabel,
} from "./materialLabState.js";
import {
  Button,
  CardBlock,
  Empty,
  Field,
  Group,
  ProgressBar,
  Row,
  Segmented,
  Stepper,
  Warn,
} from "../../ui/index.js";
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
      {(testBurn.matrixXAxis === "power" || testBurn.matrixYAxis === "power") ? (
        <div className="m-mat-grid2">
          <Field
            label="最小功率"
            type="number"
            unit="%"
            value={String(powerScaleToPercent(testBurn.matrixPowerMin))}
            onChange={(v) => {
              const s = percentToPowerScale(v);
              if (Number.isFinite(s)) testBurn.setMatrixPowerMin(s);
            }}
          />
          <Field
            label="最大功率"
            type="number"
            unit="%"
            value={String(powerScaleToPercent(testBurn.matrixPowerMax))}
            onChange={(v) => {
              const s = percentToPowerScale(v);
              if (Number.isFinite(s)) testBurn.setMatrixPowerMax(s);
            }}
          />
        </div>
      ) : null}
      {(testBurn.matrixXAxis === "speed" || testBurn.matrixYAxis === "speed") ? (
        <div className="m-mat-grid2">
          <Field
            label="最小速度"
            type="number"
            unit="mm/min"
            value={String(testBurn.matrixSpeedMin)}
            onChange={(v) => testBurn.setMatrixSpeedMin(Number(v))}
          />
          <Field
            label="最大速度"
            type="number"
            unit="mm/min"
            value={String(testBurn.matrixSpeedMax)}
            onChange={(v) => testBurn.setMatrixSpeedMax(Number(v))}
          />
        </div>
      ) : null}
      {(testBurn.matrixXAxis === "passes" || testBurn.matrixYAxis === "passes") ? (
        <>
          <Row
            title="最少遍数"
            trailing={
              <Stepper
                label="最少遍数"
                value={testBurn.matrixPassesMin}
                onChange={testBurn.setMatrixPassesMin}
                min={1}
                max={10}
                unit="遍"
              />
            }
          />
          <Row
            title="最多遍数"
            trailing={
              <Stepper
                label="最多遍数"
                value={testBurn.matrixPassesMax}
                onChange={testBurn.setMatrixPassesMax}
                min={1}
                max={10}
                unit="遍"
              />
            }
          />
        </>
      ) : null}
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

/** 试刻第 1 步材料库不可用（读取失败 / 空库）时的明确去处，仍允许直接读以前刻过的卡。 */
export function TestBurnLibraryGuard({
  library,
  materialCount = 0,
  onOpenHistory = null,
  onAddMaterial = null,
}) {
  if (library.error) {
    return (
      <div className="m-mat-stack" data-testid="test-burn-library-error">
        <Warn
          tone="error"
          title="材料库没读到"
          action={(
            <Button
              variant="sec"
              size="sm"
              busy={library.retrying}
              onClick={() => void library.retry?.()}
              data-testid="test-burn-library-retry"
            >
              重试
            </Button>
          )}
        >
          {library.error}。读到材料库前不能开始新的试刻；如果你以前刻过综合测试卡，可以直接拍照读卡。
        </Warn>
        {onOpenHistory ? (
          <div className="m-mat-inline-actions">
            <Button
              variant="sec"
              size="sm"
              icon={<History aria-hidden="true" />}
              onClick={onOpenHistory}
              data-testid="test-burn-error-read-btn"
            >
              读以前刻过的卡
            </Button>
          </div>
        ) : null}
      </div>
    );
  }

  if (library.loaded && materialCount === 0) {
    return (
      <Group>
        <CardBlock>
          <Empty
            icon={<Layers />}
            title="还没有材料"
            detail={
              library.readOnly
                ? "当前为只读连接，请在电脑上添加材料后再试刻；如果你以前刻过综合测试卡，也可以直接拍照读卡。"
                : "先添加一种材料，才能试刻综合测试卡；如果你以前刻过综合测试卡，也可以直接拍照读卡。"
            }
            data-testid="test-burn-library-empty"
            actions={(
              <>
                {!library.readOnly && onAddMaterial ? (
                  <Button
                    variant="pri"
                    size="sm"
                    onClick={onAddMaterial}
                    data-testid="test-burn-add-material-btn"
                  >
                    添加一种材料
                  </Button>
                ) : null}
                {onOpenHistory ? (
                  <Button
                    variant="sec"
                    size="sm"
                    icon={<History aria-hidden="true" />}
                    onClick={onOpenHistory}
                    data-testid="test-burn-empty-read-btn"
                  >
                    读以前刻过的卡
                  </Button>
                ) : null}
              </>
            )}
          />
        </CardBlock>
      </Group>
    );
  }

  return null;
}

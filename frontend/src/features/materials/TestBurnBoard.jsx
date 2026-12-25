import React, { useMemo } from "react";
import { powerScaleToPercent } from "../../materialLabState.js";
import { materialLook } from "../../materials/materialLook.js";
import { PreviewBox } from "../../ui/index.js";
import { arrangeCellsForBoard } from "./materialHelpers.js";
import { formatEstimatedDuration } from "./useTestBurn.js";

function estimateCellOpacity(cell, rowPos, colPos, totalRows, totalCols) {
  const power = Number(cell?.power);
  if (Number.isFinite(power) && power >= 0) {
    return Math.min(0.92, Math.max(0.14, 0.14 + (power / 1000) * 0.78));
  }
  const colRatio = totalCols > 1 ? colPos / (totalCols - 1) : 0.5;
  const rowRatio = totalRows > 1 ? (totalRows - 1 - rowPos) / (totalRows - 1) : 0.5;
  return Math.min(0.92, Math.max(0.14, 0.16 + colRatio * 0.56 + rowRatio * 0.2));
}

function buildPlaceholderCells(rows, cols, testType) {
  const rCount = testType === "interval" ? 1 : Math.max(1, Math.min(10, Number(rows) || 5));
  const cCount = Math.max(1, Math.min(12, Number(cols) || (testType === "interval" ? 9 : 5)));
  const out = [];
  let num = 1;
  for (let r = 1; r <= rCount; r += 1) {
    for (let c = 1; c <= cCount; c += 1) {
      out.push({
        cell_number: num,
        row: r,
        column: c,
        power: Math.round(150 + ((c - 1) / Math.max(1, cCount - 1)) * 650),
        speed: Math.round(2400 - ((r - 1) / Math.max(1, rCount - 1)) * 1600),
      });
      num += 1;
    }
  }
  return out;
}

/**
 * 试刻板可视化组件（对标原型 testBoard）：
 * - 使用 `materialLook(material)` 的真实材质纹理与刻痕色；
 * - 格子行顺序按 `arrangeCellsForBoard` 倒序排列，与用户手里的板子方向完全一致，
 *   且每个格子的 `cell_number` 编号保持 1..N 不变；
 * - 尺寸与用时一律展示后端真值（生成前明确标注为估算参考，绝不写死 60×60 / 4 分钟）。
 */
export function TestBurnBoard({
  material = "椴木",
  preview = null,
  testType = "card",
  rows = 5,
  cols = 5,
  intervalCount = 9,
  mode = "prepare", // "prepare" | "run" | "pick"
  progressPct = 0,
  selectedCellNumber = null,
  photoCellNumber = null,
  onSelectCell = null,
  estimateDims = null,
  stale = false,
}) {
  const look = materialLook(material);
  const actualType = preview?.test_type || testType;
  const rawCells = Array.isArray(preview?.cells) && preview.cells.length > 0
    ? preview.cells
    : buildPlaceholderCells(rows, actualType === "interval" ? intervalCount : cols, actualType);

  const arrangedRows = useMemo(
    () =>
      arrangeCellsForBoard(rawCells, {
        rows: preview?.rows || rows,
        columns: preview?.columns || (actualType === "interval" ? intervalCount : cols),
        testType: actualType,
      }),
    [rawCells, preview?.rows, preview?.columns, rows, cols, intervalCount, actualType],
  );

  const colCount = arrangedRows[0]?.cells?.length || 5;
  const totalCells = rawCells.length;
  const completedCount = mode === "run"
    ? Math.floor((Math.max(0, Math.min(100, progressPct)) / 100) * totalCells)
    : totalCells;

  const widthMm = Number(preview?.width_mm ?? preview?.card_layout?.width_mm);
  const heightMm = Number(preview?.height_mm ?? preview?.card_layout?.height_mm);
  const hasRealDims = Number.isFinite(widthMm) && Number.isFinite(heightMm);
  const dimsText = hasRealDims
    ? `${Number(widthMm.toFixed(1))} × ${Number(heightMm.toFixed(1))} mm`
    : estimateDims
      ? `预计约 ${estimateDims.widthMm} × ${estimateDims.heightMm} mm（生成后取真值）`
      : "生成后显示准确尺寸";
  const timeText = preview?.time_estimate
    ? `预计 ${formatEstimatedDuration(preview.time_estimate)}`
    : "预计用时：生成后计算";

  return (
    <div>
      <PreviewBox status="ready" className="m-test-board-pv" data-testid="test-burn-board">
        <div
          className="m-test-board-slab"
          style={{ backgroundImage: `url("${look.texture}")` }}
          data-board-type={actualType}
        >
          <div
            className="m-test-board-grid"
            style={{ "--m-board-cols": Math.min(12, Math.max(1, colCount)) }}
          >
            {arrangedRows.map((rowGroup, rowPos) => (
              <div
                key={rowGroup.rowIndex}
                className="m-test-board-row"
                data-board-row={rowGroup.rowIndex}
              >
                {rowGroup.cells.map(({ cell, index, cellNumber }, colPos) => {
                  const isInteractive = mode === "pick" && typeof onSelectCell === "function" && Boolean(preview?.cells?.length);
                  const isSelected = selectedCellNumber === cellNumber;
                  const isPhotoRec = photoCellNumber === cellNumber && photoCellNumber !== selectedCellNumber;
                  const cellDone = mode === "pick" || (mode === "run" && index < completedCount) || mode === "prepare";
                  const opacity = cellDone
                    ? estimateCellOpacity(cell, rowPos, colPos, arrangedRows.length, colCount)
                    : 0.08;
                  const tip = preview?.cells?.length
                    ? `#${cellNumber} · 功率 ${powerScaleToPercent(cell.power)}% · 速度 ${cell.speed ?? "-"} mm/min${
                        cell.line_interval_mm != null ? ` · 线距 ${cell.line_interval_mm} mm` : ""
                      }`
                    : `第 ${cellNumber} 格预览`;

                  return (
                    <button
                      key={cell.id || cellNumber}
                      type="button"
                      disabled={!isInteractive}
                      aria-pressed={isInteractive ? isSelected : undefined}
                      aria-label={isInteractive ? `选择第 ${cellNumber} 格，${tip}` : tip}
                      title={tip}
                      onClick={isInteractive ? () => onSelectCell(index, cellNumber) : undefined}
                      className={`m-test-cell${isInteractive ? " is-interactive" : ""}${isSelected ? " is-selected" : ""}${isPhotoRec ? " is-rec-photo" : ""}`}
                      data-testid="test-burn-cell"
                      data-cell-number={cellNumber}
                      data-cell-row={rowGroup.rowIndex}
                    >
                      <span
                        className="m-test-cell-swatch"
                        style={{
                          backgroundColor: look.ink,
                          opacity,
                          mixBlendMode: look.blend,
                        }}
                      />
                      <span className="m-test-cell-num m-num">{cellNumber}</span>
                      {mode === "pick" && isSelected ? (
                        <span className="m-test-cell-badge">
                          {photoCellNumber === cellNumber ? "刻/照" : "选中"}
                        </span>
                      ) : mode === "pick" && isPhotoRec ? (
                        <span className="m-test-cell-badge">照</span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
            ))}
          </div>

          {actualType === "card" ? (
            <div className="m-test-gray-strip" aria-label="10 级灰阶条示意">
              {Array.from({ length: 10 }, (_, idx) => (
                <span
                  key={idx}
                  className="m-test-gray-step"
                  style={{
                    backgroundColor: look.ink,
                    opacity: 0.1 + idx * 0.09,
                    mixBlendMode: look.blend,
                  }}
                />
              ))}
            </div>
          ) : null}
        </div>
      </PreviewBox>

      <div className="m-test-board-meta" data-testid="test-burn-dims-meta">
        <span className="m-num">{dimsText}</span>
        <span className="m-num">{timeText}</span>
        {stale ? <span>参数已改，发送前会重新生成</span> : null}
        {preview?.cells?.length && actualType !== "interval" ? (
          <span>上方为板子顶部，格子编号与实物一致</span>
        ) : null}
      </div>
      {preview?.cells?.length && mode === "pick" && selectedCellNumber != null ? (
        <p className="m-mat-inline-note" data-testid="test-burn-selected-summary">
          {(() => {
            const hit = rawCells.find((c, i) => (Math.round(Number(c?.cell_number)) || i + 1) === selectedCellNumber);
            if (!hit) return `已选第 ${selectedCellNumber} 格`;
            const formatAxis = (axis) => {
              if (axis === "power") return `功率 ${powerScaleToPercent(hit.power)}%`;
              if (axis === "speed") return `速度 ${hit.speed ?? "-"} mm/min`;
              if (axis === "interval") return `线距 ${hit.line_interval_mm ?? "-"} mm`;
              if (axis === "passes") return `${hit.passes ?? 1} 遍`;
              return "";
            };
            if (preview.test_type === "interval") {
              return `已选第 ${selectedCellNumber} 格：线距 ${hit.line_interval_mm ?? "-"} mm`;
            }
            const parts = [
              formatAxis(preview.x_axis || "power"),
              formatAxis(preview.y_axis || "speed"),
            ].filter(Boolean);
            return `已选第 ${selectedCellNumber} 格：${parts.join(" · ")}`;
          })()}
        </p>
      ) : null}
    </div>
  );
}

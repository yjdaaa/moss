import React from "react";
import { RotateCcw, Save, Settings2, Trash2 } from "lucide-react";
import { buildMaterialDualRows } from "../../../shared/materials/machineMaterials.js";
import { LIBRARY_NOT_READY_REASON, formatPowerScaleHint, isSurfaceKey, modeOptionsForThickness, thicknessChipLabel } from "../materialLabState.js";
import { DraftNumberInput } from "../../../components/DraftNumberInput.jsx";
import { FoldHeader } from "../../../components/FoldHeader.jsx";
import { PowerPercentInput } from "./PowerPercentInput.jsx";

/** 材料实验室 ② 材料参数：模式切换、参数编辑、管理材料与保存到材料库。原样搬自 pages/MaterialLabPage.jsx（2026-11-16 按职责拆分） */
export function LabParamsPanel({
  materials,
  readOnly,
  selectedMaterial,
  selectedThickness,
  currentMatThicknesses,
  hasSavedCell,
  isDirty = false,
  handleResetParams = null,
  editorStatus,
  activeMode,
  handleModeChange,
  handleDeleteCurrentThickness,
  handleSaveParams,
  setMaterialModalData,
  setShowMaterialModal,
  maxPower,
  setMaxPower,
  feedRate,
  setFeedRate,
  passes,
  setPasses,
  pixelSize,
  setPixelSize,
  aliases,
  setAliases,
  entryTitle,
  setEntryTitle,
  notes,
  setNotes,
  registeredMachine = null,
  clearingMode = "",
  onClearMachineParam = null,
  libraryReady = true,
}) {
  const modeOptions = modeOptionsForThickness(selectedThickness);
  const dualView = buildMaterialDualRows({
    materialsMap: materials,
    materialName: selectedMaterial,
    thicknessKey: selectedThickness,
    registeredMachine,
  });
  return (
    <div className="hud-card ob-card lab-row-4">
      <FoldHeader id="lab-params" title="材料参数" />
      <div className="lab-row-5">
        <h3 className="lab-heading">
          <span>{selectedMaterial ? `${selectedMaterial} · ${thicknessChipLabel(selectedThickness)}` : "未选择材料"}</span>
          <small className={`lab-heading-tag${libraryReady && !readOnly && isDirty ? " is-dirty" : ""}`} id="lab-params-state-tag">
            {!libraryReady ? "未读到材料库" : readOnly ? "只读参数" : isDirty ? "● 未保存修改" : hasSavedCell ? "已存参数" : "该模式未存（初始值）"}
          </small>
        </h3>
        <div className="lab-row-6">
          {editorStatus && (
            <span
              className={`lab-status-pill ${
                editorStatus.includes("失败") || editorStatus.includes("异常") ? "is-error" : "is-ok"
              }`}
            >
              {editorStatus}
            </span>
          )}
          {libraryReady && !readOnly && selectedMaterial && currentMatThicknesses.length > 1 && (
            <button
              type="button"
              className="btn btn-ghost lab-btn-2"
              onClick={handleDeleteCurrentThickness}
              title={`仅删除 ${thicknessChipLabel(selectedThickness)} 档位`}
            >
              <Trash2 size={12} />
              <span>删此厚度</span>
            </button>
          )}
          {libraryReady && !readOnly && selectedMaterial && (
            <button
              type="button"
              className="btn btn-ghost lab-btn-2"
              onClick={() => {
                const curMat = materials[selectedMaterial];
                const thicks = curMat?.thicknesses ? Object.keys(curMat.thicknesses) : [selectedThickness];
                const intervalNum = Number(pixelSize);
                setMaterialModalData({
                  name: selectedMaterial,
                  thicknesses: thicks,
                  power_percent: Math.max(1, Math.min(100, Math.round(maxPower / 10))),
                  feed_rate: feedRate,
                  passes,
                  ...(activeMode === "raster" && Number.isFinite(intervalNum) && intervalNum > 0
                    ? { line_interval_mm: intervalNum }
                    : {}),
                  laser_mode: activeMode === "cut" ? "cut" : "engrave",
                  engraving_mode: activeMode === "cut" ? "cut" : activeMode,
                  existing_thicknesses: curMat?.thicknesses,
                  target_thickness: selectedThickness,
                  aliases: curMat?.aliases,
                });
                setShowMaterialModal(true);
              }}
              title="增删厚度规格或删除整个材料"
            >
              <Settings2 size={12} />
              <span>管理材料</span>
            </button>
          )}
        </div>
      </div>

      {/* 当前材料各用途两份参数总览（r111：连着已登记机器时显示当前生效与通用推荐，未连只显示通用推荐） */}
      {libraryReady && selectedMaterial ? (
        <div className="lab-dual-section" id="lab-dual-params-list" aria-label="当前材料参数对比">
          {dualView.headerNotice ? (
            <div className="lab-dual-notice" id="lab-dual-params-notice" role="note">
              {dualView.headerNotice}
            </div>
          ) : null}
          <div className="lab-dual-rows">
            {dualView.rows.map((row) => (
              <div
                key={row.mode}
                className={`lab-dual-row${row.hasMachineValue ? " is-machine" : ""}`}
                data-dual-mode={row.mode}
              >
                <div className="lab-dual-row-main">
                  <div className="lab-dual-row-head">
                    <span className="lab-dual-mode-name">{row.label}</span>
                    <span
                      className={`ob-pill lab-dual-source-pill ${
                        row.sourceKind === "machine"
                          ? "ob-pill--ok"
                          : row.sourceKind === "machine_fallback"
                            ? "ob-pill--info"
                            : "ob-pill--off"
                      }`}
                    >
                      {row.sourceLabel}
                    </span>
                  </div>
                  <div className="lab-dual-effective">
                    {dualView.connectedRegistered ? "当前生效：" : null}
                    <span className="mono">{row.effectiveText}</span>
                  </div>
                  {row.libraryFallbackText ? (
                    <div className="lab-dual-fallback">{row.libraryFallbackText}</div>
                  ) : null}
                  {row.uncalibratedHint ? (
                    <div className="lab-dual-hint">{row.uncalibratedHint}</div>
                  ) : null}
                </div>
                {!readOnly && row.canClear && onClearMachineParam ? (
                  <button
                    type="button"
                    id={`lab-clear-machine-${row.mode}`}
                    className="btn btn-ghost lab-dual-clear-btn"
                    disabled={clearingMode === row.mode}
                    onClick={() => onClearMachineParam(row.mode)}
                    title="清除这台机器的实测值，回到通用推荐"
                  >
                    {clearingMode === row.mode ? "清除中…" : "清除实测值"}
                  </button>
                ) : null}
              </div>
            ))}
          </div>
        </div>
      ) : null}

      {/* Mode Tabs */}
      <div className="lab-row-7" role="tablist" aria-label="加工模式">
        {modeOptions.map((m) => (
          <button
            type="button"
            key={m.id}
            role="tab"
            aria-selected={activeMode === m.id}
            onClick={() => handleModeChange(m.id)}
            className={`lab-mode-tab ${activeMode === m.id ? "active" : ""}`}
          >
            <span>{m.label}</span>
          </button>
        ))}
      </div>

      {/* Form Fields */}
      <div className="lab-grid">
        <div>
          <label className="lab-label-2" htmlFor="lab-max-power">
            最大激光功率 (0–100%)
          </label>
          <PowerPercentInput
            id="lab-max-power"
            sValue={maxPower}
            onChangeSValue={setMaxPower}
            readOnly={readOnly}
            className="text-input lab-field-3"
          />
          <small className="lab-s-hint" id="lab-max-power-s">
            {formatPowerScaleHint(maxPower, { withScale: true })}
          </small>
        </div>

        <div>
          <label className="lab-label-2">
            加工进给速度 (mm/min)
          </label>
          <DraftNumberInput
            min={1}
            value={feedRate}
            onChangeValue={setFeedRate}
            readOnly={readOnly}
            className="text-input lab-field-3"
          />
        </div>

        <div>
          <label className="lab-label-2">
            加工遍数
          </label>
          <DraftNumberInput
            min={1}
            max={5}
            value={passes}
            onChangeValue={setPasses}
            readOnly={readOnly}
            className="text-input lab-field-3"
          />
        </div>

        {activeMode === "raster" && (
          <div>
            <label className="lab-label-2" title="填充扫描线距 / 光栅点距，对应 LightBurn 的 Interval；可用线距测试标定">
              线距 / 点距 (mm)
            </label>
            <DraftNumberInput
              step="0.01"
              min="0.01"
              value={pixelSize}
              onChangeValue={setPixelSize}
              readOnly={readOnly}
              className="text-input lab-field-3"
            />
          </div>
        )}

        <div className="lab-box-3">
          <label className="lab-label-2">
            材料别名 (逗号分隔)
          </label>
          <input
            type="text"
            value={aliases}
            onChange={(e) => setAliases(e.target.value)}
            readOnly={readOnly}
            className="text-input lab-field-3"
            placeholder="如：木牌, basswood"
          />
        </div>

        <div className="lab-box-3">
          <label className="lab-label-2">
            条目标题（可选）
          </label>
          <input
            type="text"
            maxLength={60}
            value={entryTitle}
            onChange={(e) => setEntryTitle(e.target.value)}
            readOnly={readOnly}
            className="text-input lab-field-3"
            placeholder="例如：深色照片、浅色文字"
          />
        </div>

        <div className="lab-box-3">
          <label className="lab-label-2">
            工艺与材质备注
          </label>
          <input
            type="text"
            value={notes}
            onChange={(e) => setNotes(e.target.value)}
            readOnly={readOnly}
            className="text-input lab-field-3"
            placeholder="例如：双面覆膜、浅色木纹..."
          />
        </div>
      </div>

      {!readOnly && (
        <div className="lab-row-8">
          <button
            type="button"
            id="lab-save-params"
            className="btn btn-primary lab-btn-3"
            onClick={() => handleSaveParams(false)}
            disabled={!libraryReady || !selectedMaterial}
            title={libraryReady ? undefined : LIBRARY_NOT_READY_REASON}
          >
            <Save size={14} className="lab-icon" />
            {dualView.connectedRegistered ? "保存参数" : "保存到材料库"}
          </button>
          {activeMode !== "cut" && !isSurfaceKey(selectedThickness) && (
            <button
              type="button"
              className="btn btn-ghost lab-btn-3"
              onClick={() => handleSaveParams(true)}
              disabled={!libraryReady || !selectedMaterial}
              title={
                libraryReady
                  ? "存为不分厚度的表面雕刻条目：任何厚度在没有同厚度参数时都用它（切割仍按真实厚度）"
                  : LIBRARY_NOT_READY_REASON
              }
            >
              存为表面通用
            </button>
          )}
          {libraryReady && isDirty && handleResetParams && (
            <button
              type="button"
              id="lab-reset-params"
              className="btn btn-ghost lab-btn-3"
              onClick={handleResetParams}
              title="放弃当前未保存的修改，还原为库内参数"
            >
              <RotateCcw size={13} className="lab-icon" />
              还原修改
            </button>
          )}
        </div>
      )}
    </div>
  );
}

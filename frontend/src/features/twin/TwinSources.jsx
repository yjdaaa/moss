import React from "react";
import { RefreshCw, Upload } from "lucide-react";
import { formatDurationSeconds } from "./twinState.js";
import { DraftNumberInput } from "../../ui/DraftNumberInput.jsx";

export function TwinSources({
  selectedWorkflowId,
  gcodeSourceLabel,
  resetToDemoToolpath,
  recentWorkflows,
  loadWorkflowToolpath,
  isJobRunning,
  formatTwinWorkflowLabel,
  fetchRecentWorkflows,
  loadingWorkflow,
  handleLocalGcodeImport,
  activeLayerStatus,
  toolpath,
  workspace,
  updateMaterialConfig,
  widthDraft,
  setWidthDraft,
  heightDraft,
  setHeightDraft,
  driveMode,
  twinStatusLabel,
  jobStatus,
  jobSendResult,
}) {
  return (
    <section className="m-twin-group">
      <h3>雕刻路线</h3>
        <div className="twin-card-body">
          {!selectedWorkflowId && !String(gcodeSourceLabel || "").startsWith("内置演示刀路") ? (
            <div className="twin-source-current">
              <span className="twin-field-label">当前本地文件</span>
              <div className="twin-source-value">{gcodeSourceLabel}</div>
            </div>
          ) : null}

          <div className="twin-row-actions">
            <select
              value={selectedWorkflowId}
              onChange={(e) => {
                if (!e.target.value) {
                  resetToDemoToolpath();
                  return;
                }
                const wf = recentWorkflows.find((w) => w.workflow_id === e.target.value);
                if (wf) void loadWorkflowToolpath(wf);
              }}
              className="select-input twin-select"
              aria-label="选择历史或当前工作流任务"
            >
              <option value="" disabled={isJobRunning}>
                {recentWorkflows.length > 0 ? "内置演示刀路 (60×60mm)" : "暂无工作流记录 (使用演示刀路)"}
              </option>
              {recentWorkflows.map((wf) => (
                <option key={wf.workflow_id} value={wf.workflow_id}>
                  {formatTwinWorkflowLabel(wf, { includeStatus: true })}
                </option>
              ))}
            </select>

            <button
              type="button"
              className="m-btn m-btn-sec btn-icon"
              onClick={fetchRecentWorkflows}
              disabled={loadingWorkflow}
              title="刷新工作流任务列表"
            >
              <RefreshCw size={13} />
            </button>
          </div>

          <label className="m-btn m-btn-sec twin-upload-label">
            <Upload size={13} />
            <span>加载本地 .gcode / .nc 文件推演</span>
            <input
              type="file"
              accept=".gcode,.nc,.txt"
              onChange={handleLocalGcodeImport}
              hidden
            />
          </label>

          {activeLayerStatus ? (
            <div
              className={`twin-layer-status-box${activeLayerStatus.isCut ? " is-cut" : ""}`}
              id="twin-layer-status"
              role="status"
            >
              <span className="twin-field-label">当前图层与气泵</span>
              <b>{activeLayerStatus.progressText}</b>
            </div>
          ) : null}

          {/* 刀路量化指标网格 */}
          <div className="twin-metrics-grid">
            <div className="twin-metric-box">
              <span>G-code 几何包络</span>
              <b>
                {toolpath.bounds.widthMm.toFixed(1)} × {toolpath.bounds.heightMm.toFixed(1)} mm
              </b>
            </div>
            <div className="twin-metric-box">
              <span>3D 材料外框尺寸</span>
              <b>
                {workspace.material.widthMm.toFixed(1)} × {workspace.material.heightMm.toFixed(1)} mm
              </b>
            </div>
            <div className="twin-metric-box">
              <span>出光雕刻轨迹</span>
              <b>{toolpath.cutLengthMm.toFixed(1)} mm</b>
            </div>
            <div className="twin-metric-box">
              <span>G-code 推算总时长 (1:1)</span>
              <b>{formatDurationSeconds(toolpath.estimatedSeconds)}</b>
              <small style={{ fontSize: "var(--m-fs-13)", color: "var(--m-muted)" }}>
                雕刻 {(toolpath.cutSeconds || 0).toFixed(1)}s + 空移 {(toolpath.rapidSeconds || 0).toFixed(1)}s
              </small>
            </div>
          </div>

          {/* 3D 场景摆位预览（默认收起，避免把遥测卡与行程安全卡挤出首屏，且标明不影响实际 G-code） */}
          <details className="fill-options twin-layout-fold" id="twin-scene-layout">
            <summary className="twin-layout-fold-summary">
              <span>3D 摆位预览（仅影响仿真画面）</span>
              <small className="twin-layout-fold-meta">
                {workspace.material.autoSize ? "1:1 贴合刀路" : `${workspace.material.widthMm}×${workspace.material.heightMm}mm`} · 起点 ({workspace.offsetX}, {workspace.offsetY})
              </small>
            </summary>
            <p className="wb-hint twin-layout-note">
              这里只调整本页 3D 画面里的材料尺寸与摆放位置，不改动实际 G-code 刀路；真机对刀请用工作台的「对刀起点」或「现场移头」。
            </p>

            <div className="twin-pins-box twin-layout-group">
              <div className="twin-row-actions twin-layout-group-actions">
              <button
                type="button"
                className={`m-btn m-btn-sec twin-speed-btn ${workspace.material.autoSize ? "active" : ""}`}
                onClick={() => updateMaterialConfig({ autoSize: true })}
                title="让 3D 材料外框尺寸与 G-code 几何包络严格 1:1 一致"
              >
                <span>1:1 同步刀路尺寸</span>
              </button>
              <button
                type="button"
                className="m-btn m-btn-sec twin-speed-btn"
                onClick={() =>
                  updateMaterialConfig({
                    autoSize: false,
                    widthMm: Math.min(workspace.xTravelMm, Number(((toolpath.bounds.widthMm || 60) + 10).toFixed(1))),
                    heightMm: Math.min(workspace.yTravelMm, Number(((toolpath.bounds.heightMm || 60) + 10).toFixed(1))),
                  })
                }
                title="在 G-code 尺寸基础上外扩 10mm 作为板材外框"
              >
                <span>外扩 +10mm</span>
              </button>
              <button
                type="button"
                className={`m-btn m-btn-sec twin-speed-btn ${!workspace.material.autoSize && workspace.material.widthMm === workspace.xTravelMm && workspace.material.heightMm === workspace.yTravelMm ? "active" : ""}`}
                onClick={() =>
                  updateMaterialConfig({
                    autoSize: false,
                    widthMm: workspace.xTravelMm,
                    heightMm: workspace.yTravelMm,
                    offsetX: 0,
                    offsetY: 0,
                  })
                }
                title="将材料外框设为铺满当前机台可调工作区 (如 100×100mm)"
              >
                <span>铺满台面</span>
              </button>
              <button
                type="button"
                className={`m-btn m-btn-sec twin-speed-btn ${workspace.offsetX === 0 && workspace.offsetY === 0 ? "active" : ""}`}
                onClick={() => updateMaterialConfig({ offsetX: 0, offsetY: 0 })}
                title="将材料、刀路与激光头起点重置到左下角 (0, 0)"
              >
                <span>左下角 (0,0)</span>
              </button>
              <button
                type="button"
                className="m-btn m-btn-sec twin-speed-btn"
                onClick={() => {
                  const spanW = workspace.material.widthMm;
                  const spanH = workspace.material.heightMm;
                  const cx = Math.max(0, Number(((workspace.xTravelMm - spanW) / 2).toFixed(1)));
                  const cy = Math.max(0, Number(((workspace.yTravelMm - spanH) / 2).toFixed(1)));
                  updateMaterialConfig({ offsetX: cx, offsetY: cy });
                }}
                title={`将材料、刀路与激光头一起移动到 ${workspace.xTravelMm}×${workspace.yTravelMm} mm 台面正中央`}
              >
                <span>一键台面居中</span>
              </button>
            </div>

            <div className="twin-metrics-grid">
              <label className="twin-metric-box">
                <span>材料宽 W (mm)</span>
                <input
                  type="number"
                  min={workspace.material.minWidthMm || 1}
                  max={workspace.xTravelMm}
                  step={0.5}
                  value={widthDraft !== null ? widthDraft : workspace.material.widthMm}
                  onChange={(e) => {
                    const raw = e.target.value;
                    setWidthDraft(raw);
                    const num = Number(raw);
                    if (raw !== "" && Number.isFinite(num) && num >= 1) {
                      const clampedW = Math.min(workspace.xTravelMm, Math.max(1, Number(num.toFixed(1))));
                      updateMaterialConfig({
                        autoSize: false,
                        widthMm: clampedW,
                        heightMm: workspace.material.heightMm,
                      });
                    }
                  }}
                  onBlur={() => setWidthDraft(null)}
                  className="text-input"
                  aria-label="材料外框宽度 W (mm)"
                />
                <input
                  type="range"
                  min={10}
                  max={workspace.xTravelMm}
                  step={0.5}
                  value={workspace.material.widthMm}
                  onChange={(e) => {
                    setWidthDraft(null);
                    const clampedW = Math.min(workspace.xTravelMm, Math.max(1, Number(e.target.value)));
                    updateMaterialConfig({
                      autoSize: false,
                      widthMm: clampedW,
                      heightMm: workspace.material.heightMm,
                    });
                  }}
                  className="twin-range-slider"
                  aria-label="拖动调节材料宽 W (mm)"
                />
              </label>
              <label className="twin-metric-box">
                <span>材料高 H (mm)</span>
                <input
                  type="number"
                  min={workspace.material.minHeightMm || 1}
                  max={workspace.yTravelMm}
                  step={0.5}
                  value={heightDraft !== null ? heightDraft : workspace.material.heightMm}
                  onChange={(e) => {
                    const raw = e.target.value;
                    setHeightDraft(raw);
                    const num = Number(raw);
                    if (raw !== "" && Number.isFinite(num) && num >= 1) {
                      const clampedH = Math.min(workspace.yTravelMm, Math.max(1, Number(num.toFixed(1))));
                      updateMaterialConfig({
                        autoSize: false,
                        widthMm: workspace.material.widthMm,
                        heightMm: clampedH,
                      });
                    }
                  }}
                  onBlur={() => setHeightDraft(null)}
                  className="text-input"
                  aria-label="材料外框高度 H (mm)"
                />
                <input
                  type="range"
                  min={10}
                  max={workspace.yTravelMm}
                  step={0.5}
                  value={workspace.material.heightMm}
                  onChange={(e) => {
                    setHeightDraft(null);
                    const clampedH = Math.min(workspace.yTravelMm, Math.max(1, Number(e.target.value)));
                    updateMaterialConfig({
                      autoSize: false,
                      widthMm: workspace.material.widthMm,
                      heightMm: clampedH,
                    });
                  }}
                  className="twin-range-slider"
                  aria-label="拖动调节材料高 H (mm)"
                />
              </label>
              <label className="twin-metric-box">
                <span>起点坐标 X0 (mm)</span>
                <DraftNumberInput
                  min={0}
                  max={workspace.material.maxOffsetX}
                  step={0.5}
                  value={workspace.offsetX}
                  onChangeValue={(num) => {
                    if (Number.isFinite(num)) updateMaterialConfig({ offsetX: num });
                  }}
                  className="text-input"
                  aria-label="材料与激光起点坐标 X0 (mm)"
                />
                <input
                  type="range"
                  min={0}
                  max={workspace.material.maxOffsetX}
                  step={0.5}
                  value={workspace.offsetX}
                  onChange={(e) => updateMaterialConfig({ offsetX: e.target.value })}
                  className="twin-range-slider"
                  aria-label="拖动调节 X0 坐标"
                />
              </label>
              <label className="twin-metric-box">
                <span>起点坐标 Y0 (mm)</span>
                <DraftNumberInput
                  min={0}
                  max={workspace.material.maxOffsetY}
                  step={0.5}
                  value={workspace.offsetY}
                  onChangeValue={(num) => {
                    if (Number.isFinite(num)) updateMaterialConfig({ offsetY: num });
                  }}
                  className="text-input"
                  aria-label="材料与激光起点坐标 Y0 (mm)"
                />
                <input
                  type="range"
                  min={0}
                  max={workspace.material.maxOffsetY}
                  step={0.5}
                  value={workspace.offsetY}
                  onChange={(e) => updateMaterialConfig({ offsetY: e.target.value })}
                  className="twin-range-slider"
                  aria-label="拖动调节 Y0 坐标"
                />
              </label>
            </div>
          </div>
          </details>
          {driveMode === "job" && (
            <div className="twin-job-sync-box">
              <div className="twin-job-sync-head">
                <span>实时下发状态：{twinStatusLabel(jobStatus)}</span>
                <b>
                  {jobSendResult?.lines_sent || 0} / {jobSendResult?.total_lines || toolpath.totalLines} 行
                </b>
              </div>
              <div className="streaming-progress-track">
                <div
                  className={`streaming-progress-bar ${isJobRunning ? "active" : ""}`}
                  style={{
                    width: `${
                      jobSendResult?.total_lines
                        ? Math.min(100, Math.round((jobSendResult.lines_sent / jobSendResult.total_lines) * 100))
                        : 0
                    }%`,
                  }}
                />
              </div>
            </div>
          )}
        </div>
    </section>
  );
}

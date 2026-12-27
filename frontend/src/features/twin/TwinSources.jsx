import React from "react";
import { RefreshCw, Upload } from "lucide-react";
import { formatDurationSeconds } from "./twinState.js";
import { DraftNumberInput } from "../../ui/DraftNumberInput.jsx";
import { ProgressBar } from "../../ui/index.js";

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
  const jobPercent = jobSendResult?.total_lines
    ? Math.min(100, Math.round((jobSendResult.lines_sent / jobSendResult.total_lines) * 100))
    : 0;

  return (
    <section className="m-twin-card">
      <div className="m-twin-card-head">
        <h3>雕刻路线</h3>
        <label className="m-btn m-btn-sec m-btn-sm m-twin-upload-btn">
          <Upload size={13} aria-hidden="true" />
          <span>加载本地 .gcode / .nc 文件推演</span>
          <input
            type="file"
            accept=".gcode,.nc,.txt"
            onChange={handleLocalGcodeImport}
            hidden
          />
        </label>
      </div>

      <div className="m-twin-card-body">
        {!selectedWorkflowId && !String(gcodeSourceLabel || "").startsWith("内置演示刀路") ? (
          <div className="m-twin-source-banner">
            <span className="m-twin-field-label">当前本地文件</span>
            <div className="m-twin-source-value">{gcodeSourceLabel}</div>
          </div>
        ) : null}

        <div className="m-twin-row-actions">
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
            className="m-twin-select"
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
            className="m-btn m-btn-sec m-btn-sm m-twin-icon-btn"
            onClick={fetchRecentWorkflows}
            disabled={loadingWorkflow}
            title="刷新工作流任务列表"
            aria-label="刷新工作流任务列表"
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
        </div>

        {activeLayerStatus ? (
          <div
            className={`m-twin-layer-box${activeLayerStatus.isCut ? " is-cut" : ""}`}
            id="twin-layer-status"
            role="status"
          >
            <span className="m-twin-field-label">当前图层与气泵</span>
            <b>{activeLayerStatus.progressText}</b>
          </div>
        ) : null}

        {/* 刀路量化指标网格（单层发丝分隔，不套多层卡片） */}
        <div className="m-twin-metrics">
          <div className="m-twin-metric-cell">
            <span>G-code 几何包络</span>
            <b className="m-mono">
              {toolpath.bounds.widthMm.toFixed(1)} × {toolpath.bounds.heightMm.toFixed(1)} mm
            </b>
          </div>
          <div className="m-twin-metric-cell">
            <span>3D 材料外框尺寸</span>
            <b className="m-mono">
              {workspace.material.widthMm.toFixed(1)} × {workspace.material.heightMm.toFixed(1)} mm
            </b>
          </div>
          <div className="m-twin-metric-cell">
            <span>出光雕刻轨迹</span>
            <b className="m-mono">{toolpath.cutLengthMm.toFixed(1)} mm</b>
          </div>
          <div className="m-twin-metric-cell">
            <span>G-code 推算总时长 (1:1)</span>
            <b className="m-mono">{formatDurationSeconds(toolpath.estimatedSeconds)}</b>
            <small className="m-twin-metric-sub">
              雕刻 {(toolpath.cutSeconds || 0).toFixed(1)}s + 空移 {(toolpath.rapidSeconds || 0).toFixed(1)}s
            </small>
          </div>
        </div>

        {/* 3D 场景摆位预览（默认收起，避免把遥测卡与行程安全卡挤出首屏，且标明不影响实际 G-code） */}
        <details className="m-twin-fold" id="twin-scene-layout">
          <summary className="m-twin-fold-summary">
            <span>3D 摆位预览（仅影响仿真画面）</span>
            <small className="m-twin-fold-meta m-mono">
              {workspace.material.autoSize ? "1:1 贴合刀路" : `${workspace.material.widthMm}×${workspace.material.heightMm}mm`} · 起点 ({workspace.offsetX}, {workspace.offsetY})
            </small>
          </summary>

          <div className="m-twin-fold-body">
            <p className="m-twin-note">
              这里只调整本页 3D 画面里的材料尺寸与摆放位置，不改动实际 G-code 刀路；真机对刀请用工作台的「对刀起点」或「现场移头」。
            </p>

            <div className="m-twin-chip-row">
              <button
                type="button"
                className={`m-btn m-btn-sec m-btn-sm m-twin-preset-btn${workspace.material.autoSize ? " is-active" : ""}`}
                onClick={() => updateMaterialConfig({ autoSize: true })}
                title="让 3D 材料外框尺寸与 G-code 几何包络严格 1:1 一致"
              >
                <span>1:1 同步刀路尺寸</span>
              </button>
              <button
                type="button"
                className="m-btn m-btn-sec m-btn-sm m-twin-preset-btn"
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
                className={`m-btn m-btn-sec m-btn-sm m-twin-preset-btn${!workspace.material.autoSize && workspace.material.widthMm === workspace.xTravelMm && workspace.material.heightMm === workspace.yTravelMm ? " is-active" : ""}`}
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
                className={`m-btn m-btn-sec m-btn-sm m-twin-preset-btn${workspace.offsetX === 0 && workspace.offsetY === 0 ? " is-active" : ""}`}
                onClick={() => updateMaterialConfig({ offsetX: 0, offsetY: 0 })}
                title="将材料、刀路与激光头起点重置到左下角 (0, 0)"
              >
                <span>左下角 (0,0)</span>
              </button>
              <button
                type="button"
                className="m-btn m-btn-sec m-btn-sm m-twin-preset-btn"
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

            <div className="m-twin-metrics">
              <label className="m-twin-metric-field">
                <span>材料宽 W (mm)</span>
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
                  className="m-twin-range"
                  aria-label="拖动调节材料宽 W (mm)"
                />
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
                  className="m-twin-num-input m-mono"
                  aria-label="材料外框宽度 W (mm)"
                />
              </label>

              <label className="m-twin-metric-field">
                <span>材料高 H (mm)</span>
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
                  className="m-twin-range"
                  aria-label="拖动调节材料高 H (mm)"
                />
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
                  className="m-twin-num-input m-mono"
                  aria-label="材料外框高度 H (mm)"
                />
              </label>

              <label className="m-twin-metric-field">
                <span>起点坐标 X0 (mm)</span>
                <input
                  type="range"
                  min={0}
                  max={workspace.material.maxOffsetX}
                  step={0.5}
                  value={workspace.offsetX}
                  onChange={(e) => updateMaterialConfig({ offsetX: e.target.value })}
                  className="m-twin-range"
                  aria-label="拖动调节 X0 坐标"
                />
                <DraftNumberInput
                  min={0}
                  max={workspace.material.maxOffsetX}
                  step={0.5}
                  value={workspace.offsetX}
                  onChangeValue={(num) => {
                    if (Number.isFinite(num)) updateMaterialConfig({ offsetX: num });
                  }}
                  className="m-twin-num-input m-mono"
                  aria-label="材料与激光起点坐标 X0 (mm)"
                />
              </label>

              <label className="m-twin-metric-field">
                <span>起点坐标 Y0 (mm)</span>
                <input
                  type="range"
                  min={0}
                  max={workspace.material.maxOffsetY}
                  step={0.5}
                  value={workspace.offsetY}
                  onChange={(e) => updateMaterialConfig({ offsetY: e.target.value })}
                  className="m-twin-range"
                  aria-label="拖动调节 Y0 坐标"
                />
                <DraftNumberInput
                  min={0}
                  max={workspace.material.maxOffsetY}
                  step={0.5}
                  value={workspace.offsetY}
                  onChangeValue={(num) => {
                    if (Number.isFinite(num)) updateMaterialConfig({ offsetY: num });
                  }}
                  className="m-twin-num-input m-mono"
                  aria-label="材料与激光起点坐标 Y0 (mm)"
                />
              </label>
            </div>
          </div>
        </details>

        {driveMode === "job" && (
          <div className="m-twin-job-sync">
            <div className="m-twin-job-sync-head">
              <span>实时下发状态：{twinStatusLabel(jobStatus)}</span>
              <b className="m-mono">
                {jobSendResult?.lines_sent || 0} / {jobSendResult?.total_lines || toolpath.totalLines} 行
              </b>
            </div>
            <ProgressBar value={jobPercent} tone={isJobRunning ? "ok" : "neutral"} />
          </div>
        )}
      </div>
    </section>
  );
}

import React, { useEffect, useRef } from "react";
import { Upload, X } from "lucide-react";
import { uploadRawFile } from "../../api/client.js";
import { showAlert } from "../../ui/appDialog.js";
import { IMAGE_PRESET_HINTS, detectImagePreset } from "../materials/qualityPresets.js";
import { handleWorkbenchSvgFile, isSvgFile } from "../engrave/svgImport.js";
import {
  IMAGE_ENGRAVING_MODE_OPTIONS,
  IMAGE_INTERVAL_SCALE_LIMITS,
  IMAGE_MIDTONE_LIMITS,
  IMAGE_MODE_OPTIONS,
  beginOwnedUpload,
  imageAdvancedSummary,
  midtoneLabel,
  resolveImageMidtone,
} from "../engrave/workbenchParams.js";
import QualityPresetBar from "../engrave/components/QualityPresetBar.jsx";
import FillOptionsPanel from "../engrave/components/FillOptionsPanel.jsx";
import { OriginBadge } from "../../ui/OriginBadge.jsx";

/** 雕刻工作台 ② 加工内容 · 图片处理：上传原图、雕刻方式（位图扫描 / 矢量轮廓描边）、质量预设、成品尺寸与图片高级设置。原样搬自 pages/HomePage.jsx（2026-11-16 按职责拆分） */
export function WorkbenchImageTool({
  addLog,
  onNavigate = null,
  uploadedImagePath,
  setUploadedImagePath,
  uploadedImageName,
  setUploadedImageName,
  uploadedImageThumb,
  setUploadedImageThumb,
  imageEngravingMode = "raster",
  setImageEngravingMode,
  imageMode,
  setImageMode,
  imageExtras,
  setImageExtra,
  midtoneTouched = false,
  machineMidtoneGamma = null,
  onChangeMidtone = null,
  onResetMidtone = null,
  imageFields,
  applyImageQualityPreset,
  imageWidthMm,
  setImageWidthMm,
  imageHeightMm,
  setImageHeightMm,
  fillSettings,
  updateFillSettings,
  maxWidthMm = 1000,
  maxHeightMm = 1000,
  uploadSeqRef: ownerUploadSeqRef = null,
  ownerMountedRef = null,
}) {
  const limitW = Number(maxWidthMm) > 0 ? Number(maxWidthMm) : 1000;
  const limitH = Number(maxHeightMm) > 0 ? Number(maxHeightMm) : 1000;
  const isOutline = imageEngravingMode === "outline";
  const effectiveMidtoneTouched = Boolean(midtoneTouched || imageExtras?.midtoneTouched);
  const activeMachineMidtone = isOutline ? null : machineMidtoneGamma;
  const midtoneState = resolveImageMidtone({
    midtoneGamma: imageExtras?.midtoneGamma,
    midtoneTouched: effectiveMidtoneTouched,
    machineMidtoneGamma: activeMachineMidtone,
  });
  const midtoneText = midtoneLabel(imageExtras?.midtoneGamma, {
    midtoneTouched: effectiveMidtoneTouched,
    machineMidtoneGamma: activeMachineMidtone,
  });
  // 上传序号与存活标志优先用状态拥有者（HomePage）传下来的：切换工具标签卸载本组件时，已发出的上传返回后
  // 仍写回拥有者状态；未传时（单独渲染）退回组件自己的
  const localSeqRef = useRef(0);
  const localMountedRef = useRef(true);
  useEffect(() => {
    localMountedRef.current = true;
    return () => {
      localMountedRef.current = false;
    };
  }, []);
  const uploadSeqRef = ownerUploadSeqRef || localSeqRef;
  const liveRef = ownerMountedRef || localMountedRef;
  return (
    <div className="tool-body wb-spacer">
      <div className="wb-spacer-2">
        <label className="wb-label-2">
          上传图像文件 (PNG / JPG / BMP / GIF / WebP / SVG)
        </label>
        <div className="wb-file-picker-row">
          <label className="btn btn-ghost wb-file-picker-btn" id="wb-image-picker-btn">
            <Upload size={14} aria-hidden="true" />
            <span>{uploadedImagePath ? "更换图像文件…" : "选择图像文件…"}</span>
            <input
              id="wb-image-file-input"
              type="file"
              accept=".png,.jpg,.jpeg,.bmp,.gif,.webp,.svg,image/svg+xml"
              onChange={async (e) => {
                const file = e.target.files?.[0];
                e.target.value = "";
                if (!file) return;
                // r80：SVG 仅在前端本地清洗展开，不经 /api/upload 落盘，直接按矢量移交创作画板
                if (isSvgFile(file)) {
                  await handleWorkbenchSvgFile(file, {
                    addLog,
                    onNavigate,
                    alert: showAlert,
                  });
                  return;
                }
                if (file.size > 20 * 1024 * 1024) {
                  showAlert("图片文件过大（上限 20 MB），请先压缩分辨率后再上传。", {
                    title: "图片超出大小限制",
                    tone: "warning",
                  });
                  return;
                }
                const stillCurrent = beginOwnedUpload(uploadSeqRef, liveRef);
                addLog("FILE", `正在上传素材: ${file.name}...`, "info");
                try {
                  const res = await uploadRawFile(file, file.name);
                  if (!stillCurrent()) return;
                  if (res.ok && res.data?.success) {
                    const savedPath = res.data.result?.file_path || file.name;
                    setUploadedImagePath(savedPath);
                    setUploadedImageName(file.name);
                    if (typeof URL !== "undefined" && typeof URL.createObjectURL === "function") {
                      setUploadedImageThumb(URL.createObjectURL(file));
                    } else {
                      setUploadedImageThumb(res.data.result?.preview_url || "");
                    }
                    addLog("FILE", `已保存至工作区: ${file.name}`, "ok");
                  } else {
                    const err = res.data?.result || "上传失败";
                    addLog("FILE", `图片上传失败: ${err}`, "error");
                    showAlert(err, { title: "图片上传失败", tone: "error" });
                  }
                } catch (err) {
                  if (!stillCurrent()) return;
                  addLog("FILE", `网络或系统异常: ${err.message}`, "error");
                  showAlert(err.message, { title: "上传异常", tone: "error" });
                }
              }}
              className="sr-only-file file-input wb-field-6"
            />
          </label>
          {uploadedImagePath && (
            <button
              type="button"
              id="wb-image-clear-btn"
              className="btn btn-ghost wb-file-clear-btn"
              onClick={() => {
                uploadSeqRef.current += 1;
                setUploadedImagePath("");
                setUploadedImageName("");
                setUploadedImageThumb("");
              }}
              title="移除已选择的图像文件"
              aria-label="移除已选择的图像文件"
            >
              <X size={13} aria-hidden="true" />
              <span>移除</span>
            </button>
          )}
        </div>
        {uploadedImagePath && (
          <div className="wb-box-2 wb-image-thumb-row" id="wb-image-selected">
            {uploadedImageThumb && (
              <img src={uploadedImageThumb} alt="已选原图缩略图" className="wb-image-thumb" />
            )}
            <span className="wb-image-name">✓ 已选原图: {uploadedImageName || uploadedImagePath}</span>
          </div>
        )}
      </div>
      <label className="wb-spacer-2">
        <span className="wb-label-2">雕刻方式</span>
        <select
          id="wb-image-engraving-mode"
          value={imageEngravingMode}
          onChange={(e) => setImageEngravingMode?.(e.target.value)}
          className="select-input wb-compact-select"
        >
          {IMAGE_ENGRAVING_MODE_OPTIONS.map((opt) => (
            <option key={opt.value} value={opt.value}>{opt.label}</option>
          ))}
        </select>
      </label>
      {!isOutline && !imageExtras.passThrough && (
        <QualityPresetBar
          id="wb-image-preset"
          value={detectImagePreset(imageMode, imageExtras.intervalScale)}
          hints={IMAGE_PRESET_HINTS}
          onSelect={applyImageQualityPreset}
        />
      )}
      <div className="wb-params-grid wb-params-grid--2">
        <label>
          <span>成品宽 mm</span>
          <input
            id="wb-image-width"
            type="number"
            inputMode="decimal"
            min={1}
            max={limitW}
            placeholder={`自动 (≤${limitW})`}
            value={imageWidthMm}
            onChange={(e) => setImageWidthMm(e.target.value)}
            className="text-input"
          />
        </label>
        <label>
          <span>成品高 mm</span>
          <input
            id="wb-image-height"
            type="number"
            inputMode="decimal"
            min={1}
            max={limitH}
            placeholder={`自动 (≤${limitH})`}
            value={imageHeightMm}
            onChange={(e) => setImageHeightMm(e.target.value)}
            className="text-input"
          />
        </label>
      </div>
      <div className="wb-params-hint wb-origin-inline" id="wb-image-origin-hint">
        <OriginBadge origin="lower_left" />
        <span>对刀起点：图片左下角（开刻前把激光头移到图片左下角）</span>
      </div>
      <details className="fill-options" id="wb-image-advanced">
        <summary>
          <span className="fill-options-title">高级设置 · 图像转换与补偿</span>
          <span className="fill-options-summary">
            {imageAdvancedSummary(imageMode, imageExtras, {
              midtoneTouched: effectiveMidtoneTouched,
              machineMidtoneGamma: activeMachineMidtone,
            })}
          </span>
        </summary>
        <div className="wb-params-grid wb-params-grid--2">
          <label>
            <span>转换方式</span>
            <select
              id="wb-image-mode"
              value={imageMode}
              onChange={(e) => setImageMode(e.target.value)}
              className="select-input wb-compact-select"
            >
              {IMAGE_MODE_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>{opt.label}</option>
              ))}
            </select>
          </label>
          {!imageExtras.passThrough && (
            <label title="行间距 = 材料推荐线距 × 倍数；大于 1 更快更粗，小于 1 更细更深">
              <span>行间距倍数</span>
              <input
                id="wb-image-interval-scale"
                type="number"
                inputMode="decimal"
                min={IMAGE_INTERVAL_SCALE_LIMITS.min}
                max={IMAGE_INTERVAL_SCALE_LIMITS.max}
                step={0.1}
                placeholder="1"
                value={imageExtras.intervalScale}
                onChange={(e) => setImageExtra("intervalScale", e.target.value)}
                className="text-input"
              />
            </label>
          )}
          {imageFields.halftone && (
            <>
              <label>
                <span>网点网格 mm</span>
                <input
                  id="wb-image-halftone-cell"
                  type="number"
                  inputMode="decimal"
                  min={0.1}
                  max={10}
                  step={0.05}
                  placeholder="自动"
                  value={imageExtras.halftoneCellMm}
                  onChange={(e) => setImageExtra("halftoneCellMm", e.target.value)}
                  className="text-input"
                />
              </label>
              <label>
                <span>网点角度 °</span>
                <input
                  id="wb-image-halftone-angle"
                  type="number"
                  inputMode="decimal"
                  min={-90}
                  max={90}
                  placeholder="45"
                  value={imageExtras.halftoneAngleDeg}
                  onChange={(e) => setImageExtra("halftoneAngleDeg", e.target.value)}
                  className="text-input"
                />
              </label>
            </>
          )}
          {imageFields.grayscale && (
            <label title="最黑处用本次功率（推荐或自定义），最浅处用这里的最小功率；纯白不出光">
              <span>灰度最小功率 %</span>
              <input
                id="wb-image-gray-min"
                type="number"
                inputMode="decimal"
                min={0}
                max={99}
                placeholder="0"
                value={imageExtras.grayMinPowerPercent}
                onChange={(e) => setImageExtra("grayMinPowerPercent", e.target.value)}
                className="text-input"
              />
            </label>
          )}
          {/* 中间调只作用于位图扫描；矢量轮廓描边不用灰度，隐藏 */}
          {!isOutline && (
            <div
              className="wb-image-midtone"
              title="烧出来中间调太深就往左（更浅），太浅就往右（更深）；不同材料合适的值不一样"
            >
              <div className="wb-image-midtone-head">
                <label htmlFor="wb-image-midtone">
                  <span>中间调 <em id="wb-image-midtone-value">{midtoneText}</em></span>
                </label>
                {effectiveMidtoneTouched && activeMachineMidtone != null && onResetMidtone ? (
                  <button
                    type="button"
                    id="wb-image-midtone-reset"
                    className="btn btn-ghost wb-midtone-reset-btn"
                    onClick={onResetMidtone}
                  >
                    恢复机器实测
                  </button>
                ) : null}
              </div>
              <input
                id="wb-image-midtone"
                type="range"
                min={IMAGE_MIDTONE_LIMITS.min}
                max={IMAGE_MIDTONE_LIMITS.max}
                step={IMAGE_MIDTONE_LIMITS.step}
                value={Number.isFinite(midtoneState.sliderValue) ? midtoneState.sliderValue : 1}
                onChange={(e) => {
                  if (onChangeMidtone) onChangeMidtone(e.target.value);
                  else setImageExtra("midtoneGamma", e.target.value);
                }}
                aria-valuetext={midtoneText}
              />
            </div>
          )}
          <label title="每段出光两端各缩短一半，抵消光斑直径；须小于行间距">
            <span>点宽补偿 mm</span>
            <input
              id="wb-image-dot-width"
              type="number"
              inputMode="decimal"
              min={0}
              max={0.5}
              step={0.01}
              placeholder="不补偿"
              value={imageExtras.dotWidthMm}
              onChange={(e) => setImageExtra("dotWidthMm", e.target.value)}
              className="text-input"
            />
          </label>
        </div>
        <div className="wb-image-switches">
          <label className="wb-params-switch" title="明暗对调，适合石板、玻璃等刻痕发白的材料">
            <input
              id="wb-image-negative"
              type="checkbox"
              checked={imageExtras.negative}
              onChange={(e) => setImageExtra("negative", e.target.checked)}
            />
            <span>反相（石板 / 玻璃）</span>
          </label>
          <label className="wb-params-switch" title="不重采样，按原图像素逐点雕刻；行间距 = 成品宽度 ÷ 原图像素宽">
            <input
              id="wb-image-pass-through"
              type="checkbox"
              checked={imageExtras.passThrough}
              onChange={(e) => setImageExtra("passThrough", e.target.checked)}
            />
            <span>直通（不重采样）</span>
          </label>
        </div>
        {imageFields.grayscale && (
          <div className="wb-params-hint">灰度变功率适合二极管激光；最黑处用本次功率，可在下方“这次自定义功率和速度”里调最大功率。</div>
        )}
      </details>
      {/* 逐行扫描用得上的扫描设置（r46）：双向、扫描偏移与过扫描，与文字 / 画板共用一份本机设置 */}
      {fillSettings && updateFillSettings ? (
        <FillOptionsPanel idPrefix="wb-img" settings={fillSettings} onChange={updateFillSettings} scanOnly />
      ) : null}
    </div>
  );
}

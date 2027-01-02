import React from "react";
import { AlertTriangle, Box, FileCode, Image as ImageIcon, RefreshCw, Type } from "lucide-react";
import { materialLook } from "../../materials/materialLook.js";
import { useBurnArt } from "../../materials/useBurnArt.js";
import { Button, Empty, Pill, Spinner } from "../../ui/index.js";
import { PhotoCompareArtBox, PhotoCompareModes, usePhotoCompare } from "./PhotoCompareOverlay.jsx";
import { computeSlabLayout } from "./slabLayout.js";
import { useOriginalPhoto } from "./useOriginalPhoto.js";

export { computeSlabLayout };

function OriginCrosshair({ xPct, yPct, origin }) {
  const title =
    origin === "lower_left"
      ? "起点：左下角"
      : origin === "point2"
        ? "起点：第 2 个标记点"
        : origin === "file_defined"
          ? "起点：文件 X0 Y0"
          : "起点：正中间";
  return (
    <span
      className="m-make-origin"
      style={{ left: `${xPct}%`, top: `${yPct}%` }}
      data-testid="make-origin-crosshair"
      data-origin={origin}
      title={title}
      aria-label={title}
    >
      <svg viewBox="-12 -12 24 24" aria-hidden="true">
        <path
          d="M-9 0H-3.2M3.2 0H9M0 -9V-3.2M0 3.2V9"
          fill="none"
          stroke="#FFFFFF"
          strokeWidth="3.2"
          strokeLinecap="round"
          opacity="0.92"
        />
        <path
          d="M-9 0H-3.2M3.2 0H9M0 -9V-3.2M0 3.2V9"
          fill="none"
          stroke="#E0182E"
          strokeWidth="1.6"
          strokeLinecap="round"
        />
      </svg>
    </span>
  );
}

/**
 * 创作弹层预览区：
 * - 木板/亚克力/皮革/金属底图来自 `materials/materialLook.js` 的真实材质贴图；
 * - 预览图经共用 `useBurnArt` 鉴权拉取并转为真实材料烧灼/打标色（透明图自动裁切到墨迹边界）；
 * - 木板、图案、红十字全部由 `computeSlabLayout` 从同一套毫米坐标换算。
 */
export function MakePreviewStage({
  tool = "text",
  hasContent = false,
  loadingFile = false,
  material = "椴木",
  previewUrl = "",
  originalPhotoThumb = "",
  originalPhotoPath = "",
  workflow = null,
  dimensions = null,
  origin = "center",
  previewStatus = "idle",
  previewError = "",
  isPhone = false,
  onPickFile = null,
  onRetry = null,
  onOpenTwin = null,
  notices = null,
}) {
  const look = materialLook(material);
  const burnSource = hasContent ? (previewUrl || workflow?.artifacts?.image_file || "") : "";
  const burn = useBurnArt({ source: burnSource, material, maxSize: 1024 });

  const originalPhoto = useOriginalPhoto({
    enabled: tool === "image" && hasContent,
    thumbUrl: originalPhotoThumb,
    filePath: originalPhotoPath,
    fallbackPath: workflow?.artifacts?.source_image_file || "",
  });

  const layout = computeSlabLayout({
    workflow,
    dimensions,
    origin,
    isTransparent: burn.url ? burn.isTransparent : undefined,
  });

  const isUpdating = previewStatus === "pending" || previewStatus === "updating";
  const isError = previewStatus === "error";
  const showBoard = Boolean(hasContent && burnSource && (burn.url || burn.loading));
  const compareActive = Boolean(
    tool === "image" && hasContent && showBoard && originalPhoto.ready && originalPhoto.url,
  );
  const compare = usePhotoCompare({
    enabled: compareActive,
    photoKey: originalPhoto.photoKey,
  });

  const stageState = loadingFile && !hasContent
    ? "updating"
    : !hasContent
      ? "empty"
      : isError
        ? "error"
        : isUpdating
          ? "updating"
          : showBoard && previewStatus === "fresh"
            ? "fresh"
            : showBoard
              ? "stale"
              : "empty";

  const inkBlendClass = burn.blend === "multiply" ? "m-make-burn-multiply" : "m-make-burn-normal";

  const emptyConfig =
    tool === "file"
      ? {
          icon: <FileCode />,
          title: "还没选文件",
          detail: "支持 G 码（.gcode、.nc）；SVG / DXF 会自动放进画板",
          actionLabel: "选择文件",
        }
      : tool === "image"
        ? {
            icon: <ImageIcon />,
            title: "还没选照片",
            detail: "支持 PNG / JPG / BMP / WebP；SVG 会自动放进画板",
            actionLabel: "选择照片",
          }
        : {
            icon: <Type />,
            title: "想刻什么字？",
            detail: isPhone ? "在下面输入，这里马上看到效果" : "在右边输入，这里马上看到效果",
            actionLabel: "",
          };

  const hasNoticeChips = Boolean(
    notices
      && (notices.fitNote
        || (Array.isArray(notices.warnings) && notices.warnings.length > 0)),
  );

  return (
    <div
      className={`m-make-pv${compareActive ? " has-compare-modes" : ""}`}
      data-testid="make-preview"
      data-preview-state={stageState}
      data-material-kind={look.kind}
    >
      {loadingFile && !hasContent ? (
        <Spinner size="lg" label="正在载入文件…" data-testid="make-preview-status" />
      ) : !hasContent ? (
        <Empty
          icon={emptyConfig.icon}
          title={emptyConfig.title}
          detail={emptyConfig.detail}
          actions={
            emptyConfig.actionLabel && onPickFile ? (
              <Button variant="pri" data-testid="make-empty-pick-btn" onClick={onPickFile}>
                {emptyConfig.actionLabel}
              </Button>
            ) : null
          }
        />
      ) : !showBoard && isUpdating ? (
        <Spinner size="lg" label="正在更新预览…" data-testid="make-preview-status" />
      ) : !showBoard && isError ? (
        <div className="m-make-err-card" role="alert" data-testid="make-preview-error">
          <AlertTriangle className="m-make-err-ic" aria-hidden="true" />
          <b className="m-make-err-title">预览更新失败</b>
          <p className="m-make-err-msg">{previewError || "请调整设置后重试"}</p>
          {onRetry ? (
            <Button size="sm" variant="sec" icon={<RefreshCw aria-hidden="true" />} onClick={onRetry}>
              重试
            </Button>
          ) : null}
        </div>
      ) : showBoard ? (
        <>
          {compareActive ? (
            <PhotoCompareModes mode={compare.mode} onChange={compare.selectMode} />
          ) : null}

          <div
            className={`m-make-slab-stage${isUpdating ? " is-updating" : ""}${compareActive ? " has-compare-modes" : ""}`}
          >
            <div
              className="m-make-slab-wrap"
              style={{
                "--slab-ratio": String(layout.boardW / layout.boardH),
                aspectRatio: `${layout.boardW} / ${layout.boardH}`,
              }}
            >
              <div className="m-make-slab-face">
                <div
                  className={`m-make-slab m-make-slab-${look.kind}`}
                  style={{ backgroundImage: `url("${look.texture}")` }}
                >
                  <span className="m-make-slab-sheen" aria-hidden="true" />
                  {compareActive ? (
                    <PhotoCompareArtBox
                      boxStyle={{
                        left: `${layout.compareBox.leftPct}%`,
                        top: `${layout.compareBox.topPct}%`,
                        width: `${layout.compareBox.widthPct}%`,
                        height: `${layout.compareBox.heightPct}%`,
                      }}
                      compareBox={layout.compareBox}
                      originalUrl={originalPhoto.url}
                      burnUrl={burn.url}
                      inkBlendClass={inkBlendClass}
                      compare={compare}
                      onOriginalError={originalPhoto.markBroken}
                    />
                  ) : (
                    <div
                      className="m-make-art-box"
                      style={{
                        left: `${layout.leftPct}%`,
                        top: `${layout.topPct}%`,
                        width: `${layout.artWidthPct}%`,
                        height: `${layout.artHeightPct}%`,
                      }}
                    >
                      {burn.url ? (
                        <img
                          src={burn.url}
                          alt="雕刻效果预览"
                          className={`m-make-burn-img ${inkBlendClass}`}
                          draggable="false"
                        />
                      ) : null}
                    </div>
                  )}
                </div>
                {layout.showOriginCrosshair ? (
                  <OriginCrosshair xPct={layout.originXPct} yPct={layout.originYPct} origin={origin} />
                ) : null}
              </div>
              <span className={`m-make-slab-edge m-make-slab-edge-${look.kind}`} aria-hidden="true" />
            </div>
          </div>

          {onOpenTwin && workflow?.workflow_id ? (
            <button
              type="button"
              className="m-make-look"
              onClick={() => onOpenTwin(workflow)}
              aria-label="立体看看"
              title="立体看看"
              data-testid="make-open-twin"
            >
              <Box aria-hidden="true" />
              <span className="m-make-look-label">立体看看</span>
            </button>
          ) : null}

          {isUpdating ? (
            <div className="m-make-pv-badge" data-testid="make-preview-status">
              <Spinner inline size="sm" label="正在更新预览…" />
            </div>
          ) : null}

          {isError ? (
            <div className="m-make-pv-errbar" role="alert" data-testid="make-preview-error">
              <AlertTriangle aria-hidden="true" />
              <span className="m-make-pv-errtext">{previewError || "预览更新失败"}</span>
              {onRetry ? (
                <Button size="sm" variant="sec" onClick={onRetry}>
                  重试
                </Button>
              ) : null}
            </div>
          ) : null}

          {!isUpdating && !isError && hasNoticeChips ? (
            <div className="m-make-pv-notes" data-testid="make-preview-notes">
              {notices.warnings?.map((w, idx) => (
                <Pill key={`w-${idx}`} tone="warn">
                  {w}
                </Pill>
              ))}
              {notices.fitNote ? <Pill tone="neutral">{notices.fitNote}</Pill> : null}
            </div>
          ) : null}
        </>
      ) : (
        <Spinner size="lg" label="正在准备预览…" data-testid="make-preview-status" />
      )}
    </div>
  );
}

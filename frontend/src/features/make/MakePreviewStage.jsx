import React from "react";
import { AlertTriangle, Box, FileCode, Image as ImageIcon, RefreshCw, Type } from "lucide-react";
import { resolveApiUrl } from "../../api/client.js";
import { isRemoteMode, readAuthToken } from "../../authSession.js";
import { materialLook } from "../../materials/materialLook.js";
import { Button, Empty, Pill, Spinner } from "../../ui/index.js";

/**
 * 按真实预览尺寸（mm）与起点计算木板与刻痕的相对位置和红十字坐标（百分比）。
 * - 保持刻痕真实宽高比不变形；有木牌外框尺寸时严格按木牌与图案的真实比例排布；
 * - 文件模式（`origin === "file_defined"` 或上传 G-code）仅当后端给了有效 `frame_mm` 且能算出
 *   真实 X0 Y0 落点时画红十字，算不出就不画，绝不误画在左下角。
 */
export function computeSlabLayout({ workflow = null, dimensions = null, origin = "center" } = {}) {
  const artW = Number(dimensions?.width ?? workflow?.artifacts?.width_mm);
  const artH = Number(dimensions?.height ?? workflow?.artifacts?.height_mm);
  const hasRealArt = Number.isFinite(artW) && artW > 0 && Number.isFinite(artH) && artH > 0;
  const safeArtW = hasRealArt ? artW : 40;
  const safeArtH = hasRealArt ? artH : 16;

  const rawBoardW = Number(workflow?.artifacts?.board_width_mm);
  const rawBoardH = Number(workflow?.artifacts?.board_height_mm);
  const hasBoard = Number.isFinite(rawBoardW) && rawBoardW > 0 && Number.isFinite(rawBoardH) && rawBoardH > 0;

  let boardW;
  let boardH;
  if (hasBoard) {
    boardW = Math.max(rawBoardW, safeArtW);
    boardH = Math.max(rawBoardH, safeArtH);
  } else {
    const padX = Math.max(8, safeArtW * 0.22);
    const padY = Math.max(7, safeArtH * 0.34);
    boardW = Math.max(58, safeArtW + padX * 2);
    boardH = Math.max(36, safeArtH + padY * 2);
    // 防止极扁/极瘦的文字把整块木板拉得难以辨认：只扩宽板子留白，不压扁刻痕比例
    const ratio = boardW / boardH;
    if (ratio > 1.85) {
      boardH = boardW / 1.85;
    } else if (ratio < 0.72) {
      boardW = boardH * 0.72;
    }
  }

  const artWidthPct = Math.min(92, Math.max(12, (safeArtW / boardW) * 100));
  const artHeightPct = Math.min(88, Math.max(12, (safeArtH / boardH) * 100));
  const leftPct = (100 - artWidthPct) / 2;
  const topPct = (100 - artHeightPct) / 2;

  let showOriginCrosshair = true;
  let originXPct = 50;
  let originYPct = 50;

  if (origin === "file_defined" || workflow?.source_type === "gcode") {
    const frame = workflow?.artifacts?.frame_mm;
    const minX = Number(frame?.min_x);
    const maxX = Number(frame?.max_x);
    const minY = Number(frame?.min_y);
    const maxY = Number(frame?.max_y);
    if (
      frame
      && [minX, maxX, minY, maxY].every(Number.isFinite)
      && maxX > minX
      && maxY > minY
    ) {
      const fx = (0 - minX) / (maxX - minX);
      const fy = (maxY - 0) / (maxY - minY);
      const cx = leftPct + fx * artWidthPct;
      const cy = topPct + fy * artHeightPct;
      if (cx >= 0 && cx <= 100 && cy >= 0 && cy <= 100) {
        originXPct = cx;
        originYPct = cy;
        showOriginCrosshair = true;
      } else {
        showOriginCrosshair = false;
      }
    } else {
      showOriginCrosshair = false;
    }
  } else if (origin === "lower_left") {
    originXPct = leftPct;
    originYPct = topPct + artHeightPct;
  } else if (origin === "point2") {
    originXPct = leftPct + artWidthPct;
    originYPct = topPct + artHeightPct;
  }

  return {
    boardW: Math.round(boardW * 10) / 10,
    boardH: Math.round(boardH * 10) / 10,
    artW: Math.round(safeArtW * 10) / 10,
    artH: Math.round(safeArtH * 10) / 10,
    artWidthPct: Math.round(artWidthPct * 100) / 100,
    artHeightPct: Math.round(artHeightPct * 100) / 100,
    leftPct: Math.round(leftPct * 100) / 100,
    topPct: Math.round(topPct * 100) / 100,
    originXPct: Math.round(originXPct * 100) / 100,
    originYPct: Math.round(originYPct * 100) / 100,
    showOriginCrosshair,
    hasRealArt,
  };
}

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
 * - 刻痕使用后端生成的真实预览图叠放（乘算烧灼 / 阳极氧化铝打白），大小比例与起点红十字按真实数据绘制；
 * - 清晰露出“正在更新预览”“更新失败 + 重试”及空态。
 */
export function MakePreviewStage({
  tool = "text",
  hasContent = false,
  material = "椴木",
  previewUrl = "",
  workflow = null,
  dimensions = null,
  origin = "center",
  previewStatus = "idle",
  previewError = "",
  isPhone = false,
  onRetry = null,
  onOpenTwin = null,
  notices = null,
}) {
  const look = materialLook(material);
  const layout = computeSlabLayout({ workflow, dimensions, origin });
  const isUpdating = previewStatus === "pending" || previewStatus === "updating";
  const isError = previewStatus === "error";
  const showBoard = Boolean(hasContent && previewUrl);

  const stageState = !hasContent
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

  const inkBlendClass =
    look.kind === "anodized"
      ? "m-make-burn-anodized"
      : look.kind === "acrylic"
        ? "m-make-burn-acrylic"
        : "m-make-burn-multiply";

  const emptyConfig =
    tool === "file"
      ? {
          icon: <FileCode />,
          title: "还没选文件",
          detail: "选好 .gcode / .nc 后，这里会画出它要走的路线；.svg / .dxf 会直接放进画板",
        }
      : tool === "image"
        ? {
            icon: <ImageIcon />,
            title: "还没选照片",
            detail: isPhone ? "在下面选一张照片，这里马上看到效果" : "在右边选一张照片，这里马上看到效果",
          }
        : {
            icon: <Type />,
            title: "想刻什么字？",
            detail: isPhone ? "在下面输入，这里马上看到效果" : "在右边输入，这里马上看到效果",
          };

  const hasNoticeChips = Boolean(
    notices
      && (notices.fitNote
        || notices.routeNote
        || notices.fillNote
        || notices.midtoneNote
        || (Array.isArray(notices.warnings) && notices.warnings.length > 0)),
  );

  return (
    <div
      className="m-make-pv"
      data-testid="make-preview"
      data-preview-state={stageState}
      data-material-kind={look.kind}
    >
      {!hasContent ? (
        <Empty icon={emptyConfig.icon} title={emptyConfig.title} detail={emptyConfig.detail} />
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
          <div className={`m-make-slab-stage${isUpdating ? " is-updating" : ""}`}>
            <div
              className="m-make-slab-wrap"
              style={{
                "--slab-ratio": String(layout.boardW / layout.boardH),
                aspectRatio: `${layout.boardW} / ${layout.boardH}`,
              }}
            >
              <div
                className={`m-make-slab m-make-slab-${look.kind}`}
                style={{ backgroundImage: `url("${look.texture}")` }}
              >
                <span className="m-make-slab-sheen" aria-hidden="true" />
                <div
                  className="m-make-art-box"
                  style={{
                    left: `${layout.leftPct}%`,
                    top: `${layout.topPct}%`,
                    width: `${layout.artWidthPct}%`,
                    height: `${layout.artHeightPct}%`,
                  }}
                >
                  <img
                    src={previewUrl}
                    alt="雕刻效果预览"
                    className={`m-make-burn-img ${inkBlendClass}`}
                    onError={(e) => {
                      // 远程 / 局域网带鉴权令牌时严禁回退成无鉴权直链
                      if (isRemoteMode() || Boolean(readAuthToken())) return;
                      const imgFile = workflow?.artifacts?.image_file;
                      if (imgFile && !e.currentTarget.dataset.retried) {
                        e.currentTarget.dataset.retried = "true";
                        e.currentTarget.src = resolveApiUrl(`/preview?path=${encodeURIComponent(imgFile)}&t=${Date.now()}`);
                      }
                    }}
                  />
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
              {notices.midtoneNote ? <Pill tone="neutral">{notices.midtoneNote}</Pill> : null}
              {notices.routeNote ? <Pill tone="neutral">{notices.routeNote}</Pill> : null}
              {notices.fitNote ? <Pill tone="neutral">{notices.fitNote}</Pill> : null}
              {notices.fillNote ? <Pill tone="neutral">{notices.fillNote}</Pill> : null}
            </div>
          ) : null}
        </>
      ) : (
        <Spinner size="lg" label="正在准备预览…" data-testid="make-preview-status" />
      )}
    </div>
  );
}

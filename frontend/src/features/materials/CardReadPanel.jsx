import React, { useEffect, useState } from "react";
import { Link2, RefreshCw, RotateCcw } from "lucide-react";
import { fetchPreviewBlobUrl, previewResourcePath } from "../../api/client.js";
import { isRemoteMode, readAuthToken, resolveApiUrl } from "../../shared/api/authSession.js";
import {
  buildCardCellMatrix,
  buildCardHighlightOverlays,
  formatConfidenceSummary,
  formatRecommendationLine,
  formatTestCardOptionLabel,
  resolveEffectiveRecommendations,
} from "./cardRead.js";
import {
  Button,
  CardBlock,
  Check,
  Disclosure,
  Group,
  Pill,
  Row,
  Segmented,
  Spinner,
  Warn,
} from "../../ui/index.js";

function CardRectifiedPreview({ imageUrl, overlays = [] }) {
  const needsAuthBlob = isRemoteMode() || Boolean(readAuthToken());
  const [blobUrl, setBlobUrl] = useState("");

  useEffect(() => {
    if (!needsAuthBlob || !imageUrl) {
      setBlobUrl("");
      return undefined;
    }
    let cancelled = false;
    let created = "";
    fetchPreviewBlobUrl(imageUrl).then((value) => {
      created = value;
      if (cancelled) {
        if (value) URL.revokeObjectURL(value);
      } else {
        setBlobUrl(value);
      }
    });
    return () => {
      cancelled = true;
      if (created) URL.revokeObjectURL(created);
    };
  }, [needsAuthBlob, imageUrl]);

  const src = needsAuthBlob ? blobUrl : (imageUrl ? resolveApiUrl(imageUrl) : "");
  if (!imageUrl) return null;

  return (
    <div className="m-card-rect-wrap" data-testid="card-read-rectified">
      {src ? (
        <img src={src} alt="摆正后的综合测试卡照片" className="m-card-rect-img" />
      ) : (
        <Spinner label="正在加载摆正后的照片…" />
      )}
      {src && overlays.length > 0 ? (
        <div className="m-card-rect-overlays" aria-hidden="true">
          {overlays.map((box) => (
            <div
              key={`${box.kind}-${box.cellNumber}`}
              className={`m-card-rect-box${box.kind === "photo" ? " is-photo" : ""}`}
              style={{
                left: `${box.leftPct}%`,
                top: `${box.topPct}%`,
                width: `${box.widthPct}%`,
                height: `${box.heightPct}%`,
              }}
            >
              <span className="m-card-rect-box-tag">{box.label}</span>
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}

/**
 * 新版拍照读卡结果与历史卡面板（用于 TestBurnSheet 第 3 步与“以前的卡”入口）：
 * 完整保留摆正图高亮、雕刻/照片推荐、灰阶与中间调、置信度与质量警告、
 * 5×5 深浅表手动改选、同时更新通用推荐、跨机确认与手机只读拦截。
 */
export function CardReadPanel({
  cardRead,
  showHistoryPicker = false,
  hideInlineSaveButton = false,
  onOpenConnection = null,
  onSaveComplete = null,
}) {
  const {
    calibrations,
    listLoading,
    listError,
    selectedCardId,
    selectCard,
    loadCalibrations,
    card,
    reading,
    error,
    busy,
    overrides,
    pickTarget,
    setPickTarget,
    pickCell,
    resetOverride,
    saveRaster,
    setSaveRaster,
    savePhoto,
    setSavePhoto,
    alsoUpdateLibrary,
    setAlsoUpdateLibrary,
    save,
    saving,
    feedback,
    readOnly,
    isCurrentTargetConnected,
    registeredMachine,
    machineLabel,
  } = cardRead;

  const effective = reading ? resolveEffectiveRecommendations(reading, overrides, card) : { raster: null, photo: null };
  const matrix = reading
    ? buildCardCellMatrix(reading.cells, {
        rows: card?.rows,
        columns: card?.columns,
        cardRecord: card,
      })
    : { colPowers: [], rows: [] };
  const overlays = reading
    ? buildCardHighlightOverlays(card?.card_layout || null, {
        rasterCellNumber: effective.raster?.cell_number ?? null,
        photoCellNumber: effective.photo?.cell_number ?? null,
      })
    : [];
  const confidence = reading ? formatConfidenceSummary(reading.quality) : null;
  const warnings = Array.isArray(reading?.warnings)
    ? reading.warnings.filter((w) => typeof w === "string" && w.trim())
    : [];
  const imageUrl = reading
    ? (reading.rectified_image_url || (reading.rectified_image_file ? previewResourcePath(reading.rectified_image_file) : ""))
    : "";
  const midtoneNote = typeof reading?.quality?.midtone_note === "string" ? reading.quality.midtone_note.trim() : "";

  const canSaveToMachine = Boolean(isCurrentTargetConnected && registeredMachine && !readOnly);
  const effectiveSaveRaster = Boolean(saveRaster && effective.raster);
  const effectiveSavePhoto = Boolean(savePhoto && effective.photo);
  const nothingChecked = !effectiveSaveRaster && !effectiveSavePhoto;

  const handleSave = async () => {
    const res = await save();
    if (res?.outcome?.anySaved) {
      onSaveComplete?.(res);
    }
  };

  return (
    <div className="m-mat-stack" data-testid="card-read-panel">
      {showHistoryPicker ? (
        <Group label="选择以前刻过的测试卡">
          {listLoading && calibrations.length === 0 ? (
            <CardBlock>
              <Spinner inline label="正在加载以前的测试卡…" />
            </CardBlock>
          ) : listError && calibrations.length === 0 ? (
            <CardBlock>
              <Warn
                tone="error"
                action={
                  <Button variant="sec" size="sm" onClick={() => void loadCalibrations()}>
                    重试
                  </Button>
                }
              >
                读取测试卡列表失败：{listError}
              </Warn>
            </CardBlock>
          ) : calibrations.length === 0 ? (
            <CardBlock>
              <p className="m-mat-inline-note">还没有以前刻过的综合测试卡记录。</p>
            </CardBlock>
          ) : (
            <>
              {calibrations.map((item) => (
                <Row
                  key={item.calibration_id}
                  title={formatTestCardOptionLabel(item)}
                  subtitle={item.has_card_reading ? "已读过卡" : "还没拍照读卡"}
                  selected={item.calibration_id === selectedCardId}
                  onClick={() => selectCard(item.calibration_id)}
                  data-testid="history-card-item"
                />
              ))}
              <CardBlock>
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<RefreshCw aria-hidden="true" />}
                  disabled={listLoading || busy || saving}
                  onClick={() => void loadCalibrations()}
                >
                  刷新列表
                </Button>
              </CardBlock>
            </>
          )}
        </Group>
      ) : null}

      {busy ? (
        <CardBlock>
          <Spinner label="正在识别四角标记并量出每格深浅…" />
        </CardBlock>
      ) : null}

      {error ? (
        <Warn tone="error" title={error.title} data-testid="card-read-error">
          {error.reason}。建议：{error.advice}
        </Warn>
      ) : null}

      {reading ? (
        <>
          <CardRectifiedPreview imageUrl={imageUrl} overlays={overlays} />

          <Group label="拍照量出的推荐">
            {confidence ? (
              <CardBlock className="m-mat-inline-actions">
                <Pill
                  tone={confidence.level === "high" ? "ok" : confidence.level === "low" ? "bad" : "warn"}
                >
                  {confidence.label}
                </Pill>
                <span className="m-mat-inline-note">{confidence.text}</span>
              </CardBlock>
            ) : null}

            {effective.raster ? (
              <Row
                title={`涂满推荐（#${effective.raster.cell_number}）`}
                subtitle={`${formatRecommendationLine(effective.raster)}${effective.raster.is_manual_override ? " · 已手动改选" : ""}`}
                trailing={
                  effective.raster.is_manual_override ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      icon={<RotateCcw aria-hidden="true" />}
                      onClick={() => resetOverride("raster")}
                    >
                      恢复
                    </Button>
                  ) : null
                }
                data-testid="card-rec-raster"
              />
            ) : null}

            {effective.photo ? (
              <Row
                title={`照片推荐（#${effective.photo.cell_number}）`}
                subtitle={`${formatRecommendationLine(effective.photo, { includeMidtone: true })}${midtoneNote ? ` · ${midtoneNote}` : ""}`}
                trailing={
                  effective.photo.is_manual_override ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      icon={<RotateCcw aria-hidden="true" />}
                      onClick={() => resetOverride("photo")}
                    >
                      恢复
                    </Button>
                  ) : null
                }
                data-testid="card-rec-photo"
              />
            ) : null}
          </Group>

          {effective.raster?.unmet_notice ? (
            <Warn tone="warn">{effective.raster.unmet_notice}</Warn>
          ) : null}
          {effective.photo?.unmet_notice ? (
            <Warn tone="warn">{effective.photo.unmet_notice}</Warn>
          ) : null}
          {warnings.length > 0 ? (
            <Warn tone="warn" title="拍照质量提示">
              {warnings.join("；")}
            </Warn>
          ) : null}

          {matrix.rows.length > 0 ? (
            <Group>
              <Disclosure title="看每一格的深浅并手动改选" summary={`${reading.cells?.length || 0} 格`}>
                <div className="m-mat-stack">
                  <Segmented
                    size="sm"
                    label="点选格子改作哪项推荐"
                    value={pickTarget}
                    onChange={setPickTarget}
                    options={[
                      { value: "raster", label: "改作涂满推荐" },
                      { value: "photo", label: "改作照片推荐" },
                    ]}
                  />
                  <div className="m-card-table-wrap">
                    <table className="m-card-table">
                      <thead>
                        <tr>
                          <th scope="col">速度\功率</th>
                          {matrix.colPowers.map((col, idx) => (
                            <th key={idx} scope="col" className="m-num">
                              {col.percent}%
                            </th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {matrix.rows.map((row) => (
                          <tr key={row.rowIndex}>
                            <th scope="row" className="m-num">{row.speed}</th>
                            {row.cells.map((c) => {
                              const isR = effective.raster?.cell_number === c.cell_number;
                              const isP = effective.photo?.cell_number === c.cell_number;
                              const cls = isR && isP
                                ? " is-both"
                                : isR
                                  ? " is-raster"
                                  : isP
                                    ? " is-photo"
                                    : "";
                              return (
                                <td key={c.cell_number}>
                                  <button
                                    type="button"
                                    className={`m-card-table-btn m-num${cls}`}
                                    aria-pressed={(pickTarget === "raster" && isR) || (pickTarget === "photo" && isP)}
                                    onClick={() => pickCell(c.cell_number)}
                                    data-testid="card-table-cell"
                                    data-cell-number={c.cell_number}
                                  >
                                    <span>{c.darkness.toFixed(2)}</span>
                                    {isR || isP ? (
                                      <span>{isR && isP ? "刻/照" : isR ? "刻" : "照"}</span>
                                    ) : null}
                                  </button>
                                </td>
                              );
                            })}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                </div>
              </Disclosure>
            </Group>
          ) : null}

          <Group label="保存读卡结果">
            <CardBlock className="m-mat-stack">
              {readOnly ? (
                <Warn tone="info" data-testid="card-read-readonly">
                  当前是只读连接，请去电脑上保存。
                </Warn>
              ) : !canSaveToMachine ? (
                <Warn
                  tone="warn"
                  action={
                    onOpenConnection ? (
                      <Button variant="sec" size="sm" icon={<Link2 aria-hidden="true" />} onClick={onOpenConnection}>
                        连接设备
                      </Button>
                    ) : null
                  }
                >
                  {isCurrentTargetConnected
                    ? "请先在连接设备面板完成一次握手，把这台机器记入名册后再保存。"
                    : "连上这台机器后才能保存读卡结果。"}
                </Warn>
              ) : (
                <>
                  <Check
                    checked={effectiveSaveRaster}
                    disabled={saving || !effective.raster}
                    onChange={setSaveRaster}
                    label="保存涂满参数"
                    description={effective.raster ? formatRecommendationLine(effective.raster) : "没有涂满推荐"}
                    data-testid="card-save-raster-check"
                  />
                  <Check
                    checked={effectiveSavePhoto}
                    disabled={saving || !effective.photo}
                    onChange={setSavePhoto}
                    label="保存照片参数（含灰阶中间调）"
                    description={effective.photo ? formatRecommendationLine(effective.photo, { includeMidtone: true }) : "没有照片推荐"}
                    data-testid="card-save-photo-check"
                  />
                  <Check
                    checked={Boolean(alsoUpdateLibrary && effectiveSaveRaster)}
                    disabled={saving || !effectiveSaveRaster}
                    onChange={setAlsoUpdateLibrary}
                    label="涂满参数同时更新通用推荐"
                    description="照片参数永远只存给这台机器"
                    data-testid="card-save-library-check"
                  />
                  {hideInlineSaveButton ? (
                    <p className="m-mat-inline-note" data-testid="card-read-target-note">
                      保存目标：「{registeredMachine?.display_name || machineLabel || "这台机器"}」
                      {nothingChecked
                        ? (!effective.raster && !effective.photo
                          ? " · 请先在深浅表点选一格作为推荐"
                          : " · 请至少勾选一项要保存的参数")
                        : " · 确认勾选后点底部蓝色按钮保存"}
                    </p>
                  ) : (
                    <>
                      <Button
                        variant="pri"
                        busy={saving}
                        disabled={nothingChecked}
                        onClick={() => void handleSave()}
                        data-testid="card-read-save-btn"
                      >
                        保存到「{registeredMachine?.display_name || machineLabel || "这台机器"}」
                      </Button>
                      {nothingChecked ? (
                        <p className="m-mat-inline-note">
                          {!effective.raster && !effective.photo
                            ? "请先在下方深浅表点选一格作为推荐"
                            : "请至少勾选一项要保存的参数"}
                        </p>
                      ) : null}
                    </>
                  )}
                </>
              )}

              {feedback ? (
                <Warn tone={feedback.tone === "bad" ? "error" : feedback.tone === "warn" ? "warn" : "info"}>
                  {feedback.text}
                </Warn>
              ) : null}
            </CardBlock>
          </Group>
        </>
      ) : null}
    </div>
  );
}

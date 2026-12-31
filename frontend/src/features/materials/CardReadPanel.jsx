import React, { useEffect, useRef, useState } from "react";
import { Link2, RefreshCw, RotateCcw, Upload } from "lucide-react";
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
  Picker,
  Pill,
  Row,
  Segmented,
  Spinner,
  Warn,
} from "../../ui/index.js";

/** 摆正后的测试卡照片与推荐格高亮框（鉴权取图方式与画板一致）。 */
export function CardRectifiedPreview({ imageUrl, overlays = [] }) {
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
    <div className="m-mat-stack">
      <div className="m-card-rect-wrap" data-testid="card-read-rectified">
        {src ? (
          <img
            src={src}
            alt="摆正后的综合测试卡照片"
            className="m-card-rect-img"
            data-testid="card-read-rectified-img"
          />
        ) : (
          <CardBlock>
            <Spinner label="正在加载摆正后的照片…" />
          </CardBlock>
        )}
        {src && overlays.length > 0 ? (
          <div className="m-card-rect-overlays" aria-hidden="true">
            {overlays.map((box) => (
              <div
                key={`${box.kind}-${box.cellNumber}`}
                data-kind={box.kind}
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
      {overlays.length === 0 ? (
        <p className="m-mat-inline-note" data-testid="card-read-no-layout-note">
          当前无卡片坐标，已在下方表格高亮推荐格。
        </p>
      ) : null}
    </div>
  );
}

/** 历史测试卡选择、刷新与选照片控制区（受控视图，供 CardReadPanel 与单测共用）。 */
export function CardReadHistoryControls({
  calibrations = [],
  listLoading = false,
  listLoaded = false,
  listError = "",
  selectedCardId = "",
  readingBusy = false,
  savingBusy = false,
  hasResultOrError = false,
  touchCamera = false,
  onSelectCard = null,
  onRefreshList = null,
  onPhotoSelected = null,
  onStartNewCard = null,
}) {
  const controlsLocked = Boolean(readingBusy || savingBusy);
  const pickerAnchor = useRef(null);
  const [pickerOpen, setPickerOpen] = useState(false);

  if (listLoading && !listLoaded && calibrations.length === 0) {
    return (
      <Group label="选择以前刻过的测试卡">
        <CardBlock data-testid="card-read-list-loading">
          <Spinner inline label="正在加载以前的综合测试卡…" />
        </CardBlock>
      </Group>
    );
  }

  if (listError && calibrations.length === 0) {
    return (
      <Warn
        tone="error"
        data-testid="card-read-list-error"
        action={(
          <Button
            size="sm"
            variant="sec"
            icon={<RefreshCw aria-hidden="true" />}
            busy={listLoading}
            onClick={() => onRefreshList?.()}
            data-testid="card-read-list-retry"
          >
            重试
          </Button>
        )}
      >
        读取测试卡列表失败：{listError}
      </Warn>
    );
  }

  if (calibrations.length === 0) {
    return (
      <Group label="选择以前刻过的测试卡">
        <Row
          data-testid="card-read-empty"
          title="还没有以前刻过的综合测试卡"
          subtitle="先试刻一张综合测试卡，刻完后再回来拍一张照片"
          value={onStartNewCard ? "去试刻一张" : null}
          chevron={Boolean(onStartNewCard)}
          onClick={onStartNewCard || undefined}
        />
      </Group>
    );
  }

  const selectedCard = calibrations.find((item) => item.calibration_id === selectedCardId) || calibrations[0];
  const selectedLabel = selectedCard
    ? `${formatTestCardOptionLabel(selectedCard)}${selectedCard.has_card_reading ? " · 已读过" : ""}`
    : "请选择";

  return (
    <Group label="选择以前刻过的测试卡">
      <Row
        ref={pickerAnchor}
        title="选择测试卡"
        subtitle={selectedLabel}
        chevron
        disabled={controlsLocked}
        onClick={() => setPickerOpen(true)}
        data-testid="card-read-select"
      />
      <Picker
        open={pickerOpen}
        anchorRef={pickerAnchor}
        title="选择要读的测试卡"
        value={selectedCardId}
        options={calibrations.map((item) => ({
          value: item.calibration_id,
          label: `${formatTestCardOptionLabel(item)}${item.has_card_reading ? "（已读过）" : ""}`,
        }))}
        onSelect={(val) => onSelectCard?.(val)}
        onClose={() => setPickerOpen(false)}
      />
      <CardBlock className="m-mat-stack">
        <div className="m-mat-inline-actions">
          <label
            data-testid="card-read-pick-btn"
            className={`m-btn m-btn-sm ${hasResultOrError ? "m-btn-sec" : "m-btn-pri"} m-card-upload-btn${controlsLocked || !selectedCardId ? " is-disabled" : ""}`}
          >
            <span className="m-btn-label">
              {readingBusy ? <RefreshCw className="m-spinner-ic" aria-hidden="true" /> : <Upload aria-hidden="true" />}
              <span>{readingBusy ? "正在读卡…" : hasResultOrError ? "重选照片" : "选照片"}</span>
            </span>
            <input
              type="file"
              accept="image/jpeg,image/png"
              capture={touchCamera ? "environment" : undefined}
              disabled={controlsLocked || !selectedCardId}
              onChange={(e) => onPhotoSelected?.(e)}
              className="m-mat-hidden-file"
              data-testid="card-read-file"
            />
          </label>
          <Button
            variant="sec"
            size="sm"
            icon={<RefreshCw aria-hidden="true" />}
            disabled={listLoading || controlsLocked}
            title="刷新综合测试卡列表"
            aria-label="刷新综合测试卡列表"
            onClick={() => onRefreshList?.()}
            data-testid="card-read-refresh"
          >
            刷新
          </Button>
        </div>
        <p className="m-mat-inline-note" data-testid="card-read-tip">
          拍摄小贴士：正上方拍、整张卡进画面、四周露出底板、避开反光。
        </p>
        {listError ? (
          <Warn tone="error">刷新测试卡列表失败：{listError}</Warn>
        ) : null}
      </CardBlock>
    </Group>
  );
}

/**
 * 唯一的拍照读卡结果与历史卡面板（用于 TestBurnSheet 第 3 步与“读以前刻过的卡”）：
 * 完整保留选历史卡、摆正图限宽与推荐/保存同落首屏、涂满/照片推荐、灰阶中间调、
 * 置信度与质量提醒、5×5 深浅表手选、存哪台机器、同时更新通用推荐、错误指引与重选照片；
 * 本组件只读卡与保存参数，绝不直接生成或发送出光。
 */
export function CardReadPanel({
  cardRead,
  showHistoryPicker = false,
  hideInlineSaveButton = false,
  onPhotoSelected = null,
  onStartNewCard = null,
  onOpenConnection = null,
  onSaveComplete = null,
}) {
  const {
    calibrations = [],
    listLoading = false,
    listLoaded = false,
    listError = "",
    selectedCardId = "",
    selectCard,
    loadCalibrations,
    card = null,
    reading = null,
    error = null,
    busy = false,
    readPhoto,
    overrides = {},
    pickTarget = "raster",
    setPickTarget,
    pickCell,
    resetOverride,
    saveRaster = true,
    setSaveRaster,
    savePhoto = true,
    setSavePhoto,
    alsoUpdateLibrary = false,
    setAlsoUpdateLibrary,
    save,
    saving = false,
    feedback = null,
    readOnly = false,
    touchCamera = false,
    isCurrentTargetConnected = false,
    registeredMachine = null,
    machineLabel = "",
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
  const targetMachineName = registeredMachine?.display_name || machineLabel || "这台机器";

  const handleFileChange = async (event) => {
    if (onPhotoSelected) {
      await onPhotoSelected(event);
      return;
    }
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    await readPhoto?.(file);
  };

  const handleSave = async () => {
    const res = await save?.();
    if (res?.outcome?.anySaved) {
      onSaveComplete?.(res);
    }
  };

  return (
    <div className="m-mat-stack" data-testid="card-read-panel">
      {showHistoryPicker ? (
        <CardReadHistoryControls
          calibrations={calibrations}
          listLoading={listLoading}
          listLoaded={listLoaded}
          listError={listError}
          selectedCardId={selectedCardId}
          readingBusy={busy}
          savingBusy={saving}
          hasResultOrError={Boolean(reading || error)}
          touchCamera={touchCamera}
          onSelectCard={(id) => selectCard?.(id)}
          onRefreshList={() => void loadCalibrations?.()}
          onPhotoSelected={handleFileChange}
          onStartNewCard={onStartNewCard}
        />
      ) : null}

      {busy ? (
        <CardBlock data-testid="card-read-loading">
          <Spinner label="正在识别四角标记并量出每格深浅…" />
        </CardBlock>
      ) : null}

      {error ? (
        <Warn tone="error" title={error.title} data-testid="card-read-error">
          {error.reason}。重拍建议：{error.advice}
        </Warn>
      ) : null}

      {reading ? (
        <>
          <div className="m-card-read-top">
            <div className="m-card-read-media">
              <CardRectifiedPreview imageUrl={imageUrl} overlays={overlays} />
            </div>

            <div className="m-card-read-side m-mat-stack">
              <Group label="拍照量出的推荐" data-testid="card-read-recs">
                {confidence ? (
                  <CardBlock className="m-mat-inline-actions" data-testid="card-read-quality">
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
                    title={`涂满推荐（#${effective.raster.cell_number}）${effective.raster.is_manual_override ? " · 已手动改选" : ""}`}
                    subtitle={(
                      <>
                        <span className="m-num" data-testid="card-rec-raster-line">
                          {formatRecommendationLine(effective.raster)}
                        </span>
                        {effective.raster.unmet_notice ? (
                          <>
                            <br />
                            <span className="m-card-unmet" data-testid="card-rec-raster-unmet" role="note">
                              {effective.raster.unmet_notice}
                            </span>
                          </>
                        ) : null}
                      </>
                    )}
                    trailing={
                      effective.raster.is_manual_override && resetOverride ? (
                        <Button
                          variant="ghost"
                          size="sm"
                          icon={<RotateCcw aria-hidden="true" />}
                          onClick={() => resetOverride("raster")}
                        >
                          恢复推荐
                        </Button>
                      ) : null
                    }
                    data-testid="card-rec-raster"
                  />
                ) : null}

                {effective.photo ? (
                  <Row
                    title={`照片推荐（#${effective.photo.cell_number}）${effective.photo.is_manual_override ? " · 已手动改选" : ""}`}
                    subtitle={(
                      <>
                        <span className="m-num" data-testid="card-rec-photo-line">
                          {formatRecommendationLine(effective.photo, { includeMidtone: true })}
                        </span>
                        {midtoneNote ? (
                          <>
                            <br />
                            <span>{midtoneNote}</span>
                          </>
                        ) : null}
                        {effective.photo.unmet_notice ? (
                          <>
                            <br />
                            <span className="m-card-unmet" data-testid="card-rec-photo-unmet" role="note">
                              {effective.photo.unmet_notice}
                            </span>
                          </>
                        ) : null}
                      </>
                    )}
                    trailing={
                      effective.photo.is_manual_override && resetOverride ? (
                        <Button
                          variant="ghost"
                          size="sm"
                          icon={<RotateCcw aria-hidden="true" />}
                          onClick={() => resetOverride("photo")}
                        >
                          恢复推荐
                        </Button>
                      ) : null
                    }
                    data-testid="card-rec-photo"
                  />
                ) : null}
              </Group>

              <Group label="保存读卡结果" data-testid="card-read-save">
                <CardBlock className="m-mat-stack">
                  {readOnly ? (
                    <Warn tone="info" data-testid="card-read-readonly">
                      当前是只读连接，请去电脑上保存。
                    </Warn>
                  ) : !canSaveToMachine ? (
                    <Warn
                      tone="warn"
                      data-testid="card-read-need-machine"
                      action={
                        onOpenConnection ? (
                          <Button
                            variant="sec"
                            size="sm"
                            icon={<Link2 aria-hidden="true" />}
                            onClick={onOpenConnection}
                            data-testid="card-read-connect"
                          >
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
                        onChange={(checked) => setSaveRaster?.(checked)}
                        label="保存涂满参数"
                        description={effective.raster ? formatRecommendationLine(effective.raster) : "没有涂满推荐"}
                        data-testid="card-save-raster-check"
                      />
                      <Check
                        checked={effectiveSavePhoto}
                        disabled={saving || !effective.photo}
                        onChange={(checked) => setSavePhoto?.(checked)}
                        label="保存照片参数（含灰阶中间调）"
                        description={effective.photo ? formatRecommendationLine(effective.photo, { includeMidtone: true }) : "没有照片推荐"}
                        data-testid="card-save-photo-check"
                      />
                      <Check
                        checked={Boolean(alsoUpdateLibrary && effectiveSaveRaster)}
                        disabled={saving || !effectiveSaveRaster}
                        onChange={(checked) => setAlsoUpdateLibrary?.(checked)}
                        label="涂满参数同时更新通用推荐"
                        description="照片参数永远只存给这台机器"
                        data-testid="card-save-library-check"
                      />
                      {hideInlineSaveButton ? (
                        <p className="m-mat-inline-note" data-testid="card-read-target-note">
                          保存目标：「{targetMachineName}」
                          {nothingChecked
                            ? (!effective.raster && !effective.photo
                              ? " · 请先在下方深浅表点选一格作为推荐"
                              : " · 请至少勾选一项要保存的参数")
                            : " · 核对后点底部蓝色按钮保存"}
                        </p>
                      ) : (
                        <>
                          <div className="m-card-read-save-bar">
                            <Button
                              variant="pri"
                              busy={saving}
                              disabled={nothingChecked}
                              onClick={() => void handleSave()}
                              data-testid="card-read-save-btn"
                            >
                              {saving ? "保存中…" : `保存到「${targetMachineName}」`}
                            </Button>
                          </div>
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
                    <Warn
                      data-testid="card-read-save-feedback"
                      tone={feedback.tone === "bad" ? "error" : feedback.tone === "warn" ? "warn" : "info"}
                    >
                      {feedback.text}
                    </Warn>
                  ) : null}
                </CardBlock>
              </Group>
            </div>
          </div>

          {warnings.length > 0 ? (
            <Warn tone="warn" title="注意事项" data-testid="card-read-warnings">
              {warnings.length === 1 ? (
                warnings[0]
              ) : (
                <ul className="m-card-warn-list">
                  {warnings.map((msg, idx) => (
                    <li key={idx}>{msg}</li>
                  ))}
                </ul>
              )}
            </Warn>
          ) : null}

          {matrix.rows.length > 0 ? (
            <Group data-testid="card-read-grid">
              <Disclosure
                defaultOpen={!effective.raster && !effective.photo}
                title="看每一格的深浅并手动改选"
                summary={`${reading.cells?.length || 0} 格`}
              >
                <div className="m-mat-stack">
                  <Segmented
                    size="sm"
                    label="点选格子改作哪项推荐"
                    value={pickTarget}
                    onChange={(val) => setPickTarget?.(val)}
                    options={[
                      { value: "raster", label: "改作涂满推荐" },
                      { value: "photo", label: "改作照片推荐" },
                    ]}
                  />
                  <div className="m-card-table-wrap">
                    <table className="m-card-table">
                      <thead>
                        <tr>
                          <th scope="col">速度 \ 功率</th>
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
                              const tip = `#${c.cell_number} · 功率 ${c.power_percent}% · 速度 ${c.speed} mm/min · 深浅 ${c.darkness.toFixed(2)}${
                                c.uneven ? "（疑似烧焦或不均匀）" : ""
                              }`;
                              return (
                                <td key={c.cell_number}>
                                  <button
                                    type="button"
                                    className={`m-card-table-btn m-num${cls}`}
                                    aria-pressed={(pickTarget === "raster" && isR) || (pickTarget === "photo" && isP)}
                                    title={tip}
                                    onClick={() => pickCell?.(c.cell_number)}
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
        </>
      ) : null}
    </div>
  );
}

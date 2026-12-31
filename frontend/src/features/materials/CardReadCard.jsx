import React, { useEffect, useRef, useState } from "react";
import { Link2, RefreshCw, RotateCcw, Upload } from "lucide-react";
import { fetchPreviewBlobUrl, previewResourcePath } from "../../api/client.js";
import { isRemoteMode, readAuthToken, resolveApiUrl } from "../../shared/api/authSession.js";
import {
  Button,
  CardBlock,
  Check,
  Group,
  Picker,
  Pill,
  Row,
  Segmented,
  Spinner,
  Warn,
} from "../../ui/index.js";
import {
  buildCardCellMatrix,
  buildCardHighlightOverlays,
  formatConfidenceSummary,
  formatRecommendationLine,
  formatTestCardOptionLabel,
  resolveEffectiveRecommendations,
} from "./cardRead.js";
import { useCardReading } from "./useCardReading.js";
import "./materials.css";

/** 摆正后的卡片图与推荐格描框（鉴权取图方式与画板 PreviewImage 一致）。 */
export function RectifiedCardImage({ imageUrl, overlays = [] }) {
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

  return (
    <div className="m-mat-stack">
      <div className="m-card-rect-wrap" id="ai-card-read-stage">
        {src ? (
          <img
            src={src}
            alt="摆正后的综合测试卡照片"
            className="m-card-rect-img"
            id="ai-card-read-rectified-img"
          />
        ) : (
          <CardBlock>
            <Spinner label="正在加载摆正图…" />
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
        <p className="m-advanced-note">当前无卡片坐标，已在下方表格高亮推荐格。</p>
      ) : null}
    </div>
  );
}

/** 选卡与上传控制区（受控视图，供 CardReadCard 与单元测试共用）。 */
export function CardReadControlsView({
  calibrations = [],
  listLoading = false,
  listLoaded = false,
  listError = "",
  selectedCardId = "",
  readingBusy = false,
  savingBusy = false,
  hasResultOrError = false,
  touchCamera = false,
  onSelectCardChange = null,
  onRefreshList = null,
  onPhotoSelected = null,
  onOpenTestCard = null,
}) {
  const controlsLocked = Boolean(readingBusy || savingBusy);
  const pickerAnchor = useRef(null);
  const [pickerOpen, setPickerOpen] = useState(false);

  if (listLoading && !listLoaded && calibrations.length === 0) {
    return (
      <CardBlock id="ai-card-read-list-loading">
        <Spinner inline label="正在加载最近的综合测试卡…" />
      </CardBlock>
    );
  }

  if (listError && calibrations.length === 0) {
    return (
      <Warn
        tone="error"
        id="ai-card-read-list-error"
        action={(
          <Button
            size="sm"
            variant="sec"
            id="ai-card-read-list-retry"
            icon={<RefreshCw aria-hidden="true" />}
            busy={listLoading}
            onClick={() => onRefreshList?.()}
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
      <Row
        id="ai-card-read-empty"
        title="先烧一张综合测试卡"
        subtitle="烧好后再回来拍一张照片"
        value={onOpenTestCard ? "去综合测试卡" : null}
        chevron={Boolean(onOpenTestCard)}
        onClick={onOpenTestCard || undefined}
      />
    );
  }

  const selectedCard = calibrations.find((item) => item.calibration_id === selectedCardId) || calibrations[0];
  const selectedLabel = selectedCard ? formatTestCardOptionLabel(selectedCard) : "请选择";

  return (
    <>
      <Row
        ref={pickerAnchor}
        id="ai-card-read-select"
        title="选择测试卡"
        subtitle={selectedLabel}
        chevron
        disabled={controlsLocked}
        onClick={() => setPickerOpen(true)}
      />
      <Picker
        open={pickerOpen}
        anchorRef={pickerAnchor}
        title="选择要读的测试卡"
        value={selectedCardId}
        options={calibrations.map((card) => ({
          value: card.calibration_id,
          label: formatTestCardOptionLabel(card),
        }))}
        onSelect={(val) => onSelectCardChange?.({ target: { value: val } })}
        onClose={() => setPickerOpen(false)}
      />
      <CardBlock className="m-advanced-stack">
        <div className="m-advanced-actions">
          <label
            id="ai-card-read-pick-btn"
            className={`m-btn ${hasResultOrError ? "m-btn-sec" : "m-btn-pri"} m-advanced-upload-btn${controlsLocked ? " is-disabled" : ""}`}
          >
            <span className="m-btn-label">
              {readingBusy ? <RefreshCw className="m-spinner-ic" aria-hidden="true" /> : <Upload aria-hidden="true" />}
              <span>{readingBusy ? "正在读卡…" : hasResultOrError ? "重选照片" : "选照片"}</span>
            </span>
            <input
              id="ai-card-read-file"
              type="file"
              accept="image/jpeg,image/png"
              capture={touchCamera ? "environment" : undefined}
              disabled={controlsLocked}
              onChange={(e) => onPhotoSelected?.(e)}
              className="m-mat-hidden-file"
            />
          </label>
          <Button
            variant="sec"
            id="ai-card-read-refresh"
            icon={<RefreshCw aria-hidden="true" />}
            disabled={listLoading || controlsLocked}
            title="刷新综合测试卡列表"
            aria-label="刷新综合测试卡列表"
            onClick={() => onRefreshList?.()}
          >
            刷新
          </Button>
        </div>
        <p className="m-advanced-note" id="ai-card-read-tip">
          拍摄小贴士：正上方拍、整张卡进画面、四周露出底板、避开反光。
        </p>
        {listError ? (
          <Warn tone="error">刷新测试卡列表失败：{listError}</Warn>
        ) : null}
      </CardBlock>
    </>
  );
}

/** 读卡结果展示与确认保存区（受控纯视图，供 CardReadCard 与单元测试共用）。 */
export function CardReadResultView({
  reading,
  cardRecord = null,
  overrides = {},
  pickTarget = "raster",
  onPickTargetChange = null,
  onSelectCell = null,
  onResetOverride = null,
  readOnly = false,
  isConnected = false,
  registeredMachine = null,
  machineDisplayName = "",
  saveRaster = true,
  savePhoto = true,
  alsoUpdateLibrary = false,
  onSaveRasterChange = null,
  onSavePhotoChange = null,
  onAlsoUpdateLibraryChange = null,
  saving = false,
  saveFeedback = null,
  onSave = null,
  onOpenConnection = null,
}) {
  if (!reading) return null;

  const effective = resolveEffectiveRecommendations(reading, overrides, cardRecord);
  const matrix = buildCardCellMatrix(reading.cells, {
    rows: cardRecord?.rows,
    columns: cardRecord?.columns,
    cardRecord,
  });
  const cardLayout = cardRecord?.card_layout || null;
  const overlays = buildCardHighlightOverlays(cardLayout, {
    rasterCellNumber: effective.raster?.cell_number ?? null,
    photoCellNumber: effective.photo?.cell_number ?? null,
  });
  const confidence = formatConfidenceSummary(reading.quality);
  const warnings = Array.isArray(reading.warnings)
    ? reading.warnings.filter((w) => typeof w === "string" && w.trim())
    : [];
  const imageUrl = reading.rectified_image_url
    || (reading.rectified_image_file ? previewResourcePath(reading.rectified_image_file) : "");
  const canSaveToMachine = Boolean(isConnected && registeredMachine && !readOnly);
  const effectiveSaveRaster = Boolean(saveRaster && effective.raster);
  const effectiveSavePhoto = Boolean(savePhoto && effective.photo);
  const nothingChecked = !effectiveSaveRaster && !effectiveSavePhoto;
  const midtoneNote = typeof reading.quality?.midtone_note === "string" ? reading.quality.midtone_note.trim() : "";

  return (
    <div className="m-advanced-stack" id="ai-card-read-result">
      <div className="m-card-read-top">
        <div className="m-card-read-media">
          <RectifiedCardImage imageUrl={imageUrl} overlays={overlays} />
        </div>

        <div className="m-card-read-side m-advanced-stack">
          <Group label="读卡推荐" id="ai-card-read-recs">
            <CardBlock className="m-advanced-actions" id="ai-card-read-quality">
              <Pill tone={confidence.level === "high" ? "ok" : confidence.level === "low" ? "bad" : "warn"}>
                {confidence.label}
              </Pill>
              <span className="m-advanced-note">{confidence.text}</span>
            </CardBlock>

            {effective.raster ? (
              <Row
                id="ai-card-read-rec-raster"
                title={`雕刻推荐 #${effective.raster.cell_number}${effective.raster.is_manual_override ? "（已手动改选）" : ""}`}
                subtitle={(
                  <>
                    <span className="m-num" id="ai-card-read-raster-line">
                      {formatRecommendationLine(effective.raster)}
                    </span>
                    {effective.raster.unmet_notice ? (
                      <>
                        <br />
                        <span className="m-advanced-alert" id="ai-card-read-raster-unmet" role="note">
                          {effective.raster.unmet_notice}
                        </span>
                      </>
                    ) : null}
                  </>
                )}
                trailing={effective.raster.is_manual_override && onResetOverride ? (
                  <Button
                    size="sm"
                    variant="sec"
                    icon={<RotateCcw aria-hidden="true" />}
                    onClick={() => onResetOverride("raster")}
                  >
                    恢复推荐
                  </Button>
                ) : null}
              />
            ) : null}

            {effective.photo ? (
              <Row
                id="ai-card-read-rec-photo"
                title={`照片推荐 #${effective.photo.cell_number}${effective.photo.is_manual_override ? "（已手动改选）" : ""}`}
                subtitle={(
                  <>
                    <span className="m-num" id="ai-card-read-photo-line">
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
                        <span className="m-advanced-alert" id="ai-card-read-photo-unmet" role="note">
                          {effective.photo.unmet_notice}
                        </span>
                      </>
                    ) : null}
                  </>
                )}
                trailing={effective.photo.is_manual_override && onResetOverride ? (
                  <Button
                    size="sm"
                    variant="sec"
                    icon={<RotateCcw aria-hidden="true" />}
                    onClick={() => onResetOverride("photo")}
                  >
                    恢复推荐
                  </Button>
                ) : null}
              />
            ) : null}
          </Group>

          <Group label="保存到机器" id="ai-card-read-save">
            <CardBlock className="m-advanced-stack">
              {readOnly ? (
                <Warn tone="info" id="ai-card-read-readonly">
                  当前是只读连接，请在电脑上保存。
                </Warn>
              ) : !canSaveToMachine ? (
                <Warn
                  tone="warn"
                  id="ai-card-read-need-machine"
                  action={(
                    <Button
                      size="sm"
                      variant="sec"
                      id="ai-card-read-connect"
                      icon={<Link2 aria-hidden="true" />}
                      onClick={() => onOpenConnection?.()}
                    >
                      连接设备
                    </Button>
                  )}
                >
                  {isConnected
                    ? "连上这台机器后才能保存（请先在连接设备面板测试连接，把机器记入名册）"
                    : "连上这台机器后才能保存"}
                </Warn>
              ) : (
                <>
                  <Check
                    id="ai-card-read-save-raster"
                    checked={effectiveSaveRaster}
                    disabled={saving || !effective.raster}
                    onChange={(checked) => onSaveRasterChange?.(checked)}
                    label="存雕刻参数"
                  />
                  <Check
                    id="ai-card-read-save-photo"
                    checked={effectiveSavePhoto}
                    disabled={saving || !effective.photo}
                    onChange={(checked) => onSavePhotoChange?.(checked)}
                    label="存照片参数"
                  />
                  <Check
                    id="ai-card-read-save-library"
                    checked={Boolean(alsoUpdateLibrary && effectiveSaveRaster)}
                    disabled={saving || !effectiveSaveRaster}
                    onChange={(checked) => onAlsoUpdateLibraryChange?.(checked)}
                    label="雕刻参数同时更新通用推荐"
                  />
                  <div className="m-card-read-save-bar">
                    <Button
                      variant="pri"
                      id="ai-card-read-save-btn"
                      busy={saving}
                      disabled={nothingChecked}
                      onClick={() => onSave?.()}
                    >
                      {saving ? "保存中…" : "保存到这台机器"}
                    </Button>
                    {machineDisplayName ? (
                      <span className="m-advanced-note">目标：{machineDisplayName}</span>
                    ) : null}
                  </div>
                  {nothingChecked ? (
                    <p className="m-advanced-note">
                      {!effective.raster && !effective.photo
                        ? "请先在下方深浅表点选一格作为推荐"
                        : "请至少勾选一项要保存的参数"}
                    </p>
                  ) : null}
                </>
              )}

              {saveFeedback ? (
                <Warn
                  id="ai-card-read-save-feedback"
                  tone={saveFeedback.tone === "bad" ? "error" : saveFeedback.tone === "warn" ? "warn" : "info"}
                >
                  {saveFeedback.text}
                </Warn>
              ) : null}
            </CardBlock>
          </Group>
        </div>
      </div>

      {warnings.length > 0 ? (
        <Warn tone="warn" title="注意事项" id="ai-card-read-warnings">
          <ul className="m-advanced-list-plain">
            {warnings.map((msg, idx) => (
              <li key={idx}>{msg}</li>
            ))}
          </ul>
        </Warn>
      ) : null}

      {matrix.rows.length > 0 ? (
        <Group label="每格深浅（点格子改选推荐）" id="ai-card-read-grid">
          <CardBlock className="m-advanced-stack">
            <Segmented
              size="sm"
              label="点选格子改作哪项推荐"
              value={pickTarget}
              onChange={(val) => onPickTargetChange?.(val)}
              options={[
                { value: "raster", label: <span id="ai-card-read-pick-raster">改作雕刻推荐</span> },
                { value: "photo", label: <span id="ai-card-read-pick-photo">改作照片推荐</span> },
              ]}
            />
            <div className="m-card-table-wrap">
              <table className="m-card-table">
                <thead>
                  <tr>
                    <th scope="col">速度 \ 功率</th>
                    {matrix.colPowers.map((col, i) => (
                      <th key={i} scope="col" className="m-num">
                        {col.percent}%
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {matrix.rows.map((row) => (
                    <tr key={row.rowIndex}>
                      <th scope="row" className="m-num">{row.speed}</th>
                      {row.cells.map((cell) => {
                        const isRaster = effective.raster?.cell_number === cell.cell_number;
                        const isPhoto = effective.photo?.cell_number === cell.cell_number;
                        const badge = isRaster && isPhoto ? "刻/照" : isRaster ? "刻" : isPhoto ? "照" : "";
                        const stateClass = isRaster && isPhoto
                          ? " is-both"
                          : isRaster
                            ? " is-raster"
                            : isPhoto
                              ? " is-photo"
                              : "";
                        const isActiveForTarget = (pickTarget === "raster" && isRaster)
                          || (pickTarget === "photo" && isPhoto);
                        const tip = `#${cell.cell_number} · 功率 ${cell.power_percent}% · 速度 ${cell.speed} mm/min · 深浅 ${cell.darkness.toFixed(2)}${
                          cell.uneven ? "（疑似烧焦或不均匀）" : ""
                        }`;
                        return (
                          <td key={cell.cell_number}>
                            <button
                              type="button"
                              className={`m-card-table-btn m-num${stateClass}`}
                              aria-pressed={isActiveForTarget}
                              title={tip}
                              onClick={() => onSelectCell?.(cell.cell_number)}
                            >
                              <span>{cell.darkness.toFixed(2)}</span>
                              {badge ? <span>{badge}</span> : null}
                            </button>
                          </td>
                        );
                      })}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </CardBlock>
        </Group>
      ) : null}
    </div>
  );
}

/**
 * AI 调机 · 拍照读卡（融合技术书 r108 第 3 步 / r111）：
 * 从服务端拉取最近综合测试卡列表（电脑生成、手机也能直接选到）→ 上传照片读卡 →
 * 查看摆正图、推荐参数与 5×5 深浅表（支持人工改选）→ 确认后按雕刻→照片顺序保存到这台机器。
 * 本卡片只读卡和保存参数，绝不直接生成刀路或向设备下发出光。
 */
export function CardReadCard({
  connectionStatus = null,
  onOpenConnection = null,
  onOpenTestCard = null,
  onLog = null,
}) {
  const cardRead = useCardReading({
    connectionStatus,
    onLog,
  });

  const handleSelectCardChange = (event) => {
    cardRead.selectCard(event.target.value);
  };

  const handlePhotoSelected = async (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    await cardRead.readPhoto(file);
  };

  const isEmptyListError = Boolean(cardRead.listError && cardRead.calibrations.length === 0);

  return (
    <div className="m-advanced-stack" id="ai-card-read">
      {isEmptyListError ? (
        <CardReadControlsView
          calibrations={cardRead.calibrations}
          listLoading={cardRead.listLoading}
          listLoaded={cardRead.listLoaded}
          listError={cardRead.listError}
          selectedCardId={cardRead.selectedCardId}
          readingBusy={cardRead.busy}
          savingBusy={cardRead.saving}
          hasResultOrError={Boolean(cardRead.reading || cardRead.error)}
          touchCamera={cardRead.touchCamera}
          onSelectCardChange={handleSelectCardChange}
          onRefreshList={() => void cardRead.loadCalibrations()}
          onPhotoSelected={handlePhotoSelected}
          onOpenTestCard={onOpenTestCard}
        />
      ) : (
        <Group>
          <CardReadControlsView
            calibrations={cardRead.calibrations}
            listLoading={cardRead.listLoading}
            listLoaded={cardRead.listLoaded}
            listError={cardRead.listError}
            selectedCardId={cardRead.selectedCardId}
            readingBusy={cardRead.busy}
            savingBusy={cardRead.saving}
            hasResultOrError={Boolean(cardRead.reading || cardRead.error)}
            touchCamera={cardRead.touchCamera}
            onSelectCardChange={handleSelectCardChange}
            onRefreshList={() => void cardRead.loadCalibrations()}
            onPhotoSelected={handlePhotoSelected}
            onOpenTestCard={onOpenTestCard}
          />

          {cardRead.busy ? (
            <CardBlock id="ai-card-read-loading">
              <Spinner inline label="正在读卡…" />
            </CardBlock>
          ) : null}
        </Group>
      )}

      {cardRead.error ? (
        <Warn tone="error" id="ai-card-read-error" title={cardRead.error.title}>
          {cardRead.error.reason}。重拍建议：{cardRead.error.advice}
        </Warn>
      ) : null}

      {cardRead.reading ? (
        <CardReadResultView
          reading={cardRead.reading}
          cardRecord={cardRead.card}
          overrides={cardRead.overrides}
          pickTarget={cardRead.pickTarget}
          onPickTargetChange={cardRead.setPickTarget}
          onSelectCell={(cellNumber) => cardRead.pickCell(cellNumber)}
          onResetOverride={cardRead.resetOverride}
          readOnly={cardRead.readOnly}
          isConnected={cardRead.isCurrentTargetConnected}
          registeredMachine={cardRead.registeredMachine}
          machineDisplayName={cardRead.registeredMachine?.display_name || cardRead.machineLabel}
          saveRaster={cardRead.saveRaster}
          savePhoto={cardRead.savePhoto}
          alsoUpdateLibrary={cardRead.alsoUpdateLibrary}
          onSaveRasterChange={cardRead.setSaveRaster}
          onSavePhotoChange={cardRead.setSavePhoto}
          onAlsoUpdateLibraryChange={cardRead.setAlsoUpdateLibrary}
          saving={cardRead.saving}
          saveFeedback={cardRead.feedback}
          onSave={() => void cardRead.save()}
          onOpenConnection={onOpenConnection}
        />
      ) : null}
    </div>
  );
}

export default CardReadCard;

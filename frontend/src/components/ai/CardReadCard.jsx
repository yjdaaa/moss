import React, { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Check, Grid, Link2, RefreshCw, RotateCcw, Save, Upload } from "lucide-react";
import {
  DEFAULT_READ_TIMEOUT_MS,
  fetchPreviewBlobUrl,
  getJson,
  postJson,
  previewResourcePath,
  uploadRawFile,
} from "../../api/client.js";
import { showConfirm } from "../../appDialog.js";
import {
  isReadOnlyReferenceClient,
  isRemoteMode,
  readAuthToken,
  resolveApiUrl,
} from "../../authSession.js";
import {
  CARD_CALIBRATIONS_LIST_URL,
  MAX_UPLOAD_PHOTO_BYTES,
  buildCardCellMatrix,
  buildCardHighlightOverlays,
  buildCardPhotoSavePayload,
  buildCardRasterSavePayload,
  formatCardReadError,
  formatConfidenceSummary,
  formatRecommendationLine,
  formatTestCardOptionLabel,
  isTouchCameraDevice,
  normalizeCalibrationSummaries,
  resolveEffectiveRecommendations,
  summarizeCardSaveOutcome,
} from "../../cardRead.js";
import {
  backendTargetMatchesLocal,
  connectionTargetKey,
  isHostSerialAvailable,
} from "../../deviceConnection.js";
import {
  findRegisteredMachine,
  linkCheckTarget,
  linkMachineName,
} from "../../linkCheck.js";
import { requestMaterialLabIntent } from "../../materialLabState.js";
import { notifyMaterialsUpdated } from "../../materialSelectState.js";
import { useDeviceConnection } from "../../useDeviceConnection.js";

/** 摆正后的卡片图与推荐格描框（鉴权取图方式与画板 PreviewImage 一致）。 */
function RectifiedCardImage({ imageUrl, overlays = [] }) {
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
    <div className="ai-card-read-visual">
      <div className="ai-card-read-stage" id="ai-card-read-stage">
        {src ? (
          <img
            src={src}
            alt="摆正后的综合测试卡照片"
            className="ai-card-read-img"
            id="ai-card-read-rectified-img"
          />
        ) : (
          <div className="ai-card-read-img-empty">正在加载摆正图…</div>
        )}
        {src && overlays.length > 0 ? (
          <div className="ai-card-read-overlays" aria-hidden="true">
            {overlays.map((box) => (
              <div
                key={`${box.kind}-${box.cellNumber}`}
                className={`ai-card-read-box ai-card-read-box--${box.kind}`}
                style={{
                  left: `${box.leftPct}%`,
                  top: `${box.topPct}%`,
                  width: `${box.widthPct}%`,
                  height: `${box.heightPct}%`,
                }}
              >
                <span className="ai-card-read-box-tag">{box.label}</span>
              </div>
            ))}
          </div>
        ) : null}
      </div>
      <div className="ai-card-read-legend">
        <span className="ai-card-read-legend-item">
          <i className="ai-card-read-swatch is-raster" aria-hidden="true" />
          <span>雕刻推荐</span>
        </span>
        <span className="ai-card-read-legend-item">
          <i className="ai-card-read-swatch is-photo" aria-hidden="true" />
          <span>照片推荐</span>
        </span>
        {overlays.length === 0 ? (
          <span className="wb-hint">（当前无卡片坐标，已在右侧表格高亮推荐格）</span>
        ) : null}
      </div>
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
  onGoMaterialLab = null,
  onPhotoSelected = null,
}) {
  const controlsLocked = Boolean(readingBusy || savingBusy);
  if (listLoading && !listLoaded && calibrations.length === 0) {
    return (
      <div className="voice-hint" id="ai-card-read-list-loading" role="status">
        正在加载最近的综合测试卡…
      </div>
    );
  }

  if (listError && calibrations.length === 0) {
    return (
      <div className="ai-card-read-empty" id="ai-card-read-list-error" role="alert">
        <span>读取测试卡列表失败：{listError}</span>
        <button
          type="button"
          id="ai-card-read-list-retry"
          className="btn btn-ghost"
          onClick={() => onRefreshList?.()}
          disabled={listLoading}
        >
          <RefreshCw size={13} className={`wb-icon${listLoading ? " spin" : ""}`} aria-hidden="true" />
          <span>重试</span>
        </button>
      </div>
    );
  }

  if (calibrations.length === 0) {
    return (
      <div className="ai-card-read-empty" id="ai-card-read-empty">
        <span>先烧一张综合测试卡，烧好后再回来拍照读卡。</span>
        <button
          type="button"
          id="ai-card-read-go-lab"
          className="btn btn-ghost"
          onClick={() => onGoMaterialLab?.()}
        >
          <Grid size={13} className="wb-icon" aria-hidden="true" />
          <span>去材料实验室生成并烧制</span>
        </button>
      </div>
    );
  }

  return (
    <div className="ai-card-read-controls">
      <div className="ai-card-read-toolbar">
        <div className="ai-card-read-select-field">
          <label className="lab-label-3" htmlFor="ai-card-read-select">选择要读的测试卡</label>
          <select
            id="ai-card-read-select"
            className="select-input ai-card-read-select"
            value={selectedCardId}
            onChange={(e) => onSelectCardChange?.(e)}
            disabled={controlsLocked}
            aria-label="选择要读的测试卡"
          >
            {calibrations.map((card) => (
              <option key={card.calibration_id} value={card.calibration_id}>
                {formatTestCardOptionLabel(card)}
              </option>
            ))}
          </select>
        </div>
        <button
          type="button"
          id="ai-card-read-refresh"
          className="btn btn-ghost"
          onClick={() => onRefreshList?.()}
          disabled={listLoading || controlsLocked}
          title="刷新综合测试卡列表"
          aria-label="刷新综合测试卡列表"
        >
          <RefreshCw size={13} className={`wb-icon${listLoading ? " spin" : ""}`} aria-hidden="true" />
          <span>刷新</span>
        </button>
        <label
          id="ai-card-read-pick-btn"
          className={`btn btn-primary ai-card-read-upload-btn${controlsLocked ? " is-disabled" : ""}`}
        >
          {readingBusy ? (
            <RefreshCw size={13} className="wb-icon spin" aria-hidden="true" />
          ) : (
            <Upload size={13} className="wb-icon" aria-hidden="true" />
          )}
          <span>{readingBusy ? "正在读卡…" : hasResultOrError ? "重选照片" : "选照片"}</span>
          <input
            id="ai-card-read-file"
            type="file"
            accept="image/jpeg,image/png"
            capture={touchCamera ? "environment" : undefined}
            disabled={controlsLocked}
            onChange={(e) => onPhotoSelected?.(e)}
            className="sr-only-file"
          />
        </label>
      </div>
      <div className="wb-hint" id="ai-card-read-tip">
        拍摄小贴士：正上方拍、整张卡进画面、四周露出底板、避开反光。
      </div>
      {listError ? (
        <div className="voice-hint voice-hint--bad" role="alert">
          刷新测试卡列表失败：{listError}
        </div>
      ) : null}
    </div>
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
    <div className="ai-card-read-result" id="ai-card-read-result">
      <RectifiedCardImage imageUrl={imageUrl} overlays={overlays} />

      <div className="ai-card-read-detail">
        <div className="ai-card-read-recs" id="ai-card-read-recs">
          {effective.raster ? (
            <div className="ai-card-read-rec ai-card-read-rec--raster" id="ai-card-read-rec-raster">
              <div className="ai-card-read-rec-head">
                <span className="ai-card-read-rec-title">
                  <i className="ai-card-read-swatch is-raster" aria-hidden="true" />
                  <strong>雕刻推荐</strong>
                  <span className="ob-pill ob-pill--info mono">#{effective.raster.cell_number}</span>
                  {effective.raster.is_manual_override ? (
                    <span className="wb-hint">已手动改选</span>
                  ) : null}
                </span>
                {effective.raster.is_manual_override && onResetOverride ? (
                  <button
                    type="button"
                    className="btn btn-ghost ai-card-read-mini-btn"
                    onClick={() => onResetOverride("raster")}
                  >
                    <RotateCcw size={12} aria-hidden="true" />
                    <span>恢复推荐</span>
                  </button>
                ) : null}
              </div>
              <div className="ai-card-read-rec-line mono" id="ai-card-read-raster-line">
                {formatRecommendationLine(effective.raster)}
              </div>
              {effective.raster.unmet_notice ? (
                <div className="ai-card-read-unmet" id="ai-card-read-raster-unmet" role="note">
                  {effective.raster.unmet_notice}
                </div>
              ) : null}
            </div>
          ) : null}

          {effective.photo ? (
            <div className="ai-card-read-rec ai-card-read-rec--photo" id="ai-card-read-rec-photo">
              <div className="ai-card-read-rec-head">
                <span className="ai-card-read-rec-title">
                  <i className="ai-card-read-swatch is-photo" aria-hidden="true" />
                  <strong>照片推荐</strong>
                  <span className="ob-pill ob-pill--warn mono">#{effective.photo.cell_number}</span>
                  {effective.photo.is_manual_override ? (
                    <span className="wb-hint">已手动改选</span>
                  ) : null}
                </span>
                {effective.photo.is_manual_override && onResetOverride ? (
                  <button
                    type="button"
                    className="btn btn-ghost ai-card-read-mini-btn"
                    onClick={() => onResetOverride("photo")}
                  >
                    <RotateCcw size={12} aria-hidden="true" />
                    <span>恢复推荐</span>
                  </button>
                ) : null}
              </div>
              <div className="ai-card-read-rec-line mono" id="ai-card-read-photo-line">
                {formatRecommendationLine(effective.photo, { includeMidtone: true })}
              </div>
              {midtoneNote ? (
                <div className="wb-hint">{midtoneNote}</div>
              ) : null}
              {effective.photo.unmet_notice ? (
                <div className="ai-card-read-unmet" id="ai-card-read-photo-unmet" role="note">
                  {effective.photo.unmet_notice}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>

        <div className="ai-card-read-quality" id="ai-card-read-quality">
          <span
            className={`ob-pill ${
              confidence.level === "high"
                ? "ob-pill--ok"
                : confidence.level === "low"
                  ? "ob-pill--bad"
                  : "ob-pill--warn"
            }`}
          >
            {confidence.label}
          </span>
          <span>{confidence.text}</span>
        </div>

        {warnings.length > 0 ? (
          <div className="ai-card-read-warnings" id="ai-card-read-warnings" role="note">
            <div className="ai-card-read-warnings-head">
              <AlertTriangle size={13} aria-hidden="true" />
              <span>注意事项</span>
            </div>
            <ul>
              {warnings.map((msg, idx) => (
                <li key={idx}>{msg}</li>
              ))}
            </ul>
          </div>
        ) : null}

        {matrix.rows.length > 0 ? (
          <div className="ai-card-read-grid-section" id="ai-card-read-grid">
            <div className="ai-card-read-grid-bar">
              <span className="lab-label-3">每格深浅（点格子改选推荐）</span>
              <div className="ai-card-read-pick-switch" role="group" aria-label="点选格子改作哪项推荐">
                <button
                  type="button"
                  id="ai-card-read-pick-raster"
                  className={`ob-chip${pickTarget === "raster" ? " on" : ""}`}
                  aria-pressed={pickTarget === "raster"}
                  onClick={() => onPickTargetChange?.("raster")}
                >
                  改作雕刻推荐
                </button>
                <button
                  type="button"
                  id="ai-card-read-pick-photo"
                  className={`ob-chip${pickTarget === "photo" ? " on" : ""}`}
                  aria-pressed={pickTarget === "photo"}
                  onClick={() => onPickTargetChange?.("photo")}
                >
                  改作照片推荐
                </button>
              </div>
            </div>
            <div className="ai-card-read-table-scroll">
              <table className="ai-card-read-table">
                <thead>
                  <tr>
                    <th scope="col">速度 \ 功率</th>
                    {matrix.colPowers.map((col, i) => (
                      <th key={i} scope="col" className="mono">
                        {col.percent}%
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {matrix.rows.map((row) => (
                    <tr key={row.rowIndex}>
                      <th scope="row" className="mono">{row.speed}</th>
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
                              className={`ai-card-read-cell${stateClass}${cell.uneven ? " is-uneven" : ""}`}
                              aria-pressed={isActiveForTarget}
                              title={tip}
                              onClick={() => onSelectCell?.(cell.cell_number)}
                            >
                              <span className="ai-card-read-cell-val mono">{cell.darkness.toFixed(2)}</span>
                              {badge ? <span className="ai-card-read-cell-badge">{badge}</span> : null}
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
        ) : null}

        <div className="ai-card-read-save" id="ai-card-read-save">
          {readOnly ? (
            <div className="voice-hint" id="ai-card-read-readonly" role="note">
              当前是只读连接，请在电脑上确认保存。
            </div>
          ) : !canSaveToMachine ? (
            <div className="ai-card-read-need-machine" id="ai-card-read-need-machine">
              <span>
                {isConnected
                  ? "连上这台机器后才能保存（请先在连接设备面板测试连接，把机器记入名册）"
                  : "连上这台机器后才能保存"}
              </span>
              <button
                type="button"
                id="ai-card-read-connect"
                className="btn btn-ghost"
                onClick={() => onOpenConnection?.()}
              >
                <Link2 size={13} className="wb-icon" aria-hidden="true" />
                <span>连接设备</span>
              </button>
            </div>
          ) : (
            <div className="ai-card-read-save-panel">
              <div className="ai-card-read-save-checks">
                <label className="ai-card-read-check">
                  <input
                    type="checkbox"
                    id="ai-card-read-save-raster"
                    checked={effectiveSaveRaster}
                    disabled={saving || !effective.raster}
                    onChange={(e) => onSaveRasterChange?.(e.target.checked)}
                  />
                  <span>存雕刻参数</span>
                </label>
                <label className="ai-card-read-check">
                  <input
                    type="checkbox"
                    id="ai-card-read-save-photo"
                    checked={effectiveSavePhoto}
                    disabled={saving || !effective.photo}
                    onChange={(e) => onSavePhotoChange?.(e.target.checked)}
                  />
                  <span>存照片参数</span>
                </label>
                <label className="ai-card-read-check">
                  <input
                    type="checkbox"
                    id="ai-card-read-save-library"
                    checked={Boolean(alsoUpdateLibrary && effectiveSaveRaster)}
                    disabled={saving || !effectiveSaveRaster}
                    onChange={(e) => onAlsoUpdateLibraryChange?.(e.target.checked)}
                  />
                  <span>雕刻参数同时更新通用推荐</span>
                </label>
              </div>
              <div className="ai-card-read-save-actions">
                <button
                  type="button"
                  id="ai-card-read-save-btn"
                  className="btn btn-primary"
                  disabled={saving || nothingChecked}
                  onClick={() => onSave?.()}
                >
                  {saving ? (
                    <RefreshCw size={13} className="wb-icon spin" aria-hidden="true" />
                  ) : (
                    <Save size={13} className="wb-icon" aria-hidden="true" />
                  )}
                  <span>{saving ? "保存中…" : "保存到这台机器"}</span>
                </button>
                {machineDisplayName ? (
                  <span className="wb-hint">保存目标：{machineDisplayName}</span>
                ) : null}
                {nothingChecked ? (
                  <span className="wb-hint">
                    {!effective.raster && !effective.photo
                      ? "请先在上方深浅表点选一格作为推荐"
                      : "请至少勾选一项要保存的参数"}
                  </span>
                ) : null}
              </div>
            </div>
          )}

          {saveFeedback ? (
            <div
              id="ai-card-read-save-feedback"
              className={`voice-hint${saveFeedback.tone && saveFeedback.tone !== "info" ? ` voice-hint--${saveFeedback.tone}` : ""}`}
              role={saveFeedback.tone === "bad" ? "alert" : "status"}
            >
              {saveFeedback.tone === "ok" ? (
                <Check size={13} className="wb-icon" aria-hidden="true" />
              ) : null}
              <span>{saveFeedback.text}</span>
            </div>
          ) : null}
        </div>
      </div>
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
  onNavigate = null,
  onLog = null,
}) {
  const {
    connectionMode,
    serialPort,
    baudrate,
    networkHost,
    telnetPort,
  } = useDeviceConnection({ numeric: true });

  const serialAvailable = isHostSerialAvailable();
  const effectiveMode = serialAvailable ? connectionMode : "network";
  const targetForm = {
    connection_mode: effectiveMode,
    port: serialPort,
    baudrate,
    network_host: networkHost,
    network_telnet_port: Number(telnetPort) || 23,
  };
  const currentTargetKey = connectionTargetKey(targetForm);
  const linkTarget = linkCheckTarget(targetForm);
  const isCurrentTargetConnected = Boolean(
    connectionStatus?.connected
    && Boolean(linkTarget)
    && (
      !connectionStatus.targetKey
      || (Boolean(currentTargetKey) && backendTargetMatchesLocal(connectionStatus.targetKey, currentTargetKey))
    ),
  );

  const readOnly = isReadOnlyReferenceClient();
  const touchCamera = isTouchCameraDevice();

  const [calibrations, setCalibrations] = useState([]);
  const [listLoading, setListLoading] = useState(false);
  const [listLoaded, setListLoaded] = useState(false);
  const [listError, setListError] = useState("");
  const [selectedCardId, setSelectedCardId] = useState("");
  const [activeCardRecord, setActiveCardRecord] = useState(null);
  const [machinesStatus, setMachinesStatus] = useState(null);

  const [readingBusy, setReadingBusy] = useState(false);
  const [readError, setReadError] = useState(null);
  const [readingResult, setReadingResult] = useState(null);
  const [overrides, setOverrides] = useState({ rasterCellNumber: null, photoCellNumber: null });
  const [pickTarget, setPickTarget] = useState("raster");

  const [saveRaster, setSaveRaster] = useState(true);
  const [savePhoto, setSavePhoto] = useState(true);
  const [alsoUpdateLibrary, setAlsoUpdateLibrary] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveFeedback, setSaveFeedback] = useState(null);

  const mountedRef = useRef(true);
  const listSeqRef = useRef(0);
  const readSeqRef = useRef(0);
  const saveSeqRef = useRef(0);
  const savingRef = useRef(false);
  const pendingCardResyncRef = useRef(false);
  const selectedCardIdRef = useRef("");
  const userReadForCardRef = useRef("");
  savingRef.current = saving;
  selectedCardIdRef.current = selectedCardId;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const loadCalibrations = useCallback(async () => {
    const seq = ++listSeqRef.current;
    setListLoading(true);
    setListError("");
    try {
      const res = await getJson(CARD_CALIBRATIONS_LIST_URL, { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
      if (!mountedRef.current || seq !== listSeqRef.current) return;
      if (res.ok && res.data?.success) {
        const items = normalizeCalibrationSummaries(res.data.result);
        setCalibrations(items);
        setListLoaded(true);
        setSelectedCardId((prev) => {
          if (prev && items.some((c) => c.calibration_id === prev)) return prev;
          if (savingRef.current && prev) {
            pendingCardResyncRef.current = true;
            return prev;
          }
          return items[0]?.calibration_id || "";
        });
      } else {
        setListError(res.data?.result || `HTTP ${res.status || 0}`);
        setListLoaded(true);
      }
    } catch (error) {
      if (!mountedRef.current || seq !== listSeqRef.current) return;
      setListError(error instanceof Error ? error.message : String(error));
      setListLoaded(true);
    } finally {
      if (mountedRef.current && seq === listSeqRef.current) {
        setListLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    void loadCalibrations();
    const onVisibleOrFocus = () => {
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      void loadCalibrations();
    };
    window.addEventListener("focus", onVisibleOrFocus);
    document.addEventListener("visibilitychange", onVisibleOrFocus);
    return () => {
      window.removeEventListener("focus", onVisibleOrFocus);
      document.removeEventListener("visibilitychange", onVisibleOrFocus);
    };
  }, [loadCalibrations]);

  // 已连接时读取机器名册，用于确认是否已登记及机器名称
  useEffect(() => {
    if (!isCurrentTargetConnected || !linkTarget) {
      setMachinesStatus(null);
      return undefined;
    }
    let alive = true;
    getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS })
      .then((res) => {
        if (alive && res.ok && res.data?.success) {
          setMachinesStatus(res.data.result);
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [isCurrentTargetConnected, linkTarget]);

  // 选中测试卡变化时拉取服务端完整记录（补齐 card_layout / cells / surface_entry，若已有上次读卡结果则回显）
  useEffect(() => {
    if (!selectedCardId) {
      setActiveCardRecord(null);
      return undefined;
    }
    let alive = true;
    postJson("/api/material-lab/status", { calibration_id: selectedCardId }, { timeoutMs: DEFAULT_READ_TIMEOUT_MS })
      .then((res) => {
        if (!alive || !mountedRef.current) return;
        if (res.ok && res.data?.success && res.data.result) {
          const rec = res.data.result;
          setActiveCardRecord(rec);
          if (
            userReadForCardRef.current !== selectedCardId
            && rec.card_reading
            && typeof rec.card_reading === "object"
            && Array.isArray(rec.card_reading.cells)
          ) {
            setReadingResult(rec.card_reading);
            setOverrides({ rasterCellNumber: null, photoCellNumber: null });
          }
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [selectedCardId]);

  const selectedCardSummary = calibrations.find((c) => c.calibration_id === selectedCardId) || null;
  const effectiveCardRecord = activeCardRecord?.calibration_id === selectedCardId
    ? activeCardRecord
    : selectedCardSummary;

  const registeredFromRoster = isCurrentTargetConnected ? findRegisteredMachine(machinesStatus, linkTarget) : null;
  const registeredMachine = isCurrentTargetConnected
    ? (machinesStatus
      ? registeredFromRoster
      : (connectionStatus?.machine?.id ? connectionStatus.machine : null))
    : null;
  const machineLabel = isCurrentTargetConnected
    ? linkMachineName(null, linkTarget, registeredMachine || connectionStatus?.machine)
    : "";

  const handleSelectCardChange = (event) => {
    if (saving) return;
    const nextId = event.target.value;
    readSeqRef.current += 1;
    userReadForCardRef.current = "";
    setSelectedCardId(nextId);
    setActiveCardRecord(null);
    setReadingBusy(false);
    setReadError(null);
    setReadingResult(null);
    setOverrides({ rasterCellNumber: null, photoCellNumber: null });
    setSaveFeedback(null);
  };

  const handleGoMaterialLab = () => {
    requestMaterialLabIntent({ testType: "card" });
    onNavigate?.("/material-lab");
  };

  const handlePhotoSelected = async (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file || !selectedCardId || readingBusy || saving) return;

    if (file.size > MAX_UPLOAD_PHOTO_BYTES) {
      setReadError(
        formatCardReadError(
          "card_image_unsupported",
          "照片文件超过 20 MB，请压缩尺寸或换一张 JPG 照片再传。",
        ),
      );
      return;
    }

    const seq = ++readSeqRef.current;
    setReadingBusy(true);
    setReadError(null);
    setSaveFeedback(null);

    try {
      const uploadRes = await uploadRawFile(file, file.name, { purpose: "card" });
      if (!mountedRef.current || seq !== readSeqRef.current) return;
      if (!uploadRes.ok || !uploadRes.data?.success) {
        const errCode = uploadRes.data?.detail?.error_code || "";
        const errMsg = uploadRes.data?.result || "照片上传失败";
        setReadError(formatCardReadError(errCode, `上传照片失败：${errMsg}`));
        return;
      }
      const imageFile = uploadRes.data.result?.file_path || uploadRes.data.result?.filename || "";
      if (!imageFile) {
        setReadError(formatCardReadError("invalid_image_path", "上传成功但服务端未返回照片路径"));
        return;
      }

      const readRes = await postJson("/api/material-lab/read-card", {
        calibration_id: selectedCardId,
        image_file: imageFile,
      });
      if (!mountedRef.current || seq !== readSeqRef.current) return;
      if (!readRes.ok || !readRes.data?.success || !readRes.data.result) {
        const errCode = readRes.data?.detail?.error_code || "";
        const errMsg = readRes.data?.result || "读卡失败";
        setReadError(formatCardReadError(errCode, errMsg));
        onLog?.("MATERIAL", `拍照读卡失败：${errMsg}`, "error");
        return;
      }

      userReadForCardRef.current = selectedCardId;
      setReadingResult(readRes.data.result);
      setCalibrations((prev) =>
        prev.map((item) =>
          item.calibration_id === selectedCardId ? { ...item, has_card_reading: true } : item,
        ),
      );
      setOverrides({ rasterCellNumber: null, photoCellNumber: null });
      setSaveRaster(true);
      setSavePhoto(true);
      setAlsoUpdateLibrary(false);
      setSaveFeedback(null);
      onLog?.("MATERIAL", `拍照读卡完成：${readRes.data.result.material || selectedCardId}`, "ok");
    } catch (error) {
      if (!mountedRef.current || seq !== readSeqRef.current) return;
      const msg = error instanceof Error ? error.message : String(error);
      setReadError(formatCardReadError("", `网络异常：${msg}`));
    } finally {
      if (mountedRef.current && seq === readSeqRef.current) {
        setReadingBusy(false);
      }
    }
  };

  const handleSelectCellOverride = (cellNumber) => {
    setSaveFeedback(null);
    setOverrides((prev) => (
      pickTarget === "photo"
        ? { ...prev, photoCellNumber: cellNumber }
        : { ...prev, rasterCellNumber: cellNumber }
    ));
  };

  const handleResetOverride = (kind) => {
    setSaveFeedback(null);
    setOverrides((prev) => (
      kind === "photo"
        ? { ...prev, photoCellNumber: null }
        : { ...prev, rasterCellNumber: null }
    ));
  };

  const handleConfirmSave = async () => {
    if (saving || readOnly || !isCurrentTargetConnected || !registeredMachine || !linkTarget || !readingResult) {
      return;
    }

    const effective = resolveEffectiveRecommendations(readingResult, overrides, effectiveCardRecord);
    if ((!saveRaster || !effective.raster) && (!savePhoto || !effective.photo)) return;
    const material = String(readingResult.material || effectiveCardRecord?.material || "").trim();
    const surfaceEntry = effectiveCardRecord?.surface_entry === true;
    const thicknessMm = readingResult.thickness_mm || effectiveCardRecord?.thickness_mm || null;
    const calId = readingResult.calibration_id || selectedCardId;
    const targetCardId = selectedCardId;

    const tasks = [];
    // 按 雕刻 → 照片 顺序保存；“同时更新通用推荐”只作用于雕刻参数，照片参数永远只存这台机器
    if (saveRaster && effective.raster) {
      const built = buildCardRasterSavePayload({
        calibrationId: calId,
        target: linkTarget,
        material,
        thicknessMm,
        surfaceEntry,
        rec: effective.raster,
        alsoUpdateLibrary,
      });
      if (built.error) {
        setSaveFeedback({ tone: "bad", text: `雕刻参数不能保存：${built.error}` });
        return;
      }
      tasks.push({
        key: "raster",
        label: "雕刻参数",
        path: "/api/material-lab/select-cell",
        payload: built.payload,
        syncedLibrary: Boolean(alsoUpdateLibrary),
      });
    }
    if (savePhoto && effective.photo) {
      const built = buildCardPhotoSavePayload({
        calibrationId: calId,
        target: linkTarget,
        material,
        thicknessMm,
        surfaceEntry,
        rec: effective.photo,
      });
      if (built.error) {
        setSaveFeedback({ tone: "bad", text: `照片参数不能保存：${built.error}` });
        return;
      }
      tasks.push({
        key: "photo",
        label: "照片参数",
        path: "/api/machines",
        payload: built.payload,
        syncedLibrary: false,
      });
    }

    const saveSeq = ++saveSeqRef.current;
    const isCurrentSave = () => (
      mountedRef.current && saveSeq === saveSeqRef.current && selectedCardIdRef.current === targetCardId
    );
    savingRef.current = true;
    setSaving(true);
    setSaveFeedback(null);
    const results = [];
    let latestMachines = null;
    let confirmedOtherMachine = false;
    let abortedByUser = false;

    try {
      for (const task of tasks) {
        try {
          if (
            task.key === "photo"
            && !confirmedOtherMachine
            && effectiveCardRecord?.machine_id
            && registeredMachine?.id
            && effectiveCardRecord.machine_id !== registeredMachine.id
          ) {
            const cardMachineLabel = String(effectiveCardRecord.machine_name || effectiveCardRecord.machine_id).trim();
            const targetLabel = registeredMachine.display_name || machineLabel || linkTarget;
            const ok = await showConfirm(
              `这张卡是在「${cardMachineLabel}」上烧的，确定存到「${targetLabel}」？`,
              { title: "测试卡机器不一致", tone: "warning", confirmText: "确定保存", cancelText: "取消" },
            );
            if (!mountedRef.current) return;
            if (!ok) {
              abortedByUser = true;
              break;
            }
            confirmedOtherMachine = true;
          }
          let res = await postJson(task.path, task.payload);
          if (!mountedRef.current) return;
          if (
            task.key === "raster"
            && res.status === 409
            && res.data?.detail?.error_code === "card_machine_mismatch"
          ) {
            const promptMsg = typeof res.data?.result === "string" && res.data.result
              ? res.data.result
              : `这张卡是在「${res.data?.detail?.card_machine_name || "另一台机器"}」上烧的，确定存到「${res.data?.detail?.target_machine_name || registeredMachine.display_name || linkTarget}」？`;
            const ok = await showConfirm(promptMsg, {
              title: "测试卡机器不一致",
              tone: "warning",
              confirmText: "确定保存",
              cancelText: "取消",
            });
            if (!mountedRef.current) return;
            if (!ok) {
              abortedByUser = true;
              break;
            }
            confirmedOtherMachine = true;
            res = await postJson(task.path, { ...task.payload, confirm_other_machine: true });
            if (!mountedRef.current) return;
          }
          if (res.ok && res.data?.success) {
            results.push({
              key: task.key,
              label: task.label,
              ok: true,
              syncedLibrary: task.syncedLibrary,
            });
            if (Array.isArray(res.data.result?.machines)) {
              latestMachines = { machines: res.data.result.machines };
            }
          } else {
            results.push({
              key: task.key,
              label: task.label,
              ok: false,
              error: res.data?.result || `HTTP ${res.status || 0}`,
            });
          }
        } catch (error) {
          if (!mountedRef.current) return;
          results.push({
            key: task.key,
            label: task.label,
            ok: false,
            error: error instanceof Error ? error.message : String(error),
          });
        }
      }

      if (abortedByUser && results.length === 0) {
        if (isCurrentSave()) {
          setSaveFeedback({ tone: "warn", text: "已取消保存：测试卡与当前连接的机器不一致" });
        }
        return;
      }

      const displayName = registeredMachine.display_name || machineLabel || linkTarget;
      const outcome = summarizeCardSaveOutcome({ machineName: displayName, results });

      if (latestMachines) {
        setMachinesStatus(latestMachines);
      } else if (outcome.anySaved) {
        getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS })
          .then((res) => {
            if (mountedRef.current && res.ok && res.data?.success) {
              setMachinesStatus(res.data.result);
            }
          })
          .catch(() => {});
      }

      if (outcome.anySaved) {
        notifyMaterialsUpdated();
      }

      if (isCurrentSave()) {
        setSaveFeedback({ tone: outcome.tone, text: outcome.text });
      }
      onLog?.("MATERIAL", outcome.text, outcome.tone === "ok" ? "ok" : "error");
    } finally {
      if (mountedRef.current && saveSeq === saveSeqRef.current) {
        savingRef.current = false;
        setSaving(false);
        if (pendingCardResyncRef.current) {
          pendingCardResyncRef.current = false;
          void loadCalibrations();
        }
      }
    }
  };

  return (
    <div className="voice-block ai-checkup-card ai-card-read" id="ai-card-read">
      <div className="ai-checkup-row">
        <div className="device-conn-checkup-text">
          <div className="ai-checkup-head">
            <strong>拍照读卡</strong>
            <span
              id="ai-card-read-machine"
              className={`ob-pill ${
                isCurrentTargetConnected && registeredMachine
                  ? "ob-pill--ok"
                  : isCurrentTargetConnected
                    ? "ob-pill--warn"
                    : "ob-pill--off"
              }${isCurrentTargetConnected && machineLabel === linkTarget ? " mono" : ""}`}
              title={isCurrentTargetConnected && machineLabel !== linkTarget ? linkTarget : undefined}
            >
              {isCurrentTargetConnected
                ? (registeredMachine ? machineLabel : `${machineLabel}（未登记）`)
                : "未连接"}
            </span>
          </div>
          <span id="ai-card-read-desc">
            上传综合测试卡照片，自动量出每格深浅和中间调，确认后存进这台机器。
          </span>
        </div>
      </div>

      <CardReadControlsView
        calibrations={calibrations}
        listLoading={listLoading}
        listLoaded={listLoaded}
        listError={listError}
        selectedCardId={selectedCardId}
        readingBusy={readingBusy}
        savingBusy={saving}
        hasResultOrError={Boolean(readingResult || readError)}
        touchCamera={touchCamera}
        onSelectCardChange={handleSelectCardChange}
        onRefreshList={() => void loadCalibrations()}
        onGoMaterialLab={handleGoMaterialLab}
        onPhotoSelected={handlePhotoSelected}
      />

      {readingBusy ? (
        <div className="voice-hint" id="ai-card-read-loading" role="status">
          正在读卡…
        </div>
      ) : null}

      {readError ? (
        <div className="voice-hint voice-hint--bad ai-card-read-error" id="ai-card-read-error" role="alert">
          <strong>{readError.title}</strong>
          <span>{readError.reason}</span>
          <span className="ai-card-read-advice">重拍建议：{readError.advice}</span>
        </div>
      ) : null}

      {readingResult ? (
        <CardReadResultView
          reading={readingResult}
          cardRecord={effectiveCardRecord}
          overrides={overrides}
          pickTarget={pickTarget}
          onPickTargetChange={setPickTarget}
          onSelectCell={handleSelectCellOverride}
          onResetOverride={handleResetOverride}
          readOnly={readOnly}
          isConnected={isCurrentTargetConnected}
          registeredMachine={registeredMachine}
          machineDisplayName={registeredMachine?.display_name || machineLabel}
          saveRaster={saveRaster}
          savePhoto={savePhoto}
          alsoUpdateLibrary={alsoUpdateLibrary}
          onSaveRasterChange={setSaveRaster}
          onSavePhotoChange={setSavePhoto}
          onAlsoUpdateLibraryChange={setAlsoUpdateLibrary}
          saving={saving}
          saveFeedback={saveFeedback}
          onSave={handleConfirmSave}
          onOpenConnection={onOpenConnection}
        />
      ) : null}
    </div>
  );
}

export default CardReadCard;

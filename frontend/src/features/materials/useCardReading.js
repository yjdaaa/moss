import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  DEFAULT_READ_TIMEOUT_MS,
  getJson,
  postJson,
  uploadRawFile,
} from "../../api/client.js";
import { showConfirm } from "../../ui/appDialog.js";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import {
  CARD_CALIBRATIONS_LIST_URL,
  MAX_UPLOAD_PHOTO_BYTES,
  buildCardPhotoSavePayload,
  buildCardRasterSavePayload,
  formatCardReadError,
  isTouchCameraDevice,
  normalizeCalibrationSummaries,
  resolveEffectiveRecommendations,
  summarizeCardSaveOutcome,
} from "./cardRead.js";
import {
  backendTargetMatchesLocal,
  connectionTargetKey,
  isHostSerialAvailable,
} from "../../shared/device/deviceConnection.js";
import { findRegisteredMachine, linkCheckTarget, linkMachineName } from "../../shared/device/linkCheck.js";
import { notifyMaterialsUpdated } from "../../shared/materials/materialSelectState.js";
import { useDeviceConnection } from "../../shared/device/useDeviceConnection.js";

/**
 * 拍照读卡 hook（material.md §3.6）：
 * - 支持两种入口：
 *   1) 传入固定 `calibrationId`（新试刻第三步直接读刚刚刻好的卡）；
 *   2) 不传 `calibrationId`（历史卡列表下拉选择，用于旧 CardReadCard 与新版“以前的卡”）；
 * - 完整保留三道防串台序号（`readSeqRef` / `saveSeqRef` / `selectedCardIdRef`）；
 * - 上传照片必带 `{ purpose: "card" }`；
 * - 固定先雕刻（`/api/material-lab/select-cell`）后照片（`/api/machines`）顺序保存；
 * - 遇 409 `card_machine_mismatch` 弹确认带 `confirm_other_machine: true` 重试，照片跨机前端先问；
 * - 本 hook 绝不调用任何生成或出光接口。
 */
export function useCardReading({
  connectionStatus = null,
  calibrationId: controlledCalibrationId = "",
  cardRecord: externalCardRecord = null,
  autoLoadList = true,
  onLog = null,
  onSaved = null,
} = {}) {
  const {
    connectionMode,
    serialPort,
    baudrate,
    networkHost,
    telnetPort,
  } = useDeviceConnection({ numeric: true });

  const serialAvailable = isHostSerialAvailable();
  const effectiveMode = serialAvailable ? connectionMode : "network";
  const targetForm = useMemo(
    () => ({
      connection_mode: effectiveMode,
      port: serialPort,
      baudrate,
      network_host: networkHost,
      network_telnet_port: Number(telnetPort) || 23,
    }),
    [effectiveMode, serialPort, baudrate, networkHost, telnetPort],
  );
  const currentTargetKey = useMemo(() => connectionTargetKey(targetForm), [targetForm]);
  const linkTarget = useMemo(() => linkCheckTarget(targetForm), [targetForm]);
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
  const [selectedCardId, setSelectedCardId] = useState(controlledCalibrationId || "");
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
  const selectedCardIdRef = useRef(selectedCardId);
  const userReadForCardRef = useRef("");
  const onLogRef = useRef(onLog);
  const onSavedRef = useRef(onSaved);
  savingRef.current = saving;
  selectedCardIdRef.current = selectedCardId;
  onLogRef.current = onLog;
  onSavedRef.current = onSaved;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // 外部传入固定 calibrationId 时同步选中并重置上一张卡的读卡态
  useEffect(() => {
    const nextId = String(controlledCalibrationId || "").trim();
    if (!nextId) return;
    if (nextId === selectedCardIdRef.current) return;
    readSeqRef.current += 1;
    userReadForCardRef.current = "";
    setSelectedCardId(nextId);
    setActiveCardRecord(null);
    setReadingBusy(false);
    setReadError(null);
    setReadingResult(null);
    setOverrides({ rasterCellNumber: null, photoCellNumber: null });
    setSaveFeedback(null);
  }, [controlledCalibrationId]);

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
          if (controlledCalibrationId) return controlledCalibrationId;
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
  }, [controlledCalibrationId]);

  useEffect(() => {
    if (!autoLoadList) return undefined;
    void loadCalibrations();
    if (typeof window === "undefined" || typeof document === "undefined") return undefined;
    const onVisibleOrFocus = () => {
      if (document.visibilityState === "hidden") return;
      void loadCalibrations();
    };
    window.addEventListener("focus", onVisibleOrFocus);
    document.addEventListener("visibilitychange", onVisibleOrFocus);
    return () => {
      window.removeEventListener("focus", onVisibleOrFocus);
      document.removeEventListener("visibilitychange", onVisibleOrFocus);
    };
  }, [autoLoadList, loadCalibrations]);

  // 已连接时读取机器名册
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

  // 选中测试卡变化时拉取服务端完整记录（补齐 card_layout / cells / surface_entry 与已有读卡结果）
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

  const selectedCardSummary = useMemo(
    () => calibrations.find((c) => c.calibration_id === selectedCardId) || null,
    [calibrations, selectedCardId],
  );

  const effectiveCardRecord = useMemo(() => {
    if (activeCardRecord?.calibration_id === selectedCardId) return activeCardRecord;
    if (externalCardRecord?.calibration_id === selectedCardId) return externalCardRecord;
    return selectedCardSummary;
  }, [activeCardRecord, externalCardRecord, selectedCardId, selectedCardSummary]);

  const registeredFromRoster = isCurrentTargetConnected ? findRegisteredMachine(machinesStatus, linkTarget) : null;
  const registeredMachine = isCurrentTargetConnected
    ? (machinesStatus
      ? registeredFromRoster
      : (connectionStatus?.machine?.id ? connectionStatus.machine : null))
    : null;
  const machineLabel = isCurrentTargetConnected
    ? linkMachineName(null, linkTarget, registeredMachine || connectionStatus?.machine)
    : "";

  const selectCard = useCallback((nextId) => {
    if (savingRef.current) return;
    readSeqRef.current += 1;
    userReadForCardRef.current = "";
    setSelectedCardId(nextId);
    setActiveCardRecord(null);
    setReadingBusy(false);
    setReadError(null);
    setReadingResult(null);
    setOverrides({ rasterCellNumber: null, photoCellNumber: null });
    setSaveFeedback(null);
  }, []);

  const readPhoto = useCallback(async (file) => {
    const activeId = selectedCardIdRef.current;
    if (!file || !activeId || readingBusy || savingRef.current) return null;

    if (file.size > MAX_UPLOAD_PHOTO_BYTES) {
      const errObj = formatCardReadError(
        "card_image_unsupported",
        "照片文件超过 20 MB，请压缩尺寸或换一张 JPG 照片再传。",
      );
      setReadError(errObj);
      return null;
    }

    const seq = ++readSeqRef.current;
    setReadingBusy(true);
    setReadError(null);
    setSaveFeedback(null);

    try {
      const uploadRes = await uploadRawFile(file, file.name, { purpose: "card" });
      if (!mountedRef.current || seq !== readSeqRef.current) return null;
      if (!uploadRes.ok || !uploadRes.data?.success) {
        const errCode = uploadRes.data?.detail?.error_code || "";
        const errMsg = uploadRes.data?.result || "照片上传失败";
        setReadError(formatCardReadError(errCode, `上传照片失败：${errMsg}`));
        return null;
      }
      const imageFile = uploadRes.data.result?.file_path || uploadRes.data.result?.filename || "";
      if (!imageFile) {
        setReadError(formatCardReadError("invalid_image_path", "上传成功但服务端未返回照片路径"));
        return null;
      }

      const readRes = await postJson("/api/material-lab/read-card", {
        calibration_id: activeId,
        image_file: imageFile,
      });
      if (!mountedRef.current || seq !== readSeqRef.current) return null;
      if (!readRes.ok || !readRes.data?.success || !readRes.data.result) {
        const errCode = readRes.data?.detail?.error_code || "";
        const errMsg = readRes.data?.result || "读卡失败";
        setReadError(formatCardReadError(errCode, errMsg));
        onLogRef.current?.("MATERIAL", `拍照读卡失败：${errMsg}`, "error");
        return null;
      }

      userReadForCardRef.current = activeId;
      setReadingResult(readRes.data.result);
      setCalibrations((prev) =>
        prev.map((item) =>
          item.calibration_id === activeId ? { ...item, has_card_reading: true } : item,
        ),
      );
      setOverrides({ rasterCellNumber: null, photoCellNumber: null });
      setSaveRaster(true);
      setSavePhoto(true);
      setAlsoUpdateLibrary(false);
      setSaveFeedback(null);
      onLogRef.current?.("MATERIAL", `拍照读卡完成：${readRes.data.result.material || activeId}`, "ok");
      return readRes.data.result;
    } catch (error) {
      if (!mountedRef.current || seq !== readSeqRef.current) return null;
      const msg = error instanceof Error ? error.message : String(error);
      setReadError(formatCardReadError("", `网络异常：${msg}`));
      return null;
    } finally {
      if (mountedRef.current && seq === readSeqRef.current) {
        setReadingBusy(false);
      }
    }
  }, [readingBusy]);

  const pickCell = useCallback((cellNumber, targetKind = null) => {
    setSaveFeedback(null);
    const kind = targetKind || pickTarget;
    setOverrides((prev) => (
      kind === "photo"
        ? { ...prev, photoCellNumber: cellNumber }
        : { ...prev, rasterCellNumber: cellNumber }
    ));
  }, [pickTarget]);

  const resetOverride = useCallback((kind) => {
    setSaveFeedback(null);
    setOverrides((prev) => (
      kind === "photo"
        ? { ...prev, photoCellNumber: null }
        : { ...prev, rasterCellNumber: null }
    ));
  }, []);

  const save = useCallback(
    async (options = null) => {
      const wantRaster = options?.raster !== undefined ? Boolean(options.raster) : saveRaster;
      const wantPhoto = options?.photo !== undefined ? Boolean(options.photo) : savePhoto;
      const wantAlsoLibrary = options?.alsoLibrary !== undefined
        ? Boolean(options.alsoLibrary)
        : alsoUpdateLibrary;

      if (savingRef.current || readOnly || !isCurrentTargetConnected || !registeredMachine || !linkTarget || !readingResult) {
        return null;
      }

      const effective = resolveEffectiveRecommendations(readingResult, overrides, effectiveCardRecord);
      if ((!wantRaster || !effective.raster) && (!wantPhoto || !effective.photo)) return null;
      const material = String(readingResult.material || effectiveCardRecord?.material || "").trim();
      const surfaceEntry = effectiveCardRecord?.surface_entry === true;
      const thicknessMm = readingResult.thickness_mm || effectiveCardRecord?.thickness_mm || null;
      const calId = readingResult.calibration_id || selectedCardIdRef.current;
      const targetCardId = selectedCardIdRef.current;

      const tasks = [];
      // 按 雕刻 → 照片 顺序保存；“同时更新通用推荐”只作用于雕刻参数，照片参数永远只存这台机器
      if (wantRaster && effective.raster) {
        const built = buildCardRasterSavePayload({
          calibrationId: calId,
          target: linkTarget,
          material,
          thicknessMm,
          surfaceEntry,
          rec: effective.raster,
          alsoUpdateLibrary: wantAlsoLibrary,
        });
        if (built.error) {
          setSaveFeedback({ tone: "bad", text: `雕刻参数不能保存：${built.error}` });
          return null;
        }
        tasks.push({
          key: "raster",
          label: "雕刻参数",
          path: "/api/material-lab/select-cell",
          payload: built.payload,
          syncedLibrary: Boolean(wantAlsoLibrary),
        });
      }
      if (wantPhoto && effective.photo) {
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
          return null;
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
                { title: "测试卡机器不一致", tone: "warning", confirmText: "保存到这台机器", cancelText: "取消" },
              );
              if (!mountedRef.current) return null;
              if (!ok) {
                abortedByUser = true;
                break;
              }
              confirmedOtherMachine = true;
            }
            let res = await postJson(task.path, task.payload);
            if (!mountedRef.current) return null;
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
                confirmText: "保存到这台机器",
                cancelText: "取消",
              });
              if (!mountedRef.current) return null;
              if (!ok) {
                abortedByUser = true;
                break;
              }
              confirmedOtherMachine = true;
              res = await postJson(task.path, { ...task.payload, confirm_other_machine: true });
              if (!mountedRef.current) return null;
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
            if (!mountedRef.current) return null;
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
          return { cancelled: true, results };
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
          onSavedRef.current?.({
            outcome,
            results,
            effective,
            material,
            thickness: surfaceEntry ? "surface" : String(thicknessMm ?? ""),
            machineName: displayName,
          });
        }

        if (isCurrentSave()) {
          setSaveFeedback({ tone: outcome.tone, text: outcome.text });
        }
        onLogRef.current?.("MATERIAL", outcome.text, outcome.tone === "ok" ? "ok" : "error");
        return { outcome, results, effective, machineName: displayName };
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
    },
    [
      saveRaster,
      savePhoto,
      alsoUpdateLibrary,
      readOnly,
      isCurrentTargetConnected,
      registeredMachine,
      linkTarget,
      readingResult,
      overrides,
      effectiveCardRecord,
      machineLabel,
      loadCalibrations,
    ],
  );

  return {
    calibrations,
    listLoading,
    listLoaded,
    listError,
    selectedCardId,
    selectCard,
    loadCalibrations,
    card: effectiveCardRecord,
    reading: readingResult,
    error: readError,
    busy: readingBusy,
    readPhoto,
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
    feedback: saveFeedback,
    readOnly,
    touchCamera,
    isCurrentTargetConnected,
    registeredMachine,
    machineLabel,
    linkTarget,
  };
}

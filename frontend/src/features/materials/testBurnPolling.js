import { useCallback, useEffect, useRef } from "react";
import { DEFAULT_READ_TIMEOUT_MS } from "../../api/client.js";
import { showAlert } from "../../ui/appDialog.js";
import {
  applyJobPoll,
  launchIndeterminateMessage,
  pollLaunchStatusAndVoid,
} from "../../shared/job/approvalJobMonitor.js";
import { matrixPollOutcome } from "./materialLabState.js";
import { friendlyPollOutcome } from "./testBurnDialog.js";
import {
  buildRestoredTestBurnState,
  extractPreviewGcodeSha,
  readStoredTestBurn,
  writeStoredTestBurn,
} from "./testBurnSession.js";

/**
 * 试刻状态轮询（含 launch_id 原子作废与不确定核实）及 sessionStorage 恢复子 Hook。
 */
export function useTestBurnPolling({
  restoreActive,
  lab,
  labWorkAreaSig,
  labMotionSig,
  labFillSig,
  currentTargetKey,
  currentWizardContextSig,
  mountedRef,
  matrixPollRef,
  matrixSendStateRef,
  matrixPreviewRef,
  indeterminateIdsRef,
  postJsonRef,
  startJobPollingRef,
}) {
  const {
    matrixRows,
    matrixCols,
    matrixPowerMin,
    matrixPowerMax,
    matrixSpeedMin,
    matrixSpeedMax,
    matrixXAxis,
    matrixYAxis,
    matrixIntervalMin,
    matrixIntervalMax,
    matrixIntervalCount,
    matrixPassesMin,
    matrixPassesMax,
    matrixLabels,
    matrixLaserClass,
    applyPreviewGenerated,
    applySendOutcome,
    applyPollResult,
  } = lab;

  const startMatrixPolling = useCallback(
    (
      calibrationId,
      { persist = restoreActive, launchId = "", awaitingLaunch = false } = {},
    ) => {
      matrixPollRef.current?.();
      let state = {
        id: calibrationId,
        kind: "calibration",
        status: "sending",
        progress: null,
        launchId: launchId || "",
        awaitingLaunch: Boolean(awaitingLaunch),
        launchConfirmedStarted: !awaitingLaunch,
        connectionLost: Boolean(awaitingLaunch),
      };
      const stop = startJobPollingRef.current(
        (signal) =>
          pollLaunchStatusAndVoid({
            launchId: state.launchId,
            allowVoid: Boolean(state.awaitingLaunch && !state.launchConfirmedStarted),
            signal,
            fetchStatus: (sig) =>
              postJsonRef.current(
                "/api/material-lab/status",
                {
                  calibration_id: calibrationId,
                  ...(state.launchId ? { launch_id: state.launchId } : {}),
                },
                { signal: sig },
              ),
            voidLaunch: (lid, sig) =>
              postJsonRef.current(
                "/api/launches/void",
                { launch_id: lid, record_id: calibrationId },
                { signal: sig },
              ),
          }),
        (res) => {
          if (!mountedRef.current) return;
          state = applyJobPoll(state, calibrationId, "calibration", res);
          const rawOutcome = matrixPollOutcome(matrixSendStateRef.current, state, res);
          const isWizard = Boolean(matrixPreviewRef.current?.wizard_pattern || res?.data?.result?.wizard_pattern);
          const outcome = friendlyPollOutcome(rawOutcome, state, res, { isWizard });
          applyPollResult(state, res, outcome);
          if (outcome.terminal) {
            stop();
            matrixPollRef.current = null;
            if (outcome.indeterminate) {
              indeterminateIdsRef.current.add(calibrationId);
              const maybeSha = extractPreviewGcodeSha(matrixPreviewRef.current, res?.data?.result);
              if (maybeSha) indeterminateIdsRef.current.add(maybeSha);
              void showAlert(launchIndeterminateMessage(state), {
                title: "无法确认是否启动 · 请现场核实",
                tone: "warning",
              });
            }
            if (persist) {
              const prevStored = readStoredTestBurn();
              if (prevStored?.calibrationId === calibrationId) {
                writeStoredTestBurn(
                  state.status === "completed" || outcome.notStarted || outcome.indeterminate
                    ? { ...prevStored, running: false }
                    : null,
                );
              }
            }
          }
        },
      );
      matrixPollRef.current = stop;
    },
    [
      applyPollResult,
      restoreActive,
      mountedRef,
      matrixPollRef,
      matrixSendStateRef,
      matrixPreviewRef,
      indeterminateIdsRef,
      postJsonRef,
      startJobPollingRef,
    ],
  );

  /**
   * 从 sessionStorage 恢复上次在刻或待选格的试刻记录（供外壳层 / 重开弹层接续进度）。
   */
  const restoreFromStorage = useCallback(async () => {
    const stored = readStoredTestBurn();
    if (!stored?.calibrationId) return null;
    const res = await postJsonRef.current(
      "/api/material-lab/status",
      { calibration_id: stored.calibrationId },
      { timeoutMs: DEFAULT_READ_TIMEOUT_MS },
    );
    if (!mountedRef.current || !res.ok || !res.data?.success || !res.data.result) {
      return null;
    }
    const rec = res.data.result;
    const restored = buildRestoredTestBurnState({
      rec,
      stored,
      defaults: {
        matrixRows,
        matrixCols,
        matrixPowerMin,
        matrixPowerMax,
        matrixSpeedMin,
        matrixSpeedMax,
        matrixXAxis,
        matrixYAxis,
        matrixIntervalMin,
        matrixIntervalMax,
        matrixIntervalCount,
        matrixPassesMin,
        matrixPassesMax,
        matrixLabels,
        matrixLaserClass,
      },
      context: {
        labWorkAreaSig,
        labMotionSig,
        labFillSig,
        currentTargetKey,
        currentWizardContextSig,
      },
    });
    applyPreviewGenerated(restored.previewGenerated);
    if (restored.sendOutcome) {
      applySendOutcome(restored.sendOutcome);
    }
    if (restored.running) {
      startMatrixPolling(restored.calibrationId, { persist: true });
    }
    return rec;
  }, [
    applyPreviewGenerated,
    applySendOutcome,
    currentTargetKey,
    currentWizardContextSig,
    labFillSig,
    labMotionSig,
    labWorkAreaSig,
    matrixCols,
    matrixIntervalCount,
    matrixIntervalMax,
    matrixIntervalMin,
    matrixLabels,
    matrixLaserClass,
    matrixPassesMax,
    matrixPassesMin,
    matrixPowerMax,
    matrixPowerMin,
    matrixRows,
    matrixSpeedMax,
    matrixSpeedMin,
    matrixXAxis,
    matrixYAxis,
    startMatrixPolling,
    mountedRef,
    postJsonRef,
  ]);

  const restoredOnceRef = useRef(false);
  useEffect(() => {
    if (!restoreActive || restoredOnceRef.current) return;
    restoredOnceRef.current = true;
    void restoreFromStorage();
  }, [restoreActive, restoreFromStorage]);

  const clearActiveSession = useCallback(() => {
    writeStoredTestBurn(null);
  }, []);

  return {
    startMatrixPolling,
    restoreFromStorage,
    clearActiveSession,
  };
}

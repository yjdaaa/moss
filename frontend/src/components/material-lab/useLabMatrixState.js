import { useMemo, useReducer } from "react";
import {
  DEFAULT_LASER_CLASS,
  matrixPollOutcome,
  normalizeLaserClass,
  takeMaterialLabIntent,
} from "../../features/materials/materialLabState.js";

const EDITABLE_MATRIX_FIELDS = new Set([
  "matrixRows",
  "matrixCols",
  "matrixPowerMin",
  "matrixPowerMax",
  "matrixSpeedMin",
  "matrixSpeedMax",
  "matrixTestType",
  "matrixLaserClass",
  "matrixXAxis",
  "matrixYAxis",
  "matrixIntervalMin",
  "matrixIntervalMax",
  "matrixIntervalCount",
  "matrixPassesMin",
  "matrixPassesMax",
  "matrixLabels",
]);

/** 构造校准矩阵初始状态；可选接收挂载时读取的一次性跳转意图（只预设测试类型与激光器类型，绝不自动生成或发送）。 */
export function createInitialLabMatrixState(intent = null) {
  return {
    initialIntent: intent || null,
    // 2026-11-16 对齐 LightBurn：测试类型、两个轴的参数、线距 / 遍数区间与行列标注；r108 增加综合测试卡与激光器类型
    matrixMode: "raster",
    matrixRows: 5,
    matrixCols: 5,
    matrixPowerMin: 100,
    matrixPowerMax: 600,
    matrixSpeedMin: 500,
    matrixSpeedMax: 2500,
    matrixTestType: intent?.testType || "matrix",
    matrixLaserClass: intent?.laserClass
      ? normalizeLaserClass(intent.laserClass)
      : DEFAULT_LASER_CLASS,
    matrixXAxis: "power",
    matrixYAxis: "speed",
    matrixIntervalMin: 0.08,
    matrixIntervalMax: 0.16,
    matrixIntervalCount: 9,
    matrixPassesMin: 1,
    matrixPassesMax: 3,
    matrixLabels: true,
    // 预览、下发与选格运行态
    matrixPreview: null,
    matrixSignature: "",
    wizardContextSig: "",
    matrixId: "",
    selectedCellNum: null,
    matrixStatus: "",
    matrixBusy: false,
    savingCell: false,
    matrixSendState: null, // {status, lines_sent, total_lines, error}
  };
}

export function labMatrixReducer(state, action) {
  switch (action.type) {
    case "SET_FIELD": {
      if (!EDITABLE_MATRIX_FIELDS.has(action.field)) return state;
      if (Object.is(state[action.field], action.value)) return state;
      return { ...state, [action.field]: action.value };
    }
    // 切换标定模式：线距只对光栅填充有意义，离开光栅时把线距测试 / 线距轴换回默认
    case "CHANGE_MODE": {
      const { mode } = action;
      if (mode !== "raster") {
        const nextXAxis = state.matrixXAxis === "interval"
          ? (state.matrixYAxis === "power" ? "speed" : "power")
          : state.matrixXAxis;
        const nextYAxis = state.matrixYAxis === "interval"
          ? (state.matrixXAxis === "speed" ? "power" : "speed")
          : state.matrixYAxis;
        if (
          state.matrixMode === mode
          && state.matrixTestType === "matrix"
          && state.matrixXAxis === nextXAxis
          && state.matrixYAxis === nextYAxis
        ) {
          return state;
        }
        return {
          ...state,
          matrixMode: mode,
          matrixTestType: "matrix",
          matrixXAxis: nextXAxis,
          matrixYAxis: nextYAxis,
        };
      }
      if (state.matrixMode === mode) return state;
      return { ...state, matrixMode: mode };
    }
    case "CLAMP_SURFACE_MODE":
      return state.matrixMode === "cut" ? { ...state, matrixMode: "raster" } : state;
    case "APPLY_LAB_INTENT": {
      const { testType, laserClass } = action;
      if (!testType) return state;
      return {
        ...state,
        matrixMode: testType === "card" || testType === "interval" ? "raster" : state.matrixMode,
        matrixTestType: testType,
        matrixLaserClass: laserClass ? normalizeLaserClass(laserClass) : state.matrixLaserClass,
      };
    }
    case "APPLY_WIZARD_PRESET": {
      const isInterval = action.kind === "interval";
      return {
        ...state,
        matrixMode: "raster",
        matrixTestType: isInterval ? "interval" : "matrix",
        matrixXAxis: isInterval ? state.matrixXAxis : "power",
        matrixYAxis: isInterval ? state.matrixYAxis : "speed",
        matrixStatus: isInterval
          ? "向导：已设为线距测试，点【生成矩阵】→【发送测试】（会先确认），刻完点选最好的方块"
          : "向导：已设为功率 × 速度矩阵（用材料库线距），点【生成矩阵】→【发送测试】，刻完点选最好的格子",
      };
    }
    case "SET_STATUS":
      if (state.matrixStatus === action.status) return state;
      return { ...state, matrixStatus: action.status };
    case "SET_BUSY": {
      const nextBusy = Boolean(action.busy);
      if (state.matrixBusy === nextBusy) return state;
      return { ...state, matrixBusy: nextBusy };
    }
    case "START_BUSY":
      return {
        ...state,
        matrixBusy: true,
        matrixStatus: action.status,
      };
    case "FINISH_BUSY":
      return {
        ...state,
        matrixBusy: false,
        matrixStatus: action.status,
      };
    case "APPLY_PREVIEW_GENERATED":
      return {
        ...state,
        matrixBusy: false,
        matrixId: action.calibrationId,
        matrixPreview: action.preview,
        matrixSignature: action.matrixSignature,
        wizardContextSig: action.wizardContextSig ?? "",
        selectedCellNum: null,
        matrixSendState: null,
        matrixStatus: action.status,
      };
    case "APPLY_SEND_OUTCOME": {
      const { outcome } = action;
      return {
        ...state,
        matrixBusy: false,
        matrixSendState: outcome?.sendState ? outcome.sendState : state.matrixSendState,
        matrixStatus: outcome?.status ?? state.matrixStatus,
      };
    }
    case "APPLY_POLL_RESULT": {
      const outcome = action.outcome || matrixPollOutcome(state.matrixSendState, action.jobState, action.res);
      return {
        ...state,
        matrixSendState: outcome.sendState,
        matrixStatus: outcome.status,
      };
    }
    case "BEGIN_SAVE_CELL":
      return {
        ...state,
        savingCell: true,
        selectedCellNum: action.cellNumber,
        matrixStatus: `正在保存最佳单元格 #${action.cellNumber}...`,
      };
    case "REVERT_SAVE_CELL":
      return {
        ...state,
        selectedCellNum: action.prevSelectedCellNum,
        matrixStatus: action.status,
      };
    case "FINISH_SAVE_CELL":
      if (!state.savingCell) return state;
      return { ...state, savingCell: false };
    default:
      return state;
  }
}

/** 材料实验室校准矩阵配置与运行态 reducer hook：统一收口矩阵参数、预览、下发轮询与选格回写状态转移。 */
export function useLabMatrixState() {
  // 一次性跳转意图（如 AI 中心「综合测试卡」入口）：挂载时读取一次并清除，只预设测试类型，绝不自动生成或发送
  const [state, dispatch] = useReducer(
    labMatrixReducer,
    undefined,
    () => createInitialLabMatrixState(takeMaterialLabIntent()),
  );

  const actions = useMemo(() => {
    const setField = (field) => (value) => dispatch({ type: "SET_FIELD", field, value });
    return {
      changeMatrixMode: (mode) => dispatch({ type: "CHANGE_MODE", mode }),
      clampSurfaceMatrixMode: () => dispatch({ type: "CLAMP_SURFACE_MODE" }),
      applyLabIntent: (intent) => dispatch({
        type: "APPLY_LAB_INTENT",
        testType: intent?.testType || "",
        laserClass: intent?.laserClass || "",
      }),
      applyWizardMatrixPreset: (kind) => dispatch({ type: "APPLY_WIZARD_PRESET", kind }),
      setMatrixRows: setField("matrixRows"),
      setMatrixCols: setField("matrixCols"),
      setMatrixPowerMin: setField("matrixPowerMin"),
      setMatrixPowerMax: setField("matrixPowerMax"),
      setMatrixSpeedMin: setField("matrixSpeedMin"),
      setMatrixSpeedMax: setField("matrixSpeedMax"),
      setMatrixTestType: setField("matrixTestType"),
      setMatrixLaserClass: setField("matrixLaserClass"),
      setMatrixXAxis: setField("matrixXAxis"),
      setMatrixYAxis: setField("matrixYAxis"),
      setMatrixIntervalMin: setField("matrixIntervalMin"),
      setMatrixIntervalMax: setField("matrixIntervalMax"),
      setMatrixIntervalCount: setField("matrixIntervalCount"),
      setMatrixPassesMin: setField("matrixPassesMin"),
      setMatrixPassesMax: setField("matrixPassesMax"),
      setMatrixLabels: setField("matrixLabels"),
      setMatrixStatus: (status) => dispatch({ type: "SET_STATUS", status }),
      setMatrixBusy: (busy) => dispatch({ type: "SET_BUSY", busy }),
      startMatrixBusy: (status) => dispatch({ type: "START_BUSY", status }),
      finishMatrixBusy: (status) => dispatch({ type: "FINISH_BUSY", status }),
      applyPreviewGenerated: (payload) => dispatch({ type: "APPLY_PREVIEW_GENERATED", ...payload }),
      applySendOutcome: (outcome) => dispatch({ type: "APPLY_SEND_OUTCOME", outcome }),
      applyPollResult: (jobState, res, outcome = null) =>
        dispatch({ type: "APPLY_POLL_RESULT", jobState, res, outcome }),
      beginSaveCell: (cellNumber) => dispatch({ type: "BEGIN_SAVE_CELL", cellNumber }),
      revertSaveCell: (prevSelectedCellNum, status) => dispatch({
        type: "REVERT_SAVE_CELL",
        prevSelectedCellNum,
        status,
      }),
      finishSaveCell: () => dispatch({ type: "FINISH_SAVE_CELL" }),
    };
  }, []);

  return { ...state, ...actions };
}

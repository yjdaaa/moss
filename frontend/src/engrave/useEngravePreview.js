import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../api/client.js";
import { showAlert, showConfirm } from "../ui/appDialog.js";
import { fillSettingsPayload, rasterScanPayload } from "../shared/materials/fillOptions.js";
import {
  checkDerivedWorkbenchAdoption,
  imageParamsPayload,
  isWorkbenchPreviewStale,
  manualParamsPayload,
  resolveTextStyle,
  textBorderPayload,
  workbenchConnectionFields,
  workbenchFeedbackInputs,
  workbenchTextPayload,
} from "../shared/engrave/workbenchParams.js";

/**
 * 判定草稿替换失败时是否应丢弃旧 `replace_draft_id` 重建草稿（00-总则 #17）：
 * - 404 `draft_not_found` 或 409 `workflow_id_conflict` → 丢旧草稿号重建；
 * - 409 `device_busy` → 严禁重试。
 */
export function shouldRetryWithoutReplaceDraft(res) {
  if (!res || res.ok) return false;
  const code = String(res.data?.detail?.error_code || "").trim();
  if (res.status === 404 && code === "draft_not_found") return true;
  if (res.status === 409 && code === "workflow_id_conflict") return true;
  return false;
}

function isAbortError(err) {
  return Boolean(err && (err.name === "AbortError" || err.code === "ABORT_ERR"));
}

/**
 * 雕刻预览生成与防过期 Hook：
 * - 支持显式点击生成（旧工作台）与防抖自动草稿预览（新版 MakeSheet）；
 * - 每次请求递增序号并中止旧 `AbortController`，迟到的旧响应一律丢弃，绝不覆盖新状态；
 * - 从输入变化到新预览落地之间 `canActOnPreview` 为假，锁死开始雕刻、走边框与接着刻；
 * - 草稿接口遇 404 `draft_not_found` / 409 `workflow_id_conflict` 自动丢弃旧草稿号重建一次，409 `device_busy` 绝不重试。
 */
export function useEngravePreview({
  draft,
  deviceConnection,
  onResetRunState = null,
  onLog = null,
  autoPreview = null,
  postJsonFn = postJson,
  showAlertFn = showAlert,
  showConfirmFn = showConfirm,
} = {}) {
  const [currentWorkflow, setCurrentWorkflow] = useState(null);
  const [previewSignature, setPreviewSignature] = useState("");
  const [busy, setBusy] = useState(false);
  // idle | pending（防抖等待中）| updating（请求在途）| fresh（已落地且与当前输入一致）| error（更新失败）
  const [previewStatus, setPreviewStatus] = useState("idle");
  const [previewError, setPreviewError] = useState("");

  const previewSeqRef = useRef(0);
  const previewAbortRef = useRef(null);
  const debounceTimerRef = useRef(null);
  const draftIdRef = useRef("");
  const mountedRef = useRef(true);

  const currentSignature = draft?.currentSignature || "";
  const previewStale =
    Boolean(currentWorkflow?.workflow_id) && isWorkbenchPreviewStale(previewSignature, currentSignature);

  const workflowRef = useRef(currentWorkflow);
  const previewSignatureRef = useRef(previewSignature);
  const previewStaleRef = useRef(previewStale);
  const busyRef = useRef(busy);
  const draftRef = useRef(draft);
  const deviceConnectionRef = useRef(deviceConnection);
  const onResetRunStateRef = useRef(onResetRunState);
  const onLogRef = useRef(onLog);
  const postJsonRef = useRef(postJsonFn);
  const showAlertRef = useRef(showAlertFn);
  const showConfirmRef = useRef(showConfirmFn);

  workflowRef.current = currentWorkflow;
  previewSignatureRef.current = previewSignature;
  previewStaleRef.current = previewStale;
  busyRef.current = busy;
  draftRef.current = draft;
  deviceConnectionRef.current = deviceConnection;
  onResetRunStateRef.current = onResetRunState;
  onLogRef.current = onLog;
  postJsonRef.current = postJsonFn;
  showAlertRef.current = showAlertFn;
  showConfirmRef.current = showConfirmFn;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (debounceTimerRef.current !== null) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
      previewAbortRef.current?.abort();
      previewAbortRef.current = null;
    };
  }, []);

  const clearDraftId = useCallback(() => {
    draftIdRef.current = "";
  }, []);

  const buildPreviewRequest = useCallback((liveDraft, liveConn) => {
    const {
      activeTool,
      textContent,
      fontSizeMm,
      effectiveTextBorder,
      canCutBorder,
      textStyleEffective,
      textOrigin,
      engraveRoute,
      uploadedImagePath,
      imageWidthMm,
      imageHeightMm,
      imageEngravingMode,
      imageMode,
      imageOrigin,
      explicitImageOrigin,
      imageExtras,
      midtoneTouched,
      uploadedGcodePath,
      selectedMaterial,
      selectedThickness,
      customParams,
      customPower,
      customFeed,
      customPasses,
      calibration,
    } = liveDraft;
    const { fillSettings, maxWidthMm, maxHeightMm, motionPayload } = calibration;

    if (
      activeTool === "text"
      && (!Number.isFinite(Number(fontSizeMm)) || Number(fontSizeMm) < 1 || Number(fontSizeMm) > 100)
    ) {
      return { error: "请输入 1 ~ 100 mm 之间的有效字高", title: "字高填写有误" };
    }

    const manual =
      activeTool === "gcode"
        ? null
        : manualParamsPayload({
            enabled: customParams,
            powerPercent: customPower,
            feedRate: customFeed,
            passes: customPasses,
          });
    if (manual?.error) {
      return { error: manual.error, title: "自定义参数不对" };
    }
    const manualField = manual ? { manual_params: manual } : {};

    if (activeTool === "text") {
      if (!String(textContent || "").trim()) {
        return { error: "请输入要雕刻的文字", title: "缺少输入", empty: true };
      }
      const borderPayload = textBorderPayload({
        ...effectiveTextBorder,
        allowCutBorder: canCutBorder,
        maxWidthMm,
        maxHeightMm,
      });
      if (borderPayload.error) {
        return { error: borderPayload.error, title: "外框设置不对" };
      }
      // 雕刻路线不随请求发送：后端按全局开关（与语音同一条），工作台只按它显示可选刻法
      const spec = resolveTextStyle(textStyleEffective);
      const fillPayload =
        engraveRoute === "image"
          ? rasterScanPayload(fillSettings)
          : fillSettingsPayload(fillSettings, {
              withFill: spec.textFill !== "outline",
              withCut: spec.laserMode === "cut",
            });
      if (fillPayload.error) {
        return {
          error: fillPayload.error,
          title:
            engraveRoute === "image"
              ? "扫描设置不对"
              : spec.laserMode === "cut"
                ? "切割或走刀设置不对"
                : "填充设置不对",
        };
      }
      return {
        endpoint: "/api/text-task/generate",
        body: {
          text: workbenchTextPayload(textContent),
          material: selectedMaterial,
          thickness_mm: Number(selectedThickness),
          font_size_mm: Number(fontSizeMm),
          laser_mode: spec.laserMode,
          engraving_mode: spec.engravingMode,
          text_fill: spec.textFill,
          origin: textOrigin,
          work_area_width_mm: maxWidthMm,
          work_area_height_mm: maxHeightMm,
          ...workbenchConnectionFields(liveConn),
          ...borderPayload,
          ...fillPayload,
          ...motionPayload,
          ...manualField,
        },
      };
    }

    if (activeTool === "image") {
      if (!uploadedImagePath) {
        return { error: "请先点击上方选择并上传一张图片", title: "缺少图片", empty: true };
      }
      const imgExtra = imageParamsPayload({
        widthMm: imageWidthMm,
        heightMm: imageHeightMm,
        imageMode,
        extras: imageExtras,
        midtoneTouched: imageEngravingMode === "outline" ? false : midtoneTouched,
        maxWidthMm: Math.max(1000, maxWidthMm),
        maxHeightMm: Math.max(1000, maxHeightMm),
      });
      if (imgExtra.error) {
        return { error: imgExtra.error, title: "图片参数填写有误" };
      }
      const scanPayload = rasterScanPayload(fillSettings);
      if (scanPayload.error) {
        return { error: scanPayload.error, title: "扫描设置不对" };
      }
      return {
        endpoint: "/api/workflow",
        body: {
          action: "preview",
          material: selectedMaterial,
          thickness_mm: Number(selectedThickness),
          source_type: "image",
          image_file: uploadedImagePath,
          laser_mode: "engrave",
          engraving_mode: imageEngravingMode === "outline" ? "outline" : "raster",
          ...(imageEngravingMode === "outline" ? {} : { defer_gcode: true }),
          // 新版创作弹层显式传 origin（后端缺省按左下角）；旧工作台不传以维持原行为
          ...(explicitImageOrigin ? { origin: imageOrigin === "center" ? "center" : "lower_left" } : {}),
          work_area_width_mm: maxWidthMm,
          work_area_height_mm: maxHeightMm,
          ...workbenchConnectionFields(liveConn),
          ...imgExtra,
          ...scanPayload,
          ...motionPayload,
          ...manualField,
        },
      };
    }

    if (activeTool === "gcode") {
      if (!uploadedGcodePath) {
        return { error: "请先选择要加工的 .gcode / .nc 文件", title: "缺少刀路文件", empty: true };
      }
      return {
        endpoint: "/api/workflow",
        body: {
          action: "preview",
          material: selectedMaterial,
          thickness_mm: Number(selectedThickness),
          source_type: "gcode",
          gcode_file: uploadedGcodePath,
          ...workbenchConnectionFields(liveConn),
          ...motionPayload,
        },
      };
    }

    return { error: "未选择有效的加工内容", title: "无法生成预览" };
  }, []);

  const generatePreview = useCallback(
    async ({
      skipUnchangedConfirm = false,
      useDraft = false,
      silentErrors = false,
      framingBusy = false,
    } = {}) => {
      const liveDraft = draftRef.current;
      const liveConn = deviceConnectionRef.current;
      if (!liveDraft) return null;

      if (!useDraft && (busyRef.current || framingBusy)) {
        onLogRef.current?.("PREVIEW", "当前正在解算或走边框，请稍候...", "warn");
        return null;
      }

      if (!skipUnchangedConfirm && workflowRef.current?.workflow_id && !previewStaleRef.current) {
        const ok = await showConfirmRef.current("当前参数没有变化且已生成过加工轨迹，确认要重新计算并覆盖吗？", {
          title: "重新生成确认",
          confirmText: "重新生成预览",
          cancelText: "保留当前结果",
        });
        if (!ok) {
          onLogRef.current?.("PREVIEW", "已保留当前轨迹与 G-code", "info");
          return null;
        }
      }

      const built = buildPreviewRequest(liveDraft, liveConn);
      if (built.error) {
        if (built.empty) {
          setPreviewError("");
          setPreviewStatus("idle");
        } else {
          setPreviewError(built.error);
          setPreviewStatus("error");
        }
        if (!silentErrors) {
          void showAlertRef.current(built.error, { title: built.title || "参数有误", tone: "warning" });
        }
        return null;
      }

      const signatureSnapshot = liveDraft.currentSignature;
      const seq = ++previewSeqRef.current;
      previewAbortRef.current?.abort();
      const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
      previewAbortRef.current = controller;

      busyRef.current = true;
      setBusy(true);
      setPreviewError("");
      setPreviewStatus("updating");
      onLogRef.current?.(
        "PREVIEW",
        `正在为 [${liveDraft.selectedMaterial} ${liveDraft.selectedThickness}mm] 解算激光加工轨迹与 G-code...`,
        "info",
      );

      const postWithDraft = async (includeReplace) => {
        const draftFields = useDraft
          ? {
              draft: true,
              ...(includeReplace && draftIdRef.current ? { replace_draft_id: draftIdRef.current } : {}),
            }
          : {};
        return postJsonRef.current(built.endpoint, { ...built.body, ...draftFields }, { signal: controller?.signal });
      };

      try {
        let res = await postWithDraft(true);
        if (!mountedRef.current || previewSeqRef.current !== seq || controller?.signal?.aborted) {
          return null;
        }

        // 草稿已被删或状态冲突时，丢掉旧草稿号重建一次；409 device_busy 绝不重试
        if (useDraft && draftIdRef.current && shouldRetryWithoutReplaceDraft(res)) {
          draftIdRef.current = "";
          res = await postWithDraft(false);
          if (!mountedRef.current || previewSeqRef.current !== seq || controller?.signal?.aborted) {
            return null;
          }
        }

        if (previewSeqRef.current === seq) {
          busyRef.current = false;
          setBusy(false);
        }

        if (res?.ok && res.data?.success) {
          const wf = res.data.result;
          if (useDraft && wf?.workflow_id) {
            draftIdRef.current = wf.draft === false ? "" : wf.workflow_id;
          } else if (!useDraft) {
            draftIdRef.current = "";
          }
          onResetRunStateRef.current?.();
          workflowRef.current = wf;
          previewSignatureRef.current = signatureSnapshot;
          setCurrentWorkflow(wf);
          setPreviewSignature(signatureSnapshot);
          setPreviewError("");
          const latestSig = draftRef.current?.currentSignature || signatureSnapshot;
          setPreviewStatus(latestSig === signatureSnapshot ? "fresh" : "pending");
          await liveDraft.assets?.hydrateGeneratedWorkflowAssets?.(wf);
          return wf;
        }

        const errText =
          (typeof res?.data?.result === "string" && res.data.result.trim()) || "预览生成失败";
        setPreviewError(errText);
        setPreviewStatus("error");
        onLogRef.current?.("PREVIEW", errText, "error");
        if (!silentErrors) {
          void showAlertRef.current(errText, { title: "预览生成失败", tone: "error" });
        }
        return null;
      } catch (e) {
        if (!mountedRef.current || previewSeqRef.current !== seq || isAbortError(e) || controller?.signal?.aborted) {
          return null;
        }
        busyRef.current = false;
        setBusy(false);
        const msg = e?.message || String(e);
        setPreviewError(`网络异常：${msg}`);
        setPreviewStatus("error");
        onLogRef.current?.("PREVIEW", `网络或内部异常: ${msg}`, "error");
        return null;
      }
    },
    [buildPreviewRequest],
  );

  // 自动草稿预览（新版创作弹层）：输入停手约 500ms 后自动调用草稿接口，期间主按钮禁点，旧响应丢弃
  const autoEnabled = Boolean(autoPreview?.enabled);
  const autoDebounceMs = Number(autoPreview?.debounceMs) > 0 ? Number(autoPreview.debounceMs) : 500;
  const autoUseDraft = autoPreview?.useDraft !== false;
  const hasDraftContent = Boolean(draft?.hasDraftContent);
  const recommendationPending = Boolean(draft?.assets?.recommendationPending);

  useEffect(() => {
    if (!autoEnabled) return undefined;

    if (debounceTimerRef.current !== null) {
      clearTimeout(debounceTimerRef.current);
      debounceTimerRef.current = null;
    }

    if (!hasDraftContent) {
      previewSeqRef.current += 1;
      previewAbortRef.current?.abort();
      previewAbortRef.current = null;
      busyRef.current = false;
      setBusy(false);
      setPreviewError("");
      setPreviewStatus("idle");
      return undefined;
    }

    // 当前签名已与落地预览一致，中止可能残留的旧请求并立即回到 fresh
    if (workflowRef.current?.workflow_id && previewSignatureRef.current === currentSignature) {
      previewSeqRef.current += 1;
      previewAbortRef.current?.abort();
      previewAbortRef.current = null;
      busyRef.current = false;
      setBusy(false);
      setPreviewError("");
      setPreviewStatus("fresh");
      return undefined;
    }

    // 输入刚变化：立刻递增序号、中止上一条在途请求并标 pending，确保从变化到新预览落地之间操作按钮全部禁用
    previewSeqRef.current += 1;
    previewAbortRef.current?.abort();
    previewAbortRef.current = null;
    busyRef.current = false;
    setBusy(false);
    setPreviewError("");
    setPreviewStatus("pending");

    // 推荐参数还没读到：先不算，否则刚出的预览会马上过期，把刚打开的确认框关掉
    if (recommendationPending) return undefined;

    debounceTimerRef.current = setTimeout(() => {
      debounceTimerRef.current = null;
      void generatePreview({
        skipUnchangedConfirm: true,
        useDraft: autoUseDraft,
        silentErrors: true,
      });
    }, autoDebounceMs);

    return () => {
      if (debounceTimerRef.current !== null) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
    };
  }, [autoEnabled, autoDebounceMs, autoUseDraft, hasDraftContent, currentSignature, recommendationPending, generatePreview]);

  // 采用调参建议、两点对位生成的新预览：都是独立的新 workflow（新 SHA），沿用原预览输入签名并在过期时拦截
  const adoptDerivedWorkflow = useCallback(
    async (workflow, label) => {
      const liveDraft = draftRef.current;
      const check = checkDerivedWorkbenchAdoption({
        workflow,
        currentWorkflow: workflowRef.current,
        previewSignature: previewSignatureRef.current,
        previewStale: previewStaleRef.current,
        label,
      });
      if (!check.ok) {
        onLogRef.current?.("PREVIEW", check.reason, "warn");
        void showAlertRef.current(check.reason, { title: "预览已过期 · 已拦截派生结果", tone: "warning" });
        return false;
      }
      const feedbackInputs = liveDraft
        ? workbenchFeedbackInputs(workflow, liveDraft.signatureInputsRef.current)
        : null;
      if (feedbackInputs && liveDraft) {
        liveDraft.setCustomParams(feedbackInputs.customParams);
        liveDraft.setCustomPower(feedbackInputs.customPower);
        liveDraft.setCustomFeed(feedbackInputs.customFeed);
        liveDraft.setCustomPasses(feedbackInputs.customPasses);
      }
      const nextSig = feedbackInputs?.signature || check.inheritedSignature;
      previewSignatureRef.current = nextSig;
      workflowRef.current = workflow;
      setPreviewSignature(nextSig);
      onResetRunStateRef.current?.();
      setCurrentWorkflow(workflow);
      setPreviewError("");
      setPreviewStatus("fresh");
      await liveDraft?.assets?.hydrateDerivedWorkflowAssets?.(workflow, label);
      return true;
    },
    [],
  );

  // 是否处于最新可操作态：必须有预览、未过期、不在更新/防抖中
  const isUpdatingPreview = busy || previewStatus === "pending" || previewStatus === "updating";
  const canActOnPreview =
    Boolean(currentWorkflow?.workflow_id)
    && !previewStale
    && !isUpdatingPreview
    && previewStatus !== "error";

  return {
    workflow: currentWorkflow,
    setWorkflow: setCurrentWorkflow,
    workflowRef,
    previewSignature,
    setPreviewSignature,
    previewSignatureRef,
    previewStale,
    previewStaleRef,
    busy,
    busyRef,
    previewStatus,
    previewError,
    isUpdatingPreview,
    canActOnPreview,
    draftIdRef,
    clearDraftId,
    generatePreview,
    adoptDerivedWorkflow,
  };
}

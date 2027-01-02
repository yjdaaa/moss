import { useCallback, useEffect, useRef, useState } from "react";
import { decideHomeMakePick, routeMakeFile } from "../engrave/makeFileRouter.js";
import { normalizeMakeTool } from "../features/home/makeBridge.js";
import { emitDeviceLog } from "../shared/device/deviceConnection.js";
import { recentTaskRecall } from "../shared/engrave/workbenchParams.js";
import { showAlert } from "../ui/appDialog.js";

/**
 * 外壳级弹层状态与跨页打开动作（创作弹层含拖入文件交接、试刻、立体看看、设备连接、认证、审批与 AI 预览）。
 */
export function useShellSheets({
  engraveRef,
  activeJobsRef,
  recentWorksRef,
  navigateRef,
  cancelStartupProbeRef,
  activateMaterials,
}) {
  const [showAuthModal, setShowAuthModal] = useState(false);
  const [showConnectionModal, setShowConnectionModal] = useState(false);
  const [drawAiSlotJump, setDrawAiSlotJump] = useState(null);
  const [makeSheet, setMakeSheet] = useState({ open: false, tool: "text" });
  const [incomingFile, setIncomingFile] = useState(null);
  const [sentDraftPaths, setSentDraftPaths] = useState({ image: "", gcode: "" });
  const incomingFileSeqRef = useRef(0);
  const [testBurnSheet, setTestBurnSheet] = useState({
    open: false,
    material: "椴木",
    thickness: "3",
    purpose: "raster",
  });
  const [twinSheetOpen, setTwinSheetOpen] = useState(false);
  const [deviceTools, setDeviceTools] = useState(false);
  const [twinSheetSource, setTwinSheetSource] = useState(null);

  const [approvalOpen, setApprovalOpen] = useState(false);
  const [approvalCount, setApprovalCount] = useState(0);
  const [pendingApprovalTargets, setPendingApprovalTargets] = useState(null);
  const [aiPreviewWaiting, setAiPreviewWaiting] = useState(0);
  const [aiPreviewReopen, setAiPreviewReopen] = useState(0);

  const clearDrawAiSlotJump = useCallback(() => setDrawAiSlotJump(null), []);
  const reopenAiPreview = useCallback(() => setAiPreviewReopen((n) => n + 1), []);

  const openConnectionModal = useCallback(() => {
    cancelStartupProbeRef.current?.();
    setShowConnectionModal(true);
  }, [cancelStartupProbeRef]);

  const openApprovals = useCallback(() => {
    if (approvalCount > 0) setApprovalOpen(true);
    else {
      void showAlert("当前没有待批准的请求。小智或局域网设备请求开始加工时，审批卡会自动弹出。", {
        title: "审批",
        tone: "info",
      });
    }
  }, [approvalCount]);

  useEffect(() => {
    const handleAuthRequired = () => setShowAuthModal(true);
    window.addEventListener("laser-auth-required", handleAuthRequired);
    return () => window.removeEventListener("laser-auth-required", handleAuthRequired);
  }, []);

  /**
   * 全站统一创作入口：直接打开 MakeSheet；传入作品/草稿时走回填再打开，只出预览绝不重发；画板作品转 /draw。
   */
  const openMake = useCallback(
    (tool, draft = null) => {
      const normalized = normalizeMakeTool(tool || draft?.source_type);
      if (normalized === "draw") {
        navigateRef.current?.("/draw");
        return;
      }
      let finalNorm = normalized;
      if (draft) {
        setSentDraftPaths({ image: "", gcode: "" });
        const recall = recentTaskRecall(draft);
        if (recall) {
          engraveRef.current?.draft?.recallFromWorkflow(recall, draft);
          if (recall.tool) finalNorm = normalizeMakeTool(recall.tool);
        }
      }
      const sheetTool = finalNorm === "gcode" ? "file" : finalNorm;
      setIncomingFile(null);
      setMakeSheet({ open: true, tool: sheetTool });
    },
    [engraveRef, navigateRef],
  );

  /**
   * 首页拖入照片或 G 码文件：按两路约定传入 `incomingFile = { seq, file, mode }`，只打开预览绝不自动开刻。
   */
  const openMakeWithFile = useCallback((file, mode) => {
    if (!file) return;
    const normalizedMode = mode === "image" ? "image" : "file";
    const seq = ++incomingFileSeqRef.current;
    setSentDraftPaths((prev) => ({
      ...prev,
      [normalizedMode === "image" ? "image" : "gcode"]: "",
    }));
    setIncomingFile({ seq, file, mode: normalizedMode });
    setMakeSheet({ open: true, tool: normalizedMode });
  }, []);

  /**
   * 首页「刻张照片 / 打开文件」直选文件后的统一分流（复用 makeFileRouter 与 incomingFile）。
   */
  const pickMakeFileFromHome = useCallback(
    (file, mode) => {
      const decision = decideHomeMakePick(file, mode);
      if (decision.action === "ignore") return;
      if (decision.action === "open_make") {
        openMakeWithFile(decision.file, decision.mode);
        return;
      }
      void routeMakeFile(decision.file, {
        mode: decision.mode,
        onNavigate: navigateRef.current,
        addLog: emitDeviceLog,
        alert: showAlert,
      });
    },
    [navigateRef, openMakeWithFile],
  );

  const markMakeDraftSent = useCallback(() => {
    const d = engraveRef.current?.draft;
    if (d?.activeTool === "image" && d.uploadedImagePath) {
      setSentDraftPaths((prev) => ({ ...prev, image: d.uploadedImagePath }));
    } else if (d?.activeTool === "gcode" && d.uploadedGcodePath) {
      setSentDraftPaths((prev) => ({ ...prev, gcode: d.uploadedGcodePath }));
    }
  }, [engraveRef]);

  const closeMakeSheet = useCallback(() => {
    setMakeSheet((prev) => ({ ...prev, open: false }));
    setIncomingFile(null);
  }, []);

  const handleResumeWork = useCallback(
    (work, progress = null) => {
      const wf = work?.workflow;
      if (!wf?.workflow_id) return;
      void engraveRef.current?.send?.resumeSend({
        workflow: wf,
        progress: progress || undefined,
        status: wf.status,
      });
    },
    [engraveRef],
  );

  const openTestBurn = useCallback(
    ({ material = "椴木", thickness = "3", purpose = "raster" } = {}) => {
      activateMaterials();
      setTestBurnSheet({
        open: true,
        material: material || "椴木",
        thickness: String(thickness || "3"),
        purpose: purpose || "raster",
      });
    },
    [activateMaterials],
  );

  const handleUseMaterial = useCallback(
    ({ material, thickness } = {}) => {
      const draftApi = engraveRef.current?.draft;
      if (material) draftApi?.setSelectedMaterial(material);
      if (thickness && thickness !== "surface") {
        draftApi?.setSelectedThickness(String(thickness));
      }
      const curTool = draftApi?.activeTool === "image" ? "image" : "text";
      setIncomingFile(null);
      setMakeSheet({ open: true, tool: curTool });
    },
    [engraveRef],
  );

  const openTwinFromMake = useCallback(
    (workflow) => {
      setDeviceTools(false);
      setTwinSheetSource(workflow || engraveRef.current?.preview?.workflow || null);
      setTwinSheetOpen(true);
    },
    [engraveRef],
  );

  const openTwinWithLatest = useCallback(() => {
    setDeviceTools(true);
    const jobs = activeJobsRef.current || [];
    const works = recentWorksRef.current || [];
    const running = jobs.find((j) => j && !j.stateUnknown && j.workflowId);
    const recent = works[0] || null;
    if (running) {
      setTwinSheetSource({ workflow_id: running.workflowId, status: "sending" });
    } else if (recent) {
      setTwinSheetSource(recent);
    } else {
      setTwinSheetSource(null);
    }
    setTwinSheetOpen(true);
  }, [activeJobsRef, recentWorksRef]);

  const handleLegacyRedirect = useCallback(
    (params) => {
      if (params?.makeTool) {
        setIncomingFile(null);
        setMakeSheet({ open: true, tool: params.makeTool === "gcode" ? "file" : params.makeTool });
      }
      if (params?.open3d) {
        openTwinWithLatest();
      }
    },
    [openTwinWithLatest],
  );

  return {
    showAuthModal,
    setShowAuthModal,
    showConnectionModal,
    setShowConnectionModal,
    openConnectionModal,
    drawAiSlotJump,
    setDrawAiSlotJump,
    clearDrawAiSlotJump,
    makeSheet,
    setMakeSheet,
    incomingFile,
    sentDraftPaths,
    openMake,
    openMakeWithFile,
    pickMakeFileFromHome,
    markMakeDraftSent,
    closeMakeSheet,
    testBurnSheet,
    setTestBurnSheet,
    openTestBurn,
    twinSheetOpen,
    setTwinSheetOpen,
    deviceTools,
    twinSheetSource,
    openTwinFromMake,
    openTwinWithLatest,
    approvalOpen,
    setApprovalOpen,
    approvalCount,
    setApprovalCount,
    pendingApprovalTargets,
    setPendingApprovalTargets,
    openApprovals,
    aiPreviewWaiting,
    setAiPreviewWaiting,
    aiPreviewReopen,
    reopenAiPreview,
    handleResumeWork,
    handleUseMaterial,
    handleLegacyRedirect,
  };
}

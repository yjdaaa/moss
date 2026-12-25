import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { FileCode, Image as ImageIcon, Move } from "lucide-react";
import { showAlert } from "../../appDialog.js";
import { formatEstimatedDuration } from "../../engrave/makeConfirmPrompt.js";
import { routeMakeFile } from "../../engrave/makeFileRouter.js";
import { useEngraveDraft } from "../../engrave/useEngraveDraft.js";
import { useEngraveFraming } from "../../engrave/useEngraveFraming.js";
import { useEngravePreview } from "../../engrave/useEngravePreview.js";
import { useEngraveSend } from "../../engrave/useEngraveSend.js";
import { useGcodeExport } from "../../engrave/useGcodeExport.js";
import { useLiveOverride } from "../../engrave/useLiveOverride.js";
import {
  canResumeJob,
  formatResumeActionLabel,
  getDryRunResumeBlockedMessage,
} from "../../estopResumeState.js";
import { formatParamSourceLabel } from "../../machineMaterials.js";
import { materialLook } from "../../materials/materialLook.js";
import { usePhoneLayout } from "../../phoneLayout.js";
import { applyFillPreset, detectFillPreset, detectImagePreset } from "../../qualityPresets.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { useDeviceConnection } from "../../useDeviceConnection.js";
import {
  WORKBENCH_TEXT_MAX_CHARS,
  WORKBENCH_TEXT_MAX_LINES,
  normalizeWorkbenchText,
  workflowMidtoneNote,
  workbenchPreviewWarnings,
  workbenchTextStats,
} from "../../workbenchParams.js";
import { Button, Group, Row, Segmented, Sheet, Stepper, Swatch, Switch, Tile } from "../../ui/index.js";
import { MakeMoreSheet } from "./MakeMoreSheet.jsx";
import { BorderPicker, MaterialPicker, OriginPicker, PowerSpeedPicker } from "./MakePickers.jsx";
import { MakePreviewStage } from "./MakePreviewStage.jsx";
import { ALLOW_NON_TEXT_CENTER_ORIGIN, resolveMakeOriginPolicy } from "./makeOriginPolicy.js";
import "./MakeSheet.css";

const TOOL_TITLES = {
  text: "写几个字",
  image: "刻张照片",
  file: "打开文件",
};

const BORDER_SUMMARY = {
  none: "不加",
  rect: "矩形",
  rounded: "圆角矩形",
  circle: "圆牌",
  ellipse: "椭圆",
};

function formatDimensions(dimensions, workflow) {
  const w = Number(dimensions?.width ?? workflow?.artifacts?.width_mm);
  const h = Number(dimensions?.height ?? workflow?.artifacts?.height_mm);
  if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return "";
  const fmt = (n) => (Math.abs(n - Math.round(n)) < 0.05 ? String(Math.round(n)) : n.toFixed(1));
  return `${fmt(w)} × ${fmt(h)} mm`;
}

function MakeSheetContent({
  open,
  tool = "text",
  onClose,
  engrave,
  connectionForm,
  connectionStatus = null,
  dryRunStatus = null,
  onNavigate = null,
  onOpenConnect = null,
  onOpenJog = null,
  onOpenTwin = null,
  onOpenAddMaterial = null,
  onLog = null,
  allowNonTextCenterOrigin = ALLOW_NON_TEXT_CENTER_ORIGIN,
}) {
  const isPhone = usePhoneLayout();
  const normalizedTool = tool === "image" ? "image" : tool === "file" ? "file" : "text";
  const mappedDraftTool = normalizedTool === "file" ? "gcode" : normalizedTool;

  const { draft, preview, framing, send, gcodeExport } = engrave;
  const {
    activeTool,
    setActiveTool,
    textContent,
    setTextContent,
    textBorder,
    setTextBorder,
    canCutBorder,
    fontSizeMm,
    setFontSizeMm,
    textStyleEffective,
    setTextStyle,
    textUsesFill,
    textIsCut,
    textOrigin,
    setTextOrigin,
    textOriginReadOnly,
    engraveRoute,
    uploadedImagePath,
    setUploadedImagePath,
    uploadedImageName,
    setUploadedImageName,
    uploadedImageThumb,
    setUploadedImageThumb,
    uploadedImageMeta,
    setUploadedImageMeta,
    imageWidthMm,
    setImageWidthMm,
    imageEngravingMode,
    setImageEngravingMode,
    imageMode,
    imageExtras,
    setImageExtra,
    applyImageQualityPreset,
    uploadedGcodePath,
    setUploadedGcodePath,
    uploadedGcodeName,
    setUploadedGcodeName,
    imageUploadSeqRef,
    gcodeUploadSeqRef,
    ownerMountedRef,
    selectedMaterial,
    setSelectedMaterial,
    selectedThickness,
    setSelectedThickness,
    customParams,
    setCustomParams,
    customPower,
    setCustomPower,
    customFeed,
    setCustomFeed,
    customPasses,
    setCustomPasses,
    offlineSd,
    calibration,
    handleFillSettingsChange,
    assets,
    hasDraftContent,
  } = draft;

  const {
    fillSettings,
    maxWidthMm,
    maxHeightMm,
    framingShape,
    saveLayerOptionsToMaterial,
  } = calibration;

  const {
    materials,
    surfaceOnlyMaterial,
    powerPercent,
    recommendedFeedRate,
    recommendedPasses,
    hasRecommendation,
    paramSource,
    bumpRecRefresh,
    previewUrl,
    gcodeText,
    timeEstimate,
    dimensions,
    fitNote,
    fillNote,
    routeNote,
  } = assets;

  const {
    workflow,
    previewStale,
    busy,
    previewStatus,
    previewError,
    isUpdatingPreview,
    canActOnPreview,
    generatePreview,
    adoptDerivedWorkflow,
  } = preview;

  const { runFraming, framingBusy } = framing;
  const { overlayStatus, sendProgress, startSend, resumeSend } = send;
  const { exportGcode, exporting } = gcodeExport;

  // 打开弹层或切换卡片入口时对齐当前工具，绝不清空未做完的草稿内容
  useEffect(() => {
    if (open && activeTool !== mappedDraftTool) {
      setActiveTool(mappedDraftTool);
    }
  }, [open, activeTool, mappedDraftTool, setActiveTool]);

  // 手机软键盘弹出时，根据 visualViewport 收缩弹层高度并把聚焦输入框滚入可视区
  const [vvHeight, setVvHeight] = useState(null);
  useEffect(() => {
    if (!open || !isPhone || typeof window === "undefined" || !window.visualViewport) {
      setVvHeight(null);
      return undefined;
    }
    const vv = window.visualViewport;
    const sync = () => {
      setVvHeight(vv.height > 0 && vv.height < window.innerHeight - 60 ? Math.round(vv.height) : null);
      const active = document.activeElement;
      if (active && (active.tagName === "TEXTAREA" || active.tagName === "INPUT")) {
        active.scrollIntoView?.({ block: "center", behavior: "nearest" });
      }
    };
    vv.addEventListener("resize", sync);
    return () => {
      vv.removeEventListener("resize", sync);
      setVvHeight(null);
    };
  }, [open, isPhone]);

  const handleInputFocus = useCallback(
    (e) => {
      if (!isPhone) return;
      const target = e.currentTarget;
      window.setTimeout(() => {
        target?.scrollIntoView?.({ block: "center", behavior: "smooth" });
      }, 120);
    },
    [isPhone],
  );

  // 小窗与二级设置面板状态
  const [activePicker, setActivePicker] = useState(null); // "mat" | "pow" | "border" | "origin" | null
  const [moreOpen, setMoreOpen] = useState(false);

  const textInputRef = useRef(null);
  const imageFileInputRef = useRef(null);
  const makeFileInputRef = useRef(null);
  const matRowRef = useRef(null);
  const powRowRef = useRef(null);
  const borderRowRef = useRef(null);
  const originRowRef = useRef(null);

  const connected = Boolean(connectionStatus?.connected);
  const isSendBusy =
    overlayStatus === "running" || overlayStatus === "sending" || overlayStatus === "preparing";
  const externalBusy = isExternalMachineBusy(connectionStatus, isSendBusy || framingBusy);
  const externalReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";
  const sdAvailable = connectionForm?.connection_mode !== "serial" && Boolean(connectionStatus?.isFluidnc);

  const originPolicy = resolveMakeOriginPolicy({
    tool: normalizedTool,
    textOrigin,
    textOriginReadOnly,
    workflowOrigin: workflow?.artifacts?.origin,
    workflowOriginNote: dimensions?.originNote || workflow?.artifacts?.origin_note || "",
    hasRegistration: Boolean(workflow?.registration),
    allowNonTextCenterOrigin,
  });

  const handleFileChange = async (file, mode) => {
    if (!file) return;
    const result = await routeMakeFile(file, {
      mode,
      uploadSeqRef: mode === "image" ? imageUploadSeqRef : gcodeUploadSeqRef,
      ownerMountedRef,
      onNavigate: (path) => {
        onClose?.("handoff");
        onNavigate?.(path);
      },
      addLog: onLog,
      alert: showAlert,
    });
    if (!result.ok) return;
    if (result.route === "image") {
      setUploadedImagePath(result.filePath);
      setUploadedImageName(result.fileName);
      setUploadedImageThumb(result.thumbUrl || "");
      setUploadedImageMeta({ sizeBytes: file.size });
    } else if (result.route === "gcode") {
      setUploadedGcodePath(result.filePath);
      setUploadedGcodeName(result.fileName);
    }
  };

  const handleSaveFillToMaterial = () =>
    saveLayerOptionsToMaterial({
      withFill: textUsesFill && !textIsCut,
      withCut: textIsCut,
      errorTitle: "设置不对",
      onMissing: () =>
        showAlert("还没读到当前材料与厚度的材料库条目，请先在材料库保存参数", {
          title: "无法保存",
          tone: "warning",
        }),
      onSaved: (msg) => {
        onLog?.("MATERIAL", msg, "ok");
        bumpRecRefresh();
      },
    });

  const matLook = materialLook(selectedMaterial);
  const paramSourceLabel = formatParamSourceLabel(paramSource);
  const powerSubtitle = customParams
    ? `自己设的：${customPower}% · ${customFeed} mm/min · ${customPasses} 遍`
    : hasRecommendation
      ? `${paramSourceLabel}：${Math.round(powerPercent)}% · ${Math.round(recommendedFeedRate)} mm/min${recommendedPasses > 1 ? ` · ${recommendedPasses} 遍` : ""}`
      : "当前厚度暂无推荐，请点这里自定义";

  const borderShape = textBorder?.shape || "none";
  const borderValueText =
    borderShape === "none"
      ? "不加"
      : `${BORDER_SUMMARY[borderShape] || borderShape}${textBorder?.double ? " · 双线" : ""}${textBorder?.cutBorder && canCutBorder ? "，切下来" : ""}`;

  const moreModified = Boolean(
    offlineSd
    || framingShape === "hull"
    || engraveRoute === "image"
    || textStyleEffective === "hatch"
    || textStyleEffective === "cut"
    || imageMode !== "auto"
    || imageExtras.passThrough
    || String(imageExtras.dotWidthMm || "").trim()
    || String(imageExtras.midtoneGamma || "").trim(),
  );

  const textStats = workbenchTextStats(textContent);
  const sizeText = formatDimensions(dimensions, workflow);
  const timeText = formatEstimatedDuration(timeEstimate || workflow?.artifacts?.time_estimate);
  const canResume =
    canActOnPreview
    && !externalBusy
    && canResumeJob(sendProgress, overlayStatus, dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined);
  const dryRunResumeBlocked = getDryRunResumeBlockedMessage(
    sendProgress,
    overlayStatus,
    dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined,
  );
  const hasFrameData = Boolean(workflow?.artifacts?.frame_mm);
  const canClickFraming = Boolean(
    connected && hasDraftContent && hasFrameData && canActOnPreview && !framingBusy && !isSendBusy && !externalBusy,
  );

  // 底栏提示文字
  const footerHint = !hasDraftContent
    ? ""
    : !connected
      ? "可以先看效果，连上雕刻机就能刻"
      : externalBusy
        ? externalReason
        : previewStatus === "error"
          ? previewError || "预览更新失败，请调整设置或重试"
          : isUpdatingPreview
            ? "正在更新预览…"
            : dryRunResumeBlocked || originPolicy.footerHint;

  // 主按钮文案与动作
  const renderPrimaryButton = () => {
    if (!hasDraftContent) {
      const label = normalizedTool === "file" ? "选择文件" : normalizedTool === "image" ? "选择照片" : "输入文字";
      const onClick = () => {
        if (normalizedTool === "file") makeFileInputRef.current?.click();
        else if (normalizedTool === "image") imageFileInputRef.current?.click();
        else textInputRef.current?.focus();
      };
      return (
        <Button variant="pri" data-testid="make-primary-btn" onClick={onClick}>
          {label}
        </Button>
      );
    }
    if (!connected) {
      return (
        <Button
          variant="pri"
          data-testid="make-primary-btn"
          onClick={() => {
            if (onOpenConnect) onOpenConnect();
            else {
              void showAlert("请先连接雕刻机并完成握手，再开始雕刻。", {
                title: "尚未连接雕刻机",
                tone: "info",
              });
            }
          }}
        >
          先连接雕刻机
        </Button>
      );
    }
    if (externalBusy) {
      return (
        <Button variant="pri" disabled data-testid="make-primary-btn">
          机器正在运行
        </Button>
      );
    }
    if (canResume) {
      return (
        <Button
          variant="pri"
          disabled={!canActOnPreview || framingBusy || isSendBusy}
          busy={isSendBusy}
          data-testid="make-primary-btn"
          onClick={() => void resumeSend()}
        >
          {formatResumeActionLabel(sendProgress)}
        </Button>
      );
    }
    return (
      <Button
        variant="pri"
        disabled={!canActOnPreview || framingBusy || isSendBusy || previewStale}
        busy={isSendBusy}
        data-testid="make-primary-btn"
        onClick={() => void startSend()}
      >
        {isSendBusy ? "正在雕刻…" : isUpdatingPreview ? "预览更新中…" : "开始雕刻"}
      </Button>
    );
  };

  const footer = (
    <div className="m-make-foot" data-testid="make-footer">
      {hasDraftContent ? (
        <div className="m-make-inf">
          <div className="m-make-inf-top">
            <b className="m-num" data-testid="make-size">
              {sizeText || (isUpdatingPreview ? "计算中…" : "—")}
            </b>
            {timeText ? (
              <span className="m-num" data-testid="make-time">
                {timeText}
              </span>
            ) : null}
          </div>
          {footerHint ? <small data-testid="make-hint">{footerHint}</small> : null}
        </div>
      ) : (
        <div className="m-make-inf" />
      )}
      <div className="m-make-btns">
        {connected && hasDraftContent && hasFrameData ? (
          <Button
            variant="sec"
            disabled={!canClickFraming}
            busy={framingBusy}
            data-testid="make-framing-btn"
            onClick={() => void runFraming()}
          >
            {isPhone ? "走边框" : "先走一圈边框"}
          </Button>
        ) : null}
        {renderPrimaryButton()}
      </div>
    </div>
  );

  const imgWidthNum = Number(imageWidthMm) > 0 ? Number(imageWidthMm) : Math.round(Number(dimensions?.width) || 60);
  const imgAutoHeight = Number(dimensions?.height) > 0 ? Math.round(Number(dimensions.height)) : Math.round(imgWidthNum * 0.75);
  const showMaterialParams = normalizedTool !== "file";
  const showLoadedGcodeMaterial = normalizedTool === "file" && Boolean(uploadedGcodePath);

  const sheetStyle = vvHeight ? { maxHeight: `${Math.max(320, vvHeight - 16)}px` } : undefined;

  return (
    <>
      <Sheet
        open={open}
        onClose={onClose}
        title={TOOL_TITLES[normalizedTool] || "写几个字"}
        size="lg"
        closeLabel="收起"
        headerRight={null}
        canClose={!isSendBusy}
        initialFocusRef={!isPhone && normalizedTool === "text" ? textInputRef : null}
        bodyClassName="m-make-sheet-body"
        footer={footer}
        style={sheetStyle}
        data-testid="make-sheet"
        data-make-tool={normalizedTool}
      >
        <div className="m-make-cols">
          <MakePreviewStage
            tool={normalizedTool}
            hasContent={hasDraftContent}
            material={selectedMaterial}
            previewUrl={previewUrl}
            workflow={workflow}
            dimensions={dimensions}
            origin={originPolicy.origin}
            previewStatus={previewStatus}
            previewError={previewError}
            isPhone={isPhone}
            onRetry={() => void generatePreview({ skipUnchangedConfirm: true, useDraft: true, silentErrors: true })}
            onOpenTwin={onOpenTwin}
            notices={{
              fitNote,
              routeNote,
              fillNote,
              midtoneNote: workflowMidtoneNote(workflow),
              warnings: workbenchPreviewWarnings(workflow),
            }}
          />

          <div className="m-make-form">
            {/* 1. 刻什么 */}
            <Group>
              {normalizedTool === "text" ? (
                <>
                  <div className="m-make-txt-wrap">
                    <textarea
                      ref={textInputRef}
                      className="m-make-txt"
                      rows={Math.min(Math.max(textStats.lines, 2), WORKBENCH_TEXT_MAX_LINES)}
                      maxLength={WORKBENCH_TEXT_MAX_CHARS}
                      placeholder="输入要刻的字，比如名字"
                      aria-label="要刻的字"
                      data-testid="make-text-input"
                      value={textContent}
                      onFocus={handleInputFocus}
                      onChange={(e) => setTextContent(normalizeWorkbenchText(e.target.value))}
                    />
                    {textStats.chars > WORKBENCH_TEXT_MAX_CHARS - 16 ? (
                      <div className="m-make-txt-meta m-num">
                        {textStats.chars} / {WORKBENCH_TEXT_MAX_CHARS} 字 · {Math.max(textStats.lines, 1)} / {WORKBENCH_TEXT_MAX_LINES} 行
                      </div>
                    ) : null}
                  </div>
                  <Row
                    title="字高"
                    trailing={
                      <Stepper
                        label="字高"
                        min={1}
                        max={100}
                        step={1}
                        unit="mm"
                        value={Number(fontSizeMm) || 12}
                        onChange={setFontSizeMm}
                      />
                    }
                  />
                  <Row
                    title="样式"
                    subtitle={
                      engraveRoute === "image"
                        ? "转图片路线固定为实心扫描"
                        : textStyleEffective === "hatch"
                          ? "当前：排线填充（可在更多设置切换）"
                          : textStyleEffective === "cut"
                            ? "当前：纯文字切穿（可在更多设置关闭）"
                            : null
                    }
                    trailing={
                      <Segmented
                        size="sm"
                        label="文字样式"
                        value={textStyleEffective === "fill" ? "fill" : textStyleEffective === "outline" ? "outline" : ""}
                        onChange={setTextStyle}
                        options={[
                          { value: "outline", label: "描边", disabled: engraveRoute === "image" },
                          { value: "fill", label: "填实" },
                        ]}
                      />
                    }
                  />
                  {textStyleEffective === "fill" && engraveRoute !== "image" ? (
                    <Row
                      title="精细程度"
                      trailing={
                        <Segmented
                          size="sm"
                          label="精细程度"
                          value={detectFillPreset(fillSettings)}
                          onChange={(key) => handleFillSettingsChange(applyFillPreset(fillSettings, key))}
                          options={[
                            { value: "fast", label: "快速" },
                            { value: "balanced", label: "均衡" },
                            { value: "fine", label: "精细" },
                          ]}
                        />
                      }
                    />
                  ) : null}
                </>
              ) : null}

              {normalizedTool === "image" ? (
                <>
                  <input
                    ref={imageFileInputRef}
                    type="file"
                    accept=".png,.jpg,.jpeg,.bmp,.gif,.webp,.svg,image/svg+xml"
                    className="m-make-file-input"
                    data-testid="make-image-file-input"
                    onChange={(e) => {
                      const f = e.target.files?.[0];
                      e.target.value = "";
                      void handleFileChange(f, "image");
                    }}
                  />
                  <Row
                    leading={
                      uploadedImageThumb ? (
                        <img src={uploadedImageThumb} alt="" className="m-make-thumb-mini" />
                      ) : null
                    }
                    tile={!uploadedImageThumb ? <Tile tone="orange" icon={<ImageIcon />} /> : null}
                    title={uploadedImageName || "选择一张照片"}
                    subtitle={
                      uploadedImagePath
                        ? uploadedImageMeta?.sizeBytes
                          ? `${Math.max(1, Math.round(uploadedImageMeta.sizeBytes / 1024))} KB`
                          : "已载入，可换一张"
                        : "PNG / JPG / BMP / WebP（SVG 转画板）"
                    }
                    value={uploadedImagePath ? "换一张" : "去选择"}
                    chevron
                    onClick={() => imageFileInputRef.current?.click()}
                  />
                  <Row
                    title="这是"
                    trailing={
                      <Segmented
                        size="sm"
                        label="图片类型"
                        value={imageEngravingMode}
                        onChange={setImageEngravingMode}
                        options={[
                          { value: "raster", label: "照片" },
                          { value: "outline", label: "线稿图标" },
                        ]}
                      />
                    }
                  />
                  <Row
                    title="成品宽度"
                    subtitle={`高度自动：${imgAutoHeight} mm`}
                    trailing={
                      <Stepper
                        label="成品宽度"
                        min={5}
                        max={maxWidthMm}
                        step={5}
                        unit="mm"
                        value={imgWidthNum}
                        onChange={(val) => setImageWidthMm(String(val))}
                      />
                    }
                  />
                  {imageEngravingMode !== "outline" && !imageExtras.passThrough ? (
                    <Row
                      title="精细程度"
                      trailing={
                        <Segmented
                          size="sm"
                          label="照片精细程度"
                          value={detectImagePreset(imageMode, imageExtras.intervalScale)}
                          onChange={applyImageQualityPreset}
                          options={[
                            { value: "fast", label: "快速" },
                            { value: "balanced", label: "均衡" },
                            { value: "fine", label: "精细" },
                          ]}
                        />
                      }
                    />
                  ) : null}
                  {imageEngravingMode !== "outline" ? (
                    <Row
                      title="黑白反过来"
                      subtitle="刻石板、玻璃时打开"
                      trailing={
                        <Switch
                          label="黑白反过来"
                          checked={Boolean(imageExtras.negative)}
                          onChange={(v) => setImageExtra("negative", v)}
                        />
                      }
                    />
                  ) : null}
                </>
              ) : null}

              {normalizedTool === "file" ? (
                <>
                  <input
                    ref={makeFileInputRef}
                    type="file"
                    accept=".svg,.dxf,.gcode,.nc,image/svg+xml"
                    className="m-make-file-input"
                    data-testid="make-open-file-input"
                    onChange={(e) => {
                      const f = e.target.files?.[0];
                      e.target.value = "";
                      void handleFileChange(f, "file");
                    }}
                  />
                  <Row
                    tile={<Tile tone="green" icon={<FileCode />} />}
                    title={uploadedGcodeName || "选择文件"}
                    subtitle={
                      uploadedGcodePath
                        ? "已载入 G 码文件，可预览并开刻"
                        : ".svg / .dxf 本地清洗转画板，.gcode / .nc 直接刻"
                    }
                    value={uploadedGcodePath ? "换一个" : "去选择"}
                    chevron
                    onClick={() => makeFileInputRef.current?.click()}
                  />
                </>
              ) : null}
            </Group>

            {/* 2. 刻在什么上 */}
            {showMaterialParams ? (
              <Group label="刻在什么上">
                <Row
                  ref={matRowRef}
                  swatch={<Swatch image={matLook.swatch} />}
                  title={selectedMaterial}
                  subtitle={surfaceOnlyMaterial ? "表面打标" : `厚度 ${selectedThickness} mm`}
                  value="换材料"
                  chevron
                  data-testid="make-row-material"
                  onClick={() => setActivePicker("mat")}
                />
                <Row
                  ref={powRowRef}
                  title="功率和速度"
                  subtitle={powerSubtitle}
                  value={customParams ? "自定义" : "自动"}
                  chevron
                  data-testid="make-row-power"
                  onClick={() => setActivePicker("pow")}
                />
              </Group>
            ) : showLoadedGcodeMaterial ? (
              <Group
                label="刻在什么上"
                note="功率和速度按 G 码文件内参数执行；选材料用于 PVC 等禁刻材料安全核验。"
              >
                <Row
                  ref={matRowRef}
                  swatch={<Swatch image={matLook.swatch} />}
                  title={selectedMaterial}
                  subtitle="用于安全核验"
                  value="换材料"
                  chevron
                  data-testid="make-row-material"
                  onClick={() => setActivePicker("mat")}
                />
              </Group>
            ) : null}

            {/* 3. 放在哪 */}
            {showMaterialParams || showLoadedGcodeMaterial ? (
              <Group label="放在哪">
                <Row
                  ref={originRowRef}
                  title="从哪里开始"
                  subtitle={originPolicy.subtitle || null}
                  value={originPolicy.valueLabel}
                  chevron={originPolicy.canChoose}
                  disabled={!originPolicy.canChoose}
                  data-testid="make-row-origin"
                  onClick={originPolicy.canChoose ? () => setActivePicker("origin") : null}
                />
                <Row
                  tile={<Tile tone="indigo" icon={<Move />} />}
                  title="移动激光头"
                  subtitle={connected ? originPolicy.footerHint : "连接雕刻机后可手动移头"}
                  chevron
                  onClick={() => {
                    if (connected) onOpenJog?.();
                    else onOpenConnect?.();
                  }}
                />
              </Group>
            ) : null}

            {/* 4. 怎么刻（外框 + 更多设置） */}
            {showMaterialParams || showLoadedGcodeMaterial ? (
              <Group>
                {normalizedTool === "text" ? (
                  <Row
                    ref={borderRowRef}
                    title="加个外框"
                    value={borderValueText}
                    chevron
                    data-testid="make-row-border"
                    onClick={() => setActivePicker("border")}
                  />
                ) : null}
                <Row
                  title="更多设置"
                  value={moreModified ? "改过" : "默认"}
                  chevron
                  data-testid="make-row-more"
                  onClick={() => setMoreOpen(true)}
                />
              </Group>
            ) : null}
          </div>
        </div>
      </Sheet>

      {/* 选项小窗 */}
      <MaterialPicker
        open={activePicker === "mat"}
        onClose={() => setActivePicker(null)}
        anchorRef={matRowRef}
        materials={materials}
        selectedMaterial={selectedMaterial}
        selectedThickness={selectedThickness}
        onSelectMaterial={(name, th) => {
          setSelectedMaterial(name);
          if (th) setSelectedThickness(th);
        }}
        onOpenAddMaterial={onOpenAddMaterial}
      />

      <PowerSpeedPicker
        open={activePicker === "pow"}
        onClose={() => setActivePicker(null)}
        anchorRef={powRowRef}
        paramSource={paramSource}
        powerPercent={powerPercent}
        recommendedFeedRate={recommendedFeedRate}
        recommendedPasses={recommendedPasses}
        customParams={customParams}
        setCustomParams={setCustomParams}
        customPower={customPower}
        setCustomPower={setCustomPower}
        customFeed={customFeed}
        setCustomFeed={setCustomFeed}
        customPasses={customPasses}
        setCustomPasses={setCustomPasses}
      />

      <BorderPicker
        open={activePicker === "border"}
        onClose={() => setActivePicker(null)}
        anchorRef={borderRowRef}
        textBorder={textBorder}
        setTextBorder={setTextBorder}
        canCutBorder={canCutBorder}
        dimensions={dimensions}
        maxWidthMm={maxWidthMm}
        maxHeightMm={maxHeightMm}
      />

      <OriginPicker
        open={activePicker === "origin"}
        onClose={() => setActivePicker(null)}
        anchorRef={originRowRef}
        origin={originPolicy.origin}
        readOnly={textOriginReadOnly}
        onSelectOrigin={(val) => void setTextOrigin(val)}
      />

      {/* 更多设置二级面板 */}
      <MakeMoreSheet
        open={moreOpen}
        onClose={() => setMoreOpen(false)}
        tool={normalizedTool}
        draft={draft}
        workflow={workflow}
        connectionForm={connectionForm}
        connectionStatus={connectionStatus}
        sdAvailable={sdAvailable}
        canExportGcode={Boolean(gcodeText || workflow?.artifacts?.gcode_file)}
        exporting={exporting}
        onExportGcode={exportGcode}
        onSaveFillToMaterial={handleSaveFillToMaterial}
        onAdoptRegistered={adoptDerivedWorkflow}
        onLog={onLog}
        disableRegistration={busy || framingBusy || externalBusy || previewStale || isSendBusy}
      />
    </>
  );
}

/** 独立挂载模式：外部未传外壳层 `engrave` 时，在内部装配完整雕刻 hooks（支持外部传入 `draft`）。 */
function StandaloneMakeSheet({
  open,
  tool,
  draft: externalDraft,
  onClose,
  connectionStatus = null,
  activeJobs = [],
  dryRunStatus = null,
  onNavigate = null,
  onOpenConnect = null,
  onOpenJog = null,
  onOpenTwin = null,
  onOpenAddMaterial = null,
  onSendStarted = null,
  onLog = null,
  debounceMs = 500,
  persistDraft = true,
  allowNonTextCenterOrigin = ALLOW_NON_TEXT_CENTER_ORIGIN,
}) {
  const { connectionMode, serialPort, baudrate, networkHost, setNetworkHost, telnetPort } = useDeviceConnection({
    numeric: true,
  });
  const deviceConnection = useMemo(
    () => ({ connectionMode, serialPort, baudrate, networkHost, telnetPort }),
    [connectionMode, serialPort, baudrate, networkHost, telnetPort],
  );
  const connectionForm = useMemo(
    () => ({
      connection_mode: connectionMode,
      port: serialPort,
      baudrate: String(baudrate),
      network_host: networkHost,
      network_telnet_port: String(telnetPort),
    }),
    [connectionMode, serialPort, baudrate, networkHost, telnetPort],
  );
  const connectionFormRef = useRef(connectionForm);
  const deviceConnectionRef = useRef(deviceConnection);
  const connectionStatusRef = useRef(connectionStatus);
  connectionFormRef.current = connectionForm;
  deviceConnectionRef.current = deviceConnection;
  connectionStatusRef.current = connectionStatus;

  const isExternalDraftController = Boolean(externalDraft && typeof externalDraft.setActiveTool === "function");
  const internalDraft = useEngraveDraft({
    connectionTarget: connectionForm,
    connectionStatus,
    networkHost,
    setNetworkHost,
    addLog: onLog,
    initialTool: tool === "file" ? "gcode" : tool,
    persist: persistDraft && !isExternalDraftController,
  });
  const draft = isExternalDraftController ? externalDraft : internalDraft;

  // 若外部传入普通草稿/回填快照（非 hook 实例），打开时按回填路径写入表单并触发自动预览
  const appliedSnapshotRef = useRef(null);
  useEffect(() => {
    if (isExternalDraftController || !externalDraft || typeof externalDraft !== "object") return;
    if (appliedSnapshotRef.current === externalDraft) return;
    appliedSnapshotRef.current = externalDraft;
    internalDraft.recallFromWorkflow(externalDraft, externalDraft.workflow || externalDraft);
  }, [externalDraft, isExternalDraftController, internalDraft]);

  const resetRunStateRef = useRef(null);
  const handleResetRunState = useCallback(() => resetRunStateRef.current?.(), []);

  const preview = useEngravePreview({
    draft,
    deviceConnection,
    onResetRunState: handleResetRunState,
    onLog,
    autoPreview: { enabled: open, debounceMs, useDraft: true },
  });

  const liveOverride = useLiveOverride({
    activeJobs,
    currentWorkflow: preview.workflow,
    connectionTarget: connectionForm,
    onLog,
  });

  const framing = useEngraveFraming({
    workflowRef: preview.workflowRef,
    previewStaleRef: preview.previewStaleRef,
    previewBusyRef: preview.busyRef,
    currentWorkflowId: preview.workflow?.workflow_id || "",
    currentSignature: draft.currentSignature,
    previewStale: preview.previewStale || preview.isUpdatingPreview,
    dimensions: draft.assets.dimensions,
    connectionFormRef,
    connectionStatusRef,
    framingShape: draft.calibration.framingShape,
    busy: preview.isUpdatingPreview,
    confirmStyle: "sheet",
    onLog,
  });

  const send = useEngraveSend({
    workflowRef: preview.workflowRef,
    setWorkflow: preview.setWorkflow,
    previewStaleRef: preview.previewStaleRef,
    previewBusyRef: preview.busyRef,
    currentWorkflowId: preview.workflow?.workflow_id || "",
    currentSignature: draft.currentSignature,
    previewStale: preview.previewStale || preview.isUpdatingPreview,
    dimensions: draft.assets.dimensions,
    timeEstimate: draft.assets.timeEstimate,
    material: draft.selectedMaterial,
    thickness: draft.selectedThickness,
    surfaceOnlyMaterial: draft.assets.surfaceOnlyMaterial,
    gcodeLineCount: draft.assets.gcodeLineCount,
    connectionFormRef,
    deviceConnectionRef,
    connectionStatusRef,
    controllerOverride: liveOverride.controllerOverride,
    onControllerOverrideChange: liveOverride.setControllerOverride,
    dryRunStatus,
    offlineSd: draft.offlineSd,
    confirmStyle: "sheet",
    onSendAccepted: (res) => {
      preview.clearDraftId();
      onSendStarted?.(res);
    },
    onLog,
  });
  resetRunStateRef.current = send.resetRunState;

  const gcodeExport = useGcodeExport({
    workflow: preview.workflow,
    gcodeText: draft.assets.gcodeText,
    ensureGcodeText: draft.assets.ensureGcodeText,
    onLog,
  });

  const engrave = useMemo(
    () => ({ draft, preview, framing, send, gcodeExport, liveOverride }),
    [draft, preview, framing, send, gcodeExport, liveOverride],
  );

  return (
    <MakeSheetContent
      open={open}
      tool={tool}
      onClose={onClose}
      engrave={engrave}
      connectionForm={connectionForm}
      connectionStatus={connectionStatus}
      dryRunStatus={dryRunStatus}
      onNavigate={onNavigate}
      onOpenConnect={onOpenConnect}
      onOpenJog={onOpenJog}
      onOpenTwin={onOpenTwin}
      onOpenAddMaterial={onOpenAddMaterial}
      onLog={onLog}
      allowNonTextCenterOrigin={allowNonTextCenterOrigin}
    />
  );
}

/**
 * 新版创作弹层（写几个字 / 刻张照片 / 打开文件）：
 * 约定接口 `{ open, tool: "text" | "image" | "file", draft, onClose }`。
 * 推荐外壳层挂载 `engrave`（`useEngraveDraft` + `useEngravePreview` + `useEngraveSend`），
 * 弹层收起卸载后，草稿、发送跟踪与急停目标都完整保留在外壳层。
 */
export function MakeSheet({
  open = false,
  tool = "text",
  draft = null,
  onClose = null,
  engrave = null,
  connectionForm = null,
  ...rest
}) {
  if (!open) return null;
  if (engrave) {
    return (
      <MakeSheetContent
        open={open}
        tool={tool}
        onClose={onClose}
        engrave={engrave}
        connectionForm={connectionForm}
        {...rest}
      />
    );
  }
  return <StandaloneMakeSheet open={open} tool={tool} draft={draft} onClose={onClose} {...rest} />;
}

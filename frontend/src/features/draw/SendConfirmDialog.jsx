import React, { useRef, useState } from "react";
import { Button, Check, DialogFrame, Row, Switch, Warn } from "../../ui/index.js";
import { readUnifiedConnection, resolveSoftLimitSendWarning } from "../../shared/device/deviceConnection.js";
import { DRAW_LAYER_SPECS, layerModeReadonlyLabel } from "./drawLayers.js";
import { buildMakeConfirmDialogOptions } from "../../engrave/makeConfirmPrompt.js";
import { drawOriginKind } from "./drawFormat.js";
import { extractUploadedAirAssistNotice, formatLayerSummaryRows, summaryDisplayWarnings } from "../../shared/engrave/jobSummaryView.js";
import { drawOriginNote } from "../../shared/device/registrationState.js";
import { useEstopAbandon } from "../../shared/job/usePageEstop.js";
import { readControllerOverride } from "../../shared/engrave/workbenchParams.js";
import { OriginBadge } from "../../ui/OriginBadge.jsx";

const layerName = (row) => DRAW_LAYER_SPECS.find(({ kind }) => kind === row.kind)?.label || row.label;

/**
 * 画板开刻确认：与开刻弹层共用 `.m-dlg.m-raised` 确认框视觉壳（`DialogFrame`）和同一字段顺序
 *（刻什么、材料、大小、时间、功率和速度、激光头位置、目标设备），另保留画板多图层清单、SD 卡开关与
 * 重复发送防呆作为附加区。默认聚焦“取消”，回车绝不开刻，按急停自动收起。
 */
export function SendConfirmDialog({
  workflow = null,
  summary,
  material = "",
  thickness = "",
  fallbackOrigin = "lower_left",
  target,
  sdAvailable = true,
  busy,
  sendAllowed = false,
  onCancel,
  onConfirm,
  requireMovedAck = false,
  startUncertain = false,
  movedAcknowledged = false,
  onMovedAckChange,
  safetyWarning,
  sendWarnings = [],
  controllerOverride,
  airAssistNotice = "",
  dryRunStatus = null,
}) {
  // 默认边传边刻；机器没插卡或固件没开脱机时，默认存卡会直接失败
  const [offlineSdChoice, setOfflineSd] = useState(false);
  const cancelBtnRef = useRef(null);
  // SD 脱机只能经网口上传；串口只能逐行发送
  const offlineSd = sdAvailable && offlineSdChoice;
  const canConfirm = !requireMovedAck || movedAcknowledged;
  const unifiedConn = safetyWarning === undefined || controllerOverride === undefined ? readUnifiedConnection() : null;
  const artifacts = workflow?.artifacts || {};
  const layers = formatLayerSummaryRows(artifacts.layers || summary?.layers);
  const origin = drawOriginKind(workflow, fallbackOrigin);

  const options = buildMakeConfirmDialogOptions({
    // 逐层清单由下面附加区单独列（带吹气和刻法），这里不重复传
    workflow: { source_type: "draw", ...workflow, artifacts: { ...artifacts, origin, layers: null } },
    material: summary?.material || material,
    thickness: summary?.thickness_mm ?? thickness,
    surfaceOnly: thickness === "surface",
    targetLabel: target,
    dimensions: { width: summary?.actual_width_mm, height: summary?.actual_height_mm },
    timeEstimate: summary?.estimated_seconds ? { estimated_seconds: summary.estimated_seconds } : null,
    forceRepeat: requireMovedAck,
    safetyWarning: safetyWarning !== undefined ? String(safetyWarning || "").trim() : resolveSoftLimitSendWarning(unifiedConn),
    sendWarnings: [
      ...summaryDisplayWarnings(summary),
      airAssistNotice || extractUploadedAirAssistNotice(workflow),
      ...(Array.isArray(sendWarnings) ? sendWarnings : []),
    ],
    controllerOverride: controllerOverride !== undefined ? controllerOverride : readControllerOverride(unifiedConn),
    dryRunStatus,
    offlineSd,
  });
  const dryRun = Boolean(dryRunStatus?.enabled);
  // 分层时没有一个统一的功率和速度，改看下方逐层清单
  const items = layers.length ? options.items.filter((item) => item.label !== "功率和速度") : options.items;

  useEstopAbandon(onCancel);
  return (
    <DialogFrame
      id="draw-confirm"
      layer="send"
      tone={options.tone}
      title={options.title}
      canClose={!busy}
      initialFocusRef={cancelBtnRef}
      onClose={onCancel}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.target !== cancelBtnRef.current) {
          e.preventDefault();
          e.stopPropagation();
        }
      }}
      footer={
        <>
          <Button ref={cancelBtnRef} variant="sec" id="draw-confirm-cancel" onClick={onCancel} disabled={busy}>
            {options.cancelText}
          </Button>
          <Button
            id="send-confirm-submit-btn"
            variant={options.danger ? "danger" : "pri"}
            onClick={() => onConfirm(offlineSd)}
            disabled={busy || !target || !sendAllowed || !canConfirm}
          >
            {busy ? "正在发送…" : offlineSd && !dryRun ? "存到 SD 卡里刻" : options.confirmText}
          </Button>
        </>
      }
    >
      <p className="m-dlg-msg">{options.message}</p>
      <div className="m-dlg-list" id="draw-confirm-items">
        {items.map((item) =>
          item.label === "激光头位置" ? (
            <div key={item.label} id="draw-confirm-origin" className="m-row">
              <span className="m-row-t">{item.label}</span>
              <span className="m-row-v m-num m-dlg-origin-val">
                <OriginBadge origin={origin} />
                {item.value}
              </span>
            </div>
          ) : (
            <div key={item.label} className="m-row">
              <span className="m-row-t">{item.label}</span>
              <span className={`m-row-v ${item.mono ? "m-mono" : "m-num"}`}>{item.value}</span>
            </div>
          ),
        )}
      </div>
      {layers.length > 0 ? (
        <div className="m-dlg-list m-dlg-layers" id="job-summary-layers" aria-label="每一层怎么刻">
          {layers.map((row) => (
            <Row
              key={row.index}
              data-layer-kind={row.kind}
              className={row.isCut ? "is-cut" : ""}
              title={`${row.index}. ${layerName(row)}${row.isCut ? "（会切穿）" : ""}`}
              subtitle={`${layerModeReadonlyLabel(row.kind, { engraveVectorStyle: row.craftLabel === "矢量填充" ? "fill" : "outline" })} · 功率 ${row.powerText} · ${row.feedText} · ${row.passesText} · 吹气 ${row.airText}`}
            />
          ))}
        </div>
      ) : null}
      <Warn id="draw-confirm-warning">
        {[workflow?.registration ? drawOriginNote(workflow) : "", options.warning.text].filter(Boolean).join("\n")}
      </Warn>
      {sdAvailable ? (
        <div className="m-dlg-list">
          <Row
            title="存到机器的 SD 卡里刻"
            subtitle="要先插好卡。电脑可以关，但停了不能接着刻"
            trailing={
              <Switch
                id="draw-confirm-sd"
                label="存到机器的 SD 卡里刻"
                checked={offlineSd}
                disabled={busy}
                onChange={setOfflineSd}
              />
            }
          />
        </div>
      ) : null}
      {requireMovedAck ? (
        <Check
          id="draw-confirm-moved"
          checked={Boolean(movedAcknowledged)}
          disabled={busy}
          onChange={(on) => onMovedAckChange?.(on)}
          label={startUncertain ? "上次可能已经刻过。我已经换了料，或挪了位置" : options.requireCheck}
        />
      ) : null}
    </DialogFrame>
  );
}

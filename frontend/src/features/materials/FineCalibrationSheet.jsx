import React, { useMemo, useRef } from "react";
import { Square } from "lucide-react";
import { kerfFromMeasurement, overscanSuggestion } from "../../calibrationWizard.js";
import { isSurfaceKey, thicknessChipLabel } from "../../materialLabState.js";
import { materialLook } from "../../materials/materialLook.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import {
  Button,
  CardBlock,
  Field,
  Group,
  PreviewBox,
  ProgressBar,
  Row,
  Sheet,
  Warn,
} from "../../ui/index.js";
import { formatEstimatedDuration } from "./useTestBurn.js";

function CalibrationDiagram({ kind, material }) {
  const look = materialLook(material);
  if (kind === "scan_offset") {
    return (
      <PreviewBox status="ready" className="m-cal-diagram-pv">
        <svg viewBox="0 0 320 120" className="m-cal-diagram-svg" role="img" aria-label="双向扫描偏移测试方块示意">
          <defs>
            <pattern id="calWoodScan" patternUnits="userSpaceOnUse" width="120" height="120">
              <image href={look.texture} width="120" height="120" preserveAspectRatio="xMidYMid slice" />
            </pattern>
          </defs>
          <rect x="8" y="10" width="304" height="100" rx="10" fill="url(#calWoodScan)" />
          {[0, 1, 2].map((i) => {
            const x = 36 + i * 94;
            return (
              <g key={i}>
                {[0, 1, 2, 3, 4, 5].map((line) => (
                  <line
                    key={line}
                    x1={x + (line % 2 === 0 ? 0 : (i + 1) * 2.5)}
                    y1={30 + line * 9}
                    x2={x + 56 + (line % 2 === 0 ? 0 : (i + 1) * 2.5)}
                    y2={30 + line * 9}
                    stroke={look.ink}
                    strokeWidth="4.5"
                    opacity="0.86"
                  />
                ))}
                <text x={x + 28} y="96" fontSize="11" textAnchor="middle" fill={look.ink} opacity="0.85">
                  速度 {i + 1}
                </text>
              </g>
            );
          })}
        </svg>
      </PreviewBox>
    );
  }
  if (kind === "overscan") {
    return (
      <PreviewBox status="ready" className="m-cal-diagram-pv">
        <svg viewBox="0 0 320 120" className="m-cal-diagram-svg" role="img" aria-label="过扫描左右两块对比示意">
          <defs>
            <pattern id="calWoodOver" patternUnits="userSpaceOnUse" width="120" height="120">
              <image href={look.texture} width="120" height="120" preserveAspectRatio="xMidYMid slice" />
            </pattern>
          </defs>
          <rect x="8" y="10" width="304" height="100" rx="10" fill="url(#calWoodOver)" />
          <rect x="44" y="28" width="94" height="50" rx="2" fill={look.ink} opacity="0.58" />
          <rect x="44" y="28" width="12" height="50" fill={look.ink} opacity="0.55" />
          <rect x="126" y="28" width="12" height="50" fill={look.ink} opacity="0.55" />
          <text x="91" y="96" fontSize="11" textAnchor="middle" fill={look.ink} opacity="0.85">
            左块：不过扫描
          </text>
          <rect x="182" y="28" width="94" height="50" rx="2" fill={look.ink} opacity="0.62" />
          <text x="229" y="96" fontSize="11" textAnchor="middle" fill={look.ink} opacity="0.85">
            右块：当前过扫描
          </text>
        </svg>
      </PreviewBox>
    );
  }
  if (kind === "kerf") {
    return (
      <PreviewBox status="ready" className="m-cal-diagram-pv">
        <svg viewBox="0 0 320 120" className="m-cal-diagram-svg" role="img" aria-label="20 mm 切缝补偿测试方块示意">
          <defs>
            <pattern id="calWoodKerf" patternUnits="userSpaceOnUse" width="120" height="120">
              <image href={look.texture} width="120" height="120" preserveAspectRatio="xMidYMid slice" />
            </pattern>
          </defs>
          <rect x="8" y="10" width="304" height="100" rx="10" fill="url(#calWoodKerf)" />
          <rect x="122" y="24" width="76" height="56" rx="2" fill="none" stroke={look.ink} strokeWidth="2.4" />
          <line x1="122" y1="92" x2="198" y2="92" stroke={look.ink} strokeWidth="1.2" opacity="0.8" />
          <text x="160" y="104" fontSize="11" textAnchor="middle" fill={look.ink} opacity="0.85">
            设计 20.00 mm · 用卡尺量实测边长
          </text>
        </svg>
      </PreviewBox>
    );
  }
  return null;
}

const SHEET_META = {
  scan_offset: {
    title: "来回对齐（扫描偏移）",
    symptom: "两行对不齐，涂满或文字边缘像锯齿一样发毛",
    how: "按几种速度各刻一个实心小方块，刻完用尺看每块左右边错开多少 mm，填进偏移表（跟机器走）。",
    genLabel: "生成方块",
  },
  overscan: {
    title: "两头多走一点（过扫描）",
    symptom: "涂满图案的左右两头颜色发黑、像黑点",
    how: "刻左右两块：左块不过扫描，右块用当前设置。如果右块两头仍发黑，加大过扫描存进材料库。",
    genLabel: "生成对比块",
  },
  kerf: {
    title: "切缝补偿",
    symptom: "切下来的零件比设计尺寸小一圈、拼插太松",
    how: "按切割参数切一个 20 mm 方块（会切穿材料），用卡尺量实际边长，软件自动算出每边切缝补偿。",
    genLabel: "生成切缝块",
  },
  time: {
    title: "预计时间校准",
    symptom: "软件估的雕刻时间和实际差得多",
    how: "正常加工完成（非取消、急停或续雕，且不少于 20 秒）会自动记录，满 2 次后用中位数自动校准。",
    genLabel: "",
  },
};

/**
 * 精细校准单病症弹层（严格走「刻 → 用尺量 → 填数」，不伪造五列挑一列）：
 * - 发送一律复用 `testBurn.confirmAndSend` 完整安全确认框（切缝明确标明“会切穿材料”）；
 * - 向导图案禁止按格选参数；结果写回图案来源条目（`patternSaveTarget`）或机器档案。
 */
export function FineCalibrationSheet({
  open = false,
  kind = "",
  onClose = null,
  material = "",
  thickness = "",
  readOnly = false,
  connectionStatus = null,
  cal,
  testBurn,
}) {
  const meta = SHEET_META[kind] || null;
  const surface = isSurfaceKey(thickness);
  const pattern = kind && kind !== "time" ? cal.matchingPatternFor(kind) : null;
  const isRunning = testBurn.running;
  const externalBusy = isExternalMachineBusy(connectionStatus, isRunning);
  const externalReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";

  const selectionRef = useRef({ material, thickness });
  selectionRef.current = { material, thickness };

  const kerfResult = useMemo(
    () => (kind === "kerf" && pattern ? kerfFromMeasurement(pattern.square_mm ?? 20, cal.kerfMeasured) : null),
    [kind, pattern, cal.kerfMeasured],
  );
  const suggestion = useMemo(
    () =>
      kind === "overscan" && pattern
        ? overscanSuggestion(pattern.pattern?.overscan_mm, { auto: pattern.pattern?.overscan_auto !== false })
        : null,
    [kind, pattern],
  );

  if (!meta) return null;

  const progressPct = (() => {
    const sent = Number(testBurn.matrixSendState?.lines_sent) || 0;
    const total = Number(testBurn.matrixSendState?.total_lines) || 0;
    return total > 0 ? Math.min(100, Math.round((sent / total) * 100)) : 0;
  })();

  const handleGenerateAndOptionallySend = async ({ sendAfter = false } = {}) => {
    const record = await cal.generatePattern(kind);
    if (record && sendAfter) {
      await testBurn.confirmAndSend({
        overrideRecord: record,
        structuredDialog: true,
        expectedSelectionRef: selectionRef,
      });
    }
  };

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title={meta.title}
      size="sm"
      data-testid="fine-cal-sheet"
      data-cal-kind={kind}
      footer={
        kind === "time" ? (
          <div className="m-mat-sheet-foot-wide">
            <Button variant="pri" onClick={() => onClose?.("done")}>
              知道了
            </Button>
          </div>
        ) : isRunning ? (
          <div className="m-mat-sheet-foot-wide">
            <Button
              variant="danger"
              icon={<Square aria-hidden="true" />}
              data-estop="true"
              aria-label="立即停止（急停 0x18）"
              onClick={testBurn.stop}
              data-testid="fine-cal-stop-btn"
            >
              立即停止
            </Button>
          </div>
        ) : (
          <div className="m-mat-sheet-foot-wide">
            <Button
              variant="sec"
              busy={testBurn.matrixBusy}
              disabled={readOnly || surface}
              onClick={() => void handleGenerateAndOptionallySend({ sendAfter: false })}
              data-testid="fine-cal-generate-btn"
            >
              {meta.genLabel}
            </Button>
            <Button
              variant="pri"
              busy={testBurn.matrixBusy}
              disabled={readOnly || surface || externalBusy || (!pattern && !material)}
              onClick={() => {
                if (pattern && !testBurn.stale) {
                  void testBurn.confirmAndSend({
                    structuredDialog: true,
                    expectedSelectionRef: selectionRef,
                  });
                } else {
                  void handleGenerateAndOptionallySend({ sendAfter: true });
                }
              }}
              data-testid="fine-cal-send-btn"
            >
              {pattern && !testBurn.stale ? "开始试刻" : "生成并试刻"}
            </Button>
          </div>
        )
      }
    >
      <div className="m-mat-stack">
        {readOnly ? (
          <Warn tone="info">当前为只读连接：只能查看说明，测试与保存请在电脑上进行。</Warn>
        ) : null}

        {kind !== "time" && surface ? (
          <Warn tone="warn" data-testid="fine-cal-surface-warn">
            「表面通用」条目没有具体厚度，不能做这项测试。请回到上一页切到一个具体厚度（如 3 mm）。
          </Warn>
        ) : null}

        {kind === "kerf" ? (
          <Warn tone="warn" title="这项测试会切穿材料">
            切缝补偿按切割参数切一个 20 mm 方块，请在材料下方垫好蜂窝板或废料底板，戴好护目镜。
          </Warn>
        ) : null}

        {externalBusy ? <Warn tone="warn">{externalReason}</Warn> : null}

        {cal.note && (cal.note.includes("失败") || cal.note.includes("有误") || !testBurn.matrixStatus || kind === "time") ? (
          <Warn tone={cal.note.includes("失败") || cal.note.includes("有误") ? "error" : "info"} data-testid="fine-cal-note">
            {cal.note}
          </Warn>
        ) : null}

        {testBurn.matrixStatus && kind !== "time" ? (
          <Warn tone={testBurn.matrixStatus.includes("失败") ? "error" : "info"} data-testid="fine-cal-burn-status">
            {testBurn.matrixStatus}
          </Warn>
        ) : null}

        <CalibrationDiagram kind={kind} material={material} />

        <Group>
          <Row title="治什么毛病" subtitle={meta.symptom} />
          <Row title="怎么做" subtitle={meta.how} />
          {kind !== "time" ? (
            <Row
              title="当前材料"
              value={`${material || "未选"} · ${thicknessChipLabel(thickness)}`}
            />
          ) : null}
          {pattern ? (
            <Row
              title="已生成测试图"
              subtitle={
                testBurn.stale
                  ? "材料或机器条件已变，发送前会重新生成"
                  : `尺寸 ${Number(pattern.width_mm || 0).toFixed(1)} × ${Number(pattern.height_mm || 0).toFixed(1)} mm · ${formatEstimatedDuration(pattern.time_estimate)}`
              }
              value={`${pattern.cell_count || pattern.cells?.length || 0} 块`}
              data-testid="fine-cal-pattern-info"
            />
          ) : null}
        </Group>

        {isRunning ? (
          <Group label="正在试刻">
            <CardBlock className="m-mat-stack">
              <div className="m-test-prg">
                <b className="m-test-prg-pct m-num">{progressPct}%</b>
                <span className="m-test-prg-sub m-num">
                  {testBurn.matrixSendState?.lines_sent || 0} / {testBurn.matrixSendState?.total_lines || 0} 行
                </span>
              </div>
              <ProgressBar value={progressPct} label="校准测试进度" />
            </CardBlock>
          </Group>
        ) : null}

        {/* 1. 来回对齐：可选速度 + 刻完按速度填错位 mm */}
        {kind === "scan_offset" ? (
          <>
            <Group label="第 1 步：要测哪些速度（可留空）">
              <CardBlock>
                <Field
                  label="测试速度（mm/min，逗号分隔）"
                  value={cal.speedsText}
                  onChange={cal.setSpeedsText}
                  placeholder="留空自动用推荐速度的 0.5 / 1 / 1.5 倍"
                  readOnly={readOnly}
                  data-testid="fine-cal-speeds-input"
                />
              </CardBlock>
            </Group>

            {pattern ? (
              <Group
                label="第 2 步：用尺量每块左右边错位并填数"
                note="来回两行都往各自前进方向拖后填正数，提前填负数，完全对齐填 0。结果存进这台机器的扫描偏移表。"
                data-testid="fine-cal-scan-measure"
              >
                <CardBlock className="m-mat-stack">
                  {(pattern.cells || []).map((cell) => (
                    <Field
                      key={cell.speed}
                      label={`速度 ${cell.speed} mm/min 的错位`}
                      type="number"
                      unit="mm"
                      step="0.01"
                      min={-2}
                      max={2}
                      readOnly={readOnly}
                      value={cal.measured[cell.speed] ?? ""}
                      onChange={(val) =>
                        cal.setMeasured((prev) => ({ ...prev, [cell.speed]: val }))
                      }
                      data-testid={`fine-cal-offset-${cell.speed}`}
                    />
                  ))}
                  <Button
                    variant="pri"
                    disabled={readOnly}
                    onClick={async () => {
                      const ok = await cal.saveScanOffsets(pattern);
                      if (ok) onClose?.("saved");
                    }}
                    data-testid="fine-cal-save-scan-btn"
                  >
                    存进扫描偏移表
                  </Button>
                </CardBlock>
              </Group>
            ) : null}
          </>
        ) : null}

        {/* 2. 两头多走一点：左右两块对比 */}
        {kind === "overscan" && pattern ? (
          <Group label="第 2 步：对比右块的两头" data-testid="fine-cal-overscan-measure">
            <CardBlock className="m-mat-stack">
              <div className="m-mat-inline-actions">
                <Button
                  variant="sec"
                  disabled={readOnly}
                  onClick={() => {
                    cal.mark("overscan", "done", "两头均匀");
                    onClose?.("saved");
                  }}
                  data-testid="fine-cal-overscan-ok-btn"
                >
                  右块两头均匀，没有发黑
                </Button>
                <Button
                  variant="sec"
                  disabled={readOnly}
                  onClick={() => {
                    cal.setOverscanAnswer("dark");
                    cal.setOverscanNext(String(suggestion?.nextMm ?? 2));
                  }}
                  data-testid="fine-cal-overscan-dark-btn"
                >
                  仍然发黑
                </Button>
              </div>
              {cal.overscanAnswer === "dark" ? (
                <div className="m-mat-stack">
                  {suggestion?.text ? <p className="m-mat-inline-note">{suggestion.text}</p> : null}
                  <Field
                    label="新的过扫描距离"
                    type="number"
                    unit="mm"
                    step="0.1"
                    min={0}
                    max={20}
                    readOnly={readOnly}
                    value={cal.overscanNext}
                    onChange={cal.setOverscanNext}
                    data-testid="fine-cal-overscan-input"
                  />
                  <Button
                    variant="pri"
                    disabled={readOnly}
                    onClick={() => void cal.saveOverscan(pattern)}
                    data-testid="fine-cal-save-overscan-btn"
                  >
                    存进材料库（涂满条目）
                  </Button>
                </div>
              ) : null}
            </CardBlock>
          </Group>
        ) : null}

        {/* 3. 切缝补偿：卡尺量切下来的 20 mm 方块 */}
        {kind === "kerf" && pattern ? (
          <Group
            label={`第 2 步：用卡尺量切下来的 ${pattern.square_mm ?? 20} mm 方块边长`}
            note="切缝宽度 = 设计 − 实测，每条边被烧掉一半，所以切缝补偿 = (设计 − 实测) ÷ 2。"
            data-testid="fine-cal-kerf-measure"
          >
            <CardBlock className="m-mat-stack">
              <Field
                label="量得的方块边长"
                type="number"
                unit="mm"
                step="0.01"
                readOnly={readOnly}
                value={cal.kerfMeasured}
                onChange={cal.setKerfMeasured}
                placeholder="例如 19.72"
                data-testid="fine-cal-kerf-input"
              />
              {kerfResult && !kerfResult.error ? (
                <p className="m-mat-inline-note m-num" data-testid="fine-cal-kerf-calc">
                  切缝宽 {kerfResult.widthMm} mm → 切缝补偿 {kerfResult.kerfMm} mm
                </p>
              ) : null}
              <Button
                variant="pri"
                disabled={readOnly}
                onClick={async () => {
                  const ok = await cal.saveKerf(pattern);
                  if (ok) onClose?.("saved");
                }}
                data-testid="fine-cal-save-kerf-btn"
              >
                保存为切缝补偿
              </Button>
            </CardBlock>
          </Group>
        ) : null}

        {/* 4. 工时校准 */}
        {kind === "time" ? (
          <Group
            label="当前校准记录"
            note="清除工时校准会清空所有机器的历史用时样本，清除前会先确认。"
            data-testid="fine-cal-time-box"
          >
            <CardBlock className="m-mat-stack">
              <p className="m-mat-inline-note">{cal.timeSummary}</p>
              {!readOnly ? (
                <div className="m-mat-inline-actions">
                  <Button
                    variant="sec"
                    size="sm"
                    onClick={() => cal.mark("time", "done")}
                  >
                    标为已知晓
                  </Button>
                  {cal.timeStatus?.targets?.length ? (
                    <Button
                      variant="danger"
                      size="sm"
                      onClick={() => void cal.resetTime()}
                      data-testid="fine-cal-reset-time-btn"
                    >
                      清除工时校准记录
                    </Button>
                  ) : null}
                </div>
              ) : null}
            </CardBlock>
          </Group>
        ) : null}
      </div>
    </Sheet>
  );
}

import React from "react";
import { FILL_GROUPING_OPTIONS, MAX_SCAN_OFFSET_ROWS, TAB_MODE_OPTIONS, normalizeFillSettings } from "../../materials/fillOptions.js";
import { Button, CardBlock, Field, Row, Segmented, Switch } from "../../../ui/index.js";
import "../../../features/make/MakeSheet.css";

/**
 * 填充、切割与走刀细项，创作弹层“更多设置”和画板“怎么刻”共用。
 * `scanOnly`（转图片逐行扫描）时只有双向、偏移与过扫描；沿轮廓填时扫描设置无效，不显示。
 */
export function FillFields({ settings, onChange, withFill = false, withCut = false, scanOnly = false, idPrefix = "make" }) {
  const s = normalizeFillSettings(settings);
  const id = (name) => `${idPrefix}-${name}`;
  const setFill = (key, value) => onChange({ ...s, [key]: value });
  const setOffsetRow = (index, key, value) =>
    setFill("scanOffsetTable", s.scanOffsetTable.map((row, i) => (i === index ? { ...row, [key]: value } : row)));
  const showScanFields = scanOnly || (withFill && s.grouping !== "contour");
  return (
    <>
      {withFill && !scanOnly ? (
        <>
          <CardBlock>
            <Segmented
              size="sm"
              id={id("fill-grouping")}
              label="填充分组"
              value={s.grouping}
              onChange={(val) => setFill("grouping", val)}
              options={FILL_GROUPING_OPTIONS.map((opt) => ({
                value: opt.value,
                label: opt.value === "all" ? "一次填完" : opt.value === "individual" ? "逐块填" : opt.value === "contour" ? "沿轮廓" : "自动最快",
              }))}
            />
          </CardBlock>
          {s.grouping !== "contour" ? (
            <>
              <div className="m-make-inline-grid">
                <Field
                  type="number"
                  id={id("fill-angle")}
                  label="扫描角度"
                  min={-360}
                  max={360}
                  unit="°"
                  value={s.angleDeg}
                  onChange={(val) => setFill("angleDeg", val)}
                />
              </div>
              <Row
                title="交叉排线"
                subtitle="再转 90° 扫一遍，更实更深"
                trailing={
                  <Switch
                    id={id("fill-cross")}
                    label="交叉排线"
                    checked={s.crossHatch}
                    onChange={(v) => setFill("crossHatch", v)}
                  />
                }
              />
            </>
          ) : null}
        </>
      ) : null}

      {withCut && !scanOnly ? (
        <>
          <div className="m-make-inline-grid">
            <Field
              type="number"
              id={id("cut-kerf")}
              label="切缝补偿"
              min={-2}
              max={2}
              unit="mm"
              step={0.01}
              value={s.kerfMm}
              onChange={(val) => setFill("kerfMm", val)}
            />
            <Field
              type="number"
              id={id("cut-overcut")}
              label="过切"
              min={0}
              max={10}
              unit="mm"
              step={0.1}
              value={s.overcutMm}
              onChange={(val) => setFill("overcutMm", val)}
            />
            <Field
              type="number"
              id={id("cut-lead-in")}
              label="引入线"
              min={0}
              max={10}
              unit="mm"
              step={0.1}
              value={s.leadInMm}
              onChange={(val) => setFill("leadInMm", val)}
            />
            <Field
              type="number"
              id={id("cut-lead-out")}
              label="引出线"
              min={0}
              max={10}
              unit="mm"
              step={0.1}
              value={s.leadOutMm}
              onChange={(val) => setFill("leadOutMm", val)}
            />
          </div>
          {(Number(s.leadInMm) || 0) > 0 || (Number(s.leadOutMm) || 0) > 0 ? (
            <CardBlock>
              <Field
                type="number"
                id={id("cut-lead-angle")}
                label="引线角度"
                min={1}
                max={90}
                unit="°"
                value={s.leadAngleDeg}
                onChange={(val) => setFill("leadAngleDeg", val)}
              />
            </CardBlock>
          ) : null}
          <Row
            title="桥位（防零件掉落）"
            trailing={
              <Segmented
                size="sm"
                id={id("cut-tab-mode")}
                label="桥位模式"
                value={s.tabMode}
                onChange={(val) => setFill("tabMode", val)}
                options={TAB_MODE_OPTIONS.map((opt) => ({
                  value: opt.value,
                  label: opt.value === "off" ? "不加" : opt.value === "count" ? "按个数" : "按间距",
                }))}
              />
            }
          />
          {s.tabMode !== "off" ? (
            <>
              <div className="m-make-inline-grid">
                {s.tabMode === "count" ? (
                  <Field
                    type="number"
                    id={id("cut-tab-count")}
                    label="每图形桥位数"
                    min={1}
                    max={100}
                    value={s.tabCount}
                    onChange={(val) => setFill("tabCount", val)}
                  />
                ) : (
                  <Field
                    type="number"
                    id={id("cut-tab-spacing")}
                    label="桥位间距"
                    min={1}
                    max={1000}
                    unit="mm"
                    value={s.tabSpacingMm}
                    onChange={(val) => setFill("tabSpacingMm", val)}
                  />
                )}
                <Field
                  type="number"
                  id={id("cut-tab-width")}
                  label="桥位宽度"
                  min={0.05}
                  max={10}
                  unit="mm"
                  step={0.05}
                  value={s.tabWidthMm}
                  onChange={(val) => setFill("tabWidthMm", val)}
                />
              </div>
              <Row
                title="内部孔不加桥位"
                trailing={
                  <Switch
                    id={id("cut-tab-skip-inner")}
                    label="内部孔不加桥位"
                    checked={s.tabsSkipInner}
                    onChange={(v) => setFill("tabsSkipInner", v)}
                  />
                }
              />
            </>
          ) : null}
        </>
      ) : null}

      {showScanFields ? (
        <>
          <Row
            title="双向扫描"
            subtitle="关闭后只单向出光，更齐但更慢"
            trailing={
              <Switch
                id={id("fill-bidirectional")}
                label="双向扫描"
                checked={s.bidirectional}
                onChange={(v) => setFill("bidirectional", v)}
              />
            }
          />
          {s.bidirectional ? (
            <CardBlock>
              <Field
                type="number"
                id={id("fill-offset")}
                label="双向扫描偏移"
                min={-2}
                max={2}
                unit="mm"
                step={0.01}
                value={s.scanOffsetMm}
                onChange={(val) => setFill("scanOffsetMm", val)}
              />
              {s.scanOffsetTable.map((row, idx) => (
                <div className="m-make-offset-row" key={idx}>
                  <Field
                    type="number"
                    placeholder="速度"
                    aria-label={`第 ${idx + 1} 行速度`}
                    value={row.speed}
                    onChange={(val) => setOffsetRow(idx, "speed", val)}
                  />
                  <Field
                    type="number"
                    placeholder="偏移 mm"
                    step={0.01}
                    aria-label={`第 ${idx + 1} 行偏移`}
                    value={row.offset}
                    onChange={(val) => setOffsetRow(idx, "offset", val)}
                  />
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() =>
                      setFill(
                        "scanOffsetTable",
                        s.scanOffsetTable.filter((_, i) => i !== idx),
                      )
                    }
                  >
                    删
                  </Button>
                </div>
              ))}
              {s.scanOffsetTable.length < MAX_SCAN_OFFSET_ROWS ? (
                <Button
                  size="sm"
                  variant="sec"
                  onClick={() => setFill("scanOffsetTable", [...s.scanOffsetTable, { speed: "", offset: "" }])}
                >
                  添加按速度偏移行
                </Button>
              ) : null}
            </CardBlock>
          ) : null}
          <Row
            title="过扫描按速度自动算"
            subtitle="每行两头关光多走一段，防线头烧深"
            trailing={
              <Switch
                id={id("fill-overscan-auto")}
                label="过扫描按速度自动算"
                checked={s.overscanAuto}
                onChange={(v) => setFill("overscanAuto", v)}
              />
            }
          />
          <CardBlock>
            {s.overscanAuto ? (
              <Field
                type="number"
                id={id("fill-accel")}
                label="机器加速度"
                min={10}
                max={100000}
                unit="mm/s²"
                placeholder="1000"
                value={s.accelerationMmS2}
                onChange={(val) => setFill("accelerationMmS2", val)}
              />
            ) : (
              <Field
                type="number"
                id={id("fill-overscan")}
                label="过扫描距离"
                min={0}
                max={20}
                unit="mm"
                step={0.1}
                value={s.overscanMm}
                onChange={(val) => setFill("overscanMm", val)}
              />
            )}
          </CardBlock>
        </>
      ) : null}

      {!scanOnly ? (
        <>
          <Row
            title="轮廓起刀点放在尖角"
            trailing={
              <Switch
                id={id("path-corners")}
                label="轮廓起刀点放在尖角"
                checked={s.preferCorners}
                onChange={(v) => setFill("preferCorners", v)}
              />
            }
          />
          <Row
            title="重复的线只刻一遍"
            trailing={
              <Switch
                id={id("path-overlaps")}
                label="重复的线只刻一遍"
                checked={s.removeOverlaps}
                onChange={(v) => setFill("removeOverlaps", v)}
              />
            }
          />
        </>
      ) : null}
    </>
  );
}

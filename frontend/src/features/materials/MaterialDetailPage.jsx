import React, { useEffect, useMemo, useRef, useState } from "react";
import { Check, ChevronRight, Grid3X3, Layers, PencilLine, Plus } from "lucide-react";
import { postJson } from "../../api/client.js";
import { showConfirm } from "../../ui/appDialog.js";
import { writeLocalSafe } from "./lab/labStorage.js";
import {
  LIBRARY_NOT_READY_REASON,
  isSurfaceKey,
  powerScaleToPercent,
  thicknessChipLabel,
} from "./materialLabState.js";
import { notifyMaterialsUpdated, thicknessesEqual } from "../../shared/materials/materialSelectState.js";
import {
  Button,
  CardBlock,
  Empty,
  Group,
  LinkButton,
  Segmented,
  Warn,
} from "../../ui/index.js";
import { MaterialRecipeSheet } from "./MaterialRecipeSheet.jsx";
import { AddThicknessSheet, MaterialManageSheet } from "./MaterialDetailSheets.jsx";
import { MaterialUseSample } from "./MaterialUseSample.jsx";
import { resolveMaterialDetailLook } from "./materialSampleLook.js";
import { buildDetailPurposeRows, sortedThicknessKeys } from "./materialHelpers.js";
import { useCurrentMachine } from "./useCurrentMachine.js";
import { useMaterialLibrary } from "./useMaterialLibrary.js";
import "./materials.css";
import "./materialDetail.css";

function readThicknessFromUrl() {
  if (typeof window === "undefined") return "";
  try {
    return new URLSearchParams(window.location.search).get("thick") || "";
  } catch {
    return "";
  }
}

function writeThicknessToUrl(thicknessKey) {
  if (typeof window === "undefined") return;
  try {
    const url = new URL(window.location.href);
    if (thicknessKey) url.searchParams.set("thick", String(thicknessKey));
    else url.searchParams.delete("thick");
    const next = `${url.pathname}${url.search}${url.hash}`;
    const current = `${window.location.pathname}${window.location.search}${window.location.hash}`;
    if (next !== current) {
      window.history.replaceState(window.history.state, "", next);
    }
  } catch {
    // 非标准 URL（如测试环境）跳过地址栏同步
  }
}

function detailHeroDescription(rows, thicknessCount, machineName = "") {
  if (thicknessCount === 0) {
    return "还没设厚度，先添加厚度或试刻一小块";
  }
  const hasMachine = rows.some((r) => r.sourceKind === "machine" || r.sourceKind === "machine_fallback");
  if (hasMachine) {
    return machineName ? `已记录「${machineName}」实测参数` : "已记录当前机器实测参数";
  }
  const hasLibrary = rows.some((r) => r.sourceKind === "library");
  if (hasLibrary) return "用的是通用推荐，建议先试刻一小块";
  return "还没试过参数，建议先试刻一小块";
}

/**
 * 材料详情页（电脑端带材质色标题卡 + 两列刻法样例图卡 + 底部两卡；手机端小图单列）：
 * - 可选 `embedded`：为真时嵌在双栏布局右栏内，不显示返回链接和外层窄页边距；
 * - 描边 / 涂满 / 照片 / 切断（表面通用不含切断）全部展示真实数据与真实来源；
 * - 点任一卡片仍打开现有 `MaterialRecipeSheet`（存给谁用绝不预选）；
 * - 完整保留只读提示、加载失败与重试、未连接实测提示、加厚度、试刻、用它刻东西、备注别名与删除。
 */
export function MaterialDetailPage({
  name = "",
  connectionStatus = null,
  embedded = false,
  hideInlineBack = false,
  onBack = null,
  onStartTestBurn = null,
  onUseMaterial = null,
  onDeleted = null,
  library: externalLibrary = null,
  machine: externalMachine = null,
}) {
  const internalMachine = useCurrentMachine(connectionStatus, { autoFetchMachines: !externalMachine });
  const machine = externalMachine || internalMachine;

  const internalLibrary = useMaterialLibrary({
    autoLoad: !externalLibrary,
    onExternalUpdate: () => {
      void machine.refreshMachines();
    },
  });
  const library = externalLibrary || internalLibrary;

  const { materials, ready, loaded, error, retrying, readOnly, retry, reload, deleteMaterial } = library;
  const materialObj = materials?.[name] || null;
  const thicknessKeys = useMemo(() => sortedThicknessKeys(materialObj), [materialObj]);

  const [selectedThickness, setSelectedThickness] = useState(() => readThicknessFromUrl());
  const prevNameRef = useRef(name);
  useEffect(() => {
    if (prevNameRef.current !== name) {
      prevNameRef.current = name;
      setSelectedThickness(readThicknessFromUrl());
    }
  }, [name]);

  const effectiveThickness = useMemo(() => {
    if (!selectedThickness) return thicknessKeys[0] || "";
    if (thicknessKeys.includes(selectedThickness)) return selectedThickness;
    const matched = thicknessKeys.find((k) => thicknessesEqual(k, selectedThickness));
    return matched || thicknessKeys[0] || "";
  }, [selectedThickness, thicknessKeys]);

  const handleSelectThickness = (nextKey) => {
    setSelectedThickness(nextKey);
    writeThicknessToUrl(nextKey);
  };

  const [editingMode, setEditingMode] = useState("");
  const [addThicknessOpen, setAddThicknessOpen] = useState(false);
  const [manageOpen, setManageOpen] = useState(false);

  const detailLook = useMemo(() => resolveMaterialDetailLook(name), [name]);
  const purposeView = useMemo(
    () =>
      buildDetailPurposeRows({
        materialsMap: materials,
        materialName: name,
        thicknessKey: effectiveThickness,
        registeredMachine: machine.registeredMachine,
      }),
    [materials, name, effectiveThickness, machine.registeredMachine],
  );

  const heroSubtitle = useMemo(
    () => detailHeroDescription(purposeView.rows, thicknessKeys.length, purposeView.machineName),
    [purposeView.rows, thicknessKeys.length, purposeView.machineName],
  );

  const handleUseMaterial = () => {
    if (name) writeLocalSafe("laser-forge-mat", name);
    if (effectiveThickness) writeLocalSafe("laser-forge-thick", effectiveThickness);
    onUseMaterial?.({ material: name, thickness: effectiveThickness });
  };

  const handleDeleteCurrentThickness = async () => {
    if (!name || !effectiveThickness || readOnly || !ready) return;
    const surface = isSurfaceKey(effectiveThickness);
    const label = thicknessChipLabel(effectiveThickness);
    const confirmed = await showConfirm(
      `确定删除「${name}」的 ${label} ${surface ? "条目" : "厚度规格"}及其下的全部参数吗？`,
      {
        title: "删除当前厚度",
        tone: "warning",
        danger: true,
        defaultFocus: "cancel",
        confirmText: "删除厚度",
        cancelText: "取消",
      },
    );
    if (!confirmed) return;

    const res = await postJson("/api/material-lab/manage", {
      action: "delete",
      material: name,
      ...(surface ? { surface: true } : { thickness_mm: Number(effectiveThickness) }),
      confirmed: true,
    });
    if (res.ok && res.data?.success) {
      notifyMaterialsUpdated();
      await reload({ material: name });
      setManageOpen(false);
    }
  };

  const handleDeleteAll = async () => {
    const outcome = await deleteMaterial(name);
    if (outcome?.ok) {
      setManageOpen(false);
      onDeleted?.(name);
      onBack?.();
    }
  };

  const showBackLink = !embedded && Boolean(onBack) && !hideInlineBack;
  const TitleTag = embedded ? "h2" : "h1";
  const singleThicknessLabel = thicknessKeys.length === 1
    ? (isSurfaceKey(thicknessKeys[0]) ? "表面" : `${thicknessKeys[0]} mm`)
    : "";

  return (
    <div
      className={`m-matd-page${embedded ? " is-embedded" : ""}`}
      data-testid="material-detail-page"
      data-material-name={name}
      data-selected-thickness={effectiveThickness}
      data-embedded={embedded ? "true" : "false"}
    >
      {showBackLink ? (
        <div className="m-matd-back-bar">
          <LinkButton back onClick={onBack} data-testid="material-detail-back">
            材料
          </LinkButton>
        </div>
      ) : null}

      {readOnly ? (
        <div className="m-mat-banner">
          <Warn tone="info">当前为只读连接：参数只能查看，修改请在电脑上进行。</Warn>
        </div>
      ) : null}

      {error ? (
        <div className="m-mat-banner">
          <Warn
            tone="error"
            title="材料库没读到"
            action={
              <Button variant="sec" size="sm" busy={retrying} onClick={() => void retry()}>
                重试
              </Button>
            }
          >
            {error}。读到之前停用保存，避免默认值盖掉已有参数。
          </Warn>
        </div>
      ) : null}

      {loaded && !error && !materialObj ? (
        <Group>
          <CardBlock>
            <Empty
              icon={<Layers />}
              title={`找不到「${name}」`}
              detail="这种材料可能已被删除或还没导入。"
              actions={
                onBack && !embedded ? (
                  <Button variant="pri" size="sm" onClick={onBack}>
                    返回材料列表
                  </Button>
                ) : null
              }
            />
          </CardBlock>
        </Group>
      ) : (
        <>
          <section
            className="m-matd-hero"
            style={{ "--m-mat-tint": detailLook.tint }}
            data-testid="material-detail-hero"
          >
            <div className="m-matd-hero-id">
              <span
                className={`m-matd-swatch${detailLook.hasTexture ? "" : " is-custom"}`}
                style={detailLook.hasTexture ? { backgroundImage: `url(${detailLook.texture})` } : undefined}
                aria-hidden="true"
                data-material-swatch-kind={detailLook.kind}
              >
                {!detailLook.hasTexture ? <Layers aria-hidden="true" /> : null}
              </span>
              <div className="m-matd-hero-meta">
                <TitleTag className="m-matd-name">{name || "未命名材料"}</TitleTag>
                <p className="m-matd-sub">{heroSubtitle}</p>
              </div>
            </div>

            <div className="m-matd-hero-ctrl">
              <div className="m-matd-th-wrap">
                {thicknessKeys.length > 1 ? (
                  <Segmented
                    label="材料厚度"
                    value={effectiveThickness}
                    onChange={handleSelectThickness}
                    options={thicknessKeys.map((key) => ({
                      value: key,
                      label: isSurfaceKey(key) ? "表面" : `${key} mm`,
                    }))}
                    data-testid="material-thickness-seg"
                  />
                ) : (
                  <span className="m-matd-th-single" data-testid="material-thickness-seg">
                    {singleThicknessLabel || "未设厚度"}
                  </span>
                )}
                {!readOnly ? (
                  <button
                    type="button"
                    className="m-mat-th-add"
                    aria-label="加一种厚度"
                    title={ready ? "加一种厚度" : LIBRARY_NOT_READY_REASON}
                    disabled={!ready}
                    onClick={() => setAddThicknessOpen(true)}
                    data-testid="material-add-thickness-btn"
                  >
                    <Plus aria-hidden="true" />
                  </button>
                ) : null}
              </div>

              <Button
                variant="pri"
                size="big"
                onClick={handleUseMaterial}
                data-testid="material-detail-use-btn"
              >
                用它刻东西
              </Button>
            </div>
          </section>

          {purposeView.headerNotice ? (
            <p className="m-matd-notice" data-testid="material-detail-notice">
              {purposeView.headerNotice}
            </p>
          ) : null}

          <section
            className="m-matd-uses"
            aria-label="不同刻法的功率和速度"
            data-testid="material-purpose-group"
          >
            {purposeView.rows.map((row) => {
              const entry = row.hasEffective ? row.effectiveEntry : null;
              const powerPct = entry ? powerScaleToPercent(entry.laser_max_power) : null;
              const speedVal = entry ? Math.round(Number(entry.feed_rate)) : null;
              const passesVal = entry ? Math.max(1, Math.round(Number(entry.passes) || 1)) : 1;
              const isMachineSource = row.sourceKind === "machine" || row.sourceKind === "machine_fallback";

              return (
                <button
                  key={row.mode}
                  type="button"
                  className="m-matd-use"
                  onClick={() => setEditingMode(row.mode)}
                  data-testid={`material-purpose-${row.mode}`}
                  data-source-kind={row.sourceKind}
                >
                  <MaterialUseSample mode={row.mode} look={detailLook} />
                  <span className="m-matd-use-body">
                    <span className="m-matd-use-head">
                      <span className="m-matd-use-title">{row.title}</span>
                      <span className="m-matd-use-desc">{row.description}</span>
                    </span>

                    <span className="m-matd-use-vals">
                      {entry ? (
                        <>
                          <span className="m-matd-metric m-num">
                            <small>功率</small>
                            {powerPct}%
                          </span>
                          <span className="m-matd-metric m-num">
                            <small>速度 mm/min</small>
                            {speedVal}
                          </span>
                          {passesVal > 1 ? (
                            <span className="m-matd-metric m-num">
                              <small>遍数</small>
                              {passesVal} 遍
                            </span>
                          ) : null}
                        </>
                      ) : (
                        <span className="m-matd-untested">没试过</span>
                      )}
                    </span>
                    {entry ? (
                      <span className={`m-matd-src${isMachineSource ? " is-ok" : ""}`}>
                        {row.sourceKind === "machine" ? <Check aria-hidden="true" /> : null}
                        {row.sourceTag}
                      </span>
                    ) : null}
                  </span>
                  <ChevronRight className="m-matd-use-chev" aria-hidden="true" />
                </button>
              );
            })}
          </section>

          <section className="m-matd-foot" aria-label="材料工具">
            <button
              type="button"
              className="m-matd-foot-btn"
              onClick={() =>
                onStartTestBurn?.({
                  material: name,
                  thickness: effectiveThickness,
                  purpose: "raster",
                })
              }
              data-testid="material-detail-test-btn"
            >
              <span className="m-matd-foot-ic" aria-hidden="true">
                <Grid3X3 />
              </span>
              <span className="m-matd-foot-txt">
                <b>试刻一小块，自动挑</b>
                <span>刻一片深浅不同的格子，拍张照就行</span>
              </span>
              <ChevronRight className="m-matd-foot-chev" aria-hidden="true" />
            </button>

            <button
              type="button"
              className="m-matd-foot-btn"
              onClick={() => setManageOpen(true)}
              data-testid="material-detail-manage-btn"
            >
              <span className="m-matd-foot-ic" aria-hidden="true">
                <PencilLine />
              </span>
              <span className="m-matd-foot-txt">
                <b>备注、别名与删除</b>
                <span>{readOnly ? "查看备注和别的叫法" : "换个你习惯的叫法"}</span>
              </span>
              <ChevronRight className="m-matd-foot-chev" aria-hidden="true" />
            </button>
          </section>
        </>
      )}

      <MaterialRecipeSheet
        open={Boolean(editingMode)}
        onClose={() => setEditingMode("")}
        materials={materials}
        materialName={name}
        thicknessKey={effectiveThickness}
        mode={editingMode || "raster"}
        machine={machine}
        libraryReady={ready}
        readOnly={readOnly}
        reloadLibrary={reload}
      />

      <AddThicknessSheet
        open={addThicknessOpen}
        onClose={() => setAddThicknessOpen(false)}
        materialName={name}
        materialObj={materialObj}
        libraryReady={ready}
        readOnly={readOnly}
        onAdded={(nextKey) => {
          handleSelectThickness(nextKey);
          void reload({ material: name, thickness: nextKey });
        }}
      />

      <MaterialManageSheet
        open={manageOpen}
        onClose={() => setManageOpen(false)}
        materials={materials}
        materialName={name}
        selectedThickness={effectiveThickness}
        thicknessCount={thicknessKeys.length}
        libraryReady={ready}
        readOnly={readOnly}
        onUpdated={() => reload({ material: name, thickness: effectiveThickness })}
        onDeleteThickness={handleDeleteCurrentThickness}
        onDeleteMaterial={handleDeleteAll}
      />
    </div>
  );
}

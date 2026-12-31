import React, { useState } from "react";
import { FolderInput, Layers, Plus, SlidersHorizontal } from "lucide-react";
import { LIBRARY_NOT_READY_REASON } from "./materialLabState.js";
import { resolveMaterialDetailLook } from "./materialSampleLook.js";
import {
  Button,
  CardBlock,
  Empty,
  Field,
  Group,
  Row,
  Spinner,
  SplitNavItem,
  SplitNavList,
  Swatch,
  Tile,
  Warn,
} from "../../ui/index.js";
import { AddMaterialSheet } from "./AddMaterialSheet.jsx";
import { MaterialIoSheet } from "./MaterialIoSheet.jsx";
import { formatThicknessSummary, resolveMaterialListSource, sortedThicknessKeys } from "./materialHelpers.js";
import { thicknessesEqual } from "../../shared/materials/materialSelectState.js";
import { useCurrentMachine } from "./useCurrentMachine.js";
import { useMaterialLibrary } from "./useMaterialLibrary.js";
import "./materials.css";

/**
 * 材料列表页：
 * - 单列模式（手机、窄窗及组件廊）：完整分组列表；
 * - 两栏左栏模式（`splitSidebar`）：搜索框、46 px 真实材质小图列表、添加、导入导出、让它刻得更准；
 * - 没读到真实材料库时，新建与导入停用，只给重试，绝不冒充材料库为空。
 */
export function MaterialsPage({
  connectionStatus = null,
  hidePageTitle = false,
  splitSidebar = false,
  activeMaterial = "",
  addSheetOpen = undefined,
  onAddSheetOpenChange = null,
  onSelectMaterial = null,
  onStartTestBurn = null,
  onOpenFineCalibration = null,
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

  const [innerAddOpen, setInnerAddOpen] = useState(false);
  const addOpen = addSheetOpen !== undefined ? Boolean(addSheetOpen) : innerAddOpen;
  const setAddOpen = (next) => {
    if (addSheetOpen === undefined) setInnerAddOpen(next);
    onAddSheetOpenChange?.(next);
  };
  const [ioOpen, setIoOpen] = useState(false);

  const {
    materials,
    ready,
    loaded,
    error,
    retrying,
    readOnly,
    searchQuery,
    setSearchQuery,
    filteredMaterials,
    retry,
    reload,
    exportLibrary,
    commitImportLibrary,
  } = library;

  const totalCount = Object.keys(materials || {}).length;
  const showSearch = totalCount > 0 || Boolean(searchQuery.trim());
  const addDisabledReason = error
    ? LIBRARY_NOT_READY_REASON
    : !loaded
      ? "正在读取材料库…"
      : "只读端不可添加材料";

  const handleOpenFineCalibration = () => {
    if (!onOpenFineCalibration) return;
    const mat = activeMaterial || "";
    let thick = "";
    if (mat && materials?.[mat]) {
      const keys = sortedThicknessKeys(materials[mat]);
      const urlThick = typeof window !== "undefined"
        ? (new URLSearchParams(window.location.search).get("thick") || "")
        : "";
      thick = (urlThick && keys.find((k) => thicknessesEqual(k, urlThick))) || keys[0] || "";
    }
    onOpenFineCalibration({ material: mat, thickness: thick });
  };

  const sheets = (
    <>
      <AddMaterialSheet
        open={addOpen}
        onClose={() => setAddOpen(false)}
        materials={materials}
        libraryReady={ready}
        readOnly={readOnly}
        onCreated={({ name }) => {
          void reload({ material: name });
          onSelectMaterial?.(name);
        }}
        onStartTestBurn={onStartTestBurn}
      />

      <MaterialIoSheet
        open={ioOpen}
        onClose={() => setIoOpen(false)}
        materials={materials}
        libraryReady={ready}
        readOnly={readOnly}
        onExport={exportLibrary}
        onCommitImport={commitImportLibrary}
      />
    </>
  );

  if (splitSidebar) {
    return (
      <div
        className="m-mat-side"
        data-testid="materials-page"
        data-library-ready={ready ? "true" : "false"}
      >
        <div className="m-mat-side-top">
          {showSearch ? (
            <div className="m-mat-side-search">
              <Field
                type="search"
                value={searchQuery}
                onChange={setSearchQuery}
                placeholder="找材料，比如松木、皮革"
                aria-label="找材料"
                data-testid="materials-search-input"
              />
            </div>
          ) : null}

          {readOnly ? (
            <div className="m-mat-side-banner">
              <Warn tone="info" data-testid="materials-readonly-note">
                当前为只读连接：添加或修改请在电脑上进行。
              </Warn>
            </div>
          ) : null}

          {error ? (
            <div className="m-mat-side-banner">
              <Warn
                tone="error"
                title="材料库没读到"
                data-testid="materials-load-error"
                action={
                  <Button
                    variant="sec"
                    size="sm"
                    busy={retrying}
                    onClick={() => void retry()}
                    data-testid="materials-load-retry"
                  >
                    重试
                  </Button>
                }
              >
                {error}。读到之前停用新建和导入（仍可导出备份）。
              </Warn>
            </div>
          ) : null}

          {machine.machinesError ? (
            <div className="m-mat-side-banner">
              <Warn tone="warn">{machine.machinesError}</Warn>
            </div>
          ) : null}
        </div>

        <SplitNavList label="材料列表" className="m-mat-side-nav" data-testid="materials-list-group">
          <div className="m-mat-side-scroll" data-testid="materials-side-scroll">
            {!ready && !loaded && !error ? (
              <div className="m-mat-side-note" role="status">
                <Spinner inline label="正在读取材料库…" />
              </div>
            ) : error ? null : totalCount === 0 ? (
              <p className="m-mat-side-note">还没有材料</p>
            ) : filteredMaterials.length === 0 ? (
              <div className="m-mat-side-empty">
                <p className="m-mat-side-note">没找到「{searchQuery.trim()}」</p>
                <Button variant="sec" size="sm" onClick={() => setSearchQuery("")}>
                  清空搜索
                </Button>
              </div>
            ) : (
              filteredMaterials.map((matName) => {
                const matObj = materials[matName];
                const look = resolveMaterialDetailLook(matName);
                const source = resolveMaterialListSource(matName, matObj, machine.registeredMachine);
                return (
                  <SplitNavItem
                    key={matName}
                    swatch={look.hasTexture ? look.swatch : null}
                    icon={look.hasTexture ? null : <Layers />}
                    title={matName}
                    subtitle={formatThicknessSummary(matObj)}
                    active={activeMaterial === matName}
                    onClick={() => onSelectMaterial?.(matName)}
                    data-testid="material-item"
                    data-material-name={matName}
                    data-material-source={source.kind}
                  />
                );
              })
            )}
          </div>

          <div className="m-mat-side-foot" data-testid="materials-side-actions">
            <SplitNavItem
              plain
              icon={<Plus />}
              title="添加一种材料"
              disabled={!ready || readOnly}
              aria-description={!ready || readOnly ? addDisabledReason : undefined}
              onClick={() => setAddOpen(true)}
              data-testid="materials-add-btn"
            />
            <SplitNavItem
              plain
              icon={<FolderInput />}
              title="导入、导出材料库"
              onClick={() => setIoOpen(true)}
              data-testid="materials-io-btn"
            />
            {onOpenFineCalibration ? (
              <SplitNavItem
                plain
                icon={<SlidersHorizontal />}
                title="让它刻得更准"
                onClick={handleOpenFineCalibration}
                data-testid="materials-fine-cal-btn"
              />
            ) : null}
          </div>
        </SplitNavList>

        {sheets}
      </div>
    );
  }

  const showEmptyAddInCard = Boolean(ready && !error && totalCount === 0 && !readOnly);

  return (
    <div className="m-mat-page" data-testid="materials-page" data-library-ready={ready ? "true" : "false"}>
      {!hidePageTitle ? (
        <header className="m-mat-head">
          <h1 className="m-mat-h1">材料</h1>
        </header>
      ) : null}

      {readOnly ? (
        <div className="m-mat-banner">
          <Warn tone="info" data-testid="materials-readonly-note">
            当前为只读连接：可以查看材料和试刻，添加或修改请在电脑上进行。
          </Warn>
        </div>
      ) : null}

      {error ? (
        <div className="m-mat-banner">
          <Warn
            tone="error"
            title="材料库没读到"
            data-testid="materials-load-error"
            action={
              <Button
                variant="sec"
                size="sm"
                busy={retrying}
                onClick={() => void retry()}
                data-testid="materials-load-retry"
              >
                重试
              </Button>
            }
          >
            {error}。读到之前停用新建和导入（仍可导出备份），避免默认值盖掉已有参数。
          </Warn>
        </div>
      ) : null}

      {machine.machinesError ? (
        <div className="m-mat-banner">
          <Warn tone="warn">{machine.machinesError}</Warn>
        </div>
      ) : null}

      {showSearch ? (
        <div className="m-mat-search">
          <Field
            type="search"
            value={searchQuery}
            onChange={setSearchQuery}
            placeholder="找材料，比如松木、皮革"
            aria-label="找材料"
            data-testid="materials-search-input"
          />
        </div>
      ) : null}

      {!error ? (
        <Group label="我的材料" data-testid="materials-list-group">
          {!ready && !loaded ? (
            <CardBlock>
              <Spinner label="正在读取材料库…" />
            </CardBlock>
          ) : totalCount === 0 ? (
            <CardBlock>
              <Empty
                icon={<Layers />}
                title="还没有材料"
                detail="添加第一种材料，或从下方导入已有材料库。"
                actions={
                  showEmptyAddInCard ? (
                    <Button
                      variant="pri"
                      size="sm"
                      onClick={() => setAddOpen(true)}
                      data-testid="materials-add-btn"
                    >
                      添加一种材料
                    </Button>
                  ) : null
                }
              />
            </CardBlock>
          ) : filteredMaterials.length === 0 ? (
            <CardBlock>
              <Empty
                icon={<Layers />}
                title={`没找到「${searchQuery.trim()}」`}
                detail="换个关键词试试，或直接添加这种新材料。"
                actions={
                  <>
                    <Button variant="sec" size="sm" onClick={() => setSearchQuery("")}>
                      清空搜索
                    </Button>
                    {!readOnly ? (
                      <Button variant="pri" size="sm" onClick={() => setAddOpen(true)}>
                        添加一种材料
                      </Button>
                    ) : null}
                  </>
                }
              />
            </CardBlock>
          ) : (
            filteredMaterials.map((matName) => {
              const matObj = materials[matName];
              const look = resolveMaterialDetailLook(matName);
              const source = resolveMaterialListSource(matName, matObj, machine.registeredMachine);
              return (
                <Row
                  key={matName}
                  swatch={look.hasTexture ? <Swatch image={look.swatch} /> : null}
                  tile={look.hasTexture ? null : <Tile tone="gray" icon={<Layers />} />}
                  title={matName}
                  subtitle={formatThicknessSummary(matObj)}
                  value={source.label}
                  chevron
                  onClick={() => onSelectMaterial?.(matName)}
                  data-testid="material-item"
                  data-material-name={matName}
                  data-material-source={source.kind}
                />
              );
            })
          )}
        </Group>
      ) : null}

      <Group>
        {!showEmptyAddInCard ? (
          <Row
            tile={<Tile tone="gray" icon={<Plus />} />}
            title="添加一种材料"
            subtitle="只要名字和厚度，功率不知道也没关系"
            chevron
            disabled={!ready || readOnly}
            disabledReason={addDisabledReason}
            onClick={() => setAddOpen(true)}
            data-testid="materials-add-btn"
          />
        ) : null}
        <Row
          tile={<Tile tone="gray" icon={<FolderInput />} />}
          title="导入、导出材料库"
          subtitle="换电脑或备份时用"
          chevron
          onClick={() => setIoOpen(true)}
          data-testid="materials-io-btn"
        />
        {onOpenFineCalibration ? (
          <Row
            tile={<Tile tone="gray" icon={<SlidersHorizontal />} />}
            title="让它刻得更准"
            subtitle="边缘发毛、两头黑点、切下来偏小，按毛病找"
            chevron
            onClick={handleOpenFineCalibration}
            data-testid="materials-fine-cal-btn"
          />
        ) : null}
      </Group>

      {sheets}
    </div>
  );
}

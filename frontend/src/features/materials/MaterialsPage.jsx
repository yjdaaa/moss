import React, { useState } from "react";
import { Folder, Layers, Plus, SlidersHorizontal } from "lucide-react";
import { LIBRARY_NOT_READY_REASON } from "../../materialLabState.js";
import { materialLook } from "../../materials/materialLook.js";
import {
  Button,
  CardBlock,
  Empty,
  Field,
  Group,
  Row,
  Swatch,
  Tile,
  Warn,
} from "../../ui/index.js";
import { AddMaterialSheet } from "./AddMaterialSheet.jsx";
import { MaterialIoSheet } from "./MaterialIoSheet.jsx";
import { formatThicknessSummary, resolveMaterialListSource } from "./materialHelpers.js";
import { useCurrentMachine } from "./useCurrentMachine.js";
import { useMaterialLibrary } from "./useMaterialLibrary.js";
import "./materials.css";

/**
 * 材料列表页（对标原型 mat.html）：
 * - 展示真实材料小样图、厚度与真实来源（这台机器试过 / 通用推荐 / 没试过）；
 * - 支持按名称和别名搜索、添加（含借用相近材料参数）、导入（先展示差异确认后再写）与导出；
 * - 没读到真实材料库时，新建与导入停用，只给重试，绝不冒充材料库为空。
 */
export function MaterialsPage({
  connectionStatus = null,
  hidePageTitle = false,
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

  const [addOpen, setAddOpen] = useState(false);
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

  return (
    <div className="m-mat-page" data-testid="materials-page" data-library-ready={ready ? "true" : "false"}>
      <header className="m-mat-head">
        {!hidePageTitle ? <h1 className="m-mat-h1">材料</h1> : null}
        <p className="m-mat-sub">软件按材料自动选功率和速度，你不用记。</p>
      </header>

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
            {error}。读到之前停用新建和导入，避免默认值盖掉已有参数。
          </Warn>
        </div>
      ) : null}

      {machine.machinesError ? (
        <div className="m-mat-banner">
          <Warn tone="warn">{machine.machinesError}</Warn>
        </div>
      ) : null}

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

      <Group label="我的材料" data-testid="materials-list-group">
        {!ready && !loaded && !error ? (
          <CardBlock>
            <Empty icon={<Layers />} title="正在读取材料库…" />
          </CardBlock>
        ) : error ? (
          <CardBlock>
            <Empty
              icon={<Layers />}
              title="暂时读不到材料列表"
              detail="点上方「重试」重新读取后再操作。"
            />
          </CardBlock>
        ) : totalCount === 0 ? (
          <CardBlock>
            <Empty
              icon={<Layers />}
              title="还没有材料"
              detail="点下面「添加一种材料」或导入已有材料库。"
              actions={
                !readOnly ? (
                  <Button variant="pri" size="sm" onClick={() => setAddOpen(true)}>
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
            const look = materialLook(matName);
            const source = resolveMaterialListSource(matName, matObj, machine.registeredMachine);
            return (
              <Row
                key={matName}
                swatch={<Swatch image={look.swatch} />}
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

      <Group>
        <Row
          tile={<Tile tone="green" icon={<Plus />} />}
          title="添加一种材料"
          subtitle="只要名字和厚度，功率不知道也没关系"
          chevron
          disabled={!ready || readOnly}
          disabledReason={!ready ? LIBRARY_NOT_READY_REASON : "只读端不可添加材料"}
          onClick={() => setAddOpen(true)}
          data-testid="materials-add-btn"
        />
        <Row
          tile={<Tile tone="gray" icon={<Folder />} />}
          title="导入、导出材料库"
          subtitle="换电脑或备份时用"
          chevron
          onClick={() => setIoOpen(true)}
          data-testid="materials-io-btn"
        />
        {onOpenFineCalibration ? (
          <Row
            tile={<Tile tone="indigo" icon={<SlidersHorizontal />} />}
            title="让它刻得更准"
            subtitle="边缘发毛、两头黑点、切下来偏小，按毛病找"
            chevron
            onClick={onOpenFineCalibration}
            data-testid="materials-fine-cal-btn"
          />
        ) : null}
      </Group>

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
    </div>
  );
}

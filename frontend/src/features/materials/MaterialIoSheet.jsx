import React, { useMemo, useRef, useState } from "react";
import { Download, Upload } from "lucide-react";
import { showConfirm } from "../../ui/appDialog.js";
import { LIBRARY_NOT_READY_REASON, unwrapImportedMaterialLibrary } from "./materialLabState.js";
import {
  Button,
  CardBlock,
  Chip,
  Group,
  Row,
  Segmented,
  Sheet,
  Tile,
  Warn,
} from "../../ui/index.js";
import { diffImportedMaterialLibrary } from "./useMaterialLibrary.js";

/**
 * 导入、导出材料库弹层（对标原型 mat/io + 已拍板取舍）：
 * - 导出材料库存为 JSON 文件（只读端也可导出）；
 * - 导入时先解析并清晰列出将新增、覆盖（以及替换时移除）哪些材料，用户确认后再写入。
 */
export function MaterialIoSheet({
  open = false,
  onClose = null,
  materials = {},
  libraryReady = true,
  readOnly = false,
  onExport = null,
  onCommitImport = null,
}) {
  const fileInputRef = useRef(null);
  const [pendingImport, setPendingImport] = useState(null);
  const [importMode, setImportMode] = useState("merge");
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState(null);

  const diff = useMemo(
    () => (pendingImport ? diffImportedMaterialLibrary(materials, pendingImport.library, importMode) : null),
    [materials, pendingImport, importMode],
  );

  const resetState = () => {
    setPendingImport(null);
    setImportMode("merge");
    setBusy(false);
    setFeedback(null);
  };

  const handleClose = (reason) => {
    if (busy) return;
    resetState();
    onClose?.(reason);
  };

  const handleFileChange = (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    setFeedback(null);
    const reader = new FileReader();
    reader.onload = () => {
      try {
        const parsed = JSON.parse(String(reader.result || ""));
        const unwrapped = unwrapImportedMaterialLibrary(parsed);
        if (unwrapped.error) {
          setFeedback({ tone: "error", text: unwrapped.error });
          return;
        }
        setPendingImport({
          fileName: file.name,
          library: unwrapped.library,
          materialCount: unwrapped.materialCount,
        });
        setImportMode("merge");
      } catch (err) {
        setFeedback({
          tone: "error",
          text: `文件不是有效的 JSON：${err instanceof Error ? err.message : String(err)}`,
        });
      }
    };
    reader.onerror = () => {
      setFeedback({ tone: "error", text: "读取本地 JSON 文件失败" });
    };
    reader.readAsText(file);
  };

  const handleConfirmImport = async () => {
    if (!pendingImport || !libraryReady || readOnly || busy) return;
    if (importMode === "replace") {
      const confirmed = await showConfirm(
        `确定用「${pendingImport.fileName}」替换整个材料库吗？当前库中未包含在该文件里的 ${diff?.removed?.length || 0} 种材料将被清空。`,
        {
          title: "确认替换整个材料库",
          tone: "warning",
          danger: true,
          defaultFocus: "cancel",
          confirmText: "替换整个材料库",
          cancelText: "取消",
        },
      );
      if (!confirmed) return;
    }

    setBusy(true);
    setFeedback(null);
    try {
      const outcome = await onCommitImport?.({
        library: pendingImport.library,
        importMode,
        materialCount: pendingImport.materialCount,
      });
      if (outcome?.ok) {
        setPendingImport(null);
        setFeedback({ tone: "info", text: outcome.message || "材料库已导入并刷新。" });
      } else {
        setFeedback({ tone: "error", text: outcome?.error || "导入失败" });
      }
    } finally {
      setBusy(false);
    }
  };

  const canImport = libraryReady && !readOnly;

  return (
    <Sheet
      open={open}
      onClose={handleClose}
      title="导入、导出材料库"
      size="sm"
      canClose={!busy}
      headerLeft={null}
      data-testid="material-io-sheet"
      footer={
        pendingImport ? (
          <div className="m-mat-sheet-foot">
            <Button variant="sec" disabled={busy} onClick={() => setPendingImport(null)}>
              取消导入
            </Button>
            <Button
              variant={importMode === "replace" ? "danger" : "pri"}
              busy={busy}
              disabled={!canImport}
              onClick={() => void handleConfirmImport()}
              data-testid="material-import-confirm-btn"
            >
              {importMode === "replace" ? "确认替换整个库" : "确认合并导入"}
            </Button>
          </div>
        ) : null
      }
    >
      <div className="m-mat-stack">
        {feedback ? (
          <Warn tone={feedback.tone === "error" ? "error" : "info"} data-testid="material-io-feedback">
            {feedback.text}
          </Warn>
        ) : null}

        {readOnly ? (
          <Warn tone="info">当前为只读连接，可以导出备份；导入请在电脑上进行。</Warn>
        ) : !libraryReady ? (
          <Warn tone="warn">{LIBRARY_NOT_READY_REASON}</Warn>
        ) : null}

        <Group>
          <Row
            tile={<Tile tone="gray" icon={<Download />} />}
            title="导出材料库"
            subtitle="存成一个 JSON 文件，换电脑或备份时用"
            trailing={
              <Button
                variant="sec"
                size="sm"
                disabled={busy}
                onClick={() => void onExport?.()}
                data-testid="material-export-btn"
              >
                导出
              </Button>
            }
          />
          <Row
            tile={<Tile tone="gray" icon={<Upload />} />}
            title="导入材料库"
            subtitle="先让你看会新增和覆盖哪些材料，确认后再写入"
            disabled={!canImport}
            disabledReason={!libraryReady ? LIBRARY_NOT_READY_REASON : "只读端不可导入"}
            trailing={
              <>
                <Button
                  variant="sec"
                  size="sm"
                  disabled={!canImport || busy}
                  onClick={() => fileInputRef.current?.click()}
                  data-testid="material-import-pick-btn"
                >
                  选文件
                </Button>
                <input
                  ref={fileInputRef}
                  type="file"
                  accept=".json,application/json"
                  disabled={!canImport || busy}
                  onChange={handleFileChange}
                  className="m-mat-hidden-file"
                  data-testid="material-import-file-input"
                />
              </>
            }
          />
        </Group>

        {pendingImport && diff ? (
          <Group
            label={`待确认：「${pendingImport.fileName}」（共 ${diff.totalIncoming} 种材料）`}
            data-testid="material-import-preview"
          >
            <CardBlock className="m-mat-stack">
              <Segmented
                label="导入方式"
                value={importMode}
                onChange={setImportMode}
                options={[
                  { value: "merge", label: "合并到现有库（推荐）" },
                  { value: "replace", label: "替换整个库" },
                ]}
              />

              <div data-testid="material-import-added">
                <p className="m-mat-inline-note">
                  会新增（{diff.added.length} 种）：{diff.added.length === 0 ? "无" : ""}
                </p>
                {diff.added.length > 0 ? (
                  <div className="m-mat-diff-list">
                    {diff.added.map((name) => (
                      <Chip key={name} tone="ok">{name}</Chip>
                    ))}
                  </div>
                ) : null}
              </div>

              <div data-testid="material-import-updated">
                <p className="m-mat-inline-note">
                  会覆盖已有材料（{diff.updated.length} 种）：{diff.updated.length === 0 ? "无" : ""}
                </p>
                {diff.updated.length > 0 ? (
                  <div className="m-mat-diff-list">
                    {diff.updated.map((name) => (
                      <Chip key={name} tone="warn">{name}</Chip>
                    ))}
                  </div>
                ) : null}
              </div>

              {importMode === "replace" ? (
                <div data-testid="material-import-removed">
                  <Warn tone="warn">
                    替换模式会清空当前库中未包含在导入文件里的 {diff.removed.length} 种材料
                    {diff.removed.length > 0 ? `：${diff.removed.join("、")}` : "。"}
                  </Warn>
                </div>
              ) : null}
            </CardBlock>
          </Group>
        ) : null}
      </div>
    </Sheet>
  );
}

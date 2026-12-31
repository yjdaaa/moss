import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import { notifyMaterialsUpdated, subscribeMaterialsUpdated } from "../../shared/materials/materialSelectState.js";
import { exportFile } from "../../shared/lib/saveFile.js";
import { buildMaterialDeletePayload } from "../../shared/materials/materialPayloads.js";

/**
 * 对比当前材料库与待导入材料库，给出将新增、更新与替换移除的材料名清单。
 * 供新版导入页在确认前展示真实影响。
 */
export function diffImportedMaterialLibrary(currentMaterials = {}, importedLibrary = {}, importMode = "merge") {
  const current = currentMaterials && typeof currentMaterials === "object" ? currentMaterials : {};
  const incoming = importedLibrary?.materials && typeof importedLibrary.materials === "object"
    ? importedLibrary.materials
    : {};
  const added = [];
  const updated = [];
  for (const name of Object.keys(incoming)) {
    if (Object.prototype.hasOwnProperty.call(current, name)) {
      updated.push(name);
    } else {
      added.push(name);
    }
  }
  const removed = importMode === "replace"
    ? Object.keys(current).filter((name) => !Object.prototype.hasOwnProperty.call(incoming, name))
    : [];
  return {
    added,
    updated,
    removed,
    totalIncoming: Object.keys(incoming).length,
  };
}

/**
 * 按关键字过滤材料名（同时匹配材料名与别名，不区分大小写）。
 */
export function filterMaterialsByQuery(materials = {}, query = "") {
  const names = Object.keys(materials || {});
  const needle = String(query ?? "").trim().toLowerCase();
  if (!needle) return names;
  return names.filter((name) => {
    if (name.toLowerCase().includes(needle)) return true;
    const aliasList = materials[name]?.aliases;
    return Array.isArray(aliasList) && aliasList.some((a) => String(a).toLowerCase().includes(needle));
  });
}

/**
 * 材料库加载、重试、订阅、搜索与导入导出 hook（material.md §3.3）。
 * - `bootstrapSeqRef` 丢弃迟到的旧响应；
 * - 没读到真实材料库（`!ready`）时，调用方必须停用新建、导入与保存，只给重试；
 * - 所有外部回调通过 ref 持有，防止调用方传内联函数引发无限重渲染。
 */
export function useMaterialLibrary({
  onBootstrapped = null,
  onExternalUpdate = null,
  autoLoad = true,
} = {}) {
  const [materials, setMaterials] = useState({});
  const [sourcePath, setSourcePath] = useState("");
  const [searchQuery, setSearchQuery] = useState("");
  const [error, setError] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [retrying, setRetrying] = useState(false);

  const ready = loaded && !error;
  const readOnly = isReadOnlyReferenceClient();

  const mountedRef = useRef(true);
  const bootstrapSeqRef = useRef(0);
  const onBootstrappedRef = useRef(onBootstrapped);
  const onExternalUpdateRef = useRef(onExternalUpdate);
  onBootstrappedRef.current = onBootstrapped;
  onExternalUpdateRef.current = onExternalUpdate;

  const reload = useCallback(async (preferred = {}) => {
    const seq = ++bootstrapSeqRef.current;
    const res = await getJson("/v1/material-lab/bootstrap", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
    if (!mountedRef.current || seq !== bootstrapSeqRef.current) return null;
    if (res.ok && res.data?.success) {
      setError("");
      setLoaded(true);
      const result = res.data.result || {};
      const nextSourcePath = result.source_path || "";
      const mats = result.materials?.materials || {};
      setSourcePath(nextSourcePath);
      setMaterials(mats);
      onBootstrappedRef.current?.(mats, preferred, result);
      return mats;
    }
    setError(`材料库读取失败：${res.data?.result || `HTTP ${res.status || 0}`}`);
    return null;
  }, []);

  const retry = useCallback(async () => {
    setRetrying(true);
    try {
      return await reload();
    } finally {
      if (mountedRef.current) setRetrying(false);
    }
  }, [reload]);

  useEffect(() => {
    mountedRef.current = true;
    if (autoLoad) {
      void reload();
    }
    const unsubscribe = subscribeMaterialsUpdated(() => {
      void reload();
      onExternalUpdateRef.current?.();
    });
    return () => {
      mountedRef.current = false;
      unsubscribe();
    };
  }, [autoLoad, reload]);

  const exportLibrary = useCallback(async () => {
    try {
      const res = await getJson("/api/material-lab/export");
      if (res.ok && res.data?.success) {
        const blob = new Blob([JSON.stringify(res.data.result?.library || {}, null, 2)], {
          type: "application/json",
        });
        const saved = await exportFile(blob, "lasergrbl_materials.json", "材料库 ");
        if (!saved.path && !saved.cancelled) {
          showAlert("材料库已导出（见浏览器下载）", { title: "导出完成", tone: "success" });
        }
        return { ok: true, saved };
      }
      const msg = res.data?.result || "读取材料库失败";
      showAlert(msg, { title: "导出失败", tone: "error" });
      return { ok: false, error: msg };
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      showAlert(msg, { title: "导出异常", tone: "error" });
      return { ok: false, error: msg };
    }
  }, []);

  /**
   * 写入已解析并经用户确认的导入材料库（供新旧两版共用）。
   */
  const commitImportLibrary = useCallback(
    async ({ library, importMode = "merge", materialCount = 0 } = {}) => {
      if (!ready || readOnly) {
        return { ok: false, error: "当前不可写入材料库" };
      }
      const res = await postJson("/api/material-lab/manage", {
        action: "import",
        import_mode: importMode,
        library_json: library,
      });
      if (res.ok && res.data?.success) {
        notifyMaterialsUpdated();
        await reload();
        const message = importMode === "merge"
          ? `材料库已成功合并导入（共合入 ${materialCount} 种材料）。`
          : "材料库已整库替换并刷新。";
        return { ok: true, message };
      }
      return {
        ok: false,
        error: res.data?.result || "参数或材料安全校验未通过",
      };
    },
    [ready, readOnly, reload],
  );

  /**
   * 删除整项材料（先确认，不可逆）。
   */
  const deleteMaterial = useCallback(
    async (materialName) => {
      const trimmedName = String(materialName || "").trim();
      if (!trimmedName || !ready || readOnly) return { ok: false, cancelled: true };
      const confirmed = await showConfirm(
        `确定要删除材料「${trimmedName}」吗？它的全部厚度与通用推荐参数都会移除，此操作不可恢复。`,
        {
          title: "删除材料",
          tone: "warning",
          danger: true,
          defaultFocus: "cancel",
          confirmText: "删除材料",
          cancelText: "取消",
        },
      );
      if (!confirmed) return { ok: false, cancelled: true };

      const res = await postJson("/api/material-lab/manage", buildMaterialDeletePayload(trimmedName));
      if (res.ok && res.data?.success) {
        notifyMaterialsUpdated();
        await reload();
        return { ok: true };
      }
      const msg = res.data?.result || res.data?.detail || "删除材料失败";
      showAlert(msg, { title: "删除失败", tone: "error" });
      return { ok: false, error: msg };
    },
    [ready, readOnly, reload],
  );

  const filteredMaterials = useMemo(
    () => filterMaterialsByQuery(materials, searchQuery),
    [materials, searchQuery],
  );

  return useMemo(
    () => ({
      materials,
      sourcePath,
      loaded,
      ready,
      error,
      retrying,
      readOnly,
      searchQuery,
      setSearchQuery,
      filteredMaterials,
      reload,
      retry,
      exportLibrary,
      commitImportLibrary,
      deleteMaterial,
    }),
    [
      materials,
      sourcePath,
      loaded,
      ready,
      error,
      retrying,
      readOnly,
      searchQuery,
      filteredMaterials,
      reload,
      retry,
      exportLibrary,
      commitImportLibrary,
      deleteMaterial,
    ],
  );
}

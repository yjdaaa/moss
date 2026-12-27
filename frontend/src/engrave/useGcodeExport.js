import { useCallback, useRef, useState } from "react";
import { showAlert } from "../ui/appDialog.js";
import { exportFile } from "../shared/lib/saveFile.js";

/**
 * 导出当前 G-code 刀路 Hook：
 * - `exportInFlightRef` 防止连点重入；
 * - 统一走 `saveFile.js::exportFile`（禁用 `<a download>`）；未加载全文时按需经 `ensureGcodeText` 懒拉取。
 */
export function useGcodeExport({
  workflow = null,
  gcodeText = "",
  ensureGcodeText = null,
  onLog = null,
  exportFileFn = exportFile,
  showAlertFn = showAlert,
} = {}) {
  const [exporting, setExporting] = useState(false);
  const exportInFlightRef = useRef(false);

  const latestRef = useRef({ workflow, gcodeText, ensureGcodeText, onLog, exportFileFn, showAlertFn });
  latestRef.current = { workflow, gcodeText, ensureGcodeText, onLog, exportFileFn, showAlertFn };

  const exportGcode = useCallback(async () => {
    if (exportInFlightRef.current) return null;
    exportInFlightRef.current = true;
    setExporting(true);
    try {
      const { workflow: wf, gcodeText: loaded, ensureGcodeText: ensure, onLog: log, exportFileFn: doExport } =
        latestRef.current;
      const text = loaded || (typeof ensure === "function" ? await ensure() : "");
      if (!text) return null;
      const rawName = wf?.artifacts?.gcode_file || `${wf?.workflow_id || "toolpath"}.gcode`;
      const filename = String(rawName).split(/[\\/]/).pop() || "toolpath.gcode";
      const blob = new Blob([text], { type: "text/plain;charset=utf-8" });
      const saved = await doExport(blob, filename, "G-code 刀路");
      if (!saved?.cancelled) {
        log?.("EXPORT", `已导出 G-code 刀路文件: ${saved?.path || filename}`, "ok");
      }
      return saved;
    } catch (e) {
      const msg = e?.message || String(e);
      latestRef.current.onLog?.("EXPORT", `导出 G-code 失败: ${msg}`, "error");
      void latestRef.current.showAlertFn(`导出失败：${msg}`, { title: "导出失败", tone: "error" });
      return null;
    } finally {
      exportInFlightRef.current = false;
      setExporting(false);
    }
  }, []);

  return {
    exportGcode,
    exporting,
  };
}

import React, { useEffect, useState } from "react";
import { FolderOpen, FolderSearch, RotateCcw } from "lucide-react";
import { FoldHeader } from "../../ui/FoldHeader.jsx";
import { Button, Check, Warn } from "../../ui/index.js";
import { showAlert } from "../../ui/appDialog.js";
import { tauriInvoke } from "../../shared/lib/saveFile.js";
import { shouldShowExportSettings } from "../../shared/lib/exportSettings.js";
import "./settings-sections.css";

/**
 * 偏好设置 → “导出”分区（技术书 §9.7.2）。只在 Windows / 桌面版 Tauri 中显示；
 * Android 与普通浏览器不显示（保存位置分别由系统、浏览器决定）。
 * 目录只能经系统文件夹选择框修改，不提供手输路径。
 */
export function ExportSettingsSection() {
  if (!shouldShowExportSettings()) return null;
  return <ExportSettingsPanel />;
}

function ExportSettingsPanel() {
  const invoke = tauriInvoke();
  const [view, setView] = useState(null);
  const [busy, setBusy] = useState(false);

  const run = async (command, args) => {
    setBusy(true);
    try {
      const next = await invoke(command, args);
      if (next) setView(next);
      return next;
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "导出设置失败", tone: "error" });
      return null;
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void run("get_export_settings");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const openFolder = async () => {
    try {
      await invoke("open_export_dir");
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "无法打开文件夹", tone: "error" });
    }
  };

  const exportSummary = !view
    ? "读取中…"
    : `${view.dir ? view.effective_dir : "默认下载文件夹"}${view.ask_each_time ? " · 每次询问" : ""}`;

  return (
    <div className="m-ui m-card m-fold m-settings-card">
      <FoldHeader variant="section" id="settings-export" icon={FolderOpen} title="导出" summary={exportSummary} defaultOpen={false} />
      <div className="m-settings-body">
        <p className="m-settings-desc">
          画板 PNG、场景 JSON、G-code 下载、材料库导出都会保存到这里。不影响运行数据目录。
        </p>

        <div className="m-export-path-box">
          <span className="m-settings-address-label">{view?.dir ? "当前导出目录" : "默认：下载文件夹"}</span>
          <span className="m-mono m-settings-address-val">{view?.effective_dir || "读取中…"}</span>
        </div>

        {view && !view.available && (
          <Warn tone="warn">
            目录当前不可用（可能已换电脑、已拔出或无写入权限），导出时会请你重新选择
          </Warn>
        )}

        <div className="m-settings-row">
          <Button
            size="sm"
            variant="sec"
            icon={<FolderSearch aria-hidden="true" />}
            disabled={busy}
            onClick={() => run("pick_export_dir")}
          >
            选择文件夹…
          </Button>
          <Button
            size="sm"
            variant="sec"
            icon={<RotateCcw aria-hidden="true" />}
            disabled={busy || !view?.dir}
            onClick={() => run("reset_export_dir")}
          >
            恢复默认
          </Button>
          <Button
            size="sm"
            variant="sec"
            icon={<FolderOpen aria-hidden="true" />}
            disabled={busy || !view || !view.available}
            onClick={openFolder}
          >
            打开文件夹
          </Button>
        </div>

        <Check
          checked={Boolean(view?.ask_each_time)}
          disabled={busy || !view}
          onChange={(checked) => run("set_export_ask_each_time", { enabled: checked })}
          label="每次导出时询问保存位置"
        />
      </div>
    </div>
  );
}

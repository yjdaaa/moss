import { useState } from "react";
import { showAlert } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { voiceErrorText } from "../../../shared/voice/voiceState.js";
export function useDiagnosticsExport() {
  const [exporting, setExporting] = useState(false);
  const [notice, setNotice] = useState("");
  const exportBundle = async () => {
    setExporting(true);
    setNotice("");
    try {
      const result = await voiceApi.diagnosticsExport();
      if (result?.saved) setNotice(`诊断包已保存：${result.file_name}（${result.events} 条事件，${Math.ceil((result.bytes || 0) / 1024)} KB）`);
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "导出诊断包失败", tone: "error" });
    } finally {
      setExporting(false);
    }
  };

  return { exporting, notice, exportBundle };
}

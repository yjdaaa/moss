import React, { useState } from "react";
import { X } from "lucide-react";
import { Button, Warn } from "../../../ui/index.js";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { formatBytes, isAudioCppTtsModel, localModelView, voiceErrorText } from "../../../shared/voice/voiceState.js";
import "./builtinModels.css";

// 「下载并启用」（n254）：下完自动切换由后端负责，关掉弹窗或离开页面都不影响；这里只发起、显示和取消。

/** 状态里这个模型的最新一份（含下载进度）。 */
export function liveModel(status, id) {
  return (status?.local?.models || []).find((item) => item?.id === id) || null;
}

/** 看图模型与可直接选用的本地合成模型才有「下载并启用」；声音克隆还要先上传录音。 */
export function canEnableAfterDownload(model) {
  return model?.kind === "vision" || (model?.kind === "tts" && !isAudioCppTtsModel(model));
}

/** `kind`（`vision` / `tts`）正等着下完启用的那一项；没有时为 `null`。 */
export function waitingEnable(status, kind) {
  const task = status?.local?.enable_after_download?.[kind];
  return task?.state === "waiting" ? task : null;
}

/** 确认后下载，下完自动启用；已在下载的只补上「下完启用」。合成模型可带音色。 */
export async function downloadAndEnable({ model, speaker, speakerName = "", setStatus }) {
  const name = speakerName ? `${model.label} · ${speakerName}` : model.label;
  const downloading = localModelView(model).canCancel;
  const step = model.runtime_missing && !downloading
    ? "模型已下载，还要补齐推理组件。"
    : `下载大小 ${formatBytes(model.size)}${downloading ? "，正在下载" : ""}。`;
  const ok = await showConfirm(
    `${step}完成后自动换成它，离开这个页面也会继续。中途改选了别的，就按后来选的。`,
    { title: `下载并启用「${name}」？`, confirmText: "下载并启用" },
  );
  if (!ok) return;
  try {
    setStatus(await voiceApi.localDownload(model.id, { enable: true, speaker }));
  } catch (error) {
    await showAlert(voiceErrorText(error), { title: `没有开始下载「${name}」`, tone: "error" });
  }
}

/** 下载中的进度与取消；等着自动启用时一并说明。 */
export function DownloadProgress({ status, model, setStatus }) {
  const [cancelling, setCancelling] = useState(false);
  const waiting = waitingEnable(status, model.kind)?.model_id === model.id;
  const cancel = async () => {
    setCancelling(true);
    try {
      setStatus(await voiceApi.localCancel(model.id));
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "取消下载失败", tone: "error" });
    } finally {
      setCancelling(false);
    }
  };
  return (
    <span className="m-vm-inline" data-local-progress={model.id}>
      <span className="m-vm-muted" role="status">
        {localModelView(model).text}{waiting ? " · 下载完自动启用" : ""}
      </span>
      <Button variant="ghost" size="sm" icon={<X size={12} aria-hidden="true" />} disabled={cancelling} onClick={() => void cancel()}>
        取消
      </Button>
    </span>
  );
}

/** 没能自动启用时说明原因；`kind` 为 `vision` 或 `tts`。 */
export function EnableStoppedNote({ status, kind }) {
  const task = status?.local?.enable_after_download?.[kind];
  if (task?.state !== "stopped") return null;
  return (
    <Warn tone="warn" data-enable-stopped={kind}>
      没有自动启用「{liveModel(status, task.model_id)?.label || task.model_id}」：{task.message}
    </Warn>
  );
}

/** 模型页顶部：正在等下载的那几项。 */
export function EnableWaitingLines({ status, setStatus }) {
  return ["vision", "tts"].map((kind) => {
    const model = liveModel(status, waitingEnable(status, kind)?.model_id);
    return model && (
      <div key={kind} className="m-vm-inline" data-enable-waiting={kind}>
        <span>{model.label}</span>
        <DownloadProgress status={status} model={model} setStatus={setStatus} />
      </div>
    );
  });
}

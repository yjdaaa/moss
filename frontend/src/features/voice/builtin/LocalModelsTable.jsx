import React from "react";
import { Download, Trash2, Volume2, X } from "lucide-react";
import { Button, LinkButton, ProgressBar } from "../../../ui/index.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import {
  formatBytes,
  isAudioCppTtsModel,
  isRecommendedLocalModel,
  localModelView,
} from "../../../shared/voice/voiceState.js";
import { focusMixSelect } from "./shared.js";
import { kindLabel } from "./useLocalModelsManager.js";
import "./builtinModels.css";

const TONE_MAP = { ok: "is-ok", info: "is-info", warn: "is-warn", bad: "is-bad", off: "" };

/** 本地模型平铺表（版本三）：清晰展示安装状态、大小、下载进度与操作按钮。 */
export function LocalModelsTable({
  rows,
  tableId,
  form,
  local,
  fallbackTtsModel,
  isModelChosen,
  modelLocked,
  onOpenVoices,
  onActivate,
  onPickFallback,
  onDownload,
  onCancel,
  onRepairRuntime,
  onDelete,
}) {
  return (
    <div className="m-vm-table-wrap" id={tableId}>
      <table className="m-vm-table">
        <thead>
          <tr>
            <th>模型</th>
            <th>用途</th>
            <th>大小</th>
            <th>状态</th>
            <th>操作</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((model) => {
            const view = localModelView(model);
            const chosen = isModelChosen(model);
            const isTts = model.kind === "tts";
            const isJev = model.kind === "jev";
            const isFallback = isTts && !form.tts && fallbackTtsModel?.id === model.id;
            const canSetFallback =
              isTts
              && !form.tts
              && Boolean(model.installed)
              && (!isAudioCppTtsModel(model) || Boolean(local.tts_clone_ref?.configured))
              && fallbackTtsModel?.id !== model.id;
            const canSwitchVad = model.kind === "vad" && Boolean(model.installed) && !chosen;
            const canActivate =
              Boolean(model.installed && !model.runtime_missing && !chosen)
              && (model.kind === "asr" || model.kind === "tts" || model.kind === "jev");

            const metaParts = [
              model.note,
              model.streaming ? "边说边识别" : "",
              isJev ? (model.id === "laya_multilingual" ? "需 Python 环境" : "免 Python") : "",
            ].filter(Boolean);
            const showInstalledPlain = !chosen && model.installed && !model.runtime_missing && view.percent === null;

            return (
              <tr key={model.id} id={`voice-local-row-${model.id}`} data-model-kind={model.kind} className={chosen ? "is-chosen" : undefined}>
                <td>
                  <div className="m-vm-inline">
                    {isTts && !isAudioCppTtsModel(model) ? (
                      <button
                        type="button"
                        className="m-vm-model-trigger"
                        data-tts-voices-trigger={model.id}
                        onClick={() => onOpenVoices(model)}
                        title="点击查看支持的语言包、全部音色并试听本机缓存语音"
                        id={`voice-local-tts-open-${model.id}`}
                      >
                        <b>{model.label}</b>
                        <span className="m-vm-voice-link">
                          <Volume2 size={12} aria-hidden="true" />
                          试听音色
                        </span>
                      </button>
                    ) : (
                      <b>{model.label}</b>
                    )}
                    {isRecommendedLocalModel(model.kind, model.id) ? (
                      <span className="m-vm-tag is-ok" id={`voice-local-recommended-${model.id}`}>
                        推荐
                      </span>
                    ) : isFallback ? (
                      <span className="m-vm-tag is-info">云端备用</span>
                    ) : null}
                  </div>
                  {metaParts.length > 0 ? <div className="m-vm-muted">{metaParts.join(" · ")}</div> : null}
                </td>
                <td className="m-vm-muted">{kindLabel(model.kind)}</td>
                <td className="m-mono m-vm-muted">{formatBytes(model.size)}</td>
                <td>
                  {chosen && model.installed && !model.runtime_missing ? (
                    <span className="m-vm-tag is-ok">{kindLabel(model.kind)}在用</span>
                  ) : showInstalledPlain ? (
                    <span className="m-vm-muted">{view.text}</span>
                  ) : (
                    <span className={`m-vm-tag ${TONE_MAP[view.tone] || ""}`}>{view.text}</span>
                  )}
                  {view.detail ? <div className="m-vm-bad">{view.detail}</div> : null}
                  {view.percent !== null ? (
                    <div className="m-vm-progress-gap">
                      <ProgressBar value={view.percent} label={`${model.label} 下载进度`} />
                    </div>
                  ) : null}
                </td>
                <td>
                  <div className="m-vm-actions">
                    {canSwitchVad ? (
                      <LinkButton
                        onClick={() => focusMixSelect("vad")}
                        title="拾音判停用哪个，在本页顶部「对话流程（5 步）」第 1 步的下拉框里选"
                        id={`voice-local-use-vad-${model.id}`}
                      >
                        去顶部选用
                      </LinkButton>
                    ) : null}
                    {canActivate ? (
                      <Button
                        variant="sec"
                        size="sm"
                        disabled={modelLocked(model.id)}
                        onClick={() => void onActivate(model)}
                        id={`voice-local-activate-${model.id}`}
                      >
                        使用这个模型
                      </Button>
                    ) : null}
                    {canSetFallback ? (
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={modelLocked(model.id)}
                        onClick={() => void onPickFallback(model)}
                        id={`voice-local-fallback-${model.id}`}
                        title="只在顶部语音合成用云端、云端出错时才用这个本地模型顶替"
                      >
                        设为云端备用
                      </Button>
                    ) : null}
                    {model.runtime_missing && !view.canCancel ? (
                      <Button
                        variant="sec"
                        size="sm"
                        disabled={modelLocked(model.id)}
                        onClick={() => void onRepairRuntime(model)}
                      >
                        准备推理组件
                      </Button>
                    ) : null}
                    {view.canDownload ? (
                      <Button
                        variant="sec"
                        size="sm"
                        icon={<Download size={12} aria-hidden="true" />}
                        disabled={modelLocked(model.id)}
                        onClick={() => void onDownload(model)}
                        id={`voice-local-download-${model.id}`}
                      >
                        下载
                      </Button>
                    ) : null}
                    {view.canCancel ? (
                      <Button
                        variant="ghost"
                        size="sm"
                        icon={<X size={12} aria-hidden="true" />}
                        disabled={modelLocked(model.id)}
                        onClick={() => void onCancel(model)}
                        id={`voice-local-cancel-${model.id}`}
                      >
                        取消
                      </Button>
                    ) : null}
                    {view.canDelete ? (
                      <Button
                        variant="ghost"
                        size="sm"
                        icon={<Trash2 size={12} aria-hidden="true" />}
                        disabled={modelLocked(model.id)}
                        onClick={() => void onDelete(model)}
                        id={`voice-local-delete-${model.id}`}
                      >
                        删除
                      </Button>
                    ) : null}
                  </div>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

export { voiceApi };

import React from "react";
import { Check, FlaskConical, Loader2, RefreshCw, Trash2, Upload, X } from "lucide-react";
import { Button, Field, LinkButton, Warn } from "../../../ui/index.js";
import {
  managedCloneActive,
  managedCloneLoadNotice,
  managedClonePreviewMetaText,
  managedCloneTranscriptHint,
  managedCloneVariantText,
} from "../../../shared/voice/voiceState.js";
import { ModelSectionGroup } from "./ModelSectionGroup.jsx";
import {
  BACKENDS,
  CLONE_ENGINES,
  CLONE_ENGINE_OPTION,
  CLONE_ENGINE_SHORT,
  GPT_BACKENDS,
  NVIDIA_DRIVER_URL,
  gptKey,
  isGptEngine,
  reloadEstimateSeconds,
  useManagedClone,
} from "./useManagedClone.js";
import "./builtinModels.css";

function ManagedCloneSetup({ builtin }) {
  const { busy } = builtin;
  const c = useManagedClone(builtin);

  return (
    <div className="m-vm-stack">
      {c.loadNotice ? (
        <Warn
          tone={c.loadNotice.state === "failed" ? "error" : "warn"}
          id="voice-managed-clone-load-status"
        >
          {c.loadNotice.text}
        </Warn>
      ) : null}

      {!c.hardware ? <p className="m-vm-muted" role="status">正在检测本机硬件和可用空间…</p> : null}

      {c.unlisted.map((item) => (
        c.noCandidates ? (
          <Warn tone="warn" key={item.engine}>
            {CLONE_ENGINE_SHORT[item.engine]} 未列出：{item.note}
          </Warn>
        ) : (
          <p className="m-vm-muted" key={item.engine}>
            {CLONE_ENGINE_SHORT[item.engine]} 未列出：{item.note}
          </p>
        )
      ))}

      {c.needDriver ? (
        <p className="m-vm-muted">
          <a href={NVIDIA_DRIVER_URL} target="_blank" rel="noreferrer">打开 NVIDIA 驱动下载页</a>
          {" "}装好后点「重新检测」
        </p>
      ) : null}

      {c.showFreeVram ? (
        <p className="m-vm-muted">关掉占用显卡的程序后会自动重新检测</p>
      ) : null}

      {(c.hasCandidates || c.showReference) ? (
        <div className="m-vm-form-grid">
          {c.hasCandidates ? (
            <label className="m-vm-field">
              <span>本机引擎</span>
              <select
                className="m-vm-select"
                value={c.engine}
                disabled={Boolean(c.working)}
                onChange={(event) => c.selectEngine(event.target.value)}
              >
                {c.hardware.candidates.map((item, index) => (
                  <option value={item.engine} key={item.engine}>
                    {CLONE_ENGINE_OPTION[item.engine] || CLONE_ENGINES[item.engine]} · {(isGptEngine(item.engine) ? GPT_BACKENDS : BACKENDS)[item.backend] || item.backend}{index === 0 ? "（推荐）" : ""}
                  </option>
                ))}
              </select>
            </label>
          ) : null}

          {c.showReference ? (
            <div className={`m-vm-field${c.hasCandidates ? "" : " m-vm-wide"}`} id="voice-managed-clone-upload">
              <span>参考录音（3 ~ 30 秒，自有或获授权 WAV）</span>
              <label className={`m-vm-upload-box${c.working || busy ? " is-disabled" : ""}`}>
                <input
                  type="file"
                  className="m-sr-only"
                  accept=".wav,audio/wav,audio/x-wav"
                  disabled={Boolean(c.working || busy)}
                  onChange={(event) => void c.upload(event)}
                />
                <span className="m-vm-upload-btn">
                  <Upload size={13} aria-hidden="true" />
                  {c.refConfigured ? "更换录音" : "选择 WAV 录音"}
                </span>
                <span className="m-vm-muted">
                  {c.refConfigured ? `当前：${c.cloneRef.file_name}` : "未上传录音"}
                </span>
              </label>
              {!c.refConfigured ? (
                <span className="m-vm-muted" id="voice-managed-clone-sample-hint">
                  当前试听与使用的是内置示例声音（晓晓）
                </span>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}

      {c.hasCandidates ? (isGptEngine(c.engine) ? (
        <>
          <p className="m-vm-muted" id="voice-managed-clone-variant">
            {[c.selected?.reason, managedCloneVariantText(c.selectedVariant)].filter(Boolean).join("。")}
          </p>
          {c.selectedGpuFix && c.hardware?.[gptKey(c.engine, "note")] ? (
            <p className="m-vm-muted" id="voice-managed-clone-gpu-note">
              未用显卡加速：{c.hardware[gptKey(c.engine, "note")]}
            </p>
          ) : null}
          {c.cudaSwitch ? (
            <p className="m-vm-muted" id="voice-managed-clone-cuda-switch">
              现在是 CPU 版运行环境，这台电脑的显卡现在可用，改用显卡合成会快很多。{" "}
              <LinkButton
                id="voice-managed-clone-switch-cuda"
                disabled={Boolean(c.working || busy)}
                onClick={() => void c.switchToCuda()}
              >
                改用显卡重新准备
              </LinkButton>
            </p>
          ) : null}
          {c.referenceHint ? (
            <Warn tone="warn" id="voice-managed-clone-reference-hint">
              {c.referenceHint}。录音在上面更换，原话在下面「参考原话」里填写。
              {!String(c.cloneRef?.transcript || "").trim() ? (
                <>
                  {" "}
                  <LinkButton onClick={() => document.getElementById("voice-managed-clone-transcript")?.focus()}>
                    去填写原话
                  </LinkButton>
                </>
              ) : null}
            </Warn>
          ) : null}
        </>
      ) : (
        <p className="m-vm-muted">
          {c.selected?.reason}。{c.engine === "index_tts" ? "首次准备会下载约 10 GB 的程序、依赖和权重。" : "首次准备会下载约 2.7 GB 的模型和推理组件。"}
          {c.engine === "index_tts" ? (
            <>
              {" "}
              <a href="https://huggingface.co/IndexTeam/IndexTTS-2.5/blob/c39ce5ba981572cb187443877ff559dfb246ce63/LICENSE" target="_blank" rel="noreferrer">
                模型许可
              </a>
            </>
          ) : null}
        </p>
      )) : null}

      {c.refConfigured ? (
        <div className="m-vm-subpanel" id="voice-managed-clone-reference">
          <div className="m-vm-field">
            <label htmlFor="voice-managed-clone-transcript" id="voice-managed-clone-transcript-label">
              参考原话（{managedCloneTranscriptHint(c.engine || c.activeEngine)}）
            </label>
            <Field
              id="voice-managed-clone-transcript"
              type="text"
              value={c.transcript}
              disabled={Boolean(c.working || busy)}
              onChange={c.setTranscript}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing && c.transcriptDirty) {
                  event.preventDefault();
                  void c.saveTranscript();
                }
              }}
            />
          </div>
          <div className="m-vm-actions">
            {c.transcriptDirty ? (
              <Button
                variant="pri"
                size="sm"
                icon={<Check size={13} aria-hidden="true" />}
                disabled={Boolean(c.working || busy)}
                onClick={() => void c.saveTranscript()}
                id="voice-managed-clone-save-transcript"
              >
                保存原话
              </Button>
            ) : null}
            <Button
              variant="ghost"
              size="sm"
              icon={<Trash2 size={13} aria-hidden="true" />}
              disabled={Boolean(c.working || busy)}
              onClick={() => void c.removeReference()}
              id="voice-managed-clone-remove-reference"
            >
              移除参考录音
            </Button>
          </div>
        </div>
      ) : null}

      <p className="m-vm-muted" id="voice-managed-clone-ref-note">
        这份录音只用于本机声音克隆；云端「阿里百炼」克隆的音色和 Colab 的参考音频是各自独立的另一份。
      </p>

      {c.colabActive ? <p className="m-vm-muted">关闭 Colab 联动后即可启用本机声音克隆。</p> : null}

      <div className="m-vm-savebar" data-dirty="false">
        {c.isCurrentActive ? (
          <>
            <span className="m-vm-tag is-ok" id="voice-managed-clone-active-state">
              已启用 · 正在使用
            </span>
            <Button
              variant="pri"
              size="sm"
              icon={<FlaskConical size={13} aria-hidden="true" />}
              busy={c.working === "preview_active"}
              id="voice-managed-clone-preview-active"
              disabled={Boolean(c.working || busy)}
              onClick={() => void c.previewActive()}
            >
              {c.working === "preview_active" ? "合成中…" : "试听当前"}
            </Button>
          </>
        ) : null}

        {c.selected ? (
          <Button
            variant={c.isCurrentActive ? "sec" : "pri"}
            size="sm"
            icon={<FlaskConical size={13} aria-hidden="true" />}
            busy={c.working === "prepare"}
            disabled={Boolean(c.working || busy)}
            onClick={() => void c.prepare()}
          >
            {c.working === "prepare" ? "准备中…" : c.isCurrentActive ? "重新准备" : "准备并试听"}
          </Button>
        ) : null}

        {c.hardware && !c.working ? (
          <Button
            variant="ghost"
            size="sm"
            icon={<RefreshCw size={13} aria-hidden="true" />}
            disabled={Boolean(busy)}
            onClick={c.rescanHardware}
          >
            重新检测
          </Button>
        ) : null}

        {c.working === "prepare" ? (
          <Button
            variant="ghost"
            size="sm"
            icon={<X size={13} aria-hidden="true" />}
            onClick={() => void c.cancel()}
          >
            取消准备
          </Button>
        ) : null}

        {(c.working === "prepare" || c.working === "cancel") ? (
          <span className="m-vm-muted m-vm-inline" role="status">
            <Loader2 size={13} className="m-spinner-ic" aria-hidden="true" />
            <span>{c.working === "cancel" ? "正在取消…" : c.stage}</span>
          </span>
        ) : null}
      </div>

      {c.preview?.audio_data_url ? (
        <>
          <div className="m-vm-preview-bar">
            <audio controls src={c.preview.audio_data_url} aria-label="本机合成试听" />
            {c.preview.device ? (
              <span className="m-vm-tag is-info">
                这次用{c.preview.device === "cuda" ? "显卡" : "CPU"}合成
              </span>
            ) : null}
            {c.preview.receipt ? (
              <>
                {c.engine !== "qwen" && c.preview.warm === false ? (
                  <span className="m-vm-muted" id="voice-managed-clone-cold-hint">
                    启用时需重新加载约 {reloadEstimateSeconds(c.preview.device || c.selected?.backend)} 秒
                  </span>
                ) : null}
                <Button
                  variant="pri"
                  size="sm"
                  icon={<Check size={13} aria-hidden="true" />}
                  busy={c.working === "enable"}
                  disabled={Boolean(c.working || busy || c.colabActive)}
                  onClick={() => void c.enable()}
                >
                  {c.working === "enable" ? "正在启用…" : "使用这个引擎"}
                </Button>
              </>
            ) : null}
          </div>
          {managedClonePreviewMetaText(c.preview) ? (
            <p className="m-vm-muted" id="voice-managed-clone-preview-meta">
              {managedClonePreviewMetaText(c.preview)}
            </p>
          ) : null}
        </>
      ) : null}

      {c.note ? (
        <Warn tone={c.note.error ? "warn" : "info"}>
          {c.note.text}
        </Warn>
      ) : null}
    </div>
  );
}

export function ManagedCloneGroup({ builtin }) {
  const settings = builtin.status.local?.settings;
  const managed = managedCloneActive(builtin.status);
  const loadNotice = managedCloneLoadNotice(builtin.status);
  const active = managed
    ? managed.name
    : settings?.tts && settings?.tts_model === "qwen3_tts_1_7b_clone"
      ? CLONE_ENGINES.qwen
      : "";
  const summary = loadNotice?.state === "loading" && active
    ? `已启用：${active} · 加载中`
    : loadNotice?.state === "failed" && active
      ? `已启用：${active} · 加载失败`
      : active
        ? `已启用：${active}`
        : "一键准备本机克隆引擎并试听";
  const tone = loadNotice?.state === "failed"
    ? "bad"
    : loadNotice?.state === "loading"
      ? "warn"
      : active
        ? "ok"
        : undefined;
  return (
    <ModelSectionGroup
      id="managed-clone"
      title="本机声音克隆"
      summary={summary}
      tone={tone}
    >
      <ManagedCloneSetup builtin={builtin} />
    </ModelSectionGroup>
  );
}

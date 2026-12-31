import { ModelStep } from "./builtin/ModelStep.jsx";
import React from "react";
import { ArrowUpRight, Check as CheckIcon, ChevronRight, Cpu, Download, FlaskConical, MessageSquare, Eye } from "lucide-react";
import { Button, Check, LinkButton, Pill, Warn } from "../../ui/index.js";
import {
  VOICE_CAMERA_SOURCE_LABELS,
  formatBytes,
  localModelView,
  voiceBindingReady,
  voiceBindingSummary,
  visionRuntimeText,
  voiceUsbBound,
} from "../../shared/voice/voiceState.js";
import { openKeyManagerDrawer } from "../../shared/ai/aiRegistryStore.js";
import { InlineSlotConfigurator } from "../../shared/ai/components/InlineSlotConfigurator.jsx";
import { SaveBar, focusVoiceGroup } from "../../ui/VoiceLayout.jsx";
import { DownloadProgress, EnableStoppedNote, downloadAndEnable, liveModel, waitingEnable } from "./builtin/enableAfterDownload.jsx";
import { voiceIdleReason } from "./builtin/shared.js";
import {
  VISION_COLAB_LOCKED_TEXT,
  VISION_EFFECT_TEXT,
  VISION_TOOL_OFF_TEXT,
  useVisionSettings,
  visionBuiltinSignal,
} from "./useVisionSettings.js";
import "./voice-cards.css";

export { visionBuiltinSignal };

const warnTone = (tone) => (tone === "bad" ? "error" : tone === "warn" ? "warn" : "info");

export default function VoiceVisionCard({ status: builtinStatus = null, onNavigate = null, onStatus = null } = {}) {
  const {
    effectiveBuiltinStatus, onBuiltinStatus, saved, config, cameras, loaded, ready, unavailable,
    dialog, resolvedTarget, registryBinding, colabOverride, localModels, runtime, busy, setBusy,
    testing, loadError, result, testResult, slotDraftDirty, dirty, groupDirty, savedSource,
    dialogSupport, dialogTextOnly, handleSlotDraftChange, refreshSilent, update, save, test,
    switchSource,
  } = useVisionSettings({ builtinStatus, onStatus });

  const usableLocal =
    localModels.find((item) => item.id === saved.local_model && item.installed) ||
    localModels.find((item) => item.installed) ||
    null;
  const cloudReady = voiceBindingReady(registryBinding);
  const cloudLabel = voiceBindingSummary(registryBinding);
  const toolOff = resolvedTarget?.kind === "disabled";

  const autoResolved = (() => {
    const useBackendTarget = savedSource === "auto" && Boolean(resolvedTarget?.kind) && !toolOff;
    if (useBackendTarget) {
      if (resolvedTarget.kind === "colab") return { tone: "ok", text: `自动模式：当前由 Colab T4（${resolvedTarget.model || colabOverride.model || "qwen3-vl-8b"}）接管看图。` };
      if (resolvedTarget.kind === "local") return { tone: "ok", text: `自动模式：优先使用已下载的本地视觉模型「${resolvedTarget.label || resolvedTarget.model}」，照片不出电脑。` };
      if (resolvedTarget.kind === "cloud") return { tone: "ok", text: `自动模式：优先使用已配置的专用云端视觉模型（${resolvedTarget.label || resolvedTarget.model}）。` };
      if (resolvedTarget.kind === "dialog_text_only") return { tone: "bad", text: `当前对话模型（${resolvedTarget.model || dialog.model}）不支持看图，请返回列表改选本地或云端视觉模型。` };
      if (resolvedTarget.kind === "dialog_llm") {
        const support = resolvedTarget.vision_support || dialogSupport;
        const probeHint = support === "supports" ? "已确认支持看图" : "测试或首次看图时将自动探测是否支持图片";
        return { tone: "ok", text: `自动模式：未配置专用视觉模型，将自动继承当前对话大模型（${resolvedTarget.model || dialog.model}，${probeHint}）。` };
      }
      return { tone: "warn", text: "自动模式：尚未配置专用视觉模型或对话大模型；请先配好多模态对话模型，或返回列表选本地 / 云端视觉模型。" };
    }
    if (colabOverride.active) return { tone: "ok", text: `自动模式：当前由 Colab T4（${colabOverride.model || "qwen3-vl-8b"}）接管看图。` };
    if (usableLocal) return { tone: "ok", text: `自动模式：优先使用已下载的本地视觉模型「${usableLocal.label}」，照片不出电脑。` };
    if (cloudReady) return { tone: "ok", text: `自动模式：优先使用已配置的专用云端视觉模型（${cloudLabel}）。` };
    if (dialog.configured && dialogTextOnly) return { tone: "bad", text: `当前对话模型（${dialog.model}）不支持看图，请返回列表改选本地或云端视觉模型。` };
    if (dialog.configured) {
      const probeHint = dialogSupport === "supports" ? "已确认支持看图" : "测试或首次看图时将自动探测是否支持图片";
      return { tone: "ok", text: `自动模式：未配置专用视觉模型，将自动继承当前对话大模型（${dialog.model}，${probeHint}）。` };
    }
    return { tone: "warn", text: "自动模式：尚未配置专用视觉模型或对话大模型；请先配好多模态对话模型，或返回列表选本地 / 云端视觉模型。" };
  })();

  const savedLocalLabel = localModels.find((item) => item.id === saved.local_model)?.label || saved.local_model;
  const autoTargetName = (() => {
    if (resolvedTarget?.kind === "local") return `本地 ${resolvedTarget.label || resolvedTarget.model}`;
    if (resolvedTarget?.kind === "cloud") return `${resolvedTarget.label || resolvedTarget.model}`;
    if (resolvedTarget?.kind === "dialog_llm") return `继承 ${resolvedTarget.model}`;
    if (resolvedTarget?.kind === "dialog_text_only") return `${resolvedTarget.model} 不支持看图`;
    if (usableLocal) return `本地 ${usableLocal.label}`;
    if (cloudReady) return `${cloudLabel}`;
    if (dialog.configured) return `继承 ${dialog.model}`;
    return "未就绪";
  })();

  const switchToCloud = (target) => switchSource("cloud", { target });
  const switchToLocal = async (source, name, localModel) => {
    const outcome = await switchSource(source, { localModel });
    return outcome.ok ? { ok: true, text: `已换成${name} · ${outcome.text}` } : outcome;
  };

  const visionIdleReason = toolOff ? VISION_TOOL_OFF_TEXT : voiceIdleReason(effectiveBuiltinStatus);
  const now = visionIdleReason ? "当前选的是" : "当前实际用";
  const visionRuntimeOverride = colabOverride.active
    ? {
      active: true,
      text: `当前实际用 Colab 临时接管（${colabOverride.model || "qwen3-vl-8b"}）`,
      canSwitchToCloud: false,
      lockedReason: "关闭 Colab 接管后才会用到这里选的模型",
    }
    : savedSource === "cloud"
      ? null
      : {
        active: true,
        text: savedSource === "local"
          ? `${now}本地视觉模型（${savedLocalLabel || "未下载"}）`
          : savedSource === "dialog"
            ? `${now}对话模型（${dialog.model || "未配置"}）`
            : `由「自动」决定用哪个（${autoTargetName}）`,
        canSwitchToCloud: true,
        impact: VISION_EFFECT_TEXT,
      };

  const renderPlainSource = (id, tone, text, source) => ({ applySource, busy: applying }) => (
    <div className="m-vc-stack">
      <Warn tone={warnTone(tone)} role={tone === "bad" ? "alert" : "status"} id={id}>{text}</Warn>
      {!source.active && !source.disabledReason ? (
        <div className="m-vc-row">
          <Button variant="pri" size="sm" disabled={applying} onClick={() => void applySource(source.onUse)}>
            使用{source.name}
          </Button>
        </div>
      ) : null}
    </div>
  );

  const renderLocalVision = ({ applySource, busy: applying, stateLabel }) => (
    <div className="m-vc-stack" id="voice-vision-local-pane">
      <div className="m-vc-stack" role="radiogroup" aria-label="本地视觉模型">
        {localModels.map((model) => {
          const item = { ...model, ...liveModel(effectiveBuiltinStatus, model.id) };
          const chosen = savedSource === "local" && saved.local_model === item.id;
          const usable = item.installed && !item.runtime_missing;
          const downloading = localModelView(item).canCancel;
          const waiting = waitingEnable(effectiveBuiltinStatus, "vision")?.model_id === item.id;
          const locked = applying || colabOverride.active;
          const enableLater = () => void downloadAndEnable({ model: item, setStatus: onBuiltinStatus });
          return (
            <div key={item.id} className={`m-vc-local-row${chosen ? " is-selected" : ""}`} data-local-vision={item.id}>
              <button
                type="button"
                role="radio"
                aria-checked={chosen}
                className="m-vc-local-btn"
                disabled={locked || (!usable && waiting)}
                onClick={() => {
                  if (!usable) enableLater();
                  else if (!chosen) void applySource(() => switchToLocal("local", `本地视觉模型「${item.label}」`, item.id));
                }}
              >
                <span className="m-vc-local-radio" aria-hidden="true"><CheckIcon size={10} strokeWidth={3} /></span>
                <b>{item.label}</b>
              </button>
              <span className="m-mono m-vc-muted">{formatBytes(item.size)}</span>
              <span className="m-vc-row">
                {chosen ? <Pill tone="ok" className="m-vc-pill-sm">{stateLabel}</Pill> : null}
                {downloading ? (
                  <DownloadProgress status={effectiveBuiltinStatus} model={item} setStatus={onBuiltinStatus} />
                ) : usable ? (
                  chosen ? null : <span className="m-vc-muted">已安装</span>
                ) : (
                  <Button
                    variant="pri"
                    size="sm"
                    icon={<Download size={13} aria-hidden="true" />}
                    data-local-vision-enable={item.id}
                    disabled={locked}
                    onClick={enableLater}
                  >
                    下载并启用
                  </Button>
                )}
              </span>
            </div>
          );
        })}
      </div>
      {runtime && savedSource === "local" ? (
        <Warn tone={runtime.state === "failed" ? "error" : "info"} role="status" id="voice-vision-local-runtime">
          {visionRuntimeText(runtime)}
        </Warn>
      ) : null}
    </div>
  );

  const localMissing = savedSource === "local" && !localModels.some((item) => item.id === saved.local_model && item.installed);
  const disabledReason = colabOverride.active ? VISION_COLAB_LOCKED_TEXT : "";
  const autoSource = {
    id: "auto",
    name: "自动选择",
    Icon: Eye,
    sub: savedSource === "auto" ? `现在用 ${autoTargetName}` : "优先专用视觉模型，没配时用对话模型",
    active: savedSource === "auto" && !colabOverride.active,
    warn: savedSource === "auto" && autoResolved.tone !== "ok",
    problem: autoResolved.tone === "ok" ? "" : "未就绪",
    disabledReason,
    onUse: () => switchToLocal("auto", "自动选择"),
  };
  const dialogProblem = !dialog.configured ? "未配置" : dialogTextOnly ? "不支持看图" : "";
  const dialogSource = {
    id: "dialog",
    name: "当前对话大模型",
    Icon: MessageSquare,
    sub: [dialog.model, dialogProblem || (dialogSupport === "supports" ? "支持看图" : "首次看图时确认是否支持")].filter(Boolean).join(" · "),
    active: savedSource === "dialog" && !colabOverride.active,
    warn: savedSource === "dialog" && Boolean(dialogProblem),
    problem: dialogProblem,
    disabledReason: disabledReason || (dialogProblem ? `对话模型${dialogProblem}` : ""),
    onUse: () => switchToLocal("dialog", "当前对话大模型"),
  };
  const visionLocalSources = [
    { ...autoSource, renderDetail: renderPlainSource("voice-vision-auto-resolved", autoResolved.tone, autoResolved.text, autoSource) },
    {
      id: "local",
      name: "本地视觉模型",
      Icon: Cpu,
      sub: [savedSource === "local" ? savedLocalLabel : usableLocal?.label, `已装 ${localModels.filter((item) => item.installed).length} 个`, "照片不出电脑"].filter(Boolean).join(" · "),
      active: savedSource === "local" && !colabOverride.active,
      warn: localMissing || (savedSource === "local" && runtime?.state === "failed"),
      problem: localMissing ? "未下载" : runtime?.state === "failed" ? "启动失败" : "",
      disabledReason,
      onUse: usableLocal ? () => switchToLocal("local", `本地视觉模型「${usableLocal.label}」`, usableLocal.id) : undefined,
      renderDetail: renderLocalVision,
    },
    {
      ...dialogSource,
      renderDetail: renderPlainSource(
        "voice-vision-dialog-status",
        dialogProblem ? "bad" : "ok",
        !dialog.configured
          ? "还没有可用的对话模型：请先在「大模型」里选好服务商和模型。"
          : dialogTextOnly
            ? `当前对话模型（${dialog.model}）不支持看图，请改用支持多模态的对话模型，或返回列表选专用视觉模型。`
            : `照片会发给当前对话模型 ${dialog.model}（${dialog.url}）${dialogSupport === "supports" ? " · 已确认支持看图" : ""}。`,
        dialogSource,
      ),
    },
  ];

  const summary = loadError
    ? "读取失败"
    : !loaded
      ? "读取中…"
      : colabOverride.active
        ? `Colab T4 联动接管中 · ${colabOverride.model || "qwen3-vl-8b"}`
        : toolOff
          ? "看图工具已关闭"
          : savedSource === "auto"
            ? `自动 · ${autoTargetName}`
            : `${savedSource === "dialog" ? `对话模型 ${dialog.model || "未配置"}` : savedSource === "local" ? `本地 ${savedLocalLabel}` : cloudLabel}${ready ? "" : " · 未就绪"}`;

  return (
    <ModelStep
      id="vision"
      title="视觉理解"
      label="语音视觉模型"
      summary={summary}
      tone={!loaded ? undefined : ready ? "ok" : "warn"}
      persistFold={false}
      dirty={groupDirty}
    >
      <p className="m-vc-muted">
        仅在你让小智看东西时拍一张，不会自己开摄像头，结果不能控制机器；选云端或对话模型会上传照片，选本地模型只在本机处理。
      </p>
      <details className="m-vc-fold m-vc-fold-flat">
        <summary>
          <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
          <span>了解更多</span>
        </summary>
        <div className="m-vc-fold-body">
          <p className="m-vc-muted">
            不想让小智看图，在「MOSS 内置工具」里取消「多源语音看图」。
          </p>
        </div>
      </details>
      {colabOverride.active && (
        <Warn
          tone="info"
          role="status"
          id="voice-vision-colab-override"
          action={
            <LinkButton onClick={() => focusVoiceGroup("local-models", "voice-local-colab-bridge")}>
              去联动开关
            </LinkButton>
          }
        >
          当前已开启「本地模型 › Colab T4 专属联动」，摄像头看图临时由 Colab 多模态模型（{colabOverride.model || "qwen3-vl-8b"}）接管；关闭该开关后立即恢复下方的视觉设置。
        </Warn>
      )}
      {loadError && <Warn tone="error" role="alert">{loadError}</Warn>}
      {unavailable && <Warn role="status" id="voice-vision-unavailable">{unavailable}</Warn>}
      <EnableStoppedNote status={effectiveBuiltinStatus} kind="vision" />

      <div className="m-vc-stack">
        <InlineSlotConfigurator
          slotId="voice_vision"
          compact
          localSources={visionLocalSources}
          onChanged={() => void refreshSilent()}
          onOpenKeyManager={() => openKeyManagerDrawer()}
          onDraftChange={handleSlotDraftChange}
          runtimeOverride={visionRuntimeOverride}
          onSwitchToCloud={switchToCloud}
          idleReason={visionIdleReason}
          runtimeBinding={registryBinding}
          runtimeSync={effectiveBuiltinStatus?.voice_sync}
          switchEpoch={String(saved.keep_in_history)}
          externalBusy={busy || testing || !loaded}
          onBusyChange={setBusy}
        />
        <Check
          id="voice-vision-keep-image"
          checked={!dialogTextOnly && config.keep_in_history}
          disabled={busy || testing || dialogTextOnly}
          onChange={(checked) => update("keep_in_history", checked)}
          label={`把照片留在对话上下文里（${
            dialogTextOnly
              ? "当前对话模型不支持看图，已禁用"
              : `后续追问会重发此图，需对话模型经测试确认支持看图后生效${savedSource === "local" ? "" : "，会增加费用"}`
          }）`}
        />
      </div>

      {cameras && (
        <div className="m-vc-row" id="voice-vision-cameras">
          <span className="m-vc-muted">
            小智可用的摄像头：{["xiaozhi", ...(cameras.lan_enabled ? ["lan"] : []), ...(voiceUsbBound(cameras) ? ["usb"] : [])].map((k) => VOICE_CAMERA_SOURCE_LABELS[k]).join("、")}
          </span>
          {onNavigate && (
            <LinkButton id="voice-vision-goto-camera" onClick={() => onNavigate("/camera")}>
              去摄像头页设置 <ArrowUpRight size={13} aria-hidden="true" />
            </LinkButton>
          )}
        </div>
      )}

      {testResult && (
        <Warn tone={testResult.ok ? "info" : "error"} role={testResult.ok ? "status" : "alert"}>
          {testResult.text}
        </Warn>
      )}

      <SaveBar
        id="voice-vision-save"
        target="视觉设置"
        dirty={dirty}
        busy={busy || testing}
        saving={busy}
        result={result}
        onSave={() => void save()}
        extra={
          savedSource !== "cloud" && (
            <Button
              variant="sec"
              size="sm"
              id="voice-vision-test"
              icon={<FlaskConical size={14} />}
              disabled={groupDirty || busy || testing || !ready}
              onClick={test}
              title={
                dirty
                  ? "请先保存视觉设置"
                  : slotDraftDirty
                    ? "请先确认或取消上方的云端视觉模型选择"
                    : "只发送程序生成的小图，不调用摄像头"
              }
            >
              {testing ? "测试中…" : "测试当前模型"}
            </Button>
          )
        }
      />
    </ModelStep>
  );
}

import React from "react";
import { AlertTriangle, CheckCircle2, Loader2, Volume2, Wifi } from "lucide-react";
import { Button, LinkButton } from "../../../ui/index.js";
import {
  isReasoningModelSelected,
  protocolSupportsHttpTest,
  slotSupportsModelProbe,
} from "../aiProviders.js";
import { isVoiceCenterAvailable, voiceApi } from "../../voice/voiceApi.js";
import { PREVIEW_AUDIO_DATA_URL, slotProbeTitle } from "./slotConfigHelpers.js";
import "./aiModels.css";

/** 反馈状态区：错误、切换结果（可重试）、状态提示（可撤销）、语音热同步状态。 */
export function SlotFeedbackMessages({
  errorText,
  switchResult,
  switchEpoch,
  cloudLocked,
  currentBinding,
  boundLive,
  idleReason,
  isReadonly,
  controlsBusy,
  onRetrySwitch,
  statusMsg,
  lastUndoBinding,
  onUndoLastSwitch,
  voiceSync,
  voiceSyncTimedOut,
  onRetryVoiceSyncPoll,
}) {
  const retry = switchResult?.retry;
  const retryExpired = Boolean(retry) && (
    switchResult.epoch !== switchEpoch
    || (retry.target && (
      cloudLocked
      || retry.target.provider_id !== currentBinding.provider_id
      || retry.target.model_id !== currentBinding.model_id
      || (boundLive && !idleReason)
    ))
  );
  const result = retryExpired ? null : switchResult;

  return (
    <>
      {errorText ? (
        <div className="m-ai-anchor-msg is-err" role="alert">
          <AlertTriangle size={13} aria-hidden="true" />
          <span className="m-ai-grow">{errorText}</span>
        </div>
      ) : null}

      {result ? (
        <div
          className={`m-ai-anchor-msg ${result.ok ? "is-ok" : "is-err"}`}
          role={result.ok ? "status" : "alert"}
          data-switch-result={result.ok ? "ok" : "failed"}
        >
          {result.ok
            ? <CheckCircle2 size={13} className="m-ai-ico-ok" aria-hidden="true" />
            : <AlertTriangle size={13} aria-hidden="true" />}
          <span className="m-ai-grow">{result.text}</span>
          {result.retry && !isReadonly ? (
            <Button
              variant="ghost"
              size="sm"
              data-retry-switch-btn="true"
              disabled={controlsBusy}
              onClick={() => void onRetrySwitch(result.retry)}
            >
              重试
            </Button>
          ) : null}
        </div>
      ) : null}

      {statusMsg ? (
        <div className="m-ai-anchor-msg is-ok" role="status">
          <CheckCircle2 size={13} className="m-ai-ico-ok" aria-hidden="true" />
          <span className="m-ai-grow">{statusMsg}</span>
          {lastUndoBinding && !isReadonly ? (
            <LinkButton disabled={controlsBusy} onClick={() => void onUndoLastSwitch()}>
              撤销
            </LinkButton>
          ) : null}
        </div>
      ) : null}

      {voiceSync?.applied_mode === "pending" ? (
        <div className={`m-ai-anchor-msg${voiceSyncTimedOut ? " is-warn" : ""}`} role="status">
          {voiceSyncTimedOut ? (
            <>
              <span className="m-ai-grow">语音服务热同步等待超时，请手动刷新检查。</span>
              <Button variant="ghost" size="sm" onClick={() => void onRetryVoiceSyncPoll()}>
                立即刷新
              </Button>
            </>
          ) : (
            <>
              <Loader2 size={13} className="m-spinner-ic" aria-hidden="true" />
              <span>语音服务正在同步最新模型配置…</span>
            </>
          )}
        </div>
      ) : null}
    </>
  );
}

/** 贴底状态条：当前模型、待确认切换、测试连接、结果反馈与确认/取消。 */
export function SlotAnchorBar({
  anchorBarRef,
  slotId,
  effectiveForEdit,
  isReadonly,
  isBound,
  boundProvider,
  currentBinding,
  pendingSelection,
  pendingProvider,
  pendingProblem,
  pendingPlan,
  savedProblem,
  rescopePlan,
  boundState,
  boundLive,
  isRuntimeOverride,
  runtimeOverride,
  canSwitchToCloud,
  cloudLocked,
  scopeStale,
  idleReason,
  busyTag,
  controlsBusy,
  showTestButton,
  testHint,
  testTarget,
  testTargetKey,
  testingTargetKey,
  testResult,
  testAbortRef,
  previewPlaying,
  previewHint,
  onStartPreview,
  onStopPreview,
  onTestTarget,
  onStopTest,
  onConfirmPending,
  onUseSaved,
  onCancelPending,
  feedbackProps,
}) {
  const hasPending = Boolean(pendingSelection && pendingProvider);
  const savedModelText = isBound && boundProvider
    ? (effectiveForEdit
      ? (currentBinding.extras?.edit_model_id
        ? `${boundProvider.name} · ${currentBinding.extras.edit_model_id}`
        : `${boundProvider.name} · 跟随生图（${currentBinding.model_id}）`)
      : `${boundProvider.name} · ${currentBinding.model_id}`)
    : "";
  const pendingText = hasPending
    ? (pendingSelection.forEdit && !pendingSelection.modelId
      ? `跟生图用同一个模型（${currentBinding.model_id}）`
      : `${pendingProvider.name} · ${pendingSelection.modelId}`)
    : "";
  const anchorState = hasPending
    ? "pending"
    : !savedModelText
      ? "unbound"
      : boundLive
        ? "active"
        : "override";
  const badge = hasPending ? "待确认" : boundState.label;
  const badgeTone = anchorState === "active" ? "is-ok" : anchorState === "pending" ? "is-acc" : anchorState === "override" ? "is-warn" : "";
  const primary = hasPending
    ? `${cloudLocked ? "将保存" : "将换成"} ${pendingText}`
    : savedModelText || "还没选模型";
  const details = [
    isRuntimeOverride ? runtimeOverride.text : (hasPending && savedModelText ? `当前：${savedModelText}` : ""),
    cloudLocked ? runtimeOverride.lockedReason : "",
    canSwitchToCloud && (hasPending || savedModelText) ? runtimeOverride.impact : "",
    scopeStale && (!hasPending || pendingProvider.id === boundProvider.id) ? "供应商地址改过，确认后才会用新地址" : "",
    isRuntimeOverride ? "" : idleReason,
    hasPending ? "" : boundState.reason,
    !hasPending && slotId === "draw_text" && isReasoningModelSelected(boundProvider, currentBinding.model_id)
      ? "深度思考模型出图较慢，容易超时，建议换轻量对话模型"
      : "",
  ].filter(Boolean).join(" · ");
  const canUseSaved = !hasPending && Boolean(savedModelText) && (canSwitchToCloud || scopeStale);
  const targetProblem = hasPending ? pendingProblem : canUseSaved ? savedProblem : "";
  const warnings = (hasPending ? pendingPlan : canUseSaved ? rescopePlan : null)?.warnings || [];
  const confirmLabel = busyTag === `switch-${slotId}`
    ? "正在切换…"
    : busyTag === `bind-${slotId}`
      ? (isRuntimeOverride ? "正在保存…" : "正在切换…")
      : cloudLocked
        ? "保存这个模型"
        : "使用这个模型";

  const renderTestControl = () => {
    if (!showTestButton || isReadonly || !testTarget) return null;
    const probe = slotSupportsModelProbe(slotId);
    const accountOnly = !probe || slotId === "draw_image";
    const idleLabel = accountOnly ? "检查账号" : "测试这个模型";
    const testingThisTarget = Boolean(testTargetKey && testingTargetKey === testTargetKey);
    if (testTarget.untestable || !testTarget.provider) {
      return (
        <Button
          variant="ghost"
          size="sm"
          icon={<Wifi size={13} aria-hidden="true" />}
          data-slot-test-btn="true"
          data-slot-test-blocked="true"
          data-test-provider-id={testTarget.provider?.id || ""}
          data-test-model-id={testTarget.modelId || ""}
          data-test-for-edit={testTarget.forEdit ? "true" : "false"}
          disabled
          title={testTarget.untestableReason || "当前待确认目标暂不可测"}
        >
          {idleLabel}
        </Button>
      );
    }
    const httpOk = protocolSupportsHttpTest(testTarget.provider.protocol);
    if (!probe && !httpOk) {
      return (
        <span className="m-ai-note" data-slot-test-unsupported="true">
          该协议暂不支持免费检查，请在语音中心试说或试听验证
        </span>
      );
    }
    const preconnect = slotId === "voice_jev" && testTarget.provider.protocol === "typesafe"
      && testTarget.provider.id === currentBinding.provider_id && isVoiceCenterAvailable()
      ? () => {
        if (testAbortRef.current) return;
        void voiceApi.builtinModelsTest("jev_preconnect", {}).catch(() => {});
      }
      : undefined;
    const defaultTitle = !probe
      ? "仅发 1 次免费只读请求检查该服务商账号"
      : slotId === "draw_image"
        ? "免费检查账号与列表，不自动生成测试图（避免产生费用）"
        : slotProbeTitle(slotId, testTarget.provider.protocol);
    return (
      <Button
        variant="ghost"
        size="sm"
        icon={testingThisTarget
          ? <Loader2 size={13} className="m-spinner-ic" aria-hidden="true" />
          : <Wifi size={13} aria-hidden="true" />}
        data-slot-test-btn="true"
        data-slot-test-running={testingThisTarget ? "true" : "false"}
        onPointerEnter={preconnect}
        onFocus={preconnect}
        data-test-provider-id={testTarget.provider.id}
        data-test-model-id={testTarget.modelId}
        data-test-for-edit={testTarget.forEdit ? "true" : "false"}
        disabled={Boolean(busyTag) && !testingThisTarget}
        title={testingThisTarget ? "停止这次测试" : (testHint || defaultTitle)}
        onClick={() => {
          if (testingThisTarget) onStopTest();
          else void onTestTarget();
        }}
      >
        {testingThisTarget ? "停止测试" : idleLabel}
      </Button>
    );
  };

  return (
    <div
      ref={anchorBarRef}
      className={`m-ai-anchor-bar is-${anchorState}`}
      data-anchor-bar={slotId}
      data-anchor-state={anchorState}
    >
      <div className="m-ai-anchor-main">
        <div className="m-ai-anchor-info">
          <div className="m-ai-anchor-line">
            <span
              className={`m-ai-tag ${badgeTone}`}
              data-bound-state={hasPending ? undefined : badge}
              data-inuse-badge={anchorState === "active" ? "true" : undefined}
            >
              {badge}
            </span>
            <strong className="m-ai-anchor-primary" title={primary}>{primary}</strong>
          </div>
          {details ? <span className="m-ai-anchor-sub">{details}</span> : null}
        </div>
        <div className="m-ai-anchor-actions">
          {renderTestControl()}
          {(hasPending || canUseSaved) && !isReadonly ? (
            <Button
              variant="pri"
              size="sm"
              busy={confirmLabel.startsWith("正在")}
              data-confirm-model-btn="true"
              disabled={controlsBusy || Boolean(targetProblem)}
              title={hasPending ? "快捷键：⌘/Ctrl + Enter" : undefined}
              onClick={() => void (hasPending ? onConfirmPending() : onUseSaved())}
            >
              {confirmLabel}
            </Button>
          ) : null}
          {hasPending ? (
            <Button
              variant="ghost"
              size="sm"
              data-cancel-model-btn="true"
              disabled={Boolean(busyTag)}
              title="快捷键：Esc"
              onClick={onCancelPending}
            >
              取消
            </Button>
          ) : null}
        </div>
      </div>

      <div className="m-ai-anchor-notes">
        {warnings.length > 0 ? (
          <div className="m-ai-anchor-msg is-warn" role="status" data-anchor-warnings="true">
            <AlertTriangle size={13} aria-hidden="true" />
            <span>{warnings.join("；")}</span>
          </div>
        ) : null}

        <SlotFeedbackMessages {...feedbackProps} errorText={feedbackProps.errorMsg || targetProblem} />

        {testResult ? (
          <div
            className={`m-ai-anchor-msg ${testResult.tone === "ok" ? "is-ok" : testResult.tone === "warn" ? "is-warn" : "is-err"}`}
            role={testResult.tone === "err" ? "alert" : "status"}
            data-slot-test-result={testResult.tone}
          >
            {testResult.tone === "ok"
              ? <CheckCircle2 size={13} className="m-ai-ico-ok" aria-hidden="true" />
              : <AlertTriangle size={13} aria-hidden="true" />}
            <span className="m-ai-grow">
              <span>{testResult.text}</span>
              {isRuntimeOverride ? (
                <span className="m-ai-note" data-slot-test-cloud-note="true">
                  {" "}（本次测的是上面这个模型，不是当前实际在用的）
                </span>
              ) : null}
            </span>
            {testResult.ok && testResult.audioDataUrl && PREVIEW_AUDIO_DATA_URL.test(testResult.audioDataUrl) ? (
              <Button
                variant="ghost"
                size="sm"
                icon={<Volume2 size={13} aria-hidden="true" />}
                data-slot-test-preview="true"
                aria-pressed={previewPlaying}
                title={previewPlaying ? "停止试听" : "试听刚才合成的声音"}
                onClick={() => {
                  if (previewPlaying) onStopPreview();
                  else onStartPreview(testResult.audioDataUrl);
                }}
              >
                {previewPlaying ? "停止" : "试听"}
              </Button>
            ) : null}
            {previewHint ? (
              <span className="m-ai-note" data-slot-test-preview-hint="true">{previewHint}</span>
            ) : null}
          </div>
        ) : null}
      </div>
    </div>
  );
}

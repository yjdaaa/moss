import React from "react";
import {
  Check,
  FlaskConical,
  KeyRound,
  Mic,
  Play,
  Square,
} from "lucide-react";
import { ModelStep, StepContext } from "./ModelStep.jsx";
import { BuiltinModelGroup } from "./BuiltinModelGroup.jsx";
import { BuiltinJevGroup } from "./BuiltinJevGroup.jsx";
import VoiceVisionCard from "../VoiceVisionCard.jsx";
import { Button, LinkButton, Warn } from "../../../ui/index.js";
import { openKeyManagerDrawer } from "../../../shared/ai/aiRegistryStore.js";
import { focusVoiceGroup } from "../../../ui/VoiceLayout.jsx";
import {
  MIX_SECTIONS,
  builtinSectionSourceView,
  currentComboLatencyView,
  isBuiltinModelSectionReady,
  recommendedModelPlan,
} from "../../../shared/voice/voiceState.js";
import { ModelTestHistory } from "./ModelTestHistory.jsx";
import { EnableWaitingLines } from "./enableAfterDownload.jsx";
import "./builtinModels.css";

function mixBusyLabel(section) {
  switch (section) {
    case "vad":
      return "正在切换判停模型，若小智正在说话会等当前句播完再应用…";
    case "asr":
      return "正在切换语音识别，若小智正在说话会等当前句播完再应用…";
    case "jev":
      return "正在切换 Jev 粗筛…";
    case "llm":
      return "正在切换大模型…";
    case "tts":
      return "正在切换语音合成，当前正在播的句子不受影响…";
    case "recommend":
      return "正在换成推荐模型，若小智正在说话会等当前句播完再应用…";
    default:
      return "正在切换模型…";
  }
}

const routes = { "model/vad": "vad", "model/asr": "asr", "model/more": "jev", "model/llm": "llm", "model/tts": "tts", tts: "tts", "model/vis": "vision" };

export function BuiltinFlowOverview({ builtin, flow, section, onNavigate, addons }) {
  const [selected, select] = React.useState(() => routes[section] ?? (isBuiltinModelSectionReady("llm", builtin.status) ? "" : "llm"));
  React.useEffect(() => {
    if (routes[section]) select(routes[section]);
  }, [section]);
  const { status, setStatus, busy } = builtin;
  const historyRef = React.useRef(null);
  const views = MIX_SECTIONS.map((item) => ({ ...item, view: builtinSectionSourceView(item.key, status) }));
  const recommended = recommendedModelPlan(status);
  const recommendedAction = recommended.applied.length
    ? "换成推荐模型"
    : recommended.needDownload.length
      ? "下载推荐模型"
      : recommended.needRuntime.length
        ? "准备推理组件"
        : "";
  const recommendedTitle = [
    ...recommended.applied.map((item) => `${item.label}：${item.to}`),
    ...recommended.needDownload.map((item) => `${item.label}：${item.name}（需先下载）`),
    ...recommended.needRuntime.map((item) => `${item.label}：${item.name}（缺推理组件）`),
    ...recommended.takenOver.map((item) => `${item.label}：接管中（跳过）`),
  ].join("；");

  const comboLatency = currentComboLatencyView(status);
  const showComboLatencyPill = Boolean(
    comboLatency.mixPillText && !(comboLatency.source === "estimate" && flow.pipeline?.chainMeta?.firstAudioText),
  );
  const testBlocked = Boolean(busy || flow.mixBusy || flow.pipeline?.running || flow.recordingChain || flow.openingMic);
  const colabActive = Boolean(status?.local?.colab?.active);

  return (
    <div className="m-vm-flow-card" id="voice-builtin-mix-bar">
      <div className="m-vm-flow-head" data-mix-head="true">
        <div className="m-vm-flow-title" data-mix-title="true">
          <b>对话流程</b>
          <span className="m-vm-muted">试跑包含从判停到合成的五步</span>
          {showComboLatencyPill ? (
            <span
              className={`m-vm-tag ${comboLatency.source === "real" ? "is-ok" : "is-info"}`}
              id="voice-builtin-combo-latency"
              data-source={comboLatency.source}
              title={comboLatency.hintText || undefined}
            >
              {comboLatency.mixPillText}
            </span>
          ) : null}
        </div>
        <div className="m-vm-flow-actions">
          <Button
            variant="pri"
            size="sm"
            icon={<Play size={13} aria-hidden="true" />}
            id="voice-builtin-test-chain"
            onClick={() => void flow.runChainTest({})}
            disabled={testBlocked}
            title="先用当前语音合成（本地或云端）念一句测试话当录音，再把 5 步真实跑一遍：1.判停 → 2.语音识别 → 3.Jev 粗筛 → 4.大模型回复 → 5.语音合成，跑完可以试听"
          >
            {flow.pipeline?.running && flow.pipeline?.mode === "chain" ? "试跑中…" : "试跑整个流程"}
          </Button>
          <details
            ref={flow.moreTestsRef}
            className="m-vm-more-menu"
            id="voice-builtin-more-tests"
            open={flow.moreTestOpen || flow.forcedMoreTestOpen}
            data-open-menu={flow.moreTestOpen || flow.forcedMoreTestOpen ? "" : undefined}
          >
            <summary
              ref={flow.moreTestsSummaryRef}
              onClick={(e) => {
                e.preventDefault();
                if (!flow.forcedMoreTestOpen) flow.setMoreTestOpen((prev) => !prev);
              }}
            >
              更多
            </summary>
            <div className="m-vm-more-pop">
              <Button
                variant="ghost"
                size="sm"
                icon={<FlaskConical size={13} aria-hidden="true" />}
                id="voice-builtin-test-all"
                onClick={flow.runPipelineTest}
                disabled={testBlocked}
                title="逐个检查每一步有没有配好、本地模型是否就绪；想听真实效果用「试跑整个流程」"
              >
                逐项检查
              </Button>
              <Button
                variant={flow.recordingChain ? "danger" : "ghost"}
                size="sm"
                icon={flow.recordingChain ? <Square size={12} aria-hidden="true" /> : <Mic size={13} aria-hidden="true" />}
                id="voice-builtin-record-chain"
                onClick={() => void flow.toggleRecordChainTest()}
                disabled={Boolean((busy && !flow.recordingChain) || flow.mixBusy || flow.pipeline?.running || flow.openingMic)}
                title="用电脑麦克风录一句真话（最长 3.5 秒，再点立即结束），从 1.判停到 5.语音合成真实跑一遍"
              >
                {flow.recordingChain ? "说完点此送测…" : flow.openingMic ? "请求麦克风…" : "用麦克风试跑"}
              </Button>
              {recommendedAction ? (
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<Check size={13} aria-hidden="true" />}
                  id="voice-builtin-use-recommended"
                  onClick={() => void flow.applyRecommended(recommended)}
                  disabled={testBlocked}
                  title={`${recommended.applied.length ? "先列出要换的环节，确认后才换" : "定位到模型表对应的一行"}：${recommendedTitle}`}
                >
                  {recommendedAction}
                </Button>
              ) : (
                <span className="m-vm-muted" id="voice-builtin-recommended-ok" title={recommendedTitle || undefined}>
                  {recommended.takenOver.length
                    ? `${recommended.takenOver.map((item) => item.label).join("、")}接管中（跳过），其余已是推荐模型`
                    : "已是推荐模型"}
                </span>
              )}
              <Button variant="ghost" size="sm" onClick={() => {
                flow.closeMoreMenu();
                historyRef.current.open = true;
                historyRef.current.querySelector("summary").focus();
              }}>
                批量实测与统计
              </Button>
              <Button
                variant="ghost"
                size="sm"
                icon={<KeyRound size={13} aria-hidden="true" />}
                id="voice-builtin-open-keys"
                onClick={() => {
                  flow.closeMoreMenu();
                  openKeyManagerDrawer();
                }}
                title="查看、替换或清理全部云端服务商与密钥"
              >
                管理全部密钥
              </Button>
            </div>
          </details>
        </div>
      </div>

      {colabActive ? (
        <Warn
          tone="info"
          id="voice-builtin-mix-colab-hint"
          action={(
            <LinkButton onClick={() => focusVoiceGroup("local-models", "voice-local-colab-bridge")}>
              管理接管
            </LinkButton>
          )}
        >
          Colab T4 临时接管中：大模型、看图与克隆合成已让位给云端 T4，关闭接管即刻恢复原配置。
        </Warn>
      ) : null}

      <div className="m-vm-flow-list">
        {views.map(({ key, label, view }) => {
          const stepResult = flow.pipeline?.results?.[key];
          const warning = !["off", "energy"].includes(view.source) && !isBuiltinModelSectionReady(key, status);
          const picker = <>
            <span className="m-vm-muted">切换来源立即生效</span>
              <select
                className="m-vm-select"
                value={view.selectValue}
                disabled={testBlocked}
                onChange={(e) => void flow.handleSelectSource(key, label, e.target.value)}
                id={`voice-builtin-mix-select-${key}`}
                aria-label={`${label}当前使用模型`}
              >
                {view.options.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
          </>;
          const result = stepResult ? (
                <span
                  className={`m-vm-flow-test${stepResult.ok ? " is-ok" : stepResult.ok === false ? " is-fail" : ""}`}
                  id={`voice-builtin-test-${key}`}
                  role={stepResult.ok === false ? "alert" : undefined}
                >
                  {stepResult.running
                    ? "测试中…"
                    : `${stepResult.skipped ? "—" : stepResult.ok ? "✓" : "✗"} ${stepResult.detail}`}
                </span>
              ) : null;
          return <StepContext.Provider key={key} value={{ name: key, selected, select, picker, result, warning }}>
            {key === "vad" ? <ModelStep id="builtin-model-vad" title={label} summary={view.activeText}>{addons}</ModelStep>
              : key === "jev" ? <BuiltinJevGroup builtin={builtin} />
                : <BuiltinModelGroup section={key} builtin={builtin} />}
          </StepContext.Provider>;
        })}
        <StepContext.Provider value={{ name: "vision", selected, select }}>
          <VoiceVisionCard status={status} onStatus={setStatus} onNavigate={onNavigate} />
        </StepContext.Provider>
      </div>

      {flow.pipeline?.summary ? (
        <Warn tone={flow.pipeline.summary.ok ? "info" : "warn"} id="voice-builtin-test-summary">
          <div>{flow.pipeline.summary.text}</div>
          {flow.pipeline.chainMeta ? (
            <div className="m-vm-chain-meta" id="voice-builtin-chain-meta">
              {flow.pipeline.chainMeta.firstAudioText ? (
                <span
                  className="m-vm-tag is-info"
                  id="voice-chain-first-audio"
                  title={flow.pipeline.chainMeta.firstAudioHint}
                >
                  {flow.pipeline.chainMeta.firstAudioText}
                </span>
              ) : null}
              {flow.pipeline.chainMeta.seedSource ? <span>音源：{flow.pipeline.chainMeta.seedSource}</span> : null}
              {flow.pipeline.chainMeta.recognizedText ? (
                <span>识别：<b>“{flow.pipeline.chainMeta.recognizedText}”</b></span>
              ) : null}
              {flow.pipeline.chainMeta.replyText ? (
                <span>回复：<b>“{flow.pipeline.chainMeta.replyText}”</b></span>
              ) : null}
              <span className="m-vm-actions">
                {flow.pipeline.chainMeta.inputAudioUrl ? (
                  <Button
                    variant="sec"
                    size="sm"
                    icon={flow.playingSlot === "input" ? <Square size={12} aria-hidden="true" /> : <Volume2 size={13} aria-hidden="true" />}
                    id="voice-chain-play-input"
                    onClick={() => void flow.toggleChainAudio("input", flow.pipeline.chainMeta.inputAudioUrl)}
                  >
                    {flow.playingSlot === "input" ? "停止原音" : "听测试原音"}
                  </Button>
                ) : null}
                {flow.pipeline.chainMeta.replyAudioUrl ? (
                  <Button
                    variant="sec"
                    size="sm"
                    icon={flow.playingSlot === "reply" ? <Square size={12} aria-hidden="true" /> : <Volume2 size={13} aria-hidden="true" />}
                    id="voice-chain-play-reply"
                    onClick={() => void flow.toggleChainAudio("reply", flow.pipeline.chainMeta.replyAudioUrl)}
                  >
                    {flow.playingSlot === "reply" ? "停止试听" : "试听合成回复"}
                  </Button>
                ) : null}
              </span>
            </div>
          ) : null}
        </Warn>
      ) : null}

      <ModelTestHistory historyRef={historyRef} disabled={testBlocked} />
      <EnableWaitingLines status={status} setStatus={setStatus} />

      {flow.mixBusy ? (
        <Warn tone="info" aria-live="polite" id="voice-builtin-mix-busy">
          {mixBusyLabel(flow.mixBusy)}
        </Warn>
      ) : null}

      {flow.mixNote ? (
        <Warn tone={flow.mixNote.ok ? "info" : "warn"} id="voice-builtin-mix-status">
          {flow.mixNote.text}
        </Warn>
      ) : null}
    </div>
  );
}

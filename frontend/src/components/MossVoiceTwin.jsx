import React, { useEffect, useRef, useState } from "react";
import { ChevronDown, ChevronUp } from "lucide-react";
import { readFoldOpen, writeFoldOpen } from "../foldState.js";
import { isMossTwinConversing, mossEyeCorePalette, mossEyeTwinView } from "../voiceState.js";
import { MossEye } from "./MossEye.jsx";

const FOLD_ID = "voice-moss-twin";

const BUILTIN_OFFLINE_LABEL = { loading: "检测中…", error: "读取状态失败", stopped: "服务未启" };

function resolveStateBadgeLabel({ visualState, mode, serviceState }) {
  if (visualState === "offline") return mode === "builtin" ? BUILTIN_OFFLINE_LABEL[serviceState] : "未连接";
  if (visualState === "waiting") return "待连小智";
  if (visualState === "idle") return mode === "builtin" ? "小智待命" : "云端已连";
  if (visualState === "listening") return "正在听";
  if (visualState === "thinking") return "思考中";
  if (visualState === "speaking") return "播报中";
  if (visualState === "pulse") return "执行指令";
  if (visualState === "alert") return "待批准";
  return "待命";
}

/**
 * 语音中心状态卡（默认单行；点击或正在对话时展开完整声波与指标，手动展开 / 收起记在本机）：
 * - builtin：真实 PCM 振幅驱动机械眼光圈与对称声波 + 会话阶段/识别字数/已播句数；
 * - official：同步小智云端连接状态、指令帧数与最近调用。
 */
export function MossVoiceTwin({
  mode = "official",
  status = null,
  builtinStatus = null,
  builtinError = "",
  mcpStatus = null,
  approvalCount = 0,
}) {
  const twin = mossEyeTwinView({
    mode,
    status,
    builtinStatus,
    builtinError,
    mcpStatus,
    approvalCount,
  });
  const stateBadgeLabel = resolveStateBadgeLabel(twin);
  const palette = mossEyeCorePalette(twin.visualState);
  const levelRatio = Math.max(0, Math.min(1, (Number(twin.level) || 0) / 100));
  const conversing = isMossTwinConversing(twin.visualState);

  const rootRef = useRef(null);
  const gazeRafRef = useRef(0);
  const [focusPulse, setFocusPulse] = useState(false);
  const [manualOpen, setManualOpen] = useState(() => readFoldOpen(FOLD_ID, false));
  const setOpen = (open) => {
    setManualOpen(open);
    writeFoldOpen(FOLD_ID, open);
  };
  const expanded = conversing || manualOpen;

  useEffect(() => () => {
    if (gazeRafRef.current) cancelAnimationFrame(gazeRafRef.current);
  }, []);

  const handlePointerMove = (e) => {
    const el = rootRef.current;
    if (!el) return;
    const clientX = e.clientX;
    const clientY = e.clientY;
    if (gazeRafRef.current) return;
    gazeRafRef.current = requestAnimationFrame(() => {
      gazeRafRef.current = 0;
      const node = rootRef.current;
      if (!node) return;
      const rect = node.getBoundingClientRect();
      if (!rect.width || !rect.height) return;
      const nx = Math.max(-1, Math.min(1, ((clientX - rect.left) / rect.width - 0.25) * 2));
      const ny = Math.max(-1, Math.min(1, ((clientY - rect.top) / rect.height - 0.5) * 2));
      node.style.setProperty("--eye-gaze-x", nx.toFixed(3));
      node.style.setProperty("--eye-gaze-y", ny.toFixed(3));
    });
  };

  const handlePointerLeave = () => {
    if (gazeRafRef.current) {
      cancelAnimationFrame(gazeRafRef.current);
      gazeRafRef.current = 0;
    }
    rootRef.current?.style.setProperty("--eye-gaze-x", "0.000");
    rootRef.current?.style.setProperty("--eye-gaze-y", "0.000");
  };

  const triggerFocusPulse = () => {
    setFocusPulse(false);
    requestAnimationFrame(() => setFocusPulse(true));
  };

  if (!expanded) {
    return (
      <div
        ref={rootRef}
        className={`moss-twin moss-twin--compact moss-twin--${twin.visualState}`}
        id="voice-moss-twin"
        data-mode={twin.mode}
        data-visual-state={twin.visualState}
        data-tempo={palette.tempo}
        data-expanded="false"
        style={{
          "--moss-twin-level": levelRatio.toFixed(2),
          "--eye-gaze-x": "0.000",
          "--eye-gaze-y": "0.000",
          "--moss-accent": palette.accent,
        }}
        role="region"
        aria-label="MOSS 语音状态"
      >
        <button
          type="button"
          className="moss-twin-compact-btn"
          id="voice-moss-twin-toggle"
          aria-expanded="false"
          onClick={() => setOpen(true)}
          title="点击展开语音状态详情"
        >
          <span className="moss-twin-compact-eye" aria-hidden="true">
            <MossEye state={twin.visualState} level={twin.level} size="sm" className="moss-twin-compact-svg" />
          </span>
          <span className="moss-twin-state-pill" id="voice-moss-twin-state">
            <span className="moss-twin-dot" aria-hidden="true" />
            <b>{stateBadgeLabel}</b>
          </span>
          <span className="moss-twin-compact-headline" id="voice-moss-twin-headline" title={twin.headline}>
            {twin.headline}
          </span>
          <span className="moss-twin-source" id="voice-moss-twin-source">
            <b>{twin.sourceBadge}</b>
          </span>
          <span className="moss-twin-compact-more">
            <span>展开</span>
            <ChevronDown size={14} aria-hidden="true" />
          </span>
        </button>
      </div>
    );
  }

  return (
    <div
      ref={rootRef}
      className={`moss-twin moss-twin--${twin.visualState}${focusPulse ? " moss-twin--focus-pulse" : ""}`}
      id="voice-moss-twin"
      data-mode={twin.mode}
      data-visual-state={twin.visualState}
      data-tempo={palette.tempo}
      data-expanded="true"
      style={{
        "--moss-twin-level": levelRatio.toFixed(2),
        "--eye-gaze-x": "0.000",
        "--eye-gaze-y": "0.000",
        "--moss-accent": palette.accent,
      }}
      onPointerMove={handlePointerMove}
      onPointerLeave={handlePointerLeave}
      role="region"
      aria-label="MOSS 语音状态"
    >
      <div className="moss-twin-ocular">
        <div
          className="moss-twin-lens-wrap"
          aria-hidden="true"
          onClick={triggerFocusPulse}
          onAnimationEnd={() => setFocusPulse(false)}
          title="戳一下 MOSS 的眼睛"
        >
          <MossEye state={twin.visualState} level={twin.level} size="lg" className="moss-twin-svg" />
        </div>

        <div
          className="moss-twin-wave"
          id="voice-moss-twin-wave"
          aria-hidden="true"
        >
          {twin.bars.map((height, index) => {
            const distFromCenter = Math.abs(index - 5.5);
            return (
              <span
                key={index}
                className="moss-twin-bar"
                style={{
                  "--bar-h": `${height}%`,
                  "--bar-idx": index,
                  "--bar-dist": distFromCenter.toFixed(1),
                }}
              />
            );
          })}
        </div>
      </div>
      <div className="moss-twin-hud">
        <div className="moss-twin-head">
          <span className="moss-twin-state-pill" id="voice-moss-twin-state">
            <span className="moss-twin-dot" aria-hidden="true" />
            <b>{stateBadgeLabel}</b>
          </span>
          <span className="moss-twin-head-end">
            <span className="moss-twin-source" id="voice-moss-twin-source">
              <b>{twin.sourceBadge}</b>
              <span>{twin.sourceLabel}</span>
            </span>
            {!conversing && (
              <button
                type="button"
                className="btn btn-ghost moss-twin-collapse-btn"
                id="voice-moss-twin-toggle"
                aria-expanded="true"
                onClick={() => setOpen(false)}
              >
                <span>收起</span>
                <ChevronUp size={13} aria-hidden="true" />
              </button>
            )}
          </span>
        </div>

        <div className="moss-twin-headline" id="voice-moss-twin-headline">
          {twin.headline}
        </div>
        <div className="moss-twin-subline mono" id="voice-moss-twin-subline">
          {twin.subline}
        </div>

        <div className="moss-twin-metrics" id="voice-moss-twin-metrics">
          {twin.metrics.map((item) => (
            <div key={item.label} className="moss-twin-metric">
              <span className="moss-twin-metric-k">{item.label}</span>
              <strong className="moss-twin-metric-v mono">{item.value}</strong>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
export default MossVoiceTwin;

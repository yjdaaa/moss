import React from "react";
import { BuiltinModelGroup } from "./BuiltinModelGroup.jsx";
import { BuiltinJevGroup } from "./BuiltinJevGroup.jsx";
import { BuiltinFlowOverview } from "./BuiltinFlowOverview.jsx";
import { useBuiltinPipeline } from "./useBuiltinPipeline.js";
import "./builtinModels.css";

/** 内置服务顶部交互式「对话流程（5 步）」总览 + 原地各环节配置卡片。 */
export function BuiltinModelGroups({ builtin }) {
  const { status } = builtin;
  const flow = useBuiltinPipeline(builtin);
  if (!status || status.error) return <p className="m-vm-muted">{status?.error || "正在读取内置服务状态…"}</p>;
  return (
    <div className="m-vm-surface">
      <BuiltinFlowOverview builtin={builtin} flow={flow} />
      <div className="m-vm-section-h">云端与自建服务</div>
      <BuiltinModelGroup section="asr" builtin={builtin} />
      <BuiltinModelGroup section="llm" builtin={builtin} />
      <BuiltinModelGroup section="tts" builtin={builtin} />
    </div>
  );
}

/** Jev 云端配置（高级）：排在语音识别 / 大模型 / 语音合成 / 视觉理解之后，由语音中心页单独摆放。 */
export function BuiltinJevModelGroup({ builtin }) {
  if (!builtin.status || builtin.status.error) return null;
  return <BuiltinJevGroup builtin={builtin} />;
}

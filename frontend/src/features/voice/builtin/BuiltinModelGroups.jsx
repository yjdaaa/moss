import React from "react";
import { BuiltinFlowOverview } from "./BuiltinFlowOverview.jsx";
import { useBuiltinPipeline } from "./useBuiltinPipeline.js";
import "./builtinModels.css";

export function BuiltinModelGroups({ builtin, section, onNavigate, addons }) {
  const { status } = builtin;
  const flow = useBuiltinPipeline(builtin);
  if (!status || status.error) return <p className="m-vm-muted">{status?.error || "正在读取内置服务状态…"}</p>;
  return <BuiltinFlowOverview builtin={builtin} flow={flow} section={section} onNavigate={onNavigate} addons={addons} />;
}

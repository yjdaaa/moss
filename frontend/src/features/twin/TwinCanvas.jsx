import React from "react";
import { TwinStage3D } from "../../components/TwinStage3D.jsx";

/**
 * 专供 TwinSheet 通过 React.lazy 动态导入的三维画布包装：
 * 只有打开「立体看看」弹层时才触发本模块与 Three.js 代码下载，平时零加载开销。
 */
export default function TwinCanvas({
  workspace,
  toolpath,
  pose,
  playback,
  view = "machine",
  theme = "light",
}) {
  return (
    <TwinStage3D
      workspace={workspace}
      toolpath={toolpath}
      pose={pose}
      playback={playback}
      showRapid={false}
      followHead={false}
      minimal
      view={view}
      theme={theme}
    />
  );
}

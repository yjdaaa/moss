// 数字孪生核心纯逻辑入口：
// 1. G-code 刀路解析（实现位于 src/twin/parseGcodeToolpath.js）
// 2. GRBL / FluidNC <State|MPos|WPos|Bf|FS|Pn|Ov|SD> 实时遥测报文解析（实现位于 shared/lib/grblStatus.js）
// 3. 播放时间轴与位姿插值、工作区/板材空间包络与硬件通道一致性判定（拆分为同目录子模块）
export { parseGcodeToolpath, parseGcodeWords } from "../../twin/parseGcodeToolpath.js";
export { parseGrblStatusReport } from "../../shared/lib/grblStatus.js";
export * from "./twinPose.js";
export * from "./twinWorkspace.js";
export * from "./twinHardwareState.js";

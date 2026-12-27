# 立体看看 `/device/twin` 行为契约

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件保留原 `§10` 编号；对应 `frontend/src/features/twin/`、`src/twin/`）。

## 10. 立体看看 `/device/twin`

- 设备页 `/device/twin` 与旧书签 `/twin` 都打开 `features/twin/TwinSheet.jsx`，关闭后分别回设备和首页。做作品和画板保留轻量预览。设备入口使用 `DeviceTwin`，三处共用 `TwinControls` 和 `TwinStage3D`。
- 设备入口优先显示传入的任务，否则查最近刀路。没有历史时保留标明来源的内置演示，读取任务失败时显示错误，避免把其他刀路误认成当前任务。
- 首帧按整机视角取景，底部可切换看机器 / 看图案，播放、暂停和拖动进度。跟随实时信号时显示状态。更多里有推演、跟随任务、实机坐标三种来源，视角和读数开关、历史任务、本地文件、板材、行程、遥测与安全状态。
- **Three.js 3D 翼宿 V1.0 真实机台、打印件总成与材料/坐标联动**：
  - 严格按《大鱼 DIY 翼宿 V1.0 图纸包》全套 STEP / DXF 建模，包含 `193×222×6mm` PETG 底板、`121.9×121.9×4.5mm` 排烟槽切割垫板、默认 `100×100mm` 可调有效雕刻工作区（支持 `100×100mm` 满行程 / `90×90mm` 安全区一键切换与 `20–2000mm` 行程微调，上限为 `twinState.js::MAX_XY_TRAVEL_MM`）、`3×140mm MGN9H` 线性导轨、后置双 `42` 步进电机与 `Ø8×186mm` 联动光轴、前置 Y 轴惰轮调节块与星形手拧螺帽、后置 `4028` 排烟风扇与 `G3` 主板盖、可开关的 `3mm` 半透防激光亚克力护罩（顶部观察板 `186.8×213mm` + 前遮光板 `158×107mm`），以及由《X轴连接件》《激光头转接板_5W》（含双侧竖向调焦滑槽与 M3 螺丝）《同步带卡齿》《线束固定器》与 `24V 5W` 散热鳍片激光头组成的移动刀头总成。
  - 3D 视口底部边框提供上下拖拽调节手柄（`.twin-stage-resize-handle`，支持 `220px ~ 960px` 放大/缩小 3D 工作台高度，拖拽过程同步更新 Three.js 渲染缓冲区并立即重绘，且在高度小于 `520px` 时对垂直 `fov` 做平滑补偿，双击恢复默认 `520px`，高度存 `localStorage` 键 `moss_yisu_stage_height_v1`）；
  - 视口右侧竖排视角栏末尾的「收起」按钮（aria-label「收起浮层」，状态存 `localStorage` 键 `moss_yisu_hud_collapsed_v1`）收起后隐藏左上读数卡、视角栏与底部图例，仅保留左上角「展开浮层」胶囊，避免遮挡 3D 工作台。
  - 每次进入按刀路尺寸、零偏移显示板材（并支持一键 `1:1 同步刀路尺寸`、`外扩 +10mm`、`铺满台面` 及通过数字输入框 + 拖动滑块自由调节外框宽高 `W/H` 与台面起点坐标 `X0/Y0`）；2026-11-27（r72）已删除不改真实刀路的材料内偏移控件，`loadTwinMaterialConfig` / `saveTwinMaterialConfig` 强制材料内偏移恒为 `0` 并清理本地存储遗留的偏移字段，保证 3D 预览与真实刀路一致。
  - 右栏「刀路源与任务同步」仅在导入本地 `.gcode/.nc` 文件时显示「当前本地文件」（内置演示与下拉已选任务不再重复挂载「当前挂载刀路」框），3D 场景摆位去掉重复的「材料外框尺寸与台面起点」状态胶囊头，行程调节区去掉与 X/Y 输入重复的「当前有效工作区」只读格（保留整行宽 `#twin-limits-source`「行程来源」）；左栏 `.twin-left-col` 仅在宽屏且视口高度足够（`min-width: 761px` 且 `min-height: 820px`）时吸顶并限高纵向滚动，确保矮视口下底部缩放手柄与时间轴可直接滚出可见。
- **三种信号源驱动模式（`resolveTwinHeadPose`）**：标签行只在「加工下发同步」下另显示坐标来源 `#twin-pose-source`（实机坐标 / 下发进度 / 断点记录，标签看不出来），另两种模式不重复；「限位与安全开关」只有读到正常才用绿勾，未读到、配置未知或未配置用灰色问号，没有刀路时也不显示绿色的行程通过提示（r136）。
  1. `离线刀路推演 (sim)`：
     - 解析当前/最近 workflow 或本地导入 `.gcode/.nc` 的 G-code（`parseGcodeToolpath`），按每段运动长度与实际进给速度 `F`（`mm/min`）推算物理加工总时长（`estimatedSeconds = cutSeconds + rapidSeconds`），并在回放与进度条拖拽（`resolvePoseAtProgress`）中按各段真实物理耗时 `cumulativeSeconds` 严格 **1:1 实时同步推演**（不进行人工倍速缩放），支持播放/暂停、重置、按段单步与循环（「循环」默认关闭 `simLoop = false`，按钮 `#btn-twin-loop` 显示 `循环：开启 / 循环：关闭`，未开启时推演到 `100%` 立即停止并不再循环雕刻）；
     - 3D 视口使用原生非 passive `wheel` 监听缩放，不连带滚动整页；「更多 / 收起」按 `twin-timeline` 记忆展开状态，收起后仍可查看进度。
  2. `加工下发同步 (job)`：轮询 `/api/workflow {action:"status"}`，按 `send_result.lines_sent` 实时定位已加工轨迹（`resolvePoseAtLine`），并自动消费流式发送/脱机监控期间固件 `$RI=200` 或 `?` 回传的 `send_result.last_status_report` 实时 `<Run|MPos|WPos|FS>` 报文，融合驱动 3D 激光头物理坐标、功率与遥测面板。
  3. `实机遥测映射 (telemetry)`：
     - 「控制器实时遥测」卡顶部展示与工作台共用的紧凑连接摘要 `#twin-conn-summary`（`方式 · 地址 · 状态`）及「修改连接」按钮 `#twin-open-connection`（打开统一 `DeviceConnectionModal`）；
     - 空闲或点动时通过 `/api/safe-action {action:"status"}` 只读采样控制器 `<State|MPos|WPos|Bf|FS|Pn|Ov|SD>` 报文（`parseGrblStatusReport`），任务运行期间同步复用 `send_result.last_status_report`（免抢占独占串口），展示机械/工作坐标、规划器与串口缓冲余量、限位/门开/急停引脚状态；支持手动调节工作区范围或通过 `/api/connection/check` 同步实机 `$CD` / GRBL 物理行程并自动做刀路越界预警。
- **安全边界**：
  - 离线推演与本地 G-code 导入不触碰硬件；同步外设、实时遥测与发起只读 `status`（`?`）采样前统一经 `twinState.js::resolveTwinChannelSyncState` 校验 `connectedTargetMismatch` 与通道连通态——未连接或所选通道与已连通通道不一致时不绘制实时坐标与外设、自动停掉并禁用刷新与 2 秒自动轮询并在 `#twin-channel-unconnected-notice` 提示「所选通道未连接」，避免打开未握手串口或覆写全局连接摘要；页面常驻 `0x18` 急停按钮。
  - 画板气泵三态（`deviceConnection.js::resolveAirAssistCapability`）仅在已连接、通道匹配且含实时原始字段时直接用实时值，否则回退 `moss.machineFeatures.v1` 缓存，`main.jsx` 轮询 `/api/system/info` 收到 `verified_connection_capabilities` 变化（含补握手完成）时刷新本地气泵与行程缓存；
  - 同址换机清空本地运动参数广播 `MACHINE_MOTION_EVENT` 时叠加后端手填运动参数（`overlayBackendManualMotion`），并直接应用 `/api/connection/check` 返回的最新权威 `machine_profiles` 快照。
- 2026-11-05：切换最近任务时刀路请求带序号守卫，旧任务较慢返回的 G-code 不覆盖新选中的任务或本地导入的文件；3D 视口重建前用 `threeDispose.js::clearAndDispose` 递归释放几何体 / 材质 / 贴图，卸载时释放整个场景并 `renderer.forceContextLoss()`；拖动板材起点 / 雕刻位置滑块只平移板材、原点坐标轴与零点环，不再重建整台机台（浏览器测试 `tests/twin-estop.browser.mjs`）。
- 2026-11-07 3D 视口改版（`TwinStage3D.jsx`）：
  - 渲染改为透明画布叠 CSS 影棚渐变背景、ACES 色调映射、室内反射环境（`RoomEnvironment`）与主光软阴影，机台落在只接收阴影的地面上；打印件 / 电机 / 板材改用圆角盒体，实体件只留极淡棱线；配色改为石墨灰打印件、银色导轨与滑块、黑色阳极氧化叠片散热激光头，只在手拧螺帽与线夹点缀 MOSS 紫。
  - 默认视角改为「整机」斜 45°，视角切换平滑过渡；「护罩」按钮只切换亚克力顶盖、前遮光板、上侧框与铰链卡扣，默认隐藏（背板、风扇、主板盖始终显示）。
  - 「刀路」「俯视」视角下龙门与激光头渐变为半透明且不投影（用户决定），透过它们看到落点与烧灼痕迹，其他视角恢复实体；为此龙门组改用独立材质副本，不影响机架共用材质。
  - 板材上表面为材料底纹画布（木材带年轮纹理），已完成的出光段按功率增量画成烧灼痕迹（木材 / 皮革 / 纸深褐、亚克力雾白、金属浅灰），进度倒退、换刀路或改偏置时从头重画；待雕刻青色线只画未完成部分，G0 空移为紫色虚线；出光时为细亮的蓝紫光束 + 落点辉光，不出光时只在板面显示定位环；尾迹只取激光头身后约 12mm。
  - 已雕刻顶点数改为前缀和查询，大文件不再每帧遍历全部线段。
  - 浮层改为左上读数卡（出光状态、X / Y / Z、F）、右侧竖排视角栏（整机 / 刀路 / 俯视 / 前视 / 侧视，护罩 / 跟随 / 空移 / 提亮，复位 / 收起）与底部图例 + 机台规格。坐标映射、刀路偏移与缩放逻辑未改。
- 2026-11-08 渲染开销（`TwinStage3D.jsx`、`DeviceTwin.jsx`）：
  - 全应用复用一个 three.js 渲染器（`src/twin/stageVisuals.js::acquireTwinRenderer`），离开页面只释放场景（几何体 / 材质 / 贴图、灯光阴影贴图、`RoomEnvironment`）并把烧灼画布等 2D 画布尺寸清零，不再 `forceContextLoss`——macOS WebKit 上每新建、丢弃一次渲染器图形进程留下约 100 MB，复用后反复进出不再增长（取代 2026-11-05 的丢弃上下文做法）。
  - 改为按需渲染：推演进度、设备位置、拖动 / 滚轮视角、窗口尺寸变化时排一帧，只有视角过渡与护罩淡入淡出连续出帧；出光闪烁与风扇转动随位置更新推进，推演暂停或播完后画面静止不重画。
  - 高分屏渲染倍数上限 2 → 1.5；离线推演刷新限约 30 fps（进度仍按真实经过时间累计，总时长不变）；「出光中」指示点的脉冲改为伪元素 `transform` / `opacity` 动画（原 `box-shadow` 动画每帧重绘，暂停时也占约 13%～25% CPU）。
  - 浏览器测试 `tests/twin-render.browser.mjs`。
- 2026-11-14 用户决定（2026-11-29 r83 / r85 收紧渲染开销）：
  - 还原为原版流动等离子流体背景并固定空间锚点（`CyberBackground.jsx`、`styles/01-base.css`）：保留 WebGL 域扭曲 `fbm` 等离子流体画布（`.plasma-bg__fluid`，50% 分辨率 / 低帧自动降 33% / 限帧约 30 fps、片元内完成 1.15 倍饱和度增强、不强制 `low-power` 以便双显卡桌面端跟随 `tauri.conf.json` 的 `--force-high-performance-gpu` 走独显）、2D 闪烁星点（`.plasma-bg__stars`）、静态暗角（`.plasma-bg__vignette`）与 `64×64` 静态透明噪点平铺层（`.cyber-noise-overlay`），移除 `pointermove` 鼠标跟随视差偏移让等离子和星点在原地缓慢流动；
  - 滚动期间取消 `requestAnimationFrame` 空转并挂 `html[data-scrolling="true"]` 暂停卡片聚光遮罩重绘，停滚 `150ms` 后扣除暂停时长续播不跳帧；全程不调用 `gl.clear`，失焦/后台自动暂停、偏好减弱动画时保持静帧。

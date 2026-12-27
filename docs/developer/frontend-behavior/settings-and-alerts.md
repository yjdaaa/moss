# 设置导出、工作台自由画布与全局醒目提示行为契约

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件保留原 `§7`、`§11` 编号；对应 `frontend/src/features/settings/`、`shared/alerts/`、`shared/lib/`、`shared/workbench/`）。

## 设置与全局弹层

- 设置 → 高级的五个调机与测试入口见 [高级工具](ai-center.md)。服务端口与「完整过程记录」（`Disclosure`）收在同一「服务与过程记录」分组卡片内。
- 配对、关闭主窗口和小智接入申请使用 `Sheet`，分别聚焦配对码、取消、设备备注名。每次打开关闭询问都默认选收进托盘且不记住选择。接入申请仍按队列处理，保留设备核对和自动允许的额外确认。
- 启动失败弹层不能直接关闭，可重试。桌面端可打开日志，远程端可清除连接设置。选择菜单仍与原生控件同步，保留键盘选择、分组和禁用项。

## 7. 设置页的导出目录与导出流程

- 所有导出（画板 PNG / 场景 JSON、预览 G-code / 场景下载、材料库导出）都经 `frontend/src/saveFile.js` 的 `exportFile`；不得在组件里直接用 `<a download>`。
- Tauri 中调用宿主命令 `save_export_file`；返回 `null` 表示用户在“另存为”框中取消，提示“已取消导出”，不当作错误。
- 宿主返回 `export_dir_unavailable:<路径>|<原因>` 时弹出两个动作：“本次保存到下载文件夹”（带 `fallbackDefault: true` 只重试一次）与“重新选择”（调用 `pick_export_dir` 后重试；选择框取消则放弃）。关闭弹窗视为放弃。不得静默改存其他目录。
- 成功后弹出“导出完成”，可“打开所在文件夹”（`reveal_exported_file`）。
- “导出”分区只在桌面版 Tauri 显示（`shouldShowExportSettings`）；Android 与浏览器不显示。目录只能经 `pick_export_dir` 的系统选择框修改，没有路径输入框。
- 偏好设置各分区与工作台卡片可折叠，状态存 `localStorage` 键 `moss_ui_fold_<id>`（值 `open` / `closed`，读写失败时按默认值显示；`FoldHeader` 支持 `persist={false}` 会话内折叠与 `autoExpandKey` 状态推进自动展开，且偏好设置 `variant="section"` 分区标题右侧通过 `.ob-fold-summary` 展示当前已生效值的只读摘要；全站侧栏与卡片头去掉重复的英文徽标 `.ob-nav-tag` / `.ob-k`）。
  - 工作台与数字孪生卡内急停按钮（`#btn-estop-trigger` / `.btn-estop-large`）文案统一为「紧急停止（软件复位）」、`title="发送 0x18 软件复位；紧急情况请按机器实体急停"`，实时 `0x18` 行为不变；底部终端空态改为直白中文提示。
  - 工作台「加工反馈」卡（`wb-feedback`、`components/FeedbackPanel.jsx`）在无刀路且无反馈历史时默认收起成单行标题条，生成预览或加工完成（`completed`）后自动展开；反馈输入框上方提供常见症状快捷胶囊（`FEEDBACK_SYMPTOM_CHIPS`：刻太浅 / 发黑过焦 / 没切透 / 边缘断线 / 毛边，`applyFeedbackChip` 去重填入），后续提交与「采用并生成新预览」二次确认保持不变。
- 工作台“材质与参数”卡（n73，2026-11-08 用户决定）：
  - 显示材料库推荐的功率、速度；“这次自定义功率和速度”开关 `#wb-custom-params` 打开后可填功率 %、速度 mm/min、遍数（`#wb-custom-power` / `#wb-custom-feed` / `#wb-custom-passes`，`manualParamsPayload` 校验 1~100%、100~6000、1~5），生成文字 / 图片预览时提交 `manual_params`，只影响这一次、不写回材料库；上传 G-code 时开关不可用；
  - 刀路摘要 `#wb-actual-params` 显示这次实际参数、文字刻法与来源（`actualParamsText`）。
  - 连接检查握手成功的日志提示语音和 AI 也会默认用这个连接。
- 工作台“加工内容”与“加工监视舱”安全防呆闭环（2026-11-11）：
  - ①「矢量文字」提供 `#wb-text-style`（轮廓描边 `outline` / 实心填充（矢量密排线）`fill` / 排线填充（线距更宽、更快）`hatch` / 外框切割 `cut`；2026-11-16 起四种都先转矢量再规划路线，见融合技术书 r33，真实提交 `text_fill` 并与材料库推荐联动）与 `#wb-text-origin`（木牌中心 `center` / 左下角 `lower_left`）；
  - ②「图片处理」独立保存图片路径与本地原图缩略图（与「已有 G 码」互不串文件），提供 `#wb-image-width` / `#wb-image-height`（留空自动）与 `#wb-image-mode`（自动识别 `auto` / 照片灰度抖动 `dither` / 清晰黑白线条 `threshold`；2026-11-16 技术书 r38 对齐 LightBurn Image Mode 另增 Jarvis `jarvis` / Stucki `stucki` / Atkinson `atkinson` / 有序抖动 `ordered` / 网点 `halftone` / 报纸网点 `newsprint` / 素描 `sketch` / 灰度变功率 `grayscale`；
  - 选网点时显示 `#wb-image-halftone-cell`（mm，留空自动）与 `#wb-image-halftone-angle`（°，留空 45），选灰度时显示 `#wb-image-gray-min`（最小功率 %，最大功率即本次功率）与提示；
  - 所有模式另有 `#wb-image-dot-width`（点宽补偿 mm，留空不补偿）、位图扫描时的 `#wb-image-midtone` 中间调滑块（2026-12-13 r107 / r111，滑块常用范围 0.5～2、步长 0.05，校验与提交区间对齐后端与 MCP 0.4～2.5，超出滑块范围时滑块夹紧端点、文案与提交仍保持实际值；纯逻辑 `workbenchParams.js::resolveImageMidtone`：用户**没动过**滑块时不提交 `midtone_gamma` 让机器 `photo` 中间调生效，滑块位置与 `#wb-image-midtone-value` 按 `purpose=photo` 推荐接口返回的 `midtone_gamma` 显示并标「这台机器实测」，无机器值时为「1.00 · 不调整」且预览签名与旧版一致；用户**动过**滑块（含拖回 1）就显式提交 `midtone_gamma`，有机器实测值时提供「恢复机器实测」`#wb-image-midtone-reset`；机器值或用户改动均使预览签名变化；矢量轮廓描边时隐藏）、`#wb-image-negative`（反相，石板 / 玻璃）与 `#wb-image-pass-through`（直通，不重采样）；
  - `imageParamsPayload` 只发送当前模式相关且已填写的字段，填错弹「图片参数填写有误」，这些输入都计入预览签名，隐藏模式的输入不计入），「创意画板」选项卡点击直接跳转 `/draw`；
  - 工作台「最近任务」回填（`recentTaskRecall` / `handleRecallTask`）仅在原任务含 `input.manual_params` 或 `regenerated_from` 时开启自定义参数，否则（含 G-code 任务）显式关闭自定义参数，同时补回任务级 `fill_options` / `cut_options` / `path_options` 与文字 `engrave_route`；
  - 材料实验室跳工作台写入 `"surface"` 等非数字厚度时，工作台与推荐查询先经 `normalizeNumericThickness` 规整为正数再请求，`MaterialModal` 支持对仅含 `surface` 条目的材料原位编辑（不新建 `3mm` 档），画板多图层对纯 `surface` 材料禁用「放入切割」并说明原因、推荐查询失败时留空显示「没有推荐参数」而非兜底 `80 / 400`、手改图层参数显示「已手动改」与「恢复推荐值」；画板采用加工反馈后同步回填左侧自定义功率 / 速度 / 遍数并刷新预览签名，工作台派生资产水合同步刷新过扫描说明 `fillNote`；
  - ③ 生成预览时记录左侧输入签名（`workbenchInputSignature`），后续只要修改文字、字高、刻法、起点、图片、宽高、材料、厚度或自定义参数，立即判定 `previewStale=true`，显示琥珀色 `#wb-stale-notice` 并禁用 `#wb-btn-send` 与 `#wb-btn-framing`，拦截误发上一轮旧刀路（此时点击「重新生成轨迹」无需二次覆盖确认）；
  - ④ 监视舱下发主按钮文案内聚为「开始雕刻」（`#wb-btn-send`），点击后先弹 `showConfirm` 核对目标设备、材料厚度、尺寸、参数与对刀起点（若当前刀路物理 SHA-256 与上次已下发的 `laser-forge-last-sent-sha256` 相同，升级为防原位重复烧穿危险提醒）；
  - 生成有效预览后显示紧凑辅助条 `#wb-secondary-actions`，含「先走边框」`#wb-btn-framing`（复用 `framingRequest`，`showConfirm` 确认后调 `/api/device/framing`）、「导出 G-code」`#wb-btn-export-gcode`（走 `exportFile`）及发送中的「暂停取消（记断点）」`#wb-btn-cancel`，轮询失联安全提示 `pollSafetyNotice` 显示在监视舱急停按钮上方（`#wb-poll-safety-notice`，`role="alert"`），底部流式进度栏仅在有下发行数或进入发送/终态时渲染并由 `workbenchStatusLabel` 显示中文状态说明。
- 工作台自由画布（2026-10-18 / 2026-10-20 / 2026-10-23 用户决定；2026-12-01 n191 抽离公共标定与子 Hook）：
  - `pages/HomePage.jsx`（五张卡：通信链路 / 加工内容 / 材质与参数 / 加工监视舱 / 加工反馈，默认排布 `DEFAULT_LAYOUT` 为**左窄右宽双栏**——左栏 16 列竖排 `link` / `source` / `material`，右栏 32 列上方 `monitor`、下方紧贴 `feedback`，存储键 `moss_wb_layout_v3`；素材与图片预览在 `components/workbench/useWorkbenchAssets.js`，通信链路 / 加工内容各工具 / 材质与参数 / 加工监视舱的卡片界面在 `components/workbench/`，2026-11-16 拆分；与画板共用 `src/useLaserMachineCalibration.js` 维护机器标定、行程、运动参数、走边框轮廓与材料层回填）接入 `components/WorkbenchCanvas.jsx` 与 `WbCard`，每张卡有独立的栅格位置与宽高，解锁后可拖动、可缩放、可跨列、可折叠收起。
  - **48 列栅格**（列是 `1fr`）+ **4px 行单位**（行间 8px）：**拖动过程按像素跟手**（直接写 `transform` / `width` / `height` 并实时钳制在画布合法列边界与最小宽高内，不重排），**松手才吸附到栅格并让位**，落点步进约 27–33px（宽）/ 12px（高）。
  - 拖卡片顶部移动；展开卡片有**四条边 + 四个角共 8 个把手**（`[data-wb-resize]`，光标随方向变化）改宽高；与其它卡相交时把对方往下推（不允许重叠）。
  - **表单类卡片自动贴合内容高度与双栏底边对齐**（`fitCardRows` + `alignDualColumns`）：除带弹性视口的 `monitor`（`.chamber-viewport` 设为 `flex: 1 1 180px` 自动吸收高度）外，其余卡片通过 `ResizeObserver` 监听 `.wb-card-content` 实际高度并自动换算栅格行数（双击上下缩放把手也可恢复自动贴合），消除卡片底部大片空白框；
  - 且在双栏默认列位置下，若用户未手动拖拽过 `monitor` 高度且 `monitor` 未折叠，`monitor` 自动随左栏总高度伸缩使左右两栏底边齐平（消除切换工具或折叠左栏卡片时的单侧留白）。
  - **折叠时高度收成标题条**（8 行 ≈ 88px，卡片主体隐藏且移除纵向缩放把手、禁止滚轮下滑或往下拉高），同列下方关联卡片自动往上贴合消除空白洞，展开或调高时再将同列下方卡片推回（`reflowVertical`）；`WbCard` 用 MutationObserver 盯 `FoldHeader` 的 `data-open` 交给画布。
  - 滚动在卡片内层 `.wb-card-body`，边缘留给把手。
  - 纯逻辑在 `src/workbenchLayout.js`（`LAYOUT_VERSION = 5`、`MIN_ROWS = 10`、`settle`、`reflowVertical`、`normalizeLayout`、`readLayout` / `writeLayout` / `clearLayout`，单元测试 `tests/workbenchLayout.test.mjs`）；**每次进入默认锁定**（2026-12-23，r130）：挂载时恒为锁定态，只从记忆恢复位置与大小（不再保存锁定字段，旧记录里的 `locked` 忽略）；
  - 手动拉过的高度随布局落盘，刷新、切页或收起后都不被内容自适应覆写，收起的卡片按 8 行（`ROWS_COLLAPSED`）原样存取、读取时不重排，双击上下把手或还原默认布局才清除；拖拽 / 缩放途中重新锁定会立即放弃本次操作，不改布局也不落盘；锁定时不渲染任何把手、不能拖动缩放、标题栏不出现抓取光标。
  - 锁定开关 `#wb-layout-lock` 经 Portal 直接放在顶栏 `#ob-top-page-actions`（`aria-pressed` 表示是否锁定，锁定显示「布局已锁定」，解锁后变琥珀色「调整布局中 · 完成锁定」），仅解锁时在旁边显示「还原默认布局」`#wb-layout-reset`，还原后仍停在调整态；原「布局」菜单已移除。
  - 窗口宽 ≥ 1280px 且顶栏没有空跑 / 新版本提示时显示文字，其余收成图标（保留 `aria-label` 与 `title`）；顶栏按解锁后的总宽预留位置，解锁前后 `#nav-estop` 不挪位。
  - `≤ 760px` 单列时首行固定为标题 + `#nav-estop`，解锁后 `title` 如实说明单列不可拖动。
  - 雕刻工作台「加工监视舱」顶部内置默认收起的「现场移头与对刀原点」折叠栏 `components/workbench/WorkbenchHeadJogPanel.jsx`（`#wb-head-jog`，折叠状态经 `foldState` 键 `moss_ui_fold_wb-head-jog` 记忆，纯逻辑在 `registrationState.js` 的 `workbenchJogRequest` / `safeOriginActionRequest` / `resolveHeadJogGuard` / `planHeadSafeAction` / `createHeadSafeActionRunner`）：提供 `0.1 / 0.5 / 1 / 5 / 10 mm` 五档单步步长（`#wb-jog-step`，默认 `1 mm`、上限 `10 mm`，越界拒绝不截断，不提供连续点动、不提供出光按钮）、`X− / X+ / Y+ / Y−` 四向点动（`#wb-jog-x-minus` / `#wb-jog-x-plus` / `#wb-jog-y-plus` / `#wb-jog-y-minus`，复用 `jogRequest` 与 `estopTargetArgs`）、「设为工作原点」`#wb-jog-set-origin`（`set_origin`）、
  - 「回工作原点」`#wb-jog-return-origin`（`absolute_move X0 Y0`，发送 `G1 X0 Y0 S0 F1000` 激光关闭按指定速度移回）、「机械回零 `$H`」`#wb-jog-home`（`home`，固件 `$22=0` 时自动禁用并提示）与「解锁 `$X`」`#wb-jog-unlock`（`unlock`）；
  - 每次操作必先经 `showConfirm` 二次确认后才向 `/api/safe-action` 发送请求，严格模式（`MOSS_FUSION_STRICT=true`）下照既有 R3 门禁处理 `202 approval_required` 桌面审批，未配置连接、未握手探测、未连接、正在加工/走边框或在途执行时全部按钮禁用并在 `#wb-jog-reason` 说明原因，同步锁拦截快速连点防排队。
  - 加工监视舱在流式下发运行中显示实时功率 / 速度微调条 `#wb-live-override-bar`（`−10% / 100% / +10%`，目标严格取自正在运行任务的原通道 `resolveLiveOverrideTarget`，绝不随连接表单改动发往别的设备），并在 `#wb-live-override-status` 复用 `parseGrblStatusReport` 展示控制器状态报告中的当前 `Ov:` 倍率（进给 / 快移 / 主轴）；倍率非 100% 时，工作台与画板开刻/续雕确认框给出非阻断提示（r73）。
  - 监视舱在未生成轨迹时空态视口 `.chamber-viewport.is-empty` 设为 `flex: 1 1 96px; min-height: 96px`（矮屏压到紧凑高度保首屏露出主按钮，高屏弹性撑满消除中部空洞），生成预览后恢复 `.has-preview` 比例（展开 `#wb-head-jog` 时收紧预览视口最小高度，确保面板展开不把主操作与急停挤出 `1280×760` 首屏且不被 sticky 区遮挡），且刀路摘要、主按钮 `#wb-dispatch-actions`（「计算加工轨迹 / 开始雕刻 / 3D 孪生」）、卡内 `#btn-estop-trigger`（`0x18` 急停条）与进度栏所在的 `.job-dispatch-card` 在监视舱内 `position: sticky` 吸底常驻（展开 `#wb-registration`「两点对位」期间自动暂停 `sticky` 防止盖住对位控件），`1280×760` 首屏无需滚动即可见「计算加工轨迹」与急停。
  - “加工内容”选项是 `<button aria-pressed>`，`.wb-card-content` 为尺寸容器，窄于 340px 时排成 2×2。
  - 窗口宽 761–1200px 时自动排成两栏并排（`stackTwoColumns`：按卡片中心分左右两栏、各栏按原顺序紧贴堆叠，窄的一侧至少 20/48，宽度 ≥ 40 列的卡仍占满整行；画布换成真正的 2 列网格 `.ob-canvas--two`，因为 48 列网格的列间距在 960px 窗口下就比画布宽；位置只用于显示、不写回记忆；期间不能移动卡片、不能改宽，只保留上下边框把手调高度，高度照常写回记忆），≤ 760px 才由 CSS 退回单列堆叠（2026-11-07 r24）。
  - 数字孪生舱同样在 ≤ 1180px 时保持左右并排（`minmax(0, 1.35fr) minmax(280px, 1fr)`），≤ 760px 才上下堆叠。
  - 拖动带 4px 阈值，拖拽只认发起它的指针（`pointerId`）；松手时只忽略落在原卡片标题条里的那一次 click，避免顺带把卡片折叠，其他元素（尤其顶栏急停）的点击一律放行。
  - 浏览器测试 `tests/workbench-layout.browser.mjs`、`tests/usability-layout.browser.mjs`。
- 创作画板由 `pages/DrawPage.jsx` 组合 `features/draw` 的工具条、底栏、弹层和操作逻辑。单行状态条 `DrawStatus.jsx` 显示当前操作、工具提示与独立同步告警。弹层打开时告警移到面板顶部，恢复同步后清除。窄屏先收起工具提示，给同步告警留位置。见 `tests/draw-ai-bar.browser.mjs`。

## 11. 全局醒目提示与系统通知（2026-12-05，融合技术书 r89）

只做展示与导航，不执行任何动作：提示卡和系统通知上的按钮只把用户带到现有界面（审批卡、工作台、语音中心某个分组），批准、开始、停止、急停、推送都仍在原处由用户自己操作。页面不会因为点提示发出任何写请求（`tests/alerts.browser.mjs` 断言）。

- **结构**：
  - 纯逻辑 `alertsState.js`（检测函数 `(记忆, 快照, 时间) → 事件`、提示栈归约、通知计划、「桌面通知」偏好；单元测试 `tests/alertsState.test.mjs`）；数据汇集 hook `useAlerts.js`；展示 `components/AlertStack.jsx`（挂在 `main.jsx` 顶栏之后，样式 `styles/17-alerts.css`）；系统通知发送方 `alertNotifier.js`（Tauri / 浏览器 `Notification` / 无操作三选一）；
  - 前端才知道的信号（用户点了停止、后台准备由谁发起）`alertSignals.js`，由 `voiceApi.js` 在调用前后记下。
- **展示**：
  - 2026-12-06（融合技术书 r92）起由右上角小卡升级为**屏幕顶部居中醒目横幅**（`left: 50%; transform: translateX(-50%); width: min(560px, calc(100vw - 24px))`、`≤ 720px` 为 `width: calc(100vw - 16px)`，`z-index: 95`，不新增 `backdrop-filter`；`Navbar` 将头部实测视口底部 `getBoundingClientRect().bottom` 写入 `--ob-top-bottom` 并随 `ResizeObserver`、`resize`、`scroll` 同步，横幅按 `top: calc(var(--ob-top-bottom, var(--ob-top-h, 52px)) + 10px)` 定位在顶栏下方，宽屏精简顶栏 `.ob-top--compact` 与 `≤ 900px` 窄屏顶部静态导航条 / 双行折行顶栏下均自动避让 `#nav-estop` 急停按钮与状态胶囊），配 36×36 分级图标徽章、14.5–15px 加粗标题与高对比度操作按钮；
  - 红 = 安全（`role="alert"`）、黄 = 需要处理、绿 = 完成（`role="status"`，底部带 8 秒 `scaleX` 进度条 `.alert-progress`，由 `alertProgressTiming` 按 `expiresAt` 剩余时间或暂停态 `fadeMs` 计算 `animationDuration` 与负 `animationDelay`，并随窗口可见性同步 `animationPlayState: running / paused`，与真实消失时刻一致）。
  - 黄红提示不自动消失，直到条件解除或用户点关闭（或在卡内按 Esc）；绿色约 8 秒后淡出。
  - 同一件事用稳定键去重：已显示只更新文字，用户关掉的需处理提示在条件解除前不再弹，出现新的一次才重新弹出（如新增的待批准请求）；完成类每个键只弹一次，且只在窗口可见时计时（隐藏时暂停，回到前台后走完剩余 / 完整的 8 秒）。同时最多展开 4 条，其余折叠为“另有 N 条提示”。
  - 容器 `#alert-stack` 始终渲染且带 `aria-live="polite"`（空时无高度、不拦截点击），屏幕阅读器才不会漏读第一条。出现时不抢焦点；卡片按钮在 Tab 顺序里紧跟顶栏。审批卡已打开时，“有请求等待批准”暂时收起。
- **系统通知**：
  - 只在 MOSS 窗口不在前台时发（页面先按 `document.visibilityState` 与 `hasFocus()` 判断，Rust 端 `desktop_notify` 再按窗口焦点、可见、未最小化核对一次）。
  - 正文只写类别和数量，由 Rust 的封闭类别表生成固定中文（`notify.rs`；浏览器回退文字在 `alertsState.js::NOTIFY_TEXT`，两边有单测对齐），不含对话原文、密钥、文件名或审批细节。
  - 点通知把主窗口带到前台，Rust 向页面发 `moss:notification-click`（只带类别），页面按记下的目标导航。
  - Android（`desktop_notify` 返回 `unsupported` 后记住并降为无操作）、通知权限 `denied` 或不支持 `Notification` 的浏览器静默回退为只有应用内提示。
  - 设置里「偏好设置 → 桌面通知」（`#settings-desktop-notify`，默认开启，远程模式不显示）可关，键 `moss_desktop_notify`。
- **八类提示的数据来源**：

| 类别 | 数据与条件 | 展示 |
| --- | --- | --- |
| a 有请求等待批准（雕刻发送、家居动作、严格模式本机 Agent） | `/api/system/info` 的 `pending_approval_sig` 编号集合；出现没见过的编号才重新弹出并通知（走一个来一个、数量不变也算），降到 0 解除 | 黄，粘住，「去批准」打开审批卡 |
| b 雕刻异常停止 | 见下方「b 雕刻异常停止」详述 | 红，粘住，「去查看」按任务来源跳回工作台、创作画板（`/draw`）或材料实验室（`/material-lab`）；若已在目标页则只滚回顶部，不自动关闭安全类提示 |
| c 雕刻完成 | 同上，`completed` | 绿，淡出，只弹一次（点击「去查看」导航或滚回顶部后自动收起） |
| d 内置语音服务停止或启动失败 | 内置模式下系统信息 `voice.device_sessions` 由有变无，连续 12 秒才算意外停止；用户点了停止（`voiceApi` 在 `voice_builtin_stop` 成功后记信号）不提示，用户启动、重启、保存会使其重启的设置或点击受管克隆「启用」（`voice_managed_clone` `enable`）前后 45 秒内不提示；从未跑起来且内置语音状态 `last_error` 非空算启动失败 | 黄，粘住，「去语音中心」（持续状态提示，点跳转不自动收起，服务恢复或切走内置链路后自动解除） |
| e 长时间准备完成或失败 | 本机声音克隆「准备并试听」的开始与最终结果由 `voiceApi` 包装层发信号（用户取消、已有任务在准备不算失败）；本地模型下载与 Laya 运行环境读内置语音状态 `local.models[].progress` / `local.laya_setup.state` 的“进行中 → 结束”边沿，取消不提示。失败类按槽位稳定键去重（`prep-failed:clone`、`prep-failed:models`、`prep-failed:laya`），开始重试或后续成功时自动解除；用户正停留在前台 `/voice` 且对应分组展开可见时（`isTargetGroupVisibleInFront`）抑制重复顶栏失败横幅（就地展示卡片报错） | 完成绿、失败黄，「去语音中心」（点击跳转到达分组后自动收起一次性失败通知，`dismissOnAction`） |
| f 新设备请求接入 | 内置语音状态 `devices[]` 里新增的待允许设备编号 | 只发系统通知，不另弹应用内提示（`VoiceDeviceAllowModal` 已提示） |
| g 磁盘不足已暂停保存录音 | 内置语音状态 `process_trace_low_disk` 由 false 变 true，恢复后解除 | 黄，每次出现一次，「去清理」到「记录」标签的实时调试记录分组 |
| h 固件 / 唤醒词推送最终结果 | 见下方「h 固件 / 唤醒词推送最终结果」详述 | 完成绿、没有确认黄，「去设备页」（点击跳转后自动收起一次性未确认通知，`dismissOnAction`） |

- **b 雕刻异常停止（数据与条件）**：
  - 运行中任务在 `state.seen` 里一并记住来源目标（按 `draw-` / `cal-` 编号前缀、画板最近预览或状态查询结果识别）；从 `/api/jobs/stop-targets` 消失后，用 `POST /api/workflow {action:"status"}`（标定矩阵用 `/api/material-lab/status`）查最终状态，`failed` / `cancelled` 才提示。
  - 后端 `finish_active_send_job` 会把每次取消 / 失败都以同一个编号转进“状态未知”列表（不带 `workflow_id`，因为无法证明激光已物理停下），所以列表里的 `state:"unknown"` 先立刻按已记住的来源目标弹红卡（“雕刻任务状态未知”，只发一次系统通知），同时用同一个编号只读查一次 `POST /api/workflow {action:"status"}`（失败再试标定矩阵），查到 `cancelled` / `failed` 就把同一张卡原地改成“雕刻被急停或取消 / 雕刻异常停止”（仍要求到设备旁确认安全，不再发第二条通知）；查到别的或查不到就保持“状态未知”，不猜。
  - 任务继续运行（同一个 `workflow_id` 恢复）时旧红卡解除，之后再停会重新提示；已离开列表且明确落为 `cancelled` / `failed`（非 `unknown`）的历史任务红卡，在发起新一单正常雕刻任务（`!unknown && !framing`）或有雕刻任务正常完成时自动退场；状态未知（`unknown`）红卡绝不随新任务自动消除，须由用户确认停机从列表清掉后才解除。运行中任务消失后查不到最终状态就什么都不弹。
  - 注意 `cancelled` 也提示，因为急停与取消在后端都落为 `cancelled`，无法区分
- **h 固件 / 唤醒词推送最终结果（数据与条件）**：
  - 固件读 `voice_firmware_status` 记录（设备上报新版本为完成；下载过但到期仍未上报为“没有确认结果”）；唤醒词 / 画风包读 `voice_wakeword_status` 的 `screen_pack_state`（离开 `pending_download` 且不是 `download_expired` 为完成）。只对这次会话里亲眼看到还在等的推送出结果，不翻旧账。
  - 未确认失败按稳定键 `push-failed` 去重，重新发起推送或后续推送完成时自动解除。
  - 用户在固件卡里点「取消推送」（`voiceApi.firmwareManage` 的 `cancel`）会提前发 `firmware-cancel` 信号，之后不再盯这条（后端取消把 `expires_at` 设为当下，否则会被当成“没有确认结果”）；若取消调用失败（如后端返回 409 已完成），再补发 `firmware-uncancel` 信号撤回取消并恢复跟踪该推送

- **请求成本**：
  - 优先复用已有轮询——待批准数、任务进度、语音是否在运行分别来自 App 已有的系统信息轮询（每 3 秒，窗口隐藏时暂停）、任务浮层和 `VOICE_BUILTIN_STATUS_EVENT` 广播，没有新增高频请求。
  - 只有两种情况 `useAlerts` 自己补请求：有事要盯（已消失任务的最终状态每 1.5 秒、模型下载 / 环境准备每 3 秒、唤醒词推送每 10 秒、固件推送每 30 秒，各自有上限，盯完即停；语音关心 `last_error` 时每段“没在运行”只读一次，失败或返回无效状态时按 30 秒起指数退避至多 5 分钟，运行 / 停止切换或启动、重启、保存设置的生命周期信号后才再读），以及窗口被遮住或最小化（`document.hidden`）时已有轮询都暂停，系统通知恰好为这种时候准备，所以按慢节奏补一轮（空闲 20 秒、有事 8 秒）；
  - 「桌面通知」关闭、或发送方是无操作（Android `unsupported`、通知权限 `denied` 或没有 `Notification` 的浏览器）时发不出通知，这一轮直接跳过（`shouldPollWhileHidden`）。
  - 轮询循环由 `createAlertPollLoop` 单例调度，运行中收到可见性切换只置 `rerun` 标记由 `finally` 排期，避免分裂并行定时器。窗口可见且没有事要盯时不发任何请求。
- **不弹的**：保存、测试、每轮对话、建议类、已有就地说明的警告、设备屏幕显示（以后再做）。

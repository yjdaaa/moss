# 开刻发送、连接状态、急停弹窗与全局审批行为契约

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件保留原 `§2`、`§3`、`§6`［非材料实验室部分］、`§8` 编号；对应 `frontend/src/features/home/`、`features/make/`、`shared/device/`、`shared/engrave/`、`shared/job/`、`app/`）。

## 2. 状态词表与归一化

实现：`src/state/statusNormalize.js`；测试：`tests/statusNormalize.test.mjs`。

- workflow 状态：`collecting`、`preview_ready`、`sending`、`completed`、`failed`、`cancelled`、`feedback_recorded`。
- job 状态：`pending`、`running`、`completed`、`failed`、`cancelled`。
- 别名归一化：`queued → pending`，`canceled → cancelled`；空值归一为 `pending`。
- 终态集合：`completed`、`failed`、`cancelled`。

发送覆盖层映射（`STAGE_MAP`，必须原样保留）：

| 状态 | 步骤 | 中心文字 | 标题 |
| --- | --- | --- | --- |
| pending / queued | 0 | 等待 / 排队 | 等待任务 |
| preparing | 1 | 准备 | 准备发送 |
| running / sending | 2 | 发送中 | 正在向设备发送 |
| completed | 3 | 完成 | 发送完成 |
| failed | 2 | 失败 | 发送失败 |
| cancelled | 2 | 已取消 | 任务已取消 |

`extractWorkflowInfo` 从 `result.workflow` 或顶层取 `status`，从 `runtime_job` 取 `job_id`，并把 `speech` / `result` 作为播报文本。

## 3. 发送进度与轮询

- 确认发送前先调用 `/api/connection/check`，再调用 `/api/workflow` 的 `confirm_send` 并携带 `confirmed:true`、`workflow_id` 与连接参数；客户端不提交快照 SHA，由服务端重算。
- 进度通过轮询 `/api/workflow {action:"status"}` 获得，显示 `send_result.lines_sent / total_lines`、`target` 与 `phase`；可信终态才停止轮询。2026-11-05：
  - 创作会话生成预览后读取 G-code 走 `api/client.js::fetchPreviewText`，非 2xx 时报错“刀路读取失败”而不把错误页当 G-code；日志里的物理 SHA-256 只显示后端返回的真实值，拿不到时写“摘要不可用”，不再伪造摘要或声称门禁已通过（发送时后端仍按物理文件重算）。
  - 顶栏状态（240 ms / 3 s）与内置语音状态（对话中 140 ms）轮询经 `pollGuard.js::createPollRunner` 保证同时最多一个请求、切换间隔或卸载后丢弃旧响应。
  - 审批、创作会话与标定轮询同时最多一个请求，每次 5 秒超时，结束后间隔 1 秒再查；取消后迟到结果不写入新任务。
  - 失败保留任务记录，界面隐藏旧百分比并显示“状态未知、机器可能仍在运行”，状态未知时不渲染进度条（避免误导为正常推进），继续重试，不伪造 failed。
- 首页和做作品弹层均经 `useEngraveSend` 调用 `action:"resume"`，只允许按已验证的断点续刻。
- 做作品弹层的自动预览等推荐参数读完再算（2027-01-02）：`useWorkbenchAssets` 的 `recommendationPending` 为真时保持“预览更新中”、主按钮不可点，读到、失败或 15 秒超时后放行；预览已就绪且内容没变时，刷新推荐不闪按钮也不重算。
- 开刻、接着刻、走边框的确认框开着时内容或参数变了，仍立即作废且不发送，并提示“这次没有开刻 / 没有接着刻 / 没有走边框”，由用户看过新预览再点一次，不自动重开。用户自己取消或按急停放弃时不弹这条提示；急停结果框始终排在它前面。

## 6. 其他必须保留的行为

- 主页文字输入上限 24 字（`maxLength={24}`）。
- 串口下拉只显示 `/api/ui/serial-ports` 返回的真实串口，无结果时提示并允许手动输入；不再提供硬编码的 COM 预设。
- Excalidraw 主题变量覆盖 `--color-primary`（`src/ui/global.css`），语言 `zh-CN`。
- 样式文件布局（2026-12-27 完成版本三清理，删除全部 `src/styles/01-*.css`…`19-*.css` 与 `src/styles.css`）：
  - 全站基础样式入口为 `src/ui/index.css`，按固定顺序 `@import` `tokens.css`、`global.css`、`base.css`、`controls.css`、`overlays.css`、`shell.css`、`pages/home.css`、`motion.css`；各业务功能与共享组件自带局部样式（`features/*/*.css`、`shared/*/*.css`、`ui/{moss-eye,origin-badge,fold,voice-layout}.css`、`ui/pages/tools.css`），统一使用 `m-` 类名与 `--m-*` 令牌。
  - 源码断言用 `tests/uiModalAndScrollFixes.test.mjs` 的 `readStylesheet` 按 `src/ui/index.css` 的 `@import` 顺序动态拼回基础样式表。
- 桌面端关闭窗口时先弹出"最小化到托盘 / 退出"选择（macOS 显示“隐藏到菜单栏图标”并支持点 Dock 重开窗口；平台自适应文案统一在 `src/shared/lib/platform.js`，单元测试 `tests/platform.test.mjs`，还覆盖手动串口提示、手机连接防火墙提示、音乐目录与 Agent 路径占位及非 Windows 系统的 Agent 沙箱不可用提示）；选择可被记住到 `moss_close_action`。非 Tauri 环境下"退出"只关闭页面并显示会话终止提示。
- 关闭窗口退出、托盘/菜单栏“退出程序”与 macOS `Cmd+Q`（`RunEvent::Exit`）走同一安全收尾：先急停，再停止（或放开）语音服务端、内置语音服务与第三方 MCP 子进程，最后退出（2026-10-14 起托盘退出不再漏掉后两项）。
- **画板发送与对刀**（r148）默认从图案中心开始，可选左下角，随签名校验。两点对位从第 2 个标记开始。未配置设备时主按钮打开连接面板。修改图形、材料、机器参数、图层或起点使刀路过期，更新时禁用开刻、续雕和走边框。走边框须确认，按预览的 `frame_mm` 相对激光头运动，固定 `power: 0`，中心及对位模式不得拿宽高推算左下范围。开刻确认默认聚焦取消，回车不发送，重复刻需重新勾选，SD 仅供非串口 FluidNC。确认前后复核目标与可用状态，急停作废等待中的确认。切页保留在途跟踪和原目标急停。
- 「更多」的 `#draw-dock-connection`、任务面板和顶栏打开同一 `DeviceConnectionModal`，全站共用 `laser-forge-*` 连接配置。在线流式发送是默认选项，成功后按任务编号轮询到终态，取消任务仍需二次确认。自定义参数 `#draw-custom-params` 沿用 `manual_params`，画板预览仍校验 `computeSceneRevision` 与 `drawGenerationSignature`，发送沿用原文件 SHA-256 复核。
- 顶栏换行规则（2026-12-23，r130）：标题、急停与收起按钮固定在首行，空跑、新版本、布局锁定与状态胶囊放在 `.ob-top-flow` 内，放不下只在这一段里换行；> 900px 保留锁按钮文字，空间不足先把「还原默认布局」收成图标；收起成右上悬浮胶囊时同样只在 `.ob-top-flow` 内换行，并预留解锁后两颗图标按钮的宽度。`tests/usability-layout.browser.mjs` 按宽度 × 侧栏 × 提示组合实测急停位置与可点。
- 多设备实时状态与统一设备连接面板（`state/hardwareStatus.js`、`app/DeviceConnectionModal.jsx`）。
  - 设备页和控制台通过 `state/mcpStatus.js::mcpPillState` 区分官方桥连接和内置设备会话。
  - 外壳机械眼由 `ShellChrome` 调用 `globalEyeSensorView`，内置服务启动而小智尚未连接时显示等待状态。
  - 雕刻机页显示实际连接和停机状态。已填有效目标时可点「连接已保存的雕刻机」，有在途或待停稳任务时锁定快捷连接与断开。旧页握手回调移到 `useLaserProbe`，仍由 `useEngraveSend` 在用户确认、连接缺失时调用。目标变化作废迟到的握手结果，急停后不得继续开刻或续雕。
  - r100 / r101 起连接在线与单字节 `?` 实时状态轮询完全由 Rust 后端 `moss-bg-guardian` 在长连接句柄上执行，前端在 `useSystemInfo` 的 `/api/system/info` 自适应轮询（语音活跃 `240 ms` / 激光机非空闲 `600 ms` / 已连接空闲 `1500 ms` / 未连接 `3000 ms`，并对 `laser_live_status` 按报文去重避免空闲期多余重渲染）中读取 `laser_connected`、`laser_live_status` 与 `laser_disconnect_{target_key,reason,at_ms}`——当另一台设备正在驱动同一台激光机（`!local_active` 且非 `Idle`）时，数字孪生页 `TwinPage` 自动映射实时坐标，创作会话、画板与材料实验室自动锁住本机发送、走边框、两点对位与移头点动按钮（`isExternalMachineBusy`，`Alarm` 态仍放行「解除报警 `$X`」与「机械回零 `$H`」）；
  - 忙碌中途新接入返回 `deferred_handshake: true` 时保留本地已有固件幅面缓存不被空值覆盖，第 6 台设备超出 FluidNC `1 串口 + 4 Wi-Fi` 上限时直接展示“控制器连接数已满”提示，连接面板同步提示 USB 串口设备尽量在空闲时先连好保持长连接；应用首次启动后 600ms，若尚未连接、用户未打开连接面板且统一存储已有已保存目标，由 `main.jsx` 自动静默握手连接一次（切页不重复）；
  - 顶栏、设备页、画板、材料、孪生、AI 预览和语音共用「连接雕刻机」弹层 `#device-connection-modal`。用 `Sheet` 的 `conn` 层、焦点循环和关闭后焦点还原，位于 AI 预览之上、审批卡之下。忙碌时不能误关。
  - USB 串口与 Wi-Fi 各自保存参数，只有一条活动链路。本机安卓不显示宿主串口。切换选项不主动握手，只有改动已连接通道的目标时才按会话归属处理断开。在途任务锁定切换与断开。串口支持刷新、手填及速率选择，连接前提示可能重启控制板。
  - 「找局域网里的雕刻机」由用户触发，保留多台选择、手填地址与端口、失败原因和排查提示。「连接设备 / 重新检测」、网络输入框非组合态回车、断开分别沿用原请求。连接、发现、刷新和断开日志经 `DEVICE_LOG_EVENT` 进入终端。
  - 「查问题 → 发送记录和 G 码」提供终端、按需读取的 G 码行视图和小智网关。内置模式显示服务及设备会话数，官方链路显示客户端、端点、协议和连接状态。固定门禁与急停说明独立于实际检测结果。
- **机器体检 · 测通信速度**（2026-12-13，融合技术书 r108，`src/shared/device/linkCheck.js`、`shared/ai/components/MachineCheckupCard.jsx`，单元测试 `tests/linkCheck.test.mjs`）：
  - 雕刻机页和连接弹层只在连接目标匹配时读取 `GET /api/device/link-check`，按 `linkCheckTarget` 查本机记录并展示每秒行数及照片建议速度。测量仍由「设置 → 高级 → 机器体检」发起，两处入口都去 `/settings/advanced`。
  - 行程、吹气泵、软限位和回零设置仅显示匹配设备的固件读数，读不到显示「未知」。手填幅面和默认尺寸不代替固件读数。吹气按画板图层设置。
  - 生成照片位图时的“会走走停停”提示随 `artifacts.warnings` 显示在 `#laser-preview-warnings`。
- 吸顶顶栏滚动避让与通用模态框层叠/键盘规范（2026-11-12，单元测试 `tests/uiModalAndScrollFixes.test.mjs`）：
  - ① 桌面外壳（≥ 901px）由 `.ob-main` 纵向滚动，固定背景铺到透明滚动轨道下方。
  - 全屏画板锁定主区滚动，窄屏（≤ 900px）及无外壳页面保留文档滚动。
  - 主区和根视口均按 `Navbar` 实测写入的 `--ob-top-h` 声明 `scroll-padding-top: calc(var(--ob-top-h, 64px) + 12px)`（宽屏收起为右上角悬浮胶囊 `.ob-top--compact` 时固定保底 `56px`；`≤ 900px` 窄屏自动退回常规顶栏并写入真实高度），防止页面滚动后焦点跳转或 `scrollIntoView` 将按钮停在吸顶顶栏下方；侧栏收起为纯图标栏（`#side-collapse-toggle`）时各导航项与底部设置/配对按钮保留 `aria-label` 无障碍名称；
  - ② `DeviceConnectionModal`、`SendConfirmDialog`、`AddMaterialSheet`、`AuthModal`、`CloseConfirmModal`、`LocalTtsVoicesModal`、`ApprovalCenter`、`AiPreviewCenter`、`AppDialogHost` 与 `Picker` 统一通过 `createPortal(..., document.body)` 挂载（无 `document` 的 SSR 静态渲染环境安全回退原地节点），`.laser-app-root` 与 `.ob-main` 均不设 `z-index` 锁死子层叠上下文，
  - 层级固定为 `#mat-modal` (`110`) < `.tts-voices-backdrop` (`115`) < Sheet 的 `preview` 层 (`125`，AI 预览窗) < Sheet 的 `conn` 层 (`126`，统一设备连接窗) < Sheet 的 `approval` 层 (`128`，严格模式审批卡，压在 AI 预览窗与连接窗之上) < `.auth-box` (`132`) < `.close-confirm-box` (`140`) < `AppDialog` (`150`)；下拉浮层走 `data-modal-layer="picker"` 与 `--m-z-pop`，按栈顶响应 Escape。
  - ③ 各模态框支持 `Escape` 关闭（`ApprovalCenter` 与 `AiPreviewCenter` 顶部只保留「稍后处理 / 稍后再看」单一入口、去掉重复 `×`，按 `Escape` 或遮罩点击同样映射为「稍后处理 / 稍后再看」收起，不批准也不取消任务；忽略中文输入法组合态，经 `isTopmostModalBackdrop` 仅关闭当前栈顶弹窗，在弹窗内展开 `Picker` 浮层、打开 `DeviceConnectionModal` 或弹出 `AppDialog` 子确认框时按 `Escape` 只收起栈顶子层不误关下层弹窗，忙态下锁定关闭）与防拖拽误触遮罩点击（仅左键在遮罩自身按下并在遮罩自身抬起才关闭）；
  - `.mat-modal` 统一限制 `max-height: calc(100vh - 40px)` 并由 `.mat-modal-body` 纵向滚动，`.send-confirm-dialog` 保持块级纵向滚动，防止矮视口裁切右上角关闭与底部操作按钮。
  - 数字孪生页右侧卡片 1 的 3D 场景摆位控件收进默认收起的 `#twin-scene-layout`（标明仅影响本页仿真画面、不改实际 G-code），任务下拉与挂载标题经 `formatTwinWorkflowLabel` 展示内容与材质摘要而不裸露内部 `workflow_id`。
- 应用内对话框的回车与焦点（2026-12-05，`appDialog.js` 的 `enterKeyOutcome` / `trapTabTarget`，单元测试 `tests/appDialog.test.mjs`）：危险确认（`defaultFocus: "cancel"`，如清空记录、删除、撤销令牌）里，焦点不在任何按钮上时（点了说明文字，或弹出后 30 ms 内焦点还没挪过来）按回车**不确认**，只把焦点拉回取消键；焦点就在某个按钮上才按那个按钮办（明确移到确认键再回车才确认）；普通确认框与输入框弹窗回车行为不变。
  - 弹窗容器 `tabIndex={-1}`（点说明文字焦点留在弹窗里），Tab / Shift+Tab 在弹窗内循环，不跑到背后的页面。
- 弹窗打开时的急停（2026-12-24，融合技术书 r135，取代 n247 只管全局对话框的做法）：
  - `app/DialogEstop.jsx` 在 `App` 只挂一次，用 `elementsFromPoint` 检查顶栏 `#nav-estop` 的中心与四角；只要被弹窗、抽屉、下拉或画板自带弹窗盖住，就在最上层原位补 `#app-dialog-estop`，点击转发给 `#nav-estop`。
  - 发送进度弹层自带的 `#send-estop` 露着时不再补，任何时候最多一个。按钮不进 Tab 循环、不抢焦点。
  - 实测下边缘写进 `--estop-safe-top`，弹窗与抽屉从它下面开始；**新弹窗用 `.mat-modal-backdrop` / `.modal-backdrop` 即自动让位，自定义遮罩要自己用这个变量**。
- 按下急停即放弃（r135）：顶栏、页面、任务面板与发送进度弹层的急停都会调 `estopBus.js::announceEstopPressed`。
  - 全局对话框全部按取消处理，画板发送确认框、审批卡、AI 预览窗用 `useEstopAbandon` 收起并清掉现场确认勾选；审批请求仍留在顶栏「审批」里，要重新核对。
  - 确认之后还有异步步骤（等启动编号、等落盘、自动握手）的流程，发请求前必须用 `estopPressCount` 核对，变了就不发。填表弹窗不收起、内容保留。
  - `tests/dialog-estop*.browser.mjs`（手机弹窗、电脑弹窗、按下过程三个文件，可并行）覆盖各种弹窗、6 种视口与一个未登记的新遮罩。
- 急停按得准、结果留得住（2026-12-24，融合技术书 r137）：
  - ① `DialogEstop` 在捕获阶段的 `pointerdown` 钉住补位按钮，松手后最多等 400 ms 的 `click` 再重新判断，“按下即关闭”的菜单不会让这一下按空；拖离再松手不触发。
  - 只认按下它的那个 `pointerId`；所有急停按钮（顶栏、浮层、页面、补位）在触屏与触控笔上由 `estopTouch.js` 在按钮内抬手就触发：另有手指按着、按得久时浏览器不派发 `click`；随后补发的 `click` 会被拦下。
  - 新写的急停按钮要能被 `ESTOP_BUTTONS` 选中，或加 `data-estop`，并设 `user-select: none`（安卓长按选字会取消触摸，按空）。
  - 只改 `style` 的变化也会重新判断，但两次至少隔 100 ms。
  - ② 急停结果一律用 `appDialog.js::showEstopResult(message, { run })`，`run` 取急停发出时的 `beginEstopRun()` / `currentEstopRun()`：按急停的广播只清等待确认的弹窗，新一轮结果才顶替旧结果，没停住的排最前。
  - 发急停的流程一律包在 `usePageEstop.js::trackEstop` 里：没跑完时再按由 `warnIfEstopUnanswered` 明说不能确认已停，全部跑完即清掉这条提示，同一轮已有结果时不插入。
  - ③ `fetchWithDesktopSession` 重试前核对 `estopPressCount`，变了就把原 403 交回；只读方法与 `SAFE_RETRY_ACTIONS` 里的停机、查询动作照常重试，认不出的写请求当作会让机器动。
  - ④ 审批已点批准还没返回时按急停，由后端统一作废，界面只收起审批卡。
- 页面内浮层菜单（「切换运行方式」「更多」）打开时带 `data-open-menu`，由 `useMenuEscape.js` 在 window 捕获阶段处理 Esc；`InlineSlotConfigurator` 看到打开的菜单就让开，先关菜单、不清待确认草稿。
- `useBuiltinStatus` 的 `refresh()` 遇到在途请求会在它结束后补拉一次（定时节拍仍跳过）；「立即结束测试」两处入口成功后都调 `benchWindowEnded(deviceId)`，本地立刻摘掉标记，之前发出的旧响应作废。
- 急停入口一律走 `/api/safe-action {action:"emergency_stop"}` 实时 0x18，不得改走 workflow `cancel`（2026-11-05）。
- 急停只发一次请求（用户 2026-12-26 拍板，融合技术书 r147 ⑤）：
  - 顶栏和各页面的急停按钮都调 `usePageEstop.js::pressEstop`，按下当场向 `/api/safe-action` 发一次，按一次发一次；不查任务、不等连接状态、不合并、不排队，发之前也不广播任务刷新（`postJson` 对急停只在返回后广播，免得查询先占住连接），**停哪几台全由后端决定，界面不得再收集或猜测目标**。
  - 唯一多带的是 `startup_candidate`：打开后保存的地址没改过时，附上启动时要自动连接的那台（`globalEstop.js::startupEstopCandidate`，改过一次就作废）。
  - 结果按后端 `targets` 逐台展示：没停住的各弹一条、排在前面，已写出的合成一条；同一台的新结果才能顶掉它的旧失败提示。
  - 0.5 秒没回音先提示用实体急停；请求时限 12 秒，比后端最多 10 秒长。
  - 取消试刻与任务面板的单台急停带 `job_id`。正式雕刻的「停下来」按 `workflow_id` 取消，走边框的停止按 `job_id` 发送 `stop_framing`。
  - `getJson` / `postJson` 可带 `{ timeoutMs }`，超时返回 `{ ok:false, timedOut:true }` 并说明“后端是否已处理未知”。
- 数字孪生页的急停按钮与顶栏走同一入口（见上）。读取统一连接参数时存储被禁用也不会中断急停。
- 偏好设置“完整过程记录”分区（n105 / n106 / r55 / r56，2026-11-22 用户决定；`features/settings/ProcessTraceSection.jsx`，文案与状态行在 `processTrace.js`）：
  - 放在“导出”之后，手机连电脑（`isRemoteMode()`）时不显示。
  - 打开时读 `POST /api/process-trace {action:"status"}`；
  - 开关 `#settings-process-trace`（2026-12-04 n213 起未设置时默认勾上，显式关过的保持关；保留时长不在这里选，统一在语音中心“对话记录与排障”，默认永久；剩余磁盘不足 5 GB 时状态行追加“磁盘剩余不足 5 GB，已暂停保存录音”）重新勾选前弹 `showConfirm` 列明会保存的内容（统一时间线、录音、设备拍照看图的照片、识别文字、发给大模型的完整内容与原始回复、工具调用、合成语音、耗时与诊断、激光生成参数与产物及连接/确认发送/急停/审批/加工进度与结果等操作、不保存密钥、不限大小、按所选保留时长（默认永久）删除；n110 / n184 / n185 起写明本地判停与命令词抗噪每一步的判断也会记下），取消不写设置；
  - 确认后 `POST /api/settings {process_trace_enabled:true}`，关闭不弹确认。
  - 状态行 `#settings-process-trace-status` 写“已记录 N 天，共 X MB / 目前没有记录”与保留规则（永久时“不按天数删除，不限大小”，选了天数时“只保留最近 N 天，不限大小”），并显示本机目录；“清空过程记录” `#settings-process-trace-clear` 没有记录时禁用，点了再确认（`danger`）后 `action:"clear"`。
  - 浏览器用例在 `tests/app-update.browser.mjs`。
- 完整过程记录的保存位置（2026-11-23 r62）：桌面版显示实际保存路径和“选择文件夹…” / “恢复默认” / “打开文件夹”，沿用系统文件夹选择框，不提供手输路径；普通浏览器与手机不提供这些目录操作。选择后使用 `moss-process-trace` 专用子目录，取消不改设置，恢复默认只改后续保存位置。目录操作后、设置页重新获得焦点时刷新状态；不可用时显示记录暂停及原因，恢复后继续，缺失期间不补写。旧记录留原位置、需自行清理，清空确认只针对当前文件夹的 MOSS 记录。
- 视觉基线：`frontend/tests/visual-baseline/` 保存各页面桌面与窄屏视口参考截图，用于人工核对布局，不做像素比对。
- **空跑断点、外框切不透反馈与两点对位同步（2026-12-13，r112 第一档）**：
  - ① `estopResumeState.js`（`sendProgressFromResult`、`canResumeJob`、`getDryRunResumeBlockedMessage`）同步消费后端 `send_result.dry_run` / `resume_blocked_code` / `resume_blocked_reason` 与系统 `dryRunStatus.enabled`，空跑断点在关闭空跑或到期后在创作会话与画板均隐藏续雕入口并就地显示「这个断点是空跑时记的，请从头重新发送」（`[data-testid="make-hint"]` / `#draw-dry-run-resume-notice`），进度条状态随 `canResume` 区分「已暂停取消（可续雕）」与「已取消（不可续雕）」；
  - ② `FeedbackPanel.jsx` 对 `target_stage === "border_cut"` 标注外框切割并在采用确认框写明内文雕刻不变，`workbenchFeedbackInputs` 不再反向打开左侧内文自定义参数；
  - ③ 统一两点对位组件 `shared/engrave/components/DrawRegistration.jsx`（`registrationState.js::registrationPreviewPayload`）在调 `/api/registration/preview` 时一并附带当前连接目标 `target` 与有效幅面 `work_area_width_mm` / `work_area_height_mm`。
- **多图层扫描与切缝、跨页填充设置同步、线距签名、材料库轮询与目标键一致（2026-12-13，A2 同步修复）**：
  - ① 画板多图层（`drawLayers.js` / `DrawMaterialCard.jsx` / `useDrawMaterials.js`）在含图片层但无矢量填充层时并入 `rasterScanPayload` 并在界面显示独立扫描设置面板（`#draw-scan-fill-options`），多图层推荐经 `composeLayeredMaterialRecommendation` 合并 `fill_options` / `cut_options` 交给 `applyRecommendationLayer`，未改动默认切割项且未套用材料库切割项时省略 `cut_options` 以保留后端材料库切缝补偿；
  - ② `fillOptions.js` 写入 `moss.fillSettings.v1` 时广播 `moss:fill-settings-updated` 并提供增量合并写入 `mergeWriteFillSettings` 与跨标签 `storage` 订阅 `subscribeFillSettingsUpdated`，创作会话 / 常驻画板（`useLaserMachineCalibration.js`）与材料试刻（`useTestBurn.js`）同步刷新并不再用旧 state 整包覆盖；
  - ③ 创作会话、画板单模式与多图层预览签名纳入推荐线距 `pixel_size_mm`；
  - ④ `main.jsx` 追踪 `/api/system/info` 的 `material_write_generation`（首轮仅记基线），变化时调用 `notifyMaterialsUpdated()` 同步语音 / MCP 改库；
  - ⑤ `deviceConnection.js`（`normalizeSerialPort` / `normalizeNetworkHost` / `normalizeTargetKey` / `connectionTargetKey`）与 `linkCheck.js`（`linkCheckTarget`）统一遵循与后端一致的目标规范化（仅剥 Windows `\\.\` 前缀并大写 `COMn`，保留 macOS/Linux 串口路径大小写，网络主机小写去方括号）并在加载旧本地缓存时合并等价键；
  - ⑥ 材料试刻 `matrixInputSignature` 与 `isWizardPatternStale` 纳入有效幅面、运动参数、填充设置与连接目标，`TestBurnSheet` 在「更多」内展示当前生效幅面。
- **预览与机器绑定、读卡跨机确认、未连机不用机器参数（2026-12-14，代码审查修复）**：
  - ① 创作会话与画板的预览过期签名纳入“生效的机器实测来源”（`drawConnection.js::machineParamSignature`，取推荐接口 `param_source.kind == "machine"` 的机器名，多图层合并各层来源），与后端 `machine_binding` 同一规则：预览用了某台机器的实测参数时换到另一台机器或断开即过期；没用机器参数的预览只改连接目标不必重新生成。
  - 发送收到 409 `preview_machine_mismatch` 时创作会话、画板、材料实验室与 AI 预览窗提示重新生成预览，`AiPreviewCenter` 切换连接目标后不能直接开刻。
  - ② 创作会话、画板与材料实验室只在当前连接目标已连上时才带 `target` 查推荐、显示“这台机器实测”与预设激光器类型；未连机一律通用推荐。
  - ③ 拍照读卡下拉显示“材料 · 厚度 · 时间 · 机器名”，保存到另一台机器前收到 409 `card_machine_mismatch` 时弹确认，确认后带 `confirm_other_machine:true` 重发；读卡照片经 `/api/upload/raw?purpose=card` 上传（不进语音“最近上传图片”，HEIC 直接提示存成 JPG）。
  - ④ 材料管理弹窗打开时带上线距，选“只改这台机器”时预填这台机器当前生效值，改过厚度再选该项会提示而不静默丢弃。
- **创作弹层大窗口、照片“原图 / 刻出来”拖线对比与外部拖入文件接口（2026-12-27，`features/make/{MakeSheet,MakePreviewStage,PhotoCompareOverlay}.jsx`、`useOriginalPhoto.js`、`makeSheetHooks.js`、`slabLayout.js`、`ui/overlays.css`，单元测试 `tests/makeHelpers.test.mjs`，浏览器测试 `tests/make-photo-compare.browser.mjs`）**：
  - ① **大窗口尺寸**：通过创作弹层专属类 `.m-sheet-make`（不改动共用的 `--m-w-sheet` 与 `.m-sheet-lg`）在电脑端放宽为左右 36 px、上 `max(74px, --estop-safe-top)`、下 22 px（绝不盖住顶栏急停），左预览铺满剩余宽、右设置 412 px 并收紧行距，1440×900 下写字（描边/填实）、刻照片与打开文件的常用设置一屏看全免滚动，更矮窗口（如 960×640）右栏内部滚动、底栏「走边框 / 开始雕刻」始终可见；手机端保持原有单列底部抽屉不放大。
  - ② **照片拖线对比**：仅在「刻张照片」且取到原图时出现；原图优先用本地 `uploadedImageThumb`，历史作品回填无本地缩略图时经 `apiFetch` 读 `/preview?path=`（依次尝试上传原图与 `artifacts.source_image_file`），取不到或解码失败时退回仅展示刻后预览，不留空白或破图。原图与 MOSS 真实刻后预览叠在同一 `.m-make-art-box`（线稿模式按完整照片框对齐并换算刻痕子区域裁切），`clip-path` 直接挂在图片节点上保留材质 `mix-blend-mode: multiply`；左上提供「左右对比 / 原图 / 刻出来」三档切换并为竖图预留顶部净空；首次载入及换新照片时由 94% 滑入 50%（系统减少动态效果时直接 50%），改精细程度、黑白反、照片/线稿、材料或宽度后刻后侧实时更新而分界保持不变；拖动时阻止默认 `mousedown` 抢焦点使拖完后左右方向键立即可调，滑块具备 `aria-label` 与 `aria-valuetext`，靠边（`< 14%` / `> 86%`）隐藏对应侧标签；手机端图面保持 `touch-action: pan-y` 以便上下滚页，分界线与圆钮热区设 `touch-action: none` 避免拖线时页面跟着滚。手机竖放为单列；横放（`is-phone-landscape`）左预览、右设置各自滚动，底栏压成一行。
  - ③ **`incomingFile` 约定接口与首页直选文件**：`MakeSheet` 接受可选属性 `incomingFile`（`null` 或 `{ seq, file, mode: "image" | "file" }`），外层常驻组件持有已消费 `seq` 集合，弹层打开且出现未处理 `seq` 时转发给既有 `handleFileChange(file, mode)`，同一 `seq` 在重渲染或弹层关闭重开后绝不重复处理，载入期间预览区显示加载态而非空态，且仅载入文件不自动开刻或走边框。首页点「刻张照片」「打开文件」在没有未刻草稿时于同一次用户点击手势内直接唤起隐藏文件选择器（复用 `makeFileRouter::decideHomeMakePick` 与 `incomingFile`）：照片带图打开开刻弹层、G 码带文件打开开刻弹层、SVG/DXF 本地清洗后直达画板（绝不上传、不闪空弹层）、取消留在首页、每次选中后清空 `value` 允许重选同一文件、不支持格式沿用现有提示；已有未刻草稿时直接打开弹层续编（弹层内仍可换文件）；旧地址 `/?p=workbench&tool=image|gcode` 无点击手势，仍直接打开弹层。

## 8. 全局审批卡

2026-10-10 修补：审批与发送进度弹层在通信未知或任务记录终态时仍保留急停，直到用户关闭该覆盖层。停止/取消的请求回复不直接将本地状态改成 cancelled，继续查询并明确提示物理停止未确认；急停绑定当前任务编号，旧请求返回不能修改后续任务。

- 组件 `app/ApprovalCenter.jsx`，挂在 `AppShell`，与 `AuthModal`、`CloseConfirmModal` 同级，任何页面都会弹出。纯逻辑在 `approvalState.js`（单元测试 `tests/approvalState.test.mjs`）。
- **只在桌面端工作**：没有桌面会话（浏览器、Android、手机连接电脑的远程模式）时不轮询、不显示，顶栏也不显示“审批”按钮。
- 每 4 秒请求 `GET /v1/approvals?status=pending`；出现新的请求时自动弹出（批准后的发送覆盖层显示期间不打断）。多个请求按创建时间先后处理，卡片顶部提示“还有 N 个请求等待处理”。
- 卡片内容：
  - 刀路预览（`features/run/RequestDetails.jsx` 中的 `.m-request-picture`，有预览图时切深色点阵画布底保证透明青色刀路与白底彩图清晰可读，无图时维持浅灰点阵底；加工任务按 `artifacts.path_preview_file` → `preview_file` → `image_file` 优先级读取；无 `preview_file` 且为光栅位图——画板 `artifacts.mode === "raster"`，或非画板 `artifacts.raster` / `artifacts.engraving_mode === "raster"`——时用 `data-invert="true"` 反色显示，矢量与 `outline` 发光线条不反色）、白话风险提示、内容、材料与厚度、功率百分比（带标尺与细条刻度）/ 速度 / 遍数、尺寸与预计时长、目标设备、倒计时条（按服务端时间计算）留在正文，必选现场安全勾选固定在底栏操作按钮上方（窄屏首眼完整可见、仍须用户亲自勾选）；原始功率标度（如 `450/1000`）、补充请求说明、风险级别（`R3` 等）、来源、校验摘要（`sha256` 前后各 4 位）收进可展开核对的「详细」折叠区；
  - 已有“刻什么”时顶部不重复渲染请求摘要气泡，补充说明收进「详细」折叠区。缺失的材料、尺寸或参数标为未知。
  - 审批卡与 `AiPreviewCenter` 自动弹出时若用户当前焦点在模态外的输入框 / 文本域中则不抢初始焦点；批准或同意开刻转入 `SendOverlay`（以及从 `SendOverlay` 上层弹窗收起退回）时，`SendOverlay` 在同一渲染提交内直接挂载并由 `useModalFocusTrap` 在布局阶段同步聚焦 `#send-overlay` 容器本身（`tabIndex=-1`），不退回背后页面也不落到收起或取消按钮。
- 交互：必须勾选“我在机器旁，材料已放好、原点已确认，排风已开启”才能点“同意并开刻”。换卡或按急停后必须重新勾选；批准时提交卡片上的 `digest`。`approval_mismatch` / `approval_expired` 等失败在卡内显示原因，按钮收起为“关闭”，不发送任何指令。倒计时归零自动关闭；“拒绝”立即生效；“稍后处理”只关闭卡片，请求仍在等待，可从顶栏“审批”重新打开。
- 批准后：加工任务与标定矩阵进入 `SendOverlay`（`STAGE_MAP` 四步状态区分已完成 / 当前 / 待执行 / 失败，桌面审批使用简明状态标题，AI 任务保留「AI 任务」前缀），全程显示“取消后续发送”（标定矩阵为“停止”）与“急停 0x18”，并注明 0x18 不代替控制器硬件急停；设备动作与走边框执行后弹出结果提示。
- 桌面有待处理请求时，顶栏显示数量，点开可重新核对。没有请求时隐藏此入口。
- 做作品弹层和设备页的当前作品摘要按本次实际对刀起点显示后端 `origin_note`。文字跟随全局起点，照片和画板使用明确的 `center` 或 `lower_left`。画板自动缩小时在「预览与任务」追加 `fit_note`。
- **AI 生成任务的预览窗**（2026-11-06 用户决定，技术书 r18）：
  - 组件 `app/AiPreviewCenter.jsx` 挂在 `AppShell` 的 `ApprovalCenter` 之后，只在桌面端工作；纯逻辑 `aiPreviewState.js`（单元测试 `tests/aiPreviewState.test.mjs`，浏览器测试 `tests/ai-preview.browser.mjs`）。
  - 每 3 秒请求 `POST /api/workflow {action:"recent"}` 与 `GET /v1/approvals?status=pending`；`origin` 为 `voice` / `mcp_bridge` / `gateway`、状态 `preview_ready`、生成于打开 MOSS 前 2 分钟之后、没被关掉且不在待审批列表里的任务自动弹出（最新的在前，多条时提示剩余数量）。
  - 卡片沿用审批卡样式：刀路预览、内容、材料、功率（带标尺）/ 速度 / 遍数、尺寸与时长、目标设备（读全站统一连接配置，未配置时就地提供 `#ai-preview-alert-open-conn`「配置设备连接」打开 `DeviceConnectionModal` 并禁用开刻，绝不猜设备；已配置时旁附 `#ai-preview-open-conn`「修改连接」）、自动缩放 / 抖动说明与严格模式提示。
  - 卡片醒目显示 `origin_note`（如“开刻前把激光头移到木牌中心”）与刻法；“走边框”（`aiPreviewState.framingRequest`，确认框标题保留「先走一圈边框？」）确认后以 `relative_to_head:true` 沿预览返回的 `frame_mm` 不出光地绕一圈再回到起点，没有范围或设备目标时禁用。
  - 必选现场确认勾选框固定在底栏按钮上方，勾选后才能点“同意开刻”（`POST /api/workflow {action:"confirm_send", workflow_id, confirmed:true, 连接字段}`），成功后进入 `SendOverlay`（标“AI 任务”，取消后续发送 / 急停 0x18，顶栏急停同样交给它）；“取消任务”并入底栏左侧走 workflow `cancel`；原始功率与任务编号收进「详细」折叠区；“稍后再看”只隐藏到下一个新预览出现。
  - 严格模式关闭时 AI 口头确认发送后，已弹出的任务检测到 `preparing` / `running` / `sending` 自动切到发送进度；严格模式开启时 AI 口头确认生成审批，该任务改由审批卡处理，本窗口不重复弹出、也不再跟踪其进度。
- 家居控制请求（`kind=home_control`，2026-10-14）：
  - 全局审批卡照常弹出并显示内容与倒计时，但不提供现场确认勾选与“批准并开始”，改为“去家居审批”与“拒绝”（优先调 `voice_home_approval_cancel` 同步清理协调器内存 `pending`）；“去家居审批”经 `requestVoiceGoto({ group: "home-approvals" })` 跳到 `/device/voice/home` 的“等我同意的”分组，由 `approvedInPrivateWindow` 判定，须在桌面家居审批卡核对参数后逐次批准。
  - 本机 Agent 请求（`kind=agent_run`）角标显示“本机 Agent · 本次批准”并展示 CLI 类型、工作目录名、任务摘要与读写/计费提示（后端 `agent.permission="workspace_write"`）。
  - 家居卡的“开启 / 关闭家居语音控制”按钮可双向切换（开启前确认）；声纹卡新增“简易标定”区（每人“录测试音”、“计算阈值并自检”、“清除标定”，`speakerCalibrationView`），标定通过前“按人使用对话记忆”不可勾选。
- `app/SendOverlay.jsx` 通过 `ui/Sheet` 挂载。跟踪期间点「收起」只隐藏界面，顶栏能重新打开。任务详情与发送进度可互切，存在两条跟踪记录时可切换发送。终态支持 Esc 关闭。急停按钮保留发送跟踪的回调，由 `DialogEstop` 对齐顶栏原位。
- 任务面板（2026-12-27，融合技术书 r151）。`AppShell` 只保留一份 `useActiveJobs`。`app/JobProgressDock.jsx` 管理展示与入口（通过 `Sheet` 的 `originSelector="#nav-hardware-status"` 从顶栏状态胶囊原地展开/缩回，手机横屏与减少动态效果直达，仅加外观不改逻辑与确认），`features/run/RunJob.jsx` 逐条展示，`tests/run-panel.browser.mjs`、`tests/run-capsule.browser.mjs` 用模拟接口验证。
  - **不管谁发起的雕刻**（做作品弹层、画板、内置语音、官方接入点）都能在任何页面看到进度，解决语音发起的任务原先只有顶栏急停知道、看不到进度与内容的问题。
  - 数据只读 `GET /api/jobs/stop-targets`（后端已补 `workflow_id` / `phase` / `lines_sent` / `total_lines` / `elapsed_ms` / `mode`），运行中每 1 秒轮询一次，纯逻辑在 `jobProgressState.js`（`jobView` / `jobsView` / `jobPercent` / `jobRemainingText` / `jobPhaseText`，单元测试 `tests/jobProgressState.test.mjs`，浏览器测试 `tests/job-dock.browser.mjs`）。
  - 显示百分比、已发/总行数、用时、按比例外推的剩余时间（样本不足显示剩余时间未知）、设备与模式、任务标识；百分比与剩余时间经 `ui/RollingNumber.jsx` 只对变化数字位用伪元素滚动（百分比往上、剩余时间往下，真实文字保留给读屏与测试读取），位数变化、总行数未知、轮询失败或状态为 `unknown` 时直接换字且清空旧基线，明确显示“进度未知”，**不把旧百分比当成还在跑或滚出假进度**；停机未确认、手动关气泵与报警三类紧急提醒统一迁至全站唯一顶部红条（`app/EmergencyAlertBar.jsx` + `shared/alerts/emergencyAlerts.js`），任务面板不再因气泵或仅停稳/报警态自动弹开盖住导航，也不重复红条文案或确认按钮（用户手动打开任务面板时仍保留机器进度、该机器急停与任务详情）；轮询失败显示“读取任务进度失败，进度可能已过期”。
  - 动作分两个通道，都复用既有接口：`#job-progress-cancel-{i}` 走 `POST /api/workflow {action:"cancel", workflow_id}`（「停下来」先确认，只取消所选任务。提醒不要移动材料，能否续刻以后端记录为准），`#job-progress-estop-{i}` 走 `POST /api/safe-action`，身体是 `{action:"emergency_stop", confirmed:true, job_id}`，只有当前列表里同一编号出现在多台机器上才再带这台的连接参数，其余请求体只留 `job_id`（实时 0x18，危险确认，并注明请求成功不等于物理停机；按钮的 React key 用任务编号、机器和状态，不随确认凭证变化；急停按钮与胶囊急停不受 `busy` 禁用，取消 / 确认停稳请求挂起时仍可立即发出，2026-11-05）；
  - 缺少 `workflow_id` 时按钮说明只能急停，绝不猜任务。
  - 走边框作业（`framing-…`，2026-11-18 r52）不显示 G-code 与“取消（记断点）”，改为 `#job-progress-pause-{i}` / `#job-progress-resume-{i}`（按停止目标的 `paused` 切换）与 `#job-progress-stop-framing-{i}`，都走 `POST /api/safe-action {action, job_id}`：暂停与停止不弹确认（只会让机器停下），继续先确认再带 `confirmed:true`；阶段文案“正在走边框 / 走边框已暂停（不出光）”；状态未知时面板只保留该机器急停（停稳确认由顶部红条承担）。
  - `#job-progress-gcode-{i}` 先取 `POST /api/workflow {action:"status"}` 的 `gcode_download_url` / `artifacts.gcode_file` 再下载（兼容标定矩阵），没有文件就提示而不是拼接假地址。
  - 收起后进度或任务数留在顶栏 `#nav-hardware-status`（控制器报警与运行态统一中文化）。首页正在雕刻区域由细横幅升级为大卡片（电脑端最宽 1240，左作品图右进度与操作，卡片背景按材料分类叠加柔和暖/冷色、材料未知用中性色；手机与竖放平板顶栏标题同步反映运行态，空闲统一“想刻点什么？”；手机竖排图在上且首屏仍露入口）：单台展示作品预览、材料厚度尺寸机器名、大号百分比（`RollingNumber`）与剩余时间、进度条及「停下来」「微调」「看画面」（均与任务面板共享同一函数、确认框与显示/可用条件，面板无摄像头权限时不显示「看画面」；点「微调」直接打开任务面板并展开对应任务微调区；点卡片空白处打开任务面板；不新增急停按钮）；多台同时刻以双列较小卡片并排、超过两台换行，各自写清机器名与独立「停下来」；走边框、发送中（未拿到编号前不显示停下来与假数字）、外部程序占用、无作品图与轮询断线均诚实呈现（断线/状态过期写「状态未知」不显示旧百分比，总行数未知写「进度未知」不编假数字）。急停/待确认停稳、手动关气泵、机器报警三类红色提醒已收拢到全站唯一顶部红条（`EmergencyAlertBar`），始终位于顶栏之下、大卡片与全部页面内容上方；正在雕刻时四个入口收成细条并标「接着准备下一件」，平时电脑端入口图高 172 px（无作品维持 2×2 大入口，首次加载态结合缓存防布局跳动并展示加载反馈）；最近刻过电脑端四列对齐显示 8 件（平时图高 206 px、正在雕刻时 150 px 且过滤掉已在顶部大卡片展示的在刻作品），手机端保持横滑。首眼任务面板保留作品预览、名称（缺名称显示「未命名任务」）、材料尺寸、设备友好名、进度与剩余时间、微调 / 停止 / 看画面操作；已发行数、任务编号、G-code 下载与连接设置收在「更多」折叠区中；多任务共用底部说明，单台急停优先显示已登记机器名。空跑明确提示「空跑，不出光」。
  - 轮询断联时保留停止与急停。列表清空后仅显示「已结束」5 秒。只有可信完成记录才显示「刻好了」和反馈入口。首页仅保留非紧急状态横条（`stopped > disconnected > done > draft`），无法确认启动时沿用现场核实和再次开刻的换料确认。
  - r101（2026-12-08）起当本机无活动任务但已连接激光机的 `laser_live_status` 处于非空闲态（其他电脑或脱机 SD 正在驱动控制器）时，面板展示 `#job-external-live-card` 旁观实时卡片（显示当前动作状态、实时 X/Y 坐标、进给速度、当前 S 功率或 SD 百分比，诚实说明逐行流式任务无刀路预览图，并提供 `#job-external-estop` 按当前连接目标经既有长会话/目标通道立即发送实时 `0x18` 急停）。
- **审批卡、AI 预览窗、任务面板与数字孪生的逐层显示及手动关气泵确认**（r95 / r96）：
  - ① `approvalState.js::workflowDetails` 对多图层任务输出 `layers` 逐层摘要（`ApprovalCenter` `#approval-layers`、`AiPreviewCenter` `#ai-preview-layers`，切割层 `[data-cut=true]` 醒目）并保持 `previewInvert: false`（只对单模式光栅位图反色，多图层合成预览永不反色）；
  - ② `useActiveJobs` 按 `workflow_id` 单次缓存 `artifacts.layers`，经 `resolveActiveLayerAtPreparedLine` 在运行态显示 `#job-progress-layer-{i}`（当前第几层、刻法与气泵状态，未知态不猜测层号）；
  - `TwinPage`（`twinState.js::parseGcodeToolpath` + `resolveTwinLayerStatus`）同时结合 `artifacts.layers`、G-code `; LAYER` 注释与 `M7/M8/M9` 模态，在 `#twin-layer-status` 与时间轴 `#twin-timeline-layer` 实时显示当前层号、刻法与气泵状态；
  - ③ **全站唯一顶部红条（2026-12-31，验收清单 `alert-checklist.md`）**：停机结果未确认 / 按过急停（`halt`，凡后端报告 `state:"unknown"` 一律显示，不排除取消任务）、手动关气泵（`air-off`，由 `manual_air_off_alerts` 驱动）与机器报警（`alarm`，`liveStatus.state === "Alarm"`）三类安全提醒统一由单一纯函数 `shared/alerts/emergencyAlerts.js::deriveEmergencyAlerts` 判定并按 `1(halt) > 2(air-off) > 3(alarm)`、同类先来后到稳定排序，由外壳唯一的 `app/EmergencyAlertBar.jsx`（`#emergency-alert-bar`，Portal 挂载在 `--m-z-emergency` 之上、急停 `--m-z-estop` 之下）在全站任意页面常驻展示，彻底清除 `HomeBanner`、`LaserAlerts`、`JobProgressDock` 与 `AlertStack` 四处旧界面与互相抑制逻辑（`homeHaltSuppressKeys`、`mustShowAir` 压掉发送窗）：
    - 红条不提供关闭叉号、按 `Escape` 绝不消失（焦点在展开列表内按 `Escape` 仅收起展开列表，不误关背后弹层或下拉）；多条时主条展示最急一条并附「还有 N 条」展开全部处理，多台机器每条标清机器名与地址；纯停稳确认按钮统一为「已确认停稳」；
    - **按操作者看到的状态确认（2027-01-02）**。同编号的停稳与气泵提醒合为一条。同一编号在两台机器上各留一条，列表键在会撞车时改用 `confirm_token`。恢复出来的记录在原说明后加「上次关闭前未确认」和开始时间，不新开弹窗。确认框按后端的 `clears_stop`、`clears_air` 逐项说明需核实的事项，包括同机异编号的气泵提醒。所有确认框写明机器和地址，默认焦点在「取消」。急停结果、单机急停确认、红条确认、普通弹窗依次优先。恢复被插队的输入框时保留草稿，安全勾选清零。
    - 打开确认框记下 `estopPressCount()`，提交前或等待桌面会话刷新期间按过急停即作废。停稳和气泵将原 `confirm_token` 连同 `job_id`、`confirmed:true` 提交给 `acknowledge-stop`，解除报警向 `safe-action` 原样提交 `unlock_token`。不预读、不换用后续轮询的凭证、不在本地推算清除范围。缺凭证不发送。
    - 409 `state_changed` 后立即重读，不自动弹框。停稳或气泵在原条提示「状态刚变了，请重新核对」。解锁失败（含 409、握手失败、超时和异常）只用一条短提示说明刚才的解锁结果、机器名及地址。提示在抽屉和弹窗上方独立播报一次，避让急停和红条按钮，显示 6 秒，再次点解除时清除。解锁期间读到 Run 或同机再次报警均不撤提示，不写入条内错误。确认限时 10 秒，解除报警限时 25 秒，均覆盖会话刷新和响应正文。停稳或气泵超时提示「不知道有没有处理成功」，解锁超时提示「刚才的解锁不知道有没有执行，请到机器旁确认」。超时均释放操作锁并重读，禁止超时补发。停稳或气泵只认 `acknowledged === true`，以重读的列表为准，轮询接替时等最新结果。独立的 `ackBusy` 不阻塞其他机器的任务控制，确认结果只反馈给对应红条，不覆盖另一台机器的停止失败提示。
    - 确认请求进行中同步加锁禁止重复提交；换条或同任务新增气泵危险时，按「条目 + 安全事项 + 显示地址」语义去重键重新播报读屏并触发 650 ms 防连点保护（`data-swap-guard="true"`），仅补齐机器名或计数变化不重播；`canAcknowledge / canAcknowledgeStop === false` 时显示「请在电脑端确认」且不渲染假按钮；
    - 弹窗 / 确认框 / 审批 / AI 预览 / 发送遮罩 / 下拉 / 搜索打开时，红条仍在遮罩之上可见可点、键盘 Tab 可达、不关弹窗、不抢焦点；焦点已到红条时，下拉菜单（`Picker`）迟到的初始聚焦不得抢回焦点。触发红条操作（鼠标或键盘）自动关闭临时下拉菜单；任务面板胶囊定位（`capsuleMorph.js` / `useCapsuleSheet.js`）在电脑与手机均避让红条底边且不压急停；发送进度窗（`SendOverlay`）不再被气泵提醒压掉；单测 `tests/emergencyAlerts.test.mjs`，浏览器测试 `tests/emergency-bar.browser.mjs`。
- **全局后台轮询减负与画板冗余包替换**（2026-11-30）：
  - `main.jsx` 从 `GET /api/system/info` 读取 `active_job_count`、`pending_approval_sig`、`ai_preview_sig` 下发给三个全局浮层——① `ApprovalCenter` 与 `AiPreviewCenter` 共用 `pollGuard.js::createSigGatedPoller`：空闲且后端字符串签名未变时跳过定时拉取，签名变化时不等定时器立即唤醒拉取；当签名尚未返回或后端查询出错返回 `null` 时保持每轮照常拉取（并从已知签名退回 `null` 时立即唤醒），防止静默漏弹审批或预览卡；
  - ② `JobProgressDock` 在 `activeJobCount === 0` 且当前无运行中/报错任务（且不在 `3.5s` 唤醒保活窗口内）时暂停 1 秒空转轮询；
  - 前端 `api/client.js::postJson` 在调用 `/api/workflow`（排除 `recent`/`status`/`preview`）、`/api/device/framing`、`/api/device/pointer-fire`、`/api/material-lab/send`、`/api/safe-action(action!="status")`、`/v1/approvals/{id}/approve`、`/api/text-task/send`、`/api/jobs/acknowledge-stop` 的请求发出瞬间与结束时（无论成功或报错转入待确认停稳）均派发自定义事件 `moss:job-wakeup`（`JOB_WAKEUP_EVENT`），加上 `activeJobCount > 0` 变化，立即唤醒进度浮层并保持 3.5 秒热轮询跨越连接握手与 3 秒心跳；
  - ③ `voiceApi.builtinStatusLiteShared()` 合并并发 `lite` IPC 请求并通过 `VOICE_BUILTIN_STATUS_EVENT` 广播，`VoiceActivityDock` 在 `/voice` 页直接复用页面高频广播，`VoiceDeviceAllowModal` 在活跃对话期复用 `VoiceActivityDock` 广播；
  - ④ `vite.config.mjs` 以 `enforce: "pre"` 将画板未使用的 `@excalidraw/mermaid-to-excalidraw` 替换为轻量空桩（画板不内置 Mermaid 流程图转图，省去约 3.4 MB 依赖分片，由 `renderBudget.test.mjs` 守护）。

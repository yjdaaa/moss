# 设置导出、作品与雕刻机操作、全局醒目提示

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件保留原 `§7`、`§11` 编号；对应 `frontend/src/features/settings/`、`shared/alerts/`、`shared/lib/`、`shared/workbench/`）。

## 设置与全局弹层

- 设置 → 电脑宽屏两栏左栏固定为「常用、用手机控制、AI 账号、软件更新（可写端）、高级」，「常用」按可用条件展示外观、通知、导出到哪里（直接显示在常用中，单列也不另设入口，旧地址 `/settings/out` 自动定位；浏览器和 Android 旧地址提示由浏览器或系统决定）与关窗口时；手机保持单列。设置 → 高级的五个调机与测试入口见 [高级工具](ai-center.md)。服务端口与「完整过程记录」（`Disclosure`）收在同一「服务与过程记录」分组卡片内。
- 桌面「用手机控制」显示固定码到期日。跨 IP 失败过多时提示暂停截止时间和临时码入口，面板可见且有固定码时每 30 秒刷新状态，忽略晚到的旧请求。
- 配对、关闭主窗口和小智接入申请使用 `Sheet`，分别聚焦配对码、取消、设备备注名。每次打开关闭询问都默认选收进托盘且不记住选择。接入申请仍按队列处理，保留设备核对和自动允许的额外确认。
- 启动失败弹层不能直接关闭，可重试。桌面端可打开日志，远程端可清除连接设置。选择菜单仍与原生控件同步，保留键盘选择、分组和禁用项。

## 7. 设置页的导出目录与导出流程

- 所有导出（画板 PNG / 场景 JSON、预览 G-code / 场景下载、材料库导出）都经 `frontend/src/shared/lib/saveFile.js` 的 `exportFile`；不得在组件里直接用 `<a download>`。
- Tauri 中调用宿主命令 `save_export_file`；返回 `null` 表示用户在“另存为”框中取消，提示“已取消导出”，不当作错误。
- 宿主返回 `export_dir_unavailable:<路径>|<原因>` 时弹出两个动作：“本次保存到下载文件夹”（带 `fallbackDefault: true` 只重试一次）与“重新选择”（调用 `pick_export_dir` 后重试；选择框取消则放弃）。关闭弹窗视为放弃。不得静默改存其他目录。
- 成功后弹出“导出完成”，可“打开所在文件夹”（`reveal_exported_file`）。
- “导出”分区只在桌面版 Tauri 显示（`shouldShowExportSettings`）；Android 与浏览器不显示。目录只能经 `pick_export_dir` 的系统选择框修改，没有路径输入框。
- 「用手机控制」和「导出到哪里」直接显示内容，忽略旧折叠状态。电脑和手机均保留原配对权限、重启提示与草稿离开确认。软件更新统一用 `v` 标版本，发现新版后「检查」为次按钮，检查失败单独显示原因。
- 「AI 账号」直接列出服务商及在用功能，与画板、小智的管理抽屉共用内容。收起时在副标题列出在用功能，展开后只保留功能按钮。点一行展开密钥、地址、模型与操作，收起、切换服务商、离开页面及窗口隐藏时清除已显示的密钥，未保存修改先提醒。底部展开模型目录后更新或清理旧密钥。首次读取时显示加载状态，失败时可重试，成功读到空列表才显示未接入。添加页只缩短展示名称，不改保存的服务商名称、协议、地址或密钥。手机上填某一家的接入表单时，只留表单里的「返回」（回到选服务商，未保存仍先确认）；选服务商那一步仍用页头「返回」回到列表。高级页将服务端口与保存按钮并排，桥接地址统一叫「小智接入地址」。

### 作品和加工参数

- 首页「写几个字」「刻张照片」「打开文件」使用同一份创作会话。材料页维护库内参数，作品里的功率、速度、遍数只影响这一次。已有 G 码按文件内参数执行，选材料用于禁刻核验。
- 「更多设置」保留走刀、填充、图像补偿、沿外轮廓走边框、SD 卡、两点对位、低功率点射和导出。
  - ①「矢量文字」提供「文字刻法」（轮廓描边 `outline` / 实心填充（矢量密排线）`fill` / 排线填充（线距更宽、更快）`hatch` / 外框切割 `cut`；2026-11-16 起四种都先转矢量再规划路线，见融合技术书 r33，真实提交 `text_fill` 并与材料库推荐联动）与「起点」（木牌中心 `center` / 左下角 `lower_left`）；
  - ②「图片处理」独立保存图片路径与本地原图缩略图（与「已有 G 码」互不串文件），提供「成品宽度」 / 「成品高度」（留空自动）与「图像转换方式」（自动识别 `auto` / 照片灰度抖动 `dither` / 清晰黑白线条 `threshold`；2026-11-16 技术书 r38 对齐 LightBurn Image Mode 另增 Jarvis `jarvis` / Stucki `stucki` / Atkinson `atkinson` / 有序抖动 `ordered` / 网点 `halftone` / 报纸网点 `newsprint` / 素描 `sketch` / 灰度变功率 `grayscale`；
  - 选网点时显示「网点网格」（mm，留空自动）与「网点角度」（°，留空 45），选灰度时显示「灰度最小功率」（最小功率 %，最大功率即本次功率）与提示；
  - 所有模式另有「点宽补偿」（mm，留空不补偿）、位图扫描时的「中间调」滑块（2026-12-13 r107 / r111，滑块常用范围 0.5～2、步长 0.05，校验与提交区间对齐后端与 MCP 0.4～2.5，超出滑块范围时滑块夹紧端点、文案与提交仍保持实际值；纯逻辑 `workbenchParams.js::resolveImageMidtone`：用户**没动过**滑块时不提交 `midtone_gamma` 让机器 `photo` 中间调生效，滑块位置与 显示值 按 `purpose=photo` 推荐接口返回的 `midtone_gamma` 显示并标「这台机器实测」，无机器值时为「1.00 · 不调整」且预览签名与旧版一致；用户**动过**滑块（含拖回 1）就显式提交 `midtone_gamma`，有机器实测值时提供「恢复机器实测」；机器值或用户改动均使预览签名变化；矢量轮廓描边时隐藏）、「黑白反过来」（反相，石板 / 玻璃）与「直通」（直通，不重采样）；
  - `imageParamsPayload` 只发送当前模式相关且已填写的字段，填错弹「图片参数填写有误」，这些输入都计入预览签名，隐藏模式的输入不计入。首页「画板」点击直接跳转 `/draw`；
  - 「发送记录和 G 码」里的最近任务回填（`recentTaskRecall` / `recallFromWorkflow`）仅在原任务含 `input.manual_params` 或 `regenerated_from` 时开启自定义参数，否则（含 G-code 任务）显式关闭自定义参数，同时补回任务级 `fill_options` / `cut_options` / `path_options` 与文字 `engrave_route`；
  - 材料页跳做作品弹层写入 `"surface"` 等非数字厚度时，做作品弹层与推荐查询先经 `normalizeNumericThickness` 规整为正数再请求，`MaterialRecipeSheet` 支持对仅含 `surface` 条目的材料原位编辑（不新建 `3mm` 档），画板多图层对纯 `surface` 材料禁用「放入切割」并说明原因、推荐查询失败时留空显示「没有推荐参数」而非兜底 `80 / 400`、手改图层参数显示「已手动改」与「恢复推荐值」；画板采用加工反馈后同步回填左侧自定义功率 / 速度 / 遍数并刷新预览签名，做作品弹层派生资产水合同步刷新过扫描说明 `fillNote`；
  - 输入签名变化会让预览过期。更新或失败时不能发旧刀路。尺寸、时间和起点见做作品弹层，实际工艺、来源及警告见「发送记录和 G 码」。加工反馈可点常见症状，采用调参仍须确认，只生成新预览。
  - 首页「接着刻」、做作品弹层、任务面板、顶栏急停沿用原发送、复核和中断路径。急停走实时通道，仍需在机器旁确认停稳。

### 雕刻机与移动激光头（2026-12-27，融合技术书 r152）

- `/device/laser` 在手机端与窄窗保持单列分组；电脑宽屏两栏下标题行展示连接状态与「连接设置 / 断开」（气泵未关 / 停机未确认 / 报警三类紧急提醒已收拢到全站唯一顶部红条 `EmergencyAlertBar`，设备页与左栏只保留圆图标红色状态提示，不再重复渲染 `LaserAlerts` 卡片），下方左侧呈现纯只读工作区位置图（`LaserBedMap` + `laserBedPosition.js`，单测 `tests/laserBedPosition.test.mjs`：仅当固件真实报出 X/Y 行程且读到落入行程内的机器坐标 `mpos` 或 `wpos + wco` 时才画十字落点，断开、延迟握手、异通道或仅 `wpos` 时只画轮廓与文字说明，绝不猜测落点且不可点击移动）与「移动激光头 / 先走一圈边框」，右侧呈现能刻多大、吹气泵、通信速度，底部保留三张能力卡、当前作品与全部作品入口。作品就绪时「先走一圈边框」调用 `useEngraveFraming`，没有可用范围时先回作品。日志内可回填最近任务、移除草稿文件、查看反馈，回填不发送。
- `JogSheet` 的四个方向键同时写方向和距离，点击即确认单步。步长有 0.1、0.5、1、5、10 mm，初始 1 mm。设起点、回起点、机械回零、解除报警分别经 `showConfirm`，回起点仍走关光的 `absolute_move`，固件关闭回零时禁用回零。
- 所有移动仍经 `resolveHeadJogGuard` 与 `createHeadSafeActionRunner` 同步加锁、复核目标并调用 `/api/safe-action`。未配置、未握手、异通道、任务占用和在途执行均显示原因并禁用操作。严格模式收到 202 只提示待批准。
- 流式任务中功率与速度支持 −10%、100%、+10%。`useLiveOverride` 只使用运行任务原通道，控制器 `Ov:` 非 100% 时保留提示。
- 数字孪生舱在 ≤ 1180px 时保持左右并排（`minmax(0, 1.35fr) minmax(280px, 1fr)`），≤ 760px 才上下堆叠。
- 浏览器覆盖见 `laser-device`、`lan-discovery`、`dialog-estop*`、`phone-layout`、`wired-flow` 和 `usability-layout`。
- 创作画板由 `pages/DrawPage.jsx` 组合 `features/draw` 的工具条、底栏、弹层和操作逻辑。单行状态条 `DrawStatus.jsx` 显示当前操作、工具提示与独立同步告警。弹层打开时告警移到面板顶部，恢复同步后清除。窄屏先收起工具提示，给同步告警留位置。见 `tests/draw-ai-bar.browser.mjs`。

## 11. 全局醒目提示与系统通知（2026-12-05，融合技术书 r89）

只做展示与导航，不执行任何动作：提示卡和系统通知上的按钮只把用户带到现有界面（审批卡、首页、小智对应页面），批准、开始、停止、急停、推送都仍在原处由用户自己操作。页面不会因为点提示发出任何写请求（`tests/alerts.browser.mjs` 断言）。

- **结构**：
  - 纯逻辑 `alertsState.js`（检测函数 `(记忆, 快照, 时间) → 事件`、提示栈归约、通知计划、「桌面通知」偏好；单元测试 `tests/alertsState.test.mjs`）；数据汇集 hook `useAlerts.js`；展示 `app/AlertStack.jsx`（挂在 `AppShell` 顶栏之后，样式 `features/run/notices.css`）；系统通知发送方 `alertNotifier.js`（Tauri / 浏览器 `Notification` / 无操作三选一）；
  - 前端才知道的信号（用户点了停止、后台准备由谁发起）`alertSignals.js`，由 `voiceApi.js` 在调用前后记下。
- **展示**：
  - 提示条位于顶栏与主内容区之间、水平居中，流式占位不遮挡页面标题与横幅，并让开急停区域。停机结果未确认、手动关气泵与机器报警三类紧急提醒已统一由全站唯一顶部红条（`EmergencyAlertBar`）展示与确认（恢复出来的记录在原句后加「上次关闭前未确认」），`AlertStack` 不再叠放 `manual-air-off` 或在途 `stateUnknown` 红卡（亦不再需要 `homeHaltSuppressKeys` 抑制逻辑），但仍保留 `job-abnormal` 系统通知触发与去重，以及已离开列表的历史失败/取消红卡。手机操作按钮至少 44 × 44 像素，长列表可滚动。
  - 红 = 安全（`role="alert"`）、黄 = 需要处理、绿 = 完成（`role="status"`，底部带 8 秒 `scaleX` 进度条 `[data-testid=alert-progress]`，由 `alertProgressTiming` 按 `expiresAt` 剩余时间或暂停态 `fadeMs` 计算 `animationDuration` 与负 `animationDelay`，并随窗口可见性同步 `animationPlayState: running / paused`，与真实消失时刻一致）。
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
| b 雕刻异常停止 | 见下方「b 雕刻异常停止」详述 | 红，粘住，「去查看」按任务来源跳回首页、创作画板（`/draw`）或材料实验室（`/material-lab`）；若已在目标页则只滚回顶部，不自动关闭安全类提示 |
| c 雕刻完成 | 同上，`completed` | 绿，淡出，只弹一次（点击「去查看」导航或滚回顶部后自动收起） |
| d 内置语音服务停止或启动失败 | 内置模式下系统信息 `voice.device_sessions` 由有变无，连续 12 秒才算意外停止；用户点了停止（`voiceApi` 在 `voice_builtin_stop` 成功后记信号）不提示，用户启动、重启、保存会使其重启的设置或点击受管克隆「启用」（`voice_managed_clone` `enable`）前后 45 秒内不提示；从未跑起来且内置语音状态 `last_error` 非空算启动失败 | 黄，粘住，「打开小智」（持续状态提示，点跳转不自动收起，服务恢复或切走内置链路后自动解除） |
| e 长时间准备完成或失败 | 本机声音克隆「准备并试听」的开始与最终结果由 `voiceApi` 包装层发信号（用户取消、已有任务在准备不算失败）；本地模型下载与 Laya 运行环境读内置语音状态 `local.models[].progress` / `local.laya_setup.state` 的“进行中 → 结束”边沿，取消不提示。失败类按槽位稳定键去重（`prep-failed:clone`、`prep-failed:models`、`prep-failed:laya`），开始重试或后续成功时自动解除；用户正停留在前台 `/voice` 且对应分组展开可见时（`isTargetGroupVisibleInFront`）抑制重复顶栏失败横幅（就地展示卡片报错） | 完成绿、失败黄，「打开小智」（点击跳转到达分组后自动收起一次性失败通知，`dismissOnAction`） |
| f 新设备请求接入 | 内置语音状态 `devices[]` 里新增的待允许设备编号 | 只发系统通知，不另弹应用内提示（`VoiceDeviceAllowModal` 已提示） |
| g 磁盘不足已暂停保存录音 | 内置语音状态 `process_trace_low_disk` 由 false 变 true，恢复后解除 | 黄，每次出现一次，「去清理」到「记录」标签的实时调试记录分组 |
| h 固件 / 唤醒词推送最终结果 | 见下方「h 固件 / 唤醒词推送最终结果」详述 | 完成绿、没有确认黄，「去设备页」（点击跳转后自动收起一次性未确认通知，`dismissOnAction`） |

- **b 雕刻异常停止（数据与条件）**：
  - 运行中任务在 `state.seen` 里一并记住来源目标（按 `draw-` / `cal-` 编号前缀、画板最近预览或状态查询结果识别）；从 `/api/jobs/stop-targets` 消失后，用 `POST /api/workflow {action:"status"}`（标定矩阵用 `/api/material-lab/status`）查最终状态，`failed` / `cancelled` 才提示。
  - 后端 `finish_active_send_job` 会把每次取消 / 失败都以同一个编号转进“状态未知”列表（不带 `workflow_id`，因为无法证明激光已物理停下）：列表里的 `state:"unknown"` 由全站唯一顶部红条（`EmergencyAlertBar`）统一显示并要求现场确认，`alertsState` 对其只按已记住的来源目标触发一次 `job-abnormal` 系统通知（不在 `AlertStack` 叠第二张红卡，也不对 `unknown` 任务追查 `workflow`）；用户确认停机使其离开列表后追踪随之清掉，任务以同一编号恢复运行再停止时会重新发通知。
  - 已离开列表（非 `unknown`）且查到终态 `cancelled` / `failed` 的历史任务红卡仍由 `AlertStack` 展示，在发起新一单正常雕刻任务（`!unknown && !framing`）或有雕刻任务正常完成时自动退场；运行中任务消失后查不到最终状态就什么都不弹。
  - 注意 `cancelled` 也提示，因为急停与取消在后端都落为 `cancelled`，无法区分
- **h 固件 / 唤醒词推送最终结果（数据与条件）**：
  - 固件读 `voice_firmware_status` 记录（设备上报新版本为完成；下载过但到期仍未上报为“没有确认结果”）；唤醒词 / 画风包读 `voice_wakeword_status` 的 `screen_pack_state`（离开 `pending_download` 且不是 `download_expired` 为完成）。只对这次会话里亲眼看到还在等的推送出结果，不翻旧账。
  - 未确认失败按稳定键 `push-failed` 去重，重新发起推送或后续推送完成时自动解除。
  - 用户在固件卡里点「取消推送」（`voiceApi.firmwareManage` 的 `cancel`）会提前发 `firmware-cancel` 信号，之后不再盯这条（后端取消把 `expires_at` 设为当下，否则会被当成“没有确认结果”）；若取消调用失败（如后端返回 409 已完成），再补发 `firmware-uncancel` 信号撤回取消并恢复跟踪该推送

- **请求成本**：
  - 优先复用已有轮询——待批准数、任务进度、语音是否在运行分别来自 App 已有的系统信息轮询（每 3 秒，窗口隐藏时暂停）、外壳中的 `useActiveJobs` 和 `VOICE_BUILTIN_STATUS_EVENT` 广播，没有新增高频请求。
  - 只有两种情况 `useAlerts` 自己补请求：有事要盯（已消失任务的最终状态每 1.5 秒、模型下载 / 环境准备每 3 秒、唤醒词推送每 10 秒、固件推送每 30 秒，各自有上限，盯完即停；语音关心 `last_error` 时每段“没在运行”只读一次，失败或返回无效状态时按 30 秒起指数退避至多 5 分钟，运行 / 停止切换或启动、重启、保存设置的生命周期信号后才再读），以及窗口被遮住或最小化（`document.hidden`）时已有轮询都暂停，系统通知恰好为这种时候准备，所以按慢节奏补一轮（空闲 20 秒、有事 8 秒）；
  - 「桌面通知」关闭、或发送方是无操作（Android `unsupported`、通知权限 `denied` 或没有 `Notification` 的浏览器）时发不出通知，这一轮直接跳过（`shouldPollWhileHidden`）。
  - 轮询循环由 `createAlertPollLoop` 单例调度，运行中收到可见性切换只置 `rerun` 标记由 `finally` 排期，避免分裂并行定时器。窗口可见且没有事要盯时不发任何请求。
- **不弹的**：保存、测试、每轮对话、建议类、已有就地说明的警告、设备屏幕显示（以后再做）。

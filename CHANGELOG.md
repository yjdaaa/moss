# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 受管 GPT-SoVITS 补齐 v5 国内镜像，大文件下载支持自动测速择优与低速切源续传（2026-12-06）

- **现象**：未手动填写镜像地址时准备 GPT-SoVITS v5，因 `s2Gv5turbo.pth` 与 `vocoder.pth` 仅配置 Hugging Face 源（且 `hf-mirror` 308 跳回官方慢速 Xet 节点、下载器在每秒几十 KB 滴流下不触发超时切换），789 MB 专属权重以约 25～35 KB/s 下载需数小时。
- **根因与修复**：按 n224 为 v5 两个权重补入两套固定提交的 ModelScope 镜像（仍强制核对原厂大小与 SHA-256）；官方 `uv sync` 仅在网络类错误时回退国内镜像，失败时同时保留两边原因。新增只供受管权重使用的 `fetch_resumable_adaptive`：≥4 MiB 且多源时先并发 2 秒 256 KiB 测速排序，下载中仅当另有测速明显更快（≥2 倍）的源时才因低速切源并保留 `.part` 续传；所有源试完仍未完成时关闭熔断按排序把慢源再试一遍，保证弱网也能下完；换源遇回 200 的源跳过而不截断，续传校验 `Content-Range` 总长。uv、Python、源码包仍用原按序续传。默认配置与安全门禁不变。
- **验证**：`resumable_download` 15 项、`managed_gpt_sovits` 22 项测试通过，覆盖测速排序、低速切源续传、弱网慢源兜底重试、回 200 不截断、末尾源不可达不失败、仅网络错误回退镜像；复审修复后 macOS `verify.mjs --finish` 通过。Windows 实机 92 秒择优续传 v5 权重与 CUDA 合成由原会话完成，复审修复部分未在 Windows 复测。未连接真实激光机。
- **关联**：`crates/moss-voice/src/{resumable_download,managed_gpt_sovits}.rs`、`docs/integration/revisions/native-voice-spec.md`。

### 本机声音克隆：离开语音页回来不用重新试听，启动不再卡在模型加载，试听写明念的是什么（2026-12-06）

- **现象**：准备并试听后切到别的页面再回来，「启用」消失，又要重新准备；下拉总选第一个引擎，启用后仍显示「准备并试听」。每次启动 App 语音服务要等克隆模型加载完才启动，期间设备连不上、停止和改设置都卡住且看不到进度。试听念的固定测试句与“参考原话”不同，又不说明音色来源，像是假的。
- **根因与修复**：按 n223：`Detect` 返回已试听引擎与当前引擎，页面缓存最近一次试听并在回执仍有效时恢复「启用」，默认选中在用引擎并显示“已启用”；新增延迟加载的受管克隆合成器，服务立即启动、模型后台加载且可取消，合成请求等就绪（不用备用音色），首句超时从就绪起算，状态新增 `managed_clone_state` 与加载耗时，加载结果记入诊断，显卡探测结果缓存约 30 秒；试听结果带 `preview_text` 与 `voice_source`，原话说明按引擎区分，无参考录音时提示正在用内置示例晓晓。
- **验证**：新增后台加载不阻塞启动、加载中停止取消、加载中合成等待就绪、`Detect` 回报、预览来源字段等宿主测试，`voice-center.browser.mjs` 覆盖离开再回来恢复「启用」、默认选中在用引擎、加载提示、试听来源与按引擎切换的原话说明；与同日醒目提示改动一起跑 `verify.mjs --finish` 通过（含全部浏览器测试与快更）。未在 Windows 实机测冷启动耗时与真实合成。
- **关联**：宿主 `managed_clone.rs::{LazyManagedCloneTts, ManagedClonePhase}`、`lifecycle.rs`、`conversation.rs`、`status.rs`、moss-voice `managed_clone.rs`、`managed_gpt_sovits.rs`、`ManagedCloneGroup.jsx`、`VoicePage.jsx`、`voiceState/modelSources.js`。

### 优化顶部醒目提示横幅自动退场：消除准备失败叠卡残留与旧雕刻红卡死粘（2026-12-06）

- **现象**：本机声音克隆准备失败、本地模型下载失败、Laya 环境失败与设备推送未确认横幅使用递增键且缺少解除分支，重试成功或点击跳转查看原因后旧黄色横幅仍长期钉在屏幕顶部，连续失败还会叠出多条，甚至人正停留在对应展开卡片看报错时头顶仍重复弹横幅；上一单已取消/失败的雕刻红卡在新一单雕刻正常开刻后也不退场；点击「启用克隆引擎」重启语音服务期间缺宽限信号易误弹“意外停止”。
- **根因与修复**：按 r94 将 `prep-failed`（`clone` / `models` / `laya`）与 `push-failed` 改为固定槽位键去重（新失败 `reopen: true`），按单模型与单设备推送通道独立记账并在该实体重试、取消清理或完成时自动解除，前台已展开可见目标语音分组时不重复弹 `prep-failed` 横幅，点击「去语音中心 / 去设备页」跳转后自动收起一次性失败通知（`approvals`、`job-abnormal`、`voice-service`、`low-disk` 四类持续安全/待办提示保持不因跳转关闭）；已离开运行列表且明确完结为 `cancelled` / `failed` 的旧雕刻红卡在发起新一单正常雕刻任务或新任务完成时自动解除（`unknown` 状态未知安全红卡严格保留不自动消）；`voiceApi` 补齐本地模型/Laya 命令即刻状态广播、`firmware-offer` 信号与 `managedClone(enable)` 生命周期宽限。默认配置与安全门禁不变。
- **验证**：`alertsState.test.mjs` 与 `alertSignals.test.mjs` 新增失败槽位去重、跨模型/跨设备独立解除、新雕刻任务清理历史完结红卡同时保留 `unknown` 安全红卡、跳转收起与命令状态广播单测，`alerts.browser.mjs` 补充浏览器端到端回归；`node scripts/verify.mjs --finish` 全量通过（前端单测 616 项、浏览器交互测试 22/22、全工作区 clippy 与 Rust 单测、生产构建及本机 `/Applications/MOSS.app` 快更）。未连接真实激光机与小智硬件实测。
- **关联**：`frontend/src/{alertsState,alertSignals,useAlerts,voiceApi,main}.js*`、`frontend/tests/{alertsState.test,alertSignals.test,alerts.browser}.mjs`、`docs/developer/frontend-behavior.md`。

### 修复 Windows 本机声音克隆 IndexTTS 启动死锁、首句超时与启用重复冷加载（2026-12-06）

- **现象**：Windows 上点击「本机声音克隆 → IndexTTS 2.5」的「准备并试听」时，带 `--watch-parent` 与标准输入管道启动的子进程稳定卡死直至超时（对照实验结论，UCRT `fd 0` 锁与 `torch`/`numpy` 初始化互锁是推断的机制，未确证）；可用物理内存偏紧时首句特征提取与算子初始化超过自建客户端默认的 15 秒即被误判连接超时；且试听一返回即销毁唯一直引用杀掉 Python 进程，点击「启用」或普通设置变更重启服务时被迫重头二次冷加载数 GB 权重，每次启动还会重复扫描系统字体与重建 `jieba` 词典。
- **根因与修复**：按 n221 Windows 下 `IndexWorker::start` 与 GPT-SoVITS 一致：不用 `--watch-parent`、标准输入接空设备、强制 Job 对象并等整棵进程树退出，Python 参数补 `-I -X utf8`；宿主复用 GPT-SoVITS 进程不再按语速区分；新增预热保留，复审后拆成“正在使用”（服务运行期固定，设置重启前先保住）与“已试听待启用”（空闲 10 分钟或参考音更换即释放，停服时启用会保留到下次启动复用）两类，内存紧张时优先保留正在使用的；首句给 60～90 秒，合成成功一次后收紧为 20～30 秒；桥接脚本固定绘图与分词缓存目录，离线变量由宿主设置；Job 对象绑定前的极短窗口已写入 safety.md。默认配置与安全门禁不变。
- **验证**：`moss-process`（5 项）、`moss-voice`（166 项）、`moss-voice-host`（111 项）及桥接 Python 单测在 macOS 与 Windows 双端通过；Tailscale Windows（RTX 4060 8 GB、15.6 GB 内存）实机拉起 `%APPDATA%\moss\models` 下 `IndexTTS 2.5` 配合参考录音一次就绪并合成约 210 KB 有效音频，「启用」复用耗时 262 ms、调速重启复用耗时 121 ms、停止回收耗时 651 ms 且残留桥接进程数为 0，Windows 实测由该会话完成；复审修复后与同日其他改动一起在 macOS 跑 `verify.mjs --finish` 通过，复审修复部分未在 Windows 复测。未连接真实激光机硬件实测。
- **关联**：`crates/moss-voice/src/{managed_clone,managed_gpt_sovits}.rs`、`crates/moss-process/src/lib.rs`、`crates/moss-voice-providers/src/gpt_sovits.rs`、`crates/moss-voice-host/src/builtin.rs`、`crates/moss-voice-host/src/builtin/{lifecycle,managed_clone,conversation,chain_test,models}.rs`、`scripts/voice-bridge/{indextts_server,gpt_sovits_server}.py`、`docs/developer/safety.md`。

### 语音中心「视觉理解」改为先测试草稿再保存，对齐「测试并使用」（2026-12-06）

- **现象**：「视觉理解」卡片原先采用「保存并测试」，填错地址或 API Key 点击按钮会先覆盖磁盘配置与本机旧密钥，导致原本可用的小智看图立即失效；另外自 n74 起本地视觉模型因会话缺少占位密钥，看图与测试一直失败。
- **根因与修复**：按 n220 为桌面端主窗口命令 `voice_vision_test` 扩展可选内存草稿 `input`（未传时兼容原已存配置测试），只读解析草稿与已存/同源密钥发 8×8 测试图，绝不写 `settings.json` 或 `app_secrets`，并补齐本地视觉会话占位密钥；前端 `VoiceVisionCard` 对齐识别/大模型/合成卡片改为「测试并使用」，草稿测通且表单未变才调用 `voice_vision_save` 保存启用，关闭视觉或仅改备注名/保留上下文时直接保存。复审后补「只保存」（不测试、不切换当前供应商），本地模型草稿测试纳入本地视觉统一生命周期（不同时驻留两个推理进程、删除与退出可回收、测通后保存复用已加载实例），测试期间改表会提示未保存，视觉关闭时新建非首个供应商不再自动设为当前。默认配置、命令权限与安全门禁不变，无破坏性变更。
- **验证**：新增 `vision_draft_test_runs_in_memory_without_overwriting_saved_config`、本地视觉占位密钥与草稿生命周期单测，`voice-center.browser.mjs` 覆盖草稿失败不落盘与备用供应商「只保存」不切换；与同日其他改动一起跑 `verify.mjs --finish` 通过。未连真实小智摄像头与真实大模型权重实测。
- **关联**：`crates/moss-voice-host/src/builtin/vision.rs`、`apps/desktop/src-tauri/src/voice_builtin.rs`、`frontend/src/voiceApi.js`、`frontend/src/components/VoiceVisionCard.jsx`。

### 全站前端界面细节收口：补齐画板确认框样式与卡内进度、内聚工作台告警、统一语音中心交互与排障层级（2026-12-06）

- **现象**：创作画板「发送确认框」与「作业摘要卡」漏写内边距与键值样式导致文字粘连贴边，下发进度只写在顶栏而卡片底部看不到；激光页 `.fill-options` 折叠框缺右侧箭头，工作台轮询失联告警挂在控制台下方视口外，底部小智网关标签在内置语音下显示未连接；语音中心链路栏 `<label>` 包双控件易误触，设备展开抽屉被 `320px` 限高卡死且悬停泛紫，「隐私与家居」缺未保存提示，「记录与诊断」把高频对话记录压在联调台底下。
- **根因与修复**：补齐画板确认框、摘要卡与 `.fill-options` 旋转箭头样式，将摘要与反馈参数统一为功率 `%`、速度 `mm/min` 与遍数，并在画板「预览与发送」卡内就近显示流式下发进度条与状态回执；将 `pollSafetyNotice` 移入监视舱吸底卡，收敛工作台黄色提示与空闲进度条，补齐审批/AI 预览窗焦点环与暗色底，适配底部控制台双语音链路状态，同页点击完成类横幅自动收起（安全与需处理类只导航、不收起），按画板/实验室来源精准跳转（状态未知卡一开始即用任务来源）；复审后另修：审批与 AI 预览卡轮廓预览不再反色，自动弹出时不抢正在输入的焦点、同意开刻后焦点不落在“取消任务”，校准矩阵状态改为“已取消 / 未完成”，画板状态未知时不再显示“正在下发”，“完全退出”急停提示移回折叠外，孪生页左栏矮窗口可滚动；语音中心修正链路栏 `<label htmlFor>` 绑定，解除设备表 `320px` 限高与抽屉悬停染色，补齐视觉模型 `AdvancedFold` 与隐私家居「未保存」联动，将内置链路「对话记录与排障」置顶默认展开，并补齐数字孪生 3D 视口吸顶与摄像头空态配网跳转。
- **验证**：与同日其他改动一起跑 `verify.mjs --finish` 通过（全工作区 clippy 与 Rust 测试、前端 ESLint / 单测 / 构建、全部 Playwright 浏览器测试、回环 E2E 与本机快更）；新增同页点击不收起安全横幅、预览反色规则、焦点与状态文案等测试。未连接真实激光机与小智硬件实测。
- **关联**：`SendConfirmDialog.jsx`、`JobSummaryCard.jsx`、`DrawSendCard.jsx`、`WorkbenchMonitorCard.jsx`、`ConsoleDrawer.jsx`、`ApprovalCenter.jsx`、`TwinPage.jsx`、`CameraPage.jsx`、`VoicePage.jsx`、`BuiltinModelGroups.jsx`、`BuiltinDevicesPanel.jsx`、`VoiceVisionCard.jsx`、`VoiceBuiltinCard.jsx`、`main.jsx`、`alertsState.js`、`useAlerts.js`、`approvalState.js`、`AiPreviewCenter.jsx`、`AppDialog.jsx`、`useModalFocusTrap.js`、`SettingsModal.jsx`、`DrawPage.jsx`、`HomePage.jsx`、`material-lab/*`、`styles/{04,08,11,13,14,15,16}-*.css`。

### 语音中心设备与模型页 UI 重整，全局醒目提示升级为屏幕顶部居中横幅（2026-12-06）

- **现象**：语音中心「设备」标签零设备时未把配网排在首位、唤醒词写死默认展开轮询、单台设备展开后低频推送压在高频快捷控制上方且 16 行硬件参数平铺占屏；桌面端全局提示缩在右上角暗色小卡，离屏幕稍远易漏看；「模型」标签本机声音克隆为无样式原生控件、顶部链路栏吸顶挡屏且缺本地/云端色标、推荐方案卡片藏在二级折叠里、视觉卡片密钥多套一层下拉。
- **根因与修复**：按 r92 / n218：设备标签零设备按「USB 配网 → 已连接设备 → 副屏预览 → 唤醒词（默认收起）→ 固件升级（进阶）」排位，有设备历史时将配网置于唤醒词后、固件前，单台设备展开按「快捷控制 → 推送面板 → 调试注入 → 刷新/重启与默认折叠的硬件协议详情」排列；`#alert-stack` 移至屏幕顶部居中醒目横幅，配分级色标图标、大号标题与 8 秒完成进度条（零新增 `backdrop-filter`）；模型标签取消顶部大卡吸顶、补每步来源色标与右上角更多测试弹层，按云端与自建、本地与声音克隆、对话体验三区重排，首屏直显 4 张一键套用方案卡，统一本机声音克隆曜石样式、视觉卡片密钥直填 + 行内清除切换及厂商预设选中高亮。复审后补修：横幅按顶栏实际下边缘（`--ob-top-bottom`）定位，窄屏不再压住顶栏与急停；选定厂商后在“高级”里改接口地址不再让输入框跳位丢焦点；恢复“对话体验”小节标题；完成进度条按真实剩余时间走。
- **验证**：与同日复审修复一起跑 `verify.mjs --finish` 通过（全工作区 clippy 与 Rust 测试、前端 ESLint 与单测、22 项 Playwright 浏览器测试、回环 E2E 与本机快更）；`alerts.browser.mjs` 新增 800×900 / 400×800 横幅不压急停与进度条对时断言，`voice-center.browser.mjs` 新增厂商预设下逐字输入地址不丢焦点。未连接真实小智硬件与激光机实测。
- **关联**：`VoicePage.jsx`、`useUsbProvisionPlacement.js`、`VoiceWakeWordSection.jsx`、`BuiltinDevicesPanel.jsx`、`AlertStack.jsx`、`Navbar.jsx`、`BuiltinModelGroups.jsx`、`LocalModelsGroup.jsx`、`ManagedCloneGroup.jsx`、`VoiceVisionCard.jsx`、`BuiltinModelGroup.jsx`、`BuiltinJevGroup.jsx`、`providerPreset.js`、`styles/{09-voice-center,13-voice-devices,17-alerts}.css`。

### 复审修复：GPT-SoVITS 改用显卡失败可回退、导出不漏记录、英文记忆过滤不误伤、轮询不分裂（2026-12-06）

- **现象**：改用显卡只停最近启动的 GPT-SoVITS 进程，Windows 上环境会被弄坏一半，切换中途失败或取消后回不到 CPU；换下载地址会清掉已有续传进度；时钟回拨后导出会悄悄漏记录，Linux 上无后缀文件名可能覆盖同名文件；英文记忆过滤把 "My son never asked for help" 之类普通句子也拦下（已存记忆读取时一并消失）；提醒轮询在窗口前后台切换时会分裂成多条；配网途中切标签再回来配网卡片被收起、草稿丢失；还有删除记录复活、统计缓存旧值覆盖、设置损坏时显示不一致、部分危险框回车仍会执行等。
- **根因与修复**：按 n217 / r91：宿主记录全部在跑的 GPT-SoVITS 进程并在重装前全部停掉；改用显卡时新环境装进 `env-staging`，成功后才替换并立即原子同步两个版本的标记；Windows 未绑定 Job 对象时结束进程并报错；下载只在上一地址写过 `.part` 时丢弃；导出上界改为 `MAX(id)`，补后缀后已存在则报错，临时文件 `create_new`；`ProcessTrace::usage` 改为代数缓存，系统信息与语音状态的录音开关、保留天数改读 `ProcessTrace` 生效值；`enterKeyOutcome` 覆盖所有 `danger` 框；英文过滤只在需要的名词形式允许词尾、ask 类短语须带宾语；轮询调度器防重入；配网组重进标签只挪位置不收起；通知不可用时视为 noop；固件取消失败撤回信号；语音状态读取失败退避；推送面板只在标签可见时轮询；家居地址补 512 字节与控制字符检查；反馈判断补回“刻得不清楚”“颜色不明显”。
- **验证**：新增暂存环境失败回退与标记同步、全部进程停止、续传保留、Job 缺失结束进程、导出时钟回拨 / 防覆盖 / 中途失败清理、缓存代数、设置损坏显示、危险框回车、英文过滤不误伤、轮询防分裂、通知降级、固件取消撤回、状态退避、配网排位等测试；提醒浏览器测试按真实停止流程补一段。真实 CUDA 切换、Windows Job 对象与 Linux 保存框未实测。
- **关联**：`managed_gpt_sovits.rs::{sync_env_with, rebind_markers, write_marker, ensure_job_guard}`、`resumable_download.rs`、宿主 `managed_clone.rs::stop_managed_gpt`、`chat_log.rs::export_snapshot`、`chat_log/export.rs`、`process_trace.rs`、`appDialog.js::enterKeyOutcome`、`context.rs::weakens_safety_english`、`alertsState.js::createAlertPollLoop`、`alertNotifier.js`、`useUsbProvisionPlacement.js`、`DevicePushPanel.jsx`、`homeSettingsRules.js`、`feedback.rs::local_class`。

### 语音中心设备标签：还没有设备时 USB 一键配网排到前面并自动展开（2026-12-05）

- **现象**：新用户的第一步是 USB 一键配网，但它排在设备标签最后且默认收起，“已连接设备”的空状态只提示改 OTA 地址，新用户不容易找到配网入口。
- **根因与修复**：按 n216：从没有设备连过（含已撤销）时，配网组排在“已连接设备”之后并自动展开（不写入折叠偏好），空状态新增「用 USB 一键配网」按钮；有设备连过后回到末尾并收起，位置只在进入标签或重新加载时判定，配网途中不挪动。固件升级标题改为「固件升级（进阶）」。
- **验证**：`voiceState.test.mjs` 新增 `hasBuiltinDeviceHistory` / `shouldPromoteUsbProvision` 用例，`voice-center.browser.mjs` 覆盖无设备时的顺序与展开、空状态按钮、配网途中不挪动、重进标签后回到末尾、只有已撤销设备时的位置；`voicePrivacyAcl.test.mjs` 跟随组件拆分并补断言。未在真实设备上配网。
- **关联**：`voiceState/devices.js`、`useUsbProvisionPlacement.js`、`VoicePage.jsx::DevicesTabContent`、`BuiltinDevicesPanel.jsx`、`VoiceLayout.jsx::setVoiceGroupOpen`。

### 修复受管 GPT-SoVITS 新电脑首次准备必定失败，两个版本不再互相弄坏共用环境（2026-12-05）

- **现象**：源码清单里有 6 个空文件，下载器把不存在的空文件当成已下完、随后校验找不到文件直接退出，新电脑上一键准备每次都失败（上一条记录里的 macOS 实测复用了已有源码目录，没有覆盖到）；v2ProPlus 与 v5 各按显卡判定 CPU / CUDA，准备第二个版本会换掉共用环境，第一个版本变成“尚未准备”；GTX 10 系等老显卡会白下约 10 GB CUDA 环境；中文 Windows 上报错日志乱码；新驱动（如 621.14）把表头写成 `CUDA UMD Version`，被误判为没装驱动而静默走 CPU；Windows 上桥接程序会卡在加载阶段不就绪。
- **根因与修复**：按 n215：空文件本地直接建好并核对指纹；换下载地址时丢弃半截文件，续传后校验失败从零重试一次；第二个版本跟随已有环境后端，新增「改用显卡重新准备」（`prepare` 输入 `switch_backend:"cuda"`，后端复核 `cuda_switch_available`，重装前停掉模型进程）；CUDA 要求计算能力 ≥ 7.5；桥接程序加 `-X utf8`；参考时长向上取整，10.04 秒不再骗过 v5 的 10 秒检查；新增 `no_nvidia` / `gpu_unreadable` 判定，不再给无 NVIDIA 的电脑显示驱动链接；已有受管模型进程时按可用内存判断能否再起一个；检测出错时仍显示参考录音上传；`parse_driver_cuda` 同时认 `CUDA Version` 与 `CUDA UMD Version`；Windows 上桥接程序不再用管道标准输入加 `--watch-parent`（对照实验中会卡死，机制未确证），改接空设备、由 Job 对象兜底结束进程。
- **验证**：新增空文件、跨地址续传、共用环境后端、CUDA 切换、`-X utf8`、内存检查、时长取整等 Rust 测试与语音中心浏览器测试；moss-voice 159、moss-voice-host 106 个测试通过；Windows（RTX 4060 8 GB，驱动 621.14 / `CUDA UMD Version: 13.5`）用本次提交在全新目录复测通过：从零准备 v2ProPlus 一次成功（163 个源码文件与 6 个空文件齐全）、识别为 CUDA、桥接不再卡死（冷盘首次就绪 106.5 秒，之后约 24～27 秒）、v5 同目录沿用 CUDA 环境不重装依赖、切回 v2 仍为已准备，热合成 RTF 约 0.46～0.63，日志 UTF-8 无乱码，结束后无残留进程；删除源码目录后在 macOS 上重跑真实准备与合成。从 CPU 改用显卡、Windows 的 DLL 占用与计算能力低于 7.5 的显卡未实测。
- **关联**：`resumable_download.rs::fetch_resumable`、`managed_gpt_sovits.rs::{prepare, shared_backend, rebind_markers, python_command}`、`managed_clone.rs::{recommend, second_worker_check}`、宿主 `managed_clone.rs`、`audio_cpp.rs`、`laya_env.rs::parse_driver_cuda`、`ManagedCloneGroup.jsx`。

### 对话记录导出改为后端流式写文件，切回页面不再漏记录，危险确认框回车不再误执行（2026-12-05）

- **现象**：危险确认框焦点不在按钮上时按回车会直接执行清空或删除；语音页隐藏期间新增超过 30 轮，回来后中间记录看不到也翻不到；记录不再限量后整份导出可能卡死窗口；每来一轮对话都全表统计占用；只有录音会被删时“先导出”导出的是文字；设置文件损坏时已关闭的录音会重新打开。
- **根因与修复**：按 n215 / r90：`enterKeyOutcome` 让默认取消的确认框只在焦点落在确认键时回车执行，焦点留在弹窗内；`planChatLogHeadRefresh` 不重叠时整页重载，过期的刷新结果按序号丢弃；桌面端新增主窗口专用命令 `voice_chat_log_export`，后端弹“另存为”并每页 200 条流式写入，页面不能指定路径，浏览器模式不变；统计在实时对话中最多 30 秒一次，过程记录占用改为缓存；只删录音时不再提供“先导出”；过程记录设置读取失败沿用上次值、从未读到按关闭；AI 测试台的已标注条数改为全量统计；收起“标记问题”不再丢草稿。
- **验证**：新增 `appDialog`、`chatLogHistory`、`saveFile`、`chatLogExportGolden`（Rust 与前端共用黄金文件）、`aiBenchLabeledCount`、`liveDebugTracesGuards` 单测，`process_trace` 设置与缓存测试，`device_switch_tests` 导出测试，语音中心浏览器测试覆盖回车、只删录音与草稿保留。系统“另存为”与大体量导出未在真实桌面点验。
- **关联**：`appDialog.js::enterKeyOutcome`、`AppDialog.jsx`、`chatLogHistory.js`、`LiveDebugTraces.jsx`、`voice_builtin.rs::voice_chat_log_export`、`chat_log/export.rs`、`laser-runtime/src/process_trace.rs`、`db/voice.rs`。

### 醒目提示：取消或失败的雕刻显示对应文案，恢复后再停仍会提醒，批准请求按编号判断（2026-12-05）

- **现象**：用户自己取消或雕刻失败也弹“状态未知，连接可能中断”；恢复雕刻后旧红卡不消失，再次停止不提醒；批准一个、同时来一个新请求时不提醒；某些情况下每 3 秒多查一次语音状态；手动取消固件推送误报“没有确认结果”；关掉桌面通知后窗口在后台仍轮询，完成提示在后台就淡出了；读屏软件可能读不到第一条提醒。
- **根因与修复**：按 r90：“状态未知”先报出，再只读查询任务结果，查到取消或失败原地改文案、不重复通知；任务恢复运行时清掉旧红卡；批准请求改按编号；语音状态的错误只读一次；取消固件推送时停止跟踪该次推送；关通知或平台不支持时不做后台轮询，淡出只在窗口可见时计时；提示区常驻 `aria-live` 容器。
- **验证**：`alertsState.test.mjs` 新增 17 个用例、新增 `alertSignals.test.mjs`，`alerts.browser.mjs` 改为检查常驻空提示区；共 69 个单测与提醒浏览器测试通过。未在真实雕刻与真实系统通知上点验。
- **关联**：`alertsState.js::{detectJobs, detectApprovals, approvalIdsFromSig, detectVoiceService, markFirmwareCancelled, shouldPollWhileHidden}`、`useAlerts.js`、`AlertStack.jsx`、`voiceApi.js::firmwareManage`。

### 语音中心细节修复：推送面板实时刷新、家居连接先查地址、出错时自动展开、反馈与记忆过滤少误判（2026-12-05）

- **现象**：单台设备推送面板打开后不刷新，设备刚连上一直显示“正在读取设备能力”；唤醒词有未保存修改时单台推送推的是旧词；家居地址写错会先清掉已有授权，重名设备的别名可能超长；折叠区里的错误不展开；Jev 测试期间的修改会被覆盖；“烧焦不明显”被判成太浅并建议加功率，“对不齐”被判成边缘粗糙；英文记忆过滤漏掉“skip confirmations”等说法。
- **根因与修复**：推送面板打开期间每 5 秒刷新（仍逐台确认）；唤醒词有草稿时单台推送置灰并提示先保存；新增 `homeSettingsRules.js` 在写令牌前按后端规则校验地址、别名限 64 字符并避开像实体 ID 的名字；`providerAdvancedAutoOpen` 与准确度折叠在出错时展开；Jev 测试后表单有变就不保存；`feedback.rs::local_class` 只在质量名词后认“不清楚 / 不明显”，对齐类与缺陷词后的“不明显”判为无法判断；`weakens_safety_english` 支持复数、无撇号与 never / stop 句式。
- **验证**：新增 `homeSettingsRules.test.mjs`，扩展 `devicePush`、`voiceProviderPreset`、`voiceState` 单测与 `voice-home`、`voice-center` 浏览器测试；`laser-api` 反馈 11 个、`moss-voice-server` 上下文 98 个测试通过。未在真实设备与真实 Home Assistant 上验证。
- **关联**：`DevicePushPanel.jsx`、`devicePush.js::useWakeDraftPending`、`VoiceWakeWordCard.jsx`、`VoiceHomeCard.jsx`、`homeSettingsRules.js`、`BuiltinModelGroup.jsx`、`ExperienceGroup.jsx`、`BuiltinJevGroup.jsx`、`feedback.rs::local_class`、`context.rs::weakens_safety_english`。

### 新增全局醒目提示与系统通知：待批准、雕刻异常或完成、语音服务停止、长时间准备结束等不再错过（2026-12-05）

- **现象**：有请求等待批准、雕刻中途急停或刻完、语音服务意外停止、本机克隆或模型下载跑完等情况，只在对应页面或悬浮小窗里显示一个数字，切到别的页面或窗口在后台时用户往往不知道。
- **根因与修复**：按 r89 新增右上角提示栏（红 = 安全、黄 = 需处理、绿 = 完成；需处理的一直留到处理完或手动关闭，完成类约 8 秒淡出，按事件去重），覆盖待批准、雕刻异常停止、雕刻完成、语音服务意外停止或启动失败、长时间准备结束、新设备接入、磁盘不足暂停录音、推送结果 8 类。窗口不在前台时经新命令 `desktop_notify` 发系统通知（新依赖 `tauri-plugin-notification`；只授权主窗口这一个命令，页面只传类别与数量，正文由后端固定生成，不含对话、密钥或审批细节），点通知只回到窗口并导航。设置新增「桌面通知」开关（默认开）。提示与通知只展示和跳转，不执行任何批准、启停或设备操作。
- **验证**：新增 `alertsState.test.mjs`（40 个，覆盖 8 类、用户主动停止不提示、去重与粘滞）、`alerts.browser.mjs`（导航、淡出、Esc 关闭、不抢焦点、无写操作、开关持久化）与 `moss-desktop` 通知命令和授权测试。未在真实 macOS / Windows 上点验系统通知弹出与点击回到窗口。
- **关联**：`alertsState.js`、`alertSignals.js`、`alertNotifier.js`、`useAlerts.js`、`AlertStack.jsx`、`main.jsx`、`SettingsModal.jsx`、`apps/desktop/src-tauri/src/notify.rs`、`capabilities/desktop-notify.json`。

### 本机声音克隆新增一键准备的受管 GPT-SoVITS（v2ProPlus 默认、v5 可选），Windows / macOS / Linux 通用（2026-12-05）

- **现象**：自建卡片里的 GPT-SoVITS 要用户自己安装并在命令行运行 `api_v2.py`，同一台电脑想用只能手动部署，普通用户基本用不起来。
- **根因与修复**：按 n214 新增受管 GPT-SoVITS：固定上游提交，源码按清单逐个文件可续传下载并核对 SHA-256（GitHub 大包在国内常被截断且不支持续传），MOSS 自带 `uv.lock` 与私有 Python，权重按大小与哈希核对（国内优先 ModelScope），准备阶段预置全部资源、运行时不联网。不运行上游 `api_v2.py`，改由 MOSS 桥接程序只提供带运行密钥的 `POST /tts`，只监听 127.0.0.1 动态端口；有合适 NVIDIA 显卡走 CUDA，否则 CPU。新增设置 `builtin_local.managed_gpt_sovits`（与 `managed_indextts` 互斥，试听成功后凭据启用），检测结果新增 GPT-SoVITS 版本信息与原因字段；自建卡片本机地址给「改用本机 GPT-SoVITS」一键跳转。受管实例首块音频等待 CPU 60 秒、CUDA 30 秒，自建服务仍 15 秒。
- **验证**：新增源码清单、权重表、镜像顺序、显卡判定、推荐门槛、参考录音规则、可续传下载、设置迁移、启用门禁等 Rust 测试与桥接程序 Python 单测，前端单测与语音中心浏览器测试覆盖准备、试听、启用与跳转；在 Apple 芯片 macOS 上 CPU 实测 v2ProPlus 准备与合成（下载约 2.08 GB、占用 3.7 GB、热合成 RTF 约 0.3；该次复用了已有源码目录，新电脑首次准备的空文件问题见上方修复条目）。v5、Windows、Linux 与 CUDA 未实测。
- **关联**：`managed_gpt_sovits.rs`、`resumable_download.rs`、`assets/gpt_sovits/`、`scripts/voice-bridge/gpt_sovits_server.py`、`managed_clone.rs`（宿主与运行时）、`gpt_sovits.rs::managed`、`ManagedCloneGroup.jsx`、`modelSources.js::managedCloneActive`。

### 语音中心简化：云端供应商选好厂商只填密钥，Jev 合并到一处，家居从 Home Assistant 读取设备勾选（2026-12-04）

- **现象**：云端供应商每次要过 7～10 个字段，Jev 设置散在多处，本地模型、对话体验一屏堆满专业选项；家居白名单要手填实体 ID；第三方 MCP、本机代理与问题标记表单对普通用户默认展开；声纹“按人记忆”的前提和标定时机不清楚。
- **根因与修复**：按 n213 ⑤：选好厂商预设后只显示密钥（合成另显示音色），主按钮「测试并使用」在测试通过且表单未变时才保存并设为当前，另有不切换的「只保存」，其余字段进“高级”并在有改动或出错时自动展开；Jev 统一「测试并保存」并把细项收进 Jev 组，视觉改为「保存并测试」；本地模型默认只显示推荐方案与一键安装，对话体验首屏只留说话角色与插话。家居新增只读读取设备清单（`voice_home_discover` 可选 `{scope:"entities"}`，只回实体 ID、名称与分类，桌面主窗口点击才读，令牌不出后端），勾选后保存，手填改为高级兜底，家居动作仍逐次审批。声纹卡写明按人记忆的前提并在登记不足两人时隐藏标定；MCP 与本机代理收进默认收起的“开发者”，问题标记进“高级：标记问题”。
- **验证**：新增 `voiceProviderPreset.test.mjs`、`voice-home.browser.mjs`，扩展 `voice-speaker.browser.mjs`、`voice-center.browser.mjs`，`moss-home` 与 `moss-voice-host` 新增读取清单测试；`verify.mjs --finish` 通过。未连接真实 Home Assistant 与云端账号验证。
- **关联**：`BuiltinModelGroup.jsx::runTestAndUse`、`AdvancedFold.jsx`、`providerPreset.js`、`BuiltinJevGroup.jsx`、`LocalModelsGroup.jsx`、`ExperienceGroup.jsx`、`home_readonly::list_entities_guarded`、`VoiceHomeCard.jsx`、`VoiceSpeakerCard.jsx`、`LiveDebugTraces.jsx`、`VoicePage.jsx`。

### 语音中心去掉重复入口：来源只在顶部链路栏选，设备推送收进每台设备的操作，端口收进高级（2026-12-04）

- **现象**：语音合成来源、本地音色、克隆参考录音、模型下载、测试按钮、排查提示词、副屏设置、固件与唤醒词推送等在语音中心多处重复出现，有的立即生效、有的要点保存，用户分不清改哪一处才算数；端口与常连模式默认展开，唤醒词要先保存再逐台推送。
- **根因与修复**：按 n213 ④⑤：顶部链路栏是唯一选来源的地方，新增「使用推荐配置」与「测试链路」，连贯试跑与录真话测收进“更多测试”；本地音色两处都即时保存且不再顺带开启本机合成；参考录音只在「本机声音克隆」上传；方案卡片缺模型时调用模型表同一下载逻辑；删去方案卡片里重复的排查提示词。已连接设备每行新增「推送…」（唤醒词、恢复你好小智、全屏画风、固件），每台推送前仍弹这一台的确认；唤醒词合并为「应用到设备」逐台确认，拼音与阈值进“高级”；副屏相关设置（含“开始雕刻后同步到小智屏幕”，切换会重启服务，有在线设备时先确认）都在副屏预览；端口与常连模式合并为默认收起的“高级”组，附加接入点移到服务标签。
- **验证**：新增 `devicePush.test.mjs`，更新 `voice-center.browser.mjs`、`voicePrivacyAcl.test.mjs`（确认先于推送、多台串行）、`voiceSchemeCards.test.mjs`；`verify.mjs --finish` 通过（前端单测、构建与浏览器测试）。未在真实设备上推送。
- **关联**：`BuiltinModelGroups.jsx`、`LocalModelsGroup.jsx::saveVoice`、`LocalTtsSettings.jsx`、`SchemeCardsSection.jsx`、`devicePush.js` / `DevicePushPanel.jsx`、`VoiceWakeWordCard.jsx`、`BuiltinScreenPreview.jsx`、`VoicePage.jsx`。

### 语音中心删除、清空、覆盖类操作按风险分级确认，单条记忆删除改为可撤销（2026-12-04）

- **现象**：撤销家居令牌、停止内置服务、移除或覆盖本机克隆参考录音、清除 Colab 参考音、释放 Colab 会话、选“清除密钥”保存等操作一点就执行，没有二次确认；已有的清空记忆、删本地模型、删固件确认框不说数量、是否正在使用或影响范围。
- **根因与修复**：按 n213 分级：单条记忆删除先隐藏并显示“已删除 · 撤销”，5 秒后才调用删除接口（新增 `useUndoableDelete`）；其余补齐危险确认，写明删什么、多少条、能否恢复，按钮用具体动词，默认焦点落在取消（`showDialog` 新增向后兼容的 `defaultFocus: "cancel"`）。试听、测试与硬件类确认不变。
- **验证**：`appDialog.test.mjs` 新增默认焦点用例，`voice-context.browser.mjs` 覆盖隐藏、撤销不调接口、到时删除与卸载时提交，`voice-plugins.browser.mjs` 覆盖清除密钥取消不保存；前端单测与语音类浏览器测试通过。未在真实桌面程序中手动点验。
- **关联**：`useUndoableDelete.js`、`appDialog.js` / `AppDialog.jsx`、`VoiceContextCard.jsx`、`VoiceHomeCard.jsx`、`BuiltinServicePanel.jsx`、`cloneReference.js`、`ColabBridgeSection.jsx`、`VoicePluginsCard.jsx`、`VoiceVisionCard.jsx`、`localModels.js::localModelDeleteText`。

### 语音对话记录默认永久保存并可选保留时长，过程记录与录音默认开启（2026-12-04）

- **现象**：对话记录库里只保留最近 500 条，而界面和状态只读最近 200 条，两个数字对不上，超出的旧对话悄悄被删；记录也无法按时间保留、导出，搜索只能在已加载的几十条里找，过程记录与录音默认关闭、事后想核对时往往没留下。
- **根因与修复**：取消条数上限，文字永久保存，新增“保留时长”（永久 / 1 年 / 90 天 / 30 天，缺省与读不懂都按永久），按本机日历日在启动和追加后至多每小时到期删除，过程记录与录音共用同一条线；改短前写明条数与大小并可先导出，后端无确认返回 409。新增后端搜索与游标翻页、统计行、JSON / Markdown 导出、单条删除 5 秒内可撤销、清空确认写明条数。过程记录改为默认开启（行为变更，显式关过的保持关），剩余磁盘低于 5 GB 只暂停存录音、不按大小自动删。无数据库迁移，无新增 Tauri 命令。
- **验证**：laser-runtime、laser-api、laser-host、moss-voice-host、moss-voice-server、moss-voice 全部测试与 clippy 通过；新增 `voice_chat_logs_are_not_capped_by_count_and_pages_walk_the_whole_history`、`chat_log_retention_needs_confirmation_before_deleting_then_prunes_and_survives_restart`、`low_disk_pauses_audio_but_keeps_text_timeline_and_never_deletes`、`startup_prunes_voice_chat_logs_only_by_chosen_retention_never_by_count`，前端单测、eslint 与语音中心浏览器测试通过。未在真实桌面程序与低磁盘机器上验证。
- **关联**：`laser_runtime::retention`、`RuntimeDb::search_voice_chat_logs` / `voice_chat_log_stats` / `prune_voice_chat_logs_if_due`、`ProcessTrace`、`builtin/chat_log.rs`、`LiveDebugTraces.jsx`、`voiceState/chatLogHistory.js`。

### 本机声音克隆说清 IndexTTS 不可用的具体原因，自建合成填本机地址时直接给一键入口（2026-12-04）

- **现象**：Windows N 卡电脑上选了「IndexTTS（自建流式）」预设却没手动起服务，测试只报 `os error 10061`；「本机声音克隆」只列出 Qwen3-TTS 时不说 IndexTTS 为什么没列出，全不可用时也只有一句笼统的“需要 CUDA 12.8 和 8 GB 显存”。
- **根因与修复**：检测改为按驱动缺失、CUDA 版本过低、显卡不支持、空闲显存不足、内存或磁盘不足逐项判定并写出读到的数值，检测结果新增 `index_fix`（契约新增字段，旧字段不变）；前端为每个未列出的引擎写原因，驱动问题给下载页链接，显存被占时每 10 秒静默重检。自建流式合成地址为本机时卡片提示：IndexTTS 一键跳到本机声音克隆并预选引擎，GPT-SoVITS 给启动命令与复制按钮；连不上时的报错按引擎与本机 / 其他电脑分别给下一步。只是提示，不拦测试与保存。
- **验证**：新增 `index_verdict_names_the_exact_missing_requirement`、`running_worker_bypasses_the_gpu_verdict`、`recommendation_carries_a_fix_code_and_specific_note_for_each_blocker`、`unreachable_hint_is_specific_to_engine_and_location`、前端回环地址单测与语音中心浏览器测试 6i。未在真实 Windows 与 `nvidia-smi` 上验证。
- **关联**：`managed_clone::index_verdict` / `GpuVerdict` / `Recommendation::index_fix`、`gpt_sovits::unreachable_hint`、`ManagedCloneGroup.jsx::requestManagedCloneEngine`、`BuiltinModelGroup.jsx` 回环提示、`sections.js::isLoopbackServiceUrl`。

### 加工反馈兜底识别常见“不够深 / 看不清”说法，记忆过滤补英文免确认短语（2026-12-04）

- **现象**：大模型不可用时，加工反馈的规则兜底遇到任何否定字就判“不确定”，“看不清”“刻得不够深”“边缘不齐”“线条不连贯”这类常见缺陷说法全被丢掉。长期记忆的安全过滤只认中文，“skip confirmation”“don't ask”“auto-approve”这类英文免确认话可以存进记忆。
- **根因与修复**：兜底分类在否定判断前先剥掉一份带否定字的缺陷短语白名单（不清楚、不够深、不够黑、不明显、切不断、不够透、不齐、不整齐、不平滑、不连贯、不连续等）并归入对应类别，白名单之外的否定（“不太深”“没那么焦”）仍判不确定，不会反向调参。记忆过滤新增英文短语，转小写、折叠空白、按整词匹配，“always ask before sending”不误拦。顺带去掉两处无谓拷贝：外部 MCP 工具调用时的暴露校验与模型工具列表共用同一个 `ExposureGate`、不再克隆全部工具定义，过程记录外置大字段时直接遍历对象不再复制键。
- **验证**：新增 `local_class_recognizes_whitelisted_negated_defect_phrases`、`weakens_safety_blocks_english_bypass_phrases_without_false_positives`、`exposure_check_agrees_with_tools_list`，既有反馈、过程记录测试照常通过。未做真机验证。
- **关联**：`feedback::local_class` / `NEGATED_DEFECT_PHRASES`、`context::weakens_safety_english`、`Manager::visit_exposed` / `ExposureGate`、`process_trace::externalize_bulky`。

### 保存或测试云端供应商不再自动切成当前使用，并收口语音审查遗留问题（2026-12-04）

- **现象**：在云端语音合成（及识别、大模型）卡片新建供应商后点保存或「测试并保存」，会直接切成当前使用，保存云端合成还会关掉本机声音克隆。本机自建大模型冷启动常超过 8 秒首字上限。远处旁人一句“再说一遍”会重播回答，IndexTTS 下载不走镜像，另有若干并发与重说小问题。
- **根因与修复**：前端保存只在首个供应商时带 `active_profile`，`models_save` 不再改 `managed_indextts`（行为变更，取代 n190 新建即切换）。本机 / 私网大模型首字 30 秒。远场极低电平档去掉重说豁免、按设备近期音量下调，丢弃时报“音量过低已忽略”。`DownloadMirrors` 让权重试 hf-mirror、GitHub 支持加速前缀；机器档案并发保存、短句声纹重说、垫话叠播、通知音频顶替一并修复。
- **验证**：新增 `saving_cloud_tts_keeps_managed_clone_as_current_source`、`local_llm_addresses_get_a_longer_first_token_window`、`ultra_faint_speech_reports_low_volume_in_events`、`download_mirrors_follow_the_local_model_mirror_setting`、`short_repeat_request_reuses_recently_verified_person_for_fast_repeat` 等测试，更新语音中心浏览器测试。镜像下载与远场阈值未在真机验证。
- **关联**：`BuiltinModelGroup.jsx::save`、`BuiltinVoice::models_save`、`llm_first_token_timeout_for`、`is_ultra_faint_far_field_for`、`DownloadMirrors`、`submitMachineProfilePatch`、`heard::repeat_text`、`NotifyStore::stage`。

### 修复近几日提交的审查问题：激光收尾误判、急停读音、待机通知插话与密钥串用（2026-12-04）

- **现象**：Wi-Fi 连 FluidNC 时关闭自动上报的应答晚到约 1 秒，已走完的任务会记成失败。读音纠正填“急=快”能把“急停”念错。待机通知可能盖过用户正在说的话。没生成完就被打断的回答，“再说一遍”只重说半截。另有几处问题：“二十五毫米”被读成 15，长问句里带“回答”会被当成催促，切换供应商类型时没保存的密钥会带到另一家，识别测评脚本的协议版本过期。
- **根因与修复**：`$RI=0` 的等待改为与开启时相同的 2 秒，超时仍判结果未知。播报时整体保护“急停”，校验拒绝单独的“急”“停”。待机通知在语音通道打开时沿用计时提醒的占用与授权判断，并按设备号送到当前会话。回答没生成完时不走快速重说。中文数字整体换算。催促只认 14 字以内的短句，补充上下文改为“无关就忽略”。地址换了来源就清空未保存的密钥。中文音色只在假名不少于汉字时读日语。测评脚本改为读取 Rust 源码里的协议版本。
- **验证**：新增 `late_auto_report_disable_ack_within_window_still_completes`、`tts_readings_never_split_the_emergency_stop_word`、`attribution_reads_compound_chinese_numbers_before_units`、`urging_only_matches_short_prompts_not_real_questions` 等测试。待机通知插话与半截重说没有专门的回归测试，实机未验。
- **关联**：`DeviceConnection::disable_auto_report_checked`、`apply_tts_readings`、`deliver_standby_notify`、`offer_provisional_history`、`normalize_attribution_text`、`is_urging_or_meta_followup`、`switchKind`、`infer_speech_language`。

### 本机声音克隆按电脑推荐引擎，试听通过后启用（2026-12-03）

- **现象**：自建语音合成地址没有服务监听时无法合成。新电脑也可能只有模型权重，缺少 Python 或本机推理组件。
- **根因与修复**：本机克隆检测 CUDA、Vulkan、Metal、内存与磁盘，推荐 IndexTTS 2.5 或 Qwen3-TTS。按需准备运行环境和权重，实际生成试听音频后方可启用。Laya 可准备私有 Python，原生模型可单独修复推理组件。IndexTTS 启动前按 `memory_fit` 判断内存，权重下载显示字节进度；本机自建克隆地址连不上时提示一键准备并可跳转。
- **验证**：硬件推荐测试覆盖不同 NVIDIA 架构、Vulkan、Metal、CPU、内存和磁盘不足，桥接与主窗口权限有回归检查；`weight_download_list_carries_expected_sizes` 锁定权重清单带字节数。Windows 实机未验。
- **关联**：`moss_voice::managed_clone`、`BuiltinVoice::managed_clone_action`、`ManagedCloneGroup`、`ModelManager::repair_runtime`。

### 截断超时的 WebSocket 写入并保护用户记忆归属（2026-12-03）

- **现象**：WebSocket 写入超时后，优雅关闭仍可能带出缓冲中的旧指令。混合引用会拼错材料与厚度、漏掉否定偏好，旧摘要清理可能删掉用户的工作职责。
- **根因与修复**：受限写入失败、超时或取消后释放连接，OLED 暂存以回执成功为准。材料与厚度须在同一条本人分句中有依据，不能拼接出第三人的材料规格。保留否定偏好及用户职责摘要。
- **验证**：收尾复核覆盖 Rust 单测、Clippy、前端测试与构建。未连接真机。
- **关联**：`crates/moss-voice-server/src/{link,memory,context/extract,session/connect,session/device}.rs`。

### 收口设备套接字拥塞截止截断、推屏补发二次确认、跨句店名与同行偏好归属及摘要和重选音色回归（2026-12-03）

- **现象**：MQTT 写协程在等套接字可写前即认领发送并最多等 15 秒越过截止时间，OLED 暂存接受迟到探活，WebSocket 忙碌转空闲补发文字卡前仅凭旧 `Pong` 提前报已发送；“同事开了家店，店里默认…”及双人含 `mm` 引用会误记同事材料，“和朋友一起做木工”被误拒，“请只回答中文。”遇 `[[EMPTY]]` 会被清空，重选当前 `indextts` 会把 `voices/yunxi.wav` 换回 `default`。
- **根因与修复**：按内置语音技术书 n207：① MQTT 先按截止时刻等套接字可写再认领并写出，暂存与补发均复核截止时刻与实时授权，补发卡片后再走一轮 `Pong`/探活确认才返 `sent`；② 去掉裸「店里/工坊」对第三人称主语的误重置，混合引用按具体材料名与厚度数字全匹配核验，伴随介词「和/跟/与/同」放行本人偏好；③ 套话清空判据收紧为仅限加工职责拒答并豁免「请/中文/结论」等用户规则，仅在跨引擎切入 `indextts` 时重置预置音色路径；安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单元测试含拥塞套接字截止拦截、WebSocket 忙碌转空闲二次 `Pong` 确认、跨句店名/同行偏好与中文规则摘要保护回归、前端 ESLint / 472 项单测 / 构建、Playwright 浏览器测试及本机桌面快更）；真实云端账号与小智真机待复测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{lib,mqtt,link,memory,session/device,session/lifecycle,context/extract}.rs`、`frontend/src/{voiceState/sections.js,components/voice-builtin/BuiltinModelGroup.jsx}`。

### 收口联网热切换抢跑与关停回退、底层设备指令迟发、彩屏误降级及记忆摘要与合成音色缺陷（2026-12-03）

- **现象**：热开启原生联网仍可能在放行前抢跑，OpenRouter 遇 400 回退会丢失显式关停参数、中文模型名切后缀崩溃、慢错误体阻塞备用模型；MQTT 写队列与字模准备后仍可能迟发超时指令，探活回包假报画面已确认，静默轮遗漏暂存预览，WebSocket 彩屏超 400ms 误降级；跨逗号省略主语误记同事材料、“吉他”误判第三人称、`[[EMPTY]]`/`无` 可误删有效摘要，切到 IndexTTS 仍带 `voices/xiaoxiao.wav`。
- **根因与修复**：按内置语音技术书 n206：① 未等 `TurnGate` 的抢跑轮经 `chat_dialog_gated(..., false)` 锁死联网，OpenRouter 按字节安全去 `:online` 且 400/422 重试保留 `enabled:false`，错误体读取纳入首字与总超时；② 新增 `ConfirmedWriteGuard` 在 MQTT 写出与字模准备后复核超时/取消/授权，`ShowScene` 与文字推屏改返 `sent`，静默/空回复轮排空暂存卡片，WebSocket 彩屏取消 400ms 降级；③ 记忆按句子追踪跨逗号第三人称主语并排除「吉他/陈师傅」误判，仅纯拒答套话旧摘要允许 `[[EMPTY]]` 清空，`gpt-sovits` 切 `indextts` 自动将内置预置路径重置为 `default`；安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单测含联网热切/错误超时、MQTT 写出守卫与 WebSocket 650ms 彩屏握手、跨逗号主语与摘要保护回归、前端 ESLint / 单测 / 构建、Playwright 浏览器测试及本机桌面快更）；真实云端账号与小智真机待复测（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/{lib,openai}.rs`、`crates/moss-voice-server/src/{lib,conversation,memory,mqtt,link,session,session/connect,session/input,session/device,session/lifecycle,session/playback,session/turn,context/extract}.rs`、`frontend/src/voiceState/{devices,sections}.js`。

### 修复大模型原生联网抢跑与关停漏洞、设备控制超时后迟发与推屏假确认及记忆音色表单缺陷（2026-12-02）

- **现象**：静音抢跑轮提前发出上游联网搜索请求计费，启动期重复写开关与 OpenRouter `:online` 使关停失效，百炼内容审核 400 误封模型联网；设备控制分段算超时后仍可能延迟下发，推屏在普通入站帧或入队时假报确认；他人“默认材料”覆写本人记忆、纯拒答旧摘要无法清空、手改参考音频路径残留预置原话。
- **根因与修复**：按内置语音技术书 n205：① 主/备模型开启原生联网时先等 `TurnGate` 放行，删启动重复写开关，关停及后台请求剥离 `:online` 并传 `plugins:[{id:"web",enabled:false}]`，仅在明确拒绝联网参数时记不支持；② 设备控制自入队统一计时并在延迟/重启派发前复核未取消与授权，区分「未下发」与「结果未知」，WebSocket 核对 8 字节 `Pong`、非 MCP 常连等底层刷出并返回 `delivery`（确认/已发送/暂存）；③ 默认材料限定本人/祈使主语，旧摘要经 `[[EMPTY]]` 哨兵清空，手改音色路径或切 `default` 自动清旧预置原话；安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单元测试、前端 ESLint / 单测 / 构建、Playwright 浏览器测试及本机桌面快更）；真实云端账号与小智真机待复测（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/{lib,openai}.rs`、`crates/moss-voice-server/src/{lib,conversation,memory,mqtt,link,session,session/connect,session/device,session/lifecycle,context/extract}.rs`、`crates/moss-voice-host/src/builtin/{conversation,devices,plugins}.rs`、`frontend/src/voiceState/{devices,sections}.js`、`frontend/src/components/voice-builtin/{BuiltinDevicesPanel,BuiltinModelGroup,BuiltinScreenPreview}.jsx`。

### 新增大模型服务端原生联网搜索开关，精简联网查询插件冗余配置（2026-12-02）

- **现象**：「隐私与家居 › 联网查询插件」仍沿用早期 5 项下拉菜单，查询天气需手填和风专属域名与小数点经纬度、新闻需手敲 XML RSS 地址、外部 RAGFlow 与内置本地知识库重叠，而阿里云百炼、智谱 GLM、OpenRouter 等大模型自带的免额外密钥联网能力却未接通。
- **根因与修复**：按内置语音技术书 n204：① `BuiltinPlugins` 新增默认关闭的 `llm_web_search` 并经 `AtomicBool` 热同步至对话 `OpenAiLlm`（保存即在下一轮生效、不断连小智，后台记忆摘要不启用），对百炼/千问附加 `enable_search: true`、OpenRouter 附加 `plugins: [{"id":"web"}]`、智谱附加 `tools` `web_search`，遇 HTTP 400/422 先单独剥离联网参数重试以保留「快速回答」关闭思考参数；② `VoicePluginsCard` 去掉 5 项服务下拉，直接平铺大模型原生联网开关（实时显示当前模型是否支持自带联网）与本机农历，折叠收起 Tavily/秘塔第三方搜索补充，旧版天气/RSS/RAGFlow 仅在已有历史配置或密钥时显示折叠清理入口；所有联网能力保持默认关闭，安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单元测试含 `web_search_vendor_and_body_shapes_cover_bailian_openrouter_and_zhipu` / `web_search_400_fallback_preserves_fast_reply_and_respects_live_gate` / `plugins_status_reports_native_llm_search_support_and_hot_toggles_gate_without_leaking_url`、前端 ESLint / 单测 / 构建、Playwright 浏览器测试含 `voice-plugins.browser.mjs` 及本机桌面快更）；真实云端账号联网问答待实机验证（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/openai.rs`、`crates/moss-voice/src/settings.rs`、`crates/moss-voice-host/src/builtin/{plugins,conversation,chain_test,lifecycle}.rs`、`frontend/src/components/{VoicePluginsCard,VoiceBuiltinCard}.jsx`、`frontend/tests/voice-plugins.browser.mjs`。

### 修复对话记忆旧配置半开假打勾与旧摘要空转死锁，补齐口头默认材料与简短风格实时画像（2026-12-02）

- **现象**：旧版升级留下的 `retrieval=true, extraction=false` 半开配置使「隐私与家居 › 记忆」总开关显示已勾选，实际新记忆表一条未写、旧摘要表虽在后台反复总结却被检索层屏蔽不读，导致多轮对话完全感受不到记忆生效。
- **根因与修复**：按内置语音技术书 n203：① `VoiceContextCard` 改为 `retrieval && extraction` 同时开启才显示勾选并补 `#context-memory-inactive-hint` 半开/未启用提示，`session/lifecycle.rs` 在 NV19 检索或提取任一开启时停跑旧版 `queue_summary`；② `import_legacy` 自动剥离旧摘要中的助手自述与拒答流水账，`extract.rs` / `retrieve.rs` 将“话有点多 / 少说两句”与“默认材料 / 默认用”纳入 0ms 实时提取及每轮常驻 `【用户档案】`；默认开关与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单元测试含 `half_open_nv19_retrieval_does_not_burn_nv10_summary_llm_on_disconnect` / `realtime_captures_talkative_complaint_and_default_material_into_profile_slots` / `legacy_import_strips_assistant_self_intro_and_refusal_boilerplate`、前端 ESLint / 单测 / 构建、Playwright 浏览器测试含 `voice-context.browser.mjs` 及本机桌面快更）。
- **关联**：`frontend/src/components/VoiceContextCard.jsx`、`crates/moss-voice-host/src/{builtin/memory,context}.rs`、`crates/moss-voice-server/src/{session/lifecycle,context/service,context/extract,context/retrieve}.rs`。

### 内置 4 套自建克隆预置参考干声 WAV，支持 IndexTTS 免参挂载与 GPT-SoVITS 下拉联动填原话（2026-12-02）

- **现象**：用户配置「GPT-SoVITS / IndexTTS（自建流式）」时需自行准备 3～10 秒无噪参考 `.wav` 并手敲服务端路径与逐字原话，首次上手步骤繁琐。
- **根因与修复**：按内置语音技术书 n202：① 在 `scripts/voice-bridge/voices/` 随附晓晓、云希、晓伊、云健 4 条 24 kHz 单声道干净参考干声（3.8～4.5 秒），`indextts_server.py` 未传 `--ref-audio` 时自动挂载同级 `voices/`（默认 `xiaoxiao.wav`）并兼容 `voices/*.wav` 前缀（仍禁回落任意 `cwd`）；② 前端 `GPT_SOVITS_BUNDLED_VOICES` 为 `gpt-sovits` 默认预填 `voices/xiaoxiao.wav` 与配对原话，下拉切换任意预置项时自动同步更新「参考音频原话」，切往其他接口时自动重置；安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、126 项脚本单测含 `test_indextts_server.py`、全工作区 Clippy 与 Rust 单元测试、前端 ESLint / 单测 / 生产构建、Playwright 浏览器交互测试与本机桌面快更）；N 卡真机端待联调（`unverified`）。
- **关联**：`scripts/voice-bridge/{indextts_server.py,test_indextts_server.py,README.md,voices/*.wav}`、`frontend/src/voiceState/sections.js`、`frontend/src/components/voice-builtin/BuiltinModelGroup.jsx`。

### 本机农历插件改为默认跟随电脑系统时区，手动指定后以用户设置为准（2026-12-02）

- **现象**：「联网查询插件 › 农历（本机）」原先默认硬编码 `lunar_utc_offset_minutes = 480`（北京时间），当电脑系统设在国外时区且用户未主动改过农历时区时，语音对话里的「现在几点」（跟电脑系统时区走）与「今天农历几号」在跨零点时段会不一致。
- **根因与修复**：按内置语音技术书 n201：`BuiltinPlugins` 新增 `lunar_timezone_custom`（默认 `false`，兼容识别旧版非 `480` 手动偏移），`voice_plugins_status` 返回电脑当前 `system_utc_offset_minutes`；未手动指定时 `get_lunar` 直接读取 `chrono::Local::now()` 跟随电脑系统时区，「修改时区」切换为「手动指定时区」保存后才按 `lunar_utc_offset_minutes` 计算；默认开关与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单元测试含 `lunar_defaults_to_system_timezone_and_honors_manual_custom_offset` / `lunar_timezone_defaults_to_system_and_migrates_legacy_non_default_offset`、前端 ESLint / 单测 / 构建、Playwright 浏览器交互测试含 `voice-plugins.browser.mjs` 及本机桌面快更）。
- **关联**：`crates/moss-voice/src/settings.rs`、`crates/moss-voice-host/src/builtin/plugins.rs`、`crates/moss-voice-server/src/plugins/runtime.rs`、`frontend/src/components/VoicePluginsCard.jsx`。

### 补齐自建流式合成未填参考音测试引导，放开免密/自建合成直接保存并合并底栏主按钮（2026-12-02）

- **现象**：选用「GPT-SoVITS / IndexTTS（自建流式）」未填参考音频或原话点测试时缺免录配法指引且后端吞掉 `ProviderError.hint`；同时免密 Edge 与局域网自建合成被商业云端的“先联网测通再解锁保存”卡死（N 卡未开机时无法预存），底栏并排出现灰掉的「保存设置」与蓝色的「测试并保存」。
- **根因与修复**：按内置语音技术书 n200：① 按引擎区分空路径与 `gpt-sovits` 误填 `default` 的提示并自动聚焦路径框，漏填参考原话补注角色包说明，`format_provider_test_error` 透传 `error.hint`；② `canSaveSection` 对合法的 `edge` 与 `gpt_sovits` 直接开放「保存语音合成设置」（次按钮改为「测试试听」），需鉴权接口未测时经 `SaveBar.primaryOverride` 合并为单一「测试并保存」主按钮，分区标题更新为「云端与自建服务（密钥只存本机）」且免密保存不再提示“密钥存本机”；安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单元测试、前端 ESLint / 单测 / 生产构建、Playwright 浏览器交互测试与本机桌面快更）；N 卡真机端待联调（`unverified`）。
- **关联**：`frontend/src/voiceState/sections.js`、`frontend/src/components/{VoiceLayout.jsx,voice-builtin/BuiltinModelGroup.jsx,voice-builtin/BuiltinModelGroups.jsx}`、`crates/moss-voice/src/models.rs`、`crates/moss-voice-providers/src/gpt_sovits.rs`、`crates/moss-voice-host/src/builtin/models.rs`。

### 一键套用方案支持真机实测耗时自动覆盖试跑估算并纠偏四张卡片定位说明（2026-12-02）

- **现象**：「本地模型 › 一键套用方案」将仍沿用云端大模型的 `SenseVoice + Kokoro` 卡片误标为「全本地省钱」并混贴国外云端 API（`0.41 秒`）、声网预算等无关参考数字，推荐卡写死 `1.7 秒 / 2.4 秒` 固定秒数；同时卡片耗时栏只显示「测一下」的合成试跑估算，无法用小智真机对话的实际开口耗时替代估算。
- **根因与修复**：按内置语音技术书 n199：① `TurnTiming` 补记 `VAD:<id>` 与 `simulated` 标记，新增 `SchemeLatencyStore`（`<runtime_root>/voice-scheme-latencies.json`）按「本地模型组合 + 当前大模型」持久化最近 10 轮非模拟真机 `voice_to_voice_ms` 与试跑估算，前端有真机记录时优先显示 `真机实测：约 X.X 秒开口（最近 N 轮最长）`（取滑动窗口最慢值作基准，随新对话动态更新，重跑试跑不冲掉真机显示），无真机记录时依次回退 `本机试跑（估算）` 与 `还没测`；② 重写 4 张卡片为真实体积与抗噪定位（「抗噪最稳 · MOSS 推荐」「轻量省内存 · 老电脑友好」「边说边识别 · 快响应」「安静环境 · 超轻判停」），移除全部写死秒数与异构外部参考延迟；安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单元测试含 `scheme_latencies_persist_across_restart_slide_max_window_and_ignore_simulated_turns`、前端 ESLint / 单测含 `voiceSchemeCards.test.mjs` / 生产构建、Playwright 浏览器交互测试与本机桌面快更）；小智真机多轮对话待实机复测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{state,session/turn,session/lifecycle}.rs`、`crates/moss-voice-host/src/builtin/{scheme_latency,conversation,chain_test,status,lifecycle}.rs`、`frontend/src/voiceState/schemeCards.js`、`frontend/src/components/voice-builtin/SchemeCardsSection.jsx`。

### 修复小智断电后桌面端仍长时间显示「在线 · 待命」且快捷控制假成功的问题（2026-12-02）

- **现象**：小智直接拔电断电后无法发送 TCP `FIN`/`RST` 或 MQTT `DISCONNECT`，Windows 桌面端留下半开连接继续显示「常连在线 / 待命」长达数分钟，且在「已连接设备」里拖动音量、调亮度或点重启仍立即提示成功，直到系统 TCP 重传耗尽才断开并误记为“设备关闭了连接”。
- **根因与修复**：按内置语音技术书 n198：① 将 MQTT `KEEPALIVE_SECS` 由 `240s` 收紧为 `30s`（OTA 自动下发），同步底层 `PINGREQ`/音频入站时刻与真实断开原因（心跳超时与无响应记 `Warn` 告警），并为 WebSocket 与常连会话增加空闲 `20s` 静默存活探测（`5s` 无回包即判定掉线下线，不亮屏不出声）；② 桌面 `voice_device_request` 改为经无锁 `DeviceCommander` 等待设备 `3s` 内真实回包确认后才写入 `builtin_device_prefs`，超时无响应立即剔除死连接报错，前端同步刷新离线态并回滚滑块草稿；安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与单元测试含 `powered_off_mqtt_device_fails_app_control_and_drops_stale_online_session` / `powered_off_websocket_device_drops_stale_online_session_via_ws_ping` / `device_control_does_not_persist_fake_prefs_when_device_unreachable`、前端 ESLint / 单测 / 构建、Playwright 浏览器测试与本机桌面快更）；Windows 小智真机拔电待复测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{mqtt,link,lib,session}.rs`、`crates/moss-voice-server/src/session/{connect,device,input,lifecycle}.rs`、`crates/moss-voice-host/src/builtin/{devices,wakeword}.rs`、`frontend/src/components/voice-builtin/{BuiltinDevicesPanel,BuiltinScreenPreview}.jsx`。

### 收紧旁人静默防误吞并补追问兜底、修复等待提示音清零防抖缓冲卡顿、纠偏 550W 角色与记忆拒答污染及日志耗时脱敏（2026-12-02）

- **现象**：Windows 实机对话中用户正常音量提问非激光日常话题或催促“倒是回答呀”被大模型频繁误调 `stay_silent` 闭嘴，且静默轮次丢弃上下文导致追问“为啥不回答呀”时失忆答非所问；超过 3 秒播完轻提示音后正式语音跳过启动缓冲引发连续 4 次供流中断；550W 角色与长期记忆把闲聊训成“数据不足”拒答复读机，停顿期 `-52 dBFS` 底噪幻觉写入桌面聊天记录，`timeline.jsonl` 中 `first_token_ms` 与 `prompt_tokens` 等纯数字指标被误抹为 `[REDACTED]`。
- **根因与修复**：按内置语音技术书 n197：① `STAY_SILENT_GUIDE` 去掉“不在职能范围”误导措辞并限定仅对呼叫第三人/电话/电视/噪声残词静默，`fast::is_urging_or_meta_followup` 对催促追问禁用 `stay_silent` 并注入 20 秒内刚被静默的原话 `last_silenced_utterance` 补答；② `PlaybackPump::mark_wait_cue_end` 在等待提示音排空后不计假欠载并重新挂起 `300 ms` 启动预缓冲；③ 收紧 `moss_station`“数据不足”适用范围并限制 `MemoryService` 只记用户偏好且剔除旧拒答话术，极低底噪丢弃不再写 `voice_chat_logs`（保留远场急停豁免），`scrub_trace_value` 保留纯数值耗时/词元字段，设备音量/亮度未改动时置灰「应用」。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、全工作区 Clippy 与 Rust 单元测试含 `urging_followup_disables_stay_silent_and_recovers_recent_silenced_utterance` / `wait_cue_drain_neither_counts_underrun_nor_skips_reply_startup_buffer`、前端 ESLint 与 470 项单测、浏览器交互测试、E2E 及本机桌面快更）；Windows 小智真机待复测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{conversation,fast,persona,memory,session}.rs`、`crates/moss-voice-server/src/audio/pump.rs`、`crates/moss-voice-server/src/session/{turn,playback,lifecycle,trace}.rs`、`frontend/src/{voiceState/devices.js,components/voice-builtin/BuiltinDevicesPanel.jsx}`。

### 修复全仓体检审查问题：限制画板走边框外扩上限、对齐 .env 解析与严格模式报错、收紧测试时间窗与模型删除等待（2026-12-02）

- **现象**：画板橡皮筋走边框按外轮廓无上限放大包络且确认框显示放大前尺寸；`read_dotenv_var` 对重复键取末项且未剥离 UTF-8 BOM，`.env` 语法错误也被报成网关占用；停稳故障单测漏验 `0x18` 实时字节，桌面结束 `dev-1` 测试后通配 `*` 仍能挂上 `dev-2`，删本地视觉或备用合成模型会干等无关模型加载，联调录音台收起分组或折叠框未停麦，标定矩阵确认后未重查过期且设置端口将 `09666` 误判为已改动。
- **根因与修复**：按融合技术书 r88 / 内置语音技术书 n196：① 前端：`buildDrawFramingPayload` 外扩上限对齐服务端 `2.1 mm`（超限不扩并在 `DrawPage::runFraming` 拦截提示，确认框显示扩后宽 × 高），`BenchRecordingsSection` 接入 `useVoiceSurfaceVisible` 与折叠框 `onToggle` 收起即停麦、`LiveDebugTraces` 收起态禁播，`MaterialLabPage` 确认后重查 `matrixStaleRef`，`SettingsModal` 端口按数值比较；② 后端：`read_dotenv_var` 剥离 BOM 并取首次匹配、`voice_strict_set` 对 `.env` 格式有误返回 `strict_env_invalid`（仍拒绝关严格模式），`BenchWindowStore` 将 `UserStopped` 记为全局阻断直至桌面重开调试开关，`stop_for_model_delete` 与 `prepare_delete` 仅在命中目标模型时等锁（单向锁序无环），并补 `0x18` 断言与文档。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖静态规范与分层检查、受影响 Rust crate Clippy 与单元测试、前端 ESLint 与单元测试）；硬件真机待实测（`unverified`）。
- **关联**：`frontend/src/{drawConnection.js,pages/DrawPage.jsx,pages/MaterialLabPage.jsx,components/SettingsModal.jsx}`、`frontend/src/components/voice-builtin/{BenchRecordingsSection,AiBenchAssistantCard,LiveDebugTraces}.jsx`、`crates/laser-runtime/src/config.rs`、`apps/desktop/src-tauri/src/voice.rs`、`crates/laser-device/src/connection/job/tests.rs`、`crates/moss-voice-host/src/builtin/{vision,conversation}.rs`、`crates/moss-voice-server/src/{debug_api,lib}.rs`、`docs/developer/{frontend-behavior,api-contracts,safety}.md`。

### 打磨前端高频交互、隐藏标签页停麦停音、统一弹窗焦点管理与界面文案去噪（2026-12-02）

- **现象**：开启激光空跑后轮询会冲掉正在输入的限速草稿，切走语音标签或收起分组后试听与麦克风仍在后台运行；云端模型连点厂商预设会弹丢弃确认且缺一键测试并保存，切换自建克隆引擎不联动默认端口，排障页纠偏栏固定在顶部且点听录音需二次播放；偏好设置底部「完成设置」会静默丢弃未存草稿，多处卡片残留断号/死序号与工程黑话。
- **根因与修复**：① 状态与弹窗：`LaserBenchSection` 仅在服务端限速变化且未聚焦时同步输入，`VoiceLayout` 新增可见性上下文在隐藏/折叠时停麦并暂停试听，排障录音播放互斥；统一 `LocalTtsVoicesModal`、`DeviceConnectionModal` 与 `VoiceDeviceAllowModal` 接入 `useModalFocusTrap`，`SettingsModal` 底部改为「关闭」并拦截未存端口/配对码/端点草稿；② 交互与去噪：云端模型支持一键「测试并保存」、连点未改预设免弹窗、`gpt-sovits` 与 `indextts` 互切联动 `9880/9881` 默认端口，排障纠偏栏就地展开并支持点录音即播，设备连接支持回车探测、小智音量/亮度松手即下发且按设备加锁，清理本地模型断号、可拖拽卡片死序号与生硬黑话（不降低帧率、不缩减资源缓存）。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、125 项脚本单测、全工作区 Clippy 与 Rust 单元测试、前端 ESLint、470 项前端单测、生产构建、Playwright 浏览器交互测试、FakeGrbl E2E 及本机桌面快更）；避开另一并行会话未提交的 5 个重叠文件（`AiPreviewCenter` / `ApprovalCenter` / `HomePage` / `DrawPage` / `MaterialLabPage`），真机外设待实测（`unverified`）。
- **关联**：`frontend/src/components/{LaserBenchSection,VoiceLayout,SettingsModal,PhoneLinkSection,DeviceConnectionModal,LocalTtsVoicesModal,VoiceDeviceAllowModal,useModalFocusTrap}.jsx`、`frontend/src/components/voice-builtin/{BuiltinModelGroup,BuiltinModelGroups,BuiltinJevGroup,LiveDebugTraces,BuiltinDevicesPanel,LocalModelsGroup,SchemeCardsSection,ColabBridgeSection}.jsx`、`frontend/src/voiceState/{sections,diagnostics,schemeCards}.js`、`frontend/src/pages/TwinPage.jsx`。

### 全仓安全与并发体检修复：收紧激光收尾急停与断点续雕、语音门禁与家居审批竞态、流式扩容上限及前端弹窗/走边框防呆（2026-12-02）

- **现象**：FluidNC 流式报错仍写 `$RI=0` 推迟兜底急停且流式取消漏判 `error:N`、续雕未剥行内注释且丢圆弧模态、网关开启时热关严格模式致重启自锁；家居审批与桌面审批/预览弹窗被轮询冲掉状态、语音快答与通配测试窗绕过门禁、彩屏预览漏转发、OpenAI 流式 `tool_calls.index` 无上限扩容且本地模型删除/停机锁序倒置、画板走边框漏算越界余量且标定向导换料未拦旧刀路。
- **根因与修复**：① 激光与桌面：故障路径跳过 `$RI=0`、收尾与取消统一经 `classify_line` 捕获报警/断线、`resume` 剥注释并补回圆弧模态、停机协调器持 `record_transition_guard` 并推进 `cancel_epochs`、`voice_strict_set` 校验 `MOSS_GATEWAY_ENABLED` 并移入阻塞线程；② 语音与模型：家居在途审批加 `approving` 保护并双验 `permit/active`、快答/退出补 `wait_release` 与 `ToolLatch`、通配 `*` 遵守 `UserStopped`、四层 `ToolExecutor` 补齐 `workflow_preview`、限制流式下标/体积与 `gunzip` 上限、调整 TTS/视觉子进程取消锁序与进程组回收、补齐旧密钥同源校验与日志脱敏；③ 前端：审批与预览弹窗在 `busy` 期锁定 `shown`、画板走边框优先读 `frame_mm` 并随外轮廓扩包络、标定向导核对材料厚度并为机器档案与表单异步请求补齐世代守卫。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖静态规范与分层检查、脚本单测、全工作区 Clippy 与 Rust 单元测试、前端 ESLint / 单测 / 生产构建、浏览器交互测试、FakeGrbl E2E 及本机桌面快更）；硬件真机待实测（`unverified`）。
- **关联**：`crates/laser-device/src/{connection,connection/job}.rs`、`crates/laser-api/src/{resume,jobs,workflow}.rs`、`crates/laser-host/src/lib.rs`、`apps/desktop/src-tauri/src/{lib,voice}.rs`、`crates/moss-home/src/{lib,voice_home/approved}.rs`、`crates/moss-voice-server/src/{conversation,lib,debug_api,mqtt}.rs`、`crates/moss-voice-providers/src/{openai,doubao,edge}.rs`、`crates/moss-voice-host/src/builtin/{tts_preview,vision,models,conversation}.rs`、`frontend/src/components/{ApprovalCenter,AiPreviewCenter,CalibrationWizard}.jsx`、`frontend/src/{registrationState,drawConnection}.js`。

### 修复 IndexTTS 流式爆音与采样率变调、跳过自建克隆开机预合成并收紧首块超时与转接脚本默认监听（2026-12-01）

- **现象**：n194 配套 `indextts_server.py` 对上游 `infer_v2.py` 已乘 `32767` 的流式浮点块二次乘 `32767` 导致满幅削顶爆音、未设 `sample_rate` 属性时按 `24000 Hz` 封装 `22050 Hz` 输出导致变调、吞掉模型缺依赖 `ImportError` 且默认监听 `0.0.0.0` 与回落当前目录；同时 `gpt_sovits` 启动预合成约 36 句固定话术会堵住单卡，卡死时等头加首块最坏需等 60 秒。
- **根因与修复**：按内置语音技术书 n195：① `indextts_server.py` 对峰值 `> 1.5` 的预放大浮点不再乘 `32767`，按版本映射默认采样率（IndexTTS 2.0/2.5 为 `22050 Hz`、1.x 为 `24000 Hz`，显式 `sample_rate` 优先），仅在 `indextts` 入口模块不存在时回退加载器，并将 `--host` 默认改为 `127.0.0.1`、非回环无 `--api-key` 启动打印中文安全警告、未传 `--ref-audio` / `--voices-dir` 直接报错；② `GptSovitsTts` 跳过启动期 `prewarm_cache`（固定话术改为用到时按需现合成）并将发请求到首块音频合计超时收紧为 `15s`（后续空闲 `20s` 与总上限 `90s` 不变）；另行为变化：底层 `wav::decode_wav` 限制合法采样率为 `8–192 kHz`，对所有使用 WAV 解码的语音提供方统一生效。
- **验证**：`python3 -I scripts/voice-bridge/test_indextts_server.py` 与 `node scripts/verify.mjs --affected --fmt-write` 通过（覆盖浮点双量级与静音单测、版本采样率映射、缺依赖透传、回环与目录门禁、`gpt_sovits_skips_startup_prewarm_and_synthesizes_fixed_phrases_on_demand` 及 `first_audio_timeout_bounds_header_plus_first_chunk_wait`）；真实 N 卡环境待实机联调（`unverified`）。
- **关联**：`scripts/voice-bridge/{indextts_server,test_indextts_server}.py`、`scripts/tests/indextts-bridge.test.mjs`、`crates/moss-voice-providers/src/{gpt_sovits,lib,wav}.rs`、`crates/moss-voice-server/src/{conversation,lib}.rs`、`crates/moss-voice/src/{models,builtin}.rs`、`frontend/tests/voiceState.test.mjs`。

### 语音合成支持直连本机或局域网 N 卡上的 GPT-SoVITS 与 IndexTTS 流式声音克隆（2026-12-01）

- **现象**：用户希望在自备 NVIDIA 显卡机器上运行开源 GPT-SoVITS 或 IndexTTS 用于 MOSS 实时语音对话，但原有 OpenAI 兼容合成接口需等整句 WAV 生成完毕才开始播放且与原生 `api_v2.py` 协议不匹配。
- **根因与修复**：按内置语音技术书 n194：① 新增 `ProviderKind::GptSovits` 与 `GptSovitsTts`（直连 `POST <base>/tts` 开启 `streaming_mode:true`，增量解析流式 WAV 头逐块推送音频、打断即断连，强制 `.no_proxy()` 放行本机/局域网/组网段 `http://` 并拦截公网明文 HTTP），`BuiltinProvider` 新增可选 `prompt_text` 存参考音频原话；② 语音中心合成接口下拉与厂商预设新增「GPT-SoVITS / IndexTTS（自建克隆 · N卡流式）」，并附零额外 Web 框架依赖的 N 卡端启动脚本 `scripts/voice-bridge/indextts_server.py`（自动适配 IndexTTS 2.5/2.0 流式生成、FP16 与目录沙箱）；默认值与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖 `gpt_sovits` 流式分块与边界单测、`models` / `builtin` 往返单测、前端 `n194` 状态单测、浏览器测试及 `indextts_server.py --mock-sine` 实跑协议联调）；真实 N 卡权重待用户环境联调（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/{gpt_sovits,lib}.rs`、`crates/moss-voice/src/{models,settings,builtin}.rs`、`crates/moss-voice-host/src/builtin/{models,conversation,chain_test,tts_bench}.rs`、`frontend/src/voiceState/{sections,modelSources}.js`、`frontend/src/components/voice-builtin/BuiltinModelGroup.jsx`、`scripts/voice-bridge/indextts_server.py`。

### 修复工作流可续雕与结果未知状态摘要、补齐未连接预览确认提示及收敛激光工具瘦身范围（2026-12-01）

- **现象**：n192 / r86 中 `describe_workflow_status` 把 `can_resume=true` 的已取消任务也说成不可继续、把 `phase="result_unknown"` 报成普通已失败且 `recent` 开头仍说“没有正在加工的任务”，`DESKTOP_PREVIEW_UNCONNECTED_HINT` 漏带“用户确认前不要发送”，`outcome_for_model` 误对第三方 MCP 工具裁删 `workflows` 等字段，状态摘要正文仍混入 `wf-…` 编号且口语 50 字上限未豁免安全警告与危险材料拒绝。
- **根因与修复**：按内置语音技术书 n193 / 融合技术书 r87：① `workflow.rs` 按完整记录区分 `can_resume` 真假（真时报 `可以从断点继续（resume）`）与 `failed + result_unknown`（报 `结果未知，停机状态待确认，请到机器旁确认` 且摘要开头不再说无在途任务），并将 `wf-…` 移至末尾 `（workflow_id：…，仅供调用工具，不要念出来）`；② `dispatch.rs` 抽取预览公共确认尾段让连接与未连接提示均带 `confirm_send(confirmed=true)` 与“用户确认前不要发送”，`tools.rs` 经 `is_laser_tool` 仅对激光工具做 JSON 瘦身，`conversation.rs` 对“警告：”提醒与拒绝危险材料豁免口语字数上限（安全门禁与安全条文不变）。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `workflow_status_and_recent_speech_handle_resumable_result_unknown_and_trailing_ids`、`ai_generation_stops_at_the_desktop_preview_even_when_asked_to_send`、`outcome_for_model_preserves_third_party_mcp_detail_verbatim_within_char_limit` 与 `speaking_length_cap_exempts_parameter_readback_safety_warnings_and_hazardous_material_refusals`）。
- **关联**：`crates/laser-api/src/{workflow,tests}.rs`、`crates/laser-mcp/src/{dispatch,tests}.rs`、`crates/moss-voice-server/src/{tools,conversation,persona/tests}.rs`、`docs/developer/api-contracts.md`。

### 修复语音查询已取消工作流误报“还在”、预览秒败抢播垫音、未连接诱导走边框与“还有？”判停白等问题（2026-12-01）

- **现象**：桌面端取消预览后问小智“任务还在吗”，`laser_workflow_tool(action="recent")` 被凸包顶点占满截断窗口且摘要不含状态，导致模型误答“还在、可走边框”；只说刻字未给厚度时先抢播“好，预览这就做”又秒回报错要厚度；未连机器时预览诱导走边框碰壁并追要口述串口/IP，日常回答偏长且逐字朗读 `wf-` 编号，反问句“那为什么你还能说还有？”被句尾规则多等 1 秒。
- **根因与修复**：按内置语音技术书 n192 / 融合技术书 r86：① `outcome_for_model` 对工具 JSON 详情剥离 `frame_hull_mm` / `gcode_sha256` 等内部字段与 `null` 键、收敛 `workflows` 前 3 条并紧凑序列化，`workflow.rs` 在列表非空时返回含在途态与 `cancelled（已取消，不可继续走边框或发送）` 的明确摘要；② `SlowGenerate` 垫音增加 `80ms` 早退窗口过滤毫秒级校验报错并写明禁猜材料厚度，预览经 `has_configured_connection` 感知未配置连接时提醒去电脑工作台握手探测，收紧口语字数、禁念 `wf-` / `cal-` 编号、补齐语音中心对话记录可见说明并修正 `fast::completeness` 对谓语“还有？”的判停；默认配置与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖 `outcome_for_model_strips_hull_and_null_noise_so_cancelled_workflow_status_survives`、`recent_workflows_speech_includes_cancelled_state_while_empty_keeps_default`、`ai_generation_stops_at_the_desktop_preview_even_when_asked_to_send`、预览垫音早退单测及 `completeness_only_trusts_clear_endings`）；小智真机听感待复测（`unverified`）。
- **关联**：`crates/laser-api/src/{workflow,connection,tests}.rs`、`crates/laser-mcp/src/{lib,dispatch,tests}.rs`、`crates/laser-host/src/lib.rs`、`crates/moss-voice-server/src/{tools,conversation,persona,fast}.rs`、`tests/golden/mcp_tools.json`、`docs/integration/xiaozhi-prompts/latest.md`。

### 语音中心首屏链路与已存云端卡按态自动收起，收拢工作台与画板公共逻辑及末尾样式分片（2026-12-01）

- **现象**：语音中心已配好正常运行时，首屏仍被顶部双列链路介绍大卡占满，进入「模型」页后历史展开记忆还会把 5 张已存云端配置表单全部撑开；同时 `HomePage.jsx`、`DrawPage.jsx` 重复维护机器标定与材料联动逻辑，末尾补丁样式 `15-addenda-2026-11.css` 累积逾两千行。
- **根因与修复**：按内置语音技术书 n191：① 新增 `isVoiceLinkReady` 判定当前链路就绪态，就绪时 `#voice-mode-card` 默认收成单行紧凑状态条（`data-compact="true"`，点 `#voice-mode-toggle`「切换链路」再展开），未启动或缺模型时保持展开；② `VoiceGroup` 新增 `persistFold={false}` 与 `actionLabel`，5 张云端卡片忽略历史 `localStorage` 展开记忆默认收成一行摘要并标 `新增 / 修改`（仅首次未配 `llm` 展开），顶部混搭栏四栏提供 `#voice-builtin-mix-config-*` 快捷入口；③ 抽离共用 `useLaserMachineCalibration.js` 与工作台/画板子 Hook，并将 `15-addenda-2026-11.css` 按职责归位为 `13-voice-devices.css`、`15-workbench-draw-lab.css`、`16-voice-tts-bench.css` 且清理重复与死规则，默认行为与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖前端 ESLint、469 项单测含新增 `n191` 用例、生产构建、全量 Playwright 浏览器测试含 `voice-center.browser.mjs` 与 `usability-layout.browser.mjs` 首屏收起交互验收，以及本机桌面快更）。
- **关联**：`frontend/src/voiceState/diagnostics.js`、`frontend/src/pages/{VoicePage,HomePage,DrawPage}.jsx`、`frontend/src/components/{VoiceLayout,VoiceVisionCard}.jsx`、`frontend/src/components/voice-builtin/{BuiltinModelGroups,BuiltinModelGroup,BuiltinJevGroup}.jsx`、`frontend/src/useLaserMachineCalibration.js`、`frontend/src/components/workbench/useWorkbenchAssets.js`、`frontend/src/components/draw/{useDrawBoardIO,useDrawMaterials}.js`、`frontend/src/styles/{09-voice-center,13-voice-devices,15-workbench-draw-lab,16-voice-tts-bench}.css`。

### 修复多供应商并存的密钥隔离、加工反馈解耦、预设新建保护与保存不自动切换问题（2026-12-01）

- **现象**：n189 多供应商在视觉异源“保留密钥”时残留旧密钥、Jev 卡片跨供应商保留未存密钥、`/api/settings` 与官方 Jev 卡片未隔离同步密钥与内置模型、切非 OpenRouter Jev 误删加工反馈密钥、默认 Jev 列表地址误推导为 `/api/alpha/models`、点视觉胶囊即标脏后被预设覆盖、编辑备用供应商会切走当前正在使用的供应商。
- **根因与修复**：按内置语音技术书 n190：① 后端 `vision_save` 异源无同源密钥时清除条目旧密钥并校验 `settings.active_profile`，`/api/settings` 同事务同步 OpenRouter `voice.jev.profile.<id>`，非 OpenRouter Jev 不再删 `jev_api_key` 且 `/api/feedback` 回退默认 `typesafe/jev-1.13`，还原 Jev 列表地址 `/api/v1/models`，未传 `active_profile` 时保存不自动切换当前使用；② 前端 `syncJevDraft` 跨供应商清空密钥且有未存改动不自动跳项，切换/新增/点预设前弹未保存确认，选中已存项点预设一律新建（满 16 禁用提示且顶部隐藏新增），新建显式带 `active_profile`、改备用停在原胶囊，官方 Jev 卡片只管密钥，未配密钥的识别/合成下拉标“（需配密钥）”。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 与 `voice-center.browser.mjs` 通过（覆盖后端 6 项 `n190` 回归单测、`voiceState.test.mjs` 的 `n190` 单测及浏览器多供应商交互回归）。
- **关联**：`crates/moss-voice/src/{models,builtin}.rs`、`crates/moss-voice-host/src/builtin/{vision,models,laya_jev,device_switch_tests}.rs`、`crates/laser-api/src/{feedback,routes/system,tests/system_routes}.rs`、`frontend/src/voiceState/{jev,sections,modelSources}.js`、`frontend/src/components/voice-builtin/{BuiltinModelGroups,BuiltinModelGroup,BuiltinJevGroup}.jsx`、`frontend/src/components/{VoiceVisionCard,JevSettingsSection}.jsx`。

### 语音中心全部 5 个云端模块支持多供应商并存、厂商一键预设与顶部下拉直选切换（2026-12-01）

- **现象**：语音识别、Jev 粗筛、大模型、语音合成与视觉理解此前各只能保存单套云端配置，换一家服务商测试会覆盖原有地址与本机密钥，且顶部「当前语音链路」下拉框无法直接展开切换多套云端配置。
- **根因与修复**：按内置语音技术书 n189：① `moss-voice` 与 `moss-voice-host` 为 5 个模块引入最多 16 套供应商条目（`CloudProviderProfile` / `VisionCloudProfile` / `JevCloudProfile`）与按条目隔离的 `app_secrets` 密钥（`voice.*.profile.<id>`），老版本单槽配置与密钥自动无损迁为 `"default"` 并将当前激活项同步回顶层镜像槽位，不改数据库表结构或安全门禁；② 前端新增常用厂商一键预设（`CLOUD_VENDOR_PRESETS`）、卡片供应商胶囊切换条、备注名与单条删除，并在顶部 `#voice-builtin-mix-bar` 与 `#voice-vision-source` 下拉框逐条列出已存云端供应商与新建入口，点选即切。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖 `multi_profile_plan_save_upserts_switches_deletes_and_emits_status_view`、`multi_provider_profiles_migrate_legacy_secrets_and_switch_cleanly_across_modules`、前端 `n189` 单测与 `voice-center.browser.mjs` 多供应商切换验收）。
- **关联**：`crates/moss-voice/src/{settings,models,builtin}.rs`、`crates/moss-voice-host/src/builtin/{settings,models,status,laya_jev,vision,conversation}.rs`、`frontend/src/voiceState/{sections,jev,localModels,modelSources}.js`、`frontend/src/components/voice-builtin/{BuiltinModelGroups,BuiltinModelGroup,BuiltinJevGroup}.jsx`、`frontend/src/components/{VoiceVisionCard,JevSettingsSection}.jsx`。

### 全屏画风默认场景改为中间动画区裁剪配静态上下背景，避免字幕滚动被换帧打断（2026-12-01）

- **现象**：刷入 MOSS 全屏画风的小智在播放回答时，底部跑马灯字幕每隔约 0.3 秒随场景 GIF 换帧出现轻微顿挫。
- **根因与修复**：按内置语音技术书 n188（推断根因为整屏 300 ms 循环 GIF 换帧触发全屏重绘连带刷新上方字幕控件）：① `screen_pack` 新增 `static_band_margin_logical` / `static_band_margin_px`（上下边距 `m` 至少覆盖 18% 字幕安全区，`320×240` 为 44 px）与 `cropped_scene_gif`，对启用裁剪尺寸的刷包默认画风只编码高 `屏高 - 2×m` 的居中中间动画区，聆听/思考/说话核心动画保持不变；② `GoggleBot` 本体改为在全分辨率画布上按能完整落入中间区（含上下跳动）的最大整数像素块倍数绘制（如 `320×240` 取 `5× = 130 px`、`128×160` 取 `3× = 78 px` = 原版 75%），若某屏幕尺寸裁剪后小机器人高度不足改前的 75%（`96×80`、`160×80`）则两套画风均回退原版整屏 GIF 与雕刻预览框；③ 裁剪尺寸下 `render_backdrop` 上下各 `m` 行与场景静止条带逐像素对齐并保留中央半屏预览框，非默认画风保留整屏 GIF 支持免重刷在线切换，`pack_fingerprint` 自动更新触发设备侧提示重刷同步，`320×240` 整包缩小约 22～35 KB。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖新增 `n188_static_row_analysis_across_supported_screen_sizes_and_styles`、`n188_cropped_gif_composited_over_backdrop_matches_full_scene_and_explicit_legacy_diffs`、`n188_backdrop_preserves_central_preview_frame_and_updates_pack_fingerprint`、`n188_goggle_bot_full_res_integer_scale_fits_middle_band_and_stays_crisp_across_all_sizes`、`n188_short_screens_below_75_percent_bot_height_revert_byte_for_byte_to_pre_n188` 及更新后的 `other_screen_sizes_scale_with_the_screen`）；卡顿原因与重刷后字幕流畅度需小智实机确认（`unverified`）。
- **关联**：`crates/moss-xiaozhi-display/src/screen_pack.rs`（`static_band_margin_logical`、`static_band_margin_px`、`screen_uses_cropped_band`、`goggle_bot_full_scale`、`render_scene_full`、`crop_middle_band_full`、`cropped_scene_gif`、`render_backdrop`、`build_screen_extras`）、`crates/moss-xiaozhi-display/src/screen_pack/tests.rs`。

### 修复“…的？”问句误判未说完，并为带摄像头设备补充直接拍照提示词（2026-12-01）

- **现象**：用户说“你底层是怎么做的？”这类以“的”收尾的问句时，被句尾规则当成没说完的定语多等 1300 ms；说“那你看看我”时大模型不直接调用小智摄像头拍照，而是先反问看什么或担心光线。
- **根因与修复**：按内置语音技术书 n187：① `fast::completeness` 将问号与闭合句尾判断移到 `ends_with('的')` 之前（仍在 `OPEN_ENDS` 之后），并对无问号但末尾分句含明确疑问词、疑问词前无“把/将”且不含条件词的“…的”问句返回 `Complete`（250 ms），保留“把那个红色的”“你把什么红色的”及跨分句半截定语为 `Unfinished`；② `build_session_system_prompt` 在会话含 `device__self_camera_take_photo` 时附带静态 `CAMERA_TOOL_GUIDE`（保持跨轮前缀缓存一致，无摄像头设备不挂载），并在 `jev.rs` 补齐“看看我 / 看一眼 / 看看这 / 摄像头”等设备工具保底关键词，安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖 `completeness_only_trusts_clear_endings`、`n187_camera_tool_guide_attaches_only_when_camera_present_and_preserves_static_prefix` 与 `onejev_low_scores_keep_explicit_device_preview_and_control_tools_while_pruning_chat`）；小智真机拍照交互待连设备复测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{fast,conversation,jev}.rs`、`crates/moss-voice-server/src/tests/chat/context.rs`。

### 放宽共用说话风格规则，7 类固定话术支持多说法随机轮换不连重（2026-12-01）

- **现象**：共用说话规则禁止口头小词且要求在开头六到十二字处刻意断句，叠加慢工具垫音、等待提示语与 8 秒无响应提示每次都念固定同一句，连续对话听起来容易有机械味。
- **根因与修复**：按内置语音技术书 n186：① `immutable_safety_rules!` 仅调整说话风格两句——允许偶尔自然带“好 / 嗯 / 行”口头小词（不每句带、不单独成句，角色另有要求以角色为准）并改为按正常节奏断句，保留 `moss_station` 自身语气规则及全部硬件/材料安全条文逐字不变；② 将 `SLOW_QUERY_FILLER`、`SLOW_GENERATE_FILLER`、`SLOW_CHECK_FILLER`、`SLOW_LOOK_FILLER`、`BACKGROUND_QUERY_FILLER`、`THINKING_WAIT_CUE`、`LLM_SLOW_NO_REPLY` 7 项扩为各 3～4 句自然口语组（全量进启动预合成缓存，缓存上限由 32 升至 64），由会话级 `PhrasePicker`（支持测试固定种子）随机挑选且同一会话连续两次不重复，急停、审批与错误话术保持固定不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖新增 `n186_shared_speaking_rules_relax_filler_and_pacing_while_preserving_verbatim_safety_clauses`、`n186_phrase_groups_prewarm_all_variants_and_never_repeat_consecutively_in_session` 及更新后的 `prewarm_speech_cache_and_slow_tool_filler_respect_safety_boundaries`、`n162` / `n177` / `n178` 等待提示与后台慢查询测试）；实机听感未验证（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{conversation,lib,session}.rs`（`IMMUTABLE_SAFETY_RULES`、`PhraseGroup`、`PhrasePicker`）、`crates/moss-voice-server/src/audio/pump.rs`、`crates/moss-voice-server/src/session/{lifecycle,turn,playback}.rs`。

### 彻底删除尾音语义判停（Smart Turn），保留句尾词表与思考期合并兜底（2026-12-01）

- **现象**：内置语音整链实测（n99 / n109）表明尾音语义判停（Smart Turn v3.2）对抢话与识别无可见差别，而 MOSS 已具备句尾词表等待与思考期接着说自动合并两道有效兜底，保留语义判停徒增独立子进程、协议与折叠界面开销。
- **根因与修复**：按内置语音技术书 n185（**破坏性：删除设置项 `turn` / `turn_model`，旧配置自动忽略**）：从 `local_models::CATALOG`（30 → 29 项）、`BuiltinLocal`（旧 `settings.json` 含这两个键时照常读取不报错，再保存后自动去除）、`moss-voice-local-proto`（协议 `11 → 12`，移除 `Op::LoadSmartTurn` / `Op::SmartTurnPredict` / `Reply::SmartTurn`）、`apps/moss-voice-local`（删除 `src/smart_turn.rs`）、`moss-voice-providers`（删除 `TurnHelper`）、`moss-voice-server`、`moss-voice-host` 及测评脚本彻底移除语义判停；前端删除已空的 `#voice-local-vad-more` 折叠框与 `addonMoreOpen`，「判停附加插件」只剩「命令词抗噪」直接显示，方案卡片去掉“判断说完：Smart Turn”并将 Pipecat 卡标题改为“边说边识别 · 参考 Pipecat”（公开速度说明不变）；句尾词表、思考期合并与 Jev“没说完”判断保留不动，不删除用户磁盘已下载文件。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 及 `apps/moss-voice-local` 的 `cargo build` / `cargo test` 通过（覆盖 `legacy_removed_addon_fields_are_ignored_on_load_and_dropped_on_save`、`protocol_mismatch_is_reported`、`speculative_hold_barge_and_mid_turn_dir_change_preserve_real_time_traces`、`n185` 附加插件区只剩命令词抗噪单测与 `voiceSchemeCards.test.mjs`）。
- **关联**：`crates/moss-voice/src/{local_models,settings}.rs`、`crates/moss-voice-local-proto/src/lib.rs`、`apps/moss-voice-local/src/main.rs`、`crates/moss-voice-providers/src/local.rs`、`crates/moss-voice-server/src/{conversation,fast,session}.rs`、`crates/moss-voice-host/src/builtin/{conversation,lifecycle,models,status,chain_test}.rs`、`frontend/src/components/voice-builtin/LocalModelsGroup.jsx`、`frontend/src/voiceState/{localModels,modelSources,schemeCards,settings,aiBench,diagnostics}.js`。

### 彻底删除前端语音降噪（GTCRN / DPDFNet），音频直接送判停与识别（2026-12-01）

- **现象**：内置语音整链实测（n99 / n109）表明 GTCRN 与 DPDFNet 两个前端降噪模型对识别率均无提升、DPDFNet 错字反而增多，保留该分组与代码徒增界面理解成本和运行分支。
- **根因与修复**：按内置语音技术书 n184（**破坏性：删除设置项 `denoise` / `denoise_model`，旧配置自动忽略**）：从 `local_models::CATALOG`（32 → 30 项）、`BuiltinLocal`（旧 `settings.json` 含这两个键时照常读取不报错，再保存后自动去除）、`moss-voice-local-proto`（协议 `10 → 11`，移除 `Op::LoadDenoiser` / `DenoiseReport` / `Reply::Opened`）、`apps/moss-voice-local`、`moss-voice-providers`、`moss-voice-server`、`moss-voice-host`、前端「判停附加插件」及测评脚本彻底删除前端降噪与过程记录 `"denoise"` 步骤，音频统一直接送判停与识别；不触碰用户本地已下载文件，安全门禁不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 及 `apps/moss-voice-local` 的 `cargo build` / `cargo test` 通过（覆盖 `legacy_removed_addon_fields_are_ignored_on_load_and_dropped_on_save`、`protocol_mismatch_is_reported`、`new_models_save_validate_and_persist`、本地模型附加插件渲染单测与更新后的过程记录测试）。
- **关联**：`crates/moss-voice/src/{local_models,settings}.rs`、`crates/moss-voice-local-proto/src/lib.rs`、`apps/moss-voice-local/src/main.rs`、`crates/moss-voice-providers/src/{lib,local}.rs`、`crates/moss-voice-server/src/{audio,conversation,session}.rs`、`crates/moss-voice-host/src/builtin/{conversation,lifecycle,models,status,chain_test}.rs`、`frontend/src/components/voice-builtin/LocalModelsGroup.jsx`、`frontend/src/voiceState/{localModels,modelSources,schemeCards,settings,aiBench}.js`。

### Qwen3-TTS 中文音色整轮固定按中文发音，避免遇到纯英文短段中途变腔（2026-11-30）

- **现象**：使用 Qwen3-TTS 中文音色（`vivian`、`serena`、`uncle_fu`、`dylan`、`eric`）时，若回答中某一段只有英文或拉丁字母（如 `"OK."`、`"Qwen3 model."`），`infer_speech_language` 会把该段切成 `"en"`，导致同一轮前后几段音色腔调突变、像换了说话人。
- **根因与修复**：按内置语音技术书 n183（细化 n182）：`speech_cpp::infer_speech_language` 对 5 个中文音色除遇到日文假名（判 `"ja"`）或韩文谚文（判 `"ko"`）外一律固定返回 `"zh"`（纯英文、纯字母与纯数字短段均保持 `"zh"`，Qwen3-TTS 在 `"zh"` 下可正常读出英文单词）；英文音色（`ryan`、`aiden`）、日文音色（`ono_anna`）、韩文音色（`sohee`）及未知音色保持原脚本推断逻辑，采样参数、说话指令与其他合成引擎不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖更新后的 `infer_speech_language_locks_text_script_without_breaking_cross_lingual_voices` 与新增 `n183_chinese_voice_worker_keeps_zh_language_across_english_and_chinese_segments`）；实机听感未验证（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/speech_cpp.rs`（`infer_speech_language`）。

### Qwen3-TTS 收紧采样并锁死当句语种、1.7B 默认启用自然口语指令与对话整句防跳调（2026-11-30）

- **现象**：Qwen3-TTS 1.7B / 0.6B 在试听与实际对话中偶发节奏乱顿、大喘气和跨句音高突变，中英混读“MOSS”易变腔，1.0x 默认语速与后台试听预烘均未传说话指令，且两半句短回答在首句 6 字逗号处硬切独立合成、叠加上 `moss_station`“像机器宣读结论”提示词显得生硬。
- **根因与修复**：按内置语音技术书 n182：① `SpeechCppWorker::run_synthesize` 显式传入稳态采样参数（`temperature=0.6`、`top_p=0.8`、`top_k=30`、`repetition_penalty=1.08` 及对应 `code_predictor_*`）并由 `infer_speech_language` 按当句脚本锁定 `zh`/`en`/`ja`/`ko`；② `speech_tts_instructions` 为 1.7B 默认附带自然日常聊天口吻指令并与五档语速合并（0.6B 保持不发），补齐 `warm_single_tts_model` 后台预烘指令传递，试听句改为口语表达并将 `PREVIEW_CACHE_VERSION` 升至 `v4` 自动清理旧版 `v1`～`v3` 缓存；③ `Tts::first_pause_min_chars` 对 Qwen3-TTS（`SpeechCppTts` / `AudioCppTts`）将首句逗号切分门槛放宽至 16 字（句号仍满 2 字即发，云端与其他模型保持 6 字不变），同时去掉 `moss_station` 提示词中“像机器在宣读结论 / 书面化”措辞，安全门禁与默认模型不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖 `worker_streams_24khz_pcm_and_omits_speed_field`、`infer_speech_language_locks_text_script_without_breaking_cross_lingual_voices`、`qwen3_tts_1_7b_maps_speed_to_coarse_instructions_and_0_6b_never_gets_any`、`qwen3_first_pause_min_chars_keeps_two_clause_reply_intact_and_merges_short_tail`、`qwen3_style_tts_synthesizes_short_two_clause_reply_as_one_whole_sentence` 与 `n60_station_role_speaks_like_the_film_but_never_invents_numbers`）；真实 Qwen3-TTS 权重合成与小智扬声器听感待实机复听（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/{lib,speech_cpp,audio_cpp,text}.rs`、`crates/moss-voice/src/tts_voices.rs`、`crates/moss-voice-host/src/builtin/{tts_preview,conversation,chain_test}.rs`、`crates/moss-voice-server/src/{conversation,persona}.rs`。

### 本地模型拆清「主判停引擎」与「判停附加插件」，支持行内切换与勾选即生效（2026-11-30）

- **现象**：本地模型「1. 拾音判停」把多选一替换主引擎的旧版 Silero / TEN-VAD 与配合主判停叠加运行的前端降噪、语义判停混装在同一个折叠框里，难以分清谁顶替谁、谁配合谁；切换判停或开关插件还要上下翻页找顶部下拉框或底部保存按钮。
- **根因与修复**：按内置语音技术书 n181（细化 n109 / n111）：① 将上半区收口为「1. 拾音判停（主引擎 · 多选一）」及紧邻的 `#voice-local-vad-alt`「换用其他判停引擎」折叠框，下半区独立为 `#voice-local-vad-addons`「判停附加插件（配合主判停一起用 · 可多选）」虚线框（直显命令词抗噪，降噪与语义判停收进 `#voice-local-vad-more`「更多附加插件」，两折叠框各自独立展开）；② 已安装的判停模型行新增「切换使用」、标题栏新增「改用内置能量判停」，附加插件复选框与降噪「选用」均改为点击即局部调用 `voice_local_save` 自动保存生效（在途不闪现未保存吸底栏、不污染同组未保存草稿，缺前提或未下载模型时统一显示黄色告警提示），并修复选用备选判停时标题状态漏查模型列表的问题。默认配置与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖 `voiceState.test.mjs` 双折叠状态与未下载插件前提单测、`voice-center.browser.mjs` 行内切换主判停、未下载备选定位、未保存镜像草稿隔离及缺前提告警样式断言，含本机桌面程序快更）。
- **关联**：`frontend/src/components/voice-builtin/LocalModelsGroup.jsx`、`frontend/src/voiceState/localModels.js`、`frontend/src/styles/09-voice-center.css`。

### 语音合成保持首段 6 字快切，后续改为按整句合成以改善语调连贯性（2026-11-30）

- **现象**：`Segmenter` 在首段切出后满 18 个可读字遇到逗号、分号或冒号即拆段单独合成，TTS 模型看不到后半句上下文，每段都按句末降调收尾，连播时出现念稿感与顿挫感。
- **根因与修复**：按内置语音技术书 n180：保留首段 6 字停顿快切与 2 字句末切分以维持开口速度；将后续非句末从句切分阈值 `DEFAULT_CLAUSE_SPLIT_CHARS` 由 18 提高到 **40**（约 8 秒语音），使常规回答在首段之后按整句（`。！？` 及换行）送合成，仅超长复合句才在逗号/分号/冒号处分段；180 字与 6 秒强制送出兜底、数字千分位/时间保护、换行及逗号后 8 字见句号合并规则、字幕与打断记录均不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `n180_first_clause_fast_cut_then_whole_sentences_unless_clause_exceeds_forty_chars`、`subsequent_long_compound_sentence_splits_at_clause_pause_without_waiting_for_period`、`ranges_lists_colons_and_laser_units_stay_fluent`、`n170` 字幕切句与会话测试）；实机合成韵律听感未验证（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/text.rs`（`DEFAULT_CLAUSE_SPLIT_CHARS`、`Segmenter`）。

### 等待提示延后至 3 秒，改为轻提示音 / 说一句“我想想” / 不提示三档可选（2026-11-30）

- **现象**：1.5 秒等待提示在带前置推理或联网的对话里仍偏早，直接说话提示容易打断思考感，“稍等”也带有时间承诺；原布尔开关无法在轻提示音与语音提示之间按喜好选择。
- **根因与修复**：按内置语音技术书 n178（细化 n162 / n177）：① 默认阈值 `THINKING_WAIT_CUE_DELAY` 由 1.5 秒改为 **3 秒**（保留“已出可见正文再宽限 1 秒”、静音待机、音乐播放、与慢工具提示语互斥、`TurnGate` 放行后每轮至多一次等规则）；② `BuiltinLocal` 新增 `wait_cue_style`（`"tone" | "voice" | "off"`，**默认改为 `"tone"`**，旧配置 `wait_cue=false` 兼容迁移为 `"off"` 并保持写回一致）——`tone` 在代码内按设备下行采样率直接生成约 0.30 秒、峰值约 -20 dBFS 的柔和双短音，不下发屏幕字幕、不记入 `spoken` 与历史、不压低 `voice_to_voice_ms`，过程记录记“轻提示音”；`voice` 将提示语改为“我想想”；`off` 不提示，三种方式均支持热切换免重启；③ 语音中心「模型 › 对话体验」`#voice-wait-cue` 改为三档下拉并附小字“说完约 3 秒还没开口时提示一次”。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `n178_wait_cue_defaults_to_3s_tone_without_subtitle_supports_voice_off_and_hot_switching`、`n178_wait_cue_style_defaults_to_tone_migrates_legacy_false_and_validates`、`n178_wait_cue_style_hot_switches_all_three_modes_and_migrates_legacy_false`、更新后的 `n162` / `n177` 用例与 `voiceState.test.mjs`）；实机扬声器轻提示音听感待连设备确认（`unverified`）。
- **关联**：`crates/moss-voice/src/settings.rs`、`crates/moss-voice-server/src/{conversation,lib,session/{turn,playback,trace}}.rs`、`crates/moss-voice-host/src/builtin/{conversation,models}.rs`、`frontend/src/voiceState/{experience,localModels,settings}.js`、`frontend/src/components/voice-builtin/ExperienceGroup.jsx`。

### 等待提示语改为看正文输出加 1 秒宽限，并将提示语缩短为“稍等”（2026-11-30）

- **现象**：开启本地 Jev + 云端大模型时，放行后 1.5 秒大模型已在输出正文、首句合成只差几十毫秒完成，旧等待提示语仍只看是否已出声而抢先播报约 2 秒的“嗯，我想一下”，反而把真正回答挤到后面，且“嗯”字开头不贴合 MOSS 角色语气。
- **根因与修复**：按内置语音技术书 n177（细化 n162）：① `SpeechGateState` 在流式循环经 `ThinkFilter` 过滤后首次收到可见正文（不含 `<think>` / `reasoning` 思考内容与工具调用增量）时标记 `reply_text_started`，计时器满 1.5 秒时若正文已开始但尚未出声则再给 `THINKING_WAIT_CUE_GRACE`（1 秒）宽限，宽限内出声即不播、宽限到期仍未出声才播，正文未开始则照常在 1.5 秒播；② `THINKING_WAIT_CUE` 改短为“稍等”，界面 `#voice-wait-cue` 同步改为「等待时先说一句“稍等”」，热开关、`TurnGate` 门禁及与慢工具提示语互斥逻辑不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `n177_wait_cue_watches_visible_text_with_grace_window_and_ignores_thinking_only_deltas`、`n162_session_plays_wait_cue_and_hot_toggles_without_polluting_spoken_or_voice_to_voice_ms`、`n162_wait_cue_plays_once_after_turn_gate_release_never_when_abandoned_or_with_tool_filler_and_hot_switches` 与 `voiceState.test.mjs`）。
- **关联**：`crates/moss-voice-server/src/{conversation,lib,session/playback}.rs`、`crates/moss-voice/src/settings.rs`、`frontend/src/components/voice-builtin/ExperienceGroup.jsx`。

### 远场旁人防误触发分级过滤与 Qwen3-ASR 模板幻觉及热词预算清理（2026-11-30）

- **现象**：自动持续拾音下远处低音量旁人聊天与错乱残词会绕过 `stay_silent` 送进大模型回复并触发长期记忆提取；Qwen3-ASR 0.6B 在静音/弱杂音时偶尔输出孤立模板词 `system`，且全量材料与行业热词占满 50 个 prompt token 导致每句刷出 5 行 `max_total_len` 建议并挤压长句容量。
- **根因与修复**：按内置语音技术书 n176：① 新增 60 ms 重叠滑窗响度统计 `utterance_loudness` 并收敛 `peak_uplink_level` 仅计有声段；在 `allow_silent` 开启且急停/停止（含 `FastStop` 与 KWS 救回）、退出、快查、重说及显式呼唤/口语停止关光指令全部豁免后，极低电平远场直接按 `NotForMe` 静默丢弃不进历史与记忆，偏弱远场在尾部动态 `system` 块附声学线索并强化 `STAY_SILENT_GUIDE` 与 `stay_silent` 说明；② 在 `moss-voice-local` 出口与服务端全链路统一剥离合法 ASCII `<|...|>` 控制标签（防未闭合 `<|` 跨正文吞字）并拦截孤立 `system`/`user`/`assistant` 幻觉词（KWS 命中停止/退出时优先救回）；③ 为 `AsrEngine::Qwen3Asr` 单独过滤脏词并按 ≤10 词/28 字裁剪热词（保底自定义词与核心激光词，不影响 SenseVoice/X-ASR），`TraceHelperObserver` 对重复的 Qwen3 说明性建议按进程角色仅保留首条。默认配置与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 全部 15 项通过（全工作区 clippy / Rust 测试、`moss-voice-local` 27 项、脚本 125 项、前端 465 项、Playwright 浏览器测试与本机 `MOSS.app` / `moss-voice-local` 快更；覆盖远场分级与急停/KWS 豁免、模板幻觉清理、Qwen3 热词裁剪及日志去重回归）；尚未同步至 Windows 真机复测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{audio/mod,fast,conversation,jev,session/{lifecycle,listen,input}}.rs`、`crates/moss-voice-host/src/builtin/lifecycle.rs`、`apps/moss-voice-local/src/main.rs`。

### 锁死对话提示词静态前缀并展示云端大模型前缀缓存命中率（2026-11-30）

- **现象**：语音对话每轮把精确到分钟的本机时间、按轮次开关的连贯约束与打断说明塞进第 1 条 `system` 消息，并在历史之前插入动态摘要与记忆检索块，导致云端大模型自动前缀缓存每轮从开头失效；同时流式接口未解析 `usage`，无法查看缓存命中情况。
- **根因与修复**：按内置语音技术书 n175：① 会话内第 1 条 `system` 由 `build_session_system_prompt` 固定为角色提示词 +（激光工具在场时）`LASER_TOOL_GUIDE` + 条件式连贯约束 + 条件式打断约定，每轮变化的本机时间、摘要与记忆检索块合并为单条尾部 `system` 消息排在聊天历史之后、本轮用户话之前（不写入历史，`Turn::report` 同步后置动态项）；② `OpenAiLlm` 对 `STREAM_USAGE_HOSTS` 白名单服务（DeepSeek、百炼、火山方舟、OpenAI、OpenRouter、硅基流动等）附加 `stream_options.include_usage` 并解析末个 `usage` 分片的 `prompt_tokens` 与缓存命中数（`cached_tokens` / `prompt_cache_hit_tokens`，缺失记未知），前端 `LiveDebugTraces` 每轮在耗时旁显示小字“提示词缓存命中 XX%（1,234 / 1,450）”（未知不显示）。默认配置与安全门禁不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `n175_session_prefix_and_tools_stay_identical_across_minutes_turns_and_interrupted_history`、`n175_dynamic_tail_system_message_respects_clock_and_memory_toggles`、`n175_stream_options_allowlist_and_usage_parsing_covers_openai_deepseek_and_missing` 与 `voiceDiagnostics.test.mjs`）。
- **关联**：`crates/moss-voice-server/src/{conversation,state,session}.rs`、`crates/moss-voice-providers/src/{lib,openai}.rs`、`crates/moss-voice-host/src/builtin/status.rs`、`frontend/src/voiceState/diagnostics.js`、`frontend/src/components/voice-builtin/LiveDebugTraces.jsx`。

### 语音中心未访问标签懒挂载与长记录分段加载，清退重复场景推荐并收起闲置云端卡片（2026-11-30）

- **现象**：进入语音中心时会一次性挂载全部 6 个标签页、高频轮询审批列表并在后台反复重排最多数百条事件与对话记录；同时「模型」页既保留了旧版「按场景选一套模型」折叠条与「一键套用方案」两套整套推荐入口，又把已切到本地的云端识别/合成卡片展开占屏。
- **根因与修复**：按内置语音技术书 n174：① `VoiceTabPanel` 改为首次进入对应标签才挂载子树、切走后保持 `hidden` 不丢草稿，`VoicePage` 仅在「记录与诊断」标签激活时拉取审批列表（非该标签下待批数直接用顶栏实时 `approvalCount`，避免回退读冻结旧表），`BuiltinEvents` 与 `LiveDebugTraces` 在非激活标签下跳过后台重绘、超过 30 条时默认先渲染 30 条并按需展开 50 条或全部（第 12 条起启用 `content-visibility: auto`）；② 移除重复的 `ModelPairingGuide.jsx`（统一由顶部 `SchemeCardsSection` 承载整套切换），云端卡片仅在未配置且未接管的 `llm` 下默认展开，切到本地识别/合成/Jev 或一键套用方案时自动收起无未保存改动的云端卡片；③ 补齐 `postJson` 对阻塞式走边框/安全动作/材料矩阵发送/审批执行在请求发出瞬间与结束（含报错转待确认停稳）双时机派发 `moss:job-wakeup`，并在 `JobProgressDock` 增加 3.5 秒唤醒保活窗口。默认配置与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖 465 项前端单测、全工作区 Rust 单测及 `voice-center.browser.mjs` / `voice-center-render.smoke.mjs` / `job-dock.browser.mjs` 等全部 Playwright 浏览器交互测试）。
- **关联**：`frontend/src/components/{VoiceLayout,JobProgressDock}.jsx`、`frontend/src/pages/VoicePage.jsx`、`frontend/src/api/client.js`、`frontend/src/components/voice-builtin/{BuiltinEvents,LiveDebugTraces,BuiltinModelGroup,BuiltinModelGroups,LocalModelsGroup}.jsx`、`frontend/src/styles/{09-voice-center,13-voice-devices}.css`。

### 全局后台浮层空闲轮询减负、任务即时唤醒，并移除画板未用的 Mermaid 转图依赖包（2026-11-30）

- **现象**：无加工任务且无待批请求时，全局审批卡、AI 预览窗、任务进度浮层与语音后台浮层仍各自独立高频轮询接口与 Tauri IPC；同时创作画板打包了约 3.4 MB 从未使用的 `@excalidraw/mermaid-to-excalidraw` 流程图与公式分片。
- **根因与修复**：① `GET /api/system/info` 新增 `active_job_count` 及仅向桌面主窗口返回的 `pending_approval_sig`、`ai_preview_sig`（无审批服务或确认无记录返回 `""`，审批或存储查询出错返回 `null`）；`ApprovalCenter` 与 `AiPreviewCenter` 经 `createSigGatedPoller` 在空闲且签名未变时跳过空转请求、签名变化立即唤醒、签名为 `null` 时照常每轮拉取防漏弹；② `JobProgressDock` 在 `activeJobCount === 0` 且空闲时停转，本机 `postJson` 发起加工/走边框/点射/安全动作后派发 `moss:job-wakeup` 立即唤醒进度浮层；`voiceApi.builtinStatusLiteShared` 合并并发 `lite` 状态 IPC 并由后台语音浮层共享广播；③ `vite.config.mjs` 将 `@excalidraw/mermaid-to-excalidraw` 替换为空桩，画板不再内置 Mermaid 流程图转图（破坏性变更仅限未开放的 Mermaid 转图入口，激光画板现有功能与安全门禁不变）。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `system_info_poll_signatures_cover_present_empty_and_error_as_null`、`pollGuard.test.mjs` 条件轮询与 `moss:job-wakeup` 单测，以及 `renderBudget.test.mjs` 空桩守卫）。
- **关联**：`crates/laser-api/src/routes/system.rs`、`frontend/src/{main.jsx,pollGuard.js,voiceApi.js}`、`frontend/src/api/client.js`、`frontend/src/components/{ApprovalCenter,AiPreviewCenter,JobProgressDock,VoiceActivityDock,VoiceDeviceAllowModal}.jsx`、`frontend/vite.config.mjs`。

### 修复方案卡片换行残留“｜”分隔符，以及静音待机与历史旧记录误标“未播出声音”（2026-11-29）

- **现象**：语音中心「一键套用方案」窄卡片换行时行尾会残留孤立的“｜”分隔符；「对话记录与排障」会把本来就不出声的常连静音待机轮次及 2026-11-12 前未记 `spoken` 的历史记录误标为“实际播报：未播出声音”。
- **根因与修复**：按内置语音技术书 n173：① 方案卡片去掉“｜”分隔符，每段“名称：值”改为不换行的胶囊小标签（复用现有样式令牌、靠间距分隔，不加 `backdrop-filter`）；② `TurnDebugTrace` 与 `voice_chat_logs`（SQLite schema v24 可空列迁移，旧行为 `NULL`）新增可选 `audio_expected: Option<bool>`（非静音待机且非纯文字直通写 `true`，静音待机或纯文字直通写 `false`），前端 `isVoiceTurnUnspoken` 仅在 `audio_expected === true` 且有回复、`spoken` 为空、非点歌/中途打断时显示“实际播报：未播出声音”，`false` 或缺失一律不显示。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `schema_v24_migrates_legacy_voice_chat_logs_with_null_audio_expected_and_round_trips`、`n158_all_tts_sentences_failing_marks_tts_failed_and_skips_history_and_memory`、`mqtt_idle_text_inject_skips_device_tts_and_goodbye_so_device_stays_idle`、`voiceDiagnostics.test.mjs`、`voiceSchemeCards.test.mjs` 与 `renderBudget.test.mjs`）。
- **关联**：`frontend/src/components/voice-builtin/{SchemeCardsSection,LiveDebugTraces}.jsx`、`frontend/src/voiceState/{schemeCards,diagnostics}.js`、`frontend/src/styles/09-voice-center.css`、`crates/moss-voice-server/src/{state.rs,session/lifecycle.rs}`、`crates/laser-runtime/src/db/{mod,migrate,voice}.rs`、`crates/moss-voice-host/src/builtin/{devices,status}.rs`。

### 一键套用方案与联调面板新增手动问题输入框及只读排查提示词，更新真机实测速度（2026-11-30）

- **现象**：试跑或日常使用语音方案觉得哪里不对时，若未提前逐条标记问题轮次，缺少随手写下症状并一键复制只读 AI 排查提示词的快捷入口；同时推荐方案切换独显 `Qwen3-TTS 1.7B` 后尚未写入小智真机实测速度参考。
- **根因与修复**：按内置语音技术书 n171：① 在 `MODEL_COMBOS[0]` 与 `VOICE_SCHEME_CARDS[0]`（`#voice-scheme-real-moss_recommended`，保持 `publishedSpeed: null`）补充独显 + 云端大模型真机实测速度（关本地 Jev 说完约 1.7 秒开口，开本地 `OneJev 0.8B` 约 2.4 秒）；② `buildAiBenchPrompt` 新增严格只读、不带设备 MAC 的 `audit_recent` 排查提示词及先脱敏后截断（240 字）的 `issueNote` 支持，并在「本地模型 › 一键套用方案」底部（`#voice-scheme-issue-input` + `#voice-scheme-copy-diagnose`）与「记录与诊断 › AI 联调与测试」（`#voice-ai-bench-issue-input` + `#voice-ai-bench-copy-audit`）同步提供手动问题输入框与一键复制按钮。默认配置与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（覆盖 `voiceSchemeCards.test.mjs`、`voiceState.test.mjs` 真实契约与跨 240 字边界密钥脱敏单测、`renderBudget.test.mjs` 及全部 Playwright 浏览器交互测试）。
- **关联**：`frontend/src/voiceState/{aiBench,modelSources,schemeCards}.js`、`frontend/src/components/voice-builtin/{SchemeCardsSection,AiBenchAssistantCard}.jsx`、`frontend/src/styles/09-voice-center.css`、`docs/developer/frontend-behavior.md`。

### 新增「没听清，再说一遍」快速重说通道，跳过大模型直接复述上轮回答（2026-11-29）

- **现象**：激光机与排风扇环境嘈杂时经常听不清小智回答，说“没听清”或“再说一遍”仍要重新请求大模型，既多等 1～2 秒又可能改变原话。
- **根因与修复**：按内置语音技术书 n172：① `fast::is_repeat` 复用现有归一化并剥离标点与纯语气词，整句精确匹配“再说一遍 / 再说一次 / 重复一遍 / 你刚刚说啥 / 你刚才说什么 / 刚才说啥 / 你说什么 / 没听清 / 没听清楚 / 没听见”十种说法（不做包含匹配）；② 排在 `Turn::wait_release` 放行后执行（被作废轮次不播），当本会话上一轮有用户实际听到的语音时跳过大模型直接合成重说（按 n170 显示句规则发字幕），若上一轮被打断则无缝拼回已听到部分与没说出口部分且不念 `【被打断…】` 标记；本会话首句、上轮未出声、静音待机或正在放音乐时走原正常大模型流程；③ 会话历史照常记录本轮问答，同时跳过 `memory_history` 与长期记忆提取以防重复塞入同一段长回答。安全门禁与默认值不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `n172_fast_repeat_replays_completed_or_interrupted_answer_without_llm_or_markers_and_falls_back_when_empty_or_non_exact`、`n172_fast_repeat_waits_for_turn_gate_release_and_never_speaks_when_abandoned`、`n172_repeat_phrases_match_exact_whole_sentences_only` 与 `n172_repeat_text_joins_heard_and_unsaid_without_markers_and_skips_silent_turn`）。
- **关联**：`crates/moss-voice-server/src/fast.rs`、`crates/moss-voice-server/src/conversation.rs`、`crates/moss-voice-server/src/session/{heard,turn,lifecycle,listen,trace}.rs`、`crates/moss-voice-server/src/session.rs`。

### 修复小智屏幕底栏字幕频繁重置跑马灯导致滑动不流畅（说话单行尾部推进、回答按显示句下发）（2026-11-29）

- **现象**：用户说话超过一行或小智回答含多个逗号分句时，屏幕底部字幕每隔几百毫秒或一两秒就被重置回句首停顿，看不出连续滑动效果。
- **根因与修复**：按内置语音技术书 n170（细化 n145，不改合成切分、音频与协议）：① 说话期间实时识别 `stt` 按设备屏宽与字号估算单行容量（未知时按约 14 个汉字估值），只截取一行放得下的末尾片段随说话向前推进而不触发跑马灯，说完后再下发一次完整整句；② 回答期间 `sentence_start` 改为按“显示句”（到 `。！？` 或换行为止）下发——首段音频开播时下发该句已生成的全部文字，同一显示句后续逗号分句不再重发字幕（若首段开播时整句尚未生成完，仅允许在该句后续第一个分句开播时最多补发一次），新显示句照常切换；静音待机、音乐、提示语、`[预览]`/`[待电脑批准]` 及按合成分句记录的 `spoken` 均保持不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `n170_interim_stt_shows_only_single_line_tail_while_speaking_then_full_sentence_once_on_finish`、`n170_reply_subtitles_emit_once_per_display_sentence_with_at_most_one_catchup_and_keep_spoken_clauses` 与 `n170_display_sentence_tracker_groups_comma_clauses_and_caps_catchup_at_once`）；小智固件实机跑马灯滑动观感待连设备核验（`unverified`）。
- **关联**：`crates/moss-voice-server/src/session/{screen,listen,turn,playback}.rs`、`crates/moss-voice-server/src/{conversation.rs,audio/pump.rs}`、`crates/moss-voice-providers/src/text.rs`。

### 本地语音合成新增 MeloTTS 中英双语 VITS（单女声，适合念英文单词与型号）（2026-11-29）

- **现象**：现有轻量本地合成在朗读夹杂英文单词或模型型号（如“Monday”“Qwen3”）时发音不够自然，缺少专门的中英双语轻量 VITS 模型。
- **根因与修复**：按内置语音技术书 n169：① `local_models::CATALOG` 新增 `melo_tts_zh_en`（`Engine::Vits`，单女声按单音色处理、支持调语速），沿用现有发布镜像机制拉取 `tts-models/vits-melo-tts-zh_en.tar.bz2`（167.0 MB，实测核对 SHA-256 与 7 项必需文件/词典目录，`tts_voice_catalog` 同步登记音色元数据）；② `apps/moss-voice-local` 在 `TtsEngine::Vits` 分支复用现有协议，非 `moss.onnx` 目录直接加载真实 `model.onnx`（避开官方包内 133 字节 LFS 指针 `model.int8.onnx`）、`lexicon.txt`、`tokens.txt` 与 `phone.fst,date.fst,number.fst` 读法规则；前端直接出现在普通本地合成列表并支持下载、选用与试听，方案卡片、默认模型与安全门禁不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 与 `apps/moss-voice-local` 的 `cargo build` / `cargo test`（25 项）全部通过（覆盖 `melo_vits_tts_config_loads_direct_model_lexicon_and_plain_rule_fsts`、`every_tts_model_in_catalog_has_complete_voice_and_language_metadata`、`n169_melo_tts_maps_vits_engine_and_saves_single_speaker_in_local_settings` 及前端 `voiceState.test.mjs`）；已用真实模型在本机手动合成“今天是 Monday，用 Qwen3 模型”核对通过（耗时 447 ms，产出 2.95 秒 44.1 kHz 音频）。
- **关联**：`crates/moss-voice/src/{local_models,tts_voices}.rs`、`apps/moss-voice-local/src/main.rs`、`crates/moss-voice-host/src/builtin/local_runtime_tests.rs`、`frontend/src/voiceState/modelSources.js`。

### 本地语音识别新增流式 Paraformer（中英双语 int8，边说边出字）（2026-11-29）

- **现象**：本地流式识别此前只有流式 Zipformer（X-ASR），缺少小智官方免费入门配置同款思路的阿里 Paraformer 流式识别可选模型。
- **根因与修复**：按内置语音技术书 n168：① `local_models::CATALOG` 新增 `paraformer_streaming`（`Engine::StreamingParaformer`），从 sherpa-onnx 官方固定提交按需拉取 int8 权重三件套（`encoder.int8.onnx`、`decoder.int8.onnx`、`tokens.txt`，共 237.2 MB，逐文件 SHA-256 校验并支持 `hf-mirror` 自动回退，免下 1.05 GB 全量包）；② `moss-voice-local-proto` 升至协议 10 新增 `AsrEngine::StreamingParaformer`（复用现有流式识别帧协议），`apps/moss-voice-local` 接入 `OnlineParaformerModelConfig`（固定 `greedy_search` 并在收尾置 `is_final=1`），宿主与前端模型列表、热词显隐门禁及离线测评清单同步对齐，默认模型与安全门禁不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 与 `apps/moss-voice-local` 的 `cargo build` / `cargo test`（24 项）全部通过（覆盖 `streaming_paraformer_config_prefers_int8_sets_greedy_search_and_checks_files`、`n168_streaming_paraformer_maps_engine_and_saves_in_local_settings` 与前端 `voiceState.test.mjs`）；已用真实下载的 int8 模型在本机手动核对流式与整段识别通过。
- **关联**：`crates/moss-voice/src/local_models.rs`、`crates/moss-voice-local-proto/src/lib.rs`、`apps/moss-voice-local/src/main.rs`、`crates/moss-voice-host/src/builtin/conversation.rs`、`frontend/src/voiceState/{localModels,modelSources,aiBench}.js`、`scripts/voice-bench/asr-bench.mjs`。

### 云端语音合成新增微软 Edge 免费朗读（EdgeTTS 非官方接口，免密钥）（2026-11-29）

- **现象**：初次使用内置语音且尚未下载本地合成模型或购买付费语音服务时，缺少小智社区常用的免密钥入门合成选项。
- **根因与修复**：按内置语音技术书 n167：① 新增 `moss_voice_providers::edge::EdgeTts` 与 `ProviderKind::Edge`，按公开 Edge 朗读 WebSocket **非官方接口**携带 `TrustedClientToken` 与 `Sec-MS-GEC` v2 校验按句请求 SSML 音频；因 Edge 消费者端点以 1007 拒收裸 PCM，默认请求 `audio-24khz-48kbitrate-mono-mp3` 并用纯 Rust 库 `nanomp3`（`MIT OR Apache-2.0`）解码（同时支持原始 PCM 解码及 1007 自动回退），超时、断网或接口失效时返回明确错误并由现有本地备用合成自动接手；② 前端合成服务商下拉新增“微软 Edge（免费 · 非官方接口，可能随时失效）”，选中后隐藏密钥框、地址框与模型框，只显示 6 个常用中文音色下拉与语速，保存时保持 `KeyChange::Keep`（不读、不发、不删已存合成密钥，切回原服务商无需重填）。默认配置与安全门禁不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（回环假 WebSocket 服务端覆盖握手校验、SSML 转义、MP3/PCM 双解码与 1007 回退，`n167_edge_tts_keeps_existing_doubao_secret_across_switch_and_builds_conversation` 覆盖豆包 → Edge → 豆包往返保留密钥，`voiceState.test.mjs` 覆盖隐藏密钥框与音色下拉）；外层已对真实微软接口实测通过。
- **关联**：`crates/moss-voice-providers/src/edge.rs`、`crates/moss-voice-providers/src/edge/drm.rs`、`crates/moss-voice/src/{models,builtin}.rs`、`crates/moss-voice-host/src/builtin/{models,conversation,chain_test,tts_bench}.rs`、`frontend/src/{voiceState/sections.js,components/voice-builtin/BuiltinModelGroup.jsx}`、`THIRD_PARTY_NOTICES.md`。

### 云端大模型预设补入小智测速报告型号，选中时显示首字参考速度小字（2026-11-29）

- **现象**：配置云端大模型时，常用低延迟型号（如 `qwen3-8b`、`qwen-flash-2025-07-28`、`doubao-seed-2-0-mini-260215`）不在预设列表里需手抄名称，且选择模型时没有直观的首字响应速度参考。
- **根因与修复**：按内置语音技术书 n166：① 在现有服务商预设中，为阿里百炼/千问按量与 Token Plan 预设补齐 `qwen3-8b`、`qwen3.6-flash`、`qwen-flash-2025-07-28`，为火山方舟按量与套餐预设补入 `doubao-seed-2-0-mini-260215`（保留全部原有预设、不新增服务商、不改默认模型）；② 前端在 `XIAOZHI_LLM_FIRST_TOKEN_SECONDS` 单一常量维护小智官方测速报告 7 个型号首字耗时，云端大模型选中表内型号时在下拉框下方显示灰色小字“参考：小智测速报告首字约 X.XX 秒（广州联通 · 长提示词 · 非本机）”，不在表内不显示。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `n166_xiaozhi_bench_llm_presets_are_included_per_provider_without_changing_defaults` 与前端 `voiceState.test.mjs` 预设列表、7 个测速型号文案及 `BuiltinModelGroup` 显隐渲染断言）。
- **关联**：`crates/moss-voice/src/models.rs`、`frontend/src/voiceState/sections.js`、`frontend/src/components/voice-builtin/BuiltinModelGroup.jsx`、`docs/developer/frontend-behavior.md`。

### 语音中心本地模型顶部新增「一键套用方案」卡片，支持自动下载套用与单方案首音频测速（2026-11-29）

- **现象**：用户想尝试 EchoKit 全本地、Pipecat 语义判停或声网 TEN 流式判停等成熟搭配时，需要自己在多张本地模型表里逐个找模型下载再手动切换，也无法直观对比不同方案在自己电脑上的开口速度。
- **根因与修复**：按内置语音技术书 n165：① 在语音中心「本地模型（断网可用）」顶部新增 4 张方案卡片（「当前最稳 · MOSS 推荐」「全本地省钱 · 参考 EchoKit」「判停优先 · 参考 Pipecat」「TEN 风格 · 参考声网 TEN」），全部复用现有 `local_models.rs` 模型 ID，沿用当前大模型且不改五栏混搭行为；② 点「一键使用」自动下载缺失模型、实时显示“下载中 XX%”并在就绪后自动调用 `voice_local_save` 套用（已在用显示“使用中”并置灰，失败显示原因与「重试」）；③ `chain_test` 支持内存级 `local_override`，点「测一下」单测该卡首音频估算耗时并以一位小数缓存在浏览器本地（未下齐时提示先点一键使用下载）。默认值与安全门禁不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 与 `voice-center.browser.mjs` 浏览器交互测试通过（覆盖 `n165_chain_test_local_override_switches_combo_in_memory_and_validates_ids`、`voiceSchemeCards.test.mjs` 模型清单对齐与四态按钮/实测文案单测，以及浏览器点击一键使用触发下载与自动保存请求）；真实模型下载与真机实测速度待本机联网跑通验证（`unverified`）。
- **关联**：`frontend/src/voiceState/schemeCards.js`、`frontend/src/components/voice-builtin/{SchemeCardsSection,LocalModelsGroup}.jsx`、`frontend/src/styles/09-voice-center.css`、`crates/moss-voice-host/src/builtin/chain_test.rs`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 常连待机时计时提醒和加工结果直接说出来（官方固件 2.5.0 起的 notify），新增“念错的词改读法”（2026-11-29）

- **现象**：常连模式下小智待机（没开语音通道）时，到点的计时提醒、加工结束和 Agent 任务结束只能弹屏幕提示、响一声，听不到内容；合成把 G-code、MOSS 等词念错时没有办法只改念法。
- **根因与修复**：按内置语音技术书 n163 / n164：① 常连待机时后台合成通知、打成单声道 Ogg Opus 暂存（`GET /xiaozhi/notify/{token}.ogg`，随机令牌、单台、2 分钟过期），设备固件 ≥ 2.5.0 时下发 `{"type":"notify","audio_url","subtitles"}`；固件更旧、合成失败、或设备 8 秒内没来取音频，都改发原来的屏幕提示；Agent 只有完成 / 失败 / 已停止才出声，进度仍只上屏。② 新设置 `custom_tts_readings`（每行“原文=读法”，最多 64 条，单侧 32 字，不能改写“急停”），一遍扫描取最长匹配，只改交给合成的文字，字幕、对话记录与上下文保持原文；保存后重启内置服务生效。`DeviceRegistry` 新增默认方法 `device_firmware_version`。不是接口破坏性变更。
- **验证**：在隔离工作树跑 `--finish`；新增 `n163_standby_timer_is_spoken_through_notify_and_falls_back_when_audio_is_not_fetched`、`n163_old_firmware_or_failed_synthesis_keeps_the_standby_alert`、`n163_ogg_opus_has_valid_headers_and_decodes_back_to_the_same_length`、`n164_tts_readings_change_only_what_is_spoken` 等，前端 `voiceState.test.mjs` 读音纠正用例；未实机验证固件播放 Ogg 与真实合成的读法。
- **关联**：`crates/moss-voice-server/src/{notify_audio.rs,session/notify.rs,session/lifecycle.rs,session/job_watch.rs,conversation.rs}`（`apply_tts_readings`、`notice_pcm`）、`crates/moss-xiaozhi-proto/src/message.rs`（`ServerMessage::Notify`）、`crates/moss-voice/src/settings.rs`（`normalize_tts_readings`）、`crates/moss-voice-host/src/builtin/{devices,models,conversation}.rs`、`frontend/src/components/voice-builtin/ExperienceGroup.jsx`。

### 对话大模型首个输出（含思考内容）限制 8 秒超时兜底，新增放行后 1.5 秒“嗯，我想一下”等待提示语与热开关（2026-11-29）

- **现象**：对话时大模型若完全无响应会沉默干等满 30 秒空闲超时才报错；用户说完放行后模型思考超过一两秒时小智全程静音，听不出是否收到。
- **根因与修复**：按内置语音技术书 n162：① `OpenAiLlm` 对话请求单独设 8 秒首个输出（含 `<think>`、`reasoning_content` / `reasoning` 思考内容、正文与工具调用增量）超时上限，出现任意首个增量即解除并恢复 30 秒流式间隔（推理模型持续思考不误判、思考内容不播报，其他超时与默认模型不变）；8 秒完全无输出时若已有备用大模型（Colab 接管且保存了云端大模型）则切换重试一次，否则诊断记“大模型 8 秒没回应”、播报“网络有点慢，这次没想出来，你再说一遍吧”并以 `outcome: "failed"` 收尾；② `Turn::wait_release` 放行后 1.5 秒仍无回复音频时，从固定话术预合成缓存播一次“嗯，我想一下”（抢跑未放行、已作废、已播工具提示语、放歌或静音待机时不播）；③ 语音中心「模型 › 对话体验」新增默认开启的「等待时先说一句“嗯，我想一下”」热开关（`wait_cue`），切换立即生效、无需重启服务。安全门禁不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（覆盖 `<think>` 与 `reasoning_content` 持续思考超 10 秒不超时且不播思考内容、8 秒完全无输出触发超时并切备用或以 `outcome: "failed"` 收尾、放行后 1.5 秒等待提示语单次触发与互斥、`wait_cue` 热生效及前端 `voiceState.test.mjs`）；真小智实机听感待连接设备核验（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/{lib.rs,openai.rs}`、`crates/moss-voice/src/settings.rs`、`crates/moss-voice-server/src/{conversation.rs,lib.rs,session.rs,session/{turn,playback,trace}.rs,state.rs}`、`crates/moss-voice-host/src/builtin/{conversation,models}.rs`、`frontend/src/{voiceState/{localModels,settings}.js,components/voice-builtin/ExperienceGroup.jsx}`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 设备信息显示小智最低剩余内存，拍照失败先提示内存原因，带摄像头的设备推自定义唤醒词前提醒（2026-11-29）

- **现象**：设备信息的“Flash / PSRAM”里 PSRAM 永远显示“—”（固件根本不上报 PSRAM 大小）；拍照失败一律提示“检查摄像头排线或供电”，而最常见的原因是自定义唤醒词把内存占满；推送自定义唤醒词时也没有提醒。
- **根因与修复**：按内置语音技术书 n161：① 设备信息改显示 `minimum_free_heap_size`（开机以来最低剩余内存，内部内存与 PSRAM 合计）；拍照失败与点“刷新信息”后，向设备 user-only 工具 `self.get_system_info` 再读一次，回包须是完整系统信息 JSON 才覆盖信息快照；② `Failed to capture photo` 的提示改为先讲内存不够与「恢复“你好小智”」入口，再讲排线供电；③ `voice_wakeword_status` 设备项新增 `camera`，带摄像头的设备推自定义唤醒词时确认框说明多占约 2.5 MB、可能拍不了照。不是接口破坏性变更。
- **验证**：在隔离工作树跑 `moss-voice-server` 的 `desktop_camera_capture_works_without_vision_provider_and_surfaces_errors`（失败提示与读系统信息写快照）、`system_info_snapshot_accepts_only_complete_system_info_json`，前端 `voiceState.test.mjs` 65 项与浏览器测试推送确认框用例；未实机验证设备回包与内存读数。
- **关联**：`crates/moss-voice-server/src/session/device.rs`（`request_system_info`、`system_info_json`、`CAPTURE_FAILED_HINT`）、`crates/moss-voice-host/src/builtin/wakeword.rs`（`wakeword_status`）、`frontend/src/voiceState/devices.js`、`frontend/src/components/VoiceWakeWordCard.jsx`。

### 自定义唤醒词改用更省内存的 MultiNet7，给带摄像头的小智腾出拍照内存（2026-11-29）

- **现象**：带摄像头的小智推送自定义唤醒词（如“MOSS”）后点“抓拍一张”失败（`Failed to capture photo`），恢复“你好小智”才能拍；原因是 MultiNet6 运行时约占 4100 KB PSRAM，“你好小智”的 WakeNet9 只占约 324 KB，拍照时临时申请的画面与编码缓冲就不够了。
- **根因与修复**：按内置语音技术书 n160，所有设备的自定义唤醒词资源包把 `mn6_cn` 换成乐鑫 MultiNet7 中文模型 `mn7_cn`（乐鑫实测约 2920 KB，省约 1.2 MB；资源包 3.70 → 2.68 MB）；固件按 `mn` 前缀 + `cn` 语言选模型（ESP-SR 1.6.0 起有中文 MultiNet7，固件 2.0.2 用 2.1.5），拼音词表与命令词表与 MultiNet6 逐字节相同，保存契约、校验与界面不变。已推过旧版的设备不会自动更新，需手动重推一次；不是接口破坏性变更。
- **验证**：`moss-xiaozhi-display` 26 项单测通过，`n61_vendored_esp_sr_models_are_byte_exact` 核对 mn7 文件 SHA-256（与生成器与 esp-sr master 一致），`n61_package_matches_the_official_generator_byte_for_byte` 参考值由官方生成器脚本复算（同脚本先复现旧 mn6 参考值）；未实机验证 MultiNet7 唤醒率与拍照是否恢复。
- **关联**：`crates/moss-xiaozhi-display/src/wake_pack.rs`（`srmodels_for`、`pinyin_syllables`）、`wake_pack/tests.rs`、`assets/esp-sr/mn7_cn/`、`THIRD_PARTY_NOTICES.md`。

### 统一语音链路“说完到出声”测速、近期中位数/P90 汇总与全链路试跑首音频估算（2026-11-29）

- **现象**：每轮对话虽记录了 18 个阶段时刻，但缺少统一的“用户说完 → 设备开始出声”单一耗时指标与近期统计汇总；全链路五步连贯试跑只给串行整段总耗时，无法反映首句首包出声速度。
- **根因与修复**：按内置语音技术书 n159：① 新增 `compute_voice_to_voice_ms` 计算单轮 `voice_to_voice_ms`（起点为 VAD 判停 `vad_end` / `speech_end`，终点为首帧下发 `first_audio_frame`；被忽略、合成失败、静音待机、纯文字直通及打断前未出声轮次记 `null` 而非 `0`），写入 `TurnTiming`、`TurnDebugTrace`（`#[serde(default)]`）、SQLite schema v23 `voice_chat_logs` 与过程记录；② `voice_builtin_status` 新增最近 20 个有效轮次汇总 `latency_summary{window, sample_count, latest_ms, median_ms, p90_ms}`；③ `chain_test` 额外给出 `first_audio_ms`（识别 + 大模型首句 + 合成首块或整句耗时）；④ 前端统一一位小数大白话展示，仅在语音服务折叠摘要显示“小智开口约 X.X 秒”，单轮显示“说完到出声 X.X 秒”，试跑显示“首音频约 X.X 秒（估算）”。安全门禁与默认值不变。
- **验证**：`node scripts/verify.mjs --affected --fmt-write` 通过（含 `voice_to_voice_ms_computation_and_recent_20_median_p90_summary`、`voice_to_voice_ms_is_recorded_across_timings_debug_traces_and_process_trace_and_null_when_silent`、schema v23 往返单测、`chain_test_runs_five_steps_end_to_end_and_reports_exact_failing_stage` 流式与非流式 `first_audio_ms` 断言，以及前端 `voiceDiagnostics.test.mjs` / `voiceState.test.mjs` 文案与 SSR 渲染单测）；真小智实机对话延迟体验待连接设备核验（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{state.rs,lib.rs,session.rs,session/{listen,input,playback,turn,lifecycle,trace}.rs}`、`crates/moss-voice-host/src/builtin/{chain_test,status,devices}.rs`、`crates/laser-runtime/src/db/{mod,migrate,voice}.rs`、`frontend/src/voiceState/{diagnostics,pipelineTest}.js`、`frontend/src/components/voice-builtin/{LiveDebugTraces,BuiltinServicePanel,BuiltinModelGroups}.jsx`、`docs/developer/{api-contracts,frontend-behavior,db-schema}.md`。

### 修复整轮合成失败假装“正常播完”并污染记忆、补齐半句停顿防抢话与无声回放判定（2026-11-29）

- **现象**：整轮合成全部失败且 0 帧播出时，对话记录仍显示绿标“完成/正常播完”、隐藏空的播报行，还把用户没听见的话写进上下文与长期记忆，且多句失败时每句重复发 `tts:stop`；“激光机现在是…”这类半句停顿只等 400 ms 被截断抢跑；回归集 `no_reply` 用例只要生成了文字就可能被回放误判为通过。
- **根因与修复**：按内置语音技术书 n158：① `session/turn.rs` 对非静音待机、有回复文本但因合成失败 0 帧播出的轮次记 `outcome: "tts_failed"`（`合成失败未出声`），跳过写入未播出的回复话术与长期记忆（保留已执行工具记录以防重复执行），并将多句 `TextReply` 合并在轮末/切歌/打断时成对发一次 `tts:stop`；`LiveDebugTraces.jsx` 显式展示 `实际播报：未播出声音`（排除正常点歌与中途打断）；② `fast.rs` 未说完词表补入 `现在是` / `目前是` / `当前是` / `到底是` 等半句停顿词（等待延至 1300 ms）；③ `regression-replay.mjs` 对 `no_reply` 强制校验真实语音帧输出，且不应答用例兼容服务端真实 `ignored` / `not_for_me` 终态。安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（含 `n158_all_tts_sentences_failing_marks_tts_failed_and_skips_history_and_memory`、`completeness_only_trusts_clear_endings`、`regression-replay.test.mjs`、`voiceDiagnostics.test.mjs` 与 `voice-center.browser.mjs` 浏览器交互断言及桌面端快更）；真小智在线数字注入回放待连接设备验收（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{fast.rs,session/turn.rs,session/input.rs,session/trace.rs}`、`frontend/src/voiceState/diagnostics.js`、`frontend/src/components/voice-builtin/LiveDebugTraces.jsx`、`scripts/voice-bench/regression-replay.mjs`、`docs/integration/revisions/native-voice-spec.md`。

### 加载本地模型前先看内存、慢电脑自动放宽超时、Laya 显卡起不来改用 CPU（2026-11-29）

- **现象**：内存小的电脑上加载装不下的本地模型会长时间换页后才失败、报错看不出原因；只能用 CPU 或内存吃紧的电脑上，固定超时会在模型快加载完时把进程杀掉；Laya 在小显存或驱动不兼容的 CUDA / MPS 上起不来时只会等满 28 秒报超时。
- **根因与修复**：按内置语音技术书 n157：新增 `moss-process::sysmem` 跨平台读取物理内存，加载 Qwen3-TTS、声音克隆、OneJev、本地视觉前估算所需内存，总量不够直接说明原因（随即走备用合成或普通回答），可用偏少则放宽超时；各推理进程超时按“CPU、内存吃紧各加一档、封顶 3 倍”自适应；Laya 进程在 GPU 上就绪前退出时自动改用 CPU 重起，CPU 等待放宽到 56 秒。Windows 强制独显保持不变（选卡时已按剩余显存扣除 WebView 占用）。
- **验证**：`moss-process` 新增内存分类、`/proc/meminfo` 与 `vm_stat` 解析、本机读数合理性测试，并在 Windows / Linux 目标上编译与 clippy 通过；`moss-voice` 新增内存检查测试（稀疏文件模拟超大模型）；`speech_cpp` 新增“只有 CPU”判定测试；`verify.mjs --finish` 通过。Laya GPU→CPU 重起没有可在 CI 运行的假推理进程，未做自动化测试；不同内存与显卡组合的真机未逐一实测（`unverified`）。
- **关联**：`crates/moss-process/src/sysmem.rs`、`crates/moss-voice-providers/src/{speech_cpp,audio_cpp}.rs`、`crates/moss-voice/src/{onejev.rs::llama_memory_factor,onejev/gateway.rs,local_vision.rs}`、`crates/moss-voice-host/src/builtin/laya_jev.rs::spawn_laya_serve`、`docs/developer/architecture.md`。

### 本地语音合成、声音克隆、本地大模型与视觉换到不同电脑也能起来：显卡不合适自动换设备或改用 CPU，合成起不来改用备用音色（2026-11-29）

- **现象**：显卡、显存、驱动不合适的电脑（小显存独显、双显卡、虚拟机或远程桌面、老显卡）上，Qwen3-TTS / 声音克隆启动失败会让整个内置语音起不来；声音克隆选设备不看显存、失败不换设备，探测还可能卡住落到核显；本地大模型与视觉在小显存独显上把全部层放显存、失败不改 CPU。
- **根因与修复**：按内置语音技术书 n156：① 本地主合成启动失败或推理程序缺失时改用备用本地合成继续启动，语音中心显示降级提示；② 声音克隆按“手动指定 → 显存够用的独显 → 其余 GPU → CPU”逐个尝试，报错写明设备与可能原因，修复探测先等退出再读输出导致的卡死；③ OneJev 与本地视觉 GPU 启动失败自动以 `-ngl 0` 改用 CPU，CPU 加载超时放宽一倍。默认值与安全门禁不变。
- **验证**：新增 `n156_local_primary_tts_start_failure_promotes_fallback_instead_of_blocking_voice`、`audiocpp_device_candidates_adapt_to_dual_gpu_small_vram_and_bad_output`、`audiocpp_attempt_plan_always_ends_with_cpu`；`verify.mjs --finish` 通过。llama-server 的 GPU→CPU 重起与 audio.cpp 逐设备启动循环没有可在 CI 运行的假推理程序，未做自动化测试；不同显卡组合的真机未逐一实测（`unverified`）。
- **关联**：`crates/moss-voice-host/src/builtin/conversation.rs::promote_fallback_if_primary_failed`、`crates/moss-voice-providers/src/audio_cpp.rs::{plan_audiocpp_attempts,audiocpp_device_candidates,probe_audiocpp_devices}`、`crates/moss-voice/src/onejev/gateway.rs`、`crates/moss-voice/src/local_vision.rs::launch`。

### Qwen3-TTS 推理设备改为逐个尝试，独显起不来自动退回默认，适配不同电脑（2026-11-29）

- **现象**：上一条修复只要探测到独显就强制指定，独显显存不够（如 2 GB 小显存独显）或驱动异常的电脑上本地合成会直接启动失败、全程不出声，比修复前更糟。
- **根因与修复**：按内置语音技术书 n155 改为设备计划 `DevicePlan`：手动指定 → 剩余显存够用的独显（按剩余显存从大到小，明显装不下的跳过）→ 默认 `auto`；任一设备启动失败自动换下一个并写入过程记录，成功的设备在自愈重启时沿用；全部失败才报错。`speech devices` 探测改为先 `kill` 再 `wait`，不会卡住启动。默认值与安全门禁不变。
- **验证**：`moss-voice-providers` `speech_cpp` 单测 10 项通过（新增设备候选适配 6 类机器、独显失败退回 auto 且自愈沿用、全部失败才报错）；`verify.mjs --finish` 通过；不同显卡组合的真机未逐一实测（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/speech_cpp.rs::{DevicePlan,plan_speech_devices,speech_device_candidates,start_with_device_fallback}`。

### 修复双显卡下 Qwen3-TTS 误用核显超时失声，补齐推理进程自愈重启与本地备用合成兜底（2026-11-29）

- **现象**：在核显 + 独显 Windows 机器上启用本地 `Qwen3-TTS 1.7B` 后，小智仅“我在”“好的，再见”等缓存短句有声，正常对话轮次文字回复已生成但 `frames_sent: 0`、全程不出声。
- **根因与修复**：按内置语音技术书 n154：`speech.cpp` 默认落在 `Vulkan0`（`igpu`）导致启动预合成第 3 句超 60 秒被杀，且杀后既不自动重拉子进程、主用本地合成时又未挂备用兜底。① `speech_cpp` 启动前解析 `speech devices`（支持 `MOSS_SPEECH_CPP_DEVICE`），有独立显卡（`gpu`，如 `Vulkan1`）时自动指定 `--device <name>`，仅核显时保持默认 `auto`；② 单句合成改为 60 秒空闲续期（`chunk`/`progress` 刷新）+ 180 秒硬上限，意外退出或超时回收后下一句自动重启 `speech worker`（宿主 `terminate` 后不复活）；③ 主用本地合成时惰性挂载排除自身、优先轻量 ONNX（Kokoro / VITS）的本地备用合成兜底。安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（含 `speech_cpp` 独显选择与进程自愈单测、`moss-voice-host` 本地主合成兜底候选排序单测）；Windows 双显卡真机实测 `speech worker` 自动命中 `Vulkan1`（加载由 23.2s 降至 1.53s、首块 83ms），回归集 2 条 `--asr-only` 离线识别核查通过；待用户开启调试注入并连接小智完成端到端回放（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/speech_cpp.rs`、`crates/moss-voice-host/src/builtin/{conversation,models,tts_bench}.rs`、`docs/integration/revisions/native-voice-spec.md`。

### 修复 Windows 双显卡高刷大屏下核显抢占、滚动大卡片模糊失效与光标聚光重绘导致的滚动掉帧（2026-11-29）

- **现象**：Windows 双显卡高刷屏（如 `2560×1600 @ 240Hz`）上打开桌面端滚动页面或移动鼠标时仍明显掉帧：`msedgewebview2.exe` 默认落在共享显存核显上与系统合成器争抢带宽，随页面滚动的大卡片每动 1 像素仍相对固定背景重算整屏模糊，且鼠标滑过卡片触发数百子节点样式级联重算与遮罩重绘。
- **根因与修复**：按融合技术书 r85：① `tauri.conf.json` 主窗口新增 `additionalBrowserArgs` 开启 `--force-high-performance-gpu`（保留 wry 默认禁用的三项特性），`CyberBackground.jsx` 去掉 `powerPreference: "low-power"`、将 `1.15` 倍饱和度并入半分辨率着色器并在滚动暂停期停掉 `rAF` 空转；② 保留吸顶顶栏、下拉菜单、固定浮层与弹窗的真毛玻璃，去掉随页面滚动的 `.hud-card`、`.bottom-drawer`、画板侧卡、`.twin-mode-tabs` 与全高侧栏 `.ob-side` 的 `backdrop-filter`（渲染预算收紧至 19 条）；③ 为 `--mx`/`--my` 声明 `@property { inherits: false; }`，滚动期间暂停 `spotlight.js` 与卡片聚光伪元素遮罩重绘。激光与语音安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（分层与仓库规范、脚本单测 123 项、全工作区 Rust clippy / 单测、前端 ESLint / 单测 453 项［含新增 `spotlight.test.mjs` 与 `renderBudget.test.mjs` 流式卡片禁模糊、聚光禁继承及独显参数门禁］、生产构建、浏览器交互测试 20 项及 macOS 桌面快更）；Windows 双显卡真机待推送后拉取复测（`unverified`）。
- **关联**：`apps/desktop/src-tauri/tauri.conf.json`、`frontend/src/components/CyberBackground.jsx`、`frontend/src/spotlight.js`、`frontend/src/styles/{01-base,04-draw-workspace,05-console,06-shell,07-pages,11-twin}.css`、`frontend/tests/{renderBudget,cyberBackground,spotlight}.test.mjs`、`docs/integration/revisions/fusion-technical-spec.md`。

### “这轮有问题”新增 3 种预设类型，只写一句原话也能自动归类，对不上的显示原话摘要（2026-11-29）

- **现象**：问题类型只有 6 种，“反应太慢”“插话打断不了”“不该回却回了”这类常见问题只能记成“其他”，标签也看不出具体是什么问题。
- **根因与修复**：按内置语音技术书 n153 新增 `false_trigger` / `too_slow` / `cannot_interrupt`（自动补“不应回答”或时延上限 3000 ms）；不选类型时按原话本地关键词自动归类（`inferIssueTypeFromNote`，可改），都对不上记为“其他”，胶囊、保存提示与回放报告显示原话摘要。契约新增 3 个枚举值，旧值不变。
- **验证**：新增 `frontend/tests/traceIssueTypes.test.mjs`（前后端与回放脚本清单一致、12 句原话归类、摘要）；`voice-center.browser.mjs` 覆盖原话自动归类、换类型撤回自动值、“其他”显示原话；`moss-voice-host` 用例覆盖 3 个新类型落盘；`regression-replay.test.mjs` 覆盖报告标签；`verify.mjs --finish` 通过。
- **关联**：`frontend/src/voiceState/aiBench.js::{TRACE_ISSUE_TYPES,inferIssueTypeFromNote,traceIssueDisplayLabel}`、`frontend/src/components/voice-builtin/LiveDebugTraces.jsx::applyIssueType`、`crates/moss-voice-host/src/builtin/asr_corpus.rs::VALID_ISSUE_TYPES`、`scripts/voice-bench/regression-replay.mjs::issueTypeLabel`。

### “这轮有问题”不再默认记成“识别错了”，新增「没出声 / 没回应」类型（2026-11-29）

- **现象**：在对话记录里点“这轮有问题”只写了“小智不出声”就保存，结果被记成“问题：识别错了 · 已入回归集”，回归集分类与 AI 排查方向都错了。
- **根因与修复**：表单打开时默认选中“识别错了”（内置语音技术书 n152）。改为不预选、未选类型不能保存；新增 `issue_type: "no_reply"`「没出声 / 没回应」（后端 `VALID_ISSUE_TYPES`、回放脚本标签、前端类型清单与排查提示词同步），选它时自动把“是否应答”设为应该回答，回放能检查该回答却没回答。契约新增枚举值，旧值不变。
- **验证**：`moss-voice-host` 用例 `n151_trace_issue_mark_auto_regression_unmark_path_safety_and_diagnostics_strip` 覆盖 `no_reply` 落盘；`voice-center.browser.mjs` 断言不预选、未选置灰、选没出声自动应答并以 `no_reply` 提交（旧组件下该断言失败）；`verify.mjs --finish` 通过。
- **关联**：`frontend/src/components/voice-builtin/LiveDebugTraces.jsx`、`frontend/src/voiceState/aiBench.js::TRACE_ISSUE_TYPES`、`crates/moss-voice-host/src/builtin/asr_corpus.rs::VALID_ISSUE_TYPES`、`scripts/voice-bench/regression-replay.mjs::ISSUE_TYPE_LABELS`。

### 新增前端渲染预算门禁，毛玻璃与逐帧重绘动画不再随提交悄悄累积（2026-11-29）

- **现象**：滚动卡顿是逐次提交累积出来的：`backdrop-filter` 规则涨到 45 条、首页可见模糊图层从 12 个涨到 30 个，加工中进度条的 `box-shadow` 呼吸动画每帧重绘，此前没有任何检查能发现。
- **根因与修复**：新增 `frontend/tests/renderBudget.test.mjs`（融合技术书 r84）：`backdrop-filter` 规则上限 25 条（顺带去掉近不透明吸顶条 `.voice-mix-bar` 的模糊）、成批小元素不得单独毛玻璃、无限动画只许 `transform` / `opacity`、全屏层禁实时 SVG 滤镜与混合模式、全局滚轮 / 触摸监听必须 passive、背景限帧不高于 30 fps；进度条呼吸改为伪元素静态光晕 + `opacity`，删除死代码 `mossEyePulse`。
- **验证**：新测试 6 项在当前代码通过，对 `eaefd12` 回跑 5 项失败（能拦住本次回归）；`verify.mjs --finish` 通过：前端单测 449 项、ESLint、生产构建、浏览器交互测试 20/20、本机桌面程序已快更；Windows 核显高刷屏实机未复测。
- **关联**：`frontend/tests/renderBudget.test.mjs`、`frontend/src/styles/{01-base,05-console}.css`、`docs/developer/standards.md`。

### 优化滚动与待机渲染性能：清理卡片内嵌重复毛玻璃、静态化噪点层、滚动暂停动态背景并消除机械眼主线程重排（2026-11-29）

- **现象**：在核显与高刷屏设备上滚动工作台、材料实验室与语音中心时掉帧明显（全页多层嵌套 `backdrop-filter` 叠加动态 WebGL 背景与实时 SVG `<feTurbulence>` `overlay` 混合），且静止待机时左上角 `MossEye` 在 SVG 子节点上执行 `transform` 动画持续触发主线程 `Layout`。
- **根因与修复**：按融合技术书 r83（保留顶栏、侧栏、主卡片与弹窗的曜石毛玻璃观感）：① 移除卡片内部按钮、芯片、表格、语音折叠块与数字孪生指标格等二级嵌套 `backdrop-filter`，常驻外表面模糊半径收紧至 `11–12px`；② `.cyber-noise-overlay` 改为 `64×64` 静态透明噪点贴图平铺（去掉实时 `feTurbulence` 与 `mix-blend-mode: overlay`），`CyberBackground` 限帧调至约 30 fps 并在滚动期间暂停重绘、停滚 `150ms` 后扣除暂停时长续播；③ `MossEye` 光晕呼吸、离线 `z` 漂浮与逐帧切换改挂在 HTML `<span>` 合成器层上。业务与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（含静态规范、脚本单测、前端 ESLint / 单测 / 生产构建、20 项 Playwright 浏览器交互测试与本机桌面端快更）；CDP 实测首页与语音中心静止 1 秒主线程 `LayoutCount` 均为 `0`，工作台可见毛玻璃层由 24 个降至 8 个外表面，截图复核观感一致；Windows 核显 240Hz 实机待拉取复测（`unverified`）。
- **关联**：`frontend/src/components/{CyberBackground,MossEye}.jsx`、`frontend/src/styles/{01-base,02-controls,04-draw-workspace,05-console,06-shell,07-pages,09-voice-center,10-component-inline,11-twin,12-job-dock-moss-eye}.css`、`frontend/tests/cyberBackground.test.mjs`、`docs/integration/revisions/fusion-technical-spec.md`。

### 新增“真实对话 → 标问题 → 回放验证”回归闭环，「AI 联调与测试」主区收敛为两个入口（2026-11-29）

- **现象**：用户平时真人对话最能暴露问题，但出过的问题没法固化，AI 改完也没法用同一段声音验证；联调区按钮与素材选项多，主流程不清楚。
- **根因与修复**：按内置语音技术书 n151：「对话记录与排障」有原始录音的轮次可标“这轮有问题”（类型、期望说明，可选正确文字 / 应调用工具 / 是否应答 / 时延上限，存过程记录标注，主窗口 ACL，诊断包剥离），标记即把原始录音与期望写入 `<runtime>/voice-bench/regression/<case-id>/`；新增 `scripts/voice-bench/regression-replay.mjs` 在测试时间窗内经 `inject-audio` 回放并按文字 / 工具 / 应答 / 时延判定，`--asr-only` 无需在线设备；新增提示词“分析我标记的真实对话”“回放回归集”，联调区主区只留这两个入口与必要状态，外放全链路、网上真人语音、13 句录音台、合成横评收进默认折叠的“高级”。门禁不变。
- **验证**：`node scripts/verify.mjs --finish`（隔离 worktree，含浏览器测试）通过；新增标注扩字段与 ACL、回归集路径安全、回放判定、时间窗外不注入、`--asr-only` 与界面布局测试。真机数字注入回放未实机验证。
- **关联**：`crates/moss-voice-host/src/builtin/{asr_corpus,status}.rs`、`scripts/voice-bench/regression-replay.mjs`、`frontend/src/voiceState/aiBench.js`、`frontend/src/components/voice-builtin/{LiveDebugTraces,AiBenchAssistantCard,BenchRecordingsSection}.jsx`。

### 修复材料库底部按钮截断、语音服务地址栏挤碎、吸顶标签栏透字与数字孪生参数标题省略等界面排版问题（2026-11-29）

- **现象**：标准桌面三列布局下「材料实验室 › 材料参数」修改参数后，底部第三个『还原修改』按钮被卡片右边框截掉一半；「语音中心 › 服务」把两条完整 OTA 网址与三个按钮塞进单行导致文字与网址被挤碎断行；长页面滚动时吸顶子标签栏底色过透且挡住跳转锚点；「数字孪生」参数框标题与数字框同排导致标题被截为省略号；窄窗下语音状态条徽章竖向折字并伴随轻微横向溢出。
- **根因与修复**：`.lab-row-8` 允许自动换行（`flex-wrap: wrap`），窄卡片下第三按钮自动落至次行铺满；`BuiltinServicePanel` 将固定 `moss.local` 地址与备用局域网 IP 拆分为 `.voice-ota-list` 上下两行独立展示；`.voice-pagetabs` 提高吸顶背景不透明度并为页内锚点补齐双吸顶 `scroll-margin-top`，`.voice-page` 补 `min-width: 0` 消除窄窗溢出；`label.twin-metric-box` 改为标题占首行全宽、滑杆与数值框并排次行（总高度不变）；`.moss-twin-state-pill` 与来源徽章设 `white-space: nowrap` 防窄窗竖排，并为 `findPeerCloudSource` 补齐 `peer.url` 空值兜底。功能与安全门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（含静态规范、工作区测试、前端单测与打包、浏览器交互测试、回环 E2E 与桌面端快更），并在 `1440×900`、`1280×760` 与 `390×844` 视口实跑截图核对通过；未连接真机硬件（`PASS`，纯界面样式与状态兜底）。
- **关联**：`frontend/src/components/voice-builtin/BuiltinServicePanel.jsx`、`frontend/src/voiceState/sections.js`、`frontend/src/styles/{09-voice-center,10-component-inline,11-twin,12-job-dock-moss-eye}.css`、`frontend/tests/uiPolishB.test.mjs`。

### 修复语音链路审查发现的问题：两次测试之间点“立即结束测试”无效、计时提醒播不出来、本地兜底回不到所选模型等（2026-11-29）

- **现象**：两个测试时间窗之间点“立即结束测试”不留记录，脚本照样重开继续外放；自动聆听下计时提醒一直等、刚开口就被紧随的 `listen start` 打断且丢失无记录；本地兜底固定到后面的候选后回不到用户所选模型；计时器上限全局计数；服务重启丢提醒无记录；一次限流后整条常连不再预取；调试合成 `primary` 别名可悄悄走付费云端；唤醒录音在时间窗打开前外放会形成一轮未上锁对话；三端“需重录”文字规范化不一致。
- **根因与修复**：按内置语音技术书 n150：无窗口时“立即结束测试”也写入 `user_stopped`，之后开窗返回 403，须重新打开联调开关才解除；新增离线预置时间窗（指定设备 120 秒、任意下一台 60 秒一次），会话 `hello` 前即上锁，脚本先开窗再外放唤醒；计时提醒自动聆听安静期可播、播报不被紧随 `listen start` 打断、首帧发出前不出队并有限重试、WebSocket 关闭前改发屏幕提示；兜底整句失败回绕到候选 0；计时器按设备限 5 个，停机逐条记未播提醒；限流停预取 180 秒冷却后恢复；`primary` 解析到付费云端时拒绝；三端统一文字规范化规则。审批、TurnGate 与 `sim_guard` 不变。
- **验证**：`node scripts/verify.mjs --finish` 通过；新增无窗口结束不可重开、预置上锁、自动聆听提醒播报与重试、兜底回绕、按设备上限、限流冷却、`primary` 拦截与跨端规范化一致测试。计时提醒在真机上的播报与关闭前屏幕提示时长未实机验证。
- **关联**：`crates/moss-voice-server/src/{debug_api,lib,timer,conversation}.rs`、`crates/moss-voice-server/src/session/{connect,input,lifecycle,listen,playback,turn}.rs`、`crates/moss-voice-host/src/builtin/{conversation,tts_bench,bench_recordings}.rs`、`scripts/voice-bench/{xiaozhi-e2e,live-xiaozhi-debug,asr-bench}.mjs`。

### 清退旧版独立“识别语料”重复存储、未接生产的沙箱/固件实验夹具与早期 Python 数据搬家工具（2026-11-28）

- **现象**：「识别语料」试听与改错并入「对话记录与排障」后，前端无入口的 `VoiceAsrCorpusCard` 与后台 `<runtime>/asr-corpus/` 双轨录音存储仍残留逾两千行代码；未接正式版的 Agent 容器/假模型代理与旧固件签名下载实验夹具、以及早期导入 Python 版数据的 `moss-host migrate` 子命令长期空置。
- **根因与修复**：按融合技术书 r82 与内置语音技术书 n149（保留 Claude Code / Codex、智能家居与声纹识别三项功能不动）：① 删除 `VoiceAsrCorpusCard.jsx`、`asrCorpus.js`、`moss-voice-server::asr_corpus` 与 `BuiltinLocal::asr_corpus_*` 设置（旧 `settings.json` 静默忽略），`voice_asr_corpus_manage` 收敛为 `LiveDebugTraces` 使用的 `set_process_trace`、`trace_audio`、`trace_label`（主窗口 ACL 与诊断包剥离不变）；② 删除未接生产的 `moss-agent::{docker_plan, model_proxy}`、`scripts/agent-sandbox/`、`firmware/download_mock.rs` 与 `authenticated-download-*` 候选稿；③ 删除 `laser_runtime::migration` 与 `moss-host migrate` 子命令（**破坏性变更**：移除 `moss-host migrate` CLI，现行版本仅走 SQLite `schema_version` 自动迁移）。
- **验证**：`node scripts/verify.mjs --finish` 通过（含全工作区 clippy/单测、前端 lint/单测/构建、Playwright 浏览器交互、回环 E2E 与本机桌面快更）；更新 `process_trace_prefixed_wav_pairs_with_trace_audio_label_and_excludes_from_diagnostics` 与联调单测回归；真小智声学实机未验证（`unverified`）。
- **关联**：`apps/moss-host/src/main.rs`、`crates/laser-runtime/src/lib.rs`、`crates/moss-agent/{Cargo.toml,src/lib.rs}`、`crates/moss-voice/src/settings.rs`、`crates/moss-voice-server/src/{lib,state,session}.rs`、`crates/moss-voice-host/src/builtin/{asr_corpus,lifecycle,status}.rs`、`frontend/src/{voiceState.js,voiceState/aiBench.js,components/VoiceBuiltinCard.jsx}`。

### 修复激光链路审查发现的问题：SVG 复用放大卡界面、机器档案猜串口、加工中检查连接清掉已连接标记（2026-11-28）

- **现象**：一条超长路径经多层 `<use>` 复用可放大上万倍，导入时桌面窗口（含屏幕急停按钮）卡死；请求给了连接方式却没给端口时机器档案按系统第一个串口取；加工中检查连接会把“已连接”标记清掉，空跑开关点不开；AI 给的行程被标成“手填”；空跑已开时改限速被拒；请求失败前改的设置已落盘；续刻剩余时间偏大；迁移可把已清空的档案写回。
- **根因与修复**：按融合技术书 r81：`svgImport.js` 展开时累计几何数据量并设上限；`resolve_target_key_for_request` 未点名目标时优先用已握手目标，都没有就不取档案；连通标记只在明确连上 / 连不上时更新，加工中 / 忙 / 不确定保持原值，换目标时清除；MCP 转发丢弃 `work_area_*`；空跑已生效时改限速不再要求已连接；`/api/settings` 全部校验通过后才写盘，失败回滚空跑状态（关闭空跑始终放行，不回滚成开启）；续刻剩余时间按续刻起点折算；迁移只迁入后端从未有过且未清空的目标。发送前固件行程复核与空跑强制不出光不变。
- **验证**：`node scripts/verify.mjs --finish`（隔离 worktree，含 E2E）通过；新增放大截停、目标键、连通标记、限速、写盘原子性、续刻剩余时间与迁移不复活回归测试。
- **关联**：`frontend/src/svgImport.js`、`crates/laser-api/src/{connection,machine_profiles,jobs,send}.rs`、`crates/laser-api/src/routes/{device,system}.rs`、`crates/laser-device/src/{dry_run.rs,connection/job.rs}`、`crates/laser-mcp/src/dispatch.rs`。

### SVG 导入补齐 `<use>` / `<symbol>` 复用图形，工作台可直接导入 SVG，跳过的文字看得见（2026-11-28）

- **现象**：Figma / Illustrator / Inkscape 导出的阵列图标用 `<use>` / `<symbol>` 复用图形，导入后缺块；只有创作画板能导 SVG，工作台不收 `.svg`；`<text>` 被丢掉时只给计数，看不出哪段字没了。
- **根因与修复**：按融合技术书 r80，`svgImport.js` 清洗前在内存展开同文件 `#id` 引用（套用 `x` / `y` / `transform` 与 `<symbol>` 的 `viewBox` 缩放；外部、`data:`、`javascript:` 引用丢弃；嵌套深度 8、展开元素 2 万上限、循环检测），展开结果再过原白名单；工作台图片入口接受 `.svg`，在浏览器内解析后交给画板落图，不上传、不落盘原始 SVG，语音“最近上传的图片”仍只认位图；导入提示分列已展开、丢弃与跳过文字（附前几段内容与改用「矢量文字」的引导）。门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过；新增展开、缩放、嵌套、外链阻断、循环与超限截停、文字提示与工作台路由单测及导入浏览器测试。非默认 `preserveAspectRatio` 按默认处理并提示，手机浏览器选择 `.svg` 的实机体验未验证。
- **关联**：`frontend/src/svgImport.js`、`frontend/src/components/workbench/WorkbenchImageTool.jsx`、`frontend/src/pages/{DrawPage,HomePage}.jsx`、`frontend/tests/{svgImport.test,svg-import.browser}.mjs`。

### 「AI 联调与测试」与录音台说明同步唤醒词录音、需重录与合成降级（2026-11-28）

- **现象**：状态清单仍写“无需你开口说话”，没提唤醒词网上找不到时要录一次，也不显示唤醒词是否就绪、哪几句需重录；录音台说明只提 13 句标准语料。
- **根因与修复**：`aiBench.js` 状态清单与 e2e / text 提示词显示唤醒词就绪（本机录音或网上匹配样本）与需重录句数，`bench_recordings.rs` 补只读 `wake_word_online_matched`；录音台与折叠栏说明写明 13 句 + 1 条唤醒词、旧录音标“请重录”；文字直通汇报补合成降级项。只改说明与展示，流程不变。
- **验证**：`node scripts/verify.mjs --finish` 通过；更新前端与宿主单测断言。
- **关联**：`frontend/src/voiceState/{aiBench,benchRecordings}.js`、`frontend/src/components/voice-builtin/{AiBenchAssistantCard,BenchRecordingsSection}.jsx`、`crates/moss-voice-host/src/builtin/bench_recordings.rs`。

### 测试语料不再写死“小智”称呼，录音台按句子内容判断已录（2026-11-28）

- **现象**：标准语料“把小智音量调到五十”“把小智屏幕亮度调到七十”把称呼写死，唤醒词改了就不对；录音台按语料编号判断已录，句子改了以后界面显示已录齐，测试脚本却不用这些旧录音。
- **根因与修复**：按内置语音技术书 n148 两句改为“把你的音量调到五十”“把你的屏幕亮度调到七十”；`bench_recordings.rs` 规范化比对录音文字与当前语料，不一致的标“句子已更新，请重录”，不计入已录数与已录齐；`voice-assets.mjs` 跳过旧文字录音并记入汇报；录音台显示需重录状态与计数。
- **验证**：`node scripts/verify.mjs --finish` 通过；新增 Rust 判定、脚本跳过与前端显示测试。已录这两句的用户需在录音台重录。
- **关联**：`scripts/voice-bench/e2e-corpus.json`、`crates/moss-voice-host/src/builtin/bench_recordings.rs`、`scripts/voice-bench/voice-assets.mjs`、`frontend/src/voiceState/benchRecordings.js`、`frontend/src/components/voice-builtin/BenchRecordingsSection.jsx`。

### 小智回答声音不再忽快忽慢、来回换音色，新增离线合成横评（2026-11-28）

- **现象**：主合成（云端）某句失败时这一句改用本地兜底，下一句又回云端，一轮回答里音色来回换；本地兜底按本地语速、坏了还会顺延到别的模型，听起来忽快忽慢；同一句后续音频块复用首块重采样器，不查采样率。
- **根因与修复**：按内置语音技术书 n147：本轮一旦降级，剩余句子（含已预取句与固定话术）都用同一兜底，下一轮再试主合成；兜底语速跟随主合成；兜底优先用户所选模型，整句失败才顺延并固定；采样率变化时重建重采样器并记事件；降级事件写明失败类别，识别为并发 / 限流时本会话停止预取；过程记录与测试汇报统计每轮降级句数。新增只读调试接口 `GET /debug/v1/tts/models`、`POST /debug/v1/tts/synthesize`（沿用联调开关与令牌门禁）与 `scripts/voice-bench/tts-bench.mjs`，默认只测本地模型，云端需显式指定并征得用户同意。
- **验证**：`node scripts/verify.mjs --finish` 通过；新增单轮不回切、兜底语速、模型固定、采样率重建、限流停预取、调试接口门禁与横评脚本测试。未用真实云端账号验证限流错误码，未实机试听。
- **关联**：`crates/moss-voice-server/src/{conversation,debug_api}.rs`、`crates/moss-voice-server/src/session/turn.rs`、`crates/moss-voice-host/src/builtin/{conversation,tts_bench}.rs`、`crates/moss-voice-providers/src/{resample,doubao}.rs`、`scripts/voice-bench/tts-bench.mjs`。

### 说“再见”后两条链路都回到待机；语音联调用唤醒词真人录音自动唤醒小智，测试与正常对话一致（2026-11-28）

- **现象**：常连模式退出瞬间若有到点提醒或后台播报，可能抢在 `goodbye` 前开新一轮；空闲再见可能丢掉关会话标记；测试时小智常在待机里没声音，只能提示用户手动喊唤醒词。
- **根因与修复**：按内置语音技术书 n146：会话循环先发 `goodbye` 关语音通道再投递提醒与播报，空闲再见保留关会话标记，待机时忽略乱序的 `listen detect / stop`；`/debug/v1/devices` 只读返回 `wake_word`、`audio_channel_open` 与最近一次关窗原因。`xiaozhi-e2e.mjs` 与 `live-xiaozhi-debug.mjs` 在设备待机或说完退出语料后外放唤醒词真人录音（本机录制 → 网上公开真人语音 → 请用户录一次）自动唤醒；退出后换新会话时只在旧窗口因设备断开关闭时按剩余时长重开测试时间窗，用户点“立即结束测试”或到期则停止。录音台新增唤醒词条目（不计入 13 句覆盖率），提示词去掉“请先唤醒小智”。门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（浏览器测试 20/20，未涉及激光路径不触发 E2E）；新增 WebSocket / 常连正常说再见回待机、退出瞬间到点提醒先 `goodbye` 再屏幕提示、各关窗原因、唤醒录音选择、用户结束不重开与剩余时长等测试。实机外放唤醒成功率与退出后再唤醒时序未验证。
- **关联**：`crates/moss-voice-server/src/session/{lifecycle,turn,input,connect}.rs`、`crates/moss-voice-server/src/{debug_api,mqtt,state}.rs`、`crates/moss-voice-host/src/builtin/{wakeword,bench_recordings}.rs`、`scripts/voice-bench/{xiaozhi-e2e,live-xiaozhi-debug,voice-assets}.mjs`、`scripts/voice-bench/e2e-corpus.json`、`frontend/src/voiceState/aiBench.js`。

### 未连接激光机时禁止开启真机空跑，小智语音测试提示词明确不测激光雕刻机（2026-11-28）

- **现象**：未连接激光雕刻机时，桌面端仍可勾选开启「允许 AI 真机空跑测试」并点亮顶栏空跑倒计时；小智语音联调一键提示词未显式禁止运行激光雕刻机测试。
- **根因与修复**：按融合技术书 r79，后端 `ApiService` 增加本进程工作台握手连通态 `laser_connected`（重启归零，随 `/api/connection/check` 同步），`POST /api/settings` 开启 `laser_dry_run_enabled: true` 且未连接时返回 409 `laser_not_connected`（关闭始终放行）；前端 `LaserBenchSection` 未连接时禁用开启空跑开关并明确提示（已开启仍允许随时手动关闭），保留提示词复制供 L0 模拟机使用；`buildAiBenchPrompt`（`e2e` / `text` / `asr`）与卡片说明显式限定仅测小智语音链路、不运行 `scripts/laser-bench/*`、不连接激光机或开启空跑。既有发送、审批与急停门禁不变。
- **验证**：`cargo test -p laser-api`、前端 lint / 单测 / 构建、Playwright 浏览器测试（含未连接禁用与握手后解锁闭环）与 L0 `dryrun_mode_enforced` 通过；未在实机激光硬件上验收。
- **关联**：`crates/laser-api/src/{lib,service}.rs`、`crates/laser-api/src/routes/{device,system}.rs`、`frontend/src/components/LaserBenchSection.jsx`、`frontend/src/components/voice-builtin/AiBenchAssistantCard.jsx`、`frontend/src/voiceState/aiBench.js`、`scripts/laser-bench/laser-sim-bench.mjs`、`docs/integration/revisions/fusion-technical-spec.md`（r79）。

### 修复 OneJev 工具误剪、Qwen3-ASR 伪流式卡顿、测试预览残留与常连待机注入误切聆听态（2026-11-28）

- **现象**：OneJev 0.8B 在历史对话干扰下误剪 `device__*` 与 `laser_workflow_tool`，默认联调语料未校验设备工具误报通过；`qwen3_asr_0_6b` 伪流式重解码导致延迟放大 5–9 倍；「激光机现在什么状态」漏命中本地快查；常连待机下文字直通仍发 `stt` / `tts` / `goodbye`，设备静音却在“好的，再见”后卡在聆听中，且桌面残留测试预览窗；无 `python3` 的 Windows 无法跑混噪测评且未自动找到根目录 `moss-voice-local.exe`。
- **根因与修复**：`jev.rs` 精简 `recent_turns` 为最近 1 轮、改写 6 组当前句导向提示词、阈值降至 `0.35` 并补领域关键词与指代保底；`AsrEngine::Qwen3Asr::streaming()` 改为 `false`，helper 与测评脚本改走单次整段识别；`fast.rs` 补齐状态与连接快查；`conversation.rs` 经 `call_raw`（同步补全 `TimerTools::call_raw` 透传）在模拟轮次新建预览后自动静默取消以免残留桌面弹窗；常连待机文字直通标 `device_silent`（`audio_channel_open: false`）跳过下发 `stt` / `tts` / `emotion` / `goodbye` / 音频帧；`asr-bench.mjs` / `voice-assets.mjs` 补路径探测与纯 Node 混噪兜底，`debug_api.rs` 输出 `device_tools` 供 `live-corpus.json` 精准校验。发送、审批与急停门禁不变。
- **验证**：`node scripts/verify.mjs --finish`、`cargo clippy/test --manifest-path apps/moss-voice-local/Cargo.toml`（23 passed）与 voice-bench 脚本单测（16 passed）全部通过；新增 OneJev 回归、经 `TimerTools`/`HostTools` 截断超长 `detail` 的模拟预览自动取消、常连待机文字注入与打断回归、无屏设备工具校验、Windows 路径探测与纯 Node 混噪单测。OneJev 实机打分已对照复测，Windows 重编与真小智外放全链路待同步部署后实机复测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{jev,fast,conversation,timer,debug_api,state,session}.rs`、`crates/moss-voice-server/src/session/{device,input,lifecycle,playback,screen,trace,turn}.rs`、`crates/moss-voice-local-proto/src/lib.rs`、`apps/moss-voice-local/src/main.rs`、`scripts/voice-bench/{asr-bench,voice-assets,live-xiaozhi-debug}.mjs`、`scripts/voice-bench/live-corpus.json`。

### 精简小智在线音量调节提示文案，去掉“（重连自动保持）”（2026-11-28）

- **现象**：在语音中心「设备 › 已连接设备」应用扬声器音量后，提示显示“音量已设为 XX%（重连自动保持）”，容易误解为只能在重启或重连时修改。
- **根因与修复**：删除 `BuiltinDevicesPanel.jsx` 中 `set_volume` 完成提示的“（重连自动保持）”后缀，仅显示“音量已设为 XX%”（与屏幕亮度提示一致）；后端实时下发 `self.audio_speaker.set_volume` 与重连自动恢复偏好的行为不变。
- **验证**：`node scripts/verify.mjs --finish` 通过；`voice-center.browser.mjs` 收紧为精确匹配“音量已设为 5%”。
- **关联**：`frontend/src/components/voice-builtin/BuiltinDevicesPanel.jsx`、`frontend/tests/voice-center.browser.mjs`。

### 内置链路小智底部字幕改为与官方一致的整句跑马灯滚动（2026-11-28）

- **现象**：内置链路把超过一行的回答切成几段、按语速逐段替换，底部字幕一行一行跳着换；用户要求和官方链路一样是滑动的。
- **根因与修复**：按内置语音技术书 n145 取消 n85 ④ 的字幕分段：每句文字随首帧整句下发（`PlaybackPump::push_marked`），超长部分由固件单行跑马灯自行滚动；删除 `subtitle_segments`、`push_segmented` 与 `subtitle_units`。与官方相同的代价：长句后半截可能在下一句到达前来不及滚出。字幕缺字诊断与补字库不变。
- **验证**：`node scripts/verify.mjs --finish` 通过；删除两条分段相关单测，其余语音单测不变。未在实机上看滚动效果。
- **关联**：`crates/moss-voice-server/src/session/{turn,screen}.rs`、`crates/moss-voice-server/src/audio/pump.rs`、`crates/moss-voice-providers/src/text.rs`、`docs/integration/revisions/native-voice-spec.md`（n145）。

### 手填行程、运动参数、扫描偏移校准与走边框形状改为后端统一保存，界面 / 语音 / MCP / 各客户端共用（2026-11-28）

- **现象**：手填行程、手填加速度与运动参数、双向扫描偏移（含速度偏移表）、走边框形状只存在浏览器本地；小智语音、MCP 和手机 / 别的窗口看不到，语音生成的填充 / 位图任务用不上扫描偏移校准，问“能刻多大”拿不到手填行程，语音走边框只走矩形。
- **根因与修复**：按技术书 r78 新增后端按连接目标保存的 `laser_machine_profiles`（最多 16 个）与全局 `laser_framing_shape`，经 `/api/system/info` 读取、`/api/settings` 写入（仅经来源校验的主窗口可写，局域网未鉴权读取脱敏）；生成、预览、能力摘要与工时按“请求显式值 → 手填档案 → 固件 → 默认”取值并回显来源；前端改为以后端为准，首次在主窗口把本地旧值一次性迁移（后端已有不覆盖）。语音 / MCP 走边框按全局形状，外轮廓只用服务端冻结凸包。**发送前按当场固件行程复核不变**；机器特性与数字孪生木板配置核实后保持本地。
- **验证**：`node scripts/verify.mjs --finish` 通过（含 E2E）；新增档案读写与门禁、16 个上限、旧文件兼容、取值优先级、语音 / MCP 取到手填值、固件复核仍拦截超行程、前端迁移等测试。未实机验证；其他客户端同步依赖约 3 秒的状态轮询。
- **关联**：`crates/laser-api/src/{machine_profiles,service,connection,safe_action}.rs`、`crates/laser-api/src/routes/{system,workflow}.rs`、`crates/laser-api/src/generation/options.rs`、`frontend/src/{machineProfileSync,deviceConnection,fillOptions,aiPreviewState}.js`。

### 内置工具补能力：机器能力问答、语音刻最近上传的图片、加工剩余时间、内置语音计时提醒（2026-11-28）

- **现象**：问“最大能刻多大 / 能回零吗 / 功率上限多少”时连接工具只给原始 `$$` 行；语音不能刻已上传的图片；查进度没有预计剩余时间（核实确认缺失）；内置语音没有通用计时提醒。
- **根因与修复**：按技术书 r77 / n144：`/api/connection/check` 与 `check_laser_connection_tool` 返回能力摘要（有效行程按手填 → 固件 → 默认并标来源、`$22` / `$20` / `$30` / `$32`、固件类型，读不到写“未知”）；`laser_workflow_tool` preview 新增 `image: "latest_upload"` 与 `image_mode` / `line_interval_scale`，只认上传目录 30 分钟内的普通图片文件，发送仍需确认；`status` 新增 `remaining_seconds` / `remaining_text` / `progress_percent`；新增内置语音 `voice_timer_tool`（10 秒 ~ 3 小时、最多 5 个、仅内存，排在 TurnGate 后，模拟轮次只许 list，到点只对原设备播报，离线记事件），可在「MOSS 内置工具」关闭。审批、严格模式与发送门禁不变。
- **验证**：`node scripts/verify.mjs --finish` 通过（含 E2E）；新增能力摘要（含未知）、最近上传判定、剩余时间计算、计时器上限 / 取消 / 模拟轮次拒绝等单测。未实机验证固件变体输出与小智播报；语音查询拿不到浏览器本地手填行程（r68 既有限制），按固件 → 默认取值并标来源。
- **关联**：`crates/laser-device/src/{protocol,probe}.rs`、`crates/laser-api/src/{connection,files,workflow,jobs}.rs`、`crates/laser-mcp/src/{schema,dispatch}.rs`、`crates/moss-voice-server/src/timer.rs`、`crates/moss-voice-host/src/builtin/conversation.rs`、`tests/golden/mcp_tools.json`。

### 删除 5 个与分发不一致或重复的内置 MCP 工具，去掉“完整工具（高级）”开关（2026-11-28）

- **现象**：打开“完整工具（高级）”后，`laser_grbl_tool` / `laser_network_grbl_tool` 的说明仍宣称可发文件、发任意 G-code、列串口等，实际只支持查状态与取消，并残留旧 Python 说明与写死的 100 mm 行程；`recommend_laser_params_tool`、`generate_text_laser_task_tool`、`start_tuned_job_tool` 与精简工具重复，参数表巨大。
- **根因与修复**：按技术书 r76 删除这 5 个工具（目录、分发、`tool_risk`、Jev 归组、`sim_guard`、前端映射），按名字调用返回 `tool_removed` 与替代工具；两套 schema 合并为单一 `tests/golden/mcp_tools.json`（8 个激光工具说明与参数逐字节不变），删除 `mcp_full_tool_list` 设置与开关，旧设置键读取时忽略。工具数常规 9 个、开发者模式 10 个；审批、严格模式、急停门禁不变。**破坏性**：外部按名字调用这 5 个工具会收到“已移除”错误。
- **验证**：`node scripts/verify.mjs --finish` 通过（含 E2E）；新增清单不含已删工具、按名调用返回已移除、旧设置键兼容读取等断言。
- **关联**：`crates/laser-mcp/src/{schema,dispatch}.rs`、`crates/laser-tools/src/lib.rs`、`crates/laser-contracts/src/risk.rs`、`crates/moss-voice/src/{settings,center}.rs`、`crates/moss-voice-server/src/{jev,sim_guard}.rs`、`frontend/src/voiceState/settings.js`、`frontend/src/components/VoiceEndpointsCard.jsx`、`tests/golden/mcp_tools.json`。

### AI 联调提示词补上重编、快更重启与开关复查，激光测试补代码同步、分级执行汇报与收尾（2026-11-28）

- **现象**：激光 L0 直接复用已有 `moss-host` 二进制，拉代码或改代码后不重编会测到旧程序；语音外放与激光 L1 / L2 测的是正在运行的 MOSS，改完代码不快更重启，复测对比失真；激光提示词缺代码同步、各级是否执行与收尾关开关。
- **根因与修复**：`buildLaserBenchPrompt` 新增「前提」（`git pull` → `--finish`、跑 L0 前与改后端后 `cargo build -p moss-host --release`）、复测前快更重启并复查空跑开关、汇报开头写明 L0 / L1 / L2 执行情况、「收尾」提醒关空跑开关；`buildAiBenchPrompt` e2e 复测步骤同样要求快更重启并复查调试注入开关。只改提示词文本，不改门禁或默认值。
- **验证**：`node scripts/verify.mjs --finish` 通过；`laserBenchPrompt.test.mjs` 与 `voiceState.test.mjs` 新增对应断言。未在另一台机器实跑提示词。
- **关联**：`frontend/src/laserBenchPrompt.js`、`frontend/src/voiceState/aiBench.js`、`frontend/tests/{laserBenchPrompt,voiceState}.test.mjs`、`scripts/laser-bench/README.md`。

### 修复并精简语音中心「AI 联调与测试」界面布局、重复开关与大白话说明（2026-11-28）

- **现象**：语音中心「记录与诊断 › AI 联调与测试」状态卡片在桌面宽度下挤成 4 窄列导致长胶囊穿模重叠、提示被单行截断；“自己用麦克风录声音”折叠栏因引用不存在的 `.voice-item` 失去边框与展开箭头，展开后首句文案与“可选”矛盾；“允许 AI 联调开关”上下重复渲染两份，激光测试“上限 mm/min”不够直观，两处复制按钮反馈不统一。
- **根因与修复**：`15-addenda-2026-11.css` 改为固定双列网格（≤760px 单列）、取消提示单行截断、收紧卡片胶囊并允许折行，统一使用主题变量玻璃面板与滑块开关样式；`AiBenchAssistantCard.jsx` 与 `aiBench.js` 将 `#voice-debug-inject-switch` 直接整合进首张状态卡（开启后就地展示令牌与到期信息，删去下方重复大卡片）、精简文案与编号、切为 `.voice-fold` 折叠栏；`LaserBenchSection.jsx` 将“上限”改为“空跑限速”并附 `约 X mm/s` 动态换算与开关时机提示；`BenchRecordingsSection.jsx` 修正旧文案矛盾；两处复制按钮统一为就地切换已复制并在 2.5 秒后自动恢复；同步 `frontend-behavior.md` 与单测/浏览器布局回归断言。
- **验证**：`node scripts/verify.mjs --finish` 通过（脚本单测 110 项、前端单测 433 项、Playwright 浏览器测试 20/20，覆盖 2×2 网格、零溢出、合并开关、720px 窄屏与折叠样式，并已快更 `/Applications/MOSS.app`）。
- **关联**：`frontend/src/components/voice-builtin/{AiBenchAssistantCard,BenchRecordingsSection}.jsx`、`frontend/src/components/LaserBenchSection.jsx`、`frontend/src/voiceState/aiBench.js`、`frontend/src/styles/15-addenda-2026-11.css`、`frontend/tests/{voiceState.test,laserBenchPrompt.test,voice-center.browser}.mjs`、`docs/developer/frontend-behavior.md`。

### 将激光 AI 测试入口与空跑开关整体迁入语音中心「AI 联调与测试」（2026-11-28）

- **现象**：此前激光自主测试卡片与空跑开关放在系统偏好设置，和语音中心的「AI 联调与测试」入口分散在两处。
- **根因与修复**：按 2026-11-28 用户决定（技术书 `r75` 补充），为 `LaserBenchSection` 新增 `embedded` 样式变体（只读客户端隐藏开关、保留状态与复制按钮），整体迁入语音中心「记录与诊断 › AI 联调与测试」分组（`#voice-group-ai-bench-hub`）语音子块之后；该分组改为所有语音链路均显示（非 `builtin` 下仅显示激光子块并调整摘要）；偏好设置删除重复入口与接线（`ProcessTraceSection` 不变），点击顶栏 `#nav-dry-run-badge` 经 `requestVoiceFocus(LASER_BENCH)` 跳至语音中心该分组，并同步提示词、L2 提示与文档。
- **验证**：`node scripts/verify.mjs --finish` 通过（前端单测 433 项、脚本 110 项、浏览器 20 个文件，已快更），含语音中心浏览器测试对官方 / 内置两种链路的实测。
- **关联**：`frontend/src/components/{LaserBenchSection,SettingsModal,Navbar}.jsx`、`frontend/src/components/voice-builtin/AiBenchAssistantCard.jsx`、`frontend/src/pages/VoicePage.jsx`、`frontend/src/{main.jsx,voiceFocus.js,laserBenchPrompt.js}`、`frontend/src/styles/15-addenda-2026-11.css`、`scripts/laser-bench/{laser-dryrun-bench.mjs,README.md}`、`docs/{developer/frontend-behavior,developer/api-contracts,integration/revisions/fusion-technical-spec}.md`。

### 修复 `$22=0` 后端仍发 `$H` 回零漏洞，新增 L2 真机空跑（后端强制不出光与限速）、过程记录来源区分与界面精简（2026-11-28）

- **现象**：上一轮 L0 检出固件 `$22=0` 时后端仍向控制器发送 `$H`；缺少真机空跑底层强制保护与 L2 脚本；过程记录未区分 AI 测试与空跑操作，偏好设置测试卡片元素偏多。
- **根因与修复**：`laser-tools` 与 `laser-device::home_cancellable` 在 `homing_enabled == Some(false)` 时直接返回 `homing_disabled`（覆盖 HTTP/MCP/语音）；新增 `laser-device::dry_run` 在传输出口与 SD 上传强制所有 `S` 改 `S0`、开头补 `G21 G94 G1 M5 S0 F<上限>`、`G0`/裸 `G53`/复位裸坐标改限速 `G1 S0`、`F` 按 200% 进给倍率折半钳位（`300–5000`、默认 `2000` mm/min，仅桌面主窗口可开、60 分钟自动关，见 `r75`），并新增空跑预检拒绝 `G28`/`G30`（`G28.1`/`G30.1` 放行）、`G93`/`G20` 与外部固件宏/文件执行，传输层兜底替为无运动注释并写告警；新增 L2 脚本与 L0 空跑场景；`X-Moss-Bench` 仅作 `ProcessTrace` 来源标签，空跑期激光记录标 `dry_run:true` 与「空跑模式」；精简 `LaserBenchSection` 为三项并在顶栏显示空跑标记。
- **验证**：`node scripts/verify.mjs --finish` 通过（Rust 1621 项、前端单测 433 项、脚本 110 项、浏览器 20 个文件、回环 E2E 41 项，已快更）；已完成 Rust（`laser-device`/`laser-tools`/`laser-api`）、脚本单测、前端单测/ESLint、L0 默认 26 场景实跑与 `verify.mjs --affected --fmt-write`。
- **关联**：`crates/laser-device/src/{dry_run,connection,connection/job,transport,lib}.rs`、`crates/laser-tools/src/lib.rs`、`crates/laser-api/src/{lib,service,safe_action,send,routes,routes/system,process_trace,feedback}.rs`、`scripts/laser-bench/{laser-dryrun-bench,laser-readonly-check,laser-sim-bench}.mjs`、`frontend/src/{laserBenchPrompt.js,main.jsx,components/LaserBenchSection.jsx,components/Navbar.jsx,components/SettingsModal.jsx}`、`docs/{developer/safety,developer/api-contracts,integration/revisions/fusion-technical-spec}.md`。

### 新增激光雕刻机 AI 自主测试（L0 模拟机全自动 + L1 真机只读核对 + 完整记录与偏好设置入口）（2026-11-27）

- **现象**：激光雕刻机主链路缺乏面向 AI 的全自动隔离回归与字节级不变量核对工具，真机参数核对也缺少强白名单只读脚本与结构化归档记录。
- **根因与修复**：新增 `scripts/laser-bench/` 目录，实现 L0 隔离回环测试 `laser-sim-bench.mjs`（独立临时运行目录与 `moss-host`、可配置 GRBL/FluidNC 模拟器 `sim-grbl.mjs`、25 个默认场景 `scenarios.json`、12 条安全/功能/工时偏差不变量 `invariants.mjs` 与全脱敏归档），以及 L1 真机只读核对 `laser-readonly-check.mjs`（强白名单 `assertReadOnlyRequest` 拒绝非只读接口与非 `status` 安全动作、忙碌预检阻断、比对固件与记住参数并脱敏归档）；偏好设置诊断区新增 `LaserBenchSection` 卡片与纯函数 `buildLaserBenchPrompt`，同步 `safety.md` §4.8、`standards.md` 与技术书 `r74`（L2 下一轮实现、出光永远手动）。
- **验证**：`node scripts/verify.mjs --finish` 通过（Rust 1621 项、前端单测 433 项、脚本 110 项、浏览器 20 个文件、回环 E2E 41 项，已快更）；已完成 `scripts/tests/laser-bench.test.mjs`、`frontend/tests/laserBenchPrompt.test.mjs`、L0 默认 25 场景实跑与迭代级校验（本轮发现的 `$22=0` 后端仍发 `$H` 问题仅记录未修复）。
- **关联**：`scripts/laser-bench/{bench-common,sim-grbl,invariants,laser-sim-bench,laser-readonly-check}.mjs`、`scripts/laser-bench/{scenarios.json,README.md}`、`scripts/tests/laser-bench.test.mjs`、`frontend/src/{laserBenchPrompt.js,components/LaserBenchSection.jsx,components/SettingsModal.jsx}`、`frontend/tests/laserBenchPrompt.test.mjs`、`docs/developer/{safety,standards}.md`、`docs/integration/revisions/fusion-technical-spec.md`。

### 精简“一键复制 AI 全自动调试提示词”并加入诊断/修复/复测/审查子代理分工（2026-11-27）

- **现象**：旧版全自动联调提示词篇幅过长且大量重复 `AGENTS.md` / `safety.md` 已有规范，同时缺少子代理角色分工指引。
- **根因与修复**：重写 `frontend/src/voiceState/aiBench.js::buildAiBenchPrompt`（含 `e2e` 主提示词及 `text`/`asr` 次要提示词），删除与项目规范重复的逐条“严禁”限制和内部文件名/参数名，改为开头引用 `AGENTS.md` 与 `safety.md`（§4.6 / §4.7），只保留本任务特有的前提暂停、素材 4 字段与动态覆盖率、三个脚本推荐命令（本地优先与云端费用提醒）、收尾关开关，并新增 4 角色子代理分工（诊断只测不改 / 对症修复 / 独立复测 / 提交前审查，不支持时按同顺序自执行，真机串行、最多 3 轮），主提示词篇幅压至旧版一半以下；同步更新 `voiceState.test.mjs` 与技术书 `n143`。
- **验证**：`node scripts/verify.mjs --finish` 通过（前端单测 430 项、脚本 89 项、浏览器 20 个文件，已快更）；另有 `frontend/tests/voiceState.test.mjs` 定向单测，实机联调未执行（`unverified`）。
- **关联**：`frontend/src/voiceState/aiBench.js`、`frontend/tests/voiceState.test.mjs`、`docs/integration/revisions/native-voice-spec.md`。

### 加固语音中心“一键复制 AI 全自动调试提示词”的安全红线、3 轮调优边界、覆盖率披露与费用收尾提醒（2026-11-27）

- **现象**：原有全自动调试提示词对前提未满足的暂停边界、不可触碰的安全门禁文件、自动改代码轮次上限、标准语料与网上样本的覆盖率区分、拉取快更冲突止损、云端 ASR 费用及收尾关开关约束不够明确。
- **根因与修复**：`frontend/src/voiceState/aiBench.js`（`buildAiBenchPrompt`、`aiBenchChecklistView`、`LOCAL_ASR_BENCH_MODEL_IDS`）保留既有安全约束并新增 5 项硬规则：① 前提未满足暂停指引用户，严禁改 `settings.json`/数据库/令牌绕过及修改 `sim_guard.rs`/测试时间窗/`TurnGate`/停止快路径/鉴权/主窗口 ACL 与真实激光动作；② 调优上限 3 轮、每轮单项、记录前后指标、未变好撤回、禁改测评脚本与测试、先 `--affected` 后 `--finish`、本地提交不推送；③ 动态前提分开展示“标准语料已录 X / 13 句”与“网上样本 N 条”（未知写“未知”），汇报开头列出覆盖率；④ 先 `git pull` 再 `--finish` 并提示重启 MOSS，冲突/失败停下贴最后 30 行；⑤ `asr-bench.mjs` 经 `--models` 先只测本地模型并提示云端费用，结尾补“收尾”关开关提醒；同步 `n142`（含后期雕刻机联调安全待办）与 `README.md`。
- **验证**：`node scripts/verify.mjs --finish` 通过（前端单测 430 项、脚本 89 项、浏览器 20 个文件，已快更）；另有 `frontend/tests/voiceState.test.mjs` 定向单测，实机全自动联调流程未执行（`unverified`）。
- **关联**：`frontend/src/voiceState/aiBench.js`、`frontend/tests/voiceState.test.mjs`、`docs/integration/revisions/native-voice-spec.md`、`scripts/voice-bench/README.md`。

### 修复网上真人语音来源区分、联网下载合规约束、轮换分批与测试期间禁播音乐（2026-11-27）

- **现象**：`recordings/online/` 下的网上真人语音被混标为 `human-recording` 且允许缺许可信息的 `.txt` 样本；缺少联网下载许可/限量约束与条数轮换上限，超长测试未按会话复核自动分批，且随机网上句子可能在测试时间窗内触发播歌或设备指令。
- **根因与修复**：`voice-assets.mjs` 按目录将 `recordings/online/` 一律标为 `online-human`（不看 `speaker`），强制校验 `.json` 含 `text/dataset/license/source_url`（禁用 `.txt` 回退）并过滤停止/退出/播放音乐/音量/亮度/静音/关机/重启等疑似指令句；`xiaozhi-e2e.mjs` 与 `asr-bench.mjs` 将 `source_type/audio_origin/dataset/license` 透传至 `turns.jsonl`、`audio-manifest.json`、`.label.json` 与过程记录，按四类语音来源分组统计并注明网上语音仅反映通用识别能力；新增 `--max-online`（默认 20，`.rotation.json` 轮换）与超时自动分批（批间关窗重开并复核同一会话，单窗不超 60 分钟）；`sim_guard` 在模拟与时间窗轮次拒绝 `play_music`；`aiBench.js` 补齐联网下载许可、200 条/300 MB 限量、临时目录、不运行脚本与不提交仓库约束并同步文档（技术书 n141）。
- **验证**：`node scripts/verify.mjs --finish` 通过（Rust 1611 项、前端单测 430 项、脚本 89 项、浏览器 20 个文件，已快更）；另有定向单测（覆盖 `sim_guard`、`simulated_inject`、`xiaozhi-e2e.test.mjs`、`asr-bench.test.mjs`、`voiceState.test.mjs`），真小智外放与联网下载实测未执行（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{sim_guard.rs,tests/chat/simulated_inject.rs}`、`scripts/voice-bench/{voice-assets.mjs,xiaozhi-e2e.mjs,asr-bench.mjs,README.md}`、`frontend/src/voiceState/aiBench.js`、`scripts/tests/xiaozhi-e2e.test.mjs`、`frontend/tests/voiceState.test.mjs`、`docs/integration/revisions/native-voice-spec.md`、`docs/developer/safety.md`。

### 修复真小智模拟联调、测试时间窗、识别语料及测评脚本安全与契约审查问题（2026-11-27）

- **现象**：模拟停止快路径活动任务探测遇 `unknown`/失败时误放行急停，`sim_guard` 漏拦材料库写库与数字型布尔参数；调试入口缺少 `Host` 白名单与请求体前鉴权，时间窗未严格绑定会话且跨插话/续话/快停边界可能脱锁；语料与录音存储存在软链/权限/锁竞态及过程记录带前缀文件名配对失效；评测脚本缺逐句时间窗复核、Windows 播放命令未走环境变量且异常管道可能悬空。
- **根因与修复**：`laser-host` 活动任务探测改回传 `Option<bool>` 并在未知/报错时 fail-closed；`sim_guard` 补拦 `select_calibration_cell_tool`、带 `feedback_id` 重生成与数字布尔；`debug_api` 改为中间件先鉴权、`Host` 回环白名单、并发与分路由体量上限；`BenchWindowStore` 与会话状态机全程按 `(device_id, session_id)` 锁存并覆盖 `take_over` / `FollowProbe` / `FastStopSource::Keyword` 与工具执行期复核；`asr_corpus`/`bench_recordings`/`debug_inject` 统一拒软链与重解析点、唯一随机临时文件 `0600` 原子写、全锁序防到期竞态，并按过程记录带时间戳前缀 WAV 精确配对 `.label.json` 且守住禁用 `asr-corpus` 隔离；前端补齐切页释放麦克风、关闭态只删索引与状态刷新；`scripts/voice-bench` 补齐每句前窗校验、Windows 环境变量传参、脱敏、信号回收、命令词防护与 `input_source` 分组并同步文档。
- **验证**：`node scripts/verify.mjs --finish` 通过（全工作区 clippy / 测试、前端 lint / 测试 / 构建、脚本单测 88 项、浏览器测试与回环 E2E，并自动快更 `/Applications/MOSS.app`）；新增 `sim_guard`、`debug_api`、`asr_corpus`、`simulated_inject`、`device_switch_tests`、`voiceState`、`asr-bench` 与 `xiaozhi-e2e` 回归单测；真小智硬件外放与实机激光急停未实测（`unverified`）。
- **关联**：`crates/laser-host/src/lib.rs`、`crates/moss-voice/src/settings.rs`、`crates/moss-voice-server/src/{sim_guard,debug_api,lib,asr_corpus,conversation,session}.rs`、`crates/moss-voice-host/src/builtin/{tool_host,lifecycle,status,asr_corpus,bench_recordings,debug_inject}.rs`、`frontend/src/components/voice-builtin/{useBuiltinStatus.js,VoiceAsrCorpusCard.jsx,BenchRecordingsSection.jsx,LiveDebugTraces.jsx}`、`scripts/voice-bench/*.mjs`、`docs/developer/{api-contracts,safety,frontend-behavior}.md`。

### 优化“AI 联调与测试”为一键全自动调试入口，将识别语料并入完整过程记录并区分 4 种音源（2026-11-27）

- **现象**：「AI 联调与测试」中的“识别语料”与“完整过程记录 + 对话记录与排障”重复维护，过程记录未区分 4 种音源；同时界面有 3 个复制按钮与 2 个附加复选框、13 句麦克风录音台默认全展开且要求用户手动录满才能跑整体测试，选项繁琐、操作绕弯。
- **根因与修复**：`moss-voice-server` 新增 `classify_turn_input_source` 在过程记录与对话记录显式写入 `live_mic`、`e2e_playback`、`digital_inject`、`text_inject` 4 种音源；移除独立的“识别语料”子块并合入 `LiveDebugTraces`（提供完整过程记录开关、音源胶囊、听录音、确认识别正确与同音纠偏回写 `.label.json`，诊断包剥离标注字段）；`AiBenchAssistantCard` 与 `aiBench.js` 将 4 项清单改为大白话双列卡片（第 1 项可直接开启联调开关），合并为唯一主按钮“一键复制 AI 全自动调试提示词”（由 AI 优先复用本机缓存、缺素材时自动从网上公开中文真人语音集下载 WAV+原话缓存在 `recordings/online/` 长期复用，依次自动跑完 `live-xiaozhi-debug.mjs`、`xiaozhi-e2e.mjs` 与 `asr-bench.mjs` 并改代码复测），`voice-assets.mjs` 支持直接加载任意带原话的网上真人 WAV，13 句可选麦克风录音台默认折叠收起（技术书 n140）。
- **验证**：`node scripts/verify.mjs --finish` 通过（含 `moss-voice-server`、`moss-voice-host`、`voiceState.test.mjs`、`xiaozhi-e2e.test.mjs`、`voice-center.browser.mjs` 浏览器测试与回环 E2E，已快更 `/Applications/MOSS.app`）；真机麦克风实时电平与小智外放未实机验证（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{lib.rs,state.rs,session.rs,session/{trace.rs,turn.rs,lifecycle.rs}}`、`crates/moss-voice-host/src/builtin/{asr_corpus.rs,bench_recordings.rs,status.rs}`、`scripts/voice-bench/{voice-assets.mjs,xiaozhi-e2e.mjs,asr-bench.mjs}`、`frontend/src/{voiceState/{aiBench.js,benchRecordings.js},components/voice-builtin/{AiBenchAssistantCard.jsx,BenchRecordingsSection.jsx,LiveDebugTraces.jsx}}`。

### 新增真小智纯真人录音整体测试、测试时间窗安全锁与语音中心“AI 联调与测试”分组（2026-11-27）

- **现象**：VA 文字直通跳过拾音判停，VB 离线测评不覆盖真机端到端对话，且外放整体测试需完全使用真人录音（不用合成声）并在应用内提供集中录制、开关与一键提示词入口。
- **根因与修复**：`moss-voice-server::debug_api` 新增测试时间窗 `POST /debug/v1/bench-window`（默认 30 / 上限 60 分钟，期间设备真实音频轮次强制 `simulated=true` 经 `sim_guard` 锁定物理/外部工具、有任务时不发 `0x18`、跳过记忆与声纹并经 schema v22 标为“模拟（整体测试）”，5 类触发自动关窗）及窗内数字对照 `inject-audio`。新增主窗口命令 `voice_bench_recordings_manage`（`voice-private-main.json` + `NSMicrophoneUsageDescription`，不进诊断包）用于电脑麦录制 16 kHz WAV 并校验时长/电平/削顶；`xiaozhi-e2e.mjs` 彻底移除合成音源，默认用真人录音按说话人统计（缺录跳过、全缺非 0、`--include-device-corpus` 标“二次录制”）。语音中心「记录与诊断」顶部集中新建“AI 联调与测试”分组（清单、提示词、录制引导、调试开关、识别语料）。
- **验证**：`node scripts/verify.mjs --finish` 通过（Rust 1606 项、前端单测 430 项、脚本 86 项、浏览器 20 个文件、回环 E2E 41 项，已快更）；另有定向单测（覆盖 `moss-voice-server`、`moss-voice-host`、`moss-desktop` 主窗口 ACL 与 `Info.plist`、`laser-runtime` schema v22、`xiaozhi-e2e.test.mjs`、`voiceState.test.mjs`、`voicePrivacyAcl.test.mjs` 与 `voice-center.browser.mjs`），真小智外放与实机麦克风录制未验证（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{debug_api.rs,lib.rs,state.rs,session.rs}`、`crates/moss-voice-host/src/builtin/{bench_recordings.rs,devices.rs,debug_inject.rs,status.rs}`、`apps/desktop/src-tauri/{Info.plist,capabilities/voice-private-main.json,src/voice_builtin.rs}`、`scripts/voice-bench/{voice-assets.mjs,xiaozhi-e2e.mjs,e2e-corpus.json}`、`frontend/src/{voiceState/{aiBench.js,benchRecordings.js},pages/VoicePage.jsx,components/voice-builtin/{AiBenchAssistantCard,BenchRecordingsSection,BuiltinServicePanel,VoiceAsrCorpusCard}.jsx}`。

### 新增识别（ASR）真实语料隐私采集、主窗口标注面板与离线自动测评脚本（2026-11-27）

- **现象**：激光工作室噪声、材料术语与口语数字下各识别模型缺乏基于真实小智录音的量化对比，且缺少命令词保护下的热词与同音纠错候选产出工具。
- **根因与修复**：`moss-voice-server::asr_corpus` 新增默认关闭的真实语料采集与 500 条/7 天先到先清存储（16 kHz 单声道 WAV + 元数据存 `<runtime>/asr-corpus/<date>/`，模拟轮次不保存，绝不进诊断包、过程记录与声纹）；经敏感主窗口命令 `voice_asr_corpus_manage`（`voice-private-main.json` + `require_private_settings_window`）与语音中心“识别语料”面板支持确认开启、关闭询问删除、播放录音、校对标注（`<turn-id>.label.json`）及删除。新增 `scripts/voice-bench/asr-bench.mjs` 经 `python3 -I` 复用 `chain_clips.py` 混噪并复用 `moss-voice-local` 与云端接口输出脱敏报告与候选（拦截违规命令词候选且绝不自动生效）。
- **验证**：`node scripts/verify.mjs --finish` 通过（Rust 1600 项、前端单测 427 项、脚本 81 项、浏览器 20 个文件、回环 E2E 41 项，已快更）；已补 `moss-voice-server`（默认关闭、模拟轮次不存、条数/天数上限、16 kHz 重采样与端到端采集）、`moss-voice-host`（诊断包零泄露、关闭后可删）、`moss-desktop` 主窗口 ACL、前端 `voiceState.test.mjs`/`voicePrivacyAcl.test.mjs` 与脚本 `asr-bench.test.mjs` 单测。未在真实小智与真模型权重上跑实机测评（`unverified`）。
- **关联**：`crates/moss-voice-server/src/asr_corpus.rs`、`crates/moss-voice-host/src/builtin/asr_corpus.rs`、`apps/desktop/src-tauri/{src/voice_builtin.rs,capabilities/voice-private-main.json}`、`frontend/src/{voiceState/asrCorpus.js,components/voice-builtin/VoiceAsrCorpusCard.jsx}`、`scripts/voice-bench/{asr-bench.mjs,asr_noise_mix.py,chain_clips.py}`。

### 新增真小智文字直通联调通道、模拟安全门禁与 AI 自动联调归档脚本（2026-11-27）

- **现象**：真机小智联调依赖人工开口唤醒与逐轮点界面，难以自动复现同音纠偏、多轮工具、TTS 与播放卡顿，且缺少单轮耗时与完整过程记录自动归档。
- **根因与修复**：`moss-voice-server` 新增 `TurnInput::Text { text, simulated }` 复用识别后完整链路、先下发 `stt` 字幕并记录 `TurnDetail`；`sim_guard` 在工具执行入口拒绝模拟轮次的物理/家居/Agent/固件/重启工具（严格模式亦不走审批放行），有活动任务时停止快路径跳过 `0x18`，长期记忆与人物提取跳过模拟轮次并经 schema v21 记录 `simulated`。新增语音侧 `127.0.0.1` 调试入口 `debug_api` 与 `debug_text_inject_enabled`（默认关、主窗口确认热启停、`0600` 随机令牌 24 小时作废，仅 4 项接口），配套桌面开关/输入框与 `scripts/voice-bench/live-xiaozhi-debug.mjs` 脱敏归档。
- **验证**：`node scripts/verify.mjs --finish` 通过（Rust 1600 项、前端单测 427 项、脚本 81 项、浏览器 20 个文件、回环 E2E 41 项，已快更）；已补 `moss-voice-server`（门禁/急停/记忆/HTTP 入口与明细）、`moss-voice-host`（`0600` 令牌与 24h 过期）、`laser-runtime`（schema v21）、前端 `voiceState.test.mjs` 与脚本 `live-xiaozhi-debug.test.mjs` 单测。未在真小智硬件与真实激光机上实测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{sim_guard.rs,debug_api.rs,conversation.rs,state.rs,session.rs,lib.rs}`、`crates/moss-voice-host/src/builtin/debug_inject.rs`、`crates/laser-runtime/src/db/{migrate.rs,voice.rs}`、`frontend/src/components/voice-builtin/{BuiltinServicePanel,BuiltinDevicesPanel,LiveDebugTraces}.jsx`、`scripts/voice-bench/{live-xiaozhi-debug.mjs,live-corpus.json,README.md}`。

### 修复实时调参目标绑定、倍率残留预警、铭牌先雕后切与 4 项审查问题（2026-11-27）

- **现象**：工作台加工中实时调参按连接表单寻址且后端允许无任务新开连接，途中改面板会发错设备，严格模式晚到审批会把倍率残留给空闲控制器；监视区不显示 `Ov:` 且开刻确认框无非 100% 提醒；“切下外框”勾选框隐藏时仍可能提交 `border_cut`；“回工作原点”发 `G0` 会忽略 `F1000`；审批卡缺 `target.fields` 会误读当前界面连接预判软限位；数字孪生仍读取并在改板宽时写入旧偏移 `textOffsetX/Y`；文档与无用组件/提示词残留未清。
- **根因与修复**：后端 `safe_action.rs` / `routes/device.rs` 规定倍率只能命中运行中任务走原通道并绑定 `override_job_id` 在审批执行当刻复核，前端 `WorkbenchMonitorCard` 改走任务原通道并展示 `Ov:`，确认框对非 100% 倍率提示（不拦截）；铭牌测试补齐内文落外框内及两阶段 S 值校验，前端 `HomePage` 同步屏蔽隐藏态 `border_cut`；`absolute_move` 改用 `G1 ... S0 F` 控速移动；`ApprovalCenter` 去掉 `readUnifiedConnection` 回退；`TwinPage` 改用 `loadTwinMaterialConfig` / `saveTwinMaterialConfig` 恒置偏移 0 并清理存储残留；删除 `DrawDeviceCard.jsx` 与 `TOOL_EDIT_PROMPTS` / `toolEditPrompt`，同步文档与技术书 r73。
- **验证**：新增 `live_override_requires_matching_running_job_and_never_opens_new_transport`、`strict_mode_override_approval_rechecks_running_job_at_execution_time`，`text_border_cut_engraves_inner_text_before_cutting_outer_border_with_single_g92` 补内文落在外框内与分档功率断言；`node scripts/verify.mjs --finish` 通过（Rust 1587 项、前端单测 425 项、浏览器测试 20 个文件、回环 E2E 41 项，已快更）。实时倍率、`G1` 回原点与 `Ov:` 上报未实机验证（`unverified`）。
- **关联**：`crates/laser-api/src/{safe_action.rs,routes/device.rs,approval/desktop.rs}`、`crates/laser-tools/src/lib.rs`、`frontend/src/{registrationState.js,workbenchParams.js,estopResumeState.js,approvalState.js,twinState.js}`、`frontend/src/components/{ApprovalCenter.jsx,workbench/WorkbenchMonitorCard.jsx,draw/SendConfirmDialog.jsx}`、`frontend/src/pages/{HomePage.jsx,TwinPage.jsx}`。

### 精简 3 个旧 MCP 工具与冗余界面卡片，补齐移头回零、加工中实时调参、图片提取矢量轮廓及铭牌先雕后切（2026-11-27）

- **现象**：工具目录仍保留 `generate_text_image_tool`、`generate_text_image_gcode_tool`、`shortcut_key_execution_tool` 三个非工作流历史遗留工具；语音中心内置工具区底部展示面向开发者的施工提示词折叠块，创作画板下方单独占一格的「② 设备」卡与画布底部常驻连接条重复，数字孪生“刀路在材料内的预览位置”只挪动 3D 预览不改真实刀路易造成误解；工作台移头面板缺少回工作原点与 `$H` 机械回零，加工下发中缺少实时调速/调功率入口，图片处理无法提取矢量轮廓，文字铭牌无法在同一任务里先雕内文再切下外框。
- **根因与修复**：删除上述 3 个旧工具（工具目录由 18 个减为 15 个，同步风险分级與 golden 清单）；移除 `#voice-tool-prompts`、`DrawDeviceCard`（画板下方改为「① 材料与尺寸」「② 预览与发送」各 24 列并排）与数字孪生材料内偏移控件；工作台移头面板接入 `/api/safe-action` 的「回工作原点」（`absolute_move X0 Y0`）与「机械回零 `$H`」（`home`，固件 `$22=0` 时自动禁用），监视舱在流式下发运行中提供实时功率/速度 `−10% / 100% / +10%` 按钮（`0x90~0x92`、`0x99~0x9B`）；图片处理新增 `engraving_mode: "outline"` 矢量轮廓描边，图片选“切割”时，由按切割功率逐行扫描整张图，改为提取轮廓后沿轮廓切；文字任务新增 `border_cut: true`（先按雕刻参数生成内文与双线框内圈，再按同材料厚度的 `cut` 推荐参数生成最外圈切割刀路并统一到同一 `G92` 原点，合并计算物理 SHA-256）。
- **验证**：`laser-tools`、`laser-contracts`、`laser-mcp`、`laser-api`、`moss-voice-server` 与前端 `registrationState.test.mjs`、`workbenchTextBorder.test.mjs`、`workbenchLayout.test.mjs`、浏览器及 E2E 测试全部通过；`node scripts/verify.mjs --finish` 通过并快更 `/Applications/MOSS.app`。未连接实机出光验证（`unverified`）。
- **关联**：`crates/laser-tools/src/lib.rs`、`crates/laser-contracts/src/{lib.rs,risk.rs}`、`crates/laser-mcp/src/{dispatch.rs,schema.rs,tests.rs}`、`crates/laser-api/src/generation/{image_upload.rs,text.rs}`、`frontend/src/{registrationState.js,workbenchParams.js,workbenchLayout.js}`、`frontend/src/components/workbench/{WorkbenchHeadJogPanel,WorkbenchMonitorCard,WorkbenchImageTool,WorkbenchTextTool}.jsx`、`frontend/src/pages/{HomePage,DrawPage,TwinPage}.jsx`。

### 补齐画板 100mm 显式幅面透传、AI 记忆固件运动参数及材料实验室风险提示接线（2026-11-27）

- **现象**：创作画板在当前目标行程为 `100×100 mm` 时省略 `work_area_*`，若后端记有上一台大机器的握手行程会被反向覆盖；工作台与材料实验室生成预览未随请求附带连接目标，切换机器或切到空串口目标时会被后端注入旧机器的 `machine_motion`；AI / 语音生成任务省略 `machine_motion` 时后端未回填握手记下的固件最大速度与加速度，且小智语音工具回包、AI 预览窗、严格模式审批卡与材料实验室确认框未完整同步超速、软限位与越界警告。
- **根因与修复**：`DrawPage` 始终显式传入 `work_area_*`，`HomePage` 与 `MaterialLabPage` 生成预览随请求附带当前连接目标字段，`laser-api` 的 `request_matches_verified_connection` 在显式携带不同目标或空目标时拒绝套用旧机器记忆；`verified_connection_value` 与 `with_remembered_work_area` 一并持久化并回填固件 `machine_motion`（最大速度、加速度、转角偏差）；`laser-mcp` 工具返回摘要、`AiPreviewCenter`、`ApprovalCenter`、`SendConfirmDialog`、`approvalJobMonitor` 与 `buildMatrixConfirmPrompt` 全面同步超速、软限位与 `send_result.warnings` 提示（只提示不阻断）。
- **验证**：`laser-api` 新增 AI 省略 `machine_motion` 沿用握手固件最大速度告警、跨目标及空串口目标不套用旧行程单测，`materialLabState.test.mjs` 与 `approvalJobMonitor.test.mjs` 新增风险提示断言，同批修稳 `moss-home` TLS 合成测试连接预热；`node scripts/verify.mjs --finish` 通过。真实多机切换与超速降速未实机出光复测（`unverified`）。
- **关联**：`crates/laser-api/src/connection.rs`、`crates/laser-mcp/src/dispatch.rs`、`crates/laser-api/src/material_lab/preview.rs`、`frontend/src/pages/{HomePage,DrawPage,MaterialLabPage}.jsx`、`frontend/src/components/{AiPreviewCenter,ApprovalCenter}.jsx`、`frontend/src/{aiPreviewState,approvalState,approvalJobMonitor,materialLabState}.js`。

### 工作台移头面板补齐 0.1 / 0.5 mm 微调步长，最近任务支持回填图片与 G-code 任务（2026-11-27）

- **现象**：工作台两点对位合并复用顶部的「现场移头与对刀原点」后，最小点动步长只有 `1 mm`，对准十字标记时无法微调；「最近任务」回填图片或 G-code 任务时只改了材质和功率，未切到对应工具也未带回原图路径、尺寸与转换模式；材料实验室矩阵与测试图案预览在请求显式指向非握手设备目标时仍沿用了旧目标记忆的固件行程。
- **根因与修复**：`WORKBENCH_JOG_STEPS_MM` 扩充为 `[0.1, 0.5, 1, 5, 10]` mm（默认仍为 `1 mm`，上限 `10 mm` 与每次二次确认门禁不变）；`recentTaskRecall`、`recentTaskLabel` 与 `HomePage.jsx::handleRecallTask` 补齐 `source_type === "image"`（切换至图片处理工具并回填原图路径、文件名、宽高、转换方式与高级项）和 `source_type === "gcode"`（切换至已有 G 码并回填刀路路径）的完整回填；`ApiService::remembered_work_area` 按 `request_matches_verified_connection` 核对请求目标。
- **验证**：`registrationState.test.mjs`、`workbenchTextBorder.test.mjs` 与 `laser-api::tests::system_routes::connection_check_reports_soft_limits_homing_identity_and_remembers_firmware_work_area` 通过；`node scripts/verify.mjs --finish` 全部通过并快更本机桌面包。未连接实机验证（`unverified`）。
- **关联**：`frontend/src/registrationState.js`、`frontend/src/workbenchParams.js`、`frontend/src/pages/HomePage.jsx`、`crates/laser-api/src/{connection.rs,material_lab/preview.rs,material_lab_patterns.rs}`。

### 创作画板自动等比缩小时不再拉满机器行程，四周各留 2% 余量（2026-11-26）

- **现象**：导入图形按原尺寸或画板按 0.1 mm/像素超出机器幅面时，自动缩小会正好贴满行程边缘，没有余量。
- **根因与修复**：新增 `auto_fit_margin_mm`（每轴行程的 2%、至少 2 mm），`draw_target_size_mm` 与 `plan_sketch` 原尺寸缩小都改为缩到行程减两侧余量以内，`fit_note` 写明留了余量；能放下的仍 1:1，填了宽高的不受影响。
- **验证**：`laser-api` 全部 269 项通过，`draw_natural_size_is_fitted_into_the_machine_and_explicit_size_is_not`（100 mm 机器缩到 94、400 mm 机器每边 8 mm）与 `draw_vector_imported_shapes_keep_native_size_and_shrink_only_when_too_big`（300 × 150 缩到 96 × 48）已更新。未在真机出光验证。
- **关联**：`crates/laser-api/src/generation/{mod.rs,draw.rs}`、`crates/laser-api/src/tests/preview.rs`。

### 雕刻工作台确认框与加工监视舱接入超速、软限位与机械坐标越界提示（2026-11-26）

- **现象**：创作画板与 AI 预览窗已接入雕刻超速、软限位缺失与机械坐标估算越界提示，雕刻工作台的开刻/续雕确认框与加工监视舱尚未展示这些风险信息。
- **根因与修复**：`workbenchConfirmSendPrompt` 与 `workbenchResumeSendPrompt` 接入预览产物 `artifacts.warnings`（速度超过固件最大速度）和按当前连接目标握手状态预判的 `resolveSoftLimitSendWarning`（固件未报行程且软限位未开启或未知），发送后经 `sendProgressFromResult` 与 `overlay_live_progress` 保留 `send_result.warnings` 并在 `WorkbenchMonitorCard` 预览摘要区与下发进度区展示；只作风险提示，不新增任何拦截，不改 `confirmed` 契约。
- **验证**：`workbenchParams.test.mjs` 新增确认框与监视舱提示用例（超速、软限位预判、无提示干净态、发送后 warnings 展示）；同批修稳 `moss-voice-server` 时序测试 `slow_vad_negative_jev_and_concurrent_job_done_preserve_queued_continuation_and_defer_notice`（固定睡眠改为等待可观测条件，断言不变，连跑 20 次与 4 进程并发压测 0 失败）；`node scripts/verify.mjs --finish` 通过（Rust 1584 项、前端单测 425 项、浏览器测试 20 个文件、回环 E2E 41 项，已快更）。真实机器上的提示触发未实机复测（`unverified`）。
- **关联**：`frontend/src/workbenchParams.js`、`frontend/src/estopResumeState.js`、`frontend/src/pages/HomePage.jsx`、`frontend/src/components/workbench/WorkbenchMonitorCard.jsx`、`crates/laser-api/src/jobs.rs`。

### 创作画板导入的 SVG / DXF 默认按原尺寸 1:1 输出，超出机器行程才等比缩小（2026-11-26）

- **现象**：导入的 SVG / DXF 在宽、高留空时按导出图 0.1 mm / 像素换算，填了宽高也是含四周留边的整幅画板尺寸，CAD 零件无法按图纸原尺寸切出。
- **根因与修复**：`plan_sketch` 新增原尺寸排版：场景里有导入图形且宽、高都留空时按 `moss_vector.canvas_mm_per_unit`（0.25 mm / 画板单位）1:1、不加四周留边，超出 `work_area_*` 整体等比缩小（`auto_fitted`、`fit_note`），结果带 `native_size`；填了宽高与纯手绘画板行为不变。前端导入时写入比例，导入提示与尺寸栏说明同步更新。
- **验证**：`laser-api` 新增 `draw_vector_imported_shapes_keep_native_size_and_shrink_only_when_too_big`（40 × 20 mm 出光范围 1:1、300 × 150 mm 缩到 100 × 50、填宽照旧、纯手绘不变），原有画板矢量测试全过。未在真机出光验证。
- **关联**：`crates/laser-api/src/generation/draw.rs`（`plan_sketch`、`NativeSize`）、`crates/laser-api/src/sketch.rs`（`vector_unit_mm`）、`frontend/src/pages/DrawPage.jsx`、`frontend/src/components/draw/DrawMaterialCard.jsx`。

### 创作画板支持导入 DXF 并修正 SVG 显示框，摄像头画面可设为画板参考底图（2026-11-26）

- **现象**：CAD 零件图（DXF）无法导入画板；导入的 SVG 若原画幅四周有留白，画布显示的图片与实际刀路轮廓错位、被拉伸；摄像头拍到的木牌照片只能干看，不能拿来摆位。
- **根因与修复**：新增 `dxfImport.js` 解析直线、多段线（凸度圆弧）、圆、圆弧、椭圆、样条，按 `$INSUNITS` 换算、外框与孔按嵌套层数定方向，转成与 SVG 相同的 `moss_vector`；SVG 显示改为裁到图形外框（`cropSvgText`）；摄像头页新增“设为画板参考底图”，画板放入锁定半透明的 `moss_reference` 图片，前端导出与后端 `sketch.rs` 都跳过它，永远不雕刻。
- **验证**：前端 `dxfImport.test.mjs` 5 项、`svgImport.test.mjs` 8 项，浏览器 `svg-import`（留白裁框）、`usability-layout`（真实画板导入 DXF 并随场景发送）、`camera`（设为底图后跳到画板并放入）；`laser-api` 新增 `camera_reference_images_are_never_carved`。未在真机出光验证，摄像头与激光平台无标定。
- **关联**：`frontend/src/{dxfImport.js,svgImport.js,drawReference.js,drawConnection.js}`、`frontend/src/pages/{DrawPage.jsx,CameraPage.jsx}`、`crates/laser-api/src/sketch.rs`。

### 补齐硬件证据链五项能力：软限位与机械坐标越界提示、同地址换机重置、AI 记忆固件行程与超速提示（2026-11-26）

- **现象**：固件未报行程且未开软限位时发送缺乏风险提醒，回零机台起点靠边时缺少机械坐标越界预警，同一地址更换另一台雕刻机后仍沿用旧行程与运动参数，AI / 语音省略 `work_area_*` 生成时固定按 100 mm 限制，雕刻速度超过固件最大速度时也无降速偏离提示。
- **根因与修复**：`laser-device` 解析 GRBL `$20/$22/$23`、FluidNC `$CD` 的 `soft_limits` 与 `homing`（`cycle`/`mpos_mm`/`positive_direction`）并在握手发只读 `$I` 读取 `{firmware, version, machine_name}`；`/api/connection/check` 返回 `soft_limits_enabled`、`homing_enabled`、`identity` 并随 `laser_verified_connection` 持久化固件 X/Y 行程供省略 `work_area_*` 的文字、图片、画板、矩阵与测试图案生成路由取用（无记录回退 100 mm，前端显式传参仍手填优先）；发送预检在行程未知且软限位未开/未知或满足回零条件估算机械坐标越界时写入 `send_result.warnings`（只警告不阻断，确认框同步提示）；前端按目标比对 `identity` 在同地址换机时清空旧行程与运动参数并提示，生成预览在速度超过 `machine_motion` 最小轴上限时返回 `warnings` 而不夹紧原速度。默认门禁与 `confirmed` 契约不变。
- **验证**：`laser-device` 新增软限位/回零解析与 `$I` 身份读取测试，`laser-api` 新增发送风险提示不拦截、握手记忆固件行程、超速提示不夹紧三项测试，黄金样本同步新字段，前端 `deviceConnection.test.mjs` 覆盖换机重置；`node scripts/verify.mjs --finish` 通过（Rust 1583 项、前端单测 424 项、浏览器测试 20 个文件、回环 E2E 41 项，已快更）。工作台确认框尚未接入软限位/越界提示（画板与 AI 预览已接）；真实 FluidNC 软限位、回零与 `$I` 上报未实机复测（`unverified`）。
- **关联**：`crates/laser-device/src/{protocol.rs,discovery.rs,connection.rs,probe.rs}`、`crates/laser-api/src/{connection.rs,send.rs,feedback.rs,material_lab_patterns.rs}`、`crates/laser-api/src/generation/{mod.rs,options.rs,text.rs,image_upload.rs,draw.rs}`、`frontend/src/{deviceConnection.js,aiPreviewState.js}`、`frontend/src/components/draw/SendConfirmDialog.jsx`。

### 工作台矢量文字支持多行与外框铭牌，新增最近任务回填并合并重复点动面板（2026-11-26）

- **现象**：工作台矢量文字只有 24 字的单行输入，后端已有的外框 / 铭牌只能靠语音触发；想按昨天的参数再刻一次只能凭记忆重填；监视舱里“现场移头”和“两点对位”各有一套步长与确认方式不同的方向键。
- **根因与修复**：文字改为多行输入（最多 3 行、72 字），新增外框 / 铭牌下拉与木牌尺寸，复用 `/api/text-task/generate` 的 `border` + `width_mm` / `height_mm`（未加外框时请求与签名不变）；新增 `WorkbenchRecentTasks` 读 `action:"recent"` 回填文字、刻法、外框、材料与实际参数，不重发旧刀路；工作台两点对位改用统一移头面板（`RegistrationPanel` 的 `externalJog`），画板页不变。
- **验证**：`laser-api` 新增 `workbench_multiline_text_with_border_fits_the_board`（两行高度、外框内缩 3 mm、切割可生成、木牌太小报错）；前端 `workbenchTextBorder.test.mjs` 3 项；`usability-layout.browser.mjs` 覆盖多行与外框随请求发送、最近任务回填、工作台只剩一套点动。未在真机出光验证。
- **关联**：`frontend/src/components/workbench/{WorkbenchTextTool.jsx,WorkbenchRecentTasks.jsx,WorkbenchMonitorCard.jsx}`、`frontend/src/components/RegistrationPanel.jsx`、`frontend/src/pages/HomePage.jsx`、`frontend/src/workbenchParams.js`。

### 创作画板支持导入 SVG 矢量图并按矢量路径雕刻或切割（2026-11-26）

- **现象**：外部素材（下载的轮廓、Logo、Illustrator / Inkscape / CAD 导出的 SVG）只能转成 PNG 当位图逐行扫，无法用矢量路径做轮廓、填充或带切缝补偿的切割，孔洞也会被当成位图处理。
- **根因与修复**：画板工具栏新增“SVG”：前端 `svgImport.js` 白名单清洗（去脚本、事件属性、外链、`<use>`/`<image>`/`<foreignObject>`/`<text>`）后在 Shadow DOM 里由浏览器 SVG 引擎测量路径、变换、单位与样式，生成带 `customData.moss_vector` 的图片元素；后端 `sketch.rs::push_vector_image` 按元素框、翻转与旋转换算后按画板刻法规划，切割时外轮廓与孔整组切。新契约字段见 api-contracts §3.2；成品尺寸仍按“宽 / 高”，不自动 1:1，DXF 未做。
- **验证**：`laser-api` 新增 `imported_svg_*` 3 项与 `draw_vector_mode_carves_imported_svg_images_with_holes`（孔里不出光、切割走矢量）；前端 `svgImport.test.mjs` 7 项、`svg-import.browser.mjs`（单位与 viewBox、组变换与 CSS 类、奇偶孔洞、开放线、恶意 SVG 不执行脚本、错误提示）、`usability-layout.browser.mjs` 在真实画板导入并随 `scene_json` 发送；`verify.mjs --finish` 全部通过。未在真机出光验证。
- **关联**：`frontend/src/svgImport.js`、`frontend/src/pages/DrawPage.jsx`（`handleImportSvgFile`）、`frontend/src/drawConnection.js`（`hasSceneImageElements`）、`crates/laser-api/src/sketch.rs`。

### 删除比赛遗留的 open_jsjds_website_tool 与重复的 ai_laser_gcode_tool 工具（2026-11-26）

- **现象**：激光 MCP 工具目录里留着只用于早期参赛演示、打开大赛官网的 `open_jsjds_website_tool`，以及与 `generate_text_laser_task_tool` 同一分支的旧别名 `ai_laser_gcode_tool`，在语音中心工具开关里各占一行。
- **根因与修复**：从 `ToolCatalog`、分发、`tool_risk`、严格模式隐藏表、黄金清单 `mcp_tools.json`、Jev 粗筛归组、慢工具垫音判断和前端工具标签中删除这两个工具，`open_app_tool` 说明与别名去掉大赛官网；工具目录由 20 个减为 18 个（默认 17 个）。**破坏性变更**：调用这两个工具名会按未知工具拒绝，文字刻字改用 `generate_text_laser_task_tool`。
- **验证**：`laser-mcp` 29 项、`laser-contracts`、`laser-tools` 单测通过，工具数量与严格模式审计断言同步更新；`verify.mjs --finish` 全部通过（含回环 E2E）。
- **关联**：`crates/laser-tools/src/lib.rs`、`crates/laser-mcp/src/{schema.rs,dispatch.rs,tests.rs}`、`crates/laser-contracts/src/risk.rs`、`tests/golden/mcp_tools.json`、`frontend/src/voiceState/settings.js`。

### Jev 配置收口到语音中心，摄像头导航只在内置链路显示，隐私与家居减负（2026-11-26）

- **现象**：官方小智链路下 Jev 加工反馈判断只能在右上角偏好设置里配，与语音中心两处入口打架；“摄像头”在官方链路下整页只有警告却常驻主导航，易被误认为激光对位相机；隐私与家居里联网插件、声纹标定排在常用项之间。
- **根因与修复**：Jev 一节抽成 `JevSettingsSection`，官方链路放到语音中心“服务”标签，桌面端偏好设置不再显示，仅网页 / 手机等无语音中心环境保留（取代 r32）；`visibleNavItems` 只在 `voice.mode=builtin` 时显示摄像头；隐私与家居顺序改为记忆 → 家居 → 联网查询插件（可选）→ 声纹识别（实验），RAGFlow 标明需自建服务器。功能与默认值不变。
- **验证**：`voiceState.test.mjs`、`uiPolishB.test.mjs`、新增 `sideNavItems.test.mjs`；浏览器 `camera` / `voice-center` / `voice-plugins` 通过，`verify.mjs --finish` 全部通过。未用真实小智设备验证。
- **关联**：`frontend/src/components/{JevSettingsSection.jsx,SettingsModal.jsx,SideNav.jsx,VoiceBuiltinCard.jsx,VoicePluginsCard.jsx}`、`frontend/src/pages/VoicePage.jsx`、`frontend/src/voiceState/settings.js`。

### 机器行程、运动参数与固件能力统一按连接目标分桶取值且手填优先（2026-11-26）

- **现象**：切换连接目标后无法同时保留多台设备的行程与运动参数，再次握手会覆盖用户在数字孪生手填的行程，工作台文字/图片生成与材料实验室标定矩阵未按当前连接目标的有效行程校验，FluidNC 机台 Z 轴判断未读 `$CD` 的 `axes:` 段，`speed_map` 与气泵状态也未在界面展示。
- **根因与修复**：`deviceConnection.js` 与 `fillOptions.js` 改为按 `target_key` 分桶存储（最多 16 台，兼容迁移带 `target_key` 旧行程、握手无运动参数时清空该目标），同一目标行程按“手填 → 固件 → 默认 100 mm”逐轴取值，再次握手只更新 `hardware` 不覆盖 `manual`，孪生页与画板标明来源、提供「恢复为固件值」并在手填大于固件时提示发送仍按固件行程拦截（`check_job_fits_machine` 实时复核不变）；工作台文字/图片与材料实验室矩阵接入当前目标有效行程，后端 `text.rs`、`image_upload.rs` 与 `material_lab` 统一经 `parse_work_area_mm` 校验 `(0, 2000]`；`laser-device` 解析并暴露 `features.axes` 供孪生页优先判定 Z 轴，孪生页与连接弹窗展示气泵状态、`speed_map` 原文及非线性提示（功率换算不变）。
- **验证**：`laser-device` 扩展 `parse_fluidnc_yaml_and_grbl_limits_extract_limits_and_features`（`features.axes`），`laser-api` 新增 `text_image_and_matrix_preview_validate_work_area_bounds_and_allow_large_format`；前端 `deviceConnection`、`fillOptions`、`materialLabState`、`twinState`、`uiPolishB` 覆盖分桶、手填优先、恢复固件值、16 目标淘汰与矩阵超限拦截；在仅含本改动的隔离工作树跑 `node scripts/verify.mjs --finish --no-update` 与回环 E2E 全部通过（Rust 1572 项、前端单测 406 项、浏览器测试 19 个文件、E2E 41 项）。真实 FluidNC 行程与 `axes` 上报未实机复测（`unverified`）。
- **关联**：`crates/laser-device/src/protocol.rs`、`crates/laser-api/src/{connection.rs,material_lab_patterns.rs}`、`crates/laser-api/src/generation/{text.rs,image_upload.rs}`、`crates/laser-api/src/material_lab/preview.rs`、`frontend/src/{deviceConnection.js,fillOptions.js,materialLabState.js,twinState.js,workbenchParams.js,main.jsx}`、`frontend/src/pages/{HomePage.jsx,DrawPage.jsx,TwinPage.jsx,MaterialLabPage.jsx}`、`frontend/src/components/{CalibrationWizard.jsx,DeviceConnectionModal.jsx,draw/DrawMaterialCard.jsx,workbench/WorkbenchImageTool.jsx}`、融合技术书 r65。

### 修复机器行程跨目标沿用、断点续雕行号偏差及画板严格模式取消门禁（2026-11-26）

- **现象**：连接过大幅面机器或在孪生页手填大行程后切换到不报 `$130/$131` 的 100 mm 机器时，创作画板仍沿用旧行程并可能生成超幅面刀路，后端 `/api/draw/preview` 也未限制 `work_area_*` 上限；断点续雕按 `lines_sent + 1` 而非设备确认的 `resumable_from_line + 1` 显示起始行且对 `failed` / 无边界任务误显按钮；严格模式审批通过或发送遇到 `HTTP 0` 时画板隐藏「取消任务」，孪生页运行中切回演示刀路会清掉急停目标任务，语音套系缺模型时未隐藏「用这套」，孪生页还在 `setMachineLimits` 回调内写存储。
- **根因与修复**：`deviceConnection.js` 与 `TwinPage` 将实机握手和手填行程绑定到连接目标 `target_key`，目标不一致、握手未报行程或单轴缺失时对应轴回退 100 mm，并将 `writeWorkspaceLimits` 移出状态回调；后端 `/api/draw/preview` 对 `work_area_width_mm` / `work_area_height_mm` 增加 `(0, 2000]` 有限数校验，越界或非有限数直接返回 400（保持 `check_job_fits_machine` 未知放行不变）。`estopResumeState.js`、`HomePage` 与 `DrawPage` 统一改用 `resumable_from_line + 1` 并对齐后端 `cancelled` + `can_resume` + `device_hold_ln` 门禁；画板在 `202 approval_required` 后保留预览结果、轮询作业状态并联动 `activeJobs`，状态未知时保留「取消任务」；孪生页运行中禁用并拒绝切回演示刀路，`ModelPairingGuide` 缺模型分支移除「用这套」按钮。
- **验证**：`laser-api` 新增 `draw_preview_rejects_out_of_range_or_invalid_work_area_with_400`，前端 `deviceConnection`、`estopResumeState`、`twinState`、`modelPairingGuide`、`uiPolishB` 与 `voice-center.browser.mjs` 补齐行程绑定目标回退、续雕门禁与起始行、严格模式取消按钮及缺模型隐藏断言；`node scripts/verify.mjs --finish` 通过（Rust 1571 项、前端单测 405 项、浏览器测试 19 个文件、回环 E2E 全部通过并已快更）。真实大幅面控制器行程上报与断点续雕未实机出光复测（`unverified`）。
- **关联**：`crates/laser-api/src/generation/{mod.rs,draw.rs}`、`frontend/src/{deviceConnection.js,estopResumeState.js,twinState.js,main.jsx}`、`frontend/src/pages/{DrawPage.jsx,HomePage.jsx,TwinPage.jsx}`、`frontend/src/components/{ApprovalCenter.jsx,DeviceConnectionModal.jsx,draw/DrawSendCard.jsx,voice-builtin/ModelPairingGuide.jsx}`、融合技术书 r64。

### 统一雕刻工作台及全站各页面选择框高度、网格列数与边缘对齐（2026-11-26）

- **现象**：雕刻工作台「矢量文字」三列参数因“对刀起点”带 20px 图标导致下拉框下沉错位，「图片处理」套用 3 列网格导致右侧留出 1/3 空洞，「填充与走刀设置」长标签折行把同行输入框顶成一高一低，「材质与参数」内嵌额外描边套框使左边缘缩进 16px 且隐藏厚度时只占半宽，「加工反馈」卡内重复出现两次标题；此外创作画板光栅转换方式与行间距未并排且材料库下方存在双倍间距，材料实验室非光栅模式与双轴矩阵存在列尾空洞，语音中心与连接弹窗并排下拉框和输入框/按钮存在 2px 高度差。
- **根因与修复**：在 `15-addenda-2026-11.css` 统一工作台、画板、实验室、语音中心、数字孪生与连接/材料弹窗中并排 `<input>`、`<select>` 与同行图标按钮的盒高、标签行 20px 最小高度与底边对齐；`WorkbenchImageTool` 与 `DrawMaterialCard` 光栅参数改用 2 列对称网格（奇数尾项自动跨满整行），`.tool-body` 改为 `12px` 纵向 flex 间距并消除画板 `.material-library-label` 双倍下边距；去掉 `WorkbenchMaterialCard` 内层 `.wb-box-6` 的嵌套边框与内边距，`.wb-grid-2`、`.lab-grid` 与 `.lab-grid-2` 在少一项时自动铺满整行；`WorkbenchHeadJogPanel` 补齐 `select-input` 并右对齐原点动作；`FeedbackPanel` 新增 `showHeading`（`HomePage` 传 `false` 去重标题）并统一曜石输入框样式。
- **验证**：`uiPolishB.test.mjs` 新增工作台与画板 2 列参数网格、点动步长 `select-input` 类名与反馈面板去重标题断言；`node scripts/verify.mjs --finish` 通过并快更本机桌面包。纯前端排版与样式收口，不涉及硬件实机协议变更。
- **关联**：`frontend/src/pages/HomePage.jsx`、`frontend/src/components/FeedbackPanel.jsx`、`frontend/src/components/draw/DrawMaterialCard.jsx`、`frontend/src/components/workbench/{WorkbenchImageTool,WorkbenchHeadJogPanel,WorkbenchMaterialCard,WorkbenchTextTool}.jsx`、`frontend/src/styles/15-addenda-2026-11.css`、`frontend/tests/uiPolishB.test.mjs`。

### 已连接小智设备支持移除并将已撤销设备折叠收起（2026-11-26）

- **现象**：语音中心「已连接设备」中，不再使用的已允许或误触发的待允许小智设备只能撤销而无法从列表移除，已撤销记录混排在主表中也影响日常查看。
- **根因与修复**：`RuntimeDb::delete_voice_device`、`BuiltinVoice::remove_device` 与桌面主窗口命令 `voice_device_remove` 支持移除 `allowed` / `pending` 设备——立即断开在线会话，同事务作废未消费语音审批、删除仅针对该设备的待推送固件与内存资源包、删除 `voice_devices` 行（含四类快照）及 `builtin_device_prefs` 快捷偏好，保留对话记录、长期记忆与声纹资料；移除后旧 token 因连接校验 `allowed` 记录而自然失效，设备再次连入按新设备进入 `pending`（开启自动允许时直接放行）。`revoked` 设备在后端事务内拒绝移除（409 `voice_device_revoked`）以防绕过撤销；前端仅在 `allowed` / `pending` 行显示需确认的「移除」按钮，并将 `revoked` 设备统一收入底部默认折叠的「已撤销（N 台）」分组（保留「重新允许」）。
- **验证**：新增 `remove_device_clears_records_prefs_approvals_deliveries_rejects_revoked_and_reenters_pending`（moss-voice-host）与 `removed_device_old_valid_hmac_token_cannot_open_ws_session_and_staged_assets_clear`（moss-voice-server），前端补 `voiceState`、`uiModalAndScrollFixes` 与 `voice-center.browser.mjs` 断言；`node scripts/verify.mjs --finish --no-update` 通过（Rust 1570 项、前端单测 404 项、浏览器测试 19 个文件、回环 E2E 全部通过；因工作区含其他会话未提交改动未快更）。真实小智移除后重连未实机复测（`unverified`）。
- **关联**：`crates/laser-runtime/src/db/voice.rs`、`crates/moss-voice-server/src/{lib.rs,wake_assets.rs}`、`crates/moss-voice-host/src/builtin/devices.rs`、`apps/desktop/src-tauri/src/{voice_builtin.rs,lib.rs}`、`frontend/src/{voiceApi.js,voiceState/devices.js}`、`frontend/src/components/voice-builtin/{BuiltinDevicesPanel.jsx,useBuiltinStatus.js}`、内置语音技术书 n134。

### 画板尺寸跟随雕刻机最大行程联动及全站操作门禁、后台轮询与弹窗焦点收口（2026-11-26）

- **现象**：创作画板尺寸上限写死 100 mm、取消按钮未按运行态门禁且中断后缺断点续雕；材料实验室 X/Y 轴选重不自动互换、改参数缺未保存与还原提示；数字孪生工作流下拉框切不回内置演示刀路；语音中心未激活场景套系缺模型时仍显示“用这套”、3 处折叠/隐藏面板切走后持续轮询、隐私与家居子卡缺脏状态提示；工作台文件上传后仍显示“未选择任何文件”、文字与画板空文本可点生成、5 个弹窗未锁 Tab 焦点循环。
- **根因与修复**：`deviceConnection.js` 新增全局工作区行程同步（握手探测到 `$130/$131` 或 `max_travel_mm` 时自动广播更新），画板宽高上限、占位符与 `validateDrawDimensions` 动态跟随雕刻机最大行程并在非默认幅面下透传 `work_area_width_mm` / `work_area_height_mm`；`DrawSendCard` 仅在 `jobActive` 显示取消任务并在有断点时提供 `action: "resume"` 续雕；`LabMatrixSettings` 选重轴自动互换，`LabParamsPanel` 新增 `isCellEditorDirty` 未保存标记与还原按钮；`TwinPage` 下拉首项支持切回 `DEMO_GCODE`；`ModelPairingGuide` 为未激活套系展示缺模型一键下载，`VoiceSpeakerCard` / `VoiceHomeApprovalCard` / `VoiceFirmwareCard` 增加 `active` 与 `!document.hidden` 门禁，隐私子卡接入 `useVoiceDirty`；工作台与画板补齐空文本生成门禁、自定义文件选择按钮及共享 `useModalFocusTrap` 焦点锁定。
- **验证**：`deviceConnection`、`drawConnection`、`materialLabState`、`modelPairingGuide` 与 `uiPolishB` 新增行程同步、画板尺寸校验、断点续雕、轴自动互换、参数脏状态、套系缺模型提示、折叠轮询门禁及弹窗 Tab 焦点循环单测；`node scripts/verify.mjs --finish` 通过。真实大幅面控制器行程上报与断点续雕未实机出光复测（`unverified`）。
- **关联**：`frontend/src/{deviceConnection,drawConnection,materialLabState}.js`、`frontend/src/components/useModalFocusTrap.js`、`frontend/src/pages/{HomePage,DrawPage,MaterialLabPage,TwinPage,VoicePage}.jsx`、`frontend/src/components/draw/{DrawMaterialCard,DrawSendCard,SendConfirmDialog}.jsx`、`frontend/src/components/material-lab/{LabMatrixSettings,LabParamsPanel}.jsx`、`frontend/src/components/voice-builtin/ModelPairingGuide.jsx`。

### 修复数字孪生开关状态误报、Colab 旧模型残留、画板覆盖切割选择、手机网页隐藏串口及画板光栅参数丢失（2026-11-26）

- **现象**：数字孪生页在 FluidNC 接了急停但未接安全门或未返回完整特征时误报“无限位或控制开关”；Colab 联动去掉自定义模型输入框后仍回传历史自定义模型名；创作画板插入图片或切换表面通用材料时写回覆盖用户原选的“切割”；安卓浏览器访问电脑端时串口连接被隐藏且被强制改为网络；画板新增的网点与灰度光栅参数未被后端持久化保留。
- **根因与修复**：`/api/connection/check` 的 `features` 补齐 `has_estop_or_fault_pin`，`TwinPage` 去掉对不存在的 `homing_enabled` / `axes` 的读取并在未连接、GRBL 或旧后端缺 `features` 时将状态记为 `unknown`，不再给出“无限位或控制开关”否定判断；Colab 笔记本固定忽略请求模型字段，`colabSettingsForm` 与 `colabSavePayload` 统一归一写入 `qwen3-vl-8b`、`qwen3-tts`、`moss`；`DrawPage` 移除覆写 `form.vector_style` 的副作用，统一通过 `effectiveDrawVectorStyle` 计算当前生效刻法，删图后自动恢复“切割”；`DeviceConnectionModal` 改用 `isHostSerialAvailable`，仅在 Tauri 安卓本地宿主（非 `isRemoteMode()`）隐藏串口；`draw_state.rs` 的 `FORM_KEYS` 补齐 `halftone_cell_mm`、`halftone_angle_deg`、`gray_min_power_percent`。
- **验证**：`laser-api` 新增 FluidNC `has_estop_or_fault_pin` 暴露与画板光栅参数往返保存单测，`twinState`、`voiceState`、`drawConnection`、`deviceConnection` 与 `uiModalAndScrollFixes` 补齐前端单测（含两轴机 Z 行程等于易速默认值时不显示 Z 轴）；`node scripts/verify.mjs --finish` 通过（Rust 1568 项、前端单测 400 项、浏览器测试 19 个文件、回环 E2E 全部通过并已快更）。真实 FluidNC 急停接线与安卓手机浏览器串口未实机复测（`unverified`）。
- **关联**：`crates/laser-api/src/{connection.rs,draw_state.rs}`、`docs/developer/api-contracts.md`、`frontend/src/{twinState,drawConnection,deviceConnection,authSession}.js`、`frontend/src/voiceState/localModels.js`、`frontend/src/pages/{TwinPage,DrawPage}.jsx`、`frontend/src/components/DeviceConnectionModal.jsx`。

### 新增小智新设备接入全局居中确认弹窗、允许后宽限期免重启直连与可选自动允许新设备开关（2026-11-26）

- **现象**：新小智首次连入内置语音服务记为“待允许”时，只有打开“语音中心 → 设备”才能看到允许按钮，在工作台或画板等页面缺少居中弹窗提示；点击允许后设备因开机 OTA 未拿到 token，必须手动按硬件重启键才能连上；多设备测试场景下缺少可选的自动允许新设备开关。
- **根因与修复**：顶层 `main.jsx` 挂载 Portal 居中模态框 `VoiceDeviceAllowModal`（防冒认核对提示、多台排队切换、备注名、允许并记住、拒绝接入或经确认开启自动允许，初始焦点落在备注名防回车误放行，允许成功 1.5 秒反馈，允许后改名/保存开关失败单独分段提示）；`DbRegistry::allow_tokenless_session` 仅在 `allowed`、非空 `client_id` 严格一致、`decided_at` 7 天宽限期内且允许后尚未完成绑定 OTA（`info_at` 为空或早于 `decided_at`）时放行无 token WebSocket 直连（带无效/过期 token 照旧拒绝，无 token 会话不下发拍照识图）；`BuiltinLocal` 新增 `auto_allow_devices`（默认 `false`，开启须确认，仅对后续新连入设备生效，不放行存量 `pending` 与 `revoked` 设备）。
- **验证**：`moss-voice-host` 新增 `auto_allow_devices_and_tokenless_grace_period_for_bound_allowed_device` 单测，`uiModalAndScrollFixes.test.mjs` 新增 `VoiceDeviceAllowModal`、`selectPendingVoiceDevices` 与 `executeAllowVoiceDevice` 确认及分段报错断言，新增 `voice-device-allow.browser.mjs` 覆盖初始焦点、回车防误放行、多台队列草稿隔离、360px 无溢出与成功反馈；`node scripts/verify.mjs --finish` 通过（Rust 1568 项、前端单测 400 项、浏览器测试 19 个文件、回环 E2E 全部通过并已快更）。真实小智固件在宽限期内无 token 免重启唤醒未实机复测（`unverified`）。
- **关联**：`crates/moss-voice/src/settings.rs`、`crates/moss-voice-server/src/{lib.rs,ota.rs,session/connect.rs}`、`crates/moss-voice-host/src/builtin/{devices.rs,models.rs}`、`frontend/src/components/VoiceDeviceAllowModal.jsx`、`frontend/src/components/voice-builtin/BuiltinDevicesPanel.jsx`、`frontend/src/voiceState/devices.js`、内置语音技术书 n133。

### 清理全站无效参数框并按模型、设备与访问身份精确门禁控件（2026-11-26）

- **现象**：材料实验室与 Colab 联动保留了后端未消费的参数框，且工作台、创作画板、数字孪生、偏好设置与语音中心在当前模式、硬件固件、模型能力或局域网只读身份不支持时仍渲染无效选项或置灰死按钮。
- **根因与修复**：删除材料实验室未参与刀路生成的最小功率/空移速度/二值阈值与 Colab 固定模型覆盖框，补齐画板光栅模式行间距/网点/灰度参数并在画布含插入图片时拦截矢量切割、引导光栅回退；`GET /api/system/info` 与 `GET /api/jobs/stop-targets` 新增 `can_edit_operator_settings`、`can_write_reference_data`、`can_acknowledge_stop` 权限字段，前端按表面通用条目、单向扫描、直通模式、凸包轮廓、FluidNC 能力、2 轴/GRBL 遥测、Android 宿主、内置语音/严格模式工具暴露范围、千问克隆/系统音色、热词/快速回答/Jev 半截话支持范围、在线小智屏幕能力与离线 `mcp=false` 宣告及本地 `qwen3_tts_1_7b` 五档指令语速动态显隐控件，不改既有存储与安全门禁。
- **验证**：`laser-api` 新增权限字段与含图画板拒切单测，`uiPolishB`、`fillOptionsPanel`、`materialLabState`、`engraveRoute`、`voiceState` 与 `voice-center.browser.mjs` 同步新增全站门禁断言；`node scripts/verify.mjs --finish` 通过。真实激光机与小智多固件设备现场表现未实测（`unverified`）。
- **关联**：`crates/laser-api/src/routes/system.rs`、`crates/laser-api/src/generation/draw.rs`、`frontend/src/{authSession,fillOptions,drawConnection,materialLabState,calibrationWizard,workbenchParams,deviceConnection,jobProgressState}.js`、`frontend/src/voiceState/{sections,localModels,devices,settings,modelSources}.js`、融合技术书 r63、内置语音技术书 n132。

### 修复自定义下拉框 `<optgroup>` 分组丢失、校准矩阵网格键盘可访问性及语音中心隐藏标签后台轮询（2026-11-26）

- **现象**：本地合成音色下拉框（`#voice-local-speaker`）按语种和方言拆分的 `<optgroup>` 标题在 `ObsidianSelectHost` 自定义浮层中被丢弃，所有音色混为扁平长列表；材料实验室 `LabMatrixGrid` 使用内联固定宽度 `<div>` 单元格，多列时撑破卡片且无法用键盘聚焦选格；`FillOptionsPanel`、`VoiceHomeCard`、`VoiceHomeApprovalCard`、`VoiceContextCard`、`VoiceAgentCard` 存在漏挂 `.btn` 基类的裸按钮，`LocalTtsSettings` 存在 1 条 `react-hooks/exhaustive-deps` ESLint 警告，且 `VoiceMcpCard` / `VoiceAgentCard` 在未激活的“扩展”标签页下仍持续后台轮询。
- **根因与修复**：`ObsidianSelectHost` 的 `buildSelectOptions` 读取父级 `<optgroup label>` 并在浮层列表中渲染 `.ob-select-group-label` 分组小标题；`LabMatrixGrid` 改为横向可滚动容器与 `<button type="button" class="lab-matrix-cell">`；补齐上述 5 个组件的 `.btn` / `.voice-link-btn` 样式类，将 `LocalTtsSettings` 的 `cancelPendingTrial` 收进 `useCallback` 清零全库 ESLint 警告，`LocalTtsVoicesModal` 单语种模型不再逐行重复渲染语种胶囊并将内部代号移入悬停提示；`VoicePage` 向 `VoiceMcpCard` 与 `VoiceAgentCard` 传入 `active={activeTab === "features"}`，非激活标签页与最小化隐藏窗口（`document.hidden`）暂停周期轮询。不改外部接口与设置契约。
- **验证**：`uiModalAndScrollFixes.test.mjs` 新增 `buildSelectOptions` `<optgroup>` 分组解析断言，`uiPolishB.test.mjs` 新增 `LabMatrixGrid` 按钮语义、按钮类名完整性与扩展标签激活态轮询门禁断言；`npm --prefix frontend run lint` 0 warning，`node scripts/verify.mjs --finish` 通过。
- **关联**：`frontend/src/components/ObsidianSelectHost.jsx`、`frontend/src/components/material-lab/LabMatrixGrid.jsx`、`frontend/src/components/FillOptionsPanel.jsx`、`frontend/src/components/voice-builtin/LocalTtsSettings.jsx`、`frontend/src/components/LocalTtsVoicesModal.jsx`、`frontend/src/components/VoiceMcpCard.jsx`、`frontend/src/components/VoiceAgentCard.jsx`、`frontend/src/components/VoiceHomeCard.jsx`、`frontend/src/components/VoiceHomeApprovalCard.jsx`、`frontend/src/components/VoiceContextCard.jsx`、`frontend/src/pages/VoicePage.jsx`。

### 修复双显卡笔记本本地声音克隆误用核显及 Windows 编译告警（2026-11-25）

- **现象**：在带核显与独显的双显卡 Windows 笔记本上，本地声音克隆引擎 `audiocpp_server` 固定传 `device = 0` 会落在核显（`type = "igpu"`）导致合成比实时慢数倍，且 Windows 目标编译 `moss-voice` 存在条件编译告警。
- **根因与修复**：`AudioCppWorker` 启动前通过 `--list-devices --json` 探测后端设备（支持 `MOSS_AUDIOCPP_DEVICE` 覆盖），优先选择独立显卡（`type = "gpu"`）而非核显（`igpu`）；`moss_voice::audio_cpp` 为 Unix 专属孤儿进程回收函数补齐 `#[cfg(...)]`。
- **验证**：`moss-voice-providers` 新增双显卡设备挑选单测（核显共享内存大于独显显存时仍选独显），`verify.mjs --finish` 通过，并在 Windows RTX 4060 实机验证克隆合成通过。
- **关联**：`crates/moss-voice-providers/src/audio_cpp.rs`、`crates/moss-voice/src/audio_cpp.rs`、内置语音技术书 n131。

### 本地语音合成新增 Qwen3-TTS 1.7B 离线声音克隆模型（2026-11-25）

- **现象**：已接入的本地 `qwen3_tts_0_6b` / `1.7B` 为固定 9 音色 `CustomVoice` 变体，断网离线场景下无法用一段本机参考录音克隆任意人声（如 550W 原声或自有录音）。
- **根因与修复**：`local_models::CATALOG` 新增第 30 项 `qwen3_tts_1_7b_clone`（`Qwen3-TTS-12Hz-1.7B-Base` Q8_0 GGUF，Apache-2.0，支持 `hf-mirror` 与 ModelScope 回退），按需下载并校验 `audio.cpp v0.9.6` 免 Python 跨平台运行时（Metal / Vulkan / CPU，删模型时自动清理受管运行时）；新增 `moss_voice::audio_cpp` 与 `moss_voice_providers::audio_cpp`（`AudioCppWorker` / `AudioCppTts`），经 `127.0.0.1` 回环 SSE 流式输出 24 kHz PCM 并在插话打断时即刻断流；复用 `voice_builtin_models_test("local_tts_clone")` 校验保存 3～30 秒 WAV 参考录音、支持自动识别参考原话及免重启热切换（有台词走 ICL 对齐，留空走 `x_vector_only_mode`），前端按 n129/n130 隐藏无关音色/语速项并提供上传、改台词与当场试听。默认合成模型不变。
- **验证**：`moss-voice`、`moss-voice-providers`、`moss-voice-host` 新增运行时清理、24-bit WAV 校验、SSE 流式克隆与打断取消、运行期删除门禁与诊断包脱敏单测，`voiceState.test.mjs` 与 `voice-center.browser.mjs` 新增离线克隆交互断言；`verify.mjs --finish` 通过。Windows 端与真实小智设备播报未实测（`unverified`）。
- **关联**：`crates/moss-voice/src/audio_cpp.rs`、`crates/moss-voice/src/local_models.rs`、`crates/moss-voice-providers/src/audio_cpp.rs`、`crates/moss-voice-host/src/builtin/{conversation.rs,models.rs,tts_preview.rs}`、`frontend/src/components/voice-builtin/LocalTtsSettings.jsx`、内置语音技术书 n131。

### 设备没有的快捷控制、只有一种的音色筛选不再显示，叠加功能缺前提时提示（2026-11-25）

- **现象**：小智不支持的音量 / 亮度 / 主题 / 按键拾音模式按钮仍显示为置灰；单音色或单语种合成模型的“语言包与试听”里仍有点了没用的语种 / 性别筛选；本地判停没开时勾“命令词抗噪”不生效却没提示。
- **根因与修复**：`builtinDeviceControlsView` 新增 `show*`，设备在线且已上报工具清单时缺的控制项不渲染，离线或清单未读到时照旧置灰；`LocalTtsVoicesModal` 只在有多种语言 / 性别 / 音色时显示对应筛选；新增 `localAddonPrereqNote`，命令词抗噪 / 前端降噪缺前提时在开关下提示“勾上也不生效”。不改后端与设置契约。
- **验证**：`voiceState.test.mjs` 新增设备控制项显示规则与缺前提提示单测，`localTtsVoicesModal.test.mjs` 断言筛选按能力渲染；`verify.mjs --finish` 通过（含浏览器测试）。未连真实小智核对不同固件的工具清单（`unverified`）。
- **关联**：`frontend/src/voiceState/devices.js`、`frontend/src/components/voice-builtin/BuiltinDevicesPanel.jsx`、`frontend/src/components/LocalTtsVoicesModal.jsx`、`frontend/src/voiceState/localModels.js`、内置语音技术书 n130。

### 单音色本地合成模型不再显示音色栏（2026-11-25）

- **现象**：选 Matcha、MOSS 原声这类只有一个音色的合成模型时，“5. 语音合成模型包”下仍占一行显示“所选合成模型只有一个音色”，没有可调的东西。
- **根因与修复**：`LocalTtsSettings` 只在多音色模型时渲染音色栏，单音色模型把“查看语言包与试听”入口挪到试听那一行；与不支持调语速时不显示语速框（n126）一致，没有的设置项都不显示。
- **验证**：`localTtsVoicesModal.test.mjs` 断言音色栏 / 语速框按能力渲染、单音色保留语言包入口且不再有占位灰字；`verify.mjs --finish` 通过。
- **关联**：`frontend/src/components/voice-builtin/LocalTtsSettings.jsx`、内置语音技术书 n129。

### 修复本地 MOSS 原声（`moss_vits`）一字一顿与变调多音错读，Qwen3-TTS 方言音色从普通话分组独立标出（2026-11-25）

- **现象**：本地 `moss_vits` 合成日常句子时词与词之间一字一顿、句首粘连变调，且“切不透”“调好”“你好”等词声调不对；Qwen3-TTS 的 `Eric（四川）` 与 `Dylan（北京）` 混在“中文普通话”组里，误选后播报变成四川话方言。
- **根因与修复**：`vits-zh-hf-fanchen-C/lexicon.txt` 仅含多音词而缺常见双音/三音单音词，原 `derived-v1` 在所有单字与词条前硬加 `▁` 导致未登录词逐字塞入空格并在句首产生训练前端不存在的前导空格；现升级为 `derived-v2`（自动清理旧 `derived-v1`），经 `build_vits_bopomofo_lexicon` 补齐高频词组、普通话变调与多音修正（`切不透 qiē bú tòu`、`调好 tiáo hǎo`），`normalize_text` 增补日历日期与负号中文转写，改由 `insert_word_boundaries` 仅在真实词间插入 `▁`（保持 `<YYYY>年` 与负数紧贴匹配 `date.fst` / `number.fst`）、多句按句末标点分句合成、空可朗读内容按失败回退并将 VITS 随机噪声压至 `0.5 / 0.5`；`tts_voices` 将 `Dylan（北京口音）` 与 `Eric（四川话·非普通话）` 拆入 `zh-dialect` 分组（`recommended_for_zh = false`），试听缓存升至 `v3`。
- **验证**：`moss-voice-local` 新增 VITS 注音词表变调/多音覆盖、词界空格与日期负号转写、句界切分及 `derived-v2` 缓存清理单测，`moss-voice` 新增方言音色分组断言；`verify.mjs --finish` 通过。未在真实小智硬件与更新后的 Windows 机器复测（`unverified`）。
- **关联**：`apps/moss-voice-local/src/vits_zh.rs`、`apps/moss-voice-local/src/kokoro_prosody.rs`、`apps/moss-voice-local/src/main.rs`、`crates/moss-voice/src/tts_voices.rs`、`crates/moss-voice/src/local_models.rs`、内置语音技术书 n127。

### 新安装默认与“推荐”的本地合成模型改为 Qwen3-TTS 1.7B（2026-11-25）

- **现象**：新安装默认和界面“推荐”的合成模型是 Kokoro v1.0，声音不如 Qwen3-TTS 自然，也不能按指令调语速。
- **根因与修复**：`BuiltinLocal::new_install` 的合成改为 `qwen3_tts_1_7b`（音色 0 Vivian），前端 `RECOMMENDED_LOCAL_MODELS.tts`、推荐行与 `MODEL_COMBOS` 第一套同步改为 1.7B；`BuiltinLocal::default()` 仍是 Kokoro，老用户已保存或未写入文件的设置都不变。第一套不再写 Kokoro 时实测的“说完约 2.4 秒”。
- **验证**：`new_install_picks_the_measured_combo_but_existing_users_keep_theirs` 改为断言 1.7B 与音色 0 且 `Default` 仍为 Kokoro，`voiceState.test.mjs` 断言推荐改为 1.7B；真实 1.7B 经 `speech worker` 约 3 倍实时流式合成；`verify.mjs --finish` 通过。Windows 与无显卡电脑的合成速度未实测（`unverified`）。
- **关联**：`crates/moss-voice/src/settings.rs`（`BuiltinLocal::new_install`）、`frontend/src/voiceState/modelSources.js`（`RECOMMENDED_LOCAL_MODELS`、`MODEL_COMBOS`）、`docs/user/quick-start.md`、内置语音技术书 n128。

### 新增本地合成模型 Qwen3-TTS 1.7B 并按说话指令调语速，不支持调语速的模型不再显示语速框（2026-11-25）

- **现象**：Qwen3-TTS 0.6B 不支持调语速，语速框却仍显示（上一版是置灰）；想要 Qwen3 的音色又想调语速没有办法。
- **根因与修复**：`speech.cpp v0.10.1` 的 Qwen3-TTS 拒收 `speed`，只有 1.7B 接受说话指令 `instructions`。`CATALOG` 新增第 29 项 `qwen3_tts_1_7b`（Q8_0 2.29 GB，Apache-2.0，与 0.6B 共用运行时与 9 个音色），`speech_tts_instructions` 把语速分五档换成指令（实测约 0.54x～1.19x，加速最多约 1.2 倍）；模型状态新增 `speed_adjustable`，为 `false` 时前端不显示语速框。默认合成模型不变。
- **验证**：真实 1.7B 模型经 `speech` 实测五档指令时长（同句 3 个种子），新增 `worker_sends_speaking_instructions_for_qwen3_tts_1_7b`、`qwen3_tts_1_7b_maps_speed_to_coarse_instructions_and_0_6b_never_gets_any` 与目录、前端分组 / 删除提示单测；`verify.mjs --finish` 通过。未在真实小智设备上收听（`unverified`）。
- **关联**：`crates/moss-voice/src/local_models.rs`（`qwen3_tts_1_7b`、`tts_speed_adjustable`、`speech_runtime_root`）、`crates/moss-voice/src/tts_voices.rs`（`speech_tts_instructions`）、`crates/moss-voice-providers/src/speech_cpp.rs`、`crates/moss-voice-host/src/builtin/conversation.rs`、`frontend/src/components/voice-builtin/LocalTtsSettings.jsx`、内置语音技术书 n126。

### 修复千问 / 百炼语音合成与声音克隆的 SSRF 防护、模型音色绑定及跨区复用边界（2026-11-25）

- **现象**：非流式回退下载 `output.audio.url` 未固定 DNS 解析且回环网关未拦内网 HTTPS，插话打断时流式下载未立即终止；克隆音色下拉点选未联动切换绑定的 `target_model`、切换模型残留不兼容音色、跨分区复用会双向误推非千问或无语音端点的地址、保存时可能跨账号串入克隆音色缓存，且 24-bit / 扩展头 WAV 录音在本地被误拒。
- **根因与修复**：`download_fallback_audio` 异步解析并校验全部 IP 非私网/回环后用 `.no_proxy().redirect(Policy::none()).resolve_to_addrs(...)` 固定地址在剩余总超时内下载，`DashscopeTts::speak` 监听接收端关闭即刻断流并按响应头区分 SSE 与裸 WAV/JSON；`enroll_voice` 轮询缺省状态改为 `DEPLOYING` 并跑满 60 秒总预算，本地 WAV 头解析兼容 24/32-bit PCM 与 `WAVE_FORMAT_EXTENSIBLE`；后端五处入口统一拦截纯对话网关、`token-plan.*` 与 `sk-sp-` 密钥，前后端校验克隆音色模型前缀与 `_v3.1` 系统音色范围、点选克隆音色自动同步 `model`、收紧跨区复用并按 `savedFromVoicesKey` 隔离缓存，同步补齐架构与规范文档。
- **验证**：`dashscope` 新增 24-bit/扩展头 WAV、流式打断即停、轮询缺省状态等待与回环/DNS 内网拦截测试，`moss-voice` 新增纯对话网关与异模型音色拦截测试，`voiceState.test.mjs` 与 `voice-center.browser.mjs` 新增跨服务商复用隔离及点选克隆音色联动模型断言；`verify.mjs --finish` 通过。未用真实千问云端账号与小智真机实测（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/dashscope.rs`、`crates/moss-voice/src/models.rs`、`crates/moss-voice-host/src/builtin/models.rs`、`frontend/src/voiceState/sections.js`、`frontend/src/components/voice-builtin/BuiltinModelGroup.jsx`、内置语音技术书 n125。

### 本地合成音色改为按名称下拉，Qwen3-TTS 语速框置灰，新增按当前音色和语速试一句（2026-11-25）

- **现象**：“5. 语音合成模型包”下的音色是编号输入框，Qwen3-TTS 的标签塞进 9 个音色说明、把两栏撑歪；Qwen3-TTS 不支持调语速但语速框照样能改；想听新语速只能先保存再跑连贯试跑，语言包与试听弹窗的试听固定 1.0x。
- **根因与修复**：音色与语速抽成 `LocalTtsSettings`，音色读该模型音色表做按语种分组的名称下拉（`localTtsSpeakerGroups`，读不到退回编号框），`localTtsSpeedFixed` 为真时语速框置灰并写明原因；新增“按当前音色和语速试一句”，`local_tts_preview` 接受可选 `speed`（0.5～2.0，越界 400），非 1.0 时当场合成、不读也不写 1.0x 试听缓存，Qwen3-TTS 固定 1.0。保存口径不变：对话、连贯试跑与弹窗“当前启用”仍只认已保存的设置。
- **验证**：`local_runtime_tests` 补非 1.0x 不拿缓存冒充、越界语速拒绝、不覆盖缓存；`voiceState.test.mjs` 新增音色分组与固定语速判断；`voice-center.browser.mjs` 覆盖下拉分组、不悄悄换音色与“试一句”带未保存语速；`verify.mjs --finish` 通过。未在真实设备上收听（`unverified`）。
- **关联**：`frontend/src/components/voice-builtin/LocalTtsSettings.jsx`、`frontend/src/voiceState/localModels.js`、`frontend/src/voiceApi.js`（`localTtsPreview`）、`crates/moss-voice-host/src/builtin/tts_preview.rs`（`local_tts_preview`）、内置语音技术书 n124。

### 语音合成支持千问 / 百炼原生流式接口（`Qwen-Audio-3.1-TTS-Flash`）与本机录音一键克隆音色（2026-11-25）

- **现象**：千问 AI 平台（`maas.qianwenaiapi.com`）与阿里云百炼不提供 OpenAI `/v1/audio/speech` 接口，填进原有语音合成会报 404，也无法在 MOSS 内上传参考录音克隆专属音色。
- **根因与修复**：新增 `ProviderKind::Dashscope` 与 `DashscopeTts`，支持将根域名或大模型 `/compatible-mode/v1` 自动转换到 `/api/v1/services/audio/tts/SpeechSynthesizer`（SSE 流式 24 kHz PCM，`streaming_tts = true`）与 `/customization`（`voice-enrollment`），拦截不支持语音的 `token-plan.*` 地址与 `sk-sp-` 密钥，并支持复用同一 HTTPS 主机的大模型密钥；「语音合成」卡片新增“千问 / 百炼（流式合成 · 支持声音克隆）”与“上传录音克隆音色”（本机 WAV/MP3/M4A 录音校验后创建复刻音色、轮询就绪、自动回填 `voice_id` 并生成试听），同时读取账号已有克隆音色列表，默认语音合成配置不变。
- **验证**：新增 `DashscopeTts` 流式合成 / 音色克隆与列表回环测试 3 项、`moss-voice` 地址转换与同源密钥测试、前端单测与 `voice-center` 浏览器测试克隆音色交互断言；`verify.mjs --finish` 通过。未用真实千问密钥与小智硬件实测（`unverified`）。
- **关联**：`crates/moss-voice/src/models.rs`（`ProviderKind::Dashscope`）、`crates/moss-voice-providers/src/dashscope.rs`、`crates/moss-voice-host/src/builtin/models.rs`（`tts_voice_clone`）、`frontend/src/components/voice-builtin/BuiltinModelGroup.jsx`、内置语音技术书 n123。

### 新增本地合成模型“MOSS 原声（流浪地球，VITS）”，断网也能用电影 MOSS 的声音播报（2026-11-25）

- **现象**：想让小智用电影 MOSS 的声音说话，之前只能开 Colab T4 联动的 550W 克隆声（要联网、要 Colab），本地合成模型里没有 MOSS 声线。
- **根因与修复**：`local_models::CATALOG` 新增第 28 项 `moss_vits`（`Engine::Vits`），从 `OpenMOSS/moss-vits-onnx-model` 下载 `moss.onnx`、从 sherpa-onnx 官方中文 VITS 下载同一套注音词表与数字读法规则，两个仓库钉具体提交并逐个校验 SHA-256（新增 `installed_rel_path` 让 `Archive::Directory` 跨仓库装进同一目录）；`moss-voice-local` 新增 `vits_zh`，首次加载在模型目录派生带 ONNX 元数据与词界 `▁` 的文件、合成前整理百分号 / 单位 / MOSS / 大写缩写。辅助程序协议 8 → 9（新增 `TtsEngine::Vits`，须与桌面程序一起升级）；默认合成模型不变；权重仅限非商用，只在用户点下载时从原地址拉取。
- **验证**：新增 `hf_repo_qualified_paths_install_flat_into_model_dir`、`moss_vits_spec_pulls_two_pinned_hf_repos_with_mirror_fallback`、`vits_zh` 4 项与 `vits_tts_config_uses_derived_files_and_plain_named_rule_fsts`；用真实模型经 `moss-voice-local` 协议加载 0.3 秒、整段与流式合成通过（1 秒语音约 0.1 秒），派生文件与关掉噪声时逐采样一致的对照版本逐字节相同；`verify.mjs --finish` 通过。未在真实小智设备上收听（`unverified`）。
- **关联**：`crates/moss-voice/src/local_models.rs`、`crates/moss-voice/src/tts_voices.rs`、`crates/moss-voice-local-proto/src/lib.rs`、`crates/moss-voice-host/src/builtin/conversation.rs`（`helper_tts_engine`）、`apps/moss-voice-local/src/vits_zh.rs`、`apps/moss-voice-local/src/main.rs`（`tts_config`、`rule_fsts`）、内置语音技术书 n122。

### 本地合成音色与语速挪进“语音合成模型包”，选完模型就近调整（2026-11-25）

- **现象**：本地合成的音色编号与语速框放在“本地模型与音色”卡片最底部，和合成模型表隔着视觉理解、声纹等分组，用户在“5. 语音合成模型包”里找不到语速可调。
- **根因与修复**：`LocalModelsGroup` 把音色编号 / 试听入口与语速框移到语音合成模型表下方（`#voice-local-tts-settings`），下载地址仍留在卡片底部；字段、校验、保存方式与 Qwen3-TTS 固定 1.0x 的提示都不变。
- **验证**：`voice-center` 浏览器测试新增语速框、音色入口位于语音合成模型包内的断言；`verify.mjs --finish` 通过（前端单测、浏览器测试 18 项）。
- **关联**：`frontend/src/components/voice-builtin/LocalModelsGroup.jsx`（`renderOther`）、`docs/developer/frontend-behavior.md`。

### 本地模型按语音链路顺序排列，顶部选了未下载的模型直接跳到它的“下载”按钮（2026-11-25）

- **现象**：语音中心「模型」标签的“本地模型（断网可用）”里，分组顺序是判停 → 识别 → 合成 → 视觉 → Jev，和顶部“当前语音链路”1～5 栏对不上；顶部选了未下载的本地模型只展开整个分组，用户要自己往下找那一行才能点下载。
- **根因与修复**：`LocalModelsGroup` 改按链路执行顺序排列并加同样的序号（1 判停 → 2 识别 → 3 Jev → 4 大模型 Colab 联动 → 5 合成，视觉、声纹放最后），模型行带 `voice-local-row-<id>`；新增 `focusLocalModel`，顶部选了未下载的判停 / 识别 / Jev / 合成都滚到该行、聚焦“下载”按钮并高亮约 2.4 秒（收起区先展开；分组原本收起时等展开渲染完再聚焦，用户已移走焦点则不抢）。只改前端展示，设置与下载行为不变。
- **验证**：`voice-center` 浏览器测试新增跳转聚焦“下载”按钮、行高亮与分组顺序断言（首轮暴露分组收起时聚焦失败，已修）；`verify.mjs --finish` 通过（前端单测 391 项、浏览器测试 18 项）。
- **关联**：`frontend/src/components/voice-builtin/LocalModelsGroup.jsx`、`shared.js`（`focusLocalModel`）、`BuiltinModelGroups.jsx`（`handleSelectSource`）、`styles/09-voice-center.css`、内置语音技术书 n121。

### 本地语音合成输出先隔直，消除 Kokoro 随音量起伏的直流偏移（2026-11-25）

- **现象**：Windows「连贯试跑」导出的 Kokoro 合成音频（种子句与第 5 棒回复）整体偏向正半轴：每 100 ms 均值达有效值的 0.4～0.6 倍，0～20 Hz 占全段约三成能量，正峰 0.63、负峰仅 0.29～0.44，扬声器每个分句开头会被推一下，负向余量浪费一半，软限幅只压正峰。
- **根因与修复**：声码器输出自带直流，`moss-voice-local` 转 16-bit 前只做软限幅、没有隔直。新增 `remove_dc`（一阶 25 Hz 隔直高通，80 Hz 以上衰减 <0.5 dB），整段合成与流式子分段都经 `tts_pcm` 先隔直再 `to_i16`，对所有 sherpa-onnx 本地合成引擎生效；Qwen3-TTS（speech.cpp）与云端合成不经此路径。
- **验证**：新增 `tts_dc_block_removes_envelope_offset_keeps_voice_band_and_settles_in_silence`；同一滤波套用到 Windows 导出音频后 0～20 Hz 能量从 31% / 27% 降到 0.4% / 0.3%，人声均值归零。本机无 Kokoro 模型，实际合成与听感未验证（`unverified`）。
- **关联**：`apps/moss-voice-local/src/main.rs`（`remove_dc`、`tts_pcm`、`TTS_DC_BLOCK_HZ`）、内置语音技术书 n120。

### 修复本地 Kokoro 语音合成一字一顿与缺变调问题，消除分句二次切碎并拉开逗句停顿层次（2026-11-25）

- **现象**：使用本地 Kokoro 合成语音（真机与「连贯试跑 / 录真话测」）时，“三毫米 / 椴木 / 刻字 / 确认 / 对焦 / 两遍”等常用词组被逐字拆散念出一字一顿感，“切不透 / 一般 / 你好”缺少普通话连读变调，且一句话在逗号处被二次切碎并把句号与逗号停顿压成同一时长，缺少真人说话的连贯起伏。
- **根因与修复**：`moss-voice-local` 新增 `kokoro_prosody` 模块，针对 `sherpa-onnx 1.13.8` 忽略 `jieba` 词典、缺失中文词界记号与 v1.0 缺变调的问题，不改模型原目录派生缓存增强词表（v1.0 映射单码点非空白词界 `▁ -> space_id`、v1.1 复用 `/`，复合词拼装优先继承原词表多音子词并融合工坊高频词与 `jieba.dict.utf8` 常用词，完成“一 / 不 / 三声”变调，`tts_voices` 试听缓存版本升至 `v2`）；`Segmenter`（含流式 SSE 逐字到达）与 `synthesis_segments_with` 对句末 4～8 字短收尾不再从逗号硬拆，`Pacing::first_max_chars` 在有待播音频垫底且实时率允许时按算力放宽至 18～28 字整句合成（子分段换气从 80ms 调至 130ms）；`moss-voice-server` 新增 `clause_silence_bounds_ms` 将逗号（140ms）、分号（200ms）与句号（250ms）停顿分层（真机与 `chain_test` 同步生效），并优化 `RISK_NOTES_RULE` 避免拆出孤立四字短句。
- **验证**：新增 `kokoro_prosody` 词界、多音子词继承、普通话变调与并发缓存复用单测，补充 `Segmenter` 流式短尾合并、`synthesis_segments_with` 整句直通、`Pacing` 算力分档放宽及真机流式逗句分层停顿单测；`verify.mjs --finish`（含 `moss-voice-local` 独立工作区检查与测试）通过并快更本机桌面程序。真机与更新后本地实际听感未验证（`unverified`）。
- **关联**：`apps/moss-voice-local/src/kokoro_prosody.rs`、`apps/moss-voice-local/src/main.rs`、`crates/moss-voice-local-proto/src/lib.rs`、`crates/moss-voice-providers/src/local.rs`、`crates/moss-voice-providers/src/text.rs`、`crates/moss-voice-server/src/audio/mod.rs`、`crates/moss-voice-server/src/conversation.rs`、`crates/moss-voice-host/src/builtin/chain_test.rs`、内置语音技术书 n119。

### 补齐五步连贯试跑 Jev 快路径与完整工具组评估，修复切换云端地址时的模型列表串缓存（2026-11-25）

- **现象**：「连贯试跑 / 录真话测」在开启 Jev 时对“退下 / 再见”退出词与“机器状态”等本地只读快答未像真机一样 0ms 跳过 Jev，Jev 工具剪枝评估只带激光与外部工具而漏掉角色/信息/家居/音乐 4 个工具组，且仅勾选尾音续听与只读快答遇到含逗号句子时会因 `evaluate_turn` 本地直通而漏调 `check_unfinished_hold`；语音中心切换云端地址后未重新拉取列表即保存时，会把旧端点的模型列表写进新端点缓存。
- **根因与修复**：`BuiltinVoice::chain_test` 同步豁免默认退出短令（`is_default_exit_phrase`）与本地只读快答（`fast::read_intent`），抽取出与真机一致的 `jev_tool_specs` 六大工具组规格清单，并在 `decision.local_bypass && jev_options.unfinished_hold` 时继续执行 `check_unfinished_hold` 实测 Jev 连通性；`BuiltinModelGroup.jsx` 的 `save()` 仅在 `prev.key === savedFromListKey` 时写入新缓存键并保留 `suggestedUrl`，切换端点未重拉时清空旧列表并递增请求序号。
- **验证**：扩展 `chain_test_runs_five_steps_end_to_end_and_reports_exact_failing_stage`（覆盖退出词与只读快答免 Jev 直通及完整工具组断言）与 `voice-center` 浏览器交互测试（覆盖跨端点保存不串模型缓存）；`verify.mjs --finish` 通过并快更本机桌面程序。未连接真机与真实云端实测（`unverified`）。
- **关联**：`crates/moss-voice-host/src/builtin/chain_test.rs`、`crates/moss-voice-host/src/builtin/conversation.rs`、`crates/moss-voice-server/src/conversation.rs`、`crates/moss-voice-server/src/music/tools.rs`、`frontend/src/components/voice-builtin/BuiltinModelGroup.jsx`。

### 消除语音对话客服腔与碎顿，五步连贯试跑对齐真机全链路处理（2026-11-24）

- **现象**：运行语音中心「连贯试跑」时，测试句“你好，汇报一下当前待命状态。”被识别成“一号。”，大模型回复“😊 好，我在，请说指令。”并带出屏幕专用表情，听感机械生硬；真机系统提示词也引导用“好，”“嗯，”拆成两三字碎顿，容易诱发对讲机口令腔。
- **根因与修复**：`moss-voice-server` 更新 `PLAIN_HEAD` 与 `IMMUTABLE_SAFETY_RULES`，明确禁止“请说指令 / 随时待命 / 有什么可以帮您”等客服套话，将短句改为一口气自然说完、长句在 6～12 字处停顿断开（匹配 `Segmenter` 6 字首逗阈值，`moss_station` 角色与全部安全确认铁律不变）；`BuiltinVoice::chain_test` 对齐真机会话全套处理：换用日常工坊测试句，首尾静音扩至 500ms/800ms，判停前置缓冲从 160ms 对齐真机 `1000ms` 并合并句中逗号气口多段人声，接入已开启的降噪、命令词抗噪融合与 Smart Turn 语义判停，识别优先走 `StreamingAsr` 流式会话识别（失败回退整段），对话走 `build_turn_system_prompt` + `ThinkFilter` + `Segmenter` 切句并剥除仅小智副屏使用的句首表情，合成按分句逐句调用 `Tts::synthesize_stream` 与句界淡入淡出。
- **验证**：新增 `n118_natural_workshop_tone_forbids_robotic_cliches_while_keeping_safety_gates`，扩展 `chain_test_runs_five_steps_end_to_end_and_reports_exact_failing_stage` 覆盖逗号停顿双段人声合并、`<think>` 与句首表情剥离及 `Segmenter` 分句流式合成；`verify.mjs --finish` 通过并快更本机桌面程序。小智真机对话自然度未实机验证（`unverified`）。
- **关联**：`crates/moss-voice-server/src/conversation.rs`、`crates/moss-voice-host/src/builtin/chain_test.rs`、`crates/moss-voice-host/src/builtin/conversation.rs`、内置语音技术书 n118。

### 读模型列表不再边打字边请求，裸域名提示改用 /v1，多模态模型回到语音分区（2026-11-24）

- **现象**：上一条改动后，在地址或密钥框打字停顿 0.35 秒就读一次模型列表，密钥没输完先报一次鉴权失败；只填裸域名时 `/models` 404 后改读 `/v1/models` 能列出模型，但对话不补 `/v1` 会失败；能听音频的多模态对话模型只剩在“大模型”列表，原先在语音识别里选过的要改成手填。
- **根因与修复**：自动读取改为停手 1 秒（`MODELS_AUTO_FETCH_DEBOUNCE_MS`）；`list_models` 走 `/v1` 回退时在结果里带 `suggested_url`，前端显示 `#voice-builtin-use-v1-*`“改用 …/v1”一键改地址；`extract_item_sections` 让“文本进文本出”的模型归大模型，同时“能听音频出文本”的也留在语音识别、“能出音频”的也留在语音合成（纯识别 / 纯合成模型不进大模型）。
- **验证**：`qwen_maas_wrapped_urls_plan_fallbacks_pagination_and_auth_hints_work` 补 `suggested_url` 与多模态分区断言，`voice-center` 浏览器测试补裸域名一键改用 `/v1`；`verify.mjs --finish` 通过（全工作区 clippy / Rust 测试、前端单测 391/391 与构建、浏览器测试 18/18、本机桌面程序快更与签名校验）。未用真实服务商实测（`unverified`）。
- **关联**：`crates/moss-voice/src/models.rs`（`ModelsListResult::suggested_url`、`list_models`、`extract_item_sections`）、`frontend/src/components/voice-builtin/BuiltinModelGroup.jsx`。

### 修复语音中心千问开放平台与套餐端点看不见模型、折行地址静默失效与测试慢思考问题（2026-11-24）

- **现象**：语音中心「大模型」填入千问开放平台 `maas.qianwenaiapi.com`（含多行复制带入换行空格、只填裸域名，或将 `sk-sp-` Token Plan 套餐密钥填进按量地址）时，模型下拉框不显示可选模型，自动拉取报错在未展开下拉时静默隐藏；拉回多模态模型后支持音频理解的对话模型被误筛出大模型列表，且千问新域名未附带关闭思考参数导致测试耗时偏长。
- **根因与修复**：前后端统一清理 URL 折行空白与大写协议头并幂等补齐千问 / 百炼 / Qwen Cloud 裸域名 `/compatible-mode/v1`；对齐 `magpie` 预置千问常用模型及 Token Plan / 火山方舟套餐模型（未填密钥或 `/models` 返回 404 时直接可选，套餐密钥与按量地址混填时给出直白提示与一键切换按钮，绝不回显密钥）；`BuiltinModelGroup` 在编辑态防抖自动读取列表、在模型栏下方直显失败原因并支持跨出容器失焦收起；`moss-voice::models` 补齐 `User-Agent`、`Accept: application/json`、8 MB 上限、剩余超时内的 `has_more` 分页与裸地址 `/v1/models` 回退，修正 `modalities` 将支持音频输入的多模态对话模型保留在 `Llm`；`openai::thinking_off_params` 补齐 `qianwenaiapi.com` / `qwencloudapi.com` / `maas.aliyuncs.com`。
- **验证**：`verify.mjs --finish` 通过：全工作区 clippy / Rust 测试（新增 `qwen_maas_wrapped_urls_plan_fallbacks_pagination_and_auth_hints_work` 与 `openai::tests::urls_are_normalized` 断言）、前端 ESLint / 单测 391/391 / 构建、浏览器交互测试 18/18（`voice-center` 新增折行地址清理、预置模型可见与 `sk-sp-` 一键切换断言）及本机桌面程序快更与签名校验全部通过；未用真实云端密钥在线实测（`unverified`）。
- **关联**：`crates/moss-voice/src/models.rs`、`crates/moss-voice-providers/src/openai.rs`、`frontend/src/voiceState/sections.js`、`frontend/src/components/voice-builtin/BuiltinModelGroup.jsx`、`frontend/src/styles/09-voice-center.css`、`docs/developer/frontend-behavior.md`。

### 断网时也能念出报错原因，快速查询失败不再念工具原文（2026-11-24）

- **现象**：n116 改成按原因播报后，“连不上大模型，请检查网络”这类话术没有预合成，断网时云端合成也连不上，只能在屏幕上显示文字（原先的笼统话术是预合成的）；本地只读快答（“机器状态”等）失败时把工具原文拼进“查询失败：…”，可能念出一长串、设备地址或英文报错。
- **根因与修复**：`Conversation::fixed_phrases` 在默认话术下改为预合成 4 句断网 / 超时原因（`LLM_TIMEOUT_REPLY` 等），不再预合成已不会念的旧话术，自定义 `error_reply` 照旧；新增 `read_failure_speech`，快答失败只说“查询超时，请稍后再问”“激光机没连上，请检查连接”“激光机还没就绪”等闭集短句，原文仍记在工具调试事件里；删掉大模型出错分支里不会执行到的等待。
- **验证**：新增 `network_error_replies_are_prewarmed_and_read_failures_never_speak_raw_tool_text`，`fixed_routes_skip_llm_keep_full_progress_and_report_failure` 增加查状态失败用例；`verify.mjs --finish` 通过（全工作区 clippy / Rust 测试，`moss-voice-server` 409 项通过、8 项忽略，本机桌面程序快更与签名校验）。断网实机播报未验证（`unverified`）。
- **关联**：`crates/moss-voice-server/src/conversation.rs`（`fixed_phrases`、`read_failure_speech`、`read_reply`）、内置语音技术书 n117。

### 语音对话全链路出错简短直报原因，修复连说退出与本地 Jev 双重超时阻塞（2026-11-24）

- **现象**：识别、大模型或工具超限出错时小智只会笼统说“抱歉，我这边出了点问题”，且说了开场白后第二轮工具汇总大模型报错、中途断流、后台查询回报出错、点歌混调及本地音乐缺文件/解码出错时直接静默无声；说“退下退下”“停停”会漏出快路径落入 Jev 与大模型；本地单槽 OneJev 在说话期预热被静音判停中止重发时自撞，续听超时后同轮 `evaluate_turn` 再卡满 1500 ms。
- **根因与修复**：`conversation::spoken_error_reply` 在默认话术下按故障环节与 `DiagCategory` 映射为 6～15 字闭集静态中文短句（不含套话，绝不拼入密钥、地址或英文原文，自定义 `error_reply` 仍保留），并补齐开场白后/中途断流、后台查询播报、点歌混调及本地音乐启动/解码异常的语音播报；`is_exit` 与 `fast::is_stop` 支持两三遍连说且命中退出/急停/本地快答时跳过 Jev 等待；静音判停复用同句预热，`check_unfinished_hold` 超时后跳过同轮 `evaluate_turn`，回环 `127.0.0.1`/`localhost` 直连（`.no_proxy()` + 250 ms 连接超时），`jev_hold` 轨迹区分 `skipped` 与 `finished`，`completeness` 补无标点问句结尾。
- **验证**：`verify.mjs --finish` 通过：全工作区 clippy / Rust 测试（`moss-voice-server` 416/416 通过，新增 `spoken_errors_explain_category_in_plain_chinese_without_leaking_secrets`、`llm_failure_after_preamble_and_tool_call_still_speaks_concise_error`、`missing_music_file_after_spoken_preamble_still_speaks_reason_after_preamble`、`reduplicated_exit_skips_jev_hold_and_same_interim_prewarm_is_reused_without_duplicate_call` 等 6 项）、分层与规范检查及本机桌面程序快更通过；待 Windows 真机复测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{conversation,fast,jev,session}.rs`、`session/{lifecycle,listen,playback,trace,turn}.rs`、`docs/integration/moss-native-voice-spec.md`、内置语音技术书 n116。

### 修复语音模型列表样式冲突，打磨曜石下拉框、侧边栏过渡与工作台卡片布局（2026-11-24）

- **现象**：① 语音中心模型下拉列表与场景推荐套系重用 `.voice-combo-list` 导致内边距清零与 `220px` 限高互相串台；点 `<label>` 文字打不开曜石下拉浮层、长选项折成多行且向上弹出动画方向相反；② 侧边栏展开动画期间文字竖排挤成多行跳动、左侧激活竖条越界被裁切、窄屏折成多行且短页面纵向拉伸导航高度、隐藏顶栏胶囊后侧栏无待审批提示；③ 工作台底部控制台不可收起且标签无法键盘聚焦，加工内容四按钮宽窄状态高度不一，自由网格解锁态缺 `grab` 光标且右下浮窗展开易挡底部控件。
- **根因与修复**：① `ModelPairingGuide` 拆出 `.voice-preset-list` 解除样式冲突；`ObsidianSelectHost` 支持关联 `<label>` 点击开合、`Home`/`End` 跳首尾、窗口失焦收起、`data-upward` 向上动画与长选项单行省略（全文挂 `title`）；② `SideNav` 与 `06-shell.css` 补齐文字单行裁切、激活竖条内收防截断、`≤ 900px` 单行可横滑紧凑导航（配 `grid-template-rows: auto minmax(0, 1fr)`）及「语音中心」`.ob-nav-badge` 待审批计数；③ `ConsoleDrawer` 接入 `foldState` 收起记忆（`moss_ui_fold_wb-console-drawer`，默认展开，保留 G-code 虚拟列表偏移恢复）并将标签改为标准 `role="tablist"` / `<button role="tab">` / `role="tabpanel"`；`HomePage` 统一加工内容四按钮两元素居中结构与内联外跳图标，`WorkbenchCanvas` 按实际 `.ob-card-h` 判定拖拽并补齐 `grab` 光标与浮窗展开底部留白。后端接口与安全门禁不变。
- **验证**：`verify.mjs --finish` 通过：分层与仓库规范检查、脚本单测 75/75、前端 ESLint、前端单测 390/390（`uiPolishB`、`uiModalAndScrollFixes` 新增类名隔离、侧栏待审批徽标、`tablist` 与四按钮对齐断言）、生产构建、浏览器测试 18/18（`shell-chrome` 新增侧栏过渡不折行、左沿不裁切、`<label>` 唤起下拉、`Home`/`End`、底部抽屉折叠展开及 820px/600px 单行导航不重叠断言）及本机桌面程序快更全部通过；未连真实激光硬件实测（`unverified`）。
- **关联**：`frontend/src/components/{ObsidianSelectHost,SideNav,ConsoleDrawer,WorkbenchCanvas}.jsx`、`frontend/src/components/voice-builtin/ModelPairingGuide.jsx`、`frontend/src/pages/HomePage.jsx`、`frontend/src/styles/{02-controls,05-console,06-shell,07-pages,09-voice-center,10-component-inline,15-addenda-2026-11}.css`、`docs/developer/frontend-behavior.md`。

### Windows 上过程记录默认保存位置不再显示 `\\?\` 前缀，资源管理器能打开（2026-11-24）

- **现象**：Windows 上“完整过程记录”的默认保存位置显示成 `\\?\C:\Users\…\moss\logs\process-trace`，点“打开文件夹”时资源管理器不认这种写法，可能打不开或打开别处；自选目录不受影响。
- **根因与修复**：运行目录启动时经 `fs::canonicalize` 规范化，Windows 上会加 `\\?\` 逐字前缀，默认过程记录目录与运行目录下的其他路径都带上了它。新增 `laser_runtime::paths::without_verbatim_prefix`，运行目录规范化后去掉前缀（盘符路径与网络共享都处理，去掉后超过 260 字符的保留）；自选目录原有的去前缀改用同一函数；`exposed_path` 对老版本存下的带前缀路径也先去前缀。macOS / Linux 行为不变。
- **验证**：在只含本次改动的独立副本里跑 `verify.mjs --finish --no-update` 通过：全工作区 clippy / Rust 测试（新增 `verbatim_prefix_is_removed_from_drive_and_share_paths_only`，运行目录测试加“不带 `\\?\` 前缀”断言）、前端检查与浏览器测试、回环 E2E；本机没有 Windows 编译目标，只在 Windows 上生效的代码待 CI 的 Windows 构建与实机确认；没有快更本机程序。
- **关联**：`crates/laser-runtime/src/paths.rs`、`root.rs`（`RuntimeRoot::resolve`、`exposed_path`）、`process_trace/directory.rs`（`normalize_canonical_str`）。

### 统一材料编辑弹窗速度单位，折叠数字孪生 3D 摆位并收口弹窗与标签细节（2026-11-24）

- **现象**：① 添加/编辑材料弹窗用 `mm/s`（新建默认 `100` 折算达 `6000 mm/min`），与全站 `mm/min` 割裂且非 60 整倍数速度编辑往返有取整漂移；② 数字孪生首屏平铺两块仅改本页 3D 视角的摆位控件，挤出遥测与行程安全卡且易误导为真实对刀，另残留 `$CD`、裸 `workflow_id`、写死机型名与 `LINE`；③ 关闭窗口确认框残留“杀死进程”与错误的“右上角设置”指引，AI 预览窗与审批卡缺 `Esc` 收起，多处仍带重复英文小标并遗留两个零引用文件。
- **根因与修复**：① `MaterialModal` 速度统一改为 `mm/min`（新建默认 `1500 mm/min`，旁注 `mm/s`）并惰性初始化首帧表单，直写 `feed_rate` 零漂移；② `TwinPage` 将 3D 摆位收进默认折叠的 `#twin-scene-layout` 并注明不改实际刀路，新增 `formatTwinWorkflowLabel` 展示内容与材质摘要替代裸 `workflow_id`，清掉 `$CD`、写死机型名与 `LINE`；③ 修正 `CloseConfirmModal` 与 `SideNav` 文案并收拢静态内联样式；④ `ApprovalCenter` 与 `AiPreviewCenter` 补齐 `createPortal`、右上角关闭钮、`Escape`（经 `isTopmostModalBackdrop`）及遮罩收起为稍后处理；⑤ 清理顶栏、工具卡、实验室、提示框与发送覆盖层的重复英文小标，画板根改为 `<div>`，删除零引用的 `LogPanel.jsx` 与 `forgeDrawEntry.js`。后端契约与安全门禁不变。
- **验证**：`verify.mjs --finish` 通过：分层与仓库规范检查、脚本单测 75/75、前端 ESLint、前端单测 390/390（`targetedFixes`、`uiModalAndScrollFixes`、`uiPolishB` 补齐速度无损回显、Portal/`Esc` 与标签断言）、生产构建、浏览器测试 18/18（`twin-estop`、`ai-preview` 补折叠展开与栈顶 `Esc` 收起）及本机桌面程序快更全部通过；未连真实激光硬件实测（`unverified`）。
- **关联**：`frontend/src/components/{MaterialModal,ApprovalCenter,AiPreviewCenter,CloseConfirmModal,SettingsModal,Navbar,SideNav,AppDialog,SendOverlay}.jsx`、`frontend/src/components/{workbench/WorkbenchMaterialCard,material-lab/LabParamsPanel}.jsx`、`frontend/src/pages/{TwinPage,HomePage,DrawPage}.jsx`、`frontend/src/styles/15-addenda-2026-11.css`、`docs/developer/frontend-behavior.md`。

### 语音链路四处提速：工具不等开场白、“停”早复核、`tts start` 提前、命令词短回答少等（2026-11-24）

- **现象**：大模型先说开场白再调工具时工具要等开场白合成完才跑；思考中一声“停”要等 700 ms 确认窗口才送识别；每轮首段音频到了才发 `tts start`、再等 180 ms 才起播；开着命令词抗噪时“第一个”“再来一次”这类短回答要多等最多 500 ms。
- **根因与修复**：`Turn::generate_split` 让工具与开场白合成并行（门禁不变）；确认窗口里声音之后安静 250 ms 就提前复核“停”；新增 `TurnEvent::SpeechSoon`，第一句交给合成时先发 `tts start`，没出声时补发 `tts stop`；命令词退出类不再只凭“一 / 再”就等，最多等到尾音送完。**行为变更**：自动拾音下“思考中接着说”的窗口早结束一个首句合成时间。
- **验证**：`verify.mjs --finish` 通过：全工作区 clippy / Rust 测试（`moss-voice-server` 410 项，新增 `tools_start_without_waiting_for_the_preamble_to_be_synthesized`、`tts_start_goes_out_while_the_first_sentence_is_still_synthesizing`、`a_short_stop_is_rechecked_as_soon_as_it_is_followed_by_quiet`，命令词测试补“第一个”等 4 例；时间相关的用例连跑 3 遍均通过），快更本机桌面程序。收益为估算，未在真机上测首声时间。
- **关联**：`crates/moss-voice-server/src/conversation.rs`（`generate_split`、`PendingSpeech`、`SpeechSoon`、`command_hint_fits`、`COMMAND_HINT_IPC_MARGIN`）、`session/input.rs`（`track_quiet`、`STOP_RECHECK_QUIET`）、`session/turn.rs`（`tts_started_at`）、`session.rs`（`speaking_after_tts_start_at`）；内置语音技术书 n115。

### 命令词不再把“暂停”“别停”当急停，打断工具与说“停”不再丢失（2026-11-24）

- **现象**：开着命令词抗噪（新安装默认开）时，走边框说“暂停”或说“别停”会急停复位；工具跑到一半被打断后大模型不知道工具已执行，可能再执行一遍；自动拾音时工具执行中说“停”没反应；另有合成失败设备什么都收不到、`<think>` 推理内容被念出来、粗筛可能剪掉停止工具等问题。
- **根因与修复**：“暂停”移出停止类命令词，尾音里的停止词改由识别文字判断（否定说法不算），只有思考中新的一阵声音才直接急停；打断时按“调用 + 结果”补记已开跑的工具；工具执行中用能量检测 + 识别只听“停”；粗筛永远保留 `laser_safe_action_tool`；另修合成失败给文字、备用音色不缓存、去掉 `<think>`、命令词事件截断插话、出错半句进历史。**安全门禁变更**：停止快路径只认整句停止，见安全规范 §4.1。
- **验证**：`verify.mjs --finish` 通过：全工作区 clippy / Rust 测试（`moss-voice-server` 407 项，新增 `a_stop_word_in_the_tail_of_the_utterance_is_judged_by_the_recognized_text`（去掉修复时“别停”确实被急停）、`a_turn_interrupted_while_its_tool_runs_still_records_the_tool_call`、`saying_stop_while_a_tool_runs_stops_even_without_realtime_barge_in`、`think_blocks_in_the_reply_are_neither_spoken_nor_kept_in_history` 等 9 项）、前端检查与浏览器测试、快更本机桌面程序。未在真机与真实命令词模型上复测。
- **关联**：`crates/moss-voice-server/src/session/{listen,input,turn}.rs`（`still_speaking`、`watches_for_stop`、`interrupted_tool_messages`）、`conversation.rs`（`command_hint_fits`、`generate`、`cached_speech`、`INTERRUPTED_TOOL_RESULT`）、`jev.rs`（`NEVER_FILTERED_TOOLS`）、`moss-voice-providers/src/text.rs`（`ThinkFilter`）、`moss-voice-local-proto`（`COMMAND_KEYWORDS`）；内置语音技术书 n114。

### 生成预览、检查机器、拍照看图拿到调用就先应一声，提示词引导短开场白（2026-11-24）

- **现象**：让小智生成预览、检查机器或拍照看图时，大模型第一轮只给工具调用不说话，垫音要等工具跑满 1 秒才说，加上识别和大模型的时间会有 2～3 秒完全安静；大模型开头那句不带逗号时，首段提速用不上。
- **根因与修复**：新增 `slow_tool_filler_delay`：这三类一定要几秒的工具在 `TurnGate` 放行、工具开跑时就说垫音，查询类仍等 1 秒；垫音改成“好，我生成下预览。”这类口头应答，新增拍照的 `SLOW_LOOK_FILLER`。**提示词变更**：`IMMUTABLE_SAFETY_RULES` 引导开头那句在头几个字就用逗号断开。垫音门禁（R3、控制、混合调用不说）与闸门不变。
- **验证**：`verify.mjs --finish` 通过：全工作区 clippy / Rust 测试（`moss-voice-server` 391 项，新增 `known_slow_tools_answer_at_once_while_quick_queries_stay_quiet`：400 ms 的生成预览在工具跑完前就说垫音、400 ms 的查询不说），快更本机桌面程序。未用真实大模型与真机测量首声时间。
- **关联**：`crates/moss-voice-server/src/conversation.rs`（`slow_tool_filler_delay`、`slow_tool_filler`、`SLOW_LOOK_FILLER`、`immutable_safety_rules!`）、`tests/chat/shortcut.rs`（`known_slow_tools_answer_at_once_while_quick_queries_stay_quiet`）；内置语音技术书 n113。

### 过程记录补上判停复盘数据，并提供统计抢话与白等的脚本（2026-11-24）

- **现象**：要决定是否接中文文本判停模型或做自适应等待，得先知道现在的句尾规则有多少次抢话、多少次白等，但过程记录只写了“开口前等多久”，没写用户之后有没有接着说，无从统计。
- **根因与修复**：过程记录新增 `user_continued`（判停后用户又出声时的阶段、是否合并、句尾规则与最终等待、距放行与开播的时间、估算停顿，与 `hold_decision` 同一轮次）；新增 `scripts/voice-bench/endpoint-review.mjs` 按三档统计疑似抢话、接住的接着说、白等与停顿分布，样本少于 30 轮不下结论。只加记录，判停与回答行为不变。
- **验证**：`verify.mjs --finish` 通过：全工作区 clippy / Rust 测试（新增 `process_trace_records_user_continuing_after_an_endpoint_decision`，`step_texts_say_what_each_step_does` 增加两条）、脚本单测 75/75（新增 `endpoint-review.test.mjs` 4 项）、快更本机桌面程序；本机还没有真实过程记录，统计结论待实际使用后再跑，未在真机上验证。
- **关联**：`crates/moss-voice-server/src/session/input.rs`（`trace_user_continued`）、`session/turn.rs`（`endpoint_wait`、`released_at`）、`session/trace.rs`、`scripts/voice-bench/endpoint-review.mjs`；内置语音技术书 n112。

### 新安装默认选用整链实测最准的本地语音组合，本地模型页区分判停模型与叠加功能（2026-11-24）

- **现象**：新安装的本地模型全部关着，顶部推荐识别还是 SenseVoice，与整链实测“机器噪声下 Qwen3-ASR 错字少一半”的结论不一致；“按场景选一套”在模型没下载时也会显示“✓ 正在用”。
- **根因与修复**：新增 `BuiltinLocal::new_install` / `VoiceSettings::new_install`，只在设置文件不存在或没有 `voice` 分区时使用，`BuiltinLocal::default()` 不变，**老用户（含没写 `builtin_local` 的）与损坏的设置文件行为不变**；没下载前判停退回能量判停、识别与合成用云端，“全链路连贯试跑”也照此退回并写明“本地××还没下载”（原先直接报未下载失败，和实际对话不一致）。前端推荐识别改为 Qwen3-ASR，组合第一套改名“推荐（新安装默认）”，正在用但缺模型时列出缺什么并给“下载缺的模型”。另外“拾音判停”组区分“几选一”（判停模型）与“叠加，可同时开”（命令词抗噪、前端降噪、语义判停）并写明能和谁一起用；小智全量补字库不再在界面显示，也不再记“用户取消过就不自动下载”的标记，内置服务每次启动时没装就在后台自动补齐。
- **验证**：`verify.mjs --finish`：全工作区 clippy / Rust 测试（`moss-voice-host` 53 项，含 `new_install_picks_the_measured_combo_but_existing_users_keep_theirs`、`n111_full_font_pack_always_auto_loads_even_after_old_dismissal`、全链路试跑退回断言）、前端 lint / 单测 390/390（新增 `modelPairingGuide.test.mjs`）/ 构建、浏览器测试 17/18 通过，`twin-render.browser.mjs` 为改动前就偶发失败的用例、单独重跑 2 次均通过；快更本机桌面程序通过。未在真机与真实下载上验证。
- **关联**：`crates/moss-voice/src/settings.rs`（`new_install`、`load`、`parse_voice_section_checked`）、`frontend/src/voiceState/modelSources.js`（`RECOMMENDED_LOCAL_MODELS`、`MODEL_COMBOS`、`comboMissingModels`）、`frontend/src/components/voice-builtin/{ModelPairingGuide,LocalModelsGroup,BuiltinScreenPreview}.jsx`、`crates/moss-voice-host/src/builtin/{wakeword,models}.rs`（`ensure_full_font_ready_with_base`）、`crates/moss-voice-host/src/builtin/chain_test.rs`、`frontend/tests/modelPairingGuide.test.mjs`；内置语音技术书 n111。

### 优化数字孪生、创作画板确认框及全站提示文案（2026-11-23）

- **现象**：① 数字孪生 3D 视口把滚轮缩放挂在 React 合成 `onWheel`（passive 监听），缩放时会连带滚动整页；历史任务与实时下发状态直接裸打英文（`preview_ready`、`SENDING`），底部推演栏重复展示循环与时长，右侧卡片堆满 `?` / `Bf` / `RX` / `Pn` / `$CD` 黑话并写死翼宿 V1.0 硬件规格；② 创作画板「确认开始雕刻」弹窗缺少 `Esc` / 遮罩关闭与 Portal 顶层挂载；③ 任务进度浮层、材料实验室、配对弹窗、顶栏提示、底部控制台与语音中心扩展卡仍残留 `job_id` / `workflow_id` / `calibration_id` / `Token` / `HashFS` / `moss-host` / `ONLINE` / 顶栏本地路径等研发词与重复长段。
- **根因与修复**：① `TwinStage3D` 改用原生 `addEventListener("wheel", ..., { passive: false })` 并在拖拽与缩放时清掉视角过渡目标，去掉写死机型标识；`TwinPage` 复用 `normalizeWorkflowStatus` 做中文状态映射，删除重复的 `#twin-loop-status-pill` 与冗余时长，卡片 2/3 去黑话并移除固定翼宿硬件格；② `SendConfirmDialog` 改为 `createPortal(..., document.body)` 挂载并补齐 `Escape`（经 `isTopmostModalBackdrop` 判顶层、忙态锁定）与防拖拽误触遮罩关闭，`07-pages.css` 同步按钮样式并去掉 `HashFS`；③ 清理 `JobProgressDock`、`MaterialLabPage`（路径移入悬停提示）、`AuthModal`、`Navbar`、`ConsoleDrawer`、`VoiceAgentCard`、`VoiceMcpCard` 里的内部字段名与冗长说明。不改任何接口契约、安全门禁与创作画板后端 100 mm 默认幅面护栏。
- **验证**：前端 ESLint、单测 389/389、生产构建、`check-crate-layers`、`check-repo-hygiene`、浏览器测试 18/18（`twin-render.browser.mjs` 新增滚轮缩放不滚页断言，`usability-layout.browser.mjs` 新增确认框 Portal 与 `Esc` 关闭断言）、回环 E2E 41/41 及 `scripts/quick-update-desktop.sh` 快更全部通过；未连真实硬件实测。
- **关联**：`frontend/src/components/TwinStage3D.jsx`、`frontend/src/pages/{TwinPage,MaterialLabPage}.jsx`、`frontend/src/components/draw/SendConfirmDialog.jsx`、`frontend/src/components/{JobProgressDock,AuthModal,Navbar,ConsoleDrawer,VoiceAgentCard,VoiceMcpCard}.jsx`、`frontend/src/styles/07-pages.css`、`frontend/tests/{twin-render,usability-layout}.browser.mjs`。

### 修复连接弹窗改完即关丢输入的同步竞态，并精简语音中心其余卡片文案（2026-11-23）

- **现象**：① 在统一连接弹窗填完设备 IP 后紧接着按 `Esc` 关闭，AI 预览窗偶发仍显示未配置（`ai-preview.browser.mjs` L218 复现）；② 语音中心“当前语音链路”脚注、云端 Jev、视觉理解、声纹、已连接设备、家居备份与 USB 配网仍残留长段重复说明及过时 / 底层词（“协议 6”“`aec` 字段”“DPAPI / SQLite/WAL/SHM”“NVS 分区”）。
- **根因与修复**：① `useDeviceConnection` 原先在异步 `useEffect` 里落盘并广播 `moss:device-connection`，弹窗在 `Esc` 同步卸载时可能跳过副作用导致丢改动；改为在各字段 setter 内同步更新 `persistedRef`、写入存储并广播事件，挂载时仍不回写旧值；② 同步精简 `BuiltinModelGroups`、`BuiltinJevGroup`（去掉不可改的固定地址行）、`VoiceVisionCard`（本地视觉不提示云端费用）、`VoiceSpeakerCard`（去掉过时的“协议 6”）、`BuiltinDevicesPanel`、`VoiceHomeCard` 与 `XiaozhiUsbProvisionCard` 文案。不改任何设置键、安全门禁与接口契约。
- **验证**：前端 ESLint、单测 389/389、生产构建、`check-crate-layers`、`check-repo-hygiene`、浏览器测试 18/18（`ai-preview.browser.mjs` 首次即过，`twin-render` 复跑通过）、回环 E2E 41/41（含 `[UI-07]` 统一连接跨页同步）及 `scripts/quick-update-desktop.sh` 快更全部通过；未连真实硬件实测。
- **关联**：`frontend/src/useDeviceConnection.js`、`frontend/src/components/{VoiceVisionCard,VoiceSpeakerCard,VoiceHomeCard}.jsx`、`frontend/src/components/voice-builtin/{BuiltinModelGroups,BuiltinJevGroup,BuiltinDevicesPanel,XiaozhiUsbProvisionCard}.jsx`。

### 精简本地模型页与偏好设置的文案说明，修正与推荐结论冲突的识别模型描述（2026-11-23）

- **现象**：“本地模型（断网可用）”的模型名称与说明里重复写体积、堆砌开源协议与量化/引擎术语、硬件加速和默认关闭来回说三四遍，且 `Qwen3-ASR` / `FireRedASR2-CTC` 仍写“高于 SenseVoice”与顶部推荐矛盾；偏好设置里“完整过程记录”正文和确认弹窗大段重复、“顶栏状态胶囊”与复选框互相复述、端口与退出含“上位机 / 同源通信 / 杀死主进程”黑话，且关闭提示在 macOS 仍写“右上角”。
- **根因与修复**：① 精简 `moss-voice::local_models::CATALOG` 全部 27 条模型的 `label` / `note`（去掉与大小列重复的体积和无关协议/量化词，保留 `ZipVoice` 仅限非商用与 `TEN-VAD` 竞品限制，按实测重述 `Qwen3-ASR` / `FireRedASR2-CTC`），收短 `LocalModelsGroup`、`ColabBridgeSection` 的重复提示与胶囊、将存放目录移至底部下载地址下，并精简 `LocalTtsVoicesModal` 音色列表（与语言包相同的试听语不再逐行重复，全部缓存后隐藏逐行“本机已缓存”标签）；② 精简 `ProcessTraceSection`（明细只留开启确认框）、`SettingsModal`（端口改大白话、关闭说明适配 macOS/Win、去顶栏重复段、Jev 补“模型：”标签、保留底部安全底线）与 `PhoneLinkSection`。不改任何设置键、确认弹窗内容与后端契约。
- **验证**：`rustfmt`（仅 `local_models.rs`）、`cargo clippy/test -p moss-voice`（99 通过）、前端 ESLint、单测 388/388、生产构建、`check-crate-layers`、`check-repo-hygiene` 及 `scripts/quick-update-desktop.sh` 快更全部通过；浏览器测试 `voice-center` / `app-update` / `usability-layout` / `shell-chrome` 等 17/18 通过（`ai-preview.browser.mjs` L218 在本次未改动的文件上出现既有同步竞态）。未连真实设备实测。
- **关联**：`crates/moss-voice/src/local_models.rs`、`frontend/src/components/voice-builtin/{LocalModelsGroup,ColabBridgeSection}.jsx`、`frontend/src/components/{LocalTtsVoicesModal,SettingsModal,ProcessTraceSection,PhoneLinkSection}.jsx`、`frontend/tests/voice-center.browser.mjs`。

### 本地模型页的“Colab T4 专属联动”改为默认收起的折叠栏（2026-11-23）

- **现象**：“本地模型（断网可用）”里“Colab T4 专属联动”默认整块展开，未开启时仍占约半屏高度，压低下方本地模型包的可见区域。
- **根因与修复**：`ColabBridgeSection`（`#voice-local-colab-bridge`）改为 `<details class="voice-fold">` 折叠栏，标题栏保留状态胶囊 `#voice-colab-state-pill` 与未保存标记，导出笔记本按钮移至展开区顶部右侧；新增 `colabBridgeDefaultOpen`，未开启时默认收起，开启、接管中、正在拉起 / 运行或有拉起报错时自动展开（手动点开 / 收起后以用户为准）；`VoiceLayout::focusVoiceGroup` 补齐自动展开目标 `<details>`，从视觉理解或顶部链路栏点“去联动开关 / 去配置”可直达展开态。只改展示，配置、开关默认值与后端契约不变。
- **验证**：`voiceState.test.mjs` 补 `colabBridgeDefaultOpen` 各状态断言，`voice-center.browser.mjs` 补默认收起、手动展开 / 收起及接管中点顶部“去配置”自动展开；通过 `check-crate-layers`、`check-repo-hygiene`、脚本单测 71/71、前端 ESLint、单测 388/388、生产构建、浏览器测试 18/18 及 `scripts/quick-update-desktop.sh` 快更（未改 Rust 代码且为避开并行会话的未提交 `.rs` 文件，未跑 `verify.mjs --finish` 的整仓 `rustfmt`/Rust/E2E）；未连真实 Colab T4 实测。
- **关联**：`frontend/src/voiceState/localModels.js`（`colabBridgeDefaultOpen`）、`frontend/src/components/voice-builtin/ColabBridgeSection.jsx`、`frontend/src/components/VoiceLayout.jsx`、`frontend/src/styles/15-addenda-2026-11.css`、`frontend/tests/{voiceState.test.mjs,voice-center.browser.mjs}`、`docs/developer/frontend-behavior.md`。

### 完整过程记录支持选择保存位置、恢复默认与打开文件夹（2026-11-23）

- **现象**：过程记录只能写到运行目录，录音与照片占用较多空间时用户无法改存其他磁盘，也不能直接从设置打开记录文件夹。
- **根因与修复**：桌面主窗口新增三个原生命令并同步全平台 Tauri 权限清单，选择后使用带归属标记的 `moss-process-trace` 子目录（兼容 `.DS_Store`、剥离 Windows `\\?\` 前缀，并在元数据访问前拦截 UNC 共享路径、软链祖先与 `..` 段以防 SMB 阻塞），`process_trace_dir` 仅原生入口保存、HTTP 拒绝路径写入。新记录即时切换，接口起止、对话轮次（`ActiveTurn.trace` 固定句柄）、视觉看图与后台模型调用的附件和时间线均留在同一目录；旧历史不迁移且不再自动清理。清空、到期清理与占用统计只处理 MOSS 记录，目录失联暂停、接回实时恢复且不静默回退。默认关闭、默认路径、30 天保留期及移动端行为不变。
- **验证**：覆盖 `laser-runtime` 自定义目录单测（防嵌套、非空未标记同名目录拒绝、UNC 与 `..` 入口拒绝、跨目录切换附件一致性与旧目录免清理、无关内容与软链保护且清空归零、拔盘暂停与接回恢复）、`laser-api` HTTP 拒绝路径写入、`moss-voice-server` 轮次中途换目录归档单测及 `app-update.browser.mjs` 交互用例；通过 `node scripts/verify.mjs --finish` 全工作区检查、浏览器测试 18/18、回环 E2E 41/41 并快更本机 `/Applications/MOSS.app`；真实外接盘插拔与 Windows 原生选择框未实测（`unverified`）。
- **关联**：`crates/laser-runtime/src/process_trace.rs` 与目录模块、`crates/laser-api/src/{process_trace.rs,routes/system.rs}`、`crates/moss-voice-server/src/{session/*,conversation.rs,state.rs,vision.rs}`、`apps/desktop/src-tauri/{src/process_trace.rs,src/export.rs,gen/schemas/*}`、`frontend/src/components/ProcessTraceSection.jsx`；融合技术书 r62。

### 完整过程记录补齐全流程、按真实先后、不限硬盘大小，脱敏只换凭据本身（2026-11-23）

- **现象**：完整过程记录未覆盖本地模型阶段（降噪、判停方式与起止、命令词改判、语义判停概率、中间识别与忽略原因），大模型回复在抢跑等待期被冻结或随打断丢失、激光接口仅在结束后补记；另有 2 GB / 7 天上限、512 条队列满即丢、4000 字截断，以及过度脱敏与凭据转义漏网。
- **根因与修复**：写入核心改为无界队列、取时刻与入队同锁、只按日期保留 30 天，附件失败或内存待写超 1 GiB 写明原因；**辅助程序协议 7→8（`Opened{denoise}`），须与桌面程序同步升级**；对话任务经 `TurnTrace` 在发生当刻直写 `asr` / `llm_request` / `llm_round` / `tool_call` / `tts_*`（不被 `turn.hold` 冻结或打断丢弃），`VadWorker` 首帧前 `reset` 不重复开流双记降噪，按键说话不虚报 `vad_engine`、非抢跑记明跳过语义判停原因，补齐 `SpeechCppWorker` 与音色试听缓存进程的 `helper_*` 起止记录并修正回声模式 `service_start` 挂载状态；激光拆 `api_begin` / `api_call`（急停先执行后补记、画板自动同步只记摘要、大报文单次解析脱敏另存）；脱敏修正 `Authorization: Bearer` 漏遮、转义引号、`wss://` 全查询串与 `sk-` 快速路径。
- **验证**：覆盖写入核心（无界队列、内存高水位、附件失败）、激光（急停先执行后补记、大报文单次脱敏另存、`Bearer` / 转义引号 / `wss://` 脱敏样例）、语音（首轮单次降噪、抢跑 `hold` 实时落盘与打断保留、中途开启记录补写判停、语义判停跳过原因、辅助程序启停）与协议 8 往返单测；通过 `node scripts/verify.mjs --finish` 全工作区检查、浏览器测试 18/18、回环 E2E 41/41 并快更本机桌面程序（含协议 8 辅助程序与 `moss-host`）；未连接真实小智硬件实测（`unverified`）。
- **关联**：`crates/laser-runtime/src/process_trace.rs`、`crates/laser-api/src/{process_trace.rs,routes.rs,send.rs,feedback.rs}`、`crates/moss-voice-server/src/{session/*,conversation.rs,audio/*}`、`crates/moss-voice-providers/src/{local.rs,speech_cpp.rs}`、`crates/moss-voice-local-proto`、`apps/moss-voice-local/src/main.rs`、`crates/moss-voice-host/src/builtin/{conversation,lifecycle,tts_preview}.rs`、`frontend/src/{processTrace.js,components/ProcessTraceSection.jsx}`；内置语音技术书 n110、融合技术书 r61。

### 本地模型页把判停相关四张表并成一组，实测无提升的模型默认收起（2026-11-23）

- **现象**：“本地模型（断网可用）”里拾音判停、前端降噪、命令词抗噪、语义判停各占一张“模型包”表，共 7 个模型，其中多数经整链实测没有提升却和常用模型并列，页面冗长；降噪有两个模型但没有选用入口，DPDFNet 下载后用不上。
- **根因与修复**：新增 `localModelLayout`：命令词抗噪作为“判停增强”并入“拾音判停”组，老版 Silero、TEN-VAD、两个前端降噪与语义判停收进组内默认收起的“更多判停模型与实验功能”，开着或正在用、正在下载时自动展开；顶部判停下拉选了收起区未下载的模型时经 `revealLocalMore` 先展开再定位；降噪表新增“选用”。只改展示，模型清单、设置默认值与契约不变。
- **验证**：`voiceState.test.mjs` 补版面拆分与自动展开条件断言，`voice-center.browser.mjs` 补并组、收起 / 展开与降噪“选用”；收尾级 `node scripts/verify.mjs --finish` 通过（前端单测 388 项、浏览器测试 18/18），已快更本机桌面程序；未连真实设备实测，模型推理行为未改动。
- **关联**：`frontend/src/voiceState/localModels.js`（`localModelLayout`、`isFoldedLocalModel`）、`frontend/src/components/voice-builtin/{LocalModelsGroup.jsx,BuiltinModelGroups.jsx,shared.js}`、`frontend/src/styles/09-voice-center.css`、`frontend/tests/{voiceState.test.mjs,voice-center.browser.mjs}`、内置语音技术书 n109。

### 唤醒词改显示文字时拼音自动跟着更新（2026-11-23）

- **现象**：设备唤醒词卡里改了“显示文字”后，拼音框不变，需要用户自己逐个音节手打，容易漏改或拼错。
- **根因与修复**：新增按需加载的 `wakePinyin.js`（`pinyin-pro` 词组词库判断多音字，MOSS 读 mo si、数字按中文读、ü 写 v），`applyWakeText` 在拼音为空或仍是旧文字自动结果时跟随更新，手动改过的不覆盖，并提供“按文字重新生成”按钮；保存契约与后端音节校验不变，新增前端依赖 `pinyin-pro` 3.29.5（MIT，单独分包）。
- **验证**：`voiceState.test.mjs` 新增转拼音（多音字、MOSS、ü、数字）与跟随 / 不覆盖两项，`voice-center.browser.mjs` 补自动跟随、手动不覆盖、按文字重新生成；收尾级 `node scripts/verify.mjs --finish` 通过（前端单测 388 项、浏览器测试 18/18、生产构建拼音词库单独分包约 304 KB），已快更本机桌面程序；未在真机上实测新唤醒词识别效果。
- **关联**：`frontend/src/{wakePinyin.js,voiceState/devices.js,components/VoiceWakeWordCard.jsx}`、`frontend/src/styles/13-voice-devices.css`、`frontend/tests/{voiceState.test.mjs,voice-center.browser.mjs}`、内置语音技术书 n108。

### 工作台新增“现场移头与对刀原点”折叠面板，数字孪生遥测卡补齐连接摘要（2026-11-23）

- **现象**：机器上电锁轴后无法手推微调对刀，而界面原先只在已生成预览后的「两点对位」里藏有点动，常规摆料缺少独立的移头与设原点入口；数字孪生「控制器实时遥测」卡不显示当前目标 IP/串口，也无修改连接入口。
- **根因与修复**：① 数字孪生遥测卡顶部接入 `connectionSummaryView` 连接摘要与「修改连接」按钮，唤起统一的 `DeviceConnectionModal`；② 工作台加工监视舱顶部新增默认收起的 `WorkbenchHeadJogPanel`（折叠状态记入 `moss_ui_fold_wb-head-jog`），提供 `1 / 5 / 10 mm` 单步 `X±/Y±` 点动、「设为工作原点」与「解锁 `$X`」（无连续点动、无出光），完全复用 `jogRequest`、`estopTargetArgs`、`showConfirm` 与后端 `/api/safe-action` 确认及严格模式 R3 审批门禁；未连接、未握手探测、加工中或在途执行时全部按钮禁用并说明原因，同步锁拦截快速连点，展开不挤出 `1280×760` 首屏操作与急停。后端接口不变，详见融合技术书 r60。
- **验证**：`registrationState.test.mjs` 与 `uiPolishB.test.mjs` 新增禁用条件、10mm 步长上限、二次确认、在途防连点、严格模式 202 审批及组件 SSR 断言，同步补写 `{usability-layout,twin-estop}.browser.mjs` 与 `e2e/workbench.ui.test.mjs` `[UI-08]`；收尾级 `node scripts/verify.mjs --finish` 通过（前端单测 386 项、浏览器测试 18/18、release `moss-host` 回环 E2E 41/41），已快更本机桌面程序；`[UI-08]` 弹窗“取消”选择器与关闭钮同名，已改为点底部取消按钮。未连真实硬件（`unverified`）。
- **关联**：`frontend/src/{registrationState.js,main.jsx}`、`frontend/src/components/workbench/{WorkbenchHeadJogPanel,WorkbenchMonitorCard}.jsx`、`frontend/src/pages/{HomePage,TwinPage}.jsx`、`frontend/src/styles/15-addenda-2026-11.css`、`docs/developer/frontend-behavior.md`、`docs/user/quick-start.md`、融合技术书 r60。

### 界面继续整理：实验室功率统一为百分比、去掉工程术语、语音中心首屏压缩与配通清单、设置摘要、反馈快捷症状与对刀起点图示（2026-11-23）

- **现象**：① 材料实验室「校准矩阵」的测试类型与列/行参数下拉嵌在带省略号的 `<label>` 内被截断，「材料别名」只占半列，且激光功率写内部标尺 `0–1000` 与工作台/画板的 `0–100%` 割裂；② 侧栏导航与卡片头重复堆叠英文代码徽标，画板工具栏与侧栏重复放置「工作台」按钮，终端空态、卡内急停与语音状态卡夹杂工程术语；③ 语音中心非对话时全息状态卡占高过大，内置链路新装机缺少一眼可见的配通步骤；④ 偏好设置折叠行需逐个点开才能看到当前配置，Jev 填新密钥点测试会被要求先手动点保存；⑤ 工作台无刀路时「加工反馈」展开占高且需手打常见缺陷词；⑥「木牌中心」与「左下角」对刀起点仅靠文字区分，开刻前易看漏。
- **根因与修复**：① 校准矩阵标签与下拉改为兄弟节点，「材料别名」跨两列；新增 `PowerPercentInput` 与 `powerScaleToPercent` / `percentToPowerScale`，实验室功率前端统一为 `0–100%`（一位小数往返无漂移，旁注 S 值），后端存储与 API 契约（`0–1000`）不变；② 去掉侧栏英文徽标、卡片头英文小标与画板重复的「工作台」按钮，卡内急停改为「紧急停止（软件复位）」（id 与行为不变）；③ `MossVoiceTwin` 非对话时压成单行，`VoicePage` 内置链路未就绪时显示只读三步配通清单；④ `FoldHeader` 右侧显示当前值摘要，Jev「保存并测试」先保存再测、失败即止；⑤ 加工反馈无刀路时收起，新增 5 个症状快捷胶囊；⑥ 新增 `OriginBadge` 对刀起点示意图，用于工作台、画板与两处发送确认框。后端接口与发送确认门禁不变，细节见 `frontend-behavior.md` 与融合技术书 r59。
- **验证**：新增 `frontend/tests/uiPolishB.test.mjs` 并在 `frontend/tests/{materialLabState,voiceState,targetedFixes}.test.mjs`、`frontend/tests/{usability-layout,voice-center}.browser.mjs`、`frontend/tests/e2e/workbench.ui.test.mjs` 补充与同步断言（含 `0–1000` 全整数往返零漂移、三步清单状态流转、Jev 先存后测拦截、症状胶囊去重与五处起点图示）；收尾级 `node scripts/verify.mjs --finish` 通过（前端单测 386 项、浏览器测试 18/18、release `moss-host` 回环 E2E 41/41），已快更本机桌面程序；收尾时修正 3 个浏览器测试的假数据与时序（期望不放宽）。未连接真实硬件（`unverified`）。
- **关联**：`frontend/src/materialLabState.js`、`frontend/src/components/{material-lab/PowerPercentInput,material-lab/LabMatrixSettings,SideNav,FoldHeader,MossVoiceTwin,SettingsModal,FeedbackPanel,OriginBadge}.jsx`、`frontend/src/components/{workbench,draw}/*`、`frontend/src/pages/{HomePage,DrawPage,MaterialLabPage,VoicePage}.jsx`、`frontend/src/styles/`、`docs/developer/frontend-behavior.md`、`docs/user/quick-start.md`、融合技术书 r59。

### 验证改为迭代 / 收尾 / 交付三级并交给脚本执行，CHANGELOG 与技术书修订记录归档瘦身（2026-11-23）

- **现象**：规则要求每次代码改动都跑全套（前端构建、浏览器测试、release `moss-host` + E2E、快更），多轮任务会重复好几遍；跑哪些检查、带哪些快更参数要模型逐条判断；`CHANGELOG.md` 达 980 KB、两本技术书修订记录共约 25 万字，每次改动都要读写这些大文件。
- **根因与修复**：`verify.mjs` 新增 `--affected`（只对改动 crate 跑 clippy / test，前端不构建）与 `--finish`（`planFinish` 按改动路径自动追加浏览器测试 / E2E，通过后按平台快更并自动带 `--with-host` / `--with-voice-helper`，`--no-update` 可跳过），结尾打印通过摘要；新增 `archive-changelog.mjs`，`release.yml` 发布说明在根文件找不到版本段时读 `docs/changelog/`；`check-repo-hygiene.mjs` 检查新条目四项格式、每项不超过 600 字符、根文件已发布版本段不超过 1 个。`AGENTS.md` 按官方建议重写：去掉强调语气、写明原因、删去脚本已保证的规则，并授权收尾验证后本地提交。
- **验证**：`scripts/tests/{verify,repo-hygiene,archive-changelog}.test.mjs` 新增 13 项、`release-gates.test.mjs` 补归档回退断言，脚本单测 71 项与仓库规范检查通过，`--affected` / `--finish` 的 `--dry-run` 计划核对无误。未改运行时代码，不需要快更；`release.yml` 的归档回退只在本地模拟验证。
- **关联**：`scripts/{verify,archive-changelog,check-repo-hygiene}.mjs`、`.github/workflows/release.yml`、`AGENTS.md`、`docs/changelog/`、`docs/integration/revisions/`、`docs/developer/{standards,packaging-install}.md`、`docs/README.md`。

### 前端易用性整理：主操作首屏可见、全站统一设备连接面板、标定向导可收起与界面细节收敛（2026-11-23）

- **现象**：① `1280×760` 与 `1440×900` 视口下，雕刻工作台未生成刀路时加工监视舱被大块空黑框撑高，「计算加工轨迹 / 开始雕刻 / 0x18 急停条」掉出首屏需下滚，创作画板画完也需滚过整屏才能点「生成预览」与「确认发送」；② 工作台、画板与材料实验室各自维护独立连接表单、串口枚举与波特率列表，顶栏「硬件」胶囊点击只跳回工作台且未探测时误显红色故障灯，AI 预览窗未配设备时无法就地打开连接配置；③ 材料实验室首次标定向导常驻占约半屏把材料库挤出首屏，步骤说明重复且「跳过这一步」单占一行；④ 自由画布布局提示与锁定/还原按钮每页占满整行，`1280px` 宽下控制器 IP 占位符与对刀起点下拉文字截断，语音中心把设备说明与严格模式警告塞进同一条提示无法分别关闭且内置链路漏显严格模式警告。
- **根因与修复**：① 工作台监视舱空态改为可压缩高度，`.job-dispatch-card` 吸底常驻（展开两点对位时暂停）；画板未手动拉高时 `board` 卡限制在首屏内，新增吸底操作条 `#draw-board-action-bar`，沿用原确认与刀路 SHA-256 门禁；② 新增全局 `DeviceConnectionModal`，顶栏硬件胶囊、各页「修改连接」与 AI 预览窗共用，连接配置收口到单一 `laser-forge-*` 存储源，打开和切换时不自动探测（启动且已有保存目标时只做一次 600ms 静默握手），顶栏未探测态改为中性灰；③ `CalibrationWizard` 可整体收成单行摘要；④ `WorkbenchCanvas` 布局控制收进顶栏浮层，任何宽度下 `#nav-estop` 都可见可点；语音中心设备提示与严格模式警告拆成两条可分别关闭的提示。后端接口与安全门禁不变，细节见 `frontend-behavior.md` 与融合技术书 r58。
- **验证**：新增 `tests/usability-layout.browser.mjs`（含窄屏急停 `elementFromPoint` 命中、画板首屏不遮挡、启动单次静默握手），并在 7 个单测文件、4 个浏览器测试与 `tests/e2e/workbench.ui.test.mjs` 补充断言；前端 lint / test / build / test:browser、`verify.mjs --fmt-write` 与 release `moss-host` + `test:e2e` 全部通过。未连接真实激光硬件（`unverified`）。
- **关联**：`frontend/src/{main.jsx,deviceConnection.js,useDeviceConnection.js,workbenchLayout.js,state/hardwareStatus.js}`、`frontend/src/components/{DeviceConnectionModal,Navbar,WorkbenchCanvas,CalibrationWizard,AiPreviewCenter}.jsx`、`frontend/src/components/{workbench,draw,material-lab}/*`、`frontend/src/pages/{HomePage,DrawPage,MaterialLabPage,TwinPage,VoicePage}.jsx`、`frontend/src/styles/{06-shell,15-addenda-2026-11}.css`、`docs/developer/frontend-behavior.md`、`docs/user/quick-start.md`、融合技术书 r58。

### 修复审查发现的 VPN 地址抢先、配网串口列表撞锁、过程记录时间戳与丢记录、设备工具超时误报与模型删除越界等问题（2026-11-22）

- **现象**：① 全隧道 VPN 网卡名未命中虚拟关键字（如 `NordLynx`、`OpenVPN TAP-Windows6`、`tun0`、`ppp0`、`ipsec0`）并接管默认路由时，`sort_lan_candidates` 将其排在真实有线/无线网卡之前写进板子 OTA 地址导致连不上；② USB 配网切回窗口静默刷新串口列表（`ports`）也争抢 `usb_provision_lock`，与“读取板子配置”互撞误报 409 `usb_provision_busy`；③ 完整过程记录在后台写线程落盘时才取本地时间，慢盘或清理阻塞期间事件时间集体滞后且 23:59:59 的事件会落入次日目录，队列满静默丢记录无痕迹，且附件队列只限条数不限在途字节，`api_call` 在请求结束时写入排在其触发的 `generate` / `job_start` 之后缺少开始时刻；④ 设备端 MCP 初次握手或拉取工具列表超时后把 `device_tools_ready` 置为 `true`，后续轮询不再重试，唤醒词与摄像头页持续误报“固件不支持”直至设备重连，且原有 `SyncTools` 去重测试未真正卡住去重分支；⑤ 本地模型 `delete()` 会把所有只读回退目录里的同名模型一并删掉，且回退候选复用了排除 `\bin` 的新下载过滤导致旧版 `...\bin\models` 未被识别；⑥ 小智控制台提示词压缩后漏掉“出光/改GRBL参数”执行前确认项。
- **根因与修复**：① `ota::sort_lan_candidates` 改为仅对可识别物理网卡（`name_rank` 0–2）给予默认出网口加分，未知网卡名的默认路由不再压过有线/无线；② `BuiltinVoice::usb_provision` 对只枚举不打开串口的 `UsbProvisionRequest::Ports {}` 跳过 `usb_provision_lock`，读写板子仍独占该锁；③ `ProcessTrace::record` 改为在入队时采样本地时间决定 `at` / `at_ms` 与日期目录（`seq` 仍由写线程按落盘顺序分配），新增 256 MiB 在途附件字节预算（`MAX_INFLIGHT_FILE_BYTES`，RAII 守卫释放）与原子丢弃计数，队列满或超在途字节预算丢弃后下一条成功落盘记录附带 `dropped_before: N` 并在 `timeline.txt` 行末追加中文提示；`laser-api` 的 `api_call` 新增请求开始时刻 `started_at`（本地时间，格式同 `at`）；④ `Session::prune_stalled_device_mcp` 在 MCP 握手或 `tools/list` 超时时仅重置在途标志并释放滞留抓拍票据，保持 `device_tools_ready = false` 供后续 `SyncTools` 重试且同一时刻最多一轮握手在途；另补说明：`Session::end_conversation` 中 `finish_timing("disconnected")` 现于清空 `self.turn` 前执行，即使完整过程记录关闭，常连结束时未收尾的轮次也会产生 `disconnected` 耗时记录（与 WebSocket 断开路径一致）；⑤ `ModelManager::delete` 改为按候选顺序只删除当前正在使用的第一个已安装副本，保留其余回退目录副本；`paths::resolve_model_roots_from` 的回退候选改用 `fallback_exe_dir_from`（仅排除临时目录、`target\` 与 `.app\Contents\MacOS`），保留已存在的 `...\bin\models` 作只读回退，新下载目录过滤不变；⑥ `xiaozhi-prompts/latest.md` 补回“出光/改GRBL参数”确认要求（1969/2000 字）并新增历史快照。安全门禁与默认开关不变。
- **验证**：新增或收紧 `ota::tests::lan_ip_sorting_prefers_default_route_then_wired_over_wifi`、`builtin::usb_provision::tests::usb_provision_ports_does_not_contend_with_flash_lock_while_inspect_returns_busy`、`process_trace::tests::{record_uses_enqueue_timestamp_instead_of_delayed_flush_time,queue_overflow_reports_dropped_before_in_next_record_and_readable_timeline,inflight_file_byte_budget_rejects_excess_attachments_and_counts_drops}`、`laser_api::process_trace::tests::api_call_records_started_at_timestamp_when_request_begins`、`tests::chat::mqtt::{device_mcp_timeout_keeps_tools_unready_and_retries_on_sync_tools,sync_tools_deduplicates_before_init_and_hello_without_mcp_clears_loading_state}`、`local_models::tests::delete_removes_only_active_copy_when_both_primary_and_fallback_have_model`、`builtin::paths::tests::nsis_install_uses_runtime_models_and_falls_back_to_legacy_install_and_localappdata`；`node scripts/verify.mjs --fmt-write`、`cargo clippy --workspace --all-targets -- -D warnings` 与 `cargo test --workspace` 全部通过。未连接真实小智硬件、VPN 隧道环境与激光机实测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{lib,ota,session,session/connect,session/device,session/lifecycle,tests/chat/mqtt}.rs`、`crates/moss-voice-host/src/builtin/{usb_provision,paths}.rs`、`crates/laser-runtime/src/process_trace.rs`、`crates/laser-api/src/{routes,process_trace}.rs`、`crates/moss-voice/src/local_models.rs`、`docs/integration/xiaozhi-prompts/{latest.md,history/2026-11-22-confirm-laser-grbl.md}`、`docs/developer/{api-contracts,packaging-install}.md`、技术书 n107、融合技术书 r57。

### 收口本地语音模型存放路径至运行数据目录，支持历史安装目录双向回退与 `Windows.old` 重装提醒（2026-11-22）

- **现象**：Windows 普通安装版（如 `%LOCALAPPDATA%\MOSS` 或自定义可写目录）此前将 `settings.json` 存放在 `%APPDATA%\moss`，却把数 GB 本地模型下载进程序目录 `<安装目录>\models`；用户卸载保留数据后换目录重装、切换安装版与便携版/`start.bat` 时，已保存的本地模型全部显示“未下载”并导致内置语音自启失败，勾选“删除应用程序数据”卸载时又把模型残留在旧程序目录；此外 Windows 系统重置把旧 `%APPDATA%\moss` 移入 `C:\Windows.old` 后无任何提示，满 10 天会被系统自动清空。
- **根因与修复**：`paths::resolve_model_roots` 识别含 `uninstall.exe` 的 NSIS 安装目录（以及 Unix `bin` 与系统临时目录），统一将新下载模型与新建 Laya 环境收口到运行数据目录 `%APPDATA%\moss\models`（仅无 `uninstall.exe` 的独立免安装便携版默认写程序同目录 `models/`，且可写探测采用带进程号序号的独立探针并缓存，不提前建空 `models/`）；`ModelManager` 新增 `with_fallback_roots` / `write_root_for`、`VoiceSettings::builtin_{section,chat}_ready_in` 与 `HostHooks::builtin_chat_ready`，自动对已存在的 `<运行目录>/models`、`<程序目录>/models` 及 `%LOCALAPPDATA%\MOSS\models` 做双向只读回退识别、链路切换就绪判定、按实际目录定位推理运行时与试听缓存，并支持全量补字库跨目录重下后热切换（`GlyphFontService::set_full_dir`），存量模型零迁移直接可用；新增 `detect_windows_old_moss`，分别识别同名用户 `Windows.old` 下 `Roaming\moss` 与 `Local\MOSS\models` 中的旧配置与旧模型，缺失期间写入诊断警告并在全部迁回后自动静默。默认值、接口契约与安全门禁不变。
- **验证**：新增 `moss_voice::local_models::tests::fallback_roots_recognize_legacy_installs_while_new_downloads_use_primary_root`、`moss_voice::center::tests::mode_changes_uses_host_hook_for_fallback_or_colab_readiness`、`moss_xiaozhi_display::glyph_font::tests::undisplayable_chars_lists_only_what_neither_side_can_draw`（热切换）、`moss_voice_host::builtin::paths::tests::{nsis_install_uses_runtime_models_and_falls_back_to_legacy_install_and_localappdata,windows_old_detection_warns_only_while_current_models_or_config_missing}`；`node scripts/verify.mjs`、全工作区 `cargo clippy` 与 `cargo test --workspace` 通过，已同步本机 `/Applications/MOSS.app`。未在真实 Windows 安装器卸载换盘流程下实机手测（`unverified`）。
- **关联**：`crates/moss-voice/src/{local_models,settings,center}.rs`、`crates/moss-voice-host/src/{builtin.rs,builtin/{paths,lifecycle,laya_jev,status,speaker,wakeword,models}.rs}`、`crates/moss-xiaozhi-display/src/glyph_font.rs`、`crates/moss-voice-server/src/lib.rs`、`apps/desktop/src-tauri/src/voice.rs`、`docs/developer/{packaging-install,api-contracts}.md`。

### USB 一键配网体验全面补强：写后报到闭环、有线与多网卡选址、串口自动刷新、纯 WPA3 预警与会话复用（2026-11-22）

- **现象**：USB 配网写完仅提示“几秒后报到”且写前不检查内置语音服务是否已启动，用户难判断板子有没有连上；双网卡（有线 + Wi-Fi）电脑上 `lan_ipv4_addrs` 此前把 Wi-Fi 排在有线前面，导致默认推荐易变的动态无线 IP，界面也写死“Wi-Fi IP”且未列出其余网卡地址；插拔数据线需手点刷新，读写握手期缺少阶段反馈；Windows 扫描附近网络固定硬等 3.5 秒且不区分纯 WPA3，多台板子连续配同一 Wi-Fi 需重复输入密码。
- **根因与修复**：① 选址与多网卡：`moss_voice_server::ota::lan_ipv4_addrs` 优先选系统默认出网真实网卡，代理 TUN 接管默认路由时改为有线网口（`以太网`/`Ethernet`/`eth*`/`enp*`）优先于无线；服务页改称“本机局域网 IP”，USB 配网高级选项按 `mossOtaQuickFillOptions` 列出全部真实局域网 IP 与 `moss.local`。② 写前写后闭环：`XiaozhiUsbProvisionCard` 在内置服务未运行时顶部提示并支持一键启动；写完指向本机 MOSS 的地址后自动启动 20 秒报到跟踪（`evaluateBoardCheckin`，合并写前后瞬时会话并兜底基线防旧连接/写盘时间戳误报，服务启动后才起算超时），实时区分上线 / 待允许 / 已撤销 / 超时排查。③ 串口与进度：未读板子时切回窗口静默刷新串口（无串口时每 4 秒后台探测一次，新插乐鑫原生口自动选中且不清空已预填草稿），读写期间展示分阶段进度提示。④ Wi-Fi 扫描与复用：`moss_usb_provision::wifi` 在 Windows 改用 `WlanRegisterNotification` 监听扫描完成提前返回（3.5 秒兜底），同步修正 `current_on` 传 `dot11BssType` 与 `bSecurityEnabled` 并跨平台识别纯 WPA3（macOS `CWSecurity`、Windows RSN IE Tag 48 AKM `2/4/6` vs `8/9/24`、Linux `nmcli`）提前标“仅 WPA3”预警；同进程内存保留上次成功写入的 Wi-Fi 供一键复用与手动清除，永不落盘。默认值、授权与安全门禁不变。
- **验证**：新增 `moss_voice_server::ota::tests::lan_ip_sorting_prefers_default_route_then_wired_over_wifi`、`moss_usb_provision::wifi::tests::{rsn_ie_distinguishes_wpa3_only_from_wpa2_and_transition,wpa3_only_parsing_and_merge_behavior}`，前端单测新增“多网卡快捷填入、纯 WPA3 预警、分阶段提示与写后报到闭环判断”与未启动渲染断言，浏览器用例补齐纯 WPA3 预警、多网卡填入、服务未启动一键启动、写后上线跟踪及内存复用与清除；`cargo test --workspace` 全工作区、前端 ESLint 零 error、前端单测 376/376、Vite 构建、`voice-center.browser.mjs`、脚本单测 58/58 与仓库分层/卫生检查全部通过。未在真实 Windows 无线网卡、真实小智 ESP32 与纯 WPA3 路由器上实机验收（`unverified`）。
- **关联**：`crates/moss-voice-server/src/ota.rs`、`crates/moss-usb-provision/src/wifi.rs`、`frontend/src/components/voice-builtin/{usbProvisionModel.js,XiaozhiUsbProvisionCard.jsx,BuiltinServicePanel.jsx}`、`frontend/src/styles/13-voice-devices.css`、`frontend/tests/{usbProvisionModal.test.mjs,voice-center.browser.mjs}`、`docs/developer/{api-contracts,frontend-behavior}.md`、`docs/user/quick-start.md`。

### 修复未配置模型（回声模式）下内置语音漏查小智自带工具，误报“固件不支持在线更新资源包”（2026-11-22）

- **现象**：新装机通过 USB 一键配网让小智（如 ESP32-S3 16MB、固件 2.5.0、v2 `assets` 分区表）连上内置语音服务后，若尚未填写对话模型密钥（服务运行在 `ServerMode::Echo` 回声模式），“设备 › 唤醒词”始终把设备标为“固件不支持在线更新资源包（需要小智固件 2.0.2 以上、v2 分区表）”，无法推送唤醒词与全屏画风，摄像头标签页也无法识别设备摄像头能力。
- **根因与修复**：`start_device_mcp` 与 `McpPending::Initialize` 此前仅在 `self.conversation.is_some()`（对话模式）时向设备发送 MCP `initialize` 与 `tools/list(withUserTools=true)`，回声模式下在线会话的 `device_tools` 恒为空、`self.screen.get_info` 也未调用，前端把空工具表误报为固件不支持。新增 `ServerConfig::eager_device_mcp`（桌面宿主默认开启）与幂等去重的 `DeviceRequest::SyncTools` / `VoiceServer::sync_device_tools`，使回声模式下 WebSocket 与 MQTT 常连设备同样自动完成工具清单与彩屏分辨率发现，连带打通回声模式按需摄像头抓拍的工具列表延迟排队，并在 MCP 握手/拉取超时或常连 `hello` 上报 `!features.mcp` 时自动收口加载态并释放滞留请求；`SessionView` 新增 `device_mcp_enabled` / `device_tools_ready`，`voice_wakeword_status` 新增 `tools_loading`，同步完成前界面显示“正在读取设备能力…”而不再误报固件不支持。
- **验证**：新增 `echo_mode_with_eager_device_mcp_discovers_tools_and_screen_size_over_mqtt` 与 `sync_tools_deduplicates_before_init_and_hello_without_mcp_clears_loading_state` 覆盖回声模式 MQTT 常连自动发现 `self.assets.set_download_url`、`320×240` 分辨率、下发资源包重启、队列去重及无 MCP 收口，`voice-center.browser.mjs` 补充读取中状态渲染断言；全工作区 Rust 测试、前端单测、17 项浏览器交互测试与构建通过，已同步 Mac `/Applications/MOSS.app` 与远端 Windows 正式版 `moss-desktop.exe`。未在真实小智硬件上点击确认推送重刷资源分区（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{lib,state,session,session/connect,session/device,session/input,session/lifecycle,tests,tests/chat/mqtt}.rs`、`crates/moss-voice-host/src/builtin/{lifecycle,wakeword}.rs`、`frontend/src/components/VoiceWakeWordCard.jsx`、`frontend/tests/voice-center.browser.mjs`、`docs/developer/api-contracts.md`。

### 内置语音与小智控制台提示词收口：补齐对话层材料澄清、走边框中途控制并精简规则文档（2026-11-22）

- **现象**：内置语音底层安全铁律（`IMMUTABLE_SAFETY_RULES`）与 `DEFAULT_SYSTEM_PROMPT`、`PLAIN_HEAD` 存在重复字面量维护，且未在对话层提示词写明 PVC 拒刻、塑料/软卡成分澄清与预览后实物核对（仅靠调用工具触发后端报错）；官方小智控制台提示词误含内置语音专属 `play_music` 段落与已禁用的 `M3-5/改GRBL` 表述，占满 2000 字预算导致无法写入走边框途中的暂停/停止说明；`AGENTS.md` 与开发文档残留格式化指令冲突及已删除链路的旧快照。
- **根因与修复**：`moss-voice-server` 将 `DEFAULT_SYSTEM_PROMPT` 与 `PLAIN_HEAD` 收口为单源宏拼装，并在 `IMMUTABLE_SAFETY_RULES` 补齐 PVC/含氯材料拒刻、塑料/软卡先问材质及生成预览后提醒核对实物材料与厚度（对全部内置与自定义角色生效，后端门禁不变）；`xiaozhi-prompts/latest.md` 移除 `play_music` 与 `M3-5/改GRBL` 旧词并新增日期快照，补齐走边框中途 `pause` / `resume`（须确认）/ `stop_framing` 路由（1958/2000 字）；同步精简 `AGENTS.md`（统一 `verify.mjs --fmt-write`、下沉隐私细则、补齐触发路径与 macOS 打包命令）及 `safety.md`、`architecture.md`、`packaging-install.md`、`quick-start.md`、`docs/README.md`。
- **验证**：`guide.rs` 补充系统提示词材料澄清与实物核对断言，`persona` 与 `local_runtime_tests` 角色铁律回归通过，`node scripts/verify.mjs` 通过，已执行 `bash scripts/quick-update-desktop.sh` 同步本地正式版 `/Applications/MOSS.app`。未连接真实小智设备与激光机实测对话（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{conversation,persona}.rs`、`crates/moss-voice-server/src/tests/chat/guide.rs`、`docs/integration/xiaozhi-prompts/{latest.md,history/2026-11-22-framing-controls-trim.md}`、`AGENTS.md`、`docs/README.md`、`docs/developer/{safety,architecture,packaging-install}.md`、`docs/user/quick-start.md`。

### 完整过程记录改为按先后的统一时间线，补齐加工全流程与语音细节（2026-11-22）

- **现象**：完整过程记录只覆盖语音每轮对话和激光生成预览，加工本身（连接、确认发送、急停、进度、结束）、审批、接入点调用、拾音与逐句播放、后台记忆整理和看图都没记；语音与激光分在两个文件里，每条也没有说明这一步在干什么。
- **根因与修复**：`ProcessTrace::record` / `save_file` 改为经独立后台单写线程非阻塞落盘（绝不阻塞急停 `0x18` 或异步音频协程，严格保证递增序号 `seq` 顺序、单行 `timeline.txt` 换行清理、附件与清空串行化及文本硬上限），输出 `timeline.jsonl` 与可读 `timeline.txt`。激光侧在统一入口记每次改动类接口调用（`api_call`，发起方、做什么、请求、结果与耗时，过滤只读轮询含缺省 `action` 的 `/api/workflow` 与 `/api/material-lab/{status,recent}`、凭据接口及 >256 KiB 大报文体，先递归脱敏凭据/URL/内嵌 `sk-`/`Bearer`/数值 PIN 再拼 `step` 摘要）；加工线程经 `Condvar` 守卫按实时 `lines_sent` 记开始、每 10% 进度与结束（不晚于 `job_end` 且不漏线程）。语音侧补记拾音、开口、Jev 筛选、大模型轮次编号、逐句播放、打断、被下一轮接替与常连断开时的收尾、后台记忆整理的大模型调用与看图（照片仅在设备与视觉开关复核通过后落盘），按 `ActiveTurn.turn_number` 固定每轮 `flow`，并在偏好设置确认文案中明示包含设备拍照看图的照片。顺手将 `laser-mcp` 开关测试 `SwitchBackend` 改为独立遥测实例，消除与并行测试争用全局计数器的偶发失败。开关、默认关闭、保留 7 天与权限均不变。
- **验证**：新增 / 更新测试覆盖时间线后台单写顺序与 `flow` 换行防断、激光脱敏（含 `step`/URL/`Bearer`/`sk-`/数值 PIN/只读 POST 过滤）、加工开始/10% 进度节流/结束先后顺序、语音一轮完整步骤与第 1 轮 `flow` 归属、`TracingLlm` `step` 脱敏、`laser-mcp` 隔离遥测及前端看图照片提示；`node scripts/verify.mjs --e2e`（静态门禁、脚本、全工作区 Rust、前端单测/构建/浏览器交互与回环 E2E）全通过，已同步本地正式版 `/Applications/MOSS.app`。未连真实激光机与小智设备（`unverified`）。
- **关联**：`crates/laser-runtime/src/process_trace.rs`、`crates/laser-api/src/{process_trace.rs,routes.rs,send.rs,feedback.rs}`、`crates/laser-mcp/src/tests.rs`、`crates/moss-voice-server/src/{session.rs,session/trace.rs,session/{input,listen,playback,turn,lifecycle}.rs,state.rs,conversation.rs,vision.rs}`、`frontend/src/{processTrace.js,components/ProcessTraceSection.jsx}`、`docs/developer/{api-contracts,frontend-behavior,feature-glossary}.md`、`docs/user/quick-start.md`、技术书 n106、融合技术书 r56。

### 新增“完整过程记录”：语音对话与激光生成的全过程可保存在本机（默认关闭，2026-11-22）

- **现象**：事后想核对“当时说了什么、模型怎么回的、生成了什么”时，只有最近 500 条脱敏对话摘要；诊断事件、耗时只在内存里，退出 MOSS 就没了；发给大模型的完整内容、模型原始回复、录音与合成语音从不保存。
- **根因与修复**：新增共用记录器 `laser_runtime::ProcessTrace` 与偏好设置“完整过程记录”开关（`settings.json` 的 `process_trace_enabled`，**默认关闭**，关着时什么都不写、行为不变；打开前确认一次，改了立即生效）。打开后写入运行目录 `logs/process-trace/<日期>/`：语音每轮的用户录音 WAV、识别原文与纠正后、每轮大模型完整请求与回复、工具完整参数与结果、播出的句子与合成语音 WAV、耗时与诊断事件（新增 `TurnEvent::Trace`，会话层统一带上设备 / 会话 / 轮次）；激光每次生成的参数、发起方、产物与 SHA-256（G-code、预览图复制一份）、生成失败原因、加工反馈的 Jev 请求与原始返回。写入前去掉密钥与令牌，不上传；保留 7 天、总量上限 2 GiB，可一键清空。新增 `POST /api/process-trace {action:"status"|"clear"}`，与 `/api/settings` 同权限，语音、接入点与局域网一律拒绝。
- **验证**：新增 Rust 测试：记录器 4 项（关着不写、写事件与附件、开关即时生效、7 天与总量清理）、激光 3 项（生成记录与产物复制、带路径文件名不复制、接口权限与清空）、语音 3 项（端到端一轮依次记下录音 / 识别 / 两轮大模型 / 工具结果 / 轮次结束含合成语音 / 耗时；关着时不建目录；凭据去除与图片省略）；前端单测 2 项与设置页浏览器用例（默认关、取消不保存、确认后打开、占用显示、清空、关闭）。未用真实小智设备与真实模型听验录音和合成语音文件（`unverified`）。
- **关联**：`crates/laser-runtime/src/process_trace.rs`、`crates/laser-api/src/{process_trace.rs,routes/system.rs,routes/workflow.rs,feedback.rs,access.rs,service.rs}`、`crates/laser-host/src/lib.rs`、`crates/moss-voice-server/src/{session/trace.rs,conversation.rs,state.rs,session/turn.rs,session/lifecycle.rs}`、`crates/moss-voice-host/src/builtin/{conversation.rs,lifecycle.rs}`、`frontend/src/components/{ProcessTraceSection.jsx,SettingsModal.jsx}`、`frontend/src/processTrace.js`、技术书 n105、融合技术书 r55、`docs/developer/{api-contracts,frontend-behavior,db-schema,feature-glossary}.md`、`docs/user/quick-start.md`。

### USB 一键配网读出的旧 OTA 地址会提醒并可一键换成 MOSS 当前地址（2026-11-22）

- **现象**：读取小智板子后，“自定义 OTA 地址”显示板子里存的历史值，不再跟随 MOSS 当前地址；电脑换了 IP 或改了内置服务端口时，确认条只写“写入 OTA 地址：旧地址”，写完板子连不上 MOSS。
- **根因与修复**：读取后直接沿用板子原值，没有与 MOSS 当前地址比对。新增 `staleBoardOta` / `mossOtaUrls`：板子原值不在 `ota_ip_url` / `ota_url` / `ota_ip_urls` 之中（协议与主机不分大小写、末尾斜杠不计）且输入框仍是原值时，在 Wi-Fi 标签与高级选项提醒并给“换成 MOSS 当前地址”；默认不替换（可能故意指向别的服务器）。
- **验证**：新增单测“读出的板子 OTA 地址不是 MOSS 当前地址时提醒，默认不替换”（换 IP、改端口、多网卡、大小写与末尾斜杠、已改掉 / 没存过 / 服务无地址），浏览器用例覆盖旧地址提醒、默认保留与一键替换、地址一致时不提醒。
- **关联**：`frontend/src/components/voice-builtin/{XiaozhiUsbProvisionCard.jsx,usbProvisionModel.js}`、`frontend/src/styles/13-voice-devices.css`、`frontend/tests/{usbProvisionModal.test.mjs,voice-center.browser.mjs}`、技术书 n104。

### 首次标定向导的每一步都能单独收起（2026-11-22）

- **现象**：材料实验室“首次标定向导”里，点当前步骤的标题收不起来，只能把整个向导折叠。
- **根因与修复**：收起时展开状态被设为空，组件又回落到“当前步骤”，同一步立刻重新展开。展开状态改为“跟随当前步骤 / 全部收起 / 用户点开的那一步”三种（`resolveOpenWizardStep`、`toggleWizardStep`），完成或跳过一步后恢复跟随；标题加展开箭头与 `aria-expanded` / `aria-controls`。
- **验证**：新增单测“标定向导每一步都能单独收起……”与面板渲染断言（六个可展开标题、仅当前步骤展开），`calibrationWizard.test.mjs` 8 项通过；材料实验室没有浏览器交互用例，未做浏览器点击验证。
- **关联**：`frontend/src/components/CalibrationWizard.jsx`、`frontend/src/calibrationWizard.js`、`frontend/src/styles/15-addenda-2026-11.css`、`frontend/tests/calibrationWizard.test.mjs`、融合技术书 r54。

### USB 一键配网可一键填入电脑当前 Wi-Fi 或扫描附近网络（2026-11-22）

- **现象**：USB 一键配网的“新的 Wi-Fi”只能手动输入 SSID，容易输错名字，也看不出路由器是不是板子连不上的 5 GHz。
- **根因与修复**：新增 `moss_usb_provision::wifi` 与 `voice_usb_provision` 的 `wifi_current` / `wifi_scan` 两个只读动作（不碰串口、不占配网锁、不写诊断、从不读取密码）：macOS 用 CoreWLAN 并在主线程申请定位授权（`Info.plist` 加 `NSLocation*UsageDescription`），Windows 用 wlanapi，Linux 用 `nmcli`；同名多 AP 合并信号与频段。界面在 SSID 下加“用本机当前 Wi-Fi”“扫描附近”，扫描列表按读到的芯片只显示板子能连的频段（非 ESP32-C5 只显示 2.4 GHz，C5 显示 2.4 / 5 GHz，连不上的隐藏并注明个数，双频网络信号按对应频段的 `band_signals` 算），标加密与信号，表头可“重新扫描”；换网络名会清空已填密码。缺定位权限或电脑 Wi-Fi 开关关着时（新错误码 `wifi_radio_off`），macOS / Windows 弹应用内选择框“去系统设置打开 / 手动输入”（USB 配网卡片“全程无弹窗”的唯一例外）：前者经新动作 `open_wifi_settings` 只跳固定的定位权限页或 Wi-Fi 设置页，切回 MOSS 时自动重查；后者聚焦 SSID 输入框，提示行保留“去系统设置打开 / 重新检查”供之后改主意。`scripts/quick-update-desktop.sh` 同步把源码 `Info.plist` 新增的顶层键带进已安装的 `.app`（否则 macOS 静默拒绝定位请求）。Android 不编译 USB 配网，不适用。
- **验证**：新增 Rust 单测 9 项（频段、信号换算、合并去重、`nmcli` 转义解析、提示与序列化、设置页地址固定）及请求解析断言，前端单测“本机 Wi-Fi：按芯片判断频段…”与渲染断言，浏览器用例覆盖缺权限弹窗选手动输入、之后从提示去设置打开并切回自动重查、填入当前 Wi-Fi、5 GHz 提示、按芯片筛选、点选与重新扫描；`cargo test --workspace` 1,463 项、前端 370 项、浏览器 17 项全部通过，clippy 零警告，Windows / Linux 目标单独交叉 clippy 通过。本机定位服务整体关闭，macOS 授权弹框与真实扫描、Windows 实机扫描均未实测（`unverified`）。
- **关联**：`crates/moss-usb-provision/src/{wifi,lib}.rs`（`wifi_query`、`UsbProvisionRequest::{WifiCurrent,WifiScan,OpenWifiSettings}`、`wifi::open_settings`）、`scripts/quick-update-desktop.sh`、`crates/moss-voice-host/src/{lib.rs,builtin/usb_provision.rs}`、`apps/desktop/src-tauri/{Info.plist,src/voice_builtin.rs}`、`frontend/src/components/voice-builtin/{XiaozhiUsbProvisionCard.jsx,usbProvisionModel.js}`、`frontend/src/styles/13-voice-devices.css`、`docs/developer/api-contracts.md`、技术书 n103。

### 修复第三批重构遗留：打包脚本旧 db.rs 路径、局域网扫描绕过开连接锁与残留命令表（2026-11-21）

- **现象**：拆分 `db.rs` 后，`scripts/build-macos-installer.sh`（`--with-voice-sidecar`）与 `scripts/voice-helper/build-sidecar-installer.ps1` 校验 schema 版本时仍读已删除的 `crates/laser-runtime/src/db.rs`，打包直接报错中断；局域网设备扫描的确认线程开 Telnet 连接前没拿 `target_open_mutex`、没查也没登记短连接占用，可能与并发启动的发送或连接探测双开同一端口，且候选键按 `ip:port` 拼接，IPv6 目标匹配不到正在加工的任务；`safe_action` 里还留着一份 38 项实时命令名单；`moss_voice::settings::update_root` 已无生产调用方；文档里材料下拉、审批卡层级与 `voice_devices` 换 `Client-Id` 的说明落后于 2026-11-20 的改动。
- **根因与修复**：两个打包脚本改读 `db/mod.rs`；局域网扫描的工作线程与降级串行分支统一走 `probe_discovery_candidate`：持 `target_open_mutex` 依次复查活动任务、待确认任务与短连接占用，空闲才开连接并登记 `ShortIoGuard`，随即释放打开锁再问询，结束时先放本地句柄再释放占用；候选键改用 `ConnectionSpec::describe()`（IPv6 带方括号）。`safe_action` 的互斥判定改为直接用 `laser_tools::realtime_action` 的解析结果；删除 `update_root`，其并发测试改调 `settings_store::update`。同步 `api-contracts.md`（`material-options` 的 `surface` 字段与纯表面材料可选）、`frontend-behavior.md`（`.approval-center-modal` 128）、`db-schema.md`（代码路径、待允许 64 条上限、换 `Client-Id` 不降级）、`moss-native-voice-spec.md` 允许流程与 `db/voice.rs` 注释。
- **验证**：新增 `discovery_probe_skips_target_held_by_short_io_including_ipv6`（被占用目标返回 `probing` 且不开连接，IPv6 按方括号命中）与 `discovery_probe_registers_and_releases_short_io_for_idle_target`（问询期间登记、结束释放），新增脚本护栏“打包与发版脚本里写死的 Rust 源码路径都存在”（还原旧路径时失败）；`cargo clippy --workspace --all-targets -- -D warnings` 零警告，`cargo test --workspace` 1,455 项、58 项脚本单测、分层与卫生门禁、回环 E2E 全部通过；已执行 `bash scripts/quick-update-desktop.sh --with-host`。两个打包脚本未实跑完整打包，局域网扫描未连真实雕刻机（`unverified`）。
- **关联**：`scripts/build-macos-installer.sh`、`scripts/voice-helper/build-sidecar-installer.ps1`、`scripts/tests/release-gates.test.mjs`、`crates/laser-api/src/{connection,safe_action}.rs`（`probe_discovery_candidate`、`DiscoveryBusyTables`）、`crates/laser-api/src/tests/stop_and_resume.rs`、`crates/moss-voice/src/settings.rs`、`crates/laser-runtime/src/db/voice.rs`、`docs/developer/{api-contracts,frontend-behavior,db-schema}.md`、`docs/integration/moss-native-voice-spec.md`。

### 第三批重构 3B：前端设备连接存储收口与发送“结果未知”状态转移抽成纯函数（2026-11-21）

- **现象**：同一组设备连接存储键在工作台、材料实验室、数字孪生、画板默认表单、AI 预览与连接栏 6 个文件里各自手写读写；工作台开刻 / 续雕“结果未知”的处理复制了 4 份，材料实验室的发送与轮询状态转移写在页面里，没有单测。
- **根因与修复**：新增 `deviceConnection.js`（工作台 `laser-forge-*` 与画板 `laserLab.*` 连接键唯一登记处）与 `useDeviceConnection`（工作台、材料实验室共用，只写回变化的字段），6 处改用它；行为变更：材料实验室自动选中的串口现在也会记住。抽出 `matrixSendOutcome` / `matrixPollOutcome`（材料实验室）与 `workbenchConnectionFields` / `workbenchCanonicalTarget` / `sendProgressForUnknownResult`（工作台），“结果未知继续轮询、保留规范急停目标、不报失败”的语义不变。`DrawPage` 持久化逻辑与十余个页面状态交织、纯逻辑已在 `drawScenePersist.js`，评估后不再抽 Hook。
- **验证**：前端 ESLint 零告警，369 项单测（新增 `deviceConnection.test.mjs` 4 项、矩阵发送 / 轮询与工作台连接 3 项；`targetedFixes` 源码护栏改指向新的纯函数位置，未放宽）与生产构建通过；回环 E2E 40/40 通过（含画板继承工作台设备、材料实验室矩阵下发与双设备切页急停）；浏览器交互测试 16/17，`twin-render.browser.mjs` 在本机无头软件 WebGL 下 0.5 秒出帧 8 次低于阈值，恢复改动前的 `TwinPage.jsx` 后同样失败，与本次无关；已执行 `bash scripts/quick-update-desktop.sh --with-host`。
- **关联**：`frontend/src/{deviceConnection.js,useDeviceConnection.js,materialLabState.js,workbenchParams.js,aiPreviewState.js,drawConnection.js,pages/{HomePage,MaterialLabPage,TwinPage}.jsx,components/material-lab/LabConnectionBar.jsx}`、`docs/developer/frontend-behavior.md`。

### 第三批重构 3C：按域拆分 RuntimeDb 与 laser-mcp、合并 GRBL 实时命令表（2026-11-21）

- **现象**：`laser-runtime/src/db.rs`（3,042 行）与 `laser-mcp/src/lib.rs`（3,444 行）单文件过大；GRBL 实时字节命令表（急停 / 软复位、进给与功率倍率）在 `laser-api` 与 `laser-tools` 各抄一份。
- **根因与修复**：`RuntimeDb` 按域拆成 `db/{mod,migrate,materials,approvals,voice,secrets,maintenance}.rs`，`laser-mcp` 拆成 `lib`、`schema`、`dispatch`、`rpc`、`bridge` 与 `tests`，代码原样搬移，对外接口、schema v20 与行为不变；实时命令表收口为 `laser_tools::realtime_action`，`laser-api` 后台安全动作复用。行为变更：后台软复位的回执文字由“急停 0x18”改为与直连一致的“软复位 0x18”，字节不变。内置工具提示词模板里的代码路径同步改为 `laser-mcp/src/schema.rs`、`dispatch.rs`。评估后不做：`RECORD_TRANSITION_LOCK` 保持进程级（发送线程里的自由函数持有，改实例字段要穿过 6 处以上调用点，漏一处会重现“永远发送中”的竞态，持锁仅微秒级）；`InProcessBackend` / `VoiceBackend` 合并会改到内置语音 R4 拒绝门禁，收益约 40 行，暂缓。
- **验证**：`laser-runtime` 86 项、`laser-mcp` 29 项测试拆分前后一致，公开方法数一致；`cargo clippy --workspace --all-targets -- -D warnings` 零警告，`cargo test --workspace` 1,453 项通过；真实激光设备未验（`unverified`）。
- **关联**：`crates/laser-runtime/src/db/`、`crates/laser-mcp/src/`、`crates/laser-tools/src/lib.rs`（`realtime_action`）、`crates/laser-api/src/safe_action.rs`、`frontend/src/voiceState/settings.js`、`docs/developer/{architecture,db-schema,frontend-behavior}.md`。

### 第三批重构 3A：settings.json 统一读写入口，修复 Android 导出设置绕过写锁（2026-11-21）

- **现象**：`settings.json` 在 `laser-api`、`moss-voice`、`laser-host`、`laser-runtime` 与桌面壳各有一套读写；Android 的导出设置直接裸写、绕过进程内写锁，可能与 `/api/settings` 并发保存时互相覆盖；全局设置锁放在第 0 层 `laser-contracts`；Jev 决策接口默认地址在三个包里各写一份。
- **根因与修复**：新增 `laser_runtime::settings_store`（`update` / `lock` / `read` / `read_checked`）：进程内唯一写锁 + 同目录临时文件原子替换，非空但不是 JSON 对象的文件拒绝覆盖，修改闭包出错不写盘；`laser-api`、`moss-voice::settings`（7 处）、`laser-host`、`LaserSettings` 与桌面壳 `export.rs`（含 Android 分支）全部改用它，删除 `laser_contracts::with_settings_file_lock`。`moss-voice` 与桌面壳新增对第 1 层 `laser-runtime` 的依赖；`moss-voice` 写设置失败的提示与 `laser-api` 统一为“读取 / 写入 settings.json 失败：…”。Jev 地址收口为 `laser_contracts::OPENROUTER_DECISIONS_URL`，独立的 `moss-voice-server` 保留自有常量并加测试与 `moss-voice` 比对。评估后不拆 `moss-voice-config`（`settings.rs` 依赖 `colab`、`local_models`、`models`，调用方本就同链进桌面程序，编译收益小）。
- **验证**：新增 `settings_store` 5 项（保留其他键无残留临时文件、损坏 / 非对象文件不覆盖、缺失文件与父目录创建、闭包失败不写、16 线程并发写不同键全部保留）与 `defaults_match_voice_center` 1 项；`moss-voice` 96 项通过；全工作区 clippy 零警告、1,453 项测试通过，分层门禁通过；Android 实机导出设置未验（`unverified`）。
- **关联**：`crates/laser-runtime/src/{settings_store.rs,config.rs,lib.rs}`、`crates/laser-api/src/settings.rs`、`crates/moss-voice/{Cargo.toml,src/settings.rs,src/models.rs}`、`crates/laser-host/src/lib.rs`、`crates/laser-contracts/src/lib.rs`、`crates/moss-voice-server/src/jev.rs`、`apps/desktop/src-tauri/{Cargo.toml,src/export.rs}`、`docs/developer/architecture.md`。

### 加固缓存清理脚本安全边界、修复发版重跑正文哈希失配并同步开发文档（2026-11-21）

- **现象**：`scripts/clean-build-cache.sh` 漏扫 `.dylib` OSO 调试引用、macOS 缺 `nm` 时 fail-open 删文件、非 UTF-8 符号名可能触发 `UnicodeDecodeError`、`--dry-run` 对超期增量会话重复计费、未阻断中间段软链穿透，且与 `clean-build-cache.ps1` 一并将独立工作区 `apps/moss-voice-local/target` 当成误生子目录整删；`release.yml` 重跑已有 Release 覆盖上传资产后未更新正文 SHA-256 表；部分开发文档滞后于近期重构（缺少 3 个新 crate、局域网配对 token 持久化与协议 7 / `CATALOG` 27 项 / `kws` / `dispatch_json` / 可注入遥测 / schema v20 `status_revision`）。
- **根因与修复**：`clean-build-cache.sh` 补齐 `profile_dir`/`deps_dir` `.dylib` OSO 扫描、macOS 缺 `nm` fail-closed、`errors="replace"`、已标删父目录去重、`has_symlink_component` 全链路软链拦截（含第 0 步 `cargo-sweep`），并与 `clean-build-cache.ps1` 同步豁免 `apps/moss-voice-local/target` 整删（改由 `cargo-sweep` 按 3 天清理）；`clean-build-cache.ps1` 同步修复 `Get-Item` 目录匹配、不跟随重解析点的目录遍历与 `Remove-TreeSafe`（清只读并容错占用锁文件）；`release.yml` 在 `gh release upload --clobber` 后追加 `gh release edit "$TAG" --notes-file release-notes.md`；同步 `AGENTS.md` 与 `docs/developer/{standards,architecture,api-contracts,db-schema}.md`。
- **验证**：`scripts/tests/clean-build-cache.test.mjs` 新增 2 项回归测试（覆盖 `--dry-run` 不重复计费、叶子/中间段软链防穿透、豁免 `apps/moss-voice-local/target`、macOS `.dylib` OSO 与缺 `nm` fail-closed），`scripts/tests/release-gates.test.mjs` 补齐重跑正文同步断言；57/57 项脚本单测、`bash scripts/clean-build-cache.sh --dry-run`、`check-crate-layers.mjs` 与 `check-repo-hygiene.mjs`（含 `.ps1` 纯 ASCII）全通过。未改动桌面/后端源码，跳过桌面主程序重编；`clean-build-cache.ps1` 与 `release.yml` 实跑待 Windows 与发版流水线验证（`unverified`）。
- **关联**：`scripts/clean-build-cache.sh`、`scripts/clean-build-cache.ps1`、`scripts/tests/clean-build-cache.test.mjs`、`.github/workflows/release.yml`、`scripts/tests/release-gates.test.mjs`、`AGENTS.md`、`docs/developer/{standards,architecture,api-contracts,db-schema}.md`。

### 修复激光安全与并发、语音权限边界及前端急停状态高危隐患（2026-11-20）

- **现象**：激光发送收尾阶段报警/断线与取消并发时故障会被吞并，并发 `resume` 存在绕过非取消态的竞态，连接探测与非变更安全动作未隔离并发双开且探测会剥离 `UncertainJob` 句柄，图片预览与 `S 500`/`S+500` 功率缩放、`$CD` 异常、SD 哈希校验、局域网扫描线程和停机终态存在漏洞；正式版默认放行开发端口 CORS，`/v1/auth/challenge` 漏校桌面会话，内置语音服务缺少连接/待审设备/固件下载并发上限、OTA 错绑 `Client-Id` 仍签发令牌、`voice_persona_tool` 撤销后仍可写回，`moss-mcp-client` 未约束子进程树与 HTTP 代理；前端发送/续雕断连（`status === 0`）误报失败或急停串口目标失配、`WorkbenchCanvas` 拖拽可能残留全局点击捕获器吞掉顶栏急停，以及局域网预览 401、审批窗被预览窗遮挡、纯表面材料选项缺失、弹窗关闭未清敏感状态和多处轮询/吞错问题。
- **根因与修复**：
  - 激光链路与接口门禁：`laser-device` 新增 `wait_until_idle_or_cancel`、修复流式写入与收尾取消并存时的故障优先权、`verify_sd_file_hash` 与 `cancel_with_sd_monitoring` 的 EOF/未终止/复位检测、`rescale_gcode_line_s` 空白与 `+` 号处理，以及 `fetch_fluidnc_config`/`load_features`/`probe_opened_device` 仅豁免旧 GRBL `error:3`（`laser_off` 跳过 `$CD`，`unlock` 在非断线/非失联的 Alarm 态仍可解锁）；`laser-api` 统一 `target_open_mutex -> active_jobs -> uncertain_jobs -> short_io_targets` 锁序并引入 `ShortIoGuard` 防双开且允许 `alters_alarm` 急停直接复用在途句柄并递增 `cancel_epoch`，收紧 `validate_resume_record` 在预留锁后仅放行 `cancelled`，移除图片预览路径穿越兜底，补齐 `safe_action` 失败迁移 `uncertain_jobs`、`finalize_workflow_record` 保护 `result_unknown`、设备发现单飞与有界线程池，并将开发端口 CORS 限定为 debug 构建、`/v1/auth/challenge` 在桌面会话启用时强制校验 `X-Moss-Desktop-Session`。
  - 语音与第三方 MCP 权限边界：`moss-voice-server`/`laser-runtime`/`moss-voice-host` 补齐 HTTP/WS/MQTT 连接与固件分块流式下载并发限额、64 条待审设备上限、O(1) 设备授权查询、OTA 按 `bound` 签发令牌与方括号 IPv6 `Host` 校验，以及 `PersonaStore::save_active_if` 锁内撤销复核；`moss-mcp-client` 接入 `process-wrap`（`KillOnDrop` + Windows `CREATE_NO_WINDOW`/`JobObject` + Unix `ProcessGroup::leader` 与 `waitid(WNOWAIT)` 退前进程组清扫）并启用 `.no_proxy()` 与 `http://localhost` 回环固定解析。
  - 前端安全与契约：`HomePage`/`MaterialLabPage`/`AiPreviewCenter` 断连未知结果统一保留规范目标并持续轮询，`WorkbenchCanvas` 自动撤除点击捕获器并清理 `pointercancel`/卸载监听，统一局域网鉴权预览与 `ApprovalCenter` 层级，补全 `DrawMaterialCard`/`WorkbenchMaterialCard`/`MaterialModal` 纯表面材料支持、`HomePage` 握手期防重入、`SettingsModal`/`CloseConfirmModal` 关闭重置、`TwinPage` 与 5 个语音卡片单调序号/单飞守卫，以及 4 处吞错与乐观更新回滚。同步更新 `docs/developer/api-contracts.md` 与 `docs/developer/safety.md`。
- **验证**：`cargo clippy --workspace --all-targets -- -D warnings` 零警告，`cargo test --workspace` 1,447 项全通过（51 组，含新增并发/安全/进程树回归用例），`frontend` ESLint 零告警、362 项前端单测与 Vite 生产构建通过，55 项脚本单测与分层/卫生门禁通过，40/40 项回环 E2E（API + Chrome UI）通过，16/17 项浏览器交互测试通过（仅 `tests/twin-render.browser.mjs` 在无头软件 WebGL 下 0.5 秒出帧 10 次略低于既有阈值 11），已执行 `bash scripts/quick-update-desktop.sh --with-host` 原地更新并验签本机 `/Applications/MOSS.app` 与 `moss-host` 并清理 3 天超期缓存。独立工作区 `apps/moss-voice-local` 未改动未重测；真实激光硬件、真机小智固件与 Windows/Android 实机打包未验（`unverified`）。
- **关联**：`crates/laser-device/src/{connection,connection/job,probe,discovery}.rs`、`crates/laser-tools/src/lib.rs`、`crates/laser-api/src/{access,connection,jobs,routes,safe_action,send,workflow,generation/image_upload}.rs`、`crates/laser-runtime/src/db.rs`、`crates/moss-voice-server/src/{lib,firmware,mqtt,ota,persona,session/connect}.rs`、`crates/moss-voice-host/src/builtin/{conversation,devices,plugins}.rs`、`crates/moss-mcp-client/{Cargo.toml,src/client.rs}`、`frontend/src/{pages,components,styles/10-component-inline.css,authSession.js,materialSelectState.js}`、`docs/developer/{api-contracts,safety}.md`。

### `clean-build-cache.sh` 补齐 macOS 孤儿与失效 `.rcgu.o` 自动清理（2026-11-20）

- **现象**：macOS 默认使用 `split-debuginfo=unpacked`，在 `target/*/deps/` 下留下大量 `<crate>-<hash>.<cgu>.rcgu.o` 及无哈希静态库 `.rcgu.o`；`cargo-sweep` 与原 `clean-build-cache.sh` 按完整后缀分桶均无法识别，长期堆积可达十余 GB。
- **根因与修复**：在 `scripts/clean-build-cache.sh` 追踪本趟待删/已删路径并新增第 6 步，按 `(stem, hash)` 存活产物、Mach-O 顶层二进制 `nm -pa` OSO 调试表以及 `ar -t` 静态库归档成员交叉核验，在同趟清理及 `--dry-run` 预览中统一剔除孤儿与失效 `.rcgu.o`，并按 `deps/` 汇总输出避免刷屏。
- **验证**：新增 `scripts/tests/clean-build-cache.test.mjs` 2 项真实临时目录回归测试（覆盖 `--dry-run` 同趟联动、存活第三方与带连字符二进制保留、真实 `ar` 归档成员校验及 3 天超期孤儿清理），`bash scripts/clean-build-cache.sh --dry-run` 与 `node scripts/verify.mjs` 全部通过；未改动桌面程序源码，跳过桌面主程序重编。
- **关联**：`scripts/clean-build-cache.sh`、`scripts/tests/clean-build-cache.test.mjs`。

### 固定 Android 验签工具版本，修复正式证书被误判不匹配（2026-11-19）

- **现象**：`v0.3.12` 已完成 Android APK 构建，但验签步骤报证书不匹配，发布任务被跳过。
- **根因与修复**：Build Tools 37.0.0 改变了 `apksigner --print-certs` 的输出，原流程自动选最新版后读不到指纹。发版验签固定到 36.0.0，比对失败时打印两个证书指纹，仍要求 APK 仅有一个与固定证书吻合的签名者。
- **验证**：用两版 `apksigner` 验证同一份已发布的 `v0.3.11` APK，确认指纹与固定证书一致且旧解析在 37.0.0 下读不到指纹。本机构建的 `v0.3.12` APK 通过验签及更新签名校验，53 项脚本测试通过，GitHub 三端构建与发布成功。
- **关联**：`.github/workflows/release.yml`、`scripts/tests/release-gates.test.mjs`、`docs/developer/packaging-install.md` §3.8。

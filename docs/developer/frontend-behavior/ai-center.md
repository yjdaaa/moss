# 设置 → 高级 `/settings/advanced` 行为契约

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件保留原 `§12` 编号；对应 `frontend/src/pages/AiCenterPage.jsx`、`shared/ai/`、`shared/device/`）。

## 12. 设置 → 高级 `/settings/advanced`

- 旧书签 `/ai` 转到 `/settings/advanced`。桌面端、普通浏览器和手机远程模式都能进入，仍按运行环境限制各项能力。
- `SettingsHome` 在高级页显示调机与测试列表、服务端口和过程记录。`AiCenterPage` 只挂载当前工具，返回上一级回到列表。三个子路径依次是 `checkup`、`testing`、`records`。
- 旧地址 `/settings/advanced/card` 与 `/settings/advanced/read` 自动替换跳转到 `/material-lab` 并直接弹出材料页试刻弹层（分别进入综合测试卡第 1 步与“读以前刻过的卡”模式），刷新与返回均不会反复弹出，且绝不自动生成或发机；两项能力与读卡结果界面唯一归口在 `features/materials/TestBurnSheet.jsx` 与 `CardReadPanel.jsx`（见 [`materials-and-lab.md`](materials-and-lab.md)）。
- 空跑状态入口直达测试与验收，设备连接面板的测速入口直达机器体检。付费测试仍需用户阅读说明并主动触发，进入列表和详情均不发起付费探测。
- **调机工具**：各自使用统一 `ui/` 控件与 `m-` 样式，不再保留旧卡片套娃或重复标题。
  - **机器体检**（`shared/ai/components/MachineCheckupCard.jsx`，`#ai-link-check`，纯逻辑在 `shared/device/linkCheck.js`，单元测试 `tests/linkCheck.test.mjs`）：
    - 数据来源：用 `useDeviceConnection` 读出已保存的连接方式、串口 / 波特率或 IP / 端口，由 `linkCheckTarget` 算出机器标识，并结合父级 `connectionStatus` 与 `hasActiveJob` 判断当前机器是否已连接及是否存在在途/待确认停机任务。
    - 合并为单个分组，依次展示当前雕刻机（`#ai-tuning-connection-bar`）、上次结果（`#ai-link-check-result`，长结果与历史 `#ai-link-check-history` 折行展示防溢出）和「测通信速度」主按钮（`#ai-link-check-btn`，悬停提示“只发停顿 0 秒的指令（G4），激光头不动、不出光，几秒钟测完”），组底附一句说明；有进行中或待确认停机的任务时按钮禁用并给出提示，未连接时由当前雕刻机行提供唯一「连接设备」按钮 `#ai-tuning-connect`。
- **「AI 测试与验收」子页（`#voice-group-ai-testing`）**：去掉外层折叠框与重复标题，直接平铺为独立分组：桌面端在顶部按需平铺「小智语音联调」（状态清单、提示词复制与默认折叠的高级录音台 `#voice-ai-bench-advanced-fold`）或「本机 AI 联调」开关；其下平铺「空跑」（`#voice-laser-bench-box`，含 `Switch` 空跑开关 `#voice-laser-dry-run-toggle`、限速输入 `#voice-laser-dry-run-feed`、倒计时 `#voice-laser-dry-run-remaining` 与底部说明 `#voice-laser-bench-hint`）、「复制测试说明」（主按钮 `#voice-laser-bench-copy-btn`）与「实机验收清单」单行入口（`#ai-hardware-acceptance`，点开 `Sheet` 核对 6 项）。
  - 测试时间窗进行中持续刷新，到期或刷新失败在平铺警告条 `#voice-ai-bench-active-banner` 立刻由「物理动作已锁定」改为「测试状态待确认」（`benchWindowsUnconfirmed`），不依赖折叠栏：
  - **桌面端且为内置语音链路**（`isVoiceCenterAvailable()` 为真且语音模式为 `builtin`）：
    - 挂载内层子组件复用 `useVoiceBuiltin()`；状态尚未返回或拉取失败时显式展示 `#voice-ai-bench-voice-loading` / `#voice-ai-bench-voice-error`（附 `#voice-ai-bench-retry` 重试按钮）而非静默隐去语音联调；
    - 就绪后平铺展示「小智语音联调」（① `#voice-ai-bench-checklist` 3 项状态行含 `Switch` `#voice-debug-inject-switch`、确认框、依附其下的「允许 AI 测试看照片」开关行 `#voice-debug-camera-view-row` / `#voice-debug-camera-view-switch`［调试关时置灰禁用，打开前确认一次说明可能发给绑定的云端识图模型，关调试开关连带关闭］与 `#voice-debug-inject-meta`；② `#voice-ai-bench-prompt-actions` 手动问题说明 `#voice-ai-bench-issue-input` 与 `#voice-ai-bench-copy-analyze` / `#voice-ai-bench-copy-audit` / `#voice-ai-bench-copy-replay`；③ 默认折叠 `Disclosure` `#voice-ai-bench-advanced-fold` 含 `#voice-ai-bench-copy-e2e` 与 `#voice-bench-recordings-box`，收起立即停麦）与下方的「空跑」「复制测试说明」。
    - 卡片内“去连接 / 去标记”按钮仍调用 `gotoVoiceGroup`，经路由跳到 `/device/voice` 对应分组。
  - **非桌面端（网页 / 手机）或官方语音链路**：
    - 不渲染小智语音联调提示词与录音台（桌面官方模式保留「本机 AI 联调」开关），仅展示平铺的「空跑」「复制测试说明」与「实机验收清单」：
    - ① 「允许 AI 真机空跑测试」`Switch` `#voice-laser-dry-run-toggle`（未连接禁灰且点击穿透触发 `showConfirm` 引导连接，开启二次确认走 `/api/settings`，状态行 `#voice-laser-bench-status`、限速 `#voice-laser-dry-run-feed` 与剩余时间 `#voice-laser-dry-run-remaining`，输入框聚焦时不吞掉远端限速同步，只读客户端隐藏开关与限速框）；
    - ② 「复制测试说明」按钮 `#voice-laser-bench-copy-btn`（纯函数 `buildLaserBenchPrompt`）。
    - 空跑开启时顶栏显示 `#nav-dry-run-badge` 并同时标注折算 200% 倍率后的实际下发 `F` 值，工作台、画板、材料实验室、AI 预览与审批中心 5 处开刻 / 续雕确认框顶部均醒目提示「空跑模式：本次强制 S0 不出光」，点射与走边框收到 `dry_run: true` / `laser_on: false` 回执时明确提示「空跑模式已拦截出光」，所有环境下点击顶栏徽标均直达 `/settings/advanced/testing`。
  - **实机验收清单**（`shared/ai/components/HardwareAcceptanceCard.jsx`，`#ai-hardware-acceptance`，r109 二期，纯逻辑在 `shared/ai/aiCenterState.js`，单元测试 `tests/aiCenterRecords.test.mjs`）：
    - 在页面中以单行可点 `Row` 展示剩余待核对数量（`#ai-hw-progress-pill`），点开 `Sheet` 按风险从低到高列出 6 项真机待验条目，勾选状态保存在 `localStorage` 的 `moss_ai_hardware_acceptance_v1` 仅作本机备忘；
    - 支持可选现场说明 `#ai-hw-note`、一键复制仅未勾选项（`#ai-hw-copy-pending`）或全部项（`#ai-hw-copy-all`）的脱敏验收引导提示语（`buildHardwareAcceptancePrompt` 复用 `stripSecretsAndPaths` 并补充 MAC、串口、非回环 IPv4/IPv6 与其余路径脱敏，声明每次运动/出光/计费前须征得当次同意）及「重置勾选」`#ai-hw-reset`，绝不向设备发送指令。
- 实机验收清单用当前页面名称，只保留一个关闭按钮。联调状态由开关和下方入口信息显示，尚未回放的回归集用中性色提示。空跑与摄像头授权条件不变。
- **「AI 任务记录」子页**：挂载只读卡片 `shared/ai/components/AiTaskRecordsCard.jsx`（`#ai-task-records`，纯逻辑在 `shared/ai/aiCenterState.js`）：
  - 每次进入子页或页面重新可见（`useVoiceSurfaceVisible()`）时拉取 `POST /api/workflow {action:"recent"}`（经 `isAiOrigin` 过滤出 AI 来源任务），桌面会话下（`hasDesktopSession()`）同时拉取 `GET /v1/approvals?status=all`（最多最近 50 条）；非桌面端跳过审批接口并说明“审批记录仅在电脑端桌面窗口可见”。
  - 类型 `tab` 与来源 `source` 用 `replaceState` 写入当前网址，默认值省略，刷新后按当前权限恢复。列表显示可读原因，记录编号、含实体标识的摘要与错误码在详情中核对。
  - 类型切换使用 `Segmented`（`#ai-records-tab-all` / `#ai-records-tab-workflows` / `#ai-records-tab-approvals`），按来源筛选使用 `Button` + `Picker`（`#ai-records-source`），刷新使用 `Button`（`#ai-records-refresh`）；没有记录时使用统一 `Empty` 空状态且不显示“0 条”；**严格只读**，不在此提供批准、拒绝或发送按钮。

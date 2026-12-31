# 设置 → 高级 `/settings/advanced` 行为契约

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件保留原 `§12` 编号；对应 `frontend/src/pages/AiCenterPage.jsx`、`shared/ai/`、`shared/device/`）。

## 12. 设置 → 高级 `/settings/advanced`

- 旧书签 `/ai` 转到 `/settings/advanced`。桌面端、普通浏览器和手机远程模式都能进入，仍按运行环境限制各项能力。
- `SettingsHome` 在高级页显示调机与测试列表、服务端口和过程记录。`AiCenterPage` 只挂载当前工具，返回上一级回到列表。五个子路径依次是 `checkup`、`card`、`read`、`testing`、`records`。
- 空跑状态入口直达测试与验收，设备连接面板的测速入口直达机器体检。付费测试仍需用户阅读说明并主动触发，进入列表和详情均不发起付费探测。
- **调机工具**：各自使用统一 `ui/` 控件与 `m-` 样式，不再保留旧卡片套娃或重复标题。
  - **机器体检**（`shared/ai/components/MachineCheckupCard.jsx`，`#ai-link-check`，纯逻辑在 `shared/device/linkCheck.js`，单元测试 `tests/linkCheck.test.mjs`）：
    - 数据来源：用 `useDeviceConnection` 读出已保存的连接方式、串口 / 波特率或 IP / 端口，由 `linkCheckTarget` 算出机器标识，并结合父级 `connectionStatus` 与 `hasActiveJob` 判断当前机器是否已连接及是否存在在途/待确认停机任务。
    - 合并为单个分组，依次展示当前雕刻机（`#ai-tuning-connection-bar`）、上次结果（`#ai-link-check-result`，长结果与历史 `#ai-link-check-history` 折行展示防溢出）和「测通信速度」主按钮（`#ai-link-check-btn`，悬停提示“只发停顿 0 秒的指令（G4），激光头不动、不出光，几秒钟测完”），组底附一句说明；有进行中或待确认停机的任务时按钮禁用并给出提示，未连接时由当前雕刻机行提供唯一「连接设备」按钮 `#ai-tuning-connect`。
  - **综合测试卡**（`features/materials/TestCardCard.jsx`，`#ai-test-card`）：
    - 使用分组行 `#ai-laser-class` 经 `Picker` 选择激光器类型（`二极管 5–10W` / `二极管 20W 以上` / `CO2 激光管`），已连接时读 `GET /api/machines` 默认填入名册值，修改时在非只读模式下发 `POST /api/machines {action:"set_laser_class", target, laser_class}` 写入名册（机器未登记时不报错打扰）；
    - 主按钮 `#ai-test-card-open`（「去材料实验室生成并烧制」）写入一次性跳转意图 `requestMaterialLabIntent({ testType: "card", laserClass })` 并跳到 `/material-lab`，底部附一句说明 `#ai-test-card-desc`；卡片内绝不自动生成、绝不直接发送出光。
  - **拍照读卡**（`features/materials/CardReadCard.jsx`，`#ai-card-read`，纯逻辑在 `features/materials/cardRead.js`，单元测试 `tests/cardRead.test.mjs`）：
    - 选卡与上传：
      - 挂载与回到前台时经 `GET /api/material-lab/calibrations?test_type=card&limit=10` 从服务端拉取最近综合测试卡摘要列表，选中后调用 `POST /api/material-lab/status` 拉取完整 `card_layout` 与已有 `card_reading`；
      - 没有任何测试卡时，以可点分组行 `#ai-card-read-empty`（「先烧一张综合测试卡 → 去综合测试卡」）直达 `/settings/advanced/card`，不再显示虚线框、重复标题与黄色未登记胶囊；有测试卡时用 `#ai-card-read-select` 经 `Picker` 选卡，配合 `#ai-card-read-pick-btn` / `#ai-card-read-file`（仅触屏设备加 `capture="environment"`）和 `#ai-card-read-refresh` 上传读卡。
    - 读卡与结果：
      - 选照片后经现有 `uploadRawFile` 上传取上传目录相对路径 `file_path`，再调用 `POST /api/material-lab/read-card {calibration_id, image_file}`；过程中显示 `#ai-card-read-loading`（“正在读卡…”），失败按 `detail.error_code` 显示 `#ai-card-read-error`（原因与重拍建议）并可重选照片。
      - 成功后左栏 `#ai-card-read-stage` 经与 `PreviewImage` 相同的鉴权取图方式展示摆正图并按 `card_layout` 坐标叠加雕刻 / 照片推荐描框（缺 `card_layout` 时降级由右侧表格高亮）；
      - 右栏依次展示 `#ai-card-read-rec-raster`（「雕刻推荐」功率/速度/遍数/深浅）与 `#ai-card-read-rec-photo`（「照片推荐」同上加中间调，是否达标完全以后端返回的 `met_target` 为准，未达标时显示接口提示）、置信度 `#ai-card-read-quality`、黄色警告列表 `#ai-card-read-warnings`，以及可切换「改作雕刻推荐 / 改作照片推荐」并点选改选的 5×5 深浅表 `#ai-card-read-grid`（行顺序与摆正图从上到下一致）。
    - 确认保存（`#ai-card-read-save`）：
      - 连着已登记机器且非只读客户端时显示「存雕刻参数」「存照片参数」（仅有效推荐项可勾选，缺项时禁用且不计为已勾）、「雕刻参数同时更新通用推荐」（默认不勾，未勾有效雕刻项时禁用）与「保存到这台机器」按钮 `#ai-card-read-save-btn`（保存期间锁定选卡、刷新与重选照片控件并校验请求序号防切卡串写反馈）——按**雕刻 → 照片**顺序提交：雕刻走 `POST /api/material-lab/select-cell`（`save_to: "machine" | "both"`、`target`），照片走 `POST /api/machines {action:"set_material_params", mode:"photo", source:"test_card", calibration_id, params:{..., midtone_gamma?}}`（照片参数永远只存这台机器，不传 `also_update_library`）；
      - 全部成功显示“已存到 `<机器名>`，之后这台机器雕这种材料会自动用这组参数”，部分失败明确列出已保存与未保存项及原因，只要任一项写入成功即调用 `notifyMaterialsUpdated` 通知工作台 / 材料实验室刷新。
      - 局域网只读客户端隐藏保存控件并显示 `#ai-card-read-readonly`（“当前是只读连接，请在电脑上确认保存。”）；没连机器或未登记时结果照常显示，保存区显示 `#ai-card-read-need-machine`（“连上这台机器后才能保存”）与「连接设备」按钮 `#ai-card-read-connect`。
      - 卡片内绝不发 `/api/material-lab/send` 或 `/api/workflow`。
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

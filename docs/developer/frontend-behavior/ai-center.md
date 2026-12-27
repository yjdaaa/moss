# AI 中心 `/ai` 行为契约

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件保留原 `§12` 编号；对应 `frontend/src/pages/AiCenterPage.jsx`、`shared/ai/`、`shared/device/`）。

## 12. AI 中心 `/ai`

- **页面与导航**：
  - 页面 `pages/AiCenterPage.jsx`（按 `ROUTE_LOADERS` + `lazy` 在 `main.jsx` 注册），左侧导航 `SideNav.jsx` 新增「AI 中心」（`/ai`，位于「数字孪生」之后、「摄像头」之前），**所有环境均显示**（桌面端、普通浏览器与手机远程模式均可进入，不是 `desktopOnly`；单元测试 `tests/sideNavItems.test.mjs`）；顶栏 `Navbar.jsx` 路径标题映射 `"/ai": "AI 中心"`。
  - 容器 `#ai-center-page` 不放介绍文字（r136；精简顶栏下自动留 44px 顶距避让右上悬浮胶囊），以 `VoiceDirtyProvider` 包裹三个可折叠 `VoiceGroup` 分组：`#voice-group-ai-tuning`（默认展开）、`#voice-group-ai-testing`（默认展开）与 `#voice-group-ai-records`（默认收起，按需读取）。
- **「AI 调机」分组（`#voice-group-ai-tuning`，摘要「机器体检 · 综合测试卡 · 拍照读卡」）**：自上而下内嵌三张卡片：
  - **机器体检 · 通信速度**（`shared/ai/components/MachineCheckupCard.jsx`，`#ai-link-check`，纯逻辑在 `src/shared/device/linkCheck.js`，单元测试 `tests/linkCheck.test.mjs`）：
    - 数据来源：用 `useDeviceConnection` 读出已保存的连接方式、串口 / 波特率或 IP / 端口，由 `linkCheckTarget` 算出机器标识，并结合父级 `connectionStatus` 与 `hasActiveJob` 判断当前机器是否已连接及是否存在在途/待确认停机任务。
    - 已连接时：
      - 挂载或切换目标后读一次 `GET /api/device/link-check` 与 `GET /api/machines`，标题旁胶囊优先显示已登记机器名（`machine.display_name`，由 `linkMachineName` 依次取测速记录 `entry.machine` → `connectionStatus.machine` → 名册匹配结果，没有就回退连接描述），悬停 `title` 保留连接描述；
      - 在 `#ai-link-check-result` 显示记下的结果（没测过时提示测一下），结果下方在存在历史记录时加一行 `#ai-link-check-history`（`linkHistoryText`：“最近 N 次：月/日 时:分 约 X 行/秒 · …”，最多显示最近 5 条且最新在前，没有历史不显示）；
      - 右侧按钮 `#ai-link-check-btn`（「测通信速度 / 重新测」，悬停提示“只发停顿 0 秒的指令（G4），激光头不动、不出光，几秒钟测完”）发 `POST /api/device/link-check`（`linkCheckBody`），测量中显示「测量中…」并禁用，结果或失败原因就地显示并同步写入设备日志；有进行中或待确认停机的任务时按钮禁用并给出提示。
    - 未连接时：`#ai-link-check-result` 显示“先连接雕刻机再体检”，右侧显示「连接设备」按钮 `#ai-link-check-connect`（调用 `openConnectionModal` 打开统一设备连接面板）。
  - **综合测试卡**（`features/materials/TestCardCard.jsx`，`#ai-test-card`，排在机器体检卡下方）：
    - 展示一句说明 `#ai-test-card-desc`（“一次烧出功率×速度格子、灰阶条、四角定位标记，用来定这台机器的参数和中间调。”）、标题旁机器名胶囊 `#ai-test-card-machine`（已连接显示已登记机器名或连接描述，未连接显示「未连接」并附提示 `#ai-test-card-connect-hint` 与「连接设备」按钮 `#ai-test-card-connect`）；
    - 提供「激光器类型」下拉 `#ai-laser-class`（`二极管 5–10W` / `二极管 20W 以上` / `CO2 激光管`），已连接时读 `GET /api/machines` 默认填入该机器名册值（无则二极管 5–10W），修改时在非只读模式下发 `POST /api/machines {action:"set_laser_class", target, laser_class}` 写入名册（机器未登记时不报错打扰）；
    - 按钮 `#ai-test-card-open`（「去材料实验室生成并烧制」）写入一次性跳转意图 `requestMaterialLabIntent({ testType: "card", laserClass })` 并跳到 `/material-lab`（材料实验室自动选中综合测试卡，读取一次后清除），卡片内绝不自动生成、绝不直接发送出光。
  - **拍照读卡**（`features/materials/CardReadCard.jsx`，`#ai-card-read`，排在综合测试卡下方，纯逻辑在 `src/features/materials/cardRead.js`，单元测试 `tests/cardRead.test.mjs`）：
    - 选卡与上传：
      - 挂载与回到前台时经 `GET /api/material-lab/calibrations?test_type=card&limit=10` 从服务端拉取最近综合测试卡摘要列表（电脑端生成的卡在局域网已配对手机端同样可直接选到；另提供 `#ai-card-read-refresh` 手动刷新与失败重试 `#ai-card-read-list-retry`），选中后调用 `POST /api/material-lab/status` 拉取完整 `card_layout` 与已有 `card_reading`；
      - 显示“材料 · 厚度 · 生成时间”，没有任何测试卡时显示 `#ai-card-read-empty`（“先烧一张综合测试卡”）与 `#ai-card-read-go-lab`（复用 `requestMaterialLabIntent({ testType: "card" })` 跳去材料实验室）。
      - 上传按钮 `#ai-card-read-pick-btn` / `<input id="ai-card-read-file" accept="image/jpeg,image/png">` 仅在触屏设备（`isTouchCameraDevice`）附加 `capture="environment"`，下方附一行拍摄小贴士 `#ai-card-read-tip`。
    - 读卡与结果：
      - 选照片后经现有 `uploadRawFile` 上传取上传目录相对路径 `file_path`，再调用 `POST /api/material-lab/read-card {calibration_id, image_file}`；过程中显示 `#ai-card-read-loading`（“正在读卡…”），失败按 `detail.error_code` 显示 `#ai-card-read-error`（原因与重拍建议）并可重选照片。
      - 成功后左栏 `#ai-card-read-stage` 经与 `PreviewImage` 相同的鉴权取图方式展示摆正图并按 `card_layout` 坐标叠加雕刻 / 照片推荐描框（缺 `card_layout` 时降级由右侧表格高亮）；
      - 右栏依次展示 `#ai-card-read-rec-raster`（「雕刻推荐」功率/速度/遍数/深浅）与 `#ai-card-read-rec-photo`（「照片推荐」同上加中间调，是否达标完全以后端返回的 `met_target` 为准，未达标时显示接口提示）、置信度 `#ai-card-read-quality`、黄色警告列表 `#ai-card-read-warnings`，以及可切换「改作雕刻推荐 / 改作照片推荐」并点选改选的 5×5 深浅表 `#ai-card-read-grid`（行顺序与摆正图从上到下一致）。
    - 确认保存（`#ai-card-read-save`）：
      - 连着已登记机器且非只读客户端时显示「存雕刻参数」「存照片参数」（仅有效推荐项可勾选，缺项时禁用且不计为已勾）、「雕刻参数同时更新通用推荐」（默认不勾，未勾有效雕刻项时禁用）与「保存到这台机器」按钮 `#ai-card-read-save-btn`（保存期间锁定选卡、刷新与重选照片控件并校验请求序号防切卡串写反馈）——按**雕刻 → 照片**顺序提交：雕刻走 `POST /api/material-lab/select-cell`（`save_to: "machine" | "both"`、`target`），照片走 `POST /api/machines {action:"set_material_params", mode:"photo", source:"test_card", calibration_id, params:{..., midtone_gamma?}}`（照片参数永远只存这台机器，不传 `also_update_library`）；
      - 全部成功显示“已存到 `<机器名>`，之后这台机器雕这种材料会自动用这组参数”，部分失败明确列出已保存与未保存项及原因，只要任一项写入成功即调用 `notifyMaterialsUpdated` 通知工作台 / 材料实验室刷新。
      - 局域网只读客户端隐藏保存控件并显示 `#ai-card-read-readonly`（“当前是只读连接，请在电脑上确认保存。”）；没连机器或未登记时结果照常显示，保存区显示 `#ai-card-read-need-machine`（“连上这台机器后才能保存”）与「连接设备」按钮 `#ai-card-read-connect`。
      - 卡片内绝不发 `/api/material-lab/send` 或 `/api/workflow`。
- **「AI 测试与验收」分组（`#voice-group-ai-testing`）**：原语音中心的 `AiBenchAssistantCard` 以 `embedded` 方式直接平铺在组内（2026-12-23，r130：不再套第二层分组框与「AI 联调与测试」标题，内部元素 id 不变）；联调状态摘要与警告色由 `aiBenchSummaryView` 算出并显示在本组组头（警告摘要在窄屏也保留）；
  - 测试时间窗进行中即使收起分组也继续刷新，到期或刷新失败立刻由「物理动作已锁定」改为「测试状态待确认（请展开检查）」（`benchWindowsUnconfirmed`），空跑或测试时间窗激活时自动展开本组：
  - **桌面端且为内置语音链路**（`isVoiceCenterAvailable()` 为真且语音模式为 `builtin`，优先读 `main.jsx` 的 `voiceStatus?.mode` 并在挂载时通过 `voiceApi.status()` 校准）：
    - 挂载内层子组件调用 `useBuiltinStatus({ pollEnabled: surfaceVisible })`，仅在 `/ai` 页面与分组可见时轮询；状态尚未返回或拉取失败时显式展示 `#voice-ai-bench-voice-loading` / `#voice-ai-bench-voice-error`（附 `#voice-ai-bench-retry` 重试按钮）而非静默隐去语音联调；
    - 就绪后同时展示「小智语音联调」（① `#voice-ai-bench-checklist` 3 项状态清单含 `#voice-debug-inject-switch` 开关、确认框与 `#voice-debug-inject-meta`，≤1080px 自动折单列；② `#voice-ai-bench-prompt-actions` 手动问题说明 `#voice-ai-bench-issue-input` 与 `#voice-ai-bench-copy-analyze` / `#voice-ai-bench-copy-audit` / `#voice-ai-bench-copy-replay`；③ 默认折叠 `#voice-ai-bench-advanced-fold` 含 `#voice-ai-bench-copy-e2e` 与 `#voice-bench-recordings-box`）与「激光雕刻机测试」子块。
    - 卡片内“去连接 / 去标记”按钮仍调用 `gotoVoiceGroup`，由 `AiCenterPage` 监听 `VOICE_GOTO_EVENT` 经 `requestVoiceGoto` 转发并跳到 `/voice` 对应分组。
  - **非桌面端（网页 / 手机）或官方语音链路**：
    - 不调用 `useBuiltinStatus`，按非内置模式渲染 `AiBenchAssistantCard`，仅显示「激光雕刻机测试」子块（`LaserBenchSection embedded`，`#voice-laser-bench-box`）：
    - ① 状态行 `#voice-laser-bench-status`（未连接时只写空跑状态；未连接标记与「连接设备」按钮整页只在 AI 调机顶部各留一处，r136）；
    - ② 「允许 AI 真机空跑测试（不出光、限速）」开关 `#voice-laser-dry-run-toggle`（未连接禁灰且点击弹 `showConfirm` 引导连接，开启二次确认走 `/api/settings`，旁置限速 `#voice-laser-dry-run-feed` 与剩余时间 `#voice-laser-dry-run-remaining`，输入框聚焦时不吞掉远端限速同步，失焦后未编辑时自动对齐远端值；只读客户端隐藏开关与限速框）；
    - ③ 「一键复制 AI 激光测试提示词」按钮 `#voice-laser-bench-copy-btn`（纯函数 `buildLaserBenchPrompt`）。
    - 空跑开启时顶栏显示 `#nav-dry-run-badge` 并同时标注折算 200% 倍率后的实际下发 `F` 值（如「实际下发 F1000，200% 倍率下不超过 2000 mm/min」），工作台、画板、材料实验室、AI 预览与审批中心 5 处开刻 / 续雕确认框顶部均醒目提示「空跑模式：本次强制 S0 不出光」，点射与走边框收到 `dry_run: true` / `laser_on: false` 回执时明确提示「空跑模式已拦截出光」，所有环境下点击顶栏徽标均直达 `/ai`。
  - **待实机验收清单**（`shared/ai/components/HardwareAcceptanceCard.jsx`，`#ai-hardware-acceptance`，r109 二期，纯逻辑在 `src/shared/ai/aiCenterState.js`，单元测试 `tests/aiCenterRecords.test.mjs`）：
    - 默认折叠的 `<details>` 卡片，按风险从低到高列出 6 项真机待验条目，勾选状态保存在 `localStorage` 的 `moss_ai_hardware_acceptance_v1` 仅作本机备忘；
    - 支持可选现场说明 `#ai-hw-note`、一键复制仅未勾选项（`#ai-hw-copy-pending`）或全部项（`#ai-hw-copy-all`）的脱敏验收引导提示语（`buildHardwareAcceptancePrompt` 复用 `stripSecretsAndPaths` 并补充 MAC、串口、非回环 IPv4/IPv6 与其余路径脱敏，声明每次运动/出光/计费前须征得当次同意）及「重置勾选」`#ai-hw-reset`，绝不向设备发送指令。
- **「AI 任务记录」分组（`#voice-group-ai-records`，默认收起，r109 二期）**：挂载只读卡片 `shared/ai/components/AiTaskRecordsCard.jsx`（`#ai-task-records`，纯逻辑在 `src/shared/ai/aiCenterState.js`）：
  - 每次分组展开或页面重新可见（`useVoiceSurfaceVisible()`）时拉取 `POST /api/workflow {action:"recent"}`（经 `isAiOrigin` 过滤出 `voice` / `mcp_bridge` / `gateway` 等 AI 来源任务，排除手工工作台/画板任务），桌面会话下（`hasDesktopSession()`）同时拉取 `GET /v1/approvals?status=all`（最多最近 50 条，复用 `approvalHistoryStatus` / `approvalOutcomeReason` / `approvalListSummary`）；
    - 非桌面端跳过审批接口并说明“审批记录仅在电脑端桌面窗口可见”。
  - 提供类型切换（`#ai-records-tab-all` / `#ai-records-tab-workflows` / `#ai-records-tab-approvals`）、按 AI 来源筛选（`#ai-records-source`）与手动刷新（`#ai-records-refresh`），**严格只读**，不在此提供批准、拒绝或发送按钮（所有安全操作仍留在全局审批卡与原页面）。

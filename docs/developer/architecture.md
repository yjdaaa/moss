# 架构总览

本文描述当前仓库结构，依据根级 workspace、各 `Cargo.toml`、源码与测试整理。

## 1. 进程与入口

| 进程 | 位置 | 说明 |
| --- | --- | --- |
| `moss-desktop` | `apps/desktop/src-tauri` | Tauri 2 外壳。`run()` 先安装 panic 钩子与控制台关闭钩子，再在进程内初始化 `laser_host::HostApplication`，启动 HTTP 服务与 MCP 桥，最后创建窗口。桌面平台带系统托盘；关闭窗口被拦截并通知前端弹出"托盘 / 退出"选择。Android/iOS 通过 `mobile_entry_point` 复用同一份代码，前端资源来自 `frontend/dist` |
| `moss-host` | `apps/moss-host` | 命令行宿主。`serve` 启动 HTTP 服务与 MCP 桥并阻塞；无参数时只跑三项启动自检 |
| 前端 | `frontend/` | `src/main.jsx` 通过 `src/app/routes.js` 解析首页、画板、材料、设备与设置。小智、摄像头与孪生在 `/device` 下，AI 账号在 `/settings/ai`。生产资源由 `laser-api` 通过 `rust-embed` 嵌入并从 `/`、`/assets/*` 提供；Tauri 内嵌页启动时用 `get_backend_origin` 获取实际回环端口（失败则显示错误），桌面同源页使用当前地址；独立 Vite 开发页仍回退到 `http://127.0.0.1:9666` |

## 2. crate 分层

仓库内普通依赖只向下，第 2 层还允许同域依赖。激光域与语音域互不依赖，经共享类型或编排层注入接口往来。测试依赖可跨域，任何依赖都不得指向应用壳。层级与例外见 [分层检查](../../scripts/check-crate-layers.mjs) 的 `LAYERS` 与[测试](../../scripts/tests/crate-layers.test.mjs)。

`crates/laser-contracts/tests/type_boundary.rs` 随测试运行，禁止 `laser-tools`、`laser-device`、`laser-core` 依赖 `serde_json` 或使用 `Value` 动态访问器，所有跨 crate 数据必须经 `laser-contracts` 的强类型结构。这三个 crate 也不得依赖 `moss-ai-protocol`。

`moss-ai-protocol` 只返回协议类型、有界字节和结构化错误。默认纯核心供 `laser-runtime` 使用，`blocking` 与 `async` 可独立或同时开启。账本事务归运行时，图片解码、业务响应映射和慢请求调度留给调用方。

| 层 | 模块 | 职责 | 关键符号或入口 |
| --- | --- | --- | --- |
| 0 | `laser-contracts` | 纯数据模型与 JSON Schema：材料库、workflow / calibration 记录、工具参数与 `ToolCallResult`、MCP 遥测单例、内置材料库；调用方上下文、审批与审计类型、工具风险分级 | `MaterialLibrary`、`WorkflowRecord`、`ToolCallResult`、`builtin_material_library`、`CallerContext`、`ApprovalRecord`、`AuditEntry`、`tool_risk` |
| 0 | `moss-ai-protocol` | Rank 0 公共 AI 协议层（`default = []` 零网络核心，可选 `blocking` / `async` 客户端基线）：供应商与槽位纯类型、`CredentialBindingScope` 与百炼中转前缀保留归一化、结构化 `UpstreamError`、防投毒 `DialectCapabilityCache`、SSRF 公网单播/同源回环校验与三级模型能力/端点纯函数 | `ProviderProtocolFamily`、`CredentialBindingScope`、`UpstreamError`、`DialectCapabilityCache`、`compute_effective_request_scope`、`infer_from_model_id` |
| 0 | `moss-xiaozhi-proto` | 小智消息、音频帧、OTA、设备令牌和 NVS 编解码 | `decode_frame`、`TokenSigner` |
| 0 | `moss-voice-local-proto` | 本地模型辅助进程的标准输入输出帧协议（JSON 头与二进制音频） | `PROTOCOL_VERSION`、`Op` |
| 0 | `moss-local-camera` | 原生外置 USB 摄像头枚举与单帧抓拍，排除内置与虚拟镜头 | `LocalCameraDevice`、`capture_jpeg` |
| 0 | `moss-mcp-client` | 第三方 MCP 客户端，管理 stdio / Streamable HTTP 连接、授权与调用 | `Manager`、`DispatchGuard` |
| 0 | `moss-process` | 跨平台子进程生命周期守卫：Windows Job Object（`KILL_ON_JOB_CLOSE`）进程树托管句柄，供 OneJev / 本地视觉 / Laya / `moss-voice-local` / `speech.cpp` 共用；`sysmem` 读取本机物理内存（Windows `GlobalMemoryStatusEx`、Linux `/proc/meminfo`、macOS `sysctl` / `vm_stat`），供加载本地大模型前判断装不装得下 | `JobHandle`、`sysmem::{system_memory, memory_fit, MemoryFit}` |
| 1 | `laser-runtime` | 配置与持久化：`.env` 读取、运行目录解析与实例锁、`settings.json` 唯一读写入口（进程内写锁 + 原子替换，激光后端、语音中心、启动编排与桌面壳导出设置共用）、SQLite schema 与迁移（`db/` 按域分文件）、统一供应商账本（`provider_registry/`）、Jev 反馈解析（`jev_feedback`）、`RuntimeStore` 抽象 | `LaserSettings`、`RuntimeRoot`、`settings_store::{update, lock, read}`、`RuntimeDb`、`RuntimeStore`（`SqliteStore` / `MemoryStore`） |
| 1 | `moss-lan-camera` | 局域网 MJPEG 地址与网卡校验、受限客户端、分片解析、JPEG 校验、单活取流与内存抓拍。仓库内只依赖 `moss-local-camera` 的帧质量算法 | `validate_camera_endpoint`、`CameraMjpegHub`、`VoiceCameraFrame`、`VoiceCameraError` |
| 2 激光 | `laser-core` | 纯算法：字体轮廓（`ttf-parser`）、位图抖动与光栅规划、矢量描边与填充、多边形并集 / 求差 / 内缩外扩（`polygon`，基于 `i_overlay`）、G-code 生成与时间估算、材料推荐与标定矩阵、参数安全范围 | `gcode::write_raster` / `write_outline` / `generate_framing_gcode`、`raster::dither`、`material::calibration_matrix`、`safety::validate_core_job` / `evaluate_material` |
| 2 激光 | `laser-device` | 硬件通信：串口与 TCP 传输、有界握手、FluidNC `$CD` 配置解析、Idle 与引脚预检、字符计数流控与 `Bf:` 自适应窗口、S 值按 `$30` 换算、实时字节、mDNS 发现、SD 卡 HTTP 上传、错误码翻译、`FakeGrbl` 测试桩 | `DeviceTransport`、`ConnectionSpec`、`DeviceConnection`、`JobWorker`、`authorize_send`、`RealtimeCommand`、`discover_controllers` |
| 2 激光 | `laser-tools` | MCP 工具目录与不依赖宿主的工具实现：连接检查、安全动作、桌面应用与开发者命令 | `ToolCatalog`、`execute_check_laser_connection`、`execute_laser_safe_action`、`resolve_connection_spec`、`developer_mode_enabled` |
| 2 激光 | `laser-mcp` | JSON-RPC 2.0 MCP 服务：`initialize` / `ping` / `tools/list` / `tools/call`（`rpc.rs`），工具清单与裁剪（`schema.rs`），工具分发与门禁（`dispatch.rs`），连接小智控制台的 WebSocket 客户端（`bridge.rs`，`tungstenite` + `rustls`，同步实现） | `tools_list_json`、`dispatch_tool_call_with`、`HostBackend`、`run_bridge`、`endpoint_from_env` |
| 2 激光 | `laser-api` | HTTP 服务与业务编排：激光宿主的 `/api/*`、`/v1/*` 路由（按系统/设备/工作流/材料拆分子模块并暴露进程内类型化入口 `dispatch_json`），workflow 状态机，发送门禁与 `JobWorker` 调度，材料实验室，局域网配对，桌面会话、严格模式与桌面审批（`approval.rs`），统一供应商账本路由（`ai_providers/`）、慢 AI 异步任务隔离与取消（`ai_tasks.rs`、`draw_ai_cloud/`）、局域网 MJPEG 摄像头设置、凭据读写、来源校验与浏览器推流（`camera/mod.rs` 调用 `moss-lan-camera`），前端静态资源 | `ApiService`、`dispatch_json`、`ShortJobWatch`、`AuthManager`、`abort_all_active_jobs`、`ApprovalService`、`require_r3_authority` |
| 2 语音 | `moss-voice` | 桌面语音中心设置、链路切换、本地模型下载及进程管理 | `VoiceCenter`、`HostHooks` |
| 2 语音 | `moss-voice-providers` | 识别、对话与合成适配，流式处理和音频转换 | `Asr`、`StreamingAsr`、`Llm`、`Tts` |
| 2 语音 | `moss-voice-server` | 设备 OTA、WebSocket、MQTT 与 UDP，会话、音频、对话和工具执行 | `ServerConfig`、`TurnGate`、`ToolExecutor` |
| 2 语音 | `moss-xiaozhi-display` | 小智彩屏渲染、护目镜小机器人动图、中文字库与 `glyph_push` 动态字模补齐、全屏画风与唤醒词 `assets.bin` 纯构造（零网络与异步依赖） | `glyph_font::GlyphFontService`、`goggle_bot`、`render`、`screen_pack`、`wake_pack` |
| 2 语音 | `moss-usb-provision` | 小智 USB 一键配网：串口枚举与激光串口避让、`espflash` 读写 NVS、写后芯片侧 MD5 校验与失败写回、预签设备令牌并登记“已允许”；激光占用、设备密钥由桌面壳传入 | `provision`、`execute_usb_provision_with`、`UsbFlasherSession`、`sweep_usb_temp_dir` |
| 3 | `laser-host` | 组装层：初始化运行目录、配置、数据库、`ApiService`，启动 HTTP 与 MCP 桥，全局退出协调器，语音工具分发与第三方 MCP 接线（`external_mcp`） | `HostApplication`、`InProcessBackend`、`ShutdownCoordinator`、`voice_tool_call`、`external_mcp::ExternalMcp` |
| 3 | `moss-agent` | 本机 Agent（NV13，Claude Code / Codex）：CLI 识别与参数校验、Windows Job Object / Unix 进程组受限运行器、桌面单次审批桥 | `AgentCoordinator`、`AgentRunner`、`detect_cli`、`Provider` |
| 3 | `moss-home` | 家居控制与只读发现（NV15，Home Assistant）：只读实体发现（`home_readonly`）、历史备份只读审计（`home_backup_audit`）、实体白名单策略、桌面或设备策略审批、HTTPS 传输与结果核验；只持宿主弱引用 | `HomeControlCoordinator`、`home_readonly`、`home_backup_audit` |
| 4 | `moss-voice-host` | 内置语音与长期记忆宿主总装配（零 Tauri/UI 依赖）：`BuiltinVoice` 生命周期、设备登记、本地模型/Colab/视觉/家居/声纹/固件/唤醒词/USB 配网编排、唯一本机 AI 调试与模型测试入口（`127.0.0.1:18009`，独立于内置语音启停与官方/内置模式，承载 manifest、单槽实测、5 步整链与持久化 24h 配额门禁）、`ContextHost` 长期记忆与资料库 | `BuiltinVoice`、`BuiltinState`、`init`、`autostart`、`record_moss_event`、`ai_test`、`context::ContextHost` |
| 5 | `moss-host` | 命令行自检与无界面服务 | `apps/moss-host` |
| 5 | `moss-desktop` | Tauri 主窗口、托盘、特权命令与权限清单 | `apps/desktop/src-tauri` |
| 5 | `moss-voice-local` | GPL 独立工作区，运行本地判停、识别、合成与声纹模型 | `apps/moss-voice-local` |
| 前端 | `frontend` | React + Vite 页面与共享组件，单测及端到端测试 | `frontend/src/main.jsx`、`frontend/src/app/routes.js` |

## 3. HTTP 服务

- `ApiService::serve` 在 `std::net::TcpListener` 上手写解析 HTTP/1.1，每个连接一个线程，读超时 10 秒；慢 AI 任务与局域网 MJPEG 上游各用独立的 Tokio 运行时（主连接名额在鉴权与许可抢占后立即归还，避免挤占急停 `0x18`）。
- 首选端口来自 `LASER_WEB_PORT`，否则运行目录 `settings.json` 的 `web_port`，否则 `9666`。绑定失败时向后尝试 50 个端口，再失败则由系统分配；`/api/system/info` 返回 `preferred_port`、`actual_port` 与 `is_fallback`。
- 鉴权：回环地址免鉴权。非回环时，`GET /api/health`、`/v1/capabilities`、`/api/system/info` 与页面/静态资源公开，配对入口凭配对码换取令牌，其余受保护路由要求 `Authorization: Bearer`。配对码由 `POST /v1/auth/challenge`（仅回环，启用桌面会话时须带 `X-Moss-Desktop-Session`）签发，`POST /v1/auth/pair` 换取 token；已配对 token 哈希与固定配对码哈希在 `AuthManager` 锁内同步持久化到运行目录 `settings.json`（支持全部撤销，重启后保留），仅 5 分钟临时配对码与失败限流状态存放在内存中。
- 调用方上下文（`CallerContext`，见[安全边界](safety.md)）只由入口构造：带有效 `X-Moss-Desktop-Session` 的回环请求为 `Desktop`，其他回环请求为 `Loopback`，局域网配对为 `Lan`，进程内小智桥接为 `McpBridge`，内置语音服务为 `Voice { device_id, session_id }`（`laser_host::VoiceBackend`，NV4），审批执行为 `Approval`。请求体里的身份字段在入口删除。
- `/v1/events` 是一次性 SSE：返回单条 `event: ready` 后关闭连接。前端不使用它，进度通过轮询 `POST /api/workflow {action:"status"}` 获得。
- 路由清单与字段见 [Web API 契约](api-contracts.md)。

## 4. MCP 桥

- 先读运行目录 `settings.json` 的 `mcp_endpoint`，未配置时才回退 `MCP_ENDPOINT` 环境变量；有效地址须为 `ws://` 或 `wss://` 且不含 `<` 占位符，否则静默跳过。
- 桥在独立线程中运行 `laser_mcp::run_bridge`，断线按 1 秒起、60 秒封顶指数退避重连，日志中的 token 脱敏。
- 协议版本 `2024-11-05`，服务名 `YOKO_MCP_SERVER`。`tools/list` 使用编译期嵌入的单一黄金清单（`tests/golden/mcp_tools.json`），并与 `ToolCatalog` 名称及顺序校验一致；工具可见范围见[安全入口 §1](safety.md#1-先确认运行时现实)。
- 需要持久化或真实作业的工具（workflow、材料库、标定矩阵、文字任务、正式发送）通过 `HostBackend` 直接调用进程内 `ApiService::dispatch_json` / `dispatch_json_with_watch`（跳过原始 HTTP/1.1 文本报文拼装与头解析，走同一鉴权后门禁与状态机，按预览走边框通过显式 `ShortJobWatch` 条件变量同步开始回执），与网页共用同一套门禁、SQLite 与 `JobWorker`。已移除的旧工具（如 `laser_grbl_tool` / `laser_network_grbl_tool` 等 5 个）按名字调用直接返回 `tool_removed` 并提示替代工具，不触达后端。
- 桥的连接状态、客户端身份与最近请求写入注入的 `McpTelemetry` 实例（`ApiService::with_mcp_telemetry` / `HostBackend::mcp_telemetry`，默认共享 `laser_contracts::global_mcp_telemetry` 单例），由 `/api/system/info` 暴露给前端。

## 4a. 严格模式与桌面审批（P1）

- 开关 `MOSS_FUSION_STRICT`（默认 `false`）。关闭时不执行 R3 严格模式检查；`MOSS_GATEWAY_ENABLED=true` 而严格模式关闭时宿主拒绝启动。
- 唯一检查点 `ApiService::require_r3_authority`，接在 R3 执行入口：`launch_send_job_for`（workflow / 文字任务 / 标定矩阵发送与断点续雕）、`/api/safe-action` 的 R3 动作、`/api/device/framing`。桌面会话放行；小智桥接 / 局域网 / 网关创建审批并返回 202 `approval_required`；本机回环无凭据返回 403 `strict_mode_blocked`；审批身份按当前要素与保存的连接重算摘要并单次消费，执行使用审批保存的连接参数。
- `ApprovalService`（`crates/laser-api/src/approval.rs`，严格模式检查、桌面会话与重启处理在 `approval/` 子模块）管理审批生命周期，数据在 SQLite `approvals` 表（schema v4/v5）；创建、批准、执行与审计在同一事务中，审计写不进去就拒绝。经审批的发送在启动前记 `phase=running`，作业结束由发送线程回写；进程重启时待批准 / 已批准的过期，仍在发送的记为结果未知，均不重放。
- 桌面审批接口 `/v1/approvals*` 只接受桌面会话；会话值由 Tauri 壳启动时生成（`get_desktop_session`），独立 `moss-host serve` 没有桌面会话，严格模式下只能拒绝或等待过期。
- 小智接入点按 `laser_contracts::tool_risk` 分级：严格模式下 R4 与未分级工具直接拒绝，R3 交给执行层生成审批。前端全局审批卡见 [前端行为契约](frontend-behavior.md) §8。

## 4b. 语音中心（P4，仅桌面端）

- crate `crates/moss-voice` 不依赖 Tauri，由 `apps/desktop/src-tauri` 在非 Android / iOS 目标引入（`src/voice.rs`，Tauri 命令见 [接口契约](api-contracts.md) §5）；`laser-host` 的 `external_mcp`（同样限非移动目标）与 `moss-agent`、`moss-home`、`moss-usb-provision` 只用其设置读写；`laser-api`、`moss-host`、Android 不包含进程管理代码。
- `VoiceCenter` 编排页面操作；MOSS 后端的能力经 `HostHooks` 交入：严格模式状态（只读展示；开关由 `voice_strict_set` 写 `.env` 并热切换）、小智桥重连（`HostApplication::restart_mcp_bridge`：先停旧桥、等待其退出，再按 `settings.json` 接新桥）、桥连接状态、设备会话数（切到官方时清零；内置链路由内置服务写入注入的 `VoiceTelemetry` 实例，默认共享 `laser_contracts::global_voice_telemetry` 单例，`/api/system/info` 的 `voice.device_sessions` 读取）、内置服务启停。
- 链路切换：官方 / 内置二选一，切换不改 `mcp_endpoint` 与严格模式，只写 `settings.json` 的 `voice.mode` 并启停内置服务，失败恢复设置与内置服务。旧设置里的历史值 `voice.mode = "self_hosted"` 读作 `builtin`，桌面端在后端初始化后、启动小智桥前调用 `moss_voice::settings::migrate_legacy_self_hosted` 一次性改写（有官方接入点备份则写回顶层 `mcp_endpoint`）。
- 子进程句柄：内置服务的全部本地子进程（OneJev、本地视觉、Laya、`moss-voice-local`、`speech.cpp`、`audio.cpp`）统一共用 `moss_process::JobHandle`（Windows Job Object `KILL_ON_JOB_CLOSE`，随 MOSS 关闭或异常退出结束进程树）。
- 退出顺序：`ShutdownState::request()`（急停与任务清零）→ 停止内置语音服务与第三方 MCP 子进程 → 退出。

## 4c. 内置语音服务（NV，仅桌面端）

- 方案见 [MOSS 内置语音服务技术书](../integration/moss-native-voice-spec.md)。小智设备直接连到 MOSS，不再需要 xiaozhi-server 与接入点。
- `moss-voice-host` 在内置模式随宿主自动启动语音，也可由语音中心启停。设备服务在独立 Tokio 运行时处理 OTA、WebSocket 与 MQTT，不暴露激光 API，不占用发送和急停线程。
- 设备登记 `voice_devices`（schema v6）与 token 密钥（`app_secrets`）由 `moss-voice-host` 的 `DbRegistry` 提供（`crates/moss-voice-host/src/builtin/devices.rs`）；未允许、已撤销或 token 无效的设备在握手后收到 `alert` 提示并断开。
- 上行 Opus 使用 `opus2` 与 libopus，判停后可提前识别和推理。下行由 `PlaybackPump` 编码并按设备缓冲节奏发送，打断时丢弃未播内容。副作用门禁见[语音安全](safety/voice.md)。
- 工具（NV4）：MOSS 工具经 `moss_voice_server::HostTools`（宿主实现 `ToolHost`，桌面端调用 `laser_host::voice_tool_call`，身份 `CallerContext::Voice`）；`approval_required` 的结果直接朗读固定话术，不交给模型改写。设备声明 `features.mcp` 时，会话经同一 WebSocket 做 `initialize`、分页 `tools/list`，设备工具以 `device__<名称>` 提供给模型（`.` 等字符换成 `_`，调用时换回原名）。
- `apps/moss-voice-local` 经 `moss-voice-local-proto` 对接本地模型；模型按需下载并校验 SHA-256。辅助进程与主进程隔离，许可和打包见[安装规范](packaging-install.md)。
- 接入点增强（NV8）：小智桥每个接入点一条线程（主接入点 `mcp_endpoint` + `mcp_extra_endpoints` 最多 4 个），30 秒心跳、90 秒无数据判定断线，遥测按接入点记录状态（`McpTelemetrySnapshot::endpoints`）。工具开关 `mcp_disabled_tools` 由 `ApiService` 持有，经 `HostBackend::tool_disabled` 在 `tools/list` 与调用两处生效，接入点与内置语音共用；`laser_safe_action_tool` 不可关闭。`dispatch_tool_call_with` 统一计入调用统计（`tool_stats`，内存）。
- 桌面壳的 `voice_builtin.rs` 和 `voice_context.rs` 负责命令、对话框与来源校验。宿主通过 `builtin/registry_bridge.rs` 解析[模型槽位](api-contracts/ai-providers.md)，凭据隔离、撤销与切备见[账本安全](safety/ai-providers.md)。

## 5. 设备层与发送链路

传输只有两种：`ConnectionSpec::Serial`（`serialport`）与 `ConnectionSpec::Tcp`（Telnet，默认 23）。没有 HTTP `/command` 通道，也没有 WebSocket 设备通道。

完整发送以[发送门禁 §3](safety/laser.md#3-完整发送的门禁)为准，含严格授权、确认、物理文件 SHA-256、预检、行程与材料复核、取消及完成判据。预检失败不写入加工指令。

- `JobWorker` 逐行流式发送：字符计数流控（2026-11-05 起）：`$CD` 确认为 FluidNC 的网络连接起步 256 字节，串口与未知设备按经典 GRBL 起步 127 字节；无未确认命令时观测到的 `|Bf:` 剩余值即真实容量，窗口取观测最大值 − 1（上限见 `laser-device/src/transport.rs` 的 `MAX_RX_WINDOW`，固件明确不报告缓冲时上限 256），发送中的 `Bf:` 只会抬高、不压低，绝不套高于设备报告值的下限；`$RI` 自动上报设置超时会补发 `G4 P0` 对齐应答，对不齐则不发任何刀路行；S 值按固件 `$30 / 1000`在线换算；`lines_sent` 只统计原文件行。
- SD 脱机模式（`offline_sd=true` 或 `send_mode=sd_offline`）：已验证的内存文件经 FluidNC HTTP `/upload` 写入 SD 卡，用 `$File/ShowHash` 比对固件哈希，再 `$SD/Run`；设备 `$30` 不是 1000 时，上传内容与流式发送相同（已校验行按标尺换算 S 值），固件哈希比对实际上传字节的 SHA-256，原文件 SHA 仍先与确认快照比对（2026-11-05 起），进度来自状态报告的 `SD:` 字段；固件未启用 HashFS、拿不到文件哈希时拒绝 `$SD/Run`（2026-10-14 起）。
- 急停与退出见[安全入口 §2](safety.md#2-高风险类别)。`0x18` 是软件复位请求，不替代硬件急停。

## 6. 存储与运行目录

- 运行目录由 `RuntimeRoot::resolve` 决定：显式参数 → 可执行文件同级 `.runtime/` → 系统用户数据目录（Windows `%APPDATA%\moss`、macOS `~/Library/Application Support/moss`、Linux `$XDG_DATA_HOME/moss` 或 `~/.local/share/moss`）→ 当前目录 `.runtime/`。宿主与桌面端都传 `(None, None)`，因此各桌面平台均写入当前用户数据目录；程序目录只放程序文件，安装与卸载规则见 [安装包与卸载规范](packaging-install.md)。目录内有 `uploads/`、`previews/`、`generated_assets/`、`moss.sqlite`、`settings.json`、`moss.lock`（`fs4` 独占锁，第二个实例初始化失败）。
- SQLite 打开时启用 WAL、5 秒 `busy_timeout`、`synchronous=NORMAL`、`secure_delete=ON`，并执行 schema 迁移（版本见 `laser_runtime::SCHEMA_VERSION`）；文件库下另由 `RuntimeDb::open_readonly` 打开独立只读连接分流高频轮询。启动时 `recover_after_restart` 把残留活动态记录标为 `failed`（列与记录正文同时更新），`prune_historical_records` 定额清理超上限旧记录，`prune_orphan_generated_files` 清理 `generated_assets/` 与 `previews/` 内超 7 天且无数据库引用的自动生成孤儿产物（保留 `uploads/`）；随后审批服务处理遗留审批（§4a）。退出时 `abort_active_records_on_shutdown` 同步更新列与正文状态，并执行 `PRAGMA optimize` 与限时 WAL 截断归并。
- `RuntimeStore` 作用于 `Workflow`、`Calibration` 两种记录（生产环境经 `SplitSqliteStore` 读写分流）；材料库通过 `RuntimeDb::import_material_json` / `export_material_library`（固定 3 次预编译查询）读写。运行时实际写入的记录类型是 workflow 与 calibration；`approvals` 与 `audit_log` 由审批服务写入；`uploads` 为历史保留表，运行时不写入（7 张从未使用过的旧表 `ai_state`、`gui_calibration`、`auth_pairings` 及 4 张通用 `_history` 已在 schema v18 删除，`jobs` 与 `text_tasks` 已在 schema v26 删除）。表结构见 [数据库结构](db-schema.md)。
- 材料库：`LASER_MATERIAL_PARAMS_FILE` 未设置时使用 `builtin_material_library`，保存操作写入 SQLite；设置后另写该 JSON 文件并生成 `.bak` 备份。

## 7. 易误解的实现事实

- 根工作区共用 `Cargo.lock` 与 `target/`，GPL 辅助进程独立。Android 工程在 `apps/desktop/src-tauri/gen/android`。
- `laser-api` 及其他业务 crate 均不直接依赖 `rusqlite`，`RuntimeDb.connection` 收口为 `pub(crate)`，所有 SQLite 读写与事务统一经 `laser-runtime::RuntimeDb` 接口完成（并由 `scripts/check-crate-layers.mjs` 强制把关）。
- 激光 HTTP 与 MCP 桥保持同步；慢 AI 和 MJPEG 代理使用各自的异步运行时。Jev 加工反馈只用于建议，失败时回退本地规则，不直接控制设备。
- `laser_core::safety::evaluate_material` 已由 `laser-api` 接入文字、图片、G-code workflow 预览，以及 workflow / 标定矩阵发送和断点恢复；PVC 与明确危险材料返回 `material_safety_blocked`，成分不明塑料要求澄清。小智提示词仍负责对话层确认与实物复核，不能替代后端门禁。
- Excalidraw 字体没有自托管到 `frontend/public/`，由 Vite 打进 `dist/assets`。

# 开发者安全入口

改高风险代码前先读这页，再进入源码、测试和相关文档。这里是入口，不替代代码里的门禁。仓库级规则见 [`AGENTS.md`](../../AGENTS.md)。

## 1. 先确认运行时现实

- MCP 工具由 `laser_tools::ToolCatalog` 登记、`laser_mcp::dispatch_tool_call_with` 分发；小智连接由 `laser_host::HostApplication::spawn_mcp_bridge` 在 `MCP_ENDPOINT` 有效时启动。桌面端与 `moss-host serve` 走同一条路径。
- 目录共 10 个工具（常规 9 个：8 个核心激光工具 + `open_app_tool`；严格模式与内置语音仅列 8 个激光工具）。`command_execution_tool` 只在 `MOSS_ENABLE_DEVELOPER_COMMANDS=true` 时进入列表并允许执行；`/v1/capabilities` 的 `command_execution` 字段反映该开关。
- 激光工具目录里没有摄像头、Home Assistant、LaserGRBL GUI 自动化工具，提示词不得把它们写成激光工具。内置语音另有视觉（NV12）和 Home Assistant（NV15）工具；HA 控制默认关闭，由用户在语音中心“隐私与家居”同意后开启，默认逐次桌面批准，用户可按设备明确允许直接执行，见 §4.4。
- 底层收发与重复旧入口（`laser_grbl_tool`、`laser_network_grbl_tool`、`recommend_laser_params_tool`、`generate_text_laser_task_tool`、`start_tuned_job_tool`）已于 2026-11-28（r76）移除，按名字调用返回明确的“已移除，请改用对应工具”错误（`tool_removed`），不触达后端。不对外开放任意 G-code 单条下发；文字与基础图形预览统一经 `laser_workflow_tool(action=preview)` 转发 `/api/text-task/generate`，图片素材须先从网页、桌面端或手机上传到 MOSS 上传目录后再走 workflow（r77 起语音 `laser_workflow_tool(action=preview)` 支持 `image="latest_upload"` 引用最近 30 分钟内上传的最新图片，绝不接受任意路径，预览与发送门禁不变）。
- 设备传输只有串口与 Telnet。没有 HTTP `/command`、`[ESP800]` 或 WebSocket 设备通道。

## 2. 高风险类别

以下改动默认按高风险处理，先读本页第 3 节，再读对应源码与测试：

- 完整发送链路：`laser-api` 的 `launch_send_job_for`、workflow `confirm_send`、材料矩阵 `send`、`/api/device/framing`、`/api/device/pointer-fire`（低功率点射，与走边框共用 `run_short_device_job`）。
- 设备层：`laser-device` 的握手、预检、`JobWorker` 流控、实时字节、S 值换算、SD 脱机上传与监控。
- 安全动作：`laser_tools::execute_laser_safe_action` 与 `/api/safe-action`，包括 `unlock`、`home`、`set_origin`、`laser_off`、`absolute_move`、`relative_move`、`emergency_stop`、`soft_reset`、进给/功率倍率，以及只对走边框作业的 `pause` / `resume` / `stop_framing`（2026-11-18）。
- 退出路径：`laser_host::ShutdownCoordinator`、panic 钩子、控制台关闭钩子、Tauri 关闭事件（含 macOS `RunEvent::Exit`）与托盘/菜单栏退出。
- 本地命令与桌面自动化：`command_execution_tool`（30 秒超时）、`open_app_tool`（Windows 经 `ShellExecuteW` 直调系统关联而不经过 `cmd /C start`，禁止向 `.cmd`/`.bat` 传参并对非 `.exe` 目标拦截 `cmd.exe` 元字符；macOS `/Applications/*.app` + `open -a <app> -- <payload>` 10 秒超时，拒绝 NUL/控制字符）。
- 局域网访问：`AuthManager`、`/v1/auth/*` 与公开路由白名单。单 IP 错 5 次锁 15 分钟，回拨时同步收紧锁定截止时间至最多 900 秒，固定码每小时跨 IP 累错 20 次暂停，临时码独立错 20 次失效。固定码 90 天过期，手机 90 天未使用失效。配对、撤销和续期共用写锁，续期释放鉴权状态锁后才写盘，失败仍放行有效令牌，详见[配对契约](api-contracts/v1-auth-and-approvals.md)。
- 浏览器来源校验（CORS）：`laser-api` 的 `is_allowed_origin`、`handle_http_from`、`MOSS_ALLOWED_ORIGINS` 解析（`laser_runtime::config::parse_allowed_origins`）。不得恢复 `Access-Control-Allow-Origin: *`，不得把来源校验改成前缀匹配；前端开发端口（`5173/5177/5178`）仅在 debug 构建的回环请求中允许，release 构建默认拒绝；回环连接的 `Host` 白名单（`is_allowed_loopback_host`，防 DNS 重绑定）不得放宽成任意主机名；回环请求免鉴权，所以跨站网页的 POST 必须在路由前以 403 `origin_not_allowed` 拦下（见 [api-contracts.md](api-contracts.md) §1.6）。

不要用 `command_execution_tool`、桌面自动化、HTTP 逐行发送或前端直连来绕过 workflow 的确认门和在线检查。

- 崩溃钩子只用现有裸句柄发 `0x18`。
- 跳过崩溃线程自己持有的作业表，其他线程持锁时共用约 50 毫秒的重试预算，超时记日志并返回错误，可读取的作业照常尝试急停；`0x18` 急停完成后，再经 `laser_runtime::app_log::write_panic_sync` 无锁同步将崩溃位置与线程名追加到 `<runtime_root>/logs/app/moss.log`（不经过通道、不碰任何共享锁、不抓调用栈，顺序绝不颠倒，r115）。
- 正常退出及信号线程走完整两轮停机（`ApiService::abort_all_active_jobs`）：第一轮先释放仅做空闲/旁观状态监听的 `persistent_session`（绝不向无本机任务的旁观连接发 `0x18`，防止关掉旁观电脑误停另一台电脑正在进行的雕刻），再向全部本机活动句柄与全部待确认停止句柄（已释放句柄的目标并行重连，每个解析地址受 3 秒连接上限约束，DNS 解析本身无超时上限）写完 `0x18`，杜绝第 2 台及之后的机器排在横幅等待后面；
- 第二轮再并行等待独占待确认句柄的复位横幅，且仅对存在运行中活动任务（`active_jobs`）的退出额外做 150 毫秒保活停顿（不抢读共享 `LineReader`，避免接收缓冲含未读状态报文时立即关 socket 触发 TCP `RST` 导致固件丢弃未读 `0x18`），随后完成任务落库收尾。

## 3–4. 分域安全文档索引

原 `§3` 与 `§4`（含 `§4.1`–`§4.14`）按业务域拆分如下，章节编号原样保留；跨模块改动须将涉及的分域文档全部读完：

| 章节 | 主题 | 所在文档 |
| --- | --- | --- |
| §3 | 完整发送的门禁（步骤 0–13 与固定规则） | [`safety/laser.md`](safety/laser.md) |
| §4 开头 | 当前边界与已知未接线项（设备、审批、预览与工具总条目） | [`safety/laser.md`](safety/laser.md) |
| §4 开头 | SVG 导入清洗与不上传边界 | [`safety/svg-import.md`](safety/svg-import.md) |
| §4.1 | 语音授权与停止修补 | [`safety/voice.md`](safety/voice.md) |
| §4.2 | 本机 Agent（NV13）执行与进程隔离边界 | [`safety/agent-home.md`](safety/agent-home.md) |
| §4.3 | 本地音乐（NV14）隔离边界 | [`safety/agent-home.md`](safety/agent-home.md) |
| §4.4 | 家居控制（NV15）、凭据备份脱敏与声纹识别（NV16） | [`safety/agent-home.md`](safety/agent-home.md) |
| §4.5 | 主窗口特权命令、本地敏感 ACL 与固件 OTA（NV17） | [`safety/desktop.md`](safety/desktop.md) |
| §4.6 | 模拟联调轮次、测试时间窗与本机调试入口门禁（VA / VC） | [`safety/voice.md`](safety/voice.md) |
| §4.7 | 过程记录真值标注、问题回归集、本机测试录音与离线测评门禁（VD） | [`safety/voice.md`](safety/voice.md) |
| §4.8 | 激光 AI 自主测试隔离、L1 只读白名单与 L2 真机空跑强制门禁（LA / LB） | [`safety/laser.md`](safety/laser.md) |
| §4.9 | 受管本机声音克隆引擎（IndexTTS / GPT-SoVITS） | [`safety/voice.md`](safety/voice.md) |
| §4.10 | 全局提示与系统通知只做展示与导航（r89） | [`safety/desktop.md`](safety/desktop.md) |
| §4.11 | 创作画板 AI 生图与微调（联网生图 / 指令解析，r122） | [`safety/ai-providers.md`](safety/ai-providers.md) |
| §4.12 | 内置语音热替换与视觉来源门禁（n229 P1 / n232 / n233） | [`safety/voice.md`](safety/voice.md) |
| §4.13 | 三类视频源隐私与局域网 MJPEG 摄像头代理隔离门禁（r118 / r119 / r120） | [`safety/camera.md`](safety/camera.md) |
| §4.14 | 统一模型供应商账本安全边界（第 6B 批） | [`safety/ai-providers.md`](safety/ai-providers.md) |

## 5. 测试要求

测试隔离、`FakeGrbl` 字节级校验、SHA-256 重算、`0x18` 优先级和结果状态见 [`AGENTS.md`](../../AGENTS.md)。

## 6. 文档和提示词同步

- 改工具名、参数、注册开关、默认连接方式或确认规则时，同步 [`docs/integration/xiaozhi-prompts/latest.md`](../integration/xiaozhi-prompts/latest.md)，历史版本查 Git；控制台正文 ≤2000、知识库 ≤200 字符（由 `scripts/check-repo-hygiene.mjs` 自动核验）。
- 改路由、字段、错误码时同步 [Web API 契约](api-contracts.md)；改表结构时同步 [数据库结构](db-schema.md)；功能可见变化同步 [功能字典](feature-glossary.md)。

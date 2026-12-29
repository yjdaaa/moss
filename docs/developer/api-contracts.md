# Web API 接口契约（`/api/*` 与 `/v1/*` 路由、文件与静态服务）

本文为总索引与路由映射表，正文按 14 个业务分片拆至 `docs/developer/api-contracts/`，原有章节编号（`§1`–`§6`、`NV*`、`n*`）全部原样保留。路由表与字段以代码为准；修改前先读对应业务域分片与安全文档。

## 分域契约索引

| 分域文档 | 覆盖章节 | 主要内容 |
| --- | --- | --- |
| [`api-contracts/general.md`](api-contracts/general.md) | 总览、§1（§1.1–§1.6）、§2（§2.1–§2.2）、§4、§6 | 通用响应/字段/CORS 约定、GET 路由、`/preview` 与静态服务、怪异行为、黄金样本 |
| [`api-contracts/upload-and-text-task.md`](api-contracts/upload-and-text-task.md) | §2.4、§3、§3.1–§3.1a、§3.4–§3.5 | 数字孪生 `MTPB` 刀路包、图片/G-code 上传（Base64 与原始二进制）、文字任务预览与确认发送 |
| [`api-contracts/workflow-and-launch.md`](api-contracts/workflow-and-launch.md) | §3.6、§3.11b–§3.11d | `/api/workflow` 状态机、急停作废请求 `estop_pressed`、`X-Moss-Bench` 测试标签与 L2 空跑授权、启动编号 `launch_id` 与原子作废 |
| [`api-contracts/device-connection-and-actions.md`](api-contracts/device-connection-and-actions.md) | §3.3–§3.3b、§3.12–§3.13c | 连接握手/主动断开/在线巡检与后台守护、走边框、受控安全动作、两点对位、低功率点射、机器体检与名册 |
| [`api-contracts/materials.md`](api-contracts/materials.md) | §2.3、§3.7–§3.11（含 §3.9a–b、§3.10b–c） | `/v1/material-lab/bootstrap`、材料试刻/读卡/标定/管理、工时自校准、雕刻路线与文字起点开关、recent |
| [`api-contracts/draw.md`](api-contracts/draw.md) | §3.2、§3.2a、§3.2b | `/api/draw/preview`、`/api/draw/state`、画板本地微调与 AI 生图/改图/解析/取消 |
| [`api-contracts/ai-providers.md`](api-contracts/ai-providers.md) | §3.2c、§3.14 | 统一模型供应商账本（`/api/ai/providers*`、`/api/ai/slots/*`、`/api/ai/readiness`、目录）、Jev 状态/测试/反馈 |
| [`api-contracts/voice-capabilities.md`](api-contracts/voice-capabilities.md) | NV10–NV13 | 内置语音记忆、联网查询插件、8003 视觉看图与多源语音摄像头命令、本机 Agent（Claude Code / Codex） |
| [`api-contracts/voice-device-ota.md`](api-contracts/voice-device-ota.md) | NV17、n163、n61 | 小智 OTA 与彩屏预览路由、固件导入与逐台推送、常连待机语音通知、设备唤醒词/全屏画风与 USB 一键配网 |
| [`api-contracts/v1-auth-and-approvals.md`](api-contracts/v1-auth-and-approvals.md) | §5 | `/v1` 能力/事件/配对/桌面审批接口、鉴权规则、语音中心基础命令、本机声音克隆与本地模型下载管理 |
| [`api-contracts/voice-diagnostics.md`](api-contracts/voice-diagnostics.md) | §5.0、§5.1、§5.4–§5.5 | 语音事件与耗时诊断包、第三方 MCP（NV9）、过程记录录音试听与标注/回归集、对话记录长期保存与导出、整体测试真人录音语料 |
| [`api-contracts/voice-debug-api.md`](api-contracts/voice-debug-api.md) | §5.3 | 本机回环 AI 调试入口（`/debug/v1/*`）、手动关闭前持续有效的令牌与单次费用确认、测试时间窗与数字音频对照 |
| [`api-contracts/camera.md`](api-contracts/camera.md) | §3.16（交叉索引 NV12） | 局域网 MJPEG 摄像头代理配置、会话、停流与二进制视频流 |
| [`api-contracts/desktop-commands.md`](api-contracts/desktop-commands.md) | NV19、NV14、桌面 Tauri 命令清单、§3.15、§5.2 | 长期记忆、本地音乐、其他 `generate_handler!` 桌面命令、`/api/settings`、过程记录与应用内更新 |

## 路由总表

| 方法 | 路径 | 说明 | 详见 |
|---|---|---|---|
| GET | `/api/health` | 存活检查 | [general.md §2](api-contracts/general.md) |
| GET | `/api/system/info` | 端口、MCP 桥状态与遥测；非回环免鉴权，未鉴权时隐藏 MCP 接入点与遥测明细 | [general.md §2](api-contracts/general.md) |
| GET | `/api/system/lan-info` | 本机局域网地址、端口与局域网访问状态；仅回环 | [general.md §2](api-contracts/general.md) |
| POST | `/api/system/check-update` | 检查 GitHub 发布版更新；仅回环 | [desktop-commands.md §3.15](api-contracts/desktop-commands.md) |
| GET | `/api/jobs/stop-targets` | 激光任务进度浮层与待确认停机/手动关气泵提醒（纯只读；完整字段见 `general.md` §2） | [general.md §2](api-contracts/general.md) |
| POST | `/api/jobs/acknowledge-stop` | 操作者现场核实停稳/已关气泵后按 `job_id` 清除待确认记录与气泵提醒（完整约定见 `general.md` §2） | [general.md §2](api-contracts/general.md) |
| GET | `/api/ui/runtime-config` | 连接默认值与上传后缀 | [general.md §2](api-contracts/general.md) |
| GET | `/api/ui/serial-ports` | 系统串口列表 | [general.md §2](api-contracts/general.md) |
| POST | `/api/ui/discover-controllers` | 查找并只读识别局域网里的 GRBL / FluidNC（mDNS + 本网段 23 端口，逐台 `?` + `$I`；2026-11-09） | [general.md §2](api-contracts/general.md) |
| GET | `/api/ui/material-options` | 材料名与厚度 | [general.md §2](api-contracts/general.md) |
| GET | `/api/ui/material-recommendation` | 材料推荐参数 | [general.md §2](api-contracts/general.md) |
| GET | `/api/material-lab/export` | 材料库导出 | [general.md §2](api-contracts/general.md) |
| GET / POST | `/api/material-lab/recent` | 最近一条含完整参数的 workflow | [materials.md §3.11](api-contracts/materials.md) |
| GET | `/preview` | 受控文件服务 | [general.md §2.1](api-contracts/general.md) |
| GET | `/api/twin/bundle` | 数字孪生规范二进制刀路包（`MTPB` v1） | [upload-and-text-task.md §2.4](api-contracts/upload-and-text-task.md) |
| GET | `/`、`/draw`、`/draw/*`、`/material-lab`、`/twin`、`/voice`、`/camera`、`/ai`、`/ai/*`、`/device`、`/device/*`、`/settings`、`/settings/*`、`/assets/*`、`/vendor/*` | 嵌入的前端 | [general.md §2.2](api-contracts/general.md) |
| POST | `/api/upload` | 上传图片或 G-code（Base64 JSON） | [upload-and-text-task.md §3.1](api-contracts/upload-and-text-task.md) |
| POST | `/api/upload/raw` | 原始二进制上传图片或 G-code（免 Base64 膨胀） | [upload-and-text-task.md §3.1a](api-contracts/upload-and-text-task.md) |
| POST | `/api/draw/preview` | 画板预览 | [draw.md §3.2](api-contracts/draw.md) |
| GET / POST | `/api/draw/state` | 创作画板持久化状态（仅本机桌面 / 回环可读写；非本机返回 403，退回各自浏览器 `localStorage`） | [draw.md §3.2a](api-contracts/draw.md) |
| POST | `/api/draw/local-op` | 创作画板本地微调：去杂点、加粗 / 变细 / 补断线、外扩切割框、本地重调阈值（不联网、不需开启 AI，局域网可调） | [draw.md §3.2b](api-contracts/draw.md) |
| GET | `/api/draw/ai-settings` | 画板三项就绪度、编辑权限和账本版本 | [draw.md §3.2b](api-contracts/draw.md) |
| POST | `/api/draw/ai-generate` | 创作画板 AI 生图（默认关闭；同一时刻只处理一个，局域网可调） | [draw.md §3.2b](api-contracts/draw.md) |
| POST | `/api/draw/ai-parse-instruction` | 用已配文本模型解析一句话微调，只收文字和选区摘要，局域网可调 | [draw.md §3.2b](api-contracts/draw.md) |
| POST | `/api/draw/ai-edit` | 创作画板 AI 改图：选中位图 + 一句话（默认关闭；单并发且支持取消，局域网可调；RegistryRef 模式须带 `expected_target`） | [draw.md §3.2b](api-contracts/draw.md) |
| POST | `/api/draw/ai-cancel` | 取消当前调用方发起的在途画板 AI 任务（绑定 `caller + request_id + task_generation`，≤ 50 ms 响应，整条排除过程记录） | [draw.md §3.2b](api-contracts/draw.md) |
| GET / POST / PUT / DELETE | `/api/ai/providers*`、`/api/ai/slots/{slot}`、`/api/ai/readiness` | 统一模型供应商账本单项增删改、桌面查看完整密钥、测连、三级模型发现、槽位绑定、旧密钥清理（保留一版，仅桌面主窗口，整条排除过程记录）与最小就绪态摘要（`/api/ai/readiness` 对 CLI/局域网开放且不含地址/密钥/目录） | [ai-providers.md §3.2c](api-contracts/ai-providers.md) |
| GET | `/api/ai-providers/catalog` | 统一 AI 厂商、用途槽位与协议线型纯只读静态目录（仅桌面主窗口，整条排除过程记录，其他方法 405） | [ai-providers.md §3.2c](api-contracts/ai-providers.md) |
| POST | `/api/connection/check` | 连接设备（握手校验、设备能力读取与工作台长会话建立） | [device-connection-and-actions.md §3.3](api-contracts/device-connection-and-actions.md) |
| POST | `/api/connection/disconnect` | 主动断开当前设备连接并释放长会话（有在途或待确认停机任务时 409 拒绝） | [device-connection-and-actions.md §3.3a](api-contracts/device-connection-and-actions.md) |
| POST | `/api/connection/presence` | 轻量设备在线与实时状态巡检（复用已打开长会话发 `?`；无长会话时串口零打开查拔线、网络只读重连确认） | [device-connection-and-actions.md §3.3b](api-contracts/device-connection-and-actions.md) |
| POST | `/api/text-task/generate` | 文字任务预览 | [upload-and-text-task.md §3.4](api-contracts/upload-and-text-task.md) |
| POST | `/api/text-task/send` | 文字任务确认发送 | [upload-and-text-task.md §3.5](api-contracts/upload-and-text-task.md) |
| POST | `/api/workflow` | workflow 状态机 | [workflow-and-launch.md §3.6](api-contracts/workflow-and-launch.md) |
| POST | `/api/material-lab/preview` / `read-card` / `send` / `status` / `select-cell` / `manage` | 材料实验室 | [materials.md §3.7～3.10](api-contracts/materials.md) |
| GET / POST | `/api/text-origin` | 文字对刀起点全局设置（r48）：GET 读，POST `{origin:"center"\|"lower_left"}` 改；工作台与语音生成文字任务共用（局域网只读） | [materials.md §3.10c](api-contracts/materials.md) |
| GET / POST | `/api/engrave-route` | 雕刻路线全局开关（矢量 / 转图片，r45）：GET 读，POST `{route:"vector"\|"image"}` 改；工作台、画板与语音生成共用（局域网只读） | [materials.md §3.10c](api-contracts/materials.md) |
| GET / POST | `/api/time-calibration` | 工时自校准：GET 查看各台机器的校准系数与样本数；POST `{action:"reset", target?}` 清除（局域网只读，r40） | [materials.md §3.10b](api-contracts/materials.md) |
| POST | `/api/device/framing` | 走边框 | [device-connection-and-actions.md §3.12](api-contracts/device-connection-and-actions.md) |
| POST | `/api/safe-action` | 受控安全动作 | [device-connection-and-actions.md §3.13](api-contracts/device-connection-and-actions.md) |
| POST | `/api/registration/read-position`、`/api/registration/preview` | 两点对位：只读当前位置（状态查询）、按两对参考点生成旋转平移后的新预览 | [device-connection-and-actions.md §3.13a](api-contracts/device-connection-and-actions.md) |
| POST | `/api/device/pointer-fire` | 低功率点射（≤ S10、≤ 200 ms，`M3` 原地出光后关光），只给界面上的人用 | [device-connection-and-actions.md §3.13b](api-contracts/device-connection-and-actions.md) |
| POST / GET | `/api/device/link-check` | 机器体检 · 测通信速度（只发补长的 `G4` 停顿 0 秒，不运动、不出光）/ 读各台记下的结果与历史，只给界面上的人用 | [device-connection-and-actions.md §3.13c](api-contracts/device-connection-and-actions.md) |
| GET / POST | `/api/machines` | GET 只读列出已登记的雕刻机名册（含 `laser_class`、`materials` 机器实测材料参数表、地址列表、按连接方式保存的通信速度与工时校准）；POST 支持 `set_laser_class`、`set_material_params` 与 `clear_material_params`（仅工作台，局域网只读 `lan_read_only`） | [device-connection-and-actions.md §3.13c](api-contracts/device-connection-and-actions.md) |
| POST | `/api/settings` | 保存监听端口等设置 | [desktop-commands.md §3.15](api-contracts/desktop-commands.md) |
| POST | `/api/process-trace` | 完整过程记录的状态与清空（n105，仅桌面；局域网拒绝） | [desktop-commands.md §3.15](api-contracts/desktop-commands.md) |
| GET / POST | `/api/camera/mjpeg/settings`、`/api/camera/mjpeg/session`、`/api/camera/mjpeg/stop`、`/api/camera/mjpeg/stream` | 局域网 MJPEG 摄像头配置、一次性会话、停流与二进制视频代理流（r118 / r119；配置与开流仅桌面主窗口，已配对局域网仅在桌面主动分享时可 `GET /stream` 旁观） | [camera.md §3.16](api-contracts/camera.md) |
| GET | `/api/jev/status` | Jev 配置状态（Key 只给掩码） | [ai-providers.md §3.14](api-contracts/ai-providers.md) |
| POST | `/api/jev/test` | 测试 Jev 连接（旧 `/api/jev/reveal` 已于 2026-12-20 下线） | [ai-providers.md §3.14](api-contracts/ai-providers.md) |
| POST | `/api/feedback`（别名 `/api/jev/feedback`）、`/api/feedback/accept` | 加工反馈调参、采用建议参数 | [ai-providers.md §3.14](api-contracts/ai-providers.md) |
| GET | `/api/feedback/history` | 某 workflow 的反馈历史 | [ai-providers.md §3.14](api-contracts/ai-providers.md) |
| GET / POST | `/v1/approvals`、`/v1/approvals/{id}/approve`、`/v1/approvals/{id}/reject` | 桌面审批列表与批准 / 拒绝 | [v1-auth-and-approvals.md §5](api-contracts/v1-auth-and-approvals.md) |
| GET | `/v1/capabilities`、`/v1/events`、`/v1/material-lab/bootstrap` | 能力、事件、材料页首屏 | [v1-auth-and-approvals.md §5](api-contracts/v1-auth-and-approvals.md) |
| POST | `/v1/auth/challenge`、`/v1/auth/pair` | 局域网配对 | [v1-auth-and-approvals.md §5](api-contracts/v1-auth-and-approvals.md) |

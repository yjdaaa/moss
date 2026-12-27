# moss-voice-server 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`voice` 域，仅桌面端使用），禁止依赖 `laser-*`（`laser-runtime` 共享第 1 层除外），运行在专用 Tokio 运行时内与激光主链路隔离。

## 1. 职责与核心入口

- 服务主入口与设备接入：`src/lib.rs`、`src/ota.rs`（`/xiaozhi/ota/`）、`src/session.rs` / `src/session/`（WebSocket 会话）、`src/mqtt.rs` / `src/mqtt/`（常连 MQTT + UDP AES-CTR）、`src/link.rs`、`src/state.rs`
- 音频、对话与抢跑门禁：`src/audio/`（libopus + VAD + 播放泵）、`src/conversation.rs` / `src/conversation/`（`TurnGate`、`Turn::wait_release`、`ToolLatch`、`TurnFailoverLedger`）、`src/fast.rs`（本地停止快路径）、`src/barge.rs`
- 安全与扩展：`src/sim_guard.rs`（模拟轮次工具门禁）、`src/debug_api.rs`（语音专属调试路由）、`src/vision.rs`、`src/host_camera.rs`、`src/jev.rs`、`src/firmware.rs`、`src/wake_assets.rs`、`src/person_context.rs`、`src/speaker_enrollment.rs`、`src/context.rs`、`src/music/`、`src/home_tools.rs`、`src/plugins/`、`src/timer.rs`

## 2. 改前必读文档

- 安全总入口与语音安全规范：[`docs/developer/safety.md`](../../docs/developer/safety.md)、[`docs/developer/safety/voice.md`](../../docs/developer/safety/voice.md)（§4.1、§4.6、§4.7、§4.9、§4.12）
- 涉及摄像头看图 / 供应商切备 / Agent·家居·声纹 / 固件 OTA 时另读对应分片：[`camera.md`](../../docs/developer/safety/camera.md)、[`ai-providers.md`](../../docs/developer/safety/ai-providers.md)、[`agent-home.md`](../../docs/developer/safety/agent-home.md)、[`desktop.md`](../../docs/developer/safety/desktop.md)
- 协议与接口契约：[`docs/integration/moss-native-voice-spec.md`](../../docs/integration/moss-native-voice-spec.md)、[`voice-capabilities.md`](../../docs/developer/api-contracts/voice-capabilities.md)、[`voice-device-ota.md`](../../docs/developer/api-contracts/voice-device-ota.md)、[`v1-auth-and-approvals.md`](../../docs/developer/api-contracts/v1-auth-and-approvals.md)、[`voice-diagnostics.md`](../../docs/developer/api-contracts/voice-diagnostics.md)、[`voice-debug-api.md`](../../docs/developer/api-contracts/voice-debug-api.md)

## 3. 改后必跑验证

- 模块单测：`cargo test -p moss-voice-server`
- 涉及宿主对接或策略联动：`cargo test -p moss-voice-host`
- 迭代 / 收尾验证：`node scripts/verify.mjs --affected --fmt-write`；收尾跑 `node scripts/verify.mjs --finish`（默认按路径自动快更本机程序；不更新本机程序或仅做纯验证时加 `--no-update`）

## 4. 不可触碰的红线

- **抢跑闸门与停止快路径**：新增大模型触发、有副作用的执行路径必须排在 `TurnGate`（`Turn::wait_release`）与 `ToolLatch` 之后；整句停止快路径只认流式中间/最终识别整句命中固定停止词或思考中新语音命令词，绝不吞掉停止词，也不因语音许可中途撤销阻断已过入口的 `0x18` 急停。
- **模拟轮次与测试时间窗零放行**：`sim_guard` 位于工具执行入口、先于桌面审批，一律拦截激光运动/出光、家居、Agent、固件推送、音乐与计时器写操作；模拟轮次与时间窗严禁写入长期记忆、人物资料或声纹，有活动激光任务时模拟停止绝不发真 `0x18`。
- **隐私与视觉零静默回退**：严禁跨视觉来源静默回退或将含图轮次切往 `fallback_llm`；拍照失败只记封闭枚举与元数据，绝不落盘失败图或原文；声纹识别（`person_context::{PersonScope,match_embedding,calibrate}`）仅作候选身份提示，绝不授权加工、家居或任何设备动作。
- **设备隔离与协议硬约束**：已撤销设备禁止重连或借“移除”绕过撤销；无 token 宽限期严守四项条件且不下发拍照能力；下行 Opus 必须保留官方 `opus2`（`libopus`）后端。
- 内置语音新工具由 `ToolExecutor` 组合，名称不含 `__`（`device__` 保留给设备端硬件 MCP，其他 `<server>__<tool>` 分流到第三方 MCP）；密钥只存 `RuntimeDb::app_secrets`。
- Jev 工具与上下文筛选（`src/jev.rs`）：严禁按单工具平铺 `noul`（工具超过 20 个时尤其容易累积误报），内置与扩展工具统一收拢为既有 6 个业务域粗筛组（删除工具时按当轮实际启用工具动态提问，新增工具通过静态表 + 名称/描述自动归组兜底）；第三方外部 MCP 少量（`<= 6`）合并为单开关，较多（`> 6` 且跨多服务）时按 `<server>` 生成 Server 级开关；`state` 单条候选恒 `<= 600` 字符、仅带最近 2 轮极简文本上下文。

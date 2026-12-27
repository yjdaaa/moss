# laser-device 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`laser` 域），直接面向 FluidNC / GRBL 串口与 Telnet 硬件协议，出错会直接伤人或损坏设备。

## 1. 职责与核心入口

- 传输层与通道管理：`src/transport.rs`（`DeviceTransport`、`TcpGrbl`、`SerialGrbl`、`FakeGrbl`、`RealtimeCommand`、`canonicalize_target_key`）
- 握手、能力探测与状态查询：`src/probe.rs`（`probe_device`、`probe_opened_session_device`、`complete_deferred_handshake`）、`src/protocol.rs`（`$CD` YAML / `$$` / 状态报告解析与 `prepare_gcode_lines` 行校验）
- 发送执行、流控与断电/取消收尾：`src/connection.rs`、`src/connection/`（`DeviceConnection`、`JobWorker`、`CancellationToken`、`await_transport_post_reset_banner`、`rescale_gcode_line_s`）、`src/preflight.rs`（`authorize_send`）
- 强制空跑与脱机上传：`src/dry_run.rs`（`DryRunTransport`、`rewrite_gcode_line_for_dry_run`）、`src/upload.rs`（FluidNC SD 脱机上传与哈希校验）、`src/discovery.rs`、`src/diagnose.rs`

## 2. 改前必读文档

- 安全总入口与激光发送门禁：[`docs/developer/safety.md`](../../docs/developer/safety.md) 与 [`docs/developer/safety/laser.md`](../../docs/developer/safety/laser.md)（§3 步骤 4–10、固定规则、§4.8 空跑）
- 硬件协议与固件边界：[`docs/laser/fluidnc-setup.md`](../../docs/laser/fluidnc-setup.md)、[`docs/laser/grbl-esp32-network-commands.md`](../../docs/laser/grbl-esp32-network-commands.md)
- 相关接口契约：[`device-connection-and-actions.md`](../../docs/developer/api-contracts/device-connection-and-actions.md)、[`workflow-and-launch.md`](../../docs/developer/api-contracts/workflow-and-launch.md)

## 3. 改后必跑验证

- 模块单测：`cargo test -p laser-device`
- 联动单测（传输或协议改动涉及上层预检/发送时）：`cargo test -p laser-tools -p laser-api`
- 迭代 / 收尾验证：`node scripts/verify.mjs --affected --fmt-write`；收尾跑 `node scripts/verify.mjs --finish`（默认按路径自动快更本机程序；不更新本机程序或仅做纯验证时加 `--no-update`）

## 4. 不可触碰的红线

- **能力只信固件不猜测**：行程、`$32=1` 激光模式、`$30` 功率标尺、`$22` 回零、气泵 `coolant:` 引脚一律以现场读回为准，读不到按“未知”处理，绝不猜串口号、IP 或能力。
- **实时 `0x18` 绝不排队**：所有生产与模拟传输必须实现顺序写锁存 `send_latched_emergency_stop`；急停走裸句柄实时写出，绝不在 `0x18` 前插入顺序 `M9` 或等待背压队列；断连/复位横幅/取消路径报错一律记为结果未知，严禁自动重发。
- **行校验与空跑按固件口径**：`prepare_gcode_lines` 默认拒绝所有 `$` / `[` 系统指令、非 ASCII / 控制字符、未配对括号、`/` 与行内 `%`；`DryRunTransport` 锁存整条连接，所有 `S` 改 `S0`、`G0` 改 `G1`、速度按 200% 倍率折半钳制，且屏蔽 `G28`/`G30`/`G20`/`G93` 与外部宏。
- **脏信道不归还与串口不误复位**：握手或 `$CD`/`$I` 异常时信道标脏且绝不归还长连接槽；`SerialGrbl::open` 默认 `.dtr_on_open(false)`，绝不在后台新开未持有长会话的串口；所有单测必须使用 `FakeGrbl`，不得触碰真实硬件。

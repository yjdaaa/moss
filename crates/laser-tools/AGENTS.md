# laser-tools 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`laser` 域），承载 MCP 工具目录与不依赖宿主的连接检查、安全动作及桌面控制实现。

## 1. 职责与核心入口
- 工具清单与开发者开关：`src/lib.rs`（`ToolCatalog`、`developer_mode_enabled`、`resolve_connection_spec`）
- 无宿主工具执行：`src/lib.rs`（`execute_check_laser_connection`、`execute_laser_safe_action`、`TransportOpener`）

## 2. 改前必读
- 工具清单、安全动作与本地命令边界见 [`docs/developer/safety.md`](../../docs/developer/safety.md)（§1–§2、§6）、[`docs/developer/safety/laser.md`](../../docs/developer/safety/laser.md)（§3–§4）与 [`docs/developer/standards.md`](../../docs/developer/standards.md)。

## 3. 改后必跑
- `cargo test -p laser-tools -p laser-mcp` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **工具暴露与本地命令硬门禁**：`ToolCatalog` 须与 `tests/golden/mcp_tools.json` 保持同步；`command_execution_tool` 仅在 `MOSS_ENABLE_DEVELOPER_COMMANDS=true` 开放，`open_app_tool` 严守平台参数校验，绝不将 `pointer-fire` 或 `link-check` 放入工具目录。
- **不猜测连接与脏信道安全处理**：`resolve_connection_spec` 不猜串口/IP 且忽略 `<` 占位值；握手 `$22=0` 拒发回零，脏信道拒绝解锁与运动并对 `laser_off` 失败补发 `0x18`。
- **分层与测试隔离**：禁止依赖语音域、`moss-ai-protocol` 及正式依赖 `serde_json`；单测通过 `TransportOpener` 注入 `FakeGrbl`，不触碰真实硬件或外部进程。

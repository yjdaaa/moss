# laser-mcp 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`laser` 域），承载 JSON-RPC 2.0 MCP 服务、工具分发门禁与连接小智控制台的同步 WebSocket 桥。

## 1. 职责与核心入口
- 协议、清单与分发：`src/lib.rs`（`HostBackend`）、`src/rpc.rs`、`src/schema.rs`（`tools_list_with`）、`src/dispatch.rs`（`dispatch_tool_call_with`）
- 同步接入点桥与脱敏：`src/bridge.rs`（`run_bridge`、`redact_endpoint`、`MAX_EXTRA_ENDPOINTS`）

## 2. 改前必读
- 工具门禁与提示词同步见 [`docs/developer/safety.md`](../../docs/developer/safety.md)（§1、§6）、[`docs/developer/safety/laser.md`](../../docs/developer/safety/laser.md)（§3–§4）与 [`docs/developer/standards.md`](../../docs/developer/standards.md)。

## 3. 改后必跑
- `cargo test -p laser-mcp` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **分级拦截与停止不可关闭**：严格模式与 `always_deny_r4` 一律拒绝 R4 及未分级工具并写审计；`mcp_disabled_tools` 在列表与调用两处生效，但 `ALWAYS_ENABLED_TOOLS`（`laser_safe_action_tool`）永不可关，已删旧工具直返 `tool_removed`。
- **确认门、无宿主诚实报错与脱敏**：转发前校验 `confirmed=true`（按预览走边框锁死 `power=0`），无 `HostBackend` 时状态化工具明确报错不伪报成功；接入点 URL 与日志中的 token 必须脱敏。
- **分层与提示词同步**：禁止依赖语音域 crate；改工具名、参数或确认规则时同步 [`docs/integration/xiaozhi-prompts/latest.md`](../../docs/integration/xiaozhi-prompts/latest.md)。

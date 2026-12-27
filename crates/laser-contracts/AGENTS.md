# laser-contracts 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 0 层（边界纯数据模型），不依赖仓库内任何 crate。

## 1. 职责与核心入口
- 核心数据模型、调用方身份与遥测：`src/lib.rs`（`CallerContext`、`MaterialLibrary`、`WorkflowRecord`、`ToolCallResult`、`McpTelemetry`、`VoiceTelemetry`）
- 审批审计、风险分级与请求范围：`src/approval.rs`（`ApprovalRecord`、`AuditEntry`）、`src/risk.rs`（`tool_risk`、`ALWAYS_ENABLED_TOOLS`）、`src/request_scope.rs`、`src/geometry.rs`、`src/draw_ai.rs`

## 2. 改前必读
- 分层与类型边界见 [`docs/developer/architecture.md`](../../docs/developer/architecture.md)（§2），工具风险分级、审批与急停时刻范围见 [`docs/developer/safety/laser.md`](../../docs/developer/safety/laser.md)（§3 步骤 0/11、§4）。

## 3. 改后必跑
- `cargo test -p laser-contracts` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **第 0 层纯数据与强类型守卫**：禁止引入仓库内上层 crate、网络或 I/O；不得削弱 `tests/type_boundary.rs` 对下层算法/设备 crate 禁用 `serde_json` 的校验。
- **身份只由入口构造与工具必分级**：`CallerContext` 绝不从外部请求体反序列化；新增 MCP 工具必须在 `src/risk.rs` 登记风险等级，停止类工具必须留在 `ALWAYS_ENABLED_TOOLS` 不可关闭。

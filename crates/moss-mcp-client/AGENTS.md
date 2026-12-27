# moss-mcp-client 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 0 层（通用底层客户端，不依赖仓库内任何业务 crate），为 NV9 第三方 MCP 提供 stdio / Streamable HTTP 客户端与连接管理，由 `laser-host::external_mcp` 接入桌面配置与审批。

## 1. 职责与核心入口

- 错误与总导出：`src/lib.rs`（`ClientError`，显式区分 `OutcomeUnknown`、`OutcomeNotRecorded`、`ApprovalFailed`、`InsecureCredentials` 等）
- 配置与安全校验：`src/config.rs`（命名空间、工具别名长度与 64 工具预算、凭据安全传输校验）
- 客户端与连接管理器：`src/client.rs`（`rmcp` stdio / Streamable HTTP 传输、有界工具发现）、`src/manager.rs`（连接生命周期、审批器回调、进程树回收）

## 2. 改前必读文档

- 安全总入口与第三方 MCP 边界：[`docs/developer/safety.md`](../../docs/developer/safety.md)、[`docs/developer/safety/laser.md`](../../docs/developer/safety/laser.md)（§4 首条 NV9 第三方 MCP 边界）
- 专项设计规范：[`docs/integration/moss-external-mcp.md`](../../docs/integration/moss-external-mcp.md)
- 对应接口契约：[`docs/developer/api-contracts/voice-diagnostics.md`](../../docs/developer/api-contracts/voice-diagnostics.md)（§5.1 第三方 MCP）

## 3. 改后必跑验证

- 模块单测：`cargo test -p moss-mcp-client`
- 宿主装配联动：`cargo test -p laser-host`
- 迭代 / 收尾验证：`node scripts/verify.mjs --affected --fmt-write`；收尾跑 `node scripts/verify.mjs --finish`（默认按路径自动快更本机程序；不更新本机程序或仅做纯验证时加 `--no-update`）

## 4. 不可触碰的红线

- **默认拒绝 Ask，永不自动放行**：客户端默认审批器必须拒绝 Ask，不得因外部工具声明只读或上层放宽配置而跳过逐次审批；来源会话、凭据/配置/schema 与参数必须绑定单次审批。
- **超时与断线严禁重试 `tools/call`**：调用超时、断线、响应超限或审计未落盘均代表执行结果未知（`OutcomeUnknown` / `OutcomeNotRecorded`），严禁自动重放以免造成重复副作用。
- **传输与进程树硬隔离**：HTTP 传输必须禁用系统代理（`.no_proxy()`）并将 `localhost` 固定解析至 `127.0.0.1`，凭据只允许经 HTTPS 或本机回环发送；stdio 子进程在 Unix 使用独立进程组、Windows 使用 `CREATE_NO_WINDOW` + `JobObject` 随释放回收整棵进程树，且不宣称已提供机密文件沙箱。
- **严守第 0 层无业务依赖**：禁止在 `Cargo.toml` 中引入任何仓库内上层 crate，单测不访问外部网络或真实第三方服务。

# apps/moss-host 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本目录（包名 `moss-host`）位于第 5 层（命令行应用壳），任何 crate 不得依赖它。

## 1. 职责与核心入口
- 命令行入口与打包自检：`src/main.rs`（`serve` 子命令通过 `laser_host::HostApplication` 启动 HTTP 服务、模型目录同步与小智 MCP 桥；无参执行三项启动自检）

## 2. 改前必读
- 进程职责、严格模式与分层见 [`docs/developer/architecture.md`](../../docs/developer/architecture.md)（§1、§2、§4a、§7），启动、MCP 桥与退出急停门禁见 [`docs/developer/safety.md`](../../docs/developer/safety.md)（§1–§2）。

## 3. 改后必跑
- `cargo test -p moss-host` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **薄应用壳与分层边界**：任何 crate 不得依赖本包，不引入 Tauri 或 `moss-voice*` 桌面语音进程代码；只保留 `serve` 与无参自检，不在壳层另起业务路由或绕过 `HostApplication` 的退出急停协调器。
- **无桌面会话诚实拒绝**：独立 `moss-host serve` 不签发 `X-Moss-Desktop-Session`，严格模式下不得伪造桌面身份或代批桌面审批。

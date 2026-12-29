# moss-agent 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 3 层（跨域扩展），与 `laser-host`、`moss-home` 同层且互不依赖。

## 1. 职责与核心入口
- CLI 发现、目录边界与执行计划：`src/lib.rs`（`Provider`、`detect_cli`、`executable`、`workspace`、`parse_help`、`build_plan`、`CLI_ENV_KEYS`）
- 单次审批桥与受限进程运行器：`src/engine.rs`（`AgentCoordinator`、`AgentRunner`）、`src/windows_process.rs`、`src/unix_process.rs`

## 2. 改前必读
- 本机 Agent 开启条件、权限模式与进程隔离边界见 [`docs/developer/safety/agent-home.md`](../../docs/developer/safety/agent-home.md)（§4.2），桌面主窗口 ACL 见 [`docs/developer/safety/desktop.md`](../../docs/developer/safety/desktop.md)（§4.5）。

## 3. 改后必跑
- `cargo test -p moss-agent` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **默认关闭、仅严格模式且默认逐次桌面批准**：未启用或 `MOSS_FUSION_STRICT` 关闭时一律拒绝；每次运行须经桌面审批或按主窗口显式选择的模式放行（绑定 provider、规范化 CLI 与版本、工作目录、配置修订与任务），放行前绝不启动任务进程。
- **原生二进制、安全目录与环境变量白名单**：拒绝脚本（`.cmd`/`.sh`/`.js`/`#!`）、软链/重解析点及主目录/系统根/`moss` 等受保护目录，`parse_help` 核验全部安全参数，仅注入 `CLI_ENV_KEYS` 环境变量。
- **进程树硬回收且不虚报沙箱**：Windows 挂起创建入 `KILL_ON_JOB_CLOSE` Job Object，Unix 独立进程组结束/取消/超时整组 `SIGKILL` 回收；不得声称已隔离工作目录外文件读取或网络。

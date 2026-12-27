# laser-host 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 3 层（编排层），负责装配运行时、HTTP 服务、小智 MCP 桥、第三方 MCP 集成与进程安全退出；须兼容桌面端、`moss-host` 与 Android（非桌面目标屏蔽 `moss-mcp-client` / `moss-voice`）。

## 1. 职责与核心入口

- 宿主启动、停止与全局急停协调：`src/lib.rs`（`HostApplication`、`ShutdownCoordinator`、`register_shutdown_and_panic_abort`、小智 MCP 桥 `spawn_mcp_bridge`、语音工具列表 `voice_tools_list`、旧设置启动迁移 `auto_migrate_legacy_to_registry`）
- 第三方 MCP（NV9）桌面装配与审批审计：`src/external_mcp.rs`、`src/external_mcp/`（仅 `cfg(not(any(target_os = "android", target_os = "ios")))`）

## 2. 改前必读文档

- 安全总入口与激光/退出门禁：[`docs/developer/safety.md`](../../docs/developer/safety.md)（§1–§2 退出路径）、[`docs/developer/safety/laser.md`](../../docs/developer/safety/laser.md)（§4 NV9 第三方 MCP、语音调用工具与 `always_deny_r4`）
- 统一供应商账本启动迁移：[`docs/developer/safety/ai-providers.md`](../../docs/developer/safety/ai-providers.md)（§4.14）
- 第三方 MCP 契约与接口：[`docs/integration/moss-external-mcp.md`](../../docs/integration/moss-external-mcp.md)、[`docs/developer/api-contracts/voice-diagnostics.md`](../../docs/developer/api-contracts/voice-diagnostics.md)（§5.1）

## 3. 改后必跑验证

- 模块单测：`cargo test -p laser-host`
- 涉及第三方 MCP 联动：`cargo test -p moss-mcp-client -p laser-host`
- 迭代 / 收尾验证：`node scripts/verify.mjs --affected --fmt-write`；收尾跑 `node scripts/verify.mjs --finish`（默认按路径自动快更本机程序，不更新本机程序或仅做纯验证时加 `--no-update`；改跨平台 `cfg` 分支时留意末尾跨平台提示）

## 4. 不可触碰的红线

- **崩溃钩子与两轮停机顺序不可倒置**：Panic Hook 仅经裸句柄无阻塞写 `0x18`（跳过崩溃线程自持锁，避免死锁），完成后再无锁同步写崩溃日志，绝不颠倒；正常退出先释放空闲旁观连接（绝不向无本机任务的旁观连接发 `0x18`），再并行急停全部活动/待确认设备并回收 MCP 子进程。
- **语音调用永远拒绝 R4**：内置语音与严格模式接入点只暴露 8 个核心激光工具，`HostBackend::always_deny_r4` 不论严格模式开关一律拒绝 R4 与未分级工具并写审计。
- **第三方 MCP 默认 Ask 且不可绕过**：工具默认逐次审批，不因激光严格模式关闭或外部声明只读免批；改配置或撤销设备必须作废未消费审批，执行前审计写失败绝不放行。
- **测试不碰真实钥匙串与外部进程**：dev-dependencies 启用 `laser-runtime/test-memory-secret-store`，严禁在常规依赖引入测试 feature（由 `check-crate-layers.mjs` 强制拦截）。

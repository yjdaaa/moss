# moss-process 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 0 层（跨平台子进程生命周期与物理内存原语），不依赖仓库内任何 crate。

## 1. 职责与核心入口
- Windows Job Object 进程树托管：`src/lib.rs`（`JobHandle::for_child`、`terminate`、`terminate_and_wait`）
- 跨平台物理内存与本地模型容量评估：`src/sysmem.rs`（`system_memory`、`memory_fit`、`MemoryFit`）

## 2. 改前必读
- 分层与子进程托管说明见 [`docs/developer/architecture.md`](../../docs/developer/architecture.md)（§2、§4b），受管子进程生命周期边界见 [`docs/developer/safety/voice.md`](../../docs/developer/safety/voice.md)（§4.9）。

## 3. 改后必跑
- `cargo test -p moss-process` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **严守第 0 层无业务依赖**：禁止引入任何仓库内 crate 或异步运行时；改 Windows / Unix 平台分支须检查其余平台编译与返回值。
- **进程树回收与边界诚实**：Windows `JobHandle` 必须启用 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 并在 `terminate_and_wait` 等待进程内核对象退尽，且不得宣称 `spawn` 后置绑定能无死角覆盖启动器极短窗口派生的内层进程。

# laser-runtime 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 1 层（共享运行时，仅依赖第 0 层），为激光域与语音域共用。

## 1. 职责与核心入口
- 运行目录、设置与日志：`src/root.rs`（`RuntimeRoot`）、`src/settings_store.rs`（`settings.json` 唯一写入口）、`src/app_log.rs`、`src/process_trace.rs`、`src/redact.rs`
- SQLite 与供应商账本：`src/db/`（`RuntimeDb`）、`src/provider_registry/`、`src/home_secret.rs`、`src/store.rs`

## 2. 改前必读
- 账本与凭据边界见 [`docs/developer/safety/ai-providers.md`](../../docs/developer/safety/ai-providers.md)（§4.14），HA 凭据封存见 [`agent-home.md`](../../docs/developer/safety/agent-home.md)（§4.4），迁移与表结构见 [`standards.md`](../../docs/developer/standards.md) 与 [`db-schema.md`](../../docs/developer/db-schema.md)。

## 3. 改后必跑
- `cargo test -p laser-runtime` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **SQLite 与 `settings.json` 唯一入口**：其他 crate 禁直接依赖 `rusqlite`；设置写盘必须走 `settings_store` 进程锁原子替换，密钥只存 `app_secrets` 或系统封存信封，绝不进 `settings.json` 或日志。
- **账本锁序与实时范围核验**：严守 `registry_write_lock → RuntimeDb → settings_store` 锁序与 `BEGIN IMMEDIATE` 单事务；账本异常 fail-closed 阻断外发，发网前按最终 URL 重算核对 `CredentialBindingScope`。
- **测试特性与分层隔离**：`test-memory-secret-store`、`test-sql-access` 严禁在正式依赖启用；仅可依赖第 0 层 crate。
- 数据库迁移加在 `RuntimeDb::migrate`，事务内执行、可重跑，使用实际下一可用版本号。

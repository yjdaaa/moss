# moss-xiaozhi-display 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`voice` 域纯像素与资源包构造层），禁止依赖 `laser-*` 第 2 层业务 crate。

## 1. 职责与核心入口
- 彩屏渲染、动图与动态字模：`src/render.rs`、`src/goggle_bot.rs`、`src/glyph_font.rs`
- 全屏画风与唤醒词 `assets.bin` 纯构造：`src/screen_pack.rs`、`src/wake_pack.rs`（`parse_assets`、`ASSETS_MAX_BYTES`）

## 2. 改前必读
- 分层说明见 [`docs/developer/architecture.md`](../../docs/developer/architecture.md)（§2），资源包与唤醒词推送门禁见 [`docs/developer/safety/desktop.md`](../../docs/developer/safety/desktop.md)（§4.5）。

## 3. 改后必跑
- `cargo test -p moss-xiaozhi-display` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **纯数据构造、零网络零异步**：不连接设备、不写闪存、不引入 Tokio/网络依赖（资源包实际下发门禁由上层宿主控制）；`parse_assets` 严守 8 MB 上限、校验和与文件表边界。
- **分层与测试特性隔离**：禁止依赖 `laser-*` 业务域 crate，`test-fixtures` 特性严禁在正式依赖中启用（由 `scripts/check-crate-layers.mjs` 拦截）。

# laser-core 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`laser` 域纯算法层），只做纯内存几何、图像、刀路与材料安全计算。

## 1. 职责与核心入口
- 刀路生成、范围与估算：`src/engine.rs`（`TextTaskEngine`）、`src/gcode/`（刀路写出、固件同口径范围 `motion_extents`、工时与预览）、`src/registration.rs`
- 光栅、矢量、切割与材料安全：`src/raster.rs`、`src/vector_plan/`、`src/cut/`、`src/polygon.rs`、`src/material.rs`、`src/safety.rs`（`evaluate_material`）

## 2. 改前必读
- 分层与强类型边界见 [`docs/developer/architecture.md`](../../docs/developer/architecture.md)（§2），固件同口径范围计算与材料安全门禁见 [`docs/developer/safety/laser.md`](../../docs/developer/safety/laser.md)（§3 步骤 8、§4）。

## 3. 改后必跑
- `cargo test -p laser-core -p laser-contracts` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **纯算法与强类型边界**：不触碰硬件、网络、数据库或文件系统业务目录；禁止依赖语音域、`moss-ai-protocol` 及正式依赖 `serde_json` / `Value` 动态访问器（由 `crates/laser-contracts/tests/type_boundary.rs` 把关）。
- **固件同口径分词与材料门禁**：`motion_extents` 必须与固件读法一致，写进 G-code 注释的文字先剥离换行/控制字符防注入；不得放宽 `evaluate_material` 对 PVC 的阻断与不明塑料的澄清要求。

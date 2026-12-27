# moss-lan-camera 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 1 层，仓库内只依赖第 0 层的 `moss-local-camera`。

## 1. 职责与核心入口

- 地址校验与受限客户端见 `src/endpoint.rs`，分片解析和 JPEG 校验见 `src/multipart.rs`、`src/multipart/jpeg.rs`。
- 单活取流见 `src/stream.rs` 和 `src/stream/`，设置、密钥和 HTTP 权限由 `laser-api` 负责。

## 2. 改前必读文档

- [摄像头安全规范 §4.13](../../docs/developer/safety/camera.md)

## 3. 改后必跑验证

- `cargo test -p moss-lan-camera`、`cargo test -p laser-api camera`、`node scripts/check-crate-layers.mjs`

## 4. 不可触碰的红线

- 网络、凭据、资源上限和测试隔离均遵循[摄像头安全规范](../../docs/developer/safety/camera.md)。

# moss-xiaozhi-proto 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 0 层（小智设备纯协议层），不依赖仓库内任何 crate。

## 1. 职责与核心入口
- 消息、音频帧与设备令牌：`src/message.rs`（`ClientMessage`、`ServerMessage`）、`src/frame.rs`（v1/v2/v3 音频帧）、`src/token.rs`（`TokenSigner`）
- OTA 报文与 ESP-IDF NVS v2 编解码：`src/ota.rs`（`OtaInfo`、`OtaReply`、`is_newer_version`）、`src/nvs.rs`（`NvsStore`、`apply_xiaozhi_nvs_patch`）

## 2. 改前必读
- 协议分层见 [`docs/developer/architecture.md`](../../docs/developer/architecture.md)（§2、§4c）与 [`docs/integration/moss-native-voice-spec.md`](../../docs/integration/moss-native-voice-spec.md)，OTA 版本与下发边界见 [`docs/developer/safety/desktop.md`](../../docs/developer/safety/desktop.md)（§4.5）。

## 3. 改后必跑
- `cargo test -p moss-xiaozhi-proto` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **只有第 0 层纯协议与无副作用约束**：禁止引入任何仓库内 crate、网络、文件系统或异步运行时代码；所有帧头、分区表与 NVS 解析对损坏或越界输入必须返回错误而非 panic。

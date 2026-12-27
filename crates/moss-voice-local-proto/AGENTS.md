# moss-voice-local-proto 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 0 层（MOSS 本体与 `apps/moss-voice-local` 共用的 MIT 纯帧协议），不依赖仓库内任何 crate。

## 1. 职责与核心入口
- 协议版本、帧读写与请求/响应类型：`src/lib.rs`（`PROTOCOL_VERSION`、`Request` / `Op`、`Response` / `Reply`、`read_frame` / `write_frame`）
- 声纹模型固定常量与向量校验：`src/lib.rs`（`SPEAKER_MODEL_SHA256`、`valid_speaker_pcm`、`embedding_to_bytes`）

## 2. 改前必读
- 进程间协议与分层见 [`docs/developer/architecture.md`](../../docs/developer/architecture.md)（§2、§4c），声纹边界见 [`docs/developer/safety/agent-home.md`](../../docs/developer/safety/agent-home.md)（§4.4）。

## 3. 改后必跑
- `cargo test -p moss-voice-local-proto`、`cargo test --manifest-path apps/moss-voice-local/Cargo.toml` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **MIT 纯数据协议、严禁混入 GPL 实现**：保持 MIT 许可、零仓库内依赖且不含进程/线程/网络代码，严禁把 `apps/moss-voice-local` 的 GPL 实现搬入本 crate。
- **版本锁步与有界帧校验**：不兼容变更必须递增 `PROTOCOL_VERSION` 并双端同步；严守 `MAX_HEADER` / `MAX_PAYLOAD` 上限、固定 CampPlus SHA-256 与非零有限 192 维声纹向量校验。

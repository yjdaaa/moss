# apps/moss-voice-local 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本目录（包名 `moss-voice-local`）位于第 5 层（应用壳），是以 `GPL-3.0-or-later` 独立构建的 Cargo 工作区，根工作区命令不覆盖它。

## 1. 职责与核心入口
- 标准输入输出帧循环与多线程推理：`src/main.rs`（基于 `sherpa-onnx` 的 VAD 判停、KWS 命令词、流式/离线 ASR、TTS 合成与 CampPlus 声纹提取，stdin 关闭即退出）
- 韵律与中文前端：`src/kokoro_prosody.rs`、`src/vits_zh.rs`

## 2. 改前必读
- 帧协议与架构见 [`docs/developer/architecture.md`](../../docs/developer/architecture.md)（§2、§4c），sidecar 许可审计与分发门禁见 [`docs/developer/safety/desktop.md`](../../docs/developer/safety/desktop.md)（§4.5）与 [`docs/developer/voice-helper-license-audit.md`](../../docs/developer/voice-helper-license-audit.md)。

## 3. 改后必跑
- `cargo test --manifest-path apps/moss-voice-local/Cargo.toml`（或在 `apps/moss-voice-local` 下跑 `cargo test`）与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **GPL-3.0 许可证硬隔离**：因静态链接含 `espeak-ng` 的 `sherpa-onnx`，本目录代码严禁搬入或复制到 MIT 主仓；主仓仅经 MIT 的 `crates/moss-voice-local-proto` 标准输入输出通信，任何主仓 crate 不得依赖本包。
- **许可审计未闭环前禁对外分发**：原生静态依赖与对应源码审计闭环前，禁止在对外发布安装包中默认夹带本 sidecar（由 `scripts/voice-helper/check-sidecar-license-gate.mjs` 把关）。
- **纯本地无网络辅助进程**：不监听端口、不联网、不读写 MOSS 数据库与密钥；stdin 关闭或 stdout 写入失败时立即退出。

# moss-voice 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`voice` 域，零 Tauri 依赖，仅桌面端使用），禁止依赖 `laser-*` 第 2 层业务 crate。

## 1. 职责与核心入口
- 语音中心编排、设置与脱敏：`src/center.rs`（`VoiceCenter`、`HostHooks`）、`src/settings.rs`、`src/builtin.rs`、`src/models.rs`、`src/redact.rs`
- 本地模型与受管子进程：`src/local_models.rs`、`src/managed_clone.rs`、`src/managed_gpt_sovits.rs`、`src/speech_cpp.rs`、`src/audio_cpp.rs`、`src/onejev.rs`、`src/local_vision.rs`、`src/colab.rs`

## 2. 改前必读
- 受管声音克隆与离线权重校验见 [`docs/developer/safety/voice.md`](../../docs/developer/safety/voice.md)（§4.9），凭据脱敏与家居配置导出见 [`docs/developer/safety/agent-home.md`](../../docs/developer/safety/agent-home.md)（§4.4）。

## 3. 改后必跑
- `cargo test -p moss-voice` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **受管克隆回环窄接口与离线运行**：`managed_clone` / `managed_gpt_sovits` 只绑 `127.0.0.1` + 一次性 Bearer 令牌暴露 `POST /tts`（拒 `Origin` 头与目录外参考音频），准备期逐文件验 SHA-256，运行期强制离线并纳入 `JobHandle` / 进程组托管。
- **凭据脱敏与导出白名单**：日志与 URL 经 `redact_line` / `redact_url` 脱敏；家居配置仅允许导出白名单 `moss-home-profile-v1`，不含许可、启用标志或原始密文。
- **分层与平台隔离**：禁止依赖 Tauri 或 `laser-*` 业务域 crate，不进入 `laser-api`、`moss-host` 或 Android。

# moss-voice-providers 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 2 层（`voice` 域，仅桌面端使用），禁止依赖 `laser-*` 第 2 层业务 crate。

## 1. 职责与核心入口
- 统一接口、脱敏错误与音频/文本基础：`src/lib.rs`（`Asr`、`StreamingAsr`、`Llm`、`Tts`、`ProviderError`）、`src/text.rs`、`src/wav.rs`、`src/resample.rs`
- 云端与本地提供方：`src/openai.rs`、`src/vision.rs`、`src/dashscope.rs`、`src/doubao.rs`、`src/edge.rs`、`src/deepgram.rs`、`src/assemblyai.rs`、`src/fish.rs`、`src/elevenlabs.rs`、`src/gpt_sovits.rs`、`src/local.rs`、`src/speech_cpp.rs`、`src/audio_cpp.rs`

## 2. 改前必读
- 语音协议源站、单一鉴权头、切备与视觉探针细则见 [`docs/developer/safety/ai-providers.md`](../../docs/developer/safety/ai-providers.md)（§4.14）与 [`docs/developer/safety/voice.md`](../../docs/developer/safety/voice.md)（§4.6、§4.9、§4.12）。

## 3. 改后必跑
- `cargo test -p moss-voice-providers`、`node scripts/check-protocol-catalog.mjs` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **错误与诊断彻底脱敏**：`ProviderError`、`VisionFailure` 及回显细节必须经 `scrub_diagnostic_text` / `safe_hint` 清洗或用封闭枚举，绝不暴露 API Key、带参 URL 或上游敏感正文。
- **单一鉴权头与付费防误发**：严守各协议官方源站与单头鉴权（如 `doubao::auth_headers` 二选一、拒收百炼 `sk-sp-` 套餐键）；确定性 4xx 绝不切备，原生联网搜索须经 `TurnGate` 放行。
- **音频下载 SSRF 与域隔离**：回退音频下载必须走 `validate_media_download_url` + DNS 公网/同源回环校验并禁重定向；禁止依赖 `laser-*` 业务域 crate。

# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 接入 Deepgram 语音识别与 Fish Audio 语音合成，修复合成失败无提示与启动重复合成（n246）

- **现象**：Deepgram、Fish Audio 的密钥填进 MOSS 后测模型一律 404，两家用的不是 OpenAI 格式。合成整轮失败时小智不出声也没有提示。每次启动都用云端重新合成约 28 句固定话术，白耗额度。
- **根因与修复**：① 新增 `deepgram`（仅识别，边说边传）与 `fish_audio`（仅合成，边生成边播）两个协议，只准连官方源站，不自动发付费探测；Fish 会把未知模型名按付费 `s3-pro` 扣费，模型名走白名单，保存与发送前都拦。② 整轮没合成出声音时，屏幕写明原因并保留回答原文，提示语有缓存时先念出来，不额外请求合成。③ 云端合成的固定话术存 `<runtime_root>/cache/voice-phrases/`，换厂商、模型、音色或语速自动重合成；不存对话内容。激光发送、急停与审批门禁未改。
- **验证**：`verify.mjs --finish` 全绿（266.1s：nextest 2,642/2,642、前端单测 824/824、浏览器 27/27、E2E 41/41、快更，签后 `moss-desktop` SHA-256 `9098bb27…`）。真实 Deepgram + Fish Audio 整轮（模拟设备、大模型替身）`live_deepgram_fish_full_turn` 通过，说完约 2 秒出声，失效密钥显示「合成密钥无效」。真机小智与真实大模型未测（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/{deepgram,fish}.rs`、`crates/moss-ai-protocol/src/{catalog,registry,url}.rs`、`crates/moss-voice-server/src/{conversation/speech_store,session/turn}.rs`、`crates/moss-voice-host/src/builtin/{registry_bridge,slot_probe}.rs`、`frontend/src/{aiCatalog,aiProviders}.js`、n246。

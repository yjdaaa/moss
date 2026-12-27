# moss-voice-host 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 4 层（宿主总装配，零 Tauri / UI 依赖），聚合 `laser-host`、`moss-voice*`、`moss-home`、`moss-agent`、`moss-local-camera` 与 `moss-usb-provision`，供 `apps/desktop/src-tauri` 直接调用，不进入 `moss-host` 或 Android。

## 1. 职责与核心入口

- 总装配与异步桥：`src/lib.rs`（`BuiltinVoice`、`BuiltinState`、`block_on`）、`src/builtin.rs`、`src/builtin/lifecycle.rs`、`src/builtin/status.rs`、`src/builtin/registry_bridge.rs`
- 本机 AI 调试入口与配额门禁：`src/builtin/debug_inject.rs`（`DebugApiGate`）、`src/builtin/ai_test.rs`、`src/builtin/ai_test_senses.rs`、`src/builtin/ai_test_asr.rs`、`src/builtin/tts_bench.rs`、`src/builtin/chain_test.rs`
- 语音扩展、隐私与硬件编排：`src/context.rs`（NV19 长期记忆）、`src/builtin/managed_clone.rs`、`src/builtin/camera_host.rs`、`src/builtin/vision.rs`、`src/builtin/home.rs`、`src/builtin/speaker.rs`、`src/builtin/music.rs`、`src/builtin/firmware.rs`、`src/builtin/wakeword.rs`、`src/builtin/usb_provision.rs`、`src/builtin/asr_corpus.rs`、`src/builtin/bench_recordings.rs`、`src/builtin/chat_log.rs`

## 2. 改前必读文档

- 安全总入口与语音/调试/克隆规范：[`docs/developer/safety.md`](../../docs/developer/safety.md)、[`docs/developer/safety/voice.md`](../../docs/developer/safety/voice.md)（§4.1、§4.6、§4.7、§4.9、§4.12）
- 涉及 Agent / 音乐 / 家居 / 声纹、摄像头主机抓拍、供应商账本热换或桌面 ACL 时另读对应分片：[`agent-home.md`](../../docs/developer/safety/agent-home.md)、[`camera.md`](../../docs/developer/safety/camera.md)、[`ai-providers.md`](../../docs/developer/safety/ai-providers.md)、[`desktop.md`](../../docs/developer/safety/desktop.md)
- 接口与命令契约：[`voice-capabilities.md`](../../docs/developer/api-contracts/voice-capabilities.md)、[`voice-device-ota.md`](../../docs/developer/api-contracts/voice-device-ota.md)、[`v1-auth-and-approvals.md`](../../docs/developer/api-contracts/v1-auth-and-approvals.md)、[`voice-diagnostics.md`](../../docs/developer/api-contracts/voice-diagnostics.md)、[`voice-debug-api.md`](../../docs/developer/api-contracts/voice-debug-api.md)、[`desktop-commands.md`](../../docs/developer/api-contracts/desktop-commands.md)

## 3. 改后必跑验证

- 模块单测：`cargo test -p moss-voice-host`
- 涉及语音服务端或桌面命令对接：`cargo test -p moss-voice-server -p moss-desktop`
- 迭代 / 收尾验证：`node scripts/verify.mjs --affected --fmt-write`；收尾跑 `node scripts/verify.mjs --finish`（默认按路径自动快更本机程序；不更新本机程序或仅做纯验证时加 `--no-update`）

## 4. 不可触碰的红线

- **调试入口与 100 次持久化配额 fail-closed**：调试服务严格绑定 `127.0.0.1`、始终纳入自环 SSRF 保护集合且拒绝跨源 `Origin`；配额文件异常/缺失/符号链接按已用完 429 拒发，慢上传与外发前必须二次核验 `DebugAuthGrant` 代次，禁用底层自动重试防超扣费；激光活动或对话中一律 409 拒发；严禁借 `dispatch_json(..., Desktop)` 绕过单槽窄入口。
- **异步桥禁止重入语音运行时线程**：`block_on` 严禁在 `moss-voice-server` 工作线程（`VOICE_SERVER_RUNTIME_THREAD_NAME`）内调用，防止线程池死锁。
- **主机摄像头、录音与记忆隔离**：`camera_host` 绝不在调试路径调 `request_permission()`，USB/LAN 照片全程纯内存零落盘、不进 `ProcessTrace` 附件；受管克隆只暴露回环 + 一次性令牌 `POST /tts`；正式记忆库检查只用只读打开，严禁修改正式库或泄漏密钥与本机路径。
- **停机与热替换次序**：`shutdown()` 开头先关闭内存调试门禁并广播取消、等待后台克隆加载线程退尽再清理槽位；供应商停用或删键后锁外经 `RegistrySyncNotifier` 立即吊销运行中凭据。

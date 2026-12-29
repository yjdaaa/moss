# 语音中心敏感 ACL 与主窗口来源校验

独立打包安全窗口（`voice-private`）已于 2026-11-07（n67）取消。当前所有敏感语音命令统一由桌面主窗口加精确回环来源校验保护；总览门禁见 [`docs/developer/safety/desktop.md`](../developer/safety/desktop.md) §4.5。

## 现行规则（2026-11-07 n67 起）

- **单一专用 Capability，严禁进入通配清单**：私人记忆、联网信息服务凭据（`voice_plugins_*`）、声纹（`voice_speaker_manage`）、家居（`voice_home_*`）、长期记忆与资料库（`voice_context_manage`、`voice_context_pick_folder`）、固件（`voice_firmware_{status,import,manage}`）、唤醒词（`voice_wakeword_{status,import_base,manage}`）、小智 USB 一键配网（`voice_usb_provision`）、过程记录录音试听与真值标注/对话记录管理（`voice_asr_corpus_manage`）、对话记录导出（`voice_chat_log_export`）及整体测试真人录音管理（`voice_bench_recordings_manage`）仅在 `apps/desktop/src-tauri/capabilities/voice-private-main.json`（`windows:["main"]` + `remote.urls:["http://127.0.0.1:*"]`，无 `webviews`）中授权，**绝不能放入含 `windows:["*"]` 的 `default.json`**。
- **Rust 入口强制校验主窗口精确来源**：主窗口启动后导航至本机回环后端 `http://127.0.0.1:<实际端口>/`，仅靠静态 `remote:["http://127.0.0.1:*"]` 无法阻挡本机其他端口网页。因此所有敏感 Tauri 命令处理函数首行必须调用 `require_private_settings_window(&window)?`，仅接受经 `window_is_trusted_main(window)` 确认的本进程后端来源上的 `main` 主窗口；来源不符直接返回固定 `voice_acl_denied`（不读数据库），移动端返回 `voice_desktop_only`。
- **数据回传与原生文件框边界**：
  - 声纹特征向量在所有返回值中均不序列化；联网插件与 Home Assistant 状态接口只返回密钥/令牌是否已设置及修订号，**绝不回显明文**。
  - 知识库资料文件夹、固件镜像、唤醒词底包、家居历史备份审计文件及对话记录导出位置**只能经后端弹出的原生系统文件框选择或保存**，命令不接受前端传入本机路径，也不把完整路径回传前端。
  - 记忆、联网插件、声纹、家居控制、过程记录测试与调试能力保持各自**默认关闭**的业务门禁；固件与唤醒词资源包推送保持默认不推、逐台确认；家居控制默认逐次批准，只有可信主窗口能按设备明确允许直接执行。

## 权限扩大记录（均已获用户明确同意）

### 2026-10-18 n26 主窗口就地展开（权限扩大，已获用户明确同意）

- **用户决定与范围**：2026-10-18 用户决定将“隐私与家居”下的记忆、信息服务、声纹、家居（含“长期记忆、资料与恢复摘要”与“家居审批”）改为在主窗口小智页面点击后就地展开，未展开时不发任何敏感命令（当时固件与唤醒词仍保留独立打包窗口）。
- **变更与风险边界**：新增 `capabilities/voice-private-main.json` 与原生校验函数 `require_private_settings_window`，允许经 `window_is_trusted_main` 确认的主窗口读写私人记忆、插件凭据状态、声纹、家居地址/令牌及长期记忆与资料索引；主窗口页面若发生 XSS 也将覆盖这些数据（用户知情同意后的取舍）。家居逐次桌面审批、声纹标定门槛及各项默认关闭的业务门禁不变。

### 2026-11-07 n67 取消独立安全窗口（权限扩大，已获用户明确同意）

- **用户决定与范围**：2026-11-07 用户决定（“为什么唤醒词和 ota 升级要单独弹窗，不能在主界面吗”；确认风险后“你就把独立窗口取消然后放到语音中心吧”）取消独立安全窗口，将固件升级与唤醒词卡片一并迁回主窗口小智页面就地展示。
- **变更与风险边界**：删除独立打包页 `voice-private.html` / `voicePrivate.jsx`、命令 `open_voice_private`、`is_voice_private_asset` / `require_voice_private_asset` 及旧 `voice-{memory,plugins,home,context}.json` 四个独立窗口 capability；固件与唤醒词命令（及后续新增的 USB 配网、过程记录真值标注/导出与真人测试录音命令）统一并入 `voice-private-main.json`，`require_private_settings_window` 收口为只认 `window_is_trusted_main`。代价是主窗口页面若被注入脚本，也能读取上述设置并发起固件或唤醒词推送请求（导入仍只走原生文件框，推送前仍须用户逐台点击确认框）。

## 验证方法

- **Rust `moss-desktop` 权限单测**（`apps/desktop/src-tauri/src/lib.rs` 测试，`cargo test -p moss-desktop`）：静态核验全部敏感命令（含 `voice_usb_provision`、`voice_asr_corpus_manage`、`voice_chat_log_export`、`voice_bench_recordings_manage` 与 `voice_context.rs` 两条命令）处理函数开头均调用 `require_private_settings_window(&window)?`，该函数只认 `crate::window_is_trusted_main(window)`，源码不再存在 `is_voice_private_asset`；macOS `Info.plist` 声明 `NSMicrophoneUsageDescription`。
- **前端 ACL 守护单测**（`node --test frontend/tests/voicePrivacyAcl.test.mjs`）：核验 `voice-private.html` / `voicePrivate.jsx`、`open_voice_private` 与四个旧独立窗口 capability 已删除；`voice-private-main.json` 限定 `windows:["main"]`、`remote.urls:["http://127.0.0.1:*"]`、无 `webviews`，权限列表与敏感命令一一对应且 `default.json` 不含其中任何一项；主窗口 `window.navigate(parsed)` 保留，私密卡片仅挂载于主窗口小智页面。
- **待实机核验**：安装版 Windows WebView2 真实窗口授权链手工点击核验未做（2026-11-15 用户决定实机验收不再排期；普通安装包亦不含尚未完成原生依赖许可闭环的 NV18 语音 sidecar，见 [`voice-helper-license-audit.md`](../developer/voice-helper-license-audit.md)）。

关联（当前）：`apps/desktop/src-tauri/{build.rs,src/lib.rs,src/voice_builtin.rs,src/voice_context.rs,capabilities/{default,voice-private-main}.json}`，`frontend/{src/shared/voice/voiceApi.js,src/features/voice/VoiceBuiltinCard.jsx,src/pages/VoicePage.jsx,tests/voicePrivacyAcl.test.mjs}`。

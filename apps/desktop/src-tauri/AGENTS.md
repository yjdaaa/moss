# apps/desktop/src-tauri 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../../AGENTS.md)。本 crate（包名 `moss-desktop`）位于第 5 层（应用壳），承载 Tauri 2 主窗口、系统托盘、特权 IPC 命令与 capabilities 权限白名单，面向 Windows / macOS / Android 跨平台交付。

## 1. 职责与核心入口

- 应用入口、窗口来源固定与退出收尾：`src/lib.rs`（`is_trusted_main`、`require_main_window`、`require_private_settings_window`、`require_window_lifecycle_access`、`generate_handler!`、`RunEvent::Exit`）、`src/main.rs`
- 语音与桌面能力胶水：`src/voice.rs`、`src/voice_builtin.rs`、`src/voice_context.rs`、`src/voice_mcp.rs`、`src/export.rs`、`src/app_update.rs`、`src/notify.rs`（唯一通知入口 `desktop_notify`）、`src/client_log.rs`、`src/process_trace.rs`
- Tauri 权限清单：`capabilities/default.json`、`capabilities/desktop-notify.json`、`capabilities/voice-{agent,mcp,music,vision,private-main}.json`、`tauri.conf.json`、`Info.plist`

## 2. 改前必读文档

- 安全总入口与桌面 ACL / 通知 / OTA：[`docs/developer/safety.md`](../../../docs/developer/safety.md)、[`docs/developer/safety/desktop.md`](../../../docs/developer/safety/desktop.md)（§4.5、§4.10）
- 涉及摄像头 / 声纹 / Agent·音乐·家居命令另读：[`camera.md`](../../../docs/developer/safety/camera.md)、[`agent-home.md`](../../../docs/developer/safety/agent-home.md)、[`voice.md`](../../../docs/developer/safety/voice.md)
- 专项规范与契约：[`docs/integration/voice-private-acl.md`](../../../docs/integration/voice-private-acl.md)、[`docs/developer/standards.md`](../../../docs/developer/standards.md)（增删改 Tauri 命令前必读）、[`docs/developer/api-contracts/desktop-commands.md`](../../../docs/developer/api-contracts/desktop-commands.md)

## 3. 改后必跑验证

- 桌面壳单测（含 ACL 与通知权限断言）：`cargo test -p moss-desktop`
- 前端对应 ACL 断言：`node --test frontend/tests/voicePrivacyAcl.test.mjs`
- 迭代 / 收尾验证：`node scripts/verify.mjs --affected --fmt-write`；收尾跑 `node scripts/verify.mjs --finish`（默认按路径自动快更本机程序；不更新本机程序或仅做纯验证时加 `--no-update`）

## 4. 不可触碰的红线

- **精确来源固定**：capability 的 `remote: ["http://127.0.0.1:*"]` 挡不住其他本机端口页面；所有特权命令入口必须校验 `require_main_window` / `require_private_settings_window` / `require_window_lifecycle_access`，严禁把敏感命令放进 `default.json`（`windows: ["*"]`），新增命令须同步更新 `lib.rs` 静态检查清单与 `voicePrivacyAcl.test.mjs`。
- **只开放自有展示通知命令**：绝不向前端授权 `tauri-plugin-notification` 的 `notification:*` 命令；`desktop_notify` 入参保持封闭枚举并由 Rust 生成固定文案。
- **隐藏与退出先切设备与摄像头流**：关闭窗口、托盘退出与 macOS `Cmd+Q` 走同一急停与停服链路；`hide_main_window` 须先在 Rust 侧切断 MJPEG 摄像头流并派发 `moss:window-hidden` 再隐藏，发事件失败保持窗口可见。
- **跨平台条件编译与包体红线**：Android 不编译 `moss-voice*` 与托盘/对话/更新插件，改一端 `cfg` 须检查另一端；禁止在发布包夹带未完成许可审计的语音 sidecar。
- 新增 Tauri 命令：在 `build.rs` 的 `AppManifest::commands` 登记，并加入对应 capability（通用命令在 `default.json`，主窗口专属特权命令在 `voice-*.json` 并固定精确后端来源；系统通知命令 `desktop_notify` 在 `desktop-notify.json`，只授权这一条，不授权插件自带命令）。漏登记会在运行时被 ACL 拒绝，曾导致启动失败和黑屏。
- 会创建窗口的 Tauri 命令必须写成 `async fn`：Windows 上在同步命令里建窗口会让主线程死锁（新窗口白屏、程序无响应），`moss-desktop` 的 `window_creating_commands_are_async` 会检查。
- 桌面热重载（`scripts/dev-desktop.ps1`）：仅 debug 构建读取 `MOSS_DEV_UI_ORIGIN`（固定白名单 `http://127.0.0.1:5177` / `5173`）让主窗口连接 Vite 热更新；release 构建恒忽略该变量。

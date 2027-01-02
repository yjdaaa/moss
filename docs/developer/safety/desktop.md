# 桌面主窗口特权、敏感 ACL、固件 OTA 与系统通知安全规范

> 所属总入口：[`safety.md`](../safety.md)（本文件保留原 `§4.5`、`§4.10` 编号）。

### 4.5 主窗口特权命令、本地敏感 ACL 与固件 OTA（NV17）

- **主窗口精确来源固定与敏感 ACL**：
  - 主窗口导航到本机 `http://127.0.0.1:<端口>/`，capability 中仅静态配置 `remote:["http://127.0.0.1:*"]` 挡不住其他本机端口页面。因此三类特权命令均须在 Rust 入口校验精确来源：
  - ① `get_desktop_session`、常规语音启停/配置与导出命令由 `default.json` 授权并在函数内校验 `require_main_window` 或 `require_trusted_app_window`，主窗口生命周期与低权限运行日志命令（`minimize_to_tray` / `exit_application` / `report_frontend_error` / `open_app_log_dir`）经 `require_window_lifecycle_access` 只认 `main` 窗口的本进程回环后端来源或本地打包来源（`tauri.localhost` / `tauri://localhost`，同时 `on_page_load` 用 `location.replace` 覆盖回退的打包历史槽位，防止冷启动竞态或浏览器后退锁死关闭弹窗；其中 `report_frontend_error` 只写入限流脱敏的日志行、`open_app_log_dir` 只打开固定 `logs/app` 目录且不返回绝对路径，因此允许后端启动失败时的本地打包页调用以便报错落盘与一键开日志）；
  - ② 本机 Agent、第三方 MCP、本地音乐、视觉扩展命令各自在 `capabilities/voice-{agent,mcp,music,vision}.json`（`windows:["main"]` + 回环 `remote`）授权并校验 `require_main_window`；
  - ③ 私人记忆、插件凭据、声纹、家居、长期记忆、固件、唤醒词与 USB 配网命令集中在 `capabilities/voice-private-main.json`（`windows:["main"]` + `remote:["http://127.0.0.1:*"]`），开头用 `require_private_settings_window` / `window_is_trusted_main` 校验，严禁放入 `default.json`（`windows:["*"]`）；
  - 小智 USB 配网的激光串口占用保护统一走 `ApiService::active_laser_serial_ports`（收集全部占用串口集合，`moss-usb-provision` 按集合命中标注与拦截），覆盖忙碌柔和接入（`deferred_handshake`）、保持中的串口长会话及在途 / 待确认停机 / 启动预约 / 短 I/O 串口任务，激光已明确断开且无在途任务时不封锁历史 `verified_connection` 串口。
  - 新增主窗口特权命令须同步加入 `apps/desktop/src-tauri/src/lib.rs` 的 `main_window_commands_pin_backend_origin`（或 `require_private_settings_window` / `frontend/tests/voicePrivacyAcl.test.mjs`）检查清单；安装后 Windows WebView2 授权链仍需真实页面核验。
- **主界面 HTTP CSP 与防 MIME 嗅探（2027-01-02）**：
  - 桌面主窗口在启动后导航到 `laser-api` 提供的本机回环页面，`tauri.conf.json` 的 CSP 只覆盖打包页，因此主界面防护由 `crates/laser-api/src/http.rs`（`UI_CONTENT_SECURITY_POLICY`）在全部 HTML 响应头上统一强制下发，同时对全部静态资源与 `/preview` 响应附带 `X-Content-Type-Options: nosniff`（局域网手机访问同一页面同样生效，`'self'` 跟随当前访问源站；debug 热重载直连 Vite 不受影响）。
  - CSP 固定包含 `default-src 'self'`、`script-src 'self' 'wasm-unsafe-eval'`（禁止 `'unsafe-inline'` 与 `'unsafe-eval'`）、`style-src 'self' 'unsafe-inline'`、`img-src 'self' data: blob:`、`font-src 'self' data:`、`media-src 'self' blob: data:`、`worker-src 'self' blob:`、`connect-src 'self' data: blob: ipc: http://ipc.localhost http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:*`、`object-src 'none'`、`base-uri 'none'`、`frame-ancestors 'none'`；构建产物 `index.html` 不含内联脚本，Excalidraw 浏览器端实际使用的 7 套 SIL OFL 1.1 / MIT 字体（含中文手写回退字体 `Xiaolai` 全部 209 个 unicode-range `.woff2` 分片）在 Vite 构建期自托管到 `/assets/excalidraw-fonts/`，彻底移除 `https://esm.sh` 外链回退并排除 `serverSide` 专用的 GPLv2 `Liberation` v1.05。
  - `tauri.conf.json` 与 `tauri.android.conf.json` 因需保持受 `android_csp_only_adds_lan_connect_sources` 约束且本机暂未在 Windows WebView2 与 Android WebView 实测打包页收紧，暂维持原值并在真机核验后再同步收紧。
- **固件 OTA（NV17）、资源包推送与语音 sidecar（NV18）**：
  - OTA 回包只在设备已允许且存在用户逐台确认的推送时才带 `firmware{version,url}`（`ServerConfig::firmware` 为 `None` 时不下发，严禁按模型自报 `device-id` 推送）。
  - 导入与推送、设备唤醒词推送仅在主窗口语音中心由用户逐台确认；唯一例外是“副屏预览 › 自动保持全屏画风”（默认关，开启时确认一次）：开启后 MOSS 可向尚未装好当前全屏画风包的在线彩屏小智自动推送画风资源包（沿用原唤醒词，加工中、有待批准请求、对话中不推，每台每天最多一次，n78）。
  - 固件只接受 ESP32 应用镜像（`0xE9` 头、偏移 32 的 `0xABCD5432`、1～5 段数字版本，单件 ≤16MiB、总计 ≤256MiB），落盘 `firmware/<sha256>.bin`，要求候选版本高于设备上报版本，有效期 24 小时。
  - 下载 `/xiaozhi/firmware/{token}.bin` 只认绑定推送的 32 位十六进制令牌。
  - 相同授权在下载中可重试，发送前复核最近一次 OTA 来源、设备许可、推送修订和镜像 SHA-256。
  - 取消、上报完成、到期、篡改、路径穿越或未允许设备一律 404。
  - **下载完成不等于刷写成功**，只有设备随后上报目标版本才记为“已升级”；真实刷写需另行授权并具备串口重刷兜底。
  - 语音 sidecar 专用安装包（`scripts/voice-helper/`）因 `sherpa-onnx`/`espeak-ng` 完整许可与对应源码审计未闭环（且已暂停排期），**不得对外分发**；详见 [`docs/integration/voice-private-acl.md`](../../integration/voice-private-acl.md) 与 [`docs/developer/voice-helper-license-audit.md`](../voice-helper-license-audit.md)。

### 4.10 全局提示与系统通知只做展示与导航（r89，2026-12-05）

「全局醒目提示」与「桌面通知」不是新的执行路径：

- **只展示、只导航**：提示卡与系统通知的按钮只打开现有界面（审批卡、工作台、语音中心分组），不批准、不启停、不急停、不推送，也不发设备命令；批准仍要用户在审批卡里勾选现场确认。`frontend/tests/alerts.browser.mjs` 断言点提示与点通知只导航、不产生任何批准 / 拒绝 / 取消 / 停止写请求。
- **一条自家命令，不开放插件命令**：
  - 官方 `tauri-plugin-notification` 只由 `apps/desktop/src-tauri/src/notify.rs` 的 `desktop_notify` 在 Rust 侧调用。
  - `capabilities/desktop-notify.json`（`windows:["main"]` + 回环 `remote`）只授权 `allow-desktop-notify`，插件自带的 `notification:*` 前端命令不授权给任何页面，`lib.rs` 的 `desktop_notification_capability_is_display_only_and_main_window_only` 检查这一点。
  - 命令首行 `require_trusted_app_window` 固定主窗口精确来源。
- **内容受限**：入参 `{category, count}`，类别是封闭枚举，`deny_unknown_fields` 拒绝多余字段；正文由 Rust 按类别拼成固定中文，页面无法传入标题或正文，所以通知里不可能带对话原文、密钥、文件名或审批细节。
- **按需请求权限**：窗口在前台时不发；需要时先查再请求系统通知权限，被拒绝或平台不支持就静默返回，应用内提示照常。「桌面通知」总开关默认开启，可在偏好设置关闭。点通知回到主窗口并只向页面发 `{category}`，导航由页面按已记下的目标完成。
- 检测逻辑只用只读数据（系统信息、任务列表、工作流状态查询、内置语音状态、固件与唤醒词状态读取）；真实后端终态之外不猜（运行中任务消失后查不到最终状态不弹；后端明确报告的 `state:"unknown"` 先按“状态未知”提示，再用只读状态查询改成取消 / 失败口径，查不到仍保持“状态未知”，不降级为“已停止”）。Windows / macOS 上真实系统通知的显示与点击回到窗口需在本机实测，自动化测试只覆盖到命令入参、ACL 与页面行为。

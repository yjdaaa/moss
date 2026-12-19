<p align="center">
  <img src="./assets/moss-banner.png" width="960" alt="MOSS AI 激光数控与语音中枢横幅">
</p>

<h1 align="center">MOSS</h1>

<p align="center">面向 FluidNC / GRBL 与 ESP32 下位机的纯 Rust 激光数控雕刻上位机与内置小智 AI 语音中枢，支持 Windows、macOS 与 Android。</p>

<p align="center">
  <a href="./README.md">English</a> | <a href="./README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-1.95%2B-3776AB?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.95+"> <img src="https://img.shields.io/badge/Tauri-2.0-3776AB?style=flat-square&logo=tauri&logoColor=white" alt="Tauri 2.0"> <img src="https://img.shields.io/badge/硬件-FluidNC%20%7C%20GRBL-0F766E?style=flat-square" alt="硬件: FluidNC | GRBL"> <img src="https://img.shields.io/badge/平台-Windows%20%7C%20macOS%20%7C%20Android-4B5563?style=flat-square" alt="平台: Windows | macOS | Android"> <a href="https://github.com/yjdaaa/moss/releases/latest"><img src="https://img.shields.io/badge/版本-v0.5.0-F59E0B?style=flat-square" alt="版本: v0.5.0"></a> <a href="./LICENSE"><img src="https://img.shields.io/badge/协议-MIT-22C55E?style=flat-square" alt="协议: MIT"></a> <a href="./docs/README.md"><img src="https://img.shields.io/badge/文档-总索引-4F46E5?style=flat-square" alt="文档索引"></a>
</p>

MOSS 在单一 Rust 工作区内集成了 SVG / DXF / 矢量 / 位图刀路解算、Three.js 三维机床数字孪生、Excalidraw 创意画板、FluidNC / GRBL 串口与网络脱机控制，以及内置小智 AI 语音服务与 MCP 工具中枢。刀路计算层与硬件通信严格隔离，所有运动、出光、智能家居控制或本机 CLI Agent 执行均须通过后端预检与显式用户审批门禁。

## 核心亮点

| 能力 | 实际价值 |
| --- | --- |
| 纯 Rust 刀路与矢量内核 | `laser-core` 独立完成多行焊接文字、先雕后切外框铭牌、原生 SVG（含 `<use>`/`<symbol>`）与 DXF（按 `$INSUNITS` 换算）导入、对齐 LightBurn 的扫描线填充/切缝补偿/桥位/过扫描参数及规划器加减速工时估算，全程不触碰串口或网络。 |
| 实机能力驱动的硬件闭环 | 握手实时读取控制器能力（`$$`、`$I`、FluidNC `$CD` 行程、软限位与 `$30` 功率标尺），采用基于 `Bf:` 的自适应字符计数流控（上限 `1024B`），支持带固件 HashFS 校验的 SD 卡脱机加工，以及经设备 `Hold:0\|Ln:K` 行号证实的断点续雕。 |
| 多重物理安全门禁 | 确认发送时与设备预检后两次重读磁盘 G-code 核对 SHA-256，全部五条退出与中断路径将 `0x18` 软复位送入非阻塞实时通道，后端自动拦截 PVC、要求澄清未知塑料，并在越界与超速时给出实时预警。 |
| 内置小智语音与记忆中枢 | 小智设备可直接连入 `moss-voice-server`（`OTA :8003` / `WS :8000`），或桥接最多 4 个官方 MCP 接入点；内置 `TurnGate` 半句防抢跑、`ContextHost` 长期记忆、自定义 `MultiNet7` 唤醒词、彩屏画风 `assets.bin` 打包、中文字模动态补推与 USB 一键 NVS 配网。 |
| 云端、局域网显卡与离线模型协同 | 五类云端模块均支持多供应商预设并存与顶部直选（OpenAI 兼容大模型/视觉、豆包流式识别与合成、千问百炼流式合成与克隆、免费微软 Edge 合成兜底），支持直连本机或局域网 N 卡流式声音克隆（`GPT-SoVITS`、`IndexTTS`），以及 SHA-256 校验的离线模型（`moss-voice-local`、`speech.cpp` Qwen3-TTS、`audio.cpp` 零样本克隆）。 |
| 一体化工作台与默认关闭门禁 | 整合主控工作台 `/`（现场移头对刀、加工中实时功率与速度倍率微调、全局激光任务胶囊）、画板 `/draw`（1:1 矢量导入、摄像头参考底图）、数字孪生 `/twin` 与材料实验室 `/material-lab`；家居控制（`moss-home`）、受限进程树内的 `Claude Code` / `Codex` 执行（`moss-agent`）、声纹提示与固件下发默认全部关闭，敏感动作逐次经桌面审批卡放行。 |

## 系统架构

```text
+-------------------------------------------------------------------------------------+
| React 18 + Vite 6 Frontend  (/ | /draw | /twin | /material-lab | /voice | /camera)  |
+------------------------------+-------------------------------+----------------------+
                               | HTTP JSON (/api/*, /v1/*)     | Tauri IPC (main ACL)
                               v                               v
+-------------------------------------------------------------------------------------+
| Application Shells:  apps/desktop (Tauri 2: Win/macOS/Android)  |  apps/moss-host   |
|   +-- laser-host (startup, in-process HostBackend, Official MCP WS, external MCP)   |
|   +-- moss-voice-host (voice hub, ContextHost) | moss-agent | moss-home | JobHandle |
+-------------+------------------------------+------------------------------+---------+
              |                              |                              |
              v                              v                              v
+---------------------------+  +---------------------------+  +-----------------------+
| laser-api                 |  | laser-mcp & laser-runtime |  | moss-voice-server     |
| HTTP/1.1 routes & auth    |<-| MCP JSON-RPC + ToolCatalog|<-| Xiaozhi WS :8000 / OTA|
| workflow + ApprovalService|  | SQLite WAL + OS secrets   |  | TurnGate + display/USB|
+------+-------------+------+  +-------------+-------------+  +-----------+-----------+
       |             |                       |                            |
       v             +-----------+-----------+                            v
+---------------------------+    |                            +-----------------------+
| laser-core                |    v                            | moss-voice-providers  |
| SVG / DXF / text / raster |  +---------------------------+  | Cloud / LAN GPU clone |
| G-code & time (no HW I/O) |  | laser-device              |  | speech.cpp / audio.cpp|
+---------------------------+  | $$ / $CD probe + Bf: flow |  | moss-voice-local (GPL)|
                               | SHA-256 + 0x18 reset lane |  +-----------+-----------+
                               +-------------+-------------+              |
                                             | Serial / Telnet / SD       | WS / USB
                                             v                            v
                               +---------------------------+  +-----------------------+
                               | FluidNC / GRBL Controller |  | ESP32 Xiaozhi Device  |
                               +---------------------------+  +-----------------------+
```

仓库 crate 依赖严格单向朝下（由 `scripts/check-crate-layers.mjs` 在 CI 强制检查），激光域与语音域互不直接依赖。`laser-core` 只做几何与刀路解算，不接触任何硬件端口；MCP 工具与内置语音触发的作业统一经 `laser-host` 的 `HostBackend` 在进程内直调 `ApiService::dispatch_json`，与网页端共用同一套 SHA-256 复核、材料拦截和 SQLite 事务审批记录。注意：`0x18` 为软件实时复位字节，不能替代机床上的物理急停开关。

## 使用示例

通过本地 HTTP 接口生成矢量文字轮廓预览（不出光、不连硬件），再经确认门禁下发：

```bash
# 1. Generate a vector text preview (writes G-code and freezes SHA-256; never touches hardware)
curl -X POST http://127.0.0.1:9666/api/workflow \
  -H "Content-Type: application/json" \
  -d '{"action":"preview","source_type":"text","text":"MOSS","text_fill":"outline","material":"basswood","thickness_mm":3}'

# Expected response fields (inside {"success":true,"result":{...}}):
# {"workflow_id":"wf-...","status":"preview_ready","gcode_sha256":"<64-hex-sha256>"}

# 2. Confirm and dispatch through the hardware gate (rejects if unconfirmed or on-disk file changed)
curl -X POST http://127.0.0.1:9666/api/workflow \
  -H "Content-Type: application/json" \
  -d '{"action":"confirm_send","workflow_id":"wf-...","confirmed":true}'
```

`JobWorker` 仅在完成控制器握手（`$$` 确认 `$32=1`、读取 `$30` 功率标尺、确认 `Idle` 且无急停/故障/门开信号）并二次重读磁盘文件核对 `gcode_sha256` 无误后，才开始发送加工指令。

## 快速安装

### 方式一：直接下载安装包（普通用户推荐）

前往 [GitHub Releases](https://github.com/yjdaaa/moss/releases/latest) 下载对应系统的安装包，并可对照 `SHA256SUMS.txt` 校验文件哈希：

- **Windows 10/11（x64）**：`MOSS_<version>_x64-lite-setup.exe`（支持自定义安装目录，缺 WebView2 时自动引导安装）或单文件免安装版 `MOSS_<version>_windows_x64_portable.exe`
- **macOS 11.0+（Apple Silicon 与 Intel 通用）**：`MOSS_<version>_macos_universal.dmg`
- **Android（arm64）**：`MOSS_<version>_android_aarch64.apk`

运行数据（`moss.sqlite`、`settings.json`、`uploads/`、`models/`）统一保存在当前系统用户数据目录（Windows 为 `%APPDATA%\moss`，macOS 为 `~/Library/Application Support/moss`，Linux 为 `$XDG_DATA_HOME/moss` 或 `~/.local/share/moss`），不写入程序安装目录，覆盖升级不会改动用户数据。

### 方式二：从源码构建

环境要求：

- **Rust** `1.95+` 工作区最低版本（推荐安装 `rustup` 稳定版 `1.98+` 工具链）
- **Node.js** `20+` 与 `npm`
- **平台依赖**：Windows 需 WebView2，macOS（`11.0+`）需 Xcode Command Line Tools，构建 Android APK 时需配置 Android SDK / NDK 与 JDK 17
- **CMake** `3.x`（桌面端构建需要）：内置语音服务从源码编译官方 `libopus`（`winget install Kitware.CMake` / `brew install cmake`；Windows 下桌面构建脚本会自动识别 Visual Studio C++ 工作负载自带的 CMake）

```bash
git clone https://github.com/yjdaaa/moss.git
cd moss
cd frontend && npm ci && cd ..
```

## 快速开始

### 1. 启动桌面端热重载开发窗口

```powershell
# Windows: starts Vite (127.0.0.1:5177) and the debug desktop shell with Voice Center enabled
powershell -File scripts/dev-desktop.ps1
```

```bash
# Cross-platform Tauri dev entry
cd apps/desktop/src-tauri
cargo tauri dev
```

### 2. 本机快速编译并同步正式版桌面程序

```powershell
# Windows: builds release moss-desktop.exe and syncs an existing local installation without repacking NSIS
powershell -File scripts/quick-update-desktop.ps1
```

```bash
# macOS: builds release binary and syncs /Applications/MOSS.app without repacking DMG
bash scripts/quick-update-desktop.sh
```

### 3. 启动无界面独立宿主

```bash
# Serves Web UI, HTTP API, and Official Xiaozhi MCP bridge (default 127.0.0.1:9666, auto-fallback on port conflict)
cargo run -p moss-host -- serve
```

### 4. 构建各端发行安装包

```powershell
# Windows: standard NSIS installer (without unaudited offline-voice sidecar)
cd frontend; npm run build; cd ..\apps\desktop\src-tauri; cargo tauri build
```

```bash
# macOS: universal .app and .dmg bundle (ordinary package without moss-voice-local sidecar by default)
bash scripts/build-macos-installer.sh --without-voice-sidecar

# Android: aarch64 release APK (requires gen/android/keystore.properties for release signing)
cd apps/desktop/src-tauri
cargo tauri android build --target aarch64 --apk
```

## 界面总览

![MOSS 界面总览：雕刻工作台、3D 数字孪生舱、创意画板与内置小智语音中心](./assets/moss-interface-overview.png)

桌面端四大核心视图实拍：雕刻工作台（`/`）、Three.js 三维数字孪生舱（`/twin`）、Excalidraw 与 SVG/DXF 创意画板（`/draw`）以及内置小智语音中心（`/voice`）。

## 自动化验证

在仓库根目录优先通过统一入口 `scripts/verify.mjs` 按改动范围跑检查，也可以单独运行各测试集：

```bash
# Iteration check: crate-layer & repo-hygiene gates, rustfmt on touched files, affected clippy + unit tests
node scripts/verify.mjs --affected --fmt-write

# Pre-commit finish check: full workspace clippy/tests, frontend lint/tests/build, and path-triggered browser/E2E suites
# (Rust and frontend lanes run in parallel; Rust tests use cargo-nextest when installed, MOSS_VERIFY_NEXTEST=0 falls back to cargo test)
node scripts/verify.mjs --finish --no-update

# Direct workspace, offline-voice helper, Playwright browser, and loopback FakeGrbl E2E suites
cargo test --workspace
cargo test --manifest-path apps/moss-voice-local/Cargo.toml
cd frontend && npm run lint && npm test && npm run test:browser && npm run build && cd ..
node scripts/test_e2e.mjs
```

## 文档索引

完整用户手册与开发规范归档在 [`docs/README.md`](./docs/README.md)：

| 主题 | 内容说明 | 链接 |
| --- | --- | --- |
| 用户快速开始 | 桌面端与无界面宿主启动、`.env` 优先级、手机配对、移头走边框及首次雕刻安全流程 | [docs/user/quick-start.md](./docs/user/quick-start.md) |
| 实机验收手册 | 从单电脑到 ESP32 + FluidNC 实机的六阶段联调顺序与判据 | [docs/integration/moss-hardware-acceptance-plan.md](./docs/integration/moss-hardware-acceptance-plan.md) |
| 系统架构总览 | 进程入口、6 层 crate 边界、进程内 MCP 桥接与退出/急停复位路径 | [docs/developer/architecture.md](./docs/developer/architecture.md) |
| 安全门禁规范 | 双重 SHA-256 复核、材料拦截、功率换算、`0x18` 实时通道与桌面审批权限边界 | [docs/developer/safety.md](./docs/developer/safety.md) |
| 内置语音技术书 | 小智协议服务端、云端/显卡/离线模型、`ContextHost` 长期记忆与私密窗口权限边界 | [docs/integration/moss-native-voice-spec.md](./docs/integration/moss-native-voice-spec.md) |
| Web API 与桌面命令契约 | `/api/*` 与 `/v1/*` 路由定义、Tauri 桌面命令、错误码与局域网配对鉴权 | [docs/developer/api-contracts.md](./docs/developer/api-contracts.md) |
| 前端行为契约 | 工作台、画板、数字孪生、材料实验室交互、状态词表与全局审批卡规范 | [docs/developer/frontend-behavior.md](./docs/developer/frontend-behavior.md) |
| 数据库结构 | `<RuntimeRoot>/moss.sqlite` WAL 表结构（schema v25）、迁移、统一 AI 供应商账本、审批审计与材料库格式 | [docs/developer/db-schema.md](./docs/developer/db-schema.md) |
| 激光硬件与固件 | FluidNC 固件配置、HashFS SD 脱机加工流程与 ESP32 网络控制命令参考 | [docs/laser/README.md](./docs/laser/README.md) |
| 打包与开发规范 | Windows NSIS、macOS `.dmg`、Android APK、`ToolCatalog` 登记与开发约定 | [docs/developer/packaging-install.md](./docs/developer/packaging-install.md) |

## 参与贡献与安全报告

- 开发环境准备、代码规范与提交流程：[`CONTRIBUTING.md`](./CONTRIBUTING.md) 与 [`docs/developer/standards.md`](./docs/developer/standards.md)
- 安全漏洞与硬件门禁绕过私密报告说明（涉及凭据泄露或未确认触发硬件的问题请勿公开提 Issue）：[`SECURITY.md`](./SECURITY.md)
- 版本变更记录与第三方开源组件声明：[`CHANGELOG.md`](./CHANGELOG.md) 与 [`THIRD_PARTY_NOTICES.md`](./THIRD_PARTY_NOTICES.md)

## 开源协议

MOSS 主工作区采用 [MIT 许可证](./LICENSE) 发布。

可选的本地语音模型辅助程序 [`apps/moss-voice-local`](./apps/moss-voice-local/README.md) 为独立 Cargo 工作区，采用 [GPL-3.0-or-later](./apps/moss-voice-local/COPYING) 许可证发布；MOSS 仅通过标准输入输出帧协议（`crates/moss-voice-local-proto`，MIT）与其交换数据，不链接其代码。

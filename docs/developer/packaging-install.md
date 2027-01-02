# 安装包、安装目录与卸载规范

通用 NSIS 的安装与卸载记录见 §2a，带语音辅助程序的专用安装包见 §2b、§2c。签名、干净虚拟机验收和原生依赖许可闭环的排期决定见[融合技术书修订记录](../integration/revisions/fusion-technical-spec.md) r31。


## 0. 交付产物检查

阶段收尾构建后逐项确认文件为本次生成且非空，把时间、大小、SHA-256 写入 [构建回执](build-receipts.md)：

| 产物 | 路径 | 构建方式 |
| --- | --- | --- |
| Windows 主程序 | `target/release/moss-desktop.exe` | `cargo tauri build` |
| 普通 NSIS（不含 helper） | `target/release/bundle/nsis/MOSS_<版本>_x64-setup.exe` | 同上 |
| 带 helper 专用 NSIS | `target/x86_64-pc-windows-msvc/release/bundle/nsis/MOSS_<版本>_x64-setup.exe` 及 `target/nv18-<构建ID>/release-manifest.json` | `scripts/voice-helper/build-sidecar-installer.ps1`（见 §2b、§2c） |
| macOS 通用版 DMG | `target/universal-apple-darwin/release/bundle/dmg/MOSS_<版本>_universal.dmg` | `scripts/build-macos-installer.sh` |
| Android APK | `apps/desktop/src-tauri/gen/android/app/build/outputs/apk/universal/release/` | `cargo tauri android build --target aarch64 --apk` |

普通 NSIS 和专用 NSIS 分别记录，普通包不能代表 helper 安装验收；只改动与 helper 无关时可不重建专用包，但要写明。

## 1. 目标

像市面上常见的 Windows 应用一样：

| 编号 | 要求 |
| --- | --- |
| I-1 | 双击一个安装程序（`MOSS_<版本>_x64-setup.exe`）完成安装，不要求用户装 Rust、Node 或命令行工具 |
| I-2 | 安装时**可以自定义安装目录**；默认目录合理（见 §3） |
| I-3 | 可选创建桌面快捷方式；开始菜单有 MOSS 文件夹 |
| I-4 | 在“设置 → 应用”/“控制面板 → 程序和功能”中可以卸载，显示名称、版本、发布者和图标 |
| I-5 | 卸载时可选择**保留或删除用户数据**（材料库、任务记录、设置）；默认保留 |
| I-6 | 覆盖安装新版本即可升级，用户数据不丢失 |
| I-7 | 安装、升级、卸载前若 MOSS 正在运行，先提示关闭；正在加工时不得被强行结束 |
| I-8 | 缺少 WebView2 时自动安装 |
| I-9 | Android 继续使用标准 APK 安装与系统卸载（系统不支持自定义安装目录） |

## 2. 运行与打包边界

| 项 | 代码事实 | 对安装包的影响 |
| --- | --- | --- |
| 打包开关 | `tauri.conf.json`：`bundle.active=true`，`targets=["nsis", "app", "dmg", "deb", "appimage"]`，`identifier=com.moss.laser`，`productName=MOSS` | Tauri 按当前编译宿主自动筛选目标产物（细则见 §2a） |
| 运行数据目录 | `laser-host` 调用 `RuntimeRoot::resolve(None, None)`，默认目录由 `RuntimeRoot::default_base()` 决定：Windows 为 `%APPDATA%\moss`，macOS 为 `~/Library/Application Support/moss`，Linux 为 `$XDG_DATA_HOME/moss` 或 `~/.local/share/moss`，均缺失时退回当前目录 `.runtime/` | **各桌面系统实际写入当前用户的应用数据目录，不在程序目录旁**。安装到 `C:\Program Files` 或 `/Applications/MOSS.app` 都不需要程序目录写权限，Finder 双击启动不会因只读 `/` 失败，覆盖升级也不会碰到用户数据 |
| `.env` 读取 | `config::load_env_files`：先读进程环境变量，再读**启动时当前目录**（向上查找）的 `.env`，最后读**运行目录**的 `.env`（Windows 为 `%APPDATA%\moss\.env`）；先加载的优先，后者不覆盖前者 | 已修复（PKG-02）：快捷方式启动时当前目录不确定也不影响，运行目录里的 `.env` 一定能读到。`settings.json` 的 `web_port`、`mcp_endpoint` 照常可用 |
| 实例锁 | 运行目录下 `moss.lock`（`fs4` 独占锁） | 安装器可据此判断是否有实例在运行 |
| 语音中心外部目录 | `xiaozhi-server`、`mcp-endpoint-server` 源码目录由用户自备（2026-11-17 起自建链路删除，MOSS 不再记录其路径） | **卸载不得删除**这些外部目录；只删除 MOSS 自己的程序文件和（用户同意时）运行数据 |
| Android | APK 安装；运行目录在没有 `APPDATA` 时退回当前目录 `.runtime/` | Android 上实际可写位置需实机核对（建议改用应用私有目录），不在本规范的安装器范围内 |

## 2a. 实施状态（2026-10-06）

| 项 | 状态 |
| --- | --- |
| PKG-01 打包配置 | 已写入 `apps/desktop/src-tauri/tauri.conf.json`：`bundle.active=true`、`targets=["nsis", "app", "dmg", "deb", "appimage"]`（Tauri 按当前编译宿主自动筛选目标，Windows 仍只构建 `nsis`）、`icon` 含 `icon.png` / `icon.icns` / `icon.ico`、`macOS` 配置 `minimumSystemVersion="11.0"`、`signingIdentity="-"`（`hardenedRuntime=false`，确保 Tauri 二进制补丁后在 Apple Silicon 上完成内向外 ad-hoc 重签名；正式证书可通过 `APPLE_SIGNING_IDENTITY` 覆盖并开启 `hardenedRuntime=true`）与 `infoPlist="Info.plist"`（局域网 mDNS `_telnet._tcp` / `_http._tcp` 声明）；Windows NSIS 配 `installMode="both"`、简体中文 + 英文（不显示语言选择）、开始菜单文件夹 `MOSS`、`embedBootstrapper`、安装器图标与横幅 / 侧栏图、`installerHooks`。macOS 提供 `scripts/build-macos-installer.sh`，**默认**产出不含 `moss-voice-local` 的普通安装包（`--without-voice-sidecar`）；传 `--with-voice-sidecar` 时由原生许可门禁（`scripts/voice-helper/check-sidecar-license-gate.mjs` / `audit-native-licenses.ps1 -RequireComplete`）fail-closed 拦截未闭环分发，内部非分发验证需显式设 `MOSS_ALLOW_UNAUDITED_SIDECAR=1`。`publisher`、`copyright` 未填写（等用户提供真实信息，不预填） |
| PKG-02 安装版配置读取 | 已实施（见 §2 `.env` 行） |
| PKG-03 安装/卸载钩子 | 已写 `apps/desktop/src-tauri/installer/hooks.nsh`：安装与卸载前用 `nsis_tauri_utils::FindProcess` 检测 `moss-desktop.exe`、`moss-host.exe` 与本地模型辅助程序 `moss-voice-local.exe`（2026-10-13 补），运行中只提示退出并取消。钩子位于 Tauri 模板 `CheckIfAppIsRunning` 之前，后者“询问后强行结束”的流程不会被触发。卸载时复用模板的“删除应用程序数据”复选框（`$DeleteAppDataCheckboxState`，默认不勾选），勾选且非更新模式时删除固定路径 `%APPDATA%\moss`（`APPDATA` 为空则跳过）。依据 Tauri `dev` 分支 `installer.nsi` / `utils.nsh` 核对；以用户本机 tauri-bundler 实际版本打包结果为准 |
| PKG-04 安装器图片 | 已生成 `installer/header.bmp`（150×57）与 `installer/sidebar.bmp`（164×314），曜石配色 + MOSS 红眼 |
| PKG-05 文档 | 快速开始“安装与卸载”已改为实际步骤；安装包产物检查见 §0 |
| PKG-06 签名 / PKG-07 干净虚拟机验收 | 未做；2026-11-15 用户决定不再排期（融合技术书 r31） |
| 导出目录 | 卸载**永不删除**用户在偏好设置里选的导出目录及其中文件，即使勾选删除应用程序数据；钩子只删固定路径 `%APPDATA%\moss`，`settings.json` 中的 `export` 设置随之删除 |

## 2b. 内置语音辅助程序（NV18，2026-10-10）

带 helper 的 Windows 安装包须独立核验，通用安装记录不能替代。交付按同一次构建核对以下内容。

- 桌面程序与 `moss-voice-local.exe` 同目录，启动时核对 hello 协议，不从 PATH 寻找同名程序。核对产品、桌面端、host、前端、模型目录和 helper 版本，单独记录协议与数据库版本的对应关系。
- `scripts/voice-helper/build-sidecar-installer.ps1` 按构建 ID 单独暂存。安装资源 `licenses/voice-local/` 含 `COPYING`、`README.md`、`THIRD_PARTY_NOTICES.md` 和 `source/`。源码保留 helper、协议 crate 与实际路径依赖的相对目录、清单、锁文件、构建脚本和构建说明。解包后在临时目录复建，排除构建缓存、用户数据、录音和凭据。第三方对应源码和许可另按[许可审计](voice-helper-license-audit.md)核验。
- `release-manifest.json` 记录产品版本、生成时间、`helper_protocol`、`db_schema`、`source_tree_sha256`，以及桌面程序、helper、安装包各自的文件名、字节数与 SHA-256。核对 `distributable` 和 `validation`，不写本机私有路径、令牌或地址。专用构建与通用构建分别记账，任一环节失败即停止，不复用旧文件。
- 经授权在干净系统核验中文及含空格路径、安装范围、缺 WebView2、缺失或错误 helper、升级、回退、退出与卸载。软件回退不自动降级固件。Android 保持远程模式，签名、分发、真机与听音分别验收。

| 项 | 当前事实与完成条件 |
| --- | --- |
| helper EXE 收集 | `scripts/voice-helper/build-sidecar-installer.ps1`（`scripts/build-windows-installer.ps1` 转发至此）独立构建 Windows helper，按构建 ID 暂存并动态生成 `overlay.json` 声明 externalBin。配置/脚本存在不证明成品含该文件 |
| 常规与专用构建 | 常规 `cargo tauri build` 不自动构建/收集独立 GPL helper；带 helper NSIS 必须走专用脚本和 overlay。专用脚本已统一将 helper 输出写入根 `target/<triple>/release`，但原项目要求的 `target/release` 常规发布构建仍独立验收；专用 triple 产物与项目要求的 `target/release/moss-desktop.exe` 常规产物分别记录 |
| 安装位置与启动 | 成品应将 `moss-voice-local.exe` 放在 `moss-desktop.exe` 同目录，宿主按 current_exe 父目录寻找并做 hello 协议校验；不回退任意 PATH 同名程序。`apps/moss-voice-local/build.rs`（以及独立后端 `apps/moss-host/build.rs`）在 Windows MSVC 下与 `moss-desktop.exe` 一致静态链接 `libvcruntime` / `libcmt`，干净 Windows 新机无需预装 Visual C++ 运行库即可启动；老版 Win10 缺 WebView2 时由 `tauri.conf.json` 的 `embedBootstrapper` 在安装期间自动联网下载补齐。当前协议 7 |
| 源码与许可 | 脚本已暂存 helper 源码、path 依赖 `moss-voice-local-proto`、Cargo.lock、COPYING 和初版 THIRD_PARTY_NOTICES；overlay 已配置 `bundle.resources` 至 `licenses/voice-local/`。**上游 sherpa-onnx/espeak-ng 等静态依赖的完整分发所需对应源码/许可证和洁净机安装内资源验收未完成（2026-11-15 不再排期）**，不能把初版 notices 当成合规证明 |
| 成品验证 | 脚本新增发布清单生成，但本次构建进程状态丢失时清单尚未产出，不能把新 NSIS 文件出现视为构建通过；须复测同一构建的产物与源码/许可资源。后续补组件版本、协议、schema、大小/hash；解包检查 helper/资源并验证源码构建；经授权在干净系统完成新安装、升级、错误 helper、正常退出和卸载。缺这类证据仍为 partial/unverified |

升级不得把桌面新协议与旧 helper 混装；当前可明确诊断缺 helper 与协议不符，架构错误按进程启动失败呈现，helper 文件 hash 校验及架构专用诊断未实现（原 NV18-3/4 待办，2026-11-15 不再排期）。数据库升级失败保留原始数据，软件回退先验证旧版支持的 schema 或恢复兼容备份，不能把旧 v4 兼容记录推广到 NV10 以后的所有迁移。卸载默认保留运行数据，用户自选音乐、Agent、外部服务和导出目录仍不属于安装器删除范围。

## 2c. NV18 专用安装包的软件验证（2026-10-11）

- 旧版构建脚本会删除整个未跟踪 `bundle-resources/voice-local/`，现改为调用 `scripts/voice-helper/build-sidecar-installer.ps1`。后者为每次构建生成唯一 `nv18-<构建ID>` 暂存目录及资源映射，不覆盖原工作区资源。独立 helper、Tauri 带 sidecar NSIS 及完整版本/大小/hash manifest 已成功生成，详细 SHA 见 CHANGELOG。
- 通过 `scripts/voice-helper/verify-installer-in-docker.ps1` 在无网络、只读的临时 Docker Linux 环境中验证实际 NSIS 的 22 条 archive 目录，明确看见 `moss-voice-local.exe` 与其 COPYING/初步第三方说明/源码。检查脚本不会运行 installer 或连接实际设备；测试专用 Docker image 已清理。
- **分发阻塞**：尚未完成完整 sherpa-onnx/espeak-ng native 库许可和对应源码审核、干净系统安装/升级/卸载或 helper 协议启动实测。构建包仅供内部软件验收，不是可以对外分发的最终安装包。真正安装仍需用户授权，用户数据及自选音乐/Agent/导出路径不得由脚本删除。
完整 NSIS 内存抽取逐字节校验、独立源码复建与 147 个 crate 的许可证元数据盘点，另见 [NV18 源码和许可证审计（2026-10-11）](voice-helper-license-audit.md)。**注意：嵌入 NSIS 的桌面程序有 Tauri 合法的3字节 `UNK`→`NSS` 标记补丁，不能把打包前与打包后 SHA-256 误记为相同；构建可用不等于 native 依赖许可已全部齐全。**

## 3. 方案

### 3.1 安装器类型

使用 Tauri 2 自带的 **NSIS 安装器**（`-setup.exe`），不使用 MSI：

- NSIS 安装器默认提供“选择安装位置”页面，满足 I-2；
- 支持当前用户 / 所有用户两种安装范围、多语言、自定义图标与横幅、安装/卸载钩子（`installerHooks`）；
- MSI（WiX）依赖 VBScript 可选组件，且定制卸载行为更繁琐，暂不提供。

### 3.2 安装范围与默认目录

| 配置 `bundle.windows.nsis.installMode` | 默认目录 | 是否需要管理员 | 结论 |
| --- | --- | --- | --- |
| `"perUser"`（Tauri 默认） | `%LOCALAPPDATA%\MOSS` | 否 | 普通用户无需管理员即可安装 |
| `"perMachine"` | `C:\Program Files\MOSS` | 是 | 多用户共用一台电脑时适用 |
| `"both"` | 安装时由用户选择 | 是 | **推荐**：用户先选“只为我安装 / 为所有用户安装”，再在下一页**自定义目录** |

运行数据始终在当前 Windows 用户的 `%APPDATA%\moss`，与安装目录无关；“为所有用户安装”时每个 Windows 用户各有一份自己的数据。

### 3.3 建议配置（实施时写入 `tauri.conf.json`，以 Tauri 当时版本的配置结构为准）

```json
{
  "bundle": {
    "active": true,
    "targets": ["nsis"],
    "publisher": "<发布者名称>",
    "copyright": "<版权信息>",
    "shortDescription": "MOSS 激光雕刻上位机",
    "icon": ["icons/icon.png", "icons/icon.ico"],
    "windows": {
      "webviewInstallMode": { "type": "embedBootstrapper" },
      "nsis": {
        "installMode": "both",
        "languages": ["SimpChinese", "English"],
        "displayLanguageSelector": false,
        "installerIcon": "icons/icon.ico",
        "headerImage": "installer/header.bmp",
        "sidebarImage": "installer/sidebar.bmp",
        "startMenuFolder": "MOSS",
        "installerHooks": "installer/hooks.nsh"
      }
    }
  }
}
```

- `webviewInstallMode` 选 `embedBootstrapper`（约 +1.8 MB，联网时自动装 WebView2）；需要离线安装时改 `offlineInstaller`（约 +127 MB），另出一个离线版安装包。
- `publisher`、`copyright` 用真实发布者信息，不在文档中预填。
- 横幅与侧栏图片放 `apps/desktop/src-tauri/installer/`，按新前端视觉（§9.5.5）制作。

### 3.4 安装流程（用户视角）

1. 语言（默认简体中文）→ 2. 安装范围（只为我 / 所有用户）→ 3. **选择安装目录**（可改）→ 4. 是否创建桌面快捷方式 → 5. 安装 → 6. 完成页“立即运行 MOSS”。

安装前检查：按进程名检测 `moss-desktop.exe`、`moss-host.exe`、`moss-voice-local.exe`，任一在运行即提示“请先退出 MOSS（托盘图标右键 → 退出）”并取消，不强行结束进程（I-7）。实例锁 `moss.lock` 由程序自身使用，安装器不读取它。

### 3.5 卸载流程

入口：开始菜单“卸载 MOSS”、Windows“设置 → 应用”、安装目录下的 `uninstall.exe`。

| 步骤 | 行为 |
| --- | --- |
| 1. 运行检查 | MOSS 正在运行时提示先退出；**不得强行结束正在加工的进程**（强杀会跳过 `ShutdownCoordinator` 的急停顺序） |
| 2. 数据选项 | 复选框“同时删除我的数据（材料库、任务记录、设置、上传文件）”，**默认不勾选** |
| 3. 删除程序 | 删除安装目录下的程序文件、快捷方式、开始菜单项、卸载注册表项 |
| 4. 删除数据（仅勾选时） | 删除 `%APPDATA%\moss`（含 `moss.sqlite`、`settings.json`、`.env`、`models/`、`uploads/`、`previews/`、`generated_assets/`、`logs/`、迁移报告）；钩子只删除固定路径 `$APPDATA\moss`，`APPDATA` 为空时跳过，不拼接其他来源的路径，避免误删 |
| 5. 不删除 | 用户自备的 `xiaozhi-server`、`mcp-endpoint-server` 目录；用户导出的材料库 JSON；`LASER_MATERIAL_PARAMS_FILE` 指向的外部文件；小智设备与激光机上的任何配置 |

说明：Tauri 卸载器自带的“删除应用数据”选项针对的是以 `identifier`（`com.moss.laser`）命名的目录，**覆盖不到 MOSS 实际使用的 `%APPDATA%\moss`**，因此数据删除必须在 `installer/hooks.nsh` 的卸载钩子中显式实现（实施时以实际 Tauri 版本的卸载器行为为准再核对一次）。NSIS 安装版（程序目录含 `uninstall.exe`）与 macOS `.app` 的本地语音模型统一存放在运行数据目录 `models/`（Windows 为 `%APPDATA%\moss\models`），卸载保留数据再换目录重装不会丢失模型，勾选删除数据时一并清理；仅无 `uninstall.exe` 的独立免安装便携版默认存放在程序同目录 `models/`，且新旧目录（含历史 `<安装目录>\models`、旧版 `...\bin\models` 与 `%LOCALAPPDATA%\MOSS\models`）自动双向只读回退识别（删除模型时只删当前生效的那一份副本，不动回退目录里的副本）。

### 3.6 升级与本机快速同步

- 新版本安装包直接覆盖安装：沿用上次的安装范围与目录，只替换程序文件，`%APPDATA%\moss` 不动。
- **收尾时的正式版快速同步（`scripts/quick-update-desktop.ps1` / `scripts\start.bat -Update`，2026-11-01 用户决定；2026-11-23 起改为每组改动收尾时由 `node scripts/verify.mjs --finish` 在验证通过后自动调用，并按改动路径自动带 `-WithHost` / `-WithVoiceHelper`）**：执行 `powershell -File scripts/quick-update-desktop.ps1`（内部跑 `cargo tauri build --no-bundle`，未装 `cargo-tauri` 时回退 `npm run build` + `cargo build --release -p moss-desktop --features tauri/custom-protocol`；默认取 `tauri.conf.json` 与本地最新 `vX.Y.Z` 正式标签中的较新版本号写入 EXE 文件属性与 `MOSS_RELEASE_VERSION`，也可传 `-Version <ver>` 显式指定），直接产出最新正式版 `target/release/moss-desktop.exe`（已内嵌最新 `frontend/dist`；n67 起不再有单独的 `voice-private.html`），跳过 NSIS 压包与许可证暂存，并自动核对 `crates/moss-voice-local-proto/src/lib.rs` 的 `PROTOCOL_VERSION`，将协议匹配的 `moss-voice-local.exe` 同步到 `target/release/`（以及已存在的 `target/debug/`；本机尚无匹配协议产物时自动重编 `apps/moss-voice-local`）。若检测到本机已有安装目录（注册表或 `%LOCALAPPDATA%\MOSS` / `%ProgramFiles%\MOSS`，也可传 `-InstallDir <path>`），自动原地覆盖 `moss-desktop.exe`（若安装目录已含 `moss-voice-local.exe` 或传了 `-WithVoiceHelper` 也一并同步）并核对 SHA-256；若目标程序正在运行则绝不强杀（严守 I-7），自动将运行中的旧文件同目录改名为 `*.old-<时间戳>.exe` 挪开并写入新版（下次运行时自动清理已释放的旧文件），用户关掉重开即生效。涉及离线语音辅助程序内部实现（协议号未变）或独立宿主改动时追加 `-WithVoiceHelper`、`-WithHost`。阶段收尾与对外交付仍须按 §0 执行完整安装包构建。
- **macOS 本机快速同步（`scripts/quick-update-desktop.sh`，2026-11-05）**：与 Windows 脚本同参数语义（`--build-only` / `--install-dir <MOSS.app>` / `--with-voice-helper` / `--with-host` / `--launch` / `--skip-cache-sweep`，另有 `--dry-run` 与 `--version`）。跑 `cargo tauri build --no-bundle` 后原地替换 `/Applications/MOSS.app`（或 `~/Applications`）里的 `Contents/MacOS/moss-desktop`，语音辅助程序协议号不符或带 `--with-voice-helper` 时一并重编并替换 `moss-voice-local`。替换方式是先在同目录写临时文件并 ad-hoc 签名、再原子 `mv` 覆盖：运行中的 MOSS 继续使用旧文件，**从不结束进程**，退出重开即生效；默认取 `tauri.conf.json`、本地最新 `vX.Y.Z` 正式标签与已安装包 `CFBundleShortVersionString` 中的较新版本写入 `MOSS_RELEASE_VERSION` 并同步更新 `.app` 的 `Info.plist` 版本号，有替换或版本变更时重新签名整个 `.app` 并 `codesign --verify --deep --strict`。2026-11-22 起还会把 `apps/desktop/src-tauri/Info.plist` 里与已安装包不一致的顶层键（如定位权限说明 `NSLocationUsageDescription`）同步进 `.app` 的 `Info.plist`（`--no-bundle` 不会重新生成它，缺少用途说明时 macOS 会静默拒绝权限请求），有同步时同样重签。运行检测只比对进程可执行路径（`ps -o comm`），`--launch` 在 MOSS 已运行时拒绝。图标、许可证资源等非版本号资源仍需重新完整打包（§3.9）才更新。首次仍需从 DMG 安装一次。2026-12-11 起为提速：脚本内 release 构建默认开启增量编译（`CARGO_PROFILE_RELEASE_INCREMENTAL=true`，只作用于本机快更与 `verify.mjs` 的 E2E 用 `moss-host`；§0 安装包与 CI 不设此变量，仍按默认 release 配置构建），`frontend/dist/index.html` 比 `frontend/src`、`index.html`、`package.json` / `package-lock.json`、`public/`、`vite.config.*` 都新时跳过 `npm run build`（`MOSS_FORCE_FRONTEND_BUILD=1` 强制重建）。
- **桌面热重载开发窗口（`scripts/dev-desktop.ps1` / `scripts\start.bat -Dev`）**：自动确保 `target/debug/moss-voice-local.exe` 与当前 `PROTOCOL_VERSION` 对齐（`start.bat` 直接启动桌面版前同样核对同目录辅助程序协议号），拉起回环 Vite（`127.0.0.1:5177`）与 debug 版 `moss-desktop` 实时预览前端与语音中心，仅供开发调试，不替代正式版验证。
- 数据库 schema 由程序启动时自动迁移（`RuntimeDb` 只执行 `current < N` 的步骤）。回退前按 §2b 检查旧版支持的 schema 和备份。
- **应用内更新与默认启动自动检查（2026-11-07 用户决定）**：`settings.json` 未显式设置 `auto_check_update` 时默认开启启动自动检查，发现新版后在顶栏右侧显示不打断操作的“新版本”小胶囊（2026-11-07 r22 起由整行提示条收进顶栏），点“立即更新”直接打开“偏好设置 → 软件更新”并填入检查结果；桌面版（Windows 安装版、macOS）可点“下载并重启更新”，Android 版可点“下载并安装更新”。实现见 `apps/desktop/src-tauri/src/app_update.rs` 与 `gen/android/app/src/main/java/com/moss/laser/MainActivity.kt`（`ApkInstaller`）：
  - 更新清单固定取 `https://github.com/yjdaaa/moss/releases/download/<标签>/latest.json`，标签只接受版本号字符；清单中的 `platforms` 键严格对应当次实际构建并签名的发布产物（未通过原生许可门禁时扣留 `windows-x86_64-offline-voice` 与 `darwin-aarch64` / `darwin-x86_64`——见下与 §7——仅生成 `windows-x86_64-lite` 与 `android-aarch64`）；下载后用 `apps/desktop/src-tauri/updater-pubkey.txt` 里的公钥校验 minisign 签名，并强制核对签名 `trusted comment` 里记录的 `version:` 字段（`requireSignedVersion`，签名内版本必须与清单一致，防止旧版合法签名冒充新版）。
  - Windows 按主程序目录判断安装形态：有 `uninstall.exe` 且有 `moss-voice-local.exe` 取 `windows-x86_64-offline-voice`，只有 `uninstall.exe` 取 `windows-x86_64-lite`；没有 `uninstall.exe` 的免安装便携版不支持应用内更新。安装器以 `/P /UPDATE` 被动模式运行、完成后自动重启 MOSS；插件结束进程前先调用 `shutdown_desktop_services`（急停 → 停语音服务，与“完全退出”同序）。`installer/hooks.nsh` 在 `/UPDATE` 模式下最多等 15 秒让旧进程自己退出，仍未退出才提示并取消，绝不强杀。
  - macOS 用通用版 `MOSS.app.tar.gz` 原地替换整个 `.app`（`darwin-aarch64` / `darwin-x86_64` 两个键指向同一个包），安装后按完全退出的顺序收尾并重启。因旧版 macOS 客户端默认使用通用 `darwin-*` 键且会整包覆盖 `.app`，在 sidecar 原生许可门禁通过之前，发布流程仅构建并发布普通 `.dmg`，不生成也不发布 `.app.tar.gz` 与 `darwin-*` 更新键，防止已有含 `moss-voice-local` 的安装升级后丢失离线语音；待门禁闭环后再恢复 `darwin-*` 更新目标。安装、停服务与重启在阻塞线程执行（与“完全退出”的 `exit_application` 相同）；收尾若失败，进度转为错误并提示手动完全退出后重开，不会停在“正在重启”（2026-11-08，0.3.10 及更早版本开着内置语音时会卡在这一步，见 CHANGELOG）。
  - Android 取 `android-aarch64`，下载上限 512 MiB，先把 APK 流式写入应用私有缓存目录 `cacheDir/updates/` 临时文件，在 Rust 侧完成带版本绑定的 minisign 签名校验后原子重命名为正式缓存文件，再经 JNI 调用 `ApkInstaller.installApk` 使用 `FileProvider` 拉起系统安装界面由用户确认覆盖升级（Android 8+ 首次未授权“安装未知应用”时自动打开本应用授权页，返回后再次点击直接复用已校验缓存包拉起安装器，无需重下）。
  - 设备正在下发、启动或停机待确认（`ApiService::device_work_in_progress`）时拒绝开始；下载完成、安装前再检查一次。命令 `app_update_status / app_update_install` 只认受信任主窗口（桌面回环后端来源或 Android 打包主窗口），updater 插件自带的前端命令不授权给任何页面。
  - **签名密钥**：正式 minisign 公钥已写入 `apps/desktop/src-tauri/updater-pubkey.txt`，并且必须同时写进 `tauri.conf.json` 的 `plugins.updater.pubkey`（同一行；tauri-cli 打更新包时用它核对签名私钥，为空会让三个桌面安装包全部失败，`app_update` 单测强制两处一致，2026-11-07）；私钥与密码仅保存在维护者本机 `~/.tauri/moss-updater.{key,pass}` 并注入 GitHub 仓库密钥 `TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`，绝不入库。丢失私钥后已安装的版本无法再应用内更新，只能手动安装一次带新公钥的版本。
  - 只有配置了上述仓库密钥的发版才签名并发布更新清单，签名只在标签发布流程里由 `scripts/sign-release-assets.sh` 生成，构建阶段不接触私钥，见 §7。在此之前发布的旧版本尚未内置该公钥，需手动覆盖安装一次首个带公钥的版本后，后续版本即可在软件内直接更新。

### 3.7 签名

未签名的安装包会被 Windows SmartScreen 提示“未知发布者”。正式分发前需要代码签名证书（OV / EV）对 `moss-desktop.exe` 与安装包签名；签名证书与密码不进仓库，由构建机本地或 CI 机密注入。首版内测可不签名，但需在下载页说明。

### 3.8 Android

- 保持 APK：首次从下载页获取安装，后续可在 App 内直接下载校验签名后的新版 APK 并拉起系统安装界面覆盖升级；系统卸载即删除应用与其私有数据；Android 不提供自定义安装目录。
- 正式分发与覆盖升级必须使用同一固定签名证书（Android 系统要求覆盖安装的 APK 签名证书一致）：维护者本机保存 `~/.tauri/moss-android-release.jks`（及 `.pass`），仓库密钥配置 `ANDROID_KEYSTORE_BASE64`、`ANDROID_KEY_ALIAS`、`ANDROID_KEY_PASSWORD`，本机调试通过已 gitignore 的 `gen/android/keystore.properties` 引用。云端只编译未签名 APK，`release.yml` 发布时由 `scripts/sign-release-assets.sh` 依次用 `keytool` 核对固定证书、`zipalign` 按 16 KB 页对齐、`apksigner` 签名并验签，三项签名密钥缺任一项在编译前就失败。本机自行打正式签名包时，可设 `MOSS_REQUIRE_ANDROID_RELEASE_SIGNING=true` 让 Gradle 在缺少 `keystore.properties` 时失败。APK 唯一签名证书的 SHA-256 必须等于配置的证书，否则失败。缺工具、缺密钥或无效都失败（不再生成临时 PKCS12 证书上传正式 APK）；CI 仅跑不上传产物的 `release` 烟测。此前由临时证书签名的旧版 APK 首次切换到固定正式证书时，需先卸载旧版再安装一次，之后所有新版均可原地保留数据覆盖升级。
- 发布流程固定使用 Android Build Tools 36.0.0 签名和验签。37.0.0 把 `--print-certs` 的输出改为按签名方案分组，旧格式的解析器会漏读证书。比对失败时日志会显示期望与实际证书的 SHA-256。
- 运行目录位于应用私有数据目录 `app_data_dir`，更新包暂存在 `app_cache_dir/updates/`。

### 3.9 macOS 本机打包、安装与清理（2026-11-05）

**为什么会看到两个 MOSS**：`scripts/build-macos-installer.sh` 先生成 `target/<triple>/release/bundle/macos/MOSS.app`，再用它做成 `bundle/dmg/MOSS_<版本>_<arch>.dmg`。Spotlight 与启动台会收录磁盘上任何位置的 `.app`，所以装到 `/Applications` 后会同时看到“已安装的 MOSS”和“构建目录里的 MOSS”两个图标，两者是同一份程序，只有 `/Applications/MOSS.app` 才是安装件。打开测试一律用 `/Applications` 里的那个；构建目录里的 `.app` 只是做 DMG 的中间产物，每次构建都会重新生成。

**本机构建（与云端 Mac 版内容一致）**：

1. `native-license-evidence/`、`rust-license-evidence/` 未纳入 git，云端没有这两个目录；本机若存在，脚本会把约 760 MB 证据打进包里。构建前临时移出 `apps/moss-voice-local/`，构建后移回。
2. 设 `CI=true` 运行脚本：跳过 `bundle_dmg.sh` 用 AppleScript 让 Finder 排版窗口的步骤（未授予终端“控制 Finder”自动化权限时会报 `AppleEvent 已超时 (-1712)` 而失败）。
3. 需要与发布同号时用 `MOSS_VERSION_OVERRIDE=<X.Y.Z>` 注入版本（只改包与 `current_moss_version`，不改仓库文件；`moss-voice-local` 仍显示自身 crate 版本）；要支持 Intel 用 `MOSS_MACOS_TARGET=universal-apple-darwin`。

示例：`CI=true MOSS_VERSION_OVERRIDE=0.3.2 bash scripts/build-macos-installer.sh --without-voice-sidecar`（默认即不含 sidecar 的普通分发包；需要本地内部非分发验收带 sidecar 时需显式传 `--with-voice-sidecar` 且设置 `MOSS_ALLOW_UNAUDITED_SIDECAR=1`）。手动补打历史标签包走 `.github/workflows/release-macos.yml`，工作流先校验并绑定目标 `release_tag` 再 `checkout` 构建、`Info.plist` 版本核验与上传，且默认 `include_voice_sidecar=false`（开启需通过原生许可门禁）。

**日常改代码后不必重新打包**：首次从 DMG 安装后，用 `bash scripts/quick-update-desktop.sh` 原地打补丁（见 §3.6），约 1 分钟；只有改了图标、打包资源或要分发安装包时才重跑本节的完整构建（`Info.plist` 顶层键的增改由快速同步脚本带过去）。

**安装**：挂载 DMG，把 `MOSS.app` 拖到“应用程序”（命令行：`hdiutil attach -nobrowse -readonly <dmg>` → `ditto /Volumes/MOSS/MOSS.app /Applications/MOSS.app` → `hdiutil detach /Volumes/MOSS`）。本机构建的包没有隔离属性，可直接打开；从网上下载到其他 Mac 的包是 ad-hoc 签名、未公证，首次需右键“打开”。运行数据在 `~/Library/Application Support/moss`，卸载或覆盖安装 `.app` 都不会动它。

**清理（只保留最新）**：安装完成后可删除 `target/<triple>/release/bundle/macos/MOSS.app`（消除重复图标），以及 DMG 失败残留的 `bundle/macos/rw.*.dmg`。脚本每次构建都会新建唯一的暂存目录且从不删除（防止覆盖），会在 `target/nv18-<id>/`、`apps/desktop/src-tauri/binaries/nv18-<id>/`、`apps/desktop/src-tauri/bundle-resources/nv18-<id>/` 三处累积；构建结束后只需保留最新一组（其中 `release-manifest.json` 是该次构建的清单），旧的可直接删除，三处都已被 `.gitignore` 忽略。

## 4. 与其他功能的关系

- **语音中心**：安装包只含 MOSS 本体，不捆绑 Python 运行环境与 `xiaozhi-server`。2026-11-17 起语音中心不再有自建服务端链路，MOSS 不再记录或启动外部服务端目录；用户以前自备的这些目录卸载时仍不触碰。
- **CORS 允许来源**：安装版 WebView 来源与开发版相同（`http://tauri.localhost`），无需额外配置。
- **端口**：安装版首次启动使用默认 9666；端口被占用时按现有规则回退，用户可在偏好设置修改（写入 `%APPDATA%\moss\settings.json`）。

## 5. 验收

| ID | 场景 | 期望 |
| --- | --- | --- |
| PK-01 | 全新电脑（无 Rust/Node）运行安装包 | 安装成功并能启动；缺 WebView2 时自动安装 |
| PK-02 | 自定义安装目录（含中文与空格路径，如 `D:\软件 工具\MOSS`） | 安装、启动、卸载均正常 |
| PK-03 | “只为我安装”与“为所有用户安装” | 前者无需管理员；后者需要管理员并装到所选目录；两种方式数据都在各自用户的 `%APPDATA%\moss` |
| PK-04 | 桌面与开始菜单快捷方式 | 均能启动；从快捷方式启动时端口、小智地址等设置能正确读取（不依赖当前目录下的 `.env`） |
| PK-05 | 系统“应用”列表 | 显示 MOSS、版本、发布者、图标；可从此处卸载 |
| PK-06 | 卸载默认选项 | 程序文件与快捷方式被删除，`%APPDATA%\moss` 保留；重装后材料库与任务记录仍在 |
| PK-07 | 卸载并勾选删除数据 | `%APPDATA%\moss` 被删除；外部 `xiaozhi-server` 目录、导出的 JSON 文件不受影响 |
| PK-08 | MOSS 运行中执行安装 / 升级 / 卸载 | 提示先退出，不强杀；加工中不得被中断 |
| PK-09 | 覆盖升级到新版本 | 设置、材料库、任务记录保留；数据库自动迁移 |
| PK-10 | 签名（正式版） | 安装包与 exe 带有效签名，SmartScreen 不提示未知发布者 |
| PK-11 | Android release APK | 签名后可安装、可系统卸载；运行目录位于应用私有目录 |

## 6. 实施要点

1. 开启 `bundle.active`，`targets` 设为 `nsis`，补全 §3.3 配置与安装器图片。
2. 安装版配置读取：**已实施 (b)**——`LaserSettings` 额外读取运行目录的 `.env`（`%APPDATA%\moss\.env`），已记 CHANGELOG；界面设置 / `settings.json` 继续可用。后续若把默认连接方式、雕刻模式等也搬进界面设置（原方案 (a)），可在 UI-2 中再做，不影响本修复。
3. 编写 `installer/hooks.nsh`：安装前与卸载前检测 `moss.lock`；卸载时按用户选择删除 `%APPDATA%\moss`，并做路径防误删校验。
4. 交付构建命令改为 `cargo tauri build`（产物增加 `target/release/bundle/nsis/MOSS_<版本>_x64-setup.exe`）；`AGENTS.md` 中 `target/release/moss-desktop.exe` 的检查保留，另增安装包检查。
5. 签名流程与证书管理（正式版）。
6. 同步文档：本文、[快速开始](../user/quick-start.md)（新增“安装与卸载”章节）、根目录 README 的安装说明、[架构总览](architecture.md) §6。

## 7. 类 Magpie 云端全自动四端并行发版工作流（2026-11-05）

2026-12-30 用户确认：main 上提前编好三端安装包，打标签时只核验、签名、发布。做法参考 [`rust-lang/promote-release`](https://github.com/rust-lang/promote-release) 的“先按提交构建，后提升发布”，未引入其代码。

```mermaid
flowchart LR
  A[推送 main] --> B[prebuild-release.yml<br/>未签名包 + SHA-256 清单]
  T[推送 v* 标签] --> P{源码版本等于标签版本？}
  P -->|否| X[报错停止]
  P -->|是| F{同一提交、同一版本的<br/>预打包已成功且未过期？}
  B -.保留 14 天.-> F
  F -->|是| V[核对清单与 SHA-256]
  F -->|否| C[从源码完整编译]
  C --> V
  V -->|一致| S[核对远端标签<br/>签名并验签]
  V -->|不符| X
  S --> R[再次核对标签<br/>同步 Release 资产]
```

1. **发版步骤（`scripts/release-tag.ps1`）**：版本号编进程序，预打包后不能改名，因此版本以 `tauri.conf.json` 为准，标签必须与它一致。
   1. 整理 `CHANGELOG.md` 与 README 版本徽章，提交到 main。
   2. 运行 `powershell -File scripts/release-tag.ps1`。它推送分支并检查该提交的预打包，未就绪时说明原因并停下，不打标签。等预打包完成后再运行一次即可。急着发版可加 `-AllowSourceBuild`，由标签流程从源码编译（约 30 分钟）。`-DryRun` 只查看状态。
   - **全量 CI 必须通过（2026-12-30 用户确认）**：同一提交在 main 上的 `ci.yml` 没有成功时，脚本不打标签，`-AllowSourceBuild` 也不能跳过。直接用 git 推标签时，`release.yml` 会在编译和签名前做同样检查并停止，CI 通过后重跑那次发布即可。在 Actions 手动重发旧标签不受此限制。
   3. 发布完成后立刻运行 `powershell -File scripts/release-tag.ps1 -BumpNext`（默认补丁号加 1，可加 `-Version X.Y.0`），检查后提交并推送到 main。它调用 `scripts/bump-version.mjs` 更新版本文件和两份 `Cargo.lock`。漏做这一步时，下次打标签会因标签已存在而报错。
   - **预打包（`prebuild-release.yml`）**：每次推送 main 触发，先等同一提交的全量 CI 通过再开始打包（2026-12-30 用户确认），不与 CI 抢 macOS 机器。CI 没通过时不打包；CI 重跑通过后，要重跑本工作流的全部任务。正在打包的不取消，排队的只保留最新一个，被顶掉的提交没有产物，需要时可在 Actions 里重跑那次记录。纯文档改动不触发，`CHANGELOG.md` 与 `docs/changelog/` 例外，因为发版前最后一个提交常常只改它们。不读取任何 secrets，权限只有 `contents: read`。
   - **复用条件（`scripts/release-prebuilt.mjs find`）**：同仓库、指定工作流、main 的 push 事件、结论 success、提交等于标签提交、预打包版本等于标签、所需产物齐全且未过期。任一项不满足就调用同一份 `build-release.yml` 从源码编译。查询接口报错时停止，重跑发布任务即可。
   - **核验（`release-prebuilt.mjs verify`）**：两条路径都核对提交、版本、许可门禁结论、文件集合与 SHA-256，不符就停止，不会自动改为重新编译。查明原因后，在 Actions 里删除异常的那次预打包，再重跑发布流程的全部任务，就会从源码编译。
   - **标签与提交绑定（`scripts/publish-release.mjs check-tag`）**：签名前、改动 Release 前和公开前，都用 `git ls-remote` 读远端标签并解到提交，与正在发布的提交不同就停止。
   - **更新签名验证（`scripts/sign-release-assets.sh updates`）**：签完立刻用 `minisign` 和该提交内置的 `updater-pubkey.txt` 验证每个更新包，并核对签名里绑定的版本，规则与客户端 `app_update.rs` 相同。用错私钥时停止发布，不会发出客户端拒收的更新。Android 签名与更新签名分两个步骤，各自只拿到自己的密钥。
   - **同步 Release（`publish-release.mjs publish`）**：
     - 资产只在草稿状态下改动，齐全并核对后才公开。新 Release 先建草稿，已公开的先转回草稿。因此**重发已公开的版本时，它会暂时隐藏、不能下载，应用内也查不到这个版本的更新**。中途失败会一直保持隐藏，直到重跑成功，重跑时接着用同一个草稿。
     - 重发时，远端资产会变得与本次清单完全相同，不再产出的离线语音包、源码包、更新包和 `latest.json` 会删除。遇到本流程不认识的文件名，报错且不改动任何东西，由人处理。
     - 公开前才读取当前 latest，只有 `X.Y.Z` 正式版且严格高于它才标为 latest，新建与重发规则相同，预发布版一律不标。当前 latest 的标签不是 `vX.Y.Z` 时报错，Release 停在草稿。GitHub 明确回答 404 才当作不存在，其他错误停止。
   - **重发旧标签**：发布工具取自当前 main，源码取自标签。标签与 `tauri.conf.json` 版本不一致时停止，`v0.3.1`～`v0.3.11` 都属于这种情况。它们的 macOS DMG 可用 `release-macos.yml` 补打，该流程会改写并核对内部版本。Windows 与 Android 没有手动入口。
   - 同一标签不会并行发布。连续触发时，等待中的那次会被后一次替换，结果相同。
2. **云端单次前端构建 + 并行编译（`.github/workflows/build-release.yml`，预打包与标签回退共用）**：
   - 主分支每次推送独立排队，避免待执行的增量检查被替换。PR 按累计差异检查，允许取消旧运行。CI 的 `frontend-build` 产出共享资源，`frontend-checks` 将静态检查、lint 与脚本单测放在一组，前端单测另分两组并行，三组均须成功。全量运行共 27 项（含 main 上的缓存清理和不稳定测试汇总），含 8 个浏览器分片。分片使用自带 Chromium、字体和系统库的 Playwright 官方镜像。升级 Playwright 时同步更新 `ci.yml` 的镜像版本，与 `frontend/package-lock.json` 一致。
   - Android Debug 与 Release 冒烟构建在独立运行器上并行，两个任务都必须成功。仅上传 Debug APK，Release 仍检查无签名配置及非空未签名 APK。只有 Release 缓存 Rust 依赖，与正式发布共用 `android-aarch64`；Debug 不缓存，把配额留给其他任务。Gradle 缓存键只取 Gradle 脚本、配置和 wrapper，Rust 版本变化不再重复保存 Gradle 缓存。
   - Windows、macOS 各自先由 `rust-archive.yml` 构建一次工作区 nextest 归档，再由 `rust-tests.yml` 按同轮同平台工件分发给 2 个 Windows、3 个 macOS 分片，工件保留 3 天。归档不等 `frontend-build`：debug 构建只要求 `frontend/dist` 目录存在，测试运行时才读磁盘上的真实产物，由分片下载。分片用 `slice` 按用例列表轮流分配，相邻的独占长测试会分散到不同机器；原先的哈希分片把 6 个独占的进程回收测试分成 3/2/1，是 macOS 分片快慢不一的主要原因。运行分片解压到工作区的 `target`，使 macOS 看守集成测试能按编译时记录的路径启动桌面程序。过期后需重新跑含归档的完整流程。Clippy、文档测试和独立 helper 仍与归档并行。模拟双机急停补发和摄像头复用帧预算测试在各自分片内独占 nextest 槽位，保留原时限。
   - main/master 的两端测试归档和 Windows CI Release 构建启用 Cargo 增量编译。仅缓存对应 `target/<profile>/incremental`，按系统、架构、构建类型、rustc、锁文件隔离。同一组 Cargo 清单复用首次保存的增量数据，避免每次改源码或前端产物都写入数 GB 缓存。清单变化可按兼容前缀恢复。每轮仍编译当前提交，由 rustc 判断哪些结果可复用。正式发布不读取该增量缓存，PR 只沿用依赖缓存。
   - 推送和 PR 按修改路径合并检查范围。推送比较的是 main 最近一次通过的全量 CI 到当前提交的累计改动：上一次变红后，下一次推送会把它的范围一起重跑，不会因为只改了别处就显示全绿。查不到通过记录时跑全量。仅改 `frontend/tests/*.test.mjs` 顶层单测不启动浏览器；仅改 `scripts/ci-changes.mjs` 列出的 Rust 独立测试模块仍跑双桌面测试，省去 Windows 打包回环和 Android 编译。内联测试按产品代码处理，未知路径、无法取差异和手动触发均跑全量，标签发布独立执行。
   - 仅改根工作区成员的 `src/**/*.rs`（可带文档）时，`ci-changes.mjs` 读取 Cargo 元数据，两个平台都运行改动包、直接及间接依赖它的包，并保留 `laser-device` 测试。清单、构建脚本、其他混合路径或无法解析范围时，已触发的 Rust 分片全跑。工作区归档、Clippy 和文档测试保持完整。
   - 自托管默认关闭。当前公开仓库不要注册常驻机。仅限受信私有仓库，限制仓库写权限和工作流来源，不接收不可信 PR。准备独享低权限 Windows x64 或 macOS ARM64 运行器（Git、原生编译工具、Rust 和平台 SDK，Windows 需 Git Bash、PowerShell 7），保留系统默认标签并添加 `moss-ci`。机器在线后按平台设置 Actions 变量 `MOSS_SELF_HOSTED_WINDOWS` 或 `MOSS_SELF_HOSTED_MACOS` 为 `1`。仅 main 推送的 `windows-test` 或 `rust-lint` 可选用，工作区 Clippy 和文档测试复用检出目录旁按仓库 ID 隔离的 `moss-target-*`。每个账号只跑一个运行器，监控磁盘。离线时任务会排队，关闭变量并重新触发即可回到托管机。归档、PR、手动验证和发布始终用 GitHub 托管机。
   - **CI 失败后先快速复验，再跑全量**：`node scripts/ci-fix.mjs` 匿名读取最近一次失败的运行（`--run <编号>` 可指定），列出失败用例并在本机重复跑：失败用例单独重复 30 秒，同模块用例再一起重复 15 秒，可用 `--seconds`、`--count` 调整，`--list` 只列不跑。随后打印推送 `ci-fix/<编号>` 分支的命令，不自动推送。匿名接口每小时 60 次，每次约用 3 次，超限时提示恢复时间。编译失败和文档测试没有可重复的用例名，会单独列出。
   - `ci-fix.yml` 只在失败涉及的平台编译相关包，每个平台 3 台机器各自重复，默认失败用例 120 秒、同模块 60 秒。全部固定 `--retries 0`（浏览器用 `--no-retry`），重试后才通过仍算失败，与下一条的全量 CI 规则不同。轮数写在运行页面的标注里；轮数越少，越不能排除偶发失败，可加大秒数或次数。复验内容写在最后一次提交的尾注：`CI-Fix-Test: <macos|windows|all> <测试程序名> <测试名>`、`CI-Fix-Package: <平台> <包名>`、`CI-Fix-Browser: <文件名>`、`CI-Fix-Count`、`CI-Fix-Seconds`，格式不合法直接失败。没有尾注时，两个平台都跑改动包的测试。
   - **全量 CI 失败的测试自动重跑一次（2027-01-02 用户确认）**：只用于 `ci.yml` 的 Rust 分片（`.config/nextest.toml` 的 `profile.ci`，隔 2 秒）和浏览器分片（所有文件跑完后逐个重跑）。重跑通过就放行并记入不稳定名单，仍失败照样拦下。本机 `verify.mjs`、`ci-fix`、编译、lint、Clippy、文档测试、独立 helper、node 单测、E2E、打包、签名和发布都不重跑。
     - **急停、出光、权限相关的一次失败就拦**。Rust：激光域的包（`laser-*`）全部不重跑，只放行 `profile.ci` 第二条规则里按全名列出的用例；`moss-agent`、`moss-home`、`moss-mcp-client` 整包不重跑；其他包的名称或模块含急停、停止、机器动作、门禁、审批、权限、鉴权、密钥、隐私、固件等词的不重跑。浏览器：`scripts/browser-retry.mjs` 的 `NO_RETRY_BROWSER_TESTS` 整个文件不重跑；其余文件看失败输出和堆栈所指的测试源码附近（超时看整个文件），出现安全词、看不出位置或剩余时间不够的都不重跑。
     - **调整范围**：要让某个激光用例可以重跑，先读它的内容，确认不涉及急停、发送、审批和凭据，再把全名加进第二条规则的减号名单；删掉那一行就恢复不重跑，用例改名后也自动恢复。其他包的用例内容涉及安全但名字看不出来时，把用例名加进第一条规则的末行；新的一类安全词加进第一条的正则，并同步 `scripts/tests/flaky-scope.test.mjs` 的 `SAFETY_WORDS`。浏览器文件增删 `NO_RETRY_BROWSER_TESTS`。改完跑 `node --test scripts/tests/flaky-scope.test.mjs`，它用源码里的全部用例核对，带安全词的用例落进可重跑一侧就失败。不要为了让 CI 变绿放宽范围。
     - **不稳定名单**：重跑后才通过的测试写成 `不稳定测试：` 开头的警告标注，带首次失败的原因。`flaky-summary` 任务把本次运行的合成一份，写进任务摘要和标注，没有就写“没有”；它只读，失败不影响 CI 结论。`node scripts/flaky-tests.mjs`（`--runs N`，默认最近 10 次）列出 main 上的测试名、出现次数和最近一次的链接，查 N 次最多用 1 + 2N 次匿名请求，可设置 `GH_TOKEN` 提高额度。`release-tag.ps1` 在预览和打标签前、`release.yml` 在 CI 检查后各打印一次，只提示不拦截。查询失败会明说，不显示成“没有”。名单上反复出现的测试要修，用 `ci-fix.yml` 复验。
   - 在 Actions 页面手动运行 `CI fix recheck` 且用例、包、浏览器都留空时，按分片把整个工作区重复 3 轮，用来一次找出不稳定的测试。手动入口要等工作流进入 main 后才出现。复验只读 main 的缓存、不写入，也不替代 main 的全量检查。
   - main 的写缓存任务都结束后，`cache-prune` 运行 `scripts/ci-cache-prune.mjs`，删除 main 上同用途、同系统的旧 Rust 缓存，每组保留最新一份。它只认脚本里列出的键，是唯一有 `actions: write` 权限的任务，失败不影响 CI 结论。新增或改名 Rust 缓存时同步更新 `KNOWN_KEYS`。
   - CI 分流与 Release 发布说明保留完整提交和标签历史，使用 `blob:none` 延迟获取旧版本文件内容。
   - 不同 Git 标签不能互读对方的缓存。预打包在 main 上保存 Rust 依赖缓存。标签触发的回退编译只恢复主分支可见的 Rust 和 Gradle 缓存，不回写。Windows 轻量包和 Android 沿用 CI 的缓存键，macOS 双架构发布键独立，不能把 macOS 单测命中视为发布命中。已打包的最终产物上传中间工件时关闭二次压缩。
   - `prepare` 先执行 `scripts/voice-helper/check-sidecar-license-gate.mjs --platform macos --require-complete` 核验随源码提交的许可回执，产出 `sidecar_release_ready`，再执行 **1 次** `npm ci && npm run build` 产出共享 `release-frontend-dist`，并把调用方给出的版本号（预打包取 `tauri.conf.json`，回退编译取标签）注入各端 Tauri overlay（避免重复执行多次 4007 模块 Vite 构建）；
   - `windows-lite`（NSIS 轻量包 + `MOSS_<版本>_windows_x64_portable.exe` 免安装单文件便携版）、`macos-universal`（Apple Silicon + Intel 通用版 `.dmg`；许可门禁未通过时自动 `--without-voice-sidecar`，不打入 `moss-voice-local`）与 `android-apk`（`-Dorg.gradle.daemon=false --ci`，产出未签名 `arm64` APK）在云端 **同时并行构建**；`windows-offline-voice`（带 `moss-voice-local.exe` 的瘦身离线语音安装包 + 独立 `moss-voice-local-<版本>-gpl-source.zip`）仅在 `sidecar_release_ready == 'true'` 时执行，未闭环前一律跳过与扣留；
   - `release.yml` 的 `publish` 是唯一能读签名密钥和写 Release 的任务，先核验再签名。它复核未通过门禁时 `dist/` 不含 `offline-voice` / `gpl-source` 资产，按真实构建产物生成 `SHA256SUMS.txt`、中文变更说明（注明未包含 sidecar 的普通包范围）与 Release 资产（macOS DMG 描述随是否含离线语音区分）并发布至 GitHub Releases。
   - **应用内更新包（2026-11-07）**：配置了仓库密钥 `TAURI_SIGNING_PRIVATE_KEY`（及密码）时，`MOSS_<版本>_x64-lite-setup.exe` 与 Android `MOSS_<版本>_android_aarch64.apk` 始终以 `--app-version` 生成带版本绑定的 `.sig`；**仅在原生许可门禁通过（`sidecar_release_ready == 'true'`）时**，构建阶段才打包 `.app.tar.gz`，发布时才为 `MOSS_<版本>_x64-offline-voice-setup.exe` 与 macOS `MOSS_<版本>_macos_universal.app.tar.gz` 生成 `.sig` 并上传（未通过门禁时跳过 macOS updater 包与 `darwin-*` 键，防止已有含 helper 的旧版 `.app` 被无 helper 版本整包替换丢失离线语音）。`publish` 确认实际需要发布更新的包签名齐全后写出 `latest.json`（门禁未过时含 `windows-x86_64-lite` / `android-aarch64`；门禁通过后恢复写入 `windows-x86_64-offline-voice` / `darwin-aarch64` / `darwin-x86_64`）并上传（`.app.tar.gz` 仅在门禁通过且存在时上传）；签名只写进清单，不单独上传。未配置签名私钥时跳过清单（流水线提示 notice），普通安装包照常发布；若部分签名缺失则 fail-closed 中止发布。详见 §3.6、§3.8。
3. **安装包瘦身与门禁（`scripts/voice-helper/build-sidecar-installer.ps1`）**：
   - 默认在 helper 构建取得固定的 Windows 预编译归档后、封装安装包前强制执行 `audit-native-licenses.ps1 -RequireComplete`，未闭环前拒绝产出对外发布包（本地非分发软件验收须显式传 `-AllowUnauditedInternal` 且禁止 `-EmitGplSourceZip`）。门禁通过后将 `moss-voice-local` 与 `moss-voice-local-proto` 完整源码、许可证及上游哈希清单随包打包，并通过 `-EmitGplSourceZip` 导出独立源码压缩包，不再将 759 MB 上游静态库原始归档重复压入 NSIS `.exe`（如需内部审计全量包可显式传 `-IncludeFullNativeEvidence`）。

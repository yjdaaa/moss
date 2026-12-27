# 交付构建回执

阶段收尾或交付时的构建证据：时间、大小、SHA-256 与核对说明。规则见 [`AGENTS.md`](../../AGENTS.md)。本文件只保留最近两个正式版本（当前为 `v0.6.0`、`v0.5.0`）的回执，新回执追加在最前面，更早的历史回执查 Git；历史条目内嵌的 hash 仍保留在 `CHANGELOG.md` 与 [`docs/changelog/`](../changelog/) 原条目中。

## GitHub 仓库 `v0.6.0` 三端正式发布（2026-12-23）

从 `main` 的 `6a31d589` 推送附注标签 `v0.6.0`，触发 `.github/workflows/release.yml` [Run `51314001613`](https://github.com/yjdaaa/moss/actions/runs/51314001613)，Windows（22m 33s）、macOS Universal（37m 7s）、Android（12m 12s）与发布任务（17s）全部成功。Android 固定使用 Build Tools 36.0.0 完成正式证书校验，Windows 离线语音版按原生许可门禁跳过；更新说明读取自归档 `docs/changelog/0.6.md`（56 条）。[Release v0.6.0](https://github.com/yjdaaa/moss/releases/tag/v0.6.0) 于 `11:30:04 UTC` 公开并设为最新版本。

| 产物 | 上传时间（UTC） | 字节 | SHA-256 |
| --- | --- | ---: | --- |
| `MOSS_0.6.0_android_aarch64.apk` | 11:30:01 | 51,995,666 | `6509f99c0ba145022e27eb402e0d7835fabe9e20306c9ae22803e9e2e4c39454` |
| `MOSS_0.6.0_macos_universal.dmg` | 11:30:02 | 91,816,872 | `2516d9250d0a31163dee892825e2f16c4bdbfdb3377d621fc1108defb511af38` |
| `MOSS_0.6.0_windows_x64_portable.exe` | 11:30:03 | 107,692,032 | `33da10526fe0139fe70baaccbd1605d72acf9c3c33af5ddfbe2bc32633cf2b3f` |
| `MOSS_0.6.0_x64-lite-setup.exe` | 11:30:00 | 33,781,454 | `199927f4919f9a54fac53334af65509de6189429a89128a0c11730ddecf1a1d4` |
| `SHA256SUMS.txt` | 11:29:59 | 470 | `b3b751a6289edc7f056978b7ba201f7b64f4595aac2f5b1d1ef375c7a19dccc0` |
| `latest.json` | 11:30:00 | 1,298 | `4abe8e4a22968d19712dc77846ab360a2bb537100e53fefcf5e0e3aa95cfdd24` |

核对：通过 `gh release view v0.6.0` 确认六个资产均为 `uploaded` 且公网直连拉取 `SHA256SUMS.txt` 与 `latest.json` 成功；四份安装包与 `latest.json` 的 GitHub 资产摘要与 `SHA256SUMS.txt` 逐项一致；`latest.json` 版本为 `0.6.0`，包含 `windows-x86_64-lite` 与 `android-aarch64` 的 `v0.6.0` 下载地址及带 `version:0.6.0` 的 minisign 签名。同日另于 Windows 开发机通过 `scripts/quick-update-desktop.ps1 -WithHost -WithVoiceHelper -Version 0.6.0` 完成本机快更：`target/release/moss-desktop.exe`（`121,774,592` 字节，SHA-256 `1f87b325b6da102c71c7b4e56373adce63a2c6e67f3cdb3cbf16d0006c44a631`）、`target/release/moss-host.exe`（`37,193,728` 字节，SHA-256 `fbad224f726d31c7d838ae433ce2631c0064a4404b0ed1b958faf5e7e2287725`）、`target/release/moss-voice-local.exe`（协议 12，`21,199,360` 字节，SHA-256 `cd48749bb95c6d7a17dd2acc5ecb7bcc607b93e9f758a721af2fc329f9eff971`）。

**未验证（`unverified`）**：未下载云端大体积安装包到干净机器实装运行，未实测从 `v0.5.0` 经应用内更新升级到 `v0.6.0`；Windows 无 OV/EV 代码签名，macOS 采用 ad-hoc 签名且未公证；未连接真实激光雕刻机、真实 USB/局域网摄像头与小智硬件设备。

## GitHub 仓库 `v0.5.0` 三端正式发布（2026-12-16）

从 `main` 的 `28981f5` 推送附注标签 `v0.5.0`，触发 `.github/workflows/release.yml` [Run `49791172298`](https://github.com/yjdaaa/moss/actions/runs/49791172298)，Windows、macOS、Android 与发布任务全部成功。Android 固定使用 Build Tools 36.0.0 完成正式证书校验，Windows 离线语音版按原生许可门禁跳过；归档自 `docs/changelog/0.5.md` 的更新说明正文共 90,926 字符，完整写入发布页。[Release v0.5.0](https://github.com/yjdaaa/moss/releases/tag/v0.5.0) 于 12:38:05 UTC 公开并设为最新版本。

| 产物 | 上传时间（UTC） | 字节 | SHA-256 |
| --- | --- | ---: | --- |
| `MOSS_0.5.0_android_aarch64.apk` | 12:38:03 | 49,059,178 | `10a9e581624cc496a4afd6c18ba1e8b11acc6fc0cc7c6a7dbcaeea2dcfb86dfc` |
| `MOSS_0.5.0_macos_universal.dmg` | 12:38:04 | 88,805,161 | `6483060f5d0dae06260cd71f36f6ccc5f07b8db2840f44b9312ac83bb32aa6e4` |
| `MOSS_0.5.0_windows_x64_portable.exe` | 12:38:05 | 103,521,792 | `1217d1b9bc54b5ffdc876f6ffe3e01a2e03e03a1794b151282c75ce547f3ebd3` |
| `MOSS_0.5.0_x64-lite-setup.exe` | 12:38:02 | 31,685,227 | `50268d68d35454e17b05a6293daaf89673c462a08b378fbc87b943b83575f568` |
| `SHA256SUMS.txt` | 12:38:00 | 470 | `e1973e741bdb3fb79c44751b711779f39ffd9e6bb2c74162b30f56520f903a93` |
| `latest.json` | 12:38:01 | 1,298 | `740cce08f6a19742f6e79ee88ab142a749d5d443c164a9477fbbfa885837f55c` |

核对：六个公开下载地址 HEAD 均返回 HTTP 200；四份安装包与 `latest.json` 的 GitHub 资产摘要与下载复算的 `SHA256SUMS.txt` 逐项一致，`SHA256SUMS.txt` 与 `latest.json` 本地复算 SHA-256 与资产摘要一致；`latest.json` 版本为 `0.5.0`，包含 `windows-x86_64-lite` 与 `android-aarch64` 的 `v0.5.0` 下载地址及 minisign 签名。

**未验证（`unverified`）**：未下载云端大体积安装包到干净机器实装运行，未实测从 `v0.4.0` 经应用内更新升级到 `v0.5.0`；Windows 无 OV/EV 代码签名，macOS 采用 ad-hoc 签名且未公证；未连接真实激光雕刻机、真实 USB/局域网摄像头与小智硬件设备。

## `v0.5.0` 本机 macOS 通用发布包与 Apple Silicon 离线语音自用包（2026-12-16）

工作区版本升至 `0.5.0` 并将 `0.5.0` 更新记录归档至 `docs/changelog/0.5.md`，在 macOS 开发机上通过 `node scripts/verify.mjs --full --e2e --serial` 全量交付验证（142 项脚本单测、根工作区与 `moss-voice-local` 格式/clippy/单测、前端 ESLint、777 项前端单测、26 项 Playwright 浏览器交互测试、前端构建与 41 项回环 E2E 测试全部通过，另通过 11 项发版门禁测试 `release-gates.test.mjs`）。随后以 `CI=true MOSS_MACOS_TARGET=universal-apple-darwin scripts/build-macos-installer.sh --without-voice-sidecar` 构建对齐云端公开版的通用架构 DMG（`arm64` + `x86_64`），并以 `--with-voice-sidecar`（`MOSS_ALLOW_UNAUDITED_SIDECAR=1`，临时移出本地许可证据归档并于退出时还原）构建仅供本机内部自用的 Apple Silicon 含离线语音辅助程序（协议 12、数据库 schema 24）完整 DMG，同时用 `scripts/quick-update-desktop.sh --with-voice-helper --with-host --version 0.5.0` 快更本机 `/Applications/MOSS.app`。交付文件与 `SHA256SUMS.txt` 位于 `target/moss-v0.5.0-local-release/`。

| 产物 | UTC 时间（2026-12-16） | 字节 | SHA-256 |
| --- | --- | ---: | --- |
| `MOSS_0.5.0_macos_universal.dmg`（公开版同规格，不含未审计 sidecar） | 11:40:45 | 88,723,440 | `cedf169195f61664c7115fbe36112404d76744965eba447364a8d3122bd1ee99` |
| `MOSS_0.5.0_macos_aarch64_offline_voice_internal.dmg`（本机自用，含 `moss-voice-local` 协议 12，禁止对外分发） | 11:40:45 | 53,213,322 | `c048adeeef07c4ff12bbd0ad993309f796d9b562034b60f8c3482c1a24874d61` |
| 自用 `.app` 内 `moss-desktop`（`aarch64`） | 11:38:25 | 105,699,856 | `79ea61eeceda7be0bd05400d087a62ad1d8735d1c6fc64ba06248603a4ceb903` |
| 自用 `.app` 内 `moss-voice-local`（`0.5.0`，协议 12） | 11:38:25 | 28,735,024 | `e0ac29d96d58ac1b6f5eb558bbc0222d8b02c6a698fe8c54a0e878f0321682fc` |

核对：两份 `.app` 及 `/Applications/MOSS.app` 的 `Info.plist` `CFBundleShortVersionString` 均为 `0.5.0`，`codesign --verify --deep --strict` 与两份 DMG 的 `hdiutil verify` 均通过；尚未推送远端或创建 `v0.5.0` 标签。

**未验证（`partial / unverified`）**：Windows 与 Android 安装包及 Windows/Android 平台分支以远端 GitHub Actions CI/Release 结果为准；未从新生成的两份 DMG 挂载重装验证；macOS 采用 ad-hoc 签名、未公证；带 `moss-voice-local` 的内部自用包未完成上游原生依赖许可闭环，禁止对外分发；未连接真实激光雕刻机、真实 USB/局域网摄像头与小智硬件设备。

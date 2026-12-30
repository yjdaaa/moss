# 交付构建回执

阶段收尾或交付时的构建证据：时间、大小、SHA-256 与核对说明。规则见 [`AGENTS.md`](../../AGENTS.md)。本文件只保留最近两个正式版本（当前为 `v0.7.0`、`v0.6.0`）的回执，新回执追加在最前面，更早的历史回执查 Git；历史条目内嵌的 hash 仍保留在 `CHANGELOG.md` 与 [`docs/changelog/`](../changelog/) 原条目中。

## GitHub 仓库 `v0.7.0` 三端正式发布（2026-12-30）

从 `main` 的 `bc4866ed`（前置提交 `745836d9` 刚通过 24/24 全量 CI [Run `52704580029`](https://github.com/yjdaaa/moss/actions/runs/52704580029)，全程约 8 分钟）推送附注标签 `v0.7.0`，触发 `.github/workflows/release.yml` [Run `52706571210`](https://github.com/yjdaaa/moss/actions/runs/52706571210)，Prepare（41s）、Windows Lite & Portable（10m 11s）、macOS `x86_64`（19m 45s）与 `aarch64`（22m 37s）双架构并行编译 + Universal `lipo` DMG 合成（3m 20s）、Android Signed APK（6m 34s）与发布任务（32s）全部成功。Windows 离线语音版按原生许可门禁跳过；更新说明读取自归档 `docs/changelog/0.7.md`（91 条）。[Release v0.7.0](https://github.com/yjdaaa/moss/releases/tag/v0.7.0) 于 `08:19:34 UTC` 公开并设为最新版本。

| 产物 | 上传时间（UTC） | 字节 | SHA-256 |
| --- | --- | ---: | --- |
| `MOSS_0.7.0_android_aarch64.apk` | 08:19:19 | 54,611,678 | `fcc48e58f4a74ef84c4b34617ca9342c4c66d1531b0e41c0a2ca172894980625` |
| `MOSS_0.7.0_macos_universal.dmg` | 08:19:34 | 104,624,249 | `9c024abfcff5f35679177796fa03cd43581cc3a5176007f461800aa888cf4be6` |
| `MOSS_0.7.0_windows_x64_portable.exe` | 08:19:20 | 118,508,544 | `4ff451e2b33a3ad4e5fde363ea2060e773c2c41e1838b61e1a6c53d0d8e1d7fd` |
| `MOSS_0.7.0_x64-lite-setup.exe` | 08:19:18 | 32,155,008 | `f019943addf677330f69d9ef20bd06ca1ba15834f957e0aa8e27b2a3fa922057` |
| `SHA256SUMS.txt` | 08:19:16 | 470 | `811d730071e49a6fcfb2f9744ef74481fc704ed14bfc3ca4e32e003ed1118f3c` |
| `latest.json` | 08:19:17 | 1,298 | `53435bc7538bd9e94431e7c44067f42353383e11cc31ad52cb40f342668a4ba4` |

核对：通过 `gh release view v0.7.0` 确认六个资产均为 `uploaded` 且实拉 `SHA256SUMS.txt` 与 `latest.json` 成功；四份安装包与 `latest.json` 的 GitHub 资产摘要与 `SHA256SUMS.txt` 逐项一致；`latest.json` 版本为 `0.7.0`，包含 `windows-x86_64-lite` 与 `android-aarch64` 的 `v0.7.0` 下载地址及带 `version:0.7.0` 的 minisign 签名。

**未验证（`unverified`）**：未下载云端大体积安装包到干净机器实装运行，未实测从 `v0.6.0` 经应用内更新升级到 `v0.7.0`；Windows 无 OV/EV 代码签名，macOS 采用 ad-hoc 签名且未公证；未连接真实激光雕刻机、真实 USB/局域网摄像头与小智硬件设备。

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

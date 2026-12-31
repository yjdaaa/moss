# 交付构建回执

阶段收尾或交付时的构建证据：时间、大小、SHA-256 与核对说明。规则见 [`AGENTS.md`](../../AGENTS.md)。本文件只保留最近两个正式版本（当前为 `v0.7.1`、`v0.7.0`）的回执，新回执追加在最前面，更早的历史回执查 Git；历史条目内嵌的 hash 仍保留在 `CHANGELOG.md` 与 [`docs/changelog/`](../changelog/) 原条目中。

## GitHub 仓库 `v0.7.1` 三端正式发布（2026-12-31）

首次使用“main 提前打包，打标签只核验、签名、发布”的流程。`main` 的 `f6bec0bf` 通过全量 CI [Run `52889447987`](https://github.com/yjdaaa/moss/actions/runs/52889447987)（7.9 分钟，按改动范围选测），再由 `prebuild-release.yml` [Run `52889447926`](https://github.com/yjdaaa/moss/actions/runs/52889447926) 编好三端未签名包。推送附注标签 `v0.7.1` 触发 `release.yml` [Run `52892511846`](https://github.com/yjdaaa/moss/actions/runs/52892511846)，直接复用预打包，核验、签名、发布共 1.7 分钟，`v0.7.0` 为 27.6 分钟。Windows 离线语音版按原生许可门禁跳过。发布前未整理 `0.7.1` 更新记录章节，发布说明为提交列表。[Release v0.7.1](https://github.com/yjdaaa/moss/releases/tag/v0.7.1) 于 `03:17:37 UTC` 公开并设为最新版本。

| 产物 | 上传时间（UTC） | 字节 | SHA-256 |
| --- | --- | ---: | --- |
| `MOSS_0.7.1_android_aarch64.apk` | 03:17:35 | 54,302,213 | `219623b2d721d02dddd9682139b635a366bc999ab75ba0a9aaee90678a6dad3a` |
| `MOSS_0.7.1_macos_universal.dmg` | 03:17:20 | 103,309,692 | `4000dbb60cd9272ad20f99cfd82dc813de0fee297eeacc86736ad7f056cd9cb1` |
| `MOSS_0.7.1_windows_x64_portable.exe` | 03:17:20 | 118,059,520 | `8f17d7c0028e4e360397f6da735655d608adf72b5b5313dd0ab3e9b21cbfcd08` |
| `MOSS_0.7.1_x64-lite-setup.exe` | 03:17:20 | 32,075,220 | `a3c40d30e99e4db14c985d3770cdcda370d9b86b4e8db416d28e9bcd09170429` |
| `SHA256SUMS.txt` | 03:17:16 | 470 | `a087e173bf23ae6491be29870ea3f0e731d49be30b84c094018176f67891efa1` |
| `latest.json` | 03:17:16 | 1,306 | `adb6e097a1f6b21f61b3b28d61ff2570d2b45e2132afa71d890fc724385e1bbb` |

核对：实际下载全部安装包与 `latest.json`，SHA-256 与 `SHA256SUMS.txt` 逐项一致；`latest.json` 版本为 `0.7.1`，包含 `windows-x86_64-lite` 与 `android-aarch64`；Android 签名证书指纹与 `v0.7.0` 相同；macOS 包内版本为 `0.7.1`，含 `x86_64` 与 `arm64`，`codesign --verify --deep --strict` 通过。

**未验证（`unverified`）**：未在干净机器安装运行，未实测从 `v0.7.0` 经应用内更新升级；Windows 无 OV/EV 代码签名，macOS 采用 ad-hoc 签名且未公证；未连接真实激光雕刻机、摄像头与小智硬件设备。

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

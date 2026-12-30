# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 清理全仓废弃文件、冗余 crate 依赖与被新架构取代的前端死代码

- **现象**：仓库残留 15 个零引用旧文件与未用图标字体、7 处单 crate 冗余依赖，以及 `sections.js` 等 14 个前端模块中被新架构取代的 ~1,800 行旧代码与对应旧单测。
- **根因与修复**：删除旧版视觉基线、未用字体图标、过期配置与兼容转发壳，收紧 `parse.rs::words` 为 `#[cfg(test)]`，移除 7 处未用 `Cargo.toml` 依赖、前端死代码与脚本白名单残留，同步更新文档与文件大小基线。行为、默认值、契约与安全门禁均不变。
- **验证**：`verify.mjs --finish --serial` 前 15 项全绿（5 项静态门禁、脚本单测 362 项、全工作区 clippy/test、前端 lint/967 单测/build、62 项浏览器测试、41 项回环 E2E），`pwsh` 补跑 `quick-update-desktop.ps1` 构建 release `moss-desktop.exe` 通过；未连接实机硬件。
- **关联**：`frontend/src/voiceState/{sections,jev,schemeCards}.js`、`frontend/src/{shared,features}/`、`crates/{laser-core,laser-host,laser-mcp,laser-tools,moss-voice-host}/Cargo.toml`、`scripts/check-protocol-catalog.mjs`。

### CI 并行构建两种 Android APK，浏览器测试改用预装依赖的镜像

- **现象**：Android Debug 和 Release 串行占用 475 秒，个别浏览器分片仅安装系统依赖就花了 14 分钟。
- **根因与修复**：两种 APK 分机并行构建，仍只上传 Debug，Gradle 缓存按构建配置复用。8 个浏览器分片使用与锁文件一致的 Playwright 官方镜像。
- **验证**：新增 2 项契约测试，覆盖镜像版本、Android 矩阵、上传边界和 Gradle 缓存键。全量 CI 从 24 项增至 25 项，提速以同轮 GitHub Actions 实测为准。
- **关联**：`.github/workflows/ci.yml`、`.github/workflows/release.yml`、`scripts/tests/release-gates.test.mjs`。

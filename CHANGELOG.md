# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### Rust 分片按依赖选测，macOS 发布提前缓存双架构依赖

- **现象**：改一个 Rust 包也要执行无关包的测试，macOS 标签构建缺少独立的发布缓存。
- **根因与修复**：推送独立排队，按 Cargo 反向依赖选测，保留设备测试和全量入口。main 单独预热双架构。私有仓库可选专用机，公开仓库继续用托管机。
- **验证**：新增 5 项回归，覆盖依赖传递、全量回退、分片参数、专用机限制和预热边界。未部署专用机或发布新版本。
- **关联**：`scripts/ci-changes.mjs`、`ci.yml`、`rust-tests.yml`、`warm-release.yml`。

### CI 并行构建两种 Android APK，浏览器测试改用预装依赖的镜像

- **现象**：Android Debug 和 Release 串行占用 475 秒，个别浏览器分片仅安装系统依赖就花了 14 分钟。
- **根因与修复**：两种 APK 分机并行构建，仍只上传 Debug，Gradle 缓存按构建配置复用。8 个浏览器分片使用与锁文件一致的 Playwright 官方镜像。
- **验证**：新增 2 项契约测试，覆盖镜像版本、Android 矩阵、上传边界和 Gradle 缓存键。全量 CI 从 24 项增至 25 项，提速以同轮 GitHub Actions 实测为准。
- **关联**：`.github/workflows/ci.yml`、`.github/workflows/release.yml`、`scripts/tests/release-gates.test.mjs`。

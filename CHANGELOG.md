# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### CI 并行构建两种 Android APK，浏览器测试改用预装依赖的镜像

- **现象**：Android Debug 和 Release 串行占用 475 秒，个别浏览器分片仅安装系统依赖就花了 14 分钟。
- **根因与修复**：两种 APK 分机并行构建，仍只上传 Debug，Gradle 缓存按构建配置复用。8 个浏览器分片使用与锁文件一致的 Playwright 官方镜像。
- **验证**：新增 2 项契约测试，覆盖镜像版本、Android 矩阵、上传边界和 Gradle 缓存键。全量 CI 从 24 项增至 25 项，提速以同轮 GitHub Actions 实测为准。
- **关联**：`.github/workflows/ci.yml`、`.github/workflows/release.yml`、`scripts/tests/release-gates.test.mjs`。

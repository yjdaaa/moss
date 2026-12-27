# 贡献指南

## 环境

开发机用 macOS 或 Windows 都可以，两者都能跑完整的本地验证；Android 安装包以 CI 构建为准。

- Rust：最低 1.95（根 `Cargo.toml` 的 `rust-version`），推荐 rustup stable 1.98+。Windows 用 `x86_64-pc-windows-msvc` 工具链，macOS 用 `aarch64-apple-darwin` 或 `x86_64-apple-darwin`。
- Node.js 20+ 与 npm。
- 平台 SDK：Windows 要 WebView2 与 Visual Studio 生成工具，macOS 要 Xcode Command Line Tools；桌面构建都要 CMake 3.x（内置语音从源码编译 libopus）。
- Android：SDK、NDK（版本跟随 [CI](.github/workflows/ci.yml)）、JDK 17（仅构建 APK 时需要）。
- 可选：`cargo-nextest`，装了之后收尾验证的 Rust 测试更快；在 macOS 上执行 `rustup target add x86_64-pc-windows-msvc`，可以先查纯 Rust crate 的 Windows 分支（见 [`standards.md`](docs/developer/standards.md)「平台差异」）。

首次准备前端依赖：`cd frontend; npm ci`。

## 规则

- 安全边界、验证命令、结果状态、CHANGELOG 格式：[`AGENTS.md`](AGENTS.md)
- [模块职责](docs/developer/architecture.md#2-crate-分层)、代码约定、PR 检查清单：[`docs/developer/standards.md`](docs/developer/standards.md)
- 改高风险代码前：[`docs/developer/safety.md`](docs/developer/safety.md)
- 安全问题报告：[`SECURITY.md`](SECURITY.md)

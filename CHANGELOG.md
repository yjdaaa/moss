# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 新增 Rank 0 公共 AI 协议层 `moss-ai-protocol` 与分层防污染门禁（PR-01）

- **现象**：激光画板与内置语音此前受分层约束各自维护上游方言、URL 归一化、能力判定与 SSRF 校验逻辑，尚无共享的 Rank 0 协议层基础，也缺少禁止底层激光算法/硬件 crate 引入 AI 协议栈的机器门禁。
- **根因与修复**：新建不依赖工作区内任何 crate 的 Rank 0 `crates/moss-ai-protocol`（`default = []` 零网络核心，可选 `blocking` / `async` 特性可独立或同时开启），集中落地显式 `serde(rename)` 协议与槽位类型、`CredentialBindingScope` 实时有效 URL 归一化（保留百炼中转路径前缀）、结构化 `UpstreamError`（确定性 4xx 错误体读超时禁止切备）、五维键防投毒 `DialectCapabilityCache`、IPv4/IPv6 公网单播与回环媒体路径 SSRF 校验及三级能力/端点判定纯函数；并在 `scripts/check-crate-layers.mjs` 登记分层及新增禁止 `laser-core` / `laser-device` / `laser-tools` 依赖 `moss-ai-protocol` 的规则（正式与测试依赖一并封禁）。对外路由、配置格式与既有调用方行为本步零变更。
- **验证**：`check-crate-layers.mjs` 与 `crate-layers.test.mjs`（5/5）通过；`moss-ai-protocol` 4 组特征组合（`--no-default-features`、`blocking`、`async`、`--all-features`）的 `clippy -D warnings` 与单测（19～21 项，含断言 `A07`、30+ SSRF 地址与畸形 URL 穿越、40+ 模型规则）全绿；`laser-contracts --test type_boundary`（3/3）与 `verify.mjs --finish` 全绿。
- **关联**：`Cargo.toml`、`scripts/check-crate-layers.mjs`、`scripts/tests/crate-layers.test.mjs`、`crates/moss-ai-protocol/`、`docs/developer/architecture.md`、`docs/integration/model-provider-registry-plan.md`。

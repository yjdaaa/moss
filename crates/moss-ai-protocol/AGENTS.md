# moss-ai-protocol 模块开发规则

全局规则见根目录 [`AGENTS.md`](../../AGENTS.md)。本 crate 位于第 0 层（公共 AI 协议层），不依赖仓库内任何 crate。

## 1. 职责与核心入口
- 协议类型、能力目录与方言：`src/registry.rs`（`ProviderProtocolFamily`、`CredentialBindingScope`）、`src/catalog.rs`、`src/capability.rs`、`src/model_catalog.rs`、`src/dialect.rs`、`src/error.rs`
- URL 归一化、SSRF 与受限客户端：`src/url.rs`（`compute_effective_request_scope`）、`src/ssrf.rs`（`is_public_ip`、`validate_media_download_url`）、`src/http_client.rs`、`src/image_chat.rs`、`src/image_gemini.rs`、`src/image_async_task.rs`

## 2. 改前必读
- 账本协议准入、单一鉴权头、URL 范围与媒体下载 SSRF 细则见 [`docs/developer/safety/ai-providers.md`](../../docs/developer/safety/ai-providers.md)（§4.11、§4.14）与 [`docs/integration/model-provider-registry-plan.md`](../../docs/integration/model-provider-registry-plan.md)。

## 3. 改后必跑
- `cargo test -p moss-ai-protocol`、`node scripts/check-protocol-catalog.mjs` 与 `node scripts/verify.mjs --affected --fmt-write`

## 4. 红线
- **纯协议零工作区依赖**：`default = []` 保持零网络纯核心，禁止引入任何仓库内 crate（且 `laser-core` / `laser-device` / `laser-tools` 严禁依赖本 crate）。
- **URL 禁带密钥与确定性范围派生**：拒绝 userinfo、`..` 路径跳转及查询参数携带 API Key/Token；保留百炼中转租户前缀并确定性派生 `CredentialBindingScope`。
- **单一鉴权头、禁重定向与 SSRF 白名单**：`auth_header_scheme` 每协议至多发单类鉴权头；HTTP 客户端强制 `redirect::Policy::none()`，媒体下载严守公网单播 IP 或同源回环静态前缀白名单。

# 统一模型供应商账本、能力标签与多协议适配规划

> **状态**：架构规划文档（2026-12-16 基于工作区源码实盘梳理并结合架构安全复审定稿，指导 Phase 1 → Phase 4 分期增量施工；**Phase 1～4 已全部提交推送并经 P0～P4 只读复审封板**）。关联文档：[`docs/developer/architecture.md`](../developer/architecture.md) §2、[`docs/developer/safety.md`](../developer/safety.md) §4.11～§4.14、[`docs/developer/api-contracts.md`](../developer/api-contracts.md) §3.2b / §3.2c / NV12、[`docs/integration/draw-ai-design.md`](draw-ai-design.md)。

本文解决 MOSS 随着内置语音、小智看图、加工反馈 Jev 与创作画板 AI 陆续落地后出现的**多处重复配密钥、双域各自维护 HTTP 方言与 SSRF 下载逻辑、新模型能力与端点混淆、主流多模态/异步生图协议与连接隔离缺口**四类工程问题。整体吸收 Kettu、Cherry Studio、Magpie（`yetone/magpie`）与 LiteLLM 的成熟经验，在不打破激光域与语音域分层隔离、不削弱既有安全门禁、不破坏存量用户配置的前提下给出可直接分期落地的实施方案。

---

## 1. 现状痛点与分层架构定位

### 1.1 当前分散的 5 处模型/密钥配置

同一家云端服务商（例如用户只有一个 OpenRouter 或阿里云百炼按量付费账号），目前在 MOSS 内按功能模块拆成了 **5 套彼此孤立或靠特判桥接的配置结构与 `app_secrets` 密钥槽**：

| 序号 | 业务入口 | `settings.json` 落盘路径与核心符号 | SQLite `app_secrets` 键名与真实读写入口 | 现状痛点 |
| --- | --- | --- | --- | --- |
| 1 | **内置语音三分区云端模型**（对话 LLM / 识别 ASR / 合成 TTS） | `voice.builtin_models`：`crates/moss-voice/src/settings/providers.rs` 中的 `BuiltinModels`、`CloudProviderProfile`（每分区支持多条 profile）；前端 `frontend/src/voiceState/sections.js` | `voice.{llm,asr,tts}.main`（仅当前激活 profile 可回退读取，见 `moss-voice-host/src/builtin/settings.rs:55–101`）、`voice.{llm,asr,tts}.profile.<id>`、`voice.tts.key_origin.<id>`；写入位于 `moss-voice-host/src/builtin/models.rs:601–648,1833–1894` | 同一账号同时跑 LLM、ASR、TTS 时需在三个分区重复维护多份 profile 与密钥 |
| 2 | **小智拍照视觉理解**（NV12） | `voice.builtin_vision`：`crates/moss-voice/src/settings/vision_jev.rs` 中的 `BuiltinVision`、`VisionCloudProfile`、`VisionSource::{Auto, DialogLlm, Dedicated}` | `voice.vision.main`、`voice.vision.profile.<id>`；写入位于 `moss-voice-host/src/builtin/vision.rs:1347–1354,1714–1729` | 只能硬继承当前激活对话大模型，无法直接引用账本里已保存的另一家多模态供应商 |
| 3 | **创作画板 AI**（生图 / 改图 / 几何标牌 SVG / 一句话指令解析） | `draw_ai`：`crates/laser-contracts/src/draw_ai.rs` 中的 `DrawAiSettings`、`DrawAiProviderKind`；读写位于 `crates/laser-api/src/draw_ai_cloud.rs` | `draw_ai_api_key`（`draw_ai_cloud.rs::DRAW_AI_API_KEY_SECRET`） | 单供应商单 `has_key` 契约，无法表达免密本地网关或「生图用 A、文本用 B」的双供应商组合 |
| 4 | **Jev 语音决策与激光加工反馈调参** | 顶层 `jev_enabled`、`voice.builtin_local.{jev_filter_enabled, jev_model}`、`voice.builtin_jev`（`BuiltinJevCloud` / `JevCloudProfile`）；拼装位于 `crates/laser-runtime/src/jev_feedback.rs` | `jev_api_key` 与 `voice.jev.profile.<id>`；写入与镜像同步分散在 `moss-voice-host/src/builtin/laya_jev.rs:1690–1716` 与 `laser-api/src/routes/system.rs:1034–1171` | 语音 Jev 允许自定义决策地址，而加工反馈刻意拒绝中转密钥只认官方 OpenRouter；`jev_feedback.rs` 靠跨槽嗅探 `voice.llm.*` 桥接，且 `/api/jev/reveal` 对 `Jev` 与 `VoiceProfile` 均允许明文回读 |
| 5 | **Colab T4 远程自建联动**（n80） | `voice.builtin_colab`：`crates/moss-voice/src/colab.rs` 中的 `BuiltinColab` | `voice.colab.main`（`colab.rs::COLAB_SECRET_NAME`） | 属于运行时**临时接管**覆盖机制（见 `colab_runner.rs:697–719`、`conversation.rs:2330–2473`），不应与永久供应商账本混为一谈 |

> [!NOTE]
> 非模型类外部服务凭据——包括 NV11 信息插件 `voice.plugin.{weather,search,metaso,rag}`、NV15 家居控制密封令牌 `voice.homeassistant.token`（`crates/laser-runtime/src/db/secrets.rs`）以及局域网摄像头 `camera.mjpeg.basic.v1`（`crates/laser-api/src/camera/mod.rs`）——职责与威胁模型同 AI 模型供应商完全正交，**不纳入**本供应商账本合并范围，维持各自现有安全门禁不变。

### 1.2 两套重复的 HTTP / 方言 / 防护实现与已知语义差异

受 `scripts/check-crate-layers.mjs` 约束，Rank 2 激光域 `laser-api` 与 Rank 2 语音域 `moss-voice` / `moss-voice-providers` 严禁互相依赖。当前两域各自维护了上游方言适配与安全下载逻辑，前端还有第三份域名镜像，且**两域之间不仅存在代码重复，还存在必须显式对待的真实行为差异**：

1. **激光域画板与反馈侧**：
   - `crates/laser-api/src/draw_ai_cloud.rs`：`Upstream`（`User-Agent: moss/<ver>`、禁重定向、`read_json_detailed`、`has_embedded_upstream_error`、`service_origin_changed`）；其中百炼原生地址拼接（第 437–445 行）**会剥离至仅剩 `origin`**；
   - `crates/laser-api/src/draw_ai_cloud/text.rs`：关思考参数、256 上限进程级缓存、`max_completion_tokens` 切换（第 369–478 行实行**硬 2 次发送上限**）、`<think>` 剥离与正文提取；
   - `crates/laser-api/src/draw_ai_cloud/images.rs`：返回原始图片字节（第 206–236 行），OpenRouter 严禁外链只收内联图片（`safety.md:173`）；图片解码与灰度清洗在上层 `draw_ai_cloud.rs:1190–1199` 调 `laser_core::craft_post::decode_limited` 完成；
   - `crates/laser-api/src/draw_ai_cloud/download.rs`：独立无鉴权防 SSRF 下载器（IPv4/IPv6 `2000::/3` 全局单播白名单 + 独立线程超时 DNS + `.no_proxy()` + `resolve_to_addrs` + 共享 `deadline`）；
   - `crates/laser-api/src/feedback.rs`：`call_jev_capture` 自建 HTTP 客户端，漏设统一 `User-Agent`。
2. **语音域与前端侧**：
   - `crates/moss-voice-providers/src/openai.rs`：第二套关思考参数与能力缓存；联网搜索重试在带搜索参数时**最多可发 3 次**（第 1604–1679 行），且部分分支在收到 2xx 响应头时即写缓存（第 1640–1676 行，尚未验证 SSE 正文）；
   - `crates/moss-voice/src/models/probe.rs:514–550` 与 `crates/moss-voice-host/src/builtin/models.rs:1473–1480`：配置向导探测也会写入能力缓存（不能只改正式请求入口而遗漏第二套写入口）；
   - `crates/moss-voice-providers/src/vision.rs:10–12,683–711`：独立重试预算与思考耗尽 2048 token 放宽；
   - `crates/moss-voice-providers/src/dashscope.rs:166–190` 与 `crates/moss-voice/src/models/url.rs:166–190`：百炼地址归一化**保留中转路径前缀**（如 `https://relay.example/tenant-a/compatible-mode/v1` 保留 `/tenant-a`）；但 `download_fallback_audio` 的 `User-Agent` 漂移为大写 `"MOSS/<ver>"`（第 386 行）且 IPv6 仅做黑名单排除；
   - `crates/moss-voice/src/models/{gateway.rs,listing.rs}` 与前端 `frontend/src/{voiceState/sections.js,drawAiGenerate.js}`：重复维护域名与分页解析。

因此 Phase 1 **绝不**把“纯抽离”和“静默改写双域重试/路径策略”混成同一批改动（详见 §4.1 与 §6 `PR-01`～`PR-02`）。

### 1.3 分层架构定位、依赖边界与 Cargo 特征矩阵

严格对照 `scripts/check-crate-layers.mjs`（第 137–149、176–203 行）：
- **规则 A（单向向下，双域隔离）**：正式依赖禁止向上、禁止非 Rank 2 同层互依赖、禁止 Rank 2 `laser` 域与 `voice` 域跨域依赖；
- **规则 B（SQLite 唯一封装）**：除 `laser-runtime` 外，任何 crate 禁止直接依赖 `rusqlite`（第 191 行）；
- **规则 C（算法与硬件层零 AI 协议污染）**：现行 `crates/laser-contracts/tests/type_boundary.rs` 仅检查 `laser-core` / `laser-device` / `laser-tools` 不直接依赖 `serde_json` 与 `Value` 访问器（**未覆盖网络依赖**）；因此本规划在 `scripts/check-crate-layers.mjs` 中**新增机器禁令，显式禁止 `laser-core`、`laser-device`、`laser-tools` 依赖 `moss-ai-protocol`**。

#### 主推分层落点与职责硬边界

采用**新建 Rank 0 `crates/moss-ai-protocol` + Rank 1 `crates/laser-runtime/src/provider_registry.rs`** 方案：

| 分层与 Crate | 严格允许的职责 | 明确禁止越界的职责 |
| --- | --- | --- |
| **Rank 0 `moss-ai-protocol`**（`LAYERS` 登记 `{ rank: 0 }`，不依赖工作区任何 crate） | 协议枚举与纯数据类型、URL 与 `CredentialBindingScope` 归一化、结构化 `UpstreamError`、方言适配与共享能力缓存、三级能力与端点模型、独立防 SSRF 媒体下载（仅返回受限原始字节 `Vec<u8>`）、Chat/Gemini/异步任务纯协议编解码与状态机 | **严禁**依赖 `laser-contracts`（同层违规）或 `laser-core`（向上违规）；**严禁**返回 `DrawAiError`、`GrayImage` 或调用 `craft_post::decode_limited` / 灰度清洗 / 画板 API DTO 映射（全部留在 `laser-api`） |
| **Rank 1 `laser-runtime`** | SQLite 单一事务真源（供应商账本表 + 槽位绑定表 + 账本元信息表 + `app_secrets`）、统一锁顺序与乐观锁、三道防误带密钥门禁、旧配置只读导入投影 `LegacyVoiceProjection`（附与真实 `moss-voice` 结构体的跨层一致性测试，或由上层传入经校验的快照） | **严禁**向上依赖 Rank 2 `moss-voice` 业务类型 |
| **Rank 2 `laser-api`** | 桌面主窗口独占 `/api/ai/providers*` & `/api/ai/slots*` 管理路由、CLI/LAN 最小就绪态视图、画板图片解码/灰度/清洗（调 `laser-core::craft_post`）、慢 AI 独立有界许可与 HTTP 连接槽即时归还、可中断异步取消管理、`ProcessTrace` 全路径排除 | **严禁**跨域依赖 `moss-voice*` |
| **Rank 3 `laser-host` / Rank 5 `apps/desktop`** | `laser-host` 只持有抽象的账本同步通知接口 `RegistrySyncNotifier`（零反向依赖 `moss-voice-host`）；`apps/desktop` 桌面壳负责把 `moss-voice-host` 的版本化热刷新实现注入 `ApiService` | `laser-host` **严禁**依赖 `moss-voice-host` |

```mermaid
flowchart TD
    subgraph Rank5["Rank 5 应用壳"]
        Desktop["moss-desktop (注入语音热同步处理器)"]
        CliHost["moss-host (CLI)"]
    end

    subgraph Rank4_3["Rank 3~4 宿主装配与编排"]
        VoiceHost["moss-voice-host (Rank 4)"]
        LaserHost["laser-host (Rank 3，仅知 RegistrySyncNotifier)"]
    end

    subgraph Rank2Laser["Rank 2 激光域 (domain: laser)"]
        LaserApi["laser-api (路由 / 门禁 / 慢请求连接隔离 / craft_post 后处理)"]
        LaserCore["laser-core / laser-device / laser-tools (机器禁止依赖 moss-ai-protocol)"]
    end

    subgraph Rank2Voice["Rank 2 语音域 (domain: voice)"]
        MossVoice["moss-voice (设置模型与配置向导)"]
        VoiceProviders["moss-voice-providers (OpenAiLlm / OpenAiVision / DashscopeTts)"]
        VoiceServer["moss-voice-server (TurnGate / TurnFailoverLedger / vision_auth_generation)"]
    end

    subgraph Rank1["Rank 1 共享运行时"]
        LaserRuntime["laser-runtime (SQLite 单一事务真源: provider_registry + app_secrets)"]
    end

    subgraph Rank0["Rank 0 边界与通用库 (彼此零依赖)"]
        AiProto["moss-ai-protocol (纯协议类型 / 结构化错误 / 方言 / 受限字节下载)"]
        Contracts["laser-contracts (激光与画板 API DTO / Schema)"]
    end

    Desktop --> VoiceHost
    Desktop --> LaserHost
    CliHost --> LaserHost
    VoiceHost --> LaserHost
    VoiceHost --> VoiceServer
    VoiceHost --> VoiceProviders
    VoiceHost --> MossVoice
    VoiceHost --> LaserRuntime
    LaserHost --> LaserApi
    LaserApi --> LaserCore
    LaserApi --> LaserRuntime
    LaserApi --> AiProto
    LaserApi --> Contracts
    LaserCore --> Contracts
    VoiceServer --> VoiceProviders
    VoiceProviders --> AiProto
    MossVoice --> LaserRuntime
    MossVoice --> AiProto
    LaserRuntime --> AiProto
    LaserRuntime --> Contracts
```

#### Cargo 特征边界（基于真实编译图）

核对现有清单：`crates/laser-api/Cargo.toml:20,27` 已直接依赖 `tokio` 与 `reqwest/blocking`（`laser-api/src/camera/stream.rs:1019,1078` 已运行异步任务）；桌面平台下 `apps/moss-host` 经 `laser-host/Cargo.toml:18–22` 也已间接引入 `moss-voice` 与 `tokio`；工作区根 `Cargo.toml:2,48` 使用 Cargo resolver 2 且关闭了 `reqwest` 默认特征。即便如此，Cargo 仍会在同一构建图中合并普通依赖特征，工作区全编通过可能掩盖单个 crate 独立编译时缺少 TLS / JSON / Tokio 特征的问题。因此强制约定：

1. `moss-ai-protocol` 声明 `default = []` 与 `[lints] workspace = true`（满足 `check-crate-layers.mjs:167` 强制门禁），URL 与 `CredentialBindingScope` 归一化直接依赖 `url.workspace = true`（不依赖 `reqwest::Url`），所有 HTTP / 运行时依赖（`reqwest` 0.13 TLS 特性为 `"rustls"`、`tokio`）全部设为 `optional = true`；
2. 拆分 `blocking` 与 `async` 两个可选特性，且**两者必须可以同时开启编译（零符号/类型冲突）**；
3. `laser-runtime` 只启用纯协议核心（`default-features = false`，零网络依赖）；`scripts/check-crate-layers.mjs` 中禁止 `laser-core` / `laser-device` / `laser-tools` 依赖 `moss-ai-protocol` 的规则放在 `if (devOnly) return null;` 之前，一并封死正式与测试依赖并在 `scripts/tests/crate-layers.test.mjs` 补齐正反用例；
4. Phase 1 验收必须独立编译全部 4 种特征组合，并记录 `moss-host` 单独构建的依赖树与 release 产物体积基线：
   - `cargo check -p moss-ai-protocol --no-default-features`
   - `cargo check -p moss-ai-protocol --no-default-features --features blocking`
   - `cargo check -p moss-ai-protocol --no-default-features --features async`
   - `cargo check -p moss-ai-protocol --all-features`

---

## 2. 统一供应商账本（Provider Registry）、事务真源与密钥门禁

借鉴 Kettu 与 Cherry Studio 的「供应商与用途解耦」模型：**先在账本登记服务商、鉴权与有效范围，再在各业务槽位显式引用具体供应商与模型**。

### 2.1 核心数据结构（`moss-ai-protocol::registry`）

所有对外序列化枚举均**逐项显式声明 `#[serde(rename = "...")]`**（沿用 `laser-contracts/src/draw_ai.rs:139–146` 做法，避免 `rename_all = "snake_case"` 把 `OpenRouter` / `OpenAiCompat` / `DashScope` 误编为 `open_router` / `open_ai_compat` / `dash_scope`）；并**解耦“密钥是否必需”与“鉴权请求头格式”**，含浮点语速字段的槽位结构不错误派生 `Eq`：

```rust
/// 上游协议族（逐项显式命名，决定端点拼接、模型发现方式与报文格式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProviderProtocolFamily {
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "openai_compat")]
    OpenAiCompat,
    #[serde(rename = "dashscope")]
    DashScope,
    #[serde(rename = "gemini_native")]
    GeminiNative,
    #[serde(rename = "local_gateway")]
    LocalGateway,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LocalGatewayPreset {
    #[serde(rename = "magpie")]
    Magpie,
    #[serde(rename = "ollama")]
    Ollama,
    #[serde(rename = "one_api")]
    OneApi,
    #[serde(rename = "custom_loopback")]
    CustomLoopback,
}

/// 密钥是否必需（与鉴权请求头格式解耦）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyRequirement {
    /// 必须在 app_secrets 存在非空密钥（全部云端协议强制为此项）
    #[serde(rename = "required")]
    Required,
    /// 允许匿名免密请求（仅当 protocol == LocalGateway 且实际目标为本机回环时合法）
    #[serde(rename = "optional")]
    Optional,
}

/// 鉴权请求头格式（由协议族确定性决定，不允许客户端乱配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AuthHeaderScheme {
    #[serde(rename = "authorization_bearer")]
    AuthorizationBearer,
    #[serde(rename = "x_goog_api_key")]
    XGoogApiKey,
}

/// 唯一凭据绑定范围（仅由后端从最终有效请求 URL 确定性计算，客户端不得提交派生字段）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialBindingScope {
    pub protocol: ProviderProtocolFamily,
    /// `<scheme>://<ascii-lowercase-host>:<effective-port>`（IPv6 保留方括号如 `http://[::1]:11434`）
    pub canonical_origin: String,
    /// 经规范化的服务路径/租户前缀（已剥离协议操作后缀，例如官方百炼为 `""`，中转 `https://relay.example/tenant-a/compatible-mode/v1` 为 `"/tenant-a"`，火山方舟套餐路径为 `"/api/coding"`；同一百炼供应商的 `/compatible-mode/v1` 与 `/api/v1/*` 共享同一租户前缀）
    pub approved_service_path_prefix: String,
}

/// 单条模型供应商账本记录（上限 32 条；不含任何明文或掩码密钥）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelProviderRecord {
    /// 不可变主键（后端生成 `prov_<16位十六进制>`，1..=48 位 `[a-z0-9_-]`）
    pub id: String,
    /// 用户显示名（1..=40 字符，禁控制字符）
    pub name: String,
    pub protocol: ProviderProtocolFamily,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_preset: Option<LocalGatewayPreset>,
    /// 置 false 后所有引用该供应商的槽位立即拒绝外发，绝不静默漂移
    pub enabled: bool,
    /// 经校验与规范化的基础地址（禁账号密码、查询参数、# 片段与占位符）
    pub base_url: String,
    /// 后端从 base_url + protocol 派生的规范绑定范围（只读展示，客户端提交时忽略或拒绝）
    pub binding_scope: CredentialBindingScope,
    pub key_requirement: KeyRequirement,
    pub auth_header_scheme: AuthHeaderScheme,
    /// 每次写入或清除该供应商密钥时单调递增（初始 0）
    pub key_revision: u64,
    /// 已发现或手工登记的模型清单（单供应商上限 1000 条）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ProviderModelEntry>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}
```

### 2.2 SQLite 单一事务真源、统一锁顺序与防误带密钥门禁

#### 彻底消除跨文件事务撕裂与锁序死锁

为根除 `RuntimeDb::apply_secret_changes`（SQLite 先提交）与 `settings_store::write`（JSON 独立原子替换）之间的崩溃窗口，以及“账本锁 → settings 锁 → DB 锁”与现有语音保存（`models.rs:1737` / `vision.rs:1720` 先 DB 后 settings）的反向死锁风险，**拍板采用 SQLite（`RuntimeDb`）作为账本与密钥的单一事务数据源**：

1. **单一 SQLite 事务落盘**：在 `RuntimeDb` 新增受迁移管理的 `ai_registry_meta`（`schema_version`、`initialized`、`registry_revision`、`updated_at`）、`ai_providers`（含规范 `binding_scope` 与模型目录表/JSON 列）、`ai_slots`（显式槽位绑定与 `expected_binding_scope`），与现有 `app_secrets` 表同处一个 SQLite 库。任何新增/编辑供应商、换密/清密、改地址、绑定槽位或清理旧密钥，全部在**单次 SQLite `BEGIN IMMEDIATE ... COMMIT` 事务**内同步写入 `ai_providers`、`ai_slots`、`ai_registry_meta.registry_revision += 1` 与 `app_secrets`（`ai.provider.<id>.api_key` + `ai.provider.<id>.binding_scope`）。进程在任意时刻异常退出，SQLite 自动保证要么全部生效、要么全部回滚，不存在“新密钥配旧配置”或“旧配置丢密钥”的撕裂窗口。`settings.json` 不再重复保存权威 `ai_registry`，仅原地保留历史旧段供未迁移场景与只读导入使用（导入只读 `settings.json`、只写 SQLite；旧密钥清理只删 SQLite `app_secrets`，全程无跨文件写事务）。
2. **全仓统一无环锁顺序（兼容既有画板与语音写入口）**：核对现行源码——`laser-api/src/draw_ai_cloud.rs:596,720` 先拿 `draw_ai_config_lock` 再拿 `RuntimeDb` 锁，而 `moss-voice-host/src/builtin/{models,vision}.rs` 先拿 `RuntimeDb` 锁再拿 `settings_store` 锁。为保证全仓严格全序零死锁且不破坏 Rank 1/Rank 2 分层，固定四级锁序如下：
   **`draw_ai_config_lock`（Level 1，位于 `laser-api`，仅画板旧配置读写及与画板互斥的导入/清理路径获取） → `registry_write_lock`（Level 2，位于 `laser-runtime`） → `RuntimeDb` 锁（Level 3，SQLite） → `settings_store` 锁（Level 4）**
   - 既有画板 `draw_ai_cloud.rs` 路径：`(1) → (3)` / `(1) → (2) → (3)`；
   - 既有语音 `moss-voice-host` 路径：`(3) → (4)`（不碰 Level 1、2）；
   - 纯账本写入 `laser-runtime::provider_registry`：`(2) → (3)`（Rank 1 无需感知 Rank 2 的 `draw_ai_config_lock`）；
   - `laser-api` 跨源旧配置导入/清理：`(1) → (2) → (3) → (4)`。
   所有路径严格单调递增，从结构上杜绝反向拿锁死锁。
3. **整本乐观并发控制（`registry_revision`）**：`ai_registry_meta.registry_revision` 在每次写入时单调递增；所有账本与槽位写请求都必须携带 `expected_registry_revision`，不匹配直接返回 **HTTP 409 `registry_revision_conflict`**，防止两个桌面窗口并发编辑相互覆盖地址、模型清单或绑定关系。
4. **锁外执行网络与热替换**：所有上游网络请求（测连、拉模型、Ollama `/api/show`、业务调用）与语音热同步通知**必须在释放全部存储锁之后执行**。

#### 三道防误带密钥门禁（基于最终有效 URL 实时重算）

> [!IMPORTANT]
> **密钥存储与归属铁律**：
> 1. 供应商密钥**唯一**存于 SQLite `app_secrets`（键名 `ai.provider.<provider_id>.api_key`，同事务写入可信范围指纹 `ai.provider.<provider_id>.binding_scope`），**绝不**写入 `settings.json`、`app_log`、`diagnostics_bundle()` 或 `ProcessTrace`。
> 2. 新增独立密钥归属枚举 `KeyOwnership::Registry`，实行**只进不出**：账本状态接口只返回 `has_key: bool` 与 `key_revision: u64`，不设明文回读路由；旧 `/api/jev/reveal`、旧掩码预览（`settings.rs:143–151` 前 5 后 4 掩码会直接暴露 9 位短密钥）、旧保存/删除/镜像（`routes/system.rs:566–580,672–675,1034–1171`）与 `find_reusable_openrouter_llm_key` 跨槽嗅探**一律禁止**触碰 `Registry` 归属密钥。

1. **写入时绑定范围围栏（Write-Time Binding Scope Fence）**：
   - 后端从用户提交的 `base_url` 与 `protocol` 确定性算出 `next_scope: CredentialBindingScope`（含协议族、规范源站、经批准的服务/租户路径前缀；例如百炼 `dashscope.aliyuncs.com` 与 `token-plan.dashscope.aliyuncs.com`、火山方舟普通路径与 `/api/coding` / `/api/plan`、共用中转域名的 `/tenant-a` 与 `/tenant-b` 均产生不同 `binding_scope`）。
   - 编辑已有供应商时，只要 `next_scope != prev_scope` 且 `app_secrets` 存在该供应商密钥，请求必须显式携带 `key_action: { action: "set", value: "<api-key>" }` 或 `key_action: { action: "clear" }`，否则返回 **HTTP 400 `binding_scope_changed_requires_key_reset`**。
   - 供应商 `binding_scope` 变更后，所有指向它但 `slot.expected_binding_scope != next_scope` 的槽位若未在同批操作里显式确认新范围，运行期一律阻断外发，防止后台任务把数据发往新租户或新中转。
2. **发网前基于真实有效 URL 重算核验（Run-Time Effective-URL Verification）**：
   - 在**每一条**出站路径（主槽、备用槽、测连、拉模型列表、Ollama `/api/show`、视觉探针、异步提交与轮询）真正构造 HTTP 请求前，统一调用 `resolve_and_verify_outbound_target`：
     1. **从即将传给 HTTP 客户端的最终有效请求 URL 实时重新计算 `actual_scope`**（绝不仅比对已落盘的 `origin` 冗余字段；即便某处只改坏了 `base_url` 而未改其他字段，也会被立刻拦死）；
     2. 校验 `provider.enabled == true`、`actual_scope == provider.binding_scope`、`slot.expected_binding_scope == actual_scope`；
     3. **只要本次请求实际将携带非空密钥（包含 `KeyRequirement::Optional` 本机网关填写了本地 Token 的情形）**，必须核对 SQLite `ai.provider.<id>.binding_scope == actual_scope` 且 `key_revision` 与当前事务快照一致；
     4. 免密请求（`has_key == false`）**仅允许** `protocol == LocalGateway`、`key_requirement == Optional` 且经解析确认的匿名本机回环目标。
   - **威胁模型声明**：账本配置、槽位绑定与密钥同驻 SQLite 事务受保护，本地进程外仅篡改 `settings.json` 无法改写有效目标或复活旧密钥；若攻击者已取得当前系统用户会话及 SQLite 数据库任意读写权限，则已超出本地单机进程信任边界。
3. **画板外发图片确认的完整目标绑定（Mandatory UI-to-Backend Guard）**：
   - 当 `draw_image` 处于 `RegistryRef` 模式时，`POST /api/draw/ai-edit` **强制要求**请求体携带非可选字段 `expected_target: { provider_id, protocol, binding_scope, registry_revision }`（保护粒度不低于旧版完整 `base_url`，同源换租户路径同样触发拦截）；前端确认缓存键升级为 `moss.draw.aiEditConsent.v2:<provider_id>:<protocol>:<binding_scope>`；
   - 旧版确认字段（`expected_base_url` 等）仅在显式 `LegacyStandalone` 模式下继续接受；确认弹窗弹出后若发生模式切换、租户路径变更、协议变更或目标版本变化，后端立即返回 **HTTP 409 `draw_ai_target_changed`**，**外发图片上传 0 次**。

### 2.3 用途槽位划分与语音来源优先级矩阵

将原 `jev_decision` 明确拆分为独立的 **`voice_jev`** 与 **`laser_feedback`**，共 8 个用途槽位（`ModelSlotKind`），两者允许同时指向账本中同一家官方 OpenRouter 供应商，但各自维持独立的源站/模型准入策略：

| 槽位枚举 (`ModelSlotKind`) | 对应业务功能 | 功能总开关（默认不变） | 生效阶段 | 协议/源站与安全准入约束 |
| --- | --- | --- | :---: | --- |
| `draw_image` | 画板 AI 文生图与改图（含可选 `edit_model_id`） | `draw_ai.enabled`（默认 `false`） | **Phase 2** | 支持全部 5 类协议族；禁止配置自动超时切备 `fallback` |
| `draw_text` | 画板 `simple_svg` 几何标牌与 `ai-parse-instruction` 一句话微调 | `draw_ai.enabled`（默认 `false`） | **Phase 2** | 支持全部 5 类协议族；已配置但失效/停用时**直接报错中止，严禁映射为空而落入付费改图** |
| `laser_feedback` | 激光加工反馈 Jev 调参 | 顶层 `jev_enabled`（默认 `false`） | **Phase 2** | 云端继续强制校验官方 OpenRouter（`https://openrouter.ai:443` + `typesafe/jev-*`），保留本地 OneJev/Laya 通道，绝不借用自定义中转密钥 |
| `voice_llm` | 内置语音对话大模型（兼供 NV19 长期记忆、后台模型与信息插件） | `voice.mode == "builtin"` | **Phase 4** | 支持流式对话与工具调用；保留 `models/http.rs:125–166` 对按量地址与 `sk-sp-` 套餐密钥混填的校验提示 |
| `voice_vision` | 小智拍照看图（NV12） | `voice.builtin_vision.enabled`（默认 `false`） | **Phase 4** | 保留 `VisionSource::{Auto, Dedicated, DialogLlm}` 与独立字段 `builtin_vision.local_model` 语义，以及 `32×32` 真实合成图探针门禁 |
| `voice_tts` | 云端语音合成（百炼原生 SSE 或 OpenAI `/audio/speech`） | `!local_tts_ready && !managed_clone` | **Phase 4** | 拦截纯对话网关（`chat_only_gateway_name`）并保留 `models/url.rs:249–267` 对 `token-plan.*` 与 `sk-sp-` 的拒绝；免费 Edge、豆包流式 WS、自建 `GptSovits` 留在 `LegacyStandalone` 独立通道，与 `RegistryRef` 互斥 |
| `voice_asr` | 云端语音识别（OpenAI `/audio/transcriptions`） | `!local_asr_ready` | **Phase 4** | 同上，拦截无语音端点网关；豆包流式 WS 与本地识别保持原通道 |
| `voice_jev` | 内置语音 Jev 路由与低价值筛选 | `voice.builtin_local.jev_filter_enabled`（默认 `false`） | **Phase 4** | 允许官方 OpenRouter、自定义兼容决策地址或本地 OneJev/Laya |

```rust
/// 槽位绑定状态（含浮点语速字段，派生 PartialEq 而非 Eq）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", deny_unknown_fields)]
pub enum SlotBinding {
    /// 显式声明使用该模块旧独立配置与旧密钥（空结构体变体确保 serde 内部标签 deny_unknown_fields 生效）
    #[serde(rename = "legacy_standalone")]
    LegacyStandalone {},
    /// 显式引用统一账本中的某家供应商与具体模型
    #[serde(rename = "registry_ref")]
    RegistryRef {
        provider_id: String,
        model_id: String,
        /// 绑定当刻锁定的完整凭据绑定范围（协议 + 源站 + 服务/租户路径）
        expected_binding_scope: CredentialBindingScope,
        #[serde(default, skip_serializing_if = "SlotExtras::is_empty")]
        extras: SlotExtras,
        /// 可选单层备用绑定（仅允许 `voice_llm` 与 `draw_text`，其余槽位写入时直接拒绝）
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<FallbackSlotRef>,
    },
}
```

#### 语音域完整来源优先级矩阵（Phase 4 落地时严格遵守）

对齐既有 `moss-voice/src/settings/{local,vision_jev,providers}.rs`、`colab.rs` 与 `moss-voice-host/src/builtin/conversation.rs:2330–2473`，语音各组件按以下精确优先级解析，**不隐式降级、不叠加多层切备**：

| 槽位 | 优先级 1（最高） | 优先级 2 | 优先级 3 | 优先级 4（兜底 / 异常） |
| --- | --- | --- | --- | --- |
| **`voice_llm`** | Colab T4 **临时接管**运行中（只接管当前会话，**不导入永久账本，且接管期间停用新 `fallback` 防止两级级联**；原主模型仍作 Colab 单层备用） | 本地推理开关开启且本地模型已就绪（本地未安装/未就绪时按 `conversation.rs` 现有规则显式报错或走已授权的云端回落） | `ai_slots[voice_llm]` 为 `RegistryRef` 时取账本主槽（可选单层 `fallback`） | 仅当处于状态 1（从未启用账本）或显式 `LegacyStandalone` 时走 `voice.builtin_models.llm`；损坏/失配时 fail-closed 报错 |
| **`voice_vision`** | `builtin_vision.enabled == false` 禁用；开启且 Colab T4 临时接管运行中时优先走 Colab 视觉（对齐 `vision.rs:182–187`，不导入永久账本） | `VisionSource::Dedicated`：若 `builtin_vision.local_model` 非空则**严守该本地视觉**（未安装报 `local_not_installed`，绝不静默上云）；`local_model` 为空时走专用云端（`voice_vision` 账本槽 `RegistryRef`，或状态 1/2 旧 `builtin_vision`） | `VisionSource::DialogLlm`：严格跟随当前有效 `voice_llm` 目标（受 `DialogVisionProbeCache` 拒图缓存约束） | `VisionSource::Auto`：`local_model` 非空时严守指定本地视觉（未装同样报错不上云）→ 否则自动启用已安装本地视觉 → 否则专用云端 `voice_vision` 槽 → 否则继承当前 `voice_llm`；任一目标切换均推进 `vision_auth_generation` |
| **`voice_tts`** | Colab T4 **临时接管**运行中（最高位，对齐 `conversation.rs:2367–2388` 与 `voice.rs:126–133`，高于声音克隆与本地 TTS；不导入永久账本） | 声音克隆（`managed_clone`）或本地 TTS 已就绪（本地开关开但权重未装齐时显式报错/提示，不静默切付费云） | `ai_slots[voice_tts]` 为 `RegistryRef`（校验非纯对话网关、按 `models/url.rs:249–267` 拒绝 `token-plan.*` 与 `sk-sp-`） | 状态 1/2（`Uninitialized` / `LegacyStandalone`）走 `voice.builtin_models.tts`（含免费 Edge / 豆包流式 WS / 自建 `GptSovits` / 旧独立云端，与 `RegistryRef` 互斥避免旧配置遮蔽账本）；首版**不开放**云端 TTS 自动切备；状态 4 fail-closed 报错 |
| **`voice_asr`** | 本地 ASR 已就绪（本地开关开但模型未就绪时按现有规则提示，不静默切付费云） | `ai_slots[voice_asr]` 为 `RegistryRef`（校验非纯对话网关） | 状态 1/2（`Uninitialized` / `LegacyStandalone`）走 `voice.builtin_models.asr`（含豆包流式 WS / 旧独立云端，与 `RegistryRef` 互斥避免旧配置遮蔽账本）；首版**不开放**云端 ASR 自动切备 | 状态 4（损坏/悬空）fail-closed 报错 |
| **`voice_jev` / `laser_feedback`** | 本地 OneJev / Laya（若启用且就绪） | `ai_slots[voice_jev]` 或 `ai_slots[laser_feedback]` 为 `RegistryRef`（`laser_feedback` 额外锁死官方 OpenRouter + `typesafe/jev-*`） | 状态 1/2 走各自旧配置（`voice.builtin_jev` / `jev_api_key`） | 账本已启用但槽位损坏/悬空时 fail-closed 拒绝，绝不跨槽嗅探 `voice.llm.*` |

### 2.4 四态 Fail-Closed 生命周期、非破坏两步导入与降级边界

#### 四态严格判定（消除缺失回退绕过）

任何模型调用入口在解析凭据前，必须先读取 SQLite `ai_registry_meta`（严禁先按旧路径加载默认值再决定是否走账本），严格区分四态：

1. **状态 1：`Uninitialized`（从未启用账本）**：`ai_registry_meta.initialized == false` → 老用户升级后默认态，允许全部模块原封不动走旧独立配置，零中断。
2. **状态 2：`ExplicitLegacy`（账本已启用且该槽位显式选为独立模式）**：`ai_registry_meta.initialized == true` 且 `ai_slots[slot] == LegacyStandalone` → 仅允许该槽位走旧独立配置。
3. **状态 3：`RegistryActive`（有效账本绑定）**：`ai_registry_meta.initialized == true` 且 `ai_slots[slot] == RegistryRef` 且通过启用态 + `CredentialBindingScope` + 密钥核验 → 走账本凭据。
4. **状态 4：`CorruptedOrInconsistent`（曾经启用但当前损坏/缺失/引用悬空/版本高于当前程序）**：例如 SQLite 损坏打不开、账本表缺失、`schema_version` 不兼容、槽位指向不存在的 `provider_id`、`app_secrets` 已存在 `ai.provider.*` 密钥却丢失了 `ai_registry_meta.initialized == true` 标记，或读取相关功能开关/旧独立槽位时 `settings.json` 损坏 → **一律 fail-closed 阻断全部带密钥外发请求**（覆盖画板、语音与所有 Jev 测连/反馈入口 `settings.rs`、`routes/system.rs`、`jev_feedback.rs`、`feedback.rs`），**绝不退回默认地址或静默复活旧密钥**。

#### 两步非破坏导入（导入 ≠ 自动切槽）

把「导入候选供应商」与「切换业务槽位绑定」拆成两个独立确认步骤：

1. **步骤 1 — 只读预览（`POST /api/ai/providers/import-legacy` with `dry_run: true`）**：
   - 在统一锁下扫描真实存量入口（`draw_ai`、`jev_api_key`、`voice.builtin_models` 全部 profile、`voice.builtin_vision`、`voice.builtin_jev`；**不默认导入临时接管的 `voice.builtin_colab`**）；
   - 严格遵守 `moss-voice-host/src/builtin/settings.rs:55–101`：**仅当前激活的语音 profile 可回退读取 `.main`**，非激活 profile 绝不借用 `.main`；
   - 按 `(protocol_family, canonical_binding_scope, key_owner_class, sha256(trimmed_api_key))` 聚类（保留租户路径、密钥归属与协议；**空密钥或无法确认归属的条目绝不自动合并**）；
   - 向前端返回不含密钥与哈希的候选清单、已有供应商数量余量提示，以及绑定快照指纹的短期 `preview_token`（有效期 5 分钟）。若已有 + 候选超过 32 条上限，明确标出由用户勾选取舍，**严禁静默截断**。
2. **步骤 2 — 幂等确认导入（`dry_run: false` + `preview_token` + `import_idempotency_key` + `selected_candidate_ids`）**：
   - 持统一锁重新计算存量快照指纹；若预览之后任意旧密钥或旧配置已变更，返回 **HTTP 409 `import_snapshot_changed`** 且**数据库写入 0 条记录**；
   - 相同 `import_idempotency_key` 重复提交直接幂等返回既有结果，不重复建供应商；
   - 本步**只创建账本供应商记录，不自动篡改任何槽位绑定**；导入后由用户在各功能区显式点击绑定（Phase 2 仅开放 `draw_image`、`draw_text`、`laser_feedback` 绑定；语音 5 槽待 Phase 4 全部消费方接通后再开放绑定）。
3. **旧密钥保留与降级诚实边界**：
   - 导入后旧 `settings.json` 与旧 `app_secrets` 键默认原地保留，仅在用户显式点击「清理未被引用的旧独立密钥」并二次确认时按名删除未被任何 `LegacyStandalone` 槽位引用的旧键；
   - **安全与降级透明提示**：① `POST /api/jev/reveal` 已于 2026-12-20 整体下线，新版中所有归属的密钥统一实行「只进不出」（不再提供任何明文回读接口；如需清理未被引用的旧 `jev_api_key` / `voice.jev.profile.*` 副本仍可显式清理）；② **软件版本降级属于有限兼容**：旧版本二进制不认识新的 SQLite 账本表，降级后仍可能读取未清理的旧密钥（且历史旧版本二进制仍可能包含旧回读路由），且新版上的“停用/换密/清密”无法约束降级后的旧二进制。

---

## 3. 模型能力标签、端点支持与发现机制

借鉴 Cherry Studio 与 `yetone/magpie` 的多维模型元数据设计，明确**分离三件事**，不再把“模态能力”与“实际可调用 HTTP 端点”混为一谈：

1. **概念能力标签（`ModelCapability`）**：`chat`、`tool_use`、`vision`、`image_gen`、`image_edit`、`reasoning`、`tts`、`asr`（全部 `#[serde(rename = "...")]`）；
2. **实际可调用端点集合（`ModelEndpointKind`）**：`chat_completions`、`images_generations`、`images_edits`、`audio_transcriptions`、`audio_speech`、`dashscope_multimodal`、`dashscope_image_gen_async`、`dashscope_text2image_async`、`dashscope_speech_sse`、`gemini_generate_content`；
3. **判定来源（`CapabilityProvenance`）**：`upstream_metadata`（上游原生字段）、`heuristic_rule`（纯函数 ID 规则）、`unknown`（未声明/未知）、`user_override`（用户手工覆写）。

> [!IMPORTANT]
> **手工覆盖的能力边界**：用户手工调整 `capability_overrides` **只影响界面推荐分组、徽章显示与下拉筛选**，绝不能突破协议族约束、端点路由规则、鉴权要求、语音 `32×32` 真实合成图探针门禁（`safety.md` §4.12）或付费生图次数上限。

### 3.1 三级发现策略（按「③ 用户手工覆盖 > ① 上游原生元数据 > ② 确定性 ID 规则 > ④ 未知留空」求值）

1. **第 ① 级：上游原生结构化元数据**
   - **OpenRouter 双列表融合**：在共享 8 秒预算内拉取 `GET /api/v1/models` 与 `GET /api/v1/images/models` 并按 `id` 归并：
     - 严格按 OpenRouter 规范从 `architecture.input_modalities` 与 `architecture.output_modalities` 读取模态（不依赖不存在的顶层字段）：`text → text` 赋 `chat` + `chat_completions`；`supported_parameters` 含 `"tools"` 赋 `tool_use`；含 `"reasoning"` / `"include_reasoning"` 赋 `reasoning`；`input_modalities` 含 `"image"` 赋 `vision`；`output_modalities` 含 `"image"` 赋 `image_gen`（且输入含 `"image"` 赋 `image_edit`），**并依据该模型实际出现在 `/images/models` 还是仅支持 Chat `modalities` 分别标记 `images_generations` 与 `chat_completions` 端点**；
     - **关键修正**：对话模型声明 `audio` 输入/输出模态**不等于**支持 `/audio/transcriptions` 或 `/audio/speech` 端点，绝不因此自动赋予 `audio_transcriptions` / `audio_speech` 端点标签；
     - `/images/models` 中 `supported_parameters.input_references.max > 0` 赋 `image_edit` + `images_edits`。
   - **Magpie（`local_gateway` + `preset == Magpie`）分类发现**：按 `yetone/magpie` 接入规范，默认 `GET /v1/models` 返回对话模型；刷新列表时额外显式查询 `GET /v1/models?kind=image`（不支持则安全降级仅用主列表），命中 `kind=image` 的模型显式标记 `image_gen` 与 `images_generations` 端点（走 `/v1/images/generations`，**绝不按模型名误切到 Chat 多模态**）。
   - **Ollama 本机 `/api/show` 原生探测**：对 `local_gateway` 的 Ollama 预设，先取 `/api/tags` 或 `/v1/models`，再在 3 秒总预算内并发有界调用 `POST /api/show {"model": "<id>"}`，将原生 `capabilities` 映射为 `"completion" → chat`、`"tools" → tool_use`、`"vision" → vision`、`"thinking" → reasoning`。
   - **兼容网关扩展字段**：沿用并扩展 `crates/moss-voice/src/models/listing.rs::extract_item_sections` 解析 `sub_type` / `task` / `pipeline_tag` / `supported_endpoints`。
2. **第 ② 级：上游缺少元数据时的纯函数规则（`infer_capabilities_from_model_id`）**
   - **先查完整归一化 ID，再剥命名空间**：先对完整小写的 `<raw_id>` 去掉标签后缀（`:free` / `:online` / `:latest`），**先匹配带命名空间的专用排除项（如 `typesafe/jev-*`）**，再剥离前缀 `rsplit('/').next()` 匹配通用模型家族：
     - **排除非生成模型**：`typesafe/jev-*`、`jev-*`、`*embed*`、`bge-*`、`*rerank*`、`*moderation*` → 空能力集（`provenance = heuristic_rule`）；
     - **生图与改图**：`gpt-image-*`、`gemini-*-image*`、`nano-banana*`、`flux*kontext*`、`flux*edit*` → `[image_gen, image_edit]`（Gemini Image 同时带 `chat, vision`）；`qwen-image-edit*`、`wanx*-imageedit*`、`seededit*` → `[image_edit]`；`qwen-image*`、`wan2.*`、`wanx*`、`flux*`、`dall-e-*`、`sdxl*`、`kolors*`、`ideogram*`、`recraft*`、`jimeng*`、`seedream*` → `[image_gen]`；
     - **语音识别与合成**：`whisper*`、`sensevoice*`、`fun-asr*`、`paraformer*`、`qwen*-asr*` → `[asr]` + `audio_transcriptions`；`tts-*`、`*-tts*`、`cosyvoice*`、`fish-speech*`、`kokoro*`、`seed-tts*` → `[tts]` + `audio_speech`（百炼 `qwen*-tts*` 另标 `dashscope_speech_sse`）；
     - **对话、推理与视觉**：明确已知家族（`deepseek-r1*`、`qwq*`、`o1*`/`o3*`/`o4*`、`gpt-4o*`/`gpt-4.1*`/`gpt-5*`、`claude-3*`/`claude-*-4*`、`gemini-2.5*`/`gemini-3*`/`gemini-4*`、`qwen3*`/`qwen-vl*`、`glm-4*`、`kimi-k2.5*`、`doubao-seed*` 等）按家族规则打标；
     - **未知模型禁止瞎猜**：未命中以上已知规则的未知模型 ID，一律保留 **`detected_capabilities = []`、`provenance = Unknown`**（**绝不默认赋予 `tool_use`**），避免误导语音工具配置。
3. **第 ③ 级：界面手工覆盖、1000 条上限淘汰与局部刷新防覆盖**
   - 单个供应商模型目录上限 **1000 条**，超出时按严格优先级保留：**① 任意已绑定槽位（主/改图/备用）引用的模型 > ② 用户手填条目（`source == manual`） > ③ 带 `capability_overrides` 的条目 > ④ 上游自动发现条目**；
   - **部分分页失败不删旧数据**：多页拉取（最多 5 页）若第 2 页起失败，保留现有模型清单并返回 `partial_refresh: true` 提示，绝不把分页中断当成上游下架了其余模型；
   - **并发编辑防覆盖**：模型刷新写回 SQLite 时在事务内以最新记录为基线重新合并 `capability_overrides` 与 `manual` 条目（并递进 `registry_revision`），刷新期间用户在另一处修改的手工能力徽章绝不会被旧快照冲掉。

### 3.2 用途槽位下拉联动与手填模型 ID 兜底

各业务槽位统一采用可搜索 `Combobox`（能力分组推荐 + 自由输入任意合法模型 ID `1..=120` 字符 `[A-Za-z0-9/_.:@-]`）：

- **`draw_image`**：置顶含 `image_gen` 模型（兼含 `image_edit` 标「可改图」）；改图覆写框置顶 `image_edit`；百炼协议内置置顶常用原生模型预设（补偿百炼 `/compatible-mode/v1/models` 不返原生图/音模型的已知限制）；
- **`draw_text`**：优先非纯思考轻量 `chat` 模型；选中不可关思考推理模型显示超时风险提示；
- **`voice_llm`**：置顶 `tool_use`；选无 `tool_use` 或 `Unknown` 能力模型提示“未声明工具调用能力，语音可能无法触发激光工具，建议先测试验证”；选纯 `reasoning` 模型提示首字延迟；
- **`voice_vision`**：置顶 `vision`；运行期留图权限继续严格以 `safety.md` §4.12 真实合成图探针为准。

---

## 4. 公共协议适配层、多模态/异步生图扩展与连接隔离

### 4.1 Phase 1 六项公共协议能力收口（先保语义，再受控统一）

为了不让 Phase 1 暗中改坏双域线上行为，将收口严格拆为**① 纯协议抽离与结构化错误定义**、**② 保留各调用方既有重试/路径语义的切换**、**③ 显式标明并单独验证的口径修复**三步：

| 序号 | 收口模块（`moss-ai-protocol`） | 统一规则、结构化边界与双域差异处理 | 替换的旧重复点 |
| --- | --- | --- | --- |
| 1 | **结构化上游错误（`UpstreamError`）** | **Phase 1 即落地**，字段固定包含：`kind`（封闭错误分类）、`raw_status: Option<u16>`、`failure_stage`（`Connect / SendRequest / ResponseHeaders / ErrorBodyRead / StreamFirstToken / StreamBody / PollTask / MediaDownload`）、`may_have_been_accepted: bool`、`emitted_output: bool`、`external_side_effect: bool`。一旦已收到确定性 4xx 响应头（`400/401/402/403/404/422`），即使后续错误体读超时（`ErrorBodyRead`），也固定保持确定性拒绝分类，绝不误判为可切备的 `first_token_timeout` | 为 `laser-api` 映射 `DrawAiError` 与 Phase 4 `moss-voice-providers` 切备判定提供统一真源 |
| 2 | **跨平台关思考参数（`thinking_off_params`）** | 阿里百炼及硅基流动 → `{"enable_thinking": false}`；火山方舟及智谱 → `{"thinking": {"type": "disabled"}}`；OpenRouter → `{"reasoning": {"enabled": false}}`；Gemini 兼容端点 → `2.5-flash` 用 `"none"`、`3/4` 代 Flash 用 `"minimal"`、其余用 `"low"`；OpenAI 官方 `gpt-5.1+` 用 `"none"`、初代 `gpt-5` 用 `"minimal"` | `draw_ai_cloud/text.rs`、`moss-voice-providers/src/openai.rs`、`frontend/src/voiceState/sections.js` |
| 3 | **`DialectCapabilityCache` 与重试策略注入** | **调用方显式传入各自重试预算**：画板文本保持硬上限 **2 次**，语音带联网搜索保持既有最多 **3 次**，视觉保持独立预算与 2048 token 放宽（不在抽离期暗改次数）。缓存键固定为 `(protocol, canonical_effective_url, model, request_mode, credential_revision)`，其中 `credential_revision` **统一由 `moss_ai_protocol::dialect::credential_fingerprint(api_key)` 单向派生（不使用账本内从 1 递增的 `key_revision`，防多供应商撞号）**（上限 256，覆盖 `openai.rs`、`text.rs`、`vision.rs` 以及 `models/probe.rs` + `builtin/models.rs` 探测写入口）。**四条缓存写规则**：① HTTP 200 同时混有 `error` 与 `choices` → 视为异常，**禁写缓存**；② SSE 半途失败/未正常结束 → **禁写缓存**；③ 合法纯工具调用（空文本 + 非空 `tool_calls`）→ **合法响应，允许写缓存**；④ 纯空正文且无工具调用 → **禁写缓存** | `draw_ai_cloud/text.rs`、`moss-voice-providers/src/{openai.rs,vision.rs}`、`moss-voice/src/models/probe.rs`、`moss-voice-host/src/builtin/models.rs` |
| 4 | **HTTP 200 内嵌错误检测（`detect_embedded_upstream_error`）** | 统一识别缺有效业务载荷时的三类伪 200 错误（非空 `error`/`/data/error`、非成功 `code` + 非空 `message`、`success == false`）；视觉场景先走 `looks_like_unsupported_image_error` 识别纯文本拒图 | `draw_ai_cloud.rs`、`vision.rs`、`dashscope.rs`、`feedback.rs` |
| 5 | **域名与路径前缀保留归一化（`normalize_endpoint`）** | 单一权威 `is_alibaba_compat_host` 与 `token-plan.*` 判定。**关键修正（保留中转路径前缀）**：百炼原生接口拼接只剥离尾部协议后缀（`/compatible-mode/v1`、`/v1`、`/chat/completions` 或具体子接口路径），**保留中转租户前缀**（例如 `https://relay.example/tenant-a/compatible-mode/v1` → `https://relay.example/tenant-a/api/v1/...`；官方裸域 `https://dashscope.aliyuncs.com` 自然得到 `https://dashscope.aliyuncs.com/api/v1/...`），既不破坏语音多租户中转路由，也对画板官方百炼保持零变化（在 `PR-02` 单独测试验证） | `draw_ai_cloud.rs`、`draw_ai_cloud/text.rs`、`openai.rs`、`dashscope.rs`、`moss-voice/src/models/{gateway,url}.rs` |
| 6 | **统一 HTTP 基线与无鉴权防 SSRF 媒体下载器（`safe_media_download`）** | 全部客户端统一 `User-Agent: moss/<CARGO_PKG_VERSION>`（显式修正 `dashscope.rs` 大写 `"MOSS/"` 与 `feedback.rs` 漏带）、`redirect::Policy::none()`、**付费生图客户端显式禁用 `reqwest` 自动传输重试**、本机回环客户端强制 `.no_proxy()`（同步补齐 `moss-voice-providers/src/openai.rs:198–209`）。媒体下载器提供 `blocking` 与 `async` 双封装：独立客户端**剥离全部鉴权头**（`Authorization`、`x-goog-api-key`、`x-api-key`、`Cookie` 等）、`.no_proxy()`、禁重定向、DNS 超时解析后校验**全部**返回 IP 为公网单播（IPv6 严格 `2000::/3` 白名单，对齐修正 `dashscope.rs` 黑名单漂移）并用 `.resolve_to_addrs` 锁 IP、共享总 `deadline`、返回 `Vec<u8>`（≤ 20 MiB，不做图片解码） | `draw_ai_cloud/download.rs`、`moss-voice-providers/src/dashscope.rs::download_fallback_audio`、`feedback.rs` |

### 4.2 新增生图协议 ①：Chat 多模态出图与 Google Gemini 原生 `generateContent`

> [!CAUTION]
> **严禁单次付费调用失败后自动切换另一种生图协议重发**，防止双倍扣费。付费生图路径全部禁用 `reqwest` 底层自动连接重试。

1. **子通道 1A：Chat 多模态出图（`POST <base_url>/chat/completions` + `modalities: ["image", "text"]`）**
   - **触发路由**：按**端点支持信息**与显式方言配置（`ImageApiDialect::{Auto, ImagesEndpoint, ChatMultimodal}`）分流：`openrouter` 仅当模型声明支持对应端点时路由；`local_gateway` 的 Magpie `kind=image` 模型走 `ImagesEndpoint`；`openai_compat` / 中转下对明确仅支持 Chat 多模态出图的模型（或用户显式选 `ChatMultimodal`）走 `/chat/completions`。
   - **安全与响应提取硬约束**：
     - **保留 `safety.md:173` 与 `images.rs:227–235` 的 OpenRouter 仅收内联图片禁令**：OpenRouter 响应只接受内联 `data:image/...;base64,` 或 `b64_json`，**绝不拉取 OpenRouter 返回的外部 HTTP/HTTPS 链接**；
     - **Markdown 外链提取默认关闭**：从 `choices[0].message.images[]`、`choices[0].message.content[]`（`type == "image_url" | "image"`）及 Markdown 字符串提取图片时，**默认仅接受内联 Base64（`data:image/<fmt>;base64,...`）**，禁止默认跟随 Markdown 中的任意 `https://` 外链（消除模型提示注入引发的外链追踪与数据外发风险）；仅当经批准的兼容网关明确返回结构化图片 URL 字段时，才移交 §4.1 第 6 项无鉴权防 SSRF 下载器拉取单张图片；
     - 协议层仅做有界 Base64 解码（≤ 20 MiB）并校验 MIME 与文件魔数，返回 `Vec<u8>` 给 `laser-api`，再由 `laser-api` 调 `laser_core::craft_post::decode_limited` 校验最大长边并灰度化清洗。
2. **子通道 1B：Google Gemini 原生协议族（`protocol = gemini_native`，默认 `https://generativelanguage.googleapis.com`）**
   - **请求头鉴权与路径安全红线**：API Key 一律通过 `x-goog-api-key: <api_key>` 请求头传递，**URL 永不包含 API Key**（允许模型列表分页使用标准 `?pageToken=...` 查询参数，最多 5 页，并剥离返回 `name` 的 `"models/"` 前缀）；拼接 `/v1beta/models/{model_id}:generateContent` 前，剥离可选前导 `"models/"` 并**强制校验 `model_id` 仅含 ASCII `[A-Za-z0-9_.-]` 且不含 `..`、`/`、`:`**，防止同源路径穿越或 `:action` 注入。
   - **比例表与单参考图约束**：
     - 使用**独立维护的 Gemini 支持比例表**（如 `1:1`、`2:3`、`3:2`、`3:4`、`4:3`、`4:5`、`5:4`、`9:16`、`16:9`、`21:9`，按具体模型版本约束），**不直接复用**含 `1:2` / `9:21` 的 OpenRouter `nearest_aspect_ratio`；并优先选择匹配 `craft_post::decode_limited` 最大长边限制的分辨率，避免超宽高清图被解码阶段拒绝；
     - **首版明确仅支持单张参考图改图**（对齐 `laser-contracts/src/draw_ai.rs:713–726` 与 `api-contracts.md:387`；多图参考待后续独立契约版本再定义数组、总像素与逐图授权）。
   - **严格终止状态与思考图过滤**：
     - 先查 `promptFeedback.blockReason` 与 `candidates[0].finishReason`：命中 `SAFETY`、`IMAGE_SAFETY`、`PROHIBITED_CONTENT`、`IMAGE_PROHIBITED_CONTENT`、`RECITATION`、`NO_IMAGE`、`IMAGE_OTHER` 等非正常终止原因时直接返回明确中文业务错误；
     - 遍历 `candidates[0].content.parts[]` 时**必须跳过 `part.thought == true` 的中间思考图片**，仅取最终正式输出中的 `inlineData`（兼容 `inline_data`），校验允许 MIME（`image/png`、`image/jpeg`、`image/webp`）、文件魔数与 ≤ 20 MiB 上限后，将受限原始字节交给 `laser-api` 调 `craft_post::decode_limited` 解码清洗；
     - 同一 `gemini_native` 供应商设 `responseModalities: ["TEXT"]` 即可驱动画板 `simple_svg` 与 `ai-parse-instruction`。

### 4.3 新增生图协议 ②：百炼明确版本异步任务、HTTP 连接槽隔离与可中断取消

#### 按「确切模型版本 × 操作」显式分流（修正万相 2.6 vs 2.5 协议）

对照阿里云百炼文生图 V2 与万相图像编辑官方规范，**绝不对未知 `wan*` / `flux*` 模型盲目套用同一异步端点**，而是按确切模型版本与操作建表映射：

| 模型版本族 | 支持操作 | 请求模式与路径（保留中转前缀 `<prefix>`） | 请求体输入结构 | 成功结果提取路径 | 尺寸与约束 |
| --- | --- | --- | --- | --- | --- |
| `qwen-image*` | 文生图 | 同步 `POST <prefix>/api/v1/services/aigc/multimodal-generation/generation` | 既有 `input.messages` | 既有 `output.choices[].message.content[].image` | 沿用现有同步通道 |
| `qwen-image-edit*` | 参考改图 | 同步 `POST <prefix>/api/v1/services/aigc/multimodal-generation/generation` | 既有 `input.messages`（含参考图） | 同上 | 沿用现有同步通道 |
| `wan2.6-t2i` | **仅文生图**（禁止用于改图） | 异步（头 `X-DashScope-Async: enable`）`POST <prefix>/api/v1/services/aigc/image-generation/generation` | `input.messages`（图文消息格式） | `output.choices[].message.content[].image` | 按阿里云百炼官方推荐比例表选尺寸（`1280*1280`、`1472*1104`、`1104*1472`、`1696*960`、`960*1696`，**不硬编码 `1024*1024`**） |
| `wan2.5-t2i-preview`、`wanx2.1-t2i-*` | **仅文生图**（禁止用于改图） | 异步（头 `X-DashScope-Async: enable`）`POST <prefix>/api/v1/services/aigc/text2image/image-synthesis` | `input.prompt` | `output.results[].url` | 按两版本共同合法交集映射（`1024*1024`、`1280*960`、`960*1280`、`1280*720`、`720*1280`；满足 `wan2.5-t2i-preview` 总像素 `[768*768, 1440*1440]` 与 `wanx2.1-t2i-*` 单边 `[512, 1440]`） |
| 官方明确支持异步编辑的万相编辑模型（仅 `wanx2.1-imageedit*`） | 参考改图 | 异步（头 `X-DashScope-Async: enable`）官方指定编辑端点与对应 `function` / 图像输入字段 | 按官方编辑模型字段构造 | 对应 `output.results[].url` | 文生图模型（`wan2.6-t2i` / `wan2.5-t2i-preview`）**若用于改图直接拒绝并提示换用编辑模型**；未单独适配请求体的 `wan2.5-i2i-preview` 同样拒绝 |
| 未知 `wan*` / `flux*` | — | **禁止自动盲猜端点** | — | — | 需在模型条目显式指定已支持的异步方言，否则报错提示未适配协议 |

#### 轮询状态机异常矩阵与防双扣费铁律

1. **`task_id` 白名单与回包一致性**：提交后严格校验 `output.task_id` 长度 `1..=128` 且仅含 `[A-Za-z0-9_-]`；每次 `GET <prefix>/api/v1/tasks/{task_id}` 必须复核回包 `output.task_id == submitted_task_id`（不一致按 `502` 中止）。
2. **终态与异常穷举**：`PENDING` / `RUNNING` 按 `1.0s → 1.5s → 2.0s` 退避继续轮询；`SUCCEEDED` 若缺少有效图片链接或图片下载失败直接报错中止；`FAILED` / `CANCELED` / `UNKNOWN` / 任务过期 / 地域不匹配立即中止并返回脱敏业务原因。
3. **只查不重发**：一旦 `POST` 提交可能已被上游受理，后续轮询遇瞬时网络抖动或 5xx 时，**只能在共享 90 秒总 `deadline` 内继续查询同一个 `task_id`，严禁再次 `POST` 提交**（保证整个请求生命周期付费提交次数 **严格 ≤ 1 次**）。

#### HTTP 连接槽隔离与真正可中断的异步取消架构

现行 `crates/laser-api/src/server.rs:38–48,104–108,125–128` 共有 64 个 HTTP 连接槽（非回环最多占 56 个，剩余 8 个由**全部回环 HTTP 请求共用，并非急停独享**），且普通同步请求在执行期间全程占用 `ConnPermit`。如果生图、测连或拉模型列表阻塞长达 90 秒，多个回环请求就能把 8 个回环名额耗尽并拖慢急停与机床控制；同时仅靠阻塞 HTTP 客户端每 150 ms 轮询布尔标志，在 DNS 解析、建连或读包阻塞时根本无法在 200 ms 内释放。

因此沿用 `server.rs:72–103` 已经验证的 SSE / 摄像头连接剥离模式，并利用 `laser-api` 已有的 `tokio` 运行时重构慢 AI 通道：

```mermaid
sequenceDiagram
    participant UI as 创作画板前端
    participant Http as laser-api HTTP 接入 (ConnPermit 64 槽)
    participant Slow as 慢 AI 有界许可 + TaskRegistry (Tokio 异步任务)
    participant Proto as moss-ai-protocol (async 传输 + AsyncTaskPoller)
    participant Cloud as 百炼 / 异步生图上游
    participant CDN as 临时对象存储 (OSS/CDN)

    UI->>Http: POST /api/draw/ai-generate (携带 request_id, deadline = now + 90s)
    Http->>Slow: 鉴权 + 校验 + 非阻塞抢占 draw_ai_image(1) 许可 + 登记 (caller, request_id, task_gen, CancelToken)
    Note over Http: 登记完成后立即 drop(ConnPermit) 归还普通 HTTP 连接槽，绝不挤占回环控制与急停名额
    Slow->>Proto: tokio::select! 监听 CancelToken / Shutdown / TCP 断连 / 90s deadline
    Proto->>Cloud: 异步 POST 提交 (禁 reqwest 自动重试, X-DashScope-Async: enable)
    Cloud-->>Proto: 200 OK {"output": {"task_id": "t_123", "task_status": "PENDING"}}
    loop 异步可中断轮询 (1.0s -> 1.5s -> 2.0s，同时校验回包 task_id 一致)
        Proto->>Cloud: 异步 GET /api/v1/tasks/{task_id}
        Cloud-->>Proto: 200 OK {"output": {"task_status": "RUNNING" | "SUCCEEDED"}}
    end
    Proto->>CDN: 独立无鉴权防 SSRF 异步下载 (剥离全部鉴权头 / no_proxy / 禁重定向 / 公网 IP 锁定 / 共享 deadline)
    CDN-->>Proto: 200 OK 受限原始字节 Vec<u8> (<= 20 MiB)
    Proto-->>Slow: BoundedImageBytes (Vec<u8>)
    Slow->>Slow: laser-api 调 laser_core::craft_post::decode_limited + 灰度清洗 (仍在 laser-api，不进 Rank 0)
    Slow-->>UI: 200 OK DrawAiGenerateResult (任务退出时 Drop 释放 draw_ai_image 许可)
```

五条运行时硬约束：
1. **独立有界许可 + 零无界队列**：按慢操作类型拆设非阻塞有界许可（`draw_ai_image = 1`、`draw_ai_text = 2`、`provider_admin_probe = 2`），满额立即返回 `429 / 503`，**禁止任何无界排队**；`POST /api/safe-action`（急停）、状态查询与 `POST /api/draw/ai-cancel` 永远不进入慢许可池。
2. **立即归还 `ConnPermit` 并桥接可中断异步执行**：沿用 `server.rs:72–103` 的 `try_prepare_*` 模式，在连接接入层完成快速鉴权、请求体校验、慢许可抢占与取消句柄登记后，立即 `drop(permit.take())` 归还普通 HTTP 连接许可；随后将底层网络请求、轮询与下载交由 `laser-api` 现有 `tokio` 运行时以 `tokio::select!` 异步执行，完成后将同步 HTTP 响应写回原 TCP 流，对外保持 100% 既有同步 HTTP 契约。
3. **必选取消接口 `POST /api/draw/ai-cancel`**：绑定 `(caller_identity, request_id, task_generation)`（`request_id` 为不可预测随机串；仅允许发起该任务的同一调用方取消自己的在途任务，跨调用方返回 403），完整处理三类边界：① **先取消后登记**（短期有界取消墓碑表立即命中）；② **重复取消**（幂等 200）；③ **旧任务迟到取消**（`task_generation` / `request_id` 不匹配绝不影响已启动的新任务）。
4. **明确区分“取消已受理”与“底层 I/O 已停止”**：
   - `POST /api/draw/ai-cancel` 触发 `CancellationToken` 并在 **≤ 50 ms** 内返回“取消已受理”；
   - 底层异步 `reqwest` / DNS / 定时器由 `tokio::select!` 在 **≤ 200 ms** 内取消丢弃（同时监听客户端 TCP 断连与 `ShutdownCoordinator`）；
   - **`draw_ai_image` 忙锁仅在旧异步任务真正退出、确认不再有出站写入时由 `Drop` 释放**，严禁提前清锁放行第二个付费请求（前端提示：“已取消等待，云端已受理的异步生图可能仍计费”）。
5. **真实 TCP 压测验收**：不依赖 `dispatch_json` 内存直调；通过真实 TCP 监听 + 模拟慢上游验证慢生图/测连期间普通 HTTP 连接许可及时归还、回环余量不受挤占、`/api/safe-action` 急停在既定时限内响应、取消/断连/停机可靠终止在途 I/O。

### 4.4 本机聚合网关直连支持（`local_gateway`）与 SSRF 硬边界

| 预设标识 | 代表软件 | 默认 `base_url` | 密钥要求 (`key_requirement`) | 专属适配行为 |
| --- | --- | --- | --- | --- |
| `magpie` | `yetone/magpie` 本机轻量 AI 网关 | `http://127.0.0.1:3425/v1` | `optional`（`authorization_bearer`） | 主列表 `/v1/models` + 生图模型显式查 `/v1/models?kind=image`（走 `/v1/images/generations`）；强制 `.no_proxy()` |
| `ollama` | Ollama 本地大模型运行时 | `http://127.0.0.1:11434/v1` | `optional`（`authorization_bearer`） | 自动联动同源 `POST /api/show` 读取原生 `capabilities`；语音首字超时放宽至 30 秒容忍冷启动 |
| `one_api` | One-API / New-API / LiteLLM 本机网关 | `http://127.0.0.1:3000/v1` | `required`（回环地址下允许切 `optional`） | 支持分页 `/v1/models`（`has_more` + `last_id`）、标准 Images 与显式 Chat 多模态 |

> [!CAUTION]
> **本机回环放行与不可信媒体下载 SSRF 安全硬边界**：
> 1. **统一回环口径（含 IPv6 `[::1]`）**：`moss-ai-protocol`、`laser-contracts/src/draw_ai.rs` 与媒体下载器统一支持 `http://127.0.0.1:<port>`、`http://localhost:<port>`、`http://[::1]:<port>`（远端一律强制 `https://`）；遇到 `localhost` 时，**先 DNS 解析并核验返回的全部 IP 均为回环地址，再用 `.resolve_to_addrs` 锁定连接地址**，防止 hosts 劫持或 DNS 重绑定；所有回环客户端（包括 `moss-voice-providers/src/openai.rs:198–209`）强制 `.no_proxy()` + `redirect::Policy::none()`。
> 2. **动态自环端口实时拦截**：禁止指向 MOSS 自身 HTTP `actual_port` 与内置语音服务实际监听端口（`moss-voice/src/settings.rs:44–50`、`lifecycle.rs:1315–1319,1949` 端口可动态变化）——**不仅在保存时检查，更在每次发网前按当前真实监听端口集合实时复核**。
> 3. **模型返回图片 URL 下载侧严格收紧**：
>    - 内联 `b64_json` / `data:image/...;base64,` 直接内存解码，零网络请求；
>    - 透传公网链接（仅限允许外链的非 OpenRouter 兼容协议）：强制 `https://`、全部解析 IP 为 `public_ip`、剥离全部鉴权头（含 `Authorization`、`x-goog-api-key`、`x-api-key`、`Cookie`）、`.no_proxy()`、禁重定向；
>    - 本机网关自托管回环文件链接：仅当 `download_url.origin() == configured_base_url.origin()` **且路径命中经批准的静态文件前缀白名单**（规范化后不含 `..` 且位于 `/files/`、`/images/`、`/outputs/`、`/v1/files/`，无任意管理接口路径）时才放行；指向本机其他端口或非文件接口的 URL 一律按 `DrawAiInvalidOutput` 拦截。

---

## 5. 可选主备兜底（Failover）、整轮状态机与热替换竞态防护

### 5.1 单层主备兜底范围与整轮不可逆状态机

将既有 `moss-voice-server` 单层备用大模型机制推广为**显式可选的 `fallback: Option<FallbackSlotRef>`**（主 → 备最多切换 **1 次**），**首版严格限定仅对无状态文本槽 `voice_llm` 与 `draw_text` 开放**（移除语音 ASR / TTS 与付费生图 `draw_image` 的自动切备，不与 Colab T4 临时接管叠加形成多层切备）。

#### 语音整轮不可逆状态机（`TurnFailoverLedger`）

由于 `crates/moss-voice-server/src/conversation/turn_answer.rs:577–924` 在单次用户语音轮次内可能发起多轮大模型请求（首轮产出工具调用 → 执行工具 → 二轮携工具结果续答），仅凭“单次 HTTP 调用尚未吐字”不足以保证零副作用。必须在整个 **`Turn` 生命周期**维护不可逆台账 `TurnFailoverLedger`：

- `had_images: bool`（本轮任意时刻携带过照片/视觉图像）
- `emitted_any_delta: bool`（已发出任意文本、思考或工具调用增量）
- `tool_executed: bool`（本轮已进入或完成任意工具执行）
- `web_search_billed: bool`（已提交可能计费的原生联网搜索请求）
- `fallback_used: bool`（本轮已切过 1 次备用）
- `cancelled_or_superseded: bool`（已取消、被用户插话替代或已被 `TurnGate` 放弃）

**铁律**：只要上述 6 项标志有**任意一项为 `true`**，本轮剩余阶段**永久禁止切备或重放**；即使工具执行后的第 2 次模型请求在首字前超时，也直接报错收尾，**备用模型收到 0 次请求**。

| 故障/场景类型 | 是否允许切备用槽 | 工程依据与强约束 |
| --- | --- | --- |
| TCP 建连失败 / 连接被拒绝（如本机 Magpie / Ollama 未启动） | **允许**（仅当 `TurnFailoverLedger` 全为 `false`） | 本地模型转云端备用时，配置阶段必须经用户显式确认外发范围（告知对话历史文本与工具结果将发往该云端供应商，且仍绝不外发照片） |
| 明确上游 **HTTP `429` 或 `5xx`（`500/502/503/504`）** 且 `TurnFailoverLedger` 全为 `false` | **允许** | 依赖 Phase 1 结构化 `UpstreamError.raw_status` 精确判定，不凭模糊字符串或面向用户的 502 反推 |
| 无状态首字超时（`failure_stage == StreamFirstToken`）且 `TurnFailoverLedger` 全为 `false` | **允许** | `draw_text` 主槽切参重试与切备**共用 `safety.md:173` 的 2 次总请求与同一时间预算**（主槽若已重发 1 次，则不再切备第 3 次） |
| **HTTP `400 / 401 / 402 / 403 / 404 / 422`**（**即便错误正文读取随后超时**）或 HTTP 200 内嵌参数/鉴权/风控错误 | **严禁切备** | 一旦 `raw_status` 命中确定性拒绝，即使 `failure_stage == ErrorBodyRead` 超时也保持确定性错误（同步更新历史 `openai/tests.rs:1593–1628` 期望），**备用请求严格 0 次** |
| **已发出的付费生图 / 改图请求（`draw_image`）超时、断流或轮询失败** | **严禁重发或切备** | `draw_image` 拒绝配置 `fallback`；付费提交上限恒为 1 次 |
| **含图轮次（`had_images == true` / `voice_vision`）** | **严禁降级纯文本或跨源切备** | 绝不静默降级纯文本胡编，绝不把 `VisionPhotos` 未经授权发往备用供应商；本地视觉失败绝不静默上云 |
| **已吐出任意增量、已执行工具或已触发计费搜索** | **严禁重放** | 杜绝重复播报与重复工具副作用；备用模型若启用原生联网搜索，仍必须独立经过 `TurnGate`（`Turn::wait_release`） |

### 5.2 语音热替换与 `vision_auth_generation` 单调代次防照片回写竞态

仅在 `replace_pipeline` 时调用一次 `clear_all()` 无法阻止“已出发的旧视觉请求在切模型之后才返回并把旧照片写回 `VisionPhotos` / `pending_messages` / 个人历史”的并发竞态：

```mermaid
sequenceDiagram
    participant V as 旧视觉请求 (gen=1)
    participant R as 账本与热同步 (gen 1->2)
    participant S as 语音会话 (当前 gen=2)
    participant N as 新对话模型 (gen=2)

    V->>V: 带着 vision_auth_generation = 1 开始处理照片
    R->>S: 切换对话模型/换密/撤销留图授权，递增 vision_auth_generation = 2 并清空暂存图与历史图
    V-->>S: 旧视觉请求完成，尝试写入 VisionPhotos / pending_messages (携带 gen=1)
    Note over S: 写入前复核 gen(1) != current_gen(2) -> 直接丢弃旧照片，拒绝写入
    S->>N: 下一轮发网前再次复核所有附带图片 gen == 2 -> 新历史与新供应商收到旧照片 0 张
```

四条硬设计要求：
1. **统一单调代次 `vision_auth_generation: u64`**：覆盖四维授权上下文——**对话目标（provider/model/binding_scope）、视觉来源与目标、密钥版本 `key_revision`、留图授权 `keep_in_history`**。四者任一变化即单调加 1（永不回退复用，即便用户从 `A → B → A` 切回，旧请求也不会重新获得授权）。
2. **三点强制复核**：`32×32` 视觉能力探针、在途视觉处理、暂存 `VisionPhotos`、`pending_messages` 与个人历史图片提交全部携带 `vision_auth_generation`，在**写入前、消费提交前、发网前**三处逐一比对当前代次，不相等直接丢弃；视觉能力探针缓存（`Supports / TextOnly`）按 `(origin_kind, url, model, binding_scope, credential_fingerprint)` 隔离（同样采用实际密钥单向指纹），换账号/换密立即失效。
3. **版本化热同步与撤销即阻断（取代无参 `Fn()`）**：`RegistrySyncNotifier` 返回结构化结果并维护 `saved_registry_revision` vs `applied_voice_registry_revision`。当用户停用、删除供应商或撤销/清除密钥时，**即使新语音管线构建失败，也必须立即将受影响槽位标记为已撤销/失效并拒绝新轮次继续使用旧内存凭据**（在途轮次不腰斩，下一轮立刻按最新安全态拒绝并向界面报告同步失败原因）。
4. **旧 `voice_*` Tauri 命令绑定态行为明确化**：Phase 4 启用语音槽位绑定后，当某槽位处于 `RegistryRef` 时：① 读取接口返回显式 `binding_mode: "registry_ref"` 与只读摘要；② 旧保存命令不得暗中覆盖账本或激活配置（返回 `409 slot_bound_to_registry`）；③ 未保存草稿测连只测请求体传入的草稿，不修改已生效账本或旧库。

### 5.3 明确非目标与六条不可削弱的安全基线

#### 三项明确非目标（反模式排除）
1. **绝不在 MOSS 内建 HTTP 反向代理网关**：MOSS 只做模型客户端，不对外暴露 `/v1/chat/completions`；跨应用聚合直接用独立的 `yetone/magpie` / One-API 并经 `local_gateway` 接入。
2. **绝不触碰 OAuth 网页抓包、逆向 Cookie 登录或多账号号池轮询**：只支持正规 API Key 与受控本机回环连接。
3. **绝不做跨设备密钥云同步或内置充值计费**：所有密钥严格驻留本机 SQLite `app_secrets`。

#### 六条绝不削弱的安全基线
1. **严格桌面主窗口独占（对齐 `camera/mod.rs`）**：全部账本管理路由（完整账本 `GET`、单项增删改、测连、模型刷新、槽位绑定、旧配置导入与旧密钥清理）统一采用 **`require_ai_provider_desktop_only`**（对齐 `laser-api/src/camera/mod.rs:286–303`，仅放行已认证 `CallerContext::Desktop`；局域网一律 `403 lan_read_only`，未启用桌面会话的独立 `moss-host serve` 回环/启动窗口/语音/MCP/网关一律 `403 desktop_session_required`）。CLI 与局域网仅提供不含地址/密钥/目录的最小就绪态摘要（如 `GET /api/ai/readiness`）；若未来确需 CLI 管理，另行设计专属 CLI 认证方案。**全部 `/api/ai/providers*`、`/api/ai/slots*`、`/api/draw/ai-cancel` 路径在 `routes.rs` 与 `process_trace.rs` 鉴权前即整条排除过程记录**（针对带动态路径参数的 `/api/ai/providers/{id}` 与 `/api/ai/slots/{slot}`，在 `process_trace.rs` 将静态 `UNTRACED_ROUTES.contains` 扩展为前缀匹配函数，覆盖鉴权失败、畸形请求、`key_action.value`、取消令牌与上游异常），并配日志与诊断包敏感值扫描测试。
2. **各业务总开关独立且默认关闭**：账本填密钥或绑定槽位绝不自动开启 `draw_ai.enabled`、`voice.builtin_vision.enabled`、`llm_web_search`、`jev_filter_enabled` 或 `jev_enabled`。
3. **画板按用途四态就绪与外发授权不降级**：`/api/draw/ai-settings` 返回 `draw_image`、`draw_edit`、`draw_text` 各自的 `unconfigured | ready | disabled | invalid` 状态（完整支持双供应商与免密本地网关，未知供应商不静默选第一项）；旧 `POST /api/draw/ai-settings` 仍可切换总开关 `draw_ai.enabled`，但独立模式供应商/模型/密钥字段仅作用于 `LegacyStandalone`，绝不静默覆盖处于 `RegistryRef` 的画板槽位；`draw_text` 已配置但 `disabled | invalid` 时直接报错中止，**绝不映射成空 `svg_model` 绕过文本解析进入付费改图**；`RegistryRef` 改图强制校验完整 `expected_target`（含协议与租户路径）。
4. **严格反序列化与四态 Fail-Closed**：所有新 DTO 声明 `#[serde(deny_unknown_fields)]`；账本曾启用但损坏/缺失/悬空时一律阻断外发，绝不退回旧默认配置。
5. **语音抢跑闸门 `TurnGate` 不旁路**：主槽与备用槽的工具调用与原生联网搜索继续严格排在 `Turn::wait_release` 之后。
6. **激光出光门禁、急停与 64 KiB 请求体约束**：模型账本不触碰 `laser-device`；慢 AI 立即归还普通 HTTP 连接许可；所有账本修改接口采用**单项/增量端点**且仅使用既有 CORS 白名单方法（`GET / POST / PUT / DELETE`，无需放宽 `http.rs::CORS_ALLOW_METHODS`）：`POST /api/ai/providers`、`PUT /api/ai/providers/{id}`、`DELETE /api/ai/providers/{id}`、`POST /api/ai/providers/{id}/models/refresh`、`PUT / DELETE /api/ai/providers/{id}/models/{model_id}`、`PUT /api/ai/slots/{slot}`，确保每次提交体量远低于 `api-contracts.md:196` 的 **64 KiB** 上限，绝不整包提交 1000 条模型目录。

---

## 6. 分期实施路线图（Phase 1 → Phase 4）、PR 清单与硬性验收断言

> **唯一进度真源**：所有实施项统一在下表按 `PR-01`～`PR-12` 勾选追踪（状态约定：`[ ]` 待开始 / `[~]` 进行中 / `[x]` 已完成 / `[-]` 暂缓）；每个 PR 随实现同步交付对应测试与文档（遵循 `AGENTS.md` 同步规则），**不把行为与安全测试集中拖延到每期最后一个 PR**，**不在消费方未接通前提前开放槽位绑定**。

| 编号 | 阶段 | 收紧后的范围与随 PR 同步交付的必选验收项 | 状态 | 对应提交 |
| --- | --- | --- | :---: | --- |
| `PR-01` | Phase 1 | 登记并新建 Rank 0 `crates/moss-ai-protocol`（`default = []`）：纯协议类型（显式 `serde(rename)`）、URL 与 `CredentialBindingScope` 归一化（保留中转前缀）、结构化 `UpstreamError`、三级能力/端点纯函数；新增禁止 `laser-core/device/tools` 依赖该 crate 的机器检查，独立通过 4 种特征组合编译与纯函数单测 | `[x]` | `c049cefc`（复审收口 `3f991971`） |
| `PR-02` | Phase 1 | 分三批切换调用方（① 画板 `draw_ai_cloud` & `feedback.rs` → ② 语音 `openai.rs` / `vision.rs` / `dashscope.rs` / `models/{gateway,listing,url,probe}.rs` / `builtin/models.rs` → ③ 无鉴权防 SSRF 媒体下载）；**保留各调用方既有重试次数与中转路径前缀语义**，显式修正 UA 大小写与 IPv6 白名单漂移，每批以报文/次数/超时/缓存一致性测试验证 | `[x]` | `566ae892`（复审收口 `3f991971`） |
| `PR-03` | Phase 1 | `moss-host` 独立构建依赖树与 release 产物体积基线对比、双域 `DialectCapabilityCache` 键隔离与 4 类边缘响应缓存验证、同步 `architecture.md` / `CHANGELOG.md`、增量复审并 `--finish` 定锚 | `[x]` | `566ae892`（复审收口 `3f991971`） |
| `PR-04` | Phase 2 | `laser-runtime::provider_registry` 落地 SQLite 单一事务真源（`ai_registry_meta` / `ai_providers` / `ai_slots` + `app_secrets`）、统一锁顺序（含 `draw_ai_config_lock`）、`registry_revision` 乐观锁、四态 fail-closed、基于最终有效 URL 的 `CredentialBindingScope` 核验、只读旧配置导入预览（含 `LegacyVoiceProjection` 与真实 `moss-voice` 一致性测试；**严禁提前切换语音槽**）与崩溃/并发回归测试 | `[x]` | `69a72b5e`（复审收口 `6c241718`） |
| `PR-05` | Phase 2 | 接入严格桌面独占 `require_ai_provider_desktop_only` 的单项/增量 `/api/ai/providers*` & `/api/ai/slots*` 路由（整条排除 `ProcessTrace`）、CLI/LAN 最小 `/api/ai/readiness`、两步幂等导入确认、`local_gateway`（Magpie `kind=image` / Ollama `/api/show` / One-API + IPv6 `[::1]` + 动态自环口拦截 + 同源文件路径白名单）、画板双槽（`draw_image` / `draw_text`）与 `laser_feedback` 接入、独立 `KeyOwnership::Registry` 与真实认证/敏感值扫描测试 | `[x]` | `69a72b5e`（复审收口 `6c241718`） |
| `PR-06` | Phase 2 | 前端供应商账本界面（单项编辑保 < 64 KiB）、画板四态就绪与双槽绑定（**语音槽仅展示“待接入/仍走旧独立配置”，绝不显示已生效**）、`useDrawSelectionAiEdit.js` 禁用/失效 `draw_text` 直接报错不落付费改图、`RegistryRef` 强制 `expected_target` 改图授权、两窗口 409 冲突/导入幂等/降级再升级浏览器回归、同步文档与 `--finish` 定锚 | `[x]` | `69a72b5e`（复审收口 `6c241718`） |
| `PR-07` | Phase 3 | 落地 Chat 多模态出图（保 OpenRouter 仅内联、Markdown 外链默认关闭）与 `gemini_native`（`x-goog-api-key` 头鉴权、URL 永不含密钥、安全终止状态、`thought: true` 过滤、Gemini 专用比例表、单参考图、MIME/魔数/超长边校验、禁用 `reqwest` 自动传输重试、禁止失败后跨协议重发），Chat 与 Gemini 分批独立验收 | `[x]` | `d756b81b`（复审收口 `93871a15`） |
| `PR-08` | Phase 3 | 先落 `server.rs` 慢 AI 有界许可与 `ConnPermit` 即时归还 + 必选 `POST /api/draw/ai-cancel`（绑定 caller + `request_id` + `task_generation`）+ `tokio::select!` 可中断异步 I/O，再落按「确切模型版本 × 操作」建表的百炼异步协议（`wan2.6-t2i` vs `wan2.5-t2i-preview` vs 专用编辑模型、`task_id` 校验与回包核对、只查不重发）；**随 PR 交付真实 TCP 取消/断连/急停响应测试** | `[x]` | `d756b81b`（复审收口 `93871a15`） |
| `PR-09` | Phase 3 | 真实 TCP 并发压测、异步任务异常矩阵（`CANCELED` / `UNKNOWN` / 过期 / 成功无图 / 区域不匹配）、跨平台构建校验、同步 `api-contracts.md` / `safety.md` / `draw-ai-design.md` / `CHANGELOG.md`、增量复审并 `--finish` 定锚（真厂商密钥联调单独标 `unverified`） | `[x]` | `d756b81b`（复审收口 `93871a15`） |
| `PR-10` | Phase 4 | 分四批全量切换语音消费方（① 统一凭据解析覆盖 `conversation.rs` / `vision.rs` / `memory.rs` / `chain_test.rs` / `plugins.rs` / `voice_builtin.rs` 与来源优先级矩阵 → ② 旧 `voice_*` 命令绑定态兼容规则 → ③ 版本化 `RegistrySyncNotifier` 热换与撤销即阻断 → ④ 单调 `vision_auth_generation` 三点复核与探针缓存按账号隔离），全部接通后再开放语音 5 槽（`voice_llm` / `voice_vision` / `voice_tts` / `voice_asr` / `voice_jev`）界面绑定 | `[x]` | `4c64c6b8` |
| `PR-11` | Phase 4 | 仅对 `voice_llm` 与 `draw_text` 开放单层可选 `fallback`：落地 `TurnFailoverLedger` 整轮不可逆状态机、结构化确定性 4xx（含错误体超时）零切备、工具执行后零重放、含图轮零跨源/纯文本降级、`draw_text` 主备共享 2 次与时间预算、本地→云端外发同意、备用搜索过 `TurnGate`、Colab 接管不叠加切备，随 PR 交付全红线单测 | `[x]` | `4c64c6b8` |
| `PR-12` | Phase 4 | 完整状态与竞态回归矩阵（`A → B → A` 代次不复活、在途旧照片回写阻断、停用后热换失败即阻断新轮、Colab 接管/退出、降级再升级边界）、同步文档与 `CHANGELOG.md`、增量复审并 `--finish` 全量收口 | `[x]` | `4c64c6b8` |

### 十二条必选硬性负向断言（对应阶段 PR 门禁，缺一不可）

以下 12 条负向断言必须以自动化测试落地在对应 PR 中（禁止以“整体通过”模糊替代）：

| 编号 | 回归场景 | 必须观测到的确定性结果 | 落地 PR |
| :---: | --- | --- | :---: |
| `A01` | 仅篡改 `base_url`，保留原 `origin` / `binding_scope` 字段 | 外发 HTTP 请求 **0 次**（由最终有效 URL 重算拦死） | `PR-04` |
| `A02` | `Optional` 免密模式本机网关实际存有旧密钥，但 `binding_scope` 失配 | 携带凭据请求 **0 次** | `PR-04` |
| `A03` | 账本曾初始化启用，随后存储表损坏 / 槽位缺失 / 悬空引用 | 自动回退调用旧供应商请求 **0 次**（严格 fail-closed） | `PR-04` |
| `A04` | 生成导入预览 `preview_token` 后，旧密钥或旧配置发生变化再提交确认 | 返回 409 拒绝旧预览，数据库新增供应商 **0 条** | `PR-05` |
| `A05` | SQLite 事务提交中或提交后进程异常退出（注入崩溃/写失败） | 重启后无半提交状态、无旧配置配新密钥；不一致快照一律拒绝外发 | `PR-04` |
| `A06` | 用户已确认画板改图，随后同源下修改租户路径或协议再提交 `ai-edit` | 图片上传请求 **0 次**（返回 409 要求重新确认） | `PR-05`/`PR-06` |
| `A07` | 收到 HTTP 400 响应头后错误体读取卡死超时 | 备用模型请求 **0 次**（保持确定性拒绝，不误判首字超时） | `PR-01`/`PR-11` |
| `A08` | 语音同一轮次首轮已执行工具，第 2 次模型请求首字前超时 | 备用模型请求 **0 次**（整轮不可逆） | `PR-11` |
| `A09` | 异步生图 `POST` 提交成功，随后轮询超时或图片下载失败 | 付费 `POST` 提交总计严格 **1 次**（绝不重发或切协议） | `PR-08` |
| `A10` | 旧生图任务的 `POST /api/draw/ai-cancel` 晚于新任务启动后到达 | 新任务不受任何影响（`request_id` + `task_generation` 隔离） | `PR-08` |
| `A11` | 语音换密/切槽后，先前已发出的旧视觉请求才完成返回（含 `A → B → A`） | 新对话历史与新供应商获得旧照片 **0 张** | `PR-10`/`PR-12` |
| `A12` | 慢模型生图/测连期间经真实 TCP 并发打入控制与急停请求 | 普通 HTTP 连接许可及时归还，回环控制/急停在既定时限内响应 | `PR-08`/`PR-09` |

---

### 分期文件清单与关键验收细则

#### Phase 1（`PR-01`～`PR-03`）：Rank 0 公共协议层与双域方言收口
- **涉及 crate / 文件**：
  - 登记与边界：`scripts/check-crate-layers.mjs`（新增 `"moss-ai-protocol": { rank: 0 }` 与 `laser-core/device/tools` 禁止依赖规则）、`scripts/tests/crate-layers.test.mjs`、根 `Cargo.toml`、`crates/moss-ai-protocol/`（`default = []`，可选 `blocking` / `async` 特性）；
  - 激光域：`crates/laser-api/Cargo.toml`、`crates/laser-api/src/draw_ai_cloud.rs`、`crates/laser-api/src/draw_ai_cloud/{text,download}.rs`、`crates/laser-api/src/feedback.rs`；
  - 语音域：`crates/moss-voice/Cargo.toml`、`crates/moss-voice/src/models/{gateway,listing,url,probe}.rs`、`crates/moss-voice-providers/Cargo.toml`、`crates/moss-voice-providers/src/{openai,vision,dashscope}.rs`、`crates/moss-voice-host/src/builtin/models.rs`；
  - 文档同步：`docs/developer/architecture.md`、`CHANGELOG.md`。
- **对外契约影响**：零对外路由/配置结构变更；仅显式修复 `dashscope.rs` UA 大小写与 IPv6 公网白名单漂移。
- **验收要点**：4 种特征组合独立编译通过；`moss-host` 单独构建依赖树与体积基线留档；双域原有请求报文、重试次数（画板 2 次、语音联网搜索 3 次、视觉独立预算）、中转路径前缀保留与缓存 4 类边界单测全绿。

#### Phase 2（`PR-04`～`PR-06`）：SQLite 单一事务账本、桌面独占门禁与画板/`laser_feedback` 接入
- **涉及 crate / 文件**：
  - 存储与门禁：`crates/moss-ai-protocol/src/registry.rs`、`crates/laser-runtime/src/{lib.rs,provider_registry.rs,jev_feedback.rs}`、`crates/laser-runtime/src/db/`（账本表迁移与事务）；
  - 路由与画板：`crates/laser-contracts/src/draw_ai.rs`（`DrawAiChannelReadiness`、强制 `expected_target`、`[::1]` 回环对齐）、`crates/laser-api/src/{lib.rs,routes.rs,routes/system.rs,access.rs,process_trace.rs,draw_ai_cloud.rs}`；
  - 前端：`frontend/src/aiProviders.js`、供应商账本面板组件、`frontend/src/components/draw/{DrawAiSettingsPanel.jsx,useDrawSelectionAiEdit.js}`；
  - 文档同步：`docs/developer/{api-contracts.md,safety.md,frontend-behavior.md}`、`CHANGELOG.md`。
- **对外契约影响**：新增桌面独占单项/增量管理路由（`GET / POST /api/ai/providers`、`PUT / DELETE /api/ai/providers/{id}`、`POST /api/ai/providers/test`、`POST /api/ai/providers/{id}/models/refresh`、`PUT / DELETE /api/ai/providers/{id}/models/{model_id}`、`PUT /api/ai/slots/{slot}`、`POST /api/ai/providers/import-legacy`）与最小非敏感 `GET /api/ai/readiness`；画板 `/api/draw/ai-settings` 扩展四态就绪字段；既有独立模式与 `/api/jev/*` 保持向前兼容（`Registry` 密钥绝不可被旧接口回读/掩码/镜像）。
- **验收要点**：完成断言 `A01`～`A06`；真实认证矩阵（Desktop / LAN / 未启桌面回环 / 语音 / MCP）与 `ProcessTrace`/`app_log`/`diagnostics_bundle` 零密钥泄漏扫描通过；本机实连 Magpie / Ollama 核验标 `unverified` 待实测。

#### Phase 3（`PR-07`～`PR-09`）：Chat 多模态、Gemini 原生、明确版本百炼异步与真实 TCP 连接隔离
- **涉及 crate / 文件**：
  - `crates/moss-ai-protocol/src/image_{chat,gemini,async_task}.rs`；
  - `crates/laser-contracts/src/draw_ai.rs`、`crates/laser-api/src/{server.rs,draw_ai_cloud.rs,draw_ai_cloud/images.rs,routes/workflow.rs}`（慢 AI 连接许可剥离 + 必选 `POST /api/draw/ai-cancel` + 异步可中断任务）；
  - `frontend/src/{drawAiGenerate.js,components/draw/DrawAiSettingsPanel.jsx,components/draw/AiGenerateModal.jsx}`；
  - 文档同步：`docs/developer/{api-contracts.md,safety.md}`、`docs/integration/draw-ai-design.md`、`CHANGELOG.md`。
- **验收要点**：完成断言 `A09`、`A10`、`A12`；Chat 与 Gemini 分别通过回环桩验证；真实 TCP 压测下慢请求不挤占急停与控制时限；真实厂商密钥联调（Google Gemini / 阿里云百炼 `wan2.6-t2i`）保持标记 `unverified` 待用户授权实测。

#### Phase 4（`PR-10`～`PR-12`）：语音全消费方热替换、代次防回写与无状态文本单层切备
- **涉及 crate / 文件**：
  - 宿主与语音消费方：`crates/laser-host/src/`（`RegistrySyncNotifier` 接口）、`apps/desktop/src-tauri/src/{lib.rs,voice_builtin.rs}`、`crates/moss-voice-host/src/builtin/{conversation,lifecycle,vision,memory,chain_test,plugins}.rs`、`crates/moss-voice-server/src/{lib.rs,vision.rs,session/turn.rs,conversation/service.rs,conversation/turn_llm.rs,conversation/turn_answer.rs}`；
  - 画板文本切备：`crates/laser-api/src/draw_ai_cloud.rs`、`crates/laser-api/src/draw_ai_cloud/text.rs`；
  - 前端：语音中心槽位绑定与单层备用选择器（`voice_llm` / `draw_text`）；
  - 文档同步：`docs/developer/{api-contracts.md,safety.md}`、`CHANGELOG.md`。
- **验收要点**：完成断言 `A07`、`A08`、`A11` 与全矩阵（`A → B → A`、停用后热换失败阻断、Colab 接管与退出、降级再升级）；通过 `node scripts/verify.mjs --finish` 全绿收口。

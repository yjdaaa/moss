# 统一模型供应商账本、能力标签与多协议适配规划

> **状态**：架构规划文档（2026-12-16 基于工作区源码实盘梳理，指导后续 Phase 1 → Phase 4 分期增量施工；当前尚未改动业务代码）。关联文档：[`docs/developer/architecture.md`](../developer/architecture.md) §2、[`docs/developer/safety.md`](../developer/safety.md) §4.11～§4.12、[`docs/developer/api-contracts.md`](../developer/api-contracts.md) §3.2b / NV12、[`docs/integration/draw-ai-design.md`](draw-ai-design.md)。

本文解决 MOSS 随着内置语音、小智看图、加工反馈 Jev 与创作画板 AI 陆续落地后出现的**多处重复配密钥、双域各自维护 HTTP 方言与 SSRF 下载逻辑、新模型能力靠手猜、主流多模态/异步生图协议缺口**四类工程问题。整体吸收 Kettu、Cherry Studio、Magpie（`yetone/magpie`）与 LiteLLM 的成熟经验，在不打破激光域与语音域分层隔离、不削弱既有安全门禁、不破坏存量用户配置的前提下给出可直接排期施工的落地方案。

---

## 1. 现状痛点与分层架构定位

### 1.1 当前分散的 5 处模型/密钥配置

同一家云端服务商（例如用户只有一个 OpenRouter 或阿里云百炼按量付费账号），目前在 MOSS 内按功能模块拆成了 **5 套彼此孤立或靠特判桥接的配置结构与 `app_secrets` 密钥槽**：

| 序号 | 业务入口 | `settings.json` 落盘路径与核心符号 | SQLite `app_secrets` 键名与读取位置 | 现状痛点 |
| --- | --- | --- | --- | --- |
| 1 | **内置语音三分区云端模型**（对话 LLM / 识别 ASR / 合成 TTS） | `voice.builtin_models`：`crates/moss-voice/src/settings/providers.rs` 中的 `BuiltinModels`、`CloudProviderProfile`、`BuiltinProvider`；前端表单 `frontend/src/voiceState/sections.js`（`SECTIONS`） | `voice.{llm,asr,tts}.main`（`crates/moss-voice/src/settings/local.rs::builtin_secret_name`）、`voice.{llm,asr,tts}.profile.<id>`（`builtin_profile_secret_name`）、`voice.tts.key_origin.<id>`（`tts_profile_key_origin_secret_name`） | 同一个百炼或硅基流动账号同时跑 LLM、ASR、TTS 时，要在三个分区重复维护三份 `profiles` 与三把密钥 |
| 2 | **小智拍照视觉理解**（NV12） | `voice.builtin_vision`：`crates/moss-voice/src/settings/vision_jev.rs` 中的 `BuiltinVision`、`VisionCloudProfile`、`VisionSource`；装配位于 `crates/moss-voice-host/src/builtin/vision.rs` | `voice.vision.main`、`voice.vision.profile.<id>`（`vision_profile_secret_name`）；复用仅靠 `use_dialog_llm` / `VisionSource::{Auto, DialogLlm}` 硬绑当前 `voice.llm.main` | 只能硬继承“当前激活对话大模型”，不能引用账本里已保存但未设为对话主模型的另一家多模态供应商 |
| 3 | **创作画板 AI**（生图 / 改图 / 几何标牌 SVG / 一句话指令解析） | `draw_ai`：`crates/laser-contracts/src/draw_ai.rs` 中的 `DrawAiSettings`、`DrawAiProviderKind`，读写位于 `crates/laser-api/src/draw_ai_cloud.rs`（`SETTINGS_KEY`）；前端 `frontend/src/drawAiGenerate.js`（`DRAW_AI_PROVIDERS`）与 `frontend/src/components/draw/DrawAiSettingsPanel.jsx` | `draw_ai_api_key`（`draw_ai_cloud.rs::DRAW_AI_API_KEY_SECRET`） | 仅支持单供应商单密钥（切换协议即清空模型并强制删/换密钥）；语音中心已填好的 OpenRouter 或百炼密钥无法给画板复用 |
| 4 | **Jev 决策与激光加工反馈调参** | 拆散在顶层 `jev_enabled`、`voice.builtin_local.{jev_filter_enabled, jev_model}`（`crates/moss-voice/src/settings/local.rs`）与 `voice.builtin_jev`（`vision_jev.rs::BuiltinJevCloud` / `JevCloudProfile`），由 `crates/laser-runtime/src/jev_feedback.rs::resolve_jev_feedback_config_in_runtime_dir` 跨段拼装 | `jev_api_key`（`JEV_API_KEY_SECRET`）与 `voice.jev.profile.<id>`（`jev_profile_secret_name`） | `crates/laser-api/src/routes/system.rs` 需做双写镜像同步，`jev_feedback.rs` 专写了 `find_reusable_openrouter_llm_key` 跨槽扫描 `voice.llm.*` 来嗅探官方 OpenRouter 密钥 |
| 5 | **Colab T4 远程自建联动**（n80） | `voice.builtin_colab`：`crates/moss-voice/src/colab.rs` 中的 `BuiltinColab` | `voice.colab.main`（`colab.rs::COLAB_SECRET_NAME`） | 本质是一台带 Bearer 鉴权的 OpenAI 兼容网关（同时承载 LLM、视觉与 TTS），却单独维护了一套 URL 校验、密钥存储与运行时临时覆盖分支 |

> [!NOTE]
> 非模型类外部服务凭据——包括 NV11 信息插件 `voice.plugin.{weather,search,metaso,rag}`、NV15 家居控制 DPAPI/钥匙串密封令牌 `voice.homeassistant.token`（`crates/laser-runtime/src/db/secrets.rs`）以及局域网摄像头 `camera.mjpeg.basic.v1`（`crates/laser-api/src/camera/mod.rs`）——职责与威胁模型同 AI 模型供应商完全正交，**不纳入**本供应商账本合并范围，维持各自现有安全门禁不变。

### 1.2 两套重复的 HTTP / 方言 / 防护实现与已知漂移

受 `scripts/check-crate-layers.mjs` 约束，Rank 2 激光域 `laser-api`（同步阻塞 `reqwest::blocking`，无 `tokio`）与 Rank 2 语音域 `moss-voice` / `moss-voice-providers`（异步 `reqwest` + 配置向导同步探测）严禁互相依赖。此前为快速交付画板 AI，两域各自写了一整套上游方言适配与安全下载代码，且前端也维护了第三份域名规则镜像，目前已出现肉眼可见的实现漂移：

1. **激光域画板与反馈侧（同步阻塞实现）**：
   - `crates/laser-api/src/draw_ai_cloud.rs`：`Upstream`（`User-Agent: moss/<ver>`、禁重定向、`read_json_detailed`、`has_embedded_upstream_error`、`normalized_upstream_base`、`service_origin_changed`）；
   - `crates/laser-api/src/draw_ai_cloud/text.rs`：`is_alibaba_compat_host`、`thinking_off_params`、进程级 `thinking_unsupported` / `max_completion_required` 缓存（256 上限）、`prefers_max_completion_tokens`、`error_rejects_max_tokens`、`error_rejects_thinking_param`、`strip_think_tags`、`choice_has_reasoning`、`extract_chat_text`、`chat_text`；
   - `crates/laser-api/src/draw_ai_cloud/images.rs`：`is_gpt_image_model`、`error_rejects_response_format`、手写随机 boundary `edit_multipart`、OpenRouter / OpenAI / DashScope 同步生图编解码；
   - `crates/laser-api/src/draw_ai_cloud/download.rs`：独立无鉴权 SSRF 防护下载器（`public_ip` IPv4/IPv6 严格白名单 + 独立线程超时 DNS 解析 + `.no_proxy()` + `resolve_to_addrs` + 共享 `deadline` 预算）；
   - `crates/laser-api/src/feedback.rs`：`call_jev_capture` 自建另一套 `reqwest::blocking::Client`，漏设了统一 `User-Agent`。
2. **语音域与前端侧（异步运行时 + 同步向导 + JS 镜像）**：
   - `crates/moss-voice-providers/src/openai.rs`：逐项重复了 `is_alibaba_compat_host`、`complete_alibaba_bare_root`、`llm_base_url`、`thinking_off_params`、第二套互不相通的 `thinking_unsupported` / `max_completion_tokens_required` 静态缓存、`prefers_max_completion_tokens`、`error_rejects_max_tokens`、`error_rejects_thinking_param`；
   - `crates/moss-voice-providers/src/vision.rs`：`OpenAiVision` 再写了一遍 `choice_has_reasoning`、`usage_has_reasoning_tokens`、`extract_embedded_error_text`、`extract_content_text`（剥离 `<think>`）、400/422 切参重试与 2048 token 隐藏思考耗尽重试；
   - `crates/moss-voice-providers/src/dashscope.rs`：`dashscope_api_base_url` 后缀剥离与 `download_fallback_audio` 防 SSRF 下载器——此处 `User-Agent` 漂移成了大写 `"MOSS/<ver>"`（第 386 行），且 `is_private_or_internal_ip` 对 IPv6 采用黑名单排除，不如 `download.rs::public_ip` 的 `2000::/3` 全局单播白名单严密；
   - `crates/moss-voice/src/models/{gateway.rs,listing.rs}`：为桌面配置向导又维护了一套同步 HTTP `/models` 分页拉取、第三份 `is_alibaba_compat_host` / `is_openrouter_https_url` 与 `extract_item_sections`；
   - 前端 `frontend/src/voiceState/sections.js` 与 `frontend/src/drawAiGenerate.js`：重复维护 `isAlibabaCompatHost`、`completeAlibabaBareRoot`、`dashscopeApiBaseUrl` 以及 `sameCloudOriginKey` vs `drawAiServiceChanged`。

每次上游厂商更新思考参数（如 `gemini-4`、`gpt-5.x`、智谱 `z.ai`）或调整错误体格式，都必须在 `text.rs`、`openai.rs`、`vision.rs` 与前端同步改三四处，极易漏改。

### 1.3 分层架构定位与 Crate 落点主推方案

严格对照 `scripts/check-crate-layers.mjs` 的三条机器门禁规则：
- **规则 A（单向向下，双域隔离）**：Rank 2 `laser` 域与 `voice` 域严禁跨域依赖（`edgeViolation` 第 148 行）；
- **规则 B（禁止非第 2 层同层互依赖）**：`b.rank === a.rank && a.rank !== 2` 直接判违规（第 147 行），即 **Rank 0 crate 之间也严禁互相依赖**；
- **规则 C（SQLite 唯一封装）**：除 `laser-runtime` 外，任何 crate 直接依赖 `rusqlite` 均判违规（第 191 行）；同时 `crates/laser-contracts/tests/type_boundary.rs` 禁止 `laser-core` / `laser-device` / `laser-tools` 触碰 `serde_json` 或网络库。

#### 方案对比：新建 Rank 0 `moss-ai-protocol` vs 并入现有 `laser-contracts`

| 评估维度 | **主推方案：新建 Rank 0 `moss-ai-protocol` + Rank 1 `laser-runtime::provider_registry`** | 备选方案：全部塞进现有 Rank 0 `laser-contracts` |
| --- | --- | --- |
| 职责纯洁度与编译图隔离 | `laser-contracts` 保持纯数据结构与 JSON Schema，`laser-core`（纯几何/光栅算法）与 `laser-device`（串口/Telnet 硬件层）零新增编译负担；只有真正调 AI 的 `laser-api`、`laser-runtime` 与 `moss-voice*` 才依赖 `moss-ai-protocol` | 把 HTTP 方言、能力缓存、DNS/IP 校验甚至可选 `reqwest` 塞进 `laser-contracts`，污染硬件与算法底层 crate 的依赖面，违背 `architecture.md` §2 对 `laser-contracts`“纯数据模型”的定位 |
| 同步 / 异步运行时解耦 | `moss-ai-protocol` 核心模块纯数据 + 纯状态机（零 `tokio` 依赖）；按 Cargo feature 拆分 `blocking`（供 `laser-api` 与 `moss-voice` 向导使用 `reqwest/blocking`）与 `async`（供 `moss-voice-providers` 使用异步 `reqwest` + `tokio`），`moss-host` 命令行宿主继续保持无语音异步运行时膨胀 | 在 `laser-contracts` 上挂网络 feature 会让整个工作区契约层承担特性统一（feature unification）副作用 |
| Rank 0 同层隔离合规性 | `moss-ai-protocol` 与 `laser-contracts` 同处 Rank 0 且**彼此零依赖**；Rank 1 `laser-runtime` 与 Rank 2 `laser-api` / `moss-voice*` 同时向下依赖两者，100% 符合 `check-crate-layers.mjs` 第 147 行 | 虽无同层依赖问题，但牺牲了契约层边界 |

#### 敲定的分层职责图

**结论：采用主推方案**——在 `scripts/check-crate-layers.mjs` 的 `LAYERS` 登记 `"moss-ai-protocol": { rank: 0 }`（`Cargo.toml` 声明 `[lints] workspace = true`，不依赖工作区内任何 crate），并将供应商账本持久化与 SQLite `app_secrets` 事务读写放在 Rank 1 `crates/laser-runtime/src/provider_registry.rs`。

```mermaid
flowchart TD
    subgraph Rank5["Rank 5 应用壳"]
        Desktop["moss-desktop (Tauri 2)"]
        CliHost["moss-host (CLI)"]
    end

    subgraph Rank4_3["Rank 3~4 宿主装配与编排"]
        VoiceHost["moss-voice-host (Rank 4)"]
        LaserHost["laser-host (Rank 3)"]
    end

    subgraph Rank2Laser["Rank 2 激光域 (domain: laser，同步)"]
        LaserApi["laser-api (/api/draw/ai-*, /api/ai/providers*, /api/feedback)"]
        LaserCore["laser-core / laser-device / laser-tools (零 AI 协议依赖)"]
    end

    subgraph Rank2Voice["Rank 2 语音域 (domain: voice)"]
        MossVoice["moss-voice (设置模型与同步向导)"]
        VoiceProviders["moss-voice-providers (OpenAiLlm / OpenAiVision / DashscopeTts)"]
        VoiceServer["moss-voice-server (TurnGate / Conversation / Failover)"]
    end

    subgraph Rank1["Rank 1 共享运行时"]
        LaserRuntime["laser-runtime (provider_registry + settings_store + RuntimeDb app_secrets)"]
    end

    subgraph Rank0["Rank 0 边界与通用库 (彼此不互依赖)"]
        AiProto["moss-ai-protocol (协议类型 / 三级能力判定 / 方言适配 / 防 SSRF 下载器)"]
        Contracts["laser-contracts (激光与画板 API DTO / Schema)"]
    end

    Desktop --> VoiceHost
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

跨端管理通道取舍：供应商账本的读取、保存、测连、拉模型列表与旧配置导入统一由 `laser-api` 暴露 `/api/ai/providers*` 路由并复用 `ApiService::require_operator_settings_access`（桌面会话启用时强制校验 `CallerContext::Desktop`，局域网在 `is_reference_data_write` 拦回 403 `lan_read_only`，语音 / MCP 桥 / 网关一律 403）。这样创作画板（HTTP 客户端）、语音中心（桌面主窗口）与独立 `moss-host serve` 工作台共用同一套后端门禁与实现，无需在 Tauri `invoke` 与 HTTP 之间写两套账本增删改胶水；桌面端热更新内置语音管线时，由 `HostApplication` 向 `ApiService` 注入无参回调 `on_ai_registry_updated: Option<Arc<dyn Fn() + Send + Sync>>` 触发 `moss-voice-host` 刷新快照，零反向依赖。

---

## 2. 统一供应商账本（Provider Registry）与密钥安全隔离

设计借鉴 Kettu 与 Cherry Studio 的「供应商与用途解耦」模型：**先登记你有哪几家服务商与密钥（账本），再在语音、看图、画板、Jev 各功能槽位里显式点名用哪家的哪个模型（槽位引用）**。

### 2.1 核心数据结构（`moss-ai-protocol::registry`）

`settings.json` 顶层新增 `ai_registry` 段（结构均标注 `#[serde(deny_unknown_fields)]`，不含任何明文或掩码密钥）：

```rust
/// 上游协议族（决定鉴权头、端点拼接、模型发现方式与生图/对话报文格式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderProtocolFamily {
    /// OpenRouter 官方或同构网关（支持 /key 零费用验密、/models + /images/models 双列表、/images 与 Chat 多模态生图、Decisions）
    OpenRouter,
    /// 标准 OpenAI 兼容接口（/models、/chat/completions、/images/{generations,edits}、/audio/{transcriptions,speech}）
    OpenAiCompat,
    /// 阿里云百炼 / 千问 DashScope（兼容文本 + 原生同步 multimodal-generation + 原生异步 image-synthesis + SpeechSynthesizer）
    DashScope,
    /// Google Gemini 原生 v1beta 接口（x-goog-api-key 请求头鉴权 + /v1beta/models/{model}:generateContent）
    GeminiNative,
    /// 本机聚合网关直连（yetone/magpie、Ollama、本机 One-API / LiteLLM，允许本机回环 http:// 与可选空密钥）
    LocalGateway,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalGatewayPreset {
    Magpie,
    Ollama,
    OneApi,
    CustomLoopback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthMode {
    /// 必须在 app_secrets 存在非空密钥才允许发请求（所有云端协议强制为此项）
    BearerRequired,
    /// 允许无密钥直接请求（仅当 protocol == LocalGateway 且 origin 为本机回环时合法）
    OptionalBearer,
}

/// 单条模型供应商账本记录（最多 32 条）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelProviderRecord {
    /// 不可变主键（创建时由后端生成如 `prov_a1b2c3d4e5f60718`，1..=48 位 [a-z0-9_-]，改名或改地址永不变化）
    pub id: String,
    /// 用户自定义名称（1..=40 字符，禁控制字符，如 "主力 OpenRouter"、"百炼按量"、"本机 Magpie"）
    pub name: String,
    pub protocol: ProviderProtocolFamily,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_preset: Option<LocalGatewayPreset>,
    /// 该供应商是否启用；置 false 后所有引用它的槽位在调用入口直接拒绝，绝不静默漂移到其他供应商
    pub enabled: bool,
    /// 经校验与规范化的基础地址（禁账号密码、查询参数、# 片段与占位符）
    pub base_url: String,
    /// 由后端在保存时从 base_url 确定性派生的规范源站指纹（如 "https://openrouter.ai:443"、"http://127.0.0.1:3425"）
    pub origin: String,
    pub auth_mode: ProviderAuthMode,
    /// 每次写入或清除该供应商密钥时单调递增（初始 0），用于并发写冲突校验与语音管线热重载感知
    pub key_revision: u64,
    /// 已发现或用户手工登记的模型清单（上限 1000 条）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ProviderModelEntry>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}
```

> [!IMPORTANT]
> **密钥存储铁律**：
> 1. 供应商密钥**唯一**存放在 SQLite `app_secrets` 表中，键名固定为 `ai.provider.<provider_id>.api_key`，同时在 `app_secrets` 同事务写入 `ai.provider.<provider_id>.key_origin`（值等于写入密钥当刻该供应商的 `origin`）。
> 2. 密钥绝不写入 `settings.json`、应用运行日志（`laser_runtime::app_log`）、诊断包（`diagnostics_bundle()`）或完整过程记录（`ProcessTrace`）。
> 3. **只进不出**：账本状态接口只返回 `has_key: bool` 与 `key_revision: u64`，**不设任何明文回读（reveal）路由**（旧 `/api/jev/reveal` 仅对历史独立 `jev_api_key` 保持兼容，不能用来读取账本密钥）。

### 2.2 用途槽位显式引用与三道防误带密钥门禁

系统划分以下用途槽位（`ModelSlotKind`），各功能模块不再互相刺探对方的私有配置段：

| 槽位枚举 (`ModelSlotKind`) | 对应业务功能 | 功能自身总开关（保持原位独立控制） | 额外协议/源站准入约束 |
| --- | --- | --- | --- |
| `voice_llm` | 内置语音对话大模型（兼供 NV19 长期记忆摘要与深搜） | `voice.mode == "builtin"` | 支持流式对话与工具调用（`openrouter` / `openai_compat` / `dashscope` / `local_gateway`） |
| `voice_vision` | 小智拍照看图（NV12） | `voice.builtin_vision.enabled`（默认 `false`） | 支持多模态看图；仍保留 `Auto`（优先本地视觉 → 本槽云端 → `voice_llm`）与 `Dedicated` 语义 |
| `voice_tts` | 云端语音合成（千问百炼原生 SSE 合成或 OpenAI `/audio/speech`） | `!voice.builtin_local.tts && !managed_clone` | `chat_only_gateway_name` 命中的纯对话网关（如 OpenRouter、DeepSeek 官方）直接拒绝绑定；豆包流式 WebSocket、免费 Edge 与本地合成保持原专属通道 |
| `voice_asr` | 云端语音识别（OpenAI `/audio/transcriptions`） | `!voice.builtin_local.asr` | 同上，拦截无语音端点的纯对话网关；豆包流式 WebSocket 与本地识别保持原通道 |
| `draw_image` | 创作画板 AI 生图与改图（另支持可选子覆写 `draw_edit_model_id`） | `draw_ai.enabled`（默认 `false`） | 支持全部 5 类协议族（含新增 Chat 多模态、`gemini_native` 与百炼异步任务） |
| `draw_text` | 创作画板 `simple_svg` 几何标牌与 `ai-parse-instruction` 一句话微调解析 | `draw_ai.enabled`（默认 `false`） | 支持文本指令输出的全部 5 类协议族 |
| `jev_decision` | 内置语音 Jev 筛选与激光加工反馈调参 | `jev_filter_enabled` / 顶层 `jev_enabled`（均默认 `false`） | 激光加工反馈云端调用继续强制校验 `origin == "https://openrouter.ai:443"` 且模型名匹配 `typesafe/jev-*`（或走本地 OneJev/Laya），延续 `jev_feedback.rs` 防中转误发保护 |

每个槽位只存显式状态 `SlotBinding`：

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum SlotBinding {
    /// 保持该模块原有的独立配置与独立密钥（升级后默认态，零破坏）
    LegacyStandalone,
    /// 显式引用统一账本中的某家供应商与具体模型
    RegistryRef {
        provider_id: String,
        model_id: String,
        /// 绑定当刻锁定的供应商规范源站（如 "https://dashscope.aliyuncs.com:443"）
        expected_origin: String,
        /// 可选附加参数（如 TTS 音色 voice / 语速 speed，或画板独立改图模型 edit_model_id、生图方言覆盖）
        #[serde(default, skip_serializing_if = "SlotExtras::is_empty")]
        extras: SlotExtras,
        /// 可选备用模型引用（仅无状态文本槽允许配置，详见第 5 节）
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<FallbackSlotRef>,
    },
}
```

#### 三道防误带密钥门禁（杜绝把 A 供应商密钥发给 B 域名）

1. **编辑供应商地址时的源站隔离策略（Write-Time Origin Fence）**：
   - 后端从 `base_url` 提取规范 `origin`（`<scheme>://<ascii-lowercase-host>:<effective-port>`；针对阿里云百炼，`dashscope.aliyuncs.com` 与套餐专属 `token-plan.dashscope.aliyuncs.com` 主机名不同，天然产生不同 `origin`；针对火山方舟，按量路径与 `/api/coding`、`/api/plan` 套餐路径在归一化标识中附加路径域后缀区分）。
   - 当用户修改某条已有供应商记录 `prov_a`（`id` 不可变）的 `base_url` 或 `protocol`，只要新 `origin`（或协议族）与已落盘记录的 `origin` 不同，且 `app_secrets` 中 `ai.provider.prov_a.api_key` 已存在：
     - 若请求未显式携带 `key_action: { action: "set", value: "<api-key>" }` 或 `key_action: { action: "clear" }`，后端直接返回 **HTTP 400 `origin_changed_requires_key_reset`**（“服务地址已变更源站，为防止旧密钥发往新地址，请同时填写新密钥或勾选清除旧密钥”）；
     - 执行保存时，在进程全局账本写锁 + `settings_store::lock` + `RuntimeDb::apply_secret_changes` 事务内原子更新 `ai.provider.prov_a.api_key` 与 `ai.provider.prov_a.key_origin`，写 `settings.json` 失败则调 `RuntimeDb::restore_secrets` 完整逆序回滚；
     - 一旦供应商 `origin` 发生变更，所有原先指向 `prov_a` 但 `slot.expected_origin != next.origin` 的用途槽位：若未在同批请求中确认同步更新 `expected_origin`，运行期读取将触发源站失配阻断并提示用户在槽位重新确认，防止后台语音任务在用户不知情下把对话发往新改的中转站。
2. **发网前的双源站交叉核验（Run-Time Dual-Origin Verification）**：
   - `laser_runtime::provider_registry::resolve_slot_credentials_strict` 在单次短锁内读取 `settings.json`（采用 `read_checked` 严格解析——**若 `settings.json` 或 `ai_registry` 分区 JSON 损坏，一律 fail-closed 报错中止，绝不退回默认地址发请求**）与 SQLite `app_secrets`，同时核对三条不变量：
     - `provider.enabled == true`；
     - `slot.expected_origin == provider.origin`；
     - 若需密钥（非免密回环网关），`app_secrets["ai.provider.<id>.key_origin"] == provider.origin`。
   - 任一不满足立即阻断外发并返回配置失配错误，即便有人手工篡改了磁盘上的 `settings.json` 把 `base_url` 改成攻击者服务器，也会因为 `app_secrets` 内的 `key_origin` 不匹配而在发包前被拦死。
3. **画板外发图片确认的供应商+源站绑定（UI-to-Backend TOCTOU Guard）**：
   - 画板改图（`POST /api/draw/ai-edit`）首次外发画布位图前，前端确认记录键升级为 `moss.draw.aiEditConsent.v2:<provider_id>:<origin>`（独立模式沿用旧键），请求体携带 `expected_provider_id` 与 `expected_origin`；后端核对与当前快照完全一致才放行上传，避免弹窗确认期间切了供应商导致图片发错目标。

### 2.3 零破坏平滑迁移方案

1. **老配置 100% 原地保留、零自动改写**：
   - 升级到新版后，启动过程**不自动迁移、不修改、不清理**任何既有配置与密钥：`settings.json` 里的 `voice.builtin_models`、`voice.builtin_vision`、`voice.builtin_jev`、`voice.builtin_colab`、`draw_ai`、`jev_enabled`，以及 `app_secrets` 里的 `voice.{llm,asr,tts}.main`、`voice.{llm,asr,tts,vision,jev}.profile.<id>`、`voice.tts.key_origin.<id>`、`voice.vision.main`、`jev_api_key`、`draw_ai_api_key`、`voice.colab.main` 全部原封不动。
   - `ai_registry.slots` 未登记的槽位一律按 `SlotBinding::LegacyStandalone` 解析，直接走各模块既有读取函数。老用户升级后打开软件即可照常语音对话、看图、画板生图和调参，零中断。
2. **用户驱动的「预览 → 确认」非破坏一键导入**：
   - 在桌面主窗口「供应商账本」面板提供「从现有配置导入」向导（`POST /api/ai/providers/import-legacy`）：
   - **`dry_run: true`（只读聚类预览）**：后端在内存中扫描上述 5 处存量配置与对应 `app_secrets`，按 `(protocol_family, canonical_origin, sha256(trimmed_api_key))` 做同源同密钥聚类，向前端仅返回不含密钥、不含哈希的候选清单（例如：`候选 1：OpenRouter (https://openrouter.ai:443)，检测到同密钥配置 3 处［语音大模型 default、Jev 反馈、画板 AI］，包含模型 4 个`）。
   - **`dry_run: false`（确认导入）**：按用户勾选的候选条目创建 `ModelProviderRecord`，将密钥写入 `ai.provider.<new_id>.api_key` 与 `key_origin`，并将对应槽位切换为 `RegistryRef`。**旧 `app_secrets` 键与旧 `settings.json` 字段仍保留不删**：用户随时可在任意槽位下拉框切回「使用旧独立配置」，版本回滚也不会丢失任何密钥；仅当用户在设置里显式点击「清理已弃用的旧独立密钥」并二次确认时，才按名删除未被任何 `LegacyStandalone` 槽位引用的旧键。

---

## 3. 模型能力标签体系与发现机制

借鉴 Cherry Studio 的多维能力徽章设计，用统一的能力标签取代原先语音侧按 `Section::{Llm, Asr, Tts}` 粗分、画板侧只给单个 `supports_edit: bool` 的割裂模型。

### 3.1 标准能力标签枚举（`ModelCapability`）

在 `moss-ai-protocol` 定义 8 项正交能力标签（`#[serde(rename_all = "snake_case")]`）：

| 标签值 | 界面简称 | 含义与判定标准 | 主要消费槽位 |
| --- | --- | --- | --- |
| `chat` | 对话/文本 | 支持文本指令输入与文本生成（含 SVG 代码生成、JSON 微调动作解析、记忆摘要） | `voice_llm`、`draw_text` |
| `tool_use` | 工具调用 | 支持标准 Function Calling / `tools` 参数，能稳定驱动 MOSS 激光 MCP 工具与小智设备工具 | `voice_llm`（核心指标） |
| `vision` | 视觉看图 | 支持多模态图像输入（`image_url` 或 `inlineData`），可理解照片内容 | `voice_vision`、开启图片留历史的 `voice_llm` |
| `image_gen` | 文生图 | 支持根据文本提示词输出位图（走 Images 端点、Chat 多模态 `modalities`、Gemini `generateContent` 或异步任务） | `draw_image` |
| `image_edit` | 参考改图 | 支持输入参考图 + 指令输出修改后的位图（`input_references`、`/images/edits`、多模态图文输入出图） | `draw_image`（B 路语义重绘） |
| `reasoning` | 深度思考 | 内置思维链推理（如 `deepseek-r1`、`qwq`、`o1`/`o3`/`o4`、`gpt-5`、`gemini-2.5+`、`qwen3`） | `voice_llm` 与 `draw_text`（用于关思考适配与延迟提醒） |
| `tts` | 语音合成 | 支持文本转语音音频流（`/audio/speech` 或百炼 `SpeechSynthesizer`） | `voice_tts` |
| `asr` | 语音识别 | 支持音频转文本（`/audio/transcriptions` 或音频输入转写） | `voice_asr` |

每个 `ProviderModelEntry` 持久化两层标签：
- `detected_capabilities: Vec<ModelCapability>`：拉取模型列表或新建条目时由系统自动算出的标签；
- `capability_overrides: Option<Vec<ModelCapability>>`：用户在界面手工覆写的标签（`None` 表示跟随自动判定，`Some(...)` 表示以用户指定为准）。

### 3.2 三级能力判定策略

判定函数严格按 **「③ 用户手动覆盖 > ① 上游原生结构化元数据 > ② 纯函数模型 ID 特征规则」** 求值：

1. **第 ① 级：读取上游原生元数据（有据可查时不猜名字）**
   - **OpenRouter 双列表融合**：拉取模型时并发/顺序请求 `GET /api/v1/models` 与 `GET /api/v1/images/models`（共享 8 秒列表预算）并按 `id` 归并：
     - `/models` 中：`input_modalities`（或 `architecture.modality` 左半边）含 `text` 且 `output_modalities` 含 `text` → `chat`；`supported_parameters` 含 `"tools"` → `tool_use`；`supported_parameters` 含 `"reasoning"` / `"include_reasoning"` → `reasoning`；`input_modalities` 含 `"image"` → `vision`；`output_modalities` 含 `"image"` → `image_gen`（若输入同时含 `"image"` 则加 `image_edit`）；输入含 `"audio"` 且输出含 `"text"` → `asr`；输出含 `"audio"` → `tts`；
     - `/images/models` 中：命中即赋予 `image_gen`，且 `/supported_parameters/input_references/max > 0` 赋予 `image_edit`（对齐现有 `draw_ai_cloud.rs` 第 909 行）。
   - **Ollama 本机网关 `/api/show` 原生探测**：针对 `protocol == LocalGateway` 且为 Ollama（或探测到 `/api/tags` 响应头/结构）的服务，先读模型列表，再在 3 秒总预算内对本地已装模型调用 `POST /api/show {"model": "<id>"}`，直接映射 Ollama 原生返回的 `capabilities` 数组：`"completion"` → `chat`、`"tools"` → `tool_use`、`"vision"` → `vision`、`"thinking"` → `reasoning`。本地自建量化/重命名 GGUF 模型也能拿到精确能力，无需靠名字瞎猜。
   - **兼容网关扩展字段**：兼容 SiliconFlow / One-API 等在 `/models` 条目内附带的 `sub_type` / `task` / `pipeline_tag` / `supported_endpoints`（继承并扩展 `crates/moss-voice/src/models/listing.rs::extract_item_sections`）。
2. **第 ② 级：上游缺失元数据时的纯函数确定性规则（`infer_capabilities_from_model_id`）**
   - 当标准 OpenAI 兼容 `/v1/models` 只返回 `{"id": "..."}` 纯字符串列表时，剥离命名空间前缀（`rsplit('/').next()`）与标签后缀（`:free`、`:online`、`:latest`）转 ASCII 小写，走无副作用确定性匹配：
     - **排除非生成/专用模型**：匹配 `embed`、`bge-`、`rerank`、`moderation`、`typesafe/jev-` 时返回空能力集（不误混入对话或生图列表）；
     - **生图与改图**：`gpt-image-*`、`gemini-*-image*`、`nano-banana*`、`flux*kontext*`、`flux*edit*` → `[image_gen, image_edit]`（其中 Gemini Image / Nano Banana 同时带 `chat, vision`）；`qwen-image-edit*`、`seededit*` → `[image_edit]`；`qwen-image*`、`wan2.*` / `wanx*`、`flux*`、`dall-e-*`、`sdxl*` / `stable-diffusion*`、`kolors*`、`ideogram*`、`recraft*`、`jimeng*` / `seedream*` → `[image_gen]`；
     - **语音识别与合成**：`whisper*`、`sensevoice*`、`fun-asr*`、`paraformer*`、`qwen*-asr*`、`*transcribe*` → `[asr]`；`tts-*`、`*-tts*`、`cosyvoice*`、`fish-speech*`、`kokoro*`、`seed-tts*` → `[tts]`；
     - **推理、视觉与工具对话**：
       - 纯推理无工具或强思考模型：`deepseek-r1*` / `deepseek-reasoner`、`qwq*`、`o1-preview*` / `o1-mini*` → `[chat, reasoning]`（其中官方 `deepseek-reasoner` 新版支持工具调用可带 `tool_use`，`distill` 与 `o1-mini` 不打 `tool_use`）；
       - 现代旗舰混合推理模型：`gpt-5*`、`o3*`、`o4-mini*`、`claude-3-7*` / `claude-*-4*`、`gemini-2.5*` / `gemini-3*` / `gemini-4*`、`qwen3*`、`glm-4.5*` / `glm-z1*`、`doubao-seed*` → `[chat, tool_use, reasoning]`；
       - 多模态视觉追加：命中 `*-vl*`、`*vision*`、`gpt-4o*`、`gpt-4.1*`、`gpt-5*`、`claude-3*` / `claude-*-4*`、`gemini-*`（不含纯 embedding）、`pixtral*`、`kimi-k2.5*` / `moonshot-v1-*-vision*`、`glm-4v*` / `glm-4.5v*` → 追加 `vision`；
       - 未命中上述专用分类的其余常规模型默认赋予 `[chat, tool_use]`。
3. **第 ③ 级：界面手动覆盖与刷新保留**
   - 用户可在供应商详情的模型列表里点选任意模型，手动勾选/取消 8 类能力徽章（写入 `capability_overrides`），也可手动新增未出现在 `/models` 里的自定义模型条目（`source = manual`）。
   - 后续再次点击「刷新可用模型」时，后端按 `model.id` 增量归并：更新上游模型的 `detected_capabilities`，**100% 保留已有的 `capability_overrides` 与 `source == manual` 条目**，绝不因刷新冲掉用户对私有中转别名的标注。

### 3.3 用途槽位下拉联动与手填模型 ID 兜底

各业务槽位选择模型时采用统一的可搜索 `Combobox`（下拉分组推荐 + 自由文本输入），不做封闭死锁：

- **画板生图槽（`draw_image`）**：下拉顶部「推荐生图模型」分组高亮展示含 `image_gen` 的模型（同条目含 `image_edit` 时附「可改图」徽章）；折叠「全部其他模型」于底部。若单独展开改图模型覆写框，优先置顶 `image_edit`。
- **画板 SVG / 一句话微调槽（`draw_text`）**：优先展示含 `chat` 且非纯 `reasoning` 的轻量文本模型；若用户选中带 `reasoning` 且无法关思考的模型（如 `deepseek-r1`、`qwq`），下方即时显示非阻断提示：“该模型每次先做长推理，一句话微调可能超时或耗尽 512 token 输出额度，建议换轻量非思考文本模型”。
- **语音对话大模型槽（`voice_llm`）**：
  - 优先置顶含 `tool_use` 的模型；选中无 `tool_use` 标签的模型时提示：“该模型未声明工具调用能力，语音将无法触发激光预览、连接检查与计时提醒”；
  - 选中纯 `reasoning` 模型（`isLlmFastReplySupported == false` 的不可关思考模型）时提示：“纯推理模型每轮需先思考数秒才能出声，语音交互建议选支持快速回答的模型”。
- **小智看图槽（`voice_vision`）**：优先置顶含 `vision` 的模型。**安全边界说明**：静态 `vision` 标签仅服务于界面推荐排序；运行期能否把图片留入多模态对话历史（`keep_in_history`），仍严格以 `safety.md` §4.12 的 `32×32` 真实合成图探针与上游 HTTP 400/422 拒图缓存（`Supports / TextOnly`）为准，不靠静态标签放行。
- **永远保留手动输入任意模型 ID**：输入框始终允许直接键入列表之外的任意合法模型 ID（`1..=120` 字符，仅允许 `[A-Za-z0-9/_.:@-]`）。这对两类高频真实场景必不可少：① 当日新发布模型尚未进入预设规则；② **阿里云百炼 DashScope 的 `/compatible-mode/v1/models` 接口已知不返回部分原生多模态图片与语音模型**（如 `qwen-image-2.0-pro`、`qwen-image-edit`、`wan2.6-t2i`、`qwen-audio-3.1-tts-flash`），除在百炼协议下自动置顶内置常用生图/语音预设外，用户始终可直接手填新模型名保存调用。

---

## 4. 公共协议方言适配层与 2 个高价值生图协议扩展

借鉴 `yetone/magpie` 与 LiteLLM 的多协议归一化设计，将散落在双域的补丁收口到 Rank 0 `crates/moss-ai-protocol`，并在画板生图链路补齐当前缺失的两类主流协议与本机网关直连能力。

### 4.1 六项通用协议能力收口清单

`moss-ai-protocol` 统一实现以下 6 项基础能力，供 `laser-api`（经 `blocking` 特性）与 `moss-voice-providers` / `moss-voice`（经 `async` / `blocking` 特性）直接复用，彻底删除双域重复代码：

| 序号 | 收口能力 | 统一规则与关键细节 | 被替换/删除的旧重复点 |
| --- | --- | --- | --- |
| 1 | **跨平台关思考参数**（`thinking_off_params`） | 按规范化主机与基础模型名注入：阿里百炼全系域名及硅基流动 `siliconflow.{cn,com}` → `{"enable_thinking": false}`；火山方舟 `volces.com` 及智谱 `bigmodel.cn` / `z.ai` → `{"thinking": {"type": "disabled"}}`；OpenRouter → `{"reasoning": {"enabled": false}}`；Google Gemini 兼容端点 → `2.5-flash` 用 `"none"`、`3/4` 代 Flash 用 `"minimal"`、其余 `3/4` 用 `"low"`；OpenAI 官方 `gpt-5.1+` 用 `"none"`、初代 `gpt-5` 用 `"minimal"` | `draw_ai_cloud/text.rs`、`moss-voice-providers/src/openai.rs`、`frontend/src/voiceState/sections.js`（前端改读后端能力位） |
| 2 | **`max_completion_tokens` 切换与防投毒缓存**（`DialectCapabilityCache`） | 进程内共享单份 256 容量上限安全缓存（键为 `<normalized_base>|<trimmed_model>`）：官方 OpenAI `gpt-5`/`o1`/`o3`/`o4` 首包直发 `max_completion_tokens`；其余遇 HTTP `400/422` 且响应体前 8 KiB 明确命中 `error_rejects_max_tokens` 或 `error_rejects_thinking_param` 时去参/换参重试 1 次（单次调用总请求数硬封顶 **2 次**）；**仅当重试拿到合法非空且无内嵌错误的正文后才写入缓存**，杜绝网关故障、风控 400 或 HTTP 200 错误体污染全局缓存。同步统一 `<think>...</think>` 剥离与思考耗尽单次 `2048` token 放宽逻辑 | `draw_ai_cloud/text.rs`、`moss-voice-providers/src/{openai.rs,vision.rs}` |
| 3 | **HTTP 200 内嵌错误检测**（`detect_embedded_upstream_error`） | 当响应缺少有效 `choices[0]` / `data[0]` / `candidates[0]` / 非空业务 `output` 时，统一识别三类伪 200 错误：① `error` 或 `/data/error` 非空/非 false/非 0；② `code` 非 `0/200/"ok"/"success"` 且带非空 `message`；③ `success == false`。视觉场景额外先走 `looks_like_unsupported_image_error` 区分纯文本模型拒图，其余统一转为脱敏上游错误，绝不把错误 JSON 当模型正文解析 | `draw_ai_cloud.rs`、`vision.rs`、`dashscope.rs`、`feedback.rs` |
| 4 | **阿里/百炼及主流域名路径归一化**（`normalize_endpoint`） | 单一权威 `is_alibaba_compat_host`（含 `dashscope.aliyuncs.com`、`dashscope-intl.aliyuncs.com`、`*.qianwenaiapi.com`、`*.qwencloudapi.com`、`*.maas.aliyuncs.com`）与 `token-plan.*` 识别：OpenAI 兼容请求自动为百炼裸根域名补齐 `/compatible-mode/v1` 并剥离误填的 `/chat/completions`；百炼原生多模态、异步任务与 TTS 请求自动剥离尾部 `/compatible-mode/v1`、`/v1` 或子接口后缀，统一归一至 `<origin>/api/v1/...` | `draw_ai_cloud.rs`、`draw_ai_cloud/text.rs`、`openai.rs`、`dashscope.rs`、`moss-voice/src/models/gateway.rs` |
| 5 | **统一 `User-Agent` 与受限 HTTP 基线** | 所有出站模型与测试客户端统一携带 `User-Agent: moss/<CARGO_PKG_VERSION>`（修正 `dashscope.rs` 大写 `"MOSS/"` 与 `feedback.rs` 漏带问题）、强制 `redirect::Policy::none()`、有界连接超时（3～10 秒）与严格响应字节上限 | `draw_ai_cloud.rs`、`feedback.rs`、`openai.rs`、`vision.rs`、`dashscope.rs`、`moss-voice/src/models/http.rs` |
| 6 | **独立无鉴权防 SSRF 媒体下载器**（`safe_media_download`） | 以 `crates/laser-api/src/draw_ai_cloud/download.rs` 的最严白名单口径收口同步与异步两套薄封装：独立客户端**绝不带 `Authorization` 头**、强制 `.no_proxy()`、禁重定向；仅允许公网 `https://`（唯一回环例外：当配置 `base_url` 本身为 `http://127.0.0.1:<port>` 或 `http://localhost:<port>` 时，仅放行 `download_url.origin() == base_url.origin()` 同端口回环地址）；有界超时 DNS 解析后校验**全部**返回 IP 满足 `public_ip`（排除全部 RFC1918 私网、回环、链路本地、CGNAT `100.64/10`、`198.18/15`，IPv6 仅认 `2000::/3` 普通全局单播并排除 Teredo/6to4/映射/文档段），经 `.resolve_to_addrs(domain, &addrs)` 锁定连接 IP 防 DNS 重绑定；与上游调用**共享同一 `deadline` 剩余超时预算**，限流读取 ≤ 20 MiB，报错绝不回显完整签名链接 | `draw_ai_cloud/download.rs`、`moss-voice-providers/src/dashscope.rs::download_fallback_audio` |

### 4.2 新增生图协议 ①：Chat 多模态出图与 Google Gemini 原生 `generateContent`

当前 `Nano Banana`（`gemini-2.5-flash-image`、`gemini-3-pro-image-preview` 等 Google 原生多模态图像模型）无论在 OpenRouter、One-API / New-API / LiteLLM 中转站，还是 Google AI Studio 官方直连下，均不走传统 OpenAI `/v1/images/generations`。新增两条高价值通道将其完整纳入画板生图与改图：

1. **子通道 1A：Chat 多模态出图（`POST <base_url>/chat/completions` + `modalities: ["image", "text"]`）**
   - **触发路由**：在 `openrouter`、`openai_compat`、`local_gateway` 协议下，支持按生图方言 `ImageApiDialect::{Auto, ImagesEndpoint, ChatMultimodal}` 选择。`Auto` 模式下：`openrouter` 对 `/images/models` 名单内模型优先走现有 `/images`，但对 `openai_compat` / `local_gateway` 下命中 `gemini-*-image*`、`nano-banana*`、`gpt-4o-image*` 的模型（或用户显式选 `ChatMultimodal`）自动走 `/chat/completions`。
   - **请求报文**：
     - 文生图：`{"model": model, "stream": false, "modalities": ["image", "text"], "messages": [{"role": "user", "content": prompt}]}`（OpenRouter 另带 `"image_config": {"aspect_ratio": "1:1"}`）；
     - 参考图改图：`messages[0].content` 传 `[ {"type": "image_url", "image_url": {"url": "data:image/png;base64,..."}}, {"type": "text", "text": edit_prompt} ]`，比例取 `nearest_aspect_ratio(size.width_mm, size.height_mm)`。
   - **多形态响应归一化提取**：依次兼容三种主流返回结构：
     1. OpenRouter / LiteLLM 标准结构：`choices[0].message.images[0].image_url.url`（支持 `data:image/...;base64,` 或 `https://` 链接）及 `b64_json`；
     2. 多模态内容块数组：`choices[0].message.content[]` 中 `type == "image_url"` 或 `type == "image"` 的内联 Base64 / URL；
     3. 国内 New-API 中转常见的 Markdown 内联图：从 `message.content` 字符串中提取**首个** `![...](data:image/<fmt>;base64,...)` 或 `![...](https://...)`；若是 `https://` 外链，一律移交 §4.1 第 6 项独立无鉴权防 SSRF 下载器拉取（共享 90 秒总 `deadline`），严禁批量抓取多个外链。
2. **子通道 1B：Google Gemini 原生协议族（`protocol = gemini_native`，默认 `https://generativelanguage.googleapis.com`）**
   - **请求头鉴权红线**：API Key 一律通过请求头 `x-goog-api-key: <api_key>` 传递，**严禁拼接到 URL `?key=...` 查询串**，防止任何底层网络异常或抓包路径带出查询参数密钥。
   - **测连与模型列表**：`GET <base_url>/v1beta/models`（支持 `nextPageToken` 最多 5 页有界拉取，剥离返回 `name` 的 `"models/"` 前缀作为 `model_id`）。
   - **生图与改图报文**：`POST <base_url>/v1beta/models/{model_id}:generateContent`（校验 `model_id` 不含 `/`、`?`、`..` 等路径字符）：
     - 文生图 `contents: [{"role": "user", "parts": [{"text": prompt}]}]`；
     - 改图 `contents: [{"role": "user", "parts": [{"inlineData": {"mimeType": "image/png", "data": "<png_base64>"}}, {"text": edit_prompt}]}]`；
     - 顶层 `generationConfig: {"responseModalities": ["TEXT", "IMAGE"], "imageConfig": {"aspectRatio": aspect_ratio}}`。
   - **响应解析与文本复用**：先检查 `promptFeedback.blockReason` 与 `candidates[0].finishReason`（命中 `SAFETY` / `IMAGE_SAFETY` / `PROHIBITED_CONTENT` 返回明确中文提示“描述触发模型安全策略，请换个说法再试”），再从 `candidates[0].content.parts[]` 提取首个 `inlineData.data`（兼容 `inline_data.data`）做有界 Base64 解码（≤ 20 MiB）并送入 `laser_core::craft_post::decode_limited`。同一 `gemini_native` 供应商设 `responseModalities: ["TEXT"]` 即可直接驱动画板 `simple_svg` 与 `ai-parse-instruction`。

### 4.3 新增生图协议 ②：百炼 / 通用异步任务轮询生图

当前 `crates/laser-api/src/draw_ai_cloud/images.rs` 仅接入了百炼同步端点 `/api/v1/services/aigc/multimodal-generation/generation`（仅支持 `qwen-image` / `qwen-image-edit` 同步模型），无法调用通义万相 `wan2.6-t2i` / `wan2.5-t2i-preview` / `wanx2.1-*`、百炼托管 `flux-*` 以及常见异步 Flux / 即梦任务型接口。

```mermaid
sequenceDiagram
    participant UI as 创作画板前端
    participant API as laser-api (BusyGuard + CancelFlag)
    participant Proto as moss-ai-protocol (AsyncTaskPoller)
    participant Cloud as 百炼 / 异步生图上游
    participant CDN as 临时图片对象存储 (OSS/CDN)

    UI->>API: POST /api/draw/ai-generate (deadline = now + 90s)
    API->>Proto: submit_and_poll(deadline, cancel_flag)
    Proto->>Cloud: POST /api/v1/services/aigc/text2image/image-synthesis<br/>Header: Authorization + X-DashScope-Async: enable
    Cloud-->>Proto: 200 OK {"output": {"task_id": "t_123", "task_status": "PENDING"}}
    Note over Proto: 严格校验 task_id 仅含 [A-Za-z0-9_-] (1..=128)
    loop 退避轮询 (1.0s -> 1.5s -> 2.0s 封顶，每 150ms 查 cancel_flag 与 deadline)
        Proto->>Cloud: GET /api/v1/tasks/{task_id} (Header: Authorization)
        Cloud-->>Proto: 200 OK {"output": {"task_status": "RUNNING" | "SUCCEEDED"}}
    end
    Proto->>CDN: 独立无鉴权防 SSRF 下载器 GET <results[0].url><br/>(无 Authorization、no_proxy、禁重定向、检公网 IP + resolve_to_addrs、共享剩余 deadline)
    CDN-->>Proto: 200 OK 图片原始字节 (<= 20 MiB)
    Proto-->>API: GrayImage (经 craft_post::decode_limited & clean)
    API-->>UI: 200 OK DrawAiGenerateResult
```

核心工程约束：
1. **同步/异步自动分流**：在 `dashscope` 协议下，`qwen-image*` 默认继续走现有同步 `multimodal-generation` 端点（少一次轮询往返）；`wan*`、`flux*`（或用户在模型条目高级选项指定 `async_task`）自动走 `POST <origin>/api/v1/services/aigc/text2image/image-synthesis`（改图走对应 `image2image` / 编辑端点）并附请求头 `X-DashScope-Async: enable`、`parameters: {"size": "1024*1024", "n": 1, "prompt_extend": false, "watermark": false}`。
2. **`task_id` 防注入校验**：提取返回的 `output.task_id` 后，强制校验长度 `1..=128` 且全部字符属于 ASCII `[A-Za-z0-9_-]`，否则直接按 `502 draw_ai_invalid_output` 拒绝，绝不把未校验的上游字符串拼入 `GET <origin>/api/v1/tasks/{task_id}` 引发路径穿越。
3. **共享 90 秒总预算与即时可取消句柄**：提交任务、全部轮询请求与最终 OSS 图片下载**共用同一个 `Instant::now() + 90s` 总截止时刻**（绝不每步重置 90 秒）。`ApiService` 为当前在途画板 AI 任务维护带世代号的 `CancelToken`：新增 `POST /api/draw/ai-cancel`（或连接断开/进程停机 `ShutdownCoordinator` 触发）置位取消标志后，轮询等待每 150 ms 唤醒检查并在 200 ms 内立即退出、释放 `draw_ai_busy` 单并发锁（前端取消提示写明：“已取消等待，云端已受理的异步生图可能仍计费”）。
4. **通用异步适配器扩展点**：将状态机抽象为 `AsyncImageDialect`（定义 `build_submit_request`、`extract_task_id`、`build_poll_url`、`parse_poll_status` 四步纯 JSON 映射），百炼作为首个内置实现，兼容中转站异步 Flux / 即梦接口只需补一套字段指针映射即可复用全部轮询、超时、取消与 SSRF 下载门禁。

### 4.4 本机聚合网关直连支持（`local_gateway`）

为已在本机运行开源模型网关或本地推理引擎的用户提供开箱即用的 `local_gateway` 协议族，内置三项一键预设：

| 预设标识 | 代表软件 | 默认 `base_url` | 默认鉴权模式 (`auth_mode`) | 专属适配行为 |
| --- | --- | --- | --- | --- |
| `magpie` | `yetone/magpie` 本机轻量 AI 网关 | `http://127.0.0.1:3425/v1` | `optional_bearer`（本机默认免填密钥，也可填自定义本地 Token） | 直连 `/v1/models`、`/v1/chat/completions`、Chat 多模态生图与 `/v1/images/*`；请求客户端强制 `.no_proxy()` 绕过系统全局代理 |
| `ollama` | Ollama 本地大模型运行时 | `http://127.0.0.1:11434/v1` | `optional_bearer`（免密钥） | 列表自动联动同源 `POST /api/show` 读取原生 `capabilities`；语音对话首字超时按 `llm_first_token_timeout_for` 自动放宽至 30 秒，容忍冷启动加载权重 |
| `one_api` | One-API / New-API / LiteLLM 本机网关 | `http://127.0.0.1:3000/v1` | `bearer_required`（回环地址下亦允许切换 `optional_bearer`） | 支持分页 `/v1/models`（`has_more` + `last_id`，对齐 `listing.rs` 第 485 行）、Chat 多模态出图与标准 Images 接口 |

#### 本机回环放行与外部图片下载的 SSRF 安全硬边界

> [!CAUTION]
> **必须严格区分「管理员配置的模型 API 入口」与「模型返回的不可信图片下载 URL」，绝不因接入本机网关而打开跨端口或内网 SSRF 缺口**：
> 1. **模型 API 请求侧（受信任配置）**：`local_gateway` 的 `base_url` 仅允许经来源校验的桌面主窗口操作者保存，放行明文 `http://127.0.0.1:<port>`、`http://localhost:<port>`、`http://[::1]:<port>`（禁止非回环公网明文 `http://`；若连远端自建网关须走 `https://`），且发往回环网关的客户端强制 `.no_proxy()` + `redirect::Policy::none()`，同时拦截将端口指向 MOSS 自身 `actual_port`（如 `9666`）或内置语音端口（`8000/8003`）的自环配置。
> 2. **上游返回图片 URL 下载侧（不可信模型输出）**：当 `local_gateway`（如运行在 `127.0.0.1:3425` 的 Magpie 或 `127.0.0.1:3000` 的 One-API）返回生图结果时：
>    - 若返回 `b64_json` 或 `data:image/...;base64,`：内存直接解码，零网络请求；
>    - 若网关透传上游云端存储链接（如 `https://<cdn-domain>/...`）：下载器强制要求 `https://`、DNS 解析结果**全部为公网 IP**（`public_ip == true`）、不带 `Authorization`、禁代理、禁重定向——**绝不允许借由本机网关返回的链接去访问任何 RFC1918 私网段、链路本地 `169.254.0.0/16` 或云元数据内网地址**；
>    - 若本机网关自身托管文件并返回回环 URL（如 `http://127.0.0.1:3425/files/...`）：仅当 `download_url.origin() == configured_base_url.origin()`（**协议、回环主机名与端口号必须 100% 一致**）且无重定向、不带鉴权头时才放行拉取；一旦网关返回指向本机其他端口（例如 `http://127.0.0.1:9666/...` 或 `http://127.0.0.1:23/...`）的 URL，立即以 `DrawAiInvalidOutput`（“图片下载地址不安全，已拦截”）阻断。

---

## 5. 可选主备兜底（Failover Group）与明确红线 / 反模式

### 5.1 故障切备（Failover）适用范围与四条禁试红线

当前 `crates/moss-voice-server/src/conversation/service.rs`（`PipelineBundle::fallback_llm`）与 `turn_llm.rs`（第 146～222 行）已实现单层备用大模型机制，但 `moss-voice-host` 仅在开启 Colab T4 接管时才挂载 `fallback_llm`，纯云端模式与画板无状态文本槽（`draw_text`）尚无备用槽配置。

本方案将这套已验证的单层兜底推广为**显式可选的 `fallback: Option<FallbackSlotRef>`**（仅允许 `主 → 备` 最多切换 **1 次**，不做多级瀑布重试），只对无状态文本槽（`voice_llm`、`draw_text`，以及用户显式配了云端备用的 `voice_asr` / `voice_tts`）开放，并执行以下硬边界：

| 故障/场景类型 | 是否允许切备用槽 | 工程依据与防护目的 |
| --- | --- | --- |
| TCP 建连失败 / 连接被拒绝（如本机 Magpie / Ollama 未启动） | **允许**（仅当用户显式配置了备用槽且本轮不含隐私图像） | 本机网关关机时无感退回云端备用文本模型，保证语音与指令解析不断联 |
| 上游返回 **HTTP `429`（限流）或 `5xx`（`500/502/503/504`）** 且尚未产生流式输出 | **允许** | 典型上游瞬态过载或节点故障，单次切备成功率高 |
| 无状态文本槽首字超时（`first_token_timeout` 且 `first_delta == u64::MAX`） | **允许** | 尚未向用户朗读半个字、也未执行任何工具调用，切备零副作用 |
| **HTTP `400 / 401 / 402 / 403 / 404 / 422`** 或 HTTP 200 内嵌参数/鉴权/风控错误 | **严禁切备** | 密钥填错、无权限、余额耗尽、提示词违规或请求格式不兼容属于确定性错误，必须直接报错暴露真因，绝不盲试掩盖故障 |
| **已发出的付费生图 / 改图请求（`draw_image`）超时、断流或轮询超时** | **严禁自动重发或切备** | 请求字节写出或异步任务提交后，上游大概率已在后台扣费出图；自动重发或切备会导致**双倍扣费**。`draw_image` 槽不开放超时自动切备，超时一律直接返回 `504` 由用户人工决定是否重来 |
| **含图视觉轮次（`has_images == true` / `voice_vision`）** | **严禁静默降级或跨源切备** | ① 含照片的对话轮次绝不静默降级到纯文本备用模型（避免模型装作看见图胡编）；② 绝不在未获授权下把内存暂存照片（`VisionPhotos`）自动改发给另一家备用云服务商；③ 选定本地视觉（`local_model`）失败时直接报错，绝不静默上云（严格延续 `safety.md` §4.12 / `turn_llm.rs` 第 151 行门禁） |
| **流式对话已吐出首字（`first_delta != u64::MAX`）或已进入工具执行（`ToolLatch`）** | **严禁切备重放** | 防止小智重复朗读半截话术，或把同一批工具调用执行两遍 |

### 5.2 明确非目标（绝不做的事）与不可触碰的安全基线

#### 三项明确非目标（反模式排除）

1. **绝不在 MOSS 内建 HTTP 反向代理网关**：MOSS 是激光数控上位机与小智中枢，只作为客户端调用配置的供应商接口，绝不对外监听暴露 `/v1/chat/completions` 充当模型分发服务器。有跨软件反代聚合需求的用户直接独立运行 `yetone/magpie` 或 One-API，MOSS 用 `local_gateway` 预设直连即可。
2. **绝不触碰 OAuth 网页抓包、逆向 Cookie 登录或多账号号池轮询**：只支持正规 API Key（`Authorization: Bearer` / `x-goog-api-key`）与受控本机回环连接，不引入任何逆向网页会话、自动刷号或违反服务商条款的脆弱鉴权机制。
3. **绝不做跨设备密钥云同步或内置充值计费系统**：所有 `ai.provider.<id>.api_key` 严格驻留本机 SQLite `app_secrets`，不导出明文、不进备份模板、不上传任何外部服务器。

#### 六条绝不削弱的既有安全门禁

1. **桌面主窗口独占写权限**：账本增删改、密钥设置/清除、槽位绑定、测连、拉模型列表与旧配置导入，全部强制校验操作者写权限（`ApiService::require_operator_settings_access` 要求有效 `X-Moss-Desktop-Session` 且局域网只读拒绝；若新增任何桌面专用 Tauri 命令，必须入列 `capabilities/voice-private-main.json`、首行调 `require_private_settings_window` 并登记 `apps/desktop/src-tauri/src/lib.rs::main_window_commands_pin_backend_origin`）。局域网与配对手机仅可只读查看槽位是否就绪，并按 `r113` 调用画板素材生成。
2. **各业务功能总开关独立且默认关闭**：往供应商账本填入密钥甚至绑定了槽位，**绝不自动开启**画板 AI（`draw_ai.enabled` 默认 `false`）、小智视觉（`voice.builtin_vision.enabled` 默认 `false`）、大模型原生联网搜索（`llm_web_search` 默认 `false`）或 Jev 筛选（`jev_filter_enabled` / `jev_enabled` 默认 `false`）。
3. **画板首次外发图片确认不降级**：B 路语义改图将画布位图发往云端前，继续按「供应商 + 源站 `origin`」逐桶弹窗征得用户确认；一句话指令解析失败（空输出、坏 JSON、思考截断）继续按 `r117` 直接 502 中止，**绝不静默升级为付费发图重绘**。
4. **严格输入反序列化与损坏 fail-closed**：所有新增配置与请求 DTO 一律声明 `#[serde(deny_unknown_fields)]`；`settings.json` 或 `ai_registry` 段损坏时所有带密钥外发路径一律 fail-closed 报错拒绝，绝不退回默认地址把旧密钥发出去。
5. **语音抢跑闸门 `TurnGate` 不旁路**：内置语音无论走独立配置还是走 `RegistryRef`（含切到 `fallback` 备用模型），所有工具调用与启用原生联网搜索的模型请求继续严格排在 `Turn::wait_release` 之后（`safety.md` §4）。
6. **激光出光门禁与实时急停零触碰**：模型账本只管文本、音频和画布素材，不接触 `laser-device`；任何加工发送继续走预览落盘、材料安全门禁 `evaluate_material`、当场固件行程/气泵/`M3` 超速复核、物理 `.gcode` SHA-256 重算、`confirmed=true` 与 `require_r3_authority` 桌面审批；`laser-api` 8 个回环预留连接槽与 `0x18` 实时急停通道不受任何长耗时生图影响。

---

## 6. 分期实施路线图（Phase 1 → Phase 4）与验收基线

> **唯一进度真源**：本规划不另建独立 `*-todo.md`，所有实施项统一在下表按 `PR-01`～`PR-12` 勾选追踪（状态约定：`[ ]` 待开始 / `[~]` 进行中 / `[x]` 已完成 / `[-]` 暂缓）；每完成一小步顺手更新状态与对应提交号。

| 编号 | 阶段 | 任务摘要 | 状态 | 对应提交 |
| --- | --- | --- | :---: | --- |
| `PR-01` | Phase 1 | `check-crate-layers.mjs` 登记并新建 Rank 0 `crates/moss-ai-protocol`（6 项公共方言、无鉴权防 SSRF 下载器与三级 `ModelCapability` 能力打标） | `[ ]` | — |
| `PR-02` | Phase 1 | 激光域（`draw_ai_cloud`、`feedback.rs`）与语音域（`moss-voice-providers`、`moss-voice`）切换复用 `moss-ai-protocol`，修复 `dashscope.rs` UA/IPv6 口径漂移 | `[ ]` | — |
| `PR-03` | Phase 1 | Phase 1 单测与双域零回归验证、增量复审、同步 `architecture.md` / `CHANGELOG.md` 并 `--finish` 定锚 | `[ ]` | — |
| `PR-04` | Phase 2 | `laser-runtime::provider_registry` 落地 `ai_registry` 与 `app_secrets` 事务读写、三道防误带密钥门禁与存量配置非破坏聚类导入 | `[ ]` | — |
| `PR-05` | Phase 2 | 接入 `/api/ai/providers*` 桌面独占路由、`local_gateway`（Magpie / Ollama `/api/show` / One-API）预设及画板/语音槽位引用解析 | `[ ]` | — |
| `PR-06` | Phase 2 | 前端供应商账本界面、画板与语音中心能力分组 Combobox 与手填兜底、浏览器回归、增量复审并 `--finish` 定锚 | `[ ]` | — |
| `PR-07` | Phase 3 | 落地 Chat 多模态出图（`chat/completions` + `modalities`）与 Google `gemini_native`（`x-goog-api-key` + `:generateContent`）协议 | `[ ]` | — |
| `PR-08` | Phase 3 | 落地百炼 `X-DashScope-Async: enable` 与通用可取消异步任务轮询器（90 秒共享总预算、`task_id` 白名单与前端取消联动） | `[ ]` | — |
| `PR-09` | Phase 3 | Phase 3 回环桩单测、同步 `api-contracts.md` / `safety.md` / `draw-ai-design.md`、增量复审并 `--finish` 定锚（真密钥联调另待授权实测） | `[ ]` | — |
| `PR-10` | Phase 4 | 内置语音对话/视觉/云端合成与识别全面接入账本热替换管线（改密不断连、切槽清内存暂存图与历史图） | `[ ]` | — |
| `PR-11` | Phase 4 | 无状态文本槽（`voice_llm` / `draw_text`）开放单层可选 `fallback`（严守 `400/401/403` 不盲试、付费生图不重发、含图轮不降级纯文本红线） | `[ ]` | — |
| `PR-12` | Phase 4 | Phase 4 切备红线与热替换回归矩阵、同步文档与 `CHANGELOG.md`、增量复审并 `--finish` 全量收口 | `[ ]` | — |

分四期小步推进，每期结束均保证工作区独立编译全绿、契约自洽，可按仓库规则跑过 `node scripts/verify.mjs --finish`、经异构子代理增量复审（≤ 3 轮）后做一次本地 `git commit` 定锚。

### Phase 1：Rank 0 公共协议层 `moss-ai-protocol` 与双域重复方言收口

- **目标**：只做纯内部抽离与统一，消除 `laser-api` 与 `moss-voice-providers` / `moss-voice` 的 6 项重复方言与 SSRF 下载代码，修复 `dashscope.rs` `User-Agent` 大小写与 IPv6 公网判定口径漂移，落地 `ModelCapability` 三级能力判定纯函数。
- **涉及 crate / 文件**：
  - 登记与清单：`scripts/check-crate-layers.mjs`（`LAYERS` 新增 `"moss-ai-protocol": { rank: 0 }`）、根 `Cargo.toml`、`crates/moss-ai-protocol/`（新建，`blocking` / `async` 可选特性）；
  - 激光域替换：`crates/laser-api/Cargo.toml`、`crates/laser-api/src/draw_ai_cloud.rs`、`crates/laser-api/src/draw_ai_cloud/{text,download}.rs`、`crates/laser-api/src/feedback.rs`（统一 `User-Agent: moss/<ver>`）；
  - 语音域替换：`crates/moss-voice/Cargo.toml`、`crates/moss-voice/src/models/{gateway,listing,url}.rs`、`crates/moss-voice-providers/Cargo.toml`、`crates/moss-voice-providers/src/{openai,vision,dashscope}.rs`；
  - 文档同步：`docs/developer/architecture.md`（§2 分层表）、`CHANGELOG.md`。
- **对外契约影响**：**零变更**（HTTP 路由、Tauri 命令、`settings.json` 与 `app_secrets` 100% 不变）。
- **验证与验收清单**：
  - `node scripts/check-crate-layers.mjs`、`scripts/tests/crate-layers.test.mjs` 与 `cargo test -p laser-contracts --test type_boundary` 全绿；
  - `moss-ai-protocol` 单测：覆盖 6 类平台关思考参数、400/422 切 `max_completion_tokens` 仅在拿到合法非内嵌错误正文后写缓存、3 类 HTTP 200 内嵌错误识别、百炼全系域名与 `token-plan.*` 归一化、30+ 组 IPv4/IPv6 特殊地址 SSRF 拦截与同源回环测试桩放行、OpenRouter/Ollama 元数据解析 + 40+ 模型 ID 确定性能力打标 + 用户手动覆盖优先级；
  - `cargo test -p laser-api -p moss-voice -p moss-voice-providers` 既有回环桩测试零回归。

### Phase 2：Rank 1 统一供应商账本、防误带密钥门禁与桌面界面接入

- **目标**：在 `laser-runtime` 落地 `provider_registry`（`settings.json::ai_registry` + `app_secrets` `ai.provider.<id>.*` 事务读写、源站隔离防误带门禁、槽位引用解析与存量配置非破坏聚类导入），打通 `/api/ai/providers*` 管理接口、`local_gateway`（Magpie / Ollama `/api/show` / One-API）预设接入，以及画板与语音中心的槽位引用选择界面。
- **涉及 crate / 文件**：
  - 后端存储与解析：`crates/moss-ai-protocol/src/registry.rs`、`crates/laser-runtime/src/{lib.rs,provider_registry.rs,jev_feedback.rs}`；
  - HTTP 路由与门禁：`crates/laser-api/src/{lib.rs,routes.rs,routes/system.rs,access.rs,process_trace.rs,draw_ai_cloud.rs}`、`crates/laser-contracts/src/draw_ai.rs`（`DrawAiEditRequest` 补充可选 `expected_provider_id` / `expected_origin`）；
  - 语音设置桥接：`crates/moss-voice/src/settings/`、`crates/moss-voice-host/src/builtin/`、`crates/laser-host/src/`（注册账本更新通知钩子）；
  - 前端界面：`frontend/src/aiProviders.js`（新建纯逻辑）、供应商账本管理组件、`frontend/src/components/draw/DrawAiSettingsPanel.jsx`（支持“从供应商账本选择”与“独立配置”切换 + 能力分组 Combobox）、语音中心模型/视觉/Jev 分区引用选择器；
  - 文档同步：`docs/developer/{api-contracts.md,safety.md,frontend-behavior.md}`、`CHANGELOG.md`。
- **对外契约影响**：
  - 新增 `GET / POST /api/ai/providers`、`POST /api/ai/providers/test`（`action: "test" | "models"`，返回带 `capabilities` 的模型清单）、`POST /api/ai/providers/import-legacy`（`dry_run: true | false`），写操作与测连仅限操作者（桌面主窗口），全部列入过程记录脱敏/不记正文名单；
  - 既有 `/api/draw/ai-settings`、`voice_*`、`/api/jev/*` 保持 100% 向前兼容。
- **验证与验收清单**：
  - 存储与门禁单测：存量 `settings.json` + `app_secrets` 不导入直接运行 100% 兼容；`import-legacy` 同源同密钥正确聚类且保留旧键；改供应商 `base_url` 跨源站未换/清密钥返回 400 `origin_changed_requires_key_reset`；篡改磁盘 `settings.json` 的 `base_url` 被 `key_origin` 复核拦下；损坏 `ai_registry` JSON 触发 fail-closed 400；局域网/语音/MCP 桥调写接口 403；`local_gateway` 自环指向 MOSS 端口被拒，同源回环与公网外链 SSRF 边界测试通过；
  - 前端单测与 Playwright 浏览器测试：新增/编辑/停用供应商、手工改模型能力徽章刷新不丢、画板生图槽置顶 `image_gen` 且支持手填未列出百炼生图模型、语音大模型槽选无 `tool_use` 或纯 `reasoning` 模型出现对应提示、换源站强制重填密钥、只读端无编辑控件；
  - 本机实测（未实跑前标 `unverified`）：本机拉起 `magpie`（`127.0.0.1:3425`）与 `ollama`（`127.0.0.1:11434`）核验免密连接与 `/api/show` 能力标签读取。

### Phase 3：Chat 多模态出图、Gemini 原生 `generateContent` 与异步任务轮询生图

- **目标**：落地 §4.2 与 §4.3 两大生图协议及可取消轮询器，打通 Nano Banana / Gemini Image 系列（中转 Chat 多模态与官方 `gemini_native` 直连）以及百炼 `wan2.x` / 通用异步任务生图与改图。
- **涉及 crate / 文件**：
  - `crates/moss-ai-protocol/src/image_{chat,gemini,async_task}.rs`；
  - `crates/laser-contracts/src/draw_ai.rs`、`crates/laser-api/src/draw_ai_cloud/{mod,images}.rs`、`crates/laser-api/src/routes/workflow.rs`（含可选 `POST /api/draw/ai-cancel`）；
  - `frontend/src/{drawAiGenerate.js,components/draw/DrawAiSettingsPanel.jsx,components/draw/AiGenerateModal.jsx}`；
  - 文档同步：`docs/developer/{api-contracts.md,safety.md}`、`docs/integration/draw-ai-design.md`、`CHANGELOG.md`。
- **对外契约影响**：`ProviderProtocolFamily::GeminiNative` 正式启用；生图通道支持 `Auto / ImagesEndpoint / ChatMultimodal / AsyncTask`；画板生图弹窗点「取消」同步通知后端中止轮询等待。
- **验证与验收清单**：
  - 回环 HTTP 桩单测：Chat 多模态 3 种图片载荷提取与外链 SSRF 拦截；`gemini_native` 断言密钥仅出现在 `x-goog-api-key` 头且 URL 零查询参数、`SAFETY` 阻断中文提示、生图/改图/`simple_svg` 全通；百炼异步任务 `X-DashScope-Async: enable` 提交、`task_id` 非法字符（`../`、`?`）拦截、`PENDING → RUNNING → SUCCEEDED` 轮询与 OSS 无鉴权下载、`FAILED` 立即中止不重发、90 秒共享总预算超时 504、取消信号 200 ms 内释放 `draw_ai_busy`、异步轮询进行中 `/api/safe-action` 急停响应不受阻塞；
  - 真实密钥联调验收（软件检查通过标 `unverified`，待用户授权填真密钥实测）：Google Gemini / OpenRouter 实测 Nano Banana 文生图与选图局部改图，阿里云百炼实测 `wan2.x` 异步文生图落画布并走完 `/api/draw/preview` 预览闭环。

### Phase 4：内置语音全链路热替换联动与可选主备兜底（Failover Group）

- **目标**：内置语音对话（`OpenAiLlm`）、视觉（`OpenAiVision`）、千问/OpenAI 云端合成与识别全面接入账本热替换管线（改账本密钥或切槽位无需重启内置语音服务、不断连在线小智），并在无状态文本槽（`voice_llm`、`draw_text`）开放单层可选 `fallback` 备用绑定。
- **涉及 crate / 文件**：
  - `crates/moss-voice-host/src/builtin/{conversation,lifecycle,vision}.rs`、`crates/moss-voice-server/src/conversation/{service,turn_llm}.rs`；
  - `crates/laser-api/src/draw_ai_cloud.rs`（`draw_text` 槽位 `simple_svg` / `ai-parse-instruction` 单层切备）；
  - `frontend/src/components/voice/`、账本槽位备用选择器；
  - 文档同步：`docs/developer/{api-contracts.md,safety.md}`、`CHANGELOG.md`。
- **对外契约影响**：`SlotBinding::RegistryRef` 启用可选 `fallback` 字段（仅限允许切备的无状态槽位；`draw_image` 槽后端直接拒绝配置自动超时重发 `fallback`）；过程记录与语音诊断事件新增脱敏 `fallback_used: bool` 标记。
- **验证与验收清单**：
  - 切备红线单测矩阵：主槽 `429 / 502 / 503 / 建连拒绝 / 首字超时（未吐字）` 精确切备用槽 1 次并成功返回；主槽 `400 / 401 / 402 / 403 / 404 / 422` **断言备用槽收到 0 次请求**；`has_images == true` 含图轮次主槽超时**断言备用槽收到 0 次请求**且发出隐私阻断警告；流式吐出第 1 个字后断流**断言不重放**；付费生图 `draw_image` 超时**断言绝不重发**；
  - 热替换安全单测：在线会话期间轮换账本密钥或切换 `voice_llm` 所指供应商，下一轮对话立即用新凭据生效，内存暂存照片 `VisionPhotos` 与会话历史图片同步清空（延续 `safety.md` §4.12），在途轮次不腰斩，`TurnGate` 门禁完整生效；
  - 全量收尾验证：执行 `node scripts/verify.mjs --finish` 全绿收口。

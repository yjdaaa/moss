# 统一模型供应商账本与 Jev 加工反馈接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§3.2c`、`§3.14` 编号）。

### 3.2c 统一模型供应商账本

[协议类型](../../../crates/moss-ai-protocol/src/registry.rs)区分供应商记录、模型条目和用途绑定。供应商只记录凭据策略、范围和代次，槽位按供应商与模型 ID 引用，主备分别冻结预期范围。表结构见[数据库结构 §3.22](../db-schema.md)，密钥、迁移、切备与负向断言见[安全规范 §4.14](../safety/ai-providers.md)。

- **模型发现与刷新**。能力按手工覆盖、上游元数据、确定性 ID 规则取值，未知留空。能力与可调用端点分开，音频模态不能证明支持转写或合成接口。公开目录仅叠加展示，不能扩大端点权限。
  - 上游分页中断保留未覆盖的旧条目。写回时以事务内最新记录复核启用态、范围和密钥代次，再合并手填与覆盖项。超过目录上限按槽位引用（含改图与备用）、手填、能力覆盖、自动发现的顺序保留，见 [merge_model_catalog](../../../crates/moss-ai-protocol/src/capability.rs)。
  - 允许手填合法模型 ID。生图和改图分别优先相应能力，百炼补充原生预设；文本优先轻量对话，语音对话提示工具能力与推理延迟风险，识图优先视觉能力。排序见 [rankSlotModelCandidates](../../../frontend/src/shared/ai/aiSlotMatching.js)，标签不能代替实际识图探针。

- **权限与零留痕**：除 `GET /api/ai/readiness` 返回不含地址、密钥与模型目录的最小就绪态摘要（供 CLI / 局域网查询，附带 `voice_sync` 状态）外，全部 `/api/ai/providers*` 与 `/api/ai/slots/*` 路由强制要求 `CallerContext::Desktop`（局域网 `403 lan_read_only`，未带桌面会话的回环/语音/MCP 桥/网关 `403 desktop_session_required`），并在鉴权与 JSON 解析前按路径前缀整条排除 `ProcessTrace`。
- **单项/增量端点（请求体 ≤ 64 KiB）**：
  - `GET /api/ai/providers`（只读快照，不回传明文密钥，每条 `RegistryProviderView` 在 `has_key == true` 时附带后端实时计算的脱敏头尾摘要 `key_hint?`［`<12` 字符返 `••••`，豆包旧 `APPID:Token` 隐藏数字 APPID，绝不回传明文，清空后省略；`GET /api/ai/readiness` 绝不含 `key_hint`］，附带 `voice_sync`，每条记录含可选 `vendor_id` / `region_id`［`None` 时省略序列化］）；
  - `POST /api/ai/providers`（新增供应商，接受可选 `vendor_id?` / `region_id?`）；
  - `PUT /api/ai/providers/{id}`（必填完整对象 `{ name, protocol, vendor_id?, region_id?, gateway_preset?, enabled, base_url, key_requirement, key_action: { action: "keep"|"set"|"clear", value? }, expected_registry_revision }`，其中 `vendor_id` / `region_id` 显式传入时经 `moss_ai_protocol::catalog::validate_vendor_region_for_provider` 强校验［未知厂商、非该厂商区域、协议错配、区域源站/路径错配、仅传 `region_id` 缺 `vendor_id` 或非字符串类型均返 `400 invalid_input`］，
  - 未传时经 `infer_vendor_and_region` 按 `base_url` 与 `protocol` / `gateway_preset` 自动推导落库［仅当 URL 命中厂商的 `legacy_protocol == Some(protocol)` 时采用 URL 识别结果，否则回退协议族默认厂商且 `region_id = None`，保证推导结果 100% 通过 `validate_vendor_region_for_provider`；`PUT` 修改 `base_url` / `protocol` / `gateway_preset` 且未显式指定 `vendor_id` 时重推导防漂移，仅改名称/启停/密钥时保留原值；启动迁移时同步推导填入；SQLite v27 迁移 在 `RuntimeDb::migrate()` 事务内对 `ai_providers` 无损增量新增可空 `vendor_id TEXT` / `region_id TEXT` 列并保留全部既有列以兼容回退，仅对 `vendor_id IS NULL` 的存量行幂等回填］；
  - `protocol` 即 `ProviderProtocolFamily` 取 `"openrouter" | "openai_compat" | "dashscope" | "gemini_native" | "local_gateway" | "typesafe" | "doubao_ws" | "edge_tts" | "gpt_sovits" | "deepgram" | "fish_audio" | "elevenlabs" | "assemblyai"`（2026-12-23 新增四个只准连官方源站、密钥必填的云端语音协议：`deepgram` 用于 `voice_asr`（`wss://api.deepgram.com/v1/listen`）与 `voice_tts`（`POST https://api.deepgram.com/v1/speak`，只收 `aura-*` 英文模型），两条线路共用同一账号、密钥与 `CredentialBindingScope`，均为 `Authorization: Token`；`fish_audio` 仅 `voice_tts`、`https://api.fish.audio`、Bearer，模型名按白名单校验，音色 ID 可空；`elevenlabs` 仅 `voice_tts`、`https://api.elevenlabs.io`、`xi-api-key`，音色 ID 可空（用内置默认音色）；
  - `assemblyai` 仅 `voice_asr`、`wss://streaming.assemblyai.com/v3/ws`、`Authorization` 直接放密钥不加前缀，填 `https://api.assemblyai.com` 时归一到流式源站；2026-12-21 第 6A 批新增 3 个专用语音协议：`doubao_ws` 仅 `voice_asr`/`voice_tts`、单框密钥兼容 API Key 与旧版 `APPID:Token`、`wss://` 或仅回环 `ws://`；`edge_tts` 仅 `voice_tts`、免密官方 `wss://` 或回环 `ws://`、`AuthHeaderScheme::None`；`gpt_sovits` 仅 `voice_tts`、可选 Bearer 密钥、仅私网/回环 `http://` 或公网 `https://`、剥尾 `/tts`，其余 6 个非语音槽位及画板/决策/HTTP 上游全部显式拒绝）；
  - `typesafe` 默认 `base_url` 为 `https://api.typesafe.ai/v1`、预设决策端点 `https://api.typesafe.ai/v1/systemone`、默认模型 `jev-latest` 且强制 `key_requirement: "required"` + `Authorization: Bearer`，基础地址查询串拦截 `?api-key=` 等密钥参数；`deny_unknown_fields` 缺 `key_action` 返回 400；已有密钥修改协议或地址须为 `set|clear`，否则 `400 binding_scope_changed_requires_key_reset`）；
  - `DELETE /api/ai/providers/{id}`（`{ expected_registry_revision, unbind_in_use? }`，引用中返 `409 provider_in_use` 并附 `detail.bound_slots`；`unbind_in_use: true` 时在同一事务里把主用它的槽位改成未绑定、只作备用的去掉备用，再删除供应商与密钥，2026-12-24，n253）；版本冲突均返 `409 registry_revision_conflict`（附 `detail.current_revision`）；
  - `POST /api/ai/providers/{id}/key/reveal`（无请求体，仅桌面主窗口，返回 `result.api_key` 明文，`no-store` 且不进过程记录；供应商不存在 `404 provider_not_found`，没存密钥 `400 missing_api_key`，非 POST `405`；2026-12-24，n249）；
  - `POST /api/ai/providers/test`（`{ provider_id? | draft?: { protocol, gateway_preset?, base_url, key_requirement, api_key? } }`，锁外发网，仅用户显式点击触发，绝不自动发付费探测；
  - 可查协议一律免费只读 GET（总时限 10 秒，建连上限 8 秒且严格短于总时限，响应体上限 4 MiB，禁重定向，不自动重试，单鉴权头）：`openrouter` 仍查 `/key`，`typesafe` 只查 `GET https://api.typesafe.ai/v1/models`（0 次 `POST /v1/systemone`），`openai_compat` / `dashscope` / `gemini_native` / `local_gateway` 查模型列表；成功时 `mode` 为 `account_only`、文案「账号检查通过，未测试具体模型」；上游 404 返回「这家不提供模型列表，请到具体功能里测试模型」（`502 provider_test_failed`）；
  - 路径或地址非法返回 `400 invalid_input` 且 0 次发网；`doubao_ws`/`edge_tts`/`gpt_sovits`/`deepgram`/`fish_audio`/`elevenlabs`/`assemblyai` 不做账号检查，0 次发网诚实返回 `400 provider_test_unsupported_protocol`［已保存供应商仍先核验账本完整性与绑定范围］）；
  - `POST /api/ai/providers/{id}/models/refresh`（三级发现：OpenRouter 双接口 8 秒预算、`typesafe` 单次只读 GET（见下），`doubao_ws`/`edge_tts`/`gpt_sovits`/`deepgram`/`fish_audio`/`elevenlabs`/`assemblyai` 均 0 次发网直接返回静态内置预设、Magpie `?kind=image`、Ollama `/api/tags` + 3 秒有界 `/api/show`、Gemini `x-goog-api-key` 分页、OpenAI/百炼至多 5 页并标 `partial_refresh`，自定义地址至多 1 次免费 GET `/models` 且零多协议扇出，保留手填模型与能力覆写）；
  - `PUT / DELETE /api/ai/providers/{id}/models/{model_id}`（`model_id` 须百分号编码，手工增删模型与能力覆写）；
  - `PUT /api/ai/slots/{slot}`（`{ binding, expected_registry_revision }`；`binding` 为 `{"mode":"unbound"}` 或 `{ mode: "registry_ref", provider_id, model_id, expected_binding_scope, extras?（edit_model_id / image_dialect / voice / speed / prompt_text［仅 `voice_tts` + `gpt_sovits` 允许非空，≤500 字符且禁控制字符］）, fallback?（含 cloud_egress_confirmed） }`；
  - 全部 8 槽开放：`draw_image` / `draw_text` / `laser_feedback` / `voice_llm` / `voice_vision` / `voice_tts` / `voice_asr` / `voice_jev`，写入准入、历史绑定漂移复核与运行期有效 URL 推导统一由 `moss_ai_protocol::catalog`（`slot_spec` / `validate_slot_admission` / `resolve_slot_effective_url`）唯一真源驱动且旧库漂移运行期 fail-closed：
  - 其中 `laser_feedback` 与 `voice_jev` 后端收口为仅允许 `[openrouter, typesafe, local_gateway]`［拒绝 `openai_compat` / `dashscope` / `gemini_native`；`openrouter` 强制校验官方 `https://openrouter.ai:443` 与合法 `typesafe/jev-*` 模型，`typesafe` 强制校验 `https://api.typesafe.ai:443` 与合法 `jev-*` 模型，`local_gateway` 强制本机回环且须填基础地址（如 `http://127.0.0.1:3425/v1`），拒绝以 `/systemone`、`/decisions`、`/models`、`/chat/completions` 等操作后缀结尾的地址（防止与绑定范围指纹不一致），其余 6 个非决策槽位显式拒绝 `typesafe`］，`voice_tts` / `voice_asr` 按协议族直接拒绝 `openrouter`（含自定义中转域名）及纯对话网关域名，`voice_asr` 显式拒绝 `dashscope` 与百炼官方域名，
  - `voice_asr`/`voice_tts` 拒绝 `*-realtime*`/`*-filetrans*` 模型且 `dashscope` 下 `qwen3-tts*`/`qwen-tts*` 走 `multimodal-generation/generation`（仅传 `text`/`voice`、≤600 字、忽略语速、禁声音克隆），`draw_image`（`dashscope` 协议下）/`voice_tts`/`voice_asr` 按 `NoTokenPlanCredential`（`requires_no_token_plan_for`）统一拦截 `token-plan.*` 域名与 `sk-sp-` 套餐密钥，单层 `fallback` 仅开放 `draw_text` 与 `voice_llm`）。数据库未启用返 503；
  - 常见错误码另含 `provider_not_found`（404）、`provider_limit_reached` / `invalid_input` / `fallback_not_allowed` / `provider_disabled` / `self_loopback_port_forbidden` / `missing_api_key`（400）、`voice_probe_unavailable`（503）、`effective_url_scope_mismatch` / `secret_binding_scope_mismatch`（403）、`slot_binding_scope_mismatch` / `draw_ai_cancelled`（409）、`ai_probe_busy`（429）、`registry_corrupted_or_inconsistent` / `registry_db_error`（500）、`provider_test_failed` / `provider_refresh_failed` / `slot_test_failed`（502）。
- **TypeSafe 模型刷新（r127）**。
  - 目录 `discovery: "openai_models"`，前端确认新增后或点击「刷新列表」调用刷新接口。
  - 只发 1 次免费 `GET https://api.typesafe.ai/v1/models`，单 Bearer 头，10 秒，禁重试和重定向。
  - 解析 `data` 数组或顶层数组，按 `id` 校验并保序去重，仅保留合法 `jev-*`，显示名取 `display_name` 或 `name`，来源 `upstream_metadata`，能力与端点为空。
  - 上游 401/403 返回 `502 provider_refresh_failed` 并提示检查密钥与权限，重定向和其他 4xx 同样报错。
  - 网络超时、连接失败、5xx、非 JSON 或无合法模型时返回 `200`，`result.partial_refresh=true`、`discovered_count=5`，合并内置 `jev-latest`、`jev-preview`、`jev-1.16.0`（LTS）、`jev-1.14.0`、`jev-1.13.0` 并保留旧条目，界面明确显示回退。
  - 成功在线刷新时 `partial_refresh=false`。
- **第 6B 批迁移**。
  - 移除 `POST /api/ai/providers/import-legacy`，宿主启动时自动迁移。
  - 解绑只接受 `{"mode":"unbound"}`，旧模式无别名。
  - `POST /api/ai/providers/cleanup-legacy` 仅保留一版，请求体只含 `{ expected_registry_revision }`。
  - 未初始化返回 `400 invalid_input`，版本冲突返回 `409 registry_revision_conflict`。仅实际删除时递增版本。
  - 后端自行枚举并删除所有命中白名单的旧模型密钥（含精确名 `voice.tts.key_origin`），返回 `deleted_secret_names`、`registry_revision` 和 `voice_sync`，移除 `skipped_referenced_names`。
  - 6C 连同 `moss-voice` 旧设置类型和 `legacy_projection_parity` 一并删除。
- **画板与 Jev 接入**：
  - `GET /api/draw/ai-settings` 扩展返回 `draw_image`、`draw_edit`、`draw_text` 四态就绪度（`unconfigured | ready | disabled | invalid`，与 `GET /api/ai/readiness` 一致经 `inspect_slot_binding` 复核准入与凭据，如百炼 `draw_image` 轮换为 `sk-sp-` 套餐密钥或范围漂移时准确报 `invalid` 而非误报 `ready`）与 `registry_revision`；
  - `draw_text` 为 `disabled | invalid` 时前端与后端均直接中止，严禁回退付费改图；`draw_text`（`simple_svg` 与 `ai-parse-instruction`）支持单层 `fallback`，与主槽严格共享 2 次总发送上限与单次超时预算；`RegistryRef` 改图强制校验完整 `expected_target`（含协议、源站、租户路径与 `registry_revision`，漂移返 `409 draw_ai_target_changed` 且 0 次上传，前端刷新后重弹确认）。
  - 加工反馈使用 `laser_feedback`，详见 §3.14。
- **槽位测模型（`POST /api/ai/slots/{slot}/test`）**：
  - 桌面独占，请求体 ≤ 64 KiB 且拒绝未知字段，字段为 `{ provider_id, model_id, for_edit?（默认 false，仅 `draw_image` 合法）, extras?（必须是对象）, expected_registry_revision? }`。
  - 批量实测给每项带同一账本版本，在准入与推理发网前检查，不匹配返回 409 并停止剩余测试。
  - 与账号检查、模型刷新共用 `provider_admin_probe = 2`，满额 `429 ai_probe_busy`。
  - 只测本次传入的主模型，不改槽位绑定，不走备用模型；未绑定的槽位也可以测。
  - 云端真测总时限 20 秒，本机网关 30 秒，建连不超过 10 秒（总时限不超过 10 秒时建连再短 2 秒、至少 1 秒）；超时、断连、429 与 5xx 不自动重发。
  - `draw_text` 复用正式文字调用，提示词为「请只回复 OK」，`max_tokens` / `max_completion_tokens` 为 512，仅在 400/422 明确拒绝参数时改参重试 1 次。
  - 有正文则 `mode` 为 `model_probe`、文案「模型可用」；只有思考内容则文案「模型可用，但思考占满输出」，并预警「通了，但思考占满输出（日常建议换轻量非思考模型）」。
  - `voice_jev` 发送极简 noul 是非题，校验 `answers.is_test.noul` 落在 0 到 1；耗时超过 0.75 秒时预警语音筛选可能跳过。
  - `laser_feedback` 复用原来的 7 分类题，并校验分类与置信度。
  - `draw_image`（含 `for_edit: true`）绝不调用生图接口，10 秒共享预算内只读免费 GET，响应体上限 4 MiB，`mode` 为 `account_only`。
  - OpenRouter 先查 `/key`（401/403 即鉴权失败，不得因 `/models` 或 `/images/models` 返回 200 放行），再查 `/images/models`，该接口失败或 404 时才回退 `/models`。
  - Magpie 本机网关在主列表未命中时于同一 10 秒预算内补查 `/models?kind=image`；OpenAI 兼容与百炼按 `has_more` + `last_id` 至多翻 5 页；Gemini 按 `nextPageToken` 至多翻 5 页。
  - Gemini 从第 2 页起拉取失败、Magpie 生图列表失败，或兼容/百炼后续页拉取失败，或翻满 5 页仍未命中时，`in_catalog` 为 false 并预警「无法确认模型是否在远端生图列表中，可在画板直接生成验证」，不把后续页失败当成整次检查失败。
  - `in_catalog` 只表示本次远端列表命中 `model_id`，不含已保存模型或内置预设；未命中但属于内置预设时 `in_catalog` 为 false 并带 `in_builtin_preset: true`，`message` 仅写「账号检查通过」，预设说明只在 `warning` 中提示可在画板直接生成验证。
  - 列表接口 HTTP 404 返回 `502 slot_test_failed`，文案「该服务商不提供模型列表接口（HTTP 404），无法通过免费检查确认账号，请直接在画板生成验证」，不表示账号检查通过。
  - 百炼 `draw_image` 若存的是 `sk-sp-` 套餐密钥，发网前返回 `400 invalid_input` 且 0 次发网。
  - `voice_llm` / `voice_vision` / `voice_asr` / `voice_tts` 走正式语音链路，不改槽位绑定、不走备用模型。
  - 未挂载语音测试模块时在抢并发许可前返回 `503 voice_probe_unavailable`（「当前运行模式未挂载语音测试模块」），0 次发网。
  - 云端总时限 20 秒，本机网关与 `gpt_sovits` 30 秒，建连 10 秒；超时、429 和 5xx 不自动重发。
  - `voice_llm` 用流式对话加一个查时间工具，输出上限 512，并附带日常关闭思考参数。
  - 超时、429、5xx 与断连不重发，仅在 HTTP 400/422 明确拒绝 `max_tokens` 或关闭思考参数时改参再发 1 次。
  - 收到工具调用或正文即通过；只回正文时通过并预警「能聊天，但未触发工具调用，可能不支持或不稳定使用工具」；仅思考、无正文时通过并预警「通了，但思考占满输出（日常建议换轻量非思考模型）」；云端耗时超过 8 秒再预警首字预算。
  - `voice_vision` 用 32×32 PNG 问「什么颜色？」，附带日常关闭思考参数，输出上限 512，不把日常看图的 512→2048 思考放宽带进这次测试。
  - 通常发 1 次；仅遇 HTTP 400/422 明确要求流式或拒绝参数（如关闭思考、`max_tokens`）时改参重发，总计最多 2 次；超时/429/5xx/断连绝不重发。
  - 只有思考内容时通过并预警「通了，但思考占满输出（日常建议换轻量非思考模型）」。
  - `voice_asr` 用 1 秒非静音正弦音走正式识别，文字可以为空；HTTP 200 的 HTML 网页不算识别成功。
  - `voice_tts` 用当前 `extras`（音色、语速 0.5～2.0、`gpt_sovits` 的 `prompt_text`）合成「你好」，成功时响应多一个 `audio_data_url`（`data:audio/wav;base64,...`，不超过 2 MiB，不含密钥）。
  - `voice_asr` / `voice_tts` 拒绝 `-realtime` / `-filetrans`，百炼 `sk-sp-` 套餐密钥发网前 `400 invalid_input`。
  - 取消为 `409 draw_ai_cancelled`，参数错误为 `400 invalid_input`，上游失败为 `502 slot_test_failed`（文案脱敏，不回显密钥）。
  - 四个语音槽（`voice_llm` / `voice_vision` / `voice_asr` / `voice_tts`）失败时，有上游状态码则在 `detail` 透出 `http_status`，没有状态码则省略该字段。
- **语音来源**。按[宿主解析器](../../../crates/moss-voice-host/src/builtin/registry_bridge.rs)与[对话装配](../../../crates/moss-voice-host/src/builtin/conversation.rs)选择主来源，临时接管不写入永久账本。未绑定不读取旧配置，失配阻断，禁止静默转付费云端。
  - 对话由 Colab 临时接管时只允许用原账本主模型作单层备用，否则解析 `voice_llm`。识图总开关、Colab、专用来源、跟随对话与自动选择顺序见[语音安全 §4.12](../safety/voice.md)。
  - 合成依次考虑 Colab、已启用的受管克隆、就绪的本地合成、`voice_tts`。识别先用就绪的本地识别，再看 `voice_asr`。本地合成兜底与云端主备分开。
  - 语音决策先看本地 OneJev / Laya，云端走 `voice_jev`；加工反馈见 §3.14。不得借用对话密钥。
- **语音热同步契约**：
  - 账本写操作在释放全部数据库锁后经 `RegistrySyncNotifier` 同步至运行中内置语音服务并在响应中返回 `voice_sync`（`saved_registry_revision`、`applied_voice_registry_revision`、`applied_mode` 取值 `not_running` / `pending` / `unchanged` / `hot_swapped` / `hot_swapped_with_revoked` / `restarted` / `echo_mode` / `error`、`last_sync_error`、`revoked_slots`）；
  - 空闲可拿 `lifecycle` 锁时微秒级按 5 槽指纹选择性热换（仅重建变动槽位，合成与识别按服务实际在用的是云端还是本地判断、不看本地模型是否已装好，也不会顺手启用刚装好的本地模型；绝不无故清图或重复预热云端 TTS），锁忙或回声模式三槽补齐需整机重启时立刻返回 `pending` 并交后台合并线程完成后回写快照；对话服务启动成功时按启动前读到的账本版本写成 `restarted`，清掉上次的 `last_sync_error`（n249）；槽位因停用/删键/失配失效时立即注入 `Revoked*` 阻断下一轮出站；云端写入统一经账本，桌面命令见下文。
  - `voice_jev` 绑定 `typesafe` 时有效端点归一化至 `https://api.typesafe.ai/v1/systemone`（默认模型 `jev-latest`），本地 OneJev / Laya、OpenRouter 与 TypeSafe 承担完全相同的全量 `VoiceJevFilter` 任务（n238）。
- **纯只读静态厂商与槽位目录（`GET /api/ai-providers/catalog`）**：
  - 沿用 `CallerContext::Desktop` 桌面独占门禁（局域网 `403 lan_read_only`，未带桌面会话的回环/语音/MCP 桥/网关 `403 desktop_session_required`），其他 HTTP 方法返回 `405`，并在鉴权与解析前由 `UNTRACED_ROUTES` 整条排除 `ProcessTrace`。
  - 纯内存静态返回 `200 { success: true, result: { version: 1, vendors, slots, wires } }`（零敏感字段、零外发网络、零数据库读写，对既有路由零破坏性变更）：`vendors[]` 含 `{ id, name, legacy_protocol, keys_url, auth_scheme, key_shape, key_prefix_hints, discovery, official_only, is_local, gateway_preset, regions: [{ id, label, endpoints: [{ wire, base_url }], extra_allowed_origins }], static_models: [{ id, label, capabilities }] }`，收录账本协议厂商 `openrouter`、`typesafe`、`openai`、`dashscope`（`cn_beijing` / `cn_qianwen_maas` / `intl_singapore` / `token_plan`）、`gemini`、
  - `siliconflow`（`cn` `https://api.siliconflow.cn/v1` / `intl` `https://api.siliconflow.com/v1`）、`deepseek`（`default` `https://api.deepseek.com/v1`）、`moonshot`（`global` `https://api.moonshot.ai/v1` / `cn` `https://api.moonshot.cn/v1`）、`zhipu`（`api` `https://open.bigmodel.cn/api/paas/v4` / `coding` `https://open.bigmodel.cn/api/coding/paas/v4`）、`minimax`（`global` `https://api.minimax.io/v1` / `cn` `https://api.minimaxi.com/v1`）、
  - `volcengine`（`api` `https://ark.cn-beijing.volces.com/api/v3` / `coding` `https://ark.cn-beijing.volces.com/api/coding/v3` / `agent` `https://ark.cn-beijing.volces.com/api/plan/v3`）、`xai`（`default` `https://api.x.ai/v1`，前缀提示 `xai-`）、`groq`（`default` `https://api.groq.com/openai/v1`，含 `openai_chat` + `openai_transcribe`，前缀提示 `gsk_`）、`custom_openai_compat` 及本机回环预设 `magpie` / `ollama` / `one_api` / `custom_loopback`，
  - 另含专用语音与本地引擎条目（`doubao`、`edge_tts`、`deepgram`、`fish_audio`、`elevenlabs`、`assemblyai`、`local_onejev`［基础地址为 `http://127.0.0.1:18090/v1`，不带 `/systemone` 操作后缀］、`local_laya`、`local_speech`、`gpt_sovits` 等；所有 `keys_url` 统一为 `null` 且不含任何推广参数）；
  - `slots[]` 含全部 8 个槽位 `{ id, label, accepted_wires, accepted_legacy_protocols, policies }`（`policies` 含 `official_or_loopback_only`、`no_chat_only_gateway`、`no_token_plan_credential`［`NoTokenPlanCredential`，挂于 `draw_image`（仅 `dashscope` 协议生效）、`voice_tts`、`voice_asr`］、`no_fallback`、`supports_single_layer_fallback`）；
  - `wires[]` 含全部 19 项封闭协议线型标识（`WireKind` `snake_case`，按固定顺序为 `openai_chat`、`openai_images`、`gemini_generate`、`dashscope_async_image`、`openai_speech`、`openai_transcribe`、`dashscope_tts`、`dashscope_asr`、`doubao_asr_ws`、`doubao_tts_ws`、`edge_tts`、`deepgram_asr_ws`、`fish_tts`、`deepgram_tts`、`elevenlabs_tts`、`assemblyai_asr_ws`、`local_engine`、`decide_openrouter`、`decide_systemone`；其中豆包流式拆分为 `doubao_asr_ws`［`DoubaoAsrWs`］与 `doubao_tts_ws`［`DoubaoTtsWs`］，分别对应 `voice_asr` 与 `voice_tts`）。
- **前端双层分工、原地配置与能力真筛选（2026-12-22，n242 / r123；n243 / r124 增公开能力目录同步与两层分组）**：
  - 取消侧栏新增“模型”入口、取消画板弹窗「模型设置 / 账号与模型」旧页签及跨页跳 `/draw` 的 `aiRegistryFocus.js`（已删除 `AiProviderRegistryPanel.jsx`、`DrawAiSettingsPanel.jsx`、`aiRegistryFocus.js`）；
  - 前端（`frontend/src/shared/ai/aiCatalog.js`、`frontend/src/shared/ai/aiProviders.js`、`frontend/src/shared/ai/aiRegistryStore.js`、`frontend/src/shared/ai/components/{InlineSlotConfigurator,KeyManagerDrawer}.jsx`）采用“使用处原地选模型与首填/一行换密钥 + 偏好设置 ›「模型与密钥」滑出总管抽屉”双层分工：
  - ① 语音中心 5 路（对话/识别/合成/识图/Jev）、画板 AI 生图顶栏（生图/改图/文字）与偏好设置加工反馈均原地复用 `InlineSlotConfigurator`，支持按当前槽位过滤可用厂商（离线前缀识别、排除厂商说明、自定义 HTTPS 拦明文 HTTP/内网 IP）、原地一行替换密钥（显示 `key_hint` 与共用位置、跨厂商前缀防呆）与 `slotModelMatch` / `partitionSlotModels` 能力真筛选（`capability_overrides` 严格优先、`voice_jev`/`laser_feedback` 置顶 `jev-*` 防误杀、`unknown` 默认折叠可一键补标、原地 8 项能力芯片实时全站联动、去掉在用模型关键能力仅黄标不解绑）；
  - 模型列表支持“接入账号 → 模型出品方（14 出品方）”两层分组，超 12 个模型切换横向紧凑胶囊（重名补精简 ID、无冲突上下文徽标与尾部原地改能力），超 24 个模型默认开启「每系最新 / 全部」按去日期去版本词干分桶（正在用/手加/手改/无日期永不折叠，搜索覆全量）；
  - ② 偏好设置 ›「模型与密钥」与原地选厂商底部「管理全部密钥与服务商 ›」共开顶层 `KeyManagerDrawer`（支持添加服务商、查模型/改能力、换密、停用确认、清理旧密钥二次确认，底部提供「自动更新（每 24 小时）」开关与「立即更新」按钮）；
  - ③ 语音中心「一键套用方案」改为紧凑低高度 3 列条，`LocalModelsGroup` 升级为 5px 冷色细容量条、高对比分类胶囊与单行可展开下载源底栏。
- **公开模型能力目录同步接口（`/api/ai/providers/model-catalog*`，桌面独占、零留痕，n243 / r124）**：
  - `GET /api/ai/providers` 同步附带 `model_catalog_meta`（`{ source, generated_at, model_count, is_synced }`）并在 `providers[].models[]` 视图按读取时叠加返回 `provenance`（含 `public_catalog`）、`maker?`、`family?`、`release_date?`、`context_window?`（不修改 SQLite `models_json`）；新增 3 条桌面独占零留痕路由：
  - ① `GET /api/ai/providers/model-catalog` 返回 `ModelCatalogSyncStatus`（`{ auto_sync_enabled, source, generated_at, model_count, is_synced, last_checked_at_ms?, last_synced_at_ms?, has_etag }`，0 外网请求）；
  - ② `PUT /api/ai/providers/model-catalog/settings` 接收 `{ auto_sync_enabled: bool }`（`deny_unknown_fields`）持久化 `settings.json::model_catalog_auto_sync`（默认 `true`）；
  - ③ `POST /api/ai/providers/model-catalog/sync` 仅收空体或 `{}`，走慢 AI 异步单飞分发（并发 `429 model_catalog_sync_busy`、取消 `409 draw_ai_cancelled`、失败 `502 model_catalog_sync_failed` 保留旧缓存），向写死的 `https://models.dev/api.json` 匿名流式拉取（DNS 固定、禁重定向、ETag `304`、边读边限流 `≤ 16 MiB`、原子落盘 `<runtime_root>/cache/model_catalog.json`）并返回 `{ outcome: "updated"|"not_modified"|"kept_builtin_newer", status }`；
  - 桌面与 `moss-host` 启动时同步读本地缓存，8 秒后按 24 小时到期判据静默后台同步（最长每 30 分钟检查一次是否到期，失败自动重试，打开自动同步开关时立即唤醒检查；`MOSS_DISABLE_MODEL_CATALOG_AUTO_SYNC=1` 关闭）。
- **协议目录防漂移与单一鉴权头静态门禁（`scripts/check-protocol-catalog.mjs`）**：
  - 接入 `scripts/verify.mjs` `pre` 阶段，静态校验 `crates/moss-ai-protocol/src/catalog.rs`（`SLOTS`/`VENDORS`）与 `frontend/src/shared/ai/aiCatalog.js`（`FALLBACK_AI_CATALOG`）的 8 槽位 ID、13 协议矩阵、单层 `fallback` 策略以及 `auth_scheme` 与 `legacy_protocol` 1:1 唯一确定性一致；
  - 按函数作用域扫描 `crates/laser-api/src/` 与 `crates/moss-voice-providers/src/` 拦截同一请求构建函数同时出现 `bearer_auth(` 与 `x-api-key`/`xi-api-key`/`x-goog-api-key`/`x-api-access-key` 等双头并喷（`doubao.rs::auth_headers` 与 `async_upstream.rs` 须维持显式互斥 `match` 分支）；
  - 并拦截显式历史白名单之外新增散落硬编码受控厂商官方主机名（`api.deepseek.com`、`api.moonshot.ai`、`api.moonshot.cn`、`open.bigmodel.cn`、`api.x.ai`、`api.groq.com`、`api.siliconflow.com`、`api.minimax.io`、`api.minimaxi.com`、`api.typesafe.ai`）。

### 3.14 `/api/jev/status`、`/api/jev/test`、`/api/jev/feedback`

- Jev 是可选的加工反馈判断服务，仅支持官方 OpenRouter Decisions（`POST https://openrouter.ai/api/alpha/decisions`，默认模型 `typesafe/jev-1.14`，支持合法 `typesafe/jev-*`）、TypeSafe 官方直连（`POST https://api.typesafe.ai/v1/systemone`，默认模型 `jev-latest`，支持合法 `jev-*`，2026-12-21 n238）与本机 Jev 网关（`http://127.0.0.1:18090/v1/systemone`，OneJev 1.6 / Laya），不把语音侧自定义中转用于加工反馈。
- Bearer 认证；请求含 `model`、`state`、`questions.feedback_type.{type:"choice",instructions,criteria}`，响应读取 `answers.feedback_type.{type,choice,confidence}`。
- 不使用 Chat Completions，不跟随重定向，加工反馈云端和本机均限时 12 秒，响应上限 64 KiB。
- 协议依据 OpenRouter 官方 `openapi.json`（2026-09-22 核对）与 TypeSafe System One `/v1/systemone`（2026-12-21 n238）。

- `GET /api/jev/status` 仅返回 `{ enabled, endpoint, model, provider, source, configured, reason }`，不返回密钥、掩码或归属。测试和加工反馈共用解析器。
- 本地模型按安装状态校验，云端使用 `laser_feedback`，未绑定时不回读旧密钥。
- `POST /api/jev/test` 按同一解析器使用实际端点与模型测试 Decisions / System One 契约，TypeSafe 手动测连限时 20 秒，OpenRouter 和本机限时 12 秒（不连接设备，本地 Jev 未下载或无可用 Key 时返回 404），在桌面会话启用时统一要求 `X-Moss-Desktop-Session`，非桌面回环进程、语音/MCP 桥与局域网均以 403 `desktop_session_required` / `lan_read_only` 拒绝。
- TypeSafe Key 与 OpenRouter Key 严格按源站隔离、互不混用：使用 TypeSafe Key 须选择 TypeSafe 官方直连（`https://api.typesafe.ai/v1/systemone`，默认模型 `jev-latest`），使用 OpenRouter Key 须选择官方 OpenRouter（`https://openrouter.ai/api/alpha/decisions`）。

- `POST /api/feedback`（兼容别名 `/api/jev/feedback`）接收 `{workflow_id|task_id, feedback_text}`。
- 必须关联已有 workflow，反馈长度为 1..2000 字符。
- 原参数读取 `artifacts.actual_params`；无此快照的旧任务或上传 G-code 必须显式提供 `laser_max_power`、`feed_rate`、`passes`、`power_scale`，只提供建议，不能自动采用。
- 参数须为有限数字：`0<power<=power_scale`、标尺 1..100000、速度 100..6000 mm/min、次数为 1..5 整数。
- 新生成预览使用 1000 标尺，反馈参数中的功率、速度须为整数；超限或缺失返回 400，显式参数与实际快照冲突返回 409，不猜默认参数。

分类：`too_dark/too_light/not_cut_through/rough_edge/broken_line/acceptable/unknown`。模型只分类；本地确定性规则转换为有界参数。置信度低于 0.8 时按 `unknown` 处理（保守策略值，未经实机校准）。`acceptable/unknown` 不调整。服务未启用、缺 Key、HTTP/协议错误时由 API 统一回退本地规则；否定、多个问题及不明确反馈不调整。MCP 与 Web/桌面共用该结果，不再透传模型原始 JSON。

- 成功 `result` 包含 `feedback_id/workflow_id/feedback_text/created_at/source/fallback_reason/feedback_type/decision/original_params/suggested_params/adopted_params/adopted_workflow_id/can_adopt/speech`。
- `source` 为 `openrouter`、`typesafe`（2026-12-21 n238）、`local_jev`（本机 OneJev / Laya 网关分类，`decision.model` 为本地模型编号，2026-11-07）或 `local_rules`。
- 首次仅保存建议，`adopted_params=null`；不保存 Key、原始网络响应、文件路径到模型输入。
- 历史放在 workflow payload 的 `feedback_history`，通过 RuntimeStore 原子合并，保留当前作业状态；`GET /api/feedback/history?workflow_id=...` 读取历史。`jobs` 表仍无新增写入方，不伪造独立作业。

- `POST /api/feedback/accept` 接收 `{workflow_id,feedback_id,confirmed:true}`，支持 `source_type` 为 `text`、`draw` 与 `image`（`image` 原图工作流保留 Floyd–Steinberg 抖动 / 阈值、`pixel_size_mm`、`source_image_file` 与 `frame_mm`，并清除原任务 `manual_params` 后应用建议参数，2026-11-12；文字任务沿用原任务 `artifacts.engrave_route` 与 `origin`，光栅/图片重生成同步执行通信瓶颈警告检查，所有 `_*` 内部注入键在落盘前剥离），生成独立 `preview_ready` workflow，返回更新后的反馈记录及 `adopted_workflow_id`。
- 成功保存新预览后才记采用参数，重复请求返回已采用记录。不会改原文件、直接修改材料库或发送硬件。
- 新文件实际使用建议的功率、速度和次数，并重新冻结 SHA；发送仍须对新 workflow 独立 `confirm_send` 和全部既有门禁。过期或加工中的任务返回 409。
- MCP 采用通过现有 `regenerate_text_laser_task_tool(task_id,feedback_id,confirmed=true)`，不新增工具。

- 新 workflow 与原反馈的采用状态在同一 SQLite 事务（内存模式同一把锁）提交；失败不会留下可查询的孤立任务。
- 普通 workflow 状态写回保留数据库中现有反馈历史，避免旧快照覆盖历史。
- 新任务另有 `feedback_origin`，界面切换后仍可显示本次来源反馈。
- 对于含 `artifacts.border_cut_params` 的铭牌“切下外框”任务，当反馈分类为 `not_cut_through` 时，调参对象自动切换为外框切割参数（`target_stage:"border_cut"`，`original_params` / `suggested_params` / `adopted_params` 均对应外框切割，内文雕刻参数不变，文案明确说明针对外框切割）。
- `feedback_params` 与 `feedback_border_cut_params` 均为内部生成参数，公开 text/draw/workflow 请求不能直接传入（400），必须走采用接口。
- 画板当前支持光栅（`raster`）与轮廓描边（`outline`）两种实际生成策略，摘要按实际生成的刀路策略显示，不把未独立实现的 `cut` 标签当成矢量切割策略。

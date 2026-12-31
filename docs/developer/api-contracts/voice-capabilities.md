# 内置语音记忆、联网插件、视觉看图与本机 Agent 接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `NV10`–`NV13` 编号）。

### NV10 内置语音记忆（后端内部状态，管理入口见 NV19）

`voice.builtin_memory_enabled` 缺省为 `false`。旧桌面端 `voice_memory_list` / `voice_memory_set_enabled` / `voice_memory_save` / `voice_memory_clear` 命令已下线删除；界面统一通过 NV19 `voice_context_manage`（如 `set_options { sync_legacy_memory: true }`、`list_all`、`clear_all`）联动管理。

摘要生成采用已配置的大模型，可为第三方云模型，用户须主动开启并在界面获知数据将发送给其已配置的服务商。服务端仅把已提交的用户/助手文字（筛除工具消息，最多 6000 字符）交给当前 LLM，无工具权限；模型输出按 1500 字符上限和 revision 比对持久化。编辑/清空/关闭/设备撤销通过同一内存协调门禁，原始音频不入记忆数据库。真实模型隐私边界、总结质量和物理设备体验另行验收。

### NV11 内置语音信息插件（Tauri 桌面命令，非 HTTP 路由）

- `voice.builtin_plugins` 为不含密钥的配置对象，大模型原生联网搜索（`llm_web_search`）、本机农历、第三方联网搜索以及旧版天气 / 新闻 / RAGFlow 均默认关闭。
- 秘密保存在SQLite `app_secrets` 的`voice.plugin.weather/search/metaso/exa/keenable/rag`；仅经 `capabilities/voice-private-main.json` 授权且通过 `require_private_settings_window` 校验的本机主窗口可管理，局域网或其他远程来源不能读取或修改。
- 旧配置默认Tavily，`search_provider=tavily|metaso|exa|keenable`选择独立密钥，失败不换供应商；Tavily/Metaso另有host设置，Exa（`https://api.exa.ai/search`，Bearer）与Keenable（`https://api.keenable.ai/v1/search`，`X-API-Key`）地址写死官方源、不提供host字段（2026-12-23）。

- `voice_plugins_status()` → `{settings,keys:{weather:boolean,search:boolean,metaso:boolean,exa:boolean,keenable:boolean,rag:boolean},system_utc_offset_minutes:number,llm_native_search:{configured:boolean,supported:boolean,vendor:string|null,model:string,unsupported_observed:boolean}}`；
  - 不返回原始key或大模型地址（n201 起 `settings.lunar_timezone_custom` 默认 `false` 表示 `get_lunar` 自动跟随电脑系统当前时区，`true` 时按用户手动设置的 `lunar_utc_offset_minutes` 计算；旧配置无该键且偏移非 `480` 时自动识别为手动设置；n204–n206 起新增 `settings.llm_web_search` 默认 `false`，开启并保存后由对话 `OpenAiLlm` 按当前服务商附加服务端原生联网参数且下一轮对话立即热生效、不断开小智连接，未过 `TurnGate` 的静音抢跑请求经 `chat_dialog_gated(..., false)` 锁死禁止热切抢跑；关闭状态及后台记忆/检索模型在 OpenRouter 上按 UTF-8 安全字节后缀剥离 `:online` 并在所有请求与 400/422 重试中始终保留 `plugins:[{id:"web",enabled:false}]` 显式关停上游默认/预置搜索；读取 400/422 错误响应体统一受首字与总超时约束以保障备用大模型接管，且仅在上游错误明确指向拒绝联网搜索参数时置 `unsupported_observed:true`，内容审核等单次查询 400 不封禁后续搜索）。
- `voice_plugins_save({input:{settings,keys}})` → 同上。
  - `keys.<kind>` 格式 `{action:"keep"|"set"|"clear",value?:string}`；默认保留，启用需要密钥的插件时须已有或本次新设密钥；配置校验失败时不得使插件生效。
  - 新闻源记录 `{id,url,kind?:"rss"|"newsnow",source_id?:string}`，旧记录缺省 `rss`；RSS 只允许 HTTPS，NewsNow 还允许显式填写的本机/LAN HTTP；两者禁止在 URL 中携带 query 或凭据。
  - NewsNow 只访问固定 `/api/s?id=<配置来源ID>`，校验 `status=success/cache`、`id`、`items`，缺字段返回 schema 错误。
  - RAGFlow 数据集 ID 只能由桌面保存，不能从模型输入指定。
- 内置工具名为`get_weather`、`get_lunar`、`get_news`（RSS/NewsNow）、`web_search`（Tavily/Metaso/Exa/Keenable）、`search_rag`（RAGFlow）。调用前后复核voice许可、配置和凭据快照；旧列表不能绕过关闭/撤销。模型不能指定host、坐标或数据集，RAG响应也必须带白名单内dataset_id和非空document_id。原急停`call_raw`完整透传。Metaso固定官方SDK普通搜索契约，独立密钥、非流式，仅安全公开引用，不抓链接或上传文件。
- 成功回`{ok:true,source,observed_at,data,truncated}`；失败回`{ok:false,error:{code,message,retryable}}`，不含原始错误正文/凭据。
  - 连接3秒、总计10秒、禁止跳转和自动重试、响应≤1MiB，JSON转义后外层工具文字≤2000字符。
  - 401/403鉴权失败、429限流、402/432/433额度耗尽`plugin_quota_exceeded`且不可重试；超时/坏schema分别固定码。
  - 天气/新闻最多32成功条目、5分钟内存缓存，键隔离配置/凭据/参数且同键去重；Tavily/Metaso/Exa/Keenable/RAG不缓存。
  - 八家本机TLS合成契约与React假桥已验证，真实账号/限额/数据质量/真人设备仍unverified，见[NV11样本依据](../../../crates/moss-voice-server/tests/fixtures/nv11/README.md)。

### NV12 视觉图片 HTTP 接口（内置语音 8003，默认禁用）

只有独立视觉设置启用、模型地址与密钥齐备时，才允许已授权设备通过 MCP initialize 收到 capabilities.vision={url,token}；地址使用实际监听端口。默认不启用电脑或设备摄像头；是否主动采集图片完全由设备自身固件负责。不会把图像写入对话历史、文件或日志。

- HTTP POST /mcp/vision/explain，Header 必须包含 Authorization: Bearer <设备 token>、Device-Id、Client-Id；multipart/form-data 仅允许 question（UTF-8，1..2000字）和一个图片字段，顺序任意但不能重复。
- 图片字段名上游 `xiaozhi-esp32` 固件用的是 `file`（`filename="camera.jpg"`、`Content-Type: image/jpeg`），本服务两种名字 `image` / `file` 都接受（2026-10-16 对照固件源码后补的兼容）；其他字段名一律 422。
- 最多 5MiB 图片，body 最多 5MiB+64KiB；MIME/魔数匹配，实际解码尺寸最大 4096×4096、总像素≤1600万。
- 先在 middleware 验签，再由后台只读 DeviceRegistry.authorize_http 校验当前允许状态、匹配 client 和授权代次，不调用会改 last_seen 的 seen；返回前按同一代次复核，撤销再允许也不复活在途请求。
- 全局并发2、同设备1、满额不排队；模型最长30秒，响应最大1MiB，文本最多2000字，不重定向。

- 成功：HTTP 200，JSON {success:true,text}。
- 失败：{success:false,error:{code,message}}；
- 401 无效 token，403 拒绝/已撤销/没有可用的看图模型或看图工具已关闭（`vision_disabled`；n252 起设备连接时总会拿到看图地址，之后配好模型不用重连，此时补写一条不含照片附件与问题原文的 `vision` 过程追踪记录），400 模型拒收图片（`vision_model_unsupported_image`；`still_current` 不受本轮刚写入的 `DialogTextOnly` 缓存影响，避免把 400 覆盖成 403），413 超大，415 格式不匹配，422 其他图片/请求错误，429 已满（Retry-After:1），502 上游异常（按失败类别细分 `vision_model_invalid_response` / `vision_model_auth_failed` / `vision_not_configured` / `vision_model_error`，均不回显上游原文），504 超时。
- 所有响应 Cache-Control:no-store。
- `vision_start` 与所有看图失败追踪（`Malformed`、`Timeout` 等）仅记录宽高、字节数、耗时 `vision_ms` 与封闭失败枚举，不落盘失败照片文件也不记录原始问题文案（n233 / n236）。
- 此外（n236），非桌面预览票据的图片在送视觉模型前统一经单次解码预处理为长边 `≤ 1568` 的 JPEG 85（内置 `orientation()` 纠偏、RGBA 白底合成、自动剥离 EXIF/GPS；小智成功附件与小智桌面预览仍保留原图；主机摄像头识图后不留原图，n271），请求拆为 `system(VISION_SYSTEM_PROMPT)` + `user([image_url, text])`（图片在前文字在后），并经 `explain_with_meta` 在成功过程记录补齐 `vision_ms`、`orig_bytes`、`model_bytes`、`model_width`、`model_height`、`prompt_tokens`、`completion_tokens`、`total_tokens`。
- 此外（n232），服务端按设备在内存暂存最近一次 `/mcp/vision/explain` 失败类别（容量上限 8、60 秒兜底 TTL、绑定请求起始与下发时刻防迟到串轮），当设备固件随后对语音触发的 `self.camera.take_photo` 回复非 `"Failed to capture photo"` 错误（如固件固定文案 `"Failed to upload photo"`）时，一次性消费该记录并将回传给对话大模型的工具结果改写为固定安全中文原因（不含上游原文），桌面预览抓拍不污染该表，未触达 MOSS 的真实上传失败仍原样保留。
- `OpenAiVision` 单次调用共享 26 秒总超时且最多发起 2 次 HTTP 请求（支持 JSON 与 SSE `text/event-stream` 双响应解析、已知强制流式 Omni 首发 `stream: true` + `modalities: ["text"]` 及 400/422 要求流式时共享 2 次预算单次切换、`max_completion_tokens` 切换/重试、思考参数兼容、完整拼接后再剥离 `<think>` 及单次 2048 token 隐藏思考重试，6 秒后台能力探测禁用长重试），仅在拿到可信无混合错误的正文（`trusted_for_capability_probe`）后才写入能力缓存与触发留图；
- 开启 `keep_in_history` 仅在当轮允许留图时注入且热换 LLM 时清空暂存照片，含图历史永不自动切到备用大模型（n233 / n240）。视觉模型结果属于不可信资料，不赋予任何设备控制权限。

- 桌面主窗口可用 `voice_vision_status()` 读取状态，`voice_vision_save({input:{settings,voice_cameras?}})` 保存来源、本地模型、留图与摄像头设置（n252 起没有视觉总开关，旧字段 `settings.enabled` 不再返回，传入也忽略）。
- 只改摄像头时（摄像头页，2026-12-24）省略 `settings`，输入为 `{voice_cameras:{改动的字段}}`：只合并 `voice_cameras` 里给出的已知字段，其余设置沿用已保存的值；不查看图模型，因此模型不可用也能开关摄像头；未知字段返回 400 `vision_invalid`。
- `usb_enabled=true` 而 `usb_device_id` 为空可以保存（n254：先打开，等插上后在摄像头页确认），保存时清掉没有编号的名字，之前一直算不可用；编号非空且枚举到的是内置或虚拟摄像头时仍拒绝。
- 切换到云端来源时可另带与 `settings` 平级的 `expected_slot_binding`（`provider_id`、`model_id`、`expected_binding_scope`，2026-12-24）：先拿账本写锁再读数据库，核对该槽的供应商、模型、槽位记下的范围和供应商现在的范围；任一不符返回 409 `voice_binding_changed`，不写设置、不重启。
- 来源为云端时，持锁后再查可用性；停用或缺密钥等返回 400 `vision_invalid` 并带原因，不写设置。来源为自动时随时可选，不要求已有可用模型。
- 格式不对，或与摄像头及其他非来源字段一起出现，返回 400 `vision_invalid`。不带该字段时行为与以前相同，错误优先级也不变。
- 云端地址、模型和档案不可通过此命令改写，专用云端视觉使用 `voice_vision` 槽，对话来源跟随当前对话模型。
- `voice_vision_test` 测试当前生效目标，非空草稿返回 `400 vision_invalid`。
- `keep_in_history`（2026-10-16，默认 false；n237 优化）打开后，视觉请求成功的那一张照片仅在确实需要留图（含 32×32 后台探针通过后）时按需缩成 `≤ 768` 的 JPEG 80 小图（不放大、不负优化膨胀，默认关闭零额外开销），暂存在服务端内存 `vision::VisionPhotos`（按设备只留最新一张、最多 8 台设备、单张 data URL ≤ 4 MiB），该设备下一轮语音开始时取走并作为一条多模态用户消息接进对话历史，用于后续追问；
- 发给大模型时早于最近 2 轮 `User` 发言的旧照片自动剥离图片字节、仅保留附带的文字解释（`compact_stale_history(&history, 2)`，撤权门禁仍优先执行）；图片只在内存、不落盘、不进日志与事件，历史按长度预算截断（一张图按 1500 token 计）。要求当前对话模型支持看图，否则每轮请求会失败。
- `local_model`（n74，2026-11-08，默认空；n93 扩展新代模型）为本地视觉模型编号（`qwen3_5_2b` / `qwen3_5_4b` / `qwen3_vl_2b` / `qwen3_vl_4b`），非空且未开 `use_dialog_llm` 时照片交给本机 `llama-server`，不用地址与密钥；保存时未知编号或未下载返回 `vision_invalid`；`voice_vision_test` 会等本地模型加载完再测（4B 型号启动超时放宽至 90 秒，n93），加载失败返回 502 `vision_local_failed`。
- 状态返回 settings、key_configured、ready、`unavailable_reason`（看不了图的原因，能看时为 null，与小智说给用户听的是同一句）、`local_models[]{id,label,size,installed}`、`local_runtime{state: idle/starting/ready/failed, model, accelerator, error}` 与 `dialog_llm{configured,url,model}`，不返回任何原始密钥。
- 测试按钮只使用程序在内存生成的测试 PNG 向当前生效的模型发起请求（独立视觉模型或对话模型），可能产生费用，但不会使用摄像头。
- 此外（2026-11-07 左侧栏「摄像头」页），受信任主窗口 `voice_device_request` 支持 `capture_photo`（仅已允许设备；签发 15s 一次性 128 位随机票据并按需补发 `capabilities.vision` 后调用设备 `self.camera.take_photo`；命中票据的上传直接存入内存 `CameraPreviewStore` 并返回 `200 no-store`，不调外部视觉模型，伪造/重放/无票据仍 `403`）、`camera_frame({after_seq?})`（返回 `{running,online,session_state,has_camera_tool,unchanged,pending,last_error,error_seq,frame_seq,frame}`；命中 `after_seq` 时返回 `unchanged:true` 省略 `frame` 大图字节；非允许设备立即清帧并返回空态）与 `clear_camera_frame`（撤销设备或停服时同步清除）。
- 主机侧多源语音看图（n235，外置 USB + 局域网 MJPEG）配套 3 个桌面 Tauri 命令（无 HTTP 路由）：均仅由 `capabilities/voice-vision.json`（`windows:["main"]` + 回环 `remote`）授权给桌面 `main` 主窗口并在函数首行强制 `require_main_window` 固定本进程回环后端来源（不符返回 `voice_acl_denied`，移动端返回 `voice_desktop_only`，宿主未初始化返回 `voice_unavailable`）；命令本身在桌面主窗口默认可调（不要求内置语音服务已启动或视觉模型已就绪），但语音按需抓拍主机摄像头的 `voice_cameras.usb_enabled` 与 `lan_enabled` 开关**均默认关闭**（`false`），且系统摄像头权限弹窗绝不在语音后台触发：
  - **`voice_camera_devices()`**：只读读取本机系统摄像头权限状态、实时枚举本机摄像头列表（刷新宿主 2 秒枚举缓存 `DEVICE_LIST_CACHE_TTL`，不开流、不亮灯、绝不弹系统权限框）及局域网 MJPEG 就绪摘要；无参数；返回 `{permission: "authorized"|"not_determined"|"denied"|"restricted"|"unsupported", devices: [{id, name, kind: "external_usb"|"builtin_or_virtual"|"unknown", is_external_usb, transport_detail}], error: string|null, lan_status: {configured, ready, reason}}`（驱动枚举失败不抛命令错误，写入 `error` 且 `devices` 为 `[]`）；无超时或频率限制。
  - **`voice_camera_request_permission()`**：供桌面主窗口显式按钮请求操作系统摄像头权限并清空设备枚举缓存；无参数；返回 `{permission: "authorized"|"not_determined"|"denied"|"restricted"|"unsupported"}`（被拒或不支持不抛错，体现在 `permission` 值）；macOS 仅在 `not_determined` 时请求系统授权并最多等待 **60 秒**，Windows 桌面直接返回当前系统隐私权限状态，其他平台返回 `"unsupported"`；无频率限制。
  - **`voice_camera_test({input})`**：供桌面主窗口「测试拍一张」在纯内存单次验证出图（绝不落盘、不写过程记录附件、不送视觉模型、硬排除电脑内置与虚拟摄像头且绝不回退默认镜头）；参数 `{input: {source: "usb"|"lan", device_id?: string}}`（`source=="usb"` 时 `device_id` 省略或空白则回退已保存的 `voice_cameras.usb_device_id`，若权限为 `not_determined` 会先触发一次系统权限请求）；成功返回 `{ok: true, source, width, height, bytes, elapsed_ms, data_url: "data:image/jpeg;base64,..."}`（`usb` 另带 `permission: "authorized"` 与 `device_name`）；失败返回 `{code, message, status}`——参数缺失/非法来源/未选定 USB 设备返 `400 camera_test_invalid`，权限未授予返 `403 camera_permission_denied`，命中内置/虚拟/非外置 USB 镜头返 `403 camera_builtin_forbidden`，未找到所选 USB 设备返 `404 camera_device_not_found`，平台不支持返 `409 camera_unsupported_platform`，USB 单飞互斥锁（`try_lock` 不排队）或局域网流忙返 `409 camera_busy`，枚举异常返 `500`，其余 USB 采集失败（`camera_capture_timeout` / `camera_unavailable` / `camera_cancelled`）与局域网抓拍失败（`camera_not_configured` / `camera_invalid_config` / `camera_address_blocked` / `camera_tls_untrusted` / `camera_auth_failed` / `camera_timeout` / `camera_preempted` / `camera_invalid_stream` / `camera_frame_too_large` / `camera_unreachable`）均返 `409`；单次超时 USB **5 秒**（默认最大长边 **1280 px** JPEG）、局域网 **6 秒**（单帧上限 **2 MiB**、解码长边 `<= 4096` 且总像素 `<= 400 万`），无单独频率计数器。
- Android 命令仅返回不支持；真实固件、真实模型与实机延迟留 FINAL 验收。

### NV13 Claude Code / Codex 专用 AgentRun（2026-10-15 起可开启）

- AgentRun 是独立 ApprovalKind，和原有 ExternalTool、激光动作分开。
- 语音调用只有已授权设备及有效 voice session 可以准备任务；模型不能通过参数指定 executable、工作目录、shell、凭据、MCP 配置或者 confirmed。
- 任务为最多 4000 字符的 task，全部经 stdin 传递，不由 cmd/PowerShell 解释。
- 两个 CLI 共用 `settings.permission_mode`，任务记录的 `permission_mode` 固定为当次模式。主窗口调用 `voice_agent_save({input:{permission_mode}})` 即时切换，进入 `full_access` 须同时提交 `confirm_full_access:true`。普通表单不传模式时保留原值，旧设置和未知模式均按 `ask`。仅桌面系统信息提供 `agent_activity`（运行中 running、结束后短时 finished、其余 null）。
- 默认 `ask` 逐次人工批准，其他模式由系统在创建审批事务内按模式放行，仍统一消费。任务必须通过语音放行、设备授权及配置复验。
- `ask` 与 `accept_edits` 的 Codex 参数为 `--ask-for-approval never exec --sandbox workspace-write --ignore-user-config --ignore-rules --ephemeral --skip-git-repo-check --cd <工作目录> --json --color never -`；
- Claude Code 为 `--print --restricted --permission-mode acceptEdits --permission-prompts none --tools Read,Glob,Grep,Edit,Write --strict-mcp-config --mcp-config {"mcpServers":{}} --setting-sources "" --no-session-persistence --output-format stream-json --verbose`（不开放 Bash 与网络工具）。Codex 的工作区沙箱可运行命令。
- `plan` 使用 Codex `read-only` 或 Claude `plan` 加仅 Read、Glob、Grep。以下两档 Claude 不传 `--restricted` 和工具白名单。自动档 `auto` 下 Codex 仍用 `workspace-write`，Claude 用 `auto` 和双向 stream-json，任务正文在初始化和 set_permission_mode 明确确认 auto 后才写入，否则报 `agent_auto_unavailable`。完全访问档分别使用 `danger-full-access` 与 `bypassPermissions`。
- CLI 版本不再锁死，但 `--version`/`--help` 必须能识别且列出全部安全参数，否则返回 `agent_capability_missing`；探测按可执行文件的大小与修改时间缓存，文件变了会重新探测。

- 审批摘要绑定 provider、工作目录、executable、CLI 版本、argv/配置版本和任务；批准时按当前设置重新计算，不一致拒绝。
- 审批卡的 agent 节点只展示任务、provider、工作目录名、版本和费用提醒，不返回目录全路径、密钥或内部 request；批准时仍须勾选确认，Agent 的确认文案是“我看过这个任务，同意在本机工作目录里运行 Agent（可能产生模型费用）”，卡片标题为“运行本机 Agent（Claude Code / Codex）”，不是激光机的现场确认文案。
- ApprovalService.consume_agent_run 是专用事务，验证 voice permit、数据库设备 allowed、摘要、期限和批准状态后单次消费，连同全局运行名额检查、run 记录和审计原子写入；另一条路径不能把 AgentRun 当普通 ExternalTool 或激光动作执行。

- 门禁：`prepare` 要求 `ApiService::strict_mode()`（`.env` 的 `MOSS_FUSION_STRICT=1`），未开启返回 `agent_strict_mode_required`，工具列表里也不出现 `agent_codex` / `agent_claude_code`；Windows 与 macOS / Linux（2026-10-25 起）之外的平台没有验证过的进程树约束，返回 `agent_sandbox_unavailable`。
- n269 起全部模式共用一个运行名额。忙时返回 409 `agent_busy`，提示“已有一个 Agent 任务在运行，等它结束或先停止”，本次批准转为失败，不排队或重试。询问档摘要显示“可修改该目录的文件”，其他档显示中文名称。
- 语音直接运行在探测后复核轮次，启动与写正文前实时校验，自动档在握手后再核对。Windows 使用 Job Object，macOS 通过 `moss-desktop` 隐藏看守入口与系统责任进程回收全部后代（异常或运行期替换时显式退回扫描并提示），Linux 跟踪独立会话与后代进程，回收边界见[本机 Agent 安全规范](../safety/agent-home.md) §4.2。

schema v30 增加权限模式，voice_agent_runs 最近 50 条记录包含 run id、approval id、提供者、工作目录（桌面状态仅目录名）、摘要指纹、状态、最多 256 KiB 输出、时间和短错误码；启动后 running -> result_unknown，不能自动重新执行。

- 桌面 Tauri：`voice_agent_status()` 返回 `configured`（配置里的开关）、`enabled`（配置开启**且**严格模式开启）、`strict_mode`、`providers`（每个已填 CLI 现在能不能用及原因码）与 `runs`（最多 50 条，运行中的带 `stoppable`）；
- `voice_agent_save({input:{enabled,workspace,codex_executable,claude_executable}})` 保存本机已有路径并验证敏感目录和明确的 exe，**开启时必须有工作目录和至少一个 CLI**，否则 `agent_config_invalid`；`voice_agent_stop({runId})` 停止正在运行的任务（尝试回收已跟踪的进程树），返回状态并带 `stopped`，任务已结束时为 false。
- 命令只经 capabilities/voice-agent.json 授权 main 主窗口（remote 回环，命令内固定本进程后端地址）；Android 不支持。
- 短错误码：`agent_busy`、`agent_disabled`、`agent_strict_mode_required`、`agent_path_denied`、`agent_capability_missing`、`agent_auto_unavailable`、`agent_task_invalid`、`agent_run_failed`、`agent_timeout`、`agent_stopped`、`agent_permission_expired`、`agent_config_changed`、`agent_approval_consumed`、`agent_result_unknown`、`agent_unavailable`、`agent_thread_spawn_failed`（2026-10-17 新增：批准后任务线程起不来时当场把运行记录收口为 failed，不再永远停在运行中）。
- 探测（`--version` / `--help`）的 stdout / stderr 并发读取且进程受 kill-on-close Job Object 约束。

**剩余风险（已告知用户）**：运行进程不继承 MOSS 密钥或桌面会话环境变量，但仍可能读取目录外文件，完全访问还可改写当前用户有权访问的 MOSS 设置和密钥文件；工作目录必须选成可公开给模型看的目录，界面上已写明。不得声称已实现机密文件隔离。

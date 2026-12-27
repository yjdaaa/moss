# 内置语音、小智协议、/v1 审批鉴权与 AI 调试接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `NV10`–`NV13`、`NV17`、`n163`、`n61` 与 `§5`、`§5.0`、`§5.1`、`§5.3`–`§5.5` 编号）。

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
- 此外（n236），非桌面预览票据的图片在送视觉模型前统一经单次解码预处理为长边 `≤ 1568` 的 JPEG 85（内置 `orientation()` 纠偏、RGBA 白底合成、自动剥离 EXIF/GPS；小智成功附件与桌面预览仍保留原图），请求拆为 `system(VISION_SYSTEM_PROMPT)` + `user([image_url, text])`（图片在前文字在后），并经 `explain_with_meta` 在成功过程记录补齐 `vision_ms`、`orig_bytes`、`model_bytes`、`model_width`、`model_height`、`prompt_tokens`、`completion_tokens`、`total_tokens`。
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
- Android 命令仅返回不支持；真实固件、真实模型与实机延迟留 FINAL 验收。

### NV13 Claude Code / Codex 专用 AgentRun（2026-10-15 起可开启）

- AgentRun 是独立 ApprovalKind，和原有 ExternalTool、激光动作分开。
- 语音调用只有已授权设备及有效 voice session 可以准备任务；模型不能通过参数指定 executable、工作目录、shell、凭据、MCP 配置或者 confirmed。
- 任务为最多 4000 字符的 task，全部经 stdin 传递，不由 cmd/PowerShell 解释。
- argv 由实现固定：Codex 为 `exec --sandbox workspace-write --ignore-user-config --ignore-rules --ephemeral --skip-git-repo-check --cd <工作目录> --json --color never -`；
- Claude Code 为 `--print --restricted --permission-mode acceptEdits --permission-prompts none --tools Read,Glob,Grep,Edit,Write --strict-mcp-config --mcp-config {"mcpServers":{}} --setting-sources "" --no-session-persistence --output-format stream-json --verbose`（不开放 Bash 与网络工具）。
- CLI 版本不再锁死，但 `--version`/`--help` 必须能识别且列出全部安全参数，否则返回 `agent_capability_missing`；探测按可执行文件的大小与修改时间缓存，文件变了会重新探测。

- 审批摘要绑定 provider、工作目录、executable、CLI 版本、argv/配置版本和任务；批准时按当前设置重新计算，不一致拒绝。
- 审批卡的 agent 节点只展示任务、provider、工作目录名、版本和费用提醒，不返回目录全路径、密钥或内部 request；批准时仍须勾选确认，Agent 的确认文案是“我看过这个任务，同意在本机工作目录里运行 Agent（可能产生模型费用）”，卡片标题为“运行本机 Agent（Claude Code / Codex）”，不是激光机的现场确认文案。
- ApprovalService.consume_agent_run 是专用事务，验证 voice permit、数据库设备 allowed、摘要、期限和批准状态后单次消费，连同 run 记录和审计原子写入；另一条路径不能把 AgentRun 当普通 ExternalTool 或激光动作执行。

- 门禁：`prepare` 要求 `ApiService::strict_mode()`（`.env` 的 `MOSS_FUSION_STRICT=1`），未开启返回 `agent_strict_mode_required`，工具列表里也不出现 `agent_codex` / `agent_claude_code`；Windows 与 macOS / Linux（2026-10-25 起）之外的平台没有验证过的进程树约束，返回 `agent_sandbox_unavailable`。
- 批准后在后台线程运行，进程树在 Windows 上受 Job Object 约束、在 macOS / Linux 上受独立进程组约束（见 [安全入口](../safety.md) §4.2），运行中可停止。

schema v8 的 voice_agent_runs 最近 50 条记录包含 run id、approval id、提供者、工作目录（桌面状态仅目录名）、摘要指纹、状态、最多 256 KiB 输出、时间和短错误码；启动后 running -> result_unknown，不能自动重新执行。

- 桌面 Tauri：`voice_agent_status()` 返回 `configured`（配置里的开关）、`enabled`（配置开启**且**严格模式开启）、`strict_mode`、`providers`（每个已填 CLI 现在能不能用及原因码）与 `runs`（最多 50 条，运行中的带 `stoppable`）；
- `voice_agent_save({input:{enabled,workspace,codex_executable,claude_executable}})` 保存本机已有路径并验证敏感目录和明确的 exe，**开启时必须有工作目录和至少一个 CLI**，否则 `agent_config_invalid`；`voice_agent_stop({runId})` 停止正在运行的任务（进程树一起结束），返回状态并带 `stopped`，任务已结束时为 false。
- 命令只经 capabilities/voice-agent.json 授权 main 主窗口（remote 回环，命令内固定本进程后端地址）；Android 不支持。
- 短错误码：`agent_disabled`、`agent_strict_mode_required`、`agent_path_denied`、`agent_capability_missing`、`agent_task_invalid`、`agent_run_failed`、`agent_timeout`、`agent_stopped`、`agent_permission_expired`、`agent_config_changed`、`agent_approval_consumed`、`agent_result_unknown`、`agent_unavailable`、`agent_thread_spawn_failed`（2026-10-17 新增：批准后任务线程起不来时当场把运行记录收口为 failed，不再永远停在运行中）。
- 探测（`--version` / `--help`）的 stdout / stderr 并发读取且进程受 kill-on-close Job Object 约束。

**剩余风险（已告知用户）**：CLI 自身的沙箱在 Windows 上不能阻止读取工作目录以外的文件；工作目录必须选成可公开给模型看的目录，界面上已写明。不得声称已实现机密文件隔离。

### NV17 固件 OTA（内置语音 HTTP 路由 + 主窗口 Tauri 命令）

内置语音服务在 `POST /xiaozhi/ota/` 的回包里带 `firmware{version,url}`：只有设备已允许**且**存在用户确认过的有效推送、并且推送版本比设备上报版本新时才给出，否则 `firmware` 为空（`ServerConfig::firmware` 为 `None` 时也一律为空）。`url` 是 `http://<OTA 回包 Host 或本机地址>:<HTTP 端口>/xiaozhi/firmware/<token>.bin`。

- `GET /xiaozhi/firmware/{token}.bin`：令牌必须是 32 位十六进制（其他形式、包含 `../` 等一律 404）；令牌对应一条未取消、未到期、设备尚未上报新版本的推送；请求方地址必须等于这台设备最近一次 OTA 请求的来源地址，设备当前必须是已允许状态；发送前重新读文件并核对 SHA-256，不一致不发。
- 首次下载把 `pending` 改为 `downloading`。
- 设备下载或写入中断后，再次请求 OTA 可取回同一推送和令牌。
- 下载中可重试，服务端在读取后复核当前设备许可、来源、推送修订及镜像 SHA-256，只有首次下载改变状态。
- 成功返回 `application/octet-stream`，其余情况一律 404（不区分原因，避免探测）。下载本身不代表刷写成功。

桌面 Tauri 命令只在 MOSS 主窗口可用（n67，2026-11-07 起独立安全窗口已取消）：capability `voice-private-main.json`（`windows:["main"]` + 回环 remote）授权，处理函数开头再用 `require_private_settings_window` 把来源固定为本进程后端上的主窗口；Android 返回仅桌面：

- `voice_firmware_status()`：返回 `enabled`、`artifacts`（已导入固件：sha256/version/project/size/created_at）、`devices`（已允许设备的型号与当前版本）、`records`（推送记录：delivery_id、device_id、firmware_version、download_status、device_report_status、expires_at、revision）与 `now`、`offer_hours`。
- `voice_firmware_import()`：弹本机文件框（只筛 `.bin`，不接受前端给的路径），校验 ESP32 应用镜像头与数字版本（≤16 MB），按 SHA-256 存到运行目录 `firmware/<sha256>.bin` 并登记；文件完全重复时只登记不重写。取消选择返回 `null`，校验失败返回 `firmware_invalid`。
- `voice_firmware_manage({input})`：
  - 只接受三种 action，字段集合必须完全匹配，否则 `firmware_invalid`。
  - `offer{device_id,sha256,confirmed:true}` 要求设备已允许、固件已导入，且固件带 ELF 哈希（可按内容比对，允许同版本号重新编译与降级，n87）或版本比设备当前版本新，否则分别返回 `firmware_device_invalid` / `firmware_missing` / `firmware_not_newer`；成功时生成绑定设备的下载令牌，有效期 24 小时。
  - `cancel{delivery_id}` 未开始下载的直接删除，已开始下载的保留记录并让令牌失效；已完成或已取消返回 `firmware_conflict`。
  - `delete{sha256,confirmed:true}` 在还有有效推送时返回 `firmware_in_use`，否则删除记录与文件，返回最新的 status。
### n163 常连待机语音通知（内置语音 HTTP 路由）

- `GET /xiaozhi/notify/{token}.ogg`：令牌 32 位十六进制、对应内存里一段未过期（2 分钟）的待机通知音频，否则 404；成功返回 `audio/ogg`（单声道 Ogg Opus）、精确 `Content-Length` 与 `Cache-Control: no-store`，并记为“设备已来取”。
- 只由会话在设备固件 ≥ 2.5.0、常连待机时随 `{"type":"notify","audio_url","subtitles"}` 下发；设备 8 秒内没来取会改发原 `alert`。
- 合成读音纠正 `custom_tts_readings`（n164）经 `voice_local_save` 保存，非热生效。

### n61 设备唤醒词（内置语音 HTTP 路由 + 主窗口 Tauri 命令）

- `GET /xiaozhi/assets/{token}.bin`：令牌 32 位十六进制、对应内存里一份未过期（30 分钟）的暂存资源包，否则 404；成功返回 `application/octet-stream` 且带精确 `Content-Length`（固件据此判断分区放不放得下）。
- 资源包由桌面经 `VoiceServer::install_wake_assets(device_id, bytes)` 暂存，同时向该设备发 `self.assets.set_download_url{url}` 与 `self.reboot`；设备当前会话未上报该 user-only 工具时直接报错、不发送。

桌面 Tauri 命令与 NV17 一样只在 MOSS 主窗口可用（capability `voice-private-main.json`，处理函数复核 `require_private_settings_window`），Android 返回仅桌面：

- r76 工具清单（2026-11-28，取代原 n72 完整/精简双清单）：
  - 删除 `laser_grbl_tool`、`laser_network_grbl_tool`、`recommend_laser_params_tool`、`generate_text_laser_task_tool`、`start_tuned_job_tool` 5 个旧工具，同步移除 `voice_save_settings` 的 `mcp_full_tool_list`、`voice_status.mcp.full_tool_list` 与 `mcp.tools[].in_compact`（旧设置文件或保存请求残留 `mcp_full_tool_list` 时静默忽略，不报错也不丢其他设置）。
  - 接入点 `tools/list` 与内置语音统一使用 `tests/golden/mcp_tools.json` 单一清单（8 个核心激光工具 + 桌面控制工具：常规 9 个、开发者模式 10 个，严格模式与内置语音仅列 8 个激光工具）；按名字调用已移除的 5 个工具返回 `error_code="tool_removed"` 及对应替代工具提示。
- r41（2026-11-16）与 r77（2026-11-28）工具参数：
  - `run_calibration_grid_tool` 列出材料测试字段 `test_type`（`matrix` / `interval`）、`x_axis` / `y_axis`（`power` / `speed` / `interval` / `passes`）、`interval_min_mm` / `interval_max_mm`、`passes_min` / `passes_max`、`labels`（单一来源 `laser_mcp::calibration_test_props`，原样转发到 §3.7）；
  - `laser_workflow_tool` 在 r77 开放图源参数 `image: "latest_upload"`（仅解析最近 30 分钟内已上传到 MOSS 上传目录的最新图片，不接受任意路径）以及 `image_mode`（对齐 `laser_core::image_job::TONE_MODES`）与 `line_interval_scale`（`0.5..=3.0`）。两点对位的点动与读位置不做成工具，只在工作台用。
- n144 / r77 内置语音专用工具 `voice_timer_tool`（2026-11-28）：
  - 仅在 MOSS 内置语音服务注册，不进入官方 MCP 接入点 `tools/list`；`action` 支持 `set`（`duration_seconds` 10..=10800，可选 `content`）、`list`、`cancel`（`timer_id`）；同时最多 5 个，仅存内存（重启丢失，在 `set` 回复中明示）；到点仅向发起提醒的 `device_id` 播报“提醒：<内容>”，设备离线/撤销记 `DiagSource::Xiaozhi` 诊断事件且绝不改投他机，正在对话/拾音/播歌时等本轮结束后播报、不打断；
  - 默认开启，可通过 `mcp_disabled_tools` 关闭（`voice_status.mcp.tools[]` 标记 `builtin_only: true`，仅在内置语音模式显示）。
- n71 / n198 / n205 / n206 常连模式设置与设备在线/控制确认：
  - `voice_status.settings` 新增 `builtin_mqtt_enabled`（默认 false）、`builtin_mqtt_port`（默认 1883）、`builtin_udp_port`（默认 8888），经 `voice_save_settings` 保存：开关须为布尔值，端口 1～65535，MQTT 端口不能为 8883、不能与 `builtin_ws_port` / `builtin_http_port` 相同，否则 `voice_settings_invalid`。
  - `voice_builtin_status` 新增 `mqtt_port` / `udp_port`（实际监听的端口，未开或没开成为 `null`），`sessions[].transport` 为 `websocket` 或 `mqtt`。
  - OTA 回复只对已允许且 `Client-Id` 与绑定记录一致的设备签发 `websocket.token`，并在常连模式开成时附加 `mqtt{endpoint,client_id,username,password,publish_topic,keepalive}`（用户名为设备编号，密码为设备 token；
  - n198 / n205 / n206 起 `keepalive` 由 `240` 收紧为 `30` 秒，会话层对连续 `20s` 无入站包的空闲 WebSocket / MQTT 连接主动发起 `5s` 超时静默存活探测，桌面 `voice_device_request` 的硬件快捷控制与推屏动作自入队起按统一 `deadline` 等待设备回包确认成功后才落盘 `builtin_device_prefs` 并在返回体携带 `delivery:"confirmed"|"sent"|"queued"`，在延迟派发、重启探测回包、MQTT `writer_task` 底层写出套接字以及 WebSocket 异步字模准备后写出前均经 `ConfirmedWriteGuard` 复核未取消、未过截止时间且设备仍已允许，超时或断连时按是否已实际写出连接明确区分「请求未下发」与「指令已发出但执行结果未知」；
  - 仅彩屏 `self.screen.preview_image` 工具真回包返回 `delivery:"confirmed"`，全屏画风 `ShowScene`、纯文字 `PreviewScreen`、WebSocket 8 字节随机载荷 `Ping/Pong` 确认与无设备端 MCP 的常连推屏统一返回 `delivery:"sent"`，已声明 `features.mcp=true` 的 WebSocket 彩屏完整等待控制超时完成握手绝不提前 400ms 降级，对话忙碌暂存 OLED 预览返回 `delivery:"queued"` 并在播完、静默跳过或无音频结束时自动排空补发）。
- `voice_wakeword_status()` → `{word:{text,command,threshold}, base:{files,size,chip_model,text_font,emoji_count,wake_word}|null, devices:[{device_id,name,supported,tools_loading,screen_pack_size,screen_pack,screen_pack_state,screen_pack_style,screen_pack_pending_with_pack,wake_target,camera}], running}`（n161 `camera` 表示固件上报了 `self.camera.take_photo`，推自定义唤醒词的确认框据此提醒内存代价）；
  - `devices` 只含在线且已允许的设备（对话模式与未配模型的回声模式均在连接后自动发现设备自带 MCP 工具与屏幕规格），`supported` 表示固件上报了 `self.assets.set_download_url`，`tools_loading` 表示设备已声明 MCP 但 `tools/list` 尚未返回（界面显示“正在读取设备能力…”，不误判为固件不支持）；n70 起 `screen_pack_size` 为彩屏上报的 `[宽,高]`（单色屏或没报分辨率为 `null`），`screen_pack` 表示这台已刷 `moss-screen-2` 全屏画风（来自设备偏好）。
  - n77（2026-11-09）/ n84（2026-11-13）起以设备整包下载完及「版本前缀 + 画风 + 16 位十六进制内容指纹」（`moss-screen-2:<style>:<16hex>`）为准：`screen_pack_state` 为 `none` / `pending_download`（已推送、等设备下载）/ `download_expired`（推送超过 30 分钟仍没下载完）/ `installed`（版本前缀、画风与底包/字库/屏幕内容指纹完全一致）/ `style_outdated`（n79：装的是换画风之前的画风包，要重刷开机待命画面才换；`screen_pack_style` 为已装的画风）/ `assets_outdated`（n84：版本与画风一致，但未带指纹或底包、字库档位、屏幕画面资源已变，可一键更新画风字库）/ `font_outdated`（n81：装的是未带中文字库的旧 `moss-screen-1` 画风包，可一键重刷补齐中文字库）；
  - `screen_pack_pending_with_pack` 表示等下载的这次是否带画风（不带画风的包下载完会清掉已装标记）；`wake_target` 为最近一次推送的唤醒词 `custom` / `default`，没推过为 `null`。
  - 资源包下载 `GET /xiaozhi/assets/{token}.bin` 改为 64 KB 分块下发、仍带准确 `Content-Length`。
- `voice_wakeword_import_base()`：弹本机文件框（只筛 `.bin`），校验资源包格式、校验和与 `index.json`（≤8 MB），存为运行目录 `wakeword/base-assets.bin`；n84 起若新底包内容指纹与旧底包不同，自动清掉各台 `screen_pack_auto_at` 节流以便开启自动保持的设备即时同步；取消返回 `null`，失败 `wakeword_invalid` 且保留旧文件。
- `voice_wakeword_manage({input})`：
  - 字段集合必须完全匹配。
  - `save{text,command,threshold}`（显示文字 1～16 字、拼音 2～6 个 `mn7_cn` 词表音节、阈值 0.05～0.95）；`clear_base{confirmed:true}`（移除底包并在原先存在底包时清掉 `screen_pack_auto_at`）；
  - `push{device_id,target:"custom"|"default",confirmed:true,screen_pack?:bool}` 要求设备已允许（`wakeword_device_invalid`）、服务运行中（`voice_builtin_stopped`）、设备在线且支持（`wakeword_device_unsupported`），返回状态加 `pushed{device_id,size,target,screen_pack}`；
  - n70 / n77 / n84 / n188 `screen_pack:true` 时按设备分辨率与当前画风把全屏画风（默认画风 12 个场景裁剪为高 `fh - 2×m` 的居中动画 GIF 并由静态 `moss_backdrop.raw` 补齐上下各 `m` 行［`m >= ceil(18% 屏高)`，避开底部字幕区换帧重绘；裁剪后小机器人不足原版 75% 高度的 `96×80`/`160×80` 矮屏不裁剪，保持原版整屏产物］，非默认画风 12 个场景保留整屏 GIF 供在线免重刷切换覆盖）及兜底中文字库一起打进资源包（设备没报彩屏分辨率返回 `screen_pack_unsupported`），推送后把 `builtin_device_prefs.<设备>.screen_pack_pending` 记为 `moss-screen-2:<画风>:<16位内容指纹>`（设备整包下载完转入 `screen_pack`），不带画风推送时记为 `none` 并在下载完清掉已装标记。
- `voice_usb_provision({input})`（n92，2026-11-14；仅桌面主窗口可用，经 `capabilities/voice-private-main.json` 与 `require_private_settings_window` 校验，Android 返回 `voice_desktop_only`）：通过 `espflash` 串口工具链直读/直写 ESP32-S3 小智设备的 `0x9000` NVS v2 分区（读写产生的临时镜像存放于受 `0o700`/`0o600` 权限保护的 `usb-nvs-tmp` 目录，退场经 `TempFileGuard` 覆写清零删除，启动 `init` 同步扫除遗留临时文件）。
  - 串口相关只接受三种 `action`（n103 起另有两个只读 Wi-Fi 动作，见本条末尾；请求枚举及嵌套 `patch` / `new_wifi` 均严格 `deny_unknown_fields`）：`ports`（返回 `{ports:[{port_name,description,vid,pid,serial_number,is_usb,is_laser_port,is_likely_esp}],laser_busy}`，macOS 按 `/dev/cu.*` 去重同硬件 `tty.*`，并标注是否命中 `verified_connection()` 或 `GRBL_DEFAULT_PORT` 回落激光机串口）、
  - `inspect{port}`（读分区表与 NVS 后触发芯片复位，拒绝加密 NVS、`nvs_keys` 与任何含 `localfs`/`fluidnc`/`spiffs`/`littlefs`/`ffat` 分区的激光控制器板卡，返回 `{port,device:{chip,mac_address,flash_size,flash_bytes,revision},partition:{label,offset,size,all_labels,has_xiaozhi_markers},nvs:{wifi_slots:[{slot,ssid,has_password,channel}],ota_url,max_tx_power,remember_bssid,sleep_mode,sleep_dim_min,sleep_off_min,board_uuid,has_ws_token,ws_url,namespaces},known_device}`，绝不回传 Wi-Fi 明文密码；
  - n96 起 `sleep_mode` / `sleep_dim_min` / `sleep_off_min` 在设备上没有该键时为 `null`（固件按“开启 + 板型默认时间”处理），`wifi_slots` 只列 ssid 与 password 两键都在的槽位（与固件 `SsidManager` 一致）；
  - `inspect` / `write` 均拦截激光作业/不确定作业及处于激活期且未撤销的固件下载 `downloading` 状态 `usb_blocked_firmware_busy`）、`write{port,expected_mac?,confirmed,auto_allow?,unrevoke?,patch?:{retain_slots?,new_wifi?:{ssid,password},ota_url?,max_tx_power?,remember_bssid?,sleep_mode?,sleep_dim_min?,sleep_off_min?,board_uuid?,ws_token?,ws_url?}}`（强制要求 `confirmed:true`、一致的 `expected_mac` 以及 `partition.has_xiaozhi_markers` 或 `board`/`websocket` 命名空间，未检出小智特征返回 `usb_wrong_device` 拒绝写入；
  - 拒绝占用激光机串口与激光/固件并发；仅当开启 `auto_allow` 且未清空 `ota_url` 与 `ws_url` 时按设备绑定或生成的 `board:uuid` 通过 `TokenSigner` 预签 `websocket:token` 并经 `bind_usb_voice_device` 在 `voice_devices` 预先登记/换绑 `client_id` 为 `allowed` 且保留原机型固件记录，关闭 `auto_allow`、清空 `ota_url` 或清空 `ws_url` 时同步抹除旧 `websocket:token` 与 `websocket:url`；
  - 写前内存往返校验后写入闪存并复位，返回 `{ok:true,port,device,partition,nvs,known_device,auto_allowed}`）。
  - **n96（2026-11-14）修订**：`auto_allow` 缺省改为 `false`；设备在 `voice_devices` 中为 `revoked` 时，`auto_allow:true` 还须带 `unrevoke:true`，否则返回 409 `usb_device_revoked`；ESP32-P4（`device.chip == "esp32p4"`，上报的 Device-Id 是协处理器 MAC）不自动放行、不预签密钥，返回 `auto_allow_skipped` 说明。
  - 写入改为：芯片停在下载程序内写入 → 芯片侧 `FLASH_MD5` 与镜像比对 → 写入出错或不一致时把读出的原始 NVS 写回并再校验（成功返回 502 `usb_flash_write_rolled_back`，再失败返回 502 `usb_flash_restore_failed`）→ 复位；写入已校验无误而复位出错时仍算成功，返回 `reset_warning`。
  - `patch` 中 `max_tx_power` / `remember_bssid` / `sleep_*` 不传即不动设备原值，`sleep_dim_min` / `sleep_off_min` 传 `-1` 擦除该键回到板型默认、`0..=1440` 为分钟数（仅在本次提交了等待时间时校验“关屏须晚于变暗”）；`ota_url` 按固件 `wifi_config::IsValidOtaUrl` 同一规则校验；`new_wifi.ssid` 按原样保存（只拒绝全空白）。
  - 分区表还须满足 NVS 起点按 4 KiB 对齐、不早于 `0x9000`、不与其他分区重叠、不超出芯片 Flash 容量；NVS 中键名不是合法 UTF-8 时拒绝读写（`usb_nvs_invalid`）。
  - macOS 上 `/dev/tty.X` 与 `/dev/cu.X` 视为同一串口。
  - 说明：官方固件实际使用的协议由 OTA 应答决定且 OTA 应答会覆盖 `websocket` 设置，所以“开机直连 MOSS”真正起作用的是写入的 `ota_url` 加上 MOSS 里的“已允许”记录，预签的 `websocket:url` / `token` 只是兜底。
- **n103（2026-11-22）新增两个只读动作**（不碰串口、不占配网锁、不写诊断，请求同样 `deny_unknown_fields`）：`wifi_current{}`（电脑当前连接的 Wi-Fi）与 `wifi_scan{}`（扫描附近，Windows 监听 `WlanRegisterNotification` 扫描完成通知提前返回、最长兜底 3.5 秒，macOS 数秒），均返回 `{platform:"macos"|"windows"|"linux",permission:"granted"|"not_determined"|"denied"|"services_off",current:{ssid,signal,bands,secure,wpa3_only?,current}|null,networks:[同结构],hint:string|null}`；
- `signal` 为 0–100，`bands` 取 `2.4g` / `5g` / `6g`，`secure` 未知时为 `null`，`wpa3_only` 仅在可判定且网络只宣告 WPA3（不含 WPA2 过渡模式或开放，macOS 查 `CWSecurity`、Windows 解析 BSS 列表 RSN IE Tag 48 AKM、Linux 解析 `nmcli` `SECURITY`）时为 `true`、`false` 或省略；`wifi_current` 的 `networks` 恒为空数组；
- 同名多 AP 合并（任一 AP 兼容 WPA2 / 开放即不算 `wpa3_only`），隐藏网络与超过 32 字节的名字不返回；从不返回任何 Wi-Fi 密码。
- 没有定位授权（macOS / Windows 11 24H2 起）时不报错，`permission` 非 `granted` 且 `hint` 说明去哪里打开；电脑 Wi-Fi 开关关着（macOS `powerOn` 为假、Windows 所有射频软 / 硬开关关闭、Linux `nmcli radio wifi` 为 `disabled`）时返回 503 `wifi_radio_off`；没有无线网卡、WLAN 服务未运行或没有 `nmcli` 时返回 503 `wifi_unavailable`。
- 另有 `open_wifi_settings{target:"location"|"wifi"}` 打开系统设置的定位权限页或 Wi-Fi 设置页，只用固定地址（macOS `x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices` / `x-apple.systempreferences:com.apple.wifi-settings-extension`，Windows `ms-settings:privacy-location` / `ms-settings:network-wifi`），不接受任意地址，成功返回 `{opened:true}`，Linux 返回 503 `wifi_unavailable`。
- macOS 上桌面命令在查询前于主线程调用 `moss_voice_host::prepare_wifi_location_permission` 请求定位授权。
- 另 `lan_ipv4_addrs` / `ota_ip_url` 选址（2026-11-22）：排除代理 TUN、Tailscale 与虚拟机网卡后，优先取系统路由表默认出网的真实物理网卡；代理接管默认路由时有线网口（`以太网`/`Ethernet`/`eth*`/`enp*`）优先于无线网口，避免双网卡电脑默认向板子写入不稳定的动态 Wi-Fi IP。

## 5. `/v1` 接口与鉴权

| 路径 | 方法 | 用途 | 认证 |
|---|---|---|---|
| `/v1/capabilities` | GET | `{http:true, serial:true, network:true, shell:false, tray:<桌面平台>, command_execution:<MOSS_ENABLE_DEVELOPER_COMMANDS=true>}` | 公开 |
| `/v1/events` | GET SSE | 缺省保持一次性事件：返回单条 `event: ready`（`data` 为 `{workflow_id, status}`）后关闭；带 `?stream=1` 时升级为长连接流式 SSE（独立并发槽上限 8，其中 4 个专留给回环来源，显式携带非法 `Origin` 在占槽前一律 403 `origin_not_allowed`；升级后立即归还 HTTP 连接槽，绝不挤占本机急停预留名额；空闲时每秒探测对端 FIN 及时释放断连名额），依次推送 `event: ready`、实时状态/进度变更 `event: update`（15 秒空闲保活 `: keepalive`）与终态 `event: done`，前端数字孪生通过鉴权 `fetch` 流式订阅 | 同旧路由规则 |
| `/v1/material-lab/bootstrap` | GET | 材料实验室首屏一次性初始化数据，字段按 §2.3；只读，不触设备 | 同旧路由规则 |
| `/v1/auth/challenge` | POST | 生成 6 位数字配对码，`result:{pairing_code, expires_at, valid_seconds}`，5 分钟过期；**仅回环地址允许**，启用桌面会话时须带有效 `X-Moss-Desktop-Session`（否则 403 `desktop_session_required`） | 回环（桌面版须桌面会话） |
| `/v1/auth/pair` | POST | `{pairing_code}` → `result:{token, pairing_id}` | 非回环时唯一免 Bearer 的数据接口 |
| `/v1/approvals?status=pending` | GET | 审批列表（新的在前，最多 50 条，先处理到期）：`result:{approvals:[…], server_time, ttl_seconds}`；每条为 `ApprovalRecord` 加 `target:{mode, label}`（串口显示端口名，网络设备显示“网络设备”，**不含地址**）；`status` 可为 `pending/approved/rejected/expired/executed/failed/all`，其他值 400 | 桌面会话 |
| `/v1/approvals/{id}/approve` | POST | 见下方「`/v1/approvals/{id}/approve`」详述 | 桌面会话 |
| `/v1/approvals/{id}/reject` | POST | `{reason?}` → `result` 为拒绝后的审批 | 桌面会话 |

- **`/v1/approvals/{id}/approve`（用途）**：
  - `{digest, expected_dry_run?}`：按当前记录重算摘要（含 `gcode_sha256`、材料厚度、参数、`layers` 各层功率/速度/遍数/气泵开关及指令、`air_assist` 与 `send_mode`，r95 ②），与审批卡提交值和创建时的值都一致才批准；
  - 2026-12-26（A4）起激光类审批支持可选布尔 `expected_dry_run`（由桌面审批卡传入卡片显示的空跑状态），批准前与重算摘要后均与当前空跑状态核对，不符返回 409 `dry_run_required_but_disabled` / `dry_run_state_mismatch` 且保持 `pending`（零设备写入），为 `true` 时执行重放同步注入 `require_dry_run: true` 防 TOCTOU。先读审批记录，仅待批项进入启动分流。
  - 已执行的重复批准返回 409 `approval_consumed`、已经执行过的提示和原 `detail.approval.outcome`。
  - 无法核实执行结果时 `detail.state` 为 `indeterminate`，读库故障返回 503 `approval_indeterminate`。
  - 待批项关联的 `launch_id` 已作废时返 409 `launch_voided`；审批与启动编号一对一并随审批落库，同一审批来了第二个编号返 409 `approval_launch_conflict`、原绑定不变，编号已拒绝或登记丢失时返 409 `launch_not_pending` 并拒绝该审批；批准失败后按数据库真实状态处理（仍待批则恢复等待，查不清保持等待），MOSS 重启前尚未批准的审批返 410 `approval_expired`；
  - 同一审批并发批准且关联 `launch_id` 已处于 `Connecting` 时第二次批准直接返 409 `launch_in_progress` 不执行。
  - 随后立即以审批身份重放原请求（使用审批保存的连接参数，走全部现有门禁）。
  - 成功 200 `result:{approval, result}`；失败透传执行错误码，`detail.approval` 为最新审批状态

- 认证规则（在 §1.6 来源校验之后）：来源为回环地址时所有路由免认证。
- 非回环时，`GET /api/health`、`/v1/capabilities`、`/api/system/info`、页面与静态资源（`/`、`/draw`、`/draw/*`、`/material-lab`、`/twin`、`/voice`、`/camera`、`/assets/*`、`/vendor/*`）公开，`POST /v1/auth/pair` 免 Bearer，其余数据接口（`/api/*`、`/v1/*`、`/preview`）要求 `Authorization: Bearer <token>`，缺失返回 401 `需要 Bearer 鉴权`，无效返回 401 `Bearer 鉴权失败`。

审批请求编号（2026-10-10）：可信语音 device/session、局域网 pairing_id 或网关 session 构成调用方作用域；新记录 `request_id` 为 `scope-v1:` 哈希。相同作用域和编号仅在执行参数及摘要一致时复用，不一致返回 409 `approval_request_conflict`；超过 128 字符拒绝。旧记录保持可读；旧 McpBridge 没有独立可信身份，不按自报编号复用审批。`voice_session_revoked` 表示旧语音会话不再有调用权，重新允许设备不恢复旧会话和旧审批。

- 桌面会话（技术书 §5.3，2026-10-06）：Tauri 桌面壳启动时调用 `ApiService::enable_desktop_session` 生成 32 字节随机会话值，页面经命令 `get_desktop_session` 取得、只存内存（该命令只交给 `main` 窗口且页面来源等于本进程后端地址，其他窗口或来源返回错误，2026-10-13），所有 API 请求带 `X-Moss-Desktop-Session`。
- 该头**只在回环连接上有效**；值不对、或后端没有开启会话（独立 `moss-host serve`）、或来自非回环连接时一律 403 `desktop_session_invalid`（前端重新取会话后只重试一次）。
- 有效时调用方上下文为 `Desktop`：严格模式下可直接发送，并且是唯一能调用 `/v1/approvals*` 的身份；其他身份调用审批接口得到 403 `desktop_session_required`。

- 审批相关错误码：`approval_not_found` 404、`approval_expired` 410、`approval_consumed` / `approval_rejected` / `approval_not_approved` / `approval_mismatch` 409、`approval_invalid_request` / `target_required` 400、`approval_unavailable` 503；
- 严格模式下非桌面来源的 R3 请求得到 202 `result.status = "approval_required"`（`approval_id`、`expires_at`、`summary`、`speech`），回环无凭据得到 403 `strict_mode_blocked`。

- 语音中心（技术书 §9.4.6，P4-07）**不是 HTTP 接口**：以 Tauri 命令提供，只能由 MOSS 桌面窗口调用；改写设置、启停内置服务、管理本地模型、本地模型下载删除、设备允许与改名，以及视觉/音乐/Agent 全部命令，另要求调用窗口为 `main` 且来源等于本进程后端地址，否则返回 `voice_acl_denied`（2026-10-13）；只读的 `voice_status`、`voice_mode_changes`、`voice_builtin_status` 不受此限；
- HTTP 后端（桌面内置、独立 `moss-host serve`、Android）都没有 `/v1/voice/*`，一律 404（A-68）。
- 命令与参数：`voice_status()`、`voice_save_settings({settings})`（返回与 `voice_status` 相同的内容，另含 `reconnected`：本次保存是否重新发起了接入点连接且有桥启动；地址未变或没有可连接的接入点时为 `false`；握手是否成功看 `bridge.connected`，2026-10-14）、`voice_mode_changes({mode})`、`voice_set_mode({mode})`（`official` / `builtin`；其他值含旧的 `self_hosted` 返回 400 `voice_mode_invalid`；官方 ↔ 内置切换不改接入点与严格模式）、`exit_application()`。
- `voice_status` 返回 `mode`、`settings`（`builtin_ws_port`、`builtin_http_port`、`builtin_mqtt_*`、`builtin_udp_port`、`official_mcp_endpoint`（当前顶层 `mcp_endpoint`，脱敏）与 `official_mcp_endpoint_set`）、`mcp_endpoint`、`bridge`、`strict{enabled, from_env}`、`gateway`、`mcp`。
- 2026-11-17 起自建服务端链路删除：`voice_server_start/stop/restart`、`voice_server_log`、`voice_models_test`、`voice_models_save`、`voice_detect_python` 不再存在，`voice_status` 不再含 `server`、`server_config`、`endpoint`、`device`、`models`、`strict.locked` 及自建相关 `settings` 字段，`voice_save_settings` 传入 `server_dir` / `python` / `args` / `server_port` / `self_hosted_mcp_endpoint` / `endpoint_health_url` 及其 `clear_*` 时忽略，`exit_application` 不再接受 `stopServer`。
- 接入点与工具（NV8）：`voice_save_settings` 另接受 `add_extra_mcp_endpoint`（附加官方接入点，`ws://` / `wss://`、不含占位符、不能重复、最多 4 个）、`remove_extra_mcp_endpoint`（编号 `extra-N`）、`disabled_tools`（关闭的工具名数组，整体替换；未知工具或 `laser_safe_action_tool` 返回 400 `voice_settings_invalid`），写入 `settings.json` 顶层 `mcp_extra_endpoints` / `mcp_disabled_tools`（列表为空时删除键）并按需重连小智桥；
- `voice_status` 另含 `mcp`：`{endpoints[]: {id, endpoint(脱敏), connected, connected_at, connections, last_error, client, identity{fields, issued_at, expires_at, expired} | null}, max_extra_endpoints, tools[]: {name, description, enabled, can_disable, voice_hidden, calls, failures, denied, last_at, last_caller}}`。
- 被关闭的工具经接入点或内置语音调用时返回工具错误 `tool_disabled`。
- 内置语音服务（NV1）：`voice_builtin_status({lite?})`（`lite=true` 时省略数 MB 静态表情/画风 GIF 字典并启用 4 秒本地环境/IP 探测缓存供 2s 轮询复用，首屏与动作变更仍全量拉取，2026-11-12）、`voice_builtin_start()`、`voice_builtin_stop()`、`voice_device_set_status({deviceId, status})`（`allowed` / `revoked`）、`voice_device_rename({deviceId, name})`、`voice_device_remove({deviceId})`（n134：仅限 `allowed` / `pending` 设备，断开在线会话、同事务过期未消费语音审批、清理待推送固件/资源包与 `builtin_device_prefs` 并删除 `voice_devices` 行，保留对话记录与长期记忆；`revoked` 设备返回 409 `voice_device_revoked`）、
- `voice_builtin_models_test({section,input})`（仅 `colab`、`chain`、`jev_preconnect`、`local_tts`、`tts_clone`、`local_tts_clone`。整链 `steps.tts.fallback` 表示本次选用本地备用合成，单独统计。`jev_preconnect` 只读取已绑定的语音 Jev，忽略 input，不接受地址，返回 null 表示已处理预连请求，不代表模型可用。
- `section="local_tts"` 试听本地合成音色，`input` 为 `{model_id, speaker, speed?, transcript?}`，`speed` 须在 0.5～2.0，非 1.0 时当场合成、不读也不写本机试听缓存，Qwen3-TTS 0.6B 固定按 1.0、1.7B 把语速换成说话指令，`qwen3_tts_1_7b_clone` 按当前参考录音与可选 `transcript` 草稿当场克隆试听，返回另含 `speed`，n124 / n126 / n131；
- `section="local_tts_clone"` 管理本地离线声音克隆参考音色，`input` 为 `{action: "upload"|"update_transcript"|"clear", file_name?, audio_base64?, transcript?}`，校验 3～30s / ≥16 kHz / ≤7 MB WAV 并归一化为标准 16-bit 单声道 PCM WAV 落盘（单调递增 `generation`），`transcript` 留空上传时仅调用本机已安装的本地语音识别提取原话（绝不外发云端），脱敏返回 `tts_clone_ref{configured,generation,file_name,sample_rate,duration_secs,transcript,mode}` 与更新后的 `status`，n131）、`voice_builtin_models_list({section,input})`（仅 `local_tts`、`tts_voices`）。
- 千问复刻 `tts_clone` 与列音色 `tts_voices` 均须传 DashScope 账本 `input.provider_id`。
- 复刻还需 `model` 和 `audio_base64`，可选 `file_name`、`prefix`、`speed`（0.5～2.0）。
- 列音色可按 `model` 筛选；`provider_id` 为 ElevenLabs 账号时改为手动只读一次 `GET /v1/voices`，返回 `{ok,voices:[{voice_id,name}],detail?}`，不合成、不计费（2026-12-23）。
- 已移除 `voice_builtin_models_save` 和通用云端测试、列表分区。

- 切换来源时 `voice_local_save({settings})` 可带 `expected_slot_bindings`（2026-12-24）。
- 键只允许 `voice_asr` / `voice_tts` / `voice_llm` / `voice_jev`，每项是 `{provider_id, model_id, expected_binding_scope}`。
- 它只能和来源字段（`asr`、`asr_model`、`tts`、`tts_model`、`tts_speaker`、`vad`、`vad_model`、`jev_filter_enabled`、`jev_model`）一起出现，否则 400 `voice_settings_invalid`。
- 带了就按账本写锁、数据库、设置文件的顺序在同一临界区比对并写入；任一槽不符返回 409 `voice_binding_changed`，不写设置、不启动服务。
- 身份一致但已不能用（停用、缺少 API Key，或 `voice_tts` 音色条件不满足）返回 400 `voice_settings_invalid` 并带原因，同样不写、不启动。不带该字段时行为与以前相同，错误优先级也不变。这把锁在热替换或重启之前放开。服务本来停着时，保存成功不会把它标成运行中。
- `voice_builtin_status.registry_bindings` 与 `voice_vision_status.registry_binding` 在 `registry_ref` 时另有 `expected_binding_scope`（槽位记下的协议、规范化源站、路径前缀；不含密钥，源站不含账号和查询参数），跟这次状态一起返回，只出现在主窗口的语音状态里。诊断包不收录 `registry_bindings`。
- 视觉选云端时，供应商指向 MOSS 自身监听端口返回 400 `vision_invalid`（文案含“自身监听端口”），在锁内身份与可用性核对通过后仍返回，不写设置。

- 本地模型的 `voice_local_save({settings})` 移除 `llm_active_profile`、`asr_active_profile`、`tts_active_profile`、`jev_active_profile`（2026-12-24 n253 起删除 `llm_fast_reply`、`read_only_shortcuts`、`asr_beam_search`、`asr_homophone_fix`、`screen_preview_sync`、`job_done_announce`、`ignore_bystanders`、`jev_unfinished_hold`、`jev_fast_route`、`jev_tool_prune`、`jev_memory_filter`：这些行为固定开启，旧设置里存过的值会被忽略并在下次保存时清掉；
- `wait_cue_style`：等待提示方式，枚举 `"tone" | "voice" | "off"`，默认 `"tone"`［兼容旧布尔字段 `wait_cue`：旧配置 `wait_cue=false` 读入折算为 `"off"`，写回时保持 `wait_cue == (wait_cue_style != "off")` 一致］，确认用户说完放行后超过 **3 秒**尚未开始输出可见正文，或已出正文再等 1 秒宽限仍未出声时触发至多一次：`tone` 播代码生成的约 0.30 秒 -20 dBFS 双短正弦轻提示音且不下发字幕、不记入 `spoken`，`voice` 从预合成缓存随机挑一句 `THINKING_WAIT_CUE`（`“我想想 / 让我想想 / 我琢磨一下 / 这个我想想”`，同一会话内连续两次不重复，不记入 `spoken`），`off` 不提示，n162 / n177 / n178 / n186，2026-12-01；
- `asr` / `tts` / `vad` / `kws` 开关、`vad_model` / `asr_model` / `tts_model` / `kws_model`（选用的模型 id，须存在且类别相符，否则 400 `voice_settings_invalid`；`kws` 默认 `false`）、`tts_speaker`（`qwen3_tts_0_6b` / `qwen3_tts_1_7b` 支持 0～8 音色并在切换模型越界时自动归位）、`tts_speed`、`mirror`；
- 非热更新字段在运行中会重启内置服务，返回状态另含 `restarted` 与 `hot_applied`（是否全部为热更新字段、无需重启，含 `screen_card_style`、`debug_trace_enabled`、`chat_log_enabled`、`clear_debug_traces`、`persona_style`、`persona_prompt`、`custom_personas`、`persona_risk_notes`、`screen_pack_auto_keep`、`wait_cue`、`wait_cue_style`））、
- `voice_local_model_download({id})` / `voice_local_model_cancel({id})` / `voice_local_model_delete({id})`（`CATALOG` 29 项 id：判停 `silero_vad` / `silero_vad_v6` / `ten_vad`，识别 `sense_voice` / `sense_voice_2025` / `x_asr_streaming` / `paraformer_streaming` / `qwen3_asr_0_6b` / `firered_asr2_ctc`，合成 `kokoro` / `kokoro_v11` / `matcha_zh_en` / `melo_tts_zh_en` / `qwen3_tts_0_6b` / `qwen3_tts_1_7b` / `qwen3_tts_1_7b_clone` / `zipvoice_distill` / `moss_vits`，命令词抗噪 `kws_zipformer_zh`，声纹 `campplus_sv_zh_cn_16k_common`，Jev `onejev_1_6_0_8b` / `onejev_1_6_4b` / `onejev_1_6_9b` / `laya_multilingual`，视觉 `qwen3_vl_2b` / `qwen3_vl_4b` / `qwen3_5_2b` / `qwen3_5_4b`，小智屏幕全量补字库 `xiaozhi_noto_v1_full`；
- 删除判停/识别/合成模型时等待 `chain_test_lock` 并拦截正在运行的相关推理子进程 `moss-voice-local`、`SpeechCppWorker`、`AudioCppWorker` 及兜底合成 `FallbackTtsDeleteGuard`，返回 409 `local_model_in_use`，而 `xiaozhi_noto_v1_full` 与视觉模型不受上述占用拦截、运行期可直接删除，删除本地合成模型前自动停止后台音色试听预热子进程释放句柄；
- 下载/删除 `qwen3_tts_0_6b` / `qwen3_tts_1_7b` 按需管理（两档共用，删掉最后一档才删运行时） `<models>/.runtime/speech-v0.10.1/<platform>/` 免 Python 运行时，下载/删除 `qwen3_tts_1_7b_clone` 按需管理 `<models>/.runtime/audiocpp-v0.9.6/<platform>/` 免 Python 运行时（已上传的参考录音保留在 `<runtime_root>/local-tts-clone/`）；
- `xiaozhi_noto_v1_full` 在内置服务启动时后台按需自动拉取官方 `files.xiaozhi.me` 归档，用户手动取消或删除后写 `.noto_v1_full_dismissed` 标记不再自动重下，再次手动点击下载即清除标记，n83，2026-11-12；多个模型可同时下载，同一模型重复下载返回 409；删除先把模型整体改名到 `.trash-*` 再删，文件被占用时返回 500 `local_model_delete_failed` 且模型原样保留；删掉同目录最后一档 OneJev/视觉模型时一并删除自动下载的推理引擎 `<models>/.runtime/llama-*`（用户自备的 `<models>/llama` 不动）；
- 删除 `laya_multilingual` 时取消进行中的环境准备，并删除带 `.moss-managed` 标记的 MOSS 自建虚拟环境，2026-11-07）、
- `voice_local_laya_setup({action})`（`start` / `cancel`：用本机 Python 3.10+ 在 Laya 根目录创建 `.venv` 并安装 `laya[serve]`，有 NVIDIA 驱动时先装对应 CUDA 版 PyTorch；本机没有可用 Python 或设置了 `MOSS_LAYA_PYTHON` 时返回 412 `laya_env_missing` 并说明原因；下载 `laya_multilingual` 且运行环境未就绪时后端自动开始准备，`laya_multilingual:force` 只下载权重，2026-11-07）；
- `voice_builtin_status` 另含 `sessions[]`（按每台在线设备的当前活跃会话去重，过滤重启残留的半开旧连接，每条另带 `text_font_size` / `text_font_bpp`，n83 / n84）与 `local`（设置、`models[]` 的 `id`、`kind`（`vad` / `asr` / `tts` / `kws` / `speaker` / `jev` / `vision` / `font`）、`engine`、`label`、`note`（优缺点）、`size`（含附加文件）、`streaming`、`voices{default, max, hint}`（仅多音色合成模型）、`speed_adjustable`（仅合成模型：能否调语速，Qwen3-TTS 0.6B 为 `false`，前端不显示语速框，n126）、`installed` 与 `progress{state: downloading/preparing_runtime/waiting_runtime/verifying/installing/failed/cancelled}`（`preparing_runtime{done,total}`：OneJev 正在下载共用推理引擎；`waiting_runtime`：另一档正在安装推理引擎，排队中，可取消）、
- `speech_env{installed,ready,binary_found,accelerator_label,summary}`、`audiocpp_env{installed,ready,binary_found,backend,accelerator_label,summary}`、`tts_clone_ref{configured,generation,file_name,sample_rate,duration_secs,transcript,mode}`、`laya_env`（另含 `managed`、`venv_dir`）、`laya_setup{state: idle/running/done/failed/cancelled, stage, step, steps, detail, elapsed_secs, summary, accelerator, message, log[]}`、
- `jev_runtime{model, state: cloud/not_installed/idle/stopped/starting/ready/failed, accelerator, error, notice}`（所选本地 Jev 的实际运行情况：`failed` 时 `error` 为后台启动失败或推理进程意外退出的原因，可能附推理进程最后几行错误输出；`notice` 为 9B 自动关闭“没说完”判断、无显卡加速时 4B / 9B 偏慢等提示，2026-11-07）、`helper_found`、`helper_running`、`ready`）。
- `voice_builtin_status` 返回 `mode`（`chat` / `echo`）、`link_mode`、`ota_url`、`ota_ip_url`、`ota_ip_urls`、`models`（只读摘要，不含密钥）、`last_error`；错误码另有 `builtin_start_failed`（409，端口被占用等）、`voice_device_revoked`（409，已撤销设备不可移除）、`voice_device_not_found`（404）、`voice_device_invalid`（400）。
- 内置服务对设备开放的端口只提供小智协议：`GET/POST /xiaozhi/ota/`（OTA 端口，默认 8003）与任意路径的 WebSocket（设备端口，默认 8000），见内置语音技术书 §13。
- 失败统一为 `{code, message, status}`，常见 `code`：`voice_settings_invalid` / `voice_mode_invalid` / `model_input_invalid`（400）、`voice_mode_switch_failed`（已回滚）、`voice_desktop_only`（移动端）。返回内容中带令牌的地址均已脱敏，不含任何模型密钥。

- 配对语义（`AuthManager`）：配对码按来源 IP 限流，连续错误 5 次锁定 15 分钟，锁定时返回 429 `配对请求过于频繁，请稍后重试` 并带 `Retry-After`；配对码无效、已使用或已过期统一返回 400 `配对码无效或已过期`，不通过文案区分原因。
- token 为 32 字节 CSPRNG 随机值的 Base64，服务端只保存其 SHA-256 哈希与 `pairing_id`。
- 已配对 token 哈希（`lan_paired_tokens`）与固定配对码哈希（`lan_static_pin_hash`）在 `AuthManager` 锁内同步持久化于运行目录 `settings.json`（重启后仍保持配对，支持通过 `/api/settings` 全部撤销，写盘失败中止变更；已删除的 `auth_pairings` 表不再写入），仅 5 分钟临时配对码与限流计数存在进程内存中。
- 非回环部署默认仅限受信任局域网明文 HTTP，禁止公网直连；跨网必须由前置代理终结 TLS。移动端复用同一套路由，不新增独立的危险操作接口。

- **本机声音克隆（n209 / n214）**。
  - `voice_managed_clone({input})` 仅授予经过来源校验的主窗口。
  - `detect` 返回候选引擎、建议后端和磁盘/内存概况，并按宿主保活清理同口径附带 `tested`（`{engine, generation_ok: true, warm: bool} | null`，参考音色 `generation` 或 TTS 选择变化后清空，**不返回回执字符串本身**）与 `active_engine`（`"index_tts" | "gpt_sovits" | "gpt_sovits_v5" | null`，Colab 接管时为 `null`）；
  - n214 起另含受管 GPT-SoVITS：`gpt_sovits_note` / `gpt_sovits_v5_note`（可用时写明用 GPU 还是 CPU，不可用时写明缺什么，内存与磁盘门槛是估算值）、`gpt_sovits_fix` / `gpt_sovits_v5_fix`（完全不可选的原因：`platform` / `memory` / `disk`，可选时为 `null`）、
  - `gpt_sovits_gpu_fix` / `gpt_sovits_v5_gpu_fix`（没用 GPU 加速的原因：`no_nvidia`［没有 `nvidia-smi`，多半是没有 NVIDIA 显卡的电脑，不引导下载驱动］/ `gpu_unreadable`［驱动版本读到了但显卡列表读不到，措辞不说“没有驱动”］/ `update_driver`［驱动 CUDA 低于 12.8］/ `unsupported_gpu`［计算能力低于 7.5 或显存不足；锁定的 torch 2.7.1+cu128 轮子只带 sm_75 及以上的内核］/ `free_vram`，用了 GPU 或本机没有 GPU 方案时为 `null`；`install_driver` 已不再返回，IndexTTS 的 `index_fix` 同样改用 `no_nvidia` / `gpu_unreadable`）和 `gpt_sovits_variants[]`（`{engine, label, backend: "cuda" | "cpu" | null, download_mb, install_gb（估算）, prepared, cuda_switch_available, needs_prompt_text}`）；
  - 候选里 `engine` 为 `gpt_sovits` / `gpt_sovits_v5` 的项，`backend` 为 `cuda`（合格 NVIDIA 显卡，或已按 CUDA 准备好的环境）或 `cpu`（含 macOS）。
  - 两个版本共用一个 Python 环境：任一版本已准备好时，另一个版本的 `backend` 沿用该环境的后端，不按自己的显卡判定另选；`cuda_switch_available` 为 `true` 表示环境是按 CPU 准备的、但这台电脑的显卡现在达标且磁盘放得下 CUDA 版 torch（约 11 GB），前端据此给「改用显卡重新准备」。
  - `prepare` 传 `engine: "index_tts" | "qwen" | "gpt_sovits" | "gpt_sovits_v5"`；GPT-SoVITS 另接受可选 `switch_backend: "cuda"`（只认这一个取值，其他值返回 `model_input_invalid`）：宿主按当场的检测结果核对对应版本的 `cuda_switch_available`，不满足返回 409 `clone_setup_failed` 并说明原因、不开始下载；
  - 满足时先把 CUDA 版环境装入暂存目录，装好后停掉所有在跑的受管 GPT-SoVITS 进程（Windows 上运行中的进程锁着环境里的 DLL）、替换环境期间拒绝启动新的 GPT-SoVITS 进程，换上新环境后立即同步已就绪版本的“已准备”标记指向 CUDA（中途失败或取消清理暂存目录、保留原 CPU 环境与标记），再下载缺失权重并试听。
  - 不带 `switch_backend` 时后端以已有环境为准，不会悄悄换后端。
  - GPT-SoVITS 准备前先核对已保存的参考录音（v5 须 3～10 秒并带原话，不合格直接返回说明，不开始下载），阶段依次为“下载 GPT-SoVITS 程序文件（n/总数）”、“准备 GPT-SoVITS 专用 Python 和依赖：<安装工具最新一行>”、“下载模型权重（已下载 / 总量、百分比）”、“启动 <版本> 并生成试听音频”；返回的试听另含 `device`（`cpu` / `cuda`，仅 GPT-SoVITS）。
  - 实际合成成功返回 `audio_data_url`、本次试听文字 `preview_text`、音色来源 `voice_source`（`"reference"` 用户参考录音 / `"sample"` 内置示例晓晓，均不含路径）和内存中的一次性 `receipt`。
  - `progress` 返回运行阶段，`cancel` 请求取消准备。
  - `enable` 传 `receipt`，重新校验当前来源、参考音色和已安装文件，启用后返回内置语音服务状态。
  - `preview_active` 测试当前启用的受管引擎（IndexTTS 或 GPT-SoVITS），同样返回 `audio_data_url`、`preview_text`、`voice_source`（GPT-SoVITS 另带 `device`）。
  - `voice_builtin_status.local` 含 `settings.managed_indextts`（默认 `false`）和 `managed_indextts_ready`；
  - n214 起另含 `settings.managed_gpt_sovits`（`"gpt_sovits"` / `"gpt_sovits_v5"`，未启用时不出现，与 `managed_indextts` 互斥，旧设置缺省为未启用）、`managed_gpt_sovits_ready`（`{gpt_sovits: bool, gpt_sovits_v5: bool}`）和 `managed_clone_engine`（当前选用的受管引擎：`indextts` / `gpt_sovits` / `gpt_sovits_v5` / `null`）；
  - 2026-12-06 起另含服务运行期受管克隆加载状态 `managed_clone_state`（`"loading" | "ready" | "failed" | null`，停服、回声模式或非受管克隆时为 `null`）、`managed_clone_elapsed_secs`（`u64 | null`，加载中为已耗时秒数，就绪/失败为加载耗时秒数）与 `managed_clone_error`（`string | null`，仅 `failed` 时给出脱敏中文失败原因，不含路径与密钥）；
  - `voice_builtin_status` 顶层 `local.tts_model` 在选用受管引擎时为 `indextts_2_5` / `gpt_sovits` / `gpt_sovits_v5`。
  - `voice_local_save` 把 `tts` 设为任意值都会清除两个受管引擎标记（与 n211「设为当前使用」一致）。运行诊断仅显示可用状态，回环端口和运行密钥由宿主保管。
- **补齐本机推理组件（n209）**。`voice_local_model_download("<model-id>:runtime")` 针对已有的原生模型只准备对应推理组件，复用下载进度与取消。`local.models[].runtime_missing` 表示已有权重、缺少推理组件。Laya 由 `voice_local_laya_setup("start")` 按需准备私有 Python。
- **下载并启用（n254）**。
  - `voice_local_model_download({id, enable?, speaker?})`：`enable` 省略或为 `false` 时只下载；为 `true` 时下载成功并通过校验后由后端切换到它，只支持本地看图模型与普通本地合成模型（`speaker` 只对合成有意义，省略用默认音色）。
  - 已在下载则接上那次下载，已装好则直接启用，缺推理组件则先补齐。
  - 不支持的模型或音色返回 400 `local_model_enable_invalid`，Colab 接管中返回 409 `local_model_enable_locked`，下载没能开始返回 409 `local_model_download_failed`。
  - `voice_builtin_status` 的 `local.enable_after_download` 为 `{vision, tts}`，各为 `null` 或 `{model_id, speaker, state, message}`；`state` 为 `waiting` 或 `stopped`（`message` 写明没启用的原因）。
  - 已写入设置但运行中的服务没换成（含由备用合成顶替）也是 `stopped`，服务之后用上该模型与音色时变回 `null`。
  - 意图只在内存，绑定那一次下载；用户改过来源、模型、音色或云端绑定后不再切换，`voice_local_model_cancel` 同时撤销，重启后与未完成的下载一起作废。

### 5.0 语音记录与诊断（n68，2026-11-07）

- **事件**：
  - `voice_builtin_status.events[]` 为全部保留的事件，新的在前，每条 `{seq, at, at_ms, level, source, category, text, hint?, detail?}`：`seq` 递增序号；
  - `source`（n76，2026-11-09）为 `xiaozhi`（小智设备、对话与模型链路）/ `laser`（激光雕刻机：握手、走边框、急停、设备操作失败、加工完成 / 停止 / 失败，经 `laser_api::ApiService::set_event_sink` 写入）/ `moss`（MOSS 软件本身：`internal` 分类、内置服务启停与启动失败、本地视觉模型进程、应用内更新失败），定义在 `moss_voice_server::DiagSource`，缺省视为 `xiaozhi`；`at` 为 Unix 秒（兼容旧界面）、`at_ms` 为 Unix 毫秒；
  - `level` 为 `info` / `warn` / `error`；
  - `category` 为闭集 `general`（一般流程）/ `network`（网络）/ `auth`（密钥或权限）/ `quota`（余额、额度、频率）/ `config`（地址、模型名、参数）/ `device`（小智设备）/ `firmware`（固件与资源包）/ `model`（模型服务或本地模型程序）/ `audio`（解码、判停、播放）/ `internal`（MOSS 内部），定义在 `moss_voice_providers::DiagCategory`，前端大白话映射在 `voiceState.js` 的 `VOICE_DIAG_CATEGORIES`；
  - `text` 是大白话说明，`hint` 是下一步建议，`detail` 是原始技术信息（底层错误链、服务方原话），写入前经 `scrub_diagnostic_text` 去掉疑似密钥、`token=` 一类参数、`Bearer` 后的值、地址里的账号密码、查询串与路径中的敏感 `key=val` 段、IPv4 地址，最长 2000 字并标“已截断”。没有建议或细节时不输出这两个字段。
- **保留与覆盖**：
  - 事件与耗时存在桌面端 `BuiltinVoice` 持有的 `DiagnosticsLog`（只在内存，不落盘），作为 `ServerConfig.diagnostics` 传给每次启动的服务，**服务停止、重启、崩溃重启都不清空**，退出 MOSS 才清空。
  - 日常记录（`info`）最多 300 条，错误与警告另一个缓冲最多 200 条，日常记录挤不掉错误；耗时最多 50 轮。
  - `events_dropped: {info, problems, timings, max_info, max_problems, max_timings}` 为已被覆盖的条数与各自上限，界面据此提示，不悄悄丢。
  - 排障原文 `debug_traces` 自 n81（2026-11-12）起默认开启（`builtin_local.chat_log_enabled=true`）并脱敏落盘到 SQLite `voice_chat_logs`（上限 500 条，状态接口读最近 200 条，对外导出诊断包在关闭开关时仍为空、开启时限最近 20 条），每条含完整回复 `reply`、屏幕已播句子 `spoken`、`audio_expected`（n173，2026-11-29：可选布尔值——非静音待机且非纯文字直通轮次为 `true`，常连静音待机 `device_silent` 或纯文字直通轮次为 `false`，迁移前历史旧记录为 `null`）、可选 `prompt_tokens` 与 `cached_prompt_tokens`（n175，2026-11-30：大模型流式请求对 `STREAM_USAGE_HOSTS` 白名单主机请求 `stream_options.include_usage` 后从末个 `usage` 分片提取的输入 token 总数与前缀缓存命中数［支持 `prompt_tokens_details.cached_tokens` 与 `prompt_cache_hit_tokens`］，未返回命中字段、名单外服务或应用重启后旧记录为 `null`/缺省）、
  - `truncated`（文字超过 2000 字或工具调用超过 16 个）与 `tools_dropped`，关闭开关只暂停新记录、清空须显式确认。
- **状态新增字段**：
  - `events_dropped`；`warnings[]`（当前生效的降级与迁移提示：本地音乐目录不可用、声纹按人记忆未生效、本地主合成（Qwen3-TTS / 声音克隆）在本机没能启动已改用备用本地合成［n156］、Windows 系统重置后 `Windows.old` 中仍有未迁回的旧模型或旧语音配置）；
  - `timings[]` 每轮另有 `device_id`、`at_ms`（结束时间）、可选 `prompt_tokens` / `cached_prompt_tokens`（n175）与 `voice_to_voice_ms`（n159，2026-11-29：用户说完［优先取 `stages["vad_end"]`，按键说话或快路径无 `vad_end` 时取 `utterance_end` / `interim_stop`，回退 `speech_end_at_ms`］到第一帧音频下发给设备［`first_audio_frame`］的毫秒数；被忽略、合成失败、常连静音待机、纯文字直通、被打断前未出声等无声轮次一律为 `null`，绝不记 `0`，同步写入 `TurnDebugTrace.voice_to_voice_ms`、SQLite `voice_chat_logs.voice_to_voice_ms` 与完整过程记录 `timing` / `turn_end`）；
  - `latency_summary: {window:20, sample_count, latest_ms, median_ms, p90_ms}`（n159 / n231：最近 20 个**非模拟**有效出声轮次的 `voice_to_voice_ms` 中位数与 P90 分位数［nearest-rank `ceil(0.9 * N) - 1`］，无有效轮次时 `latest_ms` / `median_ms` / `p90_ms` 均为 `null`）；
  - `scheme_latencies: {[combo_llm_key]: {real_samples_ms, real_updated_at_ms?, estimate_ms?, estimate_updated_at_ms?}}` 与 `current_combo_key: string | null`（n199 / n231：按 `{vad}|{kws}|{asr}|{tts}@{llm}` 落盘于 `<runtime_root>/voice-scheme-latencies.json` 的最近最多 10 轮非模拟真机开口耗时与连贯试跑估算，覆盖本地预设及云端 / Edge / Colab / 受管克隆混搭组合［空白折叠为 `_`，拦截 URL/IP/路径/密钥/`fallback`/`unknown`］；`current_combo_key` 运行中对话模式取实时标签、回声模式为 `null`、停止态按当前生效设置推导（不保证与启动后降级或加载失败态一致，启动后以实时标签为准），二者均不进入诊断包，配合 `timings[].models` 首项 `VAD:<id>` 与可选 `simulated:true`）；
  - `outcome` 取值 `running` / `done` / `failed`（n162：识别失败、大模型 8 秒完全无首个输出［含思考内容］且无备用模型或报错、工具轮数超限等整体失败轮次）/ `tts_failed` / `interrupted` / `ignored`（没识别出文字）/ `not_for_me` / `music_started` / `disconnected`。
  - 服务未运行时 `events` / `timings` / `latency_summary` 仍返回记录本内容。
  - `voice_builtin_models_test("chain", ...)` 全链路五步试跑（可选传入 `local_override: {vad?, vad_model?, kws?, kws_model?, asr?, asr_model?, tts?, tts_model?}` 仅在本次试跑内存中覆盖本地模型组合，不写盘、不重启服务，大模型沿用当前设置，n165）通过时在不改变原有 `steps{vad,asr,jev,llm,tts}` 与 `total_ms` 的前提下，额外返回首音频估算 `first_audio_ms = asr_ms + first_sentence_ms + tts_first_chunk_ms`、明细 `first_audio_breakdown{asr_ms, first_sentence_ms, tts_first_chunk_ms}` 及实际落盘的组合键 `combo_key: string | null`（n231，兜底降级或标签无效未落盘时为 `null`；流式合成取首块到达耗时、非流式合成取首句整句耗时；试跑未通过时为 `null`）。
- **写进记录的桌面端后台失败与提示**（以前只打印到看不见的控制台）：本机 Agent 只读工具挂载失败、本地模型下载残留清理、结束上次遗留的 OneJev 进程、固件下载记录恢复失败、本地 Jev（OneJev / Laya）各处启动失败、内置服务启动或重启失败（含随 MOSS 自动启动）、本地音乐目录不可用、声纹按人记忆未生效、Windows 系统重置后 `Windows.old` 旧版配置或模型待迁回提醒。
- **提供方错误**：
  - `ProviderError {message, category, hint, detail}`；网络错误按底层原因分开说（超时 / 域名解析失败 / TLS 证书 / 对方拒绝连接 / 网络不通 / 中途断开 / 其他）；HTTP 状态按 401、403 → `auth`，402、429 → `quota`，400、404、422、3xx → `config`，5xx → `model` 归类，服务方原话放 `detail`。
  - 对话出错记为 `error`（n162：对话请求 8 秒内完全无首个输出；n211 起大模型地址为本机、私网、链路本地、CGNAT 或 `.local` 时放宽到 30 秒，见 `openai::llm_first_token_timeout_for`［含 `<think>`、`reasoning_content` / `reasoning` 等思考内容与工具调用增量］且无备用大模型时记 `network` 类错误“大模型 8 秒没回应”）；已自动补救的（流式识别失败改整段识别、主大模型 8 秒无首个输出切备用大模型重试、主合成失败降级本地合成）记为 `warn`。
  - 整轮一句都没合成出来时（n246），设备收到一条 `alert`：`status` 写原因（合成密钥无效 / 合成额度不足 / 合成连不上 / 合成设置有误 / 语音合成出错），`message` 是回答原文；提示语“语音合成出错了，回答在屏幕上。”已有缓存时先念出来，没有缓存不再请求合成。退出轮、常连静音待机和还会重试的计时提醒不发。
  - 设备异常断开说明最可能原因（Wi-Fi 掉线、设备重启或断电）。
- **命令错误**：`CenterError` 另有可选 `detail`（原始技术信息，已脱敏）；数据库失败统一为“MOSS 本机设置数据库读写失败……”，Debug 文本只进 `detail`。
- **审批列表**：`GET /v1/approvals` 结果另有 `limit`（50）。界面写“最近 N 条”，满额时注明只显示最近 50 条。
- **导出诊断包**：
  - `voice_diagnostics_export()`（无参数；与 `voice_builtin_status` 同权限：`default` capability 授权，命令开头 `require_status_window` 固定为主窗口）。
  - 后端生成 JSON 后弹出系统“另存为”框，路径与内容都不来自网页；取消返回 `{saved:false}`，成功返回 `{saved:true, file_name, bytes, events}`（不回传完整路径），写入失败返回 `diagnostics_export_failed`。
  - 文件内容：`{format:"moss-voice-diagnostics", format_version:2, generated_at_ms, app{name, version, os, arch}, link_mode, running, mode, ports{ws, http}, models, jev, local{ready, helper_found, helper_running, models, jev_runtime, speech_env, onejev_env, laya_env, laya_setup, asr_model, tts_model, vad_model, kws, kws_model}, last_error, warnings, events, events_dropped, timings, latency_summary, debug_enabled, debug_traces, sessions, devices[{device_id, name, model, firmware_version, status, last_seen}], approvals{limit:50, items, error}, app_log_tail, included[], excluded[]}`（r115 起 `format_version` 升至 `2`，附带 `<runtime_root>/logs/app/` 尾部最多 `256 KiB` 逐行脱敏遮 IP 的运行日志 `app_log_tail`）。
- **前端异常上报与运行日志目录（r115，2026-12-14）**：
  - 桌面新增 `report_frontend_error({payload:{kind, name, message?, stack?, route?}})` 与 `open_app_log_dir()`，均在 `default` capability 授权且入口以 `require_window_lifecycle_access` 固定主窗口（兼容后端启动失败时的本地打包页）；
  - `report_frontend_error` 使用 `deny_unknown_fields`、后端二次截断与 `scrub_diagnostic_text` 脱敏、每分钟 30 条限流并写入 `logs/app/moss.log`；`open_app_log_dir` 在系统文件管理器中打开 `<runtime_root>/logs/app`，不创建不存在的目录也不回传绝对路径。
- **Colab T4 专属联动、Colab CLI 自动部署与笔记本导出（n80，2026-11-10）**：
  - `voice_builtin_status.local.colab` 返回 `{enabled, url, llm_model, tts_model, tts_voice, tts_speed, key_configured, active, cli:{installed, logged_in, account_hint, expires_in, auth_url, runner_state, runner_step, runner_error, ref_audio_configured, ref_audio_name}}`（密钥只存 `app_secrets` 的 `voice.colab.main`，永不回传；账号邮箱由 `mask_email` 脱敏）；
  - `voice_local_save` 接受可选 `colab: {enabled?, url?, llm_model?, tts_model?, tts_voice?, tts_speed?, api_key?, clear_key?}` 与 `colab_cli: {action: "refresh"|"install"|"login_start"|"login_complete"|"logout"|"start_session"|"stop_session"|"set_ref_audio"|"clear_ref_audio", code?, file_name?, wav_base64?}`（已登录 `colab` CLI 时开启 `colab.enabled=true` 且地址或密钥为空会自动在后台启动 `colab` CLI 分配云端 T4、同步本机 `<runtime_root>/colab-cli/moss_ref.wav` 550W 参考音频并回填隧道地址与密钥）；
  - `voice_builtin_models_test("colab", {target?: "all"|"llm"|"tts", ...})` 探测 Colab 隧道；`voice_colab_export_notebook()`（主窗口 `require_main_window`）由后端生成固定 `.ipynb` 并弹出系统保存框，返回 `{saved, file_name?, bytes?}`。
  - **包含**：版本与系统、链路与端口、模型服务类型 / 地址 / 模型名 / 音色与“是否填过密钥”、本地模型与 Jev 状态、全部保留的事件与覆盖计数、耗时（含会话号与设备编号）、对话记录开关（`chat_log_enabled`，默认 true）打开时的最近 20 轮脱敏对话记录（关闭时为空）、在线会话与已登记设备、最近 50 条审批（含结果说明与错误码）、最近一次启动失败与降级提示、最近运行日志（已脱敏）。
  - **不包含**：任何密钥 / 令牌 / 密码（只记录是否填过）、录音与合成音频、对话记录开关关闭时的对话文字、对话记忆 / 长期记忆 / 资料库 / 声纹、家居地址与令牌、固件文件、设备上报的原始状态快照。
  - **脱敏**：整个 JSON 的每个字符串再经 `moss_voice::redact::redact_line` 与 `scrub_diagnostic_text`；IPv4 一律换成 `<ip>`（四段数字的版本号也会被换掉），域名与设备编号保留，便于排障。

### 5.1 第三方 MCP（NV9，2026-10-10）

桌面新增 `voice_mcp_status`、`voice_mcp_save({input})`、`voice_mcp_delete({name,revision,confirmed})`、`voice_mcp_reconnect({name,confirmed})`。只授予主窗口且在命令入口再次核对实际回环来源与桌面会话，没有 HTTP 配置／执行接口。输入、返回、凭据引用与失败语义见 [第三方 MCP 契约](../../integration/moss-external-mcp.md)。

现有审批列表增加 `kind=external_tool`、`target.mode=external` 和 `external:{tool,arguments}`（仅有界脱敏预览）。批准仍只接受桌面身份，使用完整隐藏 request 和当前第三方连接／权限重算摘要；授权只消费一次，不能使用参数中的 `confirmed` 或 `approval_id` 绕过。外部审批与激光审批使用各自的执行分支，不会把外部参数变成设备命令。第三方结果不确定或结果存储失败不自动重试；连接恢复也不补发旧调用。

### 5.3 本机 AI 调试入口、测试时间窗与数字音频对照（VA / VC / n259–n263 / r141–r142，2026-12-26 更新）

- 自 2026-12-25（内置语音技术书 n259 / 融合技术书 r141，取代 n136 中“入口放语音侧”）起，监听与 `DebugApiGate` 上移至第 4 层宿主 `moss-voice-host::builtin::ai_test`（独立 Tokio 运行时 `moss-debug-api`，随桌面程序生命周期存在；语音服务未启动或处于官方小智模式时入口照常可用，语音启停不断开入口；`moss-host` 与 Android 不含该入口），独立绑定 `127.0.0.1`（默认端口 `18009`，被占用时自动分配并写入 `<runtime>/debug/voice-debug.json`，绝不挂在 `laser-api` 或 `0.0.0.0:8003` 上，且始终受自环 SSRF 保护）。
- 语音服务仅通过 `moss_voice_server::debug_api::voice_routes` 交出其专属路由供宿主动态挂载，语音未运行时这些路由返回 503 `voice_service_not_running` 并带 `next_step`。
- 仅在桌面主窗口开启 `builtin_local.debug_text_inject_enabled` 后监听（官方小智与内置模式均可开启）；
- 开启时在 `<runtime>/debug/voice-debug.token`（权限 `0600`）写入 32 字节随机令牌并在 `<runtime>/debug/voice-debug-quota.json`（权限 `0600`、绑定令牌 SHA-256 指纹）初始化 24 小时 **100 次**可能收费的模型请求配额（取回合成结果的下载不计）（重启恢复令牌不清零，缺失/损坏/指纹不符 fail-closed 判已用完，重新开启开关重置），关闭开关或开启满 24 小时自动作废删档并关闭全部测试时间窗。所有路由在提取请求体前由统一中间件校验：
- ① 对端为回环地址（否则 403 `loopback_only`）；
- ② `Host` 头必须精确匹配当前监听端口的回环主机（`127.0.0.1:<port>` / `localhost:<port>` / `[::1]:<port>`，缺失、重复或端口不符返回 403 `host_not_allowed`）；
- ③ 不携带 `Origin` 请求头（否则 403 `origin_not_allowed`）；
- ④ 开关开启且未过 24 小时有效期（关闭返回 403 `debug_disabled`，过期返回 401 `token_expired` 并自动清理文件、关闭开关与时间窗）；
- ⑤ `Authorization: Bearer <token>` 常量时间匹配（缺失或错误返回 401 `unauthorized`）；
- ⑥ 路由带并发上限与分路由请求体大小上限（常规 JSON 64 KiB、`inject-audio` 2.4 MB、`chain-test` 8 MiB）。
- 全入口同一时间只跑一项模型/整链/离线合成测试；未执行测试时的统一拒绝体为 `{error, message, next_step, retryable}`（403 `cost_not_accepted`、429 `quota_exhausted`、409 `test_busy`/`voice_turn_active`/`laser_job_active`/`slot_unbound`/`vram_conflict`、503 `voice_service_not_running`）。

| 路径 | 方法 | 请求体 / 参数 | 响应与错误 |
|---|---|---|---|
| `/debug/v1/manifest` | GET | 无 | 见下方「`/debug/v1/manifest`」详述 |
| `/debug/v1/ai/models` | GET | 查询参数 `slot`（8 槽之一） | 200 `{slot, models:[{provider_id, provider_name, model_id, protocol, may_bill, reserve}]}`，仅列账本中已启用供应商里可用于该槽位的模型，不含 URL、密钥或 `key_hint`；非法槽位返回 400 `invalid_slot` |
| `/debug/v1/ai/slots/{slot}/test` | POST | `{accept_cost: bool, provider_id?, model_id?}`（`provider_id` 与 `model_id` 须同给或同不给，显式指定须位于 `/debug/v1/ai/models?slot=` 同一候选列表内，否则 404 `model_not_found` 且 0 外发 0 预扣；拒绝未知字段） | 见下方「`/debug/v1/ai/slots/{slot}/test`」详述 |
| `/debug/v1/voice/chain-test` | POST | `{accept_cost: bool, audio_wav_base64?, prompt_text?, local_override?}`（拒绝未知字段，上限 8 MiB） | 见下方「`/debug/v1/voice/chain-test`」详述 |
| `/debug/v1/asr/transcribe` | POST | `{audio_wav_base64: string, accept_cost: bool, provider_id?, model_id?}`（拒绝未知字段，上限 8 MiB；`provider_id` 与 `model_id` 须同给或同省略，指定时须命中 `/debug/v1/ai/models?slot=voice_asr` 同一候选集，否则 404 `model_not_found`） | 见下方「`/debug/v1/asr/transcribe`」详述 |
| `/debug/v1/camera/capture` | POST | `{source?:"auto"\|"usb"\|"lan", include_image?:bool, describe?:bool, question?:string, accept_cost?:bool}`（拒绝未知字段） | 见下方「`/debug/v1/camera/capture`」详述 |
| `/debug/v1/speaker/check` | POST | `{}`（拒绝任意额外字段） | 见下方「`/debug/v1/speaker/check`」详述 |
| `/debug/v1/memory/check` | POST | `{extract?:bool, accept_cost?:bool}`（拒绝未知字段） | 见下方「`/debug/v1/memory/check`」详述 |
| `/debug/v1/devices` | GET | 无 | 见下方「`/debug/v1/devices`」详述 |
| `/debug/v1/devices/{device_id}/turns` | GET | 查询参数 `limit?`（默认 20，限 1..=50） | 语音未启动返 503；运行中返 200 `{device_id, turns:[TurnDetail...]}`，按轮次倒序返回该设备近期完整明细 |
| `/debug/v1/bench-window` | POST | `{device_id, action:"open"\|"close", max_minutes?, allow_offline?: bool}`（或布尔 `open`；`max_minutes` 默认 30、限 1..=60；`allow_offline: true` 允许离线时按指定 `device_id` 或通配 `"*"` 预置待激活窗口） | 见下方「`/debug/v1/bench-window`」详述 |
| `/debug/v1/devices/{device_id}/inject` | POST | `{text: string}` | 语音未启动返 503；强制以 `simulated = true` 注入到该在线会话并先下发 `stt` 字幕；成功 202 `{turn_id, device_id, session_id, turn, simulated:true}`；空文本或超长 400 `invalid_text`，离线 404 `device_offline`，已撤销 403 `device_revoked`，回声模式 409 `echo_mode`，正在对话/播放/拾音/数字注入中 409 `device_busy`（绝不打断进行中对话） |
| `/debug/v1/devices/{device_id}/inject-audio` | POST | `{pcm_base64, sample_rate?:16000\|24000, frame_ms?:20\|40\|60, lead_silence_ms?, tail_silence_ms?}` | 语音未启动返 503；仅在目标设备当前会话**已打开测试时间窗**时允许（未开窗 403 `bench_window_required`）；按设备帧节奏把 16-bit LE 单声道 PCM（最长 30 秒）注入该会话用于数字对照，触发轮次恒 `simulated=true`、`digital_audio=true`；成功 202 `{turn_id, device_id, session_id, turn, simulated:true}`；参数错 400、离线 404、已撤销 403、回声/忙 409 |
| `/debug/v1/turns/{turn_id}` | GET | 路径参数 `turn_id` | 见下方「`/debug/v1/turns/{turn_id}`」详述 |
| `/debug/v1/process-trace` | POST | `{enabled: bool, flush?: bool}` | 语音未启动返 503 `voice_service_not_running`；运行中返 200 `{enabled, previous_enabled, trace_dir_rel, using_custom_dir}`；未挂载 503 `process_trace_unavailable`，读写失败 500 `process_trace_failed` |
| `/debug/v1/tts/models` | GET | 无 | 语音未启动返 503；n147 只读返回 `{primary, fallback, models:[{id, label, kind, provider, installed, ready, reason?, voice, speed, speed_adjustable, is_primary, is_fallback, paid}]}`（`edge_tts` 标记 `paid:false`；不含任何 API 密钥、服务端 URL 或本机绝对路径）；未挂载 503 `tts_bench_unavailable` |
| `/debug/v1/tts/synthesize` | POST | `{model_id: string, text: string, format?:"wav"\|"pcm", speed?:0.5..=2.0, speaker?:i32, accept_cost?:bool}` | 见下方「`/debug/v1/tts/synthesize`」详述 |

- **`/debug/v1/manifest`（响应与错误）**：
  - 200 `{schema_version:1, app_version, expires_at, voice_service_running, busy:{test_running, voice_turn_active, laser_job_active:true\|false\|null}, quota:{unit:"upstream_requests", limit, reserved, remaining}, slots:[{slot, bound, provider_id, provider_name, model_id, protocol, may_bill:"yes"\|"no"\|"unknown", reserve, available, unavailable_reason, next_step}], tests:[{id, domain, method, path, risk, may_bill, reserve, available, unavailable_reason, next_step}], senses:{camera, speaker, memory}}`（不含密钥、URL、`key_hint`、姓名、声纹标识或记忆内容）
- **`/debug/v1/ai/slots/{slot}/test`（响应与错误）**：
  - 通过门禁、读取正文后二次核对令牌代次一致并真实发起探测后恒返回 200 `{ok, slot, provider_id, provider_name, model_id, protocol, elapsed_ms, stages:{headers_ms, first_reasoning_ms, tool_call_ms}\|null, http_status\|null, warning\|null, error:null\|{code, category, message}, quota}`（失败亦带 `elapsed_ms`；HTTP 协议传真实状态码，WebSocket 等无 HTTP 状态协议 `http_status` 为 `null`；身份字段为实际测试目标；`category` 为封闭 12 值 `unknown`/`authentication`/`authorization`/`invalid_request`/`rate_limit`/`quota`/`connectivity`/`timeout`/`server`/`application`/`content_filtered`/`setting`；错误文案脱敏截短并遮蔽含中文用户名与空格的本机路径）；
  - 未发探测返非 200 `{error, message, next_step, retryable}`；`draw_image` 与 `edge_tts` 预扣 0，其余外发前核验令牌代次与账本修订号并原子预扣（`draw_text`/`voice_llm`/`voice_vision` 预扣 2，其余 1）；客户端断开、关开关或重开即取消并释放锁
- **`/debug/v1/voice/chain-test`（响应与错误）**：
  - 免真机 5 步语音整链实测（不要求语音服务已运行、最多合成 3 句、总时限 180 秒、可取消［关开关/重开/过期/退出桌面亦立即广播取消］、禁用 reqwest 自动重试与豆包连接复用重发、不写 `voice-scheme-latencies.json`、重型本地合成显存冲突返 409 `vram_conflict` 且 0 预扣，桌面按钮原行为不变）。
  - 真实发起后恒返回 200 `{ok, failed_step, total_ms, prepare_ms\|null, first_audio_ms\|null, input_source:"recording"\|"synthesized", steps:[vad/asr/jev/llm/tts 五项 {key, status:"passed"\|"failed"\|"not_run", elapsed_ms\|null, first_token_ms\|null, provider_id\|null, provider_name\|null, model_id\|null, source:"cloud"\|"local"\|"colab"\|"local_gateway"\|null, fallback, category\|null}], recognized_chars\|null, reply_chars\|null, quota}`（接在回环地址上的本机网关步骤标 `source:"local_gateway"`，计费与预扣规则不变）；
  - 种子录音失败单独表达 `failed_step:"seed"` 且五步均为 `not_run`；不含音频、识别原文、回复原文、URL 或本机路径；外发前核验令牌代次、账本与设置快照并按实际走云端步骤原子预扣（全云端 10 次），且整链每次云端外发前复核账本修订号（中途改绑定返 409 `config_changed` 中止）
- **`/debug/v1/asr/transcribe`（响应与错误）**：
  - n261 云端 / 网关语音识别对比接口（不要求语音服务运行，本地识别仍由脚本直跑本地模型不经本接口；统一走 `VerifiedDebugBytes`/`DebugTestSession` 令牌代次入口）。
  - 音频纯本地解码并重采样至 16 kHz（0.1–30 秒，超长或非法返 400 `invalid_audio`）；热词与语言参数与真实对话同源（`build_cloud_voice_asr_client`）；关闭 HTTP 自动重试，流式协议（豆包 / Deepgram / AssemblyAI）单次发送且禁失败重发或备用；缺 `accept_cost:true` 返 403 `cost_not_accepted`（0 预扣 0 外发），未绑定返 409 `slot_unbound`；
  - 预扣前与外发前紧贴复核令牌代次、取消、账本修订号与完整目标（变化返 409 `config_changed` 且 0 外发）；单次预扣 1。
  - 真实外发后返 200 `{ok, text, elapsed_ms, provider_id, provider_name, model_id, protocol, source:"cloud"\|"local_gateway"\|"colab", http_status\|null, parity:{sample_rate:16000, input_sample_rate, resampled, language, hotwords_count, raw_transcript_without_postprocess:true, single_attempt_no_retry:true}, notes[], error:null\|{code, category, message}, quota}`（空文字如实返回 `text:""`、`ok:false`、`error.code:"empty_transcript"`；HTTP 协议传真实状态码、WS 正常识别返 `null`；错误文案脱敏截短）；
  - `manifest.tests` 同步列出 `voice.asr.cloud`（`reserve:1`）
- **`/debug/v1/camera/capture`（响应与错误）**：
  - n260 / r142 真实外置 USB / 局域网摄像头拍照与识图测试（统一走 `VerifiedDebugBytes`/`DebugTestSession` 令牌代次入口；绝不触发系统权限弹窗、绝不用内置或虚拟摄像头、绝不改设置、纯内存不落盘）。
  - 未就绪返非 200（`camera_permission_not_determined`/`camera_permission_denied`/`camera_builtin_forbidden`/`camera_device_not_found`/`camera_unavailable`/`camera_view_consent_required`/`cost_not_accepted`/`quota_exhausted`/`config_changed`）；
  - `include_image` 或 `describe` 须先由桌面主窗口点击「允许 AI 看下一张照片」（5 分钟有效、绑定令牌代次、先消费后拍照、失败不退、关开关/重开/退出作废）；`describe:true` 禁全部自动重发（本地识图预扣 0，云端/回环网关/Colab 须 `accept_cost:true` 并先预扣 1），在启动模型/建客户端后紧贴外发前复核令牌代次与当前识图目标（来源/地址/模型/密钥不一致返 409 `config_changed` 且不外发，许可与预扣不退）。
  - 抓拍后、送识图前、响应返回前复核摄像头授权代次、来源和设备，变化返 409 `config_changed`，仅查指标也作废。已消费许可与预扣不退。
  - 成功抓拍返 200 `{ok, source, device_name, width, height, bytes, capture_ms, quality:{ok, status:"ok"\|"too_dark"\|"uniform_or_blank"\|"image_too_small"\|"invalid_jpeg", mean_luma, luma_stddev, dark_pixel_ratio, sharpness_laplacian_var, reason, warning, thresholds}, image:null\|{mime, base64}, vision:null\|{attempted, ok, source_kind, model_id, elapsed_ms, description, error}, consent_consumed, quota}`（默认 `image:null`；平均亮度低且 `luma_stddev < 12` 或暗像素占比 `>= 98%` 即判全黑，纯色亦 `ok:false`）
- **`/debug/v1/speaker/check`（响应与错误）**：
  - n260 / r142 声纹只读校验（不写库、不改标定、不泄姓名/标识/向量/录音，恒带 `authorizes_actions:false`）。
  - 模型未装、人数 <2、或无有效标定且内存测试音不足返 409（写明还差几人或第 k 人还差几段）。
  - 内存具备全员 ≥3 段测试音时实时重算返 200 `{ok, is_live_measurement:true, measurement_mode:"live_recomputed", test_clips_persisted:false, authorizes_actions:false, people_count, people:[{label:"第 1 人", ...}], report, reason, note, elapsed_ms, quota}`；
  - 因 MOSS 不持久化测试音向量而仅存有效上次标定时如实返 200 `{ok:false, is_live_measurement:false, measurement_mode:"saved_calibration_only", saved_calibration_valid:true, test_clips_persisted:false, authorizes_actions:false, calibration_state:"valid", calibrated_at, people_count, people, saved_report, note, next_step, elapsed_ms, quota}`（统一命令据此判 `not_tested` 退出 3，不算本次实测通过）
- **`/debug/v1/memory/check`（响应与错误）**：
  - n260 / r142 长期记忆隔离与提取验证（统一走 `VerifiedDebugBytes`/`DebugTestSession` 令牌代次入口）：在系统临时目录新建独占库跑真实迁移/写入专属与保留对照记忆/`ContextRetriever` 搜索召回（仅认 `memory_hits` 绝不靠自动附带偏好偷渡，返回空报“未命中或检索超时”）/双边正向对照 + 换设备与换人隔离/删除遗忘与设备 B 完好性检查（隔离与删后同时经会报错的 `ContextService::search` 与 `retrieve_candidates` 自动附带路径，且均先见自己再判隔离/遗忘），全出口先释放所有持库对象并等待后台检索释放句柄、再限时重试删库（仅删净才解除 `Drop`，删失败则 `ok:false` 且 `temp_db_cleaned:false` 并如实写 `cleanup_note`）；
  - 正式库以 `SQLITE_OPEN_READ_ONLY` + `query_only=ON` 只读报条数与查询耗时（绝不输出内容或改库）；可选 `extract:true` 在 Colab 密钥读失败时直报 500 `colab_unavailable`（不回退账本）、外发前紧贴发送重新解析比对完整目标（来源/地址/模型/密钥，覆盖账本与 Colab 变更，不一致返 409 `config_changed`），经禁重试大模型用带【测试输入】标注的固定测试对话真实提取入临时库验证（须 `accept_cost:true` 并先预扣 1，提取不出 `ok:false`）。
  - 返 200 `{ok, total_ms, temp_db_cleaned, cleanup_note, formal_store:{checked, readonly:true, db_exists, retrieval_enabled, extraction_enabled, active_memories_count, total_rows_count, query_ms}, steps:[{key, ok, elapsed_ms, ...}], extract:null\|{attempted, ok, test_input_marked:true, provider_name, model_id, llm_ms, extracted_count, recalled, isolated, error}, quota}`
- **`/debug/v1/devices`（响应与错误）**：
  - 语音未启动返 503 `voice_service_not_running`；
  - 运行中返 200 `{mode, active_laser_job, wake_word, bench_windows:[{device_id, session_id, active, opened_at, expires_at, max_minutes}], bench_window_last_closed:{[device_id]:{device_id, session_id, reason, closed_at}}, devices:[{device_id, session_id, state, audio_channel_open, wake_word, level, recent_peak_level, latest_turn, latest_turn_id, bench_window, bench_window_last_closed, transport, connected_at, device_mcp_enabled, device_tools_ready, device_tools_count, screen_monochrome}]}`（`opened_at`/`expires_at`/`closed_at` 为 Unix 秒时间戳；
  - 顶层与单台设备只读 `wake_word` 取自 MOSS 当前唤醒词偏好或默认“你好小智”，`audio_channel_open` 反映当前会话语音音频通道是否打开，`bench_window_last_closed` 只读记录每台设备最近一次测试时间窗关闭原因 `user_stopped` / `script_closed` / `device_disconnected` / `device_revoked` / `device_removed` / `expired` / `debug_disabled` / `token_expired`）
- **`/debug/v1/bench-window`（响应与错误）**：
  - 语音未启动返 503；打开、预置或关闭该设备的整体测试时间窗：在线开启返回 200 `{device_id, action:"open", bench_window:{device_id, session_id, active, opened_at, expires_at, max_minutes}}`；
  - 离线且 `allow_offline: true` 时返回 200 `{device_id, action:"open", pending:true, pending_window:{device_id, expires_at, max_minutes}, bench_window:null}`（指定设备待激活 120 秒、`"*"` 一次性 60 秒，新会话连入发 `hello` 前自动激活锁定，已 `user_stopped` 的设备不激活）；
  - 离线且未带 `allow_offline` 返回 404 `device_offline`、最近一次关窗为 `user_stopped`（含两窗间隙桌面点击“立即结束测试”）返回 403 `bench_window_user_stopped`（须桌面重新开启联调开关授权后解除）、撤销 403 `device_revoked`、回声模式 409 `echo_mode`、非法时长 400 `invalid_max_minutes`；关闭同时取消待激活预置并返回 200 `{device_id, action:"close", closed, bench_window:null}`。
  - 时间窗严格绑定 `(device_id, session_id)`，窗内该设备全部真实音频轮次强制按 `simulated=true` 处理，到期/断连/重连/关开关/令牌过期自动关闭
- **`/debug/v1/turns/{turn_id}`（响应与错误）**：
  - 语音未启动返 503；
  - 运行中返 200 `{turn_id, device_id, session_id, turn, simulated, bench_window, simulated_label?, digital_audio, input_source, input_source_label, trace_audio_file?, status, outcome, route, injected_text, corrected_text, stages_ms:{...}, tools:[{name, arguments, result, ms, blocked, block_reason}], reply, spoken, playback:{frames, underruns, stall_ms}, tts_fallback_sentences, tts_fallback_model?, tts_fallback_reasons[], prompt_tokens?, cached_prompt_tokens?, stop_skipped_reason?, error?, started_at_ms, finished_at_ms?, speech_began_at_ms?, speech_end_at_ms?, first_audio_frame_at_ms?, voice_to_voice_ms, peak_uplink_level?, device_online, device_state, device_level}`；
  - 不存在 404 `turn_not_found`
- **`/debug/v1/tts/synthesize`（响应与错误）**：
  - 语音未启动返 503；
  - n147 / n150 / n259 只读离线合成接口（由宿主 `moss-debug-api` 运行时执行，不再阻塞语音服务线程）：经统一 `DebugTestSession` 核对令牌代次与激光/对话互斥，按指定模型（具体本地模型 id、`primary`［仅当前主合成为本地模型时允许，主合成为付费云端或 Colab 时返 403 `cloud_tts_requires_explicit_model`］、`fallback` 或显式 `cloud`）在独立单槽缓存进程中合成 `text`（最长 **500 字符**），返回 200 `{model_id, label, kind, voice, speed, sample_rate, channels:1, format, first_chunk_ms, total_ms, duration_ms, rate_changed, audio_base64}`；
  - 测付费云端模型时（非 `edge_tts`）要求 `accept_cost: true`（缺则 403 `cost_not_accepted`）并在外发前核对令牌代次后原子预扣 1 次调试配额；报错信息统一脱敏截短。
  - **不改用户设置、不影响在线会话、不向小智设备下发音频**，关闭调试开关仅清缓存不置服务停机标志（重开开关可继续加载重型合成），停止内置服务时彻底回收缓存进程。
  - 空文本/超长/非法语速或格式返回 400，模型未装或不存在 404，推理引擎缺失、显存冲突或正在卸载 409，空音频 502，超 **4 MiB** 返回 413 `audio_too_large`

**n262–n263 调试验收与隔离规则**

- `camera.capture --include-image` 要求 `consent_consumed:true` 和非空 `image/jpeg`，Base64 必须规范且能解码为尺寸和字节数相符的 JPEG，否则报 `contract_mismatch`。图片不归档。`run.json` 的 `argv` 只留白名单值，两种传参写法的路径都记为 `<path>`。
- `asr/transcribe` 的成功、失败和费用拒绝消息均使用脱敏供应商名。云端对比包括默认 `--models cloud`，逐条核对开跑时的 `provider_id` 和 `model_id`，不符即停，不混算。
- 模拟轮次默认禁止拍照。确认可下发才消费一次桌面许可，失败后可获新许可立即重测。仅模拟小智拍照在 `question` 前加 `__moss_camera_simulated__:<32 位十六进制随机票据>:`。设备原样回传到 `POST /mcp/vision/explain`，15 秒内限用一次。设备、会话、轮次、调试授权代次或问题不符，票据无效、过期、已用或工具已结束，均拒绝上传（403 `vision_simulated_consent_required`），不转真实照片、不消耗新许可。普通问题沿原路处理，与保留前缀撞名的真实问题仅在设备链路转义一次。
- 静音注入返回 `no_speech_detected` 时清除调试代次，真实对话不继承。真实轮中途开窗仍复查授权。

- 不提供任何直接调用工具、修改其他设置或下发设备命令的接口。
- 配套桌面 Tauri 命令沿用主窗口来源校验（`require_main_window`）：`voice_local_save({debug_text_inject_enabled})` 热启停上述入口（内置语音与官方小智模式均可开启，不断开在线小智，关闭时同步关闭全部测试时间窗并清理配额文件，重新开启时重置 100 次配额并清除此前 `user_stopped` 锁定）；
- `voice_device_request({deviceId, request:"inject_text", value:{text}})` 仅在调试开关开启且未过期时走同一模拟注入链路（关闭时返回 403 `debug_inject_disabled`）；`voice_device_request({deviceId, request:"close_bench_window"})` 供桌面“立即结束测试”按钮主动关闭该设备的测试时间窗（即使当前处于两个时间窗切换间隙无活跃窗口，仍写入 `user_stopped` 并阻止脚本重开）；
- `voice_debug_camera_view_grant()`（仅 `capabilities/voice-vision.json` 授权给主窗口，命令首行 `require_main_window`）供桌面「AI 中心 › AI 测试与验收」按钮「允许 AI 看下一张照片」签发一次性 5 分钟有效内存许可（调试开关关闭时 403 `debug_inject_disabled`）；
- `voice_builtin_status` 返回无密钥字段 `debug_inject{enabled, active, host, port, issued_at, expires_at, ttl_hours, token_file_rel, meta_file_rel, quota:{unit, limit, reserved, remaining}, camera_view_grant:{granted, granted_at, expires_at, ttl_secs}, bench_windows[]}` 与 `process_trace_enabled: bool`，在线会话对象附带 `bench_window`、`latest_turn`、`recent_peak_level`，`debug_traces[]` 每条附带 `date`、`simulated`、`bench_window`、`input_source`（`live_mic` / `e2e_playback` / `digital_inject` / `text_inject`）、`has_audio`、`trace_audio_file?`、`reference_text?`、
- `label_source?`（工具摘要附带 `blocked` / `block_reason`；`diagnostics_bundle()` 导出时自动剥离 `reference_text` / `label_source` / `has_audio` / `trace_audio_file`）。

### 5.4 过程记录录音试听、真值标注、问题标记与回归集命令（n140 / n149 / n151，2026-11-29）

无 HTTP 接口；仅通过敏感 Tauri 命令 `voice_asr_corpus_manage({input})` 提供，只授权给 `capabilities/voice-private-main.json` 的桌面主窗口，入口校验 `require_private_settings_window(&window)?`（不在 `default.json`）。独立 `asr-corpus` 存储与旧版面板动作已于 2026-11-28（n149）移除，现支持以下 7 个过程记录与回归集操作（其余返回 400 `asr_corpus_invalid`）：

- `"set_process_trace"`：`{enabled: bool}`（热启停完整过程记录并返回 `{process_trace_enabled, previous_enabled}`）；
- `"trace_audio"`：`{date, device_id?, session_id?, turn, at_ms?, trace_audio_file?}`（匹配 `<trace_root>/<date>/voice-files/` 下带时间戳序号前缀的真实过程记录 WAV，拒软链并限 16 MB 返回 `{date, turn, trace_audio_file, audio_data_url}`；未找到该轮过程记录录音时返回 404 `trace_audio_not_found`）；
- `"trace_label"`：`{date, device_id?, session_id?, turn, at_ms?, trace_audio_file?, raw_text?, corrected_text?, reference_text, input_source?, verified_correct?, tags?}`（校验非空 `reference_text` ≤ 500 字与合法标签 `["命令词","数字","材料名","有噪声"]` 后，按对应过程记录 WAV 文件前缀原子写入 `0600` `.label.json`，保留已有 `issue` 字段，拒软链与路径穿越，并向开启中的过程记录写入 `user_asr_label` 事件）；
- `"trace_mark_issue"`（n151）：
  - `{date, device_id?, session_id?, turn, at_ms?, trace_audio_file?, raw_text?, corrected_text?, reply?, spoken?, outcome?, tools?, input_source?, issue_type:"asr_wrong"|"reply_or_action_wrong"|"premature_interrupt"|"voice_wrong"|"no_reply"|"false_trigger"|"too_slow"|"cannot_interrupt"|"other", note?, expected_text?, expected_tool?, should_reply?:bool|null, max_latency_ms?:100..=120000|null}`（要求该轮存在已保存的原始录音，否则 404 `trace_audio_not_found`；
  - 扩写对应 `.label.json` 的 `issue` 字段并复用 `expected_text` 更新 `reference_text`，同时原子复制录音与期望至 `<runtime>/voice-bench/regression/<case-id>/{audio.wav,case.json}`［目录 `0700`、文件 `0600`，拒软链与路径穿越］，返回 `{ok, case_id, label, regression_case, regression}`）；
- `"trace_unmark_issue"`（n151）：`{date, device_id?, session_id?, turn, at_ms?, trace_audio_file?, case_id?, remove_regression?:bool}`（清除 `.label.json` 中的 `issue` 字段、保留 `reference_text`；`remove_regression` 默认 `false` 保留回归集用例，传入 `true` 时安全删除对应回归用例目录，返回 `{ok, case_id, removed_regression, regression}`）；
- `"regression_list"`（n151）：返回 `{ok, dir_rel:"voice-bench/regression", summary:{dir_rel, total_cases, passed_count, failed_count, untested_count, last_run_at_ms}, cases[]}`（无音频原文、无本机绝对路径）；
- `"regression_delete"`（n151）：`{case_id}` 删除单条回归用例，或 `{clear:true, confirmed:true}` 清空全部回归用例（缺 `confirmed:true` 返回 400 `confirmation_required`）。

### 5.4a 对话记录长期保存、搜索翻页、导出与保留时长（n213，2026-12-04）

文字对话记录默认永久保存（不再有 500 条上限），保留时长由用户在语音中心选“永久 / 1 年 / 90 天 / 30 天”，存运行目录 `settings.json` 顶层 `history_retention_days`（`0` = 永久；读不懂的值按永久）。列表、统计、删除走 §5.4 同一个主窗口敏感命令 `voice_asr_corpus_manage({input})` 与 `voice_local_save`；导出（2026-12-05 起）走专用主窗口命令 `voice_chat_log_export`（见下）：

- `"chat_log_list"`：
  - `{query?, device_ids?: string[], before?: {at_ms, id}, limit?: 1..=200（默认 30）, plain?: bool}`，返回 `{items[], has_more, next_cursor}`；`items` 倒序，`query`（≤ 200 字符，超长 400 `chat_log_invalid`）字面匹配原话、纠偏后、回复、已播、设备编号与工具调用，`device_ids` 以“或”并入（前端用设备名换成编号后传入）；
  - `next_cursor` 为本页最后一条的 `{at_ms, id}`，只在 `has_more` 为 `true` 时给出。
  - `plain: true` 用于导出，只返回已脱敏文字与工具调用（不含录音、标注与本机路径），每页不再读磁盘；否则每条与 `voice_builtin_status.debug_traces[]` 同形（含 `has_audio`、`issue` 等补全字段）。
- `"chat_log_stats"`：
  - 可选 `{retention_days, labels?: bool}`；返回 `{count, approx_bytes, oldest_at_ms, newest_at_ms, retention_days, trace:{enabled, bytes, days, low_disk, free_bytes}, would_delete, labels}`，界面据此显示“共 N 条 · 占 X MB · 最早 YYYY-MM-DD”。
  - 传 `retention_days` 时 `would_delete` 为 `{retention_days, count, approx_bytes, trace_days, trace_bytes}`，即改成这一档会立即删掉的对话记录与过程记录 / 录音（不删任何东西）；不传为 `null`。
  - 取值不在四档内返回 400 `chat_log_invalid`。
  - `labels`（2026-12-05）：传 `labels: true` 时为 `{labeled, issues}`，即**全部历史**里“同目录有对应录音且填了正确文字”的已标注真值轮数与带问题标记的轮数（遍历各日 `voice-files/*.label.json`，只读小文件、不碰录音；识别评测提示词用它，状态里的 `debug_traces[]` 只有最近 30 条，数不出总数），不传为 `null`，平时不遍历。
  - `approx_bytes` 用 SQLite `octet_length` 逐列求和（UTF-8 字节数，不再做 `CAST` 拷贝）；`trace.bytes` / `trace.days` 来自 `ProcessTrace::usage`，结果带代数缓存，有写入、清空、到期清理或换目录时递增代数（慢遍历结束后若代数已变则不覆盖新缓存，最长缓存 60 秒），所以空闲时重复读统计不再反复遍历磁盘。
  - 界面实时来新对话时统计最多每 30 秒读一次，用户自己的操作后立即读。
- `"chat_log_delete"`：`{id}` 删单条，返回 `{deleted: bool}`；界面先隐藏并显示“已删除 · 撤销”，约 5 秒后才调用本接口。
- `"chat_log_clear_process_trace"`：清空过程记录与录音（含激光操作记录；与对话文字记录互不影响），返回 `{ok: true}`。“清空对话记录”仍是 `voice_local_save({clear_debug_traces: true})`，**不**删过程记录，二次确认写明条数与这一点。
- 导出（2026-12-05，桌面命令 `voice_chat_log_export({input: {format: "json" | "markdown", query?, device_ids?}})`）：
  - 只给经 `require_private_settings_window` 确认的主窗口（`capabilities/voice-private-main.json` 授权 `allow-voice-chat-log-export`）。
  - 页面**不能传路径也不传内容**：后端先固定快照（以 `SELECT MAX(id)` 取当时最大编号为上界，不受墙钟回拨影响，之后追加的记录不混入，文件头条数与写入条数一致；导出期间若有记录被删除则返回 `chat_log_export_failed` 并删除临时文件），没有符合条件的记录时不弹框，返回 `{saved:false, count:0}`；否则弹系统“另存为”框（默认名 `moss-chat-log-YYYYMMDD-HHMMSS.json|md`，过滤项对应格式），用户取消返回 `{saved:false, cancelled:true, count}`；
  - 确定后每次读 200 条、边读边以 `create_new` 独占新建写同目录临时文件 `<名>.moss-part`（已存在文件或符号链接时拒绝，不跟随链接、不截断已有文件），写完才改名到目标，失败时删临时文件、不动原文件。
  - 保存名的扩展名必须是对应格式的文字类（`json`；`md` / `markdown`），没写扩展名补默认的（补完后若同名文件已存在则返回 400 `chat_log_export_failed` 拒绝静默覆盖），其他（如 `.exe`、`.bat`）返回 400 `chat_log_export_failed`。
  - 成功返回 `{saved:true, file_name, count, bytes}`，不回传完整路径。
  - 内容与浏览器模式前端的 `buildChatLogJson` / `buildChatLogMarkdown` 逐字节一致（前后端共用黄金样本 `tests/golden/chat_log_export/`，`cargo test -p moss-voice-host golden` 与 `frontend/tests/chatLogExportGolden.test.mjs` 同时断言）；JSON 无结尾换行，Markdown 以单个换行结尾。
  - 浏览器模式（没有 Tauri）仍由前端分页读 `plain: true` 后在页面里拼 Blob 下载；`save_export_file` 只留给小文件（上限 50 MB，前端超限先拒绝，不再展开成数字数组）。
- 改保留时长：
  - `voice_local_save({chat_log_retention_days, chat_log_retention_confirmed?})`（热生效）。
  - 改成更短的一档且会删掉东西时，缺 `chat_log_retention_confirmed: true` 返回 409 `history_delete_unconfirmed`（界面已先弹确认并可先导出）；确认后保存、立即删除到期的对话记录与过程记录日期目录。
  - 界面里只有录音与过程记录要删（`would_delete.count == 0`）时不提供“先导出”（导出文件里没有录音与过程记录，也没有对话文字可导出）；同时要删文字与录音时，确认文案写明导出只含对话文字。
  - 取值不在四档内返回 400 `voice_settings_invalid`。保留线按本机日历日：保留最近 N 天（含今天）。

- `voice_builtin_status` 同步变化：`debug_traces[]` 只带最近 30 条的实时切片（原来最多 200 条），完整历史一律经 `chat_log_list` 读取；新增 `chat_log_retention_days`（`0` = 永久）与 `process_trace_low_disk`。
- 过程记录开关 `process_trace_enabled` 未设置时按开启处理，显式关过的保持关；`settings.json` 存在但损坏或暂时读不了时，运行态及 `/api/system/info`、`voice_builtin_status`、`chat_log_stats` 显示的开关与保留时长一致沿用 `ProcessTrace` 上一次读到的值，从没读到过则按安全值处理（不记录、保留永久，2026-12-05），不会因为文件坏了就悄悄开始录音或显示成已开启。

`voice_builtin_status` 同步附带无音频、无绝对路径的 `regression{dir_rel, total_cases, passed_count, failed_count, untested_count, last_run_at_ms}`，且 `debug_traces[]` 每条附带可选 `issue` 对象；`diagnostics_bundle()` 严禁包含任何过程记录录音、真值标注、问题标记（自动剥离 `issue`）或回归集内容，并在 `excluded` 显式列出“识别测评录音语料与标注”与“本机回归集录音与问题标注”。

### 5.5 整体测试真人录音语料管理命令（VD2，2026-11-27）

无 HTTP 接口；仅通过敏感 Tauri 命令 `voice_bench_recordings_manage({input})` 提供，只授权给 `capabilities/voice-private-main.json` 的桌面主窗口，入口校验 `require_private_settings_window(&window)?`（不在 `default.json`）。`input.action` 取值：

- `"status"` / `"list"`：
  - 返回 `{recordings_dir_rel:"voice-bench/recordings", corpus_name, corpus_count, wake_word, wake_word_recorded, wake_word_online_matched, online_count, stale_recordings_count, corpus_items[], total_recordings, speaker_count, complete_speaker_count, complete_speakers[], speakers[], recordings[]}`（`corpus_items` 来自内置 `scripts/voice-bench/e2e-corpus.json`，其中 `purpose: "wake"` 的首条 `wake_word` 文本动态跟随 MOSS 当前生效唤醒词且不计入 13 句标准语料 `corpus_count` 与说话人完备计数；
  - `wake_word_online_matched` 表示 `recordings/online/` 存在带完整 4 字段 `.json` 且规范化文字匹配当前唤醒词的样本；`recordings[]` 按规范化文字比对当前语料，不一致时附 `stale:true`、`stale_reason:"句子已更新，请重录"` 与 `expected_text`，且不计入 `speakers[].recorded_count` 与 `complete`［另记 `stale_count`］；不回传本机绝对路径）；
- `"save"`：`{speaker, corpus_id, text?, audio_wav_base64}`（校验说话人标签与语料编号无路径穿越，解码并线性重采样至 16 kHz 单声道 WAV，校验时长 0.5–15 秒、电平不过低、无削顶，不通过返回 400 `bench_recording_quality_failed`；原子写入 `<runtime>/voice-bench/recordings/<speaker>/<corpus-id>.{wav,json}`）；
- `"audio"`：`{speaker, corpus_id}`（返回 `{speaker, corpus_id, sample_rate:16000, duration_ms, audio_data_url}`）；
- `"delete"`：`{speaker, corpus_id}`（删除单条录音与元数据）；`"delete_speaker"`：`{speaker, confirmed: true}`；`"clear"`：`{confirmed: true}`（清空全部测试录音，缺少 `confirmed: true` 返回 400 `confirmation_required`）。

- `voice_builtin_status` 附带无录音、无绝对路径的摘要 `bench_recordings{recordings_dir_rel, corpus_count, wake_word, wake_word_recorded, wake_word_online_matched, online_count, stale_recordings_count, total_recordings, speaker_count, complete_speaker_count, speakers[]}`；
- `diagnostics_bundle()` 严禁包含任何测试录音或说话人元数据，并在 `excluded` 显式列出“本机整体测试真人录音与元数据”。

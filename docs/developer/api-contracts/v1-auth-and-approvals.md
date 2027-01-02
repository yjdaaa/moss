# `/v1` 审批鉴权、语音中心命令、声音克隆与本地模型契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§5` 编号）。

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
- 允许弹窗与设备详情在打开确认时保存该条记录的 `client_id`，允许时必传 `expectedClientId`（Rust 参数 `expected_client_id`）。数据库在同一条 UPDATE 核对身份，不匹配返回 409 `voice_device_identity_changed`，提示“这台设备的身份刚刚变了，请重新核对后再允许”并刷新设备列表。撤销和旧调用允许省略此参数。
- 设备状态增加布尔字段 `identity_conflict`。冲突设备调用 `voice_device_set_status` 允许时返回 409 `voice_device_identity_conflict`，撤销不清除标记。移除冲突记录后，设备从列表和弹窗消失，重新登记前无法允许。重连后必须手动允许，开启自动允许或重启都不例外。
- 内置语音服务（NV1）：`voice_builtin_status({lite?})`（`lite=true` 时省略数 MB 静态表情/画风 GIF 字典并启用 4 秒本地环境/IP 探测缓存供 2s 轮询复用，首屏与动作变更仍全量拉取，2026-11-12）、`voice_builtin_start()`、`voice_builtin_stop()`、`voice_device_set_status({deviceId, status, expectedClientId?})`（`allowed` / `revoked`）、`voice_device_rename({deviceId, name})`、`voice_device_remove({deviceId})`（n134：适用于 `allowed` / `pending` 及有冲突的 `revoked` 设备，断开在线会话、同事务过期未消费语音审批、清理待推送固件/资源包与 `builtin_device_prefs` 并删除 `voice_devices` 行，保留对话记录与长期记忆；无冲突的 `revoked` 设备返回 409 `voice_device_revoked`）、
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
- `voice_builtin_status` 返回 `mode`（`chat` / `echo`）、`link_mode`、`ota_url`、`ota_ip_url`、`ota_ip_urls`、`models`（只读摘要，不含密钥）、`last_error`；错误码另有 `builtin_start_failed`（409，端口被占用等）、`voice_device_revoked`（409，无冲突的已撤销设备不可移除）、`voice_device_not_found`（404）、`voice_device_invalid`（400）。
- 内置服务对设备开放的端口只提供小智协议：`GET/POST /xiaozhi/ota/`（及无尾斜杠 `/xiaozhi/ota`，OTA 端口，默认 8003；完整契约与同端口预览/下载路由见 [`voice-device-ota.md`](voice-device-ota.md)）与任意路径的 WebSocket（设备端口，默认 8000），见[内置语音技术书](../../integration/moss-native-voice-spec.md) §4。
- 失败统一为 `{code, message, status}`，常见 `code`：`voice_settings_invalid` / `voice_mode_invalid` / `model_input_invalid`（400）、`voice_mode_switch_failed`（已回滚）、`voice_desktop_only`（移动端）。返回内容中带令牌的地址均已脱敏，不含任何模型密钥。

- 配对语义（`AuthManager`）：配对码按来源 IP 限流，连续错误 5 次锁定 15 分钟，时钟回拨导致剩余超过 900 秒时将实际截止时间收紧为当前时间加 900 秒，锁定时返回 429 `配对请求过于频繁，请稍后重试` 并带 `Retry-After`；配对码无效、已使用或已过期统一返回 400 `配对码无效或已过期`，不通过文案区分原因。
- 默认未设固定码。固定码从设置起 90 天到期，跨 IP 从首次失败起计 1 小时，累计 20 次即暂停到本窗口结束，回拨不增加剩余时间（最多 3600 秒）。暂停且无有效临时码时返回 429 和 `Retry-After`（秒）。有有效临时码且 IP 未锁时，所有不匹配该临时码的输入均计错并返回 400，不附重试时间。签发临时码、成功配对均不清零，桌面重设或清除可重置。临时码独立计错 20 次即作废，重新签发即可，固定码暂停时仍可用。
- 令牌连续 90 天未使用失效，每次鉴权刷新内存中的最后使用时间，每个令牌至少间隔 24 小时持久化一次，重启按上次落盘时间计算。第 65 台淘汰最久未使用的一台。只在使用时判过期，加载与配对不按过期批量清理。旧固定码和旧令牌从首次加载时起算，迁移写入失败仍继续使用。
- **已知限制**：若升级首次加载旧凭据时电脑时钟落后 90 天或更久，校时后旧手机可能已达到闲置到期条件，需要重新配对。
- token 为 32 字节 CSPRNG 随机值的 Base64，服务端只保存其 SHA-256 哈希、`pairing_id` 与最后使用时间。
- 已配对 token 哈希（`lan_paired_tokens`）与固定配对码哈希（`lan_static_pin_hash`）在 `AuthManager` 锁内同步持久化于运行目录 `settings.json`（重启后仍保持配对，支持通过 `/api/settings` 全部撤销，新增配对、改码或撤销写盘失败会中止变更）。续期与上述操作共用写锁，在鉴权状态锁外只更新文件中仍存在的令牌。失败只记日志，至少 60 秒后再随请求重试。临时码与限流计数只存内存。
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

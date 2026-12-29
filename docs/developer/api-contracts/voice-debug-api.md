# 本机 AI 调试入口（`/debug/v1/*`）、测试时间窗与数字音频对照契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§5.3` 编号）。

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
  - n147 / n150 / n259 只读离线合成接口（由宿主 `moss-debug-api` 运行时执行，不再阻塞语音服务线程）：经统一 `DebugTestSession` 核对令牌代次与激光/对话互斥，按指定模型（具体本地模型 id、`primary`［仅当前主合成为本地模型时允许，主合成为付费云端或 Colab 时返 403 `cloud_tts_requires_explicit_model`］、`fallback`、显式 `cloud`，或在 `voice_tts` 绑定 Fish Audio 且未启用 Colab 时传入只读对照编号 `cloud:fish:s3-pro-free` / `cloud:fish:s3-pro:balanced` / `cloud:fish:s3-pro:low`［拒绝给 `s3-pro-free` 传 `low`］）在独立单槽缓存进程中合成 `text`（最长 **500 字符**），返回 200 `{model_id, label, kind, voice, speed, sample_rate, channels:1, format, first_chunk_ms, total_ms, duration_ms, rate_changed, audio_base64}`；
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

# 语音记录与诊断、第三方 MCP、过程记录标注与对话记录契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§5.0`、`§5.1`、`§5.4`、`§5.4a`、`§5.5` 编号）。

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

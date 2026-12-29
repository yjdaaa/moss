# 桌面 Tauri 命令、系统设置、过程记录与应用内更新契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `NV19`、`NV14`、桌面 `generate_handler!` 清单、`§3.15`、`§5.2` 编号）。

### NV19 长期记忆（Tauri 桌面命令，非 HTTP 路由）

桌面主窗口专用（n26 / n67 起独立安全窗口已取消）：权限在 `capabilities/voice-private-main.json`（`windows:["main"]` + 回环 `remote`），处理函数开头再用 `require_private_settings_window` 固定为本进程回环后端上的主窗口；局域网、其他本机端口、手机端均不可调用，移动端返回 `voice_desktop_only`。

- `voice_context_pick_folder()` → `null`（取消）或 `{directories, files}`。点击后由原生对话框选择文件夹，并在本机为**当前项目**建立资料索引；路径不经前端，也不出现在提示词里。没有当前项目时报 `context_no_project`。
- `voice_context_manage({input})`，`input.action` 取值：
  - `status` → `{retrieval, extraction, project:{id,name}|null, devices:[{id,name,model,firmware}], scopes:[{kind,id,total,active,candidates,chars}], legacy_summaries:[device_id]}`（只含已允许的设备）。
  - `set_options {retrieval?, extraction?, confirmed?}`：开启自动提取必须带 `confirmed:true`，否则 `context_confirm_required`；关闭不需要。`set_project {name}`（生成新项目编号并递增代次）、`clear_project`。
  - `list {scope:{kind,id}, category?, query?}` → `{rows}`（有 `query` 时为快速检索）；`deep_search {query}`（需要已配置的内置大模型，否则 `context_llm_missing`）；`create {scope, category, content, confirmed?, device_id?, expires_at?}`；`edit {id, revision, content, device_id?, expires_at?}`；
    - `verify {id, revision, to:"confirmed"|"invalidated"}`（故障经验确认时写入“用户确认已解决”）；`delete {id, revision}`；`clear {scope, confirmed:true}`；`import_legacy {device_id}`；`export {scope}` → `{memories}`。
  - `extractions {scope}` → `{runs:[{id, started_at, finished_at, reverted_at, added, skipped:[{op,reason}]}]}`；`revert {run_id}` → `{removed, kept}`。
  - `knowledge_list` → `{roots:[{id,label,revision,indexed_at,directories,files}]}`；`knowledge_reindex {id}`；`knowledge_remove {id, revision}`。
  - `experience_record {device_id, symptom, checks[], conclusion, confirmed?}` → `{row, similar:[id]}`（设备必须登记了机型和固件）；`experience_recall {device_id, symptom}` → `{text}`。
  - `resume_get` → `null` 或 `{id, revision, updated_at, note:{decisions,todos,evidence,unverified}, text}`；`resume_save {note, expected?:{id,revision}}`（已有摘要时必须带 `expected`）。
- 每条记录 `row`：`{id, scope, category, content, verification, source_kind, source_ref, device_model, firmware, revision, created_at, updated_at, expires_at, state}`，`state` 为 `active / expired / invalidated / deleted`。
- 错误为 `{code, message}`：NV19-01 的 `context_*`，以及 `context_conflict`（409）、`context_not_found`（404）、`context_scope_stale`（409，设备授权或当前项目已变化）、`context_confirm_required`、`context_no_project`、`context_llm_missing`、`context_invalid` 和 `knowledge_*`。

### NV14 本地音乐（桌面 Tauri 命令，非公共 HTTP）

`voice.builtin_music` 为默认关闭的配置 `{enabled:false,directory:""}`；现有用户升级后不会自动扫描任何目录。所有命令仅由桌面主窗口的 `capabilities/voice-music.json` 授权（remote 回环，命令内固定本进程后端地址）；普通远程 Web 和 Android 没有真实实现。

- `voice_music_status()` → `{settings:{enabled,directory},running,requires_chat:true}`，纯读配置不扫描。
- `voice_music_pick_directory()` → `{directory:string}`，用户取消为 `null`；用户明确点击后弹出原生文件夹对话框，此时不保存也不扫描。
- `voice_music_save({input:{settings:{enabled:boolean,directory:string}}})` → 设置及 `restarted`、`track_count`；只有 enabled=true 且提供本机目录时建立只读索引；启用状态修改会重启当前内置语音服务、结束旧会话。

- 模型工具 `play_music({query?:string,random?:boolean})` 只能按歌名或随机二选一选择索引中的曲目。
- 歌名限制为 1..200 字符；精确匹配优先，歧义返回最多5个候选，不自动播放。
- 受控会话收到 `PlayMusic{track_id,title}` 后从受信索引按句柄/size/mtime 重查文件，只在当前有效许可下把 Symphonia 解码的24kHz单声道 PCM 交给已有60ms Opus泵。
- 模型不能指定路径、目录、任意 URL、外部播放器或在同轮同时调用其他工具；歌曲不写入对话历史。
- 切歌、唤醒、abort、自然插话、设备撤销或断线均取消当前源与旧 generation。
- 假小智与合成 WAV 已通过软件测试；真实 MP3/FLAC/Ogg 文件及实体听音未验收。

### 其他桌面 Tauri 命令（非 HTTP 路由，2026-11-15 按 `generate_handler!` 补登）

以下命令已在 `apps/desktop/src-tauri/src/lib.rs` 注册，此前本文未列出；字段以处理函数为准。

- **NV15 家居（Home Assistant）**：
  - `voice_home_save({input:{expected_revision,expected_credential_revision,entity_ids,policy,confirmed}})` 是同一主窗口命令的独立策略操作。仅接受已保存的、不重复的设备 ID，整个批次一起校验。`policy` 为 `ask` 或 `allow`，任一目标首次直接执行需 `confirmed:true`，已确认设备的 `direct_confirmed` 由后端维护，门锁、报警器、窗帘拒绝。仅更新这些设备的策略，推进配置版本、过期旧家居审批，原有有效查询和控制授权随版本更新，未授权的保持关闭。返回最新状态。普通白名单保存不能新增直接执行权限。
  - `voice_home_status()`、`voice_home_save({input:{settings,expected_revision}})`（只接受这两个键，拒绝令牌与控制字段；版本冲突 409 `home_conflict`；保存成功后同 `send_fence` 下撤销旧只读/控制授权并把 SQLite 未结 `home_control` 审批置为 `expired`）、`voice_home_token_save({input:{action:"set"|"clear",expected_revision,value?}})`、`voice_home_voice_consent({input:{enabled,policy_revision,credential_revision}})`（语音只读授权）、`voice_home_control_consent({input:{enabled,policy_revision,credential_revision,confirmed}})`（语音控制授权；关闭时同事务删控制授权并把 SQLite 未结 `home_control` 审批置为 `expired`，保留只读授权）、`voice_home_discover()`（只读白名单设备状态）、
  - `voice_home_discover({input:{scope:"entities"}})`（2026-12-04 n213 ⑤：只读设备清单，供界面勾选。输入只接受 `{scope:"entities"}` 这一个键，其余 400 `home_invalid`；后端用本机已保存的地址与令牌只发一次 GET `/api/states`〔10 秒超时、响应 ≤ 8 MiB、HTTPS、私网固定解析、不跟随重定向，与白名单只读查询同一出口〕，返回 `{entities:[{entity_id,name,domain}],policy_revision,credential_revision}`，只含白名单允许的七类设备，不含状态与属性，令牌不入返回值与日志；每次请求前后复核配置与令牌版本，变过返回 409 `home_conflict` 并丢弃结果；不写任何设置、不发服务 POST）、`voice_home_approvals()`、`voice_home_approval_approve({input:{approval_id,digest,confirmed}})`、`voice_home_approval_cancel({input:{approval_id,digest,confirmed:true}})`、`voice_home_backup_export()`、
  - `voice_home_backup_audit()`（原生文件框选单个历史文件，只返回 `{risk,inspected_bytes,safe_to_share:false}`，取消为 `null`）、`voice_home_backup_restore({input:{profile,expected_revision,expected_credential_revision,confirmed:true}})`。
  - 字段集合须完全匹配，否则 400（`home_invalid` / `home_token_invalid` / `home_approval_invalid` / `home_backup_invalid`）。
  - 全部经 `capabilities/voice-private-main.json` 授权并在开头调用 `require_private_settings_window`；移动端返回仅桌面。
  - 门禁与审批语义见 [安全入口](../safety.md) §4.4。
- **NV16 声纹**：
  - `voice_speaker_manage({input})`，`action` 取 `status` / `cancel` / `begin{device_id,session_id,name,confirmed}` / `delete{id,revision,confirmed}` / `save_memory{id,revision,summary}` / `personal_mode{enabled,confirmed}` / `begin_test{device_id,session_id,id,confirmed}` / `calibrate{confirmed}` / `reset_calibration{confirmed}`，字段集合须完全匹配；
  - 返回的在线会话列表 `sessions` 每项为 `{device_id, name, session_id}`（`name` 为已登记设备备注名，未备注为空串）；授权同上。
  - 标定规则见 [安全入口](../safety.md) §4.4 与 [声纹登记](../../integration/speaker-enrollment.md)。
- **严格模式开关**：
  - `voice_strict_set({enabled,confirmed})`（`default` capability，开头 `require_main_window`）。
  - 未确认 `strict_confirm_required`；后端未启动 `voice_unavailable`；已开启 `MOSS_GATEWAY_ENABLED` 时拒绝关闭并返回 `strict_required_by_gateway`；`.env` 语法或布尔值有误时保守拒绝关闭并返回 `strict_env_invalid`（文案写明 `.env 文件格式有误`）；写 `.env` 失败 `strict_write_failed`。
  - 成功返回 `{enabled, applied, needs_restart, bridge_restarted, env_file, bridge_error?}`，并重启小智 MCP 桥。
- **导出文件**（`default` capability，开头 `require_trusted_app_window`）：
  - `get_export_settings()` / `pick_export_dir()` / `reset_export_dir()` / `set_export_ask_each_time({enabled})` 返回 `{dir, default_dir, effective_dir, ask_each_time, available, supported}`（`pick_export_dir` 取消为 `null`）；
  - `save_export_file({filename,bytes,fallbackDefault?})` 支持导出模型测试明细 CSV，返回实际保存路径，“每次询问”模式下取消为 `null`；`open_export_dir()`、`reveal_exported_file({path})` 在系统文件管理器中打开。
  - 界面行为见 [前端行为](../frontend-behavior.md)。
- **窗口与后端地址**：`get_backend_origin()` 返回本进程后端来源；`minimize_to_tray()` 把受信任窗口隐藏到托盘 / 菜单栏。
- **系统通知（r89，2026-12-05）**：
  - `desktop_notify({input:{category,count?}})`：仅做后台展示与点击唤醒主窗口（标题固定 `"MOSS"`，点击通知只恢复聚焦 `main` 主窗口并派发 `moss:notification-click` 事件 `{category}` 供前端导航，不执行任何批准、启停或设备命令）。
  - **调用方与默认状态**：无 HTTP 路由，仅由 `capabilities/desktop-notify.json`（`windows:["main"]` + 回环 `remote`）向主窗口授权这一条自有命令（不开放 `tauri-plugin-notification` 自带命令），函数首行强制 `require_trusted_app_window` 固定本进程回环后端（或 debug 热重载白名单）上的 `main` 主窗口（非主窗口来源返回字符串错误 `"桌面通知只能在 MOSS 主窗口操作"`）；桌面端命令默认启用（前端偏好开关 `moss_desktop_notify` 默认开启，未授权时首次后台触发按需请求系统通知权限），移动端固定返回 `{shown:false, reason:"unsupported"}`。
  - **参数、返回、错误与限制**：入参严格 `deny_unknown_fields`，拒绝传入标题、正文或未知键，因此绝不夹带对话原文、密钥、路径或审批细节；`category` 为封闭 12 值枚举（`"approvals"`、`"job-abnormal"`、`"job-done"`、`"voice-stopped"`、`"voice-start-failed"`、`"prep-done"`、`"prep-failed"`、`"device-access"`、`"low-disk"`、`"push-done"`、`"push-failed"`、`"voice-camera"`），可选 `count`（`u32`）仅用于 `"approvals"` 与 `"device-access"` 两类固定中文模板并钳制在 `1..=99`（缺省为 `1`，生成正文最长 ≤ 24 字）；成功展示返回 `{shown:true}`，窗口当前在前台（同时满足聚焦、可见且未最小化）、系统权限未授予、底层展示失败或移动端不报错，分别返回 `{shown:false, reason:"focused"|"denied"|"failed"|"unsupported"}`；未知 `category`、多余字段或非法类型直接反序列化失败；Rust 命令侧无额外超时或频率限流（门禁详见 [安全入口](../safety.md) §4.10）。

### 3.15 `/api/settings` 与 `/api/system/check-update`

- `{web_port, mcp_endpoint, jev_enabled, lan_access, auto_check_update, check_prerelease, process_trace_enabled, laser_dry_run_enabled, dry_run_max_feed_mm_min, machine_profile_patch, machine_profiles_migrate, laser_framing_shape, laser_framing_shape_migrate}`（r78，2026-11-28：新增按连接目标 `target_key`（格式对齐前端 `connectionTargetKey`：`serial:<port>:<baud>` 或 `network:<host>:<port>`）保存的后端机器档案 `settings.json::laser_machine_profiles`（最多保留 16 个目标，超出按 `updated_at` 淘汰最旧项）与全局走边框形状 `settings.json::laser_framing_shape`（`"box"` / `"hull"`），同走操作者设置门禁 `require_operator_settings_access`——只允许经来源校验的主窗口写入，局域网只读 / 语音 / MCP 桥 / 无桌面会话回环一律 403；
- `machine_profile_patch` 接受 `{target_key, manual_travel?: null|{x_travel_mm?, y_travel_mm?, z_travel_mm?}, manual_motion?: null|{acceleration_mm_s2?, x_accel_mm_s2?, y_accel_mm_s2?, x_max_rate_mm_per_min?, y_max_rate_mm_per_min?, junction_deviation_mm?}, scan_offset_mm?: null|float(-2..=2), scan_offset_table?: null|[[speed, offset], ...], clear?: bool}`，单字段传 `null` 清除该项，空目标自动裁剪；
- `machine_profiles_migrate` 与 `laser_framing_shape_migrate` 供首次升级时把旧浏览器 `localStorage` 一次性迁入后端，**后端已有或曾清空的目标档案一律跳过**（不回填缺失子字段、不复活已清空目标，r81）；旧设置文件缺失或损坏时按空处理；成功响应同时回传最新 `machine_profiles` 与 `laser_framing_shape`；`process_trace_enabled` 须为布尔，保存后记录器立即重读开关，n105；
- `laser_dry_run_enabled` 须为布尔、仅存内存且开启后 60 分钟自动关闭、重启默认关闭（桌面端入口在「AI 中心 › AI 测试与验收 › 激光雕刻机测试」；从关到开 `true` 须本进程工作台最近一次 `/api/connection/check` 握手连通，未连接返回 409 `laser_not_connected`，空跑已在生效时允许带新限速更新而不被 409 拦截，关闭 `false` 始终放行，r79 / r81），`dry_run_max_feed_mm_min` 须为 `300..=5000` 整数并持久化至 `settings.json`，携带 `X-Moss-Bench` 头的测试脚本修改任一空跑字段一律返回 403 `bench_cannot_toggle_dry_run`，所有字段校验与空跑状态更新（含写盘失败回滚）均先于磁盘提交完成（r81），响应同步回传 `{laser_dry_run_enabled, laser_bench_run_lease, dry_run_max_feed_mm_min, laser_dry_run_effective_max_feed_mm_min, laser_dry_run_remaining_seconds, laser_dry_run_expires_at}`，LB2 / r75）。
- **请求头 `X-Moss-Bench`**（LB4 / r140，2026-11-28 / 2026-12-25）：可选取值单个 `readonly` 或 `dryrun`（由 `routes.rs` 与 `server.rs` 共用 `parse_bench_header` 解析），**写入 `ProcessTrace` 来源标签并只收紧运动/出光/发送门禁，绝不授予任何权限**（详见 §3.11c：`dryrun` 未开启空跑或建连后未锁存返回 409 `dry_run_required`，`readonly` 遇运动/发送返回 409 `bench_readonly_blocked`，严格模式拒建审批返 409 `bench_approval_not_supported`，非法/重复头遇运动/发送返 400 `bench_tag_invalid`，均设备零写入）；
- 对应激光时间线记录在 `timeline.jsonl` 写入 `source: "ai_laser_bench_readonly"` / `"ai_laser_bench_dryrun"`，在 `timeline.txt` 标注「AI 激光测试 · 只读核对」/「AI 激光测试 · 空跑」；空跑开关开启期间，所有激光记录（含用户手动操作）均额外写入 `dry_run: true` 并在 `timeline.txt` 标注「空跑模式」。
- **`POST /api/process-trace {action:"status"|"clear"}`**（n105，2026-11-22）：与 `/api/settings` 同一权限检查（语音、MCP 桥、审批、网关、局域网一律 403，桌面会话启用时要求 `X-Moss-Desktop-Session`），返回 `{enabled, dir, custom_dir, available, error, bytes, days, retention_days:30}`（n110 起不按大小限制，去掉 `max_bytes`）（`dir` 为本机绝对路径，只在这里给出）；
- `custom_dir` 为用户自选的最终记录目录（默认时为 `null`），`available` / `error` 报告当前目录能否写入及原因。
- `clear` 只清理当前目录内 MOSS 的日期记录，保留根目录、无关文件与链接，其他 `action` 返回 400。
- **自定义保存位置（2026-11-23，r62）**：默认仍为 `<运行目录>/logs/process-trace`；只允许受信桌面主窗口通过 `pick_process_trace_dir` / `reset_process_trace_dir` 修改 `settings.json` 顶层 `process_trace_dir`，`/api/settings` 带该字段一律拒绝，公开 `/api/system/info` 不返回路径。
- 原生选择框选定现有文件夹后使用其 `moss-process-trace` 子目录（已同名不重复嵌套），该键保存最终目录；已有非空且未标记归属的同名目录拒绝接管。取消选择不改设置。
- `open_process_trace_dir` 只打开当前目录，不接受任意路径；目录尚未生成时明确提示。
- 设置保存成功后新记录立即使用新位置；已经开始的一组记录与附件固定在原位置写完，同一次 HTTP 调用的开始和结束保持同目录。旧记录不迁移、不继续参与当前目录的自动清理。
- 自定义根缺失或不可写时暂停记录，不重建挂载父路径、不静默回退；恢复可写后继续，缺失期间的内容不补写。目录命令在移动端不支持。
- 记录格式（n106 起为统一时间线，n110 起按真实先后、不限大小）：`<运行目录>/logs/process-trace/<本地日期>/timeline.jsonl` 一行一条 `{seq, run, at, at_ms, domain:"voice"|"laser"|"diag", flow, kind, step, dropped_before?, ...}`（取时刻与入队在同一把锁里完成，后台单写线程按入队先后编 `seq`，所以文件里的先后、`seq` 与 `at` 三者一致；`run` 为 MOSS 启动时刻；`flow` 为所属流程如 `语音·2233·第3轮` / `语音·2233·后台` / `激光·wf-12` / `诊断·过程记录`；`step` 为一句中文说明这一步在干什么，JSON 其余字段保留原始细节、不截断；只有写线程起不来时没能入队的条数会以 `dropped_before: N` 写在下一条成功的记录上），同目录 `timeline.txt` 一行一步可直接阅读（`HH:MM:SS.mmm #000153 [流程] 说明`）；
- 附件在同日 `{voice,laser}-files/`，记录里的文件字段是相对该条记录所属保存根目录的路径，附件真没写成时补一步 `attachment_failed`。
- 语音 `kind`（n110 补齐）：`service_start`（端口、对话模型与各类本地模型选了什么、装没装、加载上没有）/ `service_stop`、`helper_start` / `helper_exit` / `helper_stderr`（本地模型程序的启动、退出与标准错误输出，去疑似密钥、不截断）、`listen_start` / `listen_stop`、`vad_engine`（判停实际方式与改用能量判停的原因）、`speech_began` / `speech_end`、`vad_skipped`、`kws_hit`、`interim`（边说边识别的中间文字）、`follow_probe`、`user_audio`（WAV，上行采样率）、`asr`（原文、同音纠正后、命令词改判后分开记）/ `asr_ignored`、`hold_decision`、
- `user_continued`（n112 判停复盘：上一句判停后用户又出声时记下当时阶段 `thinking` / `speaking`、是否与前半句合并 `merged`、已执行工具来不及合并 `too_late`、原话 `text`、句尾规则与最终等待 `text_wait_ms` / `total_wait_ms`、是否已放行 `released` / `since_release_ms`、距开播 `since_playback_ms`、开头长度 `head_ms` / 其中人声 `voiced_head_ms`、估算停顿 `pause_estimate_ms`，与该轮 `hold_decision` 同一 `turn`）、`jev_hold_check` / `jev_hold`、`fast_stop`（带触发来源）/ `say` / `report_input`、`jev`、
- `llm_request`（请求发出时：带 `system_sha256` / `tools_sha256`；同会话同日同目录未清空且首条静态 `system` 消息或 `tools` 未变时设 `system_same: true` / `tools_same: true` 并省略该首条 `system` 消息或 `tools`，其余动态 `system` 与对话消息照常原位记录；跨零点、换目录、清空过程记录或内容变化时重写全量）、`llm_round`（回复完整时：`round`、回复文字与工具调用、首字与纯大模型耗时）、`tool_call`（含快路径直接调用，完整参数与结果）、`tts_start` / `tts_ready` / `tts_failed`、`sentence_play`、`interrupt`、`turn_end`（`outcome` 含 `replaced`、`spoken`、`reply`、`tts_file` 下行采样率 WAV，不限时长）、`timing`（阶段名配中文）、`background_llm_start` / `background_llm`、`vision_start` / `vision`；
- 诊断 `kind:"event"`（会话内事件归到对应设备与轮次）。
- 激光 `kind`（r61）：`api_begin`（开始处理：发起方与请求）与 `api_call`（处理完：HTTP 状态、响应与耗时），两步用同一个 `call` 编号；急停、软复位等 `/api/safe-action`、`/api/jobs/acknowledge-stop` 与 `/api/workflow` 取消先执行、后补记两步（`received_at` 为收到时刻），执行前不读开关、不抢记录锁；打开记录开关的那次调用补记开始一步；开始那步记下了，结束那步即使开关刚被关掉也照写。
- GET 与 `status`/`recent`/`list` 等只读动作、缺省 `action` 的 `/api/workflow`、`/api/material-lab/{status,recent}`、`/api/registration/read-position`、`/api/process-trace`、`/v1/auth/*` 不记（旧 `/api/jev/reveal` 已于 2026-12-20 下线）；
- `/api/draw/state`（画板自动同步）、`/api/draw/local-op`（画板本地微调，请求与结果都是图片）、`/api/draw/ai-generate`（AI 生图，不记提示词全文与图片）与 `/api/draw/ai-edit`（AI 改图，不记指令全文与图片）只记大小。
- `/api/draw/ai-parse-instruction` 只记指令字符数和解析出的动作类型。
- 脱敏只换凭据本身：字段名按词判断（`_`/`-`/驼峰/缩写切词，含 key、token、secret、password、passcode、pin、authorization、auth、credential、cookie、sig、signature、jwt、otp 及复数）的非空值整个记为 `[已隐藏]`；文字里 `名字=值` / `名字: 值` / `"名字": "值"`（名字按同一规则）、`Bearer` / `Basic` 令牌、URL 的 `user:pass@`、`sk-...` 只换值本身；不截断。
- `image_data_url` / `scene_json` / `scene` / `content_base64` / `_artifacts` 等大块字段先脱敏再另存附件（data URL 解码成图片），超 256 KiB 的请求或响应体能解析成 JSON 的按字段脱敏后整份另存、否则原样另存（文字里有凭据片段时不存并写明原因）。
- `generate` / `generate_failed`（大块字段只留字节数，附件见同一调用的 `api_begin`）、`job_start` / `job_progress`（每过 1%，带状态报告）/ `job_end`、`feedback_jev`（类别与判断来源写中文）。
- 写入队列不设上限，入队不阻塞急停 `0x18` 或异步音频协程；内存里待写附件超过 1 GiB（硬盘太慢）时新附件不收并写一步说明，记录本身照收。
- 按目录名日期保留 30 天、不按大小删，启动时与记录中每 10 分钟或跨日时清理一次，清理不看开关。
- 桌面会话启用时要求 `X-Moss-Desktop-Session`（独立 `moss-host` 与 Android 维持回环可写，局域网始终 403 `lan_read_only`）。
- 先校验全部字段，再加锁原子读-改-写 `settings.json`（独立临时文件 + 改名，保留其他键，坏 JSON 拒绝覆盖）；没有运行目录或写入失败返回 500 `settings_write_failed`，不再显示“已保存”（2026-10-14）。
- `mcp_endpoint` 保留以兼容旧前端、独立 `moss-host` 与手机端；桌面端页面改在语音中心修改（技术书 §9.5.1），由语音中心直接写 `settings.json` 并立即重连。
- `POST /api/settings` 的 Jev 字段仅保留布尔值 `jev_enabled`。
- 移除 `jev_api_key`、`jev_api_key_target`、`jev_delete_api_key`、`jev_endpoint`，供应商和密钥通过账本管理。
- `POST /api/system/check-update`（仅回环；桌面会话开启时要求 `X-Moss-Desktop-Session`）接受可选 `{include_prerelease}`，读取固定 GitHub Releases API（禁用重定向、6 秒超时），返回 `{current_version, latest_version, has_update, prerelease, published_at, release_url, notes, checked_at}`。

- `POST /api/process-trace`（n105，仅桌面）请求 `{action: "status" | "clear"}`；`status` 成功响应 `{enabled, dir, custom_dir, available, error, bytes, days, retention_days, low_disk, free_bytes}`。
- 2026-12-04（n213）起新增：`retention_days` 为过程记录与录音的保留天数，`0` = 永久不扫（保留时长与对话记录共用一个设置 `history_retention_days`，取值只有 `0`/`365`/`90`/`30`）；`low_disk` 为本机剩余空间低于 5 GB 时的 `true`，此时只暂停保存录音等音频附件、文字时间线照常写并留一条提示，**绝不按大小自动删除**；`free_bytes` 为读到的剩余字节数（读不到为 `0` 且 `low_disk` 为 `false`）。

### 5.2 应用内更新命令（2026-11-07）

- 客户端新增 Tauri 命令 `app_update_status()` 与 `app_update_install({tag})`（无 HTTP 接口），入口校验受信任主窗口（桌面端 `window_is_trusted_main`，Android 端 `is_trusted_mobile_main`）。
- `app_update_status` 返回 `{supported, unsupported_reason, platform, phase, version, downloaded, total, error}`，其中 `platform` 为 `windows` / `macos` / `android` / `other`，`phase` 为 `idle` / `checking` / `downloading` / `installing` / `restarting`（桌面）/ `installer_launched`（Android）/ `error`。
- `app_update_install` 在 `ApiService::device_work_in_progress()` 为真时拒绝（下载完安装前二次复核），只从固定前缀 `https://github.com/yjdaaa/moss/releases/download/<tag>/latest.json` 拉取更新包并用内置公钥校验 minisign 签名与 `version:` 字段；桌面端按“完全退出”顺序急停并停服务后替换重启，Android 端把校验通过的 APK 暂存于应用私有缓存并经 `FileProvider` 拉起系统安装器确认升级。

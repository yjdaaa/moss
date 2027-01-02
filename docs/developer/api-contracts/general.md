# Web API 通用约定、GET 路由、怪异行为与黄金样本

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§1`、`§2`、`§2.1`–`§2.2`、`§4`、`§6` 编号）。

状态：2026-09-22 按 `crates/laser-api/src/lib.rs` 现状核对；2026-11-15 按 `routes.rs` / `server.rs` / `approval/desktop.rs` 路由与桌面 `generate_handler!` 命令清单补齐。路由表与字段以代码为准；黄金样本 `tests/golden/api/` 记录的是 Python 版响应，比对规则见 §6。
历史依据：原稿从 Python 版 `web_server.py` 提取（2026-09-14）。
用途：前端、MCP 工具转发（`laser_host::InProcessBackend` 直接调用同一进程内 `ApiService::dispatch_json` / `dispatch_json_with_watch`，与 HTTP 入口共用门禁与状态机）与测试共同遵守的 HTTP 契约。MCP 工具描述和小智提示词的自然语言调整不改变本文约定的字段、状态码和响应结构。

## 1. 通用约定

### Rust 发送状态增补（2026-09-19）

- 完整 workflow/材料矩阵开始发送前，完整 `$$` 响应、`$32=1`、有限正数的 `$30` 和 Idle（含 `Pn:` 无 `E`/`F`/`D`、无 SD 运行标记）必须通过；`$30` 不是 1000 时按 `$30/1000` 在发送流水线中换算 S 值，原文件与 SHA 门禁不变。
  握手失败返回 400 `device_not_ready`，功率/状态检查失败返回 400 `device_preflight_failed`；不写加工指令。
- 活跃 `send_result` 增加 `phase`：
  - `streaming` 或 `awaiting_completion`；兼容已有 `sending`/`running` 任务状态。
  - 2026-11-26（技术书 r68 / r97）起，若发送前实时读取发现固件未完整报告 X/Y 行程且软限位未开启或状态未知（I1），或在满足“回零已开启 + 轴行程已知 + 机械坐标区间方向确定 + 拿到起点 `MPos`”条件时按 `origin_mpos + motion_extents` 估算任务会撞到行程尽头（I2），或 `M4` 动态功率刀路（含 MOSS 生成的雕刻与切割层）进给速度高于当场握手读回的固件 `max_rate_mm_per_min`（两轴较小值），初态与终态 `send_result` 均附带非阻断警告数组 `warnings: string[]`（提示固件会限速、用时变长；无警告时不带该键）；
  - 仅当物理刀路中真正使用 `M3` 恒功率出光运动段且其分轴速度分量高于当场握手读回的固件轴 `max_rate_mm_per_min` 时，才在 `$X` 解锁前直接返回 HTTP 400 `detail.error_code="feed_exceeds_max_rate"`（附 `max_rate_mm_per_min`、`suggested_max_feed_rate` 及“请在原软件里把速度降到 N mm/min 以下重新导出”提示；固件未报告最高速度时不猜测拦截）。
- `lines_sent` 仅表示原文件收到 ACK 的行数。所有行收到 ACK 后保持 `running=true` 和设备占用，
  直到 `G4 P0` 同步 ACK 及后续 Idle 通过，才返回 `completed`（`phase=completed`）。
- 失败/取消沿用既有状态，失败文案可能表示执行结果未知；客户端不能把传输 100% 或失败当成物理停机。
  - r95 / r96 起刀路含 `M7`/`M8` 且首行刀路（或 `$SD/Run`）已真正写出后，运行态与终态 `send_result` 带 `air_assist_used: true`；
  - 仅当未正常完成且发生断线、`phase="result_unknown"` 或急停兜底写失败（两处共用 `needs_manual_air_off_warning` 判定，正常取消不误报）时，终态 `send_result` 与 `GET /api/jobs/stop-targets` 中 `state="unknown"` 的待确认记录才带 `air_assist_manual_off_required: true` 与中文 `manual_air_off_hint`，同时写入进程内的 `result.manual_air_off_alerts`（跨后续走边框/非气泵任务保留，直至操作者调用 `POST /api/jobs/acknowledge-stop` 确认清除）。

### 1.1 响应包装

| 情况 | 响应体 | HTTP 状态 |
|---|---|---|
| 成功 | `{"success": true, "result": <任意>}` | 200 |
| 失败 | `{"success": false, "result": "<错误文案>"}`，有细节时加 `"detail": <任意>` | 400 / 401 / 403 / 404 / 405 / 409 / 410 / 413 / 429 / 500 / 501 / 502 / 503 / 504（429 亦用于 `ai_probe_busy`、`camera_busy`） |

所有 JSON 响应带 `Cache-Control: no-store`。工具层返回的 `success/result/detail` 结构原样透传。

### 1.2 请求体

- 除 `POST /api/upload/raw` 强制接收 `Content-Type: application/octet-stream` 原始字节流外，其余写路由只接受 JSON 对象；`Content-Length` 为 0 视为空对象。
- 超限 → 400 `请求体过大`；解析失败 → 400 `JSON 解析失败: …`；顶层非对象 → 400 `JSON 顶层必须是对象`。
- 上限：`/api/upload` 与 `/api/upload/raw` 20 MiB；`/api/draw/preview`、`/api/draw/local-op` 与 `/api/draw/ai-edit` 20 MiB；`/api/draw/state` 8 MiB；`/api/draw/ai-cancel` 与 `/api/camera/mjpeg/*` 控制接口 4 KiB（部分轻量路由另有 1 / 16 KiB 上限）；其余 64 KiB。
- 未知路径 → 404 `未找到路径`。

### 1.3 字段转换规则

| 规则 | 行为 |
|---|---|
| bool | 原生 bool 原样；`None`/`""` 取默认；否则转小写去空格后属于 `1 true yes y on 确认 confirmed` 为 true，**其余任何值都是 false** |
| float | `None`/`""` 取默认；`float()` 失败 → 400 `<key> 必须是数字` |
| int | `None`/`""` 取默认；`int(float())`，`"3.7"` → 3；失败 → 400 `<key> 必须是整数` |
| 可选正数 | 空 → 未设置；负数 → 400 `<key> 不能小于 0`；0 → 未设置 |
| 必填文本 | `strip()` 后为空 → 400 `<key> 不能为空` |

Rust 实现复刻这些规则（`parse_bool` / `parse_float` / `parse_int`），包括 `"false"` 字符串被当作 false 只是因为它不在真值集合里。

### 1.4 `result.web` 链接补充

成功时给 `result` 追加 `web` 对象（由 `result.image_file` / `result.gcode_file` 或 `result.artifacts.*` 推导）：

| 字段 | 来源 |
|---|---|
| gcode_preview_url | G-code 渲染的 PNG 预览 |
| gcode_download_url | `/preview?path=<gcode>&download=1` |
| image_preview_url | 预览图 URL（`/preview?path=...`） |
| scene_download_url | 仅 `/api/draw/preview`（及画板对位）：`.excalidraw.json` 场景 |

没有 `gcode_download_name`、`task_json_url`、`workflow_json_url`、`calibration_session_url`。

非回环场景下这些 `/preview` URL 仍受 Bearer 保护。前端必须通过统一鉴权 `fetch` 取得图片或下载文件，再使用 Blob/Object URL 展示或触发下载；不得把受保护 URL 直接交给不能附加 `Authorization` 的 `<img src>`、普通下载链接或原生 `EventSource`。回环场景可继续直接使用 URL。

### 1.5 默认值来源

- 连接参数由 `laser_tools::resolve_connection_spec` 解析：请求字段优先，缺失时回退 `.env` 的 `GRBL_DEFAULT_PORT`、`GRBL_BAUDRATE`（115200）、`LASER_NETWORK_HOST`、`LASER_NETWORK_TELNET_PORT`（23）、`LASER_DEFAULT_CONNECTION_MODE`（network）。
- 请求中可用的连接键：`connection_mode` / `preferred_mode`、`port` / `serial_port`、`baudrate` / `baud`、`network_host` / `host`、`network_telnet_port` / `telnet_port`。文中写"设置默认"即指此。

### 1.6 浏览器来源（CORS）与来源校验

自 S1（技术书 §6.5 / D11）起，后端**不再返回** `Access-Control-Allow-Origin: *`。判定只看请求头 `Origin`，精确匹配 scheme + host + port：

| 允许的来源 | 说明 |
|---|---|
| `http://tauri.localhost`、`tauri://localhost` | Tauri 内嵌页（Windows / Android / macOS / Linux） |
| 与请求 `Host` 同源（`http://<Host>` 或 `https://<Host>`） | MOSS 自己提供的页面，含局域网浏览器访问 |
| `http://127.0.0.1:5173/5177/5178`、`http://localhost:5173/5177/5178` | 前端开发 / 预览端口；**仅 debug 构建下的回环请求**允许（release 构建拒绝，如需放行须显式配置 `MOSS_ALLOWED_ORIGINS`） |
| `MOSS_ALLOWED_ORIGINS` | 额外来源，逗号分隔，默认空；含 `*`、缺少 scheme 或带路径时宿主启动失败 |

| 请求 | 处理 |
|---|---|
| 不带 `Origin`（插件、MCP 桥接、curl、进程内调用、局域网配对客户端） | 行为不变；响应不带任何 `Access-Control-Allow-*` 头 |
| 带允许的 `Origin` | 正常路由；响应回显 `Access-Control-Allow-Origin: <origin>`、`Vary: Origin`、`Access-Control-Allow-Methods: GET, POST, PUT, DELETE, OPTIONS`、`Access-Control-Allow-Headers: Content-Type, Authorization, Accept, X-Moss-Desktop-Session, X-Upload-Filename`；`OPTIONS` 另带 `Access-Control-Max-Age: 86400` |
| 带不允许的 `Origin`，方法为 `GET` / `HEAD` | 正常路由但不带任何 CORS 头（跨站页面读不到响应） |
| 带不允许的 `Origin`，其他方法（含 `OPTIONS` 与 `text/plain` 简单请求） | 403 `{"success":false,"result":"请求来源不在允许范围内","detail":{"error_code":"origin_not_allowed"}}`，**不进入路由、不执行业务** |

- **回环连接的 Host 校验（防 DNS 重绑定）**：对端为回环地址且请求带 `Host` 时，`Host` 的主机名必须是 IPv4 / 方括号 IPv6 字面量、`localhost`（不区分大小写）或 `MOSS_ALLOWED_ORIGINS` 中出现的主机名，否则**任何方法**（含 `GET`）都返回 403 `{"success":false,"result":"请求的主机名不在允许范围内，请用 127.0.0.1 或 localhost 访问","detail":{"error_code":"host_not_allowed"}}`，不进入路由。
- 原因：攻击者把自己的域名解析到 127.0.0.1 后，浏览器认为页面与 MOSS 同源，`Origin` 校验和 CORS 都拦不住，但请求的 `Host` 仍是攻击者域名。
- 非回环连接不做此项（仍由 §5 的 Bearer 鉴权保护），不带 `Host` 的非浏览器请求不受影响。

执行顺序：Host 校验 → 来源校验 → §5 鉴权 → 路由。

- **并发连接名额与回环预留（2026-11-05）**：真实 TCP 入口同时最多 64 条连接。
- 鉴权要等读完请求才能做，所以名额在接入时按对端地址分配：非回环连接最多占 56 条，最后 8 条只留给回环连接（桌面界面、Tauri 内嵌页走 127.0.0.1）。
- 局域网慢连接或未鉴权连接占满后，本机界面的 `/api/safe-action` 急停等请求仍能接入；名额不足时在 200 ms 极短写超时内回 503 `{"success":false,"result":"并发连接过多，请稍后重试"}`，不读请求、不进路由、不拖住主 `accept` 循环。
- 实现：`try_admit_http_connection`（`MAX_CONCURRENT_HTTP`、`LOOPBACK_RESERVED_HTTP`）。

- **请求体长度头校验（2026-11-19）**：TCP 读取阶段与路由阶段共用 `parse_content_length` 校验；`Content-Length` 非纯数字、溢出或存在多个不同值时统一返回 400 `{"success":false,"result":"Content-Length 请求头无效或存在冲突","detail":{"error_code":"invalid_content_length"}}` 并关闭连接；
- 携带 `Transfer-Encoding` 时统一返回 501 `{"success":false,"result":"不支持 Transfer-Encoding 分块传输，请使用 Content-Length","detail":{"error_code":"transfer_encoding_unsupported"}}` 并关闭连接。

## 2. GET 路由

| 路径 | 参数 | 成功 `result` | 失败 |
|---|---|---|---|
| `/api/health` | 无 | `{"status":"ok"}` | 无 |
| `/api/system/info` | 无 | 见下方「`/api/system/info`」详述 | 无；非回环也免鉴权 |
| `/api/system/lan-info` | 无 | `{lan_access_saved, lan_access_active, web_host, port, addresses:[本机局域网 IPv4], restart_required, static_pin_set, static_pin_expires_at, static_pin_paused_until, paired_devices_count}，到期和暂停截止为 Unix 秒或 null，已过期时 static_pin_set 为 false`；`restart_required` 为保存值与当前监听不一致 | 非回环 403 `仅允许在电脑本机查看` |
| `/api/ui/runtime-config` | 无 | `{connection:{default_mode, preferred_modes:[默认, 另一], serial:{default_port:"", baudrate:115200}, network:{default_host:"", transport:"telnet", http_port:80, telnet_port:23, timeout:5.0}}, upload:{gcode_suffixes:[".gcode",".nc"]}}` | 无 |
| `/api/ui/serial-ports` | 无 | `{ports:[…], default_port, baudrate}`；只列系统真实识别到的串口 | 无 |
| `/api/ui/discover-controllers`（**POST**，body `{}`；用 POST 防止跨站页面用无 Origin 的 GET 触发扫描） | 无 | 见下方「`/api/ui/discover-controllers`（**POST**，body `{}`；用 POST 防止跨站页面用无 Origin 的 GET 触发扫描）」详述 |
| `/api/ui/material-options` | 无 | `{materials:[{name, thicknesses:[数字升序], surface?}]}` 按 name 排序；有表面通用条目的材料带 `surface:true`（表面条目不进厚度列表，只有表面条目的材料 `thicknesses` 为空） | 500 `读取材料选项失败` |
| `/api/ui/material-recommendation` | `material` 必填、`laser_mode` 必填、`thickness_mm`、`engraving_mode` 可选、`power_scale` 可选；r111 起另支持可选 `target`（或 §1.5 连接查询参数）与 `purpose=general\|photo`（`laser_mode=engrave` 时 `engraving_mode=photo` 等价） | 见下方「`/api/ui/material-recommendation`」详述 | 400 `material 和 laser_mode 不能为空` / `purpose 只能是 general 或 photo` / `读取材料推荐失败` |
| `/api/material-lab/export` | 无 | `{params_file, library:{version:1, power_scale, materials}}` | 500 |

- **`/api/system/info`（成功 `result`）**：
  - `{version, auto_check_update, check_prerelease, process_trace_enabled, process_trace_low_disk:bool|null, laser_dry_run_enabled, laser_bench_run_lease:true, dry_run_max_feed_mm_min, laser_dry_run_effective_max_feed_mm_min, laser_dry_run_remaining_seconds, laser_dry_run_expires_at, laser_dry_run_ttl_seconds, machine_profiles:{targets:{...}}, laser_framing_shape:"box"|"hull", laser_engrave_route:"vector"|"image", laser_text_origin:"center"|"lower_left", verified_connection_target_key:string|null, verified_connection_capabilities:{target_key, verified_at, air_assist, machine_limits}|null, laser_connected:bool, laser_connected_target_key:string|null, laser_disconnect_target_key:string|null, laser_disconnect_reason:string|null, laser_disconnect_at_ms:number|null, active_job_count:number|null, pending_approval_sig:string|null, ai_preview_sig:string|null, material_write_generation:number|null, can_edit_operator_settings, can_write_reference_data, can_acknowledge_stop, actual_port, preferred_port, is_fallback, web_host, mcp:{configured, connected, endpoint(token 脱敏，未配置为空串), client_info, last_request, last_request_time, messages_count, tools_count, protocol_version, recent_events[], endpoints[], core_tool, safety_gate, estop_channel}, voice:{mode, device_sessions, phase, level}}`。
  - `auto_check_update` 未在 `settings.json` 显式配置时默认为 `true`（2026-11-07），`check_prerelease` 默认为 `false`，`process_trace_enabled`（完整过程记录，n105；2026-12-04 n213 起未设置时默认 `true`，用户显式关过的保持关）这里只给开关不给目录与占用，`process_trace_low_disk`（r100 起由后端独立守护线程 `moss-bg-guardian` 每 60 秒刷新缓存，仅桌面主窗口且有运行目录时返回布尔值，否则为 `null`）；
  - `laser_dry_run_enabled`（真机空跑模式，LB2 / r75）默认关闭、重启不继承、开启后 60 分钟（`laser_dry_run_ttl_seconds=3600`）由 `moss-bg-guardian` 按到期时刻自动结算关闭并写入单次诊断提醒，`laser_bench_run_lease`（2026-12-26）恒为 `true`，表示本版本后端已对 `X-Moss-Bench: dryrun` 强制空跑门禁（供 L2 与 `scripts/ai-test.mjs` 拒连旧版后端防到期出光），`dry_run_max_feed_mm_min` 为用户设定物理速度上限（`300..=5000`，默认 `2000` mm/min），`laser_dry_run_effective_max_feed_mm_min` 为折算 200% 最大进给倍率后的实际下发 `F` 上限（`max_feed / 2`），`laser_dry_run_remaining_seconds` / `laser_dry_run_expires_at` 为剩余秒数与到期时间戳；
  - r78（2026-11-28）起新增后端统一保存的按连接目标分桶机器档案 `machine_profiles`（最多 16 个 `target_key`，含 `manual_travel` / `manual_motion` / `scan_offset_mm` / `scan_offset_table`；2026-12-13 起 `target_key` 按与 `laser-device` 同一规则规范化——仅剥 Windows `\\.\` 前缀并大写 `COMn`、macOS/Linux 路径保留大小写、网络主机小写且 IPv6 保留单层方括号 `network:[<ipv6>]:<port>` 与 `laser_device::parse_tcp_host_port` 一致，加载旧 `settings.json` 或迁入旧数据时自动按同字段较新者优先合并等价键）、全局走边框形状 `laser_framing_shape`（`"box"` 默认 / `"hull"`）、
  - 已验证连接目标键 `verified_connection_target_key` 与只读已验证连接能力摘要 `verified_connection_capabilities`（含 `target_key`、`verified_at`、`air_assist` 与 `machine_limits`，供前端刷新与补握手完成后同步本地能力缓存），r98（2026-12-07）起同步下发本进程激光连通态 `laser_connected` 与当前已连通目标键 `laser_connected_target_key`，r100（2026-12-08）起在后台巡检检出被动掉线（拔线/掉网）时同步下发 `laser_disconnect_target_key`、`laser_disconnect_reason` 与 `laser_disconnect_at_ms`（重连、主动断开或切换目标后清空为 `null`），
  - r101（2026-12-08）起新增控制器实时运行快照 `laser_live_status:{state,activity_zh,raw,mpos:[x,y,z]|null,wpos:[x,y,z]|null,feed_rate:number|null,spindle_speed:number|null,sd_percent:number|null,pins:string|null,local_active:bool,local_workflow_id:string|null,deferred_handshake:bool,updated_at_ms:number}|null`（本机有活动任务时零 I/O 投影本机实时状态，空闲或旁观其他设备加工时反映后台长会话单字节 `?` 读回的实时状态，未连接时为 `null`）——**非回环未鉴权访问时 `machine_profiles` 脱敏返回 `{"targets":{}}`、`verified_connection_target_key`、`verified_connection_capabilities`、`laser_connected_target_key`、`laser_disconnect_target_key`、`laser_disconnect_reason`、`laser_disconnect_at_ms` 与 `laser_live_status` 返回 `null`、`laser_connected` 返回 `false`**（避免泄露串口号、设备地址或实时加工状态），已配对局域网客户端可读但不可写；
  - 2026-11-30 起新增三个后台轮询减负摘要字段：`active_job_count`（回环与已配对局域网返回 `active_jobs + uncertain_jobs` 活动与待确认停机任务数，未鉴权局域网返回 `null`）、`pending_approval_sig`（仅桌面主窗口 `CallerContext::Desktop` 经纯只读连接返回当前未到期的待批准 `approval_id` 逗号拼接串，到期落库与审计由 `moss-bg-guardian` 后台独立执行；未挂载审批服务或当前无待批准请求时为空串 `""`，**审批查询出错或非桌面调用方时返回 `null`** 以让前端保持每轮照常拉取）与 `ai_preview_sig`（仅桌面主窗口返回最近 15 条工作流中来源为 `voice` / `mcp_bridge` / `gateway` 且状态处于 `preview_ready` / `preparing` / `running` / `sending` 的 `<workflow_id>:<status>` 逗号拼接串；当前无匹配项为空串 `""`，**存储查询出错或非桌面调用方时返回 `null`**）；
  - 2026-12-13 起新增 `material_write_generation`（组合 SQLite 材料表与文件 / 机器材料表的单调写代数，未鉴权局域网返回 `null`；前端轮询首轮记基线，后续代数变化时自动刷新材料库与推荐参数）；
  - 2026-11-26（r63）起新增三个按当前请求身份实时计算的只读布尔位 `can_edit_operator_settings`（能否修改端口/Jev/过程记录/机器档案等操作员设置）、`can_write_reference_data`（能否写入材料库、雕刻路线与文字对刀起点）、`can_acknowledge_stop`（能否确认清除状态未知停机记录）。
  - `configured` 只表示填了接入点地址；`connected` 表示桥当前与接入点保持连接；
  - `client_info`、`last_request`、`recent_events` 无真实数据时为空，`messages_count` 为真实收到的帧数（无则 0），`protocol_version` 为最近一次 `initialize` 握手里 MOSS 实际应答的 MCP 协议版本、还没握手时为空串（2026-11-07 n68，原先写死 `2024-11-05`；控制台显示“未知（尚未握手）”），`core_tool`、`safety_gate`、`estop_channel` 是固定的设计说明、不是检测结果，`tools_count` 为当前开关下实际暴露的工具数（常规 9 / 开发者 10，再减去严格模式不开放的与用户关闭的工具）；
  - `endpoints[]`（NV8）为每个接入点的 `{id, endpoint(脱敏), connected, connections, last_error}`，`id` 为 `primary` 或 `extra-N`，`connected` 为任一接入点已连接。
  - `voice.mode` 为 `official` / `builtin`（取自运行目录 `settings.json`；2026-11-17 起自建链路删除，遗留的 `self_hosted` 按 `builtin` 报告）；`device_sessions` 在内置链路下来自内置语音服务（未运行为 `null`），官方链路为 `null`；
  - `phase`（`idle` / `listening` / `thinking` / `speaking` / `null`）与 `level`（`0..=100` 归一化 RMS 振幅）仅在 `builtin` 链路有会话时由内置语音服务实时写入（不含对话原文或音频样本），其他链路为 `null` / `0`
- **`/api/ui/discover-controllers`（**POST**，body `{}`；用 POST 防止跨站页面用无 Origin 的 GET 触发扫描）（成功 `result`）**：
  - `{controllers:[{ip, telnet_port, hostname, http_port, source: mdns/scan/mdns+scan, firmware, state, machine}], busy:[{ip, telnet_port, workflow_id}], checked, not_controllers, hint}`。
  - 2026-11-09 起：mDNS（`_telnet._tcp` / `_http._tcp`，约 1.5 秒）与本机局域网网卡所在 /24 的 23 端口扫描（枚举网卡、跳过回环与代理 / VPN 点对点虚拟网卡）只产生候选，逐台连接后发实时状态查询 `?` 与 `$I`（均只读，不发运动、出光或改设置的命令），回了状态报告、`[VER:…]` 或 GRBL 启动横幅的才列入 `controllers`（`machine` 为 FluidNC `$I` 的 `[MSG:Machine: …]`）；
  - 候选一出现就开始确认（mDNS 1 秒窗口内边找边验，回了别的协议立即判定、0.7 秒无回应即放弃），通常约 1 秒返回；正在加工或待确认停机的目标不另开连接，列入 `busy`；连不上或不是 GRBL 的只计入 `not_controllers`；并发调用由单飞锁防重入（已有扫描进行中时直接返回空列表与提示），扫描与验证线程均设有上限。没有结果时 `hint` 写明扫了哪个网段。
  - 候选来源可由 `ApiService::with_controller_candidates` 替换（测试不扫真实网络）。
- **`/api/ui/material-recommendation`（成功 `result`）**：
  - 白名单投影：`material, thickness_mm, matched_thickness_mm, match, laser_mode, laser_max_power, feed_rate, passes, pixel_size_mm`；engrave 且有值时加 `engraving_mode`；r40 起条目随材料保存了图层设置时另带 `fill_options` / `cut_options`（没有就不带这两个键）；
  - r111 起仅在目标当前已连接时按“这台机器实测 → 通用材料库”叠加查找（未连接回退通用材料库并标 `library`；雕刻按最近厚度回退时仅在含该用途参数的厚度里查找，切割仍要求精确厚度；`purpose=photo` 优先用机器 `photo` 覆盖 `raster`），命中已登记机器时附 `param_source:{kind:"machine"\|"library", machine_name?, source?, updated_at?}`（未命中已登记机器时省略以保持旧输出兼容），`purpose=photo` 命中机器 `photo` 条目且含中间调时附 `midtone_gamma`

#### `/api/jobs/stop-targets` 与 `/api/jobs/acknowledge-stop` 详述

- `GET /api/jobs/stop-targets`：
  - 每条未知任务和每条气泵提醒均带不透明 `confirm_token`、`clears_stop`（清除待确认停机）、`clears_air`（同时确认气泵）。红条原样回传 `confirm_token` 给 `acknowledge-stop`。记录重建、关联提醒变化、目标急停或宿主重启后旧凭证失效，返回 409 `detail.error_code=state_changed`，不清除任何项。同一编号在不同机器上有多条，或恢复出来的记录没带凭证，返回 409，不猜测。同一台同一编号合成一条范围，没有停机记录时同编号同机的多条气泵提醒也合成一个范围、同一凭证。确认同一条停机记录只写一次库。不是恢复出来的可以不带凭证确认。只有一条且不是恢复出来的记录时，省略凭证仍按旧语义确认。凭证不授予权限。恢复出来的记录另带 `recovered: true` 与 `started_at`（Unix 秒，上次关闭前未确认的开始时间）。
  - 激光任务进度浮层与提醒用的后端原始任务目标（急停不查它）：`result.jobs` 数组、`result.air_assist_manual_off_required` 布尔值、`result.manual_air_off_alerts` 数组（`[{job_id, target, manual_air_off_hint, created_at, confirm_token, clears_stop, clears_air}]`，恢复出来的另带 `recovered`、`started_at`；跨后续走边框/非气泵任务持续保留直至操作者确认）与 `result.can_acknowledge_stop` 布尔值（当前请求身份是否允许调用 `/api/jobs/acknowledge-stop`）。出光任务无法落下停机提醒时拒绝启动，500 `detail.error_code=stop_persist_failed`。
  - 除 `job_id`、`target`、`state` (`running` / `unknown`) 外，2026-11-02 起运行中的作业还带只读进度字段 `workflow_id`、`phase` (`streaming` / `awaiting_completion`)、`lines_sent`、`total_lines`、`elapsed_ms`、`mode`（取自 `ActiveJob::live_send_result`），2026-11-18 起另带 `paused`（走边框被暂停还没继续）。
  - **纯只读**：不开设备连接、不写实时通道；状态未知不代表已停机，多个目标不得随机选择
- `POST /api/jobs/acknowledge-stop`：交互端操作者现场核实机器已停稳（及已手动关闭气泵）后清除指定非空 `job_id` 且 `confirmed:true` 的 `uncertain_jobs` 待确认停止记录与 `manual_air_off_alerts` 提醒（返回 `{acknowledged, air_off_acknowledged}`；拒绝语音/MCP 桥/审批重放调用方，不支持无编号全量清空，不影响运行中的 `active_jobs`）

### 2.1 `/preview` 文件服务

参数：`path` 必填；`download` 为 `1` 或 `true` 时附加 `Content-Disposition: attachment; filename="<文件名>"`。没有 `filename` 参数。

白名单，两条都要满足：

1. 后缀属于 `.png .jpg .jpeg .bmp .gif .webp .gcode .nc .json`。
2. 解析后位于运行目录的 `previews/`、`uploads/`、`generated_assets/` 之一（`ApiService::with_preview_roots`）。

- 成功：文件原始字节，`Content-Type` 按扩展名（覆盖 `.png` / `.jpg` / `.jpeg` / `.webp` / `.gif` / `.bmp` / `.json` / `.gcode` / `.nc`），固定附带 `X-Content-Type-Options: nosniff`。
- 请求 `.gcode` / `.nc` 且该文件由 `defer_gcode=true` 触发的后台异步物化尚未落盘时，后端自动阻塞等待物化落盘并冻结 SHA-256 后返回真实物理文件（若任务已取消/被覆盖返回 **409**，后台落盘失败返回 **500**，等待超时返回 **504**）。
- 位于 `generated_assets/` 目录内且以内容唯一前缀（`img-` / `draw-` / `text-` / `gc-` / `cal-` / `reg-`）命名的非下载响应带 `Cache-Control: private, max-age=3600, immutable`；`download=1` 或其余目录（`uploads/`、`previews/`）保持 `Cache-Control: no-store`。
- 其余校验/缺失失败一律 **404** JSON：`缺少 path` / `不支持预览该文件类型` / `文件不存在或不在允许的预览目录内` / `文件不存在`。

### 2.2 静态服务

- `/`、`/draw`、`/draw/*`、`/material-lab`、`/twin`、`/voice`、`/camera`、`/ai`、`/ai/*`、`/device`、`/device/*`、`/settings`、`/settings/*`（`files::is_spa_route`，同步经 `safe_asset_path` 拒绝 `..`、`%2e%2e`、`\` 与控制字符）仅在 `GET` 时免鉴权并返回嵌入的 `frontend/dist/index.html`，统一附带 `Content-Security-Policy`（`http.rs::UI_CONTENT_SECURITY_POLICY`：`default-src 'self'`、`script-src 'self' 'wasm-unsafe-eval'`、禁 `'unsafe-inline'`/`'unsafe-eval'`、`object-src 'none'`、`base-uri 'none'`、`frame-ancestors 'none'`）与 `X-Content-Type-Options: nosniff`；
- 非 `GET` 请求、路径穿越或任何 `/api/*`、`/v1/*`、`/preview` 接口路径绝不因 SPA 放行而免鉴权。
- `/assets/*`、`/vendor/*`（及回环直访的 `/fonts/*`、`/theme-boot.js`、`/favicon.ico`）返回同目录静态资源（`rust-embed`，路径经 `safe_asset_path` 过滤），按扩展名返回准确 `Content-Type`（含 `.webp`/`.woff2`/`.ico`/`.wasm`）并固定附带 `X-Content-Type-Options: nosniff`。
- `/material-lab` 是前端路由，首屏数据来自 §2.3。

## 4. 需要在实现时保持的怪异行为

这些是现状，照搬，不修：

1. `/api/material-lab/export` 与 `manage(action=export)` 两个入口都保留，但 `/api/material-lab/export` 的响应形态是 `{params_file, library}`，`manage(export)` 返回工具结果。
2. `confirmed` 在 HTTP 层统一校验：`text-task/send`、`workflow confirm_send/resume`、`material-lab/send`、`manage(delete)` 缺失都返回 400；工具层门禁是第二道防线。
3. `manage(save)` 的功率、速度、阈值、次数、像素尺寸等数值字段在入库边界统一转为数字；字符串 `"800"` 入库为数值 `800`，无法转换时报 400。导出统一输出数字。
4. `/api/upload` 不校验图片魔数，`draw/preview` 校验。
5. `/preview` 的所有失败都是 404，包括参数缺失。
6. `/api/material-lab/recent` 同时接受 GET 与 POST。

## 6. 黄金样本生成要求（阶段 1）

- 黄金样本采集自 Python 版（`tests/golden/api/`），Rust 版不再自动差分，保留作为字段形态与错误文案的参考。
- 掩码字段：`workflow_id`、`task_id`、`calibration_id`、`job_id`、`created_at`、`updated_at`、所有绝对路径、`content_fingerprint`、`source_path`、`backup_path`、`params_file`（Python 返回绝对路径，Rust 只返回文件名，值本身不可比）。注意样本文件本身仍含采集机器的绝对路径。
- 材料库样本比对时，Python 侧 `null`/`{}` 墓碑节点视为该格不存在（db-schema.md §3.6.2）。
- 比对时 `result.web.*_url` 只比路径部分。

比对方法（归档规格 §20.1 级别 1）：响应体解析为 JSON 后 deep-equal，不比文本。HTTP 状态码、`success` 值、`result`/`detail` 结构必须相等；错误文案字符串逐字相等，因为用户会看到；数值按数值比较；键序与空白忽略。`/preview` 返回的文件按 SHA-256 比较。黄金样本保存原始响应，掩码与规范化在比对时进行。

# 小智设备 OTA、彩屏预览、固件推送与唤醒词配网接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `NV17`、`n163`、`n61` 编号）。

### NV17 固件 OTA（内置语音 HTTP 路由 + 主窗口 Tauri 命令）

内置语音 HTTP/OTA 端口（`builtin_http_port`，默认 `8003`，生产监听 `0.0.0.0`）默认不开启：桌面端默认使用官方小智链路（`mode = "official"`），仅在用户切到「MOSS 内置服务」或启动 `VoiceServer` 时监听；命令行宿主 `moss-host` 与 Android 不提供该服务。同端口所有路由共享全局 **64**、单个来源 IP **16** 的并发上限（任一满额立即返回 `503 Service Unavailable` 纯文本 `"并发请求过多，请稍后重试"`，不排队），无按 IP 请求频率限制。

- **WebSocket 接入**：请求头或查询参数中的 `device-id`、`client-id` 去空白后限 1–128 字节，超长或缺少客户端编号返回 400。缺少设备编号时沿用升级后提示并关闭的行为。授权前全局 16、每 IP 4，满额返回 503。通过 hello、令牌或宽限检查及当前绑定复核后转入 64 个正式名额，正式名额满时关闭新连接。
- **`GET /xiaozhi/ota`**（与 `GET /xiaozhi/ota/` 同路由处理器）：
  - **用途**：内置语音 OTA 端口存活自检。
  - **调用方与鉴权**：面向回环与局域网免鉴权开放，无来源 IP、桌面窗口或 `Origin` 限制。
  - **参数**：无查询参数、无请求头要求、无请求体。
  - **返回与错误**：成功返回 `200 OK` 纯文本 `"MOSS 内置语音服务：OTA 接口运行中"`；超出全局或单 IP 并发上限时返回 `503`；无单独请求超时。
- **`POST /xiaozhi/ota`**（与 `POST /xiaozhi/ota/` 同路由处理器）：
  - **用途**：小智设备开机报到与登记，按设备授权及 `Client-Id` 绑定状态返回 WebSocket 连接地址与签名 token、服务器时间与时区偏移，以及可选的常连 MQTT 配置和用户逐台确认过的固件推送地址。
  - **调用方与鉴权**：面向同局域网或回环的小智设备免 Bearer 鉴权开放（固件开机时尚无 token），携带任意 `Origin` 请求头均在登记前返回 403 JSON `origin_not_allowed`，WebSocket 握手也在占用名额前执行相同检查；服务端按 `Device-Id` + `Client-Id` 核对本地 `voice_devices` 表，仅当状态为 `allowed` **且** `Client-Id` 与绑定记录一致（`bound == true`）时才签发非空 `websocket.token`、记录绑定 OTA、下发 `mqtt` 与 `firmware`，未允许（`pending`）、已撤销（`revoked`）或同 `Device-Id` 但 `Client-Id` 不符的来访均返回空串 `token: ""` 且不写快照、不关闭宽限期、不下发 `mqtt` 与 `firmware`。
  - **登记上限**：普通待允许与身份冲突各限 64 条，新增只淘汰最久未出现的普通待允许设备。冲突已满时再发生争用，则删除新争用编号的待允许记录，双方均不登记，已有冲突保留。OTA 返回 409 纯文本 `voice_device_conflict_limit`，WebSocket 和 MQTT 拒绝接入，事件提示先处理冲突。冲突满 64 条时暂停自动允许，重连和新设备均停在待允许，仍可手动允许。腾出冲突名额后，自动允许仅对之后新登记的陌生设备恢复。用户因冲突移除的设备重连仍须手动允许，已允许设备总数不受此上限约束，但登记时仍可能淘汰旧的待允许记录。
  - **免令牌直连**：每次允许后，首次已绑定的开机 OTA 签发 token 即关闭 7 天宽限期。正文为空或超过 8 KiB 时照常签发并更新 `info_at`，保留原 `info_json`（无旧值则仍为空）。`info_at` 记录上报时间，不能用来判断所存正文的新旧。
  - **参数**：
    - 请求头：`Device-Id`（必填，去首尾空白后 `1..=128` 字节）、`Client-Id`（必填，去首尾空白后 `1..=128` 字节）；可选 `Device-Model`（`1..=128` 字节，优先于正文 `/board/type`，缺失或超长回退 `"default"`）、`Device-Version`（`1..=128` 字节，优先于正文 `/application/version`，缺失或超长回退 `"0.0.0"`）、`Host`（推导回包地址主机名：为空、含非法字符、`localhost`、`0.0.0.0`，或非回环对端请求 `*.local` 时按来访 `peer.ip()` 自动选取同网段真实物理网卡 IP，兜底 `"127.0.0.1"`）。
    - 请求体：可选系统信息 JSON 字符串（非合法 JSON 按 `null` 解析，不报错），读取 `/board/type`、`/board/name`（`1..=128` 字节，否则空串）、`/application/version`、`/application/elf_sha256`（64 位十六进制且非全 `0`，转小写，否则忽略）；`bound == true` 时原始正文尝试落库 `voice_devices.info_json`。
  - **返回**：`200 OK`（`application/json`），含 `server_time: {timestamp（Unix 毫秒）, timezone_offset（本机 UTC 偏移分钟）}`、`websocket: {url: "ws://<host>:<ws_port>/xiaozhi/v1/", token, version}`、`firmware: {version, url[, force: 1]}`（仅 `bound == true` 且存在用户确认过的有效推送、推送版本更新或 ELF 内容不同时给出 `http://<host>:<http_port>/xiaozhi/firmware/<token>.bin`，同版本重编或降级带 `force: 1`；无推送或 `ServerConfig::firmware` 为 `None` 时 `version` 原样回传设备当前版本、`url` 为 `""`），以及可选 `mqtt: {endpoint: "<host>:<mqtt_port>", client_id, username: <device_id>, password: <同一 token>, publish_topic: "device-server", keepalive: 30}`（仅常连模式已启动且 `bound == true`、`token` 非空时出现）。
  - **错误与限制**：缺少 `Device-Id` / `Client-Id` 或去空白后为空 / 超 128 字节返回 `400 Bad Request` 纯文本错误并记 `Firmware` 警告事件；本地设备表读写异常返回 `500 Internal Server Error`（`"设备登记失败"`）；全局 64 或单 IP 16 并发满额时返回 `503`。请求体受 Axum `String` 默认 **2 MiB** 上限约束，设备快照 `info_json` 落库上限 **8 KiB**（为空或超 8192 字节时静默跳过正文存储，不报错）；无单独单请求超时与按 IP 频率限制。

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

### 彩屏预览图与小机器人动图（内置语音 HTTP 路由）

两条路由随桌面端「MOSS 内置服务」在内置语音 HTTP/OTA 端口（默认 `0.0.0.0:8003`）启动而开启（默认官方小智链路、`moss-host` 与 Android 不开启），共享端口全局 **64**、单 IP **16** 并发上限（满额返回 `503`），无单独请求超时与按 IP 频率限制：

- **`GET /mcp/preview/{file}`**：
  - **用途**：按服务端内存 `PreviewStore` 的临时随机令牌向彩屏小智下发 1:1 点对点刀路缩略图、实时加工进度 HUD、待电脑审批警戒卡、完工/急停徽章或本地音乐卡 PNG（由会话调用设备 `self.screen.preview_image` 时生成 URL）。
  - **调用方与鉴权**：免 Bearer / 设备 token 鉴权，无来源 IP、窗口或 `Origin` 限制（固件拉图不带鉴权头，靠 128 位 CSPRNG 随机令牌防枚举）。
  - **参数**：路径 `{file}`，接受 `<32 位十六进制令牌>` 或 `<32 位十六进制令牌>.png`（去掉可选 `.png` 后缀后须恰好为 32 位 ASCII 十六进制字符，大小写不敏感）。
  - **返回、错误与限制**：命中未过期条目返回 `200 OK`、`Content-Type: image/png`、精确 `Content-Length`、`Cache-Control: no-store` 与 PNG 字节（有效期内可重复读取）；令牌格式不符、不存在、已过期或已被淘汰均返回 `404 Not Found`（空响应体），并发满额返回 `503`。单张暂存 PNG 限制 `1 B ..= 128 KiB`（`MAX_THUMBNAIL_PNG_BYTES`，源图输入上限 `16 MiB`），内存队列最多保留 **12** 条（FIFO 淘汰最早项）、单条 TTL **300 秒**。
- **`GET /mcp/preview/goggle-bot/{file}`**：
  - **用途**：按姿势名返回服务端纯内存绘制并进程级缓存的「防激光护目镜小机器人」循环 `GIF89a` 动图（12 帧 × 90 ms），供桌面语音中心副屏预览面板及局域网设备读取。
  - **调用方与鉴权**：免鉴权开放，无来源 IP、窗口或 `Origin` 限制。
  - **参数**：路径 `{file}`，去掉可选 `.gif` 后缀（忽略首尾空白、大小写不敏感）后须为封闭 12 种姿势之一：`idle`、`engrave`、`approval`、`music`、`celebrate`、`halted`、`listen`、`think`、`talk`、`happy`、`sad`、`surprised`。
  - **返回、错误与限制**：成功返回 `200 OK`、`Content-Type: image/gif`、精确 `Content-Length`、`Cache-Control: public, max-age=300` 与 `GIF89a` 字节（每个姿势首次请求在阻塞线程编码后驻留进程缓存）；未知姿势或非 `.gif` 后缀返回 `404 Not Found`，编码任务失败返回 `500 Internal Server Error`，并发满额返回 `503`。仅限封闭 12 个固定姿势，零磁盘读写。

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

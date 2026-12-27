# 开刻、连接、工作流、急停、走边框与设备体检接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§2.4`、`§3`、`§3.1`–`§3.1a`、`§3.3`–`§3.6`、`§3.11b`–`§3.13c` 编号）。

### 2.4 `/api/twin/bundle` 数字孪生二进制刀路包（`MTPB` v1）

参数：`workflow_id` 必填（缺失返回 400；找不到工作流或无关联刀路返回 404）。非回环访问需与 `/preview` 相同的 Bearer 鉴权与来源/主机白名单。

- 响应：`200 OK`，`Content-Type: application/octet-stream`，载荷为 4 字节对齐小端序 `MTPB` v1 二进制流（96 B 固定头 + 可选光栅 1-bit/8-bit 掩码与逐行时间/行号表 + 可选矢量 SoA 数组）。
- 后端先解析记录的有效 `power_scale`（缺省 1000），再以 `(gcode_file, gcode_sha256, power_scale_bits)` 维护 32 MiB 有界进程内存 LRU 缓存（防止同文件同哈希但不同 `power_scale` 如 S255 与 S1000 误命中缓存；光栅预览生成阶段直接写入；`defer_gcode=true` 在后台 `.gcode` 落盘冻结 SHA 之前可先命中同预算、同 `power_scale` 待冻结槽返回 `no-store`，缓存未命中时自动等待后台落盘冻结后再单遍编译；其余任务首次访问按需单遍编译）；
- 有冻结 `gcode_sha256` 且位于 `generated_assets/` 时（含缓存命中）返回 `Cache-Control: private, max-age=3600, immutable`，其余（如 `uploads/` 或待冻结槽）一律返回 `no-store`。
- 未命中缓存而需读盘编译时，若记录冻结了 `gcode_sha256`，会先对读到的文件内容重算 SHA-256 并与记录比对，不一致（预览后文件被改动）返回 `409`（`Cache-Control: no-store`），且绝不写入缓存，避免用旧 SHA 为键缓存新内容；记录未冻结 SHA 时不缓存、返回 `no-store`。
- 未命中编译每次最多读入 128 MiB 源文本，全局同时最多 2 路编译，其余请求最多等待 3 秒，仍无名额返回 `503` 与 `Retry-After: 2`（缓存命中不受限）。
- 安全发送门禁（`confirm_send`）仍始终直接读取物理 `.gcode` 文件并重算 SHA-256，不依赖本接口。

## 3. POST 路由

### 3.1 `/api/upload`

| 字段 | 类型 | 必填 | 规则 |
|---|---|---|---|
| filename | string | 是 | 去路径与 `<>:"/\|?*` 及控制字符；后缀限 `.png .jpg .jpeg .bmp .gif .webp .gcode .nc`（**无 .json**） |
| content_base64 | string | 是 | 允许 `data:…;base64,` 前缀；严格 base64 |

成功 `result`：`{file_path, filename, size, suffix, preview_url}`，`file_path` 与 `filename` 都是保存后的文件名。保存名 `{unix 秒}_{sha1 前 10}_{stem 前 32}{suffix}` 到运行目录 `uploads/`；不登记数据库。HTTP 请求体与原始解码文件上限均为 20 MiB（旧 Base64 路径受约 33% 膨胀影响，前端工作台与画板现已优先走 §3.1a `/api/upload/raw` 原始二进制直传以支持完整 20 MiB 文件）。
失败 400：`不支持上传该文件类型`（detail `{filename, allowed}`）、`上传内容为空`、`上传内容不是合法 base64`、`上传文件为空`、`上传文件超出 20MB 限制`。不做图片魔数校验。

### 3.1a `/api/upload/raw`（原始二进制上传）

免 Base64 膨胀与大 JSON 解析的原始二进制上传入口，沿用与 `/api/upload` 相同的来源/Host/CORS/Bearer/Desktop-Session 鉴权、20 MiB 上限、后缀白名单（`.png .jpg .jpeg .bmp .gif .webp .gcode .nc`，禁 `.svg` / `.json`）与文本刀路 NUL 字节校验。

- 请求头：
  - `Content-Type: application/octet-stream`（强制要求，缺失或其他类型返回 400，阻断简单跨站请求）；`X-Upload-Filename` 传递 URL 百分号编码后的原始文件名（可回退查询参数 `?filename=`；CORS 预检 `Access-Control-Allow-Headers` 已放行 `X-Upload-Filename`）。
  - 可选查询参数 `?purpose=draw` 专用于画板内部导出位图（仅允许位图后缀，保存为 `draw-up-*` 至 `generated_assets/`），`?purpose=card` 专用于综合测试卡拍照读卡（仅允许位图后缀，保存为 `card-up-*` 至 `generated_assets/`，遇 `.heic`/`.heif` 或非位图返回 400 `card_image_unsupported`“请把照片存成 JPG 再传”）；两者均不顶替 `uploads/` 内用户主动上传的语音 `latest_upload`；其他未知 `purpose` 返回 400。
- 请求体：原始文件字节（`1 B ~ 20 MiB`），采用同目录临时文件 + 原子改名落盘并登记不可变摘要以供光栅 DAG 缓存免重复读盘。
- 响应与错误格式与 §3.1 `/api/upload` 完全一致；旧 `/api/upload` 保持 100% 兼容。

### 3.3 `/api/connection/check`

| 字段 | 类型 | 默认 |
|---|---|---|
| connection_mode / preferred_mode | string | 空或 `auto/default/按配置` 走配置默认；别名 serial/usb/com/串口、network/net/wifi/http/telnet/网络 |
| auto_fallback | bool | false（r98 起默认不跨物理通道静默回退，防止网络未连通时自动打开 USB 串口触发 ESP32 DTR 硬件复位或误连其他设备；显式传 `true` 时才尝试另一通道） |
| port / serial_port | string | 设置默认 |
| baudrate | int | 设置默认 |
| network_host / host | string | 设置默认 |
| network_transport | string | `telnet` |
| network_http_port、network_telnet_port | int | 设置默认 |
| network_timeout | float | 设置默认 |
| include_detail | bool | false |
| work_area_width_mm、work_area_height_mm | 可选正数 | 空（r77 / r78 / r81：HTTP 请求显式传入优先，校验 `(0, 2000]`；未传时按“后端机器档案手填 → 固件 → 默认 100 mm”计算能力摘要，请求未点名具体端口/主机时优先取已握手目标、绝不枚举系统串口猜测档案；MCP `check_laser_connection_tool` 转发时丢弃这两个未声明字段，避免模型自填数字被标为“手填”） |

- **总是 `success:true`**。
- 仅人在界面手动操作的工作台身份（规则同 §3.3a）的握手结果会更新进程连通态、长会话与记住的连接；桌面会话启用后，不带会话的本机回环、语音等调用方只得到只读探测结果，不改任何连通态。
- `result`：`{preferred_mode, selected_mode|null, fallback_used, attempts:[{mode, target, connected, summary, laser_mode_ok}], serial_connected, network_connected, connected, firmware_settings, soft_limits_enabled:bool|null, homing_enabled:bool|null, identity:{firmware:string|null, version:string|null, machine_name:string|null}|null, machine_limits:{x_travel_mm, y_travel_mm, z_travel_mm, x_max_rate_mm_per_min, y_max_rate_mm_per_min, x_accel_mm_s2, y_accel_mm_s2, junction_deviation_mm, soft_limits_enabled, homing_enabled, homing_dir_mask}|null, features:{axes, speed_map, has_air_assist, air_assist:{state,command}, has_door, has_estop_or_fault_pin, x_soft_limits, y_soft_limits, x_homing, y_homing, z_homing}|null, capabilities:{effective_travel_mm:{x, y, x_source:"manual"|"firmware"|"default", x_source_label, y_source, y_source_label}, firmware_travel_mm:{x, y}, homing_enabled:bool|null, homing_label, soft_limits_enabled:bool|null, soft_limits_label, spindle_max_s:float|null, spindle_max_s_label, laser_mode_enabled:bool|null, laser_mode_label, firmware_type:string, air_assist:{state:"present"|"absent"|"unknown", command:"M8"|"M7"|null}, air_assist_label, summary}|null, capabilities_summary:string|null, timeout_seconds, summary}`（其中 `x_homing` / `y_homing` / `z_homing` 为 `{cycle:int|null, mpos_mm:float|null, positive_direction:bool|null}|null`）。
- r95 / r96（2026-12-07）起气泵能力仅按固件 `$CD` 顶层 `coolant:` 段真实读回为三态：`coolant.flood_pin` 非 `NO_PIN` 为 `present + M8`、`coolant.mist_pin` 非 `NO_PIN` 为 `present + M7`、已读到 `coolant:` 段但为 `NO_PIN` 或无有效冷却引脚为 `absent`、未读到 `coolant:` 段（含仅回 `[MSG:...]`、标准 GRBL `$CD` 返回 `error:3` 或未握手）一律为 `unknown`（同时保留 `features.has_air_assist` 布尔字段兼容现有前端，工作台握手成功时把 `air_assist` 一并记入 `laser_verified_connection`）。
- r77 / r78（2026-11-28）起连上时附带整理好的结构化 `capabilities` 与一句中文 `capabilities_summary`：有效行程 X / Y 按“请求显式 `work_area_*` → 后端机器档案 `manual_travel` → 固件 → 默认 100 mm”逐轴取值并标来源（复用 `laser_device::DEFAULT_WORK_AREA_MM` 与 `parse_work_area_mm` 校验），回零（`$22` / `$CD`）、软限位（`$20` / `$CD`）、S 上限（`$30`）、激光模式（`$32`）、固件类型（`$I` / `$CD`）未读到一律标 `null` / `"未知"`，绝不猜测。
- `machine_limits` 来自 FluidNC `$CD` 的 `max_travel_mm` / `max_rate_mm_per_min` / `acceleration_mm_per_sec2` / `junction_deviation_mm` / `soft_limits` / `homing:`（只认 x/y/z/a/b/c 轴段，`homing:`、`motor0:` 子段不改当前轴，同时把实际配置的轴段记入 `features.axes`，如 `["x","y","z"]`），或经典 GRBL 的 `$130/$131/$132`、`$110/$111`、`$120/$121`、`$11`、`$20`（软限位）、`$22`（回零）、`$23`（回零方向掩码）；
- `identity` 来自握手阶段额外发送的只读 `$I`（解析 `[VER:…]` 与 FluidNC `[MSG:Machine: …]`，未读到时为 `null`）。
- 2026-12-13（融合技术书 r109）起，工作台完整握手成功且读到身份（`identity` 非空，含忙碌柔和接入回到 `<Idle>` 后的补握手）时自动登记或归并到运行目录 `settings.json` 的机器名册 `laser_machines`（规则见 §3.13c），并在返回体额外附带 `machine:{id, display_name, kind:"serial"|"network"}`（无运行目录或未读到身份时不带；非工作台只读检查不改写名册，若目标已在名册内可只读附带）。
- 前端按连接目标 `target_key` 仅在本地缓存握手得到的 `hardware` / `identity` / `safety` / `features` 与固件运动参数，手填行程、手填运动参数与扫描偏移校准统一存后端 `laser_machine_profiles`；
- 同一地址再次完整握手若机器名册原记录与本次握手的固件身份均有效且明确不同（双方均有有效机器名且不同，或双方均有非空固件名且固件族不同；同机版本升级、偶发缺机器名或任一侧无有效身份均不触发误清），由后端直接清理该 `target_key` 的 `laser_machine_profiles` 并写入清空墓碑（即使由手机只读配对端或在首次 `/api/system/info` 之前触发也可靠生效），当次 `capabilities` 随即按新机固件行程计算，响应另附 `machine_swapped:true`、`profile_cleared:true`、`machine_swap_notice`（标明“换了机器，已清旧档案”）与最新 `machine_profiles` 快照，前端同步清空该目标本地握手缓存并刷新展示（r68 / r78 / 2026-12-13）。
- 只有参数类型错或模式非法才 400。
- 空闲时检查会真实握手（`$$` 到 `ok`、要求 `$32=1`），不发送运动或出光指令；
- r101（2026-12-08）起工作台调用先发单字节实时 `?` 探忙闲并保留底层长会话 `persistent_session`（`SerialGrbl::open` 设 `.dtr_on_open(false)`）：若控制器正由其他通道驱动处于 `Run`/`Jog`/`Home`/`Hold`/`Door` 或 `SD` 运行态，跳过 `$$`/`$CD`/`$I` 顺序握手以免干扰在途加工，返回 `connected:true`、`deferred_handshake:true` 与当前 `live_status`（未忙碌且无实时快照时省略这两个可选键以保持离线响应兼容），待守护线程观察到 `<Idle>` 时自动补完握手并校验 `$32=1`（补完前暂不改写 `laser_verified_connection`）；
- 当 TCP 23 端口刚建连即被控制器 `EOF` 断开（FluidNC 超出 1 串口 + 4 Wi-Fi 上限）时，`attempts[i].error_code` 与顶层 `error_code` 返回 `"controller_connection_limit"` 并给出连接数已满说明。
- n73 / r68 / r78 / r81 / r95 / r99
- ①：桌面、本机网页、局域网配对调用且完整握手成功（`deferred_handshake=false`）时，后端记住这个连接及当次握手的固件行程、固件运动参数与气泵能力（`settings.json` 的 `laser_verified_connection`，含 `fields`、`machine_limits` 与 `air_assist`），并仅在明确连上（`true`）或明确连不上（`false`）时更新本进程 `laser_connected`（加工中 `Active` / 占用 `Busy`［含未绑定目标的在途启动预约，不报 `connected: true`］/ 待确认 `Uncertain` 保持原值；工作台切换到另一连接目标时清掉旧标记并释放旧长会话；桌面手动发起的发送或走边框在真实握手与预检通过后同样将该目标标记为 `laser_connected=true`）；
- 仅当 `laser_connected=true` 时，接入点与内置语音调用激光工具没给连接参数才自动补全记住的连接（`work_area_*` / `machine_motion` / `fill_options` 扫描偏移仅用于无副作用预览补全）；`laser_connected=false` 时，非桌面手动发起方回退或重放已断开记住连接的非停止动作一律拒绝并返回“设备已断开，请先在桌面工作台连接设备”（`laser_not_connected`）；语音 / 接入点身份做的检查不记且不驻留工作台长会话。

### 3.3a `/api/connection/disconnect`（r98 / r101）

主动断开当前进程内已建立的工作台激光机连接态，同步关闭并释放 `persistent_session` 长会话与 `live_machine_status` 实时快照（清零 `laser_connected` 与 `laser_connected_target_key`，不删除已持久化的 `laser_verified_connection` 机器能力缓存；r99 ① 起断开后语音、小智 MCP、网关及无桌面会话外部请求等非桌面手动发起方下发任务、走边框或非停止安全动作时不得回退使用记住的连接，返回 `409 laser_not_connected`“设备已断开，请先在桌面工作台连接设备”，桌面手动发送不受影响且所有既有发送门禁不变）。

- **调用方限制**：仅允许人在界面手动操作的工作台身份（带桌面会话的 `Desktop`、已鉴权 `Lan`，或桌面会话未启用时的本机 `Loopback`；与发送、安全动作共用 `is_manual_workbench_caller`）。桌面会话启用后，不带 `X-Moss-Desktop-Session` 的本机回环进程、语音、MCP 桥、网关与审批重放一律返回 `403 connection_control_not_allowed`，防止任意本机进程翻转 `laser_connected`。
- **忙碌拦截**：当已连接目标（或当前活动表）存在本机进行中的 `active_jobs` 或待确认停机的 `uncertain_jobs` 时，返回 `409 device_busy`（附 `workflow_id`）拒绝断开。
- **响应**：`200 {success: true, result: {connected: false, disconnected_target_key: string|null}}`。

### 3.3b `/api/connection/presence` 与后台守护线程 `moss-bg-guardian`（r98 / r100 / r101）

- 轻量巡检当前已连接设备是否在线并同步控制器实时状态（列入 `UNTRACED_ROUTES`，不写入 `ProcessTrace` 时间线）。
- r100 / r101（2026-12-08）起，日常连接巡检与多设备实时状态同步由独立后台守护线程 `moss-bg-guardian` 自动执行：未连接时睡在 `Condvar` 上零空转；持有长连接会话且控制器处于非空闲（`Run`/`Jog`/`Home`/`Hold`/`Door`/`Alarm`/SD 运行）或 `deferred_handshake` 待补握手时按 **450 ms** 周期轮询单字节 `?`，已连接空闲时按 **1500 ms** 周期轮询（无长会话时保持 10 秒周期）；
- `POST /api/connection/presence` 保留为显式工作台巡检入口并与后台线程共用同一套逻辑。

- **调用方限制**：HTTP 入口仅允许人在界面手动操作的工作台身份（同 §3.3a：桌面会话启用后须带 `X-Moss-Desktop-Session`），其余返回 `403 connection_control_not_allowed`。
- **巡检规则**：
  - 未连接或关停中直接返回 `{connected: false, lost: false, busy: false}`；
  - 存在本机在途/待确认任务、启动预约、短连接占用或 `target_open_mutex` 正忙时绝不触碰端口——若对应活动或待确认任务已检出 `connection_lost=true`，按目标键 CAS 清零 `laser_connected` 并返回 `{connected: false, lost: true, busy: true, target_key, summary}`，否则返回 `{connected: null, lost: false, busy: true, target_key}`。
  - 空闲锁可用时：若当前目标持有已打开的 `persistent_session`（串口或网络），直接在原句柄上发单字节 `?` 更新 `live_machine_status`（若此前为 `deferred_handshake` 且此次读到 `<Idle>`，当场补完 `$$`/`$CD`/`$I` 握手并核验 `$32=1`）；若串口目标未持有已打开长会话，则**绝不在后台打开串口**（防 DTR 复位），仅比对 `serial_port_lister` 枚举列表判定物理拔线；
  - 若网络目标长会话读到 `EOF` 或尚未建立长会话，则重连发 `?`（对按行缓冲端点回退 `$I`）并在重建成功后重新驻留长会话，单次失败后短暂等待复核第二次，连续两次失败且期间无新任务启动时按目标键 CAS 清零 `laser_connected`、释放失效会话、记录 `laser_disconnect_{target_key,reason,at_ms}` 并返回 `{connected: false, lost: true, busy: false, target_key, summary}`。

### 3.4 `/api/text-task/generate`

| 字段 | 类型 | 必填 | 默认 |
|---|---|---|---|
| text、material | string | 是 | `text 不能为空`；2026-11-17（技术书 r44）起给了 `shapes` 或 `border` 时 `text` 可以为空（只刻图形，不读字体） |
| thickness_mm | float | 是 | >0，否则 400 `thickness_mm 必须是大于 0 的数字` |
| engraving_mode | string | 否 | 只用于判断是否切割（`cut`）；不再决定文字刻法（此前写 `raster` 也只描轮廓） |
| text_fill | string | 否 | `outline`（默认，2026-11-06 用户决定）只描字的轮廓，取材料库 outline 参数；`fill` 实心填充：2026-11-16 起改为矢量扫描线（线距 `pixel_size_mm`，从轮廓精确求交，不经过位图；扫描设置见 `fill_options`，默认一次填完、双向、过扫描自动；最后描一遍轮廓），取 raster 参数；`hatch` 排线填充，线距为 `pixel_size_mm` 的 3 倍并描边，取 outline 参数；切割（`laser_mode` / `engraving_mode` 为 `cut`）时闭合轮廓先内后外。填充按非零环绕规则，字内孔不填 |
| text_align | string | 否 | `center`（默认）/ `left` / `right`；文字里的换行即分行 |
| origin | string | 否 | 2026-11-17 技术书 r48 起缺省时按全局对刀起点（§3.10c `/api/text-origin`，未设置为 `center`）；`center`（用户决定的默认）开刻前激光头对准木牌（图案）中心；`lower_left` 对准木牌左下角（无木牌为文字左下角）。只改开头 `G92` 声明的激光头位置，结束时关光回到起点；`origin` 不是字符串或非 `center` / `lower_left` 时返回 400（省略、`null` 或空串按全局对刀起点） |
| width_mm / height_mm（别名 board_width_mm / board_height_mm） | float | 否 | 木牌尺寸，可只给一边；没给 `font_size_mm` 时自动取能放下的最大字号并居中，给了字号但放不下 400 `…放不进 … 的木牌` |
| safe_margin_mm（别名 margin_mm） | float | 否 | 2；放进木牌时四周留边 |
| pixel_size_mm | float | 否 | 材料库对应参数（0.05～1）；`fill` 的扫描行距与 `hatch` 的排线间距 |
| fill_options | object | 否 | 见下方「fill_options」详述 |
| path_options | object | 否 | 2026-11-16 对齐 LightBurn 优化设置：`prefer_corners`（闭合轮廓起刀点优先放在转角 > 45° 的尖角，默认 true）、`remove_overlaps`（整条重复的轮廓 / 线段只刻一遍，容差 0.01 mm，默认 true）；切割先内后外由刻法决定，不能在这里关 |
| cut_options | object | 否 | 见下方「cut_options」详述 |
| font_size_mm | float | 否 | 10.0；给了木牌尺寸且没填时自动适配 |
| letter_spacing_mm | float | 否 | 0.5 |
| font_path | string | 否 | 缺省使用内置字体 |
| work_area_width_mm / work_area_height_mm | float | 否 | 见下方「work_area_width_mm / work_area_height_mm」详述 |
| engrave_route | string | 否 | 见下方「engrave_route」详述 |
| shapes | array | 否 | 见下方「shapes」详述 |
| border | object | 否 | r44 沿木牌边缘的边框（只描边）：`shape` `rect`（默认）/ `rounded` / `circle` / `ellipse`，`style` `single`（默认）/ `double`，`inset_mm`（外圈离木牌边缘，默认 3）、`gap_mm`（双线间距，默认 1.5）、`corner_radius_mm`（圆角，默认外圈短边的 12%）。矩形类要同时给木牌宽高，圆形给一边即可（取短边）。文字自动适配进最里圈再留 `safe_margin_mm` 的区域（圆 / 椭圆边框按椭圆区域适配，圆角边框避开圆角）；放不下 400 `…放不进边框里面…` |
| text_box | object | 否 | r44 文字区域 `{x_mm, y_mm, width_mm, height_mm}`（坐标同 `shapes`，必须在木牌内，否则 400 `text_box 超出了木牌范围`）：文字以它为中心自动适配（给图形留位置时用），优先于边框 / 整块木牌 |
| text_weld | bool | 否 | r44 字形焊接，默认 `true`：规划前把字形轮廓按非零环绕取并集（对齐 LightBurn “Weld”），笔画交叠或字与字相连的字体不在交叠处多刻 / 多切一道线；填满区域本来就按非零环绕，焊接前后相同。`false` 关闭 |
| machine_motion | object | 否 | 2026-11-16 按加速度估算工时：键名与 §3.3 `machine_limits` 相同——`x_accel_mm_s2`、`y_accel_mm_s2`（0 ~ 100000，只给一个时两轴同值）、`x_max_rate_mm_per_min`、`y_max_rate_mm_per_min`（G0 按两轴较大者走，再按方向逐轴封顶）、`junction_deviation_mm`（默认 0.01）；全部可省略，缺省按 1000 mm/s²。自动过扫描缺省时也取两轴加速度较小者。非数字或越界 400 |
| manual_params | object | 否 | n73：这一次临时指定的 `{power_percent 1~100, feed_rate 100~6000 整数 mm/min, passes 1~5 整数}`，各项可缺省；覆盖材料库推荐或已采用的调参建议，不改材料库；有未知字段或越界 400。图片预览（`/api/workflow` preview）与画板预览同样接受 |
| draft / replace_draft_id | bool / string | 否 | 草稿预览与原子替换旧草稿，语义与错误码同 §3.6 `preview`（默认 `draft=false`，不传时行为与既有完全一致；响应带统一 `display_name`，文字取前 20 字去控制字符，空文字有图形/外框时给 `"图形作品"`/`"外框作品"`） |
| 连接字段 | 见 §1.5 | 否 | 只记录 |

- **fill_options（默认）**：
  - 只对 `fill` / `hatch` 有效。
  - 过扫描让扫描线越出笔画：放进木牌时两侧留边至少为过扫描距离；`lower_left` 且没给木牌时激光头在过扫描范围的左下角（`frame_mm.min_x` = 过扫描距离），运动不往起点负方向越界。
  - 2026-11-16 对齐 LightBurn Fill 模式，全部可省略：`grouping`（`all` 默认，每行横穿所有图形、图形之间 `G1 S0` 匀速滑过 / `individual` 一块块蛇形扫完 / `contour` 沿轮廓填：从边往里每隔一个线距走一圈，放不下一圈的窄处沿中线走一道，没有扫描线，所以扫描角度、交叉、双向、过扫描与扫描偏移都不起作用、也不留过扫描的边，最外圈就是边，填满的文字与图形不再另外描边（没填的图形与边框照旧描；外框切割任务不能用，400）；图形太复杂算不过来时 400 并提示换“一次填完” / `auto` 把前三种各规划一遍、按 `machine_motion` 估整件单遍用时，自动用最短的，相同取靠前的；排线刻法（`text_fill=hatch`）、外框切割或开了 `cross_hatch` 时不考虑 `contour`，`contour` 太复杂时跳过它；排版位置与 `all` 一致。2026-12-25）、`angle_deg`（扫描角度，按机器视角逆时针，0 横扫，±360 内）、`cross_hatch`（再转 90° 扫一遍，默认 false）、`bidirectional`（默认 true；false 时回程不出光）、
  - `overscan_mm`（每行两头关光多走的距离；省略、null 或 `"auto"` 按 v²/(2a) 自动、取 0.1 mm 整、限 1 ~ 20；数字 0 ~ 20，0 关闭）、`acceleration_mm_s2`（自动过扫描用，默认 1000）、`scan_offset_mm`（双向扫描错位补偿 ±2，每行逆着行进方向挪一半）、`scan_offset_table`（2026-11-16 对齐 LightBurn Scanning Offset Adjustment：`[[速度 mm/min, 偏移 mm], …]`，1 ~ 32 行，速度 > 0 且不重复、偏移 ±2，可乱序（按速度排好），按本次加工速度线性插值、低于首行 / 高于末行取端点值，给了就覆盖 `scan_offset_mm`；省略、null 或空数组不用表）；
  - 越界或类型不对 400
- **cut_options（默认）**：
  - 外框切割质量（2026-11-16 对齐 LightBurn Line 模式 / Cut 设置，融合技术书 r36），只用于切割（`laser_mode` / `engraving_mode` 为 `cut`），全部可省略、默认全关（不传与传 `{}` 的 G-code 完全相同）；雕刻任务带了生效的设置 400。
  - `kerf_mm`（切缝补偿 ±2 mm，正值往外、负值往里，内孔自动反向，零件保持设计尺寸；按非零环绕先把重叠笔画合并，内缩时消失的小图形丢掉、全部消失 400，轮廓数变化写进回显 `note`）、`tab_count`（每个闭合图形的桥位个数 0 ~ 100 的整数）或 `tab_spacing_mm`（每隔多少 mm 一个，1 ~ 1000，至少 1 个；与 `tab_count` 二选一，都填 400）、`tab_width_mm`（默认 0.5，0.05 ~ 10；桥位沿周长均匀分布、第一个离起刀点半个间距，总宽不超过周长一半，放不下的图形不加）、`tabs_skip_inner`（默认 true，被别的图形包着的内部图形不加桥位）、`lead_in_mm` / `lead_out_mm`（0 ~ 10，总在废料一侧：外轮廓在外、内孔在孔里；会碰到任何轮廓或落到零件一侧的那一条不加）、`lead_angle_deg`（1 ~ 90，默认 90 = 沿起刀点两边法线的角平分线；越小越贴着起刀边从后方切入）、`overcut_mm`（0 ~ 10，回到起点后沿轮廓多切，最多一圈，落进桥位时停在桥位前）。
  - 桥位是 `G1 … S0` 关光匀速滑过；切缝外扩与引线计入木牌留边（同过扫描），`lower_left` 起点不往负方向越界。
  - 规划阶段的出光长度自检照旧（对补偿后的轮廓），桥位 / 引线 / 过切后处理另行自检（轮廓上走过的长度 = 周长 + 过切，出光总长 = 规划出光 − 桥位 + 引线 + 过切），不符拒绝生成；越界或类型不对 400（中文说明）
- **work_area_width_mm / work_area_height_mm（默认）**：
  - 2026-11-28（技术书 r65 / r68 / r78）：请求显式传入优先；缺省或 `null` 时按连接目标逐轴采用“后端机器档案 `manual_travel` → 记住的固件行程 → 默认 100 mm”；提供或取自记忆记录时均须为 `(0, 2000]` 内的有限数字，非数字、非有限数、`≤ 0` 或 `> 2000` 返回 400；成品超出时 400 `成品约 W × H mm，超出机器幅面…`（2026-11-06；r44 起含图形）。
  - `/api/workflow` 图片预览同样按该规则取值并按 `(0, 2000]` 校验。
  - 此外请求省略 `machine_motion` 或 `fill_options` 扫描偏移时，后端同步按“请求显式 → 后端机器档案（手填运动参数 / 扫描偏移校准）→ 记住的固件运动参数 → 默认（1000 mm/s² / 0）”自动补全，并在 `time_estimate.acceleration_origin`（`"request"|"manual"|"firmware"|"default"`）与 `fill_options.scan_offset_origin` / `scan_options.scan_offset_origin`（`"request"|"machine_profile"|"default"`）回显来源
- **engrave_route（默认）**：
  - 2026-11-17 技术书 r45：`vector` / `image`，缺省按全局开关（§3.10c）。
  - `image` 转图片：文字（一律实心，`text_fill` 的描边 / 排线不生效、结果 `text_fill=fill`）、填满的图形、描边图形与直线（线宽取 0.3 mm 与两倍线距的较大者）按材料线距（`pixel_size_mm`）渲染成黑白位图，网格与版面左下角对齐，再逐行扫描（`write_raster`，过扫描 / 双向 / 扫描偏移取 `fill_options`，偏移的一半不能超过过扫描），整件取 raster 参数；排版、起点、`frame_mm` 与矢量完全相同。
  - 外框切割（`laser_mode=cut`）始终走矢量并在 `route_note` 说明。
  - 结果另含 `engrave_route`（实际路线）、`route_note`（文字刻法被改为实心或切割改走矢量时的说明，否则 null）、`raster`（`{grid_width, grid_height, pixel_size_mm}`，矢量时 null）；位图超过 1600 万像素 400
- **shapes（默认）**：
  - 2026-11-17 技术书 r44 基础图形（`laser_core::shapes`，轮廓按公式生成，曲线弦高误差 0.01 mm），最多 32 个（含边框线）。
  - 坐标 mm、**木牌中心为原点、x 向右、y 向上**。
  - 每项：`kind`（`circle` / `ellipse` / `rect` / `polygon` / `star` / `heart` / `line`），`x_mm` / `y_mm`（中心，默认 0），尺寸 `size_mm`（圆的直径、正多边形 / 星形的外接直径；`heart` 只给一边时宽:高 = 1:0.9）或 `width_mm` + `height_mm`（椭圆、矩形必须两边都有），直线用 `length_mm`（或 `width_mm`）；`rect` 可带 `corner_radius_mm`（超过短边一半按一半）；
  - `polygon` 的 `sides` 3～24（默认 6）、`star` 的 `points` 3～24（默认 5）与 `inner_ratio` 0.1～0.95（默认正星形比例，五角星 0.382）；`rotation_deg` 逆时针；`fill`：`outline`（默认）/ `fill`（也接受布尔），直线不能填满。尺寸 0.5～2000 mm。正多边形、星形第一个角朝上。
  - 图形超出木牌（填满时含过扫描）400 `…超出了木牌…`；与文字墨迹框（外扩 0.2 mm）相交、或填满的图形把文字包在里面 400 `…和文字重叠了…`（只描边的外框围着文字不算）。
  - 有填满的图形时整件取材料库 raster 参数（同 `text_fill=fill`），填满一律按 `pixel_size_mm` 实心线距，扫描设置同 `fill_options`；切割（`laser_mode=cut`）时图形不能填满（400 `切割时图形不能填满`），切缝补偿对每个图形单独做

- 后端按“本次手填 `manual_params` → 这台机器实测 → 通用材料库”取值（r111，详见 §3.13c）生成 G-code 与预览 PNG（运行目录 `generated_assets/`），创建 `source_type="text"` 的 workflow 并冻结快照；
- 命中已登记机器时在 `result.artifacts.param_source`（启用外框切割时同步在 `border_cut_params.param_source`）标明 `{kind:"machine"|"library", machine_name?, source?, updated_at?}`，未命中已登记机器时省略。
- r44 起成功 `result.artifacts` 另含 `shapes`（实际使用的图形，尺寸与默认值已补齐，`fill` 为 `fill` / `outline`）、`shape_count`（含边框线）、`border`、`text_box`、`weld`（`{contours_before, contours_after}`，没有文字或关闭焊接时为 null）；有图形时 `width_mm` / `height_mm` 与 `frame_mm` 是文字与图形合起来的范围，`origin=center` 时激光头仍对准**木牌中心**（不是版面中心）。
- r68 起当有效进给速度超过 `machine_motion` 两轴最大速度中的较小值时，`result.artifacts`（以及 §3.6 图片预览的 `result.artifacts`、§3.7 标定矩阵与测试图案的 `result.warnings` / `result.artifacts.warnings`）另带 `warnings: ["雕刻速度 X mm/min 超过固件最大速度 Y mm/min，固件会自动降速，工时与出光效果会偏离设定"]`，不夹紧或修改原速度。
- 成功 `result` 含 `workflow_id`、`status=preview_ready`、`gcode_file`、`gcode_sha256`、`gcode_lines`、`gcode_bytes`、`image_file`、`font_path`、`material`、`thickness_mm`、`width_mm`、`height_mm`（笔画实际范围）、`font_size_mm`（实际字号）、`text_fill`、`origin`、`origin_note`（开刻前激光头放哪）、`board_width_mm`、`board_height_mm`、`frame_mm:{min_x,max_x,min_y,max_y}`（笔画相对激光头起点的范围，不含过扫描，供走边框）、`glyphs`、`path_optimization`、
- `fill_options`（实际使用的 `{spacing_mm, grouping, grouping_requested, grouping_candidates, angle_deg, cross_hatch, bidirectional, overscan_mm, overscan_auto, scan_offset_mm, scan_offset_source:"fixed"|"table", scan_offset_table}`，`scan_offset_mm` 为实际生效值（用表时为插值结果），`grouping` 为实际填法（`all` / `individual` / `contour`）、`grouping_requested` 为请求的值，`grouping_candidates` 只在请求 `auto` 时有：`[{grouping, estimated_seconds}, …]`，按 all、individual、contour 的顺序列出比较过的填法与单遍秒数（保留 1 位小数，被排除的不列）；实际为 `contour` 时 `overscan_mm`、`scan_offset_mm` 为 0，`overscan_auto`、`cross_hatch` 为 false，只描轮廓时为 null）、
- `cut_options`（切割时回显 `{active, kerf_mm, tab_mode:"off"|"count"|"spacing", tab_count, tab_spacing_mm, tab_width_mm, tabs_skip_inner, lead_in_mm, lead_out_mm, lead_angle_deg, overcut_mm, report:{contours, kerf_contours_before, kerf_contours_after, tabs, tab_gap_mm, contours_without_tabs, lead_ins, lead_outs, leads_skipped, overcut_mm}, note}`，非切割为 null）、`removed_duplicates`、`frame_hull_mm`（出光点凸包，同 §3.2）、
- `time_estimate:{estimated_seconds, estimated_minutes, laser_seconds, non_laser_seconds, model:"acceleration", acceleration_mm_s2:{x,y}, acceleration_source:"machine"|"default"}`（2026-11-16 起按 GRBL 规划器模型估算：梯形加减速、相邻两段按转角偏差公式限速、M3/M4/M5 切换与 G4 处停住；图片、画板、导入 G-code 与标定网格的 `time_estimate` 同样如此，都接受 `machine_motion`）与 §1.4 的 `web`（§3.6 图片与导入 G-code 预览同样在 `artifacts` 附带 `gcode_lines` 与 `gcode_bytes`）。
材料安全门：后端调用 `laser_core::safety::evaluate_material`；PVC、聚氯乙烯及明确危险材料返回 400 `material_safety_blocked`，仅写“塑料”等成分不明描述时同样返回 400 并要求澄清。MCP 工具 `laser_workflow_tool preview`（带 `text`，r44 起带 `shapes` 或 `border` 也算）转发到本路由。

### 3.5 `/api/text-task/send`

白名单字段，其余全部丢弃：

| 字段 | 说明 |
|---|---|
| workflow_id | 必填 |
| confirmed | bool，默认 false；HTTP 层校验，缺失或为 false 时 400 `请确认发送安全选项 (confirmed=true)` |
| connection_mode | 规则同 §3.3 |
| run_in_background、wait_for_response | 默认 true |
| serial 时 | `port \| serial_port`、`baudrate` |
| network 时 | `network_host`（默认 ""）、`network_http_port`、`network_telnet_port`、`network_timeout`；`network_transport` 强制 `telnet` |

确认请求只需提交 `workflow_id` 与 `confirmed=true`（以及本表允许的连接参数）；客户端不提交快照 SHA。服务端加载该 workflow 的 `confirmation_snapshot`，重新计算当前 G-code 文件 SHA-256，并按 §3.6 的门禁顺序校验；任一不一致均拒绝发送。本路由与 `/api/workflow confirm_send` 等价。

### 3.6 `/api/workflow`

`action` 默认 `status`；`workflow_id`。支持的 action：

| action | 说明 | 失败 |
|---|---|---|
| `preview` / `plan` / `create` | 见下方「`preview` / `plan` / `create`」详述 | 见下方「`preview` / `plan` / `create`」详述 |
| `status` | 见下方「`status`」详述 | 400 / 404 `未找到 workflow` |
| `recent` | 见下方「`recent`」详述 | 400 `invalid_recent_filter` |
| `confirm_send` / `send` | 见下方「`confirm_send` / `send`」详述 | 400 / 404 / 409 / 503 |
| `frame` | 见下方「`frame`」详述 | 400 / 404 / 409 |
| `resume` | 见下方「`resume`」详述 | 400 / 404 / 409 / 503 |
| `cancel` | 置取消并走取消序列；不承诺物理停机。有活动发送或启动预约时一律放行；无活动发送且记录（含标定矩阵）已 `completed` 时拒绝 400 `workflow_completed`，保留 completed 与逐行确认记录，提示如设备仍在运动请走急停（2026-11-05） | 400 / 404 |

- **`preview` / `plan` / `create`（说明）**：
  - （注：HTTP 直接传 `workflow_id` 撞上在途或已有记录时仍一律返回 409 `device_busy`/`workflow_id_conflict`，绝不放开原地覆盖。MCP 的 `laser_workflow_tool(action=preview)` 会丢弃传入的旧编号并生成新记录；含刀路产物时由服务端冻结真实 64 位 `gcode_sha256`）新记录含 `origin`（2026-11-06：发起方 `CallerContext::label`——`desktop` / `voice` / `mcp_bridge` / `gateway` / `lan` / `loopback` 等，服务端填写，请求自带的 `_origin` 被丢弃；画板预览与采用反馈建议生成的新预览同样记录）、`draft`（布尔，默认 `false`）与统一展示名 `display_name`（文字取前 20 字去控制字符；图片与 G 码剥离目录路径及存盘 `<unix>_<sha10>_` 前缀取原文件名、去控制字符、拒绝 `.`/`..`、限 48 字；画板取请求 `name` 清洗限 48 字，缺省 `"画板作品"`；名字永不参与路径拼接）。
  - 支持可选草稿参数 `draft: true` 与 `replace_draft_id`（仅 `draft=true` 时允许，否则 400 `draft_required`；非布尔 `draft` 400 `invalid_draft_param`；非法 `replace_draft_id` 400 `invalid_replace_draft_id`）：替换始终分配**新** `workflow_id`（响应附 `replaced_draft_id`），在双分片锁（升序防死锁）与存储层单事务内校验旧记录处于 `preview_ready`、`draft=true` 且不在启动/发送中后原子插新删旧；
  - 旧记录在启动/发送中返回 409 `device_busy`，已转正/非草稿/非 `preview_ready`/标定记录返回 409 `workflow_id_conflict`，不存在或已被并发替换返回 404 `draft_not_found`，失败自动清理本次刚生成的孤儿文件；
  - 替换成功后在锁外通过独立只读连接（合并单遍扫描，不占写锁也不阻塞取消/急停）清理旧草稿登记在 `generated_assets/` 内、非内容寻址/上传缓存（保留 `img-src-*`/`img-pv-*`/`draw-src-*`/`draw-up-*`/`card-up-*` 与上传原图/原 G 码）且不再被任何存活 workflow/calibration 引用的文件。
  - 过期与超额未发送草稿清理覆盖 `preview_ready` 以及从未发送（无 `send_result`）的 `cancelled` 草稿（均要求 `draft=true`，默认 TTL 24 小时、保留上限 30 条，SQLite 通过 v29 草稿部分索引 `workflows_draft_updated` 仅扫草稿行），按 10 分钟周期限频执行并在新建草稿超出上限时立即触发（同时提供 `ApiService::prune_expired_drafts` 供启动清理）。
  - `source_type=text` 时等价于 §3.4；
  - `source_type=image` 需要 `image_file`（已上传文件名，位于预览白名单目录）或 r77 新增的 `image: "latest_upload"`（仅解析运行目录 `uploads/` 中最近 30 分钟内普通图片文件，拒绝符号链接与任意路径；未上传返回 400 `no_uploaded_image`、超时返回 400 `uploaded_image_expired`、非 `latest_upload` 返回 400 `invalid_image_source`；成功在 `artifacts.uploaded_image` 返回 `{file, display_name, uploaded_at, age_seconds, uploaded_ago}`）、`material`、`thickness_mm`（默认 3.0），可选（2026-11-06）`width_mm` / `height_mm`（成品尺寸，只给一边按原图比例，两边都给按比例放进该框）、`pixel_size_mm`（默认取材料库 raster 参数，0.05～1）、
  - `line_interval_scale`（2026-11-16 技术书 r41：行间距 = 材料推荐 `pixel_size_mm` × 倍数，0.5～3，与 `pixel_size_mm` 只能给一个；给了才在产物里回显同名字段；前端质量预设快速 / 均衡 / 精细用 1.5 / 不提交 / 0.8，直通时不提交）、`image_mode`（`auto` 默认：中间灰度占比 >20% 按 Floyd–Steinberg 抖动，否则 Otsu 阈值；`dither`（Floyd–Steinberg）/ `threshold`；2026-11-16 技术书 r38 对齐 LightBurn Image Mode 另增 `jarvis`（Jarvis–Judice–Ninke，照片推荐）/ `stucki` / `atkinson` / `ordered`（8×8 Bayer）/ `halftone`（每格平均灰度画面积对应的圆点）/ `newsprint`（逐像素网点，固定 45°、4 像素网格）/ `sketch`（Sobel 高通，只刻明暗交界）/ `grayscale`（变功率））、`threshold`（0～255，仅阈值模式）、`work_area_width_mm` / `work_area_height_mm`（默认 100）。
  - r38 可选项（缺省即旧行为）：`negative`（布尔，重采样后反相，透明背景反相后同样出光）、`pass_through`（布尔，直通：不重采样、网格即原图像素，行间距 = 成品宽度 ÷ 原图像素宽，须在 0.05～1 mm）、`dot_width_mm`（点宽补偿，≥0 且须小于实际行间距，每段出光两端各缩短一半）、`halftone_cell_mm`（网点网格 mm）或 `halftone_lpi`（每英寸网格数 2.54～508，二者只能给一个；都不给取 max(25.4/50, 4×行间距)，网格须在 2 个像素～10 mm）、`halftone_angle_deg`（-90～90，默认 45）、`gray_levels`（灰度级数 2～64，默认 16，含纯白不出光一级）、`gray_min_power_percent`（灰度最小功率 0～100%，默认 0，须小于本次功率；最黑一级 = 本次功率 `actual_params.laser_max_power`，其余级线性分布，同功率像素合并一段、S 值不超过本次功率）、
  - `midtone_gamma`（中间调 0.4～2.5，默认 1 不调整；在重采样与反相之后按 `255×(v/255)^gamma` 调整，大于 1 中间调更深、多出光，对所有转换方式生效，融合技术书 r107；r111 起图片预览按 `purpose=photo` 叠加这台机器的实测参数——优先机器 `photo`、没有再回退 `raster`，命中已登记机器时在 `artifacts.param_source` 标明来源；中间调按“请求显式 `midtone_gamma` → 这台机器 `photo.midtone_gamma` → 默认 `1.0`”取值，同时回显 `artifacts.midtone_gamma` 与 `artifacts.midtone_gamma_source:"machine"|"request"|"default"`，实际生效的最终 `midtone_gamma` 进入光栅 Stage 2 缓存键 `midtone_gamma_bits`，修改机器中间调后不会命中旧缓存）。
  - 误差扩散类转换（`dither` / `jarvis` / `stucki` / `atkinson`）2026-12-13 起一律蛇形扫描（奇数行从右往左、扩散核镜像），同一张图与旧版本的点阵不再逐点相同。
  - 抖动、网点与 `grayscale` 会把近白像素（灰度 246～255，按反相之后、中间调之前判断）当纯白不出光，免得照片白底刻出杂点、每行扫满整幅；`threshold`、`sketch` 与 `pass_through` 不处理，245 及以下的浅灰底仍按灰度出光。
  - 2026-11-17（技术书 r45）起可选 `fill_options` 的扫描子集（键同 §3.2 / §3.4 的 `fill_options`）：`overscan_mm`（省略或 `auto` 按速度与加速度自动算，下限 1 mm，此前固定 1 mm）、`acceleration_mm_s2`、`bidirectional`（默认 true；false 时只单向出光）、`scan_offset_mm` / `scan_offset_table`（双向扫描偏移，蛇形扫描时每行出光逆着行进方向挪一半；行首行尾的关光滑行夹在幅面内，图片占满行程宽度时最多缩短偏移的一半，不写负坐标；偏移的一半不能超过过扫描，否则 400），没写的键取材料库光栅条目随材料保存的值；
  - 结果另含 `scan_options:{overscan_mm, overscan_auto, bidirectional, scan_offset_mm, scan_offset_table, from_material}`，`frame_mm.max_x` = 宽 + 2 × 实际过扫描。
  - 透明像素按白色不出光；都没给尺寸时按像素间距换算原图，超出幅面（宽度另留两侧各 1 mm 过扫描）自动等比缩小并返回 `auto_fitted=true` 与 `fit_note`，显式尺寸超出直接 400。
  - 产物另含 `gcode_lines`（非空行数）、`gcode_bytes`（文件字节数，延迟物化冻结后补齐）、`gcode_materializing`（仅显式 `defer_gcode=true` 光栅预览返回 `true`，默认同步路径不返回）、`pixel_size_mm`（实际行间距，直通时为推算值）、`image_mode`、`threshold`、`auto_fitted`、`negative`、`pass_through`、`dot_width_mm`、`compact_modal`（仅显式 `compact_modal=true` 时回显 `true`，实验性紧缩模态 v2，**待真机实测评估**；默认 `false` 不改变既有逐字节输出）。
  - 图片光栅预览亦接受可选 `defer_gcode`（布尔，API 默认 `false`，工作台图片预览除轮廓模式外固定传 `true`；为 `true` 时后台有界池异步落盘 `.gcode` 并在 `confirm_send`/`frame`/`resume`/严格模式审批/两点对位/`/preview` 下载前强制阻塞等待冻结再重算物理 SHA-256，等待失败的错误码见本节表后说明）、`compact_modal`（布尔，默认 `false`）、
  - `origin`（2026-12-25 r145：对刀起点，`"lower_left"` 默认［省略 / `null` / 空串与改动前逐字节一致，不跟随全局文字起点］或 `"center"`［激光头对准用户看到的图片正中心，不含过扫描滑行区；光栅二值/灰度、轮廓、直通与 `defer_gcode` 延迟落盘全支持，开头写 `G92 X<中心X> Y<中心Y> Z0`，多遍遍间与结束前关光回到起点；`artifacts.origin`、`origin_note`、`frame_mm`（`center` 为 `[-w/2, +w/2] × [-h/2, +h/2]` 不含过扫描）与 `frame_hull_mm` 均以激光头起点为零点；老记录缺失 `origin` 按 `"lower_left"` 读］；非法值或非字符串返回 400）与 `midtone_gamma`（实际所用中间调，默认 1），网点模式另含 `halftone_cell_mm` / `halftone_lpi` / `halftone_angle_deg`，灰度模式另含 `gray_levels` / `gray_min_power` / `gray_max_power`（S 值，1000 标尺）/ `gray_min_power_percent`；
  - 预览图为实际雕刻的黑白网格（灰度模式按级显示深浅）；
  - `source_type=gcode` 需要 `gcode_file`（传 `origin="center"` 返回 400 明确拒绝，上传 G-code 起点由文件本身决定；r96 ①：用户上传 G-code 工作流含 `M7`/`M8` 时不因固件气泵能力阻断，若固件为 `Unknown`/`Absent` 或引脚指令不匹配，在 `artifacts.air_assist_notice`、`confirmation_snapshot.air_assist_notice` 与顶层 `air_assist_notice` 返回提示文案如 `"文件含气泵指令 M8，固件未报告气泵"`）；
  - 预览图与产物 `width_mm` / `height_mm` 由 `laser_core::gcode::preview_toolpath` 解析（2026-11-16 技术书 r41：跟踪模态 G0/G1/G2/G3、G90/G91、G20/G21、`G92`；XY 平面的 G2/G3 按 0.02 mm 弦高、每段 ≤10° 拆成折线，支持 `I/J`、`R`（负值取大于 180° 的弧）、顺 / 逆时针与整圆；单弧 ≤360 段、整份文件拆分点 ≤400 000，超出或半径无效、G18/G19 平面的弧只画首尾连线；`G53/G28/G30/G10` 行在预览里跳过。只影响画图与尺寸显示，发送前的范围复核仍用 `motion_extents`；两点对位生成的新刀路同样走这里）。生成产物、创建记录并冻结快照
- **`preview` / `plan` / `create`（失败）**：
  - 400 `invalid_draft_param` / `invalid_replace_draft_id` / `draft_required` / `未指定图片素材路径` / `找不到指定的素材图片文件` / `no_uploaded_image` / `uploaded_image_expired` / `invalid_image_source` / `未指定 G-code 刀路路径` / `找不到指定的 G-code 刀路文件` / `图片尺寸为0` / `成品尺寸 … 超出机器幅面` / `image_mode 只能是 …` / `negative 必须是 true 或 false`（`pass_through` 同）/ `dot_width_mm 不能为负数` / `dot_width_mm（点宽补偿）必须小于行间距 …` / `halftone_cell_mm 与 halftone_lpi 只能给一个` / `halftone_lpi 必须在 2.54 ~ 508 之间` / `网点网格须在 2 个像素 … ~ 10 mm 之间` / `halftone_angle_deg 必须在 -90 ~ 90 度之间` / `gray_levels 必须是 2 ~ 64 的整数` / `gray_min_power_percent …` / `直通模式的行间距 … 须在 0.05 ~ 1 mm 之间` / `pixel_size_mm 与 line_interval_scale 只能给一个` / `line_interval_scale（行间距倍数）须在 0.5 ~ 3 之间`；
  - 404 `draft_not_found`；409 `device_busy` / `workflow_id_conflict`
- **`status`（说明）**：
  - 返回记录（补齐 `display_name`）并叠加内存中的实时 `send_result`（`running, total_lines, lines_sent, target, phase, error, warnings?, progress_percent, estimated_total_seconds, remaining_seconds, remaining_text`）；
  - r77 起基于已校准的 `time_estimate.estimated_seconds` 与实时进度计算预计剩余秒数 `remaining_seconds` 与中文 `remaining_text`（估算或进度缺失时返回 `null` / `"未知"`，绝不编造；暂停时标明已暂停，终态 `completed` 剩余 0 秒）；
  - 2026-12-26（r147）起传可选 `launch_id` 时同步返回 `launch` 对象（`{launch_id, state, voided, record_id, approval_id, target, error, error_code, terminal_status, send_result}`，`state` 为 `unknown`/`materializing`/`waiting_approval`/`connecting`/`started`/`rejected`/`voided`/`finished`/`indeterminate`，本代次登记缺失时按 `workflow_id` 对照持久 `send_result.launch_id` 核对，不传时行为不变；该编号已确认结束，或记录已是 `completed`/`failed` 时，不再用收尾中的实时进度把顶层状态盖回 `sending`）。
  - 省略 `workflow_id` 时**不解析任何筛选或 `limit` 字段**（未知字段与旧工具参数如 `origin:"center"`、`status:"running"`、`limit:"10"` 一律忽略），固定返回最近 50 条非草稿记录、实时进度与中文 `speech` 摘要（r86 / r87：存在 `failed` + `send_result.phase="result_unknown"` 时开头提示有任务结果未知待确认，可续雕的 `cancelled` 标明 `可以从断点继续（resume）`，不可续雕标明 `不可继续走边框或发送`；`wf-…` 编号仅置于末尾 `（workflow_id：…，仅供调用工具，不要念出来）` 附注）
- **`recent`（说明）**：
  - 返回最近记录列表（每条均带 `display_name` 并叠加实时 `send_result`）、`limit`、`has_more` 与 `speech`。
  - **默认不返回未发送过的草稿（`draft=true`）**，非草稿老记录（无 `draft` 字段）照旧返回并自动补算 `display_name`。
  - 为避免与既有工具字段撞名，`origin`、`status`、`source_type` 一律忽略；
  - 可选参数：`limit`（1～200 整数，默认 50；传了越界或非整数等非法值一律回退默认 50、不报错）、`include_drafts`（布尔，默认 `false`）、`status_filter`（字符串或字符串数组，支持 `preview_ready`/`sending`/`completed`/`cancelled`/`failed`，`"all"` 或空串表示不筛）、`origin_filter`（字符串或字符串数组，支持 `desktop`/`loopback`/`lan`/`voice`/`mcp_bridge`/`gateway`/`approval` 以及别名 `xiaozhi`/`ai` 等价于 `["voice","mcp_bridge","gateway"]`）、`source_filter`（字符串或字符串数组，支持 `text`/`image`/`gcode`/`draw`）；
  - 其余非法筛选返回 400 `invalid_recent_filter`。`speech` 规则不变（r86 / r87）
- **`confirm_send` / `send`（说明）**：
  - 必须 `confirmed=true`；不接受请求自带的 `start_from_line`（400 `resume_line_not_allowed`）；可选 `launch_id`（2026-12-26 r147，格式 `lnch-<generation>-<nonce>`，详见 §3.11d；不带时旧调用行为不变）；
  - 可选 `require_dry_run: true`（2026-12-26：前端空跑确认框写“激光不会亮”时携带，建连前与建连锁存 `DryRunTransport` 后、发第一行之前均复核空跑仍开启，空跑已关或到期返回 400 `dry_run_required_but_disabled` 且不向设备发送任何指令，不带时行为与原有一致）；
  - 门禁顺序：记录存在 → 状态可发送（`sending/completed/failed/cancelled` 拒绝，`workflow_not_sendable`）→ 必须具备冻结 64 位 SHA-256 的有效快照（缺 SHA 的老数据一并拒绝，`confirmation_snapshot_missing`/`send_gate_rejected`）→ **持单 workflow 分片锁与启动预约复核记录存在且可发送，若为草稿则原子转正（`draft=false`、`promoted_at`）并挂上 RAII 回滚守卫后继续**（若后续在发送线程真正启动前发生任何失败［如 SHA 不符、机器绑定不符、设备连不上、行程/气泵/行校验拒发等］，在释放启动预约前于分片锁内自动恢复 `draft=true` 并清除 `promoted_at`；
  - 仅当发送线程真正启动或严格模式返回 202 `approval_required` 等待桌面审批时保持转正，待批文件继续受保护且审批被拒/过期后不恢复；转正及回滚窗口期间任何并发草稿替换或再次开刻均被 409 `device_busy` 拒绝，若草稿在进入锁前已被替换则返回 404 绝不误刻新草稿）→ 物理文件 SHA-256 重算一致（`send_gate_rejected`）→ 机器绑定复核（预览用了机器专属数据时按本次发送目标解析机器，同一 `machine_id` 放行，不一致返回 409 `preview_machine_mismatch`）→ 设备连接（开连接即入活动任务表）、
  - 握手、`$CD`、物理二次 SHA-256 与行程复核、**气泵能力实时复核**（r95 / r96 ①：按 `workflow_air_gate_policy` 判断工作流来源——画板生成 `source_type=draw` 及画板两点对位派生的刀路含 `M7`/`M8` 时，在行程复核之后、`$X` 解锁前核对当场 `$CD` 能力，非 `Present` 或指令不符返回 400 `air_assist_unavailable` 并提示“请重新做一次连接检查，或把该层气泵关掉”；用户上传 `source_type=gcode` 工作流照旧放行，不符时在严格模式审批摘要与 `send_result.air_assist_notice` 给出提示）、预检、行校验（§1 增补：拒绝未配对或嵌套圆括号注释、控制字符（含注释内的单独 `\r`、`0x7F`）、块删除符 `/` 与行内 `%`，以及任何 `$` 系统指令与 `[ESP...]`，均为 400 `gcode_line_invalid`）→ 同设备无在途作业（409 `device_busy`；宿主退出时 503 `host_shutting_down`）。
  - 通过后后台逐行发送，响应 `status=sending` 与 `send_result`（空跑模式开启时将功率改写为 `S0` 并限速，但原样保留 `M7`/`M8`/`M9` 气泵开关，r95 ④）。
  - 可带 `offline_sd=true`（或 `send_mode=sd_offline`）走 SD 脱机模式（仅网口；固件不返回文件哈希时不执行 `$SD/Run`，任务记为 failed，2026-10-14）；SD 脱机上传端口取 `network_http_port`，其次 `http_port`，都缺省时为 80，给出的值必须是 1..=65535 的整数，否则在连接设备前返回 400 `sd_http_port_invalid`，不截断、不回落到 80（2026-11-05）
- **`frame`（说明）**：
  - 按预览走边框（2026-11-18，技术书 r51；r78 同步走边框形状）：必须 `workflow_id` 与 `confirmed=true`（缺确认 400 `confirmation_required`）；带非 0 `power` 400 `framing_light_not_allowed`。
  - 门禁：记录存在（404 `workflow_not_found`）→ 状态可发送（同 `confirm_send`，`workflow_not_sendable`；对 `draft=true` 草稿照常可用且**不会让草稿提前转正**，两点对位 `/api/registration/preview` 与反馈采纳 `/api/feedback/accept` 同样对草稿可用且不提前转正原草稿）→ 物理刀路 SHA-256 重算一致（`send_gate_rejected`）→ 记录有有效 `artifacts.frame_mm`（否则 400 `framing_not_available`，如导入 G-code）。
  - 范围只取预览冻结的 `frame_mm`（以及全局 `laser_framing_shape == "hull"` 时取服务端冻结的 `artifacts.frame_hull_mm`，缺失或校验未过自动回落为外接矩形），请求自带的 `min_*` / `max_*` / `outline` / `feed_rate` 一概不用；
  - 服务端固定 `relative_to_head=true`、`power=0`、`feed_rate=2000` 后交给 §3.13 `/api/device/framing` 同一套处理（参数校验、R3 授权、语音授权、设备占用、Idle 预检、活动作业 `framing-…`）。
  - 严格模式下按走边框（`ApprovalKind::Framing`）建审批（含生效 `outline`），批准后按冻结的范围重放 `/api/device/framing`。
  - 成功 `result` 在走边框结果上加 `workflow_id`、`framing_shape`（`"box"|"hull"`）、`next_actions`、`hint`；不改记录状态，可再走或接着 `confirm_send`。
  - 内置语音（`laser_host::voice_tool_call`）不等走完：边框一开始走（出现新的活动作业 `framing-…`）就回话，走边框在后台照常执行，用户途中可暂停 / 继续 / 停止（§3.13，2026-11-18 r52）。
  - 走边框途中由语音 / 小智 / 网关对一份 workflow 调 `cancel`，且唯一的活动作业是还没在停止的走边框、这份 workflow 存在且在等待发送（不在启动或发送中）：停的是走边框（同 `stop_framing`），预览保留，响应 `detail.framing_stopped`；界面、空编号、正在启动或发送的任务照常取消。
  - 内置语音放弃等待（20 秒内没开始）后同一次请求不再开始，409 `short_job_abandoned`。
  - 门禁另含材料安全复核（400 `material_safety_blocked`，同 `confirm_send`）；`power: null` 视为没给
- **`resume`（说明）**：
  - 可选 `launch_id`（r147，详见 §3.11d）与 `require_dry_run: true`。
  - 仅在停机记录拥有设备直接证实的执行边界（`resume_boundary_source="device_hold_ln"` 且 `lines_completed==resumable_from_line>0`，由 `use_line_numbers: true` 加顺序 `N` 行号后经 `Hold:0\|Ln:K` 确认 `K-1`，禁止裸用入队 ACK `lines_sent` 或缓冲估算）且 `can_resume=true` 时才可续传（进度不能证实时取消后 `can_resume=false`、拒绝续雕）；
  - r112 起空跑模式下产生的断点在 `send_result` 记录 `dry_run=true`，当空跑关闭或到期时，对外 `status`/`recent`/SSE 投影 `can_resume=false` 并附 `resume_blocked_code="resume_from_dry_run_blocked"` 与 `resume_blocked_reason="这个断点是空跑时记的，请从头重新发送"`，`action=resume` 返回 400 `resume_from_dry_run_blocked` 且不连接设备；
  - 空跑仍开启时才允许按空跑续雕（锁存 `DryRunTransport`，全行 `S0`）；丢弃客户端自报 `_origin_mpos`/`_artifacts`/`_require_dry_run`；
  - 要求 `confirmed=true`、**结构化规范连接目标（兼容 `127.0.0.1:23`、`tcp://127.0.0.1:23`、`COM3@115200`、`serial:COM3:115200` 等价写法）与原任务一致**、快照与物理刀路 SHA-256 在 `$X` 解锁前校验一致、记录未全量完成，且非 SD 脱机模式（`mode=sd_offline`、缺/异目标/缺断点/缺安全来源/缺协调 `MPos` 返回 400 `workflow_not_resumable`）。
  - 设备明确处于无物理报警引脚阻断的 `<Alarm>` 时才经 `verify_job_ready_for_resume_cancellable` 发送 `$X` 解锁（`Unknown` 禁止自动解锁）；
  - 续发前按首轮开工记录的 `origin_mpos` 与当前 `MPos` 重建 `0x18` 清空的 `G92` 坐标偏移（依赖 `G92`/`G91` 物理锚点却缺 `origin_mpos` 或 `current_mpos` 时阻断），在 `M5 S0` 下 `G0` 预定位至断点坐标并恢复 `F`/`M3`/`M4`/`G90`/`G91`、气泵模态（追踪 `M7`/`M8`/`M9`：断点落在开气泵层内时在回到断点恢复进给后、出光前补发 `M7`/`M8`，落在关气泵层内则确保 `M9`，r95 ②）及首条切割行的模态 `S`，不篡改原刀路计数（2026-11-18）

严格模式（`MOSS_FUSION_STRICT=true`，§5 桌面会话）下，`confirm_send` / `send` / `resume` 在上述门禁之后、连接设备之前追加授权检查：桌面会话照常执行；小智桥接 / 局域网 / 网关返回 202 `result.status="approval_required"`，记录状态不变；本机回环无会话返回 403 `strict_mode_blocked`。标定矩阵发送（§3.8）与文字任务发送（§3.5）相同。

`defer_gcode=true` 的预览在后台落盘冻结前被等待时（`confirm_send` / `send`、`resume`、`frame`、严格模式审批、两点对位与 `/preview` 下载），等待失败另返回：409 `gcode_materialization_cancelled`（被同一发起方、同一机器、同一素材生成更晚的预览取代；被取代的预览生成时照常返回 200，到这一步才报错）、500 `gcode_materialization_failed`（后台写文件失败）、504 `gcode_materialization_timeout`（60 秒内未落盘）。三者都不连接设备，重新生成预览即可。

未知 action → 400 `未知 workflow action`。`update`、`feedback`、`regenerate` 不是 workflow action：反馈调参与重生成是独立 MCP 工具。响应经 §1.4。

### 3.11b 急停作废之前的请求：`estop_pressed`（2026-12-24，技术书 r137）

- 请求收到之后、启动之前，目标设备按过急停（或有人发过没说明目标的急停）时，不连接设备并返回 409，`result` 为“已按急停，本次未发送，请重新确认”，`detail.error_code` 为 `estop_pressed`。
- 适用于 `/api/workflow` 的 `confirm_send` / `send` / `resume` / `frame`、`/api/text-task/send`、`/api/material-lab/send`、`/api/device/framing`、`/api/device/pointer-fire`、`/api/device/link-check`，以及 `/v1/approvals/{id}/approve`（此时审批保持 `pending`，`detail.approval` 带回当前审批）。
- `/api/safe-action` 的运动、解锁、提高倍率与继续走边框同样拒绝，沿用该接口的格式：HTTP 400、`detail` 为字符串 `estop_pressed`。重新提交即按新请求处理，不需要等待。
- 启动之后才按的急停仍是原来的 `workflow_cancelled` / `framing_cancelled` 等。

### 3.11c 测试标签收紧门禁：`dry_run_required` / `bench_readonly_blocked` / `bench_approval_not_supported` / `bench_tag_invalid`（2026-12-25，技术书 r140）

- 请求头 `X-Moss-Bench` 由 `routes.rs` 与 `server.rs` 共用 `parse_bench_header` 解析，**只收紧、绝不授予任何权限**，不带该头的正常请求行为完全不变。
- 命中以下会让机器运动、出光或发送指令的入口时：`/api/workflow`（`confirm_send` / `send` / `resume` / `frame`）、`/api/text-task/send`、`/api/material-lab/send`、`/api/device/framing`、`/api/device/pointer-fire`、`/api/device/link-check`、`/api/safe-action`（除只读 `status`、急停/软复位、`pause`/`stop_framing`、`laser_off` 及 `dry_run=true` 计划预览外的全部动作），以及 `/v1/approvals/{id}/approve`（激光类审批，拒绝时不消耗审批并在 `detail.approval` 带回当前审批）：

- **`X-Moss-Bench: dryrun`**：
  - 要求空跑模式在入口与建连锁存 `DryRunTransport` 后均处于已开启/已锁存状态（`DeviceTransport::is_dry_run_latched`，默认 `false`）；未开启、满 60 分钟到期或建连间隙关闭时拒绝，返回 HTTP **409**、`detail.error_code = "dry_run_required"`，零字节发往设备（运行中活动任务上的实时倍率与继续走边框同样复核原任务句柄已锁存空跑策略）。
  - 后端在 `GET /api/system/info` 与 `POST /api/settings` 中返回 `laser_bench_run_lease: true`，供 L2 空跑脚本与统一命令 `scripts/ai-test.mjs` 拒连不带后端强制门禁的旧版 MOSS。
- **`X-Moss-Bench: readonly`**：无论空跑开关是否开启一律拒绝，返回 HTTP **409**、`detail.error_code = "bench_readonly_blocked"`，零字节发往设备。
- **严格模式不创建审批**：携带 `X-Moss-Bench` 头且在严格模式下会触发桌面审批的运动/发送请求（如已配对局域网、语音、网关）直接返回 HTTP **409**、`detail.error_code = "bench_approval_not_supported"`，不创建审批记录，避免审批丢标签并在空跑到期后以正常功率重放。
- **非法或重复请求头（fail-closed）**：`X-Moss-Bench` 头存在但值为空、无法识别、含逗号多值或出现多个头时，对运动/发送类请求返回 HTTP **400**、`detail.error_code = "bench_tag_invalid"`，零字节发往设备；对空跑设置开关同样返回 403 `bench_cannot_toggle_dry_run`。
- 急停 `0x18`（`emergency_stop`）、软复位（`soft_reset`）、停止/暂停（`pause` / `stop_framing`）、取消（`/api/workflow cancel`）、关激光（`laser_off`）、只读 `status` 与连接探测（`/api/connection/check`）及预览生成在任何 `X-Moss-Bench` 头（含无效头）下均照常放行。

#### L2 空跑授权（r144，2026-12-26）

仅本机回环或桌面，统一 `POST /api/bench/run/{action}`，带 `X-Moss-Bench: dryrun`，不记过程记录。旧版缺少 `laser_bench_run_lease: true` 时禁止执行。授权不能代替空跑开关、确认、审批或任何发送门禁。

| action | 请求及结果 |
| --- | --- |
| `start` | 空对象。要求开关生效、已完成握手、实时 Idle 且无阻断引脚、无启动中、运行中或待确认作业，全进程仅一轮。返回 `result.{run_id,lease_ms}`，随机 128 位十六进制编号，租期 3000 ms。 |
| `heartbeat` | 本行及以下操作和所有带 dryrun 标签的运动均须携带唯一 `X-Moss-Bench-Run: <run_id>`。到期前才可续约。 |
| `status` | 不续约。与心跳、结束、计划取消共用 `result.{valid,reason,active_job_id,ready,last_status_report,actions:[{action,job_id,stopped}],stopped}`。仅保留最近一轮，未确认停稳一律为 false。 |
| `end` | 幂等作废并触发停止，可继续查询。原因包括 `ended`、`estop`、`heartbeat_timeout`、`dry_run_closed`、`cancelled`、`not_sent`、`motion_failed`、`no_active_job`、`persist_failed`、`result_unknown`、`stop_unconfirmed`、`shutdown`。 |
| `checkpoint` | 仅取消本轮正在发送的作业，旧授权立即失效。保留设备行号和待确认停机机制。操作者在界面确认停机后可带原编号调用 `start` 领取新编号，期间目标或急停纪元变化则拒绝。测试标签不能调用 `acknowledge-stop` 代为确认。 |

空跑安全动作登记后，若预检失败且能确认未尝试写入动作指令，返回“本次空跑动作没有发送”，撤回该项登记并以 `not_sent` 作废授权。保留此前动作的记录。`stopped` 仅描述本轮作业，不能据此推断设备当前空闲。已尝试写入但结果不明时，保留动作和待确认停机提示。

授权校验失败返回 409 和 `detail.error_code`。缺失、重复或畸形编号为 `bench_run_required`，编号不匹配为 `bench_run_invalid`，过期或已作废分别为 `bench_run_expired`、`bench_run_revoked`，目标或活动句柄不匹配为 `bench_run_target_mismatch`。开始时可能返回 `bench_run_busy`、`bench_not_ready`、`bench_not_idle`，计划取消无对应活动作业为 `bench_job_missing`。停止、查询与急停不要求编号。

### 3.11d 启动编号与原子作废：`launch_id`、`/api/launches/*`（2026-12-26，技术书 r147）

为消除开刻/续刻/试刻请求无回音时靠计时猜测“机器未启动”的过早解锁风险，`/api/workflow`（`confirm_send` / `send` / `resume`）、`/api/text-task/send` 与 `/api/material-lab/send` 支持可选 `launch_id`（格式 `lnch-<generation>-<nonce>`，非法返回 400 `invalid_launch_id`；不带时语音、MCP 与旧页面行为不变）：

- **全链路登记与持久核对**（与 `launching_workflows` 同锁复用同一取消令牌，不改数据库表结构）：
  - 后端在收到请求即登记 `materializing`（等刀路落盘）→ `waiting_approval`（严格模式 202 待审批）→ `connecting`（正在建连预检）→ `started`（工作线程已提交启动）→ `finished`（已结束，含本次 `terminal_status` 与 `send_result`）或 `rejected` / `voided`。
  - **先存后出光**：首次开刻、续雕、试刻（带不带 `launch_id` 都一样）在启动发送线程之前，持记录转换锁把记录写成 `sending`（本次 `launch_id`、目标、起始行；整份替换上一次的 `send_result`，旧断点同时失效，历史编号留在 `launch_ids`）。
  - 读或写失败返回 500 `workflow_persist_failed` / `calibration_persist_failed`，设备收不到任何刀路行，编号记 `rejected`；作废先到或线程创建失败时，仅撤回仍属于本次发送且未被改动的字段。还原失败会在本进程后续查询或再次开刻该记录时重试。
  - 试刻创建、选格和读卡均持同一记录转换锁，按最新记录局部写回。
- **启动代次**。每次启动时服务随机生成 128 位代次，`GET /api/system/info` 的 `result.launch_generation` 返回 32 位小写十六进制串。客户端先取得代次，再为每次请求生成随机串（8～64 位字母、数字、下划线或短横线）。异代编号含旧版时间戳编号，启动返回 409 `launch_before_restart`，查询与作废均答 `indeterminate`，不登记。前端使旧代次失效，须重新确认并取得新代次，不自动重发。未带编号的调用不变。
- **本代次内保留全部编号的结论**。重复启动返回 409，处理中为 `launch_in_progress`，已拒绝或已结束为 `launch_already_settled`，已作废为 `launch_voided`。内存仅保留最近 512 次结束的完整发送详情，详情缺失时给出 `launch_terminal_unavailable`，`send_result` 为空。编号没有时钟偏移、有效期或淘汰水位。
- **查询**。
  - `GET /api/launches/status?launch_id=<id>&record_id=<rid>` 的 `record_id` 可选。
  - 工作流与试刻状态接口携带 `launch_id` 时按任务编号返回 `result.launch`，字段见 §3.6。实时进度须同时匹配启动编号与活动作业实例。
  - 请求的记录号与登记冲突时，查询和作废均答 `indeterminate`，不返回进度，不取消其他任务。
  - 历史详情缺失时顶层和内层均清空发送结果，不借用后一次的进度。本代次没有登记时核对持久记录。
  - 已结束的返回 `finished`，只剩历史编号时终态与进度均为空。
  - 仅在成功读到完整编号历史且确认不含该编号时返回 `unknown`。
  - 缺记录编号、读库失败、记录不存在或历史被截断而无法核实时返回 `indeterminate`，`voided` 为 false。
- **原子作废**。`POST /api/launches/void` 接受 `{launch_id, record_id?}`，局域网已配对客户端可用，不经过程记录排队。未登记且满足上述 `unknown` 条件，或尚在准备、等待审批时才直接作废，并取消关联请求或拒绝待审批。建连中设置作废请求并有界等待，已启动或已结束则如实返回。不能证实未启动时不得宣称已作废。
- **审批监听与重复刻**。各编号独立跟踪。明确拒绝或作废立即结束，后端仍答 `waiting_approval` 时由后端判到期（最多等 15 分钟），断网到期仍无法核实时按不确定登记。明确开刻后清除该任务的不确定标记。写字照片、画板和 AI 预览窗在确认及提交时均检查冻结的图案指纹和刀路 SHA，任一命中即要求换料或挪位置确认。正常断点续雕仍须原位确认。

### 3.12 `/api/device/framing`

- 真实驱动机器沿外接矩形走边框，用于校对材料摆放位置。
- 2026-11-16 起可选 `outline: [[x, y], …]`（橡皮筋走边框，对齐 LightBurn Rubber Band Framing）：沿这个多边形绕一圈（取预览返回的 `frame_hull_mm`），3 ~ 256 个有限数字点且都在 `min_*` / `max_*` 范围内（容差 0.01 mm），否则在审批与连接设备之前 400 `framing_params_invalid`；`outline` 进入严格模式审批摘要，摘要写“沿图形外轮廓 N 个点”。
- 可选 `relative_to_head: true`（2026-11-06，AI 预览窗“先走边框”）：先 `G92 X0 Y0` 把激光头当前位置设为原点，`min_*` / `max_*` 可为负（取预览返回的 `frame_mm`），结尾回到起点；该字段进入严格模式审批摘要。
- 字段：`min_x`、`min_y`（默认 0）、`max_x`、`max_y`（默认 100）、`feed_rate`（默认 2000）、`power`（默认 **0，不出光**）与 §1.5 连接字段。
- `power` 必须是 0..=1000 的 JSON 整数（G-code S 标尺，下发时按设备 `$30` 换算），`feed_rate` 必须是 1..=20000 的 JSON 整数（mm/min）；超出 `i32`、越界、小数或字符串一律在审批与连接设备之前返回 400 `framing_params_invalid`，不再截断回绕（此前 `4294968096` 会变成 S800），严格模式审批摘要与实际下发因此是同一个已校验的值（2026-11-05）。
- 流程与完整发送一致（2026-10-14 起）：生成 framing G-code（永不输出 `M7`/`M8`，请求带 `air`/`air_assist:true` 或短作业入口检测到 `M7`/`M8` 一律在建连前返回 400 `framing_air_forbidden`，§3.13b 点射同样拦截，r95 ②）→ 同设备在途作业 409 `device_busy` → 打开传输 → 握手 → `$CD` → Idle 预检（失败 400 `device_preflight_failed`）→ 登记为活动作业 `framing-…`（`/api/jobs/stop-targets` 可见，顶栏急停、`/api/safe-action` 带 `job_id` 可停）→ `JobWorker::send_lines`。
- 成功 `result`：`{message:"走边框完成", job_id, laser_on, bounds}`（空跑模式下执行时额外返回 `dry_run: true`、强制 `laser_on: false` 并说明空跑模式已拦截出光）；失败 400（生成、连接、握手、预检、行校验），500 `framing_failed`（执行失败，已补发 0x18），409 `framing_cancelled`（被急停或取消）；后两种保留为“待确认停止”目标。
- 不经 workflow 快照，也不需要 `confirmed`，改动时按发送链路对待。严格模式下按 R3 处理（授权规则同 §3.6）。

内置语音等待走边框开始或收到终态回执共用 20 秒期限。若收到终态通知却在剩余时间内收不到回执，回复“走边框没有执行完，结果未知，请看电脑上的 MOSS”。

### 3.13 `/api/safe-action`

- 请求体为 `laser_contracts::LaserSafeActionArgs`：`action` 必填，可选 `confirmed`、`dry_run`、`x`、`y`、`feed_rate`、`power` 与连接字段。
- 可另带 `require_dry_run: true`，也可由桌面批准时的 `expected_dry_run: true` 注入。入口检查空跑开关，实时倍率还要求原任务已锁存空跑，移动、回零、解锁和设原点在握手前复核连接锁存。上述检查失败返回 HTTP 400、`detail.error_code="dry_run_required_but_disabled"`，不写设备。省略该字段时行为不变，`status`、`laser_off`、`emergency_stop`、`soft_reset`、`pause` 和 `stop_framing` 始终豁免此检查。
- 动作集合见 [开发者安全入口](../safety.md) §2；`status` 与进给/功率倍率不需确认，其余需 `confirmed=true`。
- 成功 200，失败 400，响应体 `{success, result, detail}`。
- MCP `laser_safe_action_tool` 在有宿主时转发到本路由。
- 严格模式下，除 `status`、`emergency_stop`、`soft_reset`、`laser_off`、倍率复位与降低外的动作按 R3 处理（授权规则同 §3.6，判定函数 `laser_contracts::safe_action_requires_approval`）。

2026-10-10：HTTP 停止/查询请求可另带 `job_id`，仅限 `emergency_stop`、`soft_reset`、`status`，按登记任务使用其连接；编号未知或与显式目标不一致时失败，不改用其他设备。无编号时优先匹配显式连接目标；多个活动任务且无目标时拒绝随意选择。无活动任务且无编号时仍可通过明确的连接配置发送停止，不能依赖任务列表存在。`dry_run=true` 不写入活动任务的实时字节。成功只证明请求发送，不保证设备物理停止。

- 2026-11-18（技术书 r52）：走边框途中的 `pause` / `resume` / `stop_framing`，可带 `job_id`，不带时取唯一的活动作业（多个时拒绝）；只作用于走边框作业 `framing-…`，正式加工返回 `detail="framing_control_not_supported"`，没有活动作业返回 `detail="no_active_framing"`。
- `pause` 在原任务通道写进给保持 `!` 并把 `paused` 记进停止目标；`resume` 写 `~`，必须 `confirmed=true`（否则 `detail="confirmation_required"`），严格模式下按 R3；`stop_framing` 先写 `!` 再取消作业，作业线程等停稳后发 0x18，激光头停在半路，与急停一样转为待确认停止。
- `pause`、`stop_framing` 属降低风险动作，严格模式不追加条件。
- `resume` 在授权之前先确认（400 `confirmation_required`）、先找到正在走且未在停止的走边框（否则 400 `no_active_framing`，不建审批），把它的 `job_id` 写进请求（进入审批摘要），请求没带连接时补上这次作业的连接作为审批目标，摘要写“继续走边框”；批准重放只作用于那个 `job_id`。
- 三个动作都核对显式连接目标与作业设备一致（否则 `detail="framing_target_mismatch"`），支持 `dry_run`；已在停止的走边框不能再暂停或继续。
- `stop_framing` 的进给保持写不出去时如实失败并提示急停。
- 停止目标的 `paused` 以控制器状态报告为准（`Hold` / `Door` 为暂停，`Run` / `Idle` 为非暂停）。

2026-11-05：`action` 先去首尾空白再转小写后匹配（与 `laser_tools::execute_laser_safe_action_with_gate`、`safe_action_requires_approval` 一致），包括 `job_id` 允许的动作检查；`Emergency_Stop`、`EMERGENCY_STOP` 在作业运行中同样走原任务通道写出实时 0x18。

- 2026-11-27（技术书 r73）：① 进给/功率倍率类实时动作（`feed_override_*` / `feed_*` / `power_override_*` / `power_*`，即 `realtime_action` 中 `alters_alarm_state=false` 的动作）**必须命中正在运行（未进入取消态）的任务，并经该任务原来的设备通道发送实时字节，绝不新开连接**。
- 当前没有运行中任务返回 400 `detail="no_active_job"`；显式设备目标与运行中任务不一致返回 400 `detail="override_target_mismatch"`；存在多个运行中任务且未指定目标返回 400 `detail="override_target_ambiguous"`。
- 严格模式下对需要桌面审批的倍率提高动作（`*_plus_10`），创建审批前先校验命中运行中任务并写入内部 `override_job_id`（非审批调用方传入该字段一律剥离）与该任务连接（无运行中任务不建废审批）；桌面批准重放时按执行那一刻的运行态重新判断——原任务已结束则返回 `no_active_job` 或 `override_job_ended`，不向空闲控制器或后续新任务发倍率字节。急停与软复位不受影响。
- ② `absolute_move`（含工作台“回工作原点”）改为下发 `M5` / `G90` / `G1 X<x> Y<y> S0 F<feed>`（此前 `G0 ... F` 在 GRBL 中会忽略进给速度 `F`），保证按设定速度关光移回。

- 2026-12-26（技术书 r147 ⑤，用户拍板）：不带地址也不带 `job_id` 的 `emergency_stop` 停下**所有相关设备**，不再因“存在多个设备任务”拒绝；范围与顺序见 [`safety.md`](../safety.md) §3 第 13 条。语音与 MCP 不指明机器的急停随同一规则实现。
- 请求可带 `startup_candidate: {connection_mode, host, telnet_port, opened_ms_ago}`（串口为 `port`、`baudrate`）：界面启动时要自动连接的那台，仅当后端一台相关设备都没有、且这一页打开（`opened_ms_ago` 毫秒前，缺省按很早打开）之后用户没主动断开过时才去连；认不出来就当没带。
- 响应多一个 `targets: [{target, sent, message}]`，没停住的排前面；`success` 仅在每台都写出时为 `true`（否则 400），`sent` 只表示 `0x18` 已写出，不等于停稳。一般 4 秒内返回，按候选地址去连时最多 10 秒。
- 取代此前的 `startup_target` / `target` 字段。
- 带 `job_id` 或明确地址的急停、软复位及其他动作不变：不带地址的 `soft_reset` 仍依次选唯一的任务、现在连着的那台、`.env` 默认设备，多台时拒绝。

### 3.13a 两点对位 `/api/registration/*`（2026-11-16，对齐 LightBurn Print and Cut，无摄像头）

用户决定（2026-11-16）：对齐 LightBurn / 业界做法，“直接一起修改完在git推送”。流程：材料上已有两个实物标记（印好的十字、木牌两个角等）→ 工作台点动激光头（红光点）对准第 1 个标记 → 记录 → 对准第 2 个 → 记录 → 生成对位预览 → 照常走边框与确认发送。与 LightBurn 不同，MOSS 的任务都相对开刻时激光头位置（`G92`），不使用机床坐标，因此**新任务的开始位置固定为第 2 个标记点**（记录第 2 点时激光头就停在那里），不需要先记录或回到原来的起点。

- **`POST /api/registration/read-position`**：请求体为 §1.5 连接字段（也接受 `/api/safe-action` 的 `host` / `telnet_port` / `port` 写法）；内部按 `/api/safe-action {action:"status"}` 执行，**只写实时字节 `?`，不发任何 G-code 行、运动或出光**，请求里夹带的 `x`、`y`、`confirmed` 等字段一律丢弃。非 R3，严格模式下不需要审批。
- 成功 `result`：`{state, frame:"mpos"|"wpos", position:{x,y}, mpos:{x,y,z}|null, wpos:{x,y,z}|null, raw}`（优先 `MPos`；固件只报 `WPos` 时用 `WPos`，两点必须同一种）。
- 失败：409 `registration_device_busy`（该设备正在加工或上一任务停机未确认）、409 `registration_not_idle`（不是 `Idle`，如点动还没停）、400 `registration_status_failed`（连不上、无响应）、400 `registration_position_unavailable`（没有坐标字段）。

**`POST /api/registration/preview`**：

| 字段 | 类型 | 规则 |
|---|---|---|
| workflow_id | string | 必填，原任务（任何带刀路文件的 workflow，含导入 G-code）；正在加工 409 `registration_source_busy` |
| design_points | `[{x,y},{x,y}]` | 必填，设计上的两个参考点，坐标与预览 `frame_mm` 相同（相对原任务开刻时激光头位置，mm） |
| measured_points | `[{x,y},{x,y}]` | 必填，记录到的两个标记点位置（`read-position` 的 `position`），第 2 个即新任务开始位置 |
| position_frame | string | 可选 `mpos`（默认）/ `wpos`，只记录 |
| allow_scale | bool | 可选，默认 `false`：只旋转平移；`true` 时另按实测距离等比缩放 |
| machine_motion | object | 可选，同 §3.4，只影响工时估算 |
| connection_mode / port / network_host / … | string/int | 可选，§1.5 连接字段；未给时回退原任务输入中的连接字段（显式指定模式而地址为空时只回退同模式已连/记住目标，不跨通道借用） |
| work_area_width_mm / work_area_height_mm | float | 可选，有效幅面上限（手填 → 机器档案 → 固件 → 默认 100 mm）；非外部裸上传任务在落盘前校验变换后 `motion_extents`，超出返回 400 `job_exceeds_travel` |

- 算法（`laser_core::registration`）：`fit_two_point` 求相似变换（不含镜像）；两点相距不足 10 mm 400 `registration_points_too_close`；不允许缩放时实测距离与设计距离相差超过 5% 400 `registration_scale_mismatch`（多半点错了标记），按中点对中点做最小二乘，残差为距离差的一半；允许缩放时比例须在 0.8 ~ 1.25，否则 400 `registration_scale_out_of_range`；
- 坐标缺失或非数字 400 `registration_points_invalid`。
- 原任务刀路先按冻结的 SHA-256 重算比对（不一致 400 `send_gate_rejected`，不拿来变换），材料安全门同预览（`material_safety_blocked`）。
- `transform_gcode` 跟踪 `G90/G91`、`G92` 原点与模态，把每条移动换成绝对坐标并同时写 X、Y，圆弧 I/J 随之旋转缩放、`R` 乘缩放比例，方向不变；F、S、M、Z 原样保留；开头写 `G21` / `G90` / `G92 X0 Y0`，原文件的 `G92` 行只用于跟踪、不输出。
- 以下情况 400 `registration_gcode_unsupported` 并写明行号：`G20` 英制、`G53` `G28` `G30` `G10` `G54`~`G59`、`G18` `G19` 等其他 G 代码、额外轴或 `K`、`$` 系统命令（含 `$J=`）、变量与表达式、相对模式下或改过 Z 原点后的 Z 移动、没有任何 X/Y 移动。
- 扫描填充、光栅也按同一几何变换（整行连同两头过扫描一起旋转），扫描方向随之倾斜。

- 成功 `result` 是**新的** workflow 记录（原任务与原文件不变）：`workflow_id`（新）、`status=preview_ready`、`source_type="gcode"`、`registered_from`（原任务）、`registration{source_workflow_id, source_gcode_file, source_gcode_sha256, design_points, measured_points, position_frame, start_point:"mark_2", allow_scale, rotation_deg（逆时针为正）, scale, scale_applied, design_distance_mm, measured_distance_mm, distance_ratio, residual_mm, offset_mm{x,y}（原起点落在第 2 个标记点的哪里）, moves, arcs}`（同时写入 `artifacts.registration`）、
- `artifacts`（新文件 `reg-….gcode` 的 `gcode_file` / `gcode_sha256` / `gcode_lines` / `gcode_bytes` / 预览图 / `time_estimate`，另加按变换后刀路算的 `frame_mm`、`frame_hull_mm`，继承原任务的 `actual_params`、`layers`、`mode`、`border_cut`、`border_cut_params`、`laser_mode`，`origin="registration_mark_2"` 与 `origin_note`）、`confirmation_snapshot`（新文件与新 SHA）、`origin`（发起方）与 `web`。
- 发送走 §3.6 `confirm_send` 全部门禁：必须 `confirmed=true`，物理文件 SHA-256 重算、握手、预检、行程复核（`job_exceeds_travel`）照旧，严格模式下按 R3 授权。生成本身不连接设备、不算 R3。

- **画板任务对位**（2026-11-16，技术书 r42）：原任务 `source_type="draw"`（`/api/draw/preview` 生成）时，结果另带 `draw_lab{job_summary, content_fingerprint, registered_from}`：`job_summary` 沿用原画板任务的作业摘要（材料、功率、速度、遍数、`can_send`），`actual_width_mm` / `actual_height_mm` 换成变换后 `frame_mm` 的宽高、`estimated_display` 换成新工时，另加 `registered:true`；
- `content_fingerprint` 是新刀路的 SHA-256（与原画板图案不同；同一份对位结果再次发送时画板页照常要求勾选“已移动材料或原点”）。
- `web` 另带原任务的 `scene_download_url`。
- 其他来源的结果不带 `draw_lab`，字段与上文一致。

### 3.13b 低功率点射 `POST /api/device/pointer-fire`（2026-11-16，对齐 LightBurn “Fire”，技术书 r42）

用户决定（2026-11-16）：“二、值得做的优化（按收益排序）帮我优化一下吧，代码健康也完成一下吧”——补齐两点对位，没有红光指示的机器在对准标记时可以原地打一个极弱的点看清激光头位置。**会真实出光**，按发送链路对待。

| 字段 | 类型 | 规则 |
|---|---|---|
| confirmed | bool | 必须是 JSON `true`，否则 400 `confirmation_required` |
| power | int | 可选，默认 `10`；G-code S 标尺 0~1000 上的 **1..=10**（≤1%），下发时按设备 `$30/1000` 换算（`$30=255` 时 S10 → S3） |
| duration_ms | int | 可选，默认 `100`；**10..=200** 毫秒 |
| 连接字段 | — | §1.5 |

`power` / `duration_ms` 必须是范围内的 JSON 整数，越界、小数、字符串、溢出一律在连接设备之前 400 `pointer_fire_params_invalid`，不截断；请求里的 `x`、`y`、`feed_rate` 等运动字段被忽略，激光头不移动。

- 调用方：只接受工作台身份（桌面会话、本机回环、局域网配对）。
- 内置语音、小智接入点 / MCP 桥、网关与审批重放（`CallerContext::Voice` / `McpBridge` / `Gateway` / `Approval`）**不论严格模式开关一律 403 `pointer_fire_not_allowed`**，不连接设备；`ToolCatalog` 与 `laser_safe_action_tool` 都没有点射动作。
- 启用了桌面会话（桌面版）时，不带会话的本机回环请求不论严格模式开关一律 403 `desktop_session_required`（2026-11-17 技术书 r43，与确认停机、操作员设置一致）。
- 严格模式开启时只有桌面会话放行，本机回环与局域网配对 403 `strict_mode_blocked`（尽力记审计，类别记为 `safe_action`），**不创建审批**——事后批准的一次点射对“此刻对准标记”没有意义。

下发的 G-code（`safe_action::pointer_fire_lines`，以 S10、100 ms 为例）：

```
M5 S0
G1 F100
M3 S10
G4 P0.100
M5 S0
G0
```

`G1 F100` 不带坐标、不运动，只把模态切到直线：GRBL / FluidNC 激光模式（`$32=1`，握手要求）只在 G1/G2/G3 模态下让激光输出，G0 模态下 `M3` 不出光。必须用 **`M3` 恒定功率**：`M4` 动态功率按实际速度折算，原地不动时输出为 0，打不出点。`G4` 停留后 `M5 S0` 关光，最后 `G0` 把模态切回快速移动。这几行不到 50 字节，字符计数流控会在 `M3` 生效前把关光行一并写进控制器接收缓冲区，所以主机在点射中途断线也不会让激光一直亮着；之后照常 `G4 P0` 同步并等 Idle。

- 流程与 §3.12 走边框相同（共用 `run_short_device_job`）：同设备在途作业 409 `device_busy` → 打开传输 → 握手 → `$CD` → Idle 预检（Alarm / Run / Jog / Hold / Door 等 400 `device_preflight_failed`，不出光）→ 登记为活动作业 `pointer-…`（`/api/jobs/stop-targets` 可见，顶栏急停、`/api/safe-action` 带 `job_id` 可停）→ `JobWorker::send_lines`。
- 成功 `result`：`{message:"点射完成，激光已关闭", job_id, power, duration_ms, laser_on}`（真机出光为 `laser_on: true`；空跑模式下执行时返回 `dry_run: true`、`laser_on: false`、`power: 0` 与“空跑模式已拦截出光”提示）；500 `pointer_fire_failed`（执行中出错，已补发实时 0x18）、409 `pointer_fire_cancelled`（被急停或取消）；后两种保留为“待确认停止”目标。
- 0x18 软复位会关掉激光输出，但软件急停不代表物理停机，界面提示必要时按实体急停。未用真实机器验证点射的可见度与 M3 原地出光行为。

### 3.13c 机器体检 · 测通信速度 `POST /api/device/link-check` 与机器名册 `GET / POST /api/machines`（2026-12-13，融合技术书 r108 / r109 / r111）

照片抖动刀路每段像素一行，串口或 Wi-Fi 送不过来时机器会走走停停、停顿处烧深。本接口连发 300 行 `G4 P0.000000000`（停顿 0 秒；项目已用 `G4 P0` 作缓冲区同步，不运动、不出光），测试行补零到与抖动刀路平均行长相同的 16 字节（含换行）——控制器接收缓冲区按字节记账，行太短会让在途行数偏多、在 Wi-Fi 上把每秒行数测高；测试行先过 `prepare_gcode_lines` 门禁。按“行数 / 逐行发送用时”算出每秒能送多少行；串口另按 `波特率 / 10 / 16` 字节折算上限，两者取小。8 位 GRBL 的瓶颈可能在主板规划，这种测法会估高。

| 字段 | 类型 | 规则 |
|---|---|---|
| confirmed | bool | 必须是 JSON `true`，否则 400 `confirmation_required`，不连接设备 |
| 连接字段 | — | §1.5 |

- **机器名册归并（r109，`settings.json::laser_machines`）**：存储结构为 `{next_id, machines:{<machine_id>:{display_name, identity:{firmware, version, machine_name}, addresses:[{target, kind:"serial"|"network", last_seen_at}], link_capacity?:{serial?:[...], network?:[...]}, time_calibration?:{serial?:{ratios, updated_at}, network?:...}, laser_class?:"diode_low"|"diode_high"|"co2", materials?:{<材料>|<厚度 mm 或 surface>|<用途>:{laser_max_power, feed_rate, passes, line_interval_mm?, midtone_gamma?, source:"test_card"|"select_cell"|"manual", calibration_id?, updated_at}}, created_at, updated_at}}}`，最多保留 16 台，
- 超出按 `updated_at` 淘汰最旧且不在用（非当前已连接、记住连接、活动或待确认任务目标）的条目。
- 连接检查（§3.3，含忙碌柔和接入回到 `<Idle>` 后的补握手）以及正式发送 / 短作业（走边框、点射、测通信速度）预检阶段（`$$`/`$CD`/状态检查之后、解除预检守卫与通知开始之前；仅地址未登记或本进程新建连时补发，已连同一目标的连续操作不重复读，支持取消；读完若信道不干净或状态非就绪在预检内干净失败，不发 `0x18`、不置 `failed`）拿到固件身份时，均走 `register_machine_on_handshake_detailed`（含同址换机检测：一侧有效机器名与另一侧显式占位名 `Default`/`Test Drive` 双向判为换机，仅完全未上报机器名时保留原有效名）自动登记或归并到机器名册：若 `identity.machine_name` 有效（非空且不区分大小写不含 `default` 或 `test drive`），按 `machine_name`（大小写与首尾空白不敏感）并入同名机器（原属另一台机器的地址会从旧机器移走，并保留该机器已保存的 `laser_class`、`materials` 等字段，同名换 IP 或换串口后自动沿用同一份实测表）或新建（`display_name` 取 `<machine-name>`）；
- 机器名无效或缺失时按地址规范匹配沿用或新建（`display_name` 取连接描述）。
- `GET /api/machines` 只读返回 `{machines:[{id, display_name, identity, addresses, link_capacity?, time_calibration?, laser_class?, materials, created_at, updated_at}]}`（按 `updated_at` 降序，每台始终带 `materials` 对象，无实测时为 `{}`；非回环需 Bearer 鉴权，不公开暴露内网地址）。

**每台机器材料参数表与叠加取值（r111）**：
- **键与值**：
  - `materials` 键格式 `<材料>|<厚度>|<用途>`。
  - 材料名经材料安全校验（拒 PVC 等危险材料且不含 `|`）；厚度按材料库规范化（正数去多余尾零如 `3.0` → `"3"`，或表面通用条目 `"surface"`，切割禁止 `"surface"`）；用途取 `"raster"` / `"outline"` / `"cut"` / `"photo"`（照片与图片位图专用）。
  - 值字段：`laser_max_power`（0..=1000 标尺整数，发送时仍按设备 `$30` 换算）、`feed_rate`（正整数，mm/min）、`passes`（1..=100 整数）、可选 `line_interval_mm`（`> 0`，与材料库 `pixel_size_mm` 同义；整体参数校验复用 `ParamCell::validate(1000, 100)`）、可选 `midtone_gamma`（**仅 `mode="photo"` 允许**，0.4～2.5）、`source`（`"test_card"` / `"select_cell"` / `"manual"`）、可选 `calibration_id`、`updated_at`（Unix 秒）。
- **取值顺序与叠加规则**：
  - 机器材料参数仅在目标当前已连接时叠加（未连接或已断开回退通用库并标 `library`；工时校准与通信上限仍按既有 `machine_target_for_preview` 规则取值）。
  - 生成刀路与推荐参数按 **“本次手填（`manual_params` / 图层手填 / 请求显式 `midtone_gamma`）→ 这台机器实测 → 通用材料库”** 取值：后端在内存把该台机器的 `materials` 叠加到通用库副本上（只覆写功率、速度、遍数、线距，保留通用库条目的 `fill_options` / `cut_options` / `title` 等扩展字段；雕刻按最近厚度回退时仅在含该用途参数的厚度里查找，切割仍要求精确厚度；图片生成与 `purpose=photo` 推荐优先用机器 `photo` 覆盖 `raster`，没有 `photo` 时再用机器 `raster`）。
  - 通用库里尚不存在的材料或厚度，只要这台机器有实测条目也可直接查到与生成，且**绝不写回通用库**；材料库管理与导出（`/api/ui/material-options`、`/api/material-lab/export`、`/v1/material-lab/bootstrap`、`/api/material-lab/manage`）以及无请求上下文的 `/api/material-lab/recent` 仅查看通用库。
- **来源标注**：
  - `/api/ui/material-recommendation`、文字/画板/图片/对位/反馈重生成预览 `artifacts` 以及标定矩阵/测试卡/向导图案预览在命中已登记机器时附加 `param_source:{kind:"machine"|"library", machine_name?, source?, updated_at?}`（未命中已登记机器时省略，保持既有输出逐字节兼容）。
  - 图片与画板光栅预览另回显 `midtone_gamma_source:"machine"|"request"|"default"`，并将最终生效的 `midtone_gamma` 计入光栅 Stage 2 缓存键（`midtone_gamma_bits`）。
- **`POST /api/machines` 动作**（全部属参考数据写操作，已在 `is_reference_data_write` 登记：局域网只读客户端 403 `lan_read_only`，仅接受工作台身份——桌面会话 / 未启用桌面会话时的本机回环；启用桌面会话时无会话回环 403 `desktop_session_required`，语音 / MCP 桥 / 网关 / 审批重放 403 `machine_update_not_allowed`；地址未登记统一返回 404 `machine_not_registered`，参数非法统一返回 400）：
  - `set_laser_class`：`{action:"set_laser_class", target:<连接描述，同 ConnectionSpec::describe>, laser_class:"diode_low"|"diode_high"|"co2"}` → `{machine:{id, display_name, kind, laser_class}, machines:[...]}`（非法 `laser_class` 返回 400 `invalid_laser_class`）。
  - `set_material_params`：
    - `{action:"set_material_params", target, material, thickness_mm（或 surface:true）, mode:"raster"|"outline"|"cut"|"photo", params:{laser_max_power, feed_rate, passes, line_interval_mm?, midtone_gamma?}, source?:"test_card"|"select_cell"|"manual"（默认 "manual"）, calibration_id?, also_update_library?:bool（默认 false）}` → `{machine:{id, display_name, kind, materials}, key, entry, library_updated, materials?（仅 also_update_library=true 时返回更新后的通用库快照）, machines:[...]}`。
    - `also_update_library=true` 时先核验机器已登记再复用材料库写入校验与落盘逻辑同步更新通用库与 SQLite（`mode="photo"` 映射到通用库 `engrave.raster`，不含 `midtone_gamma`），任一步写盘失败整体报错 500 并回滚、不留半截状态。
  - `clear_material_params`：`{action:"clear_material_params", target, material, thickness_mm（或 surface:true）, mode}` → `{machine:{id, display_name, kind, materials}, key, removed:bool, machines:[...]}`，删除该条机器实测（含数值等价厚度键），后续回到通用推荐。

- 调用方与点射相同：只接受工作台身份（桌面会话、本机回环、局域网配对），其余 403 `link_check_not_allowed`（语音来访在语音授权关口即 403）；桌面版里不带会话的本机回环 403 `desktop_session_required`；严格模式下只有桌面会话可用。
- 设备占用、握手、Idle 预检、急停与失败补发 `0x18` 沿用走边框的短作业执行器（作业编号前缀 `linkcheck-`）。
- 成功返回 `{target, lines_per_sec, measured_lines_per_sec, serial_lines_limit?, probe_lines, probe_seconds, photo_feed_hint_mm_per_min, measured_at, job_id, machine?:{id, display_name}, history?:[{measured_at, lines_per_sec}]}`：若该地址已登记到某台机器，追加写入 `laser_machines.machines.<id>.link_capacity.<kind>`（数组，最新在后，最多 10 条，每条含测量字段与 `target`），**同时**照旧写入旧键 `laser_link_capacity`（最多 8 台）兼容旧读法。
- `GET /api/device/link-check` 返回 `{targets:[...]}`：已登记机器的目标按“机器 + 连接方式”取最新一条，并附 `machine:{id, display_name}` 与 `history:[{measured_at, lines_per_sec}]`（最近 10 条，最新在后）；未登记或仅存于旧键的目标回退读 `laser_link_capacity`，不带 `machine` 与 `history`。

- 光栅 / 图片位图预览（`/api/workflow` `source_type=image` 非描边/切割、`/api/feedback/accept` 图片反馈重生成、`/api/draw/preview` 光栅或含图片层、以及 `/api/text-task/generate` 转图片路线）：后端按工时自校准同样的规则确定目标（请求连接 → 当前连着的 → 记住的连接），先按地址查机器名册取该机器同一连接方式最新一条通信上限（换 IP 归并后仍命中，网络与串口相互独立），没有登记或没有记录时回退读旧键 `laser_link_capacity`，把结果作为内部字段 `_link_lines_per_sec` 注入生成请求（客户端带来的同名字段一律丢弃，且不落盘进 `workflow.input`）；
- `总行数 / 预估用时` 超过上限的 85% 时在 `artifacts.warnings` 追加中文提示，并返回 `artifacts.link_feed_limit = {suggested_feed_rate, needed_lines_per_sec, link_lines_per_sec}`。
- **不改动本次速度**（与 r66 超过固件最大速度只提示同口径）。

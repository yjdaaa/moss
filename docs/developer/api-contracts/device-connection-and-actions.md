# 设备连接、走边框、安全动作、对位、点射与机器名册接口契约

> 所属总索引：[`api-contracts.md`](../api-contracts.md)（本文件保留原 `§3.3`–`§3.3b`、`§3.12`–`§3.13c` 编号）。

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

- 红条解除报警时，原样回传 `system/info.result.laser_live_status.unlock_token` 作为可选 `unlock_token`，同时要求目标仍连接、急停纪元与宿主一致，写出前实时查询仍为 Alarm。审批保存并重验。连接、握手或读取配置阶段失败仍返回 400。凭证条件不符、复查期间收到新报警或无法核实状态时返回 409 `detail.error_code=state_changed`，`result` 给出现场原因，不写 `$X`。复查跳过普通说明行。收到新报警后仍须读完配对报警行和状态应答，核实成功后提示「机器刚刚又报了警，请重新核对」，按原条件归还连接。明确读到的状态更新到 `laser_live_status`，超时、断线或信道脏则清除该目标的旧状态。原有权限检查优先，未带字段时不增加查询。

- 请求体为 `laser_contracts::LaserSafeActionArgs`：`action` 必填，可选 `confirmed`、`dry_run`、`x`、`y`、`feed_rate`、`power` 与连接字段。
- 可另带 `require_dry_run: true`，也可由桌面批准时的 `expected_dry_run: true` 注入。入口检查空跑开关，实时倍率还要求原任务已锁存空跑，移动、回零、解锁和设原点在握手前复核连接锁存。上述检查失败返回 HTTP 400、`detail.error_code="dry_run_required_but_disabled"`，不写设备。省略该字段时行为不变，`status`、`laser_off`、`emergency_stop`、`soft_reset`、`pause` 和 `stop_framing` 始终豁免此检查。
- 动作集合见 [开发者安全入口](../safety.md) §2；`status` 与进给/功率倍率不需确认，其余需 `confirmed=true`。
- 成功 200，普通执行失败 400，带条件解锁的 409 见上文。响应体 `{success, result, detail}`。
- MCP `laser_safe_action_tool` 在有宿主时转发到本路由。
- 严格模式下，除 `status`、`emergency_stop`、`soft_reset`、`laser_off`、倍率复位与降低外的动作按 R3 处理（授权规则同 §3.6，判定函数 `laser_contracts::safe_action_requires_approval`）。

2026-10-10：HTTP 停止/查询请求可另带 `job_id`，仅限 `emergency_stop`、`soft_reset`、`status`，按登记任务使用其连接；编号未知或与显式目标不一致时失败，不改用其他设备。同一编号只在涉及多台不同机器、且没指明机器时才报歧义；只有一台时优先运行中任务，否则待确认（先有活句柄，再有连接参数）。无编号时优先匹配显式连接目标；多个活动任务且无目标时拒绝随意选择。无活动任务且无编号时仍可通过明确的连接配置发送停止，不能依赖任务列表存在。`dry_run=true` 不写入活动任务的实时字节。成功只证明请求发送，不保证设备物理停止。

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
- 请求可带 `startup_candidate: {connection_mode, host, telnet_port, opened_ms_ago}`（串口为 `port`、`baudrate`）：界面启动时要自动连接的那台。没有这次运行产生的、也没有现在连着的机器时才去连；列表里只有重启恢复的旧记录时，同一台换成候选地址并保留原来的重拨（页面候选会重试，默认设备只拨一次），复位结果仍记回待确认记录；不是同一台才另拨。候选认不出来仍停旧记录，列表完全是空的才当没带。规范键相同即同一台，含超出常规范围的波特率。这一页打开（`opened_ms_ago` 毫秒前，缺省按很早打开）之后用户主动断开过就不去连。
- 响应多一个 `targets: [{target, sent, message}]`，没停住的排前面；`success` 仅在每台都写出时为 `true`（否则 400），`sent` 只表示 `0x18` 已写出，不等于停稳。一般 4 秒内返回，按候选地址去连时最多 10 秒。
- 取代此前的 `startup_target` / `target` 字段。
- 带明确地址的急停仍只停那一台。只带 `job_id` 时按上面的同机规则选一台。不带地址的 `soft_reset` 在多台不同机器时仍拒绝，并依次选唯一的任务、现在连着的那台、`.env` 默认设备。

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

# 激光发送、设备边界与自主测试安全规范

> 所属总入口：[`safety.md`](../safety.md)（本文件保留原 `§3`、`§4` 开头总条目与 `§4.8` 编号）。

## 3. 完整发送的门禁

顺序与错误码以 `launch_send_job_for` 为准，任一失败都不写入加工指令：

0. **严格模式授权**（`MOSS_FUSION_STRICT=true` 时，技术书 §6.2；默认关闭，关闭时本步不读取任何数据、不改变判定）：
   - **开关在语音中心顶部**——点开需二次确认；开启与关闭都立即生效，并把值写入运行目录 `.env` 的 `MOSS_FUSION_STRICT`（保留其他行与注释，原子写；`read_dotenv_var` 剥离开头 UTF-8 BOM 并与启动期 `dotenvy` 一致对重复键取首次出现，当 `MOSS_GATEWAY_ENABLED=true` 时拒绝关闭并返回 `strict_required_by_gateway`，当 `.env` 存在语法错误或非法布尔值时同样拒绝关闭并返回 `strict_env_invalid`，防止重启后因配置冲突拒绝启动）。
   - 关闭会同时更新启动快照与运行时值（`set_strict_from_env` + `set_strict_mode`），不存在“要重启才生效”的中间态；语音链路切换（官方 ↔ 内置）不改严格模式。
   - 唯一检查点 `require_r3_authority`（`crates/laser-api/src/approval/strict.rs`）。
   - 桌面会话放行；小智桥接 / 局域网配对 / 网关只创建审批并返回 HTTP 202 `approval_required`，不连接设备；本机回环无凭据返回 403 `strict_mode_blocked`；以审批身份执行时（不论严格模式开关）按当前要素与审批保存的连接重算摘要并单次消费，执行使用审批保存的连接参数。
   - 无本地数据库时 503 `approval_unavailable`（失败即拒绝）。
   - 同一检查点也接在 `/api/safe-action` 的 R3 动作（`laser_contracts::safe_action_requires_approval`：除查询、急停、软复位、关激光、倍率复位与降低外一律视为 R3）与 `/api/device/framing`。
   - `/api/device/pointer-fire` 不进审批，严格模式下只放行桌面会话（`require_desktop_when_strict`，见 §3 其他固定规则）。停止类动作永不追加条件。
1. HTTP 层要求 `confirmed=true`，否则 400；`laser-mcp` 在转发前同样检查。
2. `authorize_send`：记录处于 `pending`；重新读取物理 G-code 文件计算 SHA-256 并与冻结值比对；存在有效 workflow 快照或 calibration SHA。改材料、厚度、文件、策略、参数或连接目标后必须重新预览。
3. 同一设备已有在途作业：409 `device_busy`；宿主正在关闭时拒绝新作业并返回 503 `host_shutting_down`。刚建立且未写入指令的连接直接释放。急停与软复位仍可为明确指定的设备建连发送。
4. 打开传输失败：`device_unreachable`；打开连接后立即登记活动通道与取消令牌（`framing`、`pointer-fire` 与独立 `safe-action` 的 `home`/`unlock`/移动同口径），覆盖握手、`$CD` 与预检全窗口。
5. 有界握手（3 秒）：发 `$$` 并消费到终止 `ok`，要求 `$32=1`，读取 `$30`、`$10`；失败 `device_not_ready`。握手无响应时提示可能正在跑 SD 脱机作业。
6. `$CD` 读取 FluidNC 配置（必须收到终止 `ok`，超时排空并按字段叠加覆盖 `$$` 行程而不擦除其余轴）；旧 GRBL 返回 `error:3` 时静默跳过；未排空时拒绝续发顺序指令。
7. 物理 G-code 二次读取、SHA-256、行程复核、**气泵能力实时复核**与**真 `M3` 恒功率超速复核**均优先于 `$X` 解锁；刀路含 `M7`/`M8` 时紧接在 `check_job_fits_machine` 行程复核之后按当场 `$CD` 握手读回的气泵三态（`Present { M7 | M8 }` / `Absent` / `Unknown`）复核，非 `Present` 或指令不匹配（`M7` 与 `M8` 不符）立即返回 400 `air_assist_unavailable` 拒发，不提供手动强制放行（r95 ②③）；
   - 扫描物理刀路中真正使用 `M3` 恒功率出光运动（`G1`/`G2`/`G3` 且 `S > 0`）的分轴速度分量高于可信的对应轴 `max_rate_mm_per_min` 时，生成阶段与发送预检均直接返回 400 `feed_exceeds_max_rate` 拦截，提示在原软件把速度降到方向上限以下重新导出（预览阶段仅采信最近握手读回的固件上限或后端已保存机器档案 `laser_machine_profiles`，两者并存时以固件为准，请求自带的 `machine_motion` 仅用于非阻断提示与工时估算而不触发拦截；发送预检按当场握手读回的固件 `$110`/`$111` 或 `$CD` 各轴上限复核；固件静默限速后 `M3` 不会按实际速度下调功率，单位长度能量增加；MOSS 生成的雕刻与切割层均为 `M4` 动态功率，固件限速只延长用时、不增加单位长度能量，因此仅提示“固件会限速、用时变长”而不拦截；上限未知时保持原警告行为，不猜测拦截，r97）。
   - 续雕预检采用枚举区分 `<Alarm>` 与 `<Unknown>`，`<Unknown>` 等非报警态禁止自动 `$X` 解锁。
   - 自适应预检要求 `$30` 为有限正数并按 `$30/1000` 换算 S 值，发 `?` 要求 Idle，拒绝 Run/Jog/Home/Hold/Door/Sleep/Check/Alarm/Unknown、SD 运行标记及 `Pn:` 含 `E`/`F`/`D`；失败 `device_preflight_failed`。
8. **任务范围与快照冻结**：
   - `build_send_preflight` 严禁在缺少冻结 SHA 时现算磁盘文件哈希，必须有 `confirmation_snapshot`/`artifacts` 冻结的 64 位 SHA-256（老数据须重新预览生成）。
   - 计算激光头走过的 X/Y 范围（`laser_core::gcode::motion_extents`），宽或高超限返回 400 `job_exceeds_travel`（`/api/device/framing` 同样复核）。
   - 范围计算、预览、走边框外包与孪生的分词与固件同口径（2026-12-11 / 2026-12-12）：固件去掉空白、括号注释后再读数字，`G1 X 500`、`M 3`、`X1(c)0` 都按固件读法计入，不支持科学计数法；第一次移动或 `G92` 之后再切换坐标系（`G54`~`G59`、`G59.1`~`G59.3`）或清除 / 暂停 / 恢复 `G92` 偏移（`G92.1`~`G92.3`）时范围无法从文件得知；
   - 分词整行忽略 `$` 与 `[` 系统命令，`motion_extents` 对它们默认按“无法计算”处理（2026-12-12），只放行不移动也不改限位与脉冲当量的纯数字设置 `$<号>=<值>`（号为十进制整数、小于 256，且不是 GRBL `$20`~`$27`、`$100`~`$102`、`$130`~`$132`，如 `$32=1`）；去注释后含块删除符 `/` 或行内 `%` 的行同样无法计算（GRBL 组行时丢掉 `/`，`X5/00` 实为 `X500`）。
   - 只带 Z 的 `G92 Z0` 不改 XY 原点，X、Y、Z 都没给的 `G92` 才按当前位置为原点，范围、预览、走边框外包、工时与孪生同口径。
   - 圆弧的 `R` 写法按固件公式求圆心（负 `R` 是大于 180° 的弧），`G18`/`G19` 平面的圆弧同样按“无法计算”处理（2026-12-11）。
   - 范围无法计算（含 `G53`/`G28`/`G30`）且固件行程已知时，只有软限位确认开启（`$20=1`）才交给固件软限位，未开启或状态未知一律 400 `job_exceeds_travel` 拒发，走边框同一函数同样生效（2026-12-11，融合技术书 r102）；固件没报告行程时照旧放行并附软限位风险提示。
   - 材料名、备注等用户文字写进 G-code 注释前把控制字符（含换行）换成空格，不能借换行注入指令。
   - `prepare_gcode_lines` 行校验按固件非嵌套括号注释口径剥注释、丢空行；超过 254 字节、含非 ASCII 或控制字符（整行检查含注释内，SD 脱机原样上传文件字节，注释里的单独 `\r` 会被固件当换行；`0x7F` / `0x08` 在行编辑串口上会退格）、未配对/嵌套括号、块删除符 `/` 或行内 `%`，或以 `$` / `[` 开头的任何系统指令（默认拒绝，不再靠前缀黑名单枚举，2026-12-12）时直接拒绝整个文件（`gcode_line_invalid`）；空文件拒绝（`gcode_empty`）。
   - 空跑传输层同样默认拒绝 `$` 指令，只放行主机自身的 `$$`、`$CD`、`$I`、`$X`、`$H` 回零、改写后的 `$J=` 与规范 `$SD/Run=/sd/moss_*`、`$File/ShowHash=/sd/moss_*`、`$RI=<数字>`，并拦截正文含控制字符、`/` 或行内 `%` 的行。
9. 流式发送窗口内每次写入前重查取消令牌；完成后保持作业占用，`G4 P0` 同步 ACK 与后续 Idle 都通过才标记 `completed`。
   - 断线、复位横幅（`Grbl `、`[MSG:INFO: Restarting]`、`[VER:`）、报警或取消路径本身报错（此时必须记为 `failed`、`can_resume=false` 并尽力补发 `0x18`，绝不伪报安全停机）都是“执行结果未知”，不自动重发。故障与取消同时到达时保留原故障。
   - 续雕模态头和运行中的 SD 作业遇主动取消时，先发 `!` 等待停稳报告，再发 `0x18`，并在释放独占通道前有界等待复位横幅回包（`await_transport_post_reset_banner`，短连接 `emergency_stop`/`soft_reset` 同理，防 FluidNC 暂停满队列 50 ms 轮询节流期间过早断连丢 `0x18`）：TCP / 串口按剩余截止时间收口（`POST_RESET_BANNER_WAIT_BUDGET = 250 ms`；Windows 串口因 `SetCommTimeouts` 会同时缩减整端口实时写超时而不动态改写底层 500 ms 端口超时，与未覆盖 `read_line_timeout` 的自定义传输一致，静默上界为预算加一次读超时），且至少保持 `POST_RESET_MIN_HOLD = 100 ms`（两个 FluidNC 50 ms 轮询周期，防止接收缓冲残留的旧横幅在 100 ms 内提前结束等待；注意满 100 ms 最短保持后，接收缓冲原有的旧横幅仍可能结束等待）；
   - 返回 `Banner` / `Timeout` / `Eof` / `Shared` 四态：独占连接读到 `Eof` 视为连接丢失并置位 `connection_lost`（已用气泵时自动触发“请手动关闭气泵”提醒，独立短连接急停保留成功语义并追加“连接被设备关闭，0x18 可能未送达，请按实体急停”；待确认任务先重连再写一次，重连后仍读到 `Eof` 才这样追加，连不上则报失败）；借用在途活动或短 I/O 共享句柄写 `0x18` 时记录写出时间戳，由 `ShortIoGuard` 在释放前补足 100 ms 保持并返回 `Shared`（不误标断连）。
   - 按待确认任务 `job_id` 急停时若同目标已有活动任务（如回零/解锁），优先复用并取消该活动句柄写 `0x18` 而不另开通道；
   - 横幅等待改用 `short_io_targets` 释放屏障而不持有 `target_open_mutex`（生产建连本身已通过 `open_transport` 传入每个地址 3 秒 `connect_timeout`，辅助入口 `TcpGrbl::connect` 同步对齐 3 秒上限），急停对 `target_open_mutex` 只 `try_lock` 并先递增每目标急停纪元（`target_estop_epochs`，`abort_all_active_jobs` 同理）及取消同目标在途启动预约——所有持锁方（含发送、走边框/点射及在入口解析连接规格即记录目标与纪元的安全动作）在登记 `active_jobs` 后、`$X` 前与首行写出（含 `$SD/Run`）前复核纪元，变化即中止且不发任何解锁/运动/出光指令；
   - 急停纪元、`target_open_locks`、`active_jobs` / `uncertain_jobs` / `short_io_targets` 与启动预约统一通过 `canonicalize_target_key` / `targets_match_canonical` 规范化目标键（主机名与 IPv6 转小写、统一端口、Windows 串口名统一 `COMN`；**已知限制**：指向同一台物理机器的主机名与裸 IP［如 `<hostname>.local:23` 与 `<device-ip>:23`］不自动视为同一目标键）。
   - 已登记传输通道发送急停时统一走 `send_latched_emergency_stop`（所有生产与模拟传输 `TcpGrbl` / `SerialGrbl` / `FakeGrbl` 及全部包装层均实现顺序写锁存；trait 默认实现仅作无状态测试桩回退）：第一次 `0x18` 立即经裸句柄/实时通道发出（绝不等待背压中的顺序写锁），随即置位顺序写锁存标志，使后续 `write_line` 在同一把顺序写锁内直接被拒；
   - 若检测到急停期间刚有一行写完且顺序写锁仍忙，最多做 3 ms 有界 `try_lock` 自旋后立即返回（绝不阻塞在最长 5 秒的 TCP 写背压上拖延下一台机器的 `0x18`），而已在锁存前通过检查的在途写入（如 `$X`）在释放顺序写锁前必定自行紧跟补发第二次 `0x18`。
   - 拿不到 `target_open_mutex` 时，网络目标权衡采取另开第二通道先发 `0x18` 并在写完后重扫 `active_jobs` 取消与补写锁存 `0x18`（单客户端 Telnet 固件可能踢掉其一连接，靠纪元中止 + 双通道补写兜底）；串口目标绝不双开端口，而是在有界预算（`min(args.timeout, 3 秒)`，下限 50 ms；无请求超时参数时上限 3 秒）内轮询借用持锁方在 `active_jobs` / `short_io_targets` / `uncertain_jobs` 暴露的句柄写 `0x18`，超时未拿到句柄则如实报急停失败而不伪报成功。
10. `cancel` 只停止后续发送并走取消序列；`0x18` 走实时通道，不排队；中途取消仅采信启用 `use_line_numbers: true` + `N` 顺序行号下设备在 `Hold:0` 静止状态直接汇报的 `Ln:K` 边界（已完成 `K-1` 行，禁止用 ACK、`Bf:` 占用数或异步 `Idle` 估算断点，不能证实则 `can_resume=false`。续雕后再次取消也必须有本轮的新完成行证明），并在 `resume` 时按结构化连接标识锁定原目标与开工坐标系 `origin_mpos`；
    - r112 起空跑发送记下的断点在 `send_result` 写入 `dry_run: true`，一旦空跑关闭或到期，对外状态 `can_resume` 置 `false`、`action=resume` 返回 400 `resume_from_dry_run_blocked`（“这个断点是空跑时记的，请从头重新发送”）且在建连锁存 `DryRunTransport` 后再次复核防 TOCTOU，空跑仍开着时才允许按空跑续雕（全程 `S0`）；
    - 2026-12-26 起开刻（`confirm_send` / `send` / `resume`）与试刻（`/api/material-lab/send`）支持 `require_dry_run: true`（用户在空跑确认框点确认时由前端携带，前端在确认后与自动连接后亦复查空跑状态），服务端在开连接前及建连锁存 `DryRunTransport` 后、发送第一行（含握手）之前双重核对空跑仍在启用，若期间空跑到期或被其他客户端关闭则直接返回 400 `dry_run_required_but_disabled`，绝不向设备写出任何内容（未带该字段时维持原有行为）；写入成功不证明物理停机。`0x18` 不替代硬件急停。
11. **急停作废之前的请求**（2026-12-24，技术书 r137）：
    - 运动或出光请求从收到到启动之间可能要等（刀路落盘、审批摘要、数据库锁、请求体上传、模型思考、等用户说完）。
    - 入口在任何等待之前用 `laser_contracts::request_scope::enter` 登记收到时刻（语音取这句话开始说的时刻 `ToolContext::requested_at`；同一条长连接里一次读进来的后续请求按读进来那一刻算），启动处用 `jobs::launch_estop_epoch` 与目标设备最近一次急停比较，急停在后就以 409 `estop_pressed` 拒绝，返回的计数继续供后面每一步复核。
    - 嵌套调用（审批重放、工具转发）沿用最早的时刻；**换线程执行必须带着原时刻重新登记；新增会让机器动的入口必须经 `launch_estop_epoch` 取计数，不得直接读当前计数**。
    - 急停记账由 `record_estop` 完成，先于写 `0x18` 和一切失败返回：显式目标与 `job_id` 所在设备各记一次，任务按启动预约、运行中、待确认停止依次查找；**只带 `job_id` 的急停不得牵连其他设备**，两者都查不到才对所有设备还没启动的请求生效。急停、软复位、关激光、暂停和停止走边框不受此限制。
12. **启动编号与原子作废、审批空跑核对**（2026-12-26，技术书 r147）：
    - 前端每次开刻、接着刻与试刻均生成唯一 `launch_id`（`lnch-<generation>-<nonce>`，先从 `/api/system/info` 取得服务本次启动随机生成的 `launch_generation`），后端在 `launching_workflows` 同一互斥锁与取消令牌下从收到请求起登记 `materializing` / `waiting_approval` / `connecting` / `started` / `rejected` / `voided` / `finished` 真实状态，并遵守四条规矩：
    - **① 先存好“开始刻”再出光，存不下就不刻**——启动发送线程前持记录转换锁把记录写成 `sending`（`send.rs::save_sending_record`，首次开刻、续雕、试刻及不带 `launch_id` 的调用都走这里），读写失败返回 500 且设备 0 行写出，旧断点随之失效。
    - 试刻选格与读卡也须持同一把锁读最新记录，仅更新自己的字段。
    - 未启动时只撤销仍属于本次发送的改动，还原失败由后续查询或再次开刻时重试。
    - **② MOSS 重启前的开刻请求与未批审批不得再执行**（409 `launch_before_restart` / 410 `approval_expired`，不登记进内存）；**③ 说不准刻没刻过就答 `indeterminate`**，再刻必须勾选；**④ 停哪几台由后端决定，界面不挑、不补发**（见第 13 条）。新增开刻入口必须复用这条链路。
    - 状态查询与 `POST /api/launches/void` 均接受可选 `record_id`：异代编号一律答 `indeterminate` 且不登记。重启拒绝后刷新代次并重新确认。
    - 本代次所有编号保留结论，仅最近 512 次结束保留完整发送详情。
    - 进度须同时核对编号与活动作业实例，历史详情丢失就清空并说明。
    - 无登记时只有成功读到任务记录且完整历史证明该编号未启动，才可登记作废。缺少依据则答 `indeterminate`。
    - 前端未收到回音时保持“状态未知”锁定并按 `launch_id` 查询（不把旧 `preview_ready`/`prepared`/`cancelled` 当成本次结果，删除计时与次数猜测）；一旦后端确认过 `started`/`finished`，此后不再带编号作废，`unknown` 时按任务记录显示结果；
    - 后端答 `unknown` 且尚未确认启动时先调 `POST /api/launches/void` 原子作废（未见过则记作废、排队或等审批则取消并保证不启动、建连中在临界提交点与 `commit_launch_started` 互斥、已在跑则如实返回转为跟踪），**只有后端确认已作废/未启动才允许提示“没有发出去，可以重试”并解锁**；收到 `indeterminate` 时停止自动重试、结清跟踪、提示到机器旁核实，并在工作台、创作弹层、画板、AI 预览窗、试刻与接着刻均按重复刻要求勾选“我已经换了料，或挪了位置”。
    - 按编号独立监听审批，明确拒绝或作废立即结束，断网到期未核实视作不确定。
    - 写字照片、画板与 AI 预览窗在确认与提交时均核对图案指纹和刀路 SHA，正常续雕仍要求原位确认。
    - 不带 `launch_id` 的语音、MCP 与旧调用行为不变。
    - 激光类审批批准时前端携带卡片显示的 `expected_dry_run`，空跑变化立即清空现场确认勾选；后端在批准前与重算摘要后均核对当前空跑态，不符返 409 `dry_run_required_but_disabled`/`dry_run_state_mismatch` 且保持 `pending`、零写入，`expected_dry_run=true` 执行重放注入 `require_dry_run: true` 防 TOCTOU（覆盖发送、试刻、走边框与安全动作）；
    - 安全动作要求空跑时，实时倍率写入前核对原任务的 `is_dry_run_latched()`，中途打开空跑不能替代锁存。移动、回零、解锁、设原点在新建或借用连接并包装后、登记任务和握手前复核锁存。失败时零写入，返回 400 `dry_run_required_but_disabled`，已消费的安全动作与走边框审批记为执行失败并保留该错误码。急停、软复位、关光、查询、暂停与停止走边框不受此限制。
    - 同一审批并发批准且关联登记已处于 `Connecting` 时第二次批准直接返 409 `launch_in_progress` 不执行；审批与启动编号一对一（第二个编号 409 `approval_launch_conflict`），批准失败按数据库真实状态恢复等待，先查审批记录，已执行的返回 409 `approval_consumed` 和原结果，无法确认的标 `indeterminate`。
    - 仅待批且启动绑定已失效时才拒绝审批并返回 409 `launch_not_pending`，不得退回无编号执行。
    - 继续走边框时若空跑开着或带 `require_dry_run`，须证明启动时传输层已锁定空跑（`is_dry_run_latched()`，不能用 `dry_run_policy()`）或整段功率为 0，否则拒绝（`framing_resume_not_dark`）并提示停下重走。
13. **不指明机器的急停停所有相关设备**（用户 2026-12-26 拍板，技术书 r147 ⑤，`crates/laser-api/src/estop.rs`）：
    - 不带地址也不带 `job_id` 的 `emergency_stop`，后端在收到那一刻先作废所有等着启动的请求，再同时向每台相关设备写 `0x18`，不询问、不排队。
    - 相关设备是正在刻与走边框的、停机状态不明的、正在建连的、正开着短连接的（握手、查状态、单条动作），加上现在连着的那台；局域网扫描顺路问到的机器不算，那可能是别人的。已知代价：另一台正常在刻的活也会中断。
    - 只想停一台用任务浮层里那条任务的停止按钮（带 `job_id`）。
    - **停哪几台只由 `machines_to_stop` 一处决定**。
    - 同一台只写一次，优先走任务自己的通道；每台各用一个线程，回执最多等 4 秒，没回音的如实写明，不影响别的台；派不出线程的那台等别的台都派完再就地写。
    - 握手用的短连接登记要留到标记“已连接”、长连接放好之后才放开（`park_probed_session`），中间按也找得到。
    - 正在刻的任务、待确认停止的任务或空闲长连接若已断开（写不出去，或写完发现对方已关闭），同一次按下就按它自己的设备参数重连再写一次，带 `job_id` 或明确地址的急停也一样；断掉的句柄按身份认（`DeadLinks`），别人刚换上的新连接照常用；串口重开前最多等 3 秒，既要等外层引用归零，也要等读写、实时与裸急停串口句柄都关闭（`SerialGrbl` 的释放标记最后析构），仍写不出就如实报失败，下次按再试。
    - 在刻任务的连接由发送线程在读，写出 `0x18` 后最多再看 250 毫秒确认没断才回执，这段时间不影响 `0x18` 写出。
    - 一台都没有时才用界面带来的 `startup_candidate`：连上就写、不等握手，6 秒内反复去连，到点作废，以后连上也不补发；页面打开之后用户主动断开过（`user_disconnected_at`，重新连上后清除）就不去连；断开之后才打开的页面又会自动连接，仍去连它；再没有才用 `.env` 默认设备。语音、MCP 走同一入口，随同一规则实现。软复位、暂停、倍率等其他动作的多任务规则不变。

其他固定规则：

- TCP 和串口共用有界读行。连续拼接半行满 500 毫秒后向上层返回读超时，并保留已读取的半行。已经开始的底层读取仍由传输自身的单次超时约束。上层可继续检查取消位和各阶段的截止时间。
- 生成、预览、推荐参数、反馈调参、走边框预览 G-code 都不等于启动机器。例外是 `/api/device/framing`：
  - 它真实驱动机器沿外接矩形运动，改动时按发送链路对待。
  - 2026-10-14 起默认 `power=0` 不出光（弱光需显式传 `power`），与完整发送相同做同设备占用检查、握手与 Idle 预检，运行期间登记为活动作业 `framing-…`，顶栏急停与带 `job_id` 的 `emergency_stop` 可停止；失败或被停止后保留为“待确认停止”目标。
  - 语音 / 小智只能经 `laser_workflow_tool(action=frame)` 按预览走边框（2026-11-18，技术书 r51）：范围只取预览记录的 `frame_mm`、服务端锁死 `power=0`（带非 0 功率直接拒绝）、必须 `confirmed=true` 并先过与 `confirm_send` 相同的状态与物理 SHA-256 门禁；不得开放让模型自填坐标或功率的走边框入口。
  - 走边框途中可 `pause`（`!`）/ `resume`（`~`，须确认，严格模式 R3）/ `stop_framing`（先 `!` 再取消、停稳后 0x18），只作用于 `framing-…` 作业，正式加工不得用这套暂停（r52）。
- `laser_safe_action_tool` 中 `status`、进给/功率倍率，以及走边框途中的 `pause` / `stop_framing`（只让机器停下，2026-11-18）不需要确认；其余动作必须 `confirmed=true`（或 `dry_run=true` 只返回计划），走边框的 `resume` 同样必须确认。
  - 2026-11-27（技术书 r73）：进给/功率倍率只能命中正在运行（未取消）的加工任务并经原任务通道发送，无运行中任务或显式目标不匹配直接拒绝（`no_active_job` / `override_target_mismatch` / `override_target_ambiguous`），绝不新开连接；严格模式下提高倍率需桌面审批，批准执行当刻重新核对原任务仍在运行（原任务已结束返回 `no_active_job` / `override_job_ended`，不向空闲控制器或下一件发倍率字节）；前端监视区显示状态报告 `Ov:` 倍率，非 100% 时在开刻确认框提示。急停与停止路径不受影响。
- 两点对位（2026-11-16，[api-contracts.md](../api-contracts.md) §3.13a）：
  - `/api/registration/read-position` 只走 `status`（实时 `?`），丢弃请求里的运动字段，不得改成会发 G-code 行的实现；点动沿用 `/api/safe-action relative_move` 与其确认 / R3 授权。
  - `/api/registration/preview` 只生成：原刀路先按冻结 SHA-256 核对，变换结果是新文件、新 SHA 的 `preview_ready` workflow，发送走完整门禁；变换器遇到机床坐标、坐标系切换、英制、非 XY 平面、`$` 命令等一律拒绝而不是猜测；
  - 非外部裸上传任务（`origin_source_type != "gcode"`）在落盘前按有效幅面（请求手填 → 机器档案 → 固件 → 默认 100 mm）校验变换后 `motion_extents`（超出返回 400 `job_exceeds_travel`），并继承 `layers` / `mode` / `border_cut` / `border_cut_params` / `laser_mode` 等元数据。
  - 新任务以第 2 个标记点为开始位置（`G92 X0 Y0`），前端生成前复核激光头仍在该点，软件无法保证开刻时激光头没被挪动，确认框的“对刀起点”写明这一点。
  - 画板任务同样可对位（2026-11-16，技术书 r42）：结果带画板视图，发送仍走画板确认框、`confirmed=true` 与全部门禁，内容指纹换成新刀路 SHA，不绕过重复发送防呆。
- 低功率点射（2026-11-16，技术书 r42，[api-contracts.md](../api-contracts.md) §3.13b）：
  - `/api/device/pointer-fire` 会真实出光。不变量：
  - ① 只接受工作台身份，语音 / MCP 桥 / 网关 / 审批重放不论严格模式一律 403 `pointer_fire_not_allowed`，不得加进 `ToolCatalog`、`laser_safe_action_tool` 或任何语音工具；桌面版（启用了桌面会话）里不带会话的本机回环一律 403 `desktop_session_required`（r43）；
  - ② 严格模式下只有桌面会话可用，不创建审批；
  - ③ 功率上限 S10（0~1000 标尺 1%，按 `$30` 换算）、时长上限 200 ms，越界拒绝不截断，必须 `confirmed=true`；
  - ④ 与走边框相同的占用检查、握手、Idle 预检与活动作业登记（`pointer-…`），失败或取消补发 0x18 并保留为待确认停止目标；
  - ⑤ 必须用 `M3`（`M4` 原地不出光），关光行 `M5 S0` 与开光行一起写入控制器缓冲区，不得拆成两次请求或改成“等用户松手再关”。
  - 前端默认关闭，每次点射都弹确认框，本页第一次附护目镜与反光提醒。不得把上限放宽来“看得更清楚”。
- 机器体检 · 测通信速度（2026-12-13，技术书 r108，[api-contracts.md](../api-contracts.md) §3.13c）：`/api/device/link-check` 只发 300 行补长的 `G4 P0.000000000`（停顿 0 秒，先过 `prepare_gcode_lines` 门禁），不运动、不出光；固件若拒绝该行，按短作业失败处理并补发 `0x18`；调用方限制与点射相同（只给工作台身份，必须 `confirmed=true`，严格模式只认桌面会话），不得加进 `ToolCatalog` 或语音工具；
  - 设备占用、握手、Idle 预检与失败补发 `0x18` 沿用短作业执行器。
  - 测得的上限只用于生成预览时提示建议速度，不改动速度、不参与发送门禁。
- 网络完整任务只走 Telnet；SD 脱机模式的 HTTP 只用于把文件上传到 SD 卡。
- SD 上传后核对固件返回的文件哈希；固件不返回哈希（未启用 HashFS）时**拒绝 `$SD/Run`**，任务记为 failed。软件比对通过也不能当作实机验收。
- SD 取消期间持续按脱机监控处理，即使状态报告已去掉 `SD:` 字段。`<Alarm|…>`、`ALARM:N`、迟到的 `error:N`、复位、断线或未能确认停稳均记为 `failed`，保留故障原因并尽力发送 `0x18`。
- 不猜串口号、设备 host、文件名、材料、厚度、密码、token 或用户私有路径；`resolve_connection_spec` 只在参数缺失时回退到 `GRBL_DEFAULT_PORT` / `LASER_NETWORK_HOST`，且忽略含 `<` 的占位值。
- 气泵 M7/M8/M9 门禁、急停与断线边界（2026-12-07，技术书 r95 ②③④ / r96 ①②）：
  - ① 能力完全以固件真实读回为准，**只认 FluidNC `$CD` 顶层 `coolant:` 段下的 `flood_pin`（`Present(M8)`）与 `mist_pin`（`Present(M7)`）**（读到 `coolant:` 段但无有效冷却引脚或为 `NO_PIN` → `Absent`；未读到 `coolant:` 段、仅回 `[MSG:...]`、经典 GRBL `$CD` 返回 `error:3` 或未握手 → `Unknown`），不按其他段键名猜测，也不提供用户手动放行；
  - `verify_sd_file_hash` 在固件未返回哈希时保留已加载的 `features`。
  - **气泵门禁只约束 MOSS 画板生成的刀路**（`workflow_air_gate_policy` 仅按工作流来源元数据判定，绝不按文件内容猜来源）：`source_type="draw"`（含 `layers` 及画板两点对位派生）执行生成与发送预检双门禁，发送预检能力不符拒发时提示“请重新做一次连接检查，或把该层气泵关掉”；用户自行上传的 G-code（`source_type="gcode"` 且非画板派生）含 `M7`/`M8` 照旧放行，仅在预览产物、确认快照、严格模式审批摘要与 `send_result` 附非阻断提示 `air_assist_notice`。
  - 刀路扫描与续雕模态重建共用固件一致的分词（`validate_gcode_line` / `prepare_gcode_lines` 拒绝未配对或嵌套圆括号，对齐 FluidNC 首个 `)` 结束注释；剥注释后先丢弃所有 `<= 空格` 字节再解析，识别 `M0 8`、`M\t8`、`M+ 8`、`m 8`）；`approval::record_digest_facts` 将各层气泵开关、指令与提示纳入审批签名防篡改。
  - ② 画板多图层文件**仅在至少一层启用气泵时**才在文件头（`G92` 后）与文件尾（`M5 S0` / `M9` / `M2`）写 `M9`，开气泵层在上一层关光 `S0` 后、本层首个 `G0` 空走前写 `M8`/`M7`，本层全部遍数完 `S0` 后写 `M9`；没有任何层启用气泵时整份文件不输出任何 `M7`/`M8`/`M9`（文件尾 `M5 S0` / `M2`，避免误关用户手动打开的排风扇或气泵）。
  - 断点续雕追踪 `M7`/`M8`/`M9`，断点在气泵层内时回到断点并恢复进给后、出光前补发开气泵，在无气泵层内确保发 `M9`。
  - ③ 急停（`0x18`）与主动取消（`!` → `?` → `0x18`）仍只走实时通道，**绝不在 `0x18` 前排队插入顺序 `M9`**；标准 GRBL 1.1 软复位会调用 `coolant_stop()` 关闭冷却输出，**FluidNC 软复位是否立即关闭气泵引脚需实机核对**；
  - `uses_air_assist` 仅在首行刀路（或 `$SD/Run`）真正写出后才置位，`send_result` 与 `/api/jobs/stop-targets` 共用 `needs_manual_air_off_warning` 统一判定（未正常完成且发生断线、`result_unknown` 或急停兜底失败时才提示手动关气泵），并在本次宿主进程内保留提醒于 `manual_air_off_alerts`（`stop-targets` 返回 `manual_air_off_alerts` 与顶层 `air_assist_manual_off_required`），跨后续走边框或非气泵任务保留直至操作者经 `POST /api/jobs/acknowledge-stop` 确认清除。
  - ④ 走边框（`/api/device/framing`）与低功率点射（`/api/device/pointer-fire`）永不输出 `M7`/`M8`，并在请求与 `run_short_device_job` 入口双重拦截（400 `framing_air_forbidden`）；空跑模式保留 `M7`/`M8`/`M9` 开关（激光功率仍强制 `S0`），供无光核对气泵接线。
- 紧急红条的确认条件（2027-01-02）只收紧原有门禁，不能代替现场核实、来源校验或 R3 审批。
  - 停稳与气泵确认共用 `routes/emergency.rs` 的清除范围。按编号找待确认记录，再取同编号或与该记录同机的气泵提醒。凭证绑定宿主代次、记录代次、目标与急停纪元、手动关气泵要求和完整提醒集合。同编号重入或同秒重建也要换凭证。
  - 列表先锁活动任务，再按待确认任务、气泵提醒、急停纪元的顺序读取。确认按相同顺序锁后三项，锁内重算并比对 `confirm_token`，失配返回 409 `state_changed` 且全部保留。匹配时一次移除，释放锁后再做空跑记账和句柄释放。禁止持这些锁做设备 I/O。
  - 带 `unlock_token` 的解锁要求显式目标仍连接，宿主与目标急停纪元一致。审批摘要与重放保留此条件。握手和原有门禁通过后，在标记已派发前先排空缓冲中的旧状态，再用实时 `?` 查询。两步共用 800 ms 截止时间，各最多读 16 行。排空时丢弃状态行，读超时或单次读取超过 3 ms 时结束排空，慢读返回的行仍须先分类。查询只采用发出 `?` 后读到的状态。仅无 SD 任务的 Alarm 可继续，再核验授权、纪元和取消位。条件不符、断线或状态无回应均不发 `$X`，此拦截本身不补发 `0x18`、不登记待确认停止。急停仍独立走实时通道，复查中按急停按原规则登记待确认停止。省略凭证的旧调用沿用原门禁，MCP 参数清单不变。
  - 两阶段均跳过空行和普通 `[` 开头的说明行，仍计入行数和时间。`ALARM:n` 或 `[MSG:INFO: ALARM:` 出现即禁止本次解锁，继续读完配对报警行与 `?` 状态应答。用应答更新实时状态，返回 409 要求重新核对，按下述条件归还连接。后续遇到超时、断线或脏行仍丢弃连接并清旧状态。`ok`、`error:n`、`[MSG:ERR:`、`[MSG:FATAL:`、复位横幅及未知行均按信道脏拒绝。
  - 发送前拒绝（含禁用回零和复查不再报警）仅在信道已确认干净、未派发动作、未取消且未锁存急停时允许归还长连接，仍走原有目标和占用检查。复查读到明确状态时刷新对应机器的实时状态。超时、断线或信道脏时丢弃句柄并清除该目标的旧状态。串口巡检只借用现有连接，不自行重开串口。
- 握手及配置查询后顺序信道变脏时的安全动作（2026-12-11 / 2026-12-12）：
  - `$$` 握手期间收到 `ALARM:`（不论先于设置行还是夹在设置行之间）、设置行之后收到 `error:`、或没收齐终止 `ok` 时，以及 `$CD`、`$I`、`$File/ShowHash`、`$RI`（含关闭自动上报 `$RI=0`）写出失败或期间遇到异步 `ALARM:` 未排空终止应答、复位横幅、连接断开时，信道一律记为脏（或置 `Disconnected`/`Lost`/`Alarm`，`$I` 排空窗口豁免自身 `[VER:` 行且在触发报警、复位或断连时探测不报 `laser_mode_ok` 就绪），句柄绝不归还长连接槽。
  - 正式发送与短作业的 `$I` 身份读取统一在预检阶段（`$$`/`$CD`/就绪检查之后、解除预检守卫与通知“开始”之前）执行并支持取消（地址未登记或本进程新建连时读，已连同目标的连续操作不重复读；拿到身份后走同址换机检测）；若读完后信道不干净（`!is_channel_clean_for_reuse()`）或状态非就绪，必须在预检内干净失败（不发 `0x18`、不把预览记录置 `failed`、不入 `uncertain_jobs`），返回“读取机器身份没有应答，请重新连接设备后再试”。
  - `unlock` 与运动类安全动作在脏信道上拒绝执行（“信道未排空”），不写 `$X`；`laser_off` 朝安全方向，照样写出 `M5` / `S0`，在 1.5 秒内先跳过 `$$` 欠的那个 `ok`，再数够每行一个回执才报关光成功，期间收到 `error:` / `ALARM:`、断线或超时都如实失败并补发 `0x18` 兜底（`laser_tools::send_laser_off_on_dirty_channel`）。
- 预览与目标机器绑定门禁：
  - 生成预览或综合测试卡时只要使用了机器专属数据（`param_source.kind == "machine"`、`midtone_gamma_source == "machine"` 或测试卡采用机器 `laser_class`），在 `artifacts` 与 `confirmation_snapshot` 记录 `machine_binding:{target, machine_id, display_name}`；
  - `confirm_send` 与 `/api/material-lab/send` 发送前按本次发送目标解析机器，同一 `machine_id` 放行，不一致返回 409 `preview_machine_mismatch` 拒绝发往其他机器。
  - 入口核对后，绑定还经内部键 `_preview_machine_binding` 带进发送预检：预检在 `$$` / `$CD` 之后、解除预检守卫与通知“开始”之前补读 `$I`（地址未登记或本次是新建连时才读），读完名册已反映真实机器（含同址换机），再按实际目标核对一次，不一致在预检内干净拒绝（不写刀路行、不打 `0x18`、不作废预览）；请求没带连接字段时入口跳过的核对也由这一步兜住。未用到机器专属数据的预览不受影响。
- 局域网配对 token 哈希与固定码哈希在 `AuthManager` 的 `state` 锁内同步持久化到 `settings.json`（配对、改码和撤销写盘失败中止变更，支持全部撤销；临时配对码只在内存）。令牌续期单独在状态锁外只更新已有记录，失败不阻止有效手机请求急停。配对码只允许回环签发，启用桌面会话时另须校验 `X-Moss-Desktop-Session`（403 `desktop_session_required`）。
- 后端守护线程 `moss-bg-guardian`（及显式 `POST /api/connection/presence`）在设备已连接且本机无任何运行中或待确认停机任务时定期做只读在线与实时状态检测（r100 / r101）：
  - `SerialGrbl::open` 默认 `.dtr_on_open(false)`，工作台连通后保留长连接会话 `persistent_session`（借给本机发送、走边框、点射及安全动作时重新套上当次 `DryRunTransport`，仅在正常完结且 `is_channel_clean_for_reuse()` 为真时归还）；
  - 持有已打开长会话时直接在原句柄上发单字节实时 `?`（机器非空闲或 `deferred_handshake` 待补握手时 450 ms 一轮，空闲时 1500 ms 一轮；忙碌接入的 `deferred_handshake` 连接在观察到 `<Idle>` 时自动补完 `$$`/`$CD`/`$I` 并核验 `$32=1`）；
  - 若串口未持有已打开长会话则**仅比对系统串口枚举列表、绝不在后台新开串口**（防 `CH340` 等板卡 DTR 硬件复位），Wi-Fi 网络无长会话或长会话失效时重连短查 `?`（对仅按行回包的端点回退 `$I`）且连续两次失败才判定掉线（两次之间的复核间隔会等满，守护线程被唤醒只在停机或切换目标时提前结束，2026-12-11）；发送或安全动作直接切到另一台目标时释放槽里旧目标的长连接；忙碌接入的补握手完成时先复核仍是当前连接目标，才写记住的连接；安全动作只在顺序信道干净时归还句柄；
  - 本机任务进行中或待确认停机时跳过后台探测并返回 `connected: null`（`GET /api/system/info` 的 `laser_live_status` 直接零 I/O 投影本机活动任务进度，若在途/待确认任务已置 `connection_lost` 则同步落为掉线）。

## 4. 当前边界与已知未接线项

- NV9 第三方 MCP 已接入桌面内置语音：
  - 配置命令只能来自主窗口当前实际回环来源，不提供 HTTP 管理接口；stdio 仍具有当前用户系统权限，不是沙箱，但子进程在 Unix 下通过独立进程组、Windows 下通过 `CREATE_NO_WINDOW` + `JobObject` 约束整棵进程树，HTTP 传输禁用系统代理（`.no_proxy()`）并将 `localhost` 固定解析至 `127.0.0.1`。
  - 工具默认 Ask，不因激光严格模式关闭或第三方声明只读而免批。
  - 名称、64 工具预算、停用状态在列表和调用处校验；来源会话、凭据／配置／schema 与参数绑定单次审批，改配置或撤销设备使未消费审批失效。
  - 执行前审计失败不放行；执行后写失败、超时或掉线不自动重发。
  - 详见 [第三方 MCP](../../integration/moss-external-mcp.md)。

改相关代码时先核对这些现状，不要按文档或提示词想当然：

- `laser-api` 的文字、图片、G-code workflow 预览，以及 workflow / 标定矩阵发送和断点恢复，都会调用 `laser_core::safety::evaluate_material`。PVC 与明确危险材料直接返回 `material_safety_blocked`；仅写“塑料”等成分不明描述时要求澄清。小智提示词仍负责对话层确认与实物复核，后端也会独立拒绝，不依赖提示词是否遵守。
- 画板、图片与文字预览都按机器幅面（r78 起按“请求显式 → 后端机器档案 `laser_machine_profiles[target_key].manual_travel` → 记住的固件行程 → 默认 100 × 100 mm”取值）限制尺寸；**发送前仍按当场从固件读回的实时行程复核刀路范围（`check_job_fits_machine` / `job_exceeds_travel`），后端保存的手填行程只决定界面与 AI 的默认幅面与能力摘要，绝不能绕过发送前固件行程拦截（r65 / r68 / r78）**。
  - 生成的文字、图片与画板任务均支持 `origin="center"`（激光头对准所见图案/木牌正中心，`G92 X<中心X> Y<中心Y> Z0`，结束前关光回起点）与 `"lower_left"`（左下角）：文字缺省跟随全局文字起点 `laser_text_origin`（默认中心），图片与画板缺省固定左下角、不跟随该全局设置，外部上传 G-code 传 `origin="center"` 直接 400 拒绝（r145）。
  - 居中起刻时走边框（`frame_mm` / `frame_hull_mm`）只含用户所见图案范围、不含过扫描，光栅/扫描填充实际加工时左右两头各会多走一个过扫描距离（行程复核仍按含过扫描的完整运动包络 `motion_extents` 校验）。
- 后端机器档案（`settings.json::laser_machine_profiles`）与全局走边框形状（`laser_framing_shape`）（r78 / r81）：
  - 写入走 `/api/settings` 的操作者设置门禁（`require_operator_settings_access`，仅允许经来源校验的桌面主窗口修改；局域网只读、语音、MCP 桥与无桌面会话回环一律 403）；请求未显式点名连接目标时优先取已握手目标、绝不枚举系统串口猜测其他机器档案；`machine_profiles_migrate` 仅迁入后端从未有过且未清空过的目标，避免其他可写客户端复活已清空字段或目标。
  - 非回环未鉴权调用 `GET /api/system/info` 时 `machine_profiles` 返回空对象且 `verified_connection_target_key` 返回 `null`，避免泄露串口号或局域网控制器地址。
  - 语音 `workflow(action=frame)` 在 `laser_framing_shape="hull"` 时只使用预览冻结的 `artifacts.frame_hull_mm`（并经 `framing_outline` 校验与 R3 摘要绑定），绝不信任请求自带的 `outline`，且服务端继续锁死 `power=0`。
- SVG 不可信输入边界（r80 / r81，2026-11-28）：
  - SVG 仅在浏览器内存中经 `frontend/src/shared/engrave/svgImport.js` 解析、展开与白名单清洗，再转为纯几何折线 `customData.moss_vector` 参与生成预览，绝不向硬件发数据；
  - `<use>` / `<symbol>` 展开仅接受同文档 `#id`（外部 URL、`data:`、`javascript:` 及相对路径一律丢弃），并受嵌套深度 ≤ 8、展开元素 ≤ 20000、展开数据 ≤ 10 MB（`maxExpandedBytes`）、总路径段数 ≤ 250000（`maxPathSegments`）与循环检测约束，测量前再次校验总几何字节与路径段数（防小文件大放大卡死主线程与屏幕急停按钮），展开后所有节点仍须经过元素 / 属性 / 样式白名单清洗。
  - **绝不把 `.svg` 加入后端 `IMAGE_UPLOAD_SUFFIXES`**，工作台选择 `.svg` 时在前端截断直接走本地矢量解析并内存交接给创作画板，不调用 `/api/upload`、不把原始 SVG 落盘到 `uploads/` 或由后端回传，避免存储型脚本风险；语音 `latest_upload` 仅认位图文件。
- 经审批执行的动作在消费审批的同一事务里先原子写入 `phase=running`，发送入口 `mark_running` 绑定 `job_id` 失败时拒发并写入失败终态；进程重启后，恢复逻辑把所有仍处于 `running` 或缺失终态阶段的 `executed` 审批标为失败、`error_code=result_unknown`，workflow 同时记为 failed，任何一方都不会自动重发（A-33）。
- 内置语音（NV4）以 `CallerContext::Voice` 调用工具。运动与出光（R3）**跟随 `MOSS_FUSION_STRICT`**（2026-10-07 用户决定）：
  - 开启时只生成审批（来源 `voice`），关闭时与官方接入点相同，模型带 `confirmed=true` 即执行——此时唯一的确认是系统提示要求模型先复述参数、等用户口头确认，没有桌面批准。
  - 2026-11-06 起（技术书 r18）AI（语音、小智接入点、网关）生成的每个预览都会在桌面弹出预览窗（`AiPreviewCenter`），用户可在窗内勾选现场确认后“同意开刻”或取消；严格模式开启时只能在界面同意，关闭时口头确认后 AI 仍可 `confirm_send`。
  - 文字生成工具的 `confirmed + send_after_generate` 不再顺带发送，只生成预览。
  - R4 与未分级工具（命令执行、打开应用、快捷键、打开网站）**不论开关都拒绝**（`HostBackend::always_deny_r4`），返回 `tool_not_allowed` 并记审计 `voice:<设备>`；工具清单与严格模式下的接入点相同（`laser_host::voice_tools_list`）。停止类动作照常立即执行。
- 语音抢跑闸门（2026-11-13 n86，规则见 [`AGENTS.md`](../../../AGENTS.md)）：
  - `moss-voice-server::conversation` 的 `TurnGate` 允许对话任务在确认用户说完之前先开跑；大模型发起的每批工具调用（含退出工具与 n144 `voice_timer_tool` 的 `set`/`cancel`）执行前都等 `Turn::wait_release` 放行，`hold_llm` 轮次（对正在播的回答插话）以及主/备模型当前实际启用上游服务端原生联网搜索（`Llm::uses_native_web_search()`，n205）的轮次连大模型请求也先等 `TurnGate` 放行；
  - 会话放弃这一轮时任务原地等待被中止，`ToolLatch` 保证“已开始执行工具”与“作废重来”只发生其一，同一工具不会被执行两遍。
  - 新增由大模型触发、有副作用的执行路径必须排在闸门之后；只有整句停止快路径（§4.1）可以不过闸门。
- 记住的连接（n73 / r99 ①，`laser_verified_connection`）只来自工作台身份的真实握手成功；仅在 `laser_connected=true` 且调用方没给任何连接参数时补上，补全发生在门禁之前，审批与发送前握手、SHA 重算照旧绑定补全后的目标。
  - 当工作台主动断开或掉线使 `laser_connected=false` 时，语音、小智 MCP、网关及无桌面会话外部本机请求等非桌面手动发起方不得使用记住的连接（或重放该已断开目标）开连接，统一返回“设备已断开，请先在桌面工作台连接设备”（`laser_not_connected`，停止与急停动作除外）；桌面手动发送与走边框仍可用，并在真实握手与预检通过后将该目标重新标记为已连接。不得让语音或接入点自己的检查改写它。
- 临时参数（n73，`manual_params`）只影响这次生成的刀路，范围与反馈调参相同（功率 1~100%、速度 100~6000 mm/min、遍数 1~5），显示在预览里，发送仍须确认；不得放宽范围或绕过材料安全门禁。
- 统一工具清单（2026-11-28 r76 合并原 n72 精简/完整双清单，移除 `mcp_full_tool_list` 开关）：`tests/golden/mcp_tools.json` 为唯一 schema 来源，8 个激光工具使用面向意图的中文说明；修改工具说明时不能把需要 `confirmed=true` 的动作写成“不用确认”（急停在执行层要求 `confirmed=true`，只是不需要先问用户）。
- 工具开关（NV8，`mcp_disabled_tools`）只能减少可用工具：
  - 关闭的工具在接入点与内置语音的清单和调用两处都拒绝（`tool_disabled`，不触达后端）。
  - `laser_safe_action_tool`（停止、急停）列在 `ALWAYS_ENABLED_TOOLS`，后端与语音中心都不允许关闭；新增停止类工具时须同时加入该列表。
  - 内置语音专用的计时提醒工具 `voice_timer_tool`（n144 / n150，不涉激光、无审批卡、每台设备最多 5 个、仅存内存且重启 MOSS 或内置语音服务后丢失［停机时逐条记 `DiagSource::Xiaozhi` 警告事件］、到点只向发起设备播报、正在对话时等本轮结束再播不打断、自动聆听安静期可播且不被紧随 `listen start` 打断、开口前被打断/失败保留队首冷却重试至多 3 次、WebSocket 优雅关闭前仍有未播提醒先推屏幕 `Alert` 再断开、设备离线/撤销记事件绝不改投他机）默认开启，也可经同一 `mcp_disabled_tools` 关闭（语音中心仅在内置模式显示）。
- 小智接入点的工具分级在 `laser_contracts::tool_risk`（R0 只读、R1 生成、R2 降低风险、R3 运动或出光、R4 永不开放）。严格模式下接入点对 R4 与未分级工具返回 `tool_not_allowed`，R3 交给执行层生成审批；新增 MCP 工具时必须同时补分级，否则 `laser-mcp` 测试失败。
- 严格模式下桌面端通过 `get_desktop_session` 携带 `X-Moss-Desktop-Session` 放行；不带桌面会话头的普通本机回环请求返回 403 `strict_mode_blocked`。
- `audit_log` 自 2026-10-06（P1-08）起由审批服务与接入点写入：审批创建 / 批准 / 拒绝 / 过期 / 执行 / 失败、模型自填 `confirmed` 被删除、R4 拒绝、严格模式拦截。创建、批准、执行三步与审计在同一事务中，审计写不进去就拒绝（R3 不放行，状态不变）；拒绝、过期、失败与停止类动作不依赖审计。
- 历史 `jobs` 与 `text_tasks` 表已在 schema v26 删除（`auth_pairings` 等 7 张废弃表已在 schema v18 删除）；进度只在内存中的作业注册表与 workflow / calibration 记录的 `send_result` 里。
- S1-09 Android 实际来源（`http://tauri.localhost`）必须经安装设备核验，不得用 APK 构建通过冒充实机来源验收。

### 4.8 激光 AI 自主测试隔离、L1 只读白名单与 L2 真机空跑强制门禁（LA / LB，2026-11-27 / 2026-11-28）

- **L0 模拟机完全隔离（`scripts/laser-bench/laser-sim-bench.mjs`）**：每次运行在系统临时目录新建独立运行目录，覆盖 `HOME` / `APPDATA` / `XDG_DATA_HOME` / `LASER_MATERIAL_PARAMS_FILE` 并清除外部真实设备环境变量，仅启动独立的 `moss-host serve` 进程对接监听 `127.0.0.1` 随机端口的回环 GRBL/FluidNC 模拟器（`sim-grbl.mjs`）；绝不触碰用户日常运行目录、真实连接配置或任何真实设备。退出与信号清理阶段必须等待子进程退出后再清理临时目录。
- **L1 真机只读白名单与忙碌拦截（`scripts/laser-bench/laser-readonly-check.mjs`）**：
  - 仅访问本机运行的 MOSS 回环接口（拒绝任何非回环 URL），沿用现有鉴权规则、不新增绕过鉴权的入口。
  - 全部 HTTP 请求在发出前强制经 `assertReadOnlyRequest` 白名单校验，仅放行 `GET /api/{health,system/info,jobs/stop-targets,ui/runtime-config,ui/serial-ports}`、`POST /api/connection/check`（只发 `$$`/`$CD`/`$I`）以及 `POST /api/safe-action` 中**唯一合法的 `action="status"`**（禁止任何运动/功率/`confirmed` 字段）；
  - 所有发送、走边框、点射、移动、倍率、急停、软复位、解锁、回零、改设置等请求一律在网络调用前直接抛错拒绝。
  - 预检发现任何运行中或待确认停机任务（`/api/jobs/stop-targets` 非空）时立即中止且不碰设备；归档全量脱敏令牌、绝对路径、真实设备 IP 与串口名。
- **L2 真机空跑强制约束与开关门禁（LB2 / LB3，融合技术书 `r75`）**：
  - **单开关授权（用户 2026-11-28 明确决定）**：`laser_dry_run_enabled` 默认关闭、重启不继承；仅允许经 `require_operator_settings_access` 校验的桌面主窗口（`X-Moss-Desktop-Session`）在弹窗确认后开启（60 分钟自动过期关闭，随时可手动关闭）。局域网、语音、MCP、网关、审批重放、无桌面会话回环与携带 `X-Moss-Bench` 头的脚本一律 `403` 拒绝开关。L2 另须一次性空跑授权，原审批规则照常执行；**真机出光永远由用户手动执行**，急停 `0x18` 照常走实时通道不受影响。
  - **最底层强制改写与高风险快速指令拦截（`laser_device::DryRunTransport` + 发送预检 + SD 脱机上传 `sd_offline_upload_payload`）**：
    - 覆盖所有发往激光机的顺序写入出口（流式任务、已有 G 码上传、续雕模态头与正文、走边框、点射、点动、回原点、安全动作及 SD 脱机上传）。开启期间：
    - ① 所有 `S` 字改写为 `S0`，无 `S` 的 `M3`/`M4` 补 `S0`，任务开头补 `G21 G94 G1 M5 S0 F<折算上限>`（同时消除上电默认 `G0` 与残留 `G20`/`G93`）；
    - ② 所有 `F` 钳在折算上限内，`G0`（含 `G53 G0`）改写为 `G1 F<折算上限> S0`，裸 `G53` 与复位后无显式模态的坐标行自动补 `G1 F<折算上限> S0`；实时倍率字节照常放行，但下发 `F` 上限按 GRBL/FluidNC 最大进给倍率 200% 折半（`dry_run_max_feed_mm_min / 2`，可配范围 `300–5000`、默认 `2000` mm/min），保证 200% 倍率下实际物理速度仍不超过上限；
    - ③ 发送预检（`check_gcode_lines_for_dry_run`）直接拒绝含 `G28` / `G30`（回预存位置，按快速速度移动；`G28.1` / `G30.1` 仅存位置不运动，放行）、`G93`（反时间进给）、`G20`（英制单位）或外部固件文件/宏执行（`$LocalFS/Run`、`$Macro`、`$RM`、`$N0=`/`$N1=`、外部 `$SD/Run`）的任务；若传输层兜底仍遇到此类指令，替换为无运动注释 `; dry-run blocked <code>` 并记录带来源标签的告警事件；`$H` 机械回零按固件自设回零速度执行、保持放行；
    - ④ 打开连接时若空跑已开启，该连接锁存空跑策略直到关闭，防止任务中途到期或关开关导致半途出光；
    - ⑤ 行程与越界检查照常生效不放宽；
    - ⑥ 拦截与改写按固件读法取数：固件先剥掉空白与 `(...)` 注释再读数字，`G2 8` 是 `G28`、`F1 0000` 是 `F10000`、`S2 00` 是 `S200`，被替换的字连同夹在数字中间的空白与注释一起换掉（`laser_device::dry_run::scan_word_value`，2026-12-11）。
    - 发送前按 `$30` 换算功率（`rescale_gcode_line_s`）用同一读法，括号与 `;` 注释里的 `S` 不动、注释之后紧跟的 `S` 照常换算。
- **固件 `$22=0` 回零拦截（LB1）**：`laser_tools::execute_laser_safe_action_with_gate_cancel_and_dispatch` 与 `laser_device::DeviceConnection::home_cancellable` 在握手确认 `homing_enabled == Some(false)` 时直接返回 `homing_disabled` 拒绝，不发 `$H` 也不触发急停兜底；未报告（`None`）时保持原有行为。
- **测试来源标签只收紧、不授权（LB4 / r140，2026-12-25 / 2026-12-26）**：
  - `X-Moss-Bench: readonly|dryrun` 由 `routes.rs` 与 `server.rs` 共用 `parse_bench_header` 解析（支持 `Absent` / `Valid` / `Invalid` 三态），写入 `ProcessTrace` 来源标记并在后端统一收紧门禁、**绝不授予任何权限**：
  - ① 带 `X-Moss-Bench: dryrun` 时，凡会让机器运动、出光或发送刀路/控制指令的动作（`/api/workflow` 的 `confirm_send`/`send`/`resume`/`frame`、`/api/text-task/send`、`/api/material-lab/send`、`/api/device/framing`、`/api/device/pointer-fire`、`/api/device/link-check`、`/api/safe-action` 中除只读与停止外的动作，以及 `/v1/approvals/{id}/approve` 的激光类审批重放）在入口单点与建连锁存 `DryRunTransport` 后双重校验空跑已开启（且句柄已锁存空跑策略 `DeviceTransport::is_dry_run_latched`，默认 `false`），任一不满足返回 HTTP 409 `dry_run_required`、零字节发往设备（防止空跑 60 分钟到期或中途关闭后变真出光）；
  - 后端在 `/api/system/info` 与 `/api/settings` 显式声明能力字段 `laser_bench_run_lease: true`，L2 脚本与统一命令 `scripts/ai-test.mjs` 预检均强制核验该字段为 `true`（缺失或非真一律阻断并提示“请先更新 MOSS”，防新脚本连旧版后端空跑到期变真出光）；
  - ② 带 `X-Moss-Bench: readonly` 遇上述动作一律返回 HTTP 409 `bench_readonly_blocked`、零字节发往设备；
  - ③ **审批不丢标签**：严格模式下携带任何 `X-Moss-Bench` 头的运动/发送请求禁止创建桌面审批（返回 HTTP 409 `bench_approval_not_supported`），避免审批记录剥离标签并在空跑到期后被桌面正常批准成真出光；已有激光审批若被带标签调用 `approve` 仍在消费前拦截，不消耗用户待批单；
  - ④ **非法/重复头 fail-closed**：`X-Moss-Bench` 存在但值为空、无法识别、含逗号多值或出现多个头时，运动/发送类请求返回 HTTP 400 `bench_tag_invalid` 且设备零写入，开关空跑设置同样 403 `bench_cannot_toggle_dry_run`；
  - ⑤ 急停 `0x18`、软复位、暂停/停止走边框、取消、关激光（`laser_off`）与只读 `status` / 连接探测照常放行；不带该头的正常请求行为完全不变；
  - ⑥ 空跑开启期间全部激光记录（含手动操作）统一附加 `dry_run: true` 与「空跑模式」。
- **L2 一次性空跑授权（r144，2026-12-26）**。
  - 只准本机对已握手、实时空闲且没有活动、启动中或待确认作业的设备开始一轮。
  - 编号放在 `X-Moss-Bench-Run`，绑定规范化目标和急停纪元，入口、建连锁存和顺序写入均复核。
  - 心跳超过 3 秒、目标或无目标急停、取消、运动失败、结果未知、保存失败、待确认停机、关开关或到期、主动结束和退出都会永久作废。
  - 作废先置原作业取消位，普通作业走实时保持与复位，点动、回零或普通停止超时走锁存急停。只操作登记的同一活动作业。
  - 已经下发动作且原 TCP 明确断开时，在释放该作业的独占槽位之前只向原目标重连一次，唯一写入为实时复位，不重发动作，不双开串口，收到横幅仍需现场确认。
  - 点动前须重新确认 Idle，点动后必须等同步 ACK 和 Idle。
  - 仅在确认尚未尝试写入动作指令时撤回本次登记并报告“没有发送”。写入出错也不能推断零写入。
  - 运行日志记录授权作废原因（含心跳到期）和监护急停发送失败，不写授权编号、设备地址或传输错误原文。
  - 未确认停机时保留待确认任务，报告优先提示“可能仍在运动，请到机器旁确认，必要时按实体急停”。测试标签禁止代点现场确认。
  - 计划取消后须操作者在机旁确认停稳并在界面确认，再用新授权按已证明的行号续雕。主机掉电或物理断线时软件无法保证送达。
- **空跑回执诚实、确认框醒目提示、数字孪生未连禁轮询与后端同址换机清档案（2026-12-13）**：
  - 空跑开启时，工作台、画板 `SendConfirmDialog`、材料实验室、AI 预览与审批中心 5 处开刻 / 续雕确认框顶部统一醒目提示「空跑模式：本次强制 S0 不出光」，限速文案同时写明折算 200% 倍率后的实际下发 `F` 值；`POST /api/device/pointer-fire` 与 `POST /api/device/framing` 在空跑下执行必须如实返回 `dry_run: true`、`laser_on: false`（点射 `power: 0`），绝不谎报出光。
  - 数字孪生页（`TwinPage`）同步外设能力、实时状态与发起 `POST /api/safe-action {action:"status"}` 采样前必须校验 `connectedTargetMismatch` 与通道连通态：所选通道未连接或与已连通通道不一致时禁止画实时坐标与外设、自动停止并禁用 2 秒轮询，防止反复打开未握手串口触发 DTR 复位或覆写全局连接摘要。
  - `/api/connection/check` 完整握手读到有效固件身份且与机器名册该地址原登记身份明确不同时，由后端直接清理该 `target_key` 的 `laser_machine_profiles` 并持久化清空墓碑，不依赖前端可写权限或首次 `/api/system/info` 时序（防止手机只读端换机后残留旧机手填行程与加速度）。

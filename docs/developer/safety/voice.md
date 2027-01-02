# 内置语音、模拟联调、录音与声音克隆安全规范

> 所属总入口：[`safety.md`](../safety.md)（本文件保留原 `§4.1`、`§4.6`、`§4.7`、`§4.9`、`§4.12` 编号）。

### 4.1 语音授权与停止修补

**内置语音口头确认（2027-01-02，n272 / n273）**

- `HostTools` 的普通调用和完整结果调用统一经过 `conversation::laser_consent::dispatch`。宿主按 `laser_contracts::tool_risk` 和实时严格模式分流。严格模式沿用桌面审批，关闭时 R3 缺少有效同意返回 `confirmation_required`（引导用户说“确认”或对应动作），不调用激光工具；拒绝原因区分机器没连接、任务不存在、参数多余、本轮读过外部内容和等用户确认，忽略多带空值字段并兼容 `confirmed` 字符串形式。停止、暂停、停止走边框和取消不排在授权锁后，也不经过口头确认；同一轮 `cancel` 仅清旧询问与候选、不封锁本轮，急停与关激光封锁整轮。
- 预览成功从宿主完整结果登记任务编号（采用调参建议成功在锁外构建后从 `adopted_workflow_id` 登记新任务的开刻与走边框，不取旧 `workflow_id`）；本轮只要发起预览类工具，不论成败均先作废旧询问。回零、解锁、移动、设原点、续雕、继续走边框、采用调参建议先传未确认参数登记。只认播放泵发完音频、等完缓冲并正常结束的单一动作询问；前文刻字复述里的问号不拒签（未加引号复述以“吗/呢/么”结尾且含修改或确认词时仍拒签），另有确认或选择问句（如“还是/是否/要不要”与多问句）仍拒签；只认最后一问，不解析提醒句里的“或”（2027-01-02 用户确认接受的代价：前文出现“走边框或直接开始，确认开始吗？”后说“确认”会按最后一问“开始”执行）。一次同意只执行一个动作，执行后仍允许登记并签收下一问（走边框成功自动登记同编号开刻，解锁成功自动登记回零）；本轮未新登记候选且未调用预览类工具时，仅当用户本轮整句为含糊附和（嗯/嗯嗯/好/好的/行/对/是的/可以/没问题/好吧/行吧，可带句首“小智”）或符合明确同意，助手直接重问同一仍有效动作才续签原询问，其余（改参数、换内容、拒绝或无用户文字）一律作废。开刻与走边框允许询问时在跑的任务提前正常结束，出现新活动任务则失效；继续走边框仍绑定原任务。移动须按返回问句念出坐标、方向、距离与指定速度。
- 下一轮真实语音以最终识别经现有同音纠错并去掉空白与标点（含顿号）的整句为准，**只认含明确词（确认/确定/同意，可带“我”前缀或“了”后缀）或与询问一致动作名（如开始/可以开始了/可以刻了/可以走边框了/开始走边框/继续刻等）的整句**（允许有限前缀与句尾“吧”，前缀本身不构成同意，“请”仅接动作，“小智”后直接跟明确词或动作名不要求停顿）；单独的“嗯/嗯嗯/好/好的/行/对/是的/可以/没问题/好吧/行吧”以及“可以……吧”“确认要/确定要……吧”“开始了/开始了吧”“确定吧/同意吧/确认了吗/确认了吧”、否定、推迟、修改、疑问与反问一律拒绝（“确认吧”“好，确认吧”放行），确认轮判定与消费共用同一规则。加工中调高进给或功率例外，用户当句须整句说出调高项及 1% 或 10%，不匹配时返回例句。播完起 60 秒、新轮次、换设备、断线、急停、新正式预览入库或被询问任务雕刻内容/冻结摘要变动都会使旧授权失效；同编号刀路后台落盘冻结、补写 SHA、草稿转正/回滚、改名、更新时间与画板自动草稿不使询问失效（`laser-runtime::preview_watch`）。未执行工具且因“不是对小智说的”、低音量按旁人丢弃、无识别内容或思考中续说合并结束时归还询问且不重置 60 秒，合并后按整句重判；“再说一遍”完整重播未过期且仍有效的原询问时恢复询问并从重播结束重新计时。
- 搜索、天气、新闻、RAGFlow、知识库资料、本机 Agent（`agent_codex` / `agent_claude_code` 等）、外部 MCP、设备自报工具和视觉内容按不可信外部数据处理并加标记。规则 4 只禁止当轮执行 R3，仍允许当轮登记候选并签收询问；同批并行调用先判定，本轮后续调用和切备均不能恢复授权。上一轮有未过期询问且本轮用户原话判为明确同意时，本轮关闭原生联网参数（热切换开关不漏标）、跳过资料检索并原地剥离历史留存照片；模型若在该轮又主动调用外部工具仍禁止执行。后台播报不给工具，也不能产生授权。固定路由没有已放行轮次凭据时不能执行非严格 R3。
- **授权点之后边界（2027-01-02 裁定）**：60 秒期限只在工具入口消费同意那一刻判断，不放进 `live` 回调，避免刀路落盘或校验较慢把已消费同意判为过期。转发至 `require_r3_authority` 时经 `live` 回调复核轮次未被打断、实时连接/急停纪元/活动任务及预览目标仍有效（走边框跨线程转交一并传递回调）；`require_r3_authority` 授权通过后到打开连接之间不再复查 60 秒、新预览与严格模式，由既有发送链路在打开连接前复核急停纪元与会话撤销。只申请桌面审批的语音请求在转发途中遇到关闭严格模式返回 409 `confirmation_required`，不得转为直接执行；后端明确拒绝（如行程超限）会消耗本次同意，须重新确认。
- 小智协议没有扬声器播放回执。服务端能核验下发与打断，不能证明实际听见，也不能凭语音识别验证说话人身份。

- WebSocket 握手和两种路径的 OTA POST 在解析参数或正文前拒绝任何带 `Origin` 的请求（403 `origin_not_allowed`），自动允许开启时也不登记。OTA GET 只返回固定文字。
- WebSocket 未授权连接不占用正式名额，按实际对端 IP 限 4、全局限 16；登记会话成功后才转入正式 64 个名额。超时、取消、鉴权失败或断开均归还名额。OTA 所在 HTTP 端口全局并发 64、每 IP 16，忽略转发头。
- 设备 token 校验后还需注册当前 `device/client/session`。
- 撤销使所有旧会话标记永久失效，会话循环检查后关闭连接；重新允许只能建立新会话。
- 工具执行入口再次检查，尚未消费的该设备审批同事务过期，预检或排队期间失效的语音发送不启动加工；但已通过入口校验的急停动作（`emergency_stop` / `soft_reset`）在建连与写出之间遇到语音许可撤销时仍照常写出 `0x18`，绝不因中途撤销阻断停机。
- 独立无宿主模式运行 `laser-mcp`（无 `moss-host` / `ApiService` 后端实例）时，`dispatch` 直接调用无状态单次 `laser_tools::execute_laser_safe_action`，进程内不存在跨请求共享的 `ApiService` 活动作业表、每目标打开锁或急停纪元表。已经执行的指令不因撤销自动撤回，桌面停止能力始终保留。
- 新设备在 `pending` 态跑过开机 OTA 后被桌面允许时，仅在同时满足四项条件时放行无 token WebSocket 直连（n133）：
- ① 状态为 `allowed`；
- ② `client_id` 非空且与绑定记录严格一致；
- ③ `decided_at` 存在且距当前不超过 7 天（`TOKENLESS_GRACE_SECS`）；
- ④ 允许后尚未完成过已绑定的开机 OTA（`info_at` 为空或早于 `decided_at`，每次允许后首次绑定 OTA 签发 token 即关闭宽限期，正文为空或超过 8 KiB 仍更新 `info_at`，保留原 `info_json`；写入时复核绑定和允许时间，避免旧请求影响新授权；无 token 宽限会话内通过 MCP `self.get_system_info` 刷新设备信息走 `SNAPSHOT_INFO_LIVE`，只更新 `info_json`、不改写 `info_at`，避免在线刷新提前关闭宽限期）；携带无效或过期 token 的连接照旧拒绝，且无 token 会话不下发拍照识图能力。
- `auto_allow_devices` 默认关闭，只允许在经来源校验的桌面主窗口经局域网信任确认后开启，且只对开启后新连入的陌生设备生效，不自动放行存量 `pending` 记录和已 `revoked` 设备。
- 待允许设备遇到同编号、不同非空 Client-Id 时持久标记冲突，桌面允许时数据库在同一条更新里检查冲突标记与打开确认框时的 Client-Id，身份变化拒绝并刷新。无冲突待允许、身份冲突各限 64 条。仅淘汰普通待允许记录。冲突已满又发生争用时，同一事务删除新争用的待允许记录并提交，返回 `voice_device_conflict_limit`，保留全部已有冲突。满额删除不写手动允许表，防止未认证来访无限增加记录。自动允许在同一条 UPDATE 内检查冲突总数，满额时暂停，腾出名额后只对后续新设备恢复。已允许设备保持原绑定与会话。
- 可移除 `allowed` / `pending`，仅有身份冲突的 `revoked` 设备也可移除。移除冲突记录后，编号单独持久保存，未重新登记前不显示、不能允许。即使自动允许已开启、服务重启或新登记又被淘汰，仍须手动允许或成功通过 USB 配网绑定。
- **已知限制**：冒用者持续来访时，移除重连会再次冲突。普通板子可通过 USB 配网绑定。ESP32-P4 不支持 USB 自动放行，须先把冒用设备移出网络，再移除记录、重连并手动允许。

- 停止快捷通道在大模型前匹配代码中固定的停止词表（`fast::is_stop`，不开放远程修改，且与 `laser_safe_action_tool` 一样不可关闭）：流式中间识别或最终识别经同音纠错后**整句**等于停止词（或连说、带句尾语气词）即触发一次 `FastStop`，不等待最终文字或声纹；带否定或停止词仅为长句一部分（如“不要停”“停止之后怎么办”未先整句命中）不走快捷通道。
- 命令词模型（n101 / n114）只在思考中新的一阵声音里听到停止词时不等识别直接急停；刚说完那句尾音里报出的停止词交给识别文字判断，带否定（“别停”“不要停”）或“暂 / 等”的不算；“暂停”不是停止类命令词（它对应可恢复的 `pause`，不映射为不可恢复的 `0x18` 急停复位）。
- 工具开跑后、开口前用户说“停”照样识别并急停；工具粗筛永远保留 `laser_safe_action_tool`。
- 常用只读快捷通道只调用 R0 只读工具；查询失败时只播报闭集安全短句（`read_failure_speech`），不朗读可能含设备地址或英文报错的工具原文；发送行进度不冒充物理加工完成，缺少实测速度时不编造剩余时间。自定义识别热词 `custom_hotwords` 去重后最多 64 条、单条 ≤32 字符、总计 ≤4096 字节并拒绝控制字符。
- 无活动任务时需已明确配置的目标与现有 `confirmed` 契约，多任务未指定目标不随机选择；状态查询失败不等于任务失败，也不等于停机。
- 界面持续重试并保留急停，请求写入成功只显示“已发送，停止未确认”。

本地判停在独立工作线程运行，事件循环不等待 IPC；队列和并发线程有界，排队到响应超时关闭异常会话，旧录音轮次的结果丢弃。不能宣称被阻塞的模型计算一定已被强制终止，也不能以软件通过代替实体急停或实机性能验收。

### 4.6 模拟联调轮次、测试时间窗与本机调试入口门禁（VA / VC，2026-11-27）

- **模拟轮次工具执行门禁（`moss_voice_server::sim_guard`）**：
  - 所有经文字直通注入、处于测试时间窗内或经数字音频对照注入的轮次均标记 `simulated = true`，不能代替真人做任何授权。
  - 拦截判断位于工具执行入口（`conversation::Turn::tools_future` 调用 `tools.call` / `device.call` 之前），不依赖提示词；即使严格模式开启，也在创建桌面审批之前直接拒绝，无法借由审批路径放行。
  - 一律拒绝的工具包括：激光发送、续雕、走边框、绝对/相对移动、回零、解锁、实时倍率与 `laser_safe_action_tool` 中除 `status` 以外的全部动作、校准矩阵发送、家居控制、本机 Agent（`agent_*`）、固件/唤醒词推送、设备重启、`play_music`（VE4：整体测试及模拟轮次期间不播放音乐以免干扰后续串行测试）以及 `voice_timer_tool` 的 `set` / `cancel`（n144：模拟轮次仅放行 `list`），并把拒绝原因如实返回大模型；预览生成、状态查询、设备信息读取以及音量/亮度/主题等设备自身无风险控制照常放行；
  - 其中模拟轮次新建的 `preview_ready` 激光预览在结果返回给大模型后由服务端自动静默取消，避免在桌面端弹出并残留测试预览确认窗。
  - 常连待机态（MQTT 未唤醒开 UDP 音频通道）下进行的文字直通注入仅在服务端验证对话、设备 MCP 与合成链路，不下发 `stt` / `tts` / `emotion` / `goodbye` 给待机设备，防止无声却把固件误推进“聆听中”状态。
- **模拟拍照与上传（n263 / n270）**。模拟轮次和测试时间窗默认禁止所有来源的拍照和看图；只有桌面主窗口打开「允许 AI 测试看照片」长期开关（`builtin_local.debug_camera_view_enabled`，依附于本机 AI 调试开关）时才放行，不再逐次授权，关开关立即作废在途抓拍与识图。仅模拟下发小智 `self.camera.take_photo` 时在 `question` 前附加 `__moss_camera_simulated__:<票据>:` 随机票据（真实问题开头与保留前缀冲突时由设备链路转义一次并原样还原），USB 和局域网抓拍不签票。15 秒内验票一次，校验设备、会话、轮次、调试授权代次、看照片开关代次和原问题。工具结束、超时、被打断或手动关闭开关即失效。无效票据不得改走真实拍照。模拟照片不进对话历史（成功看图时仍遵循用户开启的过程记录附件设置），设备回显在截断前去票，模型、过程记录与日志不含系统追加的票据。
- 数字注入静音、取消、断线和超时与正常交接均成对清除数字标记与令牌代次。真实轮次中途开窗后仍逐轮复查个人上下文授权。
- **模拟轮次停止快路径与记忆隔离**：
  - 模拟轮次命中“停 / 停止”快路径时，先经 `laser_host::voice_has_active_laser_job` 实时核查是否存在活动激光任务；有任务（或探测不可用按保守策略处理）时绝不向激光机发送 `0x18` 急停，仅在记录中写入“模拟轮次的停止命令未执行”；确认无任务时按原快路径运行以验证响应链路。
  - 模拟轮次在 `voice_chat_logs`（`simulated = 1`，测试时间窗内另标 `bench_window = 1` 并显示“模拟（整体测试）”）与实时记录中显式标识，并由独立的 `Session::memory_history` 隔离——长期记忆、人物资料、声纹登记与用户档案提取全部跳过模拟轮次。
- **整体测试时间窗安全锁（VC1 / n150，`BenchWindowStore`）**：
  - 电脑外放音频（含自动唤醒录音）经小智真麦克风回采时会被服务端视作真实音频输入，因此脚本在**外放唤醒词或语料之前**必须先通过 `POST /debug/v1/bench-window` 打开目标设备的测试时间窗（默认 30 分钟、硬上限 60 分钟；设备离线或刚退出断开时带 `allow_offline: true` 预置待激活时间窗，新会话连入发 `hello` 前即自动激活锁定，防止唤醒首轮出现未上锁空窗）。
  - 时间窗开启期间，该设备的**全部真实音频轮次**强制升级为 `simulated = true`（受上述 `sim_guard`、停止快路径、记忆与声纹隔离同等保护），同时桌面语音中心展示醒目“整体测试中（物理动作已锁定）”标记与“立即结束测试”按钮（经主窗口 `voice_device_request({deviceId, request:"close_bench_window"})` 立即解锁；即使在两个窗口切换间隙点击也会置全局 `user_stopped` 标记并清空全部待激活预置，服务端对后续任何设备或通配 `"*"` 的 `open`［含 `allow_offline` 与其他设备自动挂载］一律返回 403 `bench_window_user_stopped` 拒绝重开，直到用户在桌面重新开启联调开关授权）。
  - 时间窗在 4 类条件下自动关闭并写诊断事件：脚本主动关闭或用户点按钮、到达 `max_minutes` 超时、设备断开、调试开关关闭；脚本须在 `finally` 中兜底关闭。
- **数字音频注入对照与 AI 联调提示词边界（VC2 / VD6）**：
  - `POST /debug/v1/devices/{device_id}/inject-audio` 仅用于对比外放与服务端直注识别差异，**必须同时通过回环/令牌鉴权且目标设备当前会话已打开测试时间窗**（否则返回 403 `bench_window_required`），其触发轮次恒为 `simulated = true`（外放经真实麦克风进入的轮次在开启完整过程记录时写入 `logs/process-trace/<date>/voice-files/` 并由脚本标为 `input_source: "e2e_playback"` / `label_source: "e2e-playback"`）。
  - 左侧「AI 中心 › AI 测试与验收」复制的提示词由纯函数 `buildAiBenchPrompt` 生成，绝不包含调试令牌、API 密钥、设备 token 或本机绝对路径，并禁止修改语料迁就测试或自动应用识别候选。
- **本机调试入口门禁（`moss_voice_host::builtin::{ai_test,debug_inject,tts_bench}`、`moss_voice_server::debug_api`，2026-12-25 n259 / r141 取代 n136“入口放语音侧”）**：入口监听与 `DebugApiGate` 上移至第 4 层宿主 `moss-voice-host`（随桌面程序生命周期存在，独立 Tokio 运行时 `moss-debug-api`，内置语音未启动或处于官方小智模式时照常监听；`moss-host` 与 Android 不含该 crate），严格绑定 `127.0.0.1`（绝不监听 `0.0.0.0` 或局域网，不挂在 `laser-api` 上；宿主自环 SSRF 保护集合始终包含该调试端口，语音服务停止时绝不清空）。
  - 语音服务仅交出其专属路由（`/debug/v1/devices*`、`bench-window`、`turns`、`process-trace`、`tts/*`）供宿主动态挂载，语音未运行时返回 503 `voice_service_not_running` 与 `next_step`。
  - 所有路由在提取请求体前由统一中间件校验：① 对端为回环地址；② `Host` 头精确匹配当前实际监听端口的回环主机（`127.0.0.1:<port>` / `localhost:<port>` / `[::1]:<port>`，缺失、重复或端口不符一律 403 `host_not_allowed`）；③ 拒绝携带 `Origin` 请求头的浏览器跨源访问；④ 并发上限与分路由请求体上限（常规 JSON 64 KiB、`inject-audio` 2.4 MB、`chain-test` 8 MiB）。
  - 设置项 `builtin_local.debug_text_inject_enabled` 默认关闭，仅允许经来源校验的桌面主窗口（`voice_local_save` / `voice_device_request`，入口校验 `require_main_window`）在弹窗确认后热启停（内置语音与官方小智模式均可开启）；开启时在 `<runtime>/debug/voice-debug.token` 以 `0600` 权限原子写入 32 字节随机令牌，手动关闭时立即作废删档、停监听、取消测试并关闭全部测试时间窗。
  - 接口采用常量时间 Bearer 令牌校验，不提供直调工具、改设置或下发设备命令操作，不开放真出光、固件/唤醒词推送、家居控制与真实生图；全入口同一时间仅允许 1 项模型/整链/离线合成测试（单飞锁 409 `test_busy`），存在活动激光任务、激光状态未知（`None`）或进行中真实语音对话时一律 409 拒绝且 0 外发；响应严格脱敏（不含密钥、URL、本机路径、设备地址、音频、识别原文与回复原文），客户端断开立即触发取消并释放锁。
- **调试授权、费用确认与禁重试（n268 / r159，2026-12-29）**：
  - 本机能读到令牌的程序可调用调试接口，可能产生模型费用。调试开关保持开启，重启恢复原令牌。升级时仍有效的旧令牌转换为长期有效，已过期的保持关闭。宿主忽略旧用量文件，不按次数限制或累计。
  - AI 开跑前告知预计次数，用户指定上限时按当前任务自行累计和遵守，新任务从 0 开始。每次运行只在本次报告中记录实际数或标明上界。
  - 门禁中间件校验通过时将单调递增的令牌代次凭证（`DebugAuthGrant`）写入请求上下文，请求体读取完成后的公共提取器（`VerifiedDebugBytes`）、语音写入路由（文字注入、音频注入、时间窗与过程记录开关读完正文后二次调用 `verify_grant`）与所有调试测试公共会话入口（`DebugTestSession` / `begin_debug_test_session`：统一执行代次核对、单飞锁、激光/对话互斥、按代次原子登记取消与每次外发前复核）均强制核对代次与当前活跃令牌一致，不一致即拒绝且 0 外发（阻断慢速上传正文跨关后重开后继续外发）；
  - 重开签发新令牌并取消旧代任务。退出时 `shutdown()` 先关内存门禁并广播取消，保留磁盘令牌供重启恢复。
  - 真小智文字和音频注入（`voice.live`、`voice.e2e`、`voice.regression`）仍须在执行前单独征得用户同意。
  - 可能产生费用的请求（`may_bill` 为 `"yes"` 或 `"unknown"`，含回环网关）须显式传 `accept_cost: true`（否则 403 `cost_not_accepted`，0 外发），外发**之前**先核验账本/设置快照未漂移并复核令牌代次（`draw_image` 与 `edge_tts` 为 `may_bill: "no"`；单槽显式指定 `(provider_id, model_id)` 须命中共享候选列表，否则 404 `model_not_found` 且 0 外发；单槽最坏次数 `draw_text`/`voice_llm`/`voice_vision` 为 2，其余可计费槽为 1；5 步整链按实际云端步骤合计，全云端为 10［种子 1 + 识别 2 + 粗筛 1 + 大模型 3 + 合成上限 3 句］，且 AI 入口在整链各步读取绑定之后、外发之前复核账本修订号，中途改绑定立即 409 `config_changed` 中止；`/debug/v1/tts/synthesize` 所有路径经同一会话入口校验代次与激光/对话互斥，测重型本地合成在 `worker` 锁外执行真实显存冲突检查避免自死锁并先释放自身旧进程，报错正文统一脱敏，测付费云端/Colab/自建克隆时同样要求 `accept_cost: true`，不再经 `moss-voice` 线程调 `block_on`）。
  - 关开关或退出桌面时由宿主先广播取消信号、释放 `server` 锁后再回收横评子进程（关开关只清缓存不置服务级 `stopping`，避免重开后重型合成永久加载失败）；监听按代次登记自环保护端口，旧监听退出回调先拿 `server` 锁再统一重算并写入自环保护列表，绝不用旧列表覆盖新代端口。
  - 测试与整链入口对 `OpenAiLlm` / `OpenAiAsr` / `OpenAiTts` / `DashscopeTts` / `GptSovitsTts` / Colab 与 `OpenRouterDecisionClient` 禁用 reqwest 0.13 默认 HTTP/2 协议重试（`reqwest::retry::never()`，`moss_ai_protocol::http_client::typesafe::client()` 本身亦禁用重试），对 `DoubaoTts` 禁用空闲连接复用重发，保证可能收费的模型请求次数不超过预估，并附加 3 句合成上限、180 秒总时限、可取消（覆盖受管克隆与 AudioCpp 加载等待，不可中断的同步启动在返回后立即复查并回收子进程且不再外发）、禁写 `voice-scheme-latencies.json` 及重型本地合成显存冲突拦截（409 `vram_conflict`，仅在 AI 入口启用，桌面「试跑整个流程」原行为不变）。
  - 其中只读离线合成接口仍使用独立单槽缓存进程，对 `model_id: "primary"` 解析到付费云端或 Colab 时返 403 `cloud_tts_requires_explicit_model`，`tts-bench.mjs` 默认仅测本地、显式 `--models cloud` 时自动传 `accept_cost: true`。

- **摄像头、声纹与长期记忆本机调试接口门禁（n260 / r142，2026-12-26）**：
  - 挂载在宿主 `127.0.0.1` 调试入口（`moss_voice_host::builtin::ai_test_senses`），统一经 `VerifiedDebugBytes` 与 `DebugTestSession` 公共入口执行令牌代次核对、单飞互斥、激光任务忙碌/未知 409 与真实语音对话 409 拦截与关开关/重开/断连取消机制：
  - ① **摄像头（`POST /debug/v1/camera/capture`）**：与桌面测试共用纯内存抓拍（`capture_usb_camera_frame_authorized_only` / `capture_lan_camera_frame`），**绝不调用 `moss_local_camera::request_permission()`**（权限弹窗只保留在桌面按钮路径）；仅使用用户已选定/已开启的外置 USB 或局域网摄像头，绝不调用电脑内置/虚拟摄像头、绝不代绑/改设置；
  - 默认只回尺寸、字节数、耗时、平均亮度与拉普拉斯清晰度，绝不回传图片也不落盘，近乎全黑须在平均亮度低（`mean_luma < 12` 或 `< 18` 且 95% 像素 `<= 16`）的基础上满足明暗差低（`luma_stddev < 12`）或暗像素占比 `>= 98%`（防带时间/台标白字水印的遮挡黑画面绕过，同时不误杀暗背景加亮物体），纯色（`luma_stddev < 3` 或 `< 5` 且拉普拉斯方差 `< 1.5`）亦判 `ok: false`；
  - `include_image` 或 `describe` 必须先由用户在桌面主窗口「设置 → 高级 › AI 测试与验收」打开「允许 AI 测试看照片」开关（n270，持久设置 `builtin_local.debug_camera_view_enabled`，默认关闭、升级后默认关闭，仅受 `require_main_window` 校验的 `voice_local_save` 可修改，AI、脚本、局域网、MCP、语音均不可改；依附于 `debug_text_inject_enabled`，调试开关关闭时不可打开且手动关闭调试开关时连带关闭，退出或重启保持原状态；打开后持续有效直到手动关闭，旧一次性许可命令 `voice_debug_camera_view_grant` 已整套删除），入口未开启一律返 403 `camera_view_consent_required` 且零拍照、零外发；
  - `describe: true` 经 `OpenAiVision::without_any_retry()` 禁用全部自动重发（本地识图模型免费，云端/回环网关/Colab 须 `accept_cost: true`），且本地与云端均在启动模型/建好客户端之后紧贴外发前复核取消、令牌代次、看照片开关及代次与生效识图目标（来源、地址、模型、密钥），任一变更或停用立即返 409 `camera_view_revoked` / `config_changed` 且零外发；抓拍前记录 `config_epoch`、选源、设备（局域网用 MJPEG 配置修订号）与看照片开关代次，抓拍后、送识图前与响应编码后复核（手动关闭看照片开关还会立即广播取消在途抓拍与识图，返回 409 `camera_view_revoked` 且不列入外发前 0 计费白名单），变化即作废并丢弃照片。
  - `--include-image` 核实 `camera_view_allowed: true` 并实际解码 JPEG，统一命令归档绝不保存图片字节。
  - ② **声纹（`POST /debug/v1/speaker/check`）**：严格只读，不提供登记/录测试音/标定/删除/开关个人模式，绝不写库或修改运行态；不回传姓名、真实标识、向量或录音（只用「第 k 人」序号），恒带 `authorizes_actions: false`；
  - 复用 `person_context` 公共 192 维归一化与打分函数，仅当内存具备全员 ≥3 段测试音时实时重算，MOSS 不持久化测试音向量（标定后清空），此时仅如实返回上次标定结果并标 `is_live_measurement: false`、`ok: false`，统一命令按 `not_tested`（退出 3）处理，绝不算本次实测通过。
  - ③ **长期记忆（`POST /debug/v1/memory/check`）**：在系统临时目录新建独占隔离数据库跑真实迁移、存储与检索（写入设备/说话人专属记忆与保留对照→`ContextRetriever` 真实搜索召回，仅认 `memory_hits` 命中绝不靠自动附带偏好偷渡，返回空如实报“未命中或检索超时”→双边正向对照 + 换设备/换人隔离→删除后遗忘并确认设备 B 不受影响），隔离与删后校验同时覆盖会返回错误的 `ContextService::search`（仅认 `Ok(false)`）与 `retrieve_candidates` 日常自动附带路径（`style_preferences` / `pinned_facts`，只有先看到自己的记录才认可看不到别人或已删除）；
  - 所有出口（正常、出错、取消、配置变更、panic）共用唯一收尾：先彻底释放所有持库对象与 `ContextHost`/hook 并等待超时后的后台检索任务归还连接，再限时重试删库，仅确认无残留句柄且目录删净后才解除 `Drop`（失败时保留 `Drop` 补删并如实汇报 `temp_db_cleaned: false` 与 `cleanup_note`，绝不写死“已清理”）；正式记忆库通过 `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON` 仅查有效条数与一次 FTS5 计数耗时，绝不返回正文、绝不创建/迁移/修改正式库；
  - 可选 `extract: true` 在 Colab 密钥读取失败时直接报错 `colab_unavailable` 绝不悄悄回退到账本模型，建好客户端后紧贴外发前复核令牌代次并重新解析完整目标（来源、地址、模型、密钥，同时覆盖账本与 Colab 变更，不一致返 409 `config_changed`），经 `OpenAiLlm::without_any_retries()` 用带【测试输入】标注的固定测试对话真实提取入临时库验证（须 `accept_cost: true`），提取不出即判 `ok: false`。

- **云端语音识别对比调试接口门禁（`moss_voice_host::builtin::ai_test_asr`，n261，2026-12-26）**：
  - 挂载在宿主 `127.0.0.1` 调试入口 `POST /debug/v1/asr/transcribe`（8 MiB 请求体上限，不依赖内置语音服务运行），只测云端或本机网关语音识别（本地识别仍由脚本直连 `moss-voice-local` 执行，绝不经本接口）。
  - 统一经 `VerifiedDebugBytes` 与 `DebugTestSession` 公共入口执行令牌代次核对、全局单飞锁、激光任务忙碌/未知 409 与真实语音对话 409 拦截、同代取消通道登记与外发前复核（每次最坏 1 次，缺 `accept_cost: true` 返 403 `cost_not_accepted` 且 0 外发）。
  - 显式指定 `(provider_id, model_id)` 时必须成对提供并命中 `collect_slot_candidate_models(VoiceAsr)` 同一候选集（否则 404 `model_not_found`），未指定时只认统一账本当前 `voice_asr` 绑定（未绑定返 409 `slot_unbound`，绝不静默走本地或读旧密钥）。
  - 热词、16 kHz 重采样与语言参数与真实对话同源（`build_cloud_voice_asr_client`），返回原始识别文字并附差异说明；关闭底层 HTTP 自动重试，流式协议（豆包 / Deepgram / AssemblyAI）单次发送且禁止失败后二次重发或走备用；外发前紧贴复核令牌代次、取消状态、账本修订号与完整目标（供应商、模型、协议、地址、密钥），任一变化即返 409 `config_changed` 且 0 外发；空文字如实返回且判 `ok: false`（`empty_transcript`），报错文案清除密钥、URL 与含中文/空格的本机路径。

### 4.7 过程记录真值标注、问题回归集、本机测试录音与离线测评门禁（VD / n140 / n149 / n151，2026-11-29）

- **过程记录录音试听、真值标注与问题回归集敏感主窗口 ACL（`voice_asr_corpus_manage`）**：
  - 独立 `asr-corpus` 存储与旧版面板已于 2026-11-28（n149）清退，识别录音试听、错字真值标注与 n151 “这轮有问题”标注统一收敛至完整过程记录（`<trace_root>/<date>/voice-files/`）与「对话记录与排障」面板。
  - 全部操作（`set_process_trace`、`trace_audio`、`trace_label`、`trace_mark_issue`、`trace_unmark_issue`、`regression_list`、`regression_delete`；2026-12-04 n213 起还有 `chat_log_list`、`chat_log_stats`、`chat_log_delete`、`chat_log_clear_process_trace`）收口到敏感命令 `voice_asr_corpus_manage`，仅由 `capabilities/voice-private-main.json`（`windows:["main"]` + 回环 `remote`，严禁进入 `default.json`）授权，且命令入口强制 `require_private_settings_window(&window)?`。
  - 标记问题时将原始 WAV 与期望原子落盘至 `<runtime>/voice-bench/regression/<case-id>/{audio.wav,case.json}`（目录 `0700`、文件 `0600`，严格校验用例编号并逐级拒绝符号链接、重解析点与路径穿越）；录音、`.label.json` 真值/问题标注与回归集内容绝不进入 `diagnostics_bundle()`（自动剥离 `issue` 与 `regression`）、绝不附带进 `ProcessTrace` 附件、绝不用于声纹识别。
  - 回放脚本 `scripts/voice-bench/regression-replay.mjs` 端到端模式严格遵守 §4.6 测试时间窗与 `sim_guard` 门禁（绝不在时间窗外调用 `inject-audio`，用户点击“立即结束测试”立即停止），`--asr-only` 离线模式默认仅测本地模型、云端须显式点名并先征得同意。
  - 对话记录与过程记录的删除边界（2026-12-04 n213）：
    - 保留时长只有 永久 / 1 年 / 90 天 / 30 天，缺省或读不懂都按永久，读不到设置也不删；任何会删掉已存数据的操作都要用户先确认——改短保留时长时后端在 `chat_log_retention_confirmed` 不为 `true` 时返回 409 `history_delete_unconfirmed`，清空对话记录与清空过程记录各自二次确认并写明数量。
    - 过程记录与录音按同一保留线按日期到期，**绝不按大小自动删除**；剩余磁盘低于 5 GB 时只暂停保存录音附件、文字时间线照写。
    - 删除路径只落在数据库行与 `logs/process-trace/` 的日期目录内，不返回本机绝对路径。
  - 对话记录导出（2026-12-05，`voice_chat_log_export`）：仅主窗口（`voice-private-main.json` + 命令内 `require_private_settings_window`）；保存位置只来自后端弹出的系统“另存为”框，页面传不进路径也不传内容，扩展名限定为对应格式的 `json` / `md` / `markdown`，先写同目录 `.moss-part` 临时文件再改名，失败不留半截文件、不动原文件，返回值不含完整路径。
    - `settings.json` 损坏或读不了时，过程记录开关与保留时长沿用上次读数，从没读到过则按“不记录、保留永久”处理，不会因为设置文件坏了就开始录音或删除数据。
- **本机整体测试真人录音与麦克风权限（VD2，`voice_bench_recordings_manage`）**：
  - 整体测试严禁使用本地 TTS 或系统朗读替代真人声音；桌面端经 WebView `getUserMedia` 录制 16 kHz 单声道 WAV，保存、试听、列出与删除全部收口到敏感命令 `voice_bench_recordings_manage`（仅 `capabilities/voice-private-main.json` 授权且入口强制 `require_private_settings_window(&window)?`，严禁进入 `default.json`）。
  - 落盘至 `<runtime>/voice-bench/recordings/<speaker>/<corpus-id>.{wav,json}`（Unix 权限 `0700`/`0600`，拒绝符号链接与路径穿越，前后端双侧校验时长 0.5–15 秒、音量不过低、不削顶）。
  - 说话人仅存标签，不涉及身份识别且绝不用于声纹；录音仅存本机，不上传、不联网，严禁进入 `diagnostics_bundle()` 与 `ProcessTrace` 附件；删除全部录音须二次确认（`confirmed: true`）。
  - macOS 在 `apps/desktop/src-tauri/Info.plist` 声明 `NSMicrophoneUsageDescription`（“用于录制本机语音测试语料”），各平台权限被拒均给出系统设置引导。
- **网上真人语音缓存的来源区分、许可证与限量门禁（VE1–VE4，2026-11-27）**：
  - 由 AI 按一键提示词在本机运行目录缓存的网上真人语音必须放入 `<runtime>/voice-bench/recordings/online/`，脚本严格按目录标为 `source_type: "online-human"`（绝不混入用户自录 `human-recording`），同名 `.json` 必须完整填写 `text`、`dataset`、`license`、`source_url`（缺失或仅用 `.txt` 一律跳过，并按命令词保护规则过滤“播放/放首歌/音量/亮度/静音/关机/重启/停/退下/开始”等疑似指令句）。
  - 联网拉取仅限明确允许的公开许可数据（如 Mozilla Common Voice CC0、AISHELL-1 Apache-2.0、`sherpa-onnx` 仓库自带测试音频），严禁使用“非商用”或“禁止演绎”数据，遇登录/申请/条款限制直接跳过并说明、严禁绕过；单次补充 ≤200 条且总计 ≤300 MB，仅在独立临时目录下载音文且严禁运行下载内容里的任何脚本或程序，转换后仅将 `.wav` 与 `.json` 存入运行目录、绝不加入仓库或提交。
  - 整体测试默认 `--max-online 20` 并经 `.rotation.json` 轮换，预估超窗时按批正常关窗重开且每批复核同一设备会话（单窗硬上限仍为 60 分钟）。
- **离线测评命令词保护、调试入口收口与零自动生效**：
  - `scripts/voice-bench/asr-bench.mjs` 与 `regression-replay.mjs --asr-only` 默认仅测本机已安装的本地 ASR 模型（无本地模型时明确提示并以退出码 3 退出）；
  - 云端识别彻底移除直接读取运行目录数据库与密钥的代码，统一改走宿主 `POST /debug/v1/asr/transcribe`（须显式点名 `--models cloud` 或 `cloud:<provider_id>:<model_id>` 并传 `--accept-cost`；开跑前按「语料条数 × 噪声档 × 最坏次数」预估本次请求数，支持 `--limit` 限条数；逐个核对点名模型是否实际运行，缺任一模型或出现缺 `text`/缺耗时/空文字/部分失败/中途停止一律不得判通过）。
  - 产出的同音纠错候选严格禁止把任意内容映射成停止/退出/确认/开始等保护命令词、禁止改写命令词本身、禁止包含 G-code / `$n=`，违规候选直接丢弃并在 `report.md` 注明；归档全量脱敏；所有候选只写 `suggestions.json`，绝不自动修改源码或 `settings.json`。

### 4.9 受管本机声音克隆引擎（IndexTTS / GPT-SoVITS，n209 / n214 / n221，2026-12-06）

「本机声音克隆」由 MOSS 在本机启动语音合成子进程（`moss_voice::managed_clone::IndexWorker`、`moss_voice::managed_gpt_sovits::GptSovitsWorker`），子进程会加载数 GB 模型并监听端口，所以暴露面按下面固定：

- **只暴露合成**：
  - GPT-SoVITS 不运行上游 `api_v2.py`，由随程序打包的 `scripts/voice-bridge/gpt_sovits_server.py` 提供唯一的 `POST /tts`；没有上游的 `/control`（退出 / 重启）、`/set_gpt_weights`、`/set_sovits_weights`、`/set_refer_audio`，也没有 GET 合成。
  - 请求体按白名单取字段（文本、语种、切分方式、语速、原话），不接受权重路径、辅助参考录音与任意文件路径；模型权重路径只来自启动参数。
  - `scripts/voice-bridge/test_gpt_sovits_server.py` 与 `moss_voice::managed_gpt_sovits` 的单测守这一条，不得为“方便调试”恢复被去掉的路由。
- **回环加一次性令牌**：只允许监听 `127.0.0.1`（桥接程序拒绝其他 `--host`），端口由系统分配（`--port 0`），就绪后经 `--ready-file` 回报；每个实例的令牌由宿主用 `getrandom` 生成 32 字节，只经环境变量 `GPT_SOVITS_API_KEY` / `INDEXTTS_API_KEY` 传给子进程，请求必须带 `Authorization: Bearer`（常量时间比较），带 `Origin` 头的浏览器跨源请求一律 403。端口与令牌只在宿主内存里，不进入设置、状态接口、日志或诊断包；运行诊断只显示是否可用。
- **参考录音只取自参考音色目录**：请求里的 `ref_audio_path` 只能是 `<clone_root>/voices/` 下的纯文件名（`ref_<编号>.wav`）或内置示例 `moss_sample.wav`，含路径分隔符、`..`、绝对路径、符号链接指向目录外的一律拒绝。时长按版本核对：v2ProPlus 超过 10 秒时桥接程序截取开头 9 秒并清空原话；v5 要求 3～10 秒并带原话，不满足时宿主在准备与试听前就给出怎么改的中文说明。
- **准备阶段联网，运行阶段不联网**：
  - 源码按固定提交逐文件下载、依赖按 `uv.lock` 安装、权重与词典（G2PW、NLTK、OpenJTalk、语种检测模型）都在「准备并试听」里下载，每个文件核对大小与 SHA-256（压缩包先核对再解压，解压后核对标志文件大小）；子进程强制 `HF_HUB_OFFLINE=1`、`TRANSFORMERS_OFFLINE=1`，首次运行不再下载任何东西。
  - 下载源与镜像边界：GPT-SoVITS 权重除 Hugging Face / `hf-mirror` 外还纳入第三方 ModelScope 镜像仓库（v5 权重绑定固定提交，其余按内置清单路径），落盘前一律强制核对内置清单的大小与 SHA-256；大体积权重（≥4 MiB 且含多候选源）下载前会并发对各候选主机发起小范围 `Range` 测速请求（256 KiB / 2 秒预算）择优排序；
  - Python 依赖的国内镜像替换下载前缀后，运行期轮子的 SHA-256 仍由 `uv.lock` 固定，未显式配置镜像时仅在官方 `uv sync` 发生网络类错误时才自动回退国内 PyPI / PyTorch 镜像（纯 Python 源码包的构建依赖 `setuptools`、`wheel` 在 `pyproject.toml` 仅固定版本、无哈希，回退时取自该国内镜像）。
- **进程生命周期**：
  - 子进程在 Unix 下用独立进程组加 `--watch-parent`（宿主退出或关闭标准输入时自行退出）；
  - Windows 下对照实验确认管道 `stdin` 配合 `--watch-parent` 会导致桥接启动卡死、改接 `Stdio::null()` 后恢复（机制推断为 UCRT `fd 0` 锁与 `torch`/`numpy` 初始化时的标准输入检查互锁，未经底层符号级确证），故 IndexTTS 与 GPT-SoVITS 统一接 `Stdio::null()` 并在 `spawn` 后立即纳入 `KILL_ON_JOB_CLOSE` `JobObject`（绑定失败立即终止子进程并报错；已知边界：稳定版 `std::process::Command` 先启动子进程再执行 `AssignProcessToJobObject`，极短窗口期内 `.venv` 启动器若已派生内层 `python.exe` 可能落在该 Job 之外，不得声称内层进程绝对在 Job 内；主动 `stop()` 时终止 `JobObject` 并等待所有已入 Job 的进程内核对象退尽以释放 DLL / 句柄）；
  - Python 启动参数固定 `-I -X utf8`。
  - 宿主 `warm_clone` 拆分为 `active`（内置语音服务运行及普通设置变更重启前先重新固定的当前进程）与 `tested`（试听通过待启用、或停服态点击「启用」后待下次 `start` 复用的暂存进程）双槽：互不顶掉对方，内存吃紧时优先保留 `active`、释放 `tested`；`tested` 受 10 分钟有界空闲超时（`TESTED_WARM_IDLE_TIMEOUT`）约束，并在参考音色 `generation` 变更、准备失败/取消、切换其他 TTS 来源、手动停止服务或退出 MOSS 时立即回收，停服态单次试听与整链测试不写槽位。
  - 内置语音服务启动（`start_locked_inner`）时若已有存活的 `active` / `tested` 同款进程则直接挂上不起线程；
  - 否则构造延迟加载合成器（`Loading` / `Ready` / `Failed`）立即启动 `VoiceServer` 释放 `lifecycle` 锁，在可取消后台线程中加载子进程并绑定本次启动专属取消标志——服务停止（`stop_locked_for`）、设置变更重启或退出 MOSS 均立即取消该加载，`shutdown()` 等待后台加载线程退尽后再清理槽位，加载完成后仅当本次服务启动仍是当前这一次时才固定进 `active`（过时启动产出的进程当场终止）。
  - 加载期间收到的对话合成请求原地异步等待就绪信号（2026-12-06 用户决定：等克隆模型加载好再回答，不因“加载中”改用备用音色），等待可被用户插话、停止服务或退出立即打断；加载失败时按现有失败路径走本地备用合成兜底，加载完成或失败均写入含耗时、CUDA/CPU 与 CUDA→CPU 回退的诊断事件，`nvidia-smi` 探测结果缓存 30 秒。
  - 每个受管 worker 独立记录是否已成功完成过一次合成，且首句超时从就绪时刻起算（不把模型加载耗时算进首句超时）：60～90 秒冷启动预算与“首句合成等待超时”文案仅作用于首次成功合成前，之后收紧至 20～30 秒运行期超时以防对话中途桥接卡死长时间静音。
  - 加载前按内存估算与 `memory_fit` 判断，装不下直接说明并走备用合成；已有另一个受管模型进程在跑时，新进程还要装得进当前可用内存；GPT-SoVITS 的 Python 环境重装（含「改用显卡重新准备」）先把新环境装入暂存目录，替换环境前停掉所有在跑的实例（含取消在途后台加载）并在替换期间拒绝启动新实例（中途失败或取消清理暂存目录、保留原环境与标记），`switch_backend` 由宿主按当场的显卡判定再校验，不信任前端；有 CUDA 时先试 CUDA，加载失败再退到 CPU，不因加速失败而不可用。
- **启用门禁不变**：只有「准备并试听」成功生成音频后，宿主才签发一次性内存凭据；「启用」重新校验当前来源、参考音色代次与已安装文件，设置在试听期间变化则拒绝；启动失败时按原设置回滚。该能力不是 LLM 触发的动作，合成只在已经决定要说出口的文本上执行，不增加新的执行路径。

### 4.12 内置语音热替换与视觉来源门禁（n229 P1 / n232 / n233，2026-12-14 / 2026-12-15）

- **语音组件热替换不放宽安全边界**：
  - `Conversation` 通过 `RwLock<Arc<TtsBundle>>` 与 `RwLock<Arc<PipelineBundle>>` 支持运行中热替换 TTS 及云端 LLM / ASR / Jev（不重启服务、不断连小智、不重载本地 VAD/KWS/ASR）；每轮开场抓一份不可变快照，在途轮次不腰斩、不混用新旧音色，旧本地合成进程仅在 `Weak<TtsBundle>` 强引用归零后由回收器终止（停服强制回收）；热替换对话大模型管线时同步清空内存暂存的 `VisionPhotos`、声纹个人历史图片，并递增无锁清图代次清空活跃会话本地历史照片。新组件构建失败直接保留原运行态报错。
  - 重型 GPU TTS 互换（`SpeechCpp` / `AudioCpp`）、受管克隆变更、本地 ASR/VAD/KWS、Colab 接管、端口/MQTT 与在途期切换不同 `Helper` TTS 仍走 P0 护栏重启。
- **视觉隐私总开关优先、自动继承与严禁跨来源静默回退**：
  - `BuiltinVision.enabled` 仍默认 `false`（主窗口显式开启），`resolve_effective_vision_target` 与 `vision_status().colab_override.active` **均先检查总开关 `enabled` 再检查 Colab T4 接管**，关闭总开关时 Colab 绝不能绕过接管看图或误显接管中；开启后新配置默认 `source = Auto`，严格按 `Colab T4 接管 > 显式来源 > Auto（已安装/已选专用本地 → 已配置带密钥的专用云端 → OpenAI 兼容对话大模型）` 单入口解析。
  - **严禁跨来源静默回退**：用户选定本地视觉（或 `Auto` 命中本地/云端专用模型）失败或未安装时直接报错，绝不把本地照片静默上传云端或改发他处；**含图对话轮次绝不自动故障转移到备用大模型（`fallback_llm`）**，主模型超时或失败时明确告警阻断，防止照片发往未授权备用端（n233）。
- **32×32 探针缓存、`keep_in_history` 门禁与失败追踪脱敏**：
  - 对话模型是否支持看图按五元组 `(origin_kind, url, model, binding_scope, credential_fingerprint)`（指纹由 `moss_ai_protocol::dialect::credential_fingerprint` 对实际密钥单向计算，不用账本 `key_revision`，无密钥为 0）哈希在内存缓存（`Unknown / Supports / TextOnly`，不硬编码模型名），仅由 32×32 合成测试图与运行期 HTTP 400/422 或 HTTP 200 内嵌严判拒图响应（`VisionFailure::UnsupportedImage`，排除 MIME/解码/尺寸等载荷错误）写入，瞬态失败自动退避 10 分钟；
  - 一旦标为 `TextOnly`，`ready()` 立即返回 `false` 阻断后续拍照请求（但 `still_current()` 不受本轮刚写入的 `TextOnly` 影响，避免把当次 400 `vision_model_unsupported_image` 覆写为 403 `vision_disabled`），`DesktopVisionFactory::keep_in_history()` 仅在对话模型已确认 `Supports`（或 Colab 多模态接管）时允许将照片留进会话历史，且在 `Turn::answer` / `Turn::report` 发送大模型前经 `spawn_blocking` 统一复查（覆盖普通历史、插话 `fresh_history` 与声纹个人历史，绝不阻塞音频主循环与 `FastStop` 急停快路径，不通过时原地清空会话与个人历史图片；专用视觉首次勾选留图时后台异步探测，6 秒探针禁用长重试，不拖慢设备回包）。
  - `OpenAiVision` 能力缓存仅在重试拿到合法非错误正文后才写入，防止 HTTP 200 错误或无关 400 污染缓存。
  - 送视觉模型前统一经单次解码预处理为长边 `≤ 1568` 的 JPEG 85（方向纠偏、RGBA 白底合成、自动剥离 EXIF/GPS，小智成功附件与小智桌面预览仍保留原图；主机摄像头识图后不留原图，n271；n236）；留进对话历史的照片仅在确认需要留图时按需缩为长边 `≤ 768` 的 JPEG 80 小图（不放大、不负优化、默认关闭零额外开销），且在早于最近 2 轮用户发言后剥离图片字节仅留文字解释（撤权门禁仍优先执行，n237）。
  - `VisionFailure::Malformed(MalformedDetail)`、403 `vision_disabled`、`vision_start`、所有视觉失败追踪（`Malformed` / `Timeout` 等）与 `VisionFailureStore` 拍照报错改写均只使用封闭枚举、宽高/字节数元数据与固定安全中文文案，**绝不落盘失败照片文件、不记录原始问题文案、不回显上游响应正文或密钥**（n232 / n233）。

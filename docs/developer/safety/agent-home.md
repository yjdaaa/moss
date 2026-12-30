# 本机 Agent、本地音乐、家居控制与声纹安全规范

> 所属总入口：[`safety.md`](../safety.md)（本文件保留原 `§4.2`、`§4.3`、`§4.4` 编号）。

### 4.2 本机 Agent（NV13）执行与进程隔离边界

- **开启与审批条件**：
  - 生产使用 `production_runner()`。
  - ① 用户在语音中心“扩展 → Claude Code / Codex”打开开关并填写专用工作目录（CLI 路径可手动填写或留空由 `detect_cli` 自动读取本机原生二进制，拒绝 `.cmd`/`.js`/`.sh`/`#!` 脚本；迁移后旧路径不存在时由 `resolve_with_detector` 重新适配，不合法文件仍严格拒绝）；
  - ② 只在严格模式（`MOSS_FUSION_STRICT`）下暴露工具，未开启时 `agent_codex` / `agent_claude_code` 不出现在工具列表里且服务端拒绝；
  - ③ 仅经来源校验的桌面主窗口可切换共用权限模式。旧设置或未知值回到编辑前询问，每次由桌面审批卡批准。接受编辑、仅计划、自动、完全访问（另需二次确认）按模式放行，系统审计记录放行原因，不模拟用户审批。语音工具调用须等 TurnGate 放行并通过 ToolLatch，模拟轮次与测试时间窗禁止执行。模型仅能提供 task。
  - ④ 所有模式走同一单次消费事务，摘要绑定模式、配置代次、provider、工作目录、实际规范化 CLI 路径与版本、配置 revision 与任务，放行与启动时重算，不一致即拒绝。切档、目录或 CLI 变化使旧请求失效。
  - ⑤ n269 起，两种 CLI、全部模式共用一个运行名额。在同一事务内检查运行记录并消费审批、登记运行。忙时作废这次批准，不排队、不重试。启动失败、异常退出按失败收口，重启时遗留运行记录改为结果未知。
  - 终态事务失败时，间隔 25 ms、75 ms 各重试一次，只重试写库。仍失败则记录错误，仅对确认已从内存运行表移除的任务编号释放名额，在本进程内显示结果未知。磁盘上的旧记录由重启恢复处理。其他运行记录仍占用名额，包括已消费审批、尚未登记工作线程的任务。
  - ⑥ 与家居共用 `ReleasedTurn` 和 `ActiveCall`。语音直接运行在探测后、启动前和写任务正文前核对轮次与调用方，打断、撤回、重新暂停或调用方放弃即拦截。启动与写正文前强制刷新配置和授权，Claude 自动档在握手确认后再核对。正文写入中及写完后仍逐轮检查 CLI 报告的模式，退出自动档即终止、回收并返回 `agent_auto_unavailable`。
- **进程树隔离边界与剩余风险**：
  - Windows 挂起创建，加入关闭即终止的 Job Object 后恢复。Codex 全档和 Claude 自动、完全访问每任务最多 256 个进程，其余 8 个。禁止自动启用提权沙箱或修改 OS ACL。
  - **macOS 退出确认**：内核可能在退出码可读之前发出一次性退出通知。看守每次等待事件最多 100 ms，随后用 `waitpid` 复查真实退出状态。父进程断开仍可立即唤醒看守，任务总时限和后代回收规则不变。
  - **macOS 主路径（责任进程看守，Scheme A）**：复用当前非苹果主程序 `moss-desktop` 的隐藏看守入口（`--moss-agent-supervisor`，在 `main.rs` 首行直接进入，不初始化 Tauri、日志、数据库、单实例锁或配置，不注册前台 Dock 图标，`scripts/quick-update-desktop.sh` 亦将其从运行中 MOSS 判定排除）。父进程经 `dlsym` 动态解析 `responsibility_spawnattrs_setdisclaim` 与 `responsibility_get_pid_responsible_for_pid`，用 `posix_spawn` 挂起启动看守并立即挂接 RAII 保护对象，设为独立责任根、核对 `(dev, ino)` 与独立协议版本标记握手后再经 fd 9 下发启动规格；看守先校验 fd 8/9 为管道，并在写出 `READY` 前与启动 CLI 前两次核对父进程可执行文件与自身为同一 `(dev, ino)` 且父进程存活、启动时间未变（不符直接非零退出且不写 `READY`，以提高无关进程借隐藏入口执行命令的门槛），再无 `fork`/无 shell 以独立进程组（`POSIX_SPAWN_SETPGROUP`，避免 CLI 执行 `kill(0, ...)` 连杀看守）通过 `posix_spawn` 启动 CLI（CLI 侧自动关闭控制 fd 并恢复 `SIGPIPE`/`SIGHUP` 默认处理），经 fd 8 区分回传正常退出码与信号终止；看守自身忽略 `SIGHUP` 并在 fd 9 保持责任根存活，即便 MOSS 在清理期 `SIGSTOP` 看守后崩溃，看守仍可在收到 `SIGHUP+SIGCONT` 与 fd 9 EOF 后按“责任归属 + 父链/私有组”并集主动回收后代。
  - **macOS 双路并集回收与唯一遗漏边界**：运行期同步维护 `ProcessTreeTracker`；所有出口先 `SIGSTOP` 冻结看守，再以责任归属查询为主、与 `ProcessTreeTracker`（父链与私有组）取并集反复核对内核启动时间并排除 MOSS 及祖先后 `SIGSTOP`/`SIGKILL` 全部存活后代，两边连续 3 次查空才算完成，最后关闭 fd 9、`SIGKILL` 看守并 `waitpid`。因此普通 `命令 &`、`nohup + disown`、双重 fork + `setsid` 以及被扫描观测到的主动 `setdisclaim` 后代均可回收；**仍可能遗漏的唯一情形**是后代既主动调用 `setdisclaim` 脱离责任归属、又在两次扫描间隔之间失去父链（例如同时双重 fork 且中间父进程立即退出）。
  - **macOS 显式后备与提示**：当 `dlsym` 缺失、`setdisclaim` 失败、挂起态责任根核对不符、可执行文件路径失效或运行期磁盘 `(dev, ino)` 已被更新替换、协议握手失败/超时、或运行中看守被外部杀掉时，立即终止异常看守并显式退回扫描方案；包括自动档降级、启动失败、等待失败在内的所有返回路径，只要走过后备或看守中途失效，均在日志与该次任务记录中注明“个别后台命令可能停不掉”，绝不静默降级。
  - **Linux 及 macOS 后备扫描方案**：以 `setsid` 另建会话，按父子关系与已跟踪后代建立的私有组跟踪后代，排除宿主及祖先，逐个核对内核启动时间后发信号（不向历史组号整组发信号）。在 Linux 或 macOS 触发上述后备扫描时，离散采样可能漏掉从未观测到中间父链的双重 fork 孤儿。所有平台在任务结束后额外等待输出管道关闭最多 1 秒，超时即结束读取并提示，不泄漏读线程。
  - **剩余风险与 macOS 系统隐私授权**：环境白名单不传入 MOSS 密钥、桌面会话凭据或 MCP 连接。**macOS 上本机 Agent 通过 `moss-desktop` 隐藏看守入口启动，与 MOSS 共用系统隐私授权（含已授予 MOSS 的摄像头、文件夹权限），完全访问档尤其要留意。** 完全访问档可运行命令并以当前用户权限读写工作区外的设置和密钥文件，可能篡改本机配置或终止看守触发后备。CLI 自身与 OS 进程隔离均不限制读取工作目录外文件或网络，工作目录必须是可公开给模型看的目录，不得在文档或界面声称已实现机密文件隔离。
- **CLI 能力探测**：探测用固定参数，两个输出管道共用一次探测预算。Windows 的探测进程如果仍在运行且无法加入 Job Object，会尝试终止探测并返回无结果。

### 4.3 本地音乐（NV14）隔离边界

- 音乐默认关闭且无目录，不自动扫描任何个人文件。
- 只在用户显式启用并保存本地目录后，由桌面主窗口主进程按 8 层、10,000 曲目 / 5,000 目录 / 50,000 项限额扫描安全根，跳过敏感子目录（Windows `AppData`、macOS `Library`/`.Trash`/`.ssh` 等），拒绝 UNC、软链/reparse、敏感系统根（含 Windows 系统卷根与 macOS `/System`、`/Library`、`~/Library`、`/Applications`、`/Volumes` 顶层挂载根，仅豁免系统卷根 firmlink `/var`、`/tmp`）。
- 受信索引生成 `track_id`，重名候选仅显示非路径索引 ID 与编号（不明确选择不播放），模型不得提供路径/URL 或与其他工具混用。
- 读取前按打开文件实际句柄（`GetFinalPathNameByHandleW`、`O_NOFOLLOW` + `fcntl(F_GETPATH)`、`/proc/self/fd`）与 size/mtime 复检；`voice_music_status`/`save`/`pick_directory` 只授予桌面 `main` 窗口且不自动扫描。

### 4.4 家居控制（NV15）、凭据备份脱敏与声纹识别（NV16）

- **家居开启与审批（NV15）**：
  - `HttpsHomeTransport::submit_once` 生产发送条件全部由用户在语音中心“隐私与家居 → 家居”完成（HTTPS 地址、令牌、勾选白名单实体、明确同意语音控制，`GRANT` 绑定白名单与凭据版本，改任一项失效；修改/撤销令牌、保存白名单 `voice_home_save` 与关闭语音控制 `consent(false)` 均在 `send_fence` 下同步将 SQLite `approvals` 表未结 `home_control` 审批置为 `expired`，消除不可批准的幽灵待批单，其中关闭语音控制保留只读查询授权）。
  - 界面“连接并读取设备”只在用户点击时经 `voice_home_discover({input:{scope:"entities"}})` 只读一次 `/api/states` 取设备清单（实体 ID、名称、分类；仅限白名单允许的七类设备，不含状态与属性），沿用同一 `pinned_client` 出口与主窗口来源校验，用本机已保存的令牌但绝不回传页面，勾选只改草稿，写入白名单仍走 `voice_home_save`，不授予任何语音权限。
  - 2026-12-29 用户确认，默认 `ask`，人工批准只走 `voice_home_approval_approve`，通用接口拒绝 HomeControl。只有经来源校验的桌面主窗口可改策略。灯、开关和插座、空调、播放器首次改成 `allow` 要确认，门锁、报警器、窗帘固定询问。旧配置缺少 `direct_confirmed` 时按 `ask` 读取，备份恢复清除确认并重置为 `ask`。
  - 策略单独保存时核对配置与凭据版本，只更新指定实体，在发送栅栏内推进现有匹配的只读与控制许可、保留授权随机数，同事务过期未结审批。不会新发许可。设置写入后若授权事务失败，版本不匹配即拒绝控制，界面提示重新核对。
  - 仅在 `Turn::wait_release` 和工具闩放行后检查同批全部控制目标。含需批准或无法识别的目标时整批走人工审批，场景不能绕过实体白名单。全为直接执行时创建并在同一事务内按策略批准，摘要含 `approved_by=policy`，审计来源 `home_policy`。模拟轮次、测试时间窗、失效轮次和已取消的异步调用不得发送。实际 POST 前在栅栏内再核对轮次、授权和配置指纹。
- **Schema 校验与单次提交闭环**：
  - `moss-home::voice_home` 校验 HA 状态与服务 schema，拒绝未勾选实体、`unknown`/`unavailable`、模型篡改增加属性及高风险域自动放行；对外状态仅保留最少数值，丢弃 PIN/密码/token 与嵌套属性。
  - 只读 GET 与控制 POST 共用 `moss_home::home_readonly::pinned_client`（私网 IP 检查、一次性固定解析、HTTPS、无代理、不跟随重定向）。
  - 每个审批绑定 endpoint、凭据与策略 revision、设备许可、动作与参数摘要，消费后**至多一次 POST**；敏感改动、取消与 POST 共享 `send_fence` 及 `BEGIN IMMEDIATE` CAS 串行化，最终状态与审计同事务入库。
  - 回读（最多 3 次 GET，总预算 3 秒、单次上限 900ms）期间超时、HTTP 错误、收到与否不明或设备许可撤销时，**一律持久记为 `result_unknown` 且绝不自动重发**。
- **凭据封存、导出限制与日志审计**：
  - Windows 用当前用户 DPAPI（`dpapi-user-v1:`），macOS 用登录钥匙串主密钥派生 Encrypt-then-HMAC-SHA256 信封（`keychain-user-v1:`）。
  - 仅允许从经 `require_private_settings_window` 校验的主窗口导出/导入固定白名单 `moss-home-profile-v1`（不含 origin、媒体库 ID、许可或启用标志），禁止打包 SQLite/WAL/SHM 或迁移原始密文（`home_backup_audit` 对两类前缀标记不可分享）。
  - 恢复须二次确认并先原子撤销旧 token、grants 与待审批并将实体置为禁用；遇到跨账户密文仅允许受限启动撤销迁移。
  - 历史备份审计由 Rust 原生文件框选单个本地非链接普通文件（≤64MiB），只输出类别/字节数/禁分享标志；`moss_voice::redact::redact_line` 做重脱敏，不替代完整 DLP。
- **声纹识别（NV16）**：至少两人各录三段测试音，`person_context::calibrate` 以跨人最高分 + 0.05（下限 0.5、上限 0.95）为阈值，要求测试集零误认且本人命中 ≥2/3；结果存于 `app_secrets`（`voice.speaker.calibration`），名单变化即失效；未标定返回 `Unknown`，`may_authorize_action` 恒 `false`。**声纹仅作候选身份提示，永远不能授权加工、家居或任何设备动作**。

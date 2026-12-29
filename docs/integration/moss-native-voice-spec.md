# MOSS 内置语音服务技术书

本文只保留当前有效的总体设计、运行约定、用户已确认决定、依赖许可证与上游来源、NV19 长期记忆架构以及未完成与待验收项。早期三项目调研比对（原 §1～§3）、分阶段排期（原 §8）、规划期风险表（原 §10）、一次性本机探针数据（原 §11.3）与分阶段实施流水（原 §13、§15.1、§15.4 已完成步骤）已清理，保留章节沿用原编号不重排；历史查 Git，按日期追加的设计决定见 [`revisions/native-voice-spec.md`](revisions/native-voice-spec.md)。具体接口契约、安全门禁与分层结构分别以 [`api-contracts.md`](../developer/api-contracts.md)、[`safety.md`](../developer/safety.md)、[`architecture.md`](../developer/architecture.md) 为准。

## 0. 结论

- **小智服务端内置于 MOSS 桌面端**：小智设备的 OTA 地址直接指向运行 MOSS 的电脑（默认 `http://<moss-lan-ip>:8003/xiaozhi/ota/`），设备到 MOSS 一跳完成识别、对话推理、工具调用与语音合成，不再依赖外部 `xiaozhi-esp32-server` 或 `mcp-endpoint-server`。
- **语言与进程隔离**：主链路采用 Rust，与桌面宿主同进程，直接复用 MOSS 核心激光工具（常规 8 个激光工具）与审批状态机；界面沿用 React。基于 `sherpa-onnx` 的本地模型（判停、识别、合成、命令词、声纹）因预编译静态库包含 GPL-3.0 组件 `espeak-ng`，隔离在独立辅助进程 `moss-voice-local` 中运行，经标准输入输出通信，MOSS 本体保持 MIT（§11.2，2026-10-07 V5 用户已确认）；受管本机声音克隆（IndexTTS / GPT-SoVITS）与 Laya 本地筛选子进程的回环隔离边界见 [`safety/voice.md`](../developer/safety/voice.md) §4.9。
- **安全不降级**：内置语音统一以 `CallerContext::Voice { device_id, session_id }` 身份调用工具——运动与出光跟随全局严格模式（§5.2，2026-10-07 用户决定），R4 桌面控制工具始终拒绝；本机 Agent 见 §5.8，未放行的第三方 MCP 工具需桌面逐次批准，家居控制按设备审批，不随激光严格模式关闭而放行；新设备首次连接须在桌面主窗口允许；凭据统一存 SQLite `app_secrets`（§6）。
- **两种运行方式**：桌面端提供**官方小智**与 **MOSS 内置服务**两种运行方式（原自建外部服务端链路已于 2026-11-17 n102 下线删除，见 [`architecture.md`](../developer/architecture.md) §4b）；飞书 / 钉钉 / GitHub 渠道、角色切换与拨打设备不做（§9 V2）。

## 4. 目标架构

进程与 6 层 crate 拓扑（`moss-xiaozhi-proto`、`moss-voice-local-proto`、`moss-voice`、`moss-voice-providers`、`moss-voice-server`、`moss-xiaozhi-display`、`moss-usb-provision`、`moss-mcp-client`、`moss-agent`、`moss-home`、`moss-voice-host`、`moss-voice-local`）及宿主接线见 [`architecture.md`](../developer/architecture.md) §2、§4b～§4c。

- **独立运行时与线程隔离**：内置语音服务在专用多线程 Tokio 运行时中处理 OTA、WebSocket 与可选常连 MQTT/UDP，仅在桌面目标编译（`moss-host` 与 Android 不含内置语音服务），不占用激光 HTTP 服务、G-code 发送线程与 `0x18` 实时急停通道。
- **设备端口隔离**：WebSocket 默认监听 `0.0.0.0:8000`、HTTP/OTA 默认监听 `0.0.0.0:8003`（可在语音中心修改，不能相同），与激光宿主的 Web API 端口完全分离，只提供 `/xiaozhi/*`、`/mcp/vision/explain` 与 `/mcp/preview/*` 设备协议路由，不暴露任何激光控制或设置管理接口（路由契约见 [`voice-device-ota.md`](../developer/api-contracts/voice-device-ota.md) 与 [`voice-capabilities.md`](../developer/api-contracts/voice-capabilities.md)）。

## 5. 运行规则

### 5.1 会话与对话

1. **每台设备独立会话**：每个连接各自持有 VAD、识别流、对话历史、Opus 编解码器与 `PlaybackPump` 播放泵，多台设备互不串状态；已授权设备先建好会话并登记状态，再回复 `hello`。未配齐对话模型时以回声测试模式运行（解码 → 判停 → 重采样至 24 kHz → 重新编码回放）。
2. **协议与音频链路**：
   - 按连接声明的二进制协议版本解析音频帧（版本 1 裸 Opus、版本 2 带 16 字节头、版本 3 带 4 字节头，OTA 下发版本 1）；上行默认 16 kHz / 60 ms Opus（取设备 `hello.audio_params`），下行 24 kHz / 60 ms Opus（官方 `opus2` `bundled` `libopus`，`Audio` 模式、复杂度 10、VBR，单会话复用同一编码器）。
   - 手动模式以 `listen stop` 结束拾音；自动模式由判停（本地 Silero / TEN-VAD，异常时本会话自动退回内置 `EnergyVad` 且不中断对话；TEN-VAD 采用 100 ms 最短语音以防漏检“停止”短词）切分，保留语音开始前 1 秒开头（`PREROLL_MS`）防吞首字，单段最长 30 秒，无法解码的坏帧忽略。
   - `PlaybackPump` 流式播放前先攒启动缓冲（默认 300 ms，整句已就绪则不等），`tts start` 后留 180 ms 保护间隔，按设备缓冲余量与 60 ms 绝对时间轴发帧，句尾断流与恢复做 5 ms 淡出/淡入并经 `-2.6 dBFS` 软限幅防削波；每句字幕随该句首帧 `sentence_start` 整句下发。
3. **对话推理、切句与历史**：
   - 大模型走流式工具调用接口；同一轮多个工具并行执行（各 30 秒超时），结果按“直接朗读 / 回填再问模型 / 仅记历史”处理，单轮最多 5 次工具往返；所有由大模型触发、有副作用的执行路径必须排在 `TurnGate`（`Turn::wait_release`）之后，只有整句停止快路径例外（[`safety/voice.md`](../developer/safety/voice.md) §4.1）。
   - 首句遇逗号等停顿标点满 6 字或句末标点满 2 字即送合成，后续句末满 2 字或长分句满 18 字遇逗号/分号/冒号切，超 180 字或 6 秒强制送出；清洗 Markdown，首个表情映射为固件表情名。
   - 对话历史按长度预算（默认 4000 字，不含系统提示）从最早整轮截断，保持以用户消息开头、工具调用与结果配对完整，最后一轮始终保留。识别、大模型、工具超限或音乐异常均播报闭集简短中文原因（断网/超时固定话术启动预合成缓存），绝不回显密钥或上游地址。
4. **唤醒、退出、空闲与自然插话**：
   - 唤醒词（`listen detect`）播放缓存问候语，紧随其后的固件 `listen start` 延后至问候播完再进入拾音；命中固定退出词（或模型调用 `end_conversation`）及 120 秒无说话/无文本消息空闲（自动模式持续静音帧不算活动）时播完告别语再断开。
   - **设备端回声消除自然插话**（2026-10-08 用户确认硬件采用 ES8311 输出 + ES7210 四通道输入、MIC3 硬连喇叭输出同步回采参考，决定采用设备端回声消除配合服务端插话检测，电脑端回声消除不做；重新编译与刷写固件属需用户明确同意的操作，MOSS 不自动修改设备固件；2026-12-21 n239 用户决定 `barge_in_mode` 默认 `auto` 跟随设备 `realtime` 模式自动开启，旧 `barge_in: false` 自动迁为 `auto`，保留 `off` 供回声消除不佳的开发板手动关闭）：仅在设备 `listen start` 上报 `realtime` 拾音模式且未手动关闭时启用；开播首帧后 300 ms 内及问候/告别语期间不检测，连续语音达插话时长（300–600 ms 整数，默认 400 ms）时保留最多 1 秒开头转入新识别，先软打断暂停播报（附和、无字或模型 `stay_silent` 判定旁人说话则续播），确认对小智说话或调用工具才作废原回答；打断历史按发送时间轴记录实际播出的字（`session::heard`），未播出的标明未说出口。

### 5.2 工具身份与审批

- 内置语音调用任何工具时，身份固定为 `CallerContext::Voice { device_id, session_id }`，审计记录 `client` 为 `voice:<device-id>`（截断 64 字），审批来源为 `ApprovalSource::Voice`；`approval_required` 结果由服务端直接朗读固定提示话术，不交大模型改写，其余工具结果 `detail` 截断至 1500 字回填模型，非法 JSON 参数在宿主调用前直接拒绝。
- **内置语音的运动与出光跟随全局严格模式**（2026-10-07 n11 用户决定，取代原 n9 / 旧 §13.4“始终严格”）：用户认为内置语音运动与出光始终强制桌面批准过严，决定与官方小智链路保持一致——`MOSS_FUSION_STRICT` 开启时 R3 仅生成桌面审批；关闭时沿用现有 `confirmed=true` 参数契约与系统提示词口头确认要求（先复述材料、厚度、内容与功率速度遍数，用户下一句明确说“确认 / 开始”后才带 `confirmed=true`；注意：严格模式关闭时识别错误或模型误解可能直接触发出光，开启 `MOSS_FUSION_STRICT` 可恢复桌面批准）。R4 桌面控制工具（命令执行、打开应用等）与未分级工具不论严格模式开关**始终拒绝并写审计**（`HostBackend::always_deny_r4`）。
- 各类工具的风险分级与执行规则：

  | 工具类别 | 风险级别 | 处理规则 |
  | --- | --- | --- |
  | MOSS 查询、预览生成与计时提醒 | R0 / R1 | 直接执行（模拟轮次门禁另见 [`safety/voice.md`](../developer/safety/voice.md) §4.6） |
  | MOSS 急停与安全停止类 | R2 | 直接执行（`laser_safe_action_tool` 不可关闭） |
  | MOSS 运动与出光类 | R3 | 严格模式开启：仅生成桌面审批；关闭：沿用 `confirmed=true` 契约与口头确认提示词，模型文字不等于桌面批准 |
  | MOSS 桌面控制与未分级工具 | R4 / 未分级 | 始终拒绝并审计 |
  | 设备自带 MCP（`device__*`） | R1 | 直接执行（30 秒超时，模拟拍照受 [`safety/voice.md`](../developer/safety/voice.md) §4.6 一次性票据约束） |
  | 联网信息插件、本地知识库与本地音乐 | R0 | 默认关闭，桌面启用后直接执行（[`voice-capabilities.md`](../developer/api-contracts/voice-capabilities.md) NV11、[`safety/agent-home.md`](../developer/safety/agent-home.md) §4.3） |
  | Home Assistant 查询 / 控制 | R0 / `home_control` | 默认关闭；白名单只读查询直接执行，控制默认逐次桌面批准，可按设备允许直接执行，门锁、报警器和窗帘固定询问（[`safety/agent-home.md`](../developer/safety/agent-home.md) §4.4） |
  | 第三方 MCP（`<服务>__<工具>`） | `external_tool` | 默认停用、工具默认每次需桌面批准，仅用户确认只读风险后可逐个设为免批准（§5.4） |
  | 本机 Agent CLI（Claude Code / Codex） | `agent_run` | 默认关闭且仅在全局严格模式开启时暴露，按主窗口选择的权限模式放行（§5.8） |

### 5.3 设备自带 MCP

设备在 `hello` 中声明 `features.mcp` 时，会话经同一条 WebSocket 依次发送 `initialize`（下发 `capabilities.vision` 看图地址与令牌）、`notifications/initialized` 与分页 `tools/list`（最多 20 页），将设备工具加 `device__` 前缀并将非 `[A-Za-z0-9_-]` 字符替换为 `_`（重名不登记），调用时还原原名转发；详见 [`architecture.md`](../developer/architecture.md) §4c。

### 5.4 第三方 MCP 工具

**只能在 MOSS 桌面主窗口添加与配置，没有远程 HTTP 管理接口**；支持 `stdio` 与 Streamable HTTP（不支持旧版独立 SSE），工具策略三选一（禁用 / 默认“每次需批准” / 仅在用户确认只读风险后可选“免批准”），列表与调用两处双重校验，失败或断线重连绝不自动重放 `tools/call`。完整配置、版本化凭据引用、连接预算与 `external_tool` 审批契约见 [`moss-external-mcp.md`](moss-external-mcp.md) 与 [`voice-diagnostics.md`](../developer/api-contracts/voice-diagnostics.md) §5.1。

### 5.5 记忆

按设备隔离的 1500 字短期文字摘要（`voice_memory` 表，默认关闭，不存音频）与 NV19 长期记忆联动管理契约见 [`voice-capabilities.md`](../developer/api-contracts/voice-capabilities.md)（NV10）、[`db-schema.md`](../developer/db-schema.md) §3.14 及本文 §15。

### 5.6 视觉

小智拍照上传 `POST /mcp/vision/explain`（≤5 MiB）、多源主机摄像头（外置 USB / 局域网 MJPEG，均默认关闭且硬排除电脑内置与虚拟摄像头）、无独立视觉总开关按 `camera_look_tool` 工具开关收口（2026-12-24 n252 用户确认）、跨来源零静默回退、历史留图单调代次以及模拟轮次一次性票据门禁（n263），详见 [`voice-capabilities.md`](../developer/api-contracts/voice-capabilities.md)（NV12）、[`safety/voice.md`](../developer/safety/voice.md) §4.6 / §4.12 与 [`safety/camera.md`](../developer/safety/camera.md) §4.13。

### 5.7 插件、本地音乐与家居控制

- **联网与信息插件**（大模型原生联网搜索、本机农历、Tavily / 秘塔 / Exa / Keenable 搜索及历史和风天气 / 新闻 / RAGFlow，均默认关闭，不内置任何共享密钥，10 秒超时、禁跨域重定向）：契约见 [`voice-capabilities.md`](../developer/api-contracts/voice-capabilities.md)（NV11）。
- **本地音乐**（`play_music`，默认关闭且无目录，仅主窗口显式选定目录后建立受限只读索引，模型不得传路径或 URL）：门禁与契约见 [`safety/agent-home.md`](../developer/safety/agent-home.md) §4.3 与 [`desktop-commands.md`](../developer/api-contracts/desktop-commands.md)（NV14）。
- **Home Assistant 家居**（默认关闭，仅暴露用户勾选的白名单实体，控制动作经桌面或设备策略专用审批且至多单次 POST、结果未知绝不重发）：门禁与契约见 [`safety/agent-home.md`](../developer/safety/agent-home.md) §4.4 与 [`desktop-commands.md`](../developer/api-contracts/desktop-commands.md)（NV15）。
- 角色切换、拨打设备两个上游插件不做（§9 V2）。

### 5.8 Claude Code / Codex 调用

仅在桌面主窗口显式开启、配置专用工作目录且全局严格模式（`MOSS_FUSION_STRICT`）开启时暴露 `agent_claude_code` / `agent_codex`，每次调用生成 `agent_run`。n269 起默认编辑前询问，逐次桌面批准；接受编辑、仅计划、自动与二次确认后的完全访问按模式直接运行。两种 CLI 全局同时最多运行一个任务，忙时拒绝并作废本次批准。直接运行在探测后、进程启动前和正文写入前复核，打断后不再提交任务。子进程不继承桌面凭据或 MCP 连接，但完全访问能以当前账户权限改写磁盘上的配置和密钥；NV19 跨会话恢复仅为只读回忆，不自动重启 CLI 或继承旧审批。进程树隔离、剩余风险与命令契约见 [`safety/agent-home.md`](../developer/safety/agent-home.md) §4.2 与 [`voice-capabilities.md`](../developer/api-contracts/voice-capabilities.md)（NV13）。

### 5.9 声纹

本地固定 CampPlus 模型在独立 `moss-voice-local` 进程提取 192 维特征向量（**只存向量与姓名，不保存原始录音**，默认关闭，开启前须完成至少 2 人各 3 段测试音的应用内标定；**声纹仅作候选身份提示，永远不能授权加工、家居或任何设备动作**）。协议、按人历史/摘要隔离与命令契约见 [`speaker-enrollment.md`](speaker-enrollment.md)、[`safety/agent-home.md`](../developer/safety/agent-home.md) §4.4 与 [`desktop-commands.md`](../developer/api-contracts/desktop-commands.md)（NV16）；未实施项见 §14.2。

### 5.10 固件下发

**固件默认不推送**：固件更新属需用户明确确认的高风险操作，仅支持从桌面主窗口经原生文件框导入合法 ESP32 应用镜像、计算并落盘 `firmware/<sha256>.bin`，由用户**逐台确认推送**（展示版本、文件大小与 SHA-256）后才对已允许且 `Client-Id` 绑定一致的设备签发 24 小时一次性下载令牌 `/xiaozhi/firmware/{token}.bin`；下载完成不等于刷写成功，仅设备随后上报目标版本才记为“已升级”。完整门禁与契约见 [`safety/desktop.md`](../developer/safety/desktop.md) §4.5 与 [`voice-device-ota.md`](../developer/api-contracts/voice-device-ota.md)（NV17）。

## 6. 安全与隐私

三个上游参考项目均无审批门禁、管理端口无鉴权且明文回显密钥；MOSS 内置语音必须遵守以下底线，分域细则统一收口在 [`safety.md`](../developer/safety.md) §4.1～§4.14：

- **陌生设备默认待允许**：新设备首次请求 OTA 或连接时登记为 `pending`（`voice_devices` 表），须在桌面端确认“允许”后才签发 HMAC 设备令牌（签发密钥存 `app_secrets` 的 `voice.device_token_secret`），未允许或已撤销设备握手后仅收到 `alert` 提示即断开；撤销立即作废该设备全部在途会话与未消费审批，且 `revoked` 设备禁止移除以防绕过撤销（7 天无 token 宽限期四项条件与 `auto_allow_devices` 默认关闭规则见 [`safety/voice.md`](../developer/safety/voice.md) §4.1）。
- **管理入口仅限经来源校验的桌面主窗口**：设备端口（8000 / 8003）绝不暴露设置或审批接口；所有语音设置、模型、扩展与私密数据管理一律走 Tauri 命令并在 Rust 入口校验主窗口精确回环来源，敏感命令单独收口于 `capabilities/voice-private-main.json`（见 [`safety/desktop.md`](../developer/safety/desktop.md) §4.5 与 [`voice-private-acl.md`](voice-private-acl.md)）。
- **密钥集中存 `app_secrets`**（2026-10-07 V1 用户决定，与 Jev Key 同表）：插件、第三方 MCP、Colab、声纹标定及旧迁移语音键采用 `voice.<类别>.<名称>` 命名，统一供应商账本采用 `ai.provider.<id>.api_key` 成对绑定范围指纹（完整键名见 [`db-schema.md`](../developer/db-schema.md) §3.21），不写 `settings.json`、不进日志与诊断包，也不内置任何共享第三方 API Key；语音、插件、MCP 与状态接口只返回“是否已设置”，不返回明文（供应商账本唯一桌面查看入口与脱敏 `key_hint` 边界见 [`safety/ai-providers.md`](../developer/safety/ai-providers.md) §4.14）。密钥随 SQLite 数据库备份保存，备份文件须妥善保管。
- **不可信输入隔离与录音/图像默认边界**：记忆、检索资料、视觉描述、声纹结果与第三方工具输出均属不可信数据，不能升格为系统指令、工具授权或跳过桌面审批；识别文本不写入通用运行日志正文，对话记录、过程记录录音、主机摄像头纯内存抓拍与本机 AI 调试授权与费用确认（n268）见 [`safety/voice.md`](../developer/safety/voice.md) §4.6～§4.7 / §4.12 与 [`safety/camera.md`](../developer/safety/camera.md) §4.13。

## 7. 本地与云端模型

- **本地模型按需下载与完整性校验**（`crates/moss-voice/src/local_models.rs`）：
  - 本地模型**不打进安装包**，由语音中心按内置清单 `CATALOG`（含 2026-10-08 用户要求加入的 TEN-VAD、SenseVoice 2025、X-ASR 流式识别、Kokoro v1.1 int8、Matcha 中英及后续扩充的命令词、声纹、Qwen3-ASR/TTS、OneJev、Laya、本地视觉等模型，每项附优缺点与本机参考说明 `note`）按需下载至运行目录 `models/`。
  - 下载先写入 `models/.download/*.part`，边写边核对字节数与 SHA-256（含声码器等 `ExtraFile` 附加文件，**任一文件校验失败整体不安装**）；归档解压只接受普通文件与目录，拒绝绝对路径、`..` 与符号链接；支持配置镜像地址，哈希校验不变。保存设置时后端校验模型 `id` 存在且类别相符。
  - 各模型与按需下载的独立推理组件（`llama-server`、`speech`、`audiocpp_server`）各自适用上游许可（其中 TEN-VAD 含 Apache-2.0 附加条款**不得用于与声网竞争的产品**，`zipvoice_distill` 与 `moss_vits` 权重仅限非商用），逐项声明见根目录 [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md)。
- **本地模型辅助程序协议同步**：`moss-voice-local` 与宿主通过 `crates/moss-voice-local-proto` 的长度前缀帧协议（u32 LE 头长 ≤64 KB + u32 LE 负载长 ≤60 秒 48 kHz 16 位 PCM，截断帧直接报错）握手核对 `PROTOCOL_VERSION`；**桌面程序与辅助程序必须一起升级**，旧版本辅助程序握手直接拒绝（打包要求见 [`packaging-install.md`](../developer/packaging-install.md) §2b）。
- **受管本机声音克隆**（IndexTTS 2.5 / GPT-SoVITS v2ProPlus & v5 / Qwen3-TTS 1.7B 克隆）：模型与私有 Python 环境在「准备并试听」阶段按固定清单与 `uv.lock` 校验大小及 SHA-256 下载预置，运行期强制离线、绑定 `127.0.0.1` 动态端口与一次性令牌、仅暴露合成且参考录音只取自受控音色目录，启动前按 `memory_fit` 校验可用内存且已有受管模型进程在跑时新进程必须装得进当前剩余内存；完整安全门禁见 [`safety/voice.md`](../developer/safety/voice.md) §4.9，第三方内容初审见 [`voice-helper-license-audit.md`](../developer/voice-helper-license-audit.md)。
- **云端与本机网关模型**：语音 5 个模型槽位（`voice_llm` / `voice_asr` / `voice_tts` / `voice_vision` / `voice_jev`）统一由模型供应商账本管理，多协议源站策略、单一鉴权头、零自动付费探测、热替换与整轮不可逆切备规则见 [`api-contracts/ai-providers.md`](../developer/api-contracts/ai-providers.md) 与 [`safety/ai-providers.md`](../developer/safety/ai-providers.md) §4.14。

## 9. 已确认的决定

下表保留初版立项与早期关键用户决定的原意和日期，涉及后续演进的一并注明现行位置；其余按日期追加的用户决定统一记录在 [`revisions/native-voice-spec.md`](revisions/native-voice-spec.md)。

| 编号 / 日期 | 事项 | 用户决定与现行状态 |
| --- | --- | --- |
| V1（2026-10-07） | 密钥存放 | 用户决定存 MOSS SQLite `app_secrets`（与 Jev Key 同表），不进 `settings.json` 与日志，语音相关接口不返回原文。2026-12-21（n241）起语音 5 槽云端凭据收口至统一供应商账本同表存储；2026-12-22（n242）/ 2026-12-24（n249）用户确认仅桌面独占 `/api/ai/providers*` 提供脱敏 `key_hint` 与单点查看入口，语音/插件/MCP/诊断接口仍不回显明文（§6、[`safety/ai-providers.md`](../developer/safety/ai-providers.md) §4.14） |
| V2（2026-10-07） | 功能范围 | 覆盖设备直连对话主线、多接入点与工具开关（NV8）、第三方 MCP（NV9）、记忆（NV10 / NV19）、信息插件（NV11）、视觉（NV12）、Claude Code / Codex（NV13）、本地音乐（NV14）、Home Assistant（NV15）、声纹（NV16）、固件下发（NV17）。**飞书 / 钉钉 / GitHub 渠道、角色切换、拨打设备不做**；原“服务端打断与 AEC 暂不做”由 V7 取代 |
| V3（2026-10-07） | 设备端口 | 沿用 8000（WebSocket）/ 8003（HTTP OTA、视觉与预览），可在语音中心修改（§4） |
| V4（2026-10-07） | 语音运行链路 | 初定外部服务端保留作兼容、内置服务为主推；**2026-11-17（n102）已删除自建外部服务端链路**，现仅保留官方小智与 MOSS 内置服务两种运行方式（[`architecture.md`](../developer/architecture.md) §4b） |
| V5（2026-10-07） | 本地模型的许可证处理 | **用户已确认**：本地 `sherpa-onnx` 模型推理（判停、识别、合成、命令词、声纹）放入独立辅助程序 `moss-voice-local`，以 GPL-3.0-or-later 单独发布源码；MOSS 本体保持 MIT（§11.2） |
| n11（2026-10-07） | 内置语音加工授权 | **用户决定**：认为“内置语音运动与出光始终强制桌面批准”过严，改为**跟随全局严格模式开关**（与官方小智链路一致），原 n9“始终严格”作废；R4 桌面控制工具不论开关始终拒绝（§5.2） |
| V6（2026-10-08） | 语音体验优化（NV8a） | **用户决定实施**五项优化：停止类指令本地快速通道（2026-10-12 按用户要求支持流式中间识别整句命中立即急停，“暂停”不进急停通道）、常用只读指令本地匹配（2026-12-24 n253 起固定开启）、识别热词、本地合成边合成边播、各环节耗时记录（门禁见 [`safety/voice.md`](../developer/safety/voice.md) §4.1）；语义判停、端到端语音模型、严格模式关闭时的本地口头确认列为可选项暂不决定（§14.3） |
| V7（2026-10-08） | 自然打断（NV8b） | **用户确认硬件前提**（ES8311 输出 + ES7210 四通道输入、MIC3 硬连喇叭输出同步回采参考；重编与刷写固件属需用户明确同意的操作）并**决定实施**设备端回声消除配合服务端 `realtime` 自然打断，电脑端回声消除仍不做；**2026-12-21（n239 用户决定）**将 `barge_in_mode` 默认改为 `auto`（旧 `barge_in: false` 自动迁为 `auto`，保留 `off` 手动关闭，§5.1） |
| 可选模型（2026-10-08） | 本地可选模型清单 | **用户要求**在首批 3 个本地模型外加入 TEN-VAD、SenseVoice 2025、X-ASR 流式识别、Kokoro v1.1 int8、Matcha 中英供自行选用，并在每个模型后附简要优缺点说明（§7） |

## 11. 依赖库与许可证方案

### 11.1 核心依赖与许可证核实（2026-10-07，读源码）

| 库 | 版本 / 提交 | 许可证 | 核实结论与现行用法 |
| --- | --- | --- | --- |
| `sherpa-onnx`（Rust 绑定） | 1.13.8（仓库 `99ddefa`） | Apache-2.0（预编译静态库含 GPL-3.0 组件，见 §11.2） | 仅在独立辅助进程 `moss-voice-local` 中使用（移动端不编译）。构建时下载官方预编译静态库（离线构建可设 `SHERPA_ONNX_LIB_DIR`），**静态库内含 `espeak-ng`（GPL-3.0）** |
| `opus2` | 0.4.0 | MIT 或 Apache-2.0 | 生产采用 `bundled` 从源码静态编译官方 `libopus`（BSD，构建需 CMake 与 C 编译器；早期试用的纯 Rust `mousiki` 后端因设备语音模式不兼容已于 n94 停用） |
| `univoice`（Rust 版） | `main-rs` 分支 `021113f`（crates.io 0.1.6） | MIT | **不直接作为 Cargo 依赖引入**（避免重复引入旧版 `reqwest` / `tungstenite` / `native-tls` 及 CLI 依赖）；仅移植其豆包流式识别与双向合成二进制帧协议至 `crates/moss-voice-providers/src/doubao/{sauc.rs,bidirection.rs}`，修正未知事件号、失败终态与越界检查，并在文件头与 [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md) 保留 MIT 版权声明 |
| `rmcp`（官方 MCP Rust SDK） | 3.5.1（仓库 `08e0211`） | Apache-2.0 | 用于 `moss-mcp-client` 连接第三方 `stdio` 与 Streamable HTTP MCP 服务；**不含旧版独立 SSE 客户端**，仅提供旧版 SSE 的服务在界面明确提示不支持 |

### 11.2 许可证问题：espeak-ng（GPL-3.0）与“本地模型辅助进程”方案

- `sherpa-onnx` 的预编译静态库包含 `espeak-ng` 与 `piper_phonemize`（`sherpa-onnx-sys/build.rs` 的 `SHERPA_ONNX_STATIC_LIBS`），供 Kokoro、VITS 等合成模型做音素转换；`espeak-ng` 采用 GPL-3.0 许可。
- MOSS 本体采用 MIT 许可。若将含 GPL-3.0 代码的静态库直接链接进 `moss-desktop` 并对外分发，会使整个主程序受 GPL-3.0 约束；且 `sherpa-onnx` C API 在同一目标文件中同时包含识别与合成接口，仅用识别亦可能带入 `espeak-ng`。
- **采用方案（V5，2026-10-07 用户已确认）**：
  - 将所有基于 `sherpa-onnx` 的本地模型推理（判停、命令词、识别、合成、声纹）放入独立辅助程序 `moss-voice-local`（`apps/moss-voice-local/`）。
  - 辅助程序单独以 **GPL-3.0-or-later** 许可发布源码（含 `apps/moss-voice-local/COPYING`），MOSS 主进程仅通过标准输入输出（帧化的 JSON 头 + 二进制 PCM 音频，`crates/moss-voice-local-proto`，MIT）与它通信，两者是独立程序；MOSS 本体继续保持 MIT。
  - 附带隔离收益：辅助程序异常退出不会波及 MOSS 主进程与激光急停，未启用对应本地模型时不启动辅助进程。
- **未采用的备选方案**（仅作许可证边界对照记录）：① MOSS 整体改为 GPL-3.0；② 从源码自编译 `sherpa-onnx` 并设 `SHERPA_ONNX_ENABLE_TTS=OFF` 关闭本地合成。
- 以上是对许可证条款的一般理解，**不构成法律意见**；对外分发含辅助程序的专用安装包前须先完成全部静态原生依赖的许可证与对应源码闭环审核（当前阻塞状态与发布门禁见 §14.2、[`safety/desktop.md`](../developer/safety/desktop.md) §4.5 与 [`voice-helper-license-audit.md`](../developer/voice-helper-license-audit.md)），如有疑问应咨询专业法律人士。

## 12. 来源

`xiaozhi-esp32-server`、`haimen`、`xiaozhi-client` 与 `univoice` 均为 MIT 许可：借用或移植代码的源文件在头部注明来源项目、锁定提交号与原文件路径，按行为或思路重写的模块在模块注释中注明参考出处，完整版权与许可正文汇总于根目录 [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md)。

- xiaozhi-esp32-server：<https://github.com/xinnan-tech/xiaozhi-esp32-server>（`7a260ee`，MIT）
- haimen：<https://github.com/shenjingnan/haimen>（`513d9e6`，MIT）
- xiaozhi-client：<https://github.com/shenjingnan/xiaozhi-client>（`fe3c382`，MIT）
- sherpa-onnx Rust 绑定：<https://docs.rs/sherpa-onnx>（官方 1.13.8，Apache-2.0）；源码 <https://github.com/k2-fsa/sherpa-onnx>（`99ddefa`）
- univoice Rust 版：<https://github.com/shenjingnan/univoice/tree/main-rs>（`021113f`，crates.io 0.1.6，MIT）
- rmcp：<https://github.com/modelcontextprotocol/rust-sdk>（`08e0211`，3.5.1，Apache-2.0）
- opus2：<https://github.com/cijiugechu/opus2>（0.4.0，MIT / Apache-2.0）
- xiaozhi-esp32 固件（协议依据，只读核对未借用代码）：<https://github.com/78/xiaozhi-esp32>（`0d576d3`）`main/protocols/websocket_protocol.cc`、`main/protocols/protocol.h`、`main/ota.cc`、`main/application.cc`

## 14. 未完成与待验收

### 14.1 NV10～NV18 跨组件核验约定与独立待验项

下表保留跨组件安全不变量与需真实账号、真实硬件或干净环境独立完成的验收项；实机执行顺序见 [`moss-hardware-acceptance-plan.md`](moss-hardware-acceptance-plan.md)（2026-11-15 用户决定实机验收不再排期，上机时按该手册逐档执行）。

| 阶段 | 跨组件核验不变量 | 验证重点 | 独立真实验收（待验） |
| --- | --- | --- | --- |
| NV10 记忆 | 总结失败保留旧摘要；关闭、编辑、清空或撤销后迟到的后台总结不得覆盖新状态 | 设备隔离与 revision 并发写回 | 真实大模型总结质量与隐私边界 |
| NV11 信息插件 | 只访问已配置服务，凭据与上游原始错误正文不进入工具结果 | 缺字段、超时、限流与禁跨域重定向 | 真实第三方账号、数据来源与限额 |
| NV12 视觉 | 上传只校验当前已允许设备与授权代次，绝不借 HTTP 请求登记或放行设备 | 身份、并发配额与撤销后迟到结果 | 真实相机与小智设备端到端识图 |
| NV13 Agent | 绑定任务、工作目录、规范化 CLI 路径与版本、配置代次，批准单次消费 | 撤销、停止、进程树清理与路径边界 | 真实 CLI 版本、权限边界与账号计费调用 |
| NV14 音乐 | 播放中断后清空旧队列与旧代次，不跨会话续播 | 目录安全根、句柄复检、损坏音频与分帧 | 真实 MP3/FLAC/Ogg 文件听感、断音与插话 |
| NV15 家居 | 执行前复核白名单实体、许可与审批摘要，结果未知记 `result_unknown` 且绝不自动重发 | 配置或凭据变更、撤销与重复批准拦截 | 真实 Home Assistant HTTPS 逐实体控制 |
| NV16 声纹 | 模板与固定模型匹配，身份候选绝不授予任何执行权限 | [登记与隔离](speaker-enrollment.md)、删除或换会话后迟到结果作废 | 真人误接收率（FAR）、误拒绝率（FRR）与重放边界 |
| NV17 固件 | 核对应用镜像头、版本/ELF、设备授权与 SHA-256，**下载完成不等于刷写成功** | 重放、过期、撤销与中断恢复 | 真实刷写单独授权、串口兜底，无自动降级 |
| NV18 交付 | 同批构建、许可门禁与资源清单见 [`packaging-install.md`](../developer/packaging-install.md) §2b | 解包、对应源码复建、协议与版本核对 | 干净环境新装、升级、回退、卸载与原生许可闭环 |

默认关闭与分层记录原则：记忆、联网插件、本地音乐、声纹与主机侧（外置 USB / 局域网）语音摄像头均**默认关闭**（视觉看图按 2026-12-24 n252 无独立总开关，在「MOSS 内置工具」关闭 `camera_look_tool` 即彻底停用），本机 Agent 默认关闭且仅严格模式下按所选权限运行，Home Assistant 默认关闭且控制动作逐次审批，固件与唤醒词默认不推送；声纹开启后加工仍需按规则批准、停止快路径始终可用。配置保存、软件实现、自动化测试、安装包构建与真实硬件/账号验收分别记录，不得相互顶替。

### 14.2 尚未实施、未闭环与待确认项

- **NV18 带 `moss-voice-local` 专用安装包与原生依赖许可（未闭环，不得标为完成或对外分发）**：`sherpa-onnx` 预编译静态库内 13 个静态链接目标（含 GPL-3.0 的 `espeak-ng` 及 ONNX Runtime 递归依赖）的原生二进制/源码对应独立审核与完整许可证文本闭环尚未通过，受管 GPT-SoVITS 上游权重/词典/Python 依赖许可亦仅完成初记而未经逐项审核；代码签名与干净 Windows 虚拟机安装/升级/卸载实测未做（2026-11-15 用户决定不再排期）。发布流水线在门禁未通过前自动扣留含 sidecar 安装包与 `darwin-*` 应用内整包更新目标，详见 [`packaging-install.md`](../developer/packaging-install.md) §2b～§2c、[`safety/desktop.md`](../developer/safety/desktop.md) §4.5 与 [`voice-helper-license-audit.md`](../developer/voice-helper-license-audit.md)。
- **本地模型外部目录导入**：直接使用本机已下载好的外部模型目录尚未实施（当前统一按内置清单下载校验到运行目录 `models/`）。
- **NV16 声纹扩展与生产级真人标定**：至少 3 人的同人/异人/噪声/距离/重放 FAR/FRR 真人标定报告及可信加载流程未做（`scripts/speaker/calibrate-speaker.mjs` 仅输出离线诊断报告，不直接开启生产识别）；早期规划的可选“仅已登记说话人可发起加工请求”限制（默认关闭）、姓名注入提示语、上传 WAV 登记与外部 `voiceprint-api` 兼容均未实施（详见 [`speaker-enrollment.md`](speaker-enrollment.md)）。
- **受管 GPT-SoVITS 国内镜像与未测平台**：配了国内镜像时准备阶段将 `uv.lock` 中的 `files.pythonhosted.org`、`download-r2.pytorch.org` 下载前缀替换为清华 PyPI 与南大 PyTorch 镜像同路径前缀（轮子 SHA-256 仍由 `uv.lock` 校验，失败回退官方源，见 [`safety/voice.md`](../developer/safety/voice.md) §4.9），属缓解官方源低速的取舍，2026-12-27 用户确认保留（n265）；此外 GPT-SoVITS v5、Windows、Linux 与 CUDA 加速路径尚未完成实机实测。
- **其余待实机与真账号验收项**：真实小智设备 OTA 接入、回声/播放无断音与嘈杂环境判停（HW-08）、真人语音各环节耗时与停止快路径误触发率（HW-09）、开启固件 AEC 后的 `realtime` 自然打断（HW-10）、真实豆包流式账号首句延迟对比、真实官方小智接入点多地址在线与 JWT 载荷真实字段、第三方 MCP 真实下游服务联调、NV19 长期记忆真实 GUI/模型/设备/资料库端到端验收。

### 14.3 可选项（尚未决定是否实施）

以下选项仅保留设计边界，不排期；新增外部服务、打包组件或真机测试均须用户另行决定与授权：

| 编号 / 来源 | 内容 | 预期收益 | 代价、风险与硬性约束 |
| --- | --- | --- | --- |
| VO-1 语义判停（2026-10-08 列入） | 结合句尾未完词/数字单位规则或轻量轮次模型决定是否延后判停（注：早期本地尾音判停模型已在 n185 清理，当前仅开启 Jev 时支持流式未说完续听） | 减少报参数或思考停顿时的半截抢话 | 误判时整句多等数百毫秒；额外本地模型增加体积与内存占用 |
| VO-2 端到端语音模型（2026-10-08 列入） | 新增豆包实时语音、OpenAI Realtime 等“语音进、语音出”可选对话提供方用于闲聊 | 首音响应更快、语气自然、支持端到端插话 | 原始音频全量上云且费用较高；缺少稳定逐字稿（审计与停止快路径仍须本地并行识别或命令词检测兜底）；**工具调用仍必须走 `CallerContext::Voice` 与既有审批门禁** |
| VO-3 严格模式关闭时的本地口头确认（2026-10-08 列入） | 严格模式关闭时不再只靠模型填 `confirmed=true`：由 MOSS 记下待执行 R3 工具及参数摘要，下一句**必须在本地匹配到明确确认词**（如“确认开始”“开始加工”）且参数与刚复述的一致才放行，否则拒绝并重述；可与声纹（NV16）结合只允许已登记的人确认出光 | 识别错误或大模型误解无法单独触发运动或出光 | 多一轮固定口头确认；严格模式开启时已由桌面审批覆盖 |
| NV19 可选扩展（2026-10-12 列入） | 向量数据库、OpenViking 独立服务与 Skills 智能发现（须先用固定问答集对比命中率、P95 延迟、Token 费用、CPU/内存/磁盘与离线表现后再决定） | 提升大规模非结构化知识召回与流程发现能力 | OpenViking 独立服务需 Python 3.10+ / `uv`（官方安装器仅支持 macOS/Linux，Windows 需走 Docker）并依赖付费或重型 Embedding / VLM；作为不改源码的独立外部服务义务较小，**若打进 MOSS 安装包即构成分发，必须满足上游主项目 [OpenViking AGPLv3](https://github.com/volcengine/OpenViking) 许可要求**（仅 `crates/ov_cli` 为 Apache-2.0） |

## 15. NV19 长期记忆与智能上下文升级

**当前状态**：NV19-01～08 已实施。SQLite 表结构、写入约束与 FTS5 索引见 [`db-schema.md`](../developer/db-schema.md) §3.16～§3.17，桌面主窗口命令契约见 [`desktop-commands.md`](../developer/api-contracts/desktop-commands.md)（NV19），界面交互见 [`voice-privacy-and-logs.md`](../developer/frontend-behavior/voice-privacy-and-logs.md)。**语音检索与自动提取均默认关闭**，须在经来源校验的桌面主窗口显式开启；真实 GUI、模型、设备与资料库验收见 §14。

### 15.2 内容、层级与可信归属

| 上下文类别 | 示例 | 归属与使用要求 |
| --- | --- | --- |
| 用户偏好 | 回答风格、习惯 | 设备或可信个人范围内可查看、修订、删除 |
| 设备事实 | 型号、固件与已验证配置 | 记录适用设备型号与固件版本，**过期或不匹配内容不得直接套用** |
| 技术知识 | 说明书、项目文档 | 来源与文件指纹可追溯，仅用户显式授权的目录可检索 |
| 任务上下文 | 项目决策、待办、测试证据 | 按项目 / 工作区隔离，实际进度须再次核对 |
| 故障经验 | 现象、排查、验证过的修复 | 严格区分候选 / 已验证 / 已作废，保留适用机型范围 |

- 参考 [OpenViking 官方三层上下文](https://github.com/volcengine/OpenViking/blob/main/docs/en/concepts/03-context-layers.md)：L0 为**目录级摘要**（≤256 字），L1 为**目录级概览**（≤4000 字），L2 为按需从磁盘读取的原文（不入 SQLite）。MOSS 使用逻辑索引，不给每个普通文件生成三份副本，也不照搬虚拟文件系统。
- 检索采用**单次带过滤条件的查询**：先按宿主核实的可信 `scope`、权限、类别与启用目录过滤，再用 L0/L1 及无正文段落倒排索引定位并按需读取 L2，不做逐层递归下钻或父子目录分数传递（[OpenViking 检索文档](https://docs.openviking.ai/en/concepts/07-retrieval) 已移除该机制）。
- 中文全文检索使用内置 SQLite FTS5 `trigram` 分词器，查询词少于 3 个字时回退转义 `LIKE`；RAGFlow 为可选外部只读后端（复用白名单数据集，不放宽网络门禁）。检索结果保留来源、时间与验证状态，受 Token、并发与超时上限约束，失败时安全降级为现有摘要。
- 检索分两档：**快速检索**（语音对话默认，不经大模型改写查询；闲聊、急停与本地快捷命令不触发检索，避免增加语音延迟）与**深度检索**（仅桌面主窗口可用，可调用已配置大模型规划查询并重排）。
- 设备参数、材料实验结果与校准记录以 SQLite 既有业务表为唯一真实源，检索时直接读取原表，不复制进记忆表以免数据漂移。
- Resource（知识资料）、Memory（偏好 / 事实 / 经验）与 Skill（受控流程）严格分离；不自动安装、不自动赋权，也不由检索文本触发外部工具调用。

### 15.3 迁移、隐私和设备安全

- 旧 `voice_memory` 表保留兼容（可由用户在桌面主窗口显式导入为候选记忆），新增结构化条目与提取运行记录独立建表迁移，不覆盖历史数据。
- 每次对话候选提取只允许新增候选并生成变更清单（`context_extraction_runs`：记录新增项与跳过原因），可在桌面主窗口查看并整批撤销（`revert`）。
- **新增自动采集、本地目录索引与云端模型处理均默认关闭**，须经用户明确确认后才执行；不持久化原始音频、完整语音逐字稿或完整工具参数，不索引密钥、审批文本、G-code、系统敏感目录及未经用户选定的文件。
- 个人 / 设备 / 项目 / 工作区 `scope` 只由宿主真实会话与授权代次构造，绝不信任模型或请求自报身份；声纹未完成有效标定（`Calibration=None`）时不可开放按人检索，**未知说话人不得回退到他人的私有摘要或个人记忆**。
- **记忆、检索资料与恢复摘要均属不可信数据**，绝不能升格为 `system` 指令、桌面审批、设备连接/加工参数或执行授权；激光加工、Home Assistant、固件 OTA、第三方 MCP 与本机 Agent 均继续遵守各自独立的安全门禁，**已消费或执行结果未知的动作绝不自动重放**。

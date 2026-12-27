# 开发规范

实现层约定。安全边界、验证、结果状态和 CHANGELOG 规则见 [`AGENTS.md`](../../AGENTS.md)。

## 项目结构

| 目录 | 职责 |
| --- | --- |
| `crates/laser-contracts` | 跨 crate 共享的强类型模型与 JSON Schema，无内部依赖 |
| `crates/moss-ai-protocol` | Rank 0 公共 AI 协议层（`default = []`，可选 `blocking` / `async` 特性）；禁止 `laser-core` / `laser-device` / `laser-tools` 依赖 |
| `crates/laser-core` | 纯算法（字体、光栅、矢量、G-code、材料推荐、参数范围），不做 I/O |
| `crates/laser-device` | 串口 / Telnet 传输、握手、预检、流控、实时字节、`FakeGrbl` |
| `crates/laser-runtime` | 激光与语音共用的运行时层：`.env` 配置、运行目录、SQLite schema 与各类存储（Agent / 上下文 / 知识库 / 固件）、`RuntimeStore` |
| `crates/laser-tools` | `ToolCatalog` 与不依赖宿主的工具实现 |
| `crates/laser-mcp` | JSON-RPC 服务、工具分发、小智 WebSocket 桥 |
| `crates/laser-api` | HTTP 路由、workflow 状态机、发送门禁、材料实验室、配对鉴权、嵌入前端 |
| `crates/laser-host` | 启动组装、退出协调、语音工具分发与第三方 MCP 接线 |
| `crates/moss-agent` | 本机 Agent（NV13）CLI 识别、受限进程运行器与桌面审批桥（仅桌面） |
| `crates/moss-home` | Home Assistant 家居控制（NV15）策略、审批与 HTTPS 传输（仅桌面） |
| `crates/moss-process` | 第 0 层跨平台子进程生命周期守卫：Windows Job Object（`KILL_ON_JOB_CLOSE`）进程树托管句柄 |
| `crates/moss-usb-provision` | 小智 USB 一键配网：读写 NVS、回读校验与失败恢复、预签设备令牌（仅桌面） |
| `crates/moss-xiaozhi-proto` | 小智设备协议：消息、音频帧、设备 token、OTA |
| `crates/moss-xiaozhi-display` | 小智彩屏渲染、护目镜小机器人动图、中文字库与全屏画风/唤醒词 `assets.bin` 纯构造（零网络与异步依赖） |
| `crates/moss-voice-server` | 内置语音服务：OTA / WebSocket、设备允许、会话、插件（仅桌面） |
| `crates/moss-voice-providers` | ASR / LLM / TTS 提供方（OpenAI 兼容、本地模型 `moss-voice-local` / `speech.cpp` / `audio.cpp`、豆包流式、千问 / 百炼原生 SSE 流式合成与声音克隆、微软 Edge 免费朗读、自建 GPT-SoVITS / IndexTTS 流式克隆） |
| `crates/moss-voice` | 语音中心设置与链路切换（官方 / 内置）、内置服务的模型配置与本地模型管理（仅桌面） |
| `crates/moss-voice-host` | 内置语音与长期记忆宿主总装配（零 Tauri/UI 依赖，`BuiltinVoice` / `ContextHost` 编排，仅桌面） |
| `crates/moss-voice-local-proto` | 与本地模型 helper 的帧协议 |
| `crates/moss-mcp-client` | 第三方 MCP 客户端（stdio / Streamable HTTP），默认拒绝 Ask |
| `apps/moss-host` | 命令行宿主 `serve` |
| `apps/desktop` | Tauri 2 桌面与 Android 外壳 |
| `apps/moss-voice-local` | 本地模型 helper（GPL-3.0，独立 Cargo 工作区，不在根 workspace） |
| `frontend/` | React + Vite；`tests/*.test.mjs` 单测，`tests/e2e/` 端到端 |
| `tests/golden/` | 黄金样本；`mcp_tools.json` 被 `laser-mcp` 编译期嵌入 |
| `tests/fixtures/` | 字体（编译期嵌入）与示例图片 |
| `scripts/` | 根目录放日常入口：统一验证 `verify.mjs`、CHANGELOG 归档 `archive-changelog.mjs`、crate 分层 `check-crate-layers.mjs`、仓库规范 `check-repo-hygiene.mjs`、启动器、桌面热重载与快速同步、缓存清理、E2E 调度、安装包构建、发版；另有图标生成、合成音频夹具生成等开发工具 |
| `scripts/voice-helper/` | 带语音 helper 的专用安装包构建、包内容核查、原生依赖许可审计与源码收集（NV18） |
| `scripts/speaker/` | 声纹标定与 helper 实测（NV16） |
| `scripts/voice-bench/` | 整条语音链路实测的说话片段生成与结果汇总（配合 `moss-voice-server` 的 `real_local_chain_matrix`）；`endpoint-review.mjs` 从完整过程记录统计判停抢话与白等（n112） |
| `scripts/voice-bridge/` | N 卡自建开源克隆模型流式兼容服务端脚本与单测（`indextts_server.py`、`test_indextts_server.py`，默认监听 `127.0.0.1`，未传 `--ref-audio` / `--voices-dir` 时仅自动挂载脚本同级 `voices/` 目录、禁回落任意 `cwd`，将 IndexTTS / IndexTTS2 暴露为兼容 `api_v2` `/tts` 的 HTTP chunked WAV 流）；受管 GPT-SoVITS 另有桥接程序 `gpt_sovits_server.py`（只暴露 `POST /tts`、回环 + 一次性令牌，随 `moss-voice` 打包，单测 `test_gpt_sovits_server.py`）与源码清单 / 依赖锁生成脚本（`gen-gpt-sovits-source-manifest.mjs`、`gen-gpt-sovits-uv-lock.mjs`） |
| `scripts/laser-bench/` | 激光雕刻机 AI 自主测试（L0 隔离回环模拟机全自动与不变量检查、L1 真机只读白名单核对与脱敏归档，r74） |
| `scripts/ai-test/` | AI 自主测试统一命令（`scripts/ai-test.mjs`）、测试清单 `registry.json`、统一脱敏归档、分位数统计与归因模块（操作步骤见 `.agents/skills/moss-test/SKILL.md`） |
| `scripts/find-code/` | 接口与模块实时定位命令（`scripts/find-code.mjs`）的源码、契约文档与交叉引用扫描分片 |
| `scripts/tests/` | 脚本单测，CI 以 `node --test scripts/tests/*.test.mjs` 运行 |
| `.githooks/` | 受管本地 Git 钩子（`pre-commit`、`commit-msg`），通过 `node scripts/verify.mjs --install-hooks` 启用 |

分层与依赖方向见 [架构总览](architecture.md) §2，由 `scripts/check-crate-layers.mjs` 把关；新增 crate 先在该脚本的 `LAYERS` 登记层级。脚本与文档按用途命名，任务代号（NVxx）只写在正文里。只有多个 crate 确实复用时才下沉到 `laser-core` 或 `laser-contracts`。

定位现有 HTTP 路由（含 `/debug/v1` 与内置语音路由）、Tauri 命令、MCP 工具或工作区模块时，优先现场扫描源码而非全仓盲搜：

- `node scripts/find-code.mjs <关键词…>`：大小写不敏感、多词同时匹配（中文可匹配契约标题与说明），输出后端处理函数、前端调用方、契约章节、相关测试与所属模块 `AGENTS.md` 的 `文件:行号`（默认最多 10 条，可加 `--type http|tauri|mcp` 缩小范围，无命中时提示 3 个近似名称）。
- `node scripts/find-code.mjs --list [http|tauri|mcp|modules]`：按类别单行罗列全部条目或模块职责；加 `--json` 输出等价 JSON；`--check` 仅报告源码与契约文档之间的双向缺漏（退出码恒为 0）。

## AI 改模块前的规则检查

[Claude Code](https://code.claude.com/docs/en/hooks)、[Codex](https://developers.openai.com/codex/hooks) 和 [Antigravity](https://antigravity.google/docs/hooks) 的项目级 PreToolUse 都调用 `scripts/agent-hooks/module-rules.mjs`（需 Node 和 Git）。编辑、补丁或明确写文件的命令涉及模块时，检查当前会话记录中的读规则动作（含 Claude 自动加载）。没有读过就合并拦一次，给出各模块 AGENTS.md 全文，看完按规则重试即可。不修改命令、不批准操作。读命令、模块外、规则文件本身和无法判断的写法放行。对话记录缺失时按未读处理，连会话编号和记录路径都没有、解析或执行出错时放行。复杂 shell、变量路径和对话格式变化可能造成漏判或误判。

按完整 JSONL 行分块扫描，目标模块都已读时提前结束，不设 128 MiB 文件上限。Codex 认成功完成的 `CommandExecution`，按该命令的工作目录解析路径。Antigravity 认 `tool_calls` 中的 `read_file` 和 `run_command`，兼容普通和二次 JSON 编码的参数。仅在任务书、搜索结果中出现路径不算读过。

跨工作树写入按目标检出的模块清单取规则，Git 公共目录相同的工作树按模块共享已读状态。已移除的工作树无法再核实归属，其历史读取可能不计入。旧检出缺少脚本时静默放行，不产生记录。

运行 `node scripts/agent-hooks/report.mjs --days 7`（默认 7 天）查看各家运行、漏读、错误和最近时间。只读等无需检查的调用也计运行次数。某家在统计期内漏读至少 5 次且没有涉及模块的已读放行时，报告会提示排查对话记录格式。各工作树共用 Git 公共目录下的 `moss-agent-hooks/log.jsonl`，仅记时间、来源、会话编号、模块及结果，超过 2 MiB 保留最近约一半。单独按会话散列保存拦过的模块名，轮转后重试仍放行。未启动或无法写日志的钩子不会留下记录。

报告还会只读核对本机的会话记录。Codex 扫描 `~/.codex`、`$CODEX_HOME` 和 `~/.kettu/agents/codex~*` 的 `sessions` 与 `archived_sessions`，Claude 扫描 `~/.claude/projects`，Antigravity 扫描 `~/.gemini/antigravity-cli/brain/*/.system_generated/logs/transcript.jsonl`。只在运行报告时扫描，按文件修改时间预筛，再按块读执行事件。按钩子使用的会话编号合并恢复和子会话。

“无钩子记录”列出实际执行过匹配工具、但没有任何钩子记录的会话编号和 UTC 开始时间。只统计报告期内、该客户端首条保留日志之后开始的会话。与首个有记录的会话同时进行、在首条日志后执行过工具的较早会话单列为“启用交界待核对”。两项都排除早于整个保留日志的会话。现存检出按 Git 公共目录核对，已删除工作树按主检出旁的 `<仓库名>-worktrees` 目录推断并标注，归属不明的只计数。旧分支没有脚本、临时关闭或写日志失败都可能造成无记录。

Codex 0.180 在受信任项目内输入 `/hooks`，方向键选 `PreToolUse` 并回车，选中运行 `module-rules.mjs` 的条目，核对来源和命令后在该条目按 `t` 信任（事件列表页的 `t` 会信任全部）。已信任条目可用空格切换启用状态。用户信任记录在 `$CODEX_HOME/config.toml`（默认 `~/.codex/config.toml`）的 `hooks.state` 下，按条目保存 `trusted_hash`。定义变化后重新审阅。链接工作树可能从主检出加载配置，以列表显示的来源为准，命令从当前工作树找脚本。

临时关闭可在启动客户端前设置环境变量 `MOSS_AGENT_HOOKS_OFF=1`，取消变量并重新启动即可恢复。此开关只跳过本检查和记录。

## 代码约定

- 新增或删除激光 MCP 工具：同步 `ToolCatalog`（`LASER_TOOLS` / `DESKTOP_TOOLS`）、`dispatch_tool_call_with`、`laser-contracts` 参数结构与 `risk.rs::tool_risk` 分级、`tests/golden/mcp_tools.json` 及 `moss-voice-server/src/jev.rs::groups_of_builtin_tool` 粗筛归组。
- 需要持久化或真实设备的工具经 `HostBackend` 转发到 `ApiService` 现有路由，与网页共用门禁；不在 `laser-tools` 直连数据库或设备。
- 内置语音新工具由 `ToolExecutor` 组合，名称不含 `__`（`device__` 保留给设备端硬件 MCP，其他 `<server>__<tool>` 分流到第三方 MCP）；密钥只存 `RuntimeDb::app_secrets`。
- Jev 工具与上下文筛选（`moss-voice-server/src/jev.rs`）：工具超过 20 个时严禁按单工具平铺 `noul`（避免约 3% 独立误报率累积漏入无关工具），内置与扩展工具统一收拢为既有 6 个业务域粗筛组（删除工具时按当轮实际启用工具动态提问，新增工具通过静态表 + 名称/描述自动归组兜底）；第三方外部 MCP 少量（`<= 6`）合并为单开关，较多（`> 6` 且跨多服务）时按 `<server>` 生成 Server 级开关；`state` 单条候选恒 `<= 600` 字符、仅带最近 2 轮极简文本上下文。
- `laser-tools`、`laser-device`、`laser-core` 不依赖 `serde_json`、不用 `Value` 动态访问；`crates/laser-contracts/tests/type_boundary.rs` 会拒绝。
- 环境变量集中在 `laser_runtime::LaserSettings` 与 `laser_tools::resolve_connection_spec` 读取。
- 数据库迁移加在 `RuntimeDb::migrate`，事务内执行、可重跑，使用实际下一可用版本号。
- 新增 Tauri 命令：在 `apps/desktop/src-tauri/build.rs` 的 `AppManifest::commands` 登记，并加入对应 capability（通用命令在 `default.json`，主窗口专属特权命令在 `voice-*.json` 并固定精确后端来源；系统通知命令 `desktop_notify` 在 `desktop-notify.json`，只授权这一条，不授权插件自带命令）；敏感语音命令同步 `frontend/tests/voicePrivacyAcl.test.mjs`。漏登记会在运行时被 ACL 拒绝，曾导致启动失败和黑屏。
- 会创建窗口的 Tauri 命令必须写成 `async fn`：Windows 上在同步命令里建窗口会让主线程死锁（新窗口白屏、程序无响应），`moss-desktop` 的 `window_creating_commands_are_async` 会检查。
- 前端确认一律 `await showConfirm(...)`（`appDialog.js`），新页面入口挂 `<AppDialogHost />`；直接调用 `confirm`/`alert`、`window.confirm`/`alert` 会被 `frontend/eslint.config.js` 拦截（桌面端原生确认框返回 Promise，直接判布尔值会跳过确认）。
- 前端渲染预算（2026-11-29 加门禁，融合技术书 r84 / r85）：`backdrop-filter` 只给吸顶顶栏、弹窗、下拉菜单、固定浮层这类窄条或静态覆盖层（规则总数上限 19），随页面滚动的大卡片（`.hud-card`、`.bottom-drawer`、画板侧卡等）、全高侧栏（`.ob-side`）以及按钮、标签、表头格、列表项等成批元素均不得挂 `backdrop-filter`；卡片聚光等高频写入的 CSS 自定义属性必须声明 `@property { inherits: false; }` 并在滚动期暂停重绘；无限循环动画只动 `transform` / `opacity`（发光呼吸用伪元素静态 `box-shadow` + `opacity`）；全屏装饰层不用实时 SVG 滤镜与混合模式；`window` / `document` 上的滚轮与触摸监听必须 `passive: true`；Windows 桌面主窗口在 `tauri.conf.json` 保持 `--force-high-performance-gpu` 并显式保留 wry 默认禁用的三项特性。由 `frontend/tests/renderBudget.test.mjs` 检查，确需超预算时调高上限并写明原因。
- `.ps1` 纯 ASCII（兼容 PowerShell 5.1）、禁整文件 `#![allow(clippy::...)]`、敏感路径与提示词字数上限由 `scripts/check-repo-hygiene.mjs` 检查；`[lints] workspace = true` 与 `test-memory-secret-store` 仅限 `[dev-dependencies]` 由 `scripts/check-crate-layers.mjs` 检查。
- 桌面热重载（`scripts/dev-desktop.ps1`）：仅 debug 构建读取 `MOSS_DEV_UI_ORIGIN`（固定白名单 `http://127.0.0.1:5177` / `5173`）让主窗口连接 Vite 热更新；release 构建恒忽略该变量。
- 平台差异显式分支，不支持时返回明确原因；各平台的坑见下文[平台差异](#平台差异)。
- 工具名、HTTP 路由、错误码、响应字段和用户可见文案都是契约：改动前更新 [Web API 契约](api-contracts.md) 与测试断言。
- Web 服务默认只绑回环；非回环依赖配对鉴权。
- 格式与静态检查（2026-11-07 加门禁）：Rust 用 `rustfmt` 默认规则（无 `rustfmt.toml`），`cargo clippy --workspace --all-targets -- -D warnings` 零警告（结构提示放行项见根 `Cargo.toml`，参数上限 10 见 `clippy.toml`，局部例外用带 `reason` 的 `#[expect(...)]`）。前端 `npm run lint` 零 error：Hooks 只能在组件顶层调用，“关闭即重置”的弹窗写外层判断 `visible`、内层组件放 Hooks；`react-hooks/exhaustive-deps` 暂为 warning，逐步清理。
- 纯格式化的大提交记入 `.git-blame-ignore-revs`，本机执行一次 `git config blame.ignoreRevsFile .git-blame-ignore-revs`。
- 测试里按源码文本断言时，正则要容忍 rustfmt 可能加的空白（如 `,\s*`），不要依赖紧凑写法。
- 测试等异步结果（事件写入、后台任务、超时触发）时，带截止时间轮询到条件成立再断言，不要固定 sleep 后直接断言；超时窗口按满载留足。nextest 下各测试并行跑，固定等待在满载时会偶发失败（2026-12-11 修过 4 处）。
- FakeGrbl 端到端调度器只探测本轮启动的宿主报告的回环端口。宿主提前退出、启动超时或进程收到中断时，按失败收尾，等待所启动的子进程退出后再清理临时目录。

## 平台差异

开发机可能是 macOS 或 Windows，交付面向 Windows / macOS / Android。本机全绿只说明本机平台的分支编得过、跑得通；总则见 [`AGENTS.md`](../../AGENTS.md)「跨平台」。

- **本机编译不到的分支**：`verify.mjs` 结尾的「跨平台提示」会列出改动里本机不编译的平台分支。多数含 Windows 专属代码的 crate 依赖 ring、aws-lc、SQLite 等 C 库，macOS 上交叉编译不了 Windows 目标，只能以 CI 的 Windows 任务（clippy 零警告、测试、E2E）为准，曾 5 次在 Windows 上才报 clippy 警告。纯 Rust 的 `moss-process`、`laser-core` 可以先在 macOS 上查：`cargo clippy -p <crate> --target x86_64-pc-windows-msvc --all-targets -- -D warnings`（需 `rustup target add x86_64-pc-windows-msvc`）。Android 只在 CI 构建。
- **路径**：Windows 上 `std::fs::canonicalize` 返回带 `\\?\` 前缀的路径，要显示给用户或交给资源管理器时先过 `laser_runtime::paths::without_verbatim_prefix`。脚本比较相对路径前把 `\` 换成 `/`；测试不硬编码分隔符。macOS 和 Windows 的文件系统默认不区分大小写，CI 的 Linux 区分：import 路径要与文件名大小写一致。
- **换行**：`.gitattributes` 统一检出为 LF，按源码文本断言的测试依赖它；不要改本机 `core.autocrlf` 绕过。
- **子进程**：Windows 上子进程树交给 `moss-process`（Job Object）托管，宿主退出时一并结束。Node 脚本在 Windows 上启动 `npm` 这类 `.cmd` 要经 `cmd.exe /d /c`（见 `verify.mjs` 的 `buildSpawnSpec`），直接 spawn 会报 `EINVAL`。
- **成对脚本**：`quick-update-desktop`、`clean-build-cache` 同时有 `.sh` 与 `.ps1`，改一边就同批改另一边；暂不同步时在报告和 CHANGELOG 里写明，`verify.mjs` 也会提示。`.ps1` 保持纯 ASCII（兼容 PowerShell 5.1）。
- **Tauri 权限 schema**：`apps/desktop/src-tauri/gen/schemas/` 下的 `macOS-schema.json` / `windows-schema.json` 只在对应平台构建时重新生成，只给编辑器校验用，运行时权限读 `acl-manifests.json`。在一个平台上改了命令或 capability，另一平台的 schema 等它在那边构建后补提交。
- **串口名**：Windows 是 `COM3` 这种形式，macOS 是 `/dev/cu.*`，解析、比较与显示都要两种都能处理；文档里写 `<serial-port>`。
- 其余单平台约定写在上文：Windows 建窗口的 Tauri 命令必须 async、Windows 主窗口独显参数（渲染预算），以及 macOS 测试不碰登录钥匙串（PR 清单）。

## 文档

- 目录：用户操作 `docs/user/`，开发与契约 `docs/developer/`，硬件固件 `docs/laser/`，集成方案与进度 `docs/integration/`。
- 小智提示词只改 `docs/integration/xiaozhi-prompts/latest.md`，历史版本查 Git。
- 功能可见变化同步 [功能字典](feature-glossary.md)。
- 不写会随构建变化的数字（测试数、产物大小）；这类信息放 CHANGELOG 验证段或 [构建回执](build-receipts.md)。

## PR 检查清单

- [ ] 改动符合目录职责，没有跨层直连设备或数据库。
- [ ] 工具增删已同步 `ToolCatalog`、分发分支、`tool_risk`、`mcp_tools.json` 与 `jev.rs` 粗筛归组（不按单工具平铺 `noul`）。
- [ ] 外部效果使用 mock / `FakeGrbl`，未连接真实设备。
- [ ] 会经过 `laser-runtime` 家居令牌封存的测试只在 `[dev-dependencies]` 开启 `test-memory-secret-store`（macOS 上改用进程内主密钥，不碰登录钥匙串）。
- [ ] `verify.mjs`「跨平台提示」列出的分支已在 CI 对应平台通过，或报告里写明待验证；成对脚本已同步或写明未同步。
- [ ] 收尾级 `node scripts/verify.mjs --finish`（分层、规范、格式化、clippy、eslint、受影响测试，按改动自动追加浏览器测试 / E2E 与桌面快更）已通过，跳过项写明原因；CHANGELOG 与相关 `docs/` 已更新。

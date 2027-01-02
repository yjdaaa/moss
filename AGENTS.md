# Project Instructions

仓库级唯一规则源，供 Antigravity (agy)、Codex、Claude Code、Cursor 等工具共用，其他文档只引用本文件。这里只写从代码里看不出来的约定；能由脚本保证的规则交给脚本（`scripts/verify.mjs`、`scripts/check-*.mjs`、`.githooks/`、CI），不在这里重复。

- 增删改 MCP 工具、Tauri 命令、数据库迁移或前端弹窗前，先读 [`standards.md`](docs/developer/standards.md)。
- 改任何模块目录前，先读该目录的 `AGENTS.md`，并按指引读完涉及的 `docs/developer/safety/*.md`（跨模块改动要把涉及的几份都读完）；总入口见 [`safety.md`](docs/developer/safety.md)。直接驱动激光机、发送门禁 / 审批 / CORS、外发凭据或涉及本地特权与隐私的代码，出错会伤人、损坏设备或越权。
- AI 自主测试模型、语音链路、激光或界面前，先读 [`moss-test`](.agents/skills/moss-test/SKILL.md) 并通过 `node scripts/ai-test.mjs` 执行（单测 / lint / 构建仍走 `scripts/verify.mjs`）。

## 项目

MOSS 是小智 AI 生态中枢与激光数控雕刻上位机（Rust），面向 FluidNC/GRBL 与 ESP32 下位机。激光主链路在 `crates/laser-*`，内置语音在 `crates/moss-voice*` 等，宿主是 `apps/desktop`（Tauri 2）与 `apps/moss-host`，前端在 `frontend/`（React + Vite）。`apps/moss-voice-local` 是 GPL 独立工作区，根工作区命令不覆盖它。文档入口 [`docs/README.md`](docs/README.md)，设计修订与历史归档见 [`docs/integration/revisions/`](docs/integration/revisions/)，结构以代码为准。

## 工作方式

- 先读待改文件、直接依赖、相关测试和对应文档，不扫描无关目录；复用现有接口、注册方式、命名和错误处理，不为整齐新增抽象。
- 找接口、Tauri 命令、MCP 工具或模块先跑 `node scripts/find-code.mjs <关键词…>`（或 `--list [http|tauri|mcp|modules]`），按输出的 `文件:行号` 按需读文件。
- 先看开源再提方案（2026-12-22 用户确认）：新功能、交互改版、协议适配、工具 / 能力选型或架构方案，给用户建议前先核读成熟、可商用开源项目的真实源码或官方文档，看它怎么拆职责、避哪些坑，再对照 MOSS 现状；二手博客和记忆只当线索。小修、改文案、单点 Bug 直接做。
  - 建议里写明：参考了哪个项目（附源码或文档位置）、采用哪部分、哪部分因 MOSS 红线刻意不照搬。激光安全门禁、隐私默认关闭、零自动付费探测、单鉴权头等红线，不因外部项目的做法放宽。
  - 借鉴思路与复用代码分开：引入依赖或复用代码优先 MIT / Apache-2.0 / BSD 等宽松许可；GPL / AGPL / 非商用许可的代码不引入、不照搬进主仓（独立工作区 `apps/moss-voice-local` 可用 GPL）。新增第三方库、代码或数据，同一次改动更新 `THIRD_PARTY_NOTICES.md`。
- 先分清是谁的问题（2026-12-23 用户确认）：第三方云端服务自身的生成慢、排队、限流或音质，实测确认耗时在对方后，报告里提一句即可，不为它改架构、加兜底或反复优化。MOSS 自己的问题必须修，例如协议没接对、多发请求白耗额度、无谓的串行等待、出错后不提示用户。分不清时，用过程记录的分段耗时或直连对方接口对比来判定，不凭感觉归因。
- 不推送、重置或覆盖他人改动。一组改动通过收尾级验证后可以本地提交（2026-11-23 用户授权），只 `git add` 本会话改过的文件；推送仍需用户明确同意。提交信息格式由 `commit-msg` 钩子检查（`<类型>: <中文结论>`）。
- 多会话并行：开工前看 `git status --short`。别的会话有未提交改动时，避开对方正在改的业务文件，范围重叠先问用户；写 `CHANGELOG.md`、`frontend/src/ui/` 分片、`docs/developer/*.md` 等共享文件前当场重读邻近行、只做局部编辑；只对本会话改过的 `.rs` 跑 `rustfmt`（`--fmt-write` 已是这样）。`verify.mjs` 会自动检测并发的构建 / 测试进程并拒绝开跑，等对方结束再试，不要用 `--force` 硬闯。
- 文档与代码里不写真实设备地址、凭据、令牌、串口号或本机绝对路径，用 `<device-ip>`、`<token>`、`<path>` 占位（`check-repo-hygiene.mjs` 会扫）。

## 安全边界

这些需要判断，脚本替代不了，所以写在这里：

- 运动、出光、发送或执行 G-code 文件、急停实测、删除、格式化、重启、固件刷写 / OTA、上传、网络重配置、部署服务、填写真实密钥：每次先获得用户同意，上一次的同意不延续到下一次。
- 生成和预览不向硬件发送数据；前端只调用后端路由。
- 测试里的硬件、网络、GUI、子进程、文件系统副作用用 mock、`FakeGrbl` 或临时目录。
- 急停 `0x18` 走实时通道，不排在 G-code 队列之后；刀路门禁对物理 G-code 文件重新计算 SHA-256。
- 不为全绿放宽断言、伪造预期数据或添加虚假桩代码。mock 结果不能充当实机验收。
- 语音对话可能在用户话没说完时就抢跑（2026-11-13 n86），所以新增由大模型触发、有副作用的执行路径要排在 `TurnGate`（`Turn::wait_release`）之后；只有整句停止这类必须立即执行的快路径例外。
- 外部控制与隐私能力（家居、本机 Agent 执行、声纹、固件与唤醒词推送、联网插件）默认关闭，由用户在经来源校验的桌面主窗口开启；家居动作默认逐次桌面批准，仅主窗口明确设为直接执行的设备可按策略放行，门锁、报警器、窗帘及含需批准设备的整批请求固定逐次批准；本机 Agent 仅严格模式可用，默认逐次桌面批准，仅桌面主窗口能切换权限模式，完全访问须二次确认；声纹只作候选身份提示，不授权任何动作；固件与唤醒词按台确认推送。各模块门禁与唯一的自动推送例外见 [`safety.md`](docs/developer/safety.md) §4。

## 开发约束

- 行程、轴数、回零 / 软限位、急停引脚、`speed_map`、运动参数等机器能力，以 `laser-device` 从 FluidNC / GRBL 读回的字段为准（握手 `probe.rs`、解析 `protocol.rs`、发送前实时读 `connection.rs`），读不到按“未知”处理，不猜。界面行程按“手填 → 固件 → 默认 100 mm”取值，发送前仍按当场读到的固件行程复核（2026-11-26 用户确认，融合技术书 r65 / r68）。
- crate 依赖遵守分层，激光域与语音域互不依赖（[`architecture.md`](docs/developer/architecture.md) §2）。脚本与文档按用途命名，任务代号只写正文。
- 新增模块（crate、app）时，在同一次改动里一并完成：登记 `scripts/check-crate-layers.mjs`、补齐该模块的 `AGENTS.md`（≤ 20 行）和 `CLAUDE.md`、同步 [`architecture.md`](docs/developer/architecture.md) 的模块表；模块改名、搬家、删除时同样处理（2026-12-27 用户确认）。
- 代码大小（`scripts/check-file-size.mjs`，2026-12-27 用户确认）：新文件争取 500 行内，超过 800 行（测试 2000 行）就按职责另开文件；基线里的老超限文件只许变小，不许为了通过检查抬高基线。
- 文档大小（`scripts/check-file-size.mjs`，2026-12-27 用户确认）：新规则写进对应的业务分片，不写回总入口；`docs/developer/` 单文件超过 60 KB 就再拆新分片并在总入口加链接，老超限文档只许变小。
- 换新必删旧（2026-12-27 用户确认）：新实现、新页面或新方案取代旧的，同一次改动里删掉旧代码、旧测试和旧文档，历史看 git；一时不能删的，写明原因和什么时候删。
- 改契约、默认值、工具注册、提示词或用户可见行为时，同一次改动里同步实现、测试和 `docs/`。
- 用户在对话中确认的设计决定，写入对应技术书的修订记录（[`docs/integration/revisions/`](docs/integration/revisions/)）并注明日期，后续以此为准。

## 跨平台

开发机可能是 macOS 或 Windows，交付面向 Windows / macOS / Android。本机通过不代表其他平台通过（2026-12-12 用户确认）：

- 平台差异显式分支，不支持的平台返回明确原因；改了一个平台的分支，检查其他平台要不要同改。
- `verify.mjs` 结尾的「跨平台提示」列出改动里本机不编译的平台分支：改到了这些分支，以 CI 对应平台任务为准，结果状态写 `partial` 并注明。
- 成对脚本（`.sh` / `.ps1`）同批同步；暂不同步时在报告和 CHANGELOG 里写明。
- 路径、换行、大小写、子进程、Tauri 平台 schema 等具体坑见 [`standards.md`](docs/developer/standards.md)「平台差异」。

## 验证

统一入口 `node scripts/verify.mjs`，按 git 改动自动决定跑什么。分三级，重的检查只在收尾跑一次（2026-11-23 用户确认）：

| 级别 | 时机 | 命令 |
| --- | --- | --- |
| 迭代 | 任务中途每改完一处 | `node scripts/verify.mjs --affected --fmt-write`：静态门禁、格式化改动 `.rs`、改动 crate 的 clippy 与单测、前端 lint 与单测。要更快用 `--quick --fmt-write`（不跑测试） |
| 收尾 | 一组改动全部完成、报告完成前，跑一次 | `node scripts/verify.mjs --finish`：全工作区 clippy / test、前端 lint / test / build，按改动路径自动追加浏览器测试与 E2E，通过后自动快更本机桌面程序 |
| 交付 | 阶段收尾、发版 | `node scripts/verify.mjs --full --e2e`，另行构建当前平台（macOS 或 Windows）的安装包；其余平台的安装包以 CI（`ci.yml` / `release.yml` / `release-macos.yml`）结果为准。命令与产物见 [`packaging-install.md`](docs/developer/packaging-install.md) §0 |

- 收尾追加项与快更参数见 `scripts/verify.mjs` 的 `planFinish`；可加 `--browser` / `--e2e`。验证日志在 `target/verify-logs/`，并发排查用 `--serial`；装有 `cargo-nextest` 时默认用它，设 `MOSS_VERIFY_NEXTEST=0` 退回 `cargo test`（2026-12-11 用户确认提速）。
- 收尾某项失败、修好后，只重跑失败项（直接跑对应命令）和 `--affected`；修复本身改到了新的触发路径时再跑 `--finish`。
- 只想验证不想更新本机程序时加 `--no-update`。`--debug` 构建只用于临时调试，不算验证证据。
- 新建 linked worktree 先运行 `node scripts/worktree-setup.mjs` 同卷 CoW 预热构建缓存与 `frontend/dist`；linked worktree 下 `--finish` 默认加 `--build-only`（`-BuildOnly`）避免覆盖本机正式版安装，确需覆盖时显式传 `--update`。每个工作树独占 `target/.verify.lock` 并按工作树过滤并发构建进程；收尾验收用 `node scripts/verify.mjs --check-receipt` 核验 `target/verify-logs/last-verify.json` 的等级与实时工作区 SHA-256 指纹。
- 日常开发不追 CI 全绿（2027-01-02 用户确认）：推送前以本机收尾验证为准，推送后直接做下一件事，不守着等结果，也不为了变绿反复“修一条、推一次”。CI 红了，发版前或用户要求时再集中处理：先一次列全失败项，能在本机复现的修好并验证后，合成一次推送。
  - 不因此放宽：发版仍要求同一提交的全量 CI 通过（[`packaging-install.md`](docs/developer/packaging-install.md) §7）；不删测试、不放宽断言、不扩大自动重跑范围来换绿；已经看到急停、出光、权限相关的失败，要立即告诉用户。
  - 报告里写明 CI 是“没看”“在跑”还是“没通过”，不写成已通过。

## 结果状态

| 状态 | 含义 |
| --- | --- |
| `PASS` | 要求的测试与构建在本次改动后实际通过，且不依赖未做的实机验证 |
| `partial` | 部分检查通过；有构建失败、环境阻塞或未执行项，或改到的其他平台分支尚待 CI（写明原因） |
| `unverified` | 软件检查通过，但未连接硬件、未实机出光、未用真实账号或设备 |

不用旧产物充当本次结果。构建成功不等于实机通过；安装、发布、设备操作另需授权。

## 变更记录

代码修复或功能变更在 `CHANGELOG.md` 的 `[Unreleased]` 顶部加一条（文档-only、测试-only 不需要）。标题直接写结论，正文四项、各一两句；格式与长度由 `check-repo-hygiene.mjs` 检查：

- **现象**：触发条件与影响。
- **根因与修复**：原因、关键改动；行为变更另写默认值、契约、安全门禁、跨端影响，破坏性变更显式标注。
- **验证**：检查项与测试数量、关键测试名、未验证项（可直接用 `verify.mjs` 结尾打印的摘要）。
- **关联**：主要文件与符号。

已发布版本的记录归档在 [`docs/changelog/`](docs/changelog/)。交付构建的时间、大小、SHA-256 写入 [`build-receipts.md`](docs/developer/build-receipts.md)。

## 完成标准

- 代码修复或功能变更：CHANGELOG 已更新、文档已同步、`--finish` 已通过（含自动快更），才能报告完成；阶段收尾还要求交付级验证通过。
- 报告实际运行的检查、跳过项及原因、未验证风险。

## 构建缓存

快更脚本结尾自动执行 `cargo sweep --time 3`。磁盘紧张时运行 `bash scripts/clean-build-cache.sh`（Windows `scripts/clean-build-cache.ps1`，可先加 `--dry-run` / `-WhatIf` 预览），它还会清理 `incremental`、`target/tmp` 与本仓库 crate 的旧哈希产物。`Cargo.toml` 的 `[profile.dev] debug = "line-tables-only"` 是为了控制调试符号体积，不要改回。

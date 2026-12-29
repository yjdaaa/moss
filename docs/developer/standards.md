# 开发规范

实现层约定。安全边界、验证、结果状态和 CHANGELOG 规则见 [`AGENTS.md`](../../AGENTS.md)。

## 项目结构

模块职责与依赖方向见 [架构总览 §2](architecture.md#2-crate-分层)，现场列出模块用 `node scripts/find-code.mjs --list modules`。只有多个 crate 确实复用时才下沉到 `laser-core` 或 `laser-contracts`。

| 目录 | 职责 |
| --- | --- |
| `tests/golden/` | 黄金样本；`mcp_tools.json` 被 `laser-mcp` 编译期嵌入 |
| `tests/fixtures/` | 字体（编译期嵌入）与示例图片 |
| `scripts/` | 验证、归档、启动、构建、快更、清缓存、E2E 与发版入口 |
| `scripts/voice-helper/`、`speaker/`、`voice-bench/` | 辅助程序打包与许可审计、声纹标定、语音链路实测 |
| `scripts/voice-bridge/` | IndexTTS 与 GPT-SoVITS 桥；默认回环，前者未指定参考录音或声音目录时只挂载脚本同级 `voices/`，禁回落到工作目录；受管 GPT-SoVITS 仅开放一次性令牌保护的回环 `POST /tts` |
| `scripts/laser-bench/`、`ai-test/` | [激光自主测试](../../scripts/laser-bench/README.md)与[统一测试入口](../../.agents/skills/moss-test/SKILL.md) |
| `scripts/find-code/`、`agent-hooks/` | 接口定位与模块规则检查 |
| `scripts/tests/` | 脚本单测，CI 以 `node --test scripts/tests/*.test.mjs` 运行 |
| `.githooks/` | 受管本地 Git 钩子（`pre-commit`、`commit-msg`），通过 `node scripts/verify.mjs --install-hooks` 启用 |

## AI 改模块前的规则检查

Claude Code、Codex 与 Antigravity 的 PreToolUse 通过 `scripts/agent-hooks/module-rules.mjs`（Node + Git）检查写入前是否读过目标模块规则。
漏读时合并拦一次，读完提示中的各份 AGENTS.md 和指定文档再重试。只提到路径不算读过；钩子不修改命令、不批准操作。

- 查看报告用 `node scripts/agent-hooks/report.mjs --days 7`，对照会话记录排查漏读、错误与无记录会话。启用交界单列，旧检出缺脚本、关闭或日志写失败都可能无记录。
- Codex 在受信任项目输入 `/hooks`，进入 `PreToolUse`，核对来源与命令后在 `module-rules.mjs` 条目按 `t`（列表页会信任全部）。改钩子配置后重新信任，只改脚本不用。链接工作树以显示的来源为准。
- 临时关闭本检查和记录，启动客户端前设 `MOSS_AGENT_HOOKS_OFF=1`，取消变量并重启恢复。
- 读操作、模块外、规则文件本身不拦。复杂 shell、变量路径、记录格式变化可能漏判或误判；无会话标识且无记录路径、解析或执行出错时放行，不能代替主动读规则。

## 代码约定

- 增删改激光 MCP 工具：同步 `ToolCatalog`（`LASER_TOOLS` / `DESKTOP_TOOLS`）、`dispatch_tool_call_with`、`laser-contracts` 参数结构与 `risk.rs::tool_risk` 分级、`tests/golden/mcp_tools.json` 及 `crates/moss-voice-server/src/jev.rs::groups_of_builtin_tool` 粗筛归组。
- 需要持久化或真实设备的工具经 `HostBackend` 转发到 `ApiService` 现有路由，与网页共用门禁；不在 `laser-tools` 直连数据库或设备。
- 内置语音工具命名、密钥与 Jev 筛选见 [语音服务规则](../../crates/moss-voice-server/AGENTS.md)。
- 激光连接与运行配置的环境变量集中在 `laser_runtime::LaserSettings` 与 `laser_tools::resolve_connection_spec` 读取。
- 数据库迁移见 [运行时规则](../../crates/laser-runtime/AGENTS.md)；Tauri 命令登记、建窗和热重载见 [桌面规则](../../apps/desktop/src-tauri/AGENTS.md)。
- 弹窗确认、Hooks 和渲染预算见 [前端规则](../../frontend/AGENTS.md)。
- `.ps1` 纯 ASCII（兼容 PowerShell 5.1）、禁整文件 `#![allow(clippy::...)]`、敏感路径与提示词字数上限由 `scripts/check-repo-hygiene.mjs` 检查；`[lints] workspace = true` 与测试特性（含 `test-memory-secret-store`） 仅限 `[dev-dependencies]` 由 `scripts/check-crate-layers.mjs` 检查。
- 工具名、HTTP 路由、错误码、响应字段和用户可见文案都是契约：改动前更新 [Web API 契约](api-contracts.md) 与测试断言。
- Web 服务默认只绑回环；非回环依赖配对鉴权。
- 格式与静态检查（2026-11-07 加门禁）：Rust 用 `rustfmt` 默认规则（无 `rustfmt.toml`），`cargo clippy --workspace --all-targets -- -D warnings` 零警告（结构提示放行项见根 `Cargo.toml`，参数上限 10 见 `clippy.toml`，局部例外用带 `reason` 的 `#[expect(...)]`）。
- 纯格式化的大提交记入 `.git-blame-ignore-revs`，本机执行一次 `git config blame.ignoreRevsFile .git-blame-ignore-revs`。
- 测试里按源码文本断言时，正则要容忍 rustfmt 可能加的空白（如 `,\s*`），不要依赖紧凑写法。
- 测试等异步结果（事件写入、后台任务、超时触发）时，带截止时间轮询到条件成立再断言，不要固定 sleep 后直接断言；超时窗口按满载留足。nextest 下各测试并行跑，固定等待在满载时会偶发失败（2026-12-11 修过 4 处）。
- FakeGrbl 端到端调度器只探测本轮启动的宿主报告的回环端口。宿主提前退出、启动超时或进程收到中断时，按失败收尾，等待所启动的子进程退出后再清理临时目录。

### 桌面测试提速

- 迭代时用 `node scripts/verify.mjs --quick --fmt-write` 做静态检查。与 `--affected`、`--finish`、`--full`、`--browser`、`--e2e` 或 `--update` 同用时忽略 `--quick`，保留脚本单测。快速检查的回执不能用于收尾。
- 单独运行 `node scripts/ai-test.mjs run ui.browser` 时，本地 macOS 默认并发 6，其他平台、CI 和 verify 调用默认 4。显式指定的 `--jobs` 优先于 `MOSS_BROWSER_JOBS`，两者都优先于默认值。
- `node scripts/ai-test.mjs run ui.e2e` 从 Node 的 TAP（`#`）或 spec（`ℹ`）完整摘要行统计通过与失败数。子进程退出码非零或存在失败用例时报失败，未解析到有效通过样本时不能判为通过。
- 语音中心按模型与设备分组，模型来源切换按通用、视觉、混搭分组。各组独立创建浏览器上下文和模拟状态。定向回归在上述浏览器命令后加 `--filter voice-center` 或 `--filter ai-source-switch`，使用公共前缀覆盖全部相关分组。

## 平台差异

跨平台交付与报告要求见 [仓库总则](../../AGENTS.md#跨平台)。

- **本机编译不到的分支**：依赖原生库的 crate 以目标平台 CI 为准。纯 Rust 的 `moss-process`、`laser-core` 可以先在 macOS 上查：`cargo clippy -p <crate> --target x86_64-pc-windows-msvc --all-targets -- -D warnings`（需 `rustup target add x86_64-pc-windows-msvc`）。
- **路径**：Windows 上 `std::fs::canonicalize` 返回带 `\\?\` 前缀的路径，要显示给用户或交给资源管理器时先过 `laser_runtime::paths::without_verbatim_prefix`。脚本比较相对路径前把 `\` 换成 `/`；测试不硬编码分隔符。macOS 和 Windows 的文件系统默认不区分大小写，CI 的 Linux 区分：import 路径要与文件名大小写一致。
- **换行**：`.gitattributes` 统一检出为 LF，按源码文本断言的测试依赖它；不要改本机 `core.autocrlf` 绕过。
- **子进程**：Windows 上子进程树交给 `moss-process`（Job Object）托管，宿主退出时一并结束。Node 脚本在 Windows 上启动 `npm` 这类 `.cmd` 要经 `cmd.exe /d /c`（见 `verify.mjs` 的 `buildSpawnSpec`），直接 spawn 会报 `EINVAL`。
- **Tauri 权限 schema**：`apps/desktop/src-tauri/gen/schemas/` 下的 `macOS-schema.json` / `windows-schema.json` 只在对应平台构建时重新生成，只给编辑器校验用，运行时权限由构建时的命令与 capability 决定。在一个平台上改了命令或 capability，另一平台的 schema 等它在那边构建后补提交。
- **串口名**：Windows 使用 COM 端口名，macOS 是 `/dev/cu.*`，解析、比较与显示都要两种都能处理；文档里写 `<serial-port>`。

## 文档

- 目录：用户操作 `docs/user/`，开发与契约 `docs/developer/`，硬件固件 `docs/laser/`，集成方案与进度 `docs/integration/`。
- 提示词、接口、表结构和功能字典的同步要求见 [安全入口 §6](safety.md#6-文档和提示词同步)。
- 不写会随构建变化的数字（测试数、产物大小）；这类信息放 CHANGELOG 验证段或 [构建回执](build-receipts.md)。

## PR 检查清单

- [ ] 改动符合目录职责，没有跨层直连设备或数据库。
- [ ] 工具增删已按[代码约定](#代码约定)同步。
- [ ] 外部效果使用 mock / `FakeGrbl`，未连接真实设备。
- [ ] 会经过 `laser-runtime` 家居令牌封存的测试只在 `[dev-dependencies]` 开启 `test-memory-secret-store`（macOS 上改用进程内主密钥，不碰登录钥匙串）。
- [ ] 已按[仓库总则](../../AGENTS.md)核对跨平台分支与成对脚本、收尾验证、跳过原因、CHANGELOG 和文档。

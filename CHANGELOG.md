# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 修复 macOS 本机 Agent 已退出却被判超时

- **现象**：macOS 上命令已结束，看守偶尔仍等到任务超时，正常退出和非零退出都可能丢失结果。
- **根因与修复**：系统可能在退出码可读前发出一次性退出通知。看守每次等待事件最多 100 ms，再复查退出状态，保留父端断开唤醒、原任务时限和审批规则。
- **验证**：Windows 的 `cargo test -p moss-agent` 通过 39 项、忽略 2 项。新增 1 项 macOS 空事件队列回归测试，与退出码、信号及进程回收矩阵一同在 GitHub Actions 验证。
- **关联**：`crates/moss-agent/src/unix_process/supervisor.rs` 的 `wait_cli_or_parent_eof`、`wait_for_supervisor_event`。

### CI 按平台共享 Rust 测试归档，桌面构建跨次复用增量数据

- **现象**：Windows 和 macOS 的 5 个测试分片分别编译工作区，命中第三方依赖缓存后仍重复编译项目代码。
- **根因与修复**：每个平台各编译一份 nextest 归档，分片还原桌面程序路径后按原哈希规则运行。主分支桌面测试与 Windows CI Release 按 Cargo 清单复用增量数据，避免每次改源码都写入约 3.6 GB 缓存，正式发布仍独立构建。
- **验证**：修复 macOS 看守测试解压路径并调整缓存键后，GitHub Actions 52697158049 全部 24 项通过，Windows 与 macOS 分片分别运行 3050 和 3096 项。Windows CI Release 编译从 470 秒降至 84 秒，未触发正式发布。
- **关联**：`.github/workflows/ci.yml`、`.github/workflows/rust-tests.yml`、`scripts/tests/release-gates.test.mjs`。

### 为 CI 的 nextest 分片启用 `--no-fail-fast` 并解耦慢首帧抓拍测试的上游抖动

- **现象**：CI 桌面分片沿用 `nextest` 默认 `fail-fast`，单测偶发失败后会取消该分片剩余数百项测试；`snapshot.rs` 两处 `<300ms` 慢首帧测试把上游 `sleep(260ms)` 调度抖动一并计入返回时限，在 macOS 云机报 `425.98ms >= 420ms`。
- **根因与修复**：在 `.github/workflows/ci.yml` 的 `rust-lint` 与 `windows-test` 的 `cargo nextest run` 中追加 `--no-fail-fast`，并在 `release-gates.test.mjs` 补契约断言，确保一轮 CI 完整暴露所有失败项；`snapshot.rs` 两处 `<300ms` 慢首帧用例改为 600ms 预算与 350ms 首帧延迟，并从上游实际发出首帧时刻计时断言 `<200ms` 立即返回，不放宽任何抓拍与安全语义。
- **验证**：`ci.yml` YAML 校验、两项摄像头抓拍用例各 5/5 连续通过、`rustfmt`、`clippy` 及 `node scripts/verify.mjs --affected`（5 项静态门禁、全部脚本单测、`laser-api` 757+3 项单测）通过（`partial`：macOS 云端分支待推送后由 GitHub Actions 复测）。
- **关联**：`.github/workflows/ci.yml`、`scripts/tests/release-gates.test.mjs`、`crates/laser-api/src/tests/camera/snapshot.rs`。

### 修复急停 3ms 补发自旋在 macOS 被让出降权拖慢到 10ms 及彩屏场景卡轮询竞态

- **现象**：macOS CI 上 `latch_followup_spin` 40/40 次耗时 10.02～11.8 ms 超出 10 ms 时限，拖慢多机急停第 2 台 `0x18`；`zero_flash_cards_...` 在高负载下因误收残留审批卡而 5s `WouldBlock` 超时。
- **根因与修复**：`SequentialEstopLatch::latch_and_followup` 在 3 ms 有界自旋内调用 `std::thread::yield_now()`，在 macOS XNU 会触发 `swtch_pri(0)` 10 ms 优先级降权；移除该循环内的 `yield_now()` 改为纯 `std::hint::spin_loop()`，严格守住 3 ms 预算，不改变多机急停语义与安全门禁。`preview.rs` 改为等服务端记录 `sending` HUD 事件并以 `ping`/`pong` 排清残留审批卡后再切 `completed`，并收至 `tts:stop` 校验末帧完工徽章与播报音频。
- **验证**：两项目标单测各 10/10 连续通过、`rustfmt`、`clippy` 及 `node scripts/verify.mjs --affected`（5 项静态门禁、脚本单测、`laser-device` / `laser-tools` / `laser-api` / `moss-voice-server` 全量单测）通过（`partial`：macOS 云端分支待推送后由 GitHub Actions 复测，未连真机硬件）。
- **关联**：`crates/laser-device/src/transport.rs`（`SequentialEstopLatch::latch_and_followup`）、`crates/moss-voice-server/src/tests/chat/preview.rs`。

### 前端单测分片并行，独立测试改动按路径触发相关检查

- **现象**：前端单测与脚本单测串行执行，单改前端单测也启动浏览器，部分 Rust 独立测试改动触发三端打包。
- **根因与修复**：前端单测按 Node 原生分片并行，与静态检查和脚本单测同时运行。CI 分流与 Release 发布说明按需读取历史文件，路径分流只排除已核实的独立测试文件对无关任务的触发，未知路径和手动全量保留全部门禁。
- **验证**：新增 1 项路径回归并扩展工作流契约测试，覆盖混合改动、未知路径、分片与脚本执行范围。全量耗时以 GitHub Actions 记录为准。
- **关联**：`.github/workflows/ci.yml`、`.github/workflows/release.yml`、`scripts/ci-changes.mjs`、`scripts/tests/ci-changes.test.mjs`、`scripts/tests/release-gates.test.mjs`。

### 并行执行三端构建与前端检查，拆分桌面测试并减少标签发布的缓存回写

- **现象**：前端检查阻塞原生构建，桌面工作区测试各自集中在一台机器，发布还会回写后续标签不可见的缓存。
- **根因与修复**：手动全量与推送独立排队，前端构建与检查并行，macOS、Windows 分别用 3、2 个 nextest 分片，另由各平台分片 0 负责 Clippy、文档和 helper。标签发布只恢复 Rust 与 Gradle 缓存，最终安装包上传工件时关闭重复压缩。
- **验证**：新增 1 项工作流契约测试，检查并发分组、前端分工、完整分片和标签缓存策略。跨平台耗时以 GitHub Actions 实跑为准，未触发正式发布。
- **关联**：`.github/workflows/ci.yml`、`.github/workflows/release.yml`、`scripts/tests/release-gates.test.mjs`。

### 修复画板仅含非临时底图误触自动预览、声音克隆诊断竞态与过程记录重命名竞态

- **现象**：推送 `91a431b5` 实跑 CI（`52559702900`）后 `moss-agent` 320 轮压测与 `barge` 在 macOS 全过，但暴露三处独立竞态：小智放非临时底图到空画板 500ms 后误触发自动预览报错覆盖底图提示（`camera.browser.mjs`）；声音克隆后台加载失败唤醒调用方早于写诊断事件（macOS `bg_load`）；过程记录目录重命名前未等异步写线程落盘在 Windows 报 `Access is denied`（`system_routes`）。
- **根因与修复**：`DrawPage.jsx` 改用 `hasEngravableElements` 判空并守门 `useAutoDrawDraft`，仅含摄像头参考底图时不再对空画布误发自动预览，同时保留非临时底图持久化；`camera.browser.mjs` 补充 `fastForward(600)` 回归断言，`test-frontend-browser.mjs` 将 `tablet-draw-slow` 权重对齐实测 `88_000`。`managed_clone/bg_load.rs` 在锁外构造诊断事件后先写入 `diagnostics` 再 `mark_ready`/`mark_failed` 唤醒等待方；`system_routes.rs` 重命名前补调 `trace.flush()`。
- **验证**：`camera.browser.mjs`（含 600ms 回归）、前端 ESLint/单测/构建、`system_routes` 与 `bg_load` 各 5/5 连续复跑、`rustfmt`/`clippy` 及 `node scripts/verify.mjs --affected` 通过（`partial`：macOS/Android 云端分支待推送后由 GitHub Actions 验证）。
- **关联**：`frontend/src/pages/DrawPage.jsx`、`frontend/tests/camera.browser.mjs`、`scripts/test-frontend-browser.mjs`、`crates/moss-voice-host/src/builtin/managed_clone/bg_load.rs`、`crates/laser-api/src/tests/system_routes.rs`。

### 修复 macOS CI 并发抢核失败并移除挤占缓存配额的 sccache

- **现象**：推送 `8394b12e` 实跑 CI（`52550791885`）后 13/14 任务全绿（8 路浏览器分片 4m11s、Windows release+E2E 冷编 15m37s），但 macOS `rust-lint` 在 `DoubleForkSetsid/Timeout#0` 与 `barge` 播报截断处失败；同时 `sccache` 写入上千碎片并报 856 次写错，将 `v1-rust-*`、Playwright、Gradle 与 npm 缓存挤出 10 GB 仓库配额。
- **根因与修复**：`ci.yml` 与 `release.yml` 彻底移除 `sccache-action` 及相关环境变量，仅保留总计约 5.5 GB 的 `Swatinem/rust-cache@v2`（`v1-rust`）与工具链缓存，并在 `release-gates.test.mjs` 加防回归断言。`.config/nextest.toml` 将 `moss-agent` 4 组 320 轮压测改为 `threads-required = "num-test-threads"` 全局独占，避免与实时语音测试抢 3 核；`responsible_tests.rs` 对 `DoubleForkSetsid` 预热一次 `/usr/bin/python3` 避免冷启动超 2 秒；`barge.rs` 提前编码插话音频并改用 `wait_frames(&mut device, 12)` 帧驱动等待替代 350ms 盲等，不放宽任何断言。
- **验证**：`barge` 目标用例 5/5 连续通过、`moss-agent` 单测、`rustfmt`、`clippy`、YAML 语法校验及 `node scripts/verify.mjs --affected` 静态门禁与全量受影响单测通过（`partial`：macOS/Android 云端分支待推送后由 GitHub Actions 验证）。
- **关联**：`.config/nextest.toml`、`crates/moss-agent/src/unix_process/responsible_tests.rs`、`crates/moss-voice-server/src/tests/chat/barge.rs`、`.github/workflows/{ci,release}.yml`、`scripts/tests/release-gates.test.mjs`。

### 修复 macOS 压测并发超时并重构 CI 与 Release 并行及缓存加速

- **现象**：macOS `rust-lint` 在 4 组 320 轮进程回收压测并行争抢时偶发超时；CI 实测 44.5 分钟（Windows 因 `cache-on-failure: true` 锁死残缺缓存及两次分离构建重编 839 个 release crate，浏览器单机 62 项占 27.4 分钟）；发版因缓存键不互通与 macOS 双架构串行构建耗时 38.3 分钟。
- **根因与修复**：`.config/nextest.toml` 为 4 组 `responsible_tests` 压测加 `max-threads = 1` 分组串行隔离；`Cargo.toml` 为 `gif`/`color_quant`/`weezl`/`moss-xiaozhi-display` 开开发期 `opt-level = 2`（两条 480×480 GIF 单测 59.94s → 3.10s）。`test-frontend-browser.mjs` 新增均衡分片 `--shard i/N`，`ci.yml` 改为 8 路浏览器矩阵、接入 `ci-changes.mjs` 路径分流、Windows 拆并行 `windows-test` 与 `windows-release-e2e`（Defender 白名单、`rust-lld.exe`、单次合并构建），去 `cache-on-failure: true` 并接入 `sccache` + 跨工作流共享缓存。`release.yml` 共享 Windows/Android 与 Gradle 缓存，macOS 拆双架构并行编译后 `lipo` 汇合打包；`twin-sheet` 复用共享无 3D 浏览器。不改产品行为与安全门禁。
- **验证**：5 项静态门禁、脚本单测（含 `ci-changes` 5 项、`frontend-browser` 14 项与 `release-gates` 门禁全量）、`rustfmt`、全工作区 `clippy` 与单测（`moss-xiaozhi-display` 两条 GIF 测试 59.94s → 3.10s）、`rust-lld.exe` 链接 `moss-host`/`moss-desktop`/`moss-voice-local`、前端 lint/单测/构建及 62/62 项浏览器测试均已通过（`partial`：macOS/Android 云端分支与发版流水线待推送后由 GitHub Actions 验证）。
- **关联**：`.config/nextest.toml`、`Cargo.toml`、`apps/desktop/src-tauri/Cargo.toml`、`scripts/{ci-changes,test-frontend-browser,build-macos-installer}.*`、`scripts/tests/{ci-changes,frontend-browser,release-gates}.test.mjs`、`frontend/tests/twin-sheet.browser.mjs`、`.github/workflows/{ci,release}.yml`。

### 修复 CI 磁盘占满、macOS 回收冷启动超时与无头浏览器剩余失败

- **现象**：首次推送 `f05c8651` 后 `frontend-build` 与 `android-build` 通过，但 Windows 测试报 `StorageFull`（code 112），macOS `responsible_tests` 超 4 秒，Linux `frontend-browser` 的 `styleOnlyOverlay`、`phone-twin` 失败且整作业在 30 分钟处被截断。
- **根因与修复**：Windows NTFS 下 `File::set_len` 不自动建稀疏文件，导致多个 GB 级模型假权重测试并行写爆磁盘，新增 `laser_runtime::paths::create_sparse_file`（调用 `FSCTL_SET_SPARSE`）并替换 11 处测试桩。`responsible_tests` 的 `double_fork` 用例增加 `parent.done` 标记将冷启动 `/usr/bin/python3` 与实际回收耗时拆分，不放宽即时回收与孤儿进程清理断言。浏览器端将 `styleOnlyOverlay` 移出同进程并发、`dialog-estop-press` 纳入低并发独占、WebGL 测试复用热共享浏览器、`phone-twin` 补充 CI 截图等待上限、`twin-render`/`twin-sheet` 在 CI 下减为 3 轮重进（仍严守上下文复用为 1）并将 `frontend-browser` 时限提至 45 分钟（未改产品行为）。
- **验证**：`node scripts/verify.mjs --finish --no-update --browser --e2e` 全量通过（含 `create_sparse_file` 真实占用校验、13 项浏览器调度单测、62 项浏览器测试及回环 E2E）；macOS 分支待推送后 CI 验证。
- **关联**：`crates/laser-runtime/src/paths.rs`、`crates/moss-agent/src/unix_process/responsible_tests.rs`、`crates/{laser-api,moss-voice,moss-voice-host}/`（11 处测试桩）、`scripts/{test-frontend-browser,tests/frontend-browser.test}.mjs`、`frontend/tests/{dialog-estop-press,phone-twin,twin-render,twin-sheet}.browser.mjs`、`.github/workflows/ci.yml`。

### 修复 GitHub 自动检查多项失败并接入 Rust 测试失败页面标注

- **现象**：CI 多次因 `.git/objects/maintenance.lock` 中断构建并跳过三端任务；Windows / macOS Rust 测试与浏览器测试多项失败或 300 秒超时，且 Rust 失败仅显示退出码。
- **根因与修复**：`countGitLooseObjects` 改用目录项过滤跳过临时锁文件；修复 `origin_support` 续雕测试未等 `lines_sent` 确认即取消、`barge` 插话测试累加漂移与播放过短、`moss-agent` 测试常量在 Windows 触发 `dead_code` Clippy 报错，并为 macOS `rust-lint` 补装 `tauri-cli`。`github-annotations.mjs` 扩展 `--rust` 包装器在失败时按用例输出 `::error` 标注。浏览器调度新增共享 `--disable-3d-apis` 实例、全部 WebGL 与急停计时用例独立进程且 2-vCPU CI 独占运行 WebGL；拆出 `tablet-draw-slow.browser.mjs` 保留 1x/4x/8x/14x 限速，并修正 `dialog-estop*`、`twin-render`、`run-capsule`、`make-photo-compare`、`motion` 与多并发用例等待竞态（不放宽急停 <1.5 秒等任何安全断言，未改产品行为）。
- **验证**：`node scripts/verify.mjs --finish --no-update --browser --e2e`（静态门禁、Rust 工作区与语音辅助单测、前端 lint/单测/构建、62 项浏览器测试与回环 E2E）及 `verify.test` / `github-annotations.test` / `frontend-browser.test` 全绿；`unknownTargetWarnsImmediately` 分段计时实测产品 1x 为 502–504 ms、14x 为 677–700 ms。macOS/Android 云端分支待 CI 验证。
- **关联**：`.github/workflows/ci.yml`、`scripts/{github-annotations,test-frontend-browser}.mjs`、`scripts/tests/verify.test.mjs`、`crates/laser-api/src/tests/origin_support.rs`、`crates/moss-agent/src/engine/review_tests.rs`、`crates/moss-voice-server/src/tests/chat/barge.rs`、`apps/desktop/src-tauri/src/app_update.rs`、`frontend/tests/{_harness,_dialogEstop,tablet-layout,tablet-draw-slow,twin-render,run-capsule,make-photo-compare,motion,phone-layout,voice-camera-access,voice-center-render.smoke}.*`。

### 小智调用 Claude Code 和 Codex 可共用五档权限模式

- **现象**：原来每次都得回电脑批准；直接运行时 macOS 轮询进程表可能漏掉瞬时退出的 `命令 &` 后台进程，自动档降级或终态写库失败也可能留尾巴。
- **根因与修复**：主窗口切换五档（默认逐次批准，完全访问须二次确认，全局限同时运行 1 个任务，探测后与写正文前复核授权并持续校验自动档）。macOS 改用 `moss-desktop --moss-agent-supervisor` 隐藏看守入口（握手前与启动前核对父进程同 `(dev, ino)` 与启动时间以提高滥用门槛，看守忽略 `SIGHUP`、CLI 独立进程组），以 `responsibility_*` 为主并与 `ProcessTreeTracker` 取并集回收全部后代，异常或看守失效时全部返回路径均提示“个别后台命令可能停不掉”（与 MOSS 共用 macOS 隐私授权）；`quick-update-desktop.sh` 排除看守（Windows 用 Job Object 无需同步 `.ps1`）；前端补齐 `result_unknown`。
- **验证**：`moss-agent` 68 项与 `moss-desktop` 47 项（含非苹果与苹果 320 次回收、第三方签名 `node`、主动 `setdisclaim` 并集回收、`SIGSTOP` 期间父进程被杀、CLI `kill(0, SIGTERM)`、`alive` panic 守卫、无关 Python 父进程拒绝及真实 `moss-desktop` 集成测试）、前端/脚本单测、浏览器与回环 E2E 全部通过。未用真实账号，macOS 正式签名及 Windows/Linux 分支待 CI。
- **关联**：`moss-agent::unix_process::{responsible,supervisor,spawn_posix}`、`apps/desktop/src-tauri/src/main.rs`、`scripts/quick-update-desktop.sh`、`AgentCoordinator`、`VoiceAgentCard`、`frontend/src/voiceState/agent.js`。

### AI 测试看照片由一次性许可改为长期开关「允许 AI 测试看照片」

- **现象**：每次看图测试都要在桌面点一次「允许 AI 看下一张照片」，5 分钟未用或拍失败即作废，连续排查与模拟测试频繁中断。
- **根因与修复**：**行为变更**（内置语音技术书 n270 / 融合技术书 r160，取代 n262 / n263 一次性许可）：新增持久设置 `builtin_local.debug_camera_view_enabled`（默认与升级后均为关），仅经来源校验的主窗口 `voice_local_save` 可开关，整套删除 `voice_debug_camera_view_grant`、`CameraViewGrant` 及旧按钮。开关依附于 `debug_text_inject_enabled`（调试关时置灰不可开，手动关调试连带关闭，退出重启保持）；打开前确认一次说明可能发往绑定的云端识图模型；入口关闭返 403 `camera_view_consent_required`（0 抓拍 0 外发），抓拍或识图途中手动关闭立即取消并返 409 `camera_view_revoked`（不列入外发前 0 计费白名单）。仅用已选外置 USB / 局域网与小智摄像头，USB / 局域网照片不落盘、小智照片沿用过程记录设置，云端识图 `--accept-cost` 及小智 15 秒随机票据校验不变。
- **验证**：新增 `ai_test_camera_view_tests` 并更新 `ai_test_senses_tests`、`simulated_inject`、`moss-desktop` ACL、`voiceState`、`voicePrivacyAcl`、`ai-test`、`ai-test-billable` 与语音中心浏览器回归（含手机 375px / 平板 768px & 1024px / 深色主题与 ≥44px 触控核验）。仅用假摄像头与假服务，未连真实摄像头或付费云端（`unverified`）。
- **关联**：`moss-voice::settings::BuiltinLocal`、`moss-voice-host::builtin::{debug_inject,ai_test,ai_test_senses}`、`moss-voice-server::{sim_guard,vision}`、`AiBenchAssistantCard.jsx`、`scripts/ai-test/{runners,stats,registry.json}`。

### 本机 AI 调试开关保持开启直到手动关闭，每次测试单独报告请求次数

- **现象**：跨任务累计次数会中断新测试，调试授权到期还要反复回桌面开启；外发后才返回取消、配置变更或令牌失效等 4xx 时，脚本曾误计为 0 次。
- **根因与修复**：移除自动到期与累计限制，重启恢复原令牌（元数据缺失或损坏保持关闭），仅迁移仍有效的旧授权。保留费用确认和外发前代次核对，手动关闭立即撤销并取消在途测试；三个测试脚本共用外发前拒绝码白名单，其余 4xx、5xx、超时与断连一律按当次上限计入 `upper_bound`。
- **验证**：假服务连续 103 次合成、旧文件与损坏元数据兼容、关开与重启、三脚本外发后 4xx 计费回归及语音中心浏览器 3 项。未连真实设备或云端。
- **关联**：`debug_inject.rs`、`DebugApiGate`、`DebugTestSession`、`scripts/ai-test/{stats,runners}.mjs`、`scripts/voice-bench/{asr-bench,tts-bench}.mjs`、`AiBenchAssistantCard.jsx`。

### 小智家居可以按设备选择每次问我或直接执行

- **现象**：即使只开灯，每次也要在电脑上批准。
- **根因与修复**：旧偏好只存不执行。设备按类型分组，首次直接执行须在主窗口确认，改策略保留有效授权并作废旧审批。默认询问，门锁、报警器、窗帘和混合请求从严。语音放行后共用单次发送与审计，结果不明不重发。
- **验证**：新增 5 项 Rust 回归覆盖轮次、混合请求、单次执行和并发撤销，2 项前端单测和浏览器用例覆盖分组、确认、换地址、触屏与窄屏。未连接真实家居。
- **关联**：`HomeControlCoordinator`、`HomeTurn`、`voice_home_save`、`VoiceHomeCard`。

### Fish 合成支持低延迟，Jev 提前建连，模型测试复用连接

- **现象**：设备空闲后唤醒，首次建连可能耗尽 Jev 的判断时间。连续测试同一服务也会重复建连。
- **根因与修复**：设备上线和唤醒时提前连接 Jev，单槽模型测试复用连接并逐次鉴权。Fish 的 `s3-pro` 默认低延迟，免费模型不传延迟参数，云端对照测试仍须确认费用。
- **验证**：5 项回归覆盖 Fish 档位与绑定校验、WebSocket 和 MQTT 预连、不同密钥下的连接复用。未复测真实云端延迟。
- **关联**：`tts_bench_fish.rs`、`FishTts`、`preconnect_jev`、`probe_llm_slot_structured_cancellable`。

### 回环 E2E 报告兼容 Node 的两种测试摘要

- **现象**：Node 输出 spec 摘要时，41 项回环测试全部通过，AI 测试报告却显示零样本。
- **根因与修复**：原先只识别 TAP 计数。现在按完整行读取 TAP 和 spec 的通过数、失败数，继续拒绝零样本和非零退出码。
- **验证**：新增 1 项跨平台回归，覆盖两种摘要、失败退出、零样本和日志误匹配。回环使用模拟器。
- **关联**：`scripts/ai-test/runners.mjs` 的 `ui_e2e`、`scripts/tests/test-e2e.test.mjs`。

### 文字排版支持制表符，修复 Windows 测试环境与画板回归用例

- **现象**：带制表符的文字可能报字体缺字。Windows 普通账户创建测试软链会失败，画板触控和像素比对也有误报。
- **根因与修复**：选字体和换行前把制表符按一个空格处理。Windows 测试使用目录联接验证链接拒绝逻辑，调用本机 Python 和 Git Bash。手机测试在返回按钮出现后停止平移，材料板拖动停稳后再松手，逐像素比对使用独立的软件画布。
- **验证**：新增制表符排版测试，复核展示名、链接拒绝和 3 项画板浏览器回归。另对滑杆测试增加触点可用性检查，预览测试按文字匹配新旧请求，未连接真实设备。
- **关联**：`laser-core/src/font.rs`、`scripts/tests/{regression-replay,release-gates,xiaozhi-e2e}.test.mjs`、`frontend/tests/{phone-layout,draw-material-board,draw-raster-edges,parts-v7,make-sheet}.browser.mjs`。

### 移除未使用的前端和脚本导出，精简位图样本

- **现象**：布局文档仍列出未使用的接口，测试目录里还有两张基准测试没有读取的位图。
- **根因与修复**：移除 8 个无调用的 JS 导出和两张未引用的 BMP。保留手机与平板布局判断、急停动画清理逻辑及两个基准测试共用的 01 样图。
- **验证**：全仓核对 8 个导出和 3 张样图的引用，前端 978 项单测通过。语音测试补查调试端口和令牌，Unix 专用模型常量只在对应平台编译。
- **关联**：`phoneLayout.js`、`overlayGhost.js`、`_harness.mjs`、`scripts/{agent-hooks,laser-bench,voice-bench}`、`tests/fixtures/images/`、`ai_test_tests.rs`、`enable_after_download_tests.rs`。

### 慢平板首次进画板稳定居中，同意开刻后焦点立即落在发送浮层

- **现象**：电脑或平板繁忙时，触屏端首次打开画板的材料板会永久偏左（偏移约 -246 px）；同意开刻切到发送浮层时，焦点偶尔落回背后页面容器或按钮，期间按回车可能误触背后按钮。
- **根因与修复**：画板恢复接口先于画布首次 `onChange` 返回时提前标为已就绪，材料板先按空画布中心暂对齐并排入首次居中帧，慢速下用旧板子框算完居中就锁死；现改为电脑端立即按当前画布对齐显示、触屏端等首次 `onChange` 与 `/api/draw/state` 场景注入（不等旧预览 `/api/workflow` 查询）及板子对齐落定后再居中并置 `data-ready="true"`，后端超 600 ms 未回时先暂对齐显示且不锁死恢复后的重居中，用户主动平移/缩放、拖板或画图后不再抢视口；同时拦截双指拖动后 350 ms 内 Excalidraw 残留双击标记误开文字编辑。`SendOverlay` 首帧因等待被动 `useEffect` 登记而返回空，旧弹窗卸载先把焦点退回背后页面、新浮层再用 `setTimeout(0)` 异步聚焦；现改为同次提交直接挂载并在布局阶段同步聚焦 `#send-overlay` 容器，同时兼容 `Sheet` 外层遮罩的上层弹窗退回聚焦。开刻、取消与急停逻辑不变。
- **验证**：`tablet-layout` 新增 1/4/8/14 倍 CPU 限速各 5 次居中、`/api/draw/state` 挂起 2 秒内暂显与放行偏心图形后重居中对齐、平移后不拉回与电脑端不自动居中用例，`ai-preview` 新增 8 倍限速挂载首帧焦点与回车防误触用例，修前必败、修后全套浏览器测试与收尾验证全部通过；未在真实平板与雕刻机上验证（`unverified`）。
- **关联**：`frontend/src/features/draw/{useDrawScenePersistence.js,useDrawBoard.js,DrawMaterialBoard.jsx,DrawBoardCanvas.jsx}`、`frontend/src/app/SendOverlay.jsx`、`frontend/src/ui/useModalFocusTrap.js`

### 桌面快速检查跳过脚本单测，语音中心和模型切换可分组并行回归

- **现象**：快速检查仍要等整套脚本单测，两个长浏览器用例拖慢回归，平板首次进入画板偶尔在布局完成前就测量。
- **根因与修复**：单独使用 `--quick` 时只做静态检查，常规验证保留脚本单测。本地 macOS 单跑浏览器默认并发 6，收尾和 CI 保持原默认值。拆分长用例并隔离模拟状态，平板等待布局稳定后核对边界，手机按材料板上的图形位置点选。
- **验证**：迭代验证通过脚本单测 355 项、前端单测 978 项。模型来源切换和语音中心定向浏览器测试各 3 项通过，未连接设备，Windows 待 CI。
- **关联**：`scripts/{verify,test-frontend-browser}.mjs`、`frontend/tests/{voice-center*,ai-source-switch*,tablet-layout,phone-layout}.browser.mjs`

### 平板竖放改用两栏与多列排版，横放控件放大到适合手指点

- **现象**：竖放平板沿用手机单列，设备、设置、材料每行横跨整屏，作品页一行两张，创作预览只有约 186 px 高；横放控件只有 30～36 px 高，画板板子缩在角落。
- **根因与修复**：触屏且宽 ≤ 900 px 一律按手机排版。`phoneLayout.js` 单独判出平板（触屏、短边 ≥ 600 px），样式只认 `is-tablet*` 类名：竖放时设备、设置、材料走两栏，作品一行 3～4 张，创作预览占四成以上、设置两列；横放沿用电脑两栏，可点控件不小于 44 px，首次进画板自动居中。旋转和软键盘不丢内容，手机与电脑排版不变，急停、开刻与审批逻辑不变。
- **验证**：新增 `tablet-layout` 覆盖 8 种平板尺寸，全部浏览器测试与端到端测试通过；未在真实平板上验证（`unverified`）。
- **关联**：`src/shared/lib/phoneLayout.js`、`src/ui/tablet.css`、`src/app/SplitTabView.jsx`、`src/features/{make/MakeSheet.css,draw/draw.css}`

### 画板里的板子跟着画布动、按真实大小显示，没填大小时板上多大就刻多大

- **现象**：画板的木板是固定背景图，移动或缩放画布时图案动、板子不动，看着像刻到板外；没填成品大小时，板上画 50 mm 会刻成约 93 mm。
- **根因与修复**：板子改为跟随画布的底层，默认 100 × 80 mm，可填长宽、拖动、拖角改大小和锁住，图案超出时提醒但不拦开刻；手机上标签自动避开工具条、按钮放大到 44 px，首次打开自动居中。它不进场景、导出、刀路和撤销。**行为变更**：宽高都留空时，成品统一按画板 1 mm = 4 单位换算，旧图案重新预览后尺寸会变，多数变小。填过宽高、导入 SVG/DXF 和不带画板场景的旧请求不变，超行程仍自动缩小或拒绝。
- **验证**：前端单测、`draw-material-board` 等浏览器测试、Rust 全量测试与端到端测试通过；未连接真实设备（`unverified`）。
- **关联**：`src/features/draw/{DrawMaterialBoard.jsx,useDrawBoard.js,drawBoard.js}`、`crates/laser-api/src/{sketch.rs,generation/}`

### 创作窗口放大并能拖线对比照片，文件可直接拖进首页，新增作品与全局搜索

- **现象**：刻照片只能看刻后预览，创作窗口窄、设置要来回滚；文件只能点进去选；作品和设置项多了难找。
- **根因与修复**：电脑端创作窗口接近整屏，照片与 MOSS 实算的刻后预览同位叠放、拖线对比，取不到原图时只显示预览；手机竖放单列，横放左预览右设置。首页接收拖入的照片、SVG、DXF 和 G 码，只打开、不自动开刻，SVG/DXF 不上传；桌面窗口 `dragDropEnabled` 设为 `false`，由网页接收拖放。作品页可搜最近 200 件，Ctrl/⌘ + K 或顶栏按钮打开全局搜索，手机竖放横放都有入口。急停、开刻、停止与审批逻辑不变。
- **验证**：前端单测、`make-photo-compare`、`open-drop-search` 等全部浏览器测试与端到端测试通过；未在 Windows、Android 和真实设备上验证。
- **关联**：`src/features/make/{PhotoCompareOverlay.jsx,useOriginalPhoto.js}`、`src/app/{useShellSheets.js,useHomeFileDrop.js,GlobalSearchModal.jsx}`、`src/features/home/WorksPage.jsx`、`tauri.conf.json`

### 材料参数面板开着时，后台刷新不再冲掉刚调的功率和速度

- **现象**：打开材料参数面板后，机器列表或材料库稍晚读回，刚调的数值和已选的保存位置会悄悄变回原值，容易存错。
- **根因与修复**：灌入参数的副作用依赖对象引用，刷新一次就重来一次。现在同一份配方里用户已经改过或选过保存位置时不再重灌；换材料、厚度、用途或另一台机器仍重来，保存位置仍不预选。
- **验证**：`parts-v7` 新增机器列表晚到的用例，修前 42 ≠ 44，修后连续通过；未连接真实设备。
- **关联**：`src/features/materials/MaterialRecipeSheet.jsx`

### 手机竖拍的照片先按旋转标记摆正再雕刻

- **现象**：手机竖拍的 JPEG 带旋转标记，缩略图是正的，刻出来却是躺着的。
- **根因与修复**：后端解码时没读 EXIF 旋转标记。`decode_upright` 现在先摆正再算尺寸和刀路，没有标记的图片不变。
- **验证**：新增 `phone_portrait_photo_is_rotated_upright_before_engraving`；未实机雕刻。
- **关联**：`crates/laser-api/src/generation/{mod.rs,image_upload.rs}`

### 小智绑定开机 OTA 即使正文为空或过大也会关闭免令牌宽限期

- **现象**：已允许设备上报空正文或超过 8 KiB 时，拿到令牌后仍能在 7 天宽限期内免令牌直连。
- **根因与修复**：跳过快照时漏记了绑定 OTA。现在复核绑定与授权代次后记录上报时间，仅在正文大小合规时替换原文，签发条件与普通快照规则不变。
- **验证**：新增 3 条回环测试，含 `oversized_bound_ota_keeps_info_and_closes_grace`，覆盖空正文、8192 和 8193 字节、撤销重授与冒用。未连接真实设备。
- **关联**：`moss-voice-server/src/ota.rs`、`DbRegistry::bound_ota`、`RuntimeDb::voice_device_bound_ota`。

### 电脑端设备、材料、设置改成左右两栏，首页正在雕刻换成大卡片

- **现象**：电脑端内容固定 720 px 宽，两侧空一半，设备、材料、设置要一层层点进去；正在雕刻只有一条细横幅；列表图标颜色杂乱、说明字偏小；AI 生图六种风格只有文字。
- **根因与修复**：页面沿用手机单列。窗口 ≥ 900 px 时改用 `SplitLayout` 两栏，左栏常驻，地址与返回规则不变，手机保持单列。首页每台任务一张卡片，“停下来”复用任务面板同一函数与确认框，红色提醒始终排在卡片上面。材料详情配样例图，功率、速度换成粗滑杆，只标真实推荐值。雕刻机位置图仅在行程、机器坐标和自动回零都确认时标落点与真实工作原点，未回零或报警时只写坐标。列表图标统一浅灰，说明文字 14 px。AI 生图的三个模型入口收进“换模型”，未配置时首屏写明。急停、停止、移头、发送与审批逻辑不变。
- **验证**：前端 lint、单测、生产构建、全部浏览器测试（含新增 `split-layout`、`home-layout`、`parts-v7`）、Rust 全量测试、端到端与双模拟机急停测试通过；未连接真实设备（`unverified`）。
- **关联**：`src/ui/{SplitLayout.jsx,split.css}`、`src/app/{SplitTabView.jsx,JobProgressDock.jsx}`、`src/features/home/HomeRunSection.jsx`、`src/features/device/{LaserPage.jsx,LaserBedMap.jsx,laserBedPosition.js}`、`src/features/materials/{MaterialDetailPage.jsx,RecipeSlider.jsx}`、`src/features/settings/SettingsSplitNav.jsx`、`src/features/draw/AiGenerateModal.jsx`

### 局域网 MJPEG 地址校验、解析与取流拆为独立库

- **现象**：摄像头底层与 HTTP 业务同在 `laser-api`，取流和解析文件过长，难以单独验证。
- **根因与修复**：第 1 层 `moss-lan-camera` 复用本机摄像头的帧质量算法。`laser-api` 保留密钥、权限、CORS 和浏览器写流，接口与安全规则不变，模拟网络仅供测试。
- **验证**：新库 5 条单测与 `laser-api` 的 19 条摄像头相关测试通过，含 `endpoint_ssrf_and_allowlist_matrix`。两个宿主均未启用测试特性，Windows 和 Android 待 CI，未连接实机。
- **关联**：`crates/moss-lan-camera/src/`、`CameraMjpegHub`、`crates/laser-api/src/camera/mod.rs`。

### 顶栏状态胶囊点开后原地长成“正在雕刻”面板，收起时缩回胶囊

- **现象**：点顶栏“正在雕刻 37%”后，任务面板从屏幕另一处出现，看不出两者是同一件事；手机上多台任务的单台急停按钮挤在一行，地址显示不全。
- **根因与修复**：`Sheet` 新增可选 `originSelector`，只有任务面板传入。`useCapsuleSheet.js` 用弹簧把面板从胶囊位置展开，收起时真面板立刻卸载，只留点不到的影子缩回胶囊，层级低于急停。展开途中按住按钮时面板停住不滑走，按到按钮外则立刻到位且不会误关。手机横屏、胶囊不可见、减少动态效果时直接打开。手机多台急停按钮改为一行一台。急停、停下来与确认步骤不变，急停按钮不加动画。
- **验证**：前端 lint、单测、生产构建、全部浏览器测试（含新增 `run-capsule.browser.mjs`，与其他测试并发连跑 3 轮）通过；未连接真实设备（`unverified`）。
- **关联**：`src/ui/{capsuleMorph.js,useCapsuleSheet.js,Sheet.jsx,overlayGhost.js,spring.js,motion.css}`、`src/app/JobProgressDock.jsx`、`src/features/run/run.css`、`tests/{run-capsule.browser.mjs,motion.browser.mjs,spring.test.mjs}`

### 新增四项界面动效（步进器长按、选中块滑动、弹层弹性开合、进度数字滚动）并修复步进器宽数值拥挤

- **现象**：步进器只支持逐次点击且显示“1900 mm/min”等长数值时文字与两侧分隔线紧贴，长按或切输入态时按钮宽度抖动；分段选择器与电脑顶栏页签选中底色生硬切换；`Sheet` 与 `AppDialog` 关闭直接消失缺少过渡；任务面板进度百分比与剩余时间跳变生硬。
- **根因与修复**：新增二阶弹簧 `src/ui/spring.js`（参考 `fursonek/smooth` 的 `smooth-motion` 参数）与独立样式 `src/ui/motion.css`（不增加 `controls.css` 行数）；`Stepper` 接入 `useStepperHold.js` 长按加速（400 ms 起跳、150→28 ms，含滑移/手机滑屏/到界/禁用/失焦/隐藏/急停全退出，移头不加）并用 `.m-stepper-sizer` 按最长值固定等宽与 14 px 内边距（宽字体两侧 ≥10 px、输入态同宽、手机 360/390 不溢出）；`Segmented` 与电脑顶栏 `.m-ftabs` 共用 `useSlidingIndicator.js` 弹簧滑块（手机底栏不加）；`Sheet` / `AppDialog` 启用 `linear()` 弹性打开与脱敏隔离收起影子 `overlayGhost.js`（真弹层立刻卸载，焦点/Esc/急停/发送时序不变，影子层级 ≤199，减少动态效果/急停/同刻换弹层/含密钥弹层均跳过）；`RunJob` 接入 `RollingNumber.jsx` 伪元素数字滚动（真实文字留底，过期/未知直换）。急停与安全门禁不变。
- **验证**：`check-crate-layers.mjs`、`check-frontend-layers.mjs`、`check-file-size.mjs`、`check-repo-hygiene.mjs`、ESLint（0 error / 0 warning）、938/938 项前端单测（含新增 `spring.test.mjs`、`stepperHold.test.mjs`）、`frontend` 生产构建及 50/50 项全量浏览器测试（`node scripts/test-frontend-browser.mjs --jobs 3`，含新增 `motion.browser.mjs`）全部通过；已逐张核验 11 张步进器/选中块/弹层收起/数字滚动截图；未连接真实设备（`unverified`）。
- **关联**：`src/ui/{spring.js,useStepperHold.js,useSlidingIndicator.js,overlayGhost.js,RollingNumber.jsx,motion.css,index.css,index.js,Sheet.jsx,AppDialog.jsx}`、`src/ui/controls/Inputs.jsx`、`src/app/{ShellChrome.jsx,AuthModal.jsx}`、`src/features/run/RunJob.jsx`、`src/features/draw/AiGenerateModal.jsx`、`src/shared/ai/components/KeyManagerDrawer.jsx`、`frontend/tests/{spring.test.mjs,stepperHold.test.mjs,motion.browser.mjs}`、`docs/developer/frontend-behavior/{routing-and-shell.md,engrave-and-send.md}`。

### 安全动作在发倍率和点动前复核空跑锁存，关光与查状态不受空跑开关限制

- **现象**：中途开启空跑后，按空跑批准的提功率指令仍可写入原来的非空跑任务。建连时关闭空跑也可能让点动按原速执行，空跑关闭时关光和查询反而被拒。
- **根因与修复**：入口开关不能证明任务已锁存空跑。带 `require_dry_run: true` 的倍率复核原任务，顺序动作在登记和握手前复核新包装的通道，失败零写入并返回 400 `dry_run_required_but_disabled`，安全动作和走边框审批同步记下错误码，停止与查询豁免。
- **验证**：`safe_action_dry_run` 修前 7 项失败，修后 9/9 通过，覆盖直调、严格审批、建连时关闭空跑、零写入、预约释放与停止动作。仅用模拟设备，未连实机。
- **关联**：`laser-api` 的 `handle_safe_action_with_override_job`、`prepare_action_io`、`handle_safe_action_route`、`framing_with_authority` 与 `tests/safe_action_dry_run.rs`。

### 统一美化小智、AI 账号与模型、设置、高级工具与摄像头页面并清理 `.m-legacy` 过渡壳

- **现象**：小智模型页套用全宽 `.m-legacy` 过渡壳、快捷方案卡挤高到 209px，「本地模型与磁盘」展开后一次平铺十来块；手机端槽位底栏遮挡列表、MCP 表格挤成竖条且「已连接」误显橙色；密钥总管分散、多处折叠缺箭头、动作行无点击反馈、配网向导与事件页有重复元素、视觉页隐私提示被收进「了解更多」、设置页仍残留 `m-settings-compat` 兼容壳。
- **根因与修复**：移除 `.m-legacy*` 与 `m-settings-compat` 过渡壳，统一 720px 单层卡片与每行 ≤2 标签，快捷方案卡收口至 ≤110px/≤210px，官方链路 `JevSettingsSection` 恢复 `VoiceGroup`；「本地模型与磁盘」首眼只留推荐/方案与已装模型表，可下载/音色语速/判停插件/Jev 环境/Colab/磁盘下载位置统一为默认收起折叠行（异常、缺前提与未保存草稿收起态橙/红字直出，隐藏不卸载，跨处跳转等待分组展开后自动打开目标折叠）；手机端 `SlotAnchorBar` 改自然流，密钥总管收口，MCP 改卡片并修绿态，视觉页照片上传隐私提示移回首眼，补齐折叠箭头与动作行。安全门禁、确认框与请求逻辑不变。
- **验证**：分层、文件大小、仓库规范、ESLint、927/927 项前端单测、生产构建通过；新增 `local-models-trim.browser.mjs` 及 `voice-center`、`ai-source-switch`、`ai-providers`、`enable-after-download`、`usability-layout`、`phone-*` 等 9/9 项浏览器测试全过（原 48/48 全量曾通过，本次收口交总控统一跑全量），并逐张核对电脑/手机浅深色截图；未连实机与真实密钥（`unverified`）。
- **关联**：`VoicePage.jsx`、`VoiceHome.jsx`、`LocalModelsGroup.jsx`、`useLocalModelsManager.js`、`ColabBridgeSection.jsx`、`LocalTtsSettings.jsx`、`useVoiceNavigation.js`、`SchemeCardsSection.jsx`、`LocalModelsTable.jsx`、`KeyManagerDrawer.jsx`、`VoiceVisionCard.jsx`、`VoiceMcpCard.jsx`、`LiveDebugTraces.jsx`、`XiaozhiUsbProvisionCard.jsx`、`SettingsHome.jsx`、`advanced.css`、`aiModels.css`、`builtinModels.css`、`local-models-trim.browser.mjs`。

### 统一公共设计令牌并美化主流程页面与核心弹层

- **现象**：主流程各页内容宽度、标题区与分组间距不统一，深色模式层次偏平，手机端按钮易挤压；任务面板首眼堆叠任务编号、行数、下载与顶部连接入口；急停后顶部提示条遮挡首页停稳横幅且内容重复；首页运行横幅缩略图被角标压字；审批弹层预览图两侧黑边且堆叠 `R3`/摘要与绿色进度条；报警胶囊显示英文 `Alarm`；无名任务以编号为标题、发送弹层标题绕口且四步状态难辨；画板工具栏与 AI 生图通道标签堆叠。
- **根因与修复**：在 `src/ui/` 统一间距与版面变量（`--m-sp-*`、`--m-page-*`、`--m-head-gap`、`--m-group-gap`），增强深色模式顶缘高光与抬高层级并收紧手机端按钮和弹层底栏；全局提示栈改为流式占位不遮内容，首页停稳横幅合并原因与下一步并去重，移除运行横幅缩略图角标；任务面板首眼仅留预览、名称（「未命名任务」兜底）、机器名、进度剩余时间与操作，技术细节与连接收进默认收起的「更多」，多任务共用说明并优先按机器名区分急停；审批与 AI 预览改用点阵底去黑边、细条功率刻度并将 `R3`/来源/`sha256` 收进「详细」；精简发送弹层标题并区分四步状态，补齐报警中文；统一画板工具与 AI 生图通道条、材料与雕刻机排版。安全门禁、急停与交互逻辑不变。
- **验证**：分层、文件大小、仓库规范、ESLint、927/927 项前端单测与生产构建全过；全量浏览器测试 47/48 通过（`make-sheet` 复测通过；仅 `voice-center.browser.mjs:3437` 因基线 `440d20e6` 的 `voice.css` 窄宽致 `SchemeCardsSection` 快捷条 209px 超 110px，属 `ui4-device` 范围）；电脑与手机浅深四套 76×2 张改前后截图逐张核验；未连实机（`unverified`）。
- **关联**：`src/ui/`、`src/app/{AppShell,AlertStack,JobProgressDock,ApprovalCenter,SendOverlay,AiPreviewCenter}.jsx`、`src/features/{home,run,make,draw,materials,device}/`、`docs/developer/frontend-behavior/{engrave-and-send,settings-and-alerts}.md`。

### 立体看看、手机连接、导出设置与公共弹窗换用新版样式，并删除全部旧 `src/styles/` 分片

- **现象**：旧样式分片 `src/styles/01-base.css`…`19-phone.css`（约 1.5 万行）与 `src/styles.css` 仍残留在主样式入口中，立体看看扩展面板、手机连接、导出设置、小智接入确认窗、全局下拉、预览图、工作台终端/反馈面板及机械眼、起点徽章仍混用旧暗色样式并出现浅色黑块与顶栏红晕溢出。
- **根因与修复**：将上述全部组件迁至版本三 `m-` 类与 `--m-*` 令牌样式（新增 `TwinSheet.css` 扩展面板与深浅双色影棚 HUD、`settings-sections.css`、`PreviewImage.css`、`workbench.css`、`moss-eye.css`、`origin-badge.css` 并重写 `ui/pages/tools.css`），立体看看分组卡片单层化并保持急停、越界提示与安全开关常显不可收起；将文档重置、滚动条、焦点圈、滚动安全留白、画板常驻弹窗隐藏与 Excalidraw 全屏急停避让（`--estop-safe-top`）及零散保留类迁入 `src/ui/global.css`，删除全部 19 个 `src/styles/` 分片与 `src/styles.css`（`main-*.css` 打包体积降至约 151 kB / gzip 27 kB），最后单独删除 `base.css`/`shell.css` 中的 `.m-legacy*` 过渡定义，并同步测试、脚本与文档。所有急停直发、安全门禁与交互逻辑均未改动。
- **验证**：`check-frontend-layers.mjs`、`check-file-size.mjs`、`check-repo-hygiene.mjs`、ESLint、927/927 项前端单测、51/51 项脚本单测、`frontend` 生产构建全部通过；全量浏览器测试 47/48 通过（唯一失败为起点已知 `voice-center.browser.mjs:3437` 快捷方案条高度，归属另一会话未动）；电脑 1440×900 与手机 390×844 浅深四套共 64 张删前/删后截图逐张核对无视觉退化；未连真实设备与端到端实测（`unverified`）。
- **关联**：`src/features/twin/{DeviceTwin,TwinStage3D,TwinSources,TwinMonitor,TwinLimits,TwinPlaybackDetails,TwinSheet.css}`、`src/features/settings/{PhoneLinkSection,ExportSettingsSection,settings-sections.css}`、`src/app/{VoiceDeviceAllowModal,ObsidianSelectHost,DialogEstop}.jsx`、`src/features/draw/PreviewImage.{jsx,css}`、`src/shared/workbench/{ConsoleDrawer,FeedbackPanel,workbench.css}`、`src/ui/{global,moss-eye,origin-badge,index,base,shell}.css`、`src/ui/pages/tools.css`、`src/styles/**`（已删）。

### AI 账号、模型配置、本地模型与声音克隆里层页面全面换用版本三界面并拆分超长文件

- **现象**：AI 账号与小智模型页外层已换新，但点进模型配置器、密钥总管抽屉、5 步对话流程、一键方案、本地模型、声音克隆、Colab 联动与本机音色试听弹层时仍为旧暗色控件与密集平铺布局，且 4 个前端核心文件超过 800 行基线。
- **根因与修复**：全部切换为版本三 `ui/` 控件、`ui/Sheet` 弹层与 `m-` / `--m-*` 令牌样式（新增 `shared/ai/components/aiModels.css` 与 `features/voice/builtin/builtinModels.css`，兼容浅色、深色与 390px 手机端卡片化表格，零旧样式类名），原样保留所有密钥明文清除、来源绑定、付费确认、急停可达与离开防丢门禁；将 `InlineSlotConfigurator`（3909 行）、`KeyManagerDrawer`（1364 行）、`LocalModelsGroup`（982 行）、`BuiltinModelGroups`（911 行）及 `SchemeCardsSection`、`ManagedCloneGroup`、`ColabBridgeSection`、`LocalTtsVoicesModal` 按职责拆分为 ≤620 行模块，并从 `scripts/file-size-baseline.json` 移除上述 4 条旧基线。
- **验证**：`check-frontend-layers.mjs`、`check-file-size.mjs`、`check-repo-hygiene.mjs`、ESLint、927/927 项前端单测、生产构建与 48/48 项全量浏览器测试（含修复 `_dialogEstop.mjs` 抽屉选择器后重跑 `dialog-estop-desktop` 36/36 场景）全部通过，并完成 32 张电脑/手机×浅色/深色模拟界面截图逐张核验；未连实机与真实密钥（`unverified`）。
- **关联**：`shared/ai/components/{InlineSlotConfigurator,KeyManagerDrawer,SlotModelPicker,SlotAnchorBar,VendorConnectFlow,KeyManagerProviderCard,aiModels.css}`、`features/voice/builtin/{BuiltinModelGroups,BuiltinFlowOverview,BuiltinModelGroup,BuiltinJevGroup,SchemeCardsSection,LocalModelsGroup,LocalModelsTable,LocalTtsSettings,DashscopeCloneCard,ManagedCloneGroup,ColabBridgeSection,builtinModels.css}`、`features/voice/LocalTtsVoicesModal.jsx`、`scripts/file-size-baseline.json`、`docs/developer/frontend-behavior/voice.md`。

### 小智里层页面、USB 配网、对话记录及画板 AI / 两点对位换用新版界面

- **现象**：小智外层页面换新后，点进硬件、USB 配网、对话记录、隐私、家居、扩展插件与画板 AI 生图、两点对位仍是旧样式控件，一屏堆砌过多技术字段，手机端与浅深色观感不统一。
- **根因与修复**：全量切换 31 个目标组件至 `ui/` 统一控件与 `m-*` 令牌样式并清零旧样式类名；将 1541 行 `XiaozhiUsbProvisionCard` 拆为 4 步一屏向导（插线读板→选 Wi-Fi→填密码写入→配好报到），将 `LiveDebugTraces` 拆分为对话气泡优先、技术细节折叠展开，并拆分 `BuiltinDevicesPanel`、`BenchRecordingsSection`、`VoiceHomeCard`、`VoiceVisionCard`（移出 4 条超长文件基线），同步移除 `voice.css` 旧 `--ob-*` 映射；原有安全门禁、默认关闭策略、逐台确认、离开拦截与后端协议一律不变。
- **验证**：前端分层、文件大小、仓库规范、ESLint、927 项单测、生产构建与 48/48 项全量浏览器测试全部通过；电脑（1440×900）与手机（390×844）浅深色 4 套实拍截图逐张核对无横向溢出。未连接真实小智或激光机实测（`unverified`）。
- **关联**：`XiaozhiUsbProvisionCard.jsx`、`LiveDebugTraces.jsx`、`BuiltinDevicesPanel.jsx`、`BenchRecordingsSection.jsx`、`VoiceHomeCard.jsx`、`VoiceVisionCard.jsx`、`VoiceMcpCard.jsx`、`VoiceAgentCard.jsx`、`VoicePluginsCard.jsx`、`AiGenerateModal.jsx`、`RegistrationPanel.jsx`、`VoiceLayout.jsx`、`FoldHeader.jsx`。

### 摄像头、立体看看、高级二级页与全局弹层全部换用新界面

- **现象**：设备和高级工具二级页仍混用旧卡片、嵌套折叠栏、黄色胶囊和虚线框，完整过程记录飘在卡片外，摄像头画面和设置紧贴且无画面时堆满不可用按钮，立体画面首次打开时可能只看到局部。
- **根因与修复**：摄像头拆为点阵底预览块与设置分组，无画面时仅展示居中主按钮并隐藏不可用操作；高级首页把完整过程记录收进「服务与过程记录」分组；机器体检、综合测试卡、拍照读卡、AI 测试与验收、AI 任务记录全部平铺改用 `ui/` 控件与 `m-` 类名（实机验收清单改为单行入口点开浮层，拍照读卡空态改为可点行直达综合测试卡）；立体弹层首帧对准整机并保留空历史演示刀路；全局弹层与选择菜单统一跟随主题。空跑确认、摄像头权限与停流、只读记录和急停逻辑均保持不变。
- **验证**：分层、文件大小、仓库规范、前端 lint、前端单测 942 项、前端构建与全量浏览器测试 46/46 通过；电脑 1440×900 与手机 390×844 浅深四套截图逐张核验无溢出；未连实机或真实摄像头（`unverified`）。
- **关联**：`CameraPage.jsx`、`CameraViewport.jsx`、`CameraActions.jsx`、`TwinSheet.jsx`、`SettingsHome.jsx`、`ProcessTraceSection.jsx`、`AiCenterPage.jsx`、`MachineCheckupCard.jsx`、`TestCardCard.jsx`、`CardReadCard.jsx`、`AiTaskRecordsCard.jsx`、`HardwareAcceptanceCard.jsx`、`AiBenchAssistantCard.jsx`、`LaserBenchSection.jsx`。

### 清理旧材料实验室与工作台组件，补齐创作弹层预设与路线细节门禁

- **现象**：旧材料实验室与旧工作台组件已无入口但仍残留在源码和文档中，雕刻机页与任务面板重复渲染实时微调；创作弹层改为自定义填充/照片细项时无提示，转图片路线下“纯文字整件切穿”未禁用。
- **根因与修复**：删除 15 个已停用组件并清理未用导出与雕刻机页重复微调，修复 `MakeSheet` 软键盘 `scrollIntoView` 参数；为创作弹层「精细程度」补齐自定义副标题，为「更多设置」折叠细项加上 `keepMounted` 并在转图片路线禁用纯文字切穿；同步新界面单测、拆分 `materialHelpers.test.mjs`、更新文件大小基线与行为文档。
- **验证**：分层、文件大小、仓库规范、lint、927 项前端单测、生产构建与 48/48 项全量浏览器测试全部通过；未连接实机（`unverified`）。
- **关联**：`MakeSheet.jsx`、`MakeMoreSheet.jsx`、`LaserPage.jsx`、`LaserRecords.jsx`、`statusNormalize.js`、`useLabMatrixState.js`、`materialHelpers.test.mjs`。

### 雕刻机、移头和连接改用新版界面，旧工作台书签转到首页或对应作品

- **现象**：进入雕刻机设置会打开整套旧工作台，连接、移头、预览和参数混在一起，手机上难找常用操作。
- **根因与修复**：拆下旧工作台，作品归首页和材料页，设备操作与记录归雕刻机页，连接统一用弹层。点击标明方向与距离的按钮即确认单步，设起点、回起点、回零和解锁另行确认，沿用原执行器、复核与审批。
- **验证**：前端单测 927 项、浏览器 47 项、分层、文件大小、lint 和生产构建通过。`laser-device`、`dialog-estop-press` 用模拟接口覆盖单步、取消、严格审批和握手期间急停，未连接实机（`unverified`）。
- **关联**：`LaserPage.jsx`、`JogSheet.jsx`、`LaserRecords.jsx`、`DeviceConnectionModal.jsx`、`AppShell.jsx`、`routes.js`，融合技术书 r152。

### 雕刻进度收进顶栏和首页，小智开刻请求改用同一套弹层

- **现象**：雕刻进度悬在页面上，双机任务、发送进度和小智审批分散，难以核对停的是哪台。
- **根因与修复**：任务面板按设备分列，收起后可从顶栏和首页打开。审批、AI 预览、发送和提示统一展示，断联保留停止入口，急停选机、开刻确认和续刻条件不变。
- **验证**：前端单测 943 项、lint 和构建通过。浏览器首轮 45/47，适配新面板后单跑 `dialog-estop-press` 和 `wired-flow` 均通过，`run-panel` 覆盖双机、断联与换卡，未连实机。
- **关联**：`app/JobProgressDock.jsx`、`features/run/RunJob.jsx`、`app/ApprovalCenter.jsx`、`app/SendOverlay.jsx`、融合技术书 r151。

### 画板导入图案转成图片后按导入比例保留尺寸

- **现象**：宽高留空时，100 × 50 mm 图案转图片后可能放大到 177.7 × 97.7 mm，轮廓描边和图片层也会偏大。多图层确认清单还会显示空值。
- **根因与修复**：原来按导出像素换算并计入白边。新请求用 `image_frame` 标明主图范围，按导入比例排版，超出幅面才等比缩小，图片层单独加工时成品宽度不含过扫描；导入图案外面还画了线时只留够线条粗细，不切线，图片层原有的切线问题一并修好。手填尺寸、纯手绘与旧请求不变，确认清单改读画板共用的图层摘要并略过缺失项。
- **验证**：新增 3 项后端、1 项前端回归与浏览器 `draw-raster-edges`，覆盖原尺寸、缩放、位图回退、图片层、外缘线条和旧刀路逐字节对比。laser-api、laser-core 共 1036 项、前端单测 957 项通过，未连接实机（`unverified`）。
- **关联**：`generation/draw.rs`、`draw_layers.rs`、`sketch.rs`、`drawLayers.js::needsDrawImageFrame`、`useDrawBoardIO.js::exportFramedImage`、`makeConfirmPrompt.js`。

### 设置里的端口、网关地址和配对码没保存就离开，会先问一句

- **现象**：在新设置页改了服务端口、小智网关地址或固定配对码，没保存就返回或切走，输入直接丢失；刚进「高级」就改端口，还会被晚到的系统信息冲掉。
- **根因与修复**：旧设置弹窗的关闭确认在换成分页后没接上，现复用小智页的离开确认，只说哪一项没保存，不显示地址和配对码。端口草稿与已保存值分开记录。「AI 账号」页没有可丢失的草稿，不加提示。
- **验证**：`app-update` 浏览器测试先红后绿，覆盖返回、切页签、浏览器后退、取消保留、保存失败仍提示、确认框上按急停。未连接硬件。
- **关联**：`features/settings/SettingsHome.jsx::SettingsAdvancedExtras`、`features/voice/voiceLeave.js::useVoiceLeaveGuard`。

### 清理已被分层页面替代的前端代码和过期实施资料

- **现象**：搜索设置、语音或画板配置时，仍会找到已经下线的组件、旧表单和历史提示词。
- **根因与修复**：移除无入口的组件、专用样式和架构图脚本，把有效约定和行为测试移到现行文档与页面。小智提示词只维护最新版，历史从 Git 查阅。
- **验证**：前端 lint、940 项单测、构建和 45 项浏览器测试通过，覆盖未保存确认、Esc 与密钥遮蔽。脚本测试通过 249 项，未构建 moss-host 跳过 49 项，未连接硬件。
- **关联**：`frontend/src/features/settings/SettingsHome.jsx`、`frontend/src/voiceState/`、`docs/integration/moss-native-voice-spec.md`、`docs/developer/db-schema.md`。

### 弹层刚打开就按 Esc 只关最上面一层，不再连下面的一起关掉

- **现象**：在创作弹层里点开“更多设置”后很快按 Esc，两层会一起关掉，像是刚选的材料没生效；端到端 [UI-06] 因此偶发失败。
- **根因与修复**：判断谁在最上层时会跳过全透明的弹层，而新弹层淡入第一帧正好全透明，这次 Esc 就落到了下面一层。带 `data-modal-layer` 的弹层关闭即卸载，改为不看透明度；旧弹窗判断不变。
- **验证**：`uiOverlays` 单测与 `make-sheet` 浏览器测试先红后绿，前端单测 993 项通过，`ui-base` 通过。
- **关联**：`frontend/src/ui/modalStack.js::getTopmostModalContainer`、`tests/make-sheet.browser.mjs`。

### 画板弹层去掉旧卡片和行话，开刻确认与写字照片一致，导入图形不再被切边

- **现象**：画板弹层仍是嵌套灰卡片、原生下拉和“在线流式发送”等行话，顶部长提示不消失；导入的 SVG / DXF 最外侧线条在画布上被切掉一半，选“转成图片”时会真的少刻。
- **根因与修复**：弹层改用统一控件，低频项收进可展开行，确认框复用创作弹层的清单与提醒，发送前检查不变。图形框原来只贴轮廓中心，现按描边宽度留边；按线条刻的刀路不受影响，旧画布里的图形要重新导入才会补全。确认逐层参数时不再依赖共用构造函数里取空的字段。
- **验证**：前端 lint、单测、生产构建通过，`draw-workspace`、`draw-layers`、`layered-s4`、`wired-flow`、`dialog-estop` 等浏览器测试通过，`draw-layers` 与 `wired-flow` 在并发 3 下各连跑 5 遍通过；真后端配模拟雕刻机截图核对，未连接实机。
- **关联**：`features/draw`、`components/draw/SendConfirmDialog.jsx`、`components/FillFields.jsx`、`useRegistration.js`、`svgImport.js::strokeMargins`、融合技术书 r149。

### 画板停笔自动更新预览，底栏直接核对材料、尺寸、耗时与起点

- **现象**：画板工具和右侧固定设置挤占画布，改图后还要手动生成刀路才能核对结果。
- **根因与修复**：常驻画布配合按需打开的材料、刻法和任务面板，停笔约半秒后替换草稿，默认中心起刻，可改左下角。更新时拦截开刻、走边框和续刻，保留重复刻确认与隐藏页急停，状态未知时自动提示。
- **验证**：前端 lint、968 项单测和生产构建通过，含 `draw-workspace`、`layered-s4` 在内的 12 个浏览器文件及两个综合布局文件的画板段通过。全量浏览器 37/43 通过，6 项旧定位超时（包括两个综合文件的工作台段），真后端截图使用模拟设备，未连接实机。
- **关联**：`frontend/src/pages/DrawPage.jsx`、`features/draw`、`components/draw`、`features/make`、融合技术书 r148。

### 开刻编号绑定服务代次，审批与重复刻按后端记录核实，补齐空跑与多设备急停检查

- **现象**：客户端时钟超前时，重启后可能重放已作废的开刻请求。重复批准、并行审批、选格回填和还原失败可能掩盖真实执行结果，另有多设备急停漏停、停错和空跑下继续带光走边框的风险。
- **根因与修复**：**行为变更**（技术书 r147）将启动编号绑定本次服务代次并保留结论，异代拒发且查询答 `indeterminate`，无编号旧调用及表结构不变。启动前先存 `sending`，试刻持锁局部写回，未启动的还原失败由查询或再次开刻重试。重复批准查库并带回原结果，各编号独立监听且由后端判到期，明确开刻后清除“说不准”，三处按指纹或刀路 SHA 复核重复刻。走边框继续须证明不出光，急停按用户 2026-12-26 决定改由后端选机器：不指明机器就停下所有相关设备（另一台正常在刻的也会停），逐台返回结果，界面按一次只发一次请求；正在刻、停机待确认或空闲的连接断了，同一次按下就重连再写。
- **验证**：本轮 `laser-api` 706+3、`laser-mcp` 33、`laser-runtime` 163 项通过，忽略 1 项手工性能基准，clippy 无警告。`launch_rules` 24 项覆盖重启重放、审批结果、并发选格、还原失败和进度隔离。急停另有后端 `estop_targets` 35 项（两台以上 `FakeGrbl`，先红后绿）与前端 `pressEstop` 13 项。前端 lint、954 项单测、构建、45 项浏览器测试通过，正式版宿主配模拟机端到端 41 项连续 3 轮通过。未连真实激光机（`unverified`）。
- **关联**：`crates/laser-api/src/{jobs,send,workflow,safe_action}.rs`、`approval/{desktop,lifecycle,strict}.rs`、`estop.rs`、`tests/{launch_rules,estop_targets}.rs`、`material_lab::write_calibration`、`laser-device::is_dry_run_latched`、`frontend/src/{globalEstop,usePageEstop,appDialog,approvalJobMonitor,repeatSendGuard}.js`、`app/useConnectionLifecycle.js`、`features/draw/useDrawJob.js`、`engrave/useEngraveSend.js`、`jobs/useTrackedJob.js`、融合技术书 r147。

### 小智首页按任务分层，硬件逐台管理，隐私设置单独进入

- **现象**：语音中心把运行、模型、硬件和隐私放在多页签长列表里，入口难找，跨页定位还依赖旧面板。
- **根因与修复**：小智和联调共用状态，首页保留头像与可展开的四项指标，设备和隐私改为下级页。逐台推送、严格模式、USB 写入与家居审批沿用原门禁，托盘隐藏时停止试听并清理敏感输入，模型暂用原界面。
- **验证**：合并后前端 lint、945 项单测、生产构建通过。指定浏览器测试通过 7 组（含 96 个急停场景），usability-layout 在旧工作台选择器处超时，未接实机或真实账号（partial）。
- **关联**：`frontend/src/features/voice/`、`VoicePage.jsx`、`voice-center.browser.mjs`、内置语音技术书 n264。

### 修复急停误抢占与漏报、空跑确认防真出光、未启动锁死与新弹层状态拦截

- **现象**：试刻弹层未打开时仍在全站抢着处理急停（导致未连机器时向旧表单发 `0x18` 并抢走数字孪生急停弹窗）；多设备急停时页面认领另一台会吞掉未停住设备或 `lookup_failed`；空跑确认框开着期间空跑过期/关闭会转为真出光；发送请求未送达后端时界面永久锁死；开刻新任务会串上一件断点；另端切机后本机急停仍指旧设备；新创作弹层不显示状态未知提示且未拦语音/试刻/重启前在跑任务。
- **根因与修复**：拆分 `TestBurnSheet`/`FineCalibrationPage` 实例与展示层，有外壳 `testBurn` 时不再建第二份 `useTestBurn`，恢复试刻用 `sr.target`；`globalEstop`/`useGlobalEstop` 按目标去重，任一失败必报设备与实体急停，`lookup_failed` 明说他机未知；**行为变更**：`confirm_send`/`resume`/`/api/material-lab/send` 新增可选 `require_dry_run: true`，后端建连前与锁存空跑后发首行前双核对，空跑已关返 400 `dry_run_required_but_disabled` 且零写入（不带时不变），前端确认后与自动连接后复查；`approvalJobMonitor` 连续 3 次且满 8 秒确认 `preview_ready`/`prepared` 后结清恢复；`useEngraveSend` 开刻前清旧断点，`connectionReducer` 以后端 `target_key` 为准，`MakeSheet` 底栏显 `pollSafetyNotice` 并按 `activeJobs` 禁发。
- **验证**：后端 `laser-api` 616+3 项（含 `FakeGrbl` 证明空跑已关设备 0 行收到与 TOCTOU 拦截）与 `laser-mcp` 33 项及 clippy 全绿；前端 lint、单测 938 项、生产构建与 10 项浏览器回归（`dialog-estop` 96 场景、`twin-estop`、`phone-twin`、`wired-flow`、`make-sheet`、`materials-v3`、`shell-chrome`、`job-dock`、`draw-overlay-visibility`、`ai-preview`）全部通过。未连真实激光机（`unverified`）。
- **关联**：`crates/laser-api/src/{send.rs,workflow.rs,routes/material.rs,material_lab/dispatch.rs}`、`frontend/src/{globalEstop.js,app/useGlobalEstop.js,app/connectionReducer.js,approvalJobMonitor.js,confirmSend.js,engrave/useEngraveSend.js,features/make/MakeSheet.jsx,features/materials/{TestBurnSheet.jsx,FineCalibrationPage.jsx,useTestBurn.js},pages/DrawPage.jsx,components/AiPreviewCenter.jsx}`、`docs/developer/{api-contracts.md,safety.md}`。

### 连着哪台就立刻停哪台，急停没回音时半秒内提示用实体急停

- **现象**：软件已连着雕刻机时按顶栏急停，要先查有哪些任务，最多等 0.8 秒才发给这台；机器没有回音时，界面最多 4 秒没有任何提示。
- **根因与修复**：顶栏急停按“不知道该停哪台”设计，已连接设备排在任务查询之后补发。**行为变更**（用户确认）：按下即直接向已连接设备发 `0x18`，任务查询照常进行；任务就在这台上时只报一次结果，直发没成功才按任务编号再试；几条记录都在这台上时不再说“多个停止目标”，别的设备上还有任务仍会提示。任何急停请求 0.5 秒没有结果就先提示用实体急停，结果到了自动顶替。没连机器时的行为不变，后端未改。
- **验证**：新增 3 项单测并先红后绿，前端单测 917 项通过；急停弹窗浏览器测试 60 个场景通过，按下过程那组连跑 4 轮通过。未连真机（`unverified`）。
- **关联**：`frontend/src/globalEstop.js`（`triggerTopbarEmergencyStop`、`stopKnownJob`）、`frontend/src/usePageEstop.js`（`trackEstop`）、融合技术书 r146。

### 照片和画板后端支持从木牌中心起刻，与文字对刀习惯统一

- **现象**：此前只有文字支持从木牌正中心起刻，照片与画板（含多图层）固定左下角，按同一习惯把激光头放中间容易刻歪或刻出材料。
- **根因与修复**：将对刀起点改写统一收到 `laser_core::gcode::{place_at_head, repeat_at_head}` 及各 `_at_head` 写出器：刀路坐标不变，开头 `G92` 声明激光头在所见图案（不含过扫描）中的位置，多遍遍间与结束前关光回到起点；`origin`、`origin_note`、`frame_mm`、`frame_hull_mm` 与直连 `MTPB` 孪生包同步以起点为零点，满幅居中钳制右过扫描防越界。**行为变更**：照片（光栅/轮廓/直通/延迟落盘）与画板（矢量/轮廓/光栅/多图层）预览新增可选 `origin`（`center` / `lower_left`），省略时仍默认左下角且逐字节不变、不跟随全局文字起点；非法值（含文字非字符串）及上传 G-code 传 `center` 返回 400；老记录缺失 `origin` 按左下角读。行程复核与机械坐标告警补写各向差额，维持 r68 ② 只警告语义，发送门禁、SHA-256 与急停未改。
- **验证**：`laser-core`、`laser-api`（含 `origin_support` 改动前逐字节基线、全矩阵严格关光模拟、满幅贴边、多遍照片与多图层逐行及 `FakeGrbl` 续雕）与 `laser-mcp` 测试全绿，`verify.mjs --affected` 通过。未接真实激光机出光（`unverified`）。
- **关联**：`crates/laser-core/src/gcode/{mod,writer,raster,job,twin_bundle,estimate}.rs`、`crates/laser-api/src/generation/{mod,image_upload,draw,draw_layers,text}.rs`、`crates/laser-api/src/{feedback,workflow,engrave_route}.rs`、`tests/golden/mcp_tools.json`、融合技术书 r145。

### 激光 L2 空跑改由后端一次性授权，失联自动停本轮作业

- **现象**：脚本超时、断线或被强杀后可能继续运动，点动和回零可能漏停，急停后还能发起下一次动作。
- **根因与修复**：把作业归属、停机与结论交给后端。新增一次性授权和 3 秒心跳，作废后只取消原作业并按需锁存急停，未确认停稳保留待确认任务。设备 TCP 断开后只对本轮尚占用的原目标重连补发一次急停。脚本只取后端结论，父进程用 IPC 通知并等待收尾。未确认停稳优先警告，缺少运动样本写未证实。授权作废原因与监护急停发送失败写入日志，不含授权编号和设备地址。仅在确认未尝试写入动作指令时报告“没有发送”，写入结果不明仍提示现场确认。原有空跑锁存、审批和不带标签的请求不变。
- **验证**：后端 760 项通过，另跑发送、急停、走边框、语音停止和审批相关 224 项通过。隔离宿主与模拟机完成 6 项空跑，六处各测急停、Ctrl+C、强杀与脚本断网，24 组均收到 0x18，作废后未收到新运动。设备侧断开 TCP 另测 6 组，重连只发 0x18。点动停稳确认、监护急停、动作前空闲、逐行授权四道保护逐个关闭均触发断言。模拟机按字节顺序记录运动行和急停，保持期间继续回复入队 ACK，复位后跨连接观察 1.5 秒，能检出延迟 650 毫秒的违规运动行。普通模拟机 26 项通过。连续发送在心跳过期前仍可推进，未接真机，Windows 待 CI。
- **关联**：`laser-api/src/{bench_run,access,safe_action,send}.rs`、`laser-device/src/dry_run.rs`、`scripts/laser-bench/laser-dryrun-bench.mjs`、`scripts/ai-test.mjs`、融合技术书 r144。

### 模拟拍照用一次性票据拒收迟到照片，没拍成可立即再测

- **现象**：模拟拍照被打断后，下一次真实拍照会清除旧标记，迟到的模拟照片可能被送去识图并进入真实历史。没拍成时重测还会白耗一次许可。
- **根因与修复**：小智会原样回传问题，模拟拍照改在确认可下发后消费许可并随问题附带随机票据。服务端验票后只送原问题，拒收无效或重复上传，设备回显先去票再截断。真实拍照和桌面预览沿用各自流程。
- **验证**：33 项拍照与上传测试通过，含 `round4_m5_simulated_camera_allows_once_with_desktop_consent_and_guards_explain_endpoint`、立即重拍、长回显和授权换代。使用假设备和临时目录，未连真机或付费接口。
- **关联**：`moss-voice-server` 的 `Session::forward_device_call`、`SimulatedCameraExplainTickets`、`vision::explain` 和内置语音技术书 n263。

### 调试拍照撤权即作废，修复静音注入打断真实回答与云端识别混算

- **现象**：换摄像头、撤权或工具中断后旧照片仍可能送识图，缺图误报成功。静音注入可能打断下次回答，真实轮中途开窗漏查授权，识别对比可能混算，响应和归档可能泄露名称或路径。
- **根因与修复**：调试抓拍按授权代次和设备复核，许可不退。仅小智拍照签发单次上传票据并拒收迟到照片，验图不存图。注入标记与代次一同清理，真实轮仍复查授权。识别名称脱敏，逐条核对模型与供应商，归档参数按白名单保留。
- **验证**：9 项回归先红后绿，含 `silent_injection_does_not_interrupt_the_next_real_answer_on_debug_disable`、撤权换机、迟到上传、缺图及跨平台路径。仅用临时目录和假服务，未连真机或付费接口。
- **关联**：`moss-voice-host::builtin::{ai_test_senses,ai_test_asr,camera_host}`、`laser-api::camera`、`moss-voice-server::{session,conversation,vision}`、`scripts/ai-test.mjs`、`scripts/voice-bench/asr-bench.mjs`、内置语音技术书 n262。

### 云端语音识别对比改走本机调试入口，补齐漏测与结果契约校验

- **现象**：`scripts/voice-bench/asr-bench.mjs` 与 `regression-replay.mjs` 的云端语音识别绕开本机 AI 调试入口，直接读 `settings.json` 与 `moss.sqlite` 密钥外发；同时 `voice.asr` 在点名模型漏跑、部分样本失败、返回缺 `text` 字段或空文字时可能误报通过。
- **根因与修复**：**行为变更**：宿主调试入口新增 `ai_test_asr.rs` 挂载 `POST /debug/v1/asr/transcribe` 与 `manifest` 的 `voice.asr.cloud`（仅测云端/网关，本地仍直跑本地模型），经 `VerifiedDebugBytes`/`DebugTestSession` 统一校验令牌代次、单飞、激光/对话互斥、取消与费用确认（缺 `accept_cost:true` 返 403、未登记候选返 404、空文字判 `ok:false`、报错脱敏）；抽离 `build_cloud_voice_asr_client` 对齐真实对话热词/16 kHz/语言参数并回报差异，禁 HTTP 重试与流式二次重发，建客户端前与外发前紧贴复核令牌与完整目标（变化返 409 `config_changed` 零外发）。彻底删除脚本读库取密与直连代码，接入 `ai-test.mjs run voice.asr --models cloud --accept-cost` 与 `--limit`，中途停止时标清已测/没测条数，输出本地云端统一对比表，并核对点名模型与结果行必备字段防漏测或空文字误通过。同步文档与 n261。
- **验证**：新增 `moss-voice-host` 云端识别门禁测试 8 项（覆盖无令牌、无 `accept_cost`、未登记模型、5xx/WS 单次外发、空文字、同口径热词采样率、建客户端前/外发前改绑定、关开关中止、重开旧令牌被拒、脱敏、激光/对话忙与未绑定）、脚本测试 56 项全绿及 `verify.mjs --affected --fmt-write` 全绿。上游均用本机假服务验证，未调用真实云端付费接口（`unverified`）。
- **关联**：`moss-voice-host::builtin::{ai_test_asr,ai_test,chain_test,registry_bridge}`、`moss-voice-providers::doubao`、`scripts/voice-bench/{asr-bench,regression-replay,bench-common}.mjs`、`scripts/ai-test/{registry.json,runners.mjs}`、`scripts/ai-test.mjs`、`docs/developer/{safety,api-contracts}.md`、`.agents/skills/moss-test/SKILL.md`、内置语音技术书 n261。

### 画板重叠填充不再重复刻内部边，留白和没描边的图形也不会多描

- **现象**：画板里两个重叠的填充图形在扫描填充下虽已合并填充区域，收尾描边仍各自描完整一圈，落在已填满重叠区内部的边会被刻第二遍、实物留下深线。
- **根因与修复**：补全 r138 ②：`draw.rs::plan_engrave` 原在沿轮廓填下跳过填充边，但在扫描填下仍全量输出原轮廓 `all_strokes`。改为由 `strokes_outside_merged_fills` 沿合并后的边界只描有图形要求描的部分（`polygon::boundary_along`，从左往右扫一遍，几百个重叠图形也不会拖慢预览），共用边只描一次，没要描边的底板和白色留白四周不多描；不重叠图形、只描边不填充、压在填充上的用户线条、白色遮挡（r139）、轮廓/切割刻法与安全门禁均不变。
- **验证**：`draw.rs` 新增 `merged_fill_strokes_outline_only_merged_boundary_and_holes`（覆盖部分重叠、包住、三连/四连合围成孔、白块隔开、压在填充上的用户线、不重叠逐字节不变）与 `merged_fill_keeps_white_gaps_and_unstroked_shapes_without_extra_outline`（白块、无描边底板、共用边、与白块齐平的边、自带孔）、`merged_fill_keeps_a_spur_that_sticks_out`、`hundreds_of_overlapping_fills_under_white_stay_fast`；`laser.geometry` 的 `draw_overlap_fill` 先红（内部重复描线 32.25 mm/4 段）后绿（0.00 mm/0 段，总出光减少 32.57 mm，差异图复核无内线），新增的压白块、无描边底板两例在修前分别多描 18.39 mm 与 63.60 mm、修后通过。未实机出光（`unverified`）。
- **关联**：`crates/laser-api/src/generation/draw.rs`（`strokes_outside_merged_fills`、`plan_engrave`）、`crates/laser-core/src/polygon.rs`（`boundary_along`）、融合技术书 r143。

### 新增 `laser.geometry` 激光雕刻图形几何准确性自动比对（画板 / SVG / 文字 / 图片）

- **现象**：`ai-test.mjs` 原有的 `laser.gcode` 仅校验刀路文件生成与 SHA-256，图形镜像、上下颠倒、缩放偏移、孔洞被填、白色遮挡失效、填充内部重描或 SVG 局部漏刻均无法检出。
- **根因与修复**：新增独立 G-code 解析器（`gcode-geometry.mjs`，遇未知运动指令报错）、基于精确 2D EDT 的比对引擎（`geometry-compare.mjs`，核对尺寸/位置/D4 方向/轮廓双向距离、按光斑半宽外扩填充参照物并将总面积容差收紧至 4%/文字 5%、平行等距扫描线分离以拦截任意方向内部重复描线、多余描边单独报出、左下角与正中间两种起点都核对、孔洞与 r139 白遮挡留白及三联分色差异图）、24 项内置用例与隔离执行器（`laser-geometry-bench.mjs`，SVG/文字经真实浏览器独立渲染参照物，支持 `--svg` 跳过内容列为「没刻，原因是…」、`--self-check` 真实 G-code 破坏自检、过期 `moss-host` 阻断退 3）。登记 `laser.geometry` 并升级 `doctor` 真实检测浏览器与产物新鲜度；保留 `laser.gcode`。
- **验证**：`laser-geometry.test.mjs` 12 项与 `ai-test.test.mjs` 41 项全绿；重编 `moss-host` 后实跑 `ai-test.mjs run laser.geometry --self-check` 24/24 通过、真实 G-code 破坏自检抓错 112/112（跳过 8 项左右对称图形镜像），旧产物与缺浏览器均退 3；经 `verify.mjs --affected --fmt-write` 全绿。未连真机出光（`unverified`），Windows/Linux 字体与浏览器分支待 CI。
- **关联**：`scripts/laser-bench/{gcode-geometry,geometry-compare,geometry-cases,laser-geometry-bench}.mjs`、`scripts/ai-test/{registry.json,runners.mjs}`、`scripts/ai-test.mjs`、`scripts/tests/{laser-geometry,ai-test}.test.mjs`、`.agents/skills/moss-test/SKILL.md`、`scripts/laser-bench/README.md`、`docs/README.md`。

### 本机 AI 调试入口接入摄像头、声纹与长期记忆三项真实测试及统一命令

- **现象**：`scripts/ai-test/registry.json` 中 `camera.capture`、`voice.speaker`、`voice.memory` 仍为 `planned`，缺少真实的摄像头画面质量与识图、声纹只读校验和长期记忆隔离/提取测试接口。
- **根因与修复**：**行为变更**：宿主调试入口新增 `ai_test_senses.rs` 挂载 `POST /debug/v1/{camera/capture,speaker/check,memory/check}` 及 `manifest.senses`，统一走 `VerifiedDebugBytes`/`DebugTestSession` 令牌代次入口。摄像头共用纯内存抓拍，绝不弹窗或用内置/虚拟镜头，平均亮度低且明暗差 <12 或暗像素 ≥98%（防白字水印绕过）即判全黑；主窗口新增 `voice_debug_camera_view_grant`（5 分钟单次有效并绑定令牌代次），`describe:true` 禁重试且在启动模型/建客户端后紧贴外发前复核令牌与完整识图目标（变更返 409 `config_changed`）。声纹只读匿名并复用 `person_context` 公共打分，仅存上次标定时 `ai-test.mjs` 退 3。长期记忆在临时库跑迁移、纯搜索召回（禁靠自动附带偏好偷渡）、双边正向+自动附带隔离与删后遗忘（含设备 B 完好性），外发提取前重算完整目标覆盖账本与 Colab 变更，全出口释放句柄并限时重试删库、按实际结果回报 `temp_db_cleaned`，Colab 读密失败直报，正式库只读。同步文档与 r142 / n260。
- **验证**：新增 `moss-voice-host` 感知与返工回归测试 22 项、`moss-voice-server` `person_context` 9 项、`moss-desktop` ACL 46 项、前端单测与 `voice-center.browser.mjs` 按钮交互测试、`ai-test.test.mjs` 40 项（含 M1 清理文案、契约与归档无图校验）；合并后经 `verify.mjs --affected --fmt-write` 全绿（完整收尾由集成分支统一执行）。硬件、文件句柄占用与付费上游均用替身/假服务验证，未连真机与真实云端，Windows 句柄占用与条件分支待 CI（`unverified`）。
- **关联**：`moss-voice-host::builtin::{ai_test_senses,ai_test,camera_host,debug_inject}`、`laser-runtime::context_store`、`moss-voice-providers::{vision,openai}`、`moss-voice-server::{person_context,context::extract}`、`apps/desktop/src-tauri/{src/voice_builtin.rs,capabilities/voice-vision.json}`、`frontend/src/components/voice-builtin/AiBenchAssistantCard.jsx`、`scripts/ai-test/{registry.json,runners.mjs}`、r142 / n260。

### 本机 AI 调试入口迁至语音宿主，新增 单槽实测与 5 步整链调试接口

- **现象**：127.0.0.1:18009 调试入口原由 `VoiceServer` 持有，内置语音未启动或处于官方小智模式时无法访问，本机 AI 无法在免真机条件下实测 8 个模型槽位或 5 步语音整链。
- **根因与修复**：**行为变更**：调试监听、精确端口 Host 校验、令牌代次核验与单飞互斥移至语音宿主。语音未启动时专属路由返回 503，模型测试仍可用。新增 /debug/v1 下的清单、模型、单槽和整链测试接口，保持 /api/ai/* 禁用。外发前复核授权和绑定修订号，关开关或退出时取消在途请求，整链限 3 句、180 秒且不自动重试。同步技术书 n259 / r141。
- **验证**：新增并先红后绿验证宿主搬迁、精确端口 Host、单槽 12 类分类/真实状态码/脱敏（含中文与空格路径）/断连取消/忙碌拒绝、`/api/ai/*` 403、重型离线合成防死锁与关后重开恢复、退出回调 `server` 锁串行、慢速正文上传跨重开/退出窗口代次拦截、整链中途账本漂移 409、回环网关 `local_gateway` 契约、`ai-test.mjs`（35/35）与前端测试；收尾运行 `verify.mjs --finish --no-update --serial --e2e`。未发真实云端付费请求、未连真机，Windows 待 CI 验证（`unverified`）。
- **关联**：`moss-voice-host::builtin::{ai_test,chain_test,debug_inject,lifecycle,slot_probe,tts_bench}`、`moss-voice-server::{debug_api,jev}`、`laser-api::{ai_providers,draw_ai_cloud/{async_upstream,text}}`、`moss-voice-providers::{openai,dashscope,gpt_sovits,fish,elevenlabs,deepgram,pcm_stream}`、`scripts/ai-test/{runners,stats,archive}.mjs`、`frontend/src/{pages/AiCenterPage.jsx,components/voice-builtin/AiBenchAssistantCard.jsx}`、n259 / r141。

### 测试标签只收紧不授权以防空跑中途变真出光，离线 ASR 测评默认仅测本地模型

- **现象**：L2 空跑脚本仅开跑前读一次空跑开关，途中到期或被关闭后（且严格模式关闭）后续发送会按正常功率真出光；严格模式建审批会丢标签、错误/重复头会按无标签放行，脚本中止后未停止本脚本已启动作业，且未知参数或空场景会漏检或退出 0；离线 `asr-bench.mjs` 不传 `--models` 会自动调付费云端识别。
- **根因与修复**：`X-Moss-Bench` 改由 `routes.rs`/`server.rs` 共用 `parse_bench_header` 解析并只收紧不授权（`DeviceTransport::is_dry_run_latched` 默认 `false`）：`dryrun` 入口与建连锁存后双重校验，未开/未锁存返 409 `dry_run_required`；`readonly` 返 409 `bench_readonly_blocked`；严格模式拒建审批返 409 `bench_approval_not_supported`；非法/重复头遇运动/发送返 400 `bench_tag_invalid`（均零写入）；急停/停止/取消/关激光/`status` 及无标签行为不变。`laser-dryrun-bench.mjs` 严格校验 CLI 参数、0 场景非 0 退出，遇 `dry_run_required`/异常/Ctrl+C 仅停本脚本作业并如实报告停机结果（停不掉醒目提示人工确认）；`asr-bench.mjs` 默认仅测本地，云端须显式传 `--models cloud` 或具体 id；同步修正 README 与安全/契约文档。
- **验证**：`bench_dry_run_gate` 11 项 Rust 测试（含修前红复现、全入口/建连间隙/持久长连接 TOCTOU、审批拒建与重放、非法/重复头、锁存后关开关及逐点变异验证）、`laser-api`/`laser-device` 全量单测、`laser-bench.test.mjs`（25/25）、`asr-bench.test.mjs`（7/7）、L0 `dryrun_mode_enforced` 与 `verify.mjs --affected --fmt-write` 全绿。未接真实激光机，Windows 待 CI（`unverified`）。
- **关联**：`crates/laser-device/src/{transport,dry_run}.rs`、`crates/laser-api/src/{access,routes,server,process_trace,send,safe_action,workflow,jobs}.rs`、`crates/laser-api/src/{routes/device,routes/system,approval/strict,approval/desktop}.rs`、`scripts/laser-bench/laser-dryrun-bench.mjs`、`scripts/voice-bench/asr-bench.mjs`、融合技术书 r140。

### 新增 AI 自主测试统一命令 `scripts/ai-test.mjs`、清单、脱敏归档与操作手册

- **现象**：本机 AI 排查模型、语音整链、激光或界面问题时缺少统一入口，难以在开测前判断前提、费用与真机边界，各子脚本退出码与归档结构也不统一。
- **根因与修复**：新增 `scripts/ai-test.mjs` 及 `scripts/ai-test/{registry.json,runners.mjs,archive.mjs,stats.mjs}`，提供 `list`/`describe`/`doctor`/`run`/`compare` 与 `--json`；强制点名运行、白名单拦截选设备/地址参数与仓库内归档、付费项缺 `--accept-cost` 零请求拦截、统一 0～4 退出码与真实性规则（未连即 `not_tested` 退出 3、零样本不通过、中途断连作废、统计分档与归因诊断）、前 8 列兼容桌面导出的 `samples.csv`；补齐 `.agents/skills/moss-test/SKILL.md` 及文档入口。未改 Rust 与前端代码，安全门禁不变。
- **验证**：新增 `scripts/tests/ai-test.test.mjs`（34 项，含防过期、本地假服务、响应边界契约校验、脱敏与退出码翻译），在临时空运行目录实跑 `list`/`doctor`/`run ai.slot --slot voice_llm`/`run laser.readonly` 核验未连退出 3；未连真实运行中 MOSS、真实激光机、真实小智与真实付费接口（`unverified`）。
- **关联**：`scripts/ai-test.mjs`、`scripts/ai-test/{registry.json,runners.mjs,archive.mjs,stats.mjs}`、`scripts/tests/ai-test.test.mjs`、`.agents/skills/moss-test/SKILL.md`、`AGENTS.md`、`docs/README.md`、`docs/developer/standards.md`。

### 画板填充时白色表示不刻，白图案在深底上留白

- **现象**：画板按“填充”刻时，白色的图形和文字也当实心刻，叠在深底上就和底连成一片，看不出图案；SVG 自带的白底框会整块刻出来。
- **根因与修复**：矢量路线只看颜色透不透明。**行为变更**（2026-12-25 用户确认）：“填充”下白色图形、文字、线条不出光，盖住的填充和线条也不刻；“轮廓”下白图案压在深色上才描边；“切割”不看颜色。画板是深色主题，存成白色的在屏幕上就是画布底色。以前导入的 SVG 没记颜色，要重新导入才生效。
- **验证**：三种填法、白字、白线、盖住半截线条与全被盖住都有测试；真实接口生成的预览图已核对。未实机出光（`unverified`）。
- **关联**：`crates/laser-api/src/sketch.rs`（`Painter`、`Eraser`）、`crates/laser-api/src/generation/draw.rs`（`Erasers`）、`crates/laser-core/src/polygon.rs`、`frontend/src/svgImport.js`、融合技术书 r139。

### “快速”改成自动选最快，新增沿轮廓填，实心字省 25%～59% 时间

- **现象**：实心字选“快速”反而最慢：加速度 200 mm/s² 的机器刻 10 mm 高的一行 8 个字，默认约 4 分 40 秒，“快速”要 11 分钟左右。
- **根因与修复**：“快速”固定用逐块填充，小字的掉头和加减速比省下的空走还多。新增**沿轮廓填**：从边往里一圈圈走，放不下一圈的窄处沿中线走一道，不再另外描边。**行为变更**：“快速”改为自动选最快（`grouping: "auto"`），把一次填完、逐块、沿轮廓各估一遍，用最短的；以前存的“快速”自动换过去。默认“均衡”的刀路不变，排线与切割不用沿轮廓填，发送门禁未改。
- **验证**：5 种字体 20 组文字按上述机器估时比默认省 25%～59%，宋体这类粗细悬殊的省得最少；6 种字体 150 组随机汉字没有超过 0.5 mm 的白缝，2 mm 小字的尖角也刻得到（有测试）。观感与实际用时未实机验证（`unverified`）。
- **关联**：`crates/laser-core/src/vector_plan/{contour,choose,scan}.rs`、`crates/laser-core/src/engine.rs`、`crates/laser-api/src/generation/{draw,options}.rs`、`frontend/src/{fillOptions,qualityPresets}.js`、融合技术书 r138。

### 切缝补偿不再把轮廓弄丢，画板重叠的填充只刻一遍

- **现象**：外框切割设了切缝补偿后，部分字的外圈不切，例如 20 mm 的“A”补偿 0.05 mm 只切里面的三角；10 mm 汉字按字体不同约 6%～63% 出错。画板里两个填充图形重叠时，重叠处刻两遍、颜色变深。
- **根因与修复**：手写的轮廓并集在细碎圆弧处判错里外，接不上头的环被静默丢掉；改用几何库 `i_overlay`。重叠的填充图形先合并再填一次，不重叠的刀路不变。每条轮廓刻完单独一行的 `S0` 会让固件停一下，改写在下一条 `G0` 同一行，仍然先关光再移动。
- **验证**：3755 个常用汉字与行楷、手写体在多种字号和补偿下 0 处丢失；新增平滑内凹轮廓、重叠填充与关光写法测试。未接真实激光机（`unverified`）。
- **关联**：`crates/laser-core/src/{polygon.rs,cut/offset.rs,gcode/writer.rs}`、`crates/laser-api/src/generation/draw.rs`、`THIRD_PARTY_NOTICES.md`、融合技术书 r138。

### 白底照片不再刻出杂点，标定过扫描偏移的满幅图片能发送

- **现象**：白底常是 246～254 的近白，抖动后背景撒满小点，机器每行都扫满整幅。设了双向扫描偏移后，图片每行会越过起点或右边界半个偏移，占满行程宽度的图片生成成功却被拒发。
- **根因与修复**：抖动前没有处理白底，滑行段先夹到幅面再平移。**行为变更**：抖动、网点与灰度变功率把亮度大于 245 的当纯白，黑白阈值、边缘和直通不变；滑行段改成先平移再夹取，图形位置不变。可刻宽度不是像素整数倍时少刻一个像素，不再四舍五入到幅面外。
- **验证**：60×40 mm 白底示例的估时从 831 秒降到 357 秒，与纯白底逐点相同；二值、灰度、多图层与占满 100 mm 幅面都有测试。245 及以下的浅灰底仍会出点。未实机出光（`unverified`）。
- **关联**：`crates/laser-core/src/image_job.rs`、`crates/laser-core/src/gcode/raster.rs`、`crates/laser-api/src/raster_dag_cache.rs`、融合技术书 r138。

### 按键松手复用 Jev 改用 750 毫秒时限，修正 Colab 备用合成统计与悬停预连提示

- **现象**：按键说话期间发起的 Jev 预热仍卡在 360 毫秒续听时限，360～750 毫秒的云端响应会被判超时并整轮跳过；Colab 接管合成时触发本地备用合成仍被记成 Colab；悬停或聚焦 `voice_jev` 测试按钮预连失败会在点击前弹出黄色告警条。
- **根因与修复**：`VoiceJevFilter` 区分自动模式续听（`dispatch.is_none()`，维持 360 毫秒与 `hold_busy_until`）与按键预热（`dispatch.is_some()`，改用 750 毫秒 `turn_timeout` 且不污染下一句）；`hold_key()` 显式补齐 `!utterance_truncated` 对齐 500 字截断语义防退化；`chainSamples` 将 `steps.tts.fallback` 置后避免被 Colab 覆写；悬停预连加 `isVoiceCenterAvailable()` 门禁并静默忽略失败；顺手修复 `desktop-clarity.browser.mjs` 窄屏切换未等 `.excalidraw--mobile` 挂载完成就点击的偶发竞态。
- **验证**：新增 `manual_prewarm_uses_turn_timeout_while_auto_hold_keeps_hold_timeout`、`manual_prewarm_matches_hold_key_for_utterance_over_max_chars_without_duplicate_call` 及 Colab 备用合成统计单测；本机 macOS 完成 `verify.mjs --finish` 全仓验证与桌面快更。真实小智设备、真实 TypeSafe 账号、Colab 实机与 Windows 未测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/jev.rs`、`frontend/src/modelTestHistory.js`、`frontend/src/components/ai/InlineSlotConfigurator.jsx`、`frontend/tests/modelTestHistory.test.mjs`、`frontend/tests/desktop-clarity.browser.mjs`、内置语音技术书 n258。

### 语音 Jev 在按键松手或新增记忆时复用同句提前判断

- **现象**：按键松手、识别补标点或正式轮新增记忆时，提前判断可能作废，同一句话再次请求 Jev。
- **根因与修复**：松手会取消在途请求，缓存又要求记忆完全一致。改为接管同句在途请求，新增记忆沿用本机权限和检索上限，不复用旧记忆的筛选标记。保留预连和原有时限。
- **验证**：语音服务单测 576 项通过，11 项默认忽略，Clippy 通过。仓库整体验证受存量路径与未跟踪文件阻塞。
- **关联**：`JevDispatch`、`VoiceJevFilter::evaluate_after_release`、`session/listen.rs`、`turn_answer.rs`、内置语音技术书 n257。

### Jev 提前建连，模型测试可按用途统计并导出 CSV

- **现象**：TypeSafe 首次建连容易耗尽语音判断的 750 毫秒，模型测试结果也不方便跨次比较。
- **根因与修复**：单项测试每次新建客户端。现在提前匿名预连并共享连接池，保留语音时限与逐请求鉴权。批量实测由用户确认后执行，本机保留最近 2000 条测试明细。
- **验证**：Rust 定向 50 项、前端 851 项（含统计 6 项）、浏览器 2 项通过。独立客户端预连后原句筛选 5 次均在 750 毫秒内，整体验证受存量路径和未跟踪文件阻塞。
- **关联**：`moss-ai-protocol::http_client::typesafe`、`moss-voice-server::jev`、`modelTestHistory.js`、`ModelTestHistory.jsx`、内置语音技术书 n256。

### 手机单独用时能算文字刀路，中文按简体字形刻

- **现象**：安卓 App 不连电脑单独用时，工作台点「计算加工轨迹」报“font_path 必须指向可读的 TTF/TTC 字体”，画板里的文字也转不成刀路。
- **根因与修复**：系统字体清单只有 Windows、macOS 和 Linux 的路径，补上安卓自带字体。Noto CJK 字体合集第一套是日文字形，“直、令、骨”会刻成日文写法，**行为变更**：遇到这类合集改用简体那套（Linux 同样受益），Windows 与 macOS 自带字体的字形不变。发送门禁未改。
- **验证**：新增 `cjk_collections_use_the_simplified_chinese_face`；用安卓 16 系统字体实画对比过字形，模拟器里算出刀路。实体手机与真实激光机未测（`unverified`）。
- **关联**：`crates/laser-core/src/font.rs`（`ANDROID_FONT_CANDIDATES`、`preferred_face_index`）、`crates/laser-core/src/engine.rs`、`crates/laser-api/src/sketch.rs`。

### 安卓横屏不再混进电脑排版，返回键先关弹窗，不再直接退出

- **现象**：手机横放宽 915，工作台出现布局锁和大块空白，画板菜单栏整行空着；按返回键直接退出 App，开着弹窗或加工中也一样；点选图形会误触刚冒出的「加粗线条」；AI 中心边距偏大，厚度“1.5 mm”折行。
- **根因与修复**：脚本和样式各写一份 900px 条件，横屏正好跨过。现在只判断一次并写成 `<html>` 类名。**行为变更**：返回键先关最上层（待确认的发送按取消处理），再回上一页，首页只退到后台、进程不结束。微调条出现片刻后才可点；「滚动回到内容」不再压住操作栏，竖屏选中图形时抽屉入口不再被画布盖住。急停与发送门禁未改。
- **验证**：`phone-layout` 加 915×364、960×400、返回键与平板键盘场景，`twin-render` 改查循环动画并加无焦点打开；截图断言改用 `Buffer.equals`，修掉失败时耗尽内存；浏览器测试 37 项通过；Android 16 模拟器实测横竖屏、键盘、返回键与双指手势。模拟器没能模拟出侧滑返回手势，实体手机与真实激光机未测（`unverified`）。
- **关联**：`frontend/src/{phoneLayout,backNavigation}.js`、`frontend/src/styles/19-phone.css`、`MainActivity.kt`、融合技术书 r135。

### 按下急停后，之前没发到机器的运动和出光请求全部作废

- **现象**：下拉菜单盖住急停时第一次按没反应；连按两次会清掉“急停失败，请用实体急停”；屏幕上另有手指时按不动。会话失效重试、等刀路落盘或审批摘要期间按急停，原来的发送仍会继续。
- **根因与修复**：后端走到启动那步才读急停计数，等待期间的漏掉。现在从收到请求（语音从开始说这句话）算起，急停在后就拒绝，只带任务编号的急停只算那台设备，新错误码 `estop_pressed`（409），重新确认即可执行；审批保持待处理。发送、续雕、走边框、点动、回零、点射、标定、小智和语音都适用。界面上补位急停按住不消失，所有急停按钮触屏抬手就触发（拇指搭着屏幕、按得久都算数），急停结果只被新结果顶替，不知道停哪台时立刻提示用实体急停，急停后不再补发运动请求。`0x18` 路径与发送门禁不变。
- **验证**：新增后端 `estop_waits`（含两台设备）、接入点排队与语音时刻测试，前端会话重试、弹窗与 `dialog-estop` 场景，修前失败、修后通过；`verify.mjs --affected`、相关浏览器测试与 E2E 通过。未接真实激光机、小智与安卓真机（`unverified`）。
- **关联**：`crates/laser-contracts/src/request_scope.rs`、`crates/laser-api/src/jobs.rs`（`launch_estop_epoch`）、`frontend/src/components/DialogEstop.jsx`、`frontend/src/{estopTouch,appDialog,authSession}.js`、融合技术书 r137。

### 任何弹窗打开时都能直接按急停，手机端按小屏重新排布

- **现象**：发送确认、AI 生图、设备连接、偏好设置、配对、材料等弹窗会盖住急停。手机上材料页、摄像头和 AI 中心被撑宽，画板工具出屏，数字孪生不能双指缩放，任务浮层和操作卡挡住内容。
- **根因与修复**：急停补位只接了一种对话框，现在全站只挂一处，按“点不点得到”判断。**行为变更**：按下急停会放弃所有等待确认的发送、走边框和审批卡，确认后仍在握手的也不再发送；停机逻辑与后端门禁不变。手机导航移到底部，工作台、画板、材料、孪生按小屏重排，电脑布局不变。
- **验证**：新增 `dialog-estop`（60 个弹窗场景）、`phone-layout`、`phone-twin` 浏览器测试与 `phoneLayout` 单测。安卓真机、真实激光机未测（`unverified`）；`--finish` 由总控统一跑。
- **关联**：`frontend/src/components/DialogEstop.jsx`、`frontend/src/estopBus.js`、`frontend/src/phoneLayout.js`、`frontend/src/styles/19-phone.css`、融合技术书 r135。

### 电脑端没读到状态不再显示绿勾，画板抽屉不挡工具栏，材料库读取失败时不能误写

- **现象**：数字孪生没读到安全开关也是绿勾，语音“小智待命”却是红色；材料库读取失败显示“共 0 种材料”，还能新建和保存；画板抽屉盖住工具栏右端，固定后底部药丸挤成竖条；生成 / 发送、连接设备、标题等多处重复。
- **根因与修复**：绿色只给确实正常的状态，未知用灰色。材料库没读到时表单里是默认值，保存或新建同名材料会盖掉真实参数，现在停用写入并给「重试」。抽屉改从工具栏下方开始；「刀路与发送」打开时底部不重复生成与发送，收起后恢复。标定向导六步并成一行，材料参数在 1280×760 首屏可见。另修摄像头图标被压扁和字段紧贴、隐私折叠条几乎透明、终端提示太淡，去掉 AI 中心与数字孪生的重复内容，删除无人引用的模型列表缓存。未改急停、发送门禁、审批与后端。
- **验证**：新增 `desktop-clarity.browser.mjs`（四种宽度、悬浮与固定抽屉）并扩充 `twin-estop`，修前失败、修后通过；`verify.mjs --affected` 与全部浏览器测试通过。未连真实激光机、小智与摄像头，Windows 实机未看（`unverified`）。
- **关联**：`frontend/src/pages/{TwinPage,MaterialLabPage,DrawPage,AiCenterPage}.jsx`、`frontend/src/components/{CalibrationWizard,LaserBenchSection}.jsx`、`frontend/src/components/draw/DrawBottomDock.jsx`、`frontend/src/components/material-lab/`、`frontend/src/styles/15-workbench-draw-lab.css`、融合技术书 r136。

### 对话流程栏头只留“试跑整个流程”和“更多”，配好的步骤不再写“去配置”

- **现象**：语音中心「对话流程（5 步）」右上角并排四个按钮，每一步旁边还有「修改 / 去配置」，和点标题的效果一样；用着本地模型也写「去配置」，像没配好。
- **根因与修复**：「换成推荐模型」「管理全部密钥」和两个测试一起收进「更多」，功能与确认流程不变。点步骤标题（加了小箭头）进设置，只有这一步没配好才显示「去配置」。
- **验证**：前端 lint、单测与 `voice-center`、`usability-layout` 浏览器测试覆盖菜单、焦点、急停可点与「去配置」显示条件；`verify.mjs --finish` 通过。Windows 实机未看（`unverified`）。
- **关联**：`frontend/src/components/voice-builtin/BuiltinModelGroups.jsx`、`frontend/src/styles/09-voice-center.css`、内置语音技术书 n255。

### 启用已选中的本地音色会真的换声音，插着别的 USB 摄像头时不再误开旧的那台

- **现象**：音色本来就选着、只是没下载时，下完报“已自动启用”，小智却还用云端声音；没切成的提示在恢复后仍不消失。以前给小智用过 A、现在插着 B，打开开关会直接启用 A，也没有改选入口；窗口收进托盘后还在读 USB 列表。所选本地合成或识别在服务运行中下载好、还没用上时，改动或停用云端供应商不生效，仍用旧地址和旧密钥，要重启才变。
- **根因与修复**：运行基线只记设置，没记当时实际在用的合成与识别。现在记下实际在用的，启用时优先热替换并核对，没换成就如实说明，服务用上后自动清掉；云端改动、停用或解绑按实际在用的立即热换或吊销，不会顺手启用刚装好的本地模型，保存无关设置也不会因此重启。只有一台外置都没插才沿用旧摄像头；插着别的就按它确认或让用户选，已打开时只列出来不追问。另修下载刚完成时偶发的 409，并在收进托盘后停止读 USB 列表。安全文档写明重新打开已确认摄像头不再询问的边界。
- **验证**：`enable_after_download_tests` 新增 12 项、`voice-camera-access.browser.mjs` 新增 4 个场景，缺陷对应的测试均先失败后通过；全工作区 clippy、Rust 测试 2710 项、前端单测与全部浏览器测试通过（首轮 1 项声音克隆测试因随机端口被占失败，全量重跑通过）。下载完成瞬间的竞态没有稳定测试；真实模型、真实供应商、真实摄像头、真实托盘与 Windows 未测（`unverified`）。
- **关联**：`crates/moss-voice-host/src/builtin/{lifecycle,conversation,enable_after_download}.rs`、`frontend/src/useVoiceUsbWatch.js`、`frontend/src/components/VoiceCameraAccess.jsx`、`frontend/src/voiceState/settings.js`、内置语音技术书 n254。

### USB 摄像头没插也能先打开，本地看图模型和音色点一下就“下载并启用”

- **现象**：没插 USB 摄像头时，「允许小智用这个摄像头」打不开；没下载的本地看图模型和音色点不动，下完还要回来再选一次；Agent 卡片只说严格模式没开，要自己去页面顶部找开关。
- **根因与修复**：USB 开关允许先打开，插上后在摄像头页问一次，允许才绑定；拒绝后同一台不再问，多台让用户选，以前选过的插回即恢复，换口后编号变了要重新确认，内置与虚拟摄像头仍一律拒绝，系统权限被拒时不能打开。`voice_local_model_download` 新增可选 `enable` / `speaker`，省略时只下载；下完由后端核对用户没改选过再切换，离开页面也有效，取消、失败、改选或 Colab 接管都保持原选择并说明原因；MOSS 重启后下载不续传，自动启用一起作废。Agent 卡片加「去开启严格模式」，走顶部同一个确认流程。
- **验证**：后端 `enable_after_download_tests` 6 项与摄像头单测、`voice-camera-access.browser.mjs`、新增 `enable-after-download.browser.mjs`、语音中心浏览器测试；`verify.mjs --finish --no-update` 通过。真实插拔、系统授权弹窗、真实模型下载与 Windows 未测（`unverified`）。
- **关联**：`crates/moss-voice-host/src/builtin/{enable_after_download,camera_host}.rs`、`crates/moss-voice/src/local_models.rs`、`frontend/src/useVoiceUsbWatch.js`、`frontend/src/components/voice-builtin/enableAfterDownload.jsx`、`frontend/src/components/{VoiceCameraAccess,VoiceVisionCard,LocalTtsVoicesModal,VoiceAgentCard}.jsx`、内置语音技术书 n254。

### 供应商能直接删除，模型配置不再杂乱，只有重要决定才留开关

- **现象**：在用的供应商删不掉，只能保存；AI 生图的模型配置和画图表单挤在一起，底部状态条叠了好几层；Jev、对话体验等处有十几个多数人不会动的开关。
- **根因与修复**：详情页和密钥抽屉都能删除供应商，在用时先写明影响，确认后同一事务解除绑定（`DELETE` 新增可选 `unbind_in_use`，不带时仍返回 409）。配置模型时只显示配置，状态条并成一行。**行为变更**：快速回答、快捷查询、加工结束播报、旁人说话不接话、同音纠偏、X-ASR 热词识别、雕刻同步和 Jev 四个细项固定开启，以前关过的也恢复开启，`voice_local_save` 不再认这 11 个字段。另去掉供应商启停、隐藏状态胶囊、重复的命令词抗噪和本地音乐开关。隐私、授权、计费、联网更新与激光安全开关不变。
- **验证**：新增 `delete_provider_with_unbind_releases_every_slot_atomically`、`delete_in_use_provider_requires_explicit_unbind`、`removed_switches_in_old_settings_are_ignored_and_dropped_on_save` 与供应商详情页删除的浏览器测试；`verify.mjs --finish` 通过。真实小智、真实大模型与 Windows 未测（`unverified`）。
- **关联**：`crates/laser-runtime/src/provider_registry/storage.rs`、`crates/moss-voice/src/settings/local.rs`、`frontend/src/components/ai/InlineSlotConfigurator.jsx`、`frontend/src/components/voice-builtin/{BuiltinJevGroup,ExperienceGroup}.jsx`、内置语音技术书 n253。

### 看图不用再开总开关：小智自己判断要不要看，看不了就说原因

- **现象**：看图要先勾「启用视觉理解」；没勾或没配模型时，问小智“看看这是什么”它不知道能看，也说不出原因。保留看图工具还靠一张固定词表，换个说法就可能用不上。
- **根因与修复**：删掉总开关（`settings.enabled` 不再返回，传入也忽略）。看图工具每轮都交给对话模型，由它按意思调用，去掉词表。工具先查看图模型再拍照，看不了时说清是对话模型不支持、本地模型没下载、供应商停用，还是没有摄像头，并告诉去哪设置；语音卡片和摄像头页显示同一句。彻底关闭改在「MOSS 内置工具」取消「多源语音看图」，设备自带拍照也一起停用。之前关着总开关却允许过 USB 或局域网摄像头的，升级后要重新打开。来源为自动且下载过本地视觉模型的，服务启动时会加载它。
- **验证**：语音三个 crate 单测、语音中心与摄像头页浏览器测试、旧设置升级测试 `legacy_vision_switch_off_revokes_host_cameras_once_and_is_never_written_back`；`verify.mjs --finish` 通过。真实大模型是否按意思调用、真实小智与 Windows 未测（`unverified`）。
- **关联**：`crates/moss-voice-host/src/builtin/vision.rs`、`crates/moss-voice-server/src/{vision,host_camera,jev}.rs`、`crates/moss-voice/src/settings/vision_jev.rs`、`frontend/src/components/VoiceVisionCard.jsx`、内置语音技术书 n252。

### 给小智用哪个摄像头，统一在摄像头页一个开关搞定

- **现象**：语音中心「视觉理解」里有一大块摄像头设置（扫描、试拍、白名单、优先级），摄像头页又只写「语音调用：已关闭 · 去设置」，两边来回跳。
- **根因与修复**：摄像头页的「本机摄像头」「局域网视频」各加「允许小智用这个摄像头」，点了就存，打开前弹一个确认框；USB 用本页选中的那台，认不准让用户选，内置摄像头拒绝，系统没授权不保存。少用的选项收进「更多选项」，语音中心只留一行说明和跳转。`voice_vision_save` 新增只改摄像头的写法，只合并给出的字段；看图模型坏了也能关掉摄像头。默认仍全关，已保存的设置保留，手机与远程页看不到开关。顺带修了局域网说明里的长路径冲出左栏。
- **验证**：新增 `voice-camera-access.browser.mjs`、`matchVoiceUsbCamera` 单测、后端 `camera_only_save_touches_nothing_else_and_can_always_revoke`；`verify.mjs --finish` 通过。真实摄像头、系统授权弹窗、真实小智与 Windows 未测（`unverified`）。
- **关联**：`frontend/src/components/VoiceCameraAccess.jsx`、`frontend/src/useVoiceCameraAccess.js`、`frontend/src/pages/CameraPage.jsx`、`frontend/src/components/VoiceVisionCard.jsx`、`crates/moss-voice-host/src/builtin/vision.rs`、内置语音技术书 n251。

### 切到云端时，绑定被别人改掉就停在本地；账本一变，语音页马上刷新

- **现象**：从本地换成云端时，页面先看一眼绑定，再另发一次保存把本地关掉。这两下之间若同一槽位被改成另一家，本地已经停了，用上的却不是刚选的那家。语音页还要等大约 4 秒才显示新绑定。槽位被清空、换成已停用的供应商、响应乱序、页面藏起后仍有排队补拉，或保存前一刻供应商被停用时，也会写错或显示旧状态。
- **根因与修复**：`voice_local_save` / `voice_vision_save` 只在切换来源时接收期望的供应商、模型和地址范围，并按账本写锁、数据库、设置文件的顺序在同一临界区比对。对不上返回 409 `voice_binding_changed`，什么都不写。身份一致但已停用、缺少 API Key，或合成音色不满足，返回 400 并带原因，同样不写。视觉只在开启且选云端时查可用性，而且在持锁后算；没开启仍可先选来源。页面上，槽位已清空或换成另一家就说「没有切换」且不重试；同一家只是停用仍允许重试。切云端缺核对字段则不写入。顶部混搭栏和决策勾选切到云端时，供应商、模型和地址范围只取同一次语音状态里的绑定（`expected_binding_scope` 是槽位记下的范围），缺了就不写；被拦下后按新状态重选可以切过去。决策槽没配置时，勾选提示去下面选，不写。视觉切换开头的读取不进页面代次，自动刷新不会误报没切换；开关、Colab 或留图真的变了才不写，留图被关掉时不会重新打开。视觉开着且选云端时，指向 MOSS 自身端口的 400 在锁内核对通过后仍返回，不写设置。绑定已经换掉时重读最新状态，不用较早的读取盖住页面。409 和失败后的重读走现有版本号。排队的账本补拉发出前再看页面是否隐藏；用户操作和恢复可见仍会读。服务已停时保存成功保持停止。
- **验证**：修前，停用或清密钥后的保存、以及预检查之后才停用的视觉保存，都会写入；混搭栏切云端不带核对，点击和保存之间改绑定仍会写上；视觉切换开头的读取会被自动刷新顶掉而误报没切换；绑定已换时较早的读取会把来源盖回去。又一轮修前：轮询已换成新绑定、被 409 拦下后重选、首次读账本失败、别处改地址再确认，混搭栏和决策勾选都切不到云端；决策槽没配置时勾选文案不对；视觉开头读取期间别处关掉留图仍会写开；开着视觉且选云端、供应商指向自身端口时保存成功；预览遇到 500 或坏图会改拉下一张，404 重试丢掉表情和字幕。修后这些通过。语音状态带上槽位记下的地址范围，诊断包不收录。核对与写入仍在同一把锁里，未加测试钩子。`verify.mjs --finish` 通过。全部用假密钥和假语音服务，真实账号、桌面实机与 Windows 未测（`unverified`）。
- **关联**：`crates/moss-voice-host/src/builtin/{models,vision,registry_bridge}.rs`、`frontend/src/voiceState/modelSources.js`、`frontend/src/components/voice-builtin/{sourceSwitch,useBuiltinStatus}.js`、`frontend/src/components/voice-builtin/{BuiltinModelGroups,BuiltinJevGroup}.jsx`、`frontend/src/components/VoiceVisionCard.jsx`、内置语音技术书 n250。

### AI 生图里添加供应商时，最后一行厂商不再被截掉

- **现象**：画板「AI 生图」弹窗里展开厂商列表，最后一行只露出一半，看着像被下面的工艺预设盖住。
- **根因与修复**：厂商列表自带 440px 限高和滚动条，外面的弹窗也能滚动，两层叠在一起。弹窗内去掉列表自己的限高，只滚动弹窗；其他页面的厂商列表不变。
- **验证**：`draw-ai-generate.browser.mjs` 新增宽窄两种窗口的检查，修前失败（截掉 65px），修后通过。Windows 界面未测（`unverified`）。
- **关联**：`frontend/src/styles/15-workbench-draw-lab.css`、`frontend/tests/draw-ai-generate.browser.mjs`。

### 画板上的圆角图形，刀路不再变成直角（r134）

- **现象**：画板里画的是圆角矩形，生成的刀路预览和 G-code 却是直角。圆角菱形、弯曲的直线和箭头、折角箭头同样被拉直。
- **根因与修复**：`sketch.rs` 转刀路时没读元素的 `roundness`，圆角一律按直角处理。现在按画板 Excalidraw 0.18 的同款曲线换算，拆成折线的误差不超过 0.05 画板单位；描边、填充和切割共用同一圈。重复点先合并，免得多切一个小圈；坐标溢出或曲线点数超过 40 万时报错。直角图形、手绘笔画、接口、默认值和发送门禁不变。已生成的旧刀路要重新生成。
- **验证**：laser-api 测试 577/577、clippy 通过；新增 `rounded_rectangles_and_diamonds_keep_canvas_corners`、`rounded_lines_and_arrows_follow_canvas_curves`、`degenerate_curves_never_reach_the_toolpath`。未实机出光（`unverified`）。
- **关联**：`crates/laser-api/src/sketch.rs`、r134。

### 快捷方案没套用成功不再报成功，AI 生图弹窗不再盖住别的页面，换地址后旧密钥会清空（n249、r133）

- **现象**：首次点「免费朗读」快捷方案，新建 Edge 朗读后绑定撞上版本冲突，界面仍报成功，来源也改了。画板「AI 生图」弹窗开着时切页，弹窗盖住别的页面。新建供应商填好密钥再换地址，旧密钥会发到新地址。
- **根因与修复**：快捷方案一直用点击时的旧版本号，也不看每步结果；现在每步用最新版本，失败就停、不改来源，写明已保存和没做的，再点一次接着做、不重复新建。弹窗挂在 `body` 上，没跟着画板隐藏；现在离开时一起隐藏，回来恢复原样，生成不中断。发送确认框例外：离开画板就关闭，「已移动材料或原点」的勾选作废，回来要重新确认。换到别的源站就清空密钥并提示重填，只改路径或斜杠不清。接口、默认值与安全门禁不变。
- **验证**：新增 `ai-config-honesty.browser.mjs`、`draw-overlay-visibility.browser.mjs`，`draw-ai-generate.browser.mjs` 加切页与生成中切页，`usability-layout.browser.mjs` 加离开后发送确认作废，均修前失败、修后通过；`verify.mjs --finish` 全绿。全部用假账本和假语音服务，真实账号、桌面实机与 Windows 未测（`unverified`）。
- **关联**：`SchemeCardsSection.jsx::runQuickPreset`、`InlineSlotConfigurator.jsx`、`AiGenerateModal.jsx`、`DrawPage.jsx`、`AppDialog.jsx`、`ObsidianSelectHost.jsx`、`06-shell.css`、n249、r133。

### 模型配置改成先选供应商再看地址、密钥和模型，「使用这个模型」一次点击就生效（n249、r133）

- **现象**：语音识别选好云端模型后，第一次点击只保存并收起列表，实际仍用本地；再点「使用云端模型」，语音服务重启失败时按钮旁没有提示，几秒后还显示成“正在用”。地址和完整密钥在界面上看不到。
- **根因与修复**：8 个槽位共用两层界面：列表里直接选实际用哪家，进某家后依次是地址、密钥、模型；视觉的自动、本地与对话模型也在列表里。确认一次完成保存和切换，前后都核对目标，失败写明原因并可重试。各处状态共用一个判断，后端说用不了、同步失败或服务停着时不写“正在用”；旧响应不再盖掉新设置。行为变更：新增仅桌面可用的 `POST /api/ai/providers/{id}/key/reveal`，点眼睛才读取完整密钥，不进过程记录与日志，离开页面、收进托盘即清除；快照、MCP 与远程端仍无明文。换地址源站必须重填密钥并重新确认，备用模型的出网许可不沿用。旧页签、视觉来源下拉和「保存为云端模型」已删除。
- **验证**：`verify.mjs --finish` 全绿：clippy、nextest **2,671/2,671**、脚本 **186/186**、前端单测 **844/844**、浏览器 **31/31**、E2E、快更。新增 `ai-provider-list.browser.mjs` 7 个用例、`ai-source-switch.browser.mjs` 26 个用例（密钥草稿与明文清除、地址重新确认、状态一致、切换与重试核对目标、视觉来源；修前全部失败）和 `key_reveal_is_desktop_only_no_store_and_never_leaks_elsewhere`。全部用假密钥和假语音服务，真实账号、真实小智与 Windows 未测（`unverified`）。
- **关联**：`provider_registry/storage.rs::reveal_provider_api_key`、`ai_providers.rs`、`components/ai/{InlineSlotConfigurator,SlotProviderList,ProviderAddressRow,RevealableKey}.jsx`、`voice-builtin/{sourceSwitch.js,BuiltinModelGroup.jsx}`、`VoiceVisionCard.jsx`、`slotSourceState.js`、`slotModelMemory.js`、n249、r133。

### Deepgram 同一把密钥可做英文朗读，新增 ElevenLabs 合成、AssemblyAI 识别、Exa 与 Keenable 搜索（n248）

- **现象**：Deepgram 密钥只能做识别；手里有 ElevenLabs、AssemblyAI、Exa、Keenable 密钥也没处填。
- **根因与修复**：四家都按官方原生接口直连，不走 OpenAI 兼容中转。Deepgram 识别与合成共用一个账号和密钥范围，合成只有英文音色。ElevenLabs 只在合成页，点「刷新音色」才读音色列表。AssemblyAI 只在识别页，走官方中文流式接口。Exa、Keenable 地址写死官方源，密钥各存各的，默认仍是 Tavily。新增协议 `elevenlabs`、`assemblyai`；每个请求只带一种鉴权头，不自动付费探测，在用的绑定不变。
- **验证**：`verify.mjs --finish` 一次全绿（**193.9s**：clippy/nextest **2,666/2,666**/脚本 **186/186**/前端单测 **840/840**/浏览器 **27/27**/E2E/快更，签后 `moss-desktop` SHA-256 `e9662dd5…`）；此前两次因家居 TLS 夹具满载握手超时失败，已把夹具预热时限放宽到 10 秒，断言未动。真实密钥实测（脱敏）：Deepgram 念英文再识别，逐字一致；ElevenLabs 念中文由 Deepgram 听回，AssemblyAI 3 个模型听 Fish `s3-pro-free` 的中文，均正确；Exa、Keenable 都搜到正确答案；桌面界面各页选项正确。真实小智与 Windows 未测（`unverified`）。
- **关联**：`moss-ai-protocol/src/{catalog,registry,url}.rs`、`moss-voice-providers/src/{deepgram,elevenlabs,assemblyai,pcm_stream}.rs`、`moss-voice-server/src/plugins/{exa,keenable}.rs`、`builtin/{registry_bridge,slot_probe,models}.rs`、`aiCatalog.js`、`ElevenLabsVoiceField.jsx`、`VoicePluginsCard.jsx`、n248。

### 切换运行方式与试跑提示改用现在的按钮名，卡内小格圆角统一为 8px（n247、r132）

- **现象**：切换确认框仍写“语音链路”，试跑失败提示仍指向已改名的「录真话测」。部分选项和列表小格用 12px 圆角，比外层 8px 面板还圆。摄像头「保存」没写保存什么。
- **根因与修复**：前两批只改了前端。现在后端提示直接写「运行方式」「试跑整个流程」「其他测试 → 用麦克风试跑」，前端的旧名替换删除。运行方式、对话流程、厂商、唤醒词等 18 处小格、选项与折叠按钮改用 `--ob-radius-control`。按钮改为「保存图片」「保存到材料库」「使用中…」。接口字段、错误码、安全门禁与审批未改，0 新增 `backdrop-filter`。
- **验证**：`verify.mjs --finish` 一次全绿（**244.0s**：clippy/nextest **2,642/2,642**/脚本 **186/186**/ESLint 0 错/前端单测 **840/840**/浏览器 **27/27**（92.2s）/构建 2.5s/快更 28.3s，签后 `moss-desktop` SHA-256 `ea3d82be…`）。真实小智、摄像头与 Windows 界面未测（`unverified`）。
- **关联**：`center.rs::mode_changes`、`chain_test.rs`、`builtin/models.rs`、`pipelineTest.js`、`SchemeCardsSection.jsx`、`CameraPage.jsx`、`useLaserMachineCalibration.js`、`frontend/src/styles/`。

### 全站说明、正文和圆角收成两套令牌（r132）

- **现象**：说明文字从 10px 到 11.5px 不等，还夹着 12.5、13.5、14.5 半像素。卡片、弹窗、按钮和输入框的圆角从 5px 散到 22px，同一类控件对不齐。
- **根因与修复**：基础样式增加 12/13/14 字号和卡片 12、控件 8 的圆角令牌，18 个样式分片与 JSX 内联字号按语义收口。标准按钮、输入框、下拉框改为正文 14px、圆角 8px，框高和内边距不动。胶囊、正圆、2–4px 细轨和小勾选框保留，大于 14px 的标题和指标保留。静态门禁拦住半像素、小于 12px 的可读文字和中间圆角。未改 Rust 与业务逻辑，没有新增背景模糊。
- **验证**：`verify.mjs --finish` 一次全绿（**120.3s**：分层/目录/规范/脚本 **186/186**/ESLint 0 错/前端单测 **840/840**（含字号圆角门禁 4/4、渲染预算 10/10、下拉框正文 14px）/浏览器 **27/27**/构建 2.6s/快更 28.9s，签后 `moss-desktop` SHA-256 `8300ce25…`）；独立审稿 R2 签收（0 Blocker/0 Major）。Windows 界面未测（`unverified`）。
- **关联**：`frontend/src/styles/01-base.css`、`frontend/src/styles/*.css`、`frontend/tests/designTokens.test.mjs`、`frontend/tests/uiModalAndScrollFixes.test.mjs`、`docs/developer/frontend-behavior.md`、r132。

### 语音中心顶栏固定一行，模型页去掉套框，按钮写明具体动作（n247、r131）

- **现象**：语音中心顶部叠着链路卡、状态胶囊、黄条和引导，首屏被占满。“链路”一词指两件事；「使用推荐配置」不说明换什么就直接改。设备行在测试时间窗到期或刷新失败后仍写「物理动作已锁定」。
- **根因与修复**：① 顶栏在任何状态、任何标签都只有一行；严格模式未开启时按钮标黄，二次确认不变。引导与设备提示移到「服务」页，配好后消失。MOSS 状态卡独立成卡，手动展开状态记在本机。② 名称改为「运行方式」与「对话流程（5 步）」，数据与接口键不变。③「换成推荐模型」先列出要换的环节与模型，确认后才写；「试跑整个流程」为唯一主按钮。④ 内嵌配置只留分组外框。⑤ 按钮统一为保存 / 使用 / 发送 / 推送 + 对象；雕刻、走边框、急停、审批文字未改。⑥ 设备行改说「测试状态待确认」；结束测试后旧轮询不再写回「已锁定」。⑦ 全局对话框打开时急停仍可直接点到，按下即放弃该对话框。⑧「换成推荐模型」区分待下载、缺推理组件与接管中，写入前按最新状态重算。⑨ Esc 先关菜单，不清待确认的模型。未改 Rust，0 新增 `backdrop-filter`。
- **验证**：`verify.mjs --finish` 一次全绿（**119.5s**：分层/目录/规范/脚本 **186/186**/ESLint 0 错/前端单测 **824/824**（含渲染预算 10/10）/浏览器 **27/27**（77.8s，覆盖顶栏全状态全标签单行、状态卡展开记忆、推荐确认重算与取消不写、设备行到期/失败改口与旧轮询乱序、三档视口菜单与确认框急停穿透触发、菜单 Esc 保草稿）/构建 2.5s/快更 27.4s，签后 `moss-desktop` SHA-256 `f99a5914…`）；Grok R2 签收（0/0/0）。真实小智、雕刻机与 Windows 界面未测（`unverified`）。
- **关联**：`VoicePage.jsx`、`MossVoiceTwin.jsx`、`BuiltinServicePanel.jsx`、`BuiltinModelGroups.jsx`、`BuiltinDevicesPanel.jsx`、`InlineSlotConfigurator.jsx`、`voiceDeviceHint`、`voiceTopbarTodo`、`deviceBenchBadge`、`DialogEstop.jsx`、`useMenuEscape.js`、`useBuiltinStatus.js`、`recommendedModelPlan`。

### 工作台布局默认锁定、画板提示合成一行、AI 测试分组去掉双层边框（r130）

- **现象**：工作台卡片默认可拖，点标题容易误拖；手动拉高的卡片刷新后又变回自动高度。画板顶部叠着三行提示。AI 中心「AI 测试与验收」里又套一层边框和标题。
- **根因与修复**：① 工作台每次进入都重新锁定，位置、大小与手动高度（新增存储字段 `manualHeights`，旧记录兼容）照旧恢复；拖到一半重新锁定或窗口失焦会放弃本次操作；松手后只忽略原卡片标题上的那一次点击，拖拽与重锁后不再吞掉急停点击事件；收起状态存盘后反复刷新，下方卡片不再上移。锁定开关直接放顶栏，急停固定在首行，其余胶囊放不下时自行换行，精简顶栏同样如此。② 画板状态、操作提示、同步告警合成一行；窄屏抽屉占满时告警改在抽屉顶部显示。③ 联调内容平铺，摘要显示在外层组头；测试时间窗到期或刷新失败后不再显示「物理动作已锁定」，改为「测试状态待确认」。④ 录音台在麦克风初始化途中收起也立即释放。未改 Rust、发送与急停逻辑，0 新增 `backdrop-filter`。
- **验证**：`verify.mjs --finish` 一次全绿（**117.8s**：分层/目录/规范/脚本 **186/186**/ESLint 0 错/前端单测 **824/824**（渲染预算 10/10）/浏览器 **27/27**（74.3s，覆盖 375～1600px 与 901～1024px 精简顶栏急停护栏、拖拽重锁与失焦不落盘且不吞急停点击、手动宽高与三次折叠存盘零漂移、窄屏画板抽屉同步告警、测试窗过期/失败改口与警告色、麦克风初始化回收）/构建 2.6s/快更 29.5s，签后 `moss-desktop` SHA-256 `e45ccfc5…`）。Windows 桌面端与真机未测（`unverified`）。
- **关联**：`WorkbenchCanvas.jsx`、`workbenchLayout.js`、`Navbar.jsx`、`DrawFloatingToolbar.jsx`、`DrawDrawer.jsx`、`drawToolHints.js`、`AiBenchAssistantCard.jsx`、`BenchRecordingsSection.jsx`、`useBuiltinStatus.js`、`aiBench.js`、`AiCenterPage.jsx`、`06-shell.css`、`09-voice-center.css`、`15-workbench-draw-lab.css`。

### 接入 Deepgram 语音识别与 Fish Audio 语音合成，修复合成失败无提示与启动重复合成（n246）

- **现象**：Deepgram、Fish Audio 的密钥填进 MOSS 后测模型一律 404，两家用的不是 OpenAI 格式。合成整轮失败时小智不出声也没有提示。每次启动都用云端重新合成约 28 句固定话术，白耗额度。
- **根因与修复**：① 新增 `deepgram`（仅识别，边说边传）与 `fish_audio`（仅合成，边生成边播）两个协议，只准连官方源站，不自动发付费探测；Fish 会把未知模型名按付费 `s3-pro` 扣费，模型名走白名单，保存与发送前都拦。② 整轮没合成出声音时，屏幕写明原因并保留回答原文，提示语有缓存时先念出来，不额外请求合成。③ 云端合成的固定话术存 `<runtime_root>/cache/voice-phrases/`，换厂商、模型、音色或语速自动重合成；不存对话内容。激光发送、急停与审批门禁未改。
- **验证**：`verify.mjs --finish` 全绿（266.1s：nextest 2,642/2,642、前端单测 824/824、浏览器 27/27、E2E 41/41、快更，签后 `moss-desktop` SHA-256 `9098bb27…`）。真实 Deepgram + Fish Audio 整轮（模拟设备、大模型替身）`live_deepgram_fish_full_turn` 通过，说完约 2 秒出声，失效密钥显示「合成密钥无效」。真机小智与真实大模型未测（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/{deepgram,fish}.rs`、`crates/moss-ai-protocol/src/{catalog,registry,url}.rs`、`crates/moss-voice-server/src/{conversation/speech_store,session/turn}.rs`、`crates/moss-voice-host/src/builtin/{registry_bridge,slot_probe}.rs`、`frontend/src/{aiCatalog,aiProviders}.js`、n246。

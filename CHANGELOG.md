# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 上一次 CI 变红后，下一次推送不再跳过没修好的部分

- **现象**：CI 只按本次推送的改动选测。上一次变红、这一次只改别处时，失败的检查会被跳过而显示全绿，发版检查也会放行。
- **根因与修复**：选测基准由“上一个提交”改为“main 最近一次通过的提交”，变红的范围会一直重跑到通过。查不到通过记录、接口报错或基准不是祖先时跑全量。`changes` 任务为此增加只读的 `actions: read`；PR 选测不变。
- **验证**：新增 1 项场景测试，用临时仓库和模拟接口覆盖变红后只改文档、正常推送、无记录、接口报错和重跑旧提交。未在 GitHub 实跑。
- **关联**：`scripts/ci-changes.mjs::lastGreenCommit`、`.github/workflows/ci.yml`。

### 局域网和 USB 摄像头看图后不再留存原图

- **现象**：小智用局域网或外置 USB 摄像头看图后，整张原图一直留在内存，但没有任何界面读取它。
- **根因与修复**：原图本为桌面预览而存，预览从未接上。删除主机展示帧的写入、读取与清理整条链路，原图随本次识图结束释放（n271，用户确认）。**隐私影响**：留存减少；小智自带摄像头预览、对话留图小图、看图授权与零落盘规则不变。
- **验证**：`verify.mjs --affected` 通过，改动 crate 完整单测与 clippy 通过。Windows 分支待 CI，未连接真实摄像头。
- **关联**：`crates/moss-voice-server/src/vision.rs::CameraPreviewStore`、`crates/moss-voice-host/src/builtin/{vision,lifecycle}.rs`、`docs/developer/safety/camera.md`。

### 清理没有任何调用的 Rust 与前端代码

- **现象**：多个 crate 留有 41 项只有定义、没有调用的公开函数和常量，前端另有 3 处，编译器和 lint 都不提示。
- **根因与修复**：`pub` 项不报 `dead_code`。逐项核对引用和历史后删除，并清掉连带失去用途的函数、导入与测试断言；文件大小基线同步收紧。默认值、契约、安全门禁与运行行为不变。
- **验证**：改动 crate 2450 个测试与 clippy 通过，前端 967 项单测和全部浏览器测试通过；Windows / Android 分支待 CI。
- **关联**：`laser-*`、`moss-ai-protocol`、`moss-voice*`、`moss-xiaozhi-*`、`materialPayloads.js`、`scripts/file-size-baseline.json`。

### 后台打包改为等全量 CI 通过后再开始

- **现象**：推送后打包与全量 CI 同时占用 macOS 机器，测试分片要排队；CI 变红的提交也照样打包。
- **根因与修复**：`prebuild-release.yml` 先用 `release-prebuilt.mjs wait-ci` 等同一提交的 `ci.yml` 有结论，通过才编译，没通过就跳过。安装包会比原来晚约 10 分钟就绪；包与提交的对应关系、发版核验规则不变。
- **验证**：新增 1 项等待场景测试，并更新权限断言：只读令牌只给等待任务，编译任务拿不到。未在 GitHub 实跑。
- **关联**：`.github/workflows/prebuild-release.yml`、`scripts/release-prebuilt.mjs::waitForCi`。

### 供应商列表没读完时，快捷方案不再误报缺密钥

- **现象**：刚打开页面就点「一键套用方案」，会提示“还缺云端大模型密钥”，列表读到后提示也不消失。云端浏览器测试因此偶发失败。
- **根因与修复**：供应商账本未到时被当成“没有供应商”。首次读到之前按钮显示“读取配置…”且不能点，读取失败时恢复可点。套用步骤、默认值与密钥处理不变。
- **验证**：新增 1 项浏览器回归，卡住账本接口时修前误报、修后正常套用。
- **关联**：`useVoiceSchemes.js::registryPending`、`SchemeCardsSection.jsx`、`ai-config-honesty.browser.mjs`。

### 全量 CI 没通过时不能打标签发版

- **现象**：发版只检查安装包是否打好，全量 CI 变红的提交也能打标签发布。
- **根因与修复**：新增 `release-prebuilt.mjs check-ci`，核对同一提交在 main 上的 `ci.yml` 已成功。`release-tag.ps1` 没通过就不打标签，`-AllowSourceBuild` 也不能跳过；直接推标签时，`release.yml` 在编译和签名前停止。**行为变更**：CI 仍在跑或失败时不能发版，在 Actions 手动重发旧标签不受限制。
- **验证**：新增 1 项门禁测试，并在 PowerShell 7.4 下实跑打标签脚本场景。标签流程未在 GitHub 实跑。
- **关联**：`scripts/release-prebuilt.mjs::ciProblems`、`scripts/release-tag.ps1`、`.github/workflows/release.yml`。

### 修正急停尾音、停用凭据与背压急停三项云端误报

- **现象**：main 全量 CI 偶发三项失败：背压急停超 15 毫秒、同音“急停”执行两次、停用供应商后旧凭据多一次请求。
- **根因与修复**：均为测试竞态。尾音晚到成了新的一句话；启动预合成的在途请求被算到停用之后；急停计时与其他用例抢 CPU。改为按事件放行、等预合成收尾，并直接核对在途行未写完。产品行为与急停时限不变。
- **验证**：`verify.mjs --affected` 通过，4 个 crate 共 1769 项；冻结压测下急停尾音用例由 30/300 失败降为 0/300。新增 1 项预合成途中停用的吊销回归。Windows 未验证，未连接真实设备。
- **关联**：`prewarm_revoke_tests.rs`、`FakeGrbl::wait_entered_backpressure`、`FastTools::hold`、`.config/nextest.toml`。

### 发版改为提前打包，打标签后只核验、签名、发布

- **现象**：打 `v*` 标签后才开始编译，v0.7.0 从打标签到发布用了 27.6 分钟。重发时旧资产会残留，用错更新私钥也照样发布。
- **根因与修复**：main 推送后由 `prebuild-release.yml` 提前编好三端未签名包，取代 `warm-release.yml`。标签只复用提交与版本都相同的包，缺失时从源码编译，校验和不符时停止。更新签名用内置公钥验证，核对标签后才公开。**行为变更**：标签必须等于 `tauri.conf.json` 版本；`release-tag.ps1` 不再自动加补丁号，预打包未就绪时默认不打标签，发版后用 `-BumpNext` 提升版本；重发已公开版本时会暂时隐藏。
- **验证**：脚本测试、静态门禁与 actionlint 通过，一次性密钥真实签名与验签通过。GitHub 预打包、正式密钥签名和发布耗时未实跑。
- **关联**：`{prebuild-release,build-release,release}.yml`、`scripts/{release-prebuilt,publish-release,bump-version}.mjs`、`sign-release-assets.sh`、`release-tag.ps1`。

### CI 失败后可只在出问题的平台快速复验，全量检查同时提速

- **现象**：CI 失败后每次修复都要重跑 8～17 分钟全量才知道结果，时序类用例还会轮流失败；Actions 缓存 11.9 GB，超过 10 GB 配额。
- **根因与修复**：新增 `scripts/ci-fix.mjs` 与 `ci-fix.yml`，读取失败用例后在本机和对应平台重复跑，固定不重试。测试归档不再等前端构建；分片由 `hash` 改为 `slice`，6 个独占长测试由 3/2/1 变为 2/2/2。Android Debug 不再缓存 Rust 依赖，`cache-prune` 只删 main 上同组旧缓存。main 的检查项不减。
- **验证**：脚本测试与 actionlint 通过；用运行 `52739434709` 核对用例提取，本机复验 61 秒。工作流、缓存删除和分片耗时未在 GitHub 实跑。
- **关联**：`scripts/{ci-fix,ci-fix-plan,ci-cache-prune,github-annotations}.mjs`、`.github/workflows/{ci,ci-fix,rust-archive,rust-tests}.yml`。

### 根治抢不到 CPU 就失败的测试，改等明确事件与受控时钟

- **现象**：macOS 3 核云机抢不到 CPU 时，播放节奏、续说、在线探测等测试轮流变红，修好一个又冒出另一个。
- **根因与修复**：测试用真实时钟量间隔、靠固定毫秒数赌先后，部分夹具自身有竞态。改用可暂停时钟、按事件放行、长语音分批上传，并修正假激光机、下载慢源与进程回收夹具。产品行为、默认值与急停时限不变。
- **验证**：`fast_synthesis_plays_without_a_single_gap_on_the_device` 在进程冻结压测下由 10/20 失败降为 0/20，测试总数不变。Windows 未验证，未连接真实设备。
- **关联**：`tests/clocked.rs::ClockedDevice`、`Round::Held`、`hold_timeout_until`、`stop_accept_loop`、`serve_slow_until_dropped`。

### 清理全仓废弃文件、冗余 crate 依赖与被新架构取代的前端死代码

- **现象**：仓库残留 15 个零引用旧文件与未用图标字体、7 处单 crate 冗余依赖，以及 `sections.js` 等 14 个前端模块中被新架构取代的 ~1,800 行旧代码与对应旧单测。
- **根因与修复**：删除旧版视觉基线、未用字体图标、过期配置与兼容转发壳，收紧 `parse.rs::words` 为 `#[cfg(test)]`，移除 7 处未用 `Cargo.toml` 依赖、前端死代码与脚本白名单残留，同步更新文档与文件大小基线。行为、默认值、契约与安全门禁均不变。
- **验证**：`verify.mjs --finish --serial` 前 15 项全绿（5 项静态门禁、脚本单测 362 项、全工作区 clippy/test、前端 lint/967 单测/build、62 项浏览器测试、41 项回环 E2E），`pwsh` 补跑 `quick-update-desktop.ps1` 构建 release `moss-desktop.exe` 通过；未连接实机硬件。
- **关联**：`frontend/src/voiceState/{sections,jev,schemeCards}.js`、`frontend/src/{shared,features}/`、`crates/{laser-core,laser-host,laser-mcp,laser-tools,moss-voice-host}/Cargo.toml`、`scripts/check-protocol-catalog.mjs`。

### 急停重连等串口真正关闭，开刻测试等急停结果框关闭

- **现象**：旧连接析构期间重开串口会报占用。开刻测试偶尔在急停回执弹出前继续，导致遮罩拦截下一次点击。
- **根因与修复**：串口读写和裸急停句柄关闭后才释放标记，沿用 3 秒上限和原重连次数。浏览器用例控制模拟回执顺序，分别核验确认作废和结果框关闭。
- **验证**：新增 1 项串口释放时序回归，覆盖外层引用先归零的情况。同步验证原串口重连和 make-sheet 浏览器场景，未连接真实设备。
- **关联**：`DeadLinks`、`SerialGrbl`、`frontend/tests/make-sheet.browser.mjs`。

### Rust 分片按依赖选测，macOS 发布提前缓存双架构依赖

- **现象**：改一个 Rust 包也要执行无关包的测试，macOS 标签构建缺少独立的发布缓存。
- **根因与修复**：推送独立排队，按 Cargo 反向依赖选测，保留设备测试和全量入口。main 单独预热双架构。私有仓库可选专用机，公开仓库继续用托管机。
- **验证**：新增 5 项回归，覆盖依赖传递、全量回退、分片参数、专用机限制和预热边界。未部署专用机或发布新版本。
- **关联**：`scripts/ci-changes.mjs`、`ci.yml`、`rust-tests.yml`、`warm-release.yml`。

### CI 并行构建两种 Android APK，浏览器测试改用预装依赖的镜像

- **现象**：Android Debug 和 Release 串行占用 475 秒，个别浏览器分片仅安装系统依赖就花了 14 分钟。
- **根因与修复**：两种 APK 分机并行构建，仍只上传 Debug，Gradle 缓存按构建配置复用。8 个浏览器分片使用与锁文件一致的 Playwright 官方镜像。
- **验证**：新增 2 项契约测试，覆盖镜像版本、Android 矩阵、上传边界和 Gradle 缓存键。全量 CI 从 24 项增至 25 项，提速以同轮 GitHub Actions 实测为准。
- **关联**：`.github/workflows/ci.yml`、`.github/workflows/release.yml`、`scripts/tests/release-gates.test.mjs`。

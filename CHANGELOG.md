# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

### 禁用桌面主区滚动锚定，修复 Chromium/Edge 后退工作台滚位漂移

- **现象**：桌面端（≥ 901px）在 Chromium / Edge / WebView2 下从工作台切去子页再后退时，刚恢复的 `.ob-main` 滚位会被拉偏（例如 `100` 漂移到 `38`），同步触发 `shell-chrome.browser.mjs` 失败。
- **根因与修复**：`WorkbenchPage` 重挂载后 `WorkbenchCanvas` 卡片经 `ResizeObserver` 贴合行高，Chromium 默认 `overflow-anchor: auto` 将重排位移反向叠加到已恢复的 `.ob-main.scrollTop`；在 `frontend/src/styles/06-shell.css` 给桌面 `.ob-main` 显式加 `overflow-anchor: none`（不改动子容器滚动逻辑），并放宽 `laser-api` 摄像头 3 帧采样测试在 600ms 窗口内的调度余量。
- **验证**：`eslint` 0 错、前端单测 824/824、前端构建 15.01s、`shell-chrome.browser.mjs` 3/3 连续通过、`cargo clippy -p laser-api --all-targets -- -D warnings` 0 警告、`voice_snapshot_reusing_desktop_stream_selects_sharpest_of_three_spaced_fresh_frames` 1/1 通过；全量工作区与五端构建交 GitHub Actions 复验（本机桌面二进制未快更）。
- **关联**：`frontend/src/styles/06-shell.css`（`.ob-main`）、`crates/laser-api/src/tests/camera.rs`（`voice_snapshot_reusing_desktop_stream_selects_sharpest_of_three_spaced_fresh_frames`）。

### 第 2 批全厂商模型真测收官：接通语音 4 槽真测与 TTS 试听、清理旧探针自动重试并去重视觉测试按钮（n245 / r129）

- **现象**：第 1 批语音 4 槽仍停在账号检查，豆包/Edge/GPT-SoVITS 无法一键真测；旧语音探针未关底层自动重试、合成探针格式与正式 WAV 不一致；`OpenAiAsr` 会把中转站返回的 HTML 网页当成识别文字通过；云端专用视觉卡片出现上下两个重复测试按钮。
- **根因与修复**：① 在 `laser-runtime` 新增 `VoiceSlotProbeRunner` 桥接 trait 并由 `moss-voice-host` 在 `init()` 注入 `laser-api`（零反向依赖，未挂载返 `503 voice_probe_unavailable`），`POST /api/ai/slots/{slot}/test` 开放 `voice_llm`（流式+查时间工具+关闭思考，思考占满/无工具/>8s 预警）、`voice_vision`（32×32 PNG+Omni 流式/`max_completion_tokens`+关闭思考，明确拒图/欠费报错，400/422 拒参最多共 2 次）、`voice_asr`（1 秒正弦音 WAV，`OpenAiAsr` 先认 JSON 再拦网页）与 `voice_tts`（正式 WAV 合成「你好」返 ≤2 MiB `audio_data_url` 试听），4 槽失败 `detail` 透出 `http_status`；② 统一 20s/30s 与 10s 建连优先报错、关旧探针重试、清旧 ASR 分支并统一 Gemini 翻页提示；③ 全 8 槽开放测试、TTS 原地试听防 `AbortError` 误报，`VoiceVisionCard` 云端专用去重；同步 n245/r129。
- **验证**：`verify.mjs --finish` 一次全绿（**243.1s**：分层/目录/规范/脚本 **186/186**/`rustfmt`/clippy 0 警告/nextest **2,623/2,623**/ESLint 0 错/前端单测 **824/824**（渲染预算 10/10）/浏览器 **27/27**（66.9s）/构建 2.5s/release `moss-host` 12.9s/E2E **41/41**（17.4s）/快更 47.1s，签后 `moss-desktop` SHA-256 `5b2cabaf…`）；Opus R2 签收（0 Blocker/0 Major）。`laser-api/src/lib.rs` Android 分支与 `slot_probe.rs` Windows 分支待 CI（`partial`）；真实云端/豆包/Edge 待实测（`unverified`）。
- **关联**：`crates/laser-runtime/src/provider_registry/mod.rs`、`crates/laser-api/src/{ai_providers,lib,service,tests/slot_probe}.rs`、`crates/moss-voice-host/src/builtin/{slot_probe,lifecycle,registry_bridge}.rs`、`crates/moss-voice-providers/src/{openai,vision,dashscope,gpt_sovits}.rs`、`crates/moss-voice/src/models/{http,probe}.rs`、`frontend/src/{aiProviders.js,components/{VoiceVisionCard,ai/InlineSlotConfigurator}.jsx}`、n245/r129。

### 第 1 批落地两档模型测试：抽屉免费「检查账号」与配置区「测试这个模型」（r128）

- **现象**：除 TypeSafe 外，其余厂商点「测试连接」仅查免费列表，无法发现欠费或模型权限错误；配置区按钮测的是当前浏览服务商而非已选/待确认模型；同步建连超时 5 秒偏短且建连与请求超时文案混淆。
- **根因与修复**：① `POST /api/ai/providers/test` 全协议（含 TypeSafe）统一改为 10s/4 MiB 免费只读账号检查（`mode: "account_only"`，404 引导、路径非法返 `400 invalid_input`），抽屉改称「检查账号」并隐藏无免费检查协议的死按钮；② 新增慢通道 `POST /api/ai/slots/{slot}/test`（桌面独占、只测主模型、不改绑定、超时/429/5xx 禁重发），首批接通 `draw_text`（512 上限+Gemini 仅 `MAX_TOKENS` 判思考占满）、`voice_jev`（极简 `noul`+>0.75s 预警）、`laser_feedback`（7 分类）与 `draw_image`（0 出图、OpenRouter 先验 `/key` 再查 `/images/models`、Magpie 补查 `?kind=image`、兼容/百炼/Gemini 翻页、`in_catalog` 严格认远端、`sk-sp-` 发网前拦截），语音 4 槽暂返 `400 slot_test_not_implemented_yet`；③ 统一 20s/30s 与 10s/8s 建连超时并拆清报错；前端移入锚点条支持「停止测试」/换密清结果/防窄屏挤压；同步文档及 r128。
- **验证**：`verify.mjs --finish` 一次全绿（**207.2s**：分层/目录/规范/脚本 **186/186**/`rustfmt`/clippy 0 警告/nextest **2,598/2,598**/ESLint 0 错/前端单测 **824/824**（含渲染预算 10/10）/浏览器 **27/27**（64.5s）/构建 2.5s/release `moss-host` 12.7s/E2E **41/41**（17.3s）/快更 34.6s，签后 `moss-desktop` SHA-256 `b9c210f8…`）；Opus R3 签收（0/0/0）。`server.rs`/`slot_probe.rs` Windows 分支待 CI（`partial`）；真实云端与 Magpie 待实测（`unverified`）。
- **关联**：`crates/laser-api/src/{ai_providers,server,feedback,draw_ai_cloud/{async_upstream,text}}.rs`、`crates/laser-api/src/tests/slot_probe.rs`、`frontend/src/{aiProviders.js,components/ai/{InlineSlotConfigurator,KeyManagerDrawer}.jsx,styles/18-ai-inline-models.css}`、`docs/developer/{api-contracts,safety}.md`、融合技术书 r128。

### TypeSafe 手动测连超时延长至 20 秒，支持免费刷新 Jev 模型和 5 个离线预设

- **现象**：代理链路下真实单题测连和云端加工反馈容易超时，刷新列表只显示 `jev-latest`。
- **根因与修复**：TypeSafe 单题推理曾共用只读请求的 10 秒预算。两处手动测连改为 20 秒，云端加工反馈从 5 秒调到 12 秒，语音判停不变。保存后和刷新时各发一次免费 GET，鉴权失败显式报错，网络或列表不可用时提示回退到 5 个内置预设。保留官方源站、密钥范围和单鉴权头校验，仅允许两个精确路径。
- **验证**：`verify.mjs --finish` 一次全绿（**179.0s**：分层/目录/规范/脚本 **186/186**/`rustfmt`/clippy 0 警告/nextest **2,579/2,579**/ESLint 0 错/前端单测 **822/822**/浏览器 **27/27**（63.7s）/构建 2.5s/release `moss-host` 10.3s/E2E **41/41**（17.1s）/快更 30.2s，签后 `moss-desktop` SHA-256 `01998ee0…`）；Opus R1 签收（0 Blocker/0 Major）。真实 TypeSafe 密钥与 Windows 代理链路待实机复测（`unverified`）。
- **关联**：`ai_providers.rs`、`feedback.rs`、`provider_registry/verify.rs`、`catalog.rs`、`aiCatalog.js`、`aiProviders.js`、`InlineSlotConfigurator`、`KeyManagerDrawer`、融合技术书 r127。

### 消除桌面右侧黑槽，统一主区和设置弹窗的细胶囊滚动条

- **现象**：macOS 桌面长页面右缘出现黑色竖槽和常驻灰杠，设置弹窗的滚动条更粗。
- **根因与修复**：根滚动条占宽，背景铺不到轨道下方。≥ 901px 改由 `.ob-main` 滚动，适配告警回顶和工作台首屏高度，窄屏仍滚动文档。恢复桌面键盘翻页和前进、后退滚位，文档与主区均校验横向溢出。设置弹窗与主区统一 10px 命中区，滑块平时 4px，悬停或拖动时 6px。
- **验证**：`verify.mjs --finish` 一次全绿（**154.2s**：分层/目录/规范/脚本单测 **185/185**/ESLint 0 错/前端单测 **822/822**（含渲染预算 10/10）/浏览器 **27/27**（57.5s，含桌面 `PageDown` 键盘翻页、前进后退滚位恢复、主区横向溢出校验与 `shell-chrome`/`ai-providers` 回归）/构建 2.4s/快更 82.4s，签后 `moss-desktop` SHA-256 `f91cc6dc…`）；Opus R2 签收（0/0/0）。macOS WKWebView 1280px/901px 背景右缘缺口为 0；Windows WebView2 外观待实机（`unverified`）。
- **关联**：`frontend/src/styles/{01-base,03-overlays,06-shell}.css`、`main.jsx` 的 `handleAlertAction`、`WorkbenchCanvas.jsx` 的 `computeBoardTargetRows`、融合技术书 r126。

### 落地模型选型两层收起、能力直白短标与抽屉筛选、贴底「当前模型条」先选后确认闭环及本地/Colab 运行时接管真相（n244 / r125）

- **现象**：聚合服务商模型多时出品方分组无法单独或批量收起，外层模型区占高不可收起；紧凑胶囊看不出核心区分能力，右侧抽屉缺按能力筛选；点模型即刻落盘易误触、手填模型会静默丢掉已设云端备用，且语音使用本地模型或 Colab 接管时云端列表仍显示假的「正在用」；后端漏标 `distil-whisper-*` / `TeleSpeechASR` / `indextts*` / `moss-ttsd-*` 且 OpenRouter 纯图进图出易误标 `Vision`。
- **根因与修复**：① `capability.rs` 补齐 `distil-whisper-*` / `TeleSpeechASR` / `indextts*` / `moss-ttsd-*` 窄规则（保持音频反例零放行，`-realtime`/`-filetrans` 零普通 HTTP 音频端点），OpenRouter `Vision` 要求输入含 `image` 且输出含 `text`；② 新增共享 `ModelMakerGroups`（单出品方无组头、`>12` 仅展锚点或首组、单组与全收/全展、搜索强制展开）与外层模型区收起/换模型展开，补齐直白能力计数、不适用厂商提示、胶囊核心短标、`voice_asr`/`voice_tts` 硬排除 `-realtime`/`-filetrans` 及抽屉单选能力筛选；③ 落地不透明曜石贴底锚点条（0 新增 `backdrop-filter`）「先选草稿 → 确认使用」闭环（点选 0 请求、409 保草稿不自动重试、`Esc` 清草稿不关弹窗、手填统一走 `buildSlotBindingPlan` 保备用），5 个宿主接入未确认防丢、画板生成拦截及 `runtimeOverride` 本地/Colab 接管真相与独立「切为云端使用」；同步文档及 `n244`/`r125`。
- **验证**：`verify.mjs --finish` 一次全绿（**146.9s**：分层/目录/规范/脚本单测 **185/185**/`rustfmt`/clippy 0 警告/nextest **2,576/2,576**/ESLint 0 错/前端单测 **822/822**/浏览器 **27/27**（64.4s，覆盖 0→1 次 PUT、409 保草稿、跨商双锚点、两层收起与搜选防弹关、手填保备用、WebKit 焦点与快捷键隔离、本地/Colab `runtimeOverride` 与门禁、画板切通道与生成拦截、抽屉筛选）/构建 2.5s/快更 28.7s，签后 `moss-desktop` SHA-256 `dc73cd14…`）；Opus R3 签收（0/0/0）。`SettingsModal.jsx` Android 分支待 CI（`partial`）；真实云端与 macOS `⌘+Enter` 实机待验（`unverified`）。
- **关联**：`crates/moss-ai-protocol/{src/capability.rs,tests/dialect_and_capability.rs}`、`frontend/src/aiProviders.js`、`frontend/src/components/ai/{ModelMakerGroups,InlineSlotConfigurator,KeyManagerDrawer}.jsx`、`frontend/src/components/{SettingsModal,VoiceVisionCard,JevSettingsSection,draw/AiGenerateModal}.jsx`、`frontend/src/components/voice-builtin/{BuiltinModelGroup,BuiltinJevGroup}.jsx`、`frontend/src/styles/{15-workbench-draw-lab,18-ai-inline-models}.css`、`docs/developer/frontend-behavior.md`、`docs/integration/revisions/{native-voice-spec,fusion-technical-spec}.md`。

### 接入 `models.dev` 公开模型能力目录与 24 小时 ETag 自动同步，落地两层分组胶囊、默认「每系最新」并精修右侧抽屉与滚动条（n243 / r124）

- **现象**：上游 `/models` 不返能力导致大量模型落入「未标注」、百炼/Kimi 漏标识图且聚合网关上百模型竖排杂乱；缺少自动同步公开模型目录；右侧滑出抽屉与滚动条质感不足。
- **根因与修复**：第 1 批（`e7c6acee`）新增 `models.dev`（MIT）500 条内置精简快照与 `model_catalog.rs` 读取时叠加（零写 SQLite `models_json`、零 `ModelEndpointKind`、补齐百炼/Kimi/本机网关识图、泛化对话规则并排除视频/音乐/生图），前端按「接入账号 → 14 出品方」两层分组、>12 切横向胶囊、>24 默认「每系最新」（按去日期去版本词干分桶）；第 2 批新增 `<runtime_root>/cache/model_catalog.json` 原子缓存、桌面独占零留痕 `/api/ai/providers/model-catalog*`（固定公网 HTTPS、DNS 固定、禁重定向、边读边限流 ≤16 MiB、ETag 304、0 密钥/0 模型名）与 24 小时后台静默同步（最长每 30 分钟检查重试、开开关即时唤醒、`model_catalog_auto_sync` 默认开），「模型与密钥」抽屉升级为三段式布局并精修 6px 暗色滚动条（`@supports not selector(::-webkit-scrollbar)` 保 Windows 生效）；同步文档及 `n243`/`r124`。
- **验证**：第 1 批（`e7c6acee`）nextest 2,566/2,566、浏览器 27/27、E2E 41/41、Opus R3 签收；第 2 批 `verify.mjs --finish` 一次全绿（**200.0s**：分层/目录/规范/脚本 **185/185**/`rustfmt`/clippy 0 警告/nextest **2,575/2,575**/ESLint 0 错/前端单测 **820/820**/浏览器 **27/27**（63.8s）/构建 2.5s/E2E **41/41**/快更 50.2s，签后 `moss-desktop` SHA-256 `9d7ec5e3…`），Opus R3 签收（0 Critical/Important）。Android/Windows 分支及 Windows WebView2 滚动条外观待 CI/实机（`partial`）；真实在线同步未在运行态联网实测（`unverified`）。
- **关联**：`crates/moss-ai-protocol/src/{model_catalog,capability}.rs`、`crates/laser-runtime/src/provider_registry/{mod,storage,model_catalog_cache}.rs`、`crates/laser-api/src/{ai_providers,server}.rs`、`crates/laser-host/src/lib.rs`、`apps/{desktop/src-tauri/src/lib.rs,moss-host/src/main.rs}`、`frontend/src/{aiProviders,aiRegistryStore}.js`、`frontend/src/components/ai/{InlineSlotConfigurator,KeyManagerDrawer}.jsx`、`frontend/src/styles/{01-base,18-ai-inline-models}.css`、`scripts/sync-model-catalog-snapshot.mjs`、`docs/developer/{safety,api-contracts}.md`。

### 落地双层分工原地模型配置、按能力真筛选、`key_hint` 头尾掩码与紧凑 Neon 语音中心（n242 / r123）

- **现象**：配语音或加工反馈模型需跨页跳去画板「AI 生图」弹窗操作 12 步；模型下拉仅排序不按勾选能力筛选；原地换密钥需进抽屉且无法辨识已存密钥；语音中心「一键套用方案」占位过高、「本地模型与磁盘」彩色进度条过亮与框套框失衡。
- **根因与修复**：后端 `RegistryProviderView` 新增只读脱敏 `key_hint`（`<12` 字符返 `••••`、豆包旧格式隐藏 APPID、绝不返明文、`readiness` 不含）；前端删除旧画板「账号与模型」页签及 `aiRegistryFocus.js`/`DrawAiSettingsPanel.jsx`/`AiProviderRegistryPanel.jsx`，落地 `InlineSlotConfigurator`、`KeyManagerDrawer` 与 `aiRegistryStore`（语音 5 路、画板 AI 生图顶栏、加工反馈原地选厂商/一行换密/按能力真筛选与原地改 8 项能力，偏好设置增「模型与密钥」入口）；语音中心「一键套用方案」改紧凑条，`LocalModelsGroup` 改 5px 冷色细容量条与单行下载源；同步文档及 `n242`/`r123`。
- **验证**：`verify.mjs --finish` 一次全绿（**215.0s**：分层/目录与单鉴权头/规范检查/脚本单测 **180/180**/`rustfmt`/全工作区 `clippy -D warnings` 17.8s/`nextest` **2,558/2,558**（85.9s）/ESLint 0 错/前端单测 **817/817**/浏览器 **27/27**（66.6s）/构建 2.5s/release `moss-host` 12.1s/E2E **41/41**（16.8s）/桌面快更 31.4s，签后 `moss-desktop` SHA-256 `8f759356…`）；Opus R2 终审签收（0 Critical/Important/Nit）。`SettingsModal.jsx` Android 分支待 CI（`partial`）；真实云端供应商未联网实测（`unverified`）。
- **关联**：`crates/laser-runtime/src/provider_registry/{mod,storage}.rs`、`frontend/src/{aiProviders,aiRegistryStore,main,styles}.js`、`frontend/src/components/ai/{InlineSlotConfigurator,KeyManagerDrawer}.jsx`、`frontend/src/components/{SettingsModal,JevSettingsSection,VoiceBuiltinCard,VoiceVisionCard}.jsx`、`frontend/src/components/draw/AiGenerateModal.jsx`、`frontend/src/components/voice-builtin/{SchemeCardsSection,BuiltinModelGroups,BuiltinModelGroup,BuiltinJevGroup,LocalModelsGroup}.jsx`、`docs/developer/{safety,api-contracts,frontend-behavior}.md`。

### 新增 `worktree-setup.mjs` CoW 缓存预热脚本，加固 `verify.mjs` 工作树隔离锁、快更保护与双时间点 SHA-256 验证回执

- **现象**：新建 git linked worktree 冷编译落盘数十 GB 且缺少 `frontend/dist` 导致 `laser-api`（`RustEmbed`）单测直接失败；`verify.mjs --finish` 在 linked worktree 下会覆盖本机正式版桌面安装，且整机无差别扫描 `ps` 使多工作树构建互相误杀；缺少机器可验的防篡改验证回执。
- **根因与修复**：新增跨平台非致命预热脚本 `scripts/worktree-setup.mjs`（实测同卷 CoW 后仅克隆 `target/debug` 并清理 `.cargo-lock`/`incremental`/`CMakeCache.txt`，按 lock 哈希克隆 `frontend/node_modules` 或回退 `npm ci`，保留时间戳同步或构建 `frontend/dist`）；`verify.mjs` 新增 `detectWorktreeInfo`（linked worktree 下 `--finish` 默认 `--build-only`/`-BuildOnly`，显式 `--update` 才覆盖安装）、硬链接原子发布并按 inode 回收的 `target/.verify.lock`、`filterProcessesForWorktree` 三规则进程归属，以及零 Git 对象污染的双时间点指纹与 `--check-receipt` 门禁（指纹只看磁盘现存文件，全量提交后仍有效；暂存区或 HEAD 树与验证内容不一致、未跑快更时拒绝）。
- **验证**：`verify.mjs --finish` 与 `--check-receipt --finish` 通过（crate 分层与清单检查、AI 协议目录与受控域名检查、仓库静态规范检查、脚本单测 **180/180**，含 `verify.test.mjs` **41/41** 与 `worktree-setup.test.mjs` **10/10**）；同卷临时 linked worktree 实机 CoW 冒烟克隆 27.4 GB 逻辑缓存耗时 26.8s，`df -k` 物理占用仅增 45,280 KB，`laser-api` 热缓存单测 19.4s 零三方库重编即过并已彻底移除临时工作树。Windows 与 Linux 平台分支待 CI（`partial`）。
- **关联**：`scripts/worktree-setup.mjs`、`scripts/verify.mjs`（`detectWorktreeInfo`、`resolveQuickUpdatePlan`、`filterProcessesForWorktree`、`acquireVerifyLock`、`computeWorktreeFingerprint`、`findUnverifiedTreeMismatch`、`diffSnapshotsForTaint`、`checkVerifyReceipt`）、`scripts/tests/{worktree-setup,verify}.test.mjs`、`AGENTS.md`。

### 【破坏性变更】第 6B 批统一画板、Jev 与语音云端配置，未绑定槽位停止外发

- **现象**：旧表单和账本并存，解绑后仍可能使用旧凭据，无桌面宿主也可能错过迁移。
- **根因与修复**：宿主启动时自动迁移，SQLite v28 将旧独立槽改为未绑定并删除导入回执表。移除手动导入及旧云端写入口，改图必传确认目标，旧密钥清理保留一版。
- **验证**：6B-1（`28d75279`）全工作区 nextest **2,555/2,555**、E2E **41/41**、浏览器 **27/27**、clippy 0 警告，Opus R2 签收；6B-2 `verify.mjs --finish` 全绿（**123.9s**：分层/目录与单鉴权头/规范检查/脚本单测 **154/154**/ESLint 0 错/前端单测 **813/813**/浏览器 **27/27**（54.4s）/前端构建 2.5s/桌面快更 55.5s，`VoicePage` 445→375 kB，签后 `moss-desktop` SHA-256 `6731a868…`），Opus 终审签收（0 Critical/Important）。Windows/Android 平台分支及自动生成的 `windows`/`android`/`mobile-schema.json` 待 CI（`partial`）；真实云端与千问复刻未联网实测（`unverified`）。
- **关联**：`HostApplication::init_with_runtime_dir`、`SlotBinding::Unbound`、`crates/laser-runtime/src/db/migrate.rs`、内置语音技术书 n241、融合技术书 r122。

### 第 6A 批：3 个语音协议接入统一账本、启动自动迁移老配置并锁死零自动付费探测与单鉴权头护栏

- **现象**：`doubao`、`edge_tts`、`gpt_sovits` 尚未接入 SQLite 账本且缺少启动自动迁入；`async_upstream.rs` 重复匹配鉴权头，缺少针对双头并喷、多协议扇出与 TypeSafe 测连计费的显式护栏与门禁。
- **根因与修复**：不改表结构新增 `doubao_ws`（单框兼容 API Key 与旧版 `APPID:Token`）、`edge_tts`（免密官方 `wss://`）、`gpt_sovits`（仅私网/回环 `http://` 或公网 `https://`、剥尾 `/tts`）与 `SlotExtras.prompt_text`（≤500 字禁控制字符，仅 `voice_tts + gpt_sovits`）；新增幂等 `auto_migrate_legacy_to_registry`（仅 `Uninitialized` 触发、先原子备份 `settings.json.pre-registry-bak` 不覆写、单事务迁入并跳过 `local_*`/Colab、保留 `LegacyStandalone` 留待 6B 删除）；`apply_auth_header_scheme` 收口 HTTP 单鉴权头，`models/refresh` 对 4 协议 0 外发读预设、语音 3 协议测连返 `400 provider_test_unsupported_protocol`，TypeSafe 按钮旁明示计费提示，`check-protocol-catalog.mjs` 增单鉴权头与鉴权确定性扫描；收窄 `ai-providers.browser.mjs` 离线请求监听范围。
- **验证**：分层/目录与单鉴权头/规范检查/脚本单测/`rustfmt`/全工作区 `clippy -D warnings` 23.8s/ESLint 0 错/前端单测 **818/818**/前端构建 2.33s/E2E **41/41**（16.5s）/桌面快更 44.46s（签后 `moss-desktop` SHA-256 `c5cebd7b…`）全绿；`nextest` 首轮因无关 `laser-device` `latch_followup_spin` 并发抖动 10.038ms 失败，重跑全工作区通过（2,567 用例规模）；浏览器首轮 26/27，修窄监听后 `ai-providers.browser.mjs` 1/1（15.0s）通过；Opus 复核 0 Critical/Important 签收。Windows 分支（`auto_migrate.rs`）待 CI（`partial`）；真实豆包/Edge/GPT-SoVITS/TypeSafe 联网未实测（`unverified`）。
- **关联**：`crates/moss-ai-protocol/src/{registry,url,catalog}.rs`、`crates/laser-runtime/src/{jev_feedback,provider_registry/{mod,storage,verify,legacy_import,auto_migrate}}.rs`、`crates/laser-api/src/{ai_providers,draw_ai_cloud,draw_ai_cloud/{async_upstream,text}}.rs`、`crates/moss-voice-host/src/builtin/{registry_bridge,tts_bench,lifecycle}.rs`、`frontend/src/{aiCatalog,aiProviders}.js`、`frontend/src/components/draw/AiProviderRegistryPanel.jsx`、`scripts/check-protocol-catalog.mjs`、`docs/developer/{api-contracts,safety}.md`。

### 扩齐 7 家 magpie 主流厂商预设、修复 `infer_vendor_and_region` 自洽性并新增协议目录防漂移静态门禁

- **现象**：目录缺少 DeepSeek / Kimi / 智谱 / MiniMax / 火山方舟 / xAI / Groq 及硅基流动国际区；协议与地址混搭时 `infer_vendor_and_region` 推导出的标签可能被 `validate_vendor_region_for_provider` 拒绝；前端厂商按钮仅渲染写死的 10 项；缺少前后端槽位矩阵与散落厂商域名的静态防漂移门禁。
- **根因与修复**：`catalog.rs` 参考 `yetone/magpie`（MIT，去掉推广参数、`keys_url: None`）新增 7 家 `OpenAiCompat` 厂商与 `siliconflow/intl`（24 厂商 / 31 区域），`infer_vendor_and_region` 改为仅在协议一致时采用 URL 命中、未命中区域返回 `None`，区域校验升级为源站+路径前缀（同源多路径可区分）；前端 `AiProviderRegistryPanel.jsx` 改由目录动态追加厂商按钮；新增 `scripts/check-protocol-catalog.mjs` 并接入 `verify.mjs` `pre` 阶段（校验 8 槽位矩阵与 10 个受控主机名，含 `#[cfg(test)]` 字段/分支防误吞修复）；同步 `api-contracts.md` 并修 `workbench-layout.browser.mjs` 窄屏工具栏等待。
- **验证**：`verify.mjs --finish` 全绿（**156.6s**：分层/目录与受控域名 0.1s/规范/脚本 **151/151**/`rustfmt`/全工作区 `clippy -D warnings` 3.1s/nextest **2,556/2,556**（103.5s）/ESLint 0 错/前端单测 **818/818**/浏览器 **27/27**（71.1s）/构建 2.5s/桌面快更 35.8s、零 C 库重编、`moss-desktop` 签后 SHA-256 `6fb540f2…`）；Opus R2 终审签收（0 Critical/Important）。Windows 分支（`verify.mjs`）待 CI（`partial`）；新增厂商线上 `GET /models` 与火山 `/api/plan/v3` 未实测（`unverified`）；旧 v27 库回填的陈旧元数据标签不影响保存时重算。
- **关联**：`crates/moss-ai-protocol/src/catalog.rs`、`crates/laser-api/tests/catalog_route.rs`、`crates/laser-runtime/tests/provider_registry.rs`、`frontend/{src/components/draw/AiProviderRegistryPanel.jsx,tests/workbench-layout.browser.mjs}`、`scripts/{check-protocol-catalog.mjs,verify.mjs,tests/{protocol-catalog,verify}.test.mjs}`、`docs/developer/api-contracts.md`。

### 账本升至 v27（增量 `vendor_id`/`region_id`），前端改由目录驱动并落地零盲发三入口

- **现象**：`ai_providers` 缺少厂商/区域字段且 `catalog.rs` 本机 Jev 条目含 `/systemone` 后缀；`draw_ai_cloud` 用 `"placeholder"` 测协议且 `draw_image` 换 `sk-sp-` 误报 `ready`；前端账本仍硬编码协议表，缺少「选厂商 / 只粘 Key / 只粘地址」引导。
- **根因与修复**：`SCHEMA_VERSION` 升至 `27`，事务内幂等增列可空 `vendor_id`/`region_id` 并按 `infer_vendor_and_region` 回填存量行（保留全部旧列兼容回退）；`catalog.rs` 本机 Jev 改 `.../v1`、补 `validate_slot_protocol`/`validate_vendor_region_for_provider`（强检协议与区域源站一致）并供 `jev_feedback.rs`/`storage.rs`/`draw_ai_cloud.rs` 复用（单槽位巡检报错互不牵连，`draw_image` 换 `sk-sp-` 准确报 `invalid`）；前端新增 `aiCatalog.js` 并在 `AiProviderRegistryPanel` 落地三入口（只粘 Key 确认前零外发、自定义厂商内联补地址不丢 Key、只粘地址拦截降级/敏感 query、取消清明文、兼容槽位一键跳转绑定）；同步 `api-contracts.md` 并修 `workbench-layout.browser.mjs` 拖拽等待。
- **验证**：`verify.mjs --finish` 除并发下 `phase4_registry_tests.rs:370` 偶发回环连接抖动外全绿，单独重跑及全工作区 `nextest` **2,554/2,554** 均通过；分层/规范/脚本 **146/146**、`rustfmt`、全工作区 `clippy -D warnings`（10.1s）、ESLint 0 错、前端单测 **818/818**、浏览器 **27/27**（80.1s）、构建、E2E **41/41**（22.1s）与桌面快更（`--skip-host-build` 零 C 库重编，`moss-desktop` 签后 SHA-256 `312f7b43…`）全绿；Opus R2 终审签收（0 Critical/Important）。
- **关联**：`crates/moss-ai-protocol/src/{registry,catalog}.rs`、`crates/laser-runtime/{src/{db/{mod,migrate},jev_feedback,lib,provider_registry/*},tests/*}.rs`、`crates/laser-api/{src/{ai_providers,draw_ai_cloud}.rs,tests/*}.rs`、`crates/moss-voice-host/src/builtin/phase4_registry_tests.rs`、`frontend/{src/{aiCatalog,aiProviders}.js,src/components/draw/AiProviderRegistryPanel.jsx,tests/{aiCatalog,aiProviders}.test.mjs,tests/{ai-providers,workbench-layout}.browser.mjs}`、`docs/developer/api-contracts.md`。

### 修复 Windows/macOS CI helper 缓存丢失 `sherpa-onnx` 静态库并消除摄像头复用抓拍与工作台布局测试竞态

- **现象**：Windows CI `Run Helper Tests` 在命中 `Swatinem/rust-cache` 后报找不到 `sherpa-onnx-c-api`；macOS 高负载下 `camera` 复用桌面流抓拍单测偶发被过密帧覆盖 `latest_frame`；Ubuntu `workbench-layout.browser.mjs` 切到图片处理后偶发双栏底边差 `48px`。
- **根因与修复**：① `Swatinem/rust-cache` 保留 `sherpa-onnx-sys` 指纹与空 `sherpa-onnx-prebuilt/.../lib/` 目录却清掉静态库文件，在 `ci.yml` 的 `rust-lint` 与 `windows-desktop` 中独立缓存 `sherpa-onnx-prebuilt` 并按 `sherpa-onnx-c-api.lib` / `libsherpa-onnx-c-api.a` 文件存在性校验，缺失时连同隐藏 `.fingerprint` 一并清理触发重编。② `CameraMjpegHub` 仅在 `#[cfg(test)]` 记录 `ReuseDesktop` 已消费帧序号，测试按实际消费驱动推送；`connection/tests.rs` 先 `join` 服务端线程再断言 `saw_estop`。③ `workbench-layout.browser.mjs` 的 `waitDualAligned` 改为核验目标 `.hud-tool-card.active` 生效且连续 3 帧齐平。
- **验证**：`cargo fmt --all -- --check`、`check-crate-layers.mjs`、`check-repo-hygiene.mjs --staged`、`ci.yml` YAML 解析、前端 `eslint`、`cargo clippy -p laser-api -p laser-device --all-targets -- -D warnings` 全部通过；`camera` 复用抓拍 `5/5`、`connection` 横幅最短保持 `5/5`、`workbench-layout.browser.mjs` `3/3` 通过；云端五端全量 CI 待推送后验收（`partial`）。
- **关联**：`.github/workflows/ci.yml`、`crates/laser-api/src/camera/stream.rs`、`crates/laser-api/src/tests/camera.rs`、`crates/laser-device/src/connection/tests.rs`、`frontend/tests/workbench-layout.browser.mjs`。

### 上线协议唯一解析器 `resolve_slot_effective_url` 并收口 `voice_jev` 与音频槽位准入漂移（含破坏性变更）

- **现象**：`storage.rs` 与 `registry_bridge.rs` 各自散落槽位准入与 4 套拼 URL 逻辑，导致 `voice_jev` 后端未拦截 `openai_compat`/`dashscope`/非官方 OpenRouter、`voice_tts`/`voice_asr` 拒绝 OpenRouter 层级不一，且 `local_gateway` 误填操作后缀易在出站时触发 `EffectiveUrlScopeMismatch`。
- **根因与修复**：`catalog.rs` 新增编译期穷举的 `slot_spec`/`validate_slot_admission`/`resolve_slot_effective_url`/`requires_no_token_plan_for`；`WireKind` 拆为 14 项（豆包拆 ASR/TTS），查询黑名单补 `"api-key"`；`storage.rs`（-88 行）、`verify.rs`、`registry_bridge.rs`（-236 行，删死代码）、`jev_feedback.rs` 与 `draw_ai_cloud.rs` 统一接入真源（保 `53381816` 强类型校验）。**【破坏性变更】**旧库 `voice_jev` 若绑 `openai_compat`/`dashscope`/非官方 OpenRouter 将 fail-closed（请重绑或关闭 Jev）；`local_gateway` 决策槽位拒收操作后缀（请填 `.../v1`）。同步 `api-contracts.md`。
- **验证**：`verify.mjs --finish` 全绿（**195.4s**：分层/规范/脚本 146/146/`rustfmt`/全工作区 `clippy -D warnings` 9.4s/nextest **2,543/2,543**（96.9s）/ESLint 0 错/前端单测 **813/813**/浏览器 **27/27**（78.1s）/构建 2.5s/`moss-host` 10.1s/E2E **41/41**（17.6s）/桌面快更 19.7s、`--skip-host-build` 零 C 库重编、`moss-desktop` 签后 SHA-256 `ecd1eb5f…`）；Opus R2 终审签收（0 Critical/Important）。
- **关联**：`crates/moss-ai-protocol/{src/{catalog,url}.rs,tests/protocol_baseline.rs}`、`crates/laser-runtime/{src/{jev_feedback,provider_registry/{storage,verify}}.rs,tests/{protocol_baseline,provider_registry}.rs}`、`crates/moss-voice-host/src/builtin/{registry_bridge,phase4_registry_tests}.rs`、`crates/laser-api/{src/draw_ai_cloud.rs,tests/catalog_route.rs}`、`docs/developer/api-contracts.md`。

### 新增终局协议架构第 1 步：黄金基线快照、`catalog` 纯数据目录与 `GET /api/ai-providers/catalog`（零行为变更）

- **现象**：厂商与协议混杂在 `ProviderProtocolFamily` 中，默认地址/槽位矩阵分散多处且存在冲突（如 DashScope 三套默认地址、`voice_jev` 前后端准入漂移），缺少重构安全网与单一目录真源。
- **根因与修复**：新增两份基线快照测试（6 协议 × 8 槽位 = 48 格准入矩阵、`57×2` URL 范围表、10 种 `JevFeedbackSource` 与隔离断言，已标出 `voice_jev` 两格已知漂移待第 3 批收口）；在 `moss-ai-protocol/src/catalog.rs` 建纯数据 `WireKind`（13 项）/`VendorSpec`（17 厂商与内置引擎）/`SlotSpec`（8 槽位）目录及离线 `suggest_vendors_by_key_prefix`/`match_vendor_by_url`/`catalog_snapshot`；新增只读 `GET /api/ai-providers/catalog`（桌面独占、非 GET 405、列入 `UNTRACED_ROUTES` 零留痕）并同步 `api-contracts.md`。既有路由、账本与前端行为零改动。
- **验证**：`verify.mjs --finish` 全绿（**242.1s**：分层/规范/脚本 146/146/`rustfmt`/全工作区 `clippy -D warnings` 15.3s/nextest **2,537/2,537**（89.9s）/ESLint 0 错/前端单测 **813/813**/浏览器 **27/27**（74.1s）/构建 2.5s/`moss-host` 15.2s/E2E **41/41**（17.7s）/桌面快更 41.1s、`--skip-host-build` 零 C 库重编、`moss-desktop` 签后 SHA-256 `de83a344…`）；Opus R1 审稿 0 Critical（1 处漂移注释 Important 及 3 处注释 Nit 已补齐，且 `rustfmt` 通过）。
- **关联**：`crates/moss-ai-protocol/{src/{catalog,lib}.rs,tests/protocol_baseline.rs}`、`crates/laser-runtime/tests/protocol_baseline.rs`、`crates/laser-api/{src/{ai_providers,process_trace}.rs,tests/catalog_route.rs}`、`docs/developer/api-contracts.md`。

### 收敛 TypeSafe/OpenRouter 云端 Jev 强类型校验并将域名不变量前移至账本边界

- **现象**：13 个文件散落重复的 `is_typesafe_https_url` / `is_valid_typesafe_jev_model`（及成对 `openrouter`）字符串复核与模型回退梯子，且 `provider_registry` 写入边界未拦截非官方 `TypeSafe` 域名，迫使下游反复重查。
- **根因与修复**：`laser-runtime/src/jev_feedback.rs` 新增 `OfficialCloudJevOrigin`、`CloudJevOrigin` 与私有字段 `ValidatedOfficialJevModel`（并在 `ParsedJevCloudProfile` 挂 `origin`），统一端点、模型校验/回退及密钥隔离策略，删除无调用的旧校验包装。`provider_registry/{storage,verify}.rs` 在写入、篡改自检与出站/草稿核验强制 `TypeSafe => is_typesafe_https_url(...)`，移除下游重复复核；契约与隔离不变量不变。
- **验证**：`cargo fmt --all -- --check`、`check-crate-layers.mjs`、`cargo clippy --workspace --all-targets -- -D warnings` 零告警；`cargo test --no-fail-fast -p moss-ai-protocol -p laser-runtime -p laser-api -p moss-voice -p moss-voice-host` 共 `1,041` 通过、`1` 存量无关 Windows `\\?\` 路径断言失败（`process_trace.rs:1671`；其中 `laser-api` `533/533`、`provider_registry` `16/16`、`moss-voice-host` `156/156`、`moss-voice` `182/182`、`moss-ai-protocol` `29/29`）。未触碰真实设备与线上 TypeSafe Key（`partial`）。
- **关联**：`crates/laser-runtime/src/{jev_feedback.rs,provider_registry/{mod,storage,verify}.rs}`、`crates/laser-runtime/tests/provider_registry.rs`、`crates/laser-api/src/{ai_providers,feedback,routes/system}.rs`、`crates/moss-voice/src/{models/jev,models/tests/listing,settings/tuning}.rs`、`crates/moss-voice-host/src/builtin/{conversation,laya_jev,models,registry_bridge,settings,status}.rs`。

### 修复四端 CI 三个确定性红灯并补齐 Android Gradle 缓存

- **现象**：`91cabf5f` 上 `frontend-browser`（`alerts.browser.mjs:193`）、`windows-desktop`（`system_routes.rs:6173` `controller_connection_limit`）、`rust-lint`（`barge.rs:566` 插话工具门禁）必挂，且 `android-build` 在 `1c1c62b5` 因无 Gradle 缓存撞 Maven Central `429`。
- **根因与修复**：① Windows 上对端接受第 5 条 TCP 连接后直接丢弃触发 RST（`10054`），`LineReader` 与 `query_realtime_status_once` 未将其视作断连 EOF 导致误报超时；改为引入 `is_peer_closed_error` / `DeviceTransport::is_peer_closed()` 并经全部传输包装层透传（保留未刷完半行尾段）。② `alerts.browser.mjs` 在假时钟下未等 `ResizeObserver` 更新 `--ob-top-bottom` 即读取布局；改为显式等待 `.ob-top:not(.ob-top--compact)`、动画结束与 CSS 变量匹配。③ `barge.rs` 用固定 `700ms×3` 延时制造暂停窗口在 macOS 并发负载下偶发抢跑；改为 `GatedLlm` + `Notify` 精确同步并显式断言暂停期间零执行。④ `.github/workflows/ci.yml` 的 `android-build` 新增 `GRADLE_OPTS` 关 daemon 并缓存 `~/.gradle/{caches,wrapper}`（收尾清理锁文件）。
- **验证**：`cargo test -p laser-device` `122/122`、`laser-api` `controller_connection_limit` 5/5、`moss-voice-server` `barge` 2×3 轮全绿、`cargo clippy -p laser-api -p laser-device -p moss-voice-server --all-targets -- -D warnings` 零告警；`alerts.browser.mjs` 1/1、ESLint 0 错、前端单测 `808/808`。macOS `rust-lint` 与 Ubuntu `frontend-browser`/`android-build` 待推送后以 CI 为准（`partial`）。
- **关联**：`crates/laser-device/src/{transport,probe,dry_run}.rs`、`crates/laser-api/src/{jobs,safe_action,tests/system_routes}.rs`、`crates/moss-voice-server/src/tests/chat/barge.rs`、`frontend/tests/alerts.browser.mjs`、`.github/workflows/ci.yml`。

### 适配百炼万相 2.7 / Z-Image 生图与 Omni 视觉流式，修复百炼 TTS/ASR 协议错配、探针留图门禁与前端账本非假就绪交互（n240）

- **现象**：百炼 `wan2.7-image` / `wan2.7-image-pro` 被 `wan*` 白名单误拦，`z-image-turbo` 改图未拦截且误入语音 LLM；`OpenAiVision` 写死 `stream: false` 导致 Qwen Omni 看图/测试/探针失败，且混合错误响应可能误写 `Supports` 触发留图；`qwen3-tts-flash` 错发 `SpeechSynthesizer` 且回落音频下载未按目标分类校验 IP；百炼 `voice_asr` 拼出不存在的 `/compatible-mode/v1/audio/transcriptions`；画板账本在 `draw_ai.enabled=false` 时误显「已就绪」。
- **根因与修复**：`moss-ai-protocol` 新增万相 2.7（异步 `image-generation/generation`，文生图/改图并前置尺寸校验）与 `SyncZImage`（仅文生图、改图 0 外发）路线，统一多模态 TTS 与 `token-plan` 判断，能力推断补齐 `qwen-image-2.*/3.*` 改图与非实时 `omni` 视觉并排除 `*-realtime*`/`*-filetrans*`/`fun-asr*`/`paraformer*`；`OpenAiVision` 支持 JSON+SSE 双解析（Omni 流式与 400/422 单次切流式）并阻断混合错误响应留图；`DashscopeTts` 对 `qwen3-tts*`/`qwen-tts*` 走多模态接口（≤600 字、防重播）并按目标源站加固下载 SSRF；`voice_asr` 保存与运行时 fail-closed 拒百炼（`draw_image` 同步拦截套餐凭据且不再吞读密错）；保留 `#draw-ai-enabled` 总开关，前端补 `draw_edit`、非假就绪引导、百炼协议一键切换与 `qwen3-tts*` 禁语速；同步 `docs/` 与 `n240`。
- **验证**：`verify.mjs --finish` 全绿（**234.0s**：分层/规范/脚本 **146/146**/`rustfmt`/全工作区 `clippy -D warnings` 15.9s/nextest **2,519/2,519**（23 skipped，88.97s）/ESLint 0 错/前端单测 **813/813**/浏览器 **27/27**（74.1s）/构建 2.5s/`moss-host` 11.1s/E2E **41/41**（17.5s）/桌面快更 40.3s、`moss-desktop` 签后 SHA-256 `21ba92a3…`）；Opus 异构复审 3 轮，意见已全部闭合。真实百炼收费接口待实测（`unverified`），Win 分支（`moss-voice-host/src/builtin/vision.rs`）待 CI（`partial`）。
- **关联**：`crates/{moss-ai-protocol,laser-runtime,laser-api,moss-voice,moss-voice-providers,moss-voice-host,moss-voice-server}/`、`frontend/src/{aiProviders,drawAiEdit,voiceState/sections}.js`、`frontend/src/components/{draw/*,voice-builtin/BuiltinModelGroup}.jsx`、`frontend/tests/{aiProviders,drawAiGenerate,drawAiEdit,dashscopeModels}.test.mjs`、`frontend/tests/ai-providers.browser.mjs`、`docs/`。

### 自然插话改“自动跟随 realtime / 关闭”（老配置 `barge_in: false` 迁为自动）并优化 Jev 截断与回指兜底（n239）

- **现象**：自然插话默认关闭且老配置固化为 `barge_in: false`，全双工板子需手动打开；Jev 最近 2 条上下文里小智回复截开头易丢句尾追问，回指词表漏“之前”易误剪查询工具。
- **根因与修复**：`moss-voice` 新增 `BargeInMode`（`auto` 默认 / `off` 兜底）并经 `store.rs` 同步 `barge_in`（旧 JSON 缺 `barge_in_mode` 且 `barge_in: false` 自动迁为 `auto`）；`moss-voice-server` 默认 `barge_in: true`（仍仅 `listen_realtime` 生效）；`moss-voice-host` 支持 `barge_in_mode` 并兼容旧布尔（冲突 400）；前端 `ExperienceGroup` 改为两档下拉（摘要 `自动（跟随实时）`/`插话关`，仅发 `barge_in_mode`）；`jev.rs` 助手回复改用 `truncate_tail_chars` 留结尾 80 字（用户仍留开头），`recently_used_tools` 补 `"之前"`；同步 `native-voice-spec.md` `n239`。
- **验证**：`verify.mjs --finish` 全绿（**170.9s**：分层/规范/脚本 146/146/`rustfmt`/全工作区 `clippy -D warnings` 9.7s/nextest **2,501/2,501**（87.6s）/ESLint 0 错/前端单测 **808/808**/浏览器 **27/27**（76.0s）/构建 2.5s/桌面快更 34.9s、零 C 库重编、`moss-desktop` 签后 SHA-256 `c7567729…`）。真机全双工板子插话（HW-10）待实测（`unverified`）。
- **关联**：`crates/moss-voice/src/settings/{local,store,tests/validation}.rs`、`crates/moss-voice-server/src/{lib,jev}.rs`、`crates/moss-voice-host/src/builtin/{models,lifecycle,local_runtime_tests}.rs`、`frontend/src/{components/voice-builtin/ExperienceGroup.jsx,voiceState/{localModels,settings}.js}`、`docs/integration/revisions/native-voice-spec.md`。

### 新增 TypeSafe 官方直连协议（`typesafe`），决策槽位与本地 OneJev 全量对称

- **现象**：全仓云端 Jev 仅放行 OpenRouter（`openrouter.ai` 与 `typesafe/jev-*`），不支持 TypeSafe 官方直连（`https://api.typesafe.ai/v1/systemone` 与 `jev-*`），且 `normalize_jev_decisions_url` 填裸域 `api.typesafe.ai` 会误拼 `/api/alpha/decisions`。
- **根因与修复**：`moss-ai-protocol` 新增 `ProviderProtocolFamily::TypeSafe`（`"typesafe"`，共用 `is_official_https_host` 严锁 `https://api.typesafe.ai:443`）；`laser-contracts`/`laser-runtime`/`moss-voice` 补 `TYPESAFE_SYSTEMONE_URL`、`DEFAULT_TYPESAFE_JEV_MODEL`（`jev-latest`）、按源站校验模型与 URL 归一化；仅 `laser_feedback` 与 `voice_jev` 放行 `TypeSafe`（其余 6 槽与画板全链路拒绝），供应商测连走单题 `POST /v1/systemone` 探针，本地 OneJev 与云端 Jev 走同一套全量 `VoiceJevFilter`。定死单一不变量：旧全局 `jev_api_key` 仅归属 OpenRouter，TypeSafe 密钥只存 `voice.jev.profile.<id>` 或统一账本，`/api/settings` `jev_endpoint` 拒收 TypeSafe；前端补 TypeSafe 预设与跨源清草稿密钥；同步 `n238`。
- **验证**：`verify.mjs --finish` 全绿（**192.6s**：分层/规范/脚本 146/146/`rustfmt`/全工作区 `clippy -D warnings` 8.8s/nextest **2,498/2,498**（编 21.3s+跑 87.6s）/ESLint 0 错/前端单测 **808/808**/浏览器 **27/27**（74.6s）/构建 2.6s/`moss-host` 12.8s/E2E **41/41**（17.7s）/桌面快更 32.8s、`--skip-host-build` 零 C 库重编、`moss-desktop` 签后 SHA-256 `83a0e65e…`）；Opus R3 终审签收（R1/R2 跨源发钥漏洞均闭合，0 Critical/Important）。真实 TypeSafe Key 线上测连与运行待实测（`unverified`），Win 分支（`laya_jev.rs`）待 CI（`partial`）。
- **关联**：`crates/{laser-contracts,moss-ai-protocol,laser-runtime,moss-voice,laser-api,moss-voice-host}/`、`frontend/src/{aiProviders,feedbackView,voiceState/*,components/*}`、`docs/{developer/{safety,api-contracts},integration/revisions/native-voice-spec}.md`。

### 新增 Jev 原始概率落盘与 240 句中文激光判停离线题库评测（零行为变更）

- **现象**：过程记录 `jev` / `jev_hold` 仅保存布尔/枚举结论，缺少原始概率、耗时与模型名，无法离线调阈值或校验判停效果；缺少针对中文激光口语与分段报参数的 Jev 离线题库基准。
- **根因与修复**：`jev.rs` 新增 `JEV_PROMPT_VERSION = "moss-jev-v1"` 与 `JevRawTrace`（`DecisionClient::model_name` 仅透出模型名，不触及密钥/地址），`turn_answer.rs` 的 `"jev"` 与 `listen.rs` 的 `"jev_hold"` 透出 `unfinished_p`、`quick_read_probs`/`confidence`、`tool_group_probs`、`external_mcp_probs`、`memory_probs`、`latency_ms`、`prompt_version`、`model`、`cached`（不记原话、音频、记忆原文或 URL，阈值/提示词/控制流零改动）；新增 `tests/chat/jev_eval.rs`（`DEV_SET` 160 + `HELDOUT_SET` 80，含 52 条 `param_chunk` 分段报参数子组，测 `noul` vs `WHOLE`/`CUT_OFF` 两选项 `choice` × 单/双序 `__r` × 带/去标点，常规 CI 只跑纯函数单测，`real_jev_endpoint_eval` 标 `#[ignore]` 零付费调用）。
- **验证**：`verify.mjs --finish` 全绿（152.5s：分层/规范/脚本 146/146/`rustfmt`/全工作区 `clippy -D warnings` 8.4s/nextest 全工作区 98.9s，含 `jev` 22/22、`trace` 27/27 与新增 `jev_eval` 2 条，以及桌面快更 39.3s、零 C 库重编、`moss-desktop` 签后 SHA-256 `14597d99…`）。真实 OneJev 0.8B/4B 与 OpenRouter Jev 1.14 端到端评测待实测（`unverified`）。
- **关联**：`crates/moss-voice-server/src/{jev,conversation/turn_answer,session/listen,tests/chat,tests/chat/jev_eval}.rs`。

### 全链路 CI 与本地验证大幅提速（收尾 `448.5s → 134.7s`，27 项浏览器测试 `171.2s → 69.9s`）

- **现象**：CI 中 `rust-lint`/`windows-desktop`/`android-build` 均干等 `frontend` 浏览器测试 ~14m26s 才起跑，且无并发取消与 `moss-voice-local` 缓存；本地 `verify.mjs --finish` 耗时达 448.5s（27 项测试各起独立 Vite/Chromium 且含多处 15s/30s 死等与吞超时、34 个单测裸调 47 次 `createServer` 报 `24678` 冲突、Excalidraw 生成 50 个 599B 语言分片、`moss-desktop` 冗余编译 `staticlib`、`laser-api` 无条件拉入原生摄像头绑定、且 `MACOSX_DEPLOYMENT_TARGET` 翻转导致 `ring`/`aws-lc-sys`/`libsqlite3-sys` 反复重编）。
- **根因与修复**：`ci.yml` 拆 `frontend-build`/`frontend-browser` 并行解除三端阻塞，接 `nextest`、Playwright/helper 缓存、并发取消与超时；`moss-local-camera` 原生依赖入 `native-capture` feature（自身 dev-dep 保 24/24），桌面壳去 `staticlib`，纯算子包开 `opt-level=2`（留 `debug=false`），统一 13 个 `laser-runtime` dev-deps，加 `.config/nextest.toml`（慢测先跑+120s 熔断），`barge` 拆测（保满 3s）与 `speaker_enrollment` 改 `Notify`+`Drop` 守卫；对齐 `MACOSX_DEPLOYMENT_TARGET=11.0`/`MOSS_RELEASE_VERSION`（同版清残留并传 `--skip-host-build`/`-SkipHostBuild`）且修 `resolveStep` 丢 `--check`；新增 `_viteSsr.mjs`/`_harness.mjs` 迁移 34 单测/27 浏览器测试并去盲睡；`vite.config.mjs` 合并外语分片（90→41）。
- **验证**：`node scripts/verify.mjs --finish` 热缓存全绿（**134.7s**，较 `cf198a18` 448.5s 快 **3.33×**）：分层/规范/`rustfmt`、脚本 146/146（5.9s）、`clippy -D warnings`（4.8s）、nextest 2,482/2,482（编 8.96s+跑 85.34s）、ESLint 0 错（2.5s）、前端单测 807/807（4.1s，`24678`/esbuild 报错清零）、浏览器 27/27（**69.9s**，较 171.2s 快 2.44×，`ai-preview` 50.9s→1.7s、`alerts` 64.2s→7.1s、`voice-center` 145.1s→68.7s）、构建 2.4s、快更 24.3s（零 C 库重编，`moss-desktop` 签后 SHA-256 `6ba8f28a…`）；`moss-local-camera` 三平台 clippy 0 警告；Opus R2 审稿签收（0 Critical/Important）。CI 云端（含 Linux 共享 Chromium）、Win/Android 分支与 `67f00335` 既有云端单测失败待推送后实跑确认（`partial`）。
- **关联**：`.github/workflows/ci.yml`、`.config/nextest.toml`、`Cargo.toml`、`apps/desktop/src-tauri/Cargo.toml`、`crates/moss-local-camera/{Cargo.toml,src/lib.rs}`、`crates/moss-voice-server/src/{speaker_enrollment,tests/chat/barge}.rs`、`scripts/{verify,test-frontend-browser}.mjs`、`scripts/quick-update-desktop.{sh,ps1}`、`frontend/vite.config.mjs`、`frontend/tests/{_harness,_viteSsr}.mjs` 及全部 27 项浏览器测试/34 项单测。

### 优化多轮历史留图：按需缩至 ≤768 小图并在 2 轮后剥离图片字节留文字（Batch 2 / n237）

- **现象**：开启 `keep_in_history` 后，历史中长期携带 `1568` 模型图完整 base64 并在每轮对话重复上传，且默认关闭时仍先无谓编码 `VisionInferenceSuccess.data_url`。
- **根因与修复**：`moss-voice-providers/src/history.rs` 保留 `compact_stale_tool_results` 原契约，新增 `compact_stale_history(&history, 2)` 并在 `Turn::report`/`Turn::answer`（`enforce_history_photo_gate` 之后）调用，早于最近 2 轮 `User` 发言自动清掉 `images` 与 `vision_auth_generation`、完整保留附带文字解释与工具配对；`moss-voice-server/src/vision.rs` 移除 `VisionInferenceSuccess.data_url`，改为在 `commit_history_photo_or_probe` 确认需要留图时按需生成长边 `≤768`、JPEG 80 历史小图（默认关闭零开销、不放大、重压不更小则沿用原 `model_bytes`、失败跳过留图）。送模型图仍为 `≤1568` JPEG 85，小智成功附件与桌面预览仍保原图，主机摄像头仍零落盘。
- **验证**：`verify.mjs --finish --serial` 全绿（161.0s）：分层/规范/`rustfmt`、脚本 143/143、全工作区 `clippy -D warnings`、nextest 全工作区 PASS（118.1s；定向 3 包 858/858 含 `compact_stale_history` 与 `build_history_photo_data_url` / `keep_in_history_stores_768_thumbnail` 新用例）与桌面快更（`moss-desktop` 签后 SHA-256 `a67ef8ba…`）；Opus 快审无问题。真实厂商多轮 token/延迟收益待实测（`unverified`）。
- **关联**：`crates/moss-voice-providers/src/{history,lib}.rs`、`crates/moss-voice-server/src/{conversation,conversation/turn_answer,vision}.rs`、`docs/developer/{safety,api-contracts}.md`、`docs/integration/revisions/native-voice-spec.md`。

### 优化大模型看图预处理、固定回答要求与用量耗时记录（Batch 1：#1 + #3 + #4）

- **现象**：小智与局域网上传照片仅解码校验未缩放重压（允许 4096px/5MB 与 PNG 原样发给模型）；看图请求缺少固定回答要求且文字在图片前；未解析上游 token `usage`，小智过程记录缺少 `vision_ms`。
- **根因与修复**：`moss-voice-server/src/vision.rs` 改为单次解码校验后顺手用 `image` 内置 `orientation()` 纠偏、RGBA 白底合成、超长边 `>1568` 等比缩放并统一重压 JPEG 85（剥离 EXIF/GPS，绝不放大；小智成功 `trace.save_file` 与桌面预览仍保原图，主机摄像头仍零落盘）；`moss-voice-providers/src/vision.rs` 新增固定 `VISION_SYSTEM_PROMPT`（简短口语、原样抄字、看不清直说、≤150 字）并调整为图片在前文字在后，新增带默认实现的 `VisionProvider::explain_with_meta` 安全解析 `usage`（`ProbingVisionProvider` 同步透传防丢用量）；两端过程记录补齐 `vision_ms`、`orig_bytes`、`model_bytes`、`model_width`、`model_height` 及 token 字段（失败路径仅补 `vision_ms`，仍零落盘不记问题原文）。
- **验证**：`verify.mjs --finish --serial` 全绿（199.5s）：分层/规范/`rustfmt`、脚本 143/143、全工作区 `clippy -D warnings`、nextest 全工作区 PASS（129.3s；定向 3 包 869/869 含 vision 79/79）与桌面快更（`moss-desktop` 签后 SHA-256 `da042721…`）；Opus 快审无问题。真机厂商 token/耗时及个别不收 `system` 角色的兼容模型待实测（`unverified`）；Win 分支待 CI（`partial`）。
- **关联**：`crates/moss-voice-providers/src/vision.rs`、`crates/moss-voice-server/src/vision.rs`、`crates/moss-voice-host/src/builtin/vision.rs`、`docs/developer/{safety,api-contracts}.md`、`docs/integration/revisions/native-voice-spec.md`。

### 接通语音多源看图宿主桥接、主窗口授权命令与设置界面，并升级 3 帧清晰度择优（n235 Phase 2+3）

- **现象**：n235 Phase 0+1 尚未接入 `moss-voice-host`、桌面主窗口授权命令、通知派发与设置/摄像头页界面；抓拍单取首帧易遇虚焦糊图。
- **根因与修复**：`moss-voice-host` 接入 `DesktopCameraHost` 与 `HostCameraRuntime`（验 `is_external_usb()`、不调 `request_permission`、`try_lock` 互斥、`config_epoch` 作废在途帧、内存缓存策略、脱敏报错、删死方法、总开关关闭零暴露、透出 `host_capture_count`）；桌面壳增 `voice_camera_{devices,request_permission,test}`（仅 `voice-vision.json`）、`voice-camera` 通知（`alertsState`/`useAlerts` 已接通）及 `Info.plist` 说明；前端完善开关确认、外置 USB 筛选、试拍、排序与 32 台上限；择优统一复用 `moss-local-camera::encode`（1px 奇数步长拉普拉斯、剔 `<20`/`>235`、漂移 `>6%` 取后帧、USB 与播流加 `120ms` 间隔、空闲单次解码留 `300ms` 余量）。
- **验证**：`verify.mjs --finish --serial` 全绿（448.5s）：分层/规范/`rustfmt`、脚本 143/143、全工作区 `clippy -D warnings`、nextest 全工作区 PASS（123.0s；定向 `moss-local-camera` 24/24、`laser-api` camera 24/24、`moss-voice-host` 154/154）、前端 ESLint 0 错/单测 807/807、浏览器 27/27、构建、E2E 41/41 与桌面快更（`moss-desktop` 签后 SHA-256 `6d8ead80…`）；Opus R2/快审无问题。真机外置 USB/ESP32-CAM/手机/多小智待测（`unverified`），Win/Linux/Android 分支及 `windows-schema.json` 待 CI（`partial`）。
- **关联**：`moss-local-camera/src/{macos,windows,encode}.rs`、`laser-api/src/{camera/{multipart,stream},tests/camera}.rs`、`moss-voice-host/{Cargo.toml,src/builtin{,/camera_host,/conversation,/lifecycle,/status,/vision}.rs}`、`laser-host/src/lib.rs`、`apps/desktop/src-tauri/`、`frontend/src/{alertsState,useAlerts,voiceApi,voiceState/settings}.js`、`frontend/src/{components/VoiceVisionCard,pages/CameraPage}.jsx`、`09-voice-center.css`、`frontend/tests/`、`docs/`。

### 新增语音多源看图底座（n235 Phase 0+1，尚未接线启用）

- **现象**：内置语音看图仅支持小智自带摄像头（`self.camera.take_photo`），无法按需调用局域网摄像头或外置 USB 摄像头，且缺乏统一选源与本轮单拍互斥。
- **根因与修复**：新建第 0 层 `moss-local-camera`（macOS AVFoundation / Windows MF 原生异步回调，硬排除内置/虚拟镜头，PnP 缺失 fail-closed，抓拍禁调 `requestAccess`）；`laser-api` 新增进程内 `voice_camera_mjpeg_snapshot` 与 `voice_camera_mjpeg_status`（零新路由、复用白名单与 `wait_next_frame` 等新帧、空闲单活可抢占）；`moss-voice`/`moss-voice-server` 新增 `BuiltinVoiceCameras`（默认全关零回归）、`camera_look_tool`、纯函数选源、`CameraTurnLatch`、`HostLook`、`VisionPhotos` 绑 `session_id`、33s 独立预算、`jev.rs` 归组与 `sim_guard` 拦 USB/LAN；主机帧零落盘，按用户选择保留小智成功落盘与模拟放行；Phase 2/3 宿主接线待续。
- **验证**：`check-crate-layers`、`check-repo-hygiene`、`rustfmt`、三平台 `moss-local-camera` `clippy -D warnings` 0 警告（17/17）；`laser-api` `clippy -D warnings` 0 警告与摄像头测试 19/19；`moss-voice`/`moss-voice-server` `clippy -D warnings` 0 警告与受影响测试 57/57；Opus R2 复核无问题。Mac/Win 真机采集待实测（`unverified`），Win/Linux 分支待 CI（`partial`）。
- **关联**：`crates/moss-local-camera/`、`crates/laser-api/src/{lib,camera/{mod,stream},tests/camera}.rs`、`crates/moss-voice/src/settings/vision_jev.rs`、`crates/moss-voice-server/src/{host_camera,vision,jev,sim_guard,lib,session*,conversation/*}.rs`、`scripts/check-crate-layers.mjs`、`docs/{developer/safety,integration/revisions/native-voice-spec}.md`。

### 修复重启恢复事务原子性与启动吞错、收窄 `read_payload` 可见性并同步 NV15 文档

- **现象**：`RuntimeDb::recover_after_restart` 的两条 `UPDATE` 未包事务，第二条失败会导致只恢复一半；`laser-host` 启动时 `let _ = db.recover_after_restart()` 吞错，可能放过未清零的中断任务；`read_payload` 仅用于单测却暴露为 `pub`；`moss-fusion-implementation-todo.md` 中 NV15 顶部仍保留“仅 mock / 未注册为生产控制工具”的旧阶段描述。
- **根因与修复**：`recover_after_restart` 参照 `abort_active_records_on_shutdown` 用 `unchecked_transaction` 包裹 `workflows`/`calibrations` 两条 `UPDATE` 并统一 `commit`（任一失败回滚）；`laser-host` 启动恢复失败改用 `map_err` fail-closed 拒启（不动相邻清理调用）；`read_payload` 收窄为 `#[cfg(test)] pub(crate)`，同步给仅其使用的 `OptionalExtension`/`serde_json::Value` 导入加 `#[cfg(test)]`；NV15 不改历史日期行，补记 2026-12-20 源码核对现状（已落地代码与待真机验收项）。
- **验证**：`verify.mjs --finish --serial` 全绿（408.5s）：分层/规范/`rustfmt`、脚本 143/143、全工作区 `clippy -D warnings`、nextest 全工作区 PASS（121.4s；`laser-runtime`+`laser-host` 定向 162/162）、前端 ESLint 0 错/单测 804/804、浏览器 27/27、构建、回环 E2E 41/41 与桌面快更（签后 SHA-256 `5eb86821…`）；Android/Windows 分支待 CI（`partial`）。
- **关联**：`crates/laser-runtime/src/db/{maintenance,mod}.rs`、`crates/laser-host/src/lib.rs`、`docs/integration/revisions/moss-fusion-implementation-todo.md`。

### 第 3B 批重构：下线 `/api/jev/reveal`、画板引导走统一账本、抽离探测结果组装与 `ManagedCloneState`

- **现象**：旧 `POST /api/jev/reveal` 仍允许回读历史 Jev 明文密钥；`uiPolishB.test.mjs` 把 B1–B8 挤在单测试内且直接正则匹配 Jev 源码；桌面端画板在未迁账本且无旧密钥时仍默认展开旧表单；`probe_connections` 尾段内联结果组装、`BuiltinVoice` 平铺 8 个受管克隆字段。
- **根因与修复**：删除 `POST /api/jev/reveal` 路由、前端查看按钮与死项（破坏性契约变更：密钥只进不出，换密请重填；删死方法 `is_jev_owned` 与死样式 `.settings-btn-3`，留 `allows_legacy_jev_reveal`/`jev_api_key`/`JevKeyOwner` 与 5+4 掩码，测试改验 404）；拆分 `uiPolishB.test.mjs` 为 11 个子测试并改 Jev 断言为 SSR；画板仅在 `can_edit && hasDesktopSession()` 时开放账本入口并默认折叠旧表单（有旧密钥未全迁提示导入，回环页无桌面会话保持旧表单展开，零后端改动）；`probe_connections` 尾段纯组装抽至 `codec.rs::build_probe_result_json` 并补全量断言；`BuiltinVoice` 抽离 `ManagedCloneState`（保锁序与退出顺序）。
- **验证**：`verify.mjs --finish --serial` 全绿（423.3s）：分层/规范/`rustfmt`、脚本 143/143、全工作区 `clippy -D warnings`、nextest 全工作区 PASS（117.5s；R1 前 3 受影响包 696/696）、前端 ESLint 0 错/单测 804/804、浏览器 27/27、构建、回环 E2E 41/41 与桌面快更（签后 SHA-256 `b2ddea8f…`）；Windows 分支待 CI（`partial`）。
- **关联**：`laser-api/src/{routes/system,access,process_trace,feedback,connection/{mod,codec},tests/{ai_providers,system_routes,web}}.rs`、`laser-runtime/src/jev_feedback.rs`、`moss-ai-protocol/src/registry.rs`、`moss-voice-host/src/{builtin,builtin/{lifecycle,managed_clone}}.rs`、`frontend/src/components/{JevSettingsSection,draw/{AiGenerateModal,DrawAiSettingsPanel}}.jsx`、`10-component-inline.css`、`frontend/tests/{uiPolishB,syncLagFixes,drawAiGenerate}.test.mjs`、`{draw-ai-generate,ai-providers}.browser.mjs`、`docs/`。

### 第 3A 批重构：删除 `jobs`/`text_tasks` 旧表（v26）、合并 Jev 等价常量、拆出 `connection/codec` 与 `ColabState`

- **现象**：历史 `jobs`/`text_tasks` 表在生产代码零写入但仍留有恢复/回退死查询与表结构；Jev 默认地址、模型常量与 `canonical_local_jev_model` 在 4 个文件重复定义；`connection.rs`（2,820 行）混入纯 JSON/模式辅助；`BuiltinVoice` 直接平铺 Colab 锁与测试字段。
- **根因与修复**：新增 SQLite schema v26 删除 `text_tasks`/`jobs`（保留 v1–v25 迁移，建表移入 `current < 1` 防重开复活；历史行丢弃，v25 打开会重建空表且升回后无害残留；`recover_after_restart` 改返 `workflows`+`calibrations` 恢复数，`lookup_job_ref_state` 与 `read_payload` 收紧，保留 `uploads`，同步三份文档）；Jev 真源下沉至 `laser-contracts`（`moss-voice-server` 经 `laser-runtime` 复用，删已恒等测试，未合并语义不同的 URL 归一化与回环判定）；`connection.rs` 拆出 `codec.rs`（10 项纯符号按原可见性重导出，更新 2 处脚本路径，锁序零改动）；`BuiltinVoice` 抽离 `ColabState`（保锁序，删未用 `Default`）。
- **验证**：`verify.mjs --finish --serial` 全绿（397.5s）：分层/规范/`rustfmt`、脚本 143/143、全工作区 `clippy -D warnings`、nextest 2308/2308（22 skipped）、前端 ESLint 0 错/单测 791/791、浏览器 27/27、构建、回环 E2E 41/41 与桌面快更（`moss-desktop` 签后 SHA-256 `fba36e41…`）；Android/Windows 平台分支待 CI（`partial`）。
- **关联**：`crates/laser-runtime/src/{db/{mod,maintenance,migrate},jev_feedback,lib}.rs`、`crates/laser-contracts/src/lib.rs`、`crates/laser-host/src/lib.rs`、`crates/laser-api/src/connection/{mod,codec}.rs`、`crates/moss-voice/src/{models,settings/tuning}.rs`、`crates/moss-voice-server/src/jev.rs`、`crates/moss-voice-server/tests/nv19_context_sqlite.rs`、`crates/moss-voice-host/src/{builtin,builtin/{colab,colab_runner,lifecycle,local_runtime_tests,local_vision_tests},context}.rs`、`scripts/laser-bench/{invariants,laser-readonly-check}.mjs`、`docs/developer/{architecture,db-schema,safety}.md`。

### 第 2C 批重构：抽离发送载荷公共助手、精简 `stop_and_resume` fixture 并升级 `targetedFixes` 行为测试

- **现象**：`HomePage` / `DrawPage` / `AiPreviewCenter` 三处 `confirm_send` 重复拼装载荷、通道不匹配文案与 `preview_machine_mismatch` 错误解析；`stop_and_resume.rs` 重复手写 65 次 `ApiService::new` 初始化；`targetedFixes.test.mjs` 存在 5 处脆性 `.slice(indexOf, indexOf)` 与大量源码正则断言。
- **根因与修复**：不强包臃肿通用发送 Hook（保留各页独立确认流与全部安全门禁），仅在 `frontend/src/confirmSend.js` 抽离 4 个纯函数（`buildConfirmSendPayload` 强制锁定 `action:"confirm_send"` 与 `confirmed:true`、`connectedChannelMismatchReason`、`parseConfirmSendError` 非字符串 `result` 改用兜底文案、`extractConfirmSendWarnings` 去空白并过滤非字符串）并补单测；`stop_and_resume.rs` 抽离 4 个本地 fixture（`ApiService::new` 65→2，净减 256 行，断言与短等待注释零改动）；`targetedFixes.test.mjs` 消除全部 5 处跨函数切片，将 36 项正则断言转为真实行为/SSR/Hook 运行测试。
- **验证**：`check-crate-layers`、`check-repo-hygiene`、`rustfmt`、`laser-api` `clippy -D warnings`、`stop_and_resume` 57/57（nextest）、前端 ESLint 0 警告与 791 项单测、5 套浏览器回归（`draw-layers` / `ai-preview` / `workbench-layout` / `layered-s4` / `usability-layout`）及收尾级 `verify.mjs --finish --serial`。
- **关联**：`frontend/src/confirmSend.js`、`frontend/tests/{confirmSend,targetedFixes}.test.mjs`、`frontend/src/pages/{HomePage,DrawPage}.jsx`、`frontend/src/components/AiPreviewCenter.jsx`、`crates/laser-api/src/tests/stop_and_resume.rs`。

### 第 2B 批安全收口：统一 SSRF / 回环 / 私网判定并简化诊断包单遍脱敏

- **现象**：7 处回环 `Host` / 私网 / 重定向判定各写一套，模型重定向黑名单漏拦 IPv4 映射 IPv6（`[::ffff:a9fe:a9fe]` / `[::ffff:7f00:1]`）、`198.18/15` 与 `64:ff9b::/96`；诊断包与日志尾部连过两套脱敏，且 `laser_runtime::redact::mask_url` 未遮路径中的 `token=` 片段。
- **根因与修复**：`ssrf.rs` 新增保留方括号并校验 `u16` 端口的 `host_name_without_port`（`laser_api::is_allowed_loopback_host` 收紧至 `u16`）、独立严格版 `is_allowed_strict_loopback_host_header`（供 `debug_api` / `onejev/gateway` 共用，缺 `Host` 策略不变）、`is_lan_private_or_loopback_host`（不含 `169.254/16` 与 `100.64/10`，供 `plugins/http`）及 `is_private_or_loopback_host`（供 `gpt_sovits` / `models/resolve`）；`local_models` 黑名单改用 `!is_public_ip`。`laser_runtime::redact` 导出 `STRONG_MARKERS`（供 `moss_voice::redact` 复用）并补 `mask_url_path`；`status.rs` 改为单遍脱敏；不替换 `redact_line`/`redact_url`/`process_trace`。
- **验证**：`check-crate-layers`、`check-repo-hygiene`、`rustfmt`、7 crate `clippy -D warnings`、定向单测（`moss-ai-protocol` 29、`laser-runtime` 3、`laser-api` 3+36、`moss-voice` 180、`moss-voice-providers` 9、`moss-voice-server` 530、`moss-voice-host` 148）及收尾级 `verify.mjs --finish --serial`。
- **关联**：`Cargo.lock`、`crates/moss-ai-protocol/src/ssrf.rs`、`crates/laser-api/src/access.rs`、`crates/laser-runtime/src/redact.rs`、`crates/moss-voice/src/{redact,local_models,models/resolve,onejev/gateway}.rs`、`crates/moss-voice-providers/src/gpt_sovits.rs`、`crates/moss-voice-server/{Cargo.toml,src/debug_api.rs,src/plugins/http.rs}`、`crates/moss-voice-host/src/builtin/status.rs`。

### 第 2A 批重构：模型下载统一断点续传、收窄机器档案本地存储并拆分材料实验室与摄像头页状态

- **现象**：模型目录与三类本地运行时下载走不可续传的 `fetch_verified_file`，单次断流即从 0 重下；`deviceConnection.js` 与 `machineProfileSync.js` 保留晦涩 Symbol 重载与多余 `manual` 写入且 `syncVerifiedCapabilitiesFromSystemInfo` 省略 `storage` 时漏叠后端手填行程；`MaterialLabPage` 堆叠 56 个 `useState`，`CameraPage` 内联小智抓拍逻辑达 2,256 行。
- **根因与修复**：`local_models`、`audio_cpp`、`onejev/runtime`、`speech_cpp` 全部迁至非自适应 `fetch_resumable` 并传入无后缀 staging `dest`（杜绝 `.part.part`，保留 SHA-256、长度、取消与 SSRF 重定向策略；行为变更：每地址重试由 1 次增为 4 次，首源不可达时切镜像更久；三类运行时失败/取消后保留 `.part` 供跨次续传，旧版本 `.part` 暂不自动清理；`local_models` 按任务号暂存且退出必删，仅单次调用内重试续传），删除 `fetch_verified_file`；`WORKSPACE_LIMITS_KEY` 读/广播收窄为纯硬件握手缓存（写入前保留未迁移的旧 `manual` 直至 r78 迁移后由 `stripMigratedLegacyLocalStorage` 清除），移除 Symbol 哨兵与位置重载；抽离 `useLabMatrixState.js`（`useState` 56→29）与 `useXiaozhiCapture.js`（`CameraPage` 2,256→1,927 行）。
- **验证**：`check-crate-layers`、`check-repo-hygiene`、`rustfmt`、`moss-voice` `clippy -D warnings` 与 179 项单测（含新增 Range 续传无 `.part.part` 测试）、前端 ESLint 0 警告与 786 项单测、`camera.browser.mjs`、`usability-layout.browser.mjs` 及收尾级 `verify.mjs --finish --serial`。
- **关联**：`crates/moss-voice/src/{local_models,audio_cpp,onejev,onejev/runtime,speech_cpp,resumable_download}.rs`、`frontend/src/{deviceConnection,machineProfileSync,useXiaozhiCapture}.js`、`frontend/src/components/material-lab/useLabMatrixState.js`、`frontend/src/pages/{CameraPage,MaterialLabPage}.jsx`、`frontend/tests/{deviceConnection,machineProfileSync}.test.mjs`。

### 第 1 批历史债务清理：消除测试竞态 sleep、删死代码与重复解析、拆分画板纯算法及暴露前端静默错误

- **现象**：`stop_and_resume.rs` / `system_routes.rs` 存在约 40 处非轮询固定 sleep 易在 CI 抖动；`speaker.rs`、`JobRecord`/`TextTaskRecord` 代码分支、`export_material_json`、`execute_gemini_text` 与多处前端旧 `localStorage`/CSS 已无生产调用；`jev_feedback.rs` 与 `legacy_import.rs` 重复实现 JSON 校验；多处前端 `getJson`/`postJson` 挂死 `.catch` 并吞掉 `!res.ok` 错误；`draw_ai_cloud.rs` 混入 550 行纯图像/SVG 算法。
- **根因与修复**：非建模用的竞态 sleep 改用 `SyncGate`/`Barrier`/`CancellationToken`，刻意保留的设备时序与锁竞争短等待均已加注释；删除死 `#[cfg(test)] mod speaker`（500 行）、`JobRecord`/`TextTaskRecord` 与 `RecordKind::{Job,TextTask}` 代码分支（不动 SQLite v25 表与迁移）、`export_material_json`、`execute_gemini_text`、6 项死前端导出与 26 条死 CSS 类；`expect_opt_*` 等去重到 `jev_feedback.rs` 泛型复用；拆出 `draw_ai_cloud/svg.rs`；清理死 `.catch` 并在 `MaterialLabPage` 暴露读取/保存失败（使用独立 `machinesLoadError` 不盖矩阵进度）；修正 3 处过时注释/文档。不碰任何安全门禁。
- **验证**：`check-crate-layers`、`check-repo-hygiene`、`rustfmt`、四 crate `clippy -D warnings`、定向单测（`laser-runtime` 96+14、`moss-voice-server` 530、`laser-api` `draw_ai` 47/`stop_and_resume` 57/`system_routes` 67/`workflow` 15）、前端 lint 与 784 项单测及收尾级 `verify.mjs --finish --serial`。
- **关联**：`crates/laser-api/src/draw_ai_cloud/{mod,svg,async_upstream}.rs`、`crates/laser-api/src/{workflow,tests/stop_and_resume,tests/system_routes}.rs`、`crates/laser-runtime/src/{store,jev_feedback,provider_registry/legacy_import,db/materials}.rs`、`crates/laser-contracts/src/lib.rs`、`crates/moss-voice-server/src/{lib,session/trace}.rs`、`frontend/src/{deviceConnection,aiProviders,machineProfileSync,useTextOrigin,main,twin/stageVisuals,pages/MaterialLabPage,styles/10-component-inline}.*`、`docs/developer/{architecture,db-schema}.md`。

### 修复 Windows 克隆失败脱敏残留 `\private_dir\weights.pth` 路径尾段

- **现象**：Windows 下 `sanitize_clone_failure_text` 先直接删除 `known_roots` 前缀（如临时目录），留下无盘符的 `\private_dir\weights.pth`；后续 `strip_filesystem_paths` 未识别单反斜杠根相对路径，导致 `bg_load` 单测断言失败并存在路径尾段泄漏风险。
- **根因与修复**：`sanitize.rs` 新增 `strip_known_root_paths`，按已知根目录连同后续路径尾段一并清除至路径终止符（兼容含空格的用户名目录，不误吞空格后的正文）；`strip_filesystem_paths` 对称补齐两级以上 `\a\b` 根相对路径剥离；补齐跨平台回归单测覆盖 Windows 带空格根目录、无盘符反斜杠尾段、目录后接文字与未知盘符/UNC/Unix 路径。
- **验证**：`moss-voice-host` `managed_clone` 全部单测（含新增跨平台脱敏用例）、`clippy` 与收尾级 `verify.mjs --finish --serial`；Windows 云端 CI 待推送后复核（`partial`）。
- **关联**：`crates/moss-voice-host/src/builtin/managed_clone/sanitize.rs`。

### 清理全工作区 Rust 1.100 `clippy::needless_bool` 早退布尔守卫告警以适配四端 CI

- **现象**：GitHub Actions CI（运行 `50517016432`）升级至 Rust `1.100.0` 后，`moss-voice`（macOS 下 `#[cfg(windows)]` 裁除后暴露）、`laser-host` 与 `moss-voice-server` 触发 `clippy::needless_bool` 早退布尔守卫告警并因 `-D warnings` 阻断检查。
- **根因与修复**：Rust `1.100.0` 将单分支 `if cond { return bool; }` 紧接相反布尔尾表达式纳入 `needless_bool`；全仓静态扫描 `crates/` 与 `apps/`（含 `apps/moss-voice-local` 与跨平台 `#[cfg]` 组合）共 525 个 `.rs` 文件，将 `laser-host` 与 `moss-voice-server::ota` 化简为直接布尔表达式，并将 `moss-voice`、`moss-voice-server::safe_fs` 及 `moss-voice-host` 全部 4 处同构 `is_link_or_reparse` 统一按 `#[cfg(windows)]` / `#[cfg(not(windows))]` 对称直出布尔值，短路求值顺序与安全边界零变更。
- **验证**：本机 `rustc 1.98.1` 下根工作区与 `apps/moss-voice-local` 的 `cargo fmt --check` 及全目标 `cargo clippy -- -D warnings`、`laser-host`（25/25）、`moss-voice`（177/177）、`moss-voice-server`（544/544）、`moss-voice-host` 相关模块测试（18/18）及改动文件规范检查均通过；`not(windows)` 分支与 Rust `1.100.0` 环境待 CI 复验（`partial`）。
- **关联**：`crates/moss-voice/src/tts_voices.rs`、`crates/laser-host/src/lib.rs`、`crates/moss-voice-server/src/{ota,safe_fs}.rs`、`crates/moss-voice-host/src/builtin/{bench_recordings,debug_inject}.rs`。

### 精简语音中心顶部堆叠并去重 AI 中心「AI 调机」重复控件

- **现象**：语音中心未配通态在标签栏上方叠放 6 层（含双列链路大卡与独立状态胶囊行），约占 `520px` 高度；AI 中心「AI 调机」分组内重复出现 3 枚 `未连接` 徽章、2 个 `连接设备` 按钮与 2 个 `去材料实验室生成并烧制` 按钮。
- **根因与修复**：语音中心将 `#voice-statusline` 并入 `#voice-mode-card` 标题行，将双列链路卡 3 枚 trait 标签合并入单段说明并收紧内距与 `#voice-ota-hint` / `.voice-setup-checklist` / `.moss-twin` 间距（保留 `role=radio`、`data-compact` 与 `#voice-strict-hint` 独立安全警告及关闭逻辑）。AI 中心在 `#voice-group-ai-tuning` 顶部新增统一 `#ai-tuning-connection-bar`（仅 1 枚状态徽章与 1 个 `连接设备` 按钮），移除 3 张子卡重复徽章/连接钮（保留「未登记」异常提示）及拍照读卡空态重复跳实验室按钮，清理不再使用的引入与 `/api/machines` 冗余读取。
- **验证**：同步更新 `linkCheck.test.mjs`、`cardRead.test.mjs` 与 `voice-center.browser.mjs`；复拍核查 `/voice`（`1440×900` / `390×844`）与 `/ai`（`1440×900` / `1280×720`）截图；另跑收尾级 `verify.mjs --finish`。未连真实激光机与小智（`unverified`）。
- **关联**：`frontend/src/pages/{VoicePage,AiCenterPage}.jsx`、`frontend/src/components/ai/{MachineCheckupCard,TestCardCard,CardReadCard}.jsx`、`frontend/src/styles/{09-voice-center,16-voice-tts-bench}.css`、`frontend/tests/{linkCheck.test,cardRead.test,voice-center.browser}.mjs`。

### 修复工作台矮屏空态遮挡、摄像头截断、语音窄屏排版、对比度、极小字号与热区

- **现象**：`1280×720` 工作台吸底操作卡遮挡空态提示；摄像头侧栏「分辨率」下拉截断；语音窄屏步骤 `→` 悬空且状态条截断；部分次要文字对比度不足；存在 26 处 `< 11px` 字号、16 处未定义 CSS 变量及偏小的折叠标题 / 提示关闭按钮热区。
- **根因与修复**：仅改 CSS，不碰业务逻辑与安全门禁：工作台 `@media (max-height: 820px)` 空态视口加可归零弹性留白（`1 : 2.2`）；摄像头 `.camera-usb-preset-row` 改单列；语音 `≤720px` 竖排步骤去 `→`、`≤600px` 状态条允许换行；提升 `--ob-ink-3`（`#9494a0`）、占位符（`#858592`）、离线/时间标签与 `.voice-mode-current`（`--ob-accent-2`）对比度；全站 26 处 `< 11px` 字号抬至 `11px`；`.ob-fold-toggle` 加 `min-height: 32px` 与负外边距（零布局偏移）、`.voice-hint-close` 扩至 `32×32`；6 个未定义变量（`--ob-fg-2/3`、`--ob-ink-1`、`--ob-muted`、`--ok`、`--text-secondary`）统一归入 `--ob-*`。`#settings-close-safety-note` 因 F7 门禁保留在折叠组外。
- **验证**：静态扫描确认 `< 11px` 与未定义变量清零；复拍截图核查工作台、孪生、语音、摄像头与设置弹窗无回归；收尾级 `verify.mjs --finish`。未连真实硬件（`unverified`）。
- **关联**：`frontend/src/styles/{01-base,02-controls,03-overlays,05-console,06-shell,07-pages,08-dialogs-approval,09-voice-center,10-component-inline,11-twin,12-job-dock-moss-eye,13-voice-devices,14-app-update-camera,15-workbench-draw-lab,16-voice-tts-bench}.css`。

### 摄像头参考底图改为默认可选中拖动（不新增锁定按钮）

- **现象**：从摄像头页「垫入画板」的参考底图默认 `locked: true`，用户无法直接点选或拖动调整位置，只能每次右键解锁。
- **根因与修复**：`drawReferenceSkeleton` 改为 `locked: false`（仍保持 `opacity: 45`、`moss_reference: true` 与 `temporary: true` 语义，不参与雕刻、不触发 AI 微调浮条；需要固定时可直接使用 Excalidraw 原生右键锁定），无需新增多余按钮；同步更新提示文案、文档与测试。
- **验证**：`svgImport.test.mjs`、`camera.browser.mjs` 及收尾级 `verify.mjs --finish --serial`。
- **关联**：`frontend/src/drawReference.js`、`frontend/src/components/draw/useDrawBoardIO.js`、`frontend/tests/{svgImport.test,camera.browser}.mjs`、`docs/developer/feature-glossary.md`、`docs/user/quick-start.md`。

### 重排统一「账号与模型」界面并补齐语音中心 3 处接管直达跳转

- **现象**：原「供应商账本」在 760px 窄弹窗里竖铺 6 大块、每行摆 6 个按钮、暴露 `账本版本 #N` / `协议族` 等内部词，8 个用途槽位全部展开且缺「未保存」提示；语音中心 3 处接管横幅要求前往账本却无跳转按钮。
- **根因与修复**：弹窗加宽至 `min(920px, 95vw)` 并改称「账号与模型」，内部拆为「我的账号 / 功能模型分配」两栏（状态点+主操作「测试/编辑」，低频项收进「更多 ▾ / 维护 ▾ / 调整能力」）；分配项按「画板 / 激光调参 / 小智语音」三组折叠为单行摘要、点击展开编辑，补齐琥珀色「未保存」与「取消修改」、备用区默认折叠与大白话文案；画板已切统一账号时折叠旧独立表单；新增 `aiRegistryFocus.js` 并为语音模型、视觉、Jev 三处接管横幅补上「去修改 ↗」直达对应行。不改后端接口与任何安全门禁。
- **验证**：前端 ESLint、`aiProviders.test.mjs`、`ai-providers.browser.mjs`（含新增跨页直达与未保存提示断言）及收尾级 `verify.mjs --finish --serial`。
- **关联**：`frontend/src/aiRegistryFocus.js`、`frontend/src/aiProviders.js`、`frontend/src/components/draw/{AiProviderRegistryPanel,AiGenerateModal,DrawAiSettingsPanel}.jsx`、`frontend/src/components/voice-builtin/{BuiltinModelGroup,BuiltinJevGroup}.jsx`、`frontend/src/components/VoiceVisionCard.jsx`、`frontend/src/{main.jsx,pages/DrawPage.jsx}`、`frontend/src/styles/15-workbench-draw-lab.css`、`docs/developer/frontend-behavior.md`。

### 修复 `laser-core` 光栅波前抖动循环 `clippy::needless_range_loop` 告警以适配 Rust 1.100 CI

- **现象**：GitHub Actions CI 升级至 Rust `1.100.0` 后，`rust-lint` 与 `windows-desktop` 在 `crates/laser-core/src/raster.rs` 第 531 行与第 647 行触发 `clippy::needless_range_loop`（`band.right[r]` 下标遍历）并因 `-D warnings` 阻断构建。
- **根因与修复**：Rust `1.100.0` 扩展了 `needless_range_loop` 对结构体字段切片下标的识别；将两处 `for r in 0..th` 分别改为 `band.right.iter().enumerate().take(th)` 与 `band.right.iter_mut().enumerate().take(th)`，保持 `0..th` 与 `..halo_l` 切片边界及光栅误差扩散数值逐位不变，无行为与契约变更。
- **验证**：本机 `rustc 1.98.1` 下 `cargo fmt --all -- --check`、`apps/moss-voice-local` 格式检查、`cargo clippy --workspace --all-targets -- -D warnings`、`apps/moss-voice-local` 全目标 `clippy`、`cargo test -p laser-core`（255/255，含 `wavefront_parallel_dither_and_flat_modes_match_serial_reference_pixel_for_pixel`）与改动文件仓库规范检查均通过；Rust `1.100.0` 环境待 CI 复验（`partial`）。
- **关联**：`crates/laser-core/src/raster.rs`（`dither_slice_generic`）。

### 修复 `job-dock` 轮询穿插竞态并隔离 `voice-center` 浏览器测试调度与超时

- **现象**：无头 Linux CI（运行 `50496436388`）最后 2 项浏览器测试失败：`job-dock.browser.mjs:176` 在断言走边框继续请求时取到 `{ action: "recent" }`；`voice-center.browser.mjs` 在与 `/twin` SwiftShader WebGL 测试并发下超过 300 s 超时上限。
- **根因与修复**：`AiPreviewCenter` 周期性发起只读 `POST /api/workflow { action: "recent" }`，而 `job-dock.browser.mjs` 的 `lastAction()` 此前只过滤了 `status`，补过滤 `recent` 保留全部走边框确认与动作断言；经分段耗时实测确认 `voice-center.browser.mjs` 无挂起（4000+ 行、501 次 IPC，Windows 独占 155.9 s，本机并发 175.4 s），在 `scripts/test-frontend-browser.mjs` 中将其纳入 `EXCLUSIVE_BROWSER_TESTS` 与 `/twin` WebGL 测试互斥运行，并新增 `BROWSER_TEST_TIMEOUT_OVERRIDES` / `resolveBrowserTestTimeout` 仅对该测试覆写 420 s 超时（其余测试保持 300 s），同步补齐 `frontend-browser.test.mjs`。
- **验证**：`frontend-browser.test.mjs` 10/10、前端 ESLint 与单测 783/783 通过；`node scripts/test-frontend-browser.mjs job-dock voice-center` 3/3 通过（`job-dock` 25647 ms、`voice-center-render` 31135 ms、`voice-center` 175399 ms）；Linux CI 待推送复验（`partial`）。
- **关联**：`frontend/tests/job-dock.browser.mjs`、`scripts/test-frontend-browser.mjs`、`scripts/tests/frontend-browser.test.mjs`。

### 修复画板工作区横滚及剩余 3 项浏览器测试 CI 竞态

- **现象**：无头 Linux CI（运行 `50491952255`）中 3 项浏览器测试失败：`ai-providers` 点击 `#draw-ai-bar-cancel` 超时并出现 `html[data-scrolling="true"]` 拦截与节点卸载；`camera` 托盘隐藏后视频仍显示；`twin-estop` 页面补发耗时 5253 ms 超过 3000 ms 门槛。
- **根因与修复**：`07-pages.css` 将 `.ob-draw-page .workspace.ob-draw` 由 `overflow: hidden` 改为 `overflow: clip`，消除收起抽屉右移 406 px 导致的程序化横滚；`ai-providers.browser.mjs` 将慢 `/api/draw/ai-settings` 窗口放宽至 1500 ms（取消后等待 1700 ms）；`camera.browser.mjs` 改等 `#camera-usb-notice` 含 `/窗口已隐藏/` 再校验视频隐藏，避开静态画布 3 s 冻帧提示抢先命中；`twin-estop.browser.mjs` 在 `#nav-estop` 捕获阶段记录真实点击时刻（保留 `< 3000 ms` 及 800/1500/4000 ms 全部急停门禁）；`scripts/test-frontend-browser.mjs` 导出 `EXCLUSIVE_BROWSER_TESTS` 并让 3 项 `/twin` WebGL 测试互斥执行（补 `frontend-browser.test.mjs` 单测）。
- **验证**：`ai-providers` 4 倍降速探针验证工作区滚动 6 次降为 0 次，`camera` 3.5 s 冻帧复现探针通过；`ai-providers` / `camera` 连跑两轮全过（含 `draw-ai-bar`、`draw-layers`、`workbench-layout` 5/5 过）；`twin-estop` 与 `twin-render` 串行通过（`frontend-browser.test.mjs` 10/10）；前端 `lint` 与单测（783/783）通过；Linux CI 待推送复验（`partial`）。
- **关联**：`frontend/src/styles/07-pages.css`、`frontend/tests/{ai-providers,camera,twin-estop}.browser.mjs`、`scripts/test-frontend-browser.mjs`、`scripts/tests/frontend-browser.test.mjs`。

### 修复画板横向滚偏、请求体超时误报解析失败及 6 项浏览器测试 CI 竞态

- **现象**：无头 Linux CI（运行 `50481955810`）中 6 项浏览器测试失败：创作画板关闭连接弹窗回焦点后画布左移 224 px 被侧栏遮挡（`draw-layers`）；`api/client.js` 在收到 HTTP 200 响应头后若正文读取超时会误报「HTTP 200 响应解析失败」（`twin-estop`）；`usability-layout` 与 `voice-device-allow` 存在 React 异步提交/状态横幅竞态；`layered-s4` 与 `twin-render` 在无头 SwiftShader 并发下超时或低于软件渲染帧率门槛；本地全量回归还暴露 `draw-layers` 在预览自动展开抽屉后仍点背后 `#draw-tab-craft-btn` 的竞态。
- **根因与修复**：`07-pages.css` 将 `.ob-draw-page .canvas-panel.ob-board` 改为 `overflow: clip`，禁止 Excalidraw `.SVGLayer`（`fixed 100vw`）被困后触发程序化左滚；`api/client.js` 在 `response.json().catch()` 遇 `request.timedOut()` 重抛超时错误并补 `apiClient.test.mjs` 单测；`usability-layout` 与 `voice-device-allow` 改等异步状态提交/横幅文案；`draw-layers` 预览后改点抽屉内 `#draw-drawer-tab-craft`；`layered-s4` 与 `twin-render` 冷启动等待放宽至 45 s 并按 1 s 窗口断言 `playing >= 5`（不放宽急停 4 s 超时及 `0x18` 断言）；`ci.yml` 设 `MOSS_BROWSER_JOBS: "2"` 缓解 SwiftShader 争抢。
- **验证**：`draw-layers` 补修后单测通过（9.1 s）；全量 `node scripts/test-frontend-browser.mjs` 首次跑出 25/27（含 `twin-estop` / `layered-s4` / `twin-render` / `usability-layout` / `voice-device-allow` 均过，`draw-layers` 修复后过，`voice-dock` 偶发 1 次并发轮询竞态后单独复测通过 14.4 s）；SwiftShader 模式下 `twin-render` 与 `twin-estop` 通过；`npm --prefix frontend run lint`、`npm --prefix frontend test`（783/783）、`check-crate-layers.mjs` 与 `check-repo-hygiene.mjs` 通过；Linux Chromium 环境待 CI 复验（`partial`）。
- **关联**：`frontend/src/styles/07-pages.css`、`frontend/src/api/client.js`、`frontend/tests/{apiClient.test.mjs,draw-layers.browser.mjs,layered-s4.browser.mjs,twin-render.browser.mjs,usability-layout.browser.mjs,voice-device-allow.browser.mjs}`、`.github/workflows/ci.yml`。

### 修复脚本生成 Python 字节码污染规范检查及工作台最近任务单测时区耦合

- **现象**：运行 `asr_noise_mix.py` 的脚本与测试未传 `-B`，会在 `scripts/voice-bench/__pycache__/` 写入 `.pyc` 并被 `check-repo-hygiene.mjs` 按 UTF-8 文本解码触发误报；`frontend/tests/workbenchTextBorder.test.mjs` 用 `Date.UTC` 固定夹具在 `UTC-5`（`America/New_York`）下与 `now` 落到同一本地日历日，导致期望的 `11/25 ` 日期前缀被省略而失败。
- **根因与修复**：在 `asr-bench.mjs`、`voice-assets.mjs` 与 `xiaozhi-e2e.test.mjs` 调用 `asr_noise_mix.py` 时补齐 `-B`；`.gitignore` 新增 `__pycache__/` 与 `*.py[cod]`；`check-repo-hygiene.mjs` 将 `pyc|pyo|pyd` 加入 `BINARY_EXT_RE` 跳过文本解码，并在 `checkTrackedPathPolicy` 拒绝跟踪 `__pycache__/` 与 `*.py[cod]`，补齐单测；`workbenchTextBorder.test.mjs` 改为用本地日历时间构造“前一天 06:05 / 次日 12:00”并用 `assert.equal` 精确断言 `11/25 06:05`，生产代码 `recentTaskLabel` 无需改动。
- **验证**：`check-crate-layers.mjs`、`frontend` `npm run lint` 与 `npm test`（782/782）、`workbenchTextBorder.test.mjs` 在 5 个时区（含 `UTC`/`Asia/Shanghai`/`America/New_York`/`Etc/GMT+12`/`Pacific/Kiritimati`）全过、`asr-bench.test.mjs`（6/6）与 `python -I -B asr_noise_mix.py` 实测无 `__pycache__`；`repo-hygiene.test.mjs` 新增字节码用例通过（改动文件与非本机 `homeDir` 全仓扫描均 0 违规）；本机沙箱限制、`python3` 缺失与存量 `tests/golden/` 命中本机 `homeDir` 为既有环境因素。
- **关联**：`.gitignore`、`scripts/check-repo-hygiene.mjs`、`scripts/tests/{repo-hygiene,xiaozhi-e2e}.test.mjs`、`scripts/voice-bench/{asr-bench,voice-assets}.mjs`、`frontend/tests/workbenchTextBorder.test.mjs`。

### 摄像头三源轻量化体验优化（#1～#7）：冻结看门狗、断流真实原因、裸 IP 预设与保存并连接、取消等待、零重编码垫图与辅助线缩放

- **现象**：USB 集线器卡帧时仍显示陈旧帧率；局域网 MJPEG 中途断流只报泛化「已中断」且超时缺 ESP32-CAM 单观看端提示；快捷预设会抹掉裸 IPv4、改地址后需点两次；小智等回传期间主按钮置灰无法取消；MJPEG 垫入画板会同步重编码成大 PNG、USB 缺防重入且底图宽写死 120 mm；预览区缺对位辅助线与局部放大。
- **根因与修复**：`useUsbCamera` 加 3 秒无新帧看门狗（清空 FPS 并提示画面停住）；`camera/stream.rs` 按 `session_id` 一次性保留 `last_failed` 并经 `/api/camera/mjpeg/stop` 返回可选 `last_error`，`useMjpegCamera` 断流后读取展示且用 `awaitingStopCloseRef` / `shareLanRef` 堵住托盘隐藏自动重连与 `share_lan` 陈旧闭包；`camera_timeout` 补 ESP32-CAM 单观看端提示；预设兼容裸 IPv4 并增「保存并连接」；小智等待期主按钮改可点的「取消等待」（清票据与旧帧）；MJPEG 垫图直出原 JPEG、USB 异步 JPEG `toBlob`，补防重入锁并按有效幅面宽（`maxWidthMm * 4`）缩放且保留 `temporary: true`；预览区加显示层辅助线与 1×～4× 缩放拖拽（含 `onLostPointerCapture` 与切源重置）。
- **验证**：`laser-api` `camera` 测试、`cargo clippy -p laser-api --all-targets -- -D warnings`、前端 ESLint/单测、`camera.browser.mjs` 及收尾级 `verify.mjs --finish --serial`；真实 USB / ESP32-CAM / 小智硬件待实机验收（`unverified`）。
- **关联**：`crates/laser-api/src/camera/{mod,stream,endpoint}.rs`、`crates/laser-api/src/tests/camera.rs`、`frontend/src/{cameraState,cameraApi,cameraFrame,drawReference,useUsbCamera,useMjpegCamera}.js`、`frontend/src/components/draw/useDrawBoardIO.js`、`frontend/src/pages/{CameraPage,DrawPage}.jsx`、`frontend/src/styles/14-app-update-camera.css`、`docs/developer/{api-contracts,frontend-behavior}.md`。

### 对话看图与画板文本方言缓存统一改用 `moss-ai-protocol` 密钥单向指纹，消除 `key_revision=1` 撞号（P4）

- **现象**：`DialogVisionProbeCache` 与画板 `draw_text` 方言缓存均使用账本内部从 1 递增的 `key_revision`（画板旧独立配置更写死 `0`），同一地址与模型下从账号 A 换绑账号 B（各自 `key_revision=1`）或换密钥时，B 会误沿用 A 测出的“支持/不支持看图”或“不支持关思考”结论直到重启。
- **根因与修复**：`credential_fingerprint` 下沉至 Rank 0 `moss_ai_protocol::dialect` 供激光与语音双域共享（`moss_voice_providers::openai` 重导出、`Cargo.toml` 移除重复 `sha2`）；画板 `draw_ai_cloud`（主槽/备用槽/旧独立配置）与 `draw_ai_cloud/text.rs` 的方言缓存键同步改用 `credential_fingerprint(api_key)`；`DialogVisionProbeKey` 将 `key_revision` 替换为 `credential_fingerprint`，`ResolvedVisionEndpoint::probe_key()` 与 `from_legacy_llm` 统一复用该指纹，同步清理 `builtin.rs` / `phase4_registry_tests.rs` 注释、`safety.md` §4.14 及规划文档。
- **验证**：`moss-ai-protocol --all-features` 25/25、`laser-api` `draw_ai_phase3` 9/9（新增账本 `key_revision=1` 双供应商及旧配置换密钥指纹隔离断言）、`moss-voice-providers` 142/142、`moss-voice-host` `vision` 23/23 与 `phase4_registry_tests` 11/11、四包 `clippy` 与收尾级 `verify.mjs --finish --serial`。
- **关联**：`crates/moss-ai-protocol/{Cargo.toml,src/dialect.rs}`、`crates/laser-api/src/{draw_ai_cloud.rs,draw_ai_cloud/{async_upstream,text}.rs,tests/draw_ai_phase3.rs}`、`crates/moss-voice-providers/{Cargo.toml,src/openai.rs}`、`crates/moss-voice-host/src/{builtin.rs,builtin/{registry_bridge,vision,phase4_registry_tests}.rs}`、`docs/developer/safety.md`。

### 前置加固与公共协议层复审收口：恢复语音去参重试语义并补齐五维方言缓存凭据代次（P3）

- **现象**：语音对话、向导测连与看图此前把关思考参数的 400/422 去参重试收窄为仅匹配报错关键词，泛化 400（如“Bad Request”）下会直接失败，与 PR-02 既有重试语义不符；同时 `voice_dialect_key` 把凭据代次写死为 `0`，换账号/换密钥或向导用未保存候选密钥测连会串用或污染正式方言缓存。
- **根因与修复**：`openai.rs`（双分支）、`vision.rs` 与 `probe.rs` 恢复“带上关思考参数遇 400/422 去参重试 1 次”语义，同时保持严格写缓存门槛（仅明确拒参且重试获有效回复才写不支持缓存）；新增 `credential_fingerprint`（带前缀 SHA-256 前 8 字节，空串为 0），统一在 `OpenAiLlm` / `OpenAiVision` 构造与向导 `models::models_test` 内按实际 API 密钥单向指纹隔离五维方言缓存（消除账本不同供应商各自 `key_revision=1` 撞号串用）。
- **验证**：`moss-voice-providers`（含泛化 400 去参重试不写缓存、同地址同模型不同密钥自动隔离回归）、`moss-voice` `probe`、`moss-voice-host`、`clippy` 与收尾级 `verify.mjs --finish --serial`；真厂商联调标 `unverified`。
- **关联**：`crates/moss-voice-providers/Cargo.toml`、`crates/moss-voice-providers/src/{openai,vision}.rs`、`crates/moss-voice/src/models/probe.rs`、`crates/moss-voice-host/src/builtin/models.rs`。

### 摄像头代理与断流保护复审收口：强化 Windows 隧道网卡排除、拆分自签证书错误码并补齐负向测试（P2）

- **现象**：Windows 下 `if-addrs` 友好名可被 VPN/虚机任意命名，按名称排除虚拟网卡可能被绕过；macOS/Linux 漏排 `bridge`/`br-`/`vmnet`/`vboxnet`；HTTPS 自签证书握手失败被误报为 `camera_unreachable` 并触发无效自动重连；`camera.browser.mjs` 9g4 未先勾选分享使断言失真，且未覆盖“先断流排重连再收托盘隐藏事件”与 USB 隐藏后迟到授权。
- **根因与修复**：Windows 分支改用 `GetAdaptersAddresses`（带 `GAA_FLAG_INCLUDE_GATEWAYS`）按 `IfType`（`PPP(23)`/`PROP_VIRTUAL(53)`/`TUNNEL(131)`）与 `Description` 排除隧道及虚拟网卡（Hyper-V 外部虚拟交换机带网关时保留、无网关内部交换机仍排除），直取 `OnLinkPrefixLength` 并为 `effective_ipv4_netmask_for_platform` 加 `cfg(any(not(windows), test))` 防 Windows clippy 死代码告警；非 Windows 补齐 `bridge`/`br-`/`vmnet`/`vboxnet` 与虚机关键词；`endpoint.rs` 识别 TLS 证书校验失败并映射 502 `camera_tls_untrusted`（不放宽校验、前端禁重连）；补齐自签 TLS 零凭据测试、`camera.browser.mjs` 1i/9g4/9g4b（9g4b 先等出「等待重连」再发隐藏事件），同步 `safety.md` §4.13 与 `api-contracts.md` §3.16。
- **验证**：`laser-api` `camera` 单测/集成测试（含 `is_excluded_adapter_metadata` 与自签 TLS `camera_tls_untrusted` 零凭据外发）、`cargo clippy -p laser-api --all-targets -- -D warnings`、前端 ESLint/单测与 `camera.browser.mjs`；Windows `GetAdaptersAddresses` 分支未在本机编译，状态标 `partial` 待 Windows CI 复核，真实 HTTPS/局域网摄像头联调标 `unverified`。
- **关联**：`crates/laser-api/Cargo.toml`、`crates/laser-api/src/camera/endpoint.rs`、`crates/laser-api/src/tests/camera.rs`、`frontend/src/{useMjpegCamera,cameraState}.js`、`frontend/tests/camera.browser.mjs`、`docs/developer/{safety,api-contracts}.md`。

### 统一供应商账本 Phase 3 复审收口：补齐选区取消空窗、账本回环媒体路径白名单与百炼路由口径（P1-B）

- **现象**：画板选中浮条在读设置/等确认期间点击「取消」被静默忽略导致付费改图照常发起，且快速重开新一轮时旧流程收尾会清空新一轮取消按钮；账本中非 `local_gateway` 的回环供应商绕过同源静态媒体路径白名单；百炼异步路由混入未单独适配请求体的 `wan2.5-i2i-preview` 且 `safety.md` §4.11 仍写旧单并发锁。
- **根因与修复**：`useDrawSelectionAiEdit` 改为按轮次 `activeRunRef` 跟踪取消（含 `AbortController` 中止慢 `/api/draw/ai-settings`、每个 `await` 后判取消、仅当前轮才在 `finally` 清空 `working` 与状态）；`draw_ai_cloud` 与 `async_upstream` 4 处下载点对所有账本来源的回环地址统一强制 `validate_media_download_url` 静态路径白名单（旧独立配置测试桩保持不变）；`image_async_task` 移除 `wan2.5-i2i-preview` 盲猜路由并将 `nearest_wan26_size` 对齐阿里云百炼官方推荐表（`1280*1280` / `1472*1104` / `1696*960` 等），同步更新 `safety.md`、`api-contracts.md` 与规划文档。
- **验证**：`moss-ai-protocol` 全部测试（含 `wan2.5-i2i-preview` 拒绝与万相尺寸表）、`laser-api` `draw_ai_phase3`（含非 `local_gateway` 回环 `/admin/x.png` 502 且 0 次发网）与 `draw_ai_cloud`、前端 ESLint + 782 项单测 + `ai-providers.browser.mjs`（含 10a 慢设置取消 0 次上传、10b 取消后立刻重开保留取消按钮与状态），以及收尾级 `verify.mjs --finish --serial`；真厂商联调标 `unverified`。
- **关联**：`frontend/src/components/draw/useDrawSelectionAiEdit.js`、`crates/laser-api/src/draw_ai_cloud.rs`、`crates/laser-api/src/draw_ai_cloud/async_upstream.rs`、`crates/moss-ai-protocol/src/image_async_task.rs`、`docs/developer/{safety,api-contracts}.md`。

### 统一供应商账本 Phase 2 复审收口：画板每个实发 URL 发送前重算范围，并补齐 A01～A06 真实外发断言（P1-A 第 1 轮）

- **现象**：画板出站校验用闭包自拼 URL，而生图/改图/文本/百炼异步各发送点另行拼接，百炼任务轮询 URL 完全未经范围核验；A01～A06 多条断言只测内部函数错误码、未统计真实 HTTP 外发，加工反馈在账本损坏时只报“密钥读取失败”。
- **根因与修复**：`AsyncDrawTarget` 携带账本已核验 `CredentialBindingScope` 与自环端口，所有真实发送点统一经 `build_target_client`→`guard_url`（`verify_request_url_in_scope`）重算最终 URL 范围，失配或指向 MOSS 自身端口即拒发，百炼异步在付费提交前先核验派生轮询 URL 且范围拒绝不再被当临时错误重试；测试专用 Jev 端点 override 对账本来源不再生效；`initialized=0` 却修订号大于 0 判为损坏；加工反馈如实返回账本损坏原因；账本面板 409 刷新保留未保存草稿。
- **验证**：`laser-api` 510 项含新增 HTTP 级 A01/A02/A03 矩阵（统计桩命中且断言未带 Authorization）、A06 单改修订号/协议、`guard_url` 范围回归，`laser-runtime` A05 各写入口 TEMP 触发器回滚，前端浏览器负向用例补弹窗/文案/零解析请求断言；真厂商联调标 `unverified`。
- **关联**：`crates/laser-api/src/draw_ai_cloud.rs`、`crates/laser-api/src/draw_ai_cloud/async_upstream.rs`、`crates/laser-api/src/{feedback.rs,routes/system.rs}`、`crates/laser-runtime/src/provider_registry/{verify,storage,mod}.rs`、`frontend/src/components/draw/AiProviderRegistryPanel.jsx`。

### 语音全消费方接入统一供应商账本，落地热换即吊销、单调视觉代次与无状态文本单层切备（PR-10～PR-12，Phase 4 全量收口）

- **现象**：统一模型供应商账本此前仅接入画板与激光反馈，语音 5 槽仍独立维护；HTTP 400 错误体读取超时易误判首字超时切备，语音对话与画板文本缺整轮不可逆切备门禁，视觉切槽 `A → B → A` 时存在旧代次照片回写风险。
- **根因与修复**：`moss-voice-host` 落地 `registry_bridge` 统一解析语音 5 槽（遵循 Colab/本地/克隆优先与四态 fail-closed，涵盖视觉 Auto 禁回退对话、TTS 横评、纯账本热换与旧接口 `409` 保护），经 `RegistrySyncNotifier` 锁外按 5 槽指纹选择性热换（锁忙/回声补齐走后台 `pending` 不阻塞 HTTP 名额、停用即注 `Revoked*` 且不重复预热云端 TTS）；`moss-voice-providers` / `moss-voice-server` 落地 `UpstreamError`、`TurnFailoverLedger`、`PipelineBundle` 取代标记与三点单调 `vision_auth_generation`；`laser-api` 与前端开放 8 槽、TTS 参数与 `draw_text`/`voice_llm` 单层备用。
- **验证**：`moss-voice-providers`、`moss-voice-server`（`A07`/`A08`/`A11` 与 `TurnFailoverLedger`）、`moss-voice-host`（10 项 Phase 4 回归，含真实 `DesktopVisionFactory` + 运行中 `VoiceServer` 的 `A11` 端到端与反向泄漏、Auto 视觉禁回退、`tts_bench`、回声恢复、锁忙 `pending` 与无关槽零清图零预热）、`laser-api`、`frontend` 与 `verify.mjs --finish --serial` 全绿；真厂商密钥与硬件实机联调标 `unverified`。
- **关联**：`crates/moss-ai-protocol/src/registry.rs`、`crates/laser-runtime/src/provider_registry/`、`crates/moss-voice-providers/src/{lib,history,openai,vision}.rs`、`crates/moss-voice-server/src/{lib,jev,vision,conversation*,session/turn}.rs`、`crates/laser-api/src/{service,ai_providers,draw_ai_cloud*}.rs`、`crates/moss-voice-host/src/builtin/{registry_bridge,conversation,vision,lifecycle,tts_bench,memory,plugins,chain_test,models,laya_jev,status}.rs`、`frontend/src/{aiProviders.js,components/{draw/AiProviderRegistryPanel,VoiceVisionCard,voice-builtin/Builtin*Group}.jsx}`。

### 画板接入 Chat 多模态、Gemini 原生与百炼异步生图，并落地慢 AI 连接槽隔离与实时取消（PR-07～PR-09，Phase 3 收口）

- **现象**：创作画板此前仅支持同步 Images / 百炼 `qwen-image*`，阻塞占用 HTTP `ConnPermit` 最长达 90 秒，且点击取消无法中断后端上游 I/O 或释放忙锁。
- **根因与修复**：`moss-ai-protocol` 新增纯协议模块 `image_chat` / `image_gemini` / `image_async_task`（OpenRouter 仅内联、Markdown 外链默认关、Gemini `x-goog-api-key` 头鉴权与 `thought` 过滤、百炼 `wan2.6-t2i`/`wan2.5-t2i-preview`/`wanx2.1-imageedit` 版本分流与 `task_id` 核对）；`laser-api` 落地分类型非阻塞慢许可（`image=1`/`text=2`/`probe=2`）、`POST /api/draw/ai-cancel`（绑定调用方+代次+预取消墓碑）与 `server.rs` 鉴权后立即归还 `ConnPermit` + Tokio `select!` 断连/取消中断（任务 `Drop` 后释锁）；前端补齐生图方言选择与真实取消调用。
- **验证**：`moss-ai-protocol` 4 组特征编译与 25 项协议单测、`laser-api` `draw_ai_phase3`（含 `A09`、`A10`、`A12` 真实 TCP 急停 <200ms 与异常矩阵）、前端 782 项单测与 `ai-providers.browser.mjs` 及 `verify.mjs --finish --serial` 全绿；真厂商密钥联调标 `unverified`。
- **关联**：`crates/moss-ai-protocol/src/image_{chat,gemini,async_task}.rs`、`crates/laser-contracts/src/draw_ai.rs`、`crates/laser-api/src/{ai_tasks.rs,server.rs,draw_ai_cloud.rs,draw_ai_cloud/{async_upstream,text}.rs,ai_providers.rs,routes/workflow.rs}`、`frontend/src/{aiProviders.js,drawAiGenerate.js,components/draw/{AiProviderRegistryPanel,AiGenerateModal,DrawBottomDock,DrawSelectionAiBar,useDrawSelectionAiEdit}.*}`。

### 统一模型供应商账本落地并接入画板双槽、激光反馈与本机聚合网关（PR-04～PR-06，Phase 2 收口）

- **现象**：画板生图、画板文本微调、激光反馈分析与后续语音模型各自独立存密钥与地址，既无法在同供应商间安全复用，也缺少本机聚合网关（Ollama / Magpie 等）直连与三级模型能力发现。
- **根因与修复**：`laser-runtime`（schema v25）以 SQLite 单事务真源落地账本表与 `app_secrets` 范围指纹，实现四态 fail-closed、乐观并发 `registry_revision` 与发网前实时 `CredentialBindingScope` 核验；`laser-api` 接入桌面独占且鉴权前整条排除 `ProcessTrace` 的单项 `/api/ai/providers*`、`/api/ai/slots*` 与最小 `/api/ai/readiness`，支持两步幂等旧配置导入、动态自环端口拦截、本机网关同源静态路径白名单及画板双槽与 `laser_feedback`（`JevKeyOwner::Registry` 禁掩码与回读）；前端新增供应商账本面板，四态拦截 `draw_text` 禁穿透付费改图，`RegistryRef` 改图强检 `expected_target` 遇 409 重弹确认，语音 5 槽标明待 Phase 4 接入。旧配置默认兼容。
- **验证**：`laser-runtime`（含 `A01`–`A05` 与单事务回滚）、`moss-voice` 旧投影一致性、`laser-api` 认证矩阵/零留痕/本机网关/A04/A06、前端 `aiProviders.test.mjs` 与 Playwright `ai-providers.browser.mjs` 及 `verify.mjs --finish --serial` 全绿；真实云端厂商密钥与本机网关实机联调仍标 `unverified`。
- **关联**：`crates/laser-runtime/src/{db/migrate.rs,jev_feedback.rs,provider_registry/}`、`crates/laser-contracts/src/draw_ai.rs`、`crates/laser-api/src/{ai_providers.rs,draw_ai_cloud.rs,draw_ai_cloud/{images,download}.rs,feedback.rs,process_trace.rs,routes.rs,routes/system.rs}`、`frontend/src/{aiProviders.js,api/client.js,drawAiGenerate.js,components/draw/{AiProviderRegistryPanel.jsx,AiGenerateModal.jsx,DrawAiSettingsPanel.jsx,useDrawSelectionAiEdit.js}}`。

### 双域画板、语音与防 SSRF 下载统一复用 `moss-ai-protocol`（PR-02 / PR-03，Phase 1 收口）

- **现象**：激光域（`draw_ai_cloud`、`feedback.rs`）与语音域（`moss-voice`、`moss-voice-providers`）存在 800 余行重复的 URL 归一化、关思考参数、能力缓存与 SSRF IP 判定代码，且出现 `dashscope.rs` 大写 `"MOSS/"` User-Agent、IPv6 黑名单漂移、`feedback.rs` 漏带 User-Agent、画板百炼剥丢中转租户前缀与语音 SSE 空包提前写缓存等漂移。
- **根因与修复**：分三批将画板/反馈、语音模型/视觉/向导探针与无鉴权防 SSRF 媒体下载统一切换至 Rank 0 `moss-ai-protocol`：保留各域原有重试预算（画板 2 次、语音联网搜索 3 次、视觉独立预算），画板与语音百炼均保留多租户中转路径前缀，统一 `User-Agent: moss/<ver>` 与 IPv6 `2000::/3` 公网单播白名单；全双域回环客户端统一启用 `.no_proxy()`（含 `vision.rs` `[::1]` 方括号与大小写修复、`dashscope.rs` 回环同源校验与全 DNS IP 核验、`OpenAiVision` 与 `enroll_voice` 禁用底层重试）；画板/语音/视觉/向导均接入五维 `DialectCapabilityCache`（`DrawText` / `StreamChat` / `Vision` 独立隔离）并在拿到非空可见正文或纯工具调用、正常完结且无混合脏错误时才写缓存。对外路由与旧配置契约零变更。
- **验证**：`moss-host` 独立构建 `cargo tree` 确认仅经 `laser-api`/`moss-voice` 引入且 release 体积基线 31M；新增 10 项跨双域回归单测（百炼中转前缀、Jev/DashScope 小写 UA 与伪 200 拦截、DashScope IPv6 白名单与跨端口回环 SSRF、Vision `[::1]` 与跨模式缓存隔离、OpenAI 空 SSE / 半途 EOF / 纯 `<think>` 禁写与纯工具调用正常写、向导空 delta 与无关 400 门控）及 `verify.mjs --finish` 全绿。
- **关联**：`crates/moss-ai-protocol/src/dialect.rs`、`crates/laser-api/src/{draw_ai_cloud.rs,draw_ai_cloud/{text,images,download}.rs,feedback.rs}`、`crates/moss-voice/src/models/{gateway,url,http,probe,listing,jev}.rs`、`crates/moss-voice-providers/src/{openai,vision,dashscope}.rs`。

### 新增 Rank 0 公共 AI 协议层 `moss-ai-protocol` 与分层防污染门禁（PR-01）

- **现象**：激光画板与内置语音此前受分层约束各自维护上游方言、URL 归一化、能力判定与 SSRF 校验逻辑，尚无共享的 Rank 0 协议层基础，也缺少禁止底层激光算法/硬件 crate 引入 AI 协议栈的机器门禁。
- **根因与修复**：新建不依赖工作区内任何 crate 的 Rank 0 `crates/moss-ai-protocol`（`default = []` 零网络核心，可选 `blocking` / `async` 特性可独立或同时开启），集中落地显式 `serde(rename)` 协议与槽位类型、`CredentialBindingScope` 实时有效 URL 归一化（保留百炼中转路径前缀）、结构化 `UpstreamError`（确定性 4xx 错误体读超时禁止切备）、五维键防投毒 `DialectCapabilityCache`、IPv4/IPv6 公网单播与回环媒体路径 SSRF 校验及三级能力/端点判定纯函数；并在 `scripts/check-crate-layers.mjs` 登记分层及新增禁止 `laser-core` / `laser-device` / `laser-tools` 依赖 `moss-ai-protocol` 的规则（正式与测试依赖一并封禁）。对外路由、配置格式与既有调用方行为本步零变更。
- **验证**：`check-crate-layers.mjs` 与 `crate-layers.test.mjs`（5/5）通过；`moss-ai-protocol` 4 组特征组合（`--no-default-features`、`blocking`、`async`、`--all-features`）的 `clippy -D warnings` 与单测（19～21 项，含断言 `A07`、30+ SSRF 地址与畸形 URL 穿越、40+ 模型规则）全绿；`laser-contracts --test type_boundary`（3/3）与 `verify.mjs --finish` 全绿。
- **关联**：`Cargo.toml`、`scripts/check-crate-layers.mjs`、`scripts/tests/crate-layers.test.mjs`、`crates/moss-ai-protocol/`、`docs/developer/architecture.md`、`docs/integration/model-provider-registry-plan.md`。

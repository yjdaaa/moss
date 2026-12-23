# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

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

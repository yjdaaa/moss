# Changelog

代码修复与功能变更记录，格式参考 Keep a Changelog；条目要求见 [`AGENTS.md`](AGENTS.md)“变更记录”。

## [Unreleased]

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

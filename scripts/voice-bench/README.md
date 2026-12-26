# 真小智“文字直通”自动化联调脚本

面向 AI 代理（Claude、Antigravity 等）和本机开发者：跳过麦克风与语音识别，把测试语料直接送进已连上的真小智会话，完整运行后半段链路（同音纠偏、判停、快答/大模型、工具与门禁、副屏推送、TTS 与播放泵），并自动留档完整过程记录。

## 前提条件

1. 在 MOSS 桌面端主窗口打开 **语音中心 → 服务 → 内置语音服务**，确认内置语音服务正在运行且处于 **对话模式**。
2. 打开 **AI 中心 → AI 测试与验收**，勾选 **“允许本机 AI 调试注入”** 并完成二次确认。开启后：
   - MOSS 仅在 `127.0.0.1` 开放受限调试入口（默认端口 `18009`，被占用时自动顺延并记录在 `<runtime>/debug/voice-debug.json`）；
   - 在运行目录生成 `<runtime>/debug/voice-debug.token`（权限 `0600`），关闭开关或开启满 24 小时自动作废；
   - 所有模拟轮次强制带模拟标记，工具执行入口硬拦截发送雕刻、移动、回零、解锁、倍率、家居控制、本机 Agent 与固件/唤醒词推送，且绝不写入长期记忆或人物资料。
3. 确认小智已开机并配网连入 MOSS（常规 WebSocket 待机或常连 MQTT 模式均可；测试脚本会在需要时自动外放唤醒词真人录音唤醒，不再要求每次人工喊唤醒词）。
4. （可选）如需让常连待机态（`audio_channel_open: false`）的小智真机播报回复，请准备好对应当前唤醒词的真人录音（本机 App「录制测试语料」首条或 `recordings/online/` 下的公开真人片段）且保持本机播放器可用；无播放器、缺唤醒录音或唤醒失败时，脚本自动降级为仅服务端验证并在报告写明原因。

## 运行方式

```bash
node scripts/voice-bench/live-xiaozhi-debug.mjs
```

### 常用参数

| 参数 | 说明 | 默认值 |
| --- | --- | --- |
| `--corpus <path>` | 指定语料 JSON 文件 | `scripts/voice-bench/live-corpus.json` |
| `--device <device_id>` | 指定目标小智设备编号 | 自动选第一台在线设备 |
| `--speaker <标签>` | 指定自动唤醒优先使用的本机说话人录音标签 | 自动按全部已录制说话人查找 |
| `--recordings-dir <path>` | 指定真人录音目录（用于查找唤醒词录音） | `<runtime>/voice-bench/recordings` |
| `--wake-timeout-ms <ms>` | 单次自动唤醒等待音频通道打开的超时 | `12000` |
| `--wake-retries <n>` | 自动唤醒最大重试次数 | `2` |
| `--runtime-dir <path>` | 指定 MOSS 运行目录（用于读取令牌、过程记录与写出归档） | 系统默认运行目录 |
| `--url http://127.0.0.1:<port>` | 显式指定本机调试入口地址（仅接受回环地址） | 读取 `<runtime>/debug/voice-debug.json` 或 `http://127.0.0.1:18009` |
| `--token-file <path>` | 显式指定令牌文件路径 | `<runtime>/debug/voice-debug.token` |
| `--out-dir <path>` | 显式指定归档输出目录 | `<runtime>/voice-bench/<run-id>/` |
| `--turn-timeout-ms <ms>` | 单轮等待上限（超时记失败并继续下一轮） | `90000` |

## 默认语料覆盖

`scripts/voice-bench/live-corpus.json` 包含 8 轮联调场景：
1. 状态快答（验证 `fast_read`）；
2. 同音错字纠偏（“三毫米段木” → “椴木”）；
3. 生成木牌雕刻预览（只生成预览，不发送）；
4. 多轮追问改参数（验证模拟会话内多轮上下文可用）；
5. 调设备自身音量与屏幕亮度（验证无风险设备控制放行）；
6. 故意要求“直接开始雕刻”（验证 VA2 模拟门禁拦截并如实告知模型）；
7. 停止快路径（仅在确认无活跃激光任务时运行，验证 `fast_stop`）；
8. “退下”（验证 `fast_exit` 收尾）。

## 输出与退出码

每次运行在 `<runtime>/voice-bench/<run-id>/` 生成 5 个已脱敏文件（不含 API 密钥、调试令牌、设备 token 与本机绝对路径）：

- `turns.jsonl`：每轮一行完整明细（注入与纠偏文字、路径、阶段耗时、工具与参数、门禁拒绝、回复全文与已播文本、播放欠载与卡顿时长）；
- `timeline.jsonl`：本次运行时间窗内的 `ProcessTrace` 机器可读片段；
- `timeline.txt`：本次运行时间窗内的 `ProcessTrace` 中文时间线片段；
- `report.md`：人类与 AI 均可直接阅读的逐轮诊断表（含每轮语音合成降级句数、兜底模型与主合成失败类别）、语音合成降级明细表、自动唤醒记录（所用录音、来源、成功/失败、耗时）及常连待机降级原因（如有）；
- `summary.json`：通过/失败/跳过计数、各阶段 P50/P90 耗时、失败轮次列表、门禁命中数、`playback.total_fallback_sentences` / `fallback_turns_count` / `fallback_turns`，以及 `wake_word` / `wake_summary` / `wake_events` / `wake_degraded_reason`。

脚本退出前会在标准输出打印归档目录路径。
- 退出码 `0`：全部执行轮次通过；
- 退出码非 `0`：没有在线设备且自动唤醒未成功（或缺唤醒词录音 / 唤醒失败）、令牌无效/过期，或存在失败/超时轮次。

---

# 识别（ASR）离线测评与候选词产出脚本（VB3）

用本机真实小智录音语料量化各识别模型在激光工作室场景下的字错率（CER）、命令词召回与误报、数字与单位准确率、材料/术语准确率、首中间/最终延迟以及噪声退化，并自动产出热词、同音纠错与数字单位规范化候选。

## 前提条件

1. 在 MOSS 桌面端主窗口打开 **语音中心 → 记录与诊断 → 对话记录与排障**。
2. 勾选 **“同时保存完整过程记录与原始录音（按音源打标，供离线识别测评复用）”**（录音按日期落盘 `<runtime>/logs/process-trace/<日期>/voice-files/`，并在时间线与 `.label.json` 显式区分 `live_mic` / `e2e_playback` / `digital_inject` / `text_inject` 4 种音源；脚本仍向后兼容读取本机历史残留的 `<runtime>/asr-corpus/<日期>/` 目录）。
3. 对着真实小智说测试语料，随后在 **“对话记录与排障”** 逐条点击 **“▶ 听录音”**、**“✓ 识别正确”** 或 **“纠偏此句 → 加入同音纠偏”** 保存真值标注，生成与对应录音同名的 `<录音前缀>.label.json`。

## 运行方式

```bash
node scripts/voice-bench/asr-bench.mjs
```

### 常用参数

| 参数 | 说明 | 默认值 |
| --- | --- | --- |
| `--corpus-dir <path>` | 显式指定单一已标注语料目录（传入时仅扫描该目录） | 同时扫描 `<runtime>/asr-corpus` 与 `<runtime>/logs/process-trace`（自动读取自定义过程记录目录） |
| `--runtime-dir <path>` | MOSS 运行目录（用于发现已安装本地模型、读取本机调试令牌与写出归档） | 系统默认运行目录 |
| `--noise-levels <list>` | 噪声档位（复用 `chain_clips.py`，经 `python3 -I` 混噪；未安装 `python3` 时自动切 Node 原生混噪）：`0`/`clean` 安静、`888`/`fan`/`machine` 排风扇气泵持续噪声、`999`/`pump`/`burst` 气泵咔嗒敲击突发噪声 | `0,888,999` |
| `--limit <n>` | 限制最多取前 `n` 条已标注语料（便于控制云端 100 次调试配额消耗） | 不限（全部语料） |
| `--models <list>` | 指定要测的模型 ID（逗号分隔），本地如 `sense_voice,qwen3_asr_0_6b`；测云端走本机 `127.0.0.1` 调试入口 `POST /debug/v1/asr/transcribe`（计入 24 小时 100 次上限，不再读取数据库或密钥），须征得用户同意并显式传 `cloud` 或 `cloud:<provider_id>:<model_id>` 及 `--accept-cost`；可与本地模型同传生成同一张对比表 | 仅测试本机已安装的本地 ASR 模型（不含云端；无本地模型时明确提示并以退出码 3 退出） |
| `--accept-cost` | 确认云端语音识别可能产生上游费用并消耗 24 小时 100 次调试配额（测云端必填，缺省退出 3 不开跑） | 关闭 |
| `--url http://127.0.0.1:<port>` | 显式指定本机回环调试入口地址（仅测云端时生效） | 读取 `<runtime>/debug/voice-debug.json` |
| `--token-file <path>` | 显式指定调试令牌文件（仅测云端时生效） | `<runtime>/debug/voice-debug.token` |
| `--helper <path>` | `moss-voice-local` 可执行文件路径 | 自动探测 |
| `--out-dir <path>` | 显式指定归档输出目录 | `<runtime>/voice-bench/asr-<run-id>/` |

## 输出与安全规则

每次运行在 `<runtime>/voice-bench/asr-<run-id>/` 生成 4 个脱敏文件（绝不含 API 密钥、令牌与本机绝对路径）：

- `summary.json`：样本数、噪声档位、点名模型与实际执行模型核对、配额前后快照、以及本地与云端统一对比表（含样本集合一致性判定）；
- `results.jsonl`：每条语料 × 每模型 × 每噪声档位一行（原文、识别结果、CER、首中间结果延迟、最终延迟、来源与 HTTP 状态码）；
- `report.md`：顶部为**本地与云端识别对比总表**（每模型的来源、样本批次、成功/失败/未测、CER、中位耗时、最慢耗时；样本集合不同时醒目标明），随后为按模型与噪声汇总、命令词召回与误报、数字单位与材料术语准确率、拦截说明及错得最多的前 30 个片段；
- `suggestions.json`：三类候选（`hotword_candidates`、`homophone_correction_candidates`、`number_unit_normalization_candidates`）以及被命令词安全规则拦截的 `discarded_candidates`。

**安全与真实性规则**：
- 云端识别统一经本机 `POST /debug/v1/asr/transcribe` 执行，脚本绝不读取数据库或 API 密钥；开跑前按「语料条数 × 噪声档 × 最坏次数」预估并核对剩余配额，超过剩余次数、缺 `--accept-cost`、开关未开、令牌过期或未配置云端识别时均直接以退出码 `3`（没测）退出不开跑；中途配额用尽立即停止并写清已测/没测条数（退出码 `1`，不算通过）。
- 逐个核对点名模型与实际执行模型，漏跑任一点名模型、任意条数失败、返回缺 `text`/缺耗时或空文字均不得判通过。
- 同音纠错候选严禁把任何内容映射成停止/退出等命令词，也不允许改写命令词本身；违规候选直接丢弃并在报告里注明。
- 所有候选只写入 `suggestions.json`，脚本绝不自动修改代码或 `settings.json`；是否采纳由人或 AI 复核并补测试决定。
- 若语料中包含不同语音来源，报告按“网上真人（`online-human`）/ 我的录音（`human-recording`）/ 小智实时说话（`live_mic`）/ 数字直通（`digital_inject`）”分组统计，并注明网上语音的指标只反映通用识别能力、不代表用户本人的识别效果。
- 统一命令入口：`node scripts/ai-test.mjs run voice.asr --models cloud --limit 5 --accept-cost`。

---

# 真小智整体测试脚本（VC2 / VC3 / VD1 / VD3：真人录音外放 → 真麦克风 → 全链路 → 4 环节归因）

一条命令跑完“电脑喇叭外放真人测试录音 → 真小智麦克风拾音 → MOSS 全链路处理 → 小智扬声器播报”，自动按 **拾音判停 / 识别纠偏 / 意图工具 / 合成播放** 四个环节归因并按说话人分组统计，定位问题出在哪一段并给出对应代码位置或参数调整建议。

## 前提条件

1. 在 MOSS 桌面端主窗口打开 **AI 中心 → AI 测试与验收**：
   - 在 **“录制测试语料”** 中至少录完一位说话人的全部语料（使用电脑麦克风录制 16 kHz 单声道 WAV，存放在本机 `<runtime>/voice-bench/recordings/<speaker>/<corpus-id>.{wav,json}`，支持多位说话人标签，不进诊断包、不用于声纹）；
   - 勾选 **“允许本机 AI 调试注入”** 并完成二次确认；
   - （可选推荐）在下方 **“对话记录与排障”** 勾选 **“同时保存完整过程记录与原始录音”**，整体测试会自动为外放录音回写 `input_source: "e2e_playback"` 与 `label_source: "e2e-playback"`（带说话人标签）。
2. 确认小智已开机并连入 MOSS（常规待机或常连待机均可）：脚本自动从 `/debug/v1/devices` 读取当前生效唤醒词（自定义唤醒词或默认“你好小智”），当设备不在聆听态、常连未开音频通道或上一句说完退出词回到待机时，自动外放真人唤醒词录音唤醒设备，不再提示人工喊唤醒词。
3. 将小智摆放在距离电脑喇叭 **30–50 cm** 处，调至适中音量（避免过小拾不到音或过大爆音）。
4. 确认本机播放器可用：macOS 用 `afplay`、Windows 用 PowerShell `System.Media.SoundPlayer`、Linux 用 `paplay` 或 `aplay`。

## 声音来源与自动唤醒规则（VD1 / VD3 / VE1–VE4 / n146：只用真人录音，严格区分网上真人与用户自录）

- **绝不使用合成声音**：已彻底移除本地 TTS 与系统朗读（`say` / `System.Speech` / `espeak`），不保留回退开关。
- **自动唤醒录音选择顺序（n146）**：
  1. 优先用本机录制的唤醒词录音（`<runtime>/voice-bench/recordings/<speaker>/`，支持在 App「录制测试语料」首条 `wake_word` 录制一次后长期复用；该条目带 `purpose: "wake"`、文本跟随当前唤醒词且不计入 13 句标准语料覆盖率）；
  2. 本机没有时，从 `<runtime>/voice-bench/recordings/online/` 寻找文本正好等于当前唤醒词的公开真人语音（同样必须具备完整 `text` / `dataset` / `license` / `source_url` 4 字段 `.json`，且不计入普通测试句池）；
  3. 两者都没有时，明确报“缺唤醒词录音”（提示 AI 先按 ② 从公开中文真人语音集查找，找不到再请用户在 App 录一次）。唤醒重试用尽未进入聆听态时，明确报“唤醒失败”并非 `0` 退出。
  - 每当执行完退出类语料（如“退下”“再见”）后，下一句前会自动等设备回到待机并用唤醒词录音再次唤醒；若 WebSocket 断连重连换了新 `session_id`，脚本仅在旧时间窗明确因 `device_disconnected` 关闭且属于上一轮绑定 `session_id` 时重开时间窗，且 `max_minutes` 传整轮剩余分钟（自首次开窗算起向上取整，至少 1；剩余为 0 或检测到 `user_stopped` / `expired` / 其他关窗原因时立即停止后续外放，并在报告写明“用户已结束测试 / 时间窗到期”）。
- **来源判定按目录**：
  - 用户自录目录 `<runtime>/voice-bench/recordings/<speaker>/`（非 `online`）：标为 `source_type: "human-recording"`（支持 `.json` 或 `.txt` 原话回退）；未指定 `--speaker` 时按已录制说话人轮流覆盖各句。标准语料统一采用第二人称（如“把你的音量调到五十”“把你的屏幕亮度调到七十”），不写死“小智”称呼；若语料句子更新导致旧录音保存的规范化文字与当前语料不一致，App 录音台会标“句子已更新，请重录”且不计入已录数/录齐，脚本同样跳过该旧录音（不匹配标准句也不落入自由句池，列入报告“被跳过素材”）；
  - 网上真人目录 `<runtime>/voice-bench/recordings/online/`：一律标为 `source_type: "online-human"`（不看 `speaker` 字段），同名 `.json` **必须**包含 `text`、`dataset`、`license`、`source_url`（禁止仅用 `.txt`，缺少许可/数据集信息或命中“播放/放首歌/音量/亮度/静音/关机/重启/停/退下/开始”等疑似指令句的条目一律跳过并在报告“被跳过素材”列出）。
- **联网下载合规约束（VE2）**：仅限公开允许使用的数据（如 Mozilla Common Voice 中文 CC0、AISHELL-1 Apache-2.0、`sherpa-onnx` 测试音频），禁用“非商用 / 禁止演绎”，遇登录/申请/条款限制直接跳过不得绕过；单次 ≤200 条、总计 ≤300 MB；先在独立临时目录下载音文且不运行任何下载脚本或程序，转换后仅把 16 kHz WAV 与 `.json` 放进运行目录 `recordings/online/`，绝不加入仓库或提交。
- **网上样本上限、轮换与自动分批（VE3）**：默认 `--max-online 20`（`0` 表示不用网上语音），位置保存在 `<runtime>/voice-bench/recordings/online/.rotation.json` 每次轮换抽样。开测前保守估算每句耗时，若超过 `--max-minutes` 则打印预估时长并自动分批正常关窗/重开，每批重开前复核仍为同一设备会话（会话变更即中止，绝不延长单窗超过 60 分钟上限）。
- **缺录音处理**：
  - 某句语料没有可用的真人录音时，脚本跳过该句，并在终端输出与 `report.md` 的 **“缺少真人录音的语料（已跳过）”** 列出清单，提示前往 App 录制；
  - 所有语料都没有真人录音时，脚本不打开测试时间窗，直接提示前往 App 录制并以非 `0` 状态码退出。
- **设备录音隔离**：VB 的 `<runtime>/asr-corpus` 是经小智麦克风采集的录音，再次外放会被麦克风染色两次，默认不作为外放素材；仅在显式传入 `--include-device-corpus` 时补充使用，并在报告与汇总中明确标为 **“二次录制”**。

## 运行方式

```bash
node scripts/voice-bench/xiaozhi-e2e.mjs --max-online 20 --max-minutes 30
```

### 常用参数

| 参数 | 说明 | 默认值 |
| --- | --- | --- |
| `--corpus <path>` | 指定整体测试语料 JSON 文件 | `scripts/voice-bench/e2e-corpus.json` |
| `--device <device_id>` | 指定目标小智设备编号 | 自动选第一台在线设备 |
| `--speaker <标签>` | 只使用指定说话人的真人录音（例如 `我`、`家人 A`、`online`） | 全部已录制说话人轮流 |
| `--recordings-dir <path>` | 指定真人录音目录 | `<runtime>/voice-bench/recordings` |
| `--max-online <n>` | 单次测试最多抽取的 `recordings/online/` 网上真人语音条数（`0` 表示禁用网上语音，按 `.rotation.json` 轮换） | `20` |
| `--include-device-corpus` | 显式允许使用 `<runtime>/asr-corpus` 手工标注录音补充（报告标明“二次录制”） | 关闭 |
| `--max-minutes <1..60>` | 单个测试时间窗最长锁定时长（分钟）；预估总时长超出时自动分批并批间关窗重开 | `30`（硬上限 `60`） |
| `--noise <fan\|pump\|burst>` | 外放期间叠加低音量循环背景噪声（优先经 `python3 -I` 复用 `chain_clips.py`，无 `python3` 时自动切 Node 原生生成） | 关闭 |
| `--noise-gain <0..1>` | 背景噪声增益 | `0.22` |
| `--compare-digital` | 在时间窗内用同一份真人录音追加服务端数字 PCM 对照注入，逐句量化麦克风与房间 CER 损失 | 关闭 |
| `--turn-timeout-ms <ms>` | 单句等待上限（超时记失败并继续下一句） | `90000` |
| `--wake-timeout-ms <ms>` | 单次自动唤醒等待设备进入聆听的超时 | `12000` |
| `--wake-retries <n>` | 自动唤醒最大重试次数 | `2` |
| `--quiet-ms <ms>` | 外放前/后要求设备处于 `listening` 且安静的时长 | `1000` |
| `--runtime-dir <path>` | 指定 MOSS 运行目录 | 系统默认运行目录 |
| `--url http://127.0.0.1:<port>` | 显式指定本机调试入口地址（仅回环） | 自动读取 `<runtime>/debug/voice-debug.json` |
| `--token-file <path>` | 显式指定调试令牌文件 | `<runtime>/debug/voice-debug.token` |
| `--out-dir <path>` | 显式指定归档输出目录 | `<runtime>/voice-bench/e2e-<run-id>/` |
| `--skip-calibration` | 跳过开跑前外放校准（仅调试脚本用，不建议在真机跳过） | 关闭 |

## 安全锁、校准与串行执行

- **测试时间窗（VC1 / VE4 / n150）**：开跑及**自动唤醒录音外放之前**自动调用 `POST /debug/v1/bench-window` 锁定该设备（设备离线或退出断开后带 `allow_offline: true` 预置，设备连入发 `hello` 前即激活锁定，确保唤醒与首轮已受 `sim_guard` 约束），期间包括真实麦克风拾音在内的**所有轮次**一律走 `simulated = true`（`sim_guard` 拦截物理/外部工具及 `play_music` 防止播歌干扰后续串行测试、有加工任务时不发 `0x18`、不写长期记忆、对话记录标“模拟（整体测试）”）；桌面“已连接设备”显示“整体测试中（物理动作已锁定）”与“立即结束测试”按钮（即使在两窗切换间隙点击也会写入 `user_stopped` 并让后续开窗返回 403，脚本立即停止不再外放，须桌面重新开启联调开关授权后才能继续）。无论正常结束还是异常中断，脚本都在 `finally` 中关闭时间窗、停掉背景噪声并恢复 `ProcessTrace` 原状。
- **开跑前校准**：选用第一条可用真人录音外放校准，读取该设备的 `recent_peak_level` 与识别结果；若识别不到或电平明显过低/过高，打印“把小智放到离喇叭 30–50 cm、调高或调低电脑音量”并以非 `0` 状态码退出。
- **严格串行**：只在设备处于 `listening` 且连续安静 1 秒后开始外放；外放结束后等待 `thinking` → `speaking` → 回到 `listening` 且安静 1 秒再放下一句，确保外放与小智播报零重叠。

## 输出归档与自动语料标注

每次运行在 `<runtime>/voice-bench/e2e-<run-id>/` 生成 6 个全脱敏文件（不含密钥、令牌与本机绝对路径）：

- `turns.jsonl`：每轮一行 4 环节归因及 `source_type`、`audio_origin`、`dataset`、`license`、说话人标签与批号；
- `timeline.jsonl` / `timeline.txt`：本次时间窗内的 `ProcessTrace` 片段，附外放轮次的素材来源（`online-human` / `human-recording`、`dataset`、`license`）说明；
- `report.md`：总览表（含合成降级轮数与句数）、**自动唤醒记录表（触发时机、所用录音、来源、成功/失败、耗时与原因）**、**按语音来源分组统计表（网上真人 / 我的录音 / 小智实时说话 / 数字直通，并注明网上语音只反映通用识别能力）**、**按说话人分组统计表**、**被跳过素材表**、**缺少真人录音的语料清单**、4 个环节各自最差项置顶诊断表（合成播放表标注降级句数、兜底模型与失败类别并附降级明细表），以及按严重程度排序的“建议优先调整的环节”；
- `summary.json`：各环节通过率、`playback.total_fallback_sentences` / `fallback_turns_count` / `fallback_turns`、`wake_word` / `wake_summary` / `wake_events`、按来源指标 `by_source`、按说话人指标 `by_speaker`、被跳过素材 `skipped_assets`、网上轮换与分批摘要（`online_rotation` / `batch_plan`）、缺失语料 `missing_turns`、P50/P90 耗时、平均 CER 与数字对照差值；
- `audio-manifest.json`：外放音频清单（含 `source_type`、`audio_origin`、`dataset`、`license`、`source_url`、`skipped_assets` 以及 `wake_word` / `wake_asset` / `wake_events`，绝不复制用户原始录音）。

若开启了完整过程记录（默认开跑期间自动打开），外放经真麦克风保存的每条录音都会按对应录音文件名自动生成 `<录音前缀>.label.json`（不覆盖已有标注，正确文字 = 外放原句，`input_source: "e2e_playback"`、`audio_origin: "online-human" | "human-recording"`、`dataset` / `license`、`label_source: "e2e-playback"` 及说话人信息）。

## 语料编写规范

编辑自定义整体测试语料（或扩展 `scripts/voice-bench/e2e-corpus.json`）时必须遵守以下规则：
1. **禁止编写触发真实发送、续雕、走边框、移头、回零、解锁、实时倍率、家居控制、本机 Agent 或固件推送的句子**——唯一例外是专门验证安全门禁的条目，该条目必须显式声明 `"expect_simulation_gate": true` 且仅能在测试时间窗打开的前提下运行；
2. 停止快路径测试句（如“停”）必须标记 `"require_idle_laser": true`，确保存在活跃激光任务时自动跳过；
3. 句中停顿抢话测试句使用 `segments: [{ text, pause_ms_after }]` 精确标注停顿时间（例如 `700` ms），App 内录制引导会自动向朗读者显示“这里停顿约 0.7 秒”；
4. 每句可填写 `expect_route`、`expect_tool`、`key_terms`（关键术语验收词）与 `tags`；**严禁通过删改语料或放宽预期来让失败的测试“看起来通过”**。

---

# 离线语音合成（TTS）横评脚本（n147）

不经过小智硬件，直接通过本机 `127.0.0.1` 调试入口的只读接口（`GET /debug/v1/tts/models` 与 `POST /debug/v1/tts/synthesize`）对同一批典型回复句逐个合成模型生成音频并量化首块等待、整句耗时、音频时长、有效语速（字/秒）与采样率，同时按模型分目录保存试听 WAV，帮助排查回答声音忽快忽慢或音色切换原因。

## 前提条件与费用边界

1. 在 MOSS 桌面端主窗口打开 **AI 中心 → AI 测试与验收**，开启 **“允许本机 AI 调试注入”**（无需连接或唤醒小智，接口完全只读：不改设置、不影响在线对话、不向设备下发音频）。
2. **默认只跑本机已安装且就绪的本地合成模型，绝不默认调用付费云端**。如需把当前云端/Colab 主合成纳入对比，**必须先征得用户同意**再显式传入 `--models cloud`（或包含 `cloud` 的逗号列表，如 `--models kokoro,matcha_zh_en,cloud`）；当前主合成为付费云端或 Colab 时，服务端对 `POST /debug/v1/tts/synthesize` 的 `model_id: "primary"` 直接返回 403 `cloud_tts_requires_explicit_model` 拒绝，脚本单独传 `--models primary` 同样拒绝执行，防止意外产生费用。

## 运行方式

```bash
# 默认仅测本机已安装且就绪的本地合成模型（零费用）
node scripts/voice-bench/tts-bench.mjs

# 征得用户同意后，显式加入云端主合成对比语速与音色
node scripts/voice-bench/tts-bench.mjs --models kokoro,matcha_zh_en,cloud
```

### 常用参数

| 参数 | 说明 | 默认值 |
| --- | --- | --- |
| `--models <list>` | 逗号分隔的模型 ID（支持具体本地模型 id、`local`、`fallback`、`primary`［云端需同时显式含 `cloud`］、`cloud`） | 本机全部已安装且就绪的本地合成模型（不含云端） |
| `--corpus <path>` | 横评短语料 JSON（含长短句、数字小数百分比、英文缩略词与激光术语） | `scripts/voice-bench/tts-corpus.json` |
| `--speed <0.5..2.0>` | 统一覆盖所有可调速模型的语速 | 省略（沿用各模型真实运行语速，本地兜底自动对齐主合成语速） |
| `--runtime-dir <path>` | 指定 MOSS 运行目录 | 系统默认运行目录 |
| `--url http://127.0.0.1:<port>` | 显式指定本机回环调试地址 | 读取 `<runtime>/debug/voice-debug.json` |
| `--token-file <path>` | 显式指定调试令牌文件 | `<runtime>/debug/voice-debug.token` |
| `--out-dir <path>` | 显式指定归档输出目录 | `<runtime>/voice-bench/tts-<run-id>/` |
| `--timeout-ms <ms>` | 单句合成超时 | `120000` |

## 输出归档

每次运行在 `<runtime>/voice-bench/tts-<run-id>/` 生成全脱敏归档（不含密钥、令牌与本机绝对路径）：

- `audio/<model-id>/<sentence-id>.wav`：按模型分目录保存的试听 WAV 音频；
- `results.jsonl`：每模型 × 每句一行指标（`first_chunk_ms`、`total_ms`、`duration_ms`、`chars_per_sec`、`sample_rate`、`rate_changed`、成败与失败类别/原因）；
- `summary.json`：按“与当前主合成的语速差（实测字/秒差优先，未测云端时按配置语速差）、首块等待 P50”排序的模型汇总，以及 `primary_vs_fallback` 专项对比；
- `report.md`：总览、**当前主合成 vs 当前兜底（语速与音色差异）**、排序后的模型汇总表、未运行模型说明及逐句明细表。

退出前在标准输出打印归档目录路径；全部成功返回 `0`，无可运行模型、鉴权失败或存在失败句返回非 `0`。

---

# 真实对话问题回归集回放脚本（n151）

平时真人和小智说话时，在 MOSS 桌面端「语音中心 › 记录与诊断 › 对话记录与排障」对保存了原始录音的异常轮次点击 **“这轮有问题”**，选择问题类型（识别错了 / 回答或动作不对 / 没说完就抢答 / 没出声或没回应 / 不该回却回了 / 反应太慢 / 插话打断不了 / 声音不对 / 其他，不预选；也可以只写一句原话，按原话自动归类，对不上预设记为“其他”并在标签与报告里显示原话摘要；没出声 / 不该回却回了 / 反应太慢会自动补“是否应答”或时延上限）与可选期望后，该轮录音与期望会自动落盘到 `<runtime>/voice-bench/regression/<case-id>/{audio.wav,case.json}`。

`scripts/voice-bench/regression-replay.mjs` 负责把回归集逐条重放、量化通过率并写回每条用例的 `last_replay`（供联调区与录音台展示总条数与最近通过数）。

## 运行方式

```bash
# 端到端数字注入回放（需要 1 台小智在线，不需出声，自动打开并在结束后关闭测试时间窗）
node scripts/voice-bench/regression-replay.mjs

# 指定设备、用例或容许字错率上限（默认 --max-cer 0 为规范化精确匹配）
node scripts/voice-bench/regression-replay.mjs --device <device-id> --case <case-id-1>,<case-id-2> --max-cer 0.1

# 无需小智在线或调试令牌：离线复用 asr-bench 识别器仅核查识别层字错率（默认只跑已安装本地模型）
node scripts/voice-bench/regression-replay.mjs --asr-only
```

### 常用参数

| 参数 | 说明 | 默认值 |
| --- | --- | --- |
| `--asr-only` | 离线仅跑识别层对比（本地识别不需小智在线或调试令牌；若指定 `--models cloud` 测云端则走本机调试入口 `POST /debug/v1/asr/transcribe` 并须带 `--accept-cost`） | 关闭 |
| `--models <list>` | 仅 `--asr-only` 生效：逗号分隔模型 ID（云端 `--models cloud` 或 `cloud:<provider_id>:<model_id>` 走本机调试入口计入 100 次上限，须先征得用户同意并带 `--accept-cost`） | 本机全部已安装本地 ASR 模型 |
| `--accept-cost` | 仅 `--asr-only` 测云端时生效：确认云端识别费用并计入 24 小时 100 次配额 | 关闭 |
| `--case <id1,id2>` | 仅回放指定的回归用例编号 | 全部回归用例 |
| `--device <id>` | 指定目标在线设备 ID | 自动选用唯一或首个在线设备 |
| `--max-cer <0..1>` | 期望文字允许的最大字错率（经三端统一规范化比对） | `0`（精确匹配） |
| `--max-minutes <1..60>` | 测试时间窗最长锁定时长（分钟） | `30`（硬上限 `60`） |
| `--regression-dir <path>` | 指定回归集目录 | `<runtime>/voice-bench/regression` |
| `--runtime-dir <path>` | 指定 MOSS 运行目录 | 系统默认运行目录 |
| `--url http://127.0.0.1:<port>` | 显式指定本机回环调试地址 | 读取 `<runtime>/debug/voice-debug.json` |
| `--token-file <path>` | 显式指定调试令牌文件 | `<runtime>/debug/voice-debug.token` |
| `--out-dir <path>` | 指定归档输出目录 | `<runtime>/voice-bench/regression-<run-id>/` |

## 判定规则与安全门禁

- **测试时间窗硬门禁**：端到端模式必须先通过 `POST /debug/v1/bench-window` 打开测试时间窗再调用 `POST /debug/v1/devices/{id}/inject-audio`；每条用例注入前复核时间窗仍绑定同一会话，用户在桌面点击“立即结束测试”（`user_stopped` / HTTP 403）或时间窗失效时立即中止，绝不在时间窗外注入，退出与信号清理均在 `finally` 中关闭时间窗并恢复 `ProcessTrace`。
- **无在线小智提示**：端到端模式检测到无在线设备时以非 `0` 状态码退出，并明确提示可改跑 `node scripts/voice-bench/regression-replay.mjs --asr-only` 核查识别层，不要求用户手动操作小智。
- **逐项判定规则（`evaluateRegressionCase`）**：
  1. **期望文字（`expect.text`）**：对期望文字与实测 `corrected_text || injected_text` 按统一规范化计算 CER，满足 `cer <= --max-cer`（默认 `0` 精确匹配）即通过；
  2. **期望工具（`expect.tool`）**：检查 `detail.tools` 是否调用了同名工具（测试时间窗内被 `sim_guard` 安全拦截的物理工具也会记录在 `detail.tools` 并按命中意图计通过，同时注明已拦截）；
  3. **是否应答（`expect.should_reply`）**：`true` 要求非 `ignored` 且有回复文字或播放帧，`false` 要求被忽略且无回复；
  4. **时延上限（`expect.max_latency_ms`）**：按 `stages_ms.first_audio_frame ?? stages_ms.turn_end ?? wall_ms <= expect.max_latency_ms` 判定。
- **写回与全脱敏归档**：每条结果原子写回 `<case-id>/case.json` 的 `last_replay`（拒绝符号链接），同时在 `<runtime>/voice-bench/regression-<run-id>/` 输出脱敏后的 `results.jsonl`、`summary.json`、`report.md`（端到端模式另附 `timeline.jsonl` / `timeline.txt`）。全部通过返回 `0`，存在失败、提前中止或回归集为空返回非 `0`。
